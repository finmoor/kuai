//! 各处共用的小部件和尺寸：图标、头像、计数的小圆角块、分组标题。
//!
//! 界面的层级靠三样东西：文字的三级颜色（正文、次要、最弱）、主色只用在「现在选中的」和
//! 「主要操作」上、同一类东西用同一个行高和圆角。这里把它们集中定下来，各个页面不各写各的。

use std::cell::Cell;
use std::rc::Rc;

use fr_core::i18n::tr;
use fr_core::tf;

use gpui_kit::assets::IconName;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::notification::{Notification, NotificationType};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 行和小块的圆角。
pub const RADIUS: f32 = 6.;

/// 默认界面字号下 `size` 像素的字：跟着设置里的界面字号按比例变（换算成主题的基准字号，见
/// [`crate::fonts::apply`]）。界面上的字号都用它写，不写死像素。
pub fn text_px(size: f32) -> Rems {
    rems(size / crate::fonts::BASE_REM)
}

/// 组件库的主题里没有的几层颜色（卡片、气泡、最弱的字……，见 [`crate::palette::Tones`]）。
pub fn tones(cx: &App) -> crate::palette::Tones {
    match cx.try_global::<crate::palette::Tones>() {
        Some(tones) => *tones,
        None => crate::palette::default_for(cx.theme().is_dark()).tones(),
    }
}

/// 选项行的几种底色和勾的颜色，见 [`pick_tint`]。
#[derive(Clone, Copy)]
pub struct PickTint {
    /// 悬停
    pub hover: Hsla,
    /// 选中的：主色的淡底
    pub picked: Hsla,
    /// 选中的又悬停
    pub picked_hover: Hsla,
    /// 勾：写字用的主色
    pub mark: Hsla,
}

/// 弹层里几选一的选项行（模型、思考深度这些）的颜色：选中的铺主色的淡底，和悬停的灰底分得开。
pub fn pick_tint(cx: &App) -> PickTint {
    let theme = cx.theme();
    let (picked, picked_hover) = match theme.is_dark() {
        true => (0.2, 0.26),
        false => (0.1, 0.14),
    };
    PickTint {
        hover: theme.list_hover,
        picked: theme.primary.opacity(picked),
        picked_hover: theme.primary.opacity(picked_hover),
        mark: theme.link,
    }
}

/// 界面字号是默认的几倍：估算文字宽度时乘上。
pub fn scale(cx: &App) -> f32 {
    f32::from(cx.theme().font_size) / crate::fonts::BASE_REM
}

/// 一个图标，按 14 像素画（和 13、14 号字的 x 高度配得上）。
pub fn icon(name: IconName) -> Icon {
    Icon::new(name).size_3p5()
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

/// 显示全文的提示：太长就折行，不撑出窗口。
pub fn full_text_tip(text: SharedString, window: &mut Window, cx: &mut App) -> AnyView {
    if hold_tip(window, cx) {
        return no_tip(cx);
    }
    Tooltip::element(move |_, _| {
        // 文字里的换行各占一行
        v_flex()
            .max_w(px(560.))
            .whitespace_normal()
            .children(text.split('\n').map(|line| div().child(line.to_string())))
    })
    .build(window, cx)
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
    Tooltip::element(move |_, _| {
        v_flex()
            .max_w(px(560.))
            .whitespace_normal()
            .child(title.clone())
            .child(div().text_xs().text_color(muted).child(sub.clone()))
    })
    .build(window, cx)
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
    Tooltip::new(text.into()).build(window, cx)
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
    Notification::new()
        .with_type(kind)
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
    let note = Notification::new().with_type(kind);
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

/// 顶栏上的图标按钮（第五版 `.ib`，28 见方）；`on` 是它管的东西开着。会话页、Git、文件三页的顶栏
/// 共用。
pub fn head_button(id: impl Into<ElementId>, icon: IconName, on: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let (fg, muted, hover, selected) = (
        theme.foreground,
        theme.muted_foreground,
        theme.list_hover,
        theme.list_active,
    );
    div()
        .id(id)
        .flex_none()
        .size(px(28.))
        .rounded(px(7.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_color(if on { fg } else { muted })
        .when(on, |el| el.bg(selected))
        .when(!on, |el| el.hover(|s| s.bg(hover).text_color(fg)))
        .child(Icon::new(icon).size(px(16.)))
}

/// 左栏的过滤框（第五版 `.flt`）：浅底、圆角，前面放大镜，没有边框。
pub fn filter_field(state: &Entity<gpui_kit::component::input::InputState>, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .h(px(30.))
        .flex()
        .items_center()
        .rounded(px(8.))
        .bg(theme.list_hover)
        .child(
            gpui_kit::component::input::Input::new(state)
                .appearance(false)
                .small()
                .cleanable(true)
                .prefix(
                    Icon::new(IconName::Search)
                        .size(px(14.))
                        .text_color(tones(cx).dim),
                ),
        )
}

/// 计数的小块：侧栏「本地修改」后面的数字、分组里有几项。
pub fn count_pill(count: usize, strong: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let (bg, fg) = if strong {
        (theme.primary, theme.primary_foreground)
    } else {
        (theme.muted, theme.muted_foreground)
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

/// 按名字生成的头像：一个带颜色的圆，里面是名字的首字。同一个名字颜色不变。
pub fn avatar(name: &str, size: f32, cx: &App) -> Div {
    let theme = cx.theme();
    let colors = [
        theme.blue,
        theme.green,
        theme.magenta,
        theme.cyan,
        theme.yellow,
        theme.red,
    ];
    let color = colors[name_slot(name, colors.len())];
    div()
        .flex_none()
        .size(px(size))
        .rounded_full()
        .bg(color.opacity(0.22))
        .text_color(color)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(size * 0.5))
        .line_height(px(size))
        .font_weight(FontWeight::SEMIBOLD)
        .child(initial(name))
}

/// 文件夹图标的颜色：文件页、本地修改、提交详情、比较的树和侧栏里分支的文件夹都用它，一眼分得出
/// 哪一行是文件夹。
pub fn folder_color(cx: &App) -> Hsla {
    cx.theme().info.opacity(0.85)
}

/// 工作区颜色有几种。
pub const HUES: usize = 6;

/// 依次给一串工作区名字分颜色（第几种）：按名字分到的那一种用得最少就用它，不然从它往后找用得最少
/// 的。所以前六个各是各的颜色，往后加的不改前面的。
pub(crate) fn hue_slots<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<usize> {
    let mut used = [0usize; HUES];
    names
        .into_iter()
        .map(|name| {
            let base = name_slot(name, HUES);
            let least = used.iter().copied().min().unwrap_or(0);
            let slot = (0..HUES)
                .map(|step| (base + step) % HUES)
                .find(|slot| used[*slot] == least)
                .unwrap_or(base);
            used[slot] += 1;
            slot
        })
        .collect()
}

/// 第 `slot` 种工作区颜色（哪个工作区是第几种见 `AppState::workspace_hues`）。从当前主题的标志色
/// 取，换主题跟着换。不用黄色：终端「已停下」是黄的；红色单用像出错，和黄、紫各混一半。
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

/// 工作区的色块：会话页侧栏的分节标题、工作区页的列表、「已固定」的行尾都用它标是哪个工作区。
pub fn hue_mark(color: Hsla, size: f32) -> Div {
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(size / 4.))
        .bg(color)
}

/// 名字落在第几个颜色上。
pub fn name_slot(name: &str, slots: usize) -> usize {
    // FNV-1a：同一个名字每次、每台电脑上算出来都一样
    let mut hash: u32 = 0x811c9dc5;
    for byte in name.trim().to_lowercase().bytes() {
        hash ^= byte as u32;
        hash = hash.wrapping_mul(0x01000193);
    }
    hash as usize % slots.max(1)
}

/// 仓库色块有几种颜色。
pub(crate) const REPO_HUES: usize = 8;

/// 仓库色块的颜色（会话页左栏、顶栏）：按名字分，同一个名字颜色不变。深色用亮一档的，浅色用深一档的。
pub(crate) fn repo_color(name: &str, cx: &App) -> Hsla {
    const DARK: [u32; REPO_HUES] = [
        0x34d399, 0xa78bfa, 0x2dd4bf, 0x818cf8, 0x38bdf8, 0xfb7185, 0xe879f9, 0xfb923c,
    ];
    const LIGHT: [u32; REPO_HUES] = [
        0x059669, 0x7c3aed, 0x0d9488, 0x4f46e5, 0x0284c7, 0xe11d48, 0xc026d3, 0xea580c,
    ];
    let slot = name_slot(name, REPO_HUES);
    let hex = if cx.theme().is_dark() {
        DARK[slot]
    } else {
        LIGHT[slot]
    };
    rgb(hex).into()
}

/// 仓库的色块：名字的缩写，底色是仓库颜色的 15%。
pub fn repo_chip(name: &str, size: f32, cx: &App) -> Div {
    let color = repo_color(name, cx);
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(size * 0.3))
        .bg(color.opacity(0.15))
        .text_color(color)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(size * 0.5))
        .line_height(px(size))
        .font_weight(FontWeight::BOLD)
        .child(initials(name))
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
    let (border, muted, fg) = (theme.border, theme.muted_foreground, theme.foreground);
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
        .border_1()
        .border_color(border)
        .bg(tones(cx).card)
        .text_size(text_px(13.))
        .text_color(muted)
        .child(div().flex_none().flex().items_center().child(icon))
        .child(div().flex_none().text_color(fg).child(title.into()))
        .child(clipped(id, detail).flex_1())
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

/// 仓库名的缩写：按 -、_、.、空格和大小写分段，两段以上取前两段的首字母，一段取前两个字母；
/// 中文等取第一个字。
fn initials(name: &str) -> String {
    let name = name.trim();
    match name.chars().find(|c| c.is_alphanumeric()) {
        None => return "?".into(),
        Some(c) if !c.is_ascii() => return c.to_string(),
        Some(_) => {}
    }
    let mut parts: Vec<String> = Vec::new();
    let mut last_lower = false;
    for c in name.chars() {
        if !c.is_alphanumeric() {
            last_lower = false;
            parts.push(String::new());
            continue;
        }
        if c.is_uppercase() && last_lower {
            parts.push(String::new());
        }
        last_lower = c.is_lowercase();
        match parts.last_mut() {
            Some(part) => part.push(c),
            None => parts.push(c.to_string()),
        }
    }
    parts.retain(|part| !part.is_empty());
    let text: String = match parts.as_slice() {
        [one] => one.chars().take(2).collect(),
        [a, b, ..] => a.chars().take(1).chain(b.chars().take(1)).collect(),
        [] => "?".into(),
    };
    text.to_uppercase()
}

/// 头像里的字：英文名取首字母（大写），中文名取第一个字。
fn initial(name: &str) -> String {
    name.trim()
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_else(|| "?".into())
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
    ok: &'static str,
    danger: bool,
    window: &mut Window,
    cx: &mut App,
    action: impl Fn(&mut Window, &mut App) + 'static,
) {
    let action = Rc::new(action);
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
                            .label(tr("取消"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("ok")
                            .label(ok)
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
/// 文件页、SSH 页共用。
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
pub fn ask_name<T: 'static>(
    title: &'static str,
    placeholder: &'static str,
    value: String,
    ok: &'static str,
    allow_empty: bool,
    path: Option<SharedString>,
    window: &mut Window,
    cx: &mut Context<T>,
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
                    .child(Input::new(&input))
                    .children(path.clone().map(|path| path_row(path, cx))),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("cancel")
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
                    .child(Input::new(&input))
                    .children(hint.map(|hint| div().text_xs().text_color(muted).child(hint))),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("cancel")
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

/// 「⋯」：收起来的工具（会话页、仓库终端页的并排查看、发送文件、重启，设计见
/// `docs/design/session-tabs/` 方案 B）。只有图标，菜单往左下展开。悬停提示用 [`tip`]：
/// 菜单开着时不弹，组件自带的提示会盖住菜单的第一项。
pub fn more_tools(
    id: &'static str,
    menu: impl Fn(
        gpui_kit::component::menu::PopupMenu,
        &mut Window,
        &mut Context<gpui_kit::component::menu::PopupMenu>,
    ) -> gpui_kit::component::menu::PopupMenu
    + 'static,
) -> impl IntoElement {
    div()
        .id(SharedString::from(format!("{id}-tip")))
        .flex_none()
        .tooltip(|window, cx| tip(tr("更多"), window, cx))
        .child(
            Button::new(id)
                .ghost()
                .small()
                .icon(icon(IconName::Ellipsis))
                .dropdown_menu_with_anchor(Anchor::TopRight, menu),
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
    use super::{HUES, hue_slots, initial, initials, name_slot, one_line};

    #[test]
    fn 仓库色块的缩写() {
        assert_eq!(initials("mochi"), "MO");
        assert_eq!(initials("shop-api"), "SA");
        assert_eq!(initials("kuai_docs"), "KD");
        assert_eq!(initials("dotFiles"), "DF");
        assert_eq!(initials("x"), "X");
        assert_eq!(initials(".config"), "CO");
        assert_eq!(initials("家庭拓扑"), "家");
        assert_eq!(initials("--"), "?");
    }

    #[test]
    fn 单行显示时换行和控制字符换成看得见的() {
        assert_eq!(one_line("wt-nl\nb").as_ref(), "wt-nl↵b");
        assert_eq!(one_line("a\r\nb\tc\u{1b}d").as_ref(), "a↵↵b c\u{FFFD}d");
        assert_eq!(one_line("普通的名字.txt").as_ref(), "普通的名字.txt");
    }

    #[test]
    fn 头像取名字的首字() {
        assert_eq!(initial("frank"), "F");
        assert_eq!(initial("  张三"), "张");
        assert_eq!(initial("<bot>"), "B");
        assert_eq!(initial(""), "?");
    }

    #[test]
    fn 同一个名字颜色不变() {
        assert_eq!(name_slot("Alice", 6), name_slot("alice ", 6));
        assert!(name_slot("别人", 6) < 6);
        assert_eq!(name_slot("x", 0), 0);
    }

    #[test]
    fn 工作区颜色_前六个各不相同_后加的不改前面的() {
        let names = ["alpha", "beta", "gamma", "delta", "kuai", "notes", "extra"];
        let slots = hue_slots(names);
        let mut first: Vec<usize> = slots[..HUES].to_vec();
        first.sort();
        first.dedup();
        assert_eq!(first.len(), HUES, "{slots:?}");
        // 后面加一个，前面的不变
        assert_eq!(hue_slots(names[..3].iter().copied()), slots[..3]);
        // 没撞的就是按名字分到的那一种
        assert_eq!(slots[0], name_slot("alpha", HUES));
        // 撞了的从名字分到的那一种往后找
        let same = hue_slots(["a", "a"]);
        assert_eq!(same[1], (same[0] + 1) % HUES);
    }
}
