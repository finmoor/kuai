//! 各台主机的占用（原型 `docs/design/visual-refresh/`）：标题栏右边是窗口那台的，三根竖条依次是 CPU、内存、
//! 磁盘，后面写数字，点开看细的；主机菜单里每行右边画它自己的（[`HostLoad::at`]）。
//!
//! 数由这台电脑的 kuaid 经到各台的链路去问（`system.watch` 带 `hosts`，主机的名单在它上面）：平时只问已经连着的，
//! 主机菜单开着时没连着的也去连。窗口看不见就不问。

use std::sync::Arc;

use fr_channel::Connection;
use fr_core::i18n::tr;
use fr_core::protocol::CAP_SYSTEM;
use fr_core::system::{AskHosts, HostInfo, HostsInfo, SystemInfo};
use fr_core::tf;
use fr_front::system::{self as front, InfoView};
use fr_ssh::load::{self, Bar, By, OnScreen};
use fr_ui::app_state::AppState;
use fr_ui::machines::LOCAL;
use fr_ui::marks::{self, Part};
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 窗口窄于这么多时标题栏里只留竖条
const BARE_BELOW: f32 = 1060.;
const POP_WIDTH: f32 = 328.;
const POP_RADIUS: f32 = 13.;

/// 弹层里点了「概览」。
pub struct ShowOverview;

pub struct HostLoad {
    app: Entity<AppState>,
    /// 窗口那台主机（主机的键，本机是空串）
    host: String,
    latest: Option<HostsInfo>,
    /// 主机菜单开着：没连着的也去连
    all: bool,
    /// 点开的弹层
    now: Option<Entity<HostNow>>,
    screen: OnScreen,
    /// 正在问；前面是从哪条连接问、问哪些，变了就重新开始
    reading: Option<((usize, AskHosts), Task<()>)>,
    _observe: Subscription,
}

impl EventEmitter<ShowOverview> for HostLoad {}

impl HostLoad {
    pub fn new(app: Entity<AppState>, host: String, cx: &mut Context<Self>) -> Self {
        // 本机的 kuaid 连上了、断了
        let observe = cx.observe(&app, |this, _, cx| this.follow(cx));
        Self {
            app,
            host,
            latest: None,
            all: false,
            now: None,
            screen: OnScreen::default(),
            reading: None,
            _observe: observe,
        }
    }

    /// 窗口换到另一台主机。
    pub fn set_host(&mut self, host: String, cx: &mut Context<Self>) {
        self.host = host;
        self.now = None;
        cx.notify();
    }

    /// 主机菜单打开、关上了。
    pub fn ask_all(&mut self, all: bool, cx: &mut Context<Self>) {
        self.all = all;
        self.follow(cx);
    }

    /// 主机 `host` 现在的样子；还没问到、不在名单里的没有。
    pub fn at(&self, host: &str) -> Option<&HostInfo> {
        (self.latest.as_ref()?.hosts.iter()).find(|one| one.host == host)
    }

    fn conn(&self, cx: &App) -> Option<Arc<Connection>> {
        (self.app.read(cx).live_conn(LOCAL)).filter(|conn| conn.can(CAP_SYSTEM))
    }

    /// 看得见就问，不然停下。
    fn follow(&mut self, cx: &mut Context<Self>) {
        let Some(conn) = self.conn(cx).filter(|_| self.screen.yes()) else {
            self.reading = None;
            return;
        };
        let ask = match self.all {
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

    fn open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.now = open.then(|| {
            let (app, host, load) = (self.app.clone(), self.host.clone(), cx.entity().downgrade());
            let brief = self.at(&self.host).and_then(|one| one.info.clone());
            cx.new(|cx| HostNow::new(app, host, brief, load, cx))
        });
        cx.notify();
    }
}

/// 一句话：「CPU 23%　内存 60%　磁盘 57%」。
pub fn said(info: Option<&InfoView>) -> String {
    let parts = marks::loads(info);
    let parts = parts.map(|one| format!("{} {}", one.name, load::percent(one.percent)));
    parts.join("　")
}

impl Render for HostLoad {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        load::on_screen(window, cx, |this| &mut this.screen, Self::follow);
        let info = (self.at(&self.host)).and_then(|one| Some(front::view(one.info.as_ref()?, "")));
        let Some(info) = info else {
            return div().into_any_element();
        };
        let clock = crate::host_clock::room(self.app.read(cx), &self.host);
        let bare = window.viewport_size().width < px(BARE_BELOW + clock);
        let theme = cx.theme();
        let (calm, warning) = match self.now.is_some() {
            true => (theme.link, theme.warning),
            false => (theme.muted_foreground, theme.warning),
        };
        let parts = marks::loads(Some(&info));
        let parts = parts.map(|one| {
            h_flex()
                .flex_none()
                .gap(px(6.))
                .child(marks::level(&one, 14., cx))
                .when(!bare, |part| {
                    part.child(
                        div()
                            .text_color(if one.high { warning } else { calm })
                            .child(load::percent(one.percent)),
                    )
                })
        });
        let button = Button::new("host-load")
            .ghost()
            .small()
            .h(px(28.))
            .map(|button| match bare {
                true => button.w(px(32.)).px(px(0.)),
                false => button.px(px(9.)),
            })
            .rounded(px(8.))
            .accessibility_label(said(Some(&info)))
            .tooltip(said(Some(&info)))
            .child(
                h_flex()
                    .gap(px(if bare { 3. } else { 13. }))
                    .text_size(ui::text_px(12.))
                    .children(parts),
            );
        let this = cx.entity().downgrade();
        let now = self.now.clone();
        Popover::new("host-load-pop")
            .anchor(Anchor::TopRight)
            .open(now.is_some())
            .on_open_change(move |open, _, cx| {
                this.update(cx, |this, cx| this.open(*open, cx)).ok();
            })
            .trigger(button)
            .w(px(POP_WIDTH))
            .px(px(8.))
            .pt(px(12.))
            .pb(px(6.))
            .rounded(px(POP_RADIUS))
            .content(move |_, _, _| {
                div()
                    .children(now.clone())
                    .child(fr_ui::floating::mark(px(POP_RADIUS)))
            })
            .into_any_element()
    }
}

/// 点开的弹层：窗口那台主机的占用、网络、平均负载和占用最多的进程。开着才有，约 2 秒一份。
struct HostNow {
    app: Entity<AppState>,
    host: String,
    /// 细的还没来时是标题栏那一份
    latest: Option<SystemInfo>,
    by: By,
    load: WeakEntity<HostLoad>,
    _reading: Task<()>,
}

impl HostNow {
    fn new(
        app: Entity<AppState>,
        host: String,
        brief: Option<SystemInfo>,
        load: WeakEntity<HostLoad>,
        cx: &mut Context<Self>,
    ) -> Self {
        let reading = load::watch(
            cx,
            |this: &Self, cx| {
                let conn = this.app.read(cx).live_conn(&this.host)?;
                conn.can(CAP_SYSTEM).then(|| conn.system_watch())
            },
            |this, sample: Option<SystemInfo>, cx| {
                if sample.is_some() {
                    this.latest = sample;
                    cx.notify();
                }
            },
        );
        Self {
            app,
            host,
            latest: brief,
            by: By::default(),
            load,
            _reading: reading,
        }
    }

    /// 一行：左边名称，右边写什么。
    fn line(id: &'static str, label: &'static str, value: String, cx: &App) -> Stateful<Div> {
        h_flex()
            .id(id)
            .min_h(px(25.))
            .gap(px(10.))
            .text_size(ui::text_px(13.))
            .text_color(cx.theme().muted_foreground)
            .child(div().flex_1().min_w_0().truncate().child(label))
            .child(div().flex_none().child(value))
    }
}

impl Render for HostNow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.app.read(cx).machine_name(&self.host);
        let info = (self.latest.as_ref()).map(|info| front::view(info, &name));
        let theme = cx.theme();
        let (muted, hover) = (theme.muted_foreground, theme.list_hover);
        let me = cx.entity().downgrade();
        let seg = load::by_seg(self.by, 24., cx, move |by, _, cx| {
            me.update(cx, |this, cx| {
                this.by = by;
                cx.notify();
            })
            .ok();
        });
        let mut bars = vec![
            Bar::new(Part::Cpu, "CPU", info.as_ref().and_then(|info| info.cpu)).value(
                info.as_ref()
                    .map_or(String::new(), |info| info.cores.clone()),
            ),
            Bar::meter(Part::Mem, tr("内存"), info.as_ref().map(|info| &info.mem)),
            Bar::meter(
                Part::Disk,
                tr("磁盘"),
                info.as_ref().and_then(|info| info.disk.as_ref()),
            )
            .tip(info.as_ref().map_or(String::new(), disks)),
        ];
        bars.extend((info.iter().flat_map(|info| &info.gpus)).map(|gpu| {
            Bar::new(Part::Gpu, tr("显卡"), gpu.percent)
                .value(gpu.mem.pair.clone())
                .tip(gpu.name.clone())
        }));
        let bars: Vec<AnyElement> = (bars.into_iter().enumerate())
            .map(|(index, bar)| bar.brief(index, cx))
            .collect();
        let inset = || v_flex().mx(px(10.));
        v_flex()
            .id("host-now")
            .test_support()
            .aria_label(tf!("{name} 的占用", name = &name))
            .child(
                h_flex()
                    .mx(px(10.))
                    .min_h(px(20.))
                    .gap(px(8.))
                    .text_size(ui::text_px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(ui::clipped("host-now-name", name).flex_1())
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(210.))
                            .truncate()
                            .text_size(ui::text_px(12.))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(muted)
                            .child(
                                info.as_ref()
                                    .map_or(String::new(), |info| info.brief.clone()),
                            ),
                    ),
            )
            .child(inset().mt(px(8.)).mb(px(4.)).children(bars))
            .children(info.as_ref().map(|info| {
                let flow = [(tr("下行"), &info.down), (tr("上行"), &info.up)]
                    .map(|(name, rate)| match rate.is_empty() {
                        true => format!("{name} —"),
                        false => format!("{name} {rate}"),
                    })
                    .join("　");
                let averages = (!info.load.is_empty()).then(|| {
                    Self::line("host-now-load", tr("平均负载"), info.load.join("　"), cx)
                        .tooltip(|window, cx| ui::tip(tr("最近 1、5、15 分钟"), window, cx))
                });
                inset()
                    .child(Self::line("host-now-net", tr("网络"), flow, cx))
                    .children(averages)
            }))
            .child(
                h_flex()
                    .mx(px(10.))
                    .mt(px(12.))
                    .mb(px(4.))
                    .h(px(26.))
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(tr("占用最多的进程")),
                    )
                    .child(seg),
            )
            .child(inset().child(load::processes(info.as_ref(), self.by, false, cx)))
            .child(
                h_flex()
                    .id("host-now-more")
                    .test_support()
                    .mt(px(8.))
                    .h(px(30.))
                    .pl(px(10.))
                    .pr(px(9.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .text_size(ui::text_px(13.))
                    .hover(|s| s.bg(hover))
                    .child(div().flex_1().child(tr("概览")))
                    .child(
                        Icon::new(IconName::ChevronRight)
                            .size(px(13.))
                            .text_color(muted),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        (this.load)
                            .update(cx, |load, cx| {
                                load.open(false, cx);
                                cx.emit(ShowOverview);
                            })
                            .ok();
                    })),
            )
    }
}

/// 每个分区一行。
fn disks(info: &InfoView) -> String {
    let lines = (info.disks.iter()).map(|disk| {
        format!(
            "{}　{}　{}",
            disk.name,
            disk.pair,
            load::percent(disk.percent)
        )
    });
    lines.collect::<Vec<_>>().join("\n")
}
