//! 写成一条的「种类 名称=值 …」：定时任务的步骤、任务种类，运行环境。种类写「插件/编号」，编号不和别的重复时
//! 可以只写编号。

use anyhow::Result;
use fr_core::form::{self, Field, Values};
use fr_core::i18n::{tr, trc};
use fr_core::runners::{self, Kinds, Picked};
use fr_core::span::Span;
use fr_core::sync_view::tags;
use fr_core::{steps, task, tf};
use serde_json::json;

use super::client::Client;
use super::out::{self, Ctx, Table};

/// 第一个词，和后面的原文。
pub fn head(text: &str) -> (&str, &str) {
    let text = text.trim();
    match text.split_once(char::is_whitespace) {
        Some((head, rest)) => (head, rest.trim()),
        None => (text, ""),
    }
}

/// 第一个词说的是 `keys`（「插件/编号」）里的哪一种。
pub fn pick<'a>(keys: impl Iterator<Item = &'a str>, wanted: &str) -> Result<&'a str> {
    let keys: Vec<&str> = keys.collect();
    let found: Vec<&str> = (keys.iter().copied())
        .filter(|key| *key == wanted || key.split_once('/').is_some_and(|(_, id)| id == wanted))
        .collect();
    let names = |keys: &[&str]| -> String {
        let own = format!("{}/", steps::OWN);
        let shown: Vec<&str> = (keys.iter())
            .map(|key| key.strip_prefix(&own).unwrap_or(key))
            .collect();
        shown.join(", ")
    };
    match found.as_slice() {
        [key] => Ok(key),
        [] => Err(out::usage(tf!(
            "没有 {kind}，可用：{kinds}",
            kind = wanted,
            kinds = names(&keys)
        ))),
        _ => Err(out::usage(tf!(
            "多个插件提供 {id}，请写成「插件名/{id}」",
            id = wanted
        ))),
    }
}

/// `名称=值 …`：值里有空格的加引号。
pub fn values(fields: &[Field], rest: &str) -> Result<Values> {
    let values = super::notify::parse(fields, &task::words(rest))?;
    let values = form::given(fields, &values);
    form::check(fields, &values).map_err(out::usage)?;
    Ok(values)
}

/// 要填的各项写成一句：可以不填的带方括号。
pub fn fields(fields: &[Field]) -> String {
    let shown = fields.iter().map(|field| match field.required {
        true => field.id.clone(),
        false => format!("[{}]", field.id),
    });
    shown.collect::<Vec<_>>().join(" ")
}

/// 共用设置的主机 `name` 的机器标识。
pub fn machine(client: &mut Client, name: &str) -> Result<String> {
    let me = client.hello.machine.clone();
    let tags = tags(&client.store()?, &me, "", &Span::default());
    let tag = out::resolve(&tags, name, trc("对象", "主机"), |tag| {
        (&tag.machine, &tag.name)
    })?;
    Ok(tag.machine.clone())
}

/// `--hosts` 写的：`all`、`none`，或用逗号分隔的主机名（`-` 是命令所在的这台）。
pub fn span(client: &mut Client, text: &str) -> Result<Span> {
    match text.trim() {
        "all" => return Ok(Span::every()),
        "none" => return Ok(Span::none()),
        _ => {}
    }
    let me = client.hello.machine.clone();
    let tags = tags(&client.store()?, &me, "", &Span::default());
    let mut machines = Vec::new();
    for name in text.split([',', '，']).map(str::trim) {
        match name {
            "" => {}
            "-" => machines.push(me.clone()),
            name => {
                let tag = out::resolve(&tags, name, trc("对象", "主机"), |tag| {
                    (&tag.machine, &tag.name)
                })?;
                machines.push(tag.machine.clone());
            }
        }
    }
    if machines.is_empty() {
        return Err(out::usage(tr("请指定主机：all、none 或主机名")));
    }
    Ok(
        match tags.iter().all(|tag| machines.contains(&tag.machine)) {
            true => Span::every(),
            false => Span::only(machines),
        },
    )
}

/// 主机上能用的运行环境。
pub fn runners(client: &mut Client) -> Result<Kinds> {
    client.require(fr_core::protocol::CAP_RUNNERS)?;
    client.call_as(runners::KINDS, json!({}))
}

/// `--runner` 写的（`docker image=node:22`），`with` 是 `--with` 写的各项；`-` 是不用。
pub fn runner(client: &mut Client, text: &str, with: &[String]) -> Result<Picked> {
    let (wanted, rest) = head(text);
    if wanted == "-" {
        return Ok(Picked::none());
    }
    let kinds = runners(client)?;
    if kinds.runners.is_empty() {
        return Err(out::usage(tr(
            "没有可用的运行环境，请先安装并启用提供运行环境的插件",
        )));
    }
    let key = pick(kinds.runners.iter().map(|kind| kind.key.as_str()), wanted)?;
    let kind = kinds.get(key).expect("刚挑出来的");
    let mut words = task::words(rest);
    words.extend(with.iter().cloned());
    let values = form::given(&kind.fields, &super::notify::parse(&kind.fields, &words)?);
    form::check(&kind.fields, &values).map_err(out::usage)?;
    Ok(Picked {
        runner: key.to_string(),
        values,
        label: String::new(),
    })
}

/// 选了什么写成一句；没选、说明了不用的是空的。
pub fn runner_text(client: &mut Client, picked: Option<&Picked>) -> String {
    let Some(picked) = runners::chosen(picked, None) else {
        return String::new();
    };
    match runners(client) {
        Ok(kinds) => kinds.text(&picked),
        Err(_) => picked.runner,
    }
}

/// `kuai session runners`。
pub fn print_runners(ctx: &Ctx) -> Result<()> {
    let mut client = Client::connect(true)?;
    let kinds = runners(&mut client)?;
    if ctx.json {
        return out::json(&json!(kinds));
    }
    if ctx.quiet {
        return out::ids(kinds.runners.iter().map(|kind| kind.key.as_str()));
    }
    let mut table = Table::new(&[trc("字段", "运行环境"), tr("名称"), tr("要填的")]);
    for kind in &kinds.runners {
        table.row(vec![
            kind.key.clone(),
            kind.name.clone(),
            fields(&kind.fields),
        ]);
    }
    table.print()
}
