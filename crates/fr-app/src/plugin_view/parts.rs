//! 插件页面、面板、标题栏标签共用的小件：图标、状态的点、左栏的一项。

use std::collections::HashSet;

use fr_core::i18n::tr;
use fr_front::view::ViewItem;
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 插件自己的图标（页面、面板的标签）：单色的，照 `color` 上色；没给的画通用的。
pub fn mark(svg_text: &str, size: f32, color: Hsla) -> AnyElement {
    match svg_text.is_empty() {
        true => Icon::new(IconName::Package)
            .size(px(size))
            .flex_none()
            .text_color(color)
            .into_any_element(),
        false => svg()
            .data(svg_text.as_bytes())
            .size(px(size))
            .flex_none()
            .text_color(color)
            .into_any_element(),
    }
}

/// 内容里能用的图标（[`fr_core::view::ICONS`]）。
pub fn glyph(name: &str) -> Icon {
    Icon::empty().path(format!("icons/{name}.svg")).flex_none()
}

/// 状态的点；没有状态的是 None。
pub fn status_dot(id: impl Into<ElementId>, item: &ViewItem, cx: &App) -> Option<AnyElement> {
    let theme = cx.theme();
    let color = match item.status.as_str() {
        "ok" => theme.success,
        "warn" => theme.warning,
        "error" => theme.danger,
        "busy" => {
            let ring = Spinner::new().with_size(px(10.)).color(theme.info);
            return Some(tipped(div().id(id).flex_none().child(ring), &item.state));
        }
        _ => return None,
    };
    let dot = div()
        .id(id)
        .flex_none()
        .size(px(7.))
        .rounded_full()
        .bg(color);
    Some(tipped(dot, &item.state))
}

fn tipped(dot: Stateful<Div>, text: &str) -> AnyElement {
    let text: SharedString = text.to_string().into();
    dot.when(!text.is_empty(), |dot| {
        dot.tooltip(move |window, cx| ui::tip(text.clone(), window, cx))
    })
    .into_any_element()
}

/// 左栏（树）摊平成一行一行：收着的（`shut`）下面的不要。
pub fn flat<'a>(items: &'a [ViewItem], shut: &HashSet<String>) -> Vec<(usize, &'a ViewItem)> {
    fn walk<'a>(
        items: &'a [ViewItem],
        depth: usize,
        shut: &HashSet<String>,
        out: &mut Vec<(usize, &'a ViewItem)>,
    ) {
        for item in items {
            out.push((depth, item));
            if !shut.contains(&item.key) {
                walk(&item.children, depth + 1, shut, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(items, 0, shut, &mut out);
    out
}

/// 左栏的一行：`fold` 收起、展开，`pick` 点了它。
#[allow(clippy::too_many_arguments)]
pub fn side_row(
    index: usize,
    depth: usize,
    item: &ViewItem,
    on: bool,
    closed: bool,
    fold: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    pick: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let (muted, hover, selected) = (theme.muted_foreground, theme.list_hover, theme.list_active);
    let dim = ui::tones(cx).dim;
    let caret = match closed {
        true => IconName::ChevronRight,
        false => IconName::ChevronDown,
    };
    let folds = !item.children.is_empty();
    let can = !item.id.is_empty();
    h_flex()
        .id(("plugin-side", index))
        .test_support()
        .w_full()
        .h(px(30.))
        .pl(px(10. + depth as f32 * 20.))
        .pr(px(10.))
        .rounded(px(8.))
        .text_size(ui::text_px(13.5))
        .when(on, |row| row.bg(selected))
        .when(!on, |row| row.hover(|s| s.bg(hover)))
        .when(can, |row| row.cursor_pointer().on_click(pick))
        .child(
            div()
                .id(("plugin-side-fold", index))
                .test_support()
                .flex_none()
                .w(px(18.))
                .h_full()
                .ml(px(-4.))
                .flex()
                .items_center()
                .justify_center()
                .when(folds, |el| {
                    el.cursor_pointer()
                        .aria_label(match closed {
                            true => tr("展开"),
                            false => tr("收起"),
                        })
                        .child(Icon::new(caret).size(px(12.)).text_color(dim))
                        .on_click(move |event, window, cx| {
                            cx.stop_propagation();
                            fold(event, window, cx)
                        })
                }),
        )
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap(px(7.))
                .when(!item.icon.is_empty(), |row| {
                    row.child(glyph(&item.icon).size(px(15.)).text_color(muted))
                })
                .child(
                    ui::clipped_with_tip(
                        ("plugin-side-name", index),
                        item.text.clone(),
                        match item.tip.is_empty() {
                            true => item.text.clone(),
                            false => item.tip.clone(),
                        },
                    )
                    .flex_1(),
                )
                .when(!item.detail.is_empty(), |row| {
                    row.child(
                        div()
                            .flex_none()
                            .text_size(ui::text_px(12.))
                            .text_color(dim)
                            .child(item.detail.clone()),
                    )
                })
                .children(
                    status_dot(("plugin-side-dot", index), item, cx)
                        .map(|dot| div().flex_none().ml(px(3.5)).mr(px(1.5)).child(dot)),
                ),
        )
        .into_any_element()
}

/// 左栏里一段的小标题。
pub fn side_head(first: bool, text: &str, cx: &App) -> Div {
    h_flex()
        .w_full()
        .h(px(30.))
        .when(!first, |head| head.mt(px(6.)))
        .px(px(10.))
        .pb(px(5.))
        .items_end()
        .text_size(ui::text_px(12.))
        .text_color(cx.theme().muted_foreground)
        .child(div().flex_1().min_w_0().truncate().child(text.to_string()))
}

/// 主区中间的图标、标题、原因，按钮由用的人接在后面。
pub fn notes(
    icon: IconName,
    title: impl Into<SharedString>,
    text: &str,
    why: &str,
    cx: &App,
) -> Div {
    let muted = cx.theme().muted_foreground;
    let fg = cx.theme().foreground;
    gpui_kit::component::v_flex()
        .flex_1()
        .size_full()
        .min_h_0()
        .items_center()
        .justify_center()
        .gap(px(12.))
        .p(px(20.))
        .text_color(muted)
        .child(Icon::new(icon).size(px(34.)).text_color(muted))
        .child(
            div()
                .text_size(ui::text_px(15.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg)
                .child(title.into()),
        )
        .when(!text.is_empty(), |el| {
            el.child(
                div()
                    .max_w(px(640.))
                    .text_size(ui::text_px(13.))
                    .child(text.to_string()),
            )
        })
        .when(!why.is_empty(), |el| {
            el.child(
                div()
                    .id("plugin-why")
                    .test_support()
                    .max_w(px(640.))
                    .whitespace_normal()
                    .font_family(fr_ui::fonts::mono())
                    .text_size(ui::text_px(12.5))
                    .line_height(relative(1.6))
                    .child(
                        gpui_kit::component::text::TextView::markdown(
                            "plugin-why-text",
                            plain(why),
                        )
                        .selectable(true),
                    ),
            )
        })
}

/// 一段纯文字写成 Markdown：能选字，样子照原来的。
pub fn plain(text: &str) -> String {
    fr_core::md_link::rewrite_plain(text, &[], |_| false)
}
