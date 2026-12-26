//! 仓库的其余读：`repo.diff`、`repo.diff.files`、`repo.commit.get`、`repo.compare`、`repo.blame`、
//! `repo.tree.list`、`repo.blob.get`，找回（`repo.reflog`、`repo.dangling`）、`repo.impact`、
//! `repo.files`，提交前后看的（`repo.ident`、`repo.hooks`、`repo.op.message`、`repo.branch.contains`、
//! `repo.staged`），导出补丁（`repo.patch.export`），配置（`repo.config.get`）。跑 git、解析，回结构化的结果；补丁、文件内容这类
//! 原样字节放载荷。

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Result, bail};
use fr_core::i18n::tr;
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::repo::{
    self as r, BlameAsk, BlameResult, BlobAsk, BlobResult, ChangedFile, CommitAsk, CommitRow,
    CompareAsk, CompareResult, ContainsAsk, DiffAsk, DiffResult, End, ExportAsk, FilesAsk,
    HooksAsk, Impact, ImpactAsk, ImpactCommit, PatchSource, ReflogAsk, ReflogEntry, TreeAsk,
};
use fr_core::{blame, compare, diff, exec, show, status};

use super::write::inside;
use super::{git, git_ok};

/// 补丁默认最多给这么多。
const MAX_DIFF: u64 = 16 << 20;
/// 文件内容默认最多给这么多。
const MAX_BLOB: u64 = 64 << 20;
/// 一次最多读这么多个提交的详情。
const MAX_COMMITS: usize = 500;
/// 比较时每边默认列这么多个提交，最多 [`COMPARE_MAX`] 个。
const COMPARE_LIST: usize = 300;
const COMPARE_MAX: usize = 5000;
/// 记录默认读这么多条，最多 [`REFLOG_MAX`] 条。
const REFLOG_LIST: usize = 2000;
const REFLOG_MAX: usize = 20000;
/// 影响预览默认列这么多个提交，最多 [`IMPACT_MAX`] 个。
const IMPACT_LIST: usize = 5;
const IMPACT_MAX: usize = 100;
/// 影响预览数没推送的提交最多数到这么多，再多就不说几个推送过了。
const UNPUSHED_MAX: usize = 1000;
/// 导出补丁一次最多带这么多个未跟踪的文件。
const EXPORT_UNTRACKED: usize = 1000;

fn bad(message: &str) -> anyhow::Error {
    ApiError::new(ErrorCode::BadRequest, message.to_string()).into()
}

/// 用户给的提交写法：不能当成选项（以 `-` 开头），不能有换行、NUL。
pub(super) fn check_rev(rev: &str) -> Result<()> {
    if rev.is_empty() || rev.starts_with('-') || rev.contains(['\n', '\r', '\0']) {
        return Err(bad(tr("提交无效")));
    }
    Ok(())
}

/// 视图里给的起点（[`r::LogView::refs`]）同样核对：原样写进 `git log` 的参数里。
pub(super) fn check_view(view: &r::LogView) -> Result<()> {
    view.refs
        .iter()
        .flatten()
        .try_for_each(|rev| check_rev(rev))
}

/// 空的树（根提交的父）：按仓库的哈希算法算，不写进仓库。
fn empty_tree(root: &Path) -> Result<String> {
    let args = ["hash-object", "-t", "tree", "--stdin"]
        .map(String::from)
        .to_vec();
    let out = git(root, args, Some(Vec::new()))?;
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}

/// 两端写成 diff 的参数。
enum Ends {
    /// 放在 `diff` 后面、`--` 前面的
    Args(Vec<String>),
    /// 未跟踪的文件：`diff --no-index -- /dev/null <路径>`，`reverse` 时倒过来
    NoIndex { reverse: bool },
}

/// `from` 没给时用哪个：提交比它的第一个父提交，暂存区比 HEAD，工作区比暂存区。
pub(super) fn default_from(root: &Path, to: &End) -> Result<End> {
    Ok(match to {
        End::Commit(rev) => {
            let args = [
                "rev-parse",
                "-q",
                "--verify",
                &format!("{rev}^1^{{commit}}"),
            ]
            .map(String::from)
            .to_vec();
            let parent = String::from_utf8_lossy(&git_ok(root, args, None))
                .trim()
                .to_string();
            match parent.is_empty() {
                true => End::Empty,
                false => End::Commit(parent),
            }
        }
        End::Index => {
            let args = ["rev-parse", "-q", "--verify", "HEAD"]
                .map(String::from)
                .to_vec();
            match git_ok(root, args, None).is_empty() {
                true => End::Empty,
                false => End::Commit("HEAD".into()),
            }
        }
        End::Worktree => End::Index,
        End::Empty => return Err(bad(tr("缺少比较的一端"))),
    })
}

fn ends(root: &Path, from: &End, to: &End, merge_base: bool) -> Result<Ends> {
    for end in [from, to] {
        if let End::Commit(rev) = end {
            check_rev(rev)?;
        }
    }
    let empty = || empty_tree(root);
    let args: Vec<String> = match (from, to) {
        (End::Index, End::Worktree) => vec![],
        (End::Worktree, End::Index) => vec!["-R".into()],
        (End::Commit(c), End::Index) => vec!["--cached".into(), c.clone()],
        (End::Index, End::Commit(c)) => vec!["--cached".into(), "-R".into(), c.clone()],
        (End::Commit(c), End::Worktree) => vec![c.clone()],
        (End::Worktree, End::Commit(c)) => vec!["-R".into(), c.clone()],
        (End::Commit(a), End::Commit(b)) if merge_base => vec![format!("{a}...{b}")],
        (End::Commit(a), End::Commit(b)) => vec![a.clone(), b.clone()],
        (End::Empty, End::Commit(b)) => vec![empty()?, b.clone()],
        (End::Commit(a), End::Empty) => vec![a.clone(), empty()?],
        (End::Empty, End::Index) => vec!["--cached".into(), empty()?],
        (End::Index, End::Empty) => vec!["--cached".into(), "-R".into(), empty()?],
        (End::Empty, End::Worktree) => return Ok(Ends::NoIndex { reverse: false }),
        (End::Worktree, End::Empty) => return Ok(Ends::NoIndex { reverse: true }),
        _ => return Err(bad(tr("两端须不同"))),
    };
    Ok(Ends::Args(args))
}

/// 截下来的补丁多读这么几个字节：够认出下一个文件的头（最长的是 `diff --combined `），前一个完整的才不会
/// 当成没给全。
const BEYOND: u64 = 16;

/// 跑 diff：`--no-index` 有差异时以 1 退出，也算成功。
fn run_diff(root: &Path, args: Vec<String>, no_index: bool) -> Result<Vec<u8>> {
    run_diff_to(root, args, no_index, u64::MAX)
}

/// 同 [`run_diff`]，读到比 `max` 多 [`BEYOND`] 就结束 git：几百 MB 的补丁不整份收进内存。
fn run_diff_to(root: &Path, args: Vec<String>, no_index: bool, max: u64) -> Result<Vec<u8>> {
    let (running, killer) = exec::spawn_env(root, &args, None, None, &[])?;
    let most = usize::try_from(max.saturating_add(BEYOND)).unwrap_or(usize::MAX);
    let mut out = Vec::new();
    let finished = running.finish(|chunk| {
        let room = most - out.len();
        out.extend_from_slice(&chunk[..chunk.len().min(room)]);
        if out.len() == most && room > 0 {
            killer.kill();
        }
    })?;
    match finished.code {
        _ if out.len() == most => Ok(out),
        Some(0) => Ok(out),
        Some(1) if no_index => Ok(out),
        _ => {
            let mut error = ApiError::new(ErrorCode::Failed, finished.stderr.clone());
            error.details = serde_json::json!({ "stderr": finished.stderr });
            Err(error.into())
        }
    }
}

/// diff 的参数：`head` 是 `diff` 后面的开关，两端、路径接在后面。
pub(super) fn diff_args(root: &Path, ask: &DiffAsk, head: &[&str]) -> Result<(Vec<String>, bool)> {
    let from = match &ask.from {
        Some(from) => from.clone(),
        None => default_from(root, &ask.to)?,
    };
    let mut args: Vec<String> = vec!["diff".into()];
    args.extend(head.iter().map(|s| s.to_string()));
    match ends(root, &from, &ask.to, ask.merge_base)? {
        Ends::Args(ends) => {
            args.extend(ends);
            args.push("--".into());
            args.extend(ask.paths.iter().cloned());
            Ok((args, false))
        }
        Ends::NoIndex { reverse } => {
            let [path] = ask.paths.as_slice() else {
                return Err(bad(tr("每次仅可比较一个未跟踪文件")));
            };
            args.insert(1, "--no-index".into());
            if reverse {
                args.insert(1, "-R".into());
            }
            args.extend(["--".into(), "/dev/null".into(), path.clone()]);
            Ok((args, true))
        }
    }
}

/// `repo.diff`：补丁原样放载荷，回目录。
pub fn diff(root: &Path, ask: &DiffAsk) -> Result<(DiffResult, Vec<u8>)> {
    let context = format!("-U{}", ask.context.unwrap_or(3));
    let mut head = vec![
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "--submodule=short",
        "-M",
        context.as_str(),
    ];
    if ask.ignore_ws {
        head.push("-w");
    }
    let max = ask.max_bytes.unwrap_or(MAX_DIFF);
    let mut patch = match ask.disk {
        true => disk_patch(root, ask, &head)?,
        false => {
            let (args, no_index) = diff_args(root, ask, &head)?;
            run_diff_to(root, args, no_index, max)?
        }
    };
    let mut files = diff::index(&patch);
    let mut rev = r::digest([patch.as_slice()]);
    let truncated = patch.len() as u64 > max;
    if truncated {
        // 整个文件放得下的给，放不下的只列出来
        let kept = (files.iter())
            .take_while(|file| file.start + file.len <= max)
            .count();
        let cut = (files[..kept].last()).map_or(0, |file| file.start + file.len);
        if ask.disk {
            for file in &mut files[kept..] {
                file.omitted = true;
                file.start = 0;
                file.len = 0;
                file.hunks.clear();
            }
        } else {
            // 补丁没有读完：剩下的另问一遍（先后和补丁里的一样）
            let list = changed(root, ask)?;
            rev = r::digest([patch.as_slice(), list.as_slice()]);
            // 类型变了的在补丁里是两个同名的文件：后一个没给全的也算没给
            let half: HashSet<String> = (files.split_off(kept).into_iter())
                .map(|file| file.path)
                .collect();
            let given: HashSet<String> = (files.iter().map(|file| file.path.clone()))
                .filter(|path| !half.contains(path))
                .collect();
            let rest = (compare::parse_files(&list).into_iter())
                .filter(|file| !given.contains(&file.path))
                .map(|file| diff::File {
                    path: file.path,
                    old_path: file.orig_path,
                    status: diff::Status::from_letter(file.status),
                    binary: file.lines.is_none(),
                    added: file.lines.map_or(0, |(added, _)| added),
                    removed: file.lines.map_or(0, |(_, removed)| removed),
                    omitted: true,
                    ..Default::default()
                });
            files.extend(rest);
        }
        patch.truncate(cut as usize);
    }
    Ok((
        DiffResult {
            files,
            rev,
            truncated,
        },
        patch,
    ))
}

/// [`DiffAsk::disk`]：提交里的版本和磁盘上的文件一个个比。磁盘上的先存成 blob（和 `git add` 一样过
/// clean 过滤器）。回（路径，blob，比较的两端）。
fn disk_pairs(root: &Path, ask: &DiffAsk) -> Result<Vec<(String, String, [String; 2])>> {
    let (rev, reverse) = match (&ask.from, &ask.to) {
        (Some(End::Commit(rev)), End::Worktree) => (rev, false),
        (Some(End::Worktree), End::Commit(rev)) => (rev, true),
        _ => return Err(bad("disk")),
    };
    check_rev(rev)?;
    if ask.paths.is_empty() || !ask.paths.iter().all(|path| inside(root, path)) {
        return Err(bad(tr("路径无效")));
    }
    let out = git(root, compare::store_args(&ask.paths), None)?;
    let blobs: Vec<String> = (String::from_utf8_lossy(&out).lines())
        .map(|line| line.trim().to_string())
        .collect();
    if blobs.len() != ask.paths.len() {
        bail!("hash-object");
    }
    Ok((ask.paths.iter().zip(blobs))
        .map(|(path, blob)| {
            let old = format!("{rev}:{path}");
            let ends = match reverse {
                true => [blob.clone(), old],
                false => [old, blob.clone()],
            };
            (path.clone(), blob, ends)
        })
        .collect())
}

/// 按磁盘比的补丁：补丁头里 blob 的名字换回路径。
fn disk_patch(root: &Path, ask: &DiffAsk, head: &[&str]) -> Result<Vec<u8>> {
    let mut patch = Vec::new();
    for (path, blob, ends) in disk_pairs(root, ask)? {
        let mut args: Vec<String> = vec!["diff".into()];
        args.extend(head.iter().map(|arg| arg.to_string()));
        args.extend(ends);
        patch.extend(compare::name_blob(
            &run_diff(root, args, false)?,
            &blob,
            &path,
        ));
    }
    Ok(patch)
}

/// `repo.diff.files`：改了哪些文件、各增删几行。
pub fn diff_files(root: &Path, ask: &DiffAsk) -> Result<Vec<ChangedFile>> {
    if ask.disk {
        return (disk_pairs(root, ask)?.into_iter())
            .map(|(path, _, [old, new])| {
                let out = git(root, compare::blob_numstat_args(&old, &new), None)?;
                let lines = compare::parse_numstat(&out);
                Ok(ChangedFile {
                    path,
                    old_path: None,
                    status: diff::Status::Modified,
                    added: lines.map(|(added, _)| added),
                    removed: lines.map(|(_, removed)| removed),
                })
            })
            .collect();
    }
    Ok((compare::parse_files(&changed(root, ask)?).into_iter())
        .map(|file| ChangedFile {
            path: file.path,
            old_path: file.orig_path,
            status: diff::Status::from_letter(file.status),
            added: file.lines.map(|(added, _)| added),
            removed: file.lines.map(|(_, removed)| removed),
        })
        .collect())
}

/// 改了哪些文件、各增删几行，git 的原样输出（[`compare::parse_files`] 读）。
fn changed(root: &Path, ask: &DiffAsk) -> Result<Vec<u8>> {
    let head = [
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--raw",
        "--numstat",
        "-z",
        "-M",
    ];
    let (args, no_index) = diff_args(root, ask, &head)?;
    run_diff(root, args, no_index)
}

/// `repo.commit.get`：几个提交的详情。
pub fn commits(root: &Path, ask: &CommitAsk) -> Result<Vec<show::Details>> {
    if ask.ids.is_empty() || ask.ids.len() > MAX_COMMITS {
        return Err(bad(tr("提交数量无效")));
    }
    for id in &ask.ids {
        check_rev(id)?;
    }
    let ids = match ask.skip_missing {
        true => existing(root, &ask.ids)?,
        false => ask.ids.clone(),
    };
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let out = git(root, show::many_args(&ids), None).map_err(|err| {
        anyhow::Error::from(ApiError::new(ErrorCode::NotFound, format!("{err:#}")))
    })?;
    Ok(show::parse_many(&out))
}

/// `ids` 里仓库里有的（提交被清理掉的、写错的去掉），顺序不变。
fn existing(root: &Path, ids: &[String]) -> Result<Vec<String>> {
    let input = ids.join("\n") + "\n";
    let args = ["cat-file", "--batch-check=%(objecttype)"].map(String::from);
    let out = git(root, args.to_vec(), Some(input.into_bytes()))?;
    let text = String::from_utf8_lossy(&out);
    // 每个一行：有的是种类，没有的是「<写法> missing」
    Ok((ids.iter().zip(text.lines()))
        .filter(|(_, kind)| kind.trim() == "commit")
        .map(|(id, _)| id.clone())
        .collect())
}

/// `repo.commit.unreachable`：`ask.ids` 里不在任何分支、远程分支、标签上的（记录、贮藏不算），顺序不变；
/// 不存在的跳过。
pub fn unreachable(root: &Path, ask: &CommitAsk) -> Result<Vec<String>> {
    if ask.ids.len() > MAX_COMMITS * 20 {
        return Err(bad(tr("提交数量无效")));
    }
    for id in &ask.ids {
        check_rev(id)?;
    }
    if ask.ids.is_empty() {
        return Ok(Vec::new());
    }
    let input = ask.ids.join("\n") + "\n";
    let args = [
        "rev-list",
        "--ignore-missing",
        "--stdin",
        "--not",
        "--branches",
        "--remotes",
        "--tags",
    ];
    let out = git(
        root,
        args.map(String::from).to_vec(),
        Some(input.into_bytes()),
    )?;
    let text = String::from_utf8_lossy(&out);
    let off: std::collections::HashSet<&str> = text.lines().map(str::trim).collect();
    Ok((ask.ids.iter())
        .filter(|id| off.contains(id.as_str()))
        .cloned()
        .collect())
}

/// `repo.reflog`：HEAD 和各分支的记录，新的在前。
pub fn reflog(root: &Path, ask: &ReflogAsk) -> Result<Vec<ReflogEntry>> {
    let limit = ask.limit.unwrap_or(REFLOG_LIST).clamp(1, REFLOG_MAX);
    Ok(r::parse_reflog(&git(root, r::reflog_args(limit), None)?))
}

/// `repo.dangling`：没有任何引用、记录指向的提交（`git fsck --dangling`），新的在前。
pub fn dangling(root: &Path, stop: &AtomicBool) -> Result<Vec<CommitRow>> {
    let args = ["fsck", "--connectivity-only", "--dangling", "--no-progress"];
    let out = git(root, args.map(String::from).to_vec(), None)?;
    if stop.load(Ordering::Relaxed) {
        bail!(ApiError::new(ErrorCode::Cancelled, tr("已取消")));
    }
    let ids: Vec<&str> = (out.split(|&b| b == b'\n'))
        .filter_map(|line| line.strip_prefix(b"dangling commit "))
        .filter_map(|id| std::str::from_utf8(id).ok())
        .map(str::trim)
        .collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let input = ids.join("\n") + "\n";
    let args = [
        "log",
        "--no-color",
        "--no-walk",
        "--stdin",
        "-z",
        fr_core::log::FORMAT,
    ];
    let out = git(
        root,
        args.map(String::from).to_vec(),
        Some(input.into_bytes()),
    )?;
    Ok((out.split(|&b| b == 0))
        .filter_map(super::history::parse_record)
        .collect())
}

/// `repo.impact`：一段提交有几个、前几个、几个推送过。
pub fn impact(root: &Path, ask: &ImpactAsk) -> Result<Impact> {
    if ask.range.is_empty() {
        return Err(bad(tr("提交无效")));
    }
    for rev in &ask.range {
        check_rev(rev)?;
    }
    let mut left_out: Vec<String> = Vec::new();
    if ask.alone {
        left_out.push("--not".into());
        let mine = (ask.range.iter()).filter_map(|rev| rev.strip_prefix("refs/heads/"));
        left_out.extend(mine.map(|name| format!("--exclude={name}")));
        left_out.extend(["--branches", "--remotes", "--tags"].map(String::from));
    } else if ask.unpushed {
        left_out.extend(["--not", "--remotes"].map(String::from));
    }
    let run = |head: &[&str], tail: &[String]| {
        let mut args: Vec<String> = head.iter().map(|arg| arg.to_string()).collect();
        if ask.first_parent {
            args.push("--first-parent".into());
        }
        args.extend(ask.range.iter().cloned());
        args.extend(tail.iter().cloned());
        args.push("--".into());
        git(root, args, None)
    };
    let total: usize = String::from_utf8_lossy(&run(&["rev-list", "--count"], &left_out)?)
        .trim()
        .parse()
        .unwrap_or(0);
    if total == 0 {
        return Ok(Impact::default());
    }
    // 没推送的（不在任何远程分支上）：数到上限还没完就不知道几个推送过
    let unpushed: Option<std::collections::HashSet<String>> = match ask.pushed && !ask.unpushed {
        true => {
            let max = format!("--max-count={UNPUSHED_MAX}");
            let out = run(
                &["rev-list", &max],
                &["--not", "--remotes"].map(String::from),
            )?;
            let ids: std::collections::HashSet<String> = String::from_utf8_lossy(&out)
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_string)
                .collect();
            (ids.len() < UNPUSHED_MAX).then_some(ids)
        }
        false => None,
    };
    let limit = format!(
        "--max-count={}",
        ask.limit.unwrap_or(IMPACT_LIST).clamp(1, IMPACT_MAX)
    );
    let out = run(
        &["log", "--no-color", "-z", fr_core::log::FORMAT, &limit],
        &left_out,
    )?;
    let commits = (out.split(|&b| b == 0))
        .filter_map(super::history::parse_record)
        .map(|commit| ImpactCommit {
            pushed: unpushed
                .as_ref()
                .is_some_and(|ids| !ids.contains(&commit.id)),
            commit,
        })
        .collect();
    Ok(Impact {
        total,
        pushed: unpushed.map(|ids| total.saturating_sub(ids.len())),
        commits,
    })
}

/// `repo.files`：`git ls-files` 列出的文件。
pub fn files(root: &Path, ask: &FilesAsk) -> Result<Vec<String>> {
    let out = git(root, r::files_args(ask.kind), None)?;
    let mut items: Vec<String> = (out.split(|&b| b == 0))
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect();
    // 跟踪着的、未跟踪的分两段列；有冲突的文件每份各列一行
    items.sort_unstable();
    items.dedup();
    Ok(items)
}

/// `repo.config.get`：没配（`--get-all` 找不到时退出 1）是空的。
pub fn config(root: &Path, ask: &r::ConfigAsk) -> Result<Vec<String>> {
    if ask.key.is_empty() || ask.key.starts_with('-') || ask.key.contains(['\n', '\0']) {
        return Err(bad("key"));
    }
    let args = ["config", "--get-all", &ask.key].map(String::from).to_vec();
    let (out, _) = try_git(root, args)?;
    Ok((String::from_utf8_lossy(&out).lines())
        .map(str::to_string)
        .collect())
}

/// 跑一条 git：（标准输出，退出码是不是 0）。起不来才算失败。
fn try_git(root: &Path, args: Vec<String>) -> Result<(Vec<u8>, bool)> {
    let (running, _killer) = exec::spawn_env(root, &args, None, None, &[])?;
    let (out, finished) = running.collect()?;
    Ok((out, finished.code == Some(0)))
}

/// `repo.ident`：提交时会用的作者；没设置是 None。
pub fn ident(root: &Path) -> Result<r::IdentResult> {
    let (out, ok) = try_git(root, r::ident_args())?;
    let author = ok.then(|| r::parse_ident(&String::from_utf8_lossy(&out)));
    Ok(r::IdentResult {
        author: author.flatten(),
    })
}

/// `repo.hooks`：`names` 里装着的钩子。
pub fn hooks(root: &Path, ask: &HooksAsk) -> Result<Vec<String>> {
    let valid = |name: &String| {
        !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c == '-')
    };
    if !ask.names.iter().all(valid) {
        return Err(bad(tr("名称无效")));
    }
    if ask.names.is_empty() {
        return Ok(Vec::new());
    }
    // 钩子目录按 `core.hooksPath` 走，`--git-path` 认得；相对的是相对仓库根
    let mut args = vec!["rev-parse".to_string()];
    for name in &ask.names {
        args.push("--git-path".into());
        args.push(format!("hooks/{name}"));
    }
    let out = git(root, args, None)?;
    let text = String::from_utf8_lossy(&out);
    Ok((ask.names.iter().zip(text.lines()))
        .filter(|(_, path)| runnable(&root.join(path.trim())))
        .map(|(name, _)| name.clone())
        .collect())
}

/// git 会跑这个钩子：Unix 上是能执行的文件；Windows 上没有执行位，git 看扩展名和开头的 `#!`。
fn runnable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(windows)]
    {
        use std::io::Read as _;
        let ext = (path.extension().and_then(|ext| ext.to_str())).map(str::to_ascii_lowercase);
        let mut head = [0u8; 2];
        matches!(ext.as_deref(), Some("exe" | "bat" | "cmd" | "com"))
            || std::fs::File::open(path)
                .and_then(|mut file| file.read_exact(&mut head))
                .is_ok_and(|()| &head == b"#!")
    }
}

/// `repo.op.message`：git 给停在一半的操作准备的提交说明。
pub fn op_message(root: &Path) -> Result<r::OpMessage> {
    let message = (prepared(root)?)
        .map(|text| r::strip_conflicts(&text))
        .filter(|message| !message.is_empty());
    Ok(r::OpMessage { message })
}

/// git 停在一半时准备的提交说明，原样的（`MERGE_MSG`）；没有的是 None。
pub fn prepared(root: &Path) -> Result<Option<String>> {
    let args = ["rev-parse", "--git-path", "MERGE_MSG"].map(String::from);
    let out = git(root, args.to_vec(), None)?;
    let path = root.join(String::from_utf8_lossy(&out).trim());
    let bytes = std::fs::read(path).ok();
    Ok(bytes.map(|bytes| String::from_utf8_lossy(&bytes).into_owned()))
}

/// `repo.branch.contains`：含有这个提交的分支。
pub fn contains(root: &Path, ask: &ContainsAsk) -> Result<Vec<String>> {
    check_rev(&ask.commit)?;
    let out = git(root, r::contains_args(&ask.commit, ask.remote), None)?;
    Ok(r::parse_contains(&out))
}

/// `repo.staged`：HEAD 和暂存了的文件（未跟踪的不读，快）。
pub fn staged(root: &Path) -> Result<r::Staged> {
    let mut args = status::args();
    args.retain(|arg| arg != "--untracked-files=all");
    args.push("--untracked-files=no".into());
    let parsed = status::parse(&git(root, args, None)?);
    Ok(r::Staged {
        head: parsed.head,
        items: (parsed.entries.into_iter())
            .filter(|entry| entry.staged.is_some())
            .collect(),
    })
}

/// `repo.blame`：每一行是哪个提交改的。行的内容放载荷，用换行隔开。
pub fn blame(root: &Path, ask: &BlameAsk) -> Result<(BlameResult, Vec<u8>)> {
    if let Some(rev) = &ask.rev {
        check_rev(rev)?;
    }
    let out = git(root, blame::args_at(ask.rev.as_deref(), &ask.path), None)?;
    Ok(blame::parse(&out).into_result())
}

/// `repo.compare`：两边各多出几个提交、是哪些（新的在前）。
pub fn compare(root: &Path, ask: &CompareAsk) -> Result<CompareResult> {
    check_rev(&ask.base)?;
    check_rev(&ask.other)?;
    let limit = ask.limit.unwrap_or(COMPARE_LIST).min(COMPARE_MAX);
    let count = git(root, compare::count_args(&ask.base, &ask.other), None)?;
    let (behind, ahead) =
        compare::parse_count(&count).ok_or_else(|| bad(tr("无法比较这两个提交")))?;
    let only = |have: &str, lack: &str| -> Result<Vec<CommitRow>> {
        let out = git(root, compare::only_in_args(have, lack, limit), None)?;
        Ok((out.split(|&b| b == 0))
            .filter_map(super::history::parse_record)
            .collect())
    };
    let base = ["merge-base", "--", &ask.base, &ask.other].map(String::from);
    let base = String::from_utf8_lossy(&git_ok(root, base.to_vec(), None))
        .trim()
        .to_string();
    Ok(CompareResult {
        ahead: ahead as u32,
        behind: behind as u32,
        ahead_commits: only(&ask.other, &ask.base)?,
        behind_commits: only(&ask.base, &ask.other)?,
        merge_base: (!base.is_empty()).then_some(base),
    })
}

/// `repo.tree.list`：这个提交里的全部文件。
pub fn tree(root: &Path, ask: &TreeAsk) -> Result<Vec<String>> {
    check_rev(&ask.rev)?;
    let args = ["ls-tree", "-r", "-z", "--name-only", &ask.rev]
        .map(String::from)
        .to_vec();
    let out = git(root, args, None)?;
    Ok((out.split(|&b| b == 0))
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8_lossy(path).to_string())
        .collect())
}

/// `repo.blob.get`：一个版本的文件内容，超过上限只读前面的（结束 git）。
pub fn blob(root: &Path, ask: &BlobAsk, stop: &AtomicBool) -> Result<(BlobResult, Vec<u8>)> {
    let object = match &ask.rev {
        Some(rev) => {
            check_rev(rev)?;
            format!("{rev}:{}", ask.path)
        }
        None if ask.stage == 0 => format!(":{}", ask.path),
        None if ask.stage <= 3 => format!(":{}:{}", ask.stage, ask.path),
        None => return Err(bad(tr("暂存区的序号无效"))),
    };
    let max = ask.max_bytes.unwrap_or(MAX_BLOB);
    let args: Vec<String> = match ask.filters {
        true => vec!["cat-file".into(), "--filters".into(), object.clone()],
        false => vec!["cat-file".into(), "blob".into(), object.clone()],
    };
    let (running, killer) = exec::spawn_env(root, &args, None, None, &[])?;
    let mut content = Vec::new();
    let mut truncated = false;
    let finished = running.finish(|chunk| {
        if truncated {
            return;
        }
        let room = (max as usize).saturating_sub(content.len());
        content.extend_from_slice(&chunk[..chunk.len().min(room)]);
        if chunk.len() > room || stop.load(Ordering::Relaxed) {
            truncated = true;
            killer.kill();
        }
    })?;
    if stop.load(Ordering::Relaxed) {
        bail!(ApiError::new(ErrorCode::Cancelled, tr("已取消")));
    }
    if !truncated && finished.code != Some(0) {
        bail!(ApiError::new(ErrorCode::NotFound, finished.stderr));
    }
    let size = match truncated {
        // 读到上限停下了：大小问 git（存着的那一份）
        true => {
            let args = ["cat-file", "-s", &object].map(String::from).to_vec();
            String::from_utf8_lossy(&git_ok(root, args, None))
                .trim()
                .parse()
                .unwrap_or(0)
        }
        false => content.len() as u64,
    };
    Ok((BlobResult { size, truncated }, content))
}

/// 导出的补丁不受用户的配置影响（`diff.noprefix`、`diff.submodule`、`diff.context`、textconv、外部
/// diff），`git apply -p1` 才应用得上。
const EXPORT: [&str; 10] = [
    "diff",
    "--binary",
    "--full-index",
    "--no-ext-diff",
    "--no-textconv",
    "--no-color",
    "--src-prefix=a/",
    "--dst-prefix=b/",
    "--submodule=short",
    "-U3",
];

/// `repo.patch.export`：一段或几段 git 的输出接起来。
pub fn patch_export(root: &Path, ask: &ExportAsk) -> Result<Vec<u8>> {
    let diff = |extra: Vec<String>, paths: &[String]| {
        let mut args: Vec<String> = EXPORT.map(String::from).to_vec();
        args.extend(extra);
        args.push("--".into());
        args.extend(paths.iter().cloned());
        git(root, args, None)
    };
    Ok(match &ask.source {
        PatchSource::Unstaged { paths, untracked } => {
            if untracked.len() > EXPORT_UNTRACKED
                || !untracked.iter().all(|path| inside(root, path))
            {
                return Err(bad(tr("路径无效")));
            }
            let mut patch = diff(Vec::new(), paths)?;
            // `git diff` 不带未跟踪的文件：一个个和空的比，二进制文件也带内容
            for path in untracked {
                let mut args = fr_core::patch::untracked_args(path);
                args.insert(1, "--binary".into());
                patch.extend(run_diff(root, args, true)?);
            }
            patch
        }
        PatchSource::Staged { paths } => diff(vec!["--cached".into()], paths)?,
        PatchSource::Commits { ids } => {
            if ids.is_empty() || ids.len() > MAX_COMMITS {
                return Err(bad(tr("提交数量无效")));
            }
            ids.iter().try_for_each(|id| check_rev(id))?;
            // 按走的顺序倒过来输出：给新的在前，出来的就是旧的在前
            let mut args: Vec<String> = [
                "format-patch",
                "--stdout",
                "--binary",
                "--no-walk=unsorted",
                "--no-textconv",
                "--src-prefix=a/",
                "--dst-prefix=b/",
            ]
            .map(String::from)
            .to_vec();
            // 只给一个提交时 git 当成「从它到 HEAD」：加 -1 才是这一个
            if ids.len() == 1 {
                args.push("-1".into());
            }
            args.extend(ids.iter().cloned());
            git(root, args, None)?
        }
        PatchSource::Stash { id } => {
            check_rev(id)?;
            let mut patch = diff(vec![format!("{id}^1"), id.clone()], &[])?;
            // `stash push -u` 把未跟踪的文件放在第三个父提交里，主提交的树里没有：和空树比
            let third = format!("{id}^3");
            let verify = format!("{third}^{{commit}}");
            let probe = ["rev-parse", "-q", "--verify", &verify].map(String::from);
            if !git_ok(root, probe.to_vec(), None).is_empty() {
                patch.extend(diff(vec![empty_tree(root)?, third], &[])?);
            }
            patch
        }
        PatchSource::Range {
            from,
            to,
            merge_base,
        } => {
            let Ends::Args(ends) = ends(root, from, to, *merge_base)? else {
                return Err(bad("range"));
            };
            let mut extra = vec!["-M".to_string()];
            // -R 时 git 把前缀也换过来（`b/… a/…`）：反着给，出来照常是 `a/… b/…`
            if ends.iter().any(|arg| arg == "-R") {
                extra.extend(SWAPPED.map(String::from));
            }
            extra.extend(ends);
            let patch = diff(extra, &[])?;
            match (from, to) {
                (End::Commit(rev), End::Worktree) => with_untracked(root, patch, rev, false)?,
                (End::Worktree, End::Commit(rev)) => with_untracked(root, patch, rev, true)?,
                _ => patch,
            }
        }
    })
}

/// 提交和工作区之间的补丁跟比较页的清单一致：`git diff` 不列没跟踪的文件，补上（工作区当基准时
/// `reverse`，成了删除）；提交里有、取消了跟踪还在磁盘上的（`git rm --cached`）`git diff` 说删了，
/// 换成提交里的版本和磁盘上的文件比。
fn with_untracked(root: &Path, patch: Vec<u8>, rev: &str, reverse: bool) -> Result<Vec<u8>> {
    let args = ["ls-files", "--others", "--exclude-standard", "-z"];
    let listed = git(root, args.map(String::from).to_vec(), None)?;
    // 以 `/` 结尾的是没跟踪的仓库（子模块还没加进来）：不展开
    let untracked: Vec<String> = (listed.split(|b| *b == 0))
        .filter(|path| !path.is_empty() && !path.ends_with(b"/"))
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect();
    if untracked.is_empty() {
        return Ok(patch);
    }
    if untracked.len() > EXPORT_UNTRACKED {
        return Err(bad(&fr_core::tf!(
            "未跟踪的文件超过 {max} 个，未导出。请先暂存或忽略其中一部分。",
            max = EXPORT_UNTRACKED
        )));
    }
    let args = ["ls-tree", "-r", "-z", "--name-only", "--full-tree", rev];
    let tree = git(root, args.map(String::from).to_vec(), None)?;
    let committed: std::collections::HashSet<&[u8]> = tree.split(|b| *b == 0).collect();
    let (detached, fresh): (Vec<String>, Vec<String>) =
        (untracked.into_iter()).partition(|path| committed.contains(path.as_bytes()));
    // `git diff` 里说删了（反过来是新增）的那几个拿掉，换成按磁盘比的
    let mut out = Vec::with_capacity(patch.len());
    let mut at = 0usize;
    for file in diff::index(&patch) {
        if detached.contains(&file.path) {
            let start = file.start as usize;
            out.extend_from_slice(&patch[at..start]);
            at = start + file.len as usize;
        }
    }
    out.extend_from_slice(&patch[at..]);
    if !detached.is_empty() {
        let blobs = git(root, compare::store_args(&detached), None)?;
        let blobs: Vec<String> = (String::from_utf8_lossy(&blobs).lines())
            .map(|line| line.trim().to_string())
            .collect();
        if blobs.len() != detached.len() {
            bail!("hash-object");
        }
        for (path, blob) in detached.iter().zip(&blobs) {
            let old = format!("{rev}:{path}");
            let mut args: Vec<String> = EXPORT.map(String::from).to_vec();
            match reverse {
                true => args.extend([blob.clone(), old]),
                false => args.extend([old, blob.clone()]),
            }
            out.extend(compare::name_blob(
                &run_diff(root, args, false)?,
                blob,
                path,
            ));
        }
    }
    for path in &fresh {
        let mut args = fr_core::patch::untracked_args(path);
        args.insert(1, "--binary".into());
        if reverse {
            // 前缀反着给（见上面），放在原来的前缀后面才算数
            let at = args
                .iter()
                .position(|arg| arg == "--")
                .unwrap_or(args.len());
            args.splice(at..at, ["-R"].into_iter().chain(SWAPPED).map(String::from));
        }
        out.extend(run_diff(root, args, true)?);
    }
    Ok(out)
}

/// `-R` 时给的前缀：git 会把它们换过来。
const SWAPPED: [&str; 2] = ["--src-prefix=b/", "--dst-prefix=a/"];

#[cfg(test)]
mod tests {
    use super::*;

    /// 比较页导出提交到工作区的补丁：没跟踪的文件带上，取消了跟踪还在磁盘上的算修改；两端换过来
    /// 是反的。
    #[test]
    fn 导出提交到工作区的补丁带上没跟踪的文件() {
        let dir = crate::files::tests::TempDir::new();
        let root = dir.0.join("repo");
        std::fs::create_dir_all(&root).unwrap();
        let run = |args: &[&str]| fr_core::git::run(&root, args).unwrap();
        run(&["init", "-q"]);
        run(&["config", "user.name", "t"]);
        run(&["config", "user.email", "t@example.com"]);
        run(&["config", "core.autocrlf", "false"]);
        std::fs::write(root.join("kept.txt"), "one\ntwo\n").unwrap();
        std::fs::write(root.join("same.txt"), "x\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "1"]);
        let head = String::from_utf8(run(&["rev-parse", "HEAD"])).unwrap();
        let head = head.trim().to_string();
        run(&["rm", "-q", "--cached", "kept.txt"]);
        std::fs::write(root.join("kept.txt"), "one\nTWO\n").unwrap();
        std::fs::write(root.join("new.txt"), "fresh\n").unwrap();
        let export = |from: End, to: End| {
            let ask = ExportAsk {
                repo: String::new(),
                source: PatchSource::Range {
                    from,
                    to,
                    merge_base: false,
                },
            };
            String::from_utf8(patch_export(&root, &ask).unwrap()).unwrap()
        };
        let patch = export(End::Commit(head.clone()), End::Worktree);
        assert!(patch.contains("+fresh"), "{patch}");
        assert!(
            patch.contains("diff --git a/kept.txt b/kept.txt"),
            "{patch}"
        );
        assert!(patch.contains("-two\n+TWO"), "{patch}");
        assert!(!patch.contains("deleted file"), "{patch}");
        assert!(!patch.contains("same.txt"), "{patch}");
        // 两端换过来：新文件成了删除，修改反过来
        let back = export(End::Worktree, End::Commit(head));
        assert!(back.contains("-fresh"), "{back}");
        assert!(back.contains("-TWO\n+two"), "{back}");
        assert!(!back.contains("new file"), "{back}");
        assert!(!back.contains(" b/new.txt a/new.txt"), "{back}");
    }

    /// 比较两端时带上共同祖先：「从共同祖先比较」的旧图、追溯按它取。
    #[test]
    fn 比较两个分支带上共同祖先() {
        let dir = crate::files::tests::TempDir::new();
        let root = dir.0.join("repo");
        std::fs::create_dir_all(&root).unwrap();
        let run = |args: &[&str]| {
            let out = fr_core::git::run(&root, args).unwrap();
            String::from_utf8(out).unwrap().trim().to_string()
        };
        run(&["init", "-q", "-b", "main"]);
        run(&["config", "user.name", "t"]);
        run(&["config", "user.email", "t@example.com"]);
        run(&["commit", "-q", "--allow-empty", "-m", "base"]);
        let fork = run(&["rev-parse", "HEAD"]);
        run(&["commit", "-q", "--allow-empty", "-m", "main"]);
        run(&["checkout", "-q", "-b", "side", &fork]);
        run(&["commit", "-q", "--allow-empty", "-m", "side"]);
        let ask = CompareAsk {
            repo: String::new(),
            base: "main".into(),
            other: "side".into(),
            limit: None,
        };
        let result = compare(&root, &ask).unwrap();
        assert_eq!((result.behind, result.ahead), (1, 1));
        assert_eq!(result.merge_base.as_deref(), Some(fork.as_str()));
    }

    #[test]
    fn 视图里的起点不能当成选项() {
        let view = |refs: &[&str]| r::LogView {
            refs: Some(refs.iter().map(|rev| rev.to_string()).collect()),
            ..Default::default()
        };
        assert!(check_view(&view(&["refs/heads/main", "^refs/heads/side", "HEAD"])).is_ok());
        assert!(check_view(&r::LogView::default()).is_ok());
        assert!(check_view(&view(&["--output=x"])).is_err());
        assert!(check_view(&view(&[&format!("main{}", char::from(10))])).is_err());
    }
}
