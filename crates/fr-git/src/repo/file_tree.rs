//! 文件清单的排法：平铺，或者按目录排成树。本地修改、提交详情、比较三处共用同一套，
//! 树形还是平铺记在设置里（`Settings::file_tree`），三处一起变。
//!
//! 树形里一串只有一个子目录、自己没有文件的目录并成一行（`crates/fr-app/src/repo`），
//! 目录行右边是里面的文件数；同一层里目录在前、文件在后，都不分大小写按名字排。

use fr_core::i18n::tr;
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 树形里每深一层往右缩进多少。
pub(super) const INDENT: f32 = 14.;
/// 树形里文件那一行最前面空出来的宽度：和目录那一行的箭头一样宽（见 [`dir_cells`]）。
pub(super) const FILE_LEAD: f32 = 12.;

pub(super) use fr_core::file_tree::{Row, Sum, matches, rows, split_name, sums, within};

/// 改动的种类：行尾一个字母，新增的绿，删除的红，别的带一点主色；有冲突的写「冲突」。
pub(super) fn kind_mark(letter: impl Into<SharedString>, conflict: bool, cx: &App) -> Div {
    let (letter, tones): (SharedString, _) = (letter.into(), ui::tones(cx));
    let color = match letter.as_ref() {
        "A" | "U" => tones.add_fg,
        "D" => tones.del_fg,
        _ => tones.icon_mark,
    };
    let cell = div()
        .flex_none()
        .min_w(px(12.))
        .text_right()
        .text_size(ui::text_px(12.));
    match conflict {
        true => cell.text_color(cx.theme().warning).child(tr("冲突")),
        false => (cell.font_family(fr_ui::fonts::mono()))
            .text_color(color)
            .child(letter),
    }
}

/// 一行里的文件：目录淡、放不下时先省略目录，文件名一直看得全。树形里（`bare`）只写文件名，目录在上面的
/// 行里。悬停看 `tip`（改了名的写旧的和新的）。
pub(super) fn file_name(
    id: impl Into<ElementId>,
    path: &str,
    tip: String,
    bare: bool,
    cx: &App,
) -> Stateful<Div> {
    let cut = path.rfind('/').map_or(0, |at| at + 1);
    let (dir, name) = (path[..cut].to_string(), path[cut..].to_string());
    h_flex()
        .id(id)
        .flex_1()
        .min_w_0()
        .whitespace_nowrap()
        .when(!bare && !dir.is_empty(), |line| {
            line.child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(cx.theme().muted_foreground)
                    .child(ui::one_line(dir)),
            )
        })
        .child(
            div()
                .flex_none()
                .max_w_full()
                .truncate()
                .child(ui::one_line(name)),
        )
        .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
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
    let mut cells: Vec<AnyElement> = dir_name(id, label, path, open, 1., cx).into();
    cells.push(
        div()
            .flex_none()
            .text_size(fr_ui::ui::text_px(11.))
            .text_color(cx.theme().muted_foreground)
            .child(files.to_string())
            .into_any_element(),
    );
    cells
}

/// 目录那一行开头的：箭头、文件夹图标、名字。`grow` 是 1 时名字占满剩下的，0 时后面紧跟别的。
pub(super) fn dir_name(
    id: impl Into<ElementId>,
    label: &str,
    path: &str,
    open: bool,
    grow: f32,
    cx: &App,
) -> [AnyElement; 3] {
    [
        ui::icon_small(if open {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        })
        .flex_none()
        .text_color(cx.theme().muted_foreground)
        .into_any_element(),
        ui::icon(if open {
            IconName::FolderOpen
        } else {
            IconName::Folder
        })
        .flex_none()
        .text_color(ui::tones(cx).icon_file)
        .into_any_element(),
        ui::clipped_with_tip(id, label.to_string(), path.to_string())
            .flex_grow(grow)
            .text_ellipsis_start()
            .into_any_element(),
    ]
}

/// 清单标题行右边的两个按钮：树形、平铺。`pick` 收到的是「要不要树形」。
pub(super) fn mode_toggle<F: Fn(bool, &mut Window, &mut App) + Clone + 'static>(
    id: &'static str,
    tree: bool,
    cx: &App,
    pick: F,
) -> impl IntoElement + use<F> {
    let (to_tree, to_flat) = (pick.clone(), pick);
    h_flex()
        .flex_none()
        .gap(px(2.))
        .child(
            ui::toggle_button(Button::new((id, 0usize)), tree, cx)
                .xsmall()
                .icon(ui::icon(IconName::ListTree))
                .tooltip(tr("按目录显示"))
                .on_click(move |_, window, cx| to_tree(true, window, cx)),
        )
        .child(
            ui::toggle_button(Button::new((id, 1usize)), !tree, cx)
                .xsmall()
                .icon(ui::icon(IconName::List))
                .tooltip(tr("平铺显示"))
                .on_click(move |_, window, cx| to_flat(false, window, cx)),
        )
}
