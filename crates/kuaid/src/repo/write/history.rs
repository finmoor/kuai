//! 改写历史的：合并、变基、整理提交、并入之前的提交、挑拣、还原、重置，停在一半时的继续、跳过、
//! 中止。做成了 `data.head` 是做完时的 HEAD（[`super::Job::history`]）。

use fr_core::rebase;
use fr_core::repo::{is_scissors, strip_conflicts};
use fr_core::state::InProgress;
use fr_core::write as w;
use serde_json::{Value, json};

use super::snap::{Way, blocked_text, replaced};
use super::{Done, Fail, Run, Step, invalid, plain};

/// 这几个引用现在指向哪：`[[引用名, 提交]]`，不存在的不列。
fn refs_now(run: &Run, names: &[String]) -> Value {
    if names.is_empty() {
        return json!([]);
    }
    let mut args = vec!["for-each-ref", "--format=%(refname) %(objectname)"];
    args.extend(names.iter().map(String::as_str));
    let out = run.read(&args).unwrap_or_default();
    let found: Vec<(String, String)> = (String::from_utf8_lossy(&out).lines())
        .filter_map(|line| line.split_once(' '))
        .map(|(name, id)| (name.to_string(), id.trim().to_string()))
        .collect();
    json!(found)
}

/// `repo.merge`：做完看是生成了提交、快进了、已经包含、停在提交前，还是压缩进了暂存区。
pub fn merge(run: &Run, ask: w::Merge) -> Done {
    if ask.rev.is_empty() {
        return Err(invalid("rev"));
    }
    let before = run.probe(&["rev-parse", "-q", "--verify", "HEAD"]);
    let mut args = vec!["merge", "--no-edit"];
    match ask.mode {
        Some(w::MergeMode::NoFf) => args.push("--no-ff"),
        Some(w::MergeMode::FfOnly) => args.push("--ff-only"),
        Some(w::MergeMode::Squash) => args.push("--squash"),
        None => {}
    }
    if ask.no_commit {
        // 只快进时没有「提交之前」可停，分支会直接挪：不做
        if ask.mode == Some(w::MergeMode::FfOnly) {
            return Err(invalid("no_commit"));
        }
        // 能快进的合并没有「提交之前」这一步，`--no-commit` 等于没说：默认做法下不让它快进，才停得下来
        if ask.mode.is_none() {
            args.push("--no-ff");
        }
        args.push("--no-commit");
    }
    // 名字以 `-` 开头（取来的标签可以这样）也不会被当成选项
    args.extend(["--", &ask.rev]);
    run.must(Step::new(&args))?;
    let result = match ask.mode {
        // 压缩合并不动 HEAD：暂存区里有东西就是放进去了
        Some(w::MergeMode::Squash) => match run.read(&["diff", "--cached", "--quiet"]) {
            Ok(_) => "up_to_date",
            Err(_) => "squashed",
        },
        _ if run.in_progress() == Some(InProgress::Merge) => "stopped",
        _ if run.probe(&["rev-parse", "-q", "--verify", "HEAD"]) == before => "up_to_date",
        _ => "merged",
    };
    Ok(Some(json!({ "result": result })))
}

/// 起变基、继续变基的一步（见 [`rebase::KEEP_LINES`]）。
fn rebasing(args: &[&str]) -> Step {
    Step::new(&[&rebase::KEEP_LINES, args].concat())
}

/// `repo.rebase`
pub fn rebase(run: &Run, ask: w::Rebase) -> Done {
    plain(&ask.onto, "onto")?;
    run.must(rebasing(&["rebase", "--autostash", &ask.onto]))?;
    Ok(None)
}

/// `repo.rebase.curate`：确认时的提交、一并移动的分支都还是那样才做。
pub fn curate(run: &Run, ask: w::Curate) -> Done {
    plain(&ask.base, "base")?;
    rebase::check(&ask.items).map_err(|problem| Fail::Other(problem.text().into()))?;
    let range = format!("{}..HEAD", ask.base);
    let listed = run.read(&["rev-list", &range, "--"])?;
    let listed: Vec<String> = (String::from_utf8_lossy(&listed).lines())
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect();
    if listed != ask.original {
        return Err(Fail::Changed(None));
    }
    // 还指着确认时的提交，也没在别的工作树里检出（那样 git 不挪它）
    for (id, name) in &ask.moved {
        plain(name, "moved")?;
        let format = "--format=%(objectname) %(worktreepath)";
        let out = run.read(&["for-each-ref", format, name])?;
        if String::from_utf8_lossy(&out).trim() != id {
            return Err(Fail::Changed(None));
        }
    }
    // 并入时要接上的说明
    let mut notes = rebase::Notes::new();
    if ask
        .items
        .iter()
        .any(|item| item.action == rebase::Action::Squash)
    {
        let args = rebase::list_args(&ask.base);
        let out = run.read(&args.iter().map(String::as_str).collect::<Vec<_>>())?;
        let listed = rebase::parse_list(&out).into_iter();
        notes = listed.map(|commit| (commit.id, commit.message)).collect();
    }
    let step = Step::args(rebase::args(&ask.base))
        .input(rebase::input(&ask.items, &ask.moved, &notes))
        .shown(rebase::shown(&ask.base));
    run.must(step)?;
    let names: Vec<String> = ask.moved.into_iter().map(|(_, name)| name).collect();
    Ok(Some(json!({ "refs": refs_now(run, &names) })))
}

/// `repo.commit.fixup`：先做一个 fixup 提交，再按 `--autosquash` 并进去；未暂存的改动由
/// `--autostash` 收起、做完放回。`target` 是最早的提交时从头变基。
pub fn fixup(run: &Run, ask: w::Fixup) -> Done {
    plain(&ask.target, "target")?;
    let fixup = format!("--fixup={}", ask.target);
    run.must(Step::new(&["commit", "-q", &fixup]))?;
    let parent = format!("{}^", ask.target);
    let base = match run.probe(&["rev-parse", "-q", "--verify", &parent]) {
        Some(_) => parent,
        None => "--root".into(),
    };
    let rebase = [
        "-c",
        "sequence.editor=true",
        "rebase",
        "-i",
        "--autosquash",
        "--autostash",
        &base,
    ];
    run.must(rebasing(&rebase))?;
    Ok(None)
}

/// `repo.cherry_pick`、`repo.revert`（`verb`）
pub fn picks(run: &Run, verb: &str, ask: w::Picks) -> Done {
    if ask.ids.is_empty() {
        return Err(invalid("ids"));
    }
    for id in &ask.ids {
        plain(id, "ids")?;
    }
    let mut args = vec![verb.to_string()];
    if verb == "revert" {
        args.push("--no-edit".into());
    }
    // 合并提交要说明相对哪个父提交：取第一个，和界面上显示的改动一致
    if ask.mainline {
        args.extend(["-m".into(), "1".into()]);
    }
    args.extend(ask.ids);
    run.must(Step::args(args))?;
    Ok(None)
}

/// `repo.reset`：带着别的分支一起挪的，先核对都在应在的位置；`update-ref` 再带上这个位置，中间被动过
/// git 就不改。
pub fn reset(run: &Run, ask: w::Reset) -> Done {
    plain(&ask.target, "target")?;
    let mode = match ask.mode {
        w::ResetMode::Soft => "--soft",
        w::ResetMode::Mixed => "--mixed",
        w::ResetMode::Hard => "--hard",
        w::ResetMode::Keep => "--keep",
    };
    for (name, to, from) in &ask.refs {
        plain(name, "refs")?;
        plain(to, "refs")?;
        plain(from, "refs")?;
    }
    // 跟着挪的分支都还在应在的位置才做
    for (name, _, from) in &ask.refs {
        if run.probe(&["rev-parse", "-q", "--verify", name]).as_deref() != Some(from.as_str()) {
            return Err(Fail::Changed(None));
        }
    }
    // --hard 会直接盖掉挡在目标里的未跟踪文件，撤销也找不回：确认框承诺保留未跟踪文件，有就不做
    if ask.mode == w::ResetMode::Hard {
        let mut blocked = replaced(run)?;
        blocked.extend((untracked_in_way(run, &ask.target)?.into_iter()).map(Way::File));
        if !blocked.is_empty() {
            return Err(Fail::Other(blocked_text(&blocked)));
        }
    }
    run.must(Step::new(&["reset", "-q", mode, &ask.target]))?;
    for (name, to, from) in &ask.refs {
        run.must(Step::new(&["update-ref", name, to, from]))?;
    }
    Ok(None)
}

/// `reset --hard` 会盖掉的未跟踪（含忽略的）文件：目标提交里有、暂存区里没有、工作区里却已经有
/// 东西的路径（现在是目录、里面都是跟踪着的不算，git 自己会换掉）；或者它的某一级上级在工作区里是没跟踪的
/// 文件（要换成目录）。
fn untracked_in_way(run: &Run, target: &str) -> Result<Vec<String>, Fail> {
    use std::collections::HashSet;
    let fold = run
        .probe(&["config", "--bool", "core.ignorecase"])
        .as_deref()
        == Some("true");
    let key = |path: &[u8]| match fold {
        true => String::from_utf8_lossy(path).to_lowercase(),
        false => String::from_utf8_lossy(path).into_owned(),
    };
    let index = run.read(&["ls-files", "-z", "--full-name"])?;
    let tracked: HashSet<String> = (index.split(|b| *b == 0))
        .filter(|path| !path.is_empty())
        .map(key)
        .collect();
    let tree = run.read(&["ls-tree", "-r", "-z", "--name-only", "--full-tree", target])?;
    let mut found = Vec::new();
    let mut checked: HashSet<&[u8]> = HashSet::new();
    for path in tree.split(|b| *b == 0).filter(|path| !path.is_empty()) {
        if tracked.contains(&key(path)) {
            continue;
        }
        let here = native(&run.root, path);
        if let Ok(meta) = std::fs::symlink_metadata(&here) {
            let known = |file: &str| tracked.contains(&key(file.as_bytes()));
            if !meta.is_dir() || strangers(&here, &String::from_utf8_lossy(path), &known) {
                found.push(String::from_utf8_lossy(path).into_owned());
            }
            continue;
        }
        // 上级目录在工作区里是个没跟踪的文件
        let mut end = path.len();
        while let Some(slash) = path[..end].iter().rposition(|b| *b == b'/') {
            let dir = &path[..slash];
            end = slash;
            if !checked.insert(dir) || tracked.contains(&key(dir)) {
                continue;
            }
            let meta = std::fs::symlink_metadata(native(&run.root, dir));
            if meta.is_ok_and(|meta| !meta.is_dir()) {
                found.push(String::from_utf8_lossy(dir).into_owned());
            }
        }
    }
    found.sort();
    found.dedup();
    Ok(found)
}

/// 目录 `dir`（仓库里的 `path`）里有没有不是 `known` 的文件；读不了的算有。目录联接不走进去，算文件。
fn strangers(dir: &std::path::Path, path: &str, known: &dyn Fn(&str) -> bool) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return true;
    };
    entries.into_iter().any(|entry| {
        entry.is_err()
            || entry.is_ok_and(|entry| {
                let path = format!("{path}/{}", entry.file_name().to_string_lossy());
                match entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    true => strangers(&entry.path(), &path, known),
                    false => !known(&path),
                }
            })
    })
}

/// git 给的路径（`/` 分隔、原样的字节）在这台主机上的位置。
pub fn native(root: &std::path::Path, path: &[u8]) -> std::path::PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        root.join(std::ffi::OsStr::from_bytes(path))
    }
    #[cfg(not(unix))]
    {
        root.join(String::from_utf8_lossy(path).as_ref())
    }
}

/// 现在停在一半的是什么：按清单停下的变基没有 `REBASE_HEAD`，看变基目录。
fn current(run: &Run) -> Option<InProgress> {
    run.in_progress()
        .or_else(|| run.rebase().map(|_| InProgress::Rebase))
}

/// 界面上看到的变基停在 `at` 这个提交上：现在不是（终端里继续、跳过到了下一个）就不做。
fn same_step(run: &Run, op: InProgress, at: Option<&str>) -> Result<(), Fail> {
    let Some(at) = at else {
        return Ok(());
    };
    let now = match op {
        InProgress::Rebase => run.rebase().and_then(|paused| paused.stopped),
        _ => None,
    };
    match now.as_deref() == Some(at) {
        true => Ok(()),
        false => Err(Fail::Changed(None)),
    }
}

/// 挑拣、还原的「继续」：说明由我们交给 `git commit`（作者 git 照 `CHERRY_PICK_HEAD` 写）。`--continue` 自己
/// 提交时写死了去掉 `#` 开头的行，只有一行 `#34 …` 的说明就空了、继续不下去。后面还有的再 `--continue`。
fn go_on(run: &Run, op: InProgress) -> Result<(), Fail> {
    let message = prepared(run).map(|text| strip_conflicts(&text));
    if let Some(message) = message.filter(|message| !message.is_empty()) {
        let args = ["commit", "--cleanup=whitespace", "-F", "-"];
        run.must(Step::new(&args).input(message.into_bytes()))?;
        let rest = run.probe(&["rev-parse", "--git-path", "sequencer"]);
        if !rest.is_some_and(|path| run.root.join(path).is_dir()) {
            return Ok(());
        }
    }
    run.must(Step::new(&[op.command(), "--continue"]))?;
    Ok(())
}

/// git 停下时准备的提交说明，原样的。
fn prepared(run: &Run) -> Option<String> {
    super::super::read::prepared(&run.root).ok().flatten()
}

/// `repo.op.continue`：合并是提交（`message` 不给用 git 准备的说明）。变基一并移动的分支现在在哪
/// 放进 `data.refs`。
pub fn resume(run: &Run, ask: w::Continue) -> Done {
    let paused = run.rebase();
    let now = (run.in_progress()).or_else(|| paused.as_ref().map(|_| InProgress::Rebase));
    if now != Some(ask.op) {
        return Err(Fail::Changed(None));
    }
    same_step(run, ask.op, ask.at.as_deref())?;
    match ask.op {
        InProgress::Merge => {
            let given = ask.message.filter(|text| !text.trim().is_empty());
            let message = given.or_else(|| {
                let text = strip_conflicts(&prepared(run)?);
                (!text.is_empty()).then_some(text)
            });
            run.must(match message {
                Some(message) => Step::new(&["commit", "-F", "-"]).input(message.into_bytes()),
                None => Step::new(&["commit", "--no-edit"]),
            })?;
        }
        InProgress::Rebase => {
            // 终端里起的变基没有剪刀线：带上的话，冲突的文件那段会留在说明里
            let text = prepared(run).unwrap_or_default();
            let bare = strip_conflicts(&text) != text.trim() && !text.lines().any(is_scissors);
            let args = ["rebase", "--continue"];
            run.must(match bare {
                true => Step::new(&args),
                false => rebasing(&args),
            })?;
        }
        op => go_on(run, op)?,
    }
    let names: Vec<String> = (paused.into_iter())
        .flat_map(|paused| paused.moved)
        .map(|(name, _)| name)
        .collect();
    match names.is_empty() {
        true => Ok(None),
        false => Ok(Some(json!({ "refs": refs_now(run, &names) }))),
    }
}

/// `repo.op.skip`、`repo.op.abort`（`flag`）
pub fn skip_abort(run: &Run, ask: w::OpState, flag: &str) -> Done {
    let op = ask.op;
    if current(run) != Some(op) {
        return Err(Fail::Changed(None));
    }
    same_step(run, op, ask.at.as_deref())?;
    // 合并没有「跳过」
    if op == InProgress::Merge && flag == "--skip" {
        return Err(invalid("op"));
    }
    run.must(Step::new(&[op.command(), flag]))?;
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 只快进又要暂不提交：快进没有提交前可停，不做。
    #[test]
    fn 只快进不能暂不提交() {
        let dir = crate::files::tests::TempDir::new();
        let ops = crate::operation::Operations::default();
        let op = ops.start("test", &["x".into()]);
        let run = Run {
            op: &op,
            item: 0,
            root: dir.0.clone(),
            env: &[],
        };
        let ask = w::Merge {
            rev: "main".into(),
            mode: Some(w::MergeMode::FfOnly),
            no_commit: true,
        };
        assert!(matches!(merge(&run, ask), Err(Fail::Other(_))));
        assert!(op.snapshot().0.items[0].steps.is_empty());
    }

    /// 跳过、中止核对变基停着的那一步：走到了别的提交（终端里继续、跳过了）就不做。
    #[test]
    fn 跳过中止核对变基停着的那一步() {
        let dir = crate::files::tests::TempDir::new();
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| fr_core::git::run(&repo, args);
        git(&["init", "-q", "-b", "main"]).unwrap();
        git(&["config", "user.name", "t"]).unwrap();
        git(&["config", "user.email", "t@example.com"]).unwrap();
        std::fs::write(repo.join("a.txt"), "0\n").unwrap();
        git(&["add", "a.txt"]).unwrap();
        git(&["commit", "-q", "-m", "base"]).unwrap();
        git(&["checkout", "-q", "-b", "side"]).unwrap();
        std::fs::write(repo.join("a.txt"), "side\n").unwrap();
        git(&["commit", "-q", "-am", "side"]).unwrap();
        git(&["checkout", "-q", "main"]).unwrap();
        std::fs::write(repo.join("a.txt"), "main\n").unwrap();
        git(&["commit", "-q", "-am", "main"]).unwrap();
        git(&["checkout", "-q", "side"]).unwrap();
        // 有冲突，停下
        let _ = git(&["rebase", "main"]);

        let ops = crate::operation::Operations::default();
        let op = ops.start("test", &["x".into()]);
        let run = Run {
            op: &op,
            item: 0,
            root: repo.clone(),
            env: &[],
        };
        let stopped = run.rebase().and_then(|paused| paused.stopped).unwrap();
        let other = w::OpState {
            op: InProgress::Rebase,
            at: Some("0".repeat(stopped.len())),
        };
        assert!(matches!(
            skip_abort(&run, other, "--abort"),
            Err(Fail::Changed(_))
        ));
        assert!(run.rebase().is_some());
        let same = w::OpState {
            op: InProgress::Rebase,
            at: Some(stopped),
        };
        assert!(skip_abort(&run, same, "--abort").is_ok());
        assert!(run.rebase().is_none());
    }

    /// 硬重置会盖掉挡路的未跟踪文件：先查出来、不做，文件都还在。
    #[test]
    fn 硬重置前查出会被覆盖的未跟踪文件() {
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
        let first = git(&["rev-parse", "HEAD"]);
        std::fs::write(repo.join("new.txt"), "tracked\n").unwrap();
        std::fs::create_dir_all(repo.join("d")).unwrap();
        std::fs::write(repo.join("d").join("x.txt"), "x\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "second"]);
        let second = git(&["rev-parse", "HEAD"]);
        git(&["reset", "-q", "--hard", &first]);
        // 目标里有、现在没跟踪的：一个同名文件、一个占了目录位置的文件；无关的未跟踪文件不算
        std::fs::write(repo.join("new.txt"), "mine\n").unwrap();
        std::fs::write(repo.join("d"), "mine\n").unwrap();
        std::fs::write(repo.join("other.txt"), "mine\n").unwrap();
        std::fs::write(repo.join("a.txt"), "changed\n").unwrap();

        let ops = crate::operation::Operations::default();
        let op = ops.start("test", &["x".into()]);
        let run = Run {
            op: &op,
            item: 0,
            root: repo.clone(),
            env: &[],
        };
        assert_eq!(untracked_in_way(&run, &second).unwrap(), ["d", "new.txt"]);
        let ask = w::Reset {
            target: second.clone(),
            mode: w::ResetMode::Hard,
            refs: Vec::new(),
        };
        assert!(matches!(reset(&run, ask), Err(Fail::Other(_))));
        assert_eq!(git(&["rev-parse", "HEAD"]), first);
        assert_eq!(
            std::fs::read_to_string(repo.join("new.txt")).unwrap(),
            "mine\n"
        );
        assert_eq!(std::fs::read_to_string(repo.join("d")).unwrap(), "mine\n");

        // 挡路的移走了：照常重置，没挡路的未跟踪文件留着
        std::fs::remove_file(repo.join("new.txt")).unwrap();
        std::fs::remove_file(repo.join("d")).unwrap();
        assert!(untracked_in_way(&run, &second).unwrap().is_empty());
        let ask = w::Reset {
            target: second.clone(),
            mode: w::ResetMode::Hard,
            refs: Vec::new(),
        };
        assert!(reset(&run, ask).is_ok());
        assert_eq!(git(&["rev-parse", "HEAD"]), second);
        assert!(repo.join("other.txt").is_file());
    }
}
