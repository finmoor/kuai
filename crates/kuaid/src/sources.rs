//! 主机来源：插件列出一批主机（清单的 `[[hosts]]`），叠在名单上（[`fr_core::store::Found`]）推给各端。
//! 不存盘、不同步。有客户端连着时照清单写的隔几分钟列一次；列不成的留着上次的，写明原因。
//!
//! 插件变了（[`Sources::changed`]）当场从名单上拿掉没有了的，新有的叫醒后台的线程去列。有客户端连上来
//! （[`Sources::poke`]）也叫醒它：命令行连一下就断，不能等它醒来再看有没有人连着。
//!
//! 各个来源的设置（默认用户名、默认密钥、清单里声明的几样）存在 [`FILE`]，密码类的另存（见
//! `native::safe`）。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use fr_core::form::{self, Values};
use fr_core::i18n::tr;
use fr_core::offers::Offer;
use fr_core::plugins::{HostSource, SourceAsk, SourceSet, Sources as Listed, method as m};
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::ssh::Target;
use fr_core::store::{Connect, Found, Host, Reach, Server, Store};
use fr_core::tf;
use fr_plugin::manifest::HostsDef;
use fr_plugin::proto::{HostUp, ListedHost, ListedWay};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::conn::Shared;
use crate::private::Stored;
use crate::sync::LockExt as _;

const FILE: &str = "plugin-hosts.json";
/// 多久看一次该不该列
const TICK: Duration = Duration::from_secs(5);
/// 清单没写隔多久列一次的
const EVERY: u64 = 10;
/// 一个来源最多列这么多台
const MOST: usize = 2000;
/// 名字、备注最长这么多个字
const TEXT: usize = 200;
/// 一个来源最多记这么多台的上次连接
const RECENT: usize = 100;

/// 一个来源的设置。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Config {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    user: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    key: String,
    #[serde(default, skip_serializing_if = "Values::is_empty")]
    values: Values,
    /// 列出来的主机上次连接的时刻（见 [`Found::recent`]）
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    recent: BTreeMap<String, u64>,
    /// 列出来的主机是什么系统（见 [`Host::system`]）：连接过的才有，和 `recent` 一起去留
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    systems: BTreeMap<String, String>,
}

#[derive(Default)]
pub struct Sources {
    state: Mutex<State>,
    wake: Condvar,
    /// 叠上去的时候持着：后算出来的后叠
    laying: Mutex<()>,
}

#[derive(Default)]
struct State {
    /// 各个来源的设置，存在 [`FILE`]
    configs: Stored<BTreeMap<String, Config>>,
    /// 各个来源（`插件/编号`）上次列的；停用的也留着，再启用时先给它
    last: BTreeMap<String, Last>,
    /// 各个来源列的时候持着自己的：同一时刻一个来源只列一遍，不等别的
    turns: BTreeMap<String, Arc<Mutex<()>>>,
    /// 到时候了、正在列的
    busy: BTreeSet<String>,
    /// 插件变过几次：列着的时候变了的，这一次不算数，要重列
    changes: u64,
    /// 列出来的管理的主机是哪台电脑（[`Server::machine`]），连上过的才知道
    machines: BTreeMap<String, String>,
    /// 列出来过的主机那时怎么登录：不见了又换了地址回来的，这期间输入过的密码不交给它
    logins: BTreeMap<String, String>,
    poked: bool,
}

#[derive(Default)]
struct Last {
    /// 什么时候列的；None：该重列了
    at: Option<Instant>,
    /// 上次列成的时刻（Unix 秒）；没列成过是 0
    done: u64,
    listed: Vec<ListedHost>,
    error: String,
}

/// 开始隔一阵看一遍。设置存在状态文件旁边。
pub fn start(shared: &Arc<Shared>) {
    {
        let mut state = shared.sources.state.locked();
        state.configs = Stored::open(shared.workspaces.path().with_file_name(FILE));
    }
    // 头一份名单里就写明有哪些来源、还没列出来：各端才分得清是没列还是没有了
    shared.sources.lay(shared);
    let weak = Arc::downgrade(shared);
    let spawned = std::thread::Builder::new()
        .name("host-sources".into())
        .spawn(move || run(weak));
    if let Err(err) = spawned {
        crate::daemon::log(&format!("Could not start host discovery thread: {err}"));
    }
}

fn run(weak: Weak<Shared>) {
    loop {
        let Some(shared) = weak.upgrade() else {
            return;
        };
        let poked = std::mem::take(&mut shared.sources.state.locked().poked);
        if poked || shared.has_clients() {
            look(&shared);
        }
        let state = shared.sources.state.locked();
        if !state.poked {
            let _ = shared.sources.wake.wait_timeout(state, TICK);
        }
    }
}

/// 现在的叠上去；到时候的各起一个线程列，列完再叠。
fn look(shared: &Arc<Shared>) {
    shared.sources.lay(shared);
    for (plugin, def) in shared.native.host_sources() {
        let id = format!("{plugin}/{}", def.id);
        let every = if def.every == 0 { EVERY } else { def.every };
        {
            let mut state = shared.sources.state.locked();
            let due = (state.last.get(&id).and_then(|last| last.at))
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(every * 60));
            if !due || !state.busy.insert(id.clone()) {
                continue;
            }
        }
        let shared = shared.clone();
        std::thread::spawn(move || {
            let current = shared.sources.list(&shared, &plugin, &def);
            shared.sources.state.locked().busy.remove(&id);
            shared.sources.lay(&shared);
            if !current {
                shared.sources.poke();
            }
        });
    }
}

impl Sources {
    /// 有客户端连上来了：看一遍有没有到时候的。
    pub fn poke(&self) {
        self.state.locked().poked = true;
        self.wake.notify_all();
    }

    /// 连上了列出来的主机 `id`，它是电脑 `machine`：不存盘，这次运行里记着。
    pub fn seen(&self, shared: &Shared, id: &str, machine: &str) {
        let old = (self.state.locked().machines).insert(id.to_string(), machine.to_string());
        if old.as_deref() != Some(machine) {
            self.lay(shared);
        }
    }

    /// 连上了来源 `source`（`插件/编号`）列出来的远程页的主机 `id`：记下时刻。
    pub fn touched(&self, shared: &Shared, source: &str, id: &str, at: u64) {
        self.state.locked().configs.apply(|all| {
            let config = all.entry(source.to_string()).or_default();
            let recent = &mut config.recent;
            recent.insert(id.to_string(), at);
            while recent.len() > RECENT
                && let Some((oldest, _)) = recent.iter().min_by_key(|(_, at)| **at)
            {
                let oldest = oldest.clone();
                recent.remove(&oldest);
                config.systems.remove(&oldest);
            }
        });
        self.lay(shared);
    }

    /// 来源 `source` 列出来的主机 `id` 是什么系统。
    pub fn saw_system(&self, shared: &Shared, source: &str, id: &str, system: &str) {
        self.state.locked().configs.apply(|all| {
            let config = all.entry(source.to_string()).or_default();
            (config.systems).insert(id.to_string(), system.to_string());
        });
        self.lay(shared);
    }

    /// 插件变了（启用、停用、卸载、改设置）：名单当场跟上，要列的叫醒后台的线程去列。
    pub fn changed(&self, shared: &Shared) {
        self.state.locked().changes += 1;
        self.lay(shared);
        self.poke();
    }

    /// 请插件列一遍，记下。列着的时候插件变了的是 false：要重列。
    fn list(&self, shared: &Shared, plugin: &str, def: &HostsDef) -> bool {
        let id = format!("{plugin}/{}", def.id);
        let turn = (self.state.locked().turns.entry(id.clone()).or_default()).clone();
        let _turn = turn.locked();
        let changes = self.state.locked().changes;
        self.move_secrets(shared, plugin, def);
        let kept = self.state.locked().config(&id);
        let values = form::filled(&def.fields, &whole(shared, plugin, def, &kept));
        let done = shared.native.list_hosts(plugin, def, values);
        let mut state = self.state.locked();
        let current = state.changes == changes;
        // 停用了、卸载了的不记：卸载时清掉的不能再写回来
        let sources = shared.native.host_sources();
        if !(sources.iter()).any(|(name, one)| name == plugin && one.id == def.id) {
            return current;
        }
        let last = state.last.entry(id.clone()).or_default();
        last.at = current.then(Instant::now);
        last.error = match done {
            Ok(mut listed) => {
                listed.truncate(MOST);
                last.listed = listed;
                let now = SystemTime::now().duration_since(UNIX_EPOCH);
                last.done = now.map_or(0, |now| now.as_secs());
                String::new()
            }
            Err(err) => {
                if last.error != err {
                    crate::daemon::log(&format!("Could not list hosts from source {id}: {err}"));
                }
                err
            }
        };
        current
    }

    /// 以前写在文件里的密码类搬走。
    fn move_secrets(&self, shared: &Shared, plugin: &str, def: &HostsDef) {
        let mut state = self.state.locked();
        let id = format!("{plugin}/{}", def.id);
        let mut config = state.config(&id);
        let plugins = shared.native.plugins();
        if plugins.take_in(plugin, &safe_id(def), &def.fields, &mut config.values) {
            state.configs.apply(|all| drop(all.insert(id, config)));
        }
    }

    /// 现在的叠在名单上，变了的推给各端。
    fn lay(&self, shared: &Shared) {
        let _laying = self.laying.locked();
        let store = shared.workspaces.get();
        let found = {
            let mut state = self.state.locked();
            let sources = shared.native.host_sources();
            let ids: BTreeSet<String> = (sources.iter())
                .map(|(plugin, def)| format!("{plugin}/{}", def.id))
                .collect();
            // 停用了的：再启用时先给上次的，马上重列
            for (_, last) in state.last.iter_mut().filter(|(id, _)| !ids.contains(*id)) {
                last.at = None;
            }
            let known = Known::of(shared, &store);
            (sources.iter())
                .map(|(plugin, def)| state.found(plugin, def, &known))
                .collect::<Vec<Found>>()
        };
        if store.found == found {
            return;
        }
        let (before, after) = shared.workspaces.lay_found(found);
        // 登录变了的不再交出存着的密码。不见了的不动：多半只是停用了插件，或者对面暂时没列
        let changed: Vec<String> = {
            let mut state = self.state.locked();
            (after.found.iter().flat_map(|one| &one.hosts))
                .filter_map(|host| {
                    let login = crate::sshx::secrets::current(&after, &host.id)?;
                    let was = state.logins.insert(host.id.clone(), login.clone());
                    (was.is_some_and(|was| was != login)).then(|| host.id.clone())
                })
                .collect()
        };
        shared.ssh_logins_changed(&changed);
        // 接入方式变了的、不见了的：照旧设置连着的断开
        shared.follow_servers(&before, &after);
    }

    /// `plugin.hosts.*`
    pub fn request(&self, shared: &Shared, method: &str, params: Value) -> Result<Value> {
        let bad = |err: serde_json::Error| ApiError::new(ErrorCode::BadRequest, err.to_string());
        let sources = shared.native.host_sources();
        let missing = |id: &str| {
            let message = tf!("未找到主机来源 {id}", id);
            ApiError::new(ErrorCode::NotFound, message)
        };
        let find = |id: &str| {
            (sources.iter())
                .find(|(plugin, def)| format!("{plugin}/{}", def.id) == id)
                .ok_or_else(|| missing(id))
        };
        let wanted = match method {
            m::HOSTS_CONFIGURE => {
                let ask: SourceSet = serde_json::from_value(params).map_err(bad)?;
                let (plugin, def) = find(&ask.hosts)?;
                self.configure(shared, plugin, def, &ask)?;
                ask.hosts
            }
            _ => {
                let ask: SourceAsk = serde_json::from_value(params).map_err(bad)?;
                if !ask.hosts.is_empty() {
                    find(&ask.hosts)?;
                }
                ask.hosts
            }
        };
        let picked: Vec<_> = (sources.iter())
            .filter(|(plugin, def)| wanted.is_empty() || format!("{plugin}/{}", def.id) == wanted)
            .collect();
        let relist: &[_] = if method == m::HOSTS_GET { &[] } else { &picked };
        let (lang, caller) = (fr_core::i18n::lang(), crate::native::caller::current());
        std::thread::scope(|scope| {
            for (plugin, def) in relist {
                let caller = caller.clone();
                scope.spawn(move || {
                    let _lang = fr_core::i18n::scoped(Some(lang));
                    let _caller = crate::native::caller::scoped(caller);
                    self.list(shared, plugin, def);
                });
            }
        });
        self.lay(shared);
        let store = shared.workspaces.get();
        let known = Known::of(shared, &store);
        let mut state = self.state.locked();
        let sources = (picked.iter())
            .map(|(plugin, def)| {
                let id = format!("{plugin}/{}", def.id);
                let config = state.config(&id);
                let (values, set) = form::public(&def.fields, &whole(shared, plugin, def, &config));
                let last = state.last.get(&id);
                HostSource {
                    at: last.map_or(0, |last| last.done),
                    login: signs_in(plugin, last, &config, &known),
                    found: state.found(plugin, def, &known),
                    user: config.user,
                    key: config.key,
                    fields: def.fields.clone(),
                    values,
                    set,
                }
            })
            .collect();
        Ok(serde_json::to_value(Listed { sources })?)
    }

    fn configure(
        &self,
        shared: &Shared,
        plugin: &str,
        def: &HostsDef,
        ask: &SourceSet,
    ) -> Result<()> {
        let user = ask.user.as_deref().map(str::trim);
        if user.is_some_and(|user| !user.is_empty() && !plain_user(user)) {
            return Err(ApiError::new(ErrorCode::BadRequest, tr("用户名无效")).into());
        }
        let key = ask.key.as_deref().map(str::trim);
        if let Some(key) = key.filter(|key| !key.is_empty())
            && shared.workspaces.get().key(key).is_none()
        {
            return Err(ApiError::new(ErrorCode::NotFound, tr("未找到密钥")).into());
        }
        let mut state = self.state.locked();
        let mut config = state.config(&ask.hosts);
        if let Some(user) = user {
            config.user = user.to_string();
        }
        if let Some(key) = key {
            config.key = key.to_string();
        }
        let before = whole(shared, plugin, def, &config);
        let put = |values: Values| {
            (shared.native.plugins())
                .put_away(plugin, &safe_id(def), &def.fields, values)
                .map_err(anyhow::Error::msg)
        };
        let changed = !ask.values.is_empty();
        let saved = (|| {
            if changed {
                let plugins = shared.native.plugins();
                let values = (form::merge(&def.fields, &before, &ask.values))
                    .and_then(|values| form::check(&def.fields, &values).map(|()| values))
                    .and_then(|values| {
                        plugins.vouch_all(&def.fields, &values, &before)?;
                        Ok(values)
                    })
                    .map_err(|err| ApiError::new(ErrorCode::BadRequest, err))?;
                config.values = put(values)?;
            }
            (state.configs).change(|all| drop(all.insert(ask.hosts.clone(), config)))
        })();
        if saved.is_err() && changed {
            // 没存成的整个不算：密码也换回去
            let _ = put(before);
        }
        saved?;
        Ok(())
    }

    /// 插件卸载了：它列出来的忘掉，存着的密码、口令删掉。`data`：设置也不留。
    pub fn removed(&self, shared: &Shared, plugin: &str, data: bool) {
        let prefix = format!("{plugin}/");
        {
            let mut state = self.state.locked();
            let ours = |id: &String| id.starts_with(&prefix);
            if data && state.configs.get().keys().any(ours) {
                (state.configs).apply(|all| all.retain(|id, _| !id.starts_with(&prefix)));
            }
            let dotted = format!("{plugin}.");
            state.machines.retain(|id, _| !id.starts_with(&dotted));
            state.last.retain(|id, _| !id.starts_with(&prefix));
        }
        let forgotten =
            crate::sshx::secrets::forget_found(&shared.ssh_secrets(), &format!("{plugin}."));
        if let Err(err) = forgotten {
            crate::daemon::log(&format!(
                "Could not delete saved credentials for hosts listed by plugin {plugin}: {err:#}"
            ));
        }
    }
}

/// 来源的密码类存在 `native::safe` 的哪一份里。
fn safe_id(def: &HostsDef) -> String {
    format!("hosts/{}", def.id)
}

/// 来源现在填的，密码类的也在。
fn whole(shared: &Shared, plugin: &str, def: &HostsDef, config: &Config) -> Values {
    (shared.native.plugins()).whole(plugin, &safe_id(def), &def.fields, &config.values)
}

/// 来源的默认用户名、默认密钥用不用得上：列出来的有用 SSH 连的。还没列出什么的，看插件自己带不带别的
/// 连法。
fn signs_in(plugin: &str, last: Option<&Last>, config: &Config, known: &Known) -> bool {
    let listed = last.map_or(&[][..], |last| &last.listed);
    let ssh = |one: &ListedHost| one.connect.is_none() && one.reach.is_none();
    let filled = !config.user.is_empty() || !config.key.is_empty();
    filled || listed.iter().any(ssh) || (listed.is_empty() && !known.own.contains(plugin))
}

/// 列出来的写成名单里的样子要对照的：有哪些密钥、哪些连接方式。
#[derive(Default)]
struct Known {
    keys: BTreeSet<String>,
    connects: Vec<Offer>,
    /// 自己带着连接方式、接入方式的插件
    own: BTreeSet<String>,
}

impl Known {
    fn of(shared: &Shared, store: &Store) -> Known {
        let plugins = shared.native.plugins();
        let connects: Vec<Offer> = plugins.of_kind("connect").collect();
        let reaches = plugins.of_kind("reach");
        Known {
            keys: store.keys.iter().map(|key| key.id.clone()).collect(),
            own: (reaches.map(|one| one.plugin))
                .chain(connects.iter().map(|one| one.plugin.clone()))
                .collect(),
            connects,
        }
    }
}

impl State {
    /// 来源 `id`（`插件/编号`）的设置。
    fn config(&mut self, id: &str) -> Config {
        self.configs.get().get(id).cloned().unwrap_or_default()
    }

    /// 来源 `def` 上次列的，写成名单里的样子。
    fn found(&mut self, plugin: &str, def: &HostsDef, known: &Known) -> Found {
        let id = format!("{plugin}/{}", def.id);
        let config = self.config(&id);
        let name = match def.name.is_empty() {
            true => def.id.clone(),
            false => def.name.clone(),
        };
        let last = self.last.get(&id);
        let mut found = Found {
            name,
            name_en: def.name_en.clone(),
            pending: last.is_none_or(|last| last.done == 0 && last.error.is_empty()),
            ..Found::default()
        };
        if let Some(last) = last {
            found.error = last.error.clone();
            let key = Some(config.key.clone()).filter(|key| known.keys.contains(key));
            for listed in &last.listed {
                if listed.reach.is_some() {
                    let Some(mut server) = server_of(plugin, &id, listed) else {
                        continue;
                    };
                    if found.servers.iter().any(|one| one.id == server.id) {
                        continue;
                    }
                    server.machine = self.machines.get(&server.id).cloned();
                    if listed.state == HostUp::Off {
                        found.off.push(server.id.clone());
                    }
                    found.servers.push(server);
                    continue;
                }
                let made = match &listed.connect {
                    Some(connect) => plugged_of(plugin, &id, listed, connect, known),
                    None => host_of(&id, listed, &config.user).map(|host| Host {
                        key: key.clone(),
                        ..host
                    }),
                };
                let Some(mut host) = made else {
                    continue;
                };
                host.system = config.systems.get(&host.id).cloned().unwrap_or_default();
                if found.hosts.iter().any(|one| one.id == host.id) {
                    continue;
                }
                if listed.state == HostUp::Off {
                    found.off.push(host.id.clone());
                }
                found.hosts.push(host);
            }
        }
        found.recent = (config.recent.into_iter())
            .filter(|(id, _)| found.hosts.iter().any(|host| host.id == *id))
            .collect();
        found.id = id;
        found
    }
}

/// 用户名能不能原样交给 ssh。
fn plain_user(user: &str) -> bool {
    !user.starts_with('-')
        && (user.chars()).all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | '@' | '\\'))
}

/// 列出来的一台的编号对不对。
fn valid_id(id: &str) -> bool {
    let known = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    !id.is_empty() && id.len() <= 100 && id.chars().all(known)
}

/// 插件写的名字、备注收成一行，太长的截断。
fn one_line(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (line.chars().filter(|c| !c.is_control()).take(TEXT)).collect()
}

/// 列出来的一台带接入方式的写成管理的主机：由插件 `plugin` 自己接入。编号不对的不要。启动时不自动
/// 连接。
fn server_of(plugin: &str, source: &str, listed: &ListedHost) -> Option<Server> {
    let reach = listed.reach.as_ref()?;
    if !valid_id(&listed.id) || reach.id.is_empty() {
        return None;
    }
    let name = one_line(&listed.name);
    Some(Server {
        id: Found::id_of(source, &listed.id),
        name: if name.is_empty() {
            listed.id.clone()
        } else {
            name
        },
        manual_connect: true,
        reach: Some(Reach {
            plugin: plugin.to_string(),
            id: reach.id.clone(),
            values: reach.values.clone(),
        }),
        ..Server::default()
    })
}

/// 列出来的一台带连接方式的写成远程页的主机：由插件 `plugin` 自己连。名单各端都看得到，密码类的不要。
fn plugged_of(
    plugin: &str,
    source: &str,
    listed: &ListedHost,
    connect: &ListedWay,
    known: &Known,
) -> Option<Host> {
    let offer = (known.connects.iter())
        .find(|offer| offer.plugin == plugin && offer.id == connect.id)
        .filter(|_| valid_id(&listed.id))?;
    let mut connect = Connect {
        plugin: plugin.to_string(),
        id: connect.id.clone(),
        values: form::given(&offer.fields, &connect.values),
        address: String::new(),
    };
    (connect.values).retain(|id, _| {
        let field = offer.fields.iter().find(|field| field.id == *id);
        field.is_some_and(|field| field.kind != form::Kind::Secret)
    });
    let way = crate::native::connects::way(offer);
    connect.address = fr_core::connect::address(
        &way.address,
        &offer.fields,
        &connect.values,
        &connect.kind(),
    );
    let name = one_line(&listed.name);
    Some(Host {
        id: Found::id_of(source, &listed.id),
        name: match name.is_empty() {
            true => connect.address.clone(),
            false => name,
        },
        note: Some(one_line(&listed.note)).filter(|note| !note.is_empty()),
        connect: Some(connect),
        ..Host::default()
    })
}

/// 列出来的一台写成 SSH 主机。编号、地址、用户名写得不对的不要：地址要原样交给 ssh。
fn host_of(source: &str, listed: &ListedHost, user: &str) -> Option<Host> {
    let id = listed.id.as_str();
    if !valid_id(id) {
        return None;
    }
    let user = match listed.user.trim() {
        "" => user,
        user => user,
    };
    let host = listed.address.trim();
    if !Target::plain_host(host) || !plain_user(user) {
        return None;
    }
    let target = Target {
        host: host.to_string(),
        user: user.to_string(),
        port: match listed.port {
            0 => String::new(),
            port => port.to_string(),
        },
    };
    let name = one_line(&listed.name);
    Some(Host {
        id: Found::id_of(source, id),
        name: if name.is_empty() { host.into() } else { name },
        destination: target.compose(),
        note: Some(one_line(&listed.note)).filter(|note| !note.is_empty()),
        ..Host::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(id: &str, address: &str) -> ListedHost {
        ListedHost {
            id: id.into(),
            address: address.into(),
            ..ListedHost::default()
        }
    }

    #[test]
    fn 列出来的写成主机_写得不对的不要() {
        let host = |listed: &ListedHost| host_of("ts/main", listed, "root");
        let one = host(&listed("n1", "10.0.0.8")).unwrap();
        assert_eq!(
            (one.id.as_str(), one.name.as_str(), one.destination.as_str()),
            ("ts.main.n1", "10.0.0.8", "root@10.0.0.8")
        );
        let full = ListedHost {
            name: " 网页\n服务器 ".into(),
            user: "me".into(),
            port: 2222,
            ..listed("n2", "fd7a:115c::1")
        };
        let one = host(&full).unwrap();
        assert_eq!(one.name, "网页 服务器");
        assert_eq!(Target::parse(&one.destination).port, "2222");
        assert_eq!(Target::parse(&one.destination).host, "fd7a:115c::1");
        for bad in [
            listed("", "a"),
            listed("a b", "a"),
            listed("a/b", "a"),
            listed("a", ""),
            listed("a", "-oProxyCommand=x"),
            listed("a", "a;b"),
        ] {
            assert!(host(&bad).is_none(), "{bad:?}");
        }
        let user = ListedHost {
            user: "-l".into(),
            ..listed("a", "a")
        };
        assert!(host(&user).is_none());
    }

    /// 装着插件 `ts` 的 kuaid，没有客户端连着。它起不来，列一遍就是记下一个错。
    fn with_plugin() -> (crate::files::tests::TempDir, Arc<Shared>) {
        let dir = crate::files::tests::TempDir::new();
        let source = dir.0.join("ts");
        std::fs::create_dir_all(&source).unwrap();
        let manifest = "protocol = 4\nname = \"ts\"\nversion = \"1\"\nrun = [\"kuai-no-such-program\"]\n\
                        [[hosts]]\nid = \"main\"\nname = \"来源\"\n\
                        [[connect]]\nid = \"telnet\"\nviews = [\"terminal\"]\n\
                        address = \"{host}\"\n[[connect.field]]\nid = \"host\"\n";
        std::fs::write(source.join("plugin.toml"), manifest).unwrap();
        let shared = Shared::with_dirs(
            crate::term::tests::fake_registry().0,
            None,
            "test".into(),
            dir.0.clone(),
            crate::workspaces::Workspaces::new(dir.0.join("workspaces.json")),
        );
        shared.native.load_plugins(dir.0.join("kuai"), "m1");
        ask(
            &shared,
            "plugin.add",
            serde_json::json!({ "source": source }),
        );
        (dir, shared)
    }

    /// 同 `plugin.*` 的请求做的：改完就跟上。
    fn ask(shared: &Shared, method: &str, params: Value) -> Value {
        let done = shared.native.plugin_request(method, params).unwrap();
        shared.sources.changed(shared);
        done
    }

    fn enable(shared: &Shared) {
        let listed = ask(shared, "plugin.list", Value::Null);
        let digest = (listed["plugins"].as_array().unwrap().iter())
            .find(|one| one["name"] == "ts")
            .unwrap()["digest"]
            .clone();
        let params = serde_json::json!({ "name": "ts", "digest": digest });
        ask(shared, "plugin.enable", params);
    }

    /// 名单上的来源和它没列成的原因。
    fn laid(shared: &Shared) -> Vec<(String, bool)> {
        (shared.workspaces.get().found.iter())
            .map(|one| (one.id.clone(), !one.error.is_empty()))
            .collect()
    }

    #[test]
    fn 命令行连一下就断_启用照样去列_停用当场就没有() {
        let (_dir, shared) = with_plugin();
        start(&shared);
        // 后台的线程先睡下
        std::thread::sleep(Duration::from_millis(100));
        assert!(!shared.has_clients());
        for _ in 0..3 {
            enable(&shared);
            // 名单上当场就有它；没有客户端连着也去列
            assert_eq!(laid(&shared).len(), 1);
            let deadline = Instant::now() + Duration::from_secs(20);
            while !laid(&shared)[0].1 {
                assert!(Instant::now() < deadline, "一直没去列");
                std::thread::sleep(Duration::from_millis(5));
            }
            ask(
                &shared,
                "plugin.disable",
                serde_json::json!({ "name": "ts" }),
            );
            assert!(laid(&shared).is_empty());
        }
    }

    #[test]
    fn 列出来的主机记着上次连接的时刻() {
        let (_dir, shared) = with_plugin();
        enable(&shared);
        let last = Last {
            at: Some(Instant::now()),
            done: 1,
            listed: vec![listed("n1", "10.0.0.1"), listed("n2", "10.0.0.2")],
            ..Last::default()
        };
        (shared.sources.state.locked().last).insert("ts/main".into(), last);
        shared.sources.lay(&shared);
        let recent = |id: &str| shared.workspaces.get().recent_of(id);
        assert!(shared.workspaces.get().host("ts.main.n1").is_some());
        assert_eq!(recent("ts.main.n1"), None);
        // 走连上以后的那一步；自己加的主机不受影响
        crate::conn::touch(&shared, "ts.main.n1").unwrap();
        assert!(recent("ts.main.n1").is_some_and(|at| at > 1_700_000_000));
        assert_eq!(recent("ts.main.n2"), None);
        // 存着：设置照旧，太久以前的去掉
        for at in 0..RECENT as u64 {
            (shared.sources).touched(&shared, "ts/main", &format!("ts.main.old{at}"), at + 1);
        }
        let kept = shared.sources.state.locked().config("ts/main").recent;
        assert_eq!(kept.len(), RECENT);
        assert!(kept.contains_key("ts.main.n1") && !kept.contains_key("ts.main.old0"));
        let shown = shared.workspaces.get().found[0].recent.len();
        assert_eq!(shown, 1, "不列了的不推给各端");
    }

    #[test]
    fn 换了地址的_不见了又换地址回来的_输入过的密码不交() {
        use crate::sshx::answers::{confirm, known, register, reply};
        let (_dir, shared) = with_plugin();
        enable(&shared);
        let lay = |listed: Vec<ListedHost>| {
            let last = Last {
                at: Some(Instant::now()),
                done: 1,
                listed,
                ..Last::default()
            };
            (shared.sources.state.locked().last).insert("ts/main".into(), last);
            shared.sources.lay(&shared);
        };
        // 用密码登录的：插件自己连的那种（经 ssh 的没说用密码，存的是私钥口令，只在本机用）
        let moved = |address: &str| ListedHost {
            connect: Some(ListedWay {
                id: "telnet".into(),
                values: [("host".to_string(), address.into())].into(),
            }),
            ..listed("moved", "")
        };
        let (conn, id) = (7_101, "ts.main.moved");
        let typed = || {
            let tag = register(conn, id, Some("pw".into()), true);
            reply(&tag, "root@10.0.0.1's password: ").unwrap();
            confirm(&[tag]);
            assert_eq!(known(conn, id, None).as_deref(), Some("pw"));
        };
        lay(vec![moved("10.0.0.1")]);
        assert!(shared.workspaces.get().host(id).is_some());
        typed();
        // 一时没列、照原样回来的还用
        lay(Vec::new());
        lay(vec![moved("10.0.0.1")]);
        assert_eq!(known(conn, id, None).as_deref(), Some("pw"));
        lay(vec![moved("10.0.0.2")]);
        assert_eq!(known(conn, id, None), None);
        typed();
        lay(Vec::new());
        lay(vec![moved("10.0.0.3")]);
        assert_eq!(known(conn, id, None), None);
    }

    #[test]
    fn 列着的时候停用了_卸载了的不记_又启用的重列() {
        let (_dir, shared) = with_plugin();
        enable(&shared);
        let (plugin, def) = shared.native.host_sources().remove(0);
        let at = |shared: &Shared| {
            let state = shared.sources.state.locked();
            state.last.get("ts/main").map(|last| last.at.is_some())
        };
        assert!(shared.sources.list(&shared, &plugin, &def));
        assert_eq!(at(&shared), Some(true));
        // 停用过的再启用：先给上次的，要重列
        ask(
            &shared,
            "plugin.disable",
            serde_json::json!({ "name": "ts" }),
        );
        enable(&shared);
        assert_eq!(at(&shared), Some(false));
        // 卸载后才列完的不写回来
        ask(
            &shared,
            "plugin.remove",
            serde_json::json!({ "name": "ts" }),
        );
        shared.sources.removed(&shared, "ts", false);
        shared.sources.list(&shared, &plugin, &def);
        assert_eq!(at(&shared), None);
        shared.sources.lay(&shared);
        assert!(laid(&shared).is_empty());
    }

    #[test]
    fn 带连接方式的写成_ssh_页的主机_地址代好_密码不留() {
        let manifest = fr_plugin::manifest::Manifest::parse(
            "protocol = 4\nname = \"lab\"\nversion = \"1.0.0\"\nrun = [\"node\"]\n[[connect]]\nid = \"telnet\"\nviews = [\"terminal\"]\naddress = \"{host}:{port}\"\n[[connect.field]]\nid = \"host\"\n[[connect.field]]\nid = \"port\"\nkind = \"number\"\n[[connect.field]]\nid = \"password\"\nkind = \"secret\"\n",
        );
        let known = Known {
            connects: manifest.unwrap().offers(|_| String::new()),
            ..Known::default()
        };
        let values = serde_json::json!({"host": "10.0.0.5", "port": 2323, "password": "x"});
        let way = |id: &str| {
            Some(ListedWay {
                id: id.into(),
                values: serde_json::from_value(values.clone()).unwrap(),
            })
        };
        let one = |id: &str, kind: &str| ListedHost {
            connect: way(kind),
            ..listed(id, "")
        };
        let mut state = State::default();
        let last = Last {
            at: Some(Instant::now()),
            done: 1,
            listed: vec![one("switch", "telnet"), one("other", "vnc")],
            error: String::new(),
        };
        state.last.insert("lab/all".into(), last);
        let def = HostsDef {
            id: "all".into(),
            ..HostsDef::default()
        };
        let found = state.found("lab", &def, &known);
        let [host] = found.hosts.as_slice() else {
            panic!("{found:?}");
        };
        assert_eq!(
            (host.id.as_str(), host.shown_target()),
            ("lab.all.switch", "10.0.0.5:2323")
        );
        let connect = host.connect.as_ref().unwrap();
        assert_eq!(connect.kind(), "lab/telnet");
        assert!(!connect.values.contains_key("password"));
        assert!(host.destination.is_empty());
    }

    #[test]
    fn 带接入方式的写成管理的主机_由自己接入() {
        let def = HostsDef {
            id: "all".into(),
            ..HostsDef::default()
        };
        let reach = ListedWay {
            id: "docker".into(),
            values: Values::from([("container".to_string(), "web".into())]),
        };
        let one = ListedHost {
            reach: Some(reach.clone()),
            state: HostUp::Off,
            ..listed("web", "")
        };
        let bad = ListedHost {
            id: "a>b".into(),
            ..one.clone()
        };
        let mut state = State::default();
        let last = Last {
            at: Some(Instant::now()),
            done: 1,
            listed: vec![one, bad, listed("h", "h")],
            error: String::new(),
        };
        state.last.insert("docker/all".into(), last);
        (state.machines).insert("docker.all.web".into(), "m1".into());
        let found = state.found("docker", &def, &Known::default());
        let [server] = found.servers.as_slice() else {
            panic!("{found:?}");
        };
        assert_eq!(
            (server.id.as_str(), server.name.as_str(), &server.machine),
            ("docker.all.web", "web", &Some("m1".to_string()))
        );
        let given = server.reach.as_ref().unwrap();
        assert_eq!(given.kind(), "docker/docker");
        assert_eq!(given.values, reach.values);
        assert!(server.manual_connect);
        assert_eq!(found.off, ["docker.all.web"]);
        assert_eq!(found.hosts.len(), 1);
    }

    #[test]
    fn 默认密钥没了的不带_重了的只要第一个() {
        let def = HostsDef {
            id: "main".into(),
            ..HostsDef::default()
        };
        let mut state = State::default();
        let config = Config {
            user: "root".into(),
            key: "k1".into(),
            ..Config::default()
        };
        (state.configs).apply(|all| drop(all.insert("ts/main".into(), config)));
        let off = ListedHost {
            state: HostUp::Off,
            ..listed("b", "b")
        };
        let last = Last {
            at: Some(Instant::now()),
            done: 1,
            listed: vec![listed("a", "a"), listed("a", "other"), off],
            error: "上次没成".into(),
        };
        state.last.insert("ts/main".into(), last);
        let found = state.found(
            "ts",
            &def,
            &Known {
                keys: BTreeSet::from(["k1".to_string()]),
                ..Known::default()
            },
        );
        assert_eq!(found.hosts.len(), 2);
        assert_eq!(found.hosts[0].key.as_deref(), Some("k1"));
        assert_eq!(
            (found.off, found.error.as_str()),
            (vec!["ts.main.b".to_string()], "上次没成")
        );
        assert!(
            state.found("ts", &def, &Known::default()).hosts[0]
                .key
                .is_none()
        );
    }
}
