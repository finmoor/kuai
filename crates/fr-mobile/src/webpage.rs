//! 插件的网页（[`fr_core::plugins::WebPage`]）转到手机上时改的几个头，和网关（kuaid 的 `web/views.rs`）给浏览器的
//! 一样：
//!
//! - 请求的 `Host`、`Origin` 写成插件自己的：手机上监听的端口不同、框里的页面来源是空的，插件照例核对这两样，
//!   不改会被挡在外面。
//! - 回答允许跨来源读：框里的页面不算哪个网站的，不写的话它连自己的脚本模块、`fetch` 都读不到。地址开头那段随机的
//!   字别的网页猜不到。
//! - 一条连接只转一个请求（两头都写 `Connection: close`），头改完以后原样转。

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};

/// 头最长这么多
const HEAD_LIMIT: usize = 64 << 10;

/// 不转给插件的请求头：各自另写，或者说的是手机上的这一段
const DROP_IN: &[&str] = &[
    "connection",
    "cookie",
    "host",
    "keep-alive",
    "origin",
    "proxy-connection",
    "referer",
    "sec-fetch-dest",
    "sec-fetch-mode",
    "sec-fetch-site",
    "sec-fetch-storage-access",
    "sec-fetch-user",
];
/// 不转回去的：管整个网站的、不让放进框里的，和另写的
const DROP_OUT: &[&str] = &[
    "access-control-allow-credentials",
    "access-control-allow-origin",
    "access-control-expose-headers",
    "cache-control",
    "clear-site-data",
    "connection",
    "cross-origin-embedder-policy",
    "cross-origin-opener-policy",
    "cross-origin-resource-policy",
    "keep-alive",
    "location",
    "set-cookie",
    "strict-transport-security",
    "x-frame-options",
];

/// 请求、回答的头：第一行，和各个「名字: 值」。
struct Head {
    first: String,
    lines: Vec<(String, String)>,
}

impl Head {
    fn parse(raw: &[u8]) -> Option<Head> {
        let text = String::from_utf8_lossy(raw);
        let mut lines = text.split("\r\n").take_while(|line| !line.is_empty());
        let first = lines.next()?.to_string();
        let lines = lines
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.trim().to_string(), value.trim().to_string()))
            .collect();
        Some(Head { first, lines })
    }

    fn get(&self, name: &str) -> Option<&str> {
        (self.lines.iter())
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// 去掉 `drop` 里的，后面接上 `more`。
    fn write(&self, drop: &[&str], more: &[(&str, String)]) -> Vec<u8> {
        let mut out = format!("{}\r\n", self.first);
        let kept = (self.lines.iter())
            .filter(|(name, _)| !drop.contains(&name.to_ascii_lowercase().as_str()))
            .map(|(name, value)| (name.as_str(), value));
        for (name, value) in kept.chain(more.iter().map(|(name, value)| (*name, value))) {
            out.push_str(&format!("{name}: {value}\r\n"));
        }
        out.push_str("\r\n");
        out.into_bytes()
    }
}

/// 请求怎么办。
enum Ask {
    /// 改好的头
    Pass(Vec<u8>),
    /// 自己回：带着自己的头、JSON 发请求以前先来问的一声
    Reply(Vec<u8>),
}

fn ask(raw: &[u8], own: u16) -> Option<Ask> {
    let head = Head::parse(raw)?;
    if head.first.starts_with("OPTIONS ") && head.get("access-control-request-method").is_some() {
        let names = head
            .get("access-control-request-headers")
            .unwrap_or_default();
        return Some(Ask::Reply(
            format!(
                "HTTP/1.1 204 No Content\r\n\
                 Access-Control-Allow-Origin: *\r\n\
                 Access-Control-Allow-Methods: GET, HEAD, POST, PUT, PATCH, DELETE\r\n\
                 Access-Control-Allow-Headers: {names}\r\n\
                 Access-Control-Max-Age: 600\r\n\
                 Connection: close\r\n\r\n"
            )
            .into_bytes(),
        ));
    }
    let socket = (head.get("upgrade")).is_some_and(|what| what.eq_ignore_ascii_case("websocket"));
    let mut more = vec![("Host", format!("127.0.0.1:{own}"))];
    if head.get("origin").is_some() {
        more.push(("Origin", format!("http://127.0.0.1:{own}")));
    }
    let keep = if socket { "Upgrade" } else { "close" };
    more.push(("Connection", keep.to_string()));
    Some(Ask::Pass(head.write(DROP_IN, &more)))
}

/// 改好的回答的头；换成 WebSocket 的原样。
fn answer(raw: &[u8], own: u16) -> Option<Vec<u8>> {
    let head = Head::parse(raw)?;
    if status(&head) == Some(101) {
        return Some(raw.to_vec());
    }
    let mut more = vec![
        (
            "Content-Security-Policy",
            "sandbox allow-scripts allow-forms".to_string(),
        ),
        ("Cache-Control", "no-store".to_string()),
        ("Access-Control-Allow-Origin", "*".to_string()),
        ("Access-Control-Expose-Headers", "*".to_string()),
        ("Connection", "close".to_string()),
    ];
    if let Some(to) = head.get("location").and_then(|to| moved(to, own)) {
        more.push(("Location", to.to_string()));
    }
    Some(head.write(DROP_OUT, &more))
}

fn status(head: &Head) -> Option<u16> {
    head.first.split(' ').nth(1)?.parse().ok()
}

/// 跳转只在它自己里面：写着端口的去掉那一段，去别处的不转。
fn moved(to: &str, own: u16) -> Option<&str> {
    let inside = [
        format!("http://127.0.0.1:{own}"),
        format!("http://localhost:{own}"),
    ]
    .iter()
    .find_map(|base| to.strip_prefix(base.as_str()));
    let first = to.split(['/', '?', '#']).next().unwrap_or_default();
    match inside {
        Some(tail) => tail.starts_with('/').then_some(tail),
        None => (!to.starts_with("//") && !to.contains('\\') && !first.contains(':')).then_some(to),
    }
}

/// 读到头结束：头（连着空行）、多读到的。没读完就断了、太长的是 None。
async fn read_head(from: &mut (impl AsyncRead + Unpin)) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut got = Vec::new();
    let mut buf = [0u8; 8 << 10];
    loop {
        let n = from.read(&mut buf).await.ok().filter(|&n| n > 0)?;
        // 空行可能跨着两次读到的
        let since = got.len().saturating_sub(3);
        got.extend_from_slice(&buf[..n]);
        if let Some(at) = got[since..].windows(4).position(|four| four == b"\r\n\r\n") {
            let rest = got.split_off(since + at + 4);
            return Some((got, rest));
        }
        if got.len() > HEAD_LIMIT {
            return None;
        }
    }
}

/// 在手机上来的连接 `page` 和到插件的 `stream` 之间转一个请求；`own` 是插件的端口。`stream` 等看了请求才开。
pub(crate) async fn relay<S, F>(
    page: impl AsyncRead + AsyncWrite + Unpin,
    own: u16,
    open: F,
) -> anyhow::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
    F: Future<Output = anyhow::Result<S>>,
{
    let (mut from_page, mut to_page) = tokio::io::split(page);
    let Some((raw, rest)) = read_head(&mut from_page).await else {
        return Ok(());
    };
    let head = match ask(&raw, own) {
        Some(Ask::Pass(head)) => head,
        Some(Ask::Reply(said)) => {
            to_page.write_all(&said).await?;
            return Ok(to_page.shutdown().await?);
        }
        None => return Ok(()),
    };
    let (mut from_plugin, mut to_plugin) = tokio::io::split(open.await?);
    to_plugin.write_all(&head).await?;
    to_plugin.write_all(&rest).await?;
    let up = async { tokio::io::copy(&mut from_page, &mut to_plugin).await };
    let down = async {
        let mut early = Vec::new();
        loop {
            let (raw, rest) = match early.windows(4).position(|four| four == b"\r\n\r\n") {
                Some(at) => {
                    let rest = early.split_off(at + 4);
                    (std::mem::take(&mut early), rest)
                }
                None => match read_head(&mut from_plugin).await {
                    Some((mut head, rest)) => {
                        head.splice(0..0, std::mem::take(&mut early));
                        (head, rest)
                    }
                    None => return Ok(0),
                },
            };
            // 「接着发」这类中间的回答不转
            let code = Head::parse(&raw).as_ref().and_then(status);
            if code.is_some_and(|code| (100..200).contains(&code) && code != 101) {
                early = rest;
                continue;
            }
            let Some(head) = answer(&raw, own) else {
                return Ok(0);
            };
            to_page.write_all(&head).await?;
            to_page.write_all(&rest).await?;
            to_page.flush().await?;
            let sent = tokio::io::copy(&mut from_plugin, &mut to_page).await?;
            to_page.shutdown().await?;
            return Ok(sent);
        }
    };
    tokio::select! {
        done = up => done.map(drop),
        done = down => done.map(drop),
    }?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 页面发 `sent`，插件收到的、页面收到的；插件回 `said`。
    fn once(sent: &str, said: &str) -> (String, String) {
        crate::ssh::runtime().block_on(async {
            let (mut page, near) = tokio::io::duplex(64 << 10);
            let (plugin, far) = tokio::io::duplex(64 << 10);
            let (sent, said) = (sent.as_bytes().to_vec(), said.as_bytes().to_vec());
            let work = tokio::spawn(relay(near, 7001, async move { Ok(far) }));
            page.write_all(&sent).await.unwrap();
            let (mut from, mut to) = tokio::io::split(plugin);
            let got = tokio::spawn(async move {
                let got = read_head(&mut from).await;
                let _ = to.write_all(&said).await;
                let _ = to.shutdown().await;
                got.map(|(head, rest)| [head, rest].concat())
                    .unwrap_or_default()
            });
            let mut back = Vec::new();
            page.read_to_end(&mut back).await.unwrap();
            work.await.unwrap().unwrap();
            // 自己回的不去找插件：读的那头等到放下
            let got = tokio::time::timeout(std::time::Duration::from_secs(5), got).await;
            let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
            (text(got.unwrap().unwrap()), text(back))
        })
    }

    #[test]
    fn 请求写成插件自己的() {
        let (got, back) = once(
            "GET /3f9c/page.js HTTP/1.1\r\nHost: 127.0.0.1:41234\r\nConnection: keep-alive\r\n\
             Origin: null\r\nSec-Fetch-Site: cross-site\r\nCookie: a=1\r\nAccept: */*\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Type: text/javascript\r\nSet-Cookie: b=2\r\n\
             X-Frame-Options: DENY\r\nContent-Length: 2\r\n\r\nok",
        );
        assert_eq!(
            got,
            "GET /3f9c/page.js HTTP/1.1\r\nAccept: */*\r\nHost: 127.0.0.1:7001\r\n\
             Origin: http://127.0.0.1:7001\r\nConnection: close\r\n\r\n"
        );
        assert_eq!(
            back,
            "HTTP/1.1 200 OK\r\nContent-Type: text/javascript\r\nContent-Length: 2\r\n\
             Content-Security-Policy: sandbox allow-scripts allow-forms\r\nCache-Control: no-store\r\n\
             Access-Control-Allow-Origin: *\r\nAccess-Control-Expose-Headers: *\r\n\
             Connection: close\r\n\r\nok"
        );
    }

    #[test]
    fn 换成套接字的原样转() {
        let up = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\nhi";
        let (got, back) = once(
            "GET /3f9c/ws HTTP/1.1\r\nHost: a\r\nOrigin: null\r\nConnection: Upgrade\r\n\
             Upgrade: WebSocket\r\nSec-WebSocket-Key: k\r\n\r\n",
            up,
        );
        assert!(got.contains("Upgrade: WebSocket\r\nSec-WebSocket-Key: k\r\n"));
        assert!(got.ends_with("Connection: Upgrade\r\n\r\n"), "{got}");
        assert_eq!(back, up);
    }

    #[test]
    fn 先来问的自己回() {
        let (got, back) = once(
            "OPTIONS /3f9c/save HTTP/1.1\r\nOrigin: null\r\nAccess-Control-Request-Method: POST\r\n\
             Access-Control-Request-Headers: content-type\r\n\r\n",
            "",
        );
        assert_eq!(got, "");
        assert!(back.starts_with("HTTP/1.1 204 "));
        assert!(back.contains("Access-Control-Allow-Headers: content-type\r\n"));
    }

    #[test]
    fn 中间的回答不转() {
        let (_, back) = once(
            "POST /3f9c/save HTTP/1.1\r\nHost: a\r\nExpect: 100-continue\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 204 No Content\r\n\r\n",
        );
        assert!(back.starts_with("HTTP/1.1 204 "), "{back}");
        assert!(!back.contains("100 Continue"));
    }

    #[test]
    fn 跳转只在自己里面() {
        assert_eq!(moved("http://127.0.0.1:7001/a", 7001), Some("/a"));
        assert_eq!(moved("/a?b=http://x", 7001), Some("/a?b=http://x"));
        assert_eq!(moved("next", 7001), Some("next"));
        assert_eq!(moved("http://127.0.0.1:70011/a", 7001), None);
        assert_eq!(moved("https://example.com/", 7001), None);
        assert_eq!(moved("//example.com/", 7001), None);
    }
}
