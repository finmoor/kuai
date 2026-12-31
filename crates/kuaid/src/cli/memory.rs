//! `kuai memory`：各 AI 程序共用的项目记忆（见 `crate::memory`）。会话里的 AI 能看、能新增、修改、归档；开关、删除、撤销
//! 整理只能人来。

use std::time::Duration;

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::memory::{
    Act, Ask, Book, Change, Item, Kind, Note, Pick, Save, Scope, Shelf, StepKind, StepState,
    Switch, Take, Tidied, Tidy, Undo, method as m,
};
use fr_core::protocol::CAP_MEMORY;
use fr_core::tf;
use serde_json::json;

use super::args::{MemoryArgs, MemoryCmd, TakeArg};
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
        MemoryCmd::Projects => projects(ctx, &client.call_as(m::LIST, json!({}))?),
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
        } => {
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
        MemoryCmd::Archive { names } => change(ctx, &mut client, &ask, names, Act::Archive),
        MemoryCmd::Restore { names } => change(ctx, &mut client, &ask, names, Act::Restore),
        MemoryCmd::Remove { names } => {
            let impact = [tf!(
                "将从所有同步的主机中删除 {name}，此操作无法撤销。",
                name = names.join(" ")
            )];
            out::confirm(ctx, &impact, tr("确认删除？"))?;
            change(ctx, &mut client, &ask, names, Act::Remove)
        }
        MemoryCmd::On { import } => {
            let ask = Switch {
                dir,
                on: true,
                take: match import {
                    TakeArg::Tidy => Take::Tidy,
                    TakeArg::Copy => Take::Copy,
                    TakeArg::None => Take::None,
                },
                ..Switch::default()
            };
            let shelf: Shelf = client.call_as(m::SWITCH, json!(ask))?;
            for seat in &shelf.pending {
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
                dir,
                ..Switch::default()
            };
            let shelf: Shelf = client.call_as(m::SWITCH, json!(ask))?;
            done(ctx, &shelf, tr("已关闭，内容保留"))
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
            let shelf = loop {
                std::thread::sleep(Duration::from_millis(700));
                let shelf: Shelf = client.call_as(m::LIST, json!({}))?;
                if shelf.run.is_none() {
                    break shelf;
                }
            };
            let place = shelf.projects.iter().find(|place| place.key == key);
            if let Some(place) = place.filter(|place| !place.trouble.is_empty()) {
                anyhow::bail!("{}", place.trouble);
            }
            let after: Tidied = client.call_as(m::TIDIED, json!(ask))?;
            if after == before && !ctx.json {
                errln!("{}", tr("没有需要整理的内容"));
                return Ok(());
            }
            tidied(ctx, &after)
        }
        MemoryCmd::Result => tidied(ctx, &client.call_as(m::TIDIED, json!(ask))?),
        MemoryCmd::Undo { steps } => {
            let key = key(&mut client, &ask)?;
            let steps = steps.iter().map(|nth| nth.saturating_sub(1)).collect();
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

fn change(ctx: &Ctx, client: &mut Client, ask: &Ask, names: Vec<String>, act: Act) -> Result<()> {
    let key = key(client, ask)?;
    let said = names.join(" ");
    let shelf: Shelf = client.call_as(m::CHANGE, json!(Change { key, names, act }))?;
    let said = match act {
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
    let mut table = Table::new(&[tr("名称"), tr("状态"), tr("记忆"), tr("目录")]).cap(3, 60);
    for one in &shelf.projects {
        let state = match (one.on, one.left) {
            (false, _) => tr("未开启"),
            (true, 0) => tr("已开启"),
            (true, _) => tr("索引已满"),
        };
        table.row(vec![
            one.name.clone(),
            state.into(),
            one.count.to_string(),
            one.dir.clone(),
        ]);
    }
    table.print()
}

/// 一条现在怎样。
fn state(item: &Item) -> &'static str {
    match () {
        _ if item.archived => tr("已归档"),
        _ if item.clash => tr("内容冲突"),
        _ if item.pinned => tr("已置顶"),
        _ if item.out => tr("未放入索引"),
        _ => "",
    }
}

fn list(ctx: &Ctx, book: &Book) -> Result<()> {
    if ctx.json {
        return out::json(book);
    }
    if ctx.quiet {
        return out::ids(book.items.iter().map(|item| item.name.as_str()));
    }
    if !book.place.on {
        errln!("{}", tr("此项目未开启记忆"));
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
            state(item).into(),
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
            StepKind::Archive => tr("归档"),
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
            step.why.clone(),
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
