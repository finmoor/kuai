//! 列表加详情的几页（Git 的几页、远程、任务、插件）共用的画法：宽时左右两栏，窄时上下排；详情在一块圆角
//! 的面上。

use fr_core::i18n::tr;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::ui::{self, Faces as _};

/// 画列表、详情用的颜色，每帧取一次。
#[derive(Clone, Copy)]
pub struct Look {
    pub fg: Hsla,
    pub muted: Hsla,
    pub dim: Hsla,
    /// 选中的行：底，图标
    pub selected: Hsla,
    pub act: Hsla,
    pub hover: Hsla,
    pub danger: Hsla,
    pub warning: Hsla,
    /// 引用小牌的底；当前分支的
    pub chip: Hsla,
    pub trunk: Hsla,
}

impl Look {
    pub fn of(cx: &App) -> Look {
        let (theme, tones) = (cx.theme(), ui::tones(cx));
        Look {
            fg: theme.foreground,
            muted: theme.muted_foreground,
            dim: tones.dim,
            selected: theme.list_active,
            act: theme.link,
            hover: theme.list_hover,
            danger: theme.danger,
            warning: theme.warning,
            // 选中的行上也看得出：不用选中的那个底色
            chip: theme.foreground.opacity(0.09),
            trunk: tones.card.blend(tones.trunk.opacity(0.26)),
        }
    }
}

/// 右边看内容的那一块圆角的面（改动、提交详情、主机详情……）：比底色高一点，里面竖着排。外面右边、下面
/// 让开 [`SHEET_GAP`]。
pub fn sheet(cx: &App) -> Div {
    v_flex()
        .relative()
        .size_full()
        .rounded(px(SHEET_RADIUS))
        .sheet_face(cx)
        .overflow_hidden()
}

const SHEET_RADIUS: f32 = 14.;

/// 盖在 [`sheet`] 最上面的下面两个圆角（放在最后一个）：GPUI 按方的裁，里面带底色的行（改动的行）滚到底会把
/// 圆角填成直角，这里用外面的底色把角补回来。
pub fn corners(cx: &App) -> impl IntoElement + use<> {
    let ground = cx.theme().background;
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let r = px(SHEET_RADIUS);
            let (top, low) = (bounds.bottom() - r, bounds.bottom());
            for (side, to, sweep) in [
                (bounds.left(), bounds.left() + r, false),
                (bounds.right(), bounds.right() - r, true),
            ] {
                let mut path = PathBuilder::fill();
                path.move_to(point(side, low));
                path.line_to(point(side, top));
                path.arc_to(point(r, r), px(0.), false, sweep, point(to, low));
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, ground);
                }
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

/// 见 [`sheet`]
pub const SHEET_GAP: f32 = 10.;

/// 一行多高：标题一行、小字一行
pub const ROW: f32 = 48.;
/// 左右两栏时列表多宽
const LIST: f32 = 340.;
/// 右边不到这么宽就上下排
const STACK_BELOW: f32 = 700.;
/// 上下排时详情占多少
const BELOW: f32 = 0.55;

/// 右边 `main` 这么宽时是不是上下排。
pub fn stacked(main: f32) -> bool {
    main < STACK_BELOW
}

/// 占一页的页头：标题，后面一句小字，右边一排按钮（主按钮在最右）。
pub fn page_head(
    title: impl Into<SharedString>,
    note: impl Into<SharedString>,
    buttons: impl IntoElement,
    cx: &App,
) -> Div {
    let note: SharedString = note.into();
    h_flex()
        .flex_none()
        .w_full()
        .min_h(px(48.))
        .py(px(6.))
        .pl(px(24.))
        .pr(px(14.))
        .gap(px(14.))
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .items_baseline()
                .gap(px(10.))
                .child(
                    ui::clipped("page-title", title)
                        .flex_shrink(1.)
                        .text_size(ui::text_px(15.))
                        .line_height(px(22.))
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .when(!note.is_empty(), |head| {
                    head.child(
                        ui::clipped("page-note", note)
                            .flex_shrink(20.)
                            .text_size(ui::text_px(12.5))
                            .text_color(cx.theme().muted_foreground),
                    )
                }),
        )
        .child(buttons)
}

/// 同上，标题前面有返回按钮的。
pub fn back_head(
    back: impl IntoElement,
    title: impl Into<SharedString>,
    note: impl Into<SharedString>,
    buttons: impl IntoElement,
    cx: &App,
) -> Div {
    h_flex().flex_none().w_full().pl(px(16.)).child(back).child(
        page_head(title, note, buttons, cx)
            .flex_1()
            .min_w_0()
            .pl(px(6.)),
    )
}

/// 顶上的一行：左边一句话或分栏、过滤，右边按钮。
pub fn top() -> Div {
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
pub fn create(id: &'static str, label: &'static str) -> Button {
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

/// 页头上的次要按钮，和 [`create`] 一样高。
pub fn aside(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    ui::page_button(Button::new(id).secondary().flex_none(), label)
}

/// 页头上的「刷新」；`busy` 时图标换成筷子。
pub fn refresh(id: &'static str, busy: bool, cx: &App) -> Button {
    let button = Button::new(id)
        .ghost()
        .small()
        .flex_none()
        .size(px(30.))
        .rounded(px(8.))
        .tooltip(tr("刷新"));
    match busy {
        true => (button.loading(true)).child(crate::marks::sticks(15.)),
        false => button.icon(
            Icon::new(IconName::RefreshCw)
                .size(px(16.))
                .text_color(cx.theme().muted_foreground),
        ),
    }
}

/// 详情里的「⋯」。
pub fn more(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .h(px(26.))
        .icon(ui::icon(IconName::Ellipsis))
        .accessibility_label(tr("更多"))
}

/// 列表和详情。
pub fn panes(list: impl IntoElement, detail: impl IntoElement, main: f32, cx: &App) -> AnyElement {
    split(list, detail, LIST, stacked(main), cx)
}

/// 同上，自己定列表多宽、是不是上下排。
pub fn split(
    list: impl IntoElement,
    detail: impl IntoElement,
    wide: f32,
    stacked: bool,
    cx: &App,
) -> AnyElement {
    let list = div().overflow_hidden().child(list);
    let pane = sheet(cx).child(detail).child(corners(cx));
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
pub fn row(id: impl Into<ElementId>, on: bool, look: Look) -> Stateful<Div> {
    h_flex()
        .id(id)
        .size_full()
        .px(px(12.))
        .gap(px(12.))
        .rounded(px(10.))
        .cursor_pointer()
        .when(on, |row| {
            row.bg(look.selected).font_weight(FontWeight::MEDIUM)
        })
        .when(!on, |row| row.hover(|s| s.bg(look.hover)))
}

pub fn slot(row: impl IntoElement) -> AnyElement {
    div()
        .flex_none()
        .h(px(ROW))
        .w_full()
        .px(px(8.))
        .child(row)
        .into_any_element()
}

/// 一行里的字：标题，下面一行小字。
pub fn words(
    id: (&'static str, usize),
    title: impl Into<SharedString>,
    small: impl Into<SharedString>,
    look: Look,
) -> Div {
    let (name, ix) = id;
    let below = ElementId::NamedInteger(format!("{name}-small").into(), ix as u64);
    let small: SharedString = small.into();
    v_flex()
        .flex_1()
        .min_w_0()
        .child(ui::clipped((name, ix), title).text_size(ui::text_px(13.5)))
        // 没有第二行的不占地方，不然名称偏上
        .when(!small.is_empty(), |words| {
            words.child(
                ui::clipped(below, small)
                    .text_size(ui::text_px(12.))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(look.muted),
            )
        })
}

/// 一行右边的那一格。
pub fn cell(look: Look) -> Div {
    h_flex()
        .flex_none()
        .gap(px(6.))
        .whitespace_nowrap()
        .text_size(ui::text_px(12.5))
        .font_weight(FontWeight::NORMAL)
        .text_color(look.muted)
}

/// 详情：整块一起滚。
pub fn info(id: &'static str) -> Stateful<Div> {
    v_flex()
        .id(id)
        .size_full()
        .overflow_y_scroll()
        .px(px(24.))
        .pt(px(18.))
        .pb(px(24.))
}

pub fn title(id: &'static str, text: impl Into<SharedString>) -> Div {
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
pub fn meta(look: Look) -> Div {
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
pub fn acts() -> Div {
    h_flex().flex_none().mt(px(12.)).flex_wrap().gap(px(6.))
}

/// 一段的标题，后面跟个数。
pub fn head(text: impl Into<SharedString>, count: Option<String>, look: Look) -> Div {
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
pub fn facts<L: IntoElement>(rows: Vec<(L, AnyElement)>, look: Look) -> Div {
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

/// 要留意的一条：淡底，前面一个图标，后面一句话和按钮由调用的地方接上。
pub fn strip(icon: IconName, color: Hsla, cx: &App) -> Div {
    h_flex()
        .flex_none()
        .w_full()
        .min_h(px(38.))
        .pl(px(14.))
        .pr(px(8.))
        .py(px(6.))
        .gap(px(10.))
        .rounded(px(11.))
        .card_face(cx)
        .text_size(ui::text_px(13.))
        .line_height(px(20.))
        .child(Icon::new(icon).size(px(16.)).flex_none().text_color(color))
}

/// 面里的一句话：正在读、没有、读不到。
pub fn nt(text: impl Into<SharedString>, look: Look) -> Div {
    div()
        .flex_none()
        .whitespace_normal()
        .text_size(ui::text_px(13.))
        .line_height(px(20.))
        .text_color(look.muted)
        .child(text.into())
}

/// 占一页的表单里名称那一列多宽
pub const FORM_LABEL: f32 = 104.;

/// 表单里一行的名称：写着字的，搜索设置能找到、点亮这一行。
pub trait FormLabel: IntoElement {
    fn name(&self) -> Option<&str> {
        None
    }
}

impl FormLabel for &'static str {
    fn name(&self) -> Option<&str> {
        Some(self)
    }
}

impl FormLabel for SharedString {
    fn name(&self) -> Option<&str> {
        Some(self)
    }
}

impl FormLabel for Empty {}
impl FormLabel for Div {}
impl FormLabel for AnyElement {}

/// 占一页的表单里的一行：左边名称，右边填的地方。没有名称的也让出那一列，和上面对齐。
pub fn form_row(label: impl FormLabel, body: impl IntoElement, cx: &App) -> Div {
    h_flex()
        .children(label.name().and_then(|name| crate::lit::on(name, cx)))
        .w_full()
        .items_start()
        .gap(px(16.))
        .child(
            div()
                .flex_none()
                .w(px(FORM_LABEL))
                .pt(px(6.))
                .text_size(ui::text_px(13.))
                .line_height(px(20.))
                .text_color(cx.theme().muted_foreground)
                .whitespace_normal()
                .child(label),
        )
        .child(v_flex().flex_1().min_w_0().gap(px(6.)).child(body))
}

/// 表单里填的地方下面、旁边的一句小字。
pub fn form_note(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_size(ui::text_px(12.5))
        .line_height(px(19.))
        .text_color(cx.theme().muted_foreground)
        .whitespace_normal()
        .child(text.into())
}

/// 表单右边淡底的卡片（连接路径、主机要求）；放不下时排到表单下面。
pub fn form_card(cx: &App) -> Div {
    v_flex()
        .flex_none()
        .w(px(260.))
        .mt(px(2.))
        .px(px(18.))
        .pt(px(16.))
        .pb(px(18.))
        .gap(px(10.))
        .rounded(px(16.))
        .card_face(cx)
}

/// 占一页的表单：顶上标题、右边一排按钮（主按钮在最右），下面表单和 [`form_card`] 并排。
pub fn form_page(
    id: &'static str,
    title: impl Into<SharedString>,
    buttons: impl IntoElement,
    form: impl IntoElement,
    card: impl IntoElement,
    scroll: Option<&ScrollHandle>,
    cx: &App,
) -> Div {
    v_flex()
        .size_full()
        .bg(cx.theme().background)
        .child(page_head(title, "", buttons, cx))
        .child(
            div()
                .id(id)
                .when_some(scroll, |el, scroll| el.track_scroll(scroll))
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(
                    h_flex()
                        .w_full()
                        .max_w(px(988.))
                        .mx_auto()
                        .px(px(24.))
                        .pt(px(12.))
                        .pb(px(40.))
                        .flex_wrap()
                        .items_start()
                        .gap_x(px(40.))
                        .gap_y(px(20.))
                        .child(div().flex_1().min_w(px(420.)).child(form))
                        .child(card),
                )
                .children(scroll.map(crate::lit::keeper)),
        )
}
