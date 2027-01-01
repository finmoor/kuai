//! `kuai mcp`：此主机上的 MCP 服务清单（见 `crate::mcp`），由 Kuai 启动的各家 AI 程序都带上。
//!
//! 会话里的 AI 也能用它添加，要人在 Kuai 中允许了才生效；改、删、开关、登录只能人来。

use std::io::{BufRead as _, IsTerminal as _};
use std::sync::mpsc;
use std::time::Duration;

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::mcp::{
    self as api, Adopted, Board, Check, End, Entry, Kind, Logging, Login, LoginEnd, Own, Pasted,
    Pick, Row, Save, SeatState, Signed, Switch, Var, method as m,
};
use fr_core::mcp_market::Listed;
use fr_core::protocol::CAP_MCP_LOGIN;
use fr_core::source::What;
use fr_core::{callback, tf};
use serde_json::json;

use super::args::McpCmd;
use super::client::Client;
use super::out::{self, Ctx, Table};

/// 等人在浏览器里登录完
const PATIENCE: Duration = Duration::from_secs(600);

pub fn mcp(ctx: &Ctx, cmd: McpCmd) -> Result<()> {
    // 由 AI 程序启动：标准输出是给它的，出错也在里面说
    if let McpCmd::Run { id, ticket } = &cmd {
        std::process::exit(crate::mcp::run::run(id, ticket.as_deref()));
    }
    let mut client = Client::connect(true)?;
    client.require(fr_core::protocol::CAP_MCP)?;
    let board: Board = client.call_as(m::LIST, json!({}))?;
    match cmd {
        McpCmd::List => print(ctx, &board),
        McpCmd::Add {
            name,
            env,
            header,
            what,
        } => {
            let entry = read(name, &env, &header, &what)?;
            let save = Save {
                server: entry.server,
                secrets: entry.secrets,
            };
            let after: Board = client.call_as(m::SAVE, json!(save))?;
            let added = (after.servers.iter())
                .find(|row| !(board.servers.iter()).any(|old| old.server.id == row.server.id));
            match (ctx.json, ctx.quiet, added) {
                (true, _, _) => out::json(&after),
                (_, true, Some(row)) => out::ids([row.server.id.as_str()]),
                (_, _, Some(row)) => {
                    let id = row.server.id.as_str();
                    outln!("{}", tf!("已添加 MCP 服务 {id}", id));
                    if row.asked.is_some() {
                        outln!("{}", tr("需在 Kuai 中允许后才会生效。"));
                    }
                    if !row.missing.is_empty() {
                        let names = row.missing.join(tr("、"));
                        outln!("{}", tf!("缺少密钥 {name}", name = names));
                    }
                    Ok(())
                }
                _ => Ok(()),
            }
        }
        McpCmd::Adopt {
            names,
            from,
            moved,
            stay,
        } => {
            let mut items = Vec::new();
            for name in &names {
                let same: Vec<&Own> = (board.own.iter())
                    .filter(|one| one.name == *name)
                    .filter(|one| from.as_ref().is_none_or(|from| *from == one.program))
                    .collect();
                let first = *same.first().ok_or_else(|| out::not_found("MCP", name))?;
                if same.iter().any(|one| one.digest != first.digest) {
                    let programs: Vec<&str> = same.iter().map(|one| one.program.as_str()).collect();
                    return Err(out::usage(tf!(
                        "{programs} 中的配置不同，请用 --from 指定",
                        programs = programs.join(tr("、"))
                    )));
                }
                let stay = match (moved, stay) {
                    (true, _) => Some(false),
                    (_, true) => Some(true),
                    _ => None,
                };
                items.push(pick(first, stay));
            }
            let made: Adopted = client.call_as(m::ADOPT, json!({ "items": items }))?;
            if ctx.json {
                return out::json(&made);
            }
            for one in &made.done {
                match one.why.is_empty() {
                    true => {
                        if !ctx.quiet {
                            let name = one.pick.name.as_str();
                            outln!("{}", tf!("{name} 已由 Kuai 管理", name));
                        }
                    }
                    false => errln!("{}: {}", one.pick.name, one.why),
                }
            }
            match made.done.iter().all(|one| one.added) {
                true => Ok(()),
                false => Err(out::failed(tr("部分服务未能接管"))),
            }
        }
        McpCmd::Remove { id } if find(&board, &id).is_err() => {
            let own: Vec<&Own> = (board.own.iter())
                .filter(|one| one.name == id && !one.kept)
                .collect();
            if own.is_empty() {
                find(&board, &id)?;
            }
            let impact: Vec<String> = (own.iter())
                .map(|one| {
                    tf!(
                        "将从 {path} 中移除，原文件会先备份。",
                        path = one.path.as_str()
                    )
                })
                .collect();
            out::confirm(ctx, &impact, tr("确认删除？"))?;
            let items: Vec<Pick> = own.iter().map(|one| pick(one, None)).collect();
            let made: Adopted = client.call_as(m::DROP, json!({ "items": items }))?;
            if let Some(one) = made.done.iter().find(|one| !one.why.is_empty()) {
                return Err(out::failed(one.why.clone()));
            }
            done(
                ctx,
                &made.board,
                tf!("已删除 MCP 服务 {id}", id = id.as_str()),
            )
        }
        McpCmd::Remove { id } => {
            let row = find(&board, &id)?;
            let impact = [tf!(
                "将删除 MCP 服务「{name}」和它存着的密钥。",
                name = row.server.name.as_str()
            )];
            out::confirm(ctx, &impact, tr("确认删除？"))?;
            let after: Board = client.call_as(m::REMOVE, json!({ "id": id }))?;
            done(ctx, &after, tf!("已删除 MCP 服务 {id}", id = id.as_str()))
        }
        McpCmd::Update { id } => {
            let row = find(&board, &id)?;
            let Some(fresh) = &row.fresh else {
                let none = tf!("{id} 没有新版本", id = id.as_str());
                return done(ctx, &board, none);
            };
            let impact = [tf!("更新后将运行：{command}", command = fresh.at.as_str())];
            out::confirm(ctx, &impact, tr("确认更新？"))?;
            let version = fresh.version.clone();
            let line = tf!("{id} 已更新到 {version}", id = id.as_str(), version);
            let after: Board = client.call_as(m::RENEW, json!(api::Renew { id, version }))?;
            done(ctx, &after, line)
        }
        McpCmd::On { id, program } => switch(ctx, &mut client, &board, id, program, true),
        McpCmd::Off { id, program } => switch(ctx, &mut client, &board, id, program, false),
        McpCmd::Check { ids } => {
            for id in &ids {
                find(&board, id)?;
            }
            let ask = Check { ids: ids.clone() };
            let after: Board = client.call_as(m::CHECK, json!(ask))?;
            let mut table = Table::new(&[tr("编号"), tr("状态"), tr("工具")]).cap(2, 80);
            let mut bad = 0;
            for row in &after.servers {
                if ids.is_empty() || ids.contains(&row.server.id) {
                    let tools = match row.checked.as_ref().map(|checked| &checked.end) {
                        Some(End::Ok { tools }) => tools.join(" "),
                        // 还没允许的不去连，不算出错
                        _ => {
                            bad += usize::from(row.asked.is_none());
                            String::new()
                        }
                    };
                    table.row(vec![row.server.id.clone(), state(row), tools]);
                }
            }
            match ctx.json {
                true => out::json(&after)?,
                false => table.print()?,
            }
            match bad {
                0 => Ok(()),
                bad => Err(out::failed(tf!("{bad} 个服务无法使用", bad))),
            }
        }
        McpCmd::Login {
            id,
            client_id,
            client_secret,
        } => {
            client.require(CAP_MCP_LOGIN)?;
            let row = find(&board, &id)?;
            if let Some(client_id) = client_id {
                let mut save = Save {
                    server: row.server.clone(),
                    ..Save::default()
                };
                save.server.client = Some(api::Client {
                    id: client_id,
                    secret: client_secret,
                });
                if client_secret {
                    let secret = super::tty::secret(&format!("{}: ", tr("客户端密钥")))?;
                    save.secrets.insert(api::CLIENT_SECRET.into(), secret);
                }
                let _: Board = client.call_as(m::SAVE, json!(save))?;
            }
            login(ctx, &mut client, id)
        }
        McpCmd::Logout { id } => {
            client.require(CAP_MCP_LOGIN)?;
            find(&board, &id)?;
            let after: Board = client.call_as(m::LOGOUT, json!({ "id": id }))?;
            done(ctx, &after, tf!("已退出登录 {id}", id = id.as_str()))
        }
        McpCmd::Search { words } => {
            let query = words.join(" ");
            let found = super::source::search(&mut client, What::Mcp, &query)?;
            let list: Vec<Listed> = found.into_iter().flat_map(|(_, one)| one.servers).collect();
            search(ctx, &list)
        }
        McpCmd::Run { .. } => Ok(()),
    }
}

/// 打开浏览器，等它跳回来；浏览器在别的电脑上的，把地址栏里的网址粘贴进来。
fn login(ctx: &Ctx, client: &mut Client, id: String) -> Result<()> {
    let listening = callback::listen()?;
    let ask = Login {
        id: id.clone(),
        redirect: listening.redirect(),
    };
    let started: Logging = client.call_as(m::LOGIN, json!(ask))?;
    if started.needs_client {
        return Err(out::usage(tf!(
            "{host} 要求先登记客户端：在其网站上登记，回调地址填 {url}，再用 --client-id 提供客户端 ID",
            host = started.host,
            url = ask.redirect
        )));
    }
    errln!("{}", tr("在浏览器中打开以下网址登录："));
    errln!("{}", started.url);
    let (tell, told) = mpsc::channel();
    let heard = tell.clone();
    std::thread::spawn(move || {
        if let Some(url) = listening.wait(PATIENCE) {
            let _ = heard.send(url);
        }
    });
    if std::io::stdin().is_terminal() {
        open_browser(&started.url);
        errln!(
            "{}",
            tr("浏览器不在此电脑上时，登录后将地址栏中的网址粘贴到此处：")
        );
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                if !line.trim().is_empty() && tell.send(line).is_err() {
                    break;
                }
            }
        });
    }
    let until = std::time::Instant::now() + PATIENCE;
    loop {
        let left = until.saturating_duration_since(std::time::Instant::now());
        let url =
            (told.recv_timeout(left)).map_err(|_| anyhow::anyhow!(tr("登录已超时，请重新开始")))?;
        let end = LoginEnd {
            login: started.login.clone(),
            url,
        };
        match client.call_as::<Board>(m::LOGIN_DONE, json!(end)) {
            Ok(after) => return done(ctx, &after, tf!("已登录 {id}", id = id.as_str())),
            // 粘贴错了的可以再来
            Err(err) if out::exit_code(&err) == out::USAGE => errln!("{err:#}"),
            Err(err) => return Err(err),
        }
    }
}

/// 打不开的不管：网址已经写出来了。
fn open_browser(url: &str) {
    let mut cmd = match cfg!(windows) {
        true => {
            let mut cmd = std::process::Command::new("rundll32.exe");
            cmd.arg("url.dll,FileProtocolHandler");
            cmd
        }
        false
            if std::env::var_os("DISPLAY").is_none()
                && std::env::var_os("WAYLAND_DISPLAY").is_none() =>
        {
            return;
        }
        false => std::process::Command::new("xdg-open"),
    };
    let none = std::process::Stdio::null;
    let _ = (cmd.arg(url).stdin(none()).stdout(none()).stderr(none())).spawn();
}

fn pick(one: &Own, stay: Option<bool>) -> Pick {
    Pick {
        program: one.program.clone(),
        name: one.name.clone(),
        path: one.path.clone(),
        digest: one.digest.clone(),
        stay,
    }
}

fn search(ctx: &Ctx, found: &[Listed]) -> Result<()> {
    if ctx.json {
        return out::json(&found);
    }
    if ctx.quiet {
        return out::ids(found.iter().map(|one| one.id.as_str()));
    }
    if found.is_empty() {
        errln!("{}", tr("未找到"));
        return Ok(());
    }
    let mut table = Table::new(&[tr("名称"), tr("发布者"), tr("网址或命令"), tr("说明")])
        .cap(2, 60)
        .cap(3, 60);
    for one in found {
        let at = match &one.entry {
            Some(entry) => entry.server.at(),
            None => fr_core::mcp_market::unable().to_string(),
        };
        table.row(vec![
            one.name.clone(),
            one.id.clone(),
            at,
            one.about.clone(),
        ]);
    }
    table.print()
}

/// 要添加的那一条；密钥写了名称没写值的随后问，问不了的留空。
fn read(name: Option<String>, env: &[String], header: &[String], what: &[String]) -> Result<Entry> {
    // 命令后面的都是它的参数，照原样留着；网址后面不该有东西，多半是写错了地方的选项
    if let [first, _, ..] = what
        && ["http://", "https://"]
            .iter()
            .any(|start| first.to_lowercase().starts_with(start))
    {
        return Err(out::usage(tr("网址后面不能再写内容，选项写在网址前面")));
    }
    let text = match what {
        [one] => one.clone(),
        words => (words.iter())
            .map(|word| match word.contains([' ', '"']) {
                true => format!("'{word}'"),
                false => word.clone(),
            })
            .collect::<Vec<_>>()
            .join(" "),
    };
    let mut entry = match api::read(&text) {
        Pasted::Servers(list) if list.len() == 1 => list.into_iter().next().unwrap_or_default(),
        Pasted::Servers(_) => return Err(out::usage(tr("一次只能添加一个"))),
        Pasted::Bad(why) => return Err(out::usage(why)),
        // 认不出是命令的，写在这里就是命令
        Pasted::Query(_) => match what {
            [one] if one.trim().is_empty() => return Err(out::usage(tr("请填写命令"))),
            words => Entry {
                server: api::Server {
                    name: words[0].clone(),
                    kind: Kind::Cmd {
                        command: words[0].clone(),
                        args: words[1..].to_vec(),
                    },
                    ..Default::default()
                },
                ..Default::default()
            },
        },
    };
    if let Some(name) = name {
        entry.server.name = name;
    }
    let (given, wrong) = match entry.server.is_cmd() {
        true => (env, header),
        false => (header, env),
    };
    if !wrong.is_empty() {
        return Err(out::usage(tr("环境变量用于命令，请求头用于网址，不能混用")));
    }
    for pair in given {
        let (name, value) = match pair.split_once('=') {
            Some((name, value)) => (name, Some(value.to_string())),
            None => (pair.as_str(), None),
        };
        entry.server.vars.retain(|old| old.name != name);
        match value {
            Some(value) => entry.put(vec![(name.to_string(), value)]),
            None => entry.server.vars.push(Var {
                name: name.to_string(),
                secret: true,
                ..Var::default()
            }),
        }
    }
    let blank: Vec<String> = (entry.server.secrets())
        .filter(|var| !entry.secrets.contains_key(*var))
        .map(str::to_string)
        .collect();
    if out::can_ask() {
        for var in blank {
            let value = super::data::read_secret(false, &format!("{var}{}", tr("：")))?;
            if !value.trim().is_empty() {
                entry.secrets.insert(var, value);
            }
        }
    }
    Ok(entry)
}

fn find<'a>(board: &'a Board, id: &str) -> Result<&'a Row> {
    (board.servers.iter())
        .find(|row| row.server.id == id)
        .ok_or_else(|| out::not_found(tr("MCP 服务"), id))
}

fn switch(
    ctx: &Ctx,
    client: &mut Client,
    board: &Board,
    id: String,
    program: String,
    on: bool,
) -> Result<()> {
    find(board, &id)?;
    if !board.programs.iter().any(|seat| seat.id == program) {
        let all: Vec<&str> = board.programs.iter().map(|seat| seat.id.as_str()).collect();
        return Err(out::usage(tf!(
            "没有程序 {program}，可用的有：{all}",
            program,
            all = all.join(tr("、"))
        )));
    }
    let line = match on {
        true => tf!("{program} 将使用 {id}", program, id = id.as_str()),
        false => tf!("{program} 不再使用 {id}", program, id = id.as_str()),
    };
    let ask = Switch { id, program, on };
    let after: Board = client.call_as(m::SWITCH, json!(ask))?;
    done(ctx, &after, line)
}

fn done(ctx: &Ctx, board: &Board, line: String) -> Result<()> {
    if ctx.json {
        return out::json(board);
    }
    if !ctx.quiet {
        outln!("{line}");
    }
    Ok(())
}

fn state(row: &Row) -> String {
    if row.asked.is_some() {
        return tr("待允许").to_string();
    }
    if !row.missing.is_empty() {
        return tf!("缺少密钥 {name}", name = row.missing.join(tr("、")));
    }
    if row.signed == Some(Signed::Expired) {
        return tr("登录已过期").to_string();
    }
    match row.checked.as_ref().map(|checked| &checked.end) {
        None => tr("未检查").to_string(),
        Some(End::Ok { tools }) => {
            let tools = tf!("{count} 个工具", count = tools.len());
            match &row.fresh {
                None => tools,
                Some(fresh) => tf!("{tools}，有新版 {new}", tools, new = fresh.version.as_str()),
            }
        }
        Some(End::Login) => tr("需要登录").to_string(),
        Some(End::NoCommand { command }) => tf!("未找到命令 {name}", name = command),
        Some(End::Sse) => tr("不支持 SSE 传输").to_string(),
        Some(End::Failed { why }) => tf!("无法连接：{why}", why),
    }
}

fn print(ctx: &Ctx, board: &Board) -> Result<()> {
    if ctx.json {
        return out::json(board);
    }
    if ctx.quiet {
        return out::ids(board.servers.iter().map(|row| row.server.id.as_str()));
    }
    if board.servers.is_empty() {
        errln!("{}", tr("暂无 MCP 服务"));
    } else {
        let mut table = Table::new(&[tr("编号"), tr("地址"), tr("程序"), tr("状态")]).cap(1, 60);
        for row in &board.servers {
            let on: Vec<&str> = (board.programs.iter())
                .filter(|seat| seat.state == SeatState::Ready && !row.server.off.contains(&seat.id))
                .map(|seat| seat.id.as_str())
                .collect();
            table.row(vec![
                row.server.id.clone(),
                row.server.at(),
                on.join(" "),
                state(row),
            ]);
        }
        table.print()?;
    }
    let own: Vec<_> = board.own.iter().filter(|one| !one.kept).collect();
    if !own.is_empty() {
        outln!();
        outln!("{}", tr("各程序自行配置："));
        let mut table = Table::new(&[tr("程序"), tr("名称"), tr("文件")]);
        for one in own {
            table.row(vec![
                one.program.clone(),
                one.name.clone(),
                one.path.clone(),
            ]);
        }
        table.print()?;
    }
    Ok(())
}
