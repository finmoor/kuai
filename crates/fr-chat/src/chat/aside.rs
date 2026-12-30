//! 旁问（`/btw`）：答案在输入框上方的一张卡片里（[`fr_core::agent::Asides`]）。原型
//! `docs/design/btw/`。主对话等确认时收成一行，点开看。

use fr_core::agent::{AsideAct, AsideAsk};
use fr_core::i18n::tr;
use fr_front::chat::AsideBox;
use fr_ui::ui::Faces as _;
use fr_ui::{fonts, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::ChatView;

/// 「1/3」：看的是哪一条、开没开着，都只在这个窗口里
#[derive(Default)]
pub(super) struct Card {
    /// 翻到哪一条、那时最新的是哪一条：又问了一条就回到最新的
    at: Option<(String, String)>,
    /// 主对话的这个确认开着时，点开了收着的卡片
    over: String,
}

impl ChatView {
    /// 输入框里写的是旁问（`/btw …`）：不当成一句话发。不是的、带着附件的返回 false。
    pub(super) fn ask_aside(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let asked = fr_front::chat::aside_of(&self.state, text)
            .filter(|_| self.drafts.read(cx).0.is_empty());
        let Some(asked) = asked else {
            return false;
        };
        (self.input).update(cx, |input, cx| input.set_value("", window, cx));
        self.menu.hide();
        self.notice = None;
        self.aside = Card::default();
        self.aside_act(AsideAct::Ask, asked, text.to_string(), window, cx);
        true
    }

    /// `back`：没做成时放回输入框的字。
    fn aside_act(
        &mut self,
        act: AsideAct,
        text: String,
        back: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        log::info!("Chat: side question, {act:?}");
        let id = self.id.term.clone();
        let call = self.conn.agent_aside(&AsideAsk { id, act, text });
        cx.spawn_in(window, async move |this, cx| {
            let Err(err) = call.await else { return };
            this.update_in(cx, |this, window, cx| {
                let empty = this.input.read(cx).value().is_empty();
                if empty && !back.is_empty() {
                    (this.input).update(cx, |input, cx| input.set_value(back, window, cx));
                }
                this.failed(format!("{err:#}"), &err);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_aside(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let AsideBox { word, rows, fork } = fr_front::chat::aside_box(&self.state)?;
        let last = rows.len().checked_sub(1)?;
        let newest = rows[last].id.clone();
        let turned = (self.aside.at.as_ref()).filter(|(_, then)| *then == newest);
        let at = turned
            .and_then(|(id, _)| rows.iter().position(|row| row.id == *id))
            .unwrap_or(last);
        let row = rows[at].clone();
        let asking = (self.current_ask()).map_or(String::new(), |ask| ask.id.clone());
        let tucked = !asking.is_empty() && self.aside.over != asking;

        let theme = cx.theme();
        let (muted, border, accent) = (theme.muted_foreground, theme.border, theme.link);
        let icon = |id: &'static str, name: IconName, tip: &'static str| {
            Button::new(id)
                .ghost()
                .small()
                .icon(ui::icon_small(name))
                .tooltip(tip)
        };
        let head = h_flex()
            .id("chat-aside-head")
            .test_support()
            .w_full()
            .gap(px(8.))
            .h(px(if tucked { 36. } else { 40. }))
            .pl(px(14.))
            .pr(px(6.))
            .text_size(fonts::chat_px(13.5))
            .child(
                div()
                    .flex_none()
                    .font_family(fonts::mono())
                    .text_size(fonts::chat_px(12.5))
                    .text_color(accent)
                    .child(word.clone()),
            )
            .child(
                ui::clipped("chat-aside-ask", row.ask.clone())
                    .flex_1()
                    .when(!tucked, |el| el.font_weight(FontWeight::SEMIBOLD)),
            );
        let shell = v_flex()
            .id("chat-aside")
            .test_support()
            .flex_none()
            .w_full()
            .mb(px(8.))
            .rounded(px(14.))
            .overflow_hidden()
            .card_face(cx);
        if tucked {
            let head = (head.cursor_pointer())
                .child(
                    Icon::new(IconName::ChevronUp)
                        .size(px(14.))
                        .text_color(muted),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.aside.over = asking.clone();
                    cx.notify();
                }));
            return Some(shell.child(head).into_any_element());
        }

        let turn = |to: Option<usize>| to.and_then(|to| rows.get(to)).map(|row| row.id.clone());
        let page = |id: &'static str, name, tip, to: Option<String>, cx: &mut Context<Self>| {
            let newest = newest.clone();
            icon(id, name, tip)
                .disabled(to.is_none())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.aside.at = to.clone().map(|to| (to, newest.clone()));
                    cx.notify();
                }))
        };
        let pages = (rows.len() > 1).then(|| {
            h_flex()
                .flex_none()
                .text_size(fonts::chat_px(12.5))
                .text_color(muted)
                .child(page(
                    "chat-aside-prev",
                    IconName::ChevronLeft,
                    tr("上一条"),
                    turn(at.checked_sub(1)),
                    cx,
                ))
                .child(format!("{}/{}", at + 1, rows.len()))
                .child(page(
                    "chat-aside-next",
                    IconName::ChevronRight,
                    tr("下一条"),
                    turn(Some(at + 1)),
                    cx,
                ))
        });
        let head =
            head.children(pages)
                .child(
                    icon("chat-aside-close", IconName::X, tr("关闭")).on_click(cx.listener(
                        |this, _, window, cx| {
                            this.aside = Card::default();
                            let none = String::new;
                            this.aside_act(AsideAct::Close, none(), none(), window, cx);
                        },
                    )),
                );
        let line = || {
            h_flex()
                .gap(px(9.))
                .px(px(14.))
                .pb(px(13.))
                .text_size(fonts::chat_px(13.))
                .text_color(muted)
        };
        let body = if row.busy {
            line()
                .child(fr_ui::marks::sticks(15.))
                .child(tr("正在回答"))
                .into_any_element()
        } else if !row.error.is_empty() {
            line()
                .items_start()
                .child(ui::icon_small(IconName::CircleAlert))
                .child(div().flex_1().min_w_0().child(row.error.clone()))
                .into_any_element()
        } else {
            let key = format!("aside-{}", row.id);
            div()
                .id(SharedString::from(format!("chat-aside-answer-{}", row.id)))
                .test_support()
                .max_h(px(340.))
                .overflow_y_scroll()
                .pl(px(14.))
                .pr(px(16.))
                .pt(px(2.))
                .pb(px(12.))
                .child(self.markdown(&key, row.md.clone(), cx))
                .into_any_element()
        };
        let foot = (!row.busy).then(|| {
            let answer = row.md.clone();
            let more = format!("{word} ");
            h_flex()
                .w_full()
                .gap(px(4.))
                .px(px(8.))
                .py(px(6.))
                .border_t_1()
                .border_color(border)
                .child(
                    Button::new("chat-aside-more")
                        .ghost()
                        .small()
                        .label(tr("追问"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            (this.input).update(cx, |input, cx| {
                                input.set_value(more.clone(), window, cx);
                                let end = more.len();
                                input.set_selected_range(end..end, cx);
                                input.focus(window, cx);
                            });
                        })),
                )
                .when(fork && at == last && !answer.is_empty(), |el| {
                    el.child(
                        Button::new("chat-aside-fork")
                            .ghost()
                            .small()
                            .label(tr("交给子任务"))
                            .tooltip(tr("由子任务继续，可使用工具"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                let none = String::new;
                                this.aside_act(AsideAct::Fork, none(), none(), window, cx);
                            })),
                    )
                })
                .child(div().flex_1())
                .when(!answer.is_empty(), |el| {
                    el.child(
                        icon("chat-aside-copy", IconName::Copy, tr("复制")).on_click(cx.listener(
                            move |_, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(answer.clone()));
                            },
                        )),
                    )
                })
        });
        Some(
            shell
                .child(head)
                .child(body)
                .children(foot)
                .into_any_element(),
        )
    }
}
