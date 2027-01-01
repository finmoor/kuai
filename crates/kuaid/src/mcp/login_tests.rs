//! 登录的整个过程，对着一个替身：服务和授权服务器在同一个地址上。

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};

use super::tests::Bench;
use super::*;
use fr_core::mcp::{Login, LoginEnd, Signed};
use fr_core::oauth;

const BACK: &str = "http://127.0.0.1:41873/callback";

#[derive(Default)]
struct State {
    access: String,
    refresh: String,
    /// 发了几对令牌
    made: usize,
    lasts: u64,
    challenge: String,
    /// 不让自动注册
    closed: bool,
    /// 只收这种验证方式的客户端，注册时发一个密钥
    method: &'static str,
    /// 令牌接口收到的 `Authorization`
    basic: String,
    /// 不登录也能连
    open: bool,
    /// 令牌接口暂时坏了
    down: bool,
    /// 收到过的表单
    forms: Vec<BTreeMap<String, String>>,
    revoked: String,
}

struct Fake {
    host: String,
    state: Arc<Mutex<State>>,
}

impl Fake {
    fn new() -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State {
            lasts: 3600,
            ..State::default()
        }));
        let (base, shared) = (host.clone(), state.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (base, shared) = (base.clone(), shared.clone());
                std::thread::spawn(move || {
                    let _ = answer(stream, &base, &shared);
                });
            }
        });
        Fake { host, state }
    }

    fn server(&self) -> Server {
        Server {
            name: "Fake".into(),
            kind: Kind::Url {
                url: format!("{}/mcp", self.host),
                sse: false,
            },
            ..Server::default()
        }
    }
}

fn answer(mut stream: TcpStream, base: &str, state: &Mutex<State>) -> std::io::Result<()> {
    let mut from = BufReader::new(stream.try_clone()?);
    let mut first = String::new();
    from.read_line(&mut first)?;
    let (mut auth, mut size) = (String::new(), 0);
    loop {
        let mut line = String::new();
        from.read_line(&mut line)?;
        let Some((name, value)) = line.trim().split_once(": ") else {
            break;
        };
        match name.to_ascii_lowercase().as_str() {
            "authorization" => auth = value.to_string(),
            "content-length" => size = value.parse().unwrap(),
            _ => {}
        }
    }
    let mut body = vec![0; size];
    from.read_exact(&mut body)?;
    let path = first.split(' ').nth(1).unwrap_or_default();
    let mut state = state.locked();
    let mut asks = String::new();
    let (status, said) = match path {
        "/mcp"
            if !state.open
                && (state.access.is_empty() || auth != format!("Bearer {}", state.access)) =>
        {
            asks = format!(
                "WWW-Authenticate: Bearer resource_metadata=\"{base}/.well-known/oauth-protected-resource/mcp\", scope=\"read\"\r\n"
            );
            (401, json!({}))
        }
        "/mcp" => {
            let ask: Value = serde_json::from_slice(&body).unwrap_or_default();
            let result = match ask["method"].as_str().unwrap_or_default() {
                "initialize" => {
                    json!({ "protocolVersion": "2025-06-18", "capabilities": { "tools": {} }, "serverInfo": { "name": "f", "version": "1" } })
                }
                "tools/list" => json!({ "tools": [{ "name": "look", "inputSchema": {} }] }),
                _ => json!({}),
            };
            match ask.get("id") {
                Some(id) => (200, json!({ "jsonrpc": "2.0", "id": id, "result": result })),
                None => (202, Value::Null),
            }
        }
        "/.well-known/oauth-protected-resource/mcp" => (
            200,
            json!({ "resource": format!("{base}/mcp"), "authorization_servers": [base] }),
        ),
        "/.well-known/oauth-authorization-server" => (
            200,
            json!({
                "issuer": base,
                "authorization_endpoint": format!("{base}/authorize"),
                "token_endpoint": format!("{base}/token"),
                "registration_endpoint": format!("{base}/register"),
                "revocation_endpoint": format!("{base}/revoke"),
                "scopes_supported": ["read", "offline_access"],
                "code_challenge_methods_supported": ["S256"],
                "token_endpoint_auth_methods_supported": match state.method {
                    "" => vec!["none", "client_secret_post"],
                    method => vec![method],
                },
            }),
        ),
        "/register" if state.closed => (403, json!({ "error": "access_denied" })),
        "/register" => {
            let ask: Value = serde_json::from_slice(&body).unwrap_or_default();
            match (state.method, ask["token_endpoint_auth_method"].as_str()) {
                ("", Some("none")) => (201, json!({ "client_id": "c1" })),
                (method, Some(asked)) if method == asked => {
                    (201, json!({ "client_id": "c1", "client_secret": "z 1" }))
                }
                _ => (400, json!({ "error": "invalid_client_metadata" })),
            }
        }
        "/revoke" => {
            state.revoked = form(&body)["token"].clone();
            (200, json!({}))
        }
        "/token" if state.down => (503, json!({})),
        "/token" => {
            let form = form(&body);
            let good = match form["grant_type"].as_str() {
                "authorization_code" => {
                    form["code"] == "good" && oauth::pkce(&form["code_verifier"]) == state.challenge
                }
                // 用过一次就换
                _ => !state.refresh.is_empty() && form["refresh_token"] == state.refresh,
            };
            state.forms.push(form);
            state.basic = auth;
            if good {
                state.made += 1;
                let made = state.made;
                (state.access, state.refresh) =
                    (format!("access-{made}"), format!("refresh-{made}"));
                let State {
                    access,
                    refresh,
                    lasts,
                    ..
                } = &*state;
                (
                    200,
                    json!({ "access_token": access, "refresh_token": refresh, "expires_in": lasts }),
                )
            } else {
                (
                    400,
                    json!({ "error": "invalid_grant", "error_description": "no such grant" }),
                )
            }
        }
        _ => (404, json!({})),
    };
    let said = if said.is_null() {
        String::new()
    } else {
        said.to_string()
    };
    write!(
        stream,
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n{asks}Content-Length: {}\r\nConnection: close\r\n\r\n{said}",
        said.len()
    )
}

/// 表单、查询串读成表。
fn form(body: &[u8]) -> BTreeMap<String, String> {
    let text = String::from_utf8_lossy(body);
    (text.split('&').filter_map(|pair| pair.split_once('=')))
        .map(|(name, value)| (name.into(), fr_core::term_link::percent_decode(value)))
        .collect()
}

/// 开始登录，回登录号和授权网址里的各项。
fn start(bench: &Bench, fake: &Fake) -> (String, BTreeMap<String, String>) {
    let ask = Login {
        id: "fake".into(),
        redirect: BACK.into(),
    };
    let made = bench.hub.login(&ask, 7).unwrap();
    assert!(!made.needs_client);
    let (at, query) = made.url.split_once('?').unwrap();
    assert_eq!(at, format!("{}/authorize", fake.host));
    let query = form(query.as_bytes());
    fake.state.locked().challenge = query["code_challenge"].clone();
    (made.login, query)
}

fn finish(bench: &Bench, login: &str, query: &str, conn: u64) -> Result<()> {
    let end = LoginEnd {
        login: login.into(),
        url: format!("{BACK}?{query}"),
    };
    bench.hub.login_done(&end, conn)
}

fn sign_in(bench: &Bench, fake: &Fake) {
    let (login, query) = start(bench, fake);
    finish(
        bench,
        &login,
        &format!("code=good&state={}", query["state"]),
        7,
    )
    .unwrap();
}

fn said(done: Result<()>) -> String {
    format!("{:#}", done.unwrap_err())
}

#[test]
fn 登录_用上令牌_退出() {
    let (bench, fake) = (Bench::new(), Fake::new());
    bench.put(fake.server(), &[]).unwrap();
    bench.hub.check(&[]);
    assert_eq!(bench.row("fake").checked.unwrap().end, End::Login);
    assert_eq!(bench.row("fake").signed, None);

    let (login, query) = start(&bench, &fake);
    assert_eq!(query["client_id"], "c1");
    assert_eq!(query["redirect_uri"], BACK);
    assert_eq!(query["scope"], "read offline_access");
    assert_eq!(query["resource"], format!("{}/mcp", fake.host));
    let good = format!("code=good&state={}", query["state"]);
    // 别的连接、别的一次登录的回调：不算，这一次接着等
    assert!(finish(&bench, &login, &good, 8).is_err());
    assert_eq!(
        said(finish(&bench, &login, "code=good&state=x", 7)),
        "网址不属于这次登录"
    );
    assert_eq!(said(finish(&bench, &login, "x=1", 7)), "网址中没有登录结果");
    finish(&bench, &login, &good, 7).unwrap();
    assert!(finish(&bench, &login, &good, 7).is_err(), "一次有效");

    let row = bench.row("fake");
    assert_eq!(row.signed, Some(Signed::In));
    let tools = vec!["look".to_string()];
    assert_eq!(row.checked.unwrap().end, End::Ok { tools });
    let ready = bench.hub.all().remove(0);
    let opened = bench.hub.resolve(&ready, None).unwrap();
    assert_eq!(opened.env["Authorization"], "Bearer access-1");
    // 令牌不进清单，也不进给程序的配置
    let text = std::fs::read_to_string(bench.home.join(".kuai/mcp.json")).unwrap();
    assert!(!text.contains("access-1") && !text.contains("refresh-1"));
    let made = bench.carry("claude").unwrap();
    let at = made.command.find("--mcp-config=").unwrap() + "--mcp-config=".len();
    let file = made.command[at..].split([' ', '\'', '"']).next().unwrap();
    let config = std::fs::read_to_string(file).unwrap();
    assert!(
        config.contains("mcp") && !config.contains("access-1"),
        "{config}"
    );

    bench.hub.logout("fake").unwrap();
    assert_eq!(fake.state.locked().revoked, "refresh-1");
    assert_eq!(bench.row("fake").signed, None);
    assert!(
        !bench
            .hub
            .resolve(&ready, None)
            .unwrap()
            .env
            .contains_key("Authorization")
    );
}

#[test]
fn 快到期的先续_同时要的只续一次_续不了的要重新登录() {
    let (bench, fake) = (Bench::new(), Fake::new());
    bench.put(fake.server(), &[]).unwrap();
    fake.state.locked().lasts = 30;
    sign_in(&bench, &fake);
    fake.state.locked().lasts = 3600;
    let made = fake.state.locked().made;
    let ready = bench.hub.all().remove(0);
    let token = |spent: Option<&str>| bench.hub.token(&ready.server, spent);
    std::thread::scope(|scope| {
        let jobs: Vec<_> = (0..6)
            .map(|_| scope.spawn(|| token(None).unwrap().unwrap()))
            .collect();
        let all: Vec<String> = jobs.into_iter().map(|job| job.join().unwrap()).collect();
        assert!(all.iter().all(|one| *one == all[0]), "{all:?}");
    });
    assert!(fake.state.locked().made <= made + 1);
    let now = token(None).unwrap().unwrap();
    // 服务器说不认的那个换掉；已经换过的不再换
    let next = token(Some(&now)).unwrap().unwrap();
    assert_ne!(next, now);
    assert_eq!(token(Some(&now)).unwrap().unwrap(), next);
    // 一时连不上：手上的还能用就接着用
    fake.state.locked().down = true;
    assert_eq!(token(None).unwrap().unwrap(), next);
    assert!(token(Some(&next)).is_err());
    assert_eq!(bench.row("fake").signed, Some(Signed::In));
    assert!(bench.asked.locked().is_empty());
    // 那边撤销了
    fake.state.locked().down = false;
    fake.state.locked().refresh.clear();
    assert_eq!(
        token(Some(&next)).unwrap_err(),
        "登录已过期，请在 Kuai 中重新登录"
    );
    assert_eq!(bench.row("fake").signed, Some(Signed::Expired));
    // 马上就看得出要登录，只说一次
    assert_eq!(bench.row("fake").checked.unwrap().end, End::Login);
    bench.hub.check(&[]);
    assert_eq!(bench.row("fake").checked.unwrap().end, End::Login);
    assert_eq!(*bench.asked.locked(), ["fake"]);
    let made = bench.carry("claude").unwrap();
    assert_eq!(made.command, "claude");
    let shown = bench.hub.carried_in("t1").unwrap();
    assert_eq!(shown.refused[0].1, "登录已过期");
    sign_in(&bench, &fake);
    assert_eq!(bench.row("fake").signed, Some(Signed::In));
}

#[test]
fn 要自己登记客户端的_不用登录的_改了地址要重新登录() {
    let (bench, fake) = (Bench::new(), Fake::new());
    fake.state.locked().closed = true;
    bench.put(fake.server(), &[]).unwrap();
    let ask = Login {
        id: "fake".into(),
        redirect: BACK.into(),
    };
    let made = bench.hub.login(&ask, 7).unwrap();
    assert!(made.needs_client && made.url.is_empty());
    assert_eq!(format!("http://{}", made.host), fake.host);

    let mut server = bench.row("fake").server;
    server.client = Some(api::Client {
        id: "mine".into(),
        secret: true,
    });
    bench.put(server.clone(), &[]).unwrap();
    assert!(bench.row("fake").missing.is_empty(), "登录时才要");
    assert_eq!(
        format!("{:#}", bench.hub.login(&ask, 7).unwrap_err()),
        "缺少密钥 客户端密钥"
    );
    bench
        .put(server.clone(), &[(api::CLIENT_SECRET, "s&1")])
        .unwrap();
    sign_in(&bench, &fake);
    assert_eq!(fake.state.locked().forms[0]["client_id"], "mine");
    assert!(
        !std::fs::read_to_string(bench.home.join(".kuai/mcp.json"))
            .unwrap()
            .contains("s&1")
    );

    // 换了地址：令牌不带过去
    let other = Fake::new();
    server.kind = other.server().kind;
    bench.put(server, &[]).unwrap();
    assert_eq!(bench.row("fake").signed, None);

    let open = Fake::new();
    open.state.locked().open = true;
    let mut free = open.server();
    free.name = "Free".into();
    bench.put(free, &[]).unwrap();
    let ask = Login {
        id: "free".into(),
        redirect: BACK.into(),
    };
    // 不登录也能连，但说了在哪登录：可以登录
    assert!(bench.hub.login(&ask, 7).is_ok());
}

#[test]
fn 没同意的写明原因() {
    let (bench, fake) = (Bench::new(), Fake::new());
    bench.put(fake.server(), &[]).unwrap();
    let (login, query) = start(&bench, &fake);
    let back = format!(
        "error=access_denied&error_description=Denied&state={}",
        query["state"]
    );
    assert!(said(finish(&bench, &login, &back, 7)).ends_with("未完成登录：Denied"));
    let (login, query) = start(&bench, &fake);
    let back = format!("code=bad&state={}", query["state"]);
    assert!(said(finish(&bench, &login, &back, 7)).ends_with("未完成登录：no such grant"));
    assert_eq!(bench.row("fake").signed, None);
}

#[test]
fn 注册_照它收的验证方式() {
    for method in ["client_secret_post", "client_secret_basic"] {
        let (bench, fake) = (Bench::new(), Fake::new());
        fake.state.locked().method = method;
        bench.put(fake.server(), &[]).unwrap();
        sign_in(&bench, &fake);
        let state = fake.state.locked();
        let posted = state.forms[0].get("client_secret").map(String::as_str);
        if method == "client_secret_post" {
            assert_eq!((posted, &*state.basic), (Some("z 1"), ""));
        } else {
            let pair = fr_core::b64::encode(b"c1:z%201");
            assert_eq!((posted, &*state.basic), (None, &*format!("Basic {pair}")));
        }
    }
}

#[test]
fn 替网页收回调_不等了就让出端口() {
    let bench = Bench::new();
    let ask = |method: &str, params: Value| {
        (bench.hub)
            .request(method, params, From::default())
            .unwrap()
    };
    let one = ask(m::CALLBACK, json!({}));
    let redirect = one["redirect"].as_str().unwrap().to_string();
    let port: u16 = redirect.split([':', '/']).nth(4).unwrap().parse().unwrap();
    let wait = json!({ "wait": one["wait"] });
    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| ask(m::CALLBACK_WAIT, wait.clone()));
        std::thread::sleep(std::time::Duration::from_millis(300));
        ask(m::CALLBACK_STOP, wait.clone());
        assert_eq!(waiting.join().unwrap(), json!({ "url": "" }));
    });
    assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
    // 收到的交回去
    let two = ask(m::CALLBACK, json!({}));
    let redirect = two["redirect"].as_str().unwrap().to_string();
    let host = redirect["http://".len()..].split('/').next().unwrap();
    let mut stream = TcpStream::connect(host).unwrap();
    write!(stream, "GET /callback?code=a&state=b HTTP/1.1\r\n\r\n").unwrap();
    stream.read_to_string(&mut String::new()).unwrap();
    let got = ask(m::CALLBACK_WAIT, json!({ "wait": two["wait"] }));
    assert_eq!(got["url"], format!("{redirect}?code=a&state=b"));
    assert_eq!(ask(m::CALLBACK_WAIT, json!({ "wait": "x" }))["url"], "");
}
