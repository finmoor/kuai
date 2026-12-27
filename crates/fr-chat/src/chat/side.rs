//! 子会话：输入框上面列着派出去、还在跑的几个（[`fr_core::agent::Info::subs`]），点进去看它自己的那个对话，
//! 边做边更新，只看；做完的从起它的那一步点进去。看着时整页换成它，左上角「返回」（Esc 也是）。

use fr_core::i18n::tr;
use fr_core::tf;
use fr_front::chat::SubRow;
use fr_ui::ui::Faces as _;
use fr_ui::{fonts, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::render::COLUMN;
use super::{ChatEvent, ChatView, Source};

/// 先列几个，多的点开再列
const FIRST: usize = 3;
/// 「还有几个」点开没有，记在 [`ChatView::toggled`] 里
const REST: &str = "~subs";

/// 正看着的子会话。
pub(super) struct Side {
    pub view: Entity<ChatView>,
    name: SharedString,
    title: SharedString,
    _events: Subscription,
}

impl ChatView {
    /// 看的是还能变的子会话：没有输入框，别的和开着的会话一样。
    pub(super) fn follows(&self) -> bool {
        !self.sub.is_empty() && self.transcript.is_none()
    }

    /// 打开子会话 `sub`。
    pub(super) fn open_sub(
        &mut self,
        sub: String,
        name: impl Into<SharedString>,
        title: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let source = match (self.transcript, &self.talk) {
            (Some(agent), Some(talk)) => Source::Talk(agent, talk.clone()),
            (Some(agent), None) => Source::Term(agent),
            (None, _) => Source::Session { archived: true },
        };
        let (conn, id, entry) = (self.conn.clone(), self.id.clone(), self.entry.clone());
        let view = cx.new(|cx| Self::build(conn, id, entry, source, sub, window, cx));
        let events = cx.subscribe(&view, |_, _, event: &ChatEvent, cx| cx.emit(event.clone()));
        window.focus(&view.read(cx).focus.clone(), cx);
        self.side = Some(Side {
            view,
            name: name.into(),
            title: title.into(),
            _events: events,
        });
        cx.notify();
    }

    /// 回到主会话。没在看子会话的是 false。
    pub(super) fn close_sub(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.side.take().is_none() {
            return false;
        }
        match self.archived {
            true => self.focus.focus(window, cx),
            false => self.focus_input(window, cx),
        }
        cx.notify();
        true
    }

    /// 正看着子会话时的整页。
    pub(super) fn render_side(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let side = self.side.as_ref()?;
        let muted = cx.theme().muted_foreground;
        let back = Button::new("chat-side-back")
            .ghost()
            .small()
            .icon(ui::icon(IconName::ArrowLeft))
            .label(tr("返回"))
            .on_click(cx.listener(|this, _, window, cx| {
                this.close_sub(window, cx);
            }));
        let head = h_flex()
            .w_full()
            .max_w(px(COLUMN))
            .h(px(40.))
            .gap(px(8.))
            .ml(px(-8.))
            .text_size(fonts::chat_px(13.5))
            .child(back)
            .child(
                ui::clipped("chat-side-name", side.name.clone())
                    .flex_shrink(1.)
                    .test_support(),
            )
            .child(
                ui::clipped("chat-side-title", side.title.clone())
                    .flex_1()
                    .text_color(muted),
            );
        Some(
            v_flex()
                .id("chat-side")
                .size_full()
                .bg(cx.theme().background)
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" && this.close_sub(window, cx) {
                        cx.stop_propagation();
                    }
                }))
                .child(
                    div()
                        .flex_none()
                        .w_full()
                        .flex()
                        .justify_center()
                        .px(px(24.))
                        .child(head),
                )
                .child(div().flex_1().min_h_0().child(side.view.clone()))
                .into_any_element(),
        )
    }

    /// 输入框上面列着的几个还在跑的子会话。
    pub(super) fn render_subs(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let rows = fr_front::chat::sub_rows(&self.state, self.host_now());
        if rows.is_empty() {
            return None;
        }
        let all = rows.len() <= FIRST + 1 || self.is_open(REST, false);
        let first = if all { rows.len() } else { FIRST };
        let rest = rows.len() - first;
        let theme = cx.theme();
        let (muted, hover) = (theme.muted_foreground, theme.list_hover);
        let line = |id: ElementId| {
            h_flex()
                .id(id)
                .test_support()
                .h(px(30.))
                .px(px(10.))
                .gap(px(10.))
                .rounded(px(9.))
                .text_size(fonts::chat_px(13.))
                .cursor_pointer()
                .hover(|s| s.bg(hover))
        };
        let shown: Vec<AnyElement> = (rows.into_iter().take(first).enumerate())
            .map(|(at, row)| {
                let SubRow {
                    id,
                    name,
                    title,
                    note,
                } = row;
                line(("chat-sub", at).into())
                    .aria_label(name.clone())
                    .child(fr_ui::marks::sticks(15.))
                    .child(match title.is_empty() {
                        true => ui::clipped(("chat-sub-name", at), name.clone()).flex_1(),
                        false => ui::clipped(("chat-sub-name", at), name.clone()).flex_shrink(1.),
                    })
                    .when(!title.is_empty(), |el| {
                        el.child(
                            ui::clipped(("chat-sub-title", at), title.clone())
                                .flex_1()
                                .text_color(muted),
                        )
                    })
                    .child(
                        div()
                            .flex_none()
                            .text_size(fonts::chat_px(12.))
                            .text_color(muted)
                            .child(note),
                    )
                    .child(
                        Icon::new(IconName::ChevronRight)
                            .size(px(13.))
                            .flex_none()
                            .text_color(muted),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_sub(id.clone(), name.clone(), title.clone(), window, cx)
                    }))
                    .into_any_element()
            })
            .collect();
        let more = (rest > 0).then(|| {
            line("chat-sub-rest".into())
                .text_color(muted)
                .child(tf!("其余 {n} 个子任务", n = rest.to_string()))
                .on_click(cx.listener(|this, _, _, cx| this.toggle(REST, cx)))
        });
        Some(
            v_flex()
                .flex_none()
                .w_full()
                .mb(px(8.))
                .p(px(5.))
                .rounded(px(14.))
                .card_face(cx)
                .children(shown)
                .children(more)
                .into_any_element(),
        )
    }
}
