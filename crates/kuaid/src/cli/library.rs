//! 插件库：`kuai plugin search`、没装的 `kuai plugin show`、`kuai plugin index`。

use std::path::Path;

use anyhow::{Result, anyhow};
use fr_core::i18n::tr;
use fr_core::library::{Intro, Item, ListAsk, Listed, Listing, ShowAsk, method as lm};
use fr_core::plugins::{Plugins, Source, State, method as m};
use fr_core::tf;
use serde_json::json;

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

fn listing(client: &mut Client, query: &str, refresh: bool) -> Result<Listing> {
    let ask = ListAsk {
        query: query.to_string(),
        refresh,
    };
    let found: Listing = client.call_as(lm::LIST, json!(ask))?;
    if found.fetched == 0 {
        return Err(anyhow!(
            "{}",
            tf!("无法加载插件库：{error}", error = found.error.as_str())
        ));
    }
    if !found.error.is_empty() {
        errln!(
            "{}",
            tf!(
                "插件库更新失败：{error}。以下为 {date} 的内容。",
                error = found.error.as_str(),
                date = out::local(found.fetched / 1000)
            )
        );
    }
    Ok(found)
}

/// 装没装、能不能装。
fn state(one: &Listed, installed: &Plugins) -> String {
    let found = (installed.plugins.iter()).find(|plugin| plugin.name == one.item.name);
    match found {
        Some(plugin) if plugin.newer.is_some() => tr("有新版本").to_string(),
        Some(plugin) if plugin.dev => tr("开发模式").to_string(),
        Some(plugin) if plugin.state == State::Broken => plugin.note.clone(),
        Some(plugin) => plugin.state.label().to_string(),
        None => one.blocked.clone(),
    }
}

/// `kuai plugin search`
pub fn search(ctx: &Ctx, client: &mut Client, query: &str, refresh: bool) -> Result<()> {
    let found = listing(client, query, refresh)?;
    if ctx.json {
        let mut all = json!(found);
        out::times(&mut all, &[], &["fetched"]);
        return out::json(&all);
    }
    if ctx.quiet {
        return out::ids(found.plugins.iter().map(|one| one.item.name.as_str()));
    }
    if found.plugins.is_empty() {
        errln!("{}", tr("没有匹配的插件"));
        return Ok(());
    }
    let installed: Plugins = client.call_as(m::LIST, json!({}))?;
    let mut table = Table::new(&[tr("名称"), tr("版本"), tr("用途"), tr("状态"), tr("说明")]);
    for one in &found.plugins {
        let kinds: Vec<&str> = (one.item.kinds().into_iter())
            .map(fr_core::offers::label)
            .collect();
        table.row(vec![
            one.item.name.clone(),
            one.item.version.clone(),
            kinds.join(tr("、")),
            state(one, &installed),
            one.item.about().to_string(),
        ]);
    }
    table.print()
}

/// 没装的 `kuai plugin show`：插件库里的介绍。库里也没有的是 None。
pub fn show(ctx: &Ctx, client: &mut Client, name: &str) -> Result<Option<()>> {
    let found = listing(client, "", false)?;
    let Some(one) = (found.plugins.iter()).find(|one| one.item.name == name) else {
        return Ok(None);
    };
    let ask = ShowAsk {
        name: name.to_string(),
    };
    let intro: Intro = client.call_as(lm::SHOW, json!(ask))?;
    if ctx.json {
        out::json(&json!({ "store": one, "source": found.source, "intro": intro }))?;
        return Ok(Some(()));
    }
    let item = &one.item;
    if ctx.quiet {
        out::ids([item.name.as_str()])?;
        return Ok(Some(()));
    }
    let state = match one.blocked.as_str() {
        "" => tr("未安装"),
        why => why,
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
    out::fields(&facts(item, &found.source))?;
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

fn facts<'a>(item: &Item, source: &str) -> Vec<(&'a str, String)> {
    let all = [
        (tr("系统"), item.os_shown()),
        (tr("客户端"), item.clients_shown()),
        (tr("需要"), item.needs().to_string()),
        (tr("更新于"), item.updated.clone()),
        (tr("来源"), format!("{source} {}", item.path)),
    ];
    (all.into_iter())
        .filter(|(_, value)| !value.is_empty())
        .collect()
}

/// `kuai plugin index`
pub fn index(ctx: &Ctx, dir: &str) -> Result<()> {
    let dir = absolute(dir);
    let (path, text) =
        crate::native::library::generate(Path::new(&dir)).map_err(|err| anyhow!("{err}"))?;
    std::fs::write(&path, &text)?;
    if ctx.json {
        return out::json(&serde_json::from_str::<serde_json::Value>(&text)?);
    }
    if !ctx.quiet {
        outln!("{}", tf!("已写入 {path}", path = path.display()));
    }
    Ok(())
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
