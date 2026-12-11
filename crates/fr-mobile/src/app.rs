//! 给安卓的入口（[`Core`]）：连接手机添加的各台主机、订阅会话列表，有变化时告诉界面（[`Listener`]）。
//!
//! 每台主机一个线程：连上（线路自动选，见 [`crate::ssh`]）以后订阅会话、仓库、归档、定时任务，断了
//! 重连。连不上时隔 1、2、5、10、30 秒重试；切到后台不重试，回到前台、换了网络马上重连。换网络时连着的
//! 先连一条新的，连上了再换下旧的（新网络里线路可能不同）。主机密钥变了不重试，等重新添加。
//!
//! 打开着的终端、对话（[`Core::open_term`]、[`Core::open_chat`]）记在主机上：连上、换了连接时接上，断了等
//! 重连；会话列表变了终端跟着改大小。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::Duration;

use fr_channel::Connection;
use futures::StreamExt as _;

use crate::board::{Board, SessionGroup, now_ms};
use crate::chat::{self, ChatHandle, ChatListener};
use crate::hosts::{self, Config, KEY_FILE};
use crate::keys::{Identity, KeySigner, Keys};
use crate::ssh::{self, KeyChanged, Line, Via, runtime};
use crate::term::{Shared, TermHandle, TermListener, TermPhase};

/// 看过的时刻存在这里（各主机、各会话，1970 年以来的毫秒）
const SEEN_FILE: &str = "seen.json";
/// 连不上时依次隔这么久重试，之后都是最后一个
const RETRY: [u64; 5] = [1, 2, 5, 10, 30];

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct HostView {
    pub id: String,
    pub name: String,
    pub address: String,
    pub status: HostStatus,
    /// 待查看的会话有几个
    pub waiting: u32,
    /// 上次连上的时刻（1970 年以来的秒数）；没连上过是 0
    pub connected_at: u64,
}

#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum HostStatus {
    Connecting,
    /// `jump`：经跳板机
    Connected {
        jump: bool,
    },
    Failed {
        reason: String,
    },
    /// 主机或跳板机的密钥和添加时记的不一样：不再重试
    KeyChanged {
        reason: String,
    },
    Disabled,
}

/// 界面实现：在 Rust 的线程上调用，要自己切到界面线程。
#[uniffi::export(with_foreign)]
pub trait Listener: Send + Sync {
    /// 主机列表或某台的状态变了
    fn hosts_changed(&self, hosts: Vec<HostView>);
    /// 一台主机的会话列表变了
    fn sessions_changed(&self, host: String, groups: Vec<SessionGroup>);
}

#[derive(Debug, uniffi::Error)]
pub enum CoreError {
    Failed { reason: String },
}

impl std::fmt::Display for CoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CoreError::Failed { reason } => f.write_str(reason),
        }
    }
}

impl std::error::Error for CoreError {}

impl From<anyhow::Error> for CoreError {
    fn from(err: anyhow::Error) -> Self {
        CoreError::Failed {
            reason: format!("{err:#}"),
        }
    }
}

/// 一台主机现在的样子。
struct HostRun {
    status: HostStatus,
    connected_at: u64,
    board: Board,
    /// 上次交给界面的会话列表：没变就不再给
    shown: Option<Vec<SessionGroup>>,
    /// 线程看的信号：数变了就醒
    wake: u64,
    /// 主机列表重读过就加一：旧的线程看到不是自己的就退出
    generation: u64,
    /// 换了网络、点了重新连接：连着的也重新选线路
    reroute: bool,
    /// 连着时的连接
    conn: Option<Arc<Connection>>,
    /// 打开着的终端
    terms: Vec<Weak<Shared>>,
    /// 打开着的对话
    chats: Vec<Weak<chat::Shared>>,
}

impl HostRun {
    /// 还开着的终端（顺手去掉关了的）。
    fn open_terms(&mut self) -> Vec<Arc<Shared>> {
        self.terms.retain(|term| term.strong_count() > 0);
        self.terms.iter().filter_map(Weak::upgrade).collect()
    }

    /// 还开着的对话。
    fn open_chats(&mut self) -> Vec<Arc<chat::Shared>> {
        self.chats.retain(|chat| chat.strong_count() > 0);
        self.chats.iter().filter_map(Weak::upgrade).collect()
    }
}

struct State {
    config: Config,
    keys: Keys,
    runs: HashMap<String, HostRun>,
    foreground: bool,
    /// 上次交给界面的主机列表
    shown: Option<Vec<HostView>>,
}

pub(crate) struct Inner {
    pub(crate) dir: PathBuf,
    listener: Arc<dyn Listener>,
    state: Mutex<State>,
    changed: Condvar,
    /// 算好、交给界面在这把锁里一起做：晚算的列表不会被早算的盖掉
    out: Mutex<()>,
    /// 手机刚开的终端（还没打开过）：打开时照手机的大小
    pub(crate) started: Mutex<std::collections::HashSet<String>>,
    /// 密钥库里的密钥（[`Core::set_signer`]）
    pub(crate) signer: Mutex<Option<(Arc<dyn KeySigner>, russh::keys::PublicKey)>>,
}

#[derive(uniffi::Object)]
pub struct Core {
    pub(crate) inner: Arc<Inner>,
}

#[uniffi::export]
impl Core {
    /// `dir`：App 自己的目录；`lang`：界面语言（`zh`、`en`）。
    #[uniffi::constructor]
    pub fn new(dir: String, lang: String, listener: Arc<dyn Listener>) -> Arc<Core> {
        #[cfg(target_os = "android")]
        android_logger::init_once(
            android_logger::Config::default()
                .with_max_level(log::LevelFilter::Info)
                .with_tag("kuai-core")
                // russh 锁不住密钥内存时每次都警告（安卓的 RLIMIT_MEMLOCK 很小），没用
                .with_filter(
                    android_logger::FilterBuilder::new()
                        .parse("info,russh_cryptovec=error")
                        .build(),
                ),
        );
        if let Some(lang) = fr_core::i18n::Lang::parse(&lang) {
            fr_core::i18n::set_lang(lang);
        }
        Arc::new(Core {
            inner: Arc::new(Inner {
                dir: PathBuf::from(dir),
                listener,
                state: Mutex::new(State {
                    config: Config::default(),
                    keys: Keys::default(),
                    runs: HashMap::new(),
                    foreground: true,
                    shown: None,
                }),
                changed: Condvar::new(),
                out: Mutex::new(()),
                started: Mutex::default(),
                signer: Mutex::new(None),
            }),
        })
    }

    /// 调试版：`dir` 里有 `hosts.json` 和私钥 `key` 就搬进来（见 [`hosts::import_debug`]）。
    pub fn import_debug(&self, dir: String) -> Result<bool, CoreError> {
        Ok(hosts::import_debug(&PathBuf::from(dir), &self.inner.dir)?)
    }

    /// 用密钥库里的密钥登录（[`KeySigner`]，没有就生成），返回它的公钥（OpenSSH 格式的一行）。
    /// 在 [`Self::start`] 之前调。
    pub fn set_signer(&self, signer: Arc<dyn KeySigner>) -> Result<String, CoreError> {
        let public = crate::keys::store_public(signer.as_ref())?;
        let line = crate::keys::openssh_line(&public);
        *self.inner.signer.lock().unwrap() = Some((signer, public));
        Ok(line)
    }

    /// 此手机的公钥指纹（SHA256），没有密钥是空的。
    pub fn key_fingerprint(&self) -> String {
        let signer = self.inner.signer.lock().unwrap();
        signer.as_ref().map_or(String::new(), |(_, public)| {
            public.fingerprint(Default::default()).to_string()
        })
    }

    /// 读主机列表、连接各台。再调用会按新的列表重来。
    pub fn start(&self) -> Result<(), CoreError> {
        self.restart(None)
    }
}

impl Core {
    /// 按存着的列表重来：`only` 给了只重连那一台（停用、启用它），别的连接不动。
    pub(crate) fn restart(&self, only: Option<&str>) -> Result<(), CoreError> {
        let config = Config::load(&self.inner.dir)?;
        let keys = self.inner.keys()?;
        let mut seen = load_seen(&self.inner.dir);
        let ids: Vec<String> = config.hosts.iter().map(|host| host.id.clone()).collect();
        {
            let mut state = self.inner.state.lock().unwrap();
            state.runs.retain(|id, _| ids.contains(id));
            for host in &config.hosts {
                let run = state
                    .runs
                    .entry(host.id.clone())
                    .or_insert_with(|| HostRun {
                        status: HostStatus::Connecting,
                        connected_at: 0,
                        board: Board::new(seen.remove(&host.id), false),
                        shown: None,
                        wake: 0,
                        generation: 0,
                        reroute: false,
                        conn: None,
                        terms: Vec::new(),
                        chats: Vec::new(),
                    });
                if only.is_some_and(|id| id != host.id) {
                    continue;
                }
                run.wake += 1;
                run.generation += 1;
                if !host.enabled {
                    run.status = HostStatus::Disabled;
                }
            }
            state.config = config.clone();
            state.keys = keys;
        }
        self.inner.changed.notify_all();
        let touched = |host: &&crate::hosts::HostConfig| only.is_none_or(|id| id == host.id);
        for host in config
            .hosts
            .iter()
            .filter(|host| host.enabled)
            .filter(touched)
        {
            let (inner, id) = (self.inner.clone(), host.id.clone());
            let (wake, generation) = self.inner.marks(&id);
            std::thread::Builder::new()
                .name(format!("host-{id}"))
                .spawn(move || run_host(inner, id, wake, generation))
                .map_err(anyhow::Error::from)?;
        }
        self.inner.publish_hosts();
        Ok(())
    }
}

#[uniffi::export]
impl Core {
    pub fn hosts(&self) -> Vec<HostView> {
        self.inner.host_views()
    }

    /// App 回到前台、切到后台。回到前台时断了的马上重连。
    pub fn set_foreground(&self, on: bool) {
        let mut state = self.inner.state.lock().unwrap();
        state.foreground = on;
        if on {
            for run in state.runs.values_mut() {
                run.wake += 1;
            }
        }
        drop(state);
        self.inner.changed.notify_all();
    }

    /// 网络变了（换了 Wi-Fi、切到移动数据）：都重新选线路。
    pub fn network_changed(&self) {
        log::info!("网络变了，重新选线路");
        let mut state = self.inner.state.lock().unwrap();
        for run in state.runs.values_mut() {
            run.wake += 1;
            run.reroute = true;
        }
        drop(state);
        self.inner.changed.notify_all();
    }

    /// 马上重连这一台（「重新连接」）。
    pub fn reconnect(&self, host: String) {
        let mut state = self.inner.state.lock().unwrap();
        if let Some(run) = state.runs.get_mut(&host) {
            run.wake += 1;
            run.reroute = true;
        }
        drop(state);
        self.inner.changed.notify_all();
    }

    /// 在手机上看了这个会话。
    pub fn see(&self, host: String, session: String) {
        let mut state = self.inner.state.lock().unwrap();
        if let Some(run) = state.runs.get_mut(&host) {
            run.board.see(&session);
        }
        drop(state);
        self.inner.save_seen();
        self.inner.publish(&host);
    }

    /// 打开一个终端：画面和状态推给 `listener`。界面关掉时放下返回的对象（Kotlin 里 `close()`）。
    pub fn open_term(
        &self,
        host: String,
        term: String,
        listener: Arc<dyn TermListener>,
    ) -> Arc<TermHandle> {
        let shared = {
            let mut state = self.inner.state.lock().unwrap();
            match state.runs.get_mut(&host) {
                Some(run) => {
                    let shared = Shared::new(&term, run.board.info(&term), listener);
                    if self.inner.started.lock().unwrap().remove(&term) {
                        shared.claim();
                    }
                    run.open_terms();
                    run.terms.push(Arc::downgrade(&shared));
                    // 在锁里接上：和换连接（`set_conn`）排着先后，不会接到换下来的旧连接上
                    if let Some(conn) = run.conn.clone() {
                        shared.attach(conn);
                    }
                    shared
                }
                None => {
                    let shared = Shared::new(&term, None, listener.clone());
                    listener.phase_changed(TermPhase::Lost {
                        reason: String::new(),
                    });
                    shared
                }
            }
        };
        self.see(host, term);
        Arc::new(TermHandle { shared })
    }

    /// 打开一个对话会话：排好的行和状态推给 `listener`。界面关掉时放下返回的对象（Kotlin 里 `close()`）。
    pub fn open_chat(
        &self,
        host: String,
        session: String,
        listener: Arc<dyn ChatListener>,
    ) -> Arc<ChatHandle> {
        let shared = {
            let mut state = self.inner.state.lock().unwrap();
            match state.runs.get_mut(&host) {
                Some(run) => {
                    let cwd = run
                        .board
                        .info(&session)
                        .map(|info| info.cwd.clone())
                        .unwrap_or_default();
                    let shared = chat::Shared::new(&session, &cwd, listener);
                    run.open_chats();
                    run.chats.push(Arc::downgrade(&shared));
                    if let Some(conn) = run.conn.clone() {
                        shared.attach(conn);
                    }
                    shared
                }
                None => {
                    let shared = chat::Shared::new(&session, "", listener.clone());
                    listener.phase_changed(TermPhase::Lost {
                        reason: String::new(),
                    });
                    shared
                }
            }
        };
        self.see(host, session);
        Arc::new(ChatHandle { shared })
    }

    /// 每秒调一次（界面显示着时）：状态里有时长（静默 3 分钟），到时候会变。
    pub fn tick(&self) {
        let ids: Vec<String> = self
            .inner
            .state
            .lock()
            .unwrap()
            .runs
            .keys()
            .cloned()
            .collect();
        for id in ids {
            self.inner.publish(&id);
        }
    }
}

impl Inner {
    /// 登录用的密钥：密钥库的在前，调试版导入的私钥文件在后。
    pub(crate) fn keys(&self) -> anyhow::Result<Keys> {
        let mut identities = Vec::new();
        if let Some((signer, public)) = self.signer.lock().unwrap().clone() {
            identities.push(Identity::Store { public, signer });
        }
        let key_path = self.dir.join(KEY_FILE);
        if key_path.exists() {
            identities.push(Identity::File(ssh::load_key(&key_path)?));
        }
        Ok(Keys::new(identities))
    }

    /// 连着时这台的连接。
    pub(crate) fn conn_of(&self, host: &str) -> Option<Arc<Connection>> {
        let state = self.state.lock().unwrap();
        state.runs.get(host).and_then(|run| run.conn.clone())
    }

    /// 看这台的会话列表（还有仓库、预设）。没有这台是 None。
    pub(crate) fn read_board<T>(&self, host: &str, f: impl FnOnce(&Board) -> T) -> Option<T> {
        let state = self.state.lock().unwrap();
        state.runs.get(host).map(|run| f(&run.board))
    }

    /// 这台现在的信号和第几轮。
    fn marks(&self, id: &str) -> (u64, u64) {
        let state = self.state.lock().unwrap();
        state
            .runs
            .get(id)
            .map(|run| (run.wake, run.generation))
            .unwrap_or_default()
    }

    /// 这个线程还管着这台（没删、没重读主机列表）。
    fn owns(&self, id: &str, generation: u64) -> bool {
        let state = self.state.lock().unwrap();
        state
            .runs
            .get(id)
            .is_some_and(|run| run.generation == generation)
    }

    /// 取走「重新选线路」。
    fn take_reroute(&self, id: &str) -> bool {
        let mut state = self.state.lock().unwrap();
        state
            .runs
            .get_mut(id)
            .is_some_and(|run| std::mem::take(&mut run.reroute))
    }

    /// 等到这台的信号变了（`seen` 以外的数），最多等 `limit`。返回新的数；这台没了、换了一轮是 None。
    fn wait(&self, id: &str, generation: u64, seen: u64, limit: Option<Duration>) -> Option<u64> {
        let mut state = self.state.lock().unwrap();
        let deadline = limit.map(|limit| std::time::Instant::now() + limit);
        loop {
            let run = state
                .runs
                .get(id)
                .filter(|run| run.generation == generation)?;
            if run.wake != seen {
                return Some(run.wake);
            }
            match deadline {
                None => state = self.changed.wait(state).unwrap(),
                Some(deadline) => {
                    let left = deadline.saturating_duration_since(std::time::Instant::now());
                    if left.is_zero() {
                        return Some(seen);
                    }
                    state = self.changed.wait_timeout(state, left).unwrap().0;
                }
            }
        }
    }

    fn set_status(&self, id: &str, status: HostStatus) {
        {
            let mut state = self.state.lock().unwrap();
            let Some(run) = state.runs.get_mut(id) else {
                return;
            };
            if matches!(status, HostStatus::Connected { .. }) {
                run.connected_at = now_ms() / 1000;
            }
            run.status = status;
        }
        self.publish(id);
        self.publish_hosts();
    }

    fn with_board(&self, id: &str, change: impl FnOnce(&mut Board)) {
        {
            let mut state = self.state.lock().unwrap();
            let Some(run) = state.runs.get_mut(id) else {
                return;
            };
            change(&mut run.board);
        }
        if self
            .state
            .lock()
            .unwrap()
            .runs
            .get_mut(id)
            .is_some_and(|run| run.board.take_dirty())
        {
            self.save_seen();
        }
        self.publish(id);
    }

    fn host_views(&self) -> Vec<HostView> {
        let state = self.state.lock().unwrap();
        state
            .config
            .hosts
            .iter()
            .filter_map(|host| {
                let run = state.runs.get(&host.id)?;
                let online = matches!(run.status, HostStatus::Connected { .. });
                Some(HostView {
                    id: host.id.clone(),
                    name: host.name.clone(),
                    address: host.hop.address.clone(),
                    status: run.status.clone(),
                    waiting: run.board.waiting(online),
                    connected_at: run.connected_at,
                })
            })
            .collect()
    }

    /// 主机列表变了就交给界面。
    fn publish_hosts(&self) {
        let _out = self.out.lock().unwrap();
        let views = self.host_views();
        {
            let mut state = self.state.lock().unwrap();
            if state.shown.as_ref() == Some(&views) {
                return;
            }
            state.shown = Some(views.clone());
        }
        self.listener.hosts_changed(views);
    }

    /// 这台的会话列表变了就交给界面（待查看的个数也可能变了）。
    fn publish(&self, id: &str) {
        let out = self.out.lock().unwrap();
        let groups = {
            let mut state = self.state.lock().unwrap();
            let Some(run) = state.runs.get_mut(id) else {
                return;
            };
            let online = matches!(run.status, HostStatus::Connected { .. });
            let groups = run.board.groups(online);
            if run.shown.as_ref() == Some(&groups) {
                return;
            }
            run.shown = Some(groups.clone());
            groups
        };
        self.listener.sessions_changed(id.to_string(), groups);
        drop(out);
        self.publish_hosts();
    }

    /// 这台连上了（换了连接）：打开着的终端接到新连接上。
    fn set_conn(&self, id: &str, conn: Arc<Connection>) {
        let mut state = self.state.lock().unwrap();
        let Some(run) = state.runs.get_mut(id) else {
            return;
        };
        run.conn = Some(conn.clone());
        for term in run.open_terms() {
            term.attach(conn.clone());
        }
        for chat in run.open_chats() {
            chat.attach(conn.clone());
        }
    }

    /// 这台的连接 `conn` 断开了：打开着的终端等重连（已经换上新连接的不动）。
    fn clear_conn(&self, id: &str, conn: &Arc<Connection>) {
        let terms = {
            let mut state = self.state.lock().unwrap();
            let Some(run) = state.runs.get_mut(id) else {
                return;
            };
            if !run.conn.as_ref().is_some_and(|now| Arc::ptr_eq(now, conn)) {
                return;
            }
            run.conn = None;
            (run.open_terms(), run.open_chats())
        };
        let (terms, chats) = terms;
        for term in terms {
            term.detach();
        }
        for chat in chats {
            chat.detach();
        }
    }

    /// 会话列表变了：打开着的终端跟着改大小、休眠。
    fn follow_terms(&self, id: &str) {
        let terms: Vec<_> = {
            let mut state = self.state.lock().unwrap();
            let Some(run) = state.runs.get_mut(id) else {
                return;
            };
            let terms = run.open_terms();
            terms
                .into_iter()
                .filter_map(|term| {
                    let info = run.board.info(&term.id)?.clone();
                    Some((term, info))
                })
                .collect()
        };
        for (term, info) in terms {
            term.follow(&info);
        }
    }

    fn save_seen(&self) {
        let all: HashMap<String, HashMap<String, u64>> = {
            let state = self.state.lock().unwrap();
            state
                .runs
                .iter()
                .map(|(id, run)| (id.clone(), run.board.seen().clone()))
                .collect()
        };
        if let Ok(bytes) = serde_json::to_vec(&all) {
            let _ = hosts::write_file(&self.dir.join(SEEN_FILE), &bytes);
        }
    }
}

fn load_seen(dir: &std::path::Path) -> HashMap<String, HashMap<String, u64>> {
    std::fs::read(dir.join(SEEN_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// 连着的一台：连接和各个订阅（丢弃时取消，打开着的终端等重连）。
struct Live {
    inner: Arc<Inner>,
    id: String,
    conn: Arc<Connection>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl Drop for Live {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
        self.inner.clear_conn(&self.id, &self.conn);
        self.conn.close("手机断开".into());
    }
}

/// 订阅这台的会话、仓库、归档、定时任务；有一个断了（连接断了）就叫醒线程。
fn subscribe(inner: &Arc<Inner>, id: &str, conn: Arc<Connection>) -> Live {
    let windows = conn.hello.os == "windows";
    inner.with_board(id, |board| board.set_windows(windows));
    let mut tasks = Vec::new();
    let down = {
        let (inner, id) = (inner.clone(), id.to_string());
        move || {
            let mut state = inner.state.lock().unwrap();
            if let Some(run) = state.runs.get_mut(&id) {
                run.wake += 1;
            }
            drop(state);
            inner.changed.notify_all();
        }
    };
    macro_rules! watch {
        ($stream:expr, $apply:expr) => {
            watch!($stream, $apply, |_: &Inner, _: &str| {})
        };
        ($stream:expr, $apply:expr, $after:expr) => {{
            let (inner, id, down) = (inner.clone(), id.to_string(), down.clone());
            let mut stream = $stream;
            tasks.push(runtime().spawn(async move {
                while let Some(Ok(item)) = stream.next().await {
                    inner.with_board(&id, |board| $apply(board, item));
                    $after(&inner, &id);
                }
                down();
            }));
        }};
    }
    watch!(
        conn.term_watch(),
        |board: &mut Board, list| board.set_sessions(list),
        |inner: &Inner, id: &str| inner.follow_terms(id)
    );
    watch!(conn.state_watch(), |board: &mut Board, store| board
        .set_store(store));
    watch!(conn.archive_watch(), |board: &mut Board, list| board
        .set_archives(list));
    watch!(conn.task_watch(), |board: &mut Board, file| board
        .set_tasks(&file));
    inner.set_conn(id, conn.clone());
    Live {
        inner: inner.clone(),
        id: id.to_string(),
        conn,
        tasks,
    }
}

/// 连一次：主机还在、启用着才连。
fn dial(inner: &Arc<Inner>, id: &str) -> Option<anyhow::Result<(Connection, Line)>> {
    let (route, key) = {
        let state = inner.state.lock().unwrap();
        let host = state.config.hosts.iter().find(|host| host.id == id)?;
        if !host.enabled {
            return None;
        }
        let route = state.config.route(host);
        let key = state.keys.clone();
        (route, key)
    };
    let result = (|| {
        let route = route?;
        if key.is_empty() {
            anyhow::bail!("{}", fr_core::i18n::tr("此手机还没有密钥"));
        }
        let (conn, timings) = ssh::connect(&route, &key, Via::Auto)?;
        log::info!(
            "{id}：已连接，{:?}，{} ms（登录主机 {} ms，握手 {} ms）",
            timings.line,
            timings.total.as_millis(),
            timings.target_login.as_millis(),
            timings.handshake.as_millis()
        );
        Ok((conn, timings.line))
    })();
    Some(result)
}

fn connected(line: Line) -> HostStatus {
    HostStatus::Connected {
        jump: line == Line::Jump,
    }
}

/// 一台主机的线程：连上、订阅、断了重连，直到这台被删、停用或重新开始（`generation` 变了以后由新线程接手）。
fn run_host(inner: Arc<Inner>, id: String, mut wake: u64, generation: u64) {
    let mut failures = 0usize;
    let mut live: Option<Live> = None;
    loop {
        // 新开的线程接手了（主机列表重读过）、这台删了
        if !inner.owns(&id, generation) {
            return;
        }
        if live.is_none() {
            inner.set_status(&id, HostStatus::Connecting);
            match dial(&inner, &id) {
                None => return,
                Some(Ok((conn, line))) => {
                    failures = 0;
                    inner.set_status(&id, connected(line));
                    live = Some(subscribe(&inner, &id, Arc::new(conn)));
                }
                Some(Err(err)) => {
                    let changed = err.downcast_ref::<KeyChanged>().is_some();
                    let reason = format!("{err:#}");
                    log::warn!("{id}：{reason}");
                    inner.set_status(
                        &id,
                        match changed {
                            true => HostStatus::KeyChanged { reason },
                            false => HostStatus::Failed { reason },
                        },
                    );
                    // 密钥变了等人处理；别的过一会儿重试，在后台时等回到前台
                    let limit = match changed || !inner.state.lock().unwrap().foreground {
                        true => None,
                        false => Some(Duration::from_secs(RETRY[failures.min(RETRY.len() - 1)])),
                    };
                    failures += 1;
                    match inner.wait(&id, generation, wake, limit) {
                        Some(next) => {
                            if next != wake {
                                failures = 0;
                            }
                            wake = next;
                        }
                        None => return,
                    }
                    continue;
                }
            }
        }
        // 连着：等信号（断了、换了网络、要重连、主机列表变了）
        let Some(next) = inner.wait(&id, generation, wake, None) else {
            return;
        };
        wake = next;
        let alive = live.as_ref().is_some_and(|live| live.conn.is_alive());
        if !alive {
            live = None;
            continue;
        }
        if !inner.take_reroute(&id) {
            continue;
        }
        // 还连着（换了网络、点了重新连接）：先连一条新的，连上了再换下旧的
        match dial(&inner, &id) {
            None => return,
            Some(Ok((conn, line))) => {
                // 先停掉旧的订阅，免得旧连接上晚到的列表盖掉新的
                drop(live.take());
                inner.set_status(&id, connected(line));
                live = Some(subscribe(&inner, &id, Arc::new(conn)));
            }
            Some(Err(err)) => {
                log::warn!("{id}：换线路没连上，接着用原来的：{err:#}");
                if !live.as_ref().is_some_and(|live| live.conn.is_alive()) {
                    live = None;
                }
            }
        }
    }
}
