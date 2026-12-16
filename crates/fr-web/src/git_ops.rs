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

/// 常见的失败原因写成一句说明（说原因和下一步）；认不出是 None。
pub fn explain(detail: &str) -> Option<&'static str> {
    let text = detail.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
    if has(&[
        "hook declined",
        "protected branch",
        "gh006",
        "[remote rejected]",
    ]) {
        Some(tr("远程拒绝推送。请查看输出中的 remote: 行。"))
    } else if has(&["not possible to fast-forward", "can't be fast-forwarded"]) {
        Some(tr("双方都有新提交，无法快进。请选择其他合并方式。"))
    } else if has(&["non-fast-forward", "fetch first", "stale info"]) {
        Some(tr("推送被拒绝：本地缺少远程提交。请先拉取。"))
    } else if has(&["unable to read askpass response"]) {
        Some(tr("未输入登录信息，操作未执行。"))
    } else if has(&[
        "authentication failed",
        "permission denied",
        "could not read username",
        "could not read password",
        "terminal prompts disabled",
    ]) {
        Some(tr("认证失败。请检查用户名、密码或密钥。"))
    } else if has(&[
        "could not resolve host",
        "connection timed out",
        "connection refused",
        "network is unreachable",
        "unable to access",
        "connection reset",
    ]) {
        Some(tr("无法连接远程仓库。请检查网络、代理和远程地址。"))
    } else if has(&[
        "would be overwritten",
        "please commit your changes or stash them",
    ]) {
        Some(tr("本地改动将被覆盖，操作未执行。请先提交或贮藏改动。"))
    } else if has(&["index.lock", "another git process"]) {
        Some(tr(
            "仓库已锁定。请稍后重试；若仍锁定，请确认无 git 进程使用此仓库后再删除 .git/index.lock。",
        ))
    } else if has(&["not fully merged"]) {
        Some(tr("此分支有未合并的提交。"))
    } else if has(&["no upstream", "has no upstream branch"]) {
        Some(tr("未设置上游，推送后将自动设置。"))
    } else if has(&["unmerged files", "unresolved conflict", "fix conflicts"]) {
        Some(tr("尚有冲突。请在「本地修改」中解决后重试。"))
    } else if has(&["not concluded your merge", "merge_head exists"]) {
        Some(tr("合并尚未提交。请点击「提交合并」或「中止」。"))
    } else if has(&["nothing to commit", "no changes added to commit"]) {
        Some(tr("没有可提交的改动。"))
    } else if has(&["already exists"]) {
        Some(tr("名称已占用。"))
    } else if has(&[
        "not a valid",
        "invalid refspec",
        "is not a valid branch name",
    ]) {
        Some(tr(
            "名称无效：不能包含空格、~ ^ : ? * [ 或连续的两个点，也不能以 / 或 . 结尾。",
        ))
    } else {
        None
    }
}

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
        assert!(end.ok && !end.changed);
        assert_eq!(end.data.unwrap()["id"], "abc");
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
