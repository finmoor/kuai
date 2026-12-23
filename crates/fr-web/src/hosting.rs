//! 托管平台的网页（同电脑版 fr-git/src/repo/web.rs）：「更多 › 在浏览器中打开」、分支和提交的「在网页上
//! 查看」、创建拉取请求。只拼地址，由浏览器打开；平台照主机上指定的。合并请求、检查见 [`fr_front::forge`]。

use fr_core::hosting::{self, Forge, Web};
use fr_core::repo::Snapshot;
use fr_front::forge::{default_branch, pushed, split};

fn web_of(snapshot: &Snapshot, remote: &str) -> Option<Web> {
    let (_, info) = snapshot.remotes.iter().find(|(name, _)| name == remote)?;
    hosting::web(info.url.as_deref()?)
}

/// 本地分支 `branch` 在网页上是哪个远程的哪个分支；没推送过、那个远程没有网页是 None。
pub fn request_source(snapshot: &Snapshot, branch: &str) -> Option<(String, String)> {
    let refs = &snapshot.refs;
    let branch = refs.branches.iter().find(|one| one.name == branch)?;
    let to = pushed(branch, refs, &snapshot.remotes)?;
    let gone = to.tip.is_empty() || web_of(snapshot, &to.remote).is_none();
    (!gone).then_some((to.remote, to.branch))
}

/// 看提交用哪个远程：当前分支上游所在的，没有就是默认的（origin，或第一个）。
pub fn web_remote(snapshot: &Snapshot) -> Option<String> {
    let upstream = snapshot.head.upstream.as_deref();
    let upstream = upstream.and_then(|up| split(up, &snapshot.remotes));
    upstream.map(|(remote, _)| remote.to_string()).or_else(|| {
        let names: Vec<&String> = snapshot.remotes.iter().map(|(name, _)| name).collect();
        names
            .iter()
            .find(|name| name.as_str() == "origin")
            .or(names.first())
            .map(|name| name.to_string())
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
            let target = default_branch(remote, &snapshot.refs, &snapshot.remotes)
                .filter(|target| target != branch);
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
    fn 在网页上是哪个分支() {
        let mut snapshot = snapshot();
        let source = |snapshot: &Snapshot, name: &str| request_source(snapshot, name);
        let some = |remote: &str, name: &str| Some((remote.to_string(), name.to_string()));
        assert_eq!(source(&snapshot, "feat"), some("team/x", "feat"));
        assert_eq!(source(&snapshot, "solo"), some("origin", "solo"));
        assert_eq!(source(&snapshot, "none"), None);
        // 从 main 建出来、还没推送的
        snapshot
            .refs
            .branches
            .push(branch("fresh", Some("origin/main")));
        assert_eq!(source(&snapshot, "fresh"), None);
        // 推到本机路径的远程没有网页
        snapshot
            .refs
            .branches
            .push(branch("disk", Some("local/disk")));
        snapshot.refs.remotes.push(branch("local/disk", None));
        assert_eq!(source(&snapshot, "disk"), None);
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
