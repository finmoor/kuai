//! 引用和配置：分支、标签、贮藏、工作树、远程、作者、忽略、子模块。

use fr_core::i18n::tr;
use fr_core::write as w;
use fr_core::{refs, stash, worktree};
use serde_json::{Map, Value, json};

use super::snap::{Way, blocked_text, occupied, replaced};
use super::{Done, Fail, Run, Step, invalid, plain};

/// `stash@{n}` 这样的写法。
fn selector(value: &str) -> Result<(), Fail> {
    let n = value
        .strip_prefix("stash@{")
        .and_then(|rest| rest.strip_suffix('}'));
    match n.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
        true => Ok(()),
        false => Err(invalid("stash")),
    }
}

/// 贮藏列表。
fn stashes(run: &Run) -> Vec<refs::Stash> {
    refs::parse(&[], &run.stashes()).stashes
}

/// 一段文字里的完整提交号（40 位，SHA-256 的仓库是 64 位）。
fn object_ids(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_ascii_hexdigit())
        .filter(|word| word.len() == 40 || word.len() == 64)
}

/// 删掉贮藏列表里提交是 `commit` 的那一份，回它是不是还留在列表里。git 只认 `stash@{N}`：删之前按
/// 提交找到它现在的序号，删完看 git 报的删掉的是不是它；正好别处同时存了贮藏、删成了别的那一份，就把
/// 那一份存回去，这一份留着。
fn drop_commit(run: &Run, commit: &str) -> bool {
    let Some(found) = stashes(run).into_iter().find(|s| s.target == commit) else {
        return false;
    };
    let out = run.step(Step::new(&["stash", "drop", &found.selector]));
    if !out.ok() {
        return true;
    }
    // git 说「Dropped stash@{N} (<提交>)」，各种语言的说法里都有完整的提交号
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    match object_ids(&said).next() {
        Some(dropped) if dropped == commit => false,
        Some(other) => {
            let subject = run
                .read(&["log", "-1", "--format=%s", other])
                .unwrap_or_default();
            let subject = String::from_utf8_lossy(&subject).trim().to_string();
            run.step(Step::new(&["stash", "store", "-m", &subject, other]));
            true
        }
        None => stashes(run).iter().any(|s| s.target == commit),
    }
}

/// 先把工作区的改动贮藏起来（说明里带记号，放回时按它找，不会弹出别的贮藏），做 `step`，做完放回去
/// （没做成也放回去）。按提交放回（`stash apply <提交>`），带 `--index` 让暂存的还是暂存的；放回了
/// 再从列表里删掉，冲突时留着。结果见 [`w::Checkout`]；没做成时放回的结果接在 git 的报错后面。
fn stashed(run: &Run, label: &str, step: Step) -> Done {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let marker = format!("kuai-{millis}");
    let message = fr_core::tf!("{label}前自动贮藏（{marker}）", label, marker = &marker);
    let save = Step::args(stash::push_args(Some(&message), true));
    push_stash(run, save, replaced(run)?, true)?;
    let out = run.step(step);
    let Some(commit) = (stashes(run).into_iter())
        .find(|s| s.message.contains(&marker))
        .map(|s| s.target)
    else {
        // 没贮藏下来东西（比如只有子模块里的改动）：就当没贮藏过
        return match out.ok() {
            true => Ok(None),
            false => Err(Fail::Step),
        };
    };
    let mut applied = run.step(Step::new(&["stash", "apply", "--index", &commit]));
    let mut unstaged = false;
    // 暂存区放不回去（git 说 Try without --index，这时它什么都没动）：改用不带 --index 的，改动都
    // 放回工作区，不再分暂存和未暂存
    if !applied.ok() && applied.stderr.contains("--index") {
        applied = run.step(Step::new(&["stash", "apply", &commit]));
        unstaged = true;
    }
    let kept = applied.ok() && drop_commit(run, &commit);
    if !out.ok() {
        let text = out.text();
        let mut text = match applied.ok() {
            true => fr_core::tf!("{text}\n\n改动已恢复到工作区。", text),
            false => fr_core::tf!(
                "{text}\n\n恢复改动失败，仍保留在侧栏「贮藏」中：\n{pop}",
                text,
                pop = applied.text()
            ),
        };
        if unstaged && applied.ok() {
            text.push('\n');
            text.push_str(tr("原暂存改动已恢复到工作区，未重新暂存。"));
        }
        if kept {
            text.push('\n');
            text.push_str(tr("改动已恢复，自动贮藏删除失败。请在侧栏删除。"));
        }
        return Err(Fail::Other(text));
    }
    let mut data = Map::new();
    let restore = match (applied.ok(), unstaged) {
        (false, _) => "conflict",
        (true, true) => "unstaged",
        (true, false) => "done",
    };
    data.insert("restore".into(), json!(restore));
    if !applied.ok() {
        data.insert("error".into(), json!(applied.text()));
    }
    if kept {
        data.insert("kept".into(), json!(true));
    }
    Ok(Some(Value::Object(data)))
}

/// 贮藏的头：最新那一条的提交。
fn top_stash(run: &Run) -> Option<String> {
    run.probe(&["rev-parse", "-q", "--verify", "refs/stash"])
}

/// 贮藏（`git stash push`）。git 先存好、再清工作区：清到一半停下的（Windows 上有文件正被别的程序占着），
/// 存下的那份还在列表里，工作区里的没跟踪的文件却少了一部分。这时放回原样再报错（见 [`unstash`]）。
///
/// `blocked`：要清的文件里位置被占着的（[`occupied`]）。`untracked`（没跟踪的一起存）时占着的目录、文件也
/// 存下了，只有目录联接还不行：git 会走进去清空它指向的目录。
fn push_stash(run: &Run, step: Step, mut blocked: Vec<Way>, untracked: bool) -> Result<(), Fail> {
    blocked.retain(|way| !untracked || matches!(way, Way::Junction(_)));
    if !blocked.is_empty() {
        return Err(Fail::Other(blocked_text(&blocked)));
    }
    let before = top_stash(run);
    let out = run.step(step);
    if out.ok() {
        return Ok(());
    }
    let Some(saved) = top_stash(run).filter(|top| before.as_ref() != Some(top)) else {
        return Err(Fail::Step);
    };
    let text = out.text();
    Err(Fail::Other(
        match unstash(run, &saved) && !drop_commit(run, &saved) {
            true => fr_core::tf!("{text}\n\n改动已恢复到工作区。", text),
            false => fr_core::tf!("{text}\n\n改动保留在侧栏「贮藏」中。", text),
        },
    ))
}

/// 清工作区清到一半停下的：把存下的那份 `saved` 里、工作区已经没了的没跟踪的文件放回来（还在的不动）。
/// 工作区、暂存区和贮藏之前一样了是 true。
fn unstash(run: &Run, saved: &str) -> bool {
    let untracked = format!("{saved}^3");
    if run
        .probe(&["rev-parse", "-q", "--verify", &untracked])
        .is_some()
    {
        let Some(index) = run.probe(&["rev-parse", "--git-path", "kuai-untracked"]) else {
            return false;
        };
        let index = run.root.join(index);
        let with = |args: &[&str]| run.read_with_index(&index, args);
        // 已经有的 checkout-index 不盖，也因此以 1 退出：成没成看下面
        let read = with(&["read-tree", &untracked]).is_ok();
        let _ = with(&["checkout-index", "-a", "-q"]);
        let _ = std::fs::remove_file(&index);
        let names = run.read(&[
            "ls-tree",
            "-r",
            "-z",
            "--name-only",
            "--full-tree",
            &untracked,
        ]);
        let back = names.is_ok_and(|names| {
            (names.split(|b| *b == 0))
                .filter(|name| !name.is_empty())
                .all(|name| {
                    super::history::native(&run.root, name)
                        .symlink_metadata()
                        .is_ok()
                })
        });
        if !read || !back {
            return false;
        }
    }
    run.read(&["diff", "--quiet", saved]).is_ok()
        && run
            .read(&["diff", "--cached", "--quiet", &format!("{saved}^2")])
            .is_ok()
}

/// 切换到 `target`（见 [`w::Checkout`]），不带贮藏。
fn checkout_step(ask: &w::Checkout) -> Result<Step, Fail> {
    plain(&ask.target, "target")?;
    Ok(match (&ask.track, ask.detach) {
        (Some(track), _) => {
            plain(track, "track")?;
            Step::new(&["checkout", "-q", "-b", &ask.target, "--track", track])
        }
        (None, true) => Step::new(&["checkout", "-q", "--detach", &ask.target]),
        (None, false) => Step::new(&["checkout", "-q", &ask.target, "--"]),
    })
}

/// `repo.branch.checkout`
pub fn checkout(run: &Run, ask: w::Checkout) -> Done {
    let step = checkout_step(&ask)?;
    let label = match (&ask.track, ask.detach) {
        (_, true) => tr("检出"),
        _ => tr("切换分支"),
    };
    match ask.stash {
        true => stashed(run, label, step),
        false => run.must(step).map(|_| None),
    }
}

/// `repo.branch.create`
pub fn branch_create(run: &Run, ask: w::BranchCreate) -> Done {
    plain(&ask.name, "name")?;
    let mut args = match ask.checkout {
        true => vec!["checkout", "-q", "-b", &ask.name],
        false => vec!["branch", &ask.name],
    };
    if let Some(start) = &ask.start {
        plain(start, "start")?;
        args.push(start);
    }
    let step = Step::new(&args);
    match ask.stash && ask.checkout {
        true => stashed(run, tr("新建分支"), step),
        false => run.must(step).map(|_| None),
    }
}

/// `repo.branch.rename`
pub fn branch_rename(run: &Run, ask: w::BranchRename) -> Done {
    plain(&ask.from, "from")?;
    plain(&ask.to, "to")?;
    run.must(Step::new(&["branch", "-m", &ask.from, &ask.to]))?;
    Ok(None)
}

/// 名字列表放在 `--` 后面。
fn names_after(base: &[&str], names: &[String]) -> Result<Step, Fail> {
    if names.is_empty() {
        return Err(invalid("names"));
    }
    for name in names {
        plain(name, "names")?;
    }
    let mut args: Vec<String> = base.iter().map(|arg| arg.to_string()).collect();
    args.push("--".into());
    args.extend(names.iter().cloned());
    Ok(Step::args(args))
}

/// `repo.branch.delete`：不 `force` 时只删已经合并的，git 不肯删的以它的原话失败。
pub fn branch_delete(run: &Run, ask: w::Names) -> Done {
    let flag = if ask.force { "-D" } else { "-d" };
    run.must(names_after(&["branch", flag], &ask.names)?)?;
    Ok(None)
}

/// `repo.branch.upstream`
pub fn upstream(run: &Run, ask: w::Upstream) -> Done {
    plain(&ask.upstream, "upstream")?;
    let set = format!("--set-upstream-to={}", ask.upstream);
    run.must(Step::new(&["branch", &set]))?;
    Ok(None)
}

/// `repo.tag.create`
pub fn tag_create(run: &Run, ask: w::TagCreate) -> Done {
    plain(&ask.name, "name")?;
    plain(&ask.target, "target")?;
    if let Some(remote) = &ask.push {
        plain(remote, "push")?;
    }
    let step = match ask.message.as_deref().filter(|m| !m.is_empty()) {
        Some(message) => Step::new(&["tag", "-a", "-m", message, &ask.name, &ask.target]),
        None => Step::new(&["tag", &ask.name, &ask.target]),
    };
    run.must(step)?;
    if let Some(remote) = &ask.push {
        let tag = format!("refs/tags/{}", ask.name);
        run.must(Step::new(&["push", "--progress", "--", remote, &tag]).net())?;
    }
    Ok(None)
}

/// `repo.tag.delete`
pub fn tag_delete(run: &Run, ask: w::Names) -> Done {
    run.must(names_after(&["tag", "-d"], &ask.names)?)?;
    Ok(None)
}

/// 按文件贮藏时，git 自己也把路径写在命令行上起子进程，太长的（Windows）做到一半才失败、工作区没清。所以
/// 太长时，里面的改动全选了的目录只给目录名；还是太长就不做。
fn shorten(run: &Run, paths: &[String], untracked: bool) -> Result<Vec<String>, Fail> {
    /// Windows 的命令行上限约 32K 个字，git 每个路径前面还要加 `:(literal)`
    const MOST: usize = 24 * 1024;
    let long = |paths: &[String]| {
        cfg!(windows) && paths.iter().map(|path| path.len() + 13).sum::<usize>() > MOST
    };
    if !long(paths) {
        return Ok(paths.to_vec());
    }
    let mut changed = run.read(&["diff", "--name-only", "--no-renames", "-z", "HEAD"])?;
    if untracked {
        changed.extend(run.read(&["ls-files", "-o", "--exclude-standard", "-z", "--full-name"])?);
    }
    let changed = String::from_utf8_lossy(&changed);
    let short = by_dir(paths, changed.split('\0').filter(|path| !path.is_empty()));
    match long(&short) {
        true => Err(Fail::Other(
            tr("所选文件过多，超出 Windows 的命令行长度，操作未执行。请减少所选文件，或贮藏全部改动。").into(),
        )),
        false => Ok(short),
    }
}

/// `paths` 里，改动（`changed`）全在里面的目录换成目录名，取最靠上的。
fn by_dir<'a>(paths: &[String], changed: impl Iterator<Item = &'a str>) -> Vec<String> {
    use std::collections::{BTreeSet, HashSet};
    // 上级目录，从里往外；`a/b/` 这样写的目录从 `a` 起
    fn above(path: &str) -> impl Iterator<Item = &str> {
        let path = path.trim_end_matches('/');
        (path.rmatch_indices('/')).map(move |(at, _)| &path[..at])
    }
    let picked: HashSet<&str> = paths
        .iter()
        .map(|path| path.trim_end_matches('/'))
        .collect();
    let left = changed
        .filter(|path| !picked.contains(path) && !above(path).any(|dir| picked.contains(dir)));
    let mixed: HashSet<&str> = left.flat_map(above).collect();
    let short: BTreeSet<&str> = (paths.iter())
        .map(|path| (above(path).filter(|dir| !mixed.contains(dir)).last()).unwrap_or(path))
        .collect();
    short.into_iter().map(String::from).collect()
}

/// `repo.stash.push`
pub fn stash_push(run: &Run, ask: w::StashPush) -> Done {
    let message = ask.message.as_deref().filter(|m| !m.is_empty());
    let args = match (&ask.paths, ask.mode) {
        (Some(paths), _) => {
            super::check_paths(paths)?;
            let short = shorten(run, paths, ask.include_untracked)?;
            let paths: Vec<&str> = short.iter().map(String::as_str).collect();
            stash::push_paths_args(message, ask.include_untracked, &paths)
        }
        (None, Some(mode)) => stash::push_mode_args(message, ask.include_untracked, mode),
        (None, None) => stash::push_args(message, ask.include_untracked),
    };
    // 没有改动时 git 也成功退出，只在输出里说（跟着系统语言）：看贮藏的头变没变
    let before = top_stash(run);
    let blocked = match (&ask.paths, ask.mode) {
        (Some(paths), _) => occupied(run, paths),
        // 只动暂存了的
        (None, Some(stash::Mode::Staged)) => Vec::new(),
        (None, _) => replaced(run)?,
    };
    push_stash(run, Step::args(args), blocked, ask.include_untracked)?;
    Ok(Some(json!({ "saved": top_stash(run) != before })))
}

/// `repo.stash.apply`、`repo.stash.pop`、`repo.stash.drop`
pub fn stash_one(run: &Run, verb: &str, ask: w::StashTarget) -> Done {
    selector(&ask.stash)?;
    run.must(Step::new(&["stash", verb, &ask.stash]))?;
    Ok(None)
}

/// `repo.stash.rename`：换成新说明的一份，放在最前面。先存新的、再删旧的，中途失败最多多出一份，不会让
/// 贮藏从列表里消失。只有最前面那条反过来：git 发现头没变就不存，得先删掉，存不进去的照原来的说明放回。
pub fn stash_rename(run: &Run, ask: w::StashRename) -> Done {
    selector(&ask.stash)?;
    // 没有这一条了：当作确认期间变了
    let old = (stashes(run).into_iter())
        .find(|stash| stash.selector == ask.stash)
        .ok_or(Fail::Changed(None))?;
    let target = old.target.as_str();
    let store = |message: &str| run.step(Step::new(&["stash", "store", "-m", message, target]));
    if top_stash(run).as_deref() == Some(target) {
        // 列表里有两份一样的时，另一份会顶到最前面，也删掉：反正存回去的是同一个
        while top_stash(run).as_deref() == Some(target) {
            if drop_commit(run, target) {
                return Err(Fail::Changed(None));
            }
        }
        if !store(&ask.message).ok() {
            let _ = store(&old.message);
            return Err(Fail::Step);
        }
        return Ok(None);
    }
    if !store(&ask.message).ok() {
        return Err(Fail::Step);
    }
    // 旧的往后挪了一位；别处同时动过贮藏的不碰，免得删错
    let same: Vec<_> = (stashes(run).into_iter())
        .filter(|stash| stash.target == target)
        .collect();
    let [_, .., last] = same.as_slice() else {
        return Ok(None);
    };
    run.must(Step::new(&["stash", "drop", "-q", &last.selector]))?;
    Ok(None)
}

/// `repo.stash.branch`
pub fn stash_branch(run: &Run, ask: w::StashBranch) -> Done {
    selector(&ask.stash)?;
    plain(&ask.branch, "branch")?;
    run.must(Step::new(&["stash", "branch", &ask.branch, &ask.stash]))?;
    Ok(None)
}

/// `repo.worktree.create`：位置、基准放在 `--` 后面。
pub fn worktree_create(run: &Run, ask: w::WorktreeCreate) -> Done {
    if ask.path.is_empty() {
        return Err(invalid("path"));
    }
    let checkout = match (&ask.new_branch, &ask.branch) {
        (Some(name), _) => {
            plain(name, "new_branch")?;
            worktree::Checkout::NewBranch {
                name,
                base: ask.base.as_deref().unwrap_or_default(),
            }
        }
        (None, Some(branch)) => worktree::Checkout::Branch(branch),
        (None, None) => {
            return Err(invalid("branch"));
        }
    };
    run.must(Step::args(worktree::add_args(&ask.path, checkout)))?;
    // 建在哪：照 git 列出来的写法（填的可能是相对路径）
    let branch = ask.new_branch.as_ref().or(ask.branch.as_ref());
    let nul = worktree::has_nul(fr_core::git::local_version());
    let (_, out, _) = run.raw(&worktree::list_args(nul), None);
    let made = (worktree::parse(&out, nul).into_iter())
        .find(|tree| tree.branch.as_ref() == branch)
        .map(|tree| tree.path);
    Ok(made.map(|path| json!({ "path": path })))
}

/// `repo.worktree.delete`
pub fn worktree_delete(run: &Run, ask: w::WorktreeDelete) -> Done {
    let dir = run.root.join(&ask.path);
    let failed = |err: anyhow::Error| Fail::Other(format!("{err:#}"));
    let mut force = ask.force;
    // 目录删了一半、不是工作树的，核对不了：照 git 说的报
    let there = dir.join(".git").exists();
    if there && !force {
        // 取过子模块的，不加 --force git 一律不删：核对过没有会丢的才加
        force = crate::worktree::submodules_clean(&dir).map_err(failed)?;
        crate::worktree::nothing_to_lose(&dir).map_err(failed)?;
    }
    let remove = Step::args(worktree::remove_args(&ask.path, force));
    if !there {
        return run.must(remove).map(|_| None);
    }
    let aside = crate::junction::Aside::take(&dir).map_err(failed)?;
    let out = run.step(remove);
    aside.settle(out.ok());
    match out.ok() {
        true => Ok(None),
        false => Err(Fail::Step),
    }
}

/// `repo.worktree.prune`
pub fn worktree_prune(run: &Run) -> Done {
    run.must(Step::args(worktree::prune_args()))?;
    Ok(None)
}

/// `repo.worktree.lock`
pub fn worktree_lock(run: &Run, ask: w::WorktreeLock) -> Done {
    run.must(Step::args(worktree::lock_args(&ask.path, ask.lock)))?;
    Ok(None)
}

/// `repo.remote.create`
pub fn remote_create(run: &Run, ask: w::RemoteCreate) -> Done {
    plain(&ask.name, "name")?;
    plain(&ask.url, "url")?;
    run.must(Step::new(&["remote", "add", &ask.name, &ask.url]))?;
    if ask.fetch {
        run.must(Step::new(&["fetch", "--progress", &ask.name]).net())?;
    }
    Ok(None)
}

/// `repo.remote.update`
pub fn remote_update(run: &Run, ask: w::RemoteUpdate) -> Done {
    plain(&ask.name, "name")?;
    plain(&ask.url, "url")?;
    run.must(Step::new(&["remote", "set-url", "--", &ask.name, &ask.url]))?;
    if ask.clear_push {
        let key = format!("remote.{}.pushurl", ask.name);
        run.must(Step::new(&["config", "--unset-all", &key]))?;
    }
    Ok(None)
}

/// `repo.remote.delete`
pub fn remote_delete(run: &Run, ask: w::Name) -> Done {
    plain(&ask.name, "name")?;
    run.must(Step::new(&["remote", "remove", &ask.name]))?;
    Ok(None)
}

/// `repo.ident.set`
pub fn ident_set(run: &Run, ask: w::IdentSet) -> Done {
    let scope: &[&str] = if ask.global { &["--global"] } else { &[] };
    for (key, value) in [("user.name", &ask.name), ("user.email", &ask.email)] {
        let mut args = vec!["config"];
        args.extend(scope);
        args.extend([key, value.as_str()]);
        run.must(Step::new(&args))?;
    }
    Ok(None)
}

/// `repo.ignore.add`
pub fn ignore_add(run: &Run, ask: w::IgnoreAdd) -> Done {
    if ask.path.is_empty() {
        return Err(invalid("path"));
    }
    let result = fr_core::ignore::append(&run.root, &ask.path);
    run.record(fr_core::ignore::shown(&ask.path), result.clone().err());
    result.map(|()| None).map_err(|_| Fail::Step)
}

/// `repo.submodule.update`
pub fn submodule_update(run: &Run, ask: w::SubmoduleUpdate) -> Done {
    let mut args = vec!["submodule", "update", "--init", "--recursive", "--progress"];
    if let Some(path) = &ask.path {
        args.extend(["--", path.as_str()]);
    }
    run.must(Step::new(&args).net())?;
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 改动全选了的目录只给目录名() {
        let list = |text: &str| -> Vec<String> { text.split(' ').map(String::from).collect() };
        let short = |paths: &str, changed: &str| by_dir(&list(paths), changed.split(' ')).join(" ");
        assert_eq!(short("a/x a/b/y c", "a/x a/b/y c d"), "a c");
        // 有一个没选：它上面的几级都不能整个给
        assert_eq!(short("a/x a/b/y a/b/z", "a/x a/b/y a/b/z a/w"), "a/b a/x");
        // 列表里本来就是目录的（没跟踪的）
        assert_eq!(short("a/n/ a/x", "a/n/1 a/n/2 a/x"), "a");
        assert_eq!(short("a/n/", "a/n/1 a/n/2 a/x"), "a/n/");
    }

    #[test]
    fn 认出文字里的提交号() {
        let id = "0123456789abcdef0123456789abcdef01234567";
        let said = format!("Dropped stash@{{1}} ({id})");
        assert_eq!(object_ids(&said).collect::<Vec<_>>(), [id]);
        assert_eq!(object_ids("丢弃了 stash@{0}（abc）").count(), 0);
    }

    #[test]
    fn 按提交删掉贮藏() {
        let dir = crate::files::tests::TempDir::new();
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let out = fr_core::git::run(&repo, args).unwrap();
            String::from_utf8_lossy(&out).trim().to_string()
        };
        git(&["init", "-q"]);
        git(&["config", "user.name", "t"]);
        git(&["config", "user.email", "t@example.com"]);
        std::fs::write(repo.join("a.txt"), "1\n").unwrap();
        git(&["add", "a.txt"]);
        git(&["commit", "-q", "-m", "first"]);
        std::fs::write(repo.join("a.txt"), "2\n").unwrap();
        git(&["stash", "push", "-q", "-m", "auto kuai-1"]);
        let ours = git(&["rev-parse", "stash@{0}"]);
        // 之后别处又存了一份：要删的挪到了 stash@{1}
        std::fs::write(repo.join("a.txt"), "3\n").unwrap();
        git(&["stash", "push", "-q", "-m", "manual"]);
        let theirs = git(&["rev-parse", "stash@{0}"]);
        let ops = crate::operation::Operations::default();
        let op = ops.start("test", &["x".into()]);
        let run = Run {
            op: &op,
            item: 0,
            root: repo.clone(),
            env: &[],
        };
        assert!(!drop_commit(&run, &ours));
        assert_eq!(git(&["rev-parse", "stash@{0}"]), theirs);
        assert_eq!(git(&["stash", "list"]).lines().count(), 1);
        // 已经不在列表里的：什么都不做
        assert!(!drop_commit(&run, &ours));
        assert_eq!(git(&["stash", "list"]).lines().count(), 1);
    }

    #[test]
    fn 名字和贮藏编号的写法() {
        assert!(plain("main", "name").is_ok());
        assert!(plain("-f", "name").is_err());
        assert!(plain("", "name").is_err());
        assert!(plain("a\nb", "name").is_err());
        assert!(selector("stash@{0}").is_ok());
        assert!(selector("stash@{12}").is_ok());
        for bad in ["stash@{}", "stash@{-1}", "stash@{1", "--index", "HEAD"] {
            assert!(selector(bad).is_err(), "{bad}");
        }
    }
}
