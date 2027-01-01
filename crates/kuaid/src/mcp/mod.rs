//! MCP 服务的清单（[`fr_core::mcp`]，`mcp.*`）：加一次，由 Kuai 启动的各家 AI 程序都带上。
//!
//! - 清单在 `~/.kuai/mcp.json`（[`Kept`]）；密钥在凭据管理器或 `mcp-secrets.json`，认着给谁用
//!   （[`Server::target`]）：地址、命令改了，原来的值不再用。
//! - 会话带哪些、怎么带：[`launch`]。[`crate::carry`] 起程序以前来问。
//! - 有密钥的服务写进程序配置的是 `kuai mcp run <编号>`（[`run`]），拿着凭条回来要；网址型的由常驻进程代发
//!   （[`http`]），令牌不出常驻进程。
//! - 各家自己配的只看（[`own`]），导入时才动；要写程序自己配置文件的（Antigravity）先问人（[`owned`]）。
//! - 会话里的 AI 能加（`kuai mcp add`），但要人允许才生效；改、删、开关只能人来（[`Hub::asker`]）。

pub mod boxed;
mod check;
mod http;
pub mod launch;
mod login;
mod own;
mod owned;
mod renew;
pub mod run;
mod sync;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::lack::{Lack, Why};
use fr_core::mcp::{self as api, Asked, Board, Checked, End, Kind, Row, Save, Server, method as m};
use fr_core::preset::Preset;
use fr_core::program::Program;
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::tf;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::keyring::{Kepts, Keyring};
use crate::native::Native;
use crate::native::carry::Offered;
use crate::private::{self, Stored};
use crate::projects::Projects;
use crate::sync::LockExt as _;

pub use launch::attach;
pub use owned::ours;

const RING: Keyring = Keyring::new("kuai:mcp:");

/// 存盘的。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    servers: Vec<One>,
    /// 插件提供的（`<插件>/<编号>`）怎么开关
    plugins: BTreeMap<String, Choice>,
    /// 同意往它的配置文件里写的程序
    agreed: BTreeSet<String>,
    /// 上次检查的结果，和检查的是哪一版
    checked: BTreeMap<String, (String, Checked)>,
    /// 在程序的后台服务里登记过的名字（[`launch`]）
    wired: BTreeSet<String>,
    /// 留在各程序自己的配置里的
    #[serde(skip_serializing_if = "Vec::is_empty")]
    stays: Vec<Stays>,
    /// 从各程序的配置里移过来的，按编号：以前在哪。又出现了要说一声
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    came: BTreeMap<String, api::Stay>,
}

/// 留在原处的一个：只记在哪，内容每次去读。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Stays {
    id: String,
    at: api::Stay,
    #[serde(flatten)]
    choice: Choice,
}

impl Kept {
    fn ranges(&mut self) -> impl Iterator<Item = &mut Option<Vec<String>>> {
        let servers = self.servers.iter_mut().map(|one| &mut one.server.only);
        let stays = self.stays.iter_mut().map(|one| &mut one.choice.only);
        (servers.chain(stays)).chain(self.plugins.values_mut().map(|one| &mut one.only))
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct One {
    #[serde(flatten)]
    server: Server,
    /// AI 加的，还没人允许
    #[serde(default, skip_serializing_if = "Option::is_none")]
    asked: Option<Asked>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Choice {
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    off: BTreeSet<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    only: Option<Vec<String>>,
}

/// 清单要问别处的。
pub struct Around {
    /// 各家程序的配置在哪个主目录下
    pub home: String,
    pub presets: Box<dyn Fn() -> Vec<Preset> + Send + Sync>,
    /// 这个终端还在不在
    pub alive: Box<dyn Fn(&str) -> bool + Send + Sync>,
    /// 清单变了：同步给别的主机
    pub changed: Box<dyn Fn() + Send + Sync>,
    /// 给运行环境里的听着一个套接字（[`boxed::listen`]）：启动的目录、凭条
    pub boxed: Box<dyn Fn(&std::path::Path, String) -> std::io::Result<()> + Send + Sync>,
    /// 一个服务要登录、要重新登录（编号、名称）：说给订阅的插件
    pub login: Box<dyn Fn(&str, &str) + Send + Sync>,
    /// 这个目录的项目开没开记忆（[`crate::memory`]）；不给目录是有没有哪个项目开着
    pub memory: Box<dyn Fn(Option<&str>, &str) -> bool + Send + Sync>,
}

pub struct Hub {
    root: PathBuf,
    kept: Mutex<Stored<Kept>>,
    /// 写密钥的文件时拿着
    safe: Mutex<()>,
    native: Native,
    around: Around,
    launches: launch::Launches,
    projects: Arc<Projects>,
    logins: login::Logins,
    latest: renew::Latest,
}

/// 谁发来的请求。
#[derive(Debug, Clone, Copy, Default)]
pub struct From {
    pub conn: u64,
    /// 直接连上来的那个进程
    pub pid: Option<u32>,
}

/// 一个能带的服务，不分是谁加的。
#[derive(Debug, Clone, Default)]
struct Ready {
    server: Server,
    asked: Option<Asked>,
    /// 插件提供的
    offered: Option<Offered>,
    missing: Vec<String>,
    /// 留在各程序自己的配置里的：在哪，和那里写着的密钥
    stay: Option<(api::Stay, BTreeMap<String, String>)>,
}

impl Ready {
    /// 能带给会话：没人允许的、原来的配置里没有了的不带。
    fn usable(&self) -> bool {
        self.asked.is_none() && self.stay.as_ref().is_none_or(|(at, _)| !at.gone)
    }
}

static HUB: OnceLock<Arc<Hub>> = OnceLock::new();

/// 常驻进程里只有一份；命令行、单元测试里没有。
pub fn hub() -> Option<&'static Arc<Hub>> {
    HUB.get()
}

/// `mcp.*`（不含 [`m::SEND`]）。
pub fn answer(method: &str, params: Value, from: From) -> Result<Value> {
    let hub = hub().ok_or_else(|| refuse(ErrorCode::Unsupported, tr("不支持的方法")))?;
    if method == m::OPEN {
        let ask = serde_json::from_value(params)
            .map_err(|err| refuse(ErrorCode::BadRequest, tf!("参数无效：{err}", err = err)))?;
        let mut opened = hub.open(&ask, None)?;
        match &mut opened.kind {
            // 网址型的由这里代发：地址、请求头不给出去
            Kind::Url { url, .. } => {
                url.clear();
                opened.env.clear();
            }
            Kind::Cmd { .. } => {
                let own = opened.env.clone().into_iter().collect();
                opened.proxied = crate::proxy::cover(own).into_iter().collect();
            }
        }
        return Ok(serde_json::to_value(opened)?);
    }
    let said = hub.request(method, params, from);
    if matches!(method, m::LIST | m::CHECK) {
        renew::look(hub);
    }
    said
}

/// `mcp.send`：替凭条说的那次启动发一条，收到的一条条交给 `each`；`hold` 拿到断开它的把手。
pub fn send(
    params: Value,
    hold: &mut dyn FnMut(fr_core::exec::Killer),
    each: &mut dyn FnMut(api::Sent),
) -> Result<Value> {
    let ask: api::Send = serde_json::from_value(params)
        .map_err(|err| refuse(ErrorCode::BadRequest, tf!("参数无效：{err}", err = err)))?;
    let hub = hub().ok_or_else(|| refuse(ErrorCode::Unsupported, tr("不支持的方法")))?;
    let open = api::Open {
        ticket: ask.ticket,
        id: ask.id,
    };
    let failed = |why| refuse(ErrorCode::Failed, why);
    let mut spent: Option<String> = None;
    let got = loop {
        let opened = hub.open(&open, spent.as_deref())?;
        let Kind::Url { url, .. } = opened.kind else {
            return Err(gone());
        };
        let to = http::To {
            url,
            headers: opened.env.into_iter().collect(),
        };
        let place = (&*ask.session, &*ask.version);
        let got = http::send(
            &to,
            place,
            &ask.message,
            None,
            hold,
            &mut |message, session| {
                each(api::Sent {
                    message,
                    session: session.to_string(),
                    status: None,
                });
            },
        )
        .map_err(failed)?;
        // 令牌提前作废了：换一个再发一次，没收下的消息不会做两遍
        let used = opened
            .token
            .filter(|_| got.status == 401 && spent.is_none());
        match used {
            Some(token) => spent = Some(token),
            None => break got,
        }
    };
    Ok(serde_json::to_value(api::Sent {
        message: Value::Null,
        session: got.session,
        status: Some(got.status),
    })?)
}

/// 常驻进程启动时设。
pub fn install(hub: Arc<Hub>) {
    if HUB.set(hub.clone()).is_ok() {
        hub.start();
        renew::look(&hub);
    }
}

fn refuse(code: ErrorCode, said: impl Into<String>) -> anyhow::Error {
    ApiError::new(code, said).into()
}

fn gone() -> anyhow::Error {
    refuse(ErrorCode::NotFound, tr("没有这个 MCP 服务"))
}

fn by_person() -> anyhow::Error {
    refuse(ErrorCode::Unsupported, tr("请在 Kuai 中操作"))
}

impl Hub {
    pub fn new(root: PathBuf, native: Native, around: Around, projects: Arc<Projects>) -> Arc<Hub> {
        let mut kept: Stored<Kept> = Stored::open(root.join("mcp.json"));
        let mut now = kept.get().clone();
        // 3.6.0-preview.4 以前存的是地址、目录
        let old: Vec<&mut String> = now
            .ranges()
            .flatten()
            .flatten()
            .filter(|key| key.contains(':'))
            .collect();
        if !old.is_empty() {
            for key in old {
                *key = api::digest_of(key)[..12].to_string();
            }
            kept.apply(|kept| *kept = now);
        }
        Arc::new(Hub {
            kept: Mutex::new(kept),
            safe: Mutex::default(),
            launches: launch::Launches::load(&root),
            projects,
            logins: Default::default(),
            latest: Default::default(),
            root,
            native,
            around,
        })
    }

    /// `mcp.*`（不含 [`m::OPEN`]、[`m::SEND`]）。会话里的 AI 由连上来的进程认出来。
    pub fn request(&self, method: &str, params: Value, from: From) -> Result<Value> {
        fn read<T: serde::de::DeserializeOwned>(params: Value) -> Result<T> {
            serde_json::from_value(params)
                .map_err(|err| refuse(ErrorCode::BadRequest, tf!("参数无效：{err}", err = err)))
        }
        let asker = || from.pid.and_then(|pid| self.asker(pid));
        let person = || match asker() {
            Some(_) => Err(by_person()),
            None => Ok(()),
        };
        match method {
            m::LIST => {}
            m::SAVE => self.save(read(params)?, asker())?,
            m::CHECK => {
                let ask: api::Check = read(params)?;
                self.check(&ask.ids);
            }
            m::SWITCH => {
                person()?;
                let ask: api::Switch = read(params)?;
                self.choose(&ask.id, |off, _| match ask.on {
                    true => drop(off.remove(&ask.program)),
                    false => drop(off.insert(ask.program.clone())),
                })?;
            }
            m::RANGE => {
                person()?;
                let ask: api::Range = read(params)?;
                if ask.only.as_ref().is_some_and(Vec::is_empty) {
                    return Err(refuse(ErrorCode::BadRequest, tr("请至少选择一个项目")));
                }
                self.choose(&ask.id, |_, only| *only = ask.only.clone())?;
            }
            m::ALLOW => {
                person()?;
                self.allow(&read(params)?)?;
            }
            m::REMOVE => {
                person()?;
                self.remove(params["id"].as_str().unwrap_or_default())?;
            }
            m::RENEW => {
                person()?;
                self.renew(&read(params)?)?;
            }
            m::AGREE => {
                person()?;
                let ask: api::Agree = read(params)?;
                self.kept.locked().change(|kept| match ask.on {
                    true => kept.agreed.insert(ask.program.clone()),
                    false => kept.agreed.remove(&ask.program),
                })?;
                self.write_files();
            }
            m::ADOPT | m::DROP => {
                person()?;
                let ask = read(params)?;
                let done = match method {
                    m::ADOPT => self.adopt(&ask)?,
                    _ => self.drop_own(&ask),
                };
                let board = self.board();
                return Ok(serde_json::to_value(api::Adopted { board, done })?);
            }
            m::MEND => {
                person()?;
                self.mend(&read(params)?)?;
            }
            m::LOGIN => {
                person()?;
                let made = self.login(&read(params)?, from.conn)?;
                return Ok(serde_json::to_value(made)?);
            }
            m::LOGIN_DONE => {
                person()?;
                self.login_done(&read(params)?, from.conn)?;
            }
            m::LOGOUT => {
                person()?;
                self.logout(params["id"].as_str().unwrap_or_default())?;
            }
            m::CALLBACK => {
                person()?;
                return Ok(serde_json::to_value(self.logins.listen()?)?);
            }
            m::CALLBACK_WAIT => {
                let wait = params["wait"].as_str().unwrap_or_default();
                return Ok(json!({ "url": self.logins.heard(wait) }));
            }
            m::CALLBACK_STOP => {
                (self.logins).stop(params["wait"].as_str().unwrap_or_default());
                return Ok(json!({}));
            }
            _ => return Err(refuse(ErrorCode::Unsupported, tr("不支持的方法"))),
        }
        Ok(serde_json::to_value(self.board())?)
    }

    /// 清单里的和插件带来的，还没允许的也在里面。
    fn all(&self) -> Vec<Ready> {
        let kept = self.kept.locked().get().clone();
        let values = self.values();
        let mut all: Vec<Ready> = (kept.servers.into_iter())
            .map(|one| Ready {
                // 客户端密钥登录时才用
                missing: (one.server.secrets())
                    .filter(|var| *var != api::CLIENT_SECRET)
                    .filter(|var| self.secret_in(&values, &one.server, var).is_none())
                    .map(str::to_string)
                    .collect(),
                server: one.server,
                asked: one.asked,
                offered: None,
                stay: None,
            })
            .collect();
        all.extend(self.native.mcp_offers().into_iter().map(|offered| {
            let id = format!("{}/{}", offered.plugin, offered.id);
            let choice = kept.plugins.get(&id).cloned().unwrap_or_default();
            Ready {
                server: Server {
                    id,
                    name: offered.name.clone(),
                    kind: offered.kind.clone(),
                    vars: Vec::new(),
                    client: None,
                    off: choice.off,
                    only: choice.only,
                    from: None,
                },
                asked: None,
                missing: offered.missing.clone(),
                offered: Some(offered),
                stay: None,
            }
        }));
        // 留在原处的照那份配置现在的内容
        let mut found: BTreeMap<String, Vec<own::Found>> = BTreeMap::new();
        all.extend(kept.stays.into_iter().map(|one| {
            let list = (found.entry(one.at.program.clone()))
                .or_insert_with(|| own::everywhere(self, &one.at.program));
            let here = |found: &&own::Found| {
                found.name() == one.at.name && own::shown(self, &found.path) == one.at.path
            };
            let now = list.iter().find(here).cloned();
            let at = api::Stay {
                gone: now.is_none(),
                off: now.as_ref().is_some_and(|now| now.off),
                ..one.at
            };
            let entry = now.map(|now| now.entry).unwrap_or_default();
            Ready {
                server: Server {
                    id: one.id,
                    name: at.name.clone(),
                    off: one.choice.off,
                    only: one.choice.only,
                    ..entry.server
                },
                stay: Some((at, entry.secrets)),
                ..Ready::default()
            }
        }));
        all
    }

    /// 清单、记忆能带给的各家程序。
    pub fn seats(&self) -> Vec<api::Seat> {
        let presets = (self.around.presets)();
        let agreed = self.kept.locked().get().agreed.clone();
        (Program::all())
            .filter_map(|program| {
                let there = self.native.has_program(program, &presets);
                launch::seat(program, &self.native.carrier(program.id), there, &agreed)
            })
            .collect()
    }

    /// 这台上找不到要运行的命令的服务（编号）。由插件提供的算在插件那里。
    pub fn lacks(&self, path: &str) -> Vec<(String, Lack)> {
        let lack = |one: &One| {
            let api::Kind::Cmd { command, .. } = &one.server.kind else {
                return None;
            };
            let file = crate::launch_env::expand_home(command);
            let file = file.as_deref().unwrap_or(command);
            let found = fr_plugin::program::find(file, std::ffi::OsStr::new(path));
            (found.is_none()).then(|| (one.server.id.clone(), Lack::new(Why::Command, command)))
        };
        let servers = self.kept.locked().get().servers.clone();
        (servers.iter().filter(|one| one.asked.is_none()))
            .filter_map(lack)
            .collect()
    }

    pub fn board(&self) -> Board {
        let kept = self.kept.locked().get().clone();
        let programs = self.seats();
        let mut own: Vec<_> = (programs.iter())
            .flat_map(|seat| own::listed(self, &seat.id))
            .collect();
        for one in &mut own {
            one.kept = kept.stays.iter().any(|stay| {
                (&stay.at.program, &stay.at.name, &stay.at.path)
                    == (&one.program, &one.name, &one.path)
            });
        }
        let all = self.all();
        let mut projects: Vec<api::Project> =
            self.projects.known().into_iter().map(Into::into).collect();
        // 范围里选着、这台上没有的，说得出名称
        let view = self.projects.view();
        for id in all.iter().flat_map(|one| one.server.only.iter().flatten()) {
            if !projects.iter().any(|one| one.is(id))
                && let Some(project) = view.find(id)
            {
                projects.push(project.into());
            }
        }
        let servers = (all.into_iter())
            .map(|one| {
                // 移走了，又写回去了
                let back = (kept.came.get(&one.server.id))
                    .filter(|came| {
                        (own.iter()).any(|own| {
                            (&own.program, &own.path) == (&came.program, &came.path)
                                && own.name == came.name
                        })
                    })
                    .map_or(String::new(), |came| came.path.clone());
                let digest = one.server.digest();
                let checked = (kept.checked.get(&one.server.id))
                    .filter(|(of, _)| *of == digest_of_run(&one.server))
                    .map(|(_, checked)| checked.clone());
                let shadowed = (own.iter())
                    .filter(|own| {
                        !own.off && api::same_name(&own.name, &api::wire_name(&one.server))
                    })
                    .map(|own| own.program.clone())
                    .collect::<BTreeSet<_>>();
                Row {
                    digest,
                    asked: one.asked,
                    plugin: one.offered.map_or(String::new(), |offered| offered.plugin),
                    missing: one.missing,
                    signed: self.signed(&one.server),
                    shadowed: shadowed.into_iter().collect(),
                    checked,
                    back,
                    fresh: self.fresh(&one.server).map(|(_, fresh)| fresh),
                    stay: one.stay.map(|(at, _)| at),
                    server: one.server,
                }
            })
            .collect();
        Board {
            servers,
            own,
            programs,
            projects,
        }
    }

    /// 有没有哪个服务的范围选着项目 `id`。
    pub fn uses(&self, id: &str) -> bool {
        let mut kept = self.kept.locked().get().clone();
        let mut picked = kept.ranges().flatten().flatten();
        picked.any(|one| one == id)
    }

    // ---------- 改 ----------

    fn save(&self, save: Save, asker: Option<Asked>) -> Result<()> {
        let Save {
            mut server,
            secrets,
        } = save;
        server.name = server.name.trim().to_string();
        if let Some(wrong) = server.wrong() {
            return Err(refuse(ErrorCode::BadRequest, wrong));
        }
        for var in server.vars.iter_mut().filter(|var| var.secret) {
            var.value.clear();
        }
        // AI 只能加新的
        if asker.is_some() && !server.id.is_empty() {
            return Err(by_person());
        }
        let all = self.all();
        let taken = |one: &&Ready| {
            one.server.id != server.id
                && api::same_name(&api::wire_name(&one.server), &api::wire_name(&server))
        };
        if let Some(one) = all.iter().find(taken) {
            let name = one.server.name.as_str();
            return Err(refuse(
                ErrorCode::Conflict,
                tf!("已有名为「{name}」的 MCP 服务", name),
            ));
        }
        if server.id.is_empty() {
            let base = api::slug(&server.name, "server");
            let used = |id: &str| all.iter().any(|one| one.server.id == id);
            let mut id = base.clone();
            let mut n = 2;
            while used(&id) {
                id = format!("{base}-{n}");
                n += 1;
            }
            server.id = id;
        } else if !(all.iter())
            .any(|one| one.server.id == server.id && one.offered.is_none() && one.stay.is_none())
        {
            return Err(gone());
        }
        let given = (server.secrets())
            .filter_map(|var| Some((var, secrets.get(var).filter(|value| !value.is_empty())?)));
        let given: Vec<(String, String)> = given
            .map(|(var, value)| (var.to_string(), value.clone()))
            .collect();
        self.kept.locked().change(|kept| {
            match (kept.servers.iter_mut()).find(|one| one.server.id == server.id) {
                // 人改过的就是允许了的
                Some(one) => {
                    one.server = server.clone();
                    one.asked = None;
                }
                None => kept.servers.push(One {
                    server: server.clone(),
                    asked: asker,
                }),
            }
        })?;
        for (var, value) in given {
            self.put_secret(&server, &var, &value)?;
        }
        self.changed();
        Ok(())
    }

    /// 开关、范围：插件提供的另外记。
    fn choose(
        &self,
        id: &str,
        change: impl FnOnce(&mut BTreeSet<String>, &mut Option<Vec<String>>),
    ) -> Result<()> {
        let offered = || {
            (self.native.mcp_offers().iter())
                .any(|offered| format!("{}/{}", offered.plugin, offered.id) == id)
        };
        let plugin = id.contains('/') && offered();
        let found = self.kept.locked().change(|kept| {
            if plugin {
                let one = kept.plugins.entry(id.to_string()).or_default();
                change(&mut one.off, &mut one.only);
                return true;
            }
            match (kept.servers.iter_mut()).find(|one| one.server.id == id) {
                Some(one) => {
                    change(&mut one.server.off, &mut one.server.only);
                    true
                }
                None => match (kept.stays.iter_mut()).find(|one| one.id == id) {
                    Some(one) => {
                        change(&mut one.choice.off, &mut one.choice.only);
                        true
                    }
                    None => false,
                },
            }
        })?;
        if !found {
            return Err(gone());
        }
        self.changed();
        Ok(())
    }

    fn allow(&self, ask: &api::Allow) -> Result<()> {
        let done = self.kept.locked().change(|kept| {
            let one = (kept.servers.iter_mut()).find(|one| one.server.id == ask.id)?;
            let same = one.server.digest() == ask.digest;
            if same {
                one.asked = None;
            }
            Some(same)
        })?;
        match done {
            None => Err(gone()),
            Some(false) => Err(refuse(ErrorCode::Conflict, tr("内容已变化，请重新查看"))),
            Some(true) => {
                self.changed();
                Ok(())
            }
        }
    }

    fn remove(&self, id: &str) -> Result<()> {
        let stayed = self.kept.locked().change(|kept| {
            let before = kept.stays.len();
            kept.stays.retain(|one| one.id != id);
            before != kept.stays.len()
        })?;
        if stayed {
            self.changed();
            return Ok(());
        }
        let gone_one = self.kept.locked().change(|kept| {
            let at = (kept.servers.iter()).position(|one| one.server.id == id)?;
            kept.checked.remove(id);
            kept.came.remove(id);
            Some(kept.servers.remove(at).server)
        })?;
        let server = gone_one.ok_or_else(gone)?;
        self.drop_secrets(&server);
        self.changed();
        Ok(())
    }

    /// 记忆开了、关了：程序的配置文件跟着改。
    pub fn refresh(&self) {
        self.write_files();
    }

    /// 清单变了：程序的配置文件跟着改，告诉别的主机。
    fn changed(&self) {
        self.write_files();
        (self.around.changed)();
    }

    // ---------- 密钥 ----------

    fn secrets_file(&self) -> PathBuf {
        self.root.join("mcp-secrets.json")
    }

    fn values(&self) -> Kepts {
        private::load(&self.secrets_file())
    }

    fn put_secret(&self, server: &Server, var: &str, value: &str) -> Result<()> {
        let _safe = self.safe.locked();
        let file = self.secrets_file();
        let mut all: Kepts = private::read(&file)?;
        let name = format!("{}/{var}", server.id);
        let about = (server.name.as_str(), &*server.target());
        match RING.put(&mut all, &name, about, value) {
            true => crate::keyring::save(&file, &all),
            false => Ok(()),
        }
    }

    /// 存着、又是给现在这个地方用的。
    fn secret_in(&self, all: &Kepts, server: &Server, var: &str) -> Option<String> {
        let name = format!("{}/{var}", server.id);
        let target = server.target();
        let stored = RING.stored(&name).unwrap_or_default();
        let found = (stored.into_iter())
            .find(|one| one.binding.as_deref() == Some(&target))
            .map(|one| one.secret);
        found.or_else(|| match all.get(&name)? {
            crate::keyring::Kept::Bound { secret, binding } if *binding == target => {
                Some(secret.clone())
            }
            _ => None,
        })
    }

    fn drop_secrets(&self, server: &Server) {
        let mut names: Vec<&str> = server.secrets().collect();
        names.push(login::LOGIN);
        self.drop_named(server, &names);
    }

    fn drop_named(&self, server: &Server, names: &[&str]) {
        let _safe = self.safe.locked();
        let file = self.secrets_file();
        let Ok(mut all) = private::read::<Kepts>(&file) else {
            return;
        };
        let mut changed = false;
        for var in names {
            let name = format!("{}/{var}", server.id);
            let _ = RING.forget(&name);
            changed |= all.remove(&name).is_some();
        }
        if changed && let Err(err) = crate::keyring::save(&file, &all) {
            crate::daemon::log(&format!("{err:#}"));
        }
    }

    /// 启动、连接 `one` 真正要用的，登录着的带上令牌。`spent`：刚用过、服务器不认的那个。
    fn resolve(&self, one: &Ready, spent: Option<&str>) -> Result<api::Opened, String> {
        let mut opened = self.filled(one)?;
        let header = "Authorization";
        let given = opened
            .env
            .keys()
            .any(|name| name.eq_ignore_ascii_case(header));
        if matches!(opened.kind, Kind::Url { .. })
            && !given
            && let Some(token) = self.token(&one.server, spent)?
        {
            opened.env.insert(header.into(), format!("Bearer {token}"));
            opened.token = Some(token);
        }
        Ok(opened)
    }

    /// 变量代好：`${名称}` 换成它自己的变量，没有的换成主机上的环境变量。缺什么是 Err（给人看的）。
    fn filled(&self, one: &Ready) -> Result<api::Opened, String> {
        if let Some(var) = one.missing.first() {
            return Err(tf!("缺少密钥 {name}", name = var));
        }
        if let Some(offered) = &one.offered {
            return Ok(api::Opened {
                name: one.server.name.clone(),
                kind: offered.kind.clone(),
                env: offered.env.clone(),
                dir: offered.dir.clone(),
                ..Default::default()
            });
        }
        let values = self.values();
        let secret = |name: &str| match &one.stay {
            Some((_, given)) => given.get(name).cloned(),
            None => self.secret_in(&values, &one.server, name),
        };
        let mut known = BTreeMap::new();
        for var in &one.server.vars {
            let value = match var.secret {
                true => secret(&var.name).ok_or_else(|| tf!("缺少密钥 {name}", name = var.name))?,
                // 自己又写着别的变量的，等别的都有了再换
                false if !api::refs(&var.value).is_empty() => continue,
                false => var.value.clone(),
            };
            known.insert(var.name.as_str(), value);
        }
        let host = crate::launch_env::Env::for_command("");
        let get = |name: &str| {
            let there = known.get(name).cloned();
            there
                .or_else(|| host.get(name).map(str::to_string))
                .or_else(|| std::env::var(name).ok())
        };
        let fill = |text: &str| {
            api::expand(text, get).map_err(|name| tf!("未设置环境变量 {name}", name = name))
        };
        let mut env = BTreeMap::new();
        for var in &one.server.vars {
            let value = match known.get(var.name.as_str()) {
                Some(value) => value.clone(),
                None => fill(&var.value)?,
            };
            env.insert(var.name.clone(), format!("{}{value}", var.prefix));
        }
        let kind = match &one.server.kind {
            Kind::Cmd { command, args } => Kind::Cmd {
                command: fill(command)?,
                args: args.iter().map(|arg| fill(arg)).collect::<Result<_, _>>()?,
            },
            Kind::Url { url, sse } => Kind::Url {
                url: fill(url)?,
                sse: *sse,
            },
        };
        Ok(api::Opened {
            name: one.server.name.clone(),
            kind,
            env,
            ..Default::default()
        })
    }

    // ---------- 检查 ----------

    /// 连一次，等连完；还没允许的不连。
    fn check(&self, ids: &[String]) {
        let wanted: Vec<Ready> = (self.all().into_iter())
            .filter(Ready::usable)
            .filter(|one| ids.is_empty() || ids.contains(&one.server.id))
            .collect();
        let done: Vec<(&Server, Checked)> = std::thread::scope(|scope| {
            let jobs: Vec<_> = (wanted.iter())
                .map(|one| {
                    scope.spawn(move || {
                        let end = match self.resolve(one, None) {
                            Ok(opened) => check::run(&opened),
                            Err(_) if self.signed(&one.server) == Some(api::Signed::Expired) => {
                                End::Login
                            }
                            Err(why) => End::Failed { why },
                        };
                        let at = fr_core::store::now_ms() / 1000;
                        (&one.server, Checked { at, end })
                    })
                })
                .collect();
            jobs.into_iter().filter_map(|job| job.join().ok()).collect()
        });
        self.note(done);
    }

    /// 记下连得怎么样；要登录的告诉订阅的插件，上次就说过的不再说。
    fn note(&self, done: Vec<(&Server, Checked)>) {
        let mut wants = Vec::new();
        self.kept.locked().apply(|kept| {
            for (server, checked) in done {
                let login = checked.end == End::Login;
                let made = (digest_of_run(server), checked);
                let before = kept.checked.insert(server.id.clone(), made);
                if login && before.is_none_or(|(_, was)| was.end != End::Login) {
                    wants.push(server);
                }
            }
        });
        for server in wants {
            (self.around.login)(&server.id, &server.name);
        }
    }

    // ---------- 谁在改 ----------

    /// 进程 `pid` 是哪个会话里的 AI 程序起的；人在终端里敲的、不在会话里的是 None。不看环境变量：那是它自己能改的。
    pub fn asker(&self, pid: u32) -> Option<Asked> {
        let (program, session) = self.native.asker(pid)?;
        Some(Asked { program, session })
    }
}

/// 连得通连不通看的那几样：开关、范围变了不用重新检查。
fn digest_of_run(server: &Server) -> String {
    let bare = Server {
        id: String::new(),
        name: String::new(),
        off: BTreeSet::new(),
        only: None,
        from: None,
        ..server.clone()
    };
    bare.digest()
}

#[cfg(test)]
mod login_tests;
#[cfg(test)]
mod tests;
