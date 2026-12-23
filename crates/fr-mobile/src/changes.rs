//! 查看改动（只读）：会话所在仓库的工作区改动，和电脑版 Git 页「本地修改」读的是同一份。提交、推送
//! 不在手机上做（原型第二版定的）。

use std::time::Duration;

use fr_channel::Channel;
use fr_core::i18n::tr;
use fr_core::patch::LineKind;
use fr_core::repo::{DiffAsk, End};
use fr_core::status::{Entry, Kind};
use futures::StreamExt as _;

use crate::app::{Core, CoreError};
use crate::chat::{DiffKind, DiffLine, hunk_line};
use crate::ssh::runtime;

/// 等仓库的第一份快照最多这么久
const READ_WAIT: Duration = Duration::from_secs(30);
/// 一个文件的对比最多给这么多行（手机上看不过来，也省流量）
const MAX_LINES: usize = 4000;
/// 补丁最多取这么大
const MAX_BYTES: u64 = 4 << 20;

/// 一个仓库的改动。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ChangesView {
    /// 仓库根
    pub root: String,
    /// 当前分支；分离的 HEAD 写提交号的前 7 位，还没有提交的是空的
    pub branch: String,
    /// 有几个提交没推送
    pub ahead: u32,
    pub files: Vec<ChangedView>,
    /// 改动的文件太多，只列了前面的
    pub truncated: bool,
}

/// 一个有改动的文件（未提交的，暂存的和没暂存的合在一起，和 HEAD 比）。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ChangedView {
    /// 从仓库根算起
    pub path: String,
    /// 主机上的完整路径
    pub full: String,
    /// 改名前的路径
    pub old_path: Option<String>,
    pub kind: ChangeKind,
    /// 增删的行数；二进制的、未跟踪的不知道
    pub added: Option<u32>,
    pub removed: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ChangeKind {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Conflicted,
}

/// 一个文件的对比。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FileDiff {
    pub lines: Vec<DiffLine>,
    /// 二进制文件，没有逐行的对比
    pub binary: bool,
    /// 太长，只给了前面的
    pub truncated: bool,
}

/// 和 HEAD 比算哪种改动：暂存时新加、改名的照暂存区的算，别的看工作区那边（没有再看暂存区）。
fn kind_of(entry: &Entry) -> ChangeKind {
    let kind = match (entry.staged, entry.unstaged) {
        (_, Some(Kind::Untracked)) => Kind::Untracked,
        (_, Some(Kind::Conflicted)) | (Some(Kind::Conflicted), _) => Kind::Conflicted,
        (Some(Kind::Added), Some(Kind::Deleted)) => Kind::Deleted,
        (Some(staged @ (Kind::Added | Kind::Renamed | Kind::Copied)), _) => staged,
        (staged, unstaged) => unstaged.or(staged).unwrap_or(Kind::Modified),
    };
    match kind {
        Kind::Added | Kind::Copied => ChangeKind::Added,
        Kind::Deleted => ChangeKind::Deleted,
        Kind::Renamed => ChangeKind::Renamed,
        Kind::Untracked => ChangeKind::Untracked,
        Kind::Conflicted => ChangeKind::Conflicted,
        Kind::Modified | Kind::TypeChanged => ChangeKind::Modified,
    }
}

/// 补丁的原文拆成行：各段前面一行 `@@` 段头，每行带行号。
pub(crate) fn lines_of(patch: &[u8]) -> FileDiff {
    let files = fr_core::patch::parse(patch);
    let binary = files.iter().any(|file| file.is_binary());
    let mut lines = Vec::new();
    let mut truncated = false;
    let hunks = files.iter().flat_map(|file| &file.hunks);
    'hunks: for (index, hunk) in hunks.enumerate() {
        let head = hunk_line(
            (hunk.old_start, hunk.old_count),
            (hunk.new_start, hunk.new_count),
            &hunk.section,
            index == 0,
        );
        let body = hunk.lines.iter().map(|line| {
            let (kind, no) = match line.kind {
                LineKind::Added => (DiffKind::Add, line.new_no),
                LineKind::Removed => (DiffKind::Remove, line.old_no),
                LineKind::Context => (DiffKind::Context, line.new_no),
            };
            DiffLine {
                kind,
                text: String::from_utf8_lossy(&line.content)
                    .trim_end_matches('\r')
                    .to_string(),
                no: no.unwrap_or(0),
                old: line.old_no.unwrap_or(0),
                new: line.new_no.unwrap_or(0),
            }
        });
        for line in head.into_iter().chain(body) {
            if lines.len() >= MAX_LINES {
                truncated = true;
                break 'hunks;
            }
            lines.push(line);
        }
    }
    FileDiff {
        lines,
        binary,
        truncated,
    }
}

#[uniffi::export]
impl Core {
    /// 目录 `dir` 所在仓库的工作区改动（会话的「查看改动」）。
    pub fn repo_changes(&self, host: String, dir: String) -> Result<ChangesView, CoreError> {
        let channel = Channel::Remote(self.live(&host)?);
        let snapshot = runtime().block_on(async {
            let mut stream = channel.repo_watch(&dir, false);
            match tokio::time::timeout(READ_WAIT, stream.next()).await {
                Ok(Some(snapshot)) => snapshot,
                Ok(None) => Err(anyhow::anyhow!(tr("主机连接已断开"))),
                Err(_) => Err(anyhow::anyhow!(tr("主机响应超时"))),
            }
        })?;
        let located = runtime().block_on(channel.repo_locate(&dir));
        let root = located.ok().and_then(|found| found.root);
        let root = root.unwrap_or_else(|| dir.clone());
        let head = &snapshot.head;
        // 增删的行数：和 HEAD 比（暂存的、没暂存的一起）；还没有提交的仓库不算
        let counts = match head.head.is_some() {
            true => {
                let mut ask = DiffAsk::new(dir.clone(), End::Worktree);
                ask.from = Some(End::Commit("HEAD".into()));
                runtime()
                    .block_on(channel.repo_diff_files(&ask))
                    .unwrap_or_default()
            }
            false => Vec::new(),
        };
        let files = snapshot
            .status
            .entries
            .iter()
            .map(|entry| {
                let kind = kind_of(entry);
                let count = counts.iter().find(|file| file.path == entry.path);
                ChangedView {
                    path: entry.path.clone(),
                    full: crate::files::full_of(&root, &entry.path),
                    old_path: entry.orig_path.clone(),
                    kind,
                    added: count.and_then(|file| file.added),
                    removed: count.and_then(|file| file.removed),
                }
            })
            .collect();
        let branch = match (&head.branch, &head.head) {
            (Some(branch), _) => branch.clone(),
            (None, Some(commit)) => commit.chars().take(7).collect(),
            (None, None) => String::new(),
        };
        Ok(ChangesView {
            root,
            branch,
            ahead: head.ahead,
            files,
            truncated: head.files_truncated,
        })
    }

    /// 一个文件的对比：和 HEAD 比；未跟踪的从空比。改名的带上原路径（`old_path`）才看得到前后。
    pub fn file_diff(
        &self,
        host: String,
        dir: String,
        path: String,
        old_path: Option<String>,
        untracked: bool,
    ) -> Result<FileDiff, CoreError> {
        let channel = Channel::Remote(self.live(&host)?);
        let mut ask = DiffAsk::new(dir, End::Worktree);
        ask.from = Some(match untracked {
            true => End::Empty,
            false => End::Commit("HEAD".into()),
        });
        ask.paths = std::iter::once(path).chain(old_path).collect();
        ask.max_bytes = Some(MAX_BYTES);
        let (result, patch) = runtime().block_on(channel.repo_diff(&ask))?;
        let mut diff = lines_of(&patch);
        diff.truncated |= result.truncated;
        Ok(diff)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(staged: Option<Kind>, unstaged: Option<Kind>) -> Entry {
        Entry {
            path: "a.txt".into(),
            orig_path: None,
            staged,
            unstaged,
            submodule: false,
            index: None,
        }
    }

    #[test]
    fn kinds_against_head() {
        assert_eq!(
            kind_of(&entry(None, Some(Kind::Untracked))),
            ChangeKind::Untracked
        );
        assert_eq!(
            kind_of(&entry(Some(Kind::Added), Some(Kind::Modified))),
            ChangeKind::Added
        );
        assert_eq!(
            kind_of(&entry(Some(Kind::Added), Some(Kind::Deleted))),
            ChangeKind::Deleted
        );
        assert_eq!(
            kind_of(&entry(Some(Kind::Renamed), None)),
            ChangeKind::Renamed
        );
        assert_eq!(
            kind_of(&entry(Some(Kind::Modified), Some(Kind::Deleted))),
            ChangeKind::Deleted
        );
        assert_eq!(
            kind_of(&entry(None, Some(Kind::Modified))),
            ChangeKind::Modified
        );
        assert_eq!(
            kind_of(&entry(None, Some(Kind::Conflicted))),
            ChangeKind::Conflicted
        );
    }

    #[test]
    fn patch_into_lines() {
        let patch = b"diff --git a/a.txt b/a.txt\nindex 1..2 100644\n--- a/a.txt\n+++ b/a.txt\n@@ -1,2 +1,2 @@\n one\n-two\n+TWO\n\\ No newline at end of file\n@@ -9 +9 @@ fn x\n-old\r\n+new\r\n";
        let diff = lines_of(patch);
        let got: Vec<(DiffKind, &str, u32)> = diff
            .lines
            .iter()
            .map(|l| (l.kind, l.text.as_str(), l.no))
            .collect();
        assert_eq!(
            got,
            [
                (DiffKind::Hunk, "@@ -1,2 +1,2 @@", 0),
                (DiffKind::Context, "one", 1),
                (DiffKind::Remove, "two", 2),
                (DiffKind::Add, "TWO", 2),
                (DiffKind::Hunk, "@@ -9,1 +9,1 @@ fn x", 0),
                (DiffKind::Remove, "old", 9),
                (DiffKind::Add, "new", 9),
            ]
        );
        assert!(!diff.binary && !diff.truncated);
        let binary =
            lines_of(b"diff --git a/x.png b/x.png\nBinary files a/x.png and b/x.png differ\n");
        assert!(binary.binary && binary.lines.is_empty());
    }
}
