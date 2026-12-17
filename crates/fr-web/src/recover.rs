//! 「找回提交」（同电脑版 fr-git 的 `repo/recover.rs`）：一步步的操作由 [`fr_core::recover`] 合成，这里按网页
//! 读的顺序分几步交回去，最后写成列表要的样子。

use std::collections::{HashMap, HashSet};

use fr_core::recover::{Op, Source, Step};
use serde::{Deserialize, Serialize};

/// 时间在说明句子里的位置：网页按自己的写法换上（核心里没有时区）。
pub const TIME: &str = "\u{2}";

/// 网页记的在网页上删掉的分支。
#[derive(Debug, Clone, Deserialize)]
pub struct Deleted {
    pub name: String,
    pub id: String,
    pub at: i64,
}

#[derive(Debug, Default)]
pub struct Recover {
    steps: Vec<Step>,
    loose: Vec<Step>,
}

/// 列表里的一行。
#[derive(Debug, Serialize)]
pub struct Row {
    /// 重读以后认回原来那一行：提交、时间、操作
    pub key: String,
    pub at: i64,
    pub op: Op,
    pub op_label: &'static str,
    /// 颜色：ok、warn、bad、info、mute
    pub tone: &'static str,
    /// 内容一栏：加粗的那段在 `\u{1}` 处
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bold: Option<String>,
    /// 选中时横幅上的话：时间在 `\u{2}` 处
    pub explain: String,
    pub off: bool,
    pub gone: bool,
    pub from: Source,
    pub id: String,
    /// 要找回的提交和它的说明
    pub target: String,
    pub target_subject: String,
    pub default_name: String,
    pub action: &'static str,
    /// 零散的提交
    pub loose: bool,
    /// 搜索用：小写的说明、那句话、分支，和提交号
    pub find: String,
}

fn tone(op: Op) -> &'static str {
    match op {
        Op::Commit | Op::NewBranch => "ok",
        Op::Amend | Op::Rebase | Op::CherryPick | Op::Revert | Op::Loose | Op::Stash => "warn",
        Op::Reset | Op::Deleted => "bad",
        Op::Merge | Op::Pull | Op::Fetch => "info",
        Op::Checkout | Op::Rename | Op::Other => "mute",
    }
}

fn row(step: &Step, loose: bool) -> Row {
    let (text, bold) = step.content();
    let find = [
        step.id.as_str(),
        step.old.as_ref().map_or("", |(id, _)| id.as_str()),
        step.subject.as_str(),
        step.message.as_str(),
        step.branch.as_deref().unwrap_or_default(),
    ]
    .join("\n")
    .to_lowercase();
    Row {
        key: format!("{}:{}:{:?}", step.id, step.at, step.op),
        at: step.at,
        op: step.op,
        op_label: step.op.label(),
        tone: tone(step.op),
        text,
        bold,
        explain: step.explain(TIME),
        off: step.off,
        gone: step.gone,
        from: step.from,
        id: step.id.clone(),
        target: step.target().to_string(),
        target_subject: step.target_subject().to_string(),
        default_name: step.default_name(),
        action: step.action_label(),
        loose,
        find,
    }
}

impl Recover {
    /// `raws`：`repo.reflog` 的 `items`；`deleted`：网页记的删掉的分支（已过期的调用方先去掉）。
    pub fn new(raws: Vec<fr_core::repo::ReflogEntry>, deleted: Vec<Deleted>) -> Recover {
        let mut steps = fr_core::recover::merge(raws);
        steps.extend(
            (deleted.iter()).map(|one| fr_core::recover::deleted_step(&one.name, &one.id, one.at)),
        );
        steps.sort_by_key(|step| std::cmp::Reverse(step.at));
        Recover {
            steps,
            loose: Vec::new(),
        }
    }

    /// 删掉的分支指着的提交：读它们的说明（`repo.commit.get`，跳过不在的）。
    pub fn deleted_ids(&self) -> Vec<String> {
        (self.steps.iter())
            .filter(|step| step.op == Op::Deleted)
            .map(|step| step.id.clone())
            .collect()
    }

    /// 要问哪些不在任何分支上（`repo.commit.unreachable`）：每一步的提交和动之前的位置，已被清理的不问。
    pub fn ask_ids(&self, missing: &HashSet<String>) -> Vec<String> {
        let mut ids: Vec<&str> = Vec::new();
        for step in &self.steps {
            if !missing.contains(&step.id) {
                ids.push(&step.id);
            }
            if let Some((old, _)) = &step.old {
                ids.push(old);
            }
        }
        ids.sort_unstable();
        ids.dedup();
        ids.into_iter().map(str::to_string).collect()
    }

    /// 补上删掉的分支的说明、哪些已被清理、哪些不在分支上、来自哪（`spans` 是网页执行的命令的开始、结束，
    /// `since` 是网页开始记的时候，都是 Unix 秒），去掉不列的。
    pub fn finish(
        &mut self,
        subjects: HashMap<String, String>,
        missing: HashSet<String>,
        off: HashSet<String>,
        since: i64,
        spans: &[(i64, i64)],
    ) {
        for step in &mut self.steps {
            step.gone = step.op == Op::Deleted && missing.contains(&step.id);
            if step.op == Op::Deleted
                && let Some(subject) = subjects.get(&step.id)
            {
                step.subject = subject.clone();
            }
            step.off = off.contains(step.target());
            step.from = fr_core::recover::source(step, since, spans);
        }
        self.steps.retain(fr_core::recover::shown);
    }

    /// 零散的提交（`repo.dangling` 的 `items`）。
    pub fn set_loose(&mut self, rows: Vec<fr_core::repo::CommitRow>) {
        self.loose = fr_core::recover::to_loose_steps(rows);
    }

    pub fn rows(&self) -> Vec<Row> {
        let steps = self.steps.iter().map(|step| row(step, false));
        steps
            .chain(self.loose.iter().map(|step| row(step, true)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(reference: &str, time: i64, id: &str, action: &str) -> fr_core::repo::ReflogEntry {
        fr_core::repo::ReflogEntry {
            reference: reference.into(),
            time,
            id: id.into(),
            action: action.into(),
            subject: format!("subject of {id}"),
        }
    }

    #[test]
    fn 合成_补上删掉的分支_算出不在分支上() {
        let raws = vec![
            raw("HEAD", 300, "c3c3c3c", "reset: moving to HEAD~1"),
            raw("feature", 300, "c3c3c3c", "reset: moving to HEAD~1"),
            raw("HEAD", 200, "c2c2c2c", "commit: two"),
            raw("feature", 200, "c2c2c2c", "commit: two"),
        ];
        let deleted = vec![Deleted {
            name: "old".into(),
            id: "d1d1d1d".into(),
            at: 250,
        }];
        let mut recover = Recover::new(raws, deleted);
        assert_eq!(recover.deleted_ids(), ["d1d1d1d"]);
        let missing = HashSet::new();
        let ids = recover.ask_ids(&missing);
        assert!(ids.contains(&"c2c2c2c".to_string()) && ids.contains(&"d1d1d1d".to_string()));
        let subjects = HashMap::from([("d1d1d1d".to_string(), "lost".to_string())]);
        let off = HashSet::from(["c2c2c2c".to_string()]);
        recover.finish(subjects, missing, off, 0, &[(299, 301)]);
        let rows = recover.rows();
        assert_eq!(rows.len(), 3);
        // 重置：要找回的是重置前的 c2，它不在分支上，按钮写「从重置前的位置新建分支…」
        assert_eq!(rows[0].target, "c2c2c2c");
        assert!(rows[0].off);
        assert_eq!(rows[0].tone, "bad");
        assert_eq!(rows[0].default_name, "feature-before-reset");
        assert!(matches!(rows[0].from, Source::Kuai));
        assert!(rows[0].explain.contains(TIME));
        // 删掉的分支补上了说明
        assert_eq!(rows[1].target_subject, "lost");
        assert_eq!(rows[1].default_name, "old");
        assert!(matches!(rows[2].from, Source::Terminal));
    }
}
