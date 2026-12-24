//! 一个终端（[`Row`]）怎么画：名字、状态的字和颜色、圆点、程序图标、行尾的状态。会话页、仓库的
//! 终端页和详情面板、SSH 页都用。

use fr_core::i18n::tr;
use fr_ui::presets;
use fr_ui::ui;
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

/// 状态前面的圆点：运行中、有新回复实心主色，静默实心灰，空闲空心，状态未知淡一档的空心。要人处理的
/// 由调用方画警示色。
pub fn dot(state: TermState, size: f32, cx: &App) -> Div {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let dot = div().flex_none().size(px(size)).rounded_full();
    match state {
        TermState::Running => dot.bg(theme.primary),
        TermState::Waiting => dot.bg(theme.primary),
        TermState::Quiet => dot.bg(muted.opacity(0.7)),
        TermState::Idle => dot.border_1().border_color(muted),
        TermState::Unknown => dot.border_1().border_color(muted.opacity(0.5)),
    }
}

/// 状态的颜色（行尾的字、格头）：没起来的红色，要人处理的警示色，有新回复、运行中主色，别的灰。
pub fn state_color(row: &Row, cx: &App) -> Hsla {
    let theme = cx.theme();
    match (row.needs(), row.unread()) {
        _ if row.failed().is_some() => theme.danger,
        (true, _) => theme.warning,
        (false, true) => theme.primary,
        _ if row.online && row.alive && row.state == TermState::Running => theme.primary,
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

/// 会话前面的程序图标（第五版 `.ag`，15 见方）：认得出的程序画它的标志、用它的颜色，别的是星芒
/// （AI 助手）、三角（别的命令）、提示符（只有 shell）。没报程序的画状态圆点。主机没
/// 连着、程序结束了的淡一档。
pub fn agent_icon(row: &Row, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    // 主机没连着、程序结束了淡一些；休眠的整行淡一半
    let fade = |color: Hsla| match (row.alive && row.online, row.dimmed()) {
        (true, false) => color,
        (true, true) => color.opacity(0.5),
        (false, _) => color.opacity(0.55),
    };
    let slot = h_flex().flex_none().size(px(15.)).justify_center();
    // 进程名认不出（npm 装的程序在 Windows 上叫 node）、这个终端又是从预设开的：画那个预设的
    let known = match row.program() {
        Program::Agent | Program::Command => row
            .programs
            .as_deref()
            .and_then(|programs| presets::program_icon(&row.id.machine, programs, cx))
            .map(|icon| (icon, None))
            .or_else(|| (row.start.as_ref()).map(|start| (start.icon.clone(), start.hue))),
        Program::Shell | Program::Unknown => None,
    };
    if let Some((icon, hue)) = known.filter(|(icon, _)| !icon.is_empty()) {
        let color = fade(presets::color(&icon, hue, cx));
        return slot.child(presets::icon(&icon).size(px(13.)).text_color(color));
    }
    let glyph = |name: IconName| Icon::new(name).size(px(13.)).text_color(fade(muted));
    match row.program() {
        Program::Unknown => slot.child(dot(row.state, 7., cx)),
        Program::Agent => slot.child(glyph(IconName::Sparkles)),
        Program::Command => slot.child(glyph(IconName::Play)),
        Program::Shell => slot.child(glyph(IconName::Terminal)),
    }
}

/// 会话的状态（行尾）：未连接、已退出、等待代理，没起来的（标红），要人处理的（等待确认、等待回答），
/// 有新回复的（主色的点加多久以前），运行中、正在恢复（休眠的终端）、已转交，别的写多久以前有过输出
/// （休眠的也是：整行淡一半，见 [`Row::dimmed`]）。会话页、仓库页的详情面板都用它。`slim`：地方窄，
/// 只画图标、点，字让给名字（悬停提示里有）。
pub fn row_status(row: &Row, slim: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let base = h_flex()
        .flex_none()
        .gap(px(5.))
        .text_size(ui::text_px(12.))
        .text_color(theme.muted_foreground);
    let icon = |name: IconName| Icon::new(name).size(px(13.)).flex_none();
    let say = |text: &str| (!slim).then(|| SharedString::from(text.to_string()));
    if !row.online {
        return base
            .text_color(ui::tones(cx).dim)
            .children(say(tr("未连接")));
    }
    if !row.alive {
        return base.children(say(tr("已退出")));
    }
    // 要运行的命令、对话会话的程序在等主机的代理就绪
    if row.wait.is_some() {
        return base
            .text_color(theme.warning)
            .child(icon(IconName::LoaderCircle))
            .children(say(tr("等待代理")));
    }
    // 新建的对话没起来
    if row.failed().is_some() {
        return base
            .text_color(theme.danger)
            .child(icon(IconName::TriangleAlert))
            .children(say(need_words(row)));
    }
    if row.needs() {
        let text = need_words(row);
        let glyph = match text == tr("等待回答") {
            true => IconName::MessageSquare,
            false => IconName::ShieldAlert,
        };
        return base
            .text_color(theme.warning)
            .child(icon(glyph))
            .children(say(text));
    }
    // 有新回复：主色的点加多久以前（名字加粗，见各处的名字）
    if row.unread() {
        return base
            .text_color(theme.primary)
            .font_weight(FontWeight::SEMIBOLD)
            .child(
                div()
                    .flex_none()
                    .size(px(7.))
                    .rounded_full()
                    .bg(theme.primary),
            )
            .children(say(&ago(row)));
    }
    if row.state == TermState::Running {
        // 原型里是转圈的虚线圈：动画要整个窗口每帧重画，这里画静止的
        return base
            .child(icon(IconName::LoaderCircle))
            .children(say(tr("运行中")));
    }
    if row.slept.as_ref().is_some_and(|slept| slept.waking) {
        return base
            .child(icon(IconName::LoaderCircle))
            .children(say(tr("正在恢复")));
    }
    base.children(say(&ago(row)))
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

/// 终端前面的图标（占 14 像素宽）：形状看里面跑的程序（AI 助手是星芒，别的命令是三角，只有
/// shell 是提示符），颜色看状态（要人处理的警示色、有新回复和运行中主色、空闲和已结束灰色）。没报程序的
/// 退回状态圆点。
pub fn term_icon(row: &Row, cx: &App) -> Div {
    let theme = cx.theme();
    let color = match (row.alive && row.online, row.wants_look(), row.state) {
        _ if row.trouble() => theme.danger,
        _ if row.needs() => theme.warning,
        (_, true, _) => theme.primary,
        (true, false, TermState::Running) => theme.primary,
        // 休眠的：淡一半
        (true, ..) if row.dimmed() => theme.muted_foreground.opacity(0.5),
        (true, ..) => theme.muted_foreground,
        // 主机没连着：淡一档
        (false, ..) => theme.muted_foreground.opacity(0.55),
    };
    let slot = h_flex().flex_none().size(px(14.)).justify_center();
    let glyph = |name: IconName, size: f32| Icon::new(name).size(px(size)).text_color(color);
    // 认得出的程序（内置预设的那几家、自己加的预设）画它的图标。进程名认不出（npm 装的程序在
    // Windows 上叫 node）、这个终端又是从预设开的，画那个预设的
    let known = match row.program() {
        Program::Agent | Program::Command => row
            .programs
            .as_deref()
            .and_then(|programs| presets::program_icon(&row.id.machine, programs, cx))
            .or_else(|| row.start.as_ref().map(|start| start.icon.clone())),
        Program::Shell | Program::Unknown => None,
    };
    if let Some(icon) = known {
        return slot.child(presets::icon(&icon).size(px(13.)).text_color(color));
    }
    match row.program() {
        Program::Unknown => slot.child(dot(row.state, 8., cx)),
        Program::Agent => slot.child(glyph(IconName::Sparkles, 14.)),
        Program::Command => slot.child(glyph(IconName::Play, 11.)),
        Program::Shell => slot.child(glyph(IconName::Terminal, 14.)),
    }
}
