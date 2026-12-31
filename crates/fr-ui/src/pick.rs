//! 弹层共用的几样：一节的标题、行、行尾的勾、搜索框、选项前的记号。

use gpui_kit::assets::IconName;
use gpui_kit::component::input::InputState;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::fonts;
use crate::ui;

/// 模型列表上面的搜索框。
pub fn search_box(state: &Entity<InputState>, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    div().px(px(6.)).pt(px(6.)).child(
        ui::input(state, cx)
            .small()
            .cleanable(true)
            .prefix(Icon::new(IconName::Search).size(px(14.)).text_color(muted)),
    )
}

/// 弹层里一节的标题；右边写什么由外面加。
pub fn section_head(text: &'static str, cx: &App) -> Div {
    h_flex()
        .px(px(10.))
        .pt(px(7.))
        .pb(px(3.))
        .gap(px(8.))
        .text_size(fonts::chat_px(12.))
        .text_color(cx.theme().muted_foreground)
        .child(div().flex_1().child(text))
}

/// 模型的一行里写的：名字，右边小字是说明。
pub fn model_line(label: String, detail: &str, cx: &App) -> Div {
    let small = (!detail.is_empty()).then(|| {
        div()
            .min_w_0()
            .truncate()
            .text_size(fonts::chat_px(12.))
            .text_color(cx.theme().muted_foreground)
            .child(detail.to_string())
    });
    h_flex()
        .flex_1()
        .min_w_0()
        .gap(px(10.))
        .child(
            div()
                .flex_none()
                .max_w(relative(0.7))
                .truncate()
                .child(label),
        )
        .child(div().flex_1())
        .children(small)
}

/// 选项前面的记号：选一个的是圆圈，选几个的是方框打勾。
pub fn mark(on: bool, multi: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let (primary, on_primary, ring) = (theme.primary, theme.primary_foreground, theme.input);
    let mark = div()
        .flex_none()
        .size(px(16.))
        .flex()
        .items_center()
        .justify_center();
    match (multi, on) {
        (false, true) => mark.rounded_full().border(px(5.)).border_color(primary),
        (false, false) => mark.rounded_full().border(px(1.5)).border_color(ring),
        (true, true) => mark.rounded(px(5.)).bg(primary).child(
            Icon::new(IconName::Check)
                .size(px(12.))
                .text_color(on_primary),
        ),
        (true, false) => mark.rounded(px(5.)).border(px(1.5)).border_color(ring),
    }
}

/// 弹层里的一行（第六版 `.prow`）。选中的（`picked`）铺主色的淡底、行尾带主色的勾（[`check`]），
/// 和悬停的灰底分得开。
pub fn row(id: impl Into<ElementId>, enabled: bool, picked: bool, cx: &App) -> Stateful<Div> {
    let tint = ui::pick_tint(cx);
    h_flex()
        .id(id)
        .w_full()
        .min_h(px(30.))
        .px(px(10.))
        .py(px(5.))
        .gap(px(10.))
        .rounded(px(8.))
        .text_size(fonts::chat_px(13.))
        .when(picked, |el| el.bg(tint.picked))
        .when(enabled, |el| {
            el.cursor_pointer().hover(move |s| match picked {
                true => s.bg(tint.picked_hover),
                false => s.bg(tint.hover),
            })
        })
        .when(!enabled, |el| el.opacity(0.45))
}

/// 选中那一行行尾的勾（主色）。
pub fn check(cx: &App) -> Icon {
    Icon::new(IconName::Check)
        .size(px(14.))
        .ml_auto()
        .flex_none()
        .text_color(ui::pick_tint(cx).mark)
}

/// 空着的一栏写一句（无模型可选、无思考深度）。
pub fn empty(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .px(px(10.))
        .py(px(7.))
        .text_size(fonts::chat_px(13.))
        .text_color(ui::tones(cx).dim)
        .child(text.into())
}
