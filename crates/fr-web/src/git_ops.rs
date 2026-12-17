//! 写操作的结果（kuaid 记在操作那一项上的）换成界面要说的：成了没有、没成的原因和下一步。
//! 认得出的原因写成一句说明，同电脑版（`fr-git` 的 `ops.rs`：`explain`、`write_end`）。

use fr_core::i18n::tr;
use fr_core::operation::{OpItem, OpStep, Operation};
use fr_core::state::InProgress;
use serde::Serialize;
use serde_json::Value;

/// 一次写的结局。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct OpEnd {
    pub ok: bool,
    /// 成了：各写操作自己的结果；没成时 kuaid 照样给的（做了一半时已改文件的撤销记录）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    /// 没成：标题（「推送失败」）
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// 没成：一句说明（认得出的原因和下一步）
    #[serde(skip_serializing_if = "String::is_empty")]
    pub hint: String,
    /// 没成：git 的原话
    #[serde(skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// 写前核对没对上：什么都没做
    pub changed: bool,
    pub cancelled: bool,
    /// 和主机的连接断了：做没做完不知道
    pub broken: bool,
    /// 推送取消、断开时远程可能已经收到
    pub push_unknown: bool,
    /// 停在一半的操作（合并、变基遇到冲突）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopped: Option<InProgress>,
    /// git 的自动贮藏没能放回工作区
    pub kept_autostash: bool,
    /// 写完变基停在一半：做成了是按清单停下（停下修改、拆分），没成是清单里的一步没通过（改说明被钩子
    /// 拒绝）。横幅里写着接下来做什么
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
}

/// 操作的最后一份（没拿到是 None：连接断了）算成结局。`label`：这次做的事（「推送」）；`push`：是推送。
pub fn op_end(label: &str, last: Option<Operation>, push: bool) -> OpEnd {
    let mut end = OpEnd::default();
    let item = last.and_then(|op| op.items.into_iter().next());
    let item: OpItem = match item {
        Some(item) if item.state.finished() => item,
        _ => {
            end.broken = true;
            end.push_unknown = push;
            end.title = fr_core::tf!("{label}失败", label);
            end.hint = match push {
                true => tr("连接中断，提交可能已推送。重连后请先获取并核对远程分支。").into(),
                false => tr("连接中断").into(),
            };
            return end;
        }
    };
    end.stopped = item.in_progress;
    end.kept_autostash = item.kept_autostash;
    match item.outcome.as_deref() {
        Some("done") => {
            end.ok = true;
            end.paused = item.rebase.is_some();
            end.data = item.data;
        }
        Some("changed") => {
            end.changed = true;
            end.hint = match item.message {
                Some(text) if !text.is_empty() => text,
                _ => tr("仓库在确认期间有变化，未执行。").into(),
            };
        }
        Some("cancelled") => {
            end.cancelled = true;
            // 推送取消时正在推的那一步远程可能已经收了
            end.push_unknown = push && item.steps.iter().any(|step| step.net);
            if end.push_unknown {
                end.hint = tr("已取消，提交可能已推送。请先获取并核对远程分支。").into();
            }
        }
        _ => {
            end.data = item.data.clone();
            end.paused = item.rebase.is_some();
            let failed = (item.steps.last()).filter(|step| step.done && step.code != Some(0));
            let detail = match (item.message.clone(), failed) {
                (Some(text), _) => text,
                (None, Some(step)) => step_text(step),
                (None, None) => item.stderr.clone().unwrap_or_default(),
            };
            end.title = fr_core::tf!("{label}失败", label);
            end.hint = match explain(&detail) {
                Some(hint) => hint.to_string(),
                // kuaid 自己说的原因就是说明，不再当成 git 的原文重复一遍
                None if item.message.is_some() => String::new(),
                None => tr("git 返回的错误信息如下。").into(),
            };
            end.detail = detail;
        }
    }
    end
}

/// 没成的一步给人看的报错：两路都有输出的按到达先后，不然标准错误加标准输出。
fn step_text(step: &OpStep) -> String {
    let said = (step.said.as_deref())
        .map(|said| strip_progress(said.trim()))
        .filter(|text| !text.trim().is_empty());
    said.unwrap_or_else(|| {
        let mut text = step.stderr.trim().to_string();
        if !step.stdout.trim().is_empty() {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(step.stdout.trim());
        }
        strip_progress(&text)
    })
}

/// 进度是用回车在同一行上刷的：每一行只留最后一次写的。
fn strip_progress(text: &str) -> String {
    text.lines()
        .map(|line| {
            line.rsplit('\r')
                .find(|part| !part.is_empty())
                .unwrap_or("")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub use fr_core::git_hint::explain;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn op(item: Value) -> Option<Operation> {
        serde_json::from_value(
            json!({"id": "o1", "kind": "repo.push", "done": true, "items": [item]}),
        )
        .ok()
    }

    #[test]
    fn 成了带回结果() {
        let end = op_end(
            "提交",
            op(json!({"target": "/r", "state": "done", "outcome": "done", "data": {"id": "abc"}})),
            false,
        );
        assert!(end.ok && !end.changed && !end.paused);
        assert_eq!(end.data.unwrap()["id"], "abc");
        // 整理按清单停下：做成了，变基还在
        let paused = op_end(
            "整理提交",
            op(
                json!({"target": "/r", "state": "done", "outcome": "done", "rebase": {
                    "amend": "c2", "stopped": "c2", "head": "c2", "split": ["c2"], "moved": [], "curating": true,
                }}),
            ),
            false,
        );
        assert!(paused.ok && paused.paused);
    }

    #[test]
    fn 没成写原因() {
        let end = op_end(
            "推送",
            op(
                json!({"target": "/r", "state": "failed", "outcome": "failed", "steps": [{
                    "command": "git push", "net": true, "done": true, "code": 1, "ms": 5, "stdout": "",
                    "stderr": "Counting 1/3\rCounting 3/3\n ! [rejected] main -> main (non-fast-forward)",
                }]}),
            ),
            true,
        );
        assert!(!end.ok);
        assert_eq!(end.title, "推送失败");
        assert_eq!(end.hint, "推送被拒绝：本地缺少远程提交。请先拉取。");
        assert!(end.detail.starts_with("Counting 3/3\n"));
        // 认不出的原因：只给原话
        let other = op_end(
            "合并",
            op(
                json!({"target": "/r", "state": "failed", "outcome": "failed", "in_progress": "merge", "steps": [{
                    "command": "git merge x", "done": true, "code": 1, "ms": 5, "stdout": "CONFLICT (content)", "stderr": "",
                }]}),
            ),
            false,
        );
        assert_eq!(other.stopped, Some(InProgress::Merge));
        assert_eq!(other.hint, "git 返回的错误信息如下。");
        assert_eq!(other.detail, "CONFLICT (content)");
    }

    #[test]
    fn 核对没对上和取消() {
        let changed = op_end(
            "提交",
            op(json!({"target": "/r", "state": "failed", "outcome": "changed"})),
            false,
        );
        assert!(changed.changed && !changed.ok);
        assert_eq!(changed.hint, "仓库在确认期间有变化，未执行。");
        let cancelled = op_end(
            "推送",
            op(
                json!({"target": "/r", "state": "cancelled", "outcome": "cancelled", "steps": [{
                    "command": "git push", "net": true, "done": false, "ms": 5, "stdout": "", "stderr": "",
                }]}),
            ),
            true,
        );
        assert!(cancelled.cancelled && cancelled.push_unknown);
        // 连接断了：没有最后一份
        let broken = op_end("推送", None, true);
        assert!(broken.broken && broken.push_unknown && !broken.ok);
    }
}
