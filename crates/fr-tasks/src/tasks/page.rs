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

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use fr_channel::{Channel, Connection};
use fr_chat::chat::{ChatEvent, ChatView};
use fr_chat::cover::Cover;
use fr_core::i18n::{tr, trc};
use fr_core::program::Program;
use fr_core::schedule::{Schedule, Wall};
use fr_core::task::PromptVia;
use fr_core::tasks::{Outcome, Run, RunLook, RunState, Task as TaskDef, TaskOp};
use fr_core::tf;
use fr_front::runner::Runners;
use fr_front::task_edit::Kit;
use fr_front::{task_run, tasks as front};
use fr_term::term_board::{Shown, TermBoard, TermId};
use fr_term::terminal::{LinkBase, TerminalEvent, TerminalView};
use fr_ui::app_state::AppState;
use fr_ui::kinds::{self, Lacks};
use fr_ui::machines::{LOCAL, machine_of, own_entry};
use fr_ui::settings::RepoEntry;
use fr_ui::{runner, ui};
use gpui_kit::assets::IconName;
use gpui_kit::base::ObservedElement;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{TrustKey, host_now, local_now, text};

mod run;

/// 左边顶上那一条的高度（和主机页、会话页一样）
const HEAD_HEIGHT: f32 = 52.;
/// 隔这么久重画一遍：「21 小时后」「现在 12:14」要跟着走
const TICK: std::time::Duration = std::time::Duration::from_secs(20);
/// 有运行在等代理时隔这么久重画一遍（[`TaskPage::wait_tick`]）
const WAIT_TICK: std::time::Duration = std::time::Duration::from_secs(1);
/// 任务详情顶上：名字留不到这么宽时按钮折到下一行
const TITLE_MIN: f32 = 180.;
/// 运行记录表窄于这么多时一次运行折成两行、不画表头
const TABLE_MIN: f32 = 540.;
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
    /// 从「搜索对话」来的：开着的终端显示成对话
    chat_live: Option<TermId>,
    /// 那次运行存下的对话；不换成对话、主机没连着时没有
    talk: Option<RunTalk>,
    /// 结束了的运行切过看画面还是对话的，编号同 [`RunTalk::id`]；没切过的照设置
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
    /// 上一帧量到的运行记录表的宽
    table: Rc<Cell<f32>>,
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
        "acc" => theme.primary,
        "warn" => theme.warning,
        "ok" => theme.success,
        "bad" => theme.danger,
        _ => theme.muted_foreground,
    }
}

fn state_color(state: RunState, cx: &App) -> Hsla {
    tone_color(front::tone_of(state), cx)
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
            chat_raw: None,
            chat_live: None,
            talk: None,
            talk_show: HashMap::new(),
            find_next: None,
            chat_focus: false,
            look: None,
            step: None,
            rail: ScrollHandle::new(),
            width: Rc::default(),
            table: Rc::default(),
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
    /// 已经删了的回到卡片，见 `render`）；打开着的那次运行收起。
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
        (self.chat_raw, self.chat_live) = (None, None);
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
        (self.chat_raw, self.chat_live) = (None, Some(term));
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
        let live = run.term.clone().filter(|_| run.ended.is_none());
        let live = live.or_else(|| self.raw_chat(&run, &machine, cx).map(|id| id.term));
        // 接着聊的对话还在、从「搜索对话」来的开着的终端：右边是它的对话页
        let chat = match &live {
            Some(term) => self.live_chat(&machine, term, cx),
            None => own_chat(&run, &machine),
        };
        if self.sync_chat(chat, window, cx) {
            self.peek = None;
            self.screen = None;
            self.talk = None;
            return self.find_opened(window, cx);
        }
        let Some(term) = live else {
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

    /// 接着聊的会话显示成终端：改看终端的（[`Self::chat_raw`]）、没连着对话的（不能开成对话的、休眠了的，见
    /// [`Self::sync_cover`]）。它还在会话列表里时回它。
    fn raw_chat(&self, run: &Run, machine: &str, cx: &App) -> Option<TermId> {
        let id = own_chat(run, machine).filter(|_| run.ended.is_some())?;
        let row = self.board.read(cx).row(&id)?;
        (row.talk.is_none() || self.chat_raw.as_ref() == Some(&id)).then_some(id)
    }

    /// 接着聊的会话休眠了：画面上盖上程序自己存的对话（点过「切换到终端」的不盖；全屏的程序只剩最后一屏，也
    /// 盖）。恢复了揭掉。
    fn sync_cover(
        &mut self,
        machine: &str,
        task: &TaskDef,
        run: &Run,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(peek) = self.peek.as_mut() else {
            return;
        };
        let (own, raw) = (own_chat(run, machine), self.chat_raw.as_ref());
        let chat = |id: &TermId| own.as_ref() == Some(id) && raw != Some(id);
        let view = peek.view.read(cx);
        let want = view.asleep_transcript(chat, cx).zip(view.conn());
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
        let cover = Cover::new(conn, key, agent, entry, owner, heard, window, cx);
        if let Some(peek) = self.peek.as_mut() {
            peek.cover = Some(cover);
        }
    }

    /// 从「搜索对话」来的、那次运行的终端 `term` 连着对话：显示成对话的那个会话。
    fn live_chat(&self, machine: &str, term: &str, cx: &App) -> Option<TermId> {
        let id = self.chat_live.as_ref()?;
        let same = id.machine == machine && id.term == term;
        let talks = same && (self.board.read(cx).row(id)).is_some_and(|row| row.talk.is_some());
        talks.then(|| id.clone())
    }

    /// 结束了的那次运行选的是看对话：切过的照切的，别的照设置（同归档的）。
    fn wants_talk(&self, machine: &str, run: &Run, cx: &App) -> bool {
        let default = self.app.read(cx).settings.session_show;
        (self.talk_show.get(&talk_id(machine, run)).copied())
            .unwrap_or(default == fr_ui::settings::SessionShow::Chat)
    }

    /// 顶上的切换：结束了的那次运行在存下的画面和对话之间换。
    fn toggle_talk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((machine, _, run)) = self.opened(cx) else {
            return;
        };
        let chat = !self.wants_talk(&machine, &run, cx);
        self.talk_show.insert(talk_id(&machine, &run), chat);
        self.sync_run(window, cx);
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
        let chat_id = id.clone();
        let events = cx.subscribe_in(
            &view,
            window,
            move |this, _, event: &ChatEvent, window, cx| match event {
                ChatEvent::ShowTerminal => {
                    this.chat_live = None;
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
                        log::info!("任务页：运行接着聊的对话 {term}");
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
        let icon = job_icon(&self.kit(machine, cx), task, 16., cx);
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
            warn_bar(warning)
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
        let enabled = task.enabled;
        let head = h_flex()
            .flex_wrap()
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
                    .child(job_icon(&kit, task, 20., cx)),
            )
            .child(
                v_flex()
                    .flex_1()
                    .flex_basis(px(TITLE_MIN))
                    .min_w_0()
                    .gap(px(4.))
                    .child(
                        ui::clipped("task-title", task.name.clone())
                            .test_support()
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
        // 位置、运行内容、模型、思考深度、需要确认时、插件的种类填了的、设了的规则、触发器。
        // 各格按内容的宽度排、再平分剩下的宽度，一行放不下就换行：主机名、仓库名、模型名长的时候
        // 不被等分的格子截断（只有一格独占一行还放不下时才截断）
        let cell = |label: SharedString, value: AnyElement| {
            v_flex()
                .flex_auto()
                .min_w(px(120.))
                .gap(px(3.))
                .px(px(14.))
                .py(px(10.))
                .child(div().text_xs().text_color(muted).child(label))
                .child(value)
        };
        let value = |id: SharedString, text: SharedString| {
            ui::clipped(id, text).text_sm().into_any_element()
        };
        let location = value("task-repo".into(), format!("{host} / {repo}").into());
        let preset = h_flex()
            .min_w_0()
            .gap(px(6.))
            .child(job_icon(&kit, task, 14., cx))
            .child(ui::clipped("task-preset", front::preset_name(&kit, task)).text_sm())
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
            (false, true) => value("task-model".into(), tr("按程序设置").into()),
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
                "task-effort".into(),
                text::effort(in_model.unwrap_or(&task.effort)).into(),
            ),
        };
        let confirm = match task.custom {
            true => in_command(),
            false => value("task-confirm".into(), text::confirm(task.confirm).into()),
        };
        // 「将运行」：插件带来的种类没有这一行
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
        let command_row = (!command.is_empty()).then(|| {
            h_flex()
                .min_w_0()
                .gap(px(8.))
                .px(px(14.))
                .py(px(9.))
                .border_t_1()
                .border_color(border)
                .text_xs()
                .child(div().flex_none().text_color(muted).child(tr("将运行")))
                .child(
                    ui::clipped_with_tip("task-command", command, line)
                        .flex_shrink(1.)
                        .font_family(fr_ui::fonts::mono()),
                )
                .when(task.job.is_none(), |row| {
                    row.child(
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
                })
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
                })
        });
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
                .text_sm()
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
        let facts = [task_run::facts(&kit, task), task_run::rules(task)].concat();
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
                    .child(cell(tr("位置").into(), location))
                    .children(place.map(|place| cell(trc("字段", "运行环境").into(), place)))
                    .child(match task.job.is_some() {
                        true => cell(tr("运行内容").into(), preset),
                        false => cell(tr("终端预设").into(), preset),
                    })
                    // 命令、插件带来的种类没有这三样
                    .when(task.job.is_none(), |row| {
                        row.child(cell(tr("模型").into(), model))
                            .child(cell(tr("思考深度").into(), effort))
                            .child(cell(tr("需要确认时").into(), confirm))
                    })
                    .children(facts.into_iter().enumerate().map(|(ix, one)| {
                        cell(
                            one.label.into(),
                            value(format!("task-fact-{ix}").into(), one.value.into()),
                        )
                    }))
                    .when_some(trigger.clone(), |row, look| {
                        row.child(cell(
                            tr("触发器").into(),
                            value("task-trigger-text".into(), look.text.into()),
                        ))
                    }),
            )
            .when(!chain.is_empty(), |info| {
                info.child(render_chain(&kit, task, &chain, cx))
            })
            .children(command_row);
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
        let prompt = (!task.prompt.trim().is_empty()).then(|| {
            v_flex()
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
                        .child(task.prompt.trim().to_string()),
                )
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
        let runs = self.render_runs(machine, task, live, window, cx);
        let trust = self.render_trust_bar(machine, task, live, cx);
        let lost = match live {
            true => self.render_lost(machine, lost, cx),
            false => Vec::new(),
        };
        v_flex()
            .w_full()
            .max_w(px(1000.))
            .mx_auto()
            .px(px(28.))
            .py(px(22.))
            .gap(px(16.))
            .child(head)
            .children(trust)
            .children(lost)
            .children(trigger_error)
            .child(info)
            .children(prompt)
            .children(notes)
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
                warn_bar(warning)
                    .child(ui::icon(IconName::Unplug).flex_none().text_color(warning))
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
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, accent, danger, fg, hover) = (
            theme.muted_foreground,
            theme.border,
            theme.primary,
            theme.danger,
            theme.foreground,
            theme.list_hover,
        );
        let kit = self.kit(machine, cx);
        let app = self.app.read(cx);
        let board = self.board.read(cx);
        let book = app.task_book(machine);
        let windows = app.machine(machine).is_some_and(|m| m.windows);
        let clock = book.and_then(|book| book.file.clock.clone());
        let now = clock.as_ref().map(host_now).unwrap_or_default();
        let runs: Vec<Run> = book
            .map(|book| book.file.runs_of(&task.id).cloned().collect())
            .unwrap_or_default();
        let explain = front::keep_note(task);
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
            .when(!explain.is_empty(), |header| {
                header.child(
                    div()
                        .min_w_0()
                        .whitespace_normal()
                        .text_xs()
                        .text_color(muted)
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
        // 窄了各格不再对齐
        let narrow = short(self.table.get());
        let col = |w: f32| div().flex_none().when(!narrow, |cell| cell.w(px(w)));
        let head_row = h_flex()
            .id("task-runs-head")
            .test_support()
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
            .relative()
            .border_1()
            .border_color(border)
            .child(gauge(&self.table, short, cx))
            .when(!narrow, |table| table.child(head_row));
        for (ix, run) in runs.iter().enumerate() {
            let state = run_state(run, machine, live, board);
            // 实际开始的时刻（主机时区）；补运行的计划时刻在前面，靠「补运行」标签区分
            let started = match (&clock, run.started) {
                (Some(clock), secs) if secs > 0 => text::when(&clock.wall_at(secs), &now),
                _ => text::when(&run.at, &now),
            };
            let tag = front::trigger_text(run);
            let took = match (&run.wait, run.seconds) {
                (Some(wait), _) => fr_ui::proxy::waited(wait.since),
                (None, Some(seconds)) => text::duration(seconds),
                (None, None) => "—".into(),
            };
            // 有网页可看的那步（合并请求），点了在浏览器里打开
            let link = (run.steps.iter()).rfind(|step| !step.url.is_empty());
            let link = link.map(|step| {
                let url = step.url.clone();
                let said = text::reason(match step.message.is_empty() {
                    true => &step.name,
                    false => &step.message,
                });
                let mark = kinds::mark(&kit.step_mark(&step.step), 11., accent);
                let color = (accent.opacity(0.5), accent);
                run_chip(
                    ("task-run-link", ix),
                    color,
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
                let color = (danger.opacity(0.45), danger);
                run_chip(("task-run-failed", ix), color, IconName::CircleX, &said, "")
                    .test_support()
                    .aria_label(name)
            });
            let retry = task_run::retry(run, clock.as_ref());
            let retry = (!retry.is_empty()).then(|| {
                let close = Icon::new(IconName::Close).size(px(11.));
                let id = ("task-run-retry", ix);
                run_chip(id, (border, muted), IconName::Hourglass, &retry, "").child(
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
                    run_chip(("task-run-tree", ix), color, IconName::GitBranch, said, tip)
                };
                let kept = |said: &str, cx: &Context<Self>| {
                    let entry = own_entry(machine, windows, path);
                    chip((accent.opacity(0.5), accent), said, tr("打开工作树"))
                        .cursor_pointer()
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.emit(TaskPageEvent::OpenRepo(entry.clone()))
                        }))
                        .into_any_element()
                };
                match run.changes {
                    Some(n) if n > 0 => kept(&tf!("{n} 个文件有改动", n), cx),
                    Some(_) => chip((border, muted), tr("工作树已删除"), "").into_any_element(),
                    // 结束了却没记成删了：读不出有没有改动、没删掉，留着（原因在说明里）
                    None if run.ended.is_some() && !run.detached => kept(tr("工作树已保留"), cx),
                    None => {
                        let said = trc("运行记录", "工作树");
                        chip((border, muted), said, path).into_any_element()
                    }
                }
            });
            let (last, last_tone) = front::last_line(run, state, clock.as_ref());
            let last_color = (!last_tone.is_empty()).then(|| tone_color(last_tone, cx));
            // 会话还开着的：点这一行（或者「打开」）右边换成它的终端；结束了、存了画面的，和设了步骤的：点
            // 这一行（或者「查看」）右边换成存下的画面、各步的结果
            // 接着聊的对话还在的：点这一行右边是它的对话页
            let chatting = own_chat(run, machine).is_some_and(|id| board.row(&id).is_some());
            let opens = (run.enterable(state) || chatting) && live;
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
            let does = front::action(run, state, live, opens, detached.is_some());
            let clicks = matches!(does, "open" | "view");
            let action: Option<AnyElement> = match does {
                "open" | "view" => {
                    let open = open.clone();
                    let (id, label) = match does {
                        "open" => ("task-run-open", tr("打开")),
                        _ => ("task-run-screen", tr("查看")),
                    };
                    Some(
                        link_text((id, ix), label, accent)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                open(this, window, cx)
                            }))
                            .into_any_element(),
                    )
                }
                "cancel" => Some(
                    link_text(("task-run-cancel", ix), tr("取消"), accent)
                        .on_click(self.stop(machine, run, cx))
                        .into_any_element(),
                ),
                _ => detached.map(|id| {
                    link_text(("task-run-session", ix), tr("打开会话"), accent)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(TaskPageEvent::OpenTerminal(id.clone()))
                        }))
                        .into_any_element()
                }),
            };
            let color = state_color(state, cx);
            let does = col(64.).flex().justify_end().children(action);
            let last = h_flex()
                .min_w_0()
                .gap(px(6.))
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
                        .font_family(fr_ui::fonts::mono())
                        .when_some(last_color, |t, color| t.text_color(color)),
                );
            table = table.child(
                h_flex()
                    .id(("task-run", ix))
                    .test_support()
                    .px(px(14.))
                    .min_h(px(34.))
                    .gap(px(10.))
                    .when(narrow, |row| row.flex_wrap().gap_y(px(3.)).py(px(7.)))
                    .text_xs()
                    .when(ix > 0, |row| row.border_t_1().border_color(border))
                    .hover(|s| s.bg(hover))
                    .when(clicks, |row| {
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
                            .children((!tag.is_empty()).then(|| {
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
                                RunState::Proxy => Spinner::new()
                                    .icon(Icon::new(IconName::LoaderCircle))
                                    .color(color)
                                    .with_size(px(11.))
                                    .into_any_element(),
                                _ => run::state_dot(state, color),
                            })
                            .child(state.label()),
                    )
                    .child(col(84.).text_color(muted).child(took))
                    .map(|row| match narrow {
                        true => row.child(does.ml_auto()).child(last.w_full()),
                        false => row.child(last.flex_1()).child(does),
                    }),
            );
        }
        v_flex()
            .gap(px(8.))
            .child(header)
            .child(table)
            .into_any_element()
    }
}

/// 运行记录表折成两行；头一次画、还没量过的（0）先当放得下。
fn short(width: f32) -> bool {
    width > 0. && width < TABLE_MIN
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
    (fr_ui::presets::icon(icon).size(px(size)).flex_none())
        .text_color(fr_ui::presets::color(icon, hue, cx))
        .into_any_element()
}

/// 信息卡上「步骤」一行：运行前的，运行内容（主色），运行后的；插件不在了的是黄的。
fn render_chain(kit: &Kit, task: &TaskDef, chain: &[task_run::ChainStep], cx: &App) -> Div {
    let theme = cx.theme();
    let (muted, border, accent, warning, bg, fg) = (
        theme.muted_foreground,
        theme.border,
        theme.primary,
        theme.warning,
        theme.background,
        theme.foreground,
    );
    let dim = ui::tones(cx).dim;
    let mut chips = h_flex().flex_1().min_w_0().flex_wrap().gap(px(6.));
    for (ix, one) in chain.iter().enumerate() {
        if ix > 0 {
            chips = chips.child(
                Icon::new(IconName::ChevronRight)
                    .size(px(12.))
                    .flex_none()
                    .text_color(dim),
            );
        }
        let color = if one.gone { warning } else { muted };
        let icon = match one.core && !one.gone {
            true => job_icon(kit, task, 13., cx),
            false => kinds::mark(&one.mark, 13., color),
        };
        let tip = match one.tip.is_empty() {
            true => one.name.clone(),
            false => one.tip.clone(),
        };
        let line = match (one.gone, one.core) {
            (true, _) => warning.opacity(0.45),
            (_, true) => accent.opacity(0.4),
            _ => border,
        };
        chips = chips.child(
            h_flex()
                .id(("task-chain", ix))
                .test_support()
                .aria_label(tip.clone())
                .min_w_0()
                .max_w(px(240.))
                .h(px(24.))
                .px(px(9.))
                .gap(px(6.))
                .rounded(px(6.))
                .border_1()
                .border_color(line)
                .bg(match one.core {
                    true => bg.blend(accent.opacity(0.08)),
                    false => bg,
                })
                .text_color(fg)
                .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                .child(icon)
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .when(one.code, |name| name.font_family(fr_ui::fonts::mono()))
                        .child(one.name.clone()),
                ),
        );
    }
    h_flex()
        .items_start()
        .min_w_0()
        .gap(px(8.))
        .px(px(14.))
        .py(px(7.))
        .border_t_1()
        .border_color(border)
        .text_xs()
        .child(
            div()
                .flex_none()
                .line_height(px(24.))
                .text_color(muted)
                .child(tr("步骤")),
        )
        .child(chips)
}

/// 详情上面要处理的一条：黄边、淡底。
fn warn_bar(warning: Hsla) -> Div {
    h_flex()
        .gap(px(10.))
        .px(px(12.))
        .py(px(8.))
        .rounded(px(8.))
        .border_1()
        .border_color(warning.opacity(0.45))
        .bg(warning.opacity(0.07))
        .text_sm()
}

/// 运行记录里的小牌：工作树、合并请求、失败的步骤、等着的重试。放不下时缩窄，悬停写全文，下一行是 `tip`。
fn run_chip(
    id: impl Into<ElementId>,
    (line, color): (Hsla, Hsla),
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
        .gap(px(3.))
        .px(px(6.))
        .rounded_full()
        .border_1()
        .border_color(line)
        .text_xs()
        .text_color(color)
        .child(div().flex_none().text_size(px(11.)).child(mark))
        .child(div().min_w_0().max_w(px(200.)).truncate().child(text))
        .tooltip(move |window, cx| ui::tip(full.clone(), window, cx))
}

/// 一行提醒：灰色（没连着）或黄色（主机重启后不运行），后面可以跟一个链接。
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

fn link_text(
    id: impl Into<ElementId>,
    label: &'static str,
    color: Hsla,
) -> ObservedElement<Stateful<Div>> {
    div()
        .id(id)
        .test_support()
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
