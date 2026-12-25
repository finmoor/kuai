//! 从远程地址拼出网页地址。只拼，不联网。

use fr_core::hosting;

use crate::url::{component, uri};

/// 走 443 端口的 SSH 用的是另一个主机名，网页还在原来的
const DOORS: [(&str, &str); 3] = [
    ("ssh.github.com", "github.com"),
    ("altssh.gitlab.com", "gitlab.com"),
    ("altssh.bitbucket.org", "bitbucket.org"),
];

/// 哪个平台。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flavor {
    Github,
    Gitlab,
    Gitea,
    Gitee,
    Bitbucket,
}

use Flavor::*;

/// 公开的站点各是哪个平台
const KNOWN: [(&str, Flavor); 6] = [
    ("github.com", Github),
    ("gitlab.com", Gitlab),
    ("gitee.com", Gitee),
    ("bitbucket.org", Bitbucket),
    ("codeberg.org", Gitea),
    ("gitea.com", Gitea),
];

/// 仓库的网页。
#[derive(Debug, PartialEq, Eq)]
pub struct Site {
    pub host: String,
    /// 末尾不带 `/`
    pub base: String,
}

fn known(host: &str) -> Option<Flavor> {
    let one = KNOWN.iter().find(|(name, _)| *name == host);
    one.map(|(_, flavor)| *flavor)
}

fn door(host: &str) -> &str {
    let one = DOORS.iter().find(|(name, _)| *name == host);
    one.map_or(host, |(_, host)| host)
}

/// 经 ssh 连、又不是公开站点的：主机名可能是 `~/.ssh/config` 里起的名字，要去问问真正是哪台。
pub fn aliased(url: &str) -> Option<String> {
    let web = hosting::web(url).filter(|web| web.guessed)?;
    let git = url.trim().to_ascii_lowercase().starts_with("git://");
    let host = door(&web.host);
    (!git && known(host).is_none()).then(|| host.to_string())
}

/// 远程地址 → 网页。`real` 是 [`aliased`] 问到的真正的主机名。没有网页的（本机路径）是 None。
pub fn web(url: &str, real: Option<&str>) -> Option<Site> {
    let web = hosting::web(url)?;
    let host = real.map_or(web.host.clone(), str::to_lowercase);
    let host = door(&host).to_string();
    let scheme = web.base.split("://").next().unwrap_or("https");
    let base = format!("{scheme}://{host}/{}", uri(&web.path()));
    Some(Site { host, base })
}

/// 是哪个平台：公开的站点直接认，再照设置里选的 `chosen`（为自己搭的选的，不套到公开的站点上），最后看
/// 主机名。看不出是 None。
pub fn flavor(host: &str, chosen: &str) -> Option<Flavor> {
    let name = match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    };
    known(name).or(match chosen {
        "github" => Some(Github),
        "gitlab" => Some(Gitlab),
        "gitea" => Some(Gitea),
        "gitee" => Some(Gitee),
        "bitbucket" => Some(Bitbucket),
        _ if name.contains("github") => Some(Github),
        _ if name.contains("gitlab") => Some(Gitlab),
        _ if name.contains("gitea") || name.contains("forgejo") => Some(Gitea),
        _ => None,
    })
}

/// 路径里的每一段转义；空的段不要。
fn joined(start: String, path: &str) -> String {
    let parts = path.split('/').filter(|part| !part.is_empty());
    parts.fold(start, |all, part| format!("{all}/{}", component(part)))
}

/// 提交 `commit` 上的文件、目录。`path` 是从仓库根目录起的，用 `/` 隔开；空的是整个仓库。
pub fn page(base: &str, flavor: Flavor, commit: &str, dir: bool, path: &str) -> String {
    let kind = match (flavor, dir) {
        (Github | Gitee, false) => "blob",
        (Github | Gitee, true) => "tree",
        (Gitlab, false) => "-/blob",
        (Gitlab, true) => "-/tree",
        (Gitea, _) => "src/commit",
        (Bitbucket, _) => "src",
    };
    joined(format!("{base}/{kind}/{commit}"), path)
}

/// 一个提交。
pub fn commit_page(base: &str, flavor: Flavor, commit: &str) -> String {
    let kind = match flavor {
        Github | Gitee | Gitea => "commit",
        Gitlab => "-/commit",
        Bitbucket => "commits",
    };
    format!("{base}/{kind}/{commit}")
}

/// 一个分支，名字里可以有 `/`。
pub fn branch_page(base: &str, flavor: Flavor, branch: &str) -> String {
    let kind = match flavor {
        Github | Gitee => "tree",
        Gitlab => "-/tree",
        Gitea => "src/branch",
        Bitbucket => "branch",
    };
    joined(format!("{base}/{kind}"), branch)
}

/// 接在文件的网页后面，跳到第几行；0 是不知道第几行。
pub fn line_mark(flavor: Flavor, path: &str, line: u32) -> String {
    let path = path.to_lowercase();
    let markdown = path.ends_with(".md") || path.ends_with(".markdown");
    match flavor {
        _ if line == 0 => String::new(),
        // 渲染出来的 Markdown 没有行号，要看原文
        Github if markdown => format!("?plain=1#L{line}"),
        Bitbucket => format!("#lines-{line}"),
        _ => format!("#L{line}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(url: &str) -> Option<String> {
        web(url, None).map(|site| site.base)
    }

    #[test]
    fn 远程地址到网页_各种写法_账号_密码_ssh_的端口不带() {
        let is = |url: &str, wanted: &str| assert_eq!(base(url).as_deref(), Some(wanted), "{url}");
        is("git@github.com:acme/app.git", "https://github.com/acme/app");
        is(
            "ssh://git@git.example.com:2222/team/sub/app.git",
            "https://git.example.com/team/sub/app",
        );
        is(
            "https://me:s3cret@git.example.com:8443/team/app.git/",
            "https://git.example.com:8443/team/app",
        );
        is(
            "http://git.example.com/team/我的%20app",
            "http://git.example.com/team/%E6%88%91%E7%9A%84%20app",
        );
        is("GitHub.com:acme/app", "https://github.com/acme/app");
        is(
            "git@git.example.com:~dev/a+b@c",
            "https://git.example.com/~dev/a+b@c",
        );
        for local in [
            "C:\\repos\\app.git",
            "C:/repos/app.git",
            "/srv/git/app.git",
            "../app",
            "file:///srv/git/app.git",
            "host:app.git",
        ] {
            assert_eq!(base(local), None, "{local}");
        }
    }

    #[test]
    fn ssh_配置里起的名字换成真正的主机_走_443_端口的换回网页的域名() {
        let alias = |url: &str| aliased(url).unwrap_or_default();
        assert_eq!(alias("git@github-work:acme/app.git"), "github-work");
        assert_eq!(alias("ssh://git@Git-Work:2222/acme/app.git"), "git-work");
        for plain in [
            "git@github.com:acme/app.git",
            "https://git.example.com/acme/app",
            "git://git.example.com/acme/app",
            "ssh://git@ssh.github.com:443/acme/app.git",
            "/srv/app.git",
            "",
        ] {
            assert_eq!(alias(plain), "", "{plain}");
        }
        let real = |url: &str, real: Option<&str>| web(url, real).unwrap().base;
        let app = "https://github.com/acme/app";
        assert_eq!(
            real("git@github-work:acme/app.git", Some("github.com")),
            app
        );
        assert_eq!(
            real("git@github-work:acme/app.git", Some("ssh.github.com")),
            app
        );
        assert_eq!(
            real("git@git-work:acme/app.git", None),
            "https://git-work/acme/app"
        );
        assert_eq!(real("ssh://git@ssh.github.com:443/acme/app.git", None), app);
        assert_eq!(
            real("ssh://git@altssh.gitlab.com:443/acme/app.git", None),
            "https://gitlab.com/acme/app"
        );
    }

    #[test]
    fn 平台_公开的站点直接认_设置只管别的_都没有就看名字() {
        assert_eq!(flavor("github.com", "gitea"), Some(Github));
        assert_eq!(flavor("git.example.com", "gitea"), Some(Gitea));
        assert_eq!(flavor("gitlab.example.com", "gitea"), Some(Gitea));
        assert_eq!(flavor("codeberg.org", "auto"), Some(Gitea));
        assert_eq!(flavor("gitlab.example.com:8443", "auto"), Some(Gitlab));
        assert_eq!(flavor("git.example.com", "auto"), None);
        assert_eq!(flavor("git.example.com", ""), None);
    }

    #[test]
    fn 链接_文件_目录_整个仓库_路径里的字转义() {
        let at = |flavor, dir, path| page("https://x/a/b", flavor, "c0ffee", dir, path);
        assert_eq!(
            at(Github, false, "src/主 #1.rs"),
            "https://x/a/b/blob/c0ffee/src/%E4%B8%BB%20%231.rs"
        );
        assert_eq!(at(Gitlab, true, "src"), "https://x/a/b/-/tree/c0ffee/src");
        assert_eq!(
            at(Gitea, false, "a.txt"),
            "https://x/a/b/src/commit/c0ffee/a.txt"
        );
        assert_eq!(at(Bitbucket, true, ""), "https://x/a/b/src/c0ffee");
    }

    #[test]
    fn 链接_提交_分支_第几行() {
        let base = "https://x/a/b";
        assert_eq!(
            commit_page(base, Gitlab, "c0ffee"),
            "https://x/a/b/-/commit/c0ffee"
        );
        assert_eq!(
            commit_page(base, Bitbucket, "c0ffee"),
            "https://x/a/b/commits/c0ffee"
        );
        assert_eq!(
            branch_page(base, Github, "feat/登录#2"),
            "https://x/a/b/tree/feat/%E7%99%BB%E5%BD%95%232"
        );
        assert_eq!(
            branch_page(base, Gitea, "main"),
            "https://x/a/b/src/branch/main"
        );
        assert_eq!(line_mark(Github, "src/a.rs", 12), "#L12");
        assert_eq!(line_mark(Github, "README.md", 12), "?plain=1#L12");
        assert_eq!(line_mark(Bitbucket, "README.md", 12), "#lines-12");
        assert_eq!(line_mark(Gitlab, "a.rs", 0), "");
    }
}
