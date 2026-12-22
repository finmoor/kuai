//! 网页能做什么：要去的地址放行、拦下，还是交给系统浏览器。

// Windows 以外不嵌网页，只有测试用到
#![cfg_attr(not(windows), allow(dead_code))]

use fr_core::term_link::loopback;

/// 静态网页的地址。内容由 Kuai 直接给，不经网络；`.invalid` 是保留的域名，解析不到别处。
pub(crate) const STATIC_URL: &str = "https://kuai-static.invalid/";
const STATIC_HOST: &str = "kuai-static.invalid";

/// 静态网页的内容安全策略：不联网、不跑脚本，只留内联的样式和图片、字体（网页端的隔离框同一条）。
/// `allow-popups` 是为了 `target=_blank` 的链接能交给系统浏览器：没有脚本，只有用户点得出来。
pub(crate) const STATIC_CSP: &str = "default-src 'none'; img-src data:; style-src 'unsafe-inline'; \
     font-src data:; form-action 'none'; base-uri 'none'; sandbox allow-popups";

/// 网页的权限。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Access {
    /// 一份 HTML：不跑脚本、不联网
    Static,
    /// 本机的一个来源：能跑脚本，只在这个来源里跳
    Live(Origin),
}

/// 来源：主机和端口（只有 `http://` 的本机地址，见 [`Origin::of_local`]）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Origin(String);

impl Origin {
    /// 本机地址（`http://127.0.0.1:端口/…`）的来源；别的地址是 None：不把外面的网站嵌进来。
    pub(crate) fn of_local(url: &str) -> Option<Origin> {
        loopback(url)?;
        authority(url).map(Origin)
    }

    fn contains(&self, url: &str) -> bool {
        authority(url).as_ref() == Some(&self.0)
    }
}

/// `http://` 地址的主机和端口。别的协议是 None。
fn authority(url: &str) -> Option<String> {
    let host = host_of(strip_scheme(url, "http")?)?;
    Some(host.strip_suffix(":80").unwrap_or(&host).to_string())
}

/// `://` 后面那一截里的主机和端口：小写，不带用户名。
fn host_of(rest: &str) -> Option<String> {
    let end = rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len());
    let host = rest[..end].rsplit('@').next()?.to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

/// 去掉 `scheme://`（不分大小写）。
fn strip_scheme<'a>(url: &'a str, scheme: &str) -> Option<&'a str> {
    let (head, rest) = url.split_once("://")?;
    head.eq_ignore_ascii_case(scheme).then_some(rest)
}

/// 系统浏览器打得开的网址。
fn is_web(url: &str) -> bool {
    strip_scheme(url, "http").is_some() || strip_scheme(url, "https").is_some()
}

/// 去掉 `#` 后面的。
fn without_fragment(url: &str) -> &str {
    url.split('#').next().unwrap_or(url)
}

/// 两个网址是不是同一页：不管 `#` 后面的，也不管是不是换成了 `https`（浏览器会自己换）。
pub(crate) fn same_page(a: &str, b: &str) -> bool {
    let rest = |url: &str| {
        let url = without_fragment(url);
        url.split_once("://")
            .map_or(url, |(_, rest)| rest)
            .to_string()
    };
    rest(a) == rest(b)
}

/// 一个要去的地址怎么办。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    Allow,
    /// 拦下，什么也不做
    Block,
    /// 拦下，交给系统浏览器
    External,
}

impl Access {
    /// 整页要跳到 `url`。`user`：用户点出来的。
    ///
    /// 不是用户点的（脚本、`<meta refresh>` 自己跳的）不交给系统浏览器：打开一份文件就弹出外面的网站。
    pub(crate) fn navigate(&self, url: &str, user: bool) -> Verdict {
        let inside = match self {
            Access::Static => without_fragment(url) == STATIC_URL,
            Access::Live(origin) => origin.contains(url),
        };
        match inside || url.eq_ignore_ascii_case("about:blank") {
            true => Verdict::Allow,
            false => self.leave(url, user),
        }
    }

    /// 页面里的框要载入 `url`。
    pub(crate) fn frame(&self, url: &str) -> Verdict {
        let lower = url.to_ascii_lowercase();
        let own = ["about:", "data:", "blob:"]
            .iter()
            .any(|scheme| lower.starts_with(scheme));
        match self {
            Access::Static => Verdict::Block,
            Access::Live(_) if own || is_web(url) => Verdict::Allow,
            Access::Live(_) => Verdict::Block,
        }
    }

    /// `window.open`、`target=_blank`：都不在 Kuai 里开新窗口。
    pub(crate) fn popup(&self, url: &str, user: bool) -> Verdict {
        self.leave(url, user)
    }

    fn leave(&self, url: &str, user: bool) -> Verdict {
        // 静态网页里的相对链接指到它自己那个假地址下，外面打不开
        let nowhere = *self == Access::Static
            && strip_scheme(url, "https").and_then(host_of).as_deref() == Some(STATIC_HOST);
        match user && is_web(url) && !nowhere {
            true => Verdict::External,
            false => Verdict::Block,
        }
    }

    pub(crate) fn scripts(&self) -> bool {
        matches!(self, Access::Live(_))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live() -> Access {
        Access::Live(Origin::of_local("http://127.0.0.1:5123/~ticket").unwrap())
    }

    #[test]
    fn 只认本机地址() {
        for url in [
            "http://127.0.0.1:5123/a?b=c",
            "http://localhost:3000",
            "HTTP://LocalHost:3000/",
        ] {
            assert!(Origin::of_local(url).is_some(), "{url}");
        }
        for url in [
            "https://example.com/",
            "http://example.com:5123/",
            "http://127.0.0.1.example.com/",
            "http://127.0.0.1:5123@example.com/",
            "file:///C:/a.html",
            "javascript:alert(1)",
            "",
        ] {
            assert!(Origin::of_local(url).is_none(), "{url}");
        }
    }

    #[test]
    fn 活的只在自己的来源里跳() {
        let access = live();
        for url in [
            "http://127.0.0.1:5123/",
            "http://127.0.0.1:5123/b/c.html#x",
            "http://127.0.0.1:5123?q=1",
            "about:blank",
        ] {
            assert_eq!(access.navigate(url, false), Verdict::Allow, "{url}");
        }
        // 别的端口、换个写法的本机、外面的网站、冒充的
        for url in [
            "http://127.0.0.1:5124/",
            "http://localhost:5123/",
            "https://127.0.0.1:5123/",
            "https://example.com/",
            "http://127.0.0.1:5123.example.com/",
            "http://127.0.0.1:5123@example.com/",
        ] {
            assert_eq!(access.navigate(url, true), Verdict::External, "{url}");
            assert_eq!(access.navigate(url, false), Verdict::Block, "{url}");
        }
    }

    #[test]
    fn 不是用户点的不打开系统浏览器() {
        for access in [live(), Access::Static] {
            assert_eq!(
                access.navigate("https://example.com/", false),
                Verdict::Block
            );
            assert_eq!(access.popup("https://example.com/", false), Verdict::Block);
            assert_eq!(
                access.popup("https://example.com/", true),
                Verdict::External
            );
        }
    }

    #[test]
    fn 打不开的协议都拦下() {
        for url in [
            "file:///C:/Windows/win.ini",
            "javascript:alert(1)",
            "ms-settings:",
            "vscode://file/x",
            "data:text/html,<b>x</b>",
            "mailto:a@example.com",
        ] {
            assert_eq!(live().navigate(url, true), Verdict::Block, "{url}");
            assert_eq!(live().popup(url, true), Verdict::Block, "{url}");
            assert_eq!(Access::Static.navigate(url, true), Verdict::Block, "{url}");
        }
    }

    #[test]
    fn 静态的只有自己这一页() {
        let access = Access::Static;
        assert_eq!(access.navigate(STATIC_URL, false), Verdict::Allow);
        let anchor = format!("{STATIC_URL}#part");
        assert_eq!(access.navigate(&anchor, true), Verdict::Allow);
        assert_eq!(access.popup(&anchor, true), Verdict::Block);
        // 相对链接（`<a href="other.html">`）
        for user in [true, false] {
            let relative = "https://kuai-static.invalid/other.html";
            assert_eq!(access.navigate(relative, user), Verdict::Block);
            assert_eq!(access.popup(relative, user), Verdict::Block);
        }
        assert_eq!(
            access.navigate("https://example.com/", true),
            Verdict::External
        );
        assert_eq!(access.frame("https://example.com/"), Verdict::Block);
        assert_eq!(access.frame("data:text/html,x"), Verdict::Block);
    }

    #[test]
    fn 拦下的那一页认得出来() {
        for (a, b) in [
            ("http://example.com/a?b=1", "http://example.com/a?b=1"),
            ("http://example.com/a#part", "http://example.com/a"),
            ("http://example.com/", "https://example.com/"),
        ] {
            assert!(same_page(a, b), "{a} {b}");
        }
        for (a, b) in [
            ("http://example.com/a", "http://example.com/b"),
            ("http://example.com/a?b=1", "http://example.com/a?b=2"),
            ("http://example.com/", "http://127.0.0.1:5123/"),
        ] {
            assert!(!same_page(a, b), "{a} {b}");
        }
    }

    #[test]
    fn 活的页面里的框() {
        let access = live();
        for url in [
            "http://127.0.0.1:5123/frame.html",
            "https://example.com/embed",
            "about:srcdoc",
            "data:text/html,x",
            "blob:http://127.0.0.1:5123/1",
        ] {
            assert_eq!(access.frame(url), Verdict::Allow, "{url}");
        }
        assert_eq!(access.frame("file:///C:/x"), Verdict::Block);
        assert_eq!(access.frame("ms-settings:"), Verdict::Block);
    }
}
