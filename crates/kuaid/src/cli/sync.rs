//! `kuai sync …`：几台主机之间的同步。和各端「同步」页是同一份（[`fr_core::sync_view`]）。

use std::collections::BTreeMap;

use anyhow::Result;
use fr_core::i18n::{tr, trc};
use fr_core::ledger::Class;
use fr_core::protocol::method as m;
use fr_core::store::{Op, Store};
use fr_core::sync::{Forget, Item, Pick, State, Status, Trust};
use fr_core::sync_view::{self, SyncRow};
use fr_core::tf;
use serde_json::{Value, json};

use super::args::{ClassArg, SyncCmd};
use super::client::Client;
use super::out::{self, Ctx, Table};

pub fn run(ctx: &Ctx, cmd: SyncCmd) -> Result<()> {
    let mut client = Client::connect(true)?;
    match cmd {
        SyncCmd::Status => status(ctx, &mut client, false),
        SyncCmd::Now => status(ctx, &mut client, true),
        SyncCmd::On { class, host } => switch(&mut client, class, host, true),
        SyncCmd::Off { class, host } => switch(&mut client, class, host, false),
        SyncCmd::Pending => pending(ctx, &mut client),
        SyncCmd::Adopt { items } => adopt(ctx, &mut client, items),
        SyncCmd::Restore { items } => restore(ctx, &mut client, items),
        SyncCmd::Leave { items } => decide(&mut client, m::SYNC_LEAVE, items, false),
        SyncCmd::Join { items, mine } => decide(&mut client, m::SYNC_JOIN, items, mine),
        SyncCmd::Retry { items } => decide(&mut client, m::SYNC_RETRY, items, false),
        SyncCmd::Trust { host, code } => trust(&mut client, &host, true, code),
        SyncCmd::Untrust { host } => trust(&mut client, &host, false, None),
        SyncCmd::Forget { host } => forget(&mut client, &host),
    }
}

fn read(client: &mut Client, now: bool) -> Result<(Store, Status)> {
    let status = client.call(m::SYNC_STATUS, json!({ "now": now }))?;
    Ok((client.store()?, serde_json::from_value(status)?))
}

/// 各台在各类里怎么样，一台一项。
fn hosts(store: &Store, status: &Status) -> Vec<(SyncRow, BTreeMap<Class, SyncRow>)> {
    let mut all: Vec<(SyncRow, BTreeMap<Class, SyncRow>)> = Vec::new();
    for class in Class::ALL {
        for row in sync_view::rows(store, status, class) {
            let same = |one: &SyncRow| (&one.machine, &one.name) == (&row.machine, &row.name);
            match all.iter_mut().find(|(one, _)| same(one)) {
                Some((_, classes)) => drop(classes.insert(class, row)),
                None => all.push((row.clone(), BTreeMap::from([(class, row)]))),
            }
        }
    }
    all
}

fn status(ctx: &Ctx, client: &mut Client, now: bool) -> Result<()> {
    let (store, status) = read(client, now)?;
    let hosts = hosts(&store, &status);
    if ctx.json {
        let list: Vec<Value> = (hosts.iter())
            .map(|(host, classes)| {
                let classes: BTreeMap<&str, Value> = (classes.iter())
                    .map(|(class, row)| {
                        (class.id(), json!({ "on": !row.off, "synced": row.synced }))
                    })
                    .collect();
                json!({
                    "machine": host.machine,
                    "name": host.name,
                    "me": host.me,
                    "at": (host.at > 0).then(|| out::rfc3339(host.at / 1000)),
                    "outdated": host.old,
                    "trusted": status.trusts(&host.machine),
                    "classes": classes,
                })
            })
            .collect();
        let classes: BTreeMap<&str, bool> = (Class::ALL.iter())
            .map(|class| (class.id(), store.replica.class_on(*class)))
            .collect();
        let mut all = json!({
            "code": status.code,
            "classes": classes,
            "hosts": list,
            "peers": status.peers,
            "pending": waiting(&status).len(),
        });
        out::times(&mut all, &[], &["peers[].ok_at"]);
        return out::json(&all);
    }
    if now {
        errln!("{}", tr("已开始同步"));
    }
    let mut heads = vec![tr("名称")];
    heads.extend(Class::ALL.map(sync_view::title));
    heads.push(tr("上次同步"));
    let mut table = Table::new(&heads);
    let seconds = fr_core::store::now_ms() / 1000;
    for (host, classes) in &hosts {
        let mut cells = vec![match host.me {
            true => tf!("{name}（本机）", name = host.name.as_str()),
            false => host.name.clone(),
        }];
        cells.extend(Class::ALL.map(|class| {
            let state = match classes.get(&class) {
                None => "",
                Some(row) if row.off => tr("已关闭"),
                Some(row) if row.me => tr("已开启"),
                Some(row) if row.old => tr("需要更新 Kuai"),
                Some(row) if row.synced => tr("已同步"),
                Some(_) => tr("未同步"),
            };
            state.to_string()
        }));
        cells.push(match host.at {
            0 => String::new(),
            at => out::ago(seconds.saturating_sub(at / 1000)),
        });
        table.row(cells);
    }
    // 上次没连上的写原因
    for peer in &status.peers {
        if let Some(why) = &peer.error {
            let name = (store.server(&peer.server)).map_or(&peer.server, |server| &server.name);
            errln!(
                "{}",
                tf!("{name}：{err}", name = name.as_str(), err = why.as_str())
            );
        }
    }
    table.print()?;
    match waiting(&status).len() {
        0 => {}
        n => errln!("{}", tf!("{n} 项待处理，运行「kuai sync pending」查看", n)),
    }
    if !status.code.is_empty() {
        errln!("{}", tf!("设备码：{code}", code = status.code.as_str()));
    }
    Ok(())
}

/// 等人处理的：没采用的、没换上的。
fn waiting(status: &Status) -> Vec<&Item> {
    let open = |item: &&Item| match item.state {
        State::Pending => true,
        State::Working => !item.error.is_empty(),
        State::Alone => false,
    };
    status.items.iter().filter(open).collect()
}

/// `query` 说的是哪台：名称，或者机器标识（开头几位也行）。
fn find(store: &Store, status: &Status, query: &str) -> Result<String> {
    let query = query.trim();
    let all = hosts(store, status);
    let found: Vec<&String> = (all.iter())
        .map(|(host, _)| host)
        .filter(|host| !host.machine.is_empty() && !query.is_empty())
        .filter(|host| host.name == query || host.machine.starts_with(query))
        .map(|host| &host.machine)
        .collect();
    match found.as_slice() {
        [one] => Ok(one.to_string()),
        [] => Err(out::not_found(trc("对象", "主机"), query)),
        _ => Err(out::usage(tf!("有多台主机匹配 {name}", name = query))),
    }
}

/// 开、关一类；没说哪台的是各台一起。
fn switch(client: &mut Client, class: ClassArg, host: Option<String>, on: bool) -> Result<()> {
    let machine = match host {
        None => String::new(),
        Some(host) => {
            let (store, status) = read(client, false)?;
            find(&store, &status, &host)?
        }
    };
    let class = class.into();
    client.apply(vec![Op::SetSync { class, machine, on }])?;
    Ok(())
}

fn pending(ctx: &Ctx, client: &mut Client) -> Result<()> {
    let (store, status) = read(client, false)?;
    if ctx.quiet {
        return out::ids(status.items.iter().map(|item| item.key.as_str()));
    }
    if ctx.json {
        let mut all = json!({ "items": status.items });
        out::times(&mut all, &[], &["items[].at.at"]);
        return out::json(&all);
    }
    let mut table = Table::new(&[tr("编号"), tr("名称"), tr("说明")]).cap(2, 80);
    for item in &status.items {
        table.row(vec![
            item.key.clone(),
            sync_view::called(&status, item),
            sync_view::told(&store, &status, item, when),
        ]);
    }
    table.print()
}

fn when(at: u64) -> String {
    out::ago(fr_core::store::now_ms().saturating_sub(at) / 1000)
}

/// 编号或名称说的是哪几条。
fn picked(status: &Status, items: &[String]) -> Result<Vec<Item>> {
    (items.iter())
        .map(|query| {
            let named: Vec<&Item> = (status.items.iter())
                .filter(|item| item.key == *query || sync_view::called(status, item) == *query)
                .collect();
            match named.as_slice() {
                [one] => Ok((*one).clone()),
                [] => Err(out::not_found(trc("对象", "待处理项"), query)),
                _ => Err(out::usage(tf!("有多项匹配 {name}", name = query.as_str()))),
            }
        })
        .collect()
}

fn pick(item: &Item, mine: bool) -> Value {
    let pick = Pick {
        key: item.key.clone(),
        seen: item.at.clone(),
        mine,
    };
    serde_json::to_value(pick).unwrap_or_default()
}

/// 采用：换掉的、新来的命令在这台上能运行，先说清楚再问。插件的代码拿来以后照常确认启用。
fn adopt(ctx: &Ctx, client: &mut Client, items: Vec<String>) -> Result<()> {
    let (store, status) = read(client, false)?;
    let items = picked(&status, &out::targets(items)?)?;
    let impact: Vec<String> = (items.iter())
        .flat_map(|item| sync_view::adopted(&store, &status, item, when))
        .collect();
    out::confirm(ctx, &impact, tr("采用这些更改？"))?;
    for item in &items {
        let done = client.call(m::SYNC_ADOPT, pick(item, false))?;
        if let Some(name) = done["confirm"].as_str() {
            super::plugin::enable(ctx, client, name)?;
        }
    }
    Ok(())
}

/// 不采用：各台都要跟着改，先说清楚再问。
fn restore(ctx: &Ctx, client: &mut Client, items: Vec<String>) -> Result<()> {
    let (_, status) = read(client, false)?;
    let items = picked(&status, &out::targets(items)?)?;
    let impact: Vec<String> = (items.iter())
        .map(|item| sync_view::restored(&status, item))
        .collect();
    out::confirm(ctx, &impact, tr("确认恢复？"))?;
    for item in &items {
        client.call(m::SYNC_RESTORE, pick(item, false))?;
    }
    Ok(())
}

fn decide(client: &mut Client, method: &str, items: Vec<String>, mine: bool) -> Result<()> {
    let (_, status) = read(client, false)?;
    for item in picked(&status, &out::targets(items)?)? {
        client.call(method, pick(&item, mine))?;
    }
    Ok(())
}

fn trust(client: &mut Client, host: &str, on: bool, code: Option<String>) -> Result<()> {
    let (store, status) = read(client, false)?;
    let ask = Trust {
        machine: find(&store, &status, host)?,
        on,
        code: code.unwrap_or_default(),
    };
    client.call(m::SYNC_TRUST, serde_json::to_value(ask)?)?;
    Ok(())
}

fn forget(client: &mut Client, host: &str) -> Result<()> {
    let (store, status) = read(client, false)?;
    let machine = find(&store, &status, host)?;
    client.call(m::SYNC_FORGET, serde_json::to_value(Forget { machine })?)?;
    Ok(())
}
