//! 覆盖工作区文件之前先存一份（丢弃、恢复文件、应用补丁），做完可以撤销。内容存进对象库
//! （`git hash-object -w`，原样字节），没有引用，git 清理时（默认两周以后）才删。
//!
//! 只碰工作区里的文件：绝对路径、带 `..`、上级目录是符号链接的不存、不放回。普通文件记下可执行位，
//! 符号链接存它指向的路径（[`Shot`]）；目录本身存不了（[`Shot::Unknown`]），撤销时跳过。

use std::path::{Component, Path};

use fr_core::exec;
use fr_core::i18n::tr;
use fr_core::workfile::Shot;
use fr_core::write::{Overwritten, Shots};
use serde_json::json;

use super::{Done, Fail, Run, Step, with_paths};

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

/// 占着一个已跟踪的文件的位置、写回那个文件时会没了的东西（路径相对仓库根，`/` 分隔）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Way {
    /// 没跟踪的文件，或者有东西的目录（以 `/` 结尾）
    File(String),
    /// 目录联接：git 会走进去，把它指向的目录清空
    Junction(String),
}

/// 已跟踪的 `files` 里，位置被别的东西占着的：换成了目录、目录联接，或者上级目录换成了文件。git 写回这些
/// 文件时直接删掉占着的，状态里也不列目录里没跟踪的文件，看不出会丢。占着的就是 `files` 里另一个的不算
/// （内容会存下）；子模块本来就是目录，也不算。
pub fn occupied(run: &Run, files: &[String]) -> Vec<Way> {
    let mut found = Vec::new();
    for file in files {
        // 没跟踪的目录：不是占着谁的位置
        if file.ends_with('/') {
            continue;
        }
        let mut end = 0;
        while let Some(slash) = file[end..].find('/').map(|at| end + at) {
            let dir = &file[..slash];
            end = slash + 1;
            match run.root.join(dir).symlink_metadata() {
                Ok(meta) if meta.is_file() && !files.iter().any(|file| file == dir) => {
                    found.push(Way::File(dir.to_string()));
                    break;
                }
                Ok(meta) if meta.is_dir() || meta.file_type().is_symlink() => {}
                _ => break,
            }
        }
        let path = run.root.join(file);
        if crate::junction::is_junction(&path) {
            found.push(Way::Junction(file.clone()));
        } else if path.symlink_metadata().is_ok_and(|meta| meta.is_dir())
            && std::fs::read_dir(&path).is_ok_and(|mut items| items.next().is_some())
            && !is_submodule(run, file)
        {
            found.push(Way::File(format!("{file}/")));
        }
    }
    found.dedup();
    found
}

/// 暂存区里它是子模块。
fn is_submodule(run: &Run, file: &str) -> bool {
    let args = ["--literal-pathspecs", "ls-files", "-s", "-z", "--", file];
    run.read(&args).is_ok_and(|out| out.starts_with(b"160000 "))
}

/// 整个工作区里 [`occupied`] 的。
pub fn replaced(run: &Run) -> Result<Vec<Way>, Fail> {
    let args = [
        "diff",
        "--name-only",
        "--no-renames",
        "--diff-filter=DT",
        "-z",
    ];
    let out = run.read(&args)?;
    let files: Vec<String> = (out.split(|b| *b == 0))
        .filter(|name| !name.is_empty())
        .map(|name| String::from_utf8_lossy(name).into_owned())
        .collect();
    Ok(occupied(run, &files))
}

/// 「这几个未跟踪的文件会被盖掉」：列前 5 个。
pub fn blocked_text(ways: &[Way]) -> String {
    let n = ways.len();
    let paths = (ways.iter().take(5)).map(|way| match way {
        Way::File(path) | Way::Junction(path) => path.as_str(),
    });
    let mut shown = paths.collect::<Vec<_>>().join("、");
    if n > 5 {
        shown = fr_core::tf!("{shown} 等", shown);
    }
    fr_core::tf!(
        "{n} 个未跟踪文件将被覆盖，操作未执行：{shown}。请先移走这些文件。",
        n,
        shown
    )
}

/// 几个文件现在的样子；`write` 为真时内容存进对象库。
pub fn snap(run: &Run, files: &[String], write: bool) -> Result<Vec<Shot>, Fail> {
    let mut shots = vec![Shot::Unknown; files.len()];
    // 名字里没有换行的普通文件一起算（`--stdin-paths` 一行一个），别的一个一个算
    let mut hashing: Vec<(usize, bool)> = Vec::new();
    for (ix, file) in files.iter().enumerate() {
        if !inside(&run.root, file) {
            continue;
        }
        let path = run.root.join(file);
        match path.symlink_metadata() {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => shots[ix] = Shot::Absent,
            Ok(meta) if meta.file_type().is_file() && !file.contains('\n') => {
                hashing.push((ix, executable(&meta)))
            }
            Ok(meta) if meta.file_type().is_file() => {
                let mut args = vec!["hash-object", "--no-filters"];
                if write {
                    args.push("-w");
                }
                args.extend(["--", file.as_str()]);
                if let Some(hash) = one_hash(&run.read(&args)?) {
                    let exec = executable(&meta);
                    shots[ix] = Shot::File { hash, exec };
                }
            }
            Ok(meta) if meta.file_type().is_symlink() => {
                let Ok(target) = std::fs::read_link(&path) else {
                    continue;
                };
                let mut args = vec!["hash-object", "--no-filters"];
                if write {
                    args.push("-w");
                }
                args.push("--stdin");
                if let Some(hash) = one_hash(&run.read_input(&args, link_bytes(&target))?) {
                    shots[ix] = Shot::Link(hash);
                }
            }
            // 目录、读不了的
            _ => {}
        }
    }
    if hashing.is_empty() {
        return Ok(shots);
    }
    let mut args = vec!["hash-object", "--no-filters"];
    if write {
        args.push("-w");
    }
    args.push("--stdin-paths");
    let list: Vec<&str> = hashing.iter().map(|&(ix, _)| files[ix].as_str()).collect();
    let out = run.read_input(&args, list.join("\n").into_bytes())?;
    let text = String::from_utf8_lossy(&out);
    let hashes: Vec<&str> = text.lines().filter(|line| !line.is_empty()).collect();
    let valid = |hash: &&str| hash.bytes().all(|b| b.is_ascii_hexdigit());
    if hashes.len() != hashing.len() || !hashes.iter().all(valid) {
        return Err(Fail::Other(tr("无法识别读取结果").into()));
    }
    for ((ix, exec), hash) in hashing.into_iter().zip(hashes) {
        shots[ix] = Shot::File {
            hash: hash.to_string(),
            exec,
        };
    }
    Ok(shots)
}

/// `hash-object` 回的一个散列。
fn one_hash(out: &[u8]) -> Option<String> {
    let hash = String::from_utf8_lossy(out).trim().to_string();
    (!hash.is_empty() && hash.bytes().all(|b| b.is_ascii_hexdigit())).then_some(hash)
}

/// 有没有可执行位（Windows 上没有这回事）。
fn executable(meta: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        false
    }
}

/// 符号链接指向的路径，原样的字节。
fn link_bytes(target: &Path) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        target.as_os_str().as_bytes().to_vec()
    }
    #[cfg(not(unix))]
    {
        target.to_string_lossy().into_owned().into_bytes()
    }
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

/// 这几个文件在暂存区里的样子（模式、对象、阶段）：`git ls-files -s -z` 的原样输出。
fn listed(run: &Run, files: &[String]) -> Option<Vec<u8>> {
    let mut batches: Vec<Vec<u8>> = Vec::new();
    for batch in super::batches(files) {
        let mut args: Vec<&str> = vec!["--literal-pathspecs", "ls-files", "-s", "-z", "--"];
        args.extend(batch.iter().map(String::as_str));
        batches.push(run.read(&args).ok()?);
    }
    if batches.len() == 1 {
        return batches.pop();
    }
    // 分了几批的照 git 的先后排：按路径，同一个路径按阶段
    let all = batches.concat();
    let mut entries: Vec<&[u8]> = (all.split_inclusive(|b| *b == 0)).collect();
    entries.sort_by_key(|entry| {
        let tab = entry.iter().position(|b| *b == b'\t');
        let (head, path) = entry.split_at(tab.unwrap_or(0));
        (path, head.last().copied())
    });
    Some(entries.concat())
}

/// [`listed`] 的散列。
fn index_digest(run: &Run, files: &[String]) -> Option<String> {
    Some(fr_core::repo::digest([listed(run, files)?.as_slice()]))
}

/// 存一份再做 `work`：结果的 `data` 是 `{overwritten}`（撤销用）。存不了的、会弄丢占着位置的东西的
/// （[`occupied`]）不做。`staged` 是连暂存区
/// 一起改（撤销时暂存区也放回去）；`conflicts_ok` 是最后一步说失败、文件却变了也算做上了（带着冲突
/// 应用的补丁）。
pub fn overwrite(
    run: &Run,
    files: Vec<String>,
    staged: bool,
    conflicts_ok: bool,
    work: impl FnOnce(&Run) -> Result<(), Fail>,
) -> Done {
    let blocked = occupied(run, &files);
    if !blocked.is_empty() {
        return Err(Fail::Other(blocked_text(&blocked)));
    }
    let before = snap(run, &files, true).map_err(|fail| match fail {
        Fail::Other(err) => Fail::Other(fr_core::tf!("保存文件内容失败，未执行：{err}", err)),
        fail => fail,
    })?;
    // 连暂存区一起改的：记下暂存区原来的条目，撤销时照它放回（只改了模式的也放得回）
    let index_before = staged.then(|| index_entries(run, &files)).flatten();
    let after =
        |run: &Run| snap(run, &files, false).unwrap_or_else(|_| vec![Shot::Unknown; files.len()]);
    let unmerge = match work(run) {
        Ok(()) => false,
        Err(Fail::Step) if conflicts_ok => true,
        Err(fail) => {
            let after = after(run);
            if undoable(&before, &after) {
                let record = record(run, files, before, after, false, staged, index_before);
                run.op.update(run.item, |it| it.data = Some(record));
            }
            return Err(fail);
        }
    };
    let after = after(run);
    // 最后一步说失败：文件一个都没变就是真的没做成；变了是带着冲突做上了
    if unmerge && before == after {
        return Err(Fail::Step);
    }
    let record = record(run, files, before, after, unmerge, staged, index_before);
    Ok(Some(record))
}

/// 有改了、能放回去的文件（前后都认得出、不一样）。
fn undoable(before: &[Shot], after: &[Shot]) -> bool {
    (before.iter().zip(after)).any(|(b, a)| b != a && *b != Shot::Unknown && *a != Shot::Unknown)
}

/// 结果的 `data`：`{overwritten}`。
fn record(
    run: &Run,
    files: Vec<String>,
    before: Vec<Shot>,
    after: Vec<Shot>,
    unmerge: bool,
    staged: bool,
    index_before: Option<String>,
) -> serde_json::Value {
    let index = staged.then(|| index_digest(run, &files)).flatten();
    let record = Overwritten {
        files,
        before: before.iter().map(Shot::snap).collect(),
        after: after.iter().map(Shot::snap).collect(),
        unmerge,
        staged,
        index,
        index_before,
        shots: Some(Shots { before, after }),
    };
    json!({ "overwritten": record })
}

/// 这几个文件在暂存区里的条目（[`listed`]；读不了、名字不是 UTF-8 的不记）。
fn index_entries(run: &Run, files: &[String]) -> Option<String> {
    String::from_utf8(listed(run, files)?).ok()
}

/// [`index_entries`] 按路径分开：路径 →（条目原样，`模式 对象 阶段\t路径`）。
fn by_path(entries: &str) -> std::collections::HashMap<&str, Vec<&str>> {
    let mut map: std::collections::HashMap<&str, Vec<&str>> = Default::default();
    for entry in entries.split('\0').filter(|entry| !entry.is_empty()) {
        if let Some((_, path)) = entry.split_once('\t') {
            map.entry(path).or_default().push(entry);
        }
    }
    map
}

/// 暂存区里和做之前（`before`，[`index_entries`] 记的）不一样的文件，和放回去用的一步：先整个去掉
/// （模式 0，冲突的几个阶段一起），再照原样加回原来有的（`git update-index -z --index-info`）。
fn index_back(run: &Run, files: &[String], before: &str) -> Option<(Vec<String>, Step)> {
    let now = index_entries(run, files)?;
    let (old, new) = (by_path(before), by_path(&now));
    let moved: Vec<String> = (files.iter())
        .filter(|file| old.get(file.as_str()) != new.get(file.as_str()))
        .cloned()
        .collect();
    if moved.is_empty() {
        return None;
    }
    // 对象号的长度（SHA-1 40、SHA-256 64）照条目里的
    let hash_len = (before.split('\0').chain(now.split('\0')))
        .find_map(|entry| entry.split(' ').nth(1).map(str::len))
        .unwrap_or(40);
    let zeros = "0".repeat(hash_len);
    let mut input = Vec::new();
    for file in &moved {
        input.extend_from_slice(format!("0 {zeros}\t{file}\0").as_bytes());
        for entry in old.get(file.as_str()).into_iter().flatten() {
            input.extend_from_slice(entry.as_bytes());
            input.push(0);
        }
    }
    let shown = format!("git update-index -z --index-info -- {}", moved.join(" "));
    let step = Step::new(&["update-index", "-z", "--index-info"])
        .input(input)
        .shown(shown);
    Some((moved, step))
}

/// `repo.undo.overwrite`：改了的文件都还是做完时的样子（暂存区也是）才放回，有一处对不上就都不动。
/// 旧版客户端带回来的没有细的样子：照旧版只比内容、不管可执行位和链接。
pub fn undo(run: &Run, record: Overwritten) -> Done {
    if record.before.len() != record.files.len() || record.after.len() != record.files.len() {
        return Err(Fail::Other(fr_core::tf!(
            "参数无效：{name}",
            name = "record"
        )));
    }
    // 细的样子齐全才按它比（[`Overwritten::shots`] 不齐时退回旧版写法）
    let fine = (record.shots.as_ref()).is_some_and(|shots| {
        shots.before.len() == record.files.len() && shots.after.len() == record.files.len()
    });
    let (before, after) = record.shots();
    let Overwritten {
        files,
        unmerge,
        staged,
        index,
        index_before,
        ..
    } = record;
    let changed: Vec<(&String, &Shot, &Shot)> = (files.iter().zip(before.iter().zip(&after)))
        .filter(|(_, (b, a))| b != a && **b != Shot::Unknown && **a != Shot::Unknown)
        .map(|(file, (b, a))| (file, b, a))
        .collect();
    // 记了暂存区原来的条目的：和现在不一样的照它放回（内容没变、只改了模式的也是）
    let index_back = match (staged, &index_before) {
        (true, Some(before)) => index_back(run, &files, before),
        _ => None,
    };
    if changed.is_empty() && index_back.is_none() {
        return Ok(None);
    }
    let names: Vec<String> = changed.iter().map(|(file, ..)| (*file).clone()).collect();
    let now = snap(run, &names, false)?;
    let same = |a: &Shot, now: &Shot| match fine {
        true => a == now,
        false => a.snap() == now.snap(),
    };
    if let Some(((file, ..), _)) = (changed.iter().zip(&now)).find(|((.., a), now)| !same(a, now)) {
        let text = fr_core::tf!("{file} 已被修改，未撤销。", file = file.as_str());
        return Err(Fail::Changed(Some(text)));
    }
    if staged && index_digest(run, &files) != index {
        return Err(Fail::Changed(Some(tr("暂存区已有变化，未撤销。").into())));
    }
    // 各步先备齐（参数不对的这时就报），再动文件。旧记录（没记暂存区原来的条目）：带着冲突应用上的
    // 先清掉冲突状态，内容放回以后照着工作区更新暂存区（应用前工作区和暂存区一样）
    let old_record = index_before.is_none() && !names.is_empty();
    let reset = (unmerge && old_record)
        .then(|| with_paths(&["reset", "-q"], &names))
        .transpose()?;
    let update = match index_back {
        Some((_, step)) => Some(step),
        None => (staged && old_record)
            .then(|| with_paths(&["update-index", "--add", "--remove"], &names))
            .transpose()?,
    };
    if let Some(step) = reset {
        run.must(step)?;
    }
    let mut rest = changed.iter().map(|(file, before, _)| (*file, *before));
    let hashes: Vec<&str> = (changed.iter())
        .filter_map(|(_, before, _)| blob_of(before))
        .collect();
    blobs(run, &hashes, |mut content| {
        // 前面不用读内容的（要删掉的）一起做，照原来的先后
        for (file, before) in rest.by_ref() {
            let read = blob_of(before).is_some();
            let content = std::mem::replace(&mut content, Ok(Vec::new()));
            restore(run, file, before, fine, content)?;
            if read {
                break;
            }
        }
        Ok(())
    })?;
    for (file, before) in rest {
        restore(run, file, before, fine, Ok(Vec::new()))?;
    }
    if let Some(step) = update {
        run.must(step)?;
    }
    Ok(None)
}

/// 放回去要从对象库里读的内容。
fn blob_of(shot: &Shot) -> Option<&str> {
    match shot {
        Shot::File { hash, .. } | Shot::Link(hash) => Some(hash),
        Shot::Absent | Shot::Unknown => None,
    }
}

/// 从对象库里读几份内容，读完一份交给 `each` 一份（起一个 git：几百个文件一个个起要半分钟以上）；`each` 出错
/// 就停下。
fn blobs(
    run: &Run,
    hashes: &[&str],
    mut each: impl FnMut(Result<Vec<u8>, String>) -> Result<(), Fail>,
) -> Result<(), Fail> {
    if hashes.is_empty() {
        return Ok(());
    }
    let broken = |err: anyhow::Error| Fail::Other(format!("{err:#}"));
    let args = ["cat-file", "--batch"].map(String::from);
    let input = Some((hashes.join("\n") + "\n").into_bytes());
    let (running, killer) =
        exec::spawn_env(&run.root, &args, input, None, run.env).map_err(broken)?;
    let (mut buf, mut done, mut left) = (Vec::new(), Ok(()), hashes.len());
    let finished = running.finish(|chunk| {
        if done.is_err() {
            return;
        }
        buf.extend_from_slice(chunk);
        let mut at = 0;
        while let Some((content, size)) = batch_entry(&buf[at..]) {
            at += size;
            left = left.saturating_sub(1);
            done = each(content);
            if done.is_err() {
                killer.kill();
                break;
            }
        }
        buf.drain(..at);
    });
    done?;
    let finished = finished.map_err(broken)?;
    match left {
        0 => Ok(()),
        _ if finished.stderr.is_empty() => Err(Fail::Other(tr("读取失败").into())),
        _ => Err(Fail::Other(finished.stderr)),
    }
}

/// `git cat-file --batch` 输出里的头一份，和它占多少字节；还没收全是 None。
fn batch_entry(out: &[u8]) -> Option<(Result<Vec<u8>, String>, usize)> {
    let head = out.iter().position(|b| *b == b'\n')?;
    let line = String::from_utf8_lossy(&out[..head]);
    let start = head + 1;
    // `<散列> <类型> <大小>`；没有这个对象的是 `<散列> missing`
    let Some(size) = line
        .rsplit(' ')
        .next()
        .and_then(|size| size.parse::<usize>().ok())
    else {
        return Some((Err(line.into_owned()), start));
    };
    let content = out.get(start..start + size)?;
    // 每份后面有一个换行
    (out.len() > start + size).then(|| (Ok(content.to_vec()), start + size + 1))
}

/// 把一个文件放回 `before`（内容是 `content`；[`Shot::Absent`] 是删掉），记进 `steps`。`fine` 时可执行位
/// 也放回（旧版记录不知道，不动）。现在那里是符号链接的先删掉链接，不往链接指向的地方写。
fn restore(
    run: &Run,
    file: &str,
    before: &Shot,
    fine: bool,
    content: Result<Vec<u8>, String>,
) -> Result<(), Fail> {
    let path = run.root.join(file);
    let shown = format!("restore {}", fr_core::git::sh_quote(file));
    let clear = |path: &Path| match std::fs::remove_file(path) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err.to_string()),
        _ => Ok(()),
    };
    let is_link = |path: &Path| (path.symlink_metadata()).is_ok_and(|m| m.file_type().is_symlink());
    let result = match before {
        Shot::Absent => clear(&path),
        Shot::File { exec, .. } => content.and_then(|bytes| {
            if is_link(&path) {
                clear(&path)?;
            }
            (path.parent().map_or(Ok(()), std::fs::create_dir_all))
                .and_then(|()| std::fs::write(&path, bytes))
                .map_err(|err| err.to_string())?;
            if fine {
                set_exec(&path, *exec).map_err(|err| err.to_string())?;
            }
            Ok(())
        }),
        Shot::Link(_) => content.and_then(|target| {
            clear(&path)?;
            (path.parent().map_or(Ok(()), std::fs::create_dir_all))
                .and_then(|()| make_link(&target, &path))
                .map_err(|err| err.to_string())
        }),
        Shot::Unknown => Ok(()),
    };
    run.record(shown, result.clone().err());
    result.map_err(|_| Fail::Step)
}

/// 设上或去掉可执行位（Windows 上没有这回事）。
fn set_exec(path: &Path, exec: bool) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mut perm = std::fs::metadata(path)?.permissions();
        let mode = perm.mode();
        // 有读权限的才加执行位，和 git 检出时一样
        let mode = match exec {
            true => mode | ((mode & 0o444) >> 2),
            false => mode & !0o111,
        };
        perm.set_mode(mode);
        std::fs::set_permissions(path, perm)
    }
    #[cfg(not(unix))]
    {
        let _ = (path, exec);
        Ok(())
    }
}

/// 建符号链接，指向 `target`（原样的字节）。
fn make_link(target: &[u8], path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        std::os::unix::fs::symlink(std::ffi::OsStr::from_bytes(target), path)
    }
    #[cfg(windows)]
    {
        let target = String::from_utf8_lossy(target).into_owned();
        let dir = path
            .parent()
            .map(|dir| dir.join(&target))
            .is_some_and(|t| t.is_dir());
        match dir {
            true => std::os::windows::fs::symlink_dir(&target, path),
            false => std::os::windows::fs::symlink_file(&target, path),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 一份一份读对象库的输出() {
        let entry = |out: &str| batch_entry(out.as_bytes());
        assert_eq!(
            entry("ab12 blob 3\na\nb\nab13"),
            Some((Ok(b"a\nb".to_vec()), 16))
        );
        assert_eq!(entry("ab12 blob 0\n\n"), Some((Ok(Vec::new()), 13)));
        let missing = Some((Err("ab12 missing".to_string()), 13));
        assert_eq!(entry("ab12 missing\n"), missing);
        // 没收全的
        for part in ["", "ab12 bl", "ab12 blob 3\na", "ab12 blob 3\na\nb"] {
            assert_eq!(entry(part), None, "{part}");
        }
    }

    /// 一个新建的仓库和记在它上面的写（`Run`）。
    fn repo_run(
        dir: &crate::files::tests::TempDir,
    ) -> (std::path::PathBuf, std::sync::Arc<crate::operation::Op>) {
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        fr_core::git::run(&repo, &["init", "-q"]).unwrap();
        let ops = crate::operation::Operations::default();
        (repo, ops.start("test", &["x".into()]))
    }

    /// 暂存区里这个文件的条目（`模式 对象 阶段\t路径`），没有是空的。
    fn staged_entry(repo: &Path, file: &str) -> String {
        let out = fr_core::git::run(repo, &["ls-files", "-s", "--", file]).unwrap();
        String::from_utf8(out).unwrap().trim().to_string()
    }

    /// 连暂存区一起改的（应用补丁 `--index`）：只改了暂存区里的模式（Windows 上应用带模式改动的补丁
    /// 就是这样，工作区没有可执行位）、新加的文件，撤销时暂存区照做之前的样子放回。
    #[test]
    fn 暂存区的模式和新加的文件_撤销时放回() {
        let dir = crate::files::tests::TempDir::new();
        let (repo, op) = repo_run(&dir);
        std::fs::write(repo.join("a.txt"), "1").unwrap();
        fr_core::git::run(&repo, &["add", "a.txt"]).unwrap();
        let before = staged_entry(&repo, "a.txt");
        assert!(before.starts_with("100644 "), "{before}");
        let run = Run {
            op: &op,
            item: 0,
            root: repo.clone(),
            env: &[],
        };
        let files = vec!["a.txt".to_string(), "n.txt".to_string()];
        let data = overwrite(&run, files, true, false, |run| {
            run.must(Step::new(&["update-index", "--chmod=+x", "--", "a.txt"]))?;
            std::fs::write(run.root.join("n.txt"), "n").unwrap();
            run.must(Step::new(&["update-index", "--add", "--", "n.txt"]))?;
            Ok(())
        })
        .unwrap()
        .unwrap();
        assert!(staged_entry(&repo, "a.txt").starts_with("100755 "));
        let record: Overwritten = serde_json::from_value(data["overwritten"].clone()).unwrap();
        assert!(record.index_before.is_some());
        assert!(matches!(undo(&run, record), Ok(None)));
        assert_eq!(staged_entry(&repo, "a.txt"), before);
        assert_eq!(staged_entry(&repo, "n.txt"), "");
        assert!(!repo.join("n.txt").exists());
    }

    /// 先改了一个文件、后面一步没成：照样失败，已改的文件留撤销记录（放进这一项的 `data`），能放回。
    #[test]
    fn 做了一半没成_已改的留撤销记录() {
        let dir = crate::files::tests::TempDir::new();
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        fr_core::git::run(&repo, &["init", "-q"]).unwrap();
        std::fs::write(repo.join("a.txt"), "1").unwrap();
        std::fs::write(repo.join("b.txt"), "2").unwrap();
        let ops = crate::operation::Operations::default();
        let op = ops.start("test", &["x".into()]);
        let run = Run {
            op: &op,
            item: 0,
            root: repo.clone(),
            env: &[],
        };
        let files = vec!["a.txt".to_string(), "b.txt".to_string()];
        let result = overwrite(&run, files, false, false, |run| {
            std::fs::remove_file(run.root.join("a.txt")).unwrap();
            Err(Fail::Step)
        });
        assert!(matches!(result, Err(Fail::Step)));
        let data = op.snapshot().0.items[0].data.clone().expect("留了撤销记录");
        let record: Overwritten = serde_json::from_value(data["overwritten"].clone()).unwrap();
        assert_eq!(record.after[0], fr_core::workfile::Snap::Absent);
        assert_eq!(record.before[1], record.after[1]);
        assert!(matches!(undo(&run, record), Ok(None)));
        assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "1");

        // 什么都没改就没成：不留记录
        let op = ops.start("test", &["y".into()]);
        let run = Run {
            op: &op,
            item: 0,
            root: repo.clone(),
            env: &[],
        };
        let result = overwrite(&run, vec!["b.txt".into()], false, false, |_| {
            Err(Fail::Step)
        });
        assert!(matches!(result, Err(Fail::Step)));
        assert!(op.snapshot().0.items[0].data.is_none());
    }

    fn repo(dir: &crate::files::tests::TempDir) -> std::path::PathBuf {
        let repo = dir.0.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        fr_core::git::run(&repo, &["init", "-q"]).unwrap();
        repo
    }

    /// 丢弃后撤销：内容放回；Linux 上可执行位、符号链接、名字带换行的也放回。
    #[test]
    fn 丢弃后撤销放回原样() {
        let dir = crate::files::tests::TempDir::new();
        let repo = repo(&dir);
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        // 只有 Linux 上往里加
        #[allow(unused_mut)]
        let mut files = vec!["a.txt".to_string()];
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::write(repo.join("run.sh"), "#!/bin/sh\n").unwrap();
            let perm = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(repo.join("run.sh"), perm).unwrap();
            std::os::unix::fs::symlink("a.txt", repo.join("link")).unwrap();
            std::fs::write(repo.join("odd\nname"), "odd\n").unwrap();
            files.extend(["run.sh".into(), "link".into(), "odd\nname".into()]);
        }
        let ops = crate::operation::Operations::default();
        let op = ops.start("test", &["x".into()]);
        let run = Run {
            op: &op,
            item: 0,
            root: repo.clone(),
            env: &[],
        };
        let data = overwrite(&run, files.clone(), false, false, |run| {
            for file in &files {
                std::fs::remove_file(run.root.join(file)).unwrap();
            }
            Ok(())
        })
        .unwrap()
        .unwrap();
        let record: Overwritten = serde_json::from_value(data["overwritten"].clone()).unwrap();
        assert_eq!(record.lost(), 0);
        undo(&run, record).unwrap();
        assert_eq!(
            std::fs::read_to_string(repo.join("a.txt")).unwrap(),
            "one\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(repo.join("run.sh"))
                .unwrap()
                .permissions()
                .mode();
            assert_ne!(mode & 0o111, 0);
            let link = std::fs::read_link(repo.join("link")).unwrap();
            assert_eq!(link, Path::new("a.txt"));
            let odd = std::fs::read_to_string(repo.join("odd\nname")).unwrap();
            assert_eq!(odd, "odd\n");
        }
    }

    /// 旧版客户端带回来的记录没有细的样子：照旧只放回内容。
    #[test]
    fn 旧版记录照旧撤销() {
        let dir = crate::files::tests::TempDir::new();
        let repo = repo(&dir);
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        let ops = crate::operation::Operations::default();
        let op = ops.start("test", &["x".into()]);
        let run = Run {
            op: &op,
            item: 0,
            root: repo.clone(),
            env: &[],
        };
        let files = vec!["a.txt".to_string()];
        let data = overwrite(&run, files, false, false, |run| {
            std::fs::write(run.root.join("a.txt"), "two\n").unwrap();
            Ok(())
        })
        .unwrap()
        .unwrap();
        let mut record: Overwritten = serde_json::from_value(data["overwritten"].clone()).unwrap();
        record.shots = None;
        undo(&run, record).unwrap();
        assert_eq!(
            std::fs::read_to_string(repo.join("a.txt")).unwrap(),
            "one\n"
        );
    }
}
