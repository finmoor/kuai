//! 一个终端（[`Row`]）怎么画：名字、状态的字和颜色、圆点、程序图标、行尾的状态。会话页、仓库的
//! 终端页和详情面板、远程页都用。

use fr_core::i18n::tr;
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

/// 状态写成字：等待确认、运行中、静默 3 分钟、有新回复 · 5 分钟前、空闲、已退出、状态未知；离开期间
/// 有更新的写这个。
pub fn state_text(row: &Row) -> SharedString {
    if row.away && row.online && !row.needs() && row.failed().is_none() {
        return tr("离开期间有更新").into();
    }
    state_words(row).into()
}

/// 会话的程序图标（15 见方）：认得出的程序画它的标志，自己加的预设画它的图标（挑了颜色的用挑的），别的是
/// 星芒（AI 助手）、三角（别的命令）、提示符（只有 shell）。没报程序的画状态圆点。主机没连着、程序结束了、
/// 休眠了的淡一些。
pub fn agent_icon(row: &Row, cx: &App) -> Div {
    let known = known_icon(row, cx).unwrap_or_default();
    let color = presets::color(&known.0, known.1, cx);
    let color = match (row.alive && row.online, row.dimmed()) {
        (true, false) => color,
        (true, true) => color.opacity(0.5),
        (false, _) => color.opacity(0.55),
    };
    mark(row, color, cx)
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

fn mark(row: &Row, color: Hsla, cx: &App) -> Div {
    let slot = h_flex().flex_none().size(px(15.)).justify_center();
    if let Some((icon, _)) = known_icon(row, cx) {
        return slot.child(presets::icon(&icon).size(px(14.)).text_color(color));
    }
    let glyph = |name: IconName| Icon::new(name).size(px(14.)).text_color(color);
    match row.program() {
        Program::Unknown => slot.child(dot(row.state, 7., cx)),
        Program::Agent => slot.child(glyph(IconName::Sparkles)),
        Program::Command => slot.child(glyph(IconName::Play)),
        Program::Shell => slot.child(glyph(IconName::Terminal)),
    }
}

/// 会话那一行的右边，只有一格（和 [`fr_front::board::SideLook::cell`] 同一套）：要人处理的写原因（等着的
/// 琥珀，停下了的红色），正在运行是筷子，有新回复是蓝点，休眠是月亮，其余是 [`agent_icon`]。左栏、详情面板都用它。
pub fn row_cell(row: &Row, cx: &App) -> Div {
    let theme = cx.theme();
    let dim = ui::tones(cx).dim;
    let cell = h_flex()
        .flex_none()
        .min_w(px(15.))
        .justify_end()
        .whitespace_nowrap()
        .text_size(ui::text_px(12.))
        .text_color(theme.muted_foreground);
    let waking = row.slept.as_ref().map(|slept| slept.waking);
    match () {
        _ if !row.online => cell.child(agent_icon(row, cx)),
        _ if !row.alive => cell.child(tr("已退出")),
        // 要运行的命令、对话会话的程序在等主机的代理就绪
        _ if row.wait.is_some() => cell.text_color(theme.warning).child(tr("等待代理")),
        _ if row.failed().is_some() => cell.text_color(theme.danger).child(need_words(row)),
        _ if row.needs() => cell.text_color(theme.warning).child(need_words(row)),
        _ if row.unread() => cell.child(fresh_dot(cx)),
        _ if row.state == TermState::Running => cell.child(marks::sticks(17.)),
        _ if waking == Some(true) => cell.child(tr("正在恢复")),
        _ if waking == Some(false) => {
            cell.child(Icon::new(IconName::Moon).size(px(14.)).text_color(dim))
        }
        _ => cell.child(agent_icon(row, cx)),
    }
}

/// 同上，程序图标另画在前面的地方用：没有状态可写的是 None。
pub fn status_cell(row: &Row, cx: &App) -> Option<Div> {
    let idle = row.online
        && row.alive
        && row.wait.is_none()
        && row.failed().is_none()
        && !row.needs()
        && !row.unread()
        && row.state != TermState::Running
        && row.slept.is_none();
    (row.online && !idle).then(|| row_cell(row, cx))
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
