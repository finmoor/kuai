//! 对话里答不了的框：卡片里放终端的那一块画面（[`fr_core::agent::Glimpse`]），点了能直接打字、粘贴，键照样写进
//! 终端。底下的按键在 [`super::composer`]。

use std::ops::Range;

use fr_front::mods::ModTree;
use fr_ui::fonts;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::ChatView;

/// 画面最高
const HIGH: f32 = 236.;

pub(super) struct Pad {
    chat: WeakEntity<ChatView>,
    pub(super) focus: FocusHandle,
    pub(super) tree: ModTree,
    /// 输入法正在组的字
    marked: Option<String>,
}

impl Pad {
    pub(super) fn new(chat: WeakEntity<ChatView>, tree: ModTree, cx: &mut Context<Self>) -> Pad {
        Pad {
            chat,
            focus: cx.focus_handle(),
            tree,
            marked: None,
        }
    }

    fn write(&self, keys: Vec<String>, text: String, cx: &mut Context<Self>) {
        self.chat
            .update(cx, |chat, cx| chat.touch(keys, text, cx))
            .ok();
    }

    /// 不写字的键；写字的走输入法那一路。
    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        let with = &stroke.modifiers;
        if with.secondary(cx) && !with.alt && !with.shift && stroke.key == "v" {
            let text = cx.read_from_clipboard().and_then(|item| item.text());
            if let Some(text) = text.filter(|text| !text.is_empty()) {
                self.write(Vec::new(), text, cx);
            }
            return cx.stop_propagation();
        }
        if with.control || with.alt || with.platform || self.marked.is_some() {
            return;
        }
        let key = match stroke.key.as_str() {
            "tab" if with.shift => "shift+tab",
            key @ ("up" | "down" | "left" | "right" | "enter" | "escape" | "tab" | "space"
            | "backspace" | "delete" | "home" | "end" | "pageup" | "pagedown") => key,
            _ => return,
        };
        self.write(vec![key.to_string()], String::new(), cx);
        cx.stop_propagation();
    }
}

impl Render for Pad {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let on = self.focus.is_focused(window);
        let (line, focused) = (theme.border, theme.primary);
        let (focus, pad) = (self.focus.clone(), cx.entity());
        div()
            .id("chat-pad")
            .test_support()
            .aria_label(fr_core::i18n::tr("终端画面"))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.focus.focus(window, cx);
                    cx.stop_propagation();
                }),
            )
            .relative()
            .w_full()
            .max_h(fonts::chat_px(HIGH))
            .overflow_scroll()
            .rounded(px(10.))
            .border_1()
            .border_color(if on { focused } else { line })
            .bg(theme.background)
            .cursor_text()
            .px(px(14.))
            .py(px(11.))
            .child(super::mods::screen(&self.tree, cx))
            .children(self.marked.clone().map(|text| {
                div()
                    .text_size(fonts::chat_px(12.5))
                    .underline()
                    .child(text)
            }))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        let input = ElementInputHandler::new(bounds, pad.clone());
                        window.handle_input(&focus, input, cx);
                    },
                )
                .absolute()
                .size_full(),
            )
    }
}

impl EntityInputHandler for Pad {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (self.marked.as_ref()).map(|marked| 0..marked.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = None;
        // 一个字是按键，几个字是输入法上屏的
        match text.chars().count() {
            0 => {}
            1 if text == " " => self.write(vec!["space".into()], String::new(), cx),
            1 => self.write(vec![text.to_string()], String::new(), cx),
            _ => self.write(Vec::new(), text.to_string(), cx),
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        new_text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = (!new_text.is_empty()).then(|| new_text.to_string());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(Bounds::new(bounds.bottom_left(), size(px(1.), px(1.))))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}
