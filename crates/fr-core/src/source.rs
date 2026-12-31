//! 来源（`source.*`）：一个地址，里面有什么由 Kuai 认，插件、技能、MCP 共用一份名单。
//!
//! 只认各家现有的写法，不另定一种：仓库、文件夹里的 `SKILL.md`、`.mcp.json`、`server.json`、`plugins/*/plugin.toml`、
//! Claude Code 的插件市场；照 Generic Registry API 的 MCP 目录；照 Agent Skills Discovery 发布技能的网站。这里只算
//! 该读哪些文件、读出来是什么，取由 kuaid 做（`kuaid/src/native/library.rs`）。

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::i18n::tr;
use crate::mcp::json_entry;
use crate::mcp_market::{self, Listed as Server};
use crate::skills::{self, FILE, Listed as Skill};

/// 官方的 MCP 目录、技能目录：内置，能关，不能移除
pub const REGISTRY: &str = "https://registry.modelcontextprotocol.io";
pub const SKILLS_SH: &str = "https://skills.sh";

/// 找 `SKILL.md`、`.mcp.json` 最多往下几层
pub const DEEP: usize = 6;
/// 一个来源最多列几个
pub const MOST: usize = 1000;
/// 目录一次列几个
pub const PAGE: usize = 30;

pub mod method {
    /// 名单（[`ListAsk`](super::ListAsk)），回 [`Source`](super::Source) 的数组
    pub const LIST: &str = "source.list";
    /// 添加（[`Add`](super::Add)），读得到内容才加，回 [`Source`](super::Source)
    pub const ADD: &str = "source.add";
    /// 移除（[`Remove`](super::Remove)）
    pub const REMOVE: &str = "source.remove";
    /// 改设置（[`Set`](super::Set)），回 [`Source`](super::Source)
    pub const SET: &str = "source.set";
    /// 一个来源里的技能、MCP 服务（[`Ask`](super::Ask)），回 [`Items`](super::Items)
    pub const ITEMS: &str = "source.items";
}

/// 哪一种。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// git 仓库
    #[default]
    Git,
    /// 此主机的文件夹
    Dir,
    /// MCP 目录
    Registry,
    /// 发布技能的网站
    Site,
    /// skills.sh
    Market,
    /// 插件带来的（`[[catalog]]`）
    Plugin,
}

impl Kind {
    /// 内容在别处、搜的时候才问：搜索词会发出去。
    pub fn asks(self) -> bool {
        matches!(self, Kind::Registry | Kind::Market | Kind::Plugin)
    }
}

/// 名单里的一个。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Source {
    /// 地址，也是编号；插件带来的是 `插件/编号`
    pub url: String,
    pub kind: Kind,
    pub name: String,
    /// 内置的：不能移除
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub builtin: bool,
    /// 关着：不列、不问
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
    /// 自动加入新增的技能
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub auto: bool,
    /// 填了请求头的名称
    #[serde(skip_serializing_if = "String::is_empty")]
    pub header: String,
    /// 只在这台主机上，不同步
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub alone: bool,
    /// 各有几个；[`Kind::asks`] 的不数
    pub plugins: u32,
    pub skills: u32,
    pub servers: u32,
    /// 内容是什么时候读的（1970 年以来的毫秒数）；0 是还没读成过
    pub fetched: u64,
    /// 刚才没读成的原因：内容是上次的
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
}

impl Source {
    /// 里面有没有 `what`；问了才知道的当有。
    pub fn has(&self, what: What) -> bool {
        match (self.kind, what) {
            (Kind::Registry, _) => what == What::Mcp,
            (Kind::Market, _) => what == What::Skill,
            (Kind::Plugin, _) => match what {
                What::Skill => self.skills > 0,
                What::Mcp => self.servers > 0,
            },
            (_, What::Skill) => self.skills > 0,
            (_, What::Mcp) => self.servers > 0,
        }
    }
}

/// 要哪一样。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    #[default]
    Skill,
    Mcp,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ListAsk {
    /// 都重新读一遍
    pub refresh: bool,
}

/// `source.add`。`header`、`value` 是目录、网站要的一个请求头，值进密钥库。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Add {
    pub url: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub header: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub value: String,
    /// 自动加入新增的技能
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub auto: bool,
}

/// `source.remove`；`skills`：装着的技能一起删。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Remove {
    pub url: String,
    pub skills: bool,
}

/// `source.set`：没写的不动。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Set {
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub off: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto: Option<bool>,
}

/// `source.items`；`next` 是上一页给的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ask {
    pub url: String,
    pub what: What,
    pub query: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub next: String,
    pub refresh: bool,
}

/// 一个来源里的几个。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Items {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<Skill>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub servers: Vec<Server>,
    /// 还有：接着列要带的
    #[serde(skip_serializing_if = "String::is_empty")]
    pub next: String,
    /// 内容是什么时候读的；当场问来的是 0
    pub fetched: u64,
    /// 没读成的原因：内容是上次的
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
}

impl Items {
    /// 留下搜到的。
    pub fn filter(mut self, query: &str) -> Items {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let hit = |texts: &[&str]| {
            let text = texts.join("\n").to_lowercase();
            words.iter().all(|word| text.contains(word))
        };
        (self.skills).retain(|one| hit(&[&one.name, &one.about]));
        (self.servers).retain(|one| hit(&[&one.id, &one.name, &one.about]));
        self
    }
}

/// 名单上写的名称，照地址算：来源自己起的不作数，免得冒充。
pub fn name_of(url: &str, kind: Kind, official: bool) -> String {
    match (kind, url) {
        (Kind::Registry, REGISTRY) => tr("MCP 官方目录").to_string(),
        (Kind::Market, _) => "skills.sh".to_string(),
        (Kind::Registry | Kind::Site, _) => {
            let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
            rest.trim_end_matches('/').to_string()
        }
        _ => crate::library::label(url, official),
    }
}

// ---------- 仓库、文件夹 ----------

/// 一个文件拿来做什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    /// 技能的说明
    Skill,
    /// Claude Code 项目、插件的 `.mcp.json`
    Mcp,
    /// 照目录的格式写的一个服务
    Server,
    /// Claude Code 的插件、插件市场：里面写着的 `mcpServers`
    Claude,
}

/// 仓库里的 `path`（`/` 分隔）要不要读。
pub fn role(path: &str) -> Option<Role> {
    let parts: Vec<&str> = path.split('/').collect();
    let (file, dirs) = parts.split_last()?;
    // 依赖、测试用的样子里也有，那些不是给人装的
    let skip = |dir: &&str| {
        matches!(
            *dir,
            "node_modules" | "vendor" | "target" | "dist" | ".git" | "fixtures" | "testdata"
        )
    };
    if dirs.len() > DEEP || dirs.iter().any(skip) {
        return None;
    }
    match *file {
        FILE => Some(Role::Skill),
        ".mcp.json" => Some(Role::Mcp),
        "server.json" => Some(Role::Server),
        "plugin.json" | "marketplace.json" if dirs.last() == Some(&".claude-plugin") => {
            Some(Role::Claude)
        }
        _ => None,
    }
}

/// 读出来的 `files`（路径、内容）里有哪些技能、服务。`at` 是来源的地址。写得不对的不列，原因照 `wrong` 说一声。
pub fn gather(at: &str, files: &[(String, String)], wrong: &mut dyn FnMut(&str, &str)) -> Items {
    let mut made = Items::default();
    let mut named = BTreeSet::new();
    let mut known = BTreeSet::new();
    let mut files: Vec<(Role, &str, &str)> = (files.iter())
        .filter_map(|(path, text)| Some((role(path)?, path.as_str(), text.as_str())))
        .collect();
    // 同名的留浅的那个：市场仓库常把同一个技能放在两处
    files.sort_by_key(|(role, path, _)| (*role, path.matches('/').count(), *path));
    for (role, path, text) in files {
        if role == Role::Skill {
            let dir = path
                .strip_suffix(FILE)
                .unwrap_or(path)
                .trim_end_matches('/');
            match skill(at, dir, text) {
                Some(one) if made.skills.len() < MOST && named.insert(one.name.clone()) => {
                    made.skills.push(one);
                }
                Some(_) => {}
                None => wrong(path, "invalid skill name"),
            }
            continue;
        }
        let found = match role {
            Role::Server => mcp_market::read_one(text),
            _ => servers(path, text),
        };
        let Some(found) = found else {
            wrong(path, "not valid JSON");
            continue;
        };
        for one in found {
            // 同一个服务写在几个文件里的只列一次
            let same = one.entry.as_ref().map(|entry| entry.server.at());
            if made.servers.len() < MOST && known.insert((one.name.clone(), same)) {
                made.servers.push(one);
            }
        }
    }
    made.skills.sort_by(|a, b| a.name.cmp(&b.name));
    made
}

/// 目录 `dir` 里的一个技能。
fn skill(at: &str, dir: &str, text: &str) -> Option<Skill> {
    let (name, about) = skills::head(text);
    let folder = dir.rsplit('/').next().unwrap_or_default();
    let name = match skills::is_name(&name) {
        true => name,
        false => folder.to_string(),
    };
    skills::is_name(&name).then(|| Skill {
        name,
        about,
        source: at.to_string(),
        path: dir.to_string(),
        ..Skill::default()
    })
}

/// `mcpServers` 里的几个：`.mcp.json` 的，Claude Code 插件和市场写着的。JSON 不对的是 None。
fn servers(path: &str, text: &str) -> Option<Vec<Server>> {
    let all: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let mut found = Vec::new();
    let mut take = |value: &Value| {
        for (name, one) in value.as_object().into_iter().flatten() {
            if let Some(entry) = json_entry(name, one) {
                found.push(Server {
                    id: format!("{path}#{name}"),
                    name: name.clone(),
                    entry: Some(entry),
                    ..Server::default()
                });
            }
        }
    };
    // `.mcp.json` 也有不套一层的写法
    match all.get("mcpServers") {
        Some(map) => take(map),
        None if path.ends_with(".mcp.json") => take(&all),
        None => {}
    }
    for plugin in all["plugins"].as_array().into_iter().flatten() {
        take(&plugin["mcpServers"]);
    }
    // 插件自己目录里的程序（`${CLAUDE_PLUGIN_ROOT}`）离开插件跑不起来
    found.retain(|one| {
        let text = serde_json::to_string(&one.entry).unwrap_or_default();
        !text.contains("CLAUDE_PLUGIN_ROOT")
    });
    Some(found)
}

// ---------- 网站 ----------

/// 网站的清单在哪。
pub fn index_url(site: &str) -> String {
    format!(
        "{}/.well-known/agent-skills/index.json",
        site.trim_end_matches('/')
    )
}

/// 清单照哪几版写的认得
const SCHEMAS: &str = "https://schemas.agentskills.io/discovery/0.2.";

/// 网站上的一个技能怎么取。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artifact {
    pub url: String,
    /// `sha256:<64 个十六进制>`
    pub digest: String,
    /// 是压缩包，不是单个 `SKILL.md`
    #[serde(default)]
    pub archive: bool,
}

/// 清单 `text` 里的技能；版本不认识、不是清单的是 None。
pub fn index(site: &str, text: &str) -> Option<Vec<Skill>> {
    let all: Value = serde_json::from_str(text).ok()?;
    if !all["$schema"].as_str()?.starts_with(SCHEMAS) {
        return None;
    }
    let one = |one: &Value| {
        let text = |name: &str| one[name].as_str().unwrap_or_default().to_string();
        let digest = text("digest");
        let hex = digest.strip_prefix("sha256:")?;
        let sound = hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit());
        let archive = match one["type"].as_str()? {
            "skill-md" => false,
            "archive" => true,
            _ => return None,
        };
        let name = text("name");
        (sound && skills::is_name(&name)).then(|| Skill {
            name,
            about: text("description"),
            source: site.to_string(),
            artifact: Some(Artifact {
                url: join(site, &text("url")),
                digest,
                archive,
            }),
            ..Skill::default()
        })
    };
    let list = all["skills"].as_array()?;
    Some(list.iter().filter_map(one).take(MOST).collect())
}

/// 清单里写的网址：整个的，从网站根算的，挨着清单的。
fn join(site: &str, url: &str) -> String {
    if url.starts_with("https://") || url.starts_with("http://") {
        return url.to_string();
    }
    let index = index_url(site);
    let base = match url.starts_with('/') {
        // `协议://主机` 之后的头一个 `/`
        true => index
            .match_indices('/')
            .nth(2)
            .map_or(index.as_str(), |(at, _)| &index[..at]),
        false => index.trim_end_matches("index.json").trim_end_matches('/'),
    };
    format!("{base}/{}", url.trim_start_matches('/'))
}

/// 一个来源里的技能按仓库分好的段：同一个仓库两个以上的单独一段，其余的归在一起（段名空着）。照头一次出现的先后。
pub fn by_repo(list: &[Skill]) -> Vec<(String, Vec<usize>)> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for one in list {
        *counts.entry(&one.source).or_default() += 1;
    }
    let mut made: Vec<(String, Vec<usize>)> = Vec::new();
    let mut rest = Vec::new();
    for (at, one) in list.iter().enumerate() {
        if counts[one.source.as_str()] < 2 {
            rest.push(at);
            continue;
        }
        match made.iter_mut().find(|(name, _)| *name == one.source) {
            Some((_, group)) => group.push(at),
            None => made.push((one.source.clone(), vec![at])),
        }
    }
    if !rest.is_empty() {
        made.push((String::new(), rest));
    }
    made
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(list: &[(&str, &str)]) -> Vec<(String, String)> {
        (list.iter())
            .map(|(path, text)| (path.to_string(), text.to_string()))
            .collect()
    }

    #[test]
    fn 仓库里认得出技能和服务() {
        let all = files(&[
            (
                "skills/pdf/SKILL.md",
                "---\nname: pdf\ndescription: Read PDFs\n---\n",
            ),
            (
                "copy/deep/pdf/SKILL.md",
                "---\nname: pdf\ndescription: Older\n---\n",
            ),
            ("tools/Bad Name/SKILL.md", "no head"),
            ("node_modules/x/SKILL.md", "---\nname: x\n---\n"),
            (
                ".mcp.json",
                r#"{"mcpServers":{"docs":{"type":"http","url":"https://mcp.x.test/"}}}"#,
            ),
            (
                "plugins/a/.mcp.json",
                r#"{"local":{"command":"${CLAUDE_PLUGIN_ROOT}/run"},"db":{"command":"npx","args":["-y","db"]}}"#,
            ),
            (
                ".claude-plugin/marketplace.json",
                r#"{"plugins":[{"name":"b","mcpServers":{"docs":{"url":"https://mcp.x.test/"}}}]}"#,
            ),
            ("server.json", "nope"),
        ]);
        let mut wrong = Vec::new();
        let made = gather("me/kit", &all, &mut |path, _| wrong.push(path.to_string()));
        assert_eq!(made.skills.len(), 1);
        assert_eq!(
            (
                &*made.skills[0].about,
                &*made.skills[0].path,
                &*made.skills[0].source
            ),
            ("Read PDFs", "skills/pdf", "me/kit")
        );
        let names: Vec<&str> = made.servers.iter().map(|one| &*one.name).collect();
        assert_eq!(names, ["docs", "db"]);
        assert_eq!(wrong, ["tools/Bad Name/SKILL.md", "server.json"]);
        assert!(role("a/b/c/d/e/f/g/SKILL.md").is_none() && role("plugin.json").is_none());
        // 搜：几个词都要有，不分大小写
        assert_eq!(made.clone().filter("read PDF").skills.len(), 1);
        assert!(made.filter("read word").skills.is_empty());
    }

    #[test]
    fn 网站的清单_版本不认识的不读() {
        let digest = format!("sha256:{}", "a1".repeat(32));
        let text = |schema: &str| {
            serde_json::json!({ "$schema": schema, "skills": [
                { "name": "review", "type": "skill-md", "description": "Review", "digest": digest,
                  "url": "/.well-known/agent-skills/review/SKILL.md" },
                { "name": "deploy", "type": "archive", "description": "", "digest": digest,
                  "url": "deploy.tar.gz" },
                { "name": "new", "type": "later", "digest": digest, "url": "x" },
                { "name": "loose", "type": "skill-md", "digest": "md5:1", "url": "x" },
            ] })
            .to_string()
        };
        let site = "https://x.test/docs";
        let made = index(site, &text(&format!("{SCHEMAS}0/schema.json"))).unwrap();
        let urls: Vec<(String, bool)> = (made.iter())
            .filter_map(|one| one.artifact.clone())
            .map(|one| (one.url, one.archive))
            .collect();
        let want = [
            (
                "https://x.test/.well-known/agent-skills/review/SKILL.md",
                false,
            ),
            (
                "https://x.test/docs/.well-known/agent-skills/deploy.tar.gz",
                true,
            ),
        ];
        assert_eq!(urls, want.map(|(url, archive)| (url.to_string(), archive)));
        assert!(
            index(
                site,
                &text("https://schemas.agentskills.io/discovery/1.0.0/schema.json")
            )
            .is_none()
        );
        assert!(index(site, "<html>").is_none());
    }

    #[test]
    fn 按仓库分段_只有一个的归在一起() {
        let one = |name: &str, source: &str| Skill {
            name: name.into(),
            source: source.into(),
            ..Skill::default()
        };
        let list = [
            one("a", "x/1"),
            one("b", "x/2"),
            one("c", "x/1"),
            one("d", "x/3"),
        ];
        assert_eq!(
            by_repo(&list),
            [("x/1".to_string(), vec![0, 2]), (String::new(), vec![1, 3])]
        );
    }
}
