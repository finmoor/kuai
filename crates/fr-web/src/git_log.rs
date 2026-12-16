//! 提交列表（`repo.log` 的一页）：每行的引用拆成标签，按当前分支、HEAD、本地分支、标签、远程分支排
//! （同电脑版 `history.rs` 的 `ref_labels`）。图的线段原样给界面画。

use fr_core::repo::{GraphRow, LogPage, LogRow};
use serde::Serialize;

use crate::git::RepoState;

/// 引用的种类，也是放不下时留谁的先后：当前分支的名字比「HEAD」两个字有用，排最前。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RefKind {
    Current,
    Head,
    Local,
    Tag,
    Remote,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RefLabel {
    pub name: String,
    pub kind: RefKind,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LogRowView {
    pub id: String,
    /// 提交号的前 7 位
    pub short: String,
    pub parents: Vec<String>,
    pub author: String,
    /// 作者时间，Unix 秒
    pub time: i64,
    pub subject: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub stash: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<RefLabel>,
    pub graph: GraphRow,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LogPageView {
    pub snapshot: String,
    pub rows: Vec<LogRowView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    pub lanes: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<u32>,
}

/// 拆 `git log` 的 `%D`。本地分支和它的远程分支常常在同一个提交上，放不下时先收起远程的那个。
pub fn ref_labels(refs: &str, is_remote: &dyn Fn(&str) -> bool) -> Vec<RefLabel> {
    if refs.is_empty() {
        return Vec::new();
    }
    let mut labels = Vec::new();
    for item in refs.split(", ") {
        let (name, kind) = if let Some(branch) = item.strip_prefix("HEAD -> ") {
            labels.push(RefLabel {
                name: "HEAD".into(),
                kind: RefKind::Head,
            });
            (branch, RefKind::Current)
        } else if item == "HEAD" {
            (item, RefKind::Head)
        } else if let Some(tag) = item.strip_prefix("tag: ") {
            (tag, RefKind::Tag)
        } else if is_remote(item) {
            (item, RefKind::Remote)
        } else {
            (item, RefKind::Local)
        };
        labels.push(RefLabel {
            name: name.to_string(),
            kind,
        });
    }
    labels.sort_by_key(|label| label.kind);
    labels
}

fn row_view(row: LogRow, is_remote: &dyn Fn(&str) -> bool) -> LogRowView {
    let mut refs = ref_labels(&row.refs, is_remote);
    // 当前分支的名字在，就不再单写「HEAD」；`origin/HEAD` 这种指向默认分支的不列
    if refs.iter().any(|label| label.kind == RefKind::Current) {
        refs.retain(|label| label.kind != RefKind::Head);
    }
    refs.retain(|label| !(label.kind == RefKind::Remote && label.name.ends_with("/HEAD")));
    LogRowView {
        short: row.id.chars().take(7).collect(),
        id: row.id,
        parents: row.parents,
        author: row.author,
        time: row.time,
        // 贮藏去掉 git 加的前缀，同侧栏
        subject: match row.stash {
            true => crate::git::stash_title(&row.subject),
            false => row.subject,
        },
        stash: row.stash,
        refs,
        graph: row.graph,
    }
}

impl RepoState {
    /// `repo.log` 回的一页排成行。
    pub fn log_page(&self, page: LogPage) -> LogPageView {
        let remotes: std::collections::HashSet<&str> = (self.snapshot().refs.remotes.iter())
            .map(|branch| branch.name.as_str())
            .collect();
        let names: Vec<&str> = (self.snapshot().remotes.iter())
            .map(|(name, _)| name.as_str())
            .collect();
        // 远程分支：列表里有的；`origin/HEAD` 不在列表里，按远程名认
        let is_remote = |name: &str| {
            remotes.contains(name)
                || (names.iter()).any(|remote| {
                    name.strip_prefix(remote)
                        .is_some_and(|rest| rest.starts_with('/'))
                })
        };
        LogPageView {
            snapshot: page.snapshot,
            rows: (page.items.into_iter())
                .map(|row| row_view(row, &is_remote))
                .collect(),
            next_cursor: page.next_cursor,
            lanes: page.lanes,
            total: page.total,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 引用拆成标签() {
        let names = |refs: &str| -> Vec<(String, RefKind)> {
            ref_labels(refs, &|name| name.starts_with("origin/"))
                .into_iter()
                .map(|label| (label.name, label.kind))
                .collect()
        };
        assert_eq!(
            names("HEAD -> main, tag: v1, origin/main, origin/HEAD, feat"),
            [
                ("main".to_string(), RefKind::Current),
                ("HEAD".to_string(), RefKind::Head),
                ("feat".to_string(), RefKind::Local),
                ("v1".to_string(), RefKind::Tag),
                ("origin/main".to_string(), RefKind::Remote),
                ("origin/HEAD".to_string(), RefKind::Remote),
            ]
        );
        assert_eq!(names("HEAD"), [("HEAD".to_string(), RefKind::Head)]);
        assert!(names("").is_empty());
    }

    #[test]
    fn 一行里不重复写头() {
        let row = LogRow {
            id: "9f3c2a1e0b5d".into(),
            refs: "HEAD -> main, origin/main, origin/HEAD".into(),
            subject: "s".into(),
            ..Default::default()
        };
        let view = row_view(row, &|name| name.starts_with("origin/"));
        assert_eq!(view.short, "9f3c2a1");
        let names: Vec<&str> = view.refs.iter().map(|label| label.name.as_str()).collect();
        assert_eq!(names, ["main", "origin/main"]);
        // 分离的 HEAD 照写
        let detached = LogRow {
            refs: "HEAD, tag: v1".into(),
            ..Default::default()
        };
        let view = row_view(detached, &|_| false);
        assert_eq!(view.refs[0].kind, RefKind::Head);
    }
}
