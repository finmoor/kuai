//! 弹层右边：一台主机的占用、网络（延迟、网速和走势）、占用最多的进程。约 2 秒一份，丢掉就停；走势从打开时开始记。

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use fr_core::i18n::tr;
use fr_core::protocol::CAP_SYSTEM;
use fr_core::system::{HostState, Net, SystemInfo};
use fr_core::tf;
use fr_front::system::{self as front, InfoView};
use fr_ssh::load::{self, Bar, By};
use fr_ui::app_state::{AppState, ConnStatus};
use fr_ui::machines::LOCAL;
use fr_ui::marks::Part;
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{HostStatus, StatusEvent};

/// 走势记多少份（一分钟）
const KEPT: usize = 31;
/// 隔多久量一次延迟
const PING: Duration = Duration::from_secs(2);

pub(super) struct Detail {
    app: Entity<AppState>,
    status: WeakEntity<HostStatus>,
    host: String,
    /// 细的还没来时是列表那一份
    latest: Option<SystemInfo>,
    nets: VecDeque<Net>,
    /// 到这台主机一个来回；本机不量
    lag: Option<Duration>,
    by: By,
    _tasks: [Task<()>; 2],
}

impl Detail {
    pub(super) fn new(
        app: Entity<AppState>,
        status: WeakEntity<HostStatus>,
        host: String,
        cx: &mut Context<Self>,
    ) -> Self {
        // 没连着的悄悄连一次：要输密码的连不上，右边照写未连接
        cx.defer({
            let (app, host) = (app.clone(), host.clone());
            move |cx| app.update(cx, |app, cx| app.connect_quietly(&host, cx))
        });
        let reading = load::watch(
            cx,
            |this: &Self, cx| {
                let conn = this.app.read(cx).live_conn(&this.host)?;
                conn.can(CAP_SYSTEM).then(|| conn.system_watch())
            },
            |this, sample: Option<SystemInfo>, cx| {
                let Some(sample) = sample else { return };
                if let Some(net) = sample.net {
                    this.nets.push_back(net);
                    while this.nets.len() > KEPT {
                        this.nets.pop_front();
                    }
                }
                this.latest = Some(sample);
                cx.notify();
            },
        );
        let pinging = cx.spawn(async move |this, cx| {
            loop {
                let call = this.read_with(cx, |this, cx| {
                    let conn = this.app.read(cx).live_conn(&this.host);
                    conn.filter(|_| this.host != LOCAL).map(|conn| conn.ping())
                });
                let Ok(call) = call else { return };
                let lag = match call {
                    Some(call) => {
                        let from = Instant::now();
                        call.await.ok().map(|_| from.elapsed())
                    }
                    None => None,
                };
                let told = this.update(cx, |this, cx| {
                    this.lag = lag;
                    cx.notify();
                });
                if told.is_err() {
                    return;
                }
                cx.background_executor().timer(PING).await;
            }
        });
        Self {
            app,
            status,
            host,
            latest: None,
            nets: VecDeque::new(),
            lag: None,
            by: By::default(),
            _tasks: [reading, pinging],
        }
    }

    /// 一段的标题，右边放什么。
    fn head(text: &'static str, side: impl IntoElement, cx: &App) -> Div {
        h_flex()
            .mt(px(12.))
            .mb(px(4.))
            .h(px(26.))
            .gap(px(8.))
            .text_size(ui::text_px(12.))
            .text_color(cx.theme().muted_foreground)
            .child(div().flex_1().min_w_0().truncate().child(text))
            .child(side)
    }

    fn bars(info: &InfoView, cx: &App) -> Vec<AnyElement> {
        let mut bars = vec![
            Bar::new(Part::Cpu, "CPU", info.cpu).value(info.cores.clone()),
            Bar::meter(Part::Mem, tr("内存"), Some(&info.mem)),
            Bar::meter(Part::Disk, tr("磁盘"), info.disk.as_ref()).tip(disks(info)),
        ];
        bars.extend(info.gpus.iter().map(|gpu| {
            let heat = [gpu.mem.pair.clone(), gpu.temp.clone()];
            let heat: Vec<String> = heat.into_iter().filter(|one| !one.is_empty()).collect();
            Bar::new(Part::Gpu, tr("显卡"), gpu.percent)
                .value(heat.join("　"))
                .tip(gpu.name.clone())
        }));
        (bars.into_iter().enumerate())
            .map(|(index, bar)| bar.brief(index, cx))
            .collect()
    }

    /// 网速：名称、现在多快，下面是最近一分钟的走势。
    fn flow(
        &self,
        (id, icon, name): (&'static str, IconName, &'static str),
        rate: &str,
        part: Part,
        of: fn(&Net) -> u64,
        cx: &App,
    ) -> Stateful<Div> {
        let (muted, fg) = (cx.theme().muted_foreground, cx.theme().foreground);
        let color = part.color(false, cx);
        let points: Vec<u64> = self.nets.iter().map(of).collect();
        h_flex()
            .id(id)
            .relative()
            .flex_1()
            .min_w_0()
            .h(px(58.))
            .pt(px(7.))
            .px(px(11.))
            .items_start()
            .rounded(px(9.))
            .overflow_hidden()
            .bg(fg.opacity(0.05))
            .child(load::trend(&points, KEPT, color))
            .child(
                h_flex()
                    .flex_1()
                    .gap(px(5.))
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
                    .child(Icon::new(icon).size(px(13.)).text_color(color))
                    .child(name),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(ui::text_px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(match rate.is_empty() {
                        true => "—".to_string(),
                        false => rate.to_string(),
                    }),
            )
    }

    /// 没连着：为什么；`again`：再连一次。
    fn absent(&self, why: String, again: bool, cx: &mut Context<Self>) -> Div {
        let (app, host) = (self.app.clone(), self.host.clone());
        let busy = matches!(app.read(cx).status(&host), ConnStatus::Connecting);
        v_flex()
            .items_center()
            .gap(px(12.))
            .py(px(92.))
            .text_size(ui::text_px(12.5))
            .text_color(cx.theme().muted_foreground)
            .child(Icon::new(IconName::CloudOff).size(px(26.)))
            .child(div().max_w(px(300.)).text_center().child(why))
            .children(again.then(|| {
                Button::new("host-status-link")
                    .small()
                    .outline()
                    .label(tr("重新连接"))
                    .loading(busy)
                    .on_click(move |_, _, cx| {
                        app.update(cx, |app, cx| drop(app.connect_fresh(&host, cx)))
                    })
            }))
    }
}

impl Render for Detail {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let status = self.status.upgrade();
        let row = (status.as_ref()).and_then(|status| status.read(cx).at(&self.host).cloned());
        let app = self.app.read(cx);
        let name = match &row {
            Some(row) if !row.name.is_empty() && self.host != LOCAL => row.name.clone().into(),
            _ => app.machine_name(&self.host),
        };
        let on = app.live_conn(&self.host).is_some()
            || row.as_ref().is_some_and(|row| row.state == HostState::On);
        let brief = row.as_ref().and_then(|row| row.info.as_ref());
        let info = (self.latest.as_ref().or(brief)).map(|info| front::view(info, &name));
        let theme = cx.theme();
        let (muted, act, fg) = (theme.muted_foreground, theme.link, theme.foreground);
        let state = (row.as_ref()).map_or(tr("未连接"), |row| front::state(row.state));
        let sub = match (&info, on) {
            (Some(info), true) => info.brief.clone(),
            (None, true) => String::new(),
            (_, false) => state.to_string(),
        };
        let (weak, host) = (self.status.clone(), self.host.clone());
        let over = h_flex()
            .id("host-status-over")
            .test_support()
            .flex_none()
            .gap(px(3.))
            .cursor_pointer()
            .text_size(ui::text_px(12.))
            .text_color(act)
            .hover(|s| s.text_color(fg))
            .child(tr("概览"))
            .child(Icon::new(IconName::ChevronRight).size(px(11.)))
            .on_click(move |_, _, cx| {
                weak.update(cx, |status, cx| {
                    status.open(false, cx);
                    cx.emit(StatusEvent::Overview(host.clone()));
                })
                .ok();
            });
        let header = h_flex()
            .mb(px(8.))
            .gap(px(10.))
            .child(
                div()
                    .flex_none()
                    .max_w(px(160.))
                    .truncate()
                    .text_size(ui::text_px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name.clone()),
            )
            .child(
                ui::clipped("host-status-sys", sub)
                    .flex_1()
                    .text_size(ui::text_px(12.))
                    .text_color(muted),
            )
            .when(on, |head| head.child(over));
        let body = v_flex()
            .id("host-status-now")
            .test_support()
            .aria_label(tf!("{name} 的占用", name = &name))
            .pt(px(8.))
            .pl(px(18.))
            .pr(px(10.))
            .pb(px(6.))
            .child(header);
        if !on {
            // 停用的、太旧的再连也没有数
            let barred = (row.as_ref())
                .is_some_and(|row| matches!(row.state, HostState::Disabled | HostState::Old));
            let why = match row.map(|row| row.why).filter(|why| !why.is_empty()) {
                Some(why) => why,
                None if barred => state.to_string(),
                None => tr("连接后显示占用、网络和进程").to_string(),
            };
            return body.child(self.absent(why, !barred, cx));
        }
        let me = cx.entity().downgrade();
        let seg = load::by_seg(self.by, 24., cx, move |by, _, cx| {
            me.update(cx, |this, cx| {
                this.by = by;
                cx.notify();
            })
            .ok();
        });
        let lag = self.lag.map_or(String::new(), |lag| {
            tf!("延迟 {n} ms", n = lag.as_millis().max(1))
        });
        let none = InfoView::default();
        let shown = info.as_ref().unwrap_or(&none);
        let averages = (!shown.load.is_empty()).then(|| {
            h_flex()
                .id("host-status-load")
                .h(px(25.))
                .text_size(ui::text_px(12.5))
                .text_color(muted)
                .child(div().flex_1().child(tr("平均负载")))
                .child(div().text_color(fg).child(shown.load.join("　")))
                .tooltip(|window, cx| ui::tip(tr("最近 1、5、15 分钟"), window, cx))
        });
        let down = ("host-status-down", IconName::ArrowDownToLine, tr("下行"));
        let up = ("host-status-up", IconName::ArrowUpFromLine, tr("上行"));
        body.child(v_flex().children(Self::bars(shown, cx)))
            .children(averages)
            .child(Self::head(tr("网络"), div().flex_none().child(lag), cx))
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(self.flow(down, &shown.down, Part::Cpu, |net| net.down, cx))
                    .child(self.flow(up, &shown.up, Part::Mem, |net| net.up, cx)),
            )
            .child(Self::head(tr("占用最多的进程"), seg, cx))
            .child(load::processes(info.as_ref(), self.by, false, cx))
    }
}

/// 每个分区一行。
fn disks(info: &InfoView) -> String {
    let lines = (info.disks.iter()).map(|disk| {
        let used = load::percent(disk.percent);
        format!("{}　{}　{used}", disk.name, disk.pair)
    });
    lines.collect::<Vec<_>>().join("\n")
}
