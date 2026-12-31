//! 几台主机之间的同步：和名单里的主机交换。分几类，各自开关（[`Class`]）。
//!
//! 「远程」页的数据怎么合并见 [`fr_core::replica`]；别的几类见 [`fr_core::ledger`]，这台怎么做见 [`config`]。
//!
//! - **谁连谁**：这台对名单里的主机（[`Store::servers`]，启用的）发起。名单为空的主机只等别人来。收到的有
//!   新东西，再转给自己名单里的，所以改动经在线的主机转达，不必两台同时在线。没有一类两台都开着的不去连，
//!   连着的时候才交换（哪台开着哪几类也要传）。
//! - **什么时候**：
//!   - 本机改了：等 2 秒，合成一次；
//!   - 常驻进程启动 10 秒后；
//!   - 已经连着的链路，每 30 秒比一次摘要；那台不能登录其他主机的，10 秒；
//!   - 失败的，隔 1、5、30 分钟再试；要人处理的（登录被拒绝）隔 6 小时，本机改了别的不去试。
//! - **不许问人**：要密码、要确认主机密钥而没存着的连不上，记下原因，等前端连过、记住了再说。
//! - **交换**（`sync.exchange`，见 [`Exchange`]）：先发各类的摘要，对方的不一样就回整份；合并以后还和对方不
//!   一样，再把整份发过去。只说两台都开着的几类。
//! - **信多少**：能登录这台的，什么都做得了，它说的都收，除非用户说了不直接采用它的更改。这台登录过去的可能被别人
//!   控制着：它的编号、时间戳核对过才收（[`replica::id_ok`]、[`replica::AHEAD`]），它说重新打开了哪台的同步不算数，
//!   换一个标识、说自己是别的主机也不行（[`Op::SeenServer`]）。

use crate::sync::{CondvarExt as _, LockExt as _};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::ledger::{self, Class};
use fr_core::protocol::{ApiError, DialFailure, ErrorCode, method as m};
use fr_core::replica::{self, Member, Shared as Part, Teller};
use fr_core::store::{Server, Store, now_ms};
use fr_core::sync::{self, Digests, Exchange, Forget, Pick, Status, Trust, Vouch};

use crate::conn::Shared;
use crate::dial::Local;
use crate::let_in;
use crate::twin::{self, Twins};

pub(crate) mod config;
pub mod homes;
pub mod keys;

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
    /// 上次告诉各台的「这台没在用的」（[`ledger::Part::doubt`]）：不在摘要里，变了要另说。键是机器标识
    told: HashMap<String, BTreeSet<String>>,
    /// 各台这次运行的号：标识一样的两台认得出来
    twins: Twins,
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
}

impl State {
    /// 这一轮要交换的：本机改过（等够了）的全部、到了重试时刻的、连着而该比摘要的。`mute` 是不能登录这台的（见
    /// [`live_check`]）。一台一台来，连着的在前：没连着的可能要等到超时，不耽误它们。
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
        self.peers
            .retain(|id, _| peers.iter().any(|server| server.id == *id));
        let mut due: Vec<Server> = (peers.iter())
            .filter(|server| {
                let peer = self.peers.entry(server.id.clone()).or_default();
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

    /// 和 `server` 交换过一次。`awaited`：它还没放行这台，被拒绝了也接着试。
    fn tried(&mut self, server: &Server, result: Result<()>, awaited: bool, now: Instant) {
        let peer = self.peers.entry(server.id.clone()).or_default();
        peer.checked = Some(now);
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
        self.state.locked().stale = true;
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
        state.stale = true;
        state.dirty = Some(Instant::now() - SETTLE);
        for peer in state.peers.values_mut() {
            (peer.retry, peer.stuck) = (None, None);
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
        let secrets = crate::sshx::secrets::export(&shared.ssh_secrets(), &store);
        // 密码、口令（私钥的内容另算在密钥里）
        let secrets = (secrets.iter())
            .filter(|(key, secret)| key.starts_with("h:") && secret.value.is_some())
            .count();
        let mut status = Status {
            me: me.to_string(),
            secrets: BTreeMap::from([(Class::Ssh.id().to_string(), secrets)]),
            ..Status::default()
        };
        for class in LISTED
            .into_iter()
            .filter(|class| store.replica.on(*class, me))
        {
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

/// 这台开着的各类的摘要。
fn digests_of(shared: &Shared) -> Digests {
    let store = shared.workspaces.kept();
    let classes = on(&store, shared.workspaces.machine());
    let mut digests = shared.replica.config.lock(shared).digests(&classes);
    for class in LISTED.into_iter().filter(|class| classes.contains(class)) {
        digests.insert(class.id().to_string(), listed_digest(shared, &store, class));
    }
    digests
}

/// 这台和 `to` 都开着的几类。
fn both(shared: &Shared, to: &str) -> BTreeSet<Class> {
    sync::both(
        &shared.workspaces.kept().replica,
        shared.workspaces.machine(),
        to,
    )
}

/// 这台开着的几类。
fn on(store: &Store, me: &str) -> BTreeSet<Class> {
    (Class::ALL.into_iter())
        .filter(|class| store.replica.on(*class, me))
        .collect()
}

/// 名单里能和这台同步的主机：启用的、不是这台自己。容器这类不经 ssh 的不算：多半是临时的环境，不把密钥、
/// 密码放进去。
fn peers_of<'a>(store: &'a Store, me: &str) -> Vec<&'a Server> {
    (store.servers.iter())
        .filter(|server| !server.disabled && server.reach.is_none())
        .filter(|server| server.machine.as_deref() != Some(me))
        .collect()
}

/// 和 `server` 有两台都开着的类；没有的只在连着时交换。
fn shares(store: &Store, me: &str, server: &Server) -> bool {
    let machine = server.machine.as_deref().unwrap_or_default();
    !sync::both(&store.replica, me, machine).is_empty()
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
        let peers: Vec<Server> = (peers_of(&store, &me).into_iter())
            .filter(|server| live.contains(&server.id) || shares(&store, &me, server))
            .cloned()
            .collect();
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
        for peer in state.peers.values() {
            if let Some(at) = peer.retry {
                wait = wait.min(at.saturating_duration_since(Instant::now()));
            }
        }
        let _ =
            (shared.replica.wake).wait_timeout_locked(state, wait.max(Duration::from_millis(50)));
    }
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
    let mut now = Member {
        name: shared.workspaces.called(),
        key,
        digests,
        login,
        user: facts.user,
        ssh: facts.ssh,
        addrs: facts.addrs,
        lets: let_in::lets(shared),
        projects: told_projects(shared),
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

/// 关着记忆的同步时不说有哪些项目。
fn told_projects(shared: &Shared) -> Vec<fr_core::project::Spot> {
    let me = shared.workspaces.machine();
    let on = shared.workspaces.get().replica.on(Class::Memory, me);
    match crate::projects::here().filter(|_| on) {
        Some(projects) => projects.told(),
        None => Vec::new(),
    }
}

/// 本机自己报的那份，现在的。
pub(crate) fn own_member(shared: &Shared) -> Result<Member> {
    touch_me(shared)?;
    let mut members = shared.workspaces.kept().replica.members;
    Ok(members
        .remove(shared.workspaces.machine())
        .unwrap_or_default())
}

/// 和名单里的 `server` 交换一次。
pub(crate) fn exchange(shared: &Arc<Shared>, server: &Server) -> Result<()> {
    let local = Local {
        store: shared.workspaces.get(),
        build: shared.build.clone(),
        exe: crate::exe()?,
    };
    let linked = shared.hosts.quiet_link(&server.id, &local);
    let (link, _hold) = linked.inspect_err(|err| let_in::refused(shared, err))?;
    seen(shared, server, &link.machine, &link.codes)?;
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

/// 连上了 `server`，它说自己是 `machine`：和记着的不一样就记下。刚加的、改过地址的，这时才知道是哪台、开着哪几类；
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
        Ok(got)
    };
    refresh(shared);
    let mut last = call(say(shared, &BTreeSet::new(), to, &BTreeSet::new())?)?;
    let classes = both(shared, to);
    let doubt = shared.replica.config.lock(shared).doubt(&classes);
    let mut whole = differ(shared, &last.digests, to);
    if shared.replica.state.locked().told.get(to) != Some(&doubt) {
        whole.extend(classes.iter().filter(|class| !LISTED.contains(class)));
    }
    if !whole.is_empty() || !last.need.is_empty() {
        last = call(say(shared, &whole, to, &last.need)?)?;
        (shared.replica.state.locked().told).insert(to.to_string(), doubt);
    }
    agreed(shared, &last)
}

/// `got` 给的名单里除了它自己没有别的主机：它一直只被别人连。
fn bare(got: &Exchange) -> bool {
    let own = |one: &Server| one.machine.as_deref() == Some(&got.from);
    (got.hosts.as_ref()).is_some_and(|list| list.servers.iter().all(own))
}

/// 只把名单和登录权告诉 `to`（机器标识），不管它回什么：刚移除了它，它听了自己清名单。
pub(crate) fn bid(
    shared: &Shared,
    to: &str,
    call: impl Fn(&Exchange) -> Result<Exchange>,
) -> Result<()> {
    match call(&say(shared, &BTreeSet::new(), to, &BTreeSet::new())?) {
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
    agreed(shared, &ask)?;
    // 不一样就回整份（它推过来合并了还不一样：它缺本机的）
    let whole = differ(shared, &ask.digests, &ask.from);
    say(shared, &whole, &ask.from, &ask.need)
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

/// 和 `to` 的（`theirs`）不一样的几类；没有两台都开着、没读出来的不算。
fn differ(shared: &Shared, theirs: &Digests, to: &str) -> BTreeSet<Class> {
    let both = both(shared, to);
    (digests_of(shared).into_iter())
        .filter(|(class, digest)| theirs.get(class).is_some_and(|their| their != digest))
        .filter_map(|(class, _)| Class::find(&class))
        .filter(|class| both.contains(class))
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

/// 要对 `to`（机器标识）说的：两台都开着的几类的摘要，`whole` 几类的整份，它缺的密码 `need`。
fn say(
    shared: &Shared,
    whole: &BTreeSet<Class>,
    to: &str,
    need: &BTreeSet<String>,
) -> Result<Exchange> {
    let me = shared.workspaces.machine().to_string();
    // 名单里总有自己：对方据此知道还有别的主机（丢了的由它补，不当成用户删的）
    touch_me(shared)?;
    let part = mine(shared)?;
    let store = shared.workspaces.kept();
    let both = sync::both(&store.replica, &me, to);
    let whole: BTreeSet<Class> = whole.intersection(&both).copied().collect();
    let mut config = shared.replica.config.lock(shared);
    let mut digests = config.digests(&both);
    let listed = LISTED.map(|class| part.clone().only(class));
    for (class, part) in LISTED.iter().zip(&listed) {
        if both.contains(class) {
            digests.insert(class.id().to_string(), replica::digest(part));
        }
    }
    let [hosts, ssh] = listed;
    Ok(Exchange {
        run: twin::run().to_string(),
        now: now_ms(),
        key: config.public(shared),
        roll: store.replica.roll_for(&me, to),
        digests,
        hosts: whole.contains(&Class::Hosts).then_some(hosts),
        ssh: whole.contains(&Class::Ssh).then_some(ssh),
        config: config.part(&whole, &both, need),
        need: config.need(&both),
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
    let from = Teller {
        machine: &got.from,
        login: server.is_none() && !shared.replica.config.lock(shared).refuses(&got.from),
    };
    // 各台自己报的，签名对不上的不听（开关谁都能拨，照听）
    let mut roll = got.roll.clone();
    for (machine, member) in &mut roll.members {
        if !keys::verify(&member.key, &member.text(machine), &member.sig) {
            member.at = 0;
        }
    }
    let was = shared.workspaces.kept();
    let gist = was.replica.gist();
    let (store, _) = shared.workspaces.change(|store| {
        let changed = store.replica.merge_roll(&roll, &me, from, now);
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
    let both = sync::both(&store.replica, &me, &got.from);
    for (class, theirs) in LISTED.into_iter().zip([&got.hosts, &got.ssh]) {
        if let Some(theirs) = theirs
            && both.contains(&class)
        {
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
    let got = config::Got {
        from: &got.from,
        key: &got.key,
        server,
        part: got.config.as_ref(),
    };
    settle(shared, Some(&got));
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
    let folded: Vec<(String, String)> = (outcome.folded.iter())
        .filter(|(kind, ..)| kind == replica::SERVER)
        .map(|(_, from, to)| (from.clone(), to.clone()))
        .collect();
    shared.follow_merged(&before, &store, &folded);
    Ok(())
}

// ---------- 人来定的 ----------

/// `sync.adopt` 回的。
#[derive(Debug, Default, serde::Serialize)]
pub struct Adopted {
    /// 插件拿来了，等人确认启用（启用以后连设置一起采用）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirm: Option<String>,
}

/// 采用等着的一条。插件的代码先拿来放好，照常确认启用；拿的时候要联网。
pub fn adopt(shared: &Shared, pick: &Pick) -> Result<Adopted> {
    let doubt = (shared.replica.config.lock(shared)).doubt_of(shared, &pick.key, &pick.seen)?;
    if doubt.groups.contains(&ledger::CODE)
        && !homes::ships(shared, &pick.key)
        && let Some(offered) = &doubt.offered
    {
        let secrets = (shared.replica.config.lock(shared)).secrets_of(offered);
        let name = homes::fetch(shared, &pick.key, offered, &secrets)?;
        (shared.replica.config.lock(shared)).adopting(&pick.key, &pick.seen);
        return Ok(Adopted {
            confirm: Some(name),
        });
    }
    decide(shared, |ledger, hand, trusts| {
        ledger.adopt(&pick.key, &pick.seen, hand, trusts)
    })?;
    Ok(Adopted::default())
}

/// 不采用，各台改回这台在用的。
pub fn restore(shared: &Shared, pick: &Pick) -> Result<()> {
    decide(shared, |ledger, hand, trusts| {
        ledger.restore(&pick.key, &pick.seen, hand, trusts)
    })
}

/// 这台不参与这一条。
pub fn leave(shared: &Shared, pick: &Pick) -> Result<()> {
    decide(shared, |ledger, _, _| ledger.leave(&pick.key))
}

/// 这台重新参与这一条（[`Pick::mine`]：各台换成这台的）。
pub fn join(shared: &Shared, pick: &Pick) -> Result<()> {
    decide(shared, |ledger, hand, _| {
        ledger.join(&pick.key, pick.mine, hand)
    })
}

/// 没换上的马上再换一次。
pub fn retry(shared: &Shared, pick: &Pick) {
    shared.replica.config.lock(shared).retry(&pick.key);
    homes::retry(shared, &pick.key);
    refresh(shared);
}

/// 不用了的主机，从同步里去掉：等于移除它（见 [`let_in::expel`]），要重新添加才又参与。
pub fn forget(shared: &Shared, ask: &Forget) -> Result<()> {
    let store = shared.workspaces.kept();
    let mut servers = store.servers.iter();
    let listed = servers.any(|server| server.machine.as_deref() == Some(&ask.machine));
    let why = match ask.machine == shared.workspaces.machine() {
        true => Some(tr("不能移除本机")),
        false => listed.then(|| tr("该主机仍在主机列表中。请先从列表中移除")),
    };
    if let Some(why) = why {
        return Err(ApiError::new(ErrorCode::BadRequest, why).into());
    }
    let_in::expel(shared, std::slice::from_ref(&ask.machine))?;
    refresh(shared);
    Ok(())
}

/// 以后直接采用一台主机的更改，或者不再直接采用。
pub fn trust(shared: &Shared, ask: &Trust) -> Result<()> {
    let store = shared.workspaces.kept();
    let member = store.replica.members.get(&ask.machine);
    let known = member.map(|member| member.key.as_str()).unwrap_or_default();
    (shared.replica.config.lock(shared)).trust(&ask.machine, ask.on, known, &ask.code)?;
    refresh(shared);
    Ok(())
}

/// 用户在别的主机的窗口里亲手改了一条：传来以后直接采用。
pub fn vouch(shared: &Shared, one: Vouch) {
    shared.replica.config.lock(shared).vouch(one);
    refresh(shared);
}

fn decide(
    shared: &Shared,
    run: impl FnOnce(&mut ledger::Ledger, &ledger::Hand, ledger::Trusts) -> bool,
) -> Result<()> {
    (shared.replica.config.lock(shared)).decide(shared, run)?;
    refresh(shared);
    Ok(())
}

#[cfg(test)]
#[path = "replica_tests.rs"]
mod tests;
