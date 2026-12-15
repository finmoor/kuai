//! 主机页顶上的「已同步」和它的弹层：各台主机同步得怎么样、最近的更改，可逐台关闭。
//!
//! 一台主机一个点：和本机这份一样的实心，不一样（没连上、还没传到）的空心。不在工具栏上写「某台未连接」。
//! 状态问窗口那台的 kuaid（`ssh.sync.status`），主机表每变一次问一次，打开弹层时请它马上同步一次。

use chrono::{Local, TimeZone as _};
use fr_core::protocol::{CAP_SSH_SYNC, SyncStatus};
use fr_core::replica::{FORWARD, GROUP, HOST, KEY, SNIPPET, Stamp};
use fr_core::store::Store;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Selectable};

use super::*;

/// 同步的情况（[`SshPage::sync`]）。
#[derive(Default)]
pub(super) struct Sync {
    status: Option<SyncStatus>,
    /// 按哪一版主机表问的
    asked: Option<u64>,
    _task: Option<Task<()>>,
}

/// 弹层里的一台主机。
#[derive(Clone)]
struct Row {
    machine: String,
    name: String,
    /// 窗口的那台
    me: bool,
    /// 和本机这份一样
    synced: bool,
    /// 它最后一次更新状态的时刻（毫秒）；0 是从没同步过
    at: u64,
    off: bool,
}

impl SshPage {
    /// 主机表变了（或 `now`：打开了弹层）就重问同步的情况；`now` 还请 kuaid 马上同步一次。
    pub(super) fn sync_refresh(&mut self, now: bool, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let Some(version) = app.machine(&self.home).map(|machine| machine.store.version) else {
            return;
        };
        if !now && self.sync.asked == Some(version) {
            return;
        }
        let Some(conn) = app
            .ssh_conn(&self.home)
            .filter(|conn| conn.can(CAP_SSH_SYNC))
        else {
            return;
        };
        self.sync.asked = Some(version);
        let call = conn.ssh_sync_status(now);
        self.sync._task = Some(cx.spawn(async move |this, cx| {
            let status = call.await.ok();
            (this.update(cx, |this, cx| {
                this.sync.status = status;
                cx.notify();
            }))
            .ok();
        }));
    }

    /// 顶上的「已同步」；只有本机一台（没有别的主机参与）时不显示。
    pub(super) fn render_sync(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let status = self.sync.status.clone()?;
        let store = self.app.read(cx).machine(&self.home)?.store.clone();
        let rows = rows(&store, &status);
        if rows.len() < 2 {
            return None;
        }
        let theme = cx.theme();
        let (fg, muted, hover, ok) = (
            theme.foreground,
            theme.muted_foreground,
            theme.list_hover,
            theme.success,
        );
        let others = rows.iter().filter(|row| !row.me && !row.off);
        let label = match others.clone().any(|row| row.synced) || others.count() == 0 {
            true => tr("已同步"),
            false => tr("未同步"),
        };
        let dots =
            (rows.iter().filter(|row| !row.off)).map(|row| dot(row.me || row.synced, ok, muted));
        let pill = Pill {
            content: h_flex()
                .gap(px(4.))
                .children(dots)
                .child(div().ml(px(4.)).child(label))
                .into_any_element(),
            open: false,
            colors: (fg, muted, hover),
        };
        let view = cx.entity().downgrade();
        let opened = view.clone();
        let popover = Popover::new("ssh-sync")
            .anchor(Anchor::TopRight)
            .p_0()
            .on_open_change(move |open, _, cx| {
                if *open {
                    opened
                        .update(cx, |this, cx| this.sync_refresh(true, cx))
                        .ok();
                }
            })
            .trigger(pill)
            .content(move |_, _, cx| sync_popover(&view, cx));
        Some(popover.into_any_element())
    }
}

/// 同步按钮上的一个点：实心是已同步，空心是没有。
fn dot(full: bool, ok: Hsla, muted: Hsla) -> Div {
    let dot = div().size(px(7.)).rounded_full();
    match full {
        true => dot.bg(ok),
        false => dot.border_1().border_color(muted),
    }
}

/// 参与同步的各台：窗口的那台在前，别的按名称。名单里有、还没同步过的也列上。
fn rows(store: &Store, status: &SyncStatus) -> Vec<Row> {
    let name_of = |machine: &str, fallback: &str| {
        (store.servers.iter())
            .find(|server| server.machine.as_deref() == Some(machine))
            .map(|server| server.name.clone())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| fallback.to_string())
    };
    let mut rows: Vec<Row> = (store.replica.members.iter())
        .map(|(machine, member)| Row {
            machine: machine.clone(),
            name: name_of(machine, &member.name),
            me: *machine == status.me,
            synced: member.digest == status.digest,
            at: member.at,
            off: member.off,
        })
        .collect();
    for peer in &status.peers {
        let known = !peer.machine.is_empty() && rows.iter().any(|row| row.machine == peer.machine);
        if known {
            continue;
        }
        let name =
            (store.server(&peer.server).map(|server| server.name.clone())).unwrap_or_default();
        rows.push(Row {
            machine: peer.machine.clone(),
            name,
            me: false,
            synced: false,
            at: 0,
            off: false,
        });
    }
    if !rows.iter().any(|row| row.me) {
        rows.push(Row {
            machine: status.me.clone(),
            name: tr("本机").to_string(),
            me: true,
            synced: true,
            at: 0,
            off: false,
        });
    }
    rows.sort_by(|a, b| (!a.me, a.name.to_lowercase()).cmp(&(!b.me, b.name.to_lowercase())));
    rows
}

/// 毫秒时刻写成「刚刚」「14:05」「昨天 21:10」「12-13 09:00」。
fn when(ms: u64) -> String {
    let now = Local::now();
    let Some(at) = Local.timestamp_millis_opt(ms as i64).single() else {
        return String::new();
    };
    let ago = now.signed_duration_since(at);
    if ago.num_seconds() < 60 && ago.num_seconds() > -60 {
        return tr("刚刚").to_string();
    }
    let time = at.format("%H:%M").to_string();
    let days = now
        .date_naive()
        .signed_duration_since(at.date_naive())
        .num_days();
    match days {
        0 => time,
        1 => tf!("昨天 {time}", time),
        _ => at.format("%m-%d %H:%M").to_string(),
    }
}

/// 最近的更改：时刻、做了什么、在哪台（机器标识）。相邻的同一台、同一种、同一秒的合成一条。
fn changes(store: &Store) -> Vec<(u64, String, String)> {
    let name = |kind: &str, id: &str| -> Option<String> {
        match kind {
            HOST => store.host(id).map(|host| host.name.clone()),
            GROUP => store.group(id).map(|group| group.name.clone()),
            SNIPPET => {
                (store.snippets.iter().find(|item| item.id == id)).map(|item| item.name.clone())
            }
            FORWARD => {
                (store.forwards.iter().find(|item| item.id == id)).map(|item| item.name.clone())
            }
            KEY => store.key(id).map(|key| key.name.clone()),
            _ => None,
        }
    };
    // （时刻、机器、种类：0 添加 1 修改 2 删除 3 合并、名称）
    let mut all: Vec<(Stamp, u8, String)> = Vec::new();
    for (key, meta) in &store.replica.meta {
        let Some((kind, id)) = key.split_once(':') else {
            continue;
        };
        let Some(name) = name(kind, id) else {
            continue;
        };
        let latest = meta.latest().clone();
        let verb = if latest == *meta.born() { 0 } else { 1 };
        all.push((latest, verb, name));
    }
    for gone in store.replica.gone.values() {
        all.push((gone.at.clone(), 2, gone.name.clone()));
    }
    for merged in store.replica.merged.values() {
        all.push((merged.at.clone(), 3, merged.name.clone()));
    }
    all.sort_by(|a, b| b.0.cmp(&a.0));
    let mut out: Vec<(u64, String, String, u8, usize)> = Vec::new();
    for (stamp, verb, name) in all {
        if let Some(last) = out.last_mut()
            && last.2 == stamp.by
            && last.3 == verb
            && last.0.abs_diff(stamp.at) < 1000
        {
            last.4 += 1;
            continue;
        }
        if out.len() == 4 {
            break;
        }
        out.push((stamp.at, name, stamp.by, verb, 1));
    }
    (out.into_iter())
        .map(|(at, name, by, verb, n)| {
            let text = match (verb, n) {
                (0, 1) => tf!("添加 {name}", name),
                (1, 1) => tf!("修改 {name}", name),
                (2, 1) => tf!("删除 {name}", name),
                (3, 1) => tf!("合并 {name}", name),
                (0, n) => tf!("添加 {n} 项", n),
                (1, n) => tf!("修改 {n} 项", n),
                (2, n) => tf!("删除 {n} 项", n),
                (_, n) => tf!("合并重复 {n} 项", n),
            };
            (at, text, by)
        })
        .collect()
}

/// 弹层：数量、各台（带开关）、最近的更改。
fn sync_popover(view: &WeakEntity<SshPage>, cx: &mut App) -> AnyElement {
    let Some(page) = view.upgrade() else {
        return div().into_any_element();
    };
    let page = page.read(cx);
    let home = page.home.clone();
    let status = page.sync.status.clone().unwrap_or_default();
    let Some(store) = (page.app.read(cx).machine(&home)).map(|machine| machine.store.clone())
    else {
        return div().into_any_element();
    };
    let theme = cx.theme();
    let (muted, ok, border) = (theme.muted_foreground, theme.success, theme.border);
    let rows = rows(&store, &status);
    let mut counts = vec![tf!("{n} 台主机", n = store.hosts.len())];
    if !store.snippets.is_empty() {
        counts.push(tf!("{n} 条快捷命令", n = store.snippets.len()));
    }
    if !store.forwards.is_empty() {
        counts.push(tf!("{n} 条端口转发", n = store.forwards.len()));
    }
    if status.secrets > 0 {
        counts.push(tf!("{n} 个密码", n = status.secrets));
    }
    if !store.keys.is_empty() {
        counts.push(tf!("{n} 个密钥", n = store.keys.len()));
    }
    let name_of = |machine: &str| {
        (rows.iter().find(|row| row.machine == machine))
            .map_or(String::new(), |row| row.name.clone())
    };
    let mut list = v_flex().px(px(6.)).pb(px(4.));
    for (index, row) in rows.iter().enumerate() {
        let sub = match (row.me, row.off, row.synced, row.at) {
            (true, ..) => tr("本机").to_string(),
            (_, true, ..) => tr("已关闭").to_string(),
            (_, _, true, at) => tf!("已同步 · {time}", time = when(at)),
            (_, _, false, 0) => tr("未连接").to_string(),
            (_, _, false, at) => tf!("未连接 · 上次同步 {time}", time = when(at)),
        };
        let (view, home, machine) = (view.clone(), home.clone(), row.machine.clone());
        let switch = Switch::new(("ssh-sync-on", index))
            .small()
            .checked(!row.off)
            .disabled(machine.is_empty())
            .on_click(move |on: &bool, _, cx| {
                let off = !*on;
                (view.update(cx, |this, cx| {
                    (this.app).update(cx, |app, cx| app.set_sync_off(&home, &machine, off, cx))
                }))
                .ok();
            });
        list = list.child(
            h_flex()
                .gap(px(10.))
                .px(px(8.))
                .py(px(6.))
                .child(dot(row.me || row.synced, ok, muted).when(row.off, |dot| dot.opacity(0.4)))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(ui::text_px(13.5))
                                .truncate()
                                .child(row.name.clone()),
                        )
                        .child(
                            div()
                                .text_size(ui::text_px(12.))
                                .text_color(muted)
                                .child(sub),
                        ),
                )
                .child(switch),
        );
    }
    let changes = changes(&store);
    let log = (!changes.is_empty()).then(|| {
        let mut log = v_flex()
            .px(px(14.))
            .pt(px(8.))
            .pb(px(12.))
            .gap(px(6.))
            .border_t_1()
            .border_color(border)
            .child(
                div()
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
                    .child(tr("最近的更改")),
            );
        for (at, text, by) in changes {
            log = log.child(
                h_flex()
                    .gap(px(10.))
                    .text_size(ui::text_px(12.5))
                    .child(
                        div()
                            .w(px(84.))
                            .flex_none()
                            .text_color(muted)
                            .child(when(at)),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(text))
                    .child(div().flex_none().text_color(muted).child(name_of(&by))),
            );
        }
        log
    });
    v_flex()
        .w(px(340.))
        .child(
            div()
                .px(px(14.))
                .pt(px(12.))
                .pb(px(8.))
                .text_size(ui::text_px(12.5))
                .text_color(muted)
                .child(counts.join(" · ")),
        )
        .child(list)
        .children(log)
        .into_any_element()
}

/// 顶上的同步按钮（几个点加「已同步」）。
#[derive(IntoElement)]
struct Pill {
    content: AnyElement,
    open: bool,
    colors: (Hsla, Hsla, Hsla),
}

impl Selectable for Pill {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl RenderOnce for Pill {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let (fg, muted, hover) = self.colors;
        h_flex()
            .id("ssh-sync-pill")
            .flex_none()
            .h(px(32.))
            .px(px(10.))
            .rounded(px(8.))
            .cursor_pointer()
            .whitespace_nowrap()
            .text_size(ui::text_px(13.))
            .text_color(muted)
            .when(self.open, |el| el.bg(hover).text_color(fg))
            .hover(move |s| s.bg(hover).text_color(fg))
            .child(self.content)
    }
}
