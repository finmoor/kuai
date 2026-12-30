//! 「同一个项目」：几台主机、几份克隆、各个工作树里的是不是同一个。MCP 服务的使用范围照它算
//! （[`crate::mcp::Server::only`]）。设计见私有文档库 `design/agent-common/spec.md` 的「项目」。
//!
//! 键：有远端的是 `remote:<主机[:端口]/路径>`，没有的是 `local:<机器标识>:<目录>`，没选仓库的定时任务是
//! `task:<任务编号>`。后两种只在本机。

use serde::{Deserialize, Serialize};

const REMOTE: &str = "remote:";
const LOCAL: &str = "local:";
const TASK: &str = "task:";

/// 路径不分大小写的几家。别家照原样：自己架的可能分。
const ANY_CASE: [&str; 5] = [
    "github.com",
    "gitlab.com",
    "bitbucket.org",
    "gitee.com",
    "codeberg.org",
];

/// 一个项目。比较用 [`Project::is`]：换过远端的，以前的键也算。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub key: String,
    /// 以前的键
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub was: Vec<String>,
    /// 给人看的名称
    #[serde(default)]
    pub name: String,
}

impl Project {
    pub fn is(&self, key: &str) -> bool {
        self.key == key || self.was.iter().any(|old| old == key)
    }

    pub fn keys(&self) -> Vec<String> {
        std::iter::once(&self.key)
            .chain(&self.was)
            .cloned()
            .collect()
    }
}

/// 只在这台主机上的：不同步。
pub fn is_own(key: &str) -> bool {
    !key.starts_with(REMOTE)
}

pub fn local_key(machine: &str, dir: &str) -> String {
    format!("{LOCAL}{machine}:{dir}")
}

pub fn task_key(task: &str) -> String {
    format!("{TASK}{task}")
}

/// 从远端里挑一个：`origin`，没有取 `upstream`，再没有取唯一的那个。
pub fn pick(remotes: &[(String, String)]) -> Option<&str> {
    let named = |name: &str| remotes.iter().find(|(one, _)| one == name);
    let only = (remotes.len() == 1).then(|| &remotes[0]);
    let (_, url) = named("origin").or_else(|| named("upstream")).or(only)?;
    Some(url)
}

/// 远端地址的键；本机的路径、认不出的是 None。
pub fn remote_key(url: &str) -> Option<String> {
    let url = url.trim();
    let (host, path) = match url.split_once("://") {
        Some((scheme, _)) if scheme.eq_ignore_ascii_case("file") => return None,
        Some((_, rest)) => rest.split_once('/')?,
        // `git@host:path`；`C:\x`、`/x` 是本机的路径
        None => {
            let (host, path) = url.split_once(':')?;
            if host.len() < 2 || host.contains(['/', '\\']) {
                return None;
            }
            (host, path)
        }
    };
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    let host = host.to_ascii_lowercase();
    // 同一个仓库用 https、ssh 克隆的端口不一样：默认的不算，自己指定的是另一个服务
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
    Some(format!("{REMOTE}{host}/{path}"))
}

/// 给人看的名称：路径的最后一段。
pub fn name_of(key: &str) -> &str {
    let path = key.trim_end_matches(['/', '\\']);
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 同一个仓库的各种地址是一个键() {
        let key = Some("remote:github.com/owner/repo".to_string());
        for url in [
            "https://github.com/Owner/Repo.git",
            "https://user:token@GitHub.com/owner/repo/",
            "git@github.com:owner/repo.git",
            "ssh://git@github.com:22/owner/repo.git",
            "git://github.com:9418/owner/repo",
        ] {
            assert_eq!(remote_key(url), key, "{url}");
        }
    }

    #[test]
    fn 别的端口是另一个服务_自己架的分大小写() {
        let key = |url: &str| remote_key(url).unwrap();
        assert_eq!(
            key("https://git.test:8443/a/B.git"),
            "remote:git.test:8443/a/B"
        );
        assert_ne!(
            key("https://git.test:8443/a/b"),
            key("https://git.test/a/b")
        );
        assert_ne!(key("https://git.test/a/b"), key("https://git.test/A/b"));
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
            assert_eq!(remote_key(url), None, "{url}");
        }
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

    #[test]
    fn 换过远端的_以前的键也算() {
        let one = Project {
            key: "remote:new.test/a".into(),
            was: vec!["remote:old.test/a".into()],
            name: "a".into(),
        };
        assert!(
            one.is("remote:old.test/a") && one.is("remote:new.test/a") && !one.is("remote:x/a")
        );
        assert!(is_own(&local_key("m", "/srv/a")) && is_own(&task_key("t1")) && !is_own(&one.key));
        assert_eq!(
            (name_of(&one.key), name_of("local:m:C:\\src\\b")),
            ("a", "b")
        );
    }
}
