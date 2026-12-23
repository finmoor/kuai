//! 托管平台要读的：远程的地址，创建合并请求时没填的照什么（[`crate::native`] 的 `plugin.forge.*`）。

use std::path::Path;

use anyhow::Result;
use fr_core::hosting::{self, Web};
use fr_core::i18n::tr;
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::tf;

use super::read::check_rev;
use super::{git, git_ok, remote_of};

/// 远程没说默认分支时挨个找。
const DEFAULTS: [&str; 3] = ["main", "master", "develop"];

/// 一条 git 的输出；失败是空的。
fn read(dir: &str, args: &[&str]) -> String {
    let args = args.iter().map(|arg| arg.to_string()).collect();
    let out = git_ok(Path::new(dir), args, None);
    String::from_utf8_lossy(&out).trim().to_string()
}

fn exists(dir: &str, name: &str) -> bool {
    !read(dir, &["rev-parse", "--verify", "--quiet", name]).is_empty()
}

/// 目录 `dir` 所在仓库的远程 `remote` 和它的地址；空的照 [`remote_of`]。
pub fn remote_at(dir: &str, remote: &str) -> Option<(String, String)> {
    let remote = match remote {
        "" => remote_of(|args| read(dir, args))?,
        // 当成参数了
        name if name.starts_with('-') => return None,
        name => name.to_string(),
    };
    let url = read(dir, &["remote", "get-url", &remote]);
    (!url.is_empty()).then_some((remote, url))
}

/// 仓库的远程里有网页的。
pub fn webs_at(dir: &str) -> Vec<Web> {
    let remotes = read(dir, &["remote", "-v"]);
    (remotes.lines())
        .filter_map(|line| {
            let (_, rest) = line.split_once('\t')?;
            hosting::web(rest.split_once(" (fetch)")?.0)
        })
        .collect()
}

/// 提交的写法换成完整的提交号。本来就是完整的不查：别人的合并请求，提交可能还没抓取下来。
pub fn commit_at(dir: &str, rev: &str) -> Option<String> {
    let full = matches!(rev.len(), 40 | 64) && rev.bytes().all(|b| b.is_ascii_hexdigit());
    if full {
        return Some(rev.to_ascii_lowercase());
    }
    check_rev(rev).ok()?;
    let name = format!("{rev}^{{commit}}");
    let found = read(dir, &["rev-parse", "--verify", "--quiet", &name]);
    (!found.is_empty()).then_some(found)
}

/// 仓库 `dir` 里真有的提交，完整的提交号。没有的、不是仓库的说明白。
pub fn known_commit(dir: &str, rev: &str) -> Result<String> {
    let found = match check_rev(rev) {
        Ok(()) => read(
            dir,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{rev}^{{commit}}"),
            ],
        ),
        Err(_) => String::new(),
    };
    match found.is_empty() {
        true => Err(lost(dir, tf!("未找到提交 {id}", id = rev))),
        false => Ok(found),
    }
}

/// 仓库 `dir` 里真有的分支：名字、在哪个远程（本地的是空的）。`remote` 空着而没有这个本地分支的，再当
/// `远程/分支` 找一遍。
pub fn known_branch(dir: &str, branch: &str, remote: &str) -> Result<(String, String)> {
    let is = |name: &str| {
        let args = ["show-ref", "--verify", "--quiet", &format!("refs/{name}")];
        git(Path::new(dir), args.map(String::from).to_vec(), None).is_ok()
    };
    let found = match (branch, remote) {
        ("", _) => None,
        (_, "") if is(&format!("heads/{branch}")) => Some((branch, "")),
        (_, "") if is(&format!("remotes/{branch}")) => {
            let remotes = read(dir, &["remote"]);
            // 远程的名字里可以有 `/`：最长的那个
            (remotes.lines())
                .filter_map(|remote| {
                    Some((branch.strip_prefix(remote)?.strip_prefix('/')?, remote))
                })
                .max_by_key(|(_, remote)| remote.len())
                .map(|(name, remote)| (name, &branch[..remote.len()]))
        }
        _ if !remote.is_empty() && is(&format!("remotes/{remote}/{branch}")) => {
            Some((branch, remote))
        }
        _ => None,
    };
    let (branch, remote) =
        found.ok_or_else(|| lost(dir, tf!("未找到分支 {name}", name = branch)))?;
    Ok((branch.to_string(), remote.to_string()))
}

/// 找不到：不是仓库的说不是仓库，是的照 `said` 说。
fn lost(dir: &str, said: String) -> anyhow::Error {
    let repo = !read(dir, &["rev-parse", "--git-dir"]).is_empty();
    let said = match repo {
        true => said,
        false => tf!("{dir} 不是 Git 仓库", dir),
    };
    fr_core::protocol::ApiError::not_found(&said)
}

/// 照仓库补齐的合并请求。
#[derive(Debug, PartialEq)]
pub struct Draft {
    /// 来源分支，远程上的名字
    pub source: String,
    pub target: String,
    pub title: String,
    pub body: String,
    /// 本地还有几个提交没推送
    pub unpushed: u64,
}

/// `source`（空的是当前分支）到 `target`（空的是默认分支）的合并请求怎么写。没推送、没有新的提交的说明白，
/// 不去问平台。
pub fn draft_request(dir: &str, remote: &str, source: &str, target: &str) -> Result<Draft> {
    let refuse = |code: ErrorCode, said: String| Err(ApiError::new(code, said).into());
    for name in [source, target] {
        if !name.is_empty() {
            check_rev(name)?;
        }
    }
    let on_remote = |branch: &str| format!("refs/remotes/{remote}/{branch}");
    let target = match target {
        "" => default_branch(dir, remote).ok_or_else(|| {
            let said = tr("无法确定默认分支，请指定目标分支");
            ApiError::new(ErrorCode::BadRequest, said)
        })?,
        name => name.to_string(),
    };
    let local = match source {
        "" => read(dir, &["symbolic-ref", "--quiet", "--short", "HEAD"]),
        name => name.to_string(),
    };
    if local.is_empty() {
        let said = tr("当前不在任何分支上，请指定来源分支").to_string();
        return refuse(ErrorCode::BadRequest, said);
    }
    if local == target {
        let said = tf!("来源分支与目标分支相同：{branch}", branch = local);
        return refuse(ErrorCode::BadRequest, said);
    }
    // 远程上叫什么：同名的，没有同名的看上游
    let source = match exists(dir, &on_remote(&local)) {
        true => local.clone(),
        false => {
            let upstream = format!("refs/heads/{local}");
            let upstream = read(dir, &["for-each-ref", "--format=%(upstream)", &upstream]);
            let upstream = (upstream.strip_prefix(&on_remote("")))
                // 刚从目标分支建出来的，上游就是目标分支
                .filter(|name| *name != target && exists(dir, &on_remote(name)));
            match upstream {
                Some(name) => name.to_string(),
                None => {
                    let said = tf!("分支 {branch} 尚未推送到 {remote}", branch = local, remote);
                    return refuse(ErrorCode::BadRequest, said);
                }
            }
        }
    };
    let count = |range: &str| -> u64 {
        (read(dir, &["rev-list", "--count", range]).parse()).unwrap_or_default()
    };
    let (mut title, mut body) = (source.clone(), String::new());
    if exists(dir, &on_remote(&target)) {
        let range = format!("{}..{}", on_remote(&target), on_remote(&source));
        if count(&range) == 0 {
            let said = tf!("{source} 没有 {target} 之外的提交", source, target);
            return refuse(ErrorCode::BadRequest, said);
        }
        let log = ["log", "--no-merges", "-n", "2", "--format=%s%x00%b%x01"];
        let log = read(dir, &[&log[..], &[&range]].concat());
        let mut commits = log.split('\u{1}').filter(|one| !one.trim().is_empty());
        if let (Some(only), None) = (commits.next(), commits.next()) {
            let (subject, rest) = only.split_once('\0').unwrap_or((only, ""));
            if !subject.trim().is_empty() {
                (title, body) = (subject.trim().into(), rest.trim().into());
            }
        }
    }
    let ahead = format!("{}..refs/heads/{local}", on_remote(&source));
    Ok(Draft {
        unpushed: count(&ahead),
        source,
        target,
        title,
        body,
    })
}

/// 远程的默认分支：克隆时记下的，没有的找常见的几个。
fn default_branch(dir: &str, remote: &str) -> Option<String> {
    let head = format!("refs/remotes/{remote}/HEAD");
    let head = read(dir, &["symbolic-ref", "--quiet", &head]);
    let start = format!("refs/remotes/{remote}/");
    if let Some(name) = head.strip_prefix(&start) {
        return Some(name.to_string());
    }
    (DEFAULTS.iter())
        .find(|name| exists(dir, &format!("{start}{name}")))
        .map(|name| name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::TempDir;

    fn git(dir: &Path, args: &[&str]) {
        fr_core::git::run(dir, args).unwrap();
    }

    fn commit(dir: &Path, message: &str) {
        let who = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
        let what = ["commit", "-q", "--allow-empty", "-m", message];
        git(dir, &[&who[..], &what].concat());
    }

    #[test]
    fn 合并请求没填的照仓库补齐() {
        let temp = TempDir::new();
        let (hub, work) = (temp.0.join("hub.git"), temp.0.join("work"));
        for dir in [&hub, &work] {
            std::fs::create_dir_all(dir).unwrap();
        }
        git(&hub, &["init", "-q", "--bare"]);
        git(&work, &["init", "-q", "-b", "main"]);
        git(&work, &["remote", "add", "origin", &hub.to_string_lossy()]);
        commit(&work, "first");
        git(&work, &["push", "-q", "-u", "origin", "main"]);
        let dir = work.to_string_lossy().to_string();
        let draft = |source: &str, target: &str| draft_request(&dir, "origin", source, target);
        let refused = |source: &str, target: &str| draft(source, target).unwrap_err().to_string();
        assert_eq!(remote_at(&dir, "").unwrap().0, "origin");
        assert!(remote_at(&dir, "gone").is_none());
        // 没推送过的、和目标一样的、没有新提交的
        assert!(refused("", "").contains("main"));
        git(
            &work,
            &["checkout", "-q", "-b", "topic", "--track", "origin/main"],
        );
        assert!(refused("", "").contains("origin"));
        git(&work, &["push", "-q", "origin", "topic"]);
        assert!(refused("", "").contains("topic"));
        assert!(refused("--all", "").contains("无效"));
        // 一个提交的用它的说明
        commit(&work, "one\n\nwhy");
        git(&work, &["push", "-q", "origin", "topic"]);
        let one = draft("", "").unwrap();
        assert_eq!((&*one.title, &*one.body), ("one", "why"));
        assert_eq!((&*one.source, &*one.target), ("topic", "main"));
        // 不止一个的用分支名；没推送的数出来
        commit(&work, "two");
        assert_eq!(draft("", "").unwrap().unpushed, 1);
        git(&work, &["push", "-q", "origin", "topic"]);
        let two = draft("topic", "main").unwrap();
        assert_eq!((&*two.title, &*two.body, two.unpushed), ("topic", "", 0));
        // 远程上另起了名字的看上游
        git(&work, &["checkout", "-q", "-b", "local", "topic"]);
        git(&work, &["push", "-q", "-u", "origin", "local:shared"]);
        assert_eq!(draft("", "").unwrap().source, "shared");
        git(&work, &["checkout", "-q", "--detach"]);
        assert!(draft("", "").is_err());
    }

    #[test]
    fn 完整的提交号不查() {
        let full = "A".repeat(40);
        assert_eq!(commit_at("nowhere", &full), Some(full.to_lowercase()));
        assert_eq!(commit_at("nowhere", "--all"), None);
    }
}
