//! 会话：`session`（终端、SSH、对话都在这里，同一个动作按会话的种类做）、`archive`，和
//! `ssh connect`（开出来的也是会话）。

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use fr_core::agent::{self, Body, Event as ChatEvent, Status};
use fr_core::events::{Event, Items, Subscribe, Topic};
use fr_core::i18n::{tr, trc};
use fr_core::program::Program;
use fr_core::protocol::{
    ArchiveReason, Archived, HookState, SessionKind, SessionStart, TermExit, TermInfo, TermLaunch,
    TermOpened, method as m,
};
use fr_core::session_state;
use fr_core::shell::Shells;
use fr_core::talk_search::{self, Ask, Found, Role};
use fr_core::task::{Launch, PromptVia};
use fr_core::tf;
use serde_json::{Value, json};

use super::args::{
    ArchiveCmd, AreaArg, KindArg, ModelsArgs, SessionCmd, SessionList, SessionNew, SessionSearch,
    SessionTarget,
};
use super::client::{self, Chunk, Client, Writer};
use super::out::{self, Ctx, Table};
use super::path::absolute;
use crate::sync::LockExt as _;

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
            before,
        } => {
            let mut client = Client::connect(true)?;
            let info = find(&mut client, &target)?;
            // 连着对话的终端：读对话；给了只管画面的选项才读画面
            let chat = as_chat(&info, area.is_some() || ansi || join_wrapped);
            if before.is_some() && !chat {
                return Err(out::usage(tr("--before 仅用于对话会话")));
            }
            match chat {
                true => chat_history(ctx, &mut client, &info, tail.unwrap_or(50), before),
                false => {
                    let area = area.unwrap_or(AreaArg::Screen);
                    capture(ctx, &mut client, &info.term, area, tail, ansi, join_wrapped)
                }
            }
        }
        SessionCmd::Search(args) => search(ctx, args),
        SessionCmd::Shells => {
            let mut client = Client::connect(true)?;
            client.require(fr_core::protocol::CAP_SHELLS)?;
            let found: Shells = client.call_as(fr_core::shell::LIST, json!({}))?;
            if ctx.json {
                return out::json(&found);
            }
            if ctx.quiet {
                return out::ids(found.shells.iter().map(|shell| shell.id.as_str()));
            }
            let mut table = Table::new(&[tr("编号"), tr("名称"), tr("默认"), tr("命令")]);
            for shell in found.shells {
                let mut command = vec![shell.program.to_string_lossy().into_owned()];
                command.extend(shell.args);
                let default = shell.id == found.default;
                table.row(vec![
                    shell.id,
                    shell.label,
                    out::yes_no(default),
                    command.join(" "),
                ]);
            }
            table.print()
        }
        SessionCmd::Runners => super::pick::print_runners(ctx),
        SessionCmd::Formats => {
            let mut client = Client::connect(true)?;
            let listed = client.call(fr_core::export::FORMATS, json!({}))?;
            let formats: Vec<fr_core::export::Format> =
                serde_json::from_value(listed["formats"].clone())?;
            if ctx.json {
                return out::json(&json!({ "formats": formats }));
            }
            if ctx.quiet {
                return out::ids(formats.iter().map(|format| format.id.as_str()));
            }
            let mut table = Table::new(&[tr("格式"), tr("名称"), tr("扩展名")]);
            for format in &formats {
                table.row(vec![
                    format.id.clone(),
                    format.name.clone(),
                    format.extension.clone(),
                ]);
            }
            table.print()
        }
        SessionCmd::Export {
            target,
            format,
            output,
        } => {
            let mut client = Client::connect(true)?;
            let info = find(&mut client, &target)?;
            export(ctx, &mut client, &info.term, format, output)
        }
        SessionCmd::Send {
            mut target,
            text,
            stdin,
            no_paste,
            enter,
            wait,
            timeout,
            reply,
            note,
        } => {
            let mut rest: Vec<String> = text.into_iter().collect();
            shift_current(&mut target, &mut rest);
            let text = match (stdin, rest.len()) {
                (true, 0) => out::stdin_text()?,
                (false, 1) => rest.remove(0),
                (false, 0) if enter => String::new(),
                _ => return Err(out::usage(tr("请指定要输入的文字，或使用 --stdin"))),
            };
            if reply || note {
                let to = target.session.unwrap_or_default();
                return mail(ctx, to, text, reply);
            }
            let limit = timeout.as_deref().map(out::parse_span).transpose()?;
            let mut client = Client::connect(true)?;
            let info = find(&mut client, &target)?;
            // 连着对话的终端：说一句话（kuaid 核对着交给程序）；给了 --no-paste、--enter 才照终端逐字输入
            if as_chat(&info, no_paste || enter) {
                // 休眠的不等它恢复：kuaid 收着，恢复好了交给程序
                if info.slept.is_some() && !wait {
                    let params =
                        json!({ "term": info.term, "text": text, "paste": true, "enter": true });
                    client.call(m::TERM_SEND, params)?;
                    return Ok(());
                }
                let send = agent::Send {
                    id: info.term.clone(),
                    text,
                    ..agent::Send::default()
                };
                if !wait {
                    client.call(m::CHAT_SEND, json!(send))?;
                    return Ok(());
                }
                let until = limit.map(|limit| Instant::now() + limit);
                if info.slept.is_some() {
                    wake_chat(&mut client, &info.term, until)?;
                }
                let left = until.map(|until| until.saturating_duration_since(Instant::now()));
                return chat_follow(ctx, &mut client, &info.term, Some(Say::Now(send)), left);
            }
            let params =
                json!({ "term": info.term, "text": text, "paste": !no_paste, "enter": enter });
            if wait {
                return term_wait(ctx, &mut client, &info, params, limit);
            }
            wait_ready(&mut client, &info, None)?;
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
            let detach = detach_keys(detach_key.as_deref().unwrap_or("Ctrl+]"))?;
            let params = match read_only {
                true => json!({ "term": info.term, "watch": true }),
                false => json!({ "term": info.term }),
            };
            attach(&mut client, m::TERM_ATTACH, params, read_only, &detach)
        }
        SessionCmd::Cancel(target) => {
            let mut client = Client::connect(true)?;
            let info = find(&mut client, &target)?;
            if !as_chat(&info, false) {
                return Err(out::usage(tf!(
                    "仅用于对话会话。终端可发送 Ctrl+C：kuai session keys {id} Ctrl+C",
                    id = info.term
                )));
            }
            client.call(m::CHAT_CANCEL, json!({ "id": info.term }))?;
            Ok(())
        }
        SessionCmd::Push(target) => {
            let mut client = Client::connect(true)?;
            let info = find(&mut client, &target)?;
            client.call(m::CHAT_PUSH, json!({ "id": info.term }))?;
            Ok(())
        }
        SessionCmd::Restart(target) => {
            let mut client = Client::connect(true)?;
            let info = find(&mut client, &target)?;
            client.call(m::CHAT_RESTART, json!({ "id": info.term }))?;
            Ok(())
        }
        SessionCmd::Close { sessions, current } => {
            if current && !sessions.is_empty() {
                return Err(both_targets());
            }
            let mut client = Client::connect(true)?;
            let wanted = match current {
                true => vec![current_term()?],
                false => reach_all(&mut client, out::targets(sessions)?)?,
            };
            let all = list_sessions(&mut client)?;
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
            let question = tf!("结束 {n} 个会话？", n = picked.len());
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
        SessionCmd::Sleep(target) => {
            let mut client = Client::connect(true)?;
            let info = find(&mut client, &target)?;
            client.require(fr_core::protocol::CAP_SLEEP_NOW)?;
            client.call(m::SESSION_SLEEP, json!({ "id": info.term }))?;
            Ok(())
        }
        SessionCmd::Wake(target) => {
            let mut client = Client::connect(true)?;
            let info = find(&mut client, &target)?;
            client.require(fr_core::protocol::CAP_TERM_WAKE)?;
            client.call(m::TERM_WAKE, json!({ "id": info.term }))?;
            Ok(())
        }
        SessionCmd::NoSleep { target, off } => {
            let mut client = Client::connect(true)?;
            let info = find(&mut client, &target)?;
            client.require(fr_core::protocol::CAP_TERM_SLEEP)?;
            client.call(m::SESSION_SET, json!({ "id": info.term, "no_sleep": !off }))?;
            Ok(())
        }
        SessionCmd::AutoContinue { target, off } => {
            let mut client = Client::connect(true)?;
            let info = find(&mut client, &target)?;
            client.require(fr_core::protocol::CAP_GO_ON)?;
            let ask = agent::GoOn {
                id: info.term,
                on: !off,
            };
            client.call(m::CHAT_GO_ON, json!(ask))?;
            Ok(())
        }
        SessionCmd::Archive { target, name } => {
            let mut client = Client::connect(true)?;
            let info = find(&mut client, &target)?;
            // 归档后会话就结束了：和 close 一样要确认
            let impact = [format!(
                "  {}  {}  {}",
                info.term,
                name_of(&info),
                shown(&info.cwd, &client.hello.home)
            )];
            let question = tf!("归档并结束 {term}？", term = info.term);
            out::confirm(ctx, &impact, &question)?;
            let name = name.unwrap_or_default();
            let result =
                client.call(m::SESSION_ARCHIVE, json!({ "id": info.term, "name": name }))?;
            // 没说过话的对话会话：结束了，没有可存的，回 `{}`（和桌面端一样当没有归档）
            if result.get("id").is_none() {
                return match (ctx.json, ctx.quiet) {
                    (true, _) => out::json(&json!({ "term": info.term, "archive": null })),
                    (_, true) => Ok(()),
                    _ => {
                        outln!(
                            "{}",
                            tf!("已结束 {term}，对话为空，未归档", term = info.term)
                        );
                        Ok(())
                    }
                };
            }
            let archived: Archived =
                serde_json::from_value(result).context(tr("常驻进程返回的结果格式错误"))?;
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

/// 连着对话；休眠的看里面那个程序的对话读不读得出。
fn talks(info: &TermInfo) -> bool {
    info.talk.is_some() || (info.slept.as_ref()).is_some_and(|slept| slept.talk().is_some())
}

/// 会话的种类：连着对话的终端算对话会话。
pub(super) fn kind_of(info: &TermInfo) -> KindArg {
    match info.kind {
        SessionKind::Ssh => KindArg::Ssh,
        SessionKind::Terminal if talks(info) => KindArg::Chat,
        SessionKind::Terminal => KindArg::Terminal,
    }
}

fn kind_label(info: &TermInfo) -> &'static str {
    match kind_of(info) {
        KindArg::Terminal => tr("终端"),
        KindArg::Ssh => tr("SSH"),
        KindArg::Chat => tr("对话"),
    }
}

/// 现在怎么样：等待代理、运行中、已退出；连着对话的按对话的状态；SSH 按连到哪一步。
fn state_label(info: &TermInfo) -> String {
    if let Some(wait) = &info.wait {
        return tf!("等待代理 · {proxy}", proxy = wait.proxy.as_str());
    }
    if let Some(slept) = &info.slept {
        return match (slept.waking, &slept.failed) {
            (true, _) => tr("正在恢复").into(),
            (false, Some(_)) => tr("恢复失败").into(),
            (false, None) => tr("已休眠").into(),
        };
    }
    // 和会话页同一个词
    if !info.alive {
        return tr("已退出").into();
    }
    if let Some(brief) = &info.talk {
        return chat_status(brief.status).into();
    }
    // AI 程序的钩子报着状态、自己往终端报着的：照它（和桌面端一样），不看进程还在不在
    if let Some(told) = info.told.as_ref().filter(|told| !told.needs().is_empty()) {
        return told.needs().into();
    }
    if let Some(hook) = info.hook {
        return hook_label(hook).into();
    }
    match &info.ssh {
        Some(ssh) if ssh.connected => tr("已连接").into(),
        Some(ssh) if ssh.reason.is_some() => tr("连接失败").into(),
        Some(_) => tr("正在连接").into(),
        None if info.programs.as_ref().is_some_and(|list| !list.is_empty()) => tr("运行中").into(),
        None => tr("空闲").into(),
    }
}

/// AI 程序报的状态：在干的是运行中，等确认的、一轮做完等人说话的分开写。
fn hook_label(hook: HookState) -> &'static str {
    match hook {
        HookState::Working => tr("运行中"),
        HookState::Asking => tr("等待确认"),
        HookState::Done => tr("待查看"),
        HookState::Ready => tr("空闲"),
    }
}

fn chat_status(status: Status) -> &'static str {
    match status {
        Status::Starting => tr("正在启动…"),
        Status::Idle => tr("空闲"),
        Status::Running => tr("运行中"),
        Status::Waiting => tr("等待确认"),
        Status::Stopped => tr("已停止"),
        Status::Failed | Status::Unsent => status.stuck().unwrap_or_default(),
        Status::Other => "",
    }
}

/// 没能开始（[`Status::stuck`]）：`error` 是程序最后写的几行、没交成的原因。
fn stuck(status: Status, error: &str) -> anyhow::Error {
    out::failed(match (status, error) {
        (Status::Unsent, error) => tf!("首条消息未发送：{error}", error),
        (_, "") => tr("程序启动失败").to_string(),
        (_, error) => tf!("程序启动失败：{error}", error),
    })
}

/// 列表里写的名字，和桌面端的一样。
fn name_of(info: &TermInfo) -> String {
    fr_core::session_name::shown(info)
}

/// 主目录写成 `~`，按办事的那台主机的规矩（见 [`fr_core::dir::tilde`]）：Windows 上主目录报的是
/// 正斜杠、会话的目录是反斜杠，两种都认，不分大小写；别的系统上分大小写。
pub fn shown(path: &str, home: &str) -> String {
    let windows = client::remote().map_or(cfg!(windows), |remote| remote.windows);
    fr_core::dir::tilde(path, home, windows)
}

pub fn list_sessions(client: &mut Client) -> Result<Vec<TermInfo>> {
    let listed = client.call(m::SESSION_LIST, json!({}))?;
    let mut all: Vec<TermInfo> = serde_json::from_value(listed["items"].clone())
        .context(tr("常驻进程返回的结果格式错误"))?;
    // 按编号的数排：t2 在 t10 前面
    all.sort_by_key(|info| id_order(&info.term));
    Ok(all)
}

fn id_order(id: &str) -> (String, u64) {
    let digits = id.trim_start_matches(|c: char| !c.is_ascii_digit());
    let prefix = &id[..id.len() - digits.len()];
    (prefix.to_string(), digits.parse().unwrap_or(u64::MAX))
}

/// 终端里的 `KUAI_TERM`：这台电脑上的会话（带 `--host` 的在解析完命令行时就拦下了）。
fn current_term() -> Result<String> {
    std::env::var("KUAI_TERM")
        .ok()
        .filter(|term| !term.is_empty())
        .ok_or_else(|| out::usage(tr("仅可在 Kuai 打开的终端或对话会话中使用 --current")))
}

/// 照编号、会话名（键）、标题找会话。
pub fn pick<'a>(all: &'a [TermInfo], query: &str) -> Result<&'a TermInfo> {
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

/// 照编号或名称找。
pub fn named(client: &mut Client, query: &str) -> Result<TermInfo> {
    let query = client.reach(query)?;
    let all = list_sessions(client)?;
    pick(&all, &query).cloned()
}

/// `session send --reply`、`--note`：以当前会话的名义发给另一个会话（见 [`fr_core::mail`]）。
fn mail(ctx: &Ctx, to: String, text: String, reply: bool) -> Result<()> {
    use fr_core::session_no;
    if client::target().is_some() {
        return Err(out::usage(tr(
            "--reply、--note 不能与 --host 同用，请使用会话号",
        )));
    }
    let from = current_term()
        .map_err(|_| out::usage(tr("--reply、--note 仅可在 Kuai 打开的对话会话中使用")))?;
    let mut client = Client::connect(true)?;
    client.require(fr_core::protocol::CAP_MAIL)?;
    // 本机的可以只写编号、名称
    let to = match session_no::split(&to) {
        Some(_) => to,
        None => {
            let term = named(&mut client, &to)?.term;
            session_no::full(&client.hello.codes, &term).unwrap_or(term)
        }
    };
    let ask = fr_core::mail::Send {
        from,
        to,
        text,
        reply,
    };
    let sent: fr_core::mail::Sent = client.call_as(m::MAIL_SEND, json!(ask))?;
    if ctx.json {
        return out::json(&sent);
    }
    if ctx.quiet {
        return out::ids([sent.id.as_str()]);
    }
    let to = &sent.to;
    match (sent.delivered, reply) {
        (true, true) => outln!(
            "{}",
            tf!("已送达 {to}。它答完后，回复会送到当前会话", to = to)
        ),
        (true, false) => outln!("{}", tf!("已送达 {to}", to = to)),
        (false, _) => outln!("{}", tf!("{to} 所在的主机未连接，连接后送达", to = to)),
    }
    Ok(())
}

/// 几个会话一起办的：都要在同一台主机上。
fn reach_all(client: &mut Client, queries: Vec<String>) -> Result<Vec<String>> {
    let codes: std::collections::BTreeSet<String> = (queries.iter())
        .map(|query| fr_core::session_no::split(query).map_or_else(String::new, |(code, _)| code))
        .collect();
    if codes.len() > 1 {
        return Err(out::usage(tr("各会话须在同一台主机上")));
    }
    let Some((first, rest)) = queries.split_first() else {
        return Ok(queries);
    };
    let first = client.reach(first)?;
    let rest = rest.iter().map(|query| {
        fr_core::session_no::split(query)
            .map(|(_, term)| term)
            .or_else(|| fr_core::session_no::plain(query))
            .unwrap_or_else(|| query.clone())
    });
    Ok(std::iter::once(first).chain(rest).collect())
}

/// 既给了会话又加了 `--current`：不猜用哪个（关错会话收不回）。
fn both_targets() -> anyhow::Error {
    out::usage(tr("无法同时指定会话和 --current"))
}

fn find(client: &mut Client, target: &SessionTarget) -> Result<TermInfo> {
    let query = match (&target.session, target.current) {
        (Some(_), true) => return Err(both_targets()),
        (None, true) => current_term()?,
        (Some(query), false) => client.reach(query)?,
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

/// 列表的 JSON：`number` 是会话号（主机编号 `codes`）；时刻写成 RFC 3339；另带在做什么、里面是哪个 AI 程序（和给插件的一样）。
fn session_json(info: &TermInfo, codes: &[String]) -> Value {
    let mut value = serde_json::to_value(info).unwrap_or_default();
    if let Some(object) = value.as_object_mut() {
        let started = out::now().saturating_sub(info.age);
        object.insert("started_at".into(), json!(out::rfc3339(started)));
        if let Some(number) = fr_core::session_no::full(codes, &info.term) {
            object.insert("number".into(), json!(number));
        }
        object.insert("state".into(), json!(session_state::doing(info)));
        object.insert("program".into(), json!(session_state::program_in(info)));
    }
    out::times(&mut value, &["slept.at", "ssh.since"], &["wait.since"]);
    value
}

/// `kuai session search`：一页可能是空的、后面还有，要到够了为止。
fn search(ctx: &Ctx, args: SessionSearch) -> Result<()> {
    let mut client = Client::connect(true)?;
    let mut ask = Ask {
        query: args.query,
        programs: args.programs,
        limit: args.limit.max(1),
        cursor: args.cursor,
    };
    let mut all = Found::default();
    loop {
        let found: Found = client.call_as(talk_search::METHOD, json!(ask))?;
        if let Some(unknown) = (ask.programs.iter()).find(|id| !found.programs.contains(id)) {
            let message = tf!("无法搜索 {program} 的对话", program = unknown);
            return Err(out::failed(message));
        }
        all.talks.extend(found.talks);
        (all.cursor, all.failed) = (found.cursor, found.failed);
        ask.limit = args.limit.max(1).saturating_sub(all.talks.len());
        if all.cursor.is_none() || ask.limit == 0 {
            break;
        }
        ask.cursor = all.cursor.clone();
    }
    // 慢的那家晚一页才到
    all.talks
        .sort_by_key(|talk| std::cmp::Reverse(talk.updated));
    let label = |id: &str| Program::by_id(id).map_or(id.to_string(), |one| one.label().to_string());
    if ctx.json {
        let mut value = json!(all);
        if let Some(object) = value.as_object_mut() {
            object.remove("programs");
        }
        for talk in value["talks"].as_array_mut().into_iter().flatten() {
            out::times(talk, &[], &["updated"]);
        }
        out::json(&value)?;
    } else if ctx.quiet {
        out::ids(all.talks.iter().map(|talk| talk.conversation.as_str()))?;
    } else {
        for (nth, talk) in all.talks.iter().enumerate() {
            if nth > 0 {
                outln!();
            }
            let at = match (&talk.session, &talk.archive) {
                (Some(term), _) => tf!("会话 {term}", term),
                (_, Some(id)) => tf!("归档 {id}", id),
                _ => talk.conversation.clone(),
            };
            let about = [
                label(&talk.program),
                shown(&talk.cwd, &client.hello.home),
                out::local(talk.updated / 1000),
                at,
            ];
            outln!("{}", talk.title);
            outln!("  {}", about.join(" · "));
            for hit in &talk.hits {
                match hit.role {
                    Role::User => outln!("  > {}", hit.text),
                    Role::Assistant => outln!("    {}", hit.text),
                }
            }
            if talk.more > 0 {
                outln!("    {}", tf!("另有 {n} 条", n = talk.more));
            }
        }
        if all.talks.is_empty() && all.failed.is_empty() {
            errln!("{}", tr("未找到匹配的对话"));
        } else if all.cursor.is_some() {
            errln!("{}", tr("还有更多：加大 -n"));
        }
    }
    let failed: Vec<String> = (all.failed.iter())
        .map(|(program, reason)| {
            let program = label(program);
            tf!("无法搜索 {program} 的对话：{reason}", program, reason)
        })
        .collect();
    match all.talks.is_empty() && !failed.is_empty() {
        true => Err(out::failed(failed.join("\n"))),
        false => {
            failed.iter().for_each(|line| errln!("{line}"));
            Ok(())
        }
    }
}

fn list(ctx: &Ctx, args: SessionList) -> Result<()> {
    let mut client = Client::connect(true)?;
    let windows = client.windows();
    let home = client.hello.home.clone();
    let repo = match args.repo.as_deref() {
        Some(query) => {
            let store = client.store()?;
            let is_dir = |full: &str| super::data::is_dir(&mut client, full);
            Some(super::data::repo_path(&store, query, windows, is_dir)?)
        }
        None => None,
    };
    let wanted = |info: &TermInfo| {
        args.kind.is_none_or(|want| want == kind_of(info))
            && repo
                .as_deref()
                .is_none_or(|repo| in_repo(info, repo, windows))
    };
    let codes = client.hello.codes.clone();
    let print = |list: &[TermInfo]| -> Result<()> {
        let list: Vec<&TermInfo> = list.iter().filter(|info| wanted(info)).collect();
        if ctx.json {
            let items: Vec<Value> = (list.iter())
                .map(|info| session_json(info, &codes))
                .collect();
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
                kind_label(info).into(),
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
                serde_json::from_value(result).context(tr("常驻进程返回的结果格式错误"))?;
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
            out::raw().flush()?;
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

fn show(ctx: &Ctx, client: &Client, info: &TermInfo) -> Result<()> {
    if ctx.json {
        return out::json(&session_json(info, &client.hello.codes));
    }
    if ctx.quiet {
        return out::ids([info.term.as_str()]);
    }
    let home = &client.hello.home;
    let mut pairs = vec![
        (tr("编号"), info.term.clone()),
        (
            tr("会话号"),
            fr_core::session_no::full(&client.hello.codes, &info.term).unwrap_or_default(),
        ),
        (tr("种类"), kind_label(info).into()),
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
        if let Some(runner) = &start.runner {
            pairs.push((trc("字段", "运行环境"), runner.shown().to_string()));
        }
    }
    if let Some(programs) = &info.programs {
        pairs.push((tr("程序"), programs.join(tr("、"))));
    }
    if let Some(brief) = &info.talk {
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
        Some(query) => Some(named(&mut client, &query)?.term),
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
                serde_json::from_value(result).context(tr("常驻进程返回的结果格式错误"))?;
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
            out::raw().flush()?;
            Ok(true)
        },
    )
}

// ---------- term ----------

/// 当对话用（`raw`：用了只管终端的选项，照终端来）。
fn as_chat(info: &TermInfo, raw: bool) -> bool {
    talks(info) && !raw
}

/// 恢复好、认回对话以后，还没认回的再等这么久
const TALK_WAIT: Duration = Duration::from_secs(20);

/// 恢复休眠的对话，等到能接着说话；恢复失败报原因。
fn wake_chat(client: &mut Client, term: &str, until: Option<Instant>) -> Result<()> {
    client.call(m::TERM_WAKE, json!({ "id": term }))?;
    let mut woke: Option<Instant> = None;
    loop {
        std::thread::sleep(POLL);
        if until.is_some_and(|until| Instant::now() >= until) {
            return Err(out::failed(tr("等待超时：本轮尚未结束")));
        }
        let now: TermInfo = client.call_as(m::SESSION_GET, json!({ "id": term }))?;
        let Some(slept) = &now.slept else {
            let woke = *woke.get_or_insert_with(Instant::now);
            // 一直认不回的、又退出了的，交给发话的那一步报
            if now.talk.is_some() || !now.alive || woke.elapsed() >= TALK_WAIT {
                return Ok(());
            }
            continue;
        };
        if let Some(reason) = slept.failed.as_ref().filter(|_| !slept.waking) {
            return Err(out::failed(tf!("恢复终端失败：{reason}", reason = reason)));
        }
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
        // `outln!` 会把样式一起去掉
        false if ansi => {
            let _ = writeln!(out::stdout(), "{}", fr_core::printable::styled(text));
            Ok(())
        }
        false => {
            outln!("{text}");
            Ok(())
        }
    }
}

/// 断开键：终端报它的几种写法。
fn detach_keys(name: &str) -> Result<Vec<Vec<u8>>> {
    fr_core::keys::reports(name).map_err(|err| out::usage(err.to_string()))
}

fn place_of(bytes: &[u8], part: &[u8]) -> Option<usize> {
    bytes.windows(part.len()).position(|at| at == part)
}

/// 去掉 Windows 的伪终端一开头要终端换的按键格式：换了以后断开键认不出，断开了这个终端也改不回来。
fn plain_keys(mut bytes: &[u8]) -> Vec<u8> {
    const WIN32_INPUT: &[u8] = b"\x1b[?9001h";
    let mut out = Vec::with_capacity(bytes.len());
    while let Some(at) = place_of(bytes, WIN32_INPUT) {
        out.extend_from_slice(&bytes[..at]);
        bytes = &bytes[at + WIN32_INPUT.len()..];
    }
    out.extend_from_slice(bytes);
    out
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

/// 主机 `host` 上的预设：照编号或名称找。
pub fn find_preset(
    host: &str,
    store: &fr_core::store::Store,
    query: &str,
) -> Result<fr_core::preset::Preset> {
    let presets = fr_core::preset::resolved(host, store);
    out::resolve(&presets, query, trc("对象", "预设"), |preset| {
        (&preset.id, &preset.name)
    })
    .cloned()
}

/// 新会话的名字：这个目录还没用过的最小序号（和桌面端一样从 1 起）。
fn free_key(client: &mut Client, cwd: &str) -> Result<String> {
    free_key_except(client, cwd, &[])
}

/// 同 [`free_key`]，`taken` 里的也当用过了（刚被同时新建的别人抢走的）。
fn free_key_except(client: &mut Client, cwd: &str, taken: &[String]) -> Result<String> {
    let mut keys: Vec<String> = list_sessions(client)?
        .into_iter()
        .map(|info| info.key)
        .collect();
    keys.extend(taken.iter().cloned());
    Ok(crate::tasks::free_key(&keys, cwd, 1))
}

/// 名字被同时新建的别人抢走时，最多换几次
const KEY_TRIES: usize = 5;

fn term_new(ctx: &Ctx, args: SessionNew) -> Result<()> {
    if args.text.is_some() && args.preset.is_none() {
        return Err(out::usage(tr(
            "终端要运行的命令写在 -- 之后；新建对话会话请加 --chat",
        )));
    }
    let mut client = Client::connect(true)?;
    let cwd = absolute(args.cwd.as_deref().unwrap_or("."));
    // 程序和参数（多于一项）：交给常驻进程按它开的 shell 加引号；旧版的在这边照系统猜着加
    let argv = args.command.len() > 1
        && (client.hello.capabilities.iter()).any(|cap| cap == fr_core::protocol::CAP_TERM_ARGV);
    let (command, start) = match (&args.preset, args.command.is_empty()) {
        (Some(_), false) => return Err(out::usage(tr("无法同时使用 --preset 和命令"))),
        (Some(query), true) => {
            let store = client.store()?;
            // 只写 `--preset`：主机的默认预设（桌面「新终端」运行的那个）
            let preset = match query.is_empty() {
                false => find_preset(&client.hello.machine, &store, query)?,
                true => {
                    let list = fr_core::preset::resolved(&client.hello.machine, &store);
                    let default = fr_core::preset::default_in(&list, &store.preset_default);
                    let none = || out::usage(tr("未设置默认预设"));
                    default.cloned().ok_or_else(none)?
                }
            };
            let launch = preset_launch(&client.hello.machine, &preset, &args)?;
            let start = SessionStart {
                command: launch.command.clone(),
                ..SessionStart::of(&preset)
            };
            (Some(launch), Some(start))
        }
        (None, false) if argv => (None, None),
        (None, false) => (
            Some(typed(command_line(&args.command, client.windows()))),
            None,
        ),
        (None, true) => (None, None),
    };
    // 给了 `--runner` 的照它，没给的照预设
    let vars = start.is_some();
    let start = match (&args.runner, start) {
        (None, start) => start,
        (Some(_), None) if command.is_none() && !argv => {
            return Err(out::usage(tr(
                "使用 --runner 时须指定 --preset 或要运行的命令",
            )));
        }
        (Some(text), start) => {
            let picked = super::pick::runner(&mut client, text, &args.with)?;
            let own = || SessionStart::command(&command_line(&args.command, client.windows()));
            Some(SessionStart {
                runner: fr_core::runners::chosen(Some(&picked), None),
                ..start.unwrap_or_else(own)
            })
        }
    };
    // 预设里的仓库变量由常驻进程照目录的仓库换
    let launch = command.map(|launch| TermLaunch {
        launch,
        prompt: args.text.clone().unwrap_or_default().trim().to_string(),
        repo_vars: vars,
    });
    let (cols, rows) = super::tty::size().unwrap_or((120, 30));
    let worktree = new_worktree(&mut client, args.worktree.clone(), args.remote)?;
    let argv = match argv {
        true => args.command.clone(),
        false => Vec::new(),
    };
    let mut params = json!({
        "cwd": cwd, "cols": cols, "rows": rows, "launch": launch, "start": start,
        "name": args.name.unwrap_or_default(), "worktree": worktree, "argv": argv,
        "shell": shell_words(&mut client, args.shell.as_deref())?, "quiet": true,
    });
    // 同一个名字的会话已经有了，kuaid 接上它、回 created 为假（别的 kuai 同时在这个目录新建，
    // 挑中了同一个名字）：那不是这次新建的，换一个名字再开
    let mut taken = Vec::new();
    let opened = loop {
        let key = free_key_except(&mut client, &cwd, &taken)?;
        params["key"] = json!(key);
        let opened = open_detached(&mut client, m::TERM_OPEN, params.clone())?;
        if opened.created {
            break opened;
        }
        taken.push(key);
        if taken.len() >= KEY_TRIES {
            return Err(out::failed(tr("新建终端失败：会话名称冲突，请重试")));
        }
    };
    if args.attach {
        return attach(
            &mut client,
            m::TERM_ATTACH,
            json!({ "term": opened.term }),
            false,
            &detach_keys("Ctrl+]")?,
        );
    }
    report_opened(ctx, &opened.term)
}

/// 只输入这条命令。
fn typed(command: String) -> Launch {
    Launch {
        command,
        prompt: PromptVia::Paste,
        prompt_flag: String::new(),
        exits: false,
    }
}

/// 主机 `host` 上的预设开成终端的命令：`--model`、`--effort`、第一句话照程序的参数表加（和各端新建会话选「终端」一样）。
fn preset_launch(
    host: &str,
    preset: &fr_core::preset::Preset,
    args: &SessionNew,
) -> Result<Launch> {
    let command = preset.run();
    let model = args.model.as_deref().unwrap_or_default();
    let effort = args.effort.as_deref().unwrap_or_default();
    let picks = !model.is_empty() || !effort.is_empty();
    let speaks = (args.text.as_deref()).is_some_and(|text| !text.trim().is_empty());
    if !picks && !speaks {
        return Ok(typed(command));
    }
    let name = preset.name.as_str();
    if speaks && preset.program().is_none() {
        return Err(out::usage(tf!(
            "预设「{name}」运行的不是 AI 程序，无法发送首条消息",
            name
        )));
    }
    let program = Program::with_args_on(host, &command);
    if picks && !program.is_some_and(|program| program.term_model()) {
        return Err(out::usage(tf!(
            "预设「{name}」开成终端时无法指定模型",
            name
        )));
    }
    let effort = match program.and_then(|program| program.effort_in_model(model)) {
        Some(_) => "",
        None => effort,
    };
    Ok(fr_core::task::compose(
        &command,
        program,
        model,
        effort,
        fr_core::task::Confirm::default(),
    ))
}

/// `--worktree`：新开工作树（常驻进程要认得）。
fn new_worktree(
    client: &mut Client,
    branch: Option<String>,
    remote: bool,
) -> Result<Option<fr_core::worktree::NewWorktree>> {
    let Some(branch) = branch else {
        return Ok(None);
    };
    client.require(fr_core::protocol::CAP_WORKTREE)?;
    let base = match remote {
        true => fr_core::tasks::WorktreeBase::Remote,
        false => fr_core::tasks::WorktreeBase::Head,
    };
    Ok(Some(fr_core::worktree::NewWorktree { branch, base }))
}

/// `--shell`：程序和参数；没给的是空的，由常驻进程定。
fn shell_words(client: &mut Client, wanted: Option<&str>) -> Result<Vec<String>> {
    let Some(wanted) = wanted else {
        return Ok(Vec::new());
    };
    client.require(fr_core::protocol::CAP_SHELLS)?;
    let found: Shells = client.call_as(fr_core::shell::LIST, json!({}))?;
    if let Some(shell) = found.shells.into_iter().find(|shell| shell.id == wanted) {
        let mut words = vec![shell.program.to_string_lossy().into_owned()];
        words.extend(shell.args);
        return Ok(words);
    }
    if !wanted.contains(['/', '\\']) {
        return Err(out::usage(tf!(
            "未找到 shell：{shell}。可用的见 kuai session shells。",
            shell = wanted
        )));
    }
    let args = fr_core::task::Shell::of_program(&client.hello.machine, wanted)
        .map(|shell| shell.def().args.clone())
        .unwrap_or_default();
    Ok(std::iter::once(wanted.to_string()).chain(args).collect())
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
    opened.context(tr("常驻进程返回的结果格式错误"))
}

/// SSH 会话：连上目标主机（要密码就在终端里问）再断开，会话留着。
pub fn ssh_connect(
    ctx: &Ctx,
    client: &mut Client,
    host_id: &str,
    attach_after: bool,
) -> Result<()> {
    let keys: Vec<String> = (list_sessions(client)?.into_iter())
        .map(|info| info.key)
        .collect();
    let (cols, rows) = super::tty::size().unwrap_or((120, 30));
    let mut params = json!({
        "host": host_id, "key": ssh_key(host_id, &keys), "cols": cols, "rows": rows,
    });
    if attach_after {
        return attach(client, m::SSH_OPEN, params, false, &detach_keys("Ctrl+]")?);
    }
    params["quiet"] = json!(true);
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

/// 主机 `host_id` 的下一个 SSH 会话的名字：同桌面端（第 1 个就是 `ssh/<id>`，之后加分隔符和序号，
/// 见 [`fr_core::task::term_key`]），桌面的终端列表里认得出是哪台主机的。`keys` 是已有会话的名字。
fn ssh_key(host_id: &str, keys: &[String]) -> String {
    let path = format!("{}{host_id}", fr_core::protocol::SSH_KEY);
    let used: Vec<u32> = (keys.iter())
        .map(|key| fr_core::session_name::split_key(key))
        .filter(|(at, _)| *at == path)
        .map(|(_, number)| number)
        .collect();
    let number = (1..).find(|n| !used.contains(n)).unwrap_or(1);
    fr_core::task::term_key(&path, number)
}

/// 接入终端：按键原样送过去，输出原样写到这个终端；按断开键或者程序结束时回来。
/// 用备用屏，断开后还原原来的画面。新开的 SSH 会话登录上了才换过去：之前在原来的画面上问密码，
/// 按 Ctrl+C 停下。
fn attach(
    client: &mut Client,
    method: &str,
    mut params: Value,
    read_only: bool,
    detach: &[Vec<u8>],
) -> Result<()> {
    if !out::stdin_tty() || !out::stdout_tty() {
        return Err(out::usage(tr("接入需要交互式终端")));
    }
    let (cols, rows) = super::tty::size().unwrap_or((80, 24));
    if !read_only {
        params["cols"] = json!(cols);
        params["rows"] = json!(rows);
    }
    let id = client.send(method, params, &[])?;
    let login = method == m::SSH_OPEN;
    let mut raw = None;
    // 换过去以前的输出
    let mut early = Vec::new();
    let mut stdout = std::io::stdout();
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
            let ssh = result.get("ssh");
            let up = ssh.map_or(!login, |ssh| ssh["connected"] == true);
            if ssh.is_none()
                && term.is_empty()
                && let Ok(opened) = serde_json::from_value::<TermOpened>(result)
            {
                term = opened.term.clone();
                if let Some((first, rest)) = opened.restore.split_first() {
                    keep = *first;
                    skip = rest.iter().sum();
                }
            }
            if up && raw.is_none() && !term.is_empty() {
                raw = Some(super::tty::raw()?);
                stdout.write_all(b"\x1b[?1049h\x1b[H\x1b[2J")?;
                stdout.write_all(&std::mem::take(&mut early))?;
                stdout.flush()?;
                let input = (read_only, (cols, rows));
                start_input(&writer, id, &term, input, detach, &detached);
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
        let bytes = plain_keys(bytes);
        if raw.is_none() {
            early.extend(bytes);
            return Ok(true);
        }
        stdout.write_all(&bytes)?;
        stdout.flush()?;
        Ok(!detached.load(Ordering::Relaxed))
    });
    let up = raw.is_some();
    if up {
        // 还原这个终端：按键的报法、样式、光标、鼠标、括号粘贴、方向键模式，回到原来的画面
        let _ = stdout.write_all(
            b"\x1b[>4m\x1b[0m\x1b[?25h\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?2004l\x1b[?1l\x1b>\x1b[?1049l",
        );
        let _ = stdout.flush();
    }
    drop(raw);
    // 按断开键时连接是这边关的，读消息报的错不算
    if !detached.load(Ordering::Relaxed) {
        result?;
    }
    match ended {
        Some(exit) if !up => {
            let reason = (exit.reason).unwrap_or_else(|| tr("连接已断开").into());
            anyhow::bail!("{}", tf!("连接失败：{reason}", reason = reason));
        }
        Some(exit) => {
            if let Some(reason) = &exit.reason {
                errln!("{reason}");
            }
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

/// 接上插件页面里的终端（`kuai plugin view`）：断开就是关了页面，程序也结束。
pub fn attach_view(client: &mut Client, term: &str) -> Result<()> {
    let params = json!({ "term": term });
    attach(
        client,
        m::TERM_ATTACH,
        params,
        false,
        &detach_keys("Ctrl+]")?,
    )
}

/// 接入以后：一个线程读按键送过去（看到断开键就取消接入），一个线程跟着窗口大小改。
fn start_input(
    writer: &super::client::Writer,
    stream: u64,
    term: &str,
    (read_only, size): (bool, (u16, u16)),
    detach: &[Vec<u8>],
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
            let at = detach.iter().filter_map(|key| place_of(keys, key)).min();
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
        let mut last = Some(size);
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

/// 程序（程序表里能开对话的编号：claude、codex、opencode）或能开成对话的预设：哪家、交给 kuaid 的
/// 命令（写程序编号时空着，用程序名）和运行环境（[`Preset::chat_runner`]）。
///
/// 预设优先：内置预设的编号就是程序编号（`claude`），用户改过它的命令（换了配置目录、可执行文件）时，
/// 和桌面端一样照改过的运行；没有这个预设才按程序编号（[`Preset::chat_program`]）。
///
/// [`Preset::chat_program`]: fr_core::preset::Preset::chat_program
/// [`Preset::chat_runner`]: fr_core::preset::Preset::chat_runner
fn resolve_program(
    client: &mut Client,
    query: &str,
) -> Result<(Program, String, Option<fr_core::runners::Picked>)> {
    let store = client.store()?;
    let host = client.hello.machine.as_str();
    let known = (fr_core::preset::resolved(host, &store).iter())
        .any(|preset| preset.id == query || preset.name.to_lowercase() == query.to_lowercase());
    if !known {
        let program = Program::by_id(&query.to_lowercase())
            .filter(|program| program.talks_on(host))
            .ok_or_else(|| out::usage(tf!("未找到程序或预设：{name}", name = query)))?;
        return Ok((program, String::new(), None));
    }
    let preset = find_preset(host, &store, query)?;
    let program = preset.chat_program(host).ok_or_else(|| {
        out::usage(tf!(
            "预设「{name}」运行的程序不能开成对话",
            name = preset.name.as_str()
        ))
    })?;
    Ok((program, preset.chat_command(), preset.chat_runner()))
}

/// `session new --chat`：程序（见 [`resolve_program`]）或能开成对话的预设。`--wait` 时首条消息
/// 在开好以后再发，等这一轮的回复（同 `send --wait`）；新会话的编号写在标准错误（`--json` 时是
/// 第一行）。
fn chat_new(ctx: &Ctx, args: SessionNew, program: &str) -> Result<()> {
    let limit = args.timeout.as_deref().map(out::parse_span).transpose()?;
    let text = args.text.unwrap_or_default();
    if args.wait && text.trim().is_empty() {
        return Err(out::usage(tr("使用 --wait 时须提供首条消息")));
    }
    let mut client = Client::connect(true)?;
    // 转交的开在原会话那台主机上：程序、预设也照那台的
    let source = (args.from.as_deref())
        .map(|query| client.reach(query))
        .transpose()?;
    let (agent, command, own) = resolve_program(&mut client, program)?;
    // 各程序支持的模式、速度档不一样（root 上 Claude 没有完全访问）：照程序报的核对
    let caps: Option<agent::Caps> = match args.mode.is_some() || args.tier.is_some() {
        true => {
            let ask = agent::CapsAsk {
                agent,
                command: command.clone(),
                ..Default::default()
            };
            Some(client.call_as(m::CHAT_CAPS, json!(ask))?)
        }
        false => None,
    };
    if let (Some(tier), Some(caps)) = (&args.tier, &caps) {
        check_tier(caps, args.model.as_deref(), tier)?;
    }
    let mode = match (args.mode, &caps) {
        (Some(mode), Some(caps)) => {
            let ids: Vec<&str> = caps.modes.iter().map(|mode| mode.id.as_str()).collect();
            if !ids.is_empty() && !ids.contains(&mode.id()) {
                return Err(out::usage(tf!(
                    "{program} 不支持权限模式 {mode}，可用：{modes}",
                    program = agent.label(),
                    mode = mode.id(),
                    modes = ids.join(", ")
                )));
            }
            mode.id().to_string()
        }
        _ => String::new(),
    };
    let from = match source.as_deref() {
        Some(query) => {
            client.require(fr_core::protocol::CAP_HANDOFF)?;
            let info = named(&mut client, query)?;
            if !talks(&info) {
                return Err(out::usage(tr("只能转交对话会话")));
            }
            Some(info)
        }
        None => None,
    };
    let cwd = match (args.cwd.as_deref(), &from) {
        (Some(cwd), _) => absolute(cwd),
        (None, Some(info)) => info.cwd.clone(),
        (None, None) => absolute("."),
    };
    let worktree = new_worktree(&mut client, args.worktree.clone(), args.remote)?;
    let open = agent::Open {
        agent,
        command,
        key: free_key(&mut client, &cwd)?,
        cwd,
        worktree,
        shell: shell_words(&mut client, args.shell.as_deref())?,
        from: from.map(|info| info.term).unwrap_or_default(),
        model: args.model.unwrap_or_default(),
        effort: args.effort.unwrap_or_default(),
        mode,
        tier: args.tier.clone().unwrap_or_default(),
        runner: match args.runner.as_deref() {
            Some(text) => Some(super::pick::runner(&mut client, text, &args.with)?),
            None => own,
        },
        // 由 kuaid 拿着：程序先问别的（信任文件夹），答完再交给它，不会丢
        text: text.clone(),
        ..agent::Open::default()
    };
    let opened: agent::Opened = client.call_as(m::CHAT_OPEN, json!(open))?;
    if let Some(name) = args.name.filter(|name| !name.is_empty()) {
        client.call(m::SESSION_SET, json!({ "id": opened.id, "name": name }))?;
    }
    if args.attach {
        return chat_follow(ctx, &mut client, &opened.id, None, None);
    }
    if args.wait {
        match ctx.json {
            true => out::json_line(&json!({ "term": opened.id }))?,
            false => errln!("{}", tf!("已新建 {term}", term = opened.id)),
        }
        return chat_follow(ctx, &mut client, &opened.id, Some(Say::First(text)), limit);
    }
    report_opened(ctx, &opened.id)
}

/// `--tier`：所选模型（没选是默认的那个）能用的速度档才行，标准（[`agent::TIER_STANDARD`]）都行。
/// 程序没报模型的不核对。
fn check_tier(caps: &agent::Caps, model: Option<&str>, tier: &str) -> Result<()> {
    let picked = match model {
        Some(id) => caps.models.iter().find(|item| item.id == id),
        None => caps.models.iter().find(|item| item.default),
    };
    let Some(picked) = picked else {
        return Ok(());
    };
    if tier == agent::TIER_STANDARD || picked.tiers.iter().any(|item| item.id == tier) {
        return Ok(());
    }
    let mut ids = vec![agent::TIER_STANDARD];
    ids.extend(picked.tiers.iter().map(|item| item.id.as_str()));
    Err(out::usage(tf!(
        "{model} 不支持速度档 {tier}，可用：{tiers}",
        model = picked.id.as_str(),
        tier = tier,
        tiers = ids.join(", ")
    )))
}

/// `kuai models`：程序在这台主机上可用的模型、思考深度、速度档和权限模式（四家都问对话接口）。
pub fn models(ctx: &Ctx, args: ModelsArgs) -> Result<()> {
    let mut client = Client::connect(true)?;
    let (agent, command, _) = resolve_program(&mut client, &args.program)?;
    let ask = agent::CapsAsk {
        agent,
        command,
        refresh: args.refresh,
        wait: true,
    };
    let caps: agent::Caps = client.call_as(m::CHAT_CAPS, json!(ask))?;
    if ctx.json {
        return out::json(&json!({ "models": caps.models, "modes": caps.modes }));
    }
    if ctx.quiet {
        return out::ids(caps.models.iter().map(|model| model.id.as_str()));
    }
    // 有速度档的（Claude 快速、Codex 的档位）多一列：`session new --tier` 用这里的编号
    let tiers = caps.models.iter().any(|model| !model.tiers.is_empty());
    let mut heads = vec![tr("模型"), tr("名称"), tr("思考深度")];
    if tiers {
        heads.push(tr("速度档"));
    }
    let mut table = Table::new(&heads).cap(1, 32);
    for model in &caps.models {
        let efforts: Vec<String> = (model.efforts.iter())
            .map(|effort| match *effort == model.effort {
                true => tf!("{effort}（默认）", effort = effort.as_str()),
                false => effort.clone(),
            })
            .collect();
        let id = match model.default {
            true => tf!("{model}（默认）", model = model.id.as_str()),
            false => model.id.clone(),
        };
        let mut row = vec![id, model.name.clone(), efforts.join(", ")];
        if tiers {
            let ids: Vec<&str> = model.tiers.iter().map(|tier| tier.id.as_str()).collect();
            row.push(ids.join(", "));
        }
        table.row(row);
    }
    table.print()?;
    let modes: Vec<String> = (caps.modes.iter())
        .map(|mode| match mode.default {
            true => tf!("{mode}（默认）", mode = mode.id.as_str()),
            false => mode.id.clone(),
        })
        .collect();
    if !modes.is_empty() {
        outln!();
        outln!("{}", tf!("权限模式：{modes}", modes = modes.join(", ")));
    }
    Ok(())
}

/// 对话会话的 `limit` 条：最近的，给了 `before` 是第 `before` 条之前的（往前翻页）。前面还有的在
/// 标准错误里说怎么接着读。休眠的读程序存的记录。
fn chat_history(
    ctx: &Ctx,
    client: &mut Client,
    info: &TermInfo,
    limit: usize,
    before: Option<usize>,
) -> Result<()> {
    let (method, last) = match info.slept {
        Some(_) => (m::TERM_TRANSCRIPT, 0),
        None => (m::CHAT_HISTORY, usize::MAX),
    };
    let ask = agent::HistoryAsk {
        id: info.term.clone(),
        before: before.unwrap_or(last),
        limit,
        ..Default::default()
    };
    let history: agent::History = client.call_as(method, json!(ask))?;
    if ctx.json {
        return out::json(&history);
    }
    let mut printer = Printer::default();
    for item in &history.items {
        printer.item(item);
    }
    printer.finish();
    if history.first > 0 && !ctx.quiet {
        errln!(
            "{}",
            tf!(
                "更早还有 {n} 条，加 --before {n} 继续读取",
                n = history.first
            )
        );
    }
    Ok(())
}

/// 说的是旁问（`/btw …`）：等它答完，写出答案。
fn aside_follow(ctx: &Ctx, client: &mut Client, id: &str, aside: &str) -> Result<()> {
    let watch = client.send(m::CHAT_WATCH, json!({ "id": id }), &[])?;
    let mut done = None;
    client.follow(watch, &mut |chunk: Chunk| {
        let Some(result) = chunk.result else {
            return Ok(!chunk.last);
        };
        let events: Vec<ChatEvent> =
            serde_json::from_value(result["events"].clone()).unwrap_or_default();
        for event in events {
            let info = match event {
                ChatEvent::Snapshot(shot) => shot.info,
                ChatEvent::Info(info) => *info,
                _ => continue,
            };
            let list = info.asides.unwrap_or_default().list;
            done = (list.into_iter()).find(|one| one.id == aside && !one.busy());
            if done.is_some() {
                return Ok(false);
            }
        }
        Ok(true)
    })?;
    let done = done.ok_or_else(|| out::failed(tr("会话已结束")))?;
    if ctx.json {
        return out::json(&done);
    }
    if !done.error.is_empty() {
        return Err(out::failed(&done.error));
    }
    outln!("{}", done.answer);
    Ok(())
}

/// 等哪句话的回复。
enum Say {
    /// 现在发
    Now(agent::Send),
    /// 新开的对话带着的首条消息
    First(String),
}

/// 跟着对话会话：回复逐字写出来，`--json` 时每件事原样一行。`send` 给了就先说这句话，等它所在的
/// 那一轮结束，只写这一轮里它之后的（`--json` 时也只给这些条）：程序等人确认时、到了 `limit` 时
/// 停下，退出码 1；没给就一直跟着，到 Ctrl+C。`limit` 从发出这句话算起：发送、订阅、等回复都算。
fn chat_follow(
    ctx: &Ctx,
    client: &mut Client,
    id: &str,
    send: Option<Say>,
    limit: Option<Duration>,
) -> Result<()> {
    let expired = deadline(&client.writer, limit.filter(|_| send.is_some()));
    let timed_out = || out::failed(tr("等待超时：本轮尚未结束"));
    let late = |err: anyhow::Error| match expired.load(Ordering::Relaxed) {
        true => timed_out(),
        false => err,
    };
    let mut wait = match &send {
        Some(Say::First(text)) => Some(Wait {
            first: true,
            ..Wait::new(String::new(), text.clone())
        }),
        Some(Say::Now(send)) => {
            let sent: agent::Sent = client.call_as(m::CHAT_SEND, json!(send)).map_err(late)?;
            if !sent.aside.is_empty() {
                return aside_follow(ctx, client, id, &sent.aside).map_err(late);
            }
            Some(Wait::new(sent.after, send.text.clone()))
        }
        None => None,
    };
    let stalled = wait.is_some().then(|| Stalled::watch(&client.writer));
    let mut follow = Follow::default();
    let watch = (client.send(m::CHAT_WATCH, json!({ "id": id }), &[])).map_err(late)?;
    let mut printer = Printer::default();
    let result = client.follow(watch, &mut |chunk: Chunk| {
        let Some(result) = chunk.result else {
            return Ok(!chunk.last);
        };
        let events: Vec<ChatEvent> =
            serde_json::from_value(result["events"].clone()).unwrap_or_default();
        for event in events {
            let going = match (wait.as_mut(), &stalled) {
                (Some(wait), Some(stalled)) => {
                    let going = wait.event(&event, ctx.json, &mut printer)?;
                    stalled.since(wait.idle);
                    going
                }
                _ => follow.event(&event, ctx.json, &mut printer)?,
            };
            if !going {
                return Ok(false);
            }
        }
        Ok(true)
    });
    printer.finish();
    if expired.load(Ordering::Relaxed) {
        return Err(timed_out());
    }
    if stalled.is_some_and(|stalled| stalled.given_up()) {
        return Err(out::failed(tr(
            "无法确认本轮是否已结束。请在 Kuai 中查看。",
        )));
    }
    result?;
    match wait {
        Some(wait) => wait.outcome(),
        None => follow.outcome(),
    }
}

/// 一直跟着（`attach`，不等回复）：每件事原样一行（`--json`），或者写成文字。
#[derive(Default)]
struct Follow {
    /// 说过「程序正在等待确认」了
    asked: bool,
    failure: Option<(Status, String)>,
}

impl Follow {
    fn event(&mut self, event: &ChatEvent, json: bool, printer: &mut Printer) -> Result<bool> {
        if json {
            out::json_line(event)?;
        }
        match event {
            ChatEvent::Snapshot(snapshot) => {
                if !json {
                    snapshot.items.iter().for_each(|item| printer.item(item));
                }
                self.status(snapshot.info.status, &snapshot.info.error);
            }
            ChatEvent::Info(info) => self.status(info.status, &info.error),
            ChatEvent::Item(item) if !json => printer.item(item),
            ChatEvent::Append { id, text } if !json => printer.append(id, text),
            ChatEvent::Ask(ask) if !json && !self.asked && !ask.later => {
                self.asked = true;
                printer.finish();
                errln!("{}", tr("程序正在等待确认。请在 Kuai 中处理。"));
            }
            _ => {}
        }
        Ok(true)
    }

    fn status(&mut self, status: Status, error: &str) {
        if status.stuck().is_some() {
            self.failure = Some((status, error.to_string()));
        }
    }

    fn outcome(self) -> Result<()> {
        match self.failure {
            Some((status, error)) => Err(stuck(status, &error)),
            None => Ok(()),
        }
    }
}

/// `send --wait` 时程序空闲着、记录里一直没有这一轮的结束：再等这么久就不等了
const END_WAIT: Duration = Duration::from_secs(30);

/// 看着 [`Wait::idle`]：空闲满 [`END_WAIT`] 关掉连接，卡在读上的马上回来。
struct Stalled {
    since: Arc<Mutex<Option<Instant>>>,
    given_up: Arc<AtomicBool>,
}

impl Stalled {
    fn watch(writer: &Writer) -> Stalled {
        let stalled = Stalled {
            since: Arc::default(),
            given_up: Arc::default(),
        };
        let (writer, since) = (writer.clone(), stalled.since.clone());
        let given_up = stalled.given_up.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(POLL);
                let since = *since.locked();
                if since.is_some_and(|since| since.elapsed() >= END_WAIT) {
                    given_up.store(true, Ordering::Relaxed);
                    writer.close();
                    return;
                }
            }
        });
        stalled
    }

    fn since(&self, idle: Option<Instant>) {
        *self.since.locked() = idle;
    }

    fn given_up(&self) -> bool {
        self.given_up.load(Ordering::Relaxed)
    }
}

/// 程序停下来等人回答的。
fn waits(ask: &agent::Ask) -> bool {
    !ask.later && !ask.unsure()
}

/// `send --wait`：认出刚说的那句话所在的一轮，只给这一轮里它之后的，等这一轮结束。别人同时说的话、
/// 排在前面的话的回复都不算。
struct Wait {
    /// 交之前对话里最后一句用户的话（`chat.send` 回的）：它和它前面的都不是
    after: String,
    text: String,
    /// 新开的对话的首条消息：记录里头一句用户的话就是它（转交的前面加了一段），它之前问的也要人答
    first: bool,
    /// 这句话的编号：在记录里出现、认出来以后才有
    id: String,
    /// 它在第几轮：交给程序以后才知道
    turn: Option<u32>,
    /// 认出它之前就有的条：插进正在干的一轮时，前面那些是别的话的回复
    before: HashSet<String>,
    /// 这一轮里写出去的条（逐字输出只接这些）
    shown: HashSet<String>,
    /// 这一轮怎么结束的
    end: Option<agent::TurnEnd>,
    /// 交给程序以后程序忙过
    busy: bool,
    /// 从什么时候起空闲着，还没读到这一轮的结束。空闲不等于结束：程序的钩子先报做完，记录里的那一条
    /// 晚一点才有；两次工具调用之间画面也会停一下
    idle: Option<Instant>,
    failure: Option<(Status, String)>,
    needs_answer: bool,
}

impl Wait {
    fn new(after: String, text: String) -> Wait {
        Wait {
            after,
            text,
            first: false,
            id: String::new(),
            turn: None,
            before: HashSet::new(),
            shown: HashSet::new(),
            end: None,
            busy: false,
            idle: None,
            failure: None,
            needs_answer: false,
        }
    }

    /// 处理一件事，返回还要不要接着等。
    fn event(&mut self, event: &ChatEvent, json: bool, printer: &mut Printer) -> Result<bool> {
        match event {
            ChatEvent::Snapshot(snapshot) => {
                if self.turn.is_none() {
                    // 到交之前的最后一句为止都是以前的（里面可能有一模一样的话）。那一句不在了：换了
                    // 对话，都是新的
                    let old = (snapshot.items.iter()).position(|item| item.id == self.after);
                    let old = old.map_or(0, |at| at + 1);
                    (self.before).extend(snapshot.items[..old].iter().map(|item| item.id.clone()));
                }
                for item in &snapshot.items {
                    self.item(item, json, printer)?;
                }
                if self.end.is_some() {
                    return Ok(false);
                }
                if self.ours() && snapshot.asks.iter().any(waits) {
                    self.needs_answer = true;
                    return Ok(false);
                }
                // 快照里的「出错」可能是以前的（这句话还排着、没交出去）
                let fresh = self.ours();
                Ok(self.status(snapshot.info.status, &snapshot.info.error, fresh))
            }
            ChatEvent::Info(info) => Ok(self.status(info.status, &info.error, true)),
            ChatEvent::Item(item) => {
                self.item(item, json, printer)?;
                Ok(self.end.is_none())
            }
            ChatEvent::Append { id, text } if self.shown.contains(id) => {
                match json {
                    true => out::json_line(event)?,
                    false => printer.append(id, text),
                }
                Ok(true)
            }
            // 这一轮里程序等人确认：停下，留给人。还没轮到这句话时的确认是前面那一轮的
            ChatEvent::Ask(ask) if self.ours() && waits(ask) => {
                self.needs_answer = true;
                Ok(false)
            }
            _ => Ok(true),
        }
    }

    /// 现在问的、出的错都算这句话的：轮到它了，或者它就是首条。
    fn ours(&self) -> bool {
        self.turn.is_some() || self.first
    }

    /// 是这句话：用户说的、原文一样（换行的写法、头尾的空白不算，交给程序时会去掉）。
    fn said(&self, item: &agent::Item) -> bool {
        let bare = |text: &str| text.replace("\r\n", "\n").trim().to_string();
        matches!(&item.body, Body::User { text, .. } if self.first || bare(text) == bare(&self.text))
    }

    fn item(&mut self, item: &agent::Item, json: bool, printer: &mut Printer) -> Result<()> {
        let Some(turn) = self.turn else {
            match !self.before.contains(&item.id) && self.said(item) {
                true => {
                    self.id = item.id.clone();
                    self.turn = Some(item.turn);
                }
                false => {
                    self.before.insert(item.id.clone());
                }
            }
            return Ok(());
        };
        if item.turn != turn || item.id == self.id || self.before.contains(&item.id) {
            return Ok(());
        }
        if let Body::Turn { outcome, .. } = item.body {
            self.end = Some(outcome);
        } else {
            self.shown.insert(item.id.clone());
        }
        match json {
            true => out::json_line(&ChatEvent::Item(Box::new(item.clone())))?,
            false => printer.item(item),
        }
        Ok(())
    }

    /// 会话的状态变了，返回还要不要接着等：出错了（`fresh`：是这句话说出以后的）、程序退出了不等。
    /// 空闲了接着等这一轮结束的那一条（见 [`Self::idle`]）。
    fn status(&mut self, status: Status, error: &str, fresh: bool) -> bool {
        if status.stuck().is_some() && fresh {
            self.failure = Some((status, error.to_string()));
            return false;
        }
        self.idle = match status {
            Status::Idle => self.idle.or_else(|| Some(Instant::now())),
            _ => None,
        };
        self.busy |= status.busy();
        status != Status::Stopped || !fresh
    }

    fn outcome(self) -> Result<()> {
        if self.needs_answer {
            return Err(out::failed(tr("程序正在等待确认。请在 Kuai 中处理。")));
        }
        if let Some((status, error)) = self.failure {
            return Err(stuck(status, &error));
        }
        match self.end {
            Some(agent::TurnEnd::Failed) => Err(out::failed(tr("本轮出错。"))),
            Some(agent::TurnEnd::Stopped) => Err(out::failed(tr("本轮已停止。"))),
            Some(_) => Ok(()),
            None if self.busy => Err(out::failed(tr("程序已结束"))),
            None => Err(out::failed(tr("会话已结束"))),
        }
    }
}

/// `--timeout`：到点关掉连接，卡在读上的马上回来。返回到点了没有。
fn deadline(writer: &Writer, limit: Option<Duration>) -> Arc<AtomicBool> {
    let expired = Arc::new(AtomicBool::new(false));
    if let Some(limit) = limit {
        let (writer, expired) = (writer.clone(), expired.clone());
        std::thread::spawn(move || {
            std::thread::sleep(limit);
            expired.store(true, Ordering::Relaxed);
            writer.close();
        });
    }
    expired
}

/// 终端的 `send --wait` 隔多久看一次
const POLL: Duration = Duration::from_millis(250);
/// shell 命令：除了 shell 没有别的程序、输出也停了这么久，算跑完了
const SETTLE: Duration = Duration::from_secs(1);
/// 给正在运行的程序（AI 程序、ssh、REPL）的输入：输出停了这么久，算它答完了
const QUIET: Duration = Duration::from_secs(5);
/// 送进去的那句的回显在多出来的头几行里找
const ECHO_LINES: usize = 200;
/// 刚开的终端：屏幕上有了字、停了这么久，算 shell 起来了
const READY_QUIET: Duration = Duration::from_millis(500);
/// 等 shell 起来最多等这么久（Windows 上 PowerShell 起得慢）
const READY_LIMIT: Duration = Duration::from_secs(20);
/// 开了这么久还没输出过的不是刚开的（常驻进程换过程序），不等
const FRESH_SECS: u64 = 30;

/// 刚开、屏幕上还没有字的终端，等 shell 画出提示符再送：不然 `--wait` 看它没动静，当成已经跑完。
/// 到了 `until` 不再等。
fn wait_ready(client: &mut Client, info: &TermInfo, until: Option<Instant>) -> Result<()> {
    if info.idle_ms.is_some() || info.age >= FRESH_SECS {
        return Ok(());
    }
    let started = Instant::now();
    while started.elapsed() < READY_LIMIT && until.is_none_or(|until| Instant::now() < until) {
        std::thread::sleep(POLL);
        let now = client.call_as::<TermInfo>(m::SESSION_GET, json!({ "id": info.term }))?;
        let settled = (now.idle_ms).is_some_and(|idle| Duration::from_millis(idle) >= READY_QUIET);
        if !now.alive || settled {
            break;
        }
    }
    Ok(())
}

/// 超时以后截取输出最多再用这么久：卡住的请求到这时断开
const GRACE: Duration = Duration::from_secs(3);

/// 终端的 `send --wait`：送进去，等跑完，输出这期间新增的内容。
///
/// 没有 shell 集成，靠进程和输出判断：送之前除了 shell 没有别的程序的（在提示符下，送的是命令），等
/// 命令起的程序都结束、输出停了 [`SETTLE`]，而且 shell 收下了它（见 [`taken`]，看不出来的等输出停了
/// [`QUIET`]）；送之前就有程序在跑的（AI 程序、ssh、REPL），是给它的输入，等输出停了 [`QUIET`]，或者
/// 它退出了。shell 内置命令（PowerShell 的 `Start-Sleep`）不起程序，没输出的满 [`QUIET`] 就算跑完。
/// 新增的内容：送之前、之后各截一份（含滚动历史），去掉之前就有的。
/// 休眠的终端：送进去的字等程序恢复好了才交给它，从恢复好起算；恢复失败报原因。
///
/// `limit` 从这里算起：等 shell 起来、截屏、送、等跑完都算；到点后截取输出最多再用 [`GRACE`]。
fn term_wait(
    ctx: &Ctx,
    client: &mut Client,
    info: &TermInfo,
    params: Value,
    limit: Option<Duration>,
) -> Result<()> {
    let until = limit.map(|limit| Instant::now() + limit);
    let late = || until.is_some_and(|until| Instant::now() >= until);
    let cut = deadline(&client.writer, limit.map(|limit| limit + GRACE));
    let cut_off = |err: anyhow::Error| match cut.load(Ordering::Relaxed) {
        true => out::failed(tr("等待超时：程序仍在运行")),
        false => err,
    };
    let term = info.term.as_str();
    let mut asleep = info.slept.is_some();
    let text = params["text"].as_str().unwrap_or_default().to_string();
    // 没回车的留在提示符后面，不会执行
    let entered = params["enter"] == true || text.ends_with(['\n', '\r']);
    let (before, busy) = (|| -> Result<_> {
        wait_ready(client, info, until)?;
        let before = all_lines(client, term)?;
        // 休眠的终端里是闲着的 AI 程序：送的是给它的输入
        let busy = asleep || !programs(client, term)?.is_empty();
        client.call(m::TERM_SEND, params)?;
        Ok((before, busy))
    })()
    .map_err(cut_off)?;
    // 从送进去（休眠的从恢复好）起算
    let mut since = Instant::now();
    // 连着几次看到除了 shell 没有别的程序
    let mut calm = 0;
    let expired = loop {
        std::thread::sleep(POLL);
        if late() {
            break true;
        }
        let now = match client.call_as::<TermInfo>(m::SESSION_GET, json!({ "id": term })) {
            Ok(now) => now,
            // 会话结束了
            Err(err)
                if fr_core::protocol::ApiError::code_of(&err)
                    == Some(fr_core::protocol::ErrorCode::NotFound) =>
            {
                break false;
            }
            Err(err) => return Err(cut_off(err)),
        };
        if !now.alive {
            break false;
        }
        if let Some(slept) = &now.slept {
            if let Some(reason) = &slept.failed {
                return Err(out::failed(tf!("恢复终端失败：{reason}", reason = reason)));
            }
            asleep = true;
            continue;
        }
        if asleep {
            asleep = false;
            since = Instant::now();
            calm = 0;
        }
        let quiet = Duration::from_millis(now.idle_ms.unwrap_or(u64::MAX));
        calm = match programs(client, term).map_err(cut_off)?.is_empty() {
            true => calm + 1,
            false => 0,
        };
        let long = quiet >= QUIET && since.elapsed() >= QUIET;
        let settled = calm >= 3 && quiet >= SETTLE && since.elapsed() >= SETTLE;
        let finished = settled && {
            // 电脑忙的时候 shell 一个字一个字回显，中间能停一两秒：停在半句上的不是跑完了
            long || !entered || {
                let after = all_lines(client, term).map_err(cut_off)?;
                // 清屏的回显也清掉了：比送之前还少，也是执行过了
                filled(&after) < filled(&before) || taken(new_lines(&before, &after), &text)
            }
        };
        let answered = busy && long;
        if finished || answered {
            break false;
        }
    };
    // 到点了连接还会在 GRACE 后断开：截不到就当没有新内容
    let after = all_lines(client, term).unwrap_or_default();
    let added = match after.is_empty() {
        true => &after[..],
        false => new_lines(&before, &after),
    };
    let end = (added.iter())
        .rposition(|line| !line.is_empty())
        .map_or(0, |last| last + 1);
    let text = added[..end].join("\n");
    match ctx.json {
        true => out::json(&json!({ "term": term, "text": text }))?,
        false => outln!("{text}"),
    }
    match expired || cut.load(Ordering::Relaxed) {
        true => Err(out::failed(tr("等待超时：程序仍在运行"))),
        false => Ok(()),
    }
}

/// 终端里除了 shell 还在跑的程序。
fn programs(client: &mut Client, term: &str) -> Result<Vec<String>> {
    let listed = client.call(m::TERM_PROGRAMS, json!({ "term": term }))?;
    Ok(serde_json::from_value(listed["items"].clone()).unwrap_or_default())
}

/// 终端的全部内容（滚动历史加屏幕），屏幕上的一行一个，去掉行尾的空格。自动折行的不接回：Python
/// 这类 REPL 用空格把行填满，会被当成折行，接回就把几行连成了一行。
fn all_lines(client: &mut Client, term: &str) -> Result<Vec<String>> {
    let params = json!({ "term": term, "area": "all" });
    let captured = client.call(m::TERM_CAPTURE, params)?;
    let text = captured["text"].as_str().unwrap_or_default();
    Ok(text
        .split('\n')
        .map(|line| line.trim_end().to_string())
        .collect())
}

/// 有字的有几行。
fn filled(lines: &[String]) -> usize {
    lines.iter().filter(|line| !line.is_empty()).count()
}

/// 送进去的 `text` 是不是被 shell 收下了：`added`（送了以后多出来的）里有整句的回显，后面又有了新的一
/// 行（输出、下一个提示符）。空白不比：自动折行的断在哪、行尾的空格去没去都不一定。
fn taken(added: &[String], text: &str) -> bool {
    let bare = |text: &str| -> String { text.chars().filter(|c| !c.is_whitespace()).collect() };
    // 几行的看最后一行：前面几行中间夹着续行的提示符
    let Some(last) = (text.lines().rev().map(bare)).find(|line| !line.is_empty()) else {
        return true;
    };
    let mut seen = String::new();
    for (at, line) in added.iter().take(ECHO_LINES).enumerate() {
        seen.push_str(&bare(line));
        if seen.contains(&last) {
            return added[at + 1..].iter().any(|line| !line.is_empty());
        }
    }
    // 多出来这么多行：回显的那一句已经滚出历史了
    added.len() > ECHO_LINES
}

/// `after` 里比 `before` 多出来的：从第一行变了的起（提示符后面跟上了命令；REPL、Claude Code 这类
/// 会重画光标附近的几行）。滚动历史满了会从头上丢行：试丢了几行后对上的，取对上最多的；一行都对
/// 不上（清了屏、输出比滚动历史还多）就全给。
fn new_lines<'a>(before: &[String], after: &'a [String]) -> &'a [String] {
    let mut kept = 0;
    for dropped in 0..before.len() {
        // 再往后丢，对上的也不会更多
        if before.len() - dropped <= kept {
            break;
        }
        let same = (before[dropped..].iter().zip(after))
            .take_while(|(old, new)| old == new)
            .count();
        kept = kept.max(same);
    }
    &after[kept..]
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
        // Claude 的命令是流式来的，头一版还没有内容：有了再写
        if matches!(&item.body, Body::Command { command, .. } if command.trim().is_empty()) {
            return;
        }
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
            Body::Noted { about, .. } => {
                outln!("· {}", tf!("已写入记忆：{about}", about = about.as_str()));
            }
            Body::Sent { text, files } => {
                if !text.is_empty() {
                    outln!("{text}");
                }
                for file in files {
                    outln!("· {}", file.path);
                }
            }
            Body::Error { .. } => {
                outln!("{}", tf!("出错：{text}", text = item.body.said().trim()));
            }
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

/// 导出一个会话（`term` 是会话的编号，归档、任务的一次运行带前缀）的对话：写进文件，没给的写到标准输出。
pub(super) fn export(
    ctx: &Ctx,
    client: &mut Client,
    term: &str,
    format: Option<String>,
    output: Option<std::path::PathBuf>,
) -> Result<()> {
    let ask = json!({ "id": term, "format": format.unwrap_or_default() });
    let done: fr_core::export::Exported = client.call_as(fr_core::export::METHOD, ask)?;
    let Some(path) = output else {
        if ctx.json {
            return out::json(&done);
        }
        use std::io::Write as _;
        let mut stdout = out::raw();
        stdout.write_all(done.text.as_bytes())?;
        stdout.flush()?;
        return Ok(());
    };
    let file = match path.is_dir() {
        true => path.join(&done.name),
        false => path,
    };
    out::overwrite(ctx, &file)?;
    std::fs::write(&file, done.text.as_bytes())
        .with_context(|| tf!("无法写入 {path}", path = file.display()))?;
    if ctx.json {
        return out::json(&json!({ "file": file.to_string_lossy() }));
    }
    if !ctx.quiet {
        outln!("{}", tf!("已导出到 {path}", path = file.display()));
    }
    Ok(())
}

// ---------- archive ----------

pub fn archive(ctx: &Ctx, cmd: ArchiveCmd) -> Result<()> {
    let mut client = Client::connect(true)?;
    let list: Vec<Archived> = {
        let listed = client.call(m::ARCHIVE_LIST, json!({}))?;
        serde_json::from_value(listed["items"].clone()).context(tr("常驻进程返回的结果格式错误"))?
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
                out::raw_only(ctx)?;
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
        ArchiveCmd::Export {
            archive,
            format,
            output,
        } => {
            let item = find(&archive)?;
            let term = format!("{}{}", fr_core::protocol::ARCHIVE_TERM, item.id);
            export(ctx, &mut client, &term, format, output)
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
            out::confirm(ctx, &impact, &tf!("删除 {n} 条归档？", n = picked.len()))?;
            for item in &picked {
                client.call(m::ARCHIVE_DELETE, json!({ "id": item.id }))?;
            }
            Ok(())
        }
    }
}

/// 归档叫什么，同各端的归档页（没从预设开的照内置的预设认程序）。
fn archive_name(item: &Archived) -> String {
    fr_core::session_name::archived(item, &[])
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

    fn item(id: &str, turn: u32, body: Body) -> agent::Item {
        agent::Item {
            id: id.into(),
            turn,
            body,
            ..Default::default()
        }
    }

    fn user(id: &str, turn: u32, text: &str) -> agent::Item {
        let body = Body::User {
            text: text.into(),
            images: Vec::new(),
        };
        item(id, turn, body)
    }

    fn reply(id: &str, turn: u32) -> agent::Item {
        item(id, turn, Body::Assistant { text: "ok".into() })
    }

    fn turn_end(id: &str, turn: u32, outcome: agent::TurnEnd) -> agent::Item {
        item(id, turn, Body::Turn { ms: 1, outcome })
    }

    fn info(status: Status, queued: &[(&str, &str)]) -> agent::Info {
        agent::Info {
            status,
            queued: (queued.iter())
                .map(|(id, text)| agent::Queued {
                    id: id.to_string(),
                    text: text.to_string(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    fn ask() -> ChatEvent {
        let kind = agent::AskKind::Plan {
            text: String::new(),
            choices: Vec::new(),
        };
        ChatEvent::Ask(Box::new(agent::Ask {
            id: "q1".into(),
            item: String::new(),
            what: None,
            later: false,
            screen: None,
            kind,
        }))
    }

    fn snapshot(info: agent::Info, items: Vec<agent::Item>) -> ChatEvent {
        ChatEvent::Snapshot(Box::new(agent::Snapshot {
            info,
            items,
            ..Default::default()
        }))
    }

    /// 依次处理，返回停在第几件（没停是 None）。
    fn run(wait: &mut Wait, events: Vec<ChatEvent>) -> Option<usize> {
        let mut printer = Printer::default();
        (events.iter()).position(|event| !wait.event(event, true, &mut printer).unwrap())
    }

    #[test]
    fn 等回复_认出自己那一轮_前面排着的回复和别人插的话不算() {
        let mut wait = Wait::new("u5".into(), "我的".into());
        let events = vec![
            // 别人的话正在干，我的还排着；快照里有同样原文的旧话
            snapshot(
                info(Status::Running, &[("u9", "我的")]),
                vec![
                    user("u1", 1, "我的"),
                    turn_end("k1", 1, agent::TurnEnd::Done),
                    user("u5", 2, "别人的"),
                ],
            ),
            ChatEvent::Item(Box::new(reply("r1", 2))),
            // 前一轮里的确认不是我的
            ask(),
            ChatEvent::Item(Box::new(turn_end("k2", 2, agent::TurnEnd::Done))),
            ChatEvent::Info(Box::new(info(Status::Idle, &[("u9", "我的")]))),
            ChatEvent::Item(Box::new(user("u9", 3, "我的"))),
            ChatEvent::Info(Box::new(info(Status::Running, &[]))),
            ChatEvent::Item(Box::new(reply("r2", 3))),
            ChatEvent::Append {
                id: "r2".into(),
                text: "!".into(),
            },
            // 别人的旧条更新了：不算
            ChatEvent::Item(Box::new(reply("r1", 2))),
            ChatEvent::Item(Box::new(turn_end("k3", 3, agent::TurnEnd::Done))),
            ChatEvent::Item(Box::new(reply("r3", 4))),
        ];
        assert_eq!(run(&mut wait, events), Some(10));
        assert_eq!(wait.turn, Some(3));
        assert_eq!(wait.shown, HashSet::from(["r2".to_string()]));
        assert!(wait.outcome().is_ok());
    }

    #[test]
    fn 等回复_插进正在干的一轮_只给自己之后的() {
        let mut wait = Wait::new("u5".into(), "插一句".into());
        let events = vec![
            snapshot(
                info(Status::Running, &[]),
                vec![
                    user("u5", 2, "先说的"),
                    reply("r1", 2),
                    user("u9", 2, "插一句"),
                    reply("r2", 2),
                ],
            ),
            ChatEvent::Item(Box::new(reply("r1", 2))),
            ChatEvent::Item(Box::new(turn_end("k2", 2, agent::TurnEnd::Failed))),
        ];
        assert_eq!(run(&mut wait, events), Some(2));
        assert_eq!(wait.shown, HashSet::from(["r2".to_string()]));
        assert!(wait.outcome().is_err(), "这一轮出错");
    }

    #[test]
    fn 等回复_连着说一样的话_不认成上一次那句() {
        let said_before = || {
            vec![
                user("u1", 1, "继续"),
                reply("r1", 1),
                turn_end("k1", 1, agent::TurnEnd::Done),
            ]
        };
        // 这一句还没写进记录：快照里只有上一次的
        let mut wait = Wait::new("u1".into(), "继续".into());
        let events = vec![
            snapshot(info(Status::Idle, &[]), said_before()),
            ChatEvent::Info(Box::new(info(Status::Running, &[]))),
            ChatEvent::Item(Box::new(user("u2", 2, "继续"))),
            ChatEvent::Item(Box::new(reply("r2", 2))),
            ChatEvent::Item(Box::new(turn_end("k2", 2, agent::TurnEnd::Done))),
        ];
        assert_eq!(run(&mut wait, events), Some(4));
        assert_eq!((wait.turn, wait.id.as_str()), (Some(2), "u2"));
        assert_eq!(wait.shown, HashSet::from(["r2".to_string()]));
        // 快照里已经有了：认后面那一句，不认前面的
        let mut wait = Wait::new("u1".into(), "继续\r\n".into());
        let mut items = said_before();
        items.extend([user("u2", 2, "继续"), reply("r2", 2)]);
        let events = vec![
            snapshot(info(Status::Running, &[]), items),
            ChatEvent::Item(Box::new(turn_end("k2", 2, agent::TurnEnd::Done))),
        ];
        assert_eq!(run(&mut wait, events), Some(1));
        assert_eq!(wait.shown, HashSet::from(["r2".to_string()]));
        // 换了对话（`/clear`），以前那一句不在了：都是新的
        let mut wait = Wait::new("u1".into(), "继续".into());
        let events = vec![snapshot(
            info(Status::Idle, &[]),
            vec![
                user("n1", 1, "继续"),
                turn_end("n2", 1, agent::TurnEnd::Done),
            ],
        )];
        assert_eq!(run(&mut wait, events), Some(0));
        assert!(wait.outcome().is_ok());
    }

    #[test]
    fn 等回复_程序先空闲了_接着等这一轮结束的那一条() {
        let mut wait = Wait::new(String::new(), "x".into());
        let events = vec![
            snapshot(info(Status::Running, &[]), vec![user("u9", 1, "x")]),
            ChatEvent::Info(Box::new(info(Status::Idle, &[]))),
        ];
        assert_eq!(run(&mut wait, events), None, "空闲不等于结束");
        let since = wait.idle.expect("从空闲时算起");
        // 空闲着别的变了（额度）：不重新算；又忙起来：不算了
        let still = ChatEvent::Info(Box::new(info(Status::Idle, &[("q", "y")])));
        assert_eq!(run(&mut wait, vec![still]), None);
        assert_eq!(wait.idle, Some(since));
        let events = vec![ChatEvent::Info(Box::new(info(Status::Running, &[])))];
        assert_eq!(run(&mut wait, events), None);
        assert_eq!(wait.idle, None);
        let events = vec![
            ChatEvent::Info(Box::new(info(Status::Idle, &[]))),
            ChatEvent::Item(Box::new(turn_end("k", 1, agent::TurnEnd::Done))),
        ];
        assert_eq!(run(&mut wait, events), Some(1));
        assert!(wait.outcome().is_ok());
    }

    #[test]
    fn 等回复_交出去以后程序等确认或出错就停_之前的出错不算() {
        // 快照里的出错是以前的：这句话还排着
        let mut wait = Wait::new(String::new(), "x".into());
        let events = vec![
            snapshot(info(Status::Failed, &[("u9", "x")]), Vec::new()),
            ChatEvent::Item(Box::new(user("u9", 1, "x"))),
            ask(),
        ];
        assert_eq!(run(&mut wait, events), Some(2));
        assert!(wait.needs_answer);
        // 交出去以后出错
        let mut wait = Wait::new(String::new(), "x".into());
        let events = vec![
            snapshot(info(Status::Starting, &[("u9", "x")]), Vec::new()),
            ChatEvent::Info(Box::new(info(Status::Failed, &[]))),
        ];
        assert_eq!(run(&mut wait, events), Some(1));
        assert!(wait.outcome().is_err());
        // 程序忙过又停了、没有这一轮结束的那一条（程序退出了）
        let mut wait = Wait::new(String::new(), "x".into());
        let events = vec![
            snapshot(info(Status::Running, &[]), vec![user("u9", 1, "x")]),
            ChatEvent::Info(Box::new(info(Status::Stopped, &[]))),
        ];
        assert_eq!(run(&mut wait, events), Some(1));
        assert!(wait.outcome().is_err());
    }

    #[test]
    fn 新开的对话等首条消息_头一句就是它_之前问的也停下() {
        let first = || Wait {
            first: true,
            ..Wait::new(String::new(), "接着做".into())
        };
        // 转交的前面加了一段
        let mut wait = first();
        let events = vec![
            snapshot(info(Status::Starting, &[]), Vec::new()),
            ChatEvent::Item(Box::new(user("u1", 1, "请接续会话 a\n\n接着做"))),
            ChatEvent::Item(Box::new(turn_end("k", 1, agent::TurnEnd::Done))),
        ];
        assert_eq!(run(&mut wait, events), Some(2));
        assert!(wait.outcome().is_ok());
        // 先问信不信任文件夹
        let mut wait = first();
        let events = vec![snapshot(info(Status::Starting, &[]), Vec::new()), ask()];
        assert_eq!(run(&mut wait, events), Some(1));
        assert!(wait.needs_answer);
    }

    #[test]
    fn 速度档_按所选模型核对_标准都行() {
        let tier = |id: &str| agent::Tier {
            id: id.into(),
            ..Default::default()
        };
        let caps = agent::Caps {
            models: vec![
                agent::Model {
                    id: "fast-one".into(),
                    default: true,
                    tiers: vec![tier("priority")],
                    ..Default::default()
                },
                agent::Model {
                    id: "plain".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert!(check_tier(&caps, None, "priority").is_ok());
        assert!(check_tier(&caps, Some("plain"), "priority").is_err());
        assert!(check_tier(&caps, Some("plain"), agent::TIER_STANDARD).is_ok());
        // 程序没报这个模型：不核对
        assert!(check_tier(&caps, Some("other"), "priority").is_ok());
    }

    #[test]
    fn 终端状态_钩子报着的照钩子_不看进程() {
        let info = TermInfo {
            alive: true,
            programs: Some(vec!["claude".into()]),
            hook: Some(HookState::Done),
            ..Default::default()
        };
        assert_eq!(state_label(&info), tr("待查看"));
        let info = TermInfo {
            hook: Some(HookState::Asking),
            ..info
        };
        assert_eq!(state_label(&info), tr("等待确认"));
        let info = TermInfo { hook: None, ..info };
        assert_eq!(state_label(&info), tr("运行中"));
    }

    #[test]
    fn ssh_会话名同桌面端_序号接着已有的() {
        let keys = |list: &[&str]| list.iter().map(|key| key.to_string()).collect::<Vec<_>>();
        assert_eq!(ssh_key("h1", &[]), "ssh/h1");
        // 第 2 个空着先用它；别的主机的、旧版命令行的（`ssh/h1/1`）不算
        let taken = keys(&["ssh/h1", "ssh/h1\u{1f}3", "ssh/h2", "ssh/h1/1"]);
        assert_eq!(ssh_key("h1", &taken), "ssh/h1\u{1f}2");
        assert_eq!(ssh_key("h2", &taken), "ssh/h2\u{1f}2");
    }

    #[test]
    fn 会话按编号的数排() {
        let mut ids = vec!["t10", "c2", "t3", "t1", "c10"];
        ids.sort_by_key(|id| id_order(id));
        assert_eq!(ids, ["c2", "c10", "t1", "t3", "t10"]);
    }

    #[test]
    fn 新增的内容_从第一行变了的起() {
        let lines = |list: &[&str]| list.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        let before = lines(&["a", "b", "$"]);
        let after = lines(&["a", "b", "$ ls", "x", "$"]);
        assert_eq!(new_lines(&before, &after), lines(&["$ ls", "x", "$"]));
        // 滚动历史满了，头上丢了一行
        let after = lines(&["b", "$ ls", "x", "$"]);
        assert_eq!(new_lines(&before, &after), lines(&["$ ls", "x", "$"]));
        // 全丢了：送进去的那一行之前一行都不剩
        let after = lines(&["y", "z"]);
        assert_eq!(new_lines(&before, &after), lines(&["y", "z"]));
        // 一开始是空的
        assert_eq!(new_lines(&[], &after), lines(&["y", "z"]));
        // REPL 重画了光标那一行和下面的空行
        let before = lines(&["a", "$ python -q", ">>>", ""]);
        let after = lines(&["a", "$ python -q", ">>> print(6*7)", "42", ">>>"]);
        assert_eq!(
            new_lines(&before, &after),
            lines(&[">>> print(6*7)", "42", ">>>"])
        );
        // Claude Code 这类：输入框和状态栏往下挪，上面多出问答
        let before = lines(&["a", "╭──", "│ >", "╰──", "状态"]);
        let after = lines(&["a", "> 问", "答", "╭──", "│ >", "╰──", "状态"]);
        assert_eq!(new_lines(&before, &after), &after[1..]);
        // 什么都没变
        assert!(new_lines(&before, &before).is_empty());
    }

    #[test]
    fn 送进去的整句回显了_后面又有了新的一行_才算_shell_收下() {
        let lines = |list: &[&str]| list.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        let text = r#"cmd /c "ping -n 3 127.0.0.1 >nul && echo DONE""#;
        // 回显到一半（后面的 codex 是 PowerShell 照历史给的建议）
        assert!(!taken(&lines(&["PS C:\\r> cmd /c codex"]), text));
        assert!(!taken(
            &lines(&[r#"PS C:\r> cmd /c "ping -n 3 127.0.0.1 >nul &&"#, "echo D"]),
            text
        ));
        // 整句都在，还没执行
        let echoed = [
            r#"PS C:\r> cmd /c "ping -n 3 127.0.0.1 >nul &&"#,
            r#"echo DONE""#,
        ];
        assert!(!taken(&lines(&echoed), text));
        assert!(!taken(&lines(&[echoed[0], echoed[1], "", ""]), text));
        // 有了输出、下一个提示符
        assert!(taken(&lines(&[echoed[0], echoed[1], "DONE"]), text));
        assert!(taken(&lines(&["$ true", "$"]), "true"));
        // 几行的：中间夹着续行的提示符
        let block = ["$ for i in 1 2; do", "> echo $i", "> done"];
        assert!(!taken(&lines(&block), "for i in 1 2; do\necho $i\ndone\n"));
        let done = lines(&[block[0], block[1], block[2], "1", "2", "$"]);
        assert!(taken(&done, "for i in 1 2; do\necho $i\ndone\n"));
        // 输出太多，回显的那一句滚没了
        let many = vec!["x".to_string(); ECHO_LINES + 1];
        assert!(taken(&many, "make"));
        // 清了屏：看不出来
        assert!(!taken(&lines(&["$"]), "clear"));
        // 只有回车
        assert!(taken(&[], ""));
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
    fn 连着对话的终端算对话会话() {
        let term = TermInfo::default();
        let chat = TermInfo {
            talk: Some(agent::Brief::default()),
            ..TermInfo::default()
        };
        assert!(kind_of(&term) == KindArg::Terminal);
        assert!(kind_of(&chat) == KindArg::Chat);
        assert!(as_chat(&chat, false));
        // 用了只管终端的选项：照终端来
        assert!(!as_chat(&chat, true));
        assert!(!as_chat(&term, false));
        // 休眠的看里面是什么程序
        let slept = |program: &str| TermInfo {
            slept: Some(fr_core::protocol::TermSlept {
                program: program.into(),
                ..Default::default()
            }),
            ..TermInfo::default()
        };
        assert!(kind_of(&slept("claude")) == KindArg::Chat);
        assert!(kind_of(&slept("agy")) == KindArg::Terminal);
    }
}
