//! 端口转发、快捷命令、密钥三页共用的样子：页顶一行、添加用的一行、一条一行的列表。

use super::*;
use fr_ui::ui::Faces as _;

/// 一行的高度：名称一行、小字一行
const ROW: f32 = 48.;

/// 一列有多宽。
#[derive(Clone, Copy)]
pub(super) enum Col {
    /// 分剩下的宽度：占几份、最窄多少
    Share(f32, f32),
    Fixed(f32),
}

impl Col {
    pub(super) fn cell(self) -> Div {
        let cell = match self {
            Col::Share(share, min) => div()
                .flex_grow(share)
                .flex_shrink(1.)
                .flex_basis(px(0.))
                .min_w(px(min)),
            Col::Fixed(width) => div().flex_none().w(px(width)),
        };
        cell.overflow_hidden()
    }
}

/// 页顶一行：标题，后面一句小字（几条、保存在哪台主机），按钮接在后面。
pub(super) fn head(title: &'static str, note: Vec<SharedString>, cx: &App) -> Div {
    let note = note.join(" · ");
    h_flex()
        .flex_none()
        .min_h(px(48.))
        .py(px(6.))
        .pl(px(24.))
        .pr(px(14.))
        .gap(px(6.))
        .child(
            div()
                .flex_none()
                .text_size(ui::text_px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            ui::clipped("ssh-table-note", note)
                .flex_1()
                .ml(px(4.))
                .text_size(ui::text_px(12.5))
                .text_color(cx.theme().muted_foreground),
        )
}

/// 添加、编辑用的那一行（淡底的一块）。
pub(super) fn add_row(cx: &App) -> Div {
    add_card(h_flex(), cx)
}

/// 同 [`add_row`]，里面分上下几排（各排用 [`h_flex`]）。
pub(super) fn add_rows(cx: &App) -> Div {
    add_card(v_flex(), cx)
}

fn add_card(card: Div, cx: &App) -> Div {
    card.flex_none()
        .mx(px(12.))
        .mb(px(8.))
        .p(px(12.))
        .gap(px(8.))
        .rounded(px(12.))
        .card_face(cx)
}

/// 一行（悬停变底色）；各列用 [`Col::cell`] 接在后面。
pub(super) fn row(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    let hover = cx.theme().list_hover;
    h_flex()
        .id(id)
        .flex_none()
        .h(px(ROW))
        .px(px(12.))
        .gap(px(12.))
        .rounded(px(10.))
        .text_size(ui::text_px(13.5))
        .hover(move |s| s.bg(hover))
}

/// 名称一格：名称，下面一行小字（没有的不占位置）。
pub(super) fn name_cell(
    id: (&'static str, usize),
    name: impl Into<SharedString>,
    small: impl Into<SharedString>,
    cx: &App,
) -> Div {
    let small: SharedString = small.into();
    let below = ElementId::NamedInteger(format!("{}-small", id.0).into(), id.1 as u64);
    v_flex()
        .min_w_0()
        .child(ui::clipped(id, name))
        .when(!small.is_empty(), |cell| {
            cell.child(
                ui::clipped(below, small)
                    .text_size(ui::text_px(12.))
                    .text_color(cx.theme().muted_foreground),
            )
        })
}

/// 等宽、淡色的一格（命令、指纹）。
pub(super) fn mono(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let text: SharedString = text.into();
    ui::clipped_with_tip(id, text.clone(), text)
        .font_family(fr_ui::fonts::mono())
        .text_size(ui::text_px(12.5))
        .text_color(cx.theme().muted_foreground)
}

/// 表格空着时中间的一句。
pub(super) fn empty(text: &'static str, cx: &App) -> Div {
    div()
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .text_size(ui::text_px(13.))
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

/// 装表格行的那一块：能上下滚。
pub(super) fn body(id: &'static str, rows: Vec<AnyElement>) -> Stateful<Div> {
    v_flex()
        .id(id)
        .flex_1()
        .min_h_0()
        .px(px(12.))
        .pb(px(12.))
        .overflow_y_scroll()
        .children(rows)
}
