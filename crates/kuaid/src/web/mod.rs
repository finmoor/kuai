//! 网页访问：kuaid 内置的网关。在 127.0.0.1 上听一个端口，给浏览器发网页（编进程序里的静态文件），
//! 登录以后把 WebSocket 接到和别的客户端一样的那套接口上（[`crate::conn::serve_web`]）。
//!
//! - **默认关**，`web.set`（命令行 `kuai web enable`、桌面端设置页）打开；开着时常驻进程不因闲置退出。
//! - **只听本机**：kuaid 不带 TLS（只能链纯 Rust 的库），密码不能在网络上明文传。别的电脑经
//!   `ssh -L` 过来，或者用户自己在前面加 HTTPS 反向代理（把它的地址填进「外部地址」）。
//! - **登录**：运行 kuaid 的这个账号的密码（[`password`]），或一次有效的登录码；登录后浏览器拿一个
//!   Cookie（[`auth`]）。只认 `Host` 是本机或外部地址的请求（挡 DNS 重绑定），改东西的请求和
//!   WebSocket 握手核对 `Origin`（挡别的网站借浏览器发请求）。
//! - **能调用的方法**有名单（[`fr_core::web::method_allowed`]）。
//! - **插件的网页**经它转给浏览器，和 Kuai 自己的页面隔开（[`views`]）。

mod auth;
mod http;
mod password;
mod views;
mod ws;

use std::collections::HashMap;
use std::io::BufReader;
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::socket::Socket;
use fr_core::tf;
use fr_core::web::{Code, Set, Status};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::conn::Shared;
use crate::sync::LockExt as _;
use auth::{Auth, Denied};
use http::{Bad, Request, Response};

include!(concat!(env!("OUT_DIR"), "/web_assets.rs"));

/// 设置的端口被占用时，往后再试这么多个
const PORT_TRIES: u16 = 10;
/// 一条连接多久不发请求就关掉（升级成 WebSocket 以后不限）
const HTTP_IDLE: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 75 });

type Hangup = Arc<dyn Fn() + Send + Sync>;
type Verify = Box<dyn Fn(&str) -> Result<bool> + Send + Sync>;

pub struct Web {
    auth: Auth,
    /// Cookie 的名字：带着这台主机的标识。Cookie 不分端口，同一台电脑上经不同端口开两台主机的
    /// 网页时不互相盖掉。头一次用到才算：机器标识没有的要新建文件，不在常驻进程一启动时就建
    cookie: OnceLock<String>,
    /// 状态文件（`workspaces.json`）在哪：机器标识和它放在一起
    store: PathBuf,
    state: Mutex<State>,
    next_live: AtomicU64,
    /// 正在看的插件的网页
    views: views::Views,
    /// 核对密码（测试里换成假的）。一次核对一个：系统那边本来就慢，不让几个浏览器一起试
    verify: Mutex<Verify>,
}

#[derive(Default)]
struct State {
    /// 正在听的端口
    listening: Option<u16>,
    /// 照哪个设置的端口听的（设置改了要重开）
    wanted: Option<u16>,
    error: Option<String>,
    /// 叫监听线程停下
    stop: Option<Arc<AtomicBool>>,
    /// 连着的 WebSocket：是哪个浏览器的、怎么挂断
    live: HashMap<u64, (String, Hangup)>,
}

/// 一个请求怎么办。
enum Outcome {
    Reply(Response),
    /// 升级成 WebSocket：哪个浏览器、握手的应答值
    Upgrade {
        browser: String,
        accept: String,
    },
    /// 转给插件开的网页
    View,
}

impl Web {
    /// `path`：设置和登录着的浏览器存在哪；`store`：状态文件（`workspaces.json`）在哪。
    pub fn new(path: PathBuf, store: PathBuf) -> Web {
        Web {
            auth: Auth::load(path),
            cookie: OnceLock::new(),
            store,
            state: Mutex::default(),
            next_live: AtomicU64::new(1),
            views: views::Views::default(),
            verify: Mutex::new(Box::new(password::verify)),
        }
    }

    fn cookie(&self) -> &str {
        self.cookie.get_or_init(|| {
            let machine = fr_core::store::machine_id(&self.store).unwrap_or_else(|err| {
                crate::daemon::log(&format!("{err:#}"));
                String::new()
            });
            let tag: String = (Sha256::digest(machine.as_bytes()).iter().take(4))
                .map(|byte| format!("{byte:02x}"))
                .collect();
            format!("kuai_{tag}")
        })
    }

    /// 密码改由 `verify` 核对（测试用）。
    #[cfg(test)]
    pub fn set_verify(&self, verify: Verify) {
        *self.verify.locked() = verify;
    }

    /// 开着：常驻进程不因闲置退出。
    pub fn enabled(&self) -> bool {
        self.auth.settings().enabled
    }

    pub fn status(&self) -> Status {
        let settings = self.auth.settings();
        let state = self.state.locked();
        let mut browsers = self.auth.browsers();
        for browser in &mut browsers {
            browser.online = state.live.values().any(|(id, _)| *id == browser.id);
        }
        Status {
            enabled: settings.enabled,
            port: settings.port,
            listening: state.listening,
            error: state.error.clone(),
            origin: settings.origin,
            user: crate::pair::user_name(),
            bundled: !ASSETS.is_empty(),
            autostart: crate::autostart::enabled().unwrap_or(false),
            browsers,
        }
    }

    /// 改设置（`web.set`），照新的开、关、换端口。打开时顺带打开开机时启动：主机重启后网页还在。
    pub fn set(shared: &Arc<Shared>, set: Set) -> Result<Status> {
        let mut set = set;
        if let Some(origin) = &set.origin {
            let origin = fr_core::web::origin_typed(origin).ok_or_else(|| {
                ApiError::new(
                    ErrorCode::BadRequest,
                    tr("外部地址须为 http:// 或 https:// 开头的地址，不含路径"),
                )
            })?;
            set.origin = Some(origin);
        }
        if set.port == Some(0) {
            return Err(
                ApiError::new(ErrorCode::BadRequest, tr("端口须为 1～65535 的整数")).into(),
            );
        }
        if let Some(port) = set.port
            && !fr_core::web::browsable(port)
        {
            let said = tf!("浏览器禁止访问端口 {port}，请换一个", port);
            return Err(ApiError::new(ErrorCode::BadRequest, said).into());
        }
        shared.web.auth.set(&set)?;
        if set.enabled == Some(true)
            && !cfg!(test)
            && !crate::dirs::isolated()
            && !crate::autostart::enabled().unwrap_or(false)
            && let Err(err) = crate::autostart::set(true)
        {
            crate::daemon::log(&format!(
                "Could not configure automatic startup when enabling web access: {err:#}"
            ));
        }
        Self::apply(shared);
        Ok(shared.web.status())
    }

    /// 出一个登录码（`web.code`）。
    pub fn code(&self) -> Result<Code> {
        if !self.enabled() {
            return Err(ApiError::new(ErrorCode::Conflict, tr("网页访问未开启")).into());
        }
        let (code, expires) = self.auth.new_code()?;
        let shown = fr_core::web::code_shown(&code);
        // 设了外部地址（经反向代理访问）用它：别的电脑、手机打开的是它，不是它们自己的 localhost
        let origin = self.auth.settings().origin;
        let url = match (origin.is_empty(), self.state.locked().listening) {
            (false, _) => format!("{}/#k={shown}", origin.trim_end_matches('/')),
            (true, Some(port)) => format!("http://localhost:{port}/#k={shown}"),
            (true, None) => String::new(),
        };
        Ok(Code {
            code: shown,
            expires,
            url,
        })
    }

    /// 移除一个浏览器（`web.revoke`），它连着的跟着断开。
    pub fn revoke(&self, id: &str) -> Result<()> {
        if !self.auth.revoke(id) {
            return Err(ApiError::new(ErrorCode::NotFound, tr("未找到此浏览器")).into());
        }
        self.cut(|browser| browser == id);
        Ok(())
    }

    /// 挂断连着的 WebSocket 里符合条件的，它们看插件网页的票作废。
    fn cut(&self, which: impl Fn(&str) -> bool) {
        self.views.revoke(&which);
        let hangups: Vec<Hangup> = (self.state.locked().live.values())
            .filter(|(browser, _)| which(browser))
            .map(|(_, hangup)| hangup.clone())
            .collect();
        for hangup in hangups {
            hangup();
        }
    }

    /// 照设置开始听、停下、换端口。常驻进程启动时、设置改了以后各做一次。
    pub fn apply(shared: &Arc<Shared>) {
        let web = &shared.web;
        let settings = web.auth.settings();
        let want = settings.enabled.then_some(settings.port);
        let mut state = web.state.locked();
        if state.wanted == want && (state.stop.is_some() || want.is_none()) {
            return;
        }
        // 停下原来的：监听线程卡在等连接上，连它一下叫醒
        if let Some(stop) = state.stop.take() {
            stop.store(true, Ordering::Relaxed);
            if let Some(port) = state.listening.take() {
                let _ = TcpStream::connect_timeout(
                    &SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
                    Duration::from_millis(500),
                );
            }
        }
        state.wanted = want;
        state.listening = None;
        state.error = None;
        let Some(port) = want else {
            drop(state);
            // 关了：连着的网页都断开
            web.cut(|_| true);
            return;
        };
        let bound = (0..PORT_TRIES)
            .filter_map(|step| port.checked_add(step))
            .filter(|port| fr_core::web::browsable(*port))
            .map(|port| TcpListener::bind((Ipv4Addr::LOCALHOST, port)))
            .find(
                |bound| !matches!(bound, Err(err) if err.kind() == std::io::ErrorKind::AddrInUse),
            );
        let listener = match bound {
            Some(Ok(listener)) => listener,
            Some(Err(err)) => {
                state.error = Some(tf!("无法监听端口 {port}：{err}", port = port, err = err));
                return;
            }
            None => {
                state.error = Some(tf!("端口 {port} 已被占用", port = port));
                return;
            }
        };
        let actual = listener.local_addr().map_or(port, |addr| addr.port());
        let stop = Arc::new(AtomicBool::new(false));
        let (for_thread, shared) = (stop.clone(), shared.clone());
        let spawned = std::thread::Builder::new()
            .name("kuaid-web".into())
            .spawn(move || accept_loop(&shared, &listener, &for_thread));
        match spawned {
            Ok(_) => {
                state.listening = Some(actual);
                state.stop = Some(stop);
                crate::daemon::log(&format!("Web access: listening on 127.0.0.1:{actual}"));
            }
            Err(err) => state.error = Some(format!("{err}")),
        }
    }

    /// 这个请求带没带登录着的浏览器的 Cookie。
    fn browser_of(&self, request: &Request) -> Option<String> {
        self.auth.check(request.cookie(self.cookie())?)
    }

    /// `Host` 是不是本机或设置的外部地址。别的名字解析到这里的（DNS 重绑定）不理。
    fn host_allowed(&self, request: &Request, origin: &str) -> bool {
        let Some(host) = request.header("host") else {
            return false;
        };
        let host = host.to_ascii_lowercase();
        let external = origin.split_once("://").map(|(_, authority)| authority);
        loopback(&host) || external == Some(host.as_str())
    }

    /// `Origin` 是不是这个网页自己：经本机地址来的要和 `Host` 一致，经反向代理来的要是外部地址。
    fn origin_allowed(&self, request: &Request, origin: &str) -> bool {
        let Some(from) = request.header("origin") else {
            return false;
        };
        let from = from.to_ascii_lowercase();
        if !origin.is_empty() && from == origin {
            return true;
        }
        (request.header("host").map(str::to_ascii_lowercase))
            .is_some_and(|host| loopback(&host) && from == format!("http://{host}"))
    }

    fn respond(&self, request: &Request) -> Outcome {
        let origin = self.auth.settings().origin;
        let get = matches!(request.method.as_str(), "GET" | "HEAD");
        if !self.host_allowed(request, &origin) {
            // 打开网页的（多是反向代理没填外部地址）：说一句怎么填；接口照旧
            let page = get && request.path != "/ws" && !request.path.starts_with("/api/");
            return Outcome::Reply(match page {
                true => text(403, &unlisted_host(request.header("host"))),
                false => text(403, "Forbidden"),
            });
        }
        if request.target.starts_with(fr_core::plugins::VIEW_PATH) {
            return Outcome::View;
        }
        match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/ws") => self.upgrade(request, &origin),
            ("GET", "/api/me") => Outcome::Reply(self.me(request)),
            ("POST", "/api/login" | "/api/logout" | "/api/me") => {
                // 改东西的请求：必须是这个网页自己发的（自定义的头别的网站带不上，`Origin` 再核一遍）
                if request.header("x-kuai") != Some("1") || !self.origin_allowed(request, &origin) {
                    return Outcome::Reply(text(403, "Forbidden"));
                }
                let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
                Outcome::Reply(match request.path.as_str() {
                    "/api/login" => self.login(request, &body, &origin),
                    "/api/logout" => self.logout(request),
                    _ => self.rename(request, &body),
                })
            }
            (_, path) if path.starts_with("/api/") || path == "/ws" => {
                Outcome::Reply(text(404, "Not Found"))
            }
            _ if get => Outcome::Reply(page(request)),
            _ => Outcome::Reply(text(405, "Method Not Allowed")),
        }
    }

    /// 登录页和网页启动时问的：登录着就回主机和浏览器的情况，没有就 401。
    fn me(&self, request: &Request) -> Response {
        let machine = fr_core::store::machine_id(&self.store).ok();
        let host = fr_core::store::load(&self.store)
            .name_on(machine.as_deref(), fr_core::pair::computer_name());
        let user = crate::pair::user_name();
        let browser = self
            .browser_of(request)
            .and_then(|id| (self.auth.browsers().into_iter()).find(|browser| browser.id == id));
        match browser {
            Some(browser) => Response::json(
                200,
                &json!({
                    "host": host,
                    "user": user,
                    "version": crate::VERSION,
                    "build": crate::build(),
                    "os": std::env::consts::OS,
                    "browser": browser,
                }),
            ),
            None => Response::json(
                401,
                &json!({ "host": host, "user": user, "wait": self.auth.locked_for() }),
            ),
        }
    }

    fn login(&self, request: &Request, body: &Value, origin: &str) -> Response {
        let agent = request.header("user-agent").unwrap_or_default();
        let granted = match (body["password"].as_str(), body["code"].as_str()) {
            (Some(password), _) => {
                let verify = self.verify.locked();
                self.auth.login_password(password, agent, &*verify)
            }
            (None, Some(code)) => self.auth.login_code(code, agent),
            (None, None) => return text(400, "Bad Request"),
        };
        match granted {
            Ok(granted) => {
                // 经 HTTPS 的反向代理来的：Cookie 只在 HTTPS 上带
                let https = request.header("x-forwarded-proto") == Some("https")
                    || (origin.starts_with("https://")
                        && request
                            .header("origin")
                            .is_some_and(|from| from.eq_ignore_ascii_case(origin)));
                let cookie = format!(
                    "{}={}; Path=/; Max-Age={}; HttpOnly; SameSite=Strict{}",
                    self.cookie(),
                    granted.token,
                    fr_core::web::SESSION_TTL,
                    if https { "; Secure" } else { "" },
                );
                crate::daemon::log(&format!("Web access: browser {} signed in", granted.id));
                Response::json(200, &json!({})).header("Set-Cookie", cookie)
            }
            Err(Denied::Wrong { left }) => Response::json(401, &json!({ "left": left })),
            Err(Denied::Locked { wait }) => Response::json(429, &json!({ "wait": wait })),
            Err(Denied::Failed(message)) => Response::json(500, &json!({ "message": message })),
        }
    }

    fn logout(&self, request: &Request) -> Response {
        if let Some(id) = self.browser_of(request) {
            self.auth.revoke(&id);
            self.cut(|browser| browser == id);
        }
        Response::json(200, &json!({})).header(
            "Set-Cookie",
            format!(
                "{}=; Path=/; Max-Age=0; HttpOnly; SameSite=Strict",
                self.cookie()
            ),
        )
    }

    fn rename(&self, request: &Request, body: &Value) -> Response {
        let Some(id) = self.browser_of(request) else {
            return text(401, "Unauthorized");
        };
        self.auth
            .rename(&id, body["name"].as_str().unwrap_or_default());
        Response::json(200, &json!({}))
    }

    fn upgrade(&self, request: &Request, origin: &str) -> Outcome {
        let websocket = request.header_has("connection", "upgrade")
            && request.header_has("upgrade", "websocket")
            && request.header("sec-websocket-version") == Some("13");
        let Some(key) = request.header("sec-websocket-key").filter(|_| websocket) else {
            return Outcome::Reply(text(426, "Upgrade Required").header("Upgrade", "websocket"));
        };
        // 浏览器里别的网站也能发起 WebSocket，Cookie 照带：只认这个网页自己发起的
        if !self.origin_allowed(request, origin) {
            return Outcome::Reply(text(403, "Forbidden"));
        }
        match self.browser_of(request) {
            Some(browser) => Outcome::Upgrade {
                browser,
                accept: ws::accept_key(key),
            },
            None => Outcome::Reply(text(401, "Unauthorized")),
        }
    }
}

/// `plugin.view.ticket`：`browser` 这个浏览器要看插件的一个网页。
pub fn ticket(
    shared: &Arc<Shared>,
    browser: Option<&str>,
    ask: &fr_core::plugins::TicketAsk,
) -> Result<fr_core::plugins::Ticket> {
    let browser =
        browser.ok_or_else(|| ApiError::new(ErrorCode::BadRequest, tr("此操作仅适用于网页端")))?;
    views::ticket(shared, browser, ask)
}

/// `web.*`：设置、登录码、移除浏览器。只有本机通道、经 ssh 来的客户端调得到（网页自己调不到）。
pub fn request(shared: &Arc<Shared>, request: &fr_core::protocol::Request) -> Result<Value> {
    use fr_core::protocol::method as m;
    let web = &shared.web;
    Ok(match request.method.as_str() {
        m::WEB_GET => serde_json::to_value(web.status())?,
        m::WEB_SET => {
            let set: Set = serde_json::from_value(request.params.clone()).map_err(|err| {
                ApiError::new(ErrorCode::BadRequest, tf!("参数无效：{err}", err = err))
            })?;
            serde_json::to_value(Web::set(shared, set)?)?
        }
        m::WEB_CODE => serde_json::to_value(web.code()?)?,
        _ => {
            let id = request.params["id"].as_str().unwrap_or_default();
            web.revoke(id)?;
            json!({})
        }
    })
}

/// `Host` 是不是本机的写法（端口不限）。
fn loopback(host: &str) -> bool {
    let name = match host.strip_prefix('[') {
        // [::1]:5824
        Some(rest) => rest.split_once(']').map(|(name, _)| name),
        None => host.split(':').next(),
    };
    matches!(name, Some("localhost" | "127.0.0.1" | "::1"))
}

/// `Host` 不是本机也不是外部地址时给打开网页的人看的：经反向代理来的要在主机上填外部地址。
fn unlisted_host(host: Option<&str>) -> String {
    let host = host
        .filter(|host| {
            !host.is_empty()
                && (host.chars()).all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c))
        })
        .unwrap_or("kuai.example.com");
    fr_core::tf!(
        "未登记的地址。经反向代理访问时，请在主机上运行：kuai web enable --origin https://{host}",
        host
    )
    .to_string()
}

fn text(status: u16, body: &str) -> Response {
    Response::new(status)
        .header("Content-Type", "text/plain; charset=utf-8")
        .header("Cache-Control", "no-store")
        .body(body.as_bytes().to_vec())
}

/// 编进来的静态文件里叫 `name` 的：内容、是不是 gzip 压过的（打包时压好的存成 `.gz`）。
fn asset(name: &str) -> Option<(&'static [u8], bool)> {
    let find = |name: &str| {
        (ASSETS.iter())
            .find(|(path, _)| *path == name)
            .map(|(_, bytes)| *bytes)
    };
    find(name)
        .map(|bytes| (bytes, false))
        .or_else(|| find(&format!("{name}.gz")).map(|bytes| (bytes, true)))
}

fn content_type(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or_default() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "webmanifest" => "application/manifest+json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "wasm" => "application/wasm",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// 静态文件。不是文件的路径都回首页（网页自己按地址显示哪一页）。
fn page(request: &Request) -> Response {
    let name = request.path.trim_start_matches('/');
    let (name, found) = match asset(name) {
        Some(found) if !name.is_empty() => (name, Some(found)),
        // 带扩展名却没有的是真的没有（旧版本的脚本、图标），不拿首页顶替
        _ if name.starts_with("assets/") || name.starts_with("pdf/") => {
            return text(404, "Not Found");
        }
        _ => ("index.html", asset("index.html")),
    };
    let Some((bytes, gzipped)) = found else {
        // 自己编的开发版没带网页
        return Response::new(200)
            .header("Content-Type", "text/html; charset=utf-8")
            .header("Cache-Control", "no-store")
            .body(MISSING.as_bytes().to_vec());
    };
    let mut response = Response::new(200)
        .header("Content-Type", content_type(name))
        .header("X-Content-Type-Options", "nosniff");
    if gzipped {
        response = response.header("Content-Encoding", "gzip");
    }
    response = match name.starts_with("assets/") || name.starts_with("pdf/assets/") {
        // 文件名里带内容的散列，可以一直存着
        true => response.header("Cache-Control", "public, max-age=31536000, immutable"),
        false => response.header("Cache-Control", "no-cache"),
    };
    if name == "index.html" {
        let host = request.header("host").unwrap_or_default();
        response = response
            // `img-src https:`：文件预览里 README 的外链图片（对话里的不自动加载，网页那边换成了链接）
            .header(
                "Content-Security-Policy",
                format!(
                    "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; \
                     style-src 'self' 'unsafe-inline'; img-src 'self' data: blob: https:; \
                     font-src 'self' data:; connect-src 'self' ws://{host} wss://{host}; \
                     frame-ancestors 'none'; base-uri 'none'; form-action 'none'"
                ),
            )
            .header("X-Frame-Options", "DENY")
            .header("Referrer-Policy", "no-referrer");
    }
    // 看 PDF 的那一页：文件是仓库里的，不一定信得过。只给自己的页面嵌，除了自带的东西什么也不连
    if name == "pdf/index.html" {
        response = response
            .header(
                "Content-Security-Policy",
                "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; \
                 style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; \
                 font-src 'self' data:; frame-ancestors 'self'; base-uri 'none'; form-action 'none'",
            )
            .header("Referrer-Policy", "no-referrer");
    }
    response.body(bytes.to_vec())
}

/// 没带网页的版本显示的那一页。
const MISSING: &str = "<!doctype html><meta charset=\"utf-8\"><title>Kuai</title>\
<body style=\"font:15px system-ui;background:#0d0d0e;color:#ececed;display:grid;place-items:center;height:100vh;margin:0\">\
<p>此版本未包含网页。<br>This build does not include the web app.</p>";

fn accept_loop(shared: &Arc<Shared>, listener: &TcpListener, stop: &AtomicBool) {
    for stream in listener.incoming() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let Ok(stream) = stream else {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        };
        let shared = shared.clone();
        let spawned = std::thread::Builder::new()
            .name("kuaid-web-conn".into())
            .spawn(move || {
                let stream = Socket::from(stream);
                serve_conn(&shared, stream.clone());
                // 别处还拿着一份的（没送完的订阅）也断开：不断的话对方以为还连着
                let _ = stream.shutdown(Shutdown::Both);
            });
        if let Err(err) = spawned {
            crate::daemon::log(&format!("Could not start thread: {err}"));
        }
    }
}

/// 去掉读写的限时。
fn unlimited(stream: &Socket) {
    let _ = stream.set_read_timeout(None);
    let _ = stream.set_write_timeout(None);
}

/// 一条连接：一个接一个地回请求，升级成 WebSocket 以后交给接口那一层，直到断开。
fn serve_conn(shared: &Arc<Shared>, stream: Socket) {
    let web = &shared.web;
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(HTTP_IDLE));
    let _ = stream.set_write_timeout(Some(HTTP_IDLE));
    let mut input = BufReader::new(stream.clone());
    let mut out = stream;
    loop {
        // 转给插件的不把体读进来：可能很大，边收边转
        let read = http::head(&mut input).and_then(|mut request| {
            if !request.target.starts_with(fr_core::plugins::VIEW_PATH) {
                http::body(&mut input, &mut request)?;
            }
            Ok(request)
        });
        let request = match read {
            Ok(request) => request,
            Err(Bad::Gone) => return,
            Err(Bad::Status(status)) => {
                let _ = text(status, "Bad Request").write(&mut out, false, false);
                return;
            }
        };
        match web.respond(&request) {
            Outcome::Reply(response) => {
                let keep = request.keep_alive();
                let head_only = request.method == "HEAD";
                if response.write(&mut out, keep, head_only).is_err() || !keep {
                    return;
                }
            }
            Outcome::View => return views::serve(shared, &request, input, out),
            Outcome::Upgrade { browser, accept } => {
                let switching = Response::new(101)
                    .header("Upgrade", "websocket")
                    .header("Connection", "Upgrade")
                    .header("Sec-WebSocket-Accept", accept);
                if switching.write(&mut out, true, false).is_err() {
                    return;
                }
                // 之后不限时：没人说话的会话可以一直连着；写不动由出站队列管（积太多就断开）
                unlimited(&out);
                let closer = out.clone();
                let hangup: Hangup = Arc::new(move || drop(closer.shutdown(Shutdown::Both)));
                let live = web.next_live.fetch_add(1, Ordering::Relaxed);
                (web.state.locked().live).insert(live, (browser.clone(), hangup.clone()));
                let sender = ws::Sender::new(out);
                let reader = ws::Reader::new(input, sender.clone());
                crate::conn::serve_web(shared, reader, sender, move || hangup(), browser);
                web.state.locked().live.remove(&live);
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests;
