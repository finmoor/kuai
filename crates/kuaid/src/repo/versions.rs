//! 一个文件的两版各在哪：两端的意思同 `repo.diff`（`fs.preview.diff` 用，内容要写成文件交给插件）。

use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use fr_core::i18n::tr;
use fr_core::preview_diff::Ask;
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::repo::End;
use fr_core::{exec, files};

use super::read::{check_rev, default_from};
use super::{git, git_ok};

/// 一版。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Version {
    /// 仓库里存着的：对象号，和 git 认得的写法（带路径，过滤器照它定）
    Stored { id: String, object: String },
    /// 工作区里的文件
    File(PathBuf),
}

/// 旧的、新的各在哪；那一端没有这个文件的是 None。回的路径是两版各自的。
pub fn versions(ask: &Ask) -> Result<[(Option<Version>, String); 2]> {
    let (root, _) = super::locate(&ask.repo)?;
    let root = Path::new(&root);
    // 给的是仓库里的一个目录时，路径照它算
    let args = ["rev-parse", "--show-prefix"].map(String::from);
    let prefix = git_ok(Path::new(&ask.repo), args.to_vec(), None);
    let prefix = String::from_utf8_lossy(&prefix).trim().to_string();
    let mut from = match &ask.from {
        Some(from) => from.clone(),
        None => default_from(root, &ask.to)?,
    };
    if let (true, End::Commit(old), End::Commit(new)) = (ask.merge_base, &from, &ask.to) {
        check_rev(old)?;
        check_rev(new)?;
        let args = ["merge-base", "--", old, new].map(String::from);
        let base = git_ok(root, args.to_vec(), None);
        from = match String::from_utf8_lossy(&base).trim() {
            "" => End::Empty,
            base => End::Commit(base.to_string()),
        };
    }
    let old_path = match ask.old_path.as_str() {
        "" => &ask.path,
        path => path,
    };
    let at = |end: &End, path: &str| -> Result<(Option<Version>, String)> {
        let path = format!("{prefix}{path}");
        Ok((version(root, end, &path)?, path))
    };
    Ok([at(&from, old_path)?, at(&ask.to, &ask.path)?])
}

fn version(root: &Path, end: &End, path: &str) -> Result<Option<Version>> {
    let object = match end {
        End::Empty => return Ok(None),
        End::Worktree => {
            let file = files::confined(&root.to_string_lossy(), path)?;
            return Ok(file.filter(|file| file.is_file()).map(Version::File));
        }
        End::Commit(rev) => {
            check_rev(rev)?;
            format!("{rev}:{path}")
        }
        End::Index => format!(":0:{path}"),
    };
    // 对象号后面写着是什么：子仓库、目录不是文件
    let args = ["cat-file", "--batch-check"].map(String::from).to_vec();
    if object.contains('\n') {
        return Err(ApiError::new(ErrorCode::BadRequest, tr("路径无效")).into());
    }
    let out = git(root, args, Some(format!("{object}\n").into_bytes()))?;
    let out = String::from_utf8_lossy(&out);
    let mut words = out.split_whitespace();
    let (id, kind) = (words.next().unwrap_or_default(), words.next());
    Ok((kind == Some("blob")).then(|| Version::Stored {
        id: id.to_string(),
        object,
    }))
}

/// 把存着的一版写成文件 `to`，和检出时一样过一遍过滤器（LFS 管着的取到真的内容）。超过 `max` 个字节就
/// 停下，回 false。
pub fn save(repo: &str, object: &str, to: &Path, max: u64) -> Result<bool> {
    let args = ["cat-file", "--filters", object].map(String::from);
    let (running, killer) = exec::spawn_env(Path::new(repo), &args, None, None, &[])?;
    let mut file = std::fs::File::create(to)?;
    let (mut size, mut wrote) = (0u64, Ok(()));
    let finished = running.finish(|chunk| {
        if size > max || wrote.is_err() {
            return;
        }
        size += chunk.len() as u64;
        wrote = file.write_all(chunk);
        if size > max || wrote.is_err() {
            killer.kill();
        }
    })?;
    if size > max {
        return Ok(false);
    }
    wrote.with_context(|| to.display().to_string())?;
    match finished.code {
        Some(0) => Ok(true),
        _ => Err(ApiError::new(ErrorCode::Failed, finished.stderr).into()),
    }
}
