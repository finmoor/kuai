//! 几台主机共用一份设置：和名单里的主机交换。分几类（[`Class`]），各算各的摘要。
//!
//! 「远程」页的数据怎么合并见 [`fr_core::replica`]；别的几类见 [`fr_core::ledger`]，这台怎么做见 [`config`]。
//!
//! - **谁连谁**：这台对名单里的主机（[`Store::servers`]，启用的）发起。名单为空的主机只等别人来。收到的有
//!   新东西，再转给自己名单里的，所以改动经在线的主机转达，不必两台同时在线。
//! - **什么时候**：
//!   - 本机改了：等 2 秒，合成一次；
//!   - 常驻进程启动 10 秒后；
//!   - 已经连着的链路，每 30 秒比一次摘要；那台不能登录其他主机的，10 秒；
//!   - 失败的，隔 1、5、30 分钟再试；要人处理的（登录被拒绝）隔 6 小时，本机改了别的不去试。
//! - **不许问人**：要密码、要确认主机密钥而没存着的连不上，记下原因，等前端连过、记住了再说。
//! - **交换**（`sync.exchange`，见 [`Exchange`]）：先发各类的摘要，对方的不一样就回整份；合并以后还和对方不
//!   一样，再把整份发过去。
//! - **信多少**：加进名单就是完全信任，它改的、转达的都直接用。写坏的不收：编号、时间戳核对过才收
//!   （[`replica::id_ok`]、[`replica::AHEAD`]），换一个标识、说自己是别的主机也不行（[`Op::SeenServer`]）。

use crate::sync::{CondvarExt as _, LockExt as _};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::lack::Lacks;
use fr_core::ledger::Class;
use fr_core::protocol::{ApiError, DialFailure, ErrorCode, method as m};
use fr_core::replica::{self, Member, Shared as Part};
use fr_core::store::{Server, Store, now_ms};
use fr_core::sync::{self, Digests, Exchange, Pick, Status};

use crate::conn::Shared;
use crate::dial::Local;
use crate::dial::link::{Hold, Link};
use crate::let_in;
use crate::twin::{self, Twins};

pub(crate) mod config;
pub mod homes;
pub mod keys;
pub mod unify;

/// 本机改了以后等这么久再交换：一串改动合成一次
const SETTLE: Duration = Duration::from_secs(2);
/// 常驻进程启动后等这么久先交换一次
const START: Duration = Duration::from_secs(10);
/// 连着的链路隔这么久比一次摘要；`mute` 的主机不能登录这台，有事（请求、改动）没法自己来说，问得勤些
fn live_check(mute: bool) -> Duration {
    // 集成测试（经替身的 ssh 连的）不等那么久
    let test = cfg!(debug_assertions) && std::env::var_os("FR_TEST_KUAID").is_some();
    Duration::from_secs(match (test, mute) {
        (true, _) => 3,
        (_, true) => 10,
        (_, false) => 30,
    })
}
/// 失败以后隔多久再试（次数越多隔得越久）
const RETRY: [Duration; 3] = [
    Duration::from_secs(60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(30 * 60),
];
/// 登录被拒绝、主机密钥要确认的：没人来答，再试也一样，次数多了还会被它当成在猜密码封掉
const STUCK: Duration = Duration::from_secs(6 * 60 * 60);
/// 还没放行这台的（见 [`let_in::awaited`]）等这么久再去：刚加入时别处要先把这台的公钥转给它
const ADMIT: Duration = Duration::from_secs(15);
/// 没人说改了什么，隔这么久也记一次账：有的（插件的开发目录、换了的登录）变了没人来说
const LOOK: Duration = Duration::from_secs(60);
/// 别的主机要读存着的会话才答得出的（[`ask`]），最多等多久
const ANSWER: Duration = Duration::from_secs(180);
/// 隔多久重看一遍这台上缺什么（[`lacking`]）
const LACKS: Duration = Duration::from_secs(30);

/// 同步的状态，放在 [`Shared`] 里；干活的线程见 [`start`]。
#[derive(Default)]
pub struct Replicator {
    state: Mutex<State>,
    wake: Condvar,
    pub(crate) config: config::Config,
}

#[derive(Default)]
struct State {
    /// 本机改过、还没和各台交换；值是最近一次改动的时刻
    dirty: Option<Instant>,
    /// 名单里各台，按 id
    peers: HashMap<String, Peer>,
    /// 上次算的摘要：改动不是同步的那几项（仓库、工作区）不用交换
    digests: Digests,
    /// 有什么改过，还没记账
    stale: bool,
    /// 上次记账的时刻
    looked: Option<Instant>,
    /// 这台上用不了的几条、什么时候看的（[`lacking`]）：有什么改过就重看
    lacks: Option<(Instant, Lacks, Vec<String>)>,
    /// 各台这次运行的号：标识一样的两台认得出来
    twins: Twins,
    /// 刚连上、等着交换的链路（[`reach`]）：占着，交换以前不收走
    holds: HashMap<String, Hold>,
    /// 上次给各端看的是什么、是第几次
    shown: String,
    turn: u64,
}

#[derive(Default, Clone)]
struct Peer {
    ok_at: Option<u64>,
    error: Option<String>,
    /// 失败是因为两台的 Kuai 版本不一样
    old: bool,
    failures: usize,
    /// 失败以后下一次试的时刻
    retry: Option<Instant>,
    /// 上次的失败要人来处理，那时这台主机是这样设的：到了时刻、连上了、改了设置才再试，不因为本机
    /// 别的改了就去试
    stuck: Option<Server>,
    /// 上次比摘要的时刻
    checked: Option<Instant>,
    /// 还没放行这台，等过一次了（[`ADMIT`]）
    held: bool,
    /// 正在另外连（[`reach`]）
    dialing: bool,
    /// 正在连的时候用户点了「立即同步」：这次没连上，马上再连一次，不照间隔等
    again: bool,
    /// 另外连上了，轮到它交换
    reached: bool,
}

impl State {
    /// 这一轮要交换的：本机改过（等够了）的全部、到了重试时刻的、连着而该比摘要的。`mute` 是不能登录这台的（见
    /// [`live_check`]）。一台一台来，连着的在前；没连着的另外去连（[`reach`]），正在连的这一轮不算。
    fn due(
        &mut self,
        peers: &[Server],
        live: &[String],
        mute: impl Fn(&Server) -> bool,
        now: Instant,
    ) -> Vec<Server> {
        let all = self.dirty.is_some_and(|at| now >= at + SETTLE);
        if all {
            self.dirty = None;
        }
        let listed = |id: &str| peers.iter().any(|server| server.id == id);
        self.peers.retain(|id, _| listed(id));
        self.holds.retain(|id, _| listed(id));
        let mut due: Vec<Server> = (peers.iter())
            .filter(|server| {
                let peer = self.peers.entry(server.id.clone()).or_default();
                if peer.dialing {
                    return false;
                }
                let up = live.contains(&server.id);
                let retry = peer.retry.is_some_and(|at| now >= at);
                let every = live_check(mute(server));
                let check = up && peer.checked.is_none_or(|at| now >= at + every);
                let all = all && (up || peer.stuck.is_none());
                let edited = peer.stuck.as_ref().is_some_and(|then| then != *server);
                // 设了「不自动连接」的：连着才交换，不为同步去拨
                (all || retry || check || edited) && (up || !server.manual_connect)
            })
            .cloned()
            .collect();
        due.sort_by_key(|server| !live.contains(&server.id));
        due
    }

    /// `server` 还没放行这台：头一次先等等再去，免得白白被拒绝。
    fn hold(&mut self, server: &Server, now: Instant) {
        let peer = self.peers.entry(server.id.clone()).or_default();
        if !std::mem::replace(&mut peer.held, true) && peer.checked.is_none() {
            peer.retry = Some(now + ADMIT);
            peer.stuck = Some(server.clone());
        }
    }

    /// 等着放行这台的（[`Self::hold`]）到时刻了：先问哪几台，它们那里知道得早。`up` 是连着的。
    fn ask_first(&self, peers: &[Server], up: &[String]) -> Vec<Server> {
        let well = |server: &&Server| {
            (self.peers.get(&server.id))
                .is_some_and(|one| one.ok_at.is_some() && one.error.is_none())
        };
        let mut asked: Vec<&Server> = peers.iter().filter(well).collect();
        asked.sort_by_key(|server| !up.contains(&server.id));
        asked.into_iter().take(2).cloned().collect()
    }

    /// 去连主机 `id` 的那次有结果了；没连上要不要马上再连。
    fn dialed(&mut self, id: &str) -> bool {
        let peer = self.peers.get_mut(id);
        peer.is_some_and(|peer| {
            peer.dialing = false;
            std::mem::take(&mut peer.again)
        })
    }

    /// 和 `server` 交换过一次。`awaited`：它还没放行这台，被拒绝了也接着试。
    fn tried(&mut self, server: &Server, result: Result<()>, awaited: bool, now: Instant) {
        self.holds.remove(&server.id);
        let peer = self.peers.entry(server.id.clone()).or_default();
        peer.checked = Some(now);
        peer.reached = false;
        match result {
            Ok(()) => {
                peer.ok_at = Some(now_ms());
                (peer.error, peer.old) = (None, false);
                peer.failures = 0;
                (peer.retry, peer.stuck) = (None, None);
            }
            Err(err) => {
                peer.stuck = DialFailure::of(&err)
                    .is_some_and(|failure| failure.needs_user())
                    .then(|| server.clone());
                let wait = match peer.stuck {
                    Some(_) if !awaited => STUCK,
                    // 换好了标识要认得出来，不越隔越久
                    None if twin::of(&err).is_some() => twin::RETRY,
                    _ => RETRY[peer.failures.min(RETRY.len() - 1)],
                };
                peer.failures += 1;
                peer.old = err.is::<Outdated>();
                peer.retry = Some(now + wait);
                peer.error = Some(format!("{err:#}"));
            }
        }
    }
}

/// 对方的常驻进程不认得这台的说法：两台的 Kuai 版本不一样。
#[derive(Debug)]
struct Outdated;

impl std::fmt::Display for Outdated {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr("两台主机的 Kuai 版本不一致"))
    }
}

impl std::error::Error for Outdated {}

impl Replicator {
    /// 可能同步的东西改过（存了盘）：干活的线程记账，变了的排一次交换。
    pub fn changed(&self) {
        let mut state = self.state.locked();
        (state.stale, state.lacks) = (true, None);
        self.wake.notify_all();
    }

    /// 名单、登录权变了（不在各类的摘要里）：排一次交换。
    pub fn push(&self) {
        let mut state = self.state.locked();
        state.stale = true;
        state.dirty = Some(Instant::now());
        self.wake.notify_all();
    }

    /// 马上和各台交换一次（前端点了「立即同步」）。
    pub fn poke(&self) {
        let mut state = self.state.locked();
        (state.stale, state.lacks) = (true, None);
        state.dirty = Some(Instant::now() - SETTLE);
        for peer in state.peers.values_mut() {
            (peer.retry, peer.stuck) = (None, None);
            peer.again = peer.dialing;
        }
        self.wake.notify_all();
    }

    /// 存了主机 `id` 登录用的密码、口令：上次因为它没连上的，现在就试。
    pub fn unlocked(&self, id: &str) {
        let mut state = self.state.locked();
        if let Some(peer) = state.peers.get_mut(id)
            && peer.stuck.take().is_some()
        {
            peer.retry = Some(Instant::now());
            self.wake.notify_all();
        }
    }

    /// 各台同步得怎么样。有还没记的先记。
    pub fn status(&self, shared: &Shared) -> Status {
        let stale = {
            let state = self.state.locked();
            state.stale || state.looked.is_none()
        };
        if stale {
            refresh(shared);
        }
        self.look(shared)
    }

    fn look(&self, shared: &Shared) -> Status {
        let store = shared.workspaces.kept();
        let me = shared.workspaces.machine();
        let mut status = Status {
            me: me.to_string(),
            ..Status::default()
        };
        for class in LISTED {
            let digest = listed_digest(shared, &store, class);
            (status.digests).insert(class.id().to_string(), digest);
        }
        self.config.lock(shared).fill(shared, &mut status);
        let_in::fill(shared, &store, &mut status);
        let state = self.state.locked();
        status.twins = state.twins.list(Instant::now());
        status.run = twin::run().to_string();
        status.peers = (peers_of(&store, me).into_iter())
            .map(|server| {
                let peer = state.peers.get(&server.id).cloned().unwrap_or_default();
                sync::Peer {
                    server: server.id.clone(),
                    machine: server.machine.clone().unwrap_or_default(),
                    ok_at: peer.ok_at,
                    error: peer.error,
                    old: peer.old,
                }
            })
            .collect();
        status
    }

    /// 给各端看的变了，叫它们重读。
    fn tell(&self, shared: &Shared) {
        let mut status = self.look(shared);
        // 时刻每次都在变，跟着别的一起读
        (status.peers.iter_mut()).for_each(|peer| peer.ok_at = peer.ok_at.map(|_| 0));
        // AI 加了等着允许的不在账上，页面也要重读
        let marks = [
            Some(shared.native.plugins().mark()),
            crate::mcp::hub().map(|hub| hub.mark()),
            crate::skills::lib().map(|lib| lib.mark()),
            crate::memory::here().map(|memory| memory.mark()),
        ];
        // MCP、技能的页面里列着仓库
        let repos = shared.workspaces.get().repos;
        let shown = serde_json::to_string(&(status, marks, repos)).unwrap_or_default();
        let turn = {
            let mut state = self.state.locked();
            if state.shown == shown {
                return;
            }
            state.shown = shown;
            state.turn += 1;
            state.turn
        };
        shared.workspaces.lay_sync(turn);
    }
}

/// 记录在名单（[`Store`]）里的两类，别的在账上（[`config`]）。
const LISTED: [Class; 2] = [Class::Hosts, Class::Ssh];

/// 主机名单、「远程」页的摘要：同步的那几项，「远程」页的加上密码。
fn listed_digest(shared: &Shared, store: &Store, class: Class) -> String {
    let mut part = replica::part(store);
    if class == Class::Ssh {
        part.secrets = crate::sshx::secrets::export(&shared.ssh_secrets(), store);
    }
    replica::digest(&part.only(class))
}

/// 这台各类的摘要。
fn digests_of(shared: &Shared) -> Digests {
    let store = shared.workspaces.kept();
    let mut digests = (shared.replica.config.lock(shared)).digests(&Class::ALL.into());
    for class in LISTED {
        digests.insert(class.id().to_string(), listed_digest(shared, &store, class));
    }
    digests
}

/// 名单里能和这台同步的主机：启用的、不是这台自己。容器这类不经 ssh 的不算：多半是临时的环境，不把密钥、
/// 密码放进去。
fn peers_of<'a>(store: &'a Store, me: &str) -> Vec<&'a Server> {
    (store.servers.iter())
        .filter(|server| !server.disabled && server.reach.is_none())
        .filter(|server| server.machine.as_deref() != Some(me))
        .collect()
}

/// 记账，换好该换的；摘要变了就排一次交换。
fn refresh(shared: &Shared) {
    {
        let mut state = shared.replica.state.locked();
        state.stale = false;
        state.looked = Some(Instant::now());
    }
    settle(shared, None);
    let digests = digests_of(shared);
    {
        let mut state = shared.replica.state.locked();
        if state.digests != digests {
            state.digests = digests;
            state.dirty = Some(Instant::now());
            shared.replica.wake.notify_all();
        }
    }
    shared.replica.tell(shared);
}

fn settle(shared: &Shared, got: Option<&config::Got>) {
    if let Err(err) = (shared.replica.config.lock(shared)).settle(shared, got) {
        crate::daemon::log(&format!("Sync: {err:#}"));
    }
}

/// 起干活的线程（常驻进程启动时）。
pub fn start(shared: &Arc<Shared>) {
    // 升级上来的主机、分组填的是私钥文件：导入成密钥
    let ops = crate::sshx::vault::migrate(&shared.ssh_keys(), &shared.workspaces.kept());
    if !ops.is_empty()
        && let Err(err) = shared.workspaces.apply(&ops)
    {
        crate::daemon::log(&format!("Failed to import host private key: {err:#}"));
    }
    enroll(shared);
    let weak = Arc::downgrade(shared);
    let hook = weak.clone();
    shared.workspaces.on_change(Arc::new(move || {
        if let Some(shared) = hook.upgrade() {
            shared.replica.changed();
        }
    }));
    refresh(shared);
    shared.replica.state.locked().dirty = Some(Instant::now() + START - SETTLE);
    crate::facts::start(weak.clone());
    let fetching = weak.clone();
    std::thread::spawn(move || run(weak));
    // 取插件要很久，另外做，不挡着别的
    std::thread::spawn(move || {
        while let Some(shared) = fetching.upgrade() {
            match homes::work(&shared) {
                true => shared.replica.changed(),
                false => (shared.native.plugins().fetches).wait(Duration::from_secs(15)),
            }
        }
    });
}

/// 名单里总有自己：没有就登记上（见 [`replica::enroll`]）。被移除了的不自己加回来。
pub(crate) fn enroll(shared: &Shared) {
    let me = shared.workspaces.machine().to_string();
    if let_in::left(shared) {
        return;
    }
    let entered = shared.workspaces.change(|store| {
        let before = store.clone();
        let new = replica::enroll(store, &me);
        if new {
            replica::stamp(&before, store, &me, now_ms());
        }
        Ok((new, ()))
    });
    if let Err(err) = entered {
        crate::daemon::log(&format!("Could not add this host to the list: {err:#}"));
    }
}

fn run(weak: Weak<Shared>) {
    loop {
        let Some(shared) = weak.upgrade() else {
            return;
        };
        let look = {
            let state = shared.replica.state.locked();
            state.stale || state.looked.is_none_or(|at| at.elapsed() >= LOOK)
        };
        if look {
            // 列表里没有了的密钥（这台删的、别的主机删的），文件也删掉
            crate::sshx::vault::prune(&shared.ssh_keys(), &shared.workspaces.kept());
            refresh(&shared);
        }
        let store = shared.workspaces.kept();
        let me = shared.workspaces.machine().to_string();
        let live = shared.hosts.live();
        let peers: Vec<Server> = peers_of(&store, &me).into_iter().cloned().collect();
        let admitted = let_in::admitted(&shared);
        let mute = |server: &Server| {
            let machine = server.machine.as_deref().unwrap_or_default();
            !admitted.hosts.contains_key(machine)
        };
        let waits = |server: &Server| let_in::awaited(&shared, &store, server);
        let due = {
            let (mut state, now) = (shared.replica.state.locked(), Instant::now());
            for server in peers.iter().filter(|server| waits(server)) {
                state.hold(server, now);
            }
            let mut due = state.due(&peers, &live, mute, now);
            if due.iter().any(&waits) {
                let asked = state.ask_first(&peers, &live).into_iter();
                let fresh: Vec<Server> = asked.filter(|one| !due.contains(one)).collect();
                due.extend(fresh);
                due.sort_by_key(&waits);
            }
            // 还没放行这台的要照先后来：先问的那几台替它说好了再去
            let whole = due.iter().any(&waits);
            let near = |server: &Server| {
                let peer = state.peers.get(&server.id);
                whole || live.contains(&server.id) || peer.is_some_and(|peer| peer.reached)
            };
            let (due, far): (Vec<_>, Vec<_>) = due.into_iter().partition(near);
            drop(state);
            far.into_iter().for_each(|server| reach(&shared, server));
            due
        };
        for server in &due {
            let result = exchange(&shared, server);
            let awaited = let_in::awaited(&shared, &shared.workspaces.kept(), server);
            let result = result.map_err(|err| let_in::why(&shared, &server.id, err));
            (shared.replica.state.locked()).tried(server, result, awaited, Instant::now());
        }
        if let Err(err) = touch_me(&shared) {
            crate::daemon::log(&format!("Sync: could not update local state: {err:#}"));
        }
        if !due.is_empty() {
            shared.replica.tell(&shared);
        }
        // 等到下一件事：改动等够了、最早的重试、下一次比摘要；最多等 10 秒再看名单
        let state = shared.replica.state.locked();
        let mut wait = Duration::from_secs(10);
        if state.stale {
            continue;
        }
        if let Some(at) = state.dirty {
            wait = wait.min((at + SETTLE).saturating_duration_since(Instant::now()));
        }
        for peer in state.peers.values().filter(|peer| !peer.dialing) {
            if let Some(at) = peer.retry {
                wait = wait.min(at.saturating_duration_since(Instant::now()));
            }
        }
        let _ =
            (shared.replica.wake).wait_timeout_locked(state, wait.max(Duration::from_millis(50)));
    }
}

/// 没连着的另开一个线程去连，连上了再轮到它交换：关着机、连上了不说话的要等到超时，这期间别的主机照样同步。
fn reach(shared: &Arc<Shared>, server: Server) {
    (shared.replica.state.locked().peers)
        .entry(server.id.clone())
        .or_default()
        .dialing = true;
    let shared = shared.clone();
    std::thread::spawn(move || {
        let linked = link_to(&shared, &server);
        let awaited = let_in::awaited(&shared, &shared.workspaces.kept(), &server);
        let linked = linked.map_err(|err| let_in::why(&shared, &server.id, err));
        let now = Instant::now();
        let mut state = shared.replica.state.locked();
        let again = state.dialed(&server.id);
        match linked {
            Ok((_, hold)) => {
                if let Some(peer) = state.peers.get_mut(&server.id) {
                    (peer.reached, peer.retry) = (true, Some(now));
                    state.holds.insert(server.id.clone(), hold);
                }
                drop(state);
            }
            Err(err) => {
                state.tried(&server, Err(err), awaited, now);
                if again && let Some(peer) = state.peers.get_mut(&server.id) {
                    (peer.retry, peer.stuck) = (Some(now), None);
                }
                drop(state);
                shared.replica.tell(&shared);
            }
        }
        shared.replica.wake.notify_all();
    });
}

/// 到名单里的 `server` 的链路：有就用，没有就不问人地连一条。
fn link_to(shared: &Arc<Shared>, server: &Server) -> Result<(Arc<Link>, Hold)> {
    let local = Local {
        store: shared.workspaces.get(),
        build: shared.build.clone(),
        exe: crate::exe()?,
    };
    let linked = shared.hosts.quiet_link(&server.id, &local);
    linked.inspect_err(|err| let_in::refused(shared, err))
}

/// 本机这一份，交换前补好时间戳，带上密码。
fn mine(shared: &Shared) -> Result<Part> {
    let me = shared.workspaces.machine().to_string();
    let (store, mut part) = shared.workspaces.change(|store| {
        let part = replica::shared(store, &me, now_ms());
        Ok((true, part))
    })?;
    part.secrets = crate::sshx::secrets::export(&shared.ssh_secrets(), &store);
    Ok(part)
}

/// 这台上用不了的几条，和能用来整理记忆的程序。查程序在不在要翻 `PATH` 里各个目录，没改什么的半分钟看一次；
/// 一时看不准的照旧。
fn lacking(shared: &Shared, me: &str) -> (Lacks, Vec<String>) {
    let kept = shared.replica.state.locked().lacks.clone();
    if let Some((_, lacks, can)) = kept.filter(|(at, ..)| at.elapsed() < LACKS) {
        return (lacks, can);
    }
    let lacks = crate::lacks::look(shared).unwrap_or_else(|| {
        let was = (shared.workspaces.kept().replica.members).remove(me);
        was.map(|was| was.lacks).unwrap_or_default()
    });
    let setting = shared.native.oneshot_setting(&shared.presets());
    let ready = setting.programs.into_iter().filter(|one| one.ready());
    let mut can: Vec<String> = ready.map(|one| one.program).collect();
    can.sort();
    can.dedup();
    shared.replica.state.locked().lacks = Some((Instant::now(), lacks.clone(), can.clone()));
    (lacks, can)
}

/// 更新本机在「参与的主机」里的那项（名称、公钥、摘要）：别的主机据此看出和它同步了没有。
fn touch_me(shared: &Shared) -> Result<()> {
    let me = shared.workspaces.machine().to_string();
    let signer = shared.replica.config.lock(shared).signer(shared).ok();
    let key = signer.as_ref().map(|key| key.public()).unwrap_or_default();
    let digests = digests_of(shared);
    // 一时读不出来的照旧
    let login = let_in::login(shared).unwrap_or_else(|err| {
        crate::daemon::log(&format!("Could not read login key: {err:#}"));
        let was = (shared.workspaces.kept().replica.members).remove(&me);
        was.map(|was| was.login).unwrap_or_default()
    });
    let facts = shared.facts.get();
    let (lacks, can) = lacking(shared, &me);
    let memory = crate::memory::here().map_or_else(Default::default, |memory| memory.report());
    let mut now = Member {
        name: shared.workspaces.called(),
        key,
        digests,
        login,
        user: facts.user,
        ssh: facts.ssh,
        addrs: facts.addrs,
        lets: let_in::lets(shared),
        projects: told_projects(),
        lacks,
        memory: fr_core::memory::Report {
            can: Some(can),
            ..memory
        },
        ..Member::default()
    };
    let text = now.text(&me);
    now.sig = signer.map(|key| key.sign(&text)).unwrap_or_default();
    shared.workspaces.change(|store| {
        let changed = replica::touch_member(store, &me, now, now_ms());
        Ok((changed, ()))
    })?;
    Ok(())
}

/// 这台上有哪些项目。
fn told_projects() -> Vec<fr_core::project::Spot> {
    crate::projects::here().map_or_else(Vec::new, |projects| projects.told())
}

/// 本机自己报的那份，现在的。
pub(crate) fn own_member(shared: &Shared) -> Result<Member> {
    touch_me(shared)?;
    let mut members = shared.workspaces.kept().replica.members;
    Ok(members
        .remove(shared.workspaces.machine())
        .unwrap_or_default())
}

/// 共用设置的各台，这台在前，和各自报的记忆。`live`：连着，或者刚交换过。
pub(crate) fn hosts(shared: &Shared) -> Vec<(fr_core::memory::Host, fr_core::memory::Report)> {
    let store = shared.workspaces.get();
    let me = shared.workspaces.machine();
    let live = shared.hosts.live();
    let state = shared.replica.state.locked();
    let near = |server: &Server| {
        let peer = state.peers.get(&server.id);
        live.contains(&server.id) || peer.is_some_and(|peer| peer.reached && peer.error.is_none())
    };
    (fr_core::sync_view::tags(&store, me, "", &Default::default()).into_iter())
        .map(|tag| {
            let member = store.replica.members.get(&tag.machine);
            let report = member
                .map(|member| member.memory.clone())
                .unwrap_or_default();
            let is = |server: &&Server| server.machine.as_deref() == Some(&tag.machine);
            let host = fr_core::memory::Host {
                live: tag.machine == me || store.servers.iter().find(is).is_some_and(near),
                name: tag.name,
                machine: tag.machine,
                own: report.own,
                can: report.can.clone(),
            };
            (host, report)
        })
        .collect()
}

/// 问名单里的主机 `machine`。
pub(crate) fn ask(
    shared: &Arc<Shared>,
    machine: &str,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value> {
    let store = shared.workspaces.get();
    let is = |server: &&Server| server.machine.as_deref() == Some(machine);
    let server = store.servers.iter().find(is);
    let server = server.ok_or_else(|| anyhow::anyhow!(tr("主机未连接")))?;
    let (link, _hold) = link_to(shared, server)?;
    anyhow::ensure!(link.machine == machine, tr("该地址现在是另一台主机"));
    link.call_in(method, params, ANSWER)
}

/// 和名单里的 `server` 交换一次。
pub(crate) fn exchange(shared: &Arc<Shared>, server: &Server) -> Result<()> {
    let (link, _hold) = link_to(shared, server)?;
    // 链路上的编号是接通那时的，它后来改了就是旧的：认过的听它交换时说的（[`coded`]）
    let known = server.machine.as_deref() == Some(&link.machine) && !server.codes.is_empty();
    let codes = if known { &server.codes } else { &link.codes };
    seen(shared, server, &link.machine, codes)?;
    // 名单里的这台就是自己
    if link.machine == shared.workspaces.machine() {
        return Ok(());
    }
    let_in::introduce(shared, &link)?;
    exchange_with(shared, &server.id, &link.machine, |ask| call(&link, ask))?;
    let_in::fulfil(shared, &server.id, &link.machine)
}

/// 名单里的 `server` 是用密码登录上的、已有的主机，这台要加入它那边：它放行这台（登录得上就放行），这台也放行它。返回它自己能不能
/// 登录其他主机：不能的引荐不了这台。
pub(crate) fn join_listed(shared: &Arc<Shared>, server: &Server) -> Result<bool> {
    let local = Local {
        store: shared.workspaces.get(),
        build: shared.build.clone(),
        exe: crate::exe()?,
    };
    let (link, _hold) = shared.hosts.quiet_link(&server.id, &local)?;
    let entered = let_in::knock(shared, &link)?;
    drop((link, _hold));
    exchange(shared, server)?;
    joined(shared, &server.id, entered.can)?;
    Ok(entered.can)
}

/// 交换过了：对方能登录其他主机的（`can`）放行它，不能的替这台请求。
fn joined(shared: &Shared, server: &str, can: bool) -> Result<()> {
    if !can {
        return let_in::ask(shared, false);
    }
    let ask = fr_core::pass::PassAsk {
        server: server.to_string(),
        state: fr_core::pass::PassState::Login,
        ..Default::default()
    };
    // 公钥由调用的人写：要不要弹 UAC 它才知道
    let_in::pass(shared, &ask, crate::pair::Origin::default(), &|| false).map(drop)
}

/// 连上了 `server`，它说自己是 `machine`：和记着的不一样就记下。刚加的、改过地址的，这时才知道是哪台；
/// 各处也才认得出、叫得出名字。`codes` 是它的主机编号。
pub(crate) fn seen(
    shared: &Shared,
    server: &Server,
    machine: &str,
    codes: &[String],
) -> Result<()> {
    if !shared.workspaces.seen(server, machine, codes)? {
        return Ok(());
    }
    let store = shared.workspaces.kept();
    let known = store
        .server(&server.id)
        .and_then(|server| server.machine.as_deref());
    // 认下的是另一台：这个地址现在是别的机器的
    anyhow::ensure!(known == Some(machine), tr("该地址现在是另一台主机"));
    // 认出和名单里另一条是同一台：并起来
    absorb_listed(shared, Part::default())?;
    let_in::added(shared, &server.id, machine)
}

/// 交换的那台说了它现在的主机编号：记到名单里它那条上。
fn coded(shared: &Shared, got: &Exchange) -> Result<()> {
    let store = shared.workspaces.kept();
    let told = |server: &&Server| {
        !got.codes.is_empty() && server.machine.as_deref() == Some(got.from.as_str())
    };
    for server in store.servers.iter().filter(told) {
        shared.workspaces.seen(server, &got.from, &got.codes)?;
    }
    Ok(())
}

/// 和名单里的 `server`（编号）、也就是 `to`（机器标识）交换一次；`call` 把一次 `sync.exchange` 发给对方、等回答。
fn exchange_with(
    shared: &Shared,
    server: &str,
    to: &str,
    call: impl Fn(&Exchange) -> Result<Exchange>,
) -> Result<()> {
    let call = |ask: Exchange| -> Result<Exchange> {
        let got = call(&ask).inspect_err(|err| told_twin(shared, err))?;
        anyhow::ensure!(got.from == to, tr("主机的机器标识前后不一致，未同步"));
        one_of(shared, &got)?;
        // 合并以后就看不出来了
        if bare(&got) {
            let_in::unlisted(shared, server, to)?;
        }
        absorb(shared, &got, Some(server))?;
        coded(shared, &got)?;
        Ok(got)
    };
    refresh(shared);
    let mut last = call(say(shared, &BTreeSet::new(), &BTreeSet::new())?)?;
    let whole = differ(shared, &last.digests);
    if !whole.is_empty() || !last.need.is_empty() {
        last = call(say(shared, &whole, &last.need)?)?;
    }
    agreed(shared, &last)?;
    // 别的都说好了：没给成的下次再说
    if let Some(lib) = crate::skills::lib()
        && let Err(err) = carry(shared, &lib, last, call)
    {
        crate::daemon::log(&format!("Sync: could not transfer skills: {err:#}"));
    }
    Ok(())
}

/// 两边缺的技能正文，一截一截地给（[`crate::skills`] 的 `pack`），给到谁都不缺、给不出来为止。
fn carry(
    shared: &Shared,
    lib: &crate::skills::Lib,
    mut last: Exchange,
    call: impl Fn(Exchange) -> Result<Exchange>,
) -> Result<()> {
    let mut before = None;
    loop {
        let now = (lib.lacks(), last.lacks.clone());
        if (now.0.is_empty() && now.1.is_empty()) || before.as_ref() == Some(&now) {
            return Ok(());
        }
        let mut ask = say(shared, &BTreeSet::new(), &BTreeSet::new())?;
        (ask.carry, ask.pieces) = (true, lib.give(&now.1));
        last = call(ask)?;
        before = Some(now);
    }
}

/// `got` 给的名单里除了它自己没有别的主机：它一直只被别人连。
fn bare(got: &Exchange) -> bool {
    let own = |one: &Server| one.machine.as_deref() == Some(&got.from);
    (got.hosts.as_ref()).is_some_and(|list| list.servers.iter().all(own))
}

/// 只把名单和登录权告诉对方，不管它回什么：刚移除了它，它听了自己清名单。
pub(crate) fn bid(shared: &Shared, call: impl Fn(&Exchange) -> Result<Exchange>) -> Result<()> {
    match call(&say(shared, &BTreeSet::new(), &BTreeSet::new())?) {
        Err(err) if ApiError::code_of(&err) != Some(ErrorCode::Denied) => Err(err),
        _ => Ok(()),
    }
}

/// `sync.exchange`：别的主机来交换。
pub fn answer(shared: &Shared, ask: Exchange) -> Result<Exchange> {
    one_of(shared, &ask)?;
    let known = replica::id_ok(&ask.from) && ask.from != shared.workspaces.machine();
    anyhow::ensure!(known, tr("主机的机器标识无效，未同步"));
    absorb(shared, &ask, None)?;
    coded(shared, &ask)?;
    agreed(shared, &ask)?;
    // 不一样就回整份（它推过来合并了还不一样：它缺本机的）
    let whole = differ(shared, &ask.digests);
    let mut said = say(shared, &whole, &ask.need)?;
    if let Some(lib) = crate::skills::lib().filter(|_| ask.carry) {
        said.pieces = lib.give(&ask.lacks);
    }
    Ok(said)
}

/// 说话的（`got`）是独一台，不是和别的主机共用一个标识的两台里的一台（见 [`crate::twin`]）：两台的混在一起，名单里那条
/// 一会儿是这台的地址，一会儿是那台的。
fn one_of(shared: &Shared, got: &Exchange) -> Result<()> {
    let now = Instant::now();
    let twin = {
        let mut state = shared.replica.state.locked();
        if got.from == shared.workspaces.machine() && got.run != twin::run() {
            state.twins.told(&got.from, now);
        }
        state.twins.saw(&got.from, &got.run, now)
    };
    match twin {
        true => Err(twin::refusal(&got.from)),
        false => Ok(()),
    }
}

/// 对方不和这台同步，是因为另有一台的标识和这台一样：记下，给用户看。
pub(crate) fn told_twin(shared: &Shared, err: &anyhow::Error) {
    if twin::of(err).is_some_and(|machine| machine == shared.workspaces.machine()) {
        twinned(shared);
    }
}

/// 有另一台的标识和这台一样。
pub(crate) fn twinned(shared: &Shared) {
    let me = shared.workspaces.machine();
    (shared.replica.state.locked().twins).told(me, Instant::now());
    shared.replica.tell(shared);
}

/// 和对方的（`theirs`）不一样的几类；没读出来的不算。
fn differ(shared: &Shared, theirs: &Digests) -> BTreeSet<Class> {
    (digests_of(shared).into_iter())
        .filter(|(class, digest)| theirs.get(class).is_some_and(|their| their != digest))
        .filter_map(|(class, _)| Class::find(&class))
        .collect()
}

/// 和 `got` 里一样的几类：都对过了。
fn agreed(shared: &Shared, got: &Exchange) -> Result<()> {
    let same: BTreeSet<Class> = (digests_of(shared).into_iter())
        .filter(|(class, digest)| got.digests.get(class) == Some(digest))
        .filter_map(|(class, _)| Class::find(&class))
        .collect();
    shared.replica.config.lock(shared).met(&same)
}

/// 要对别的主机说的：各类的摘要，`whole` 几类的整份，它缺的密码 `need`。
fn say(shared: &Shared, whole: &BTreeSet<Class>, need: &BTreeSet<String>) -> Result<Exchange> {
    let me = shared.workspaces.machine().to_string();
    // 名单里总有自己：对方据此知道还有别的主机（丢了的由它补，不当成用户删的）
    touch_me(shared)?;
    let part = mine(shared)?;
    let store = shared.workspaces.kept();
    let mut config = shared.replica.config.lock(shared);
    let mut digests = config.digests(&Class::ALL.into());
    let listed = LISTED.map(|class| part.clone().only(class));
    for (class, part) in LISTED.iter().zip(&listed) {
        digests.insert(class.id().to_string(), replica::digest(part));
    }
    let [hosts, ssh] = listed;
    Ok(Exchange {
        run: twin::run().to_string(),
        codes: shared.workspaces.codes(),
        now: now_ms(),
        key: config.public(shared),
        roll: store.replica.roll(),
        digests,
        hosts: whole.contains(&Class::Hosts).then_some(hosts),
        ssh: whole.contains(&Class::Ssh).then_some(ssh),
        config: config.part(whole, need),
        need: config.need(),
        lacks: crate::skills::lib().map_or_else(BTreeMap::new, |lib| lib.lacks()),
        carry: false,
        pieces: BTreeMap::new(),
        from: me,
    })
}

pub(crate) fn call(link: &crate::dial::link::Link, ask: &Exchange) -> Result<Exchange> {
    let value = link
        .call(m::SYNC_EXCHANGE, serde_json::to_value(ask)?)
        .map_err(|err| match err.to_string().contains(m::SYNC_EXCHANGE) {
            true => Outdated.into(),
            false => err,
        })?;
    Ok(serde_json::from_value(value)?)
}

/// 收下别的主机给的。`server`：这台登录过去的，是名单里的哪台（编号）；它登录这台来的是 None。
fn absorb(shared: &Shared, got: &Exchange, server: Option<&str>) -> Result<()> {
    let me = shared.workspaces.machine().to_string();
    let now = now_ms();
    // 差这么多的，一台改的另一台不收，说不清为什么
    let apart = got.now != 0 && got.now.abs_diff(now) > replica::AHEAD;
    anyhow::ensure!(!apart, tr("两台主机的时间相差超过一年，未同步"));
    // 各台自己报的，签名对不上的不听
    let mut roll = got.roll.clone();
    for (machine, member) in &mut roll.members {
        if !keys::verify(&member.key, &member.text(machine), &member.sig) {
            member.at = 0;
        }
    }
    let was = shared.workspaces.kept();
    let gist = was.replica.gist();
    let (store, _) = shared.workspaces.change(|store| {
        let changed = store.replica.merge_roll(&roll, &me, &got.from, now);
        Ok((changed, ()))
    })?;
    // 刚放行这台的：等着的现在就去
    let lets = |store: &Store, machine: &str| {
        let member = store.replica.members.get(machine);
        member.is_some_and(|member| member.lets.contains(&me))
    };
    for server in &store.servers {
        let machine = server.machine.as_deref().unwrap_or_default();
        if lets(&store, machine) && !lets(&was, machine) {
            shared.replica.unlocked(&server.id);
        }
    }
    // 登录权在名单前面：删主机要看它移除了没有
    let_in::told(shared, &got.roll.passes)?;
    for (class, theirs) in LISTED.into_iter().zip([&got.hosts, &got.ssh]) {
        if let Some(theirs) = theirs {
            let mut theirs = theirs.clone().only(class);
            let mut heirs = false;
            if class == Class::Hosts {
                let store = shared.workspaces.kept();
                let mut removed = let_in::removed(shared);
                // 等着接替的登记先留着，见 [`replica::waits`]
                let all = removed.clone();
                removed.retain(|machine, _| !replica::waits(&store, &all, machine));
                heirs = removed.len() < all.len();
                let removed: BTreeSet<String> = removed.into_keys().collect();
                replica::keep_listed(&store, &mut theirs, &removed);
            }
            absorb_listed(shared, theirs)?;
            if class == Class::Hosts {
                enroll(shared);
            }
            // 接替的那台的登记可能刚到
            if heirs {
                let_in::hear(shared, &Default::default())?;
            }
        }
    }
    let whole = crate::skills::lib().is_some_and(|lib| lib.take_in(&got.pieces));
    let got = config::Got {
        from: &got.from,
        key: &got.key,
        server,
        part: got.config.as_ref(),
    };
    settle(shared, Some(&got));
    // 收齐了一份：别的主机可能也在等
    if whole {
        shared.replica.push();
    }
    let kept = shared.workspaces.kept();
    if let Err(err) = crate::dial::pick::write(&kept) {
        crate::daemon::log(&format!("Could not write known hosts: {err:#}"));
    }
    // 有新东西再转给自己名单里的
    match kept.replica.gist() == gist {
        true => shared.replica.changed(),
        false => shared.replica.push(),
    }
    Ok(())
}

/// 把主机名单、「远程」页的一份合并进来（记录、密码），做合并带来的后续（同 `state.apply`）。
fn absorb_listed(shared: &Shared, mut theirs: Part) -> Result<()> {
    let me = shared.workspaces.machine().to_string();
    let before = shared.workspaces.kept();
    let (store, outcome) = shared.workspaces.change(|store| {
        let outcome = replica::merge(store, &mut theirs, &me, now_ms());
        Ok((true, outcome))
    })?;
    if !outcome.folded.is_empty() {
        crate::daemon::log(&format!(
            "Sync: merged {} duplicate entries",
            outcome.folded.len()
        ));
    }
    // 私钥文件跟着列表改：改了 id、并掉的挪过去，删了的删掉
    let keys = shared.ssh_keys();
    for (from, to) in &outcome.renamed {
        if let (Some(from), Some(to)) = (from.strip_prefix("k:"), to.strip_prefix("k:")) {
            crate::sshx::vault::rename(&keys, from, to);
        }
    }
    for (kind, from, to) in &outcome.folded {
        if kind == replica::KEY {
            crate::sshx::vault::rename(&keys, from, to);
        }
    }
    for key in before
        .keys
        .iter()
        .filter(|key| store.key(&key.id).is_none())
    {
        crate::sshx::vault::remove(&keys, &key.id);
    }
    crate::sshx::secrets::import(
        &shared.ssh_secrets(),
        &store,
        &theirs.secrets,
        &outcome.renamed,
        &store.replica.merged,
    )?;
    shared.ssh_store_changed(&before, &store);
    // 撞了编号、改了的在前：改了以后还可能并进别的
    let server = |key: &str| {
        Some(
            key.strip_prefix(replica::SERVER)?
                .strip_prefix(':')?
                .to_string(),
        )
    };
    let renamed = outcome.renamed.iter();
    let renamed = renamed.filter_map(|(from, to)| Some((server(from)?, server(to)?)));
    let folded = (outcome.folded.iter())
        .filter(|(kind, ..)| kind == replica::SERVER)
        .map(|(_, from, to)| (from.clone(), to.clone()));
    let folded: Vec<(String, String)> = renamed.chain(folded).collect();
    shared.follow_merged(&before, &store, &folded);
    Ok(())
}

/// 没换上的马上再换一次。
pub fn retry(shared: &Shared, pick: &Pick) {
    shared.replica.config.lock(shared).retry(&pick.key);
    homes::retry(shared, &pick.key);
    refresh(shared);
}

#[cfg(test)]
#[path = "replica_tests.rs"]
mod tests;
