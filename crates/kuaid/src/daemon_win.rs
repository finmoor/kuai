//! Windows 上的常驻进程：听一个命名管道（见 `pipe`），每个连上来的客户端一个线程。
//!
//! 和 Linux 上（`daemon.rs`）做的是同一件事，系统给的东西不一样的地方：
//!
//! - **谁能连**：管道只许本人连、拒绝网络上的连接，名字由账号和 `~/.kuai` 的位置算出来。经 ssh
//!   登录后由转接程序（`kuaid --connect`）接进来，本机的 Kuai 也是启动转接程序来接。
//! - **只跑一个**：独占打开 `kuaid.lock`，开着就是锁着。
//! - **升级**：没有 `exec`，换不了自己。终端都开在托管进程里（`term::host`），升级时先让它们停止
//!   发输出、把每个终端的屏幕拍进交接文件，再启动新程序、自己退出；新程序读交接文件，重新连上
//!   各个托管进程。终端里的程序一直是托管进程的子进程，不受影响。进程号会变。
//!   交接文件的格式只加字段：永远是旧程序写、新程序读。新程序读到交接文件先报到（[`Paths::taken`]），
//!   旧的见了才退出；没报到就没了的（被安全软件拦下、起不来），旧的接着管原来的终端。
//! - **意外退出**：终端还在托管进程里跑。新起来的先认留下的交接文件（报到以后没接成），再照各终端的
//!   说明（`term::card`）一个个接回来，画面从最后存下的那一刻起由托管进程补发。

use crate::sync::LockExt as _;
use fr_core::i18n::tr;
use fr_core::tf;
use std::fs::{File, OpenOptions};
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context as _, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::conn::{self, Control, Shared};
use crate::files;
use crate::term::card::{self, Card};
use crate::term::hosted::{self, Hosted};
use crate::term::{Backend, Ended, Frozen, Pending, Registry, Size};
use fr_core::moment::Moment;
use fr_core::protocol::TermMark;
use fr_core::term_status::Records;

/// 转接程序和常驻进程之间的连接。
pub type Stream = crate::pipe::Pipe;

/// 没有客户端、没有终端会话这么久就退出
const IDLE: Duration = Duration::from_secs(600);
/// 隔这么久看一次要不要退出
const IDLE_CHECK: Duration = Duration::from_secs(5);
/// 隔这么久清一次客户端传上来的过期文件
const SWEEP_EVERY: Duration = Duration::from_secs(3600);
/// 交接文件的格式版本
const HANDOFF_FORMAT: u32 = 1;
/// 有交接文件：多半正在升级，让等着锁的新程序先拿
const HANDOFF_YIELD: Duration = Duration::from_millis(300);
/// 旧程序等新程序报到，最多等这么久。更早的版本不报到：等到了时候它还在跑就算接手了
const TAKE_WAIT: Duration = Duration::from_secs(5);
/// 升级换过来的新程序等旧程序放开锁，最多等这么久
const LOCK_WAIT: Duration = Duration::from_secs(15);
/// 退出前等对话程序、ssh 结束完，最多等这么久（要比 `LOCK_WAIT` 短）
const KILL_WAIT: Duration = Duration::from_secs(5);
/// 连上来以后问版本、换程序这几步，最多等这么久
const GREETING_WAIT: Duration = Duration::from_secs(10);
/// 管道的实例都占着时，最多等这么久
const DIAL_WAIT: Duration = Duration::from_secs(2);

/// `~/.kuai/run` 里的几个文件，和常驻进程听的管道。
pub struct Paths {
    pub run: PathBuf,
    pub pipe: String,
}

impl Paths {
    pub fn new() -> Result<Paths> {
        let root = crate::dirs::kuai_root();
        Ok(Paths {
            pipe: crate::pipe::name(&root)?,
            run: root.join("run"),
        })
    }

    pub fn create(&self) -> Result<()> {
        std::fs::create_dir_all(&self.run)
            .with_context(|| tf!("无法创建 {path}", path = self.run.display()))
    }

    fn lock(&self) -> PathBuf {
        self.run.join("kuaid.lock")
    }

    /// 常驻进程写的日志
    pub fn log(&self) -> PathBuf {
        self.run.join("kuaid.log")
    }

    /// 里面写着常驻进程现在用的是哪个版本目录：清理旧版本时不删它
    fn current(&self) -> PathBuf {
        self.run.join("current")
    }

    fn handoff(&self) -> PathBuf {
        self.run.join("handoff")
    }

    /// 新程序读到交接文件、等着接手了
    fn taken(&self) -> PathBuf {
        self.run.join("handoff.taken")
    }

    /// 退出前删掉只在跑着的时候有用的文件。锁文件和日志留着。
    fn clear(&self) {
        let _ = std::fs::remove_file(self.current());
    }
}

/// 连上常驻进程的管道。没在跑就连不上（`NotFound`）。开头这几步设了读超时（常驻进程万一卡住了），
/// 开始搬字节前由调用方取消。
pub fn dial(paths: &Paths) -> std::io::Result<Stream> {
    let pipe = crate::pipe::connect(&paths.pipe, DIAL_WAIT)?;
    pipe.set_read_timeout(Some(GREETING_WAIT))?;
    Ok(pipe)
}

/// 1.x 的常驻进程听回环端口，端口和口令写在 `kuaid.port` 里（过渡用，只留一版）。
pub mod legacy {
    use std::io::Write as _;
    use std::net::{SocketAddr, TcpStream};

    use serde::Deserialize;

    use super::{GREETING_WAIT, Paths};

    #[derive(Deserialize)]
    struct Port {
        port: u16,
        token: String,
    }

    /// 连上 1.x 的常驻进程、交上口令。没有在跑的是 Err。
    pub fn dial(paths: &Paths) -> std::io::Result<TcpStream> {
        let text = std::fs::read_to_string(paths.run.join("kuaid.port"))?;
        let port: Port = serde_json::from_str(&text).map_err(std::io::Error::other)?;
        let address = SocketAddr::from(([127, 0, 0, 1], port.port));
        let mut stream = TcpStream::connect_timeout(&address, std::time::Duration::from_secs(2))?;
        stream.set_read_timeout(Some(GREETING_WAIT))?;
        stream.write_all(format!("KUAID {}\n", port.token).as_bytes())?;
        Ok(stream)
    }
}

/// 交接文件开头的那一行 JSON；后面依次跟着每个会话还原屏幕用的字节。
#[derive(Serialize, Deserialize, Default)]
struct Handoff {
    format: u32,
    /// 连各个托管进程要交的口令
    #[serde(default)]
    host_token: String,
    /// 下一个终端会话的编号
    #[serde(default)]
    next_term: u64,
    /// 休眠的会话里正在恢复、没接上的
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pending: Vec<Pending>,
    /// 占用的走势
    #[serde(default)]
    past: crate::system::past::Past,
    #[serde(default)]
    sessions: Vec<HandoffSession>,
}

#[derive(Serialize, Deserialize, Default)]
struct HandoffSession {
    id: String,
    #[serde(default)]
    key: String,
    #[serde(default)]
    cwd: String,
    #[serde(default)]
    created: u64,
    cols: u16,
    rows: u16,
    /// 托管进程听的端口和 shell 的进程号；程序已经结束的是 -1
    #[serde(default = "minus_one")]
    port: i32,
    #[serde(default = "minus_one")]
    pid: i32,
    /// 程序已经结束
    #[serde(default)]
    exited: bool,
    #[serde(default)]
    exit: Option<i32>,
    /// 还原屏幕用的字节有多长
    #[serde(default)]
    dump: u64,
    /// 发出去的消息
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    marks: Vec<TermMark>,
    /// 几个时刻（见 `term::Frozen`）：没有过的没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    changed_at: Option<Moment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    work_at: Option<Moment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    viewed_at: Option<Moment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stirred_at: Option<Moment>,
    /// 程序往终端报的（见 `term::Frozen`）
    #[serde(default, skip_serializing_if = "Records::is_empty")]
    told: Records,
    /// 更早的程序写的是多久以前（毫秒）
    #[serde(flatten, skip_serializing)]
    ago: crate::term::FrozenAgo,
    /// 连着的对话（见 `term::Frozen`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    talk: Option<serde_json::Value>,
    /// 替人起的程序起到哪一步了
    #[serde(default, skip_serializing_if = "Option::is_none")]
    start: Option<crate::term::Started>,
    /// 是一条 SSH 连接：连到哪一步了
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ssh: Option<crate::sshx::Kept>,
    /// 还没看过生效了没有的权限模式（见 `term::Frozen`）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    mode: String,
    /// 手机看着时改之前的列数、行数（见 `term::Frozen`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    held: Option<(u16, u16)>,
    /// 画到第几个字节的输出（见 `term::Frozen`）
    #[serde(default)]
    fed: u64,
}

fn minus_one() -> i32 {
    -1
}

struct Daemon {
    paths: Paths,
    host_token: String,
    upgrading: AtomicBool,
}

impl Daemon {
    /// 启动新程序，等它报到。
    fn hand_over(&self, exe: &Path, handoff: &Path) -> Result<()> {
        let taken = self.paths.taken();
        let _ = std::fs::remove_file(&taken);
        let state = handoff.to_string_lossy();
        let since = SystemTime::now();
        // 运行着 Kuai 就请它来起：新的常驻进程落在桌面上（原来在会话 0 的就此搬过去）
        if crate::win::ask_kuai(&self.paths.run, exe, Some(&state)) {
            log("Asked Kuai to launch the new executable");
            if wait_taken(&taken, || crate::term::started_after(exe, since)) {
                return Ok(());
            }
            log("The executable launched by Kuai did not take over, starting it directly");
        }
        let mut child = crate::win::spawn_detached(exe, &["--daemon", "--resume", &state])
            .with_context(|| tf!("无法启动 {program}", program = exe.display()))?;
        let alive = || !matches!(child.try_wait(), Ok(Some(())));
        if !wait_taken(&taken, alive) {
            bail!(tr("新版本的 kuaid 启动后退出，仍使用原来的版本"));
        }
        Ok(())
    }
}

/// 等新程序报到；到了时候没报到的，看它还在不在跑（`alive`）。
fn wait_taken(taken: &Path, mut alive: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + TAKE_WAIT;
    // 刚起的进程可能还看不到：头一秒不看
    let sure = Instant::now() + Duration::from_secs(1);
    loop {
        if taken.exists() {
            return true;
        }
        let now = Instant::now();
        if now >= sure && !alive() {
            // 退出前可能刚报到
            return taken.exists();
        }
        if now >= deadline {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

impl Control for Daemon {
    fn upgrade(&self, shared: &Shared, exe: &str) -> anyhow::Error {
        let exe = Path::new(exe);
        let ours = exe.is_absolute()
            && exe
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("kuaid.exe"))
            && exe.is_file();
        if !ours {
            return anyhow!(tf!("{path} 不是 kuaid 程序", path = exe.display()));
        }
        if self.upgrading.swap(true, Ordering::AcqRel) {
            // 几条连接一起到、都来请它换的，后来的等着：换成了连接跟着断开，重连接到新的；现在就回，它们会接回这个
            while self.upgrading.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(20));
            }
            return anyhow!(tr("更新失败"));
        }
        log(&format!("Upgrading to {}", exe.display()));
        if let Err(err) = shared.drain_writes() {
            self.upgrading.store(false, Ordering::Release);
            log(&format!("Upgrade failed: {err:#}"));
            return err;
        }
        shared.kill_git();
        // 定时任务的步骤停手，新程序接着做
        shared.tasks.halt();
        shared.terms.close_views();
        // 从这里起托管进程不再发输出：程序写的东西留在它们手里，新程序连上去接着收。有一个没
        // 确认停下就不换：交接出去的屏幕会缺一段
        if !shared.terms.pause_all() {
            shared.terms.release_opens();
            shared.tasks.go();
            shared.operations.reopen();
            self.upgrading.store(false, Ordering::Release);
            log("Upgrade failed: terminal host did not acknowledge pause");
            return anyhow!(tr("无法更新：终端托管进程未确认暂停"));
        }
        let (next_term, frozen) = shared.terms.freeze();
        let pending = shared.terms.pending();
        let path = self.paths.handoff();
        let written = write_handoff(&path, &self.host_token, next_term, pending, &frozen);
        let started = written.and_then(|()| self.hand_over(exe, &path));
        match started {
            Ok(()) => {
                // 转发用的 ssh 也结束（不然占着端口），新程序照存着的再起
                shared.forwards.stop_all();
                shared.hosts.stop_all();
                shared.native.stop_plugins();
                // 结束是另起线程做的：不等它们做完就退出，程序会留下来接着跑
                fr_core::exec::wait_kills(KILL_WAIT);
                crate::tray::stop();
                // 新程序在等我们放开锁；连着的客户端跟着断开，自己重连
                log("New executable started, exiting");
                std::process::exit(0);
            }
            Err(failed) => {
                let _ = std::fs::remove_file(&path);
                shared.terms.resume_all();
                shared.terms.release_opens();
                shared.tasks.go();
                shared.operations.reopen();
                self.upgrading.store(false, Ordering::Release);
                log(&format!("Upgrade failed: {failed:#}"));
                failed
            }
        }
    }

    fn shutdown(&self, shared: &Shared) -> ! {
        log("Shutdown requested");
        crate::tray::stop();
        shared.terms.names().freeze();
        // 定时任务还开着的几次运行先存下最后的画面
        let cleanups = shared.tasks.stopping(shared);
        // 要用连着的对话，先于停插件
        shared.archive.stop_all(shared);
        shared.native.stop_runners(Duration::from_secs(8));
        shared.native.stop_all();
        shared.forwards.stop_all();
        shared.hosts.stop_all();
        // 等终端里的程序退出，不理的等它被强杀
        shared.terms.close_all(Duration::from_secs(3));
        crate::tasks::Tasks::wait_cleanups(cleanups, Duration::from_secs(5));
        fr_core::exec::wait_kills(KILL_WAIT);
        self.paths.clear();
        log("Exiting");
        std::process::exit(0);
    }

    fn auth_sock(&self, path: &str) -> Option<String> {
        Some(path.to_string())
    }
}

/// `kuaid --spawn-daemon`：用这个程序再起一个常驻进程（`args` 是给它的参数），自己马上退出。
pub fn spawn(args: &[&str]) -> Result<()> {
    let exe = crate::exe().context(tr("无法确定 kuaid 路径"))?;
    crate::win::spawn_detached(&exe, args)
        .map(drop)
        .context(tr("无法启动常驻进程"))
}

/// 常驻进程的入口。`resume` 是交接文件：有的话是升级换过来的，接着管原来的终端。
pub fn run(resume: Option<&str>) -> Result<()> {
    // 这些是拉起我们的那条 ssh 连接留下的，连接一断就不对了
    // SAFETY: 这时还没有开别的线程
    unsafe {
        for key in ["SSH_AUTH_SOCK", "SSH_CLIENT", "SSH_CONNECTION", "SSH_TTY"] {
            std::env::remove_var(key);
        }
    }
    let paths = Paths::new()?;
    paths.create()?;
    // 启动时没有继承到标准输出：日志自己接
    crate::win::log_to(&paths.log());
    crate::logfile::keep(paths.log());
    // 不占着拉起我们时所在的目录（Windows 上被占着的目录删不掉）
    let _ = std::env::set_current_dir(crate::dirs::home_dir());

    let (lock, handoff) = match resume {
        Some(state) => {
            let state = Path::new(state);
            // 读到了才报到：旧程序见了就退出
            let read = read_handoff(state)?;
            let _ = std::fs::write(paths.taken(), std::process::id().to_string());
            let lock = wait_lock(&paths)?;
            // 等锁的时候别的常驻进程先接了手：交接的那些不作数了，照说明接
            let ours = state.is_file();
            let _ = std::fs::remove_file(state);
            (lock, ours.then_some(read))
        }
        None => {
            if paths.handoff().is_file() {
                std::thread::sleep(HANDOFF_YIELD);
            }
            let Some(lock) = try_lock(&paths) else {
                // 已经有一个在跑了
                return Ok(());
            };
            (lock, left_behind(&paths.handoff()))
        }
    };
    let _ = std::fs::remove_file(paths.taken());
    crate::closed::clear();
    // 上一个常驻进程意外退出了：终端还在跑，照说明接
    let cards = card::collect(&card::dir());
    // 1.x 听端口时留下的（过渡用，只留一版）
    let _ = std::fs::remove_file(paths.run.join("kuaid.port"));
    let host_token = match &handoff {
        Some((handoff, _)) if !handoff.host_token.is_empty() => handoff.host_token.clone(),
        // 接回来的和新开的用同一个口令：下次升级只交一个过去
        _ => (cards.iter().map(|card| card.token.clone()))
            .find(|token| !token.is_empty())
            .unwrap_or_else(fr_core::askpass::random_token),
    };
    let terms = Registry::new(hosted::spawner(host_token.clone()));
    let adopted = match handoff {
        Some((handoff, dumps)) => adopt(&terms, handoff, dumps, &host_token),
        None => 0,
    };
    let adopted = adopted + recover(&terms, cards);

    let mut listener = crate::pipe::Listener::bind(&paths.pipe).context("无法打开本机通道")?;
    let build = crate::build();
    let _ = std::fs::write(paths.current(), &build);
    let linked = crate::exe().map_err(anyhow::Error::from);
    if let Err(err) = linked.and_then(|exe| crate::entry::link(&exe)) {
        log(&format!("Could not update the stable entry point: {err:#}"));
    }
    // 改了 PATH 要通知各程序，有窗口卡着时会等一会儿：不耽误启动
    std::thread::spawn(|| {
        if let Err(err) = crate::entry::publish() {
            log(&format!("Could not add kuai to PATH: {err:#}"));
        }
    });
    log(&format!(
        "{}: kuaid {} {build}, PID {}, adopted {adopted} terminals, using {} ConPTY",
        if resume.is_some() {
            "Upgrade complete"
        } else {
            "Startup"
        },
        crate::VERSION,
        std::process::id(),
        if crate::term::conpty::uses_bundled() {
            "bundled"
        } else {
            "system"
        },
    ));

    let daemon = Daemon {
        paths: Paths::new()?,
        host_token,
        upgrading: AtomicBool::new(false),
    };
    let shared = Shared::new(terms, Some(Box::new(daemon)), build);
    // 休眠的会话都读回来了，定时任务才看时间：它靠登记表认「继续对话」的会话还在不在
    shared.start_archive();
    crate::tasks::Tasks::start(&shared);
    crate::awake::Awake::start(&shared);
    crate::doze::start_idle(&shared);
    crate::go_on::start(&shared);
    crate::plugin_auto::start(&shared);
    crate::mail::start(&shared);
    // 开着开机时启动的话，改成启动这一版
    crate::autostart::refresh();
    shared.start_askpass(&paths.run);
    crate::replica::start(&shared);
    crate::sources::start(&shared);
    crate::warm::start(&shared);
    crate::services::start(&shared);
    crate::system::past::start();
    // 存着「开着」的端口转发起来（要密码的用存着的，不问人）
    shared.sync_forwards(None);
    crate::web::Web::apply(&shared);
    crate::tray::start(&shared);

    let for_idle = shared.clone();
    let idle_paths = Paths::new()?;
    std::thread::Builder::new()
        .name("kuaid-idle".into())
        .spawn(move || {
            // 一启动先清一次：上次退出以后过期的
            let mut swept: Option<Instant> = None;
            loop {
                if swept.is_none_or(|at| at.elapsed() >= SWEEP_EVERY) {
                    files::sweep(&for_idle.drop_dir);
                    swept = Some(Instant::now());
                }
                std::thread::sleep(IDLE_CHECK);
                for_idle.terms.sweep();
                if for_idle.idle_for() >= IDLE {
                    for_idle.native.stop_all();
                    for_idle.forwards.stop_all();
                    for_idle.hosts.stop_all();
                    fr_core::exec::wait_kills(KILL_WAIT);
                    idle_paths.clear();
                    log("Idle timeout, exiting");
                    std::process::exit(0);
                }
            }
        })?;

    // 锁跟着这个句柄，留到进程结束
    std::mem::forget(lock);
    loop {
        let stream = match listener.accept() {
            Ok(stream) => stream,
            Err(err) => {
                log(&format!("Could not accept new connection: {err}"));
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
        };
        let shared = shared.clone();
        let spawned = std::thread::Builder::new()
            .name("kuaid-conn".into())
            .spawn(move || {
                match stream
                    .try_clone()
                    .and_then(|reader| Ok((reader, stream.try_clone()?)))
                {
                    Ok((reader, closer)) => {
                        // 对方是不是提权的进程：读到它发的东西以后才问得出（见 `logon`）
                        let peer = closer.try_clone().ok().map(|pipe| {
                            let interactive = pipe.client_interactive();
                            let pid = pipe.client_pid();
                            let pipe = std::sync::Mutex::new(pipe);
                            conn::Peer {
                                elevated: Box::new(move || pipe.locked().client_elevated()),
                                interactive,
                                pid,
                            }
                        });
                        // 挂断：两头都读到结尾
                        let closer = std::sync::Mutex::new(closer);
                        let hangup = move || {
                            let _ = closer.locked().shutdown(std::net::Shutdown::Both);
                        };
                        conn::serve_peer(&shared, reader, stream, hangup, peer)
                    }
                    Err(err) => log(&format!("New connection unusable: {err}")),
                }
            });
        if let Err(err) = spawned {
            log(&format!("Could not start thread: {err}"));
        }
    }
}

/// 独占打开锁文件：开着就是锁着，进程一结束系统自己放开。已经被别的常驻进程拿着时返回 None。
fn try_lock(paths: &Paths) -> Option<File> {
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .share_mode(0)
        .open(paths.lock())
        .ok()
}

/// 升级换过来的：等旧程序退出、放开锁。
fn wait_lock(paths: &Paths) -> Result<File> {
    let deadline = Instant::now() + LOCK_WAIT;
    loop {
        if let Some(lock) = try_lock(paths) {
            return Ok(lock);
        }
        if Instant::now() >= deadline {
            bail!("上一个常驻进程没有退出");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// 新程序报到以后没接成（没等到锁、崩了），留下的交接文件：里面有终端还在跑的，照它接；都没了的是很久
/// 以前的，不要。读完就删。
fn left_behind(path: &Path) -> Option<(Handoff, Vec<Vec<u8>>)> {
    let at = std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok();
    let read = at.and_then(|at| {
        let read = read_handoff(path)
            .inspect_err(|err| {
                log(&format!(
                    "Could not use the previous upgrade's handoff file: {err:#}"
                ))
            })
            .ok()?;
        // 进程号可能被别的进程用了：比交接文件晚启动的不是
        let at = at.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_millis() as u64;
        let running = |session: &HandoffSession| {
            !session.exited
                && u32::try_from(session.pid)
                    .ok()
                    .and_then(crate::term::process_started)
                    .is_some_and(|started| started <= at)
        };
        read.0.sessions.iter().any(running).then_some(read)
    });
    let _ = std::fs::remove_file(path);
    if read.is_some() {
        log("Previous upgrade incomplete, adopting terminals from the handoff file");
    }
    read
}

fn write_handoff(
    path: &Path,
    host_token: &str,
    next_term: u64,
    pending: Vec<Pending>,
    frozen: &[Frozen],
) -> Result<()> {
    let handoff = Handoff {
        format: HANDOFF_FORMAT,
        host_token: host_token.to_string(),
        next_term,
        pending,
        past: crate::system::past::give(),
        sessions: frozen
            .iter()
            .map(|f| HandoffSession {
                id: f.id.clone(),
                key: f.key.clone(),
                cwd: f.cwd.clone(),
                created: f.created,
                cols: f.size.cols,
                rows: f.size.rows,
                port: f.handle.map_or(-1, |(port, _)| port),
                pid: f.handle.map_or(-1, |(_, pid)| pid),
                exited: f.exit.is_some(),
                exit: f.exit.flatten(),
                dump: f.dump.len() as u64,
                marks: f.marks.clone(),
                changed_at: f.changed,
                work_at: f.work,
                told: f.told.clone(),
                viewed_at: f.viewed,
                stirred_at: f.stirred,
                ago: Default::default(),
                talk: f.talk.clone(),
                start: f.start.clone(),
                ssh: f.ssh.clone(),
                mode: f.mode.clone(),
                held: f.held.map(|size| (size.cols, size.rows)),
                fed: f.fed,
            })
            .collect(),
    };
    // 里面有屏幕上的内容和连托管进程的口令：放在用户自己的目录下，新程序读完就删
    let mut file =
        File::create(path).with_context(|| tf!("无法写入 {path}", path = path.display()))?;
    serde_json::to_writer(&mut file, &handoff)?;
    file.write_all(b"\n")?;
    for f in frozen {
        file.write_all(&f.dump)?;
    }
    file.sync_all()?;
    Ok(())
}

/// 读交接文件：开头那一行，和每个会话还原屏幕用的字节。
fn read_handoff(path: &Path) -> Result<(Handoff, Vec<Vec<u8>>)> {
    let file = File::open(path).with_context(|| format!("无法读取 {}", path.display()))?;
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let handoff: Handoff = serde_json::from_str(&line).context("交接文件格式错误")?;
    if handoff.format == 0 {
        bail!("交接文件不完整");
    }
    let mut dumps = Vec::new();
    for session in &handoff.sessions {
        let mut dump = vec![0u8; session.dump as usize];
        reader
            .read_exact(&mut dump)
            .context("交接文件中的屏幕内容不完整")?;
        dumps.push(dump);
    }
    Ok((handoff, dumps))
}

/// 把上一个程序留下的终端会话接过来。返回接过来几个。
fn adopt(terms: &Registry, handoff: Handoff, dumps: Vec<Vec<u8>>, host_token: &str) -> usize {
    terms.set_next(handoff.next_term);
    terms.set_pending(handoff.pending);
    crate::system::past::take(handoff.past);
    let mut adopted = 0;
    let cards = card::dir();
    for (session, dump) in handoff.sessions.into_iter().zip(dumps) {
        let exit = session.exited.then_some(session.exit);
        let backend: Box<dyn Backend> = if exit.is_some() {
            Box::new(Ended)
        } else {
            // 托管进程拿着 shell 的句柄，shell 刚退出的也查得到：查不到就是两个都没了
            if crate::term::process_started(session.pid as u32).is_none() {
                log(&format!(
                    "Terminal {} no longer exists, skipping adoption",
                    session.id
                ));
                continue;
            }
            match Hosted::adopt(session.port, session.pid, host_token) {
                Ok(hosted) => {
                    let (pid, port) = (session.pid as u32, session.port as u16);
                    // 更早的版本开的终端没有说明
                    if session.ssh.is_none() && !card::path(&cards, pid).is_file() {
                        let card = Card {
                            id: session.id.clone(),
                            key: session.key.clone(),
                            cwd: session.cwd.clone(),
                            created: session.created,
                            pid,
                            started: 0,
                            port,
                            token: host_token.to_string(),
                            rewind: false,
                        };
                        if let Err(err) = card::write(&cards, card) {
                            log(&format!(
                                "Missing handoff details for terminal {}: {err:#}",
                                session.id
                            ));
                        }
                    }
                    Box::new(hosted)
                }
                Err(err) => {
                    log(&format!("Could not adopt terminal {}: {err:#}", session.id));
                    continue;
                }
            }
        };
        terms.adopt(
            Frozen {
                id: session.id,
                key: session.key,
                cwd: session.cwd,
                created: session.created,
                size: Size::new(session.cols, session.rows),
                handle: None,
                exit,
                dump,
                marks: session.marks,
                changed: session.changed_at.or(session.ago.changed()),
                work: session.work_at.or(session.ago.work()),
                told: session.told,
                viewed: session.viewed_at.or(session.ago.viewed()),
                stirred: session.stirred_at,
                talk: session.talk,
                start: session.start,
                ssh: session.ssh,
                mode: session.mode,
                held: session.held.map(|(cols, rows)| Size::new(cols, rows)),
                fed: session.fed,
                again: 0,
            },
            backend,
        );
        adopted += 1;
    }
    adopted
}

/// 上一个常驻进程意外退出了：照说明把还在跑、没接过来的终端接回来，返回接回了几个。
///
/// 画面从最后存下的那份（见 `archive::Archive`）接着画：托管进程从那一刻起补发输出，一个字不差。没有存下、
/// 留着的输出不够了，从能补的那里画起，前面写一行说明，再让程序重画一遍。
fn recover(terms: &Registry, cards: Vec<Card>) -> usize {
    let mut recovered = 0;
    let mut next = 0;
    for card in cards {
        next = next.max(card::number(&card.id).map_or(0, |n| n + 1));
        if terms.get(&card.id).is_some() {
            continue;
        }
        let saved = crate::archive::last_picture(&card.id, card.created);
        let from = saved.as_ref().map_or(0, |saved| saved.fed);
        let (hosted, rewound) = match Hosted::recover(&card, from) {
            Ok(connected) => connected,
            Err(err) => {
                log(&format!(
                    "Could not reattach to terminal {}: {err:#}",
                    card.id
                ));
                card::forget(&card::dir(), card.pid);
                continue;
            }
        };
        // 补得上存下的那份；一开始就没存过、从头补的也算
        let whole = rewound.is_some_and(|rewound| rewound.from == from);
        let picture = saved.filter(|_| whole);
        let size = rewound
            .map(|rewound| Size::new(rewound.cols, rewound.rows))
            .or(picture.as_ref().map(|saved| saved.size))
            .unwrap_or_else(|| Size::new(80, 24));
        let dump = match (&picture, whole) {
            (Some(saved), _) => saved.at(size),
            (None, true) => Vec::new(),
            (None, false) => format!(
                "\x1b[2m[{}]\x1b[m\r\n",
                tr("kuaid 意外退出过，这个终端已接回；更早的画面没能保留")
            )
            .into_bytes(),
        };
        log(&format!(
            "Reattached to terminal {} (shell PID {}, {})",
            card.id,
            card.pid,
            if whole {
                "complete screen"
            } else {
                "partial screen"
            }
        ));
        terms.adopt(
            Frozen {
                id: card.id.clone(),
                key: card.key,
                cwd: card.cwd,
                created: card.created,
                size,
                handle: None,
                exit: None,
                dump,
                marks: Vec::new(),
                changed: None,
                work: None,
                told: Records::default(),
                viewed: None,
                stirred: None,
                talk: None,
                start: None,
                ssh: None,
                mode: String::new(),
                held: None,
                fed: rewound.map_or(0, |rewound| rewound.from),
                again: rewound.map_or(0, |rewound| rewound.len),
            },
            Box::new(hosted),
        );
        if !whole && let Some(session) = terms.get(&card.id) {
            std::thread::spawn(move || session.redraw());
        }
        recovered += 1;
    }
    terms.set_next(next);
    recovered
}

/// `kuaid --installed`：刚装好这一版时调用，删掉 `~/.kuai/` 下别的版本的目录（名字以数字开头的），
/// 留下自己这一版和常驻进程正在用的那一版。还有程序在用的（上一版留下的终端托管进程）删不掉，
/// 留到下一次。
pub fn clean_old_versions() {
    let root = crate::dirs::kuai_root();
    let mine = crate::build();
    if mine.is_empty() {
        return;
    }
    let current = std::fs::read_to_string(root.join("run").join("current")).unwrap_or_default();
    let Ok(entries) = std::fs::read_dir(&root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let version = name.starts_with(|c: char| c.is_ascii_digit());
        if version && name != mine && name != current.trim() && !unpacking(&entry) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// 别的客户端正在解包的临时目录（`<版本>.tmp.<随机数>`，见 `dial::boot::windows_install_script`）：
/// 一小时内建的留着，放久了的（上传中途断了留下的）才删。
fn unpacking(entry: &std::fs::DirEntry) -> bool {
    let name = entry.file_name().to_string_lossy().into_owned();
    let age = (entry.metadata().and_then(|meta| meta.modified()))
        .ok()
        .and_then(|at| at.elapsed().ok());
    name.contains(".tmp") && age.is_some_and(|age| age < std::time::Duration::from_secs(3600))
}

/// 往日志里写一行（常驻进程的标准错误接在日志文件上）。
pub use crate::logfile::log;

#[cfg(test)]
mod tests {
    use fr_core::term_status::{Report, parse};

    use super::*;

    /// 正报着等人确认。
    fn records() -> Records {
        let mut records = Records::default();
        if let Some(Report::Set(one)) = parse("state=blocked:kind=permission:msg=bHM=") {
            records.set(one);
        }
        assert!(!records.is_empty());
        records
    }

    #[test]
    fn 交接文件新程序读得回来() {
        let dir = std::env::temp_dir().join(format!("kuaid-handoff-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("handoff");
        let frozen = vec![
            Frozen {
                id: "t3".into(),
                key: "c:/repo".into(),
                cwd: "C:/repo".into(),
                created: 1_700_000_000,
                size: Size::new(100, 30),
                handle: Some((50123, 4321)),
                exit: None,
                dump: b"\x1b[mhello".to_vec(),
                marks: vec![TermMark {
                    text: "git status".into(),
                    at: 1_700_000_000_123,
                }],
                changed: Some(Moment::from_unix_ms(1_700_000_050_123)),
                work: Some(Moment::from_unix_ms(1_700_000_040_456)),
                told: records(),
                viewed: Some(Moment::from_unix_ms(1_700_000_060_789)),
                stirred: Some(Moment::from_unix_ms(1_700_000_070_123)),
                talk: Some(serde_json::json!({"agent": "claude", "status": "idle"})),
                start: Some(crate::term::Started {
                    keys: 3,
                    step: serde_json::json!({"text": "第一句"}),
                }),
                ssh: None,
                mode: "plan".into(),
                held: Some(Size::new(150, 40)),
                fed: 1 << 40,
                again: 0,
            },
            Frozen {
                id: "t4".into(),
                key: "c:/other".into(),
                cwd: "C:/other".into(),
                created: 1_700_000_100,
                size: Size::new(80, 24),
                handle: None,
                exit: Some(Some(2)),
                dump: b"bye".to_vec(),
                marks: Vec::new(),
                changed: None,
                work: None,
                told: Records::default(),
                viewed: None,
                stirred: None,
                talk: None,
                start: None,
                ssh: None,
                mode: String::new(),
                held: None,
                fed: 0,
                again: 0,
            },
        ];
        write_handoff(&path, "secret", 7, Vec::new(), &frozen).unwrap();
        let (handoff, dumps) = read_handoff(&path).unwrap();
        assert_eq!((handoff.format, handoff.next_term), (1, 7));
        assert_eq!(handoff.host_token, "secret");
        let [live, ended] = handoff.sessions.as_slice() else {
            panic!("应该有两个会话");
        };
        assert_eq!((live.port, live.pid, live.exited), (50123, 4321, false));
        assert_eq!((live.cols, live.rows), (100, 30));
        assert_eq!(live.marks, frozen[0].marks, "发出去的消息带过去");
        assert_eq!(live.start, frozen[0].start, "起到哪一步带过去");
        assert_eq!(
            (live.changed_at, live.work_at, live.viewed_at),
            (frozen[0].changed, frozen[0].work, frozen[0].viewed),
            "屏幕变、干活、有人看的时刻带过去"
        );
        assert_eq!(live.stirred_at, frozen[0].stirred, "有动静的时刻带过去");
        assert_eq!(live.told, frozen[0].told, "程序往终端报的带过去");
        assert_eq!(live.mode, "plan");
        assert_eq!(live.held, Some((150, 40)), "手机看之前的大小带过去");
        assert_eq!(live.fed, 1 << 40, "画到第几个字节带过去");
        assert_eq!((ended.port, ended.exited, ended.exit), (-1, true, Some(2)));
        assert_eq!(
            (ended.changed_at, ended.work_at, ended.viewed_at),
            (None, None, None)
        );
        assert!(ended.ago.work().is_none());
        // 更早的程序写的是多久以前；再早的不知道干没干过，当最后一次变化就是
        let old = |more: &str| -> HandoffSession {
            let text = format!(r#"{{"id":"t1","cols":80,"rows":24,"quiet_ms":30000{more}}}"#);
            serde_json::from_str(&text).unwrap()
        };
        let secs = |at: Option<Moment>| at.map(|at| at.elapsed().as_secs());
        let known = old(r#","work_ms":60000,"work_known":true,"viewed_ms":5000"#);
        assert_eq!(secs(known.ago.changed()), Some(30));
        assert_eq!(secs(known.ago.work()), Some(60));
        assert_eq!(secs(known.ago.viewed()), Some(5));
        assert!(old(r#","work_known":true"#).ago.work().is_none());
        assert_eq!(secs(old("").ago.work()), Some(30));
        assert_eq!(dumps, [b"\x1b[mhello".to_vec(), b"bye".to_vec()]);
        // 以后的版本多写了字段、少写了后加的字段，都读得了
        let future =
            r#"{"format":2,"added":true,"sessions":[{"id":"t1","cols":80,"rows":24,"x":1}]}"#;
        let handoff: Handoff = serde_json::from_str(future).unwrap();
        assert_eq!(handoff.sessions[0].port, -1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
