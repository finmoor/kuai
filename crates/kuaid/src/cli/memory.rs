//! `kuai memory`：各 AI 程序共用的项目记忆（见 `crate::memory`）。会话里的 AI 能看、能新增、修改、归档；开关、删除、撤销
//! 整理只能人来。

use std::time::Duration;

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::memory::{
    Act, Ask, Book, Change, EVERY, HERE, Item, Kind, Note, On, Peers, Pick, Range, Save, Scope,
    Seat, Share, Shelf, StepKind, StepState, Switch, Take, Tidied, Tidy, Undo, method as m,
};
use fr_core::protocol::CAP_MEMORY;
use fr_core::tf;
use serde_json::json;

use super::args::{MemoryArgs, MemoryCmd, RangeArg, TakeArg};
use super::client::Client;
use super::out::{self, Ctx, Table};
use super::path::absolute;

pub fn memory(ctx: &Ctx, args: MemoryArgs) -> Result<()> {
    let mut client = Client::connect(true)?;
    client.require(CAP_MEMORY)?;
    let dir = absolute(args.dir.as_deref().unwrap_or("."));
    let ask = Ask {
        dir: dir.clone(),
        ..Ask::default()
    };
    match args.cmd {
        MemoryCmd::Projects => {
            let every = On { on: EVERY.into() };
            projects(ctx, &client.call_as(m::LIST, json!(every))?)
        }
        MemoryCmd::List => list(ctx, &client.call_as(m::BOOK, json!(ask))?),
        MemoryCmd::Search { words } => {
            let query = words.join(" ");
            list(ctx, &client.call_as(m::BOOK, json!(Ask { query, ..ask }))?)
        }
        MemoryCmd::Read { name } => {
            let key = key(&mut client, &ask)?;
            let note: Note = client.call_as(m::READ, json!(Pick { key, name }))?;
            match ctx.json {
                true => out::json(&json!({ "note": note, "rev": note.rev() })),
                false => {
                    out!("{}: {}\n\n{}", tr("版本"), note.rev(), note.write());
                    Ok(())
                }
            }
        }
        MemoryCmd::Save {
            name,
            about,
            kind,
            text,
            rev,
            only,
        } => {
            let only = only.map(|host| machine(&mut client, &host)).transpose()?;
            let ask = Save {
                dir,
                name: name.unwrap_or_default(),
                rev: rev.unwrap_or_default(),
                about,
                kind: Kind::read(&kind),
                text: match text {
                    Some(text) => text,
                    None => out::stdin_text()?,
                },
                only,
                ..Save::default()
            };
            let note: Note = client.call_as(m::SAVE, json!(ask))?;
            match (ctx.json, ctx.quiet) {
                (true, _) => out::json(&json!({ "note": note, "rev": note.rev() })),
                (_, true) => out::ids([note.name.as_str()]),
                _ => {
                    outln!("{}", tf!("已保存 {name}", name = note.name));
                    Ok(())
                }
            }
        }
        MemoryCmd::Archive { names } => change(ctx, &mut client, &ask, names, (Act::Archive, "")),
        MemoryCmd::Restore { names } => change(ctx, &mut client, &ask, names, (Act::Restore, "")),
        MemoryCmd::Only { host, names } => {
            let host = machine(&mut client, &host)?;
            change(ctx, &mut client, &ask, names, (Act::Only, &host))
        }
        MemoryCmd::Remove { names } => {
            let impact = [tf!(
                "将从所有同步的主机中删除 {name}，此操作无法撤销。",
                name = names.join(" ")
            )];
            out::confirm(ctx, &impact, tr("确认删除？"))?;
            change(ctx, &mut client, &ask, names, (Act::Remove, ""))
        }
        MemoryCmd::On { import } => {
            let ask = Switch {
                on: Some(true),
                take: match import {
                    TakeArg::Copy => Take::Copy,
                    TakeArg::None => Take::None,
                },
                ..Switch::default()
            };
            let shelf: Shelf = client.call_as(m::SWITCH, json!(ask))?;
            for seat in shelf.pending() {
                errln!(
                    "{}",
                    tf!(
                        "{program} 尚不能使用记忆：请先在 Kuai 中允许写入 {path}",
                        program = seat.name.as_str(),
                        path = seat.writes.as_str()
                    )
                );
            }
            done(ctx, &shelf, tr("已开启，新会话生效"))
        }
        MemoryCmd::Off => {
            let ask = Switch {
                on: Some(false),
                ..Switch::default()
            };
            let shelf: Shelf = client.call_as(m::SWITCH, json!(ask))?;
            done(ctx, &shelf, tr("已关闭，内容保留"))
        }
        MemoryCmd::Range { range } => {
            let ask = Switch {
                range: Some(match range {
                    RangeArg::All => Range::All,
                    RangeArg::Picked => Range::Picked,
                }),
                ..Switch::default()
            };
            let shelf: Shelf = client.call_as(m::SWITCH, json!(ask))?;
            done(ctx, &shelf, tr("已保存，新会话生效"))
        }
        cmd @ (MemoryCmd::Use { .. } | MemoryCmd::Skip { .. }) => {
            let used = matches!(cmd, MemoryCmd::Use { .. });
            let (MemoryCmd::Use { program } | MemoryCmd::Skip { program }) = cmd else {
                return Ok(());
            };
            let program = match program {
                Some(program) => {
                    let shelf: Shelf = client.call_as(m::LIST, json!({}))?;
                    let all: Vec<&str> = shelf.seats.iter().map(|seat| &*seat.id).collect();
                    if !all.contains(&program.as_str()) {
                        return Err(out::usage(tf!(
                            "没有程序 {program}，可用的有：{all}",
                            program,
                            all = all.join(tr("、"))
                        )));
                    }
                    program
                }
                None => String::new(),
            };
            let ask = Switch {
                dir,
                program,
                used: Some(used),
                ..Switch::default()
            };
            let shelf: Shelf = client.call_as(m::SWITCH, json!(ask))?;
            if used && !shelf.on {
                errln!("{}", tr("此主机未开启记忆，请运行 kuai memory on"));
            }
            done(ctx, &shelf, tr("已保存，新会话生效"))
        }
        MemoryCmd::Peers => peers(ctx, &client.call_as(m::PEERS, json!(ask))?),
        MemoryCmd::Share { peers: picked, .. } => {
            let now: Peers = client.call_as(m::PEERS, json!(ask))?;
            let mut with = Vec::new();
            for nth in picked {
                let Some(peer) = nth.checked_sub(1).and_then(|at| now.list.get(at)) else {
                    anyhow::bail!("{}", tf!("没有第 {n} 个项目", n = nth));
                };
                with.push((peer.machine.clone(), peer.dir.clone()));
            }
            let ask = Share {
                dir,
                with,
                ..Share::default()
            };
            peers(ctx, &client.call_as(m::SHARE, json!(ask))?)
        }
        MemoryCmd::Import => {
            let shelf: Shelf = client.call_as(m::IMPORT, json!(ask))?;
            done(ctx, &shelf, tr("已导入"))
        }
        MemoryCmd::Tidy { session, own } => {
            let scope = match (session, own) {
                (Some(term), _) => Scope::Session(term),
                (None, true) => Scope::Own,
                (None, false) => Scope::New,
            };
            let key = key(&mut client, &ask)?;
            let before: Tidied = client.call_as(m::TIDIED, json!(ask))?;
            let _: Shelf = client.call_as(
                m::TIDY,
                json!(Tidy {
                    dir,
                    scope,
                    ..Tidy::default()
                }),
            )?;
            let mut nth = 0;
            let shelf = loop {
                std::thread::sleep(Duration::from_millis(700));
                let shelf: Shelf = client.call_as(m::LIST, json!({}))?;
                let Some(run) = &shelf.run else {
                    break shelf;
                };
                // 一批要几分钟：写着做到第几批
                if run.all > 0 && run.done >= nth && !ctx.json && !ctx.quiet {
                    nth = run.done + 1;
                    let n = nth.min(run.all);
                    errln!("{}", tf!("正在整理… {n}/{all}", n, all = run.all));
                }
            };
            let after: Tidied = client.call_as(m::TIDIED, json!(ask))?;
            let place = shelf.projects.iter().find(|place| place.key == key);
            if let Some(place) = place.filter(|place| !place.trouble.is_empty()) {
                // 做完的几批已经存下了
                if after != before {
                    tidied(ctx, &after)?;
                }
                anyhow::bail!("{}", place.trouble);
            }
            if after == before && !ctx.json {
                errln!("{}", tr("没有需要整理的内容"));
                return Ok(());
            }
            tidied(ctx, &after)
        }
        MemoryCmd::Result => tidied(ctx, &client.call_as(m::TIDIED, json!(ask))?),
        MemoryCmd::Undo { steps } => {
            let key = key(&mut client, &ask)?;
            let nth = |nth: &usize| {
                let missing = || out::usage(tf!("没有第 {n} 处改动", n = nth));
                nth.checked_sub(1).ok_or_else(missing)
            };
            let steps = steps.iter().map(nth).collect::<Result<_>>()?;
            let ask = Undo {
                key,
                steps,
                accept: false,
            };
            tidied(ctx, &client.call_as(m::UNDO, json!(ask))?)
        }
    }
}

/// 目录所在的项目的键。
fn key(client: &mut Client, ask: &Ask) -> Result<String> {
    let book: Book = client.call_as(m::BOOK, json!(ask))?;
    Ok(book.place.key)
}

fn done(ctx: &Ctx, shelf: &Shelf, said: &str) -> Result<()> {
    match (ctx.json, ctx.quiet) {
        (true, _) => out::json(shelf),
        (_, true) => Ok(()),
        _ => {
            outln!("{said}");
            Ok(())
        }
    }
}

/// 写的主机换成 [`Note::only`] 要的。
fn machine(client: &mut Client, host: &str) -> Result<String> {
    match host {
        "-" => Ok(HERE.into()),
        "all" => Ok(String::new()),
        name => super::pick::machine(client, name),
    }
}

fn change(
    ctx: &Ctx,
    client: &mut Client,
    ask: &Ask,
    names: Vec<String>,
    (act, host): (Act, &str),
) -> Result<()> {
    let key = key(client, ask)?;
    let said = names.join(" ");
    let ask = Change {
        key,
        names,
        act,
        host: host.to_string(),
    };
    let shelf: Shelf = client.call_as(m::CHANGE, json!(ask))?;
    let said = match act {
        Act::Only => tf!("已保存 {name}", name = said),
        Act::Archive => tf!("已归档 {name}", name = said),
        Act::Remove => tf!("已删除 {name}", name = said),
        _ => tf!("已取消归档 {name}", name = said),
    };
    done(ctx, &shelf, &said)
}

fn projects(ctx: &Ctx, shelf: &Shelf) -> Result<()> {
    if ctx.json {
        return out::json(shelf);
    }
    if ctx.quiet {
        return out::ids(shelf.projects.iter().map(|one| one.key.as_str()));
    }
    let head = [tr("主机"), tr("名称"), tr("状态"), tr("记忆"), tr("目录")];
    let mut table = Table::new(&head).cap(4, 60);
    for one in &shelf.projects {
        let state = match (one.on, one.used, one.left) {
            (false, true, _) => tr("未开启"),
            (false, false, _) => tr("未使用"),
            (true, _, 0) => tr("使用中"),
            (true, ..) => tr("索引已满"),
        };
        // 哪台上都没有目录了的也列出来
        let none = [Seat {
            name: one.name.clone(),
            ..Seat::default()
        }];
        let seats = match one.seats.is_empty() {
            true => &none[..],
            false => &one.seats[..],
        };
        for seat in seats {
            table.row(vec![
                seat.host.clone(),
                seat.name.clone(),
                state.into(),
                one.count.to_string(),
                seat.dir.clone(),
            ]);
        }
    }
    table.print()
}

fn peers(ctx: &Ctx, all: &Peers) -> Result<()> {
    if ctx.json {
        return out::json(all);
    }
    if all.list.is_empty() {
        errln!("{}", tr("没有其他项目"));
        return Ok(());
    }
    let head = ["#", tr("主机"), tr("名称"), tr("状态"), tr("目录")];
    let mut table = Table::new(&head).cap(4, 60);
    for (nth, peer) in all.list.iter().enumerate() {
        table.row(vec![
            (nth + 1).to_string(),
            peer.host.clone(),
            peer.name.clone(),
            match (peer.on, peer.sure) {
                (false, _) => String::new(),
                (true, true) => tr("共用中，同一仓库").into(),
                (true, false) => tr("共用中").into(),
            },
            peer.dir.clone(),
        ]);
    }
    table.print()
}

/// 一条现在怎样。
fn state(item: &Item) -> String {
    match () {
        _ if item.archived => tr("已归档").into(),
        _ if item.clash => tr("内容冲突").into(),
        _ if !item.only.is_empty() => tf!("仅 {name}", name = item.only_name),
        _ if item.pinned => tr("已置顶").into(),
        _ if item.out => tr("未放入索引").into(),
        _ if item.named => tr("仅列名称").into(),
        _ => String::new(),
    }
}

fn list(ctx: &Ctx, book: &Book) -> Result<()> {
    if ctx.json {
        return out::json(book);
    }
    if ctx.quiet {
        return out::ids(book.items.iter().map(|item| item.name.as_str()));
    }
    if !book.main {
        errln!("{}", tr("此主机未开启记忆，请运行 kuai memory on"));
    } else if !book.place.on {
        errln!("{}", tr("此项目未使用记忆，请运行 kuai memory use"));
    }
    if book.items.is_empty() {
        return Ok(());
    }
    let mut table = Table::new(&[tr("名称"), tr("分类"), tr("状态"), tr("说明")])
        .cap(0, 40)
        .cap(3, 90);
    for item in &book.items {
        table.row(vec![
            item.name.clone(),
            item.kind.code().into(),
            state(item),
            item.about.clone(),
        ]);
    }
    table.print()
}

fn tidied(ctx: &Ctx, made: &Tidied) -> Result<()> {
    if ctx.json {
        return out::json(made);
    }
    if made.steps.is_empty() {
        errln!("{}", tr("没有改动"));
        return Ok(());
    }
    let mut table = Table::new(&["#", tr("改动"), tr("名称"), tr("状态"), tr("原因")])
        .cap(2, 40)
        .cap(4, 80);
    for (nth, step) in made.steps.iter().enumerate() {
        let kind = match step.kind {
            StepKind::Add => tr("新增"),
            StepKind::Edit => tr("修改"),
            StepKind::Archive if !step.into.is_empty() => tr("合并"),
            StepKind::Archive => tr("归档"),
            StepKind::Only => tr("限定"),
        };
        let why = match step.into.is_empty() {
            true => step.why.clone(),
            false => format!("→ {} {}", step.into, step.why),
        };
        let state = match step.state {
            StepState::Done => "",
            StepState::Asked => tr("待确认"),
            StepState::Undone => tr("已撤销"),
            StepState::Moved => tr("整理后已修改，未撤销"),
        };
        table.row(vec![
            (nth + 1).to_string(),
            kind.into(),
            step.name.clone(),
            state.into(),
            why,
        ]);
    }
    table.print()?;
    if !ctx.quiet {
        errln!(
            "{}",
            tf!(
                "索引 {before} → {after} token，约用 {used} token",
                before = made.before,
                after = made.after,
                used = made.used
            )
        );
    }
    Ok(())
}
