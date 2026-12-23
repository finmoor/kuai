//! 插件的网页经网关给浏览器看：转得对不对，以及各种不该通的走法。

use super::*;
use crate::native::open::Held;
use fr_core::plugins::WebPage;
use std::sync::mpsc;

/// 插件一头：端口上一个小服务，收到的请求原样交出来，照路径回。
struct Plugin {
    port: u16,
    seen: mpsc::Receiver<String>,
}

const KEY: &str = "/0123456789abcdef0123456789abcdef/";

fn plugin() -> Plugin {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, seen) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let tx = tx.clone();
            std::thread::spawn(move || answer(stream, port, &tx));
        }
    });
    Plugin { port, seen }
}

fn answer(stream: TcpStream, port: u16, tx: &mpsc::Sender<String>) {
    let mut out = stream.try_clone().unwrap();
    let mut input = BufReader::new(stream);
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") {
        if input.read_line(&mut head).unwrap_or(0) == 0 {
            return;
        }
    }
    let length = (head.lines())
        .find_map(|line| line.strip_prefix("Content-Length: "))
        .map_or(0, |n| n.parse().unwrap());
    let mut body = vec![0u8; length];
    input.read_exact(&mut body).unwrap();
    let _ = tx.send(format!("{head}{}", String::from_utf8_lossy(&body)));
    let path = head.split(' ').nth(1).unwrap_or_default().to_string();
    let Some(path) = path.strip_prefix(KEY) else {
        let _ = out.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n");
        return;
    };
    let mut say = |text: String| {
        let _ = out.write_all(text.as_bytes());
    };
    let plain = |body: &str| {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
    };
    match path.split('?').next().unwrap_or_default() {
        // 管着整个网站的头都塞上
        "" => {
            let body = "<!doctype html><script src=app.js></script>";
            say(format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nSet-Cookie: kuai_x=1; Path=/\r\n\
                 Clear-Site-Data: \"*\"\r\nStrict-Transport-Security: max-age=9\r\n\
                 Service-Worker-Allowed: /\r\nWWW-Authenticate: Basic realm=\"Kuai\"\r\n\
                 Access-Control-Allow-Origin: https://evil.example\r\n\
                 Access-Control-Allow-Credentials: true\r\nCache-Control: public, max-age=99\r\n\
                 Referrer-Policy: unsafe-url\r\n\
                 Content-Security-Policy: sandbox allow-same-origin allow-scripts\r\n\
                 X-Plugin-Page: 2\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ));
        }
        "chunked" => say(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Length: 3\r\n\r\n\
             5\r\nhello\r\n0\r\n\r\n"
                .into(),
        ),
        // 一直推消息的
        "events" => {
            say("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\ndata: 1\n\n".into());
            let mut one = [0u8; 1];
            let gone = matches!(input.read(&mut one), Ok(0) | Err(_));
            let _ = tx.send(format!("断开 {gone}"));
        }
        "early" => say(format!(
            "HTTP/1.1 103 Early Hints\r\nLink: <x>\r\n\r\n{}",
            plain("late")
        )),
        "go" => {
            let to = path.split_once("to=").unwrap().1;
            let to = to.replace("PORT", &port.to_string()).replace("KEY/", KEY);
            say(format!(
                "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\n\r\n"
            ));
        }
        "broken" => say("SSH-2.0-OpenSSH\r\n".into()),
        "switch" => say("HTTP/1.1 101 Switching Protocols\r\n\r\nraw".into()),
        "socket" => {
            let key = (head.lines())
                .find_map(|line| line.strip_prefix("sec-websocket-key: "))
                .unwrap();
            say(format!(
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
                 Sec-WebSocket-Accept: {}\r\nSet-Cookie: a=1\r\n\r\n",
                ws::accept_key(key)
            ));
            // 收到什么回什么
            let mut buf = [0u8; 64];
            while let Ok(got @ 1..) = input.read(&mut buf) {
                let _ = out.write_all(&buf[..got]);
            }
            let _ = tx.send("断开 true".into());
        }
        _ => say(plain(path)),
    }
}

/// 开着网页访问的主机、开着网页的插件、登录着的浏览器。
struct World {
    plugin: Plugin,
    held: Held,
    host: Host,
    cookie: String,
}

fn world() -> World {
    let (host, plugin) = (host(), plugin());
    let held = (host.shared.native.plugins().opens).add("vnc", "connect", "办公室");
    held.web(page(plugin.port)).unwrap();
    let cookie = host.login();
    World {
        plugin,
        held,
        host,
        cookie,
    }
}

fn page(port: u16) -> WebPage {
    WebPage {
        port,
        path: KEY.into(),
        height: 0,
    }
}

impl World {
    fn api(&self) -> Api {
        let (reply, reader) = (self.host).websocket(&self.cookie, &self.host.origin());
        assert_eq!(reply.status, 101);
        let mut api = Api::new(reader);
        api.call("hello", json!({ "api": protocol::API, "client": "test/1" }));
        api
    }

    fn ask(&self) -> Value {
        json!({ "view": self.held.key })
    }

    /// 要一张票，返回网页的地址。
    fn ticket(&self) -> String {
        let done = self.api().call("plugin.view.ticket", self.ask());
        let path = done.result.unwrap()["path"].as_str().unwrap().to_string();
        assert!(path.starts_with("/plugin-view/") && path.ends_with('/'));
        path
    }

    /// 发一个请求，不带登录的 Cookie（沙盒里的页面就是这样）。
    fn get(&self, path: &str, extra: &str) -> Reply {
        self.send("GET", path, extra, "")
    }

    fn send(&self, method: &str, path: &str, extra: &str, body: &str) -> Reply {
        let mut stream = self.host.connect();
        let length = match body {
            "" => String::new(),
            body => format!("Content-Length: {}\r\n", body.len()),
        };
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: localhost:{}\r\n{extra}{length}\r\n{body}",
            self.host.port
        );
        stream.write_all(request.as_bytes()).unwrap();
        let mut reader = BufReader::new(stream);
        let mut reply = read_head(&mut reader);
        // 每条连接只转一个，读到头
        let mut rest = Vec::new();
        let _ = reader.read_to_end(&mut rest);
        reply.body = String::from_utf8_lossy(&rest).into_owned();
        reply
    }

    fn seen(&self) -> String {
        (self.plugin.seen)
            .recv_timeout(Duration::from_secs(5))
            .expect("插件没收到")
    }

    fn untouched(&self) {
        let got = self.plugin.seen.recv_timeout(Duration::from_millis(100));
        assert!(got.is_err(), "插件不该收到：{got:?}");
    }
}

#[test]
fn 转给插件_不带登录和身份_回来的加上沙盒() {
    let world = world();
    let path = world.ticket();
    // 同一样再要还是那张
    assert_eq!(world.ticket(), path);
    let extra = format!(
        "Cookie: {}\r\nAuthorization: Bearer x\r\nX-Forwarded-User: finn\r\n\
         Cf-Access-Jwt-Assertion: y\r\nReferer: http://localhost/{path}\r\nX-Kuai: 1\r\n\
         Origin: null\r\nAccept: text/html\r\nX-Plugin-Tab: 3\r\n",
        world.cookie
    );
    let reply = world.get(&format!("{path}?a=1&b=%2F"), &extra);
    assert_eq!(reply.status, 200);
    assert_eq!(reply.body, "<!doctype html><script src=app.js></script>");
    let seen = world.seen();
    assert!(
        seen.starts_with(&format!("GET {KEY}?a=1&b=%2F HTTP/1.1\r\n")),
        "{seen}"
    );
    let mut lines: Vec<&str> = seen
        .lines()
        .skip(1)
        .filter(|line| !line.is_empty())
        .collect();
    lines.sort();
    let own = format!("127.0.0.1:{}", world.plugin.port);
    assert_eq!(
        lines,
        [
            "Connection: close",
            &format!("Host: {own}"),
            &format!("Origin: http://{own}"),
            "accept: text/html",
            "x-plugin-tab: 3",
        ]
    );
    // 管着整个网站的头一个都没有
    for name in [
        "set-cookie",
        "clear-site-data",
        "strict-transport-security",
        "service-worker-allowed",
        "www-authenticate",
        "access-control-allow-credentials",
    ] {
        assert_eq!(reply.header(name), None, "{name}");
    }
    let all = |name: &str| -> Vec<&str> {
        (reply.headers.iter())
            .filter(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
            .collect()
    };
    // 两份都有，浏览器取限制多的：插件自己写 allow-same-origin 不管用
    assert_eq!(
        all("content-security-policy"),
        [
            "sandbox allow-same-origin allow-scripts",
            "sandbox allow-scripts allow-forms"
        ]
    );
    assert_eq!(all("access-control-allow-origin"), ["*"]);
    assert_eq!(all("referrer-policy"), ["no-referrer"]);
    assert_eq!(all("cache-control"), ["no-store"]);
    assert_eq!(all("connection"), ["close"]);
    assert_eq!(reply.header("x-plugin-page"), Some("2"));
}

#[test]
fn 请求体_分块_中间的回答_头() {
    let world = world();
    let path = world.ticket();
    let body = "x".repeat(200 << 10);
    let reply = world.send(
        "POST",
        &format!("{path}save"),
        "Content-Type: application/json\r\n",
        &body,
    );
    assert_eq!((reply.status, reply.body.as_str()), (200, "save"));
    let seen = world.seen();
    assert!(seen.starts_with("POST ") && seen.ends_with(&body));
    assert!(seen.contains("content-type: application/json\r\n"));
    // 分块的原样转，不再带长度
    let reply = world.get(&format!("{path}chunked"), "");
    assert_eq!(reply.header("transfer-encoding"), Some("chunked"));
    assert_eq!(reply.header("content-length"), None);
    assert_eq!(reply.body, "5\r\nhello\r\n0\r\n\r\n");
    let reply = world.get(&format!("{path}early"), "");
    assert_eq!((reply.status, reply.body.as_str()), (200, "late"));
    let reply = world.send("HEAD", &format!("{path}x"), "", "");
    assert_eq!((reply.status, reply.body.as_str()), (200, ""));
    // 沙盒里发 JSON、自己的头，浏览器先来问：不打扰插件
    while world.plugin.seen.try_recv().is_ok() {}
    let reply = world.send(
        "OPTIONS",
        &format!("{path}save"),
        "Access-Control-Request-Headers: content-type, x-plugin-tab, authorization, cookie\r\n",
        "",
    );
    assert_eq!(reply.status, 204);
    assert_eq!(
        reply.header("access-control-allow-headers"),
        Some("content-type, x-plugin-tab")
    );
    world.untouched();
}

#[test]
fn websocket_两头通_关了那一样就断开() {
    let world = world();
    let path = world.ticket();
    let mut stream = world.host.connect();
    let request = format!(
        "GET {path}socket HTTP/1.1\r\nHost: localhost:{}\r\nOrigin: null\r\n\
         Connection: keep-alive, Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
         Sec-WebSocket-Protocol: binary\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n",
        world.host.port
    );
    stream.write_all(request.as_bytes()).unwrap();
    let mut reader = BufReader::new(stream);
    let reply = read_head(&mut reader);
    assert_eq!(reply.status, 101);
    assert_eq!(
        reply.header("sec-websocket-accept"),
        Some("s3pPLMBiTxaQ9kYGzzhZRbK+xOo=")
    );
    assert_eq!(reply.header("set-cookie"), None);
    assert!(world.seen().contains("sec-websocket-protocol: binary\r\n"));
    reader.get_mut().write_all(b"ping").unwrap();
    let mut got = [0u8; 4];
    reader.read_exact(&mut got).unwrap();
    assert_eq!(&got, b"ping");
    // 那一样关了：连着的断开，票作废
    let World {
        plugin, held, host, ..
    } = world;
    drop(held);
    assert_eq!(reader.read(&mut got).unwrap_or(0), 0);
    let gone = plugin.seen.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(gone, "断开 true");
    assert_eq!(host.get(&path, "").status, 404);
}

#[test]
fn 没有票_票猜的_别的方法都不通() {
    let world = world();
    let path = world.ticket();
    // 没登录的要不到票
    let (reply, _) = world.host.websocket("", &world.host.origin());
    assert_eq!(reply.status, 401);
    for other in [
        "/plugin-view/",
        "/plugin-view/x/",
        "/plugin-view//",
        // 少了结尾的 /
        path.trim_end_matches('/'),
        // 直接写视图的编号、端口
        &format!("/plugin-view/{}/", world.held.key),
        &format!("/plugin-view/127.0.0.1:{}{KEY}", world.plugin.port),
        &path
            .to_uppercase()
            .replace("/PLUGIN-VIEW/", "/plugin-view/"),
        // 前缀用转义写：不当成它，也不会漏到插件那里
        &path.replace("plugin-view", "plugin%2dview"),
    ] {
        let reply = world.get(other, &format!("Cookie: {}\r\n", world.cookie));
        assert!(
            reply.status == 404 || !other.starts_with("/plugin-view/"),
            "{other}: {}",
            reply.status
        );
    }
    for method in ["TRACE", "CONNECT", "PROPFIND"] {
        assert_eq!(world.send(method, &path, "", "").status, 405, "{method}");
    }
    // 名字解析过来的别的网站（DNS 重绑定）
    let head = format!(
        "GET {path} HTTP/1.1\r\nHost: evil.example:{}",
        world.host.port
    );
    assert_eq!(world.host.send(&head, "").status, 403);
    world.untouched();
    // 没这一样、不是网页来的
    let mut api = world.api();
    let none = api.call("plugin.view.ticket", json!({ "view": "k0" }));
    assert_eq!(none.error.unwrap().code, ErrorCode::NotFound);
    // 带上端口、地址也不认
    let sly = json!({ "view": "k0", "port": world.plugin.port, "path": KEY });
    assert!(api.call("plugin.view.ticket", sly).error.is_some());
}

#[test]
fn 路径穿越_请求走私_转去别处都不通() {
    let world = world();
    let path = world.ticket();
    for tail in [
        "../",
        "a/../../b",
        "..%2f..%2fetc",
        "%2e%2e/x",
        "..%5c..%5cx",
        "a%0d%0aHost:%20evil",
        "a%00b",
        "a\u{7f}",
        "a\rX-Evil:1",
        "%zz",
    ] {
        let reply = world.get(&format!("{path}{tail}"), "");
        assert_eq!(reply.status, 400, "{tail:?}");
    }
    // 写成绝对地址的请求行
    let reply = world.get(&format!("http://127.0.0.1:{}{KEY}", world.plugin.port), "");
    assert_eq!(reply.status, 400);
    world.untouched();
    // `//别处` 只是路径
    assert_eq!(world.get(&format!("{path}/evil.example/"), "").status, 200);
    assert!((world.seen()).starts_with(&format!("GET {KEY}/evil.example/ HTTP/1.1\r\n")));
    // 分块的请求体不收；两个长度只认头一个，后面多的不当成下一个请求
    let chunked = "Transfer-Encoding: chunked\r\n";
    assert_eq!(world.send("POST", &path, chunked, "0\r\n\r\n").status, 501);
    world.untouched();
    let smuggled = format!("abGET {KEY}secret HTTP/1.1\r\n\r\n");
    let reply = world.send(
        "POST",
        &format!("{path}x"),
        "Content-Length: 2\r\n",
        &smuggled,
    );
    assert_eq!(reply.body, "x");
    assert!(world.seen().ends_with("\r\n\r\nab"));
    world.untouched();
    // 要求升级、插件没被要求却说升级了：不变成一条随便用的通道
    let reply = world.get(&format!("{path}switch"), "");
    assert_eq!(
        (reply.status, reply.body.as_str()),
        (502, tr("页面没有响应"))
    );
    // 端口上不是网页
    assert_eq!(world.get(&format!("{path}broken"), "").status, 502);
}

#[test]
fn 跳转只在网页里面() {
    let world = world();
    let path = world.ticket();
    let to = |to: &str| {
        let reply = world.get(&format!("{path}go?to={to}"), "");
        assert_eq!(reply.status, 302);
        reply.header("location").map(str::to_string)
    };
    assert_eq!(to("next?a=1").as_deref(), Some("next?a=1"));
    assert_eq!(
        to("KEY/next?u=http://x"),
        Some(format!("{path}next?u=http://x"))
    );
    assert_eq!(to("http://127.0.0.1:PORTKEY/a"), Some(format!("{path}a")));
    for away in [
        "/",
        "/ws",
        "//evil.example/",
        "https://evil.example/",
        "http://127.0.0.1:PORT1KEY/a",
        "http://127.0.0.1:PORT/other",
        "javascript:alert(1)",
        "KEY/../x",
        "../x",
        "\\\\evil.example",
    ] {
        assert_eq!(to(away), None, "{away}");
    }
}

#[test]
fn 退出登录_移除浏览器_票都作废_正看着的断开() {
    let world = world();
    let path = world.ticket();
    // 一直推消息的请求正开着
    let mut stream = world.host.connect();
    let request = format!(
        "GET {path}events HTTP/1.1\r\nHost: localhost:{}\r\n\r\n",
        world.host.port
    );
    stream.write_all(request.as_bytes()).unwrap();
    let mut reader = BufReader::new(stream);
    assert_eq!(read_head(&mut reader).status, 200);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert_eq!(line, "data: 1\n");
    world.seen();
    // 别的浏览器退出不影响
    let other = world.host.login();
    world.host.post("/api/logout", &other, &json!({}));
    assert_eq!(world.get(&format!("{path}ok"), "").status, 200);
    world.seen();
    world.host.post("/api/logout", &world.cookie, &json!({}));
    let mut rest = String::new();
    let _ = reader.read_to_string(&mut rest);
    assert_eq!(world.seen(), "断开 true");
    assert_eq!(world.get(&path, "").status, 404);
    world.untouched();
}

#[test]
fn 浏览器自己断开_插件那头跟着断() {
    let world = world();
    let path = world.ticket();
    let mut stream = world.host.connect();
    let request = format!(
        "GET {path}events HTTP/1.1\r\nHost: localhost:{}\r\n\r\n",
        world.host.port
    );
    stream.write_all(request.as_bytes()).unwrap();
    let mut reader = BufReader::new(stream);
    assert_eq!(read_head(&mut reader).status, 200);
    world.seen();
    drop(reader);
    assert_eq!(world.seen(), "断开 true");
}

#[test]
fn 插件换了端口跟过去_退出了的说一声() {
    let world = world();
    let path = world.ticket();
    let other = plugin();
    world.held.web(page(other.port)).unwrap();
    let since = std::time::Instant::now();
    loop {
        assert!(since.elapsed() < Duration::from_secs(5), "没跟过去");
        assert_eq!(world.get(&format!("{path}ok"), "").status, 200);
        if other.seen.try_recv().is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // 端口上没人听
    world.held.web(page(spare_port())).unwrap();
    let since = std::time::Instant::now();
    while world.get(&path, "").status != 502 {
        assert!(since.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(20));
    }
    // 放在框里的：原因交给外面的 Kuai 页面
    let framed = world.get(&path, "Sec-Fetch-Dest: iframe\r\n");
    assert_eq!(framed.status, 502);
    let said = framed.body.split_once("postMessage(").unwrap().1;
    let said = said.rsplit_once(",\"*\")</script>").unwrap().0;
    let said: Value = serde_json::from_str(said).unwrap();
    let why = said["kuaiView"].as_str().unwrap();
    assert!(why.starts_with("无法连接插件的页面"), "{why}");
    assert_eq!(framed.body.matches('<').count(), 4, "{}", framed.body);
}

/// 沙盒里的页面（来源是空的）照着攻击者的样子试 Kuai 自己的接口；反过来，Kuai 的页面不从插件那里装脚本。
#[test]
fn 插件的网页调不了_kuai_的接口() {
    let world = world();
    let path = world.ticket();
    let cookie = format!("Cookie: {}\r\n", world.cookie);
    // 就算浏览器把 Cookie 带上了，来源不对也不行
    let (reply, _) = world.host.websocket(&world.cookie, "null");
    assert_eq!(reply.status, 403);
    let own = format!("http://127.0.0.1:{}", world.plugin.port);
    let (reply, _) = world.host.websocket(&world.cookie, &own);
    assert_eq!(reply.status, 403);
    for (api, body) in [
        ("/api/login", r#"{"password":"right"}"#),
        ("/api/logout", "{}"),
        ("/api/me", r#"{"name":"x"}"#),
    ] {
        let sly = format!("{cookie}Origin: null\r\nX-Kuai: 1\r\nConnection: close\r\n");
        assert_eq!(world.send("POST", api, &sly, body).status, 403, "{api}");
    }
    // 还登录着；读接口没有给别的来源读的头
    let me = world.get(
        "/api/me",
        &format!("{cookie}Origin: null\r\nConnection: close\r\n"),
    );
    assert_eq!(me.status, 200);
    assert_eq!(me.header("access-control-allow-origin"), None);
    // 首页不许放进框里
    let index = world.get("/", "Connection: close\r\n");
    assert!(
        index
            .header("x-frame-options")
            .is_none_or(|value| value == "DENY")
    );
    // 从 Kuai 自己的页面里装脚本、取内容：不给
    for (dest, status) in [("script", 403), ("empty", 403), ("", 403), ("iframe", 200)] {
        let extra = format!("Sec-Fetch-Site: same-origin\r\nSec-Fetch-Dest: {dest}\r\n");
        assert_eq!(world.get(&path, &extra).status, status, "{dest}");
    }
    // 沙盒里的页面要自己的脚本
    let extra = "Sec-Fetch-Site: cross-site\r\nSec-Fetch-Dest: script\r\n";
    assert_eq!(world.get(&format!("{path}app.js"), extra).status, 200);
}
