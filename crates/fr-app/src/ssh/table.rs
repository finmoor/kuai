//! 端口转发、快捷命令、密钥三页共用的样子（第五版的 `.pg`、`.tbl`、`.addrow`）：页顶一行、
//! 添加用的一行、表头和表格行。

use super::*;

/// 表格行的高度
pub(super) const ROW: f32 = 40.;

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

/// 页顶一行：标题、数量、保存在哪台主机（别的主机的窗口里才写），按钮接在后面。
pub(super) fn head(
    title: &'static str,
    count: SharedString,
    kept: Option<SharedString>,
    cx: &App,
) -> Div {
    let muted = cx.theme().muted_foreground;
    h_flex()
        .flex_none()
        .h(px(56.))
        .pl(px(20.))
        .pr(px(16.))
        .gap(px(8.))
        .child(
            div()
                .flex_none()
                .text_size(ui::text_px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            div()
                .flex_none()
                .text_size(ui::text_px(13.))
                .text_color(muted)
                .child(count),
        )
        .children(kept.map(|text| {
            h_flex()
                .flex_none()
                .ml(px(8.))
                .gap(px(6.))
                .text_size(ui::text_px(12.5))
                .text_color(muted)
                .child(Icon::new(IconName::Server).size(px(13.)))
                .child(text)
        }))
        .child(div().flex_1())
}

/// 添加、编辑用的那一行（带边框的卡片）。
pub(super) fn add_row(cx: &App) -> Div {
    add_card(h_flex(), cx)
}

/// 同 [`add_row`]，里面分上下几排（各排用 [`h_flex`]）。
pub(super) fn add_rows(cx: &App) -> Div {
    add_card(v_flex(), cx)
}

fn add_card(card: Div, cx: &App) -> Div {
    let border = cx.theme().border;
    let bg = ui::tones(cx).card;
    card.flex_none()
        .mx(px(20.))
        .mb(px(10.))
        .p(px(10.))
        .gap(px(8.))
        .rounded(px(12.))
        .border_1()
        .border_color(border)
        .bg(bg)
}

/// 几选一的那一条（「ED25519 / RSA 4096」）：里面放 [`segment`]。
pub(super) fn segments(cx: &App) -> Div {
    h_flex()
        .flex_none()
        .p(px(2.))
        .gap(px(2.))
        .rounded(px(9.))
        .bg(cx.theme().list_hover)
}

/// 其中一格；`on` 是选中的。
pub(super) fn segment(
    id: &'static str,
    label: impl Into<SharedString>,
    on: bool,
    cx: &App,
) -> Stateful<Div> {
    let (fg, muted) = (cx.theme().foreground, cx.theme().muted_foreground);
    let lift = ui::tones(cx).lift;
    div()
        .id(id)
        .h(px(26.))
        .px(px(12.))
        .flex()
        .items_center()
        .rounded(px(7.))
        .text_size(ui::text_px(13.))
        .text_color(if on { fg } else { muted })
        .when(on, |seg| seg.bg(lift))
        .when(!on, |seg| seg.cursor_pointer().hover(|s| s.text_color(fg)))
        .child(label.into())
}

/// 表头。
pub(super) fn header(cols: &[(Col, &'static str)], cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    let mut row = h_flex()
        .flex_none()
        .h(px(30.))
        .mx(px(12.))
        .px(px(12.))
        .gap(px(14.))
        .text_size(ui::text_px(12.))
        .text_color(muted);
    for (col, label) in cols {
        row = row.child(col.cell().child(*label));
    }
    row
}

/// 表格的一行（悬停变底色）；各列用 [`Col::cell`] 接在后面。
pub(super) fn row(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    let hover = cx.theme().list_hover;
    h_flex()
        .id(id)
        .flex_none()
        .h(px(ROW))
        .px(px(12.))
        .gap(px(14.))
        .rounded(px(9.))
        .text_size(ui::text_px(13.5))
        .hover(move |s| s.bg(hover))
}

/// 名称一格：前面一个图标，名字加粗，后面可以跟小标。
pub(super) fn name_cell(
    id: impl Into<ElementId>,
    icon: IconName,
    color: Hsla,
    name: impl Into<SharedString>,
) -> Div {
    h_flex()
        .gap(px(10.))
        .child(Icon::new(icon).size(px(14.)).flex_none().text_color(color))
        .child(
            ui::clipped(id, name)
                .min_w_0()
                .font_weight(FontWeight::MEDIUM),
        )
}

/// 名字后面的小标（「默认」）。
pub(super) fn tag(text: &'static str, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex_none()
        .px(px(5.))
        .rounded(px(5.))
        .border_1()
        .border_color(theme.border)
        .text_size(ui::text_px(12.))
        .text_color(theme.muted_foreground)
        .child(text)
}

/// 等宽、淡色的一格（命令、指纹）。
pub(super) fn mono(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let text: SharedString = text.into();
    ui::clipped_with_tip(id, text.clone(), text)
        .font_family(crate::fonts::mono())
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
