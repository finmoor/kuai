//! 托管平台要读的：远程的地址，创建合并请求时没填的照什么（[`crate::native`] 的 `plugin.forge.*`）。

use std::path::Path;

use anyhow::Result;
use fr_core::forge::{Draft as Shown, State};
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

fn on_remote(remote: &str, branch: &str) -> String {
    format!("refs/remotes/{remote}/{branch}")
}

fn count(dir: &str, range: &str) -> u64 {
    (read(dir, &["rev-list", "--count", range]).parse()).unwrap_or_default()
}

fn refuse(said: impl Into<String>) -> anyhow::Error {
    ApiError::new(ErrorCode::BadRequest, said).into()
}

/// 一个合并请求的两头：没写的来源是当前分支（不在任何分支上的是空的），没写的目标是默认分支（定不下来的
/// 是空的）。
fn ends(dir: &str, remote: &str, source: &str, target: &str) -> Result<(String, String)> {
    for name in [source, target] {
        if !name.is_empty() {
            check_rev(name)?;
        }
    }
    let target = match target {
        "" => default_branch(dir, remote).unwrap_or_default(),
        name => name.to_string(),
    };
    let source = match source {
        "" => read(dir, &["symbolic-ref", "--quiet", "--short", "HEAD"]),
        name => name.to_string(),
    };
    Ok((source, target))
}

/// 本地分支 `local` 在远程上叫什么：同名的，没有同名的看上游。没推送过的是 None。
fn pushed_as(dir: &str, remote: &str, local: &str, target: &str) -> Option<String> {
    if exists(dir, &on_remote(remote, local)) {
        return Some(local.to_string());
    }
    let upstream = format!("refs/heads/{local}");
    let upstream = read(dir, &["for-each-ref", "--format=%(upstream)", &upstream]);
    (upstream.strip_prefix(&on_remote(remote, "")))
        // 刚从目标分支建出来的，上游就是目标分支
        .filter(|name| *name != target && exists(dir, &on_remote(remote, name)))
        .map(str::to_string)
}

/// 说明里最多列几个提交。
const LISTED: usize = 20;

/// 标题和说明：用 `range` 里最早的那个提交的，其余的列在说明后面。没有能用的，标题是分支名。
fn words(dir: &str, range: &str, branch: &str) -> (String, String) {
    let log = ["log", "--no-merges", "--reverse", "--format=%s%x00%b%x01"];
    let log = read(dir, &[&log[..], &[range]].concat());
    let mut commits = (log.split('\u{1}'))
        .map(|one| one.split_once('\0').unwrap_or((one, "")))
        .map(|(subject, body)| (subject.trim(), body.trim()))
        // 变基时会并进前面的不算
        .filter(|(subject, _)| {
            let folded = ["fixup! ", "squash! ", "amend! "];
            !subject.is_empty() && !folded.iter().any(|mark| subject.starts_with(mark))
        });
    let Some((title, body)) = commits.next() else {
        return (branch.into(), String::new());
    };
    let mut rest: Vec<&str> = Vec::new();
    for (subject, _) in commits {
        if subject != title && !rest.contains(&subject) {
            rest.push(subject);
        }
    }
    if rest.len() > LISTED {
        rest.truncate(LISTED);
        rest.push("…");
    }
    let list: Vec<String> = rest.iter().map(|subject| format!("- {subject}")).collect();
    let parts = [body.to_string(), list.join("\n")];
    let parts: Vec<String> = parts.into_iter().filter(|part| !part.is_empty()).collect();
    (title.into(), parts.join("\n\n"))
}

/// `source`（空的是当前分支）到 `target`（空的是默认分支）的合并请求怎么写。没推送、没有新的提交的说明白，
/// 不去问平台。
pub fn draft_request(dir: &str, remote: &str, source: &str, target: &str) -> Result<Draft> {
    let (local, target) = ends(dir, remote, source, target)?;
    if target.is_empty() {
        return Err(refuse(tr("无法确定默认分支，请指定目标分支")));
    }
    if local.is_empty() {
        return Err(refuse(tr("当前不在任何分支上，请指定来源分支")));
    }
    if local == target {
        return Err(refuse(tf!(
            "来源分支与目标分支相同：{branch}",
            branch = local
        )));
    }
    let source = pushed_as(dir, remote, &local, &target).ok_or_else(|| {
        let said = tf!(
            "分支 {branch} 尚未推送到 {remote}",
            branch = local.as_str(),
            remote
        );
        refuse(said)
    })?;
    let (mut title, mut body) = (source.clone(), String::new());
    let (from, tip) = (on_remote(remote, &target), on_remote(remote, &source));
    if exists(dir, &from) {
        let range = format!("{from}..{tip}");
        if count(dir, &range) == 0 {
            return Err(refuse(nothing(&source, &target)));
        }
        (title, body) = words(dir, &range, &source);
    }
    Ok(Draft {
        unpushed: count(dir, &format!("{tip}..refs/heads/{local}")),
        source,
        target,
        title,
        body,
    })
}

fn nothing(source: &str, target: &str) -> String {
    tf!("{source} 没有 {target} 之外的提交", source, target)
}

/// 创建合并请求的框里先填着的，同 [`draft_request`]，只是还没推送、还创建不了的也给，原因写在
/// [`Shown::problem`]。
pub fn preview_request(dir: &str, remote: &str, source: &str, target: &str) -> Result<Shown> {
    let (local, target) = ends(dir, remote, source, target)?;
    let names = |under: &str| -> Vec<String> {
        // 远程的 HEAD 指着别的分支，不算一个
        let format = "--format=%(refname)%00%(symref)";
        let all = read(dir, &["for-each-ref", format, under]);
        (all.lines())
            .filter_map(|line| line.strip_suffix('\0')?.strip_prefix(under))
            .map(str::to_string)
            .collect()
    };
    let first = |mut names: Vec<String>, first: &str| {
        names.sort_by_key(|name| name != first);
        names
    };
    let main = default_branch(dir, remote).unwrap_or_default();
    let now = read(dir, &["symbolic-ref", "--quiet", "--short", "HEAD"]);
    let on = match local.as_str() {
        "" => None,
        local => pushed_as(dir, remote, local, &target),
    };
    let mut shown = Shown {
        sources: first(names("refs/heads/"), &now),
        targets: first(names(&on_remote(remote, "")), &main),
        pushed_as: on.clone().unwrap_or_else(|| local.clone()),
        fresh: on.is_none(),
        title: local.clone(),
        source: local.clone(),
        target: target.clone(),
        ..Shown::default()
    };
    let from = on_remote(remote, &target);
    shown.problem = if shown.targets.is_empty() {
        Some(tf!("远程 {remote} 没有可作为目标的分支", remote))
    } else if target.is_empty() || !exists(dir, &from) {
        Some(tr("请选择目标分支").into())
    } else if local.is_empty() {
        Some(tr("请选择来源分支").into())
    } else if local == target {
        Some(tr("来源分支与目标分支相同").into())
    } else {
        None
    };
    if shown.problem.is_some() {
        return Ok(shown);
    }
    let here = format!("refs/heads/{local}");
    let there = on.map(|name| on_remote(remote, &name));
    if exists(dir, &here) {
        shown.unpushed = match &there {
            Some(there) => count(dir, &format!("{there}..{here}")),
            None => count(dir, &format!("{from}..{here}")),
        };
    }
    // 都推送了的照远程上的：别人可能又推了几个
    let tip = match there {
        Some(there) if shown.unpushed == 0 => there,
        _ => here,
    };
    if !exists(dir, &tip) {
        shown.problem = Some(tf!("未找到分支 {name}", name = local));
        return Ok(shown);
    }
    let range = format!("{from}..{tip}");
    shown.commits = count(dir, &range);
    if shown.commits == 0 {
        shown.problem = Some(nothing(&local, &target));
        return Ok(shown);
    }
    (shown.files, shown.added, shown.removed) = changed(dir, &format!("{from}...{tip}"));
    (shown.title, shown.body) = words(dir, &range, &local);
    if let Some(template) = template(dir, &from) {
        shown.body = match shown.body.is_empty() {
            true => template,
            false => format!("{}\n\n{template}", shown.body),
        };
    }
    Ok(shown)
}

/// 改了几个文件、增删几行。
fn changed(dir: &str, range: &str) -> (u64, u64, u64) {
    let said = read(dir, &["diff", "--shortstat", range]);
    // 「 3 files changed, 12 insertions(+), 4 deletions(-)」，没有的那一段不写
    let number = |what: &str| {
        (said.split(','))
            .find(|part| part.contains(what))
            .and_then(|part| part.split_whitespace().next()?.parse().ok())
            .unwrap_or_default()
    };
    (number("changed"), number("(+)"), number("(-)"))
}

/// 放说明模板的目录。
const TEMPLATES: [&str; 5] = [
    ".github/",
    ".gitlab/merge_request_templates/",
    ".gitea/",
    ".gitee/",
    "docs/",
];

/// 仓库里写好的合并请求说明模板，照目标分支上的。
fn template(dir: &str, from: &str) -> Option<String> {
    let list = |under: &[&str]| {
        let args = ["ls-tree", "-z", "--name-only", from];
        read(dir, &[&args[..], under].concat())
    };
    let found = (list(&TEMPLATES).split('\0').chain(list(&[]).split('\0')))
        .find(|path| {
            let path = path.to_ascii_lowercase();
            let name = path.rsplit('/').next().unwrap_or_default();
            match path.starts_with(".gitlab/") {
                true => name == "default.md",
                false => name.starts_with("pull_request_template.") && name.ends_with(".md"),
            }
        })?
        .to_string();
    let text = read(dir, &["show", &format!("{from}:{found}")]);
    (!text.is_empty()).then_some(text)
}

/// 一个合并请求从哪个提交比起：来源分出去的那里。已经合并进去的，`head` 自己就在目标里，要看合并之前的目标。
pub fn request_base(
    dir: &str,
    remote: &str,
    target: &str,
    head: &str,
    state: State,
) -> Result<String> {
    let missing = |said: String| Err(ApiError::not_found(said));
    for name in [target, head] {
        check_rev(name)?;
    }
    if !exists(dir, &format!("{head}^{{commit}}")) {
        let id: String = head.chars().take(8).collect();
        return missing(tf!("尚未获取提交 {id}", id));
    }
    let target = on_remote(remote, target);
    if !exists(dir, &target) {
        return missing(tf!(
            "未找到分支 {name}",
            name = target.trim_start_matches("refs/remotes/")
        ));
    }
    let base = |one: &str| match read(dir, &["merge-base", one, head]) {
        none if none.is_empty() => {
            let said = tr("来源分支与目标分支没有共同的提交");
            Err(ApiError::new(ErrorCode::Failed, said).into())
        }
        base => Ok(base),
    };
    let common = base(&target)?;
    if common != head || state != State::Merged {
        return Ok(common);
    }
    let merges = [
        "rev-list",
        "--first-parent",
        "--merges",
        "--parents",
        &format!("{head}..{target}"),
    ];
    let merges = read(dir, &merges);
    // 一行：合并提交、合并之前的目标、并进来的
    let before = merges.lines().find_map(|line| {
        let mut parents = line.split(' ').skip(1);
        let before = parents.next()?;
        parents.any(|one| one == head).then_some(before)
    });
    match before {
        Some(before) => base(before),
        None => {
            let said = tr("以快进方式合并，无法确定包含哪些改动");
            Err(ApiError::new(ErrorCode::Failed, said).into())
        }
    }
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
        // 不止一个的用最早那个的，其余的列出来；没推送的数出来
        commit(&work, "two");
        assert_eq!(draft("", "").unwrap().unpushed, 1);
        git(&work, &["push", "-q", "origin", "topic"]);
        let two = draft("topic", "main").unwrap();
        let said = (&*two.title, &*two.body, two.unpushed);
        assert_eq!(said, ("one", "why\n\n- two", 0));
        // 远程上另起了名字的看上游
        git(&work, &["checkout", "-q", "-b", "local", "topic"]);
        git(&work, &["push", "-q", "-u", "origin", "local:shared"]);
        assert_eq!(draft("", "").unwrap().source, "shared");
        git(&work, &["checkout", "-q", "--detach"]);
        assert!(draft("", "").is_err());
    }

    fn write(dir: &Path, path: &str, text: &str) {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        git(dir, &["add", "-A"]);
    }

    fn head(dir: &Path) -> String {
        read(&dir.to_string_lossy(), &["rev-parse", "HEAD"])
    }

    /// 一个空的远程、一个推送过 `main` 的仓库。
    fn pushed() -> (TempDir, std::path::PathBuf, String) {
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
        (temp, work, dir)
    }

    #[test]
    fn 创建合并请求前先看一眼() {
        let (_temp, work, dir) = pushed();
        let look =
            |source: &str, target: &str| preview_request(&dir, "origin", source, target).unwrap();
        // 在默认分支上：说为什么不能创建，两头照样能选
        let shown = look("", "");
        assert!(shown.problem.unwrap().contains("相同"));
        assert_eq!(
            (shown.sources, shown.targets),
            (vec!["main".into()], vec!["main".into()])
        );
        // 没推送过的：提交、文件照数，都算待推送
        git(
            &work,
            &["checkout", "-q", "-b", "topic", "--track", "origin/main"],
        );
        assert!(look("", "").problem.unwrap().contains("之外的提交"));
        write(&work, "a.txt", "1\n2\n");
        commit(&work, "加一个文件\n\n说明");
        let shown = look("", "");
        assert_eq!((shown.problem, shown.fresh), (None, true));
        assert_eq!((&*shown.pushed_as, &*shown.target), ("topic", "main"));
        let counted = (shown.commits, shown.files, shown.added, shown.removed);
        assert_eq!((counted, shown.unpushed), ((1, 1, 2, 0), 1));
        assert_eq!((&*shown.title, &*shown.body), ("加一个文件", "说明"));
        assert_eq!(shown.sources, ["topic", "main"]);
        // 推送过、又多了几个：只有它们待推送；说明里列出来，改前面那个的不列
        git(&work, &["push", "-q", "origin", "topic:shared"]);
        git(&work, &["branch", "-q", "--set-upstream-to=origin/shared"]);
        write(&work, "a.txt", "1\n");
        commit(&work, "two");
        commit(&work, "fixup! two");
        let shown = look("", "");
        assert_eq!((shown.fresh, &*shown.pushed_as), (false, "shared"));
        assert_eq!((shown.commits, shown.unpushed), (3, 2));
        let said = (&*shown.title, &*shown.body);
        assert_eq!(said, ("加一个文件", "说明\n\n- two"));
        assert_eq!(shown.targets, ["main", "shared"]);
        // 目标分支上有说明模板的先填上
        git(&work, &["checkout", "-q", "main"]);
        write(&work, ".github/PULL_REQUEST_TEMPLATE.md", "## 测试\n");
        commit(&work, "template");
        git(&work, &["push", "-q", "origin", "main"]);
        assert_eq!(look("topic", "").body, "说明\n\n- two\n\n## 测试");
        // 不在任何分支上、目标分支没有的
        git(&work, &["checkout", "-q", "--detach"]);
        assert!(look("", "").problem.unwrap().contains("来源分支"));
        assert!(look("topic", "gone").problem.unwrap().contains("目标分支"));
        assert!(preview_request(&dir, "origin", "--all", "").is_err());
    }

    #[test]
    fn 合并请求改了什么() {
        let (_temp, work, dir) = pushed();
        let first = head(&work);
        let base = |head: &str, state| request_base(&dir, "origin", "main", head, state);
        git(&work, &["checkout", "-q", "-b", "topic"]);
        commit(&work, "one");
        let topic = head(&work);
        assert_eq!(base(&topic, State::Open).unwrap(), first);
        // 合并进去以后，分出去的地方不变
        git(&work, &["checkout", "-q", "main"]);
        commit(&work, "aside");
        let who = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
        let merge = ["merge", "-q", "--no-ff", "--no-edit", "topic"];
        git(&work, &[&who[..], &merge].concat());
        commit(&work, "later");
        git(&work, &["push", "-q", "origin", "main"]);
        assert_eq!(base(&topic, State::Merged).unwrap(), first);
        // 压成一个提交合并的：来源不在目标里
        git(&work, &["checkout", "-q", "-b", "squashed"]);
        let from = head(&work);
        commit(&work, "two");
        let squashed = head(&work);
        assert_eq!(base(&squashed, State::Merged).unwrap(), from);
        // 快进的说不清；没获取的说没获取
        git(&work, &["push", "-q", "origin", "squashed:main"]);
        assert!(
            base(&squashed, State::Merged)
                .unwrap_err()
                .to_string()
                .contains("快进")
        );
        assert_eq!(base(&squashed, State::Closed).unwrap(), squashed);
        let missing = base(&"1".repeat(40), State::Open).unwrap_err();
        assert_eq!(ApiError::from_anyhow(&missing).code, ErrorCode::NotFound);
        assert!(request_base(&dir, "origin", "gone", &topic, State::Open).is_err());
    }

    #[test]
    fn 完整的提交号不查() {
        let full = "A".repeat(40);
        assert_eq!(commit_at("nowhere", &full), Some(full.to_lowercase()));
        assert_eq!(commit_at("nowhere", "--all"), None);
    }
}
