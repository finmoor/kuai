//! `kuai plugin`：此主机上的插件（见 `crate::native` 的 `installed.rs`）：装、确认、选哪家程序由谁做。

use anyhow::Result;
use fr_core::i18n::{tr, trc};
use fr_core::pair::computer_name;
use fr_core::plugins::{
    self as api, GroupImpl, Named, Opener, Pick, Plugin, Plugins, Source, Spread, State,
    method as m,
};
use fr_core::program::Program;
use fr_core::store::Op;
use fr_core::tf;
use serde_json::json;

use super::args::{LangArg, OnOffArg, PluginCmd};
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
            | PluginCmd::Call { .. }
            | PluginCmd::Record { .. }
    );
    // 还没连：看的是写没写 `--host`
    if local && super::client::target().is_some() {
        return Err(out::usage(tr(
            "此命令需在插件所在的主机上运行，不支持 --host",
        )));
    }
    match cmd {
        PluginCmd::New { dir, lang } => return new(ctx, &dir, lang),
        PluginCmd::Check { dir } => return super::probe::check(ctx, &dir),
        PluginCmd::Call {
            dir,
            calls,
            set,
            wait,
            answer,
        } => {
            super::form::give(&answer)?;
            return super::probe::call(ctx, &dir, calls, &set, wait.as_deref());
        }
        _ => {}
    }
    let mut client = Client::connect(true)?;
    match cmd {
        PluginCmd::Dev { dir } => dev(ctx, &mut client, &dir),
        PluginCmd::Log { name, follow, tail } => {
            let ask = api::LogAsk {
                name,
                follow,
                limit: tail.unwrap_or(0),
                // 整条都要：拿它当测试的数据
                cut: usize::MAX,
            };
            log(ctx, &mut client, ask)
        }
        PluginCmd::Record {
            session,
            dir,
            sample,
            about,
            force,
        } => record(ctx, &mut client, &session, &dir, &sample, about, force),
        PluginCmd::Commands { place } => {
            use fr_core::offers::{WHERES, What, commands, of, where_label};
            let machine = &client.hello.machine;
            let commands = match &place {
                None => of(machine, "command"),
                Some(place) if WHERES.contains(&place.as_str()) => commands(machine, place),
                Some(place) => return Err(out::usage(tf!("没有这个位置：{place}", place))),
            };
            if ctx.json {
                return out::json(&json!({ "commands": commands }));
            }
            if ctx.quiet {
                let ids: Vec<String> = commands.iter().map(|one| one.key()).collect();
                return out::ids(ids.iter().map(String::as_str));
            }
            let mut table = Table::new(&[tr("命令"), tr("名称"), tr("适用于")]);
            for one in &commands {
                let What::Command { wheres, slash } = &one.what else {
                    continue;
                };
                let label = |place: &String| match place.as_str() {
                    "input" => format!("{} /{slash}", where_label(place)),
                    place => where_label(place).to_string(),
                };
                let wheres: Vec<String> = wheres.iter().map(label).collect();
                table.row(vec![
                    one.key(),
                    one.shown().to_string(),
                    wheres.join(tr("、")),
                ]);
            }
            table.print()
        }
        PluginCmd::Show { name, source } => show(ctx, &mut client, &name, source),
        PluginCmd::Options {
            name,
            of,
            field,
            query,
            with,
        } => {
            // 填的是插件的设置：没写的照存着的
            let mut values = match of.as_str() {
                "setting" => {
                    let list: Plugins = client.call_as(m::LIST, json!({}))?;
                    let one = list.plugins.into_iter().find(|one| one.name == name);
                    one.ok_or_else(|| out::not_found(tr("插件"), &name))?.values
                }
                _ => Default::default(),
            };
            values.extend(with_values(&with)?);
            let ask = api::OptionsAsk {
                plugin: name,
                of,
                field,
                values,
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
            let mut table = Table::new(&[
                trc("字段", "连接方式"),
                tr("名称"),
                tr("视图"),
                tr("要填的项"),
            ]);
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
            on,
            answer,
        } => {
            super::form::give(&answer)?;
            let (plugin, id) = command
                .split_once('/')
                .ok_or_else(|| out::usage(tr("命令应写成「插件名/命令」")))?;
            let ask = api::RunAsk {
                plugin: plugin.to_string(),
                command: id.to_string(),
                target: target(on)?,
            };
            let mut done = moving(&mut client, m::RUN, json!(ask))?;
            insert(&mut done, &mut |method, params| client.call(method, params))?;
            outcome(ctx, done)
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
        PluginCmd::Context { cwd, program } => {
            let ask = api::BackgroundAsk {
                cwd: absolute(&cwd.unwrap_or_else(|| ".".into())),
                program,
                ..Default::default()
            };
            let found: api::Background = client.call_as(m::CONTEXT, json!(ask))?;
            if ctx.json {
                return out::json(&found);
            }
            for (key, reason) in &found.left {
                errln!("{key}{}{reason}", tr("："));
            }
            match found.parts.is_empty() {
                true => errln!("{}", tr("没有插件提供背景资料")),
                false => outln!("{}", found.write()),
            }
            Ok(())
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
            let mut one = (list.plugins.iter())
                .find(|one| one.name == name)
                .cloned()
                .ok_or_else(|| out::not_found(tr("插件"), &name))?;
            // 别的主机的几格用 `--host` 在那台上填
            one.settings.retain(|field| !field.id.contains('@'));
            one.values.retain(|id, _| !id.contains('@'));
            for field in &mut one.settings {
                field.host.clear();
            }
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
                        // 写成引用的看得到
                        (None, _) if one.set.contains(&field.id) => tr("已填").to_string(),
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
                values: super::notify::over(&one.settings, &one.values, &values)?,
            };
            closing(ctx, &mut client, &name)?;
            let list: Plugins = client.call_as(m::CONFIGURE, json!(ask))?;
            done(
                ctx,
                &list,
                tf!("已保存「{name}」的设置", name = name.as_str()),
            )
        }
        PluginCmd::Secrets { source: None, .. } => {
            let sources = fr_core::offers::of(&client.hello.machine, "secret");
            if ctx.json {
                return out::json(&json!({ "secrets": sources }));
            }
            if ctx.quiet {
                let ids: Vec<String> = sources.iter().map(|one| one.key()).collect();
                return out::ids(ids.iter().map(String::as_str));
            }
            if sources.is_empty() {
                errln!("{}", tr("没有插件提供密钥来源"));
                return Ok(());
            }
            let mut table = Table::new(&[tr("来源"), tr("名称")]);
            for one in &sources {
                table.row(vec![one.key(), one.shown().to_string()]);
            }
            table.print()
        }
        PluginCmd::Secrets {
            source: Some(source),
            query,
        } => {
            let ask = api::SecretsAsk {
                secret: source,
                query: query.unwrap_or_default(),
            };
            let found: api::Secrets = client.call_as(m::SECRET_LIST, json!(ask))?;
            if ctx.json {
                return out::json(&found);
            }
            if ctx.quiet {
                return out::ids(found.items.iter().map(|one| one.name.as_str()));
            }
            if found.items.is_empty() {
                errln!("{}", tr("没有匹配的条目"));
                return Ok(());
            }
            let mut table = Table::new(&[tr("条目"), tr("名称"), tr("说明")]);
            for one in found.items {
                table.row(vec![one.name, one.label, one.detail]);
            }
            table.print()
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
        PluginCmd::Add { what, source } => add(ctx, &mut client, out::targets(what)?, source),
        PluginCmd::Update { names } => update(ctx, &mut client, names),
        PluginCmd::AutoUpdate { set } => auto_update(ctx, &mut client, set),
        PluginCmd::Remove { name, data } => {
            let list: Plugins = client.call_as(m::LIST, json!({}))?;
            if data && !list.plugins.iter().any(|one| one.name == name) {
                // 早先卸载时没一起删的
                let impact = tf!(
                    "插件「{name}」未安装。将删除它留下的设置和数据。",
                    name = name.as_str()
                );
                out::confirm(ctx, &[impact], tr("确认删除？"))?;
                let ask = Named {
                    name: name.clone(),
                    data,
                    ..Named::default()
                };
                let list: Plugins = client.call_as(m::REMOVE, json!(ask))?;
                let gone = tf!("已删除「{name}」留下的设置和数据", name = name.as_str());
                return done(ctx, &list, gone);
            }
            let one = find(&list, &name)?;
            if one.builtin {
                return Err(out::failed(tf!(
                    "插件「{name}」随 Kuai 提供，不能卸载",
                    name = name.as_str()
                )));
            }
            // 填过设置的、存过数据的
            let keeps = one.data.is_some() || !one.values.is_empty() || !one.set.is_empty();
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
                    "将删除它的设置和数据（{size}）。它修改过的程序配置不会还原。",
                    size = fr_core::files::human_size(bytes).as_str()
                ),
                (true, None) if keeps => {
                    tr("将删除它的设置。它修改过的程序配置不会还原。").to_string()
                }
                (false, _) if keeps => {
                    tr("它的设置和数据不会删除（加 --data 一并删除）。它修改过的程序配置不会还原。")
                        .to_string()
                }
                _ => tr("它修改过的程序配置不会还原。").to_string(),
            });
            impact.extend(using_lines(&mut client, &name)?);
            out::confirm(ctx, &impact, tr("确认卸载？"))?;
            let ask = Named {
                name: name.clone(),
                data,
                ..Named::default()
            };
            let list: Plugins = client.call_as(m::REMOVE, json!(ask))?;
            let gone = match keeps && !data {
                true => tf!(
                    "已卸载「{name}」。它的设置和数据仍保留，删除请运行 kuai plugin remove {name} --data",
                    name = name.as_str()
                ),
                false => tf!("已卸载「{name}」", name = name.as_str()),
            };
            done(ctx, &list, gone)
        }
        PluginCmd::Enable { names, hosts } => {
            let names = distinct(out::targets(names)?);
            let span = match hosts {
                Some(text) => Some(super::pick::span(&mut client, &text)?),
                None => None,
            };
            let Some(span) = span else {
                return match names.as_slice() {
                    [only] => enable(ctx, &mut client, only),
                    names => enable_all(ctx, &mut client, names),
                };
            };
            // 还要改用在哪几台：改完了才输出
            let hush = Ctx {
                json: false,
                quiet: ctx.json || ctx.quiet,
                yes: ctx.yes,
            };
            // 不在这台上用的，这台不用确认
            let mut done = match span.on(&client.hello.machine) {
                true => match names.as_slice() {
                    [only] => enable(&hush, &mut client, only),
                    names => enable_all(&hush, &mut client, names),
                },
                false => Ok(()),
            };
            let mut list = None;
            for name in names {
                let span = span.clone();
                match client.call_as::<Plugins>(m::SPAN, json!(Spread { name, span })) {
                    Ok(now) => list = Some(now),
                    Err(err) => done = done.and(Err(err)),
                }
            }
            match list.filter(|_| ctx.json) {
                Some(list) => out::json(&list).and(done),
                None => done,
            }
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
            let list: Plugins = client.call_as(m::LIST, json!({}))?;
            let ask = Pick {
                program: program_id(&list, &program)?,
                group: group.unwrap_or_default(),
                plugin,
            };
            let list: Plugins = client.call_as(m::PICK, json!(ask))?;
            print_programs(ctx, &list)
        }
        PluginCmd::Search {
            query,
            source,
            refresh,
        } => library::search(ctx, &mut client, &query.join(" "), source, refresh),
        PluginCmd::Source(cmd) => super::source::source(ctx, cmd),
        PluginCmd::New { .. } | PluginCmd::Check { .. } | PluginCmd::Call { .. } => Ok(()),
    }
}

/// `kuai plugin run` 后面写的对象。
fn target(on: super::args::RunOn) -> Result<api::Target> {
    let mut target = api::Target {
        session: on.session.unwrap_or_default(),
        ..api::Target::default()
    };
    let repo = |repo: Option<String>| absolute(&repo.unwrap_or_else(|| ".".into()));
    let kind = if on.app {
        "app"
    } else if let Some(item) = on.message {
        target.item = item;
        "message"
    } else if let Some(url) = on.link {
        target.url = url;
        "link"
    } else if let Some(text) = on.input {
        target.text = text;
        "input"
    } else if let Some(file) = on.file {
        // `src/main.rs:12`；`C:\\a` 后面不是数字
        let (path, line) = (file.rsplit_once(':'))
            .and_then(|(path, line)| Some((path, line.parse().ok()?)))
            .unwrap_or((&file, 0));
        (target.path, target.line) = (absolute(path), line);
        "file"
    } else if !target.session.is_empty() {
        "session"
    } else if let Some(commit) = on.commit {
        (target.path, target.commit) = (repo(on.repo), commit);
        "commit"
    } else if let Some(branch) = on.branch {
        (target.path, target.branch) = (repo(on.repo), branch);
        "branch"
    } else if on.repo.is_some() {
        target.path = repo(on.repo);
        "repo"
    } else {
        return Err(out::usage(tr("请指定对象，如 --session、--file、--repo")));
    };
    target.kind = kind.to_string();
    Ok(target)
}

/// `名称=值` 收成值：种类由 kuaid 照清单核对，这里都当文字。
fn with_values(pairs: &[String]) -> Result<fr_core::form::Values> {
    let typed = super::form::typed(pairs)?;
    Ok(typed
        .into_iter()
        .map(|(id, text)| (id, json!(text)))
        .collect())
}

/// 做完了要往会话里插字的：没有对话的贴进终端，有对话的留着写出来（贴进去的看着对话的人看不到，还会挡住
/// 下一句）。`call`：问 kuaid。
pub fn insert(
    done: &mut api::Outcome,
    call: &mut dyn FnMut(&str, serde_json::Value) -> Result<serde_json::Value>,
) -> Result<()> {
    use fr_core::protocol::{SessionInsert, TermInfo, method as calls};
    let Some(insert) = &done.insert else {
        return Ok(());
    };
    let mut listed = call(calls::SESSION_LIST, json!({}))?;
    let all: Vec<TermInfo> = serde_json::from_value(listed["items"].take())?;
    let talks = (all.iter()).any(|info| info.term == insert.session && info.talks());
    if !talks {
        let ask = SessionInsert {
            term: insert.session.clone(),
            text: insert.text.clone(),
        };
        call(calls::SESSION_INSERT, json!(ask))?;
        done.insert = None;
    }
    Ok(())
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
    let insert = done.insert.unwrap_or_default();
    for line in [
        &done.message,
        &done.url,
        &done.copy,
        &insert.text,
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
        let mut done = match url {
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
        insert(&mut done, &mut |method, params| client.call(method, params))?;
        return outcome(ctx, done);
    }
    // 对得上、却不算的：说明差什么
    for one in &offers {
        let What::Link {
            pattern,
            url,
            programs,
        } = &one.what
        else {
            continue;
        };
        if !compile(pattern).is_ok_and(|pattern| pattern.is_match(text)) {
            continue;
        }
        if !programs.is_empty() && !programs.iter().any(|one| one == program) {
            let names: Vec<String> = programs.iter().map(|id| program_name(id)).collect();
            errln!(
                "{}",
                tf!(
                    "「{name}」仅用于 {programs} 的会话（--program {id}）",
                    name = one.shown(),
                    programs = names.join(tr("、")),
                    id = programs[0].as_str()
                )
            );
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

/// `kuai plugin update`：不写名称的是全部有新版的。有没成的，别的照样更新，退出码 1。
fn update(ctx: &Ctx, client: &mut Client, names: Vec<String>) -> Result<()> {
    let mut list: Plugins = client.call_as(
        match names.is_empty() {
            true => m::OUTDATED,
            false => m::LIST,
        },
        json!({}),
    )?;
    let names = match names.is_empty() {
        false => names,
        true => (list.plugins.iter())
            .filter(|one| one.newer.is_some())
            .map(|one| one.name.clone())
            .collect(),
    };
    if names.is_empty() && !ctx.json && !ctx.quiet {
        outln!("{}", tr("所有插件均为最新"));
    }
    let mut lines = Vec::new();
    for name in &names {
        lines.extend(using_lines(client, name)?);
    }
    if !lines.is_empty() {
        out::confirm(ctx, &lines, tr("是否继续？"))?;
    }
    let mut failed = None;
    for name in &names {
        let ask = Source {
            name: name.clone(),
            ..Source::default()
        };
        match client.call_as::<Plugins>(m::UPDATE, json!(ask)) {
            Ok(now) => list = now,
            Err(err) if names.len() == 1 => return Err(err),
            Err(err) => {
                errln!("{name}: {err:#}");
                failed = Some(err);
                continue;
            }
        }
        if ctx.json || ctx.quiet {
            continue;
        }
        let mut plugins = list.plugins.iter();
        let state = plugins.find(|one| one.name == *name).map(|one| one.state);
        match state {
            Some(State::Changed) => outln!(
                "{}",
                tf!(
                    "已更新「{name}」。新版本需要更多权限，请运行 kuai plugin enable {name} 确认",
                    name
                )
            ),
            _ => outln!("{}", tf!("已更新「{name}」", name)),
        }
    }
    if ctx.json {
        out::json(&list)?;
    }
    match failed {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

/// `kuai plugin auto-update`（「插件」页的「自动更新」）。
fn auto_update(ctx: &Ctx, client: &mut Client, set: Option<OnOffArg>) -> Result<()> {
    client.require(fr_core::protocol::CAP_PLUGIN_AUTO)?;
    let store = match set {
        None => client.store()?,
        Some(set) => client.apply(vec![Op::SetPluginAuto {
            on: set == OnOffArg::On,
        }])?,
    };
    let on = !store.plugin_auto_off;
    if ctx.json {
        return out::json(&json!({ "on": on }));
    }
    if !ctx.quiet {
        outln!(
            "{}",
            match on {
                true => tr("自动更新 Kuai 官方插件：已开启"),
                false => tr("自动更新 Kuai 官方插件：已关闭"),
            }
        );
    }
    Ok(())
}

/// `kuai plugin show`
fn show(ctx: &Ctx, client: &mut Client, name: &str, source: Option<String>) -> Result<()> {
    let list: Plugins = client.call_as(m::LIST, json!({}))?;
    let found = list.plugins.iter().find(|one| one.name == name);
    let Some(one) = found.filter(|_| source.is_none()) else {
        return library::show(ctx, client, name, source, &list)?
            .ok_or_else(|| out::not_found(tr("插件"), name));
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
        _ if one.state != State::Enabled => one.state.label(),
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
    // 只声明的没有「未声明」可说；随 Kuai 提供的不是别人的代码
    if !one.builtin && (one.uses.is_some() || !one.run.is_empty()) {
        for line in fr_core::uses::lines(one.uses.as_ref(), &one.missing) {
            outln!("{line}");
        }
    }
    for line in &one.wrong {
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
        .find(|one| one.name == name)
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

/// `kuai plugin hosts`：每次都请插件现列一遍；改设置的改完再列。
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
    let set = !values.is_empty() || user.is_some() || key.is_some();
    let method = if set { m::HOSTS_GET } else { m::HOSTS_REFRESH };
    let mut listed: api::Sources = client.call_as(method, json!(ask))?;
    if set {
        let one = listed.sources.first();
        let one = one.ok_or_else(|| out::not_found(tr("主机来源"), &hosts))?;
        let merged = super::notify::over(&one.fields, &one.values, values)?;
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
        let mut value = json!(listed);
        out::times(&mut value, &["sources[].at", "sources[].recent{}"], &[]);
        return out::json(&value);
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
    // 另装的在前
    let own = list.plugins.iter().filter(|one| !one.builtin);
    for one in own.chain(list.plugins.iter().filter(|one| one.builtin)) {
        let state = match (one.builtin, one.state, one.note.as_str()) {
            (true, State::Enabled, _) => tr("随 Kuai 提供").to_string(),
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

/// 写了几遍的只算一次，先后照写的。
fn distinct(list: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    (list.into_iter())
        .filter(|one| seen.insert(one.clone()))
        .collect()
}

/// 一次做几个：没成的写出原因、不挡着别的，最后算没办成。
#[derive(Default)]
struct Several {
    failed: Vec<String>,
}

impl Several {
    fn fail(&mut self, name: &str, err: &anyhow::Error) {
        errln!("{name}{}{err:#}", tr("："));
        self.failed.push(name.to_string());
    }

    /// `line`：几个没成、是哪几个，写成一句。
    fn end(self, line: impl FnOnce(usize, String) -> String) -> Result<()> {
        match self.failed.len() {
            0 => Ok(()),
            count => Err(out::failed(line(count, self.failed.join(tr("、"))))),
        }
    }
}

/// `plugin add`：写了几个就逐个装。
fn add(ctx: &Ctx, client: &mut Client, what: Vec<String>, source: Option<String>) -> Result<()> {
    let what = distinct(what);
    let mut asks: Vec<Source> = what.iter().map(|one| library::source_of(one)).collect();
    if let Some(source) = source {
        if asks.iter().any(|ask| ask.store.is_empty()) {
            return Err(out::usage(tr("--source 只能与插件库中的名称同时使用")));
        }
        let url = library::origin(client, &source)?.url;
        asks.iter_mut().for_each(|ask| ask.source.clone_from(&url));
    }
    let mut list: Plugins = client.call_as(m::LIST, json!({}))?;
    let (mut several, single) = (Several::default(), asks.len() == 1);
    for (text, ask) in what.iter().zip(&asks) {
        let done = (client.call_as(m::ADD, json!(ask))).inspect_err(|_| library::hint(&ask.store));
        match done {
            Ok(now) => {
                let before = std::mem::replace(&mut list, now);
                added(ctx, ask, &before, &list)?;
            }
            Err(err) if single => return Err(err),
            // 地址里可能带着登录
            Err(err) => several.fail(&crate::native::split_login(text).0, &err),
        }
    }
    if ctx.json {
        out::json(&list)?;
    }
    several.end(|count, names| tf!("{count} 个插件安装失败：{names}", count, names))
}

/// 装好了一个：写明是哪个、怎么启用。
fn added(ctx: &Ctx, ask: &Source, before: &Plugins, list: &Plugins) -> Result<()> {
    let had = |name: &str| before.plugins.iter().any(|old| old.name == name);
    // 没有新的：装着了，换的是来源的登录
    let from = crate::native::split_login(&ask.source).0;
    let added = (list.plugins.iter())
        .find(|one| one.name == ask.store || !had(&one.name))
        .or_else(|| list.plugins.iter().find(|one| one.source == from));
    let Some(one) = added.filter(|_| !ctx.json) else {
        return Ok(());
    };
    let name = one.name.as_str();
    if ctx.quiet {
        return out::ids([name]);
    }
    if had(name) {
        outln!("{}", tf!("已更新「{name}」来源的登录", name));
        return Ok(());
    }
    outln!("{}", tf!("已安装「{name}」，尚未启用", name));
    if one.store {
        outln!("{}", tf!("来源：{source}", source = one.source_shown()));
    }
    outln!("{}", tf!("启用请运行 kuai plugin enable {name}", name));
    if let Some(line) = one.unsupported() {
        outln!("{line}");
    }
    Ok(())
}

/// 启用几个：一次列出各个会做什么，确认了逐个启用。交的是列出来的那一份的摘要，之后又变了的不启用。
fn enable_all(ctx: &Ctx, client: &mut Client, names: &[String]) -> Result<()> {
    let mut list: Plugins = client.call_as(m::LIST, json!({}))?;
    let mut several = Several::default();
    let mut asks: Vec<Named> = Vec::new();
    let mut impact = Vec::new();
    for name in names {
        let one = match find(&list, name) {
            Ok(one) if one.state == State::Broken => Err(out::failed(one.note.clone())),
            found => found,
        };
        let one = match one {
            Ok(one) => one,
            Err(err) => {
                several.fail(name, &err);
                continue;
            }
        };
        if one.state == State::Enabled {
            if !ctx.json && !ctx.quiet {
                outln!("{}", tf!("「{name}」已启用", name));
            }
            continue;
        }
        // 随 Kuai 提供的不是别人的代码
        if !one.builtin {
            impact.extend(api::confirm_lines(one, &subject(one)));
        }
        asks.push(Named {
            name: name.clone(),
            digest: one.digest.clone(),
            ..Named::default()
        });
    }
    if !impact.is_empty() {
        out::confirm(ctx, &impact, tr("确认启用？"))?;
    }
    for ask in asks {
        match client.call_as(m::ENABLE, json!(ask)) {
            Ok(now) => {
                list = now;
                if !ctx.json && !ctx.quiet {
                    outln!("{}", tf!("已启用「{name}」", name = ask.name.as_str()));
                }
            }
            Err(err) => several.fail(&ask.name, &err),
        }
    }
    if ctx.json {
        out::json(&list)?;
    }
    several.end(|count, names| tf!("{count} 个插件启用失败：{names}", count, names))
}

/// 确认时说的是哪家程序；不做哪家程序的是空的。
fn subject(one: &Plugin) -> String {
    match one.program.is_empty() {
        true => String::new(),
        false => one.shown().0,
    }
}

/// 启用：写明它是什么、会做什么，确认了才启用。
pub(super) fn enable(ctx: &Ctx, client: &mut Client, name: &str) -> Result<()> {
    let list: Plugins = client.call_as(m::LIST, json!({}))?;
    let one = find(&list, name)?;
    if one.state == State::Enabled {
        return done(ctx, &list, tf!("「{name}」已启用", name));
    }
    if one.state == State::Broken {
        return Err(out::failed(one.note.clone()));
    }
    // 随 Kuai 提供的不是别人的代码
    if !one.builtin {
        out::confirm(
            ctx,
            &api::confirm_lines(one, &subject(one)),
            tr("确认启用？"),
        )?;
    }
    let ask = Named {
        name: name.to_string(),
        digest: one.digest.clone(),
        ..Named::default()
    };
    let list: Plugins = client.call_as(m::ENABLE, json!(ask))?;
    done(ctx, &list, tf!("已启用「{name}」", name))
}

/// `plugin use` 写的程序：编号，或 `plugin programs` 里显示的名字（`pi-agent/pi` 显示成 pi）。
fn program_id(list: &Plugins, query: &str) -> Result<String> {
    let ids = || list.programs.iter().map(|one| one.program.as_str());
    if ids().any(|id| id == query) {
        return Ok(query.to_string());
    }
    let named = |id: &&str| {
        let last = id.rsplit('/').next().unwrap_or(id);
        last.eq_ignore_ascii_case(query) || program_name(id).eq_ignore_ascii_case(query)
    };
    let found: Vec<&str> = ids().filter(named).collect();
    if let [one] = found[..] {
        return Ok(one.to_string());
    }
    let known: Vec<&str> = match found.is_empty() {
        true => ids().collect(),
        false => found,
    };
    let known = known.join(tr("、"));
    Err(out::usage(tf!(
        "未找到程序：{query}。可选：{known}",
        query,
        known
    )))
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
const TEMPLATE_RUN: &str = "run = [\"node\", \"main.js\"]\nneeds = \"Node.js 18 以上\"\nneeds_en = \"Node.js 18 or later\"\n";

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
            "run = [\"python3\", \"main.py\"]\nneeds = \"Python 3.9 以上\"\nneeds_en = \"Python 3.9 or later\"\n",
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
            for line in &one.wrong {
                errln!("{line}");
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// `kuai plugin log <名称>`：插件的日志，最近的一段。
fn log(ctx: &Ctx, client: &mut Client, ask: api::LogAsk) -> Result<()> {
    use std::io::Write as _;
    let offset = i64::from(crate::clock::now().clock.offset) * 60_000;
    let print = |log: api::Log| -> bool {
        let mut out = out::stdout();
        for line in log.lines {
            let written = match ctx.json {
                true => {
                    let mut value = json!(line);
                    value["at"] = json!(out::rfc3339_millis(line.at));
                    writeln!(out, "{value}")
                }
                false => {
                    let day = (line.at as i64 + offset).rem_euclid(86_400_000);
                    let (secs, millis) = (day / 1000, day % 1000);
                    let (hour, minute, second) = (secs / 3600, secs / 60 % 60, secs % 60);
                    let more = match line.size {
                        0 => String::new(),
                        size => tf!("…（共 {size}）", size = out::bytes(size)),
                    };
                    writeln!(
                        out,
                        "{hour:02}:{minute:02}:{second:02}.{millis:03} {} {}{more}",
                        line.kind.mark(),
                        line.text
                    )
                }
            };
            if written.is_err() {
                return false;
            }
        }
        out.flush().is_ok()
    };
    if ask.follow {
        return client.stream(m::LOG, json!(ask), |chunk| {
            Ok(print(serde_json::from_value(
                chunk.result.unwrap_or_default(),
            )?))
        });
    }
    let log: api::Log = client.call_as(m::LOG, json!(ask))?;
    if log.lines.is_empty() && !ctx.json {
        return Err(out::failed(tr("暂无记录：插件尚未运行")));
    }
    print(log);
    Ok(())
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
