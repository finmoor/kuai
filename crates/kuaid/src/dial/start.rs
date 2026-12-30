//! 在接好的管子上等主机的 kuaid 起来、和它握手；连不上时看出是哪一段，翻译成人看得懂的话。

use crate::sync::{CondvarExt as _, LockExt as _};
use std::io::{BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use fr_core::i18n::tr;
use fr_core::protocol::{
    self, ApiError, DialFailure, ErrorCode, FailedAt, Hello, HelloAsk, Request, Response,
    method as m,
};
use fr_core::{askpass, hop, ssh, tf};
use serde_json::{Value, json};

use super::boot::{MISSING_MARKER, START_MARKER};
use super::pipes::{Ctl, Pipes};

/// ssh 的标准错误留最后这么多，连接失败时拿来提示
const STDERR_TAIL: usize = 4096;

/// ssh 结束以后最多等这么久收齐它的标准错误：它的子进程可能还拿着那一头，等不到读完
const STDERR_GRACE: Duration = Duration::from_secs(1);

/// 一台跳板机在报错里怎么称呼。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Jump {
    pub name: String,
    pub destination: String,
}

/// 等的是谁、进度报给谁。
#[derive(Clone)]
pub struct Watch {
    /// 目标主机的 ssh 目标（报错里用）；不经 ssh 的是它的名字
    pub destination: String,
    /// 不经 ssh 的（[`super::reach`]）：报错照原话说，不提登录
    pub reach: bool,
    /// 这台是哪台机器：握手时告诉对方（[`HelloAsk::from`]）
    pub me: String,
    /// 里面有会话时，没人用也不断开
    pub keep: bool,
    /// 依次经过的跳板机
    pub jumps: Vec<Jump>,
    /// 经跳板机时每登录上一台报一次：已经登录上的台数（跳板机按顺序算，最后是目标主机）。
    /// 在后台线程里调用
    pub on_stage: Option<Arc<dyn Fn(usize) + Send + Sync>>,
    /// 是不是正等着人回答密码、口令：这段时间不算进超时
    pub asking: Arc<dyn Fn() -> bool + Send + Sync>,
}

/// 握手完的链路：之后在它上面收发。
pub struct Ready {
    pub reader: BufReader<Box<dyn Read + Send>>,
    pub writer: Box<dyn Write + Send>,
    pub stderr: Arc<StderrLog>,
    pub ctl: Arc<dyn Ctl>,
    /// 主机的 kuaid 握手时报的新功能（[`Hello::capabilities`]）
    pub capabilities: Vec<String>,
    /// 同 [`Watch::reach`]、[`Watch::keep`]
    pub reach: bool,
    pub keep: bool,
    /// 它是哪台电脑（[`Hello::machine`]）
    pub machine: String,
    /// 它的主机编号（[`Hello::codes`]）
    pub codes: Vec<String>,
}

pub enum Started {
    Ready(Ready),
    Missing {
        os: String,
        arch: String,
        /// 测试连接的脚本另外报的：这一版的 kuaid 装了没有（启动脚本不报，是 None）
        installed: Option<bool>,
        /// 测试连接的脚本另外报的：固定入口在不在（见 `boot::entry_script`；启动脚本不报，是 None）
        entry: Option<bool>,
        /// 测试连接的脚本在标记前打的 `git --version`；没有 git、启动脚本是 None
        git: Option<String>,
        /// 启动脚本另外报的：主机上有 gzip，传压过的给它（只问 Linux 的）
        gzip: bool,
    },
    /// 登录上了，但主机跑不了启动脚本（比如拿 Linux 的写法去问 Windows）。里面是报错
    Refused(String),
    /// kuaid 启动了，没回握手就退出了、卡住了。`said` 是它说的
    Silent {
        said: String,
        timed_out: bool,
    },
    /// kuaid 回了握手，说不行
    Rejected(ApiError),
}

impl Started {
    /// 没握成手的那两种报给人看的错。
    pub fn failure(self) -> Option<anyhow::Error> {
        match self {
            Started::Silent { said, .. } if said.is_empty() => {
                Some(anyhow!("{}", tr("主机上的 kuaid 已启动，握手未完成")))
            }
            Started::Silent { said, .. } => Some(anyhow!(
                "{}",
                tf!("主机上的 kuaid 已启动，握手未完成：{said}", said)
            )),
            // 主机上的被人关闭了：前端按它给出「启动」
            Started::Rejected(err) if err.is_closed() => Some(err.into()),
            Started::Rejected(err) => Some(anyhow!("{}", tf!("常驻进程握手失败：{err}", err))),
            _ => None,
        }
    }
}

/// 在接好的管子上完成握手。`expect_marker`：管子那头是启动脚本，先等它的标记行。
pub fn start(pipes: Pipes, expect_marker: bool, watch: &Watch) -> Result<Started> {
    let Pipes {
        mut stdin,
        stdout,
        stderr,
        ctl,
    } = pipes;
    let stderr = collect_stderr(stderr);
    let jumps = &watch.jumps;
    // 经跳板机连接时自己看着超时（见 Watchdog）；握手完或者这个函数返回就不看了
    let watchdog = (!jumps.is_empty()).then(|| Watchdog::start(ctl.clone(), stderr.clone(), watch));
    let limit = HANDSHAKE_TIMEOUT + STAGE_TIMEOUT * jumps.len() as u32;
    let deadline = Deadline::start(ctl.clone(), limit, watch.asking.clone());
    let timed_out = || watchdog.as_ref().is_some_and(Watchdog::timed_out) || deadline.timed_out();
    let give_up = |noise: &[String]| {
        let _ = ctl.wait();
        match watch.reach {
            true => reach_error(&watch.destination, &stderr, noise, timed_out()),
            false => connect_error(&watch.destination, &stderr, noise, jumps, timed_out()),
        }
    };
    let fail = |failure: GaveUp| match watch.reach {
        true => ApiError::new(ErrorCode::Failed, failure.message).into(),
        false => failed(&stderr, failure),
    };

    // 握手请求先发出去，省一次往返。没装 kuaid 时远程的 sh 不读它，丢掉就是了。
    // 拼好了一次写：经转接时一次写是一条消息
    let hello = Request {
        id: 0,
        method: m::HELLO.into(),
        params: json!(HelloAsk {
            api: protocol::API,
            client: format!("kuaid/{}", crate::VERSION),
            lang: fr_core::i18n::lang().code().into(),
            from: watch.me.clone(),
            ..Default::default()
        }),
        bytes: 0,
    };
    let mut first = Vec::new();
    let _ = protocol::write_message(&mut first, &hello, &[]);
    let _ = stdin.write_all(&first).and_then(|()| stdin.flush());

    let mut reader: BufReader<Box<dyn Read + Send>> = BufReader::with_capacity(1 << 20, stdout);
    if expect_marker {
        let mut noise = Vec::new();
        loop {
            let Some(line) = protocol::read_greeting(&mut reader).unwrap_or_else(|_| {
                // 管子坏了，不会自己结束
                ctl.kill();
                None
            }) else {
                let code = ctl.wait();
                let timed_out = timed_out();
                let failure = give_up(&noise);
                // ssh 自己出的错（连不上、登录不了）退出码是 255；别的退出码是主机上那条命令的：
                // 登录上了，只是这种写法它跑不了。不经 ssh 的分不出来，都当作后一种
                if code.is_some_and(|code| code != 255 || watch.reach) && !timed_out {
                    return Ok(Started::Refused(failure.message));
                }
                return Err(fail(failure));
            };
            if line == START_MARKER {
                break;
            }
            if let Some(rest) = line.strip_prefix(MISSING_MARKER) {
                let _ = ctl.wait();
                let gzip = rest.split_whitespace().any(|part| part == "gzip");
                let mut parts = rest.split_whitespace();
                let flag = |text: Option<&str>| match text {
                    Some("1") => Some(true),
                    Some("0") => Some(false),
                    _ => None,
                };
                return Ok(Started::Missing {
                    os: parts.next().unwrap_or_default().to_string(),
                    arch: parts.next().unwrap_or_default().to_string(),
                    installed: flag(parts.next()),
                    entry: flag(parts.next()),
                    git: noise
                        .iter()
                        .find(|line| line.starts_with("git version "))
                        .cloned(),
                    gzip,
                });
            }
            if noise.len() < 10 {
                noise.push(line);
            }
        }
    }

    let response = match protocol::read_message::<_, Response>(&mut reader) {
        Ok(Some((response, _))) => response,
        Err(err) if !timed_out() => return Err(err),
        // 已经看到 kuaid 起来了（登录上了），它却没回握手：起来就退出了、卡住了。不是登录失败，
        // 不按连不上去重试，诊断也不停在登录那一步
        Ok(None) | Err(_) if expect_marker => {
            let timed_out = timed_out();
            ctl.kill();
            let _ = ctl.wait();
            let said = stderr.tail();
            return Ok(Started::Silent { said, timed_out });
        }
        // 读到头了，或者期限到了、ssh 被结束了：按连接失败报
        Ok(None) | Err(_) => return Err(fail(give_up(&[]))),
    };
    drop(watchdog);
    drop(deadline);
    let end = |result: Result<Started>| {
        ctl.kill();
        let _ = ctl.wait();
        result
    };
    if let Some(err) = response.error {
        return end(Ok(Started::Rejected(err)));
    }
    let hello = match greeting(response.result.unwrap_or_default()) {
        Ok(hello) => hello,
        Err(err) => return end(Err(err)),
    };
    Ok(Started::Ready(Ready {
        reader,
        writer: stdin,
        stderr,
        ctl,
        capabilities: hello.capabilities,
        reach: watch.reach,
        keep: watch.keep,
        machine: hello.machine,
        codes: hello.codes,
    }))
}

/// 开起来的一个只做转发的 ssh（见 [`forward`]）。
pub struct Forwarding {
    stderr: Arc<StderrLog>,
    ended: mpsc::Receiver<Option<i32>>,
    /// 标准输入留着不关
    _stdin: Box<dyn Write + Send>,
}

impl Forwarding {
    /// 等到 ssh 结束，返回它最后说的那句（没有是空的）。
    pub fn wait(self) -> String {
        let _ = self.ended.recv();
        self.stderr.settle();
        fr_core::ssh::failure(&self.stderr.tail()).unwrap_or_default()
    }
}

/// 隔这么久看一次只做转发的 ssh 开起来没有
const FORWARD_POLL: Duration = Duration::from_millis(100);

/// 在接好的管子上等一个只做转发的 ssh（`-N -L`，带 `LogLevel=VERBOSE`）开起来：各台都登录上了，
/// 这台电脑的 `port` 接得通。期限同 [`start`]。没开起来就结束的：登录阶段的失败带 [`DialFailure`]；
/// 登录上了、转发没开成的（端口被占、主机不让转发）不带。
pub fn forward(pipes: Pipes, watch: &Watch, port: u16) -> Result<Forwarding> {
    let Pipes {
        stdin,
        mut stdout,
        stderr,
        ctl,
    } = pipes;
    let stderr = collect_stderr(stderr);
    // 不在主机上执行命令，标准输出没有东西：读着它，那头不会写不进去
    std::thread::spawn(move || std::io::copy(&mut stdout, &mut std::io::sink()));
    let jumps = &watch.jumps;
    let watchdog = (!jumps.is_empty()).then(|| Watchdog::start(ctl.clone(), stderr.clone(), watch));
    let limit = HANDSHAKE_TIMEOUT + STAGE_TIMEOUT * jumps.len() as u32;
    let deadline = Deadline::start(ctl.clone(), limit, watch.asking.clone());
    let timed_out = || watchdog.as_ref().is_some_and(Watchdog::timed_out) || deadline.timed_out();
    let (tx, ended) = mpsc::channel();
    let waiter = ctl.clone();
    std::thread::spawn(move || {
        let _ = tx.send(waiter.wait());
    });
    let logged_in = || stderr.authenticated.load(Ordering::SeqCst) > jumps.len();
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    loop {
        let waited = ended.recv_timeout(FORWARD_POLL);
        if !matches!(waited, Err(mpsc::RecvTimeoutError::Timeout)) {
            let timed_out = timed_out();
            let failure = connect_error(&watch.destination, &stderr, &[], jumps, timed_out);
            if !logged_in() || timed_out {
                return Err(failed(&stderr, failure));
            }
            // 登录上了才结束的：转发没开成
            let lower = failure.ssh.to_lowercase();
            if lower.contains("already in use") || lower.contains("cannot listen") {
                let taken = tf!("端口 {port} 已被占用", port = port);
                bail!(ApiError::new(ErrorCode::Conflict, taken));
            }
            let said = fr_core::ssh::failure(&failure.ssh);
            let said = said.unwrap_or_else(|| tr("连接已断开").to_string());
            bail!(ApiError::new(ErrorCode::Failed, said));
        }
        // 接得通：ssh 已经在这个端口上听着了
        if logged_in() && TcpStream::connect_timeout(&address, FORWARD_POLL * 3).is_ok() {
            break;
        }
    }
    drop(watchdog);
    drop(deadline);
    Ok(Forwarding {
        stderr,
        ended,
        _stdin: stdin,
    })
}

/// 握手的结果：主版本对得上、读得出来才算。
fn greeting(result: Value) -> Result<Hello> {
    // 主版本不同的 kuaid 回 `unsupported`；没换成新版的 1.x 常驻进程不认 `api`，回的是旧格式
    if result.get("api").and_then(Value::as_u64) != Some(u64::from(protocol::API)) {
        let version = result.get("version").and_then(Value::as_str).unwrap_or("?");
        bail!(
            "{}",
            tf!(
                "主机 kuaid {version} 过旧，无法自动替换。请在主机上运行 ~/.kuai/*/kuaid --stop 后重新连接。",
                version
            )
        );
    }
    serde_json::from_value::<Hello>(result).context(tr("常驻进程握手响应格式错误"))
}

/// ssh 的标准错误里看到的东西。
#[derive(Default)]
pub struct StderrLog {
    /// 最后一段报错（经跳板机连接时多出来的那几种行不算），连接失败、断开时拿来提示
    tail: Mutex<String>,
    /// 经跳板机连接时：已经登录上几台了（跳板机按顺序，最后是目标主机）
    authenticated: AtomicUsize,
    /// 经跳板机连接时：最先以失败结束的是第几台跳板机的 ssh
    failed_hop: Mutex<Option<usize>>,
    /// 读线程还没读到头
    reading: Mutex<bool>,
    ended: Condvar,
}

impl StderrLog {
    /// ssh 结束了，等读线程把最后的报错收齐（最多 [`STDERR_GRACE`]）。电脑忙的时候要一会，漏了的话
    /// 登录被拒绝会被当成一般的断开，一直重试。
    pub fn settle(&self) {
        let until = Instant::now() + STDERR_GRACE;
        let mut reading = self.reading.locked();
        while *reading {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            reading = self.ended.wait_timeout_locked(reading, left).0;
        }
    }

    fn line(&self, line: &str) {
        let line = line.trim_end_matches('\r');
        // 经跳板机连接时各个 ssh 都开着 LogLevel=VERBOSE，登录成功会打这一行
        if line.starts_with("Authenticated to ") {
            self.authenticated.fetch_add(1, Ordering::SeqCst);
            return;
        }
        if let Some(index) = line.strip_prefix(hop::FAILED) {
            if let Ok(index) = index.trim().parse() {
                self.failed_hop.locked().get_or_insert(index);
            }
            return;
        }
        // VERBOSE 结束时的流量统计
        if line.starts_with("Transferred: ") || line.starts_with("Bytes per second: ") {
            return;
        }
        let mut tail = self.tail.locked();
        tail.push_str(line);
        tail.push('\n');
        if tail.len() > STDERR_TAIL {
            let mut cut = tail.len() - STDERR_TAIL;
            while !tail.is_char_boundary(cut) {
                cut += 1;
            }
            tail.drain(..cut);
        }
    }

    /// 最后一段报错，去掉首尾空白。
    pub fn tail(&self) -> String {
        self.tail.locked().trim().to_string()
    }
}

/// 在后台读 ssh 的标准错误，一行一行地记（见 [`StderrLog`]）。
fn collect_stderr(mut stderr: impl Read + Send + 'static) -> Arc<StderrLog> {
    let log = Arc::new(StderrLog {
        reading: Mutex::new(true),
        ..Default::default()
    });
    let sink = log.clone();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        let mut pending: Vec<u8> = Vec::new();
        loop {
            let n = stderr.read(&mut buf).unwrap_or(0);
            pending.extend_from_slice(&buf[..n]);
            while let Some(end) = pending.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = pending.drain(..=end).collect();
                sink.line(String::from_utf8_lossy(&line[..end]).as_ref());
            }
            // 读完了，或者一直没有换行（不是一行一行的报错）：有多少记多少
            if (n == 0 || pending.len() > STDERR_TAIL) && !pending.is_empty() {
                sink.line(String::from_utf8_lossy(&pending).as_ref());
                pending.clear();
            }
            if n == 0 {
                break;
            }
        }
        *sink.reading.locked() = false;
        sink.ended.notify_all();
    });
    log
}

/// 经跳板机连接时看着进度：一段时间没有进展就结束 ssh，算超时。
///
/// 直接连接时 ssh 自己的 `ConnectTimeout` 就够了。经跳板机时不行：目标主机的 ssh 从一启动就开始
/// 计时，而跳板机可能正等着用户输密码。所以那个 ssh 不设超时，由这里看着：每登录上一台算一次进展，
/// 等用户回答密码的时间不算。目标主机登录上以后就不管了（后面是启动 kuaid）。
struct Watchdog {
    done: Arc<AtomicBool>,
    timed_out: Arc<AtomicBool>,
}

/// 这么久没有进展就算超时
const STAGE_TIMEOUT: Duration = Duration::from_secs(30);

impl Watchdog {
    fn start(ctl: Arc<dyn Ctl>, stderr: Arc<StderrLog>, watch: &Watch) -> Watchdog {
        let done = Arc::new(AtomicBool::new(false));
        let timed_out = Arc::new(AtomicBool::new(false));
        let (stop, flag) = (done.clone(), timed_out.clone());
        let jumps = watch.jumps.len();
        let (on_stage, asking) = (watch.on_stage.clone(), watch.asking.clone());
        std::thread::spawn(move || {
            let mut seen = 0;
            let mut progress = Instant::now();
            while !stop.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(150));
                let now = stderr.authenticated.load(Ordering::SeqCst);
                if now != seen {
                    seen = now;
                    progress = Instant::now();
                    if let Some(on_stage) = &on_stage {
                        on_stage(seen);
                    }
                }
                if seen > jumps {
                    return;
                }
                if asking() {
                    progress = Instant::now();
                } else if progress.elapsed() > STAGE_TIMEOUT && !stop.load(Ordering::Acquire) {
                    flag.store(true, Ordering::Release);
                    ctl.kill();
                    return;
                }
            }
        });
        Watchdog { done, timed_out }
    }

    fn timed_out(&self) -> bool {
        self.timed_out.load(Ordering::Acquire)
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Release);
    }
}

/// 从开始连到和 kuaid 握手完最多等这么久（等用户回答密码、口令的时间不算）。经跳板机时每一台另加
/// [`STAGE_TIMEOUT`]：那几段由 [`Watchdog`] 看着，这里只兜底。
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(60);

/// 握手的总期限（见 [`HANDSHAKE_TIMEOUT`]）：到了还没握手完就结束 ssh，算超时。登录上以后主机那头
/// 既不说话也不退出（启动脚本卡在挂死的网络盘上）时不能一直停在「连接中」。
struct Deadline {
    done: Arc<AtomicBool>,
    timed_out: Arc<AtomicBool>,
}

impl Deadline {
    fn start(
        ctl: Arc<dyn Ctl>,
        limit: Duration,
        asking: Arc<dyn Fn() -> bool + Send + Sync>,
    ) -> Deadline {
        let done = Arc::new(AtomicBool::new(false));
        let timed_out = Arc::new(AtomicBool::new(false));
        let (stop, flag) = (done.clone(), timed_out.clone());
        std::thread::spawn(move || {
            let step = Duration::from_millis(200);
            let mut waited = Duration::ZERO;
            while !stop.load(Ordering::Acquire) {
                std::thread::sleep(step);
                if !asking() {
                    waited += step;
                }
                if waited > limit && !stop.load(Ordering::Acquire) {
                    flag.store(true, Ordering::Release);
                    ctl.kill();
                    return;
                }
            }
        });
        Deadline { done, timed_out }
    }

    fn timed_out(&self) -> bool {
        self.timed_out.load(Ordering::Acquire)
    }
}

impl Drop for Deadline {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Release);
    }
}

/// 连接是在哪一段出的问题。
#[derive(Debug, PartialEq, Eq)]
enum Trouble {
    /// 连不上、登录不了第几台跳板机
    Jump(usize),
    /// 第几台跳板机登录上了，但从它连不到下一台（或者目标主机）
    Beyond(usize),
    /// 目标主机（没有跳板机时都是这一种）
    Target,
}

/// 从「登录上了几台」「最先失败的是第几台跳板机的 ssh」「是不是超时」看出问题在哪一段。
/// `forward_failed`：ssh 报了转接失败（`-W` 的那条通道没开成）。
fn trouble(
    jumps: usize,
    authenticated: usize,
    failed_hop: Option<usize>,
    forward_failed: bool,
    timed_out: bool,
) -> Trouble {
    if jumps == 0 || authenticated > jumps {
        return Trouble::Target;
    }
    // 还没登录上的第一台是第 authenticated 台（等于 jumps 时是目标主机）
    match failed_hop {
        // 它自己的 ssh 先失败：连不上或者登录不了这台跳板机
        Some(index) if index >= authenticated => Trouble::Jump(index.min(jumps - 1)),
        // 登录上了的跳板机的 ssh 失败：转接不过去。目标主机登录失败以后各台跳板机的 ssh 也会跟着
        // 结束，那不算，所以要看到 ssh 明说转接失败才算
        Some(index) if forward_failed => Trouble::Beyond(index),
        _ if timed_out && authenticated == 0 => Trouble::Jump(0),
        // 超时：登录上的最后一台一直没接通下一台
        _ if timed_out => Trouble::Beyond(authenticated - 1),
        _ if authenticated < jumps => Trouble::Jump(authenticated),
        _ => Trouble::Target,
    }
}

/// 登录阶段失败的错误：细节（[`DialFailure`]）放在 `details` 里，客户端拿来分清是哪一步、要不要人来处理。
fn failed(log: &StderrLog, failure: GaveUp) -> anyhow::Error {
    let details = DialFailure {
        at: match failure.trouble {
            Trouble::Jump(index) => FailedAt::Jump(index),
            Trouble::Beyond(index) => FailedAt::Forward(index),
            Trouble::Target => FailedAt::Login,
        },
        ssh: failure.ssh,
        reason: failure.reason,
        denied: ssh::refuses(&log.tail.locked()),
        unfetched: failure.unfetched,
    };
    ApiError::new(ErrorCode::Failed, failure.message)
        .with_details(json!(details))
        .into()
}

/// 连接失败：给人看的话、问题在哪一段、原因、ssh 的原话。
struct GaveUp {
    message: String,
    trouble: Trouble,
    reason: String,
    ssh: String,
    /// 见 [`DialFailure::unfetched`]
    unfetched: bool,
}

/// 不经 ssh 的没进去：照它的原话说。`noise`：标准输出里的（有的程序把错写在这里）。
fn reach_error(name: &str, log: &StderrLog, noise: &[String], timed_out: bool) -> GaveUp {
    log.settle();
    let stderr = log.tail();
    let lines: Vec<&str> = match stderr.is_empty() {
        true => noise.iter().map(String::as_str).collect(),
        false => stderr.lines().collect(),
    };
    let said: Vec<&str> = (lines.into_iter().map(str::trim))
        .filter(|line| !line.is_empty())
        .collect();
    let hint = match (timed_out, said.is_empty()) {
        (true, _) => tr("连接超时").to_string(),
        (_, true) => tr("连接失败").to_string(),
        (_, false) => said[said.len().saturating_sub(3)..].join(" "),
    };
    GaveUp {
        message: tf!("无法连接 {destination}：{hint}", destination = name, hint),
        trouble: Trouble::Target,
        reason: hint,
        ssh: stderr,
        unfetched: false,
    }
}

/// 把 ssh 的报错翻译成用户看得懂的话。
fn connect_error(
    destination: &str,
    log: &StderrLog,
    noise: &[String],
    jumps: &[Jump],
    timed_out: bool,
) -> GaveUp {
    log.settle();
    let tail = log.tail.locked().clone();
    // 密码要向密钥来源取、没取到的：ssh 只会说登录被拒绝
    let told = askpass::told(&tail).filter(|_| ssh::refuses(&tail));
    let login_hint = |stderr: &str, timed_out: bool| match told {
        Some(why) => why,
        None => login_hint(stderr, timed_out),
    };
    // 首次连接时 ssh 说的「已把主机记进 known_hosts」不是问题，不放进报错
    let mut stderr = tail
        .lines()
        .filter(|line| !line.starts_with("Warning: Permanently added"))
        .filter(|line| !line.starts_with(askpass::SAID))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string();
    let forward_failed = stderr.contains("open failed") || stderr.contains("forwarding failed");
    let trouble = trouble(
        jumps.len(),
        log.authenticated.load(Ordering::SeqCst),
        *log.failed_hop.locked(),
        forward_failed,
        timed_out,
    );
    if trouble != Trouble::Target {
        // 跳板机那一段断了以后，经它连接的那个 ssh 只会说「对方关了连接」，没有用，不显示
        stderr = stderr
            .lines()
            .filter(|line| !line.contains("Connection closed by"))
            .collect::<Vec<_>>()
            .join("\n");
    }
    let reason = match trouble {
        Trouble::Beyond(_) => String::new(),
        _ => login_hint(&stderr, timed_out).to_string(),
    };
    let mut message = match trouble {
        Trouble::Target => {
            let hint = login_hint(&stderr, timed_out);
            tf!("无法连接 {destination}：{hint}", destination, hint)
        }
        Trouble::Jump(index) => tf!(
            "无法连接跳板机 {name}（{destination}）：{hint}",
            name = jumps[index].name,
            destination = jumps[index].destination,
            hint = login_hint(&stderr, timed_out)
        ),
        Trouble::Beyond(index) => tf!(
            "跳板机 {name} 无法连接 {next}：{hint}。请确认该主机地址可从跳板机访问。",
            name = jumps[index].name,
            next = jumps
                .get(index + 1)
                .map_or(destination, |jump| jump.destination.as_str()),
            hint = forward_hint(&stderr, timed_out)
        ),
    };
    let reason = match reason.is_empty() {
        true => message.clone(),
        false => reason,
    };
    let stderr = without_banner(&stderr);
    if !stderr.is_empty() {
        message.push_str(&tf!("（ssh：{stderr}）", stderr = &stderr));
    }
    if !noise.is_empty() {
        message.push_str(&tf!("（主机输出：{join}）", join = noise.join(" / ")));
    }
    GaveUp {
        message,
        unfetched: told.is_some() && !matches!(trouble, Trouble::Beyond(_)),
        trouble,
        reason,
        ssh: stderr,
    }
}

/// ssh 的大字警告（主机密钥变了那一种）四周围着一圈 `@`：去掉这一圈，只留里面的字。
fn without_banner(stderr: &str) -> String {
    stderr
        .lines()
        .map(|line| line.trim().trim_matches('@').trim())
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// 连不上、登录不了一台主机的原因。
fn login_hint(stderr: &str, timed_out: bool) -> &'static str {
    if stderr.contains("Too many authentication failures") {
        tr("登录被拒绝：尝试的密钥过多。请在主机设置中指定私钥文件。")
    } else if ssh::refuses(stderr) {
        tr("登录被拒绝：密钥或密码错误，或已取消输入")
    } else if stderr.contains("Could not resolve hostname") {
        tr("无法解析主机名")
    } else if timed_out || stderr.contains("timed out") {
        tr("连接超时")
    } else if stderr.contains("Connection refused") {
        tr("连接被拒绝。请检查 SSH 服务和端口。")
    } else if stderr.contains("REMOTE HOST IDENTIFICATION HAS CHANGED") {
        tr("主机密钥与 known_hosts 不符。请在终端用 ssh 核对。")
    } else if stderr.contains("Host key verification failed") {
        // 没见过的主机：确认框里点了取消，或者这次连接不许问人
        tr("主机密钥未受信任")
    } else {
        tr("连接失败")
    }
}

/// 跳板机转接不到下一台的原因。
fn forward_hint(stderr: &str, timed_out: bool) -> &'static str {
    if stderr.contains("administratively prohibited") {
        tr("跳板机不允许转发连接")
    } else if stderr.contains("Connection refused") {
        tr("连接被拒绝")
    } else if stderr.contains("not known") || stderr.contains("resolution") {
        tr("无法解析主机名")
    } else if stderr.contains("No route to host") || stderr.contains("unreachable") {
        tr("网络不可达")
    } else if timed_out || stderr.contains("timed out") {
        tr("连接超时")
    } else {
        tr("连接失败")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn details(err: &anyhow::Error) -> DialFailure {
        DialFailure::of(err).expect("登录阶段的失败带着细节")
    }

    #[test]
    fn 报错来得晚也等它收齐() {
        /// 过一会才说话的标准错误
        struct Late(Option<&'static [u8]>);
        impl Read for Late {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let Some(said) = self.0.take() else {
                    return Ok(0);
                };
                std::thread::sleep(Duration::from_millis(200));
                buf[..said.len()].copy_from_slice(said);
                Ok(said.len())
            }
        }
        let log = collect_stderr(Late(Some(b"u@h: Permission denied (password).\n")));
        let failure = connect_error("u@h", &log, &[], &[], false);
        assert!(details(&failed(&log, failure)).denied);
    }

    #[test]
    fn 要人来处理的登录失败() {
        let failure = |ssh: &str| {
            let log = StderrLog::default();
            for line in ssh.lines() {
                log.line(line);
            }
            details(&failed(&log, connect_error("u@h", &log, &[], &[], false)))
        };
        let denied = failure("user@host: Permission denied (publickey).");
        assert!(denied.denied && denied.needs_user());
        assert_eq!(denied.at, FailedAt::Login);
        let changed =
            "WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!\nHost key verification failed.";
        assert!(failure(changed).needs_user());
        assert!(failure("Host key verification failed.").needs_user());
        // 断网时的这些过一会儿再试就好
        for ssh in [
            "Connection timed out during banner exchange",
            "ssh: Could not resolve hostname example.com: No such host is known.",
            "connect to host 10.0.0.1 port 22: Network is unreachable",
            "connect to host 10.0.0.1 port 22: Connection refused",
        ] {
            let failure = failure(ssh);
            assert!(!failure.needs_user() && !failure.denied, "{ssh}");
        }
        // 试的密钥太多、主机直接断开（不说 Permission denied）：也是登录被拒绝，不再试
        let many = "Received disconnect from 10.0.0.1 port 22:2: Too many authentication failures";
        assert!(ssh::refuses(many));
        assert!(ssh::refuses("user@host: Permission denied (publickey)."));
        assert!(ssh::refuses("No more authentication methods to try."));
        assert!(!ssh::refuses("Connection timed out during banner exchange"));
        assert_ne!(
            login_hint(many, false),
            login_hint("Permission denied", false)
        );
    }

    #[test]
    fn 主机密钥的两种报错分得开_警告四周的一圈去掉() {
        let changed = [
            "@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@",
            "@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @",
            "@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@",
            "IT IS POSSIBLE THAT SOMEONE IS DOING SOMETHING NASTY!",
            "Host key verification failed.",
        ]
        .join("\r\n");
        assert!(login_hint(&changed, false).contains("known_hosts"));
        // 没见过的主机：确认框里点了取消，或者这次连接不许问人
        let untrusted = "Host key verification failed.";
        assert_eq!(login_hint(untrusted, false), tr("主机密钥未受信任"));
        assert_eq!(
            without_banner(&changed).lines().collect::<Vec<_>>(),
            [
                "WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!",
                "IT IS POSSIBLE THAT SOMEONE IS DOING SOMETHING NASTY!",
                "Host key verification failed.",
            ]
        );
        // 别的报错里的 @ 不动
        assert_eq!(
            without_banner("user@host: Permission denied"),
            "user@host: Permission denied"
        );
    }

    #[test]
    fn 看得出是哪一段连不上() {
        use Trouble::*;
        // 没有跳板机：都是目标主机的事
        assert_eq!(trouble(0, 0, None, false, false), Target);
        // 一台跳板机：它自己连不上、登录不了
        assert_eq!(trouble(1, 0, Some(0), false, false), Jump(0));
        // 登录上了，转接不到目标
        assert_eq!(trouble(1, 1, Some(0), true, false), Beyond(0));
        // 登录上了，目标主机拒绝登录；跳板机的 ssh 跟着结束不算它的错
        assert_eq!(trouble(1, 1, Some(0), false, false), Target);
        assert_eq!(trouble(1, 1, None, false, false), Target);
        // 都登录上了以后出的事（比如 kuaid 起不来）
        assert_eq!(trouble(1, 2, Some(0), false, false), Target);
        // 超时：跳板机登录上了，目标一直没接通；一台都没登录上
        assert_eq!(trouble(1, 1, None, false, true), Beyond(0));
        assert_eq!(trouble(1, 0, None, false, true), Jump(0));
        // 两台：第二台登录不了；第一台转接不到第二台
        assert_eq!(trouble(2, 1, Some(1), false, false), Jump(1));
        assert_eq!(trouble(2, 1, Some(0), true, false), Beyond(0));
        assert_eq!(trouble(2, 2, Some(1), true, false), Beyond(1));
    }

    #[test]
    fn 标准错误里的进度和标记不算报错() {
        let log = StderrLog::default();
        for line in [
            "Authenticated to 203.0.113.10 ([203.0.113.10]:22) using \"publickey\".\r",
            "channel 0: open failed: connect failed: Connection refused\r",
            "stdio forwarding failed\r",
            "KUAI-HOP-FAILED 0",
            "KUAI-HOP-FAILED 1",
            "kex_exchange_identification: Connection closed by remote host",
            "Connection closed by UNKNOWN port 65535",
            "Transferred: sent 2332, received 2816 bytes, in 0.4 seconds",
        ] {
            log.line(line);
        }
        assert_eq!(log.authenticated.load(Ordering::SeqCst), 1);
        // 最先失败的那一台
        assert_eq!(*log.failed_hop.locked(), Some(0));
        assert!(log.tail.locked().starts_with(
            "channel 0: open failed: connect failed: Connection refused\nstdio forwarding failed\n"
        ));
        let jumps = [Jump {
            name: "bastion".into(),
            destination: "ops@203.0.113.10".into(),
        }];
        let failure = connect_error("me@10.20.1.15", &log, &[], &jumps, false);
        assert_eq!(failure.trouble, Trouble::Beyond(0));
        assert!(failure.ssh.starts_with("channel 0: open failed"));
        assert!(failure.reason.starts_with("跳板机 bastion 无法连接"));
        assert!(!failure.reason.contains("ssh"));
        assert_eq!(
            failure.message,
            "跳板机 bastion 无法连接 me@10.20.1.15：连接被拒绝。请确认该主机地址可从跳板机访问。\
             （ssh：channel 0: open failed: connect failed: Connection refused\nstdio forwarding failed）"
        );
        let err = failed(&log, failure);
        assert_eq!(details(&err).at, FailedAt::Forward(0));
        assert_eq!(ApiError::code_of(&err), Some(ErrorCode::Failed));
    }

    #[test]
    fn 首次记下主机密钥的那句不算报错() {
        let log = StderrLog::default();
        for line in [
            "Warning: Permanently added '[127.0.0.1]:2232' (RSA) to the list of known hosts.\r",
            "tester@127.0.0.1: Permission denied (publickey).\r",
        ] {
            log.line(line);
        }
        let failure = connect_error("ssh://tester@127.0.0.1:2232", &log, &[], &[], false);
        assert_eq!(failure.trouble, Trouble::Target);
        assert_eq!(
            failure.ssh,
            "tester@127.0.0.1: Permission denied (publickey)."
        );
        assert_eq!(failure.reason, "登录被拒绝：密钥或密码错误，或已取消输入");
        assert!(!failure.message.contains("Permanently added"));
    }
}
