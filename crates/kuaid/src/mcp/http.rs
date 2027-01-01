//! 网址型的 MCP 服务（Streamable HTTP）：一条消息一次 POST，回答是一条 JSON 或一串 SSE。HTTPS 经主机上的 curl
//! （[`fr_plugin::curl`]），密钥只在这里加上。旧的 SSE 传输只用来检查连接（[`old_sse`]）。

use std::io::{BufRead, Read as _};
use std::time::Duration;

use fr_core::exec::Killer;
use fr_core::i18n::tr;
use fr_core::mcp::origin;
use fr_core::tf;
use fr_plugin::curl::{self, Ask, Open};
use serde_json::Value;

/// 等响应头最多多久：工具可能要运行很久才有第一个字
const HEAD: Duration = Duration::from_secs(30 * 60);
/// 一条消息最多多大
const MOST: usize = 64 << 20;
/// 同一个地址上最多跟几次跳转
const HOPS: usize = 3;

/// 连哪里、带什么请求头。
#[derive(Debug, Clone, Default)]
pub struct To {
    pub url: String,
    pub headers: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Got {
    pub status: u16,
    /// 服务器给的 `Mcp-Session-Id`
    pub session: String,
    /// 401 时的 `WWW-Authenticate`
    pub asks: String,
}

/// 发一次请求，同一个地址上的跳转跟着走：带着密钥，别的地址不去。
fn ask(
    to: &To,
    method: &str,
    more: &[(&str, &str)],
    body: Option<&str>,
    wait: Duration,
    hold: &mut dyn FnMut(Killer),
) -> Result<Open, String> {
    let from = origin(&to.url).unwrap_or_default();
    let host = from.split("://").nth(1).unwrap_or_default().to_string();
    let mut url = to.url.clone();
    // 用户写的在前；同名的（`Accept`）用我们的
    let mut headers: Vec<(&str, &str)> = (to.headers.iter())
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .filter(|(name, _)| !more.iter().any(|(ours, _)| ours.eq_ignore_ascii_case(name)))
        .collect();
    headers.extend(more);
    for _ in 0..=HOPS {
        let ask = Ask {
            url: &url,
            host: &host,
            headers: &headers,
            body,
            limit: wait,
            most: MOST,
        };
        let open = curl::open(&ask, method, hold).map_err(|err| err.said())?;
        let moved = matches!(open.status, 301 | 302 | 307 | 308);
        let Some(next) = open.headers.get("location").filter(|_| moved) else {
            return Ok(open);
        };
        let next = join(&url, &next);
        if origin(&next).as_ref() != Some(&from) {
            let there = origin(&next).unwrap_or(next);
            return Err(tf!("地址已变更为 {url}", url = there));
        }
        url = next;
    }
    Err(tr("跳转次数过多").into())
}

/// `base` 里写的地址 `next`：整个的、从根开始的、相对的。
fn join(base: &str, next: &str) -> String {
    if next.contains("://") {
        return next.to_string();
    }
    let root = origin(base).unwrap_or_default();
    if next.starts_with('/') {
        return format!("{root}{next}");
    }
    let bare = base.split(['?', '#']).next().unwrap_or(base);
    let dir = match bare.len() > root.len() {
        true => bare.rsplit_once('/').map_or(bare, |(dir, _)| dir),
        false => bare,
    };
    format!("{dir}/{next}")
}

fn is_events(open: &Open) -> bool {
    (open.headers.get("content-type"))
        .is_some_and(|kind| kind.to_ascii_lowercase().contains("text/event-stream"))
}

/// 发一条消息（空的是结束会话），收到的一条条交给 `each`，连同服务器给的会话号：程序收到握手的回答，下一条
/// 紧跟着就来。`hold` 拿到断开它的把手。
pub fn send(
    to: &To,
    (session, version): (&str, &str),
    message: &Value,
    wait: Option<Duration>,
    hold: &mut dyn FnMut(Killer),
    each: &mut dyn FnMut(Value, &str),
) -> Result<Got, String> {
    let mut more = vec![("Accept", "application/json, text/event-stream")];
    if !session.is_empty() {
        more.push(("Mcp-Session-Id", session));
    }
    if !version.is_empty() {
        more.push(("MCP-Protocol-Version", version));
    }
    let text = message.to_string();
    let (method, body) = match message.is_null() {
        true => ("DELETE", None),
        false => ("", Some(&*text)),
    };
    let mut open = ask(to, method, &more, body, wait.unwrap_or(HEAD), hold)?;
    let got = Got {
        status: open.status,
        session: open.headers.get("mcp-session-id").unwrap_or_default(),
        asks: open.headers.get("www-authenticate").unwrap_or_default(),
    };
    if !(200..300).contains(&open.status) {
        return Ok(got);
    }
    // 要等的那一条回答：有的服务器答完了不断开
    let waits = &message["id"];
    if is_events(&open) {
        events(&mut open, &mut |_, data| {
            let Ok(message) = serde_json::from_str::<Value>(data) else {
                return true;
            };
            let last = !waits.is_null() && message["method"].is_null() && message["id"] == *waits;
            each(message, &got.session);
            !last
        });
        return Ok(got);
    }
    let mut text = Vec::new();
    let _ = (&mut open).take(MOST as u64).read_to_end(&mut text);
    match serde_json::from_slice(&text) {
        Ok(Value::Array(all)) => (all.into_iter()).for_each(|one| each(one, &got.session)),
        Ok(Value::Null) | Err(_) => {}
        Ok(one) => each(one, &got.session),
    }
    Ok(got)
}

/// 读一串 SSE：每个事件的种类、内容交给 `each`，它返回假就不读了。
fn events(from: &mut impl BufRead, each: &mut dyn FnMut(&str, &str) -> bool) {
    let (mut kind, mut data) = (String::new(), String::new());
    loop {
        let mut line = Vec::new();
        match from.take(MOST as u64).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let line = String::from_utf8_lossy(&line);
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            if !data.is_empty() && !each(&kind, data.trim_end_matches('\n')) {
                return;
            }
            kind.clear();
            data.clear();
            continue;
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "event" => kind = value.to_string(),
            "data" => {
                data.push_str(value);
                data.push('\n');
            }
            _ => {}
        }
        if data.len() > MOST {
            return;
        }
    }
}

/// 旧的 SSE 传输：一条一直开着的 GET，头一个事件说往哪里 POST。发 `messages`，收到的交给 `each`，它返回假就断开。
/// 没有要发的是只看它是不是：看到头一个事件就断开。回状态，不是 SSE 的、没说往哪里发的是 0。
pub fn old_sse(
    to: &To,
    messages: &[Value],
    wait: Duration,
    hold: &mut dyn FnMut(Killer),
    each: &mut dyn FnMut(Value) -> bool,
) -> Result<u16, String> {
    let accept = [("Accept", "text/event-stream")];
    let mut open = ask(to, "", &accept, None, wait, hold)?;
    if open.status != 200 || !is_events(&open) {
        return Ok(if open.status == 200 { 0 } else { open.status });
    }
    let mut told = false;
    events(&mut open, &mut |kind, data| {
        if kind == "endpoint" {
            told = true;
            let there = To {
                url: join(&to.url, data),
                headers: to.headers.clone(),
            };
            if origin(&there.url) != origin(&to.url) || messages.is_empty() {
                return false;
            }
            let messages = messages.to_vec();
            std::thread::spawn(move || {
                for message in messages {
                    let text = message.to_string();
                    let _ = ask(&there, "", &[], Some(&text), wait, &mut |_| {});
                }
            });
            return true;
        }
        serde_json::from_str(data).map_or(true, &mut *each)
    });
    Ok(if told { 200 } else { 0 })
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write as _;

    /// 一个 MCP 服务器：要令牌 `token`（空的不要），`sse` 时用 SSE 答；会话叫 `s1`，别的会话号是 404。
    pub fn serve(token: &'static str, sse: bool) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let host = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                std::thread::spawn(move || {
                    let _ = answer(stream, token, sse);
                });
            }
        });
        format!("http://{host}/mcp")
    }

    /// 只有旧的 SSE 传输的：POST 不认，GET 一直开着。
    pub fn old_server() -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let host = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                std::thread::spawn(move || {
                    let mut head = String::new();
                    let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                    while reader.read_line(&mut head).is_ok_and(|read| read > 2) {}
                    if !head.starts_with("GET") {
                        let no = "HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\n";
                        let _ = write!(stream, "{no}Connection: close\r\n\r\n");
                        return;
                    }
                    let events = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n";
                    let _ = write!(stream, "{events}event: endpoint\ndata: /say\n\n");
                    // 对面断开才完
                    let _ = reader.read_line(&mut head);
                });
            }
        });
        format!("http://{host}/old-sse")
    }

    fn answer(mut stream: std::net::TcpStream, token: &str, sse: bool) -> std::io::Result<()> {
        let mut reader = std::io::BufReader::new(stream.try_clone()?);
        let (mut head, mut length) = (String::new(), 0);
        loop {
            let mut line = String::new();
            reader.read_line(&mut line)?;
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("content-length")
            {
                length = value.trim().parse().unwrap();
            }
            if line.trim().is_empty() {
                break;
            }
            head.push_str(&line);
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body)?;
        let mut say = |status: &str, more: &str, body: &str| {
            let length = body.len();
            write!(
                stream,
                "HTTP/1.1 {status}\r\n{more}Content-Length: {length}\r\nConnection: close\r\n\r\n{body}"
            )
        };
        if head.starts_with("POST /old ") {
            return say("308 Permanent Redirect", "Location: /mcp\r\n", "");
        }
        if !token.is_empty() && !head.contains(&format!("Authorization: Bearer {token}\r\n")) {
            return say("401 Unauthorized", "", "");
        }
        if head.starts_with("DELETE") {
            return say("200 OK", "", "");
        }
        let message: Value = serde_json::from_slice(&body).unwrap_or_default();
        let begin = message["method"] == "initialize";
        if !begin && !head.contains("Mcp-Session-Id: s1\r\n") {
            return say("404 Not Found", "", "");
        }
        if message["id"].is_null() {
            return say("202 Accepted", "", "");
        }
        let result = match message["method"].as_str() {
            Some("initialize") => json!({
                "protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                "serverInfo": {"name": "t", "version": "1"},
            }),
            Some("tools/list") => json!({ "tools": [{"name": "one"}, {"name": "two"}] }),
            _ => json!({ "echo": message["params"] }),
        };
        let reply = json!({ "jsonrpc": "2.0", "id": message["id"], "result": result });
        let note = json!({ "jsonrpc": "2.0", "method": "notifications/message", "params": {} });
        let session = if begin { "Mcp-Session-Id: s1\r\n" } else { "" };
        match sse {
            true => say(
                "200 OK",
                &format!("Content-Type: text/event-stream\r\n{session}"),
                &format!(": hi\n\nevent: message\ndata: {note}\n\ndata: {reply}\n\n"),
            ),
            false => say(
                "200 OK",
                &format!("Content-Type: application/json\r\n{session}"),
                &reply.to_string(),
            ),
        }
    }

    fn to(url: &str, token: &str) -> To {
        To {
            url: url.to_string(),
            headers: vec![("Authorization".into(), format!("Bearer {token}"))],
        }
    }

    #[test]
    fn 一条消息一次_两种回答都收得到_跳转跟着走() {
        for sse in [false, true] {
            let url = serve("k1", sse);
            let init = json!({ "jsonrpc": "2.0", "id": 7, "method": "initialize" });
            let mut heard = Vec::new();
            let old = url.replace("/mcp", "/old");
            let got = send(
                &to(&old, "k1"),
                ("", ""),
                &init,
                None,
                &mut |_| {},
                &mut |one, _| heard.push(one),
            )
            .unwrap();
            assert_eq!((got.status, got.session.as_str()), (200, "s1"));
            assert_eq!(heard.last().unwrap()["id"], 7);
            assert_eq!(heard.len(), if sse { 2 } else { 1 });
            let note = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
            let quiet = |session: &str, token: &str, message: &Value| {
                let to = to(&url, token);
                send(
                    &to,
                    (session, "2025-06-18"),
                    message,
                    None,
                    &mut |_| {},
                    &mut |_, _| {},
                )
                .unwrap()
                .status
            };
            assert_eq!(quiet("s1", "k1", &note), 202);
            assert_eq!(quiet("s0", "k1", &note), 404);
            assert_eq!(quiet("s1", "no", &note), 401);
            assert_eq!(quiet("s1", "k1", &Value::Null), 200);
        }
    }

    #[test]
    fn 地址里写的地址() {
        let base = "https://a.com/x/sse?k=1";
        assert_eq!(join(base, "/messages?s=1"), "https://a.com/messages?s=1");
        assert_eq!(join(base, "messages"), "https://a.com/x/messages");
        assert_eq!(join("https://a.com", "m"), "https://a.com/m");
        assert_eq!(join(base, "https://b.com/"), "https://b.com/");
    }
}
