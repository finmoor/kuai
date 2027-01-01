//! 「同一个项目」：几台主机、几份克隆、各个工作树里的是不是同一个。记忆（[`crate::memory`]）、MCP 服务的使用范围
//! （[`crate::mcp::Server::only`]）照它算。设计见私有文档库 `design/agent-common/spec.md` 的「项目」。
//!
//! - 一个项目有一个**编号**（[`Spot::id`]），头一次见到时由远端地址算出来（[`natural`]），两台主机各自算的一样；有了
//!   内容以后换地址、改名、搬目录都不变。没有远端的由机器标识和目录算，只在本机。
//! - 地址只是线索。一台主机上有几个目录是同一个地址的（同一个仓库给几个客户用），各是各的，目录名也算进编号。
//! - 编号不一样、又有把握是同一个的（[`groups`]），和用户选了共用的，算一组。**内容不搬**：各存各的编号下，用的时候
//!   合起来看，所以随时能分开。

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::mcp::digest_of;

/// 路径不分大小写的几家。别家照原样：自己架的可能分。
const ANY_CASE: [&str; 5] = [
    "github.com",
    "gitlab.com",
    "bitbucket.org",
    "gitee.com",
    "codeberg.org",
];

/// 一台主机上的一个项目：它的主仓库。各台自己报（[`crate::replica::Member::projects`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Spot {
    pub id: String,
    pub dir: String,
    /// 现在的远端（[`address`]）；没有的是空的
    #[serde(skip_serializing_if = "String::is_empty")]
    pub at: String,
    /// 最早的提交；不知道的是空的
    #[serde(skip_serializing_if = "String::is_empty")]
    pub root: String,
    /// 用户分出去的：不再自动认
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub apart: bool,
}

impl Spot {
    pub fn name(&self) -> &str {
        name_of(&self.dir)
    }
}

/// 一个项目。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Project {
    pub id: String,
    /// 共用着的全部编号，自己的在最前
    pub all: Vec<String>,
    pub name: String,
    /// 在这台主机上的主仓库；别处来的是空的
    pub dir: String,
    /// 只在这台主机上：不同步
    pub own: bool,
}

impl Project {
    pub fn is(&self, id: &str) -> bool {
        self.all.iter().any(|one| one == id)
    }
}

fn short(text: &str) -> String {
    digest_of(text)[..12].to_string()
}

/// 有远端、没有重名的。
pub fn remote_id(at: &str) -> String {
    short(&format!("remote:{at}"))
}

/// 一台主机上有几个目录是同一个地址的：目录名也算进去，别的主机上叫一样名字的是同一个。
pub fn split_id(at: &str, dir: &str) -> String {
    short(&format!("remote:{at}\n{}", name_of(dir).to_lowercase()))
}

/// 只在这台主机上的。
pub fn local_id(machine: &str, dir: &str) -> String {
    short(&format!("local:{machine}:{dir}"))
}

/// 用户从 `id` 分出去的。
pub fn apart_id(id: &str, machine: &str, dir: &str) -> String {
    short(&format!("apart:{id}:{machine}:{dir}"))
}

/// 哪台主机的哪个目录，记用户给它定的编号用。
pub fn spot_key(machine: &str, dir: &str) -> String {
    short(&format!("{machine}\n{dir}"))
}

/// 没定下来的照规矩算：`many` 是有主机上几个目录都是这个地址。
pub fn natural(machine: &str, dir: &str, at: &str, many: bool) -> String {
    match (at, many) {
        ("", _) => local_id(machine, dir),
        (at, true) => split_id(at, dir),
        (at, false) => remote_id(at),
    }
}

/// 从远端里挑一个：`origin`，没有取 `upstream`，再没有取唯一的那个。
pub fn pick(remotes: &[(String, String)]) -> Option<&str> {
    let named = |name: &str| remotes.iter().find(|(one, _)| one == name);
    let only = (remotes.len() == 1).then(|| &remotes[0]);
    let (_, url) = named("origin").or_else(|| named("upstream")).or(only)?;
    Some(url)
}

/// 远端地址里认仓库的那段：`<主机[:端口]>/<路径>`；本机的路径、认不出的是 None。`alias`：SSH 配置里的别名是哪台。
pub fn address(url: &str, alias: impl Fn(&str) -> Option<String>) -> Option<String> {
    let url = url.trim();
    let (ssh, host, path) = match url.split_once("://") {
        Some((scheme, _)) if scheme.eq_ignore_ascii_case("file") => return None,
        Some((scheme, rest)) => {
            let (host, path) = rest.split_once('/')?;
            (scheme.to_ascii_lowercase().contains("ssh"), host, path)
        }
        // `git@host:path`；`C:\x`、`/x` 是本机的路径
        None => {
            let (host, path) = url.split_once(':')?;
            if host.len() < 2 || host.contains(['/', '\\']) {
                return None;
            }
            (true, host, path)
        }
    };
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    let real = ssh.then(|| alias(host)).flatten();
    let host = real.as_deref().unwrap_or(host).to_ascii_lowercase();
    // 同一个仓库用 https、ssh 克隆的端口不一样：默认的不算，自己指定的先当另一个服务（见 [`groups`]）
    let host = [":22", ":80", ":443", ":9418"]
        .iter()
        .find_map(|port| host.strip_suffix(port))
        .unwrap_or(&host);
    let path = path.split(['?', '#']).next()?.trim_matches('/');
    let path = path
        .strip_suffix(".git")
        .unwrap_or(path)
        .trim_end_matches('/');
    if host.is_empty() || path.is_empty() {
        return None;
    }
    let path = match ANY_CASE.contains(&host) {
        true => path.to_ascii_lowercase(),
        false => path.to_string(),
    };
    Some(format!("{host}/{path}"))
}

/// git 配置里的 `url.<换成>.insteadOf = <开头>`：照最长的那条换。
pub fn instead(url: &str, rules: &[(String, String)]) -> String {
    let fits = rules.iter().filter(|(_, from)| url.starts_with(from));
    match fits.max_by_key(|(_, from)| from.len()) {
        Some((to, from)) => format!("{to}{}", &url[from.len()..]),
        None => url.to_string(),
    }
}

/// SSH 配置（`~/.ssh/config`）里 `host` 的 `HostName`。
pub fn host_name(config: &str, host: &str) -> Option<String> {
    let mut fits = false;
    for line in config.lines().map(str::trim) {
        let Some((key, value)) = line.split_once(|c: char| c.is_whitespace() || c == '=') else {
            continue;
        };
        let value = value.trim_matches(|c: char| c.is_whitespace() || c == '=');
        match key.to_ascii_lowercase().as_str() {
            "host" => fits = value.split_whitespace().any(|one| one == host),
            "match" => fits = false,
            "hostname" if fits && !value.contains('%') => return Some(value.to_string()),
            _ => {}
        }
    }
    None
}

/// 给人看的名称：路径的最后一段。
pub fn name_of(path: &str) -> &str {
    let path = path.trim_end_matches(['/', '\\']);
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// 地址里不带端口的一段。
fn bare(at: &str) -> String {
    let (host, path) = at.split_once('/').unwrap_or((at, ""));
    let host = match host.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|b| b.is_ascii_digit()) => host,
        _ => host,
    };
    format!("{host}/{path}")
}

/// 哪些编号是一组：键是各个编号，值是同组的全部。单独的不在里面。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Groups(BTreeMap<String, BTreeSet<String>>);

impl Groups {
    fn join(&mut self, a: &str, b: &str) {
        if a == b {
            return;
        }
        let set = |id: &str| {
            let found = self.0.get(id).cloned();
            found.unwrap_or_else(|| BTreeSet::from([id.to_string()]))
        };
        let whole: BTreeSet<String> = set(a).union(&set(b)).cloned().collect();
        for id in &whole {
            self.0.insert(id.clone(), whole.clone());
        }
    }

    /// `id` 同组的，它自己在最前。
    pub fn all(&self, id: &str) -> Vec<String> {
        let rest = self.0.get(id).into_iter().flatten();
        std::iter::once(id.to_string())
            .chain(rest.filter(|one| *one != id).cloned())
            .collect()
    }

    pub fn same(&self, a: &str, b: &str) -> bool {
        a == b || self.0.get(a).is_some_and(|set| set.contains(b))
    }
}

/// 有把握是同一个的（各台主机上只有一个目录是这个地址；端口不同的，最早的提交也要一样），加上用户选了共用的 `into`。
/// 有主机上几个目录都是这个地址的，只认目录名一样的。`spots`：各台主机（机器标识）上的。
pub fn groups(spots: &[(String, Spot)], into: &BTreeMap<String, String>) -> Groups {
    let mut made = Groups::default();
    let mut by: BTreeMap<String, Vec<&(String, Spot)>> = BTreeMap::new();
    for one in spots.iter().filter(|(_, spot)| !spot.at.is_empty()) {
        by.entry(bare(&one.1.at)).or_default().push(one);
    }
    for list in by.values() {
        // 各台上有几个
        let most = |list: &[&(String, Spot)]| {
            let mut count: BTreeMap<&str, usize> = BTreeMap::new();
            for (machine, _) in list {
                *count.entry(machine).or_default() += 1;
            }
            count.into_values().max().unwrap_or(0)
        };
        let alike = |a: &Spot, b: &Spot| a.at == b.at || (!a.root.is_empty() && a.root == b.root);
        let mut parts: BTreeMap<String, Vec<&(String, Spot)>> = BTreeMap::new();
        for one in list {
            let name = match most(list) > 1 {
                true => one.1.name().to_lowercase(),
                false => String::new(),
            };
            parts.entry(name).or_default().push(one);
        }
        for part in parts.values().filter(|part| most(part) < 2) {
            for (nth, (_, a)) in part.iter().enumerate() {
                for (_, b) in &part[nth + 1..] {
                    if !a.apart && !b.apart && alike(a, b) {
                        made.join(&a.id, &b.id);
                    }
                }
            }
        }
    }
    for (from, to) in into {
        made.join(from, to);
    }
    made
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(url: &str) -> Option<String> {
        address(url, |_| None)
    }

    #[test]
    fn 同一个仓库的各种地址是一个() {
        for url in [
            "https://github.com/Owner/Repo.git",
            "https://user:token@GitHub.com/owner/repo/",
            "git@github.com:owner/repo.git",
            "ssh://git@github.com:22/owner/repo.git",
            "git://github.com:9418/owner/repo",
        ] {
            assert_eq!(at(url).as_deref(), Some("github.com/owner/repo"), "{url}");
        }
    }

    #[test]
    fn 别的端口是另一个服务_自己架的分大小写() {
        let of = |url: &str| at(url).unwrap();
        assert_eq!(of("https://git.test:8443/a/B.git"), "git.test:8443/a/B");
        assert_ne!(of("https://git.test:8443/a/b"), of("https://git.test/a/b"));
        assert_ne!(of("https://git.test/a/b"), of("https://git.test/A/b"));
    }

    #[test]
    fn 本机的路径不算远端() {
        for url in [
            "",
            "/srv/git/a.git",
            "../a",
            "C:\\src\\a",
            "C:/src/a",
            "file:///srv/a",
            "https://git.test/",
        ] {
            assert_eq!(at(url), None, "{url}");
        }
    }

    #[test]
    fn 别名和换地址的规则() {
        let config =
            "#---\n\nHost work gh\n  HostName github.com\n  User git\n\nHost other\n  HostName=x.test\n";
        let alias = |host: &str| host_name(config, host);
        for url in ["gh:me/web.git", "git@work:me/web", "ssh://git@gh/me/web"] {
            assert_eq!(address(url, alias).as_deref(), Some("github.com/me/web"));
        }
        assert_eq!(host_name(config, "other").as_deref(), Some("x.test"));
        // 网址里的不是 SSH 的别名
        assert_eq!(
            address("https://gh/me/web", alias).as_deref(),
            Some("gh/me/web")
        );
        let rules = [
            ("git@github.com:".to_string(), "gh:".to_string()),
            ("https://mirror.test/me/".to_string(), "gh:me/".to_string()),
        ];
        assert_eq!(instead("gh:me/web", &rules), "https://mirror.test/me/web");
        assert_eq!(instead("gh:you/web", &rules), "git@github.com:you/web");
        assert_eq!(instead("https://x.test/a", &rules), "https://x.test/a");
    }

    #[test]
    fn 挑远端() {
        let list = |names: &[&str]| -> Vec<(String, String)> {
            names
                .iter()
                .map(|name| (name.to_string(), format!("u-{name}")))
                .collect()
        };
        assert_eq!(
            pick(&list(&["fork", "origin", "upstream"])),
            Some("u-origin")
        );
        assert_eq!(pick(&list(&["fork", "upstream"])), Some("u-upstream"));
        assert_eq!(pick(&list(&["fork"])), Some("u-fork"));
        assert_eq!(pick(&list(&["a", "b"])), None);
        assert_eq!(pick(&[]), None);
    }

    fn spot(machine: &str, id: &str, dir: &str, at: &str, root: &str) -> (String, Spot) {
        let spot = Spot {
            id: id.into(),
            dir: dir.into(),
            at: at.into(),
            root: root.into(),
            apart: false,
        };
        (machine.into(), spot)
    }

    #[test]
    fn 地址一样_各台只有一个的才自动认() {
        let none = BTreeMap::new();
        // 换过地址的编号没变，和新克隆的认得出是同一个
        let mut two = vec![
            spot("a", "old", "/srv/web", "x.test/me/web", ""),
            spot("b", "new", "C:/src/site", "x.test/me/web", ""),
        ];
        assert!(groups(&two, &none).same("old", "new"));
        assert_eq!(groups(&two, &none).all("new"), ["new", "old"]);
        // 用户分出去的不再认
        two[1].1.apart = true;
        assert!(!groups(&two, &none).same("old", "new"));
        two[1].1.apart = false;
        // 一台上有两个是这个地址：只认目录名一样的
        two.push(spot("a", "more", "/srv/Site", "x.test/me/web", ""));
        let made = groups(&two, &none);
        assert!(!made.same("old", "new") && made.same("more", "new"));
        // 同一台上名字也一样的，哪个都不认
        two.push(spot("a", "third", "/opt/site", "x.test/me/web", ""));
        assert!(!groups(&two, &none).same("more", "new"));
    }

    #[test]
    fn 端口不一样的_最早的提交一样才认() {
        let none = BTreeMap::new();
        let two = |root: &str| {
            let list = [
                spot("a", "web", "/srv/web", "git.test:3000/me/web", "c0"),
                spot("b", "ssh", "/srv/web", "git.test:2222/me/web", root),
            ];
            groups(&list, &none).same("web", "ssh")
        };
        assert!(two("c0") && !two("c1") && !two(""));
        // 单凭最早的提交不认：脚手架生成的都一样
        let list = [
            spot("a", "one", "/srv/one", "x.test/one", "c0"),
            spot("b", "two", "/srv/two", "x.test/two", "c0"),
        ];
        assert!(!groups(&list, &none).same("one", "two"));
        // 用户选了的
        let into = BTreeMap::from([("two".into(), "one".into()), ("x".into(), "two".into())]);
        assert_eq!(groups(&list, &into).all("one"), ["one", "two", "x"]);
    }

    #[test]
    fn 编号() {
        let at = "x.test/me/web";
        assert_eq!(
            natural("a", "/srv/web", at, false),
            natural("b", "C:\\s", at, false)
        );
        assert_eq!(
            natural("a", "/srv/web", at, true),
            natural("b", "C:\\Web", at, true)
        );
        assert_ne!(
            natural("a", "/srv/web", at, true),
            natural("a", "/srv/api", at, true)
        );
        assert_ne!(
            natural("a", "/srv/web", "", false),
            natural("b", "/srv/web", "", false)
        );
        assert_eq!((name_of("/srv/web/"), name_of("C:\\src\\b")), ("web", "b"));
    }
}
