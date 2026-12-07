//! 会话：`session`（终端、SSH、对话都在这里，同一个动作按会话的种类做）、`archive`，和
//! `ssh connect`（开出来的也是会话）。

use std::collections::HashMap;
use std::io::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result};
use fr_core::agent::{self, Body, Event as ChatEvent, Status};
use fr_core::events::{Event, Items, Subscribe, Topic};
use fr_core::i18n::{tr, trc};
use fr_core::protocol::{
    ArchiveReason, Archived, SessionKind, SessionStart, TermExit, TermInfo, TermLaunch, TermOpened,
    method as m,
};
use fr_core::task::{Launch, PromptVia};
use fr_core::tf;
use serde_json::{Value, json};

use super::args::{
    ArchiveCmd, AreaArg, KindArg, SessionCmd, SessionList, SessionNew, SessionTarget,
};
use super::client::{Chunk, Client};
use super::out::{self, Ctx, Table};

// ---------- session ----------

pub fn session(ctx: &Ctx, cmd: SessionCmd) -> Result<()> {
    match cmd {
        SessionCmd::List(args) => list(ctx, args),
        SessionCmd::Show(target) => {
            let mut client = Client::connect(true)?;
            let info = find(&mut client, &target)?;
            show(ctx, &client, &info)
        }
        SessionCmd::New(args) => match args.chat.clone() {
            Some(program) => chat_new(ctx, args, &program),
            None => term_new(ctx, args),
        },
        SessionCmd::Capture {
            target,
            area,
            tail,
            ansi,
            join_wrapped,
        } => {
            let mut client = Client::connect(true)?;
            let info = find(&mut client, &target)?;
            let options = [
                ("--area", area.is_some()),
                ("--ansi", ansi),
                ("--join-wrapped", join_wrapped),
            ];
            for_terminal(&info, &options)?;
            match info.kind {
                SessionKind::Chat => chat_history(ctx, &mut client, &info.term, tail.unwrap_or(50)),
                _ => {
                    let area = area.unwrap_or(AreaArg::Screen);
                    capture(ctx, &mut client, &info.term, area, tail, ansi, join_wrapped)
                }
            }
        }
        SessionCmd::Send {
            mut target,
            text,
            stdin,
            no_paste,
            enter,
            wait,
        } => {
            let mut rest: Vec<String> = text.into_iter().collect();
            shift_current(&mut target, &mut rest);
            let text = match (stdin, rest.len()) {
                (true, 0) => out::stdin_text()?,
                (false, 1) => rest.remove(0),
                (false, 0) if enter => String::new(),
                _ => return Err(out::usage(tr("请指定要输入的文字，或使用 --stdin"))),
            };
            let mut client = Client::connect(true)?;
            let info = find(&mut client, &target)?;
            for_terminal(&info, &[("--no-paste", no_paste), ("--enter", enter)])?;
            for_chat(&info, &[("--wait", wait)])?;
            if info.kind == SessionKind::Chat {
                let send = agent::Send {
                    id: info.term.clone(),
                    text,
                    ..agent::Send::default()
                };
                if !wait {
                    client.call(m::CHAT_SEND, json!(send))?;
                    return Ok(());
                }
                return chat_follow(ctx, &mut client, &info.term, Some(send));
            }
            let params =
                json!({ "term": info.term, "text": text, "paste": !no_paste, "enter": enter });
            client.call(m::TERM_SEND, params)?;
            Ok(())
        }
        SessionCmd::Keys {
            mut target,
            mut keys,
        } => {
            shift_current(&mut target, &mut keys);
            if keys.is_empty() {
                return Err(out::usage(tr("请指定键名")));
            }
            let mut client = Client::connect(true)?;
            let info = find(&mut client, &target)?;
            if info.kind == SessionKind::Chat {
                return Err(out::usage(tr("对话会话不支持按键")));
            }
            client.call(m::TERM_KEYS, json!({ "term": info.term, "keys": keys }))?;
            Ok(())
        }
        SessionCmd::Attach {
            target,
            read_only,
            detach_key,
        } => {
            let mut client = Client::connect(true)?;
            let info = find(&mut client, &target)?;
            for_terminal(&info, &[("--detach-key", detach_key.is_some())])?;
            if info.kind == SessionKind::Chat {
                return chat_follow(ctx, &mut client, &info.term, None);
            }
            let detach = detach_bytes(detach_key.as_deref().unwrap_or("Ctrl+]"))?;
            let params = match read_only {
                true => json!({ "term": info.term, "watch": true }),
                false => json!({ "term": info.term }),
            };
            attach(&mut client, m::TERM_ATTACH, params, read_only, &detach)
        }
        SessionCmd::Cancel(target) => {
            let mut client = Client::connect(true)?;
            let info = find(&mut client, &target)?;
            if info.kind != SessionKind::Chat {
                return Err(out::usage(tf!(
                    "仅用于对话会话。终端可发送 Ctrl+C：kuai session keys {id} Ctrl+C",
                    id = info.term
                )));
            }
            client.call(m::CHAT_CANCEL, json!({ "id": info.term }))?;
            Ok(())
        }
        SessionCmd::Close { sessions, current } => {
            let mut client = Client::connect(true)?;
            let all = list_sessions(&mut client)?;
            let wanted = match current {
                true => vec![current_term()?],
                false => out::targets(sessions)?,
            };
            let picked = (wanted.iter())
                .map(|query| pick(&all, query).cloned())
                .collect::<Result<Vec<_>>>()?;
            let home = client.hello.home.clone();
            let impact: Vec<String> = (picked.iter())
                .map(|info| {
                    format!(
                        "  {}  {}  {}",
                        info.term,
                        name_of(info),
                        shown(&info.cwd, &home)
                    )
                })
                .collect();
            let question = tf!("结束这 {n} 个会话吗？", n = picked.len());
            out::confirm(ctx, &impact, &question)?;
            for info in &picked {
                client.call(m::SESSION_CLOSE, json!({ "id": info.term }))?;
                if !ctx.quiet && !ctx.json {
                    outln!("{}", tf!("已结束 {term}", term = info.term));
                }
            }
            Ok(())
        }
        SessionCmd::Rename { mut target, name } => {
            let name = match (target.current, name) {
                (true, None) => target.session.take(),
                (_, name) => name,
            };
            let mut client = Client::connect(true)?;
            let info = find(&mut client, &target)?;
            let name = name.unwrap_or_default();
            client.call(m::SESSION_SET, json!({ "id": info.term, "name": name }))?;
            Ok(())
        }
        SessionCmd::Archive { target, name } => {
            let mut client = Client::connect(true)?;
            let info = find(&mut client, &target)?;
            let name = name.unwrap_or_default();
            let archived: Archived =
                client.call_as(m::SESSION_ARCHIVE, json!({ "id": info.term, "name": name }))?;
            match (ctx.json, ctx.quiet) {
                (true, _) => out::json(&archive_json(&archived)),
                (_, true) => out::ids([archived.id.as_str()]),
                _ => {
                    outln!("{}", tf!("已归档：{id}", id = archived.id));
                    Ok(())
                }
            }
        }
        SessionCmd::Events { target, since } => events(ctx, target, since),
    }
}

/// 会话的种类。
fn kind_label(kind: SessionKind) -> &'static str {
    match kind {
        SessionKind::Terminal => tr("终端"),
        SessionKind::Ssh => tr("SSH"),
        SessionKind::Chat => tr("对话"),
    }
}

/// 现在怎么样：等待代理、运行中、已结束；对话会话按程序的状态；SSH 按连到哪一步。
fn state_label(info: &TermInfo) -> String {
    if let Some(wait) = &info.wait {
        return tf!("等待代理 · {proxy}", proxy = wait.proxy.as_str());
    }
    if let Some(brief) = &info.agent {
        return chat_status(brief.status).into();
    }
    if !info.alive {
        return tr("已结束").into();
    }
    match &info.ssh {
        Some(ssh) if ssh.connected => tr("已连接").into(),
        Some(ssh) if ssh.reason.is_some() => tr("连接失败").into(),
        Some(_) => tr("正在连接").into(),
        None if info.programs.as_ref().is_some_and(|list| !list.is_empty()) => tr("运行中").into(),
        None => tr("空闲").into(),
    }
}

fn chat_status(status: Status) -> &'static str {
    match status {
        Status::Starting => tr("正在启动…"),
        Status::Idle => tr("空闲"),
        Status::Running => tr("运行中"),
        Status::Waiting => tr("等待确认"),
        Status::Stopped => tr("已停止"),
        Status::Failed => tr("失败"),
        Status::Other => "",
    }
}

/// 列表里写的名字，和桌面端的一样。
fn name_of(info: &TermInfo) -> String {
    fr_core::session_name::shown(info)
}

/// 主目录写成 `~`。Windows 上主目录报的是正斜杠、会话的目录是反斜杠，两种都认，不分大小写。
pub fn shown(path: &str, home: &str) -> String {
    let home = home.trim_end_matches(['/', '\\']);
    let norm = |text: &str| text.replace('\\', "/").to_lowercase();
    if home.is_empty() || path.len() < home.len() || !path.is_char_boundary(home.len()) {
        return path.to_string();
    }
    let (head, rest) = path.split_at(home.len());
    match norm(head) == norm(home) {
        true if rest.is_empty() => "~".into(),
        true if rest.starts_with(['/', '\\']) => format!("~{rest}"),
        _ => path.to_string(),
    }
}

pub fn list_sessions(client: &mut Client) -> Result<Vec<TermInfo>> {
    let listed = client.call(m::SESSION_LIST, json!({}))?;
    let mut all: Vec<TermInfo> =
        serde_json::from_value(listed["items"].clone()).context(tr("kuaid 返回的结果格式错误"))?;
    // 按编号的数排：t2 在 t10 前面
    all.sort_by_key(|info| id_order(&info.term));
    Ok(all)
}

fn id_order(id: &str) -> (String, u64) {
    let digits = id.trim_start_matches(|c: char| !c.is_ascii_digit());
    let prefix = &id[..id.len() - digits.len()];
    (prefix.to_string(), digits.parse().unwrap_or(u64::MAX))
}

/// 终端里的 `KUAI_TERM`。
fn current_term() -> Result<String> {
    std::env::var("KUAI_TERM")
        .ok()
        .filter(|term| !term.is_empty())
        .ok_or_else(|| out::usage(tr("仅可在 Kuai 打开的终端中使用 --current")))
}

/// 照编号、会话名（键）、标题找会话。
fn pick<'a>(all: &'a [TermInfo], query: &str) -> Result<&'a TermInfo> {
    if let Some(found) = all
        .iter()
        .find(|info| info.term == query || info.key == query)
    {
        return Ok(found);
    }
    let named: Vec<(String, &TermInfo)> = all.iter().map(|info| (name_of(info), info)).collect();
    out::resolve(&named, query, trc("对象", "会话"), |(name, info)| {
        (&info.term, name)
    })
    .map(|(_, info)| *info)
}

fn find(client: &mut Client, target: &SessionTarget) -> Result<TermInfo> {
    let query = match (&target.session, target.current) {
        (_, true) => current_term()?,
        (Some(query), false) => query.clone(),
        (None, false) => return Err(out::usage(tr("请指定会话"))),
    };
    let all = list_sessions(client)?;
    pick(&all, &query).cloned()
}

/// `--current` 时第一个位置参数其实是后面的参数（`kuai session send --current 文字`）。
fn shift_current(target: &mut SessionTarget, rest: &mut Vec<String>) {
    if target.current
        && let Some(first) = target.session.take()
    {
        rest.insert(0, first);
    }
}

/// 列表的 JSON：时刻写成 RFC 3339。
fn session_json(info: &TermInfo) -> Value {
    let mut value = serde_json::to_value(info).unwrap_or_default();
    if let Some(object) = value.as_object_mut() {
        let started = out::now().saturating_sub(info.age);
        object.insert("started_at".into(), json!(out::rfc3339(started)));
    }
    value
}

fn list(ctx: &Ctx, args: SessionList) -> Result<()> {
    let mut client = Client::connect(true)?;
    let windows = client.windows();
    let home = client.hello.home.clone();
    let repo = match args.repo.as_deref() {
        Some(query) => Some(super::data::repo_path(&client.store()?, query, windows)?),
        None => None,
    };
    let wanted = |info: &TermInfo| {
        let kind = match info.kind {
            SessionKind::Terminal => KindArg::Terminal,
            SessionKind::Ssh => KindArg::Ssh,
            SessionKind::Chat => KindArg::Chat,
        };
        args.kind.is_none_or(|want| want == kind)
            && repo
                .as_deref()
                .is_none_or(|repo| in_repo(info, repo, windows))
    };
    let print = |list: &[TermInfo]| -> Result<()> {
        let list: Vec<&TermInfo> = list.iter().filter(|info| wanted(info)).collect();
        if ctx.json {
            let items: Vec<Value> = list.iter().map(|info| session_json(info)).collect();
            return match args.watch {
                true => out::json_line(&json!({ "items": items })),
                false => out::json(&json!({ "items": items })),
            };
        }
        if ctx.quiet {
            return out::ids(list.iter().map(|info| info.term.as_str()));
        }
        let mut table = Table::new(&[
            tr("编号"),
            tr("种类"),
            tr("状态"),
            tr("名称"),
            tr("目录"),
            tr("运行时长"),
            tr("最后一行"),
        ])
        .cap(3, 24)
        .cap(4, 40)
        .cap(6, 48);
        for info in &list {
            table.row(vec![
                info.term.clone(),
                kind_label(info.kind).into(),
                state_label(info),
                name_of(info),
                shown(&info.cwd, &home),
                out::span(info.age),
                info.last.clone(),
            ]);
        }
        if table.is_empty() && !args.watch {
            errln!("{}", tr("暂无会话"));
            return Ok(());
        }
        table.print()
    };
    if !args.watch {
        return print(&list_sessions(&mut client)?);
    }
    let mut items = Items::default();
    let params = Subscribe {
        topics: vec![Topic::Sessions],
        ..Subscribe::default()
    };
    let tty = out::stdout_tty() && !ctx.json;
    client.stream(
        m::EVENTS_SUBSCRIBE,
        serde_json::to_value(params)?,
        |chunk| {
            let Some(result) = chunk.result else {
                return Ok(true);
            };
            let event: Event =
                serde_json::from_value(result).context(tr("kuaid 返回的结果格式错误"))?;
            items.apply(event)?;
            let list: Vec<TermInfo> = (items.list_aged::<TermInfo>("session")?.into_iter())
                .map(|(mut info, aged)| {
                    info.age += aged.as_secs();
                    info
                })
                .collect();
            if tty {
                out!("\x1b[H\x1b[2J");
            }
            print(&list)?;
            std::io::stdout().flush()?;
            Ok(true)
        },
    )
}

/// 会话在不在这个仓库里（`repo` 是绝对路径）：会话名以仓库路径开头，或者目录在仓库里面。
fn in_repo(info: &TermInfo, repo: &str, windows: bool) -> bool {
    let norm = |path: &str| {
        let path = path.replace('\\', "/");
        let path = path.trim_end_matches('/').to_string();
        match windows {
            true => path.to_lowercase(),
            false => path,
        }
    };
    let repo = norm(repo);
    let inside = |path: &str| {
        let path = norm(path);
        path == repo || path.starts_with(&format!("{repo}/"))
    };
    let key = info
        .key
        .split(fr_core::task::TERM_KEY_SEPARATOR)
        .next()
        .unwrap_or_default();
    inside(key) || inside(&info.cwd)
}

/// 相对当前目录的路径写成绝对路径。
pub fn absolute(path: &str) -> String {
    let path = std::path::Path::new(path);
    let full = match path.is_absolute() {
        true => path.to_path_buf(),
        false => std::env::current_dir()
            .map(|dir| dir.join(path))
            .unwrap_or_else(|_| path.to_path_buf()),
    };
    // 去掉 `.`、`..`（不碰磁盘：目录可能不存在）
    let mut parts: Vec<std::path::Component> = Vec::new();
    for part in full.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if matches!(parts.last(), Some(std::path::Component::Normal(_))) {
                    parts.pop();
                }
            }
            other => parts.push(other),
        }
    }
    let joined: std::path::PathBuf = parts.iter().collect();
    let text = joined.to_string_lossy().into_owned();
    text.strip_prefix(r"\\?\")
        .map(str::to_string)
        .unwrap_or(text)
}

fn show(ctx: &Ctx, client: &Client, info: &TermInfo) -> Result<()> {
    if ctx.json {
        return out::json(&session_json(info));
    }
    if ctx.quiet {
        return out::ids([info.term.as_str()]);
    }
    let home = &client.hello.home;
    let mut pairs = vec![
        (tr("编号"), info.term.clone()),
        (tr("种类"), kind_label(info.kind).into()),
        (tr("名称"), name_of(info)),
        (tr("状态"), state_label(info)),
        (tr("目录"), shown(&info.cwd, home)),
        (tr("运行时长"), out::span(info.age)),
        (tr("接入的客户端"), info.attached.to_string()),
    ];
    if info.cols > 0 {
        pairs.push((tr("大小"), format!("{}×{}", info.cols, info.rows)));
    }
    if let Some(start) = &info.start {
        pairs.push((tr("预设"), start.name.clone()));
    }
    if let Some(programs) = &info.programs {
        pairs.push((tr("程序"), programs.join(tr("、"))));
    }
    if let Some(brief) = &info.agent {
        pairs.push((tr("模型"), brief.model.clone()));
        pairs.push((tr("程序的会话 ID"), brief.session.clone()));
    }
    if let Some(ssh) = &info.ssh {
        pairs.push((tr("SSH 主机"), ssh.host.clone()));
        pairs.push((tr("原因"), ssh.reason.clone().unwrap_or_default()));
        pairs.push((tr("记录到"), ssh.record.clone().unwrap_or_default()));
    }
    pairs.push((tr("最后一行"), info.last.clone()));
    out::fields(&pairs)
}

/// `session events`：会话列表的快照和改动，原样一行一条（`--json`）或写成一句话。
fn events(ctx: &Ctx, target: Option<String>, since: Option<u64>) -> Result<()> {
    let mut client = Client::connect(true)?;
    let target = match target {
        Some(query) => Some(pick(&list_sessions(&mut client)?, &query)?.term.clone()),
        None => None,
    };
    let mut params = Subscribe {
        topics: vec![Topic::Sessions],
        ..Subscribe::default()
    };
    if let Some(rev) = since {
        params.since.insert(Topic::Sessions, rev);
    }
    client.stream(
        m::EVENTS_SUBSCRIBE,
        serde_json::to_value(params)?,
        |chunk| {
            let Some(result) = chunk.result else {
                return Ok(true);
            };
            let event: Event =
                serde_json::from_value(result).context(tr("kuaid 返回的结果格式错误"))?;
            let mine = |item: &Value| target.as_deref().is_none_or(|term| item["id"] == term);
            if ctx.json {
                let mut value = serde_json::to_value(&event)?;
                for field in ["snapshot", "changes"] {
                    if let Some(list) = value.get_mut(field).and_then(Value::as_array_mut) {
                        list.retain(|item| mine(item));
                    }
                }
                out::json_line(&value)?;
                return Ok(true);
            }
            let stamp = out::local(out::now());
            if let Some(snapshot) = &event.snapshot {
                let n = (snapshot.as_array().into_iter().flatten())
                    .filter(|item| mine(item))
                    .count();
                outln!(
                    "{stamp}  {}",
                    tf!("修订号 {rev}：{n} 个会话", rev = event.rev, n = n)
                );
            }
            for item in (event
                .changes
                .as_ref()
                .and_then(Value::as_array)
                .into_iter()
                .flatten())
            .filter(|item| mine(item))
            {
                let id = item["id"].as_str().unwrap_or_default();
                let line = match item.get("data") {
                    None => tf!("{id} 已结束", id = id),
                    Some(data) => {
                        let info: TermInfo =
                            serde_json::from_value(data.clone()).unwrap_or_default();
                        format!("{id}  {}  {}", state_label(&info), info.last)
                    }
                };
                outln!("{stamp}  {line}");
            }
            std::io::stdout().flush()?;
            Ok(true)
        },
    )
}

// ---------- term ----------

/// 只对终端（SSH 会话也算）有用的选项：用在对话会话上时报错。
fn for_terminal(info: &TermInfo, options: &[(&str, bool)]) -> Result<()> {
    match options.iter().find(|(_, used)| *used) {
        Some((option, _)) if info.kind == SessionKind::Chat => {
            Err(out::usage(tf!("{option} 仅用于终端", option = *option)))
        }
        _ => Ok(()),
    }
}

/// 只对对话会话有用的选项：用在终端上时报错。
fn for_chat(info: &TermInfo, options: &[(&str, bool)]) -> Result<()> {
    match options.iter().find(|(_, used)| *used) {
        Some((option, _)) if info.kind != SessionKind::Chat => {
            Err(out::usage(tf!("{option} 仅用于对话会话", option = *option)))
        }
        _ => Ok(()),
    }
}

/// 终端画面上的文字。
fn capture(
    ctx: &Ctx,
    client: &mut Client,
    term: &str,
    area: AreaArg,
    tail: Option<usize>,
    ansi: bool,
    join_wrapped: bool,
) -> Result<()> {
    let area = match area {
        AreaArg::Screen => "screen",
        AreaArg::History => "history",
        AreaArg::All => "all",
    };
    let params = json!({
        "term": term, "area": area, "tail": tail, "ansi": ansi, "join_wrapped": join_wrapped,
    });
    let captured = client.call(m::TERM_CAPTURE, params)?;
    let text = captured["text"].as_str().unwrap_or_default();
    match ctx.json {
        true => out::json(&json!({ "term": term, "text": text })),
        false => {
            outln!("{text}");
            Ok(())
        }
    }
}

fn detach_bytes(name: &str) -> Result<Vec<u8>> {
    fr_core::keys::bytes(name, false).map_err(|err| out::usage(err.to_string()))
}

/// 命令行参数拼成在 shell 里输入的一行：只有一个的照原样（本来就是一整行），几个的按需加引号。
fn command_line(words: &[String], windows: bool) -> String {
    if let [line] = words {
        return line.clone();
    }
    let quote = |word: &String| -> String {
        let plain = !word.is_empty()
            && word
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_./:=@%+,".contains(c));
        match (plain, windows) {
            (true, _) => word.clone(),
            (false, true) => format!("'{}'", word.replace('\'', "''")),
            (false, false) => format!("'{}'", word.replace('\'', r"'\''")),
        }
    };
    words.iter().map(quote).collect::<Vec<_>>().join(" ")
}

/// 预设：照编号或名称找。
pub fn find_preset(store: &fr_core::store::Store, query: &str) -> Result<fr_core::preset::Preset> {
    let presets = fr_core::preset::resolved(store);
    out::resolve(&presets, query, trc("对象", "预设"), |preset| {
        (&preset.id, &preset.name)
    })
    .cloned()
}

/// 新会话的名字：这个目录还没用过的最小序号（和桌面端一样从 1 起）。
fn free_key(client: &mut Client, cwd: &str) -> Result<String> {
    let keys: Vec<String> = list_sessions(client)?
        .into_iter()
        .map(|info| info.key)
        .collect();
    Ok(crate::tasks::free_key(&keys, cwd, 1))
}

fn term_new(ctx: &Ctx, args: SessionNew) -> Result<()> {
    if args.text.is_some() {
        return Err(out::usage(tr(
            "终端要运行的命令写在 -- 之后；新建对话会话请加 --chat",
        )));
    }
    let mut client = Client::connect(true)?;
    let cwd = absolute(args.cwd.as_deref().unwrap_or("."));
    let (command, start) = match (&args.preset, args.command.is_empty()) {
        (Some(_), false) => return Err(out::usage(tr("无法同时使用 --preset 和命令"))),
        (Some(query), true) => {
            let preset = find_preset(&client.store()?, query)?;
            (
                Some(preset.command.clone()),
                Some(SessionStart::of(&preset)),
            )
        }
        (None, false) => (Some(command_line(&args.command, client.windows())), None),
        (None, true) => (None, None),
    };
    // 只输入命令，不带第一句话
    let launch = command.map(|command| TermLaunch {
        launch: Launch {
            command,
            prompt: PromptVia::Paste,
            prompt_flag: String::new(),
            exits: false,
        },
        prompt: String::new(),
    });
    let (cols, rows) = super::tty::size().unwrap_or((120, 30));
    let params = json!({
        "key": free_key(&mut client, &cwd)?, "cwd": cwd, "cols": cols, "rows": rows,
        "launch": launch, "start": start, "name": args.name.unwrap_or_default(),
    });
    if args.attach {
        return attach(
            &mut client,
            m::TERM_OPEN,
            params,
            false,
            &detach_bytes("Ctrl+]")?,
        );
    }
    let opened = open_detached(&mut client, m::TERM_OPEN, params)?;
    report_opened(ctx, &opened.term)
}

fn report_opened(ctx: &Ctx, term: &str) -> Result<()> {
    match (ctx.json, ctx.quiet) {
        (true, _) => out::json(&json!({ "term": term })),
        (_, true) => out::ids([term]),
        _ => {
            outln!("{}", tf!("已新建 {term}", term = term));
            Ok(())
        }
    }
}

/// 开会话的流：拿到会话编号就断开（会话留着）。
fn open_detached(client: &mut Client, method: &str, params: Value) -> Result<TermOpened> {
    let mut opened = None;
    client.stream(method, params, |chunk| {
        if let Some(result) = chunk.result
            && opened.is_none()
        {
            opened = Some(serde_json::from_value::<TermOpened>(result)?);
            return Ok(false);
        }
        Ok(opened.is_none())
    })?;
    opened.context(tr("kuaid 返回的结果格式错误"))
}

/// SSH 会话：连上目标主机（要密码就在终端里问）再断开，会话留着。
pub fn ssh_connect(
    ctx: &Ctx,
    client: &mut Client,
    host_id: &str,
    attach_after: bool,
) -> Result<()> {
    let prefix = format!("{}{host_id}/", fr_core::protocol::SSH_KEY);
    let used: Vec<u32> = (list_sessions(client)?.iter())
        .filter_map(|info| info.key.strip_prefix(&prefix)?.parse().ok())
        .collect();
    let number = (1..).find(|n| !used.contains(n)).unwrap_or(1);
    let (cols, rows) = super::tty::size().unwrap_or((120, 30));
    let params = json!({
        "host": host_id, "key": format!("{prefix}{number}"), "cols": cols, "rows": rows,
    });
    if attach_after {
        return attach(client, m::SSH_OPEN, params, false, &detach_bytes("Ctrl+]")?);
    }
    let mut term = String::new();
    let mut failed = None;
    client.stream(m::SSH_OPEN, params, |chunk| {
        let Some(result) = chunk.result else {
            return Ok(true);
        };
        if chunk.last {
            let exit: TermExit = serde_json::from_value(result).unwrap_or_default();
            failed = Some(exit.reason.unwrap_or_else(|| tr("连接已断开").into()));
            return Ok(false);
        }
        if let Some(ssh) = result.get("ssh") {
            let brief: fr_core::protocol::SshBrief = serde_json::from_value(ssh.clone())?;
            if let Some(reason) = brief.reason {
                failed = Some(reason);
                return Ok(false);
            }
            return Ok(!brief.connected);
        }
        if term.is_empty()
            && let Ok(opened) = serde_json::from_value::<TermOpened>(result)
        {
            term = opened.term;
        }
        Ok(true)
    })?;
    if let Some(reason) = failed {
        anyhow::bail!("{}", tf!("连接失败：{reason}", reason = reason));
    }
    report_opened(ctx, &term)
}

/// 接入终端：按键原样送过去，输出原样写到这个终端；按断开键或者程序结束时回来。
/// 用备用屏，断开后还原原来的画面。
fn attach(
    client: &mut Client,
    method: &str,
    mut params: Value,
    read_only: bool,
    detach: &[u8],
) -> Result<()> {
    if !out::stdin_tty() || !out::stdout_tty() {
        return Err(out::usage(tr("接入终端须在终端中运行此命令")));
    }
    let (cols, rows) = super::tty::size().unwrap_or((80, 24));
    if !read_only {
        params["cols"] = json!(cols);
        params["rows"] = json!(rows);
    }
    let id = client.send(method, params, &[])?;
    let raw = super::tty::raw()?;
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(b"\x1b[?1049h\x1b[H\x1b[2J");
    let _ = stdout.flush();
    let detached = Arc::new(AtomicBool::new(false));
    let mut term = String::new();
    // 还原屏幕的几段只要第一段（屏幕上的），往回翻的记录不重放
    let (mut keep, mut skip) = (0u64, 0u64);
    let mut ended: Option<TermExit> = None;
    let writer = client.writer.clone();
    let result = client.follow(id, &mut |chunk: Chunk| {
        if let Some(result) = chunk.result {
            if chunk.last {
                ended = serde_json::from_value(result).ok();
                return Ok(false);
            }
            if result.get("marks").is_some() || result.get("ssh").is_some() {
                return Ok(true);
            }
            if term.is_empty()
                && let Ok(opened) = serde_json::from_value::<TermOpened>(result)
            {
                term = opened.term.clone();
                if let Some((first, rest)) = opened.restore.split_first() {
                    keep = *first;
                    skip = rest.iter().sum();
                }
                start_input(&writer, id, &term, read_only, detach, &detached);
            }
            return Ok(true);
        }
        let mut bytes = chunk.bytes.as_slice();
        if keep > 0 {
            let n = (keep as usize).min(bytes.len());
            stdout.write_all(&bytes[..n])?;
            keep -= n as u64;
            bytes = &bytes[n..];
        }
        if skip > 0 {
            let n = (skip as usize).min(bytes.len());
            skip -= n as u64;
            bytes = &bytes[n..];
        }
        stdout.write_all(bytes)?;
        stdout.flush()?;
        Ok(!detached.load(Ordering::Relaxed))
    });
    // 还原这个终端：样式、光标、鼠标、括号粘贴、方向键模式，回到原来的画面
    let _ = stdout.write_all(
        b"\x1b[0m\x1b[?25h\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?2004l\x1b[?1l\x1b>\x1b[?1049l",
    );
    let _ = stdout.flush();
    drop(raw);
    // 按断开键时连接是这边关的，读消息报的错不算
    if !detached.load(Ordering::Relaxed) {
        result?;
    }
    match ended {
        Some(exit) => {
            let code = exit
                .exit
                .map(|code| code.to_string())
                .unwrap_or_else(|| "-".into());
            errln!(
                "{}",
                tf!("{term} 已结束（退出码 {code}）", term = term, code = code)
            );
        }
        None => errln!("{}", tf!("已断开与 {term} 的连接", term = term)),
    }
    Ok(())
}

/// 接入以后：一个线程读按键送过去（看到断开键就取消接入），一个线程跟着窗口大小改。
fn start_input(
    writer: &super::client::Writer,
    stream: u64,
    term: &str,
    read_only: bool,
    detach: &[u8],
    detached: &Arc<AtomicBool>,
) {
    let (writer, term, detach, detached) = (
        writer.clone(),
        term.to_string(),
        detach.to_vec(),
        detached.clone(),
    );
    let resize = (writer.clone(), term.clone(), detached.clone());
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            let n = match super::tty::read_keys(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            let keys = &buf[..n];
            let at = keys
                .windows(detach.len())
                .position(|part| part == detach.as_slice());
            let send = &keys[..at.unwrap_or(n)];
            if !read_only && !send.is_empty() {
                let _ = writer.send(0, m::TERM_INPUT, json!({ "term": term }), send);
            }
            if at.is_some() {
                break;
            }
        }
        detached.store(true, Ordering::Relaxed);
        let _ = writer.send(0, m::CANCEL, json!({ "id": stream }), &[]);
        // 取消了就不再有消息：关掉连接，让读消息的那边回来
        writer.close();
    });
    if read_only {
        return;
    }
    std::thread::spawn(move || {
        let (writer, term, detached) = resize;
        let mut last = super::tty::size();
        while !detached.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(250));
            let now = super::tty::size();
            if let Some((cols, rows)) = now
                && now != last
            {
                last = now;
                let params = json!({ "term": term, "cols": cols, "rows": rows });
                if writer.send(0, m::TERM_RESIZE, params, &[]).is_err() {
                    break;
                }
            }
        }
    });
}

// ---------- chat ----------

/// `session new --chat`：程序（claude、codex、opencode）或运行其中之一的预设。
fn chat_new(ctx: &Ctx, args: SessionNew, program: &str) -> Result<()> {
    let mut client = Client::connect(true)?;
    let named =
        (agent::Agent::ALL.into_iter()).find(|agent| agent.program().eq_ignore_ascii_case(program));
    let (agent, command) = match named {
        Some(agent) => (agent, String::new()),
        None => {
            let store = client.store()?;
            let known = (fr_core::preset::resolved(&store).iter()).any(|preset| {
                preset.id == program || preset.name.to_lowercase() == program.to_lowercase()
            });
            if !known {
                return Err(out::usage(tf!("未找到程序或预设：{name}", name = program)));
            }
            let preset = find_preset(&store, program)?;
            let wanted = fr_core::preset::program_of(&preset.command);
            let agent = (agent::Agent::ALL.into_iter())
                .find(|agent| agent.program() == wanted)
                .ok_or_else(|| {
                    out::usage(tf!(
                        "预设「{name}」须运行 Claude、Codex 或 OpenCode",
                        name = preset.name
                    ))
                })?;
            (agent, preset.command)
        }
    };
    let cwd = absolute(args.cwd.as_deref().unwrap_or("."));
    let open = agent::Open {
        agent,
        command,
        key: free_key(&mut client, &cwd)?,
        cwd,
        model: args.model.unwrap_or_default(),
        effort: args.effort.unwrap_or_default(),
        text: args.text.unwrap_or_default(),
        ..agent::Open::default()
    };
    let opened: agent::Opened = client.call_as(m::CHAT_OPEN, json!(open))?;
    if let Some(name) = args.name.filter(|name| !name.is_empty()) {
        client.call(m::SESSION_SET, json!({ "id": opened.id, "name": name }))?;
    }
    if args.attach {
        return chat_follow(ctx, &mut client, &opened.id, None);
    }
    report_opened(ctx, &opened.id)
}

/// 对话会话最近的 `limit` 条。
fn chat_history(ctx: &Ctx, client: &mut Client, id: &str, limit: usize) -> Result<()> {
    let ask = agent::HistoryAsk {
        id: id.to_string(),
        before: usize::MAX,
        limit,
    };
    let history: agent::History = client.call_as(m::CHAT_HISTORY, json!(ask))?;
    if ctx.json {
        return out::json(&history);
    }
    let mut printer = Printer::default();
    for item in &history.items {
        printer.item(item);
    }
    printer.finish();
    Ok(())
}

/// 跟着对话会话：回复逐字写出来，`--json` 时每件事原样一行。`send` 给了就先说这句话，等这一轮
/// 结束（只写回复）；没给就一直跟着，到 Ctrl+C。
fn chat_follow(ctx: &Ctx, client: &mut Client, id: &str, send: Option<agent::Send>) -> Result<()> {
    let waiting = send.is_some();
    if let Some(send) = &send {
        client.call(m::CHAT_SEND, json!(send))?;
    }
    let watch = client.send(m::CHAT_WATCH, json!({ "id": id }), &[])?;
    let mut printer = Printer::default();
    // 等回复时：刚说的那句在第几轮，只写这一轮的
    let mut from_turn: Option<u32> = None;
    let (mut busy_seen, mut replied) = (false, false);
    let mut failure = None;
    let mut asked = false;
    let result = client.follow(watch, &mut |chunk: Chunk| {
        let Some(result) = chunk.result else {
            return Ok(!chunk.last);
        };
        let events: Vec<ChatEvent> =
            serde_json::from_value(result["events"].clone()).unwrap_or_default();
        for event in events {
            if ctx.json {
                out::json_line(&event)?;
            }
            let status = match &event {
                ChatEvent::Snapshot(snapshot) => {
                    if waiting {
                        let user = |item: &&agent::Item| matches!(item.body, Body::User { .. });
                        from_turn = snapshot.items.iter().rev().find(user).map(|item| item.turn);
                    }
                    for item in &snapshot.items {
                        replied |= show_item(item, from_turn, waiting, ctx.json, &mut printer);
                    }
                    Some((snapshot.info.status, snapshot.info.error.clone()))
                }
                ChatEvent::Info(info) => Some((info.status, info.error.clone())),
                ChatEvent::Item(item) => {
                    replied |= show_item(item, from_turn, waiting, ctx.json, &mut printer);
                    None
                }
                ChatEvent::Append { id, text } if !ctx.json => {
                    printer.append(id, text);
                    None
                }
                ChatEvent::Ask(_) if !ctx.json && !asked => {
                    asked = true;
                    printer.finish();
                    errln!("{}", tr("程序正在等待确认。请在 Kuai 中处理。"));
                    None
                }
                _ => None,
            };
            let Some((status, error)) = status else {
                continue;
            };
            if status == Status::Failed {
                failure = Some(error);
                return Ok(!waiting);
            }
            busy_seen |= status.busy();
            if waiting && !status.busy() && (busy_seen || replied) {
                return Ok(false);
            }
        }
        Ok(true)
    });
    printer.finish();
    result?;
    if let Some(error) = failure {
        anyhow::bail!("{}", tf!("对话出错：{error}", error = error));
    }
    Ok(())
}

/// 跟着对话时的一条：等回复时只写刚说的那一轮、不重复自己说的话。返回写了没有（算回复了）。
fn show_item(
    item: &agent::Item,
    from_turn: Option<u32>,
    waiting: bool,
    json: bool,
    printer: &mut Printer,
) -> bool {
    let mine = from_turn.is_none_or(|turn| item.turn >= turn);
    let echo = waiting && matches!(item.body, Body::User { .. });
    if !mine || echo {
        return false;
    }
    if !json {
        printer.item(item);
    }
    waiting
}

/// 把对话写成给人看的文字：回复原样，命令、工具各一行。
#[derive(Default)]
struct Printer {
    /// 各条是不是回复（逐字输出只写回复的）
    kinds: HashMap<String, bool>,
    /// 最后写的是不是一行的中间
    open: bool,
}

impl Printer {
    fn item(&mut self, item: &agent::Item) {
        let assistant = matches!(item.body, Body::Assistant { .. });
        let known = self.kinds.insert(item.id.clone(), assistant).is_some();
        if known {
            return;
        }
        self.finish();
        match &item.body {
            Body::User { text, .. } => outln!("> {}", text.trim()),
            Body::Assistant { text } => {
                out!("{text}");
                self.open = !text.is_empty() && !text.ends_with('\n');
            }
            Body::Command { command, .. } => outln!("$ {command}"),
            Body::Edit { files, .. } => {
                let names: Vec<&str> = files.iter().map(|file| file.path.as_str()).collect();
                outln!("{}", tf!("已修改 {files}", files = names.join(tr("、"))));
            }
            Body::Tool { name, target, .. } => outln!("· {name} {target}"),
            _ => {}
        }
        let _ = std::io::stdout().flush();
    }

    fn append(&mut self, id: &str, text: &str) {
        if self.kinds.get(id) != Some(&true) {
            return;
        }
        out!("{text}");
        self.open = !text.ends_with('\n');
        let _ = std::io::stdout().flush();
    }

    fn finish(&mut self) {
        if self.open {
            outln!();
            self.open = false;
        }
    }
}

// ---------- archive ----------

pub fn archive(ctx: &Ctx, cmd: ArchiveCmd) -> Result<()> {
    let mut client = Client::connect(true)?;
    let list: Vec<Archived> = {
        let listed = client.call(m::ARCHIVE_LIST, json!({}))?;
        serde_json::from_value(listed["items"].clone()).context(tr("kuaid 返回的结果格式错误"))?
    };
    let find = |query: &str| -> Result<Archived> {
        let named: Vec<(String, &Archived)> =
            list.iter().map(|item| (archive_name(item), item)).collect();
        out::resolve(&named, query, trc("对象", "归档"), |(name, item)| {
            (&item.id, name)
        })
        .map(|(_, item)| (*item).clone())
    };
    let home = client.hello.home.clone();
    match cmd {
        ArchiveCmd::List => {
            if ctx.json {
                let items: Vec<Value> = list.iter().map(archive_json).collect();
                return out::json(&json!({ "items": items }));
            }
            if ctx.quiet {
                return out::ids(list.iter().map(|item| item.id.as_str()));
            }
            if list.is_empty() {
                errln!("{}", tr("暂无归档"));
                return Ok(());
            }
            let mut table = Table::new(&[
                tr("编号"),
                tr("名称"),
                tr("程序"),
                tr("目录"),
                tr("结束时间"),
                tr("原因"),
            ])
            .cap(1, 32)
            .cap(3, 40);
            for item in &list {
                table.row(vec![
                    item.id.clone(),
                    archive_name(item),
                    item.program.clone(),
                    shown(&item.cwd, &home),
                    out::local(item.ended),
                    reason_label(item.reason).into(),
                ]);
            }
            table.print()
        }
        ArchiveCmd::Show { archive, screen } => {
            let item = find(&archive)?;
            if screen {
                let mut stdout = out::stdout();
                client.stream(m::ARCHIVE_VIEW, json!({ "id": item.id }), |chunk| {
                    if chunk.result.is_none() {
                        stdout.write_all(&chunk.bytes)?;
                    }
                    Ok(true)
                })?;
                stdout.write_all(b"\x1b[0m\r\n")?;
                return Ok(());
            }
            if ctx.json {
                return out::json(&archive_json(&item));
            }
            out::fields(&[
                (tr("编号"), item.id.clone()),
                (tr("名称"), archive_name(&item)),
                (tr("程序"), item.program.clone()),
                (tr("目录"), shown(&item.cwd, &home)),
                (tr("开始时间"), out::local(item.created)),
                (tr("结束时间"), out::local(item.ended)),
                (tr("原因"), reason_label(item.reason).into()),
                (
                    tr("退出码"),
                    item.exit.map(|code| code.to_string()).unwrap_or_default(),
                ),
                (tr("程序的会话 ID"), item.resume.clone().unwrap_or_default()),
            ])
        }
        ArchiveCmd::Rename { archive, name } => {
            let item = find(&archive)?;
            client.call(m::ARCHIVE_RENAME, json!({ "id": item.id, "name": name }))?;
            Ok(())
        }
        ArchiveCmd::Delete { archives, dry_run } => {
            let picked = (out::targets(archives)?.iter())
                .map(|query| find(query))
                .collect::<Result<Vec<_>>>()?;
            let impact: Vec<String> = (picked.iter())
                .map(|item| format!("  {}  {}", item.id, archive_name(item)))
                .collect();
            if dry_run {
                outln!("{}", tf!("将删除 {n} 条归档：", n = picked.len()));
                outln!("{}", impact.join("\n"));
                return Ok(());
            }
            out::confirm(
                ctx,
                &impact,
                &tf!("删除这 {n} 条归档吗？", n = picked.len()),
            )?;
            for item in &picked {
                client.call(m::ARCHIVE_DELETE, json!({ "id": item.id }))?;
            }
            Ok(())
        }
    }
}

fn archive_name(item: &Archived) -> String {
    match item.name.is_empty() {
        true => fr_core::session_name::short_title(&item.title),
        false => item.name.clone(),
    }
}

fn reason_label(reason: ArchiveReason) -> &'static str {
    match reason {
        ArchiveReason::Manual => tr("手动归档"),
        ArchiveReason::Exited => tr("程序已退出"),
        ArchiveReason::Stopped => tr("常驻进程已停止"),
        ArchiveReason::Lost => tr("常驻进程意外退出"),
        ArchiveReason::Other => "",
    }
}

fn archive_json(item: &Archived) -> Value {
    let mut value = serde_json::to_value(item).unwrap_or_default();
    out::times(&mut value, &["created", "ended"], &[]);
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 会话按编号的数排() {
        let mut ids = vec!["t10", "c2", "t3", "t1", "c10"];
        ids.sort_by_key(|id| id_order(id));
        assert_eq!(ids, ["c2", "c10", "t1", "t3", "t10"]);
    }

    #[test]
    fn 命令拼成一行() {
        let words = |list: &[&str]| list.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        assert_eq!(command_line(&words(&["npm run dev"]), false), "npm run dev");
        assert_eq!(
            command_line(&words(&["echo", "a b", "it's"]), false),
            r"echo 'a b' 'it'\''s'"
        );
        assert_eq!(
            command_line(&words(&["echo", "it's"]), true),
            "echo 'it''s'"
        );
    }

    #[test]
    fn 主目录写成波浪线() {
        assert_eq!(shown("/home/a/repo", "/home/a"), "~/repo");
        assert_eq!(shown("/home/a", "/home/a/"), "~");
        assert_eq!(shown("/home/ab", "/home/a"), "/home/ab");
        assert_eq!(shown(r"C:\Users\a\repo", r"C:\Users\a"), r"~\repo");
        assert_eq!(shown(r"C:\Users\a\repo", "C:/Users/a"), r"~\repo");
        assert_eq!(shown("/home/中文/x", "/home/中"), "/home/中文/x");
    }

    #[test]
    fn 会话在不在仓库里() {
        let info = |key: &str, cwd: &str| TermInfo {
            key: key.into(),
            cwd: cwd.into(),
            ..TermInfo::default()
        };
        let sep = fr_core::task::TERM_KEY_SEPARATOR;
        assert!(in_repo(
            &info(&format!("/r/app{sep}2"), "/tmp"),
            "/r/app",
            false
        ));
        assert!(in_repo(&info("x", "/r/app/src"), "/r/app", false));
        assert!(!in_repo(&info("x", "/r/apple"), "/r/app", false));
        assert!(in_repo(&info("c:/r/app", "C:\\other"), "C:\\R\\App", true));
    }

    #[test]
    fn 只对一种会话有用的选项() {
        let of = |kind| TermInfo {
            kind,
            ..TermInfo::default()
        };
        let (term, ssh, chat) = (
            of(SessionKind::Terminal),
            of(SessionKind::Ssh),
            of(SessionKind::Chat),
        );
        assert!(for_terminal(&chat, &[("--ansi", true)]).is_err());
        assert!(for_terminal(&chat, &[("--ansi", false)]).is_ok());
        assert!(for_terminal(&term, &[("--ansi", true)]).is_ok());
        assert!(for_terminal(&ssh, &[("--enter", true)]).is_ok());
        assert!(for_chat(&term, &[("--wait", true)]).is_err());
        assert!(for_chat(&ssh, &[("--wait", true)]).is_err());
        assert!(for_chat(&chat, &[("--wait", true)]).is_ok());
    }
}
