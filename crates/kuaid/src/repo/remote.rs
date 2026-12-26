//! 和远程打交道的（`repo.fetch`、`repo.pull`）：几个仓库一起，按操作编号报进度和结果
//! （[`crate::operation`]）。要密码时问发起的那个客户端（`env` 带它的标记）。
//!
//! 拉取只快进：先获取，再数和上游各多几个提交（不靠解析 git 的报错，报错的语言跟着系统变），能快进
//! 才 `merge --ff-only`；分叉了的列出来不动。

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fr_core::compare;
use fr_core::exec::{self, OnStderr};
use fr_core::i18n::tr;
use fr_core::operation::ItemState;
use fr_core::status;

use crate::operation::Op;

/// 一起做的仓库最多这么多个。
pub const PARALLEL: usize = 6;

/// 进度里最后一句：git 用 `\r` 刷新同一行。
fn last_line(text: &str) -> Option<String> {
    (text.split(['\r', '\n']))
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .map(str::to_string)
}

/// 跑一条 git，标准错误里的进度隔一会儿报到第 `item` 项上：（成功没有，标准输出，标准错误）。
/// 取消了的不再开始；`net`（联网的获取）可以中途结束，别的（合并会改工作区、暂存区）做完才停，
/// 和单个仓库的写一样（中途结束会留下锁文件、改了一半的工作区）。
fn run(
    op: &Arc<Op>,
    item: usize,
    root: &Path,
    args: &[&str],
    net: bool,
    env: &[(String, String)],
) -> (bool, Vec<u8>, String) {
    if op.cancelled() {
        return (false, Vec::new(), String::new());
    }
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let on_stderr: OnStderr = {
        let op = op.clone();
        let mut tail = String::new();
        let mut shown: Option<Instant> = None;
        Box::new(move |chunk: &[u8]| {
            tail.push_str(&String::from_utf8_lossy(chunk));
            // 只留最后一段，免得越攒越多
            if tail.len() > 4096 {
                let from = tail.len() - 1024;
                let cut = (from..tail.len()).find(|&at| tail.is_char_boundary(at));
                tail = tail.split_off(cut.unwrap_or(tail.len()));
            }
            if shown.is_none_or(|at| at.elapsed() >= Duration::from_millis(300))
                && let Some(line) = last_line(&tail)
            {
                shown = Some(Instant::now());
                op.update(item, |it| it.progress = Some(line));
            }
        })
    };
    let (running, killer) = match exec::spawn_env(root, &args, None, Some(on_stderr), env) {
        Ok(started) => started,
        Err(err) => return (false, Vec::new(), format!("{err:#}")),
    };
    if net {
        op.running(item, Some(killer));
    }
    let collected = running.collect();
    if net {
        op.running(item, None);
    }
    match collected {
        Ok((out, finished)) => (finished.code == Some(0), out, finished.stderr),
        Err(err) => (false, Vec::new(), format!("{err:#}")),
    }
}

/// 失败、取消的结果。
fn failed(op: &Op, item: usize, stderr: String) {
    match op.cancelled() {
        true => op.finish(
            item,
            ItemState::Cancelled,
            "cancelled",
            tr("已取消").into(),
            None,
        ),
        false => {
            let message = match stderr.trim().is_empty() {
                true => tr("失败").to_string(),
                false => fr_core::git::explain(&stderr),
            };
            op.finish(item, ItemState::Failed, "failed", message, Some(stderr));
        }
    }
}

/// 获取一个仓库的全部远程。
pub fn fetch(op: &Arc<Op>, item: usize, root: &Path, prune: bool, env: &[(String, String)]) {
    let mut args = vec!["fetch", "--all", "--progress"];
    if prune {
        args.push("--prune");
    }
    match run(op, item, root, &args, true, env) {
        (true, _, _) => op.finish(item, ItemState::Done, "fetched", tr("已获取").into(), None),
        (false, _, stderr) => failed(op, item, stderr),
    }
}

/// 拉取一个仓库：只快进。
pub fn pull(op: &Arc<Op>, item: usize, root: &Path, env: &[(String, String)]) {
    let check = [
        "status",
        "--porcelain=v2",
        "-z",
        "--branch",
        "--untracked-files=no",
    ];
    let (ok, out, stderr) = run(op, item, root, &check, false, env);
    if !ok {
        return failed(op, item, stderr);
    }
    let parsed = status::parse(&out);
    if parsed.branch.is_none() {
        let message = tr("不在分支上，未拉取").into();
        return op.finish(item, ItemState::Skipped, "detached", message, None);
    }
    if parsed.upstream.is_none() {
        let message = tr("未设置上游，未拉取").into();
        return op.finish(item, ItemState::Skipped, "no_upstream", message, None);
    }
    // 只取当前分支的远程
    match run(op, item, root, &["fetch", "--progress"], true, env) {
        (true, _, _) => {}
        (false, _, stderr) => return failed(op, item, stderr),
    }
    let count = [
        "rev-list",
        "--left-right",
        "--count",
        "HEAD...@{upstream}",
        "--",
    ];
    let (ok, out, stderr) = run(op, item, root, &count, false, env);
    // 左边只在 HEAD 上（待推送），右边只在上游（待拉取）
    let Some((ahead, behind)) = ok.then(|| compare::parse_count(&out)).flatten() else {
        return failed(op, item, stderr);
    };
    if behind == 0 {
        return op.finish(
            item,
            ItemState::Done,
            "up_to_date",
            tr("已是最新").into(),
            None,
        );
    }
    if ahead > 0 {
        let message = fr_core::tf!(
            "与上游分叉（领先 {ahead}、落后 {behind}），无法快进，未拉取",
            ahead,
            behind
        );
        return op.finish(item, ItemState::Skipped, "diverged", message, None);
    }
    let merge = ["merge", "--ff-only", "--no-edit", "@{upstream}"];
    match run(op, item, root, &merge, false, env) {
        (true, _, _) => {
            let message = fr_core::tf!("已快进 {behind} 个提交", behind);
            op.finish(item, ItemState::Done, "fast_forwarded", message, None)
        }
        (false, _, stderr) => failed(op, item, stderr),
    }
}
