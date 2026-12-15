//! 定时任务：查看、启用、立即运行，看运行的回答、继续对话（原型第六版）。kuaid 推来整份任务和运行
//! 记录，运行的状态照电脑版（`fr_core::tasks::run_state`）用会话列表算。要人处理的只有等待确认、启动
//! 失败（[`fr_core::tasks::attention`]）；正常跑完的写「已完成」，任务开着「完成时通知」时只发通知。

use std::sync::Arc;

use fr_core::i18n::tr;
use fr_core::protocol::HookState;
use fr_core::session_state::TermState;
use fr_core::task_text;
use fr_core::tasks::{self, Outcome, Run, RunLook, Task, TaskFile, TaskOp};

use crate::app::{Core, CoreError};
use crate::board::{Board, GroupKind, Tool, tool_named};
use crate::chat::{ChatHandle, ChatListener};
use crate::ssh::runtime;
use crate::term::{Shared, TermHandle, TermListener};

/// 跑完的「完成时通知」留多久（之后不再算，通知收回）
const NOTICE_SECS: u64 = 24 * 3600;

/// 一个定时任务（任务页的卡片、详情页）。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TaskView {
    pub id: String,
    pub name: String,
    /// 每次运行发给程序的提示词；没有的是空的
    pub prompt: String,
    pub enabled: bool,
    /// 什么时候运行（「每天 02:00」）
    pub schedule: String,
    /// 在哪运行：仓库的名字，没选仓库的写「不选仓库」
    pub place: String,
    /// 运行的程序（预设的名字）
    pub program: String,
    pub tool: Tool,
    /// 下一次（「明天 02:00」）；暂停了、不会再运行的是空的
    pub next: String,
    /// 要人处理的运行有几次（等待确认、启动失败）
    pub attention: u32,
    /// 新的在前
    pub runs: Vec<RunView>,
}

/// 一次运行（详情页的运行记录、运行页）。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct RunView {
    pub id: String,
    /// 本该运行的时间（「今天 02:00」），按主机的时区
    pub at: String,
    pub state: RunState,
    /// 状态写成的字（「已完成」）
    pub label: String,
    /// 要人处理（等待确认，最近一次启动失败）
    pub attention: bool,
    /// 用了多久（「5 分 48 秒」）；没记的是空的
    pub took: String,
    /// 最后要紧的一行；跳过、失败的是原因
    pub last: String,
    /// 会话还开着：它的编号，点开进它的终端
    pub term: Option<String>,
    /// 结束了、存着最后的画面
    pub screen: bool,
    /// 读得到 AI 的回答（Claude Code、Codex，跑完了的）：运行页先显示回答
    pub answer: bool,
    /// 能「继续对话」
    pub can_continue: bool,
    /// 交互的 AI 程序不能继续对话的原因；能的、不是 AI 程序的是空的
    pub no_continue: String,
    /// 「继续对话」开的对话会话还在、算这次运行的：运行页原地是它，接着聊
    pub chat: Option<String>,
    /// 那个对话会话转成了普通会话、还在：「打开对话」到会话列表里看它
    pub moved_chat: Option<String>,
}

/// 一次运行现在怎么样（`fr_core::tasks::RunState`，电脑版同一套）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RunState {
    Running,
    /// 程序在等人确认
    Asking,
    /// 程序停下了，会话还开着
    Done,
    /// 会话结束了
    Ended,
    /// 主机没连着，不知道
    Unknown,
    /// 会话转成了普通会话，在会话列表里
    Detached,
    Skipped,
    Failed,
    /// 在等主机的代理就绪，还没开终端
    Proxy,
}

impl From<tasks::RunState> for RunState {
    fn from(state: tasks::RunState) -> RunState {
        match state {
            tasks::RunState::Running => RunState::Running,
            tasks::RunState::Asking => RunState::Asking,
            tasks::RunState::Done => RunState::Done,
            tasks::RunState::Ended => RunState::Ended,
            tasks::RunState::Unknown => RunState::Unknown,
            tasks::RunState::Detached => RunState::Detached,
            tasks::RunState::Skipped => RunState::Skipped,
            tasks::RunState::Failed => RunState::Failed,
            tasks::RunState::Proxy => RunState::Proxy,
        }
    }
}

/// 一次运行开的终端在会话列表里的样子（[`Board::run_term`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunTerm {
    pub state: TermState,
    pub hook: Option<HookState>,
    /// 在手机上看过它最近一次输出以后的样子
    pub seen: bool,
    /// 屏幕上最后一行
    pub last: String,
}

/// 这次运行现在怎么样。`term`：它的终端在会话列表里的样子（不在是 None）；`chat`：它名下接着聊的
/// 对话会话报的状态（[`Board::run_chat`]）；`online`：主机连着。
pub(crate) fn run_state(
    run: &Run,
    term: Option<&RunTerm>,
    chat: Option<fr_core::agent::Status>,
    online: bool,
) -> tasks::RunState {
    let look = term.map(|term| RunLook {
        state: term.state,
        hook: term.hook,
        seen: term.seen,
    });
    tasks::run_state(run, look, chat, online)
}

/// 任务运行的程序画哪个图标。
pub(crate) fn tool_of(task: &Task) -> Tool {
    let command = task.program_command();
    match tool_named(&fr_core::preset::program_of(command)) {
        Some(tool) => tool,
        None if command.trim().is_empty() => Tool::Shell,
        None => Tool::Command,
    }
}

/// 任务在哪运行：仓库的名字，没选仓库的写「不选仓库」。
pub(crate) fn place_of(board: &Board, task: &Task) -> String {
    match task.in_task_dir() {
        true => tr("不选仓库").to_string(),
        false => board.name_of(GroupKind::Repo, &task.repo),
    }
}

/// 跑完的时刻（1970 年以来的秒数）：开始加用时；还没记用时的是 None。
pub(crate) fn done_at(run: &Run) -> Option<u64> {
    run.seconds.map(|took| run.started + took)
}

/// 开着「完成时通知」（`notify_done`）的任务刚跑完的这一次（只发通知，不算要人处理）。`now`：现在（秒）。
pub(crate) fn notice(notify_done: bool, run: &Run, state: tasks::RunState, now: u64) -> bool {
    notify_done
        && state.finished()
        && done_at(run).is_some_and(|at| now.saturating_sub(at) < NOTICE_SECS)
}

/// 任务页要的全部任务（`online`：主机连着）：有要人处理的排前面。
pub(crate) fn views(board: &Board, file: &TaskFile, online: bool) -> Vec<TaskView> {
    let now = file.clock.as_ref().map(|clock| clock.host_now());
    let mut views: Vec<TaskView> = file
        .tasks
        .iter()
        .map(|task| {
            let runs: Vec<RunView> = file
                .runs_of(&task.id)
                .map(|run| run_view(board, file, task, run, now.as_ref(), online))
                .collect();
            let next = match (task.enabled, &now) {
                (true, Some(now)) => task
                    .schedule
                    .next_after(now)
                    .map(|at| task_text::when(&at, now))
                    .unwrap_or_default(),
                _ => String::new(),
            };
            // 预设的名字；没有的写程序，认不出的（自定义命令）写命令本身
            let program = match (task.preset.name.trim(), task.program()) {
                ("", Some(program)) => program.name.to_string(),
                ("", None) => task.program_command().trim().to_string(),
                (name, _) => name.to_string(),
            };
            TaskView {
                id: task.id.clone(),
                name: task.name.clone(),
                prompt: task.prompt.trim().to_string(),
                enabled: task.enabled,
                schedule: task_text::schedule(&task.schedule),
                place: place_of(board, task),
                program,
                tool: tool_of(task),
                next,
                attention: runs.iter().filter(|run| run.attention).count() as u32,
                runs,
            }
        })
        .collect();
    views.sort_by_key(|view| view.attention == 0);
    views
}

fn run_view(
    board: &Board,
    file: &TaskFile,
    task: &Task,
    run: &Run,
    now: Option<&fr_core::schedule::Wall>,
    online: bool,
) -> RunView {
    let term = run
        .term
        .as_deref()
        .and_then(|id| board.run_term(id, online));
    let state = run_state(run, term.as_ref(), board.run_chat(run), online);
    // 接着聊的对话：会话列表里还有它才算（结束了的 kuaid 过一会儿清掉记录）
    let chat = (run.chat.clone()).filter(|chat| board.info(chat).is_some());
    let last = match state {
        tasks::RunState::Skipped | tasks::RunState::Failed => {
            task_text::reason(&run.reason).to_string()
        }
        // 会话还开着：屏幕上现在的最后一行
        _ => match term.as_ref().filter(|term| !term.last.is_empty()) {
            Some(term) if state.open() => term.last.clone(),
            _ => run.last.clone(),
        },
    };
    let interactive = match run.launch.is_empty() {
        false => run.stays,
        true => task.stays(),
    };
    let target = tasks::continue_target(run);
    let started = run.outcome == Outcome::Started && !run.detached;
    RunView {
        id: run.id.clone(),
        at: match now {
            Some(now) => task_text::when(&run.at, now),
            None => task_text::short_when(&run.at, None),
        },
        state: state.into(),
        label: state.label().to_string(),
        attention: tasks::attention(file, run, state),
        took: run.seconds.map(task_text::duration).unwrap_or_default(),
        last,
        term: (run.term.clone()).filter(|_| run.ended.is_none() && state.open()),
        screen: run.screen && run.ended.is_some(),
        answer: tasks::turn_readable(run) && state.finished(),
        can_continue: started && interactive && target.is_ok() && state.finished(),
        no_continue: match (target, interactive && started) {
            (Err(why), true) => why.to_string(),
            _ => String::new(),
        },
        chat: chat.clone().filter(|_| !run.chat_free),
        moved_chat: chat.filter(|_| run.chat_free),
    }
}

#[uniffi::export]
impl Core {
    /// 启用（`on`）、暂停一个任务。
    pub fn task_enable(&self, host: String, task: String, on: bool) -> Result<(), CoreError> {
        let conn = self.live(&host)?;
        let op = TaskOp::Enable {
            id: task,
            enabled: on,
        };
        runtime().block_on(conn.task_apply(vec![op]))?;
        Ok(())
    }

    /// 立即运行一次（运行记录由 kuaid 推来）。
    pub fn task_run_now(&self, host: String, task: String) -> Result<(), CoreError> {
        let conn = self.live(&host)?;
        runtime().block_on(conn.task_run(&task))?;
        Ok(())
    }

    /// 打开一次结束了的运行存下的最后画面（只看）。
    pub fn open_run_screen(
        &self,
        host: String,
        run: String,
        listener: Arc<dyn TermListener>,
    ) -> Result<Arc<TermHandle>, CoreError> {
        let conn = self.live(&host)?;
        let found = self
            .inner
            .read_board(&host, |board| board.task_run(&run).cloned())
            .flatten();
        let bytes = runtime().block_on(conn.task_screen(&run))?;
        // 0 是旧版本没记大小：那时任务的终端开出来是 120×36
        let (cols, rows) = match found.as_ref().filter(|run| run.cols > 0 && run.rows > 0) {
            Some(run) => (run.cols, run.rows),
            None => (120, 36),
        };
        let shared = Shared::still(&run, cols, rows, &bytes, listener);
        Ok(Arc::new(TermHandle { shared }))
    }

    /// 打开一次运行的对话（只看）：程序自己存的，kuaid 读出来（`task.turn`），读到了推给 `listener`；
    /// 读不到时推「连接中断」写原因。
    pub fn open_run_chat(
        &self,
        host: String,
        run: String,
        listener: Arc<dyn ChatListener>,
    ) -> Arc<ChatHandle> {
        let found = (self.inner)
            .read_board(&host, |board| {
                let run = board.task_run(&run)?.clone();
                let task = board.task_def(&run.task).cloned();
                Some((run, task))
            })
            .flatten();
        let (cwd, agent) = match &found {
            Some((run, task)) => (
                run.worktree
                    .clone()
                    .unwrap_or_else(|| match run.repo.is_empty() {
                        false => run.repo.clone(),
                        true => task
                            .as_ref()
                            .map(|task| task.repo.clone())
                            .unwrap_or_default(),
                    }),
                tasks::continue_target(run).ok().map(|(agent, _)| agent),
            ),
            None => (String::new(), None),
        };
        let shared = crate::chat::Shared::archived(&run, &cwd, listener);
        match self.live(&host) {
            Ok(conn) => {
                let weak = Arc::downgrade(&shared);
                runtime().spawn(async move {
                    let items = (conn.task_turn(&run).await).map_err(|err| format!("{err:#}"));
                    if let Some(shared) = weak.upgrade() {
                        shared.fill(agent, items);
                    }
                });
            }
            Err(err) => shared.fill(agent, Err(err.to_string())),
        }
        Arc::new(ChatHandle { shared })
    }

    /// 「继续对话」：主机上开对话会话接着这次运行（带上这次的对话，接着程序那边的会话），返回会话
    /// 编号。要等主机回话，在 IO 线程上调。
    pub fn task_continue(&self, host: String, run: String) -> Result<String, CoreError> {
        let conn = self.live(&host)?;
        Ok(runtime().block_on(conn.task_continue(&run))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn started() -> Run {
        Run {
            id: "r1".into(),
            task: "t1".into(),
            outcome: Outcome::Started,
            term: Some("t7".into()),
            started: 1000,
            ..Run::default()
        }
    }

    #[test]
    fn 完成时通知_只算刚跑完的() {
        let mut run = started();
        run.seconds = Some(60);
        let finished = tasks::RunState::Done;
        assert!(!notice(false, &run, finished, 1100), "没开「完成时通知」");
        assert!(notice(true, &run, finished, 1100));
        assert!(!notice(true, &run, tasks::RunState::Running, 1100));
        assert!(
            !notice(true, &run, finished, 1060 + NOTICE_SECS),
            "过了一天"
        );
        run.seconds = None;
        assert!(!notice(true, &run, finished, 1100), "还没记用时");
    }

    #[test]
    fn 终端的钩子_算等待确认() {
        let run = started();
        let term = RunTerm {
            state: TermState::Waiting,
            hook: Some(HookState::Asking),
            seen: false,
            last: String::new(),
        };
        assert_eq!(
            run_state(&run, Some(&term), None, true),
            tasks::RunState::Asking
        );
        // 终端结束了、接着聊的对话在等确认：也算等待确认；转成了普通会话的不算
        let mut run = Run {
            ended: Some(2000),
            chat: Some("a1".into()),
            ..run
        };
        let asking = Some(fr_core::agent::Status::Waiting);
        assert_eq!(run_state(&run, None, asking, true), tasks::RunState::Asking);
        run.chat_free = true;
        assert_eq!(run_state(&run, None, asking, true), tasks::RunState::Ended);
        assert_eq!(RunState::from(tasks::RunState::Asking), RunState::Asking);
    }
}
