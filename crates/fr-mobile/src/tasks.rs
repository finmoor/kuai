//! 定时任务：查看、启用、立即运行，看运行的回答、继续对话（原型第六版）。任务和运行的视图是共用的
//! （[`fr_front::tasks`]，和网页端同一套）；这里是手机要调主机的那几件事。

use std::sync::Arc;

use fr_core::files::human_size;
use fr_core::plugins::method;
use fr_core::steps::StepOutput;
use fr_core::tasks::{Run, Task, TaskOp};
use fr_core::tf;
use fr_front::board::Board;
use fr_front::remote::{RemoteLack, lacking};
use fr_front::task_edit::Kit;
pub use fr_front::task_run::RunStep;
pub use fr_front::tasks::*;
use serde_json::json;

use crate::app::{Core, CoreError};
use crate::chat::{ChatHandle, ChatListener};
use crate::ssh::runtime;
use crate::term::{Shared, TermHandle, TermListener};

/// 一次运行的画面、对话在各处的编号：它加运行的编号
pub(crate) const RUN: &str = "run/";

/// 一步的输出。
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct StepText {
    /// 前面没存下的：「输出过长，前 3 MB 未保存」
    pub cut: String,
    /// 命令：「$ npm test」
    pub command: String,
    pub text: String,
    /// 失败的原因；输出里已经写着的是空的
    pub end: String,
}

/// 照着一步的结果排好它的输出（同网页的运行页）。
fn step_text(step: &RunStep, got: StepOutput) -> StepText {
    let text = got.output.trim_end_matches('\n').to_string();
    StepText {
        cut: match got.cut {
            0 => String::new(),
            cut => tf!("输出过长，前 {size} 未保存", size = human_size(cut)),
        },
        command: match step.code && got.cut == 0 {
            true => format!("$ {}", step.name),
            false => String::new(),
        },
        end: match text.ends_with(&step.end) {
            true => String::new(),
            false => step.end.clone(),
        },
        text,
    }
}

/// 任务用着、现在没有的插件。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TaskLack {
    pub plugin: String,
    /// 写什么、怎么办
    pub lack: RemoteLack,
}

/// 任务用着的种类、步骤里没有了的：（种类，「插件/编号」）。
fn gone(kit: &Kit, task: &Task) -> Vec<(&'static str, String)> {
    let job = (task.job.iter())
        .filter(|job| job.plugged().is_some() && kit.kinds.job(&job.job).is_none())
        .map(|job| ("job", job.job.clone()));
    let steps = (task.before.iter().chain(&task.after))
        .filter(|step| step.plugged().is_some() && kit.kinds.step(&step.step).is_none())
        .map(|step| ("step", step.step.clone()));
    job.chain(steps).collect()
}

/// 一次运行在哪个仓库、哪个目录：在工作树里的是工作树。
pub(crate) fn run_dirs(board: &Board, run: &Run) -> (String, String) {
    let task = || board.task_def(&run.task).map(|task| task.repo.clone());
    let root = match run.repo.is_empty() {
        true => task().unwrap_or_default(),
        false => run.repo.clone(),
    };
    let cwd = run.worktree.clone().unwrap_or_else(|| root.clone());
    (root, cwd)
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

    /// 停下运行前后的步骤、等着的重试（[`RunView::cancel`]）。
    pub fn task_run_stop(&self, host: String, run: String) -> Result<(), CoreError> {
        let conn = self.live(&host)?;
        runtime().block_on(conn.task_cancel(&run))?;
        Ok(())
    }

    /// 一次运行里一步的输出。
    pub fn task_step(
        &self,
        host: String,
        run: String,
        step: RunStep,
    ) -> Result<StepText, CoreError> {
        let conn = self.live(&host)?;
        let index = step.index.unwrap_or_default();
        let got = runtime().block_on(conn.task_step(&run, index))?;
        Ok(step_text(&step, got))
    }

    /// 任务用着的插件停用、卸载了的：写什么、能怎么办，一个插件一条。
    pub fn task_lacks(&self, host: String, task: String) -> Result<Vec<TaskLack>, CoreError> {
        let mut gone = (self.inner)
            .read_board(&host, |board| {
                let task = board.task_def(&task)?;
                Some(gone(&Kit::of(board.machine()), task))
            })
            .flatten()
            .unwrap_or_default();
        if gone.is_empty() {
            return Ok(Vec::new());
        }
        let plugin = |key: &str| key.split('/').next().unwrap_or_default().to_string();
        let mut seen = std::collections::BTreeSet::new();
        gone.retain(|(_, key)| seen.insert(plugin(key)));
        let conn = self.live(&host)?;
        let plugins = runtime().block_on(conn.plugins(method::LIST, json!({})))?;
        Ok((gone.into_iter())
            .map(|(kind, key)| {
                let plugin = plugin(&key);
                let lack = lacking(&plugins, kind, &plugin, &key);
                TaskLack { plugin, lack }
            })
            .filter(|one| !one.lack.text.is_empty())
            .collect())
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
            .read_board(&host, |board| {
                let run = board.task_run(&run)?;
                Some((run.clone(), run_dirs(board, run)))
            })
            .flatten();
        let bytes = runtime().block_on(conn.task_screen(&run))?;
        // 0 是旧版本没记大小：那时任务的终端开出来是 120×36
        let (cols, rows) = match &found {
            Some((run, _)) if run.cols > 0 && run.rows > 0 => (run.cols, run.rows),
            _ => (120, 36),
        };
        let shared = Shared::still(&format!("{RUN}{run}"), cols, rows, &bytes, listener);
        if let Some((run, (repo, _))) = &found {
            shared.link_as(conn, &run.program, repo);
        }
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
                let run = board.task_run(&run)?;
                let agent = fr_core::tasks::continue_target(run).ok();
                Some((run_dirs(board, run), agent.map(|(agent, _)| agent)))
            })
            .flatten();
        let ((root, cwd), agent) = found.unwrap_or_default();
        let shared = crate::chat::Shared::archived(&format!("{RUN}{run}"), &cwd, listener);
        shared.set_root(&root);
        match self.live(&host) {
            Ok(conn) => {
                shared.link_as(conn.clone());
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

    fn step(code: bool, end: &str) -> RunStep {
        RunStep {
            index: Some(1),
            part: "after".into(),
            part_name: "运行后".into(),
            name: "npm test".into(),
            code,
            mark: Default::default(),
            ai: false,
            state: "fail".into(),
            label: "失败".into(),
            tone: "bad".into(),
            text: String::new(),
            end: end.into(),
            url: String::new(),
            output: true,
            took: String::new(),
        }
    }

    #[test]
    fn 一步的输出_前面写命令_末尾写原因() {
        let got = |output: &str, cut| StepOutput {
            output: output.into(),
            cut,
        };
        let whole = step_text(&step(true, "退出码 1"), got("3 failed\n\n", 0));
        assert_eq!(whole.command, "$ npm test");
        assert_eq!(
            (whole.text.as_str(), whole.end.as_str()),
            ("3 failed", "退出码 1")
        );
        // 头上没存下的：命令也不写，像是紧接着它的
        let long = step_text(&step(true, "退出码 1"), got("3 failed", 3 << 20));
        assert_eq!(long.cut, "输出过长，前 3 MB 未保存");
        assert_eq!(long.command, "");
        // 插件的步骤，原因已经在输出里
        let said = step_text(&step(false, "没有改动"), got("检查改动…\n没有改动\n", 0));
        assert_eq!((said.command.as_str(), said.end.as_str()), ("", ""));
    }

    #[test]
    fn 任务用着的插件没有了_写是哪几样() {
        let task: Task = serde_json::from_value(json!({
            "id": "t1",
            "name": "检查官网",
            "prompt": "",
            "repo": "",
            "job": { "job": "http-check/get" },
            "after": [
                { "step": "kuai/command", "values": { "command": "git status" } },
                { "step": "git-publish/publish" },
            ],
            "preset": { "id": "", "name": "", "icon": "", "command": "" },
            "launch": { "command": "", "prompt": "arg" },
            "schedule": { "kind": "manual" },
        }))
        .unwrap();
        let found = gone(&Kit::with(Vec::new()), &task);
        let wanted = [("job", "http-check/get"), ("step", "git-publish/publish")];
        assert_eq!(found, wanted.map(|(kind, key)| (kind, key.to_string())));
    }
}
