//! SSH 页的东西：`ssh connect`、主机、分组、密码、端口转发、快捷命令、密钥、导入。主机表经
//! `state.apply` 改，和桌面端的 SSH 页是同一份；密码存在这台主机上。

use std::collections::BTreeMap;

use anyhow::{Context as _, Result, bail};
use fr_core::connect::View;
use fr_core::i18n::{tr, trc};
use fr_core::offers::What;
use fr_core::plugins::{ConnectAsk, Connected, method as pm};
use fr_core::protocol::{
    ExportFormat, ForwardState, ImportFile, ImportScan, KeyScan, SshExportAsk, SshExported,
    SshImported, SshKey, method as m,
};
use fr_core::secrets::SecretRef;
use fr_core::ssh::Target;
use fr_core::ssh_import::{Batch, Candidate, Source};
use fr_core::store::{Connect, Forward, ForwardKind, Group, Host, Key, Op, Snippet, Store};
use fr_core::tf;
use serde_json::{Value, json};

use super::args::{
    ExportFormatArg, ForwardFields, ForwardKindArg, GroupFields, HostFields, ImportGroupsArg,
    ImportSourceArg, KeyKindArg, ServerFields, SshCmd, SshExportArgs, SshForwardCmd, SshGroupCmd,
    SshHostCmd, SshImportArgs, SshKeyCmd, SshSecretCmd, SshSnippetCmd, SshSyncCmd, ViewArg,
};
use super::client::Client;
use super::data::{find_server, optional, read_json, read_secret, secret_arg, toggle};
use super::out::{self, Ctx, Table};

pub fn ssh(ctx: &Ctx, cmd: SshCmd) -> Result<()> {
    let mut client = Client::connect(true)?;
    match cmd {
        SshCmd::Connect { host, attach, view } => {
            let store = client.store()?;
            let host = find_host(&store, &host)?;
            match view.unwrap_or_else(|| first_view(&client, host)) {
                ViewArg::Terminal => {
                    super::session::ssh_connect(ctx, &mut client, &host.id, attach)
                }
                ViewArg::Web if attach => Err(out::usage(tr("--attach 仅用于终端"))),
                ViewArg::Web => super::view::web(ctx, &mut client, &host.id),
            }
        }
        SshCmd::System { host, watch } => {
            let id = find_host(&client.store()?, &host)?.id.clone();
            super::system::ssh(ctx, watch, &mut client, id)
        }
        SshCmd::File(cmd) => super::sftp::run(ctx, &mut client, cmd),
        SshCmd::Host(cmd) => host(ctx, &mut client, cmd),
        SshCmd::Group(cmd) => group(ctx, &mut client, cmd),
        SshCmd::Secret(cmd) => secret(ctx, &mut client, cmd),
        SshCmd::Forward(cmd) => forward(ctx, &mut client, cmd),
        SshCmd::Snippet(cmd) => snippet(ctx, &mut client, cmd),
        SshCmd::Key(cmd) => key(ctx, &mut client, cmd),
        SshCmd::Import(args) => import(ctx, &mut client, args),
        SshCmd::Export(args) => export(ctx, &mut client, args),
        SshCmd::Sync(cmd) => sync(ctx, &mut client, cmd),
    }
}

/// 没指定视图时开哪种：连接方式的第一种，文件的不算（用 `ssh file`）。
fn first_view(client: &Client, host: &Host) -> ViewArg {
    let connect = host.connect.as_ref().map(Connect::kind);
    let kinds = fr_core::offers::of(&client.hello.machine, "connect");
    let kind = kinds.iter().find(|kind| Some(kind.key()) == connect);
    let views = match kind.map(|kind| &kind.what) {
        Some(What::Connect(way)) => way.views.as_slice(),
        _ => &[],
    };
    match views.iter().find(|view| **view != View::Files) {
        Some(View::Web) => ViewArg::Web,
        _ => ViewArg::Terminal,
    }
}

/// 参与同步的一台：机器标识、名称（名单里起的名字，没有用它报的电脑名）、成员信息。
fn sync_members(store: &Store) -> Vec<(String, String, fr_core::replica::Member)> {
    (store.replica.members.iter())
        .map(|(machine, member)| {
            let named = (store.servers.iter())
                .find(|server| server.machine.as_deref() == Some(machine.as_str()))
                .map(|server| server.name.clone());
            let name = named.unwrap_or_else(|| member.name.clone());
            (machine.clone(), name, member.clone())
        })
        .collect()
}

fn sync(ctx: &Ctx, client: &mut Client, cmd: SshSyncCmd) -> Result<()> {
    match cmd {
        SshSyncCmd::Status | SshSyncCmd::Now => {
            let now = matches!(cmd, SshSyncCmd::Now);
            let status: fr_core::protocol::SyncStatus =
                serde_json::from_value(client.call(m::SSH_SYNC_STATUS, json!({ "now": now }))?)?;
            let store = client.store()?;
            let members = sync_members(&store);
            if ctx.json {
                let list: Vec<Value> = (members.iter())
                    .map(|(machine, name, member)| {
                        json!({
                            "machine": machine,
                            "name": name,
                            "me": *machine == status.me,
                            "synced": member.digest == status.digest,
                            "at": (member.at > 0).then(|| out::rfc3339(member.at / 1000)),
                            "off": member.off,
                        })
                    })
                    .collect();
                let mut all = json!({ "members": list, "peers": status.peers });
                out::times(&mut all, &[], &["peers[].ok_at"]);
                return out::json(&all);
            }
            if now {
                errln!("{}", tr("已开始同步"));
            }
            let mut table = Table::new(&[tr("名称"), tr("状态"), tr("上次同步")]);
            for (machine, name, member) in &members {
                let state = match (
                    *machine == status.me,
                    member.off,
                    member.digest == status.digest,
                ) {
                    (true, ..) => tr("本机"),
                    (_, true, _) => tr("已关闭"),
                    (_, _, true) => tr("已同步"),
                    _ => tr("未同步"),
                };
                let secs = member.at / 1000;
                let now_secs = fr_core::store::now_ms() / 1000;
                let last = match member.at {
                    0 => String::new(),
                    _ => out::ago(now_secs.saturating_sub(secs)),
                };
                table.row(vec![name.clone(), state.to_string(), last]);
            }
            // 名单里还没同步过的、上次没连上的写原因
            for peer in status.peers.iter().filter(|peer| peer.error.is_some()) {
                let name = store
                    .server(&peer.server)
                    .map_or(peer.server.clone(), |s| s.name.clone());
                errln!("{name}：{}", peer.error.clone().unwrap_or_default());
            }
            table.print()
        }
        SshSyncCmd::On { machine } => set_sync(client, &machine, false),
        SshSyncCmd::Off { machine } => set_sync(client, &machine, true),
    }
}

/// 开、关一台主机的同步：按名称或机器标识（开头几位也行）找。
fn set_sync(client: &mut Client, query: &str, off: bool) -> Result<()> {
    let store = client.store()?;
    let members = sync_members(&store);
    let query = query.trim();
    let found: Vec<&(String, String, fr_core::replica::Member)> = (members.iter())
        .filter(|(machine, name, _)| name == query || machine.starts_with(query))
        .collect();
    let machine = match found.as_slice() {
        [one] => one.0.clone(),
        [] => return Err(out::usage(tf!("未找到主机 {name}", name = query))),
        _ => return Err(out::usage(tf!("有多台主机匹配 {name}", name = query))),
    };
    client.apply(vec![Op::SetSyncOff { machine, off }])?;
    Ok(())
}

/// 自己加的，和插件列出来的（自己加的在前）。
pub(super) fn find_host<'a>(store: &'a Store, query: &str) -> Result<&'a Host> {
    if store.found_by(query).is_some()
        && let Some(host) = store.host(query)
    {
        return Ok(host);
    }
    let own = |host: &&Host| host.name.to_lowercase() == query.to_lowercase();
    if !(store.hosts.iter()).any(|host| host.id == query || own(&host)) {
        let mut found = (store.found.iter()).filter(|one| one.hosts.iter().any(|host| own(&host)));
        if let (Some(one), None) = (found.next(), found.next()) {
            return out::resolve(&one.hosts, query, trc("对象", "SSH 主机"), |host| {
                (&host.id, &host.name)
            });
        }
    }
    out::resolve(&store.hosts, query, trc("对象", "SSH 主机"), |host| {
        (&host.id, &host.name)
    })
}

/// 密钥：编号或名称。
pub(super) fn find_key<'a>(store: &'a Store, query: &str) -> Result<&'a fr_core::store::Key> {
    out::resolve(&store.keys, query, trc("对象", "密钥"), |key| {
        (&key.id, &key.name)
    })
}

/// 分组：编号、完整路径（`生产/web`）或名字。同级可以重名：完整路径对上几个就报歧义，列出编号。
fn find_group<'a>(store: &'a Store, query: &str) -> Result<&'a Group> {
    if let Some(found) = store.groups.iter().find(|group| group.id == query) {
        return Ok(found);
    }
    let tree = store.group_tree();
    let by_path: Vec<&Group> = (store.groups.iter())
        .filter(|group| tree.path(&group.id, "/") == query)
        .collect();
    match by_path.as_slice() {
        [] => {}
        [found] => return Ok(found),
        many => {
            let list: Vec<String> = (many.iter())
                .map(|group| format!("  {}  {}", group.id, tree.path(&group.id, "/")))
                .collect();
            let what = trc("对象", "分组");
            let head = tf!("「{query}」匹配多个{what}。请使用编号：", query, what);
            return Err(out::usage(format!("{head}\n{}", list.join("\n"))));
        }
    }
    out::resolve(&store.groups, query, trc("对象", "分组"), |group| {
        (&group.id, &group.name)
    })
}

fn find_snippet<'a>(store: &'a Store, query: &str) -> Result<&'a Snippet> {
    out::resolve(
        &store.snippets,
        query,
        trc("对象", "快捷命令"),
        |snippet| (&snippet.id, &snippet.name),
    )
}

fn find_forward<'a>(store: &'a Store, query: &str) -> Result<&'a Forward> {
    out::resolve(
        &store.forwards,
        query,
        trc("对象", "端口转发"),
        |forward| (&forward.id, &forward.name),
    )
}

/// 新记录的 id（和桌面端一样：前缀加毫秒数）。
fn new_id(store: &Store, prefix: char) -> String {
    fr_core::ssh_import::new_ids(store, prefix, 1, |_| false).remove(0)
}

/// 新建的：输出编号。
fn created(ctx: &Ctx, id: &str) -> Result<()> {
    match (ctx.json, ctx.quiet) {
        (true, _) => out::json(&json!({ "id": id })),
        (_, true) => out::ids([id]),
        _ => {
            outln!("{}", tf!("已新建 {id}", id = id));
            Ok(())
        }
    }
}

fn name_of_host(store: &Store, id: &Option<String>) -> String {
    (id.as_deref())
        .map(|id| {
            store
                .host(id)
                .map_or(id, |host| host.name.as_str())
                .to_string()
        })
        .unwrap_or_default()
}

/// 照选项改连接的那几项；跳板机在 SSH 主机里找。
fn edit_server(store: &Store, host: &mut Host, fields: &ServerFields) -> Result<()> {
    if let Some(jump) = &fields.jump {
        host.jump = match optional(jump) {
            None => None,
            Some(query) => Some(find_host(store, &query)?.id.clone()),
        };
    }
    if fields.identity_file.is_some() {
        return Err(out::usage(tr("SSH 主机请用 --key 选择密钥")));
    }
    host.forward_agent = toggle(fields.forward_agent, host.forward_agent);
    host.password_auth = toggle(fields.password_auth, host.password_auth);
    Ok(())
}

fn edit_host(store: &Store, host: &mut Host, fields: &HostFields) -> Result<()> {
    if let Some(group) = &fields.group {
        host.group = match optional(group) {
            None => None,
            Some(query) => Some(find_group(store, &query)?.id.clone()),
        };
    }
    edit_server(store, host, &fields.server)?;
    if let Some(note) = &fields.note {
        host.note = optional(note);
    }
    if let Some(dir) = &fields.start_dir {
        host.start_dir = optional(dir);
    }
    if let Some(run) = &fields.run {
        host.run = match optional(run) {
            None => None,
            Some(query) => Some(find_snippet(store, &query)?.id.clone()),
        };
    }
    if let Some(key) = &fields.key {
        host.key = match optional(key) {
            None => None,
            Some(query) => Some(find_key(store, &query)?.id.clone()),
        };
    }
    if let Some(route) = &fields.route {
        host.route = find_route(store, route)?;
    }
    Ok(())
}

/// 连接路径：`auto`、`direct`、名单里的主机（编号或名称，存它的机器标识）；`-` 是沿用分组。
fn find_route(store: &Store, query: &str) -> Result<Option<String>> {
    let Some(query) = optional(query) else {
        return Ok(None);
    };
    if [fr_core::store::AUTO, fr_core::store::DIRECT].contains(&query.as_str()) {
        return Ok(Some(query));
    }
    let server = find_server(store, &query)?;
    match &server.machine {
        Some(machine) => Ok(Some(machine.clone())),
        None => Err(out::usage(tf!(
            "{name} 还没连接过，无法固定经它连接",
            name = server.name
        ))),
    }
}

/// 连接路径写给人看：自动、直连、经哪台。
fn route_text(store: &Store, route: Option<&str>) -> String {
    match route {
        None | Some(fr_core::store::AUTO) => tr("自动").to_string(),
        Some(fr_core::store::DIRECT) => tr("直连").to_string(),
        Some(machine) => tf!("经 {m}", m = machine_name(store, machine)),
    }
}

/// 机器标识对应的名称：名单里的、同步里记着的；都没有写标识。
fn machine_name(store: &Store, machine: &str) -> String {
    (store.servers.iter())
        .find(|server| server.machine.as_deref() == Some(machine))
        .map(|server| server.name.clone())
        .or_else(|| (store.replica.members.get(machine)).map(|member| member.name.clone()))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| machine.to_string())
}

fn host(ctx: &Ctx, client: &mut Client, cmd: SshHostCmd) -> Result<()> {
    let store = client.store()?;
    let tree = store.group_tree();
    match cmd {
        SshHostCmd::List { group } => {
            let within = match group {
                Some(query) => Some(tree.subtree(&find_group(&store, &query)?.id)),
                None => None,
            };
            let hosts: Vec<&Host> = (store.hosts.iter())
                .filter(|host| {
                    within.as_ref().is_none_or(|ids| {
                        host.group
                            .as_deref()
                            .is_some_and(|group| ids.contains(&group))
                    })
                })
                .collect();
            // 插件列出来的排在后面，一个来源一组
            let found: Vec<(&fr_core::store::Found, &Host)> = (store.found.iter())
                .filter(|_| within.is_none())
                .flat_map(|one| one.hosts.iter().map(move |host| (one, host)))
                .collect();
            if ctx.json {
                let mut items = serde_json::to_value(&hosts)?;
                for (one, host) in &found {
                    let mut item = serde_json::to_value(host)?;
                    item["source"] = json!(one.id);
                    item["off"] = json!(one.off.contains(&host.id));
                    items
                        .as_array_mut()
                        .into_iter()
                        .for_each(|items| items.push(item.clone()));
                }
                return out::json(&json!({ "items": items }));
            }
            if ctx.quiet {
                let all = hosts.iter().chain(found.iter().map(|(_, host)| host));
                return out::ids(all.map(|host| host.id.as_str()));
            }
            if hosts.is_empty() && found.is_empty() {
                errln!("{}", tr("暂无 SSH 主机"));
                return Ok(());
            }
            let mut table = Table::new(&[
                tr("编号"),
                tr("名称"),
                tr("目标"),
                tr("分组"),
                tr("上次连接"),
            ]);
            let now = out::now();
            for host in hosts {
                let group = host
                    .group
                    .as_deref()
                    .map(|id| tree.path(id, "/"))
                    .unwrap_or_default();
                let recent = (store.recent.get(&host.id))
                    .map(|at| out::ago(now.saturating_sub(*at)))
                    .unwrap_or_default();
                table.row(vec![
                    host.id.clone(),
                    host.name.clone(),
                    host.shown_target().to_string(),
                    group,
                    recent,
                ]);
            }
            for (one, host) in found {
                table.row(vec![
                    host.id.clone(),
                    host.name.clone(),
                    host.shown_target().to_string(),
                    one.shown().to_string(),
                    String::new(),
                ]);
            }
            table.print()
        }
        SshHostCmd::Show { host } => {
            let host = find_host(&store, &host)?;
            if ctx.json {
                return out::json(host);
            }
            if let Some(connect) = &host.connect {
                return show_plugged(client, &store, host, connect);
            }
            let listed = client.call(m::SSH_SECRET_LIST, json!({}))?;
            let saved = match refs_of(&listed, &host.id).get("") {
                Some(one) => fr_core::form::from_text(one),
                None => out::yes_no(saved_secrets(&listed)?.contains(&host.id)),
            };
            let run = (host.run.as_deref())
                .map(|id| {
                    store
                        .snippets
                        .iter()
                        .find(|s| s.id == id)
                        .map_or(id, |s| s.name.as_str())
                })
                .unwrap_or_default();
            out::fields(&[
                (tr("编号"), host.id.clone()),
                (tr("名称"), host.name.clone()),
                (tr("目标"), host.destination.clone()),
                (
                    tr("分组"),
                    match store.found_by(&host.id) {
                        Some(one) => one.shown().to_string(),
                        None => (host.group.as_deref())
                            .map(|id| tree.path(id, "/"))
                            .unwrap_or_default(),
                    },
                ),
                (tr("跳板机"), name_of_host(&store, &host.jump)),
                (
                    tr("密钥"),
                    (host.key.as_deref())
                        .and_then(|id| store.key(id))
                        .map(|key| key.name.clone())
                        .unwrap_or_default(),
                ),
                (tr("连接路径"), {
                    let route = store.resolved(&host.id).and_then(|host| host.route);
                    let mut text = route_text(&store, route.as_deref());
                    let me = client.hello.machine.clone();
                    if let Some(last) = store.last_route(&host.id, &me) {
                        let last = route_text(&store, Some(last));
                        text = tf!("{route}（上次{last}）", route = text, last);
                    }
                    text
                }),
                (tr("转发 ssh-agent"), out::yes_no(host.forward_agent)),
                (tr("用密码登录"), out::yes_no(host.password_auth)),
                (tr("已保存密码"), saved),
                (tr("初始目录"), host.start_dir.clone().unwrap_or_default()),
                (tr("连接后运行"), run.to_string()),
                (tr("备注"), host.note.clone().unwrap_or_default()),
            ])
        }
        SshHostCmd::Add {
            name,
            destination,
            fields,
        } => {
            let mut host: Host = match &fields.from {
                Some(path) => read_json(path)?,
                None => Host::default(),
            };
            if let Some(name) = name {
                host.name = name;
            }
            if let Some(destination) = destination {
                host.destination = Target::parse(&destination).compose();
            }
            edit_host(&store, &mut host, &fields)?;
            edit_connect(client, &mut host, &fields)?;
            // 插件连的没起名就用地址
            let unnamed = host.name.trim().is_empty() || host.destination.trim().is_empty();
            if host.connect.is_none() && unnamed {
                return Err(out::usage(tr("请指定名称和目标")));
            }
            if host.id.is_empty() || store.host(&host.id).is_some() {
                host.id = new_id(&store, 'h');
            }
            let id = host.id.clone();
            client.apply(vec![Op::PutHost { host }])?;
            created(ctx, &id)
        }
        SshHostCmd::Set {
            host,
            name,
            destination,
            fields,
        } => {
            let mut host = find_host(&store, &host)?.clone();
            if let Some(path) = &fields.from {
                let mut read: Host = read_json(path)?;
                read.id = host.id.clone();
                host = read;
            }
            if let Some(name) = name {
                host.name = name;
            }
            if let Some(destination) = destination {
                host.destination = Target::parse(&destination).compose();
            }
            edit_host(&store, &mut host, &fields)?;
            edit_connect(client, &mut host, &fields)?;
            if host.connect.is_none() && host.destination.trim().is_empty() {
                return Err(out::usage(tr("请指定目标")));
            }
            client.apply(vec![Op::PutHost { host }])?;
            Ok(())
        }
        SshHostCmd::Test { host } => {
            let host = find_host(&store, &host)?;
            let said = match &host.connect {
                Some(connect) => {
                    let ask = json!(ConnectAsk {
                        connect: connect.clone(),
                        host: host.id.clone(),
                        jump: host.jump.clone(),
                        group: host.group.clone(),
                        ..Default::default()
                    });
                    let done: Connected = client.call_as(pm::CONNECT_TEST, ask)?;
                    done.message
                }
                // 登录上、列得出主目录
                None => {
                    client.call(m::SFTP_LIST, json!({ "host": host.id, "path": "" }))?;
                    String::new()
                }
            };
            if ctx.json {
                return out::json(&json!({ "ok": true, "message": said }));
            }
            if !ctx.quiet {
                outln!(
                    "{}",
                    if said.is_empty() {
                        tr("连接成功").to_string()
                    } else {
                        said
                    }
                );
            }
            Ok(())
        }
        SshHostCmd::Delete { hosts } => {
            let picked = (out::targets(hosts)?.iter())
                .map(|query| find_host(&store, query))
                .collect::<Result<Vec<_>>>()?;
            let mut impact: Vec<String> = (picked.iter())
                .map(|host| format!("  {}  {}  {}", host.id, host.name, host.shown_target()))
                .collect();
            // 同桌面端：经它们连接的主机改为直接连接，开着的终端结束
            let mut rerouted: Vec<String> = Vec::new();
            for host in &picked {
                for other in store.rerouted_without(&host.id) {
                    let gone = picked.iter().any(|pick| pick.id == other.id);
                    if !gone && !rerouted.contains(&other.name) {
                        rerouted.push(other.name.clone());
                    }
                }
            }
            if !rerouted.is_empty() {
                let names = rerouted.join(tr("、"));
                let text = tf!(
                    "{names} 经此主机连接，移除后改为直接连接，需重新选择跳板机。\n",
                    names
                );
                impact.push(text.trim_end().to_string());
            }
            let question = tf!(
                "删除 {n} 台 SSH 主机？已保存的密码将一并删除，已打开的终端将结束。",
                n = picked.len()
            );
            out::confirm(ctx, &impact, &question)?;
            let ops = (picked.iter())
                .map(|host| Op::RemoveHost {
                    id: host.id.clone(),
                })
                .collect();
            client.apply(ops)?;
            Ok(())
        }
    }
}

/// 照 `--connect`、`--with` 改连接方式：换了一种的从头填，没换的只改给的几项。
fn edit_connect(client: &Client, host: &mut Host, fields: &HostFields) -> Result<()> {
    if let Some(kind) = &fields.connect {
        let Some(kind) = optional(kind) else {
            host.connect = None;
            return Ok(());
        };
        let (plugin, id) = kind
            .split_once('/')
            .ok_or_else(|| out::usage(tr("连接方式应写成「插件名/方式」")))?;
        if host.connect.as_ref().is_none_or(|old| old.kind() != kind) {
            host.connect = Some(Connect {
                plugin: plugin.into(),
                id: id.into(),
                ..Connect::default()
            });
        }
    }
    let Some(connect) = &mut host.connect else {
        return match fields.with.is_empty() {
            true => Ok(()),
            false => Err(out::usage(tr("请用 --connect 指定连接方式"))),
        };
    };
    if fields.connect.is_none() && fields.with.is_empty() {
        return Ok(());
    }
    let wanted = connect.kind();
    let kinds = fr_core::offers::of(&client.hello.machine, "connect");
    let kind = (kinds.iter().find(|kind| kind.key() == wanted))
        .ok_or_else(|| out::not_found(trc("字段", "连接方式"), &wanted))?;
    (connect.values).extend(super::notify::parse(&kind.fields, &fields.with)?);
    Ok(())
}

/// 插件连的主机填的：没装那个插件的照编号写。
fn show_plugged(client: &mut Client, store: &Store, host: &Host, connect: &Connect) -> Result<()> {
    let listed = client.call(m::SSH_SECRET_LIST, json!({}))?;
    let set: Vec<String> =
        serde_json::from_value(listed["fields"][&host.id].clone()).unwrap_or_default();
    let kinds = fr_core::offers::of(&client.hello.machine, "connect");
    let kind = kinds.iter().find(|kind| kind.key() == connect.kind());
    let filled = match kind {
        Some(kind) => {
            let refs = refs_of(&listed, &host.id);
            let mut values = connect.values.clone();
            values.extend((refs.into_iter()).map(|(field, one)| (field, one.value())));
            super::notify::filled(&kind.fields, &values, &set)
        }
        None => (connect.values.iter())
            .filter_map(|(id, value)| Some(format!("{id}={}", fr_core::connect::text(value)?)))
            .collect::<Vec<_>>()
            .join(" "),
    };
    let way = match kind {
        Some(kind) => format!("{}（{}）", kind.shown(), kind.key()),
        None => tf!(
            "{kind}（需要插件「{name}」）",
            kind = connect.kind(),
            name = connect.plugin
        ),
    };
    let tree = store.group_tree();
    let group = match store.found_by(&host.id) {
        Some(one) => one.shown().to_string(),
        None => (host.group.as_deref())
            .map(|id| tree.path(id, "/"))
            .unwrap_or_default(),
    };
    let run = host.run.as_deref().unwrap_or_default();
    let run = (store.snippets.iter())
        .find(|one| one.id == run)
        .map(|one| one.name.clone());
    out::fields(&[
        (tr("编号"), host.id.clone()),
        (tr("名称"), host.name.clone()),
        (trc("字段", "连接方式"), way),
        (tr("目标"), connect.address.clone()),
        (tr("设置"), filled),
        (tr("分组"), group),
        (tr("跳板机"), name_of_host(store, &host.jump)),
        (tr("连接后运行"), run.unwrap_or_default()),
        (tr("备注"), host.note.clone().unwrap_or_default()),
    ])
}

fn saved_secrets(listed: &Value) -> Result<Vec<String>> {
    serde_json::from_value(listed["items"].clone()).context(tr("常驻进程返回的结果格式错误"))
}

/// 主机存成引用的密码：哪一样（SSH 主机的是空的）→ 引用。
fn refs_of(listed: &Value, host: &str) -> BTreeMap<String, SecretRef> {
    serde_json::from_value(listed["refs"][host].clone()).unwrap_or_default()
}

fn edit_group(store: &Store, group: &mut Group, fields: &GroupFields) -> Result<()> {
    if let Some(color) = &fields.color {
        group.color = optional(color);
    }
    if let Some(user) = &fields.user {
        group.user = optional(user);
    }
    if let Some(key) = &fields.key {
        group.key = match optional(key) {
            None => None,
            Some(query) => Some(find_key(store, &query)?.id.clone()),
        };
    }
    if let Some(jump) = &fields.jump {
        group.jump = match optional(jump) {
            None => None,
            Some(query) => Some(find_host(store, &query)?.id.clone()),
        };
    }
    if let Some(route) = &fields.route {
        group.route = find_route(store, route)?;
    }
    Ok(())
}

fn group(ctx: &Ctx, client: &mut Client, cmd: SshGroupCmd) -> Result<()> {
    let store = client.store()?;
    let tree = store.group_tree();
    match cmd {
        SshGroupCmd::List => {
            if ctx.json {
                return out::json(&json!({ "items": store.groups }));
            }
            if ctx.quiet {
                return out::ids(store.groups.iter().map(|group| group.id.as_str()));
            }
            if store.groups.is_empty() {
                errln!("{}", tr("暂无分组"));
                return Ok(());
            }
            let mut table = Table::new(&[
                tr("编号"),
                tr("名称"),
                tr("主机"),
                tr("默认用户"),
                tr("跳板机"),
            ]);
            for (group, depth) in tree.walk() {
                let hosts = (store.hosts.iter())
                    .filter(|host| host.group.as_deref() == Some(group.id.as_str()))
                    .count();
                table.row(vec![
                    group.id.clone(),
                    format!("{}{}", "  ".repeat(depth), group.name),
                    hosts.to_string(),
                    group.user.clone().unwrap_or_default(),
                    name_of_host(&store, &group.jump),
                ]);
            }
            table.print()
        }
        SshGroupCmd::Add {
            name,
            parent,
            fields,
        } => {
            let mut group = Group {
                id: new_id(&store, 'g'),
                name,
                ..Group::default()
            };
            if let Some(parent) = parent {
                group.parent = Some(find_group(&store, &parent)?.id.clone());
            }
            edit_group(&store, &mut group, &fields)?;
            let id = group.id.clone();
            client.apply(vec![Op::PutGroup { group }])?;
            created(ctx, &id)
        }
        SshGroupCmd::Set { group, fields } => {
            let mut group = find_group(&store, &group)?.clone();
            edit_group(&store, &mut group, &fields)?;
            client.apply(vec![Op::PutGroup { group }])?;
            Ok(())
        }
        SshGroupCmd::Rename { group, name } => {
            let mut group = find_group(&store, &group)?.clone();
            group.name = name;
            client.apply(vec![Op::PutGroup { group }])?;
            Ok(())
        }
        SshGroupCmd::Move { group, parent, top } => {
            let mut group = find_group(&store, &group)?.clone();
            group.parent = match (parent, top) {
                (_, true) => None,
                (Some(query), false) => Some(find_group(&store, &query)?.id.clone()),
                (None, false) => return Err(out::usage(tr("请指定 --parent 或 --top"))),
            };
            client.apply(vec![Op::PutGroup { group }])?;
            Ok(())
        }
        SshGroupCmd::Delete { groups } => {
            let picked = (out::targets(groups)?.iter())
                .map(|query| find_group(&store, query))
                .collect::<Result<Vec<_>>>()?;
            let impact: Vec<String> = (picked.iter())
                .map(|group| format!("  {}  {}", group.id, tree.path(&group.id, "/")))
                .collect();
            let question = tf!(
                "删除 {n} 个分组？所属主机和子分组将移至上一级。",
                n = picked.len()
            );
            out::confirm(ctx, &impact, &question)?;
            let ops = (picked.iter())
                .map(|group| Op::RemoveGroup {
                    id: group.id.clone(),
                })
                .collect();
            client.apply(ops)?;
            Ok(())
        }
    }
}

fn secret(ctx: &Ctx, client: &mut Client, cmd: SshSecretCmd) -> Result<()> {
    let store = client.store()?;
    match cmd {
        SshSecretCmd::List => {
            let listed = client.call(m::SSH_SECRET_LIST, json!({}))?;
            let saved = saved_secrets(&listed)?;
            if ctx.json {
                return out::json(&json!({ "items": saved, "refs": listed["refs"] }));
            }
            if ctx.quiet {
                return out::ids(saved.iter().map(String::as_str));
            }
            if saved.is_empty() {
                errln!("{}", tr("暂无已保存的密码"));
                return Ok(());
            }
            let mut table = Table::new(&[tr("编号"), tr("名称"), tr("密码")]);
            for id in &saved {
                let refs: Vec<String> = (refs_of(&listed, id).iter())
                    .map(|(field, one)| match field.as_str() {
                        "" => fr_core::form::from_text(one),
                        field => format!("{field}={}", fr_core::form::from_text(one)),
                    })
                    .collect();
                let how = match refs.is_empty() {
                    true => trc("密码", "已保存").to_string(),
                    false => refs.join(" "),
                };
                table.row(vec![
                    id.clone(),
                    name_of_host(&store, &Some(id.clone())),
                    how,
                ]);
            }
            table.print()
        }
        SshSecretCmd::Set {
            host,
            field,
            stdin,
            from,
        } => {
            let host = find_host(&store, &host)?;
            let secret = secret_arg(from, stdin, &tf!("{host} 的密码：", host = host.name))?;
            if secret == "" {
                return Err(out::usage(tr("请提供密码")));
            }
            client.call(
                m::SSH_SECRET_SET,
                json!({ "host": host.id, "secret": secret, "field": field.unwrap_or_default() }),
            )?;
            Ok(())
        }
        SshSecretCmd::Delete { hosts } => {
            let picked = (out::targets(hosts)?.iter())
                .map(|query| {
                    find_host(&store, query).map(|host| (host.id.clone(), host.name.clone()))
                })
                .collect::<Result<Vec<_>>>()?;
            let impact: Vec<String> = (picked.iter())
                .map(|(id, name)| format!("  {id}  {name}"))
                .collect();
            let question = tf!("删除 {n} 台主机保存的密码？", n = picked.len());
            out::confirm(ctx, &impact, &question)?;
            for (id, _) in picked {
                client.call(m::SSH_SECRET_DELETE, json!({ "host": id }))?;
            }
            Ok(())
        }
    }
}

fn edit_forward(store: &Store, forward: &mut Forward, fields: &ForwardFields) -> Result<()> {
    if let Some(via) = &fields.via {
        forward.host = find_host(store, via)?.id.clone();
    }
    if let Some(kind) = fields.kind {
        forward.kind = match kind {
            ForwardKindArg::Local => ForwardKind::Local,
            ForwardKindArg::Remote => ForwardKind::Remote,
            ForwardKindArg::Dynamic => ForwardKind::Dynamic,
        };
    }
    if let Some(port) = fields.port {
        forward.port = port;
    }
    if let Some(target) = &fields.target {
        forward.target = fr_core::store::forward_target(target)
            .ok_or_else(|| out::usage(tf!("转发目标无效：{target}", target = target)))?;
    }
    if forward.kind == ForwardKind::Dynamic {
        forward.target.clear();
    }
    let missing = forward.host.is_empty()
        || forward.port == 0
        || (forward.kind != ForwardKind::Dynamic && forward.target.is_empty());
    if missing {
        return Err(out::usage(tr(
            "请指定 --via 和 --port；本地和远程转发还须指定 --target",
        )));
    }
    Ok(())
}

fn forward(ctx: &Ctx, client: &mut Client, cmd: SshForwardCmd) -> Result<()> {
    let store = client.store()?;
    match cmd {
        SshForwardCmd::List => {
            let states: Vec<ForwardState> = {
                let listed = client.call(m::SSH_FORWARD_STATES, json!({}))?;
                serde_json::from_value(listed["items"].clone()).unwrap_or_default()
            };
            if ctx.json {
                let items: Vec<Value> = (store.forwards.iter())
                    .map(|forward| {
                        let mut value = serde_json::to_value(forward).unwrap_or_default();
                        let state = states.iter().find(|state| state.id == forward.id);
                        value["state"] = serde_json::to_value(state).unwrap_or_default();
                        value
                    })
                    .collect();
                return out::json(&json!({ "items": items }));
            }
            if ctx.quiet {
                return out::ids(store.forwards.iter().map(|forward| forward.id.as_str()));
            }
            if store.forwards.is_empty() {
                errln!("{}", tr("暂无端口转发"));
                return Ok(());
            }
            let mut table = Table::new(&[
                tr("编号"),
                tr("名称"),
                tr("经"),
                tr("种类"),
                tr("端口"),
                tr("目标"),
                tr("状态"),
            ]);
            for forward in &store.forwards {
                let state = states.iter().find(|state| state.id == forward.id);
                let status = match state {
                    Some(state) if state.on => tr("转发中").to_string(),
                    Some(ForwardState {
                        reason: Some(reason),
                        ..
                    }) => reason.clone(),
                    Some(_) => tr("正在连接").into(),
                    None if forward.on => tr("正在连接").into(),
                    None => tr("已停止").into(),
                };
                let kind = match forward.kind {
                    ForwardKind::Local => tr("本地"),
                    ForwardKind::Remote => tr("远程"),
                    ForwardKind::Dynamic => tr("动态"),
                };
                table.row(vec![
                    forward.id.clone(),
                    forward.name.clone(),
                    name_of_host(&store, &Some(forward.host.clone())),
                    kind.into(),
                    forward.port.to_string(),
                    forward.target.clone(),
                    status,
                ]);
            }
            table.print()
        }
        SshForwardCmd::Add { name, fields } => {
            let mut forward = Forward {
                id: new_id(&store, 'f'),
                name,
                ..Forward::default()
            };
            edit_forward(&store, &mut forward, &fields)?;
            let id = forward.id.clone();
            client.apply(vec![Op::PutForward { forward }])?;
            created(ctx, &id)
        }
        SshForwardCmd::Set {
            forward,
            name,
            fields,
        } => {
            let mut forward = find_forward(&store, &forward)?.clone();
            if let Some(name) = name {
                forward.name = name;
            }
            edit_forward(&store, &mut forward, &fields)?;
            client.apply(vec![Op::PutForward { forward }])?;
            Ok(())
        }
        SshForwardCmd::Start { forwards } => switch(client, &store, forwards, true),
        SshForwardCmd::Stop { forwards } => switch(client, &store, forwards, false),
        SshForwardCmd::Delete { forwards } => {
            let picked = (out::targets(forwards)?.iter())
                .map(|query| find_forward(&store, query))
                .collect::<Result<Vec<_>>>()?;
            let impact: Vec<String> = (picked.iter())
                .map(|forward| format!("  {}  {}", forward.id, forward.name))
                .collect();
            out::confirm(
                ctx,
                &impact,
                &tf!("删除 {n} 条端口转发？", n = picked.len()),
            )?;
            let ops = (picked.iter())
                .map(|forward| Op::RemoveForward {
                    id: forward.id.clone(),
                })
                .collect();
            client.apply(ops)?;
            Ok(())
        }
    }
}

/// 开始、停止转发（记着开没开，常驻进程重启后照旧）。
fn switch(client: &mut Client, store: &Store, forwards: Vec<String>, on: bool) -> Result<()> {
    let picked = (out::targets(forwards)?.iter())
        .map(|query| find_forward(store, query).map(|forward| forward.id.clone()))
        .collect::<Result<Vec<_>>>()?;
    let method = match on {
        true => m::SSH_FORWARD_START,
        false => m::SSH_FORWARD_STOP,
    };
    for id in picked {
        client.call(method, json!({ "id": id }))?;
    }
    Ok(())
}

fn snippet(ctx: &Ctx, client: &mut Client, cmd: SshSnippetCmd) -> Result<()> {
    let store = client.store()?;
    match cmd {
        SshSnippetCmd::List => {
            if ctx.json {
                return out::json(&json!({ "items": store.snippets }));
            }
            if ctx.quiet {
                return out::ids(store.snippets.iter().map(|snippet| snippet.id.as_str()));
            }
            if store.snippets.is_empty() {
                errln!("{}", tr("暂无快捷命令"));
                return Ok(());
            }
            let mut table = Table::new(&[tr("编号"), tr("名称"), tr("命令")]).cap(2, 60);
            for snippet in &store.snippets {
                table.row(vec![
                    snippet.id.clone(),
                    snippet.name.clone(),
                    snippet.command.clone(),
                ]);
            }
            table.print()
        }
        SshSnippetCmd::Add { name, command } => {
            let snippet = Snippet {
                id: new_id(&store, 'c'),
                name,
                command,
            };
            let id = snippet.id.clone();
            client.apply(vec![Op::PutSnippet { snippet }])?;
            created(ctx, &id)
        }
        SshSnippetCmd::Set {
            snippet,
            name,
            command,
        } => {
            let mut snippet = find_snippet(&store, &snippet)?.clone();
            if let Some(name) = name {
                snippet.name = name;
            }
            if let Some(command) = command {
                snippet.command = command;
            }
            client.apply(vec![Op::PutSnippet { snippet }])?;
            Ok(())
        }
        SshSnippetCmd::Delete { snippets } => {
            let picked = (out::targets(snippets)?.iter())
                .map(|query| find_snippet(&store, query))
                .collect::<Result<Vec<_>>>()?;
            let impact: Vec<String> = (picked.iter())
                .map(|snippet| format!("  {}  {}", snippet.id, snippet.name))
                .collect();
            out::confirm(
                ctx,
                &impact,
                &tf!("删除 {n} 条快捷命令？", n = picked.len()),
            )?;
            let ops = (picked.iter())
                .map(|snippet| Op::RemoveSnippet {
                    id: snippet.id.clone(),
                })
                .collect();
            client.apply(ops)?;
            Ok(())
        }
    }
}

fn key(ctx: &Ctx, client: &mut Client, cmd: SshKeyCmd) -> Result<()> {
    let store = client.store()?;
    // 新的那把：输出编号
    let made = |reply: Value| -> Result<()> {
        let key: Key = serde_json::from_value(reply["key"].clone())
            .context(tr("常驻进程返回的结果格式错误"))?;
        created(ctx, &key.id)
    };
    match cmd {
        SshKeyCmd::List => {
            if ctx.json {
                return out::json(&json!({ "items": store.keys }));
            }
            if ctx.quiet {
                return out::ids(store.keys.iter().map(|key| key.id.as_str()));
            }
            if store.keys.is_empty() {
                errln!("{}", tr("暂无密钥"));
                return Ok(());
            }
            let mut table = Table::new(&[tr("编号"), tr("名称"), tr("类型"), tr("指纹")]);
            for key in &store.keys {
                table.row(vec![
                    key.id.clone(),
                    key.name.clone(),
                    key.kind.clone(),
                    key.fingerprint.clone(),
                ]);
            }
            table.print()
        }
        SshKeyCmd::Show { key } => {
            let key = find_key(&store, &key)?;
            if ctx.json {
                return out::json(key);
            }
            out::fields(&[
                (tr("编号"), key.id.clone()),
                (tr("名称"), key.name.clone()),
                (tr("类型"), key.kind.clone()),
                (tr("指纹"), key.fingerprint.clone()),
                (tr("有口令"), out::yes_no(key.encrypted)),
                (tr("公钥"), key.public.clone()),
            ])
        }
        SshKeyCmd::New {
            name,
            kind,
            passphrase,
        } => {
            let passphrase = match passphrase {
                false => String::new(),
                true => {
                    if !out::can_ask() {
                        return Err(out::usage(tr("设置口令需要交互式终端")));
                    }
                    let first = super::tty::secret(tr("口令："))?;
                    let again = super::tty::secret(tr("再次输入口令："))?;
                    if first != again {
                        return Err(out::usage(tr("两次输入的口令不一致")));
                    }
                    first
                }
            };
            let kind = match kind {
                KeyKindArg::Ed25519 => "ed25519",
                KeyKindArg::Rsa => "rsa",
            };
            let params = json!({ "name": name, "kind": kind, "passphrase": passphrase });
            made(client.call(m::SSH_KEY_CREATE, params)?)
        }
        SshKeyCmd::Import { file, name } => {
            let bytes = std::fs::read(&file)
                .with_context(|| tf!("无法读取 {path}", path = file.display()))?;
            let name = name.unwrap_or_else(|| {
                file.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default()
            });
            // 旁边有 .pub 就一起带上（设了口令的私钥取不出公钥）
            let mut public = file.as_os_str().to_owned();
            public.push(".pub");
            let public = std::fs::read_to_string(public).unwrap_or_default();
            let params = json!({ "name": name, "public": public.trim() });
            let (reply, _) = client.call_with(m::SSH_KEY_IMPORT, params, &bytes)?;
            made(reply)
        }
        SshKeyCmd::Scan => {
            let scan: KeyScan = serde_json::from_value(client.call(m::SSH_KEY_SCAN, json!({}))?)
                .context(tr("常驻进程返回的结果格式错误"))?;
            // 指纹已在 Kuai 里的不列
            let kept = |print: &str| {
                !print.is_empty() && store.keys.iter().any(|key| key.fingerprint == print)
            };
            let rows: Vec<(String, &SshKey)> = (scan.machines.iter())
                .flat_map(|machine| {
                    let from = match machine.server.as_str() {
                        "" => tr("此主机").to_string(),
                        id => store.server(id).map_or(id.to_string(), |s| s.name.clone()),
                    };
                    (machine.keys.iter())
                        .filter(|key| !kept(&key.fingerprint))
                        .map(move |key| (from.clone(), key))
                })
                .collect();
            if ctx.json {
                return out::json(&scan);
            }
            if rows.is_empty() {
                errln!("{}", tr("没有未导入的私钥"));
                return Ok(());
            }
            let mut table = Table::new(&[tr("主机"), tr("文件名"), tr("类型"), tr("指纹")]);
            for (from, key) in rows {
                table.row(vec![
                    from,
                    key.name.clone(),
                    key.kind.clone(),
                    key.fingerprint.clone(),
                ]);
            }
            table.print()
        }
        SshKeyCmd::Adopt { name, from } => {
            let server = match from {
                Some(query) => find_server(&store, &query)?.id.clone(),
                None => String::new(),
            };
            made(client.call(m::SSH_KEY_ADOPT, json!({ "name": name, "server": server }))?)
        }
        SshKeyCmd::Rename { key, name } => {
            let key = Key {
                name,
                ..find_key(&store, &key)?.clone()
            };
            client.apply(vec![Op::PutKey { key }])?;
            Ok(())
        }
        SshKeyCmd::Install { key, to } => {
            let key = find_key(&store, &key)?;
            let host = find_host(&store, &to)?;
            let reply = client.call(
                m::SSH_KEY_INSTALL,
                json!({ "key": key.id, "host": host.id }),
            )?;
            if ctx.json {
                return out::json(&reply);
            }
            if !ctx.quiet {
                let (key, host) = (&key.name, &host.name);
                outln!(
                    "{}",
                    match reply["used"].as_bool() == Some(true) {
                        true => tf!("公钥 {key} 已安装到 {host}，此后用它登录", key, host),
                        false => tf!("公钥 {key} 已安装到 {host}", key, host),
                    }
                );
            }
            Ok(())
        }
        SshKeyCmd::Delete { keys } => {
            let picked = (out::targets(keys)?.iter())
                .map(|query| find_key(&store, query))
                .collect::<Result<Vec<_>>>()?;
            let impact: Vec<String> = (picked.iter())
                .map(|key| format!("  {}  {}  {}", key.id, key.name, key.fingerprint))
                .collect();
            let question = tf!(
                "删除 {n} 把密钥？各台主机上的私钥一并删除。",
                n = picked.len()
            );
            out::confirm(ctx, &impact, &question)?;
            for key in picked {
                client.call(m::SSH_KEY_DELETE, json!({ "key": key.id }))?;
            }
            Ok(())
        }
    }
}

fn import(ctx: &Ctx, client: &mut Client, args: SshImportArgs) -> Result<()> {
    let Some(source) = args.source else {
        let scan: ImportScan = client.call_as(m::SSH_IMPORT_SCAN, json!({}))?;
        if ctx.json {
            return out::json(&scan);
        }
        let mut table = Table::new(&[tr("来源"), tr("主机")]);
        for found in &scan.found {
            table.row(vec![
                found.source.label().to_string(),
                found.count.to_string(),
            ]);
        }
        match table.is_empty() {
            true => outln!("{}", tr("此主机上未找到可导入的程序")),
            false => table.print()?,
        }
        return Ok(());
    };
    let source = import_source(source);
    let files = match &args.path {
        Some(path) => import_files(path)?,
        None if source.is_file() => bail!(out::usage(tr("请指定文件"))),
        None => Vec::new(),
    };
    let passphrase = match source == Source::Kuai && args.stdin {
        true => read_secret(true, "")?,
        false => String::new(),
    };
    let read = json!({ "source": source, "files": files, "passphrase": passphrase, "secrets": !args.dry_run });
    let mut batch: Batch = client.call_as(m::SSH_IMPORT_READ, read)?;
    let picked = |item: &Candidate| item.on || (args.update && item.existing.is_some());
    let mark = |item: &Candidate| match (picked(item), item.existing.is_some()) {
        (true, true) => tr("将更新"),
        (true, false) => tr("将导入"),
        (false, true) => tr("已存在"),
        _ if item.jump_lost => tr("跳板未导入"),
        _ => tr("跳过"),
    };
    if ctx.json && args.dry_run {
        return out::json(&batch);
    }
    if !ctx.quiet && !ctx.json {
        let mut table = Table::new(&[tr("名称"), tr("目标"), tr("分组"), tr("结果")]);
        for item in &batch.items {
            table.row(vec![
                item.name.clone(),
                item.shown_target().to_string(),
                item.groups.join("/"),
                mark(item).into(),
            ]);
        }
        table.print()?;
        if batch.skipped > 0 {
            outln!("{}", tf!("已跳过 {n} 条非 SSH 会话", n = batch.skipped));
        }
    }
    if args.dry_run {
        return Ok(());
    }
    batch.items.retain(picked);
    let into: Vec<String> = (args.into.as_deref().unwrap_or_default().split('/'))
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect();
    for item in &mut batch.items {
        if matches!(args.groups, ImportGroupsArg::None) {
            item.groups.clear();
        }
        item.groups.splice(0..0, into.iter().cloned());
        if args.no_passwords {
            item.password = None;
        }
        if args.no_keys {
            item.key = None;
        }
    }
    for group in &mut batch.groups {
        group.path.splice(0..0, into.iter().cloned());
    }
    if batch.items.is_empty() {
        outln!("{}", tr("没有需要导入的主机"));
        return Ok(());
    }
    let done: SshImported = client.call_as(m::SSH_IMPORT_APPLY, serde_json::to_value(&batch)?)?;
    if ctx.json {
        return out::json(&done);
    }
    outln!("{}", imported_text(&done));
    if let Some(err) = &done.key_error {
        let names = done.unkeyed.join(tr("、"));
        outln!("{}", tf!("{names} 的密钥未导入：{err}", names, err));
    }
    // 主机加上了、密码没存成的：报错退出，用 `kuai ssh secret set` 补存
    if let Some(err) = &done.unsaved_error {
        let names = done.unsaved.join(tr("、"));
        bail!(tf!("{names} 已导入，密码未保存：{err}", names, err));
    }
    Ok(())
}

/// 「已导入 3 台，更新 1 台，新建 2 个分组」：是 0 的不写。
fn imported_text(done: &SshImported) -> String {
    let mut parts = vec![tf!("已导入 {n} 台", n = done.added)];
    let more = [
        (done.updated, tf!("更新 {n} 台", n = done.updated)),
        (done.groups, tf!("新建 {n} 个分组", n = done.groups)),
        (done.keys, tf!("新增 {n} 把密钥", n = done.keys)),
        (done.forwards, tf!("新增 {n} 条端口转发", n = done.forwards)),
        (done.snippets, tf!("新增 {n} 条快捷命令", n = done.snippets)),
    ];
    parts.extend(
        more.into_iter()
            .filter(|(n, _)| *n > 0)
            .map(|(_, text)| text),
    );
    parts.join(tr("，"))
}

fn import_source(source: ImportSourceArg) -> Source {
    match source {
        ImportSourceArg::SshConfig => Source::Openssh,
        ImportSourceArg::Xshell => Source::Xshell,
        ImportSourceArg::Putty => Source::Putty,
        ImportSourceArg::Mobaxterm => Source::Mobaxterm,
        ImportSourceArg::Securecrt => Source::Securecrt,
        ImportSourceArg::Finalshell => Source::Finalshell,
        ImportSourceArg::Windterm => Source::Windterm,
        ImportSourceArg::Tabby => Source::Tabby,
        ImportSourceArg::Winscp => Source::Winscp,
        ImportSourceArg::Electerm => Source::Electerm,
        ImportSourceArg::Csv => Source::Csv,
        ImportSourceArg::Kuai => Source::Kuai,
    }
}

/// 选的文件或文件夹（这台电脑上的）交给 kuaid 读。
fn import_files(path: &std::path::Path) -> Result<Vec<ImportFile>> {
    use crate::sshx::import::Files;
    let files = match path.is_dir() {
        true => Files::dir(path, |_| true),
        false => Files::file(path),
    };
    let files = files.with_context(|| tf!("无法读取 {path}", path = path.display()))?;
    let list = (files.iter())
        .map(|(name, data)| ImportFile {
            path: name.to_string(),
            data: fr_core::b64::encode(data),
        })
        .collect();
    Ok(list)
}

fn export(ctx: &Ctx, client: &mut Client, args: SshExportArgs) -> Result<()> {
    let store = client.store()?;
    let format = match args.format {
        Some(ExportFormatArg::Kuai) => ExportFormat::Kuai,
        Some(ExportFormatArg::Openssh) => ExportFormat::Openssh,
        Some(ExportFormatArg::Csv) => ExportFormat::Csv,
        None => {
            let name = args.file.to_string_lossy().to_lowercase();
            match () {
                _ if name.ends_with(".csv") => ExportFormat::Csv,
                _ if name.ends_with("config") || name.ends_with(".conf") => ExportFormat::Openssh,
                _ => ExportFormat::Kuai,
            }
        }
    };
    let mut hosts: Vec<String> = (args.hosts.iter())
        .map(|query| find_host(&store, query).map(|host| host.id.clone()))
        .collect::<Result<_>>()?;
    if let Some(group) = &args.group {
        let group = find_group(&store, group)?;
        let tree = store.group_tree();
        let under = tree.subtree(&group.id);
        let inside = |host: &&Host| host.group.as_deref().is_some_and(|id| under.contains(&id));
        hosts.extend(
            store
                .hosts
                .iter()
                .filter(inside)
                .map(|host| host.id.clone()),
        );
    }
    if args.hosts.is_empty() && args.group.is_none() {
        hosts = store.hosts.iter().map(|host| host.id.clone()).collect();
    }
    let kuai = format == ExportFormat::Kuai;
    if !kuai && args.passwords {
        bail!(out::usage(tr("只有 Kuai 文件能带密码")));
    }
    let secret = kuai && (args.passwords || args.keys);
    let passphrase = match secret {
        true => read_secret(args.stdin, tr("加密口令："))?,
        false => String::new(),
    };
    if secret && passphrase.is_empty() {
        bail!(out::usage(tr("带密码、密钥的 Kuai 文件须设口令")));
    }
    out::overwrite(ctx, &args.file)?;
    let ask = SshExportAsk {
        format,
        hosts,
        groups: !args.bare,
        snippets: !args.bare && kuai,
        forwards: !args.bare,
        passwords: args.passwords,
        keys: args.keys,
        passphrase,
    };
    let done: SshExported = client.call_as(m::SSH_EXPORT, serde_json::to_value(&ask)?)?;
    let data = fr_core::b64::decode(&done.data).context("data")?;
    std::fs::write(&args.file, data)
        .with_context(|| tf!("无法写入 {path}", path = args.file.display()))?;
    if !ctx.quiet && !ctx.json {
        outln!("{}", tf!("已导出到 {path}", path = args.file.display()));
    }
    if done.skipped > 0 {
        let skipped = tf!("已跳过 {n} 台不使用 SSH 连接的主机", n = done.skipped);
        errln!("{skipped}");
    }
    Ok(())
}
