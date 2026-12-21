//! `kuai plugin`：此主机上的插件（见 `crate::native` 的 `installed.rs`）：装、确认、选哪家程序由谁做。

use std::io::{BufRead as _, BufReader};
use std::time::Duration;

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::plugins::{
    self as api, GroupImpl, Named, Pick, Plugin, Plugins, Source, State, method as m,
};
use fr_core::program::Program;
use fr_core::tf;
use serde_json::json;

use super::args::PluginCmd;
use super::client::Client;
use super::out::{self, Ctx, Table};
use super::path::absolute;

pub fn plugin(ctx: &Ctx, cmd: PluginCmd) -> Result<()> {
    if let PluginCmd::Check { dir } = cmd {
        return check(ctx, &dir);
    }
    let mut client = Client::connect(true)?;
    match cmd {
        PluginCmd::List => {
            let list: Plugins = client.call_as(m::LIST, json!({}))?;
            print_plugins(ctx, &list)
        }
        PluginCmd::Programs => {
            let list: Plugins = client.call_as(m::LIST, json!({}))?;
            print_programs(ctx, &list)
        }
        PluginCmd::Add { source } => {
            let before: Plugins = client.call_as(m::LIST, json!({}))?;
            let ask = Source {
                source: source_arg(&source),
                ..Source::default()
            };
            let list: Plugins = client.call_as(m::ADD, json!(ask))?;
            let added = (list.plugins.iter())
                .find(|one| !before.plugins.iter().any(|old| old.name == one.name));
            match (ctx.json, ctx.quiet, added) {
                (true, _, _) => out::json(&list),
                (_, true, Some(one)) => out::ids([one.name.as_str()]),
                (_, _, Some(one)) => {
                    outln!(
                        "{}",
                        tf!("已安装「{name}」，尚未启用", name = one.name.as_str())
                    );
                    outln!(
                        "{}",
                        tf!(
                            "启用请运行 kuai plugin enable {name}",
                            name = one.name.as_str()
                        )
                    );
                    Ok(())
                }
                _ => Ok(()),
            }
        }
        PluginCmd::Update { name } => {
            let ask = Source {
                name: name.clone(),
                ..Source::default()
            };
            let list: Plugins = client.call_as(m::UPDATE, json!(ask))?;
            if ctx.json {
                return out::json(&list);
            }
            let state = (list.plugins.iter())
                .find(|one| one.name == name)
                .map_or(State::Enabled, |one| one.state);
            if !ctx.quiet {
                match state {
                    State::Changed => outln!(
                        "{}",
                        tf!(
                            "已更新「{name}」。文件已更改，请运行 kuai plugin enable {name} 重新确认",
                            name = name.as_str()
                        )
                    ),
                    _ => outln!("{}", tf!("已更新「{name}」", name = name.as_str())),
                }
            }
            Ok(())
        }
        PluginCmd::Remove { name } => {
            let list: Plugins = client.call_as(m::LIST, json!({}))?;
            let one = find(&list, &name)?;
            let impact = vec![
                tf!(
                    "将卸载插件「{name}」并删除 {dir}",
                    name = name.as_str(),
                    dir = one.dir.as_str()
                ),
                tr("它修改过的程序配置和它保存的数据不会删除。").to_string(),
            ];
            out::confirm(ctx, &impact, tr("确认卸载？"))?;
            let ask = Named {
                name: name.clone(),
                ..Named::default()
            };
            let list: Plugins = client.call_as(m::REMOVE, json!(ask))?;
            done(ctx, &list, tf!("已卸载「{name}」", name = name.as_str()))
        }
        PluginCmd::Enable { name } => {
            let list: Plugins = client.call_as(m::LIST, json!({}))?;
            let one = find(&list, &name)?;
            if one.state == State::Enabled {
                return done(ctx, &list, tf!("「{name}」已启用", name = name.as_str()));
            }
            if one.state == State::Broken {
                return Err(out::failed(one.note.clone()));
            }
            let program = (Program::by_id(&one.program))
                .map_or(one.program.clone(), |program| program.name.to_string());
            out::confirm(ctx, &api::confirm_lines(one, &program), tr("确认启用？"))?;
            let ask = Named {
                name: name.clone(),
                digest: one.digest.clone(),
            };
            let list: Plugins = client.call_as(m::ENABLE, json!(ask))?;
            done(ctx, &list, tf!("已启用「{name}」", name = name.as_str()))
        }
        PluginCmd::Disable { name } => {
            let ask = Named {
                name: name.clone(),
                ..Named::default()
            };
            let list: Plugins = client.call_as(m::DISABLE, json!(ask))?;
            done(ctx, &list, tf!("已停用「{name}」", name = name.as_str()))
        }
        PluginCmd::Use {
            program,
            plugin,
            group,
        } => {
            let ask = Pick {
                program: program.clone(),
                group: group.unwrap_or_default(),
                plugin: match plugin.as_str() {
                    "auto" => String::new(),
                    name => name.to_string(),
                },
            };
            let list: Plugins = client.call_as(m::PICK, json!(ask))?;
            print_programs(ctx, &list)
        }
        PluginCmd::Check { .. } => Ok(()),
    }
}

fn find<'a>(list: &'a Plugins, name: &str) -> Result<&'a Plugin> {
    (list.plugins.iter())
        .find(|one| one.name == name && !one.builtin)
        .ok_or_else(|| out::not_found(tr("插件"), name))
}

fn done(ctx: &Ctx, list: &Plugins, line: String) -> Result<()> {
    if ctx.json {
        return out::json(list);
    }
    if !ctx.quiet {
        outln!("{line}");
    }
    Ok(())
}

/// 来源：git 地址原样，目录写成绝对路径。
fn source_arg(source: &str) -> String {
    let git = ["http://", "https://", "ssh://", "git://", "git@"]
        .iter()
        .any(|prefix| source.starts_with(prefix));
    match git {
        true => source.to_string(),
        false => absolute(source),
    }
}

fn groups(ids: &[String]) -> String {
    let labels: Vec<String> = ids.iter().map(|id| api::group_label(id)).collect();
    labels.join(tr("、"))
}

fn program_name(id: &str) -> String {
    Program::by_id(id).map_or(id.to_string(), |program| program.name.to_string())
}

fn print_plugins(ctx: &Ctx, list: &Plugins) -> Result<()> {
    if ctx.json {
        return out::json(list);
    }
    if ctx.quiet {
        return out::ids(list.plugins.iter().map(|one| one.name.as_str()));
    }
    let mut table = Table::new(&[
        tr("名称"),
        tr("版本"),
        tr("程序"),
        tr("提供"),
        tr("状态"),
        tr("来源"),
    ])
    .cap(5, 48);
    for one in &list.plugins {
        let state = match (one.builtin, one.state, one.note.as_str()) {
            (true, _, _) => tr("随 Kuai 提供").to_string(),
            (_, State::Broken, note) if !note.is_empty() => {
                format!("{}{}{note}", State::Broken.label(), tr("："))
            }
            (_, state, _) => state.label().to_string(),
        };
        table.row(vec![
            one.name.clone(),
            one.version.clone(),
            program_name(&one.program),
            groups(&one.groups),
            state,
            one.source.clone(),
        ]);
    }
    table.print()
}

fn print_programs(ctx: &Ctx, list: &Plugins) -> Result<()> {
    if ctx.json {
        return out::json(list);
    }
    if ctx.quiet {
        return out::ids(list.programs.iter().map(|one| one.program.as_str()));
    }
    let mut table = Table::new(&[tr("程序"), tr("组"), tr("由谁提供"), tr("选择"), tr("可选")]);
    for program in &list.programs {
        for group in &program.groups {
            table.row(vec![
                program_name(&program.program),
                api::group_label(&group.group),
                match group.by.as_str() {
                    "" => "—".to_string(),
                    by => by.to_string(),
                },
                chosen(&program.pick, group),
                group.candidates.join(tr("、")),
            ]);
        }
    }
    table.print()
}

/// 这一组是怎么选的：自动、指定了整家、单独指定。
fn chosen(all: &str, group: &GroupImpl) -> String {
    match (group.pick.as_str(), all) {
        ("", "") => tr("自动").to_string(),
        ("", all) => tf!("指定 {name}", name = all),
        (pick, _) => tf!("单独指定 {name}", name = pick),
    }
}

/// `kuai plugin check <目录>`：不经常驻进程，在这里读清单、算摘要、起一次握手。
fn check(ctx: &Ctx, dir: &str) -> Result<()> {
    let dir = std::path::PathBuf::from(dir);
    let manifest = crate::native::read_manifest(&dir).map_err(out::failed)?;
    let digest = crate::native::digest(&dir).map_err(out::failed)?;
    let mut lines = vec![tf!(
        "清单：{name} {version}",
        name = manifest.name.as_str(),
        version = manifest.version.as_str()
    )];
    if let Some(agent) = &manifest.agent {
        let ids: Vec<String> = (agent.groups.iter())
            .map(|def| def.id.id().to_string())
            .collect();
        // 自己带定义的程序写它的名字
        let own = (manifest.program.as_ref()).filter(|def| def.id == agent.program);
        let program = own.map_or_else(|| program_name(&agent.program), |def| def.name.clone());
        lines.push(tf!(
            "程序：{program}；提供：{groups}",
            program = program.as_str(),
            groups = groups(&ids).as_str()
        ));
    }
    if manifest.run.is_empty() {
        return Err(out::failed(tr("清单未写明如何运行（run）")));
    }
    let hello = handshake(&manifest, &dir).map_err(out::failed)?;
    lines.push(tf!("握手：通过（{lanes}）", lanes = hello.as_str()));
    if ctx.json {
        return out::json(&json!({
            "name": manifest.name,
            "version": manifest.version,
            "digest": digest,
            "ok": true,
        }));
    }
    if !ctx.quiet {
        for line in lines {
            outln!("{line}");
        }
    }
    Ok(())
}

/// 起插件、握手、发一次心跳等它回，然后结束它。
fn handshake(
    manifest: &fr_plugin::manifest::Manifest,
    dir: &std::path::Path,
) -> std::result::Result<String, String> {
    use fr_plugin::proto::{Initialize, Initialized};
    use fr_plugin::rpc::{Incoming, Peer};
    use std::process::Stdio;
    use std::sync::atomic::{AtomicBool, Ordering};

    let (first, rest) = manifest.run.split_first().ok_or("run")?;
    let inside = dir.join(first);
    let mut command = match inside.is_file() {
        true => std::process::Command::new(inside),
        false => std::process::Command::new(first),
    };
    command
        .args(rest)
        .current_dir(dir)
        .env("KUAI_PLUGIN_DIR", dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let needs = match manifest.needs.as_str() {
        "" => String::new(),
        needs => tf!("（需要 {needs}）", needs = needs),
    };
    let mut child = command.spawn().map_err(|err| {
        tf!(
            "无法运行 {run}：{err}{needs}",
            run = first,
            err = err,
            needs = needs
        )
    })?;
    let (Some(stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        let _ = child.kill();
        return Err(tr("无法运行插件").to_string());
    };
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(|line| line.ok()) {
            errln!("{line}");
        }
    });
    let peer = Peer::new(stdin);
    let ponged = std::sync::Arc::new(AtomicBool::new(false));
    let (reader, seen) = (peer.clone(), ponged.clone());
    std::thread::spawn(move || {
        reader.read(BufReader::new(stdout), |incoming| {
            if let Incoming::Notify { method, .. } = incoming
                && method == "pong"
            {
                seen.store(true, Ordering::SeqCst);
            }
        });
    });
    let init = Initialize {
        protocol: fr_plugin::PROTOCOL,
        kuaid: crate::VERSION.to_string(),
        os: fr_plugin::manifest::Os::here().id().to_string(),
    };
    let checked = (|| {
        let answer: Initialized = peer
            .call("initialize", json!(init), Duration::from_secs(10))
            .and_then(fr_plugin::rpc::params)
            .map_err(|err| tf!("握手失败：{err}{needs}", err = err.message, needs = needs))?;
        if answer.protocol != fr_plugin::PROTOCOL {
            return Err(tf!(
                "协议版本不一致：插件为 {theirs}，此版本的 Kuai 为 {ours}",
                theirs = answer.protocol,
                ours = fr_plugin::PROTOCOL
            ));
        }
        peer.notify("ping", json!({ "n": 1 }));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !ponged.load(Ordering::SeqCst) {
            if std::time::Instant::now() >= deadline {
                return Err(tr("插件未回应心跳（ping）").to_string());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(format!(
            "watch {}, act {}",
            answer.lanes.watch, answer.lanes.act
        ))
    })();
    peer.close();
    let _ = child.kill();
    let _ = child.wait();
    checked
}
