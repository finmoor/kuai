//! MCP 服务的登录（替身的服务和授权服务器在同一个地址上，浏览器那一步由测试直接请求回调地址），和添加页的官方目录
//! （不联网，结果塞进去）。

use std::collections::BTreeMap;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use fr_core::mcp::{Market, Signed};
use fr_core::{mcp_market, oauth};
use gpui_kit::{App, Window};
use serde_json::{Value, json};

use super::mcp::{click, kept, label, open, until_kept};
use super::*;
use crate::testkit::until;

#[derive(Default)]
struct State {
    /// 发了几对令牌；能用的是最后一对
    made: usize,
    /// 令牌多少秒到期
    lasts: u64,
    challenge: String,
    /// 只认事先登记的客户端
    closed: bool,
    /// 用户在那边撤销了
    over: bool,
    /// 换令牌时用的哪个客户端
    client: String,
    revoked: String,
}

type Shared = Arc<Mutex<State>>;

/// 替身：回它的地址（`http://127.0.0.1:…`）。
fn serve(closed: bool) -> (String, Shared) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let state = Arc::new(Mutex::new(State {
        lasts: 3600,
        closed,
        ..State::default()
    }));
    let (at, shared) = (base.clone(), state.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (at, shared) = (at.clone(), shared.clone());
            std::thread::spawn(move || answer(stream, &at, &shared));
        }
    });
    (base, state)
}

fn answer(mut stream: TcpStream, base: &str, state: &Mutex<State>) -> std::io::Result<()> {
    let mut from = BufReader::new(stream.try_clone()?);
    let mut first = String::new();
    from.read_line(&mut first)?;
    let (mut bearer, mut length) = (String::new(), 0);
    loop {
        let mut line = String::new();
        from.read_line(&mut line)?;
        let Some((name, value)) = line.trim().split_once(": ") else {
            break;
        };
        match &*name.to_ascii_lowercase() {
            "authorization" => bearer = value.into(),
            "content-length" => length = value.parse().unwrap_or(0),
            _ => {}
        }
    }
    let mut body = vec![0; length];
    from.read_exact(&mut body)?;
    let mut state = state.lock().unwrap();
    let made = state.made;
    let known = made > 0 && !state.over && bearer == format!("Bearer a{made}");
    let mut asks = String::new();
    let (status, said) = match first.split(' ').nth(1).unwrap_or_default() {
        "/mcp" if !known => {
            let place = format!("{base}/.well-known/oauth-protected-resource/mcp");
            asks = format!("WWW-Authenticate: Bearer resource_metadata=\"{place}\"\r\n");
            (401, json!({}))
        }
        "/mcp" => {
            let ask: Value = serde_json::from_slice(&body).unwrap_or_default();
            let result = match ask["method"].as_str() {
                Some("initialize") => json!({
                    "protocolVersion": "2025-06-18", "capabilities": { "tools": {} },
                    "serverInfo": { "name": "t", "version": "1" },
                }),
                _ => json!({ "tools": [{ "name": "search" }, { "name": "fetch" }] }),
            };
            match ask["id"].is_null() {
                true => (202, Value::Null),
                false => (
                    200,
                    json!({ "jsonrpc": "2.0", "id": ask["id"], "result": result }),
                ),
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
                "code_challenge_methods_supported": ["S256"],
            }),
        ),
        "/register" if state.closed => (403, json!({ "error": "access_denied" })),
        "/register" => (201, json!({ "client_id": "c1" })),
        "/revoke" => {
            state.revoked = fields(&String::from_utf8_lossy(&body))["token"].clone();
            (200, json!({}))
        }
        "/token" => {
            let form = fields(&String::from_utf8_lossy(&body));
            let good = match &*form["grant_type"] {
                "authorization_code" => {
                    form["code"] == "good" && oauth::pkce(&form["code_verifier"]) == state.challenge
                }
                _ => !state.over && form["refresh_token"] == format!("r{made}"),
            };
            match good {
                true => {
                    state.client = form["client_id"].clone();
                    (state.made, state.over) = (made + 1, false);
                    let (access, refresh) = (format!("a{}", made + 1), format!("r{}", made + 1));
                    (
                        200,
                        json!({ "access_token": access, "refresh_token": refresh, "expires_in": state.lasts }),
                    )
                }
                false => (400, json!({ "error": "invalid_grant" })),
            }
        }
        _ => (404, json!({})),
    };
    let said = match said.is_null() {
        true => String::new(),
        false => said.to_string(),
    };
    write!(
        stream,
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n{asks}Content-Length: {}\r\nConnection: close\r\n\r\n{said}",
        said.len()
    )
}

/// 查询串、表单读成表。
fn fields(text: &str) -> BTreeMap<String, String> {
    (text.split('&').filter_map(|pair| pair.split_once('=')))
        .map(|(name, value)| (name.into(), fr_core::term_link::percent_decode(value)))
        .collect()
}

/// 登录、填写的窗口收完了。收起有动画，这时还挡着下面的。
fn gone(window: &mut Window, _: &mut App) -> bool {
    window.find_all("cancel").is_empty()
}

/// 点「在浏览器中打开」，回人在授权页上点了同意以后跳去的网址。
async fn agreed(cx: &mut TestAppContext, handle: AnyWindowHandle, state: &Shared) -> String {
    let before = cx.opened_url();
    until(cx, handle, "登录的窗口", settled("mcp-login-open")).await;
    assert_eq!(cx.opened_url(), before, "点了才开浏览器");
    click(cx, handle, "mcp-login-open");
    let url = cx.opened_url().filter(|url| Some(url) != before.as_ref());
    let url = url.expect("没开浏览器");
    let asked = fields(url.split_once('?').unwrap().1);
    state.lock().unwrap().challenge = asked["code_challenge"].clone();
    format!(
        "{}?code=good&state={}",
        asked["redirect_uri"], asked["state"]
    )
}

/// 浏览器跳到 `url`。
fn jump(url: &str) {
    let rest = url.strip_prefix("http://").unwrap();
    let (host, target) = rest.split_once('/').unwrap();
    let mut stream = TcpStream::connect(host).unwrap();
    write!(stream, "GET /{target} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
    let mut said = String::new();
    stream.read_to_string(&mut said).unwrap();
    assert!(said.starts_with("HTTP/1.1 200"), "{said}");
}

/// 主机上加一个叫 `notes` 的，打开它那一页。
async fn begin(
    ui: &Ui,
    base: &str,
    handle: AnyWindowHandle,
    ws: &Entity<Workspace>,
    cx: &mut TestAppContext,
) {
    let kind = json!({ "url": { "url": format!("{base}/mcp") } });
    let save = json!({ "server": { "name": "notes", "kind": kind } });
    ui.kuai(&["api", "mcp.save", &save.to_string()]);
    // 还没登录的连不上，`kuai mcp check` 会报出错
    ui.kuai(&["api", "mcp.check", "{}"]);
    open(cx, handle, ws);
    until(cx, handle, "需要登录，左栏画点", |window, _| {
        label(window, ("mcp-state", 0usize)) == "需要登录" && shown(window, "mcp-need")
    })
    .await;
}

#[gpui_kit::test]
async fn 登录_过期了重新登录_粘贴网址_退出(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.own_home();
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    let (base, state) = serve(false);
    state.lock().unwrap().lasts = 30;
    begin(&ui, &base, handle, &ws, cx).await;

    // 窗口里写明网站，点了才开；浏览器跳回来就登录好了
    click(cx, handle, ("mcp-act", 0usize));
    let back = agreed(cx, handle, &state).await;
    in_window(cx, handle, |window, _| {
        let host = base.strip_prefix("http://").unwrap();
        assert!(label(window, "mcp-login-text").contains(host));
        assert!(shown(window, "mcp-login-waits"), "{}", dump(window));
    });
    jump(&back);
    until(cx, handle, "登录好了", |window, cx| {
        gone(window, cx)
            && label(window, ("mcp-state", 0usize)) == "2 个工具"
            && !shown(window, "mcp-need")
    })
    .await;
    assert_eq!(kept(&ui, "notes").unwrap().signed, Some(Signed::In));
    click(cx, handle, ("mcp-row", 0usize));
    until(cx, handle, "单个服务写着已登录", |window, _| {
        label(window, "mcp-signed") == "已登录" && ready(window, "mcp-signout")
    })
    .await;

    // 那边撤销了：写登录已过期，给「登录…」
    state.lock().unwrap().over = true;
    click(cx, handle, "mcp-check");
    until(cx, handle, "过期了", |window, _| {
        label(window, "mcp-signed") == "登录已过期"
            && label(window, "mcp-strip") == "登录已过期"
            && ready(window, "mcp-signin")
    })
    .await;

    // 关掉窗口就不收回调了
    click(cx, handle, "mcp-signin");
    let left = agreed(cx, handle, &state).await;
    let host = left.split('/').nth(2).unwrap().to_string();
    click(cx, handle, "cancel");
    cx.wait_for(handle, WAIT, gone).await;
    wait(cx, "端口让出来", |_| {
        TcpStream::connect(&host).is_err()
    })
    .await;

    // 粘贴：粘错的写原因，还能再粘
    until(cx, handle, "「登录…」", |window, _| {
        ready(window, "mcp-signin")
    })
    .await;
    click(cx, handle, "mcp-signin");
    let back = agreed(cx, handle, &state).await;
    let put = |text: &str, cx: &mut TestAppContext| {
        in_window(cx, handle, |window, cx| {
            window.click("mcp-login-back", cx);
            window.press("ctrl-a", cx);
            window.input(text, cx);
            window.press("enter", cx);
        })
    };
    put("http://127.0.0.1/none", cx);
    until(cx, handle, "粘错了", |window, _| {
        label(window, "mcp-form-bad") == "网址中没有登录结果" && ready(window, "mcp-login-again")
    })
    .await;
    put(&back, cx);
    until(cx, handle, "又登录好了", |window, cx| {
        gone(window, cx) && label(window, "mcp-signed") == "已登录"
    })
    .await;

    // 退出：那边也作废
    until(cx, handle, "「退出登录」", |window, _| {
        ready(window, "mcp-signout")
    })
    .await;
    click(cx, handle, "mcp-signout");
    until(cx, handle, "退出了", |window, _| {
        !shown(window, "mcp-signed") && label(window, "mcp-strip") == "需要登录"
    })
    .await;
    let done = state.lock().unwrap();
    assert_eq!(done.revoked, format!("r{}", done.made));
    drop(done);
    assert_eq!(kept(&ui, "notes").unwrap().signed, None);
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 只认登记过的客户端_填好接着登录_编辑里也有(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.own_home();
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    let (base, state) = serve(true);
    begin(&ui, &base, handle, &ws, cx).await;
    click(cx, handle, ("mcp-act", 0usize));
    until(cx, handle, "填客户端", |window, _| {
        label(window, "mcp-login-redirect") == oauth::redirect(oauth::PORT)
            && shown(window, "mcp-login-client")
    })
    .await;
    until(cx, handle, "窗口停住", settled("mcp-login-save")).await;
    in_window(cx, handle, |window, cx| {
        assert!(!ready(window, "mcp-login-save"), "没填的不能继续");
        window.click("mcp-login-client", cx);
        window.input("mine", cx);
        window.press("enter", cx);
    });
    // 存好接着登录。登记的端口可能被别的程序占着：两种情况都能粘贴
    let back = agreed(cx, handle, &state).await;
    in_window(cx, handle, |window, cx| {
        window.click("mcp-login-back", cx);
        window.input(&back, cx);
        window.press("enter", cx);
    });
    until(cx, handle, "登录好了", |window, cx| {
        gone(window, cx) && label(window, ("mcp-state", 0usize)) == "2 个工具"
    })
    .await;
    assert_eq!(state.lock().unwrap().client, "mine");
    let client = kept(&ui, "notes").unwrap().server.client.unwrap();
    assert_eq!((&*client.id, client.secret), ("mine", false));

    // 编辑：「登录客户端」展开着，能改
    click(cx, handle, ("mcp-row", 0usize));
    until(cx, handle, "「⋯」", |window, _| {
        ready(window, "mcp-more")
    })
    .await;
    click(cx, handle, "mcp-more");
    until(cx, handle, "菜单", settled("mcp-edit")).await;
    click(cx, handle, "mcp-edit");
    until(cx, handle, "编辑的框", settled("mcp-save")).await;
    in_window(cx, handle, |window, cx| {
        window.click("mcp-client", cx);
        window.press("end", cx);
        window.input("-2", cx);
        window.press("enter", cx);
    });
    until_kept(cx, &ui, "notes", "换了客户端", |row| {
        (row.server.client.as_ref()).is_some_and(|client| client.id == "mine-2")
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 官方目录_搜到的_没有的_没读到的(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.own_home();
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    ui.kuai(&["mcp", "add", "--name", "web", "http://127.0.0.1:9/mcp"]);
    open(cx, handle, &ws);
    let show = |got: Result<Market, String>, cx: &mut TestAppContext| {
        in_window(cx, handle, |_, cx| {
            let page = ws.read(cx).mcp(cx);
            page.update(cx, |page, cx| page.listed(got, cx))
        })
    };
    until(cx, handle, "同步来的也读到了", |window, _| {
        label(window, ("mcp-row", 0usize)) == "web" && ready(window, "mcp-add")
    })
    .await;
    click(cx, handle, "mcp-add");
    until(cx, handle, "添加页", |window, _| {
        shown(window, "mcp-find") && !shown(window, "mcp-market-said")
    })
    .await;
    // 停手一会儿才去搜，在那之前换成塞进去的
    in_window(cx, handle, |window, cx| window.input("zz-none", cx));
    until(cx, handle, "在搜", |window, _| {
        label(window, "mcp-market-said") == "正在搜索…"
    })
    .await;
    show(Ok(Market::default()), cx);
    until(cx, handle, "没有", |window, _| {
        label(window, "mcp-market-said") == "没有匹配的服务"
    })
    .await;
    show(Err("超时".into()), cx);
    until(cx, handle, "没读到", |window, _| {
        label(window, "mcp-market-said") == "读取失败：超时" && ready(window, "mcp-market-again")
    })
    .await;

    // 三种：能添加的、不能自动添加的给网页、加过的
    let found = json!({ "servers": [
        { "server": { "name": "me/pg", "title": "PG", "remotes": [{
            "type": "streamable-http", "url": "http://127.0.0.1:9/pg",
            "headers": [{ "name": "X-Team", "isRequired": true, "description": "Where" }],
        }] } },
        { "server": { "name": "me/net", "websiteUrl": "https://net.test/",
            "packages": [{ "registryType": "nuget", "transport": { "type": "stdio" } }] } },
        { "server": { "name": "me/web", "remotes": [{ "type": "streamable-http", "url": "http://127.0.0.1:9/mcp" }] } },
    ] });
    let list = mcp_market::read(found.to_string().as_bytes()).unwrap();
    show(Ok(Market { list }), cx);
    let (add, site) = (("mcp-market-add", 0usize), ("mcp-market-site", 1usize));
    until(cx, handle, "三条", |window, _| {
        ready(window, add) && ready(window, site) && shown(window, ("mcp-market", 2usize))
    })
    .await;
    in_window(cx, handle, |window, _| {
        for at in [1usize, 2] {
            assert!(!shown(window, ("mcp-market-add", at)), "{}", dump(window));
        }
    });
    click(cx, handle, site);
    assert_eq!(cx.opened_url().as_deref(), Some("https://net.test/"));

    // 填的下面写着发布者的说明
    click(cx, handle, add);
    until(cx, handle, "填写的框", settled("mcp-save")).await;
    in_window(cx, handle, |window, cx| {
        assert_eq!(label(window, ("mcp-var-hint", 0usize)), "Where");
        window.click(("mcp-var-text", 0usize), cx);
        window.input("db", cx);
        window.press("enter", cx);
    });
    let row = until_kept(cx, &ui, "PG", "加上了", |_| true).await;
    assert_eq!(row.server.at(), "http://127.0.0.1:9/pg");
    assert_eq!(row.server.vars[0].value, "db");
    ui.finish(cx);
}
