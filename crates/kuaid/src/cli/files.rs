//! 文件：`fs`（常驻进程所在主机上的文件，经 `fs.*`）、`drop`（发进终端的文件）。

use std::io::{Read as _, Write as _};

use anyhow::{Context as _, Result};
use fr_core::i18n::{tr, trc};
use fr_core::protocol::{DropFile, FsEntry, FsExpect, FsStat, FsWritten, method as m};
use fr_core::tf;
use serde_json::{Value, json};

use super::args::{DropCmd, FsCmd};
use super::client::Client;
use super::out::{self, Ctx, Table};
use super::path::{absolute, absolute_exact, split, split_exact};

/// `fs write` 一次送多少：更大的分块写进临时文件（见 [`write_stream`]）。和读的一块一样大。
const CHUNK: u64 = fr_core::files::READ_MAX;

/// `fs.*` 的参数里说的是哪个文件。
pub(super) fn place(path: &str) -> Value {
    let (repo, path) = split(path);
    json!({ "repo": repo, "path": path })
}

/// 删除、覆盖用的 [`place`]：`..` 照目标主机的规矩认（见 [`absolute_exact`]）。
fn place_exact(path: &str) -> Result<Value> {
    let (repo, path) = split_exact(path)?;
    Ok(json!({ "repo": repo, "path": path }))
}

/// 两版比出来的改动：表格只列改了的行，文字是一份补丁。
fn changes(ctx: &Ctx, done: &fr_core::preview_diff::Compared) -> Result<()> {
    use fr_core::preview_diff::{Cell, Change, State};
    if ctx.json {
        return out::json(done);
    }
    out::raw_only(ctx)?;
    for (version, name) in [(&done.old, tr("旧版")), (&done.new, tr("新版"))] {
        let said = match version.state {
            State::Failed => version.why.clone(),
            State::Missing => tr("没有此文件").to_string(),
            State::Shown if version.cut && version.note.is_empty() => {
                tr("内容过长，已截断").to_string()
            }
            State::Shown => version.note.clone(),
        };
        if !said.is_empty() {
            errln!("{name}{}{said}", tr("："));
        }
    }
    if done.same {
        match done.said.is_empty() {
            true => errln!("{}", tr("内容无变化")),
            false => errln!("{}", done.said),
        }
        return Ok(());
    }
    if let Some(only) = &done.only {
        outln!("{}", only.plain().trim_end());
        return Ok(());
    }
    if !done.patch.is_empty() {
        outln!("{}", done.patch.trim_end());
        return Ok(());
    }
    // 格子里的换行会把一行拆开
    let one = |text: &str| fr_core::preview::one_line(text);
    for sheet in &done.sheets {
        let title = match sheet.was.as_str() {
            "" => sheet.name.clone(),
            was => format!("{was} → {}", sheet.name),
        };
        let mark = match sheet.state {
            Change::Added => "+",
            Change::Removed => "-",
            _ => "#",
        };
        outln!(
            "{}",
            format!("{mark} {title}  {}", sheet.summary()).trim_end()
        );
        if matches!(sheet.state, Change::Added | Change::Removed) {
            continue;
        }
        for (at, row) in sheet.rows.iter().enumerate() {
            // 列名那一行总写着：看得出各格是哪一列
            let mark = match row.state {
                Change::Same if at > 0 || !sheet.head => continue,
                Change::Same => " ",
                Change::Changed => "~",
                Change::Added => "+",
                Change::Removed => "-",
            };
            let number = row.at.new.or(row.at.old).unwrap_or(0);
            let cells: Vec<String> = (row.cells.iter())
                .map(|cell| match cell {
                    Cell::Same(text) => one(text),
                    Cell::Changed(old, new) => format!("[{} → {}]", one(old), one(new)),
                })
                .collect();
            outln!("{mark} {number}\t{}", cells.join("\t"));
        }
    }
    Ok(())
}

/// 标准输入写进 `path`：一块以内的一次写；更大的分块写进同一目录里的临时文件，写完再换上去，内存里
/// 最多一块。中途出错删掉临时文件，原来的文件不动。
fn write_stream(client: &mut Client, path: &str, create: bool) -> Result<()> {
    let (repo, rel) = split_exact(path)?;
    let mut stdin = std::io::stdin().lock();
    let mut first = Vec::new();
    (&mut stdin).take(CHUNK + 1).read_to_end(&mut first)?;
    if first.len() as u64 <= CHUNK {
        let params = json!({ "repo": repo, "path": rel, "create": create });
        client.call_with(m::FS_WRITE, params, &first)?;
        return Ok(());
    }
    let (dir, name) = rel.rsplit_once('/').unwrap_or(("", rel.as_str()));
    let part = format!(".{name}.kuai-{}.part", std::process::id());
    let temp = match dir.is_empty() {
        true => part,
        false => format!("{dir}/{part}"),
    };
    let mut copy = || -> Result<()> {
        let params = json!({ "repo": repo, "path": temp, "create": true });
        client.call_with(m::FS_WRITE, params, &first)?;
        let mut written = first.len() as u64;
        let mut chunk = Vec::new();
        loop {
            chunk.clear();
            (&mut stdin).take(CHUNK).read_to_end(&mut chunk)?;
            if chunk.is_empty() {
                break;
            }
            // 按位置写，不用 `append`：2.0 以前的 kuaid 不认它，会从头覆盖
            let params = json!({ "repo": repo, "path": temp, "offset": written });
            client.call_with(m::FS_PWRITE, params, &chunk)?;
            written += chunk.len() as u64;
        }
        let params = json!({ "repo": repo, "path": temp, "to": rel, "replace": !create });
        client.call(m::FS_RENAME, params)?;
        Ok(())
    };
    let result = copy();
    if result.is_err() {
        let params = json!({ "repo": repo, "path": temp, "kind": "file" });
        let _ = client.call(m::FS_REMOVE, params);
    }
    result
}

fn with(mut base: Value, extra: Value) -> Value {
    if let (Some(base), Some(extra)) = (base.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            base.insert(key.clone(), value.clone());
        }
    }
    base
}

fn entry_json(entry: &impl serde::Serialize) -> Value {
    let mut value = serde_json::to_value(entry).unwrap_or_default();
    out::times(&mut value, &[], &["mtime"]);
    value
}

pub fn fs(ctx: &Ctx, cmd: FsCmd) -> Result<()> {
    let mut client = Client::connect(true)?;
    match cmd {
        FsCmd::List { path, all } => {
            let listed = client.call(m::FS_LIST, with(place(&path), json!({ "all": all })))?;
            let items: Vec<FsEntry> = serde_json::from_value(listed["items"].clone())
                .context(tr("常驻进程返回的结果格式错误"))?;
            if ctx.json {
                let items: Vec<Value> = items.iter().map(entry_json).collect();
                return out::json(&json!({ "items": items }));
            }
            if ctx.quiet {
                return out::ids(items.iter().map(|entry| entry.name.as_str()));
            }
            let mut table = Table::new(&[tr("名称"), tr("大小"), tr("修改时间")]);
            for entry in &items {
                let (name, size) = match entry.dir {
                    true => (format!("{}/", entry.name), String::new()),
                    false => (entry.name.clone(), out::bytes(entry.size)),
                };
                table.row(vec![name, size, out::local(entry.mtime / 1000)]);
            }
            table.print()
        }
        FsCmd::Stat { path } => {
            let stat: FsStat = client.call_as(m::FS_STAT, place(&path))?;
            if !stat.exists {
                return Err(out::not_found(trc("对象", "文件"), &absolute(&path)));
            }
            if ctx.json {
                return out::json(&entry_json(&stat));
            }
            let mode = match stat.mode {
                0 => String::new(),
                mode => format!("{mode:o}"),
            };
            out::fields(&[
                (tr("路径"), absolute(&path)),
                (
                    tr("种类"),
                    if stat.dir { tr("目录") } else { tr("文件") }.into(),
                ),
                (tr("大小"), out::bytes(stat.size)),
                (tr("修改时间"), out::local(stat.mtime / 1000)),
                (tr("权限"), mode),
                (tr("只读"), out::yes_no(stat.readonly)),
            ])
        }
        FsCmd::Read { path } => {
            out::raw_only(ctx)?;
            let mut stdout = out::raw();
            let mut offset = 0u64;
            loop {
                let params = with(place(&path), json!({ "offset": offset }));
                let (result, bytes) = client.call_with(m::FS_READ, params, &[])?;
                let stat: FsStat =
                    serde_json::from_value(result).context(tr("常驻进程返回的结果格式错误"))?;
                if stat.dir {
                    return Err(out::usage(tf!("{path} 是目录", path = absolute(&path))));
                }
                stdout.write_all(&bytes)?;
                offset += bytes.len() as u64;
                if bytes.is_empty() || offset >= stat.size {
                    break;
                }
            }
            stdout.flush()?;
            Ok(())
        }
        FsCmd::Preview {
            path,
            diff: true,
            staged,
            commit,
            from,
            ..
        } => {
            use fr_core::repo::End;
            let to = match commit {
                Some(commit) => End::Commit(commit),
                None if staged => End::Index,
                None => End::Worktree,
            };
            // 仓库由文件所在的目录找
            let (root, path) = split(&path);
            let (repo, path) = match path.rsplit_once('/') {
                Some((dir, name)) => (format!("{root}{dir}"), name.to_string()),
                None => (root, path),
            };
            let ask = fr_core::preview_diff::Ask {
                repo,
                path,
                old_path: String::new(),
                from: from.map(End::Commit),
                to,
                merge_base: false,
            };
            let done = client.call_as(fr_core::preview_diff::METHOD, serde_json::to_value(ask)?)?;
            changes(ctx, &done)
        }
        FsCmd::Preview { path, agent, .. } => {
            let purpose = match agent {
                true => fr_core::preview::Purpose::Agent,
                false => fr_core::preview::Purpose::View,
            };
            let params = with(place(&path), json!({ "purpose": purpose }));
            let preview: fr_core::preview::Preview =
                client.call_as(fr_core::preview::METHOD, params)?;
            if ctx.json {
                return out::json(&preview);
            }
            out::raw_only(ctx)?;
            let mut stdout = out::raw();
            let text = preview.plain();
            stdout.write_all(text.as_bytes())?;
            if !text.ends_with('\n') {
                stdout.write_all(b"\n")?;
            }
            stdout.flush()?;
            if preview.cut {
                errln!("{}", tr("内容过长，已截断"));
            }
            Ok(())
        }
        FsCmd::Write { path, create } => {
            let target = absolute_exact(&path)?;
            let stat: FsStat = client.call_as(m::FS_STAT, place_exact(&path)?)?;
            if stat.dir {
                return Err(out::usage(tf!("{path} 是目录", path = target)));
            }
            // 覆盖已有的文件也算改用户的数据：和删除一样要确认（先问再读内容）
            if stat.exists && !create {
                out::confirm(
                    ctx,
                    &[format!("  {target}")],
                    &tf!("覆盖 {name}？", name = target),
                )?;
            }
            write_stream(&mut client, &path, create)
        }
        FsCmd::Rotate { path, degrees } => {
            let stat: FsStat = client.call_as(m::FS_STAT, place_exact(&path)?)?;
            if !stat.exists {
                return Err(out::not_found(trc("对象", "文件"), &absolute(&path)));
            }
            let turns = degrees.parse::<u16>().unwrap_or(90) / 90;
            let more = json!({ "turns": turns, "expect": FsExpect::from(stat) });
            let done: FsWritten = client.call_as(m::FS_ROTATE, with(place_exact(&path)?, more))?;
            if done.conflict {
                anyhow::bail!(tr("文件已被其他程序修改，未保存。"));
            }
            match ctx.json {
                true => out::json(&entry_json(&done.stat)),
                false => Ok(()),
            }
        }
        FsCmd::Delete { paths, dry_run } => {
            let paths: Vec<String> = (out::targets_exact(paths)?.iter())
                .map(|path| absolute_exact(path))
                .collect::<Result<_>>()?;
            let impact: Vec<String> = paths.iter().map(|path| format!("  {path}")).collect();
            if dry_run {
                if ctx.json {
                    return out::json(&json!({ "items": paths }));
                }
                if ctx.quiet {
                    return out::ids(paths.iter().map(String::as_str));
                }
                outln!("{}", tf!("将删除 {n} 项：", n = paths.len()));
                outln!("{}", impact.join("\n"));
                return Ok(());
            }
            out::confirm(
                ctx,
                &impact,
                &tf!("删除 {n} 项？目录及其内容将一并删除。", n = paths.len()),
            )?;
            for path in &paths {
                client.call(m::FS_REMOVE, place_exact(path)?)?;
            }
            Ok(())
        }
    }
}

pub fn drop_files(ctx: &Ctx, cmd: DropCmd) -> Result<()> {
    let mut client = Client::connect(true)?;
    match cmd {
        DropCmd::List => {
            let listed = client.call(m::DROP_LIST, json!({}))?;
            let items: Vec<DropFile> = serde_json::from_value(listed["items"].clone())
                .context(tr("常驻进程返回的结果格式错误"))?;
            if ctx.json {
                let items: Vec<Value> = (items.iter())
                    .map(|item| {
                        let mut value = serde_json::to_value(item).unwrap_or_default();
                        out::times(&mut value, &["modified"], &[]);
                        value
                    })
                    .collect();
                return out::json(&json!({ "items": items }));
            }
            if ctx.quiet {
                return out::ids(items.iter().map(|item| item.name.as_str()));
            }
            if items.is_empty() {
                errln!("{}", tr("暂无发送到终端的文件"));
                return Ok(());
            }
            let mut table = Table::new(&[tr("名称"), tr("大小"), tr("传入时间"), tr("路径")]);
            for item in &items {
                table.row(vec![
                    item.name.clone(),
                    out::bytes(item.size),
                    out::local(item.modified),
                    item.path.clone(),
                ]);
            }
            table.print()
        }
        DropCmd::Delete { names } => {
            let names = out::targets_exact(names)?;
            let impact: Vec<String> = names.iter().map(|name| format!("  {name}")).collect();
            out::confirm(ctx, &impact, &tf!("删除 {n} 个文件？", n = names.len()))?;
            for name in &names {
                client.call(m::DROP_DELETE, json!({ "name": name }))?;
            }
            Ok(())
        }
    }
}
