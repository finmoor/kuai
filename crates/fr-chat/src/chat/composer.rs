//! 对话页的输入框（第六版 `.dock`）：一张圆角卡片，底下回形针，右边上下文、模式（不是默认时才有）、
//! 模型和思考深度的按钮、圆形的发送键（干活时换成停止）。
//!
//! - 程序要确认时，要做的事放在卡片最上面，右下角「批准」「拒绝」「⋯」，写上原因再发送就是拒绝。
//! - 程序提问时，问题和选项放在卡片最上面，右下角「跳过」「提交」，选「其他」用输入框里的字。
//! - `/` 命令、`$` 技能、`@` 文件：打字时在卡片上方弹出，上下键选、回车或 Tab 换进去。
//! - 额度用了 75% 以上时卡片上方一条提示；用完了（100%）带「转交」（[`super::handoff`]）。

use std::rc::Rc;

use fr_core::agent::{AskKind, Body, ChoiceKind, EditOp, Model, Set, ToolClass};
use fr_core::i18n::tr;
use fr_core::tf;
use fr_ui::{fonts, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Enter as InputEnter, Textarea};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::progress::ProgressCircle;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::model;
use super::picker::{self, Trigger};
use super::render::{COLUMN, diff_view, tool_name};
use super::{ChatView, attach};

/// 确认框里要做的事（命令、对比）最高这么高，再多在框里滚
const ASK_WHAT_HIGH: f32 = 220.;
/// 额度用到这么多（百分比）时在输入框上方提示
const USAGE_WARN: u8 = 75;

/// 弹层里点了一项以后对对话页做的事。
type Pick = Rc<dyn Fn(&mut ChatView, &mut Window, &mut Context<ChatView>)>;

impl ChatView {
    /// 输入框的占位字跟着状态换：等确认、等回答、干活、休眠、闲着。
    pub(super) fn sync_placeholder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ask = self.current_ask().map(|ask| &ask.kind);
        let text: SharedString = match ask {
            Some(AskKind::Approve { .. } | AskKind::Plan { .. }) => {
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
            Some(AskKind::Question { .. }) => tr("补充说明或自己写答案").into(),
            _ if self.live() => match self.state.caps.steer {
                true => tr("输入消息，加入这一轮").into(),
                false => tr("输入消息，排队发送").into(),
            },
            _ if self.state.info.slept => tr("已休眠 · 发送消息即恢复").into(),
            _ => {
                let skills = self.state.caps.commands.iter().any(|command| command.skill);
                match skills {
                    true => tr("问点什么。@ 文件，$ 技能，/ 命令").into(),
                    false => tr("问点什么。@ 文件，/ 命令").into(),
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

    /// 现在的权限模式：选过的，没选过是程序默认的。
    fn current_mode(&self) -> String {
        if !self.state.info.mode.is_empty() {
            return self.state.info.mode.clone();
        }
        self.default_mode().unwrap_or("supervised").to_string()
    }

    fn default_mode(&self) -> Option<&str> {
        self.state
            .caps
            .modes
            .iter()
            .find(|mode| mode.default)
            .map(|mode| mode.id.as_str())
    }

    /// 这个程序能切的模式（认得的那几种，按固定的先后）。
    fn modes(&self) -> Vec<&'static picker::ModeInfo> {
        picker::MODES
            .iter()
            .filter(|mode| self.state.caps.modes.iter().any(|m| m.id == mode.id))
            .collect()
    }

    // ---------- 输入框 ----------

    pub(super) fn render_composer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (border, bg, muted, fg, warning, hover) = (
            theme.border,
            theme.background,
            theme.muted_foreground,
            theme.foreground,
            theme.warning,
            theme.list_hover,
        );
        let tones = ui::tones(cx);
        let ended = self.ended.is_some();
        let has = self.has_draft(cx);
        let ask = self.current_ask().cloned();
        let busy = self.live() && ask.is_none() && !ended;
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
            .text_size(fonts::chat_px(15.))
            .on_paste({
                let view = view.clone();
                move |item, _, cx| {
                    view.update(cx, |this, cx| this.paste(item, cx))
                        .unwrap_or(false)
                }
            });
        let ask_panel = ask.as_ref().map(|ask| self.render_ask(ask, cx));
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
        let attach_button = div()
            .id("chat-attach")
            .flex_none()
            .size(px(28.))
            .rounded(px(7.))
            .flex()
            .items_center()
            .justify_center()
            .text_color(muted)
            .cursor_pointer()
            .hover(|s| s.bg(hover).text_color(fg))
            .child(Icon::new(IconName::Paperclip).size(px(16.)))
            .tooltip(|window, cx| ui::tip(tr("添加图片或文件（拖放或 Ctrl+V 粘贴）"), window, cx))
            .on_click(cx.listener(|this, _, _, cx| this.pick_files(cx)));
        let right: Vec<AnyElement> = match &ask {
            Some(ask) => self.ask_buttons(ask, cx),
            None => {
                let mut right = Vec::new();
                right.extend(self.context_chip(cx));
                right.extend(self.mode_chip(cx));
                right.push(self.model_trigger(cx));
                let stop = busy && !has;
                let can_send = has && !self.sending(cx) && !ended;
                let send = match stop {
                    true => div()
                        .id("chat-stop")
                        .size(px(32.))
                        .flex_none()
                        .ml(px(4.))
                        .rounded_full()
                        .bg(fg)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .child(div().size(px(10.)).rounded(px(2.)).bg(bg))
                        .tooltip(|window, cx| ui::tip(tr("停止"), window, cx))
                        .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
                    false => div()
                        .id("chat-send")
                        .size(px(32.))
                        .flex_none()
                        .ml(px(4.))
                        .rounded_full()
                        .bg(tones.send)
                        .text_color(fg)
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(!can_send, |el| el.opacity(0.45))
                        .when(can_send, |el| el.cursor_pointer())
                        .child(Icon::new(IconName::ArrowUp).size(px(16.)))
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
                right.push(send.into_any_element());
                right
            }
        };
        let notice = self.notice.clone().map(|text| {
            h_flex()
                .gap(px(6.))
                .pb(px(6.))
                .text_size(fonts::chat_px(12.))
                .text_color(warning)
                .child(ui::icon_small(IconName::CircleAlert))
                .child(div().flex_1().min_w_0().child(text))
                .child(
                    Button::new("chat-notice-close")
                        .ghost()
                        .xsmall()
                        .icon(ui::icon_small(IconName::X))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.notice = None;
                            cx.notify();
                        })),
                )
        });
        let usage = self.usage_banner(cx);
        let menu = super::menu::render(self, super::menu::Side::Above, cx);
        div()
            .w_full()
            .flex_none()
            .flex()
            .justify_center()
            .px(px(24.))
            .pt(px(4.))
            .pb(px(14.))
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(COLUMN))
                    .children(usage)
                    .children(notice)
                    .child(
                        v_flex()
                            .relative()
                            .w_full()
                            .pt(px(14.))
                            .px(px(16.))
                            .pb(px(10.))
                            .rounded(px(18.))
                            .border_1()
                            .border_color(if focused { tones.line_strong } else { border })
                            .bg(tones.card)
                            .children(menu)
                            .children(ask_panel)
                            .children(drafts)
                            .child(field)
                            .child(
                                h_flex()
                                    .gap(px(4.))
                                    .mt(px(4.))
                                    .child(attach_button)
                                    .children(noted)
                                    .child(div().flex_1())
                                    .children(right),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// 额度用了 75% 以上：输入框上方一条（第六版 `.ub`），点「详情」看各个时段；用完了的带「转交」。
    fn usage_banner(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let limits = self.state.info.limits.clone();
        let hot = limits
            .iter()
            .filter(|limit| limit.used >= USAGE_WARN)
            .max_by_key(|limit| limit.used)?
            .clone();
        let theme = cx.theme();
        let (muted, warning, fg) = (theme.muted_foreground, theme.warning, theme.foreground);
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
                    theme.warning,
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
                                div()
                                    .text_size(fonts::chat_px(12.))
                                    .text_color(muted)
                                    .child(reset_label(at))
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
                .gap(px(10.))
                .px(px(14.))
                .pb(px(8.))
                .text_size(fonts::chat_px(12.5))
                .text_color(muted)
                .child(bar(hot.used, warning, track))
                .child(div().flex_1().min_w_0().truncate().child(text))
                .children(handoff)
                .child(details)
                .into_any_element(),
        )
    }

    /// 上下文用了多少（第六版 `.ctx`）：一个小圆环和百分比，点开看 token 数、压缩对话。
    fn context_chip(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let context = self.state.info.context.filter(|context| context.max > 0)?;
        let percent = (context.used as f64 * 100. / context.max as f64)
            .round()
            .min(100.) as u8;
        let theme = cx.theme();
        let color = match percent >= USAGE_WARN {
            true => theme.warning,
            false => theme.muted_foreground,
        };
        let compact = self
            .state
            .caps
            .commands
            .iter()
            .any(|command| command.name == "compact" && !command.skill);
        let view = cx.entity().downgrade();
        let content = h_flex()
            .gap(px(6.))
            .text_size(fonts::chat_px(13.))
            .child(
                ProgressCircle::new("chat-ctx-ring")
                    .value(f32::from(percent))
                    .color(color),
            )
            .child(format!("{percent}%"));
        Some(
            Popover::new("chat-ctx")
                .anchor(Anchor::BottomRight)
                .trigger(Trigger::new("chat-ctx-chip", content.into_any_element()).muted())
                .content(move |state, _, cx| {
                    let muted = cx.theme().muted_foreground;
                    let popover = cx.entity().downgrade();
                    let view = view.clone();
                    let _ = state;
                    v_flex()
                        .w(px(240.))
                        .gap(px(10.))
                        .p(px(4.))
                        .child(
                            h_flex()
                                .text_size(fonts::chat_px(13.))
                                .child(div().flex_1().text_color(muted).child(tr("上下文")))
                                .child(format!(
                                    "{} / {}",
                                    model::tokens_label(context.used),
                                    model::tokens_label(context.max)
                                )),
                        )
                        .when(compact, |el| {
                            el.child(
                                Button::new("chat-compact")
                                    .outline()
                                    .small()
                                    .label(tr("压缩对话"))
                                    .on_click(move |_, window, cx| {
                                        popover
                                            .update(cx, |popover, cx| popover.dismiss(window, cx))
                                            .ok();
                                        view.update(cx, |this, cx| {
                                            this.send_message(
                                                "/compact".into(),
                                                Vec::new(),
                                                None,
                                                window,
                                                cx,
                                            )
                                        })
                                        .ok();
                                    }),
                            )
                        })
                })
                .into_any_element(),
        )
    }

    /// 模式不是默认的时候，模型按钮左边的模式按钮（第六版 `.ctlb.mode`），点开换模式。
    fn mode_chip(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let mode = self.current_mode();
        if self.default_mode().is_none_or(|default| default == mode) || self.modes().len() < 2 {
            return None;
        }
        let info = picker::mode_info(&mode)?;
        let content = h_flex()
            .gap(px(7.))
            .text_size(fonts::chat_px(13.5))
            .child(Icon::new(info.icon).size(px(16.)))
            .child(tr(info.name));
        let view = cx.entity().downgrade();
        Some(
            Popover::new("chat-mode-pick")
                .anchor(Anchor::BottomLeft)
                .p_0()
                .trigger(Trigger::new("chat-mode", content.into_any_element()).muted())
                .content(move |_, _, cx| {
                    let Some(this) = view.upgrade() else {
                        return div().into_any_element();
                    };
                    let modes = this.read(cx).modes();
                    let mode = this.read(cx).current_mode();
                    let agent = this.read(cx).state.info.agent;
                    div()
                        .w(px(300.))
                        .px(px(12.))
                        .pt(px(10.))
                        .pb(px(12.))
                        .child(modes_section(&view, agent, &mode, &modes, cx))
                        .into_any_element()
                })
                .into_any_element(),
        )
    }

    /// 模型和思考深度的按钮（第六版 `.ctlb`）：「Opus 5.5 高」，不是标准速度时后面一个闪电。点开是
    /// [`model_picker`]。
    fn model_trigger(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let effort = self.current_effort();
        let efforts = self
            .current_model()
            .is_some_and(|model| !model.efforts.is_empty());
        let tier = self.current_tier().unwrap_or_default();
        let content = h_flex()
            .gap(px(7.))
            .child(picker::agent_icon(self.state.info.agent, 13., cx))
            .child(self.model_name())
            .when(efforts && !effort.is_empty(), |el| {
                el.child(div().text_color(muted).child(picker::effort_label(&effort)))
            })
            .children(picker::tier_mark(&tier, cx));
        if self.state.caps.models.is_empty() && self.state.caps.modes.is_empty() {
            return h_flex()
                .id("chat-model-off")
                .h(px(32.))
                .px(px(10.))
                .text_size(fonts::chat_px(14.))
                .child(content)
                .into_any_element();
        }
        let view = cx.entity().downgrade();
        // 模型多时有搜索框：打开就能打字，关上时清空
        let search = self.state.caps.models.len() > picker::SEARCH_FROM;
        let query = self.model_query.clone();
        Popover::new("chat-model-pick")
            .anchor(Anchor::BottomRight)
            .p_0()
            .when(search, |popover| {
                popover.track_focus(&self.model_query.focus_handle(cx))
            })
            .on_open_change(move |open, window, cx| {
                if !*open {
                    query.update(cx, |state, cx| state.set_value("", window, cx));
                }
            })
            .trigger(Trigger::new("chat-model", content.into_any_element()))
            .content(move |_, window, cx| {
                let popover = cx.entity();
                model_picker(&view, &popover, window, cx)
            })
            .into_any_element()
    }

    // ---------- 确认、提问 ----------

    /// 程序给的说明只是重复了要改的文件、要运行的命令（Claude Code 改文件时说明就是路径）。
    fn repeats(&self, ask: &fr_core::agent::Ask, detail: &str) -> bool {
        let norm = |text: &str| text.trim().replace('\\', "/").to_lowercase();
        let detail = norm(detail);
        if detail.is_empty() {
            return true;
        }
        let cwd = self.cwd().to_string();
        match self.state.item(&ask.item).map(|item| &item.body) {
            Some(Body::Edit { files, .. }) => files.iter().any(|file| {
                norm(&file.path) == detail || norm(&model::short_path(&file.path, &cwd)) == detail
            }),
            Some(Body::Command { command, .. }) => norm(command) == detail,
            Some(Body::Tool { target, .. }) => norm(target) == detail,
            _ => false,
        }
    }

    /// 确认框的标题：按要做的事说。
    fn ask_title(&self, ask: &fr_core::agent::Ask) -> String {
        let item = self.state.item(&ask.item);
        let cwd = match self.state.info.cwd.is_empty() {
            true => self.entry.path.clone(),
            false => self.state.info.cwd.clone(),
        };
        match item.map(|item| &item.body) {
            Some(Body::Command { .. }) => tr("允许运行命令？").to_string(),
            Some(Body::Edit { files, .. }) => match files.as_slice() {
                [file] => {
                    let path = model::short_path(&file.path, &cwd);
                    match file.op {
                        EditOp::Add => tf!("允许新建 {path}？", path),
                        EditOp::Delete => tf!("允许删除 {path}？", path),
                        _ => tf!("允许修改 {path}？", path),
                    }
                }
                [] => tr("允许修改文件？").to_string(),
                files => tf!("允许修改 {n} 个文件？", n = files.len().to_string()),
            },
            Some(Body::Tool {
                class: ToolClass::Fetch | ToolClass::Web,
                ..
            }) => tr("允许访问网页？").to_string(),
            Some(Body::Tool { name, .. }) => tf!("允许调用 {name}？", name = tool_name(name)),
            _ => match &ask.kind {
                // Codex 要额外的权限（范围写在说明里）
                AskKind::Approve { title, .. } if title == "permissions" => {
                    tr("允许授予额外权限？").to_string()
                }
                AskKind::Approve { title, .. } if !title.is_empty() => {
                    tf!("允许 {title}？", title = tool_name(title))
                }
                _ => tr("是否允许？").to_string(),
            },
        }
    }

    /// 卡片最上面的确认、计划、提问。
    fn render_ask(&mut self, ask: &fr_core::agent::Ask, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (warning, muted, border, primary, fg, background, list_hover) = (
            theme.warning,
            theme.muted_foreground,
            theme.border,
            theme.primary,
            theme.foreground,
            theme.background,
            theme.list_hover,
        );
        // 卡片里的字（标题、说明、计划、题目）里的路径也能点，同回复
        let key = |part: &str| format!("ask-{}-{part}", ask.id);
        let head = |icon: IconName, text: String, color: Hsla| {
            h_flex()
                .gap(px(6.))
                .text_size(fonts::chat_px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color)
                .child(Icon::new(icon).size(px(14.)))
                .child(text)
        };
        let shell = v_flex()
            .w_full()
            .gap(px(6.))
            .pb(px(12.))
            .mb(px(10.))
            .border_b_1()
            .border_color(border);
        match &ask.kind {
            AskKind::Approve { detail, .. } => {
                let title = self.ask_title(ask);
                // 程序给的说明只是重复了路径、命令的不再写一遍
                let detail = match self.repeats(ask, detail) {
                    true => String::new(),
                    false => detail.clone(),
                };
                let body = self.state.item(&ask.item).map(|item| item.body.clone());
                let what: Option<AnyElement> = match body {
                    Some(Body::Command { command, .. }) => {
                        let code = self.linked_code(&key("command"), &command, cx);
                        Some(command_box(code, cx))
                    }
                    Some(Body::Edit { files, .. }) => {
                        let hunks: Vec<fr_core::agent::Hunk> =
                            files.iter().flat_map(|file| file.hunks.clone()).collect();
                        (!hunks.is_empty()).then(|| {
                            div()
                                .rounded(px(6.))
                                .overflow_hidden()
                                .border_1()
                                .border_color(border)
                                .bg(background)
                                .child(diff_view(&hunks, cx))
                                .into_any_element()
                        })
                    }
                    Some(Body::Tool { target, .. }) if !target.is_empty() => Some(
                        self.plain_text(&key("target"), &target, cx)
                            .font_family(fonts::mono())
                            .text_size(fonts::chat_px(13.))
                            .into_any_element(),
                    ),
                    _ => None,
                };
                let what = what.map(|what| {
                    div()
                        .id("chat-ask-what")
                        .max_h(px(ASK_WHAT_HIGH))
                        .overflow_y_scroll()
                        .child(what)
                });
                let title = self
                    .plain_text(&key("title"), &title, cx)
                    .text_size(fonts::chat_px(14.));
                let detail = (!detail.is_empty()).then(|| {
                    self.plain_text(&key("detail"), &detail, cx)
                        .text_size(fonts::chat_px(12.5))
                        .text_color(muted)
                });
                shell
                    .child(head(IconName::ShieldAlert, tr("需要确认").into(), warning))
                    .child(title)
                    .children(what)
                    .children(detail)
                    .into_any_element()
            }
            AskKind::Plan { text, .. } => {
                let plan = self
                    .linked_text(&key("plan"), text, cx)
                    .text_size(fonts::chat_px(14.))
                    .line_height(relative(1.6));
                shell
                    .child(head(IconName::ListTodo, tr("执行此计划？").into(), primary))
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
                let mut body = shell.child(head(
                    IconName::MessageSquare,
                    tf!("{name} 的提问", name = self.agent_name()),
                    primary,
                ));
                for (q, question) in questions.iter().enumerate() {
                    let picked = picks.get(q).cloned().unwrap_or_default();
                    let multi = question.multi;
                    let option_row = |id: SharedString, on: bool, label: String, detail: String| {
                        h_flex()
                            .id(id)
                            .w_full()
                            .min_h(px(32.))
                            .px(px(10.))
                            .py(px(6.))
                            .gap(px(10.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(if on { primary } else { border })
                            .cursor_pointer()
                            .hover(|s| s.bg(list_hover))
                            .child(
                                div()
                                    .flex_none()
                                    .size(px(14.))
                                    .when(!multi, |el| el.rounded_full())
                                    .when(multi, |el| el.rounded(px(3.)))
                                    .border_1()
                                    .border_color(if on { primary } else { muted })
                                    .when(on, |el| el.bg(primary)),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_size(fonts::chat_px(14.))
                                            .text_color(fg)
                                            .child(label),
                                    )
                                    .when(!detail.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .text_size(fonts::chat_px(12.))
                                                .text_color(muted)
                                                .child(detail),
                                        )
                                    }),
                            )
                    };
                    let mut options = v_flex().gap(px(6.));
                    for (o, option) in question.options.iter().enumerate() {
                        let label = option.label.clone();
                        let on = picked.contains(&Some(label.clone()));
                        let id = SharedString::from(format!("chat-q-{q}-{o}"));
                        options = options.child(
                            option_row(id, on, label.clone(), option.detail.clone()).on_click(
                                cx.listener(move |this, _, window, cx| {
                                    this.pick_option(q, Some(label.clone()), multi, window, cx)
                                }),
                            ),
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
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    this.pick_option(q, None, multi, window, cx)
                                },
                            )),
                        );
                    }
                    let text = self
                        .plain_text(&key(&format!("q{q}")), &question.text, cx)
                        .text_size(fonts::chat_px(14.));
                    body = body
                        .when(!question.header.is_empty(), |el| {
                            el.child(
                                div()
                                    .pt(px(if q == 0 { 0. } else { 6. }))
                                    .text_size(fonts::chat_px(12.))
                                    .text_color(ui::tones(cx).dim)
                                    .child(question.header.clone()),
                            )
                        })
                        .child(text)
                        .when(!question.options.is_empty(), |el| el.child(options));
                }
                body.into_any_element()
            }
            AskKind::Unknown => div().into_any_element(),
        }
    }

    /// 确认、提问时输入框右下角的按钮。
    fn ask_buttons(
        &mut self,
        ask: &fr_core::agent::Ask,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let answering = self.answering.as_deref() == Some(ask.id.as_str());
        match &ask.kind {
            AskKind::Question { .. } => vec![
                Button::new("chat-q-skip")
                    .outline()
                    .label(tr("跳过"))
                    .disabled(answering)
                    .on_click(cx.listener(|this, _, window, cx| this.skip_question(window, cx)))
                    .into_any_element(),
                Button::new("chat-q-submit")
                    .primary()
                    .label(tr("提交"))
                    .loading(answering)
                    .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
                    .into_any_element(),
            ],
            AskKind::Approve { choices, .. } | AskKind::Plan { choices, .. } => {
                let plan = matches!(ask.kind, AskKind::Plan { .. });
                let approve = choices
                    .iter()
                    .find(|choice| choice.kind == ChoiceKind::Allow)
                    .or_else(|| choices.first())
                    .cloned();
                let deny = choices
                    .iter()
                    .find(|choice| choice.kind == ChoiceKind::Deny)
                    .cloned();
                let others: Vec<(String, String)> = choices
                    .iter()
                    .filter(|choice| {
                        Some(&choice.id) != approve.as_ref().map(|c| &c.id)
                            && Some(&choice.id) != deny.as_ref().map(|c| &c.id)
                    })
                    .map(|choice| {
                        (
                            choice.id.clone(),
                            choice_label(choice.kind, &choice.label, plan),
                        )
                    })
                    .collect();
                let mut buttons = Vec::new();
                if !others.is_empty() {
                    let view = cx.entity().downgrade();
                    let ask_id = ask.id.clone();
                    buttons.push(
                        Button::new("chat-ask-more")
                            .outline()
                            .icon(ui::icon(IconName::Ellipsis))
                            .tooltip(tr("其他选项"))
                            .disabled(answering)
                            .dropdown_menu_with_anchor(
                                Anchor::BottomRight,
                                move |mut menu, _, _| {
                                    menu = menu.min_w(px(260.)).max_w(px(480.));
                                    for (id, label) in &others {
                                        let (view, id, ask_id) =
                                            (view.clone(), id.clone(), ask_id.clone());
                                        menu =
                                            menu.item(PopupMenuItem::new(label.clone()).on_click(
                                                move |_, window, cx| {
                                                    view.update(cx, |this, cx| {
                                                        this.answer(
                                                            &ask_id,
                                                            &id,
                                                            String::new(),
                                                            Vec::new(),
                                                            window,
                                                            cx,
                                                        )
                                                    })
                                                    .ok();
                                                },
                                            ));
                                    }
                                    menu
                                },
                            )
                            .into_any_element(),
                    );
                }
                if let Some(deny) = deny {
                    let ask_id = ask.id.clone();
                    let label = match plan {
                        true => tr("继续规划"),
                        false => tr("拒绝"),
                    };
                    buttons.push(
                        Button::new("chat-ask-deny")
                            .outline()
                            .label(label)
                            .disabled(answering)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let message = this.input.read(cx).value().trim().to_string();
                                this.answer(&ask_id, &deny.id, message, Vec::new(), window, cx)
                            }))
                            .into_any_element(),
                    );
                }
                if let Some(approve) = approve {
                    let ask_id = ask.id.clone();
                    buttons.push(
                        Button::new("chat-ask-approve")
                            .primary()
                            .label(tr("批准"))
                            .loading(answering)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.answer(
                                    &ask_id,
                                    &approve.id,
                                    String::new(),
                                    Vec::new(),
                                    window,
                                    cx,
                                )
                            }))
                            .into_any_element(),
                    );
                }
                buttons
            }
            AskKind::Unknown => Vec::new(),
        }
    }
}

/// 确认的一个选项怎么写。`plan`：批准计划的选项。
fn choice_label(kind: ChoiceKind, label: &str, plan: bool) -> String {
    let scope = middle_cut(label.trim(), 48);
    match (kind, plan) {
        (ChoiceKind::Session, true) => tr("批准，并自动接受修改").to_string(),
        (ChoiceKind::Allow, _) => tr("批准").to_string(),
        (ChoiceKind::Session, false) if scope.is_empty() => {
            tr("批准，本次会话不再询问").to_string()
        }
        (ChoiceKind::Session, false) => tf!("批准，本次会话不再询问：{scope}", scope),
        (ChoiceKind::Always, _) if scope.is_empty() => tr("批准，以后不再询问").to_string(),
        (ChoiceKind::Always, _) => tf!("批准，以后不再询问：{scope}", scope),
        (ChoiceKind::Deny, _) => tr("拒绝").to_string(),
        (ChoiceKind::Abort, _) => tr("拒绝并停止").to_string(),
        (ChoiceKind::Other, _) if scope.is_empty() => tr("其他").to_string(),
        (ChoiceKind::Other, _) => scope,
    }
}

/// 太长的把中间换成「…」，留下开头和结尾。
fn middle_cut(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    let head = max / 3;
    let tail = max - head - 1;
    let start: String = text.chars().take(head).collect();
    let end: String = text.chars().skip(count - tail).collect();
    format!("{start}…{end}")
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

/// 什么时候重置（Unix 秒）：「19:00 重置」「12 月 10 日 15:28 重置」。会话页左栏的额度也用。
pub fn reset_label(at: u64) -> String {
    use chrono::{Datelike as _, Local, TimeZone as _};
    let Some(when) = Local.timestamp_opt(at as i64, 0).single() else {
        return String::new();
    };
    let now = Local::now();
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

/// 等确认的命令（`code` 是 [`ChatView::linked_code`] 排好的）外面的框。
fn command_box(code: AnyElement, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .rounded(px(6.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .child(code)
        .into_any_element()
}

/// 模型和思考深度的弹层（第六版 `.pick`）：左边模型（多时上面有搜索框），右边思考深度（档位随模型）
/// 和速度，底下模式。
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
    let modes = this.modes();
    let mode = this.current_mode();
    let modes_open = this.modes_open;
    let busy = this.live();
    let agent = this.state.info.agent;
    let query_state = this.model_query.clone();
    let search = models.len() > picker::SEARCH_FROM;
    let query = match search {
        true => query_state.read(cx).value().trim().to_string(),
        false => String::new(),
    };
    let theme = cx.theme();
    let (border, muted, hover) = (theme.border, theme.muted_foreground, theme.list_hover);
    let tones = ui::tones(cx);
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
        .p(px(6.))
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
                .child(picker::agent_icon(agent, 13., cx))
                .child(div().flex_none().child(model.label().to_string()))
                .when(!model.detail.is_empty(), |el| {
                    el.child(picker::sub(model.detail.clone(), cx))
                })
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
    let mut effort_list = v_flex().p(px(6.));
    let levels = current
        .as_ref()
        .map(fr_ui::presets::effort_levels)
        .unwrap_or_default();
    if levels.is_empty() {
        effort_list = effort_list.child(picker::empty(tr("该模型无思考深度"), cx));
    }
    for level in levels {
        let on = level == effort;
        let value = level.clone();
        effort_list = effort_list.child(
            picker::row(
                SharedString::from(format!("chat-effort-{level}")),
                true,
                on,
                cx,
            )
            .child(picker::effort_label(&level))
            .when(on, |el| el.child(picker::check(cx)))
            .on_click(pick(Rc::new(move |this, _, cx| {
                let set = Set {
                    effort: Some(value.clone()),
                    ..Default::default()
                };
                this.set(set, cx)
            }))),
        );
    }
    let tiers = picker::tier_rows(&models, current.as_ref());
    if !tiers.is_empty() {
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
        effort_list = effort_list.child(picker::tier_section("chat", &tiers, &tier, on_pick, cx));
    }
    let mode_info = picker::mode_info(&mode);
    let toggle_modes = {
        let view = view.clone();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| {
                this.modes_open = !this.modes_open;
                cx.notify();
            })
            .ok();
        }
    };
    let foot = h_flex()
        .gap(px(8.))
        .pl(px(12.))
        .pr(px(8.))
        .py(px(6.))
        .border_t_1()
        .border_color(border)
        .bg(hover)
        .when(busy, |el| {
            el.child(
                div()
                    .text_size(fonts::chat_px(12.))
                    .text_color(tones.dim)
                    .child(tr("下一次请求起生效")),
            )
        })
        .when_some(mode_info.filter(|_| modes.len() > 1), |el, info| {
            el.child(
                h_flex()
                    .id("chat-pick-mode")
                    .ml_auto()
                    .h(px(28.))
                    .px(px(10.))
                    .gap(px(7.))
                    .rounded(px(9.))
                    .text_size(fonts::chat_px(13.))
                    .text_color(muted)
                    .cursor_pointer()
                    .hover(|s| s.bg(tones.line_strong.opacity(0.4)))
                    .child(Icon::new(info.icon).size(px(16.)))
                    .child(tr(info.name))
                    .child(
                        Icon::new(match modes_open {
                            true => IconName::ChevronDown,
                            false => IconName::ChevronUp,
                        })
                        .size(px(14.)),
                    )
                    .on_click(toggle_modes),
            )
        });
    let model_label = current
        .as_ref()
        .map(|model| SharedString::from(model.label().to_string()));
    v_flex()
        .w(px(500.))
        .when(search, |el| el.capture_action(enter))
        .child(
            h_flex()
                // 两栏一样高：分隔线画到底
                .items_stretch()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(picker::column_head(tr("模型"), None, cx))
                        .when(search, |el| el.child(picker::search_box(&query_state, cx)))
                        .child(model_list),
                )
                .child(
                    v_flex()
                        .w(px(190.))
                        .flex_none()
                        .border_l_1()
                        .border_color(border)
                        .child(picker::column_head(tr("思考深度"), model_label, cx))
                        .child(effort_list),
                ),
        )
        .children((modes_open && modes.len() > 1).then(|| {
            div()
                .px(px(12.))
                .pt(px(10.))
                .pb(px(12.))
                .border_t_1()
                .border_color(border)
                .child(modes_section(view, agent, &mode, &modes, cx))
        }))
        .child(foot)
        .into_any_element()
}

/// 模式那一块（第六版 `.modes`）：一排图标（悬停看名字），下面现在的模式和说明。
fn modes_section(
    view: &WeakEntity<ChatView>,
    agent: fr_core::agent::Agent,
    current: &str,
    modes: &[&'static picker::ModeInfo],
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let (fg, muted) = (theme.foreground, theme.muted_foreground);
    // 叠在弹层底色上的深浅：弹层和侧栏底色不一样，不用实色
    let (track, on) = (fg.opacity(0.06), fg.opacity(0.1));
    let about = tr(picker::mode_about(agent, current)).to_string();
    let name = match picker::mode_info(current) {
        Some(info) => tr(info.name).to_string(),
        None => current.to_string(),
    };
    let segs = h_flex()
        .p(px(2.))
        .rounded(px(9.))
        .bg(track)
        .children(modes.iter().map(|info| {
            let picked = info.id == current;
            let (view, id, name) = (view.clone(), info.id, tr(info.name));
            h_flex()
                .id(SharedString::from(format!("chat-mode-{id}")))
                .flex_1()
                .h(px(28.))
                .justify_center()
                .rounded(px(7.))
                .text_color(if picked { fg } else { muted })
                .when(picked, |el| el.bg(on))
                .when(!picked, |el| {
                    el.cursor_pointer()
                        .hover(|s| s.text_color(fg))
                        .on_click(move |_, _, cx| {
                            view.update(cx, |this, cx| {
                                let set = Set {
                                    mode: Some(id.to_string()),
                                    ..Default::default()
                                };
                                this.set(set, cx);
                                cx.notify();
                            })
                            .ok();
                        })
                })
                .child(Icon::new(info.icon).size(px(16.)))
                .tooltip(move |window, cx| ui::tip(name, window, cx))
        }));
    v_flex()
        .w_full()
        .child(
            div()
                .mb(px(7.))
                .text_size(fonts::chat_px(12.5))
                .text_color(muted)
                .child(tr("模式")),
        )
        .child(segs)
        .child(div().mt(px(9.)).text_size(fonts::chat_px(14.)).child(name))
        .child(
            div()
                .min_h(px(38.))
                .text_size(fonts::chat_px(12.5))
                .line_height(relative(1.5))
                .text_color(muted)
                .child(about),
        )
}

#[cfg(test)]
mod tests {
    // 不整个引进来：界面库里也有一个叫 test 的属性宏，会顶掉标准的 #[test]
    use super::{ChoiceKind, choice_label, limit_label};

    #[test]
    fn 选项的说法() {
        assert_eq!(choice_label(ChoiceKind::Allow, "", false), "批准");
        assert!(choice_label(ChoiceKind::Always, "npm test", false).contains("npm test"));
        let long = "a".repeat(100);
        assert!(
            choice_label(ChoiceKind::Session, &long, false)
                .chars()
                .count()
                < 80
        );
        assert_eq!(limit_label("5h"), "5 小时");
    }
}
