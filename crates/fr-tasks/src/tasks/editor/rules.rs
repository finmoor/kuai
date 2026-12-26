//! 「运行规则」一页：等不等、重试几次、哪些自动回答。只有 AI 程序会问人、有额度。

use fr_core::i18n::{sentences, tr, trc};
use fr_core::rules::{Do, On, Rule};
use fr_core::tf;
use fr_front::task_edit::{AskChoice, RulesDraft, Unit, asks};
use fr_ui::{fonts, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{TaskEditor, fixed, text};

/// 填到哪了，见 [`RulesDraft`]。
pub(super) struct RulesForm {
    /// 输入框以外的几样；三个数、自动回答在下面
    now: RulesDraft,
    wait: Entity<InputState>,
    times: Entity<InputState>,
    every: Entity<InputState>,
    answers: Vec<Answer>,
}

/// 一条自动回答。
struct Answer {
    rule: Rule,
    asked: Entity<InputState>,
    /// 回复的内容；拒绝时对程序说的没有框，照原样留着
    reply: Entity<InputState>,
    _heard: [Subscription; 2],
}

impl RulesForm {
    pub(super) fn new(
        draft: RulesDraft,
        window: &mut Window,
        cx: &mut Context<TaskEditor>,
    ) -> Self {
        let answers = (draft.answers.iter())
            .map(|rule| Answer::new(rule.clone(), window, cx))
            .collect();
        Self {
            wait: field(&draft.wait, window, cx),
            times: field(&draft.times, window, cx),
            every: field(&draft.every, window, cx),
            answers,
            now: draft,
        }
    }

    pub(super) fn fields(&self) -> [&Entity<InputState>; 3] {
        [&self.wait, &self.times, &self.every]
    }

    pub(super) fn draft(&self, cx: &App) -> RulesDraft {
        let text = |input: &Entity<InputState>| input.read(cx).value().to_string();
        RulesDraft {
            wait: text(&self.wait),
            times: text(&self.times),
            every: text(&self.every),
            answers: (self.answers.iter())
                .map(|one| Rule {
                    r#match: text(&one.asked),
                    text: text(&one.reply),
                    ..one.rule.clone()
                })
                .collect(),
            ..self.now.clone()
        }
    }
}

fn field(value: &str, window: &mut Window, cx: &mut Context<TaskEditor>) -> Entity<InputState> {
    let state = cx.new(|cx| InputState::new(window, cx));
    if !value.is_empty() {
        let value = value.to_string();
        state.update(cx, |state, cx| state.set_value(value, window, cx));
    }
    state
}

impl Answer {
    fn new(rule: Rule, window: &mut Window, cx: &mut Context<TaskEditor>) -> Answer {
        let asked = field(&rule.r#match, window, cx);
        let reply = field(&rule.text, window, cx);
        let hint = tr("回复内容");
        reply.update(cx, |state, cx| state.set_placeholder(hint, window, cx));
        let example = example(rule.on);
        asked.update(cx, |state, cx| state.set_placeholder(example, window, cx));
        let heard = [&asked, &reply].map(|input| {
            cx.subscribe(input, |this: &mut TaskEditor, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.miss = None;
                    cx.notify();
                }
            })
        });
        Answer {
            rule,
            asked,
            reply,
            _heard: heard,
        }
    }

    /// 换了答法：原来写的话不留。
    fn answer(&mut self, one: Do, window: &mut Window, cx: &mut App) {
        self.rule.r#do = one;
        self.reply
            .update(cx, |state, cx| state.set_value("", window, cx));
    }
}

/// 匹配框里的灰字。
fn example(on: On) -> String {
    let ask = asks().into_iter().find(|ask| ask.id == on);
    ask.map(|ask| ask.example).unwrap_or_default()
}

impl TaskEditor {
    pub(super) fn render_rules(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let ai = self.job.is_empty();
        let draft = self.rules.draft(cx);
        let mut lines: Vec<AnyElement> = Vec::new();
        if ai {
            lines.push(self.render_wait(&draft, cx));
            let stop = Self::segmented(
                "task-rule-quota",
                vec![
                    (false, tr("等待重置后继续").to_string()),
                    (true, tr("结束本次运行").to_string()),
                ],
                &draft.stop,
                false,
                cx,
                |this, stop, _, _| this.rules.now.stop = stop,
            );
            lines.push(Self::line(
                tr("额度用完"),
                stop.into_any_element(),
                None,
                cx,
            ));
        }
        lines.push(self.render_retry(&draft, cx));
        lines.push(self.render_keep(ai, cx));
        let notify = Checkbox::new("task-notify")
            .flex_1()
            .min_w_0()
            .label(tr("完成时通知"))
            .checked(self.notify_done)
            .on_click(cx.listener(|this, on: &bool, _, cx| {
                this.notify_done = *on;
                cx.notify();
            }));
        let always = match ai {
            true => tr("等待确认、启动失败时总会通知。"),
            false => tr("运行失败时总会通知。"),
        };
        lines.push(Self::line(
            trc("选项", "通知"),
            notify.into_any_element(),
            Some(always.into()),
            cx,
        ));
        let mut out = vec![fixed(v_flex().gap(px(8.)).children(lines))];
        if ai {
            out.push(fixed(self.render_answers(cx)));
        }
        out
    }

    /// 等待回答：一直等，或者到时限就结束。
    fn render_wait(&self, draft: &RulesDraft, cx: &mut Context<Self>) -> AnyElement {
        let limited = Self::segmented(
            "task-rule-wait",
            vec![
                (false, tr("一直等待").to_string()),
                (true, tr("限时").to_string()),
            ],
            &draft.limited,
            false,
            cx,
            |this, limited, _, _| this.rules.now.limited = limited,
        );
        let units = Unit::ALL
            .map(|unit| (unit, unit.label().to_string(), true))
            .into();
        let unit = Self::drop("task-rule-unit", units, draft.unit, false, cx, {
            |this, unit| this.rules.now.unit = unit
        });
        let control = inline()
            .child(limited)
            .when(draft.limited, |row| {
                row.child(count(&self.rules.wait, tr("限时"))).child(unit)
            })
            .into_any_element();
        let note = Some(draft.wait_note()).filter(|note| !note.is_empty());
        Self::line(tr("等待回答"), control, note, cx)
    }

    fn render_retry(&self, draft: &RulesDraft, cx: &mut Context<Self>) -> AnyElement {
        let retry = Self::segmented(
            "task-rule-retry",
            vec![
                (false, tr("不重试").to_string()),
                (true, tr("重试").to_string()),
            ],
            &draft.retry,
            false,
            cx,
            |this, retry, _, _| this.rules.now.retry = retry,
        );
        let control = inline()
            .child(retry)
            .when(draft.retry, |row| {
                row.child(count(&self.rules.times, tr("重试次数")))
                    .child(Self::note(tr("次，间隔"), cx))
                    .child(count(&self.rules.every, tr("重试间隔")))
                    .child(Self::note(trc("单位", "分钟"), cx))
            })
            .into_any_element();
        Self::line(tr("运行失败"), control, None, cx)
    }

    /// 交互的 AI 程序闲置久了由 kuaid 结束，不按「保留会话」结束。
    fn render_keep(&self, ai: bool, cx: &mut Context<Self>) -> AnyElement {
        let label = match ai {
            true => tr("保留会话"),
            false => tr("保留输出"),
        };
        if ai && self.stays(cx) {
            let mut said =
                tr("回答完闲置 10 分钟后结束程序，仅保留最终画面，可在运行记录中继续对话。")
                    .to_string();
            if self.keep > 0 {
                let kept = tf!("等待回答的最多保留 {n} 个，较早的将结束。", n = self.keep);
                said = sentences([said.as_str(), kept.as_str()]);
            }
            let said = Self::note(said, cx).flex_1().min_w_0().py(px(3.));
            let said = said.into_any_element();
            return Self::line(label, said, None, cx);
        }
        let mut keeps = vec![1u32, 3, 10, 0];
        if !keeps.contains(&self.keep) {
            keeps.push(self.keep);
        }
        let items = (keeps.into_iter())
            .map(|keep| (keep, text::keep(keep), true))
            .collect();
        let button = Self::drop("task-keep", items, self.keep, false, cx, |this, keep| {
            this.keep = keep
        });
        let note = ai.then(|| tr("较早的会话将结束，仅保留最终画面。").to_string());
        Self::line(label, button.into_any_element(), note, cx)
    }

    fn add_answer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let first = asks().remove(0);
        let rule = Rule {
            on: first.id,
            r#match: String::new(),
            r#do: first.answers[0].id,
            text: String::new(),
        };
        let one = Answer::new(rule, window, cx);
        one.asked.update(cx, |state, cx| state.focus(window, cx));
        self.rules.answers.push(one);
        self.miss = None;
        cx.notify();
    }

    fn render_answers(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (border, second, dim) = (
            theme.border,
            theme.secondary,
            theme.muted_foreground.opacity(0.8),
        );
        let asks = asks();
        let rows: Vec<AnyElement> = (self.rules.answers.iter().enumerate())
            .map(|(at, one)| self.render_answer(at, one, &asks, cx))
            .collect();
        let add = Button::new("task-add-answer")
            .small()
            .secondary()
            .icon(ui::icon(IconName::Plus))
            .label(tr("添加规则"))
            .on_click(cx.listener(|this, _, window, cx| this.add_answer(window, cx)));
        v_flex()
            .gap(px(6.))
            .child(
                h_flex()
                    .gap(px(6.))
                    .child(Self::label(tr("自动回答"), cx).flex_none())
                    .when(!rows.is_empty(), |row| {
                        let note = tr("「拒绝」优先，其余自上而下匹配；均未匹配时等待回答");
                        row.child(
                            ui::clipped("task-answers-note", note)
                                .flex_shrink(1.)
                                .text_xs()
                                .text_color(dim),
                        )
                    })
                    .child(div().flex_1())
                    .child(add),
            )
            .when(!rows.is_empty(), |part| {
                part.child(
                    v_flex()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(border)
                        .bg(second.opacity(0.45))
                        .children(rows),
                )
            })
            .into_any_element()
    }

    /// 一条：问的是什么、匹配的字、怎么答。
    fn render_answer(
        &self,
        at: usize,
        one: &Answer,
        asks: &[AskChoice],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ask = (asks.iter())
            .find(|ask| ask.id == one.rule.on)
            .unwrap_or(&asks[0]);
        let items = (asks.iter())
            .map(|ask| (ask.id, ask.name.to_string(), true))
            .collect();
        let firsts: Vec<_> = (asks.iter())
            .map(|ask| (ask.id, ask.answers[0].id))
            .collect();
        let on = Self::drop_in(
            Button::new(("task-answer-on", at))
                .secondary()
                .min_w(px(96.)),
            items,
            one.rule.on,
            cx,
            move |this, on, window, cx| {
                let first = firsts.iter().find(|(id, _)| *id == on).map(|(_, one)| *one);
                if let Some(one) = this.rules.answers.get_mut(at)
                    && one.rule.on != on
                {
                    one.rule.on = on;
                    let hint = example(on);
                    one.asked
                        .update(cx, |state, cx| state.set_placeholder(hint, window, cx));
                    one.answer(first.unwrap_or(one.rule.r#do), window, cx);
                }
            },
        );
        let items = (ask.answers.iter())
            .map(|say| (say.id, say.name.to_string(), true))
            .collect();
        let say = Self::drop_in(
            Button::new(("task-answer-do", at))
                .secondary()
                .min_w(px(96.)),
            items,
            one.rule.r#do,
            cx,
            move |this, say, window, cx| {
                if let Some(one) = this.rules.answers.get_mut(at)
                    && one.rule.r#do != say
                {
                    one.answer(say, window, cx);
                }
            },
        );
        let input = |state: &Entity<InputState>, label: SharedString| {
            div()
                .flex_1()
                .min_w_0()
                .child(Input::new(state).small().aria_label(label))
        };
        let border = cx.theme().border;
        h_flex()
            .gap(px(8.))
            .px(px(8.))
            .py(px(7.))
            .when(at > 0, |row| row.border_t_1().border_color(border))
            .child(div().flex_none().child(on))
            .child(
                input(&one.asked, ask.example.clone().into())
                    .when(ask.code, |field| field.font_family(fonts::mono())),
            )
            .child(div().flex_none().child(say))
            .when(one.rule.r#do == Do::Reply, |row| {
                row.child(input(&one.reply, tr("回复内容").into()))
            })
            .child(
                ui::icon_button(("task-answer-drop", at), IconName::X, false, (24., 13.), cx)
                    .test_support()
                    .aria_label(tr("删除"))
                    .tooltip(|window, cx| ui::tip(tr("删除"), window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.rules.answers.remove(at);
                        this.miss = None;
                        cx.notify();
                    })),
            )
            .into_any_element()
    }
}

/// 一行里的几样，放不下折行。
fn inline() -> Div {
    h_flex().min_w_0().flex_wrap().gap(px(8.))
}

/// 填数的小框。
fn count(state: &Entity<InputState>, label: &'static str) -> Div {
    div().w(px(52.)).child(
        Input::new(state)
            .small()
            .text_align(TextAlign::Center)
            .aria_label(label),
    )
}
