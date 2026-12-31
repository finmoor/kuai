//! 标题栏占用左边的钟（原型 `docs/design/time-zone/`）：我的时间一直显示，窗口那台主机的时间不一样时跟在后面，
//! 点开看日期、星期和时区。窗口窄时收掉主机的。
//!
//! 看得见时每分钟画一次，顺带重新读系统的时区。

use std::time::Duration;

use fr_core::i18n::tr;
use fr_front::clock::{self as front, ClockRow, ClockView};
use fr_ssh::load::{self, OnScreen};
use fr_ui::app_state::AppState;
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 窗口窄于这么多时只显示我的
const ALONE_BELOW: f32 = 1060.;
/// 两只、一只占多宽，占用要早这么多收成只有竖条
const WIDTH: f32 = 170.;
const WIDTH_ALONE: f32 = 76.;
const POP_WIDTH: f32 = 286.;
const POP_RADIUS: f32 = 13.;

/// 弹层里点了「更改时区」。
pub struct ChangeZone;

pub struct HostClock {
    app: Entity<AppState>,
    /// 窗口那台主机（主机的键，本机是空串）
    host: String,
    open: bool,
    screen: OnScreen,
    ticking: Option<Task<()>>,
    _observe: Subscription,
}

impl EventEmitter<ChangeZone> for HostClock {}

fn view(app: &AppState, host: &str) -> ClockView {
    front::view(app.host_zone(host), fr_ui::clock::now().timestamp())
}

/// 标题栏里给钟留多宽。
pub fn room(app: &AppState, host: &str) -> f32 {
    match view(app, host).host {
        Some(_) => WIDTH,
        None => WIDTH_ALONE,
    }
}

impl HostClock {
    pub fn new(app: Entity<AppState>, host: String, cx: &mut Context<Self>) -> Self {
        // 主机连上了、断了，设置里换了时区
        let observe = cx.observe(&app, |_, _, cx| cx.notify());
        Self {
            app,
            host,
            open: false,
            screen: OnScreen::default(),
            ticking: None,
            _observe: observe,
        }
    }

    /// 窗口换到另一台主机。
    pub fn set_host(&mut self, host: String, cx: &mut Context<Self>) {
        self.host = host;
        self.open = false;
        cx.notify();
    }

    /// 看得见就每到整分画一次，不然停下。
    fn follow(&mut self, cx: &mut Context<Self>) {
        if !self.screen.yes() {
            self.ticking = None;
            return;
        }
        if self.ticking.is_some() {
            return;
        }
        self.ticking = Some(cx.spawn(async move |this, cx| {
            loop {
                let now = fr_ui::clock::now().timestamp_millis();
                let left = 60_000 - now.rem_euclid(60_000) + 20;
                (cx.background_executor())
                    .timer(Duration::from_millis(left as u64))
                    .await;
                let ticked = this.update(cx, |this, cx| {
                    let moved = fr_ui::clock::apply(&this.app.read(cx).settings);
                    match moved {
                        true => cx.refresh_windows(),
                        false => cx.notify(),
                    }
                });
                if ticked.is_err() {
                    return;
                }
            }
        }));
    }
}

/// 弹层里的一行：谁的、几点、哪天、哪个时区。
fn row(icon: IconName, one: &ClockRow, cx: &App) -> Div {
    let theme = cx.theme();
    let (muted, act) = (theme.muted_foreground, theme.link);
    h_flex()
        .h(px(28.))
        .mx(px(10.))
        .gap(px(10.))
        .text_size(ui::text_px(13.))
        .child(
            h_flex()
                .flex_none()
                .gap(px(8.))
                .text_color(muted)
                .child(Icon::new(icon).size(px(14.)).text_color(act))
                .child(one.who.clone()),
        )
        .child(
            div()
                .flex_none()
                .font_weight(FontWeight::MEDIUM)
                .child(one.time.clone()),
        )
        .child(div().flex_none().child(one.day.clone()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_right()
                .text_size(ui::text_px(12.))
                .text_color(muted)
                .child(one.zone.clone()),
        )
}

/// 「我的时间　14:34 上海 UTC+8」，有主机的再来一行。
fn said(view: &ClockView) -> String {
    let line = |title: &str, one: &ClockRow| format!("{title}　{} {}", one.time, one.zone);
    let mine = line(tr("我的时间"), &view.mine);
    match &view.host {
        Some(host) => format!("{mine}\n{}", line(tr("主机时间"), host)),
        None => mine,
    }
}

impl Render for HostClock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        load::on_screen(window, cx, |this| &mut this.screen, Self::follow);
        let wide = window.viewport_size().width >= px(ALONE_BELOW);
        let view = view(self.app.read(cx), &self.host);
        let theme = cx.theme();
        let act = theme.link;
        let color = match self.open {
            true => act,
            false => theme.muted_foreground,
        };
        let part = |icon: IconName, time: &str| {
            h_flex()
                .flex_none()
                .gap(px(6.))
                .child(Icon::new(icon).size(px(14.)).text_color(act))
                .child(div().text_color(color).child(time.to_string()))
        };
        let said = said(&view);
        let button = Button::new("host-clock")
            .ghost()
            .small()
            .h(px(28.))
            .px(px(9.))
            .rounded(px(8.))
            .accessibility_label(said.clone())
            .tooltip(said)
            .child(
                h_flex()
                    .gap(px(13.))
                    .text_size(ui::text_px(12.))
                    .child(part(IconName::Monitor, &view.mine.time))
                    .when(wide && view.host.is_some(), |line| {
                        line.child(part(IconName::Server, &view.host_time))
                    }),
            );
        let this = cx.entity().downgrade();
        let me = this.clone();
        Popover::new("host-clock-pop")
            .anchor(Anchor::TopRight)
            .open(self.open)
            .on_open_change(move |open, _, cx| {
                this.update(cx, |this, cx| {
                    this.open = *open;
                    cx.notify();
                })
                .ok();
            })
            .trigger(button)
            .w(px(POP_WIDTH))
            .px(px(8.))
            .py(px(6.))
            .rounded(px(POP_RADIUS))
            .content(move |_, _, cx| {
                let hover = cx.theme().list_hover;
                let muted = cx.theme().muted_foreground;
                let me = me.clone();
                v_flex()
                    .id("host-clock-rows")
                    .test_support()
                    .child(row(IconName::Monitor, &view.mine, cx))
                    .children((view.host.as_ref()).map(|host| row(IconName::Server, host, cx)))
                    .child(
                        h_flex()
                            .id("host-clock-change")
                            .test_support()
                            .mt(px(4.))
                            .h(px(30.))
                            .pl(px(10.))
                            .pr(px(9.))
                            .rounded(px(8.))
                            .cursor_pointer()
                            .text_size(ui::text_px(13.))
                            .hover(|s| s.bg(hover))
                            .child(div().flex_1().child(tr("更改时区")))
                            .child(
                                Icon::new(IconName::ChevronRight)
                                    .size(px(13.))
                                    .text_color(muted),
                            )
                            .on_click(move |_, _, cx| {
                                me.update(cx, |this, cx| {
                                    this.open = false;
                                    cx.emit(ChangeZone);
                                    cx.notify();
                                })
                                .ok();
                            }),
                    )
                    .child(fr_ui::floating::mark(px(POP_RADIUS)))
            })
    }
}
