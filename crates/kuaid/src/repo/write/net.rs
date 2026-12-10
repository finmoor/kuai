//! 联网的写：获取、拉取、快进别的分支、推送、克隆。联网的那步可以取消；要密码时问发起的客户端
//! （后台的获取不问，要密码的算失败）。

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use fr_core::i18n::tr;
use fr_core::operation::ItemState;
use fr_core::{pull, tf, write as w};
use serde_json::json;

use super::{Done, Fail, Run, Step, invalid, plain};
use crate::operation::Op;

/// `repo.remote.fetch`。
pub fn fetch(run: &Run, ask: w::Fetch) -> Done {
    let mut args: Vec<String> = Vec::new();
    if ask.background {
        args.extend(fr_core::askpass::NO_PROMPT.map(String::from));
    }
    let shown = if ask.background {
        "--quiet"
    } else {
        "--progress"
    };
    args.extend(["fetch".into(), shown.into()]);
    if ask.prune {
        args.push("--prune".into());
    }
    match &ask.remote {
        Some(remote) => {
            plain(remote, "remote")?;
            args.extend(["--".into(), remote.clone()]);
        }
        None => args.push("--all".into()),
    }
    run.must(Step::args(args).net())?;
    Ok(None)
}

/// `repo.branch.pull`：先获取（联网，可以取消），再照方式并进来（不联网，见 [`pull`]）。
pub fn pull(run: &Run, ask: w::Pull) -> Done {
    let Some(branch) = run.probe(&["symbolic-ref", "-q", "--short", "HEAD"]) else {
        return Err(Fail::Other(
            tr("处于分离的 HEAD 状态，请先切换到分支。").into(),
        ));
    };
    if let Some(upstream) = &ask.upstream {
        plain(upstream, "upstream")?;
        let set = format!("--set-upstream-to={upstream}");
        run.must(Step::args(vec!["branch".into(), set]))?;
    }
    // 什么都没配时 git config 以 1 退出：按空的算
    let (_, config, _) = run.raw(&pull::config_args(), None);
    let finish = match ask.mode {
        Some(w::PullMode::FfOnly) => pull::Finish::FfOnly,
        Some(w::PullMode::Rebase) => pull::decide(&config, &branch, true),
        None => pull::decide(&config, &branch, false),
    };
    run.must(Step::args(pull::fetch_args()).net())?;
    if !matches!(finish, pull::Finish::Rebase { .. }) && !fetch_head_merges(run) {
        return Err(Fail::Other(tr("未找到远程的上游分支，未合并。").into()));
    }
    run.must(Step::args(pull::finish_args(finish, ask.autostash)))?;
    Ok(None)
}

/// 刚获取的 FETCH_HEAD 里有要合并的（见 [`pull::has_merge`]）。
fn fetch_head_merges(run: &Run) -> bool {
    let Ok(path) = run.read(&["rev-parse", "--git-path", "FETCH_HEAD"]) else {
        return false;
    };
    let path = run.root.join(String::from_utf8_lossy(&path).trim());
    std::fs::read_to_string(path).is_ok_and(|text| pull::has_merge(&text))
}

/// `repo.branch.fast_forward`：先获取远程的那个分支，能快进才把本地分支挪过去。
pub fn fast_forward(run: &Run, ask: w::FastForward) -> Done {
    plain(&ask.name, "name")?;
    plain(&ask.remote, "remote")?;
    plain(&ask.branch, "branch")?;
    let local = format!("refs/heads/{}", ask.name);
    let upstream = format!("{}/{}", ask.remote, ask.branch);
    let out = run.read(&[
        "for-each-ref",
        "--format=%(objectname) %(worktreepath)",
        &local,
    ])?;
    let line = String::from_utf8_lossy(&out);
    let Some((old, worktree)) = line.lines().next().and_then(|line| line.split_once(' ')) else {
        return Err(Fail::Other(tf!("分支 {name} 不存在。", name = ask.name)));
    };
    // 检出着的（哪个工作树都算）工作区跟不上，要在那里拉取
    if !worktree.trim().is_empty() {
        return Err(Fail::Other(tf!(
            "分支 {branch} 已在工作树 {name} 中检出。",
            branch = ask.name,
            name = worktree.trim()
        )));
    }
    let fetch = vec![
        "fetch".to_string(),
        "--progress".into(),
        "--".into(),
        ask.remote.clone(),
        format!("refs/heads/{}", ask.branch),
    ];
    run.must(Step::args(fetch).net())?;
    let Some(new) = run.probe(&["rev-parse", "-q", "--verify", "FETCH_HEAD^{commit}"]) else {
        return Err(Fail::Other(tf!("未找到 {path}", path = upstream)));
    };
    if new == old {
        return Ok(Some(json!({ "result": "up_to_date" })));
    }
    let ancestor = ["merge-base", "--is-ancestor", old, new.as_str()].map(String::from);
    let (code, _, stderr) = run.raw(&ancestor, None);
    match code {
        Some(0) => {}
        Some(1) => {
            return Err(Fail::Other(tf!(
                "{name} 无法快进到 {upstream}，请切换到该分支后拉取。",
                name = ask.name,
                upstream
            )));
        }
        _ => return Err(Fail::Other(stderr)),
    }
    let reason = format!("fast-forward: {upstream}");
    let update = [
        "update-ref",
        "-m",
        reason.as_str(),
        local.as_str(),
        new.as_str(),
        old,
    ];
    run.must(Step::args(update.map(String::from).to_vec()))?;
    Ok(Some(json!({ "result": "fast_forwarded" })))
}

/// `repo.push`：先核对全部参数（一个不对都不推），再一组一条 `git push`。
pub fn push(run: &Run, ask: w::Push) -> Done {
    let verify = |args: &mut Vec<String>| {
        if ask.no_verify {
            args.push("--no-verify".into());
        }
    };
    if ask.to.is_empty() {
        let mut args = vec!["push".to_string(), "--progress".into()];
        verify(&mut args);
        run.must(Step::args(args).net())?;
        return Ok(None);
    }
    for to in &ask.to {
        plain(&to.remote, "remote")?;
        if to.refs.is_empty() && !to.tags {
            return Err(invalid("refs"));
        }
        if !to.refs.iter().all(|spec| push_spec(spec)) {
            return Err(invalid("refs"));
        }
        if let Some(lease) = &to.lease
            && (!full_ref(&lease.name) || !lease.id.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(invalid("lease"));
        }
    }
    for to in &ask.to {
        let mut args = vec!["push".to_string(), "--progress".into()];
        verify(&mut args);
        if let Some(lease) = &to.lease {
            args.push(format!("--force-with-lease={}:{}", lease.name, lease.id));
        }
        if to.set_upstream {
            args.push("--set-upstream".into());
        }
        if to.tags {
            args.push("--tags".into());
        }
        args.extend(["--".into(), to.remote.clone()]);
        args.extend(to.refs.iter().cloned());
        run.must(Step::args(args).net())?;
    }
    Ok(None)
}

/// 完整引用名：`refs/` 开头，没有 git 不收的字符（别的交给 git 核对）。
fn full_ref(name: &str) -> bool {
    name.len() > "refs/".len()
        && name.starts_with("refs/")
        && !name.contains([':', ' ', '\n', '\0', '\t'])
}

/// 推送的引用规格：`本地:远程`（本地空着是删除远程的）或只写一个。
fn push_spec(spec: &str) -> bool {
    match spec.split_once(':') {
        Some((from, to)) => (from.is_empty() || full_ref(from)) && full_ref(to),
        None => full_ref(spec),
    }
}

/// `repo.clone`：克隆到 `parent` 下的 `name`。目标已有东西的不做；没成、取消时删掉这次建的。
pub fn clone(op: &Arc<Op>, ask: w::CloneAsk, env: &[(String, String)]) -> Done {
    plain(&ask.url, "url")?;
    let name = ask.name.as_str();
    let bad_name = name.contains(['/', '\\', '\n', '\0']) || name == "." || name == "..";
    if bad_name || name.trim().is_empty() || name.starts_with('-') {
        return Err(invalid("name"));
    }
    let parent = Path::new(&ask.parent);
    if !parent.is_absolute() {
        return Err(invalid("parent"));
    }
    let target = parent.join(name);
    let created = !target.exists();
    let was_empty = !created && target.is_dir() && empty(&target);
    if !created && !was_empty {
        return Err(Fail::Other(tf!(
            "{target} 不为空。请更换名称或删除该目录。",
            target = target.display().to_string()
        )));
    }
    std::fs::create_dir_all(parent).map_err(|err| Fail::Other(err.to_string()))?;
    op.update(0, |it| it.state = ItemState::Running);
    let run = Run {
        op,
        item: 0,
        root: parent.to_path_buf(),
        env,
    };
    let args = ["clone", "--progress", "--", &ask.url, name].map(String::from);
    let out = run.step(Step::args(args.to_vec()).net());
    if !out.ok() {
        // git 没成会自己清掉；被结束的（取消）来不及，这里清
        clear(&target, created);
        return Err(Fail::Step);
    }
    let found = fr_core::git::run(&target, &["rev-parse", "--show-toplevel"]);
    let root = found.map(|out| String::from_utf8_lossy(&out).trim().to_string());
    Ok(Some(
        json!({ "root": root.unwrap_or_else(|_| target.display().to_string()) }),
    ))
}

/// 目录是空的（读不了的不算空）。
fn empty(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_none())
}

/// 删掉没克隆完的：这次建的整个删掉，原来就在的空目录只清里面的。刚结束的 git 可能还占着文件（Windows），
/// 多试几次。
fn clear(target: &Path, created: bool) {
    for _ in 0..15 {
        let removed = match created {
            true => std::fs::remove_dir_all(target),
            false => std::fs::read_dir(target).and_then(|entries| {
                for entry in entries {
                    let path = entry?.path();
                    match path.is_dir() && !path.is_symlink() {
                        true => std::fs::remove_dir_all(&path)?,
                        false => std::fs::remove_file(&path)?,
                    }
                }
                Ok(())
            }),
        };
        match removed {
            Ok(()) => return,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 推送的引用写法() {
        assert!(push_spec("refs/heads/a:refs/heads/b"));
        assert!(push_spec(":refs/heads/gone"));
        assert!(push_spec("refs/tags/v1"));
        assert!(!push_spec("main"));
        assert!(!push_spec("refs/heads/a:main"));
        assert!(!push_spec("-f"));
        assert!(!push_spec("refs/"));
        assert!(!push_spec("refs/heads/a\n"));
    }

    #[test]
    fn 没克隆完的_新建的整个删_原来在的只清里面() {
        let base = crate::files::tests::TempDir::new();
        let made = base.0.join("made");
        std::fs::create_dir_all(made.join(".git").join("objects")).unwrap();
        clear(&made, true);
        assert!(!made.exists());
        let kept = base.0.join("kept");
        std::fs::create_dir_all(kept.join(".git").join("objects")).unwrap();
        std::fs::write(kept.join("a.txt"), b"a").unwrap();
        clear(&kept, false);
        assert!(kept.is_dir());
        assert_eq!(std::fs::read_dir(&kept).unwrap().count(), 0);
    }
}
