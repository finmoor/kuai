//! 标题栏右边的时间和占用（规范 `docs/design/titlebar-status/`）：一个按钮，窗口那台的占用是三根竖条，后面是我的时间；
//! 内存、磁盘快满时写出来。点开是两栏：左边我的时间、各台主机，右边选中那台的占用、网络和占用最多的进程
//! （[`detail`]）。主机菜单里每行右边的占用也从这里拿（[`HostStatus::at`]）。
//!
//! 各台的数由这台电脑的 kuaid 经到各台的链路去问（`system.watch` 带 `hosts`）：平时只问已经连着的，弹层、主机菜单开着时
//! 没连着的也去连。窗口看不见就不问。

mod detail;

use std::sync::Arc;
use std::time::Duration;

use fr_channel::Connection;
use fr_core::i18n::tr;
use fr_core::protocol::CAP_SYSTEM;
use fr_core::system::{AskHosts, HostInfo, HostState, HostsInfo};
use fr_core::zone::Zone;
use fr_front::clock::{self, HostTime};
use fr_front::system::{self as front, InfoView};
use fr_ssh::load::{self, OnScreen};
use fr_ui::app_state::AppState;
use fr_ui::machines::LOCAL;
use fr_ui::marks;
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use detail::Detail;

/// 弹层多宽：两栏，只有本机时一栏
const WIDE: f32 = 680.;
const SOLO: f32 = 400.;
/// 左边一栏
const LEFT: f32 = 258.;
const RADIUS: f32 = 13.;

/// 弹层里点了什么。
pub enum StatusEvent {
    /// 看主机的「概览」
    Overview(String),
    /// 去改时区
    Zone,
}

pub struct HostStatus {
    app: Entity<AppState>,
    /// 窗口那台主机（主机的键，本机是空串）
    host: String,
    latest: Option<HostsInfo>,
    /// 主机菜单开着：没连着的也去连
    all: bool,
    /// 标题栏放不下：快满的不写字
    tight: bool,
    /// 点开的弹层
    pop: Option<Entity<Pop>>,
    screen: OnScreen,
    /// 正在问；前面是从哪条连接问、问哪些，变了就重新开始
    reading: Option<((usize, AskHosts), Task<()>)>,
    ticking: Option<Task<()>>,
    _observe: Subscription,
}

impl EventEmitter<StatusEvent> for HostStatus {}

impl HostStatus {
    pub fn new(app: Entity<AppState>, host: String, cx: &mut Context<Self>) -> Self {
        // 本机的 kuaid、主机连上了、断了，设置里换了时区
        let observe = cx.observe(&app, |this, _, cx| {
            this.follow(cx);
            cx.notify();
        });
        Self {
            app,
            host,
            latest: None,
            all: false,
            tight: false,
            pop: None,
            screen: OnScreen::default(),
            reading: None,
            ticking: None,
            _observe: observe,
        }
    }

    /// 窗口换到另一台主机。
    pub fn set_host(&mut self, host: String, cx: &mut Context<Self>) {
        self.host = host;
        self.pop = None;
        self.follow(cx);
        cx.notify();
    }

    /// 主机菜单打开、关上了。
    pub fn ask_all(&mut self, all: bool, cx: &mut Context<Self>) {
        self.all = all;
        self.follow(cx);
    }

    /// 画标题栏以前说一声：放不放得下快满的字。
    pub fn set_tight(&mut self, tight: bool) {
        self.tight = tight;
    }

    /// 主机 `host` 现在的样子；还没问到、不在名单里的没有。
    pub fn at(&self, host: &str) -> Option<&HostInfo> {
        (self.latest.as_ref()?.hosts.iter()).find(|one| one.host == host)
    }

    fn view(&self, host: &str) -> Option<InfoView> {
        Some(front::view(self.at(host)?.info.as_ref()?, ""))
    }

    /// 主机 `host` 的时区：它自己报的，旧版的看连着的时候说过的。
    fn zone(&self, host: &str, cx: &App) -> Option<Zone> {
        let clock = (self.at(host)).and_then(|one| one.info.as_ref()?.clock.as_ref());
        (clock.map(Zone::of_clock)).or_else(|| self.app.read(cx).host_zone(host))
    }

    /// 快满的几项：「磁盘 93%」。
    pub fn hot(&self) -> Vec<String> {
        let parts = marks::loads(self.view(&self.host).as_ref());
        let parts = parts.into_iter().filter(|one| one.high);
        parts
            .map(|one| format!("{} {}", one.name, load::percent(one.percent)))
            .collect()
    }

    fn conn(&self, cx: &App) -> Option<Arc<Connection>> {
        (self.app.read(cx).live_conn(LOCAL)).filter(|conn| conn.can(CAP_SYSTEM))
    }

    /// 看得见就问，每到整分画一次；不然停下。
    fn follow(&mut self, cx: &mut Context<Self>) {
        match self.screen.yes() {
            true if self.ticking.is_none() => self.ticking = Some(Self::tick(cx)),
            true => {}
            false => self.ticking = None,
        }
        let Some(conn) = self.conn(cx).filter(|_| self.screen.yes()) else {
            self.reading = None;
            return;
        };
        let ask = match self.all || self.pop.is_some() {
            true => AskHosts::All,
            false => AskHosts::Linked,
        };
        let from = (Arc::as_ptr(&conn) as usize, ask);
        if (self.reading.as_ref()).is_some_and(|(now, _)| *now == from) {
            return;
        }
        let task = load::watch(
            cx,
            move |this: &Self, cx| Some(this.conn(cx)?.system_hosts(ask)),
            |this, sample: Option<HostsInfo>, cx| {
                if let Some(sample) = sample {
                    this.latest = Some(sample);
                    cx.notify();
                }
            },
        );
        self.reading = Some((from, task));
    }

    /// 每到整分画一次，顺带重新读系统的时区。
    fn tick(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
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
        })
    }

    fn open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.pop = open.then(|| {
            let status = cx.entity();
            cx.new(|cx| Pop::new(status, self.app.clone(), self.host.clone(), cx))
        });
        self.follow(cx);
        cx.notify();
    }
}

/// 一句话：「CPU 23%　内存 60%　磁盘 57%」。
pub fn said(info: Option<&InfoView>) -> String {
    let parts = marks::loads(info);
    let parts = parts.map(|one| format!("{} {}", one.name, load::percent(one.percent)));
    parts.join("　")
}

impl Render for HostStatus {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        load::on_screen(window, cx, |this| &mut this.screen, Self::follow);
        let mine = clock::mine(fr_ui::clock::now().timestamp());
        let info = self.view(&self.host);
        let theme = cx.theme();
        let color = match self.pop.is_some() {
            true => theme.link,
            false => theme.muted_foreground,
        };
        let warning = theme.warning;
        let mut tip = vec![format!("{} {}", mine.time, mine.zone)];
        tip.extend(info.as_ref().map(|info| said(Some(info))));
        let tip = tip.join("\n");
        let hot = match self.tight {
            true => Vec::new(),
            false => self.hot(),
        };
        let button = Button::new("host-status")
            .ghost()
            .small()
            .h(px(28.))
            .px(px(9.))
            .rounded(px(8.))
            .accessibility_label(tip.clone())
            .tooltip(tip)
            .child(
                h_flex()
                    .gap(px(9.))
                    .text_size(ui::text_px(12.))
                    .children((hot.into_iter()).map(|one| div().text_color(warning).child(one)))
                    .children(info.as_ref().map(|info| marks::gauge(Some(info), 14., cx)))
                    .child(
                        div()
                            .text_size(ui::text_px(13.))
                            .text_color(color)
                            .child(mine.time),
                    ),
            );
        let solo = (self.latest.as_ref()).is_none_or(|all| all.hosts.len() < 2);
        let (this, pop) = (cx.entity().downgrade(), self.pop.clone());
        let room = window.viewport_size().height - px(70.);
        Popover::new("host-status-pop")
            .anchor(Anchor::TopRight)
            .open(pop.is_some())
            .on_open_change(move |open, _, cx| {
                this.update(cx, |this, cx| this.open(*open, cx)).ok();
            })
            .trigger(button)
            .w(px(if solo { SOLO } else { WIDE }))
            .max_h(room)
            .p(px(8.))
            .rounded(px(RADIUS))
            .content(move |_, _, _| {
                div()
                    .children(pop.clone())
                    .child(fr_ui::floating::mark(px(RADIUS)))
            })
    }
}

/// 点开的弹层，开着才有。
struct Pop {
    status: Entity<HostStatus>,
    app: Entity<AppState>,
    /// 看着哪台；打开时是窗口那台
    one: String,
    detail: Entity<Detail>,
    _observe: Subscription,
}

impl Pop {
    fn new(
        status: Entity<HostStatus>,
        app: Entity<AppState>,
        host: String,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            _observe: cx.observe(&status, |_, _, cx| cx.notify()),
            detail: cx.new(|cx| Detail::new(app.clone(), status.downgrade(), host.clone(), cx)),
            status,
            app,
            one: host,
        }
    }

    fn pick(&mut self, host: String, cx: &mut Context<Self>) {
        if self.one == host {
            return;
        }
        let (app, status) = (self.app.clone(), self.status.downgrade());
        self.detail = cx.new(|cx| Detail::new(app, status, host.clone(), cx));
        self.one = host;
        cx.notify();
    }

    /// 我的时间，大字；时区那一行点了去「设置 › 常规」改。
    fn mine(&self, now: i64, cx: &App) -> Div {
        let mine = clock::mine(now);
        let theme = cx.theme();
        let (act, fg) = (theme.link, theme.foreground);
        let status = self.status.clone();
        h_flex()
            .gap(px(12.))
            .pt(px(8.))
            .px(px(10.))
            .pb(px(12.))
            .child(
                div()
                    .flex_none()
                    .text_size(ui::text_px(30.))
                    .line_height(ui::text_px(36.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(mine.time),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .items_start()
                    .text_size(ui::text_px(12.5))
                    .child(mine.day)
                    .child(
                        h_flex()
                            .id("host-status-zone")
                            .test_support()
                            .gap(px(3.))
                            .cursor_pointer()
                            .text_size(ui::text_px(12.))
                            .text_color(act)
                            .hover(|s| s.text_color(fg))
                            .tooltip(|window, cx| ui::tip(tr("更改时区"), window, cx))
                            .child(mine.zone)
                            .child(Icon::new(IconName::ChevronRight).size(px(11.)))
                            .on_click(move |_, _, cx| {
                                status.update(cx, |status, cx| {
                                    status.open(false, cx);
                                    cx.emit(StatusEvent::Zone);
                                });
                            }),
                    ),
            )
    }

    /// 一台主机：名称、时区，时间（差一天的写昨天、明天），占用；没连着的淡掉。
    fn row(&self, at: usize, host: &HostInfo, now: i64, cx: &mut Context<Self>) -> AnyElement {
        let status = self.status.read(cx);
        let on = host.state == HostState::On;
        let info = status.view(&host.host);
        let zone = status.zone(&host.host, cx).filter(|_| on);
        let time: Option<HostTime> = zone.map(|zone| clock::host(&zone, now));
        let sub = match (&time, on) {
            (Some(time), _) => time.place.clone(),
            (None, true) => String::new(),
            (None, false) => front::state(host.state).to_string(),
        };
        // 本机叫「本机」，同标题栏、主机菜单
        let name = match host.host == LOCAL {
            true => self.app.read(cx).machine_name(LOCAL),
            false => host.name.clone().into(),
        };
        let mut said = vec![name.to_string()];
        said.extend(time.as_ref().map(|time| time.time.clone()));
        said.push(sub.clone());
        let theme = cx.theme();
        let (muted, hover, current) = (
            theme.muted_foreground,
            theme.list_hover,
            theme.sidebar_accent,
        );
        let picked = self.one == host.host;
        let key = host.host.clone();
        h_flex()
            .id(("host-status-row", at))
            .test_support()
            .aria_label(said.join(" "))
            .flex_none()
            .min_h(px(48.))
            .gap(px(11.))
            .py(px(5.))
            .pl(px(10.))
            .pr(px(8.))
            .rounded(px(9.))
            .cursor_pointer()
            .map(|row| match picked {
                true => row.bg(current),
                false => row.hover(|s| s.bg(hover)),
            })
            .when(!on, |row| row.opacity(0.55))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        ui::clipped(("host-status-name", at), name)
                            .text_size(ui::text_px(13.))
                            .when(picked, |name| name.font_weight(FontWeight::MEDIUM)),
                    )
                    .when(!sub.is_empty(), |words| {
                        words.child(
                            div()
                                .truncate()
                                .text_size(ui::text_px(12.))
                                .text_color(muted)
                                .child(sub),
                        )
                    }),
            )
            .children(time.map(|time| {
                v_flex()
                    .flex_none()
                    .items_end()
                    .child(
                        div()
                            .text_size(ui::text_px(13.))
                            .map(|text| match time.same {
                                true => text.text_color(muted),
                                false => text.font_weight(FontWeight::MEDIUM),
                            })
                            .child(time.time),
                    )
                    .when(!time.off.is_empty(), |words| {
                        words.child(
                            div()
                                .text_size(ui::text_px(12.))
                                .text_color(muted)
                                .child(time.off),
                        )
                    })
            }))
            .child(match on {
                true => marks::gauge(info.as_ref(), 16., cx).into_any_element(),
                false => Icon::new(IconName::CloudOff)
                    .size(px(15.))
                    .flex_none()
                    .text_color(muted)
                    .into_any_element(),
            })
            .on_click(cx.listener(move |this, _, _, cx| this.pick(key.clone(), cx)))
            .into_any_element()
    }
}

impl Render for Pop {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = fr_ui::clock::now().timestamp();
        let hosts: Vec<HostInfo> =
            (self.status.read(cx).latest.as_ref()).map_or(Vec::new(), |all| all.hosts.clone());
        let line = cx.theme().border;
        let solo = hosts.len() < 2;
        // 只有一台、时间也和我的一样：不列
        let status = self.status.read(cx);
        let apart = |host: &HostInfo| {
            let zone = status.zone(&host.host, cx);
            zone.is_some_and(|zone| !clock::host(&zone, now).same)
        };
        let listed = !solo || hosts.iter().any(apart);
        let rows: Vec<AnyElement> = match listed {
            true => (hosts.iter().enumerate())
                .map(|(at, host)| self.row(at, host, now, cx))
                .collect(),
            false => Vec::new(),
        };
        let left = v_flex().child(self.mine(now, cx)).when(listed, |left| {
            left.child(
                v_flex()
                    .id("host-status-rows")
                    .test_support()
                    .gap(px(2.))
                    .max_h(px(370.))
                    .overflow_y_scroll()
                    .children(rows),
            )
        });
        match solo {
            true => v_flex()
                .child(
                    left.when(listed, |left| left.pb(px(8.)))
                        .border_b_1()
                        .border_color(line),
                )
                .child(self.detail.clone())
                .into_any_element(),
            false => h_flex()
                .items_stretch()
                .child(
                    left.flex_none()
                        .w(px(LEFT))
                        .pr(px(8.))
                        .border_r_1()
                        .border_color(line),
                )
                .child(div().flex_1().min_w_0().child(self.detail.clone()))
                .into_any_element(),
        }
    }
}
