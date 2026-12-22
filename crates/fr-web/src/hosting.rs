//! 托管平台的网页（同电脑版 fr-git/src/repo/web.rs）：「更多 › 在浏览器中打开」、分支和提交的「在网页上
//! 查看」、创建拉取请求。只拼地址，由浏览器打开；平台照主机上指定的，没指定过的按主机名记在浏览器里（网页传进来）。

use fr_core::hosting::{self, Forge, Web};
use fr_core::repo::Snapshot;
use serde::Serialize;

/// 有网页的一个远程（「在浏览器中打开」的一行）。
#[derive(Debug, Clone, Serialize)]
pub struct WebRemote {
    pub remote: String,
    pub base: String,
    /// 按它记是哪种平台
    pub host: String,
    /// 主机上指定过的、公开站点直接认得的平台（编号）；都不是的没有，由网页按主机名查记下的
    #[serde(skip_serializing_if = "Option::is_none")]
    pub known: Option<String>,
}

fn web_of(snapshot: &Snapshot, remote: &str) -> Option<Web> {
    let (_, info) = snapshot.remotes.iter().find(|(name, _)| name == remote)?;
    hosting::web(info.url.as_deref()?)
}

/// 有网页可开的远程。`machine`：仓库在哪台主机上。
pub fn web_remotes(snapshot: &Snapshot, machine: &str) -> Vec<WebRemote> {
    (snapshot.remotes.iter())
        .filter_map(|(name, info)| {
            let web = hosting::web(info.url.as_deref()?)?;
            Some(WebRemote {
                remote: name.clone(),
                known: hosting::forge_on(machine, &web.host, None).map(|forge| forge.key()),
                base: web.base,
                host: web.host,
            })
        })
        .collect()
}

/// 远程分支的名字（`origin/feature/x`）拆成（远程，分支）：取最长的远程名前缀，都不是的按第一个 `/` 拆。
pub fn split_remote_ref(snapshot: &Snapshot, name: &str) -> Option<(String, String)> {
    (snapshot.remotes.iter())
        .filter_map(|(remote, _)| {
            let rest = name.strip_prefix(remote.as_str())?.strip_prefix('/')?;
            Some((remote.clone(), rest.to_string()))
        })
        .max_by_key(|(remote, _)| remote.len())
        .or_else(|| {
            let (remote, branch) = name.split_once('/')?;
            Some((remote.to_string(), branch.to_string()))
        })
}

/// 创建合并请求的来源：本地分支 `branch` 推到了哪个远程的哪个分支。先看上游，上游所在的远程没有网页就
/// 找有网页、又有同名分支的远程；没推过是 None。
pub fn request_source(snapshot: &Snapshot, branch: &str) -> Option<(String, String)> {
    let refs = &snapshot.refs;
    let upstream = (refs.branches.iter())
        .find(|b| b.name == branch)
        .filter(|b| !b.gone)
        .and_then(|b| b.upstream.as_deref())
        .and_then(|upstream| split_remote_ref(snapshot, upstream))
        .filter(|(remote, _)| web_of(snapshot, remote).is_some());
    upstream.or_else(|| {
        (snapshot.remotes.iter()).find_map(|(remote, _)| {
            web_of(snapshot, remote)?;
            let full = format!("{remote}/{branch}");
            (refs.remotes.iter().any(|b| b.name == full))
                .then(|| (remote.clone(), branch.to_string()))
        })
    })
}

/// 看提交、建合并请求用哪个远程：当前分支上游所在的，没有就是默认的（origin，或第一个）。
pub fn web_remote(snapshot: &Snapshot) -> Option<String> {
    let upstream =
        (snapshot.head.upstream.as_deref()).and_then(|up| split_remote_ref(snapshot, up));
    upstream.map(|(remote, _)| remote).or_else(|| {
        let names: Vec<&String> = snapshot.remotes.iter().map(|(name, _)| name).collect();
        names
            .iter()
            .find(|name| name.as_str() == "origin")
            .or(names.first())
            .map(|name| name.to_string())
    })
}

/// 远程的默认分支：`refs/remotes/<远程>/HEAD` 指着的；没设时按有没有 main、master、develop 猜。
fn default_branch(snapshot: &Snapshot, remote: &str) -> Option<String> {
    let recorded = (snapshot.remotes.iter())
        .find(|(name, _)| name == remote)
        .and_then(|(_, info)| info.head.clone());
    recorded.or_else(|| {
        ["main", "master", "develop"]
            .into_iter()
            .find(|name| {
                let full = format!("{remote}/{name}");
                snapshot.refs.remotes.iter().any(|b| b.name == full)
            })
            .map(str::to_string)
    })
}

/// 要打开的网页。
pub enum Page<'a> {
    Commit(&'a str),
    Branch(&'a str),
    /// 从这个分支创建合并请求
    NewRequest(&'a str),
}

/// 远程 `remote` 上的网页；平台认不出来（「其他」）、拼不出的回仓库首页，第二项说明是不是退回了首页。远程
/// 不是托管平台的地址是 None。
pub fn page_url(
    snapshot: &Snapshot,
    remote: &str,
    forge: &Forge,
    page: Page,
) -> Option<(String, bool)> {
    let web = web_of(snapshot, remote)?;
    let url = match page {
        Page::Commit(id) => web.commit(forge, id),
        Page::Branch(branch) => web.branch(forge, branch),
        Page::NewRequest(branch) => {
            let target = default_branch(snapshot, remote).filter(|target| target != branch);
            web.new_request(forge, branch, target.as_deref())
        }
    };
    Some(match url {
        Some(url) => (url, false),
        None => (web.base, true),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::refs::Branch;
    use fr_core::repo::Remote;

    fn branch(name: &str, upstream: Option<&str>) -> Branch {
        Branch {
            name: name.into(),
            target: "abc".into(),
            current: false,
            upstream: upstream.map(str::to_string),
            ahead: 0,
            behind: 0,
            gone: false,
        }
    }

    fn snapshot() -> Snapshot {
        let remote = |url: &str| Remote {
            url: Some(url.into()),
            ..Remote::default()
        };
        let mut snapshot = Snapshot {
            remotes: vec![
                ("origin".into(), remote("git@github.com:me/kuai.git")),
                (
                    "team/x".into(),
                    remote("https://git.example.com/team/x.git"),
                ),
                ("local".into(), remote("/srv/git/kuai.git")),
            ],
            ..Snapshot::default()
        };
        snapshot.refs.branches = vec![
            branch("feat", Some("team/x/feat")),
            branch("solo", None),
            branch("main", Some("origin/main")),
        ];
        snapshot.refs.remotes = vec![
            branch("origin/main", None),
            branch("origin/solo", None),
            branch("team/x/feat", None),
        ];
        snapshot
    }

    #[test]
    fn 远程分支按最长的远程名拆() {
        let snapshot = snapshot();
        assert_eq!(
            split_remote_ref(&snapshot, "team/x/feat"),
            Some(("team/x".into(), "feat".into()))
        );
        assert_eq!(
            split_remote_ref(&snapshot, "origin/a/b"),
            Some(("origin".into(), "a/b".into()))
        );
    }

    #[test]
    fn 合并请求的来源_上游或同名远程分支() {
        let snapshot = snapshot();
        assert_eq!(
            request_source(&snapshot, "feat"),
            Some(("team/x".into(), "feat".into()))
        );
        assert_eq!(
            request_source(&snapshot, "solo"),
            Some(("origin".into(), "solo".into()))
        );
        assert_eq!(request_source(&snapshot, "none"), None);
        // 本机路径的远程没有网页
        let known: Vec<_> = (web_remotes(&snapshot, "").into_iter().map(|web| web.known)).collect();
        assert_eq!(known, [Some("github".into()), None]);
    }

    #[test]
    fn 合并请求合并到远程默认分支() {
        let snapshot = snapshot();
        let github = hosting::find_on("", "github");
        let (url, fallback) =
            page_url(&snapshot, "origin", &github, Page::NewRequest("solo")).unwrap();
        assert_eq!(
            url,
            "https://github.com/me/kuai/compare/main...solo?expand=1"
        );
        assert!(!fallback);
        let (url, fallback) =
            page_url(&snapshot, "origin", &Forge::other(), Page::Commit("abc")).unwrap();
        assert_eq!(url, "https://github.com/me/kuai");
        assert!(fallback);
        assert!(page_url(&snapshot, "local", &github, Page::Commit("abc")).is_none());
    }
}
