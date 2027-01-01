//! 打开着的一次运行（同网页 `TaskRun.tsx`）：页头是任务的名字（点了回到任务）、什么时候的运行、能做的几样；
//! 左边是各步的结果，放不下时是顶上换行的一排；右边是点着的那一步：运行内容是它的终端、接着聊的对话、结束后
//! 存下的画面，别的步骤是输出。没设步骤的没有左边一栏。
//!
//! 各步怎么样、先看哪一步、提醒什么由 [`fr_front::task_run`] 算。

use std::time::Duration;

use fr_core::files::human_size;
use fr_core::i18n::tr;
use fr_core::steps::StepOutput;
use fr_core::task_time::Times;
use fr_core::tasks::{Run, RunState, Task as TaskDef};
use fr_core::tf;
use fr_front::task_run::{self, AnswerView, RunStep};
use fr_front::tasks as front;
use fr_term::term_board::TermId;
use fr_term::terminal::FRAME;
use fr_ui::lay::{self, Look as Tint};
use fr_ui::machines::own_entry;
use fr_ui::ui::Faces as _;
use fr_ui::{runner, ui};
use gpui_kit::assets::IconName;
use gpui_kit::base::{ObservedElement, SelectableText, TextSelectionHandle};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::super::text;
use super::{
    TaskPage, TaskPageEvent, chat_status, gauge, kept_worktree, link_text, own_chat, place_name,
    run_state, session_of, state_mark, talk_id,
};

/// 窄于这么多，左边一栏改成顶上一排
const RAIL: f32 = 820.;
const RAIL_WIDTH: f32 = 232.;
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
        let talk = chat_status(run, machine, board);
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

    /// 打开着的一次运行：页头，要提醒的一句，再下面左边是各步，右边是点着的那一步。
    pub(super) fn render_run(
        &self,
        machine: &str,
        task: &TaskDef,
        run: &Run,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tint = Tint::of(cx);
        let bg = cx.theme().background;
        let app = self.app.read(cx);
        let board = self.board.read(cx);
        let book = app.task_book(machine);
        let live = book.is_some_and(|book| book.live);
        let clock = book.and_then(|book| book.file.clock.clone());
        let times = clock.as_ref().map(Times::new);
        let times = times.as_ref();
        let at = match times {
            Some(times) => times.both(times.secs_of(&run.at)),
            None => text::short_when(&run.at, None),
        };
        let host = app.machine_name(machine);
        let windows = app.machine(machine).is_some_and(|m| m.windows);
        let repo = place_name(app, machine, windows, task);
        let state = run_state(run, machine, live, board);
        let back = ui::head_button("task-run-back", IconName::ChevronLeft, false, cx)
            .test_support()
            .aria_label(tr("回到任务"))
            .tooltip(|window, cx| ui::tip(tr("回到任务"), window, cx))
            .on_click(cx.listener(|this, _, window, cx| this.close_run(window, cx)));
        let name = div()
            .flex_shrink(1.)
            .min_w(px(60.))
            .truncate()
            .text_size(ui::text_px(15.))
            .line_height(px(22.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(task.name.clone());
        let ended = run.ended.is_some();
        let chatting = ended && own_chat(run, machine).is_some_and(|id| board.row(&id).is_some());
        let open = chatting || run.enterable(state);
        // 终端（结束了的是存下的画面）和对话都有的能切换着看
        let both = match open {
            true => self.live_switches(run, machine, cx),
            false => ended && run.switches(),
        };
        let switch = (both && self.on_core()).then(|| self.wants_talk(machine, run, cx));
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
        let answers = task_run::answers(run, times);
        // 什么时候的、用了多久、为什么结束（闲置、超时）、为什么不能接着聊
        let mut meta = vec![at, front::elapsed(task, run, state)];
        if ended {
            let why = front::ended_note(task, run);
            meta.push(why.trim_start_matches("· ").to_string());
        }
        meta.retain(|one| !one.is_empty());
        let head = h_flex()
            .flex_none()
            .min_h(px(48.))
            .py(px(6.))
            .pl(px(14.))
            .pr(px(14.))
            .gap(px(12.))
            .child(back.mr(px(-4.)))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_baseline()
                    .gap(px(10.))
                    .child(name)
                    .child(
                        ui::clipped("task-run-meta", meta.join(" · "))
                            .flex_shrink(20.)
                            .text_size(ui::text_px(12.5))
                            .text_color(tint.muted),
                    ),
            )
            .child(
                div()
                    .id("task-run-state")
                    .test_support()
                    .aria_label(state.label())
                    .flex_none()
                    .text_size(ui::text_px(12.5))
                    .child(state_mark(state, cx)),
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
                        .secondary()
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
                        .secondary()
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
            .when(run.redo, |head| {
                head.child(
                    Button::new("task-run-redo")
                        .secondary()
                        .small()
                        .icon(ui::icon(IconName::RefreshCw))
                        .label(tr("重试步骤"))
                        .disabled(!live)
                        .on_click(self.redo(machine, run, cx)),
                )
            })
            .when(open, |head| {
                head.child(
                    Button::new("task-run-end")
                        .secondary()
                        .small()
                        .icon(ui::icon(IconName::Square))
                        .label(tr("结束"))
                        .disabled(!live)
                        .on_click(cx.listener(|this, _, window, cx| this.end_run(window, cx))),
                )
            })
            .when(ended && !open, |head| {
                head.children(self.go_on(machine, run, cx))
                    .children(self.run_menu(machine, task, run, cx))
            });
        let notice = task_run::notice(run, state, times);
        let notice = (!notice.is_empty()).then(|| {
            let retry = (cancel == "retry").then(|| {
                link_text("task-run-unretry", tr("取消重试"), cx)
                    .on_click(self.stop(machine, run, cx))
            });
            render_notice(notice, retry, cx)
        });
        let steps = self.steps_of(machine, task, run, cx);
        let look = (self.look.as_ref()).map_or(0, |look| look.at);
        let view = match steps.get(look).filter(|step| step.part != "run") {
            Some(step) => self.render_output(&host, step, cx),
            None => self.render_core(machine, run, &steps, state, cx),
        };
        // 运行内容有终端、对话、画面可看
        let seen = open || ended && (run.screen || run.talk().is_some());
        let body = match (steps.is_empty(), slim(self.width.get())) {
            (true, _) => v_flex(),
            (_, true) => v_flex().child(self.render_strip(&steps, look, seen, cx)),
            (_, false) => (div().flex().flex_row()).child(self.render_rail(&steps, look, seen, cx)),
        };
        v_flex()
            .relative()
            .size_full()
            .bg(bg)
            .child(gauge(&self.width, slim, cx))
            .child(head)
            .children(notice)
            .child(body.flex_1().min_w_0().min_h_0().child(view))
            .into_any_element()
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

    /// 重试运行后失败的那一步。
    fn redo(
        &self,
        machine: &str,
        run: &Run,
        cx: &Context<Self>,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static + use<> {
        let (machine, run, page) = (machine.to_string(), run.id.clone(), cx.weak_entity());
        move |_, _, cx| {
            page.update(cx, |page, cx| {
                (page.app).update(cx, |app, cx| app.redo_task_step(&machine, &run, cx));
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
                        .px(px(12.))
                        .pt(px(10.))
                        .pb(px(2.))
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
                    step_name(("task-step-name", ix), step, 13., 12.5)
                        .line_height(px(20.))
                        .when(quiet, |name| name.text_color(muted)),
                )
                .when(!said.is_empty(), |words| {
                    words.child(
                        ui::clamped(("task-step-said", ix), said, 2)
                            .font_weight(FontWeight::NORMAL)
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
                .gap(px(10.))
                .pl(px(12.))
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
                .rounded(px(10.))
                .when(on, |row| row.bg(picked).font_weight(FontWeight::MEDIUM))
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
        let muted = theme.muted_foreground;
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
                    .secondary()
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
            .px(px(16.))
            .pb(px(6.))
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
        let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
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
                return unplugged(muted, tf!("{host} 未连接。", host = host.to_string()), cx);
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
        // 一块代码的底，内容多高它多高，放不下时里面滚
        v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .px(px(24.))
            .pt(px(6.))
            .pb(px(16.))
            .child(
                v_flex()
                    .relative()
                    .flex_shrink(1.)
                    .min_h_0()
                    .w_full()
                    .rounded(px(12.))
                    .sheet_face(cx)
                    .overflow_hidden()
                    .child(
                        div()
                            .id("task-step-output")
                            .test_support()
                            .aria_label(said)
                            .flex_shrink(1.)
                            .min_h_0()
                            .w_full()
                            .overflow_y_scroll()
                            .track_scroll(&shown.scroll)
                            .px(px(16.))
                            .py(px(13.))
                            .whitespace_normal()
                            .font_family(fr_ui::fonts::mono())
                            .text_size(ui::text_px(12.5))
                            .line_height(relative(1.68))
                            .child(text),
                    )
                    .vertical_scrollbar(&shown.scroll),
            )
            .into_any_element()
    }

    /// 运行内容：开着的是它的终端（或接着聊的对话），结束了的是存下的画面，还没轮到、没开起来的写一句。
    fn render_core(
        &self,
        machine: &str,
        run: &Run,
        steps: &[RunStep],
        state: RunState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
        let host = self.app.read(cx).machine_name(machine).to_string();
        let live = (self.app.read(cx).task_book(machine)).is_some_and(|book| book.live);
        let ended = run.ended.is_some();
        let session = session_of(run, machine);
        let chat = (self.chat.as_ref()).filter(|chat| session.as_ref() == Some(&chat.id));
        if let Some(chat) = chat {
            return div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(chat.view.clone())
                .into_any_element();
        }
        if run.enterable(state) || ended && self.raw_session(run, machine, cx).is_some() {
            let Some(peek) = &self.peek else {
                return match !live || state == RunState::Unknown {
                    true => unplugged(muted, tf!("{host} 未连接，终端状态未知。", host), cx),
                    false => centered(muted, tr("正在连接终端…").to_string()),
                };
            };
            // 休眠的下面一条横幅，在输入框的位置（同会话页）
            return v_flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(screen(peek.view.clone()))
                .children(fr_term::terminal::sleep_banner(&peek.view, cx))
                .into_any_element();
        }
        let talk = (self.talk.as_ref())
            .filter(|talk| talk.id == talk_id(machine, run))
            .filter(|talk| talk.view.read(cx).transcript_ready());
        if let Some(talk) = talk {
            return div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(talk.view.clone())
                .into_any_element();
        }
        match self.screen.as_ref().map(|shown| shown.view.as_ref()) {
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
            Some(Some(Ok(view))) => screen(view.clone()).into_any_element(),
            Some(Some(Err(err))) => centered(danger, err.clone()),
            Some(None) => centered(muted, tr("正在读取…").to_string()),
            None => unplugged(muted, tf!("{host} 未连接。", host), cx),
        }
    }

    /// 结束了的能接着聊：「继续对话」开对话会话接着这次对话；接着聊的已经转成了普通会话、还在的，到会话页
    /// 打开它，不再新开。
    fn go_on(&self, machine: &str, run: &Run, cx: &mut Context<Self>) -> Option<Button> {
        fr_core::tasks::continue_target(run).ok()?;
        let opened = run
            .chat
            .as_ref()
            .filter(|_| run.chat_free)
            .map(|chat| TermId {
                machine: machine.to_string(),
                term: chat.clone(),
            })
            .filter(|id| self.board.read(cx).row(id).is_some());
        Some(match opened {
            Some(id) => Button::new("task-run-open-chat")
                .small()
                .primary()
                .label(tr("打开对话"))
                .on_click(
                    cx.listener(move |_, _, _, cx| cx.emit(TaskPageEvent::OpenChat(id.clone()))),
                ),
            None => {
                let busy = self.continuing.as_deref() == Some(run.id.as_str());
                let target = (machine.to_string(), run.id.clone());
                Button::new("task-run-continue")
                    .small()
                    .primary()
                    .label(tr("继续对话"))
                    .tooltip(tr("在此接续本次运行的对话"))
                    .loading(busy)
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.continue_run(&target.0, &target.1, window, cx)
                    }))
            }
        })
    }

    /// 结束了的「⋯」：工作树留着的能打开，存了对话的能导出；都没有时没有。
    fn run_menu(
        &self,
        machine: &str,
        task: &TaskDef,
        run: &Run,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let windows = (self.app.read(cx).machine(machine)).is_some_and(|m| m.windows);
        let tree = kept_worktree(run).map(|path| own_entry(machine, windows, path));
        let talk = (run.talk().is_some()).then(|| (talk_id(machine, run), task.name.clone()));
        if tree.is_none() && talk.is_none() {
            return None;
        }
        let page = cx.entity().downgrade();
        Some(lay::more("task-run-more").dropdown_menu(move |menu, _, _| {
            let (one, two) = (page.clone(), page.clone());
            menu.when_some(tree.clone(), |menu, entry| {
                menu.item(
                    PopupMenuItem::new(tr("打开工作树")).on_click(move |_, _, cx| {
                        let entry = entry.clone();
                        one.update(cx, |_, cx| cx.emit(TaskPageEvent::OpenRepo(entry)))
                            .ok();
                    }),
                )
            })
            .when_some(talk.clone(), |menu, (talk, title)| {
                menu.item(PopupMenuItem::new(tr("导出…")).on_click(move |_, _, cx| {
                    let (talk, title) = (talk.clone(), title.clone());
                    two.update(cx, |_, cx| cx.emit(TaskPageEvent::Export { talk, title }))
                        .ok();
                }))
            })
        }))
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
    let tint = Tint::of(cx);
    let stroke = |icon, color| (Icon::new(icon).size(px(15.)).text_color(color)).into_any_element();
    let glyph = match step.state.as_str() {
        "busy" => fr_ui::marks::sticks(15.).into_any_element(),
        "ok" => stroke(IconName::Check, cx.theme().foreground),
        "fail" => stroke(IconName::X, tint.danger),
        "skip" => stroke(IconName::Minus, tint.dim),
        "ask" => div()
            .mx(px(4.))
            .size(px(7.))
            .rounded_full()
            .bg(ui::tones(cx).wait_dot)
            .into_any_element(),
        _ => stroke(IconName::Circle, tint.dim),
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

/// 页头下面要提醒的一句：回答的时限、额度什么时候重置、什么时候重试。
fn render_notice(
    text: String,
    link: Option<ObservedElement<Stateful<Div>>>,
    cx: &App,
) -> AnyElement {
    div()
        .flex_none()
        .px(px(24.))
        .pb(px(8.))
        .child(
            lay::strip(IconName::Hourglass, cx.theme().warning, cx)
                .id("task-run-notice")
                .test_support()
                .aria_label(text.clone())
                .child(div().min_w_0().whitespace_normal().child(text))
                .children(link),
        )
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

/// 放终端、画面的地方，四边的空和会话页一样。
fn screen(view: impl IntoElement) -> Div {
    div()
        .relative()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .pl(FRAME.left)
        .pr(FRAME.right)
        .pb(FRAME.bottom)
        .overflow_hidden()
        .child(view)
}

/// 没有画面时居中写的一句话。
fn centered(color: Hsla, text: String) -> AnyElement {
    centered_with(None, color, text)
}

/// 主机没连着。
fn unplugged(color: Hsla, text: String, cx: &App) -> AnyElement {
    let mark = ui::empty_mark(Icon::new(IconName::Unplug).size(px(28.)), cx);
    centered_with(Some(mark), color, text)
}

fn centered_with(mark: Option<Div>, color: Hsla, text: String) -> AnyElement {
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
        .children(mark)
        .child(
            div()
                .max_w(px(560.))
                .text_center()
                .whitespace_normal()
                .child(text),
        )
        .into_any_element()
}
