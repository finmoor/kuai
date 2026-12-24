//! 打开着的一次运行（同网页 `TaskRun.tsx`）：顶上一条；左边是各步的结果，放不下时是顶上换行的一排；右边是点着
//! 的那一步：运行内容是它的终端、接着聊的对话、结束后存下的画面，别的步骤是输出。没设步骤的没有左边一栏。
//!
//! 各步怎么样、先看哪一步、提醒什么由 [`fr_front::task_run`] 算。

use std::time::Duration;

use fr_core::files::human_size;
use fr_core::i18n::tr;
use fr_core::steps::StepOutput;
use fr_core::tasks::{Run, RunState, Task as TaskDef};
use fr_core::tf;
use fr_front::task_run::{self, AnswerView, RunStep};
use fr_front::tasks as front;
use fr_term::term_board::TermId;
use fr_ui::machines::own_entry;
use fr_ui::{runner, ui};
use gpui_kit::assets::IconName;
use gpui_kit::base::{ObservedElement, SelectableText, TextSelectionHandle};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::super::{host_now, text};
use super::{
    HEAD_HEIGHT, TaskPage, TaskPageEvent, kept_worktree, link_text, own_chat, place_name,
    run_state, talk_id, tone_color,
};

/// 窄于这么多，左边一栏改成顶上一排
const RAIL: f32 = 820.;
const RAIL_WIDTH: f32 = 252.;
/// 正在做的一步隔这么久再读一遍它的输出
const STEP_TICK: Duration = Duration::from_millis(1500);

/// 各步排在顶上；头一次画、还没量过的（0）先当放得下。
fn slim(width: f32) -> bool {
    width > 0. && width < RAIL
}

/// 看着第几步（连着运行内容数）。没挑过的跟着走，已经在看运行内容的不跳开。
pub(super) struct Look {
    machine: String,
    run: String,
    at: usize,
    picked: bool,
    /// 看着的是运行内容
    core: bool,
}

/// 看着的那一步的输出。
pub(super) struct StepShown {
    machine: String,
    run: String,
    index: u32,
    /// 读的时候它还在做：隔一会儿再读
    busy: bool,
    got: Option<Result<StepOutput, String>>,
    /// 没连着，没读成：连上了再读
    again: bool,
    scroll: ScrollHandle,
    /// 选中的字
    picked: TextSelectionHandle,
    _load: Option<Task<()>>,
}

impl StepShown {
    fn is(&self, machine: &str, run: &str, index: u32) -> bool {
        self.machine == machine && self.run == run && self.index == index
    }

    /// 停在最底下：来了新的跟着滚。
    fn at_bottom(&self) -> bool {
        self.scroll.offset().y <= -self.scroll.max_offset().y + px(4.)
    }
}

impl TaskPage {
    /// 一次运行的各步，连着运行内容；没设步骤的是空的。
    pub(super) fn steps_of(
        &self,
        machine: &str,
        task: &TaskDef,
        run: &Run,
        cx: &App,
    ) -> Vec<RunStep> {
        if run.steps.is_empty() {
            return Vec::new();
        }
        let board = self.board.read(cx);
        let live = (self.app.read(cx).task_book(machine)).is_some_and(|book| book.live);
        let state = run_state(run, machine, live, board);
        let talk = own_chat(run, machine)
            .and_then(|id| board.row(&id))
            .and_then(|row| row.talk.map(|brief| brief.status));
        let kit = self.kit(machine, cx);
        let program = front::program_name(&kit, task);
        task_run::run_steps(&kit, task, run, state, talk, &program)
    }

    /// 右边是运行内容，不是别的一步的输出。
    pub(super) fn on_core(&self) -> bool {
        self.look.as_ref().is_none_or(|look| look.core)
    }

    /// 看着的那一步跟上运行到哪了；返回看着的是不是运行内容。
    pub(super) fn sync_look(
        &mut self,
        machine: &str,
        run: &Run,
        steps: &[RunStep],
        cx: &mut Context<Self>,
    ) -> bool {
        if steps.is_empty() {
            self.look = None;
            self.step = None;
            return true;
        }
        let core = (steps.iter().position(|one| one.part == "run")).unwrap_or_default();
        let first = task_run::first_look(run, steps) as usize;
        let old = (self.look.take()).filter(|look| look.machine == machine && look.run == run.id);
        // 已经在看运行内容的不跳开；一打开什么都还没开始的不算
        let begun = steps[core].state != "wait";
        let (at, picked) = match old {
            Some(look) if look.picked || look.at == core && begun => (look.at, look.picked),
            // 从「搜索对话」来的看对话
            _ if self.find_next.is_some() => (core, true),
            _ => (first, false),
        };
        let at = at.min(steps.len() - 1);
        self.look = Some(Look {
            machine: machine.to_string(),
            run: run.id.clone(),
            at,
            picked,
            core: at == core,
        });
        match at == core {
            true => self.step = None,
            false => self.sync_step(machine, &run.id, &steps[at], cx),
        }
        at == core
    }

    /// 点了一步。
    fn pick_step(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(look) = &mut self.look {
            (look.at, look.picked) = (at, true);
        }
        self.sync_run(window, cx);
        self.focus_run(window, cx);
        cx.notify();
    }

    /// 读那一步的输出：正在做的隔一会儿再读，读过的不再读。
    fn sync_step(&mut self, machine: &str, run: &str, step: &RunStep, cx: &mut Context<Self>) {
        let Some(index) = step.index.filter(|_| step.output) else {
            self.step = None;
            return;
        };
        let busy = step.state == "busy";
        let old = (self.step.take()).filter(|shown| shown.is(machine, run, index));
        if let Some(old) = old {
            if old.busy == busy && !old.again {
                self.step = Some(old);
                return;
            }
            self.step = Some(StepShown {
                busy,
                again: false,
                ..old
            });
        } else {
            self.step = Some(StepShown {
                machine: machine.to_string(),
                run: run.to_string(),
                index,
                busy,
                got: None,
                again: false,
                scroll: ScrollHandle::new(),
                picked: TextSelectionHandle::new("", cx),
                _load: None,
            });
        }
        let (machine, run) = (machine.to_string(), run.to_string());
        let load = cx.spawn(async move |this, cx| {
            loop {
                let ask = this.update(cx, |this, cx| {
                    let ask = this.app.read(cx).task_step(&machine, &run, index);
                    if let (None, Some(shown)) = (&ask, &mut this.step) {
                        shown.again = true;
                    }
                    ask
                });
                let Ok(Some(ask)) = ask else {
                    return;
                };
                let got = ask.await;
                let more = this.update(cx, |this, cx| {
                    let live = this.app.read(cx).live_conn(&machine).is_some();
                    let shown = (this.step.as_mut()).filter(|one| one.is(&machine, &run, index))?;
                    let follow = shown.got.is_none() || shown.at_bottom();
                    match got {
                        Ok(got) => shown.got = Some(Ok(got)),
                        // 读到过的留着
                        Err(_) if matches!(shown.got, Some(Ok(_))) => shown.again = !live,
                        Err(err) => {
                            shown.got = Some(Err(format!("{err:#}")));
                            shown.again = !live;
                        }
                    }
                    if follow {
                        shown.scroll.scroll_to_bottom();
                    }
                    cx.notify();
                    (shown.busy && !shown.again).then_some(())
                });
                if !matches!(more, Ok(Some(()))) {
                    return;
                }
                cx.background_executor().timer(STEP_TICK).await;
            }
        });
        if let Some(shown) = &mut self.step {
            shown._load = Some(load);
        }
    }

    /// 打开着的一次运行：顶上一条（「←」回到任务、什么时候的运行、状态、用时和位置，能做的几样），要提醒的
    /// 一句，再下面左边是各步，右边是点着的那一步。
    pub(super) fn render_run(
        &self,
        machine: &str,
        task: &TaskDef,
        run: &Run,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, secondary, bg, fg) = (
            theme.muted_foreground,
            theme.border,
            theme.secondary,
            theme.background,
            theme.foreground,
        );
        let app = self.app.read(cx);
        let board = self.board.read(cx);
        let book = app.task_book(machine);
        let live = book.is_some_and(|book| book.live);
        let clock = book.and_then(|book| book.file.clock.clone());
        let now = clock.as_ref().map(host_now).unwrap_or_default();
        let host = app.machine_name(machine);
        let windows = app.machine(machine).is_some_and(|m| m.windows);
        let repo = place_name(app, machine, windows, task);
        let place = match task.in_task_dir() {
            true => text::task_dir(&task.dir).into(),
            false => repo.clone(),
        };
        let state = run_state(run, machine, live, board);
        let color = tone_color(front::tone_of(state), cx);
        let meta = match front::elapsed(task, run, state) {
            took if took.is_empty() => format!("{host} / {place}"),
            took => format!("{took} · {host} / {place}"),
        };
        let back = h_flex()
            .id("task-run-back")
            .test_support()
            .aria_label(tr("回到任务"))
            .flex_shrink(1.)
            .min_w(px(60.))
            .gap(px(4.))
            .px(px(6.))
            .h(px(26.))
            .rounded(px(6.))
            .cursor_pointer()
            .text_color(muted)
            .hover(|s| s.bg(secondary).text_color(fg))
            .child(Icon::new(IconName::ArrowLeft).size(px(14.)))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .child(task.name.clone()),
            )
            .tooltip(|window, cx| ui::tip(tr("回到任务"), window, cx))
            .on_click(cx.listener(|this, _, window, cx| this.close_run(window, cx)));
        // 结束了、接着聊的对话还在：和开着的终端一样，下面是它，顶上有转为普通会话、结束
        let ended = run.ended.is_some();
        let chatting = ended && own_chat(run, machine).is_some_and(|id| board.row(&id).is_some());
        let open = chatting || run.enterable(state);
        // 结束了的：存下的画面和对话能切换着看
        let switch = (ended && !open && self.on_core() && run.switches())
            .then(|| self.wants_talk(machine, run, cx));
        // 没选仓库的：会话页按仓库分组，放不进去，运行只在这里看
        let can_detach = open && !task.in_task_dir() && task_run::is_ai(task, run);
        let moves: SharedString = match (chatting, task.stays()) {
            (true, _) => tf!("对话将移至会话页的「{repo}」", repo = repo.to_string()),
            // AI 任务没有「保留会话」，是闲置结束
            (false, true) => tf!(
                "终端将移至会话页的「{repo}」，不再自动结束",
                repo = repo.to_string()
            ),
            (false, false) => tf!(
                "终端将移至会话页的「{repo}」，不再计入「保留会话」",
                repo = repo.to_string()
            ),
        }
        .into();
        let cancel = task_run::cancel(run);
        let answers = task_run::answers(run, clock.as_ref());
        let chip = h_flex()
            .flex_none()
            .gap(px(5.))
            .text_xs()
            .text_color(color)
            .child(state_dot(state, color))
            .child(state.label());
        let head = h_flex()
            .flex_none()
            .h(px(HEAD_HEIGHT))
            .px(px(12.))
            .gap(px(10.))
            .border_b_1()
            .border_color(border)
            .child(back)
            .child(div().flex_none().w(px(1.)).h(px(16.)).bg(border))
            .child(
                div()
                    .flex_none()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(text::when(&run.at, &now)),
            )
            .child(chip)
            .child(
                ui::clipped("task-run-meta", meta)
                    .flex_1()
                    .text_xs()
                    .text_color(muted),
            )
            .children(
                runner::mark_on(self.app.read(cx), machine, run.runner.as_ref())
                    .map(|mark| runner::tag("task-run-in", &mark, window, cx)),
            )
            .when(!answers.is_empty(), |head| {
                head.child(render_answers(answers))
            })
            .children(switch.map(|chat| {
                let (icon, tip) = match chat {
                    true => (IconName::SquareTerminal, tr("切换到终端")),
                    false => (IconName::MessageSquare, tr("切换到对话")),
                };
                ui::head_button("task-run-talk", icon, false, cx)
                    .test_support()
                    .aria_label(tip)
                    .tooltip(move |window, cx| ui::tip(tip, window, cx))
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_talk(window, cx)))
            }))
            .when(can_detach, |head| {
                head.child(
                    Button::new("task-run-detach")
                        .small()
                        .icon(ui::icon(IconName::SquareArrowOutUpRight))
                        .label(tr("转为普通会话"))
                        .tooltip(moves)
                        .disabled(!live)
                        .on_click(cx.listener(|this, _, window, cx| this.detach_run(window, cx))),
                )
            })
            .when(matches!(cancel, "run" | "after"), |head| {
                head.child(
                    Button::new("task-run-stop")
                        .small()
                        .icon(ui::icon(IconName::Close))
                        .label(match cancel {
                            "run" => tr("取消运行"),
                            _ => tr("停止步骤"),
                        })
                        .disabled(!live)
                        .on_click(self.stop(machine, run, cx)),
                )
            })
            .when(open, |head| {
                head.child(
                    Button::new("task-run-end")
                        .small()
                        .icon(ui::icon(IconName::Square))
                        .label(tr("结束"))
                        .disabled(!live)
                        .on_click(cx.listener(|this, _, window, cx| this.end_run(window, cx))),
                )
            });
        let notice = task_run::notice(run, state, clock.as_ref());
        let notice = (!notice.is_empty()).then(|| {
            let retry = (cancel == "retry").then(|| {
                link_text("task-run-unretry", tr("取消重试"), cx.theme().primary)
                    .on_click(self.stop(machine, run, cx))
            });
            render_notice(notice, retry, cx)
        });
        let steps = self.steps_of(machine, task, run, cx);
        let look = (self.look.as_ref()).map_or(0, |look| look.at);
        let view = match steps.get(look).filter(|step| step.part != "run") {
            Some(step) => self.render_output(&host, step, cx),
            None => self.render_core(machine, task, run, &steps, state, window, cx),
        };
        // 运行内容有终端、对话、画面可看
        let seen = open || ended && (run.screen || run.talk().is_some());
        let body = match (steps.is_empty(), slim(self.width.get())) {
            (true, _) => v_flex(),
            (_, true) => v_flex().child(self.render_strip(&steps, look, seen, cx)),
            (_, false) => div()
                .flex()
                .flex_row()
                .child(self.render_rail(&steps, look, seen, cx)),
        };
        v_flex()
            .relative()
            .size_full()
            .bg(bg)
            .child(self.gauge(cx))
            .child(head)
            .children(notice)
            .child(body.flex_1().min_w_0().min_h_0().child(view))
            .into_any_element()
    }

    /// 量这一页有多宽；排法要换的等这一帧画完再画一次。
    fn gauge(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (width, page) = (self.width.clone(), cx.entity().downgrade());
        canvas(
            move |bounds, window, cx| {
                let now = f32::from(bounds.size.width);
                if slim(width.replace(now)) != slim(now) {
                    window.defer(cx, move |_, cx| {
                        page.update(cx, |_, cx| cx.notify()).ok();
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    /// 停下运行前后的步骤、等着的重试。
    pub(super) fn stop(
        &self,
        machine: &str,
        run: &Run,
        cx: &Context<Self>,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static + use<> {
        let (machine, run, page) = (machine.to_string(), run.id.clone(), cx.weak_entity());
        move |_, _, cx| {
            cx.stop_propagation();
            page.update(cx, |page, cx| {
                (page.app).update(cx, |app, cx| app.cancel_task_wait(&machine, &run, cx));
            })
            .ok();
        }
    }

    /// 各步的结果，左边一栏。看得到东西的点得开。`seen`：运行内容有终端、对话、画面可看。
    fn render_rail(
        &self,
        steps: &[RunStep],
        look: usize,
        seen: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, danger) = (theme.muted_foreground, theme.border, theme.danger);
        let (hover, picked) = (theme.list_hover, theme.list_active);
        let mut rail = v_flex().px(px(8.)).pt(px(4.)).pb(px(12.));
        let mut part = "";
        for (ix, step) in steps.iter().enumerate() {
            if part != step.part {
                part = &step.part;
                rail = rail.child(
                    div()
                        .px(px(10.))
                        .pt(px(10.))
                        .pb(px(4.))
                        .text_size(ui::text_px(12.))
                        .text_color(muted)
                        .child(step.part_name.clone()),
                );
            }
            let (can, on) = (opens(step, seen), ix == look);
            let quiet = matches!(step.state.as_str(), "wait" | "skip");
            let said = step.text.clone();
            let words = v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(1.))
                .child(
                    step_name(("task-step-name", ix), step, 13.5, 12.5)
                        .line_height(px(20.))
                        .when(quiet, |name| name.text_color(muted)),
                )
                .when(!said.is_empty(), |words| {
                    words.child(
                        ui::clamped(("task-step-said", ix), said, 2)
                            .text_size(ui::text_px(12.))
                            .line_height(px(17.))
                            .text_color(match step.state.as_str() {
                                "fail" => danger,
                                _ => muted,
                            }),
                    )
                });
            let main = h_flex()
                .flex_1()
                .min_w_0()
                .items_start()
                .gap(px(9.))
                .pl(px(10.))
                .pr(px(8.))
                .py(px(7.))
                .child(sign(("task-step-sign", ix), step, cx))
                .child(words);
            let row = h_flex()
                .id(("task-step", ix))
                .test_support()
                .aria_label(step_label(step))
                .aria_selected(on)
                .items_start()
                .min_h(px(34.))
                .rounded(px(8.))
                .when(on, |row| row.bg(picked))
                .when(can, |row| {
                    row.cursor_pointer()
                        .when(!on, |row| row.hover(|s| s.bg(hover)))
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.pick_step(ix, window, cx)),
                        )
                })
                .child(main)
                .when(!step.url.is_empty(), |row| {
                    let url = step.url.clone();
                    row.child(
                        ui::icon_button(
                            ("task-step-link", ix),
                            IconName::ExternalLink,
                            false,
                            (24., 13.),
                            cx,
                        )
                        .mt(px(5.))
                        .mr(px(6.))
                        .test_support()
                        .aria_label(tr("在浏览器中打开"))
                        .tooltip(|window, cx| ui::tip(tr("在浏览器中打开"), window, cx))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            cx.open_url(&url);
                        }),
                    )
                });
            rail = rail.child(row);
        }
        div()
            .flex_none()
            .relative()
            .w(px(RAIL_WIDTH))
            .h_full()
            .border_r_1()
            .border_color(border)
            .child(
                div()
                    .id("task-steps")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.rail)
                    .child(rail),
            )
            .vertical_scrollbar(&self.rail)
            .into_any_element()
    }

    /// 各步的结果，顶上换行的一排。
    fn render_strip(
        &self,
        steps: &[RunStep],
        look: usize,
        seen: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let (hover, picked, dim) = (theme.list_hover, theme.list_active, ui::tones(cx).dim);
        let mut line = h_flex().flex_1().min_w_0().flex_wrap().gap(px(2.));
        for (ix, step) in steps.iter().enumerate() {
            if ix > 0 {
                line = line.child(
                    Icon::new(IconName::ChevronRight)
                        .size(px(12.))
                        .flex_none()
                        .text_color(dim),
                );
            }
            let (can, on) = (opens(step, seen), ix == look);
            let quiet = matches!(step.state.as_str(), "wait" | "skip");
            let tip: SharedString = step_label(step).into();
            line = line.child(
                h_flex()
                    .id(("task-step", ix))
                    .test_support()
                    .aria_label(tip.clone())
                    .aria_selected(on)
                    .min_w_0()
                    .max_w(px(200.))
                    .h(px(28.))
                    .px(px(8.))
                    .gap(px(6.))
                    .rounded(px(7.))
                    .when(quiet, |one| one.text_color(muted))
                    .when(on, |one| one.bg(picked))
                    .when(can, |one| {
                        one.cursor_pointer()
                            .when(!on, |one| one.hover(|s| s.bg(hover)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.pick_step(ix, window, cx)
                            }))
                    })
                    .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                    .child(sign(("task-step-sign", ix), step, cx))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(ui::text_px(if step.code { 12. } else { 13. }))
                            .when(step.code, |name| name.font_family(fr_ui::fonts::mono()))
                            .child(step.name.clone()),
                    ),
            );
        }
        let links = (steps.iter().enumerate())
            .filter(|(_, step)| !step.url.is_empty())
            .map(|(ix, step)| {
                let (url, said) = (step.url.clone(), link_said(step));
                Button::new(("task-step-link", ix))
                    .small()
                    .flex_shrink(1.)
                    .min_w_0()
                    .max_w(px(220.))
                    .icon(ui::icon(IconName::ExternalLink))
                    .label(said.clone())
                    .tooltip(said)
                    .on_click(move |_, _, cx| cx.open_url(&url))
            });
        h_flex()
            .flex_none()
            .gap(px(8.))
            .px(px(10.))
            .py(px(6.))
            .border_b_1()
            .border_color(border)
            .child(line)
            .children(links)
            .into_any_element()
    }

    /// 一步的输出；没有输出的居中写它的结果。
    fn render_output(
        &self,
        host: &SharedString,
        step: &RunStep,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, danger, bg) = (
            theme.muted_foreground,
            theme.border,
            theme.danger,
            theme.background,
        );
        if !step.output {
            let bad = step.state == "fail";
            let said = match step.text.is_empty() {
                true => step.label.clone(),
                false => step.text.clone(),
            };
            return centered(if bad { danger } else { muted }, said);
        }
        let (shown, got) = match self.step.as_ref().map(|shown| (shown, &shown.got)) {
            Some((shown, Some(Ok(got)))) => (shown, got),
            Some((_, Some(Err(err)))) => return centered(danger, err.clone()),
            Some((shown, None)) if shown.again => {
                return unplugged(muted, tf!("{host} 未连接。", host = host.to_string()));
            }
            _ => return centered(muted, tr("正在读取…").to_string()),
        };
        let output = got.output.trim_end_matches('\n');
        let head = match (got.cut, step.code) {
            (0, true) => format!("$ {}", step.name),
            (0, false) => String::new(),
            (cut, _) => tf!("输出过长，前 {size} 未保存", size = human_size(cut)),
        };
        let tail = match output.ends_with(&step.end) {
            true => "",
            false => step.end.as_str(),
        };
        let run = |order: u64, id: &'static str, text: &str| {
            SelectableText::with_handle(id, shown.picked.clone(), text.to_string())
                .document_order(order)
        };
        let last = (output.lines().last()).filter(|_| tail.is_empty());
        let said = last.unwrap_or(tail).to_string();
        let text = v_flex()
            .w_full()
            .gap(px(10.))
            .when(!head.is_empty(), |col| {
                col.child(div().text_color(muted).child(run(0, "step-head", &head)))
            })
            .when(!output.is_empty(), |col| {
                col.child(run(1, "step-text", output))
            })
            .when(!tail.is_empty(), |col| {
                col.child(div().text_color(danger).child(run(2, "step-tail", tail)))
            });
        framed(border, bg)
            .child(
                div()
                    .id("task-step-output")
                    .test_support()
                    .aria_label(said)
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&shown.scroll)
                    .pt(px(10.))
                    .pb(px(12.))
                    .pl(px(16.))
                    .pr(px(12.))
                    .whitespace_normal()
                    .font_family(fr_ui::fonts::mono())
                    .text_size(ui::text_px(13.))
                    .line_height(relative(1.55))
                    .child(text),
            )
            .vertical_scrollbar(&shown.scroll)
            .into_any_element()
    }

    /// 运行内容：开着的是它的终端（或接着聊的对话），结束了的是存下的画面，还没轮到、没开起来的写一句。
    #[allow(clippy::too_many_arguments)]
    fn render_core(
        &self,
        machine: &str,
        task: &TaskDef,
        run: &Run,
        steps: &[RunStep],
        state: RunState,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, primary, danger, bg) = (
            theme.muted_foreground,
            theme.border,
            theme.primary,
            theme.danger,
            theme.background,
        );
        let host = self.app.read(cx).machine_name(machine).to_string();
        let live = (self.app.read(cx).task_book(machine)).is_some_and(|book| book.live);
        let ended = run.ended.is_some();
        let chat = (self.chat.as_ref()).filter(|chat| match ended {
            true => own_chat(run, machine).as_ref() == Some(&chat.id),
            false => self.chat_live.as_ref() == Some(&chat.id),
        });
        if let Some(chat) = chat {
            return div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(chat.view.clone())
                .into_any_element();
        }
        if run.enterable(state) || self.raw_chat(run, machine, cx).is_some() {
            let Some(peek) = &self.peek else {
                return match !live || state == RunState::Unknown {
                    true => unplugged(muted, tf!("{host} 未连接，终端状态未知。", host)),
                    false => centered(muted, tr("正在连接终端…").to_string()),
                };
            };
            // 正往里输入时框是主色的（和会话页一样）
            let line = match self.typing(window, cx) {
                true => primary.opacity(0.5),
                false => border,
            };
            return framed(line, bg)
                // 点进终端里焦点就换了（终端自己接的）：这一页跟着重画，框的颜色才跟得上
                .on_any_mouse_down(cx.listener(|_, _, _, cx| cx.notify()))
                .child(peek.view.clone())
                .into_any_element();
        }
        // 命令的没有可继续的，只在工作树留着时有横幅
        let banner = (ended && (task_run::is_ai(task, run) || kept_worktree(run).is_some()))
            .then(|| self.render_ended_banner(machine, task, run, cx));
        let talk = (self.talk.as_ref())
            .filter(|talk| talk.id == talk_id(machine, run))
            .filter(|talk| talk.view.read(cx).transcript_ready());
        let body = match self.screen.as_ref().map(|shown| shown.view.as_ref()) {
            _ if talk.is_some() => screen_frame(border, bg)
                .children(talk.map(|talk| talk.view.clone()))
                .into_any_element(),
            _ if !run.screen || !ended => {
                let mine = steps.iter().find(|one| one.part == "run");
                let said = match mine {
                    Some(one) if one.state == "wait" => tr("运行前的步骤完成后开始。").to_string(),
                    Some(one) if !one.text.is_empty() => one.text.clone(),
                    _ if ended => tr("未保存画面。").to_string(),
                    _ => mine.map_or_else(|| state.label().to_string(), |one| one.label.clone()),
                };
                let bad = mine.is_some_and(|one| one.state == "fail");
                centered(if bad { danger } else { muted }, said)
            }
            Some(Some(Ok(view))) => screen_frame(border, bg)
                .child(view.clone())
                .into_any_element(),
            Some(Some(Err(err))) => centered(danger, err.clone()),
            Some(None) => centered(muted, tr("正在读取…").to_string()),
            None => unplugged(muted, tf!("{host} 未连接。", host)),
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .pt(px(12.))
            .children(banner)
            .child(body)
            .into_any_element()
    }

    /// 结束了的运行上面的横幅（和会话页的归档一样）：为什么结束；「继续对话」开对话会话接着这次对话，
    /// 工作树里有改动的「打开工作树」。交互的程序没有「继续对话」时写上为什么。
    fn render_ended_banner(
        &self,
        machine: &str,
        task: &TaskDef,
        run: &Run,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let icon = Icon::new(IconName::SquareTerminal).size(px(14.));
        let windows = (self.app.read(cx).machine(machine)).is_some_and(|m| m.windows);
        let tree = kept_worktree(run).map(|path| own_entry(machine, windows, path));
        let resume = fr_core::tasks::continue_target(run).is_ok();
        let busy = self.continuing.as_deref() == Some(run.id.as_str());
        let target = (machine.to_string(), run.id.clone());
        // 接着聊的对话转成了普通会话、还在：到会话页打开它，不再新开
        let opened = run
            .chat
            .as_ref()
            .filter(|_| run.chat_free)
            .map(|chat| TermId {
                machine: machine.to_string(),
                term: chat.clone(),
            })
            .filter(|id| self.board.read(cx).row(id).is_some());
        let note = front::ended_note(task, run);
        let talk = (run.talk().is_some()).then(|| (talk_id(machine, run), task.name.clone()));
        ui::banner("task-run-ended", icon, tr("已结束"), note, cx)
            .children(talk.map(|(talk, title)| {
                Button::new("task-run-export")
                    .small()
                    .ghost()
                    .label(tr("导出…"))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(TaskPageEvent::Export {
                            talk: talk.clone(),
                            title: title.clone(),
                        })
                    }))
            }))
            .children(tree.map(|entry| {
                Button::new("task-run-tree")
                    .small()
                    .ghost()
                    .label(tr("打开工作树"))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(TaskPageEvent::OpenRepo(entry.clone()))
                    }))
            }))
            .children(resume.then(|| {
                match opened {
                    Some(id) => Button::new("task-run-open-chat")
                        .small()
                        .primary()
                        .label(tr("打开对话"))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(TaskPageEvent::OpenChat(id.clone()))
                        })),
                    None => Button::new("task-run-continue")
                        .small()
                        .primary()
                        .label(tr("继续对话"))
                        .tooltip(tr("在此接续本次运行的对话"))
                        .loading(busy)
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.continue_run(&target.0, &target.1, window, cx)
                        })),
                }
            }))
            .into_any_element()
    }
}

/// 看得到东西的才点得开。
fn opens(step: &RunStep, seen: bool) -> bool {
    match step.part.as_str() {
        "run" => seen,
        _ => step.output,
    }
}

/// 「npm test · 失败 · 退出码 1」
fn step_label(step: &RunStep) -> String {
    [&step.name, &step.label, &step.text]
        .into_iter()
        .filter(|one| !one.is_empty())
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" · ")
}

/// 有网页可看的那步写什么：「已创建合并请求 !128」，没说的写它的名字。
pub(super) fn link_said(step: &RunStep) -> String {
    match step.text.is_empty() {
        true => step.name.clone(),
        false => step.text.clone(),
    }
}

/// 步骤的名字；命令是等宽字，小一号。
fn step_name(id: impl Into<ElementId>, step: &RunStep, size: f32, code: f32) -> Stateful<Div> {
    ui::clipped(id, step.name.clone())
        .text_size(ui::text_px(if step.code { code } else { size }))
        .when(step.code, |name| name.font_family(fr_ui::fonts::mono()))
}

/// 一步怎么样的图标；悬停写是什么。
fn sign(id: impl Into<ElementId>, step: &RunStep, cx: &App) -> AnyElement {
    let color = tone_color(&step.tone, cx);
    let icon = match step.state.as_str() {
        "ok" => IconName::CircleCheck,
        "fail" => IconName::CircleX,
        "skip" => IconName::CircleMinus,
        "busy" => IconName::LoaderCircle,
        "ask" => IconName::ShieldAlert,
        _ => IconName::Circle,
    };
    let glyph = match step.state.as_str() {
        "busy" => Spinner::new()
            .icon(Icon::new(icon))
            .color(color)
            .with_size(px(15.))
            .into_any_element(),
        _ => (Icon::new(icon).size(px(15.)).text_color(color)).into_any_element(),
    };
    let label = SharedString::from(step.label.clone());
    h_flex()
        .id(id)
        .flex_none()
        .h(px(20.))
        .tooltip(move |window, cx| ui::tip(label.clone(), window, cx))
        .child(glyph)
        .into_any_element()
}

/// 状态前面的点。
pub(super) fn state_dot(state: RunState, color: Hsla) -> AnyElement {
    let hollow = front::hollow(state);
    div()
        .flex_none()
        .size(px(7.))
        .rounded_full()
        .when(hollow, |dot| dot.border_1().border_color(color))
        .when(!hollow, |dot| dot.bg(color))
        .into_any_element()
}

/// 标题栏下面要提醒的一句：回答的时限、额度什么时候重置、什么时候重试。
fn render_notice(
    text: String,
    link: Option<ObservedElement<Stateful<Div>>>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    h_flex()
        .id("task-run-notice")
        .test_support()
        .aria_label(text.clone())
        .flex_none()
        .gap(px(6.))
        .px(px(14.))
        .py(px(6.))
        .border_b_1()
        .border_color(theme.border)
        .bg(theme.warning.opacity(0.09))
        .text_xs()
        .text_color(theme.foreground)
        .child(
            Icon::new(IconName::Hourglass)
                .size(px(13.))
                .flex_none()
                .text_color(theme.warning),
        )
        .child(div().min_w_0().whitespace_normal().child(text))
        .children(link)
        .into_any_element()
}

/// 自动回答过几次，点开逐条看：什么时候、问的什么、怎么答的，悬停看照的哪几条规则。
fn render_answers(answers: Vec<AnswerView>) -> impl IntoElement {
    let label = tf!("自动回答 {n} 次", n = answers.len());
    Popover::new("task-run-answers")
        .anchor(Anchor::TopRight)
        .p_0()
        .trigger(Button::new("task-run-answered").link().small().label(label))
        .content(move |_, _, cx| {
            let theme = cx.theme();
            let (muted, danger) = (theme.muted_foreground, theme.danger);
            let rows = answers.iter().enumerate().map(|(ix, one)| {
                let rules = SharedString::from(one.rules.clone());
                h_flex()
                    .id(("task-answered", ix))
                    .test_support()
                    .aria_label(format!("{} · {}", one.asked, one.said))
                    .items_baseline()
                    .gap(px(10.))
                    .px(px(14.))
                    .py(px(5.))
                    .text_size(ui::text_px(12.5))
                    .when(!rules.is_empty(), |row| {
                        row.tooltip(move |window, cx| ui::tip(rules.clone(), window, cx))
                    })
                    .child(div().flex_none().text_color(muted).child(one.at.clone()))
                    .child(div().flex_none().text_color(muted).child(one.on.clone()))
                    .child(
                        // 几个文件、几个问题的一行一个，连成一行
                        ui::clipped_with_tip(
                            ("task-asked", ix),
                            one.asked.replace('\n', " "),
                            one.asked.clone(),
                        )
                        .flex_1()
                        .text_size(ui::text_px(12.))
                        .font_family(fr_ui::fonts::mono()),
                    )
                    .child(
                        ui::clipped(("task-said", ix), one.said.clone())
                            .flex_shrink(1.)
                            .max_w(relative(0.45))
                            .when(one.denied, |said| said.text_color(danger)),
                    )
            });
            v_flex().w(px(440.)).py(px(6.)).children(rows)
        })
}

/// 放终端、画面、输出的圆角框，上面空一截。
fn framed(border: Hsla, bg: Hsla) -> Div {
    screen_frame(border, bg).mt(px(12.))
}

fn screen_frame(border: Hsla, bg: Hsla) -> Div {
    div()
        .relative()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .mx(px(12.))
        .mb(px(12.))
        .p(px(4.))
        .rounded(px(12.))
        .border_1()
        .border_color(border)
        .bg(bg)
        .overflow_hidden()
}

/// 没有画面时居中写的一句话。
fn centered(color: Hsla, text: String) -> AnyElement {
    centered_with(None, color, text)
}

/// 主机没连着。
fn unplugged(color: Hsla, text: String) -> AnyElement {
    centered_with(Some(IconName::Unplug), color, text)
}

fn centered_with(icon: Option<IconName>, color: Hsla, text: String) -> AnyElement {
    v_flex()
        .id("task-run-said")
        .test_support()
        .aria_label(text.clone())
        .flex_1()
        .min_w_0()
        .min_h_0()
        .items_center()
        .justify_center()
        .gap(px(12.))
        .px(px(24.))
        .text_color(color)
        .text_size(ui::text_px(13.))
        .children(icon.map(|icon| Icon::new(icon).size(px(28.))))
        .child(
            div()
                .max_w(px(560.))
                .text_center()
                .whitespace_normal()
                .child(text),
        )
        .into_any_element()
}
