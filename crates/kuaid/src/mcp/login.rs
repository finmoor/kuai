//! 登录要登录的服务：规则在 [`fr_core::oauth`]，这里发请求、存令牌。
//!
//! - 浏览器开在用户手边的那台上，回调的网址由那一端交回来（[`Hub::login_done`]）；`state`、PKCE 的 `verifier`
//!   不出这台主机。只认发起它的那条连接，一次有效。
//! - 令牌和密钥存在一起，认着地址；不同步，每台主机各登各的：很多服务续一次就换一对，两台共用会互相挤掉。
//! - 续期、退出、重新登录排队（[`Hub::token`]）：拿到锁先重读，前面的刚续过就用新的。
//! - 每个地址都必须是 https（本机除外），不跟跳转。

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::mcp::{self as api, Checked, End, Kind, Server};
use fr_core::oauth::{self, Issuer, Resource, Tokens};
use fr_core::protocol::ErrorCode;
use fr_core::tf;
use fr_plugin::curl::{self, Answer, Ask};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use super::http::{self, To};
use super::{Hub, Ready, gone, refuse};
use crate::sync::LockExt as _;

/// 令牌存成这个名字的密钥
pub(super) const LOGIN: &str = "@login";
/// 开始以后多久内要登录完
const PATIENCE: Duration = Duration::from_secs(600);
/// 一个请求最多等多久
const SLOW: Duration = Duration::from_secs(20);
const MOST: usize = 1 << 20;
/// 快到期（秒）就续
const EARLY: u64 = 60;

/// 开始了、等着回调的。
struct Pending {
    server: String,
    target: String,
    conn: u64,
    redirect: String,
    state: String,
    verifier: String,
    resource: String,
    issuer: Issuer,
    client: Client,
    until: Instant,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Client {
    id: String,
    secret: String,
    /// 密钥放在请求头里（不然放在表单里）
    basic: bool,
}

/// 存着的一次登录。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Login {
    access: String,
    refresh: String,
    /// 什么时候到期（Unix 秒）；不知道的是 0
    until: u64,
    token_endpoint: String,
    revocation_endpoint: String,
    resource: String,
    client: Client,
    /// 续不了了，要重新登录
    expired: bool,
}

impl Login {
    fn take(&mut self, tokens: Tokens) {
        self.until = match tokens.lasts {
            0 => 0,
            lasts => now() + lasts,
        };
        self.access = tokens.access;
        if !tokens.refresh.is_empty() {
            self.refresh = tokens.refresh;
        }
        self.expired = false;
    }

    /// 还有 `left` 秒以上才到期。
    fn lasts(&self, left: u64) -> bool {
        self.until == 0 || self.until > now() + left
    }
}

fn now() -> u64 {
    fr_core::store::now_ms() / 1000
}

#[derive(Default)]
pub(super) struct Logins {
    pending: Mutex<BTreeMap<String, Pending>>,
    /// 一个服务一把：续期、退出排队
    turns: Mutex<BTreeMap<String, Arc<Mutex<()>>>>,
    /// 替网页收着的回调
    callbacks: Mutex<BTreeMap<String, Hearing>>,
}

struct Hearing {
    /// 有人在等了的是 None
    told: Option<mpsc::Receiver<String>>,
    stop: fr_core::callback::Stop,
    until: Instant,
}

impl Logins {
    /// 在这台上替网页收回调。
    pub(super) fn listen(&self) -> Result<api::Callback> {
        let listening = fr_core::callback::listen()?;
        let redirect = listening.redirect();
        let wait = fr_core::askpass::random_token();
        let (tell, told) = mpsc::channel();
        let hearing = Hearing {
            told: Some(told),
            stop: listening.stopper(),
            until: Instant::now() + PATIENCE,
        };
        let mut callbacks = self.callbacks.locked();
        callbacks.retain(|_, one| one.until > Instant::now());
        callbacks.insert(wait.clone(), hearing);
        std::thread::spawn(move || {
            if let Some(url) = listening.wait(PATIENCE) {
                let _ = tell.send(url);
            }
        });
        Ok(api::Callback { redirect, wait })
    }

    /// 等回调来；等不到、不等了的是空的。
    pub(super) fn heard(&self, wait: &str) -> String {
        let told = (self.callbacks.locked().get_mut(wait)).and_then(|one| one.told.take());
        let Some(told) = told else {
            return String::new();
        };
        let url = told.recv().unwrap_or_default();
        self.callbacks.locked().remove(wait);
        url
    }

    /// 不等了：端口马上让出来。
    pub(super) fn stop(&self, wait: &str) {
        if let Some(one) = self.callbacks.locked().remove(wait) {
            one.stop.stop();
        }
    }

    fn turn(&self, id: &str) -> Arc<Mutex<()>> {
        self.turns
            .locked()
            .entry(id.to_string())
            .or_default()
            .clone()
    }
}

/// 令牌接口没给令牌。
enum Bad {
    /// 它不认这份授权了
    Over(String),
    /// 别的原因，以后可能又行
    Other(String),
}

impl Bad {
    fn why(self) -> String {
        match self {
            Bad::Over(why) | Bad::Other(why) => why,
        }
    }
}

fn host_of(url: &str) -> String {
    let origin = api::origin(url).unwrap_or_default();
    origin.split("://").nth(1).unwrap_or_default().to_string()
}

/// 发一次。地址不安全的不发。
fn request(url: &str, headers: &[(&str, &str)], body: Option<&str>) -> Result<Answer, String> {
    if !oauth::is_safe(url) {
        return Err(tf!("{url} 不是 https 地址", url));
    }
    let ask = Ask {
        url,
        host: &host_of(url),
        headers,
        body,
        limit: SLOW,
        most: MOST,
    };
    curl::send(&ask).map_err(|err| err.said())
}

/// 取一份说明；没有的是 None。
fn read<T: DeserializeOwned>(url: &str) -> Result<Option<T>, String> {
    let version = ("MCP-Protocol-Version", super::check::PROTOCOL);
    let got = request(url, &[("Accept", "application/json"), version], None)?;
    let found = (200..300).contains(&got.status);
    Ok(found
        .then(|| serde_json::from_slice(&got.body).ok())
        .flatten())
}

/// 服务 `url` 归谁授权、要什么权限。`asked` 是 401 时说的；`open`：不登录也能连，没说在哪登录的回 None。
fn discover(
    url: &str,
    asked: &BTreeMap<String, String>,
    open: bool,
) -> Result<Option<(Issuer, String, String)>, String> {
    let mut places: Vec<String> = Vec::new();
    places.extend(asked.get("resource_metadata").cloned());
    places.extend(oauth::resource_places(url));
    let mut resource: Option<Resource> = None;
    for place in places {
        resource = read::<Resource>(&place)?.filter(|one| !one.authorization_servers.is_empty());
        if resource.is_some() {
            break;
        }
    }
    // 说的是别的服务：令牌会被拿去别处用
    if (resource.as_ref()).is_some_and(|one| !one.covers(url)) {
        return Err(tr("服务器的授权信息与此地址不符").into());
    }
    let there = resource.is_some();
    if open && !there {
        return Ok(None);
    }
    let resource = resource.unwrap_or_default();
    let base = match resource.authorization_servers.first() {
        Some(base) => base.clone(),
        None => api::origin(url).unwrap_or_default(),
    };
    let same = |a: &str, b: &str| a.trim_end_matches('/') == b.trim_end_matches('/');
    let mut issuer = None;
    for place in oauth::server_places(&base) {
        let found = read::<Issuer>(&place)?;
        issuer = found.filter(|one| !one.token_endpoint.is_empty() && same(&one.issuer, &base));
        if issuer.is_some() {
            break;
        }
    }
    let issuer = match issuer {
        Some(issuer) => issuer,
        // 早先的规范：没有说明的，几个地址是固定的
        None if !there => Issuer::usual(&base),
        None => return Err(tf!("{host} 没有提供授权信息", host = host_of(&base))),
    };
    if !issuer.usable() {
        return Err(tf!("不支持 {host} 的登录方式", host = host_of(&base)));
    }
    let scope = oauth::scope(asked.get("scope").map(String::as_str), &resource, &issuer);
    let resource = match resource.resource.is_empty() {
        true => url.split('#').next().unwrap_or(url).to_string(),
        false => resource.resource,
    };
    Ok(Some((issuer, scope, resource)))
}

/// 向授权服务器注册一个客户端；它不收的是 None。
fn register(issuer: &Issuer, redirect: &str, scope: &str) -> Result<Option<Client>, String> {
    if issuer.registration_endpoint.is_empty() {
        return Ok(None);
    }
    // 没有密钥的最合适：装在用户电脑上的程序守不住密钥。有的服务器不收，照它收的
    let methods = &issuer.token_endpoint_auth_methods_supported;
    let takes = |method: &&str| methods.is_empty() || methods.iter().any(|one| one == method);
    let known = ["none", "client_secret_post", "client_secret_basic"];
    let method = known.into_iter().find(takes).unwrap_or("none");
    let mut ask = json!({
        "client_name": "Kuai",
        "client_uri": "https://github.com/finmoor/kuai",
        "redirect_uris": [redirect],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": method,
        "application_type": "native",
    });
    if !scope.is_empty() {
        ask["scope"] = scope.into();
    }
    let accept = [("Accept", "application/json")];
    let got = request(
        &issuer.registration_endpoint,
        &accept,
        Some(&ask.to_string()),
    )?;
    let made: Value = serde_json::from_slice(&got.body).unwrap_or_default();
    let text = |name: &str| made[name].as_str().unwrap_or_default().to_string();
    let id = text("client_id");
    if !(200..300).contains(&got.status) || id.is_empty() {
        return Ok(None);
    }
    let given = text("token_endpoint_auth_method");
    let method = match given.is_empty() {
        true => method,
        false => given.as_str(),
    };
    Ok(Some(Client {
        id,
        secret: text("client_secret"),
        basic: method == "client_secret_basic",
    }))
}

/// 问令牌接口要。
fn exchange(endpoint: &str, client: &Client, fields: &[(&str, &str)]) -> Result<Tokens, Bad> {
    let mut fields = fields.to_vec();
    fields.push(("client_id", &client.id));
    let basic = client.basic && !client.secret.is_empty();
    if !basic {
        fields.push(("client_secret", &client.secret));
    }
    let pair = format!(
        "{}:{}",
        oauth::encode(&client.id),
        oauth::encode(&client.secret)
    );
    let basic = basic.then(|| format!("Basic {}", fr_core::b64::encode(pair.as_bytes())));
    let mut headers = vec![
        ("Accept", "application/json"),
        ("Content-Type", "application/x-www-form-urlencoded"),
    ];
    headers.extend(basic.as_deref().map(|basic| ("Authorization", basic)));
    let got = request(endpoint, &headers, Some(&oauth::form(&fields))).map_err(Bad::Other)?;
    oauth::tokens(got.status, &got.body).map_err(|(error, said)| match error.as_str() {
        "invalid_grant" | "invalid_client" | "unauthorized_client" => Bad::Over(said),
        _ => Bad::Other(said),
    })
}

impl Hub {
    fn login_of(&self, server: &Server) -> Option<Login> {
        let text = self.secret_in(&self.values(), server, LOGIN)?;
        serde_json::from_str(&text).ok()
    }

    fn put_login(&self, server: &Server, login: &Login) -> Result<()> {
        self.put_secret(server, LOGIN, &serde_json::to_string(login)?)
    }

    /// 登录过没有、还用不用得了。
    pub(super) fn signed(&self, server: &Server) -> Option<api::Signed> {
        if server.is_cmd() {
            return None;
        }
        Some(match self.login_of(server)?.expired {
            true => api::Signed::Expired,
            false => api::Signed::In,
        })
    }

    fn url_server(&self, id: &str) -> Result<(Ready, String)> {
        let one = (self.all().into_iter())
            .find(|one| one.server.id == id && one.asked.is_none())
            .ok_or_else(gone)?;
        let failed = |why| refuse(ErrorCode::Failed, why);
        match self.filled(&one).map_err(failed)?.kind {
            Kind::Url { url, .. } => Ok((one, url)),
            Kind::Cmd { .. } => Err(gone()),
        }
    }

    /// `mcp.login`：问好去哪登录，回要打开的网址。
    pub fn login(&self, ask: &api::Login, conn: u64) -> Result<api::Logging> {
        let failed = |why: String| refuse(ErrorCode::Failed, why);
        let (one, url) = self.url_server(&ask.id)?;
        let to = To {
            url: url.clone(),
            headers: Vec::new(),
        };
        let hello = super::check::hello(1);
        let probe = http::send(
            &to,
            ("", ""),
            &hello,
            Some(SLOW),
            &mut |_| {},
            &mut |_, _| {},
        );
        let probe = probe.map_err(failed)?;
        let open = (200..300).contains(&probe.status);
        let asked = oauth::challenge(&probe.asks);
        let found = discover(&url, &asked, open).map_err(failed)?;
        let Some((issuer, scope, resource)) = found else {
            return Err(failed(tr("此服务无需登录").into()));
        };
        let host = host_of(&issuer.authorization_endpoint);
        let set = one.server.client.as_ref();
        // 用户登记的回调地址只有这一个
        let redirect = match set {
            Some(_) => oauth::redirect(oauth::PORT),
            None => ask.redirect.clone(),
        };
        let client = match set {
            Some(set) => {
                let methods = &issuer.token_endpoint_auth_methods_supported;
                let posts = methods.iter().any(|one| one == "client_secret_post");
                let secret = self.secret_in(&self.values(), &one.server, api::CLIENT_SECRET);
                if set.secret && secret.is_none() {
                    let name = tr("客户端密钥");
                    return Err(failed(tf!("缺少密钥 {name}", name)));
                }
                Some(Client {
                    id: set.id.clone(),
                    secret: secret.unwrap_or_default(),
                    basic: !posts,
                })
            }
            None => register(&issuer, &redirect, &scope).map_err(failed)?,
        };
        let Some(client) = client else {
            return Ok(api::Logging {
                host,
                needs_client: true,
                ..api::Logging::default()
            });
        };
        let secret = || {
            super::launch::secret_token()
                .ok_or_else(|| refuse(ErrorCode::Failed, tr("无法生成随机数")))
        };
        let (login, state, verifier) = (secret()?, secret()?, secret()?);
        let challenge = oauth::pkce(&verifier);
        let url = oauth::authorize(
            &issuer.authorization_endpoint,
            &[
                ("response_type", "code"),
                ("client_id", &client.id),
                ("redirect_uri", &redirect),
                ("code_challenge", &challenge),
                ("code_challenge_method", "S256"),
                ("state", &state),
                ("scope", &scope),
                ("resource", &resource),
            ],
        );
        let mut pending = self.logins.pending.locked();
        pending.retain(|_, one| one.until > Instant::now());
        pending.insert(
            login.clone(),
            Pending {
                target: one.server.target(),
                server: one.server.id,
                conn,
                redirect: redirect.clone(),
                state,
                verifier,
                resource,
                issuer,
                client,
                until: Instant::now() + PATIENCE,
            },
        );
        Ok(api::Logging {
            login,
            url,
            host,
            needs_client: false,
            paste: redirect != ask.redirect,
        })
    }

    /// `mcp.login.finish`：浏览器跳回来的网址，或者用户从地址栏里粘贴的。
    pub fn login_done(&self, ask: &api::LoginEnd, conn: u64) -> Result<()> {
        let failed = |why: String| refuse(ErrorCode::Failed, why);
        let back = oauth::back(&ask.url)
            .ok_or_else(|| refuse(ErrorCode::BadRequest, tr("网址中没有登录结果")))?;
        let one = {
            let mut pending = self.logins.pending.locked();
            let ours = (pending.get(&ask.login))
                .filter(|one| one.conn == conn && one.until > Instant::now())
                .ok_or_else(|| failed(tr("登录已超时，请重新开始").into()))?;
            // 别的一次登录的：这一次接着等
            if ours.state != back.state {
                return Err(refuse(ErrorCode::BadRequest, tr("网址不属于这次登录")));
            }
            pending.remove(&ask.login).ok_or_else(gone)?
        };
        let host = host_of(&one.issuer.authorization_endpoint);
        let same = back.iss.trim_end_matches('/') == one.issuer.issuer.trim_end_matches('/');
        let must = one.issuer.authorization_response_iss_parameter_supported;
        if (must || !back.iss.is_empty()) && !same {
            return Err(failed(tr("网址不属于这次登录").into()));
        }
        if let Some(why) = back.error {
            return Err(failed(tf!("{host} 未完成登录：{why}", host, why)));
        }
        let fields = [
            ("grant_type", "authorization_code"),
            ("code", back.code.as_str()),
            ("redirect_uri", &one.redirect),
            ("code_verifier", &one.verifier),
            ("resource", &one.resource),
        ];
        let tokens = exchange(&one.issuer.token_endpoint, &one.client, &fields)
            .map_err(|bad| failed(tf!("{host} 未完成登录：{why}", host, why = bad.why())))?;
        let (ready, _) = self.url_server(&one.server)?;
        if ready.server.target() != one.target {
            return Err(refuse(ErrorCode::Conflict, tr("内容已变化，请重新查看")));
        }
        let mut login = Login {
            token_endpoint: one.issuer.token_endpoint,
            revocation_endpoint: one.issuer.revocation_endpoint,
            resource: one.resource,
            client: one.client,
            ..Login::default()
        };
        login.take(tokens);
        {
            let turn = self.logins.turn(&one.server);
            let _turn = turn.locked();
            self.put_login(&ready.server, &login)?;
        }
        self.check(std::slice::from_ref(&one.server));
        Ok(())
    }

    /// `mcp.logout`：先从这里删掉，再请服务器作废（做不到的不管）。
    pub fn logout(&self, id: &str) -> Result<()> {
        let one = (self.all().into_iter()).find(|one| one.server.id == id);
        let server = one.ok_or_else(gone)?.server;
        let login = {
            let turn = self.logins.turn(id);
            let _turn = turn.locked();
            let login = self.login_of(&server);
            self.drop_named(&server, &[LOGIN]);
            login
        };
        if let Some(login) = login.filter(|one| !one.revocation_endpoint.is_empty()) {
            let token = match login.refresh.is_empty() {
                true => ("access_token", login.access.as_str()),
                false => ("refresh_token", login.refresh.as_str()),
            };
            let fields = [("token", token.1), ("token_type_hint", token.0)];
            let _ = exchange(&login.revocation_endpoint, &login.client, &fields);
        }
        self.check(&[id.to_string()]);
        Ok(())
    }

    /// 现在能用的令牌：快到期的先续。没登录的是 None。`spent`：刚用过、服务器不认的那个，不再给它。
    pub(super) fn token(
        &self,
        server: &Server,
        spent: Option<&str>,
    ) -> Result<Option<String>, String> {
        let over = || Err(tr("登录已过期，请在 Kuai 中重新登录").to_string());
        let good = |login: &Login| login.lasts(EARLY) && spent != Some(login.access.as_str());
        let Some(login) = self.login_of(server) else {
            return Ok(None);
        };
        if login.expired {
            return over();
        }
        if good(&login) {
            return Ok(Some(login.access));
        }
        let turn = self.logins.turn(&server.id);
        let _turn = turn.locked();
        // 排在前面的可能刚续过、退出了
        let Some(mut login) = self.login_of(server) else {
            return Ok(None);
        };
        if login.expired {
            return over();
        }
        if good(&login) {
            return Ok(Some(login.access));
        }
        let renewed = match login.refresh.is_empty() {
            true => Err(Bad::Over(String::new())),
            false => exchange(
                &login.token_endpoint,
                &login.client,
                &[
                    ("grant_type", "refresh_token"),
                    ("refresh_token", &login.refresh),
                    ("resource", &login.resource),
                ],
            ),
        };
        match renewed {
            Ok(tokens) => {
                login.take(tokens);
                // 换过的续期令牌只有这一份：存不下也先用着
                if let Err(err) = self.put_login(server, &login) {
                    crate::daemon::log(&format!("Could not save the login: {err:#}"));
                }
                Ok(Some(login.access))
            }
            Err(Bad::Over(_)) => {
                login.expired = true;
                let _ = self.put_login(server, &login);
                let at = fr_core::store::now_ms() / 1000;
                self.note(vec![(
                    server,
                    Checked {
                        at,
                        end: End::Login,
                    },
                )]);
                over()
            }
            // 续不上，手上的还没到期就接着用
            Err(Bad::Other(_)) if spent.is_none() && login.lasts(0) => Ok(Some(login.access)),
            Err(Bad::Other(why)) => Err(why),
        }
    }
}
