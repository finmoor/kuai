//! 远程页的端口转发：这台电脑的 kuaid 起一个只做转发的 ssh（`-N`），照
//! [`fr_core::store::Forward`]。
//!
//! 存着「开着」的由 [`Forwards`] 一直开着：常驻进程启动时起，连上以后断了自己重连（不再问人）；
//! 客户端点开时一次都没连上的、再试也一样的（[`Why`]）不重试，原因留着给界面看
//! （[`Forwards::states`]）。监听在客户端那台电脑上的（[`Forward::client`]）这台只开到主机的那一段，
//! 起在一个空闲端口上，跟着那个请求走（[`open`]）。

use crate::sync::LockExt as _;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak, mpsc};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use fr_core::exec::{Killer, Tree};
use fr_core::i18n::tr;
use fr_core::protocol::{ApiError, ErrorCode, ForwardNow, ForwardState};
use fr_core::store::{Forward, ForwardKind};
use fr_core::{ssh, tf};

use super::answers;
use super::sftp::Dial;
use crate::dial::Abort;
use crate::native::caller;

/// 没开起来时隔这么久看一次日志
const POLL: Duration = Duration::from_millis(150);
/// 登录上以后再过这么久没退出，才算开起来了（端口被占的话 ssh 这时已经退出）
pub const SETTLE: Duration = Duration::from_millis(700);
/// 断了以后隔多久重连：从头一个起，一次比一次长，到后一个为止
const RETRY: (Duration, Duration) = (Duration::from_secs(2), Duration::from_secs(30));
/// 主机那边的端口占着、这次运行里又没开起来过的，最长隔这么久试一次：每次都要登录
const HELD: Duration = Duration::from_secs(300);
/// 自己挑的端口转眼被别的程序占走时，一共挑几个
pub const PORTS: usize = 3;

/// 起转发用的 ssh：登录同 [`super::command`]，监听 `port`。返回要登录几台。
pub fn command(
    dial: &Dial,
    forward: &Forward,
    port: u16,
    quiet: bool,
) -> Result<(Command, Vec<String>, usize)> {
    let (_, route) = dial.store.host_route(&forward.host)?;
    let listen = format!("127.0.0.1:{port}");
    let rule = match forward.kind {
        ForwardKind::Local => ["-L".to_string(), format!("{listen}:{}", forward.target)],
        ForwardKind::Remote => ["-R".to_string(), format!("{listen}:{}", forward.target)],
        ForwardKind::Dynamic => ["-D".to_string(), listen],
    };
    let (cmd, tags) = super::command(dial, (&forward.host, ""), quiet)?;
    Ok((forwarding(&cmd, &rule), tags, route.len() + 1))
}

/// 把登录的命令（[`super::login::command`]，末尾是「-- 地址 远程命令」）改成只做转发的：一样的登录
/// 参数和环境变量，`--` 前面加上 `-N` 和 `rule`（`-L 监听:目标` 这样的两项），最后那条远程命令不要。
/// 转发不了（端口被占、主机不让转发）时 ssh 退出，不会悄悄只连上一半；登录上了打一行
/// （[`ssh::STAGE_OPTIONS`]），拿来看开没开起来。
///
/// 它不读标准输入，我们没了它也不知道，会一直占着端口：Windows 上用 [`Tree::spawn_tied`] 起；Linux 上起它的
/// 线程要等到它结束（见 [`fr_core::exec::end_with_us`]）。
pub fn forwarding(cmd: &Command, rule: &[String]) -> Command {
    let mut args: Vec<_> = cmd.get_args().collect();
    args.pop();
    let mut ssh = Command::new(cmd.get_program());
    for arg in args {
        if arg == "--" {
            ssh.args(["-N", "-o", "ExitOnForwardFailure=yes"]);
            ssh.args(ssh::STAGE_OPTIONS).args(rule);
        }
        ssh.arg(arg);
    }
    for (name, value) in cmd.get_envs() {
        match value {
            Some(value) => ssh.env(name, value),
            None => ssh.env_remove(name),
        };
    }
    fr_core::exec::end_with_us(&mut ssh);
    ssh
}

/// 没开起来是哪一种：再试有没有用、要不要换个端口看它。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Why {
    /// 这台电脑上的端口被别的程序占着
    Taken,
    /// 主机那边监听不了（`-R`）：多半是上次断开的那一条还占着，那边过一阵才发现
    Held,
    /// 再试也一样：不让登录、主机密钥不对、设置写错了
    Final,
    /// 连不上、跳板机到主机不通这些
    Away,
}

impl Why {
    /// 只看 ssh 最后那句：登录前的横幅里什么字都可能有。
    fn of(log: &str) -> Why {
        const FINAL: [&str; 5] = [
            "Host key verification failed",
            "Unable to negotiate",
            "Bad local forwarding",
            "Bad remote forwarding",
            "Bad dynamic forwarding",
        ];
        let last = ssh::last_said(log);
        if last.contains("remote port forwarding failed") {
            return Why::Held;
        }
        // 后面跟着的是「Could not request local forwarding」
        if ssh::port_taken(log) {
            return Why::Taken;
        }
        let bound = last.starts_with("Could not request");
        match ssh::refuses(last) || bound || FINAL.iter().any(|word| last.starts_with(word)) {
            true => Why::Final,
            false => Why::Away,
        }
    }
}

/// 一次 ssh 怎么结束的。
enum End {
    /// 被叫停了
    Stopped,
    /// 没开起来：原因，是哪一种
    Failed(String, Why),
    /// 开起来以后断了
    Dropped(String),
}

/// 起一次 ssh，等到它结束。`spawned`：起来了，拿去登记（停的时候结束它），连同它的日志在哪；`stopped`：是不是被叫停了；
/// `up`：转发开起来了。
fn attempt(
    dial: &Dial,
    forward: &Forward,
    (port, quiet): (u16, bool),
    spawned: &dyn Fn(Killer, &Path),
    stopped: &dyn Fn() -> bool,
    up: &mut dyn FnMut(),
) -> End {
    let failed = |err: anyhow::Error| End::Failed(format!("{err:#}"), Why::Final);
    let (mut cmd, tags, hops) = match command(dial, forward, port, quiet) {
        Ok(built) => built,
        Err(err) => return failed(err),
    };
    let forget = |tags: &[String]| tags.iter().for_each(|tag| answers::forget(tag));
    let log = match super::log_path(&dial.run) {
        Ok(log) => log,
        Err(err) => {
            forget(&tags);
            return failed(err);
        }
    };
    let started = super::open_log(&log, false)
        .with_context(|| tf!("无法写入 {path}", path = log.display()))
        .and_then(|file| {
            cmd.stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::from(file));
            ssh::no_window(&mut cmd);
            Tree::spawn_tied(&mut cmd).map_err(|err| match err.kind() {
                std::io::ErrorKind::NotFound => anyhow!(ssh::missing()),
                _ => anyhow!(err).context(tr("无法启动 ssh")),
            })
        });
    let tree = match started {
        Ok((tree, _)) => tree,
        Err(err) => {
            forget(&tags);
            let _ = std::fs::remove_file(&log);
            return failed(err);
        }
    };
    spawned(tree.killer(), &log);
    // 起的时候正好被叫停
    if stopped() {
        tree.killer().kill();
    }
    let (tx, rx) = mpsc::channel();
    let waiter = tree.clone();
    std::thread::spawn(move || {
        let _ = tx.send(waiter.wait());
    });
    let read = || {
        let bytes = std::fs::read(&log).unwrap_or_default();
        String::from_utf8_lossy(&bytes).into_owned()
    };
    let (mut logged_in, mut is_up) = (None::<Instant>, false);
    while let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(POLL) {
        if logged_in.is_none() && ssh::authenticated(&read()) >= hops {
            logged_in = Some(Instant::now());
            // 客户端输入的密码记下：断了重连时不再问
            answers::confirm(&tags);
        }
        if logged_in.is_some_and(|at| at.elapsed() >= SETTLE) {
            is_up = true;
            up();
            // 之后只等它结束
            let _ = rx.recv();
            break;
        }
    }
    let text = read();
    let _ = std::fs::remove_file(&log);
    // 没登录上：自动回答的那个密码不留，下次再问
    if logged_in.is_none() && ssh::authenticated(&text) < hops {
        answers::reject(&tags);
    }
    forget(&tags);
    if stopped() {
        return End::Stopped;
    }
    let why = Why::of(&text);
    let reason = match why {
        Why::Taken => tf!("端口 {port} 已被占用", port = port),
        _ => ssh::failure(&text).unwrap_or_else(|| tr("连接已断开").to_string()),
    };
    match is_up {
        true => End::Dropped(reason),
        false => End::Failed(reason, why),
    }
}

/// 一条开着的转发：怎么样了、怎么停。
#[derive(Default)]
struct Slot {
    stop: AtomicBool,
    state: Mutex<SlotState>,
}

#[derive(Default)]
struct SlotState {
    on: bool,
    reason: Option<String>,
    killer: Option<Killer>,
    /// 在跑的 ssh 的日志
    log: PathBuf,
    /// 不再试了（等人重新点开）
    gave_up: bool,
    /// 没开起来是因为端口被占着
    taken: bool,
}

impl Slot {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn halt(&self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(killer) = self.state.locked().killer.take() {
            killer.kill();
        }
    }

    fn set(&self, on: bool, reason: Option<String>) {
        let mut state = self.state.locked();
        (state.on, state.reason) = (on, reason);
    }
}

/// 等 `wait` 这么久，中间被叫停就不等了。返回没被叫停。
fn pause(wait: Duration, stopped: &dyn Fn() -> bool) -> bool {
    let until = Instant::now() + wait;
    while Instant::now() < until && !stopped() {
        std::thread::sleep(POLL);
    }
    !stopped()
}

/// 一直开着一条转发，断了重连，直到被叫停（None）或者没法再试（原因，是哪一种）。`quiet`：头一次也不问人（常驻进程
/// 启动时、改了设置）。`running`：在跑的 ssh 和它的日志，结束了是 None；`told`：开起来了是 None，断了、正要重连的是
/// 原因。
fn hold(
    dial: &Dial,
    forward: &Forward,
    mut quiet: bool,
    running: &dyn Fn(Option<(Killer, &Path)>),
    stopped: &dyn Fn() -> bool,
    told: &mut dyn FnMut(Option<String>),
) -> Option<(String, Why)> {
    let mut wait = RETRY.0;
    let mut opened = false;
    loop {
        let mut was_up = false;
        let end = attempt(
            dial,
            forward,
            (forward.port, quiet),
            &|killer, log| running(Some((killer, log))),
            stopped,
            &mut || {
                was_up = true;
                told(None);
            },
        );
        running(None);
        opened |= was_up;
        let (reason, why) = match end {
            End::Stopped => return None,
            // 有人看着点开的、再试也没用的：不重试
            End::Failed(reason, why) if !quiet || matches!(why, Why::Taken | Why::Final) => {
                return Some((reason, why));
            }
            End::Failed(reason, why) => (reason, why),
            End::Dropped(reason) => (reason, Why::Away),
        };
        told(Some(reason));
        // 开起来过：下一次从头等起
        if was_up {
            wait = RETRY.0;
        }
        if !pause(wait, stopped) {
            return None;
        }
        let most = match why == Why::Held && !opened {
            true => HELD,
            false => RETRY.1,
        };
        wait = (wait * 2).min(most);
        quiet = true;
    }
}

/// 照 `slot` 一直开着（[`hold`]），怎么样了记在里面。
fn keep(dial: &Dial, forward: &Forward, quiet: bool, slot: &Slot) {
    let running = |now: Option<(Killer, &Path)>| {
        let mut state = slot.state.locked();
        match now {
            Some((killer, log)) => {
                (state.killer, state.log) = (Some(killer), log.to_path_buf());
            }
            None => state.killer = None,
        }
    };
    let mut told = |lost: Option<String>| slot.set(lost.is_none(), lost);
    let stopped = || slot.stopped();
    if let Some((reason, why)) = hold(dial, forward, quiet, &running, &stopped, &mut told) {
        slot.set(false, Some(reason));
        let mut state = slot.state.locked();
        (state.gave_up, state.taken) = (true, why == Why::Taken);
    }
}

/// 这台电脑开着的端口转发：按 id，各记着起它时的设置（[`spec`]）。
#[derive(Default)]
pub struct Forwards {
    live: Mutex<HashMap<String, (String, Arc<Slot>)>>,
}

/// 一条转发起的时候照的设置：它自己的，和主机、各台跳板机的。变了就要重起。
fn spec(dial: &Dial, forward: &Forward) -> String {
    let route = match dial.store.host_route(&forward.host) {
        Ok((target, jumps)) => serde_json::json!([target, jumps]),
        Err(err) => serde_json::json!(format!("{err:#}")),
    };
    let own = (&forward.host, forward.kind, forward.port, &forward.target);
    serde_json::json!([own, route]).to_string()
}

impl Forwards {
    /// 照 `dial.store` 里开着的对一遍：该开的没开就起，改了的重起，不该开的停。新起的要密码时问
    /// `dial.conn`；`quiet` 是不许问人。
    pub fn sync(&self, dial: Dial, quiet: bool) {
        let wanted: Vec<(Forward, String)> = (dial.store.forwards.iter())
            .filter(|forward| forward.on && !forward.client)
            .map(|forward| (forward.clone(), spec(&dial, forward)))
            .collect();
        let dial = Arc::new(dial);
        let mut live = self.live.locked();
        live.retain(|id, (was, slot)| {
            let keep = wanted.iter().any(|(f, spec)| f.id == *id && spec == was);
            if !keep {
                slot.halt();
            }
            keep
        });
        for (forward, spec) in wanted {
            if live.contains_key(&forward.id) {
                continue;
            }
            let slot = Arc::new(Slot::default());
            live.insert(forward.id.clone(), (spec, slot.clone()));
            let dial = dial.clone();
            std::thread::spawn(move || keep(&dial, &forward, quiet, &slot));
        }
    }

    /// 有在转发、在连的（常驻进程不算闲着）。
    pub fn busy(&self) -> bool {
        let live = self.live.locked();
        live.values().any(|(_, slot)| !slot.state.locked().gave_up)
    }

    /// 停掉一条（要重新开、换一个客户端来问密码之前）。
    pub fn forget(&self, id: &str) {
        if let Some((_, slot)) = self.live.locked().remove(id) {
            slot.halt();
        }
    }

    pub fn states(&self) -> Vec<ForwardState> {
        let live = self.live.locked();
        let mut states: Vec<ForwardState> = live
            .iter()
            .map(|(id, (_, slot))| {
                let state = slot.state.locked();
                ForwardState {
                    id: id.clone(),
                    on: state.on,
                    reason: state.reason.clone(),
                }
            })
            .collect();
        states.sort_by(|a, b| a.id.cmp(&b.id));
        states
    }

    /// 常驻进程要退出、要换成新版了：都停下（新的启动时照存着的再起）。
    pub fn stop_all(&self) {
        for (_, (_, slot)) in self.live.locked().drain() {
            slot.halt();
        }
        for slot in TUNNELS.locked().drain(..) {
            if let Some(slot) = slot.upgrade() {
                slot.halt();
            }
        }
    }
}

/// 开着的 [`Tunnel`]
static TUNNELS: Mutex<Vec<Weak<Slot>>> = Mutex::new(Vec::new());

/// 一条连接自己用的转发（见 [`super::tunnel`]）：断了在原来的端口上重连，丢掉就停。
pub struct Tunnel(Arc<Slot>);

impl Tunnel {
    /// 跳板机连不到要去的地方：最后一次的原因。
    pub fn refused(&self) -> Option<String> {
        let log = std::fs::read(&self.0.state.locked().log).ok()?;
        ssh::refused(&String::from_utf8_lossy(&log)).map(str::to_string)
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.0.halt();
    }
}

/// 开 [`Tunnel`]，等到能用。头一次要密码的问 `dial.conn`。端口被占的报 [`ErrorCode::Conflict`]。
pub fn tunnel(dial: Dial, forward: Forward) -> Result<Tunnel> {
    let slot = Arc::new(Slot::default());
    {
        let mut tunnels = TUNNELS.locked();
        tunnels.retain(|slot| slot.strong_count() > 0);
        tunnels.push(Arc::downgrade(&slot));
    }
    let tunnel = Tunnel(slot.clone());
    let lang = fr_core::i18n::lang();
    std::thread::spawn(move || {
        let _lang = fr_core::i18n::scoped(Some(lang));
        keep(&dial, &forward, false, &slot);
    });
    loop {
        let (on, failed) = {
            let state = tunnel.0.state.locked();
            let failed = (state.gave_up).then(|| (state.reason.clone(), state.taken));
            (state.on, failed)
        };
        if on {
            return Ok(tunnel);
        }
        match failed {
            Some((reason, true)) => {
                bail!(ApiError::new(
                    ErrorCode::Conflict,
                    reason.unwrap_or_default()
                ))
            }
            Some((reason, false)) => bail!(reason.unwrap_or_default()),
            None => {}
        }
        if caller::current().is_some_and(|caller| caller.stopped()) {
            return Err(ApiError::new(ErrorCode::Cancelled, tr("已取消")).into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// 本机一个空着的端口，浏览器肯连的。
pub fn free_port() -> Result<u16> {
    let port = fr_core::web::listen()
        .and_then(|listener| listener.local_addr())
        .context(tr("无法分配端口"))?;
    Ok(port.port())
}

/// 监听在客户端的转发在这台的那一段：起在一个空闲端口上，开起来了、断了、又连上了用 `tell` 报，直到 `abort` 叫停，
/// 或者没法再试。
pub fn open(
    dial: &Dial,
    forward: &Forward,
    abort: &Abort,
    tell: &mut dyn FnMut(ForwardNow),
) -> Result<()> {
    if forward.kind == ForwardKind::Remote {
        bail!(tr("无法通过客户端设置远程转发"));
    }
    let running = |now: Option<(Killer, &Path)>| {
        if let Some((killer, _)) = now {
            abort.hold(killer);
        }
    };
    let stopped = || abort.fired();
    let (mut opened, mut left) = (false, PORTS);
    loop {
        let port = free_port()?;
        let forward = Forward {
            port,
            ..forward.clone()
        };
        let quiet = opened;
        let mut told = |lost: Option<String>| {
            (opened, left) = (true, PORTS);
            tell(match lost {
                None => ForwardNow::Port(port),
                Some(reason) => ForwardNow::Lost(reason),
            });
        };
        let ended = hold(dial, &forward, quiet, &running, &stopped, &mut told);
        left -= 1;
        match ended {
            None => return Ok(()),
            // 挑好以后、ssh 听上以前，或者断开的时候，被别的程序占走了：换一个
            Some((_, Why::Taken)) if left > 0 => {}
            Some((reason, _)) => bail!("{reason}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use fr_core::store::{Host, Op, Store};

    use super::*;

    #[test]
    fn 再试有没有用_照最先断的那台最后一句() {
        let up = "Authenticated to jump ([192.0.2.1]:22) using \"publickey\".\n";
        let banner =
            "*** Authentication required. Host key policy: permission denied to guests ***\n";
        let hop = format!("{}\n", fr_core::hop::FAILED);
        for (log, why) in [
            // 经跳板机的主机重启了、断网了：跳板机还在，到不了它
            (
                format!(
                    "{up}channel 0: open failed: connect failed: No route to host\n\
                     stdio forwarding failed\n{hop}Connection closed by UNKNOWN port 65535\n"
                ),
                Why::Away,
            ),
            // 远程转发断网后，那边的 sshd 还占着上次的
            (
                format!("{up}Error: remote port forwarding failed for listen port 3000\n"),
                Why::Held,
            ),
            // 横幅里有这些字的，看后面真正的原因
            (
                format!("{banner}Connection timed out during banner exchange\n"),
                Why::Away,
            ),
            (
                "ssh: connect to host db.example port 22: Connection refused\n".into(),
                Why::Away,
            ),
            (
                format!(
                    "{up}bind [127.0.0.1]:8080: Address already in use\r\n\
                     channel_setup_fwd_listener_tcpip: cannot listen to port: 8080\r\n\
                     Could not request local forwarding.\r\n"
                ),
                Why::Taken,
            ),
            (
                format!(
                    "{up}bind [127.0.0.1]:8080: Permission denied\r\n\
                     Could not request local forwarding.\r\n"
                ),
                Why::Final,
            ),
            (
                "ops@db.example: Permission denied (publickey,password).\n".into(),
                Why::Final,
            ),
            // 密码没从密钥来源取到：说的是那个原因，ssh 的原话是登录被拒绝
            (
                format!(
                    "{}数据库已锁定\nops@db.example: Permission denied (password).\n",
                    fr_core::askpass::SAID
                ),
                Why::Final,
            ),
            ("Host key verification failed.\n".into(), Why::Final),
            (
                "Unable to negotiate with 192.0.2.8 port 22: no matching host key type found. \
                 Their offer: ssh-rsa\n"
                    .into(),
                Why::Final,
            ),
            (String::new(), Why::Away),
        ] {
            assert_eq!(Why::of(&log), why, "{log}");
        }
    }

    #[test]
    fn 转发的参数加在目标前面_不带远程命令() {
        let mut store = Store::default();
        let host = Host {
            id: "db".into(),
            name: "db".into(),
            destination: "root@db.example".into(),
            ..Default::default()
        };
        store.apply(&[Op::PutHost { host }], false).unwrap();
        let dial = Dial {
            store,
            secrets: BTreeMap::new(),
            conn: 1,
            env: Vec::new(),
            helper: PathBuf::from("kuaid"),
            run: PathBuf::from("."),
            native: Default::default(),
        };
        let args = |kind, target: &str| {
            let forward = Forward {
                id: "f".into(),
                host: "db".into(),
                kind,
                port: 15432,
                target: target.into(),
                ..Default::default()
            };
            let (cmd, _, hops) = command(&dial, &forward, forward.port, true).unwrap();
            assert_eq!(hops, 1);
            let args: Vec<String> = (cmd.get_args())
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect();
            args
        };
        let local = args(ForwardKind::Local, "127.0.0.1:5432");
        assert_eq!(local.last().map(String::as_str), Some("root@db.example"));
        let at = local.iter().position(|arg| arg == "-L").unwrap();
        assert_eq!(local[at + 1], "127.0.0.1:15432:127.0.0.1:5432");
        assert_eq!(local[at + 2], "--");
        assert!(local.contains(&"-N".to_string()));
        assert!(local.contains(&"ExitOnForwardFailure=yes".to_string()));
        let remote = args(ForwardKind::Remote, "127.0.0.1:3000");
        let at = remote.iter().position(|arg| arg == "-R").unwrap();
        assert_eq!(remote[at + 1], "127.0.0.1:15432:127.0.0.1:3000");
        let dynamic = args(ForwardKind::Dynamic, "");
        let at = dynamic.iter().position(|arg| arg == "-D").unwrap();
        assert_eq!(dynamic[at + 1], "127.0.0.1:15432");
    }
}
