//! 主机上存的数据：`repo`、`workspace`、`preset`、`host`。改动经 `state.apply` 交给常驻进程，
//! 和桌面端改的是同一份。

use anyhow::{Context as _, Result};
use fr_core::i18n::{tr, trc};
use fr_core::preset::Preset;
use fr_core::store::{Op, RepoRef, Store};
use fr_core::tf;
use serde_json::{Value, json};

use super::args::{HostCmd, PresetCmd, PresetFields, ProxyCmd, RepoCmd, Toggle, WorkspaceCmd};
use super::client::Client;
use super::out::{self, Ctx, Table};
use super::session::absolute;

/// 一个仓库：路径和显示的名字。
struct Repo {
    path: String,
    name: String,
}

fn repos(store: &Store) -> Vec<Repo> {
    (store.repos.iter())
        .map(|path| Repo {
            path: path.clone(),
            name: repo_name(store, path),
        })
        .collect()
}

/// 起的名字，没起的用目录名。
fn repo_name(store: &Store, path: &str) -> String {
    match store.names.get(path) {
        Some(name) => name.clone(),
        None => (path
            .trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next())
        .unwrap_or(path)
        .to_string(),
    }
}

/// 同一个路径的几种写法：Windows 上不分大小写、两种斜杠都认。
fn same_path(a: &str, b: &str, windows: bool) -> bool {
    let norm = |path: &str| {
        let path = path.replace('\\', "/").trim_end_matches('/').to_string();
        match windows {
            true => path.to_lowercase(),
            false => path,
        }
    };
    norm(a) == norm(b)
}

/// 照路径或名字找仓库：路径相对当前目录。
fn find_repo<'a>(list: &'a [Repo], query: &str, windows: bool) -> Result<&'a Repo> {
    let full = absolute(query);
    if let Some(found) = list
        .iter()
        .find(|repo| same_path(&repo.path, &full, windows))
    {
        return Ok(found);
    }
    out::resolve(list, query, trc("对象", "仓库"), |repo| {
        (&repo.path, &repo.name)
    })
}

/// 选项里给的仓库：列表里的照路径或名称找（没起名的是目录名），不在列表里的要是已有的目录。
pub(super) fn repo_path(store: &Store, query: &str, windows: bool) -> Result<String> {
    let list = repos(store);
    let full = absolute(query);
    let lower = query.to_lowercase();
    let listed = list.iter().any(|repo| {
        repo.path == query
            || same_path(&repo.path, &full, windows)
            || repo.name.to_lowercase() == lower
    });
    if listed {
        return find_repo(&list, query, windows).map(|repo| repo.path.clone());
    }
    match std::path::Path::new(&full).is_dir() {
        true => Ok(full),
        false => Err(out::not_found(trc("对象", "仓库"), query)),
    }
}

/// 本机的目录：要存在。
fn local_dir(path: &str) -> Result<String> {
    let full = absolute(path);
    if !std::path::Path::new(&full).is_dir() {
        return Err(out::not_found(trc("对象", "目录"), &full));
    }
    Ok(full)
}

pub fn repo(ctx: &Ctx, cmd: RepoCmd) -> Result<()> {
    let mut client = Client::connect(true)?;
    let windows = client.windows();
    let store = client.store()?;
    let list = repos(&store);
    match cmd {
        RepoCmd::List => {
            if ctx.json {
                let items: Vec<Value> = (list.iter())
                    .map(|repo| json!({ "path": repo.path, "name": repo.name }))
                    .collect();
                return out::json(&json!({ "items": items }));
            }
            if ctx.quiet {
                return out::ids(list.iter().map(|repo| repo.path.as_str()));
            }
            if list.is_empty() {
                errln!("{}", tr("暂无仓库"));
                return Ok(());
            }
            let mut table = Table::new(&[tr("名称"), tr("路径")]);
            for repo in &list {
                table.row(vec![repo.name.clone(), repo.path.clone()]);
            }
            table.print()
        }
        RepoCmd::Add { paths } => {
            let paths = (paths.iter())
                .map(|path| local_dir(path))
                .collect::<Result<Vec<_>>>()?;
            let ops = paths
                .iter()
                .map(|path| Op::AddRepo { path: path.clone() })
                .collect();
            client.apply(ops)?;
            done(ctx, &paths, |path| tf!("已添加 {path}", path = path))
        }
        RepoCmd::Remove { repos: wanted } => {
            let picked = (out::targets(wanted)?.iter())
                .map(|query| find_repo(&list, query, windows).map(|repo| repo.path.clone()))
                .collect::<Result<Vec<_>>>()?;
            let ops = picked
                .iter()
                .map(|path| Op::RemoveRepo { path: path.clone() })
                .collect();
            client.apply(ops)?;
            done(ctx, &picked, |path| tf!("已移除 {path}", path = path))
        }
        RepoCmd::Rename { repo, name } => {
            let path = find_repo(&list, &repo, windows)?.path.clone();
            let name = name.filter(|name| !name.trim().is_empty());
            client.apply(vec![Op::RenameRepo { path, name }])?;
            Ok(())
        }
    }
}

/// 一项一句「已……」（`-q`、`--json` 时不说）。
fn done(ctx: &Ctx, items: &[String], text: impl Fn(&str) -> String) -> Result<()> {
    if ctx.quiet || ctx.json {
        return Ok(());
    }
    for item in items {
        outln!("{}", text(item));
    }
    Ok(())
}

fn find_workspace<'a>(store: &'a Store, query: &str) -> Result<&'a fr_core::store::Workspace> {
    out::resolve(&store.workspaces, query, trc("对象", "工作区"), |ws| {
        (&ws.id, &ws.name)
    })
}

/// 新工作区的 id：`w` 加毫秒数，重了往后加。
fn new_workspace_id(store: &Store) -> String {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis());
    (millis..)
        .map(|n| format!("w{n}"))
        .find(|id| !store.workspaces.iter().any(|ws| ws.id == *id))
        .unwrap_or_default()
}

/// 工作区里的一个仓库给人看的写法：别的主机上的带上主机的名字。
fn member(store: &Store, repo: &RepoRef) -> String {
    match &repo.server {
        None => repo.path.clone(),
        Some(id) => {
            let host = store
                .server(id)
                .map_or(id.as_str(), |server| server.name.as_str());
            format!("{host}:{}", repo.path)
        }
    }
}

pub fn workspace(ctx: &Ctx, cmd: WorkspaceCmd) -> Result<()> {
    let mut client = Client::connect(true)?;
    let windows = client.windows();
    let store = client.store()?;
    match cmd {
        WorkspaceCmd::List => {
            if ctx.json {
                return out::json(&json!({ "items": store.workspaces }));
            }
            if ctx.quiet {
                return out::ids(store.workspaces.iter().map(|ws| ws.id.as_str()));
            }
            if store.workspaces.is_empty() {
                errln!("{}", tr("暂无工作区"));
                return Ok(());
            }
            let mut table = Table::new(&[tr("编号"), tr("名称"), tr("仓库")]);
            for ws in &store.workspaces {
                table.row(vec![
                    ws.id.clone(),
                    ws.name.clone(),
                    ws.repos.len().to_string(),
                ]);
            }
            table.print()
        }
        WorkspaceCmd::Show { workspace } => {
            let ws = find_workspace(&store, &workspace)?;
            if ctx.json {
                return out::json(ws);
            }
            let members: Vec<String> = ws.repos.iter().map(|repo| member(&store, repo)).collect();
            out::fields(&[
                (tr("编号"), ws.id.clone()),
                (tr("名称"), ws.name.clone()),
                (tr("仓库"), members.join("\n  ")),
            ])
        }
        WorkspaceCmd::Add { name } => {
            let id = new_workspace_id(&store);
            client.apply(vec![Op::AddWorkspace {
                id: id.clone(),
                name,
            }])?;
            created(ctx, &id)
        }
        WorkspaceCmd::Rename { workspace, name } => {
            let id = find_workspace(&store, &workspace)?.id.clone();
            client.apply(vec![Op::RenameWorkspace { id, name }])?;
            Ok(())
        }
        WorkspaceCmd::Delete { workspaces } => {
            let picked = (out::targets(workspaces)?.iter())
                .map(|query| find_workspace(&store, query))
                .collect::<Result<Vec<_>>>()?;
            let impact: Vec<String> = (picked.iter())
                .map(|ws| format!("  {}  {}", ws.id, ws.name))
                .collect();
            let question = tf!("删除这 {n} 个工作区吗？仓库仍在列表中。", n = picked.len());
            out::confirm(ctx, &impact, &question)?;
            let ops = (picked.iter())
                .map(|ws| Op::RemoveWorkspace { id: ws.id.clone() })
                .collect();
            client.apply(ops)?;
            Ok(())
        }
        WorkspaceCmd::AddRepo { workspace, paths } => {
            let id = find_workspace(&store, &workspace)?.id.clone();
            let ops = (paths.iter())
                .map(|path| {
                    let repo = RepoRef::local(local_dir(path)?);
                    Ok(Op::AddToWorkspace {
                        id: id.clone(),
                        repo,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            client.apply(ops)?;
            Ok(())
        }
        WorkspaceCmd::RemoveRepo {
            workspace,
            repos: wanted,
        } => {
            let ws = find_workspace(&store, &workspace)?;
            let members: Vec<Repo> = (ws.repos.iter())
                .filter(|repo| repo.server.is_none())
                .map(|repo| Repo {
                    path: repo.path.clone(),
                    name: repo_name(&store, &repo.path),
                })
                .collect();
            let ops = (wanted.iter())
                .map(|query| {
                    let repo = find_repo(&members, query, windows)?;
                    Ok(Op::RemoveFromWorkspace {
                        id: ws.id.clone(),
                        repo: RepoRef::local(repo.path.clone()),
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            client.apply(ops)?;
            Ok(())
        }
    }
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

/// 读 `--from` 给的 JSON 文件。
pub fn read_json<T: serde::de::DeserializeOwned>(path: &std::path::Path) -> Result<T> {
    let text = std::fs::read_to_string(path)
        .with_context(|| tf!("无法读取 {path}", path = path.display()))?;
    serde_json::from_str(&text).map_err(|err| {
        out::usage(tf!(
            "{path} 的内容无效：{err}",
            path = path.display(),
            err = err
        ))
    })
}

pub fn toggle(value: Option<Toggle>, current: bool) -> bool {
    match value {
        Some(Toggle::Yes) => true,
        Some(Toggle::No) => false,
        None => current,
    }
}

/// 照选项改预设。
fn edit_preset(preset: &mut Preset, fields: &PresetFields) {
    if let Some(name) = &fields.name {
        preset.name = name.clone();
    }
    if let Some(command) = &fields.command {
        preset.command = command.clone();
    }
    if let Some(resume) = &fields.resume {
        preset.resume = resume.clone();
    }
    preset.shown = toggle(fields.shown, preset.shown);
}

pub fn preset(ctx: &Ctx, cmd: PresetCmd) -> Result<()> {
    let mut client = Client::connect(true)?;
    let store = client.store()?;
    let mut list = fr_core::preset::resolved(&store);
    let default = store.preset_default.clone();
    let find = |list: &[Preset], query: &str| -> Result<usize> {
        let found = out::resolve(list, query, trc("对象", "预设"), |preset| {
            (&preset.id, &preset.name)
        })?;
        Ok(list
            .iter()
            .position(|preset| preset.id == found.id)
            .unwrap_or(0))
    };
    let save = |client: &mut Client, presets: Option<Vec<Preset>>, default: String| -> Result<()> {
        client.apply(vec![Op::SetPresets { presets, default }])?;
        Ok(())
    };
    match cmd {
        PresetCmd::List => {
            if ctx.json {
                return out::json(&json!({ "items": list, "default": default }));
            }
            if ctx.quiet {
                return out::ids(list.iter().map(|preset| preset.id.as_str()));
            }
            let mut table =
                Table::new(&[tr("编号"), tr("名称"), tr("命令"), tr("默认")]).cap(2, 60);
            for preset in &list {
                let mut flags = Vec::new();
                if preset.id == default {
                    flags.push(tr("默认运行"));
                }
                if !preset.shown {
                    flags.push(tr("隐藏"));
                }
                table.row(vec![
                    preset.id.clone(),
                    preset.name.clone(),
                    preset.command.clone(),
                    flags.join(tr("、")),
                ]);
            }
            table.print()
        }
        PresetCmd::Show { preset } => {
            let preset = &list[find(&list, &preset)?];
            if ctx.json {
                return out::json(preset);
            }
            out::fields(&[
                (tr("编号"), preset.id.clone()),
                (tr("名称"), preset.name.clone()),
                (tr("命令"), preset.command.clone()),
                (tr("继续上次对话"), preset.resume.clone()),
                (tr("在菜单中显示"), out::yes_no(preset.shown)),
                (tr("默认运行"), out::yes_no(preset.id == default)),
            ])
        }
        PresetCmd::Add(fields) => {
            let mut preset: Preset = match &fields.from {
                Some(path) => read_json(path)?,
                None => Preset {
                    id: String::new(),
                    name: String::new(),
                    command: String::new(),
                    resume: String::new(),
                    icon: String::new(),
                    hue: None,
                    shown: true,
                    places: Vec::new(),
                    background: false,
                },
            };
            edit_preset(&mut preset, &fields);
            if preset.name.trim().is_empty() || preset.command.trim().is_empty() {
                return Err(out::usage(tr("请指定 --name 和 --command")));
            }
            if preset.id.is_empty() || list.iter().any(|have| have.id == preset.id) {
                preset.id = fr_core::preset::new_id(&list);
            }
            let id = preset.id.clone();
            list.push(preset);
            save(&mut client, Some(list), default)?;
            created(ctx, &id)
        }
        PresetCmd::Set { preset, fields } => {
            let at = find(&list, &preset)?;
            if let Some(path) = &fields.from {
                let mut read: Preset = read_json(path)?;
                read.id = list[at].id.clone();
                list[at] = read;
            }
            edit_preset(&mut list[at], &fields);
            save(&mut client, Some(list), default)
        }
        PresetCmd::Delete { presets } => {
            let picked = (out::targets(presets)?.iter())
                .map(|query| find(&list, query).map(|at| list[at].clone()))
                .collect::<Result<Vec<_>>>()?;
            let impact: Vec<String> = (picked.iter())
                .map(|preset| format!("  {}  {}", preset.id, preset.name))
                .collect();
            out::confirm(
                ctx,
                &impact,
                &tf!("删除这 {n} 个预设吗？", n = picked.len()),
            )?;
            list.retain(|preset| !picked.iter().any(|gone| gone.id == preset.id));
            let default = match picked.iter().any(|gone| gone.id == default) {
                true => String::new(),
                false => default,
            };
            save(&mut client, Some(list), default)
        }
        PresetCmd::Default { preset, none } => {
            let wanted = match (preset, none) {
                (Some(query), _) => Some(list[find(&list, &query)?].id.clone()),
                (None, true) => Some(String::new()),
                (None, false) => None,
            };
            match wanted {
                // 预设没改过的照旧不存（用内置的）
                Some(id) => save(&mut client, store.presets.clone(), id),
                None if ctx.json => out::json(&json!({ "default": default })),
                None if default.is_empty() => {
                    outln!("{}", tr("未设置默认预设"));
                    Ok(())
                }
                None => {
                    let name = list.iter().find(|preset| preset.id == default);
                    outln!(
                        "{}",
                        name.map_or(default.as_str(), |preset| preset.name.as_str())
                    );
                    Ok(())
                }
            }
        }
    }
}

/// `kuaid proxy`：看、设、清此主机的代理（存在状态文件里，和桌面端「常驻进程」页的是同一项）。
pub fn proxy(ctx: &Ctx, cmd: ProxyCmd) -> Result<()> {
    let mut client = Client::connect(true)?;
    let store = match cmd {
        ProxyCmd::Status => client.store()?,
        ProxyCmd::Set { address } => client.apply(vec![Op::SetProxy { proxy: address }])?,
        ProxyCmd::Clear => client.apply(vec![Op::SetProxy {
            proxy: String::new(),
        }])?,
        ProxyCmd::Opencode { on } => client.apply(vec![Op::SetOpencodeStandalone {
            on: on == Toggle::Yes,
        }])?,
    };
    let state = match store.proxy.is_empty() {
        true => None,
        false => {
            let status: fr_core::protocol::DaemonStatus =
                client.call_as(fr_core::protocol::method::DAEMON_STATUS, json!({}))?;
            status.proxy
        }
    };
    if ctx.json {
        return out::json(&json!({
            "proxy": store.proxy,
            "ready": state.as_ref().map(|state| state.ready),
            "waiting": state.as_ref().map_or(0, |state| state.waiting),
            "opencode_standalone": store.opencode_standalone,
        }));
    }
    if ctx.quiet {
        return Ok(());
    }
    let line = match (store.proxy(), state) {
        (None, _) => tr("代理：未设置").to_string(),
        (Some(proxy), Some(state)) if !state.ready => tf!(
            "代理：{url} · 无法连接 · {n} 个等待中",
            url = proxy.url.as_str(),
            n = state.waiting.to_string()
        ),
        (Some(proxy), _) => tf!("代理：{url} · 已就绪", url = proxy.url.as_str()),
    };
    println!("{line}");
    if store.opencode_standalone {
        println!("{}", tr("OpenCode：以 --standalone 启动"));
    }
    Ok(())
}

pub fn host(ctx: &Ctx, cmd: HostCmd) -> Result<()> {
    let mut client = Client::connect(true)?;
    let store = client.store()?;
    let name_of = |id: &Option<String>| {
        id.as_deref()
            .map(|id| {
                store
                    .server(id)
                    .map_or(id, |server| server.name.as_str())
                    .to_string()
            })
            .unwrap_or_default()
    };
    match cmd {
        HostCmd::List => {
            if ctx.json {
                return out::json(&json!({ "items": store.servers }));
            }
            if ctx.quiet {
                return out::ids(store.servers.iter().map(|server| server.id.as_str()));
            }
            if store.servers.is_empty() {
                errln!("{}", tr("暂无主机"));
                return Ok(());
            }
            let mut table = Table::new(&[tr("编号"), tr("名称"), tr("目标"), tr("跳板机")]);
            for server in &store.servers {
                table.row(vec![
                    server.id.clone(),
                    server.name.clone(),
                    server.destination.clone(),
                    name_of(&server.jump),
                ]);
            }
            table.print()
        }
        HostCmd::Show { host } => {
            let server = out::resolve(&store.servers, &host, trc("对象", "主机"), |server| {
                (&server.id, &server.name)
            })?;
            if ctx.json {
                return out::json(server);
            }
            out::fields(&[
                (tr("编号"), server.id.clone()),
                (tr("名称"), server.name.clone()),
                (tr("目标"), server.destination.clone()),
                (tr("跳板机"), name_of(&server.jump)),
                (
                    tr("私钥文件"),
                    server.identity_file.clone().unwrap_or_default(),
                ),
                (tr("转发 ssh-agent"), out::yes_no(server.forward_agent)),
                (tr("用密码登录"), out::yes_no(server.password_auth)),
            ])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::protocol::{ApiError, ErrorCode};

    #[test]
    fn 选项里的仓库照路径或名称找() {
        let mut store = Store::default();
        store.repos = ["C:/work/app", "C:/work/lib", "D:/x/lib", "E:/y/core"]
            .map(String::from)
            .to_vec();
        store.names.insert("E:/y/core".into(), "核心".into());
        let find = |query: &str| repo_path(&store, query, true);
        // 没起名的是目录名，起过的用起的名字
        assert_eq!(find("app").unwrap(), "C:/work/app");
        assert_eq!(find("APP").unwrap(), "C:/work/app");
        assert_eq!(find("核心").unwrap(), "E:/y/core");
        assert_eq!(find("C:/work/lib").unwrap(), "C:/work/lib");
        if cfg!(windows) {
            assert_eq!(find(r"c:\work\APP").unwrap(), "C:/work/app");
        }
        // 重名的要用路径
        let err = find("lib").unwrap_err();
        assert_eq!(out::exit_code(&err), out::USAGE, "{err}");
        // 不在列表里的已有目录照收，都不是的报找不到
        let dir = std::env::temp_dir().to_string_lossy().to_string();
        assert_eq!(find(&dir).unwrap(), absolute(&dir));
        let err = find("没有这个仓库").unwrap_err();
        assert_eq!(ApiError::code_of(&err), Some(ErrorCode::NotFound), "{err}");
    }
}
