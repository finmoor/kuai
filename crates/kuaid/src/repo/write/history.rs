//! 改写历史的：合并、变基、整理提交、并入之前的提交、挑拣、还原、重置，停在一半时的继续、跳过、
//! 中止。做成了 `data.head` 是做完时的 HEAD（[`super::Job::history`]）。

use fr_core::rebase;
use fr_core::state::InProgress;
use fr_core::write as w;
use serde_json::{Value, json};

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

/// `repo.rebase`
pub fn rebase(run: &Run, ask: w::Rebase) -> Done {
    plain(&ask.onto, "onto")?;
    run.must(Step::new(&["rebase", "--autostash", &ask.onto]))?;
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
    let step = Step::args(rebase::args(&ask.base))
        .input(rebase::input(&ask.items, &ask.moved))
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
    run.must(Step::new(&rebase))?;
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
    run.must(Step::new(&["reset", "-q", mode, &ask.target]))?;
    for (name, to, from) in &ask.refs {
        run.must(Step::new(&["update-ref", name, to, from]))?;
    }
    Ok(None)
}

/// 现在停在一半的是什么：按清单停下的变基没有 `REBASE_HEAD`，看变基目录。
fn current(run: &Run) -> Option<InProgress> {
    run.in_progress()
        .or_else(|| run.rebase().map(|_| InProgress::Rebase))
}

/// `repo.op.continue`：合并是提交（`message` 不给用 git 准备的说明）。变基一并移动的分支现在在哪
/// 放进 `data.refs`。
pub fn resume(run: &Run, ask: w::Continue) -> Done {
    let paused = run.rebase();
    let now = (run.in_progress()).or_else(|| paused.as_ref().map(|_| InProgress::Rebase));
    if now != Some(ask.op) {
        return Err(Fail::Changed(None));
    }
    let step = match (ask.op, ask.message.filter(|text| !text.trim().is_empty())) {
        (InProgress::Merge, Some(message)) => {
            Step::new(&["commit", "-F", "-"]).input(message.into_bytes())
        }
        (InProgress::Merge, None) => Step::new(&["commit", "--no-edit"]),
        (op, _) => Step::new(&[op.command(), "--continue"]),
    };
    run.must(step)?;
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
pub fn skip_abort(run: &Run, op: InProgress, flag: &str) -> Done {
    if current(run) != Some(op) {
        return Err(Fail::Changed(None));
    }
    // 合并没有「跳过」
    if op == InProgress::Merge && flag == "--skip" {
        return Err(invalid("op"));
    }
    run.must(Step::new(&[op.command(), flag]))?;
    Ok(None)
}
