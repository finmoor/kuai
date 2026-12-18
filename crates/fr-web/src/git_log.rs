//! 提交列表（`repo.log` 的一页）：每行的引用拆成标签，按当前分支、HEAD、本地分支、标签、远程分支排
//! （同电脑版 `history.rs` 的 `ref_labels`）。图的线段原样给界面画。

use fr_core::repo::{GraphRow, LogPage, LogRow};
use serde::Serialize;
use wasm_bindgen::prelude::*;

use crate::git::RepoState;

/// 一个标签里的字最宽这么宽，再长用省略号（同电脑版 `history.rs`）
const BADGE_TEXT_MAX: f32 = 170.;
/// 标签之间的间隔
const BADGE_GAP: f32 = 4.;
/// 「+N」那个标签占的宽度
const BADGE_MORE: f32 = 28.;

/// 估一个标签的宽度：汉字一个算 12，大写字母 8，其余 6；加左右内边距和边框。
fn badge_width(name: &str) -> f32 {
    let text: f32 = (name.chars())
        .map(|c| match c {
            c if !c.is_ascii() => 12.,
            c if c.is_ascii_uppercase() => 8.,
            _ => 6.,
        })
        .sum();
    text.min(BADGE_TEXT_MAX) + 10.
}

/// 提交图「说明」一栏宽 `subject_width` 时，一行的标签放得下前几个（同电脑版 `badge_budget`、
/// `badges_that_fit`）：说明至少留 200，栏窄时至少留四成半；至少放一个，有放不下的先给「+N」留位置。
#[wasm_bindgen]
pub fn ref_badges_fit(names: Vec<String>, subject_width: f32) -> u32 {
    let budget = (subject_width - 200.).max(subject_width * 0.55);
    let widths: Vec<f32> = names.iter().map(|name| badge_width(name)).collect();
    let total: f32 = widths.iter().map(|w| w + BADGE_GAP).sum();
    if total <= budget {
        return widths.len() as u32;
    }
    let mut used = BADGE_MORE + BADGE_GAP;
    let mut count = 0;
    for width in widths {
        if count > 0 && used + width + BADGE_GAP > budget {
            break;
        }
        used += width + BADGE_GAP;
        count += 1;
    }
    count
}

/// 头像（同电脑版 `ui::avatar`）：颜色是六种里的第几种、圆里写的字。回 JSON `[slot, text]`。
#[wasm_bindgen]
pub fn avatar_of(name: &str) -> String {
    serde_json::json!([
        fr_core::chip::name_slot(name, 6),
        fr_core::chip::initial(name)
    ])
    .to_string()
}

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
    // 「HEAD」和当前分支都留着（同电脑版）：放不下时按先后收起，界面上两个都放得下时 HEAD 在前
    let refs = ref_labels(&row.refs, is_remote);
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
        assert_eq!(names, ["main", "HEAD", "origin/main", "origin/HEAD"]);
        // 分离的 HEAD 照写
        let detached = LogRow {
            refs: "HEAD, tag: v1".into(),
            ..Default::default()
        };
        let view = row_view(detached, &|_| false);
        assert_eq!(view.refs[0].kind, RefKind::Head);
    }

    #[test]
    fn 标签放得下几个() {
        let names = |list: &[&str]| list.iter().map(|one| one.to_string()).collect::<Vec<_>>();
        // 都放得下
        assert_eq!(ref_badges_fit(names(&["main", "HEAD"]), 600.), 2);
        // 再窄也放一个
        assert_eq!(
            ref_badges_fit(names(&["a-very-long-branch-name", "other"]), 20.),
            1
        );
        assert_eq!(ref_badges_fit(Vec::new(), 600.), 0);
        assert_eq!(avatar_of("alice"), avatar_of(" Alice"));
    }
}
