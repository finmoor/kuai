//! 插件库：`kuai plugin search`、没装的 `kuai plugin show`、`kuai plugin source`。

use std::path::Path;

use anyhow::{Result, anyhow};
use fr_core::i18n::{tr, trc};
use fr_core::library::{
    self, Intro, Item, ListAsk, Listed, Listing, Origin, OriginAsk, ShowAsk, method as lm,
};
use fr_core::plugins::{Plugins, Source, State, method as m};
use fr_core::tf;
use serde_json::{Value, json};

use super::args::OriginCmd;
use super::client::Client;
use super::out::{self, Ctx, Table};
use super::path::absolute;

/// `kuai plugin add` 后面写的是什么：像路径的（有 `/`、`\`、`:`，`.`、`~` 开头）是目录，网址、`git@` 开头的是
/// git 地址，光一个名字的是插件库里的。同名的目录要写成 `./名字`，不猜：目录里的不一定是要的那个。
pub fn source_of(text: &str) -> Source {
    let text = text.trim();
    let mut ask = Source::default();
    if crate::native::is_git(text) {
        ask.source = text.to_string();
    } else if text.contains(['/', '\\', ':']) || text.starts_with(['.', '~']) || text.is_empty() {
        ask.source = absolute(text);
    } else {
        ask.store = text.to_string();
    }
    ask
}

/// 插件库里没有 `name`、当前目录里倒有这么个目录：提示怎么写。
pub fn hint(name: &str) {
    if super::client::remote().is_none() && Path::new(name).is_dir() {
        errln!(
            "{}",
            tf!("安装当前目录中的「{name}」请写成 ./{name}", name = name)
        );
    }
}

/// 读插件库。没读成的源写明；一个源都没读成过的报错。
fn listing(client: &mut Client, ask: &ListAsk) -> Result<Listing> {
    let found: Listing = client.call_as(lm::LIST, json!(ask))?;
    let failed: Vec<String> = (found.sources.iter())
        .filter(|one| !one.error.is_empty())
        .map(|one| {
            let why = one.trouble(&out::local(one.fetched / 1000));
            format!("{}{}{why}", one.label(), tr("："))
        })
        .collect();
    if !failed.is_empty() && found.sources.iter().all(|one| one.fetched == 0) {
        return Err(anyhow!("{}", failed.join("\n")));
    }
    for line in failed {
        errln!("{line}");
    }
    Ok(found)
}

/// 名称或地址说的是哪个插件源。
fn picked(found: &Listing, text: &str) -> Result<Origin> {
    (found.origin(text).cloned()).ok_or_else(|| out::not_found(trc("对象", "插件源"), text))
}

pub fn origin(client: &mut Client, text: &str) -> Result<Origin> {
    let ask = ListAsk {
        kept: true,
        ..ListAsk::default()
    };
    picked(&client.call_as(lm::LIST, json!(ask))?, text)
}

/// `--json` 里的一个插件源。
fn shown(origin: &Origin) -> Value {
    let mut one = json!(origin);
    one["label"] = json!(origin.label());
    out::times(&mut one, &[], &["fetched"]);
    one
}

/// 装没装、能不能装。
fn state(one: &Listed, installed: &Plugins) -> String {
    let found = (installed.plugins.iter()).find(|plugin| plugin.name == one.item.name);
    match found {
        Some(plugin) if !plugin.is_from(one) => tr("已安装同名插件").to_string(),
        Some(plugin) if plugin.newer.is_some() => tr("有新版本").to_string(),
        Some(plugin) if plugin.state == State::Broken => plugin.note.clone(),
        Some(plugin) => plugin.state.label().to_string(),
        None => one.blocked.clone(),
    }
}

/// `kuai plugin search`
pub fn search(
    ctx: &Ctx,
    client: &mut Client,
    query: &str,
    source: Option<String>,
    refresh: bool,
) -> Result<()> {
    let ask = ListAsk {
        query: query.to_string(),
        refresh,
        ..ListAsk::default()
    };
    let mut found = listing(client, &ask)?;
    if let Some(source) = source {
        let origin = picked(&found, &source)?;
        found.plugins.retain(|one| one.source == origin.url);
        found.sources = vec![origin];
    }
    if ctx.json {
        let sources: Vec<Value> = found.sources.iter().map(shown).collect();
        return out::json(&json!({ "plugins": found.plugins, "sources": sources }));
    }
    if ctx.quiet {
        return out::ids(found.plugins.iter().map(|one| one.item.name.as_str()));
    }
    if found.plugins.is_empty() {
        errln!("{}", tr("没有匹配的插件"));
        return Ok(());
    }
    let installed: Plugins = client.call_as(m::LIST, json!({}))?;
    let several = found.sources.len() > 1;
    let mut heads = vec![tr("名称"), tr("版本"), tr("用途"), tr("状态"), tr("说明")];
    if several {
        heads.insert(4, tr("来源"));
    }
    let mut table = Table::new(&heads);
    for one in &found.plugins {
        let kinds: Vec<&str> = (one.item.kinds().into_iter())
            .map(fr_core::offers::label)
            .collect();
        // 随 Kuai 提供的，用的不是库里的这一份
        let own = (installed.plugins.iter()).find(|plugin| plugin.builtin && plugin.is_from(one));
        let mut row = vec![
            one.item.name.clone(),
            own.map_or(&one.item.version, |own| &own.version).clone(),
            kinds.join(tr("、")),
            state(one, &installed),
            one.item.about().to_string(),
        ];
        if several {
            row.insert(4, library::label(&one.source, one.official));
        }
        table.row(row);
    }
    table.print()
}

/// `kuai plugin show`：没装的、写明了插件源的，看插件库里的介绍。库里没有的是 None。
pub fn show(
    ctx: &Ctx,
    client: &mut Client,
    name: &str,
    source: Option<String>,
    installed: &Plugins,
) -> Result<Option<()>> {
    let found = listing(client, &ListAsk::default())?;
    let source = match source {
        Some(source) => picked(&found, &source)?.url,
        None => String::new(),
    };
    let one = found.pick(&source, name).map_err(out::failed)?;
    let Some(one) = one else {
        return Ok(None);
    };
    let ask = ShowAsk {
        name: name.to_string(),
        source: one.source.clone(),
    };
    let intro: Intro = client.call_as(lm::SHOW, json!(ask))?;
    if ctx.json {
        let origin = found.origin(&one.source).map(shown);
        out::json(&json!({ "store": one, "source": origin, "intro": intro }))?;
        return Ok(Some(()));
    }
    let item = &one.item;
    if ctx.quiet {
        out::ids([item.name.as_str()])?;
        return Ok(Some(()));
    }
    let state = match state(one, installed) {
        state if state.is_empty() => tr("未安装").to_string(),
        state => state,
    };
    outln!("{} {}  {state}", item.name, item.version);
    outln!("{}", item.about());
    outln!();
    let mut table = Table::new(&[tr("功能"), tr("名称")]);
    for offer in &item.offers {
        table.row(vec![
            fr_core::offers::label(&offer.kind).to_string(),
            offer.shown().to_string(),
        ]);
    }
    table.print()?;
    outln!();
    outln!("{}", tr("启用后："));
    for point in one.points() {
        outln!("· {point}");
    }
    outln!();
    out::fields(&facts(item, one))?;
    if !intro.readme.is_empty() {
        outln!();
        outln!("{}", intro.readme.trim());
    }
    if !intro.changes.is_empty() {
        outln!();
        outln!("{}", tr("更新记录"));
        for release in &intro.changes {
            outln!("{} · {}", release.version, release.date);
            for item in &release.items {
                outln!("· {item}");
            }
        }
    }
    Ok(Some(()))
}

fn facts<'a>(item: &Item, one: &Listed) -> Vec<(&'a str, String)> {
    let source = match one.official {
        true => format!("{} {}", library::label(&one.source, true), one.source),
        false => one.source.clone(),
    };
    let all = [
        (tr("系统"), item.os_shown()),
        (tr("客户端"), item.clients_shown()),
        (tr("需要"), item.needs().to_string()),
        (tr("更新于"), item.updated.clone()),
        (tr("来源"), source),
    ];
    (all.into_iter())
        .filter(|(_, value)| !value.is_empty())
        .collect()
}

/// `kuai plugin source`
pub fn sources(ctx: &Ctx, client: &mut Client, cmd: OriginCmd) -> Result<()> {
    match cmd {
        OriginCmd::List => {
            let found: Listing = client.call_as(lm::LIST, json!(ListAsk::default()))?;
            if ctx.json {
                let sources: Vec<Value> = found.sources.iter().map(shown).collect();
                return out::json(&json!({ "sources": sources }));
            }
            if ctx.quiet {
                return out::ids(found.sources.iter().map(|one| one.url.as_str()));
            }
            let mut table = Table::new(&[tr("名称"), tr("插件"), tr("状态"), tr("地址")]);
            for one in &found.sources {
                let when = out::local(one.fetched / 1000);
                table.row(vec![
                    one.label(),
                    one.count.to_string(),
                    match one.error.is_empty() {
                        true => tf!("{time} 更新", time = when.as_str()),
                        false => one.trouble(&when),
                    },
                    one.url.clone(),
                ]);
            }
            table.print()
        }
        OriginCmd::Add { url } => {
            let url = library::address(&url);
            let ask = OriginAsk {
                url: match crate::native::is_git(&url) {
                    true => url,
                    false => absolute(&url),
                },
            };
            let origin: Origin = client.call_as(lm::ADD, json!(ask))?;
            if ctx.json {
                return out::json(&shown(&origin));
            }
            if ctx.quiet {
                return out::ids([origin.url.as_str()]);
            }
            let (label, count) = (origin.label(), origin.count);
            outln!(
                "{}",
                tf!(
                    "已添加插件源「{label}」，其中有 {count} 个插件",
                    label,
                    count
                )
            );
            Ok(())
        }
        OriginCmd::Remove { source } => {
            let origin = origin(client, &source)?;
            let installed: Plugins = client.call_as(m::LIST, json!({}))?;
            let label = origin.label();
            if let Some(line) = origin.removal(&installed) {
                out::confirm(ctx, &[line], &tf!("移除插件源「{label}」？", label))?;
            }
            let ask = OriginAsk {
                url: origin.url.clone(),
            };
            let _: Value = client.call_as(lm::REMOVE, json!(ask))?;
            if ctx.json {
                return out::json(&shown(&origin));
            }
            if !ctx.quiet {
                outln!("{}", tf!("已移除插件源「{label}」", label));
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 光一个名字是插件库里的_像路径的是目录_网址是_git() {
        for name in ["ntfy", "docker-reach", "My_Plugin"] {
            let ask = source_of(name);
            assert_eq!((ask.store.as_str(), ask.source.as_str()), (name, ""));
        }
        for dir in ["./ntfy", ".", "a/b", "a\\b", "~/x", "/x", "C:\\x"] {
            let ask = source_of(dir);
            assert!(ask.store.is_empty() && !ask.source.is_empty(), "{dir}");
        }
        for url in ["https://example.com/a.git", "git@example.com:a/b.git"] {
            let ask = source_of(url);
            assert_eq!((ask.store.as_str(), ask.source.as_str()), ("", url));
        }
    }
}
