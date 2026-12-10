//! 工作树（`git worktree`）：定时任务、新建会话新开的（[`for_session`]）怎么建、拷文件、数改动、删。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use fr_core::i18n::tr;
use fr_core::store::WorktreeSetup;
use fr_core::tasks::WorktreeBase;
use fr_core::tf;
use fr_core::worktree::{Made, NewWorktree};

/// 新建工作树前 `git fetch` 最多等多久
const FETCH_WAIT: Duration = Duration::from_secs(120);

/// 在仓库 `repo` 新建工作树和同名分支 `name`（放在 `dir` 下，空着是仓库旁边的 `仓库.worktrees`），
/// 重名的加 `-2`、`-3`。
pub fn make(repo: &str, name: &str, base: WorktreeBase, dir: &str) -> Result<Made> {
    let sha = start_of(Path::new(repo), base)?;
    for n in 1..100 {
        let branch = match n {
            1 => name.to_string(),
            n => format!("{name}-{n}"),
        };
        let path = place(repo, dir, &branch);
        if Path::new(&path).exists() || branch_exists(Path::new(repo), &branch) {
            continue;
        }
        return add(repo, path, branch, sha);
    }
    bail!(tr("无法新建工作树：同名的目录和分支过多"))
}

/// 新建会话时新开的工作树（[`NewWorktree`]）：按仓库的设置（[`WorktreeSetup`]）放，分支名照用户
/// 填的，已经有了报错（不悄悄换名）；建好以后拷被忽略的文件。拷不了的几个写进返回的说明里。
pub fn for_session(
    repo: &str,
    new: &NewWorktree,
    setup: &WorktreeSetup,
) -> Result<(Made, Vec<String>)> {
    let branch = new.branch.trim();
    let root = Path::new(repo);
    let checked = fr_core::git::run(root, &["check-ref-format", "--branch", branch]);
    if branch.is_empty() || checked.is_err() {
        bail!("{}", tf!("分支名无效：{branch}", branch));
    }
    if branch_exists(root, branch) {
        bail!("{}", tf!("分支 {branch} 已存在", branch));
    }
    let path = place(repo, &setup.dir, branch);
    if Path::new(&path).exists() {
        bail!("{}", tf!("{path} 已存在", path));
    }
    let sha = start_of(root, new.base)?;
    let made = add(repo, path, branch.to_string(), sha)?;
    let failed = copy_ignored(root, Path::new(&made.path), &setup.copy);
    Ok((made, failed))
}

/// 继续归档的会话：为它新建的工作树删了的，照留着的分支在原来的位置建回来、拷文件；目录还在的不动。
/// 返回拷不了的文件说明，和建没建（建了的要再运行准备命令）。
pub fn restore(made: &Made, setup: &WorktreeSetup) -> Result<(Vec<String>, bool)> {
    let (root, dir) = (Path::new(&made.repo), Path::new(&made.path));
    if dir.is_dir() {
        return Ok((Vec::new(), false));
    }
    if !branch_exists(root, &made.branch) {
        bail!(
            "{}",
            tf!(
                "分支 {branch} 已不存在，无法建回工作树",
                branch = made.branch.as_str()
            )
        );
    }
    let _ = fr_core::git::run(root, &["worktree", "prune"]);
    fr_core::git::run(root, &["worktree", "add", &made.path, &made.branch])?;
    Ok((copy_ignored(root, dir, &setup.copy), true))
}

/// 从哪个提交开：仓库当前的，或者先获取、用远程默认分支最新的。
fn start_of(repo: &Path, base: WorktreeBase) -> Result<String> {
    let start = match base {
        WorktreeBase::Head => "HEAD".to_string(),
        WorktreeBase::Remote => {
            git_wait(repo, &["fetch", "--quiet", "origin"], FETCH_WAIT)
                .context(tr("获取远程仓库失败"))?;
            remote_default(repo)
        }
    };
    Ok(text(fr_core::git::run(
        repo,
        &["rev-parse", "--verify", &format!("{start}^{{commit}}")],
    )?))
}

fn branch_exists(repo: &Path, branch: &str) -> bool {
    let reference = format!("refs/heads/{branch}");
    fr_core::git::run(repo, &["rev-parse", "--verify", "--quiet", &reference]).is_ok()
}

/// 分支 `branch` 的工作树放哪：`dir`（`~` 开头的从主目录算）下，空着是仓库旁边的 `仓库.worktrees`。
fn place(repo: &str, dir: &str, branch: &str) -> String {
    let dir = dir.trim();
    if dir.is_empty() {
        return fr_core::worktree::default_path(repo, branch);
    }
    let home = dirs_home();
    let dir = match (dir.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            format!("{}{rest}", home.to_string_lossy())
        }
        _ => dir.to_string(),
    };
    fr_core::worktree::in_dir(&dir, branch)
}

fn dirs_home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

fn add(repo: &str, path: String, branch: String, sha: String) -> Result<Made> {
    fr_core::git::run(
        Path::new(repo),
        &["worktree", "add", "-b", &branch, &path, &sha],
    )?;
    Ok(Made {
        repo: repo.to_string(),
        path,
        branch,
        base: sha,
    })
}

/// 把仓库里被忽略的、对得上 `patterns`（[`fr_core::worktree::glob_match`]）的文件、目录拷进新工作树
/// `to`，已有的不盖（检出的文件都在，只会补上没有的）。git 列的被忽略的目录整个算一项（不进
/// `node_modules` 这样的大目录里找）；写明了路径、没有通配的模式另外直接看那个路径。返回拷不了的
/// 说明。
pub fn copy_ignored(repo: &Path, to: &Path, patterns: &[String]) -> Vec<String> {
    let patterns: Vec<&str> = (patterns.iter())
        .map(|pattern| pattern.trim())
        .filter(|pattern| !pattern.is_empty())
        .collect();
    if patterns.is_empty() {
        return Vec::new();
    }
    let listed = fr_core::git::run(
        repo,
        &[
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
            "-z",
        ],
    )
    .map(|out| {
        (out.split(|b| *b == 0))
            .filter(|entry| !entry.is_empty())
            .map(|entry| {
                String::from_utf8_lossy(entry)
                    .trim_end_matches('/')
                    .to_string()
            })
            .collect::<Vec<String>>()
    });
    let mut picked: Vec<String> = match listed {
        Ok(entries) => (entries.into_iter())
            .filter(|entry| {
                patterns
                    .iter()
                    .any(|pattern| fr_core::worktree::glob_match(pattern, entry))
            })
            .collect(),
        Err(err) => return vec![format!("{err:#}")],
    };
    for pattern in &patterns {
        let plain = pattern.trim_start_matches('/').trim_end_matches('/');
        if plain.contains('/') && !plain.contains(['*', '?']) && repo.join(plain).exists() {
            picked.push(plain.to_string());
        }
    }
    picked.sort();
    picked.dedup();
    let mut failed = Vec::new();
    for entry in picked {
        if let Err(err) = copy_missing(&repo.join(&entry), &to.join(&entry)) {
            failed.push(format!("{entry}：{err}"));
        }
    }
    failed
}

/// 拷文件或整个目录，目标里已有的不盖。
fn copy_missing(from: &Path, to: &Path) -> std::io::Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to)?;
        for item in std::fs::read_dir(from)? {
            let item = item?;
            copy_missing(&item.path(), &to.join(item.file_name()))?;
        }
        return Ok(());
    }
    if to.exists() {
        return Ok(());
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::copy(from, to).map(|_| ())
}

/// 执行 git，最多等 `wait`，到了连同子进程（ssh）结束掉、报错。网络不通时 `fetch` 不会自己结束。
pub fn git_wait(repo: &Path, args: &[&str], wait: Duration) -> Result<Vec<u8>> {
    let owned: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    let (running, killer) = fr_core::exec::spawn(repo, &owned, None)?;
    let done = Arc::new(AtomicBool::new(false));
    let watchdog = {
        let done = done.clone();
        std::thread::spawn(move || {
            let end = Instant::now() + wait;
            while Instant::now() < end {
                if done.load(Ordering::SeqCst) {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            killer.kill();
            true
        })
    };
    let result = running.collect();
    done.store(true, Ordering::SeqCst);
    if watchdog.join().unwrap_or(false) {
        bail!(
            "{}",
            tf!(
                "git {join} 超时（{n} 秒）",
                join = args.join(" "),
                n = wait.as_secs().to_string()
            )
        );
    }
    let (out, finished) = result?;
    if finished.code != Some(0) {
        bail!(
            "{}",
            tf!(
                "git {join} 失败：{stderr}",
                join = args.join(" "),
                stderr = finished.stderr.trim()
            )
        );
    }
    Ok(out)
}

/// 远程的默认分支（`origin/HEAD` 指向的）；没有就用当前分支的上游，再没有就是当前的提交。
fn remote_default(repo: &Path) -> String {
    let found = |args: &[&str]| {
        fr_core::git::run(repo, args)
            .ok()
            .map(text)
            .filter(|name| !name.is_empty() && name != "origin/HEAD")
    };
    found(&["rev-parse", "--abbrev-ref", "origin/HEAD"])
        .or_else(|| found(&["rev-parse", "--abbrev-ref", "@{upstream}"]))
        .unwrap_or_else(|| "HEAD".into())
}

/// `base..rev` 之间有几个提交。
pub fn commits_beyond(dir: &Path, base: &str, rev: &str) -> Result<u32> {
    let out = fr_core::git::run(dir, &["rev-list", "--count", &format!("{base}..{rev}")])?;
    text(out).parse::<u32>().context(tr("无法读取提交数"))
}

/// 工作树、分支相对开出来的那个提交 `base` 改了什么：改了的文件（已提交的、暂存的、没提交的、新加的
/// 一起算，不算被忽略的）加上新的提交数（`HEAD` 的、`branch` 的各算，提交了又还原的也有提交）。
/// 任何一条 git 命令失败都报错，由调用的人保留工作树：读不出来绝不当成没有改动。工作树目录已经没了的
/// 只看分支上有没有提交。
pub fn count_changes(
    repo: &Path,
    worktree: &Path,
    base: Option<&str>,
    branch: Option<&str>,
) -> Result<u32> {
    let base = base.context(tr("未记录工作树的起点"))?;
    // 起点在仓库里还认得：认不得说明仓库不对（改名、移走了）
    fr_core::git::run(
        repo,
        &["rev-parse", "--verify", &format!("{base}^{{commit}}")],
    )?;
    let mut files: Vec<String> = Vec::new();
    let mut total = 0u32;
    if worktree.is_dir() {
        for args in [
            &["diff", "--name-only", base][..],
            &["ls-files", "--others", "--exclude-standard"][..],
        ] {
            let out = fr_core::git::run(worktree, args)?;
            files.extend(
                String::from_utf8_lossy(&out)
                    .lines()
                    .filter(|line| !line.is_empty())
                    .map(str::to_string),
            );
        }
        total += commits_beyond(worktree, base, "HEAD")?;
    }
    if let Some(branch) = branch {
        let reference = format!("refs/heads/{branch}");
        let exists = fr_core::git::run(repo, &["rev-parse", "--verify", "--quiet", &reference]);
        if exists.is_ok() {
            total += commits_beyond(repo, base, &reference)?;
        }
    }
    files.sort();
    files.dedup();
    Ok(files.len() as u32 + total)
}

/// 删除工作树和它的分支。删不了的记日志，不报错。
pub fn remove(repo: &Path, path: &str, branch: Option<&str>, base: Option<&str>) {
    try_remove(repo, path, branch, base, true);
}

/// 删除工作树和它的分支，删掉了返回 true。`last`：这是最后一次尝试，删不了记日志。
/// 不加 `--force`：有没提交的改动、没跟踪的文件 git 自己会拒绝；拒绝了（git 出错）也不改成直接删
/// 目录，下一次再试。只有 git 删到一半的（见 [`left_over`]）剩下的目录自己删。分支上有 `base` 以外的
/// 提交的留着。
pub fn try_remove(
    repo: &Path,
    path: &str,
    branch: Option<&str>,
    base: Option<&str>,
    last: bool,
) -> bool {
    let dir = Path::new(path);
    if dir.exists()
        && let Err(err) = fr_core::git::run(repo, &["worktree", "remove", path])
        && !(left_over(repo, dir) && std::fs::remove_dir_all(dir).is_ok())
    {
        if last {
            crate::daemon::log(&format!("无法删除工作树 {path}：{err:#}"));
        }
        return false;
    }
    let _ = fr_core::git::run(repo, &["worktree", "prune"]);
    if let Some(branch) = branch {
        // 删之前再确认一次分支上没有新的提交
        let untouched = base.is_some_and(|base| {
            matches!(
                commits_beyond(repo, base, &format!("refs/heads/{branch}")),
                Ok(0)
            )
        });
        match untouched {
            true => {
                if let Err(err) = fr_core::git::run(repo, &["branch", "-D", branch]) {
                    crate::daemon::log(&format!("无法删除分支 {branch}：{err:#}"));
                }
            }
            false => crate::daemon::log(&format!("分支 {branch} 无法确认没有新的提交，保留")),
        }
    }
    // 最后删仓库旁边空着的 `仓库.worktrees`（里面还有别的就删不掉，不动）：它没了说明这次删完了
    if let Some(parent) = dir.parent()
        && parent
            .file_name()
            .is_some_and(|name| name.to_string_lossy().ends_with(".worktrees"))
    {
        let _ = std::fs::remove_dir(parent);
    }
    true
}

/// git 删到一半剩下的工作树目录：git 核对过干净才删，删目录时被占着（Windows 上终端里的程序还没
/// 退干净）也照样注销这个工作树，之后再 `worktree remove` 只会说它不是工作树。要两样都对上：目录里
/// 的 `.git` 没了或指的地方没了，`git worktree list` 也没有它（git 出错不算）。
fn left_over(repo: &Path, dir: &Path) -> bool {
    let link = dir.join(".git");
    let unlinked = match std::fs::read_to_string(&link) {
        Ok(text) => text
            .trim()
            .strip_prefix("gitdir:")
            .is_some_and(|target| !dir.join(target.trim()).exists()),
        // `.git` 是目录（不是工作树）、读不了的都不算
        Err(_) => !link.exists(),
    };
    if !unlinked {
        return false;
    }
    let args = fr_core::worktree::list_args(false);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let Ok(out) = fr_core::git::run(repo, &args) else {
        return false;
    };
    let real = std::fs::canonicalize(dir).ok();
    let path = dir.to_string_lossy();
    !fr_core::worktree::parse(&out, false).iter().any(|wt| {
        fr_core::worktree::same_path(&wt.path, &path)
            || (real.is_some() && std::fs::canonicalize(&wt.path).ok() == real)
    })
}

fn text(out: Vec<u8>) -> String {
    String::from_utf8_lossy(&out).trim().to_string()
}

/// 为会话新建的工作树现在怎样（`worktree.status`，会话结束时问要不要删用）。
pub fn status(made: &Made) -> Result<fr_core::worktree::Status> {
    let (repo, dir) = (Path::new(&made.repo), Path::new(&made.path));
    if !dir.is_dir() {
        return Ok(fr_core::worktree::Status::default());
    }
    let porcelain = fr_core::git::run(dir, &["status", "--porcelain"])?;
    let changed = (String::from_utf8_lossy(&porcelain).lines())
        .filter(|line| !line.trim().is_empty())
        .count() as u32;
    let reference = format!("refs/heads/{}", made.branch);
    let commits = match branch_exists(repo, &made.branch) {
        true => commits_beyond(repo, &made.base, &reference).unwrap_or(0),
        false => 0,
    };
    // 推送过：分支有上游，上游里有分支上的全部提交
    let upstream = format!("{}@{{upstream}}", made.branch);
    let pushed = commits > 0
        && fr_core::git::run(dir, &["rev-parse", "--verify", "--quiet", &upstream]).is_ok()
        && commits_beyond(dir, &upstream, &reference).is_ok_and(|ahead| ahead == 0);
    Ok(fr_core::worktree::Status {
        exists: true,
        changed,
        commits,
        pushed,
    })
}

/// 删掉为会话新建的工作树，分支留着。不加 `--force`：有未提交的改动、没跟踪的文件 git 自己拒绝，
/// 照它的话报错。删完把空着的 `仓库.worktrees` 也删了。
pub fn remove_keep_branch(repo: &str, path: &str) -> Result<()> {
    let (root, dir) = (Path::new(repo), Path::new(path));
    if dir.exists() {
        fr_core::git::run(root, &["worktree", "remove", path])
            .with_context(|| tf!("无法删除工作树 {path}", path))?;
    }
    let _ = fr_core::git::run(root, &["worktree", "prune"]);
    if let Some(parent) = dir.parent()
        && (parent.file_name()).is_some_and(|name| name.to_string_lossy().ends_with(".worktrees"))
    {
        let _ = std::fs::remove_dir(parent);
    }
    Ok(())
}

/// 会话结束以后，为它新建的工作树按仓库的设置处理：「无改动时删除」的，没有未提交的改动就删掉工作树
/// （分支留着）；别的留着（要问的由界面问）。`busy`：还有别的会话开在里面，这时也留着。
pub fn after_end(store: &fr_core::store::Store, made: &Made, busy: bool) {
    let setup = store.worktree_of(&made.repo, cfg!(windows));
    if busy || setup.after != fr_core::store::AfterEnd::Clean {
        return;
    }
    match remove_keep_branch(&made.repo, &made.path) {
        Ok(()) => crate::daemon::log(&format!("会话结束，已删除工作树 {}", made.path)),
        Err(err) => crate::daemon::log(&format!("会话结束，工作树 {} 留着：{err:#}", made.path)),
    }
}

/// 仓库的工作树（`worktree.list`，管理此主机里列出）：路径、分支、有几个文件没提交。
pub fn list(repo: &str) -> Result<Vec<fr_core::worktree::Row>> {
    let root = Path::new(repo);
    let args = fr_core::worktree::list_args(false);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = fr_core::git::run(root, &args)?;
    let rows = (fr_core::worktree::parse(&out, false).into_iter())
        .filter(|tree| !tree.bare)
        .map(|tree| {
            let changed = match tree.prunable.is_some() {
                true => 0,
                false => fr_core::git::run(Path::new(&tree.path), &["status", "--porcelain"])
                    .map(|out| {
                        (String::from_utf8_lossy(&out).lines())
                            .filter(|line| !line.trim().is_empty())
                            .count() as u32
                    })
                    .unwrap_or(0),
            };
            fr_core::worktree::Row {
                path: tree.path,
                branch: tree.branch.unwrap_or_default(),
                main: tree.main,
                gone: tree.prunable.is_some(),
                changed,
            }
        })
        .collect();
    Ok(rows)
}

/// 工作树 `path` 所在仓库的主工作树。
pub fn main_of(path: &str) -> Result<String> {
    let args = fr_core::worktree::list_args(false);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = fr_core::git::run(Path::new(path), &args)?;
    (fr_core::worktree::parse(&out, false).into_iter())
        .find(|tree| tree.main)
        .map(|tree| tree.path)
        .with_context(|| tf!("{path} 不在 git 仓库中", path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::store::{AfterEnd, Op, Store};

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// 临时目录里建一个有一个提交的仓库，忽略 `.env`、`node_modules/`、`target/`、`config/local.toml`。
    fn repo(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kuaid-wt-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(dir.with_extension("worktrees"));
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q", "-b", "main"]);
        let ignore = ".env\nnode_modules/\ntarget/\nconfig/local.toml\n";
        std::fs::write(dir.join(".gitignore"), ignore).unwrap();
        std::fs::write(dir.join("a.txt"), "1").unwrap();
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-q", "-m", "init"]);
        dir
    }

    fn clean(repo: &Path) {
        let _ = std::fs::remove_dir_all(repo.with_extension("worktrees"));
        let _ = std::fs::remove_dir_all(repo);
    }

    fn new(branch: &str) -> NewWorktree {
        NewWorktree {
            branch: branch.into(),
            base: WorktreeBase::Head,
        }
    }

    #[test]
    fn 新工作树_拷被忽略的文件_重名和无效的分支名报错() {
        let root = repo("session");
        let repo = root.to_string_lossy().into_owned();
        std::fs::write(root.join(".env"), "KEY=1").unwrap();
        std::fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        std::fs::write(root.join("node_modules/pkg/index.js"), "x").unwrap();
        std::fs::create_dir_all(root.join("target")).unwrap();
        std::fs::write(root.join("target/big.bin"), "x").unwrap();
        std::fs::create_dir_all(root.join("config")).unwrap();
        std::fs::write(root.join("config/local.toml"), "a = 1").unwrap();
        let setup = WorktreeSetup {
            copy: ["/.env", "node_modules", "config/local.toml", "*.missing"]
                .map(String::from)
                .to_vec(),
            ..WorktreeSetup::default()
        };
        let (made, failed) = for_session(&repo, &new("kuai/feat"), &setup).unwrap();
        assert!(failed.is_empty(), "{failed:?}");
        assert_eq!(made.branch, "kuai/feat");
        assert_eq!(
            made.path,
            fr_core::worktree::default_path(&repo, "kuai/feat")
        );
        let wt = PathBuf::from(&made.path);
        assert_eq!(std::fs::read_to_string(wt.join(".env")).unwrap(), "KEY=1");
        assert!(wt.join("node_modules/pkg/index.js").is_file());
        assert!(wt.join("config/local.toml").is_file());
        assert!(!wt.join("target").exists());
        // 已有的分支、目录：报错，不悄悄换名
        let again = for_session(&repo, &new("kuai/feat"), &setup).unwrap_err();
        assert!(again.to_string().contains("kuai/feat"), "{again:#}");
        assert!(for_session(&repo, &new("a..b"), &setup).is_err());
        assert!(for_session(&repo, &new(" "), &setup).is_err());
        // 定时任务的照旧重名加序号
        let task = make(&repo, "kuai/feat", WorktreeBase::Head, "").unwrap();
        assert_eq!(task.branch, "kuai/feat-2");
        clean(&root);
    }

    #[test]
    fn 工作树的状态_有改动的不删_删时分支留着() {
        let root = repo("status");
        let repo = root.to_string_lossy().into_owned();
        std::fs::write(root.join(".env"), "KEY=1").unwrap();
        let setup = WorktreeSetup {
            copy: vec![".env".into()],
            ..WorktreeSetup::default()
        };
        let (made, _) = for_session(&repo, &new("kuai/st"), &setup).unwrap();
        let wt = PathBuf::from(&made.path);
        let got = status(&made).unwrap();
        assert!(got.exists && got.changed == 0 && got.commits == 0 && !got.pushed);
        // 未提交的改动：git 拒绝删
        std::fs::write(wt.join("a.txt"), "2").unwrap();
        assert_eq!(status(&made).unwrap().changed, 1);
        assert!(remove_keep_branch(&made.repo, &made.path).is_err());
        assert!(wt.join("a.txt").is_file());
        // 提交了：没有改动，一个提交；拷进来的被忽略的文件不挡删除
        git(&wt, &["commit", "-q", "-am", "change"]);
        let got = status(&made).unwrap();
        assert_eq!((got.changed, got.commits, got.pushed), (0, 1, false));
        remove_keep_branch(&made.repo, &made.path).unwrap();
        assert!(!wt.exists());
        assert!(
            !wt.parent().unwrap().exists(),
            "空着的 仓库.worktrees 也删了"
        );
        assert!(branch_exists(&root, "kuai/st"));
        assert!(!status(&made).unwrap().exists);
        clean(&root);
    }

    #[test]
    fn 会话结束_无改动时删除的才删() {
        let root = repo("after");
        let repo = root.to_string_lossy().into_owned();
        let (made, _) = for_session(&repo, &new("kuai/end"), &WorktreeSetup::default()).unwrap();
        let wt = PathBuf::from(&made.path);
        let mut store = Store::default();
        // 默认「询问」：留着（由界面问）
        after_end(&store, &made, false);
        assert!(wt.is_dir());
        let clean_up = WorktreeSetup {
            after: AfterEnd::Clean,
            ..WorktreeSetup::default()
        };
        let op = Op::SetWorktree {
            path: repo.clone(),
            setup: clean_up,
        };
        store.apply(&[op], cfg!(windows)).unwrap();
        // 还有会话在里面、有未提交的改动：留着
        after_end(&store, &made, true);
        assert!(wt.is_dir());
        std::fs::write(wt.join("b.txt"), "x").unwrap();
        after_end(&store, &made, false);
        assert!(wt.join("b.txt").is_file());
        std::fs::remove_file(wt.join("b.txt")).unwrap();
        after_end(&store, &made, false);
        assert!(!wt.exists());
        assert!(branch_exists(&root, "kuai/end"));
        clean(&root);
    }

    #[test]
    fn 删了的工作树照分支建回来_分支没了报错() {
        let root = repo("restore");
        let repo = root.to_string_lossy().into_owned();
        std::fs::write(root.join(".env"), "KEY=1").unwrap();
        let setup = WorktreeSetup {
            copy: vec![".env".into()],
            ..WorktreeSetup::default()
        };
        let (made, _) = for_session(&repo, &new("kuai/back"), &setup).unwrap();
        let wt = PathBuf::from(&made.path);
        // 目录还在：不动
        assert_eq!(restore(&made, &setup).unwrap(), (Vec::new(), false));
        std::fs::write(wt.join("b.txt"), "b").unwrap();
        git(&wt, &["add", "b.txt"]);
        git(&wt, &["commit", "-q", "-m", "b"]);
        remove_keep_branch(&made.repo, &made.path).unwrap();
        assert!(!wt.exists());
        // 照分支建回来：提交过的在，被忽略的重新拷
        let (failed, again) = restore(&made, &setup).unwrap();
        assert!(again && failed.is_empty(), "{failed:?}");
        assert_eq!(std::fs::read_to_string(wt.join("b.txt")).unwrap(), "b");
        assert!(wt.join(".env").is_file());
        // 分支没了：报错
        remove_keep_branch(&made.repo, &made.path).unwrap();
        git(&root, &["branch", "-D", "kuai/back"]);
        assert!(restore(&made, &setup).is_err());
        clean(&root);
    }

    #[test]
    fn 列出工作树_认得在不在里面() {
        let root = repo("list");
        let repo = root.to_string_lossy().into_owned();
        let (made, _) = for_session(&repo, &new("kuai/ls"), &WorktreeSetup::default()).unwrap();
        std::fs::write(PathBuf::from(&made.path).join("n.txt"), "x").unwrap();
        let rows = list(&repo).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows[0].main && rows[0].branch == "main" && rows[0].changed == 0);
        assert_eq!((rows[1].branch.as_str(), rows[1].changed), ("kuai/ls", 1));
        // 期望值也向 git 取：CI 的临时目录是 8.3 短名（`RUNNER~1`），git 报长名
        assert!(fr_core::worktree::same_path(
            &main_of(&made.path).unwrap(),
            &main_of(&repo).unwrap()
        ));
        clean(&root);
    }
}
