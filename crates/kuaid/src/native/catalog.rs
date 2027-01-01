//! 插件带来的目录（清单 `[[catalog]]`）：在来源的名单里排一行，搜的时候问它（`catalog.search`）。

use fr_core::i18n::tr;
use fr_core::mcp::{self, Var};
use fr_core::mcp_market::Listed as Server;
use fr_core::offers::{Offer, What as Offered};
use fr_core::skills::{self, Listed as Skill};
use fr_core::source::{Ask, Items, Kind, PAGE, Source, What};
use fr_plugin::proto::{CatalogEntry, CatalogFound, CatalogSearch};

use super::Native;

/// 名称、说明最多几个字
const LINE: usize = 300;

fn line(text: &str) -> String {
    let plain = text.chars().map(|c| if c.is_control() { ' ' } else { c });
    let text: String = plain.collect();
    text.trim().chars().take(LINE).collect()
}

/// 名单里的一行。
fn row(offer: &Offer, has: &[What]) -> Source {
    Source {
        url: offer.key(),
        kind: Kind::Plugin,
        name: offer.shown().to_string(),
        alone: true,
        skills: has.contains(&What::Skill).into(),
        servers: has.contains(&What::Mcp).into(),
        ..Source::default()
    }
}

/// 一个技能；不是 git 地址、名称不合规的不要。
fn skill(one: &CatalogEntry) -> Option<Skill> {
    let known = matches!(skills::source(&one.git), Some(skills::Source::Git { .. }));
    (known && skills::is_name(&one.name)).then(|| Skill {
        name: one.name.clone(),
        about: line(&one.about),
        source: one.git.clone(),
        path: one.path.clone(),
        ..Skill::default()
    })
}

/// 一个 MCP 服务，写法同 `.mcp.json` 里的一条。
fn server(key: &str, one: &CatalogEntry) -> Option<Server> {
    let mut entry = mcp::json_entry(&one.name, &one.server)?;
    entry.server.name = line(&one.name);
    for given in &one.vars {
        let var = Var {
            name: given.name.clone(),
            value: match given.secret {
                true => String::new(),
                false => given.value.clone(),
            },
            secret: given.secret,
            ..Var::default()
        };
        let vars = &mut entry.server.vars;
        match vars.iter_mut().find(|one| one.name == given.name) {
            Some(old) => {
                old.secret = given.secret;
                old.value = var.value;
            }
            None => vars.push(var),
        }
        entry.secrets.remove(&given.name);
    }
    entry.server.wrong().is_none().then(|| Server {
        id: format!("{key}/{}", one.name),
        name: entry.server.name.clone(),
        about: line(&one.about),
        version: line(&one.version),
        site: match one.site.starts_with("https://") {
            true => one.site.clone(),
            false => String::new(),
        },
        hints: (one.vars.iter().filter(|var| !var.about.is_empty()))
            .map(|var| (var.name.clone(), line(&var.about)))
            .collect(),
        entry: Some(entry),
        ..Server::default()
    })
}

impl Native {
    fn catalogs(&self) -> impl Iterator<Item = (Offer, Vec<What>)> {
        (self.0.plugins.of_kind("catalog")).filter_map(|offer| match &offer.what {
            Offered::Catalog { has } => {
                let has = has.clone();
                Some((offer, has))
            }
            _ => None,
        })
    }

    /// `source.list` 里插件带来的几行。
    pub fn catalog_rows(&self) -> Vec<Source> {
        (self.catalogs())
            .map(|(offer, has)| row(&offer, &has))
            .collect()
    }

    /// `source.items`：`ask.url` 不是插件带来的是 None。
    pub fn catalog_items(&self, ask: &Ask) -> Option<Result<Items, String>> {
        let (offer, has) = (self.catalogs()).find(|(offer, _)| offer.key() == ask.url)?;
        if !has.contains(&ask.what) {
            return Some(Ok(Items::default()));
        }
        let search = CatalogSearch {
            catalog: offer.id.clone(),
            kind: ask.what,
            query: ask.query.trim().to_string(),
            next: ask.next.clone(),
            limit: PAGE,
            by: Default::default(),
        };
        let found: Result<CatalogFound, _> = (self.0.plugins.get(&offer.plugin))
            .and_then(|running| running.call("catalog.search", &search));
        Some(match found {
            Ok(found) => Ok(items(&offer.key(), ask.what, found)),
            Err(err) => Err(err.said()),
        })
    }
}

/// 照要的那一样收拾；写得不对的不列，少了几个说一声。
fn items(key: &str, what: What, found: CatalogFound) -> Items {
    let list = &found.items[..found.items.len().min(PAGE)];
    let mut made = Items {
        next: found.next.clone(),
        ..Items::default()
    };
    match what {
        What::Skill => made.skills = list.iter().filter_map(skill).collect(),
        What::Mcp => made.servers = list.iter().filter_map(|one| server(key, one)).collect(),
    }
    let bad = list.len() - made.skills.len() - made.servers.len();
    if bad > 0 {
        crate::daemon::log(&format!("{bad} invalid entries from {key}"));
    }
    if bad > 0 && bad == list.len() {
        made.error = tr("内容无法识别").to_string();
    }
    made
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_plugin::proto::CatalogVar;
    use serde_json::json;

    fn found(entries: Vec<CatalogEntry>) -> CatalogFound {
        CatalogFound {
            items: entries,
            next: "2".into(),
        }
    }

    #[test]
    fn 插件给的服务_要填的照它写的_写得不对的不列() {
        let good = CatalogEntry {
            name: "Team DB".into(),
            about: "查库\n第二行".into(),
            version: "1.2.0".into(),
            site: "http://plain.test".into(),
            server: json!({ "command": "npx", "args": ["-y", "@team/db@1.2.0"],
                "env": { "DB_TOKEN": "${DB_TOKEN}", "REGION": "cn" } }),
            vars: vec![CatalogVar {
                name: "DB_TOKEN".into(),
                about: "在内网申请".into(),
                value: "别写在这里".into(),
                secret: true,
            }],
            ..CatalogEntry::default()
        };
        let bad = CatalogEntry {
            name: "空的".into(),
            server: json!({}),
            ..CatalogEntry::default()
        };
        let made = items("team-kit/hub", What::Mcp, found(vec![good, bad]));
        assert_eq!((made.servers.len(), made.next.as_str()), (1, "2"));
        let one = &made.servers[0];
        assert_eq!((&*one.id, &*one.site), ("team-kit/hub/Team DB", ""));
        assert_eq!(one.hints["DB_TOKEN"], "在内网申请");
        let entry = one.entry.as_ref().unwrap();
        assert_eq!(entry.server.at(), "npx -y @team/db@1.2.0");
        let token = entry.server.vars.iter().find(|var| var.name == "DB_TOKEN");
        let token = token.unwrap();
        assert!(token.secret && token.value.is_empty() && entry.secrets.is_empty());
    }

    #[test]
    fn 插件给的技能_只认_git_地址() {
        let one = |name: &str, git: &str| CatalogEntry {
            name: name.into(),
            git: git.into(),
            path: "skills/x".into(),
            ..CatalogEntry::default()
        };
        let list = vec![
            one("release-notes", "https://git.example.com/team/skills"),
            one("bad name", "https://git.example.com/team/skills"),
            one("local", ""),
        ];
        let made = items("team-kit/hub", What::Skill, found(list));
        assert_eq!(made.skills.len(), 1);
        assert_eq!(made.skills[0].path, "skills/x");
        let none = items("team-kit/hub", What::Skill, found(vec![one("x", "")]));
        assert!(!none.error.is_empty());
    }
}
