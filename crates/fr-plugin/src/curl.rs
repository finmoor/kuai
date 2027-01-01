//! 让主机上的 curl 发一次 HTTP 请求：kuaid 只依赖纯 Rust 的库，不带 TLS。
//!
//! 地址、请求头、内容从标准输入给它，不进命令行：别的程序看得到命令行，它们里面有令牌。代理照环境变量走：插件的
//! 进程起来就带着，kuaid 自己发的在这里带上（[`proxy::overlay`]）。不跟跳转，要跟的自己跟：令牌不能带到别的地址去。

use std::io::{BufRead, BufReader, Read, Write as _};
use std::process::{ChildStdout, Command, Stdio};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use fr_core::exec::{Killer, Tree};
use fr_core::proxy;

use crate::program::{self, How, Why};
use crate::rpc::RpcError;
use crate::serve::{Reply, cancelled};

/// 内容比这长的不写进 curl 的配置：有的版本一行最多收 100 KB
const LONG: usize = 64 << 10;

/// 要发的。
pub struct Ask<'a> {
    pub url: &'a str,
    /// 报错时怎么称呼对方，如主机名。地址里可能有令牌，不写出来
    pub host: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    /// 写成一行的 JSON。有内容的是 POST，没有的是 GET
    pub body: Option<&'a str>,
    /// 等多久
    pub limit: Duration,
    /// 回答（连响应头）最多多少字节
    pub most: usize,
}

/// 对方答的。
#[derive(Debug, Clone, Default)]
pub struct Answer {
    pub status: u16,
    pub headers: Headers,
    pub body: Vec<u8>,
}

/// 响应头：名字小写，照来的先后。
#[derive(Debug, Clone, Default, PartialEq)]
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
}

impl FromIterator<(String, String)> for Headers {
    fn from_iter<I: IntoIterator<Item = (String, String)>>(all: I) -> Headers {
        let all = all.into_iter();
        Headers(
            all.map(|(name, value)| (name.to_ascii_lowercase(), value))
                .collect(),
        )
    }
}

/// 发一次，等它答完。连不上、没回答、答得太大的报错，别的状态码自己看。
pub fn send(ask: &Ask) -> Reply<Answer> {
    let host = ask.host;
    let proxy = proxy::overlay(Vec::new());
    let proxy: Vec<(&str, &str)> = (proxy.iter())
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let how = How {
        input: config(ask)?,
        env: &proxy,
        limit: ask.limit,
        most: ask.most,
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
    if ran.code != 0 {
        return Err(unreachable(
            host,
            &ran.stderr,
            &format!("curl {}", ran.code),
        ));
    }
    read(&ran.stdout).ok_or_else(|| {
        RpcError::other(format!("{host} 的回答不是 HTTP"))
            .en(format!("{host} did not answer in HTTP"))
    })
}

/// 答完以后 curl 另起一行写的：状态码、代理对 CONNECT 答的状态码（没经代理是 `000`）、内容有多少字节
const TAIL: &str = "\\n%{http_code} %{http_connect} %{size_download}";

/// 给 curl 的配置，一行一项。
fn config(ask: &Ask) -> Reply<Vec<u8>> {
    options(ask, &format!("write-out = \"{TAIL}\"\n"))
}

fn options(ask: &Ask, more: &str) -> Reply<Vec<u8>> {
    let mut all = String::from("silent\nshow-error\ninclude\ngloboff\n");
    if cfg!(windows) {
        // 证书吊没吊销查不到的不算错：查询的地址常被挡着，浏览器也这样。旧版不认这一项，跳过
        all.push_str("ssl-revoke-best-effort\n");
    }
    all.push_str("proto = \"=http,https\"\n");
    all.push_str(more);
    let mut put = |key: &str, value: &str| {
        // 一项一行：值里带换行的会混进别的请求头
        if value.contains(['\n', '\r']) {
            return Err(RpcError::other("地址、请求头中不能有换行")
                .en("The URL and headers cannot contain line breaks"));
        }
        let value = value.replace('\\', "\\\\").replace('"', "\\\"");
        all.push_str(&format!("{key} = \"{value}\"\n"));
        Ok(())
    };
    put("url", ask.url)?;
    for (name, value) in ask.headers {
        put("header", &format!("{name}: {value}"))?;
    }
    if let Some(body) = ask.body {
        let typed = |(name, _): &(&str, &str)| name.eq_ignore_ascii_case("content-type");
        if !ask.headers.iter().any(typed) {
            put("header", "Content-Type: application/json")?;
        }
        // 不先问收不收：多等一趟，有的代理不认
        put("header", "Expect:")?;
        if body.len() > LONG {
            // 接在配置后面，读到头
            put("data-binary", "@-")?;
            all.push_str(body);
        } else {
            put("data-binary", body)?;
        }
    }
    Ok(all.into_bytes())
}

/// 连接最多等多久（秒）
const CONNECT_SECS: u32 = 30;
/// 隔多久看一眼取消了没有
const WATCH: Duration = Duration::from_millis(50);

/// 边收边读的一次请求：读到响应头就回来，内容用 [`Read`] 接着读。丢掉就断开。
pub struct Open {
    pub status: u16,
    pub headers: Headers,
    body: BufReader<ChildStdout>,
    tree: Arc<Tree>,
}

impl Read for Open {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        self.body.read(into)
    }
}

impl BufRead for Open {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        self.body.fill_buf()
    }

    fn consume(&mut self, amount: usize) {
        self.body.consume(amount);
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        self.tree.killer().kill();
        let _ = self.tree.wait();
    }
}

/// 发一次，不等它答完。`method` 空着照 [`Ask::body`] 有没有；`limit` 是等响应头多久，内容多久都等；`most` 不看。
/// `hold` 马上拿到断开它的把手，等响应头的时候也断得开。
pub fn open(ask: &Ask, method: &str, hold: &mut dyn FnMut(Killer)) -> Reply<Open> {
    let host = ask.host;
    let mut more =
        format!("no-buffer\nsuppress-connect-headers\nconnect-timeout = {CONNECT_SECS}\n");
    if !method.is_empty() {
        more.push_str(&format!("request = \"{method}\"\n"));
    }
    let input = options(ask, &more)?;
    let path = std::env::var_os("PATH").unwrap_or_default();
    let missing = || RpcError::new(RpcError::MISSING, "未安装 curl").en("curl is not installed");
    let mut command = Command::new(program::find("curl", &path).ok_or_else(missing)?);
    command
        .args(["-q", "--config", "-"])
        .envs(proxy::overlay(Vec::new()))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        // CREATE_NO_WINDOW：不弹出控制台窗口
        command.creation_flags(0x0800_0000);
    }
    let (tree, pipes) =
        Tree::spawn_tied(&mut command).map_err(|err| RpcError::other(err.to_string()))?;
    let (Some(mut stdin), Some(stdout), Some(mut stderr)) =
        (pipes.stdin, pipes.stdout, pipes.stderr)
    else {
        return Err(missing());
    };
    hold(tree.killer());
    std::thread::spawn(move || stdin.write_all(&input));
    let (tell, told) = mpsc::channel();
    std::thread::spawn(move || {
        let mut body = BufReader::new(stdout);
        let _ = tell.send(head(&mut body).map(|(status, headers)| (status, headers, body)));
    });
    let until = Instant::now() + ask.limit;
    let end = |err: RpcError| {
        tree.killer().kill();
        let _ = tree.wait();
        Err(err)
    };
    let first = loop {
        match told.recv_timeout(WATCH) {
            Ok(first) => break first,
            Err(mpsc::RecvTimeoutError::Disconnected) => break None,
            Err(mpsc::RecvTimeoutError::Timeout) if cancelled() => {
                return end(RpcError::new(RpcError::CANCELLED, "已取消").en("Cancelled"));
            }
            Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() >= until => {
                return end(RpcError::new(RpcError::TIMEOUT, format!("{host} 没有响应"))
                    .en(format!("No response from {host}")));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    };
    match first {
        Some((status, headers, body)) => {
            // 出错的话没人看，读掉免得它写满了停住
            std::thread::spawn(move || std::io::copy(&mut stderr, &mut std::io::sink()));
            Ok(Open {
                status,
                headers,
                body,
                tree,
            })
        }
        None => {
            let mut said = Vec::new();
            let _ = (&mut stderr).take(4096).read_to_end(&mut said);
            end(unreachable(host, &said, "curl"))
        }
    }
}

/// 一次的响应头：跳过中间的 `100 Continue`。没答就断了的是 None。
fn head(from: &mut impl BufRead) -> Option<(u16, Headers)> {
    loop {
        let mut text = Vec::new();
        loop {
            let at = text.len();
            if from.read_until(b'\n', &mut text).ok()? == 0 || text.len() > LONG {
                return None;
            }
            if text[at..].trim_ascii().is_empty() {
                break;
            }
        }
        let (found, _) = block(&text)?;
        if !(100..200).contains(&found.0) {
            return Some(found);
        }
    }
}

/// 没连上：照 curl 说的（`said`）写原因。
fn unreachable(host: &str, said: &[u8], usual: &str) -> RpcError {
    // `curl: (7) Failed to connect to …`，后面几行是哪里有说明
    let said = String::from_utf8_lossy(said);
    let said = said.lines().next().unwrap_or_default();
    let why = said.trim_start_matches("curl: ").trim();
    let why = match why.split_once(") ") {
        Some((code, why)) if code.starts_with('(') => why.to_string(),
        _ if why.is_empty() => usual.to_string(),
        _ => why.to_string(),
    };
    RpcError::other(format!("无法连接 {host}（{why}）")).en(format!("Cannot reach {host} ({why})"))
}

/// curl 打出来的 → 对方答的。内容前面可能有几段响应头：中间的 `100 Continue`、代理对 CONNECT 答的，要的是最后
/// 一段；读不出来是 None。
fn read(out: &[u8]) -> Option<Answer> {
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
        return (code == status).then_some(Answer {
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
    let mut headers = Vec::new();
    loop {
        let line = line()?;
        if line.is_empty() {
            return Some(((status, headers.into_iter().collect()), rest));
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_string(), value.trim().to_string()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::mpsc;

    /// 只答一次的服务器：原样写 `reply`，回它的地址和收到的。`hold` 是答完以后先不断开。
    fn raw(reply: Vec<u8>, hold: Duration) -> (String, mpsc::Receiver<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let host = listener.local_addr().unwrap().to_string();
        let (send, got) = mpsc::channel();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let (mut all, mut some) = (Vec::new(), vec![0; 1 << 16]);
            // 读到请求头说的那么长为止
            loop {
                let n = stream.read(&mut some).unwrap();
                all.extend_from_slice(&some[..n]);
                let text = String::from_utf8_lossy(&all);
                let Some((head, body)) = text.split_once("\r\n\r\n") else {
                    continue;
                };
                let size = (head.lines())
                    .find_map(|line| line.strip_prefix("Content-Length: "))
                    .map_or(0, |size| size.parse::<usize>().unwrap());
                if n == 0 || body.len() >= size {
                    break;
                }
            }
            let _ = send.send(String::from_utf8_lossy(&all).into_owned());
            let _ = stream.write_all(&reply);
            std::thread::sleep(hold);
        });
        (host, got)
    }

    fn get(host: &str, limit: Duration) -> Reply<Answer> {
        send(&Ask {
            url: &format!("http://{host}/api"),
            host,
            headers: &[],
            body: None,
            limit,
            most: 1 << 20,
        })
    }

    const WAIT: Duration = Duration::from_secs(25);

    #[test]
    fn 边收边读_不等答完() {
        let reply = "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nX-A: 1\r\nContent-Length: 99\r\n\r\ndata: 1\n\n";
        let (host, got) = raw(reply.into(), Duration::from_secs(20));
        let begun = Instant::now();
        let ask = Ask {
            url: &format!("http://{host}/mcp"),
            host: &host,
            headers: &[("Content-Type", "text/x")],
            body: Some("{}"),
            limit: WAIT,
            most: 0,
        };
        let mut open = open(&ask, "", &mut |_| {}).unwrap();
        assert_eq!(
            (open.status, open.headers.get("x-a").as_deref()),
            (200, Some("1"))
        );
        let mut line = String::new();
        open.read_line(&mut line).unwrap();
        assert_eq!(line, "data: 1\n");
        drop(open);
        assert!(begun.elapsed() < Duration::from_secs(15), "不等它答完");
        let sent = got.recv().unwrap();
        assert!(sent.starts_with("POST /mcp"), "{sent}");
        assert_eq!(sent.matches("Content-Type").count(), 1, "{sent}");

        let ask = Ask {
            url: "http://127.0.0.1:9/",
            host: "x",
            headers: &[],
            body: None,
            ..ask
        };
        let err = super::open(&ask, "DELETE", &mut |_| {}).err().unwrap();
        assert!(err.message.contains("无法连接 x"), "{}", err.message);
    }

    #[test]
    fn 响应头不止一段的读最后一段() {
        let reply = "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 103 Early Hints\r\nLink: a\r\nRetry-After: 9\r\n\r\n\
            HTTP/1.1 200 OK\r\nX-Two: a\r\nx-two: b\r\nTransfer-Encoding: chunked\r\nTrailer: X-End\r\n\r\n\
            8\r\n{\"a\":1}\n\r\n0\r\nX-End: 9\r\n\r\n";
        let (host, _) = raw(reply.into(), Duration::ZERO);
        let got = get(&host, WAIT).unwrap();
        assert_eq!(got.status, 200);
        assert_eq!(got.body, b"{\"a\":1}\n");
        assert_eq!(got.headers.get("x-two").as_deref(), Some("a, b"));
        assert_eq!(got.headers.get("retry-after"), None);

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
    fn 请求头和内容原样到对方手里_带换行的不发() {
        // 短的写进配置，长的接在后面
        for size in [1, LONG] {
            let (host, got) = raw(b"HTTP/1.1 204 No\r\n\r\n".to_vec(), Duration::ZERO);
            let body = format!("{{\"a\":\"\\\"@-#\\\\ 字{}\"}}", "x".repeat(size));
            let ask = Ask {
                url: &format!("http://{host}/a?q=[1]%20"),
                host: &host,
                headers: &[("Authorization", "Bearer a\"b\\c"), ("User-Agent", "one")],
                body: Some(&body),
                limit: WAIT,
                most: 1 << 20,
            };
            assert_eq!(send(&ask).unwrap().status, 204);
            let got = got.recv().unwrap();
            let (head, sent) = got.split_once("\r\n\r\n").unwrap();
            assert!(head.starts_with("POST /a?q=[1]%20 HTTP/1.1\r\n"), "{head}");
            for line in [
                "Authorization: Bearer a\"b\\c",
                "User-Agent: one",
                "Content-Type: application/json",
            ] {
                assert!(head.lines().any(|one| one == line), "{line}：{head}");
            }
            assert!(!head.contains("Expect"));
            assert_eq!(sent, body);
            let headers = [("Authorization", "a\nX-Other: 1")];
            let err = send(&Ask {
                headers: &headers,
                ..ask
            });
            assert_eq!(err.unwrap_err().message, "地址、请求头中不能有换行");
        }
    }

    #[test]
    fn 连不上_不答_答得太大_答的不是_http() {
        let gone = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().to_string()
        };
        let err = get(&gone, WAIT).unwrap_err();
        let said = &err.message;
        assert!(said.starts_with(&format!("无法连接 {gone}（")), "{err}");
        assert!(!said.contains("curl") && !said.contains("/api"), "{err}");
        assert!(err.data["en"].as_str().unwrap().starts_with("Cannot reach"));

        let (host, _) = raw(b"HTTP/1.1 200 OK\r\n".to_vec(), Duration::from_secs(5));
        let err = get(&host, Duration::from_millis(500)).unwrap_err();
        assert_eq!(err.code, RpcError::TIMEOUT);
        assert_eq!(err.message, format!("{host} 没有响应"));

        let mut huge = b"HTTP/1.1 200 OK\r\n\r\n".to_vec();
        huge.resize((1 << 20) + 100, b' ');
        let (host, _) = raw(huge, Duration::ZERO);
        let err = get(&host, WAIT).unwrap_err();
        assert_eq!(err.message, format!("{host} 的回答过大"));

        let (host, _) = raw(b"SSH-2.0-x\r\n".to_vec(), Duration::ZERO);
        assert!(get(&host, WAIT).is_err());
    }
}
