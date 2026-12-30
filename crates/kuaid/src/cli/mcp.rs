//! `kuai mcp`：此主机上的 MCP 服务清单（见 `crate::mcp`），由 Kuai 启动的各家 AI 程序都带上。
//!
//! 会话里的 AI 也能用它添加，要人在 Kuai 中允许了才生效；改、删、开关只能人来。

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::mcp::{
    self as api, Board, Check, End, Entry, Kind, Pasted, Row, Save, SeatState, Switch, Var,
    method as m,
};
use fr_core::tf;
use serde_json::json;

use super::args::McpCmd;
use super::client::Client;
use super::out::{self, Ctx, Table};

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
        McpCmd::On { id, program } => switch(ctx, &mut client, &board, id, program, true),
        McpCmd::Off { id, program } => switch(ctx, &mut client, &board, id, program, false),
        McpCmd::Check { ids } => {
            for id in &ids {
                find(&board, id)?;
            }
            let ask = Check { ids: ids.clone() };
            let after: Board = client.call_as(m::CHECK, json!(ask))?;
            if ctx.json {
                return out::json(&after);
            }
            let mut table = Table::new(&[tr("编号"), tr("状态"), tr("工具")]).cap(2, 80);
            for row in &after.servers {
                if ids.is_empty() || ids.contains(&row.server.id) {
                    let tools = match row.checked.as_ref().map(|checked| &checked.end) {
                        Some(End::Ok { tools }) => tools.join(" "),
                        _ => String::new(),
                    };
                    table.row(vec![row.server.id.clone(), state(row), tools]);
                }
            }
            table.print()
        }
        McpCmd::Run { .. } => Ok(()),
    }
}

/// 要添加的那一条；密钥写了名称没写值的随后问，问不了的留空。
fn read(name: Option<String>, env: &[String], header: &[String], what: &[String]) -> Result<Entry> {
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
        let var = Var {
            name: name.to_string(),
            secret: value.is_none() || api::looks_secret(name),
            ..Var::default()
        };
        entry.server.vars.retain(|old| old.name != var.name);
        match value {
            Some(value) if var.secret => drop(entry.secrets.insert(var.name.clone(), value)),
            Some(value) => {
                entry.server.vars.push(Var { value, ..var });
                continue;
            }
            None => {}
        }
        entry.server.vars.push(var);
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
    match row.checked.as_ref().map(|checked| &checked.end) {
        None => tr("未检查").to_string(),
        Some(End::Ok { tools }) => tf!("{count} 个工具", count = tools.len()),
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
    if !board.own.is_empty() {
        outln!();
        outln!("{}", tr("各程序自行配置："));
        let mut table = Table::new(&[tr("程序"), tr("名称"), tr("文件")]);
        for one in &board.own {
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
