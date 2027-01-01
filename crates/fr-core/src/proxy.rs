//! 主机的代理（[`crate::store::Store::proxy`]）：这台主机上的 Kuai 和它启动的程序经它访问网络。只认 HTTP
//! 代理（`http://主机:端口`）。SSH 不经过它：系统的 ssh 不认这几个变量。
//!
//! - 环境变量（[`apply`]）：`HTTP_PROXY`、`HTTPS_PROXY` 设成它，Linux 上小写的也设（curl、git 只认小写
//!   的 `http_proxy`，原有的小写值不换掉会盖过新值）；`NO_PROXY` 在原有的值上补本机地址（[`LOCAL`]）。
//! - kuaid、桌面端自己的环境里没有它：读到、改了设置时用 [`follow`] 记下，自己发的请求照 [`followed`]，起的
//!   git、curl、插件、MCP 服务带上 [`overlay`]。加新的联网的地方也从这两处取，不然就漏了。桌面端的在
//!   `fr_ui::http`。
//! - 就绪：代理的端口连得上（kuaid 的 `proxy` 模块）。只说明代理在听，节点是否可用由程序自己报错。
//! - 等代理（[`Wait`]）：设了代理、还没就绪时，带命令的新建会话、对话会话、定时任务先等它，就绪后才
//!   启动；界面上写「等待代理就绪」。

use std::sync::RwLock;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::i18n::tr;

/// 不经代理的地址：本机的服务（OpenCode 的界面连它自己的服务、本机的网页服务）。
pub const LOCAL: [&str; 3] = ["localhost", "127.0.0.1", "::1"];

/// 设代理时换掉的变量（不分大小写）。
const NAMES: [&str; 3] = ["HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY"];

/// 一个代理。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Proxy {
    /// 规整后的写法：`http://[用户名:密码@]主机:端口`
    pub url: String,
    /// 主机（IPv6 不带方括号）
    pub host: String,
    pub port: u16,
}

impl Proxy {
    /// 用户填的地址：`http://主机:端口`。`http://` 可以省掉，末尾多一个 `/` 不要紧；主机是名称、IPv4
    /// 或方括号里的 IPv6；可以带用户名和密码。别的写法（`socks5://`、`https://`、没有端口、带路径）
    /// 报错。
    pub fn parse(text: &str) -> Result<Proxy> {
        let bad = || anyhow::anyhow!("{}", tr("代理地址须为 http://主机:端口"));
        let text = text.trim();
        let rest = match text.split_once("://") {
            Some((scheme, rest)) if scheme.eq_ignore_ascii_case("http") => rest,
            Some(_) => return Err(bad()),
            None => text,
        };
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        if rest.is_empty() || rest.contains(['/', '?', '#', ' ', '\t']) {
            return Err(bad());
        }
        let (user, hostport) = match rest.rsplit_once('@') {
            Some(("", _)) => return Err(bad()),
            Some((user, hostport)) => (Some(user), hostport),
            None => (None, rest),
        };
        let (host, port) = match hostport.strip_prefix('[') {
            Some(after) => {
                let (host, after) = after.split_once(']').ok_or_else(bad)?;
                let port = after.strip_prefix(':').ok_or_else(bad)?;
                host.parse::<std::net::Ipv6Addr>().map_err(|_| bad())?;
                (host, port)
            }
            None => {
                let (host, port) = hostport.rsplit_once(':').ok_or_else(bad)?;
                let name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
                if host.is_empty() || !host.chars().all(name) {
                    return Err(bad());
                }
                (host, port)
            }
        };
        let port: u16 = port.parse().ok().filter(|port| *port > 0).ok_or_else(bad)?;
        let proxy = Proxy {
            url: String::new(),
            host: host.to_string(),
            port,
        };
        let url = match user {
            Some(user) => format!("http://{user}@{}", proxy.addr()),
            None => format!("http://{}", proxy.addr()),
        };
        Ok(Proxy { url, ..proxy })
    }

    /// 给人看、往外报的写法：密码换成 `***`（[`shown`]）。
    pub fn shown(&self) -> String {
        shown(&self.url)
    }

    /// `主机:端口`（IPv6 加方括号）：连代理用，也是界面上写的（不带 `http://`、用户名和密码）。
    pub fn addr(&self) -> String {
        match self.host.contains(':') {
            true => format!("[{}]:{}", self.host, self.port),
            false => format!("{}:{}", self.host, self.port),
        }
    }
}

/// 代理地址的密码换成 `***`：`http://用户:***@主机:端口`。命令行、`daemon.status` 报出去的都是这样，
/// 不带密码的原样。
pub fn shown(url: &str) -> String {
    let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
    let Some((user, hostport)) = rest.rsplit_once('@') else {
        return url.to_string();
    };
    let Some((name, _)) = user.split_once(':') else {
        return url.to_string();
    };
    match scheme.is_empty() {
        true => format!("{name}:***@{hostport}"),
        false => format!("{scheme}://{name}:***@{hostport}"),
    }
}

/// 要设的环境变量。`existing` 是原有的 `NO_PROXY`（几份都给），补上 [`LOCAL`] 里没有的；`lower`：
/// 小写的名字也设（Linux；Windows 的变量名不分大小写）。
pub fn vars(proxy: &Proxy, existing: &[&str], lower: bool) -> Vec<(String, String)> {
    let mut hosts: Vec<&str> = Vec::new();
    let listed = existing.iter().flat_map(|value| value.split(','));
    for host in listed.map(str::trim).chain(LOCAL) {
        if !host.is_empty() && !hosts.iter().any(|had| had.eq_ignore_ascii_case(host)) {
            hosts.push(host);
        }
    }
    let no_proxy = hosts.join(",");
    let mut out = Vec::new();
    for (name, value) in [
        ("HTTP_PROXY", proxy.url.as_str()),
        ("HTTPS_PROXY", proxy.url.as_str()),
        ("NO_PROXY", no_proxy.as_str()),
    ] {
        out.push((name.to_string(), value.to_string()));
        if lower {
            out.push((name.to_ascii_lowercase(), value.to_string()));
        }
    }
    out
}

/// 把代理设进环境变量列表 `env`：原有的这几个（不分大小写）去掉，换成 [`vars`] 的。
pub fn apply(env: &mut Vec<(String, String)>, proxy: &Proxy, windows: bool) {
    let existing: Vec<String> = env
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case("NO_PROXY"))
        .map(|(_, value)| value.clone())
        .collect();
    let existing: Vec<&str> = existing.iter().map(String::as_str).collect();
    let set = vars(proxy, &existing, !windows);
    env.retain(|(key, _)| !is_var(key));
    env.extend(set);
}

/// 这个进程经哪个代理，见 [`follow`]
static FOLLOWED: RwLock<Option<Proxy>> = RwLock::new(None);

/// 换掉这个进程用的代理；`None` 是不设，照进程原有的环境。
pub fn follow(proxy: Option<&Proxy>) {
    *FOLLOWED.write().unwrap_or_else(|e| e.into_inner()) = proxy.cloned();
}

/// [`follow`] 记下的那个。
pub fn followed() -> Option<Proxy> {
    (FOLLOWED.read().unwrap_or_else(|e| e.into_inner())).clone()
}

/// 起程序时盖在这个进程的环境上的变量：`own` 加上代理的（[`followed`]，没有就是 `own`）。`own` 里写了代理的照它
/// 自己的；`NO_PROXY` 接在 `own` 的、这个进程的后面。
pub fn overlay(own: Vec<(String, String)>) -> Vec<(String, String)> {
    overlaid(followed().as_ref(), own, environment(), cfg!(windows))
}

/// 这个进程的环境里写了代理。
pub fn inherited() -> bool {
    environment().any(|(key, _)| names_proxy(&key))
}

fn environment() -> impl Iterator<Item = (String, String)> {
    std::env::vars_os()
        .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
}

fn overlaid(
    proxy: Option<&Proxy>,
    mut own: Vec<(String, String)>,
    here: impl Iterator<Item = (String, String)>,
    windows: bool,
) -> Vec<(String, String)> {
    let Some(proxy) = proxy.filter(|_| !own.iter().any(|(key, _)| names_proxy(key))) else {
        return own;
    };
    // `apply` 把几份 `NO_PROXY` 接成一份
    own.extend(here.filter(|(key, _)| key.eq_ignore_ascii_case("NO_PROXY")));
    apply(&mut own, proxy, windows);
    own
}

/// 变量 `key` 说的是用哪个代理。
fn names_proxy(key: &str) -> bool {
    is_var(key) && !key.eq_ignore_ascii_case("NO_PROXY")
}

/// 设代理时会换掉的变量。
pub fn is_var(key: &str) -> bool {
    NAMES.iter().any(|name| key.eq_ignore_ascii_case(name))
}

/// 一次在等代理（终端里要输入的命令、对话会话的程序、定时任务的一次运行）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wait {
    /// 代理的 `主机:端口`（[`Proxy::addr`]）
    pub proxy: String,
    /// 从什么时候开始等（1970 年以来的毫秒）
    pub since: u64,
    /// 就绪后运行什么：预设的名称，没有时是程序名
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub run: String,
}

/// 常驻进程页上的代理状态（`daemon.status` 的 `proxy`；没设代理时没有）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// 看的是哪个（[`Proxy::shown`]，密码换成了 `***`；旧版 kuaid 给的是 [`Proxy::url`]）：刚改了设置时，
    /// 界面认得出问到的还是改之前的
    #[serde(default)]
    pub url: String,
    /// 代理的端口连得上
    pub ready: bool,
    /// 在等它的有几个（会话、定时任务的运行）
    #[serde(default)]
    pub waiting: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 往外报的地址不带密码() {
        assert_eq!(
            shown("http://u:secret@proxy.lan:8080"),
            "http://u:***@proxy.lan:8080"
        );
        assert_eq!(shown("http://u:a@b@[::1]:8080"), "http://u:***@[::1]:8080");
        assert_eq!(shown("http://u@proxy.lan:8080"), "http://u@proxy.lan:8080");
        assert_eq!(shown("http://127.0.0.1:7890"), "http://127.0.0.1:7890");
        let proxy = Proxy::parse("u:p@127.0.0.1:7890").unwrap();
        assert_eq!(proxy.shown(), "http://u:***@127.0.0.1:7890");
    }

    #[test]
    fn 地址_省掉_http_末尾斜杠_ipv6_带密码() {
        let parsed = |text: &str| {
            Proxy::parse(text).map(|proxy| {
                let addr = proxy.addr();
                (proxy.url, addr)
            })
        };
        let ok = |url: &str, addr: &str| Ok::<_, String>((url.to_string(), addr.to_string()));
        let plain = |text| parsed(text).map_err(|err| format!("{err}"));
        assert_eq!(
            plain("http://127.0.0.1:7890"),
            ok("http://127.0.0.1:7890", "127.0.0.1:7890")
        );
        assert_eq!(
            plain("  HTTP://proxy.lan:8080/ "),
            ok("http://proxy.lan:8080", "proxy.lan:8080")
        );
        assert_eq!(
            plain("127.0.0.1:7890"),
            ok("http://127.0.0.1:7890", "127.0.0.1:7890")
        );
        assert_eq!(
            plain("http://[::1]:7890"),
            ok("http://[::1]:7890", "[::1]:7890")
        );
        assert_eq!(
            plain("http://u:p@10.0.0.2:3128"),
            ok("http://u:p@10.0.0.2:3128", "10.0.0.2:3128")
        );
        for bad in [
            "",
            "socks5://127.0.0.1:7891",
            "https://127.0.0.1:7890",
            "http://127.0.0.1",
            "http://127.0.0.1:0",
            "http://127.0.0.1:70000",
            "http://127.0.0.1:7890/path",
            "http://:7890",
            "http://@127.0.0.1:7890",
            "http://[::1:7890",
            "http://bad host:1",
        ] {
            assert!(Proxy::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn 环境变量_换掉原有的_no_proxy_补本机地址() {
        let proxy = Proxy::parse("http://127.0.0.1:7890").unwrap();
        let mut env = vec![
            ("PATH".to_string(), "/bin".to_string()),
            ("https_proxy".to_string(), "http://old:1".to_string()),
            ("NO_PROXY".to_string(), "corp.lan, localhost".to_string()),
            ("no_proxy".to_string(), "10.0.0.1".to_string()),
        ];
        apply(&mut env, &proxy, false);
        let get = |name: &str| {
            let found: Vec<&str> = env
                .iter()
                .filter(|(key, _)| key == name)
                .map(|(_, value)| value.as_str())
                .collect();
            found
        };
        assert_eq!(get("PATH"), ["/bin"]);
        for name in ["HTTP_PROXY", "http_proxy", "HTTPS_PROXY", "https_proxy"] {
            assert_eq!(get(name), ["http://127.0.0.1:7890"], "{name}");
        }
        let no_proxy = "corp.lan,localhost,10.0.0.1,127.0.0.1,::1";
        assert_eq!(get("NO_PROXY"), [no_proxy]);
        assert_eq!(get("no_proxy"), [no_proxy]);

        // Windows：名字不分大小写，只设一份
        let mut env = vec![("Http_Proxy".to_string(), "x".to_string())];
        apply(&mut env, &proxy, true);
        let names: Vec<&str> = env.iter().map(|(key, _)| key.as_str()).collect();
        assert_eq!(names, ["HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY"]);
        assert_eq!(env[2].1, "localhost,127.0.0.1,::1");
    }

    #[test]
    fn 盖在自己环境上的_自己写了代理的不动_不经代理的接在一起() {
        let proxy = Proxy::parse("http://127.0.0.1:7890").unwrap();
        let pair = |(key, value): (&str, &str)| (key.to_string(), value.to_string());
        let here = || [("PATH", "/bin"), ("No_Proxy", "corp.lan")].map(pair);
        let over = |proxy: Option<&Proxy>, own: &[(&str, &str)], windows| {
            let own = own.iter().copied().map(pair).collect();
            overlaid(proxy, own, here().into_iter(), windows)
        };
        let local = "localhost,127.0.0.1,::1";
        let made = over(Some(&proxy), &[("TOKEN", "x"), ("NO_PROXY", "db")], true);
        let no_proxy = format!("db,corp.lan,{local}");
        let wanted = [
            ("TOKEN", "x"),
            ("HTTP_PROXY", "http://127.0.0.1:7890"),
            ("HTTPS_PROXY", "http://127.0.0.1:7890"),
            ("NO_PROXY", no_proxy.as_str()),
        ];
        assert_eq!(made, wanted.map(pair));
        // 大小写两种都认的系统上两种都设
        assert_eq!(over(Some(&proxy), &[], false).len(), 6);
        // 自己写了代理的、没设代理的原样
        for (proxy, own) in [
            (Some(&proxy), ("https_proxy", "http://other:1")),
            (None, ("NO_PROXY", "db")),
        ] {
            assert_eq!(over(proxy, &[own], false), [pair(own)]);
        }
    }

    #[test]
    fn 状态里存规整的地址和_opencode_的选项_没设不写() {
        use crate::store::{Op, Store};
        let mut store = Store::default();
        let mut apply = |json: &str| {
            let op: Op = serde_json::from_str(json).unwrap();
            store.apply(&[op], false).map(|_| ())
        };
        apply(r#"{"op":"set_proxy","proxy":"127.0.0.1:7890/"}"#).unwrap();
        apply(r#"{"op":"set_opencode_standalone","on":true}"#).unwrap();
        assert!(apply(r#"{"op":"set_proxy","proxy":"socks5://h:1"}"#).is_err());
        assert_eq!(store.proxy, "http://127.0.0.1:7890");
        assert!(store.opencode_standalone);
        assert_eq!(
            serde_json::to_value(&store).unwrap()["opencode_standalone"],
            true
        );

        let mut apply = |json: &str| {
            let op: Op = serde_json::from_str(json).unwrap();
            store.apply(&[op], false).unwrap();
        };
        apply(r#"{"op":"set_opencode_standalone","on":false}"#);
        apply(r#"{"op":"set_proxy","proxy":""}"#);
        let saved = serde_json::to_value(&store).unwrap();
        assert!(saved.get("proxy").is_none() && saved.get("opencode_standalone").is_none());
    }
}
