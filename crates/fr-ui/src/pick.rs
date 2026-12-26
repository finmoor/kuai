//! 选程序、模型的弹层和新建页共用的几样：一节的标题、行、行尾的勾、模型的搜索框、选项前的记号。

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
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

/// 模型的一行里写的：名字，下面小字是说明；列得多的（`many`）说明写在右边。
pub fn model_line(label: String, detail: &str, many: bool, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    let small = (!detail.is_empty()).then(|| {
        div()
            .min_w_0()
            .truncate()
            .text_size(fonts::chat_px(12.))
            .text_color(muted)
            .child(detail.to_string())
    });
    match many {
        true => h_flex()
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
            .children(small),
        false => v_flex()
            .flex_1()
            .min_w_0()
            .child(div().truncate().child(label))
            .children(small),
    }
}

/// 选项前面的记号：选一个的是圆圈，选几个的是方框打勾。
pub fn mark(on: bool, multi: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let (primary, on_primary, ring) = (
        theme.primary,
        theme.primary_foreground,
        theme.foreground.opacity(0.34),
    );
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

/// 一排程序里的一格：图标在上、名字在下。
pub fn program(
    id: impl Into<ElementId>,
    icon: Icon,
    name: String,
    (on, enabled): (bool, bool),
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (fg, muted, hover, active) = (
        theme.foreground,
        theme.muted_foreground,
        theme.list_hover,
        theme.list_active,
    );
    v_flex()
        .id(id)
        .aria_label(name.clone())
        .w_full()
        .items_center()
        .gap(px(6.))
        .px(px(4.))
        .pt(px(10.))
        .pb(px(8.))
        .rounded(px(10.))
        .text_size(fonts::chat_px(12.))
        .text_color(if on { fg } else { muted })
        .when(on, |el| el.bg(active))
        .when(enabled && !on, |el| {
            el.cursor_pointer().hover(|s| s.bg(hover))
        })
        .when(!enabled, |el| el.opacity(0.45))
        .child(icon.size(px(19.)))
        .child(div().max_w_full().truncate().child(name))
}

/// 一排四个 [`program`]，多的折下去。
pub fn programs(cells: Vec<AnyElement>) -> Div {
    let each = relative(1. / cells.len().clamp(2, 4) as f32);
    div().flex().flex_wrap().p(px(1.)).children(
        cells
            .into_iter()
            .map(|one| div().w(each).p(px(2.)).child(one)),
    )
}
