//! 和托管平台的接口说话，回答一律是 JSON。GitHub、GitLab 两个插件共用。
//!
//! 请求交给主机上的 curl 发：kuaid 只依赖纯 Rust 的库，不带 TLS。令牌、内容从标准输入给它，不进命令行。代理照
//! 环境变量走（kuaid 起插件时设好）。

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fr_plugin::program::{self, How, Why};
use fr_plugin::rpc::{self, RpcError};
use fr_plugin::serve::Reply;
use serde_json::{Value, json};

use crate::url::Url;

/// 等对方回答多久，跟着跳转也算在里面
const WAIT: Duration = Duration::from_secs(25);
/// 说限流了，又没说多久：等一分钟，毫秒
const REST: u64 = 60_000;
/// 最多跟几次跳转：仓库改过名的会跳到新名字的接口
const HOPS: usize = 3;
/// 一次的回答最多多少字节
const MOST: usize = 32 << 20;
/// 内容比这长的不写进 curl 的配置：有的版本一行最多收 100 KB
const LONG: usize = 64 << 10;

pub fn wrong(message: &str, en: &str) -> RpcError {
    RpcError::new(RpcError::INVALID_PARAMS, message).en(en)
}

/// 填的接口地址 → 末尾没有 `/` 的。
pub fn address(text: &str) -> Reply<Url> {
    let mut url = Url::parse(text).ok_or_else(|| {
        wrong(
            "接口地址无效，应以 https:// 或 http:// 开头",
            "Invalid API address. It should start with https:// or http://",
        )
    })?;
    if url.user {
        return Err(wrong(
            "接口地址中不能带账号和密码",
            "The API address cannot contain a user name and password",
        ));
    }
    url.cut();
    Ok(url)
}

/// `Authorization` 头的内容；没有令牌的是 None。复制来的令牌前后常带空白；里面有别的字符就不是令牌。
pub fn authorization(token: &str) -> Reply<Option<String>> {
    let token = token.trim();
    if !token.chars().all(|c| c.is_ascii_graphic()) {
        return Err(wrong(
            "令牌无效，只能包含英文字母、数字和符号",
            "Invalid token. It can only contain ASCII letters, digits and symbols",
        ));
    }
    Ok((!token.is_empty()).then(|| format!("Bearer {token}")))
}

/// 响应头：名字小写，照来的先后。
#[derive(Debug, Clone, Default)]
pub struct Headers(Vec<(String, String)>);

impl Headers {
    /// 写了几遍的接成一个。
    pub fn get(&self, name: &str) -> Option<String> {
        let all: Vec<&str> = (self.0.iter())
            .filter(|(one, _)| one == name)
            .map(|(_, value)| value.as_str())
            .collect();
        (!all.is_empty()).then(|| all.join(", "))
    }

    /// 是个数的才算。GitHub、GitLab 的只差开头的 `x-`。
    fn number(&self, name: &str) -> Option<f64> {
        let text = self.get(name).or_else(|| self.get(&format!("x-{name}")))?;
        text.trim().parse::<f64>().ok().filter(|n| n.is_finite())
    }
}

/// 请求头里写着要等多少毫秒；没写是 None。`now` 是现在几点，毫秒。
fn told(headers: &Headers, now: u64) -> Option<u64> {
    if let Some(after) = headers.number("retry-after") {
        return Some((after * 1000.0).max(0.0).round() as u64);
    }
    if headers.number("ratelimit-remaining") != Some(0.0) {
        return None;
    }
    Some(match headers.number("ratelimit-reset") {
        Some(reset) if reset > 0.0 => ((reset * 1000.0) as u64).saturating_sub(now).max(1000),
        _ => REST,
    })
}

/// 限流了是还要等多少毫秒，没限流是 None。`said`：内容里写明了限流，GitHub 的 GraphQL 这时回的是 200。
fn resting_at(status: u16, headers: &Headers, said: bool, now: u64) -> Option<u64> {
    let wait = told(headers, now);
    if said || status == 429 {
        return Some(wait.unwrap_or(REST));
    }
    wait.filter(|_| status == 403)
}

/// 平台在内容里写明了限流的，报的错。
pub fn limited(url: &Url, status: u16, headers: &Headers) -> RpcError {
    let retry = resting_at(status, headers, true, now()).unwrap_or(REST);
    busy(&url.host(), retry)
}

fn busy(host: &str, retry: u64) -> RpcError {
    let mut err = RpcError::new(RpcError::BUSY, format!("{host} 限制了请求频率，请稍后重试"));
    let en = format!("{host} is limiting requests. Try again later");
    err.data = json!({ "en": en, "retry_ms": retry });
    err
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_millis() as u64)
}

/// 要问的。
#[derive(Clone, Copy, Default)]
pub struct Ask<'a> {
    /// `Authorization` 头的内容
    pub auth: Option<&'a str>,
    /// 有内容的是 POST，没有的是 GET
    pub body: Option<&'a Value>,
}

/// 对方答的。
#[derive(Debug, Clone, Default)]
pub struct Answer {
    pub status: u16,
    pub headers: Headers,
    /// 解析好的 JSON；不是 JSON 的是 None
    pub body: Option<Value>,
}

/// 发一次、收一次，不跟跳转。
struct Raw {
    status: u16,
    headers: Headers,
    body: Vec<u8>,
}

/// 发一次请求：地址、`Authorization`、内容、最多等多久。
type Send =
    dyn Fn(&Url, Option<&str>, Option<&str>, Duration) -> Reply<Raw> + std::marker::Send + Sync;

pub struct Http {
    /// 明文的站点 → 实际问哪个
    moved: Mutex<HashMap<String, Url>>,
    send: Box<Send>,
}

impl Default for Http {
    fn default() -> Http {
        Http {
            moved: Mutex::default(),
            send: Box::new(curl),
        }
    }
}

impl Http {
    /// 问一次。连不上、没回答、限流了的报错，别的状态码自己看。
    pub fn call(&self, url: &Url, ask: Ask) -> Reply<Answer> {
        let until = Instant::now() + WAIT;
        let left = || until.saturating_duration_since(Instant::now());
        let body = ask.body.map(Value::to_string);
        let mut at = match ask.auth {
            Some(_) => self.secured(url, left())?,
            None => url.clone(),
        };
        let mut hop = 0;
        let raw = loop {
            // 自己跟：POST 跟着跳转会变成 GET，令牌也不能带到别的地址去
            let raw = (self.send)(&at, ask.auth, body.as_deref(), left())?;
            let to = raw.headers.get("location");
            let there = |to: &String| !to.is_empty() && (300..400).contains(&raw.status);
            let Some(to) = to.filter(there) else {
                break raw;
            };
            let host = at.host();
            let next = at.join(&to);
            let Some(next) = next.filter(|next| next.origin() == at.origin()) else {
                let to = at.join(&to).map_or(to, |to| to.origin());
                let message = format!("{host} 跳转到 {to}，请检查接口地址");
                return Err(RpcError::other(message)
                    .en(format!("{host} redirects to {to}. Check the API address")));
            };
            if hop == HOPS {
                return Err(RpcError::other(format!("{host} 跳转次数过多"))
                    .en(format!("Too many redirects from {host}")));
            }
            hop += 1;
            at = next;
        };
        if let Some(retry) = resting_at(raw.status, &raw.headers, false, now()) {
            return Err(busy(&at.host(), retry));
        }
        let text = String::from_utf8_lossy(&raw.body);
        Ok(Answer {
            status: raw.status,
            headers: raw.headers,
            body: rpc::parse(text.trim_start_matches('\u{feff}').as_bytes()).ok(),
        })
    }

    /// 服务器把 http 跳到 https 的，一开始就问 https：带着令牌去问就明文发出去了，先不带令牌问一次。
    fn secured(&self, url: &Url, limit: Duration) -> Reply<Url> {
        if url.secure || url.local() {
            return Ok(url.clone());
        }
        let moved = || self.moved.lock().unwrap_or_else(|e| e.into_inner());
        let known = moved().get(&url.origin()).cloned();
        let to = match known {
            Some(to) => to,
            None => {
                let raw = (self.send)(url, None, None, limit)?;
                let to = (raw.headers.get("location"))
                    .and_then(|to| url.join(&to))
                    .filter(|to| to.secure && to.name == url.name)
                    .unwrap_or_else(|| url.clone());
                moved().insert(url.origin(), to.clone());
                to
            }
        };
        Ok(url.moved(&to))
    }
}

/// 让 curl 发一次。
fn curl(url: &Url, auth: Option<&str>, body: Option<&str>, limit: Duration) -> Reply<Raw> {
    let host = url.host();
    let how = How {
        input: config(url, auth, body),
        limit,
        most: MOST,
        ..How::default()
    };
    // `-q` 要写在头一个：不读用户的 .curlrc，里面可能设了跟着跳转、多打几行
    let ran = program::run("curl", &["-q", "--config", "-"], how).map_err(|err| match err.why {
        Why::Late => RpcError::new(RpcError::TIMEOUT, format!("{host} 没有响应"))
            .en(format!("No response from {host}")),
        Why::TooMuch => RpcError::other(format!("{host} 的回答过大"))
            .en(format!("The answer from {host} is too large")),
        _ => err.into(),
    })?;
    let unreachable = |why: &str| {
        RpcError::other(format!("无法连接 {host}（{why}）"))
            .en(format!("Cannot reach {host} ({why})"))
    };
    if ran.code != 0 {
        // `curl: (7) Failed to connect to …`，后面几行是哪里有说明
        let said = String::from_utf8_lossy(&ran.stderr);
        let said = said.lines().next().unwrap_or_default();
        let why = said.trim_start_matches("curl: ").trim();
        let why = match why.split_once(") ") {
            Some((code, why)) if code.starts_with('(') => why,
            _ => why,
        };
        return Err(match why {
            "" => unreachable(&format!("curl {}", ran.code)),
            why => unreachable(why),
        });
    }
    read(&ran.stdout).ok_or_else(|| {
        RpcError::other(format!("{host} 的回答不是 HTTP"))
            .en(format!("{host} did not answer in HTTP"))
    })
}

/// 答完以后 curl 另起一行写的：状态码、代理对 CONNECT 答的状态码（没经代理是 `000`）、内容有多少字节
const TAIL: &str = "\\n%{http_code} %{http_connect} %{size_download}";

/// 给 curl 的配置，一行一项。
fn config(url: &Url, auth: Option<&str>, body: Option<&str>) -> Vec<u8> {
    let mut lines: Vec<(&str, String)> = vec![
        ("url", url.to_string()),
        ("proto", "=http,https".into()),
        ("write-out", TAIL.into()),
        ("user-agent", "kuai-plugin".into()),
    ];
    let mut header = |text: String| lines.push(("header", text));
    header("Accept: application/json".into());
    if let Some(auth) = auth {
        header(format!("Authorization: {auth}"));
    }
    if body.is_some() {
        header("Content-Type: application/json".into());
        // 不先问收不收：多等一趟，有的代理不认
        header("Expect:".into());
    }
    let long = body.is_some_and(|body| body.len() > LONG);
    match body {
        // 接在配置后面，读到头：JSON 写成一行时里面没有控制字符
        Some(_) if long => lines.push(("data-binary", "@-".into())),
        Some(body) => lines.push(("data-binary", body.into())),
        None => {}
    }
    let mut all = String::from("silent\nshow-error\ninclude\ngloboff\n");
    for (key, value) in lines {
        let value = match key {
            "write-out" => value,
            _ => value.replace('\\', "\\\\").replace('"', "\\\""),
        };
        all.push_str(&format!("{key} = \"{value}\"\n"));
    }
    let mut all = all.into_bytes();
    if long {
        all.extend_from_slice(body.unwrap_or_default().as_bytes());
    }
    all
}

/// curl 打出来的 → 对方答的。内容前面可能有几段响应头：中间的 `100 Continue`、代理对 CONNECT 答的，要的是最后
/// 一段；读不出来是 None。
fn read(out: &[u8]) -> Option<Raw> {
    let at = out.iter().rposition(|b| *b == b'\n')?;
    let tail = std::str::from_utf8(&out[at + 1..]).ok()?;
    let mut tail = tail.split_whitespace();
    let status: u16 = tail.next()?.parse().ok()?;
    let mut tunnel = tail.next()? != "000";
    let size = tail.next()?.parse::<f64>().ok()? as usize;
    let mut rest = &out[..at];
    loop {
        let ((code, headers), after) = block(rest)?;
        rest = after;
        let midway = (100..200).contains(&code);
        // 经代理的，头一段是代理答的，后面接着真正的那段
        if midway || tunnel && rest.starts_with(b"HTTP/") {
            tunnel &= midway;
            continue;
        }
        // 分块的可能在内容后面又带几个响应头
        let body = rest[..size.min(rest.len())].to_vec();
        return (code == status).then_some(Raw {
            status,
            headers,
            body,
        });
    }
}

/// 一段响应头（`HTTP/2 200` 到空行）和它后面的。
fn block(text: &[u8]) -> Option<((u16, Headers), &[u8])> {
    let mut rest = text;
    let mut line = || {
        let at = rest.iter().position(|b| *b == b'\n')?;
        let line = String::from_utf8_lossy(&rest[..at]);
        rest = &rest[at + 1..];
        Some(line.trim_end_matches('\r').to_string())
    };
    let first = line()?;
    let status = first.strip_prefix("HTTP/")?.split(' ').nth(1)?;
    let status = status.parse().ok()?;
    let mut headers = Headers::default();
    loop {
        let line = line()?;
        if line.is_empty() {
            return Some(((status, headers), rest));
        }
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim().to_ascii_lowercase();
            headers.0.push((name, value.trim().to_string()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stand::{Server, say};
    use std::io::{Read, Write};
    use std::sync::Arc;

    fn headers(all: &[(&str, &str)]) -> Headers {
        let all = all.iter();
        Headers(
            all.map(|(name, value)| (name.to_lowercase(), value.to_string()))
                .collect(),
        )
    }

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn 限流要等多久() {
        let wait =
            |status, all: &[(&str, &str)], said| resting_at(status, &headers(all), said, 1_000_000);
        let (left, reset) = ("X-RateLimit-Remaining", "X-RateLimit-Reset");
        assert_eq!(wait(429, &[], false), Some(60_000));
        assert_eq!(wait(429, &[("Retry-After", "5")], false), Some(5_000));
        assert_eq!(wait(429, &[("Retry-After", "-5")], false), Some(0));
        let date = "Wed, 21 Oct 2026 07:28:00 GMT";
        assert_eq!(wait(429, &[("Retry-After", date)], false), Some(60_000));
        assert_eq!(
            wait(403, &[(left, "0"), (reset, "1030")], false),
            Some(30_000)
        );
        let plain = [("RateLimit-Remaining", "0"), ("RateLimit-Reset", "999")];
        assert_eq!(wait(403, &plain, false), Some(1_000));
        assert_eq!(wait(403, &[(left, "10")], false), None);
        assert_eq!(wait(403, &[], false), None);
        assert_eq!(wait(200, &[(left, "0")], false), None);
        assert_eq!(
            wait(200, &[(left, "0"), (reset, "2800")], true),
            Some(1_800_000)
        );
        assert_eq!(wait(200, &[], true), Some(60_000));
    }

    #[test]
    fn 令牌里不能有别的字符() {
        assert_eq!(authorization(" abc\n").unwrap().unwrap(), "Bearer abc");
        assert_eq!(authorization("  ").unwrap(), None);
        for odd in ["口令", "a b", "a\nX-Other: 1", "a\u{7f}b"] {
            let err = authorization(odd).unwrap_err();
            assert_eq!(err.code, RpcError::INVALID_PARAMS);
            assert!(!err.message.contains(odd));
        }
    }

    /// 发出去的：地址、`Authorization`、有没有内容。
    type Sent = Arc<Mutex<Vec<(String, Option<String>, bool)>>>;

    /// 不真发：照 `answer` 答，发了哪些记进回的那一份。
    fn fake(
        answer: impl Fn(&Url) -> (u16, Vec<(&str, String)>) + std::marker::Send + Sync + 'static,
    ) -> (Http, Sent) {
        let seen = Sent::default();
        let mine = seen.clone();
        let http = Http {
            moved: Mutex::default(),
            send: Box::new(move |url, auth, body, _| {
                let sent = (url.to_string(), auth.map(str::to_string), body.is_some());
                mine.lock().unwrap().push(sent);
                let (status, all) = answer(url);
                let all: Vec<_> = all.iter().map(|(k, v)| (*k, v.as_str())).collect();
                Ok(Raw {
                    status,
                    headers: headers(&all),
                    body: b"{\"ok\":true}".to_vec(),
                })
            }),
        };
        (http, seen)
    }

    #[test]
    fn 服务器把_http_跳到_https_的_令牌只发给_https_不跳的照_http_问() {
        let (http, seen) = fake(|url| match (url.secure, url.name.as_str()) {
            (false, "git.example.com") => {
                (301, vec![("location", url.clone().secured().to_string())])
            }
            // 跳到别的主机、别的协议去的不算
            (false, "away.example.com") => {
                (301, vec![("location", "https://other.example.com/".into())])
            }
            _ => (200, vec![]),
        });
        let body = json!({});
        let ask = Ask {
            auth: Some("Bearer x"),
            body: Some(&body),
        };
        for (host, scheme) in [("git.example.com", "https"), ("plain.example.com", "http")] {
            let at = format!("http://{host}/api/graphql");
            for _ in 0..2 {
                let got = http.call(&url(&at), ask).unwrap();
                assert_eq!(got.body, Some(json!({ "ok": true })));
            }
            let sent = std::mem::take(&mut *seen.lock().unwrap());
            // 头一次先不带令牌问，问过的记着
            assert_eq!(sent[0], (at, None, false));
            let then = (
                format!("{scheme}://{host}/api/graphql"),
                Some("Bearer x".into()),
                true,
            );
            assert_eq!(sent[1..], [then.clone(), then]);
        }
        let err = http.call(&url("http://away.example.com/api"), ask);
        assert!(
            err.unwrap_err()
                .message
                .contains("https://other.example.com")
        );
        // 没有令牌的、这台机器自己的不用先问
        seen.lock().unwrap().clear();
        http.call(&url("http://127.0.0.1:1/api"), ask).unwrap();
        let bare = Ask { auth: None, ..ask };
        http.call(&url("http://bare.example.com/api"), bare)
            .unwrap();
        assert_eq!(seen.lock().unwrap().len(), 2);
    }

    #[test]
    fn 跳转只跟同一个来源的_令牌不带到别处() {
        let (http, seen) = fake(|url| match url.path.as_str() {
            "/one" => (307, vec![("location", "/two?x=1".into())]),
            "/round" => (302, vec![("location", "/round".into())]),
            "/away" => (
                302,
                vec![("location", "https://evil.example.com/login?next=a".into())],
            ),
            "/down" => (
                302,
                vec![("location", "http://git.example.com/down".into())],
            ),
            "/port" => (
                302,
                vec![("location", "https://git.example.com:8443/".into())],
            ),
            "/mail" => (302, vec![("location", "mailto:a@example.com".into())]),
            "/odd" => (
                302,
                vec![(
                    "location",
                    "https://git.example.com@evil.example.com/".into(),
                )],
            ),
            "/nowhere" => (302, vec![]),
            "/empty" => (302, vec![("location", "".into())]),
            _ => (200, vec![]),
        });
        let ask = Ask {
            auth: Some("Bearer x"),
            body: None,
        };
        let call = |path: &str| http.call(&url(&format!("https://git.example.com{path}")), ask);
        assert_eq!(call("/one").unwrap().status, 200);
        let sent = std::mem::take(&mut *seen.lock().unwrap());
        assert_eq!(sent[1].0, "https://git.example.com/two?x=1");
        assert_eq!(sent[1].1.as_deref(), Some("Bearer x"));
        let err = call("/round").unwrap_err();
        assert_eq!(err.message, "git.example.com 跳转次数过多");
        assert_eq!(std::mem::take(&mut *seen.lock().unwrap()).len(), HOPS + 1);
        for (path, to) in [
            ("/away", "https://evil.example.com"),
            ("/down", "http://git.example.com"),
            ("/port", "https://git.example.com:8443"),
            ("/mail", "mailto:a@example.com"),
            ("/odd", "https://evil.example.com"),
        ] {
            let err = call(path).unwrap_err();
            assert_eq!(
                err.message,
                format!("git.example.com 跳转到 {to}，请检查接口地址")
            );
            assert_eq!(
                std::mem::take(&mut *seen.lock().unwrap()).len(),
                1,
                "{path}"
            );
        }
        // 没说去哪的不跟
        assert_eq!(call("/nowhere").unwrap().status, 302);
        assert_eq!(call("/empty").unwrap().status, 302);
    }

    /// 只答一次的服务器：原样写 `reply`，回收到的。`hold` 是答完以后先不断开。
    fn raw(reply: Vec<u8>, hold: Duration) -> (Url, std::sync::mpsc::Receiver<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = url(&format!("http://{}/api", listener.local_addr().unwrap()));
        let (send, got) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut some = vec![0; 1 << 20];
            let n = stream.read(&mut some).unwrap();
            let _ = send.send(String::from_utf8_lossy(&some[..n]).into_owned());
            let _ = stream.write_all(&reply);
            std::thread::sleep(hold);
        });
        (at, got)
    }

    #[test]
    fn 响应头不止一段的读最后一段() {
        let reply = "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 103 Early Hints\r\nLink: a\r\nRetry-After: 9\r\n\r\n\
            HTTP/1.1 200 OK\r\nX-Two: a\r\nx-two: b\r\nTransfer-Encoding: chunked\r\nTrailer: X-End\r\n\r\n\
            8\r\n{\"a\":1}\n\r\n0\r\nX-End: 9\r\n\r\n";
        let (at, _) = raw(reply.into(), Duration::ZERO);
        let raw = curl(&at, None, None, WAIT).unwrap();
        assert_eq!(raw.status, 200);
        assert_eq!(raw.body, b"{\"a\":1}\n");
        assert_eq!(raw.headers.get("x-two").as_deref(), Some("a, b"));
        assert_eq!(raw.headers.get("retry-after"), None);

        // 经代理的：代理对 CONNECT 答的在前
        let tunnel = "HTTP/1.1 200 Connection established\r\nRetry-After: 9\r\n\r\n";
        let real = "HTTP/2 429 \r\nretry-after: 5\r\n\r\n{}";
        let got = read(format!("{tunnel}{real}\n429 200 2").as_bytes()).unwrap();
        assert_eq!((got.status, got.body), (429, b"{}".to_vec()));
        assert_eq!(got.headers.get("retry-after").as_deref(), Some("5"));
        // 没经代理，内容正好像一段响应头的
        let odd = "HTTP/1.1 200 OK\r\n\r\nHTTP/1.1 500 X\r\n\r\n";
        let got = read(format!("{odd}\n200 000 18").as_bytes()).unwrap();
        assert_eq!(
            (got.status, got.body),
            (200, b"HTTP/1.1 500 X\r\n\r\n".to_vec())
        );
        // 对不上的不硬读
        for text in [
            "",
            "\n200 000 0",
            "HTTP/1.1 200 OK\r\n",
            "HTTP/1.1 200 OK\r\n\r\n\n404 000 0",
        ] {
            assert!(read(text.as_bytes()).is_none(), "{text:?}");
        }
    }

    #[test]
    fn 令牌和内容原样到对方手里() {
        let server = Server::new(|_| say(200, json!({})));
        let at = url(&format!("{}/api?q=%20", server.web()));
        // 短的写进配置，长的接在后面
        for size in [1, LONG] {
            let body = json!({ "a": "引号\" 反斜杠\\ 换行\n@-#".repeat(size.div_ceil(20)) });
            let ask = Ask {
                auth: Some("Bearer a\"b\\c"),
                body: Some(&body),
            };
            Http::default().call(&at, ask).unwrap();
            let got = server.take().remove(0);
            assert_eq!(
                (got.method.as_str(), got.url.as_str()),
                ("POST", "/api?q=%20")
            );
            assert_eq!(got.token.as_deref(), Some("Bearer a\"b\\c"));
            assert_eq!(got.body, body);
            for line in [
                "Accept: application/json",
                "User-Agent: kuai-plugin",
                "Content-Type: application/json",
            ] {
                assert!(got.head.contains(&format!("{line}\r\n")), "{}", got.head);
            }
            assert!(!got.head.contains("Expect"));
        }
        let get = Http::default().call(&at, Ask::default()).unwrap();
        assert_eq!(get.body, Some(json!({})));
        let got = server.take().remove(0);
        assert_eq!((got.method.as_str(), got.token), ("GET", None));
    }

    #[test]
    fn 不是_json_的_半个表情_开头有_bom() {
        let mut said = ["<html>", "", "\u{feff}{\"a\":\"\\ud83d\"}"].into_iter();
        let server = Server::new(move |_| (200, said.next().unwrap().to_string(), vec![]));
        let ask = || {
            Http::default()
                .call(&url(&server.web()), Ask::default())
                .unwrap()
                .body
        };
        assert_eq!((ask(), ask()), (None, None));
        assert_eq!(ask(), Some(json!({ "a": "\u{fffd}" })));
    }

    #[test]
    fn 连不上_不答_答得太大() {
        let gone = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap()
        };
        let at = url(&format!("http://{gone}/"));
        let ask = Ask {
            auth: Some("Bearer secret-token"),
            body: None,
        };
        let err = Http::default().call(&at, ask).unwrap_err();
        assert!(
            err.message.starts_with(&format!("无法连接 {gone}（")),
            "{err}"
        );
        assert!(!err.message.contains("curl") && !err.message.contains("secret"));
        assert!(err.data["en"].as_str().unwrap().starts_with("Cannot reach"));

        let (at, _) = raw(b"HTTP/1.1 200 OK\r\n".to_vec(), Duration::from_secs(5));
        let err = curl(&at, None, None, Duration::from_millis(500))
            .err()
            .unwrap();
        assert_eq!(err.code, RpcError::TIMEOUT);
        assert_eq!(err.message, format!("{} 没有响应", at.host()));

        let mut huge = b"HTTP/1.1 200 OK\r\n\r\n".to_vec();
        huge.resize(MOST + 100, b' ');
        let (at, _) = raw(huge, Duration::ZERO);
        let err = curl(&at, None, None, WAIT).err().unwrap();
        assert_eq!(err.message, format!("{} 的回答过大", at.host()));

        let (at, _) = raw(b"SSH-2.0-x\r\n".to_vec(), Duration::ZERO);
        assert!(curl(&at, None, None, WAIT).is_err());
    }

    #[test]
    fn 接口地址() {
        let shown = |text: &str| address(text).map(|url| url.to_string());
        assert_eq!(
            shown(" https://git.example.com/api/v3/// ").unwrap(),
            "https://git.example.com/api/v3"
        );
        assert_eq!(
            shown("https://git.example.com/?a=1").unwrap(),
            "https://git.example.com"
        );
        assert!(
            shown("git.example.com")
                .unwrap_err()
                .message
                .starts_with("接口地址无效")
        );
        assert!(
            shown("https://me:pw@git.example.com")
                .unwrap_err()
                .message
                .contains("不能带账号和密码")
        );
    }
}
