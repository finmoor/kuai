//! 名单里各台主机的主机信息合成一份（`system.watch` 带 `hosts`）。
//!
//! 要问的一台主机一个线程，经到它的链路请它的 kuaid 量，哪台有了新的一份就推一次整份，不等齐。
//!
//! - `linked`：只问已经连着的，只是旁观（[`crate::dial::link::Link::observe`]）：一直开着也不让链路一直留着。
//! - `all`：没连着的不问人地连（[`crate::dial::Hosts::attach`]，不装、不升级、不启动对面的 kuaid）。
//!   连不上的隔一会儿再试，要人来处理的（登录被拒绝、主机密钥不对）不再试：一直试会被当成在猜密码。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use fr_core::i18n::{self, tr};
use fr_core::protocol::{ApiError, DialFailure, ErrorCode, FailedAt, method as m};
use fr_core::store::{Server, Store};
use fr_core::system::{AskHosts, HostInfo, HostState, HostsInfo, SystemAsk, SystemInfo};
use fr_core::tf;
use serde_json::{Value, json};

use crate::conn::Shared;
use crate::dial::link::{Stream, Streamed};
use crate::dial::{Abort, Local, Way};

/// 连不上隔多久再试，一次比一次久
const BACKOFF: [Duration; 4] = [
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(120),
    Duration::from_secs(300),
];
/// 连上不到这么久又断了的算没连上，隔一会儿再试
const STEADY: Duration = Duration::from_secs(10);
/// 隔这么久看一遍：名单改了没有，别处有没有连上
const LOOK: Duration = Duration::from_secs(1);
/// 几台差不多同时来的合成一次推
const GATHER: Duration = Duration::from_millis(50);
/// 头一份等已经连着的各台，最多等这么久
const PATIENCE: Duration = Duration::from_secs(1);

/// 盯着一台的线程说的。
enum News {
    Now(HostState, String, Option<SystemInfo>),
    /// 它叫什么（别的主机名下的，名单在那台上）
    Name(String),
}

/// 一台主机的消息：哪一次盯的（名单改了会重新盯，旧的那次说的不算），说了什么。
type Told = (u64, News);
type Tell<'a> = &'a dyn Fn(News);

fn on(info: SystemInfo) -> News {
    News::Now(HostState::On, String::new(), Some(info))
}

fn not(state: HostState, why: impl Into<String>) -> News {
    News::Now(state, why.into(), None)
}

/// 盯着各台，直到 `stopped`。
pub fn watch(
    shared: &Arc<Shared>,
    ask: AskHosts,
    stopped: &dyn Fn() -> bool,
    each: &mut dyn FnMut(HostsInfo),
) {
    let (tx, rx) = mpsc::channel::<Told>();
    let mut next = 1;
    let own = HostInfo {
        name: shared.workspaces.called(),
        ..Default::default()
    };
    let mut rows = vec![Row {
        info: own,
        setting: None,
        up: true,
        watcher: Some(Watcher::start(0, &tx, |halt, tell| {
            let supported = super::watch(true, &|| halt.stopped(), &mut |info| tell(on(info)));
            if !supported {
                tell(not(HostState::Off, tr("不支持此系统")));
            }
        })),
    }];
    let mut listed: Option<Instant> = None;
    let (since, mut sent, mut changed) = (Instant::now(), false, false);
    while !stopped() {
        if listed.is_none_or(|at| at.elapsed() >= LOOK) {
            listed = Some(Instant::now());
            changed |= follow_list(shared, ask, &mut rows, &mut next, &tx);
        }
        if let Ok(told) = rx.recv_timeout(Duration::from_millis(100)) {
            std::thread::sleep(GATHER);
            for (watch, news) in std::iter::once(told).chain(rx.try_iter()) {
                let row = (rows.iter_mut())
                    .find(|row| (row.watcher.as_ref()).is_some_and(|one| one.id == watch));
                let Some(row) = row else { continue };
                match news {
                    News::Now(state, why, info) => {
                        (row.info.state, row.info.why, row.info.info) = (state, why, info);
                    }
                    News::Name(name) => row.info.name = name,
                }
                changed = true;
            }
        }
        // 头一份等这台自己的，和已经连着的各台的：连着的不先说一句正在连接
        let coming = |row: &Row| row.up && row.info.state == HostState::Connecting;
        let first = coming(&rows[0]) || since.elapsed() < PATIENCE && rows.iter().any(coming);
        if changed && (sent || !first) {
            (sent, changed) = (true, false);
            each(HostsInfo {
                hosts: rows.iter().map(|row| row.info.clone()).collect(),
            });
        }
    }
}

/// 一台主机：现在的样子，和盯着它的那个线程（不去问的没有）。
struct Row {
    info: HostInfo,
    /// 照什么盯的：改了就重新盯。这台自己是 None
    setting: Option<Setting>,
    /// 开始盯的时候已经连着
    up: bool,
    watcher: Option<Watcher>,
}

#[derive(Clone, PartialEq)]
enum Setting {
    /// 不去问，和写什么
    Not(HostState, String),
    /// 照这样连着的，只问它
    Linked(Way),
    /// 没连着的照这样连
    All(Way),
}

impl Setting {
    /// 名单里的 `server`。`phase`：到它的链路，见 [`crate::dial::Hosts::phases`]。
    fn of(store: &Store, server: &Server, ask: AskHosts, phase: Option<bool>) -> Setting {
        if server.disabled {
            return Setting::Not(HostState::Disabled, tr("已停用").into());
        }
        let way = match (Way::of(store, &server.id), store.route(&server.id)) {
            (Ok(way), _) => way,
            (Err(err), route) => {
                let jumps = route.map(|(_, jumps)| jumps).unwrap_or_default();
                let why = match jumps.iter().find(|jump| jump.disabled) {
                    Some(jump) => tf!("跳板机 {name} 已停用", name = jump.name),
                    None => ApiError::from_anyhow(&err).message,
                };
                return Setting::Not(HostState::Off, why);
            }
        };
        match (ask, phase) {
            (AskHosts::All, _) => Setting::All(way),
            (AskHosts::Linked, Some(true)) => Setting::Linked(way),
            (AskHosts::Linked, Some(false)) => Setting::Not(HostState::Connecting, String::new()),
            (AskHosts::Linked, None) => Setting::Not(HostState::Off, tr("未连接").into()),
        }
    }
}

/// 对上名单：新来的开始盯，删了的不盯了，改了的重新盯。返回有没有变。
fn follow_list(
    shared: &Arc<Shared>,
    ask: AskHosts,
    rows: &mut Vec<Row>,
    next: &mut u64,
    tx: &mpsc::Sender<Told>,
) -> bool {
    let store = shared.workspaces.get();
    let phases = shared.hosts.phases();
    let me = shared.workspaces.machine();
    // 主机菜单里的其他主机：名单里的，是这台自己的除外
    let mut wanted: Vec<(String, Option<String>, Setting)> = (store.every_server())
        .filter(|server| server.machine.as_deref() != Some(me))
        .map(|server| {
            let phase = phases.get(&server.id).copied();
            let setting = Setting::of(&store, server, ask, phase);
            (server.id.clone(), Some(server.name.clone()), setting)
        })
        .collect();
    // 别的主机名下的：这边的名单里没有，连着的才列
    let mut nested: Vec<&String> = (phases.iter())
        .filter_map(|(key, up)| (*up && key.contains('>')).then_some(key))
        .collect();
    nested.sort();
    wanted.extend(nested.into_iter().filter_map(|key| {
        let way = Way::of(&store, key).ok()?;
        Some((key.clone(), None, Setting::Linked(way)))
    }));

    let ids = |rows: &[Row]| -> Vec<(String, String)> {
        (rows.iter().skip(1))
            .map(|row| (row.info.host.clone(), row.info.name.clone()))
            .collect()
    };
    let before = ids(rows);
    let mut old: Vec<Row> = rows.drain(1..).collect();
    let mut fresh = false;
    for (host, name, setting) in wanted {
        let known = (old.iter())
            .position(|row| row.info.host == host && row.setting.as_ref() == Some(&setting));
        let mut row = match known {
            Some(at) => old.swap_remove(at),
            None => {
                fresh = true;
                *next += 1;
                let up = phases.get(&host) == Some(&true);
                start(shared, (&host, up), setting, (*next, tx))
            }
        };
        if let Some(name) = name {
            row.info.name = name;
        }
        rows.push(row);
    }
    fresh || ids(rows) != before
}

fn start(
    shared: &Arc<Shared>,
    (host, up): (&str, bool),
    setting: Setting,
    (id, tx): (u64, &mpsc::Sender<Told>),
) -> Row {
    let mut info = HostInfo {
        host: host.to_string(),
        ..Default::default()
    };
    let (to, key) = (shared.clone(), host.to_string());
    let watcher = match &setting {
        Setting::Not(state, why) => {
            (info.state, info.why) = (*state, why.clone());
            None
        }
        Setting::Linked(_) => Some(Watcher::start(id, tx, move |halt, tell| {
            follow_linked(&to, &key, halt, tell);
        })),
        Setting::All(_) => Some(Watcher::start(id, tx, move |halt, tell| {
            follow_host(&to, &key, halt, tell);
        })),
    };
    Row {
        info,
        setting: Some(setting),
        up,
        watcher,
    }
}

/// 盯着一台的线程；丢掉就停下（正在连的那个 ssh 也结束）。
struct Watcher {
    id: u64,
    halt: Arc<Halt>,
}

#[derive(Default)]
struct Halt {
    stop: AtomicBool,
    abort: Abort,
}

impl Halt {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

impl Watcher {
    fn start(
        id: u64,
        tx: &mpsc::Sender<Told>,
        run: impl FnOnce(&Halt, Tell) + Send + 'static,
    ) -> Watcher {
        let halt = Arc::new(Halt::default());
        let (tx, seen, lang) = (tx.clone(), halt.clone(), i18n::lang());
        std::thread::spawn(move || {
            let _lang = i18n::scoped(Some(lang));
            run(&seen, &|news| {
                let _ = tx.send((id, news));
            });
        });
        Watcher { id, halt }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.halt.stop.store(true, Ordering::Relaxed);
        self.halt.abort.fire();
    }
}

/// 问已经连着的 `host`，直到叫停。链路断了的等下一次看名单（[`follow_list`]）改口。
fn follow_linked(shared: &Arc<Shared>, host: &str, halt: &Halt, tell: Tell) {
    if let Some(name) = nested_name(shared, host) {
        tell(News::Name(name));
    }
    while !halt.stopped() {
        if let Some(link) = shared.hosts.usual(host)
            && let Ok(stream) = link.observe(m::SYSTEM_WATCH, json!(brief()))
            && let Some((state, why)) = relay(&stream, halt, tell, &|| false)
        {
            tell(not(state, why));
            // 对面量不了的不用再问
            if state == HostState::Old {
                return;
            }
        }
        if super::rest(LOOK, &|| halt.stopped()) {
            return;
        }
    }
}

/// 别的主机名下的 `via>id` 在那台的名单里叫什么；不是这样的、问不到的是 None。
fn nested_name(shared: &Arc<Shared>, host: &str) -> Option<String> {
    let (via, id) = host.rsplit_once('>')?;
    let store = shared
        .hosts
        .usual(via)?
        .call(m::STATE_GET, json!({}))
        .ok()?;
    let store: Store = serde_json::from_value(store).ok()?;
    store.server(id).map(|server| server.name.clone())
}

/// 盯着名单里的 `host`，没连着的连上，直到叫停。
fn follow_host(shared: &Arc<Shared>, host: &str, halt: &Halt, tell: Tell) {
    // 等到别处连上了、过了 `limit`；叫停了返回 true
    let pause = |limit: Option<Duration>| {
        let since = Instant::now();
        while shared.hosts.usual(host).is_none()
            && limit.is_none_or(|limit| since.elapsed() < limit)
        {
            if super::rest(LOOK, &|| halt.stopped()) {
                return true;
            }
        }
        halt.stopped()
    };
    let mut failures = 0;
    while !halt.stopped() {
        tell(not(HostState::Connecting, ""));
        let since = Instant::now();
        let attached = crate::exe().map_err(anyhow::Error::from).and_then(|exe| {
            let local = Local {
                store: shared.workspaces.get(),
                build: shared.build.clone(),
                exe,
            };
            let (link, hold) = shared.hosts.attach(host, &local, &halt.abort)?;
            let stream = link.stream(m::SYSTEM_WATCH, json!(brief()), Arc::new(|_| None))?;
            Ok((link, hold, stream))
        });
        let (state, why, again) = match attached {
            Ok((link, _hold, stream)) => {
                // 只连的那条自己开着一个 ssh，有平常的了就让给它
                let superseded = || shared.hosts.superseded(host, &link);
                match relay(&stream, halt, tell, &superseded) {
                    Some((HostState::Off, _)) if since.elapsed() >= STEADY => {
                        failures = 0;
                        continue;
                    }
                    Some((state, why)) => (state, why, true),
                    None => continue,
                }
            }
            Err(err) => {
                let err = crate::let_in::why(shared, host, err);
                let failure = DialFailure::of(&err);
                let again = !failure.as_ref().is_some_and(DialFailure::needs_user);
                let error = ApiError::from_anyhow(&err);
                let state = match error.code {
                    ErrorCode::Unsupported => HostState::Old,
                    _ => HostState::Off,
                };
                let why = match failure {
                    Some(failure) if failure.at == FailedAt::Login => failure.reason,
                    _ => error.message,
                };
                (state, why, again)
            }
        };
        if halt.stopped() {
            return;
        }
        tell(not(state, why));
        let wait = BACKOFF[failures.min(BACKOFF.len() - 1)];
        failures += 1;
        if pause(again.then_some(wait)) {
            return;
        }
    }
}

/// 问其他主机要的：各台只要这几样。
fn brief() -> SystemAsk {
    SystemAsk {
        brief: true,
        hosts: None,
    }
}

/// 把 `stream` 里一份份的主机信息转交。返回停下的原因；叫停了、`leave` 了是 None。
fn relay(
    stream: &Stream,
    halt: &Halt,
    tell: Tell,
    leave: &dyn Fn() -> bool,
) -> Option<(HostState, String)> {
    let off = |why: String| Some((HostState::Off, why));
    while !halt.stopped() {
        match stream.next(Duration::from_millis(200)) {
            Ok(Streamed::Chunk(value)) => {
                if let Ok(info) = serde_json::from_value(value) {
                    tell(on(info));
                }
                if leave() {
                    return None;
                }
            }
            Ok(Streamed::End(Err(err))) if err.code == ErrorCode::UnknownMethod => {
                let why = tr("此主机的常驻进程版本过旧，请更新");
                return Some((HostState::Old, why.into()));
            }
            Ok(Streamed::End(Err(err))) => return off(err.message),
            Ok(Streamed::End(Ok(value))) => {
                let supported = value.get("supported").and_then(Value::as_bool);
                return off(match supported {
                    Some(false) => tr("不支持此系统").into(),
                    _ => tr("主机连接已断开").into(),
                });
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return off(stream.down().message()),
        }
    }
    None
}
