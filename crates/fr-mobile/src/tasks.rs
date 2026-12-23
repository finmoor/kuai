//! 定时任务：查看、启用、立即运行，看运行的回答、继续对话（原型第六版）。任务和运行的视图是共用的
//! （[`fr_front::tasks`]，和网页端同一套）；这里是手机要调主机的那几件事。

use std::sync::Arc;

use fr_core::tasks::{Run, TaskOp};
use fr_front::board::Board;
pub use fr_front::tasks::*;

use crate::app::{Core, CoreError};
use crate::chat::{ChatHandle, ChatListener};
use crate::ssh::runtime;
use crate::term::{Shared, TermHandle, TermListener};

/// 一次运行的画面、对话在各处的编号：它加运行的编号
pub(crate) const RUN: &str = "run/";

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
