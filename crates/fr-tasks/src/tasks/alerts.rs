//! 定时任务的提醒：一次运行要人处理了（等待确认、启动失败），或者跑完了而任务开着「完成时通知」。
//! 按运行记录和终端的样子（[`run_state`]）和上次看到的比，变了才提醒；刚读到一台主机的任务时只记下
//! 现状，不提醒旧的。

use std::collections::{HashMap, HashSet};

use fr_core::tasks::{Run, RunState, Task};
use fr_term::term_board::TermBoard;
use fr_ui::app_state::AppState;

use super::page::run_state;

/// 要提醒的一次运行。
pub struct Alert {
    pub machine: String,
    pub task: Task,
    pub run: Run,
    pub state: RunState,
}

#[derive(Default)]
pub struct TaskAlerts {
    /// (主机, 运行编号) → 上次看到的状态
    states: HashMap<(String, String), RunState>,
    /// 读到过任务的主机：之后新出现的运行才算新的
    known: HashSet<String>,
}

impl TaskAlerts {
    /// 看一遍各台的运行，返回要提醒的。
    pub fn check(&mut self, app: &AppState, board: &TermBoard) -> Vec<Alert> {
        let mut alerts = Vec::new();
        let mut states = HashMap::new();
        let machines = app.task_machines();
        self.known.retain(|machine| machines.contains(machine));
        for machine in machines {
            let Some(book) = app.task_book(&machine) else {
                continue;
            };
            let first = self.known.insert(machine.clone());
            for run in &book.file.runs {
                let state = run_state(run, &machine, book.live, board);
                let key = (machine.clone(), run.id.clone());
                let before = self.states.get(&key).copied();
                states.insert(key, state);
                if first || before == Some(state) {
                    continue;
                }
                let Some(task) = book.file.task(&run.task) else {
                    continue;
                };
                let counted =
                    !state.needs_hand() || fr_core::tasks::attention(&book.file, run, state);
                if counted && wants(before, state, task.notify_done) {
                    alerts.push(Alert {
                        machine: machine.clone(),
                        task: task.clone(),
                        run: run.clone(),
                        state,
                    });
                }
            }
        }
        self.states = states;
        alerts
    }
}

/// 状态从 `before` 变成 `now` 要不要提醒：要人处理的，新出现的、从运行中变过来的提醒；跑完了的，看着
/// 它从运行中、等待确认变过来，任务又开着「完成时通知」（`notify_done`）才提醒。主机没连着时不知道
/// （[`RunState::Unknown`]），连上后变成什么都不算新的。
fn wants(before: Option<RunState>, now: RunState, notify_done: bool) -> bool {
    let live = |state: Option<RunState>| {
        matches!(
            state,
            Some(RunState::Running | RunState::Asking | RunState::Proxy | RunState::Quota)
        )
    };
    if now.needs_hand() {
        return before.is_none() || (live(before) && before != Some(now));
    }
    now.finished() && notify_done && live(before) && before != Some(RunState::Proxy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 只提醒要人处理的_跑完的看任务的设置() {
        let (running, asking, done) = (
            Some(RunState::Running),
            Some(RunState::Asking),
            RunState::Done,
        );
        assert!(wants(running, RunState::Asking, false));
        assert!(wants(None, RunState::Failed, false), "新出现的启动失败");
        assert!(wants(Some(RunState::Proxy), RunState::Failed, false));
        assert!(!wants(Some(RunState::Unknown), RunState::Asking, false));
        assert!(!wants(running, done, false), "正常跑完的不提醒");
        assert!(!wants(asking, RunState::Ended, false));
        assert!(wants(running, done, true));
        assert!(wants(asking, RunState::Ended, true));
        assert!(
            !wants(Some(RunState::Unknown), done, true),
            "连上后才知道的不算"
        );
        assert!(
            !wants(Some(done), RunState::Ended, true),
            "完成后结束会话不再提醒"
        );
    }
}
