//! 插件在本机开的网页（页面、面板、连接的画面）转给浏览器看：`/plugin-view/<票>/…`。
//!
//! 插件只听主机的 127.0.0.1，浏览器在别的电脑上连不到；和 Kuai 的页面又是同一个来源，直接转过去的话，
//! 它的脚本就能带着登录的 Cookie 调 `/ws`。两头都隔开：
//!
//! - **票**：浏览器经接口要（`plugin.view.ticket`），只说哪台主机、哪一样，端口由网关去问，浏览器报不了。
//!   一张票只给一个浏览器的一样东西，那一样关了、浏览器退出登录就作废，正连着的一起断开。
//! - **不查 Cookie、`Origin`**：沙盒里的页面来源是空的，它要的脚本、图片、WebSocket 都不带 Cookie。认票。
//! - **请求**只带 [`PASS_IN`] 里的头：登录的 Cookie、前面的反向代理加的身份都不给插件。
//! - **回答**只带 [`PASS_OUT`] 里的头，加上沙盒：页面里没有 Cookie、localStorage，读不到 Kuai 的页面、
//!   调不了它的接口。不能给 `allow-same-origin`，给了就等于没隔。
//! - 每条连接只转一个请求：两头对请求从哪里断开的理解不一样，也串不到下一个。

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpStream};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use anyhow::{Result, bail};
use fr_core::i18n::tr;
use fr_core::plugins::{Ticket, TicketAsk, VIEW_PATH, WebPage, method};
use fr_core::protocol::{ApiError, ErrorCode};
use serde_json::json;

use super::http::{Request, Response, unescape};
use super::{Hangup, text, unlimited};
use crate::conn::Shared;
use crate::dial::link::{Link, Stream, Streamed};
use crate::dial::pipes::{self, Pipes};
use crate::sync::LockExt as _;

/// 转给插件的请求头。别的不转：反向代理会加上登录用户的名字、令牌，名字各家不同，列不全
const PASS_IN: &[&str] = &[
    "accept",
    "accept-encoding",
    "accept-language",
    "content-type",
    "if-modified-since",
    "if-none-match",
    "if-range",
    "last-event-id",
    "range",
    "user-agent",
];
/// 插件自己的头，两个方向都转
const PASS_OWN: &str = "x-plugin-";
/// WebSocket 握手另外要的
const PASS_SOCKET: &[&str] = &[
    "sec-websocket-extensions",
    "sec-websocket-key",
    "sec-websocket-protocol",
    "sec-websocket-version",
];
/// 转回给浏览器的头。`Set-Cookie`、`Clear-Site-Data`、`Strict-Transport-Security`、
/// `WWW-Authenticate` 这些管的是整个网站，不能由插件说了算
const PASS_OUT: &[&str] = &[
    "accept-ranges",
    "content-disposition",
    "content-encoding",
    "content-language",
    "content-range",
    "content-security-policy",
    "content-type",
    "etag",
    "last-modified",
    "retry-after",
    "vary",
    "x-content-type-options",
];
/// 插件的回答的头最长这么多
const HEAD_LIMIT: u64 = 64 << 10;
/// 连插件的端口最多等这么久
const CONNECT: Duration = Duration::from_secs(5);
/// 等那台主机说网页在哪
const ASK: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct Views(Mutex<Table>);

#[derive(Default)]
struct Table {
    tickets: HashMap<String, Entry>,
    /// 正在转的：哪张票的、怎么断开
    live: HashMap<u64, (String, Hangup)>,
    next: u64,
}

#[derive(Clone)]
struct Entry {
    browser: String,
    ask: TicketAsk,
    place: Place,
    /// 端口是 0：插件退出了，还没重新开
    page: WebPage,
}

/// 插件在哪。
#[derive(Clone)]
enum Place {
    Here,
    Far(Arc<Link>),
}

/// 网页在哪的消息从哪里来。
enum Source {
    Here(mpsc::Receiver<WebPage>),
    Far(Stream),
}

enum News {
    Page(WebPage),
    Quiet,
    Closed(Option<ApiError>),
}

impl Source {
    fn next(&self, wait: Duration) -> News {
        match self {
            Source::Here(rx) => match rx.recv_timeout(wait) {
                Ok(page) => News::Page(page),
                Err(mpsc::RecvTimeoutError::Timeout) => News::Quiet,
                Err(mpsc::RecvTimeoutError::Disconnected) => News::Closed(None),
            },
            Source::Far(stream) => match stream.next(wait) {
                Ok(Streamed::Chunk(value)) => {
                    News::Page(serde_json::from_value(value).unwrap_or_default())
                }
                Ok(Streamed::End(end)) => News::Closed(end.err()),
                Err(mpsc::RecvTimeoutError::Timeout) => News::Quiet,
                Err(mpsc::RecvTimeoutError::Disconnected) => News::Closed(None),
            },
        }
    }
}

impl Views {
    /// 这些浏览器的票作废，正在转的断开。
    pub fn revoke(&self, which: &impl Fn(&str) -> bool) {
        let gone: Vec<String> = (self.0.locked().tickets.iter())
            .filter(|(_, entry)| which(&entry.browser))
            .map(|(id, _)| id.clone())
            .collect();
        for id in gone {
            self.close(&id);
        }
    }

    fn close(&self, id: &str) {
        let hangups: Vec<Hangup> = {
            let mut table = self.0.locked();
            table.tickets.remove(id);
            (table.live.values())
                .filter(|(ticket, _)| ticket == id)
                .map(|(_, hangup)| hangup.clone())
                .collect()
        };
        for hangup in hangups {
            hangup();
        }
    }

    fn get(&self, id: &str) -> Option<Entry> {
        self.0.locked().tickets.get(id).cloned()
    }

    /// 登记一条正在转的；票已经作废了是 None。
    fn enter(&self, id: &str, hangup: Hangup) -> Option<u64> {
        let mut table = self.0.locked();
        table.tickets.contains_key(id).then(|| {
            table.next += 1;
            let live = table.next;
            table.live.insert(live, (id.to_string(), hangup));
            live
        })
    }
}

/// 给浏览器 `browser` 一张票；同一样要过的还是那张。
pub fn ticket(shared: &Arc<Shared>, browser: &str, ask: &TicketAsk) -> Result<Ticket> {
    let shown = |id: &str| Ticket {
        path: format!("{VIEW_PATH}{id}/"),
    };
    let views = &shared.web.views;
    let had = (views.0.locked().tickets.iter())
        .find(|(_, entry)| entry.browser == browser && entry.ask == *ask)
        .map(|(id, _)| shown(id));
    if let Some(had) = had {
        return Ok(had);
    }
    let closed = || ApiError::not_found(tr("页面已关闭"));
    let (place, source) = if ask.host.is_empty() {
        let opens = &shared.native.plugins().opens;
        let rx = opens.follow(&ask.view).ok_or_else(closed)?;
        (Place::Here, Source::Here(rx))
    } else {
        let (link, hold) = crate::conn::link_within(shared, &ask.host)?;
        let stream = link.stream(
            method::VIEW_WEB,
            json!({ "view": ask.view }),
            Arc::new(|_| None),
        )?;
        drop(hold);
        (Place::Far(link), Source::Far(stream))
    };
    let page = match source.next(ASK) {
        News::Page(page) => page,
        News::Quiet => bail!(fr_core::tf!("超时（{n} 秒）", n = ASK.as_secs())),
        News::Closed(err) => return Err(err.map_or_else(closed, Into::into)),
    };
    let id = super::auth::token()?;
    let entry = Entry {
        browser: browser.to_string(),
        ask: ask.clone(),
        place,
        page: sound(page),
    };
    views.0.locked().tickets.insert(id.clone(), entry);
    let shared = shared.clone();
    let following = id.clone();
    std::thread::Builder::new()
        .name("kuaid-web-view".into())
        .spawn(move || follow(&shared, &following, &source))?;
    Ok(shown(&id))
}

/// 写得不对的当成还没开。
fn sound(page: WebPage) -> WebPage {
    match page.check() {
        Ok(()) => page,
        Err(_) => WebPage::default(),
    }
}

/// 跟着网页换地方，关了就把票作废。
fn follow(shared: &Arc<Shared>, id: &str, source: &Source) {
    let views = &shared.web.views;
    loop {
        match source.next(Duration::from_secs(5)) {
            News::Page(page) => match views.0.locked().tickets.get_mut(id) {
                Some(entry) => entry.page = sound(page),
                None => return,
            },
            News::Quiet if views.0.locked().tickets.contains_key(id) => {}
            News::Quiet => return,
            News::Closed(_) => return views.close(id),
        }
    }
}

/// 一个 `/plugin-view/…` 的请求，从头转到尾。
pub fn serve(
    shared: &Arc<Shared>,
    request: &Request,
    input: BufReader<TcpStream>,
    mut out: TcpStream,
) {
    let head_only = request.method == "HEAD";
    let framed = request.header("sec-fetch-dest") == Some("iframe");
    let refuse = |out: &mut TcpStream, status: u16, said: &str| {
        let answer = match framed {
            true => tell(status, said),
            false => open(text(status, said)),
        };
        let _ = answer.write(out, false, head_only);
    };
    let rest = &request.target[VIEW_PATH.len()..];
    let web = &shared.web;
    let entry = rest.split_once('/').and_then(|(id, tail)| {
        let entry = web.views.get(id)?;
        // 登录过期的不会有人来断开，每次核对
        let signed = (web.auth.browsers().iter()).any(|browser| browser.id == entry.browser);
        signed.then_some((id, tail, entry))
    });
    let Some((id, tail, entry)) = entry else {
        return refuse(&mut out, 404, tr("页面已关闭"));
    };
    match request.method.as_str() {
        // 沙盒里的页面带上 JSON、自己的头发请求，浏览器先来问一声
        "OPTIONS" => {
            let _ = preflight(request).write(&mut out, false, false);
            return;
        }
        "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE" => {}
        _ => return refuse(&mut out, 405, "Method Not Allowed"),
    }
    if from_kuai(request) {
        return refuse(&mut out, 403, "Forbidden");
    }
    if !clean(tail) {
        return refuse(&mut out, 400, "Bad Request");
    }
    let socket = request.method == "GET"
        && request.header_has("connection", "upgrade")
        && request.header_has("upgrade", "websocket");
    let pipes = match connect(&entry) {
        Ok(pipes) => pipes,
        Err(err) => return refuse(&mut out, 502, &format!("{err:#}")),
    };
    let ctl = pipes.ctl.clone();
    let Ok(closer) = fr_core::socket::twin(&out) else {
        return ctl.kill();
    };
    let hangup: Hangup = {
        let ctl = ctl.clone();
        Arc::new(move || {
            ctl.kill();
            let _ = closer.shutdown(Shutdown::Both);
        })
    };
    let Some(live) = web.views.enter(id, hangup.clone()) else {
        hangup();
        return;
    };
    // 不限时：等插件推消息的请求（SSE）、暂停着的下载、没人说话的 WebSocket 都可以一直开着
    unlimited(input.get_ref());
    unlimited(&out);
    let head = request_head(request, &entry.page, tail, socket);
    let length = request.length;
    let done = hangup.clone();
    let sending = std::thread::Builder::new()
        .name("kuaid-web-view".into())
        .spawn(move || send(input, pipes.stdin, &head, length, socket, &done));
    if sending.is_ok() {
        let prefix = format!("{VIEW_PATH}{id}/");
        let mut from = BufReader::new(pipes.stdout);
        if !receive(&mut from, &mut out, &prefix, &entry.page, head_only, socket) {
            // 别的主机上没连上的，原因在标准错误里
            ctl.kill();
            let mut said = String::new();
            let _ = pipes.stderr.take(512).read_to_string(&mut said);
            let said = match said.trim() {
                "" => tr("页面没有响应").to_string(),
                said => said.to_string(),
            };
            refuse(&mut out, 502, &said);
        }
    }
    hangup();
    web.views.0.locked().live.remove(&live);
}

/// Kuai 自己的页面除了把它放进框里、另开一页，不会来取：万一页面被塞进了一段标签，也不能从这里装脚本。
fn from_kuai(request: &Request) -> bool {
    let site = request.header("sec-fetch-site").unwrap_or_default();
    let dest = request.header("sec-fetch-dest").unwrap_or_default();
    matches!(site, "same-origin" | "same-site") && !matches!(dest, "iframe" | "frame" | "document")
}

/// 路径里没有往上走的、控制字符。
fn clean(tail: &str) -> bool {
    let path = tail.split(['?', '#']).next().unwrap_or_default();
    let printable = tail.bytes().all(|byte| byte > b' ' && byte != 0x7f);
    printable
        && unescape(path).is_some_and(|path| {
            !path.chars().any(char::is_control)
                && !(path.split(['/', '\\'])).any(|part| matches!(part, "." | ".."))
        })
}

fn connect(entry: &Entry) -> Result<Pipes> {
    let port = entry.page.port;
    if port == 0 {
        bail!("{}", tr("插件已退出，正在重新打开页面"));
    }
    match &entry.place {
        Place::Here => {
            let to = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
            let stream = TcpStream::connect_timeout(&to, CONNECT).map_err(|err| {
                ApiError::new(
                    ErrorCode::Failed,
                    fr_core::tf!("无法连接插件的页面：{err}", err = err),
                )
            })?;
            Ok(pipes::tcp(stream))
        }
        Place::Far(link) => link.net(("127.0.0.1", port), CONNECT.as_millis() as u64, true),
    }
}

/// 发给插件的请求行和头。`Host`、`Origin` 写成它自己的，和电脑版直接开时一样：插件照例核对这两样，
/// 挡别的网站。
fn request_head(request: &Request, page: &WebPage, tail: &str, socket: bool) -> String {
    let (own, port) = (&page.path, page.port);
    let tail = tail.split('#').next().unwrap_or_default();
    let mut head = format!(
        "{} {own}{tail} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n",
        request.method
    );
    let mut add = |name: &str, value: &str| {
        if !value.chars().any(char::is_control) {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
    };
    for (name, value) in &request.headers {
        let name = name.as_str();
        if PASS_IN.contains(&name)
            || (name.starts_with(PASS_OWN) && token(name))
            || (socket && PASS_SOCKET.contains(&name))
        {
            add(name, value);
        }
    }
    if request.header("origin").is_some() {
        add("Origin", &format!("http://127.0.0.1:{port}"));
    }
    if request.header("content-length").is_some() {
        add("Content-Length", &request.length.to_string());
    }
    match socket {
        true => head.push_str("Upgrade: websocket\r\nConnection: Upgrade\r\n\r\n"),
        false => head.push_str("Connection: close\r\n\r\n"),
    }
    head
}

/// 头的名字写得对。
fn token(name: &str) -> bool {
    name.bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// 浏览器 → 插件。发完以后接着读：浏览器断开时插件那头跟着断。
fn send(
    mut input: BufReader<TcpStream>,
    mut to: Box<dyn Write + Send>,
    head: &str,
    length: u64,
    socket: bool,
    done: &Hangup,
) {
    let sent = (|| {
        to.write_all(head.as_bytes())?;
        relay(&mut (&mut input).take(length), &mut to)?;
        match socket {
            true => relay(&mut input, &mut to),
            false => relay(&mut input, &mut io::sink()),
        }
    })();
    drop(sent);
    done();
}

/// 收到多少转多少，每次都推出去（`io::copy` 会攒着）。
fn relay(from: &mut impl Read, to: &mut impl Write) -> io::Result<()> {
    let mut buf = vec![0u8; 32 << 10];
    loop {
        let got = match from.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(got) => got,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        to.write_all(&buf[..got])?;
        to.flush()?;
    }
}

/// 插件的回答的头。
struct Answer {
    status: u16,
    headers: Vec<(String, String)>,
}

impl Answer {
    fn read(from: &mut impl BufRead) -> Option<Answer> {
        let mut from = from.take(HEAD_LIMIT);
        let mut next = || {
            let mut line = Vec::new();
            from.read_until(b'\n', &mut line).ok()?;
            let line = line.strip_suffix(b"\n")?;
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            Some(String::from_utf8_lossy(line).into_owned())
        };
        let first = next()?;
        let status = (first.strip_prefix("HTTP/1.")?.split(' ').nth(1)?)
            .parse()
            .ok()?;
        let mut headers = Vec::new();
        loop {
            let line = next()?;
            if line.is_empty() {
                break;
            }
            let (name, value) = line.split_once(':')?;
            let value = value.trim();
            if token(name) && !value.chars().any(char::is_control) {
                headers.push((name.to_ascii_lowercase(), value.to_string()));
            }
        }
        Some(Answer { status, headers })
    }

    fn header(&self, name: &str) -> Option<&str> {
        (self.headers.iter())
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

/// 插件 → 浏览器。false：没读到一份像样的回答，还什么都没发给浏览器。
fn receive(
    from: &mut impl BufRead,
    out: &mut TcpStream,
    prefix: &str,
    page: &WebPage,
    head_only: bool,
    socket: bool,
) -> bool {
    let answer = loop {
        match Answer::read(from) {
            // 「接着发」这类中间的回答
            Some(answer) if (100..200).contains(&answer.status) && answer.status != 101 => {}
            Some(answer) if (200..600).contains(&answer.status) => break answer,
            Some(answer) if answer.status == 101 && socket => break answer,
            _ => return false,
        }
    };
    let mut head = format!("HTTP/1.1 {} {}\r\n", answer.status, reason(answer.status));
    let mut add = |name: &str, value: &str| head.push_str(&format!("{name}: {value}\r\n"));
    let switching = answer.status == 101;
    for (name, value) in &answer.headers {
        let name = name.as_str();
        let passed = match switching {
            true => {
                matches!(name, "sec-websocket-accept" | "sec-websocket-extensions")
                    || name == "sec-websocket-protocol"
            }
            false => PASS_OUT.contains(&name) || name.starts_with(PASS_OWN),
        };
        if passed {
            add(name, value);
        }
    }
    if switching {
        add("Upgrade", "websocket");
        add("Connection", "Upgrade");
        head.push_str("\r\n");
        let _ = (out.write_all(head.as_bytes())).and_then(|()| relay(from, out));
        return true;
    }
    if let Some(to) = answer
        .header("location")
        .and_then(|to| moved(to, prefix, page))
    {
        add("Location", &to);
    }
    for (name, value) in shut() {
        add(name, value);
    }
    let bare = head_only || matches!(answer.status, 204 | 304);
    let chunked = answer.header("transfer-encoding").is_some();
    let length: Option<u64> = (answer.header("content-length")).and_then(|n| n.parse().ok());
    match (chunked, length) {
        (true, _) => add("Transfer-Encoding", "chunked"),
        (false, Some(length)) => add("Content-Length", &length.to_string()),
        (false, None) => {}
    }
    add("Connection", "close");
    head.push_str("\r\n");
    let _ = out.write_all(head.as_bytes()).and_then(|()| match length {
        _ if bare => Ok(()),
        Some(length) if !chunked => relay(&mut from.take(length), out),
        _ => relay(from, out),
    });
    true
}

/// 跳转只能在这个网页里面：写成绝对路径的换成网关的，去别处的不转。
fn moved(to: &str, prefix: &str, page: &WebPage) -> Option<String> {
    let own = format!("http://127.0.0.1:{}{}", page.port, page.path);
    let inside = (to.strip_prefix(&own)).or_else(|| to.strip_prefix(&page.path));
    let first = to.split(['/', '?', '#']).next().unwrap_or_default();
    match inside {
        Some(tail) => clean(tail).then(|| format!("{prefix}{tail}")),
        // 相对的：`//别处`、`\\别处`、`http:` 都不算
        None => (!to.starts_with(['/', '\\']) && !first.contains(':') && clean(to))
            .then(|| to.to_string()),
    }
}

/// 把网页关在沙盒里的几个头；不留缓存，票作废以后看不到。
fn shut() -> [(&'static str, &'static str); 5] {
    [
        (
            "Content-Security-Policy",
            "sandbox allow-scripts allow-forms",
        ),
        ("Referrer-Policy", "no-referrer"),
        ("Cache-Control", "no-store"),
        ("Access-Control-Allow-Origin", "*"),
        ("Access-Control-Expose-Headers", "*"),
    ]
}

/// 网关自己回的一句，页面里的脚本也读得到。
fn open(response: Response) -> Response {
    response
        .header("X-Content-Type-Options", "nosniff")
        .header("Access-Control-Allow-Origin", "*")
}

/// 放在框里的网页打不开：原因交给外面的 Kuai 页面，由它照自己的样子画（网页版的 PluginPage.tsx 收）。
fn tell(status: u16, said: &str) -> Response {
    let said = json!({ "kuaiView": said })
        .to_string()
        .replace('<', "\\u003c");
    let page = format!(
        "<!doctype html><meta charset=utf-8><script>parent.postMessage({said},\"*\")</script>"
    );
    Response::new(status)
        .header("Content-Type", "text/html; charset=utf-8")
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .header(
            "Content-Security-Policy",
            "sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline'",
        )
        .body(page.into_bytes())
}

fn preflight(request: &Request) -> Response {
    let asked = request.header("access-control-request-headers");
    let names: Vec<&str> = (asked.unwrap_or_default().split(','))
        .map(str::trim)
        .filter(|name| {
            let name = name.to_ascii_lowercase();
            PASS_IN.contains(&name.as_str()) || (name.starts_with(PASS_OWN) && token(&name))
        })
        .collect();
    Response::new(204)
        .header("Access-Control-Allow-Origin", "*")
        .header(
            "Access-Control-Allow-Methods",
            "GET, HEAD, POST, PUT, PATCH, DELETE",
        )
        .header("Access-Control-Allow-Headers", names.join(", "))
        .header("Access-Control-Max-Age", "600")
}

fn reason(status: u16) -> &'static str {
    super::http::reason(status)
}
