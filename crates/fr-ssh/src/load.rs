//! 主机占用的画法：一条用量、CPU 曲线、网速、占用最多的进程，和「看得见才读」。SSH 主机的「负载」、「管理
//! 此主机」的「概览」、标题栏上点开的弹层共用；写成什么字、哪里换颜色在 [`fr_front::system`]。

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use fr_channel::{Samples, Unsupported};
use fr_core::i18n::tr;
use fr_core::tf;
use fr_front::system::{InfoView, Meter, ProcessView};
use fr_ui::marks::Part;
use fr_ui::ui;
use futures::StreamExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 断了、出错以后多久再读
const RETRY: Duration = Duration::from_secs(15);
/// 曲线画多久的
const SPAN: Duration = Duration::from_secs(5 * 60);
/// 隔这么久没来的断开画
const GAP: Duration = Duration::from_secs(12);

// ---------- 读 ----------

/// 一直读占用：每来一份叫一次 `got`；断了、出错隔一会儿再用 `ask` 开始。那台读不了（不是 Linux 的 SSH
/// 主机）给一次 None，不再读。丢掉就停。
pub fn watch<V: 'static, T: serde::de::DeserializeOwned + 'static>(
    cx: &mut Context<V>,
    ask: impl Fn(&V, &App) -> Option<Samples<T>> + 'static,
    got: impl Fn(&mut V, Option<T>, &mut Context<V>) + 'static,
) -> Task<()> {
    cx.spawn(async move |this, cx| {
        loop {
            let Ok(samples) = this.read_with(cx, &ask) else {
                return;
            };
            if let Some(mut samples) = samples {
                while let Some(sample) = samples.next().await {
                    let sample = match sample {
                        Ok(sample) => Some(sample),
                        Err(err) if err.is::<Unsupported>() => None,
                        Err(_) => break,
                    };
                    let over = sample.is_none();
                    let told = this.update(cx, |this, cx| got(this, sample, cx));
                    if told.is_err() || over {
                        return;
                    }
                }
            }
            cx.background_executor().timer(RETRY).await;
        }
    })
}

/// 有几处正画在屏幕上，见 [`on_screen`]。
#[derive(Default)]
pub struct OnScreen(u32);

impl OnScreen {
    pub fn yes(&self) -> bool {
        self.0 > 0
    }
}

/// `V` 画的时候调：它不再画了（换了页、左栏收起）、窗口看不见了（最小化、被盖住）、又看得见了，记进 `slot`，再叫
/// `changed`。
pub fn on_screen<V: 'static>(
    window: &mut Window,
    cx: &mut Context<V>,
    slot: fn(&mut V) -> &mut OnScreen,
    changed: fn(&mut V, &mut Context<V>),
) {
    let view = cx.weak_entity();
    window.use_keyed_state("on-screen", cx, move |window, cx| {
        let visible = window.is_visible();
        // 正画着它，画完再说
        let mark = cx.weak_entity();
        cx.defer(move |cx| {
            mark.update(cx, |mark: &mut Mark<V>, cx| mark.set(visible, cx))
                .ok();
        });
        let watch = cx.observe_window_visibility(window, |mark: &mut Mark<V>, now, _, cx| {
            mark.set(now.is_visible(), cx)
        });
        cx.on_release(|mark, cx| mark.set(false, cx)).detach();
        Mark {
            view,
            slot,
            changed,
            on: false,
            _watch: watch,
        }
    });
}

/// 画着的一处；这一帧没画它就丢掉了。
struct Mark<V: 'static> {
    view: WeakEntity<V>,
    slot: fn(&mut V) -> &mut OnScreen,
    changed: fn(&mut V, &mut Context<V>),
    on: bool,
    _watch: Subscription,
}

impl<V: 'static> Mark<V> {
    fn set(&mut self, on: bool, cx: &mut App) {
        if self.on == on {
            return;
        }
        self.on = on;
        let (slot, changed) = (self.slot, self.changed);
        let told = self.view.update(cx, |view, cx| {
            let screen = slot(view);
            screen.0 = match on {
                true => screen.0 + 1,
                false => screen.0.saturating_sub(1),
            };
            changed(view, cx);
        });
        // 那个画面已经关了
        told.ok();
    }
}

// ---------- 小件 ----------

/// 百分比；读不到的是「—」。
pub fn percent(part: Option<u32>) -> String {
    part.map_or_else(|| "—".into(), |part| format!("{part}%"))
}

/// 一条用量：名称、横条、用了多少。
pub struct Bar {
    part: Part,
    label: SharedString,
    percent: Option<u32>,
    value: SharedString,
    /// 地方窄时用的
    pair: SharedString,
    high: bool,
    path: bool,
    tip: Option<SharedString>,
}

impl Bar {
    pub fn new(part: Part, label: impl Into<SharedString>, percent: Option<u32>) -> Self {
        Self {
            part,
            label: label.into(),
            percent,
            value: SharedString::default(),
            pair: SharedString::default(),
            high: false,
            path: false,
            tip: None,
        }
    }

    /// `meter` 是 None：还没读到。
    pub fn meter(part: Part, label: impl Into<SharedString>, meter: Option<&Meter>) -> Self {
        let mut bar = Self::new(part, label, meter.and_then(|meter| meter.percent));
        if let Some(meter) = meter {
            bar.value = meter.size.clone().into();
            bar.pair = meter.pair.clone().into();
            bar.high = meter.high;
        }
        bar
    }

    /// 名称是路径：用等宽字。
    pub fn path(mut self) -> Self {
        self.path = true;
        self
    }

    pub fn value(mut self, value: impl Into<SharedString>) -> Self {
        self.value = value.into();
        self
    }

    /// 悬停横条时写的；没有的写百分比。
    pub fn tip(mut self, tip: impl Into<SharedString>) -> Self {
        self.tip = Some(tip.into()).filter(|tip| !tip.is_empty());
        self
    }

    /// 「负载」里的一条。
    pub fn narrow(mut self, index: usize, cx: &App) -> AnyElement {
        if self.value.is_empty() {
            self.value = "—".into();
        }
        let tip = (self.tip.take()).or_else(|| {
            let part = self.percent?;
            Some(tf!("{name} 已用 {n}%", name = self.label, n = part).into())
        });
        let color = match self.high {
            true => cx.theme().warning,
            false => cx.theme().foreground,
        };
        self.row(index, 52., cx)
            .when_some(tip, |row, tip| {
                row.tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
            })
            .child(Self::cell(self.value.clone(), 100., color))
            .into_any_element()
    }

    /// 「概览」里的一条：百分比单列一栏，名称宽 `label`。
    pub fn wide(self, index: usize, label: f32, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let (part, size) = match self.high {
            true => (theme.warning, theme.warning),
            false => (theme.foreground, theme.muted_foreground),
        };
        self.row(index, label, cx)
            .child(Self::cell(percent(self.percent).into(), 36., part))
            .child(Self::cell(self.value.clone(), 116., size))
            .into_any_element()
    }

    /// 标题栏上点开的弹层里的一条：百分比单列一栏，右边写短的。
    pub fn brief(mut self, index: usize, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let part = match self.high {
            true => theme.warning,
            false => theme.foreground,
        };
        let tip = self.tip.take();
        let value = match self.pair.is_empty() {
            true => self.value.clone(),
            false => self.pair.clone(),
        };
        self.row(index, 52., cx)
            .h(px(27.))
            .text_size(ui::text_px(13.))
            .when_some(tip, |row, tip| {
                row.tooltip(move |window, cx| ui::full_text_tip(tip.clone(), window, cx))
            })
            .child(Self::cell(percent(self.percent).into(), 34., part))
            .child(Self::cell(value, 88., muted).text_size(ui::text_px(12.)))
            .into_any_element()
    }

    fn row(&self, index: usize, label: f32, cx: &App) -> Stateful<Div> {
        let theme = cx.theme();
        let filled = self.percent.unwrap_or(0).min(100) as f32 / 100.;
        let color = self.part.color(self.high, cx);
        h_flex()
            .id(("load-bar", index))
            .flex_none()
            .h(px(26.))
            .gap(px(10.))
            .text_size(ui::text_px(12.5))
            .child(
                ui::clipped(("load-name", index), self.label.clone())
                    .flex_none()
                    .w(px(label))
                    .text_color(theme.muted_foreground)
                    .when(self.path, |name| name.font_family(fr_ui::fonts::mono())),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(24.))
                    .h(px(4.))
                    .rounded(px(2.))
                    .bg(theme.foreground.opacity(0.14))
                    .overflow_hidden()
                    .child(div().h_full().w(relative(filled)).rounded(px(2.)).bg(color)),
            )
    }

    fn cell(text: SharedString, width: f32, color: Hsla) -> Div {
        div()
            .flex_none()
            .min_w(px(width))
            .whitespace_nowrap()
            .text_right()
            .text_color(color)
            .child(text)
    }
}

/// 网速：下行、上行。
pub fn flow(info: Option<&InfoView>, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    let one = |id: &'static str, icon: IconName, tip: &'static str, rate: Option<&String>| {
        let rate = (rate.filter(|rate| !rate.is_empty())).map_or("—", |rate| rate.as_str());
        h_flex()
            .id(id)
            .flex_none()
            .min_w(px(84.))
            .justify_end()
            .gap(px(5.))
            .whitespace_nowrap()
            .child(Icon::new(icon).size(px(12.)).flex_none().text_color(muted))
            .child(rate.to_string())
            .tooltip(move |window, cx| ui::tip(tip, window, cx))
    };
    h_flex()
        .flex_none()
        .gap(px(10.))
        .text_size(ui::text_px(12.5))
        .child(one(
            "load-down",
            IconName::ArrowDownToLine,
            tr("下行"),
            info.map(|info| &info.down),
        ))
        .child(one(
            "load-up",
            IconName::ArrowUpFromLine,
            tr("上行"),
            info.map(|info| &info.up),
        ))
}

// ---------- CPU 曲线 ----------

/// 最近 5 分钟的 CPU 占用，照收到的时刻。
#[derive(Default, Clone)]
pub struct Past(VecDeque<(Instant, u32)>);

/// 指着的那一刻。
#[derive(Debug, Clone, PartialEq)]
pub struct Near {
    /// 在曲线的哪里（0～1）
    pub x: f32,
    /// 「23% · 5 秒前」
    pub text: String,
}

impl Past {
    /// 接上新来的一份，太久以前的丢掉。
    pub fn keep(&mut self, percent: Option<u32>) {
        self.keep_at(Instant::now(), percent);
    }

    fn keep_at(&mut self, now: Instant, percent: Option<u32>) {
        let Some(percent) = percent else { return };
        self.0
            .retain(|(at, _)| now.saturating_duration_since(*at) <= SPAN);
        self.0.push_back((now, percent.min(100)));
    }

    /// 离最近一份多久
    fn ago(&self, at: Instant) -> Duration {
        let last = self.0.back().map_or(at, |(last, _)| *last);
        last.saturating_duration_since(at)
    }

    /// 画在哪（0～1）：右边是最近一份，左边是 5 分钟前。
    fn x(&self, at: Instant) -> f32 {
        1. - self.ago(at).as_secs_f32() / SPAN.as_secs_f32()
    }

    /// 各段折线的点（都是 0～1，纵向 0 在上面）；只有一份的段不画。
    fn runs(&self) -> Vec<Vec<(f32, f32)>> {
        let mut runs: Vec<Vec<(f32, f32)>> = Vec::new();
        let mut last: Option<Instant> = None;
        for (at, percent) in &self.0 {
            let near = last.is_some_and(|last| at.saturating_duration_since(last) <= GAP);
            if !near {
                runs.push(Vec::new());
            }
            if let Some(run) = runs.last_mut() {
                run.push((self.x(*at), 1. - *percent as f32 / 100.));
            }
            last = Some(*at);
        }
        runs.retain(|run| run.len() > 1);
        runs
    }

    /// 指着横向的 `aim` 处（0～1）时说的那一份；附近没有的不说。
    pub fn near(&self, aim: f32) -> Option<Near> {
        let off = |at: Instant| (self.x(at) - aim).abs() * SPAN.as_secs_f32();
        let (at, percent) = (self.0.iter()).min_by(|(a, _), (b, _)| off(*a).total_cmp(&off(*b)))?;
        if off(*at) > GAP.as_secs_f32() / 2. {
            return None;
        }
        let secs = self.ago(*at).as_secs_f32().round() as u64;
        let when = match secs {
            0 => tr("现在").to_string(),
            1..60 => tf!("{n} 秒前", n = secs),
            _ => tf!("{m} 分 {s} 秒前", m = secs / 60, s = secs % 60),
        };
        Some(Near {
            x: self.x(*at),
            text: format!("{percent}% · {when}"),
        })
    }

    /// 曲线和它下面的淡底，铺满所在的框。
    pub fn draw(&self, cx: &App) -> impl IntoElement + use<> {
        let runs = self.runs();
        let color = Part::Cpu.color(false, cx);
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let at = |(x, y): (f32, f32)| {
                    point(
                        bounds.left() + bounds.size.width * x,
                        bounds.top() + bounds.size.height * y,
                    )
                };
                for run in &runs {
                    let run: Vec<Point<Pixels>> = run.iter().map(|one| at(*one)).collect();
                    draw_run(&run, bounds.bottom(), color, window);
                }
            },
        )
        .absolute()
        .inset_0()
        .size_full()
    }
}

/// 一段折线，和它到 `floor` 的淡底。
fn draw_run(run: &[Point<Pixels>], floor: Pixels, color: Hsla, window: &mut Window) {
    let (Some(first), Some(last)) = (run.first(), run.last()) else {
        return;
    };
    let mut area = PathBuilder::fill();
    area.move_to(point(first.x, floor));
    for one in run {
        area.line_to(*one);
    }
    area.line_to(point(last.x, floor));
    area.close();
    if let Ok(area) = area.build() {
        window.paint_path(area, color.opacity(0.13));
    }
    let mut line = PathBuilder::stroke(px(1.5));
    line.move_to(*first);
    for one in &run[1..] {
        line.line_to(*one);
    }
    if let Ok(line) = line.build() {
        window.paint_path(line, color);
    }
}

/// 排好的一条线（[`fr_front::uses::Line`]）和它下面的淡底，铺满所在的框。
pub fn lines(line: &fr_front::uses::Line, color: Hsla) -> impl IntoElement + use<> {
    let runs = line.clone();
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let at = |(x, y): &(f32, f32)| {
                point(
                    bounds.left() + bounds.size.width * *x,
                    bounds.top() + bounds.size.height * *y,
                )
            };
            for run in &runs {
                let run: Vec<Point<Pixels>> = run.iter().map(at).collect();
                draw_run(&run, bounds.bottom(), color, window);
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

// ---------- 网速走势 ----------

/// 网速走势，铺在所在的框（要是 `.relative()` 的）的底部。
pub fn trend(rates: &[u64], kept: usize, color: Hsla) -> impl IntoElement + use<> {
    let points = fr_front::system::trend(rates, kept);
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let at = |(x, y): &(f32, f32)| {
                point(
                    bounds.left() + bounds.size.width * *x,
                    bounds.top() + px(2.) + (bounds.size.height - px(3.)) * *y,
                )
            };
            let run: Vec<Point<Pixels>> = points.iter().map(at).collect();
            if run.len() > 1 {
                draw_run(&run, bounds.bottom(), color, window);
            }
        },
    )
    .absolute()
    .left_0()
    .bottom_0()
    .w_full()
    .h(px(28.))
}

// ---------- 占用最多的进程 ----------

/// 按什么排。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum By {
    #[default]
    Cpu,
    Mem,
}

/// 「CPU / 内存」；`height` 是一格的高度。
pub fn by_seg(
    now: By,
    height: f32,
    cx: &App,
    pick: impl Fn(By, &mut Window, &mut App) + Clone + 'static,
) -> Div {
    let one = |by: By, id: &'static str, label: &'static str| {
        let (on, pick) = (now == by, pick.clone());
        ui::seg(id, label, on, cx)
            .test_support()
            .h(px(height))
            .when(!on, |seg| {
                seg.on_click(move |_, window, cx| pick(by, window, cx))
            })
    };
    ui::segs(cx)
        .child(one(By::Cpu, "load-by-cpu", "CPU"))
        .child(one(By::Mem, "load-by-mem", tr("内存")))
}

/// 占用最多的几个进程；还没读到时占着位置。`wide`：「概览」里的，有表头和 PID，行撑满所在的框。
pub fn processes(info: Option<&InfoView>, by: By, wide: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let (fg, muted) = (theme.foreground, theme.muted_foreground);
    let rows: Vec<Option<&ProcessView>> = match info {
        Some(info) => match by {
            By::Cpu => info.by_cpu.iter().map(Some).collect(),
            By::Mem => info.by_mem.iter().map(Some).collect(),
        },
        None => vec![None; 5],
    };
    // 窄窗口里两列并排，数字几列只占够用的宽，留给名称
    let (pid_width, cpu_width, mem_width) = match wide {
        true => (52., 54., 68.),
        false => (0., 64., 64.),
    };
    let cell = |width: f32, text: SharedString, on: bool| {
        div()
            .flex_none()
            .w(ui::text_px(width))
            .whitespace_nowrap()
            .text_right()
            .when(on, |cell| cell.text_color(fg))
            .child(text)
    };
    let line = || {
        h_flex()
            .gap(px(if wide { 10. } else { 8. }))
            .text_color(muted)
    };
    let head = wide.then(|| {
        line()
            .flex_none()
            .h(px(27.))
            .text_size(ui::text_px(12.))
            .child(div().flex_1().min_w_0().truncate().child(tr("名称")))
            .child(cell(pid_width, "PID".into(), false))
            .child(cell(cpu_width, "CPU".into(), false))
            .child(cell(mem_width, tr("内存").into(), false))
    });
    v_flex()
        .mt(px(4.))
        .when(wide, |list| list.flex_1())
        .children(head)
        .children(rows.into_iter().enumerate().map(|(index, row)| {
            let text = |part: fn(&ProcessView) -> &String| -> SharedString {
                row.map_or_else(SharedString::default, |row| part(row).clone().into())
            };
            let pid = row.map_or_else(String::new, |row| row.pid.to_string());
            line()
                .text_size(ui::text_px(if wide { 13. } else { 12.5 }))
                .map(|line| match wide {
                    true => line.flex_1().min_h(px(27.)).max_h(px(36.)),
                    false => line.flex_none().h(px(23.)),
                })
                .child(
                    ui::clipped(("load-process", index), text(|row| &row.name))
                        .flex_1()
                        .text_color(fg),
                )
                .when(wide, |line| line.child(cell(pid_width, pid.into(), false)))
                .child(cell(cpu_width, text(|row| &row.cpu), by == By::Cpu))
                .child(cell(mem_width, text(|row| &row.mem), by == By::Mem))
        }))
}

#[cfg(test)]
mod tests {
    // 不整个引进来：界面库里也有一个叫 test 的属性宏，会顶掉标准的 #[test]
    use std::time::{Duration, Instant};

    use super::{Near, Past};

    fn past(samples: &[(u64, u32)]) -> Past {
        let from = Instant::now();
        let mut past = Past::default();
        for (secs, percent) in samples {
            past.keep_at(from + Duration::from_secs(*secs), Some(*percent));
        }
        past
    }

    #[test]
    fn 右边是最近一份_五分钟前的丢掉() {
        let kept = past(&[(0, 10), (100, 20), (250, 30), (400, 40)]);
        assert_eq!(kept.0.len(), 3);
        let x: Vec<f32> = kept.0.iter().map(|(at, _)| kept.x(*at)).collect();
        assert_eq!(x, [0., 0.5, 1.]);
        // 读不到占用的那份不算
        let mut same = kept.clone();
        same.keep(None);
        assert_eq!(same.0.len(), 3);
    }

    #[test]
    fn 隔太久的断开_单独一份的不画() {
        let runs = past(&[(0, 0), (2, 100), (40, 50), (100, 25), (102, 25)]).runs();
        let y: Vec<Vec<f32>> = (runs.iter())
            .map(|run| run.iter().map(|(_, y)| *y).collect())
            .collect();
        assert_eq!(y, [vec![1., 0.], vec![0.75, 0.75]]);
        assert!(past(&[]).runs().is_empty());
    }

    #[test]
    fn 指着的那一刻() {
        let kept = past(&[(0, 10), (150, 20), (240, 30), (300, 40)]);
        let near = |aim: f32| kept.near(aim).map(|near| near.text);
        assert_eq!(
            kept.near(1.),
            Some(Near {
                x: 1.,
                text: "40% · 现在".into()
            })
        );
        assert_eq!(near(0.8).as_deref(), Some("30% · 1 分 0 秒前"));
        assert_eq!(near(0.51).as_deref(), Some("20% · 2 分 30 秒前"));
        // 附近没有
        assert_eq!(near(0.65), None);
        assert_eq!(past(&[]).near(0.5), None);
        let two = past(&[(0, 5), (30, 6)]);
        assert_eq!(two.near(0.9).unwrap().text, "5% · 30 秒前");
    }
}
