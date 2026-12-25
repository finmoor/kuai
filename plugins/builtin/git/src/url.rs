//! 网址：拆开、接上相对的、比是不是同一个来源。只认 http、https，规矩同浏览器（WHATWG URL）。
//!
//! 交给 curl 的是拆开再拼起来的（[`Url`] 的 `Display`）：`\`、账号里再写 `@` 这类两边认得不一样的，令牌会发到
//! 别处去。

use std::fmt;
use std::net::Ipv6Addr;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Url {
    pub secure: bool,
    /// 主机名，小写；IPv6 的带方括号
    pub name: String,
    /// 不是默认的才有
    pub port: Option<u16>,
    /// 以 `/` 开头
    pub path: String,
    /// 带着 `?`；没有是空的
    pub query: String,
    /// 写了账号、密码（内容不留）
    pub user: bool,
}

impl Url {
    /// 完整的网址；别的协议、写得不对的是 None。
    pub fn parse(text: &str) -> Option<Url> {
        let text = trimmed(text);
        let (scheme, rest) = text.split_once(':')?;
        let secure = match scheme.to_ascii_lowercase().as_str() {
            "https" => true,
            "http" => false,
            _ => return None,
        };
        Url::after(secure, &rest.replace('\\', "/"), rest)
    }

    /// 协议后面的：`slashed` 是把 `\` 换成了 `/` 的，查询那一段照 `raw`。
    fn after(secure: bool, slashed: &str, raw: &str) -> Option<Url> {
        let lead = slashed.len() - slashed.trim_start_matches('/').len();
        let (slashed, raw) = (&slashed[lead..], &raw[lead..]);
        let end = slashed.find(['/', '?', '#']).unwrap_or(slashed.len());
        let authority = &slashed[..end];
        let (user, host) = match authority.rsplit_once('@') {
            Some((user, host)) => (!user.is_empty() && user != ":", host),
            None => (false, authority),
        };
        let (name, port) = match host.strip_prefix('[') {
            Some(rest) => {
                let (v6, port) = rest.split_once(']')?;
                let v6: Ipv6Addr = v6.parse().ok()?;
                let port = match port {
                    "" => "",
                    port => port.strip_prefix(':')?,
                };
                (format!("[{v6}]"), port)
            }
            None => {
                let (name, port) = host.split_once(':').unwrap_or((host, ""));
                let fits = |c: char| c.is_alphanumeric() || "-._~".contains(c);
                if name.is_empty() || !name.chars().all(fits) {
                    return None;
                }
                (name.to_lowercase(), port)
            }
        };
        let port = match port {
            "" => None,
            port if port.bytes().all(|b| b.is_ascii_digit()) => Some(port.parse::<u16>().ok()?),
            _ => return None,
        };
        let usual = if secure { 443 } else { 80 };
        let mut url = Url {
            secure,
            name,
            port: port.filter(|port| *port != usual),
            path: "/".into(),
            query: String::new(),
            user,
        };
        url.go(&raw[end..]);
        Some(url)
    }

    /// 换成 `tail` 说的路径和查询：`/a?b#c`、`?b`、`a/b`（接在现在这一层）。
    fn go(&mut self, tail: &str) {
        let tail = tail.split('#').next().unwrap_or_default();
        let (path, query) = match tail.split_once('?') {
            Some((path, query)) => (path, Some(query)),
            None => (tail, None),
        };
        if path.is_empty() && query.is_none() {
            return;
        }
        self.query = query.map_or(String::new(), |query| format!("?{}", kept(query, "\"#<>'")));
        if path.is_empty() {
            return;
        }
        let path = path.replace('\\', "/");
        let full = match path.starts_with('/') {
            true => path,
            false => {
                let at = self.path.rfind('/').unwrap_or(0);
                format!("{}/{path}", &self.path[..at])
            }
        };
        let mut parts: Vec<&str> = Vec::new();
        let all: Vec<&str> = full[1..].split('/').collect();
        for (at, part) in all.iter().enumerate() {
            let dots = part.replace("%2e", ".").replace("%2E", ".");
            match dots.as_str() {
                "." | ".." => {
                    if dots == ".." {
                        parts.pop();
                    }
                    if at + 1 == all.len() {
                        parts.push("");
                    }
                }
                _ => parts.push(part),
            }
        }
        self.path = format!("/{}", kept(&parts.join("/"), "\"#<>?^`{}"));
    }

    /// 照这一页看 `to`（跳转的 `Location`、页面里的链接）是哪；不是 http、https 的是 None。
    pub fn join(&self, to: &str) -> Option<Url> {
        let to = trimmed(to);
        let named = |scheme: &str| {
            scheme.starts_with(|c: char| c.is_ascii_alphabetic())
                && (scheme.chars()).all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
        };
        if to.split_once(':').is_some_and(|(scheme, _)| named(scheme)) {
            return Url::parse(&to);
        }
        let slashed = to.replace('\\', "/");
        if slashed.starts_with("//") {
            return Url::after(self.secure, &slashed, &to);
        }
        let mut url = Url {
            user: false,
            ..self.clone()
        };
        url.go(&to);
        Some(url)
    }

    /// 主机名，不是默认的端口带着。
    pub fn host(&self) -> String {
        match self.port {
            Some(port) => format!("{}:{port}", self.name),
            None => self.name.clone(),
        }
    }

    /// `https://主机:端口`，末尾没有 `/`。
    pub fn origin(&self) -> String {
        let scheme = if self.secure { "https" } else { "http" };
        format!("{scheme}://{}", self.host())
    }

    /// 同一处，搬到 `to` 那个来源去。
    pub fn moved(&self, to: &Url) -> Url {
        Url {
            path: self.path.clone(),
            query: self.query.clone(),
            ..to.clone()
        }
    }

    /// 换成 https。
    pub fn secured(self) -> Url {
        Url {
            secure: true,
            port: self.port.filter(|port| *port != 443),
            ..self
        }
    }

    /// 只要协议和主机：路径是空的，后面接别的（[`Url::under`]）。
    pub fn root(&self) -> Url {
        Url {
            path: String::new(),
            query: String::new(),
            user: false,
            ..self.clone()
        }
    }

    /// 去掉查询和末尾的 `/`：当成目录，后面好接别的（[`Url::under`]）。
    pub fn cut(&mut self) {
        self.query.clear();
        self.path.truncate(self.path.trim_end_matches('/').len());
    }

    /// 接在它的路径后面（先 [`Url::cut`]）：`more` 以 `/` 开头，已经写好 `%XX`。
    pub fn under(&self, more: &str) -> Url {
        Url {
            path: format!("{}{more}", self.path),
            ..self.clone()
        }
    }

    /// 就是这台机器自己：不用防人偷听。
    pub fn local(&self) -> bool {
        let four = || {
            let parts: Vec<&str> = self.name.split('.').collect();
            let digits = |part: &&str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
            parts.len() == 4 && parts[0] == "127" && parts.iter().all(digits)
        };
        self.name == "localhost" || self.name == "[::1]" || four()
    }
}

/// 不带写着的账号、密码。
impl fmt::Display for Url {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}{}", self.origin(), self.path, self.query)
    }
}

/// 两头的空白、控制字符不要，中间的换行、制表符也不要。
fn trimmed(text: &str) -> String {
    (text.trim_matches(|c: char| c <= ' ')).replace(['\t', '\n', '\r'], "")
}

/// 空白、控制字符、不是 ASCII 的、`odd` 里的写成 `%XX`，已经写好的 `%XX` 照原样。
fn kept(text: &str, odd: &str) -> String {
    escape(text, |c| c.is_ascii_graphic() && !odd.contains(c))
}

/// 网址里的一段（JavaScript 的 `encodeURIComponent`）：`/` 也写成 `%2F`。
pub fn component(text: &str) -> String {
    escape(text, |c| {
        c.is_ascii_alphanumeric() || "-_.!~*'()".contains(c)
    })
}

/// 整个路径（JavaScript 的 `encodeURI`），已经写好的 `%XX` 照原样。
pub fn uri(text: &str) -> String {
    let plain = |part: &str| {
        escape(part, |c| {
            c.is_ascii_alphanumeric() || "-_.!~*'();,/?:@&=+$#".contains(c)
        })
    };
    let mut parts = text.split('%');
    let mut out = plain(parts.next().unwrap_or_default());
    for part in parts {
        let hex = part.as_bytes().get(..2);
        let hex = hex.is_some_and(|two| two.iter().all(u8::is_ascii_hexdigit));
        out.push_str(if hex { "%" } else { "%25" });
        out.push_str(&plain(part));
    }
    out
}

fn escape(text: &str, plain: impl Fn(char) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if plain(c) {
            out.push(c);
            continue;
        }
        for byte in c.encode_utf8(&mut [0; 4]).bytes() {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 拆开再拼起来() {
        let shown = |text: &str| Url::parse(text).map(|url| url.to_string());
        for (text, wanted) in [
            ("https://git.example.com", "https://git.example.com/"),
            (
                " HTTPS://Git.Example.com:443/a/ \n",
                "https://git.example.com/a/",
            ),
            (
                "http://git.example.com:80?x=1",
                "http://git.example.com/?x=1",
            ),
            (
                "http://git.example.com:8080/a?b#c",
                "http://git.example.com:8080/a?b",
            ),
            (
                "https://git.example.com/a/./b/../c/..",
                "https://git.example.com/a/",
            ),
            (
                "https://git.example.com/a/%2e%2E/b",
                "https://git.example.com/b",
            ),
            (
                "https://git.example.com/组/a b",
                "https://git.example.com/%E7%BB%84/a%20b",
            ),
            ("https:\\\\git.example.com\\a", "https://git.example.com/a"),
            ("http://[0:0:0::1]:8080/a", "http://[::1]:8080/a"),
            // 两边认得不一样的：浏览器看到的主机是 evil.example.com
            (
                "https://evil.example.com\\@git.example.com/a",
                "https://evil.example.com/@git.example.com/a",
            ),
            (
                "https://me@git.example.com:pw@evil.example.com/a",
                "https://evil.example.com/a",
            ),
        ] {
            assert_eq!(shown(text).as_deref(), Some(wanted), "{text}");
        }
        for text in [
            "git.example.com",
            "ftp://git.example.com",
            "https://",
            "https://a b/",
            "https://a:b/",
            "https://a:99999/",
            "https://a%2eb/",
            "https://[::1/",
            "https://[zz]/",
        ] {
            assert_eq!(shown(text), None, "{text}");
        }
        assert!(Url::parse("https://me:pw@git.example.com").unwrap().user);
        assert!(!Url::parse("https://@git.example.com").unwrap().user);
    }

    #[test]
    fn 整个路径转义_写好的照原样() {
        assert_eq!(uri("a b/我%20%2541%zz%"), "a%20b/%E6%88%91%20%2541%25zz%25");
        assert_eq!(uri("~dev/a+b@c"), "~dev/a+b@c");
    }

    #[test]
    fn 接上相对的() {
        let at = Url::parse("https://git.example.com:8443/a/b?c").unwrap();
        for (to, wanted) in [
            ("/x/y", "https://git.example.com:8443/x/y"),
            ("d?e", "https://git.example.com:8443/a/d?e"),
            ("../d", "https://git.example.com:8443/d"),
            ("?z", "https://git.example.com:8443/a/b?z"),
            ("#z", "https://git.example.com:8443/a/b?c"),
            ("//other.example.com/x", "https://other.example.com/x"),
            ("\\\\other.example.com/x", "https://other.example.com/x"),
            ("http://git.example.com/x", "http://git.example.com/x"),
        ] {
            assert_eq!(at.join(to).unwrap().to_string(), wanted, "{to}");
        }
        assert_eq!(at.join("mailto:a@example.com"), None);
        assert_eq!(at.origin(), "https://git.example.com:8443");
        assert_eq!(at.host(), "git.example.com:8443");
    }

    #[test]
    fn 这台机器自己() {
        let local = |text: &str| Url::parse(text).unwrap().local();
        for text in [
            "http://127.0.0.1:80",
            "http://127.8.0.9/a",
            "http://localhost",
            "http://[::1]:3000",
        ] {
            assert!(local(text), "{text}");
        }
        for text in [
            "http://127.example.com",
            "http://127.0.0.1.example.com",
            "http://localhost.example.com",
            "http://10.0.0.1",
        ] {
            assert!(!local(text), "{text}");
        }
    }
}
