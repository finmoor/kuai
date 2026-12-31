//! `kuai source`：来源的名单，插件、技能、MCP 共用一份（[`fr_core::source`]）。`kuai plugin source` 是同一份。

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::library::Origin;
use fr_core::plugins::{Plugins, method as plugins};
use fr_core::protocol::CAP_SOURCES;
use fr_core::source::{Add, Ask, Items, Source, What, method as m};
use fr_core::tf;
use serde_json::json;

use super::args::SourceCmd;
use super::client::Client;
use super::out::{self, Ctx, Table};

pub fn source(ctx: &Ctx, cmd: SourceCmd) -> Result<()> {
    let mut client = Client::connect(true)?;
    client.require(CAP_SOURCES)?;
    match cmd {
        SourceCmd::List { refresh } => {
            let all: Vec<Source> = client.call_as(m::LIST, json!({ "refresh": refresh }))?;
            list(ctx, &all)
        }
        SourceCmd::Add { url, header, auto } => {
            let ask = Add {
                url: local(&url),
                value: match &header {
                    Some(name) => super::tty::secret(&tf!("{name} 的值：", name = name.as_str()))?,
                    None => String::new(),
                },
                header: header.unwrap_or_default(),
                auto,
            };
            let made: Source = client.call_as(m::ADD, json!(ask))?;
            if ctx.json {
                return out::json(&made);
            }
            if ctx.quiet {
                return out::ids([made.url.as_str()]);
            }
            outln!(
                "{}",
                tf!(
                    "已添加来源「{name}」：{what}",
                    name = made.name.as_str(),
                    what = counts(&made)
                )
            );
            Ok(())
        }
        SourceCmd::Remove { source, skills } => {
            let all: Vec<Source> = client.call_as(m::LIST, json!({}))?;
            let one = find(&all, &source)?;
            let mut impact = vec![tf!("将移除来源「{name}」。", name = one.name.as_str())];
            let installed: Plugins = client.call_as(plugins::LIST, json!({}))?;
            let origin = Origin {
                url: one.url.clone(),
                ..Origin::default()
            };
            impact.extend(origin.removal(&installed));
            impact.push(match skills {
                true => tr("从中安装的技能也将删除。").into(),
                false => tr("已安装的插件、技能和 MCP 服务继续可用，不再检查更新。").into(),
            });
            out::confirm(ctx, &impact, tr("确认移除？"))?;
            client.call(m::REMOVE, json!({ "url": one.url, "skills": skills }))?;
            if !ctx.quiet && !ctx.json {
                outln!("{}", tf!("已移除来源「{name}」", name = one.name.as_str()));
            }
            Ok(())
        }
    }
}

/// 名称或地址说的是哪一个。
fn find<'a>(all: &'a [Source], text: &str) -> Result<&'a Source> {
    let key = fr_core::library::key(&fr_core::library::address(&local(text)));
    (all.iter())
        .find(|one| one.name == text || fr_core::library::key(&one.url) == key)
        .ok_or_else(|| out::not_found(tr("来源"), text))
}

/// 像路径的写成绝对的：常驻进程不知道在哪个目录里敲的。`a/b` 是 GitHub 上的仓库；只有一个名字的，这里有同名的
/// 文件夹就是它。
fn local(text: &str) -> String {
    let path = std::path::Path::new(text);
    let marked = text.starts_with(['.', '/', '~', '\\']) || path.is_absolute();
    let here = !text.contains(['/', '\\', ':']) && super::client::remote().is_none();
    match marked || (here && path.is_dir()) {
        true => super::skill::path_arg(text),
        false => text.to_string(),
    }
}

/// 「3 个插件、12 个技能」；公开目录的写要搜才知道。
fn counts(one: &Source) -> String {
    let counts = [
        (one.plugins > 0).then(|| tf!("{n} 个插件", n = one.plugins)),
        (one.skills > 0).then(|| tf!("{n} 个技能", n = one.skills)),
        (one.servers > 0).then(|| tf!("{n} 个 MCP 服务", n = one.servers)),
    ];
    let counts: Vec<String> = counts.into_iter().flatten().collect();
    match one.kind.asks() {
        true => tr("搜索时查询").into(),
        false => counts.join(tr("、")),
    }
}

fn list(ctx: &Ctx, all: &[Source]) -> Result<()> {
    if ctx.json {
        return out::json(&all);
    }
    if ctx.quiet {
        return out::ids(all.iter().map(|one| one.url.as_str()));
    }
    let mut table = Table::new(&[tr("名称"), tr("内容"), tr("状态"), tr("地址")]).cap(2, 60);
    for one in all {
        let state = match (one.error.is_empty(), one.off, one.auto) {
            (false, ..) => one.error.clone(),
            (_, true, _) => tr("已关闭").into(),
            (_, _, true) => tr("自动加入新增的技能").into(),
            _ => String::new(),
        };
        table.row(vec![one.name.clone(), counts(one), state, one.url.clone()]);
    }
    table.print()
}

/// 在各个来源里搜：一个来源没问成的写在标准错误上，别的照列。
pub fn search(client: &mut Client, what: What, query: &str) -> Result<Vec<(Source, Items)>> {
    client.require(CAP_SOURCES)?;
    let all: Vec<Source> = client.call_as(m::LIST, json!({}))?;
    let mut made = Vec::new();
    for one in all.into_iter().filter(|one| !one.off && one.has(what)) {
        let ask = Ask {
            url: one.url.clone(),
            what,
            query: query.into(),
            ..Ask::default()
        };
        let items: Items = client.call_as(m::ITEMS, json!(ask))?;
        if !items.error.is_empty() {
            errln!(
                "{}",
                tf!(
                    "无法读取来源「{label}」：{err}",
                    label = one.name.as_str(),
                    err = items.error.as_str()
                )
            );
        }
        made.push((one, items));
    }
    Ok(made)
}
