//! 文件清单的排法：平铺，或者按目录排成树。本地修改、提交详情、比较三处共用同一套，
//! 树形还是平铺记在设置里（`Settings::file_tree`），三处一起变。
//!
//! 树形里一串只有一个子目录、自己没有文件的目录并成一行（`crates/fr-app/src/repo`），
//! 目录行右边是里面的文件数；同一层里目录在前、文件在后，都不分大小写按名字排。

use fr_core::i18n::tr;
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 树形里每深一层往右缩进多少。
pub(super) const INDENT: f32 = 14.;
/// 树形里文件那一行最前面空出来的宽度：和目录那一行的箭头一样宽（见 [`dir_cells`]）。
pub(super) const FILE_LEAD: f32 = 12.;

pub(super) use fr_core::file_tree::{Row, matches, rows, split_name};

/// 改动的种类：一个带底色的小方块，里面一个字母，颜色分新增、修改、删除。
pub(super) fn kind_badge(letter: impl Into<SharedString>, color: Hsla) -> Div {
    div()
        .size(px(16.))
        .flex_none()
        .rounded(px(4.))
        .bg(color.opacity(0.16))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(10.5))
        .line_height(px(16.))
        .font_weight(FontWeight::BOLD)
        .text_color(color)
        .child(letter.into())
}

/// 目录那一行里面的东西：箭头、文件夹图标、名字、文件数。外面的行（高度、点击）调用的人自己包。
///
/// 树形里文件那一行最前面也留出箭头那么宽（[`FILE_LEAD`]），改动的小方块对着文件夹图标、名字对着
/// 文件夹的名字：同一层的文件和目录对齐，下一层整个往右缩一格，看得出谁在谁里面。
pub(super) fn dir_cells(
    id: impl Into<ElementId>,
    label: &str,
    path: &str,
    files: usize,
    open: bool,
    cx: &App,
) -> Vec<AnyElement> {
    let muted = cx.theme().muted_foreground;
    vec![
        ui::icon_small(if open {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        })
        .flex_none()
        .text_color(muted)
        .into_any_element(),
        ui::icon(if open {
            IconName::FolderOpen
        } else {
            IconName::Folder
        })
        .flex_none()
        .text_color(cx.theme().muted_foreground)
        .into_any_element(),
        ui::clipped_with_tip(id, label.to_string(), path.to_string())
            .flex_1()
            .text_ellipsis_start()
            .into_any_element(),
        div()
            .flex_none()
            .text_size(fr_ui::ui::text_px(11.))
            .text_color(muted)
            .child(files.to_string())
            .into_any_element(),
    ]
}

/// 清单标题行右边的两个按钮：树形、平铺。`pick` 收到的是「要不要树形」。
pub(super) fn mode_toggle(
    id: &'static str,
    tree: bool,
    pick: impl Fn(bool, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let (to_tree, to_flat) = (pick.clone(), pick);
    h_flex()
        .flex_none()
        .gap(px(2.))
        .child(
            Button::new((id, 0usize))
                .xsmall()
                .ghost()
                .icon(ui::icon(IconName::ListTree))
                .selected(tree)
                .tooltip(tr("按目录显示"))
                .on_click(move |_, window, cx| to_tree(true, window, cx)),
        )
        .child(
            Button::new((id, 1usize))
                .xsmall()
                .ghost()
                .icon(ui::icon(IconName::List))
                .selected(!tree)
                .tooltip(tr("平铺显示"))
                .on_click(move |_, window, cx| to_flat(false, window, cx)),
        )
}
