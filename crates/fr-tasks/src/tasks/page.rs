//! 标题栏「任务」页：左边按主机列出任务，右边是选中的那个的详情和运行记录（原型见
//! `docs/design/scheduled-tasks/design-demos/scheduled-tasks.html`，方向 A）。
//!
//! 时间都是任务所在主机的时间：主机名后面、详情的标题下面写明是哪台的时间、哪个时区；和本机
//! 时区不同时「下次运行」另写一遍本机时间。常驻进程不在这里配置：主机名右边只写一句这台上的任务
//! 到点会不会运行，主机重启后不会运行时是黄色的，点了去主机页。
//!
//! 任务开出来的终端只在这一页里看（第四版原型 `scheduled-tasks-v4.html` 的方向 A，会话页、仓库的
//! 终端页不列）：运行记录里点会话还在的那一次，右边换成它的终端，可以接着输入，「←」回到任务。
//! 要长期接着用就「转为普通会话」：那次运行记成结束，终端挪进会话页，不再计入「保留会话」。
//!
//! 交互的 AI 程序回答完闲置久了由 kuaid 结束（第六版原型 `scheduled-tasks-v6.html`）。只有等待确认、
//! 启动失败的算「待查看」，正常跑完的写「已完成」。结束了的运行和会话页的归档一样显示：上面一条横幅
//! （什么时候结束、为什么；「继续对话」开对话会话，带上这次的对话接着聊），下面是存下的画面（只读）。
//!
//! 「继续对话」开出来的对话会话算那次运行的（[`Run::own_chat`]）：和任务的终端一样只在这一页里看，
//! 右边原地换成对话页接着聊，会话页不列；它在等确认时这次运行算「等待确认」。「转为普通会话」后才
//! 挪进会话页（横幅上「打开对话」到那边看它）。

use std::rc::Rc;
use std::sync::Arc;

use fr_channel::Channel;
use fr_chat::chat::{ChatEvent, ChatView};
use fr_core::i18n::{tr, trc};
use fr_core::schedule::{Schedule, Wall};
use fr_core::task::PromptVia;
use fr_core::tasks::{Outcome, Run, RunLook, RunState, Task as TaskDef, TaskOp, Trigger};
use fr_core::tf;
use fr_term::term_board::{Shown, TermBoard, TermId};
use fr_term::terminal::{LinkBase, TerminalEvent, TerminalView};
use fr_ui::app_state::AppState;
use fr_ui::machines::{LOCAL, machine_of, own_entry};
use fr_ui::settings::RepoEntry;
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{TrustKey, host_now, local_now, text};

/// 左边顶上那一条的高度（和主机页、会话页一样）
const HEAD_HEIGHT: f32 = 52.;
/// 隔这么久重画一遍：「21 小时后」「现在 12:14」要跟着走
const TICK: std::time::Duration = std::time::Duration::from_secs(20);
/// 有运行在等代理时隔这么久重画一遍（[`TaskPage::wait_tick`]）
const WAIT_TICK: std::time::Duration = std::time::Duration::from_secs(1);
/// 运行记录里「状态」那一列的宽：放得下最长的英文（Waiting for proxy）
const STATE_WIDTH: f32 = 132.;
/// 旧版本存的画面没记大小：任务的终端开出来就是这么大（kuaid 的 `tasks::SIZE`）
const OLD_SCREEN: (u16, u16) = (120, 36);

pub enum TaskPageEvent {
    /// 到会话页看这个终端（转为普通会话以后的）
    OpenTerminal(TermId),
    /// 转成了普通会话的对话会话（「继续对话」开出来的）：到会话页看它
    OpenChat(TermId),
    /// 到主机页看这台（设开机时启动）
    ShowHost(String),
    /// 对话页的「更换提供方」：到「AI 程序」页，程序 `program` 的「画面和操作」那一组
    SwapProvider { program: String },
    /// 在标签页中打开（工作树里有改动的那一次）
    OpenRepo(RepoEntry),
    /// 运行的终端里按住 Ctrl 单击了文件、目录：到文件页打开。`path` 相对仓库根，仓库外的是绝对路径；
    /// `at` 是行号、列号（从 1 起）
    OpenFile {
        entry: RepoEntry,
        path: String,
        at: Option<(u32, u32)>,
        dir: bool,
    },
}

/// 打开着的那次运行的终端。只看着接上（[`TerminalView::watch`]）：不改它的大小，往里输入、点画面
/// 以后才改成这里放得下的。
struct RunPeek {
    id: TermId,
    view: Entity<TerminalView>,
    /// 终端里按住 Ctrl 单击了仓库里的文件
    _events: Subscription,
}

/// 打开着的那次运行接着聊的对话会话（[`Run::own_chat`]）：右边是它的对话页。
struct RunChat {
    id: TermId,
    view: Entity<ChatView>,
    /// 点了回复里仓库中的文件、选了转交
    _events: Subscription,
}

/// 打开着的那次运行已经结束：存下的画面，和归档一样只读显示（[`TerminalView::replay`]）。
struct RunScreen {
    /// 哪台主机上的哪一次
    machine: String,
    run: String,
    /// 画面；还在读是 None，读不到是原因
    view: Option<Result<Entity<TerminalView>, String>>,
    /// 画面里按住 Ctrl 单击了仓库里的文件
    _events: Option<Subscription>,
    _load: Task<()>,
}

pub struct TaskPage {
    app: Entity<AppState>,
    board: Entity<TermBoard>,
    /// 只列这台主机上的任务（经它连的主机上的也算）：一个窗口只属于一台主机
    host: String,
    /// 打开着详情的：哪台主机上的哪个任务。没有时是任务卡片
    selected: Option<(String, String)>,
    /// 这个窗口看过的各台主机离开时选中的任务（见 [`Self::set_host`]）
    left: std::collections::HashMap<String, (String, String)>,
    /// 打开着的一次运行：哪台主机上的哪一次（运行记录的编号）。右边是它的终端，不是任务的详情
    open_run: Option<(String, String)>,
    /// 那次运行的终端画面；主机没连着、终端列表里还没有它、这一页没显示时没有
    peek: Option<RunPeek>,
    /// 那次运行已经结束：存下的画面
    screen: Option<RunScreen>,
    /// 那次运行接着聊的对话会话的对话页；主机没连着、会话列表里还没有它时没有
    chat: Option<RunChat>,
    /// 在接着聊的对话页里点了「切换到终端」：右边改看它的终端
    chat_raw: Option<TermId>,
    /// 刚点了「继续对话」：对话页建好以后光标进它的输入框
    chat_focus: bool,
    /// 这一页显示着
    visible: bool,
    /// 关掉终端画面时焦点放回这里，不然键盘没人接
    focus: FocusHandle,
    tick: Option<Task<()>>,
    /// 有运行在等代理时每秒重画：「用时」跟着走
    wait_tick: Option<Task<()>>,
    /// 上次去问信任的（选中的任务的仓库）：换了任务、重新显示时再问
    looked_trust: Option<TrustKey>,
    /// 选中的任务挂着触发器：它的说明、没生效的原因（主机 `task.triggers` 回的，哪台的）
    triggers: Option<(String, fr_core::tasks::Triggers)>,
    /// 上次为哪个任务的哪一版问的：换了、改了、隔一会儿再问
    looked_trigger: Option<(String, String, u64)>,
    /// 正在开对话会话接着这一次（「继续对话」按下了，主机还没回）
    continuing: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<TaskPageEvent> for TaskPage {}

/// 运行记录的「状态」一栏的颜色。
fn state_color(state: RunState, cx: &App) -> Hsla {
    let theme = cx.theme();
    match state {
        RunState::Running => theme.primary,
        RunState::Asking | RunState::Proxy | RunState::Quota => theme.warning,
        RunState::Done => theme.success,
        state if state.failed() => theme.danger,
        _ => theme.muted_foreground,
    }
}

/// 主机 `machine` 上的这次运行现在怎么样（[`fr_core::tasks::run_state`]）。`live`：那台连着。
pub(crate) fn run_state(run: &Run, machine: &str, live: bool, board: &TermBoard) -> RunState {
    let look = run.term.as_ref().and_then(|term| {
        board
            .row(&TermId {
                machine: machine.to_string(),
                term: term.clone(),
            })
            .map(|row| RunLook {
                state: row.state,
                hook: fr_core::session_state::reported(row.talk.as_ref(), row.hook),
                seen: row.seen,
            })
    });
    let chat = own_chat(run, machine)
        .and_then(|id| board.row(&id))
        .and_then(|row| row.talk.map(|brief| brief.status));
    fr_core::tasks::run_state(run, look, chat, live)
}

/// 这次运行接着聊的对话会话（[`Run::own_chat`]）在主机 `machine` 上的编号。
fn own_chat(run: &Run, machine: &str) -> Option<TermId> {
    run.own_chat().map(|chat| TermId {
        machine: machine.to_string(),
        term: chat.to_string(),
    })
}

/// 那次运行的仓库：照运行时记下的（[`Run::repo`]），旧版本的记录没记的用任务现在的。
pub(crate) fn run_repo<'a>(task: &'a TaskDef, run: &'a Run) -> &'a str {
    match run.repo.is_empty() {
        false => &run.repo,
        true => &task.repo,
    }
}

/// 结束了的运行留着的工作树：有改动的、读不出有没有改动的、没删掉的都留着，改动 0 才是删了。
pub(crate) fn kept_worktree(run: &Run) -> Option<&str> {
    let path = run.worktree.as_deref()?;
    (run.ended.is_some() && run.changes != Some(0)).then_some(path)
}

/// 下一次运行（主机的时间）；暂停了、不会再运行的是 None。
pub(crate) fn next_run(task: &TaskDef, now: &Wall) -> Option<Wall> {
    if !task.enabled {
        return None;
    }
    task.schedule.next_after(now)
}

impl TaskPage {
    pub fn new(
        app: Entity<AppState>,
        board: Entity<TermBoard>,
        host: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // 任务、终端列表变了：打开着的那次运行的画面跟上（结束了就回到详情）
        let subscriptions = vec![
            cx.observe_in(&app, window, |this, _, window, cx| {
                this.sync_run(window, cx);
                cx.notify()
            }),
            cx.observe_in(&board, window, |this, _, window, cx| {
                this.sync_run(window, cx);
                cx.notify()
            }),
        ];
        Self {
            app,
            board,
            host,
            selected: None,
            left: Default::default(),
            open_run: None,
            peek: None,
            screen: None,
            chat: None,
            chat_raw: None,
            chat_focus: false,
            visible: false,
            focus: cx.focus_handle(),
            tick: None,
            wait_tick: None,
            looked_trust: None,
            triggers: None,
            looked_trigger: None,
            continuing: None,
            _subscriptions: subscriptions,
        }
    }

    /// 显示出来了：问一遍各台的常驻进程（主机名右边那句话要），隔一会儿重画一遍。打开着一次运行的，
    /// 接上它的终端，焦点进去。
    pub fn shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.visible = true;
        self.looked_trust = None;
        self.looked_trigger = None;
        self.app.update(cx, |app, cx| {
            for key in app.task_hosts() {
                app.refresh_daemon(&key, cx);
            }
        });
        self.tick = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let beat = this.update(cx, |this, cx| {
                    this.looked_trigger = None;
                    cx.notify()
                });
                if beat.is_err() {
                    return;
                }
            }
        }));
        self.sync_run(window, cx);
        self.focus_run(window, cx);
    }

    /// 不显示了：不再接着终端，回来时重新接（打开着哪一次还记着）。
    pub fn hidden(&mut self, cx: &mut Context<Self>) {
        self.visible = false;
        self.tick = None;
        self.wait_tick = None;
        self.peek = None;
        cx.notify();
    }

    /// 窗口换到另一台主机：只列它的任务。记下原来那台打开着哪个任务的详情，换回来时接着看它（任务
    /// 已经删了的回到卡片，见 `render`）；打开着的那次运行收起。
    pub fn set_host(&mut self, host: String, cx: &mut Context<Self>) {
        if self.host != host {
            let old = std::mem::replace(&mut self.host, host);
            match self.selected.take() {
                Some(selected) => self.left.insert(old, selected),
                None => self.left.remove(&old),
            };
            self.selected = self.left.get(&self.host).cloned();
            self.open_run = None;
            self.peek = None;
            self.screen = None;
            self.chat = None;
            cx.notify();
        }
    }

    /// 打开着详情的任务：(主机, 任务编号)。
    pub fn selected(&self) -> Option<&(String, String)> {
        self.selected.as_ref()
    }

    /// 回到任务卡片（左边的「定时任务」、详情上面的「← 定时任务」）。
    pub fn show_cards(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_run(window, cx);
        self.selected = None;
        cx.notify();
    }

    /// 这台主机上有任务的主机（它自己，和经它连的）。
    fn machines(&self, cx: &App) -> Vec<String> {
        self.app
            .read(cx)
            .task_machines()
            .into_iter()
            .filter(|machine| {
                fr_ui::machines::split_relay(machine).map_or(machine.as_str(), |(via, _)| via)
                    == self.host
            })
            .collect()
    }

    /// 打开主机 `machine` 上任务 `id` 的详情（点了卡片；新建、编辑、「设为定时任务…」存好以后）。
    /// 打开着的运行收起：存的时候对话框开着，焦点不在终端里。
    pub fn select(&mut self, machine: &str, id: &str, cx: &mut Context<Self>) {
        self.open_run = None;
        self.peek = None;
        self.screen = None;
        self.chat = None;
        self.selected = Some((machine.to_string(), id.to_string()));
        cx.notify();
    }

    /// 打开主机 `machine` 上任务 `task` 的第 `run` 次运行：会话还开着的接上终端、焦点进去，结束了的
    /// 显示存下的画面（运行记录里点了、提醒里的「前往」）。
    pub fn open_run(
        &mut self,
        machine: &str,
        task: &str,
        run: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected = Some((machine.to_string(), task.to_string()));
        self.open_run = Some((machine.to_string(), run.to_string()));
        self.chat_raw = None;
        self.sync_run(window, cx);
        self.focus_run(window, cx);
        cx.notify();
    }

    /// 回到任务的详情（「←」、选了别的任务、那次运行结束了）。焦点在终端里的放回这一页。
    fn close_run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open_run.is_none()
            && self.peek.is_none()
            && self.screen.is_none()
            && self.chat.is_none()
        {
            return;
        }
        if self.typing(window, cx) {
            self.focus.focus(window, cx);
        }
        self.open_run = None;
        self.peek = None;
        self.screen = None;
        self.chat = None;
        cx.notify();
    }

    /// 焦点放进打开着的那次运行的终端里（接着聊的是对话页的输入框）。
    fn focus_run(&self, window: &mut Window, cx: &mut App) {
        if let Some(peek) = &self.peek {
            peek.view.focus_handle(cx).focus(window, cx);
        } else if let Some(chat) = &self.chat {
            chat.view.focus_handle(cx).focus(window, cx);
        }
    }

    /// 焦点在终端、对话页里：敲的字都归它。
    fn typing(&self, window: &Window, cx: &App) -> bool {
        let term =
            (self.peek.as_ref()).is_some_and(|peek| peek.view.focus_handle(cx).is_focused(window));
        let chat =
            (self.chat.as_ref()).is_some_and(|chat| chat.view.read(cx).contains_focus(window, cx));
        term || chat
    }

    /// 告诉 [`TermBoard`] 正显示着哪个会话：打开着的那次运行的终端、接着聊的对话（这一页显示着时）。
    pub fn shown_for_board(&self) -> Option<Shown> {
        if !self.visible {
            return None;
        }
        let id = match (&self.peek, &self.chat) {
            (Some(peek), _) => &peek.id,
            (None, Some(chat)) => &chat.id,
            (None, None) => return None,
        };
        Some(Shown::Task(id.clone()))
    }

    /// 打开着的那次运行：(主机, 任务, 运行)。
    fn opened(&self, cx: &App) -> Option<(String, TaskDef, Run)> {
        let (machine, run) = self.open_run.as_ref()?;
        let book = self.app.read(cx).task_book(machine)?;
        let run = book.file.runs.iter().find(|r| r.id == *run)?;
        let task = book.file.task(&run.task)?;
        Some((machine.clone(), task.clone(), run.clone()))
    }

    /// 那次运行开在哪个仓库里（新工作树里运行的是那个工作树）：终端里的路径按它认。
    fn run_entry(&self, machine: &str, task: &TaskDef, run: &Run, cx: &App) -> RepoEntry {
        let windows = self
            .app
            .read(cx)
            .machine(machine)
            .is_some_and(|m| m.windows);
        let path = run.worktree.as_deref().unwrap_or(run_repo(task, run));
        own_entry(machine, windows, path)
    }

    /// 让打开着的那次运行的画面跟上：换了一次、终端改了大小、主机换了连接就重新接；那次运行结束了，
    /// 换成存下的画面；没存画面、转成了普通会话、记录没了，回到详情。主机没连着、终端列表里还没有它时
    /// 先空着（画面上写原因）。
    fn sync_run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open_run.is_none() {
            self.peek = None;
            self.screen = None;
            self.chat = None;
            return;
        }
        let Some((machine, task, run)) = self.opened(cx) else {
            return self.close_run(window, cx);
        };
        let live = run.term.clone().filter(|_| run.ended.is_none());
        let live = live.or_else(|| self.raw_chat(&run, &machine, cx).map(|id| id.term));
        if !self.visible {
            self.peek = None;
            return;
        }
        let Some(term) = live else {
            // 接着聊的对话还在：右边是它的对话页
            if self.sync_chat(&machine, &run, window, cx) {
                self.peek = None;
                self.screen = None;
                return;
            }
            if run.detached || !run.screen {
                return self.close_run(window, cx);
            }
            if self.typing(window, cx) {
                self.focus.focus(window, cx);
            }
            self.peek = None;
            return self.load_screen(&machine, &task, &run, window, cx);
        };
        self.screen = None;
        self.chat = None;
        let id = TermId {
            machine: machine.clone(),
            term,
        };
        let found = {
            let board = self.board.read(cx);
            board
                .row(&id)
                .zip(board.conn(&machine))
                .map(|(row, conn)| (row.cols, row.rows, conn))
        };
        let typing = self.typing(window, cx);
        let Some((cols, rows, conn)) = found else {
            if typing {
                self.focus.focus(window, cx);
            }
            self.peek = None;
            return;
        };
        let size = Some((cols.max(2), rows.max(1)));
        let current = self.peek.as_ref().is_some_and(|peek| {
            let view = peek.view.read(cx);
            peek.id == id
                && view.size() == size
                // 那台电脑换了连接（改了地址）：编号、大小一样也得重新接，不然输入还发给旧的那台
                && view.conn().is_none_or(|old| Arc::ptr_eq(&old, &conn))
        });
        if current {
            return;
        }
        let same = self.peek.as_ref().is_some_and(|peek| peek.id == id);
        let view = cx.new(|cx| TerminalView::watch(&conn, &id, cols, rows, window, cx));
        // 没选仓库的：终端里的路径不认（文件页是按仓库打开的）
        let events = match task.in_task_dir() {
            true => cx.subscribe(&view, |_, _, _: &TerminalEvent, _| {}),
            false => {
                let entry = self.run_entry(&machine, &task, &run, cx);
                self.link_view(&view, entry, cx)
            }
        };
        // 正往里输入时它改了大小（别处要过去了）、被别处重启了：换上新建的那个，焦点跟过去；大小跟着
        // 别处，这边打字、点画面时再要回来（见 `TerminalView::wants_size`）
        if typing {
            match same {
                true => {
                    view.update(cx, |view, _| view.follow_size());
                    view.focus_handle(cx).focus(window, cx);
                }
                false => self.focus.focus(window, cx),
            }
        }
        self.peek = Some(RunPeek {
            id,
            view,
            _events: events,
        });
    }

    /// 接着聊的对话改看终端（[`Self::chat_raw`]）、它还在会话列表里：那个会话。
    fn raw_chat(&self, run: &Run, machine: &str, cx: &App) -> Option<TermId> {
        let id = self.chat_raw.clone().filter(|_| run.ended.is_some())?;
        let own = own_chat(run, machine).as_ref() == Some(&id);
        (own && self.board.read(cx).row(&id).is_some()).then_some(id)
    }

    /// 打开着的那次运行有接着聊的对话会话（[`Run::own_chat`]）、它在会话列表里：让对话页接着它，返回
    /// true。没有、已经结束了（kuaid 过一会儿清掉记录）、主机没连着的返回 false，对话页收起。
    fn sync_chat(
        &mut self,
        machine: &str,
        run: &Run,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let found = own_chat(run, machine).and_then(|id| {
            let board = self.board.read(cx);
            let row = board.row(&id)?;
            Some((id, row.entry, board.conn(machine)?))
        });
        let Some((id, entry, conn)) = found else {
            if self.typing(window, cx) {
                self.focus.focus(window, cx);
            }
            self.chat = None;
            return false;
        };
        let focus = std::mem::take(&mut self.chat_focus);
        if let Some(chat) = self.chat.as_ref().filter(|chat| chat.id == id) {
            if focus {
                chat.view.focus_handle(cx).focus(window, cx);
            }
            return true;
        }
        let view = cx.new(|cx| ChatView::new(conn, id.clone(), entry.clone(), false, window, cx));
        let chat_id = id.clone();
        let events = cx.subscribe_in(
            &view,
            window,
            move |this, _, event: &ChatEvent, window, cx| match event {
                ChatEvent::ShowTerminal => {
                    this.chat_raw = Some(chat_id.clone());
                    this.sync_run(window, cx);
                    this.focus_run(window, cx);
                    cx.notify();
                }
                ChatEvent::SwapProvider { program } => cx.emit(TaskPageEvent::SwapProvider {
                    program: program.clone(),
                }),
                ChatEvent::OpenFile { path, at, dir } => cx.emit(TaskPageEvent::OpenFile {
                    entry: entry.clone(),
                    path: path.clone(),
                    at: *at,
                    dir: *dir,
                }),
                // 接手的新会话开在会话页里：这次运行的对话先转过去
                ChatEvent::HandOff { .. } => {
                    let text = tr("此对话属于定时任务的运行。请先转为普通会话，再转交。");
                    window.push_notification(fr_ui::failure::from_text(text), cx);
                }
            },
        );
        if focus {
            view.focus_handle(cx).focus(window, cx);
        }
        self.chat = Some(RunChat {
            id,
            view,
            _events: events,
        });
        true
    }

    /// 打开着的那次运行结束了：读它存下的画面，和归档一样只读显示（读着、读过的不再读）。主机没连着时
    /// 先空着，连上了再读。
    fn load_screen(
        &mut self,
        machine: &str,
        task: &TaskDef,
        run: &Run,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if (self.screen.as_ref())
            .is_some_and(|shown| shown.machine == machine && shown.run == run.id)
        {
            return;
        }
        let conn = self.board.read(cx).conn(machine);
        let fetch = self.app.read(cx).task_screen(machine, &run.id);
        let (Some(conn), Some(fetch)) = (conn, fetch) else {
            self.screen = None;
            return;
        };
        // 没选仓库的：终端里的路径不认（文件页是按仓库打开的）
        let entry = (!task.in_task_dir()).then(|| self.run_entry(machine, task, run, cx));
        let (cols, rows) = match (run.cols, run.rows) {
            (0, _) | (_, 0) => OLD_SCREEN,
            size => size,
        };
        let key = format!("task:{}", run.id);
        let (at, id) = (machine.to_string(), run.id.clone());
        let load = cx.spawn_in(window, async move |this, cx| {
            let result = fetch.await;
            this.update_in(cx, |this, window, cx| {
                let still = (this.screen.as_ref())
                    .is_some_and(|shown| shown.machine == at && shown.run == id);
                if !still {
                    return;
                }
                let (view, events) = match result {
                    Ok(dump) => {
                        let view = cx.new(|cx| {
                            TerminalView::replay(&conn, key, dump, cols, rows, window, cx)
                        });
                        let events = entry.map(|entry| this.link_view(&view, entry, cx));
                        (Ok(view), events)
                    }
                    Err(err) => (Err(format!("{err:#}")), None),
                };
                if let Some(shown) = this.screen.as_mut() {
                    shown.view = Some(view);
                    shown._events = events;
                }
                cx.notify();
            })
            .ok();
        });
        self.screen = Some(RunScreen {
            machine: machine.to_string(),
            run: run.id.clone(),
            view: None,
            _events: None,
            _load: load,
        });
    }

    /// 告诉画面它开在哪个仓库（认终端里的路径用），按住 Ctrl 单击了仓库里的文件时到那个仓库的
    /// 文件页打开它。
    fn link_view(
        &self,
        view: &Entity<TerminalView>,
        entry: RepoEntry,
        cx: &mut Context<Self>,
    ) -> Subscription {
        let local = entry.server.is_none();
        let (board, machine) = (self.board.downgrade(), machine_of(&entry).to_string());
        let base = LinkBase {
            root: entry.path.clone(),
            sub: String::new(),
            local,
            server: entry.server.clone(),
            // 本机的直接看；服务器上的问那台的 kuaid（每次现拿连接：会断、会换）
            channel: Rc::new(move |cx: &App| match local {
                true => Some(Channel::Local),
                false => board
                    .upgrade()?
                    .read(cx)
                    .conn(&machine)
                    .map(Channel::Remote),
            }),
        };
        view.update(cx, |view, _| view.set_link_base(base));
        cx.subscribe(view, move |_, _, event: &TerminalEvent, cx| match event {
            TerminalEvent::OpenFile { path, at, dir } => cx.emit(TaskPageEvent::OpenFile {
                entry: entry.clone(),
                path: path.clone(),
                at: *at,
                dir: *dir,
            }),
        })
    }

    /// 「结束」：结束那次运行的终端（kuaid 先存下最后的画面，工作树里没有改动的删掉）。里面还有程序
    /// 在跑的先问。
    fn end_run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((machine, task, run)) = self.opened(cx) else {
            return;
        };
        if run.ended.is_some() {
            return self.end_chat(&machine, &run, window, cx);
        }
        let Some(term) = run.term.clone() else {
            return;
        };
        let id = TermId {
            machine: machine.clone(),
            term,
        };
        let (row, conn) = {
            let board = self.board.read(cx);
            (board.row(&id), board.conn(&machine))
        };
        let app = self.app.read(cx);
        let windows = app.machine(&machine).is_some_and(|m| m.windows);
        let ending = fr_term::term_end::Ending {
            conn,
            repo: app.repo_name(&own_entry(&machine, windows, &task.repo)),
            name: row
                .as_ref()
                .map_or_else(|| task.name.clone().into(), |row| row.label.clone()),
            row,
            term: Some(id.term.clone()),
            exited: false,
            restart: false,
        };
        fr_term::term_end::ask_first(self, ending, window, cx, move |this, window, cx| {
            let Some(conn) = this.board.read(cx).conn(&id.machine) else {
                let text = tf!("结束终端失败：{err}", err = tr("未连接"));
                window.push_notification(fr_ui::failure::from_text(&text), cx);
                return;
            };
            let closing = conn.term_close(&id.term);
            cx.spawn_in(window, async move |this, cx| {
                let Err(err) = closing.await else {
                    return;
                };
                this.update_in(cx, |_, window, cx| {
                    let text = tf!("结束终端失败：{err}", err = format!("{err:#}"));
                    window.push_notification(fr_ui::failure::from_text(&text), cx);
                })
                .ok();
            })
            .detach();
        });
    }

    /// 接着聊的对话的「结束」：先问一句，确定了结束那个对话会话（不归档；这次运行可以再「继续对话」，
    /// 之前说的话程序自己记着）。
    fn end_chat(&mut self, machine: &str, run: &Run, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = own_chat(run, machine) else {
            return;
        };
        let page = cx.entity().downgrade();
        fr_ui::ui::confirm_in(
            tr("结束此对话？").to_string(),
            tr("结束后仍可从这次运行继续对话。").to_string(),
            tr("结束"),
            true,
            window,
            cx,
            move |window, cx| {
                let id = id.clone();
                page.update(cx, |page, cx| {
                    let Some(conn) = page.board.read(cx).conn(&id.machine) else {
                        let text = tf!("结束对话失败：{err}", err = tr("未连接"));
                        window.push_notification(fr_ui::failure::from_text(&text), cx);
                        return;
                    };
                    let closing = conn.term_close(&id.term);
                    cx.spawn_in(window, async move |this, cx| {
                        let Err(err) = closing.await else {
                            return;
                        };
                        this.update_in(cx, |_, window, cx| {
                            let text = tf!("结束对话失败：{err}", err = format!("{err:#}"));
                            window.push_notification(fr_ui::failure::from_text(&text), cx);
                        })
                        .ok();
                    })
                    .detach();
                })
                .ok();
            },
        );
    }

    /// 「转为普通会话」：先问一句（转过去就挪不回任务了），确定了那次运行记成结束，终端挪进会话页
    /// （叫「任务名 时间」），不再计入「保留会话」。终端已经结束、接着聊的是对话的，挪的是那个对话。
    fn detach_run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((machine, task, run)) = self.opened(cx) else {
            return;
        };
        let chat = own_chat(&run, &machine).filter(|_| run.ended.is_some());
        let chatting = chat.is_some();
        let Some(id) = chat.or_else(|| {
            run.term.clone().map(|term| TermId {
                machine: machine.clone(),
                term,
            })
        }) else {
            return;
        };
        let app = self.app.read(cx);
        let now = app
            .task_book(&machine)
            .and_then(|book| book.file.clock.as_ref())
            .map(host_now);
        let label = format!("{} {}", task.name, text::short_when(&run.at, now.as_ref()));
        let windows = app.machine(&machine).is_some_and(|m| m.windows);
        let repo = app.repo_name(&own_entry(&machine, windows, &task.repo));
        let page = cx.entity().downgrade();
        let run = run.id;
        // 不删东西、终端照常开着，按钮不用红的，回车就是确定。AI 任务没有「保留会话」，是闲置结束
        let repo = repo.to_string();
        let text = match (chatting, task.stays()) {
            (true, _) => tf!(
                "对话将移至会话页的「{repo}」，不再属于这次运行。此操作无法撤销。",
                repo
            ),
            (false, true) => tf!(
                "终端将移至会话页的「{repo}」，程序继续运行，不再自动结束。此操作无法撤销。",
                repo
            ),
            (false, false) => tf!(
                "终端将移至会话页的「{repo}」，程序继续运行，不再计入「保留会话」。此操作无法撤销。",
                repo
            ),
        };
        fr_ui::ui::confirm_in(
            tf!("将「{name}」转为普通会话？", name = label.as_str()),
            text,
            tr("转为普通会话"),
            false,
            window,
            cx,
            move |window, cx| {
                let (run, id, label) = (run.clone(), id.clone(), label.clone());
                page.update(cx, |page, cx| page.detach(run, id, label, window, cx))
                    .ok();
            },
        );
    }

    /// 问过以后真的转：`id` 是那次运行的终端，`label` 是转过去以后终端的名字。
    fn detach(
        &mut self,
        run: String,
        id: TermId,
        label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let machine = id.machine.clone();
        let ops = vec![TaskOp::Detach { run: run.clone() }];
        let done = self
            .app
            .update(cx, |app, cx| app.apply_tasks(&machine, ops, cx));
        cx.spawn_in(window, async move |this, cx| {
            // 做不了的 `apply_tasks` 已经说过了
            if done.await.is_none() {
                return;
            }
            this.update_in(cx, |this, window, cx| {
                // 会话页里按任务的名字认得出是哪一个
                this.board
                    .update(cx, |board, cx| board.rename(&id, &label, window, cx));
                // 还开着的是这一次才回到任务（运行记录推过来时 `sync_run` 也会关）
                // 挪到了哪里，转之前的说明和确认框里写着，不另提示
                if this.open_run.as_ref() == Some(&(machine, run)) {
                    this.close_run(window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// 「新建任务」：主机填这个窗口的那台（它能建任务时），仓库不替人填。
    pub(crate) fn new_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity().downgrade();
        let machine = self
            .app
            .read(cx)
            .task_hosts()
            .contains(&self.host)
            .then(|| self.host.clone());
        super::editor::open(
            self.app.clone(),
            super::editor::Start::New {
                machine,
                repo: None,
                preset: None,
                model: String::new(),
                effort: String::new(),
                prompt: String::new(),
            },
            Box::new(move |machine, id, cx| {
                page.update(cx, |page, cx| page.select(&machine, &id, cx))
                    .ok();
            }),
            window,
            cx,
        );
    }

    fn edit(
        &mut self,
        machine: String,
        task: TaskDef,
        copy: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = cx.entity().downgrade();
        let start = match copy {
            true => super::editor::Start::Copy { machine, task },
            false => super::editor::Start::Edit { machine, task },
        };
        super::editor::open(
            self.app.clone(),
            start,
            Box::new(move |machine, id, cx| {
                page.update(cx, |page, cx| page.select(&machine, &id, cx))
                    .ok();
            }),
            window,
            cx,
        );
    }

    fn remove(
        &mut self,
        machine: String,
        task: TaskDef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let app = self.app.clone();
        let page = cx.entity().downgrade();
        fr_ui::ui::confirm(
            tf!("删除定时任务「{name}」？", name = task.name.as_str()),
            tr("将删除运行记录，已打开的会话不受影响。此操作无法撤销。").to_string(),
            tr("删除"),
            true,
            window,
            cx,
            move |cx| {
                let ops = vec![TaskOp::Remove {
                    id: task.id.clone(),
                }];
                let done = app.update(cx, |app, cx| app.apply_tasks(&machine, ops, cx));
                let page = page.clone();
                cx.spawn(async move |cx| {
                    if done.await.is_some() {
                        page.update(cx, |page, cx| {
                            page.selected = None;
                            cx.notify();
                        })
                        .ok();
                    }
                })
                .detach();
            },
        );
    }

    fn set_enabled(&mut self, machine: &str, id: &str, enabled: bool, cx: &mut Context<Self>) {
        let ops = vec![TaskOp::Enable {
            id: id.to_string(),
            enabled,
        }];
        self.app
            .update(cx, |app, cx| app.apply_tasks(machine, ops, cx))
            .detach();
    }

    /// 「继续对话」：请主机开对话会话接着这次运行（kuaid 的 `task.continue`：带上这次的对话，接着程序
    /// 那边的会话）。开出来的算这次运行的：运行记录推过来以后右边原地换成它的对话页（[`Self::sync_chat`]），
    /// 光标进输入框。
    fn continue_run(
        &mut self,
        machine: &str,
        run: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.continuing.is_some() {
            return;
        }
        let Some(call) = self.app.read(cx).task_continue(machine, run) else {
            let host = self.app.read(cx).machine_name(machine);
            let text = tf!("{host} 未连接。", host);
            window.push_notification(fr_ui::failure::from_text(&text), cx);
            return;
        };
        self.continuing = Some(run.to_string());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = call.await;
            this.update_in(cx, |this, window, cx| {
                this.continuing = None;
                match result {
                    Ok(term) => {
                        log::info!("任务页：运行接着聊的对话 {term}");
                        this.chat_focus = true;
                        this.sync_run(window, cx);
                    }
                    Err(err) => {
                        let text = tf!("无法继续对话：{err}", err = format!("{err:#}"));
                        window.push_notification(fr_ui::failure::from_text(&text), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ---- 画 ----

    /// 任务卡片：上面一行标题、几个任务、「新建任务」，下面按主机列卡片。点卡片进详情。
    fn render_cards(&self, tasks: &[(String, TaskDef)], cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        let total = tasks.len();
        // 待查看的是几次运行，正在运行的是几个任务
        let (waiting, running, can_add) = {
            let app = self.app.read(cx);
            let board = self.board.read(cx);
            let (mut waiting, mut running) = (0, 0);
            for (machine, task) in tasks {
                let Some(book) = app.task_book(machine) else {
                    continue;
                };
                let mut busy = false;
                for run in book.file.runs_of(&task.id) {
                    let state = run_state(run, machine, book.live, board);
                    waiting += usize::from(fr_core::tasks::attention(&book.file, run, state));
                    busy |= state.going();
                }
                running += usize::from(busy);
            }
            let can_add = app
                .task_hosts()
                .iter()
                .any(|machine| self.machines(cx).contains(machine) || *machine == self.host);
            (waiting, running, can_add)
        };
        let summary = match (waiting, running) {
            (0, 0) => tf!("{n} 个任务", n = total),
            (0, _) => tf!("{n} 个任务 · {m} 个正在运行", n = total, m = running),
            _ => tf!("{n} 个任务 · {m} 次运行待查看", n = total, m = waiting),
        };
        let mut list = v_flex().gap(px(6.));
        let mut ix = 0;
        for machine in self.machines(cx) {
            let own: Vec<&TaskDef> = tasks
                .iter()
                .filter(|(m, _)| *m == machine)
                .map(|(_, task)| task)
                .collect();
            if own.is_empty() {
                continue;
            }
            let mut grid = h_flex().flex_wrap().items_stretch().gap(px(12.));
            for task in own {
                grid = grid.child(self.render_card(ix, &machine, task, cx));
                ix += 1;
            }
            list = list.child(self.render_host_head(&machine, cx)).child(grid);
        }
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .flex_none()
                    .px(px(28.))
                    .pt(px(22.))
                    .pb(px(10.))
                    .gap(px(12.))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(fr_ui::ui::text_px(18.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(fg)
                                    .child(tr("定时任务")),
                            )
                            .child(
                                ui::clipped("tasks-summary", summary)
                                    .text_size(fr_ui::ui::text_px(12.))
                                    .text_color(muted),
                            ),
                    )
                    .child(
                        Button::new("task-new")
                            .primary()
                            .small()
                            .icon(ui::icon(IconName::Plus))
                            .label(tr("新建任务"))
                            .disabled(!can_add)
                            .tooltip(match can_add {
                                true => tr("新建任务"),
                                false => tr("连接主机后才能新建任务。"),
                            })
                            .on_click(cx.listener(|this, _, window, cx| this.new_task(window, cx))),
                    ),
            )
            .child(
                div()
                    .id("task-cards")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(22.))
                    .pb(px(24.))
                    .child(list),
            )
            .into_any_element()
    }

    /// 主机这一组的标题：名字、时区；断开时下面一行「未连接」，列出的是断开前的内容。
    /// 没开开机时启动的提醒在任务详情和主机页，这里不写。
    fn render_host_head(&self, machine: &str, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, secondary) = (theme.muted_foreground, theme.secondary);
        let app = self.app.read(cx);
        let name = app.machine_name(machine);
        let book = app.task_book(machine);
        let zone = book
            .and_then(|book| book.file.clock.as_ref())
            .map(|clock| clock.offset_text());
        let live = book.is_some_and(|book| book.live);
        // 名字和时区一行，「未连接」另起一行：挤在一行时窄侧栏里名字只剩一个字
        v_flex()
            .id(SharedString::from(format!("task-host-{machine}")))
            .mx(px(6.))
            .mt(px(8.))
            .mb(px(2.))
            .px(px(8.))
            .gap(px(1.))
            .text_xs()
            .child(
                h_flex()
                    .h(px(22.))
                    .gap(px(6.))
                    .child(
                        Icon::new(if machine == LOCAL {
                            IconName::Monitor
                        } else {
                            IconName::Server
                        })
                        .size(px(13.))
                        .text_color(muted),
                    )
                    .child(
                        ui::clipped(
                            SharedString::from(format!("task-host-name-{machine}")),
                            name,
                        )
                        .font_weight(FontWeight::SEMIBOLD),
                    )
                    .children(zone.map(|zone| {
                        div()
                            .flex_none()
                            .px(px(5.))
                            .rounded(px(4.))
                            .bg(secondary)
                            .text_size(fr_ui::ui::text_px(10.5))
                            .text_color(muted)
                            .child(zone)
                    })),
            )
            .when(!live, |head| {
                head.child(
                    h_flex()
                        .min_w_0()
                        .pl(px(19.))
                        .gap(px(5.))
                        .text_color(muted)
                        .child(div().flex_none().size(px(6.)).rounded_full().bg(muted))
                        // 侧栏拖窄时截断，悬停看全文
                        .child(ui::clipped(
                            SharedString::from(format!("task-host-note-{machine}")),
                            tr("未连接"),
                        )),
                )
            })
            .into_any_element()
    }

    /// 一张任务卡片：程序图标和名字，什么时候运行，在哪个仓库；右上角是状态（运行中、待查看、
    /// 已暂停，别的写下次运行在多久以后）。
    fn render_card(
        &self,
        ix: usize,
        machine: &str,
        task: &TaskDef,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (border, hover, muted, fg, bg, accent) = (
            theme.border,
            theme.list_hover,
            theme.muted_foreground,
            theme.foreground,
            theme.background,
            theme.primary,
        );
        let app = self.app.read(cx);
        let book = app.task_book(machine);
        let live = book.is_some_and(|book| book.live);
        let windows = app.machine(machine).is_some_and(|m| m.windows);
        let place = place_name(app, machine, windows, task);
        let bound = !task.in_task_dir();
        let board = self.board.read(cx);
        let latest = book.and_then(|book| {
            book.file.runs_of(&task.id).find_map(|run| {
                let state = run_state(run, machine, live, board);
                let shown = state.going() || fr_core::tasks::attention(&book.file, run, state);
                shown.then_some(state)
            })
        });
        let now = book.and_then(|book| book.file.clock.as_ref()).map(host_now);
        let (right, color): (Option<String>, Hsla) = match latest {
            Some(state) => (Some(state.label().to_string()), state_color(state, cx)),
            None if !task.enabled => (Some(tr("已暂停").to_string()), muted),
            None => (
                now.and_then(|now| next_run(task, &now).map(|next| text::until(&next, &now))),
                muted,
            ),
        };
        let icon =
            fr_ui::presets::icon(&task.preset.icon)
                .size_4()
                .text_color(fr_ui::presets::color(
                    &task.preset.icon,
                    task.preset.hue,
                    cx,
                ));
        let (target_machine, target_id) = (machine.to_string(), task.id.clone());
        v_flex()
            .id(("task-card", ix))
            .w(px(300.))
            .p(px(14.))
            .gap(px(8.))
            .rounded(px(10.))
            .border_1()
            .border_color(border)
            .bg(bg)
            .cursor_pointer()
            .text_color(fg)
            .hover(|s| s.bg(hover).border_color(accent.opacity(0.5)))
            .when(!task.enabled, |card| card.opacity(0.75))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select(&target_machine, &target_id, cx);
            }))
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(div().flex_none().child(icon))
                    .child(
                        ui::clipped(("task-name", ix), task.name.clone())
                            .flex_1()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .children(right.map(|right| {
                        h_flex()
                            .flex_none()
                            .gap(px(4.))
                            .text_xs()
                            .text_color(color)
                            .when(latest.is_some(), |r| {
                                r.child(div().size(px(6.)).rounded_full().bg(color))
                            })
                            .child(right)
                    })),
            )
            .child(
                h_flex()
                    .gap(px(6.))
                    .text_xs()
                    .text_color(muted)
                    .child(ui::icon_small(IconName::Clock).flex_none())
                    .child(ui::clipped(("task-when", ix), text::when_runs(task))),
            )
            .child(
                h_flex()
                    .gap(px(6.))
                    .text_xs()
                    .text_color(muted)
                    .child(
                        ui::icon_small(match bound {
                            true => IconName::FolderGit2,
                            false => IconName::Folder,
                        })
                        .flex_none(),
                    )
                    .child(ui::clipped(("task-place", ix), place)),
            )
            .into_any_element()
    }

    fn render_empty(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        let can_add = !self.app.read(cx).task_hosts().is_empty();
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .px(px(32.))
            .text_color(muted)
            .child(Icon::new(IconName::Clock).size_8())
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fg)
                    .child(tr("暂无定时任务")),
            )
            .child(
                div()
                    .max_w(px(460.))
                    .text_sm()
                    .text_center()
                    .whitespace_normal()
                    .child(tr("主机按计划在终端运行程序并发送提示词，无需打开 Kuai。")),
            )
            .child(
                Button::new("task-new-empty")
                    .primary()
                    .icon(ui::icon(IconName::Plus))
                    .label(tr("新建任务"))
                    .disabled(!can_add)
                    .on_click(cx.listener(|this, _, window, cx| this.new_task(window, cx))),
            )
            .when(!can_add, |col| {
                col.child(div().text_xs().child(tr("连接主机后才能新建任务。")))
            })
            .into_any_element()
    }

    /// 选中的任务（选了仓库、运行的程序会问信任的）：问一下程序信任了它的仓库没有，详情上面提示
    /// 。换了任务、重新显示这一页时再问。没选仓库的任务目录每次运行前都会信任，不问。
    fn sync_trust(&mut self, current: Option<&(String, TaskDef)>, cx: &mut Context<Self>) {
        let key = current
            .filter(|(_, task)| !task.in_task_dir())
            .and_then(|(machine, task)| TrustKey::of(machine, task));
        if self.looked_trust == key {
            return;
        }
        self.looked_trust = key.clone();
        if let Some(key) = key {
            let app = self.app.clone();
            cx.defer(move |cx| app.update(cx, |app, cx| app.look_trust(&key, cx)));
        }
    }

    /// 选中的任务挂着触发器：问主机生效没有。
    fn sync_trigger(&mut self, current: Option<&(String, TaskDef)>, cx: &mut Context<Self>) {
        let key = current
            .filter(|(_, task)| task.on.is_some())
            .map(|(machine, task)| (machine.clone(), task.id.clone(), task.rev));
        let Some((machine, _, _)) = key.clone() else {
            return;
        };
        if self.looked_trigger == key {
            return;
        }
        let Some(conn) = (self.app.read(cx).live_conn(&machine))
            .filter(|conn| conn.can(fr_core::protocol::CAP_NOTIFY))
        else {
            return;
        };
        self.looked_trigger = key;
        let ask = conn.task_triggers();
        cx.spawn(async move |this, cx| {
            let Ok(got) = ask.await else {
                return;
            };
            this.update(cx, |this, cx| {
                this.triggers = Some((machine, got));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 详情上面：程序还没信任任务的仓库，运行会停在信任确认上（以前建的任务）。
    fn render_trust_bar(
        &self,
        machine: &str,
        task: &TaskDef,
        live: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let key = TrustKey::of(machine, task).filter(|_| live && !task.in_task_dir())?;
        let app = self.app.read(cx);
        let look = app.task_trust(&key)?;
        if look.trusted != Some(false) {
            return None;
        }
        let windows = app.machine(machine).is_some_and(|m| m.windows);
        let repo = app.repo_name(&own_entry(machine, windows, &task.repo));
        let warning = cx.theme().warning;
        let (machine, id) = (machine.to_string(), task.id.clone());
        Some(
            h_flex()
                .gap(px(10.))
                .px(px(12.))
                .py(px(8.))
                .rounded(px(8.))
                .border_1()
                .border_color(warning.opacity(0.45))
                .bg(warning.opacity(0.07))
                .text_sm()
                .child(
                    ui::icon(IconName::ShieldAlert)
                        .flex_none()
                        .text_color(warning),
                )
                .child(div().flex_1().min_w_0().whitespace_normal().child(tf!(
                    "{program} 尚未信任 {repo}，运行将等待确认。",
                    program = key.program.name,
                    repo = repo.to_string()
                )))
                .child(
                    Button::new("task-trust-now")
                        .small()
                        .flex_none()
                        .label(tr("信任此目录"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.trust_now(machine.clone(), id.clone(), window, cx)
                        })),
                )
                .into_any_element(),
        )
    }

    /// 「信任此目录」：替程序信任任务的仓库。任务还没记着「替程序信任」的记上，新建的工作树以后
    /// 也先信任、被改回去的运行前补上。信任好了提示自己消失，不另说一声。
    fn trust_now(
        &mut self,
        machine: String,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(task) = self
            .app
            .read(cx)
            .task_book(&machine)
            .and_then(|book| book.file.task(&id))
            .cloned()
        else {
            return;
        };
        let Some(key) = TrustKey::of(&machine, &task) else {
            return;
        };
        let granting = self.app.update(cx, |app, cx| app.grant_trust(&key, cx));
        cx.spawn_in(window, async move |this, cx| {
            let result = granting.await;
            this.update_in(cx, |this, window, cx| match result {
                Ok(_) if !task.trust => {
                    let mut task = task;
                    task.trust = true;
                    let ops = vec![TaskOp::Set {
                        task: Box::new(task),
                        new: false,
                    }];
                    this.app
                        .update(cx, |app, cx| app.apply_tasks(&machine, ops, cx))
                        .detach();
                }
                Ok(_) => {}
                Err(err) => {
                    let text = tf!("无法信任此目录：{err}", err = format!("{err:#}"));
                    window.push_notification(fr_ui::failure::from_text(&text), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn render_detail(
        &self,
        machine: &str,
        task: &TaskDef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, accent, warning, secondary, fg) = (
            theme.muted_foreground,
            theme.border,
            theme.primary,
            theme.warning,
            theme.secondary,
            theme.foreground,
        );
        let app = self.app.read(cx);
        let book = app.task_book(machine);
        let live = book.is_some_and(|book| book.live);
        let clock = book.and_then(|book| book.file.clock.clone());
        let host = app.machine_name(machine);
        let windows = app.machine(machine).is_some_and(|m| m.windows);
        // 没选仓库的写任务目录（`~/.kuai/tasks/…`）
        let repo = match task.in_task_dir() {
            true => text::task_dir(&task.dir).into(),
            false => app.repo_name(&own_entry(machine, windows, &task.repo)),
        };
        // 标题下面那一行：什么时候运行（哪台的时间），下次在什么时候
        let mut when = text::when_runs(task);
        if let Some(clock) = &clock
            && !matches!(task.schedule, Schedule::Manual)
        {
            when = match machine == LOCAL {
                true => tf!(
                    "{when}（本机时间，{zone}）",
                    when,
                    zone = clock.offset_text()
                ),
                false => tf!(
                    "{when}（{host} 时间，{zone}）",
                    when,
                    host = host.to_string(),
                    zone = clock.offset_text()
                ),
            };
        }
        let next: Option<String> = clock.as_ref().and_then(|clock| {
            let now = host_now(clock);
            let next = next_run(task, &now)?;
            let mut text = tf!(
                "下次运行 {when}（{until}",
                when = text::when(&next, &now),
                until = text::until(&next, &now)
            );
            let (local, _) = local_now();
            // 换成这台电脑在那一刻的本地时间（含夏令时）；和主机的写法一样就不重复写
            let local_next = super::local_of(&next, clock);
            if local_next != next {
                text.push_str(&tf!(
                    "，本机时间 {when}",
                    when = text::when(&local_next, &local)
                ));
            }
            text.push_str(tr("）"));
            Some(text)
        });
        let state_line = match (task.enabled, &task.schedule, &next) {
            (false, _, _) => Some(tr("已暂停").to_string()),
            (_, Schedule::Manual, _) => None,
            // 时间过了、还挂着触发器的仍会运行
            (_, _, None) if task.on.is_some() => None,
            (_, _, None) => Some(tr("不会再运行").to_string()),
            _ => next.clone(),
        };
        let icon_name = task.preset.icon.clone();
        let (m1, m2, m3, m4, m5) = (
            machine.to_string(),
            machine.to_string(),
            machine.to_string(),
            machine.to_string(),
            machine.to_string(),
        );
        let (t1, t2, t3) = (task.clone(), task.clone(), task.clone());
        let id_run = task.id.clone();
        let id_enable = task.id.clone();
        let enabled = task.enabled;
        let head = h_flex()
            .items_start()
            .gap(px(12.))
            .child(
                div()
                    .flex_none()
                    .size(px(40.))
                    .rounded(px(9.))
                    .bg(secondary)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        fr_ui::presets::icon(&icon_name)
                            .size_5()
                            .text_color(fr_ui::presets::color(&icon_name, task.preset.hue, cx)),
                    ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(4.))
                    .child(
                        ui::clipped("task-title", task.name.clone())
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    // 窗口窄、放不下一行时「下次运行」换到下一行，自己一行还放不下就折行，不截断；所以
                    // 中间不用「·」（换行后会落在第二行开头），靠空隙和颜色分开
                    .child(
                        h_flex()
                            .min_w_0()
                            .flex_wrap()
                            .gap_x(px(14.))
                            .gap_y(px(2.))
                            .text_xs()
                            .text_color(muted)
                            .child(div().min_w_0().whitespace_normal().child(when))
                            .children(state_line.map(|line| {
                                div()
                                    .min_w_0()
                                    .whitespace_normal()
                                    .text_color(fg)
                                    .child(line)
                            })),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(8.))
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .text_xs()
                            .text_color(muted)
                            .child(match enabled {
                                true => tr("已启用"),
                                false => tr("已暂停"),
                            })
                            .child(
                                Switch::new("task-enabled")
                                    .accessibility_label(tr("启用任务"))
                                    .small()
                                    .checked(enabled)
                                    .disabled(!live)
                                    .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                        this.set_enabled(&m1, &id_enable, *on, cx)
                                    })),
                            ),
                    )
                    .child(
                        Button::new("task-run")
                            .small()
                            .icon(ui::icon(IconName::Play))
                            .label(tr("立即运行"))
                            .disabled(!live)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.app
                                    .update(cx, |app, cx| app.run_task(&m2, &id_run, cx))
                            })),
                    )
                    .child(
                        Button::new("task-edit")
                            .small()
                            .icon(ui::icon(IconName::Pencil))
                            .label(tr("编辑"))
                            .disabled(!live)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.edit(m3.clone(), t1.clone(), false, window, cx)
                            })),
                    )
                    .child({
                        let page = cx.entity().downgrade();
                        Button::new("task-more")
                            .small()
                            .ghost()
                            .icon(ui::icon(IconName::Ellipsis))
                            .disabled(!live)
                            .dropdown_menu(move |menu, _, _| {
                                let (copy_page, remove_page) = (page.clone(), page.clone());
                                let (m4, m5, t2, t3) =
                                    (m4.clone(), m5.clone(), t2.clone(), t3.clone());
                                menu.item(PopupMenuItem::new(tr("复制为新任务…")).on_click(
                                    move |_, window, cx| {
                                        copy_page
                                            .update(cx, |page, cx| {
                                                page.edit(m4.clone(), t2.clone(), true, window, cx)
                                            })
                                            .ok();
                                    },
                                ))
                                .separator()
                                .item(
                                    PopupMenuItem::new(tr("删除…")).on_click(
                                        move |_, window, cx| {
                                            remove_page
                                                .update(cx, |page, cx| {
                                                    page.remove(m5.clone(), t3.clone(), window, cx)
                                                })
                                                .ok();
                                        },
                                    ),
                                )
                            })
                    }),
            );
        // 位置、终端预设、模型、思考深度、需要确认时、运行前检查（设了才有）
        // 各格按内容的宽度排、再平分剩下的宽度，一行放不下就换行：主机名、仓库名、模型名长的时候
        // 不被等分的格子截断（只有一格独占一行还放不下时才截断）
        let cell = |label: &'static str, value: AnyElement| {
            v_flex()
                .flex_auto()
                .min_w(px(120.))
                .gap(px(3.))
                .px(px(14.))
                .py(px(10.))
                .child(div().text_xs().text_color(muted).child(label))
                .child(value)
        };
        let value = |id: &'static str, text: SharedString| {
            ui::clipped(id, text).text_sm().into_any_element()
        };
        let location = h_flex()
            .min_w_0()
            .gap(px(6.))
            .child(
                ui::clipped("task-repo", format!("{host} / {repo}"))
                    .flex_shrink(1.)
                    .text_sm(),
            )
            .when(task.worktree.is_some(), |row| {
                row.child(
                    h_flex()
                        .flex_none()
                        .gap(px(3.))
                        .px(px(6.))
                        .rounded_full()
                        .border_1()
                        .border_color(border)
                        .text_xs()
                        .text_color(muted)
                        .child(Icon::new(IconName::GitBranch).size(px(11.)))
                        .child(tr("新工作树")),
                )
            })
            .into_any_element();
        let preset = h_flex()
            .min_w_0()
            .gap(px(6.))
            .child(
                fr_ui::presets::icon(&icon_name)
                    .size(px(14.))
                    .text_color(fr_ui::presets::color(&icon_name, task.preset.hue, cx)),
            )
            .child(ui::clipped("task-preset", task.preset.name.clone()).text_sm())
            .into_any_element();
        // 命令是自定义的：这三样没加进命令，要的话写在命令里
        let in_command = || {
            div()
                .text_sm()
                .text_color(muted)
                .child(tr("由命令指定"))
                .into_any_element()
        };
        let model = match (task.custom, task.model.is_empty()) {
            (true, _) => in_command(),
            (false, true) => value("task-model", tr("按程序设置").into()),
            (false, false) => ui::clipped("task-model", task.model.clone())
                .text_sm()
                .font_family(fr_ui::fonts::mono())
                .into_any_element(),
        };
        // Antigravity CLI 的模型名里带了档位的，写那一档（任务里存的思考深度是空的）
        let in_model = (fr_core::program::Program::with_args(&task.preset.command))
            .and_then(|program| program.effort_in_model(&task.model));
        let effort = match task.custom {
            true => in_command(),
            false => value(
                "task-effort",
                text::effort(in_model.unwrap_or(&task.effort)).into(),
            ),
        };
        let confirm = match task.custom {
            true => in_command(),
            false => value("task-confirm", text::confirm(task.confirm).into()),
        };
        let line = task.launch.line(fr_core::task::Shell::Posix);
        let command_row = h_flex()
            .min_w_0()
            .gap(px(8.))
            .px(px(14.))
            .py(px(9.))
            .border_t_1()
            .border_color(border)
            .text_xs()
            .child(div().flex_none().text_color(muted).child(tr("将运行")))
            .child(
                ui::clipped_with_tip(
                    "task-command",
                    fr_core::task::shown_command(&task.launch.command),
                    line,
                )
                .flex_shrink(1.)
                .font_family(fr_ui::fonts::mono()),
            )
            .child(
                div()
                    .flex_none()
                    .px(px(6.))
                    .rounded(px(4.))
                    .bg(accent.opacity(0.12))
                    .text_color(accent)
                    .child(match task.launch.prompt {
                        PromptVia::Arg => text::prompt_chip(&task.launch),
                        PromptVia::Paste => tr("提示词粘贴为首条消息").to_string(),
                    }),
            )
            .when(task.launch.exits, |row| {
                row.child(
                    div()
                        .flex_none()
                        .text_color(muted)
                        .child(tr("运行结束即退出")),
                )
            })
            .when(task.custom, |row| {
                row.child(
                    div()
                        .flex_none()
                        .px(px(6.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(border)
                        .text_color(muted)
                        .child(tr("自定义")),
                )
            });
        let trigger = (self.triggers.as_ref())
            .filter(|(at, _)| at == machine)
            .and_then(|(_, got)| got.look(task));
        let info = v_flex()
            .rounded(px(8.))
            .border_1()
            .border_color(border)
            .bg(secondary.opacity(0.5))
            .child(
                h_flex()
                    .flex_wrap()
                    .child(cell(tr("位置"), location))
                    .child(cell(tr("终端预设"), preset))
                    .child(cell(tr("模型"), model))
                    .child(cell(tr("思考深度"), effort))
                    .child(cell(tr("需要确认时"), confirm))
                    .when(!task.check.is_empty(), |row| {
                        row.child(cell(
                            tr("运行前检查"),
                            ui::clipped("task-check", task.check.clone())
                                .text_sm()
                                .font_family(fr_ui::fonts::mono())
                                .into_any_element(),
                        ))
                    })
                    .when_some(trigger.clone(), |row, look| {
                        row.child(cell(
                            tr("触发器"),
                            value("task-trigger-text", look.text.into()),
                        ))
                    }),
            )
            .child(command_row);
        let trigger_error = (trigger.map(|look| look.error))
            .filter(|error| live && task.enabled && !error.is_empty())
            .map(|error| {
                div()
                    .id("task-trigger-error")
                    .test_support()
                    .child(note_bar(
                        warning,
                        tf!("触发器未生效：{err}", err = error).into(),
                        None,
                        cx,
                    ))
            });
        let prompt = v_flex()
            .gap(px(6.))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("提示词")),
            )
            .child(
                div()
                    .px(px(14.))
                    .py(px(10.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(border)
                    .text_sm()
                    .whitespace_normal()
                    .child(task.prompt.clone()),
            );
        // 提醒：没连着；主机重启后不会运行
        let mut notes: Vec<AnyElement> = Vec::new();
        if !live {
            notes.push(note_bar(muted, super::offline_text().into(), None, cx));
        } else if task.enabled && (!matches!(task.schedule, Schedule::Manual) || task.on.is_some())
        {
            // 本机：Kuai 登录时启动，或者常驻进程自己开机启动（命令行单独开的）都算
            let daemon_on =
                (app.daemon(machine)).is_some_and(|daemon| daemon.status.autostart == Some(true));
            let autostart_off = match machine == LOCAL {
                true => !fr_ui::autostart::enabled() && !daemon_on,
                false => app
                    .daemon(machine)
                    .is_some_and(|daemon| daemon.status.autostart != Some(true)),
            };
            if autostart_off {
                let (text, link): (String, Option<(&'static str, TaskPageEvent)>) = match machine
                    == LOCAL
                {
                    true => (
                        tr("本机重启后，任务须等 Kuai 启动。可在设置中开启「登录时自动启动」。")
                            .to_string(),
                        None,
                    ),
                    false => (
                        tf!(
                            "{host} 重启后，任务须等待 Kuai 重连。",
                            host = host.to_string()
                        ),
                        Some((
                            tr("设为开机时启动…"),
                            TaskPageEvent::ShowHost(machine.to_string()),
                        )),
                    ),
                };
                notes.push(note_bar(warning, text.into(), link, cx));
            }
        }
        let runs = self.render_runs(machine, task, live, window, cx);
        let trust = self.render_trust_bar(machine, task, live, cx);
        v_flex()
            .w_full()
            .max_w(px(1000.))
            .mx_auto()
            .px(px(28.))
            .py(px(22.))
            .gap(px(16.))
            .child(head)
            .children(trust)
            .children(trigger_error)
            .child(info)
            .child(prompt)
            .children(notes)
            .child(runs)
            .into_any_element()
    }

    fn render_runs(
        &self,
        machine: &str,
        task: &TaskDef,
        live: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, accent, danger, warning, hover) = (
            theme.muted_foreground,
            theme.border,
            theme.primary,
            theme.danger,
            theme.warning,
            theme.list_hover,
        );
        let app = self.app.read(cx);
        let board = self.board.read(cx);
        let book = app.task_book(machine);
        let windows = app.machine(machine).is_some_and(|m| m.windows);
        let clock = book.and_then(|book| book.file.clock.clone());
        let now = clock.as_ref().map(host_now).unwrap_or_default();
        let runs: Vec<Run> = book
            .map(|book| book.file.runs_of(&task.id).cloned().collect())
            .unwrap_or_default();
        let explain = match (task.keep, task.worktree.is_some()) {
            (_, false) if task.stays() => {
                tr("回答完闲置 10 分钟后结束程序，仅保留最终画面，可继续对话。").to_string()
            }
            (_, true) if task.stays() => tr(
                "回答完闲置 10 分钟后结束程序，仅保留最终画面，可继续对话。删除会话时一并删除无改动的工作树。",
            )
            .to_string(),
            (0, false) => tr("保留全部运行会话。").to_string(),
            (0, true) => tr("保留全部运行会话；删除会话时一并删除无改动的工作树。").to_string(),
            (n, false) => tf!("保留最近 {n} 次运行的会话，更早的仅保留最终画面。", n),
            (n, true) => tf!(
                "保留最近 {n} 次运行的会话，更早的仅保留最终画面。删除会话时一并删除无改动的工作树。",
                n
            ),
        };
        // 说明放不下时换到标题下面一行，再放不下就折行，不截断
        let header = h_flex()
            .flex_wrap()
            .items_baseline()
            .gap_x(px(8.))
            .gap_y(px(2.))
            .child(
                div()
                    .flex_none()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("运行记录")),
            )
            .child(
                div()
                    .min_w_0()
                    .whitespace_normal()
                    .text_xs()
                    .text_color(muted)
                    .child(explain),
            );
        if runs.is_empty() {
            // AI 程序第一次在一个仓库里运行时先问信任不信任这个文件夹（OpenCode 不问）：没人在场的运行
            // 会停在那里。连着时常驻进程替程序信任（选了仓库又没信任的，上面有一条提示），不用再说
            let asks = task.program().is_some_and(|program| program.asks_trust())
                && app.live_conn(machine).is_none();
            let empty = match asks {
                true => tr("暂无运行记录。首次运行可能需要确认信任目录。"),
                false => tr("暂无运行记录"),
            };
            return v_flex()
                .gap(px(8.))
                .child(header)
                .child(
                    div()
                        .px(px(14.))
                        .py(px(18.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(border)
                        .text_sm()
                        .text_color(muted)
                        .whitespace_normal()
                        .child(empty),
                )
                .into_any_element();
        }
        let col = |w: f32| div().flex_none().w(px(w));
        let head_row = h_flex()
            .px(px(14.))
            .h(px(30.))
            .gap(px(10.))
            .text_xs()
            .text_color(muted)
            .border_b_1()
            .border_color(border)
            .child(col(128.).child(tr("开始时间")))
            .child(col(STATE_WIDTH).child(tr("状态")))
            .child(col(84.).child(tr("用时")))
            .child(div().flex_1().child(tr("最后一行")))
            .child(col(64.));
        let mut table = v_flex()
            .rounded(px(8.))
            .border_1()
            .border_color(border)
            .child(head_row);
        for (ix, run) in runs.iter().enumerate() {
            let state = run_state(run, machine, live, board);
            // 实际开始的时刻（主机时区）；补运行的计划时刻在前面，靠「补运行」标签区分
            let started = match (&clock, run.started) {
                (Some(clock), secs) if secs > 0 => text::when(&clock.wall_at(secs), &now),
                _ => text::when(&run.at, &now),
            };
            let tag = match run.trigger {
                Trigger::CatchUp => Some(tr("补运行")),
                Trigger::Manual => Some(tr("手动")),
                Trigger::Event => Some(tr("事件触发")),
                Trigger::Retry => Some(tr("重试")),
                Trigger::Scheduled => None,
            };
            let took = match (&run.wait, run.seconds) {
                (Some(wait), _) => fr_ui::proxy::waited(wait.since),
                (None, Some(seconds)) => text::duration(seconds),
                (None, None) => "—".into(),
            };
            // 工作树：会话还在写「工作树」，结束了有改动写改了几个文件（点了打开），没改动写已删除
            let tree: Option<AnyElement> = run.worktree.as_ref().map(|path| {
                let chip = h_flex()
                    .id(("task-run-tree", ix))
                    .flex_none()
                    .gap(px(3.))
                    .px(px(6.))
                    .rounded_full()
                    .border_1()
                    .text_xs()
                    .child(Icon::new(IconName::GitBranch).size(px(11.)));
                match run.changes {
                    Some(n) if n > 0 => {
                        let entry = own_entry(machine, windows, path);
                        chip.border_color(accent.opacity(0.5))
                            .text_color(accent)
                            .cursor_pointer()
                            .child(tf!("{n} 个文件有改动", n))
                            .tooltip(|window, cx| ui::tip(tr("打开工作树"), window, cx))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(TaskPageEvent::OpenRepo(entry.clone()))
                            }))
                            .into_any_element()
                    }
                    Some(_) => chip
                        .border_color(border)
                        .text_color(muted)
                        .child(tr("工作树已删除"))
                        .into_any_element(),
                    // 结束了却没记成删了：读不出有没有改动、没删掉，留着（原因在说明里）
                    None if run.ended.is_some() && !run.detached => {
                        let entry = own_entry(machine, windows, path);
                        chip.border_color(accent.opacity(0.5))
                            .text_color(accent)
                            .cursor_pointer()
                            .child(tr("工作树已保留"))
                            .tooltip(|window, cx| ui::tip(tr("打开工作树"), window, cx))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(TaskPageEvent::OpenRepo(entry.clone()))
                            }))
                            .into_any_element()
                    }
                    None => {
                        let at = SharedString::from(path.clone());
                        chip.border_color(border)
                            .text_color(muted)
                            .child(trc("运行记录", "工作树"))
                            .tooltip(move |window, cx| ui::tip(at.clone(), window, cx))
                            .into_any_element()
                    }
                }
            });
            let last: (String, Option<Hsla>) = match state {
                RunState::Proxy => {
                    let proxy = run.wait.as_ref().map(|wait| wait.proxy.as_str());
                    (
                        tf!("无法连接 {proxy}", proxy = proxy.unwrap_or_default()),
                        Some(muted),
                    )
                }
                RunState::Skipped => (text::reason(&run.reason).to_string(), Some(muted)),
                state if state.failed() && !run.reason.is_empty() => {
                    (run.reason.clone(), Some(danger))
                }
                // 运行了但要人处理（信任没写上、提示词没送到）：显示原因
                _ if !run.reason.is_empty() => (run.reason.clone(), Some(warning)),
                _ => (run.last.clone(), None),
            };
            // 会话还开着的：点这一行（或者「打开」）右边换成它的终端；结束了、存了画面的：点这一行
            // （或者「查看」）右边换成存下的画面
            // 接着聊的对话还在的：点这一行右边是它的对话页
            let chatting = own_chat(run, machine).is_some_and(|id| board.row(&id).is_some());
            let opens = (run.enterable(state) || chatting) && live;
            let views = state.over() && run.ended.is_some() && run.screen && live;
            let open = {
                let (machine, task_id, run_id) =
                    (machine.to_string(), task.id.clone(), run.id.clone());
                move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    this.open_run(&machine, &task_id, &run_id, window, cx)
                }
            };
            // 转成了普通会话、会话还在：到会话页看它
            let detached = run
                .term
                .as_ref()
                .filter(|_| state == RunState::Detached)
                .map(|term| TermId {
                    machine: machine.to_string(),
                    term: term.clone(),
                })
                .filter(|id| board.row(id).is_some());
            let action: Option<AnyElement> = match state {
                _ if opens => {
                    let open = open.clone();
                    Some(
                        link_text(("task-run-open", ix), tr("打开"), accent)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                open(this, window, cx)
                            }))
                            .into_any_element(),
                    )
                }
                RunState::Proxy => {
                    let (machine, run_id) = (machine.to_string(), run.id.clone());
                    Some(
                        link_text(("task-run-cancel", ix), tr("取消"), accent)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let (machine, run_id) = (machine.clone(), run_id.clone());
                                this.app.update(cx, |app, cx| {
                                    app.cancel_task_wait(&machine, &run_id, cx)
                                });
                            }))
                            .into_any_element(),
                    )
                }
                RunState::Detached => detached.map(|id| {
                    link_text(("task-run-session", ix), tr("打开会话"), accent)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(TaskPageEvent::OpenTerminal(id.clone()))
                        }))
                        .into_any_element()
                }),
                _ if views => {
                    let open = open.clone();
                    Some(
                        link_text(("task-run-screen", ix), tr("查看"), accent)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                open(this, window, cx)
                            }))
                            .into_any_element(),
                    )
                }
                _ => None,
            };
            let color = state_color(state, cx);
            let hollow = matches!(
                state,
                RunState::Ended | RunState::Skipped | RunState::Detached
            );
            table = table.child(
                h_flex()
                    .id(("task-run", ix))
                    .px(px(14.))
                    .min_h(px(34.))
                    .gap(px(10.))
                    .text_xs()
                    .when(ix > 0, |row| row.border_t_1().border_color(border))
                    .hover(|s| s.bg(hover))
                    .when(opens || views, |row| {
                        row.cursor_pointer().on_click(
                            cx.listener(move |this, _, window, cx| open(this, window, cx)),
                        )
                    })
                    .child(
                        col(128.)
                            .flex()
                            .gap(px(4.))
                            .items_center()
                            .child(started.clone())
                            .children(tag.map(|tag| {
                                div()
                                    .px(px(4.))
                                    .rounded(px(3.))
                                    .border_1()
                                    .border_color(border)
                                    .text_size(fr_ui::ui::text_px(10.5))
                                    .text_color(muted)
                                    .child(tag)
                            })),
                    )
                    .child(
                        col(STATE_WIDTH)
                            .flex()
                            .gap(px(5.))
                            .items_center()
                            .text_color(color)
                            .child(match state {
                                RunState::Proxy => Icon::new(IconName::LoaderCircle)
                                    .size(px(11.))
                                    .flex_none()
                                    .into_any_element(),
                                _ => div()
                                    .flex_none()
                                    .size(px(7.))
                                    .rounded_full()
                                    .when(hollow, |dot| dot.border_1().border_color(color))
                                    .when(!hollow, |dot| dot.bg(color))
                                    .into_any_element(),
                            })
                            .child(state.label()),
                    )
                    .child(col(84.).text_color(muted).child(took))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(6.))
                            .children(tree)
                            .child(
                                ui::clipped(("task-run-last", ix), last.0)
                                    .flex_shrink(1.)
                                    .font_family(fr_ui::fonts::mono())
                                    .when_some(last.1, |t, color| t.text_color(color)),
                            ),
                    )
                    .child(col(64.).flex().justify_end().children(action)),
            );
        }
        v_flex()
            .gap(px(8.))
            .child(header)
            .child(table)
            .into_any_element()
    }

    /// 打开着的一次运行：顶上一条（「←」回到任务、什么时候的运行、状态、用时和位置、「转为普通会话」
    /// 「结束」），下面一行说明，再下面全是它的终端；终端结束了、接着聊的对话还在的，下面是对话页。
    fn render_run(
        &self,
        machine: &str,
        task: &TaskDef,
        run: &Run,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, primary, secondary, bg, fg) = (
            theme.muted_foreground,
            theme.border,
            theme.primary,
            theme.secondary,
            theme.background,
            theme.foreground,
        );
        let app = self.app.read(cx);
        let board = self.board.read(cx);
        let book = app.task_book(machine);
        let live = book.is_some_and(|book| book.live);
        let now = book
            .and_then(|book| book.file.clock.as_ref())
            .map(host_now)
            .unwrap_or_default();
        let host = app.machine_name(machine);
        let windows = app.machine(machine).is_some_and(|m| m.windows);
        let repo = place_name(app, machine, windows, task);
        // 没选仓库的：会话页按仓库分组，放不进去，运行只在这里看
        let in_task_dir = task.in_task_dir();
        let meta_place = match in_task_dir {
            true => text::task_dir(&task.dir).into(),
            false => repo.clone(),
        };
        let state = run_state(run, machine, live, board);
        let color = state_color(state, cx);
        // 停下过就是记下的用时；还在干的写已经运行了多久
        let took = match run.seconds {
            Some(seconds) => tf!("用时 {took}", took = text::duration(seconds)),
            None => tf!(
                "已运行 {took}",
                took = text::duration(super::now_secs().saturating_sub(run.started))
            ),
        };
        let meta = format!("{took} · {host} / {meta_place}");
        let back = h_flex()
            .id("task-run-back")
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
        let title = text::when(&run.at, &now);
        // 结束了的：存下的画面，上面一条和归档一样的横幅；没有转为普通会话、结束
        let ended = run.ended.is_some();
        // 结束了、接着聊的对话还在：和开着的终端一样，右边是它，顶上有转为普通会话、结束
        let chat = (self.chat.as_ref())
            .filter(|chat| ended && own_chat(run, machine).as_ref() == Some(&chat.id))
            .map(|chat| chat.view.clone());
        let raw = self.raw_chat(run, machine, cx).is_some();
        let chatting = chat.is_some() || raw;
        let hollow = state == RunState::Ended;
        let chip = h_flex()
            .flex_none()
            .gap(px(5.))
            .text_xs()
            .text_color(color)
            .child(
                div()
                    .flex_none()
                    .size(px(7.))
                    .rounded_full()
                    .when(hollow, |dot| dot.border_1().border_color(color))
                    .when(!hollow, |dot| dot.bg(color)),
            )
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
                    .child(title),
            )
            .child(chip)
            .child(
                ui::clipped("task-run-meta", meta)
                    .flex_1()
                    .text_xs()
                    .text_color(muted),
            )
            .when((!ended || chatting) && !in_task_dir, |head| {
                head.child(
                    Button::new("task-run-detach")
                        .small()
                        .icon(ui::icon(IconName::SquareArrowOutUpRight))
                        .label(tr("转为普通会话"))
                        .disabled(!live)
                        .on_click(cx.listener(|this, _, window, cx| this.detach_run(window, cx))),
                )
            })
            .when(!ended || chatting, |head| {
                head.child(
                    Button::new("task-run-end")
                        .small()
                        .icon(ui::icon(IconName::Square))
                        .label(tr("结束"))
                        .disabled(!live)
                        .on_click(cx.listener(|this, _, window, cx| this.end_run(window, cx))),
                )
            });
        if ended && !chatting {
            let banner = self.render_ended_banner(machine, task, run, cx);
            let body = self.render_screen(&host, &centered_text(muted), cx);
            return v_flex()
                .size_full()
                .bg(bg)
                .child(head)
                .child(div().flex_none().pt(px(8.)).child(banner))
                .child(body)
                .into_any_element();
        }
        let note = h_flex()
            .flex_none()
            .gap(px(6.))
            .px(px(14.))
            .py(px(6.))
            .border_b_1()
            .border_color(border)
            .bg(secondary.opacity(0.5))
            .text_xs()
            .text_color(muted)
            .child(Icon::new(IconName::Info).size(px(13.)))
            .child(div().min_w_0().whitespace_normal().child(
                match (in_task_dir, task.stays()) {
                    (true, _) if chatting => {
                        tr("可继续对话。未关联仓库的任务仅在定时任务中查看运行。").to_string()
                    }
                    (false, _) if chatting => tf!(
                        "可继续对话。转为普通会话后，对话将移至会话页的「{repo}」。",
                        repo = repo.to_string()
                    ),
                    (true, _) => {
                        tr("可继续输入。未关联仓库的任务仅在定时任务中查看运行。").to_string()
                    }
                    // AI 任务没有「保留会话」，是闲置结束
                    (false, true) => tf!(
                        "可继续输入。转为普通会话后，终端将移至会话页的「{repo}」，不再自动结束。",
                        repo = repo.to_string()
                    ),
                    (false, false) => tf!(
                        "可继续输入。转为普通会话后，终端将移至会话页的「{repo}」，不再计入「保留会话」。",
                        repo = repo.to_string()
                    ),
                },
            ));
        let typing = self.typing(window, cx);
        let centered = centered_text(muted);
        let body = match &self.peek {
            _ if chat.is_some() => div().flex_1().min_h_0().children(chat).into_any_element(),
            Some(peek) => div()
                .relative()
                .flex_1()
                .min_h_0()
                // 点进终端里焦点就换了（终端自己接的）：这一页跟着重画，顶上的细线才跟得上
                .on_any_mouse_down(cx.listener(|_, _, _, cx| cx.notify()))
                .child(peek.view.clone())
                // 正在输入：画面顶上一条主色细线（和会话页一样）
                .when(typing, |el| {
                    el.child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .h(px(2.))
                            .bg(primary),
                    )
                })
                .into_any_element(),
            None if !live || state == RunState::Unknown => centered()
                .child(Icon::new(IconName::Unplug).size(px(28.)))
                .child(tf!("{host} 未连接，终端状态未知。", host))
                .into_any_element(),
            None => centered().child(tr("正在连接终端…")).into_any_element(),
        };
        v_flex()
            .size_full()
            .bg(bg)
            .child(head)
            .child(note)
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
        let mut detail = match run.idle_closed {
            true => tr("· 闲置 10 分钟后结束").to_string(),
            false => String::new(),
        };
        let icon = Icon::new(IconName::SquareTerminal).size(px(14.));
        let windows = (self.app.read(cx).machine(machine)).is_some_and(|m| m.windows);
        let tree = kept_worktree(run).map(|path| own_entry(machine, windows, path));
        let interactive = match run.launch.is_empty() {
            false => run.stays,
            true => task.stays(),
        };
        let resume = fr_core::tasks::continue_target(run).map(|_| ());
        if let (Err(why), true) = (resume, interactive) {
            let why = format!("· {why}");
            detail = match detail.is_empty() {
                true => why,
                false => format!("{detail} {why}"),
            };
        }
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
        ui::banner("task-run-ended", icon, tr("已结束"), detail, cx)
            .children(tree.map(|entry| {
                Button::new("task-run-tree")
                    .small()
                    .ghost()
                    .label(tr("打开工作树"))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(TaskPageEvent::OpenRepo(entry.clone()))
                    }))
            }))
            .children(resume.ok().map(|()| {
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

    /// 结束了的运行存下的画面，和归档的一样放在圆角框里；还在读、读不到、主机没连着时写一句。
    fn render_screen(
        &self,
        host: &str,
        centered: &dyn Fn() -> Div,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (bg, border, danger) = (theme.background, theme.border, theme.danger);
        match self.screen.as_ref().map(|shown| shown.view.as_ref()) {
            Some(Some(Ok(view))) => div()
                .relative()
                .flex_1()
                .min_h_0()
                .mx(px(12.))
                .mb(px(12.))
                .p(px(4.))
                .rounded(px(12.))
                .border_1()
                .border_color(border)
                .bg(bg)
                .overflow_hidden()
                .child(view.clone())
                .into_any_element(),
            Some(Some(Err(err))) => centered()
                .text_color(danger)
                .child(err.clone())
                .into_any_element(),
            Some(None) => centered().child(tr("正在读取…")).into_any_element(),
            None => centered()
                .child(Icon::new(IconName::Unplug).size(px(28.)))
                .child(tf!("{host} 未连接。", host))
                .into_any_element(),
        }
    }
}

/// 运行的画面没有时，居中写的一句话。
fn centered_text(muted: Hsla) -> impl Fn() -> Div {
    move || {
        v_flex()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .gap_3()
            .px(px(24.))
            .text_color(muted)
            .text_size(fr_ui::ui::text_px(13.))
    }
}

/// 一行提醒：灰色（没连着）或黄色（主机重启后不运行），后面可以跟一个链接。
/// 任务在哪运行的简称（侧栏、运行的说明里）：仓库名；没选仓库的是「任务目录」。
fn place_name(app: &AppState, machine: &str, windows: bool, task: &TaskDef) -> SharedString {
    match task.in_task_dir() {
        true => tr("任务目录").into(),
        false => app.repo_name(&own_entry(machine, windows, &task.repo)),
    }
}

fn note_bar(
    color: Hsla,
    text: SharedString,
    link: Option<(&'static str, TaskPageEvent)>,
    cx: &Context<TaskPage>,
) -> AnyElement {
    let accent = cx.theme().primary;
    let mut link = link;
    h_flex()
        .gap(px(8.))
        .px(px(14.))
        .py(px(9.))
        .rounded(px(8.))
        .bg(color.opacity(0.12))
        .text_xs()
        .child(
            Icon::new(IconName::TriangleAlert)
                .size(px(13.))
                .text_color(color),
        )
        .child(div().min_w_0().whitespace_normal().child(text))
        .children(link.take().map(|(label, event)| {
            let event = std::cell::RefCell::new(Some(event));
            div()
                .id("task-note-link")
                .flex_none()
                .text_color(accent)
                .cursor_pointer()
                .hover(|s| s.underline())
                .child(label)
                .on_click(cx.listener(move |_, _, _, cx| {
                    if let Some(event) = event.borrow_mut().take() {
                        cx.emit(event);
                    }
                }))
        }))
        .into_any_element()
}

fn link_text(id: impl Into<ElementId>, label: &'static str, color: Hsla) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .text_color(color)
        .cursor_pointer()
        .hover(|s| s.underline())
        .child(label)
}

impl Render for TaskPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let waiting = self.visible && {
            let app = self.app.read(cx);
            (self.machines(cx).iter()).any(|machine| {
                app.task_book(machine).is_some_and(|book| {
                    (book.file.runs.iter()).any(|run| run.outcome == Outcome::Waiting)
                })
            })
        };
        match (waiting, self.wait_tick.is_some()) {
            (true, false) => {
                self.wait_tick = Some(cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor().timer(WAIT_TICK).await;
                        if this.update(cx, |_, cx| cx.notify()).is_err() {
                            return;
                        }
                    }
                }));
            }
            (false, true) => self.wait_tick = None,
            _ => {}
        }
        let (background, muted, fg) = {
            let theme = cx.theme();
            (theme.background, theme.muted_foreground, theme.foreground)
        };
        // 这台主机上的任务：(主机, 任务)
        let tasks: Vec<(String, TaskDef)> = {
            let app = self.app.read(cx);
            self.machines(cx)
                .into_iter()
                .flat_map(|machine| {
                    let list: Vec<TaskDef> = app
                        .task_book(&machine)
                        .map(|book| book.file.tasks.clone())
                        .unwrap_or_default();
                    list.into_iter().map(move |task| (machine.clone(), task))
                })
                .collect()
        };
        // 打开着详情的不在了（删了、主机移除了）：回到卡片。那台的任务还没读到时先留着：刚换回这台
        // 主机、它还在连，读到了接着显示
        let current = self.selected.as_ref().and_then(|(machine, id)| {
            tasks
                .iter()
                .find(|(m, task)| m == machine && task.id == *id)
                .cloned()
        });
        let loaded = (self.selected.as_ref())
            .is_none_or(|(machine, _)| self.app.read(cx).task_book(machine).is_some());
        if current.is_none() && loaded {
            self.selected = None;
        }
        self.sync_trust(current.as_ref(), cx);
        self.sync_trigger(current.as_ref(), cx);
        // 打开着的那次运行（是这个任务的）：整块是它的终端或者存下的画面，不滚动
        let opened = self.opened(cx).filter(|(machine, task, _)| {
            current
                .as_ref()
                .is_some_and(|(m, t)| m == machine && t.id == task.id)
        });
        let main = match (opened, &current) {
            (Some((machine, task, run)), _) => div()
                .id("task-main")
                .size_full()
                .child(self.render_run(&machine, &task, &run, window, cx)),
            (None, Some((machine, task))) => v_flex()
                .id("task-main")
                .size_full()
                // 回到卡片
                .child(
                    h_flex().flex_none().px(px(20.)).pt(px(12.)).child(
                        h_flex()
                            .id("task-back")
                            .h(px(26.))
                            .px(px(8.))
                            .gap(px(5.))
                            .rounded(px(ui::RADIUS))
                            .cursor_pointer()
                            .text_size(fr_ui::ui::text_px(12.5))
                            .text_color(muted)
                            .hover(|s| s.text_color(fg))
                            .child(ui::icon_small(IconName::ArrowLeft))
                            .child(tr("定时任务"))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.show_cards(window, cx)),
                            ),
                    ),
                )
                .child(
                    div()
                        .id("task-detail")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(self.render_detail(machine, task, window, cx)),
                ),
            (None, None) if tasks.is_empty() => div()
                .id("task-main")
                .size_full()
                .child(self.render_empty(cx)),
            (None, None) => div()
                .id("task-main")
                .size_full()
                .child(self.render_cards(&tasks, cx)),
        };
        div()
            .size_full()
            .bg(background)
            .track_focus(&self.focus)
            .child(main)
    }
}
