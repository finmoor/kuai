//! 主机页顶上的「已同步」和它的弹层：各台主机同步得怎么样、最近的更改，可逐台关闭。
//!
//! 一台主机一个点：和本机这份一样的实心，不一样（没连上、还没传到）的空心。不在工具栏上写「某台未连接」。
//! 状态问窗口那台的 kuaid（`sync.status`），主机表、同步的情况每变一次问一次，打开弹层时请它马上同步一次。

use chrono::{Local, TimeZone as _};
use fr_core::ledger::Class;
use fr_core::protocol::CAP_SYNC;
use fr_core::sync::Status;
use fr_core::sync_view;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Selectable};

use super::*;

/// 同步的情况（[`SshPage::sync`]）。
#[derive(Default)]
pub(super) struct Sync {
    status: Option<Status>,
    /// 按哪一版主机表、第几次变过的情况问的
    asked: Option<(u64, u64)>,
    _task: Option<Task<()>>,
}

impl SshPage {
    /// 主机表变了（或 `now`：打开了弹层）就重问同步的情况；`now` 还请 kuaid 马上同步一次。
    pub(super) fn sync_refresh(&mut self, now: bool, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let Some(seen) =
            (app.machine(&self.home)).map(|machine| (machine.store.version, machine.store.sync))
        else {
            return;
        };
        if !now && self.sync.asked == Some(seen) {
            return;
        }
        let Some(conn) = (app.ssh_conn(&self.home)).filter(|conn| conn.can(CAP_SYNC)) else {
            return;
        };
        self.sync.asked = Some(seen);
        let call = conn.sync_status(now);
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
        let rows = sync_view::rows(&store, &status, Class::Ssh);
        let theme = cx.theme();
        let (fg, muted, hover, ok) = (
            theme.foreground,
            theme.muted_foreground,
            theme.list_hover,
            theme.success,
        );
        let label = sync_view::label(&rows)?;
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
    let rows = sync_view::rows(&store, &status, Class::Ssh);
    let counts = sync_view::counts(&store, &status, Class::Ssh);
    let name_of = |machine: &str| {
        (rows.iter().find(|row| row.machine == machine))
            .map_or(String::new(), |row| row.name.clone())
    };
    let mut list = v_flex().px(px(6.)).pb(px(4.));
    for (index, row) in rows.iter().enumerate() {
        let sub = sync_view::sub(row, when);
        let (view, home, machine) = (view.clone(), home.clone(), row.machine.clone());
        let switch = Switch::new(("ssh-sync-on", index))
            .small()
            .checked(!row.off)
            .disabled(machine.is_empty())
            .on_click(move |on: &bool, _, cx| {
                let on = *on;
                (view.update(cx, |this, cx| {
                    (this.app).update(cx, |app, cx| {
                        app.set_sync(&home, Class::Ssh, &machine, on, cx)
                    })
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
    let changes = sync_view::changes(&store, &status, Class::Ssh, 4);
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
        for sync_view::Change { at, text, by } in changes {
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
