//! 工作树（`git worktree`）：定时任务、新建会话新开的（[`for_session`]）怎么建、拷文件、数改动、删。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context as _, Result, bail};
use fr_core::i18n::tr;
use fr_core::store::WorktreeSetup;
use fr_core::tasks::WorktreeBase;
use fr_core::tf;
use fr_core::worktree::{Made, NewWorktree};

/// 新建工作树前 `git fetch` 最多等多久
const FETCH_WAIT: Duration = Duration::from_secs(120);

/// 常见的缓存、编译产物目录：定时任务收尾时，里面被 Git 忽略的文件不算任务的产物，别的被忽略的
/// 文件算改动、工作树留着
const CACHE_DIRS: &[&str] = &[
    "target",
    "node_modules",
    "dist",
    "build",
    ".venv",
    "venv",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".tox",
    ".gradle",
    ".next",
    ".nuxt",
    ".turbo",
    ".cache",
    ".parcel-cache",
    ".svelte-kit",
];

/// 核对 Git 删到一半留下的目录时最多看多少项：再多的不自己删
const LEFTOVER_ITEMS: usize = 100_000;

/// 在仓库 `repo` 新建工作树和同名分支 `name`（放在 `dir` 下，空着是仓库旁边的 `仓库.worktrees`），
/// 重名的加 `-2`、`-3`。同时建的几个（允许重叠的任务同一分钟开两次）挑名字和建放在一起；别的进程
/// 抢先建了同名的，接着试下一个。
pub fn make(repo: &str, name: &str, base: WorktreeBase, dir: &str) -> Result<Made> {
    // 定时任务用：没人在场，获取不带哪个客户端的环境（要密码的照样失败）
    let sha = start_of(Path::new(repo), base, &[])?;
    static MAKE: Mutex<()> = Mutex::new(());
    let _make = MAKE.lock().unwrap_or_else(|e| e.into_inner());
    for n in 1..100 {
        let branch = match n {
            1 => name.to_string(),
            n => format!("{name}-{n}"),
        };
        let path = place(repo, dir, &branch);
        let taken = |path: &str| {
            let root = Path::new(repo);
            Path::new(path).exists() || branch_exists(root, &branch) || pushed(root, &branch)
        };
        if taken(&path) {
            continue;
        }
        match add(repo, path.clone(), branch.clone(), sha.clone()) {
            Ok(made) => return Ok(made),
            // 名字被别处同时占了：换下一个
            Err(_) if taken(&path) => continue,
            Err(err) => return Err(err),
        }
    }
    bail!(tr("无法新建工作树：同名的目录和分支过多"))
}

/// 新建会话时新开的工作树（[`NewWorktree`]）：按仓库的设置（[`WorktreeSetup`]）放，分支名照用户
/// 填的，已经有了报错（不悄悄换名）；建好以后拷被忽略的文件。拷不了的几个写进返回的说明里。
/// `env` 是发起的客户端的 git 环境（要密码时问谁、转发来的 ssh-agent，同 Git 页的获取）：从远程
/// 默认分支开时要先获取。
pub fn for_session(
    repo: &str,
    new: &NewWorktree,
    setup: &WorktreeSetup,
    env: &[(String, String)],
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
    let sha = start_of(root, new.base, env)?;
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
                "分支 {branch} 已不存在，无法重建工作树",
                branch = made.branch.as_str()
            )
        );
    }
    let _ = fr_core::git::run(root, &["worktree", "prune"]);
    fr_core::git::run(root, &["worktree", "add", &made.path, &made.branch])?;
    Ok((copy_ignored(root, dir, &setup.copy), true))
}

/// 定时任务的「继续对话」：那次运行新建的工作树删了的，建回原处（Claude Code 按目录找会话）。分支还在
/// 的照分支建；没有改动才会连分支一起删，删了的照开出来的提交重建分支，内容和当时一样。目录还在的
/// 不动；删得只剩空目录的（有程序占着目录）在里面建回来。
pub fn rebuild(made: &Made, setup: &WorktreeSetup) -> Result<Vec<String>> {
    let (root, dir) = (Path::new(&made.repo), Path::new(&made.path));
    if dir.is_dir() {
        if !unlinked(dir) {
            return Ok(Vec::new());
        }
        if std::fs::read_dir(dir)?.next().is_some() {
            bail!("{}", tf!("{path} 已存在", path = made.path.as_str()));
        }
    }
    let _ = fr_core::git::run(root, &["worktree", "prune"]);
    if branch_exists(root, &made.branch) {
        fr_core::git::run(root, &["worktree", "add", &made.path, &made.branch])?;
        return Ok(copy_ignored(root, dir, &setup.copy));
    }
    if made.base.is_empty() {
        bail!(
            "{}",
            tf!(
                "分支 {branch} 已不存在，无法重建工作树",
                branch = made.branch.as_str()
            )
        );
    }
    add(
        &made.repo,
        made.path.clone(),
        made.branch.clone(),
        made.base.clone(),
    )?;
    Ok(copy_ignored(root, dir, &setup.copy))
}

/// 从哪个提交开：仓库当前的，或者先获取、用远程默认分支最新的。
fn start_of(repo: &Path, base: WorktreeBase, env: &[(String, String)]) -> Result<String> {
    let start = match base {
        WorktreeBase::Head => "HEAD".to_string(),
        WorktreeBase::Remote => {
            git_wait(repo, &["fetch", "--quiet", "origin"], FETCH_WAIT, env)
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

/// 远程上有没有叫 `branch` 的分支（照本地记着的）：上一次运行推送完，本地的已经删了，再用这个名字推不上去。
fn pushed(repo: &Path, branch: &str) -> bool {
    let pattern = format!("refs/remotes/*/{branch}");
    fr_core::git::run(repo, &["for-each-ref", "--count=1", &pattern])
        .is_ok_and(|found| !found.is_empty())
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
/// `node_modules` 这样的大目录里找）；写明了路径、没有通配的模式另外直接看那个路径。默认的 `.env*` 只拷文件：
/// 叫 `.env` 的目录多半是 Python 的虚拟环境，搬了地方用不了。返回拷不了的说明。
pub fn copy_ignored(repo: &Path, to: &Path, patterns: &[String]) -> Vec<String> {
    let patterns: Vec<&str> = (patterns.iter())
        .map(|pattern| pattern.trim())
        .filter(|pattern| !pattern.is_empty())
        .collect();
    if patterns.is_empty() {
        return Vec::new();
    }
    let files_only = patterns == [fr_core::worktree::ENV_FILES];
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
            .filter(|entry| !entry.is_empty() && !(files_only && entry.ends_with(b"/")))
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
    let mut copying = Copying {
        repo,
        tree: to,
        failed: Vec::new(),
    };
    for entry in picked {
        copying.copy(Path::new(&entry));
    }
    let mut failed = copying.failed;
    let more = failed.len().saturating_sub(FAILED_MAX);
    if more > 0 {
        failed.truncate(FAILED_MAX);
        failed.push(format!("另有 {more} 项"));
    }
    failed
}

/// 拷不进工作树的文件记日志（终端里没处写）。
pub fn log_failed(made: &Made, failed: &[String]) {
    for line in failed {
        crate::daemon::log(&format!(
            "Could not copy files into worktree {}: {line}",
            made.path
        ));
    }
}

/// 拷不了的最多写出几项。
const FAILED_MAX: usize = 20;

/// 把 `repo` 里的文件拷进新工作树 `tree`：已有的不盖，拷不了的记下、接着拷别的。
struct Copying<'a> {
    repo: &'a Path,
    tree: &'a Path,
    failed: Vec<String>,
}

impl Copying<'_> {
    /// `path`（相对仓库根）：一个文件，或者整个目录。
    fn copy(&mut self, path: &Path) {
        if let Err(err) = self.try_copy(path) {
            self.failed.push(format!("{}：{err}", path.display()));
        }
    }

    fn try_copy(&mut self, path: &Path) -> std::io::Result<()> {
        let (from, to) = (self.repo.join(path), self.tree.join(path));
        // 新工作树就放在要拷的目录里
        if from == self.tree {
            return Ok(());
        }
        let meta = std::fs::symlink_metadata(&from)?;
        if meta.is_dir() {
            std::fs::create_dir_all(&to)?;
            for item in std::fs::read_dir(&from)? {
                self.copy(&path.join(item?.file_name()));
            }
            return Ok(());
        }
        if std::fs::symlink_metadata(&to).is_ok() {
            return Ok(());
        }
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        match meta.file_type().is_symlink() {
            true => self.link(&from, &to),
            false => std::fs::copy(&from, &to).map(|_| ()),
        }
    }

    /// 链接、联接照样建一个，不拷它指向的东西（`node_modules` 里工作区的包、pnpm 的都是链接，跟着走会
    /// 拷成一份旧的，互相指着的没个完）：指到仓库里的，改成指到新工作树里对应的位置；指到外面的照原来的。
    fn link(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        let written = std::fs::read_link(from)?;
        let full = lexical(&from.parent().unwrap_or(self.repo).join(&written));
        let inner = below(&full, self.repo).or_else(|| {
            // 联接里写的是真实路径，仓库的路径可以经过链接、短文件名
            let real = self.repo.canonicalize().ok()?;
            below(&full, Path::new(&fr_core::dir::show(&real)))
        });
        let target = match inner {
            Some(_) if written.is_relative() => written,
            Some(inner) => self.tree.join(inner),
            None => full,
        };
        #[cfg(unix)]
        return std::os::unix::fs::symlink(target, to);
        #[cfg(windows)]
        {
            use std::os::windows::fs::{FileTypeExt as _, symlink_dir, symlink_file};
            let kind = std::fs::symlink_metadata(from)?.file_type();
            let beside = || lexical(&to.parent().unwrap_or(self.tree).join(&target));
            match kind.is_symlink_dir() {
                _ if crate::junction::is_junction(from) => crate::junction::create(&beside(), to),
                // 符号链接要管理员权限或开发者模式：建不了的，目录改用联接，文件拷一份
                true => {
                    symlink_dir(&target, to).or_else(|_| crate::junction::create(&beside(), to))
                }
                false => symlink_file(&target, to).or_else(|_| std::fs::copy(from, to).map(|_| ())),
            }
        }
    }
}

/// 去掉路径里的 `.`、`..`，不看磁盘。
fn lexical(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out
}

/// `path` 在目录 `dir` 里时，相对它的路径（Windows 上不分大小写）。
fn below(path: &Path, dir: &Path) -> Option<PathBuf> {
    let mut parts = path.components();
    for want in dir.components() {
        let got = parts.next()?;
        let same = match cfg!(windows) {
            true => {
                let lower =
                    |part: std::path::Component| part.as_os_str().to_string_lossy().to_lowercase();
                lower(got) == lower(want)
            }
            false => got == want,
        };
        if !same {
            return None;
        }
    }
    Some(parts.as_path().to_path_buf())
}

/// 执行 git（多带 `env`），最多等 `wait`，到了连同子进程（ssh）结束掉、报错。网络不通时 `fetch`
/// 不会自己结束。
pub fn git_wait(
    repo: &Path,
    args: &[&str],
    wait: Duration,
    env: &[(String, String)],
) -> Result<Vec<u8>> {
    let owned: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    let (running, killer) = fr_core::exec::spawn_env(repo, &owned, None, None, env)?;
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

/// 工作树里新出现的、被 Git 忽略的文件和目录（按忽略规则匹配到的那一层算一项：`web/node_modules/`
/// 整个是一项，只装着它的 `web/` 不算）。常见缓存目录（[`CACHE_DIRS`]）里的不算。`git worktree remove`
/// 不看被忽略的文件，会连同目录一起删掉，所以定时任务收尾时先数它们：有就算改动、工作树留着。和仓库
/// `repo` 里一样的不算：建的时候拷过来的（[`copy_ignored`]）。读不出来报错，由调用的人保留工作树。
pub fn ignored_outputs(repo: &Path, worktree: &Path) -> Result<Vec<String>> {
    let out = fr_core::git::run(
        worktree,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--ignored=matching",
            "--untracked-files=normal",
        ],
    )?;
    Ok((out.split(|b| *b == 0))
        .filter_map(|entry| entry.strip_prefix(b"!! "))
        .map(|entry| {
            String::from_utf8_lossy(entry)
                .trim_end_matches('/')
                .to_string()
        })
        .filter(|entry| !in_cache(entry))
        .filter(|entry| {
            let mut left = SAME_ITEMS;
            !same(&repo.join(entry), &worktree.join(entry), &mut left)
        })
        .collect())
}

/// 比两份一样不一样最多看多少项：再多的当成不一样，工作树留着
const SAME_ITEMS: usize = 20_000;

/// 两处的文件、目录内容一样（`b` 里没有 `a` 没有的）。
fn same(a: &Path, b: &Path, left: &mut usize) -> bool {
    let (Ok(one), Ok(two)) = (a.symlink_metadata(), b.symlink_metadata()) else {
        return false;
    };
    if *left == 0 || one.file_type() != two.file_type() {
        return false;
    }
    *left -= 1;
    if two.is_dir() {
        let Ok(list) = std::fs::read_dir(b) else {
            return false;
        };
        return list.into_iter().all(|item| {
            item.is_ok_and(|item| same(&a.join(item.file_name()), &item.path(), left))
        });
    }
    if two.file_type().is_symlink() {
        return matches!((std::fs::read_link(a), std::fs::read_link(b)), (Ok(a), Ok(b)) if a == b);
    }
    one.len() == two.len()
        && matches!((std::fs::read(a), std::fs::read(b)), (Ok(a), Ok(b)) if a == b)
}

/// 路径里有一段是常见的缓存目录。
fn in_cache(entry: &str) -> bool {
    (entry.split(['/', '\\']))
        .any(|part| CACHE_DIRS.iter().any(|dir| part.eq_ignore_ascii_case(dir)))
}

/// 工作树 `dir` 里取过的子模块（有自己的 `.git`），连同它们里面的。没取的只是空目录，不算。
fn submodules(dir: &Path) -> Result<Vec<PathBuf>> {
    let out = fr_core::git::run(dir, &["ls-files", "-s", "-z"])?;
    let mut found = Vec::new();
    for entry in out.split(|b| *b == 0) {
        let Some(tab) = entry.iter().position(|b| *b == b'\t') else {
            continue;
        };
        if !entry.starts_with(b"160000 ") {
            continue;
        }
        let sub = dir.join(&*String::from_utf8_lossy(&entry[tab + 1..]));
        if sub.join(".git").exists() {
            let inner = submodules(&sub)?;
            found.push(sub);
            found.extend(inner);
        }
    }
    Ok(found)
}

/// 取过子模块的工作树，不加 `--force` git 一律不删，也不说里面有没有改动。这里替它核对：工作树、各个
/// 子模块都没有未提交的改动，子模块里没有别处找不到的提交、贮藏（子模块的仓库放在这个工作树的记录里，
/// 跟着一起没了）。没有取过的子模块是 Ok(false)，都干净、可以加 `--force` 的是 Ok(true)，不能删的是 Err
/// （原因）。
pub fn submodules_clean(dir: &Path) -> Result<bool> {
    let subs = submodules(dir)?;
    if subs.is_empty() {
        return Ok(false);
    }
    let dirty = |at: &Path| -> Result<bool> {
        Ok(
            !fr_core::git::run(at, &[&STATUS[..], &["--ignore-submodules=none"]].concat())?
                .is_empty(),
        )
    };
    for sub in &subs {
        let path = sub.strip_prefix(dir).unwrap_or(sub).to_string_lossy();
        let path = path.replace('\\', "/");
        if dirty(sub)? {
            bail!("{}", tf!("子模块 {path} 有未提交的改动", path));
        }
        let mut revs = vec!["rev-list", "--count", "HEAD", "--branches"];
        let stash = ["rev-parse", "--verify", "--quiet", "refs/stash"];
        if fr_core::git::run(sub, &stash).is_ok() {
            revs.push("refs/stash");
        }
        revs.extend(["--not", "--remotes"]);
        if String::from_utf8_lossy(&fr_core::git::run(sub, &revs)?).trim() != "0" {
            bail!("{}", tf!("子模块 {path} 中有尚未推送的提交或贮藏", path));
        }
    }
    if dirty(dir)? {
        bail!("{}", tr("工作树有未提交的改动"));
    }
    Ok(true)
}

/// 看有没有没提交的改动、没跟踪的文件。用户设了 `status.showUntrackedFiles=no` 也照样列没跟踪的：
/// 有没有东西会丢不能照它看。
const STATUS: [&str; 3] = ["status", "--porcelain", "--untracked-files=normal"];

/// `HEAD` 上有几个提交哪个分支、标签上都没有（分离了 `HEAD` 以后提交的，变基停在一半的）：删了工作树
/// 就找不到了。
fn loose_commits(dir: &Path) -> Result<u32> {
    // 还没有提交
    if fr_core::git::run(dir, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_err() {
        return Ok(0);
    }
    let args = [
        "rev-list",
        "--count",
        "HEAD",
        "--not",
        "--branches",
        "--remotes",
        "--tags",
    ];
    let out = fr_core::git::run(dir, &args)?;
    text(out).parse::<u32>().context(tr("无法读取提交数"))
}

/// 删了工作树 `dir` 不会丢东西：没有没提交的改动、没跟踪的文件，`HEAD` 上没有别处找不到的提交。
/// 会丢的、看不了的是 Err（原因）。
pub fn nothing_to_lose(dir: &Path) -> Result<()> {
    if !fr_core::git::run(dir, &STATUS)?.is_empty() {
        bail!("{}", tr("工作树有未提交的改动"));
    }
    match loose_commits(dir)? {
        0 => Ok(()),
        n => bail!(
            "{}",
            tf!("工作树中有 {n} 个提交不在任何分支上，请先为它们新建分支", n)
        ),
    }
}

/// `git worktree remove`：会丢东西的不删（[`nothing_to_lose`]，取过子模块的另外核对
/// [`submodules_clean`]）。里面的目录联接先挪开，免得 git 把它们指向的目录清空。
fn remove_tree(repo: &Path, path: &str) -> Result<()> {
    let dir = Path::new(path);
    let remove = |force: &[&str]| {
        let args = [&["worktree", "remove"], force, &[path]].concat();
        fr_core::git::run(repo, &args).map(|_| ())
    };
    // 核对不了的（目录删到一半）照 git 说的报
    if !dir.join(".git").exists() {
        return remove(&[]);
    }
    // 先核对子模块：说得出是哪一个
    let force: &[&str] = match submodules_clean(dir)? {
        true => &["--force"],
        false => &[],
    };
    nothing_to_lose(dir)?;
    let aside = crate::junction::Aside::take(dir)?;
    let removed = remove(force);
    aside.settle(removed.is_ok());
    removed
}

/// 删工作树之前记下的目录（[`guard`]）：Git 删到一半剩下的目录，得还是这个目录、里面也没有之后才写的
/// 文件，才自己删（见 [`left_over`]），免得删掉后来占了同一路径的目录。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Guard {
    id: (u64, u64),
    since: SystemTime,
}

/// 现在的目录 `path`，删之前调用。不是目录（已经没了、是链接）是 None：这时不会自己删剩下的目录。
pub fn guard(path: &str) -> Option<Guard> {
    Some(Guard {
        id: dir_id(Path::new(path))?,
        since: SystemTime::now(),
    })
}

/// 认目录用的编号：Unix 是设备号和 inode，Windows 是创建时间。
fn dir_id(dir: &Path) -> Option<(u64, u64)> {
    let meta = std::fs::symlink_metadata(dir).ok()?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((meta.dev(), meta.ino()))
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        Some((meta.creation_time(), 0))
    }
}

/// 删除工作树和它的分支。删不了的记日志，不报错。
pub fn remove(repo: &Path, path: &str, branch: Option<&str>, base: Option<&str>) {
    let guard = guard(path);
    try_remove(repo, path, branch, base, guard.as_ref(), true);
}

/// 删除工作树和它的分支，删掉了返回 true。`last`：这是最后一次尝试，删不了记日志。
/// 有没提交的改动、没跟踪的文件不删（见 [`remove_tree`]）；拒绝了（git 出错）也不改成直接删目录，
/// 下一次再试。只有 git 删到一半的（见 [`left_over`]，还得是删之前记下的 `guard` 那个目录）
/// 剩下的目录自己删。分支上有 `base` 以外的提交的留着。
pub fn try_remove(
    repo: &Path,
    path: &str,
    branch: Option<&str>,
    base: Option<&str>,
    guard: Option<&Guard>,
    last: bool,
) -> bool {
    let dir = Path::new(path);
    if dir.exists()
        && let Err(err) = remove_tree(repo, path)
        && !(guard.is_some_and(|guard| left_over(repo, dir, guard))
            && std::fs::remove_dir_all(dir).is_ok())
    {
        if last {
            crate::daemon::log(&format!("Could not delete worktree {path}: {err:#}"));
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
                    crate::daemon::log(&format!("Could not delete branch {branch}: {err:#}"));
                }
            }
            false => crate::daemon::log(&format!(
                "Could not rule out new commits on branch {branch}, keeping it"
            )),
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
/// 退干净）也照样注销这个工作树，之后再 `worktree remove` 只会说它不是工作树。要几样都对上：还是删之前
/// 记下的那个目录（`guard`），里面没有那以后才写的文件，目录里的 `.git` 没了或指的地方没了，
/// `git worktree list` 也没有它（git 出错不算）。
fn left_over(repo: &Path, dir: &Path, guard: &Guard) -> bool {
    if dir_id(dir) != Some(guard.id) || touched_since(dir, guard.since) {
        return false;
    }
    if !unlinked(dir) {
        return false;
    }
    let Ok(trees) = fr_core::worktree::read(repo) else {
        return false;
    };
    let real = std::fs::canonicalize(dir).ok();
    let path = dir.to_string_lossy();
    !trees.iter().any(|wt| {
        fr_core::worktree::same_path(&wt.path, &path)
            || (real.is_some() && std::fs::canonicalize(&wt.path).ok() == real)
    })
}

/// git 已经注销了这个工作树：目录里的 `.git` 没了，或者指的地方没了。
pub fn unlinked(dir: &Path) -> bool {
    let link = dir.join(".git");
    match std::fs::read_to_string(&link) {
        Ok(text) => (text.trim().strip_prefix("gitdir:"))
            .is_some_and(|target| !dir.join(target.trim()).exists()),
        // `.git` 是目录（不是工作树）、读不了的都不算
        Err(_) => !link.exists(),
    }
}

/// 目录里有 `since` 以后才改过的文件（不进链接；目录本身的时间删文件时会变，不看）。读不了、太多的都
/// 算有，不自己删。
fn touched_since(dir: &Path, since: SystemTime) -> bool {
    let mut stack = vec![dir.to_path_buf()];
    let mut seen = 0usize;
    while let Some(next) = stack.pop() {
        let Ok(items) = std::fs::read_dir(&next) else {
            return true;
        };
        for item in items {
            seen += 1;
            let Ok(item) = item else {
                return true;
            };
            let Ok(meta) = std::fs::symlink_metadata(item.path()) else {
                return true;
            };
            if seen > LEFTOVER_ITEMS {
                return true;
            }
            if meta.is_dir() && !meta.file_type().is_symlink() {
                stack.push(item.path());
            } else if !meta.modified().is_ok_and(|at| at <= since) {
                return true;
            }
        }
    }
    false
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
    let porcelain = fr_core::git::run(dir, &STATUS)?;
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
        loose: loose_commits(dir)?,
    })
}

/// 删掉为会话新建的工作树，分支留着。会丢东西的不删（见 [`remove_tree`]）。删完把空着的
/// `仓库.worktrees` 也删了。
pub fn remove_keep_branch(repo: &str, path: &str) -> Result<()> {
    let (root, dir) = (Path::new(repo), Path::new(path));
    if dir.exists() {
        remove_tree(root, path).with_context(|| tf!("无法删除工作树 {path}", path))?;
    }
    let _ = fr_core::git::run(root, &["worktree", "prune"]);
    if let Some(parent) = dir.parent()
        && (parent.file_name()).is_some_and(|name| name.to_string_lossy().ends_with(".worktrees"))
    {
        let _ = std::fs::remove_dir(parent);
    }
    Ok(())
}

/// 会话结束以后，为它新建的工作树按仓库的设置处理：「无改动时删除」的，不会丢东西就删掉工作树
/// （分支留着）；别的留着（要问的由界面问）。`busy`：还有别的会话开在里面，这时也留着。
pub fn after_end(store: &fr_core::store::Store, made: &Made, busy: bool) {
    let setup = store.worktree_of(&made.repo, cfg!(windows));
    if busy || setup.after != fr_core::store::AfterEnd::Clean {
        return;
    }
    match remove_keep_branch(&made.repo, &made.path) {
        Ok(()) => crate::daemon::log(&format!("Session ended, removed worktree {}", made.path)),
        Err(err) => crate::daemon::log(&format!(
            "Session ended, kept worktree {}: {err:#}",
            made.path
        )),
    }
}

/// 仓库的工作树（`worktree.list`，管理此主机里列出）：路径、分支、有几个文件没提交。
pub fn list(repo: &str) -> Result<Vec<fr_core::worktree::Row>> {
    let rows = (fr_core::worktree::read(Path::new(repo))?.into_iter())
        .filter(|tree| !tree.bare)
        .map(|tree| {
            let changed = match tree.prunable.is_some() {
                true => 0,
                false => fr_core::git::run(Path::new(&tree.path), &STATUS)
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
    (fr_core::worktree::read(Path::new(path))?.into_iter())
        .find(|tree| tree.main)
        .map(|tree| tree.path)
        .with_context(|| tf!("{path} 不在 Git 仓库中", path))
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

    #[test]
    fn 继续对话_删得只剩空目录的在里面建回来_有别的东西的不动() {
        let repo = repo("rebuild");
        let made = make(&repo.to_string_lossy(), "auto", WorktreeBase::Head, "").unwrap();
        let dir = PathBuf::from(&made.path);
        rebuild(&made, &WorktreeSetup::default()).unwrap();
        // 后台在删，目录还被占着
        git(&repo, &["worktree", "remove", "--force", &made.path]);
        git(&repo, &["branch", "-D", &made.branch]);
        std::fs::create_dir_all(&dir).unwrap();
        rebuild(&made, &WorktreeSetup::default()).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "1");
        assert!(branch_exists(&repo, &made.branch));
        git(&repo, &["worktree", "remove", "--force", &made.path]);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("left.txt"), "x").unwrap();
        assert!(rebuild(&made, &WorktreeSetup::default()).is_err());
        assert!(dir.join("left.txt").exists() && !dir.join("a.txt").exists());
        clean(&repo);
    }

    fn new(branch: &str) -> NewWorktree {
        NewWorktree {
            branch: branch.into(),
            base: WorktreeBase::Head,
        }
    }

    /// 取过子模块的工作树：都干净的照样删；子模块里有没提交的、没推送的，写明是哪个、留着。
    #[test]
    fn 取过子模块的工作树_干净的照样删_有东西的留着() {
        let root = repo("subs");
        let lib = repo("subs-lib");
        let file = ["-c", "protocol.file.allow=always"];
        let sub = |dir: &Path, args: &[&str]| git(dir, &[&file[..], args].concat());
        let from = lib.to_string_lossy().into_owned();
        sub(&root, &["submodule", "add", "-q", &from, "libs/a"]);
        git(&root, &["commit", "-q", "-m", "sub"]);
        let place = root.with_extension("worktrees");
        let path = |name: &str| place.join(name).to_string_lossy().into_owned();
        let add = |name: &str, take: bool| {
            git(&root, &["worktree", "add", "-q", &path(name), "-b", name]);
            if take {
                sub(&place.join(name), &["submodule", "update", "-q", "--init"]);
            }
        };
        let remove = |name: &str| remove_keep_branch(&root.to_string_lossy(), &path(name));
        let said = |name: &str| format!("{:#}", remove(name).unwrap_err());

        add("empty", false);
        assert!(!submodules_clean(&place.join("empty")).unwrap());
        remove("empty").unwrap();
        add("clean", true);
        assert!(submodules_clean(&place.join("clean")).unwrap());
        remove("clean").unwrap();
        assert!(!place.join("clean").exists());

        add("work", true);
        let inner = place.join("work/libs/a");
        std::fs::write(inner.join("a.txt"), "2").unwrap();
        let text = said("work");
        assert!(text.ends_with("子模块 libs/a 有未提交的改动"), "{text}");
        // 提交了、父仓库也记上了：工作树看着干净，提交只在这里有
        git(&inner, &["commit", "-qam", "work"]);
        git(&place.join("work"), &["commit", "-qam", "bump"]);
        let text = said("work");
        assert!(text.ends_with("中有尚未推送的提交或贮藏"), "{text}");
        assert!(!try_remove(&root, &path("work"), None, None, None, true));
        assert!(inner.join("a.txt").exists());
        git(&inner, &["push", "-q", "origin", "HEAD:refs/heads/work"]);
        std::fs::write(place.join("work/new.txt"), "x").unwrap();
        let text = said("work");
        assert!(text.ends_with("工作树有未提交的改动"), "{text}");
        std::fs::remove_file(place.join("work/new.txt")).unwrap();
        assert!(try_remove(&root, &path("work"), None, None, None, true));
        assert!(!place.exists(), "旁边空着的目录也删掉");
        clean(&root);
        clean(&lib);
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
        let (made, failed) = for_session(&repo, &new("kuai/feat"), &setup, &[]).unwrap();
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
        let again = for_session(&repo, &new("kuai/feat"), &setup, &[]).unwrap_err();
        assert!(again.to_string().contains("kuai/feat"), "{again:#}");
        assert!(for_session(&repo, &new("a..b"), &setup, &[]).is_err());
        assert!(for_session(&repo, &new(" "), &setup, &[]).is_err());
        // 定时任务的照旧重名加序号
        let task = make(&repo, "kuai/feat", WorktreeBase::Head, "").unwrap();
        assert_eq!(task.branch, "kuai/feat-2");
        // 推送过、本地已经删了的也算占着
        git(
            &root,
            &["update-ref", "refs/remotes/origin/nightly", "HEAD"],
        );
        let task = make(&repo, "nightly", WorktreeBase::Head, "").unwrap();
        assert_eq!(task.branch, "nightly-2");
        clean(&root);
    }

    /// 工作区的包、互相指着的包都是链接：照样是链接，指到新工作树里的那份；指到仓库外面的照原来的。
    #[test]
    fn 新工作树_拷的目录里有链接的_照样建成链接() {
        use crate::junction::tests::link;
        let root = repo("links");
        let repo = root.to_string_lossy().into_owned();
        let out = root.with_extension("outside");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("o.txt"), "outside").unwrap();
        for name in ["a", "b"] {
            let dir = root.join("packages").join(name);
            std::fs::create_dir_all(dir.join("node_modules")).unwrap();
            std::fs::write(dir.join("index.js"), name).unwrap();
        }
        git(&root, &["add", "packages"]);
        git(&root, &["commit", "-q", "-m", "packages"]);
        let packages = root.join("packages");
        let modules = root.join("node_modules");
        std::fs::create_dir_all(&modules).unwrap();
        std::fs::write(modules.join("z.js"), "z").unwrap();
        link(&modules.join("a"), &packages.join("a"));
        link(&modules.join("b"), &packages.join("b"));
        link(&modules.join("out"), &out);
        link(&modules.join("up"), &modules);
        link(
            &packages.join("a").join("node_modules").join("b"),
            &packages.join("b"),
        );
        link(
            &packages.join("b").join("node_modules").join("a"),
            &packages.join("a"),
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("../packages/a", modules.join("rel")).unwrap();
            std::os::unix::fs::symlink("../../kuaid-none/x", modules.join("far")).unwrap();
        }

        let setup = WorktreeSetup {
            copy: ["node_modules", "packages/a/node_modules"]
                .map(String::from)
                .to_vec(),
            ..WorktreeSetup::default()
        };
        let (made, failed) = for_session(&repo, &new("links"), &setup, &[]).unwrap();
        assert!(failed.is_empty(), "{failed:?}");
        let wt = PathBuf::from(&made.path);
        let is_link = |path: &str| {
            std::fs::symlink_metadata(wt.join(path)).is_ok_and(|meta| meta.file_type().is_symlink())
        };
        for path in ["a", "b", "out", "up"] {
            assert!(is_link(&format!("node_modules/{path}")), "{path}");
        }
        assert!(is_link("packages/a/node_modules/b"));
        assert!(wt.join("node_modules/z.js").is_file());
        // 在新工作树里改，链接过去看到的就是新的
        std::fs::write(wt.join("packages/a/index.js"), "new").unwrap();
        let text = |path: &str| std::fs::read_to_string(wt.join(path)).unwrap();
        assert_eq!(text("node_modules/a/index.js"), "new");
        assert_eq!(text("node_modules/up/a/index.js"), "new");
        assert_eq!(text("node_modules/out/o.txt"), "outside");
        assert_eq!(
            std::fs::read_to_string(packages.join("a/index.js")).unwrap(),
            "a"
        );
        #[cfg(unix)]
        {
            let to = |path: &str| std::fs::read_link(wt.join(path)).unwrap();
            assert_eq!(to("node_modules/rel"), Path::new("../packages/a"));
            assert_eq!(
                to("node_modules/far"),
                lexical(&root.join("../kuaid-none/x"))
            );
        }
        // 删工作树时外面的还在
        std::fs::write(wt.join("packages/a/index.js"), "a").unwrap();
        remove_keep_branch(&made.repo, &made.path).unwrap();
        assert!(out.join("o.txt").is_file() && packages.join("a/index.js").is_file());
        let _ = std::fs::remove_dir_all(&out);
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
        let (made, _) = for_session(&repo, &new("kuai/st"), &setup, &[]).unwrap();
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
        let (made, _) =
            for_session(&repo, &new("kuai/end"), &WorktreeSetup::default(), &[]).unwrap();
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
        // 用户设了不列没跟踪的文件，也不能当没有改动
        git(&root, &["config", "status.showUntrackedFiles", "no"]);
        assert_eq!(status(&made).unwrap().changed, 1);
        assert_eq!(list(&repo).unwrap()[1].changed, 1);
        after_end(&store, &made, false);
        assert!(wt.join("b.txt").is_file());
        std::fs::remove_file(wt.join("b.txt")).unwrap();
        // 分离了 HEAD 以后提交的，哪个分支上都没有：留着
        git(&wt, &["checkout", "-q", "--detach"]);
        git(&wt, &["commit", "-q", "--allow-empty", "-m", "loose"]);
        assert_eq!(status(&made).unwrap().loose, 1);
        after_end(&store, &made, false);
        assert!(wt.is_dir());
        let said = remove_keep_branch(&made.repo, &made.path).unwrap_err();
        assert!(format!("{said:#}").contains("1 个提交"), "{said:#}");
        git(&wt, &["branch", "kept"]);
        assert_eq!(status(&made).unwrap().loose, 0);
        // 里面有指向别处的目录联接：只删联接，别处的文件都在
        let out = root.with_extension("out");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("keep.txt"), "x").unwrap();
        std::fs::create_dir_all(wt.join("target")).unwrap();
        #[cfg(windows)]
        crate::junction::tests::link(&wt.join("target").join("shared"), &out);
        after_end(&store, &made, false);
        assert!(!wt.exists());
        assert_eq!(std::fs::read_to_string(out.join("keep.txt")).unwrap(), "x");
        std::fs::remove_dir_all(&out).unwrap();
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
        let (made, _) = for_session(&repo, &new("kuai/back"), &setup, &[]).unwrap();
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
    fn 同时建同名的任务工作树_各得一个() {
        let root = repo("race");
        let repo = root.to_string_lossy().into_owned();
        let made: Vec<Made> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..3)
                .map(|_| scope.spawn(|| make(&repo, "nightly-1211-0300", WorktreeBase::Head, "")))
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap().unwrap())
                .collect()
        });
        let mut branches: Vec<&str> = made.iter().map(|m| m.branch.as_str()).collect();
        branches.sort();
        assert_eq!(
            branches,
            [
                "nightly-1211-0300",
                "nightly-1211-0300-2",
                "nightly-1211-0300-3"
            ]
        );
        clean(&root);
    }

    #[test]
    fn 没设过的带上各层的_env_目录不带_清空了的不带() {
        let root = repo("env");
        std::fs::write(root.join(".gitignore"), ".env*\n!.env.example\n").unwrap();
        std::fs::write(root.join(".env.example"), "KEY=").unwrap();
        std::fs::create_dir_all(root.join("packages/a")).unwrap();
        std::fs::write(root.join("packages/a/index.js"), "1").unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "ignore"]);
        for file in [".env", ".env.local", "packages/a/.env.local"] {
            std::fs::write(root.join(file), "KEY=1").unwrap();
        }
        // 叫 .env 的虚拟环境
        std::fs::create_dir_all(root.join("packages/.env/bin")).unwrap();
        std::fs::write(root.join("packages/.env/bin/python"), "x").unwrap();
        let repo = root.to_string_lossy().into_owned();
        let new = |branch: &str| NewWorktree {
            branch: branch.into(),
            base: WorktreeBase::Head,
        };
        let (made, failed) =
            for_session(&repo, &new("feat/a"), &WorktreeSetup::default(), &[]).unwrap();
        assert!(failed.is_empty(), "{failed:?}");
        let tree = Path::new(&made.path);
        for file in [".env", ".env.local", "packages/a/.env.local"] {
            assert_eq!(std::fs::read_to_string(tree.join(file)).unwrap(), "KEY=1");
        }
        assert!(!tree.join("packages/.env").exists());
        // 拷过来的、没动过的不算产物；改过的、新写的才算
        assert!(ignored_outputs(&root, tree).unwrap().is_empty());
        std::fs::write(tree.join(".env"), "KEY=2").unwrap();
        std::fs::write(tree.join(".env.test"), "KEY=1").unwrap();
        assert_eq!(ignored_outputs(&root, tree).unwrap(), [".env", ".env.test"]);
        let bare = WorktreeSetup {
            copy: Vec::new(),
            ..WorktreeSetup::default()
        };
        let (made, _) = for_session(&repo, &new("feat/b"), &bare, &[]).unwrap();
        assert!(!Path::new(&made.path).join(".env").exists());
        clean(&root);
    }

    #[test]
    fn 被忽略的文件_缓存目录里的不算() {
        assert!(in_cache("target"));
        assert!(in_cache("web/node_modules"));
        assert!(in_cache("Build/out.bin"));
        assert!(!in_cache("out/report.md"));
        assert!(!in_cache(".env"));
        assert!(!in_cache("targets/x"));
    }

    #[test]
    fn 列出工作树_认得在不在里面() {
        let root = repo("list");
        let repo = root.to_string_lossy().into_owned();
        let (made, _) =
            for_session(&repo, &new("kuai/ls"), &WorktreeSetup::default(), &[]).unwrap();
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
