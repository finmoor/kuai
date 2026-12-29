//! 三种表示状态的小图形：筷子是正在运行，竖条是主机的占用，圆环是 AI 的用量（额度、上下文）。

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::{Duration, Instant};

use fr_core::i18n::tr;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::ui;

// ---- 筷子 ----

/// 一张一合一遍多久
const CYCLE: f32 = 1.4;
/// 多久动一格。整个窗口要跟着重画，所以不照屏幕的刷新率走；窗口不在前台时更慢
const BEAT: Duration = Duration::from_millis(66);
const REST: Duration = Duration::from_millis(500);
/// 隔多久看一次系统的动画开着没有
const MOTION: Duration = Duration::from_secs(3);
/// 张开、合上时上面那根的角度（度，下面那根反过来）
const OPEN: f32 = -9.;
const SHUT: f32 = 7.6;

/// 标志里的一根筷子，24 见方；`y` 是它在哪一行。
fn stick_svg(y: f32) -> String {
    let (top, tip, bottom) = (y - 1.7, y - 0.9, y + 1.7);
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path fill=\"#000\" \
         d=\"M2.6 {top}L21.8 {tip}a.9.9 0 0 1 0 1.8L2.6 {bottom}a1.7 1.7 0 0 1 0-3.4Z\"/></svg>"
    )
}

/// 一遍里走到 `at`（0～1）时上面那根的角度：先合上，停一下，再张开。
fn stick_angle(at: f32) -> f32 {
    let ease = |t: f32| {
        let t = t.clamp(0., 1.);
        t * t * (3. - 2. * t)
    };
    let shut = match at {
        at if at < 0.40 => ease(at / 0.40),
        at if at < 0.58 => 1.,
        at => 1. - ease((at - 0.58) / 0.42),
    };
    OPEN + (SHUT - OPEN) * shut
}

/// 正在运行：标志里的两根筷子一张一合。`size` 是边长。
pub fn sticks(size: f32) -> Sticks {
    Sticks { size, faint: false }
}

#[derive(IntoElement)]
pub struct Sticks {
    size: f32,
    faint: bool,
}

impl Sticks {
    /// 放在休眠、断开的行上：淡一半。
    pub fn faint(mut self, faint: bool) -> Self {
        self.faint = faint;
        self
    }
}

impl RenderOnce for Sticks {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let angle = match cx.reduce_motion() {
            true => OPEN,
            false => {
                beat(window, cx);
                let past = started().elapsed().as_secs_f32();
                stick_angle((past / CYCLE).fract())
            }
        };
        let tones = ui::tones(cx);
        let size = self.size;
        // 绕自己的左端转：先绕中心转，再把左端挪回原处
        let stick = |y: f32, angle: f32, color: Hsla| {
            let unit = size / 24.;
            let (dx, dy) = ((2.6 - 12.) * unit, (y - 12.) * unit);
            let turn = angle.to_radians();
            let (sin, cos) = turn.sin_cos();
            let back = point(
                px(dx - (dx * cos - dy * sin)),
                px(dy - (dx * sin + dy * cos)),
            );
            svg()
                .data(stick_svg(y).as_bytes())
                .absolute()
                .inset_0()
                .size(px(size))
                .text_color(color)
                .with_transformation(Transformation::rotate(radians(turn)).with_translation(back))
        };
        div()
            .id("sticks")
            .aria_label(tr("运行中"))
            .relative()
            .flex_none()
            .size(px(size))
            .when(self.faint, |el| el.opacity(0.5))
            .child(stick(15.4, -angle, tones.stick_dark))
            .child(stick(8.6, angle, tones.stick))
    }
}

/// 跟着系统的「动画效果」：关着时筷子不动。界面库只在启动时读一次，远程桌面连上、断开又会改它，所以隔几秒再读。
pub fn follow_motion(cx: &mut App) {
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(MOTION).await;
            cx.update(|cx| {
                let was = cx.reduce_motion();
                gpui_kit::base::apply_system_reduce_motion(cx);
                if cx.reduce_motion() != was {
                    cx.refresh_windows();
                }
            });
        }
    })
    .detach();
}

/// 各处的筷子一起动。
fn started() -> Instant {
    static STARTED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *STARTED.get_or_init(Instant::now)
}

thread_local! {
    /// 约好了要重画的视图：一个视图里有几处筷子也只约一次
    static DUE: Rc<RefCell<HashSet<EntityId>>> = Rc::default();
}

/// 过一格重画正在画的这个视图。
fn beat(window: &Window, cx: &mut App) {
    let view = window.current_view();
    let due = DUE.with(Rc::clone);
    if !due.borrow_mut().insert(view) {
        return;
    }
    let wait = match window.is_window_active() {
        true => BEAT,
        false => REST,
    };
    cx.spawn(async move |cx| {
        cx.background_executor().timer(wait).await;
        due.borrow_mut().remove(&view);
        cx.update(|cx| cx.notify(view));
    })
    .detach();
}

// ---- 竖条 ----

/// 占用的是什么：各有各的颜色，标题栏、弹层、概览、负载里一样。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Cpu,
    Mem,
    Disk,
    Gpu,
}

impl Part {
    /// `high`：快满了，换成琥珀。
    pub fn color(self, high: bool, cx: &App) -> Hsla {
        let theme = cx.theme();
        match self {
            _ if high => ui::tones(cx).wait_dot,
            Part::Cpu => theme.blue,
            Part::Mem => theme.magenta,
            Part::Disk => theme.cyan,
            Part::Gpu => theme.green,
        }
    }
}

/// 一根竖条：用了多少填多高，太少的也看得见一点。读不到的只有底。
pub fn level(load: &Load, height: f32, cx: &App) -> Div {
    let theme = cx.theme();
    let (percent, fill) = (load.percent, load.part.color(load.high, cx));
    div()
        .relative()
        .flex_none()
        .w(px(4.))
        .h(px(height))
        .rounded(px(2.))
        .overflow_hidden()
        .bg(theme.foreground.opacity(0.17))
        .children(percent.map(|percent| {
            let part = percent.clamp(8, 100) as f32 / 100.;
            div()
                .absolute()
                .bottom_0()
                .w_full()
                .h(relative(part))
                .rounded(px(2.))
                .bg(fill)
        }))
}

/// 一台主机的占用：依次是 CPU、内存、磁盘。CPU 跑满很平常，不变色。
pub fn gauge(info: Option<&fr_front::system::InfoView>, height: f32, cx: &App) -> Div {
    let parts = loads(info);
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(3.))
        .children((parts.iter()).map(|load| level(load, height, cx)))
}

/// 一项占用：用了百分之几、是不是快满了。
pub struct Load {
    pub part: Part,
    pub name: &'static str,
    pub percent: Option<u32>,
    pub high: bool,
}

/// CPU、内存、磁盘。
pub fn loads(info: Option<&fr_front::system::InfoView>) -> [Load; 3] {
    let disk = info.and_then(|info| info.disk.as_ref());
    [
        Load {
            part: Part::Cpu,
            name: "CPU",
            percent: info.and_then(|info| info.cpu),
            high: false,
        },
        Load {
            part: Part::Mem,
            name: tr("内存"),
            percent: info.and_then(|info| info.mem.percent),
            high: info.is_some_and(|info| info.mem.high),
        },
        Load {
            part: Part::Disk,
            name: tr("磁盘"),
            percent: disk.and_then(|disk| disk.percent),
            high: disk.is_some_and(|disk| disk.high),
        },
    ]
}

// ---- 圆环 ----

/// 一圈：用了百分之几，什么颜色。
pub type Arc = (u8, Hsla);

/// 半径 `r`、线宽 `width` 的一段弧（48 见方），从正上方顺时针走 `part`（0～1）。
fn arc_svg(r: f32, width: f32, part: f32) -> String {
    let round = std::f32::consts::TAU * r;
    let dash = match part >= 1. {
        true => String::new(),
        false => format!(" stroke-dasharray=\"{:.2} {round:.2}\"", round * part),
    };
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 48 48\"><circle cx=\"24\" \
         cy=\"24\" r=\"{r}\" fill=\"none\" stroke=\"#000\" stroke-width=\"{width}\" \
         stroke-linecap=\"round\"{dash} transform=\"rotate(-90 24 24)\"/></svg>"
    )
}

/// 一个套一个的圈，从外到内；空着的位置不画。`width` 是线宽（按 48 见方算），中间放什么由调用的加。
pub fn rings(size: f32, width: f32, arcs: &[Option<Arc>], cx: &App) -> Div {
    let track = ui::tones(cx).send;
    let one = move |r: f32, part: f32, color: Hsla| {
        svg()
            .data(arc_svg(r, width, part).as_bytes())
            .absolute()
            .inset_0()
            .size(px(size))
            .text_color(color)
    };
    let mut el = div()
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size));
    for (at, arc) in arcs.iter().enumerate() {
        let Some((used, color)) = *arc else { continue };
        let r = 24. - width / 2. - at as f32 * width * 1.5;
        el = el.child(one(r, 1., track));
        if used > 0 {
            el = el.child(one(r, f32::from(used.clamp(3, 100)) / 100., color));
        }
    }
    el
}

/// 用了 `used`% 的字的颜色：到 75 琥珀，用完红，没到的用 `calm`。
pub fn used_color(used: u8, calm: Hsla, cx: &App) -> Hsla {
    match used {
        100.. => cx.theme().danger,
        fr_core::quota::HIGH.. => cx.theme().warning,
        _ => calm,
    }
}

/// 内圈的颜色：外圈的淡一档。
pub fn inner(color: Hsla) -> Hsla {
    color.opacity(0.55)
}

/// 一个账号的额度：外圈 5 小时，内圈本周；没有那一档的空着。`color` 是这一家的颜色。
pub fn quota_arcs(account: &fr_core::quota::Account, color: Hsla, cx: &App) -> [Option<Arc>; 2] {
    let one = |long: bool, calm: Hsla| {
        let used = fr_core::quota::span_used(account, long)?;
        // 圈比字亮一档
        let color = match used {
            fr_core::quota::HIGH..100 => ui::tones(cx).wait_dot,
            _ => used_color(used, calm, cx),
        };
        Some((used, color))
    };
    [one(false, color), one(true, inner(color))]
}

#[cfg(test)]
mod tests {
    use super::{OPEN, SHUT, arc_svg, stick_angle};

    #[test]
    fn 筷子先合上_停一下_再张开() {
        assert_eq!(stick_angle(0.), OPEN);
        assert!((stick_angle(0.45) - SHUT).abs() < 1e-3);
        assert!((stick_angle(0.57) - SHUT).abs() < 1e-3);
        assert!(stick_angle(0.2) > OPEN && stick_angle(0.2) < SHUT);
        assert!((stick_angle(0.999) - OPEN).abs() < 0.1);
    }

    #[test]
    fn 圆环走满是整圈_没满按比例() {
        assert!(!arc_svg(22.2, 3.6, 1.).contains("dasharray"));
        assert!(arc_svg(10., 3.6, 0.5).contains("stroke-dasharray=\"31.42 62.83\""));
    }
}
