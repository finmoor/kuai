//! 动工作区里文件内容的：冲突（取一边、恢复成冲突、合并编辑器的结果）、补丁、恢复文件。

use fr_core::i18n::tr;
use fr_core::patchfile;
use fr_core::write as w;

use super::snap::{inside, overwrite};
use super::{Done, Fail, Run, Step, invalid, plain};

/// `repo.conflict.take`：整个取一边，标记为已解决。
pub fn take(run: &Run, ask: w::ConflictTake) -> Done {
    let side = match ask.side {
        w::Side::Ours => "--ours",
        w::Side::Theirs => "--theirs",
    };
    run.must(Step::new(&["checkout", side, "--", &ask.path]))?;
    run.must(Step::new(&["add", "--", &ask.path]))?;
    Ok(None)
}

/// `repo.conflict.reopen`：恢复成带冲突标记的样子，刚才解决的结果不要了。
pub fn reopen(run: &Run, ask: w::ConflictFile) -> Done {
    run.must(Step::new(&["checkout", "-m", "--", &ask.path]))?;
    Ok(None)
}

/// `repo.conflict.save`：文件还是打开时的样子才写（先写到旁边、再换过去），写完标记为已解决
/// （`write_only` 时不标记）。
pub fn save(run: &Run, ask: w::ConflictSave, bytes: Vec<u8>) -> Done {
    if !inside(&run.root, &ask.path) {
        return Err(invalid("path"));
    }
    let now = run.probe(&["hash-object", "--no-filters", "--", &ask.path]);
    if now.as_deref() != Some(ask.hash.as_str()) {
        return Err(Fail::Changed(Some(
            tr("文件已被其他程序修改，未保存。").into(),
        )));
    }
    let result = replace(&run.root.join(&ask.path), &bytes);
    run.record(
        format!("write {}", fr_core::git::sh_quote(&ask.path)),
        result.clone().err(),
    );
    result.map_err(|_| Fail::Step)?;
    if !ask.write_only {
        run.must(Step::new(&["add", "--", &ask.path]))?;
    }
    Ok(None)
}

/// 先写到旁边的临时文件，再换掉原来的（写到一半不会留下半个文件）；Unix 上留着原来的权限。
fn replace(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    let temp = path.with_file_name(format!(
        "{}.kuai-tmp.{}",
        name.unwrap_or_default(),
        std::process::id()
    ));
    let written = std::fs::write(&temp, bytes).and_then(|()| {
        #[cfg(unix)]
        if let Ok(meta) = std::fs::metadata(path) {
            std::fs::set_permissions(&temp, meta.permissions())?;
        }
        std::fs::rename(&temp, path)
    });
    written.map_err(|err| {
        let _ = std::fs::remove_file(&temp);
        err.to_string()
    })
}

/// `repo.patch.apply` 作为提交应用（`git am`）：没成时中止，仓库回到原样。已经有停在一半的
/// `git am`、变基、合并（终端里做的）就不做：不然没成时中止的是用户原来那个，他解决了的冲突就没了。
/// 不靠调用方带 `expect.idle`，在锁里自己看。
pub fn am(run: &Run, ask: w::PatchApply, patch: Vec<u8>) -> Done {
    if patch.is_empty() {
        return Err(invalid("patch"));
    }
    if run.busy() {
        return Err(Fail::Changed(Some(
            tr("仓库中有未完成的 Git 操作，未应用。请先完成或中止。").into(),
        )));
    }
    let out = run.step(Step::args(patchfile::am_args(ask.three_way)).input(patch));
    if out.ok() {
        return Ok(None);
    }
    // 没开始（补丁读不出来）的没有可中止的
    let session = run.read(&["rev-parse", "--git-path", "rebase-apply"]);
    let started = session.is_ok_and(|path| {
        let path = String::from_utf8_lossy(&path).trim().to_string();
        run.root.join(path).exists()
    });
    if !started {
        return Err(Fail::Step);
    }
    let detail = out.text();
    let abort = run.step(Step::args(patchfile::am_abort_args()));
    Err(Fail::Other(match abort.ok() {
        true => fr_core::tf!("{detail}\n\n已中止，仓库恢复原状。", detail),
        false => fr_core::tf!(
            "{detail}\n\n中止失败。请在终端执行 git am --abort：\n{abort}",
            detail,
            abort = abort.text()
        ),
    }))
}

/// `repo.patch.apply` 只应用改动：先存下会动到的文件，结果同丢弃（`data.overwritten`）。三方合并时
/// 带着冲突应用上也算做上了。
pub fn apply(run: &Run, ask: w::PatchApply, patch: Vec<u8>) -> Done {
    if patch.is_empty() {
        return Err(invalid("patch"));
    }
    if ask.files.is_empty() {
        return Err(invalid("files"));
    }
    let step = Step::args(patchfile::apply_args(ask.index, ask.three_way)).input(patch);
    let staged = ask.index || ask.three_way;
    overwrite(run, ask.files, staged, ask.three_way, |run| {
        run.must(step).map(|_| ())
    })
}

/// `repo.file.restore`：先存下原来的样子，结果同丢弃（`data.overwritten`）。
pub fn restore(run: &Run, ask: w::FileRestore) -> Done {
    plain(&ask.commit, "commit")?;
    let source = |before: bool| match before {
        true => format!("--source={}^", ask.commit),
        false => format!("--source={}", ask.commit),
    };
    let mut files = vec![ask.path.clone()];
    files.extend(ask.renamed_from.clone());
    overwrite(run, files, false, false, |run| {
        match ask.exists {
            true => {
                let from = source(ask.before);
                run.must(Step::new(&[
                    "restore",
                    &from,
                    "--worktree",
                    "--",
                    &ask.path,
                ]))?;
            }
            false => remove(run, &ask.path)?,
        }
        // 改名而来的：原路径也恢复成改名前的样子
        if let Some(old) = &ask.renamed_from {
            let from = source(true);
            run.must(Step::new(&["restore", &from, "--worktree", "--", old]))?;
        }
        Ok(())
    })
}

/// 从工作区删掉一个文件（不在工作区里的不删），记进 `steps`。
fn remove(run: &Run, path: &str) -> Result<(), Fail> {
    let result = match inside(&run.root, path) {
        false => Err(tr("路径不在工作区内，未删除。").to_string()),
        true => match std::fs::remove_file(run.root.join(path)) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err.to_string()),
            _ => Ok(()),
        },
    };
    run.record(
        format!("rm {}", fr_core::git::sh_quote(path)),
        result.clone().err(),
    );
    result.map_err(|_| Fail::Step)
}
