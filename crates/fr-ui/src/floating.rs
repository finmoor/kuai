//! 盖在网页上的浮层。
//!
//! 网页视图（`fr-webview`）是系统的窗口，永远压在 GPUI 画的东西上面，浮层要从它身上挖洞才看得见。
//! 挡鼠标的浮层（`.occlude()`：菜单、对话框、弹层）它按命中判断自己认得出来；另外两种要在画的时候
//! 记到这里：
//!
//! - 不挡鼠标的：悬停提示（[`tracked`]，组件库按钮自带的由 [`init`] 接上）；
//! - 圆角和主题的 `radius` 不一样的：里面放一个 [`mark`]，洞才和它一样圆。

use std::collections::HashMap;
use std::time::Duration;

use gpui_kit::base::animation::{EffectTransition, ease_in_out_cubic, ease_out_cubic};
use gpui_kit::base::{TooltipOverlay, TooltipTransition};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 一块浮层：位置和圆角。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Float {
    pub bounds: Bounds<Pixels>,
    pub radius: Pixels,
}

/// 各窗口这一帧里记下的浮层。只记有网页视图的窗口。
#[derive(Default)]
struct Floats(HashMap<WindowId, Vec<Float>>);

impl Global for Floats {}

/// 启动时、开窗口之前调一次：组件库按钮自带的提示也记下位置。
pub fn init(cx: &mut App) {
    cx.observe_new::<TooltipOverlay>(|overlay, _, _| {
        *overlay = std::mem::take(overlay).render_with(enter);
    })
    .detach();
}

/// 这个窗口里有网页视图：从头记这一帧的浮层。网页视图每帧排版时调，浮层在那以后才画。
pub fn watch(window: &Window, cx: &mut App) {
    let id = window.window_handle().window_id();
    let floats = &mut cx.default_global::<Floats>().0;
    floats.entry(id).or_default().clear();
}

/// 这个窗口里没有网页视图了。
pub fn unwatch(window: WindowId, cx: &mut App) {
    if cx.has_global::<Floats>() {
        cx.global_mut::<Floats>().0.remove(&window);
    }
}

/// 这一帧里记下的浮层。
pub fn noted(window: &Window, cx: &App) -> Vec<Float> {
    cx.try_global::<Floats>()
        .and_then(|floats| floats.0.get(&window.window_handle().window_id()))
        .cloned()
        .unwrap_or_default()
}

/// 放进浮层里（浮层要是 `relative` 或 `absolute` 的，自己不滚动），画的时候记下浮层的位置和圆角。
/// 浮层有边线的加 `.inset(px(-1.))`：子元素从边线里侧算起。
pub fn mark(radius: Pixels) -> impl IntoElement + Styled {
    let note = move |bounds, _, window: &mut Window, cx: &mut App| {
        let id = window.window_handle().window_id();
        if !cx.has_global::<Floats>() {
            return;
        }
        if let Some(floats) = cx.global_mut::<Floats>().0.get_mut(&id) {
            floats.push(Float { bounds, radius });
        }
    };
    canvas(|_, _, _| {}, note).absolute().inset_0()
}

/// 把组件库的 `Tooltip` 包一层，画的时候记下位置。[`crate::ui`] 里的提示都包了，自己画 `Tooltip`
/// 的地方也要包。
pub fn tracked(tip: AnyView, cx: &mut App) -> AnyView {
    cx.new(|_| Tracked(tip)).into()
}

struct Tracked(AnyView);

impl Render for Tracked {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        framed(self.0.clone(), cx)
    }
}

fn framed(tip: AnyView, cx: &App) -> Div {
    // 组件库的提示框四周带 `m_3` 的外边距，记的是框本身
    div()
        .relative()
        .child(tip)
        .child(div().absolute().inset_3().child(mark(cx.theme().radius)))
}

/// 按钮自带的提示怎么出现，和组件库自己的一样（gpui-component 0.9.1 的 `render_tooltip`，那边没有
/// 公开）：刚出来时上移、淡入；同一行里换到旁边按钮的，从原来那处滑过去。
fn enter(tip: AnyView, transition: TooltipTransition, _: &mut Window, cx: &mut App) -> AnyElement {
    let tip = framed(tip, cx);
    match transition {
        TooltipTransition::Switch {
            epoch,
            previous,
            current,
        } => {
            if (current.origin.y - previous.origin.y).abs() >= px(10.) {
                return tip.into_any_element();
            }
            let dx = current.center().x - previous.center().x;
            EffectTransition::new(Duration::from_millis(200))
                .ease(ease_in_out_cubic)
                .slide_x(-dx, px(0.))
                .apply(
                    tip,
                    ElementId::NamedInteger("tooltip-slide".into(), epoch as u64),
                )
                .into_any_element()
        }
        TooltipTransition::Enter { epoch } => EffectTransition::new(Duration::from_millis(150))
            .ease(ease_out_cubic)
            .slide_y(px(4.), px(0.))
            .fade(0., 1.)
            .apply(
                tip,
                ElementId::NamedInteger("tooltip-enter".into(), epoch as u64),
            )
            .into_any_element(),
    }
}
