//! 会话页、仓库终端页共用的：这个终端能不能看对话、现在看哪个（切过的记在一处，两页一样）、显示着的
//! 终端的对话视图（看对话时才建）、标签栏右侧的「终端 / 对话」。

use std::collections::HashMap;
use std::sync::Arc;

use fr_channel::Connection;
use fr_core::i18n::tr;
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{ChatEvent, ChatView};
use crate::settings::{ChatDefault, TerminalSettings};
use crate::term_board::{Agent, Row, TermId};
use crate::terminal::TerminalView;
use crate::ui;

/// 各终端看的是对话还是终端：切过的才记。
#[derive(Default)]
struct Modes(HashMap<TermId, bool>);

impl Global for Modes {}

/// 这个终端能不能看对话：设置里开了、里面在跑 Claude Code、终端在跑、主机连着、画面接着的 kuaid 认
/// `chat_watch`（协议 20）。能看时返回画面接着的连接。
pub fn available(
    row: &Row,
    terminal: &Entity<TerminalView>,
    settings: &TerminalSettings,
    cx: &App,
) -> Option<Arc<Connection>> {
    let claude = row.programs.as_ref().is_some_and(|programs| {
        programs
            .iter()
            .any(|name| Agent::of(name) == Some(Agent::Claude))
    });
    if !(settings.chat_view && row.alive && row.online && claude) {
        return None;
    }
    terminal
        .read(cx)
        .conn()
        .filter(|conn| conn.hello.protocol >= fr_core::protocol::CHAT_SINCE)
}

/// 这个终端现在看的是不是对话：切过的按切过的，没切过的按设置里的「默认显示」。
pub fn showing_chat(id: &TermId, settings: &TerminalSettings, cx: &App) -> bool {
    cx.try_global::<Modes>()
        .and_then(|modes| modes.0.get(id).copied())
        .unwrap_or(settings.chat_default == ChatDefault::Chat)
}

/// 记下这个终端看对话（真）还是终端。
pub fn set_showing_chat(id: &TermId, chat: bool, cx: &mut App) {
    cx.default_global::<Modes>().0.insert(id.clone(), chat);
}

/// 显示着的那个终端的对话视图。
pub struct ChatSlot {
    /// 建它时接着的终端画面：画面换了（换了终端、重建了画面）就要重建
    view: EntityId,
    pub chat: Entity<ChatView>,
    /// 点了「切换到终端」
    _events: Subscription,
}

impl ChatSlot {
    /// 这个对话视图接着的是不是 `terminal` 这个画面。
    pub fn shows(&self, terminal: &Entity<TerminalView>) -> bool {
        self.view == terminal.entity_id()
    }

    /// 给终端 `id` 的画面 `terminal`（经 `conn`）建对话视图。`focus` 时光标进它的输入框；点了里面的
    /// 「切换到终端」时调 `show_terminal`。
    pub fn new<V: 'static>(
        terminal: &Entity<TerminalView>,
        conn: Arc<Connection>,
        id: &TermId,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<V>,
        show_terminal: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    ) -> ChatSlot {
        let chat = cx.new(|cx| ChatView::new(terminal.clone(), conn, id, window, cx));
        let events = cx.subscribe_in(
            &chat,
            window,
            move |this, _, event: &ChatEvent, window, cx| match event {
                ChatEvent::ShowTerminal => show_terminal(this, window, cx),
            },
        );
        if focus {
            chat.focus_handle(cx).focus(window, cx);
        }
        ChatSlot {
            view: terminal.entity_id(),
            chat,
            _events: events,
        }
    }
}

/// 标签栏右侧的「终端 / 对话」：`chat` 是现在看着对话；点了另一边调 `pick`（参数是要不要看对话）。
/// 只有图标，名字写在悬停提示里：原来带字，和并排、发送文件、重启几个按钮一起占掉了标签栏一大截
/// （`docs/design/session-tabs/`，方案 B）。
pub fn toggle(
    chat: bool,
    cx: &App,
    pick: impl Fn(bool, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let theme = cx.theme();
    let (track, fg, muted) = (theme.secondary, theme.foreground, theme.muted_foreground);
    let dark = theme.is_dark();
    let on_bg = if dark {
        track.blend(fg.opacity(0.12))
    } else {
        theme.background
    };
    let items = [
        (
            false,
            "chat-toggle-terminal",
            IconName::SquareTerminal,
            tr("终端"),
            None,
        ),
        (
            true,
            "chat-toggle-chat",
            IconName::MessageSquare,
            tr("对话"),
            Some(tr(
                "试验功能：以对话形式查看 Claude Code，内容取自其会话记录",
            )),
        ),
    ];
    h_flex()
        .flex_none()
        .p(px(2.))
        .gap(px(2.))
        .rounded(px(7.))
        .bg(track)
        .children(items.into_iter().map(|(this, element, icon, label, more)| {
            let picked = this == chat;
            let pick = pick.clone();
            h_flex()
                .id(element)
                .h(px(22.))
                .w(px(28.))
                .justify_center()
                .rounded(px(5.))
                .text_color(if picked { fg } else { muted })
                .when(picked, |el| el.bg(on_bg).when(!dark, |el| el.shadow_xs()))
                .when(!picked, |el| {
                    el.cursor_pointer().hover(|s| s.text_color(fg))
                })
                .child(ui::icon(icon))
                .tooltip(move |window, cx| match more {
                    Some(more) => ui::two_line_tip(label.into(), more.into(), window, cx),
                    None => ui::tip(label, window, cx),
                })
                .on_click(move |_, window, cx| {
                    if !picked {
                        pick(this, window, cx);
                    }
                })
        }))
        .into_any_element()
}
