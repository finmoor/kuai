//! 「管理此主机 → 概览」（规范 `docs/design/host-overview/`）：上面三张走势（[`charts`]），下面左边是谁在占着
//! （[`who`]：会话、进程、端口），右边磁盘、显卡、此主机。看得见才读。
//!
//! 数由主机的 kuaid 量（`system.watch`、`system.trend`、`system.uses`），写成什么字、怎么合并排序在
//! [`fr_front::system`]、[`fr_front::uses`]。

mod charts;
mod who;

use std::sync::Arc;
use std::time::{Duration, Instant};

use fr_channel::Connection;
use fr_core::i18n::tr;
use fr_core::protocol::{CAP_SYSTEM, CAP_USES};
use fr_core::system::{Span, SystemInfo, Trend, Uses};
use fr_front::system::{GpuView, HostFact, InfoView, Meter};
use fr_front::uses::{self, Look, TrendView, UsesView};
use fr_ssh::load::{self, OnScreen};
use fr_term::term_board::{TermBoard, TermId};
use fr_ui::app_state::AppState;
use fr_ui::machines::LOCAL;
use fr_ui::marks::Part;
use fr_ui::ui::{self, Faces as _};
use fr_ui::{lay, prefs};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use who::Tab;

/// 右边这一块窄于这么多时，磁盘、显卡、此主机排到下面
const STACK_BELOW: f32 = 850.;
/// 再窄，走势排成一列
const THIN_BELOW: f32 = 560.;
/// 内容最宽多少
const WIDEST: f32 = 1560.;
/// 右边一栏
const SIDE: f32 = 292.;
/// 隔多久量一次延迟
const PING: Duration = Duration::from_secs(2);
/// 走势没要到，隔多久再要
const RETRY: Duration = Duration::from_secs(15);

pub enum OverviewEvent {
    /// 去这个会话
    Session(TermId),
}

pub struct OverviewPage {
    app: Entity<AppState>,
    board: Entity<TermBoard>,
    /// 哪台主机
    key: String,
    latest: Option<SystemInfo>,
    /// 到这台主机一个来回；本机不量
    lag: Option<Duration>,
    span: Span,
    trend: Trend,
    /// 照 `trend` 排好的
    lines: TrendView,
    /// 指着走势的哪里（0～1），三张图一起
    aim: Option<f32>,
    tab: Tab,
    look: Look,
    /// 最近一份，和它是不是全部进程
    uses: Option<(Uses, bool)>,
    /// 照 `uses`、`look` 排好的
    seen: UsesView,
    search: Entity<InputState>,
    /// 进程、端口两栏滚到哪
    rolled: UniformListScrollHandle,
    screen: OnScreen,
    /// 正在读；前面是从哪条连接读
    reading: Option<(usize, Reading)>,
    _subs: [Subscription; 2],
}

/// 丢掉就停。
struct Reading {
    _system: Task<()>,
    _ping: Option<Task<()>>,
    trend: Option<Task<()>>,
    uses: Option<Task<()>>,
}

impl EventEmitter<OverviewEvent> for OverviewPage {}

impl OverviewPage {
    pub fn new(
        app: Entity<AppState>,
        board: Entity<TermBoard>,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // 连上了、断开了
        let observe = cx.observe(&app, |this, _, cx| {
            this.follow(cx);
            cx.notify();
        });
        let search = cx.new(|cx| InputState::new(window, cx));
        let typed = cx.subscribe(&search, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.look.query = input.read(cx).value().to_string();
                this.rolled = UniformListScrollHandle::new();
                this.arrange(cx);
            }
        });
        let mut page = Self {
            app,
            board,
            key: key.to_string(),
            latest: None,
            lag: None,
            span: Span::default(),
            trend: Trend::default(),
            lines: TrendView::default(),
            aim: None,
            tab: Tab::default(),
            look: Look::default(),
            uses: None,
            seen: UsesView::default(),
            search,
            rolled: UniformListScrollHandle::new(),
            screen: OnScreen::default(),
            reading: None,
            _subs: [observe, typed],
        };
        page.draw_lines();
        page
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    fn conn(&self, cx: &App) -> Option<Arc<Connection>> {
        self.app.read(cx).live_conn(&self.key)
    }

    /// 看得见、连着就读，不然停下。
    fn follow(&mut self, cx: &mut Context<Self>) {
        let conn = self
            .conn(cx)
            .filter(|conn| self.screen.yes() && conn.can(CAP_SYSTEM));
        let Some(conn) = conn else {
            self.reading = None;
            return;
        };
        let from = Arc::as_ptr(&conn) as usize;
        if (self.reading.as_ref()).is_some_and(|(now, _)| *now == from) {
            return;
        }
        let system = load::watch(
            cx,
            |this: &Self, cx| Some(this.conn(cx)?.system_watch()),
            |this, sample: Option<SystemInfo>, cx| {
                let Some(sample) = sample else { return };
                let total = |info: &SystemInfo| info.mem.total;
                let told = this.latest.as_ref().map(total) != Some(total(&sample));
                this.latest = Some(sample);
                if told {
                    this.draw_lines();
                }
                cx.notify();
            },
        );
        let reading = Reading {
            _system: system,
            _ping: (self.key != LOCAL).then(|| Self::ping(cx)),
            trend: None,
            uses: None,
        };
        self.reading = Some((from, reading));
        if conn.can(CAP_USES) {
            self.read_trend(cx);
            self.read_uses(cx);
        }
    }

    fn ping(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(call) = this.read_with(cx, |this, cx| this.conn(cx).map(|one| one.ping()))
                else {
                    return;
                };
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
        })
    }

    /// 要走势：来了新的点再要一次。
    fn read_trend(&mut self, cx: &mut Context<Self>) {
        let span = self.span;
        let task = cx.spawn(async move |this, cx| {
            loop {
                let Ok(call) = this.read_with(cx, |this, cx| {
                    this.conn(cx).map(|conn| conn.system_trend(span))
                }) else {
                    return;
                };
                let trend = match call {
                    Some(call) => call.await.ok(),
                    None => None,
                };
                let wait = match &trend {
                    Some(_) => Duration::from_millis(uses::again(span)),
                    None => RETRY,
                };
                let told = this.update(cx, |this, cx| {
                    if let Some(trend) = trend {
                        this.trend = trend;
                        this.draw_lines();
                        cx.notify();
                    }
                });
                if told.is_err() {
                    return;
                }
                cx.background_executor().timer(wait).await;
            }
        });
        if let Some((_, reading)) = &mut self.reading {
            reading.trend = Some(task);
        }
    }

    /// 读谁在占着：看着「进程」才要全部进程。
    fn read_uses(&mut self, cx: &mut Context<Self>) {
        let all = self.tab == Tab::Procs;
        let task = load::watch(
            cx,
            move |this: &Self, cx| Some(this.conn(cx)?.system_uses(all)),
            move |this, sample: Option<Uses>, cx| {
                if let Some(sample) = sample {
                    this.uses = Some((sample, all));
                    this.arrange(cx);
                }
            },
        );
        if let Some((_, reading)) = &mut self.reading {
            reading.uses = Some(task);
        }
    }

    fn set_span(&mut self, span: Span, cx: &mut Context<Self>) {
        self.span = span;
        self.read_trend(cx);
        cx.notify();
    }

    fn draw_lines(&mut self) {
        let total = self.latest.as_ref().map_or(0, |info| info.mem.total);
        // 换了范围、新的还没来：照原来那份的间隔写
        let span = (Span::ALL.into_iter())
            .find(|span| span.every() == self.trend.every)
            .unwrap_or(self.span);
        self.lines = uses::trend(&self.trend, span, total);
    }

    fn chosen_span(&self, cx: &mut Context<Self>) -> Div {
        let segs = Span::ALL.into_iter().enumerate().map(|(index, span)| {
            let on = self.span == span;
            ui::seg(("overview-span", index), uses::span_name(span), on, cx)
                .test_support()
                .when(!on, |seg| {
                    seg.on_click(cx.listener(move |this, _, _, cx| this.set_span(span, cx)))
                })
        });
        ui::segs(cx).children(segs.collect::<Vec<_>>())
    }

    // ---------- 右边 ----------

    /// 一条：名称、写着什么、百分之几，下面是横条。
    fn meter(
        part: Part,
        name: &str,
        note: &str,
        percent: Option<u32>,
        high: bool,
        cx: &App,
    ) -> Div {
        let theme = cx.theme();
        let (muted, warning) = (theme.muted_foreground, theme.warning);
        let filled = percent.unwrap_or(0).min(100) as f32 / 100.;
        v_flex()
            .py(px(5.))
            .gap(px(5.))
            .child(
                h_flex()
                    .gap(px(10.))
                    .text_size(ui::text_px(12.5))
                    .child(div().flex_1().min_w_0().truncate().child(name.to_string()))
                    .child(
                        div()
                            .flex_none()
                            .whitespace_nowrap()
                            .text_size(ui::text_px(12.))
                            .text_color(if high { warning } else { muted })
                            .child(note.to_string()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .min_w(px(34.))
                            .text_right()
                            .when(high, |el| el.text_color(warning))
                            .child(load::percent(percent)),
                    ),
            )
            .child(
                div()
                    .h(px(5.))
                    .rounded(px(2.5))
                    .bg(theme.foreground.opacity(0.14))
                    .overflow_hidden()
                    .child(
                        div()
                            .h_full()
                            .w(relative(filled))
                            .rounded(px(2.5))
                            .bg(part.color(high, cx)),
                    ),
            )
    }

    fn disks(info: Option<&InfoView>, cx: &App) -> Div {
        let none = Meter::default();
        let bars: Vec<&Meter> = match info {
            Some(info) => info.disks.iter().collect(),
            None => vec![&none],
        };
        tile(cx)
            .child(head(tr("磁盘")))
            .children(bars.into_iter().map(|disk| {
                Self::meter(
                    Part::Disk,
                    &disk.name,
                    &disk.free,
                    disk.percent,
                    disk.high,
                    cx,
                )
            }))
    }

    fn gpu(index: usize, gpu: &GpuView, cx: &App) -> Div {
        let muted = cx.theme().muted_foreground;
        let (name, mem) = (gpu.name.clone(), &gpu.mem);
        tile(cx)
            .child(
                head(tr("显卡"))
                    .child(
                        ui::clipped(("overview-gpu", index), name)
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
            .child(Self::meter(
                Part::Gpu,
                tr("占用"),
                "",
                gpu.percent,
                false,
                cx,
            ))
            .child(Self::meter(
                Part::Gpu,
                &mem.name,
                &mem.pair,
                mem.percent,
                mem.high,
                cx,
            ))
    }

    /// 「此主机」的一项：名称在左，写什么靠右。
    fn fact(index: usize, fact: &HostFact, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let (muted, act) = (theme.muted_foreground, theme.link);
        let values = fact.values.iter().enumerate().map(|(at, value)| {
            let text = ui::clipped(("overview-fact-value", index * 16 + at), value.clone());
            let text = text.max_w_full().text_right();
            match fact.copy {
                false => text.into_any_element(),
                true => {
                    let copied = value.clone();
                    text.test_support()
                        .font_family(fr_ui::fonts::mono())
                        .cursor_pointer()
                        .hover(|s| s.text_color(act))
                        .on_click(move |_, window, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                            window.push_notification(ui::done_note(tr("已复制")), cx);
                        })
                        .into_any_element()
                }
            }
        });
        let tip = fact.tip.clone();
        h_flex()
            .id(("overview-fact", index))
            .items_start()
            .gap(px(12.))
            .py(px(4.))
            .text_size(ui::text_px(12.5))
            .line_height(px(19.))
            .child(
                div()
                    .flex_none()
                    .min_w(px(56.))
                    .text_color(muted)
                    .child(fact.name.clone()),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .items_end()
                    .children(values)
                    .when(!fact.note.is_empty(), |el| {
                        el.child(
                            div()
                                .text_size(ui::text_px(12.))
                                .line_height(px(16.))
                                .text_color(muted)
                                .child(fact.note.clone()),
                        )
                    }),
            )
            .when(!tip.is_empty(), |row| {
                row.tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
            })
            .into_any_element()
    }

    fn host(&self, info: Option<&InfoView>, version: String, cx: &App) -> Div {
        let one = |name: &str, value: String| HostFact {
            name: name.into(),
            values: vec![value],
            ..Default::default()
        };
        let mut facts = info.map(|info| info.facts.clone()).unwrap_or_default();
        facts.extend(
            (self.lag).map(|lag| one(tr("延迟"), format!("{} ms", lag.as_millis().max(1)))),
        );
        facts.push(one("Kuai", version));
        tile(cx).child(head(tr("此主机"))).child(
            v_flex().mt(px(2.)).children(
                (facts.iter().enumerate()).map(|(index, fact)| Self::fact(index, fact, cx)),
            ),
        )
    }
}

/// 一格。
fn tile(cx: &App) -> Div {
    v_flex()
        .min_w_0()
        .px(px(16.))
        .pt(px(11.))
        .pb(px(12.))
        .rounded(px(14.))
        .card_face(cx)
}

/// 一格顶上的一行：名称，后面接着放别的。
fn head(name: &'static str) -> Div {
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
        let conn = self.conn(cx);
        let app = self.app.read(cx);
        let viewport = f32::from(window.viewport_size().width);
        let main = viewport - fr_ui::side_split::sidebar_open(&app.settings.layout, viewport);
        let name = app.machine_name(&self.key);
        let info = (self.latest.as_ref()).map(|info| fr_front::system::view(info, &name));
        let info = info.as_ref();
        let note = match (&conn, info) {
            (None, _) => String::new(),
            (Some(_), Some(info)) => info.brief.clone(),
            (Some(_), None) => tr("正在读取…").to_string(),
        };
        let more = conn.as_ref().is_some_and(|conn| conn.can(CAP_USES));
        let spans = more.then(|| self.chosen_span(cx));
        let head = lay::page_head(tr("概览"), note, div().children(spans), cx);
        let whole = |body: AnyElement| prefs::page("host-overview", head, WIDEST, None, [body]);
        let Some(conn) = conn else {
            return whole(prefs::lead(tr("主机未连接"), cx).into_any_element());
        };
        let side = |cx: &App| {
            let gpus = info.iter().flat_map(|info| info.gpus.iter().enumerate());
            let first = v_flex()
                .gap(px(10.))
                .child(Self::disks(info, cx))
                .children(gpus.map(|(index, gpu)| Self::gpu(index, gpu, cx)));
            let version = conn.hello.version.clone();
            (first, self.host(info, version, cx))
        };
        let page = v_flex().gap(px(10.));
        let (left, right) = side(cx);
        if !more {
            // 那台的 kuaid 还没有走势、进程这些
            let old = prefs::lead(tr("更新此主机的 Kuai 后可查看走势、进程和端口"), cx);
            let body = page.child(old).child(left).child(right);
            return whole(body.into_any_element());
        }
        let charts = self.charts(info, main < THIN_BELOW, cx);
        let who = self.who(main < THIN_BELOW, cx).flex_1();
        let below = match main < STACK_BELOW {
            false => h_flex().items_start().gap(px(10.)).child(who).child(
                v_flex()
                    .flex_none()
                    .w(px(SIDE))
                    .gap(px(10.))
                    .child(left)
                    .child(right),
            ),
            true => v_flex()
                .gap(px(10.))
                .child(who)
                .map(|el| match main < THIN_BELOW {
                    true => el.child(left).child(right),
                    false => el.child(
                        h_flex()
                            .items_start()
                            .gap(px(10.))
                            .child(left.flex_1().min_w_0())
                            .child(right.flex_1()),
                    ),
                }),
        };
        whole(page.child(charts).child(below).into_any_element())
    }
}
