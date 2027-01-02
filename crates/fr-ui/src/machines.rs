//! 各台电脑保存的仓库列表和工作区（格式和改法见 `fr_core::store`）。
//!
//! 本机、各台服务器的仓库列表和工作区由它自己的 kuaid 保存。Kuai 连上一台就订阅它的
//! （`events.subscribe` 的 `state`），哪一边改了，所有连着的电脑都收到。这里只放这次运行里读到的，
//! 不存到磁盘上（不做缓存，见 `docs/design/server-workspaces/spec.md`）：没连上的服务器不知道它有什么。
//! 本机的例外：启动时先直接读本机的状态文件画出来（那是本机的数据本身），再连本机的 kuaid 收改动；
//! 本机的 kuaid 用不了时直接读写那个文件。
//!
//! 这边的 [`RepoEntry`] 和各台电脑的写法（[`RepoRef`]）怎么对应：
//!
//! - 本机的：`RepoRef { server: None }` 是本机的仓库，`Some(id)` 是本机配置的服务器上的，
//!   和 `RepoEntry` 一样。
//! - 服务器 `sa` 的：`RepoRef { server: None }` 是 A 自己的仓库，这边是 `server: "sa"`；
//!   `Some("sb")` 是 A 配置的服务器上的，这边是 `server: "sa>sb"`，由本机的 kuaid 经 A 的 kuaid
//!   转接过去（`fr_channel::Connection::connect_host` 的主机写 `sa>sb`）。服务器的 id 是 `s` 加毫秒数，
//!   不会带 `>`。
//! - Windows 服务器自己的仓库：它的文件里是反斜杠（和它上面的 Kuai 自己加的一样），这边和别的
//!   服务器上的仓库一样用正斜杠（kuaid 给出来的路径也是这样）。
//!
//! 同一台电脑只用一个键（[`Identities`]）：经 A 连的那台认出来就是本机、就是 A 自己或者就是本机
//! 直接配置的某一台时，一律换成那一台的键，不重复列、不绕路连。认电脑靠 kuaid 握手时报的标识
//! （`fr_core::store::machine_id`），本机的 kuaid 连上名单里的主机时记下它的（`Server::machine`），
//! 连上本机的电脑也就认得本机配置的主机各是哪台。
//!
//! 主机名单也在本机保存的东西里（`Store::servers`），由本机的 kuaid 管，连主机的也是它。界面读的
//! 是它拼上这台电脑记的偏好（`Settings::servers`），增删改都经 [`AppState::apply`] 交给本机。

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fr_channel::Connection;
use fr_core::i18n::tr;
use fr_core::store::{Op, RepoRef, Store, Workspace, new_workspace_id, unique_name};
use fr_core::tf;
use fr_front::projects::Stand;
use futures::StreamExt as _;
use gpui_kit::*;
use serde::{Deserialize, Serialize};

use crate::app_state::{AppState, ConnStatus};
use crate::mapping::Notice;
use crate::settings::{Auth, Front, RepoEntry, Settings, Tabs};

/// 告诉等着的那一处存成没有。
type Told = futures::channel::oneshot::Sender<Result<(), String>>;

/// 2.1 以前存在设置里的主机名单 `old` 交给本机的状态 `store` 要做的改动：名单里已有的照设置里的换
/// （那时设置里的是准的，每次启动都拿它整表换掉本机 kuaid 记的），没有的加上。跳板机要先在名单
/// 里，所以一轮一轮地排；排不动了（跳板机不在了、绕成了圈）就把排在前面的那台改为直接连再排，
/// 还是写不进去的（没有地址）不交。
pub(crate) fn handover_ops(store: &Store, old: &[crate::settings::Server]) -> Vec<Op> {
    let mut preview = store.clone();
    let mut ops = Vec::new();
    let mut left: Vec<fr_core::store::Server> =
        (old.iter()).map(crate::settings::Server::stored).collect();
    loop {
        let before = left.len();
        left.retain(|server| {
            let server = server.clone();
            let op = match preview.server(&server.id) {
                Some(_) => Op::SetServer { server },
                None => Op::AddServer { server },
            };
            let done = (preview.apply(std::slice::from_ref(&op), cfg!(windows))).is_ok();
            if done {
                ops.push(op);
            }
            !done
        });
        if left.len() < before && !left.is_empty() {
            continue;
        }
        match left.iter_mut().find(|server| server.jump.is_some()) {
            Some(server) => server.jump = None,
            None => {
                for server in &left {
                    log::warn!(
                        "Skipped migrating host {} to local kuaid: incomplete legacy settings",
                        server.name
                    );
                }
                return ops;
            }
        }
    }
}

/// 本机在各处当作「哪台电脑」的键：本机是空串，服务器是它的 id。
pub const LOCAL: &str = "";

/// 断开、连不上以后第一次重连前等多久；之后每次翻倍，最多 [`RECONNECT_MAX`]
const RECONNECT_FIRST: Duration = Duration::from_secs(2);
const RECONNECT_MAX: Duration = Duration::from_secs(30);
/// 窗口回到前台时马上重连（[`AppState::retry_now`]）至少隔这么久
const RECONNECT_KICK_GAP: Duration = Duration::from_secs(5);
/// 不再自己连的那几台，窗口回到前台时试一次，至少隔这么久
const GIVEN_UP_GAP: Duration = Duration::from_secs(60);

/// 一个工作区：在哪台电脑上（本机为空，服务器是它在本机的 id），和它在那台电脑上的 id。
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WorkspaceKey {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub machine: String,
    pub id: String,
}

impl WorkspaceKey {
    pub fn new(machine: &str, id: &str) -> WorkspaceKey {
        WorkspaceKey {
            machine: machine.to_string(),
            id: id.to_string(),
        }
    }

    pub fn is_local(&self) -> bool {
        self.machine == LOCAL
    }
}

/// 一台电脑保存的东西，这次运行里读到的。
pub struct Machine {
    pub store: Store,
    /// 在收这台电脑的改动。断开了就是假：留着最后读到的，只读
    pub live: bool,
    /// 那台电脑是 Windows（它自己的仓库路径在文件里是反斜杠）
    pub windows: bool,
    /// 是它的 kuaid 给的，不是从状态文件读的（没有插件自动列出的主机）
    pub(crate) heard: bool,
}

impl Machine {
    pub(crate) fn new(store: Store, windows: bool) -> Machine {
        Machine {
            store,
            live: true,
            windows,
            heard: false,
        }
    }
}

/// 不绑仓库的会话的目录是什么时候建的：目录名 `20261201-2315`（重名的后面带 `-2`）写成
/// `12-01 23:15`（`12-01 23:15 #2`）；不是这个样子的原样写目录名。
pub(crate) fn session_dir_when(path: &str) -> String {
    let name = path
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path);
    let mut parts = name.splitn(3, '-');
    let (day, time, more) = (parts.next(), parts.next(), parts.next());
    let digits = |text: &str, n: usize| text.len() == n && text.bytes().all(|b| b.is_ascii_digit());
    match (day, time) {
        (Some(day), Some(time)) if digits(day, 8) && digits(time, 4) => {
            let base = format!(
                "{}-{} {}:{}",
                &day[4..6],
                &day[6..8],
                &time[..2],
                &time[2..]
            );
            match more {
                Some(n) => format!("{base} #{n}"),
                None => base,
            }
        }
        _ => name.to_string(),
    }
}

/// 仓库在哪台电脑的列表里：本机为空串，服务器是 `server`（经别的电脑连的是 `那台>它`）。
pub fn machine_of(entry: &RepoEntry) -> &str {
    entry.server.as_deref().unwrap_or(LOCAL)
}

/// 经别的电脑连的服务器：拆成那台电脑和它配置的服务器的 id。直接连的是 None。
pub fn split_relay(key: &str) -> Option<(&str, &str)> {
    key.split_once('>')
}

/// 经 `via` 连它配置的服务器 `server` 时用的键。
pub fn relay_key(via: &str, server: &str) -> String {
    format!("{via}>{server}")
}

/// 两份服务器列表之间，到哪几台的路变了：地址、跳板机改了或者删掉了的，和经它们连的（跳板机可以
/// 套几层）。新加的不算。
pub(crate) fn changed_routes(
    old: &[fr_core::store::Server],
    new: &[fr_core::store::Server],
) -> Vec<String> {
    let route = |server: &fr_core::store::Server| (server.destination.clone(), server.jump.clone());
    let mut changed: Vec<String> = old
        .iter()
        .filter(|server| {
            new.iter()
                .find(|now| now.id == server.id)
                .is_none_or(|now| route(now) != route(server))
        })
        .map(|server| server.id.clone())
        .collect();
    loop {
        let more: Vec<String> = old
            .iter()
            .filter(|server| !changed.contains(&server.id))
            .filter(|server| {
                server
                    .jump
                    .as_ref()
                    .is_some_and(|jump| changed.contains(jump))
            })
            .map(|server| server.id.clone())
            .collect();
        if more.is_empty() {
            return changed;
        }
        changed.extend(more);
    }
}

/// 这边显示、比较用的路径：Windows 服务器自己的仓库换成正斜杠。本机的不换。
fn shown(key: &str, windows: bool, path: &str) -> String {
    match windows && key != LOCAL {
        true => path.replace('\\', "/"),
        false => path.to_string(),
    }
}

/// 电脑 `key` 列表里的一个仓库（它自己的）。
pub fn own_entry(key: &str, windows: bool, path: &str) -> RepoEntry {
    RepoEntry {
        server: (key != LOCAL).then(|| key.to_string()),
        path: shown(key, windows, path),
    }
}

/// 电脑 `machine` 上的工作区里的一个仓库。
pub(crate) fn member_entry(machine: &str, windows: bool, repo: &RepoRef) -> RepoEntry {
    match (&repo.server, machine == LOCAL) {
        (None, _) => own_entry(machine, windows, &repo.path),
        (Some(server), true) => RepoEntry {
            server: Some(server.clone()),
            path: repo.path.clone(),
        },
        (Some(server), false) => RepoEntry {
            server: Some(relay_key(machine, server)),
            path: repo.path.clone(),
        },
    }
}

/// 反过来：这个仓库放进电脑 `machine` 上的工作区时怎么写。那台电脑访问不到的（比如本机的仓库
/// 放进 A 的工作区）是 None。
pub(crate) fn member_ref(machine: &str, entry: &RepoEntry) -> Option<RepoRef> {
    let server = entry.server.as_deref();
    if machine == LOCAL {
        return match server {
            None => Some(RepoRef::local(entry.path.clone())),
            Some(id) if split_relay(id).is_none() => Some(RepoRef {
                server: Some(id.to_string()),
                path: entry.path.clone(),
                ..RepoRef::default()
            }),
            Some(_) => None,
        };
    }
    server
        .and_then(|id| match id == machine {
            true => Some(None),
            false => split_relay(id)
                .filter(|(via, _)| *via == machine)
                .map(|(_, server)| Some(server.to_string())),
        })
        .map(|server| RepoRef {
            server,
            path: entry.path.clone(),
            ..RepoRef::default()
        })
}

/// 认电脑用的：各台电脑是哪台（kuaid 握手时报的标识，见 `fr_core::store::machine_id`）。
///
/// 同一台电脑只用一个键：经别的电脑连的那台（`sa>sX`）认出来就是本机、就是它经由的那台，或者
/// 就是本机直接配置的某一台时，一律换成那一台的键（[`Identities::canonical`]）。服务器页不重复列，
/// 工作区里的仓库直接按那一台打开（不绕路），终端也只有一份。还没有谁连上过、认不出来的照常列着。
pub struct Identities<'a> {
    /// 本机的
    pub(crate) local: Option<&'a str>,
    /// 这次运行里连上的各台握手时报的
    pub(crate) live: &'a HashMap<String, String>,
    /// 本机配置的服务器（记着上次连上时报的），插件自动列出的在后面
    pub(crate) servers: Vec<&'a crate::settings::Server>,
    /// 各台电脑保存的东西：它们配置的服务器也记着各是哪台
    pub(crate) machines: &'a HashMap<String, Machine>,
}

impl Identities<'_> {
    /// 电脑 `key` 是哪台；不知道是 None。连着的以握手时报的为准。
    pub(crate) fn of(&self, key: &str) -> Option<&str> {
        if key == LOCAL {
            return self.local;
        }
        if let Some(id) = self.live.get(key) {
            return Some(id);
        }
        match split_relay(key) {
            Some((via, server)) => self
                .machines
                .get(via)?
                .store
                .server(server)?
                .machine
                .as_deref(),
            None => self
                .servers
                .iter()
                .find(|server| server.id == key)?
                .machine
                .as_deref(),
        }
    }

    /// 同一台电脑只用一个键：经别的电脑连的那台是本机、是它经由的那台，或者是本机直接配置的一台
    /// （配置了几次的话第一个）时，换成那一台的键。别的原样。
    pub(crate) fn canonical(&self, key: &str) -> String {
        let (Some((via, _)), Some(id)) = (split_relay(key), self.of(key)) else {
            return key.to_string();
        };
        if self.local == Some(id) {
            return LOCAL.to_string();
        }
        if self.of(via) == Some(id) {
            return via.to_string();
        }
        self.servers
            .iter()
            .find(|server| self.of(&server.id) == Some(id))
            .map_or_else(|| key.to_string(), |server| server.id.clone())
    }

    /// 经别的电脑连的这台其实是另一个键（见 [`Self::canonical`]）。
    pub(crate) fn duplicate(&self, key: &str) -> bool {
        self.canonical(key) != key
    }

    /// 仓库换到它所在的那台电脑的键下（见 [`Self::canonical`]），路径换成那一台的写法。
    pub fn entry(&self, entry: RepoEntry) -> RepoEntry {
        let key = machine_of(&entry);
        let canonical = self.canonical(key);
        if canonical == key {
            return entry;
        }
        let path = self.path_on(&canonical, &entry.path);
        RepoEntry {
            server: (canonical != LOCAL).then_some(canonical),
            path,
        }
    }

    /// 电脑 `key` 上的一个仓库这边怎么写：它的列表里有就用列表里的写法（Windows 上大小写、斜杠
    /// 不同也认作同一个）；没有的话，本机是 Windows 时换成反斜杠（本机的仓库这样写），服务器上的原样。
    fn path_on(&self, key: &str, path: &str) -> String {
        if let Some(machine) = self.machines.get(key)
            && let Some(listed) = machine.store.listed(path, machine.windows)
        {
            return own_entry(key, machine.windows, listed).path;
        }
        match key == LOCAL && cfg!(windows) {
            true => path.replace('/', "\\"),
            false => path.to_string(),
        }
    }

    /// 电脑 `machine` 的工作区里的一个仓库，这边怎么写（[`member_entry`]，再换到它所在的那台下）。
    pub(crate) fn member(&self, machine: &str, repo: &RepoRef) -> RepoEntry {
        let windows = self
            .machines
            .get(machine)
            .is_some_and(|loaded| loaded.windows);
        self.entry(member_entry(machine, windows, repo))
    }

    /// 反过来：这个仓库放进电脑 `machine` 的工作区时怎么写。那台的工作区里已经有它（哪种写法都算）
    /// 就用那一种；那台访问不到的是 None。经由那台连得到的也算访问得到：本机的仓库放进 A 的
    /// 工作区，A 配置了本机的话，写成 A 配置的那台服务器上的。
    pub(crate) fn member_ref(&self, machine: &str, entry: &RepoEntry) -> Option<RepoRef> {
        let loaded = self.machines.get(machine);
        let written = loaded.and_then(|loaded| {
            loaded
                .store
                .workspaces
                .iter()
                .flat_map(|workspace| &workspace.repos)
                .find(|repo| self.member(machine, repo) == *entry)
        });
        if let Some(repo) = written {
            return Some(repo.clone());
        }
        if let Some(repo) = member_ref(machine, entry) {
            return Some(repo);
        }
        if machine == LOCAL {
            return None;
        }
        let id = self.of(machine_of(entry))?;
        let server = loaded?
            .store
            .servers
            .iter()
            .find(|server| server.machine.as_deref() == Some(id))?;
        // 本机的仓库到了别的电脑那里，和别的服务器上的一样写正斜杠
        let path = match entry.server.is_none() && cfg!(windows) {
            true => entry.path.replace('\\', "/"),
            false => entry.path.clone(),
        };
        Some(RepoRef {
            server: Some(server.id.clone()),
            path,
            ..RepoRef::default()
        })
    }

    /// 服务器页左边列的电脑：本机、本机配置的各台服务器；连着的服务器上配置的服务器（经由它连接）
    /// 跟在它下面，认出来是本机、是它自己或者本机直接配置了的那台的不列。
    pub(crate) fn machine_keys(&self) -> Vec<String> {
        let mut keys = vec![LOCAL.to_string()];
        for server in &self.servers {
            keys.push(server.id.clone());
            let Some(loaded) = self.machines.get(&server.id) else {
                continue;
            };
            for relayed in loaded.store.every_server() {
                let key = relay_key(&server.id, &relayed.id);
                if !self.duplicate(&key) {
                    keys.push(key);
                }
            }
        }
        keys
    }
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// 旧设置里的本机仓库、工作区（和工作区里服务器上的仓库）、本机仓库起的名字，交给本机时的改动；
/// 各个工作区开着的标签页挪到新的记法里，现在用的工作区跟着换过去。`local` 是本机现在的状态，
/// 新工作区的 id 不和它里面的重。
pub(crate) fn migration_ops(settings: &mut Settings, local: &Store) -> Vec<Op> {
    let mut ops: Vec<Op> = settings
        .repos
        .iter()
        .filter(|repo| repo.server.is_none())
        .map(|repo| Op::AddRepo {
            path: repo.path.clone(),
        })
        .collect();
    let mut taken = local.clone();
    let groups = settings.workspaces.clone();
    let active = settings.active_workspace;
    let mut current = None;
    for (ix, group) in groups.iter().enumerate() {
        let id = new_workspace_id(&taken);
        taken.workspaces.push(Workspace {
            id: id.clone(),
            ..Workspace::default()
        });
        // 读设置时补上的那个没有名字（见 `Settings::normalize`），这时界面语言已经定了
        let name = match group.name.is_empty() {
            true => tr("默认").to_string(),
            false => group.name.clone(),
        };
        ops.push(Op::AddWorkspace {
            id: id.clone(),
            name: name.clone(),
        });
        for entry in group.repos.iter().chain(&group.tabs) {
            if let Some(repo) = member_ref(LOCAL, entry) {
                ops.push(Op::AddToWorkspace {
                    id: id.clone(),
                    repo,
                });
            }
        }
        let key = WorkspaceKey::new(LOCAL, &id);
        let view = settings.view_mut(&key);
        view.name = name;
        view.tabs = group.tabs.clone();
        view.active = group.active;
        view.closed = group.closed.clone();
        view.pinned = group.pinned.clone();
        if ix == active {
            view.used_at = now_millis();
            current = Some(key);
        }
    }
    for memo in &settings.repo_memos {
        if let (None, Some(name)) = (&memo.repo.server, &memo.name) {
            ops.push(Op::RenameRepo {
                path: memo.repo.path.clone(),
                name: Some(name.clone()),
            });
        }
    }
    if let Some(current) = current {
        settings.current = current;
    }
    // 1.13 以前的设置：开着的标签页这时才挪进各个工作区的记法，再带到全局的那一份里
    if settings.tabs().repos.is_empty() {
        settings.tabs = None;
        settings.migrate_tabs();
    }
    ops
}

/// 旧设置里服务器 `key` 上的仓库和它们起的名字，第一次连上时并进服务器的列表。并过了就是空的。
pub(crate) fn merge_ops(settings: &Settings, key: &str) -> Vec<Op> {
    if key == LOCAL
        || split_relay(key).is_some()
        || settings.merged_servers.iter().any(|id| id == key)
    {
        return Vec::new();
    }
    let mut ops: Vec<Op> = settings
        .repos
        .iter()
        .filter(|repo| repo.server.as_deref() == Some(key))
        .map(|repo| Op::AddRepo {
            path: repo.path.clone(),
        })
        .collect();
    for memo in &settings.repo_memos {
        if let (Some(server), Some(name)) = (&memo.repo.server, &memo.name)
            && server == key
        {
            ops.push(Op::RenameRepo {
                path: memo.repo.path.clone(),
                name: Some(name.clone()),
            });
        }
    }
    ops
}

/// 一个工作区都没有时补的那个。
fn default_workspace(store: &Store) -> Op {
    Op::AddWorkspace {
        id: new_workspace_id(store),
        name: tr("默认").to_string(),
    }
}

impl AppState {
    // ---- 启动 ----

    /// 启动时调用一次：读本机的状态文件先画出来（主机名单也在里面）；2.1 以前存在设置里的主机名单、
    /// 第一次用 1.14 时旧设置里的仓库列表和工作区交给本机。然后连本机的 kuaid 收改动。
    pub(crate) fn start_machines(&mut self, cx: &mut Context<Self>) {
        let path = fr_core::store::path();
        let mut store =
            (self.hand_over_servers(&path)).unwrap_or_else(|| fr_core::store::load(&path));
        if let Some(migrated) = self.migrate_store(&path) {
            store = migrated;
        }
        // 本机是哪台：先读文件，连上的服务器、经它们连的服务器是不是本机马上就认得出来
        match fr_core::store::machine_id(&path) {
            Ok(id) => self.local_machine = Some(id),
            Err(err) => log::warn!("Could not read local computer ID: {err:#}"),
        }
        // 文件里的名单有本机自己（kuaid 推来的没有）：不当成别的主机去连
        store.lay_own(self.local_machine.as_deref());
        self.machines
            .insert(LOCAL.to_string(), Machine::new(store, cfg!(windows)));
        self.sync_proxy();
        self.refresh_servers(true, cx);
        let mut ops = Vec::new();
        // 每台电脑至少有一个工作区
        let mut preview = self.machines[LOCAL].store.clone();
        let _ = preview.apply(&ops, cfg!(windows));
        if preview.workspaces.is_empty() {
            ops.push(default_workspace(&preview));
        }
        self.apply(LOCAL, ops, cx);
        self.sync_presets(cx);
        self.resolve_current(cx);
        self.save();
        drop(self.connect_local(cx));
        self.auto_connect(cx);
    }

    /// 第一次用 1.14 时旧设置里的仓库列表和工作区交给本机：同 [`Self::hand_over_servers`]，直接写进
    /// 状态文件，写成了才记下交过；没写成的下次启动再交。返回写完的那一份状态。
    fn migrate_store(&mut self, path: &std::path::Path) -> Option<Store> {
        if self.settings.store_migrated {
            return None;
        }
        // 没写成的话，挪到新记法里的标签页也退回去（下次照新的工作区 id 再挪）
        let before = self.settings.clone();
        let settings = &mut self.settings;
        let migrated = fr_core::store::update_with(path, cfg!(windows), |store| {
            Ok(migration_ops(settings, store))
        });
        match migrated {
            Ok(updated) => {
                self.settings.store_migrated = true;
                self.save();
                Some(updated.after)
            }
            Err(err) => {
                log::warn!(
                    "Repository and workspace migration failed, will retry at next startup: {err:#}"
                );
                self.settings = before;
                None
            }
        }
    }

    /// 2.1 以前存在设置里的主机名单交给本机的 kuaid：写进它的状态文件（和它用同一把跨进程的锁，
    /// 它在不在跑都行）。写成了设置里才不再留；没写成的留着，下次启动再交。返回写完的那一份状态；
    /// 没有要交的、没写成是 None。
    fn hand_over_servers(&mut self, path: &std::path::Path) -> Option<Store> {
        let old = self.settings.old_servers().to_vec();
        if old.is_empty() {
            return None;
        }
        let handed =
            fr_core::store::update_with(path, cfg!(windows), |store| Ok(handover_ops(store, &old)));
        match handed {
            Ok(updated) => {
                log::info!(
                    "Migrated {} hosts from legacy settings to local kuaid",
                    old.len()
                );
                self.settings.old_servers_handed();
                // Windows 上密码、口令两边用的是凭据管理器里的同一条，不用交；Linux 上原来存在钥匙圈
                // 里，等连上本机的 kuaid 再交（见 `hand_over_secrets`）
                if cfg!(target_os = "linux") {
                    self.settings.old_secrets = old.iter().map(|s| s.id.clone()).collect();
                }
                self.save();
                Some(updated.after)
            }
            Err(err) => {
                log::warn!(
                    "Host list migration to local kuaid failed, will retry at next startup: {err:#}"
                );
                None
            }
        }
    }

    /// 2.1 以前存在这台电脑钥匙圈里的密码、口令（Linux）交给本机的 kuaid 存：对得上主机现在的登录
    /// 方式的才交，交成了从钥匙圈里删掉。钥匙圈锁着读不了的留到下次。交的时候带上读钥匙圈时那种登录
    /// （期间改了地址的不存），kuaid 已经存着能用的（这期间新存的）不换。交成了的照「启动时自动连接」
    /// 补连：启动时还没交过来，自动连接查到没有密码就跳过了。
    fn hand_over_secrets(&mut self, conn: &Arc<Connection>, cx: &mut Context<Self>) {
        if self.settings.old_secrets.is_empty() {
            return;
        }
        let servers: Vec<crate::settings::Server> = (self.settings.old_secrets.iter())
            .filter_map(|id| self.server(id).cloned())
            .collect();
        // 名单里已经没有的主机不用交
        self.settings.old_secrets = servers.iter().map(|s| s.id.clone()).collect();
        let conn = conn.clone();
        cx.spawn(async move |this, cx| {
            for server in servers {
                let read = {
                    let server = server.clone();
                    cx.background_executor().spawn(async move {
                        use crate::secrets::{Saved, for_server, saved_for};
                        match saved_for(&server) {
                            Saved::Usable => for_server(&server).map(Some),
                            Saved::Unknown => None,
                            Saved::Stale | Saved::Absent => Some(None),
                        }
                    })
                };
                // （交完了没有，交过去了一份）
                let (done, handed) = match read.await {
                    // 钥匙圈锁着：这次不交
                    None => (false, false),
                    Some(None) => (true, false),
                    Some(Some(secret)) => {
                        let set = fr_core::protocol::HostSecretSet {
                            host: server.id.clone(),
                            secret,
                            kind: None,
                            binding: Some(server.binding()),
                            keep_usable: true,
                        };
                        match conn.host_secret_put(set).await {
                            Ok(_) => {
                                let id = server.id.clone();
                                cx.background_executor()
                                    .spawn(async move { crate::secrets::delete(&id) })
                                    .await;
                                (true, true)
                            }
                            Err(err) => {
                                log::warn!(
                                    "Could not migrate the password for {} to local kuaid: {err:#}",
                                    server.name
                                );
                                (false, false)
                            }
                        }
                    }
                };
                if !done {
                    continue;
                }
                let kept = this.update(cx, |this, cx| {
                    this.settings.old_secrets.retain(|id| *id != server.id);
                    this.save();
                    let wanted = handed
                        && (this.server(&server.id))
                            .is_some_and(|server| !server.manual_connect && !server.disabled);
                    if wanted {
                        // 连着、正在连的沿用（见 `connect_with`）
                        drop(this.connect_with(&server.id, true, cx));
                    }
                });
                if kept.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// 启动时连上设了「启动时自动连接」的主机（默认都设着；插件自动列出的不连），它们的仓库、工作区、终端不用等人去点
    /// 「连接」才有。不弹窗：存着密码、用得了密钥的连得上；要问密码的这一次算连不上，卡片上有「重试」。
    /// 用密码登录又没存密码的肯定要问，不去连（存没存要问本机的 kuaid，等它连上）。
    fn auto_connect(&mut self, cx: &mut Context<Self>) {
        let wanted = |password: bool| -> Vec<String> {
            (self.settings.servers().iter())
                .filter(|server| !server.manual_connect && !server.disabled)
                .filter(|server| (server.auth == Auth::Password) == password)
                .map(|server| server.id.clone())
                .collect()
        };
        let (keyed, passworded) = (wanted(false), wanted(true));
        for id in keyed {
            log::info!("Connecting to host {id} at startup");
            drop(self.connect_with(&id, true, cx));
        }
        if passworded.is_empty() {
            return;
        }
        let local = self.connect_local(cx);
        cx.spawn(async move |this, cx| {
            let Ok(local) = local.await else {
                return;
            };
            for id in passworded {
                let status = local.host_secret_status(&id).await;
                if !matches!(status, Ok(fr_channel::SecretStatus::Usable)) {
                    continue;
                }
                let connecting = this.update(cx, |this, cx| {
                    log::info!("Connecting to host {id} at startup");
                    drop(this.connect_with(&id, true, cx));
                });
                if connecting.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    // ---- 认电脑 ----

    /// 名单里的主机 `key` 就是本机（连上时报的标识和本机的一样）。没连上过、认不出的不算。
    pub fn is_this_machine(&self, key: &str) -> bool {
        let ids = self.ids();
        ids.local.is_some() && ids.of(key) == ids.local
    }

    /// 电脑 `key` 的机器标识：程序表、shell 规则照它分（[`fr_core::program::hosted`]）。没连上过的是空的。
    pub fn machine_id(&self, key: &str) -> &str {
        match key == LOCAL {
            true => self.local_machine.as_deref(),
            false => self.machine_ids.get(key).map(String::as_str),
        }
        .unwrap_or_default()
    }

    /// 认电脑用的（见 [`Identities`]）。
    pub fn ids(&self) -> Identities<'_> {
        Identities {
            local: self.local_machine.as_deref(),
            live: &self.machine_ids,
            servers: self.settings.every_server().collect(),
            machines: &self.machines,
        }
    }

    /// 记下连上的电脑 `key` 是哪台（握手时报的）。名单里的主机是哪台由本机的 kuaid 连上它时记进
    /// 名单（别的电脑经本机连它时也认得），这边不用管；经别的电脑连着的那几台里认出重复的，不再
    /// 单独订阅。
    pub(crate) fn learn_machine(&mut self, key: &str, machine: &str, cx: &mut Context<Self>) {
        match key == LOCAL {
            true => self.local_machine = Some(machine.to_string()),
            false => drop(
                self.machine_ids
                    .insert(key.to_string(), machine.to_string()),
            ),
        }
        self.drop_duplicates(cx);
        self.sync_presets(cx);
    }

    /// 经别的电脑连着的那几台里认出是重复的（就是本机或者别的某一台）：不再订阅它的仓库列表和
    /// 终端，读到的也不留（各一份就够）。连接本身留着，正用着它的标签页换过去以前照样能用。
    fn drop_duplicates(&mut self, cx: &mut Context<Self>) {
        let duplicates: Vec<String> = {
            let ids = self.ids();
            self.machines
                .keys()
                .chain(self.links.keys())
                .filter(|key| ids.duplicate(key))
                .cloned()
                .collect()
        };
        if duplicates.is_empty() {
            return;
        }
        for key in duplicates {
            let target = self.ids().canonical(&key);
            log::info!(
                "{key} and {} refer to the same computer, skipping duplicate subscription",
                self.machine_name(&target)
            );
            self.machines.remove(&key);
            self.links.remove(&key);
            self.watches.remove(&key);
            self.forget_tasks(|k| *k == key);
        }
        cx.notify();
    }

    /// 经别的电脑连上的这台认出来就是本机或者已有的一台：说一声（它从服务器页上收起来了）。
    /// 服务器页上那一行要读到经由的那台的服务器列表才有；还没读到时（恢复标签页时自动连的）
    /// 那一行没出现过，名字也查不到，不说。
    pub(crate) fn note_duplicate(&mut self, key: &str, cx: &mut Context<Self>) {
        let target = self.ids().canonical(key);
        log::info!(
            "{key} and {} refer to the same computer",
            self.machine_name(&target)
        );
        let (Some(_), Some(name)) = (
            split_relay(key),
            self.relayed_server(key).map(|server| server.name.clone()),
        ) else {
            return;
        };
        let text = tf!(
            "同一主机：已合并显示「{name}」和「{target}」。",
            name,
            target = self.machine_name(&target)
        );
        cx.emit(Notice::Info(text.into()));
    }

    /// 服务器页左边列的电脑（见 [`Identities::machine_keys`]）。
    pub fn machine_keys(&self) -> Vec<String> {
        self.ids().machine_keys()
    }

    // ---- 改动和订阅 ----

    /// 改电脑 `machine` 保存的东西：先改这边读到的那份（界面马上跟着变），再交给那台电脑；还没连上
    /// 就等连上了再交。断开着改不了：说一声，返回假。
    pub fn apply(&mut self, machine: &str, ops: Vec<Op>, cx: &mut Context<Self>) -> bool {
        self.apply_told(machine, ops, None, cx)
    }

    /// 同 [`Self::apply`]，等到那台电脑存成了才算；没成的不弹提示，回原因。
    pub fn apply_heard(
        &mut self,
        machine: &str,
        ops: Vec<Op>,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        let live = self.machines.get(machine).is_none_or(|loaded| loaded.live);
        let (told, heard) = futures::channel::oneshot::channel();
        // 那台电脑等着的时候移除了、换了，也没有回话
        let lost = || Err(tr("主机未连接").to_string());
        if !live {
            return Task::ready(lost());
        }
        self.apply_told(machine, ops, Some(told), cx);
        cx.background_executor()
            .spawn(async move { heard.await.unwrap_or_else(|_| lost()) })
    }

    fn apply_told(
        &mut self,
        machine: &str,
        ops: Vec<Op>,
        told: Option<Told>,
        cx: &mut Context<Self>,
    ) -> bool {
        // 不用等的（直接写文件、连上了再交）当存成了
        let done = |told: Option<Told>| told.map(|told| told.send(Ok(())));
        if ops.is_empty() {
            done(told);
            return true;
        }
        let name = self.machine_name(machine);
        if let Some(loaded) = self.machines.get_mut(machine) {
            if !loaded.live {
                let text = tf!("{name} 未连接，无法修改。", name);
                cx.emit(Notice::Warning(text.into()));
                return false;
            }
            if let Err(err) = loaded.store.apply(&ops, loaded.windows) {
                let err = format!("{err:#}");
                match told {
                    Some(told) => drop(told.send(Err(err))),
                    None => cx.emit(Notice::Error(err.into())),
                }
                return false;
            }
            cx.notify();
        }
        if machine == LOCAL {
            self.sync_proxy();
            // 还没存成：移除了的主机名下记的映射、标签页先留着，存成了再清（见 `store_arrived`）
            self.refresh_servers(false, cx);
        }
        self.sync_presets(cx);
        match self
            .links
            .get(machine)
            .filter(|conn| conn.is_alive())
            .cloned()
        {
            Some(conn) => self.send(machine, conn, ops, told, cx),
            // 本机的 kuaid 用不了：直接改状态文件
            None if machine == LOCAL && matches!(self.status(LOCAL), ConnStatus::Failed(_)) => {
                let _ = self.write_local_file(ops, cx);
                done(told);
            }
            None => {
                done(told);
                self.pending
                    .entry(machine.to_string())
                    .or_default()
                    .extend(ops);
                match machine == LOCAL {
                    true => drop(self.connect_local(cx)),
                    false => drop(self.connect(machine, cx)),
                }
            }
        }
        true
    }

    /// 交给那台电脑；那边做不了（比如工作区刚被别的电脑删了）就说一声（有 `told` 的告诉它），重新
    /// 读一份。
    fn send(
        &mut self,
        machine: &str,
        conn: Arc<Connection>,
        ops: Vec<Op>,
        told: Option<Told>,
        cx: &mut Context<Self>,
    ) {
        let key = machine.to_string();
        // 改了代理：存好以后再问一次常驻进程，代理那一行马上写上就绪没有
        let proxy = ops.iter().any(|op| matches!(op, Op::SetProxy { .. }));
        let batch = self.sending_batch(&key);
        cx.spawn(async move |this, cx| {
            let result = conn.state_apply(ops).await;
            this.update(cx, |this, cx| match result {
                Ok(store) => {
                    let ours = this.sent(&key, batch, Some(store), cx);
                    if ours && proxy {
                        this.refresh_daemon(&key, cx);
                    }
                    if let Some(told) = told.filter(|_| ours) {
                        told.send(Ok(())).ok();
                    }
                }
                Err(err) => {
                    if this.sent(&key, batch, None, cx) {
                        let err = format!("{err:#}");
                        match told {
                            Some(told) => drop(told.send(Err(err))),
                            None => {
                                let text = tf!("保存失败：{err}", err);
                                cx.emit(Notice::Error(text.into()));
                            }
                        }
                        this.reload(&key, cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// 开始往电脑 `key` 交一批改动：给它一个号记着，有了回话拿这个号来销（[`Self::sent`]）。
    fn sending_batch(&mut self, key: &str) -> u64 {
        self.next_batch += 1;
        self.sending
            .entry(key.to_string())
            .or_default()
            .push(self.next_batch);
        self.next_batch
    }

    /// 交给电脑 `key` 的那一批改动有了回话（`store` 是它改完的那一份，没改成是 None）。这台上的都
    /// 交完了，才换上最新的一份：交的这会儿它推过来的（`held`）和回话里的，修订号大的那个。
    /// 交的途中这台换了、移除了（见 `forget_target`）的回话是原来那台的，不算，返回假。
    fn sent(
        &mut self,
        key: &str,
        batch: u64,
        store: Option<Store>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(batches) = self.sending.get_mut(key) else {
            return false;
        };
        let Some(at) = batches.iter().position(|id| *id == batch) else {
            return false;
        };
        batches.swap_remove(at);
        let done = batches.is_empty();
        if let Some(store) = store {
            self.hold(key, store);
        }
        if !done {
            return true;
        }
        self.sending.remove(key);
        if let Some(store) = self.held.remove(key) {
            self.store_arrived(key, store, cx);
        }
        self.settle(key);
        true
    }

    /// 先留着这一份（见 `sending`）：留修订号大的。
    fn hold(&mut self, key: &str, store: Store) {
        match self.held.get(key) {
            Some(held) if held.version > store.version => {}
            _ => drop(self.held.insert(key.to_string(), store)),
        }
    }

    /// 电脑 `key` 推来了一份现在的（订阅到的、重新读的）：正往它那里交改动时先留着（见 `sending`），
    /// 不然换上。
    fn store_pushed(&mut self, key: &str, store: Store, cx: &mut Context<Self>) {
        match self.sending.contains_key(key) {
            true => self.hold(key, store),
            false => self.store_arrived(key, store, cx),
        }
    }

    /// 电脑 `key` 的改动是不是都交到它那里了：没有攒着的、正在交的。
    fn settled(&self, key: &str) -> bool {
        !self.sending.contains_key(key) && self.pending.get(key).is_none_or(Vec::is_empty)
    }

    /// 电脑 `key` 的改动都交到了（或者本机的 kuaid 用不了、直接写进了状态文件）：放行等着的。
    fn settle(&mut self, key: &str) {
        if self.settled(key)
            && let Some(waiters) = self.waiters.remove(key)
        {
            for waiter in waiters {
                let _ = waiter.send(());
            }
        }
    }

    /// 等电脑 `key` 的改动都交到它那里（交没交成都放行；这台换了、移除了也放行）。请它连主机、存
    /// 密码之前要等：它照自己那份名单办，这边刚加的主机、刚改的地址它可能还没收到。
    pub fn synced(&mut self, key: &str) -> impl Future<Output = ()> + Send + use<> {
        let waiting = (!self.settled(key)).then(|| {
            let (tx, rx) = futures::channel::oneshot::channel();
            self.waiters.entry(key.to_string()).or_default().push(tx);
            rx
        });
        async move {
            if let Some(waiting) = waiting {
                let _ = waiting.await;
            }
        }
    }

    /// 等本机的改动都交到本机的 kuaid（[`Self::synced`]）。
    pub fn local_synced(&mut self) -> impl Future<Output = ()> + Send + use<> {
        self.synced(LOCAL)
    }

    /// 重新读一份那台电脑现在的。
    fn reload(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(conn) = self.links.get(key).cloned() else {
            return;
        };
        let key = key.to_string();
        cx.spawn(async move |this, cx| {
            if let Ok(store) = conn.state_get().await {
                this.update(cx, |this, cx| this.store_pushed(&key, store, cx))
                    .ok();
            }
        })
        .detach();
    }

    /// 本机的 kuaid 用不了时：直接读写状态文件。返回写成没有。
    fn write_local_file(&mut self, ops: Vec<Op>, cx: &mut Context<Self>) -> bool {
        // 和 kuaid 用同一把跨进程的锁：它其实还活着（只是这边连不上）时，谁也不拿旧的盖掉对方的
        let path = fr_core::store::path();
        match fr_core::store::update(&path, &ops, cfg!(windows)) {
            Ok(mut updated) => {
                updated.after.lay_own(self.local_machine.as_deref());
                self.store_arrived(LOCAL, updated.after, cx);
                true
            }
            Err(err) => {
                cx.emit(Notice::Error(format!("{err:#}").into()));
                // 界面上已经先改了：退回文件里的那份。文件读不了时一个工作区都没有，在内存里补一个：
                // 留给 `store_arrived` 补又要写文件，写不成再回到这里，一直转下去
                let mut store = fr_core::store::load(&path);
                store.lay_own(self.local_machine.as_deref());
                if store.workspaces.is_empty() {
                    let op = default_workspace(&store);
                    let _ = store.apply(&[op], cfg!(windows));
                }
                self.store_arrived(LOCAL, store, cx);
                false
            }
        }
    }

    /// 本机的 kuaid 连不上：攒着的改动直接写进状态文件。
    pub(crate) fn local_unavailable(&mut self, cx: &mut Context<Self>) {
        let ops = self.pending.remove(LOCAL).unwrap_or_default();
        if !ops.is_empty() {
            self.write_local_file(ops, cx);
        }
        self.settle(LOCAL);
    }

    /// 这个进程自己联网的（本机仓库的 git、检查更新、网址上的图片）跟着本机存的代理；别的主机上的由那台的常驻进程
    /// 带上。
    fn sync_proxy(&self) {
        let proxy = (self.machines.get(LOCAL)).and_then(|machine| machine.store.proxy());
        fr_core::proxy::follow(proxy.as_ref());
    }

    // ---- 预设（见 `presets.rs`） ----

    /// 各台电脑的预设有变化：界面读的那一份副本跟着换，给预设设的快捷键再绑一遍。
    fn sync_presets(&mut self, cx: &mut Context<Self>) {
        self.programs_turn = fr_core::program::turn();
        let machines = (self.machines.iter())
            .map(|(key, machine)| (key, self.machine_id(key), &machine.store));
        if crate::presets::sync(machines, cx) {
            crate::keymap::sync(&self.settings, cx);
        }
    }

    /// 哪台电脑上插件带来的程序变了（会话列表带着，见 [`fr_core::program::hosted`]）：内置预设跟着变。
    pub fn programs_changed(&mut self, cx: &mut Context<Self>) {
        if self.programs_turn != fr_core::program::turn() {
            self.sync_presets(cx);
            cx.notify();
        }
    }

    /// 电脑 `machine` 的预设现在能不能改：连着。本机的常驻进程还没接上时先攒着、用不了时直接写
    /// 状态文件，都能改。
    pub(crate) fn presets_writable(&self, machine: &str) -> bool {
        machine == LOCAL || self.live_conn(machine).is_some()
    }

    /// 换掉电脑 `machine` 的预设列表（None 是用内置的）和「默认运行」。改不了时说一声，返回假。
    pub(crate) fn set_presets(
        &mut self,
        machine: &str,
        presets: Option<Vec<fr_core::preset::Preset>>,
        default: String,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.presets_writable(machine) {
            let name = self.machine_name(machine);
            let text = tf!("{name} 未连接，无法修改。", name);
            cx.emit(Notice::Warning(text.into()));
            return false;
        }
        self.apply(machine, vec![Op::SetPresets { presets, default }], cx)
    }

    /// 同 [`Self::set_presets`]，等到那台电脑存成了才算，没成的回原因。
    pub(crate) fn set_presets_heard(
        &mut self,
        machine: &str,
        presets: Option<Vec<fr_core::preset::Preset>>,
        default: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        if !self.presets_writable(machine) {
            return Task::ready(Err(tr("主机未连接").to_string()));
        }
        self.apply_heard(machine, vec![Op::SetPresets { presets, default }], cx)
    }

    /// 和一台电脑接上了：先交攒着的改动（和旧设置里它上面的仓库），再订阅它的改动。
    /// 订阅的第一份就是改完的。
    pub(crate) fn machine_connected(
        &mut self,
        key: &str,
        conn: Arc<Connection>,
        cx: &mut Context<Self>,
    ) {
        // 同一个连接被几处等着，会来几次
        if self
            .links
            .get(key)
            .is_some_and(|old| Arc::ptr_eq(old, &conn))
        {
            return;
        }
        self.links.insert(key.to_string(), conn.clone());
        self.reconnects.remove(key);
        // 网是通的：停下来的那几台再试一次
        if key != LOCAL {
            self.try_given_up(cx);
        }
        cx.emit(crate::app_state::HostConnected(key.to_string()));
        let windows = conn.hello.os == "windows";
        let merge = merge_ops(&self.settings, key);
        let merging = !merge.is_empty();
        let mut ops = merge;
        ops.extend(self.pending.remove(key).unwrap_or_default());
        if !merging && split_relay(key).is_none() && key != LOCAL {
            self.note_merged(key);
        }
        let watch_key = key.to_string();
        // 定时任务另外订阅
        self.watch_tasks(key, conn.clone(), cx);
        if key == LOCAL {
            self.hand_over_secrets(&conn, cx);
            self.hand_over_ssh_secrets(&conn, cx);
        }
        let key = key.to_string();
        // 攒着的先交。另起一个任务：订阅的任务可能半路被丢掉（这台换了、认出是重复的），交的这一批
        // 照样要记完（见 `sending`）
        let (flushed_tx, flushed) = futures::channel::oneshot::channel::<()>();
        match ops.is_empty() {
            true => drop(flushed_tx.send(())),
            false => {
                let batch = self.sending_batch(&key);
                let (conn, key) = (conn.clone(), key.clone());
                cx.spawn(async move |this, cx| {
                    let applied = conn.state_apply(ops).await;
                    this.update(cx, |this, cx| {
                        match applied {
                            Ok(_) => {
                                if merging {
                                    this.note_merged(&key);
                                }
                            }
                            Err(err) => {
                                let text = tf!("保存失败：{err}", err = format!("{err:#}"));
                                cx.emit(Notice::Error(text.into()));
                            }
                        }
                        // 改完的那一份订阅的头一次推送就有
                        this.sent(&key, batch, None, cx);
                    })
                    .ok();
                    let _ = flushed_tx.send(());
                })
                .detach();
            }
        }
        let task = cx.spawn(async move |this, cx| {
            let _ = flushed.await;
            let mut updates = conn.state_watch();
            while let Some(update) = updates.next().await {
                let Ok(store) = update else {
                    break;
                };
                let arrived = this.update(cx, |this, cx| {
                    this.machines
                        .entry(key.clone())
                        .or_insert_with(|| Machine::new(Store::default(), windows))
                        .windows = windows;
                    this.store_pushed(&key, store, cx)
                });
                if arrived.is_err() {
                    return;
                }
            }
            this.update(cx, |this, cx| this.machine_dropped(&key, &conn, cx))
                .ok();
        });
        self.watches.insert(watch_key, task);
    }

    fn note_merged(&mut self, key: &str) {
        if !self.settings.merged_servers.iter().any(|id| id == key) {
            self.settings.merged_servers.push(key.to_string());
            self.save();
        }
    }

    /// 收到一份那台电脑现在的。
    pub fn store_arrived(&mut self, key: &str, store: Store, cx: &mut Context<Self>) {
        let windows = self
            .links
            .get(key)
            .map_or(key == LOCAL && cfg!(windows), |conn| {
                conn.hello.os == "windows"
            });
        // 经它连的那几台里，它改了地址、跳板机或者删掉了的：原来握手记下的标识、接好的连接都是
        // 原来那台的，不能再用来认电脑、交改动。本机名单里的主机见 `servers_changed`
        if key != LOCAL
            && split_relay(key).is_none()
            && let Some(old) = self.machines.get(key)
        {
            let every = |store: &Store| -> Vec<_> { store.every_server().cloned().collect() };
            for server in changed_routes(&every(&old.store), &every(&store)) {
                let relayed = relay_key(key, &server);
                self.forget_target(&relayed, false, cx);
                if self.settings.current.machine == relayed {
                    self.schedule_reconnect(&relayed, cx);
                }
            }
        }
        let heard = self.links.get(key).is_some_and(|conn| conn.is_alive());
        let machine = self
            .machines
            .entry(key.to_string())
            .or_insert_with(|| Machine::new(Store::default(), windows));
        machine.store = store;
        machine.live = true;
        machine.heard = heard;
        if key == LOCAL && machine.store.workspaces.is_empty() {
            // 每台电脑至少有一个工作区（别的电脑删光了也补一个）
            let op = default_workspace(&machine.store);
            self.apply(LOCAL, vec![op], cx);
        }
        if key == LOCAL {
            self.sync_proxy();
            self.refresh_servers(true, cx);
            self.sync_look(cx);
        }
        if self.settings.current.machine == key {
            self.resolve_current(cx);
            // 记下工作区现在的名字：下次启动连上之前，标题栏先用它
            let current = self.settings.current.clone();
            if let Some(name) = self.workspace(&current).map(|w| w.name.clone()) {
                let view = self.settings.view_mut(&current);
                if view.name != name {
                    view.name = name;
                    self.save();
                }
            }
        }
        self.sync_presets(cx);
        cx.notify();
    }

    /// 和一台电脑断开了：读到的留着、只读，过一会儿自己重连（断网、电脑睡眠时都会断，网回来要能
    /// 自己接上；原来只重连现在用的工作区所在的那台，别的服务器、它们上面的仓库标签页和终端一直断着）。
    /// 本机的照样能改（直接读写状态文件），也过一会儿重连。
    pub fn machine_dropped(&mut self, key: &str, conn: &Arc<Connection>, cx: &mut Context<Self>) {
        // 已经换上了新的连接（重连过了）：旧的断了不算
        if !self
            .links
            .get(key)
            .is_some_and(|link| Arc::ptr_eq(link, conn))
        {
            return;
        }
        self.links.remove(key);
        self.watches.remove(key);
        self.tasks_dropped(key);
        if key != LOCAL
            && let Some(machine) = self.machines.get_mut(key)
        {
            machine.live = false;
        }
        // 连接还在，只是订阅断了（推来的整份这一版读不了，等它换了版本才读得了）：隔久一点再订
        let first = match conn.is_alive() {
            true => RECONNECT_MAX,
            false => RECONNECT_FIRST,
        };
        self.schedule_reconnect_after(key, first, cx);
        cx.notify();
    }

    /// 断开了、连不上的这台要不要在后台接着连：本机总要；服务器要还在设置里（经别的电脑连的，要那台
    /// 的配置里还有它）。删掉了、改了地址的不连（改了地址的按新设置连，见 `forget_target`）。
    ///
    /// 常驻进程被人关闭了的也不连：每连一次都要登录一遍，等点「启动」。本机的不用登录，接着看，在别处启动了
    /// 就跟着连上。
    pub(crate) fn keep_trying(&self, key: &str) -> bool {
        key == LOCAL || (self.knows_server(key) && !self.daemon_closed(key))
    }

    /// 连这台刚失败了：值不值得过一会儿再试。连不上、超时、名字解析不了（多半是断网、电脑刚醒）值得，
    /// 毛病在本机这一段（本机的 kuaid 一时用不了）也值得；登录被拒绝、主机密钥不对要人来处理（见
    /// [`fr_channel::LoginFailure::needs_user`]）；登录上以后才出的错（kuaid 起不来、git 太旧）等也
    /// 等不好。本机的 kuaid、经别的电脑连的（错误只有一句话）一直试。
    pub(crate) fn worth_retrying(&self, key: &str) -> bool {
        if key == LOCAL {
            return true;
        }
        if self.server_disabled(key) {
            return false;
        }
        match split_relay(key) {
            // 经别的电脑连的：那台连不上、转接中途断了（没记登录失败）接着试；那边的 ssh 说登录
            // 被拒绝、主机密钥不对（后台重连时不许问，见 `connect_with`）要人来处理
            Some(_) => !self
                .last_login_failure(key)
                .is_some_and(|failure| failure.needs_user()),
            None => self.failed_briefly(key),
        }
    }

    /// 过一会儿重连，连不上隔得越来越久（2 秒起，最多 30 秒；窗口回到前台时马上试一次，见
    /// [`Self::retry_now`]）。每一轮里直接连的 ssh 连不上还先重试几次（`connect_with`）。断开了的、连不上的服务器都在这里接着连，连上以后它上面的仓库标签页、
    /// 终端跟着接上（[`HostConnected`]）。要密码的不弹窗：存着密码的照样连得上，没存的、登录被拒绝的
    /// 不再试，等用户点「重试」；几次都连不上的也停下（见 [`Self::keep_on`]）。不用了（删掉了、已经连上了）就不连了。
    pub(crate) fn schedule_reconnect(&mut self, key: &str, cx: &mut Context<Self>) {
        self.schedule_reconnect_after(key, RECONNECT_FIRST, cx);
    }

    fn schedule_reconnect_after(&mut self, key: &str, first: Duration, cx: &mut Context<Self>) {
        if self.reconnects.contains_key(key) || !self.keep_trying(key) {
            return;
        }
        let key = key.to_string();
        let task = cx.spawn({
            let key = key.clone();
            async move |this, cx| {
                let mut wait = first;
                loop {
                    cx.background_executor().timer(wait).await;
                    let connecting = this.update(cx, |this, cx| {
                        let linked = this.links.get(&key).is_some_and(|link| link.is_alive());
                        // 自己在重连：要密码、口令时不弹窗（只管这一次连接，别的操作照常问）
                        (this.keep_trying(&key) && !linked).then(|| match key == LOCAL {
                            true => this.connect_local(cx),
                            false => this.connect_with(&key, true, cx),
                        })
                    });
                    let Ok(Some(connecting)) = connecting else {
                        break;
                    };
                    if let Ok(conn) = connecting.await {
                        // 沿用的是还连着的那条（只是订阅断了）：没有「连上了」这一步，在这里重新订阅。
                        // 新连上的已经订阅了，不会再订一次
                        this.update(cx, |this, cx| {
                            if key == LOCAL || !this.ids().duplicate(&key) {
                                this.machine_connected(&key, conn, cx);
                            }
                        })
                        .ok();
                        break;
                    }
                    let again = this.update(cx, |this, cx| {
                        this.worth_retrying(&key) && this.keep_on(&key, cx)
                    });
                    if !again.unwrap_or(false) {
                        log::info!("Stopping automatic reconnection to {key}");
                        break;
                    }
                    // 窗口回到前台时马上试的那一次（`retry_now`，从 0 起）没连上：照常从
                    // RECONNECT_FIRST 等起，不然 0 翻倍还是 0，连不上的一直不停地连
                    wait = (wait * 2).clamp(RECONNECT_FIRST, RECONNECT_MAX);
                }
                // 不再连了（连上了、不用了、要人来处理）：从表里去掉，下次断开时还能再安排
                this.update(cx, |this, _| this.reconnects.remove(&key)).ok();
            }
        });
        self.reconnects.insert(key, task);
    }

    /// 窗口回到前台：在等着重连的马上试一次（人回来了，多半想马上用；断网时多半已经等到 30 秒一次了）。
    /// 隔几秒才算一次，来回切窗口不会一直连。
    pub fn retry_now(&mut self, cx: &mut Context<Self>) {
        if (self.given_up_kicked).is_none_or(|at| at.elapsed() >= GIVEN_UP_GAP) {
            self.given_up_kicked = Some(Instant::now());
            self.try_given_up(cx);
        }
        if self.reconnects.is_empty()
            || self
                .reconnect_kicked
                .is_some_and(|at| at.elapsed() < RECONNECT_KICK_GAP)
        {
            return;
        }
        self.reconnect_kicked = Some(Instant::now());
        let keys: Vec<String> = self.reconnects.keys().cloned().collect();
        for key in keys {
            // 正在连的那一次不打断
            if matches!(self.status(&key), ConnStatus::Connecting) {
                continue;
            }
            self.reconnects.remove(&key);
            self.schedule_reconnect_after(&key, Duration::ZERO, cx);
        }
    }

    // ---- 读 ----

    pub fn machine(&self, key: &str) -> Option<&Machine> {
        self.machines.get(key)
    }

    /// 电脑 `key` 列表里的仓库（这边的写法）。没读到过（没连上）是 None。
    pub fn repos_on(&self, key: &str) -> Option<Vec<RepoEntry>> {
        let machine = self.machines.get(key)?;
        Some(
            machine
                .store
                .repos
                .iter()
                .map(|path| own_entry(key, machine.windows, path))
                .collect(),
        )
    }

    /// 能不能改电脑 `key` 保存的东西：本机总能，服务器要连着。
    pub fn writable(&self, key: &str) -> bool {
        key == LOCAL || self.machines.get(key).is_some_and(|machine| machine.live)
    }

    /// 电脑的名字：本机、服务器名；经服务器连的是它在那台服务器上的名字。
    pub fn machine_name(&self, key: &str) -> SharedString {
        if key == LOCAL {
            return tr("本机").into();
        }
        match split_relay(key) {
            Some((via, server)) => self
                .machines
                .get(via)
                .and_then(|machine| machine.store.server(server))
                .map_or_else(|| "?".into(), |server| server.name.clone().into()),
            None => match self.server(key) {
                Some(server) => server.name.clone().into(),
                // 自动列出的还没列到：编号的最后一段
                None => {
                    (key.splitn(3, '.').nth(2)).map_or("?".into(), |own| own.to_string().into())
                }
            },
        }
    }

    /// 是本机、本机配置的服务器，或者经它们连的服务器（要那台的配置里还有它）。
    pub fn knows_server(&self, key: &str) -> bool {
        match split_relay(key) {
            Some((via, server)) => self
                .machines
                .get(via)
                .is_some_and(|machine| machine.store.server(server).is_some()),
            None => key == LOCAL || self.server(key).is_some(),
        }
    }

    /// 电脑 `key` 上的会话 `term` 的会话号；旧版主机没有。
    pub fn session_number(&self, key: &str, term: &str) -> Option<String> {
        fr_core::session_no::full(&self.machines.get(key)?.store.codes, term)
    }

    /// 电脑 `from` 上写着的会话号 `number` 指的会话：在哪台电脑（键）、它的编号。本机连得到的先认，
    /// 再看 `from` 的主机列表（经它连）。
    pub fn locate_number(&self, from: &str, number: &str) -> Option<(String, String)> {
        [LOCAL, from].into_iter().find_map(|base| {
            let store = &self.machines.get(base)?.store;
            let at = fr_front::interlink::locate(store, number)?;
            let key = match (at.server.is_empty(), base == LOCAL) {
                (true, _) => base.to_string(),
                (false, true) => at.server,
                (false, false) => relay_key(base, &at.server),
            };
            Some((key, at.term))
        })
    }

    /// 经服务器连的服务器在那台服务器上的配置。
    pub fn relayed_server(&self, key: &str) -> Option<&fr_core::store::Server> {
        let (via, server) = split_relay(key)?;
        self.machines.get(via)?.store.server(server)
    }

    /// 仓库显示的名字：它所在的电脑上给它起的名字；没起、或者那台还没连上，是目录名。
    pub fn repo_name(&self, entry: &RepoEntry) -> SharedString {
        // 不绑仓库的会话的目录：不是仓库，写「临时会话」和建它的时间
        if fr_core::protocol::is_session_dir(&entry.path) {
            return tf!("临时会话 {when}", when = session_dir_when(&entry.path)).into();
        }
        self.machines
            .get(machine_of(entry))
            .and_then(|machine| machine.store.name_of(&entry.path, machine.windows))
            .map_or_else(
                || entry.name().to_string().into(),
                |name| name.to_string().into(),
            )
    }

    /// 标签页上显示的名字：仓库的名字，服务器上的再加服务器名。
    pub fn repo_title(&self, entry: &RepoEntry) -> SharedString {
        let name = self.repo_name(entry);
        match &entry.server {
            None => name,
            Some(id) => format!("{name} · {}", self.machine_name(id)).into(),
        }
    }

    /// 这个仓库在列表里哪个仓库的目录下面（同一台电脑的列表里、不是它自己）。子仓库的标签页、
    /// 标签上同名时写的说明用；不是子仓库是 None。
    pub(crate) fn root_of(&self, entry: &RepoEntry) -> Option<RepoEntry> {
        self.repos_on(machine_of(entry))?
            .into_iter()
            .find(|root| root != entry && root.contains(entry))
    }

    /// 悬停提示里的名字：经服务器连的写明经由哪台。
    pub fn repo_tip(&self, entry: &RepoEntry) -> SharedString {
        let title = self.repo_title(entry);
        match entry.server.as_deref().and_then(split_relay) {
            Some((via, _)) => {
                tf!("{title}（经由 {via}）", title, via = self.machine_name(via)).into()
            }
            None => title,
        }
    }

    /// 工作区（它所在的电脑上读到的）；没读到是 None。
    pub(crate) fn workspace(&self, key: &WorkspaceKey) -> Option<&Workspace> {
        self.machines
            .get(&key.machine)?
            .store
            .workspaces
            .iter()
            .find(|workspace| workspace.id == key.id)
    }

    /// 工作区的名字：读到了用读到的，没读到用上次记下的。
    pub fn workspace_name(&self, key: &WorkspaceKey) -> SharedString {
        match self.workspace(key) {
            Some(workspace) => workspace.name.clone().into(),
            None => self
                .settings
                .view(key)
                .map(|view| view.name.clone())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| tr("工作区").to_string())
                .into(),
        }
    }

    /// 项目里的仓库（这边的写法，同一台电脑只用一个键），按加进来的先后；没读到是空的。普通目录不算。
    /// 两种写法指的是同一个仓库（比如 A 自己的和经 A 配置的「A」的）只列一次。
    pub fn members(&self, key: &WorkspaceKey) -> Vec<RepoEntry> {
        let ids = self.ids();
        let mut members: Vec<RepoEntry> = Vec::new();
        let repos = self.workspace(key).map_or(&[][..], |w| &w.repos);
        for repo in repos.iter().filter(|repo| !repo.plain) {
            let entry = ids.member(&key.machine, repo);
            if !members.contains(&entry) {
                members.push(entry);
            }
        }
        members
    }

    /// 标题栏上开着的标签页（全局一份）。
    pub fn tabs(&self) -> &Tabs {
        self.settings.tabs()
    }

    /// 包含这个仓库的第一个工作区（读到了的电脑上，本机的在前）。子仓库算它所在的仓库的。
    /// 标签页右键的「在工作区页中显示」用。
    pub fn workspace_of(&self, entry: &RepoEntry) -> Option<WorkspaceKey> {
        let mut machines: Vec<&String> = self.machines.keys().collect();
        machines.sort_by(|a, b| (a.as_str() != LOCAL, a).cmp(&(b.as_str() != LOCAL, b)));
        let keys: Vec<WorkspaceKey> = machines
            .into_iter()
            .flat_map(|machine| self.workspaces_on(machine).unwrap_or_default())
            .map(|(key, _, _)| key)
            .collect();
        let find = |wanted: &dyn Fn(&RepoEntry) -> bool| {
            keys.iter()
                .find(|key| self.members(key).iter().any(wanted))
                .cloned()
        };
        find(&|member| member == entry).or_else(|| find(&|member| member.contains(entry)))
    }

    /// 电脑 `machine` 保存的那份状态，和它是不是 Windows；没读到是 None。
    pub fn store_on(&self, machine: &str) -> Option<(&Store, bool)> {
        let loaded = self.machines.get(machine)?;
        Some((&loaded.store, loaded.windows))
    }

    /// 目录 `path` 在电脑 `machine` 的项目里是什么身份。
    pub fn stand(&self, machine: &str, path: &str) -> Stand {
        self.store_on(machine)
            .map_or_else(Stand::default, |(store, windows)| {
                fr_front::projects::stand(store, path, windows)
            })
    }

    /// 一台电脑上的全部工作区：键、名字、有几个仓库。没读到是 None。
    pub fn workspaces_on(&self, machine: &str) -> Option<Vec<(WorkspaceKey, String, usize)>> {
        let loaded = self.machines.get(machine)?;
        Some(
            loaded
                .store
                .workspaces
                .iter()
                .map(|w| {
                    (
                        WorkspaceKey::new(machine, &w.id),
                        w.name.clone(),
                        w.repos.len(),
                    )
                })
                .collect(),
        )
    }

    // ---- 工作区 ----

    /// 工作区页上选中一个工作区（下次打开这一页还是它）。只是选中，标签页不动。
    pub(crate) fn set_current(&mut self, key: WorkspaceKey, cx: &mut Context<Self>) {
        let name = self.workspace(&key).map(|w| w.name.clone());
        let view = self.settings.view_mut(&key);
        if let Some(name) = name {
            view.name = name;
        }
        view.used_at = now_millis();
        if !key.is_local() && !self.settings.used_machines.contains(&key.machine) {
            self.settings.used_machines.push(key.machine.clone());
        }
        self.settings.current = key;
        self.save();
        cx.notify();
    }

    /// 现在用的工作区不在了（别的电脑删了、还没定）：换一个。那台电脑还连着就换成它上面的第一个，
    /// 不然回到本机最近用的那个。服务器还没连上的先不动，连上了再看。
    pub fn resolve_current(&mut self, cx: &mut Context<Self>) {
        let key = self.settings.current.clone();
        let next = match self.machines.get(&key.machine) {
            Some(machine) if machine.store.workspaces.iter().any(|w| w.id == key.id) => return,
            Some(machine) if machine.live && !key.is_local() => machine
                .store
                .workspaces
                .first()
                .map(|w| WorkspaceKey::new(&key.machine, &w.id)),
            Some(_) => None,
            None if !key.is_local() => return,
            None => None,
        };
        let next = next.unwrap_or_else(|| self.recent_local());
        if next != key && !next.id.is_empty() {
            self.set_current(next, cx);
        }
    }

    /// 本机最近用的工作区；都没用过就是第一个。
    pub(crate) fn recent_local(&self) -> WorkspaceKey {
        let Some(local) = self.machines.get(LOCAL) else {
            return WorkspaceKey::default();
        };
        let exists = |id: &str| local.store.workspaces.iter().any(|w| w.id == id);
        self.settings
            .views
            .iter()
            .filter(|view| view.key.is_local() && exists(&view.key.id))
            .max_by_key(|view| view.used_at)
            .map(|view| view.key.clone())
            .or_else(|| {
                local
                    .store
                    .workspaces
                    .first()
                    .map(|w| WorkspaceKey::new(LOCAL, &w.id))
            })
            .unwrap_or_default()
    }

    /// 在电脑 `machine` 上新建一个空的工作区，返回它；名字和那台上已有的重了就在后面加数字。
    /// 那台这次还没连上：先记着，连上了再交（名字这时查不了重）。断开着建不了，是 None。
    pub fn add_workspace(
        &mut self,
        machine: &str,
        name: &str,
        cx: &mut Context<Self>,
    ) -> Option<WorkspaceKey> {
        let (name, id) = {
            let empty = Store::default();
            let store = self
                .machines
                .get(machine)
                .map_or(&empty, |loaded| &loaded.store);
            let names = store.workspaces.iter().map(|w| w.name.as_str());
            (unique_name(name, names), new_workspace_id(store))
        };
        let op = Op::AddWorkspace {
            id: id.clone(),
            name: name.clone(),
        };
        if !self.apply(machine, vec![op], cx) {
            return None;
        }
        // 那台连上之前，标题栏和菜单先用这个名字
        let key = WorkspaceKey::new(machine, &id);
        self.settings.view_mut(&key).name = name;
        Some(key)
    }

    pub fn rename_workspace(&mut self, key: &WorkspaceKey, name: &str, cx: &mut Context<Self>) {
        let Some(loaded) = self.machines.get(&key.machine) else {
            return;
        };
        let others = loaded
            .store
            .workspaces
            .iter()
            .filter(|w| w.id != key.id)
            .map(|w| w.name.as_str());
        let name = unique_name(name, others);
        let id = key.id.clone();
        self.apply(&key.machine, vec![Op::RenameWorkspace { id, name }], cx);
    }

    /// 那台电脑上有几个工作区（没读到是 0）。
    pub fn workspace_count(&self, machine: &str) -> usize {
        self.machines
            .get(machine)
            .map_or(0, |loaded| loaded.store.workspaces.len())
    }

    /// 删掉一个工作区（里面的仓库还在列表里）。每台电脑至少留一个，调用方先看过。
    pub fn remove_workspace(&mut self, key: &WorkspaceKey, cx: &mut Context<Self>) -> bool {
        if self.workspace_count(&key.machine) <= 1 {
            return false;
        }
        let id = key.id.clone();
        let removed = self.apply(&key.machine, vec![Op::RemoveWorkspace { id }], cx);
        if removed {
            self.settings.views.retain(|view| view.key != *key);
            self.save();
        }
        removed
    }

    // ---- 仓库 ----

    /// 仓库进它所在那台电脑的列表（已经在了不动）。那台还没连上就等连上了再加。
    pub fn add_repo(&mut self, entry: RepoEntry, cx: &mut Context<Self>) {
        let machine = machine_of(&entry).to_string();
        let listed = self
            .machines
            .get(&machine)
            .is_some_and(|loaded| loaded.store.has_repo(&entry.path, loaded.windows));
        if !listed && (self.writable(&machine) || !self.machines.contains_key(&machine)) {
            self.apply(&machine, vec![Op::AddRepo { path: entry.path }], cx);
        }
    }

    /// 认出来的仓库（会话里点到的文件在它里面、会话开在它里面、刚初始化的）登记进列表；主机 `host` 的
    /// 窗口原来当普通目录的，不再当普通目录。
    pub fn adopt_repo(&mut self, host: &str, entry: &RepoEntry, cx: &mut Context<Self>) {
        log::info!("Adding to repository list: {}", entry.path);
        self.add_repo(entry.clone(), cx);
        self.edit_host_view(host, cx, |view| {
            (view.form.dirs).retain(|dir| !fr_core::repo_tabs::same_path(dir, &entry.path))
        });
    }

    /// 从它所在那台电脑的列表里去掉仓库（仓库本身不动）；各台电脑的工作区里有它的也去掉。
    pub fn remove_repo(&mut self, entry: &RepoEntry, cx: &mut Context<Self>) {
        let machine = machine_of(entry).to_string();
        let path = entry.path.clone();
        if !self.apply(&machine, vec![Op::RemoveRepo { path }], cx) {
            return;
        }
        // 别的电脑上的工作区里放着它的（比如本机的工作区里有 B 上的这个仓库，A 的工作区里有
        // 经 A 配置的「本机」放进去的本机的这个仓库）
        let mut elsewhere: Vec<(String, Vec<Op>)> = Vec::new();
        let ids = self.ids();
        for (key, loaded) in &self.machines {
            if *key == machine || !loaded.live {
                continue;
            }
            let ops: Vec<Op> = loaded
                .store
                .workspaces
                .iter()
                .flat_map(|w| {
                    w.repos
                        .iter()
                        .filter(|repo| ids.member(key, repo) == *entry)
                        .map(|repo| Op::RemoveFromWorkspace {
                            id: w.id.clone(),
                            repo: repo.clone(),
                        })
                })
                .collect();
            if !ops.is_empty() {
                elsewhere.push((key.clone(), ops));
            }
        }
        for (key, ops) in elsewhere {
            self.apply(&key, ops, cx);
        }
        self.settings.forget_repo(entry);
        self.save();
    }

    /// 给仓库起名字（只改显示，目录不动），存在它所在的电脑上；空的、和目录名一样就是不要了。
    pub fn rename_repo(&mut self, entry: &RepoEntry, name: &str, cx: &mut Context<Self>) {
        let name = name.trim();
        let name = (!name.is_empty() && name != entry.name()).then(|| name.to_string());
        let path = entry.path.clone();
        self.apply(machine_of(entry), vec![Op::RenameRepo { path, name }], cx);
    }

    /// 把仓库放进工作区 `key`（已经在了不动）。那台电脑访问不到这个仓库的（本机的仓库放进没有配置
    /// 本机的服务器的工作区）放不进，返回假。
    pub fn add_to_workspace(
        &mut self,
        key: &WorkspaceKey,
        entry: &RepoEntry,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(repo) = self.ids().member_ref(&key.machine, entry) else {
            return false;
        };
        if self.members(key).contains(entry) {
            return true;
        }
        let id = key.id.clone();
        self.apply(&key.machine, vec![Op::AddToWorkspace { id, repo }], cx)
    }

    /// 把仓库从工作区 `key` 去掉（它还在列表里，别的工作区里的也不动，开着的标签页也不关）。
    /// 工作区里几种写法指的都是它的，一起去掉。
    pub fn remove_from_workspace(
        &mut self,
        key: &WorkspaceKey,
        entry: &RepoEntry,
        cx: &mut Context<Self>,
    ) -> bool {
        let ops: Vec<Op> = {
            let ids = self.ids();
            self.workspace(key)
                .map_or(&[][..], |w| &w.repos)
                .iter()
                .filter(|repo| ids.member(&key.machine, repo) == *entry)
                .map(|repo| Op::RemoveFromWorkspace {
                    id: key.id.clone(),
                    repo: repo.clone(),
                })
                .collect()
        };
        if ops.is_empty() {
            return false;
        }
        self.apply(&key.machine, ops, cx)
    }

    // ---- 标签页（全局一份，只记在这台电脑上） ----

    /// 记下开着的标签页和显示着的那一页。
    pub fn set_tabs(&mut self, repos: Vec<RepoEntry>, front: Front) {
        let tabs = self.settings.tabs_mut();
        if tabs.repos != repos || tabs.front != front {
            // 重新打开了的不算「关掉的」了
            tabs.closed.retain(|e| !repos.contains(e));
            tabs.pinned.retain(|e| repos.contains(e));
            tabs.repos = repos;
            tabs.front = front;
            self.save();
        }
    }

    /// 标签页换了一种写法（经别的电脑连的那台认出来是哪一台了）：各主机各组标签行上固定的、
    /// 排过的先后跟着换（[`crate::settings::TabOrder::remap`]）。原来只改旧版的固定记录，标签行
    /// 早就不读它了，换过写法的仓库丢了固定和先后。
    pub fn repin(&mut self, from: &RepoEntry, to: &RepoEntry, cx: &mut Context<Self>) {
        let tabs = self.settings.tabs_mut();
        if tabs.is_pinned(from) && !tabs.is_pinned(to) {
            tabs.pinned.push(to.clone());
        }
        let mut changed = false;
        for view in self.settings.host_views.values_mut() {
            for order in view.tabs.values_mut() {
                changed |= order.remap(from, to);
            }
        }
        if changed {
            self.save_soon(cx);
        }
    }

    /// 最近关掉的仓库标签页，最近的在前。
    pub fn closed_tabs(&self) -> Vec<RepoEntry> {
        self.tabs().closed.iter().rev().cloned().collect()
    }

    /// 各台电脑列表里的仓库（读到了的），本机的在前，再是本机配置的服务器、经服务器连的。
    /// 快速打开里列的就是这些。经服务器连的那台认出来是重复的不列（见 [`Identities`]）。
    pub fn all_repos(&self) -> Vec<RepoEntry> {
        let ids = self.ids();
        let mut machines: Vec<&String> = self
            .machines
            .keys()
            .filter(|key| !ids.duplicate(key))
            .collect();
        machines.sort_by(|a, b| {
            let rank = |key: &str| (key != LOCAL, split_relay(key).is_some());
            (rank(a), a).cmp(&(rank(b), b))
        });
        let mut repos: Vec<RepoEntry> = Vec::new();
        let mut seen: std::collections::HashSet<RepoEntry> = std::collections::HashSet::new();
        for machine in machines {
            for entry in self.repos_on(machine).unwrap_or_default() {
                if seen.insert(entry.clone()) {
                    repos.push(entry);
                }
            }
        }
        repos
    }
}

#[cfg(test)]
mod tests {
    // 不能 `use super::*`：gpui_kit 里也有个叫 test 的属性宏，会盖住标准库的 #[test]
    use super::{
        Identities, LOCAL, Machine, WorkspaceKey, changed_routes, machine_of, member_entry,
        member_ref, merge_ops, migration_ops, split_relay,
    };
    use crate::settings::{Front, RepoEntry, Settings};
    use fr_core::store::{Op, RepoRef, Store, Workspace};
    use std::collections::HashMap;

    #[test]
    fn 临时会话的目录名写成时间() {
        use super::session_dir_when as when;
        assert_eq!(when("/home/a/.kuai/sessions/20261201-2315"), "12-01 23:15");
        assert_eq!(
            when("C:\\Users\\a\\.kuai\\sessions\\20261201-0905-2"),
            "12-01 09:05 #2"
        );
        assert_eq!(when("/home/a/.kuai/sessions/20261201-2315/"), "12-01 23:15");
        // 不是这个样子的原样写
        assert_eq!(when("/home/a/.kuai/sessions/notes"), "notes");
        assert_eq!(when("/home/a/.kuai/sessions/2026-12-01"), "2026-12-01");
    }

    #[test]
    fn 经由的那台改了谁的路() {
        let server = |id: &str, destination: &str, jump: Option<&str>| fr_core::store::Server {
            id: id.into(),
            name: id.into(),
            destination: destination.into(),
            forward_agent: false,
            password_auth: false,
            identity_file: None,
            jump: jump.map(String::from),
            machine: Some("m".into()),
            ..Default::default()
        };
        let old = vec![
            server("a", "10.0.0.1", None),
            server("b", "10.0.0.2", Some("a")),
            server("c", "10.0.0.3", Some("b")),
            server("d", "10.0.0.4", None),
            server("e", "10.0.0.5", None),
        ];
        // a 改了地址：经 a 连的 b、经 b 连的 c 也算；e 删掉了；名字、标识变了不算；新加的不算
        let mut new = vec![
            server("a", "10.0.9.1", None),
            server("b", "10.0.0.2", Some("a")),
            server("c", "10.0.0.3", Some("b")),
            server("d", "10.0.0.4", None),
            server("f", "10.0.0.6", None),
        ];
        new[3].name = "改了名字".into();
        new[3].machine = None;
        let mut changed = changed_routes(&old, &new);
        changed.sort();
        assert_eq!(changed, ["a", "b", "c", "e"]);
        assert!(changed_routes(&old, &old).is_empty());
    }

    /// 2.1 以前设置里的主机名单交给本机的 kuaid：已有的照设置里的换，没有的加；跳板机排到经它连的
    /// 前面；跳板机不在了、绕成圈的改为直接连；没有地址的不交。
    #[test]
    fn 旧设置里的主机名单交给本机_跳板机先交_交不了的改为直接连() {
        use super::handover_ops;
        let old = |id: &str, jump: Option<&str>| crate::settings::Server {
            id: id.into(),
            name: id.into(),
            destination: format!("u@{id}"),
            jump: jump.map(str::to_string),
            machine: Some(format!("m-{id}")),
            ..Default::default()
        };
        // 本机 kuaid 记着的（2.1 每次启动整表换给它的那份）：a 的名字还是旧的
        let mut store = Store::default();
        let listed = fr_core::store::Server {
            name: "旧名字".into(),
            ..old("a", None).stored()
        };
        (store.apply(&[Op::AddServer { server: listed }], false)).unwrap();
        // 设置里：c 经 b、b 经 a，都排在 a 前面；d 的跳板机不在了；e、f 互相绕；g 没有地址
        let mut list = vec![
            old("c", Some("b")),
            old("b", Some("a")),
            old("a", None),
            old("d", Some("gone")),
            old("e", Some("f")),
            old("f", Some("e")),
            old("g", None),
        ];
        list[6].destination = String::new();
        let ops = handover_ops(&store, &list);
        assert!(store.apply(&ops, false).unwrap());
        let got: Vec<(&str, Option<&str>)> = (store.servers.iter())
            .map(|server| (server.id.as_str(), server.jump.as_deref()))
            .collect();
        assert_eq!(
            got,
            [
                ("a", None),
                ("b", Some("a")),
                ("c", Some("b")),
                ("d", None),
                ("e", None),
                ("f", Some("e")),
            ]
        );
        // 已有的换成设置里的；它是哪台电脑都留着
        assert_eq!(store.servers[0].name, "a");
        let machines: Vec<Option<&str>> = (store.servers.iter())
            .map(|server| server.machine.as_deref())
            .collect();
        let expected = ["m-a", "m-b", "m-c", "m-d", "m-e", "m-f"].map(Some);
        assert_eq!(machines, expected);
        // 没交成、下次启动再交一遍：名单不变
        let again = handover_ops(&store, &list);
        assert!(!store.apply(&again, false).unwrap());
    }

    const L: &str = "1111aaaa1111aaaa1111aaaa1111aaaa";
    const A: &str = "2222bbbb2222bbbb2222bbbb2222bbbb";
    const B: &str = "3333cccc3333cccc3333cccc3333cccc";
    const X: &str = "4444dddd4444dddd4444dddd4444dddd";

    /// 本机（Windows，标识 L）配置了 sA（A）、sB（B）、sC（还没连上过）。sA 配置了 s1 = B、s2 = 本机、
    /// s3 = sA 自己（换了个用户名）、s4（sA 也没连上过，不知道是哪台）、s5 = 一台本机没配置的 X；
    /// 它的工作区里有自己的仓库、经 s2 放进去的本机仓库（大小写和斜杠不一样）、经 s1 放进去的 sB 的。
    struct World {
        servers: Vec<crate::settings::Server>,
        machines: HashMap<String, Machine>,
        live: HashMap<String, String>,
    }

    impl World {
        fn new() -> World {
            let server = |id: &str, machine: Option<&str>| crate::settings::Server {
                id: id.into(),
                name: id.into(),
                destination: format!("u@{id}"),
                machine: machine.map(str::to_string),
                ..Default::default()
            };
            let relayed = |id: &str, machine: Option<&str>| fr_core::store::Server {
                id: id.into(),
                name: id.into(),
                destination: format!("u@{id}"),
                machine: machine.map(str::to_string),
                ..Default::default()
            };
            let on = |server: Option<&str>, path: &str| RepoRef {
                server: server.map(str::to_string),
                path: path.into(),
                ..RepoRef::default()
            };
            let local = Store {
                repos: vec![r"C:\src\erp".into(), r"C:\src\web".into()],
                ..Store::default()
            };
            let a = Store {
                repos: vec!["/srv/a".into()],
                servers: vec![
                    relayed("s1", Some(B)),
                    relayed("s2", Some(L)),
                    relayed("s3", Some(A)),
                    relayed("s4", None),
                    relayed("s5", Some(X)),
                ],
                workspaces: vec![Workspace {
                    id: "w".into(),
                    name: "交付".into(),
                    repos: vec![
                        on(None, "/srv/a"),
                        on(Some("s2"), "c:/src/ERP"),
                        on(Some("s1"), "/srv/b"),
                        on(Some("s3"), "/srv/a"),
                        on(Some("s4"), "/srv/d"),
                    ],
                    ..Workspace::default()
                }],
                ..Store::default()
            };
            let b = Store {
                repos: vec!["/srv/b".into()],
                ..Store::default()
            };
            World {
                servers: vec![
                    server("sA", Some(A)),
                    server("sB", Some(B)),
                    server("sC", None),
                ],
                machines: HashMap::from([
                    (LOCAL.to_string(), Machine::new(local, true)),
                    ("sA".to_string(), Machine::new(a, false)),
                    ("sB".to_string(), Machine::new(b, false)),
                ]),
                live: HashMap::new(),
            }
        }

        fn ids(&self) -> Identities<'_> {
            Identities {
                local: Some(L),
                live: &self.live,
                servers: self.servers.iter().collect(),
                machines: &self.machines,
            }
        }
    }

    #[test]
    fn 经由别的电脑连的那台_认出来是谁就换成谁的键() {
        let mut world = World::new();
        let ids = world.ids();
        assert_eq!(ids.canonical("sA>s1"), "sB", "本机直接配置了的那台");
        assert_eq!(ids.canonical("sA>s2"), LOCAL, "就是本机");
        assert_eq!(ids.canonical("sA>s3"), "sA", "就是它经由的那台");
        assert_eq!(ids.canonical("sA>s4"), "sA>s4", "认不出来的照常");
        assert_eq!(ids.canonical("sA>s5"), "sA>s5", "别的电脑，本机没配置");
        assert_eq!(ids.canonical("sB"), "sB");
        assert_eq!(ids.canonical(LOCAL), LOCAL);
        assert!(ids.duplicate("sA>s2") && !ids.duplicate("sA>s4") && !ids.duplicate("sA"));
        // 服务器页：重复的不列，认不出来的、别的电脑照常挂在 sA 下面
        assert_eq!(
            ids.machine_keys(),
            [LOCAL, "sA", "sA>s4", "sA>s5", "sB", "sC"]
        );
        // 经 sA 连上 s4 以后握手报的是本机：也认出来了
        world.live.insert("sA>s4".into(), L.into());
        assert_eq!(world.ids().canonical("sA>s4"), LOCAL);
        assert_eq!(
            world.ids().machine_keys(),
            [LOCAL, "sA", "sA>s5", "sB", "sC"]
        );
        // 本机配置了两次同一台：换成第一个
        world.servers.push(crate::settings::Server {
            id: "sB2".into(),
            machine: Some(B.into()),
            ..Default::default()
        });
        assert_eq!(world.ids().canonical("sA>s1"), "sB");
    }

    #[test]
    fn 工作区里的仓库按它所在的那台写_反过来也写得回去() {
        let world = World::new();
        let ids = world.ids();
        let entry = |server: Option<&str>, path: &str| RepoEntry {
            server: server.map(str::to_string),
            path: path.into(),
        };
        let on = |server: Option<&str>, path: &str| RepoRef {
            server: server.map(str::to_string),
            path: path.into(),
            ..RepoRef::default()
        };
        // 经 s2（本机）放进去的：就是本机的那个仓库，用本机列表里的写法
        assert_eq!(
            ids.member("sA", &on(Some("s2"), "c:/src/ERP")),
            entry(None, r"C:\src\erp")
        );
        // 不在本机列表里的（子仓库）：本机是 Windows 时换成反斜杠
        let sub = ids.member("sA", &on(Some("s2"), "C:/src/erp/libs/sdk"));
        let expected = match cfg!(windows) {
            true => r"C:\src\erp\libs\sdk",
            false => "C:/src/erp/libs/sdk",
        };
        assert_eq!(sub, entry(None, expected));
        assert_eq!(
            ids.member("sA", &on(Some("s1"), "/srv/b")),
            entry(Some("sB"), "/srv/b")
        );
        assert_eq!(
            ids.member("sA", &on(Some("s3"), "/srv/a")),
            entry(Some("sA"), "/srv/a")
        );
        assert_eq!(
            ids.member("sA", &on(None, "/srv/a")),
            entry(Some("sA"), "/srv/a")
        );
        assert_eq!(
            ids.member("sA", &on(Some("s4"), "/srv/d")),
            entry(Some("sA>s4"), "/srv/d")
        );

        // 反过来：工作区里已经有的，用它原来的写法（移出时才对得上）
        assert_eq!(
            ids.member_ref("sA", &entry(None, r"C:\src\erp")),
            Some(on(Some("s2"), "c:/src/ERP"))
        );
        // 还没放进去的本机仓库：经 sA 配置的本机，写正斜杠（本机是 Windows 时）
        let web = match cfg!(windows) {
            true => "C:/src/web",
            false => r"C:\src\web",
        };
        assert_eq!(
            ids.member_ref("sA", &entry(None, r"C:\src\web")),
            Some(on(Some("s2"), web))
        );
        assert_eq!(
            ids.member_ref("sA", &entry(Some("sB"), "/srv/b")),
            Some(on(Some("s1"), "/srv/b"))
        );
        assert_eq!(
            ids.member_ref("sA", &entry(Some("sB"), "/srv/b2")),
            Some(on(Some("s1"), "/srv/b2"))
        );
        assert_eq!(
            ids.member_ref("sA", &entry(Some("sA"), "/srv/a")),
            Some(on(None, "/srv/a"))
        );
        // 访问不到的：sA 没配置 sC；本机的工作区放不进经 sA 连的；sB 没配置本机
        assert_eq!(ids.member_ref("sA", &entry(Some("sC"), "/x")), None);
        assert_eq!(ids.member_ref(LOCAL, &entry(Some("sA>s4"), "/srv/d")), None);
        assert_eq!(ids.member_ref("sB", &entry(None, r"C:\src\erp")), None);
        // 本机的工作区里写法和以前一样
        assert_eq!(
            ids.member_ref(LOCAL, &entry(Some("sB"), "/srv/b")),
            Some(on(Some("sB"), "/srv/b"))
        );
    }

    fn entry(server: Option<&str>, path: &str) -> RepoEntry {
        RepoEntry {
            server: server.map(str::to_string),
            path: path.into(),
        }
    }

    #[test]
    fn 各台电脑的写法和这边的仓库一一对应() {
        let on_b = RepoRef {
            server: Some("sb".into()),
            path: "/data/deploy".into(),
            ..RepoRef::default()
        };
        // 本机的工作区：和原来一样
        assert_eq!(
            member_entry(LOCAL, true, &RepoRef::local(r"C:\src\kuai")),
            entry(None, r"C:\src\kuai")
        );
        assert_eq!(
            member_entry(LOCAL, true, &on_b),
            entry(Some("sb"), "/data/deploy")
        );
        // A 的工作区：A 自己的仓库换成正斜杠，A 配置的服务器上的经 A 连
        let own = member_entry("sa", true, &RepoRef::local(r"C:\work\wms"));
        assert_eq!(own, entry(Some("sa"), "C:/work/wms"));
        let relayed = member_entry("sa", true, &on_b);
        assert_eq!(relayed, entry(Some("sa>sb"), "/data/deploy"));
        // 反过来
        assert_eq!(member_ref("sa", &own), Some(RepoRef::local("C:/work/wms")));
        assert_eq!(member_ref("sa", &relayed), Some(on_b.clone()));
        assert_eq!(
            member_ref(LOCAL, &entry(Some("sb"), "/data/deploy")),
            Some(on_b)
        );
        // 访问不到的：本机的仓库放不进 A 的工作区，经 A 的放不进本机的、也放不进别台的
        assert_eq!(member_ref("sa", &entry(None, r"C:\src\kuai")), None);
        assert_eq!(member_ref(LOCAL, &relayed), None);
        assert_eq!(member_ref("s15", &relayed), None);
        assert_eq!(member_ref("s15", &own), None);
        // 经别的电脑连的键
        assert_eq!(split_relay("sa>sb"), Some(("sa", "sb")));
        assert_eq!(split_relay("sa"), None);
        assert_eq!(machine_of(&relayed), "sa>sb");
        assert_eq!(machine_of(&entry(None, "x")), LOCAL);
    }

    #[test]
    fn 第一次启动补的工作区等界面语言定了再起名() {
        use fr_core::i18n::tr;
        // 读设置时（还不知道界面语言）补上的工作区没有名字
        let mut settings = Settings::default();
        assert_eq!(settings.workspaces.len(), 1);
        assert!(settings.workspaces[0].name.is_empty());
        // 交给本机的 kuaid 时（语言已经定了）才叫「默认」
        let mut local = Store::default();
        let ops = migration_ops(&mut settings, &local);
        local.apply(&ops, false).unwrap();
        assert_eq!(local.workspaces.len(), 1);
        assert_eq!(local.workspaces[0].name, tr("默认"));
        let key = WorkspaceKey::new(LOCAL, &local.workspaces[0].id);
        assert_eq!(settings.view(&key).unwrap().name, tr("默认"));
    }

    #[test]
    fn 旧设置里的仓库和工作区交给各台电脑() {
        let text = r#"{
            "servers": [{"id": "sa", "name": "A", "destination": "me@host-a"}],
            "repos": [{"path": "C:/a"}, {"path": "C:/b"}, {"server": "sa", "path": "/srv/x"}],
            "workspaces": [
                {"name": "日常", "tabs": [{"path": "C:/a"}, {"server": "sa", "path": "/srv/x"}],
                 "active": 2, "repos": [{"path": "C:/b"}], "pinned": [{"path": "C:/a"}]},
                {"name": "空的", "tabs": []}
            ],
            "active_workspace": 1,
            "repo_memos": [
                {"path": "C:/b", "name": "乙"},
                {"server": "sa", "path": "/srv/x", "name": "部署"}
            ]
        }"#;
        let mut settings: Settings = serde_json::from_str(text).unwrap();
        settings.normalize();
        let mut local = Store::default();
        let mut ops = migration_ops(&mut settings, &local);
        // 启动时和本机配置的服务器一起交（见 start_machines）：工作区里服务器上的仓库要它才留得住
        ops.push(Op::SetServers {
            servers: vec![fr_core::store::Server {
                id: "sa".into(),
                name: "A".into(),
                ..Default::default()
            }],
        });
        local.apply(&ops, false).unwrap();

        // 本机的仓库进本机的列表，起的名字一起；服务器上的不进
        assert_eq!(local.repos, ["C:/a", "C:/b"]);
        assert_eq!(local.name_of("C:/b", false), Some("乙"));
        assert_eq!(local.name_of("/srv/x", false), None);
        // 工作区：名字和仓库（清单里的、开着的）都在
        let names: Vec<&str> = local.workspaces.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names, ["日常", "空的"]);
        let daily = &local.workspaces[0];
        let on_a = RepoRef {
            server: Some("sa".into()),
            path: "/srv/x".into(),
            ..RepoRef::default()
        };
        assert_eq!(
            daily.repos,
            [RepoRef::local("C:/b"), RepoRef::local("C:/a"), on_a]
        );
        // 开着的标签页记在这台电脑上；现在用的工作区跟着换过去
        let view = settings.view(&WorkspaceKey::new(LOCAL, &daily.id)).unwrap();
        assert_eq!(view.name, "日常");
        assert_eq!(
            view.tabs,
            [entry(None, "C:/a"), entry(Some("sa"), "/srv/x")]
        );
        assert_eq!(view.active, 2);
        assert!(view.pinned.contains(&entry(None, "C:/a")));
        assert_eq!(
            settings.current,
            WorkspaceKey::new(LOCAL, &local.workspaces[1].id)
        );
        // 标题栏上的标签页（全局一份）只带现在用的工作区那一份：「空的」里什么都没开
        assert!(settings.tabs().repos.is_empty());
        // 现在用的是「日常」的话，它开着的、选中的、固定的都带过来
        let mut daily_first: Settings = serde_json::from_str(
            &text.replace("\"active_workspace\": 1", "\"active_workspace\": 0"),
        )
        .unwrap();
        daily_first.normalize();
        migration_ops(&mut daily_first, &Store::default());
        let tabs = daily_first.tabs();
        assert_eq!(
            tabs.repos,
            [entry(None, "C:/a"), entry(Some("sa"), "/srv/x")]
        );
        assert_eq!(tabs.front, Front::Repo(entry(Some("sa"), "/srv/x")));
        assert_eq!(tabs.pinned, [entry(None, "C:/a")]);

        // 服务器上的：第一次连上时并进它的列表，起的名字一起；并过了、本机、经别台连的都不并
        let mut remote = Store::default();
        remote.apply(&merge_ops(&settings, "sa"), false).unwrap();
        assert_eq!(remote.repos, ["/srv/x"]);
        assert_eq!(remote.name_of("/srv/x", false), Some("部署"));
        assert!(merge_ops(&settings, LOCAL).is_empty());
        assert!(merge_ops(&settings, "sa>sb").is_empty());
        settings.merged_servers.push("sa".into());
        assert!(merge_ops(&settings, "sa").is_empty());
    }
}
