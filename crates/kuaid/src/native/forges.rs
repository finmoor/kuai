//! 托管平台（`plugin.forge.*`）：仓库的远程是哪种平台、读它的合并请求和检查、创建合并请求。哪种平台怎么认、
//! 网页怎么拼见 [`fr_core::hosting`]，读和做由插件来（清单 `[[forge]]` 的 `features`）。
//!
//! 哪个主机名是哪种平台、填的接口地址存在 [`FILE`]，令牌另存（[`super::safe`]）。
//!
//! 读到的留 [`FRESH`]，几端同时问、来回切换不多问一次平台；没读成的也歇这么久（限流的歇到平台说的时候），
//! 这期间给上次读到的，连同原因。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use fr_core::forge::{
    self as api, Board, Checks, ChecksAsk, Commits, CreateAsk, Created, Draft, DraftAsk, Kind,
    ListAsk, Place, Range, RangeAsk, Request, Requests, RequestsAsk, SetAsk, Site, State, Tested,
    Trouble, Why,
};
use fr_core::form::{self, Field, Values};
use fr_core::hosting::{self, Forge, Web};
use fr_core::i18n::{self, tr};
use fr_core::offers::{Offer, What};
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::store::now_ms;
use fr_core::tf;
use fr_plugin::proto::{
    ChecksListed, ForgeChecks, ForgeCreate, ForgeRepo, ForgeRequests, ForgeTest, RequestsListed,
};
use fr_plugin::rpc::RpcError;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::caller::{self, Caller};
use super::plugins::Plugins;
use crate::private::Stored;
use crate::repo;
use crate::sync::LockExt as _;

mod sync;

pub const FILE: &str = "forges.json";
/// 读到的留多久
const FRESH: Duration = Duration::from_secs(60);
/// 最多留着多少页合并请求、多少个提交的检查，超了把旧的扔掉
const KEPT: usize = 2000;
/// 没说一页几个时
const PAGE: usize = 20;
/// 同时读几个仓库的远程
const READERS: usize = 8;

const REQUESTS: &str = "forge.requests";
const CHECKS: &str = "forge.checks";
const CREATE: &str = "forge.create";

/// 一个主机名指定的。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Config {
    forge: String,
    #[serde(default, skip_serializing_if = "Values::is_empty")]
    values: Values,
    /// 存的时候填了哪几格密码：后来找不到了的是丢了，不是用户清掉的。以前存的没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    set: Option<BTreeSet<String>>,
    /// 做它的插件连数据一起删了，填的都不在了，算没有指定。别的主机上的还留着，插件装回来由它们补
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    dropped: bool,
}

#[derive(Default)]
pub struct Forges {
    /// 改的时候拿着：令牌和 `configs` 是分开存的，一次只有一个人改，免得配错对。先拿它再拿 `configs`
    editing: Mutex<()>,
    configs: Mutex<Stored<BTreeMap<String, Config>>>,
    state: Mutex<Kept>,
}

/// 留着的，都在内存里。
#[derive(Default)]
struct Kept {
    /// 主机名 → 上次用它怎样。只是一个仓库的（[`Located::key`]）、一个仓库的一件事的（[`Located::does`]）另记
    seen: HashMap<String, Seen>,
    /// 主机名 → 它的首页（`https://git.example.com`）
    roots: HashMap<String, String>,
    /// 问的什么（[`page_key`]）→ 那一页。读的时候持着那一页自己的锁，同样的只读一次
    pages: HashMap<String, Arc<Mutex<Page>>>,
    /// `主机名/组/仓库` → 什么时候在那里创建过合并请求：在这之前读的要重新读
    made: HashMap<String, Instant>,
    /// （`主机名/组/仓库`，提交）→ 什么时候读的、它的检查
    checks: HashMap<(String, String), (Instant, Checks)>,
}

impl Kept {
    /// 记下主机名的首页，猜的不盖掉写明的。远程写成 `http://` 的公开站点（`public`）照 https 问，令牌不明文发出去。
    fn rooted(&mut self, mut web: Web, public: bool) -> Web {
        if let Some(rest) = web.base.strip_prefix("http://").filter(|_| public) {
            web.base = format!("https://{rest}");
        }
        let (host, root) = (web.host.clone(), root_of(&web));
        match web.guessed {
            true => drop(self.roots.entry(host).or_insert(root)),
            false => drop(self.roots.insert(host, root)),
        }
        web
    }
}

struct Seen {
    at: Instant,
    ms: u64,
    /// 只是试了一次登录。没登录不碍着读公开的，不用歇
    test: bool,
    message: String,
    trouble: Option<Trouble>,
}

impl Seen {
    /// 还歇着：先不再问平台。
    fn resting(&self) -> Option<Trouble> {
        let trouble = (self.trouble.as_ref()).filter(|one| !self.test || one.why != Why::Token)?;
        let resting = match trouble.retry {
            0 => self.at.elapsed() < FRESH,
            retry => now_ms() < retry,
        };
        resting.then(|| trouble.clone())
    }
}

#[derive(Default)]
struct Page {
    /// 什么时候去读的
    at: Option<Instant>,
    read: u64,
    requests: Vec<Request>,
    next: String,
}

impl Page {
    /// `made`：什么时候在这个仓库创建过合并请求。
    fn fresh(&self, made: Option<Instant>) -> bool {
        self.at
            .is_some_and(|at| at.elapsed() < FRESH && made.is_none_or(|made| at > made))
    }
}

/// 一个仓库的远程在哪。
struct Located {
    place: Place,
    web: Web,
    url: String,
    forge: Forge,
}

impl Located {
    fn repo(&self) -> ForgeRepo {
        ForgeRepo {
            web: self.web.base.clone(),
            path: self.web.path(),
            url: self.url.clone(),
        }
    }

    /// 平台上的一个仓库：留着的照它分。
    fn key(&self) -> String {
        format!("{}/{}", self.web.host, self.web.path())
    }

    /// 在这个仓库上做 `method`。
    fn does(&self, method: &str) -> String {
        format!("{}\n{method}", self.key())
    }
}

/// 没读成、没做成的一种。取消了的不是。
enum Failed {
    Trouble(Trouble, Whose),
    /// 照原来的错回：取消了、已经有了
    Other(RpcError),
}

/// 没成怪什么：先不再问的也是它。
enum Whose {
    /// 整个主机名：没登录、限流了
    Host,
    Repo,
    /// 只是这件事没有权限
    Ask,
}

fn trouble(why: Why, message: impl Into<String>) -> Trouble {
    Trouble {
        why,
        message: message.into(),
        retry: 0,
    }
}

/// 报错时：`details` 里是哪一种、什么时候再试。
fn error(trouble: &Trouble) -> ApiError {
    let code = match trouble.why {
        Why::Failed | Why::Limited => ErrorCode::Failed,
        Why::Token | Why::Expired => ErrorCode::Denied,
        Why::Nowhere | Why::Unset | Why::Plain | Why::Plugin => ErrorCode::Unsupported,
    };
    ApiError::new(code, trouble.message.clone())
        .with_details(serde_json::to_value(trouble).unwrap_or_default())
}

fn bad(message: impl Into<String>) -> anyhow::Error {
    ApiError::new(ErrorCode::BadRequest, message).into()
}

/// 用户填的主机名：整个网址也认，只要主机名和端口。
fn host_of(text: &str) -> String {
    let text = text.trim();
    let text = text.split_once("://").map_or(text, |(_, rest)| rest);
    let text = text.split('/').next().unwrap_or_default();
    let text = text.rsplit('@').next().unwrap_or_default();
    text.to_ascii_lowercase()
}

/// 远程地址里的账号密码不给插件。
fn without_login(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let (authority, path) = match rest.find('/') {
        Some(at) => rest.split_at(at),
        None => (rest, ""),
    };
    let user = match authority.rsplit_once('@') {
        // ssh 的用户名不是秘密，没有它地址就不对了
        Some((login, host)) if scheme.contains("ssh") => {
            let user = login.split(':').next().unwrap_or_default();
            return format!("{scheme}://{user}@{host}{path}");
        }
        Some((_, host)) => host,
        None => authority,
    };
    format!("{scheme}://{user}{path}")
}

/// 网页地址的 `协议://主机名`。
fn root_of(web: &Web) -> String {
    let scheme = web.base.split("://").next().unwrap_or("https");
    format!("{scheme}://{}", web.host)
}

fn page_key(at: &Located, ask: &RequestsAsk, limit: usize) -> String {
    let state = ask.state.map_or("", State::id);
    format!(
        "{}\n{}\n{state}\n{limit}\n{}",
        at.key(),
        ask.branch,
        ask.page
    )
}

/// 平台 `插件/编号` 是哪个插件的；自带的是空的。
fn plugin_of(forge: &str) -> &str {
    forge.split_once('/').map_or("", |(name, _)| name)
}

/// 令牌存在插件的哪一份里。
fn safe_id(host: &str) -> String {
    format!("forge/{host}")
}

impl Forges {
    pub fn load(&self, root: &std::path::Path) {
        *self.configs.locked() = Stored::open(root.join(FILE));
    }

    /// 指定过的：主机名 → 平台的编号，报给各端。
    pub fn picked(&self) -> BTreeMap<String, String> {
        (self.configs.locked().get().iter())
            .filter(|(_, config)| !config.dropped)
            .map(|(host, config)| (host.clone(), config.forge.clone()))
            .collect()
    }

    /// 插件变了：读过的、出过的错都不算数了。
    pub fn changed(&self) {
        let mut state = self.state.locked();
        state.seen.clear();
        state.pages.clear();
        state.checks.clear();
    }

    /// 插件 `name` 连数据一起删了：指定给它的不要了（[`Config::dropped`]，记账时没有别的主机可补的才去掉）。
    pub fn dropped(&self, name: &str) {
        let _editing = self.editing.locked();
        let mut configs = self.configs.locked();
        let its = |one: &Config| plugin_of(&one.forge) == name && !one.dropped;
        if configs.get().values().any(its) {
            configs.apply(|all| {
                for one in all.values_mut().filter(|one| its(one)) {
                    *one = Config {
                        forge: std::mem::take(&mut one.forge),
                        dropped: true,
                        ..Config::default()
                    };
                }
            });
        }
    }

    fn config(&self, host: &str) -> Option<Config> {
        let config = self.configs.locked().get().get(host).cloned();
        config.filter(|config| !config.dropped)
    }

    /// 一个主机名的忘掉：重新填了、删了。
    fn forget(&self, host: &str) {
        let mut state = self.state.locked();
        let inside = |key: &str| {
            (key.strip_prefix(host)).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        state.seen.retain(|key, _| !inside(key));
        state.pages.retain(|key, _| !inside(key));
        state.checks.retain(|(key, _), _| !inside(key));
    }

    /// 记下 `key` 这一次怎样。`message`：登录的是谁，试登录时才有。
    fn note(&self, key: &str, message: Option<&str>, trouble: Option<Trouble>) {
        let mut state = self.state.locked();
        let old = state.seen.remove(key);
        let test = message.is_some();
        let message = match (message, old) {
            (Some(message), _) => message.to_string(),
            (None, Some(old)) => old.message,
            (None, None) => String::new(),
        };
        let seen = Seen {
            at: Instant::now(),
            ms: now_ms(),
            test,
            message,
            trouble,
        };
        state.seen.insert(key.to_string(), seen);
    }

    /// 在这个仓库上做 `method`，还歇着的原因。
    fn resting(&self, at: &Located, method: &str) -> Option<Trouble> {
        let state = self.state.locked();
        [at.web.host.clone(), at.key(), at.does(method)]
            .iter()
            .find_map(|key| state.seen.get(key)?.resting())
    }
}

/// 清单里要填的几样；自带的没有。
fn fields_of(offers: &[Offer], forge: &Forge) -> Vec<Field> {
    (offers.iter())
        .find(|offer| {
            offer.plugin == forge.plugin
                && offer.id == forge.id
                && matches!(offer.what, What::Forge(_))
        })
        .map_or(Vec::new(), |offer| offer.fields.clone())
}

impl Plugins {
    /// 主机名 `host` 上填的（密码类的也在），和要填的几样。
    fn forge_values(&self, host: &str, forge: &Forge) -> (Vec<Field>, Values) {
        let fields = fields_of(&self.offers(), forge);
        let kept = self.forges.config(host).unwrap_or_default().values;
        let values = self.whole(&forge.plugin, &safe_id(host), &fields, &kept);
        (fields, values)
    }

    /// 做不了 `feature` 的原因；做得了是 None。
    fn forge_unable(&self, host: &str, forge: Option<&Forge>, feature: &str) -> Option<Trouble> {
        let Some(forge) = forge else {
            let said = tf!("未指定 {host} 使用的托管平台", host);
            return Some(trouble(Why::Unset, said));
        };
        if forge.does(feature) {
            return None;
        }
        let picked = self.forges.config(host).unwrap_or_default().forge;
        let name = plugin_of(&picked);
        if !name.is_empty() && name != forge.plugin {
            let said = tf!("插件「{name}」未安装或未启用", name);
            return Some(trouble(Why::Plugin, said));
        }
        let said = match forge.plugin.as_str() {
            "" if forge.id == hosting::OTHER => tr("此平台仅支持打开网页").to_string(),
            "" => tf!("支持 {name} 的插件未安装或未启用", name = forge.label()),
            name => tf!("插件「{name}」不支持此操作", name),
        };
        Some(trouble(Why::Plain, said))
    }

    /// 仓库 `repo` 的远程（空的照默认的那个）在哪、是哪种平台，能不能做 `feature`。
    fn forge_at(
        &self,
        repo: &str,
        remote: &str,
        feature: &str,
    ) -> Result<Located, (Place, Trouble)> {
        let nowhere = |remote: &str, said: String| {
            let place = Place {
                remote: remote.to_string(),
                ..Place::default()
            };
            (place, trouble(Why::Nowhere, said))
        };
        let Some((remote, url)) = repo::remote_at(repo, remote) else {
            let said = match (remote, std::path::Path::new(repo).is_dir()) {
                (_, false) => tf!("目录不存在：{path}", path = repo),
                ("", _) => tr("仓库没有远程").to_string(),
                (remote, _) => tf!("远程 {remote} 不存在", remote),
            };
            return Err(nowhere(remote, said));
        };
        let Some(web) = hosting::web(&url) else {
            let said = tf!("{remote} 不是托管平台的地址", remote = remote.as_str());
            return Err(nowhere(&remote, said));
        };
        let offers = self.offers();
        let public = hosting::public(&offers, &web.host);
        let web = self.forges.state.locked().rooted(web, public);
        let forge = hosting::forge_of(&offers, &self.forges.picked(), &web.host);
        let shown = forge.clone().unwrap_or_else(Forge::other);
        let place = Place {
            remote,
            host: web.host.clone(),
            web: web.base.clone(),
            forge: forge.as_ref().map_or(String::new(), Forge::key),
            name: forge.as_ref().map_or("", Forge::label).to_string(),
            request: shown.request().to_string(),
            features: shown.def.features.clone(),
        };
        if let Some(trouble) = self.forge_unable(&web.host, forge.as_ref(), feature) {
            return Err((place, trouble));
        }
        Ok(Located {
            place,
            web,
            url: without_login(&url),
            forge: shown,
        })
    }

    /// 问插件一件事，`ask` 收填好的值。
    fn forge_call<T: DeserializeOwned, A: Serialize>(
        &self,
        host: &str,
        forge: &Forge,
        (fields, values): (&[Field], &Values),
        method: &str,
        ask: impl FnOnce(Values) -> A,
    ) -> Result<T, Failed> {
        let done = (form::check(fields, values).map_err(RpcError::other)).and_then(|()| {
            let values = self.reveal(fields, values.clone())?;
            let running = self.get(&forge.plugin)?;
            running.hide(fields, &values);
            running.call::<T>(method, &ask(form::filled(fields, &values)))
        });
        done.map_err(|err| {
            if err.is(RpcError::CANCELLED) || err.is(RpcError::EXISTS) {
                return Failed::Other(err);
            }
            crate::daemon::log(&format!("{method} failed on {host}: {}", err.log_message()));
            let filled = (fields.iter())
                .any(|field| field.kind == form::Kind::Secret && values.contains_key(&field.id));
            let login = if filled { Why::Expired } else { Why::Token };
            let (why, retry, whose) = match (err.code, err.retry()) {
                // 没说等多久的写 0
                (_, Some(Duration::ZERO)) => (Why::Limited, 0, Whose::Host),
                (_, Some(wait)) => {
                    let until = now_ms() + wait.as_millis() as u64;
                    (Why::Limited, until, Whose::Host)
                }
                (RpcError::LOGIN, _) => (login, 0, Whose::Host),
                (RpcError::DENIED, _) => (login, 0, Whose::Ask),
                _ => (Why::Failed, 0, Whose::Repo),
            };
            let message = err.said();
            let trouble = Trouble {
                why,
                message,
                retry,
            };
            Failed::Trouble(trouble, whose)
        })
    }

    /// 同 [`Self::forge_call`]，照存着的值问一个仓库的，记下成没成：仓库自己的错（不存在）只算它的，没有权限的只算
    /// 这一件事。
    fn forge_ask<T: DeserializeOwned, A: Serialize>(
        &self,
        at: &Located,
        method: &str,
        ask: impl FnOnce(Values) -> A,
    ) -> Result<T, Failed> {
        let host = &at.web.host;
        let (fields, values) = self.forge_values(host, &at.forge);
        let done = self.forge_call(host, &at.forge, (&fields, &values), method, ask);
        match &done {
            Ok(_) => {
                self.forges.note(host, None, None);
                let mut state = self.forges.state.locked();
                state.seen.remove(&at.key());
                state.seen.remove(&at.does(method));
            }
            Err(Failed::Trouble(trouble, whose)) => {
                let key = match whose {
                    // 创建不成的，照样能读
                    _ if method == CREATE && trouble.why != Why::Limited => None,
                    Whose::Host => Some(host.clone()),
                    Whose::Repo => Some(at.key()),
                    Whose::Ask => Some(at.does(method)),
                };
                if let Some(key) = key {
                    self.forges.note(&key, None, Some(trouble.clone()));
                }
            }
            Err(Failed::Other(_)) => {}
        }
        done
    }

    /// `plugin.forge.requests`。
    pub fn forge_requests(&self, ask: &RequestsAsk) -> Result<Requests> {
        let at = match self.forge_at(&ask.repo, &ask.remote, "requests") {
            Ok(at) => at,
            Err((place, trouble)) => {
                return Ok(Requests {
                    place,
                    trouble: Some(trouble),
                    ..Requests::default()
                });
            }
        };
        let limit = match ask.limit {
            0 => PAGE,
            limit => limit.min(api::LIMIT),
        };
        let (page, made) = {
            let mut state = self.forges.state.locked();
            if state.pages.len() >= KEPT {
                // 正在读的有人拿着，不碰它的锁
                (state.pages)
                    .retain(|_, page| Arc::strong_count(page) > 1 || page.locked().fresh(None));
            }
            let page = (state.pages.entry(page_key(&at, ask, limit)).or_default()).clone();
            (page, state.made.get(&at.key()).copied())
        };
        let mut page = page.locked();
        let _quiet = quiet(ask.refresh);
        let mut trouble = None;
        if ask.refresh || !page.fresh(made) {
            trouble = (self.forges.resting(&at, REQUESTS)).filter(|_| !ask.refresh);
            if trouble.is_none() {
                let asked = Instant::now();
                let listed =
                    self.forge_ask::<RequestsListed, _>(&at, REQUESTS, |values| ForgeRequests {
                        forge: at.forge.id.clone(),
                        values,
                        repo: at.repo(),
                        branch: ask.branch.clone(),
                        state: ask.state,
                        limit,
                        page: ask.page.clone(),
                        by: Default::default(),
                    });
                match listed {
                    Ok(listed) => {
                        *page = Page {
                            at: Some(asked),
                            read: now_ms(),
                            requests: listed.requests,
                            next: listed.next,
                        }
                    }
                    Err(Failed::Trouble(why, _)) => trouble = Some(why),
                    Err(Failed::Other(err)) => return Err(cancelled(err)),
                }
            }
        }
        Ok(Requests {
            place: at.place,
            requests: page.requests.clone(),
            next: page.next.clone(),
            read: page.read,
            now: now_ms(),
            trouble,
        })
    }

    /// `plugin.forge.checks`：只问还没读过的那几个提交。
    pub fn forge_checks(&self, ask: &ChecksAsk) -> Result<Commits> {
        if ask.commits.len() > api::COMMITS {
            let most = api::COMMITS;
            return Err(bad(tf!("一次最多查询 {n} 个提交", n = most)));
        }
        let mut commits = BTreeSet::new();
        for one in &ask.commits {
            let full = repo::commit_at(&ask.repo, one).ok_or_else(|| {
                let missing = tf!("未找到提交 {id}", id = one.as_str());
                ApiError::new(ErrorCode::NotFound, missing)
            })?;
            commits.insert(full);
        }
        let at = match self.forge_at(&ask.repo, &ask.remote, "checks") {
            Ok(at) => at,
            Err((place, trouble)) => {
                return Ok(Commits {
                    place,
                    trouble: Some(trouble),
                    ..Commits::default()
                });
            }
        };
        let key = at.key();
        let mut checks = BTreeMap::new();
        let mut wanted = Vec::new();
        {
            let state = self.forges.state.locked();
            for commit in commits {
                let kept = state.checks.get(&(key.clone(), commit.clone()));
                if ask.refresh || kept.is_none_or(|(read, _)| read.elapsed() >= FRESH) {
                    wanted.push(commit.clone());
                }
                if let Some((_, kept)) = kept {
                    checks.insert(commit, kept.clone());
                }
            }
        }
        let _quiet = quiet(ask.refresh);
        let mut trouble = None;
        if !wanted.is_empty() {
            trouble = (self.forges.resting(&at, CHECKS)).filter(|_| !ask.refresh);
            if trouble.is_none() {
                let listed = self.forge_ask::<ChecksListed, _>(&at, CHECKS, |values| ForgeChecks {
                    forge: at.forge.id.clone(),
                    values,
                    repo: at.repo(),
                    commits: wanted.clone(),
                    by: Default::default(),
                });
                match listed {
                    Ok(mut listed) => {
                        let mut state = self.forges.state.locked();
                        if state.checks.len() >= KEPT {
                            state.checks.retain(|_, (read, _)| read.elapsed() < FRESH);
                        }
                        for commit in wanted {
                            // 没给的是没有检查：还没推送、平台上没有
                            let one = listed.checks.remove(&commit).unwrap_or_default();
                            checks.insert(commit.clone(), one.clone());
                            (state.checks).insert((key.clone(), commit), (Instant::now(), one));
                        }
                    }
                    Err(Failed::Trouble(why, _)) => trouble = Some(why),
                    Err(Failed::Other(err)) => return Err(cancelled(err)),
                }
            }
        }
        Ok(Commits {
            place: at.place,
            checks,
            now: now_ms(),
            trouble,
        })
    }

    /// `plugin.forge.draft`。
    pub fn forge_draft(&self, ask: &DraftAsk) -> Result<Draft> {
        let at =
            (self.forge_at(&ask.repo, &ask.remote, "create")).map_err(|(_, why)| error(&why))?;
        let remote = at.place.remote.clone();
        let draft = repo::preview_request(&ask.repo, &remote, &ask.source, &ask.target)?;
        Ok(Draft {
            place: at.place,
            ..draft
        })
    }

    /// `plugin.forge.create`。
    pub fn forge_create(&self, ask: &CreateAsk) -> Result<Created> {
        let at =
            (self.forge_at(&ask.repo, &ask.remote, "create")).map_err(|(_, why)| error(&why))?;
        let draft = repo::draft_request(&ask.repo, &at.place.remote, &ask.source, &ask.target)?;
        let (title, body) = match ask.title.trim() {
            "" if ask.body.is_empty() => (draft.title, draft.body),
            "" => (draft.title, ask.body.clone()),
            title => (title.to_string(), ask.body.clone()),
        };
        let (source, target) = (draft.source, draft.target);
        let made = self.forge_ask::<Request, _>(&at, CREATE, |values| ForgeCreate {
            forge: at.forge.id.clone(),
            values,
            repo: at.repo(),
            source: source.clone(),
            target: target.clone(),
            title,
            body,
            draft: ask.draft,
            by: Default::default(),
        });
        let request = match made {
            Ok(request) => request,
            Err(Failed::Trouble(why, _)) => return Err(error(&why).into()),
            Err(Failed::Other(err)) if err.is(RpcError::EXISTS) => {
                return Err(self.forge_exists(ask, &source, &err));
            }
            Err(Failed::Other(err)) => return Err(cancelled(err)),
        };
        (self.forges.state.locked().made).insert(at.key(), Instant::now());
        Ok(Created {
            place: at.place,
            request,
            unpushed: draft.unpushed,
        })
    }

    /// 已经有打开着的：`details` 里带上是哪一个。
    fn forge_exists(&self, ask: &CreateAsk, source: &str, err: &RpcError) -> anyhow::Error {
        let open = self.forge_requests(&RequestsAsk {
            repo: ask.repo.clone(),
            remote: ask.remote.clone(),
            branch: source.to_string(),
            state: Some(State::Open),
            refresh: true,
            ..RequestsAsk::default()
        });
        let open = open.unwrap_or_default();
        let same = |one: &&Request| ask.target.is_empty() || one.target == ask.target;
        let found = (open.requests.iter().find(same).or(open.requests.first())).cloned();
        let said = match &found {
            Some(one) => tf!(
                "已有打开的合并请求：{id} {url}",
                id = one.id.as_str(),
                url = one.url.as_str()
            ),
            None => err.said(),
        };
        ApiError::new(ErrorCode::Conflict, said)
            .with_details(serde_json::json!({ "place": open.place, "request": found }))
            .into()
    }

    /// `plugin.forge.test`：只写了主机名的照存着的，别的照正填着的（不存）。
    pub fn forge_test(&self, ask: &SetAsk) -> Result<Tested> {
        let host = host_of(&ask.host);
        let draft = !ask.forge.is_empty() || !ask.values.is_empty();
        let (forge, fields, values) = match draft {
            true => self.forge_filled(&host, ask)?,
            false => {
                let known = hosting::forge_of(&self.offers(), &self.forges.picked(), &host);
                let forge = known.clone().unwrap_or_else(Forge::other);
                let feature = forge.def.features.first();
                let feature = feature.map_or("requests", String::as_str);
                if let Some(why) = self.forge_unable(&host, known.as_ref(), feature) {
                    return Err(error(&why).into());
                }
                let (fields, values) = self.forge_values(&host, &forge);
                (forge, fields, values)
            }
        };
        if forge.def.features.is_empty() {
            let why = self.forge_unable(&host, Some(&forge), "requests");
            return Err(error(&why.unwrap_or_default()).into());
        }
        let web = (self.forges.state.locked().roots.get(&host)).cloned();
        let test = |values| ForgeTest {
            forge: forge.id.clone(),
            values,
            web: web.unwrap_or_else(|| format!("https://{host}")),
            host: host.clone(),
            by: Default::default(),
        };
        let done: Result<fr_plugin::proto::Tested, Failed> =
            self.forge_call(&host, &forge, (&fields, &values), "forge.test", test);
        let (message, why) = match done {
            Ok(done) => (done.message, None),
            Err(Failed::Trouble(why, _)) => (String::new(), Some(why)),
            Err(Failed::Other(err)) => return Err(cancelled(err)),
        };
        if !draft {
            self.forges.note(&host, Some(&message), why.clone());
        }
        match why {
            Some(why) => Err(error(&why).into()),
            None => Ok(Tested { message }),
        }
    }

    /// 正填着的合起来：哪种平台、要填的几样、填的（密码类没带来的照存着的）。
    fn forge_filled(&self, host: &str, ask: &SetAsk) -> Result<(Forge, Vec<Field>, Values)> {
        if host.is_empty() {
            return Err(bad(tr("请填写主机名")));
        }
        let offers = self.offers();
        let before = hosting::forge_of(&offers, &self.forges.picked(), host);
        let forge = match ask.forge.as_str() {
            "" => before.clone().ok_or_else(|| {
                let said = tf!("未指定 {host} 使用的托管平台", host);
                error(&trouble(Why::Unset, said))
            })?,
            key if (Forge::all(&offers).iter()).any(|one| one.key() == key || one.id == key) => {
                hosting::find(&offers, key)
            }
            key => {
                let missing = tf!("没有这种托管平台：{id}", id = key);
                return Err(ApiError::new(ErrorCode::NotFound, missing).into());
            }
        };
        let (fields, mut kept) = self.forge_values(host, &forge);
        // 换了平台的：原来填的不带过去
        if before.is_none_or(|before| before.key() != forge.key()) {
            kept.clear();
        }
        let values = form::merge(&fields, &kept, &ask.values).map_err(bad)?;
        form::check(&fields, &values).map_err(bad)?;
        self.vouch_all(&fields, &values, &kept).map_err(bad)?;
        Ok((forge, fields, values))
    }

    /// `plugin.forge.set`。
    pub fn forge_set(&self, ask: &SetAsk) -> Result<()> {
        let host = host_of(&ask.host);
        let editing = self.forges.editing.locked();
        let (forge, fields, values) = self.forge_filled(&host, ask)?;
        let failed = |err: String| ApiError::new(ErrorCode::Failed, err);
        let (what, plugin) = (safe_id(&host), forge.plugin.as_str());
        let before = self.forges.config(&host).unwrap_or_default();
        let old = plugin_of(&before.forge);
        let kept = self.whole(old, &what, &fields, &before.values);
        let set = form::public(&fields, &values).1.into_iter().collect();
        let values = match plugin {
            "" => values,
            _ => (self.put_away(plugin, &what, &fields, values)).map_err(failed)?,
        };
        let config = Config {
            forge: forge.key(),
            values,
            set: Some(set),
            dropped: false,
        };
        let saved =
            (self.forges.configs.locked()).change(|all| drop(all.insert(host.clone(), config)));
        if let Err(err) = saved {
            // 没存成：令牌也换回原来的
            match plugin {
                "" => {}
                _ if plugin == old => drop(self.put_away(plugin, &what, &fields, kept)),
                _ => self.forget(plugin, &what),
            }
            return Err(failed(format!("{err:#}")).into());
        }
        if !old.is_empty() && old != plugin {
            self.forget(old, &what);
        }
        drop(editing);
        self.forges.forget(&host);
        self.announce();
        Ok(())
    }

    /// `plugin.forge.delete`。
    pub fn forge_delete(&self, host: &str) -> Result<()> {
        let host = host_of(host);
        let editing = self.forges.editing.locked();
        let old = self.forges.config(&host).ok_or_else(|| {
            let missing = tf!("未设置 {host}", host = host.as_str());
            ApiError::new(ErrorCode::NotFound, missing)
        })?;
        (self.forges.configs.locked())
            .change(|all| drop(all.remove(&host)))
            .map_err(|err| ApiError::new(ErrorCode::Failed, format!("{err:#}")))?;
        let name = plugin_of(&old.forge);
        if !name.is_empty() {
            self.forget(name, &safe_id(&host));
        }
        drop(editing);
        self.forges.forget(&host);
        self.announce();
        Ok(())
    }

    /// 有哪些、用到了哪些。`repos`：这台主机上的仓库。
    pub fn forge_board(&self, repos: &[String]) -> Board {
        let offers = self.offers();
        let kinds = (Forge::all(&offers).iter())
            .map(|forge| Kind {
                key: forge.key(),
                name: forge.label().to_string(),
                plugin: forge.plugin.clone(),
                request: forge.request().to_string(),
                features: forge.def.features.clone(),
                fields: fields_of(&offers, forge),
            })
            .collect();
        let mut used: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (repo, webs) in remotes_of(repos) {
            for web in webs {
                let public = hosting::public(&offers, &web.host);
                let web = self.forges.state.locked().rooted(web, public);
                let repos = used.entry(web.host).or_default();
                if !repos.contains(&repo) {
                    repos.push(repo.clone());
                }
            }
        }
        let picked = self.forges.picked();
        for host in picked.keys() {
            used.entry(host.clone()).or_default();
        }
        let sites = (used.into_iter())
            .map(|(host, repos)| {
                let forge = hosting::forge_of(&offers, &picked, &host);
                let (values, set) = match &forge {
                    Some(forge) => {
                        let (fields, values) = self.forge_values(&host, forge);
                        form::public(&fields, &values)
                    }
                    None => Default::default(),
                };
                let feature = (forge.as_ref())
                    .and_then(|forge| forge.def.features.first().cloned())
                    .unwrap_or_else(|| "requests".into());
                let unable = self.forge_unable(&host, forge.as_ref(), &feature);
                let state = self.forges.state.locked();
                let seen = state.seen.get(&host);
                Site {
                    forge: forge.as_ref().map_or(String::new(), Forge::key),
                    name: forge.as_ref().map_or("", Forge::label).to_string(),
                    saved: picked.contains_key(&host),
                    values,
                    set,
                    repos,
                    message: seen.map_or(String::new(), |seen| seen.message.clone()),
                    checked: seen.map_or(0, |seen| seen.ms),
                    trouble: unable.or_else(|| seen?.trouble.clone()),
                    host,
                }
            })
            .collect();
        Board {
            kinds,
            sites,
            now: now_ms(),
        }
    }

    /// `plugin.forge.list`。
    pub fn forge_list(&self, ask: &ListAsk, repos: &[String]) -> Board {
        let board = self.forge_board(repos);
        if !ask.check {
            return board;
        }
        // 一起试，不问他
        let (lang, caller) = (i18n::lang(), caller::current().map(Caller::silent));
        std::thread::scope(|scope| {
            for site in &board.sites {
                let static_why = [Why::Unset, Why::Plain, Why::Plugin];
                if (site.trouble.as_ref()).is_some_and(|one| static_why.contains(&one.why)) {
                    continue;
                }
                let caller = caller.clone();
                scope.spawn(move || {
                    let _lang = i18n::scoped(Some(lang));
                    let _caller = caller::scoped(caller);
                    let ask = SetAsk {
                        host: site.host.clone(),
                        ..SetAsk::default()
                    };
                    let _ = self.forge_test(&ask);
                });
            }
        });
        self.forge_board(repos)
    }

    /// `plugin.forge.*`。`repos`：这台主机上的仓库，列的时候才要。
    pub fn forge_request(
        &self,
        method: &str,
        params: Value,
        repos: impl Fn() -> Vec<String>,
    ) -> Result<Value> {
        use api::method as m;
        fn read<T: DeserializeOwned>(params: Value) -> Result<T> {
            serde_json::from_value(params).map_err(|err| bad(err.to_string()))
        }
        Ok(match method {
            m::LIST => serde_json::to_value(self.forge_list(&read(params)?, &repos()))?,
            m::SET => {
                self.forge_set(&read(params)?)?;
                serde_json::to_value(self.forge_board(&repos()))?
            }
            m::DELETE => {
                self.forge_delete(params["host"].as_str().unwrap_or_default())?;
                serde_json::to_value(self.forge_board(&repos()))?
            }
            m::TEST => serde_json::to_value(self.forge_test(&read(params)?)?)?,
            m::REQUESTS => serde_json::to_value(self.forge_requests(&read(params)?)?)?,
            m::CHECKS => serde_json::to_value(self.forge_checks(&read(params)?)?)?,
            m::DRAFT => serde_json::to_value(self.forge_draft(&read(params)?)?)?,
            m::CREATE => serde_json::to_value(self.forge_create(&read(params)?)?)?,
            m::RANGE => {
                let ask: RangeAsk = read(params)?;
                let (remote, _) = repo::remote_at(&ask.repo, &ask.remote)
                    .ok_or_else(|| ApiError::not_found(tr("仓库没有远程")))?;
                let base =
                    repo::request_base(&ask.repo, &remote, &ask.target, &ask.head, ask.state)?;
                serde_json::to_value(Range { base })?
            }
            other => return Err(bad(format!("没有这个方法：{other}"))),
        })
    }
}

/// 界面自己来读的不打扰他（不请他解锁密钥来源）；他点了刷新的才问。
fn quiet(refresh: bool) -> Option<caller::Scoped> {
    (!refresh).then(|| caller::scoped(caller::current().map(Caller::silent)))
}

/// 取消了的照取消回。
fn cancelled(err: RpcError) -> anyhow::Error {
    let code = match err.is(RpcError::CANCELLED) {
        true => ErrorCode::Cancelled,
        false => ErrorCode::Failed,
    };
    ApiError::new(code, err.said()).into()
}

/// 各个仓库的远程里有网页的；读不了的没有。
fn remotes_of(repos: &[String]) -> Vec<(String, Vec<Web>)> {
    let size = repos.len().div_ceil(READERS).max(1);
    std::thread::scope(|scope| {
        let parts: Vec<_> = (repos.chunks(size))
            .map(|part| {
                scope.spawn(move || {
                    (part.iter())
                        .map(|repo| (repo.clone(), repo::webs_at(repo)))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        (parts.into_iter())
            .flat_map(|part| part.join().unwrap_or_default())
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 主机名_整个网址也认() {
        for (text, host) in [
            (" Git.Example.com ", "git.example.com"),
            (
                "https://git.example.com:8443/team/app",
                "git.example.com:8443",
            ),
            ("git@git.example.com", "git.example.com"),
            ("", ""),
        ] {
            assert_eq!(host_of(text), host, "{text}");
        }
    }

    #[test]
    fn 远程地址里的账号密码不带出去() {
        for (url, clean) in [
            (
                "https://me:s3cret@git.example.com:8443/team/app.git",
                "https://git.example.com:8443/team/app.git",
            ),
            (
                "ssh://git:x@git.example.com:22/team/app.git",
                "ssh://git@git.example.com:22/team/app.git",
            ),
            (
                "git@git.example.com:team/app.git",
                "git@git.example.com:team/app.git",
            ),
            (
                "https://git.example.com/a@b/c",
                "https://git.example.com/a@b/c",
            ),
        ] {
            assert_eq!(without_login(url), clean);
        }
    }

    #[test]
    fn 首页照远程写的_公开的站点一律_https() {
        let mut kept = Kept::default();
        let mut at = |url: &str, public| {
            let web = kept.rooted(hosting::web(url).unwrap(), public);
            (web.base, kept.roots[&web.host].clone())
        };
        let https = |host: &str| {
            (
                format!("https://{host}/team/app"),
                format!("https://{host}"),
            )
        };
        for url in ["http://github.com/team/app.git", "git@github.com:team/app"] {
            assert_eq!(at(url, true), https("github.com"), "{url}");
        }
        // 自己搭的：写明的算数，ssh 的看不出来
        let own = "git.example.com";
        let plain = "http://git.example.com/team/app".to_string();
        assert_eq!(at("git@git.example.com:team/app", false), https(own));
        assert_eq!(at(&plain, false).1, "http://git.example.com");
        assert_eq!(
            at("git@git.example.com:team/app", false).1,
            "http://git.example.com"
        );
        assert_eq!(at("https://git.example.com/team/app", false), https(own));
        assert_eq!(at(&plain, false).0, plain);
    }

    #[test]
    fn 没读成的歇一阵_限流的歇到平台说的时候() {
        let seen = |ago: u64, retry: u64| Seen {
            at: Instant::now() - Duration::from_secs(ago),
            ms: 0,
            test: false,
            message: String::new(),
            trouble: Some(Trouble {
                why: Why::Failed,
                message: "x".into(),
                retry,
            }),
        };
        assert!(seen(1, 0).resting().is_some());
        assert!(seen(61, 0).resting().is_none());
        assert!(seen(61, now_ms() + 60_000).resting().is_some());
        assert!(seen(1, now_ms().saturating_sub(1)).resting().is_none());
        // 试登录说没有令牌：公开的照样读得了
        let mut unset = seen(1, 0);
        unset.trouble.as_mut().unwrap().why = Why::Token;
        assert!(unset.resting().is_some());
        unset.test = true;
        assert!(unset.resting().is_none());
    }
}
