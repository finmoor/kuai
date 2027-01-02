//! 主机上存的数据：`repo`、`project`、`preset`、`host`。改动经 `state.apply` 交给常驻进程，
//! 和桌面端改的是同一份。

use anyhow::{Context as _, Result, bail};
use fr_core::folders;
use fr_core::form;
use fr_core::i18n::{tr, trc};
use fr_core::operation::{ItemState, Operation};
use fr_core::preset::Preset;
use fr_core::program::Program;
use fr_core::protocol::{
    CAP_GIT, CAP_PROJECTS, FsStat, HostEvent, HostForward, HostSecret, HostTested, SecretStatus,
    method as m,
};
use fr_core::repo::StatusItem;
use fr_core::secrets::SecretRef;
use fr_core::ssh::Target;
use fr_core::store::{Op, Reach, RepoRef, Server, Store, Workspace};
use fr_core::sync_view;
use fr_core::tf;
use serde_json::{Value, json};

use super::args::{
    AwakeCmd, HostCmd, HostSecretCmd, PresetCmd, PresetFields, ProjectCmd, ProxyCmd, RepoCmd,
    SecretFrom, ServerSettings, SleepCmd, Toggle, TrayCmd, WebCmd,
};
use super::client::{self, Client};
use super::out::{self, Ctx, Table};
use super::path::absolute;
use super::roll;

/// 一个仓库：路径和显示的名字。
struct Repo {
    path: String,
    name: String,
}

/// 预设用在哪几台：那几台里有用不了的，后面写缺什么。
fn on_hosts(store: &Store, me: &str, preset: &Preset) -> String {
    let key = fr_core::ledger::key(fr_core::ledger::PRESET, &preset.id);
    let tags = sync_view::tags(store, me, &key, &preset.span);
    let lacking = sync_view::lacking(&tags, &preset.span);
    let used = sync_view::used_on(&tags, &preset.span);
    match lacking.is_empty() {
        true => used,
        false => tf!("{hosts}（{why}）", hosts = used, why = lacking.join("；")),
    }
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

/// 照路径或名字找仓库：相对路径的算法见 [`super::path`]。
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

/// 选项里给的仓库：列表里的照路径或名称找（没起名的是目录名），不在列表里的要是已有的目录
/// （`is_dir` 查，见 [`is_dir`]）。
pub(super) fn repo_path(
    store: &Store,
    query: &str,
    windows: bool,
    is_dir: impl FnOnce(&str) -> Result<bool>,
) -> Result<String> {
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
    match is_dir(&full)? {
        true => Ok(full),
        false => Err(out::not_found(trc("对象", "仓库"), query)),
    }
}

/// 办事的那台主机上有没有这个目录（`full` 是绝对路径）：别的主机上的经 `fs.stat` 问。
pub(super) fn is_dir(client: &mut Client, full: &str) -> Result<bool> {
    if client::remote().is_none() {
        return Ok(std::path::Path::new(full).is_dir());
    }
    let stat: FsStat = client.call_as(m::FS_STAT, super::files::place(full))?;
    Ok(stat.exists && stat.dir)
}

/// 办事的那台主机上的目录：要存在。
fn existing_dir(client: &mut Client, path: &str) -> Result<String> {
    let full = absolute(path);
    if !is_dir(client, &full)? {
        return Err(out::not_found(trc("对象", "目录"), &full));
    }
    Ok(full)
}

/// 要加进列表的仓库：目录所在 Git 仓库的根（选到子目录的登记根，和桌面端一样）。不是仓库的
/// 报错，初始化留给 `git init`。旧版 kuaid 没有 `repo.locate`，只查目录在不在。
fn repo_root(client: &mut Client, path: &str) -> Result<String> {
    let full = existing_dir(client, path)?;
    if !client.hello.capabilities.iter().any(|cap| cap == CAP_GIT) {
        return Ok(full);
    }
    let located: fr_core::repo::Located =
        client.call_as(m::REPO_LOCATE, json!({ "path": full }))?;
    match located.root {
        // git 给的是 `/`：Windows 上换成 `\`，和桌面端登记的写法一样
        Some(root) if client.windows() => Ok(root.replace('/', "\\")),
        Some(root) => Ok(root),
        None => Err(out::usage(tf!(
            "{dir} 不是 Git 仓库。可先运行 git init。",
            dir = full
        ))),
    }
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
            let mut roots: Vec<String> = Vec::new();
            for path in &paths {
                let root = repo_root(&mut client, path)?;
                if !roots.iter().any(|have| same_path(have, &root, windows)) {
                    roots.push(root);
                }
            }
            let ops = roots
                .iter()
                .map(|path| Op::AddRepo { path: path.clone() })
                .collect();
            client.apply(ops)?;
            if ctx.json {
                return out::json(&json!({ "items": roots }));
            }
            done(ctx, &roots, |path| tf!("已添加 {path}", path = path))
        }
        RepoCmd::Remove { repos: wanted } => {
            let picked = (out::targets(wanted)?.iter())
                .map(|query| find_repo(&list, query, windows).map(|repo| repo.path.clone()))
                .collect::<Result<Vec<_>>>()?;
            let impact: Vec<String> = picked.iter().map(|path| format!("  {path}")).collect();
            let question = tf!("从列表中移除 {n} 个仓库？目录保留。", n = picked.len());
            out::confirm(ctx, &impact, &question)?;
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
        RepoCmd::Status { repos: wanted } => {
            let paths = picked(&mut client, &store, wanted, windows)?;
            repo_status(ctx, &mut client, &store, paths)
        }
        RepoCmd::Fetch {
            repos: wanted,
            prune,
        } => {
            let paths = picked(&mut client, &store, wanted, windows)?;
            repo_remote(ctx, &mut client, &store, paths, m::REPO_FETCH, prune)
        }
        RepoCmd::Message {
            repo,
            amend,
            program,
            model,
        } => {
            let query = repo.as_deref().unwrap_or(".");
            let repo = repo_path(&store, query, windows, |full| is_dir(&mut client, full))?;
            super::oneshot::message(ctx, &mut client, repo, amend, program, model)
        }
        RepoCmd::Pull { repos: wanted } => {
            let paths = picked(&mut client, &store, wanted, windows)?;
            repo_remote(ctx, &mut client, &store, paths, m::REPO_PULL, false)
        }
    }
}

/// 要操作的仓库：给了的照路径或名称找（不在列表里的要是已有的目录），没给是列表里的全部。
fn picked(
    client: &mut Client,
    store: &Store,
    wanted: Vec<String>,
    windows: bool,
) -> Result<Vec<String>> {
    if wanted.is_empty() {
        let all: Vec<String> = repos(store).into_iter().map(|repo| repo.path).collect();
        if all.is_empty() {
            return Err(out::failed(tr("暂无仓库")));
        }
        return Ok(all);
    }
    (out::targets(wanted)?.iter())
        .map(|query| repo_path(store, query, windows, |full| is_dir(client, full)))
        .collect()
}

/// 列表里的显示名称；不在列表里的写路径。
fn shown_name(store: &Store, path: &str) -> String {
    match store.repos.iter().any(|repo| repo == path) {
        true => repo_name(store, path),
        false => path.to_string(),
    }
}

/// `repo status`：几个仓库的分支、改动数、和上游差几个提交。有仓库读不了的照样列出来，最后以失败
/// 结束（同 `repo fetch`、`repo pull`）。
fn repo_status(ctx: &Ctx, client: &mut Client, store: &Store, paths: Vec<String>) -> Result<()> {
    client.require(CAP_GIT)?;
    let mut answer = client.call(m::REPO_STATUS, json!({ "repos": paths }))?;
    let items: Vec<StatusItem> = serde_json::from_value(answer["items"].take())?;
    let failed = items.iter().filter(|item| item.head.is_none()).count();
    let result = || match failed {
        0 => Ok(()),
        failed => Err(out::failed(tf!("{failed} 个仓库读取失败", failed))),
    };
    if ctx.json {
        out::json(&json!({ "items": items }))?;
        return result();
    }
    let mut table = Table::new(&[tr("名称"), tr("分支"), tr("改动"), tr("上游"), tr("状态")]);
    for item in &items {
        let name = shown_name(store, &item.repo);
        let Some(head) = &item.head else {
            let error = item.error.clone().unwrap_or_default();
            table.row(vec![
                name,
                String::new(),
                String::new(),
                String::new(),
                error,
            ]);
            continue;
        };
        let branch = match (&head.branch, &head.head) {
            (Some(branch), _) => branch.clone(),
            (None, Some(id)) => tf!("分离于 {id}", id = &id[..id.len().min(7)]),
            (None, None) => tr("无提交").to_string(),
        };
        let upstream = match &head.upstream {
            Some(upstream) => {
                let mut text = upstream.clone();
                if head.ahead > 0 {
                    text.push_str(&format!(" ↑{}", head.ahead));
                }
                if head.behind > 0 {
                    text.push_str(&format!(" ↓{}", head.behind));
                }
                text
            }
            None => String::new(),
        };
        let state = match head.op {
            Some(op) => tf!("{op}未完成", op = op.name()),
            None => String::new(),
        };
        table.row(vec![
            name,
            branch,
            head.changes.to_string(),
            upstream,
            state,
        ]);
    }
    table.print()?;
    result()
}

/// `repo fetch`、`repo pull`：发起操作，等它做完，做完一个说一个。
fn repo_remote(
    ctx: &Ctx,
    client: &mut Client,
    store: &Store,
    paths: Vec<String>,
    method: &str,
    prune: bool,
) -> Result<()> {
    client.require(CAP_GIT)?;
    let mut last: Operation = client.call_as(method, json!({ "repos": paths, "prune": prune }))?;
    let mut said = vec![false; last.items.len()];
    let mut say = |operation: &Operation| {
        if ctx.json || ctx.quiet {
            return;
        }
        for (ix, item) in operation.items.iter().enumerate() {
            if said[ix] || !item.state.finished() {
                continue;
            }
            said[ix] = true;
            // 不用 ✓ 这类符号：控制台代码页里不一定有
            let message = item.message.clone().unwrap_or_default();
            let message = match item.state {
                ItemState::Failed => tf!("失败：{message}", message),
                _ => message,
            };
            outln!("{}  {message}", shown_name(store, &item.target));
        }
    };
    say(&last);
    if !last.done {
        let id = last.id.clone();
        client.stream(m::OPERATION_WAIT, json!({ "id": id }), |chunk| {
            if let Some(value) = chunk.result {
                last = serde_json::from_value(value)?;
                say(&last);
            }
            Ok(true)
        })?;
    }
    if ctx.json {
        out::json(&last)?;
    }
    let failed = (last.items.iter())
        .filter(|item| matches!(item.state, ItemState::Failed | ItemState::Cancelled))
        .count();
    if failed > 0 {
        return Err(out::failed(tf!("{failed} 个仓库未完成", failed)));
    }
    // 全都跳过了（分离 HEAD、没有上游、分叉）：一个都没拉取，不算成功（`-q` 时逐项的原因不显示）
    let skipped = (last.items.iter())
        .filter(|item| item.state == ItemState::Skipped)
        .count();
    if skipped > 0 && skipped == last.items.len() {
        return Err(out::failed(tf!("{skipped} 个仓库未拉取", skipped)));
    }
    Ok(())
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

fn find_project<'a>(store: &'a Store, query: &str) -> Result<&'a Workspace> {
    out::resolve(&store.workspaces, query, trc("对象", "项目"), |one| {
        (&one.id, &one.name)
    })
}

/// 项目里这台主机上的一个目录：照路径（相对的照当前目录算）或者名称找。
fn find_dir(store: &Store, one: &Workspace, query: &str, windows: bool) -> Result<RepoRef> {
    let dirs: Vec<Repo> = (one.folders(windows).iter())
        .map(|dir| Repo {
            path: dir.path.clone(),
            name: repo_name(store, &dir.path),
        })
        .collect();
    let full = absolute(query);
    let found = match dirs.iter().find(|dir| same_path(&dir.path, &full, windows)) {
        Some(found) => found,
        None => out::resolve(&dirs, query, trc("对象", "目录"), |dir| {
            (&dir.path, &dir.name)
        })?,
    };
    Ok(RepoRef::local(found.path.clone()))
}

pub fn project(ctx: &Ctx, cmd: ProjectCmd) -> Result<()> {
    let mut client = Client::connect(true)?;
    let windows = client.windows();
    let store = client.store()?;
    let add = |id: &str, dir: &str| Op::AddToWorkspace {
        id: id.to_string(),
        repo: RepoRef::local(dir),
    };
    match cmd {
        ProjectCmd::List => {
            if ctx.json {
                return out::json(&json!({ "items": store.workspaces }));
            }
            if ctx.quiet {
                return out::ids(store.workspaces.iter().map(|one| one.id.as_str()));
            }
            if store.workspaces.is_empty() {
                errln!("{}", trc("仓库", "暂无项目"));
                return Ok(());
            }
            let mut table = Table::new(&[tr("编号"), tr("名称"), tr("目录"), tr("起始目录")]);
            for one in &store.workspaces {
                table.row(vec![
                    one.id.clone(),
                    one.name.clone(),
                    one.folders(windows).len().to_string(),
                    one.start.clone(),
                ]);
            }
            table.print()
        }
        ProjectCmd::Show {
            project,
            note,
            program,
        } => {
            client.require(CAP_PROJECTS)?;
            let one = find_project(&store, &project)?;
            let ask = folders::Ask {
                id: one.id.clone(),
                program: program.unwrap_or_default(),
                ..folders::Ask::default()
            };
            let brief: folders::Brief = client.call_as(folders::BRIEF, json!(ask))?;
            if note {
                outln!("{}", brief.note);
                return Ok(());
            }
            if ctx.json {
                return out::json(&brief);
            }
            let lines: Vec<String> = brief.folders.iter().map(folder_line).collect();
            out::fields(&[
                (tr("编号"), brief.id.clone()),
                (tr("名称"), brief.name.clone()),
                (tr("目录"), lines.join("\n  ")),
            ])
        }
        ProjectCmd::Add { name, dirs, start } => {
            let id = fr_core::store::new_workspace_id(&store);
            let mut ops = vec![Op::AddWorkspace {
                id: id.clone(),
                name,
            }];
            if let Some(start) = start {
                let dir = existing_dir(&mut client, &start)?;
                ops.push(add(&id, &dir));
                ops.push(Op::StartWorkspace {
                    id: id.clone(),
                    path: Some(dir),
                });
            }
            for dir in &dirs {
                ops.push(add(&id, &existing_dir(&mut client, dir)?));
            }
            client.apply(ops)?;
            created(ctx, &id)
        }
        ProjectCmd::Rename { project, name } => {
            let id = find_project(&store, &project)?.id.clone();
            client.apply(vec![Op::RenameWorkspace { id, name }])?;
            Ok(())
        }
        ProjectCmd::Start { project, dir } => {
            client.require(CAP_PROJECTS)?;
            let one = find_project(&store, &project)?;
            let id = one.id.clone();
            let Some(dir) = optional(&dir) else {
                client.apply(vec![Op::StartWorkspace { id, path: None }])?;
                return Ok(());
            };
            let (path, mut ops) = match find_dir(&store, one, &dir, windows) {
                Ok(found) => (found.path, Vec::new()),
                Err(_) => {
                    let dir = existing_dir(&mut client, &dir)?;
                    (dir.clone(), vec![add(&id, &dir)])
                }
            };
            ops.push(Op::StartWorkspace {
                id,
                path: Some(path),
            });
            client.apply(ops)?;
            Ok(())
        }
        ProjectCmd::Delete { projects } => {
            let picked = (out::targets(projects)?.iter())
                .map(|query| find_project(&store, query))
                .collect::<Result<Vec<_>>>()?;
            let impact: Vec<String> = (picked.iter())
                .map(|one| format!("  {}  {}", one.id, one.name))
                .collect();
            let question = tf!("删除 {n} 个项目？目录和仓库不受影响。", n = picked.len());
            out::confirm(ctx, &impact, &question)?;
            let ops = (picked.iter())
                .map(|one| Op::RemoveWorkspace { id: one.id.clone() })
                .collect();
            client.apply(ops)?;
            Ok(())
        }
        ProjectCmd::AddDir {
            project,
            dirs,
            about,
        } => {
            let one = find_project(&store, &project)?;
            let mut ops = Vec::new();
            for dir in &dirs {
                let path = match find_dir(&store, one, dir, windows) {
                    Ok(found) => found.path,
                    Err(_) => existing_dir(&mut client, dir)?,
                };
                ops.push(add(&one.id, &path));
                if let Some(about) = &about {
                    ops.push(Op::AboutInWorkspace {
                        id: one.id.clone(),
                        repo: RepoRef {
                            about: optional(about).unwrap_or_default(),
                            ..RepoRef::local(path)
                        },
                    });
                }
            }
            client.apply(ops)?;
            Ok(())
        }
        ProjectCmd::RemoveDir { project, dirs } => {
            let one = find_project(&store, &project)?;
            let ops = (dirs.iter())
                .map(|query| {
                    Ok(Op::RemoveFromWorkspace {
                        id: one.id.clone(),
                        repo: find_dir(&store, one, query, windows)?,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            client.apply(ops)?;
            Ok(())
        }
    }
}

/// 一个目录写成一行：路径，后面是要知道的几样。
fn folder_line(one: &folders::Folder) -> String {
    let mut notes = Vec::new();
    if one.start {
        notes.push(tr("起始目录").to_string());
    }
    if one.missing {
        notes.push(tr("目录不存在").to_string());
    }
    if !one.about.is_empty() {
        notes.push(one.about.clone());
    }
    if !one.nested.is_empty() {
        notes.push(tf!("{n} 个子仓库", n = one.nested.len()));
    }
    if one.biggest() > folders::BIG {
        notes.push(tf!("规则文件 {size} KB", size = one.biggest() / 1024));
    }
    match notes.is_empty() {
        true => one.path.clone(),
        false => format!("{}  {}", one.path, notes.join(" · ")),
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

/// `-` 是清空，空白也是。
pub fn optional(value: &str) -> Option<String> {
    match value.trim() {
        "" | "-" => None,
        text => Some(text.to_string()),
    }
}

/// 要存的密码、口令：在终端里问（输入不显示）；`stdin` 或不在终端里时从标准输入读一行。
pub fn read_secret(stdin: bool, prompt: &str) -> Result<String> {
    if !stdin && out::can_ask() {
        return super::tty::secret(prompt);
    }
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line
        .trim_start_matches('\u{feff}')
        .trim_end_matches(['\r', '\n'])
        .to_string())
}

/// 要存的密码：`from` 写了从哪取的是引用，别的同 [`read_secret`]。
pub fn secret_arg(from: SecretFrom, stdin: bool, prompt: &str) -> Result<Value> {
    let (Some(from), Some(name)) = (from.from, from.name) else {
        return Ok(read_secret(stdin, prompt)?.into());
    };
    let one = SecretRef { from, name };
    match SecretRef::of(&one.value()) {
        Some(one) => Ok(one.value()),
        None => Err(out::usage(tf!(
            "密钥来源应写成「插件名/来源」：{from}",
            from = one.from
        ))),
    }
}

/// 照选项改预设。
fn edit_preset(preset: &mut Preset, fields: &PresetFields) -> Result<()> {
    if let Some(program) = &fields.program {
        preset.program = match program.trim() {
            "" | "auto" => String::new(),
            fr_core::task::PROGRAM_NONE => fr_core::task::PROGRAM_NONE.to_string(),
            id => match Program::by_id(id).filter(|program| *program != Program::OTHER) {
                Some(program) => program.id.to_string(),
                None => {
                    let known: Vec<&str> = Program::all()
                        .filter(|program| *program != Program::OTHER)
                        .map(|program| program.id)
                        .collect();
                    return Err(out::usage(tf!(
                        "未知的程序 {id}。可用：{known}、auto、none",
                        id = id,
                        known = known.join(tr("、"))
                    )));
                }
            },
        };
    }
    if let Some(home) = &fields.home {
        preset.home = home.trim().to_string();
    }
    if let Some(name) = &fields.name {
        preset.name = name.clone();
    }
    if let Some(command) = &fields.command {
        preset.command = command.clone();
    }
    if let Some(resume) = &fields.resume {
        preset.resume = resume.clone();
    }
    Ok(())
}

/// `--hosts`。
fn preset_hosts(client: &mut Client, preset: &mut Preset, fields: &PresetFields) -> Result<()> {
    if let Some(text) = &fields.hosts {
        let span = super::pick::span(client, text)?;
        preset.put_span(span, &client.hello.machine);
    }
    Ok(())
}

/// `--runner`；选了运行环境的核对命令拆不拆得开。
fn preset_runner(client: &mut Client, preset: &mut Preset, fields: &PresetFields) -> Result<()> {
    if let Some(text) = &fields.runner {
        let picked = super::pick::runner(client, text, &fields.with)?;
        preset.runner = fr_core::runners::chosen(Some(&picked), None);
    }
    fr_core::preset::check_runner(preset, &client.hello.machine, client.windows())
        .map_err(out::usage)
}

/// 整份换掉的，读和存之间别处改过（同步、桌面端）时报冲突：重新读一遍再做，还不行才报。
fn again(mut run: impl FnMut() -> Result<()>) -> Result<()> {
    use fr_core::protocol::{ApiError, ErrorCode};
    for _ in 0..4 {
        match run() {
            Err(err) if ApiError::code_of(&err) == Some(ErrorCode::Conflict) => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            done => return done,
        }
    }
    run()
}

pub fn preset(ctx: &Ctx, cmd: PresetCmd) -> Result<()> {
    match &cmd {
        // 从标准输入读的只能读一次
        PresetCmd::Delete { presets } if presets.iter().any(|preset| preset == "-") => {
            preset_once(ctx, cmd)
        }
        _ => again(|| preset_once(ctx, cmd.clone())),
    }
}

fn preset_once(ctx: &Ctx, cmd: PresetCmd) -> Result<()> {
    let mut client = Client::connect(true)?;
    let store = client.store()?;
    let mut list = fr_core::preset::resolved(&client.hello.machine, &store);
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
    // 整份换掉：只在主机上还是读到的那一份时存（别处刚改过的不盖掉，报冲突）
    let rev = store.version;
    let save = |client: &mut Client, presets: Option<Vec<Preset>>, default: String| -> Result<()> {
        let op = Op::SetPresets { presets, default };
        client.apply_at(vec![op], rev)?;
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
                Table::new(&[tr("编号"), tr("名称"), tr("命令"), tr("主机"), tr("默认")])
                    .cap(2, 60);
            for preset in &list {
                table.row(vec![
                    preset.id.clone(),
                    preset.name.clone(),
                    preset.command.clone(),
                    on_hosts(&store, &client.hello.machine, preset),
                    match preset.id == default {
                        true => tr("默认运行").into(),
                        false => String::new(),
                    },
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
                (
                    tr("程序"),
                    (preset.program()).map_or(String::new(), |program| program.name.to_string()),
                ),
                (tr("配置目录"), preset.home.clone()),
                (
                    trc("字段", "运行环境"),
                    super::pick::runner_text(&mut client, preset.runner.as_ref()),
                ),
                (
                    tr("继续上次对话"),
                    (preset.resume_command(&client.hello.machine)).unwrap_or_default(),
                ),
                (tr("内置"), out::yes_no(preset.builtin())),
                (tr("主机"), on_hosts(&store, &client.hello.machine, preset)),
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
                    span: Default::default(),
                    places: Vec::new(),
                    menu_only: false,
                    lack: None,
                    background: false,
                    program: String::new(),
                    home: String::new(),
                    runner: None,
                },
            };
            edit_preset(&mut preset, &fields)?;
            if preset.name.trim().is_empty() || preset.command.trim().is_empty() {
                return Err(out::usage(tr("请指定 --name 和 --command")));
            }
            preset_hosts(&mut client, &mut preset, &fields)?;
            preset_runner(&mut client, &mut preset, &fields)?;
            fr_core::preset::check(&preset).map_err(out::usage)?;
            // 没给图标的用程序的（和桌面端「添加预设」一样）
            if preset.icon.is_empty()
                && let Some(logo) = preset.program().and_then(|program| program.spec().logo)
            {
                preset.icon = logo.to_string();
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
            // 内置预设的内容照程序表：只能改用在哪几台
            if list[at].builtin() && fields.edits() {
                return Err(out::usage(tr(
                    "内置预设无法修改，仅可用 --hosts 设置在哪些主机上使用。",
                )));
            }
            if let Some(path) = &fields.from {
                let mut read: Preset = read_json(path)?;
                read.id = list[at].id.clone();
                list[at] = read;
            }
            edit_preset(&mut list[at], &fields)?;
            preset_hosts(&mut client, &mut list[at], &fields)?;
            preset_runner(&mut client, &mut list[at], &fields)?;
            // 和新建、桌面端一样：名称、命令空着的不存，原来的留着
            fr_core::preset::check(&list[at]).map_err(out::usage)?;
            save(&mut client, Some(list), default)
        }
        PresetCmd::Delete { presets } => {
            let picked = (out::targets(presets)?.iter())
                .map(|query| find(&list, query).map(|at| list[at].clone()))
                .collect::<Result<Vec<_>>>()?;
            if let Some(builtin) = picked.iter().find(|preset| preset.builtin()) {
                return Err(out::usage(tf!(
                    "内置预设 {name} 无法删除。不再使用请运行 kuai preset set {id} --hosts none",
                    name = builtin.name.as_str(),
                    id = builtin.id.as_str()
                )));
            }
            let impact: Vec<String> = (picked.iter())
                .map(|preset| format!("  {}  {}", preset.id, preset.name))
                .collect();
            out::confirm(ctx, &impact, &tf!("删除 {n} 个预设？", n = picked.len()))?;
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
                // 预设没改过的照旧不存（用内置的）；改过的存读到的那一份（内置预设补上的 ACP 命令带着）
                Some(id) => save(&mut client, store.presets.is_some().then_some(list), id),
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

/// `kuai tray`：在不在 Windows 的通知区显示图标（存在状态文件里，和「常驻进程」页的是同一项）。
pub fn tray(ctx: &Ctx, cmd: TrayCmd) -> Result<()> {
    let mut client = Client::connect(true)?;
    client.require(fr_core::protocol::CAP_TRAY)?;
    if !client.windows() {
        bail!("{}", tr("仅 Windows 主机可用"));
    }
    match cmd {
        TrayCmd::Status => {}
        TrayCmd::Enable => drop(client.apply(vec![Op::SetTray { on: true }])?),
        TrayCmd::Disable => drop(client.apply(vec![Op::SetTray { on: false }])?),
    }
    let on = !client.store()?.tray_off;
    match (ctx.json, ctx.quiet) {
        (true, _) => out::json(&json!({ "on": on })),
        (_, true) => Ok(()),
        _ => {
            outln!(
                "{}",
                match on {
                    true => tr("通知区图标：显示"),
                    false => tr("通知区图标：不显示"),
                }
            );
            Ok(())
        }
    }
}

/// `kuai awake`：AI 工作时阻止此主机睡眠（存在状态文件里，和桌面端「常驻进程」页的是同一项）。
pub fn awake(ctx: &Ctx, cmd: AwakeCmd) -> Result<()> {
    let mut client = Client::connect(true)?;
    client.require(fr_core::protocol::CAP_AWAKE)?;
    match cmd {
        AwakeCmd::Status => {}
        AwakeCmd::Enable => drop(client.apply(vec![Op::SetAwake { on: true }])?),
        AwakeCmd::Disable => drop(client.apply(vec![Op::SetAwake { on: false }])?),
    }
    let status: fr_core::protocol::DaemonStatus =
        client.call_as(fr_core::protocol::method::DAEMON_STATUS, json!({}))?;
    let awake = status.awake.unwrap_or_default();
    if ctx.json {
        return out::json(&awake);
    }
    if ctx.quiet {
        return Ok(());
    }
    let line = match (awake.on, awake.error.is_empty(), awake.held, awake.working) {
        (false, ..) => tr("AI 工作时阻止系统睡眠：已关闭").to_string(),
        (true, false, ..) => tf!(
            "AI 工作时阻止系统睡眠：已开启 · 无法阻止睡眠：{err}",
            err = awake.why()
        ),
        (true, true, true, 0) => tr("AI 工作时阻止系统睡眠：已开启 · 稍后允许睡眠").to_string(),
        (true, true, true, n) => tf!(
            "AI 工作时阻止系统睡眠：已开启 · 已阻止睡眠 · {n} 个会话正在工作",
            n
        ),
        (true, true, false, _) => tr("AI 工作时阻止系统睡眠：已开启 · 无会话正在工作").to_string(),
    };
    outln!("{line}");
    Ok(())
}

/// `kuai sleep`：休眠闲置的 AI 会话（和桌面端「常驻进程」页的是同一项）。
pub fn sleep(ctx: &Ctx, cmd: SleepCmd) -> Result<()> {
    let mut client = Client::connect(true)?;
    client.require(fr_core::protocol::CAP_SLEEP)?;
    let set = |on: bool, after: u32| vec![Op::SetSleep { on, after }];
    let store = match cmd {
        SleepCmd::Status => client.store()?,
        SleepCmd::Enable { after } => client.apply(set(true, after.unwrap_or(0)))?,
        SleepCmd::Disable => client.apply(set(false, 0))?,
    };
    let (on, after) = (!store.sleep_off, store.sleep_minutes());
    if ctx.json {
        return out::json(&json!({ "on": on, "after": after }));
    }
    if ctx.quiet {
        return Ok(());
    }
    let line = match on {
        true => tf!(
            "休眠闲置的 AI 会话：已开启 · 闲置 {span}",
            span = fr_core::store::sleep_text(after)
        ),
        false => tr("休眠闲置的 AI 会话：已关闭").to_string(),
    };
    outln!("{line}");
    Ok(())
}

/// `kuai web`：网页访问（内置的网关，见 `crate::web`）。没有桌面端的主机用它开、关、出登录码。
pub fn web(ctx: &Ctx, cmd: WebCmd) -> Result<()> {
    use fr_core::protocol::method as m;
    use fr_core::web::{Code, Set, Status};
    let mut client = Client::connect(true)?;
    client.require(fr_core::protocol::CAP_WEB)?;
    let mut enabled_now = false;
    let status: Status = match cmd {
        WebCmd::Status => client.call_as(m::WEB_GET, json!({}))?,
        WebCmd::Enable { port, origin } => {
            enabled_now = true;
            let set = Set {
                enabled: Some(true),
                port,
                origin,
            };
            client.call_as(m::WEB_SET, serde_json::to_value(set)?)?
        }
        WebCmd::Disable => {
            let set = Set {
                enabled: Some(false),
                ..Default::default()
            };
            client.call_as(m::WEB_SET, serde_json::to_value(set)?)?
        }
        WebCmd::Login => {
            let code: Code = client.call_as(m::WEB_CODE, json!({}))?;
            if ctx.json {
                let mut value = serde_json::to_value(&code)?;
                out::times(&mut value, &["expires"], &[]);
                return out::json(&value);
            }
            if ctx.quiet {
                outln!("{}", code.code);
                return Ok(());
            }
            outln!("{}", code.code);
            if !code.url.is_empty() {
                outln!("{}", code.url);
            }
            outln!("{}", tr("10 分钟内有效 · 仅可使用一次"));
            return Ok(());
        }
        WebCmd::Revoke { browser } => {
            let status: Status = client.call_as(m::WEB_GET, json!({}))?;
            let by_id = status.browsers.iter().find(|have| have.id == browser);
            let named: Vec<_> = (status.browsers.iter())
                .filter(|have| have.name == browser)
                .collect();
            let id = match (by_id, named.as_slice()) {
                (Some(found), _) => found.id.clone(),
                (None, [found]) => found.id.clone(),
                (None, []) => bail!(tf!("未找到浏览器 {name}", name = browser)),
                (None, _) => bail!(tf!(
                    "有 {n} 个浏览器名为 {name}，请使用编号",
                    n = named.len(),
                    name = browser
                )),
            };
            client.call(m::WEB_REVOKE, json!({ "id": id }))?;
            client.call_as(m::WEB_GET, json!({}))?
        }
    };
    if ctx.json {
        let mut value = serde_json::to_value(&status)?;
        if let Some(browsers) = value["browsers"].as_array_mut() {
            for browser in browsers {
                out::times(browser, &["created", "seen", "expires"], &[]);
            }
        }
        return out::json(&value);
    }
    if ctx.quiet {
        return Ok(());
    }
    let line = match (status.enabled, status.listening, &status.error) {
        (false, ..) => tr("网页访问：未开启").to_string(),
        (true, Some(port), _) => tf!("网页访问：已开启 · http://127.0.0.1:{port}", port = port),
        (true, None, Some(error)) => tf!("网页访问：已开启 · {error}", error = error.as_str()),
        (true, None, None) => tr("网页访问：已开启 · 未在监听").to_string(),
    };
    outln!("{line}");
    if !status.enabled {
        return Ok(());
    }
    if !status.bundled {
        outln!("{}", tr("此版本未包含网页"));
    }
    outln!("{}", tf!("账号：{user}", user = status.user.as_str()));
    if !status.origin.is_empty() {
        outln!(
            "{}",
            tf!("外部地址：{origin}", origin = status.origin.as_str())
        );
    }
    outln!(
        "{}",
        tf!("开机时启动：{on}", on = out::yes_no(status.autostart))
    );
    if enabled_now && let Some(port) = status.listening {
        outln!(
            "{}",
            tf!(
                "从其他电脑访问：ssh -N -L {port}:127.0.0.1:{port} {user}@<主机地址>",
                port = port,
                user = status.user.as_str()
            )
        );
    }
    if status.browsers.is_empty() {
        return Ok(());
    }
    let now = out::now();
    let mut table = Table::new(&[tr("编号"), tr("名称"), tr("最近使用"), tr("有效期至")]);
    for browser in &status.browsers {
        let seen = match browser.online {
            true => tr("已连接").to_string(),
            false => out::ago(now.saturating_sub(browser.seen)),
        };
        table.row(vec![
            browser.id.clone(),
            // 认不出是什么浏览器的（脚本、少见的浏览器）没有默认名称
            match browser.name.is_empty() {
                true => tr("未知浏览器").to_string(),
                false => browser.name.clone(),
            },
            seen,
            out::local(browser.expires),
        ]);
    }
    table.print()
}

/// `kuai proxy`：看、设、清此主机的代理（存在状态文件里，和桌面端「常驻进程」页的是同一项）。
pub fn proxy(ctx: &Ctx, cmd: ProxyCmd) -> Result<()> {
    let mut client = Client::connect(true)?;
    let store = match cmd {
        ProxyCmd::Status => client.store()?,
        ProxyCmd::Set { address } => client.apply(vec![Op::SetProxy { proxy: address }])?,
        ProxyCmd::Clear => client.apply(vec![Op::SetProxy {
            proxy: String::new(),
        }])?,
    };
    let proxy = store.proxy();
    let state = match &proxy {
        None => None,
        Some(proxy) => {
            let status: fr_core::protocol::DaemonStatus =
                client.call_as(fr_core::protocol::method::DAEMON_STATUS, json!({}))?;
            current_state(proxy, status.proxy)
        }
    };
    if ctx.json {
        return out::json(&json!({
            "proxy": fr_core::proxy::shown(&store.proxy),
            "ready": state.as_ref().map(|state| state.ready),
            "waiting": state.as_ref().map_or(0, |state| state.waiting),
        }));
    }
    if ctx.quiet {
        return Ok(());
    }
    let line = match (proxy, state) {
        (None, _) => tr("代理：未设置").to_string(),
        (Some(proxy), Some(state)) if !state.ready => tf!(
            "代理：{url} · 无法连接 · {n} 个等待中",
            url = proxy.shown().as_str(),
            n = state.waiting.to_string()
        ),
        (Some(proxy), Some(_)) => tf!("代理：{url} · 已就绪", url = proxy.shown().as_str()),
        (Some(proxy), None) => tf!("代理：{url} · 尚未检查", url = proxy.shown().as_str()),
    };
    outln!("{line}");
    Ok(())
}

/// 常驻进程报的代理状态里，是现在这个代理的才算（刚改了设置时报的还是原来那个的）；没有就是还没
/// 检查过。
fn current_state(
    proxy: &fr_core::proxy::Proxy,
    state: Option<fr_core::proxy::State>,
) -> Option<fr_core::proxy::State> {
    state.filter(|state| state.url == proxy.url)
}

/// 名单里的主机；没有自己加的叫这个名字，再找插件列出来的。
pub(super) fn find_server<'a>(store: &'a Store, query: &str) -> Result<&'a Server> {
    let all: Vec<&Server> = store.every_server().collect();
    let (own, _) = all.split_at(store.servers.len());
    let named =
        |server: &&Server| server.id == query || server.name.to_lowercase() == query.to_lowercase();
    let listed = store.found_by(query).is_some() || !own.iter().any(named);
    let pool = if listed { &all[..] } else { own };
    out::resolve(pool, query, trc("对象", "主机"), |server| {
        (server.id.as_str(), server.name.as_str())
    })
    .copied()
}

/// 照 `--reach`、`--with` 改接入方式：换了一种的从头填，没换的只改给的几项。
fn edit_reach(client: &Client, server: &mut Server, fields: &ServerSettings) -> Result<()> {
    if let Some(reach) = &fields.reach {
        let Some(kind) = optional(reach) else {
            server.reach = None;
            return Ok(());
        };
        let (plugin, id) = kind
            .split_once('/')
            .ok_or_else(|| out::usage(tr("接入方式应写成「插件名/方式」")))?;
        if server.reach.as_ref().is_none_or(|old| old.kind() != kind) {
            server.reach = Some(Reach {
                plugin: plugin.into(),
                id: id.into(),
                ..Reach::default()
            });
        }
    }
    let Some(reach) = &mut server.reach else {
        return match fields.with.is_empty() {
            true => Ok(()),
            false => Err(out::usage(tr("请用 --reach 指定接入方式"))),
        };
    };
    if fields.reach.is_none() && fields.with.is_empty() {
        return Ok(());
    }
    let wanted = reach.kind();
    let kinds = fr_core::offers::of(&client.hello.machine, "reach");
    let kind = (kinds.iter().find(|kind| kind.key() == wanted))
        .ok_or_else(|| out::not_found(tr("接入方式"), &wanted))?;
    (reach.values).extend(super::notify::parse(&kind.fields, &fields.with)?);
    reach.values = fr_core::form::given(&kind.fields, &reach.values);
    fr_core::form::check(&kind.fields, &reach.values).map_err(out::usage)
}

/// 照选项改主机的设置；跳板机在名单里找。
fn edit_server(store: &Store, server: &mut Server, fields: &ServerSettings) -> Result<()> {
    let link = &fields.server;
    if let Some(jump) = &link.jump {
        server.jump = match optional(jump) {
            None => None,
            Some(query) => {
                let jump = find_server(store, &query)?;
                if jump.reach.is_some() {
                    return Err(out::usage(tf!(
                        "主机 {name} 不经 SSH 连接，不能用作跳板机",
                        name = jump.name
                    )));
                }
                Some(jump.id.clone())
            }
        };
    }
    if let Some(file) = &link.identity_file {
        server.identity_file = optional(file);
    }
    server.forward_agent = toggle(link.forward_agent, server.forward_agent);
    server.password_auth = toggle(link.password_auth, server.password_auth);
    if let Some(dir) = &fields.start_dir {
        server.start_dir = optional(dir);
    }
    // 存的是反过来的两项
    server.manual_connect = !toggle(fields.auto_connect, !server.manual_connect);
    server.disabled = !toggle(fields.enabled, !server.disabled);
    Ok(())
}

/// 存着的密码、口令的情况写给人看。
fn secret_text(status: SecretStatus) -> &'static str {
    match status {
        SecretStatus::Usable => trc("密码", "已保存"),
        SecretStatus::Stale => tr("已保存，与当前登录设置不符，连接时不使用"),
        SecretStatus::Absent => trc("密码", "未保存"),
        SecretStatus::Unknown => tr("无法读取"),
    }
}

/// 主机上的 git 写给人看：版本号，太旧、没有的说明。
fn git_text(raw: Option<&str>) -> String {
    let version = raw.and_then(fr_core::git::parse_version);
    let (min_major, min_minor, _) = fr_core::git::MIN_VERSION;
    match (version, fr_core::git::too_old(version)) {
        (None, _) => tr("主机上未找到 git").into(),
        (Some(_), Some(old)) => format!(
            "{}（{}）",
            tf!("{old}，版本过低", old),
            tf!("最低要求 {v}", v = format!("{min_major}.{min_minor}"))
        ),
        (Some((major, minor, patch)), None) => format!("{major}.{minor}.{patch}"),
    }
}

pub fn host(ctx: &Ctx, cmd: HostCmd) -> Result<()> {
    match &cmd {
        HostCmd::Set { .. } => again(|| host_once(ctx, cmd.clone())),
        _ => host_once(ctx, cmd),
    }
}

fn host_once(ctx: &Ctx, cmd: HostCmd) -> Result<()> {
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
    let state = |server: &Server| match server.disabled {
        true => tr("已停用"),
        false => tr("已启用"),
    };
    match cmd {
        HostCmd::List => {
            if ctx.json {
                // 插件列出来的写明来源
                let items = (store.every_server())
                    .map(|server| {
                        let mut item = serde_json::to_value(server)?;
                        if let Some(one) = store.found_by(&server.id) {
                            item["source"] = json!(one.id);
                        }
                        Ok(item)
                    })
                    .collect::<Result<Vec<_>>>()?;
                return out::json(&json!({ "items": items }));
            }
            if ctx.quiet {
                return out::ids(store.every_server().map(|server| server.id.as_str()));
            }
            if store.every_server().next().is_none() {
                errln!("{}", tr("暂无主机"));
                return Ok(());
            }
            let mut table =
                Table::new(&[tr("编号"), tr("名称"), tr("目标"), tr("跳板机"), tr("状态")]);
            for server in store.every_server() {
                let state = match store.found_by(&server.id) {
                    Some(one) => tf!("来自「{name}」", name = one.shown()),
                    None => state(server).to_string(),
                };
                table.row(vec![
                    server.id.clone(),
                    server.name.clone(),
                    roll::target(&store, server),
                    name_of(&server.jump),
                    state,
                ]);
            }
            table.print()
        }
        HostCmd::Code { code } => {
            let store = match code.as_deref() {
                None => store,
                Some(code) => {
                    let code = if code == "-" { "" } else { code }.to_string();
                    client.apply(vec![Op::SetCode { code }])?
                }
            };
            let code = store.codes.first().map_or("", String::as_str);
            match ctx.json {
                true => out::json(&json!({ "codes": store.codes })),
                false => {
                    outln!("{code}");
                    Ok(())
                }
            }
        }
        HostCmd::Invite { address } => roll::invite(ctx, &mut client, address),
        HostCmd::Join { code, from } => roll::join(ctx, &mut client, code, from),
        HostCmd::Allow { host, code } => {
            roll::pass(ctx, &mut client, find_server(&store, &host)?, true, code)
        }
        HostCmd::Deny { host } => {
            roll::pass(ctx, &mut client, find_server(&store, &host)?, false, None)
        }
        HostCmd::Ask { cancel } => roll::ask(ctx, &mut client, cancel),
        HostCmd::Leave => roll::leave(ctx, &mut client),
        HostCmd::Succeed { host, from } => {
            let new = match host.as_str() {
                "-" => store.own.as_ref(),
                host => Some(find_server(&store, host)?),
            };
            let new = new.ok_or_else(|| out::usage(tr("该主机不在名单中")))?;
            roll::succeed(ctx, &mut client, new, find_server(&store, &from)?)
        }
        HostCmd::Renew => roll::renew(ctx, &mut client),
        HostCmd::Show { host } => {
            let server = find_server(&store, &host)?;
            let code = server.codes.first().cloned().unwrap_or_default();
            if let Some(reach) = &server.reach {
                let source = store.found_by(&server.id);
                if ctx.json {
                    let mut value = serde_json::to_value(server)?;
                    if let Some(one) = source {
                        value["source"] = json!(one.id);
                    }
                    return out::json(&value);
                }
                let state = match source {
                    Some(one) => tf!("来自「{name}」", name = one.shown()),
                    None => state(server).to_string(),
                };
                let mut rows = vec![
                    (tr("编号"), server.id.clone()),
                    (tr("名称"), server.name.clone()),
                    (tr("主机编号"), code),
                    (tr("接入方式"), reach.kind()),
                ];
                let start = server.start_dir.clone().unwrap_or_default();
                rows.push((tr("目标"), reach.shown()));
                rows.push((tr("初始目录"), start));
                rows.push((tr("启动时自动连接"), out::yes_no(!server.manual_connect)));
                rows.push((tr("状态"), state));
                return out::fields(&rows);
            }
            let secret: HostSecret =
                client.call_as(m::HOST_SECRET_STATUS, json!({ "host": server.id }))?;
            let access = roll::access(&mut client, &store, &server.id);
            if ctx.json {
                let mut value = serde_json::to_value(server)?;
                if let Some(on) = access {
                    value["access"] = json!(on);
                }
                value["secret"] = json!(secret.status);
                if let Some(from) = &secret.from {
                    value["secret_from"] = json!(from);
                }
                return out::json(&value);
            }
            // 用密钥登录的多半没有口令：没存就不提
            let (secret_name, secret_shown) = match server.password_auth {
                true => (tr("密码"), true),
                false => (tr("私钥口令"), secret.status != SecretStatus::Absent),
            };
            let secret = match (&secret.from, secret_shown) {
                (Some(from), _) if secret.status == SecretStatus::Usable => form::from_text(from),
                (_, true) => secret_text(secret.status).to_string(),
                (_, false) => String::new(),
            };
            out::fields(&[
                (tr("编号"), server.id.clone()),
                (tr("名称"), server.name.clone()),
                (tr("主机编号"), code),
                (tr("目标"), roll::target(&store, server)),
                (tr("跳板机"), name_of(&server.jump)),
                (
                    tr("私钥文件"),
                    server.identity_file.clone().unwrap_or_default(),
                ),
                (tr("转发 ssh-agent"), out::yes_no(server.forward_agent)),
                (tr("用密码登录"), out::yes_no(server.password_auth)),
                (secret_name, secret),
                (tr("初始目录"), server.start_dir.clone().unwrap_or_default()),
                (tr("启动时自动连接"), out::yes_no(!server.manual_connect)),
                (
                    tr("可连接其他主机"),
                    access.map(out::yes_no).unwrap_or_default(),
                ),
                (tr("状态"), state(server).into()),
            ])
        }
        HostCmd::Add {
            name,
            destination,
            fields,
        } => {
            let mut server: Server = match &fields.from {
                Some(path) => read_json(path)?,
                None => Server::default(),
            };
            if let Some(name) = name {
                server.name = name;
            }
            if let Some(destination) = destination {
                server.destination = Target::parse(&destination).compose();
            }
            edit_server(&store, &mut server, &fields)?;
            edit_reach(&client, &mut server, &fields)?;
            let nowhere = server.reach.is_none() && server.destination.trim().is_empty();
            if server.name.trim().is_empty() || nowhere {
                return Err(out::usage(tr("请指定名称和目标")));
            }
            // 编号由发起的一端起（和桌面端一样：`s` 加毫秒数）；它是哪台电脑等连上了由常驻进程记
            if server.id.trim().is_empty() || store.server(server.id.trim()).is_some() {
                let taken = |id: &str| store.server(id).is_some();
                server.id = fr_core::ssh_import::new_ids(&store, 's', 1, taken).remove(0);
            }
            server.machine = None;
            let id = server.id.trim().to_string();
            client.apply(vec![Op::AddServer { server }])?;
            created(ctx, &id)
        }
        HostCmd::Set {
            host,
            name,
            destination,
            fields,
        } => {
            let mut server = find_server(&store, &host)?.clone();
            if let Some(path) = &fields.from {
                let mut read: Server = read_json(path)?;
                read.id = server.id.clone();
                server = read;
            }
            if let Some(name) = name {
                server.name = name;
            }
            if let Some(destination) = destination {
                server.destination = Target::parse(&destination).compose();
                // 给了地址就是经 SSH
                server.reach = None;
            }
            edit_server(&store, &mut server, &fields)?;
            edit_reach(&client, &mut server, &fields)?;
            // 整条换掉：只在主机上还是读到的那一份时存
            client.apply_at(vec![Op::SetServer { server }], store.version)?;
            Ok(())
        }
        HostCmd::Delete { hosts } => {
            let picked = (out::targets(hosts)?.iter())
                .map(|query| find_server(&store, query))
                .collect::<Result<Vec<_>>>()?;
            let gone = |id: &str| picked.iter().any(|server| server.id == id);
            let mut impact: Vec<String> = (picked.iter())
                .map(|server| {
                    let target = server.shown_target();
                    format!("  {}  {}  {target}", server.id, server.name)
                })
                .collect();
            let users: Vec<&str> = (store.servers.iter())
                .filter(|server| !gone(&server.id) && server.jump.as_deref().is_some_and(gone))
                .map(|server| server.name.as_str())
                .collect();
            if !users.is_empty() {
                impact.push(tf!(
                    "{names} 经上述主机连接，移除后改为直接连接。",
                    names = users.join(tr("、"))
                ));
            }
            let repos = (store.workspaces.iter())
                .flat_map(|ws| &ws.repos)
                .filter(|repo| repo.server.as_deref().is_some_and(gone))
                .count();
            if repos > 0 {
                impact.push(tf!("{n} 个仓库将从项目移除。", n = repos));
            }
            let question = tf!(
                "移除 {n} 台主机？将从所有主机的名单中移除，并撤销它们登录其他主机的权限。会话和文件不受影响。",
                n = picked.len()
            );
            out::confirm(ctx, &impact, &question)?;
            let ops = (picked.iter())
                .map(|server| Op::RemoveServer {
                    id: server.id.clone(),
                })
                .collect();
            client.apply(ops)?;
            Ok(())
        }
        HostCmd::Test { host } => {
            let server = find_server(&store, &host)?;
            let tested: HostTested = client.call_as(m::HOST_TEST, json!({ "server": server }))?;
            if ctx.json {
                out::json(&tested)?;
            } else if !ctx.quiet {
                let kuaid = match tested.kuaid {
                    Some(true) => tr("已安装"),
                    Some(false) => tr("尚未安装，连接时自动安装"),
                    None => "",
                };
                out::fields(&[
                    (tr("系统"), format!("{}（{}）", tested.os, tested.arch)),
                    ("kuaid", kuaid.into()),
                    ("git", git_text(tested.git.as_deref())),
                ])?;
            }
            // 登录上了，但装不了 kuaid：连接会失败
            if !tested.supported {
                bail!(
                    "{}",
                    tf!("不支持 {os}，仅支持 Linux 和 Windows 主机", os = tested.os)
                );
            }
            if !tested.arch_supported && tested.kuaid != Some(true) {
                bail!(
                    "{}",
                    tf!(
                        "本机缺少 {system}（{arch}）版 kuaid。请先用 Kuai 连接该主机。",
                        system = tested.os,
                        arch = tested.arch
                    )
                );
            }
            Ok(())
        }
        HostCmd::Forward { host, port, listen } => {
            // `A>B`：A 名下的 B，B 在 A 的名单里找
            let (key, _) = client.locate(&host)?;
            let ask = HostForward {
                host: key,
                port,
                listen,
                // 点名要的端口用不了就算失败，不悄悄换一个
                strict: listen.is_some(),
                ..HostForward::default()
            };
            // 一直开到这个命令被结束（Ctrl+C）：连接一断，常驻进程就停掉这条转发
            client.stream(m::HOST_FORWARD, serde_json::to_value(&ask)?, |chunk| {
                // 途中的进度不管，只等开起来的那一块
                let port = (chunk.result)
                    .and_then(|result| serde_json::from_value::<HostEvent>(result).ok())
                    .and_then(|event| event.port);
                let Some(port) = port else {
                    return Ok(true);
                };
                // 监听在办事的那台主机上：经 `--host` 的不是这台，写明是哪台
                let on = client::target();
                match (ctx.json, ctx.quiet, on) {
                    (true, ..) => out::json_line(&json!({ "port": port, "host": on }))?,
                    (_, true, _) => out::ids([port.to_string().as_str()])?,
                    (_, _, Some(on)) => outln!(
                        "{}",
                        tf!(
                            "已转发至主机 {host} 上的 127.0.0.1:{port}，按 Ctrl+C 停止",
                            host = on,
                            port = port
                        )
                    ),
                    _ => outln!(
                        "{}",
                        tf!("已转发至 127.0.0.1:{port}，按 Ctrl+C 停止", port = port)
                    ),
                }
                Ok(true)
            })
        }
        HostCmd::Secret(HostSecretCmd::Set { host, stdin, from }) => {
            let server = find_server(&store, &host)?;
            let prompt = match server.password_auth {
                true => tf!("{host} 的密码：", host = server.name),
                false => tf!("{host} 的私钥口令：", host = server.name),
            };
            let secret = secret_arg(from, stdin, &prompt)?;
            if secret == "" {
                return Err(out::usage(tr("请提供密码或口令")));
            }
            // 带上提示时那种登录：输入的这会儿别处改了地址、登录方式，常驻进程不存
            let kind = match server.password_auth {
                true => "password",
                false => "passphrase",
            };
            let params = json!({
                "host": server.id,
                "secret": secret,
                "kind": kind,
                "binding": fr_core::secrets::binding_of(server),
            });
            client.call(m::HOST_SECRET_SET, params)?;
            Ok(())
        }
        HostCmd::Secret(HostSecretCmd::Delete { hosts }) => {
            let picked = (out::targets(hosts)?.iter())
                .map(|query| find_server(&store, query))
                .collect::<Result<Vec<_>>>()?;
            let impact: Vec<String> = (picked.iter())
                .map(|server| format!("  {}  {}", server.id, server.name))
                .collect();
            let question = tf!("删除 {n} 台主机保存的密码？", n = picked.len());
            out::confirm(ctx, &impact, &question)?;
            for server in picked {
                client.call(m::HOST_SECRET_DELETE, json!({ "host": server.id }))?;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::protocol::{ApiError, ErrorCode};

    #[test]
    fn 代理状态_只认现在这个地址的_没有算没检查() {
        let proxy = fr_core::proxy::Proxy::parse("http://127.0.0.1:7890").unwrap();
        let state = |url: &str, ready: bool| fr_core::proxy::State {
            url: url.into(),
            ready,
            waiting: 0,
        };
        let now = current_state(&proxy, Some(state(&proxy.url, true)));
        assert!(now.is_some_and(|state| state.ready));
        // 改设置之前那个代理的
        assert!(current_state(&proxy, Some(state("http://127.0.0.1:1080", true))).is_none());
        assert!(current_state(&proxy, None).is_none());
    }

    #[test]
    fn 存的时候别处正好改过_重新来过_一直这样才报() {
        let conflict = || Err(ApiError::new(ErrorCode::Conflict, "改过了").into());
        let mut left = 2;
        again(|| match left {
            0 => Ok(()),
            _ => {
                left -= 1;
                conflict()
            }
        })
        .unwrap();
        let mut runs = 0;
        let err = again(|| {
            runs += 1;
            conflict()
        });
        assert_eq!(
            ApiError::code_of(&err.unwrap_err()),
            Some(ErrorCode::Conflict)
        );
        assert_eq!(runs, 5);
        // 别的错不重来
        let mut runs = 0;
        let other = again(|| {
            runs += 1;
            bail!("名称重复")
        });
        assert!(other.is_err() && runs == 1);
    }

    #[test]
    fn 选项里的仓库照路径或名称找() {
        let mut store = Store {
            repos: ["C:/work/app", "C:/work/lib", "D:/x/lib", "E:/y/core"]
                .map(String::from)
                .to_vec(),
            ..Default::default()
        };
        store.names.insert("E:/y/core".into(), "核心".into());
        let on_disk = |full: &str| Ok(std::path::Path::new(full).is_dir());
        let find = |query: &str| repo_path(&store, query, true, on_disk);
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
