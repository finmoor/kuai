//! 常驻进程：听 `~/.kuai/run/kuaid.sock`，每个连上来的客户端一个线程。
//!
//! 同一个账号下只跑一个（靠 `kuaid.lock` 上的文件锁）。不开网络端口：套接字文件只有本人能连
//! （目录 0700，连上来的再核一遍是不是本人），客户端经 ssh 登录后由转接程序（`kuaid --connect`）
//! 接进来。客户端都断开、终端会话也都没了、
//! 也没有启用的定时任务，过 [`IDLE`] 这么久自己退出。服务器重启后，开了开机时启动的由 crontab
//! 拉起（`autostart.rs`），没开的等下次有客户端连接时再由转接程序拉起。
//!
//! 升级：新版本的转接程序发现常驻进程比自己旧，就让它原地换成新程序（`exec`）。进程号不变，
//! 终端里的 shell 还是它的子进程，伪终端、监听的套接字、文件锁这几个文件描述符留着不关，
//! 每个终端的屏幕拍下来写进一个交接文件，新程序读了接着管。连着的客户端会断开，自己重连。
//! 交接文件的格式只加字段：永远是旧程序写、新程序读。

use fr_core::i18n::tr;
use fr_core::tf;
use std::fs::{File, OpenOptions};
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd as _, RawFd};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::conn::{self, Control, Shared};
use crate::files;
use crate::term::keep;
use crate::term::pty::{self, Pty};
use crate::term::{Backend, Ended, Frozen, Pending, Registry, Size};
use fr_core::moment::Moment;
use fr_core::protocol::TermMark;
use fr_core::term_status::Records;

/// 没有客户端、没有终端会话这么久就退出
const IDLE: Duration = Duration::from_secs(600);
/// 隔这么久看一次要不要退出
const IDLE_CHECK: Duration = Duration::from_secs(5);
/// 隔这么久清一次客户端传上来的过期文件
const SWEEP_EVERY: Duration = Duration::from_secs(3600);
/// 交接文件的格式版本
const HANDOFF_FORMAT: u32 = 1;

/// 转接程序和常驻进程之间的连接。
pub type Stream = std::os::unix::net::UnixStream;

/// 连上常驻进程的套接字。没在跑就连不上。
pub fn dial(paths: &Paths) -> std::io::Result<Stream> {
    Stream::connect(paths.socket())
}

/// `~/.kuai/run` 里的几个文件。
pub struct Paths {
    pub run: PathBuf,
}

impl Paths {
    pub fn new() -> Result<Paths> {
        if !crate::dirs::isolated() && std::env::var_os("HOME").is_none() {
            bail!(tr("未设置 HOME 环境变量"));
        }
        Ok(Paths {
            run: crate::dirs::kuai_root().join("run"),
        })
    }

    /// 建好运行目录，只有本人能进。
    pub fn create(&self) -> Result<()> {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.run)
            .with_context(|| tf!("无法创建 {path}", path = self.run.display()))?;
        // 已经有的话把权限收紧（目录可能是别的版本建的）
        let _ = std::fs::set_permissions(&self.run, std::fs::Permissions::from_mode(0o700));
        Ok(())
    }

    pub fn socket(&self) -> PathBuf {
        self.run.join("kuaid.sock")
    }

    fn lock(&self) -> PathBuf {
        self.run.join("kuaid.lock")
    }

    /// 常驻进程写的日志
    pub fn log(&self) -> PathBuf {
        self.run.join("kuaid.log")
    }

    /// 里面写着常驻进程现在用的是哪个版本目录：上传新版本时不删它
    fn current(&self) -> PathBuf {
        self.run.join("current")
    }

    fn handoff(&self) -> PathBuf {
        self.run.join("handoff")
    }

    /// 指向最近一条连接转发过来的 ssh-agent 套接字的符号链接
    fn auth_sock(&self) -> PathBuf {
        self.run.join("auth.sock")
    }

    /// 退出前删掉只在跑着的时候有用的文件。锁文件和日志留着。
    fn clear(&self) {
        for path in [
            self.socket(),
            self.current(),
            self.auth_sock(),
            fr_core::askpass::socket_path(&self.run),
        ] {
            let _ = std::fs::remove_file(path);
        }
        // 终端都结束了的话，持有进程看到 shell 没了会删掉自己的文件退出（最多隔一秒）：等它们一会儿，
        // 目录空了一起删掉。还有没结束的终端（不该有）就留着，下一个常驻进程接回去
        let kept = keep::dir(&self.run);
        let deadline = Instant::now() + Duration::from_secs(2);
        while std::fs::read_dir(&kept).is_ok_and(|mut entries| entries.next().is_some())
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = std::fs::remove_dir(&kept);
    }
}

/// 交接文件开头的那一行 JSON；后面依次跟着每个会话还原屏幕用的字节。
#[derive(Serialize, Deserialize, Default)]
struct Handoff {
    format: u32,
    /// 监听套接字的文件描述符
    listener: RawFd,
    /// 文件锁的文件描述符
    lock: RawFd,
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
    /// 伪终端的文件描述符和 shell 的进程号；程序已经结束的是 -1
    #[serde(default = "minus_one")]
    fd: RawFd,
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
}

fn minus_one() -> i32 {
    -1
}

struct Daemon {
    paths: Paths,
    listener: RawFd,
    lock: RawFd,
    upgrading: AtomicBool,
}

impl Control for Daemon {
    fn upgrade(&self, shared: &Shared, exe: &str) -> anyhow::Error {
        let exe = Path::new(exe);
        let ours = exe.is_absolute()
            && exe.file_name().is_some_and(|name| name == "kuaid")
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
        // 从这里起不再读终端的输出：程序写的东西留在伪终端里，新程序接着读
        let gate = pty::freeze();
        let (next_term, frozen) = shared.terms.freeze();
        let pending = shared.terms.pending();
        let mut kept = vec![self.listener, self.lock];
        kept.extend(frozen.iter().filter_map(|f| f.handle.map(|(fd, _)| fd)));
        let path = self.paths.handoff();
        let (listener, lock) = (self.listener, self.lock);
        let failed = match write_handoff(&path, listener, lock, next_term, pending, &frozen) {
            Ok(()) => {
                for fd in &kept {
                    pty::set_cloexec(*fd, false);
                }
                // 转发用的 ssh 也结束（不然占着端口），新程序照存着的再起
                shared.forwards.stop_all();
                shared.hosts.stop_all();
                shared.native.stop_plugins();
                // 成功的话到这里为止，后面是新程序了
                let err = Command::new(exe)
                    .arg("--daemon")
                    .arg("--resume")
                    .arg(&path)
                    .exec();
                for fd in &kept {
                    pty::set_cloexec(*fd, true);
                }
                anyhow!(err).context(tf!("无法启动 {program}", program = exe.display()))
            }
            Err(err) => err,
        };
        let _ = std::fs::remove_file(&path);
        drop(gate);
        shared.native.resume_plugins();
        shared.terms.release_opens();
        shared.tasks.go();
        shared.sync_forwards(None);
        shared.operations.reopen();
        self.upgrading.store(false, Ordering::Release);
        log(&format!("Upgrade failed: {failed:#}"));
        failed
    }

    fn shutdown(&self, shared: &Shared) -> ! {
        log("Shutdown requested");
        shared.terms.names().freeze();
        // 定时任务还开着的几次运行先存下最后的画面
        let cleanups = shared.tasks.stopping(shared);
        // 要用连着的对话，先于停插件
        shared.archive.stop_all(shared);
        shared.native.stop_runners(Duration::from_secs(8));
        shared.native.stop_all();
        shared.forwards.stop_all();
        shared.hosts.stop_all();
        // 等终端里的程序收到挂断退出，不理挂断的等它被强杀
        shared.terms.close_all(Duration::from_secs(3));
        crate::tasks::Tasks::wait_cleanups(cleanups, Duration::from_secs(5));
        self.exit();
    }

    fn auth_sock(&self, path: &str) -> Option<String> {
        // 终端里的 shell 会比这条 ssh 连接活得久：给它一个固定的地址，每次有连接带着转发来就改指过去。
        // 临时链接每次用新名字：几条连接同时来时不会抢同一个名字，有一条建不出来
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let link = self.paths.auth_sock();
        let temp = self
            .paths
            .run
            .join(format!("auth.sock.{}.{n}", std::process::id()));
        let _ = std::fs::remove_file(&temp);
        std::os::unix::fs::symlink(path, &temp).ok()?;
        std::fs::rename(&temp, &link).ok()?;
        Some(link.to_string_lossy().into_owned())
    }
}

impl Daemon {
    fn exit(&self) -> ! {
        self.paths.clear();
        log("Exiting");
        std::process::exit(0);
    }
}

/// 常驻进程的入口。`resume` 是交接文件：有的话是升级换过来的，接着管原来的东西。
pub fn run(resume: Option<&str>) -> Result<()> {
    // 这些是拉起我们的那条 ssh 连接留下的，连接一断就不对了；每条连接的由转接程序另外报告。
    // SAFETY: 这时还没有开别的线程
    unsafe {
        for key in ["SSH_AUTH_SOCK", "SSH_CLIENT", "SSH_CONNECTION", "SSH_TTY"] {
            std::env::remove_var(key);
        }
    }
    let paths = Paths::new()?;
    paths.create()?;
    crate::logfile::keep(paths.log());
    if let Some(home) = std::env::var_os("HOME") {
        // 不占着拉起我们时所在的目录
        let _ = std::env::set_current_dir(home);
    }
    // 每个终端一个持有进程（见 `term::keep`）：这个常驻进程意外退出，下一个从它们那里把终端接回来
    let kept = keep::dir(&paths.run);
    let terms = Registry::new(pty::spawner(Some(kept.clone())));
    let (listener, lock, adopted) = match resume {
        Some(state) => resume_from(Path::new(state), &terms, &kept)?,
        None => match start_fresh(&paths)? {
            // 拿到了锁才接：不会有两个常驻进程同时去要
            Some((listener, lock)) => (listener, lock, recover_kept(&kept, &terms)),
            // 已经有一个在跑了
            None => return Ok(()),
        },
    };
    crate::closed::clear();
    let build = crate::build();
    let _ = std::fs::write(paths.current(), &build);
    #[cfg(target_os = "linux")]
    crate::place::mark();
    let linked = crate::exe().map_err(anyhow::Error::from);
    if let Err(err) = linked.and_then(|exe| crate::entry::link(&exe)) {
        log(&format!("Could not update the stable entry point: {err:#}"));
    }
    if let Err(err) = crate::entry::publish() {
        log(&format!("Could not add kuai to PATH: {err:#}"));
    }
    log(&format!(
        "{}: kuaid {} {build}, PID {}, adopted {adopted} terminals",
        if resume.is_some() {
            "Upgrade complete"
        } else {
            "Startup"
        },
        crate::VERSION,
        std::process::id(),
    ));

    let daemon = Daemon {
        paths: Paths::new()?,
        listener: listener.as_raw_fd(),
        lock: lock.as_raw_fd(),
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
                    idle_paths.clear();
                    log("Idle timeout, exiting");
                    std::process::exit(0);
                }
            }
        })?;

    // 文件锁跟着这个描述符，留到进程结束
    std::mem::forget(lock);
    for stream in listener.incoming() {
        let stream = match stream {
            Ok(stream) => stream,
            Err(err) => {
                log(&format!("Could not accept new connection: {err}"));
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
        };
        if !same_user(&stream) {
            continue;
        }
        let pid = peer_pid(&stream);
        let shared = shared.clone();
        let spawned = std::thread::Builder::new()
            .name("kuaid-conn".into())
            .spawn(move || {
                match stream
                    .try_clone()
                    .and_then(|reader| Ok((reader, stream.try_clone()?)))
                {
                    Ok((reader, closer)) => {
                        // 挂断：两头都读到结尾
                        let hangup = move || drop(closer.shutdown(std::net::Shutdown::Both));
                        let peer = conn::Peer {
                            elevated: Box::new(|| false),
                            interactive: false,
                            pid,
                        };
                        conn::serve_peer(&shared, reader, stream, hangup, Some(peer))
                    }
                    Err(err) => log(&format!("New connection unusable: {err}")),
                }
            });
        if let Err(err) = spawned {
            log(&format!("Could not start thread: {err}"));
        }
    }
    Ok(())
}

/// 连上来的是不是本人（常驻进程只为这个账号服务，root 也不行）。
pub(crate) fn same_user(stream: &Stream) -> bool {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: ucred 全零是合法初值；getsockopt 只往里写，长度是它的长度
        unsafe {
            let mut cred: libc::ucred = std::mem::zeroed();
            let mut len = size_of::<libc::ucred>() as libc::socklen_t;
            let got = libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&raw mut cred).cast(),
                &mut len,
            );
            got == 0 && cred.uid == libc::getuid()
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = stream;
        true
    }
}

/// 连上来的是哪个进程。
fn peer_pid(stream: &Stream) -> Option<u32> {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: 同 [`same_user`]
        unsafe {
            let mut cred: libc::ucred = std::mem::zeroed();
            let mut len = size_of::<libc::ucred>() as libc::socklen_t;
            let got = libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&raw mut cred).cast(),
                &mut len,
            );
            (got == 0).then_some(cred.pid as u32).filter(|pid| *pid > 0)
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = stream;
        None
    }
}

/// 头一回启动：拿文件锁、开监听。已经有别的常驻进程在跑时返回 None。
fn start_fresh(paths: &Paths) -> Result<Option<(UnixListener, File)>> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(paths.lock())
        .with_context(|| tf!("无法打开 {path}", path = paths.lock().display()))?;
    // SAFETY: lock 是刚打开的文件
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Ok(None);
    }
    // 拿到锁了：套接字文件要是还在，是上一个进程没来得及删的
    let socket = paths.socket();
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket)
        .with_context(|| tf!("无法创建 {path}", path = socket.display()))?;
    let _ = std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600));
    Ok(Some((listener, lock)))
}

fn write_handoff(
    path: &Path,
    listener: RawFd,
    lock: RawFd,
    next_term: u64,
    pending: Vec<Pending>,
    frozen: &[Frozen],
) -> Result<()> {
    let handoff = Handoff {
        format: HANDOFF_FORMAT,
        listener,
        lock,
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
                fd: f.handle.map_or(-1, |(fd, _)| fd),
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
            })
            .collect(),
    };
    // 里面有屏幕上的内容，只有本人能读
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .with_context(|| tf!("无法写入 {path}", path = path.display()))?;
    serde_json::to_writer(&mut file, &handoff)?;
    file.write_all(b"\n")?;
    for f in frozen {
        file.write_all(&f.dump)?;
    }
    file.sync_all()?;
    Ok(())
}

/// 读交接文件，把上一个程序留下的监听套接字、文件锁、终端会话接过来。返回接过来几个终端。
/// `kept`：持有进程的说明放在哪；更早的版本交过来的会话没有持有进程，这里补上。
fn resume_from(path: &Path, terms: &Registry, kept: &Path) -> Result<(UnixListener, File, usize)> {
    let file = File::open(path).with_context(|| format!("无法读取 {}", path.display()))?;
    let _ = std::fs::remove_file(path);
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let handoff: Handoff = serde_json::from_str(&line).context("交接文件格式错误")?;
    if handoff.format == 0 || handoff.listener < 0 || handoff.lock < 0 {
        bail!("交接文件不完整");
    }
    for fd in [handoff.listener, handoff.lock] {
        pty::set_cloexec(fd, true);
    }
    // SAFETY: 这两个描述符是上一个程序专门留给我们的
    let (listener, lock) = unsafe {
        (
            UnixListener::from_raw_fd(handoff.listener),
            File::from_raw_fd(handoff.lock),
        )
    };
    terms.set_next(handoff.next_term);
    terms.set_pending(handoff.pending);
    crate::system::past::take(handoff.past);
    let mut adopted = 0;
    for session in handoff.sessions {
        let mut dump = vec![0u8; session.dump as usize];
        reader
            .read_exact(&mut dump)
            .context("交接文件中的屏幕内容不完整")?;
        let exit = session.exited.then_some(session.exit);
        let backend: Box<dyn Backend> = if exit.is_some() {
            Box::new(Ended)
        } else {
            match Pty::adopt(session.fd, session.pid) {
                Ok(pty) => {
                    if session.ssh.is_none() && !keep::has(kept, session.pid) {
                        let card = keep::Card {
                            id: session.id.clone(),
                            key: session.key.clone(),
                            cwd: session.cwd.clone(),
                            created: session.created,
                            pid: session.pid,
                            started: 0,
                        };
                        if let Err(err) = keep::start(kept, session.fd, card) {
                            log(&format!(
                                "Terminal {} has no owner process: {err:#}",
                                session.id
                            ));
                        }
                    }
                    Box::new(pty)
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
                fed: 0,
                again: 0,
            },
            backend,
        );
        adopted += 1;
    }
    Ok((listener, lock, adopted))
}

/// 新起来时：上一个常驻进程意外退出了（被强杀、崩溃），把持有进程留着的终端接回来。返回接回了几个。
///
/// shell 和里面的程序一直在跑，这段时间的输出留在伪终端里，接回来接着读，不丢；之前的画面跟着上一个
/// 常驻进程没了：屏幕上先写一行说明，再让前台程序重画一遍。
fn recover_kept(kept: &Path, terms: &Registry) -> usize {
    let mut adopted = 0;
    let mut next = 0;
    for keep::Kept { card, master } in keep::collect(kept) {
        let fd = master.into_raw_fd();
        let size = pty::size_of(fd).unwrap_or_else(|| Size::new(80, 24));
        let backend = match Pty::adopt(fd, card.pid) {
            Ok(pty) => pty,
            Err(err) => {
                log(&format!(
                    "Could not reattach to terminal {}: {err:#}",
                    card.id
                ));
                continue;
            }
        };
        if let Some(n) = card
            .id
            .strip_prefix('t')
            .and_then(|n| n.parse::<u64>().ok())
        {
            next = next.max(n + 1);
        }
        let banner = format!(
            "\x1b[2m[{}]\x1b[m\r\n",
            tr("kuaid 意外退出过，这个终端已接回；之前的画面没能保留")
        );
        log(&format!(
            "Reattached to terminal {} (shell PID {})",
            card.id, card.pid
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
                dump: banner.into_bytes(),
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
            Box::new(backend),
        );
        if let Some(session) = terms.get(&card.id) {
            std::thread::spawn(move || session.redraw());
        }
        adopted += 1;
    }
    terms.set_next(next);
    adopted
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
                key: "/repo".into(),
                cwd: "/repo".into(),
                created: 1_700_000_000,
                size: Size::new(100, 30),
                handle: Some((9, 4321)),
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
                fed: 0,
                again: 0,
            },
            Frozen {
                id: "t4".into(),
                key: "/other".into(),
                cwd: "/other".into(),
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
        write_handoff(&path, 5, 6, 7, Vec::new(), &frozen).unwrap();
        let text = std::fs::read(&path).unwrap();
        let end = text.iter().position(|b| *b == b'\n').unwrap();
        let handoff: Handoff = serde_json::from_slice(&text[..end]).unwrap();
        assert_eq!((handoff.format, handoff.listener, handoff.lock), (1, 5, 6));
        assert_eq!(handoff.next_term, 7);
        let [live, ended] = handoff.sessions.as_slice() else {
            panic!("应该有两个会话");
        };
        assert_eq!((live.fd, live.pid, live.exited), (9, 4321, false));
        assert_eq!((live.cols, live.rows, live.dump), (100, 30, 8));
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
        assert_eq!((ended.fd, ended.exited, ended.exit), (-1, true, Some(2)));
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
        assert_eq!(&text[end + 1..], b"\x1b[mhellobye");
        // 以后的版本多写了字段、少写了后加的字段，都读得了
        let future = r#"{"format":2,"listener":3,"lock":4,"added":true,"sessions":[{"id":"t1","cols":80,"rows":24,"x":1}]}"#;
        let handoff: Handoff = serde_json::from_str(future).unwrap();
        assert_eq!(handoff.sessions[0].fd, -1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
