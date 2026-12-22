//! `kuai plugin`：此主机上的插件（见 `crate::native` 的 `installed.rs`）：装、确认、选哪家程序由谁做。

use std::io::BufReader;
use std::time::Duration;

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::pair::computer_name;
use fr_core::plugins::{
    self as api, GroupImpl, Named, Opener, Pick, Plugin, Plugins, Source, State, method as m,
};
use fr_core::program::Program;
use fr_core::tf;
use serde_json::json;

use super::args::{LangArg, PluginCmd};
use super::client::Client;
use super::library;
use super::out::{self, Ctx, Table};
use super::path::absolute;

pub fn plugin(ctx: &Ctx, cmd: PluginCmd) -> Result<()> {
    // 这几个读写这台电脑上的文件：经 `--host` 时碰不到那台主机的磁盘
    let local = matches!(
        cmd,
        PluginCmd::New { .. }
            | PluginCmd::Check { .. }
            | PluginCmd::Index { .. }
            | PluginCmd::Log { .. }
            | PluginCmd::Record { .. }
    );
    if local && super::client::remote().is_some() {
        return Err(out::usage(tr(
            "此命令需在插件所在的主机上运行，不支持 --host",
        )));
    }
    match cmd {
        PluginCmd::New { dir, lang } => return new(ctx, &dir, lang),
        PluginCmd::Check { dir } => return check(ctx, &dir),
        PluginCmd::Index { dir } => return library::index(ctx, &dir),
        _ => {}
    }
    let mut client = Client::connect(true)?;
    match cmd {
        PluginCmd::Dev { dir } => dev(ctx, &mut client, &dir),
        PluginCmd::Log { name, follow } => log(&mut client, &name, follow),
        PluginCmd::Record {
            session,
            dir,
            sample,
            about,
            force,
        } => record(ctx, &mut client, &session, &dir, &sample, about, force),
        PluginCmd::Commands => {
            let commands = fr_core::offers::of(&client.hello.machine, "command");
            if ctx.json {
                return out::json(&json!({ "commands": commands }));
            }
            if ctx.quiet {
                let ids: Vec<String> = commands.iter().map(|one| one.key()).collect();
                return out::ids(ids.iter().map(String::as_str));
            }
            let mut table = Table::new(&[tr("命令"), tr("名称"), tr("适用于")]);
            for one in &commands {
                let fr_core::offers::What::Command { wheres } = &one.what else {
                    continue;
                };
                let name = one.shown().to_string();
                table.row(vec![one.key(), name, wheres.join(tr("、"))]);
            }
            table.print()
        }
        PluginCmd::Show { name } => show(ctx, &mut client, &name),
        PluginCmd::Options {
            name,
            of,
            field,
            query,
            with,
        } => {
            let ask = api::OptionsAsk {
                plugin: name,
                of,
                field,
                values: with_values(&with)?,
                query: query.unwrap_or_default(),
                saved: String::new(),
            };
            let found: api::Options = client.call_as(m::FIELD_OPTIONS, json!(ask))?;
            if ctx.json {
                return out::json(&found);
            }
            if ctx.quiet {
                return out::ids(found.options.iter().map(|one| one.value.as_str()));
            }
            let mut table = Table::new(&[tr("值"), tr("名称"), tr("说明")]);
            for one in found.options {
                table.row(vec![one.value, one.text, one.detail]);
            }
            table.print()
        }
        PluginCmd::Reaches => {
            let reaches = fr_core::offers::of(&client.hello.machine, "reach");
            if ctx.json {
                return out::json(&json!({ "reaches": reaches }));
            }
            if ctx.quiet {
                let ids: Vec<String> = reaches.iter().map(|one| one.key()).collect();
                return out::ids(ids.iter().map(String::as_str));
            }
            if reaches.is_empty() {
                errln!("{}", tr("没有插件提供接入方式"));
                return Ok(());
            }
            let mut table = Table::new(&[tr("接入方式"), tr("名称"), tr("要填的项")]);
            for one in &reaches {
                let fields: Vec<String> = (one.fields.iter())
                    .map(|field| format!("{}（{}）", field.id, field.shown()))
                    .collect();
                let name = one.shown().to_string();
                table.row(vec![one.key(), name, fields.join(tr("、"))]);
            }
            table.print()
        }
        PluginCmd::Connects => {
            let connects = fr_core::offers::of(&client.hello.machine, "connect");
            if ctx.json {
                return out::json(&json!({ "connects": connects }));
            }
            if ctx.quiet {
                let ids: Vec<String> = connects.iter().map(|one| one.key()).collect();
                return out::ids(ids.iter().map(String::as_str));
            }
            if connects.is_empty() {
                errln!("{}", tr("没有插件提供连接方式"));
                return Ok(());
            }
            let mut table = Table::new(&[tr("连接方式"), tr("名称"), tr("视图"), tr("要填的项")]);
            for one in &connects {
                let way = crate::native::connects::way(one);
                let views: Vec<&str> = way.views.iter().map(|view| way.view_name(*view)).collect();
                let fields: Vec<String> = (one.fields.iter())
                    .map(|field| format!("{}（{}）", field.id, field.shown()))
                    .collect();
                table.row(vec![
                    one.key(),
                    one.shown().to_string(),
                    views.join(tr("、")),
                    fields.join(tr("、")),
                ]);
            }
            table.print()
        }
        PluginCmd::Run {
            command,
            session,
            file,
            repo,
            answer,
        } => {
            super::form::give(&answer)?;
            let (plugin, id) = command
                .split_once('/')
                .ok_or_else(|| out::usage(tr("命令应写成「插件名/命令」")))?;
            let target = match (session, file, repo) {
                (Some(session), _, _) => api::Target {
                    kind: "session".into(),
                    session,
                    ..api::Target::default()
                },
                (_, Some(file), _) => api::Target {
                    kind: "file".into(),
                    path: absolute(&file),
                    ..api::Target::default()
                },
                (_, _, Some(repo)) => api::Target {
                    kind: "repo".into(),
                    path: absolute(&repo),
                    ..api::Target::default()
                },
                _ => return Err(out::usage(tr("请用 --session、--file 或 --repo 指定对象"))),
            };
            let ask = api::RunAsk {
                plugin: plugin.to_string(),
                command: id.to_string(),
                target,
            };
            outcome(ctx, moving(&mut client, m::RUN, json!(ask))?)
        }
        PluginCmd::View {
            key,
            session,
            select,
            action,
            item,
            values,
            watch,
            answer,
        } => {
            super::form::give(&answer)?;
            let ask = super::page::View {
                key,
                session,
                select,
                action,
                item,
                values,
                watch,
            };
            super::page::view(ctx, &mut client, ask)
        }
        PluginCmd::Mention {
            query,
            cwd,
            session,
            limit,
        } => {
            client.require(fr_core::protocol::CAP_SHELLS)?;
            let query = query.trim_start_matches('@').to_string();
            if query.is_empty() {
                return Err(out::usage(tr("请填写 @ 之后的内容")));
            }
            let ask = api::MentionAsk {
                query: String::new(),
                cwd: match &session {
                    Some(_) => String::new(),
                    None => absolute(&cwd.unwrap_or_else(|| ".".into())),
                },
                session: session.unwrap_or_default(),
                limit: limit.unwrap_or_default(),
            };
            // 先起起来，同界面上刚打 `@` 的时候
            let _: api::Mentions = client.call_as(m::MENTION, json!(ask))?;
            let ask = api::MentionAsk { query, ..ask };
            let found: api::Mentions = client.call_as(m::MENTION, json!(ask))?;
            if ctx.json {
                return out::json(&found);
            }
            for (key, reason) in &found.failed {
                errln!("{key}{}{reason}", tr("："));
            }
            if ctx.quiet {
                return out::ids(found.items.iter().map(|one| one.text.as_str()));
            }
            if found.items.is_empty() {
                if fr_core::offers::of(&client.hello.machine, "mention").is_empty() {
                    errln!("{}", tr("没有插件提供 @ 候选"));
                } else {
                    errln!("{}", tr("没有匹配的候选"));
                }
                return Ok(());
            }
            let mut table = Table::new(&[tr("名称"), tr("说明"), tr("插入的内容"), tr("候选")]);
            for one in found.items {
                let text = one.text.lines().next().unwrap_or_default().to_string();
                table.row(vec![one.label, one.detail, text, one.mention]);
            }
            table.print()
        }
        PluginCmd::Links {
            text,
            program,
            repo,
            open,
            answer,
        } => {
            client.require(fr_core::protocol::CAP_SHELLS)?;
            super::form::give(&answer)?;
            let cwd = absolute(&repo.unwrap_or_else(|| ".".into()));
            links(
                ctx,
                &mut client,
                &text,
                &program.unwrap_or_default(),
                cwd,
                open,
            )
        }
        PluginCmd::Config { name, values } => {
            let list: Plugins = client.call_as(m::LIST, json!({}))?;
            let one = (list.plugins.iter())
                .find(|one| one.name == name)
                .ok_or_else(|| out::not_found(tr("插件"), &name))?;
            if one.settings.is_empty() {
                return Err(out::failed(tf!(
                    "插件「{name}」没有设置",
                    name = name.as_str()
                )));
            }
            if values.is_empty() {
                if ctx.json {
                    return out::json(&json!({
                        "settings": one.settings, "values": one.values, "set": one.set,
                    }));
                }
                let mut table = Table::new(&[tr("名称"), tr("说明"), tr("值")]);
                for field in &one.settings {
                    use fr_core::form::value_text;
                    let value = match (one.values.get(&field.id), &field.default) {
                        _ if one.set.contains(&field.id) => tr("已填").to_string(),
                        (None, default @ Some(_)) => {
                            tf!(
                                "{value}（默认）",
                                value = value_text(field, default.as_ref())
                            )
                        }
                        (value, _) => value_text(field, value),
                    };
                    table.row(vec![field.id.clone(), field.shown().to_string(), value]);
                }
                return table.print();
            }
            let ask = api::Configure {
                name: name.clone(),
                values: super::notify::parse(&one.settings, &values)?,
            };
            // 没提到的照原来的
            let mut merged = one.values.clone();
            merged.extend(ask.values);
            let ask = api::Configure {
                name: name.clone(),
                values: merged,
            };
            closing(ctx, &mut client, &name)?;
            let list: Plugins = client.call_as(m::CONFIGURE, json!(ask))?;
            done(
                ctx,
                &list,
                tf!("已保存「{name}」的设置", name = name.as_str()),
            )
        }
        PluginCmd::Hosts {
            source,
            values,
            user,
            key,
        } => hosts(ctx, &mut client, source, &values, user, key),
        PluginCmd::List => {
            let list: Plugins = client.call_as(m::LIST, json!({}))?;
            print_plugins(ctx, &list)
        }
        PluginCmd::Programs => {
            let list: Plugins = client.call_as(m::LIST, json!({}))?;
            print_programs(ctx, &list)?;
            if !ctx.json && !ctx.quiet && !list.openers.is_empty() {
                outln!("");
                print_openers(ctx, &list)?;
            }
            Ok(())
        }
        PluginCmd::Add { source } => {
            let before: Plugins = client.call_as(m::LIST, json!({}))?;
            let ask = library::source_of(&source);
            let list: Plugins =
                (client.call_as(m::ADD, json!(ask))).inspect_err(|_| library::hint(&ask.store))?;
            let had = |name: &str| before.plugins.iter().any(|old| old.name == name);
            // 没有新的：装着了，换的是来源的登录
            let from = crate::native::split_login(&ask.source).0;
            let added = (list.plugins.iter())
                .find(|one| one.name == ask.store || !had(&one.name))
                .or_else(|| list.plugins.iter().find(|one| one.source == from));
            match (ctx.json, ctx.quiet, added) {
                (true, _, _) => out::json(&list),
                (_, true, Some(one)) => out::ids([one.name.as_str()]),
                (_, _, Some(one)) if had(&one.name) => {
                    outln!(
                        "{}",
                        tf!("已更新「{name}」来源的登录", name = one.name.as_str())
                    );
                    Ok(())
                }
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
                    if let Some(line) = one.unsupported() {
                        outln!("{line}");
                    }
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
            closing(ctx, &mut client, &name)?;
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
        PluginCmd::Remove { name, data } => {
            let list: Plugins = client.call_as(m::LIST, json!({}))?;
            let one = find(&list, &name)?;
            let mut impact = vec![match one.dev {
                true => tf!(
                    "将解除插件「{name}」的关联，不删除 {dir}",
                    name = name.as_str(),
                    dir = one.dir.as_str()
                ),
                false => tf!(
                    "将卸载插件「{name}」并删除 {dir}",
                    name = name.as_str(),
                    dir = one.dir.as_str()
                ),
            }];
            impact.push(match (data, one.data) {
                (true, Some(bytes)) => tf!(
                    "将删除它保存的数据（{size}）。它修改过的程序配置不会还原。",
                    size = fr_core::files::human_size(bytes).as_str()
                ),
                (false, Some(_)) => {
                    tr("它保存的数据不会删除（加 --data 一并删除）。它修改过的程序配置不会还原。")
                        .to_string()
                }
                (_, None) => tr("它修改过的程序配置不会还原。").to_string(),
            });
            impact.extend(using_lines(&mut client, &name)?);
            out::confirm(ctx, &impact, tr("确认卸载？"))?;
            let ask = Named {
                name: name.clone(),
                data,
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
            let program = match one.program.is_empty() {
                true => String::new(),
                false => one.shown().0,
            };
            out::confirm(ctx, &api::confirm_lines(one, &program), tr("确认启用？"))?;
            let ask = Named {
                name: name.clone(),
                digest: one.digest.clone(),
                ..Named::default()
            };
            let list: Plugins = client.call_as(m::ENABLE, json!(ask))?;
            done(ctx, &list, tf!("已启用「{name}」", name = name.as_str()))
        }
        PluginCmd::Disable { name } => {
            let ask = Named {
                name: name.clone(),
                ..Named::default()
            };
            closing(ctx, &mut client, &name)?;
            let list: Plugins = client.call_as(m::DISABLE, json!(ask))?;
            done(ctx, &list, tf!("已停用「{name}」", name = name.as_str()))
        }
        PluginCmd::Outdated => {
            let list: Plugins = client.call_as(m::OUTDATED, json!({}))?;
            if ctx.json {
                return out::json(&list);
            }
            let newer: Vec<&Plugin> = (list.plugins.iter())
                .filter(|one| one.newer.is_some())
                .collect();
            if ctx.quiet {
                return out::ids(newer.iter().map(|one| one.name.as_str()));
            }
            let unchecked = (list.plugins.iter()).filter(|one| one.unchecked);
            if newer.is_empty() && unchecked.clone().next().is_none() {
                outln!("{}", tr("所有插件均为最新"));
            }
            for one in unchecked {
                outln!("{}  {}", one.name, tr("无法访问来源，未检查更新"));
            }
            for one in newer {
                match one.newer.as_deref() {
                    Some(commit) if !commit.is_empty() => {
                        outln!("{}  {} ({commit})", one.name, tr("有新版本"))
                    }
                    _ => outln!("{}  {}", one.name, tr("有新版本")),
                }
            }
            Ok(())
        }
        PluginCmd::Copy { name, to } => {
            let (mut pack, bytes) = client.call_with(m::EXPORT, json!({ "name": name }), &[])?;
            pack["from"] = json!(super::client::target().map_or_else(computer_name, String::from));
            let mut there = Client::to_host(&to)?;
            let (list, _) = there.call_with(m::IMPORT, pack, &bytes)?;
            if ctx.json {
                return out::json(&list);
            }
            if !ctx.quiet {
                outln!(
                    "{}",
                    tf!(
                        "已复制「{name}」到 {host}，尚未启用",
                        name = name.as_str(),
                        host = to.as_str()
                    )
                );
                outln!(
                    "{}",
                    tf!(
                        "启用请运行 kuai --host {host} plugin enable {name}",
                        host = to.as_str(),
                        name = name.as_str()
                    )
                );
            }
            Ok(())
        }
        PluginCmd::Use {
            program,
            plugin,
            group,
        } => {
            let plugin = match plugin.as_str() {
                "auto" => String::new(),
                name => name.to_string(),
            };
            if let Some(extension) = program.strip_prefix('.') {
                if group.is_some() {
                    return Err(out::usage(tr("扩展名不能与 --group 同时使用")));
                }
                let ask = Opener {
                    extension: extension.to_string(),
                    offer: plugin,
                };
                let list: Plugins = client.call_as(m::OPENER, json!(ask))?;
                return print_openers(ctx, &list);
            }
            let ask = Pick {
                program,
                group: group.unwrap_or_default(),
                plugin,
            };
            let list: Plugins = client.call_as(m::PICK, json!(ask))?;
            print_programs(ctx, &list)
        }
        PluginCmd::Search { query, refresh } => {
            library::search(ctx, &mut client, &query.join(" "), refresh)
        }
        PluginCmd::New { .. } | PluginCmd::Check { .. } | PluginCmd::Index { .. } => Ok(()),
    }
}

/// `名称=值` 收成值：种类由 kuaid 照清单核对，这里都当文字。
fn with_values(pairs: &[String]) -> Result<fr_core::form::Values> {
    (pairs.iter())
        .map(|pair| {
            let (id, text) = pair.split_once('=').ok_or_else(|| {
                out::usage(tf!("应写成「名称=值」：{text}", text = pair.as_str()))
            })?;
            Ok((id.to_string(), json!(text)))
        })
        .collect()
}

/// 命令、点开的链接做完了回的。命令行里不替人打开网址、不动剪贴板：照样写出来。
pub fn outcome(ctx: &Ctx, done: api::Outcome) -> Result<()> {
    if ctx.json {
        return out::json(&done);
    }
    for (field, reason) in &done.errors {
        errln!("{field}{}{reason}", tr("："));
    }
    let open = done.open.unwrap_or_default();
    for line in [
        &done.message,
        &done.url,
        &done.copy,
        &open.session,
        &open.file,
        &open.page,
    ] {
        if !line.is_empty() {
            outln!("{line}");
        }
    }
    Ok(())
}

/// `kuai plugin links`：`text` 里插件认出来的，点了做什么；`run` 是点一下。
fn links(
    ctx: &Ctx,
    client: &mut Client,
    text: &str,
    program: &str,
    cwd: String,
    run: bool,
) -> Result<()> {
    use fr_core::link_rule::{Rules, compile, holes};
    use fr_core::offers::What;
    use fr_core::term_link::Target;
    let offers = fr_core::offers::of(&client.hello.machine, "link");
    if offers.is_empty() {
        errln!("{}", tr("没有插件提供链接识别"));
        return Ok(());
    }
    let web: api::RepoWeb = client.call_as(m::LINK_WEB, json!({ "cwd": cwd }))?;
    let rules = Rules::new(&offers, program, &web.web);
    let found: Vec<(String, String, Option<String>)> = fr_core::md_link::scan_text(text, &rules)
        .into_iter()
        .filter_map(|spot| match spot.target {
            Target::Rule { link, text, url } => Some((link, text, url)),
            _ => None,
        })
        .collect();
    if run {
        let [(link, text, url)] = found.as_slice() else {
            return Err(out::usage(match found.is_empty() {
                true => tr("未识别到链接"),
                false => tr("识别到多个链接，请只写其中一个"),
            }));
        };
        let done = match url {
            Some(url) => api::Outcome {
                url: url.clone(),
                ..api::Outcome::default()
            },
            None => {
                let ask = api::LinkAsk {
                    link: link.clone(),
                    text: text.clone(),
                    session: String::new(),
                    cwd,
                };
                moving(client, m::LINK_OPEN, json!(ask))?
            }
        };
        return outcome(ctx, done);
    }
    // 对得上、网址却凑不齐的：说明差什么
    for one in &offers {
        let What::Link { pattern, url, .. } = &one.what else {
            continue;
        };
        if !compile(pattern).is_ok_and(|pattern| pattern.is_match(text)) {
            continue;
        }
        for hole in holes(url) {
            let name = one.shown();
            match hole {
                "web" if web.web.is_empty() => {
                    errln!(
                        "{}",
                        tf!("「{name}」不可用：目录不是仓库，或仓库没有网页", name)
                    )
                }
                "web" => {}
                at if at.parse::<usize>().is_ok() => {}
                field => errln!(
                    "{}",
                    tf!(
                        "「{name}」不可用：请填写插件「{plugin}」的设置 {field}",
                        name,
                        plugin = one.plugin,
                        field
                    )
                ),
            }
        }
    }
    if ctx.json {
        let all: Vec<_> = (found.iter())
            .map(|(link, text, url)| json!({ "link": link, "text": text, "url": url }))
            .collect();
        return out::json(&json!({ "links": all }));
    }
    if ctx.quiet {
        return out::ids(found.iter().map(|(_, text, _)| text.as_str()));
    }
    if found.is_empty() {
        errln!("{}", tr("未识别到链接"));
        return Ok(());
    }
    let mut table = Table::new(&[tr("文字"), tr("链接"), tr("名称"), tr("点击后")]);
    for (link, text, url) in found {
        let name = (offers.iter().find(|one| one.key() == link))
            .map_or(String::new(), |one| one.shown().to_string());
        let does = url.unwrap_or_else(|| tr("由插件处理").to_string());
        table.row(vec![text, link, name, does]);
    }
    table.print()
}

/// 调一个要插件做一阵的方法：它报的进度写在一行里（标准错误是终端时）。
fn moving<T: serde::de::DeserializeOwned>(
    client: &mut Client,
    method: &str,
    mut params: serde_json::Value,
) -> Result<T> {
    params["progress"] = json!(true);
    let id = client.send(method, params, &[])?;
    let (mut result, mut line) = (None, out::Moving::new());
    client.follow(id, &mut |chunk| {
        let value = chunk.result.unwrap_or_default();
        if chunk.last {
            result = Some(value);
        } else {
            let (now, text) = (&value["progress"], &value["progress"]["text"]);
            let percent = match (now["done"].as_u64(), now["total"].as_u64()) {
                (Some(done), Some(total)) if total > 0 => format!(" {}%", done * 100 / total),
                _ => String::new(),
            };
            line.show(&format!("{}{percent}", text.as_str().unwrap_or_default()));
        }
        Ok(true)
    })?;
    drop(line);
    Ok(serde_json::from_value(result.unwrap_or_default())?)
}

/// 插件现在开着的，逐个写一行；没有是空的。
fn using_lines(client: &mut Client, name: &str) -> Result<Vec<String>> {
    let using: api::Using = client.call_as(m::USING, json!({ "plugin": name }))?;
    if using.items.is_empty() {
        return Ok(Vec::new());
    }
    let head = tf!(
        "将关闭插件「{name}」正在使用的 {n} 项：",
        name,
        n = using.items.len()
    );
    let each = (using.items.iter())
        .map(|one| format!("· {} {}", fr_core::offers::label(&one.kind), one.name));
    Ok(std::iter::once(head).chain(each).collect())
}

/// 要停一下插件的（更新、停用、改设置）：有开着的先问。
fn closing(ctx: &Ctx, client: &mut Client, name: &str) -> Result<()> {
    let lines = using_lines(client, name)?;
    match lines.is_empty() {
        true => Ok(()),
        false => out::confirm(ctx, &lines, tr("是否继续？")),
    }
}

/// `kuai plugin show`
fn show(ctx: &Ctx, client: &mut Client, name: &str) -> Result<()> {
    let list: Plugins = client.call_as(m::LIST, json!({}))?;
    let Some(one) = list.plugins.iter().find(|one| one.name == name) else {
        return library::show(ctx, client, name)?.ok_or_else(|| out::not_found(tr("插件"), name));
    };
    let using: api::Using = client.call_as(m::USING, json!({ "plugin": name }))?;
    if ctx.json {
        return out::json(&json!({ "plugin": one, "using": using.items }));
    }
    if ctx.quiet {
        let offers: Vec<String> = (one.offers.iter()).map(|offer| offer.key()).collect();
        return out::ids(offers.iter().map(String::as_str));
    }
    let state = match (one.builtin, one.dev) {
        (true, _) => tr("随 Kuai 提供"),
        (_, true) => tr("开发模式"),
        _ => one.state.label(),
    };
    outln!("{} {}  {state}", one.name, one.version);
    let source = one.source_shown();
    let about = [one.about(), &one.note, &source, &one.dir];
    for line in about.into_iter().filter(|line| !line.is_empty()) {
        outln!("{line}");
    }
    if let Some(line) = one.unsupported() {
        outln!("{line}");
    }
    let program = (!one.program.is_empty()).then(|| one.shown());
    if let Some((program, groups)) = program {
        outln!("{program}{}{groups}", tr("："));
    }
    if !one.offers.is_empty() {
        outln!();
        let mut table = Table::new(&[tr("功能"), tr("编号"), tr("名称")]);
        for offer in &one.offers {
            table.row(vec![
                fr_core::offers::label(offer.what.kind()).to_string(),
                offer.key(),
                offer.shown().to_string(),
            ]);
        }
        table.print()?;
    }
    if !using.items.is_empty() {
        outln!();
        let mut table = Table::new(&[tr("正在使用"), tr("名称"), tr("客户端")]);
        for item in using.items {
            table.row(vec![
                fr_core::offers::label(&item.kind).to_string(),
                item.name,
                item.client,
            ]);
        }
        table.print()?;
    }
    Ok(())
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

fn program_name(id: &str) -> String {
    Program::by_id(id).map_or(id.to_string(), |program| program.name.to_string())
}

/// `kuai plugin hosts`：每次都请插件现列一遍。
fn hosts(
    ctx: &Ctx,
    client: &mut Client,
    source: Option<String>,
    values: &[String],
    user: Option<String>,
    key: Option<String>,
) -> Result<()> {
    let hosts = source.unwrap_or_default();
    let ask = api::SourceAsk {
        hosts: hosts.clone(),
    };
    let mut listed: api::Sources = client.call_as(m::HOSTS_REFRESH, json!(ask))?;
    if !values.is_empty() || user.is_some() || key.is_some() {
        let one = listed.sources.first();
        let one = one.ok_or_else(|| out::not_found(tr("主机来源"), &hosts))?;
        let mut merged = one.values.clone();
        if !values.is_empty() {
            merged.extend(super::notify::parse(&one.fields, values)?);
        }
        let key = match key.as_deref() {
            None | Some("") => key,
            Some(key) => Some(super::ssh::find_key(&client.store()?, key)?.id.clone()),
        };
        let ask = api::SourceSet {
            hosts,
            user,
            key,
            values: merged,
        };
        listed = client.call_as(m::HOSTS_CONFIGURE, json!(ask))?;
    }
    if ctx.json {
        return out::json(&listed);
    }
    let ids = || {
        (listed.sources.iter()).flat_map(|one| {
            let servers = one.found.servers.iter().map(|server| server.id.as_str());
            servers.chain(one.found.hosts.iter().map(|host| host.id.as_str()))
        })
    };
    if ctx.quiet {
        return out::ids(ids());
    }
    if listed.sources.is_empty() {
        errln!("{}", tr("没有插件提供主机来源"));
        return Ok(());
    }
    if ids().next().is_some() {
        let mut table = Table::new(&[
            tr("编号"),
            tr("名称"),
            tr("目标"),
            tr("来源"),
            tr("在线"),
            tr("备注"),
        ]);
        for one in &listed.sources {
            for server in &one.found.servers {
                table.row(vec![
                    server.id.clone(),
                    server.name.clone(),
                    server.shown_target(),
                    one.found.shown().to_string(),
                    out::yes_no(!one.found.off.contains(&server.id)),
                    String::new(),
                ]);
            }
            for host in &one.found.hosts {
                table.row(vec![
                    host.id.clone(),
                    host.name.clone(),
                    host.destination.clone(),
                    one.found.shown().to_string(),
                    out::yes_no(!one.found.off.contains(&host.id)),
                    host.note.clone().unwrap_or_default(),
                ]);
            }
        }
        table.print()?;
    }
    if let [one] = listed.sources.as_slice()
        && !one.found.error.is_empty()
    {
        let (name, reason) = (one.found.shown(), one.found.error.as_str());
        return Err(out::failed(tf!(
            "「{name}」列出主机失败：{reason}",
            name,
            reason
        )));
    }
    for one in &listed.sources {
        let name = one.found.shown();
        let none = one.found.hosts.is_empty() && one.found.servers.is_empty();
        match (one.found.error.as_str(), none) {
            ("", true) => errln!("{}", tf!("「{name}」没有列出主机", name)),
            ("", false) => {}
            (reason, _) => errln!("{}", tf!("「{name}」列出主机失败：{reason}", name, reason)),
        }
    }
    Ok(())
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
            (_, State::Enabled, _) if one.dev => tr("开发模式").to_string(),
            (_, State::Broken, note) if !note.is_empty() => {
                format!("{}{}{note}", State::Broken.label(), tr("："))
            }
            (_, state, _) => state.label().to_string(),
        };
        let state = match one.newer {
            Some(_) => format!("{state}{}{}", tr("，"), tr("有新版本")),
            None => state,
        };
        table.row(vec![
            one.name.clone(),
            one.version.clone(),
            one.shown().0,
            one.shown().1,
            state,
            one.source_shown(),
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

/// 几个插件都能打开的、指定过的文件由谁打开。
fn print_openers(ctx: &Ctx, list: &Plugins) -> Result<()> {
    if ctx.json {
        return out::json(list);
    }
    if ctx.quiet {
        return out::ids(list.openers.iter().map(|one| one.extension.as_str()));
    }
    if list.openers.is_empty() {
        return Ok(());
    }
    let mut table = Table::new(&[tr("扩展名"), tr("由谁打开"), tr("选择"), tr("可选")]);
    for one in &list.openers {
        table.row(vec![
            format!(".{}", one.extension),
            match one.by.as_str() {
                "" => "—".to_string(),
                by => by.to_string(),
            },
            match one.pick.as_str() {
                "" => tr("自动").to_string(),
                name => tf!("指定 {name}", name),
            },
            one.candidates.join(tr("、")),
        ]);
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

/// `kuai plugin new` 写出来的清单（仓库里的 `plugins/sdk/template`）：名字、怎么运行、需要什么照生成的换。
const TEMPLATE: &str = include_str!("../../../../plugins/sdk/template/plugin.toml");
const TEMPLATE_NAME: &str = "my-plugin";
const TEMPLATE_RUN: &str = "run = [\"node\", \"main.js\"]\nneeds = \"Node.js 18 以上\"\n";

/// 用这种语言写的：清单里那两行，和代码、SDK。
fn template(lang: LangArg) -> (&'static str, [(&'static str, &'static str); 2]) {
    match lang {
        LangArg::Js => (
            TEMPLATE_RUN,
            [
                (
                    "main.js",
                    include_str!("../../../../plugins/sdk/template/main.js"),
                ),
                ("kuai.js", include_str!("../../../../plugins/sdk/kuai.js")),
            ],
        ),
        LangArg::Python => (
            "run = [\"python3\", \"main.py\"]\nneeds = \"Python 3.9 以上\"\n",
            [
                (
                    "main.py",
                    include_str!("../../../../plugins/sdk/template/main.py"),
                ),
                ("kuai.py", include_str!("../../../../plugins/sdk/kuai.py")),
            ],
        ),
    }
}

/// `kuai plugin new <目录>`：照模板生成一个能运行的插件，名字取目录名。目录里有东西的不动。
fn new(ctx: &Ctx, dir: &str, lang: LangArg) -> Result<()> {
    let path = std::path::PathBuf::from(absolute(dir));
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !fr_plugin::manifest::valid_name(&name) {
        return Err(out::usage(tf!(
            "目录名用作插件名，只能包含小写字母、数字、-、_：{name}",
            name = name.as_str()
        )));
    }
    if std::fs::read_dir(&path).is_ok_and(|mut entries| entries.next().is_some()) {
        return Err(out::failed(tf!(
            "目录不为空：{path}",
            path = path.display()
        )));
    }
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(&path)?;
        // Windows 上编译的，源文件可能是 CRLF
        let unix = |text: &str| text.replace("\r\n", "\n");
        let (run, files) = template(lang);
        let manifest = unix(TEMPLATE)
            .replace(TEMPLATE_NAME, &name)
            .replace(TEMPLATE_RUN, run);
        std::fs::write(path.join("plugin.toml"), manifest)?;
        for (file, text) in files {
            std::fs::write(path.join(file), unix(text))?;
        }
        Ok(())
    };
    write().map_err(|err| {
        out::failed(tf!(
            "无法写入 {path}：{err}",
            path = path.display(),
            err = err
        ))
    })?;
    if ctx.json {
        return out::json(&json!({ "name": name, "dir": path }));
    }
    if ctx.quiet {
        return out::ids([path.to_string_lossy().as_ref()]);
    }
    outln!(
        "{}",
        tf!(
            "已生成插件「{name}」：{path}",
            name = name.as_str(),
            path = path.display()
        )
    );
    // 照敲进来的写，拷过去就能运行
    let dir = match dir.contains(' ') {
        true => format!("\"{dir}\""),
        false => dir.to_string(),
    };
    outln!(
        "{}",
        tf!("以开发模式运行：kuai plugin dev {dir}", dir = dir.as_str())
    );
    Ok(())
}

/// `kuai plugin dev <目录>`：开发模式，直接运行那个目录里的代码。
fn dev(ctx: &Ctx, client: &mut Client, dir: &str) -> Result<()> {
    let before: Plugins = client.call_as(m::LIST, json!({}))?;
    let ask = Source {
        source: absolute(dir),
        dev: true,
        ..Source::default()
    };
    let list: Plugins = client.call_as(m::ADD, json!(ask))?;
    let added =
        (list.plugins.iter()).find(|one| !before.plugins.iter().any(|old| old.name == one.name));
    match (ctx.json, ctx.quiet, added) {
        (true, _, _) => out::json(&list),
        (_, true, Some(one)) => out::ids([one.name.as_str()]),
        (_, _, Some(one)) => {
            let name = one.name.as_str();
            outln!(
                "{}",
                tf!(
                    "已关联「{name}」（开发模式）：直接运行 {dir} 中未经确认的代码，文件更改后自动重新启动",
                    name = name,
                    dir = one.dir.as_str()
                )
            );
            outln!(
                "{}",
                tf!(
                    "查看收发的消息请运行 kuai plugin log {name} -f",
                    name = name
                )
            );
            Ok(())
        }
        _ => Ok(()),
    }
}

/// `kuai plugin log <名称>`：开发模式的插件收发的消息（常驻进程记在它数据目录里的那个文件）。
fn log(client: &mut Client, name: &str, follow: bool) -> Result<()> {
    use std::io::{Read as _, Seek as _, SeekFrom};

    let list: Plugins = client.call_as(m::LIST, json!({}))?;
    let one = find(&list, name)?;
    if !one.dev {
        return Err(out::failed(tr("只记录开发模式的插件收发的消息")));
    }
    let path = (crate::dirs::home_dir().join(".kuai/plugin-data"))
        .join(name)
        .join(crate::native::TRACE_FILE);
    let mut at = 0u64;
    loop {
        match std::fs::File::open(&path) {
            Ok(mut file) => {
                let size = file.metadata().map_or(0, |meta| meta.len());
                // 插件重起了、文件记满了：从头再读
                if size < at {
                    at = 0;
                }
                if size > at && file.seek(SeekFrom::Start(at)).is_ok() {
                    let mut bytes = Vec::new();
                    let _ = file.take(size - at).read_to_end(&mut bytes);
                    // 只输出整行，剩下的半行下次再读
                    let whole = bytes
                        .iter()
                        .rposition(|byte| *byte == b'\n')
                        .map_or(0, |end| end + 1);
                    out!("{}", String::from_utf8_lossy(&bytes[..whole]));
                    at += whole as u64;
                }
            }
            Err(_) if !follow => {
                return Err(out::failed(tr("尚无记录：插件还未运行过")));
            }
            Err(_) => {}
        }
        if !follow {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// `kuai plugin record <会话> <目录> <样本>`：把终端现在的一屏存成 `<目录>/samples/<程序版本>/<样本>.json`。
fn record(
    ctx: &Ctx,
    client: &mut Client,
    session: &str,
    dir: &str,
    sample: &str,
    about: Option<String>,
    force: bool,
) -> Result<()> {
    let valid = !sample.is_empty()
        && (sample.chars()).all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.');
    if !valid {
        return Err(out::usage(tr("样本的名称只能包含字母、数字、-、_、.")));
    }
    let dir = std::path::PathBuf::from(dir);
    crate::native::read_manifest(&dir).map_err(out::failed)?;
    let all = super::session::list_sessions(client)?;
    let term = super::session::pick(&all, session)?.term.clone();
    let taken = client.call("talk.sample", json!({ "term": term }))?;
    if taken["screen"].is_null() {
        return Err(out::failed(tr("尚未读取到该终端的画面")));
    }
    // 程序的版本认不出时放进 unknown
    let version = match taken["inspect"]["version"].as_str() {
        Some(version) if !version.is_empty() => version.to_string(),
        _ => "unknown".to_string(),
    };
    let folder = dir.join("samples").join(&version);
    let path = folder.join(format!("{sample}.json"));
    if path.exists() && !force {
        return Err(out::failed(tf!(
            "样本已存在：{path}。覆盖请加 --force",
            path = path.display()
        )));
    }
    let mut saved = json!({
        "about": about.unwrap_or_default(),
        "screen": taken["screen"],
    });
    let judged = !taken["view"].is_null();
    if judged {
        saved["view"] = taken["view"].clone();
    }
    let text = serde_json::to_string_pretty(&saved)? + "\n";
    std::fs::create_dir_all(&folder)
        .and_then(|()| std::fs::write(&path, text))
        .map_err(|err| {
            out::failed(tf!(
                "无法写入 {path}：{err}",
                path = path.display(),
                err = err
            ))
        })?;
    if ctx.json {
        return out::json(&json!({ "path": path, "version": version, "view": judged }));
    }
    if ctx.quiet {
        return Ok(());
    }
    outln!("{}", tf!("已保存 {path}", path = path.display()));
    match judged {
        true => outln!(
            "{}",
            tr("其中的 view 是当前的识别结果，请核对；不正确时改成正确的结果。")
        ),
        false => outln!("{}", tr("该终端尚无识别结果，请在样本中写入期望的 view。")),
    }
    outln!("{}", tr("公开前请去掉画面中的个人信息（路径、账号）。"));
    Ok(())
}

/// `kuai plugin check <目录>`：不经常驻进程，在这里读清单（写错名字的键也找出来）、算摘要、起一次握手，
/// 再拿样本核对认画面的结果。
fn check(ctx: &Ctx, dir: &str) -> Result<()> {
    let dir = std::path::PathBuf::from(absolute(dir));
    let manifest = crate::native::read_manifest(&dir).map_err(out::failed)?;
    let digest = crate::native::digest(&dir).map_err(out::failed)?;
    let unread = std::fs::read_to_string(dir.join("plugin.toml"))
        .map(|text| fr_plugin::manifest::Manifest::unread(&text))
        .unwrap_or_default();
    let mut lines = vec![tf!(
        "清单：{name} {version}",
        name = manifest.name.as_str(),
        version = manifest.version.as_str()
    )];
    let (what, provides) = crate::native::provides(&manifest);
    if !provides.is_empty() {
        lines.push(format!("{what}{}{provides}", tr("：")));
    }
    if !manifest.runnable() {
        return Err(out::failed(tr("清单未写明如何运行（run）")));
    }
    let samples = samples(&dir);
    let wrong = match manifest.run.is_empty() {
        true => {
            lines.push(tr("仅含声明，无需运行").to_string());
            Vec::new()
        }
        false => {
            let probe = Probe::start(&manifest, &dir).map_err(out::failed)?;
            probe.handshake().map_err(out::failed)?;
            lines.push(tr("握手：通过").to_string());
            probe.views(&samples)
        }
    };
    if !samples.is_empty() {
        lines.push(tf!(
            "样本：{total} 个，{wrong} 个不一致",
            total = samples.len(),
            wrong = wrong.len()
        ));
    }
    if ctx.json {
        out::json(&json!({
            "name": manifest.name,
            "version": manifest.version,
            "digest": digest,
            "unread": unread,
            "samples": samples.len(),
            "wrong": wrong.iter().map(|(name, why)| json!({ "sample": name, "why": why })).collect::<Vec<_>>(),
            "ok": wrong.is_empty() && unread.is_empty(),
        }))?;
    } else if !ctx.quiet {
        for line in lines {
            outln!("{line}");
        }
        for (name, why) in &wrong {
            outln!("  {name}{}{why}", tr("："));
        }
    }
    if !wrong.is_empty() {
        return Err(out::failed(tr("样本的识别结果与记录的不一致")));
    }
    match unread.is_empty() {
        true => Ok(()),
        false => Err(out::failed(tf!(
            "清单中有无法识别的项：{keys}",
            keys = unread.join(tr("、"))
        ))),
    }
}

/// `<目录>/samples/<程序版本>/*.json`：名字（`版本/文件名`）和内容，按名字排。
fn samples(dir: &std::path::Path) -> Vec<(String, std::path::PathBuf)> {
    let mut found = Vec::new();
    for version in std::fs::read_dir(dir.join("samples"))
        .into_iter()
        .flatten()
        .flatten()
    {
        for file in std::fs::read_dir(version.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            let path = file.path();
            if path.extension().is_some_and(|ext| ext == "json") {
                let name = format!(
                    "{}/{}",
                    version.file_name().to_string_lossy(),
                    file.file_name().to_string_lossy()
                );
                found.push((name, path));
            }
        }
    }
    found.sort();
    found
}

/// 起着的一个插件（检查用）：丢掉时结束它。
struct Probe {
    peer: std::sync::Arc<fr_plugin::rpc::Peer>,
    child: std::process::Child,
    ponged: std::sync::Arc<std::sync::atomic::AtomicBool>,
    needs: String,
    /// 给它放数据的临时目录：装着的那份正在用的不碰
    data: std::path::PathBuf,
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.peer.close();
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.data);
    }
}

impl Probe {
    fn start(
        manifest: &fr_plugin::manifest::Manifest,
        dir: &std::path::Path,
    ) -> std::result::Result<Probe, String> {
        use fr_plugin::rpc::{Incoming, Peer};
        use std::process::Stdio;
        use std::sync::atomic::{AtomicBool, Ordering};

        let data = std::env::temp_dir().join(format!("kuai-plugin-check-{}", std::process::id()));
        let mut command =
            crate::native::plugin_command(manifest, dir, data.clone()).map_err(|err| err.said())?;
        command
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
                run = manifest.run.join(" "),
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
            fr_plugin::rpc::lines(BufReader::new(stderr), fr_plugin::rpc::LINE, |line, _| {
                errln!("{}", crate::launch_env::text_of(line));
                true
            });
        });
        let peer = Peer::new(stdin);
        let ponged = std::sync::Arc::new(AtomicBool::new(false));
        let (reader, seen) = (peer.clone(), ponged.clone());
        std::thread::spawn(move || {
            let on = |incoming| {
                if let Incoming::Notify { method, .. } = incoming
                    && method == "pong"
                {
                    seen.store(true, Ordering::SeqCst);
                }
            };
            reader.read(BufReader::new(stdout), on, |line| {
                let line = crate::native::stray(line);
                errln!("{}", tf!("标准输出中有非协议内容：{line}", line));
            });
        });
        Ok(Probe {
            peer,
            child,
            ponged,
            needs,
            data,
        })
    }

    /// 握手、发一次心跳等它回。
    fn handshake(&self) -> std::result::Result<(), String> {
        use fr_plugin::proto::{Initialize, Initialized};
        use std::sync::atomic::Ordering;

        let init = Initialize {
            protocol: fr_plugin::PROTOCOL,
            kuaid: crate::VERSION.to_string(),
            settings: Default::default(),
            os: fr_plugin::manifest::Os::here().id().to_string(),
        };
        let answer: Initialized = (self.peer)
            .call("initialize", json!(init), crate::native::HANDSHAKE)
            .and_then(|answer| fr_plugin::rpc::answer("initialize", answer))
            .map_err(|err| {
                tf!(
                    "握手失败：{err}{needs}",
                    err = err.said(),
                    needs = self.needs.as_str()
                )
            })?;
        if answer.protocol != fr_plugin::PROTOCOL {
            return Err(tf!(
                "协议版本不一致：插件为 {theirs}，此版本的 Kuai 为 {ours}",
                theirs = answer.protocol,
                ours = fr_plugin::PROTOCOL
            ));
        }
        self.peer.notify("ping", json!({ "n": 1 }));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !self.ponged.load(Ordering::SeqCst) {
            if std::time::Instant::now() >= deadline {
                return Err(tr("插件未回应心跳（ping）").to_string());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    }

    /// 每个样本的画面问一次 `view`，和样本里记的结果比。回不一致的：名字和原因。
    fn views(&self, samples: &[(String, std::path::PathBuf)]) -> Vec<(String, String)> {
        use fr_plugin::proto::{At, Screen, View, ViewAsk};

        let mut wrong = Vec::new();
        for (index, (name, path)) in samples.iter().enumerate() {
            let read = std::fs::read_to_string(path)
                .map_err(|err| err.to_string())
                .and_then(|text| {
                    serde_json::from_str::<serde_json::Value>(&text).map_err(|err| err.to_string())
                });
            let sample = match read {
                Ok(sample) => sample,
                Err(err) => {
                    wrong.push((name.clone(), tf!("无法读取：{err}", err = err)));
                    continue;
                }
            };
            let screen = match serde_json::from_value::<Screen>(sample["screen"].clone()) {
                Ok(screen) => screen,
                Err(err) => {
                    wrong.push((
                        name.clone(),
                        tf!("画面（screen）格式错误：{err}", err = err),
                    ));
                    continue;
                }
            };
            let Ok(expected) = serde_json::from_value::<View>(sample["view"].clone()) else {
                wrong.push((name.clone(), tr("未写明期望的结果（view）").to_string()));
                continue;
            };
            let ask = ViewAsk {
                at: At {
                    session: format!("check{index}"),
                    run: 1,
                    bind: 0,
                    serve: 1,
                },
                screen,
            };
            let answer: std::result::Result<View, _> = (self.peer)
                .call("view", json!(ask), Duration::from_secs(5))
                .and_then(|answer| fr_plugin::rpc::answer("view", answer));
            match answer {
                Ok(view) if view == expected => {}
                Ok(view) => wrong.push((
                    name.clone(),
                    tf!(
                        "现在识别为 {view}",
                        view = serde_json::to_string(&view).unwrap_or_default().as_str()
                    ),
                )),
                Err(err) => wrong.push((name.clone(), err.message)),
            }
        }
        wrong
    }
}
