//! 定时任务：只查看、启用、立即运行（原型第二版定的范围）。kuaid 推来整份任务和运行记录，运行的状态
//! 照电脑版任务页（`fr-tasks` 的 `run_state`）用会话列表算。

use std::sync::Arc;

use fr_core::i18n::tr;
use fr_core::session_state::TermState;
use fr_core::task::ArgStyle;
use fr_core::task_text;
use fr_core::tasks::{Outcome, Run, Task, TaskFile, TaskOp};

use crate::app::{Core, CoreError};
use crate::board::{Board, GroupKind, Tool, tool_named};
use crate::ssh::runtime;
use crate::term::{Shared, TermHandle, TermListener};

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
    /// 待查看的运行有几次
    pub unseen: u32,
    /// 新的在前
    pub runs: Vec<RunView>,
}

/// 一次运行（详情页的运行记录）。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct RunView {
    pub id: String,
    /// 本该运行的时间（「今天 02:00」），按主机的时区
    pub at: String,
    pub state: RunState,
    /// 状态写成的字（「待查看」）
    pub label: String,
    /// 用了多久（「5 分 48 秒」）；没记的是空的
    pub took: String,
    /// 最后要紧的一行；跳过、失败的是原因
    pub last: String,
    /// 会话还开着：它的编号，点开进它的终端
    pub term: Option<String>,
    /// 结束了、存着最后的画面
    pub screen: bool,
}

/// 一次运行现在怎么样（和电脑版任务页同一套）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RunState {
    Running,
    /// 停下来了、还没看过
    Waiting,
    /// 看过最近一次输出以后的样子了
    Seen,
    /// 还没看过，程序没有输出：普通命令不提醒，AI 助手还没到所设的时长
    Quiet,
    /// 回到了 shell 的提示符
    Idle,
    /// AI 程序回答完闲置久了由 kuaid 结束、最后的画面还没人看过
    Unseen,
    /// 主机没连着，不知道
    Unknown,
    Ended,
    /// 会话转成了普通会话，在会话列表里
    Detached,
    Skipped,
    Failed,
    /// 在等主机的代理就绪，还没开终端
    Proxy,
}

impl RunState {
    fn label(self) -> &'static str {
        match self {
            RunState::Running => tr("运行中"),
            RunState::Waiting | RunState::Unseen => tr("待查看"),
            RunState::Seen => tr("已查看"),
            RunState::Quiet => tr("静默"),
            RunState::Idle => tr("空闲"),
            RunState::Unknown => tr("状态未知"),
            RunState::Ended => tr("已结束"),
            RunState::Detached => tr("已转为会话"),
            RunState::Skipped => tr("已跳过"),
            RunState::Failed => tr("启动失败"),
            RunState::Proxy => tr("等待代理就绪"),
        }
    }

    /// 会话还开着、能进它的终端。
    fn open(self) -> bool {
        matches!(
            self,
            RunState::Running
                | RunState::Waiting
                | RunState::Seen
                | RunState::Quiet
                | RunState::Idle
                | RunState::Unknown
        )
    }

    fn wants_look(self) -> bool {
        matches!(self, RunState::Waiting | RunState::Unseen)
    }
}

/// 一次运行开的终端在会话列表里的样子（[`Board::run_term`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunTerm {
    pub state: TermState,
    /// 在手机上看过它最近一次输出以后的样子
    pub seen: bool,
    /// 屏幕上最后一行
    pub last: String,
}

/// 这次运行现在怎么样。`term`：它的终端在会话列表里的样子（不在是 None）；`online`：主机连着。
pub(crate) fn run_state(run: &Run, term: Option<&RunTerm>, online: bool) -> RunState {
    match run.outcome {
        Outcome::Skipped => return RunState::Skipped,
        Outcome::Failed => return RunState::Failed,
        Outcome::Waiting => return RunState::Proxy,
        Outcome::Started => {}
    }
    if run.detached {
        return RunState::Detached;
    }
    if run.ended.is_some() {
        return match run.unseen {
            true => RunState::Unseen,
            false => RunState::Ended,
        };
    }
    match term {
        Some(term) => match term.state {
            TermState::Running => RunState::Running,
            TermState::Waiting => RunState::Waiting,
            TermState::Unknown => RunState::Unknown,
            _ if term.seen => RunState::Seen,
            TermState::Quiet => RunState::Quiet,
            TermState::Idle => RunState::Idle,
        },
        None if !online => RunState::Unknown,
        // 会话已经没了，kuaid 下一次看的时候记上结束
        None => RunState::Ended,
    }
}

/// 任务运行的程序画哪个图标。
fn tool_of(task: &Task) -> Tool {
    match task.style() {
        Some(ArgStyle::Claude) => Tool::Claude,
        Some(ArgStyle::Codex) => Tool::Codex,
        Some(ArgStyle::OpenCode) => Tool::OpenCode,
        Some(ArgStyle::Antigravity) => Tool::Agy,
        None => {
            let command = task.program_command();
            match tool_named(&fr_core::preset::program_of(command)) {
                Some(tool) => tool,
                None if command.trim().is_empty() => Tool::Shell,
                None => Tool::Command,
            }
        }
    }
}

/// 任务页要的全部任务（`online`：主机连着）。
pub(crate) fn views(board: &Board, file: &TaskFile, online: bool) -> Vec<TaskView> {
    let now = file.clock.as_ref().map(|clock| clock.host_now());
    file.tasks
        .iter()
        .map(|task| {
            let runs: Vec<RunView> = file
                .runs
                .iter()
                .filter(|run| run.task == task.id)
                .map(|run| run_view(board, run, now.as_ref(), online))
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
            let program = match (task.preset.name.trim(), task.style()) {
                ("", Some(style)) => task_text::program(style).to_string(),
                ("", None) => task.program_command().trim().to_string(),
                (name, _) => name.to_string(),
            };
            TaskView {
                id: task.id.clone(),
                name: task.name.clone(),
                prompt: task.prompt.trim().to_string(),
                enabled: task.enabled,
                schedule: task_text::schedule(&task.schedule),
                place: match task.in_task_dir() {
                    true => tr("不选仓库").to_string(),
                    false => board.name_of(GroupKind::Repo, &task.repo),
                },
                program,
                tool: tool_of(task),
                next,
                unseen: runs.iter().filter(|run| run.state.wants_look()).count() as u32,
                runs,
            }
        })
        .collect()
}

fn run_view(
    board: &Board,
    run: &Run,
    now: Option<&fr_core::schedule::Wall>,
    online: bool,
) -> RunView {
    let term = run
        .term
        .as_deref()
        .and_then(|id| board.run_term(id, online));
    let state = run_state(run, term.as_ref(), online);
    let last = match state {
        RunState::Skipped | RunState::Failed => task_text::reason(&run.reason).to_string(),
        // 会话还开着：屏幕上现在的最后一行
        _ => match term.as_ref().filter(|term| !term.last.is_empty()) {
            Some(term) if state.open() => term.last.clone(),
            _ => run.last.clone(),
        },
    };
    RunView {
        id: run.id.clone(),
        at: match now {
            Some(now) => task_text::when(&run.at, now),
            None => task_text::short_when(&run.at, None),
        },
        state,
        label: state.label().to_string(),
        took: run.seconds.map(task_text::duration).unwrap_or_default(),
        last,
        term: run.term.clone().filter(|_| state.open()),
        screen: run.screen && run.ended.is_some(),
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

    /// 打开一次结束了的运行存下的最后画面（只看）。闲置结束时没人看过的，记成看过。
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
        if found.is_some_and(|run| run.unseen) {
            let op = TaskOp::Seen { run: run.clone() };
            let _ = runtime().block_on(conn.task_apply(vec![op]));
        }
        let shared = Shared::still(&run, cols, rows, &bytes, listener);
        Ok(Arc::new(TermHandle { shared }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::tasks::{Outcome, Run};

    fn started() -> Run {
        Run {
            id: "r1".into(),
            task: "t1".into(),
            outcome: Outcome::Started,
            term: Some("t7".into()),
            ..Run::default()
        }
    }

    fn term(state: TermState, seen: bool) -> RunTerm {
        RunTerm {
            state,
            seen,
            last: String::new(),
        }
    }

    #[test]
    fn outcome_first() {
        let mut run = started();
        run.outcome = Outcome::Skipped;
        assert_eq!(run_state(&run, None, true), RunState::Skipped);
        run.outcome = Outcome::Failed;
        assert_eq!(run_state(&run, None, true), RunState::Failed);
        run.outcome = Outcome::Waiting;
        assert_eq!(run_state(&run, None, true), RunState::Proxy);
    }

    #[test]
    fn ended_and_detached() {
        let mut run = started();
        run.ended = Some(100);
        assert_eq!(run_state(&run, None, true), RunState::Ended);
        run.unseen = true;
        assert_eq!(run_state(&run, None, true), RunState::Unseen);
        assert!(RunState::Unseen.wants_look());
        let mut run = started();
        run.detached = true;
        assert_eq!(run_state(&run, None, true), RunState::Detached);
    }

    #[test]
    fn follows_the_terminal() {
        let run = started();
        let at = |state, seen| run_state(&run, Some(&term(state, seen)), true);
        assert_eq!(at(TermState::Running, false), RunState::Running);
        assert_eq!(at(TermState::Waiting, false), RunState::Waiting);
        assert_eq!(at(TermState::Quiet, false), RunState::Quiet);
        assert_eq!(at(TermState::Quiet, true), RunState::Seen);
        assert_eq!(at(TermState::Idle, true), RunState::Seen);
        assert_eq!(at(TermState::Idle, false), RunState::Idle);
        assert!(RunState::Seen.open());
    }

    #[test]
    fn gone_terminal() {
        let run = started();
        // 主机没连着：不知道；连着却不在列表里：已经结束了
        assert_eq!(run_state(&run, None, false), RunState::Unknown);
        assert_eq!(run_state(&run, None, true), RunState::Ended);
        assert!(!RunState::Ended.open());
    }
}
