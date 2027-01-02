//! 「设置 → 记忆」（同网页 `ManageMemory.tsx`）：总开关和使用范围、各个项目的记忆、自动整理的设置。一个项目的各条在
//! [`pane`]，会话的右侧栏点开的是同一个部件；开启、关闭、选项目、共用、整理、结果、新建和编辑的对话框在 [`dialogs`]，选程序
//! 和模型的在 [`writer`]。
//!
//! 写什么字由 [`fr_front::memory`] 定，这里只画、只调接口。记忆变了、整理有进展，主机都推一次，照着重读。

use std::rc::Rc;
use std::sync::Weak;

use fr_channel::Connection;
use fr_core::i18n::{tr, trc};
use fr_core::mcp::Agree;
use fr_core::memory::{EVERY, On, Range, Shelf, method};
use fr_core::oneshot::Setting;
use fr_core::protocol::{ApiError, CAP_MEMORY, ErrorCode};
use fr_front::mcp::McpAsk;
use fr_front::memory::{
    self, MemHome, MemPending, MemPick, MemProgram, MemProject, MemSet, MemSide,
};
use fr_front::sync::Clock;
use fr_ui::app_state::AppState;
use fr_ui::lay::{self, Look};
use fr_ui::repo_pick::{Dropped, Names};
use fr_ui::settings::RepoEntry;
use fr_ui::{prefs, ui};
use futures::lock::Mutex;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::by_host::{self, ByHost, HostPick, Part, Words};

mod dialogs;
mod pane;
mod writer;

pub(crate) use dialogs::{from_session, note_of, put_to_use};
use pane::Pane;
use writer::Writer;

/// 问哪台主机。
#[derive(Clone)]
pub(crate) struct Host {
    app: Entity<AppState>,
    key: String,
    /// 记忆看哪台上的（机器标识）：各台的都由它答，那台没连着也行。空着是它自己的
    on: String,
}

/// 照哪条连接、那时记忆变过几次读的：变了就再读。
pub(crate) struct Turn(Weak<Connection>, u64);

impl PartialEq for Turn {
    fn eq(&self, other: &Turn) -> bool {
        self.0.ptr_eq(&other.0) && self.1 == other.1
    }
}

impl Host {
    pub(crate) fn new(app: Entity<AppState>, key: &str) -> Host {
        Host {
            app,
            key: key.to_string(),
            on: String::new(),
        }
    }

    pub(crate) fn app(&self) -> &Entity<AppState> {
        &self.app
    }

    pub(crate) fn key(&self) -> &str {
        &self.key
    }

    pub(crate) fn live(&self, cx: &App) -> bool {
        self.app.read(cx).live_conn(&self.key).is_some()
    }

    /// 没连着是 None。
    pub(crate) fn turn(&self, cx: &App) -> Option<Turn> {
        let app = self.app.read(cx);
        let conn = app.live_conn(&self.key)?;
        let sync = app.machine(&self.key).map_or(0, |own| own.store.sync);
        Some(Turn(std::sync::Arc::downgrade(&conn), sync))
    }

    pub(crate) fn call<T: DeserializeOwned + Send + 'static>(
        &self,
        method: &'static str,
        params: Value,
        cx: &App,
    ) -> impl Future<Output = Result<T, ApiError>> + 'static + use<T> {
        let conn = self.app.read(cx).live_conn(&self.key);
        async move {
            let Some(conn) = conn else {
                return Err(ApiError::new(ErrorCode::Failed, tr("主机未连接")));
            };
            let got = conn.mcp(method, params).await;
            got.map_err(|err| ApiError::from_anyhow(&err))
        }
    }

    /// 做一件事，没成的弹出原因；成了的结果主机会推过来，页面自己重读。
    fn send(&self, method: &'static str, params: Value, window: &mut Window, cx: &mut App) {
        let ask = self.call::<Value>(method, params, cx);
        window
            .spawn(cx, async move |cx| {
                if let Err(err) = ask.await {
                    cx.update(|window, cx| {
                        window.push_notification(fr_ui::failure::from_text(&err.message), cx)
                    })
                    .ok();
                }
            })
            .detach();
    }

    /// 这台主机上的目录 `dir`，在文件页中打开。
    pub(crate) fn open_files(&self, dir: &str, cx: &mut App) {
        let entry = RepoEntry {
            server: (self.key != fr_ui::machines::LOCAL).then(|| self.key.clone()),
            path: dir.to_string(),
        };
        crate::windows::with_front(cx, move |ws, window, cx| {
            let path = entry.path.clone();
            ws.open_session_path(&entry, path, None, true, window, cx)
        });
    }
}

/// 这台电脑现在几点。
pub(crate) fn clock() -> Clock {
    let now = fr_ui::clock::now();
    Clock {
        now: now.timestamp_millis().max(0) as u64,
        offset: now.offset().local_minus_utc() / 60,
    }
}

/// 各台上的项目一起（[`EVERY`]），或者主机 `on` 上的。
fn on(on: &str) -> Value {
    json!(On { on: on.into() })
}

/// 换掉现在这种使用范围的名单。
fn relist(shelf: &mut Shelf, list: Vec<String>) {
    match shelf.range {
        Range::All => shelf.skip = list,
        Range::Picked => shelf.picked = list,
    }
}

pub struct MemoryPage {
    host: Host,
    /// 各台主机：开关、整理的设置各台共用，项目按主机列。自己就是别的主机的那一份时没有
    by: Option<ByHost<MemoryPage>>,
    /// 读到的；读到之前留着上次的
    shelf: Option<Shelf>,
    /// 没读到的原因
    error: Option<String>,
    /// 读和改一个一个来：后点的不会先到
    order: Rc<Mutex<()>>,
    /// 有一次读排着，还没开始
    queued: bool,
    seen: Option<Turn>,
    /// 使用范围的名单
    names: Option<(Entity<Names>, Subscription)>,
    /// 筛选框，项目多了才有
    find: Option<(Entity<InputState>, Subscription)>,
    /// 选整理用的程序和模型
    writer: Option<Entity<Writer>>,
    /// 开着的项目；页头写着它的东西，它变了也要重画
    open: Option<(Entity<Pane>, Subscription)>,
    /// 从别处点来的，等画的时候打开
    going: Option<String>,
    /// 同上，在别的主机上的：主机、项目
    going_on: Option<(String, String)>,
    scroll: ScrollHandle,
    _watch: Subscription,
}

impl MemoryPage {
    pub fn new(
        app: Entity<AppState>,
        key: &str,
        pick: Entity<HostPick>,
        cx: &mut Context<Self>,
    ) -> Self {
        let by = ByHost::new(&app, key, CAP_MEMORY, pick, cx).told_here();
        let mut page = Self::on(Host::new(app, key), cx);
        page.by = Some(by);
        page
    }

    /// 只有一台上的。
    fn on(host: Host, cx: &mut Context<Self>) -> Self {
        let watch = cx.observe(&host.app, |this: &mut Self, _, cx| this.follow(cx));
        let mut page = Self {
            host,
            by: None,
            shelf: None,
            error: None,
            order: Rc::default(),
            queued: false,
            seen: None,
            names: None,
            find: None,
            writer: None,
            open: None,
            going: None,
            going_on: None,
            scroll: ScrollHandle::new(),
            _watch: watch,
        };
        page.follow(cx);
        page
    }

    pub fn key(&self) -> &str {
        &self.host.key
    }

    /// 左栏写的：几个项目在用、几个的索引满了（写在点上）。
    pub fn side(&self) -> Option<MemSide> {
        self.shelf.as_ref().map(memory::side)
    }

    /// 回到清单。
    pub fn home(&mut self, cx: &mut Context<Self>) {
        self.open = None;
        (self.going, self.going_on) = (None, None);
        for peer in self.by.iter().flat_map(ByHost::peers) {
            peer.update(cx, |peer, cx| peer.home(cx));
        }
        cx.notify();
    }

    /// 打开主机 `host` 上的项目 `key`。
    pub fn show_on(&mut self, host: &str, key: &str, cx: &mut Context<Self>) {
        self.home(cx);
        if host == self.host.key {
            return self.show(key, cx);
        }
        self.going_on = Some((host.to_string(), key.to_string()));
        self.hosts(cx);
        cx.notify();
    }

    fn hosts(&mut self, cx: &mut Context<Self>) -> Vec<by_host::Host> {
        let own = self.host.clone();
        let Some(by) = self.by.as_mut() else {
            return Vec::new();
        };
        let hosts = by.hosts(cx, |host, cx| {
            let on = host.id.clone();
            Self::on(Host { on, ..own.clone() }, cx)
        });
        // 刚打开这一页时还不知道有哪几台：知道了再去
        let at = |host: &str| hosts.iter().find(|one| one.key == host);
        let peer = (self.going_on.as_ref()).and_then(|(host, _)| by.peer(at(host)?).cloned());
        if let Some(peer) = peer
            && let Some((_, key)) = self.going_on.take()
        {
            peer.update(cx, |peer, cx| peer.show(&key, cx));
        }
        hosts
    }

    /// 打开项目 `key`。
    pub fn show(&mut self, key: &str, cx: &mut Context<Self>) {
        self.going = Some(key.to_string());
        cx.notify();
    }

    /// 重新连上了、记忆变了：再读一遍。
    fn follow(&mut self, cx: &mut Context<Self>) {
        let Some(turn) = self.host.turn(cx) else {
            // 上面的按钮要变灰
            return cx.notify();
        };
        if self.seen.as_ref() == Some(&turn) {
            return;
        }
        self.seen = Some(turn);
        self.load(cx);
    }

    pub fn load(&mut self, cx: &mut Context<Self>) {
        if self.queued || !self.host.live(cx) {
            return;
        }
        self.queued = true;
        let order = self.order.clone();
        cx.spawn(async move |this, cx| {
            let one = order.lock().await;
            // 开始读了：这以后又变了的，另排一次
            let ask = this.update(cx, |this, cx| {
                this.queued = false;
                (this.host).call::<Shelf>(method::LIST, on(&this.host.on), cx)
            });
            let Ok(ask) = ask else { return };
            let got = ask.await;
            drop(one);
            this.update(cx, |this, cx| {
                match got {
                    Ok(shelf) => this.put(shelf, cx),
                    Err(why) => this.error = Some(why.message),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn put(&mut self, shelf: Shelf, cx: &mut Context<Self>) {
        if let Some(writer) = &self.writer {
            let now = shelf.setup.clone();
            writer.update(cx, |writer, cx| writer.set_now(now, cx));
        }
        self.shelf = Some(shelf);
        self.error = None;
    }

    /// 做一个改动，回来的是整份清单。没成的弹出原因，再读一遍。
    fn change(
        &mut self,
        method: &'static str,
        params: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ask = self.host.call::<Shelf>(method, params, cx);
        let order = self.order.clone();
        cx.spawn_in(window, async move |this, cx| {
            let one = order.lock().await;
            let got = ask.await;
            drop(one);
            this.update_in(cx, |this, window, cx| {
                match got {
                    Ok(shelf) if this.host.on.is_empty() => this.put(shelf, cx),
                    // 回的是答话的那台上的
                    Ok(_) => this.load(cx),
                    Err(err) => {
                        window.push_notification(fr_ui::failure::from_text(&err.message), cx);
                        this.load(cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// 自动整理的一项。先照改了的画。
    fn set(&mut self, change: MemSet, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shelf) = &mut self.shelf else { return };
        shelf.setup = memory::set(&shelf.setup, &change);
        let params = json!(shelf.setup);
        self.change(method::SETUP, params, window, cx);
    }

    // ---------- 清单 ----------

    fn project_row(
        &self,
        at: usize,
        row: &MemProject,
        busy: bool,
        off: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = Look::of(cx);
        let small = |id: &'static str, text: &str, color: Hsla| {
            (!text.is_empty()).then(|| {
                ui::clipped((id, at), text.to_string())
                    .test_support()
                    .aria_label(text.to_string())
                    .text_size(ui::text_px(12.))
                    .text_color(color)
            })
        };
        let words = v_flex()
            .flex_1()
            .min_w_0()
            .child(
                h_flex()
                    .min_w_0()
                    .gap(px(8.))
                    .child(
                        ui::clipped(("mem-name", at), row.name.clone())
                            .flex_shrink(1.)
                            .text_size(ui::text_px(13.5)),
                    )
                    .child(
                        ui::clipped(("mem-dir", at), row.dir.clone())
                            .flex_shrink(4.)
                            .text_ellipsis_start()
                            .font_family(fr_ui::fonts::mono())
                            .text_size(ui::text_px(12.))
                            .text_color(look.muted),
                    ),
            )
            .children(match row.mates.is_empty() {
                true => small("mem-line", &row.line, look.muted).map(IntoElement::into_any_element),
                // 悬停列出各在哪
                false => {
                    let mates = SharedString::from(row.mates.clone());
                    let line = div()
                        .id(("mem-line", at))
                        .test_support()
                        .aria_label(row.line.clone())
                        .truncate()
                        .text_size(ui::text_px(12.))
                        .text_color(look.muted)
                        .tooltip(move |window, cx| ui::tip(mates.clone(), window, cx))
                        .child(row.line.clone());
                    Some(line.into_any_element())
                }
            })
            .children(small(
                "mem-trouble",
                &row.trouble,
                match row.warn {
                    true => look.warning,
                    false => look.muted,
                },
            ));
        let cell = |id: &'static str, text: &str, color: Hsla| {
            (!text.is_empty()).then(|| {
                lay::cell(look)
                    .id((id, at))
                    .test_support()
                    .aria_label(text.to_string())
                    .text_color(color)
                    .child(text.to_string())
            })
        };
        let running = (!row.run.is_empty()).then(|| {
            lay::cell(look)
                .id(("mem-run", at))
                .test_support()
                .aria_label(row.run.clone())
                .child(fr_ui::marks::sticks(14.))
                .child(row.run.clone())
        });
        let cancel = running.is_some().then(|| {
            prefs::button(("mem-cancel", at), tr("取消"))
                .flex_none()
                .disabled(off)
                .on_click(cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.change(method::CANCEL, json!({}), window, cx);
                }))
        });
        let news = match (running.is_some(), row.news || row.halted) {
            (true, _) => Some(("mem-progress", tr("查看进度"))),
            (false, true) => Some(("mem-news", tr("查看结果"))),
            (false, false) => None,
        };
        let news = news.map(|(id, label)| {
            let key = row.key.clone();
            prefs::button((id, at), label)
                .flex_none()
                .disabled(off)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    dialogs::result(this.host.clone(), &key, window, cx);
                }))
        });
        let tidy = (!row.tidy.is_empty()).then(|| {
            let key = row.key.clone();
            prefs::button(("mem-tidy", at), row.tidy.clone())
                .flex_none()
                .disabled(off || busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    let shelf = this.shelf.iter().flat_map(|shelf| &shelf.projects);
                    let place = shelf.into_iter().find(|place| place.key == key).cloned();
                    if let Some(place) = place {
                        dialogs::tidy(this.host.clone(), place, None, window, cx);
                    }
                }))
        });
        // 用着的给「⋯」，没用的给「使用」
        let more = row.on.then(|| {
            let (host, key) = (self.host.clone(), row.key.clone());
            let menu = lay::more(("mem-row-more", at))
                .disabled(off)
                .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                    let menu = menu.min_w(px(180.));
                    project_items(&host, &key)
                        .into_iter()
                        .fold(menu, PopupMenu::item)
                });
            div()
                .id(("mem-row-menu", at))
                .flex_none()
                // 点菜单不打开这一行
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(menu)
        });
        let using = (!row.on).then(|| {
            let ask = json!({ "key": row.key, "used": true });
            prefs::button(("mem-use", at), tr("使用"))
                .flex_none()
                .disabled(off)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.change(method::SWITCH, ask.clone(), window, cx);
                }))
        });
        let key = row.key.clone();
        prefs::list_row(("mem-row", at), cx)
            .test_support()
            .aria_label(row.name.clone())
            .when(row.open, |line| {
                line.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.show(&key, cx)))
            })
            .child(
                ui::icon(IconName::FolderGit2)
                    .flex_none()
                    .text_color(look.muted),
            )
            .child(words)
            .children(cell("mem-full", &row.full, look.warning))
            .children(cell("mem-asked", &row.asked, look.warning))
            .children(cell("mem-talks", &row.talks, look.muted))
            .children(running)
            .children(cancel)
            .children(news)
            .children(tidy)
            .children(more)
            .children(using)
            .into_any_element()
    }

    /// 名单里去掉一个。
    fn drop_name(
        &mut self,
        _: &Entity<Names>,
        Dropped(key): &Dropped,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(shelf) = &mut self.shelf else { return };
        shelf.named.retain(|one| one.key != *key);
        // 排除的去掉就是用，选着的去掉就是不用
        let used = shelf.range == Range::All;
        self.change(
            method::SWITCH,
            json!({ "key": key, "used": used }),
            window,
            cx,
        );
    }

    /// 总开关、使用范围，下面是名单：排除的，或者选着的。
    fn render_main(
        &mut self,
        page: &MemHome,
        off: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let label = tr("使用记忆");
        let on = page.on;
        let switch = Switch::new("mem-main")
            .small()
            .accessibility_label(label)
            .checked(on)
            .disabled(off)
            .on_click(cx.listener(move |this, _: &bool, window, cx| {
                let host = this.host.clone();
                match (on, &this.shelf) {
                    (true, _) => dialogs::turn_off(host, window, cx),
                    (false, Some(shelf)) => dialogs::turn_on(host, shelf.clone(), window, cx),
                    (false, None) => {}
                }
            }));
        let note = (!page.note.is_empty()).then(|| page.note.clone().into());
        let mut rows = vec![prefs::line(label, note, switch, cx).into_any_element()];
        if !on {
            return prefs::card(rows, cx);
        }
        let ranges = [
            (Range::All, tr("所有项目")),
            (Range::Picked, tr("仅所选项目")),
        ];
        let ranges = ranges.map(|(range, label)| {
            let on = (range == Range::All) == page.all;
            ui::seg(("mem-range", range as usize), label, on, cx)
                .test_support()
                .aria_label(label)
                .aria_selected(on)
                .when(!on && !off, |seg| {
                    seg.on_click(cx.listener(move |this, _, window, cx| {
                        this.change(method::SWITCH, json!({ "range": range }), window, cx)
                    }))
                })
        });
        let note = page.all.then(|| tr("包括以后添加的项目").into());
        let ranges = ui::segs(cx).children(ranges);
        rows.push(prefs::line(tr("使用范围"), note, ranges, cx).into_any_element());
        let names = (self.names.get_or_insert_with(|| {
            let names = cx.new(|_| Names::new("", false));
            let dropped = cx.subscribe_in(&names, window, Self::drop_name);
            (names, dropped)
        }))
        .0
        .clone();
        names.update(cx, |names, _| {
            let list = page.names.iter();
            let list = list.map(|one| {
                let name = match one.host.is_empty() {
                    true => one.name.clone(),
                    false => format!("{} · {}", one.name, one.host),
                };
                (one.key.clone(), name)
            });
            names.say(page.names_none.clone(), !page.all);
            names.give(list.collect(), off);
        });
        let add = prefs::button("mem-names", page.names_add.clone())
            .flex_none()
            .disabled(off)
            .on_click(cx.listener(|this, _, window, cx| {
                dialogs::names(this.host.clone(), window, cx);
            }));
        let line = h_flex()
            .w_full()
            .min_h(px(50.))
            .pl(px(16.))
            .pr(px(14.))
            .py(px(10.))
            .gap(px(12.))
            .child(div().flex_1().min_w_0().child(names))
            .child(add);
        rows.push(line.into_any_element());
        prefs::card(rows, cx)
    }

    /// 一台上的几个项目。`query` 是筛选框里写的；`many` 是有几台主机，只列这台上有的。还没读到的是 None。
    fn part(&self, query: &str, many: bool, cx: &mut Context<Self>) -> Option<Part> {
        let (page, off) = (
            memory::home(self.shelf.as_ref()?, query),
            !self.host.live(cx),
        );
        let rows = page.rows.iter().filter(|row| !many || !row.dir.is_empty());
        let rows: Vec<AnyElement> = (rows.enumerate())
            .map(|(at, row)| self.project_row(at, row, page.busy, off, cx))
            .collect();
        let idle = (!page.idle.is_empty()).then(|| {
            lay::cell(Look::of(cx))
                .id("mem-idle")
                .test_support()
                .aria_label(page.idle.clone())
                .child(page.idle.clone())
                .into_any_element()
        });
        Some(Part {
            count: rows.len(),
            rows,
            side: idle,
        })
    }

    /// 哪台主机上都没有了的项目：仓库删了，主机移除了。
    fn elsewhere(&self, query: &str, cx: &mut Context<Self>) -> Option<Part> {
        let (page, off) = (
            memory::home(self.shelf.as_ref()?, query),
            !self.host.live(cx),
        );
        // 和这台上的行用不同的编号
        let first = page.rows.len();
        let rows = page.rows.iter().filter(|row| row.dir.is_empty());
        let rows: Vec<AnyElement> = (rows.zip(first..))
            .map(|(row, at)| self.project_row(at, row, page.busy, off, cx))
            .collect();
        (!rows.is_empty()).then(|| Part {
            count: rows.len(),
            rows,
            side: None,
        })
    }

    /// 各台上的项目。
    fn render_projects(
        &mut self,
        query: &str,
        filter: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let hosts = self.hosts(cx);
        let many = hosts.len() > 1;
        let rest = many.then(|| self.elsewhere(query, cx)).flatten();
        let find = self.find.as_ref().filter(|_| filter);
        let find = find.map(|(find, _)| {
            div()
                .mb(px(8.))
                .child(ui::filter_field(find, cx))
                .into_any_element()
        });
        let by = self.by.take()?;
        let words = Words {
            title: trc("记忆", "项目"),
            note: "",
            none: match query.trim().is_empty() {
                true => tr("暂无记忆"),
                false => tr("没有匹配的项目"),
            },
            stays: true,
        };
        let rest = rest.map(|part| (tr("仓库已不在各主机上"), part));
        let made = by.section(
            &hosts,
            words,
            find,
            rest,
            |peer, cx| match peer {
                Some(peer) => peer.update(cx, |peer, cx| peer.part(query, many, cx)),
                None => self.part(query, many, cx),
            },
            cx,
        );
        self.by = Some(by);
        made
    }

    fn render_list(&mut self, off: bool, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let head = lay::page_head(tr("记忆"), tr("同一项目中，各程序共用一份"), div(), cx);
        let query = (self.find.as_ref()).map(|(find, _)| find.read(cx).value().to_string());
        let page = (self.shelf.as_ref())
            .map(|shelf| memory::home(shelf, query.as_deref().unwrap_or_default()));
        let many = {
            let peers = self.by.iter().flat_map(ByHost::peers);
            let shelves = peers.filter_map(|peer| peer.read(cx).shelf.as_ref());
            (shelves.chain(&self.shelf)).any(|shelf| memory::home(shelf, "").filter)
        };
        if many && self.find.is_none() {
            let find = cx.new(|cx| InputState::new(window, cx).placeholder(tr("筛选项目")));
            let heard = cx.subscribe(&find, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            self.find = Some((find, heard));
        }
        let Some(page) = &page else {
            let text = match &self.error {
                Some(error) => error.clone(),
                None if off => tr("主机未连接").to_string(),
                None => tr("正在读取…").to_string(),
            };
            let said = prefs::list([prefs::nothing(text, cx)], cx);
            let parts = vec![prefs::section(None, said, cx).into_any_element()];
            return prefs::page("host-memory", head, prefs::WIDE, Some(&self.scroll), parts);
        };
        let mut parts: Vec<AnyElement> = Vec::new();
        parts.extend((self.error.iter()).map(|why| prefs::nothing(why.clone(), cx)));
        let main = self.render_main(page, off, window, cx);
        parts.push(prefs::section(None, main, cx).into_any_element());
        if !page.pending.is_empty() {
            let lines = self.render_pending(&page.pending, off, cx);
            parts.push(prefs::section(None, lines, cx).into_any_element());
        }
        if page.on {
            let query = query.unwrap_or_default();
            parts.extend(self.render_projects(&query, many, cx));
            let setup = self.render_setup(off, window, cx);
            parts.push(prefs::section(Some(tr("自动整理").into()), setup, cx).into_any_element());
            if !page.programs.is_empty() {
                let programs = self.render_programs(&page.programs, off, cx);
                let title = Some(tr("AI 程序").into());
                parts.push(prefs::section(title, programs, cx).into_any_element());
            }
            let note = tr("会话开始时只加载索引，正文在用到时读取。");
            parts.push(prefs::lead(note, cx).into_any_element());
        }
        prefs::page("host-memory", head, prefs::WIDE, Some(&self.scroll), parts)
    }

    /// 还用不上记忆的程序：说清要写哪个文件，点了先确认（同 MCP 页）。
    fn render_pending(&self, list: &[MemPending], off: bool, cx: &mut Context<Self>) -> Div {
        let all = list.iter().enumerate();
        let rows = all.map(|(at, one)| {
            let (program, ask) = (one.id.clone(), one.ask.clone());
            let allow = prefs::button(("mem-allow", at), tr("允许…"))
                .flex_none()
                .disabled(off)
                .on_click(cx.listener(move |_, _, window, cx| {
                    let (page, program) = (cx.entity().downgrade(), program.clone());
                    let McpAsk {
                        title,
                        body,
                        action,
                        ..
                    } = ask.clone();
                    ui::confirm_in(title, body, action, false, window, cx, move |window, cx| {
                        page.update(cx, |page, cx| page.agree(&program, window, cx))
                            .ok();
                    });
                }));
            let note = Some(one.note.clone().into());
            div()
                .id(("mem-pending", at))
                .test_support()
                .aria_label(format!("{}：{}", one.title, one.note))
                .child(prefs::line(one.title.clone(), note, allow, cx))
                .into_any_element()
        });
        prefs::card(rows.collect::<Vec<_>>(), cx)
    }

    /// 各家程序用不用记忆。
    fn render_programs(&self, list: &[MemProgram], off: bool, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let rows = list.iter().enumerate().map(|(at, one)| {
            let (on, id) = (one.on, one.id.clone());
            let switch = Switch::new(("mem-program", at))
                .small()
                .accessibility_label(one.name.clone())
                .checked(on)
                .disabled(off)
                .on_click(cx.listener(move |this, _: &bool, window, cx| {
                    let ask = json!({ "program": id, "used": !on });
                    this.change(method::SWITCH, ask, window, cx)
                }));
            let note = (!one.note.is_empty()).then(|| {
                ui::clipped(("mem-program-note", at), one.note.clone())
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
            });
            let name = h_flex()
                .min_w_0()
                .gap(px(10.))
                .child(fr_ui::logo::logo(one.logo.clone(), None, 16.))
                .child(div().flex_none().child(one.name.clone()))
                .children(note);
            prefs::line_of(name, switch).into_any_element()
        });
        prefs::card(rows.collect::<Vec<_>>(), cx)
    }

    /// 同意往程序 `program` 的配置文件里写，再读一遍清单。
    fn agree(&mut self, program: &str, window: &mut Window, cx: &mut Context<Self>) {
        let ask = json!(Agree {
            program: program.to_string(),
            on: true,
        });
        let ask = self
            .host
            .call::<Value>(fr_core::mcp::method::AGREE, ask, cx);
        cx.spawn_in(window, async move |this, cx| {
            let got = ask.await;
            this.update_in(cx, |this, window, cx| {
                if let Err(err) = got {
                    window.push_notification(fr_ui::failure::from_text(&err.message), cx);
                }
                this.load(cx);
            })
            .ok();
        })
        .detach();
    }

    /// 一项里选一个的。
    fn picks(
        &self,
        id: &'static str,
        now: String,
        list: Vec<MemPick>,
        off: bool,
        change: fn(u32) -> MemSet,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let page = cx.entity().downgrade();
        ui::field_button(Button::new(id), cx)
            .small()
            .label(now)
            .dropdown_caret(true)
            .disabled(off)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                list.iter().fold(menu, |menu, one| {
                    let (page, value) = (page.clone(), one.value);
                    menu.item(
                        PopupMenuItem::new(one.label.clone())
                            .checked(one.on)
                            .on_click(move |_, window, cx| {
                                page.update(cx, |page, cx| page.set(change(value), window, cx))
                                    .ok();
                            }),
                    )
                })
            })
    }

    fn render_setup(&mut self, off: bool, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Some(shelf) = &self.shelf else {
            return div();
        };
        let (now, shelf_hosts) = (shelf.setup.clone(), shelf.hosts.len());
        let writer = (self.writer.get_or_insert_with(|| {
            let (host, now) = (self.host.clone(), now.clone());
            cx.new(|cx| Writer::new(("mem-writer", "mem-model"), host, Some(now), window, cx))
        }))
        .clone();
        let told = writer.read(cx).note(shelf).into();
        let view = memory::setup(&now, None::<&Setting>);
        let auto = view.auto;
        let switch = Switch::new("mem-auto")
            .small()
            .accessibility_label(tr("自动整理"))
            .checked(auto)
            .disabled(off)
            .on_click(cx.listener(move |this, _: &bool, window, cx| {
                let change = MemSet {
                    auto: Some(!auto),
                    ..MemSet::default()
                };
                this.set(change, window, cx)
            }));
        let note = match shelf_hosts > 1 {
            true => tr("各主机整理自己的会话，没有新会话时不运行"),
            false => tr("没有新会话时不运行"),
        }
        .into();
        let mut rows = vec![prefs::line(tr("自动整理"), Some(note), switch, cx).into_any_element()];
        if auto {
            let every = self.picks(
                "mem-every",
                view.every,
                view.everys,
                off,
                |every| MemSet {
                    every: Some(every),
                    ..MemSet::default()
                },
                cx,
            );
            rows.push(prefs::line(tr("间隔"), None, every, cx).into_any_element());
            let floor = self.picks(
                "mem-floor",
                view.floor,
                view.floors,
                off,
                |floor| MemSet {
                    floor: Some(floor),
                    ..MemSet::default()
                },
                cx,
            );
            rows.push(prefs::line(tr("额度低于此值时跳过"), None, floor, cx).into_any_element());
        }
        rows.push(prefs::line(tr("使用的模型"), Some(told), writer, cx).into_any_element());
        prefs::card(rows, cx)
    }

    // ---------- 一个项目 ----------

    fn render_one(&self, pane: &Entity<Pane>, off: bool, cx: &mut Context<Self>) -> Div {
        let head = pane.update(cx, |pane, cx| pane.head(cx));
        let buttons = head.view.as_ref().map(|view| {
            let last = (!view.last.is_empty()).then(|| {
                lay::cell(Look::of(cx))
                    .id("mem-last")
                    .test_support()
                    .aria_label(view.last.clone())
                    .child(view.last.clone())
            });
            let (tidy, add) = (pane.clone(), pane.clone());
            h_flex()
                .flex_none()
                .gap(px(6.))
                .children(last)
                .when(view.edit, |buttons| {
                    buttons
                        .child(
                            lay::aside("mem-pane-tidy", memory::tidy_label())
                                .disabled(off || view.busy || view.project.tidy.is_empty())
                                .on_click(move |_, window, cx| {
                                    tidy.update(cx, |pane, cx| pane.tidy(window, cx))
                                }),
                        )
                        .child(lay::create("mem-new", tr("新建…")).disabled(off).on_click(
                            move |_, window, cx| add.update(cx, |pane, cx| pane.add(window, cx)),
                        ))
                })
                .child(pane::more(pane, view, off))
        });
        let back = Button::new("mem-back")
            .ghost()
            .small()
            .icon(ui::icon(IconName::ArrowLeft))
            .tooltip(tr("返回"))
            .on_click(cx.listener(|this, _, _, cx| this.home(cx)));
        let head = lay::back_head(
            back,
            head.name,
            head.note,
            h_flex().flex_none().children(buttons),
            cx,
        );
        v_flex().size_full().child(head).child(
            div()
                .flex_1()
                .min_h_0()
                .px(px(24.))
                .pb(px(16.))
                .child(pane.clone()),
        )
    }
}

/// 用着记忆的项目 `key` 的菜单里，行上的、页头的都有：和谁共用、不用了。
fn project_items(host: &Host, key: &str) -> [PopupMenuItem; 2] {
    let item = |id: &'static str, label: &'static str| {
        PopupMenuItem::element(move |_, _| div().id(id).test_support().child(label))
    };
    let (share, leave) = (
        (host.clone(), key.to_string()),
        (host.clone(), key.to_string()),
    );
    [
        item("mem-share", tr("与其他项目共用…")).on_click(move |_, window, cx| {
            let (host, key) = share.clone();
            dialogs::share(host, &key, window, cx)
        }),
        item("mem-leave", tr("不在此项目中使用")).on_click(move |_, window, cx| {
            let (host, key) = &leave;
            let ask = json!({ "key": key, "used": false });
            host.send(method::SWITCH, ask, window, cx)
        }),
    ]
}

impl Render for MemoryPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(key) = self.going.take() {
            let host = self.host.clone();
            let name = (self.shelf.iter().flat_map(|shelf| &shelf.projects))
                .find(|place| place.key == key)
                .map_or(String::new(), |place| place.name.clone());
            let ask = pane::At::Key(key);
            let pane = cx.new(|cx| Pane::new(host, ask, name, window, cx));
            let heard = cx.observe(&pane, |_, _, cx| cx.notify());
            self.open = Some((pane, heard));
        }
        let off = !self.host.live(cx);
        // 点开了别的主机上的一个
        let deep = |page: &Self| page.open.is_some() || page.going.is_some();
        if let Some(peer) = self.by.as_ref().and_then(|by| by.find(deep, cx)) {
            return peer.into_any_element();
        }
        let page = match self.open.as_ref().map(|(pane, _)| pane.clone()) {
            Some(pane) => self.render_one(&pane, off, cx),
            None => self.render_list(off, window, cx),
        };
        page.into_any_element()
    }
}
