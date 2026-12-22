//! `ssh file`：SSH 主机上的文件（`sftp.*`）。插件连的主机也一样用。

use anyhow::{Context as _, Result};
use fr_core::i18n::{tr, trc};
use fr_core::protocol::{Place, SftpEntry, SftpListing, SftpProgress, method as m};
use fr_core::tf;
use serde_json::{Value, json};

use super::args::SshFileCmd;
use super::client::Client;
use super::out::{self, Ctx, Table};
use super::path::absolute;
use super::ssh::find_host;

pub fn run(ctx: &Ctx, client: &mut Client, cmd: SshFileCmd) -> Result<()> {
    let store = client.store()?;
    let on = |host: &str, path: &str| -> Result<Place> {
        Ok(Place {
            host: Some(find_host(&store, host)?.id.clone()),
            path: path.to_string(),
        })
    };
    match cmd {
        SshFileCmd::List { host, path } => list(ctx, client, &on(&host, &path)?),
        SshFileCmd::Stat { host, path } => {
            let place = on(&host, &path)?;
            let Some(entry) = stat(client, &place)? else {
                return Err(out::not_found(trc("对象", "文件"), &path));
            };
            if ctx.json {
                return out::json(&entry_json(&entry));
            }
            out::fields(&[
                (tr("路径"), path),
                (tr("种类"), kind(entry.dir).into()),
                (tr("大小"), out::bytes(entry.size)),
                (tr("修改时间"), time(entry.mtime)),
                (tr("权限"), mode(entry.mode)),
            ])
        }
        SshFileCmd::Get {
            host,
            path,
            to,
            create,
        } => {
            let to = Place {
                host: None,
                path: absolute(&to),
            };
            copy(ctx, client, on(&host, &path)?, to, create)
        }
        SshFileCmd::Put {
            path,
            host,
            to,
            create,
        } => {
            let from = Place {
                host: None,
                path: absolute(&path),
            };
            copy(ctx, client, from, on(&host, &to)?, create)
        }
        SshFileCmd::Mkdir { host, path } => {
            client.call(m::SFTP_MKDIR, json!(on(&host, &path)?))?;
            Ok(())
        }
        SshFileCmd::Rename { host, path, to } => {
            let mut params = json!(on(&host, &path)?);
            params["to"] = json!(to);
            client.call(m::SFTP_RENAME, params)?;
            Ok(())
        }
        SshFileCmd::Chmod { host, mode, path } => {
            let bits = (u32::from_str_radix(&mode, 8).ok())
                .filter(|bits| *bits <= 0o7777)
                .ok_or_else(|| out::usage(tf!("权限无效：{mode}；示例：644", mode)))?;
            let mut params = json!(on(&host, &path)?);
            params["mode"] = json!(bits);
            client.call(m::SFTP_CHMOD, params)?;
            Ok(())
        }
        SshFileCmd::Delete { host, paths } => {
            let places = (out::targets_exact(paths)?.iter())
                .map(|path| on(&host, path))
                .collect::<Result<Vec<_>>>()?;
            let impact: Vec<String> =
                (places.iter().map(|place| format!("  {}", place.path))).collect();
            out::confirm(
                ctx,
                &impact,
                &tf!("删除 {n} 项？目录及其内容将一并删除。", n = places.len()),
            )?;
            for place in places {
                client.call(m::SFTP_REMOVE, json!(place))?;
            }
            Ok(())
        }
    }
}

fn list(ctx: &Ctx, client: &mut Client, place: &Place) -> Result<()> {
    let listing: SftpListing = client.call_as(m::SFTP_LIST, json!(place))?;
    if ctx.json {
        let items: Vec<Value> = listing.entries.iter().map(entry_json).collect();
        let mut whole = json!({ "path": listing.path, "items": items });
        if let Some(can) = &listing.can {
            whole["can"] = json!(can);
        }
        return out::json(&whole);
    }
    if ctx.quiet {
        return out::ids(listing.entries.iter().map(|entry| entry.name.as_str()));
    }
    let mut table = Table::new(&[tr("名称"), tr("大小"), tr("修改时间"), tr("权限")]);
    for entry in &listing.entries {
        let (name, size) = match entry.dir {
            true => (format!("{}/", entry.name), String::new()),
            false => (entry.name.clone(), out::bytes(entry.size)),
        };
        table.row(vec![name, size, time(entry.mtime), mode(entry.mode)]);
    }
    table.print()
}

fn stat(client: &mut Client, place: &Place) -> Result<Option<SftpEntry>> {
    let found = client.call(m::SFTP_STAT, json!(place))?;
    serde_json::from_value(found["entry"].clone()).context(tr("常驻进程返回的结果格式错误"))
}

/// 传一个文件或目录。目标是已有的目录时放到它里面，沿用来源的名字（和 cp 一样）。
fn copy(ctx: &Ctx, client: &mut Client, from: Place, mut to: Place, create: bool) -> Result<()> {
    let mut there = stat(client, &to)?;
    if there.as_ref().is_some_and(|there| there.dir) {
        let name = (from.path.trim_end_matches(['/', '\\']))
            .rsplit(['/', '\\'])
            .next()
            .filter(|name| !["", ".", "..", "~"].contains(name) && !name.ends_with(':'))
            .ok_or_else(|| out::usage(tf!("请指定具体的文件或目录：{path}", path = from.path)))?;
        to.path = format!("{}/{name}", to.path.trim_end_matches(['/', '\\']));
        there = stat(client, &to)?;
    }
    if there.is_some() {
        if create {
            return Err(out::failed(tf!("目标已存在：{path}", path = to.path)));
        }
        out::confirm(
            ctx,
            &[format!("  {}", to.path)],
            &tf!("覆盖 {name}？", name = to.path),
        )?;
    }
    let ask = json!({ "from": from, "to": to, "overwrite": there.is_some() });
    let id = client.send(m::SFTP_COPY, ask, &[])?;
    let (mut done, mut line) = (Value::Null, out::Moving::new());
    client.follow(id, &mut |chunk| {
        let value = chunk.result.unwrap_or_default();
        if chunk.last {
            done = value;
        } else if let Ok(step) = serde_json::from_value::<SftpProgress>(value) {
            let percent = match step.total {
                0 => String::new(),
                total => format!(" {}%", step.done * 100 / total),
            };
            line.show(&format!(
                "{} / {}{percent} {}",
                out::bytes(step.done),
                out::bytes(step.total),
                step.file
            ));
        }
        Ok(true)
    })?;
    drop(line);
    if ctx.json {
        done["path"] = json!(to.path);
        return out::json(&done);
    }
    if ctx.quiet {
        return out::ids([to.path.as_str()]);
    }
    let files = done["files"].as_u64().unwrap_or(0);
    let size = out::bytes(done["bytes"].as_u64().unwrap_or(0));
    outln!(
        "{}",
        tf!(
            "已传输 {files} 个文件，{size}：{path}",
            files,
            size,
            path = to.path
        )
    );
    Ok(())
}

fn entry_json(entry: &SftpEntry) -> Value {
    let mut value = json!(entry);
    out::times(&mut value, &["mtime"], &[]);
    value
}

fn kind(dir: bool) -> &'static str {
    match dir {
        true => tr("目录"),
        false => tr("文件"),
    }
}

fn mode(bits: u32) -> String {
    match bits {
        0 => String::new(),
        bits => format!("{bits:o}"),
    }
}

fn time(secs: u64) -> String {
    match secs {
        0 => String::new(),
        secs => out::local(secs),
    }
}
