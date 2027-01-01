//! 「定时任务」页：左边一列任务，右边一块圆角的面，是选中的那个的详情和运行记录；窄了上下排。没选过的
//! 看第一个。
//!
//! 时间都按我的时区写，主机的钟不一样时后面附主机的，运行记录里悬停才看（见 [`fr_core::task_time`]）；
//! 不按我的时区运行的任务标明按谁的。常驻进程不在这里配置：主机重启后任务不会运行时，详情里有一条提醒，
//! 点了去主机页。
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

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fr_channel::{Channel, Connection};
use fr_chat::chat::{ChatEvent, ChatView};
use fr_chat::cover::Cover;
use fr_core::i18n::{tr, trc};
use fr_core::program::Program;
use fr_core::schedule::Schedule;
use fr_core::task::PromptVia;
use fr_core::task_time::Times;
use fr_core::tasks::{Outcome, Run, RunLook, RunState, Task as TaskDef, TaskOp};
use fr_core::tf;
use fr_front::runner::Runners;
use fr_front::task_edit::Kit;
use fr_front::{task_run, tasks as front};
use fr_term::term_board::{Shown, TermBoard, TermId};
use fr_term::terminal::{FRAME, LinkBase, TerminalEvent, TerminalView};
use fr_ui::app_state::AppState;
use fr_ui::kinds::{self, Lacks};
use fr_ui::lay::{self, Look};
use fr_ui::machines::{LOCAL, machine_of, own_entry};
use fr_ui::settings::RepoEntry;
use fr_ui::{runner, ui};
use gpui_kit::assets::IconName;
use gpui_kit::base::ObservedElement;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{TrustKey, text};

mod run;

/// 隔这么久重画一遍：「21 小时后」「现在 12:14」要跟着走
const TICK: Duration = Duration::from_secs(20);
/// 有运行在等代理时隔这么久重画一遍（[`TaskPage::wait_tick`]）
const WAIT_TICK: Duration = Duration::from_secs(1);
/// 运行记录窄于这么多时一次运行折成两行
const RUNS_MIN: f32 = 480.;
/// 当终端看着这么久的，连上对话也不自己换过去（同会话页）
const STAY: Duration = Duration::from_secs(3);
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
    /// 点了对话里电脑 `from` 上写着的会话号
    OpenNumber { from: String, number: String },
    /// 在标签页中打开（工作树里有改动的那一次）
    OpenRepo(RepoEntry),
    /// 接着聊的对话 `chat` 里输入了恢复会话的命令：会话页弹框，`query` 是后面带的字
    Resume {
        chat: Entity<ChatView>,
        query: String,
    },
    /// 「导出…」：导出对话 `talk`（`run:` 加运行的编号），`title` 是默认的文件名
    Export { talk: TermId, title: String },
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
    /// 接着聊的会话休眠了：盖在画面上的对话（见 [`TaskPage::sync_cover`]）
    cover: Option<Cover>,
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

/// 打开着的那次运行已经结束：AI 程序自己存的对话，只能看（[`ChatView::transcript`]）。和归档一样，读到了
/// 才盖住存下的画面。
struct RunTalk {
    /// `run:` 加运行的编号
    id: TermId,
    view: Entity<ChatView>,
    /// 点了回复里仓库中的文件；读到了
    _events: [Subscription; 2],
}

/// 打开着的那次运行已经结束：存下的画面，和归档一样只读显示（[`TerminalView::replay`]）。
struct RunScreen {
    /// 哪台主机上的哪一次
    machine: String,
    run: String,
    /// 画面；还在读是 None，读不到是原因
    view: Option<Result<Entity<TerminalView>, String>>,
    /// 用哪条连接读的
    conn: Arc<Connection>,
    /// 画面里按住 Ctrl 单击了仓库里的文件
    _events: Option<Subscription>,
    _load: Task<()>,
}

pub struct TaskPage {
    app: Entity<AppState>,
    board: Entity<TermBoard>,
    /// 只列这台主机上的任务（经它连的主机上的也算）：一个窗口只属于一台主机
    host: String,
    /// 看着的：哪台主机上的哪个任务。没有时是第一个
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
    /// 右边正当终端看着（记在 [`Self::show_key`] 上）、从什么时候起：看了一阵的，后来认出它连着对话也不换过去
    plain: Option<(TermId, Instant)>,
    /// 右边刚才是对话的：断线、常驻进程重启时一时认不出，认出来了照旧换回去
    talked: Option<TermId>,
    /// 那次运行存下的对话；不换成对话、主机没连着时没有
    talk: Option<RunTalk>,
    /// 切过看终端（存下的画面）还是对话的，编号见 [`Self::show_key`]；没切过的照设置
    talk_show: HashMap<TermId, bool>,
    /// 从「搜索对话」来的，对话还没读到：在里面找什么、停在哪一条
    find_next: Option<(String, String)>,
    /// 刚点了「继续对话」：对话页建好以后光标进它的输入框
    chat_focus: bool,
    /// 那次运行设了步骤：看着第几步
    look: Option<run::Look>,
    /// 看着的那一步的输出；看着运行内容时没有
    step: Option<run::StepShown>,
    /// 左边那一栏步骤滚到哪了
    rail: ScrollHandle,
    /// 上一帧量到的宽
    width: Rc<Cell<f32>>,
    /// 上一帧量到的运行记录的宽
    runs: Rc<Cell<f32>>,
    /// 任务用着的插件停用、卸载了：写什么、能怎么办
    lacks: Entity<Lacks>,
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

/// 状态、步骤的颜色：[`front::tone_of`] 的几样，别的是灰的。
fn tone_color(tone: &str, cx: &App) -> Hsla {
    let theme = cx.theme();
    match tone {
        "acc" => theme.foreground,
        "warn" => theme.warning,
        "ok" => theme.foreground,
        "bad" => theme.danger,
        _ => theme.muted_foreground,
    }
}

/// 一次运行的状态写成什么颜色：等着的琥珀，没成的红，别的灰。
fn state_color(state: RunState, cx: &App) -> Hsla {
    match front::tone_of(state) {
        tone @ ("warn" | "bad") => tone_color(tone, cx),
        _ => cx.theme().muted_foreground,
    }
}

/// 主机 `machine` 上几个任务最近一次没成（左栏「定时任务」右边）。
pub fn failures(app: &AppState, board: &TermBoard, machine: &str) -> usize {
    app.task_book(machine).map_or(0, |book| {
        front::failures(&book.file, |run| run_state(run, machine, book.live, board))
    })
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
    fr_core::tasks::run_state(run, look, chat_status(run, machine, board), live)
}

/// 这次运行接着聊的会话怎么样；没有、不在会话列表里是 None。
fn chat_status(run: &Run, machine: &str, board: &TermBoard) -> Option<fr_core::agent::Status> {
    let row = board.row(&own_chat(run, machine)?)?;
    fr_core::session_state::chat_status(row.talk.as_ref(), row.hook)
}

/// 这次运行接着聊的对话会话（[`Run::own_chat`]）在主机 `machine` 上的编号。
fn own_chat(run: &Run, machine: &str) -> Option<TermId> {
    run.own_chat().map(|chat| TermId {
        machine: machine.to_string(),
        term: chat.to_string(),
    })
}

/// 这次运行结束了，接着聊的对话会话。
fn continued(run: &Run, machine: &str) -> Option<TermId> {
    own_chat(run, machine).filter(|_| run.ended.is_some())
}

/// 还开着的会话：这次运行自己的终端，结束了的是接着聊的对话。在不在会话列表里另看。
fn session_of(run: &Run, machine: &str) -> Option<TermId> {
    match run.ended {
        Some(_) => own_chat(run, machine),
        None => run.term.clone().map(|term| TermId {
            machine: machine.to_string(),
            term,
        }),
    }
}

/// 这次运行切成看对话还是看终端记在哪：开着时切过的，结束了照旧，同 [`talk_id`]；接着聊的是另一个会话，记它的。
fn show_key(run: &Run, machine: &str) -> TermId {
    continued(run, machine).unwrap_or_else(|| talk_id(machine, run))
}

/// 结束了的运行存下的对话的编号，向主机读对话、记切换都用它。
fn talk_id(machine: &str, run: &Run) -> TermId {
    TermId {
        machine: machine.to_string(),
        term: format!("{}{}", fr_core::protocol::RUN_TERM, run.id),
    }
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

impl TaskPage {
    pub fn new(
        app: Entity<AppState>,
        board: Entity<TermBoard>,
        host: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let lacks = cx.new(|_| Lacks::new(app.clone()));
        // 任务、终端列表变了：打开着的那次运行的画面跟上（结束了就回到详情）
        let subscriptions = vec![
            cx.observe(&lacks, |_, _, cx| cx.notify()),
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
            plain: None,
            talked: None,
            talk: None,
            talk_show: HashMap::new(),
            find_next: None,
            chat_focus: false,
            look: None,
            step: None,
            rail: ScrollHandle::new(),
            width: Rc::default(),
            runs: Rc::default(),
            lacks,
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
        self.step = None;
        self.talk = None;
        cx.notify();
    }

    /// 窗口换到另一台主机：只列它的任务。记下原来那台打开着哪个任务的详情，换回来时接着看它（任务
    /// 已经删了的看第一个，见 `render`）；打开着的那次运行收起。
    pub fn set_host(&mut self, host: String, cx: &mut Context<Self>) {
        if self.host != host {
            let old = std::mem::replace(&mut self.host, host);
            match self.selected.take() {
                Some(selected) => self.left.insert(old, selected),
                None => self.left.remove(&old),
            };
            self.selected = self.left.get(&self.host).cloned();
            self.drop_run();
            cx.notify();
        }
    }

    /// 选中的任务：(主机, 任务编号)；没选过是 None。
    pub fn selected(&self) -> Option<&(String, String)> {
        self.selected.as_ref()
    }

    /// 回到任务列表（左边的「定时任务」）。
    pub fn show_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_run(window, cx);
        cx.notify();
    }

    /// 看着一次运行时，后退（标题栏的 ←）先回到它的任务。没看着的是 false。
    pub fn back_step(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let on = self.opened(cx).is_some();
        if on {
            self.close_run(window, cx);
        }
        on
    }

    /// 后退会回到哪个任务（标题栏后退按钮的提示）。
    pub fn back_label(&self, cx: &App) -> Option<SharedString> {
        let (_, task, _) = self.opened(cx)?;
        Some(task.name.into())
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

    /// 打开主机 `machine` 上任务 `id` 的详情（点了列表里的；新建、编辑、「设为定时任务…」存好以后）。
    /// 打开着的运行收起：存的时候对话框开着，焦点不在终端里。
    pub fn select(&mut self, machine: &str, id: &str, cx: &mut Context<Self>) {
        self.drop_run();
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
        self.find_next = None;
        self.look = None;
        self.sync_run(window, cx);
        self.focus_run(window, cx);
        cx.notify();
    }

    /// 从「搜索对话」来的：打开那次运行，会话 `term` 显示成对话，在里面找 `query`、停在 `item` 那一条。
    pub fn open_found(
        &mut self,
        (machine, task, run): (&str, &str, &str),
        term: TermId,
        (query, item): (String, String),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected = Some((machine.to_string(), task.to_string()));
        self.open_run = Some((machine.to_string(), run.to_string()));
        // 接着聊的记在它的编号上，这次运行自己的见 `sync_run`
        self.talk_show.insert(term, true);
        self.find_next = Some((query, item));
        self.look = None;
        self.sync_run(window, cx);
        // 停在那一处的，光标已经在查找框里
        if self.find_next.is_some() {
            self.focus_run(window, cx);
        }
        cx.notify();
    }

    /// 显示着的对话：接着聊的、结束时存下的。
    fn talk_view(&self) -> Option<Entity<ChatView>> {
        let on = |_: &()| self.visible && self.open_run.is_some() && self.on_core();
        Some(()).filter(on)?;
        let chat = self.chat.as_ref().map(|chat| &chat.view);
        let chat = chat.or(self.talk.as_ref().map(|talk| &talk.view));
        chat.or(self.covered()).cloned()
    }

    /// 盖在接着聊的会话画面上的对话（见 [`Self::sync_cover`]）。
    fn covered(&self) -> Option<&Entity<ChatView>> {
        Some(self.peek.as_ref()?.cover.as_ref()?.view())
    }

    /// Ctrl+F：在显示着的对话里找。
    pub fn find_in_talk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.talk_view() {
            view.update(cx, |view, cx| view.open_find(window, cx));
        }
    }

    /// 查找条里写的「第几处 / 共几处」、停在哪一条（界面测试核对用）。
    #[cfg(feature = "test-support")]
    pub fn found(&self, cx: &App) -> Option<(String, String)> {
        let look = self.talk_view()?.read(cx).found()?;
        Some((look.count, look.item))
    }

    /// 从「搜索对话」来的，对话有了：在里面接着找。
    fn find_opened(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.talk_view().filter(|_| self.find_next.is_some()) else {
            return;
        };
        if let Some((query, item)) = self.find_next.take() {
            view.update(cx, |view, cx| view.find_at(&query, &item, window, cx));
        }
    }

    /// 回到任务的详情（「←」、选了别的任务、那次运行结束了）。焦点在终端里的放回这一页。
    fn close_run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open_run.is_none()
            && self.peek.is_none()
            && self.screen.is_none()
            && self.chat.is_none()
            && self.talk.is_none()
        {
            return;
        }
        if self.typing(window, cx) || self.in_talk(window, cx) {
            self.focus.focus(window, cx);
        }
        self.drop_run();
        cx.notify();
    }

    /// 不再看着那次运行。
    fn drop_run(&mut self) {
        self.open_run = None;
        self.peek = None;
        self.screen = None;
        self.chat = None;
        self.talk = None;
        self.find_next = None;
        self.look = None;
        self.step = None;
        self.plain = None;
        self.talked = None;
    }

    /// 主机 `machine` 上有哪些步骤、任务种类。
    fn kit(&self, machine: &str, cx: &App) -> Kit {
        Kit::of(&(self.app.read(cx).ssh_machine(machine)).unwrap_or_default())
    }

    /// 焦点放进打开着的那次运行的终端里（接着聊的是对话页的输入框）。
    fn focus_run(&self, window: &mut Window, cx: &mut App) {
        if !self.on_core() {
            return;
        }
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

    /// 焦点在存下的对话里（查找条）。
    fn in_talk(&self, window: &Window, cx: &App) -> bool {
        let talk = self.talk.as_ref().map(|talk| &talk.view);
        (talk.or(self.covered())).is_some_and(|view| view.read(cx).contains_focus(window, cx))
    }

    /// 告诉 [`TermBoard`] 正显示着哪个会话：打开着的那次运行的终端、接着聊的对话（这一页显示着时）。
    pub fn shown_for_board(&self) -> Option<Shown> {
        if !self.visible || !self.on_core() {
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
    /// 换成存下的画面；没有步骤、又没存画面、转成了普通会话的，记录没了的，回到详情。主机没连着、终端列表
    /// 里还没有它时先空着（画面上写原因）。看着别的一步时终端收起，读那一步的输出。
    fn sync_run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open_run.is_none() {
            return self.drop_run();
        }
        let Some((machine, task, run)) = self.opened(cx) else {
            return self.close_run(window, cx);
        };
        if self.find_next.is_some() {
            self.talk_show.insert(talk_id(&machine, &run), true);
        }
        if !self.visible {
            self.peek = None;
            self.step = None;
            self.talk = None;
            return;
        }
        let steps = self.steps_of(&machine, &task, &run, cx);
        if !self.sync_look(&machine, &run, &steps, cx) {
            if self.typing(window, cx) {
                self.focus.focus(window, cx);
            }
            self.peek = None;
            return;
        }
        // 开着的会话连着对话、选的是看对话的：右边是它的对话页
        let session = session_of(&run, &machine);
        let chat = session.filter(|id| {
            let talks = (self.board.read(cx).row(id)).is_some_and(|row| row.talk.is_some());
            talks && self.wants_talk(&machine, &run, cx)
        });
        let live = self.raw_session(&run, &machine, cx);
        let typing =
            (self.peek.as_ref()).is_some_and(|peek| peek.view.focus_handle(cx).is_focused(window));
        if self.sync_chat(chat, window, cx) {
            // 正往终端里打字时换成了对话：光标跟过去
            if let Some(chat) = self.chat.as_ref().filter(|_| typing) {
                chat.view.focus_handle(cx).focus(window, cx);
            }
            self.plain = None;
            self.talked = Some(show_key(&run, &machine));
            self.peek = None;
            self.screen = None;
            self.talk = None;
            return self.find_opened(window, cx);
        }
        let Some(id) = live else {
            let talk = run.transcript(self.wants_talk(&machine, &run, cx));
            let bare = run.detached || !run.screen;
            if bare && talk.is_none() && steps.is_empty() {
                return self.close_run(window, cx);
            }
            if self.typing(window, cx) {
                self.focus.focus(window, cx);
            }
            self.peek = None;
            // 没有画面的写那一步怎么样
            match bare {
                true => self.screen = None,
                false => self.load_screen(&machine, &task, &run, window, cx),
            }
            self.sync_talk(&machine, &task, &run, talk, window, cx);
            return self.find_opened(window, cx);
        };
        self.screen = None;
        self.talk = None;
        let found = {
            let board = self.board.read(cx);
            board
                .row(&id)
                .zip(board.conn(&machine))
                .map(|(row, conn)| (row.cols, row.rows, row.slept.is_some(), conn))
        };
        let typing = self.typing(window, cx);
        let Some((cols, rows, asleep, conn)) = found else {
            if typing {
                self.focus.focus(window, cx);
            }
            self.peek = None;
            return;
        };
        self.mark_plain(show_key(&run, &machine), asleep);
        let current = self.peek.as_ref().is_some_and(|peek| {
            let view = peek.view.read(cx);
            peek.id == id
                && view.fits(cols, rows)
                // 那台电脑换了连接（改了地址）：编号、大小一样也得重新接，不然输入还发给旧的那台
                && view.conn().is_none_or(|old| Arc::ptr_eq(&old, &conn))
        });
        if current {
            self.sync_cover(&machine, &task, &run, window, cx);
            return self.find_opened(window, cx);
        }
        let same = self.peek.as_ref().is_some_and(|peek| peek.id == id);
        let view = cx.new(|cx| TerminalView::watch(&conn, &id, cols, rows, window, cx));
        view.update(cx, |view, _| view.banner_outside());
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
        if !typing && self.in_talk(window, cx) {
            self.focus.focus(window, cx);
        }
        self.peek = Some(RunPeek {
            id,
            view,
            cover: None,
            _events: events,
        });
        self.sync_cover(&machine, &task, &run, window, cx);
        self.find_opened(window, cx);
    }

    /// 显示成终端的会话：这次运行自己的终端还开着的；接着聊的里，切换到终端的、没连着对话的（不能开成对话的、
    /// 休眠了的，见 [`Self::sync_cover`]），还在会话列表里时才有。
    fn raw_session(&self, run: &Run, machine: &str, cx: &App) -> Option<TermId> {
        let id = session_of(run, machine)?;
        if run.ended.is_none() {
            return Some(id);
        }
        let row = self.board.read(cx).row(&id)?;
        (row.talk.is_none() || !self.wants_talk(machine, run, cx)).then_some(id)
    }

    /// 开着的会话能在对话和终端之间换：连着对话的，休眠着、存下的画面和对话都有的。
    fn live_switches(&self, run: &Run, machine: &str, cx: &App) -> bool {
        let row = session_of(run, machine).and_then(|id| self.board.read(cx).row(&id));
        row.is_some_and(|row| {
            let saved = row.slept.as_ref().is_some_and(|slept| slept.switches());
            row.online && (row.talk.is_some() || saved)
        })
    }

    /// 右边把会话显示成终端，记在 `key` 上。休眠着的盖着对话，恢复以后照旧是对话。
    fn mark_plain(&mut self, key: TermId, asleep: bool) {
        if (self.plain.as_ref()).is_some_and(|(id, _)| *id == key) {
            return;
        }
        if asleep {
            self.talked = Some(key.clone());
        }
        self.talked.take_if(|id| *id != key);
        self.plain = (self.talked.is_none()).then(|| (key, Instant::now()));
    }

    /// 开着的会话休眠了、选的是看对话：画面上盖上程序自己存的对话（全屏的程序只剩最后一屏，没选也盖）。恢复了
    /// 揭掉。
    fn sync_cover(
        &mut self,
        machine: &str,
        task: &TaskDef,
        run: &Run,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chat = self.wants_talk(machine, run, cx);
        let Some(peek) = self.peek.as_mut() else {
            return;
        };
        let view = peek.view.read(cx);
        let want = view.asleep_transcript(|_| chat, cx).zip(view.conn());
        let want = want.map(|((id, agent, at), conn)| ((id, at), agent, conn));
        let key = want.as_ref().map(|(key, ..)| key);
        if peek
            .cover
            .as_ref()
            .is_some_and(|cover| key.is_some_and(|key| cover.covers(key, &peek.view)))
        {
            return;
        }
        if let Some(cover) = peek.cover.take() {
            if cover.view().read(cx).contains_focus(window, cx) {
                peek.view.focus_handle(cx).focus(window, cx);
            }
            cover.lift(cx);
        }
        let Some((key, agent, conn)) = want else {
            return;
        };
        let owner = peek.view.clone();
        let entry = self.run_entry(machine, task, run, cx);
        // 没选仓库的：对话里的路径不认（文件页是按仓库打开的）
        let place = (!task.in_task_dir()).then(|| entry.clone());
        let heard = move |event: &ChatEvent, cx: &mut Context<Self>| {
            if let (Some(entry), ChatEvent::OpenFile { path, at, dir }) = (&place, event) {
                cx.emit(TaskPageEvent::OpenFile {
                    entry: entry.clone(),
                    path: path.clone(),
                    at: *at,
                    dir: *dir,
                });
            }
        };
        let cover = Cover::new(conn, key, agent, entry, owner, FRAME, heard, window, cx);
        if let Some(peek) = self.peek.as_mut() {
            peek.cover = Some(cover);
        }
    }

    /// 这次运行选的是看对话（同会话页的 `wants_talk`）：切过的照切的；没切过的，接着聊的是对话，别的照设置，
    /// 正当终端看着的不换。
    fn wants_talk(&self, machine: &str, run: &Run, cx: &App) -> bool {
        let key = show_key(run, machine);
        let first = continued(run, machine).is_some();
        let default = self.app.read(cx).settings.session_show;
        self.talk_show.get(&key).copied().unwrap_or_else(|| {
            let stays = (self.plain.as_ref())
                .is_some_and(|(id, since)| *id == key && since.elapsed() >= STAY);
            (first || default == fr_ui::settings::SessionShow::Chat) && !stays
        })
    }

    /// 顶上的切换：这次运行在终端（结束了的是存下的画面）和对话之间换。开着的换过去光标跟着。
    fn toggle_talk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((machine, _, run)) = self.opened(cx) else {
            return;
        };
        let chat = !self.wants_talk(&machine, &run, cx);
        self.show_talk(show_key(&run, &machine), chat, window, cx);
    }

    fn show_talk(&mut self, key: TermId, chat: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.talk_show.insert(key, chat);
        self.sync_run(window, cx);
        self.focus_run(window, cx);
        cx.notify();
    }

    /// 打开着的那次运行结束了、要显示 `agent` 自己存的对话：读它（读着、读过的不再读）。`agent` 是空的
    /// 收起来。
    fn sync_talk(
        &mut self,
        machine: &str,
        task: &TaskDef,
        run: &Run,
        agent: Option<Program>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = talk_id(machine, run);
        let got = agent.zip(self.board.read(cx).conn(machine));
        let same = self.talk.as_ref().is_some_and(|talk| talk.id == id);
        // 断开时读过的留着
        if same && agent.is_some() {
            return;
        }
        if self.in_talk(window, cx) {
            self.focus.focus(window, cx);
        }
        self.talk = None;
        let Some((agent, conn)) = got else {
            return;
        };
        let entry = self.run_entry(machine, task, run, cx);
        let view =
            cx.new(|cx| ChatView::transcript(conn, id.clone(), entry.clone(), agent, window, cx));
        // 没选仓库的：对话里的路径不认（文件页是按仓库打开的）
        let place = !task.in_task_dir();
        let opens = cx.subscribe(&view, move |_, _, event: &ChatEvent, cx| {
            if let (true, ChatEvent::OpenFile { path, at, dir }) = (place, event) {
                cx.emit(TaskPageEvent::OpenFile {
                    entry: entry.clone(),
                    path: path.clone(),
                    at: *at,
                    dir: *dir,
                });
            }
        });
        // 读到了就盖上去；之后对话页自己滚、自己画
        let mut shown = false;
        let read = cx.observe(&view, move |_, view, cx| {
            if !std::mem::replace(&mut shown, view.read(cx).transcript_ready()) && shown {
                cx.notify();
            }
        });
        self.talk = Some(RunTalk {
            id,
            view,
            _events: [opens, read],
        });
    }

    /// 让对话页接着会话 `id`（那次运行接着聊的，见 [`Run::own_chat`]），它在会话列表里时返回 true。没有、
    /// 已经结束了（kuaid 过一会儿清掉记录）、主机没连着的返回 false，对话页收起。
    fn sync_chat(
        &mut self,
        id: Option<TermId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let found = id.and_then(|id| {
            let board = self.board.read(cx);
            let row = board.row(&id)?;
            let conn = board.conn(&id.machine)?;
            Some((id, row.entry, conn))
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
        let events = cx.subscribe_in(
            &view,
            window,
            move |this, view, event: &ChatEvent, window, cx| match event {
                ChatEvent::Resume { query } => cx.emit(TaskPageEvent::Resume {
                    chat: view.clone(),
                    query: query.clone(),
                }),
                ChatEvent::ShowTerminal => {
                    if let Some((machine, _, run)) = this.opened(cx) {
                        this.show_talk(show_key(&run, &machine), false, window, cx);
                    }
                }
                ChatEvent::OpenNumber { number } => {
                    if let Some((machine, ..)) = this.opened(cx) {
                        cx.emit(TaskPageEvent::OpenNumber {
                            from: machine,
                            number: number.clone(),
                        });
                    }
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
        let conn = self.board.read(cx).conn(machine);
        let kept = (self.screen.as_ref()).is_some_and(|shown| {
            // 没读到的，换了连接再读
            let again = matches!(shown.view, Some(Err(_)))
                && (conn.as_ref()).is_some_and(|conn| !Arc::ptr_eq(conn, &shown.conn));
            shown.machine == machine && shown.run == run.id && !again
        });
        if kept {
            return;
        }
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
        let used = conn.clone();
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
            conn: used,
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
            .map(|clock| clock.host_now());
        // 名字各台看着都一样：照主机的钟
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
                let gone = (machine.clone(), task.id.clone());
                cx.spawn(async move |cx| {
                    if done.await.is_some() {
                        page.update(cx, |page, cx| {
                            // 等的时候点开了别的：不动它
                            page.selected.take_if(|now| *now == gone);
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
        let from = self.open_run.clone();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = call.await;
            this.update_in(cx, |this, window, cx| {
                this.continuing = None;
                match result {
                    Ok(term) => {
                        log::info!("Tasks: starting follow-up chat {term}");
                        // 等的时候去看别的了：光标不动
                        this.chat_focus = this.open_run == from;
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

    /// 任务列表和选中的那个的详情。
    fn render_page(
        &self,
        tasks: &[(String, TaskDef)],
        current: Option<&(String, TaskDef)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let app = self.app.read(cx);
        let can_add = app
            .task_hosts()
            .iter()
            .any(|machine| self.machines(cx).contains(machine) || *machine == self.host);
        // 只有这台主机的：没连着写在页头
        let own = tasks.iter().all(|(machine, _)| *machine == self.host);
        let live = app.task_book(&self.host).is_some_and(|book| book.live);
        let note = match own && !tasks.is_empty() && !live {
            true => tf!(
                "{host} 未连接",
                host = app.machine_name(&self.host).to_string()
            ),
            false => String::new(),
        };
        let add = lay::create("task-new", tr("新建任务"))
            .disabled(!can_add)
            .when(!can_add, |add| add.tooltip(tr("连接主机后才能新建任务。")))
            .on_click(cx.listener(|this, _, window, cx| this.new_task(window, cx)));
        let head = lay::page_head(tr("定时任务"), note, add, cx);
        let body = match current {
            None => self.render_empty(can_add, cx),
            Some((machine, task)) => {
                let list = self.render_list(tasks, (machine, &task.id), own, cx);
                // 换了任务从头看
                let detail = div()
                    .id(SharedString::from(format!("task-of-{machine}-{}", task.id)))
                    .size_full()
                    .child(self.render_detail(machine, task, cx));
                let main = match self.width.get() {
                    width if width > 0. => width,
                    _ => f32::MAX,
                };
                lay::panes(list, detail, main, cx)
            }
        };
        v_flex()
            .size_full()
            .relative()
            .child(gauge(&self.width, stacked, cx))
            .child(head)
            .child(body)
            .into_any_element()
    }

    fn render_list(
        &self,
        tasks: &[(String, TaskDef)],
        current: (&String, &String),
        own: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut list = v_flex()
            .id("tasks")
            .size_full()
            .overflow_y_scroll()
            .pt(px(4.))
            .pb(px(20.));
        let mut shown: Option<&String> = None;
        for (ix, (machine, task)) in tasks.iter().enumerate() {
            if !own && shown != Some(machine) {
                shown = Some(machine);
                list = list.child(self.render_host_head(ix, machine, cx));
            }
            let on = current == (machine, &task.id);
            list = list.child(self.render_row(ix, machine, task, on, cx));
        }
        list.into_any_element()
    }

    /// 一台主机这一段的标题：名字、时区；断开时写「未连接」，列出的是断开前的内容。
    fn render_host_head(&self, ix: usize, machine: &str, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let app = self.app.read(cx);
        let book = app.task_book(machine);
        let live = book.is_some_and(|book| book.live);
        let zone = (book.filter(|_| live))
            .and_then(|book| book.file.clock.as_ref())
            .map(|clock| clock.offset_text());
        h_flex()
            .flex_none()
            .h(px(28.))
            .px(px(20.))
            .when(ix > 0, |head| head.mt(px(8.)))
            .gap(px(8.))
            .text_size(ui::text_px(12.))
            .text_color(look.muted)
            .child(ui::clipped(("task-host", ix), app.machine_name(machine)).flex_shrink(1.))
            .child(div().flex_none().text_color(look.dim).child(match zone {
                Some(zone) => zone,
                None if live => String::new(),
                None => tr("未连接").to_string(),
            }))
            .into_any_element()
    }

    /// 一个任务：图标、名字，下面一行什么时候运行、在哪个仓库；右边一格是状态（运行中、等待确认、没成、
    /// 已暂停），别的写多久以后运行。
    fn render_row(
        &self,
        ix: usize,
        machine: &str,
        task: &TaskDef,
        on: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = Look::of(cx);
        let app = self.app.read(cx);
        let book = app.task_book(machine);
        let live = book.is_some_and(|book| book.live);
        let windows = app.machine(machine).is_some_and(|m| m.windows);
        let place = place_name(app, machine, windows, task);
        let board = self.board.read(cx);
        let latest = book.and_then(|book| {
            book.file.runs_of(&task.id).find_map(|run| {
                let state = run_state(run, machine, live, board);
                let shown = state.going() || fr_core::tasks::attention(&book.file, run, state);
                shown.then_some(state)
            })
        });
        let times = book
            .and_then(|book| book.file.clock.as_ref())
            .map(Times::new);
        let until = || {
            let times = times.as_ref()?;
            times.next(task).map(|next| times.until(next))
        };
        let right = match latest {
            Some(state) => Some(state_mark(state, cx)),
            None if !task.enabled => Some(tr("已暂停").into_any_element()),
            None => until().map(|until| until.into_any_element()),
        };
        let icon = job_icon(&self.kit(machine, cx), task, 16., cx);
        let small = format!("{} · {place}", runs_at(task, times.as_ref()));
        let (machine, id) = (machine.to_string(), task.id.clone());
        lay::slot(
            lay::row(("task-item", ix), on, look)
                .test_support()
                .aria_label(task.name.clone())
                .aria_selected(on)
                .on_click(cx.listener(move |this, _, _, cx| this.select(&machine, &id, cx)))
                .child(div().flex_none().child(icon))
                .child(
                    lay::words(("task-name", ix), task.name.clone(), small, look)
                        .when(!task.enabled, |words| words.text_color(look.muted)),
                )
                .children(right.map(|right| lay::cell(look).child(right))),
        )
    }

    fn render_empty(&self, can_add: bool, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        v_flex()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .px(px(32.))
            .pb(px(64.))
            .text_size(ui::text_px(13.))
            .line_height(px(20.))
            .text_color(look.muted)
            .child(ui::empty_mark(Icon::new(IconName::Clock).size(px(26.)), cx))
            .child(
                div()
                    .mt(px(4.))
                    .text_size(ui::text_px(14.))
                    .text_color(look.fg)
                    .child(tr("暂无定时任务")),
            )
            .child(
                div()
                    .max_w(px(460.))
                    .text_center()
                    .whitespace_normal()
                    .child(match can_add {
                        true => tr("主机按计划在终端运行程序并发送提示词，无需打开 Kuai。"),
                        false => tr("连接主机后才能新建任务。"),
                    }),
            )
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
            lay::strip(IconName::ShieldAlert, warning, cx)
                .child(div().flex_1().min_w_0().whitespace_normal().child(tf!(
                    "{program} 尚未信任 {repo}，运行将等待确认。",
                    program = key.program.name,
                    repo = repo.to_string()
                )))
                .child(
                    Button::new("task-trust-now")
                        .secondary()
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

    fn render_detail(&self, machine: &str, task: &TaskDef, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let (muted, warning) = (look.muted, look.warning);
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
        let times = clock.as_ref().map(Times::new);
        let times = times.as_ref();
        let when = runs_at(task, times);
        let zone = times.map(|times| times.zone(&task.zone));
        let zoned = times.zip(zone.as_ref());
        // 主机那边几点；不按我的时区运行的标明按谁的
        let when_host = zoned.and_then(|(times, zone)| times.host_runs(&task.schedule, zone));
        let when_by = zoned.and_then(|(times, zone)| times.by(&task.schedule, zone));
        let said = [Some(&when), when_host.as_ref(), when_by.as_ref()];
        let said = said.into_iter().flatten().cloned().collect::<Vec<_>>();
        let said = said.join(" · ");
        let next = times.and_then(|times| {
            let next = times.next(task)?;
            Some((times.both(next), times.until(next)))
        });
        let next = match (task.enabled, &task.schedule, next) {
            (false, _, _) => Some((tr("已暂停").to_string(), String::new())),
            (_, Schedule::Manual, _) => None,
            // 时间过了、还挂着触发器的仍会运行
            (_, _, None) if task.on.is_some() || times.is_none() => None,
            (_, _, None) => Some((tr("不会再运行").to_string(), String::new())),
            (_, _, next) => next,
        };
        let kit = self.kit(machine, cx);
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
        let head = h_flex()
            .flex_none()
            .items_start()
            .gap(px(12.))
            .child(
                div()
                    .id("task-title")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .whitespace_normal()
                    .text_size(ui::text_px(17.))
                    .line_height(px(26.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(task.name.clone()),
            )
            .child(
                h_flex().flex_none().h(px(26.)).child(
                    Switch::new("task-enabled")
                        .accessibility_label(tr("启用任务"))
                        .small()
                        .checked(task.enabled)
                        .disabled(!live)
                        .tooltip(tr("启用任务"))
                        .on_click(cx.listener(move |this, on: &bool, _, cx| {
                            this.set_enabled(&m1, &id_enable, *on, cx)
                        })),
                ),
            );
        let page = cx.entity().downgrade();
        let acts = lay::acts()
            .child(
                Button::new("task-run")
                    .secondary()
                    .small()
                    .icon(ui::icon(IconName::Play))
                    .label(tr("立即运行"))
                    .disabled(!live)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        (this.app).update(cx, |app, cx| app.run_task(&m2, &id_run, cx))
                    })),
            )
            .child(
                Button::new("task-edit")
                    .secondary()
                    .small()
                    .icon(ui::icon(IconName::Pencil))
                    .label(tr("编辑"))
                    .disabled(!live)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.edit(m3.clone(), t1.clone(), false, window, cx)
                    })),
            )
            .child(
                lay::more("task-more")
                    .disabled(!live)
                    .dropdown_menu(move |menu, _, _| {
                        let (copy_page, remove_page) = (page.clone(), page.clone());
                        let (m4, m5, t2, t3) = (m4.clone(), m5.clone(), t2.clone(), t3.clone());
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
                            PopupMenuItem::new(tr("删除…")).on_click(move |_, window, cx| {
                                remove_page
                                    .update(cx, |page, cx| {
                                        page.remove(m5.clone(), t3.clone(), window, cx)
                                    })
                                    .ok();
                            }),
                        )
                    }),
            );
        let mut facts: Vec<(SharedString, AnyElement)> = vec![(
            tr("时间").into(),
            fact(look)
                .id("task-when")
                .test_support()
                .aria_label(said)
                .child(when)
                .children(when_host.map(|host| small(host, look)))
                .children(when_by.map(|by| by_chip(by, look)))
                .into_any_element(),
        )];
        facts.extend(next.map(|(next, until)| {
            (
                tr("下次运行").into(),
                fact(look)
                    .child(next)
                    .when(!until.is_empty(), |fact| fact.child(small(until, look)))
                    .into_any_element(),
            )
        }));
        facts.push((
            tr("位置").into(),
            match machine == self.host {
                true => repo,
                false => format!("{host} / {repo}").into(),
            }
            .into_any_element(),
        ));
        // 没单独选的照预设
        let runner = task.runner_in(&fr_ui::presets::all(machine, cx));
        let place = runner::mark_on(app, machine, runner.as_ref()).map(|mark| {
            let tip = mark.tip.clone();
            let said = match mark.label.is_empty() {
                true => mark.name,
                false => mark.label,
            };
            h_flex()
                .id("task-in")
                .test_support()
                .aria_label(tip.clone())
                .min_w_0()
                .gap(px(6.))
                .child(fr_ui::kinds::mark(&mark.mark, 14., muted))
                .child(div().min_w_0().truncate().child(said))
                .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                .into_any_element()
        });
        let program = front::program_name(&kit, task);
        let chain = task_run::chain(&kit, task, &program);
        let runners = Runners::of(&app.ssh_machine(machine).unwrap_or_default());
        let lost = task_run::lost(&kit, &runners, task, runner.as_ref());
        let trigger = (self.triggers.as_ref())
            .filter(|(at, _)| at == machine)
            .and_then(|(_, got)| got.look(task));
        facts.extend(place.map(|place| (trc("字段", "运行环境").into(), place)));
        facts.push((
            tr("运行内容").into(),
            fact(look)
                .child(
                    h_flex()
                        .min_w_0()
                        .gap(px(6.))
                        .child(job_icon(&kit, task, 15., cx))
                        .child(ui::clipped("task-preset", front::preset_name(&kit, task))),
                )
                .children(settings_text(task).map(|text| small(text, look)))
                .into_any_element(),
        ));
        facts.extend(command_row(task, look).map(|row| (tr("将运行").into(), row)));
        if !chain.is_empty() {
            facts.push((tr("步骤").into(), render_chain(&kit, task, &chain, cx)));
        }
        if !task.prompt.trim().is_empty() {
            facts.push((
                tr("提示词").into(),
                task.prompt.trim().to_string().into_any_element(),
            ));
        }
        for one in [task_run::facts(&kit, task), task_run::rules(task)].concat() {
            facts.push((one.label.into(), one.value.into_any_element()));
        }
        if let Some(look) = &trigger {
            facts.push((tr("触发器").into(), look.text.clone().into_any_element()));
        }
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
                    .into_any_element()
            });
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
        let runs = self.render_runs(machine, task, live, cx);
        let lost = match live {
            true => self.render_lost(machine, lost, cx),
            false => Vec::new(),
        };
        let strips: Vec<AnyElement> = (self.render_trust_bar(machine, task, live, cx).into_iter())
            .chain(lost)
            .chain(trigger_error)
            .chain(notes)
            .collect();
        lay::info("task-detail")
            .child(head)
            .child(acts)
            .when(!strips.is_empty(), |info| {
                info.child(
                    v_flex()
                        .flex_none()
                        .mt(px(14.))
                        .gap(px(6.))
                        .children(strips),
                )
            })
            .child(lay::facts(facts, look))
            .child(runs)
            .into_any_element()
    }

    /// 用着的插件停用、卸载了：写缺什么，后面是「启用插件」「安装插件…」。一个插件一条。
    fn render_lost(
        &self,
        machine: &str,
        lost: Vec<task_run::Lost>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        for task_run::Lost { kind, key, plugin } in lost {
            let lack = (self.lacks).update(cx, |lacks, cx| {
                lacks.look(machine, &kind, &plugin, &key, cx)
            });
            let warning = cx.theme().warning;
            let install = lack.action == "install";
            let (host, name) = (machine.to_string(), plugin.clone());
            out.push(
                lay::strip(IconName::Unplug, warning, cx)
                    .child(
                        ui::clipped(
                            SharedString::from(format!("task-lost {plugin}")),
                            lack.text.clone(),
                        )
                        .test_support()
                        .aria_label(lack.text)
                        .flex_1(),
                    )
                    .when(!lack.action.is_empty(), |bar| {
                        bar.child(
                            Button::new(SharedString::from(format!("task-mend {plugin}")))
                                .secondary()
                                .small()
                                .flex_none()
                                .label(lack.button)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if install {
                                        fr_ui::hooks::plugin_intro(&host, &name, window, cx);
                                        return;
                                    }
                                    let lacks = this.lacks.clone();
                                    lacks.update(cx, |lacks, cx| lacks.enable(&name, window, cx));
                                })),
                        )
                    })
                    .into_any_element(),
            );
        }
        out
    }

    fn render_runs(
        &self,
        machine: &str,
        task: &TaskDef,
        live: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = Look::of(cx);
        let (muted, fg) = (look.muted, look.fg);
        let kit = self.kit(machine, cx);
        let app = self.app.read(cx);
        let board = self.board.read(cx);
        let book = app.task_book(machine);
        let windows = app.machine(machine).is_some_and(|m| m.windows);
        let clock = book.and_then(|book| book.file.clock.clone());
        let times = clock.as_ref().map(Times::new);
        let times = times.as_ref();
        let runs: Vec<Run> = book
            .map(|book| book.file.runs_of(&task.id).cloned().collect())
            .unwrap_or_default();
        let explain = front::keep_note(task);
        // 说明放不下时换到标题下面一行，再放不下就折行，不截断
        let header = h_flex()
            .flex_none()
            .mt(px(24.))
            .mb(px(4.))
            .flex_wrap()
            .items_baseline()
            .gap_x(px(10.))
            .text_size(ui::text_px(12.))
            .line_height(px(20.))
            .text_color(muted)
            .child(div().flex_none().child(tr("运行记录")))
            .when(!explain.is_empty(), |header| {
                header.child(
                    div()
                        .min_w_0()
                        .whitespace_normal()
                        .text_color(look.dim)
                        .child(explain),
                )
            });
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
                .flex_none()
                .child(header)
                .child(lay::nt(empty, look))
                .into_any_element();
        }
        let narrow = short(self.runs.get());
        let mut list = v_flex().relative().child(gauge(&self.runs, short, cx));
        for (ix, run) in runs.iter().enumerate() {
            let state = run_state(run, machine, live, board);
            // 实际开始的时刻；补运行的计划时刻在前面，靠「补运行」标签区分
            let at = front::started_at(run, times);
            let started = match at {
                Some((times, at)) => times.when(at),
                None => text::short_when(&run.at, None),
            };
            let on_host = at.and_then(|(times, at)| times.clocks.host_said(at));
            let tag = front::trigger_text(run);
            let took = match (&run.wait, run.seconds) {
                (Some(wait), _) => fr_ui::proxy::waited(wait.since),
                // 还没完的，记下的是上次停下时的
                (None, Some(seconds)) if !state.unfinished() => text::duration(seconds),
                _ => String::new(),
            };
            // 有网页可看的那步（合并请求），点了在浏览器里打开
            let link = (run.steps.iter()).rfind(|step| !step.url.is_empty());
            let link = link.map(|step| {
                let url = step.url.clone();
                let said = text::reason(match step.message.is_empty() {
                    true => &step.name,
                    false => &step.message,
                });
                let mark = kinds::mark(&kit.step_mark(&step.step), 12., fg);
                run_chip(
                    ("task-run-link", ix),
                    (look, fg),
                    mark,
                    &said,
                    tr("在浏览器中打开"),
                )
                .test_support()
                .aria_label(said.clone())
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    cx.open_url(&url);
                })
            });
            let failed = task_run::failed_step(run).map(|step| {
                let name = text::reason(&step.name);
                let said = tf!("{name} 失败", name);
                let color = (look, look.danger);
                let mark = Icon::new(IconName::CircleX);
                run_chip(("task-run-failed", ix), color, mark, &said, "")
                    .test_support()
                    .aria_label(name)
            });
            let retry = task_run::retry(run, times);
            let retry = (!retry.is_empty()).then(|| {
                let close = Icon::new(IconName::Close).size(px(11.));
                let id = ("task-run-retry", ix);
                let mark = Icon::new(IconName::Hourglass);
                run_chip(id, (look, muted), mark, &retry, "").child(
                    div()
                        .id(("task-run-unretry", ix))
                        .test_support()
                        .aria_label(tr("取消重试"))
                        .flex_none()
                        .mr(px(-3.))
                        .cursor_pointer()
                        .hover(|s| s.text_color(fg))
                        .child(close)
                        .tooltip(|window, cx| ui::tip(tr("取消重试"), window, cx))
                        .on_click(self.stop(machine, run, cx)),
                )
            });
            // 工作树：会话还在写「工作树」，结束了有改动写改了几个文件（点了打开），没改动写已删除
            let tree: Option<AnyElement> = run.worktree.as_ref().map(|path| {
                let chip = |color, said: &str, tip: &str| {
                    let mark = Icon::new(IconName::GitBranch);
                    run_chip(("task-run-tree", ix), (look, color), mark, said, tip)
                };
                let kept = |said: &str, cx: &Context<Self>| {
                    let entry = own_entry(machine, windows, path);
                    chip(fg, said, tr("打开工作树"))
                        .cursor_pointer()
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.emit(TaskPageEvent::OpenRepo(entry.clone()))
                        }))
                        .into_any_element()
                };
                match run.changes {
                    Some(n) if n > 0 => kept(&tf!("{n} 个文件有改动", n), cx),
                    Some(_) => chip(muted, tr("工作树已删除"), "").into_any_element(),
                    // 结束了却没记成删了：读不出有没有改动、没删掉，留着（原因在说明里）
                    None if run.ended.is_some() && !run.detached => kept(tr("工作树已保留"), cx),
                    None => {
                        let said = trc("运行记录", "工作树");
                        chip(muted, said, path).into_any_element()
                    }
                }
            });
            let (last, last_tone) = front::last_line(run, state, times);
            let last_color = match last_tone {
                "" => muted,
                tone => tone_color(tone, cx),
            };
            // 会话还开着的：点这一行换成它的终端；结束了、存了画面的，和设了步骤的：换成存下的画面、各步的
            // 结果；接着聊的对话还在的：是它的对话页；转成了普通会话的：到会话页看它
            let chatting = own_chat(run, machine).is_some_and(|id| board.row(&id).is_some());
            let opens = (run.enterable(state) || chatting) && live;
            let open = {
                let (machine, task_id, run_id) =
                    (machine.to_string(), task.id.clone(), run.id.clone());
                move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    this.open_run(&machine, &task_id, &run_id, window, cx)
                }
            };
            let detached = run
                .term
                .as_ref()
                .filter(|_| state == RunState::Detached)
                .map(|term| TermId {
                    machine: machine.to_string(),
                    term: term.clone(),
                })
                .filter(|id| board.row(id).is_some());
            let does = front::action(run, state, live, opens, detached.is_some());
            let clicks = matches!(does, "open" | "view" | "session");
            let cancel = (does == "cancel").then(|| {
                link_text(("task-run-cancel", ix), tr("取消"), cx)
                    .on_click(self.stop(machine, run, cx))
            });
            let mut last = Some(
                h_flex()
                    .min_w_0()
                    .gap(px(6.))
                    .text_size(ui::text_px(12.5))
                    .children(
                        (!tag.is_empty())
                            .then(|| div().flex_none().text_color(look.dim).child(tag)),
                    )
                    .children(link)
                    .children(failed)
                    .children(tree)
                    .children(retry)
                    .child(
                        // 放不下时先缩这一行，再缩小牌
                        ui::clipped(("task-run-last", ix), last.clone())
                            .test_support()
                            .aria_label(last)
                            .flex_shrink(50.)
                            .text_color(last_color),
                    ),
            );
            let small = |cell: Div| cell.flex_none().text_size(ui::text_px(12.5));
            list = list.child(
                h_flex()
                    .id(("task-run", ix))
                    .test_support()
                    .aria_label(format!("{started} · {}", state.label()))
                    .mx(px(-8.))
                    .px(px(8.))
                    .min_h(px(34.))
                    .gap(px(12.))
                    .rounded(px(8.))
                    .text_size(ui::text_px(13.))
                    .when(narrow, |row| row.flex_wrap().gap_y(px(2.)).py(px(7.)))
                    .when(clicks, |row| {
                        row.cursor_pointer()
                            .hover(|s| s.bg(look.hover))
                            .on_click(cx.listener(move |this, _, window, cx| match &detached {
                                Some(id) => cx.emit(TaskPageEvent::OpenTerminal(id.clone())),
                                None => open(this, window, cx),
                            }))
                    })
                    .child(
                        fr_ui::clock::cell(("task-run-at", ix), started, on_host)
                            .flex_none()
                            .text_size(ui::text_px(12.5))
                            .min_w(px(84.))
                            .text_color(muted),
                    )
                    .child(match narrow {
                        true => div().flex_1(),
                        false => last.take().unwrap_or_else(div).flex_1(),
                    })
                    .children(
                        (!took.is_empty()).then(|| small(div()).text_color(look.dim).child(took)),
                    )
                    .children(cancel)
                    .child(
                        small(h_flex())
                            .min_w(px(44.))
                            .justify_end()
                            .child(state_mark(state, cx)),
                    )
                    .children(last.map(|last| last.w_full())),
            );
        }
        v_flex()
            .flex_none()
            .child(header)
            .child(list)
            .into_any_element()
    }
}

/// 一次运行折成两行；头一次画、还没量过的（0）先当放得下。
fn short(width: f32) -> bool {
    width > 0. && width < RUNS_MIN
}

/// 列表和详情上下排，同上。
fn stacked(width: f32) -> bool {
    width > 0. && lay::stacked(width)
}

/// 一次运行怎么样：在跑的是两根筷子，别的写成字。
fn state_mark(state: RunState, cx: &App) -> AnyElement {
    if state == RunState::Running {
        return fr_ui::marks::sticks(15.).into_any_element();
    }
    h_flex()
        .flex_none()
        .gap(px(6.))
        .text_color(state_color(state, cx))
        .when(state == RunState::Proxy, |mark| {
            mark.child(fr_ui::marks::sticks(13.))
        })
        .child(state.label())
        .into_any_element()
}

/// 「按主机时区」。
fn by_chip(text: String, look: Look) -> Div {
    div()
        .flex_none()
        .h(px(20.))
        .px(px(7.))
        .rounded(px(6.))
        .bg(look.chip)
        .text_size(ui::text_px(12.))
        .line_height(px(20.))
        .text_color(look.muted)
        .child(text)
}

/// 什么时候运行，按我的时区写。
fn runs_at(task: &TaskDef, times: Option<&Times>) -> String {
    match times {
        Some(times) => times.runs(task),
        None => text::runs(&task.schedule, task.on.is_some()),
    }
}

/// 详情里的一个值，后面可以跟一句小字；放不下时小字换到下一行。
fn fact(look: Look) -> Div {
    h_flex()
        .min_w_0()
        .flex_wrap()
        .gap_x(px(10.))
        .text_color(look.fg)
}

/// 见 [`fact`]
fn small(text: impl Into<SharedString>, look: Look) -> Div {
    div()
        .min_w_0()
        .whitespace_normal()
        .text_size(ui::text_px(12.5))
        .text_color(look.muted)
        .child(text.into())
}

/// AI 对话的模型、思考深度、确认方式；命令、插件的种类、自定义命令的没有这一句。
fn settings_text(task: &TaskDef) -> Option<String> {
    if task.job.is_some() || task.custom {
        return None;
    }
    // Antigravity CLI 的模型名里带了档位的，写那一档（任务里存的思考深度是空的）
    let in_model =
        Program::with_args(&task.preset.command).and_then(|one| one.effort_in_model(&task.model));
    let effort = in_model.unwrap_or(&task.effort);
    let mut out = Vec::new();
    if !task.model.is_empty() {
        out.push(task.model.clone());
    }
    if !effort.is_empty() {
        out.push(format!("{} {}", tr("思考深度"), text::effort(effort)));
    }
    if task.confirm != fr_core::task::Confirm::Default {
        out.push(text::confirm(task.confirm).to_string());
    }
    match out.is_empty() {
        true => Some(tr("按程序设置").to_string()),
        false => Some(out.join(" · ")),
    }
}

/// 「将运行」：命令，后面写提示词怎么交、结束了怎样。插件带来的种类没有。
fn command_row(task: &TaskDef, look: Look) -> Option<AnyElement> {
    let (command, line) = match &task.job {
        Some(job) => (
            task_run::command_of(task).unwrap_or_default().into_owned(),
            job.line().trim().to_string(),
        ),
        None => (
            fr_core::task::shown_command(&task.launch.command),
            task.launch.line(fr_core::task::Shell::Posix),
        ),
    };
    if command.is_empty() {
        return None;
    }
    let mut notes: Vec<String> = Vec::new();
    if task.job.is_none() {
        notes.push(match task.launch.prompt {
            PromptVia::Arg => text::prompt_chip(&task.launch),
            PromptVia::Paste => tr("提示词粘贴为首条消息").to_string(),
        });
    }
    if task.launch.exits {
        notes.push(tr("运行结束即退出").to_string());
    }
    if task.custom {
        notes.push(tr("自定义").to_string());
    }
    Some(
        fact(look)
            .child(
                ui::clipped_with_tip("task-command", command, line)
                    .text_size(ui::text_px(12.5))
                    .font_family(fr_ui::fonts::mono()),
            )
            .when(!notes.is_empty(), |row| {
                row.child(small(notes.join(" · "), look))
            })
            .into_any_element(),
    )
}

/// 量一块有多宽，记在 `width` 里；`narrow` 说的排法要换的等这一帧画完再画一次。
fn gauge(
    width: &Rc<Cell<f32>>,
    narrow: fn(f32) -> bool,
    cx: &Context<TaskPage>,
) -> impl IntoElement + use<> {
    let (width, page) = (width.clone(), cx.entity().downgrade());
    canvas(
        move |bounds, window, cx| {
            let now = f32::from(bounds.size.width);
            if narrow(width.replace(now)) != narrow(now) {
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

/// 任务在哪运行的简称（侧栏、运行的说明里）：仓库名；没选仓库的是「任务目录」。
fn place_name(app: &AppState, machine: &str, windows: bool, task: &TaskDef) -> SharedString {
    match task.in_task_dir() {
        true => tr("任务目录").into(),
        false => app.repo_name(&own_entry(machine, windows, &task.repo)),
    }
}

/// 任务运行什么的图标：AI 程序的是预设的，别的是种类的。
fn job_icon(kit: &Kit, task: &TaskDef, size: f32, cx: &App) -> AnyElement {
    if let Some(job) = &task.job {
        let muted = cx.theme().muted_foreground;
        return kinds::mark(&kit.job_mark(&job.job), size, muted);
    }
    let (icon, hue) = (&task.preset.icon, task.preset.hue);
    fr_ui::logo::logo(icon.clone(), hue, size).into_any_element()
}

/// 「步骤」：运行前的，运行内容，运行后的，用箭头连着；插件不在了的是琥珀的。
fn render_chain(kit: &Kit, task: &TaskDef, chain: &[task_run::ChainStep], cx: &App) -> AnyElement {
    let look = Look::of(cx);
    let mut line = h_flex().min_w_0().flex_wrap().gap_x(px(6.)).gap_y(px(4.));
    for (ix, one) in chain.iter().enumerate() {
        if ix > 0 {
            line = line.child(
                Icon::new(IconName::ChevronRight)
                    .size(px(12.))
                    .flex_none()
                    .text_color(look.dim),
            );
        }
        let color = if one.gone { look.warning } else { look.muted };
        let icon = match one.core && !one.gone {
            true => job_icon(kit, task, 13., cx),
            false => kinds::mark(&one.mark, 13., color),
        };
        let tip = match one.tip.is_empty() {
            true => one.name.clone(),
            false => one.tip.clone(),
        };
        line = line.child(
            h_flex()
                .id(("task-chain", ix))
                .test_support()
                .aria_label(tip.clone())
                .min_w_0()
                .max_w(px(260.))
                .gap(px(6.))
                .text_color(if one.gone { look.warning } else { look.fg })
                .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                .child(icon)
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .when(one.code, |name| {
                            name.text_size(ui::text_px(12.5))
                                .font_family(fr_ui::fonts::mono())
                        })
                        .child(one.name.clone()),
                ),
        );
    }
    line.into_any_element()
}

/// 运行记录里的小牌：工作树、合并请求、失败的步骤、等着的重试。放不下时缩窄，悬停写全文，下一行是 `tip`。
fn run_chip(
    id: impl Into<ElementId>,
    (look, color): (Look, Hsla),
    mark: impl IntoElement,
    text: &str,
    tip: &str,
) -> Stateful<Div> {
    let full = SharedString::from(match tip.is_empty() {
        true => text.to_string(),
        false => format!("{text}\n{tip}"),
    });
    let text = text.to_string();
    h_flex()
        .id(id)
        .flex_shrink(1.)
        .min_w(px(40.))
        .h(px(20.))
        .gap(px(4.))
        .px(px(7.))
        .rounded(px(6.))
        .bg(look.chip)
        .text_size(ui::text_px(12.))
        .text_color(color)
        .child(div().flex_none().text_size(px(12.)).child(mark))
        .child(div().min_w_0().max_w(px(200.)).truncate().child(text))
        .tooltip(move |window, cx| ui::tip(full.clone(), window, cx))
}

/// 一行提醒：灰色（没连着）或琥珀（主机重启后不运行），后面可以跟一个按钮。
fn note_bar(
    color: Hsla,
    text: SharedString,
    link: Option<(&'static str, TaskPageEvent)>,
    cx: &Context<TaskPage>,
) -> AnyElement {
    lay::strip(IconName::TriangleAlert, color, cx)
        .child(div().flex_1().min_w_0().whitespace_normal().child(text))
        .children(link.map(|(label, event)| {
            let event = std::cell::RefCell::new(Some(event));
            Button::new("task-note-link")
                .secondary()
                .small()
                .flex_none()
                .label(label)
                .on_click(cx.listener(move |_, _, _, cx| {
                    if let Some(event) = event.borrow_mut().take() {
                        cx.emit(event);
                    }
                }))
        }))
        .into_any_element()
}

fn link_text(
    id: impl Into<ElementId>,
    label: &'static str,
    cx: &App,
) -> ObservedElement<Stateful<Div>> {
    ui::link_text(id, label, cx).test_support()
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
        let background = cx.theme().background;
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
        // 选中的不在了（删了、主机移除了）：看第一个。那台的任务还没读到时先留着：刚换回这台主机、它还在
        // 连，读到了接着显示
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
        let current = current.or_else(|| tasks.first().cloned());
        self.sync_trust(current.as_ref(), cx);
        self.sync_trigger(current.as_ref(), cx);
        // 打开着的那次运行（是这个任务的）：整块是它的终端或者存下的画面，不滚动
        let opened = self.opened(cx).filter(|(machine, task, _)| {
            current
                .as_ref()
                .is_some_and(|(m, t)| m == machine && t.id == task.id)
        });
        let main = match opened {
            Some((machine, task, run)) => self.render_run(&machine, &task, &run, window, cx),
            None => self.render_page(&tasks, current.as_ref(), cx),
        };
        div()
            .size_full()
            .bg(background)
            .track_focus(&self.focus)
            .child(div().id("task-main").size_full().child(main))
    }
}
