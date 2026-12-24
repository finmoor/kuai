//! SSH 页的数据自动同步：和名单里的主机交换（怎么合并见 [`fr_core::replica`]）。
//!
//! - **谁连谁**：这台对名单里的主机（[`Store::servers`]，启用的、没关同步的）发起。名单为空的主机只等
//!   别人来。收到的有新东西，再转给自己名单里的，所以改动经在线的主机转达，不必两台同时在线。
//! - **什么时候**：
//!   - 本机改了：等 2 秒，合成一次；
//!   - 常驻进程启动 10 秒后；
//!   - 已经连着的链路，每 30 秒比一次摘要；
//!   - 失败的，隔 1、5、30 分钟再试；要人处理的（登录被拒绝）隔 6 小时，本机改了别的不去试。
//! - **不许问人**：要密码、要确认主机密钥而没存着的连不上，记下原因，等前端连过、记住了再说。
//! - **交换**（`ssh.sync`）：先发摘要，对方的不一样就回整份；合并以后还和对方不一样，再把整份发过去。

use crate::sync::{CondvarExt as _, LockExt as _};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use fr_core::i18n::tr;
use fr_core::protocol::{DialFailure, SyncAsk, SyncPeer, SyncReply, SyncStatus, method as m};
use fr_core::replica::{self, Member, Shared as Part};
use fr_core::store::{Server, Store, now_ms};

use crate::conn::Shared;
use crate::dial::Local;

/// 本机改了以后等这么久再交换：一串改动合成一次
const SETTLE: Duration = Duration::from_secs(2);
/// 常驻进程启动后等这么久先交换一次
const START: Duration = Duration::from_secs(10);
/// 连着的链路隔这么久比一次摘要
const LIVE_CHECK: Duration = Duration::from_secs(30);
/// 失败以后隔多久再试（次数越多隔得越久）
const RETRY: [Duration; 3] = [
    Duration::from_secs(60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(30 * 60),
];
/// 登录被拒绝、主机密钥要确认的：没人来答，再试也一样，次数多了还会被它当成在猜密码封掉
const STUCK: Duration = Duration::from_secs(6 * 60 * 60);

/// 同步的状态，放在 [`Shared`] 里；干活的线程见 [`start`]。
#[derive(Default)]
pub struct Replicator {
    state: Mutex<State>,
    wake: Condvar,
}

#[derive(Default)]
struct State {
    /// 本机改过、还没和各台交换；值是最近一次改动的时刻
    dirty: Option<Instant>,
    /// 名单里各台，按 id
    peers: HashMap<String, Peer>,
    /// 上次算的摘要：改动不是同步的那几项（仓库、工作区）不用交换
    digest: String,
}

#[derive(Default, Clone)]
struct Peer {
    ok_at: Option<u64>,
    error: Option<String>,
    failures: usize,
    /// 失败以后下一次试的时刻
    retry: Option<Instant>,
    /// 上次的失败要人来处理，那时这台主机是这样设的：到了时刻、连上了、改了设置才再试，不因为本机
    /// 别的改了就去试
    stuck: Option<Server>,
    /// 上次比摘要的时刻
    checked: Option<Instant>,
}

impl State {
    /// 这一轮要交换的：本机改过（等够了）的全部、到了重试时刻的、连着而该比摘要的。
    fn due(&mut self, peers: &[Server], live: &[String], now: Instant) -> Vec<Server> {
        let all = self.dirty.is_some_and(|at| now >= at + SETTLE);
        if all {
            self.dirty = None;
        }
        self.peers
            .retain(|id, _| peers.iter().any(|server| server.id == *id));
        (peers.iter())
            .filter(|server| {
                let peer = self.peers.entry(server.id.clone()).or_default();
                let up = live.contains(&server.id);
                let retry = peer.retry.is_some_and(|at| now >= at);
                let check = up && peer.checked.is_none_or(|at| now >= at + LIVE_CHECK);
                let all = all && (up || peer.stuck.is_none());
                let edited = peer.stuck.as_ref().is_some_and(|then| then != *server);
                // 设了「不自动连接」的：连着才交换，不为同步去拨
                (all || retry || check || edited) && (up || !server.manual_connect)
            })
            .cloned()
            .collect()
    }

    /// 和 `server` 交换过一次。
    fn tried(&mut self, server: &Server, result: Result<()>, now: Instant) {
        let peer = self.peers.entry(server.id.clone()).or_default();
        peer.checked = Some(now);
        match result {
            Ok(()) => {
                peer.ok_at = Some(now_ms());
                peer.error = None;
                peer.failures = 0;
                (peer.retry, peer.stuck) = (None, None);
            }
            Err(err) => {
                peer.stuck = DialFailure::of(&err)
                    .is_some_and(|failure| failure.needs_user())
                    .then(|| server.clone());
                let wait = match peer.stuck {
                    Some(_) => STUCK,
                    None => RETRY[peer.failures.min(RETRY.len() - 1)],
                };
                peer.failures += 1;
                peer.retry = Some(now + wait);
                peer.error = Some(format!("{err:#}"));
            }
        }
    }
}

impl Replicator {
    /// 本机改过（存了盘）：同步的那几项变了才排一次交换。
    pub fn changed(&self, shared: &Shared) {
        let store = shared.workspaces.get();
        // 列表里没有了的密钥（这台删的、别的主机删的），文件也删掉
        crate::sshx::vault::prune(&shared.ssh_keys(), &store);
        let digest = digest_of(shared, &store);
        let mut state = self.state.locked();
        if state.digest != digest {
            state.digest = digest;
            state.dirty = Some(Instant::now());
            self.wake.notify_all();
        }
    }

    /// 马上和各台交换一次（存、删了密码，前端点了「立即同步」）。
    pub fn poke(&self) {
        let mut state = self.state.locked();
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

    /// 各台同步得怎么样。
    pub fn status(&self, shared: &Shared) -> SyncStatus {
        let store = shared.workspaces.get();
        let state = self.state.locked();
        let peers = (peers_of(&store, shared.workspaces.machine()).into_iter())
            .map(|server| {
                let peer = state.peers.get(&server.id).cloned().unwrap_or_default();
                SyncPeer {
                    server: server.id.clone(),
                    machine: server.machine.clone().unwrap_or_default(),
                    ok_at: peer.ok_at,
                    error: peer.error,
                }
            })
            .collect();
        let secrets = crate::sshx::secrets::export(&shared.ssh_secrets(), &store);
        // 密码、口令（私钥的内容另算在密钥里）
        let secrets = (secrets.iter())
            .filter(|(key, secret)| key.starts_with("h:") && secret.value.is_some())
            .count();
        SyncStatus {
            me: shared.workspaces.machine().to_string(),
            digest: digest_of(shared, &store),
            secrets,
            peers,
        }
    }
}

/// 摘要：同步的那几项加密码。
fn digest_of(shared: &Shared, store: &Store) -> String {
    let mut part = parts_of(store);
    part.secrets = crate::sshx::secrets::export(&shared.ssh_secrets(), store);
    replica::digest(&part)
}

/// 不补时间戳、只读出来的一份（算摘要用；交换前要补，见 [`mine`]）。
fn parts_of(store: &Store) -> Part {
    Part {
        hosts: store.hosts.clone(),
        groups: store.groups.clone(),
        snippets: store.snippets.clone(),
        forwards: store.forwards.clone(),
        keys: store.keys.clone(),
        recent: store.recent.clone(),
        routes: store.routes.clone(),
        meta: store.replica.meta.clone(),
        gone: store.replica.gone.clone(),
        merged: store.replica.merged.clone(),
        members: store.replica.members.clone(),
        secrets: BTreeMap::new(),
    }
}

/// 和这台交换的名单里的主机：启用的、不是这台自己、它和这台都没关同步。容器这类不经 ssh 的不算：
/// 多半是临时的环境，不把密钥、密码放进去。
fn peers_of<'a>(store: &'a Store, me: &str) -> Vec<&'a Server> {
    if store
        .replica
        .members
        .get(me)
        .is_some_and(|member| member.off)
    {
        return Vec::new();
    }
    let off = |server: &Server| {
        (server.machine.as_deref())
            .and_then(|machine| store.replica.members.get(machine))
            .is_some_and(|member| member.off)
    };
    (store.servers.iter())
        .filter(|server| !server.disabled && server.reach.is_none())
        .filter(|server| server.machine.as_deref() != Some(me) && !off(server))
        .collect()
}

/// 起干活的线程（常驻进程启动时）。
pub fn start(shared: &Arc<Shared>) {
    // 升级上来的主机、分组填的是私钥文件：导入成密钥
    let ops = crate::sshx::vault::migrate(&shared.ssh_keys(), &shared.workspaces.get());
    if !ops.is_empty()
        && let Err(err) = shared.workspaces.apply(&ops)
    {
        crate::daemon::log(&format!("导入主机用的私钥失败：{err:#}"));
    }
    let weak = Arc::downgrade(shared);
    let hook = weak.clone();
    shared.workspaces.on_change(Arc::new(move || {
        if let Some(shared) = hook.upgrade() {
            shared.replica.changed(&shared);
        }
    }));
    {
        let mut state = shared.replica.state.locked();
        state.digest = digest_of(shared, &shared.workspaces.get());
        state.dirty = Some(Instant::now() + START - SETTLE);
    }
    std::thread::spawn(move || run(weak));
}

fn run(weak: Weak<Shared>) {
    loop {
        let Some(shared) = weak.upgrade() else {
            return;
        };
        let store = shared.workspaces.get();
        let me = shared.workspaces.machine().to_string();
        let peers: Vec<Server> = peers_of(&store, &me).into_iter().cloned().collect();
        let live = shared.hosts.live();
        let due = (shared.replica.state.locked()).due(&peers, &live, Instant::now());
        for server in &due {
            let result = exchange(&shared, server);
            (shared.replica.state.locked()).tried(server, result, Instant::now());
        }
        if let Err(err) = touch_me(&shared) {
            crate::daemon::log(&format!("同步：更新本机状态失败：{err:#}"));
        }
        // 等到下一件事：改动等够了、最早的重试、下一次比摘要；最多等 15 秒再看名单
        let state = shared.replica.state.locked();
        let mut wait = Duration::from_secs(15);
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

/// 更新本机在「参与的主机」里的那项（名称、摘要）：别的主机据此看出和它同步了没有。
fn touch_me(shared: &Shared) -> Result<()> {
    let me = shared.workspaces.machine().to_string();
    let name = fr_core::pair::computer_name();
    let digest = digest_of(shared, &shared.workspaces.get());
    shared.workspaces.change(|store| {
        let changed = replica::touch_member(store, &me, &name, &digest, now_ms());
        Ok((changed, ()))
    })?;
    Ok(())
}

/// 和名单里的 `server` 交换一次。
pub(crate) fn exchange(shared: &Arc<Shared>, server: &Server) -> Result<()> {
    let local = Local {
        store: shared.workspaces.get(),
        build: shared.build.clone(),
        exe: crate::exe()?,
    };
    let (link, _hold) = shared.hosts.quiet_link(&server.id, &local)?;
    exchange_with(shared, |ask| call(&link, ask))
}

/// 交换一次；`call` 把一次 `ssh.sync` 发给对方、等回答。
fn exchange_with(shared: &Shared, call: impl Fn(&SyncAsk) -> Result<SyncReply>) -> Result<()> {
    let me = shared.workspaces.machine().to_string();
    let part = mine(shared)?;
    let digest = replica::digest(&part);
    let ask = SyncAsk {
        from: me.clone(),
        digest: digest.clone(),
        members: part.members.clone(),
        state: None,
    };
    let reply = call(&ask)?;
    if reply.digest == digest {
        absorb(shared, members_only(reply.members))?;
        return Ok(());
    }
    if let Some(theirs) = reply.state {
        absorb(shared, theirs)?;
    } else {
        absorb(shared, members_only(reply.members))?;
    }
    let part = mine(shared)?;
    let digest = replica::digest(&part);
    if digest != reply.digest {
        let ask = SyncAsk {
            from: me,
            digest,
            members: part.members.clone(),
            state: Some(part),
        };
        let reply = call(&ask)?;
        absorb(
            shared,
            reply.state.unwrap_or_else(|| members_only(reply.members)),
        )?;
    }
    Ok(())
}

fn call(link: &crate::dial::link::Link, ask: &SyncAsk) -> Result<SyncReply> {
    let value = link
        .call(m::SSH_SYNC, serde_json::to_value(ask)?)
        .map_err(|err| {
            // 对方的常驻进程还没有这个方法
            match err.to_string().contains(m::SSH_SYNC) {
                true => anyhow!("{}", tr("对方的常驻进程版本过旧")),
                false => err,
            }
        })?;
    Ok(serde_json::from_value(value)?)
}

fn members_only(members: BTreeMap<String, Member>) -> Part {
    Part {
        members,
        ..Default::default()
    }
}

/// 把别的主机给的一份合并进来（记录、密码），做合并带来的后续（同 `state.apply`）。返回本机变没变。
fn absorb(shared: &Shared, mut theirs: Part) -> Result<bool> {
    let me = shared.workspaces.machine().to_string();
    let before = shared.workspaces.get();
    let (store, outcome) = shared.workspaces.change(|store| {
        let outcome = replica::merge(store, &mut theirs, &me, now_ms());
        Ok((true, outcome))
    })?;
    if !outcome.folded.is_empty() {
        crate::daemon::log(&format!("同步：合并重复 {} 项", outcome.folded.len()));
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
    let secrets = crate::sshx::secrets::import(
        &shared.ssh_secrets(),
        &store,
        &theirs.secrets,
        &outcome.renamed,
        &store.replica.merged,
    )?;
    shared.ssh_store_changed(&before, &store);
    if secrets {
        shared.replica.changed(shared);
    }
    Ok(outcome.changed || secrets)
}

/// `ssh.sync`：别的主机来交换。
pub fn answer(shared: &Shared, ask: SyncAsk) -> Result<SyncReply> {
    let theirs = ask.state.unwrap_or_else(|| members_only(ask.members));
    absorb(shared, theirs)?;
    let part = mine(shared)?;
    let digest = replica::digest(&part);
    // 不一样就回整份（它推过来合并了还不一样：它缺本机的）
    let state = (digest != ask.digest).then(|| part.clone());
    Ok(SyncReply {
        digest,
        members: part.members,
        state,
    })
}

#[cfg(test)]
#[path = "replica_tests.rs"]
mod tests;
