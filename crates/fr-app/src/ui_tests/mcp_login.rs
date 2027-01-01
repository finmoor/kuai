//! MCP 服务的登录（替身的服务和授权服务器在同一个地址上，浏览器那一步由测试直接请求回调地址），和添加页按来源分的几段
//! （目录是替身，[`registry`]）。

use std::collections::BTreeMap;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use fr_core::mcp::{Board, Signed};
use fr_core::oauth;
use gpui_kit::{App, Window};
use serde_json::{Value, json};

use super::mcp::{click, kept, label, offline, open, quiet, source, until_kept};
use super::picks::tap;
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
    /// 先发的令牌也认：几台主机各有一对
    all: bool,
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
    let first_ok = if state.all { 1 } else { made };
    let known = !state.over && made > 0;
    let known = known && (first_ok..=made).any(|nth| bearer == format!("Bearer a{nth}"));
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
    accept(&url.expect("没开浏览器"), state)
}

/// 人在授权页 `url` 上点了同意：跳去的网址。
fn accept(url: &str, state: &Shared) -> String {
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
        label(window, ("mcp-state", 0usize)) == "需要登录" && shown(window, "settings-need-MCP")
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
            && !shown(window, "settings-need-MCP")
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
async fn 几台主机依次登录_一台一行_各退各的(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.own_home();
    let server = ui.server();
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    ui.kuai(&["host", "add", "server", "ops@server", "-q"]);
    let (base, state) = serve(false);
    state.lock().unwrap().all = true;
    begin(&ui, &base, handle, &ws, cx).await;
    let host = |window: &Window, at: usize| label(window, ("mcp-host-state", at));
    let step = |window: &Window, at: usize| label(window, ("mcp-login-host", at));

    // 那台还没检查过：打开这一页就检查，横幅里不再写一遍
    click(cx, handle, ("mcp-row", 0usize));
    until(cx, handle, "两台都要登录", |window, _| {
        host(window, 0) == "需要登录"
            && host(window, 1) == "需要登录"
            && ready(window, "mcp-login-all")
            && ready(window, ("mcp-host-login", 1usize))
            && !shown(window, "mcp-strip")
    })
    .await;
    click(cx, handle, "mcp-login-all");
    let back = agreed(cx, handle, &state).await;
    in_window(cx, handle, |window, _| {
        assert!(step(window, 0).ends_with("等待登录…"), "{}", dump(window));
        assert_eq!(step(window, 1), "server 未登录");
        assert!(!shown(window, "mcp-login-waits"));
    });
    // 第一台好了，接着开第二台的
    let before = cx.opened_url();
    jump(&back);
    until(cx, handle, "轮到第二台", |window, _| {
        step(window, 0).ends_with("已登录") && step(window, 1) == "server 等待登录…"
    })
    .await;
    let url = cx.opened_url().filter(|url| Some(url) != before.as_ref());
    jump(&accept(&url.expect("没开第二台的浏览器"), &state));
    until(cx, handle, "两台都登录好了", |window, cx| {
        gone(window, cx)
            && host(window, 0) == "2 个工具"
            && host(window, 1) == "2 个工具"
            && !shown(window, "mcp-login-all")
            && ready(window, ("mcp-host-logout", 1usize))
    })
    .await;
    assert_eq!(kept(&ui, "notes").unwrap().signed, Some(Signed::In));

    // 退出那台的，这台的还在；清单上这台能用，也给「登录…」
    click(cx, handle, ("mcp-host-logout", 1usize));
    until(cx, handle, "只退了那台", |window, _| {
        host(window, 1) == "需要登录" && host(window, 0) == "2 个工具"
    })
    .await;
    assert_eq!(kept(&ui, "notes").unwrap().signed, Some(Signed::In));
    let there: Board = serde_json::from_str(&server.kuai(&["api", "mcp.list", "{}"])).unwrap();
    assert_eq!(there.servers[0].signed, None);
    click(cx, handle, "mcp-back");
    until(cx, handle, "清单上", |window, _| {
        label(window, ("mcp-state", 0usize)) == "2 个工具" && ready(window, ("mcp-act", 0usize))
    })
    .await;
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

/// 替身的 MCP 目录：没搜的分两页；搜 `web` 有一个，搜 `down` 的在 `over` 之前答不了，别的都没有。
fn registry(over: Arc<Mutex<bool>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut first = String::new();
            let _ = reader.read_line(&mut first);
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 2 {
                line.clear();
            }
            let has = |part: &str| first.contains(part);
            let http = |name: &str, path: &str| {
                let url = format!("http://127.0.0.1:9/{path}");
                json!({ "server": { "name": name,
                    "remotes": [{ "type": "streamable-http", "url": url }] } })
            };
            let (list, next) = match () {
                _ if has("search=") && has("web") => (vec![http("me/web", "mcp")], None),
                _ if has("search=") && has("down") => (vec![http("me/down", "down")], None),
                _ if has("search=") => (Vec::new(), None),
                _ if has("cursor=p2") => (vec![http("me/last", "last")], None),
                _ => {
                    let pg = json!({ "server": { "name": "me/pg", "title": "PG", "remotes": [{
                        "type": "streamable-http", "url": "http://127.0.0.1:9/pg",
                        "headers": [{ "name": "X-Team", "isRequired": true, "description": "Where" }],
                    }] } });
                    let net = json!({ "server": { "name": "me/net", "websiteUrl": "https://net.test/",
                        "packages": [{ "registryType": "nuget", "transport": { "type": "stdio" } }] } });
                    (vec![pg, net, http("me/web", "mcp")], Some("p2"))
                }
            };
            let body = json!({ "servers": list, "metadata": { "nextCursor": next } }).to_string();
            let status = match has("down") && !*over.lock().unwrap() {
                true => "500 Internal Server Error",
                false if has("/v0.1/servers") => "200 OK",
                false => "404 Not Found",
            };
            let length = body.len();
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}",
            );
        }
    });
    format!("http://{at}")
}

#[gpui_kit::test]
async fn 按来源分_一页一页列_搜到的_没有的_没读到的(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.own_home();
    offline(&mut ui);
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    let over = Arc::new(Mutex::new(false));
    quiet(&ui);
    let base = registry(over.clone());
    source(&ui, &base);
    ui.kuai(&["mcp", "add", "--name", "web", "http://127.0.0.1:9/mcp"]);
    open(cx, handle, &ws);
    until(cx, handle, "同步来的也读到了", |window, _| {
        label(window, ("mcp-row", 0usize)) == "web" && ready(window, "mcp-add")
    })
    .await;
    click(cx, handle, "mcp-add");
    // 目录没搜不列，只有「常用」
    let title = ("shelf-title", 0usize);
    until(cx, handle, "全部、目录、常用", |window, _| {
        label(window, ("shelf-tab", 0usize)) == "全部"
            && shown(window, ("shelf-tab", 2usize))
            && label(window, title) == "常用"
    })
    .await;

    // 点到目录：列出头一页，露出来的末尾接着取下一页
    tap(cx, handle, "shelf-tab", base.trim_start_matches("http://")).await;
    until(cx, handle, "两页都有了", |window, _| {
        label(window, ("shelf-row", 0usize)) == "PG" && shown(window, ("shelf-row", 3usize))
    })
    .await;
    // 能添加的、不能自动添加的给网页、加过的
    let (add, site) = (("shelf-add", 0usize), ("shelf-site", 1usize));
    in_window(cx, handle, |window, _| {
        assert!(
            ready(window, add) && ready(window, site),
            "{}",
            dump(window)
        );
        assert_eq!(label(window, ("shelf-has", 1usize)), "不能自动添加");
        assert_eq!(label(window, ("shelf-has", 2usize)), "已添加");
    });
    click(cx, handle, site);
    assert_eq!(cx.opened_url().as_deref(), Some("https://net.test/"));

    // 搜：没有的说一句；没读到的写原因，能重试
    click(cx, handle, "mcp-find");
    in_window(cx, handle, |window, cx| window.input("zz-none", cx));
    until(cx, handle, "没有", |window, _| {
        label(window, "shelf-empty") == "未找到匹配的内容"
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.press("secondary-a", cx);
        window.input("down", cx);
    });
    until(cx, handle, "没读到", |window, _| {
        label(window, ("shelf-note", 0usize)).starts_with("读取失败：")
            && ready(window, ("shelf-again", 0usize))
    })
    .await;
    *over.lock().unwrap() = true;
    click(cx, handle, ("shelf-again", 0usize));
    until(cx, handle, "重试读到了", |window, _| {
        ready(window, ("shelf-add", 0usize)) && !shown(window, ("shelf-again", 0usize))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click("mcp-find", cx);
        window.press("secondary-a", cx);
        window.press("backspace", cx);
    });
    until(cx, handle, "清空了，照旧那几行", |window, _| {
        shown(window, ("shelf-row", 3usize)) && ready(window, add)
    })
    .await;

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
