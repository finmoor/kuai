//! 各处共用的小部件和尺寸：图标、头像、计数的小圆角块、分组标题。
//!
//! 界面的层级靠三样东西：文字的三级颜色（正文、次要、最弱）、主色只用在「现在选中的」和
//! 「主要操作」上、同一类东西用同一个行高和圆角。这里把它们集中定下来，各个页面不各写各的。
//!
//! 选中有三种画法：当前的行、标签页是淡底加主色的字和图标；分段控件里选中的那格是实底白字；「选一个」的药丸、
//! 卡片是淡底加一圈主色（[`Faces::picked_face`]）。

use std::cell::Cell;
use std::rc::Rc;

use fr_core::i18n::tr;
use fr_core::tf;

use gpui_kit::assets::IconName;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{
    Button, ButtonCustomVariant, ButtonVariant, ButtonVariants as _,
};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::notification::{Notification, NotificationType};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::floating::tracked;

/// 行和小块的圆角。
pub const RADIUS: f32 = 6.;

/// 默认界面字号下 `size` 像素的字：跟着设置里的界面字号按比例变（换算成主题的基准字号，见
/// [`crate::fonts::apply`]）。界面上的字号都用它写，不写死像素。
pub fn text_px(size: f32) -> Rems {
    rems(size / crate::fonts::BASE_REM)
}

/// 文件名前面的图标：分类在核心（[`fr_core::textfile::file_icon`]），网页同一套。
pub fn file_icon(path: &str) -> IconName {
    match fr_core::textfile::file_icon(path) {
        "image" => IconName::FileImage,
        "text" => IconName::FileText,
        "sheet" => IconName::FileSpreadsheet,
        "slides" => IconName::Presentation,
        "video" => IconName::FilePlay,
        "audio" => IconName::FileHeadphone,
        "archive" => IconName::FileArchive,
        "font" => IconName::FileType,
        "binary" => IconName::Binary,
        "braces" => IconName::Braces,
        "script" => IconName::FileTerminal,
        _ => IconName::FileCode,
    }
}

/// 组件库的主题里没有的几层颜色（卡片、气泡、最弱的字……，见 [`crate::palette::Tones`]）。
pub fn tones(cx: &App) -> crate::palette::Tones {
    match cx.try_global::<crate::palette::Tones>() {
        Some(tones) => *tones,
        None => crate::palette::default_for(cx.theme().is_dark()).tones(),
    }
}

/// 往里画的一圈线：不占地方，画在底色上面、内容下面。
pub fn inner_line(width: f32, color: Hsla) -> Vec<BoxShadow> {
    let line = BoxShadow::new(px(0.), px(0.), color);
    vec![line.spread_radius(px(width)).inset()]
}

/// 查找停着的那一处（底是 `wait_dot` 的实色）上面的字：两套明暗一样，都要深的。
pub const FOUND_INK: Hsla = Hsla {
    h: 0.111,
    s: 0.53,
    l: 0.067,
    a: 1.,
};

/// 查找到的字的底色；`now`：停着的那一处。字的颜色不换，深一档的上面也看得清。
pub fn found(now: bool, cx: &App) -> Hsla {
    tones(cx).wait_dot.opacity(if now { 0.5 } else { 0.26 })
}

/// 几种面：底色和往里的一圈边（同网页的 `--field`、`--face`、`--ring` 这些）。
pub trait Faces: Styled + Sized {
    /// 输入框、药丸、点开来选的按钮
    fn field_face(self, cx: &App) -> Self {
        let tones = tones(cx);
        self.bg(tones.card).shadow(inner_line(1., tones.field_line))
    }

    /// 同上，正在输入、打开着：边换成主色
    fn field_face_on(self, cx: &App) -> Self {
        let line = inner_line(1.5, cx.theme().ring);
        self.bg(tones(cx).card).shadow(line)
    }

    /// 卡片、列表、提示条
    fn card_face(self, cx: &App) -> Self {
        let tones = tones(cx);
        self.bg(tones.card).shadow(inner_line(1., tones.card_line))
    }

    /// 看内容的面：差异、右侧栏、代码块
    fn sheet_face(self, cx: &App) -> Self {
        let tones = tones(cx);
        self.bg(tones.sheet).shadow(inner_line(1., tones.card_line))
    }

    /// 要人答的卡片
    fn wait_face(self, cx: &App) -> Self {
        let tones = tones(cx);
        self.bg(tones.wait_card)
            .shadow(inner_line(1., tones.wait_line))
    }

    /// 「选一个」里选中的药丸、卡片：淡底加一圈主色
    fn picked_face(self, cx: &App) -> Self {
        let theme = cx.theme();
        self.bg(theme.list_active)
            .shadow(inner_line(1.5, theme.primary))
    }
}

impl<T: Styled + Sized> Faces for T {}

/// 自己画外框的输入框的边：平时一道细线，`focus` 拿着焦点时一圈主色。外框要 `relative()`，把它放进去盖满，不占地方。
#[derive(IntoElement)]
pub struct FieldLine {
    focus: FocusHandle,
    radius: f32,
}

impl FieldLine {
    pub fn new(focus: FocusHandle, radius: f32) -> Self {
        Self { focus, radius }
    }
}

impl RenderOnce for FieldLine {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let line = match self.focus.is_focused(window) {
            true => inner_line(1.5, cx.theme().ring),
            false => inner_line(1., tones(cx).field_line),
        };
        (div().absolute().inset_0())
            .rounded(px(self.radius))
            .shadow(line)
    }
}

/// 单行输入框：底和边同 [`Faces::field_face`]，拿到焦点时边换成主色。
pub fn input(state: &Entity<InputState>, cx: &App) -> Input {
    let tones = tones(cx);
    Input::new(state)
        .bg(tones.card)
        .border_color(tones.field_line)
}

/// 多行的，同 [`input`]。
pub fn textarea(state: &Entity<TextareaState>, cx: &App) -> Textarea {
    let tones = tones(cx);
    Textarea::new(state)
        .bg(tones.card)
        .border_color(tones.field_line)
}

/// 选项行的几种底色和字、勾的颜色，见 [`pick_tint`]。
#[derive(Clone, Copy)]
pub struct PickTint {
    /// 悬停
    pub hover: Hsla,
    /// 选中的
    pub picked: Hsla,
    /// 选中的又悬停
    pub picked_hover: Hsla,
    /// 选中的字和勾
    pub mark: Hsla,
}

/// 弹层里几选一的选项行（模型、思考深度这些）的颜色。
pub fn pick_tint(cx: &App) -> PickTint {
    let tones = tones(cx);
    PickTint {
        hover: cx.theme().list_hover,
        picked: tones.select_pop,
        picked_hover: tones.select_hover,
        mark: cx.theme().link,
    }
}

/// 文字链接：主色的字加一道淡的下划线，悬停时下划线变实。
pub fn link_text(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let link = cx.theme().link;
    div()
        .id(id)
        .flex_none()
        .cursor_pointer()
        .text_color(link)
        .underline()
        .text_decoration_color(link.opacity(0.4))
        .hover(|s| s.underline().text_decoration_color(link))
        .child(label.into())
}

/// 界面字号是默认的几倍：估算文字宽度时乘上。
pub fn scale(cx: &App) -> f32 {
    f32::from(cx.theme().font_size) / crate::fonts::BASE_REM
}

/// 一个图标，按 14 像素画（和 13、14 号字的 x 高度配得上）。
pub fn icon(name: IconName) -> Icon {
    Icon::new(name).size_3p5()
}

/// 菜单里的图标：组件把它定成 12 像素、离字 4 像素，这里撑到 15、离字 10，字色弱一档。同一个菜单里
/// 没有图标的项用 [`menu_blank`]，字才对得齐。
pub fn menu_icon(icon: impl Into<Icon>, muted: Hsla) -> Icon {
    menu_blank_of(icon.into()).text_color(muted)
}

/// 带图标的菜单里没有图标的那一项。
pub fn menu_blank() -> Icon {
    menu_blank_of(Icon::empty())
}

fn menu_blank_of(icon: Icon) -> Icon {
    icon.min_w(px(15.)).min_h(px(15.)).mr(px(6.))
}

/// 可能很长的菜单：`rows` 行超过 `most` 高才能滚。组件给可以滚的菜单多算一截高度，放得下时打开也会
/// 往下滚一点，第一项只露半截。
pub fn long_menu(menu: PopupMenu, rows: usize, most: f32) -> PopupMenu {
    match rows as f32 * 28. + 8. > most {
        true => menu.max_h(px(most)).scrollable(true),
        false => menu,
    }
}

/// 小一号的图标：行尾的关闭、展开箭头。
pub fn icon_small(name: IconName) -> Icon {
    Icon::new(name).xsmall()
}

/// 单行输入框里程序填了一个长路径：让它露出结尾（`set_value` 之后默认露出开头，和网页的输入框
/// 一样）。往哪滚要等新的文字排过版才知道，所以隔两帧再把光标放到最后；不抢焦点。
pub fn show_input_end(input: &Entity<gpui_kit::component::input::InputState>, window: &Window) {
    let input = input.downgrade();
    window.on_next_frame(move |window, _| {
        window.on_next_frame(move |_, cx| {
            input
                .update(cx, |state, cx| {
                    let end = state.value().len();
                    state.set_selected_range(end..end, cx);
                })
                .ok();
        });
    });
}

/// 一行放不下就省略的文字，鼠标停上去显示全文。只在真的被截掉时才弹，放得下的不弹。
///
/// 返回的块上可以接着设字号、颜色、`flex_1()`；省略开头、中间的接 `text_ellipsis_start()`、
/// `text_ellipsis_middle()`。不要在它上面加内边距：是拿这一块的宽度和文字的宽度比的。
pub fn clipped(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
    let text: SharedString = text.into();
    clipped_with_tip(id, text.clone(), text)
}

/// 单行显示的文字：换行画成「↵」，制表符画成空格，别的控制字符画成「�」。路径、目录名里可能有
/// 这些（git 允许文件名里有换行，Linux 上的目录名也可以有），原样画会折成几行、压到别的行上。
pub fn one_line(text: impl Into<SharedString>) -> SharedString {
    let text: SharedString = text.into();
    if !text.chars().any(char::is_control) {
        return text;
    }
    text.chars()
        .map(|c| match c {
            '\n' | '\r' => '↵',
            '\t' => ' ',
            c if c.is_control() => '\u{FFFD}',
            c => c,
        })
        .collect::<String>()
        .into()
}

/// 同 [`clipped`]，提示里显示的是 `tip`（比如行里是文件名，提示给完整路径）。行里的文字按
/// [`one_line`] 画，提示里是原文。
pub fn clipped_with_tip(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    tip: impl Into<SharedString>,
) -> Stateful<Div> {
    let (text, tip): (SharedString, SharedString) = (one_line(text), tip.into());
    let cut = Rc::new(Cell::new(false));
    // 量一下：这一块有多宽，文字不省略要多宽。画在这一块里面，拿得到它的字体和字号
    let measure = {
        let (line, cut) = (text.clone(), cut.clone());
        canvas(
            move |bounds, window, _| {
                let style = window.text_style();
                let size = style.font_size.to_pixels(window.rem_size());
                let run = style.to_run(line.len());
                let width = window
                    .text_system()
                    .shape_line(line, size, &[run], None)
                    .width;
                cut.set(width > bounds.size.width + px(0.5));
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    };
    div()
        .id(id)
        .relative()
        .min_w_0()
        .truncate()
        .child(text)
        .child(measure)
        .tooltip(move |window, cx| {
            if cut.get() {
                full_text_tip(tip.clone(), window, cx)
            } else {
                // 没被截掉
                no_tip(cx)
            }
        })
}

/// 一条路径：目录淡、放不下时省略，文件名一直看得全；悬停看整条。
pub fn path_text(id: impl Into<ElementId>, path: &str, cx: &App) -> Stateful<Div> {
    let path = one_line(path.to_string());
    let cut = path.rfind(['/', '\\']).map_or(0, |at| at + 1);
    let (dir, name) = (path[..cut].to_string(), path[cut..].to_string());
    h_flex()
        .id(id)
        .flex_1()
        .min_w_0()
        .whitespace_nowrap()
        .when(!dir.is_empty(), |line| {
            line.child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(cx.theme().muted_foreground)
                    .child(dir),
            )
        })
        .child(div().flex_none().max_w_full().truncate().child(name))
        .tooltip(move |window, cx| full_text_tip(path.clone(), window, cx))
}

/// 最多画 `lines` 行的说明，多的省略；放不下时悬停才显示全文。
pub fn clamped(id: impl Into<ElementId>, text: String, lines: usize) -> Stateful<Div> {
    let tip = SharedString::from(text);
    let cut = Rc::new(Cell::new(false));
    // 照这一块的宽度折一遍，看有几行
    let measure = {
        let (text, cut) = (tip.clone(), cut.clone());
        canvas(
            move |bounds, window, _| {
                let style = window.text_style();
                let size = style.font_size.to_pixels(window.rem_size());
                let runs = [style.to_run(text.len())];
                let shaped = (window.text_system()).shape_text(
                    text,
                    size,
                    &runs,
                    Some(bounds.size.width),
                    None,
                );
                let rows = shaped.map_or(0, |all| {
                    all.iter()
                        .map(|line| line.wrap_boundaries().len() + 1)
                        .sum()
                });
                cut.set(rows > lines);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    };
    div()
        .id(id)
        .relative()
        .min_w_0()
        .overflow_hidden()
        .line_clamp(lines)
        .child(tip.clone())
        .child(measure)
        .tooltip(move |window, cx| match cut.get() {
            true => full_text_tip(tip.clone(), window, cx),
            false => no_tip(cx),
        })
}

/// 显示全文的提示：太长就折行，不撑出窗口。
pub fn full_text_tip(text: SharedString, window: &mut Window, cx: &mut App) -> AnyView {
    if hold_tip(window, cx) {
        return no_tip(cx);
    }
    let tip = Tooltip::element(move |_, _| {
        // 文字里的换行各占一行
        v_flex()
            .max_w(px(560.))
            .whitespace_normal()
            .children(text.split('\n').map(|line| div().child(line.to_string())))
    })
    .build(window, cx);
    tracked(tip, cx)
}

/// 两行的提示：上面一行正文，下面一行小一号的次要文字（名字和路径）。
pub fn two_line_tip(
    title: SharedString,
    sub: SharedString,
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    if hold_tip(window, cx) {
        return no_tip(cx);
    }
    let muted = cx.theme().muted_foreground;
    let tip = Tooltip::element(move |_, _| {
        v_flex()
            .max_w(px(560.))
            .whitespace_normal()
            .child(title.clone())
            .child(div().text_xs().text_color(muted).child(sub.clone()))
    })
    .build(window, cx);
    tracked(tip, cx)
}

/// 主窗口根上放一个：右键菜单弹出来时，不让悬停提示盖在它上面。配合 [`menu_is_open`] 用。
///
/// gpui 的提示排上队以后，半秒到了就弹，那时只看鼠标还在不在元素的矩形里，不管上面是不是
/// 已经盖了菜单（gpui `div.rs` 里 `handle_tooltip_mouse_move` 的 TODO 说的就是这个）。
/// 鼠标挪到标签页上马上点右键，提示正好盖住菜单最上面几项。按下鼠标只收掉已经显示的提示，
/// 排着队的只有「鼠标移走了」才取消，所以按下右键时补发一次移到窗口外的鼠标移动。松开右键时
/// gpui 会把鼠标位置记回真实的，不用再补一次移回去。
///
/// 监听直接挂在窗口上，不看鼠标在哪个元素上：标题栏里的标签页挡着下层的悬停判断（`occlude`，
/// 不然点它会变成拖窗口），根元素的 `capture_any_mouse_down` 在标签页上收不到。
pub fn tooltip_guard() -> impl IntoElement {
    canvas(
        |_, _, _| {},
        |_, _, window, cx| {
            // 弹框刚打开：鼠标多半还停在点开它的按钮上，排着队的提示半秒后会盖在弹框上。各处自建的
            // 确认框不用各自记着调 [`cancel_pending_tip`]
            if dialog_opened(window, cx) {
                cancel_pending_tip(window, cx);
            }
            window.on_mouse_event(|event: &MouseDownEvent, phase, window, cx| {
                // 正拖着东西的时候不插手
                if phase != DispatchPhase::Capture
                    || event.button != MouseButton::Right
                    || cx.has_active_drag()
                {
                    return;
                }
                cancel_pending_tip(window, cx);
            });
        },
    )
    .absolute()
    .size_0()
}

/// 这个窗口这一帧有弹框、上一帧没有（每个窗口分别记）。
fn dialog_opened(window: &mut Window, cx: &mut App) -> bool {
    thread_local! {
        static OPEN: std::cell::RefCell<std::collections::HashSet<WindowId>> = Default::default();
    }
    let id = window.window_handle().window_id();
    let open = window.has_active_dialog(cx);
    OPEN.with_borrow_mut(|seen| match open {
        true => seen.insert(id),
        false => {
            seen.remove(&id);
            false
        }
    })
}

/// 取消排着队、还没弹出来的悬停提示：补发一次移到窗口外的鼠标移动（道理见 [`tooltip_guard`]）。
/// 点一下按钮弹出了确认框时用：鼠标还停在那个按钮上，不取消的话半秒后提示会盖在确认框上。
pub fn cancel_pending_tip(window: &mut Window, cx: &mut App) {
    let modifiers = window.modifiers();
    // 等这次点击处理完再发，不在事件处理中间插一个事件
    window.defer(cx, move |window, cx| {
        window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: point(px(-1.), px(-1.)),
                pressed_button: None,
                modifiers,
            }),
            cx,
        );
    });
}

/// 这时不弹悬停提示：有菜单开着（见 [`menu_is_open`]），或者正拖着东西。gpui 拖动时照样给
/// 鼠标下面的元素排提示，半秒后弹出来挡住要放的地方。
fn hold_tip(window: &Window, cx: &App) -> bool {
    menu_is_open(window) || cx.has_active_drag()
}

/// 有弹出菜单开着（右键菜单、下拉菜单）。这时不弹悬停提示：菜单贴着鼠标弹出来，鼠标稍微一动
/// 又回到下面的元素上，提示就会盖住菜单最上面几项。菜单开着时焦点在它身上，看焦点一路上的
/// 键位上下文里有没有组件库菜单的那个名字。
fn menu_is_open(window: &Window) -> bool {
    window
        .context_stack()
        .iter()
        .any(|context| context.contains("PopupMenu"))
}

/// 什么都不画的提示：该弹的时候发现不用弹（文字没被截掉、有菜单开着、正拖着东西）。
fn no_tip(cx: &mut App) -> AnyView {
    cx.new(|_| Empty).into()
}

/// 一行字的提示。自己写 `.tooltip(闭包)` 的地方都用 [`tip`]、[`full_text_tip`]、[`two_line_tip`]，
/// 不直接用 `Tooltip::new`：这三个在有菜单开着、正拖着东西时不弹。
pub fn tip(text: impl Into<SharedString>, window: &mut Window, cx: &mut App) -> AnyView {
    if hold_tip(window, cx) {
        return no_tip(cx);
    }
    let tip = Tooltip::new(text.into()).build(window, cx);
    tracked(tip, cx)
}

/// 菜单里一行的提示：菜单开着时也弹。
pub fn menu_tip(text: impl Into<SharedString>, window: &mut Window, cx: &mut App) -> AnyView {
    let tip = Tooltip::new(text.into()).build(window, cx);
    tracked(tip, cx)
}

/// 办成了的通知：图标用正文色的勾。组件自带的 `Notification::success` 是绿的（那个绿留给差异里新增的行）。
pub fn done_note(text: impl Into<SharedString>) -> Notification {
    noted(NotificationType::Success).message(text)
}

/// 空的通知，图标按类型：成功的不用组件的绿色。
fn noted(kind: NotificationType) -> Notification {
    match kind {
        NotificationType::Success => Notification::new().icon(Icon::new(IconName::CircleCheck)),
        kind => Notification::new().with_type(kind),
    }
}

/// 带一个按钮的通知。文字和按钮一行放得下时并排；放不下时按钮换到下一行、靠右，文字占满整行。
/// 组件自带的 `Notification::action` 总把按钮放在文字右边，文字那一栏只剩一百来宽，稍长的句子
/// 会折成四五行。和 `action` 一样默认不自动消失，要自动消失的在后面接 `.autohide(true)`。
pub fn action_note(
    kind: NotificationType,
    text: impl Into<SharedString>,
    button: impl Fn(&mut Notification, &mut Window, &mut Context<Notification>) -> Button + 'static,
) -> Notification {
    let text: SharedString = text.into();
    noted(kind)
        .content(move |note, window, cx| {
            h_flex()
                .flex_wrap()
                .items_center()
                .gap_x(px(12.))
                .gap_y(px(8.))
                // 按内容的宽度占位（一行排开有多宽就算多宽）：和按钮加起来超过通知的宽度，按钮就换行；
                // 自己一行时再缩回通知的宽度、在里面折行
                .child(div().flex_grow(1.).min_w_0().text_sm().child(text.clone()))
                // 右边留出鼠标移上来时右上角那个关闭按钮的位置（组件给 `action` 留的也是这么多）
                .child(
                    div()
                        .flex_none()
                        .ml_auto()
                        .mr(px(14.))
                        .child(button(note, window, cx).small()),
                )
                .into_any_element()
        })
        .autohide(false)
}

/// 同 [`action_note`]，按钮有几个（「撤销」加「查看改动」这类）：文字放不下时几个按钮一起换到下一行；
/// 几个按钮自己一行也放不下时（英文的「Skip hooks and commit…」）再各占一行，靠右。
/// `title` 给了就在文字上面多一行粗一点的标题。
pub fn actions_note(
    kind: NotificationType,
    title: Option<SharedString>,
    text: impl Into<SharedString>,
    buttons: impl Fn(&mut Notification, &mut Window, &mut Context<Notification>) -> Vec<Button>
    + 'static,
) -> Notification {
    let text: SharedString = text.into();
    let note = noted(kind);
    let note = match title {
        Some(title) => note.title(title),
        None => note,
    };
    note.content(move |note, window, cx| {
        let buttons = buttons(note, window, cx);
        h_flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(12.))
            .gap_y(px(8.))
            .child(div().flex_grow(1.).min_w_0().text_sm().child(text.clone()))
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_end()
                    .min_w_0()
                    .max_w_full()
                    .ml_auto()
                    .mr(px(14.))
                    .gap_2()
                    .children(buttons.into_iter().map(|button| button.small())),
            )
            .into_any_element()
    })
    .autohide(false)
}

/// 页面里的按钮（网页的 `.btn`）：30 高、13 号字。
pub fn page_button(button: Button, label: impl Into<SharedString>) -> Button {
    sized_button(button, label.into(), 30., 13., 13.).rounded(px(8.))
}

/// 小一号的（网页的 `.btn.sm`）：一段说明底下、一行里的按钮。
pub fn note_button(button: Button, label: impl Into<SharedString>) -> Button {
    sized_button(button, label.into(), 26., 10., 12.5).rounded(px(8.))
}

/// 没有底、能开能关的按钮：开着（`on`）时主色的淡底和图标。
pub fn toggle_button(button: Button, on: bool, cx: &App) -> Button {
    let act = cx.theme().link;
    (button.ghost().selected(on)).when(on, |button| button.text_color(act))
}

/// 一排按钮里挑一个的：选中的是淡底加一圈主色，没选中的是次要按钮。
pub fn option_button(button: Button, on: bool, cx: &App) -> Button {
    match on {
        true => toggle_button(button, true, cx).picked_face(cx),
        false => button.secondary(),
    }
}

/// 点开来选的按钮：和输入框一样的底和细线，悬停亮一点。
pub fn field_button(button: Button, cx: &App) -> Button {
    let tones = tones(cx);
    let look = (ButtonCustomVariant::new(cx).foreground(cx.theme().foreground))
        .color(tones.card)
        .hover(tones.card_hover)
        .active(tones.card_hover);
    button.custom(look).field_face(cx)
}

/// 选范围、选条件的按钮（原型 `.chip`）：两头圆的，字淡；`on` 是正筛着，淡底加一圈主色。`label` 空着是只有图标的。
pub fn chip_button(
    button: Button,
    icon: Option<IconName>,
    label: impl Into<SharedString>,
    on: bool,
    cx: &App,
) -> Button {
    let theme = cx.theme();
    let (act, muted) = (theme.link, theme.muted_foreground);
    let label: SharedString = label.into();
    let bare = label.is_empty();
    // 正筛着的按选中画：悬停时不变
    match on {
        true => button.ghost().selected(true).picked_face(cx),
        false => field_button(button, cx).card_face(cx),
    }
    .small()
    .h(px(26.))
    .px(px(9.))
    .rounded(px(13.))
    .child(
        h_flex()
            .min_w_0()
            .gap(px(6.))
            .text_size(text_px(12.5))
            .text_color(if on { act } else { muted })
            .children(icon.map(|icon| Icon::new(icon).size(px(14.)).flex_none()))
            .when(!bare, |chip| {
                chip.child(div().min_w_0().truncate().child(label))
                    .child(Icon::new(IconName::ChevronDown).size(px(12.)).flex_none())
            }),
    )
}

/// 组件库的按钮只有几档大小，字号也改不了：字自己放进去。
fn sized_button(button: Button, label: SharedString, height: f32, pad: f32, text: f32) -> Button {
    button
        .small()
        .h(px(height))
        .px(px(pad))
        .accessibility_label(label.clone())
        .child(div().text_size(text_px(text)).child(label))
}

/// 按钮的图标和字；忙着时图标换成筷子，点不动。`label` 空着是只有图标的。
pub fn busy(button: Button, icon: IconName, label: &'static str, busy: bool) -> Button {
    match (busy, label.is_empty()) {
        (false, true) => button.icon(self::icon(icon)),
        (false, false) => button.icon(self::icon(icon)).label(label),
        (true, true) => (button.loading(true)).child(crate::marks::sticks(15.)),
        (true, false) => (button.loading(true).accessibility_label(label))
            .child(crate::marks::sticks(15.))
            .child(label),
    }
}

/// 长条的主按钮带下拉（「提交 ⌄」）：两半挨着，中间一道缝。`off` 时左半边点不动、两半都变灰，菜单照样能开。
pub fn split_primary(
    id: &'static str,
    main: Button,
    off: bool,
    menu: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
) -> Div {
    let look = |button: Button| match off {
        true => button.secondary(),
        false => button.primary(),
    };
    h_flex()
        .flex_none()
        .gap(px(1.))
        .child(
            look(main)
                .h(px(30.))
                .pl(px(13.))
                .pr(px(10.))
                .rounded_l(px(9.))
                .rounded_r(px(0.))
                .disabled(off),
        )
        .child(
            look(Button::new(id).secondary())
                .h(px(30.))
                .w(px(26.))
                .p_0()
                .rounded_l(px(0.))
                .rounded_r(px(9.))
                .icon(Icon::new(IconName::ChevronDown).size(px(12.)))
                .accessibility_label(tr("更多"))
                // 按钮多在窗口底下，菜单往上开
                .dropdown_menu_with_anchor(Anchor::BottomRight, menu),
        )
}

/// 加了几行、删了几行（「+12 −3」）；没有的那一半不写。
pub fn plus_minus(added: usize, removed: usize, cx: &App) -> Div {
    let tones = tones(cx);
    let one = |sign: &str, n: usize, color: Hsla| {
        (n > 0).then(|| div().text_color(color).child(format!("{sign}{n}")))
    };
    h_flex()
        .flex_none()
        .gap(px(6.))
        .font_family(crate::fonts::mono())
        .text_size(text_px(12.))
        .children(one("+", added, tones.add_fg))
        .children(one("−", removed, tones.del_fg))
}

/// 三态的勾选框：`Some(true)` 是勾，`None` 是一部分（「—」），`Some(false)` 是空的。
pub fn check_box(
    id: impl Into<ElementId>,
    state: Option<bool>,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (primary, on_primary, edge, muted) = (
        theme.primary,
        theme.primary_foreground,
        theme.input,
        theme.muted_foreground,
    );
    let empty = state == Some(false);
    div()
        .id(id)
        .flex_none()
        .size(px(16.))
        .rounded(px(5.))
        .flex()
        .items_center()
        .justify_center()
        .map(|el| match empty {
            true => (el.border(px(1.5)).border_color(edge))
                .when(enabled, |el| el.hover(|s| s.border_color(muted))),
            false => el.bg(primary).text_color(on_primary),
        })
        .when(enabled, |el| el.cursor_pointer())
        .when(!enabled, |el| el.opacity(0.4))
        .children(match state {
            Some(true) => Some(Icon::new(IconName::Check).size(px(12.))),
            None => Some(Icon::new(IconName::Minus).size(px(12.))),
            Some(false) => None,
        })
}

/// 分段控件的底：里面放几个 [`seg`]。
pub fn segs(cx: &App) -> Div {
    h_flex()
        .flex_none()
        .p(px(2.))
        .gap(px(2.))
        .rounded(px(8.))
        .bg(cx.theme().list_hover)
}

/// 一排里挑一个的（全部、各个工作区、插件的各类）：选中的淡底加一圈主色，后面跟个数。
pub fn pick_chip(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    count: Option<usize>,
    on: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (fg, muted, act, hover) = (
        theme.foreground,
        theme.muted_foreground,
        theme.link,
        theme.list_hover,
    );
    let label: SharedString = label.into();
    h_flex()
        .id(id)
        .aria_label(label.clone())
        .aria_selected(on)
        .flex_none()
        .h(px(28.))
        .px(px(11.))
        .gap(px(6.))
        .rounded(px(14.))
        .whitespace_nowrap()
        .cursor_pointer()
        .text_size(text_px(13.))
        .map(|el| match on {
            true => el.picked_face(cx).text_color(act),
            false => (el.text_color(muted)).hover(|s| s.bg(hover).text_color(fg)),
        })
        .child(label)
        .children(count.map(|n| {
            div()
                .text_size(text_px(12.))
                .text_color(muted)
                .child(n.to_string())
        }))
}

/// 分段控件里的一格；选中的（`on`）是主色的实底，不用接点击。
pub fn seg(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (fg, muted) = (theme.foreground, theme.muted_foreground);
    let (primary, on_primary) = (theme.primary, theme.primary_foreground);
    h_flex()
        .id(id)
        .flex_none()
        .h(px(24.))
        .px(px(10.))
        .gap(px(5.))
        .rounded(px(6.))
        .whitespace_nowrap()
        .text_size(text_px(12.5))
        .map(|el| match on {
            true => el.bg(primary).text_color(on_primary),
            false => (el.text_color(muted).cursor_pointer()).hover(|s| s.text_color(fg)),
        })
        .child(label.into())
}

/// 顶栏上的图标按钮（第五版 `.ib`，28 见方）；`on` 是它管的东西开着。会话页、Git、文件三页的顶栏
/// 共用。
pub fn head_button(id: impl Into<ElementId>, icon: IconName, on: bool, cx: &App) -> Stateful<Div> {
    icon_button(id, icon, on, (28., 16.), cx)
}

/// 同上，自己定框和图标的大小。
pub fn icon_button(
    id: impl Into<ElementId>,
    icon: IconName,
    on: bool,
    (size, glyph): (f32, f32),
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (fg, muted, hover) = (theme.foreground, theme.muted_foreground, theme.list_hover);
    let (selected, act) = (theme.list_active, theme.link);
    div()
        .id(id)
        .flex_none()
        .size(px(size))
        .rounded(px(7.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_color(if on { act } else { muted })
        .when(on, |el| el.bg(selected))
        .when(!on, |el| el.hover(|s| s.bg(hover).text_color(fg)))
        .child(Icon::new(icon).size(px(glyph)))
}

/// 左栏的过滤框：和输入框一样的底和细线，拿到焦点时一圈主色。
pub fn filter_field(state: &Entity<gpui_kit::component::input::InputState>, cx: &App) -> Div {
    bare_field(state, IconName::ListFilter, cx)
}

/// 搜索框：和 [`filter_field`] 一样，前面是放大镜。
pub fn search_field(state: &Entity<gpui_kit::component::input::InputState>, cx: &App) -> Div {
    bare_field(state, IconName::Search, cx)
}

/// 查找条里的搜索框：读屏念「查找」。
pub fn find_field(state: &Entity<gpui_kit::component::input::InputState>, cx: &App) -> Div {
    named_field(state, IconName::Search, Some(tr("查找")), cx)
}

fn bare_field(
    state: &Entity<gpui_kit::component::input::InputState>,
    icon: IconName,
    cx: &App,
) -> Div {
    named_field(state, icon, None, cx)
}

fn named_field(
    state: &Entity<gpui_kit::component::input::InputState>,
    icon: IconName,
    name: Option<&'static str>,
    cx: &App,
) -> Div {
    let tones = tones(cx);
    div()
        .relative()
        .h(px(30.))
        .flex()
        .items_center()
        .rounded(px(8.))
        .bg(tones.card)
        .child(
            Input::new(state)
                .appearance(false)
                .small()
                .cleanable(true)
                .when_some(name, |input, name| input.aria_label(name))
                .prefix(Icon::new(icon).size(px(14.)).text_color(tones.dim)),
        )
        .child(FieldLine::new(state.focus_handle(cx), 8.))
}

/// 页面空着时中间的图标（大小由 `icon` 定）：主色的，垫一个淡底的圆。
pub fn empty_mark(icon: Icon, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex_none()
        .p(px(14.))
        .rounded_full()
        .bg(theme.list_active)
        .text_color(theme.link)
        .child(icon)
}

/// 计数的小块：侧栏「本地修改」后面的数字、分组里有几项。
pub fn count_pill(count: usize, strong: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let (bg, fg) = match strong {
        true => (theme.list_active, theme.link),
        false => (theme.muted, theme.muted_foreground),
    };
    div()
        .flex_none()
        .px(px(6.))
        .h(px(16.))
        .min_w(px(18.))
        .rounded_full()
        .bg(bg)
        .text_color(fg)
        .text_size(px(10.5))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_center()
        .child(count.to_string())
}

/// 头像：一个圆，里面是名字的首字。
pub fn avatar(name: &str, size: f32, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex_none()
        .size(px(size))
        .rounded_full()
        .bg(theme.secondary)
        .text_color(theme.muted_foreground)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(size * 0.5))
        .line_height(px(size))
        .font_weight(FontWeight::SEMIBOLD)
        .child(initial(name))
}

pub use fr_core::chip::{HUES, initial, name_slot};

/// 预设图标的第 `slot` 种颜色。从当前主题的标志色取，换主题跟着换。不用黄色：等着处理的是琥珀色；红色
/// 单用像出错，和黄、紫各混一半。
pub fn hue(slot: usize, cx: &App) -> Hsla {
    let theme = cx.theme();
    match slot % HUES {
        0 => theme.blue,
        1 => theme.magenta,
        2 => theme.cyan,
        3 => theme.green,
        4 => theme.red.blend(theme.yellow.opacity(0.5)),
        _ => theme.red.blend(theme.magenta.opacity(0.5)),
    }
}

/// 插件自己的图标（页面、面板的标签，连接方式）：单色的 SVG，照 `color` 上色；没给的画通用的。
pub fn plugin_mark(svg_text: &str, size: f32, color: Hsla) -> AnyElement {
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

/// 管理的主机怎么接入（[`fr_front::servers::ServerWay`]）的图标：SSH 是主机图标，插件接入的画它自己的，缺插件的画
/// 断开的插头。`way` 是（`插件/编号`，SVG，缺插件）。
pub fn reach_mark(way: (&str, &str, bool), size: f32, color: Hsla) -> AnyElement {
    let glyph = |name: IconName| {
        let icon = Icon::new(name).size(px(size)).flex_none();
        icon.text_color(color).into_any_element()
    };
    match way {
        (_, _, true) => glyph(IconName::Unplug),
        ("", ..) => glyph(IconName::Server),
        (_, icon, false) => plugin_mark(icon, size, color),
    }
}

/// 系统标志（[`fr_front::os::MARKS`]）：圆角的底是它自己的颜色。
pub fn os_mark(mark: &fr_front::os::Mark, size: f32) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px(size * 0.3))
        .bg(rgb(mark.back))
        .child(
            svg()
                .data(mark.svg.as_bytes())
                .size(px((size * 0.55).round()))
                .text_color(rgb(mark.tint)),
        )
}

/// 远程页的一台主机：知道是什么系统的画系统标志，不知道的是灰底上连接方式的图标。
pub fn host_mark(
    look: &fr_front::remote::HostLook,
    way: &fr_front::remote::HostWay,
    size: f32,
    cx: &App,
) -> Div {
    if let Some(mark) = fr_front::os::mark(&look.mark) {
        return os_mark(mark, size);
    }
    let icon = (way.id.as_str(), way.icon.as_str(), !way.missing.is_empty());
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px(size * 0.3))
        .bg(cx.theme().list_hover)
        .child(reach_mark(
            icon,
            (size * 0.5).round(),
            cx.theme().muted_foreground,
        ))
}

/// 会话不在运行时，画面上方的一条（归档、休眠、定时任务结束了的运行，会话页第五版 `.banner`）：
/// 图标、状态，后面淡色的说明（`detail` 以「· 」开头，放不下截断、悬停看全文），调用的地方再接上按钮。
pub fn banner(
    id: impl Into<ElementId>,
    icon: impl IntoElement,
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let (muted, fg) = (theme.muted_foreground, theme.foreground);
    let detail: SharedString = detail.into();
    h_flex()
        .flex_none()
        .mx(px(12.))
        .mb(px(8.))
        .h(px(40.))
        .pl(px(14.))
        .pr(px(6.))
        .gap(px(8.))
        .rounded(px(12.))
        .card_face(cx)
        .text_size(text_px(13.))
        .text_color(muted)
        .child(div().flex_none().flex().items_center().child(icon))
        .child(div().flex_none().text_color(fg).child(title.into()))
        .child(
            (clipped(id, detail.clone()).test_support())
                .aria_label(detail)
                .flex_1(),
        )
}

/// 临时会话的色块：虚线框。
pub fn temp_chip(size: f32, cx: &App) -> Div {
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(size * 0.3))
        .border_1()
        .border_dashed()
        .border_color(tones(cx).dim)
}

/// 移除之前问一下。`danger` 时按钮是红的，回车不执行，要明确点按钮。
pub fn confirm(
    title: String,
    description: String,
    ok: &'static str,
    danger: bool,
    window: &mut Window,
    cx: &mut App,
    action: impl Fn(&mut App) + 'static,
) {
    confirm_in(title, description, ok, danger, window, cx, move |_, cx| {
        action(cx)
    });
}

/// 同 [`confirm`]，要做的事还用得到窗口（比如接着要建视图、放焦点）。
pub fn confirm_in(
    title: String,
    description: String,
    ok: impl Into<SharedString>,
    danger: bool,
    window: &mut Window,
    cx: &mut App,
    action: impl Fn(&mut Window, &mut App) + 'static,
) {
    let (ok, action): (SharedString, _) = (ok.into(), Rc::new(action));
    cancel_pending_tip(window, cx);
    window.open_alert_dialog(cx, move |alert, _, _| {
        let action = action.clone();
        let run = move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            window.close_dialog(cx);
            action(window, cx);
        };
        let on_enter = run.clone();
        alert
            .title(title.clone())
            .description(description.clone())
            .on_ok(move |event, window, cx| {
                if !danger {
                    on_enter(event, window, cx);
                }
                false
            })
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("cancel")
                            .secondary()
                            .label(tr("取消"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("ok")
                            .label(ok.clone())
                            .with_variant(if danger {
                                ButtonVariant::Danger
                            } else {
                                ButtonVariant::Primary
                            })
                            .on_click(run),
                    ),
            )
    });
}

/// 传文件遇到同名的：「取消」「覆盖」（危险）「仅传新文件」（回车）。`action` 收到的是要不要覆盖。
/// 文件页、远程页共用。
pub fn confirm_clash(
    description: String,
    skip_label: &'static str,
    window: &mut Window,
    cx: &mut App,
    action: impl Fn(bool, &mut Window, &mut App) + 'static,
) {
    let action = Rc::new(action);
    cancel_pending_tip(window, cx);
    window.open_alert_dialog(cx, move |alert, _, _| {
        let run = |overwrite: bool| {
            let action = action.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                window.close_dialog(cx);
                action(overwrite, window, cx);
            }
        };
        let (skip, on_enter, overwrite) = (run(false), run(false), run(true));
        alert
            .title(tr("覆盖同名文件？"))
            .description(description.clone())
            .on_ok(move |event, window, cx| {
                on_enter(event, window, cx);
                false
            })
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("cancel")
                            .secondary()
                            .label(tr("取消"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("overwrite")
                            .label(tr("覆盖"))
                            .with_variant(ButtonVariant::Danger)
                            .on_click(overwrite),
                    )
                    .child(
                        Button::new("skip")
                            .label(skip_label)
                            .with_variant(ButtonVariant::Primary)
                            .on_click(skip),
                    ),
            )
    });
}

/// 对话框里「确定」要做的事：回车和点按钮共用。
pub(crate) type Submit = Rc<dyn Fn(&mut Window, &mut App)>;

/// 问一个名字的小对话框：一个输入框，回车或点确定时关掉并调用 `on_ok`。
/// `allow_empty` 为假时名字是空的就不关。`path` 是给仓库改名时它的路径：写在输入框下面，可以复制。
#[allow(clippy::too_many_arguments)]
pub fn ask_name(
    title: &'static str,
    placeholder: &'static str,
    value: String,
    ok: &'static str,
    allow_empty: bool,
    path: Option<SharedString>,
    window: &mut Window,
    cx: &mut App,
    on_ok: impl Fn(String, &mut Window, &mut App) + 'static,
) {
    let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
    if !value.is_empty() {
        input.update(cx, |state, cx| state.set_value(value, window, cx));
    }
    let submit: Submit = {
        let input = input.clone();
        Rc::new(move |window, cx| {
            let name = input.read(cx).value().trim().to_string();
            if name.is_empty() && !allow_empty {
                return;
            }
            window.close_dialog(cx);
            on_ok(name, window, cx);
        })
    };
    let first_build = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first_build.replace(false) {
            input.focus_handle(cx).focus(window, cx);
        }
        let (on_enter, on_click) = (submit.clone(), submit.clone());
        dialog
            .title(title)
            .w(px(420.))
            .on_ok(move |_, window, cx| {
                on_enter(window, cx);
                false
            })
            .child(
                v_flex()
                    .gap_3()
                    .child(self::input(&input, cx))
                    .children(path.clone().map(|path| path_row(path, cx))),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("cancel")
                            .secondary()
                            .label(tr("取消"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("ok")
                            .primary()
                            .label(ok)
                            .on_click(move |_, window, cx| on_click(window, cx)),
                    ),
            )
    });
}

/// 重命名仓库的对话框里写路径的一行：放不下省略开头（悬停看全），右边是复制按钮。
fn path_row(path: SharedString, cx: &App) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    let copy = path.clone();
    h_flex()
        .gap_2()
        .child(
            div()
                .flex_none()
                .text_xs()
                .text_color(muted)
                .child(tr("路径")),
        )
        .child(
            clipped("repo-path", path)
                .flex_1()
                .text_ellipsis_start()
                .text_xs()
                .font_family(crate::fonts::mono())
                .text_color(muted),
        )
        .child(
            Button::new("copy-path")
                .ghost()
                .xsmall()
                .icon(icon(IconName::Copy))
                .tooltip(tr("复制路径"))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copy.to_string()));
                }),
        )
}

/// 新建工作区的对话框：只填名称。存在哪台电脑由调用的地方定（`place`：键和名字；窗口看的那台
/// 主机），不在这里选。点「新建」或回车时关掉并调用 `on_ok(名称, 电脑)`。
pub fn new_workspace_dialog(
    place: (String, SharedString),
    window: &mut Window,
    cx: &mut App,
    on_ok: impl Fn(String, String, &mut Window, &mut App) + 'static,
) {
    let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("例如「公司」或「个人」")));
    let (machine, machine_name) = place;
    let submit: Submit = {
        let (input, machine) = (input.clone(), machine.clone());
        Rc::new(move |window, cx| {
            let name = input.read(cx).value().trim().to_string();
            if name.is_empty() {
                return;
            }
            window.close_dialog(cx);
            on_ok(name, machine.clone(), window, cx);
        })
    };
    let first_build = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first_build.replace(false) {
            input.focus_handle(cx).focus(window, cx);
        }
        let (on_enter, on_click) = (submit.clone(), submit.clone());
        // 存在远程主机上的说一句：别的电脑也看得到
        let hint: Option<SharedString> = (machine != crate::machines::LOCAL)
            .then(|| tf!("连接 {name} 的设备均可查看和修改。", name = &machine_name).into());
        let muted = cx.theme().muted_foreground;
        let label = |text: &'static str| div().text_sm().child(text);
        dialog
            .title(tr("新建工作区"))
            .w(px(420.))
            .on_ok(move |_, window, cx| {
                on_enter(window, cx);
                false
            })
            .child(
                v_flex()
                    .gap_2()
                    .child(label(tr("名称")))
                    .child(self::input(&input, cx))
                    .children(hint.map(|hint| div().text_xs().text_color(muted).child(hint))),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("cancel")
                            .secondary()
                            .label(tr("取消"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("ok")
                            .primary()
                            .label(tr("新建"))
                            .on_click(move |_, window, cx| on_click(window, cx)),
                    ),
            )
    });
}

/// 「⋯」：收起来的工具。菜单往左下展开。
pub fn more_tools(
    id: &'static str,
    menu: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
) -> impl IntoElement {
    tool_menu(id, IconName::Ellipsis, tr("更多"), Anchor::TopRight, menu)
}

/// 只有图标、点开是菜单的按钮。悬停提示用 [`tip`]：菜单开着时不弹，组件自带的提示会盖住菜单的第一项。
pub fn tool_menu(
    id: &'static str,
    glyph: IconName,
    name: &'static str,
    anchor: Anchor,
    menu: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
) -> impl IntoElement {
    div()
        .id(SharedString::from(format!("{id}-tip")))
        .flex_none()
        .tooltip(move |window, cx| tip(name, window, cx))
        .child(
            Button::new(id)
                .ghost()
                .small()
                .size(px(28.))
                .p_0()
                .rounded(px(7.))
                .accessibility_label(name)
                .icon(icon(glyph))
                .dropdown_menu_with_anchor(anchor, menu),
        )
}

/// 模型多于这么多个时列表上面有搜索框（新建会话、对话、定时任务的模型列表）。
pub const SEARCH_FROM: usize = 12;

/// 搜索框里的字对得上这个模型：每个词都出现在编号、名字或说明里（不分大小写）。新建会话、对话、
/// 定时任务的模型列表共用。
pub fn model_hit(query: &str, id: &str, name: &str, detail: &str) -> bool {
    let text = format!("{id} {name} {detail}").to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| text.contains(word))
}

#[cfg(test)]
mod tests {
    use super::one_line;

    #[test]
    fn 单行显示时换行和控制字符换成看得见的() {
        assert_eq!(one_line("wt-nl\nb").as_ref(), "wt-nl↵b");
        assert_eq!(one_line("a\r\nb\tc\u{1b}d").as_ref(), "a↵↵b c\u{FFFD}d");
        assert_eq!(one_line("普通的名字.txt").as_ref(), "普通的名字.txt");
    }
}
