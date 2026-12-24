//! `kuai notify`：此主机上的通知渠道（见 `crate::native::notices`）：会话等待确认、定时任务没跑成时
//! 发到 Webhook、Telegram 这些地方。

use anyhow::Result;
use fr_core::form::{self, Field, Kind as FieldKind, Values};
use fr_core::i18n::tr;
use fr_core::notice::{Board, Channel, Destination, method as m};
use fr_core::secrets::SecretRef;
use fr_core::tf;
use serde_json::{Value, json};

use super::args::NotifyCmd;
use super::client::Client;
use super::out::{self, Ctx, Table};

pub fn notify(ctx: &Ctx, cmd: NotifyCmd) -> Result<()> {
    let mut client = Client::connect(true)?;
    let board: Board = client.call_as(m::LIST, json!({}))?;
    match cmd {
        NotifyCmd::List => print(ctx, &board),
        NotifyCmd::Types => types(ctx, &board),
        NotifyCmd::Kinds => kind_list(ctx, &board),
        NotifyCmd::Add {
            channel,
            values,
            name,
            on,
        } => {
            let found = channel_of(&board, &channel)?;
            let wanted = Destination {
                plugin: found.plugin.clone(),
                channel: found.id.clone(),
                name: name.unwrap_or_default(),
                kinds: match on {
                    Some(on) => kinds(&board, &on)?,
                    None => board.default_kinds(),
                },
                enabled: true,
                values: parse(&found.fields, &values)?,
                ..Destination::default()
            };
            let after: Board = client.call_as(m::SET, json!(wanted))?;
            let added = (after.destinations.iter())
                .find(|one| !board.destinations.iter().any(|old| old.id == one.id));
            match (ctx.json, ctx.quiet, added) {
                (true, _, _) => out::json(&after),
                (_, true, Some(one)) => out::ids([one.id.as_str()]),
                (_, _, Some(one)) => {
                    outln!("{}", tf!("已添加通知渠道 {id}", id = one.id.as_str()));
                    Ok(())
                }
                _ => Ok(()),
            }
        }
        NotifyCmd::Set {
            id,
            values,
            name,
            on,
            enable,
            disable,
        } => {
            let mut wanted = find(&board, &id)?.clone();
            let fields = (board.channel(&wanted.plugin, &wanted.channel))
                .map(|channel| channel.fields.clone())
                .unwrap_or_default();
            wanted.values = over(&fields, &wanted.values, &values)?;
            if let Some(name) = name {
                wanted.name = name;
            }
            if let Some(on) = on {
                wanted.kinds = kinds(&board, &on)?;
            }
            wanted.enabled = match (enable, disable) {
                (true, _) => true,
                (_, true) => false,
                _ => wanted.enabled,
            };
            let after: Board = client.call_as(m::SET, json!(wanted))?;
            done(ctx, &after, tf!("已更新通知渠道 {id}", id = id.as_str()))
        }
        NotifyCmd::Remove { id } => {
            let one = find(&board, &id)?;
            let kind = (board.channel(&one.plugin, &one.channel))
                .map_or(one.channel.clone(), |channel| channel.name.clone());
            let impact = [match one.name.is_empty() {
                true => tf!(
                    "将删除通知渠道 {id}（{kind}）和它存着的密码。",
                    id = id.as_str(),
                    kind
                ),
                false => tf!(
                    "将删除通知渠道 {id}（{kind}「{name}」）和它存着的密码。",
                    id = id.as_str(),
                    kind,
                    name = one.name.as_str()
                ),
            }];
            out::confirm(ctx, &impact, tr("确认删除？"))?;
            let after: Board = client.call_as(m::REMOVE, json!({ "id": id }))?;
            done(ctx, &after, tf!("已删除通知渠道 {id}", id = id.as_str()))
        }
        NotifyCmd::Test { id } => {
            find(&board, &id)?;
            let after: Board = client.call_as(m::TEST, json!({ "id": id }))?;
            done(ctx, &after, tr("测试通知已发送").to_string())
        }
    }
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

fn find<'a>(board: &'a Board, id: &str) -> Result<&'a Destination> {
    (board.destinations.iter())
        .find(|one| one.id == id)
        .ok_or_else(|| out::not_found(tr("通知渠道"), id))
}

/// 渠道的种类：`webhook`，几个插件都有时写 `插件名/webhook`。
fn channel_of<'a>(board: &'a Board, text: &str) -> Result<&'a Channel> {
    let found: Vec<&Channel> = match text.split_once('/') {
        Some((plugin, id)) => (board.channels.iter())
            .filter(|one| one.plugin == plugin && one.id == id)
            .collect(),
        None => board.channels.iter().filter(|one| one.id == text).collect(),
    };
    match found.as_slice() {
        [one] => Ok(one),
        [] => Err(out::not_found(tr("通知渠道的种类"), text)),
        _ => Err(out::usage(tf!(
            "多个插件提供 {id}，请写成「插件名/{id}」",
            id = text
        ))),
    }
}

/// `ask,disk-watch/low` → 各类的编号；`all` 是现在有的全部。
fn kinds(board: &Board, text: &str) -> Result<Vec<String>> {
    let all = || board.kinds.iter().map(|kind| kind.id.clone());
    if text.trim() == "all" {
        return Ok(all().collect());
    }
    (text.split(','))
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(|id| match all().any(|one| one == id) {
            true => Ok(id.to_string()),
            false => Err(out::usage(tf!(
                "没有这种通知类型：{id}。可用：{all}",
                id,
                all = all()
                    .chain(["all".to_string()])
                    .collect::<Vec<_>>()
                    .join(tr("、"))
            ))),
        })
        .collect()
}

/// 新填的盖在存着的（`kept`）上面。密码类没提到的不带：由 kuaid 照存着的，连到哪变了时它会要求重填。
pub(super) fn over(fields: &[Field], kept: &Values, pairs: &[String]) -> Result<Values> {
    let mut values = kept.clone();
    for field in fields.iter().filter(|one| one.kind == FieldKind::Secret) {
        values.remove(&field.id);
    }
    values.extend(parse(fields, pairs)?);
    Ok(values)
}

/// `名称=值` 照字段的种类换成值。`名称=` 是清掉（空的）。密码类只写名称的在终端里问，不在终端里时从标准输入
/// 读一行：写成参数会留在 shell 的历史里。
pub(super) fn parse(fields: &[Field], pairs: &[String]) -> Result<Values> {
    let mut values = Values::new();
    for pair in pairs {
        let (id, text) = match pair.split_once('=') {
            Some((id, text)) => (id, Some(text)),
            None => (pair.as_str(), None),
        };
        let field = (fields.iter())
            .find(|field| field.id == id)
            .ok_or_else(|| out::usage(tf!("没有这一项：{id}", id)))?;
        let asked;
        let text = match text {
            Some(text) => text,
            None if field.kind == FieldKind::Secret => {
                let prompt = format!("{}{}", field.shown(), tr("："));
                asked = super::data::read_secret(false, &prompt)?;
                if asked.trim().is_empty() {
                    return Err(out::usage(tf!("请填写「{name}」", name = field.shown())));
                }
                &asked
            }
            None => {
                return Err(out::usage(tf!(
                    "应写成「名称=值」：{text}",
                    text = pair.as_str()
                )));
            }
        };
        let invalid = || out::usage(tf!("「{id}」的值无效：{text}", id, text));
        let value = match field.kind {
            _ if text.trim().is_empty() => Value::from(""),
            FieldKind::Bool => Value::Bool(match text {
                "true" | "yes" | "on" | "1" => true,
                "false" | "no" | "off" | "0" => false,
                _ => return Err(invalid()),
            }),
            FieldKind::Number => match text.parse::<i64>() {
                Ok(whole) => json!(whole),
                Err(_) => json!(text.parse::<f64>().map_err(|_| invalid())?),
            },
            // 写成 {"from", "name"} 的是引用：从密钥来源取
            FieldKind::Secret => match SecretRef::read(text) {
                Some(one) => one.value(),
                None => Value::from(text),
            },
            _ => Value::from(text),
        };
        values.insert(id.to_string(), value);
    }
    Ok(values)
}

/// 一组字段现在填的，写成「名称=值」连着（密码类的写「已填」）。
pub(super) fn filled(fields: &[Field], values: &Values, set: &[String]) -> String {
    let parts: Vec<String> = (fields.iter())
        .filter_map(|field| {
            // 填了、不给看的只在 `set` 里
            let text = match values.get(&field.id) {
                None if set.contains(&field.id) => tr("已填").to_string(),
                value => form::value_text(field, value),
            };
            (!text.is_empty()).then(|| format!("{}={text}", field.id))
        })
        .collect();
    parts.join(" ")
}

fn print(ctx: &Ctx, board: &Board) -> Result<()> {
    if ctx.json {
        return out::json(board);
    }
    if ctx.quiet {
        return out::ids(board.destinations.iter().map(|one| one.id.as_str()));
    }
    if board.destinations.is_empty() {
        errln!("{}", tr("暂无通知渠道"));
        return Ok(());
    }
    let mut table =
        Table::new(&[tr("编号"), tr("名称"), tr("通知"), tr("状态"), tr("设置")]).cap(4, 56);
    for one in &board.destinations {
        let kinds: Vec<&str> = (one.kinds.iter()).map(|id| board.kind_name(id)).collect();
        let state = match (one.enabled, one.error.as_str()) {
            (false, _) => tr("已停用").to_string(),
            (true, "") => tr("已启用").to_string(),
            (true, error) => format!("{}{}{error}", tr("发送失败"), tr("：")),
        };
        let fields = (board.channel(&one.plugin, &one.channel))
            .map(|channel| channel.fields.as_slice())
            .unwrap_or_default();
        table.row(vec![
            one.id.clone(),
            board.name_of(one),
            kinds.join(tr("、")),
            state,
            filled(fields, &one.values, &one.set),
        ]);
    }
    table.print()
}

fn kind_list(ctx: &Ctx, board: &Board) -> Result<()> {
    if ctx.json {
        return out::json(&board.kinds);
    }
    if ctx.quiet {
        return out::ids(board.kinds.iter().map(|one| one.id.as_str()));
    }
    let mut table = Table::new(&[tr("编号"), tr("名称"), tr("插件"), tr("默认")]);
    for one in &board.kinds {
        table.row(vec![
            one.id.clone(),
            one.name.clone(),
            match one.plugin.as_str() {
                "" => tr("内置").to_string(),
                plugin => plugin.to_string(),
            },
            match one.default {
                true => tr("是").to_string(),
                false => tr("否").to_string(),
            },
        ]);
    }
    table.print()
}

fn types(ctx: &Ctx, board: &Board) -> Result<()> {
    if ctx.json {
        return out::json(&board.channels);
    }
    if ctx.quiet {
        return out::ids(board.channels.iter().map(|one| one.id.as_str()));
    }
    let mut table = Table::new(&[tr("种类"), tr("名称"), tr("插件"), tr("要填的")]);
    for channel in &board.channels {
        let fields: Vec<String> = (channel.fields.iter())
            .map(|field| {
                let mut text = field.id.clone();
                if !field.options.is_empty() {
                    text = format!("{text}（{}）", field.options.join("|"));
                }
                match field.required {
                    true => text,
                    false => format!("[{text}]"),
                }
            })
            .collect();
        table.row(vec![
            channel.id.clone(),
            channel.name.clone(),
            channel.plugin.clone(),
            fields.join(" "),
        ]);
    }
    table.print()
}
