//! 连远程页的主机时找路：先直连，不通再经名单里的别的主机（它的 kuaid 替它开 TCP，字节经链路回来）。
//!
//! ssh 连第一台（第一台跳板机，没有跳板机是目标主机）时不自己开 TCP，`ProxyCommand` 是
//! `kuaid --ssh-via <主机> %h %p`（[`proxy_command`]）。它连本机的常驻进程问走哪几条（`ssh.route`，
//! [`begin`]），依次试：
//!
//! - 直连：它自己连，连上了就由它在 ssh 和 TCP 之间搬字节，不经常驻进程（常驻进程升级、重启时终端
//!   不断）。结果报给常驻进程（`ssh.route.report`）。
//! - 经别的主机：请常驻进程开 `net.open`，常驻进程再请那台的 kuaid 开 TCP，字节经链路来回（同转接）。
//!
//! 顺序（[`plan`]）：固定了的只试那一条；自动的先直连 3 秒，再经上次连通的、连着的、别的主机。每条
//! 的结果记进 [`Store::routes`]（各台同步），会话的连接图跟着变（[`super::Link::set_route`]）。
//! `~/.ssh/config` 里给第一台配了 ProxyJump、ProxyCommand 的照它的，不找路（[`routable`]）。

use crate::sync::LockExt as _;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use fr_core::i18n::tr;
use fr_core::protocol::{
    Leg, NetOpen, PathTry, RouteAsk, RoutePlan, RouteReport, RouteStep, method as m,
};
use fr_core::store::{DIRECT, Op, RouteTry, Store};
use fr_core::{ssh, tf};
use serde_json::json;

use super::Link;
use crate::conn::Shared;

/// `kuaid --ssh-via <主机> <地址> <端口>`
pub const VIA_FLAG: &str = "--ssh-via";
/// `kuaid --ssh-through <经的主机> <地址> <端口>`
pub const THROUGH_FLAG: &str = "--ssh-through";
/// 自动找路时直连等多久（毫秒）
const DIRECT_WAIT: u64 = 3_000;
/// 经别的主机时它连第一台等多久
const VIA_WAIT: u64 = 5_000;
/// 固定了路径时等多久
const PINNED_WAIT: u64 = 10_000;
/// 连经的那台最多等多久
pub const LINK_WAIT: Duration = Duration::from_secs(15);
/// 找路的记录留多久（会话靠它报进度）
const RUN_KEEP: Duration = Duration::from_secs(600);

/// 第一台由 kuaid 找路的 `ProxyCommand`：`host` 是远程页的主机（看它固定的路径、记着的结果）。它的编号
/// 不合规矩的没有：ssh 把这一句交给 shell。
pub fn proxy_command(helper: &Path, host: &str) -> Option<String> {
    // % 在 ProxyCommand 里是占位符的开头，路径里的要写两遍
    let helper = helper.to_string_lossy().replace('%', "%%");
    fr_core::replica::id_ok(host).then(|| format!("\"{helper}\" {VIA_FLAG} {host} %h %p"))
}

/// 经名单里的 `server` 连的 `ProxyCommand`（名单里的主机，路已经找好了，见 [`crate::dial::pick`]）。
pub fn through_command(helper: &Path, server: &str) -> Option<String> {
    let helper = helper.to_string_lossy().replace('%', "%%");
    (fr_core::replica::id_ok(server)).then(|| format!("\"{helper}\" {THROUGH_FLAG} {server} %h %p"))
}

/// 第一台能不能由 kuaid 找路：`~/.ssh/config` 里给它配了 ProxyJump、ProxyCommand 的照它的。
pub fn routable(destination: &str) -> bool {
    let mut cmd = Command::new(ssh::program());
    cmd.args(["-G", "--", destination])
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    ssh::no_window(&mut cmd);
    let Ok(out) = cmd.output() else {
        return true;
    };
    !proxied(&String::from_utf8_lossy(&out.stdout))
}

/// `ssh -G` 的输出里配了 ProxyJump、ProxyCommand。
pub(super) fn proxied(config: &str) -> bool {
    config.lines().any(|line| {
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        matches!(key, "proxycommand" | "proxyjump") && value.trim() != "none"
    })
}

/// 能经的一台：名单里的。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    pub server: String,
    /// 机器标识（没连过的是名单里的 id）：固定路径、记结果按它
    pub machine: String,
    pub name: String,
}

/// 要试的一条路径：`via` 是经的那台，直连是 None。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    pub via: Option<Peer>,
    pub wait: u64,
}

impl Planned {
    /// 记结果用的键：[`DIRECT`] 或机器标识。
    fn key(&self) -> &str {
        self.via.as_ref().map_or(DIRECT, |peer| &peer.machine)
    }
}

/// 从机器 `me` 连远程页的主机 `host` 依次试哪几条。`live`：到名单里这台（id）的链路连着。
pub fn plan(
    store: &Store,
    host: &str,
    me: &str,
    live: &dyn Fn(&str) -> bool,
) -> Result<Vec<Planned>> {
    let target = (store.resolved(host)).with_context(|| tf!("未找到主机 {id}", id = host))?;
    // 手动连接的只在连着时经它（同同步）；容器这类不经 ssh 的也是：多半就在这台上，不为它开起来
    let peers: Vec<Peer> = (store.every_server())
        .filter(|server| !server.disabled && server.machine.as_deref() != Some(me))
        .filter(|server| (!server.manual_connect && server.reach.is_none()) || live(&server.id))
        .map(|server| Peer {
            server: server.id.clone(),
            machine: server.machine.clone().unwrap_or_else(|| server.id.clone()),
            name: server.name.clone(),
        })
        .collect();
    let direct = |wait| Planned { via: None, wait };
    match target.route.as_deref() {
        None => {}
        Some(pin) if pin == DIRECT || pin == me => return Ok(vec![direct(PINNED_WAIT)]),
        Some(pin) => {
            let Some(peer) = peers.iter().find(|peer| peer.machine == pin) else {
                // 在名单里、眼下用不了的写明是哪台、为什么
                let found = (store.every_server())
                    .find(|server| server.machine.as_deref().unwrap_or(&server.id) == pin);
                bail!(match found {
                    None => tr("固定的路径经过的主机不在名单里").to_string(),
                    Some(server) if server.disabled =>
                        tf!("固定的路径经过的主机「{name}」已停用", name = server.name),
                    Some(server) => tf!("固定的路径经过的主机「{name}」未连接", name = server.name),
                });
            };
            return Ok(vec![Planned {
                via: Some(peer.clone()),
                wait: PINNED_WAIT,
            }]);
        }
    }
    // 上次经的那台连着的先试，再是连着的；上次经的那台没连着的排在没连着的前面
    let last = store.last_route(host, me);
    let rank = |peer: &Peer| {
        let up = live(&peer.server);
        let was = last == Some(peer.machine.as_str());
        match (up, was) {
            (true, true) => 0,
            (true, false) => 1,
            (false, true) => 2,
            (false, false) => 3,
        }
    };
    let mut order = peers;
    order.sort_by_key(rank);
    let mut steps = vec![direct(DIRECT_WAIT)];
    steps.extend(order.into_iter().map(|peer| Planned {
        via: Some(peer),
        wait: VIA_WAIT,
    }));
    Ok(steps)
}

/// 一次找路。
struct Run {
    host: String,
    origin: String,
    steps: Vec<Planned>,
    /// 这一条从什么时候开始试
    started: Instant,
    /// 正在试第几条
    at: usize,
    /// 开着的终端会话（报进度）；不带终端的连接没有
    link: Weak<Link>,
    begun: Instant,
}

static RUNS: LazyLock<Mutex<HashMap<u64, Run>>> = LazyLock::new(Mutex::default);
static NEXT_RUN: AtomicU64 = AtomicU64::new(1);
/// 开着的终端会话，按 askpass 标记
type Watched = Vec<(String, Weak<Link>)>;
static WATCHED: LazyLock<Mutex<Watched>> = LazyLock::new(Mutex::default);

/// 终端会话起来了：它的第一台由 kuaid 找路时，进度报到它上面。
pub fn watch(link: &Arc<Link>) {
    let mut watched = WATCHED.locked();
    watched.retain(|(_, link)| link.strong_count() > 0);
    for tag in link.tags() {
        watched.push((tag.clone(), Arc::downgrade(link)));
    }
}

fn link_of(tag: &str) -> Option<Arc<Link>> {
    let watched = WATCHED.locked();
    (watched.iter())
        .find(|(known, _)| !tag.is_empty() && known == tag)
        .and_then(|(_, link)| link.upgrade())
}

/// 连接图的一行，还没试的样子。
fn blank(step: &Planned) -> PathTry {
    PathTry {
        via: step
            .via
            .as_ref()
            .map(|peer| peer.machine.clone())
            .unwrap_or_default(),
        name: step
            .via
            .as_ref()
            .map(|peer| peer.name.clone())
            .unwrap_or_default(),
        ..PathTry::default()
    }
}

/// 开始试第 `at` 条：它那一行的第一段标成正在连。
fn start_row(row: &mut PathTry) {
    match row.via.is_empty() {
        true => row.tcp = Leg::Run,
        false => row.hop = Leg::Run,
    }
}

/// `ssh.route`：排好要试的路径，记下这次找路。
pub fn begin(shared: &Shared, ask: &RouteAsk) -> Result<RoutePlan> {
    let store = shared.workspaces.get();
    let me = shared.workspaces.machine().to_string();
    let live = shared.hosts.live();
    let steps = plan(&store, &ask.host, &me, &|server| {
        live.iter().any(|key| key == server)
    })?;
    let link = link_of(&ask.tag);
    if let Some(link) = &link {
        link.set_route(|route| {
            *route = steps.iter().map(blank).collect();
            if let Some(first) = route.first_mut() {
                start_row(first);
            }
        });
    }
    let run = NEXT_RUN.fetch_add(1, Ordering::Relaxed);
    let plan = RoutePlan {
        run,
        steps: (steps.iter())
            .map(|step| RouteStep {
                via: step
                    .via
                    .as_ref()
                    .map(|peer| peer.server.clone())
                    .unwrap_or_default(),
                name: step
                    .via
                    .as_ref()
                    .map(|peer| peer.name.clone())
                    .unwrap_or_default(),
                wait: step.wait,
            })
            .collect(),
    };
    let mut runs = RUNS.locked();
    runs.retain(|_, run| run.begun.elapsed() < RUN_KEEP);
    runs.insert(
        run,
        Run {
            host: ask.host.clone(),
            origin: me,
            steps,
            started: Instant::now(),
            at: 0,
            link: link.as_ref().map_or_else(Weak::new, Arc::downgrade),
            begun: Instant::now(),
        },
    );
    Ok(plan)
}

/// 一条路径的进展。
pub enum Progress {
    /// 到经的那台连上了、没连上（原因）
    Hop(std::result::Result<(), String>),
    /// 到第一台连上了、没连上（原因）
    Tcp(std::result::Result<(), String>),
}

/// 第 `step` 条有了进展：改连接图；这一条有了结果就记下，没连通的接着试下一条。
pub fn progress(shared: &Shared, run: u64, step: usize, said: Progress) {
    let (tried, link, key) = {
        let mut runs = RUNS.locked();
        let Some(record) = runs.get_mut(&run) else {
            return;
        };
        let Some(planned) = record.steps.get(step) else {
            return;
        };
        if step != record.at {
            record.at = step;
            record.started = Instant::now();
        }
        let took = record.started.elapsed().as_millis() as u64;
        let (leg, done) = match &said {
            Progress::Hop(Ok(())) => (("hop", Leg::Ok, String::new()), None),
            Progress::Hop(Err(err)) => (("hop", Leg::Bad, err.clone()), Some((false, err.clone()))),
            Progress::Tcp(Ok(())) => (("tcp", Leg::Ok, String::new()), Some((true, String::new()))),
            Progress::Tcp(Err(err)) => (("tcp", Leg::Bad, err.clone()), Some((false, err.clone()))),
        };
        let link = record.link.upgrade();
        if let Some(link) = &link {
            let next = step + 1;
            link.set_route(|route| {
                let Some(row) = route.get_mut(step) else {
                    return;
                };
                match leg {
                    ("hop", state, said) => {
                        row.hop = state;
                        if state == Leg::Ok {
                            row.tcp = Leg::Run;
                        }
                        row.said = said;
                    }
                    (_, state, said) => {
                        row.tcp = state;
                        row.said = said;
                    }
                }
                match &done {
                    Some((true, _)) => row.took = took,
                    Some((false, _)) => {
                        if let Some(next) = route.get_mut(next) {
                            start_row(next);
                        }
                    }
                    None => {}
                }
            });
        }
        if done.as_ref().is_some_and(|(ok, _)| !ok) {
            record.at = step + 1;
            record.started = Instant::now();
        }
        let tried = done.map(|(ok, said)| {
            let (host, origin) = (record.host.clone(), record.origin.clone());
            (
                host,
                origin,
                RouteTry {
                    at: fr_core::store::now_ms(),
                    ok,
                    took: if ok { took } else { 0 },
                    said,
                },
            )
        });
        (tried, link, planned.key().to_string())
    };
    drop(link);
    if let Some((host, origin, tried)) = tried {
        let op = Op::RouteTried {
            host,
            origin,
            via: key,
            tried,
        };
        if let Err(err) = shared.workspaces.apply(&[op]) {
            crate::daemon::log(&format!("Could not save route selection: {err:#}"));
        }
    }
}

/// 这次找路第 `step` 条经的那台（名称）：连上以后链路断了，报到会话上。
pub fn lost(run: u64, step: usize) {
    let runs = RUNS.locked();
    let Some(record) = runs.get(&run) else {
        return;
    };
    let (Some(link), Some(peer)) = (
        record.link.upgrade(),
        record.steps.get(step).and_then(|step| step.via.as_ref()),
    ) else {
        return;
    };
    link.set_lost(&peer.name);
}

/// `ssh.route.report`：`kuaid --ssh-via` 直连的结果。
pub fn report(shared: &Shared, report: &RouteReport) {
    let said = match report.ok {
        true => Ok(()),
        false => Err(report.said.clone()),
    };
    progress(shared, report.run, report.step, Progress::Tcp(said));
}

/// 连 `host:port`，最多等 `wait` 毫秒（解析出几个地址的挨个试）。
pub fn connect(host: &str, port: u16, wait: u64) -> Result<TcpStream> {
    connect_to(host, port, wait, false)
}

/// 同 [`connect`]。`ssh`：对面是 ssh 服务，连上了还要等它开口（见 [`speaks`]）。
fn connect_to(host: &str, port: u16, wait: u64, ssh: bool) -> Result<TcpStream> {
    let mut addrs: Vec<_> = (host, port)
        .to_socket_addrs()
        .with_context(|| tf!("无法解析 {host}", host))?
        .collect();
    if host.eq_ignore_ascii_case("localhost") {
        // Windows 上连本机没人听的端口要两秒才说被拒绝，多半的服务只听 127.0.0.1：先试它
        addrs.sort_by_key(std::net::SocketAddr::is_ipv6);
    }
    if addrs.is_empty() {
        bail!(tf!("无法解析 {host}", host));
    }
    // 解析花的时间不算在里面
    first_of(addrs, Duration::from_millis(wait.max(1)), ssh).map_err(|err| match said_of(&err) {
        Some(said) => anyhow!(said),
        None => anyhow!(tf!("超时（{n} 秒）", n = wait.div_ceil(1000))),
    })
}

/// 隔这么久还没通，就接着试下一个地址
const STAGGER: Duration = Duration::from_millis(250);

/// 连上的那一头要先开口（sshd 一连上就写版本），最多等 `wait`。本机开着代理软件的虚拟网卡时，连哪个地址都
/// 马上「连上」，其实到不了：只看连没连上，就不会再试后面的地址、改经别的主机。
fn speaks(stream: TcpStream, wait: Duration) -> std::io::Result<TcpStream> {
    use std::io::ErrorKind as K;
    stream.set_read_timeout(Some(wait))?;
    match stream.peek(&mut [0]) {
        Ok(0) => return Err(K::ConnectionReset.into()),
        Ok(_) => {}
        Err(err) if matches!(err.kind(), K::TimedOut | K::WouldBlock) => {
            return Err(std::io::Error::other(tr("已连接，但 SSH 服务未响应")));
        }
        Err(err) => return Err(err),
    }
    stream.set_read_timeout(None)?;
    Ok(stream)
}

/// 几个地址错开 [`STAGGER`] 挨个开始试，先通的用：头一个不回应的（到不了的 IPv6）不耽误后面的。连、等 ssh
/// 服务（`ssh`）开口各最多 `wait`。
fn first_of(
    addrs: Vec<std::net::SocketAddr>,
    wait: Duration,
    ssh: bool,
) -> std::io::Result<TcpStream> {
    let deadline = Instant::now() + wait * 2;
    let left = || deadline.saturating_duration_since(Instant::now());
    let (tell, told) = std::sync::mpsc::channel();
    let mut addrs = addrs.into_iter();
    let (mut trying, mut last) = (0, None);
    while !left().is_zero() {
        if let Some(addr) = addrs.next() {
            let tell = tell.clone();
            trying += 1;
            std::thread::spawn(move || {
                let connected = TcpStream::connect_timeout(&addr, wait);
                let _ = tell.send(match ssh {
                    true => connected.and_then(|stream| speaks(stream, wait)),
                    false => connected,
                });
            });
        } else if trying == 0 {
            break;
        }
        let pause = match addrs.len() {
            0 => left(),
            _ => STAGGER.min(left()),
        };
        match told.recv_timeout(pause) {
            Ok(Ok(stream)) => return Ok(stream),
            Ok(Err(err)) => {
                trying -= 1;
                last = Some(err);
            }
            Err(_) => {}
        }
    }
    let timeout = || std::io::ErrorKind::TimedOut.into();
    match left().is_zero() {
        true => Err(timeout()),
        false => Err(last.unwrap_or_else(timeout)),
    }
}

/// 连不上的原因，写成界面上的一句；超时是 None（由调用的写明等了几秒）。
fn said_of(err: &std::io::Error) -> Option<String> {
    use std::io::ErrorKind as K;
    Some(match err.kind() {
        K::TimedOut | K::WouldBlock => return None,
        K::ConnectionRefused => tr("连接被拒绝").to_string(),
        K::ConnectionReset | K::ConnectionAborted => tr("连接已断开").to_string(),
        K::NetworkUnreachable | K::HostUnreachable => tr("网络不可达").to_string(),
        _ => err.to_string(),
    })
}

// ---- kuaid --ssh-via ----

/// `kuaid --ssh-via <主机> <地址> <端口>`：被 ssh 当作 ProxyCommand 启动，找路、搬字节，到连接结束。
/// 返回退出码。
pub fn helper(host: &str, to_host: &str, to_port: &str) -> i32 {
    match run_helper(host, to_host, to_port) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("{err:#}");
            255
        }
    }
}

/// `kuaid --ssh-through <经的主机> <地址> <端口>`：被 ssh 当作 ProxyCommand 启动，搬字节到连接结束。返回退出码。
pub fn through(server: &str, to_host: &str, to_port: &str) -> i32 {
    let run = || -> Result<Relayed> {
        let port: u16 = to_port
            .parse()
            .with_context(|| tf!("端口无效：{port}", port = to_port))?;
        let mut client = crate::cli::client::Client::connect(false)?;
        let open = NetOpen {
            host: to_host.to_string(),
            port,
            wait: PINNED_WAIT,
            via: server.to_string(),
            ..Default::default()
        };
        let id = client.send(m::NET_OPEN, serde_json::to_value(&open)?, &[])?;
        relayed(&mut client, id)
    };
    let said = match run() {
        Ok(Relayed::Done(code)) => return code,
        Ok(Relayed::Failed(said)) => said,
        Err(err) => format!("{err:#}"),
    };
    eprintln!("{said}");
    255
}

fn run_helper(host: &str, to_host: &str, to_port: &str) -> Result<i32> {
    let port: u16 = to_port
        .parse()
        .with_context(|| tf!("端口无效：{port}", port = to_port))?;
    let tag = std::env::var(fr_core::askpass::TAG_ENV).unwrap_or_default();
    let mut client = crate::cli::client::Client::connect(false)?;
    let ask = RouteAsk {
        host: host.to_string(),
        to_host: to_host.to_string(),
        to_port: port,
        tag,
    };
    let plan: RoutePlan = client.call_as(m::SSH_ROUTE, serde_json::to_value(&ask)?)?;
    let mut failures: Vec<String> = Vec::new();
    for (step, route) in plan.steps.iter().enumerate() {
        if route.via.is_empty() {
            let started = Instant::now();
            let connected = connect_to(to_host, port, route.wait, true);
            let report = RouteReport {
                run: plan.run,
                step,
                ok: connected.is_ok(),
                took: started.elapsed().as_millis() as u64,
                said: (connected.as_ref().err()).map_or_else(String::new, |err| format!("{err:#}")),
            };
            client.send(m::SSH_ROUTE_REPORT, serde_json::to_value(&report)?, &[])?;
            match connected {
                Ok(stream) => {
                    // 不经常驻进程：它重启时连接不断
                    drop(client);
                    return Ok(splice(stream));
                }
                Err(err) => failures.push(tf!("直连：{said}", said = format!("{err:#}"))),
            }
            continue;
        }
        let open = NetOpen {
            host: to_host.to_string(),
            port,
            wait: route.wait,
            via: route.via.clone(),
            run: plan.run,
            step,
            window: 0,
        };
        let id = client.send(m::NET_OPEN, serde_json::to_value(&open)?, &[])?;
        match relayed(&mut client, id)? {
            Relayed::Done(code) => return Ok(code),
            Relayed::Failed(said) => failures.push(tf!("经 {m}：{said}", m = route.name, said)),
        }
    }
    // 一行说完各条为什么不通，ssh 报的原因取它（同跳板机转接不过去，见 `fr_core::ssh::failure`）
    eprintln!("{}", failures.join(tr("；")));
    eprintln!("{} 0", fr_core::hop::FAILED);
    Ok(255)
}

/// 直连上了：ssh 和这条 TCP 连接之间搬字节，到连接结束。
fn splice(stream: TcpStream) -> i32 {
    let _ = stream.set_nodelay(true);
    let mut reader = fr_core::socket::Socket::from(stream);
    let mut writer = reader.clone();
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut std::io::stdin().lock(), &mut writer);
        let _ = writer.shutdown(std::net::Shutdown::Write);
    });
    let mut out = std::io::stdout().lock();
    let mut buf = vec![0u8; 64 << 10];
    loop {
        match reader.read(&mut buf) {
            Ok(0) | Err(_) => return 0,
            Ok(n) => {
                if out.write_all(&buf[..n]).and_then(|()| out.flush()).is_err() {
                    return 0;
                }
            }
        }
    }
}

enum Relayed {
    /// 连上了，到结束（退出码）
    Done(i32),
    /// 没连上（原因）
    Failed(String),
}

/// 经常驻进程开的那一条（请求 `id`）：头一块输出来了才算连上，这时才开始读 ssh 写来的（没连上的那几
/// 条不吃掉它的字节）。
fn relayed(client: &mut crate::cli::client::Client, id: u64) -> Result<Relayed> {
    let mut started = false;
    let mut said = Vec::new();
    let mut out = std::io::stdout().lock();
    loop {
        let (response, payload) = client.next()?;
        if response.id != id {
            continue;
        }
        if response.chunk {
            if response.err {
                said.extend_from_slice(&payload);
                continue;
            }
            if !started {
                started = true;
                feed(client.writer.clone(), id);
            }
            if out.write_all(&payload).and_then(|()| out.flush()).is_err() {
                return Ok(Relayed::Done(0));
            }
            continue;
        }
        if started {
            return Ok(Relayed::Done(0));
        }
        let text = match response.error {
            Some(err) => err.message,
            None => String::from_utf8_lossy(&said).trim().to_string(),
        };
        return Ok(Relayed::Failed(match text.is_empty() {
            true => tr("连接已断开").to_string(),
            false => text,
        }));
    }
}

/// ssh 写来的经常驻进程发过去（`relay.input`），读到头了说一声。
fn feed(writer: crate::cli::client::Writer, id: u64) {
    std::thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        let mut buf = vec![0u8; 64 << 10];
        loop {
            let read = input.read(&mut buf);
            let (bytes, eof) = match read {
                Ok(0) | Err(_) => (&buf[..0], true),
                Ok(n) => (&buf[..n], false),
            };
            let params = json!({ "relay": id, "eof": eof });
            if writer.send(0, m::RELAY_INPUT, params, bytes).is_err() || eof {
                return;
            }
        }
    });
}

#[cfg(test)]
#[path = "route_tests.rs"]
mod tests;
