//! 覆盖工作区文件之前先存一份（丢弃、恢复文件、应用补丁），做完可以撤销。内容存进对象库
//! （`git hash-object -w`，原样字节），没有引用，git 清理时（默认两周以后）才删。
//!
//! 只碰工作区里的文件：绝对路径、带 `..`、上级目录是符号链接的不存、不放回。符号链接、目录本身
//! 存不了（[`Snap::Unknown`]），撤销时跳过。

use std::path::{Component, Path};

use fr_core::i18n::tr;
use fr_core::workfile::Snap;
use fr_core::write::Overwritten;
use serde_json::json;

use super::{Done, Fail, Run, with_paths};

/// `path`（相对仓库根）在工作区里：不是绝对路径、没有 `..`、上级目录都不是符号链接。
pub fn inside(root: &Path, path: &str) -> bool {
    let rel = Path::new(path);
    let parts: Vec<Component> = rel.components().collect();
    if parts.is_empty()
        || !parts
            .iter()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return false;
    }
    let mut dir = root.to_path_buf();
    for part in &parts[..parts.len() - 1] {
        dir.push(part);
        if (dir.symlink_metadata()).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return false;
        }
    }
    true
}

/// 几个文件现在的样子；`write` 为真时内容存进对象库。
pub fn snap(run: &Run, files: &[String], write: bool) -> Result<Vec<Snap>, Fail> {
    let mut snaps = vec![Snap::Unknown; files.len()];
    let mut hashing: Vec<usize> = Vec::new();
    for (ix, file) in files.iter().enumerate() {
        if file.contains('\n') || !inside(&run.root, file) {
            continue;
        }
        match run.root.join(file).symlink_metadata() {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => snaps[ix] = Snap::Absent,
            Ok(meta) if meta.file_type().is_file() => hashing.push(ix),
            // 符号链接、目录、读不了的
            _ => {}
        }
    }
    if hashing.is_empty() {
        return Ok(snaps);
    }
    let mut args = vec!["hash-object", "--no-filters"];
    if write {
        args.push("-w");
    }
    args.push("--stdin-paths");
    let list: Vec<&str> = hashing.iter().map(|&ix| files[ix].as_str()).collect();
    let out = run.read_input(&args, list.join("\n").into_bytes())?;
    let text = String::from_utf8_lossy(&out);
    let hashes: Vec<&str> = text.lines().filter(|line| !line.is_empty()).collect();
    let valid = |hash: &&str| hash.bytes().all(|b| b.is_ascii_hexdigit());
    if hashes.len() != hashing.len() || !hashes.iter().all(valid) {
        return Err(Fail::Other(tr("无法识别读取结果").into()));
    }
    for (ix, hash) in hashing.into_iter().zip(hashes) {
        snaps[ix] = Snap::Blob(hash.to_string());
    }
    Ok(snaps)
}

/// 未跟踪的目录（以 `/` 结尾）展开成里面的文件：`git clean -d` 会删掉它们全部。
pub fn expand(run: &Run, paths: &[String]) -> Vec<String> {
    let mut files = Vec::new();
    for path in paths {
        if !path.ends_with('/') {
            files.push(path.clone());
            continue;
        }
        let args = ["ls-files", "-o", "--exclude-standard", "-z", "--", path];
        let out = run.read(&args).unwrap_or_default();
        files.extend(
            (out.split(|b| *b == 0))
                .filter(|name| !name.is_empty())
                .map(|name| String::from_utf8_lossy(name).into_owned()),
        );
    }
    files
}

/// 这几个文件在暂存区里的样子（模式、对象、阶段）的散列。
fn index_digest(run: &Run, files: &[String]) -> Option<String> {
    let mut args: Vec<&str> = vec!["--literal-pathspecs", "ls-files", "-s", "-z", "--"];
    args.extend(files.iter().map(String::as_str));
    let out = run.read(&args).ok()?;
    Some(fr_core::repo::digest([out.as_slice()]))
}

/// 存一份再做 `work`：结果的 `data` 是 `{overwritten}`（撤销用）。存不了就不做。`staged` 是连暂存区
/// 一起改（撤销时暂存区也放回去）；`conflicts_ok` 是最后一步说失败、文件却变了也算做上了（带着冲突
/// 应用的补丁）。
pub fn overwrite(
    run: &Run,
    files: Vec<String>,
    staged: bool,
    conflicts_ok: bool,
    work: impl FnOnce(&Run) -> Result<(), Fail>,
) -> Done {
    let before = snap(run, &files, true).map_err(|fail| match fail {
        Fail::Other(err) => Fail::Other(fr_core::tf!("保存文件内容失败，未执行：{err}", err)),
        fail => fail,
    })?;
    let unmerge = match work(run) {
        Ok(()) => false,
        Err(Fail::Step) if conflicts_ok => true,
        Err(fail) => return Err(fail),
    };
    let after = snap(run, &files, false).unwrap_or_else(|_| vec![Snap::Unknown; files.len()]);
    // 最后一步说失败：文件一个都没变就是真的没做成；变了是带着冲突做上了
    if unmerge && before == after {
        return Err(Fail::Step);
    }
    let index = staged.then(|| index_digest(run, &files)).flatten();
    let record = Overwritten {
        files,
        before,
        after,
        unmerge,
        staged,
        index,
    };
    Ok(Some(json!({ "overwritten": record })))
}

/// `repo.undo.overwrite`：改了的文件都还是做完时的样子（暂存区也是）才放回，有一处对不上就都不动。
pub fn undo(run: &Run, record: Overwritten) -> Done {
    let Overwritten {
        files,
        before,
        after,
        unmerge,
        staged,
        index,
    } = record;
    if before.len() != files.len() || after.len() != files.len() {
        return Err(Fail::Other(fr_core::tf!(
            "参数无效：{name}",
            name = "record"
        )));
    }
    let changed: Vec<(&String, &Snap, &Snap)> = (files.iter().zip(before.iter().zip(&after)))
        .filter(|(_, (b, a))| b != a && **b != Snap::Unknown && **a != Snap::Unknown)
        .map(|(file, (b, a))| (file, b, a))
        .collect();
    if changed.is_empty() {
        return Ok(None);
    }
    let names: Vec<String> = changed.iter().map(|(file, ..)| (*file).clone()).collect();
    let now = snap(run, &names, false)?;
    if let Some(((file, ..), _)) = (changed.iter().zip(&now)).find(|((.., a), now)| *a != *now) {
        let text = fr_core::tf!("{file} 已被修改，未撤销。", file = file.as_str());
        return Err(Fail::Changed(Some(text)));
    }
    if staged && index_digest(run, &files) != index {
        return Err(Fail::Changed(Some(tr("暂存区已有变化，未撤销。").into())));
    }
    // 带着冲突应用上的：先清掉这些文件在暂存区里的冲突状态，再放回内容
    if unmerge {
        run.must(with_paths(&["reset", "-q"], &names)?)?;
    }
    for (file, before, _) in &changed {
        restore(run, file, before)?;
    }
    // 连暂存区一起改了的：应用前工作区和暂存区一样，内容放回以后照着工作区更新暂存区
    if staged {
        run.must(with_paths(&["update-index", "--add", "--remove"], &names)?)?;
    }
    Ok(None)
}

/// 把一个文件放回 `before`（对象库里的内容；[`Snap::Absent`] 是删掉），记进 `steps`。
fn restore(run: &Run, file: &str, before: &Snap) -> Result<(), Fail> {
    let path = run.root.join(file);
    let shown = format!("restore {}", fr_core::git::sh_quote(file));
    let result = match before {
        Snap::Absent => match std::fs::remove_file(&path) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err.to_string()),
            _ => Ok(()),
        },
        Snap::Blob(hash) => match run.read(&["cat-file", "blob", hash]) {
            Ok(bytes) => (path.parent().map_or(Ok(()), std::fs::create_dir_all))
                .and_then(|()| std::fs::write(&path, bytes))
                .map_err(|err| err.to_string()),
            Err(Fail::Other(err)) => Err(err),
            Err(_) => Err(tr("读取失败").into()),
        },
        Snap::Unknown => Ok(()),
    };
    run.record(shown, result.clone().err());
    result.map_err(|_| Fail::Step)
}
