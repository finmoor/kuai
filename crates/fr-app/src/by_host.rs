//! 设置里按主机列的那几处（记忆的项目、各程序自有的技能、自行配置的 MCP）：上面一排主机，「全部」一台一组，选一台只看它。列哪几台、
//! 叫什么照「设置 › 主机」（[`sync_view::rows`]）；只有一台时没有这一排。
//!
//! 各台的内容直接问那台：每台各有一份页面（[`ByHost::peer`]），读好了留着，换一台看不用重读；接管、删除也是在那台上做。记忆的内容
//! 各台都有一份，别的主机的也问窗口的这台（[`ByHost::told_here`]）：那台没连着照样看得到。

use fr_core::i18n::tr;
use fr_core::sync_view::{self, SyncRow};
use fr_ui::app_state::{AppState, ConnStatus};
use fr_ui::sync::{HostSync, key_of};
use fr_ui::{prefs, ui};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 选着哪台（机器标识），空着是全部。几页共用一份，换页还在。
#[derive(Default)]
pub struct HostPick(String);

/// 一台主机。
#[derive(Clone)]
pub struct Host {
    /// 机器标识；还没连上过的是名单里的编号
    pub id: String,
    /// 这个程序里的哪台
    pub key: String,
    pub name: SharedString,
    /// 窗口的这台
    pub me: bool,
    pub live: bool,
    /// 看不了时写什么：「未连接」「需要更新 Kuai」
    pub note: SharedString,
    /// 连上过，知道它的机器标识
    known: bool,
}

/// 一台上的几行。
#[derive(Default)]
pub struct Part {
    /// 一共几个（几个画成一行的照实数）
    pub count: usize,
    pub rows: Vec<AnyElement>,
    /// 这台标题右边的按钮
    pub side: Option<AnyElement>,
}

/// 一组写什么。
pub struct Words {
    pub title: &'static str,
    /// 标题后面的一句；没有的空着
    pub note: &'static str,
    /// 选着的那台没有时写的
    pub none: &'static str,
    /// 哪台都没有时也画，写 `none`；不然整组不画
    pub stays: bool,
}

/// `P` 是一页：窗口这台的那份拿着这个，别的主机各再建一份。
pub struct ByHost<P> {
    app: Entity<AppState>,
    /// 窗口的这台
    key: String,
    /// 认得什么的才看得了（`CAP_…`）
    can: &'static str,
    sync: Entity<HostSync>,
    pick: Entity<HostPick>,
    /// 别的主机，按 [`Host::key`]
    peers: Vec<(String, Entity<P>, Subscription)>,
    /// 别的主机的也由窗口的这台答
    told_here: bool,
    _watch: [Subscription; 2],
}

impl<P: 'static> ByHost<P> {
    pub fn new(
        app: &Entity<AppState>,
        key: &str,
        can: &'static str,
        pick: Entity<HostPick>,
        cx: &mut Context<P>,
    ) -> Self {
        let sync = HostSync::of(app, key, cx);
        let watch = [
            cx.observe(&sync, |_, _, cx| cx.notify()),
            cx.observe(&pick, |_, _, cx| cx.notify()),
        ];
        Self {
            app: app.clone(),
            key: key.to_string(),
            can,
            sync,
            pick,
            peers: Vec::new(),
            told_here: false,
            _watch: watch,
        }
    }

    /// 别的主机的也由窗口的这台答：没连着的也有一份页面。
    pub fn told_here(mut self) -> Self {
        self.told_here = true;
        self
    }

    /// 共用设置的各台，窗口的这台在前；还没读到的是空的。连着的每台都有一份页面，断开以后留着上次的。
    pub fn hosts(
        &mut self,
        cx: &mut Context<P>,
        make: impl Fn(&Host, &mut Context<P>) -> P,
    ) -> Vec<Host> {
        let app = self.app.read(cx);
        let read = self.sync.read(cx).read(cx);
        let rows = read.map_or(Vec::new(), |(store, status)| sync_view::rows(store, status));
        let host = |row: SyncRow| {
            let key = key_of(app, &self.key, &row);
            let conn = app.live_conn(&key);
            let live = conn.as_ref().is_some_and(|conn| conn.can(self.can));
            Host {
                id: match row.machine.is_empty() {
                    true => row.server.clone(),
                    false => row.machine.clone(),
                },
                known: !row.machine.is_empty(),
                name: row.name.into(),
                me: row.me,
                live,
                note: match (live, conn.is_some()) {
                    (true, _) => "".into(),
                    (_, true) => tr("需要更新 Kuai").into(),
                    _ if app.server_disabled(&key) => tr("已停用").into(),
                    _ if matches!(app.status(&key), ConnStatus::Connecting) => {
                        tr("正在连接…").into()
                    }
                    _ => tr("未连接").into(),
                },
                key,
            }
        };
        let hosts: Vec<Host> = rows.into_iter().map(host).collect();
        let idle = |host: &&Host| {
            matches!(app.status(&host.key), ConnStatus::Idle) && !app.server_disabled(&host.key)
        };
        let idle: Vec<String> = (hosts.iter().filter(idle))
            .map(|host| host.key.clone())
            .collect();
        if !idle.is_empty() {
            // 正在画：画完再连
            let app = self.app.clone();
            cx.defer(move |cx| {
                app.update(cx, |app, cx| {
                    idle.iter().for_each(|key| app.connect_quietly(key, cx));
                })
            });
        }
        (self.peers).retain(|(key, ..)| hosts.iter().any(|host| !host.me && host.key == *key));
        let told = |host: &&Host| host.live || self.told_here && host.known;
        let others: Vec<&Host> = (hosts.iter().filter(|host| !host.me).filter(told)).collect();
        for host in others {
            if self.peer(host).is_none() {
                let page = cx.new(|cx| make(host, cx));
                let heard = cx.observe(&page, |_, _, cx| cx.notify());
                self.peers.push((host.key.clone(), page, heard));
            }
        }
        hosts
    }

    pub fn peer(&self, host: &Host) -> Option<&Entity<P>> {
        let found = self.peers.iter().find(|(key, ..)| *key == host.key);
        found.map(|(_, page, _)| page)
    }

    pub fn peers(&self) -> impl Iterator<Item = &Entity<P>> {
        self.peers.iter().map(|(_, page, _)| page)
    }

    /// 合 `want` 的一份。
    pub fn find(&self, want: impl Fn(&P) -> bool, cx: &App) -> Option<Entity<P>> {
        self.peers().find(|page| want(page.read(cx))).cloned()
    }

    /// 那一组：标题、一排主机、各台的几行。`top` 在主机的下面（筛选框），`rest` 是「全部」时列在末尾的一组和它的标题，
    /// `part` 画一台上的（不给的是窗口的这台），还没读到的是 None。
    pub fn section(
        &self,
        hosts: &[Host],
        words: Words,
        top: Option<AnyElement>,
        rest: Option<(&'static str, Part)>,
        mut part: impl FnMut(Option<&Entity<P>>, &mut Context<P>) -> Option<Part>,
        cx: &mut Context<P>,
    ) -> Option<AnyElement> {
        let many = hosts.len() > 1;
        let mut parts: Vec<(Option<&Host>, Option<Part>)> = match many {
            false => vec![(None, part(None, cx))],
            true => (hosts.iter())
                .map(|host| {
                    let got = match host.me {
                        true => part(None, cx),
                        false => self.peer(host).and_then(|peer| part(Some(peer), cx)),
                    };
                    (Some(host), got)
                })
                .collect(),
        };
        let count = |part: &Option<Part>| part.as_ref().map(|part| part.count);
        let empty = rest.is_none() && parts.iter().all(|(_, part)| count(part) == Some(0));
        let unread = parts.iter().all(|(_, part)| count(part).unwrap_or(0) == 0);
        if !words.stays && rest.is_none() && unread {
            return None;
        }
        let counts: Vec<Option<usize>> = parts.iter().map(|(_, part)| count(part)).collect();
        let now = self.pick.read(cx).0.clone();
        let one = (parts.iter()).position(|(host, _)| many && host.is_some_and(|it| it.id == now));
        if let Some(at) = one {
            parts = vec![parts.swap_remove(at)];
        }
        let more = rest.as_ref().filter(|_| one.is_none());
        let total = parts
            .iter()
            .filter_map(|(_, part)| count(part))
            .sum::<usize>()
            + more.map_or(0, |(_, part)| part.count);
        let mut side = None;
        let mut body: Vec<AnyElement> = Vec::new();
        for (host, part) in parts {
            let all = many && one.is_none();
            let (mut part, unread) = match part {
                Some(part) => (part, false),
                None if all => continue,
                None => (Part::default(), true),
            };
            if all && part.count == 0 {
                continue;
            }
            if part.rows.is_empty() {
                let waiting = host.filter(|host| !host.live || self.peer(host).is_none());
                part.rows.push(match waiting {
                    Some(host) if !host.me => self.absent(host, cx),
                    _ if unread => prefs::nothing(tr("正在读取…"), cx),
                    _ => prefs::nothing(words.none, cx),
                });
            }
            let head = match (host, all) {
                (Some(host), true) => Some(head(
                    host.name.clone(),
                    (!host.live).then(|| host.note.clone()),
                    part.side,
                    cx,
                )),
                _ => {
                    side = part.side;
                    None
                }
            };
            let id = host.map_or(String::new(), |host| host.id.clone());
            body.push(group(id, head, part.rows, all, cx));
        }
        if let Some((title, part)) = rest.filter(|_| one.is_none()) {
            let head = many.then(|| head(title.into(), None, part.side, cx));
            body.push(group("-".into(), head, part.rows, many, cx));
        }
        if body.is_empty() {
            let text = if empty {
                words.none
            } else {
                tr("正在读取…")
            };
            body.push(group(
                String::new(),
                None,
                vec![prefs::nothing(text, cx)],
                false,
                cx,
            ));
        }
        let head = (prefs::heading(words.title, cx).mb(px(4.)))
            .when(total > 0, |head| head.child(total.to_string()))
            .child(words.note)
            .child(div().flex_1())
            .children(side);
        Some(
            v_flex()
                .w_full()
                .mb(px(18.))
                .child(head)
                .when(many, |part| part.child(self.strip(hosts, &counts, cx)))
                .children(top)
                .children(body)
                .into_any_element(),
        )
    }

    /// 一排主机；`counts` 是各台有几个，不知道的不写。
    fn strip(&self, hosts: &[Host], counts: &[Option<usize>], cx: &App) -> Div {
        let now = self.pick.read(cx).0.clone();
        let chip = |at: usize, id: &str, name: SharedString, count, on| {
            let (pick, id) = (self.pick.clone(), id.to_string());
            ui::pick_chip(("by-host", at), name, count, on, cx)
                .test_support()
                .on_click(move |_, _, cx| {
                    pick.update(cx, |pick, cx| {
                        pick.0 = id.clone();
                        cx.notify();
                    })
                })
        };
        let none = !hosts.iter().any(|host| host.id == now);
        let all = chip(0, "", tr("全部").into(), None, none);
        let each = hosts.iter().zip(counts).enumerate().map(|(at, (host, n))| {
            let note = host.note.clone();
            let count = n.filter(|n| *n > 0);
            let one = chip(at + 1, &host.id, host.name.clone(), count, host.id == now);
            one.when(!host.live, |one| {
                one.opacity(0.6)
                    .tooltip(move |window, cx| ui::tip(note.clone(), window, cx))
            })
        });
        h_flex()
            .mb(px(8.))
            .gap(px(6.))
            .flex_wrap()
            .child(all)
            .children(each)
    }

    /// 选着的那台看不了：写原因，没连着的能连。
    fn absent(&self, host: &Host, cx: &App) -> AnyElement {
        let (app, key) = (self.app.clone(), host.key.clone());
        let note = match host.live {
            true => tr("正在读取…").into(),
            false => host.note.clone(),
        };
        let down = matches!(self.app.read(cx).status(&key), ConnStatus::Failed(_));
        let connect = down.then(|| {
            prefs::button("by-host-connect", tr("重新连接")).on_click(move |_, _, cx| {
                app.update(cx, |app, cx| app.reconnect_server(&key, cx));
            })
        });
        h_flex()
            .w_full()
            .pr(px(14.))
            .child(div().flex_1().child(prefs::nothing(note, cx)))
            .children(connect)
            .into_any_element()
    }
}

/// 「全部」时一台一组，组头写是哪台，`note` 是看不了的原因。
fn head(name: SharedString, note: Option<SharedString>, side: Option<AnyElement>, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    h_flex()
        .min_h(px(30.))
        .mb(px(4.))
        .gap(px(8.))
        .text_size(ui::text_px(13.))
        .text_color(cx.theme().foreground)
        .child(name)
        .children(note.map(|note| div().text_color(muted).child(note)))
        .child(div().flex_1())
        .children(side)
}

fn group(
    id: String,
    head: Option<Div>,
    rows: Vec<AnyElement>,
    apart: bool,
    cx: &App,
) -> AnyElement {
    v_flex()
        .id(SharedString::from(format!("by-host-{id}")))
        .w_full()
        .when(apart, |part| part.mb(px(10.)))
        .children(head)
        .child(prefs::list(rows, cx))
        .into_any_element()
}
