//! 对话页、新建会话页共用的弹层零件：输入框底下点开弹层的按钮（第六版 `.ctlb`）、分栏的标题和行、
//! 模式和思考深度的说法、各家的图标。

use fr_core::agent::Agent;
use fr_core::i18n::{tr, tr_key, trc};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, Selectable, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::{fonts, presets, ui};

/// 输入框底下点开弹层的按钮：字和图标由外面给，悬停、点开时有底色。
#[derive(IntoElement)]
pub struct Trigger {
    id: ElementId,
    content: AnyElement,
    open: bool,
    /// 平时是次要文字的颜色（模式、上下文）
    muted: bool,
}

impl Trigger {
    pub fn new(id: impl Into<ElementId>, content: AnyElement) -> Self {
        Self {
            id: id.into(),
            content,
            open: false,
            muted: false,
        }
    }

    pub fn muted(mut self) -> Self {
        self.muted = true;
        self
    }
}

impl Selectable for Trigger {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl RenderOnce for Trigger {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (fg, muted, hover) = (theme.foreground, theme.muted_foreground, theme.list_hover);
        h_flex()
            .id(self.id)
            .h(px(32.))
            .px(px(10.))
            .gap(px(7.))
            .rounded(px(9.))
            .cursor_pointer()
            .whitespace_nowrap()
            .text_size(fonts::chat_px(14.))
            .text_color(if self.muted && !self.open { muted } else { fg })
            .when(self.open, |el| el.bg(hover))
            .hover(|s| s.bg(hover).text_color(fg))
            .child(self.content)
    }
}

/// 分栏弹层里一栏的标题（第六版 `.colh`），右边可以带一行小字。
pub fn column_head(text: &'static str, small: Option<SharedString>, cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .h(px(38.))
        .mx(px(12.))
        .gap(px(8.))
        .border_b_1()
        .border_color(theme.border)
        .text_size(fonts::chat_px(13.))
        .text_color(theme.muted_foreground)
        .child(text)
        .children(small.map(|small| {
            div()
                .ml_auto()
                .min_w_0()
                .truncate()
                .text_size(fonts::chat_px(12.))
                .text_color(ui::tones(cx).dim)
                .child(small)
        }))
}

/// 弹层里的一行（第六版 `.prow`）。
pub fn row(id: impl Into<ElementId>, enabled: bool, picked: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let hover = theme.list_hover;
    h_flex()
        .id(id)
        .w_full()
        .min_h(px(34.))
        .px(px(10.))
        .py(px(7.))
        .gap(px(8.))
        .rounded(px(8.))
        .text_size(fonts::chat_px(14.))
        .when(picked, |el| el.bg(hover))
        .when(enabled, |el| el.cursor_pointer().hover(|s| s.bg(hover)))
        .when(!enabled, |el| el.opacity(0.45))
}

/// 行尾的勾。
pub fn check() -> Icon {
    Icon::new(IconName::Check)
        .size(px(14.))
        .ml_auto()
        .flex_none()
}

/// 行里名字后面的小字（第六版 `.sub`）。
pub fn sub(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .min_w_0()
        .truncate()
        .text_size(fonts::chat_px(12.))
        .text_color(ui::tones(cx).dim)
        .child(text.into())
}

/// 空着的一栏写一句（无模型可选、无思考深度）。
pub fn empty(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .px(px(10.))
        .py(px(7.))
        .text_size(fonts::chat_px(13.))
        .text_color(ui::tones(cx).dim)
        .child(text.into())
}

/// 思考深度写成字（空的是默认）。
pub fn effort_label(level: &str) -> String {
    match level {
        "" | "auto" | "default" => trc("思考深度", "默认").to_string(),
        "none" => tr("不思考").to_string(),
        "minimal" => tr("最低").to_string(),
        "ultra" => trc("思考深度", "极致").to_string(),
        other => crate::tasks::text::effort(other),
    }
}

/// 一种权限模式：图标、名字、说明。
pub struct ModeInfo {
    pub id: &'static str,
    pub icon: IconName,
    pub name: &'static str,
    pub about: &'static str,
}

/// 认得的权限模式（[`fr_core::agent::Mode`] 的编号），按这个先后排。
pub const MODES: [ModeInfo; 5] = [
    ModeInfo {
        id: "supervised",
        icon: IconName::Lock,
        name: tr_key("每次询问"),
        about: tr_key("运行命令、修改文件前先询问。"),
    },
    ModeInfo {
        id: "edits",
        icon: IconName::Pen,
        name: tr_key("自动接受修改"),
        about: tr_key("修改文件时不询问，其他操作先询问。"),
    },
    ModeInfo {
        id: "plan",
        icon: IconName::List,
        name: tr_key("规划"),
        about: tr_key("只读取代码并给出方案，不修改文件。"),
    },
    ModeInfo {
        id: "auto",
        icon: IconName::Shield,
        name: tr_key("自动"),
        about: tr_key("常规操作自行放行，其余先询问。"),
    },
    ModeInfo {
        id: "full",
        icon: IconName::ShieldAlert,
        name: tr_key("完全访问"),
        about: tr_key("不再询问，命令和修改直接执行。"),
    },
];

pub fn mode_info(id: &str) -> Option<&'static ModeInfo> {
    MODES.iter().find(|mode| mode.id == id)
}

/// 各家的图标（和预设里的一样）。
pub fn agent_icon(agent: Agent, size: f32, cx: &App) -> Icon {
    let name = match agent {
        Agent::Claude => "claude-code",
        Agent::Codex => "openai",
        Agent::OpenCode => "opencode",
    };
    presets::icon(name)
        .size(px(size))
        .text_color(presets::color(name, None, cx))
}

/// 命令的第一个词（程序）：对话会话只用它启动，不带终端界面的参数（`codex --no-alt-screen`）。
pub fn program_word(command: &str) -> String {
    let command = command.trim();
    if let Some(rest) = command.strip_prefix('"') {
        return match rest.split_once('"') {
            Some((word, _)) => format!("\"{word}\""),
            None => command.to_string(),
        };
    }
    command
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::program_word;

    #[test]
    fn 命令的第一个词() {
        assert_eq!(program_word("codex --no-alt-screen"), "codex");
        assert_eq!(
            program_word("\"/opt/x y/claude\" --x"),
            "\"/opt/x y/claude\""
        );
        assert_eq!(program_word("  opencode "), "opencode");
    }
}
