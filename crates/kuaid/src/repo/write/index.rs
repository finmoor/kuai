//! 暂存区和提交：暂存、取消暂存、丢弃（整个文件、按块按行）、提交。

use std::collections::HashSet;

use fr_core::i18n::tr;
use fr_core::patch;
use fr_core::repo::DiffAsk;
use fr_core::write::{self as w, ApplyAction};
use serde_json::json;

use super::snap::{expand, overwrite};
use super::{Done, Fail, Run, Step, check_paths, clean_steps, with_paths};

/// `repo.index.stage`。全部暂存（不给 `paths`）不带冲突的文件：暂存它等于标记为已解决，带着冲突标记
/// 提交进去就坏了。界面上的列表最多两万条，冲突在后面时界面看不见，这里按完整的状态排除。
pub fn stage(run: &Run, ask: w::Stage) -> Done {
    let step = match &ask.paths {
        Some(paths) => with_paths(&["add", "-A"], paths)?,
        None => {
            let all = if ask.tracked_only { "-u" } else { "-A" };
            let conflicts = names(run, &["diff", "--name-only", "--diff-filter=U", "-z"])?;
            if conflicts.is_empty() {
                Step::new(&["add", all])
            } else {
                // 名字认不全的排除不了：不做，免得把它当成已解决暂存进去
                check_paths(&conflicts)?;
                // 把要暂存的一个个列出来：git add -u 不管 `:(exclude)`，冲突的照样暂存
                let mut paths = names(run, &["diff", "--name-only", "--no-renames", "-z"])?;
                if !ask.tracked_only {
                    paths.extend(names(run, &["ls-files", "-o", "--exclude-standard", "-z"])?);
                }
                paths.retain(|path| !conflicts.contains(path));
                if paths.is_empty() {
                    return Ok(None);
                }
                with_paths(&["add", all], &paths)?
            }
        }
    };
    run.must(step)?;
    Ok(None)
}

/// 一条输出以 NUL 分隔的文件名的 git（`-z`）读出的文件名。
fn names(run: &Run, args: &[&str]) -> Result<Vec<String>, Fail> {
    let out = run.read(args)?;
    Ok((out.split(|b| *b == 0))
        .filter(|name| !name.is_empty())
        .map(|name| String::from_utf8_lossy(name).into_owned())
        .collect())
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
    // 各步先备齐（参数不对的这时就报），再动文件
    let checkout = match ask.tracked.is_empty() {
        true => None,
        false => Some(with_paths(&["checkout", "-q"], &ask.tracked)?),
    };
    // -d：未跟踪的目录在状态里是一项，要连目录一起删
    let clean = match ask.untracked.is_empty() {
        true => Vec::new(),
        false => clean_steps(&["-f", "-d", "-q"], &ask.untracked)?,
    };
    let mut files = ask.tracked.clone();
    let untracked = expand(run, &ask.untracked);
    // 里面是另一个仓库的，git clean 跳过不删，也不说
    if let Some(inner) = untracked.iter().find(|path| path.ends_with('/')) {
        let path = inner.trim_end_matches('/');
        return Err(Fail::Other(fr_core::tf!(
            "{path} 是另一个 Git 仓库，请自行删除。",
            path
        )));
    }
    files.extend(untracked);
    overwrite(run, files, false, false, |run| {
        if let Some(step) = checkout {
            run.must(step)?;
        }
        for step in clean {
            run.must(step)?;
        }
        Ok(())
    })
}

/// `repo.index.apply`：重新比一遍，和显示的那份（`rev`）对上才按选中的生成补丁。
pub fn apply(run: &Run, ask: w::Apply) -> Done {
    // 和看的时候一样的上限：看得到的改动按行做时重读出来也是完整的
    let diff = DiffAsk {
        from: ask.from.clone(),
        paths: ask.paths.clone(),
        // 没有上下文的补丁对不准位置
        context: ask.context.map(|lines| lines.max(1)),
        max_bytes: Some(fr_core::repo::PATCH_VIEW_MAX),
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
        return Err(Fail::Other(tr("未选中改动").into()));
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
