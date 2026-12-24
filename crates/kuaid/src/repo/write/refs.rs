//! 引用和配置：分支、标签、贮藏、工作树、远程、作者、忽略、子模块。

use fr_core::i18n::tr;
use fr_core::write as w;
use fr_core::{refs, stash, worktree};
use serde_json::{Map, Value, json};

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
    run.must(Step::args(stash::push_args(Some(&message), true)))?;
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

/// `repo.stash.push`
pub fn stash_push(run: &Run, ask: w::StashPush) -> Done {
    let message = ask.message.as_deref().filter(|m| !m.is_empty());
    let args = match (&ask.paths, ask.mode) {
        (Some(paths), _) => {
            let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
            stash::push_paths_args(message, ask.include_untracked, &paths)
        }
        (None, Some(mode)) => stash::push_mode_args(message, ask.include_untracked, mode),
        (None, None) => stash::push_args(message, ask.include_untracked),
    };
    // 没有改动时 git 也成功退出，只在输出里说（跟着系统语言）：看贮藏的头变没变
    let top = || {
        run.read(&["rev-parse", "-q", "--verify", "refs/stash"])
            .ok()
    };
    let before = top();
    run.must(Step::args(args))?;
    Ok(Some(json!({ "saved": top() != before })))
}

/// `repo.stash.apply`、`repo.stash.pop`、`repo.stash.drop`
pub fn stash_one(run: &Run, verb: &str, ask: w::StashTarget) -> Done {
    selector(&ask.stash)?;
    run.must(Step::new(&["stash", verb, &ask.stash]))?;
    Ok(None)
}

/// `repo.stash.rename`：先存新的、再删旧的，中途失败最多多出一份，不会让贮藏从列表里消失。新的压在
/// 最前面，旧的往后挪一位。
pub fn stash_rename(run: &Run, ask: w::StashRename) -> Done {
    selector(&ask.stash)?;
    let n: usize =
        (ask.stash["stash@{".len()..ask.stash.len() - 1].parse()).map_err(|_| invalid("stash"))?;
    // 没有这一条了：当作确认期间变了
    let target =
        (run.probe(&["rev-parse", "-q", "--verify", &ask.stash])).ok_or(Fail::Changed(None))?;
    run.must(Step::new(&["stash", "store", "-m", &ask.message, &target]))?;
    let old = format!("stash@{{{}}}", n + 1);
    run.must(Step::new(&["stash", "drop", "-q", &old]))?;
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
    // 取过子模块的，不加 --force git 一律不删：核对过没有会丢的才加
    let force = ask.force
        || match crate::worktree::submodules_clean(&run.root.join(&ask.path)) {
            Ok(clean) => clean,
            Err(err) => return Err(Fail::Other(format!("{err:#}"))),
        };
    run.must(Step::args(worktree::remove_args(&ask.path, force)))?;
    Ok(None)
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
