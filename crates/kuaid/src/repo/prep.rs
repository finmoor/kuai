//! 写之前看的读：整理提交的清单（`repo.rebase.plan`）、工作区里的文件（`repo.file.read`）、冲突按
//! 暂存区的三份重新合并（`repo.conflict.merge`）、解决过的冲突（`repo.conflict.resolved`）、补丁预检
//! （`repo.patch.check`）、恢复文件的目标版本（`repo.file.version`）、合并会不会冲突
//! （`repo.merge.preview`）、几个写法指向哪（`repo.rev.parse`），还有建仓库（`repo.init`）。

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::repo as r;
use fr_core::{exec, patchfile, rebase};

use super::read::check_rev;
use super::write::inside;
use super::{git, git_ok};

fn bad(message: impl Into<String>) -> anyhow::Error {
    ApiError::new(ErrorCode::BadRequest, message.into()).into()
}

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|arg| arg.to_string()).collect()
}

fn text(out: &[u8]) -> String {
    String::from_utf8_lossy(out).trim().to_string()
}

/// 跑一条 git，不论退出码：（退出码，标准输出，标准错误）。
fn run(
    root: &Path,
    args: Vec<String>,
    stdin: Option<Vec<u8>>,
    env: &[(String, String)],
) -> Result<(Option<i32>, Vec<u8>, String)> {
    let (running, _killer) = exec::spawn_env(root, &args, stdin, None, env)?;
    let (out, finished) = running.collect()?;
    Ok((finished.code, out, finished.stderr))
}

/// 写法指向的提交；不存在的没有。
fn commit_of(root: &Path, rev: &str) -> Option<String> {
    let verify = format!("{rev}^{{commit}}");
    let out = git(root, args(&["rev-parse", "-q", "--verify", &verify]), None).ok()?;
    Some(text(&out)).filter(|id| !id.is_empty())
}

/// `repo.rebase.plan`。
pub fn plan(root: &Path, ask: &r::PlanAsk) -> Result<r::RebasePlan> {
    let base = match &ask.base {
        Some(base) => {
            check_rev(base)?;
            commit_of(root, base)
        }
        // 分叉时上游本身不在当前分支的历史上，不能直接当起点
        None => {
            let found = git(root, args(&["merge-base", "HEAD", "@{upstream}"]), None);
            let Some(base) = found.ok().map(|out| text(&out)).filter(|id| !id.is_empty()) else {
                return Err(bad(tr(
                    "无法确定与上游的共同起点。请右键起点提交，选择「整理此后的提交…」。",
                )));
            };
            Some(base)
        }
    };
    let on_branch = |base: &str| {
        let ancestor = args(&["merge-base", "--is-ancestor", base, "HEAD"]);
        git(root, ancestor, None).is_ok()
    };
    let Some(base) = base.filter(|base| on_branch(base)) else {
        return Err(bad(tr("此提交不在当前分支上。")));
    };
    let commits = rebase::parse_list(&git(root, rebase::list_args(&base), None)?);
    let range = format!("{base}..HEAD");
    let unpushed = git(
        root,
        args(&["rev-list", &range, "--not", "--remotes", "--"]),
        None,
    );
    let unpushed = unpushed.ok().map(|out| {
        (String::from_utf8_lossy(&out).lines())
            .map(|line| line.trim().to_string())
            .filter(|line| !line.is_empty())
            .collect()
    });
    let counts = rebase::parse_counts(&git_ok(root, rebase::counts_args(&base), None));
    let subject = git_ok(root, args(&["log", "-1", "--format=%s", &base, "--"]), None);
    Ok(r::RebasePlan {
        base,
        base_subject: text(&subject),
        commits,
        unpushed,
        counts,
    })
}

/// `repo.file.read`：先算散列再读，两步之间文件变了记下的是旧的散列，写回时核对不上，不会把别人的
/// 改动盖掉。
pub fn file_read(root: &Path, ask: &r::PathAsk) -> Result<(r::FileRead, Vec<u8>)> {
    if !inside(root, &ask.path) {
        return Err(bad(tr("路径无效")));
    }
    let out = git(
        root,
        args(&["hash-object", "--no-filters", "--", &ask.path]),
        None,
    )?;
    let bytes = std::fs::read(root.join(&ask.path))?;
    Ok((r::FileRead { hash: text(&out) }, bytes))
}

/// 临时目录的编号：同一个进程里几个请求同时用也不撞。
static NEXT: AtomicU64 = AtomicU64::new(0);

/// `repo.conflict.merge`：三份取到临时目录里，`git merge-file -p` 合出来。两边都新加的文件没有共同
/// 祖先，按空的算。`merge-file` 的退出码是冲突的处数，128 以上才是出错。
pub fn conflict_merge(root: &Path, ask: &r::ConflictMergeAsk) -> Result<Vec<u8>> {
    if !matches!(ask.style.as_str(), "merge" | "diff3" | "zdiff3") {
        return Err(bad("style"));
    }
    if !inside(root, &ask.path) {
        return Err(bad(tr("路径无效")));
    }
    let stage = |n: u8| git(root, args(&["show", &format!(":{n}:{}", ask.path)]), None);
    let (ours, theirs) = (stage(2)?, stage(3)?);
    let base = stage(1).unwrap_or_default();
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("kuai-merge-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let merged = (|| -> Result<Vec<u8>> {
        let file = |name: &str, bytes: &[u8]| -> Result<String> {
            let path = dir.join(name);
            std::fs::write(&path, bytes)?;
            Ok(path.to_string_lossy().into_owned())
        };
        let (o, b, t) = (file("o", &ours)?, file("b", &base)?, file("t", &theirs)?);
        let mut list = args(&["merge-file", "-p"]);
        if ask.style != "merge" {
            list.push(format!("--{}", ask.style));
        }
        for label in &ask.labels {
            list.extend(["-L".to_string(), label.clone()]);
        }
        list.extend([o, b, t]);
        match run(root, list, None, &[])? {
            (Some(code), out, _) if code < 128 => Ok(out),
            (_, _, stderr) => Err(anyhow::anyhow!("{}", stderr.trim())),
        }
    })();
    let _ = std::fs::remove_dir_all(&dir);
    merged
}

/// `repo.conflict.resolved`：暂存区里还记着冲突时的几份（`ls-files --resolve-undo`）的文件，能恢复成
/// 冲突状态重来。
pub fn resolved(root: &Path) -> Result<Vec<String>> {
    let out = git(root, args(&["ls-files", "--resolve-undo", "-z"]), None)?;
    Ok(parse_resolve_undo(&out))
}

/// `ls-files --resolve-undo -z` 的输出里有哪些文件：每个文件有两三条（共同祖先、两边各一条），每条是
/// `模式 对象 阶段\t路径`。
fn parse_resolve_undo(out: &[u8]) -> Vec<String> {
    let mut files: Vec<String> = (out.split(|b| *b == 0))
        .filter_map(|record| {
            let text = String::from_utf8_lossy(record);
            text.split_once('\t').map(|(_, path)| path.to_string())
        })
        .filter(|path| !path.is_empty())
        .collect();
    files.dedup();
    files
}

/// `repo.patch.check`：列出补丁里的文件，按三种方式各预检一遍（语言固定成英文，报错才认得出）。
pub fn patch_check(root: &Path, patch: Vec<u8>) -> Result<r::PatchCheck> {
    if patch.is_empty() {
        return Err(bad("patch"));
    }
    let listed = run(root, patchfile::list_args(), Some(patch.clone()), &[])?;
    let (files, error) = match listed {
        (Some(0), out, _) => (Some(patchfile::list(&out, &patch)), None),
        (_, _, stderr) => (None, Some(stderr.trim().to_string())),
    };
    let names: Vec<String> = (files.iter().flatten())
        .map(|file| file.path.clone())
        .collect();
    let english = patchfile::english();
    // 退出码也看：没过却认不出是哪个文件的，不当成能直接应用
    let check = |three_way: bool, index: bool| -> Result<_> {
        let list = patchfile::check_args(three_way, index);
        let (code, _, stderr) = run(root, list, Some(patch.clone()), &english)?;
        let mut fits = patchfile::parse_check(stderr.as_bytes(), &names);
        patchfile::settle(&mut fits, code, &names);
        Ok(fits)
    };
    Ok(r::PatchCheck {
        files,
        error,
        plain: check(false, false)?,
        indexed: check(false, true)?,
        three: check(true, false)?,
    })
}

/// `repo.file.version`：目标是哪个提交（之前的版本要写出父提交）、里面有没有这个文件，没有的话是不是
/// 在这个提交里从别的路径改名来的。
pub fn version(root: &Path, ask: &r::VersionAsk) -> Result<r::FileVersion> {
    check_rev(&ask.commit)?;
    if ask.path.is_empty() || ask.path.contains(['\n', '\0']) {
        return Err(bad(tr("路径无效")));
    }
    let subject = git_ok(
        root,
        args(&["log", "-1", "--format=%s", &ask.commit, "--"]),
        None,
    );
    let mut found = r::FileVersion {
        subject: text(&subject),
        ..Default::default()
    };
    let rev = match ask.before {
        true => format!("{}^", ask.commit),
        false => ask.commit.clone(),
    };
    let target = match run(
        root,
        args(&["rev-parse", "-q", "--verify", &rev]),
        None,
        &[],
    )? {
        (Some(0), out, _) => text(&out),
        // `-q --verify` 找不到时安静地退出 1：提交没有父提交。浅克隆里边界提交的父提交取不到，
        // 看起来一样
        (Some(1), _, _) if ask.before => {
            let shallow = git_ok(root, args(&["rev-parse", "--is-shallow-repository"]), None);
            return match text(&shallow) == "true" {
                true => Err(bad(tr("浅克隆，取不到父提交。"))),
                false => Ok(found),
            };
        }
        (_, _, stderr) => {
            return Err(bad(match stderr.trim() {
                "" => tr("提交无效"),
                said => said,
            }));
        }
    };
    let list = args(&[
        "ls-tree",
        "-r",
        "--name-only",
        "-z",
        &target,
        "--",
        &ask.path,
    ]);
    let listed = git(root, list, None)?;
    found.exists = (listed.split(|b| *b == 0)).any(|name| name == ask.path.as_bytes());
    found.target = Some(target.clone());
    if found.exists || !ask.before {
        return Ok(found);
    }
    let list = args(&[
        "diff-tree",
        "-r",
        "-M",
        "--name-status",
        "-z",
        &target,
        &ask.commit,
    ]);
    found.renamed_from = renamed_from(&git(root, list, None)?, &ask.path);
    Ok(found)
}

/// `diff-tree --name-status -z` 的输出里，`path` 是从哪个路径改名来的。
fn renamed_from(out: &[u8], path: &str) -> Option<String> {
    let mut fields = out.split(|b| *b == 0).map(String::from_utf8_lossy);
    while let Some(status) = fields.next() {
        if status.starts_with('R') {
            let (old, new) = (fields.next()?, fields.next()?);
            if new == path {
                return Some(old.into_owned());
            }
        } else if status.starts_with('C') {
            fields.next();
            fields.next();
        } else if !status.is_empty() {
            fields.next();
        }
    }
    None
}

/// `repo.merge.preview`：`git merge-tree --write-tree`（2.38 起；更旧的 git 不认这个选项，读不出来）。
pub fn merge_preview(root: &Path, ask: &r::PreviewAsk) -> Result<r::MergePreview> {
    check_rev(&ask.rev)?;
    let list = [
        "merge-tree",
        "--write-tree",
        "--name-only",
        "--no-messages",
        "-z",
        "HEAD",
        &ask.rev,
    ];
    let (code, out, _) = run(root, args(&list), None, &[])?;
    Ok(r::MergePreview {
        conflicts: parse_merge_tree(code, &out),
    })
}

/// 解析 `git merge-tree --write-tree --name-only --no-messages -z` 的结果：退出码 0 是没有冲突，
/// 1 是有（输出是合出来的树，接着是冲突的文件，NUL 分隔），别的是出错。
fn parse_merge_tree(code: Option<i32>, stdout: &[u8]) -> Option<Vec<String>> {
    // 第一段是合并出来的树。认不出要合并的提交时退出码也是 1，但什么都不输出：
    // 那不是「有冲突」，更不是「没有冲突」
    let mut fields = stdout.split(|b| *b == 0);
    let tree = fields.next()?;
    if tree.len() < 40 || !tree.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    match code {
        Some(0) => Some(Vec::new()),
        Some(1) => {
            let mut files: Vec<String> = fields
                .filter(|name| !name.is_empty())
                .map(|name| String::from_utf8_lossy(name).into_owned())
                .collect();
            files.dedup();
            Some(files)
        }
        _ => None,
    }
}

/// `repo.rev.parse`。
pub fn revs(root: &Path, ask: &r::RevsAsk) -> Result<Vec<Option<String>>> {
    ask.revs.iter().try_for_each(|rev| check_rev(rev))?;
    Ok(ask.revs.iter().map(|rev| commit_of(root, rev)).collect())
}

/// `repo.init`。
pub fn init(ask: &r::InitAsk) -> Result<r::Located> {
    let dir = Path::new(&ask.dir);
    if !dir.is_absolute() {
        return Err(bad(tr("路径无效")));
    }
    if dir.is_dir() {
        super::git_refind(dir, args(&["init"]))?;
    }
    super::locate_root(&ask.dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 读出解决过冲突的文件() {
        let out = b"100644 aaa 1\ta.txt\x00100644 bbb 2\ta.txt\x00100644 ccc 3\ta.txt\x00100644 ddd 2\tb c.txt\0";
        assert_eq!(parse_resolve_undo(out), ["a.txt", "b c.txt"]);
        assert!(parse_resolve_undo(b"").is_empty());
    }

    #[test]
    fn 认出改名前的路径() {
        let out = b"M\0a.txt\0R087\0old/x.txt\0new/x.txt\0C100\0p\0q\0A\0z\0";
        assert_eq!(renamed_from(out, "new/x.txt").as_deref(), Some("old/x.txt"));
        assert_eq!(renamed_from(out, "q"), None);
        assert_eq!(renamed_from(out, "z"), None);
    }

    #[test]
    fn 认出合并预判的结果() {
        let tree = "a".repeat(40);
        let clean = format!("{tree}\0");
        assert_eq!(parse_merge_tree(Some(0), clean.as_bytes()), Some(vec![]));
        let conflicted = format!("{tree}\0a.txt\0a.txt\0b.txt\0");
        assert_eq!(
            parse_merge_tree(Some(1), conflicted.as_bytes()),
            Some(vec!["a.txt".to_string(), "b.txt".to_string()])
        );
        // 认不出提交：退出码 1，什么都没输出
        assert_eq!(parse_merge_tree(Some(1), b""), None);
        assert_eq!(parse_merge_tree(Some(129), b"usage"), None);
        assert_eq!(parse_merge_tree(None, b""), None);
    }
}
