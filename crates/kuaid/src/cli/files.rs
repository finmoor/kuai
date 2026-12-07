//! 文件：`fs`（常驻进程所在主机上的文件，经 `fs.*`）、`drop`（发进终端的文件）。

use std::io::{Read as _, Write as _};

use anyhow::{Context as _, Result};
use fr_core::i18n::{tr, trc};
use fr_core::protocol::{DropFile, FsEntry, FsStat, method as m};
use fr_core::tf;
use serde_json::{Value, json};

use super::args::{DropCmd, FsCmd};
use super::client::Client;
use super::out::{self, Ctx, Table};
use super::session::absolute;

/// `fs.*` 按「仓库根 + 相对路径」说：绝对路径拆成根（`/`、`C:\`）和后面的部分（用 `/`）。
fn split(path: &str) -> (String, String) {
    let full = absolute(path);
    let path = std::path::Path::new(&full);
    let mut root = String::new();
    let mut rest = Vec::new();
    for part in path.components() {
        match part {
            std::path::Component::Prefix(prefix) => {
                root.push_str(&prefix.as_os_str().to_string_lossy())
            }
            std::path::Component::RootDir => root.push(std::path::MAIN_SEPARATOR),
            std::path::Component::Normal(name) => rest.push(name.to_string_lossy().into_owned()),
            _ => {}
        }
    }
    (root, rest.join("/"))
}

fn place(path: &str) -> Value {
    let (repo, path) = split(path);
    json!({ "repo": repo, "path": path })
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
                .context(tr("kuaid 返回的结果格式错误"))?;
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
            let mut stdout = std::io::stdout().lock();
            let mut offset = 0u64;
            loop {
                let params = with(place(&path), json!({ "offset": offset }));
                let (result, bytes) = client.call_with(m::FS_READ, params, &[])?;
                let stat: FsStat =
                    serde_json::from_value(result).context(tr("kuaid 返回的结果格式错误"))?;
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
        FsCmd::Write { path, create } => {
            let mut bytes = Vec::new();
            std::io::stdin().read_to_end(&mut bytes)?;
            let params = with(place(&path), json!({ "create": create }));
            client.call_with(m::FS_WRITE, params, &bytes)?;
            Ok(())
        }
        FsCmd::Delete { paths, dry_run } => {
            let paths: Vec<String> = out::targets(paths)?
                .iter()
                .map(|path| absolute(path))
                .collect();
            let impact: Vec<String> = paths.iter().map(|path| format!("  {path}")).collect();
            if dry_run {
                println!("{}", tf!("将删除 {n} 项：", n = paths.len()));
                println!("{}", impact.join("\n"));
                return Ok(());
            }
            out::confirm(
                ctx,
                &impact,
                &tf!("删除这 {n} 项吗？目录及其内容将一并删除。", n = paths.len()),
            )?;
            for path in &paths {
                client.call(m::FS_REMOVE, place(path))?;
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
                .context(tr("kuaid 返回的结果格式错误"))?;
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
                eprintln!("{}", tr("暂无发送到终端的文件"));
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
            for name in out::targets(names)? {
                client.call(m::DROP_DELETE, json!({ "name": name }))?;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 绝对路径拆成根和其余() {
        #[cfg(unix)]
        assert_eq!(split("/home/a/x.txt"), ("/".into(), "home/a/x.txt".into()));
        #[cfg(windows)]
        assert_eq!(
            split(r"C:\Users\a\x.txt"),
            (r"C:\".into(), "Users/a/x.txt".into())
        );
    }
}
