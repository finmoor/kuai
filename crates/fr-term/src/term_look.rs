//! 一个终端（[`Row`]）怎么画：名字、状态的字和颜色、圆点、程序图标、行尾的状态。会话页、仓库的
//! 终端页和详情面板、远程页都用。

use fr_core::i18n::tr;
use fr_ui::logo::logo;
use fr_ui::ui;
use fr_ui::{marks, presets};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::term_board::{Program, Row, TermState, need_words, state_words};

/// 列表、标签上写的终端名字：起过的名字；没起过是程序设的标题（完整路径只留程序名）或预设的
/// 名字，同一个仓库里重名的加序号；都没有的写「终端 N」（[`TermBoard`] 算好的，见 [`Row::label`]）。
pub fn term_name(row: &Row, _cx: &App) -> SharedString {
    row.label.clone()
}

/// 状态前面的圆点：运行中是筷子的颜色，有新回复蓝色，静默实心灰，空闲空心，状态未知淡一档的空心。
/// 要人处理的由调用方画警示色。
pub fn dot(state: TermState, size: f32, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    let dot = div().flex_none().size(px(size)).rounded_full();
    match state {
        TermState::Running => dot.bg(ui::tones(cx).stick_dark),
        TermState::Waiting => dot.bg(ui::tones(cx).fresh_dot),
        TermState::Quiet => dot.bg(muted.opacity(0.7)),
        TermState::Idle => dot.border_1().border_color(muted),
        TermState::Unknown => dot.border_1().border_color(muted.opacity(0.5)),
    }
}

/// 状态的颜色（行尾的字、格头）：停下了要人处理的红色，等着的琥珀，有新回复蓝色，别的灰。
pub fn state_color(row: &Row, cx: &App) -> Hsla {
    let theme = cx.theme();
    match (row.needs(), row.unread()) {
        _ if row.failed().is_some() => theme.danger,
        (true, _) => theme.warning,
        (false, true) => ui::tones(cx).fresh,
        _ => theme.muted_foreground,
    }
}

/// 状态写成字：等待确认、运行中、静默 3 分钟、有新回复 · 5 分钟前、空闲、已退出、状态未知。
pub fn state_text(row: &Row) -> SharedString {
    state_words(row).into()
}

/// 会话的程序图标（15 见方）：认得出的程序画它的标志，自己加的预设画它的图标（挑了颜色的用挑的），别的是
/// 星芒（AI 助手）、三角（别的命令）、提示符（只有 shell）。没报程序的画状态圆点。主机没连着、程序结束了、
/// 休眠了的去掉颜色、淡一些。
pub fn agent_icon(row: &Row, cx: &App) -> Div {
    let slot = h_flex().flex_none().size(px(15.)).justify_center();
    let faded = !row.alive || !row.online || row.dimmed();
    if let Some((icon, hue)) = known_icon(row, cx) {
        let mark = logo(icon, hue, 14.).plain(faded);
        return slot.when(faded, |slot| slot.opacity(0.55)).child(mark);
    }
    let muted = cx.theme().muted_foreground;
    let color = if faded { muted.opacity(0.55) } else { muted };
    let glyph = |name: IconName| Icon::new(name).size(px(14.)).text_color(color);
    match row.program() {
        Program::Unknown => slot.child(dot(row.state, 7., cx)),
        Program::Agent => slot.child(glyph(IconName::Sparkles)),
        Program::Command => slot.child(glyph(IconName::Play)),
        Program::Shell => slot.child(glyph(IconName::Terminal)),
    }
}

/// 认得出的程序画哪个图标、挑了什么颜色。进程名认不出（npm 装的程序在 Windows 上叫 node）、这个终端又是
/// 从预设开的：画那个预设的。
fn known_icon(row: &Row, cx: &App) -> Option<(String, Option<usize>)> {
    if !matches!(row.program(), Program::Agent | Program::Command) {
        return None;
    }
    let running = (row.programs.as_deref())
        .and_then(|programs| presets::program_icon(&row.id.machine, programs, cx))
        .map(|icon| (icon, None));
    let started = || (row.start.as_ref()).map(|start| (start.icon.clone(), start.hue));
    (running.or_else(started)).filter(|(icon, _)| !icon.is_empty())
}

/// 行尾图标那一格多宽：装得下筷子，各行的图标对齐成一列。
pub const MARK_WIDTH: f32 = 17.;

/// 行尾最右那一格画什么（和 [`fr_front::board::SideLook::cell`] 同一套）。
enum Mark {
    /// 写原因：等着的琥珀，停下了的红色，别的次要文字
    Words(SharedString, Option<Hsla>),
    Running,
    Asleep,
    Program,
}

fn mark_of(row: &Row, cx: &App) -> Mark {
    let theme = cx.theme();
    let words = |text: &'static str| Mark::Words(text.into(), None);
    let waking = row.slept.as_ref().map(|slept| slept.waking);
    match () {
        _ if !row.online => Mark::Program,
        _ if !row.alive => words(tr("已退出")),
        // 要运行的命令、对话会话的程序在等主机的代理就绪
        _ if row.wait.is_some() => Mark::Words(tr("等待代理").into(), Some(theme.warning)),
        _ if row.failed().is_some() => Mark::Words(need_words(row).into(), Some(theme.danger)),
        _ if row.needs() => Mark::Words(need_words(row).into(), Some(theme.warning)),
        _ if row.state == TermState::Running => Mark::Running,
        _ if waking == Some(true) && !row.unread() => words(tr("正在恢复")),
        _ if waking == Some(false) => Mark::Asleep,
        _ => Mark::Program,
    }
}

/// 行尾写着的时间（1970 年以来的秒数）：最近一次干完活的。写着原因的、正在运行的、普通终端没有。
pub fn shown_time(row: &Row, cx: &App) -> Option<i64> {
    match mark_of(row, cx) {
        Mark::Asleep | Mark::Program => row.done_at(),
        Mark::Words(..) | Mark::Running => None,
    }
}

/// 图标前面的：有新回复的蓝点，最近一次干完活的时间。
fn lead(row: &Row, mark: &Mark, cx: &App) -> Option<Div> {
    if matches!(mark, Mark::Words(..)) {
        return None;
    }
    let fresh = row.unread();
    let now = (fr_core::store::now_ms() / 1000) as i64;
    let at = shown_time(row, cx).map(|at| fr_core::task_text::row_when(at, now));
    let fg = cx.theme().foreground;
    (fresh || at.is_some()).then(|| {
        h_flex()
            .flex_none()
            .gap(px(6.))
            .children(fresh.then(|| fresh_dot(cx).mx_0().test_support()))
            .children(at.map(|at| {
                div()
                    .id("row-time")
                    .test_support()
                    .aria_label(at.clone())
                    .when(fresh, |time| time.text_color(fg))
                    .child(SharedString::from(at))
            }))
    })
}

fn draw_mark(row: &Row, mark: Mark, cx: &App) -> Div {
    let slot = h_flex().flex_none().w(px(MARK_WIDTH)).justify_center();
    match mark {
        Mark::Words(text, color) => div()
            .flex_none()
            .when_some(color, |words, color| words.text_color(color))
            .child(text),
        Mark::Running => slot.child(marks::sticks(MARK_WIDTH)),
        Mark::Asleep => {
            slot.child((Icon::new(IconName::Moon).size(px(14.))).text_color(ui::tones(cx).dim))
        }
        Mark::Program => slot.child(agent_icon(row, cx)),
    }
}

fn cell_box(cx: &App) -> Div {
    h_flex()
        .flex_none()
        .gap(px(7.))
        .justify_end()
        .whitespace_nowrap()
        .text_size(ui::text_px(12.))
        .text_color(cx.theme().muted_foreground)
}

/// 会话那一行的右边：要人处理的写原因；别的是［蓝点］［时间］［图标］，图标那一格是正在运行的筷子、
/// 休眠的月亮或 [`agent_icon`]。详情面板用它。
pub fn row_cell(row: &Row, cx: &App) -> Div {
    let mark = mark_of(row, cx);
    let lead = lead(row, &mark, cx);
    (cell_box(cx).children(lead)).child(draw_mark(row, mark, cx))
}

/// 左栏里的：鼠标移到 `group` 这一行上、菜单开着（`open`）时图标那一格让给「⋯」，时间不动。
pub fn side_cell(row: &Row, group: &'static str, open: bool, cx: &App) -> Div {
    let mark = mark_of(row, cx);
    let lead = lead(row, &mark, cx);
    let mark = draw_mark(row, mark, cx)
        .when(open, |mark| mark.invisible())
        .group_hover(group, |s| s.invisible());
    cell_box(cx).children(lead).child(mark)
}

/// 同 [`row_cell`]，程序图标另画在前面的地方用：没有别的可写的是 None。
pub fn status_cell(row: &Row, cx: &App) -> Option<Div> {
    let mark = mark_of(row, cx);
    let lead = lead(row, &mark, cx);
    let mark = match mark {
        Mark::Program => None,
        mark => Some(draw_mark(row, mark, cx)),
    };
    (lead.is_some() || mark.is_some()).then(|| cell_box(cx).children(lead).children(mark))
}

/// 有新回复的点。
pub fn fresh_dot(cx: &App) -> Stateful<Div> {
    div()
        .id("fresh")
        .aria_label(tr("有新回复"))
        .flex_none()
        .size(px(7.))
        .mx(px(4.))
        .rounded_full()
        .bg(ui::tones(cx).fresh_dot)
}

/// 多久以前：最近一次输出（AI 终端是最近一次干活）离现在多久，没输出过的从开出来算。
pub fn ago(row: &Row) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let at = match row.last_output {
        Some(at) => now.saturating_sub(at.elapsed().as_secs()),
        None => row.born,
    };
    fr_core::task_text::ago(at, now)
}
