//! 列表加详情的几页（合并请求、工作树、子仓库）共用的画法：宽时左右两栏，窄时上下排；详情在一块圆角的面上。

use fr_core::i18n::tr;
use fr_core::tf;
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::history::{Look, format_time};
use super::subs::Summary;
use super::{SHEET_GAP, sheet};

/// 一行多高：标题一行、小字一行
pub(super) const ROW: f32 = 48.;
/// 左右两栏时列表多宽
const LIST: f32 = 340.;
/// 右边不到这么宽就上下排
const STACK_BELOW: f32 = 700.;
/// 上下排时详情占多少
const BELOW: f32 = 0.55;

/// 右边 `main` 这么宽时是不是上下排。
pub(super) fn stacked(main: f32) -> bool {
    main < STACK_BELOW
}

/// 顶上的一行：左边一句话或分栏、过滤，右边按钮。
pub(super) fn top() -> Div {
    h_flex()
        .flex_none()
        .w_full()
        .min_h(px(40.))
        .pl(px(20.))
        .pr(px(16.))
        .pb(px(6.))
        .gap(px(6.))
}

/// 顶上右边的主按钮（「创建…」「新建工作树…」）。
pub(super) fn create(id: &'static str, label: &'static str) -> Button {
    Button::new(id)
        .primary()
        .small()
        .flex_none()
        .h(px(30.))
        .px(px(12.))
        .rounded(px(9.))
        .accessibility_label(label)
        .child(
            h_flex()
                .gap(px(6.))
                .text_size(ui::text_px(13.))
                .child(Icon::new(IconName::Plus).size(px(15.)))
                .child(label),
        )
}

/// 详情里的「⋯」。
pub(super) fn more(id: &'static str) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .h(px(26.))
        .icon(ui::icon(IconName::Ellipsis))
        .accessibility_label(tr("更多"))
}

/// 列表和详情。
pub(super) fn panes(
    list: impl IntoElement,
    detail: impl IntoElement,
    main: f32,
    cx: &App,
) -> AnyElement {
    split(list, detail, LIST, stacked(main), cx)
}

/// 同上，自己定列表多宽、是不是上下排。
pub(super) fn split(
    list: impl IntoElement,
    detail: impl IntoElement,
    wide: f32,
    stacked: bool,
    cx: &App,
) -> AnyElement {
    let list = div().overflow_hidden().child(list);
    let pane = sheet(cx).child(detail);
    match stacked {
        false => h_flex()
            .flex_1()
            .min_h_0()
            .items_stretch()
            .child(list.flex_none().w(px(wide)).h_full())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .pr(px(SHEET_GAP))
                    .pb(px(SHEET_GAP))
                    .child(pane),
            )
            .into_any_element(),
        true => v_flex()
            .flex_1()
            .min_h_0()
            .child(list.flex_1().min_h_0().w_full())
            .child(
                div()
                    .flex_none()
                    .h(relative(BELOW))
                    .w_full()
                    .px(px(SHEET_GAP))
                    .pb(px(SHEET_GAP))
                    .child(pane),
            )
            .into_any_element(),
    }
}

/// 列表的一行：两边让开 8，里面圆角。`id` 之后的都加在里面那块上，放进 [`slot`]。
pub(super) fn row(id: impl Into<ElementId>, on: bool, look: Look) -> Stateful<Div> {
    h_flex()
        .id(id)
        .size_full()
        .px(px(12.))
        .gap(px(12.))
        .rounded(px(10.))
        .cursor_pointer()
        .when(on, |row| row.bg(look.selected))
        .when(!on, |row| row.hover(|s| s.bg(look.hover)))
}

pub(super) fn slot(row: impl IntoElement) -> AnyElement {
    div()
        .flex_none()
        .h(px(ROW))
        .w_full()
        .px(px(8.))
        .child(row)
        .into_any_element()
}

/// 一行里的字：标题，下面一行小字。
pub(super) fn words(
    id: (&'static str, usize),
    title: impl Into<SharedString>,
    small: impl Into<SharedString>,
    look: Look,
) -> Div {
    let (name, ix) = id;
    let below = ElementId::NamedInteger(format!("{name}-small").into(), ix as u64);
    v_flex()
        .flex_1()
        .min_w_0()
        .child(ui::clipped((name, ix), title).text_size(ui::text_px(13.5)))
        .child(
            ui::clipped(below, small)
                .text_size(ui::text_px(12.))
                .text_color(look.muted),
        )
}

/// 一行右边的那一格。
pub(super) fn cell(look: Look) -> Div {
    h_flex()
        .flex_none()
        .gap(px(6.))
        .whitespace_nowrap()
        .text_size(ui::text_px(12.5))
        .text_color(look.muted)
}

/// 详情：整块一起滚。
pub(super) fn info(id: &'static str) -> Stateful<Div> {
    v_flex()
        .id(id)
        .size_full()
        .overflow_y_scroll()
        .px(px(24.))
        .pt(px(18.))
        .pb(px(24.))
}

pub(super) fn title(id: &'static str, text: impl Into<SharedString>) -> Div {
    h_flex().flex_none().child(
        div()
            .id(id)
            .flex_1()
            .min_w_0()
            .whitespace_normal()
            .text_size(ui::text_px(17.))
            .line_height(px(26.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(text.into()),
    )
}

/// 标题下面的一行小字，几样并排，放不下时换行。
pub(super) fn meta(look: Look) -> Div {
    h_flex()
        .flex_none()
        .mt(px(6.))
        .flex_wrap()
        .gap_x(px(12.))
        .gap_y(px(4.))
        .text_size(ui::text_px(12.5))
        .text_color(look.muted)
}

/// 标题下面的一排按钮。
pub(super) fn acts() -> Div {
    h_flex().flex_none().mt(px(12.)).flex_wrap().gap(px(6.))
}

/// 一段的标题，后面跟个数。
pub(super) fn head(text: impl Into<SharedString>, count: Option<String>, look: Look) -> Div {
    h_flex()
        .flex_none()
        .mt(px(20.))
        .mb(px(4.))
        .min_h(px(20.))
        .gap(px(6.))
        .text_size(ui::text_px(12.))
        .text_color(look.muted)
        .child(text.into())
        .children(count.filter(|count| !count.is_empty()))
}

/// 名称和值，一行一样。
pub(super) fn facts(rows: Vec<(&'static str, AnyElement)>, look: Look) -> Div {
    v_flex()
        .flex_none()
        .mt(px(18.))
        .gap(px(8.))
        .text_size(ui::text_px(13.))
        .line_height(px(20.))
        .children(rows.into_iter().map(|(name, value)| {
            h_flex()
                .items_start()
                .gap(px(14.))
                .child(
                    div()
                        .flex_none()
                        .w(px(76.))
                        .text_color(look.muted)
                        .child(name),
                )
                .child(div().flex_1().min_w_0().whitespace_normal().child(value))
        }))
}

/// 面里的一句话：正在读、没有、读不到。
pub(super) fn nt(text: impl Into<SharedString>, look: Look) -> Div {
    div()
        .flex_none()
        .whitespace_normal()
        .text_size(ui::text_px(13.))
        .line_height(px(20.))
        .text_color(look.muted)
        .child(text.into())
}

/// 在哪个分支：分离的写提交。
pub(super) fn branch_of(branch: Option<&str>, head: Option<&str>) -> String {
    match (branch, head) {
        (Some(branch), _) => branch.to_string(),
        (None, Some(head)) => {
            tf!("分离的 HEAD（{head}）", head = &head[..head.len().min(8)])
        }
        (None, None) => tr("暂无提交").to_string(),
    }
}

/// 和上游差几个：「↑2 ↓1」「已同步」「无上游」。
fn sync(s: &Summary) -> String {
    let far = |arrow: &str, n: u64| (n > 0).then(|| format!("{arrow}{n}"));
    let parts: Vec<String> = [far("↑", s.ahead as u64), far("↓", s.behind as u64)]
        .into_iter()
        .flatten()
        .collect();
    match (parts.is_empty(), s.upstream) {
        (false, _) => parts.join(" "),
        (true, true) => tr("已同步").to_string(),
        (true, false) => tr("无上游").to_string(),
    }
}

/// 工作树、子仓库一行右边的两格：几个改动、和上游差几个。
pub(super) fn state_cells(summary: Option<&Summary>, look: Look) -> Vec<Div> {
    let Some(s) = summary else {
        return Vec::new();
    };
    if s.error.is_some() {
        return vec![cell(look).text_color(look.danger).child(tr("读取失败"))];
    }
    let changes = (s.changes > 0).then(|| cell(look).child(tf!("{n} 个改动", n = s.changes)));
    let sync = cell(look).min_w(px(50.)).justify_end().child(sync(s));
    changes.into_iter().chain([sync]).collect()
}

/// 详情里的几行：改动、同步、最近提交。
pub(super) fn state_facts(
    summary: Option<&Summary>,
    look: Look,
) -> Vec<(&'static str, AnyElement)> {
    let Some(s) = summary else {
        let reading = div().text_color(look.muted).child(tr("正在读取…"));
        return vec![(tr("改动"), reading.into_any_element())];
    };
    if let Some(error) = &s.error {
        let error = div().text_color(look.danger).child(error.clone());
        return vec![(tr("改动"), error.into_any_element())];
    }
    let changes = match s.changes {
        0 => tr("无").to_string(),
        n => n.to_string(),
    };
    let mut rows = vec![
        (tr("改动"), changes.into_any_element()),
        (tr("同步"), sync(s).into_any_element()),
    ];
    if s.time != 0 {
        let last = v_flex().child(s.subject.clone()).child(
            div()
                .text_size(ui::text_px(12.))
                .text_color(look.muted)
                .child(format_time(s.time)),
        );
        rows.push((tr("最近提交"), last.into_any_element()));
    }
    rows
}
