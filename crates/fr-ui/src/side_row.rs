//! 左栏的行，会话页和远程页共用：行高、圆角、缩进，顶上的导航行，选中、悬停的底色，行尾的小按钮。

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::ui;

/// 一行的高度
pub const ROW_HEIGHT: f32 = 32.;
/// 分组那一行（仓库、主机）的高度
pub const FOLDER_HEIGHT: f32 = 30.;
/// 分组下面的行的缩进：图标和分组名对齐（左边 10、色块 16、间隔 10）
pub const INDENT: f32 = 36.;
/// 行的圆角
pub const ROW_RADIUS: f32 = 8.;
/// 左栏里放行的一块两边留多少：右边多的是滚动条的位置
pub const PAD_LEFT: f32 = 8.;
pub const PAD_RIGHT: f32 = 11.;
/// 一行里两边留多少
pub const ROW_LEFT: f32 = 10.;
pub const ROW_RIGHT: f32 = 6.;

/// 一行的外壳：圆角，选中（`on`）的底色和字重，悬停的底色，`group` 给行尾悬停才出现的按钮用。高度是
/// [`ROW_HEIGHT`]，左右留白、间隔由各行定。
pub fn row_shell(
    id: impl Into<ElementId>,
    group: &'static str,
    on: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (selected, hover) = (theme.sidebar_accent, theme.list_hover);
    h_flex()
        .id(id)
        .group(group)
        .relative()
        .flex_none()
        .w_full()
        .h(px(ROW_HEIGHT))
        .rounded(px(ROW_RADIUS))
        .cursor_pointer()
        .text_size(ui::text_px(13.5))
        .when(on, |el| el.bg(selected).font_weight(FontWeight::MEDIUM))
        .when(!on, |el| el.hover(|s| s.bg(hover)))
}

/// 左栏顶上的一行（「定时任务」「已归档」）；`on` 是右边正显示着它。
pub fn nav_row(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    on: bool,
    cx: &App,
) -> Stateful<Div> {
    nav_row_at(id, icon, label, on, cx)
}

/// 同上，编号、文字不是写死的（设置、管理主机的各页）。
pub fn nav_row_at(
    id: impl Into<ElementId>,
    icon: IconName,
    label: impl Into<SharedString>,
    on: bool,
    cx: &App,
) -> Stateful<Div> {
    let icon = (Icon::new(icon).size(px(16.)).flex_none()).text_color(nav_color(on, cx));
    nav_row_with(id, icon, label, on, cx)
}

/// 导航行、分组前面的图标：带一点主色，选中时是主色。
pub fn nav_color(on: bool, cx: &App) -> Hsla {
    match on {
        true => cx.theme().link,
        false => ui::tones(cx).icon,
    }
}

/// 同上，图标自己画。
pub fn nav_row_with(
    id: impl Into<ElementId>,
    icon: impl IntoElement,
    label: impl Into<SharedString>,
    on: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (fg, selected, hover) = (theme.foreground, theme.sidebar_accent, theme.list_hover);
    h_flex()
        .id(id)
        .flex_none()
        .h(px(ROW_HEIGHT))
        .pl(px(ROW_LEFT))
        .pr(px(ROW_RIGHT))
        .gap(px(10.))
        .rounded(px(ROW_RADIUS))
        .cursor_pointer()
        .text_size(ui::text_px(13.5))
        .text_color(fg)
        .when(on, |row| row.bg(selected).font_weight(FontWeight::MEDIUM))
        .when(!on, |row| row.hover(|s| s.bg(hover)))
        .child(icon)
        .child(div().flex_1().min_w_0().truncate().child(label.into()))
}

/// 顶上一行右边的字（几条、几个失败）。
pub fn nav_note(text: impl Into<SharedString>, color: Hsla) -> Div {
    div()
        .flex_none()
        .text_size(ui::text_px(12.))
        .font_weight(FontWeight::NORMAL)
        .text_color(color)
        .child(text.into())
}

/// 列表的底边：最后几行渐渐隐去。放在列表外面那一层（要是 `relative` 的），`panel` 是左栏的底色。
pub fn fade(panel: Hsla) -> Div {
    div()
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .h(px(26.))
        .bg(linear_gradient(
            180.,
            linear_color_stop(panel.opacity(0.), 0.),
            linear_color_stop(panel, 1.),
        ))
}

/// 行尾鼠标移上去才出现的小按钮。
pub fn row_button(id: impl Into<ElementId>, icon: IconName, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let (fg, muted, hover) = (
        theme.foreground,
        theme.muted_foreground,
        theme.secondary_hover,
    );
    div()
        .id(id)
        .flex_none()
        .size(px(24.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .text_color(muted)
        .hover(|s| s.bg(hover).text_color(fg))
        .child(Icon::new(icon).size(px(15.)))
}
