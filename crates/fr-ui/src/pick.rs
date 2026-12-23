//! 分栏的弹层里共用的几样（选程序、模型，第六版 `.pick`）：一栏的标题、行、行尾的勾、模型的搜索框。

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::{fonts, ui};

/// 模型列表最高多高：有搜索框时让出它的高度，弹层总高不变（窗口矮时弹层本就会盖住按钮）。
pub fn list_high(search: bool) -> Pixels {
    match search {
        true => px(330.),
        false => px(360.),
    }
}

/// 模型列表上面的搜索框（连上边距约 30 高，见 [`list_high`]）。
pub fn search_box(state: &Entity<InputState>, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    div().px(px(6.)).pt(px(6.)).child(
        Input::new(state)
            .small()
            .cleanable(true)
            .prefix(Icon::new(IconName::Search).size(px(14.)).text_color(muted)),
    )
}

/// 分栏弹层里一栏的标题（第六版 `.colh`），右边可以带一行小字。
pub fn column_head(text: &'static str, small: Option<SharedString>, cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .h(px(38.))
        .mx(px(12.))
        .gap(px(8.))
        .border_b_1()
        .border_color(theme.border)
        .text_size(fonts::chat_px(13.))
        .text_color(theme.muted_foreground)
        .child(text)
        .children(small.map(|small| {
            div()
                .ml_auto()
                .min_w_0()
                .truncate()
                .text_size(fonts::chat_px(12.))
                .text_color(ui::tones(cx).dim)
                .child(small)
        }))
}

/// 弹层里的一行（第六版 `.prow`）。选中的（`picked`）铺主色的淡底、行尾带主色的勾（[`check`]），
/// 和悬停的灰底分得开。
pub fn row(id: impl Into<ElementId>, enabled: bool, picked: bool, cx: &App) -> Stateful<Div> {
    let tint = ui::pick_tint(cx);
    h_flex()
        .id(id)
        .w_full()
        .min_h(px(34.))
        .px(px(10.))
        .py(px(7.))
        .gap(px(8.))
        .rounded(px(8.))
        .text_size(fonts::chat_px(14.))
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

/// 行里名字后面的小字（第六版 `.sub`）。
pub fn sub(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .min_w_0()
        .truncate()
        .text_size(fonts::chat_px(12.))
        .text_color(ui::tones(cx).dim)
        .child(text.into())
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
