//! 对话页的输入框：一张圆角卡片，底下左边是「+」、模型、模式、上下文，右边是圆形的发送键（干活时换成
//! 停止）。
//!
//! - 程序要确认、提问时，上面多一张卡片，按钮在卡片里：「允许」「拒绝」，「此会话中不再询问」这样的靠左；
//!   输入框里写上原因再发送就是拒绝。让人选一样的（登录、打开链接、程序的菜单）按钮写选项自己的说法，
//!   输入框照常发消息；选项多的、带说明的一行一项，思考深度几档排成一行，点一下就答。只能在终端里操作
//!   的给「切换到终端」。提问的选「其他」用输入框里的字。
//! - `/` 命令、`$` 技能、`@` 文件：打字时在卡片上方弹出，上下键选、回车或 Tab 换进去。
//! - 额度用了 75% 以上时卡片上方一条提示；用完了（100%）带「转交」（[`super::handoff`]）。

use std::rc::Rc;

use fr_core::agent::{AskKind, Body, Choice, ChoiceKind, Model, Set};
use fr_core::agent_view::{PickShape, dismisses, pick_label, pick_shape};
use fr_core::i18n::{tr, trc};
use fr_core::tf;
use fr_ui::ui::Faces as _;
use fr_ui::{fonts, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Enter as InputEnter, Textarea};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::model;
use super::model::choice_label;
use super::picker::{self, Trigger};
use super::render::{COLUMN, diff_view, sheet};
use super::{ChatView, attach};

/// 确认框里要做的事（命令、对比）最高这么高，再多在框里滚
const ASK_WHAT_HIGH: f32 = 220.;
/// 提问的题目和选项最高这么高（ACP 程序的表单可能有好几栏），再多在框里滚
const ASK_QUESTIONS_HIGH: f32 = 360.;
/// 额度用到这么多（百分比）时在输入框上方提示
pub(super) const USAGE_WARN: u8 = 75;

/// 弹层里点了一项以后对对话页做的事。
type Pick = Rc<dyn Fn(&mut ChatView, &mut Window, &mut Context<ChatView>)>;

impl ChatView {
    /// 输入框的占位字跟着状态换：等确认、等回答、干活、休眠、闲着。
    pub(super) fn sync_placeholder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 框关了，在画面里打字的回到输入框
        let shown = self.current_ask().is_some_and(|ask| ask.screen.is_some());
        if !shown && let Some((_, pad)) = self.pad.take() {
            if pad.read(cx).focus.is_focused(window) {
                self.input.update(cx, |input, cx| input.focus(window, cx));
            }
        }
        // 没停下来等的，不用自己写的：输入框照常发消息
        let ask = (self.current_ask())
            .filter(|ask| !ask.later || self.answers_typed(ask))
            .map(|ask| &ask.kind);
        let text: SharedString = match ask {
            Some(AskKind::Approve { custom: false, .. } | AskKind::Plan { .. }) => {
                tr("输入原因并发送，即拒绝").into()
            }
            Some(AskKind::Question { questions })
                if (questions.iter())
                    .filter(|question| question.options.is_empty())
                    .count()
                    > 1 =>
            {
                tr("每行写一个答案，按问题顺序").into()
            }
            Some(AskKind::Question { .. }) => tr("补充说明或输入答案").into(),
            _ if !self.sub.is_empty() => tr("给子任务发消息 · @ 文件").into(),
            _ if self.running() => match self.state.caps.steer {
                true => tr("输入消息，加入这一轮").into(),
                false => tr("输入消息，排队发送").into(),
            },
            _ => {
                let skills = self.state.caps.commands.iter().any(|command| command.skill);
                match skills {
                    true => tr("输入消息 · @ 文件 · $ 技能 · / 命令").into(),
                    false => tr("输入消息 · @ 文件 · / 命令").into(),
                }
            }
        };
        if self.placeholder.as_ref() != Some(&text) {
            self.placeholder = Some(text.clone());
            self.input
                .update(cx, |input, cx| input.set_placeholder(text, window, cx));
        }
    }

    // ---------- 模型、思考深度、模式 ----------

    /// 现在的模型（能力里列着的）。
    fn current_model(&self) -> Option<&Model> {
        let caps = &self.state.caps;
        match self.state.info.model.is_empty() {
            false => caps.model(&self.state.info.model),
            true => caps.models.iter().find(|model| model.default),
        }
    }

    /// 模型按钮上写的名字。
    fn model_name(&self) -> String {
        if let Some(model) = self.current_model() {
            return model.label().to_string();
        }
        match self.state.info.model.is_empty() {
            false => model::model_label(&self.state.info.model),
            true => tr("默认模型").to_string(),
        }
    }

    /// 现在的思考深度：选过的；没选过是空的（「默认」）。
    fn current_effort(&self) -> String {
        // 空的是程序自己的设置（「默认」）：模型列表里的默认档位不一定是用户在程序里设的
        self.state.info.effort.clone()
    }

    /// 现在的速度档（模型有速度档时）：会话里记的（启动时程序报的实际那档，之后选的）；这个模型
    /// 没有那档是标准（程序会去掉它）。
    fn current_tier(&self) -> Option<String> {
        let model = self
            .current_model()
            .filter(|model| !model.tiers.is_empty())?;
        let tier = &self.state.info.tier;
        // 会话没报：按程序设置里的算
        let fallback = match tier.is_empty() {
            true => self.state.caps.tier.as_str(),
            false => "",
        };
        Some(picker::tier_in(model, tier, fallback))
    }

    /// 现在的权限模式；空的是还不知道是哪种（手动运行的 Codex 说第一句话以前）。
    fn current_mode(&self) -> String {
        self.state.info.mode.clone()
    }

    /// 这个程序能切的模式（认得的那几种，按固定的先后）。
    fn modes(&self) -> Vec<&'static picker::ModeInfo> {
        picker::modes_in(&self.state.caps)
    }

    // ---------- 输入框 ----------

    pub(super) fn render_composer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, warning, primary, primary_hover, on_primary) = (
            theme.muted_foreground,
            theme.warning,
            theme.primary,
            theme.primary_hover,
            theme.primary_foreground,
        );
        let tones = ui::tones(cx);
        let ended = self.ended.is_some();
        let has = self.has_draft(cx);
        let ask = self.current_ask().cloned();
        // 没停下来等的提问：停下、换模型这些照常
        let waits = ask.as_ref().is_some_and(|ask| !ask.later);
        let busy = self.running() && !waits && !ended;
        let focused = self.input.focus_handle(cx).is_focused(window);
        let view = cx.entity().downgrade();
        let drafts = {
            let view = view.clone();
            let list = self.drafts.read(cx).0.clone();
            attach::strip(
                "chat-draft",
                &list,
                {
                    let view = view.clone();
                    move |at, _, cx| {
                        view.update(cx, |this, cx| this.remove_draft(at, cx)).ok();
                    }
                },
                move |image, _, cx| {
                    view.update(cx, |this, cx| this.show_image(image, cx)).ok();
                },
                cx,
            )
        };
        let field = Textarea::new(&self.input)
            .appearance(false)
            .bordered(false)
            .w_full()
            .p_0()
            .text_size(fonts::chat_px(14.5))
            .on_paste({
                let view = view.clone();
                move |item, _, cx| {
                    view.update(cx, |this, cx| this.paste(item, cx))
                        .unwrap_or(false)
                }
            });
        let card = ask.as_ref().map(|ask| {
            let body = self.render_ask(ask, cx);
            let (left, right) = self.ask_buttons(ask, cx);
            // 能滚的那一块缩小，按钮留在卡片里
            v_flex()
                .id("chat-ask")
                .test_support()
                .w_full()
                .min_h_0()
                .mb(px(8.))
                .px(px(16.))
                .pt(px(15.))
                .pb(px(13.))
                .rounded(px(16.))
                .wait_face(cx)
                .child(body)
                .when(!left.is_empty() || !right.is_empty(), |card| {
                    card.child(
                        h_flex()
                            .flex_none()
                            .flex_wrap()
                            .justify_end()
                            .gap(px(7.))
                            .mt(px(12.))
                            .children(left)
                            .child(div().flex_1())
                            .children(right),
                    )
                })
        });
        // 填进来的批注（`notes.rs`）：发出去以后删掉
        let noted = self.noted(cx).map(|n| {
            h_flex()
                .id("chat-noted")
                .flex_none()
                .gap(px(4.))
                .ml(px(4.))
                .text_size(fonts::chat_px(12.))
                .text_color(muted)
                .child(Icon::new(IconName::MessageSquareText).size(px(13.)))
                .child(tf!("来自 {n} 条批注", n))
                .tooltip(|window, cx| ui::tip(tr("发送后删除这些批注"), window, cx))
        });
        let stop = busy && !has && self.stops();
        let stranded = self.stranded(cx) && ask.is_none();
        let can_send = has && !self.sending(cx) && !ended && !stranded;
        let round = |id: &'static str, on: bool| {
            div()
                .id(id)
                .test_support()
                .size(px(30.))
                .flex_none()
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(if on { primary } else { tones.send })
                .text_color(if on { on_primary } else { tones.dim })
                .when(on, |el| el.cursor_pointer().hover(|s| s.bg(primary_hover)))
        };
        let send = match stop {
            true => round("chat-stop", true)
                .child(div().size(px(10.)).rounded(px(2.)).bg(on_primary))
                .tooltip(|window, cx| ui::tip(tr("停止"), window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
            false => round("chat-send", can_send)
                .child(Icon::new(IconName::ArrowUp).size(px(17.)))
                .tooltip(move |window, cx| {
                    ui::tip(
                        match busy {
                            true => tr("发送（Enter），加入这一轮"),
                            false => tr("发送（Enter）"),
                        },
                        window,
                        cx,
                    )
                })
                .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
        };
        // 有确认、提问开着时程序换不了模型和模式：只写着
        let off = waits;
        let carded = ask.is_some();
        let tucked = self.render_tucked(cx);
        let swap = (self.notice.is_some() && self.notice_swap)
            .then(|| self.swap_button("chat-notice-swap", cx));
        let failed = self.notice.is_some();
        let over = || stranded.then(|| tr("子任务已结束").into());
        let notice = self.notice.clone().or_else(over).map(|text| {
            h_flex()
                .flex_none()
                .gap(px(6.))
                .pb(px(6.))
                .text_size(fonts::chat_px(12.5))
                .text_color(warning)
                .child(ui::icon_small(IconName::CircleAlert))
                .child(div().flex_1().min_w_0().child(text))
                .children(swap)
                .children(failed.then(|| {
                    Button::new("chat-notice-close")
                        .ghost()
                        .xsmall()
                        .icon(ui::icon_small(IconName::X))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.notice = None;
                            cx.notify();
                        }))
                }))
        });
        let usage = self.usage_banner(cx);
        let subs = self.render_subs(cx);
        let aside = self.render_aside(cx);
        let menu = super::menu::render(self, super::menu::Side::Above, cx);
        // 程序的 mod 画的；要答的事开着时让位
        let band = (!off).then(|| fr_front::mods::ModTree::of(&self.state.info.band));
        let band = band.and_then(|tree| super::mods::band(&tree, cx));
        let foot = h_flex()
            .flex_none()
            .gap(px(1.))
            .px(px(8.))
            .pt(px(2.))
            .pb(px(8.))
            .child(super::menu::add_button(
                "chat-attach",
                self,
                Self::pick_files,
                cx,
            ))
            // 子任务的对话里没有：换的都是主对话的
            .when(self.sub.is_empty(), |el| {
                el.child(self.model_trigger(off, cx))
            })
            .children(self.mode_chip(off, cx))
            .children(noted)
            .child(div().flex_1())
            .children(self.context_chip(cx))
            .child(div().w(px(6.)).flex_none())
            .child(send);
        // 地方矮的时候（小窗口、并排的一格）卡片里能滚的那一块缩小，输入框和按钮留在里面：从这里到那一块，
        // 一层层都允许比内容矮
        v_flex()
            .w_full()
            .items_center()
            .when(!carded, |el| el.flex_none())
            .when(carded, |el| el.min_h_0())
            .px(px(24.))
            .pt(px(4.))
            .pb(px(14.))
            .child(
                v_flex()
                    .relative()
                    .w_full()
                    .min_h_0()
                    .max_w(px(COLUMN))
                    .child(fr_ui::plugin_work::floor())
                    .children(subs)
                    .children(usage)
                    .children(notice)
                    .children(tucked)
                    .children(aside)
                    .children(card)
                    .children(band)
                    .child(
                        v_flex()
                            .relative()
                            .flex_none()
                            .w_full()
                            .rounded(px(18.))
                            // 边画在里面
                            .p(px(1.))
                            .map(|el| match focused {
                                true => el.field_face_on(cx),
                                false => el.field_face(cx),
                            })
                            .children(menu)
                            .child(
                                v_flex()
                                    .w_full()
                                    .px(px(16.))
                                    .pt(px(12.))
                                    .pb(px(6.))
                                    .children(drafts)
                                    .child(field),
                            )
                            .child(foot),
                    ),
            )
            .into_any_element()
    }

    /// 「更换提供方」：到「AI 程序」页改「画面和操作」由谁做。
    pub(super) fn swap_button(&self, id: &'static str, cx: &mut Context<Self>) -> Button {
        let program = self.state.info.agent.id.to_string();
        Button::new(id)
            .ghost()
            .xsmall()
            .label(tr("更换提供方"))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(super::ChatEvent::SwapProvider {
                    program: program.clone(),
                })
            }))
    }

    /// 额度用了 75% 以上：输入框上方一条（第六版 `.ub`），点「详情」看各个时段；用完了的带「转交」。
    fn usage_banner(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let limits = self.state.info.limits.clone();
        let clocks = fr_ui::clock::of(&self.id.machine, cx);
        let hot = limits
            .iter()
            .filter(|limit| limit.used >= USAGE_WARN)
            .max_by_key(|limit| limit.used)?
            .clone();
        let theme = cx.theme();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        let hue = fr_ui::marks::used_color(hot.used, muted, cx);
        let mut text = tf!(
            "{window}额度已用 {n}%",
            window = limit_label(&hot.name),
            n = hot.used.to_string()
        );
        if let Some(at) = hot.resets {
            text.push_str(" · ");
            text.push_str(&reset_label(at));
        }
        let bar = |used: u8, color: Hsla, track: Hsla| {
            div()
                .w(px(64.))
                .h(px(4.))
                .flex_none()
                .rounded_full()
                .bg(track)
                .child(
                    div()
                        .h_full()
                        .rounded_full()
                        .bg(color)
                        .w(relative(f32::from(used.min(100)) / 100.)),
                )
        };
        let track = theme.border;
        let details = Popover::new("chat-usage")
            .anchor(Anchor::BottomLeft)
            .trigger(Trigger::new(
                "chat-usage-more",
                div().text_color(fg).child(tr("详情")).into_any_element(),
            ))
            .content(move |_, _, cx| {
                let theme = cx.theme();
                let (muted, warning, primary, track) = (
                    theme.muted_foreground,
                    ui::tones(cx).wait_dot,
                    theme.primary,
                    theme.border,
                );
                v_flex()
                    .w(px(300.))
                    .gap(px(8.))
                    .p(px(4.))
                    .child(
                        div()
                            .text_size(fonts::chat_px(13.))
                            .text_color(muted)
                            .child(tr("额度")),
                    )
                    .children(limits.iter().map(|limit| {
                        let color = match limit.used >= USAGE_WARN {
                            true => warning,
                            false => primary,
                        };
                        v_flex()
                            .gap(px(4.))
                            .child(
                                h_flex()
                                    .gap(px(8.))
                                    .text_size(fonts::chat_px(13.))
                                    .child(div().flex_1().child(limit_label(&limit.name)))
                                    .child(format!("{}%", limit.used)),
                            )
                            .child(
                                div().w_full().h(px(4.)).rounded_full().bg(track).child(
                                    div()
                                        .h_full()
                                        .rounded_full()
                                        .bg(color)
                                        .w(relative(f32::from(limit.used.min(100)) / 100.)),
                                ),
                            )
                            .children(limit.resets.map(|at| {
                                let host = clocks.host_said(at as i64);
                                fr_ui::clock::cell(
                                    ("chat-limit-at", at as usize),
                                    reset_label(at),
                                    host,
                                )
                                .text_size(fonts::chat_px(12.))
                                .text_color(muted)
                            }))
                    }))
            });
        let handoff =
            (hot.used >= 100 && !self.archived && self.conn.can(fr_core::protocol::CAP_HANDOFF))
                .then(|| {
                    let choices = super::handoff::choices(&self.id.machine, cx);
                    let view = cx.entity().downgrade();
                    let pick: super::handoff::Pick = Rc::new(move |preset, _, cx| {
                        view.update(cx, |_, cx| cx.emit(super::ChatEvent::HandOff { preset }))
                            .ok();
                    });
                    Button::new("chat-usage-handoff")
                        .ghost()
                        .xsmall()
                        .icon(ui::icon(IconName::ArrowLeftRight))
                        .label(tr("转交"))
                        .dropdown_caret(true)
                        .dropdown_menu(move |menu, _, cx| {
                            super::handoff::menu(menu, &choices, pick.clone(), cx)
                        })
                });
        Some(
            h_flex()
                .flex_none()
                .gap(px(10.))
                .px(px(14.))
                .pb(px(8.))
                .text_size(fonts::chat_px(12.5))
                .text_color(muted)
                .child(bar(hot.used, hue, track))
                .child(div().flex_1().min_w_0().truncate().child(text))
                .children(handoff)
                .child(details)
                .into_any_element(),
        )
    }

    /// 模型按钮旁边的模式按钮，点开换模式。`off`：现在换不了，只写着。
    fn mode_chip(&mut self, off: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let mode = self.current_mode();
        if self.modes().len() < 2 {
            return None;
        }
        if off {
            let shown = picker::mode_trigger("chat-mode", &mode, tr("权限模式"));
            return Some(shown.off().into_any_element());
        }
        let view = cx.entity().downgrade();
        Some(
            Popover::new("chat-mode-pick")
                .anchor(Anchor::BottomLeft)
                .p_0()
                .trigger(picker::mode_trigger("chat-mode", &mode, tr("权限模式")))
                .content(move |_, _, cx| {
                    let Some(this) = view.upgrade() else {
                        return div().into_any_element();
                    };
                    let modes = this.read(cx).modes();
                    let mode = this.read(cx).current_mode();
                    let agent = this.read(cx).state.info.agent;
                    let view = view.clone();
                    let on_pick = Rc::new(move |id: &'static str, cx: &mut App| {
                        view.update(cx, |this, cx| {
                            let set = Set {
                                mode: Some(id.to_string()),
                                ..Default::default()
                            };
                            this.set(set, cx);
                            cx.notify();
                        })
                        .ok();
                    });
                    div()
                        .w(px(300.))
                        .p(px(5.))
                        .child(picker::modes_section(
                            "chat", agent, &mode, &modes, on_pick, cx,
                        ))
                        .into_any_element()
                })
                .into_any_element(),
        )
    }

    /// 模型和思考深度的按钮：「Opus 5.5 · 高」，不是标准速度时后面一个闪电。点开是 [`model_picker`]。
    /// `off`：现在换不了，只写着。
    fn model_trigger(&mut self, off: bool, cx: &mut Context<Self>) -> AnyElement {
        let effort = self.current_effort();
        let efforts = self
            .current_model()
            .is_some_and(|model| !model.efforts.is_empty());
        let tier = self.current_tier().unwrap_or_default();
        let name = match efforts && !effort.is_empty() {
            true => format!("{} · {}", self.model_name(), picker::effort_label(&effort)),
            false => self.model_name(),
        };
        let content = h_flex()
            .min_w_0()
            .gap(px(6.))
            .child(picker::agent_icon(self.state.info.agent, 14., cx))
            .child(div().min_w_0().truncate().child(name))
            .children(picker::tier_mark(&tier, cx));
        let trigger = Trigger::new("chat-model", content.into_any_element()).muted();
        if off || (self.state.caps.models.is_empty() && self.state.caps.modes.is_empty()) {
            return trigger.off().into_any_element();
        }
        let view = cx.entity().downgrade();
        // 模型多时有搜索框：打开就能打字，关上时清空
        let search = self.state.caps.models.len() > picker::SEARCH_FROM;
        let query = self.model_query.clone();
        Popover::new("chat-model-pick")
            .anchor(Anchor::BottomLeft)
            .p_0()
            .when(search, |popover| {
                popover.track_focus(&self.model_query.focus_handle(cx))
            })
            .on_open_change(move |open, window, cx| {
                if !*open {
                    query.update(cx, |state, cx| state.set_value("", window, cx));
                }
            })
            // 名字太长时省略，不挤后面的
            .trigger_style(StyleRefinement::default().min_w_0())
            .trigger(trigger)
            .content(move |_, window, cx| {
                let popover = cx.entity();
                model_picker(&view, &popover, window, cx)
            })
            .into_any_element()
    }

    // ---------- 确认、提问 ----------

    /// 确认、计划、提问的卡片里按钮上面的部分。
    fn render_ask(&mut self, ask: &fr_core::agent::Ask, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, list_hover) = (theme.muted_foreground, theme.list_hover);
        let waiting = ui::tones(cx).wait_dot;
        // 卡片里的字（标题、说明、计划、题目）里的路径也能点，同回复
        let key = |part: &str| format!("ask-{}-{part}", ask.id);
        // 标题；程序在等的前面一个琥珀色的点
        let head = |waits: bool, text: AnyElement| {
            h_flex()
                .flex_none()
                .items_start()
                .gap(px(9.))
                .text_size(fonts::chat_px(14.))
                .line_height(relative(1.57))
                .font_weight(FontWeight::SEMIBOLD)
                .when(waits, |head| {
                    head.child(
                        div()
                            .flex_none()
                            .mt(px(7.))
                            .size(px(8.))
                            .rounded_full()
                            .bg(waiting),
                    )
                })
                .child(div().flex_1().min_w_0().child(text))
        };
        let shell = v_flex().w_full().min_h_0().gap(px(8.));
        match &ask.kind {
            AskKind::Approve {
                detail,
                choices,
                custom,
                terminal,
                code,
                ..
            } => {
                let title = self.ctx().ask_title(ask);
                let detail = self.ctx().told(ask, detail);
                let bare = *terminal && ask.screen.is_none();
                let detail = fr_core::agent_view::terminal_note(detail, bare);
                let body = self.ctx().wanted(ask).cloned();
                let what: Option<AnyElement> = match &body {
                    Some(Body::Edit { files, .. }) => {
                        let hunks: Vec<fr_core::agent::Hunk> =
                            files.iter().flat_map(|file| file.hunks.clone()).collect();
                        (!hunks.is_empty())
                            .then(|| sheet(cx).child(diff_view(&hunks, cx)).into_any_element())
                    }
                    Some(body) if let Some((text, _)) = model::wanted_text(body) => {
                        Some(self.linked_code(&key("command"), text, cx))
                    }
                    // 从屏幕上读到的全文
                    _ if *code && !detail.is_empty() => {
                        Some(self.linked_code(&key("body"), &detail, cx))
                    }
                    _ => None,
                };
                let detail = match what.is_some() && *code {
                    true => String::new(),
                    false => detail,
                };
                let what = what.map(|what| {
                    div()
                        .id("chat-ask-what")
                        .max_h(px(ASK_WHAT_HIGH))
                        .overflow_y_scroll()
                        .child(what)
                });
                // 人自己打开的面板不是程序在等
                let waits = !custom || fr_front::chat::waited(&self.state).is_some();
                let title = self.plain_text(&key("title"), &title, cx);
                let head = head(waits, title.into_any_element());
                let detail = (!detail.is_empty()).then(|| {
                    self.plain_text(&key("detail"), &detail, cx)
                        .text_size(fonts::chat_px(12.5))
                        .text_color(muted)
                });
                let options = match pick_shape(&ask.kind) {
                    PickShape::Buttons => None,
                    shape => Some(self.pick_options(&ask.id, choices, shape, cx)),
                };
                let shot = self.pad_of(ask, cx);
                let copy = ask.screen.as_deref().map(|shown| {
                    let text = fr_front::chat::ScreenView::of(shown).text;
                    fr_ui::code_copy::button("chat-pad-copy", text)
                });
                shell
                    .child(
                        h_flex()
                            .w_full()
                            .items_start()
                            .child(head.flex_1())
                            .children(copy),
                    )
                    .children(shot)
                    .children(what)
                    .children(detail)
                    .children(options)
                    .into_any_element()
            }
            AskKind::Plan { text, .. } => {
                let plan = self
                    .linked_text(&key("plan"), text, cx)
                    .text_size(fonts::chat_px(14.))
                    .line_height(relative(1.6));
                shell
                    .child(head(true, tr("执行此计划？").into_any_element()))
                    .child(
                        div()
                            .id("chat-ask-plan")
                            .max_h(px(280.))
                            .overflow_y_scroll()
                            .child(plan),
                    )
                    .into_any_element()
            }
            AskKind::Question { questions } => {
                let picks = self.picks.get(&ask.id).cloned().unwrap_or_default();
                let mut body = v_flex().gap(px(2.));
                for (q, question) in questions.iter().enumerate() {
                    let picked = picks.get(q).cloned().unwrap_or_default();
                    let multi = question.multi;
                    let option_row = |id: SharedString, on: bool, label: String, detail: String| {
                        h_flex()
                            .id(id)
                            .w_full()
                            .min_h(px(32.))
                            .px(px(8.))
                            .py(px(5.))
                            .gap(px(10.))
                            .rounded(px(8.))
                            .cursor_pointer()
                            .hover(|s| s.bg(list_hover))
                            .child(picker::mark(on, multi, cx))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(fonts::chat_px(13.5))
                                    .child(div().whitespace_normal().child(label))
                                    .when(!detail.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .whitespace_normal()
                                                .text_size(fonts::chat_px(12.5))
                                                .text_color(muted)
                                                .child(detail),
                                        )
                                    }),
                            )
                    };
                    let mut options = v_flex();
                    for (o, option) in question.options.iter().enumerate() {
                        let label = option.label.clone();
                        let on = picked.contains(&Some(label.clone()));
                        let id = SharedString::from(format!("chat-q-{q}-{o}"));
                        options = options.child(
                            option_row(id, on, label.clone(), option.detail.clone())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.pick_option(q, Some(label.clone()), multi, window, cx)
                                }))
                                .test_support(),
                        );
                    }
                    if question.other && !question.options.is_empty() {
                        let on = picked.contains(&None);
                        let id = SharedString::from(format!("chat-q-{q}-other"));
                        options = options.child(
                            option_row(
                                id,
                                on,
                                tr("其他").into(),
                                tr("用输入框中的文字回答").into(),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.pick_option(q, None, multi, window, cx)
                            }))
                            .test_support(),
                        );
                    }
                    let text = self.plain_text(&key(&format!("q{q}")), &question.text, cx);
                    // 几题的每题上面空开；能选几个的写明
                    let small = match (question.multi, question.header.is_empty()) {
                        (false, true) => String::new(),
                        (false, false) => question.header.clone(),
                        (true, true) => tr("可多选").to_string(),
                        (true, false) => format!("{} · {}", question.header, tr("可多选")),
                    };
                    body = body
                        .child(
                            head(q == 0, text.into_any_element())
                                .when(q > 0, |head| head.mt(px(14.)))
                                .when(!small.is_empty(), |head| {
                                    head.child(
                                        div()
                                            .flex_none()
                                            .text_size(fonts::chat_px(12.5))
                                            .font_weight(FontWeight::NORMAL)
                                            .text_color(muted)
                                            .child(small),
                                    )
                                }),
                        )
                        .when(!question.options.is_empty(), |el| el.child(options));
                }
                // 题多的在框里滚：输入框和按钮留在窗口里
                shell
                    .child(
                        div()
                            .id("chat-ask-questions")
                            .max_h(px(ASK_QUESTIONS_HIGH))
                            .overflow_y_scroll()
                            .child(body),
                    )
                    .into_any_element()
            }
            AskKind::Unknown => div().into_any_element(),
        }
    }

    /// 确认、提问的卡片底下的按钮：靠左的、靠右的（主按钮在最右）。
    fn ask_buttons(
        &mut self,
        ask: &fr_core::agent::Ask,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let right = match &ask.kind {
            AskKind::Approve {
                custom: false,
                choices,
                ..
            }
            | AskKind::Plan { choices, .. } => return self.approve_buttons(ask, choices, cx),
            _ => self.other_buttons(ask, cx),
        };
        if let Some(shown) = &ask.screen {
            return (vec![self.pad_keys(&shown.keys, cx)], right);
        }
        let later = ask.later.then(|| {
            Button::new("chat-q-later")
                .ghost()
                .small()
                .label(tr("稍后"))
                .tooltip(tr("收起，不影响正在进行的工作"))
                .on_click(cx.listener(|this, _, window, cx| this.tuck(true, window, cx)))
                .into_any_element()
        });
        (later.into_iter().collect(), right)
    }

    /// 收起来的提问：输入框上面一行，点开再答。
    fn render_tucked(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let count = self.tucked_ask()?.later_ids().count();
        let theme = cx.theme();
        let (muted, hover) = (theme.muted_foreground, theme.list_hover);
        let dot = ui::tones(cx).wait_dot;
        Some(
            h_flex()
                .id("chat-tucked")
                .test_support()
                .flex_none()
                .w_full()
                .h(px(40.))
                .mb(px(8.))
                .px(px(15.))
                .gap(px(10.))
                .rounded(px(14.))
                .card_face(cx)
                .text_size(fonts::chat_px(13.))
                .cursor_pointer()
                .hover(|s| s.bg(hover))
                .child(div().flex_none().size(px(8.)).rounded_full().bg(dot))
                .child(
                    div()
                        .flex_1()
                        .child(tf!("{n} 个提问待回答", n = count.to_string())),
                )
                .child(
                    Icon::new(IconName::ChevronUp)
                        .size(px(13.))
                        .flex_none()
                        .text_color(muted),
                )
                .on_click(cx.listener(|this, _, window, cx| this.tuck(false, window, cx)))
                .into_any_element(),
        )
    }

    /// 卡片里的那块终端画面（[`super::pad`]）；没有画面的是 None。
    fn pad_of(
        &mut self,
        ask: &fr_core::agent::Ask,
        cx: &mut Context<Self>,
    ) -> Option<Entity<super::pad::Pad>> {
        let Some(shown) = &ask.screen else {
            self.pad = None;
            return None;
        };
        let tree = fr_front::mods::ModTree::screen(shown);
        if let Some((_, pad)) = self.pad.as_ref().filter(|(id, _)| *id == ask.id) {
            let pad = pad.clone();
            pad.update(cx, |pad, cx| {
                if pad.tree != tree {
                    pad.tree = tree;
                    cx.notify();
                }
            });
            return Some(pad);
        }
        let chat = cx.weak_entity();
        let pad = cx.new(|cx| super::pad::Pad::new(chat, tree, cx));
        self.pad = Some((ask.id.clone(), pad.clone()));
        Some(pad)
    }

    /// 画面下面的一排按键。
    fn pad_keys(&self, keys: &[String], cx: &mut Context<Self>) -> AnyElement {
        let button = |key: &String| {
            let (id, pressed) = (format!("chat-key-{key}"), key.clone());
            Button::new(SharedString::from(id))
                .secondary()
                .small()
                .min_w(px(32.))
                .label(fr_core::agent_view::key_label(key))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.touch(vec![pressed.clone()], String::new(), cx)
                }))
        };
        h_flex()
            .flex_wrap()
            .gap(px(6.))
            .children(keys.iter().map(button))
            .into_any_element()
    }

    fn other_buttons(
        &mut self,
        ask: &fr_core::agent::Ask,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let answering = self.answering.as_deref() == Some(ask.id.as_str());
        match &ask.kind {
            AskKind::Question { .. } => vec![
                Button::new("chat-q-skip")
                    .secondary()
                    .small()
                    .label(tr("跳过"))
                    .disabled(answering)
                    .on_click(cx.listener(|this, _, window, cx| this.skip_question(window, cx)))
                    .into_any_element(),
                Button::new("chat-q-submit")
                    .primary()
                    .small()
                    .label(trc("回答", "提交"))
                    .loading(answering)
                    .on_click(cx.listener(|this, _, window, cx| this.submit_picked(window, cx)))
                    .into_any_element(),
            ],
            AskKind::Approve {
                choices,
                custom: true,
                terminal: true,
                ..
            } => {
                let mut buttons: Vec<AnyElement> = Vec::new();
                // 有画面的按 Esc 就是关；键盘被占着的那张能收起来
                let shown = ask.screen.is_some();
                let close = (choices.iter()).find(|choice| {
                    dismisses(choice) && (!shown || choice.id == fr_core::agent::HIDE)
                });
                if let Some(close) = close {
                    let button =
                        self.pick_button("chat-ask-close".into(), &ask.id, close, true, cx);
                    buttons.push(button.disabled(answering).into_any_element());
                }
                buttons.push(
                    Button::new("chat-ask-terminal")
                        .map(|button| match shown {
                            true => button.ghost(),
                            false => button.primary(),
                        })
                        .small()
                        .label(tr("切换到终端"))
                        .on_click(
                            cx.listener(|_, _, _, cx| cx.emit(super::ChatEvent::ShowTerminal)),
                        )
                        .into_any_element(),
                );
                buttons
            }
            // 选项在卡片里（[`Self::pick_options`]），这里只有「取消」
            AskKind::Approve {
                choices,
                custom: true,
                ..
            } if pick_shape(&ask.kind) != PickShape::Buttons => {
                let cancel = choices.iter().find(|choice| dismisses(choice));
                let Some(cancel) = cancel.cloned() else {
                    return Vec::new();
                };
                let button =
                    self.pick_button("chat-ask-cancel".into(), &ask.id, &cancel, false, cx);
                vec![button.loading(answering).into_any_element()]
            }
            AskKind::Approve {
                choices,
                custom: true,
                ..
            } => self.custom_buttons(&ask.id, choices, answering, cx),
            AskKind::Approve { .. } | AskKind::Plan { .. } | AskKind::Unknown => Vec::new(),
        }
    }

    /// 批准、计划：「允许」「拒绝」靠右；「此会话中不再询问」这样的靠左，不止一个时其余的收进「⋯」。
    fn approve_buttons(
        &mut self,
        ask: &fr_core::agent::Ask,
        choices: &[Choice],
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let answering = self.answering.as_deref() == Some(ask.id.as_str());
        let plan = matches!(ask.kind, AskKind::Plan { .. });
        let approve = (choices.iter())
            .find(|choice| choice.kind == ChoiceKind::Allow)
            .or_else(|| choices.first());
        let deny = choices
            .iter()
            .find(|choice| choice.kind == ChoiceKind::Deny);
        let mut others: Vec<(String, String)> = (choices.iter())
            .filter(|choice| {
                Some(&choice.id) != approve.map(|c| &c.id)
                    && Some(&choice.id) != deny.map(|c| &c.id)
            })
            .map(|choice| {
                let label = choice_label(choice.kind, &choice.label, plan);
                (choice.id.clone(), label)
            })
            .collect();
        let (mut left, mut right) = (Vec::new(), Vec::new());
        if !others.is_empty() {
            let (id, label) = others.remove(0);
            let ask_id = ask.id.clone();
            let whole = SharedString::from(label.clone());
            let also = Button::new("chat-ask-also")
                .ghost()
                .small()
                .min_w_0()
                .max_w(px(420.))
                .child(div().min_w_0().truncate().child(label))
                .disabled(answering)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.answer(&ask_id, &id, String::new(), Vec::new(), window, cx)
                }));
            left.push(
                // 放不下的省略，悬停看全：放开的范围要看得见
                div()
                    .id("chat-ask-also-whole")
                    .min_w_0()
                    .ml(px(-8.))
                    .tooltip(move |window, cx| ui::full_text_tip(whole.clone(), window, cx))
                    .child(also)
                    .into_any_element(),
            );
        }
        if !others.is_empty() {
            left.push(self.more_button(&ask.id, others, answering, cx));
        }
        if let Some(deny) = deny.cloned() {
            let ask_id = ask.id.clone();
            let label = match plan {
                true => tr("继续规划"),
                false => tr("拒绝"),
            };
            right.push(
                Button::new("chat-ask-deny")
                    .secondary()
                    .small()
                    .label(label)
                    .disabled(answering)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let message = this.input.read(cx).value().trim().to_string();
                        this.answer(&ask_id, &deny.id, message, Vec::new(), window, cx)
                    }))
                    .into_any_element(),
            );
        }
        if let Some(approve) = approve.cloned() {
            let ask_id = ask.id.clone();
            right.push(
                Button::new("chat-ask-approve")
                    .primary()
                    .small()
                    .label(model::main_label(&approve))
                    .loading(answering)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let none = String::new();
                        this.answer(&ask_id, &approve.id, none, Vec::new(), window, cx)
                    }))
                    .into_any_element(),
            );
        }
        (left, right)
    }

    /// 卡片里的选项：一行一项（名字、说明，现在用着的写「当前」），或者几档排成一行。点一下就答。
    fn pick_options(
        &mut self,
        ask_id: &str,
        choices: &[Choice],
        shape: PickShape,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, fg, hover) = (theme.muted_foreground, theme.foreground, theme.list_hover);
        let (primary, on_primary) = (theme.primary, theme.primary_foreground);
        let answering = self.answering.as_deref() == Some(ask_id);
        let options: Vec<Choice> =
            (choices.iter().filter(|one| !dismisses(one)).cloned()).collect();
        if shape == PickShape::Row {
            let mut row = h_flex()
                .w_full()
                .p(px(2.))
                .gap(px(2.))
                .rounded(px(8.))
                .bg(hover);
            for (n, choice) in options.iter().enumerate() {
                let on = choice.current;
                row = row.child(
                    div()
                        .id(("chat-ask-level", n))
                        .test_support()
                        .flex_1()
                        .min_w_0()
                        .h(px(28.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(6.))
                        .text_size(fonts::chat_px(12.5))
                        .text_color(if on { on_primary } else { muted })
                        .when(on, |el| el.bg(primary))
                        .when(!answering, |el| {
                            el.cursor_pointer()
                                .when(!on, |el| el.hover(|s| s.bg(hover).text_color(fg)))
                                .on_click(Self::pick(ask_id, choice, cx))
                        })
                        .child(div().truncate().child(pick_label(choice, false))),
                );
            }
            return v_flex()
                .gap(px(4.))
                .child(row)
                .child(
                    h_flex()
                        .justify_between()
                        .text_size(fonts::chat_px(12.))
                        .text_color(ui::tones(cx).dim)
                        .child(tr("更快"))
                        .child(tr("更聪明")),
                )
                .into_any_element();
        }
        let mut list = v_flex();
        for (n, choice) in options.iter().enumerate() {
            list = list.child(
                h_flex()
                    .id(("chat-ask-option", n))
                    .test_support()
                    .w_full()
                    .min_h(px(32.))
                    .px(px(8.))
                    .py(px(5.))
                    .gap(px(10.))
                    .rounded(px(8.))
                    .when(!answering, |el| {
                        el.cursor_pointer()
                            .hover(|s| s.bg(hover))
                            .on_click(Self::pick(ask_id, choice, cx))
                    })
                    .child(picker::mark(choice.current, false, cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .text_size(fonts::chat_px(13.5))
                            .child(div().whitespace_normal().child(pick_label(choice, false)))
                            .when(!choice.detail.is_empty(), |el| {
                                el.child(
                                    div()
                                        .whitespace_normal()
                                        .text_size(fonts::chat_px(12.5))
                                        .text_color(muted)
                                        .child(choice.detail.clone()),
                                )
                            }),
                    ),
            );
        }
        // 多的在框里滚：输入框和按钮留在窗口里
        div()
            .id("chat-ask-options")
            .max_h(px(ASK_QUESTIONS_HIGH))
            .overflow_y_scroll()
            .child(list)
            .into_any_element()
    }

    /// 让人选一样的卡片里一个选项的按钮：点了就答。
    fn pick_button(
        &self,
        id: ElementId,
        ask_id: &str,
        choice: &Choice,
        terminal: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        Button::new(id)
            .secondary()
            .small()
            .label(pick_label(choice, terminal))
            .on_click(Self::pick(ask_id, choice, cx))
    }

    /// 点了一个选项：就答它。
    fn pick(
        ask_id: &str,
        choice: &Choice,
        cx: &mut Context<Self>,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static + use<> {
        let (ask_id, picked) = (ask_id.to_string(), choice.id.clone());
        let view = cx.entity().downgrade();
        move |_, window, cx| {
            view.update(cx, |this, cx| {
                this.answer(&ask_id, &picked, String::new(), Vec::new(), window, cx)
            })
            .ok();
        }
    }

    /// 让人选一样的卡片（登录、打开链接）：按钮写选项自己的说法，第一个是主按钮（靠右）。选项多的不到
    /// 这里（[`Self::pick_options`]）。
    fn custom_buttons(
        &mut self,
        ask_id: &str,
        choices: &[Choice],
        answering: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some((first, rest)) = choices.split_first() else {
            return Vec::new();
        };
        let mut buttons = Vec::new();
        for (n, choice) in rest.iter().enumerate() {
            let id = ElementId::from(("chat-ask-choice", n));
            buttons.push(
                self.pick_button(id, ask_id, choice, false, cx)
                    .disabled(answering)
                    .into_any_element(),
            );
        }
        buttons.push(
            self.pick_button("chat-ask-approve".into(), ask_id, first, false, cx)
                .primary()
                .loading(answering)
                .into_any_element(),
        );
        buttons
    }

    /// 「⋯」：列出其余的选项（编号, 说法），点哪个回答哪个。
    fn more_button(
        &mut self,
        ask_id: &str,
        others: Vec<(String, String)>,
        answering: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = cx.entity().downgrade();
        let ask_id = ask_id.to_string();
        Button::new("chat-ask-more")
            .ghost()
            .small()
            .icon(ui::icon(IconName::Ellipsis))
            .tooltip(tr("更多"))
            .disabled(answering)
            .dropdown_menu_with_anchor(Anchor::BottomRight, move |mut menu, _, _| {
                menu = menu.min_w(px(260.)).max_w(px(600.));
                for (id, label) in &others {
                    let (view, id, ask_id) = (view.clone(), id.clone(), ask_id.clone());
                    menu = menu.item(PopupMenuItem::new(label.clone()).on_click(
                        move |_, window, cx| {
                            view.update(cx, |this, cx| {
                                this.answer(&ask_id, &id, String::new(), Vec::new(), window, cx)
                            })
                            .ok();
                        },
                    ));
                }
                menu
            })
            .into_any_element()
    }
}

/// 额度时段怎么说：「5h」→「5 小时」，「7d」→「本周」。
fn limit_label(name: &str) -> String {
    match name {
        "5h" => tr("5 小时").to_string(),
        "7d" => tr("本周").to_string(),
        "1d" => tr("今天").to_string(),
        other => match other.strip_prefix("7d_") {
            Some(model) => tf!("本周（{model}）", model),
            None => other.to_string(),
        },
    }
}

/// 有几张重置卡，最早的那张哪天到期（Unix 秒）：「2 张 · 12 月 30 日到期」。
pub fn cards_label(count: u32, until: Option<u64>) -> String {
    use chrono::Datelike as _;
    let when = until
        .filter(|_| count > 0)
        .and_then(|at| fr_ui::clock::at(at as i64));
    match when {
        None => tf!("{n} 张", n = count),
        Some(when) => tf!(
            "{n} 张 · {month} 月 {day} 日到期",
            n = count,
            month = when.month().to_string(),
            day = when.day().to_string()
        ),
    }
}

/// 什么时候重置（Unix 秒）：「19:00 重置」「12 月 10 日 15:28 重置」。会话页左栏的额度也用。
pub fn reset_label(at: u64) -> String {
    use chrono::Datelike as _;
    let Some(when) = fr_ui::clock::at(at as i64) else {
        return String::new();
    };
    let now = fr_ui::clock::now();
    let time = when.format("%H:%M").to_string();
    match when.date_naive() == now.date_naive() {
        true => tf!("{time} 重置", time),
        false => tf!(
            "{month} 月 {day} 日 {time} 重置",
            month = when.month().to_string(),
            day = when.day().to_string(),
            time
        ),
    }
}

/// 模型和思考深度的弹层：模型（多时上面有搜索框），下面是思考深度（档位随模型）和速度。模式在旁边
/// 自己的按钮里。
fn model_picker(
    view: &WeakEntity<ChatView>,
    popover: &Entity<PopoverState>,
    _: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Some(entity) = view.upgrade() else {
        return div().into_any_element();
    };
    let this = entity.read(cx);
    let models = this.state.caps.models.clone();
    let current = this.current_model().cloned();
    let current_id = current
        .as_ref()
        .map(|model| model.id.clone())
        .unwrap_or_else(|| this.state.info.model.clone());
    let effort = this.current_effort();
    let tier = this.current_tier().unwrap_or_default();
    let busy = this.running();
    let query_state = this.model_query.clone();
    let search = models.len() > picker::SEARCH_FROM;
    let query = match search {
        true => query_state.read(cx).value().trim().to_string(),
        false => String::new(),
    };
    let muted = cx.theme().muted_foreground;
    // 点了以后照做、关掉弹层
    let act = {
        let (view, popover) = (view.clone(), popover.downgrade());
        Rc::new(move |action: Pick, window: &mut Window, cx: &mut App| {
            popover
                .update(cx, |popover, cx| popover.dismiss(window, cx))
                .ok();
            view.update(cx, |this, cx| action(this, window, cx)).ok();
        })
    };
    let pick = |action: Pick| {
        let act = act.clone();
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| act(action.clone(), window, cx)
    };
    let pick_model = |id: String| -> Pick {
        Rc::new(move |this, _, cx| {
            let set = Set {
                model: Some(id.clone()),
                ..Default::default()
            };
            this.set(set, cx)
        })
    };
    let mut model_list = v_flex()
        .id("chat-pick-models")
        .max_h(picker::list_high(search))
        .overflow_y_scroll();
    let shown: Vec<(usize, &Model)> = models
        .iter()
        .enumerate()
        .filter(|(_, model)| picker::model_hit(&query, &model.id, &model.name, &model.detail))
        .collect();
    if models.is_empty() {
        model_list = model_list.child(picker::empty(tr("无模型可选"), cx));
    } else if shown.is_empty() {
        model_list = model_list.child(picker::empty(tr("没有匹配的模型"), cx));
    }
    for &(index, model) in &shown {
        let on = model.id == current_id;
        model_list = model_list.child(
            picker::row(("chat-pick-model", index), true, on, cx)
                .child(picker::model_line(
                    model.label().to_string(),
                    &model.detail,
                    search,
                    cx,
                ))
                .when(on, |el| el.child(picker::check(cx)))
                .on_click(pick(pick_model(model.id.clone()))),
        );
    }
    // 搜索框里按 Enter：选第一个（输入框先处理按键动作，在捕获阶段截下）
    let first = shown.first().map(|(_, model)| model.id.clone());
    let enter = {
        let act = act.clone();
        move |_: &InputEnter, window: &mut Window, cx: &mut App| {
            if let Some(id) = &first {
                cx.stop_propagation();
                act(pick_model(id.clone()), window, cx);
            }
        }
    };
    let levels = current
        .as_ref()
        .map(fr_ui::presets::effort_levels)
        .unwrap_or_default();
    let efforts = (!levels.is_empty()).then(|| {
        let act = act.clone();
        let on_pick: picker::PickEffort = Rc::new(move |value, window, cx| {
            act(
                Rc::new(move |this: &mut ChatView, _, cx| {
                    let set = Set {
                        effort: Some(value.clone()),
                        ..Default::default()
                    };
                    this.set(set, cx)
                }),
                window,
                cx,
            )
        });
        picker::effort_section("chat", &levels, &effort, on_pick, cx)
    });
    let tiers = picker::tier_rows(&models, current.as_ref());
    let speeds = (!tiers.is_empty()).then(|| {
        let act = act.clone();
        let on_pick = Rc::new(move |id: String, window: &mut Window, cx: &mut App| {
            act(
                Rc::new(
                    move |this: &mut ChatView, _: &mut Window, cx: &mut Context<ChatView>| {
                        let set = Set {
                            tier: Some(id.clone()),
                            ..Default::default()
                        };
                        this.set(set, cx)
                    },
                ),
                window,
                cx,
            )
        });
        picker::tier_section("chat", &tiers, &tier, on_pick, cx)
    });
    // 在干活时：底下一行说换了从下一次请求起生效
    let foot = busy.then(|| {
        div()
            .px(px(10.))
            .pt(px(4.))
            .pb(px(6.))
            .text_size(fonts::chat_px(12.))
            .text_color(muted)
            .child(tr("下一次请求起生效"))
    });
    v_flex()
        .w(px(300.))
        .p(px(5.))
        .when(search, |el| el.capture_action(enter))
        .child(picker::section_head(tr("模型"), cx))
        .when(search, |el| el.child(picker::search_box(&query_state, cx)))
        .child(model_list)
        .children(efforts)
        .children(speeds)
        .children(foot)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    // 不整个引进来：界面库里也有一个叫 test 的属性宏，会顶掉标准的 #[test]
    use super::limit_label;

    #[test]
    fn 额度时段的说法() {
        assert_eq!(limit_label("5h"), "5 小时");
    }
}
