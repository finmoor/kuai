//! 网关整条路的测试：真的开端口，用套接字发 HTTP、WebSocket。

use super::*;
use crate::conn::Shared;
use crate::files::tests::TempDir;
use crate::term::tests::fake_registry;
use crate::workspaces::Workspaces;
use fr_core::protocol::{self, Request as ApiRequest, Response as ApiResponse};
use std::io::{BufRead as _, Read, Write};

mod views;

/// 一台开着网页访问的测试主机：密码是 `right`。
struct Host {
    shared: Arc<Shared>,
    port: u16,
    dir: TempDir,
}

fn free_port() -> u16 {
    let probe = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    probe.local_addr().unwrap().port()
}

fn host() -> Host {
    let dir = TempDir::new();
    let (terms, _) = fake_registry();
    let shared = Shared::with_dirs(
        terms,
        None,
        "1.0.0-abc".into(),
        dir.0.clone(),
        Workspaces::new(dir.0.join("workspaces.json")),
    );
    shared
        .web
        .set_verify(Box::new(|typed| Ok(typed == "right")));
    let set = Set {
        enabled: Some(true),
        port: Some(free_port()),
        origin: None,
    };
    let status = Web::set(&shared, set).unwrap();
    let port = status.listening.expect("没监听上");
    Host { shared, port, dir }
}

impl Drop for Host {
    fn drop(&mut self) {
        let off = Set {
            enabled: Some(false),
            ..Default::default()
        };
        let _ = Web::set(&self.shared, off);
    }
}

/// 一个回应：状态码、头（名字小写）、内容。
struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        (self.headers.iter())
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
}

impl Host {
    fn connect(&self) -> TcpStream {
        let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
    }

    fn origin(&self) -> String {
        format!("http://localhost:{}", self.port)
    }

    /// 发一个请求（`head` 是请求行和头，不带结尾的空行），读回应。
    fn send(&self, head: &str, body: &str) -> Reply {
        let mut stream = self.connect();
        let request = format!(
            "{head}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).unwrap();
        read_reply(&mut BufReader::new(stream))
    }

    fn get(&self, path: &str, cookie: &str) -> Reply {
        let head = format!(
            "GET {path} HTTP/1.1\r\nHost: localhost:{}\r\nCookie: {cookie}",
            self.port
        );
        self.send(&head, "")
    }

    fn post(&self, path: &str, cookie: &str, body: &Value) -> Reply {
        let head = format!(
            "POST {path} HTTP/1.1\r\nHost: localhost:{}\r\nOrigin: {}\r\nX-Kuai: 1\r\n\
             User-Agent: Mozilla/5.0 (X11; Linux x86_64) Firefox/133.0\r\nCookie: {cookie}",
            self.port,
            self.origin()
        );
        self.send(&head, &body.to_string())
    }

    /// 用密码登录，返回 `名字=口令` 的 Cookie。
    fn login(&self) -> String {
        let reply = self.post("/api/login", "", &json!({ "password": "right" }));
        assert_eq!(reply.status, 200, "{}", reply.body);
        let cookie = reply.header("set-cookie").expect("没给 Cookie");
        assert!(
            cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"),
            "{cookie}"
        );
        assert!(!cookie.contains("Secure"), "{cookie}");
        cookie.split(';').next().unwrap().to_string()
    }

    /// 发起 WebSocket 握手，返回回应和这条连接。
    fn websocket(&self, cookie: &str, origin: &str) -> (Reply, BufReader<TcpStream>) {
        let mut stream = self.connect();
        let request = format!(
            "GET /ws HTTP/1.1\r\nHost: localhost:{}\r\nOrigin: {origin}\r\nCookie: {cookie}\r\n\
             Connection: keep-alive, Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n",
            self.port
        );
        stream.write_all(request.as_bytes()).unwrap();
        let mut reader = BufReader::new(stream);
        let reply = read_head(&mut reader);
        (reply, reader)
    }
}

fn read_head(reader: &mut BufReader<TcpStream>) -> Reply {
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let status = line.split(' ').nth(1).and_then(|code| code.parse().ok());
    let mut headers = Vec::new();
    loop {
        line.clear();
        reader.read_line(&mut line).unwrap();
        let Some((name, value)) = line.trim_end().split_once(':') else {
            break;
        };
        headers.push((name.to_ascii_lowercase(), value.trim().to_string()));
    }
    Reply {
        status: status.unwrap_or(0),
        headers,
        body: String::new(),
    }
}

fn read_reply(reader: &mut BufReader<TcpStream>) -> Reply {
    let mut reply = read_head(reader);
    let length: usize =
        (reply.header("content-length")).map_or(0, |length| length.parse().unwrap());
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    // 打包过网页的，页面文件是压好的（gzip），不是文字
    reply.body = String::from_utf8_lossy(&body).into_owned();
    reply
}

/// WebSocket 的客户端那一头：写出去的包成带掩码的帧，读进来的去掉帧头。
struct Socket {
    reader: BufReader<TcpStream>,
    left: usize,
    closed: bool,
}

impl Write for Socket {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mask = [9u8, 8, 7, 6];
        let mut frame = vec![0x82];
        match buf.len() {
            len @ 0..126 => frame.push(0x80 | len as u8),
            len => {
                frame.push(0x80 | 126);
                frame.extend_from_slice(&(len as u16).to_be_bytes());
            }
        }
        frame.extend_from_slice(&mask);
        frame.extend(buf.iter().enumerate().map(|(i, byte)| byte ^ mask[i % 4]));
        self.reader.get_mut().write_all(&frame)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Read for Socket {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while self.left == 0 {
            if self.closed {
                return Ok(0);
            }
            let mut head = [0u8; 2];
            if self.reader.read_exact(&mut head).is_err() {
                return Ok(0);
            }
            let len = match head[1] {
                126 => {
                    let mut ext = [0u8; 2];
                    self.reader.read_exact(&mut ext)?;
                    u16::from_be_bytes(ext) as usize
                }
                127 => {
                    let mut ext = [0u8; 8];
                    self.reader.read_exact(&mut ext)?;
                    u64::from_be_bytes(ext) as usize
                }
                len => len as usize,
            };
            // 关闭帧：之后没有了
            if head[0] & 0x0F == 0x8 {
                self.closed = true;
                return Ok(0);
            }
            self.left = len;
        }
        let want = buf.len().min(self.left);
        let got = self.reader.read(&mut buf[..want])?;
        self.left -= got;
        Ok(got)
    }
}

/// 接口的客户端：经 WebSocket 发请求、读回应。
struct Api {
    socket: BufReader<Socket>,
    next: u64,
}

impl Api {
    fn new(reader: BufReader<TcpStream>) -> Api {
        let socket = Socket {
            reader,
            left: 0,
            closed: false,
        };
        Api {
            socket: BufReader::new(socket),
            next: 1,
        }
    }

    fn call(&mut self, method: &str, params: Value) -> ApiResponse {
        let id = self.next;
        self.next += 1;
        let request = ApiRequest {
            id,
            method: method.into(),
            params,
            bytes: 0,
        };
        // 一条消息拆成两个帧发：这边不要求帧和消息对齐
        let mut frame = Vec::new();
        protocol::write_message(&mut frame, &request, &[]).unwrap();
        let (first, rest) = frame.split_at(frame.len() / 2);
        self.socket.get_mut().write_all(first).unwrap();
        self.socket.get_mut().write_all(rest).unwrap();
        let (response, _) = protocol::read_message::<_, ApiResponse>(&mut self.socket)
            .unwrap()
            .expect("连接关了");
        assert_eq!(response.id, id);
        response
    }

    /// 连接到头了（被挂断）。
    fn ended(&mut self) -> bool {
        matches!(
            protocol::read_message::<_, ApiResponse>(&mut self.socket),
            Ok(None) | Err(_)
        )
    }
}

#[test]
fn 没登录只看得到登录页要的() {
    let host = host();
    let me = host.get("/api/me", "");
    assert_eq!(me.status, 401);
    assert_eq!(me.json()["host"], json!(fr_core::pair::computer_name()));
    assert!(me.json()["browser"].is_null());
    // 网页本身谁都能取（里面没有数据）
    let page = host.get("/s/t1", "");
    assert_eq!(page.status, 200);
    assert!(
        page.header("content-type")
            .unwrap()
            .starts_with("text/html")
    );
    // 没登录接不上接口
    let (reply, _) = host.websocket("", &host.origin());
    assert_eq!(reply.status, 401);
    assert_eq!(host.get("/api/nope", "").status, 404);
}

#[test]
fn 别的名字解析过来的请求不理() {
    let host = host();
    let head = format!("GET /api/me HTTP/1.1\r\nHost: evil.example:{}", host.port);
    let reply = host.send(&head, "");
    assert_eq!((reply.status, reply.body.as_str()), (403, "Forbidden"));
    assert_eq!(host.send("GET /api/me HTTP/1.1", "").status, 403);
    // 打开网页的：说怎么填外部地址（多是反向代理没填）
    let head = format!("GET / HTTP/1.1\r\nHost: kuai.lan:{}", host.port);
    let reply = host.send(&head, "");
    assert_eq!(reply.status, 403);
    let want = format!("--origin https://kuai.lan:{}", host.port);
    assert!(reply.body.contains(&want), "{}", reply.body);
    let reply = host.send("GET / HTTP/1.1\r\nHost: <b>", "");
    assert!(
        reply.body.contains("https://kuai.example.com"),
        "{}",
        reply.body
    );
    for name in ["127.0.0.1", "[::1]", "LOCALHOST"] {
        let head = format!("GET /api/me HTTP/1.1\r\nHost: {name}:{}", host.port);
        assert_eq!(host.send(&head, "").status, 401, "{name}");
    }
}

#[test]
fn 登录_改名_退出() {
    let host = host();
    let wrong = host.post("/api/login", "", &json!({ "password": "wrong" }));
    assert_eq!(wrong.status, 401);
    assert_eq!(wrong.json()["left"], json!(fr_core::web::MAX_FAILS - 1));
    assert!(wrong.header("set-cookie").is_none());
    let cookie = host.login();
    let me = host.get("/api/me", &cookie);
    assert_eq!(me.status, 200, "{}", me.body);
    assert_eq!(me.json()["browser"]["name"], json!("Firefox · Linux"));
    assert_eq!(me.json()["version"], json!(crate::VERSION));
    // 口令没存在盘上
    let saved = std::fs::read_to_string(host.dir.0.join("web.json")).unwrap();
    assert!(
        !saved.contains(cookie.split('=').nth(1).unwrap()),
        "{saved}"
    );

    let renamed = host.post("/api/me", &cookie, &json!({ "name": "公司电脑" }));
    assert_eq!(renamed.status, 200);
    assert_eq!(host.shared.web.status().browsers[0].name, "公司电脑");

    let out = host.post("/api/logout", &cookie, &json!({}));
    assert_eq!(out.status, 200);
    assert!(out.header("set-cookie").unwrap().contains("Max-Age=0"));
    assert_eq!(host.get("/api/me", &cookie).status, 401);
    assert!(host.shared.web.status().browsers.is_empty());
}

#[test]
fn 别的网站发来的登录不收() {
    let host = host();
    let body = json!({ "password": "right" }).to_string();
    // 没有自定义的头（普通表单带不上）
    let head = format!(
        "POST /api/login HTTP/1.1\r\nHost: localhost:{}\r\nOrigin: {}",
        host.port,
        host.origin()
    );
    assert_eq!(host.send(&head, &body).status, 403);
    // 来源是别的网站
    let head = format!(
        "POST /api/login HTTP/1.1\r\nHost: localhost:{}\r\nOrigin: http://evil.example\r\nX-Kuai: 1",
        host.port
    );
    assert_eq!(host.send(&head, &body).status, 403);
    // 没带来源
    let head = format!(
        "POST /api/login HTTP/1.1\r\nHost: localhost:{}\r\nX-Kuai: 1",
        host.port
    );
    assert_eq!(host.send(&head, &body).status, 403);
    assert!(host.shared.web.status().browsers.is_empty());
}

#[test]
fn 登录码登录() {
    let host = host();
    let code = host.shared.web.code().unwrap();
    assert_eq!(
        code.url,
        format!("http://localhost:{}/#k={}", host.port, code.code)
    );
    let reply = host.post("/api/login", "", &json!({ "code": code.code }));
    assert_eq!(reply.status, 200, "{}", reply.body);
    // 用过就作废
    let again = host.post("/api/login", "", &json!({ "code": code.code }));
    assert_eq!(again.status, 401);
}

#[test]
fn 接口经_websocket_通_名单以外的方法不收() {
    let host = host();
    let cookie = host.login();
    // 别的网站发起的握手带着 Cookie 也不收
    let (reply, _) = host.websocket(&cookie, "http://evil.example");
    assert_eq!(reply.status, 403);

    let (reply, reader) = host.websocket(&cookie, &host.origin());
    assert_eq!(reply.status, 101);
    assert_eq!(
        reply.header("sec-websocket-accept"),
        Some("s3pPLMBiTxaQ9kYGzzhZRbK+xOo=")
    );
    let mut api = Api::new(reader);
    let hello = api.call(
        "hello",
        json!({ "api": protocol::API, "client": "web/test", "lang": "zh-CN" }),
    );
    assert_eq!(hello.error, None);
    assert_eq!(hello.result.unwrap()["version"], json!(crate::VERSION));
    let sessions = api.call("session.list", json!({}));
    assert_eq!(sessions.error, None, "{sessions:?}");
    assert!(host.shared.web.status().browsers[0].online);

    // 「管理此主机 → 网页」：网页自己能看、能出登录码
    let code = api.call("web.code", json!({}));
    assert_eq!(code.error, None, "{code:?}");
    for method in [
        "daemon.shutdown",
        "daemon.logon",
        "host.forward",
        "ssh.key.read",
        "net.open",
        "scope.open",
    ] {
        let denied = api.call(method, json!({ "enabled": false }));
        let error = denied.error.unwrap_or_else(|| panic!("{method} 没被拦下"));
        assert_eq!(error.code, ErrorCode::Denied, "{method}");
    }
    assert!(host.shared.web.enabled());
    // 导入读出来不带密码、私钥，导出不带密码
    let csv = fr_core::b64::encode(
        "名称,主机地址,端口,用户名,分组\nweb,198.51.100.1,22,root,生产\n".as_bytes(),
    );
    let file = json!([{ "path": "hosts.csv", "data": csv }]);
    for (method, params) in [
        (
            "ssh.import.read",
            json!({ "source": "csv", "files": file, "secrets": true }),
        ),
        (
            "ssh.export",
            json!({ "format": "kuai", "hosts": [], "passwords": true }),
        ),
        (
            "ssh.export",
            json!({ "format": "kuai", "hosts": [], "keys": true }),
        ),
    ] {
        let denied = api.call(method, params);
        let error = denied.error.unwrap_or_else(|| panic!("{method} 没被拦下"));
        assert_eq!(error.code, ErrorCode::Denied, "{method}");
    }
    // 留在 kuaid 读：给回一批，带着留下的编号，应用时取回
    let read = api.call(
        "ssh.import.read",
        json!({ "source": "csv", "files": file, "hold": true }),
    );
    let batch = read.result.clone().unwrap_or_else(|| panic!("{read:?}"));
    assert!(batch["hold"].is_string(), "{batch}");
    assert_eq!(batch["items"][0]["held"], json!(0));
    let done = api.call("ssh.import.apply", batch);
    assert_eq!(done.error, None, "{done:?}");
    assert_eq!(done.result.unwrap()["added"], json!(1));
    let hosts = host.shared.workspaces.get().hosts;
    assert_eq!(
        hosts
            .iter()
            .map(|host| host.name.as_str())
            .collect::<Vec<_>>(),
        ["web"]
    );
    let export = api.call(
        "ssh.export",
        json!({ "format": "csv", "hosts": [hosts[0].id], "groups": true }),
    );
    assert_eq!(export.error, None, "{export:?}");

    // 移除这个浏览器：连着的断开，Cookie 不再认
    let id = host.shared.web.status().browsers[0].id.clone();
    host.shared.web.revoke(&id).unwrap();
    assert!(api.ended());
    assert_eq!(host.get("/api/me", &cookie).status, 401);
}

#[test]
fn 没人说话的连接不断开() {
    let host = host();
    let (reply, reader) = host.websocket(&host.login(), &host.origin());
    assert_eq!(reply.status, 101);
    let mut api = Api::new(reader);
    assert_eq!(api.call("ping", json!({})).error, None);
    std::thread::sleep(HTTP_IDLE + Duration::from_secs(1));
    assert_eq!(api.call("ping", json!({})).error, None);
}

#[test]
fn 关掉以后不再监听_连着的断开() {
    let host = host();
    let cookie = host.login();
    let (reply, reader) = host.websocket(&cookie, &host.origin());
    assert_eq!(reply.status, 101);
    let mut api = Api::new(reader);
    assert_eq!(api.call("ping", json!({})).error, None);

    let off = Set {
        enabled: Some(false),
        ..Default::default()
    };
    let status = Web::set(&host.shared, off).unwrap();
    assert!(!status.enabled && status.listening.is_none());
    assert!(api.ended());
    let refused = (0..50).any(|_| {
        std::thread::sleep(Duration::from_millis(20));
        TcpStream::connect((Ipv4Addr::LOCALHOST, host.port)).is_err()
    });
    assert!(refused, "关了还连得上");
    // 再打开：登录过的浏览器还认
    let on = Set {
        enabled: Some(true),
        ..Default::default()
    };
    assert!(Web::set(&host.shared, on).unwrap().listening.is_some());
    assert_eq!(host.get("/api/me", &cookie).status, 200);
}

#[test]
fn 经反向代理来的认外部地址() {
    let host = host();
    let set = Set {
        origin: Some("https://Kuai.Example.com/".into()),
        ..Default::default()
    };
    assert_eq!(
        Web::set(&host.shared, set).unwrap().origin,
        "https://kuai.example.com"
    );
    let head = "POST /api/login HTTP/1.1\r\nHost: kuai.example.com\r\n\
                Origin: https://kuai.example.com\r\nX-Kuai: 1";
    let reply = host.send(head, &json!({ "password": "right" }).to_string());
    assert_eq!(reply.status, 200, "{}", reply.body);
    // 经 HTTPS 来的 Cookie 只在 HTTPS 上带
    assert!(reply.header("set-cookie").unwrap().contains("; Secure"));
    // 登录码的链接用外部地址：别的电脑打开的是它，不是自己的 localhost
    let code = host.shared.web.code().unwrap();
    assert_eq!(
        code.url,
        format!("https://kuai.example.com/#k={}", code.code)
    );
    let bad = Set {
        origin: Some("kuai.example.com".into()),
        ..Default::default()
    };
    assert!(Web::set(&host.shared, bad).is_err());
}

#[test]
fn 端口被占用换下一个() {
    let taken = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = taken.local_addr().unwrap().port();
    let host = host();
    let set = Set {
        port: Some(port),
        ..Default::default()
    };
    let status = Web::set(&host.shared, set).unwrap();
    assert_eq!(status.port, port);
    let listening = status.listening.expect("没监听上");
    assert!(
        listening > port && listening < port + PORT_TRIES,
        "{listening}"
    );
}
