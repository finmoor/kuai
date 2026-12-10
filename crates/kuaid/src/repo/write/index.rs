//! 暂存区和提交：暂存、取消暂存、丢弃（整个文件、按块按行）、提交。

use std::collections::HashSet;

use fr_core::i18n::tr;
use fr_core::patch;
use fr_core::repo::DiffAsk;
use fr_core::write::{self as w, ApplyAction};
use serde_json::json;

use super::snap::{expand, overwrite};
use super::{Done, Fail, Run, Step, with_paths};

/// `repo.index.stage`
pub fn stage(run: &Run, ask: w::Stage) -> Done {
    let step = match &ask.paths {
        Some(paths) => with_paths(&["add", "-A"], paths)?,
        None if ask.tracked_only => Step::new(&["add", "-u"]),
        None => Step::new(&["add", "-A"]),
    };
    run.must(step)?;
    Ok(None)
}

/// `repo.index.unstage`
pub fn unstage(run: &Run, ask: w::Unstage) -> Done {
    let step = match &ask.paths {
        Some(paths) => with_paths(&["reset", "-q"], paths)?,
        None => Step::new(&["reset", "-q"]),
    };
    run.must(step)?;
    Ok(None)
}

/// `repo.index.discard`：先存一份，已跟踪的放回暂存区里的样子，未跟踪的连目录一起删。
pub fn discard(run: &Run, ask: w::Discard) -> Done {
    if ask.tracked.is_empty() && ask.untracked.is_empty() {
        return Err(Fail::Other(fr_core::tf!(
            "参数无效：{name}",
            name = "paths"
        )));
    }
    let mut files = ask.tracked.clone();
    files.extend(expand(run, &ask.untracked));
    overwrite(run, files, false, false, |run| {
        if !ask.tracked.is_empty() {
            run.must(with_paths(&["checkout", "-q"], &ask.tracked)?)?;
        }
        if !ask.untracked.is_empty() {
            // -d：未跟踪的目录在状态里是一项，要连目录一起删
            run.must(with_paths(&["clean", "-f", "-d", "-q"], &ask.untracked)?)?;
        }
        Ok(())
    })
}

/// `repo.index.apply`：重新比一遍，和显示的那份（`rev`）对上才按选中的生成补丁。
pub fn apply(run: &Run, ask: w::Apply) -> Done {
    let diff = DiffAsk {
        from: ask.from.clone(),
        paths: ask.paths.clone(),
        context: ask.context,
        ..DiffAsk::new(String::new(), ask.to.clone())
    };
    let (read, bytes) = super::super::read::diff(&run.root, &diff)
        .map_err(|err| Fail::Other(format!("{err:#}")))?;
    if read.rev != ask.rev {
        return Err(Fail::Changed(Some(tr("改动已变化，请重新选择。").into())));
    }
    // 只有一个文本文件、没有冲突的才能按块、按行做（类型改了的 git 写成两个文件）
    let files = patch::parse(&bytes);
    let file = match files.as_slice() {
        [file] if !file.hunks.is_empty() && !file.is_binary() && !file.is_combined() => file,
        _ => return Err(Fail::Other(tr("只能对整个文件操作").into())),
    };
    let reverse = ask.action != ApplyAction::Stage;
    let picked: HashSet<(usize, usize)> = ask.lines.iter().copied().collect();
    let patch = match ask.hunk {
        Some(hunk) => file.partial(reverse, |h, _| h == hunk),
        None => file.partial(reverse, |h, l| picked.contains(&(h, l))),
    };
    let Some(patch) = patch else {
        return Err(Fail::Other(tr("没有选中改动").into()));
    };
    match ask.action {
        ApplyAction::Stage | ApplyAction::Unstage => {
            run.must(Step::args(patch::apply_cached_args(reverse)).input(patch))?;
            Ok(None)
        }
        ApplyAction::Discard => {
            let path = ask.paths.first().cloned().unwrap_or_default();
            overwrite(run, vec![path], false, false, |run| {
                run.must(Step::args(patch::discard_args()).input(patch))?;
                Ok(())
            })
        }
    }
}

/// `repo.commit.create`：说明从标准输入给。
pub fn commit(run: &Run, ask: w::Commit) -> Done {
    if ask.message.trim().is_empty() {
        return Err(Fail::Other(tr("请先填写提交说明").into()));
    }
    let mut args = vec!["commit", "-F", "-"];
    if ask.amend {
        args.push("--amend");
    }
    if ask.no_verify {
        args.push("--no-verify");
    }
    run.must(Step::new(&args).input(ask.message.into_bytes()))?;
    let id = run.read(&["rev-parse", "-q", "--verify", "HEAD"])?;
    let id = String::from_utf8_lossy(&id).trim().to_string();
    Ok(Some(json!({ "id": id })))
}
