//! 「管理此主机 → 概览」（原型 `docs/design/native-chat/design-demos/host-info.html`）：系统、CPU 曲线、内存、
//! 网络、磁盘、显卡、占用最多的进程。约 2 秒一份，看得见才读；CPU 曲线从打开时开始记，最多 5 分钟。
//!
//! 数由主机的 kuaid 量（`system.watch`），写成什么字在 [`fr_front::system`]，条和曲线的画法在 [`fr_ssh::load`]。

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use fr_core::i18n::tr;
use fr_core::protocol::CAP_SYSTEM;
use fr_core::system::SystemInfo;
use fr_front::system::{GpuView, InfoView};
use fr_ssh::load::{self, Bar, By, OnScreen, Past};
use fr_ui::app_state::AppState;
use fr_ui::ui;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 右边这一块窄于这么多时排成一栏
const STACK_BELOW: f32 = 740.;
/// 纵轴的刻度占的宽度
const SCALE: f32 = 36.;

pub struct OverviewPage {
    app: Entity<AppState>,
    /// 哪台主机
    key: String,
    latest: Option<SystemInfo>,
    past: Past,
    by: By,
    /// 指着曲线的哪里（0～1）
    aim: Option<f32>,
    plot: Rc<Cell<Bounds<Pixels>>>,
    screen: OnScreen,
    /// 正在读；前面是从哪条连接读
    reading: Option<(usize, Task<()>)>,
    _observe: Subscription,
}

impl OverviewPage {
    pub fn new(app: Entity<AppState>, key: &str, cx: &mut Context<Self>) -> Self {
        // 连上了、断开了
        let observe = cx.observe(&app, |this, _, cx| {
            this.follow(cx);
            cx.notify();
        });
        Self {
            app,
            key: key.to_string(),
            latest: None,
            past: Past::default(),
            by: By::default(),
            aim: None,
            plot: Rc::new(Cell::new(Bounds::default())),
            screen: OnScreen::default(),
            reading: None,
            _observe: observe,
        }
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    /// 看得见、连着就读，不然停下。
    fn follow(&mut self, cx: &mut Context<Self>) {
        let conn = (self.app.read(cx).live_conn(&self.key))
            .filter(|conn| self.screen.yes() && conn.can(CAP_SYSTEM));
        let Some(conn) = conn else {
            self.reading = None;
            return;
        };
        let from = Arc::as_ptr(&conn) as usize;
        if (self.reading.as_ref()).is_some_and(|(now, _)| *now == from) {
            return;
        }
        let task = load::watch(
            cx,
            |this: &Self, cx| Some(this.app.read(cx).live_conn(&this.key)?.system_watch()),
            |this, sample: Option<SystemInfo>, cx| {
                if let Some(sample) = sample {
                    this.past.keep(sample.cpu.percent);
                    this.latest = Some(sample);
                    cx.notify();
                }
            },
        );
        self.reading = Some((from, task));
    }

    fn cpu(&self, info: Option<&InfoView>, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (fg, muted, border, popover) = (
            theme.foreground,
            theme.muted_foreground,
            theme.border,
            theme.popover,
        );
        let (dim, line) = (ui::tones(cx).dim, ui::tones(cx).line_strong);
        let model = info.map_or_else(String::new, |info| info.cpu_model.clone());
        let head = head("CPU", cx)
            .child(
                ui::clipped("overview-cpu-model", model)
                    .flex_1()
                    .text_size(ui::text_px(12.))
                    .text_color(muted),
            )
            .child(
                div()
                    .flex_none()
                    .min_w(px(52.))
                    .text_right()
                    .text_size(ui::text_px(20.))
                    .line_height(px(24.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(load::percent(info.and_then(|info| info.cpu))),
            );
        let scale = |label: &'static str| {
            div()
                .absolute()
                .left(px(-SCALE))
                .mt(px(-7.))
                .line_height(px(14.))
                .text_size(ui::text_px(11.))
                .text_color(dim)
                .child(label)
        };
        let grid = || div().absolute().left_0().w_full().h(px(1.)).bg(border);
        let near = self.aim.and_then(|aim| self.past.near(aim));
        let aimed = near.map(|near| {
            let tip = div()
                .absolute()
                .top(px(-3.))
                .mx(px(7.))
                .px(px(7.))
                .py(px(2.))
                .rounded(px(5.))
                .bg(popover)
                .shadow_md()
                .whitespace_nowrap()
                .text_size(ui::text_px(12.))
                .line_height(px(17.))
                .text_color(fg)
                .child(near.text)
                // 在右边时写在线的左边，不出这一格
                .map(|tip| match near.x > 0.6 {
                    true => tip.right(relative(1. - near.x)),
                    false => tip.left(relative(near.x)),
                });
            let cross = div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(relative(near.x))
                .w(px(1.))
                .bg(muted);
            [cross, tip]
        });
        let measure = {
            let plot = self.plot.clone();
            canvas(move |bounds, _, _| plot.set(bounds), |_, _, _, _| {})
                .absolute()
                .inset_0()
        };
        let plot = div()
            .id("overview-cpu")
            .aria_label(format!(
                "CPU {}",
                load::percent(info.and_then(|info| info.cpu))
            ))
            .test_support()
            .relative()
            .flex_1()
            .min_h(px(74.))
            .mt(px(10.))
            .mb(px(8.))
            .ml(px(SCALE))
            .border_b_1()
            .border_color(line)
            .child(measure)
            .child(grid().top_0())
            .child(grid().top(relative(0.5)))
            .child(scale("100%").top_0())
            .child(scale("50%").top(relative(0.5)))
            .child(self.past.draw(cx))
            .children(aimed.into_iter().flatten())
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let plot = this.plot.get();
                let aim = (event.position.x - plot.left()) / plot.size.width.max(px(1.));
                this.aim = Some(aim.clamp(0., 1.));
                cx.notify();
            }))
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                if !inside && this.aim.take().is_some() {
                    cx.notify();
                }
            }));
        let averages = info.filter(|info| !info.load.is_empty()).map(|info| {
            h_flex()
                .id("overview-load")
                .flex_none()
                .h(px(22.))
                .gap(px(6.))
                .text_size(ui::text_px(12.5))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(muted)
                        .child(tr("平均负载")),
                )
                .children((info.load.iter()).map(|one| {
                    div()
                        .flex_none()
                        .min_w(px(42.))
                        .text_right()
                        .child(one.clone())
                }))
                .tooltip(|window, cx| ui::tip(tr("最近 1、5、15 分钟"), window, cx))
        });
        tile(cx).child(head).child(plot).children(averages)
    }

    fn memory(info: Option<&InfoView>, cx: &App) -> Div {
        let used = Bar::meter(tr("已用"), info.map(|info| &info.mem));
        let swap = (info.and_then(|info| info.swap.as_ref()))
            .map(|swap| Bar::meter(swap.name.clone(), Some(swap)).wide(1, LABEL, cx));
        tile(cx)
            .child(head(tr("内存"), cx))
            .child(used.wide(0, LABEL, cx))
            .children(swap)
    }

    fn network(info: Option<&InfoView>, cx: &App) -> Div {
        tile(cx).child(
            head(tr("网络"), cx)
                .justify_between()
                .child(load::flow(info, cx)),
        )
    }

    fn disks(info: Option<&InfoView>, cx: &App) -> Div {
        // 分区名长短不一：各条从同一处开始
        let longest = (info.iter().flat_map(|info| &info.disks))
            .map(|disk| disk.name.chars().count())
            .max();
        let label = (longest.unwrap_or(0) as f32 * 8.).clamp(40., 120.);
        let bars: Vec<AnyElement> = match info {
            Some(info) => (info.disks.iter().enumerate())
                .map(|(index, disk)| {
                    Bar::meter(disk.name.clone(), Some(disk))
                        .path()
                        .wide(index, label, cx)
                })
                .collect(),
            None => vec![Bar::meter("", None).wide(0, label, cx)],
        };
        tile(cx).child(head(tr("磁盘"), cx)).children(bars)
    }

    fn gpu(index: usize, gpu: &GpuView, cx: &App) -> Div {
        let muted = cx.theme().muted_foreground;
        tile(cx)
            .child(
                head(tr("显卡"), cx)
                    .child(
                        ui::clipped(("overview-gpu", index), gpu.name.clone())
                            .flex_1()
                            .text_size(ui::text_px(12.))
                            .text_color(muted),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(ui::text_px(12.5))
                            .child(gpu.temp.clone()),
                    ),
            )
            .child(
                div()
                    .id(("overview-gpu-bars", index))
                    .child(Bar::new(tr("占用"), gpu.percent).wide(0, LABEL, cx))
                    .child(Bar::meter(gpu.mem.name.clone(), Some(&gpu.mem)).wide(1, LABEL, cx)),
            )
    }

    fn top(&self, info: Option<&InfoView>, cx: &mut Context<Self>) -> Div {
        let me = cx.entity().downgrade();
        let seg = load::by_seg(self.by, 24., cx, move |by, _, cx| {
            me.update(cx, |this, cx| {
                this.by = by;
                cx.notify();
            })
            .ok();
        });
        tile(cx)
            .child(head(tr("占用最多的进程"), cx).justify_between().child(seg))
            .child(load::processes(info, self.by, true, cx))
    }
}

/// 一格里各条名称的宽度
const LABEL: f32 = 52.;

/// 一格。
fn tile(cx: &App) -> Div {
    let theme = cx.theme();
    v_flex()
        .min_w_0()
        .px(px(14.))
        .pt(px(11.))
        .pb(px(10.))
        .rounded(px(10.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.sidebar)
}

/// 一格顶上的一行：名称，后面接着放别的。
fn head(name: &'static str, _: &App) -> Div {
    h_flex().flex_none().min_h(px(24.)).gap(px(10.)).child(
        div()
            .flex_none()
            .text_size(ui::text_px(14.))
            .font_weight(FontWeight::MEDIUM)
            .child(name),
    )
}

impl Render for OverviewPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        load::on_screen(window, cx, |this| &mut this.screen, Self::follow);
        let muted = cx.theme().muted_foreground;
        let app = self.app.read(cx);
        let live = app.live_conn(&self.key).is_some();
        let viewport = f32::from(window.viewport_size().width);
        let side = fr_ui::side_split::sidebar_open(&app.settings.layout, viewport);
        let stacked = viewport - side < STACK_BELOW;
        let name = app.machine_name(&self.key);
        let info = (self.latest.as_ref()).map(|info| fr_front::system::view(info, &name));
        let info = info.as_ref();
        let system = match info {
            Some(info) => info.system.join(" · "),
            None => tr("正在读取…").to_string(),
        };
        let title = h_flex()
            .items_baseline()
            .gap(px(8.))
            .child(
                div()
                    .flex_none()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("概览")),
            )
            .when(live, |title| {
                title.child(
                    ui::clipped("overview-system", system)
                        .flex_1()
                        .text_xs()
                        .text_color(muted),
                )
            });
        let page = v_flex().id("host-overview").gap(px(12.)).child(title);
        if !live {
            return page.child(div().text_sm().text_color(muted).child(tr("主机未连接")));
        }
        let cpu = self.cpu(info, cx);
        let (memory, network) = (Self::memory(info, cx), Self::network(info, cx));
        let disks = Self::disks(info, cx);
        let gpus = (info.iter().flat_map(|info| info.gpus.iter().enumerate()))
            .map(|(index, gpu)| Self::gpu(index, gpu, cx))
            .collect::<Vec<_>>();
        let top = self.top(info, cx);
        if stacked {
            return page
                .child(cpu)
                .child(memory)
                .child(network)
                .child(disks)
                .children(gpus)
                .child(top);
        }
        // 两栏一样宽；CPU 和「内存、网络」一样高
        let row = || h_flex().items_stretch().gap(px(12.));
        let column = || v_flex().flex_1().min_w_0().gap(px(12.));
        page.child(
            row().child(column().child(cpu.flex_1())).child(
                column()
                    .child(memory)
                    .child(network.flex_1().justify_center()),
            ),
        )
        .child(
            row()
                .child(column().child(top))
                .child(column().child(disks).children(gpus)),
        )
    }
}
