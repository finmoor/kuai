//! 托管平台的网页：从远程地址推出仓库的网页地址，拼出提交、分支、创建合并请求的链接。
//!
//! 只拼地址，不联网、不登录。各家网页的路径写成模板（[`Def`]）：自带的几家在 [`OWN`]，插件带来的
//! （清单 `[[forge]]`）一个写法，还能读合并请求、检查（[`crate::forge`]）。github.com 这几个公开的站点直接
//! 认得是哪种平台；自己搭的（GitLab、Gitea……）地址上看不出来，要指定一次，按主机名记住。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::i18n::tr;
use crate::link_rule::{fill, holes, opens};
use crate::offers::{Offer, What};
use crate::tf;

/// 平台能做的几件事（[`Def::features`]）：列出合并请求、列出检查、创建合并请求。
pub const FEATURES: [&str; 3] = ["requests", "checks", "create"];

/// 一种平台的网页怎么写。模板里的 `{web}` 是仓库首页，`{owner}`、`{repo}` 是所有者和仓库名；空着的
/// 就是没有这种网页。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Def {
    /// 公开的站点：这些主机名直接认作它
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<String>,
    /// 「合并请求」在它那里的叫法；`request_en` 是英文的
    #[serde(skip_serializing_if = "String::is_empty")]
    pub request: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub request_en: String,
    /// 一个提交：`{id}`
    #[serde(skip_serializing_if = "String::is_empty")]
    pub commit: String,
    /// 一个分支：`{branch}`
    #[serde(skip_serializing_if = "String::is_empty")]
    pub branch: String,
    /// 从 `{source}` 创建合并到 `{target}` 的请求
    #[serde(skip_serializing_if = "String::is_empty")]
    pub new: String,
    /// 不知道合并到哪个分支时用的：只有 `{source}`
    #[serde(skip_serializing_if = "String::is_empty")]
    pub new_plain: String,
    /// 除了打开网页还能做哪几件（[`FEATURES`]），由插件做
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
}

impl Def {
    /// 清单里写得对不对。`id`：报错时说是哪一个。
    pub fn check(&self, id: &str) -> Result<(), String> {
        let named = |host: &String| {
            !host.is_empty() && !host.contains(|c: char| c == '/' || c == '@' || c.is_whitespace())
        };
        if let Some(host) = self.hosts.iter().find(|host| !named(host)) {
            return Err(tf!(
                "托管平台 {id} 的 hosts 只能写主机名：{host}",
                id,
                host = host.as_str()
            ));
        }
        let known = |one: &&String| !FEATURES.contains(&one.as_str());
        if let Some(feature) = self.features.iter().find(known) {
            return Err(tf!(
                "托管平台 {id} 的 features 只能是 {all}：{feature}",
                id,
                all = FEATURES.join(tr("、")),
                feature = feature.as_str()
            ));
        }
        let templates: [(&str, &String, &[&str]); 4] = [
            ("commit", &self.commit, &["id"]),
            ("branch", &self.branch, &["branch"]),
            ("new", &self.new, &["source", "target"]),
            ("new_plain", &self.new_plain, &["source"]),
        ];
        for (key, template, mine) in templates {
            if template.is_empty() {
                continue;
            }
            let known =
                |hole: &&str| ["web", "owner", "repo"].contains(hole) || mine.contains(hole);
            let odd = holes(template).into_iter().find(|hole| !known(hole));
            if let Some(hole) = odd {
                return Err(tf!(
                    "托管平台 {id} 的 {key} 中有无法识别的 {hole}",
                    id,
                    key,
                    hole = format!("{{{hole}}}")
                ));
            }
            if !template.starts_with("{web}") && !opens(template) {
                return Err(tf!(
                    "托管平台 {id} 的 {key} 应以 {web} 或 http、https 开头",
                    id,
                    key,
                    web = "{web}"
                ));
            }
        }
        Ok(())
    }
}

/// 自带的一家。
struct Own {
    id: &'static str,
    name: &'static str,
    /// 「合并请求」叫拉取请求
    pulls: bool,
    hosts: &'static [&'static str],
    commit: &'static str,
    branch: &'static str,
    new: &'static str,
    new_plain: &'static str,
}

/// 自带的几家，照选平台时列的先后。只能打开网页；最后一个是认不出来的，只能打开仓库首页。
const OWN: [Own; 6] = [
    Own {
        id: "github",
        name: "GitHub",
        pulls: true,
        hosts: &["github.com"],
        commit: "{web}/commit/{id}",
        branch: "{web}/tree/{branch}",
        new: "{web}/compare/{target}...{source}?expand=1",
        new_plain: "{web}/compare/{source}?expand=1",
    },
    Own {
        id: "gitlab",
        name: "GitLab",
        pulls: false,
        hosts: &["gitlab.com"],
        commit: "{web}/-/commit/{id}",
        branch: "{web}/-/tree/{branch}",
        new: "{web}/-/merge_requests/new?merge_request%5Bsource_branch%5D={source}&merge_request%5Btarget_branch%5D={target}",
        new_plain: "{web}/-/merge_requests/new?merge_request%5Bsource_branch%5D={source}",
    },
    Own {
        id: "gitee",
        name: "Gitee",
        pulls: true,
        hosts: &["gitee.com"],
        commit: "{web}/commit/{id}",
        branch: "{web}/tree/{branch}",
        new: "{web}/pull/new/{owner}:{source}...{owner}:{target}",
        new_plain: "",
    },
    Own {
        id: "gitea",
        name: "Gitea / Forgejo",
        pulls: true,
        hosts: &["codeberg.org", "gitea.com"],
        commit: "{web}/commit/{id}",
        branch: "{web}/src/branch/{branch}",
        new: "{web}/compare/{target}...{source}",
        new_plain: "",
    },
    Own {
        id: "bitbucket",
        name: "Bitbucket",
        pulls: true,
        hosts: &["bitbucket.org"],
        commit: "{web}/commits/{id}",
        branch: "{web}/branch/{branch}",
        new: "{web}/pull-requests/new?source={source}&t=1",
        new_plain: "{web}/pull-requests/new?source={source}&t=1",
    },
    Own {
        id: OTHER,
        name: "",
        pulls: false,
        hosts: &[],
        commit: "",
        branch: "",
        new: "",
        new_plain: "",
    },
];

/// 认不出来的平台的编号。
pub const OTHER: &str = "other";

/// 一种托管平台。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Forge {
    /// 哪个插件带来的；自带的是空的
    pub plugin: String,
    pub id: String,
    name: String,
    pub def: Def,
}

impl Forge {
    fn own(own: &Own) -> Forge {
        let text = |text: &str| text.to_string();
        Forge {
            plugin: String::new(),
            id: text(own.id),
            name: text(own.name),
            def: Def {
                hosts: own.hosts.iter().map(|host| text(host)).collect(),
                commit: text(own.commit),
                branch: text(own.branch),
                new: text(own.new),
                new_plain: text(own.new_plain),
                ..Def::default()
            },
        }
    }

    fn of_offer(offer: &Offer) -> Option<Forge> {
        let What::Forge(def) = &offer.what else {
            return None;
        };
        Some(Forge {
            plugin: offer.plugin.clone(),
            id: offer.id.clone(),
            name: offer.shown().to_string(),
            def: def.clone(),
        })
    }

    /// 有哪些平台，照选平台时列的先后：自带的几家（插件带来的编号一样的换成插件的），再是插件另有的。
    pub fn all(offers: &[Offer]) -> Vec<Forge> {
        let mut all: Vec<Forge> = OWN.iter().map(|own| find(offers, own.id)).collect();
        for forge in offers.iter().filter_map(Forge::of_offer) {
            if !all.contains(&forge) {
                all.insert(all.len() - 1, forge);
            }
        }
        all
    }

    /// 认不出来的：只能打开仓库首页。
    pub fn other() -> Forge {
        Forge::own(&OWN[OWN.len() - 1])
    }

    /// 存着用的编号：自带的 `gitlab`，插件的 `插件/编号`。
    pub fn key(&self) -> String {
        match self.plugin.is_empty() {
            true => self.id.clone(),
            false => format!("{}/{}", self.plugin, self.id),
        }
    }

    pub fn label(&self) -> &str {
        match self.name.is_empty() {
            true => tr("其他"),
            false => &self.name,
        }
    }

    /// 「合并请求」在这个平台上的叫法。清单没写的，照自带的编号一样的那家。
    pub fn request(&self) -> &str {
        let pulls = OWN.iter().any(|own| own.id == self.id && own.pulls);
        let usual = match pulls {
            true => tr("拉取请求"),
            false => tr("合并请求"),
        };
        crate::i18n::either(&self.def.request, &self.def.request_en, usual)
    }

    /// 能不能做 `feature`（[`FEATURES`]）。
    pub fn does(&self, feature: &str) -> bool {
        self.def.features.iter().any(|one| one == feature)
    }
}

/// 编号是 `key` 的平台（[`Forge::key`]），认不得的是「其他」。只写了编号的，插件带来的先（后装的在前），再是
/// 自带的：指定过「GitLab」，以后装了 GitLab 的插件就由它接着做。写明了插件而它不在的，网页照自带的开。
pub fn find(offers: &[Offer], key: &str) -> Forge {
    let mut plugged = offers.iter().rev().filter_map(Forge::of_offer);
    let id = match key.split_once('/') {
        Some((_, id)) => {
            if let Some(forge) = plugged.find(|forge| forge.key() == key) {
                return forge;
            }
            id
        }
        None => {
            if let Some(forge) = plugged.find(|forge| forge.id == key) {
                return forge;
            }
            key
        }
    };
    (OWN.iter().find(|own| own.id == id)).map_or_else(Forge::other, Forge::own)
}

/// 主机 `host`（可以带端口）是哪种平台：指定过的（`picked`：主机名 → 编号）照指定的，公开的站点直接认，插件
/// 认的在自带的前面。认不出来是 None。
pub fn forge_of(offers: &[Offer], picked: &BTreeMap<String, String>, host: &str) -> Option<Forge> {
    let host = host.to_ascii_lowercase();
    if let Some(key) = picked.get(&host) {
        return Some(find(offers, key));
    }
    let bare = without_port(&host);
    let mine = |hosts: &[String]| {
        (hosts.iter()).any(|one| one.eq_ignore_ascii_case(&host) || one.eq_ignore_ascii_case(bare))
    };
    (offers.iter().rev().filter_map(Forge::of_offer))
        .find(|forge| mine(&forge.def.hosts))
        .or_else(|| {
            let own = OWN.iter().find(|own| own.hosts.contains(&bare))?;
            Some(find(offers, own.id))
        })
}

/// 主机 `host` 是不是公开的站点（自带的几家和插件清单 `hosts` 写着的）。
pub fn public(offers: &[Offer], host: &str) -> bool {
    let is = |forge: &Forge| (forge.def.hosts.iter()).any(|one| one.eq_ignore_ascii_case(host));
    Forge::all(offers).iter().any(is)
}

/// 主机 `machine`（它的标识）上能选的几种平台，照列的先后。
pub fn forges_on(machine: &str) -> Vec<Forge> {
    Forge::all(&crate::program::offers(machine))
}

/// 主机 `machine` 上编号是 `key` 的平台，见 [`find`]。
pub fn find_on(machine: &str, key: &str) -> Forge {
    find(&crate::program::offers(machine), key)
}

/// 主机 `machine` 上，主机名 `host` 是哪种平台：在那台上指定过的、直接认得的，再是在这一端选过的
/// （`mine`）。都没有是 None。
pub fn forge_on(machine: &str, host: &str, mine: Option<&str>) -> Option<Forge> {
    let offers = crate::program::offers(machine);
    forge_of(&offers, &crate::program::forges(machine), host).or_else(|| Some(find(&offers, mine?)))
}

/// 主机 `machine` 上给 `host` 指定的是插件带来的平台，而它没装、没启用：插件的名字。
pub fn missing_on(machine: &str, host: &str) -> Option<String> {
    let key = crate::program::forges(machine).remove(&host.to_ascii_lowercase())?;
    let (plugin, _) = key.split_once('/')?;
    (find_on(machine, &key).key() != key).then(|| plugin.to_string())
}

/// 一个远程对应的网页。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Web {
    /// 主机（带端口的 https 地址连端口一起），按它记是哪种平台
    pub host: String,
    /// 所有者（路径里仓库名前面那一段，可以有几层）
    pub owner: String,
    /// 仓库名
    pub name: String,
    /// 仓库首页，末尾不带 `/`
    pub base: String,
    /// `base` 是 http 还是 https 是猜的：ssh 的地址看不出来
    pub guessed: bool,
}

/// 从远程地址推出网页。认三种写法：`git@主机:组/仓库.git`、`ssh://git@主机:端口/组/仓库.git`、
/// `https://主机/组/仓库.git`。ssh 的端口不是网页的端口，丢掉；本机路径、`file://` 没有网页。
pub fn web(url: &str) -> Option<Web> {
    let url = url.trim();
    let mut guessed = true;
    let (scheme, host, path) = if let Some((scheme, rest)) = url.split_once("://") {
        let scheme = scheme.to_ascii_lowercase();
        let (authority, path) = rest.split_once('/')?;
        // 去掉地址里的账号、密码
        let host = authority.rsplit('@').next()?;
        match scheme.as_str() {
            "http" | "https" => {
                guessed = false;
                (scheme, host.to_string(), path)
            }
            "ssh" | "git" | "git+ssh" | "ssh+git" => {
                ("https".to_string(), without_port(host).to_string(), path)
            }
            _ => return None,
        }
    } else {
        // `用户@主机:路径`；Windows 的 `C:\repo`、不带冒号的本机路径不算
        // 方括号里的 IPv6 地址自带冒号，先跳过
        let after_user = url.find('@').map_or(0, |at| at + 1);
        let split_at = if url[after_user..].starts_with('[') {
            url[after_user..]
                .find("]:")
                .map(|close| after_user + close + 1)?
        } else {
            url.find(':')?
        };
        let (left, path) = (&url[..split_at], &url[split_at + 1..]);
        if left.len() < 2 || left.contains(['/', '\\']) || path.starts_with(['/', '\\']) {
            return None;
        }
        let host = left.rsplit('@').next()?;
        ("https".to_string(), host.to_string(), path)
    };
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path).trim_matches('/');
    if host.is_empty() || !path.contains('/') {
        return None;
    }
    let (owner, name) = path.rsplit_once('/')?;
    Some(Web {
        host: host.to_ascii_lowercase(),
        owner: owner.to_string(),
        name: name.to_string(),
        base: format!("{scheme}://{host}/{}", encode_path(path)),
        guessed,
    })
}

/// 去掉主机后面的 `:端口`；方括号里的 IPv6 地址整段保留。
fn without_port(host: &str) -> &str {
    if host.starts_with('[') {
        return host.find(']').map_or(host, |close| &host[..=close]);
    }
    host.split(':').next().unwrap_or(host)
}

/// 远程地址里的路径：已有的 `%XX` 转义原样保留，别的同 [`encode`]。
fn encode_path(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && bytes
                .get(i + 1..i + 3)
                .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit))
        {
            out.push_str(&text[i..i + 3]);
            i += 3;
            continue;
        }
        let end = text[i..]
            .find('%')
            .filter(|&at| at > 0)
            .map_or(text.len(), |at| i + at);
        let end = if end == i { i + 1 } else { end };
        out.push_str(&encode(&text[i..end]));
        i = end;
    }
    out
}

/// 地址里的一段：分支名这类可以有 `/`，原样留着；空格、`#`、`?`、`%` 和非 ASCII 字符转义。
fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

impl Web {
    /// 平台说的仓库：`组/仓库`。
    pub fn path(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }

    /// 照模板拼出网址；没有这种网页的是 None。`given`：模板里的名字 → 代进去的。
    fn page(&self, template: &str, given: &[(&str, &str)]) -> Option<String> {
        if template.is_empty() {
            return None;
        }
        let put = |template: &str, query: bool| {
            fill(template, |name| {
                let text = match name {
                    "web" => return Some(self.base.clone()),
                    "owner" => encode_path(&self.owner),
                    "repo" => encode_path(&self.name),
                    name => encode(given.iter().find(|(one, _)| *one == name)?.1),
                };
                // 查询参数里的值，`/` 也转义
                Some(if query {
                    text.replace('/', "%2F")
                } else {
                    text
                })
            })
        };
        Some(match template.split_once('?') {
            Some((path, query)) => format!("{}?{}", put(path, false), put(query, true)),
            None => put(template, false),
        })
    }

    /// 网页上看一个提交；认不出平台时没有。
    pub fn commit(&self, forge: &Forge, id: &str) -> Option<String> {
        self.page(&forge.def.commit, &[("id", id)])
    }

    /// 网页上看一个分支。
    pub fn branch(&self, forge: &Forge, branch: &str) -> Option<String> {
        self.page(&forge.def.branch, &[("branch", branch)])
    }

    /// 从 `source` 创建合并请求的页面。`target` 是要合并到的分支（远程的默认分支）；Gitee、Gitea 的地址里
    /// 必须有它，不知道时没有链接。
    pub fn new_request(&self, forge: &Forge, source: &str, target: Option<&str>) -> Option<String> {
        (target.and_then(|target| {
            self.page(&forge.def.new, &[("source", source), ("target", target)])
        }))
        .or_else(|| self.page(&forge.def.new_plain, &[("source", source)]))
    }
}

/// 推送时远程在输出里给的「创建合并请求」链接（GitLab、Gitee、Gitea、Bitbucket 每次都给，GitHub
/// 推新分支时给）。有它就用它：自己搭的平台路径前面可能多一段，远程给的才准。
pub fn request_link(output: &str) -> Option<String> {
    const MARKS: [&str; 4] = [
        "/merge_requests/new",
        "/pull/new/",
        "/pull-requests/new",
        "/compare/",
    ];
    output
        .lines()
        .filter(|line| line.trim_start().starts_with("remote:"))
        .flat_map(|line| line.split_ascii_whitespace())
        .find(|word| {
            (word.starts_with("https://") || word.starts_with("http://"))
                && MARKS.iter().any(|mark| word.contains(mark))
        })
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 从远程地址推出网页() {
        let base = |url: &str| web(url).map(|web| web.base);
        assert_eq!(
            base("git@github.com:finmoor/kuai.git").as_deref(),
            Some("https://github.com/finmoor/kuai")
        );
        assert_eq!(
            base("https://github.com/finmoor/kuai").as_deref(),
            Some("https://github.com/finmoor/kuai")
        );
        // ssh 的端口不是网页的端口；账号去掉
        assert_eq!(
            base("ssh://git@git.example.com:2222/group/sub/app.git").as_deref(),
            Some("https://git.example.com/group/sub/app")
        );
        // https 的端口留着，地址里的账号密码不带进网页地址
        let web_ = web("http://user:secret@10.0.0.5:3000/team/app.git/").unwrap();
        assert_eq!(web_.base, "http://10.0.0.5:3000/team/app");
        assert_eq!(web_.host, "10.0.0.5:3000");
        assert_eq!(web_.owner, "team");
        assert_eq!(
            web("git@gitlab.com:group/sub/app.git").unwrap().owner,
            "group/sub"
        );
        // 本机路径、盘符、file:// 没有网页
        assert_eq!(base("/srv/git/app.git"), None);
        assert_eq!(base(r"C:\src\app"), None);
        assert_eq!(base("C:/src/app"), None);
        assert_eq!(base("file:///srv/git/app.git"), None);
        assert_eq!(base("../app"), None);
        assert_eq!(base("git@host:app.git"), None);
    }

    #[test]
    fn ipv6_主机和已转义的路径() {
        let web_ = web("ssh://git@[2001:db8::1]:2222/team/app.git").unwrap();
        assert_eq!(web_.base, "https://[2001:db8::1]/team/app");
        assert_eq!(
            web("git@[2001:db8::1]:team/app.git").unwrap().base,
            "https://[2001:db8::1]/team/app"
        );
        assert_eq!(
            web("https://[::1]:3000/team/app").unwrap().base,
            "https://[::1]:3000/team/app"
        );
        // 已有的转义不再编码一次，裸的 % 照常转义
        assert_eq!(
            web("https://h.example/team/my%20app.git").unwrap().base,
            "https://h.example/team/my%20app"
        );
        assert_eq!(
            web("https://h.example/team/100%.git").unwrap().base,
            "https://h.example/team/100%25"
        );
    }

    fn plugged(plugin: &str, id: &str, def: Def) -> Offer {
        Offer {
            plugin: plugin.into(),
            id: id.into(),
            what: What::Forge(def),
            ..Offer::default()
        }
    }

    #[test]
    fn 公开的站点直接认得_指定过的照指定的() {
        let mut picked = BTreeMap::new();
        let known = |picked: &BTreeMap<String, String>, host: &str| {
            forge_of(&[], picked, host).map(|forge| forge.id)
        };
        for (host, id) in [
            ("GitHub.com", "github"),
            ("github.com:443", "github"),
            ("gitlab.com", "gitlab"),
            ("gitee.com", "gitee"),
            ("bitbucket.org", "bitbucket"),
            ("codeberg.org", "gitea"),
        ] {
            assert_eq!(known(&picked, host).as_deref(), Some(id), "{host}");
        }
        assert_eq!(known(&picked, "git.example.com"), None);
        // 端口不一样就是另一个站点
        picked.insert("10.0.0.5:3000".into(), "gitea".into());
        assert_eq!(known(&picked, "10.0.0.5:3000").as_deref(), Some("gitea"));
        assert_eq!(known(&picked, "10.0.0.5"), None);
        picked.insert("git.example.com".into(), "gone/x".into());
        assert_eq!(known(&picked, "git.example.com").as_deref(), Some(OTHER));
    }

    #[test]
    fn 插件带来的_认同一个主机名时用它_编号一样的接替自带的() {
        let def = |host: &str| Def {
            hosts: vec![host.into()],
            commit: "{web}/c/{id}".into(),
            ..Def::default()
        };
        let offers = [
            plugged("a", "gitlab", def("gitlab.com")),
            plugged("b", "forge", def("git.example.com")),
        ];
        let picked = BTreeMap::from([
            ("x.example".to_string(), "gitlab".to_string()),
            ("y.example".to_string(), "gone/gitlab".to_string()),
        ]);
        let key = |host: &str| forge_of(&offers, &picked, host).map(|forge| forge.key());
        assert_eq!(key("gitlab.com").as_deref(), Some("a/gitlab"));
        assert_eq!(key("git.example.com").as_deref(), Some("b/forge"));
        // 装插件之前指定的「GitLab」由它接着做；写明的那个插件不在，网页照自带的开
        assert_eq!(key("x.example").as_deref(), Some("a/gitlab"));
        assert_eq!(key("y.example").as_deref(), Some("gitlab"));
        assert_eq!(key("github.com").as_deref(), Some("github"));
        let all: Vec<String> = Forge::all(&offers).iter().map(Forge::key).collect();
        assert_eq!(
            all,
            [
                "github",
                "a/gitlab",
                "gitee",
                "gitea",
                "bitbucket",
                "b/forge",
                "other"
            ]
        );
    }

    #[test]
    fn 自带的几家模板写得对_写错的说得出是哪里() {
        let _zh = crate::i18n::scoped(Some(crate::i18n::Lang::Zh));
        for own in &OWN {
            let forge = Forge::own(own);
            forge.def.check(own.id).unwrap();
            let pulls = !["gitlab", OTHER].contains(&own.id);
            assert_eq!(forge.request() == "拉取请求", pulls, "{}", own.id);
        }
        let wrong = |change: fn(&mut Def)| {
            let mut def = Def::default();
            change(&mut def);
            def.check("x").unwrap_err()
        };
        assert!(
            wrong(|def| def.commit = "{web}/{sha}".into()).contains("commit 中有无法识别的 {sha}")
        );
        assert!(wrong(|def| def.new_plain = "{web}/{target}".into()).contains("{target}"));
        assert!(wrong(|def| def.branch = "/tree/{branch}".into()).contains("应以 {web}"));
        assert!(wrong(|def| def.hosts = vec!["https://x.dev".into()]).contains("只能写主机名"));
        assert!(
            wrong(|def| def.features = vec!["merge".into()])
                .contains("requests、checks、create：merge")
        );
    }

    #[test]
    fn 各平台的链接() {
        let web = web("git@h.example:team/app.git").unwrap();
        let own = |id: &str| find(&[], id);
        let (id, branch) = ("0123abcd", "feature/登录 #1");
        let enc = "feature/%E7%99%BB%E5%BD%95%20%231";
        let commit = |forge: &str| web.commit(&own(forge), id);
        assert_eq!(
            commit("github").unwrap(),
            "https://h.example/team/app/commit/0123abcd"
        );
        assert_eq!(
            commit("gitlab").unwrap(),
            "https://h.example/team/app/-/commit/0123abcd"
        );
        assert_eq!(
            commit("bitbucket").unwrap(),
            "https://h.example/team/app/commits/0123abcd"
        );
        assert_eq!(commit(OTHER), None);
        assert_eq!(
            web.branch(&own("gitea"), branch).unwrap(),
            format!("https://h.example/team/app/src/branch/{enc}")
        );
        assert_eq!(
            web.branch(&own("gitlab"), branch).unwrap(),
            format!("https://h.example/team/app/-/tree/{enc}")
        );
        let new = |forge: &str, source: &str, target: Option<&str>| {
            web.new_request(&own(forge), source, target)
        };
        assert_eq!(
            new("github", branch, None).unwrap(),
            format!("https://h.example/team/app/compare/{enc}?expand=1")
        );
        assert_eq!(
            new("github", "dev", Some("main")).unwrap(),
            "https://h.example/team/app/compare/main...dev?expand=1"
        );
        // 查询参数里的 / 也转义
        assert_eq!(
            new("gitlab", "feature/x", Some("main")).unwrap(),
            "https://h.example/team/app/-/merge_requests/new?merge_request%5Bsource_branch%5D=feature%2Fx&merge_request%5Btarget_branch%5D=main"
        );
        assert_eq!(
            new("gitee", "dev", Some("master")).unwrap(),
            "https://h.example/team/app/pull/new/team:dev...team:master"
        );
        assert_eq!(
            new("gitea", "dev", Some("main")).unwrap(),
            "https://h.example/team/app/compare/main...dev"
        );
        // 不知道合并到哪个分支：这两家拼不出来
        assert_eq!(new("gitea", "dev", None), None);
        assert_eq!(new("gitee", "dev", None), None);
        assert_eq!(
            new("bitbucket", "feature/x", None).unwrap(),
            "https://h.example/team/app/pull-requests/new?source=feature%2Fx&t=1"
        );
        assert_eq!(new(OTHER, "dev", Some("main")), None);
    }

    #[test]
    fn 推送的输出里远程给的链接() {
        let gitlab = "remote: \nremote: To create a merge request for feature/x, visit:\nremote:   https://gitlab.example.com/g/app/-/merge_requests/new?merge_request%5Bsource_branch%5D=feature%2Fx\nremote: \nTo gitlab.example.com:g/app.git\n * [new branch]      feature/x -> feature/x\n";
        assert_eq!(
            request_link(gitlab).as_deref(),
            Some(
                "https://gitlab.example.com/g/app/-/merge_requests/new?merge_request%5Bsource_branch%5D=feature%2Fx"
            )
        );
        let github = "remote: Create a pull request for 'dev' on GitHub by visiting:\nremote:      https://github.com/o/r/pull/new/dev\n";
        assert_eq!(
            request_link(github).as_deref(),
            Some("https://github.com/o/r/pull/new/dev")
        );
        let gitea = "remote: Create a new pull request for 'dev':\nremote:   http://10.0.0.5:3000/team/app/compare/main...dev\n";
        assert_eq!(
            request_link(gitea).as_deref(),
            Some("http://10.0.0.5:3000/team/app/compare/main...dev")
        );
        // 不是远程说的、不是创建合并请求的链接不算
        assert_eq!(
            request_link(
                "To https://github.com/o/r/compare/x\nremote: see https://docs.example/help\n"
            ),
            None
        );
    }
}
