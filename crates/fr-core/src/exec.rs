//! 启动 git 进程、读它的输出，并且能从别的线程取消。kuaid 和客户端的本机通道共用这一套。

use crate::i18n::tr;
use std::io::{self, ErrorKind, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};

/// 标准错误最多留这么多，免得失控的输出占满内存
const STDERR_LIMIT: usize = 1 << 20;
/// 读标准输出时每次最多读这么多
pub const CHUNK_SIZE: usize = 64 * 1024;
/// git 退出以后，输出最多再等这么久：钩子留在后台的程序（`npm install &`）占着管道，不等它
const LEFT_BEHIND: Duration = Duration::from_secs(1);
/// 等输出时每隔这么久看一眼 git 退了没有
const POLL: Duration = Duration::from_millis(100);
/// Windows 上取消时，杀掉进程树以后等这么久，让输出读完、最外层回收；到时候还没好，就是有成了
/// 孤儿的子进程还占着输出，结束作业里剩下的进程（见 [`Tree`]）
#[cfg(windows)]
const ORPHAN_GRACE: Duration = Duration::from_secs(2);

/// git 进程结束后的状态。
#[derive(Debug, Clone, Default)]
pub struct Finished {
    /// 退出码；进程被杀掉（比如取消）时为 None
    pub code: Option<i32>,
    pub stderr: String,
    pub elapsed: Duration,
}

/// 启动了的进程，连同它启动的子进程：取消时一起结束。kuaid 替客户端起的 ssh 也用它。
///
/// 只杀最外层不够：`git fetch` 会再启动 `git fetch <远程>`、`git-remote-https`、ssh，
/// Windows 上 PATH 里的 git.exe 还只是个转发程序，真正干活的都是子进程；钩子还可能在后台留下
/// 进程，最外层退出了，它还占着我们在读的输出。Unix 上进程自己一个进程组，取消时给整个组发信号：
/// 最外层回收之前，它的进程号不会给别的进程，组一直认得准。Windows 上启动后马上放进一个作业
/// （job），子进程成了孤儿也还在作业里。
///
/// 等它结束（[`Tree::wait`]）时锁只在每次看一眼时拿着，取消随时拿得到。
pub struct Tree {
    proc: Mutex<Proc>,
    /// 回收了最外层时通知
    ended: Condvar,
    /// 叫它结束过
    killed: AtomicBool,
    #[cfg(windows)]
    job: Option<std::os::windows::io::OwnedHandle>,
    /// 见 [`Tree::spawn_tied`]
    #[cfg(windows)]
    tied: bool,
}

struct Proc {
    child: Child,
    /// 等到了最外层结束、回收了它。之后取消什么也不做：占着输出的都已经结束，还在的是有意留在
    /// 后台的；Unix 上进程号也可能已经给了别的进程
    reaped: bool,
}

/// 启动时取走的标准输入输出（没设成管道的是 None）。
pub struct Pipes {
    pub stdin: Option<ChildStdin>,
    pub stdout: Option<ChildStdout>,
    pub stderr: Option<ChildStderr>,
}

impl Tree {
    /// 启动 `cmd`：Unix 上让它自己一个进程组；Windows 上马上放进一个新建的作业，放不进（极少见）
    /// 就只按父子关系杀。
    pub fn spawn(cmd: &mut Command) -> io::Result<(Arc<Tree>, Pipes)> {
        Self::start(cmd, false)
    }

    /// 同 [`Self::spawn`]；我们自己没了（崩溃、被结束），最外层还没结束的，Windows 上由系统连同它起的
    /// 一起结束。Unix 上没有这样的办法，要自己记下进程号，下次启动时结束；只要最外层结束就行的，Linux 上
    /// 可以用 [`end_with_us`]。
    pub fn spawn_tied(cmd: &mut Command) -> io::Result<(Arc<Tree>, Pipes)> {
        Self::start(cmd, true)
    }

    fn start(cmd: &mut Command, tied: bool) -> io::Result<(Arc<Tree>, Pipes)> {
        #[cfg(not(windows))]
        let _ = tied;
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        // 作业先建好，启动后马上放进去：这时它刚开始运行，几乎不可能已经启动了子进程（真有，
        // 取消时 taskkill 还会按父子关系找）
        #[cfg(windows)]
        let job = job::create();
        let mut child = crate::exe::launch(cmd)?;
        #[cfg(windows)]
        let job = job.filter(|job| job::assign(job, &child));
        #[cfg(windows)]
        if let Some(job) = job.as_ref().filter(|_| tied) {
            job::tie(job, true);
        }
        let pipes = Pipes {
            stdin: child.stdin.take(),
            stdout: child.stdout.take(),
            stderr: child.stderr.take(),
        };
        let tree = Tree {
            proc: Mutex::new(Proc {
                child,
                reaped: false,
            }),
            ended: Condvar::new(),
            killed: AtomicBool::new(false),
            #[cfg(windows)]
            job,
            #[cfg(windows)]
            tied,
        };
        Ok((Arc::new(tree), pipes))
    }

    pub fn killer(self: &Arc<Self>) -> Killer {
        Killer(self.clone())
    }

    /// 等最外层结束，回收它。
    pub fn wait(&self) -> io::Result<ExitStatus> {
        let mut pause = Duration::from_millis(1);
        loop {
            {
                let mut proc = self.proc();
                if let Some(status) = proc.child.try_wait()? {
                    proc.reaped = true;
                    // 还在的是有意留在后台的，不跟着我们结束
                    #[cfg(windows)]
                    if let Some(job) = self.job.as_ref().filter(|_| self.tied) {
                        job::tie(job, false);
                    }
                    self.ended.notify_all();
                    return Ok(status);
                }
            }
            std::thread::sleep(pause);
            pause = (pause * 2).min(Duration::from_millis(50));
        }
    }

    /// 最外层自己退了，还没回收。叫它结束的不算：那要等占着输出的都结束。
    fn left(&self) -> bool {
        if self.killed.load(Ordering::SeqCst) {
            return false;
        }
        #[cfg(unix)]
        return gone(self.proc().child.id());
        #[cfg(not(unix))]
        !matches!(self.proc().child.try_wait(), Ok(None))
    }

    fn proc(&self) -> MutexGuard<'_, Proc> {
        self.proc.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 收场：最外层自己退，最多等 `grace`；之后它起的、还在的全都结束，回收最外层。和 [`Killer`] 不同：
    /// 最外层已经退了，它留下的也结束。别和 [`Tree::wait`] 同时用。
    pub fn end(&self, grace: Duration) {
        #[cfg(windows)]
        self.end_with(grace, job::terminate);
        #[cfg(unix)]
        self.finish(grace);
        #[cfg(not(any(windows, unix)))]
        let _ = grace;
    }

    /// 同 [`Tree::end`]，它起的由 `rest` 结束：拿到的是装着它们的作业，可以挑着留。
    #[cfg(windows)]
    pub fn end_with(&self, grace: Duration, rest: impl FnOnce(&std::os::windows::io::OwnedHandle)) {
        self.finish(grace, rest);
    }

    #[cfg(any(windows, unix))]
    fn finish(
        &self,
        grace: Duration,
        #[cfg(windows)] rest: impl FnOnce(&std::os::windows::io::OwnedHandle),
    ) {
        let deadline = Instant::now() + grace;
        let pause = Duration::from_millis(10);
        let mut proc = self.proc();
        if proc.reaped {
            return;
        }
        #[cfg(unix)]
        {
            let pid = proc.child.id() as libc::pid_t;
            // 看它退没退，先不回收：进程号占着，进程组就还是它的
            let left = |until: Instant| {
                while !gone(pid as u32) && Instant::now() < until {
                    std::thread::sleep(pause);
                }
            };
            left(deadline);
            // SAFETY: 只是发信号；最外层还没回收，进程组还是我们起的那个
            unsafe { libc::kill(-pid, libc::SIGTERM) };
            left(Instant::now() + Duration::from_millis(500));
            std::thread::sleep(pause);
            // SAFETY: 同上
            unsafe { libc::kill(-pid, libc::SIGKILL) };
        }
        #[cfg(windows)]
        {
            while matches!(proc.child.try_wait(), Ok(None)) && Instant::now() < deadline {
                std::thread::sleep(pause);
            }
            match &self.job {
                Some(job) => rest(job),
                None => taskkill(proc.child.id()),
            }
        }
        let _ = proc.child.kill();
        let _ = proc.child.wait();
        proc.reaped = true;
        self.ended.notify_all();
    }
}

/// 我们自己没了（崩溃、被结束），`cmd` 起的跟着结束，它起的不管。只有 Linux 上有用：起它的**线程**一退，
/// 内核就给它发 SIGTERM，所以那个线程要一直等到它结束。Windows 上用 [`Tree::spawn_tied`]。
pub fn end_with_us(cmd: &mut Command) {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt as _;
        let us = std::process::id();
        // SAFETY: 在 fork 以后、换成新程序以前运行，只有两个系统调用，不分配内存
        unsafe {
            cmd.pre_exec(move || {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                // 设上以前我们就没了，等不到那个信号
                match libc::getppid() as u32 == us {
                    true => Ok(()),
                    false => Err(ErrorKind::BrokenPipe.into()),
                }
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = cmd;
}

/// 我们起的、还没回收的 `pid` 退了没有。只看，不回收。
#[cfg(unix)]
fn gone(pid: u32) -> bool {
    // SAFETY: info 只由 waitid 写；子进程是我们的，还没回收
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
        libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, flags) != 0 || info.si_signo != 0
    }
}

/// 从别的线程结束进程树（见 [`Tree`]）。已经等到它结束了就什么也不做。不会卡住调用的线程：
/// Windows 上要启动 taskkill、等输出读完，放在别的线程里做；调完马上退出的先 [`wait_kills`]。
#[derive(Clone)]
pub struct Killer(Arc<Tree>);

impl Killer {
    pub fn kill(&self) {
        self.0.killed.store(true, Ordering::SeqCst);
        #[cfg(unix)]
        {
            let proc = self.0.proc();
            if !proc.reaped {
                // SAFETY: 只是发信号；最外层还没回收，进程号和进程组都还是我们启动的那个。
                // 用 SIGTERM 而不是 SIGKILL，git 来得及删掉自己的锁文件
                unsafe {
                    libc::kill(-(proc.child.id() as libc::pid_t), libc::SIGTERM);
                }
            }
        }
        #[cfg(windows)]
        {
            let tree = self.0.clone();
            let killing = Killing::start();
            std::thread::spawn(move || {
                tree.kill_tree();
                drop(killing);
            });
        }
    }

    /// 结束并回收：没人等它结束（[`Tree::wait`]）时用。Unix 上不回收就一直是僵尸，常驻进程不退出
    /// 就越积越多。回收放在别的线程里，不卡住调用的线程。
    pub fn end(&self) {
        self.kill();
        let tree = self.0.clone();
        std::thread::spawn(move || {
            let _ = tree.wait();
        });
    }

    /// 同 [`Self::kill`]，做完才返回：自己马上要退出时用，另起的线程来不及做。
    pub fn kill_wait(&self) {
        self.0.killed.store(true, Ordering::SeqCst);
        #[cfg(unix)]
        self.kill();
        #[cfg(windows)]
        self.0.kill_tree();
    }

    /// 最外层的进程号；已经回收了是 None（号可能给了别的进程）。
    pub fn pid(&self) -> Option<u32> {
        let proc = self.0.proc();
        (!proc.reaped).then(|| proc.child.id())
    }

    /// 强制结束（Unix 上是 SIGKILL，不给清理的机会）：[`Self::kill`] 之后还不退出时用。
    pub fn force(&self) {
        self.0.killed.store(true, Ordering::SeqCst);
        #[cfg(unix)]
        {
            let proc = self.0.proc();
            if !proc.reaped {
                // SAFETY: 同 `kill`
                unsafe {
                    libc::kill(-(proc.child.id() as libc::pid_t), libc::SIGKILL);
                }
            }
        }
        #[cfg(windows)]
        self.kill();
    }
}

/// Windows 上另起的线程正在结束的进程树有几个（见 [`Killer::kill`]）。
#[cfg(windows)]
static KILLING: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());

/// 一个正在结束的进程树：放掉时从 [`KILLING`] 里减掉。
#[cfg(windows)]
struct Killing;

#[cfg(windows)]
impl Killing {
    fn start() -> Killing {
        *KILLING.0.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        Killing
    }
}

#[cfg(windows)]
impl Drop for Killing {
    fn drop(&mut self) {
        let mut count = KILLING.0.lock().unwrap_or_else(PoisonError::into_inner);
        *count -= 1;
        KILLING.1.notify_all();
    }
}

/// 自己马上要退出前：等 [`Killer::kill`] 另起的线程把进程树都结束完，最多等 `limit`。不等的话线程
/// 跟着退出没了，程序留下来接着跑。Unix 上结束是当场发信号，不用等。
pub fn wait_kills(limit: Duration) {
    #[cfg(windows)]
    {
        let count = KILLING.0.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = KILLING
            .1
            .wait_timeout_while(count, limit, |count| *count > 0);
    }
    #[cfg(not(windows))]
    let _ = limit;
}

#[cfg(windows)]
impl Tree {
    /// 先按父子关系杀（taskkill /T：最外层还在时找得到整棵树），再等一会儿让输出读完、最外层回收；
    /// 到时候还没好，就是有成了孤儿的子进程还占着输出，结束作业里剩下的所有进程。不一上来就结束
    /// 整个作业：子进程打开的、和输出无关的程序（比如登录时打开的浏览器）不跟着结束。
    fn kill_tree(&self) {
        let pid = {
            let proc = self.proc();
            if proc.reaped {
                return;
            }
            proc.child.id()
        };
        // 进程号不会给别的进程：Child 还开着它的句柄
        taskkill(pid);
        let mut proc = self.proc();
        if proc.reaped {
            return;
        }
        let _ = proc.child.kill();
        let Some(job) = &self.job else {
            return;
        };
        let (proc, _) = self
            .ended
            .wait_timeout_while(proc, ORPHAN_GRACE, |proc| !proc.reaped)
            .unwrap_or_else(PoisonError::into_inner);
        if !proc.reaped {
            job::terminate(job);
        }
    }
}

/// Windows：让 taskkill 按父子关系杀掉整棵进程树。
#[cfg(windows)]
fn taskkill(pid: u32) {
    use std::os::windows::process::CommandExt;
    let _ = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // CREATE_NO_WINDOW
        .creation_flags(0x0800_0000)
        .status();
}

/// Windows 的作业：放进去的进程启动的子进程也都在里面，父进程退出了也一样。
#[cfg(windows)]
mod job {
    use std::os::windows::io::{AsRawHandle, HandleOrNull, OwnedHandle, RawHandle};
    use std::process::Child;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(attributes: *const core::ffi::c_void, name: *const u16) -> RawHandle;
        fn AssignProcessToJobObject(job: RawHandle, process: RawHandle) -> i32;
        fn TerminateJobObject(job: RawHandle, code: u32) -> i32;
        fn SetInformationJobObject(
            job: RawHandle,
            class: i32,
            info: *const core::ffi::c_void,
            size: u32,
        ) -> i32;
    }

    /// `JOBOBJECT_EXTENDED_LIMIT_INFORMATION`。
    #[repr(C)]
    #[derive(Default)]
    struct Limits {
        process_time: i64,
        job_time: i64,
        flags: u32,
        min_set: usize,
        max_set: usize,
        processes: u32,
        affinity: usize,
        priority: u32,
        scheduling: u32,
        io: [u64; 6],
        memory: [usize; 4],
    }

    /// 作业的句柄都关掉时（我们退出了也算），要不要结束里面还在的进程。
    pub fn tie(job: &OwnedHandle, on: bool) {
        const EXTENDED: i32 = 9;
        const KILL_ON_CLOSE: u32 = 0x2000;
        let limits = Limits {
            flags: if on { KILL_ON_CLOSE } else { 0 },
            ..Limits::default()
        };
        // SAFETY: 句柄开着；结构和大小照系统的定义，只在这次调用里读
        unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                EXTENDED,
                (&raw const limits).cast(),
                size_of::<Limits>() as u32,
            );
        }
    }

    /// 新建一个什么限制也不设的作业。不许里面的进程离开：Git 带的 sh、ssh 这类 MSYS2 程序看到
    /// 作业许离开，启动子进程时就会让它离开。建不成是 None。
    pub fn create() -> Option<OwnedHandle> {
        // SAFETY: 两个参数都可以是空；返回的句柄归我们，建不成时是空
        let handle = unsafe {
            HandleOrNull::from_raw_handle(CreateJobObjectW(std::ptr::null(), std::ptr::null()))
        };
        OwnedHandle::try_from(handle).ok()
    }

    /// 把进程放进作业。不成（比如所在的作业不许再套）返回 false。
    pub fn assign(job: &OwnedHandle, child: &Child) -> bool {
        // SAFETY: 两个句柄都开着
        unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) != 0 }
    }

    /// 结束作业里的所有进程。
    pub fn terminate(job: &OwnedHandle) {
        // SAFETY: 句柄开着
        unsafe {
            TerminateJobObject(job.as_raw_handle(), 1);
        }
    }
}

/// 正在运行的 git 进程。
pub struct Running {
    tree: Arc<Tree>,
    stdout: ChildStdout,
    stderr: Arc<Mutex<Stderr>>,
    /// 标准错误读到头了就断开
    stderr_end: Receiver<()>,
    started: Instant,
}

/// 读到的标准错误，读的线程和 [`Running::finish`] 共用。
struct Stderr {
    buf: Vec<u8>,
    on: Option<OnStderr>,
}

/// 标准错误每来一块就调用一次的回调，拿来显示 fetch、push 的进度。
pub type OnStderr = Box<dyn FnMut(&[u8]) + Send>;

/// 启动 git。`stdin` 有内容时由一个线程写进 git 的标准输入，写完就关掉；没有时标准输入为空。
pub fn spawn(repo: &Path, args: &[String], stdin: Option<Vec<u8>>) -> Result<(Running, Killer)> {
    spawn_with(repo, args, stdin, None)
}

/// 同 [`spawn`]；给了 `on_stderr` 时，标准错误边产生边交给它（结束时照样整个带回来）。
pub fn spawn_with(
    repo: &Path,
    args: &[String],
    stdin: Option<Vec<u8>>,
    on_stderr: Option<OnStderr>,
) -> Result<(Running, Killer)> {
    spawn_env(repo, args, stdin, on_stderr, &[])
}

/// 同 [`spawn_with`]，这一个 git 进程再多带几个环境变量。kuaid 同时服务几个客户端时用它
/// 标出是哪个客户端的 git（要密码时知道去问谁），带上那条连接转发过来的 ssh-agent。
pub fn spawn_env(
    repo: &Path,
    args: &[String],
    stdin: Option<Vec<u8>>,
    on_stderr: Option<OnStderr>,
    env: &[(String, String)],
) -> Result<(Running, Killer)> {
    let mut cmd = crate::git::command(repo, args);
    cmd.envs(env.iter().map(|(key, value)| (key, value)));
    cmd.stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let started = Instant::now();
    // 取消时连子进程一起结束（见 [`Tree`]）
    let (tree, pipes) = Tree::spawn(&mut cmd).map_err(|err| crate::git::spawn_error(err, args))?;
    let stdout = pipes.stdout.context(tr("无法获取 git 的标准输出"))?;
    let mut stderr = pipes.stderr.context(tr("无法获取 git 的标准错误"))?;
    if let (Some(data), Some(mut pipe)) = (stdin, pipes.stdin) {
        std::thread::spawn(move || {
            // git 提前退出时这里会写失败，结果以退出码为准
            let _ = pipe.write_all(&data);
        });
    }
    let kept = Arc::new(Mutex::new(Stderr {
        buf: Vec::new(),
        on: on_stderr,
    }));
    let (ended, stderr_end) = mpsc::channel::<()>();
    let reading = kept.clone();
    std::thread::spawn(move || {
        let _ended = ended;
        let mut chunk = [0u8; 4096];
        loop {
            match stderr.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    let mut kept = reading.lock().unwrap_or_else(PoisonError::into_inner);
                    if let Some(on_stderr) = kept.on.as_mut() {
                        on_stderr(&chunk[..n]);
                    }
                    // 超出上限的部分读掉丢弃，免得 git 写不进去卡住
                    let room = STDERR_LIMIT.saturating_sub(kept.buf.len());
                    kept.buf.extend_from_slice(&chunk[..n.min(room)]);
                }
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    });
    let killer = tree.killer();
    Ok((
        Running {
            tree,
            stdout,
            stderr: kept,
            stderr_end,
            started,
        },
        killer,
    ))
}

/// 没有人可以问的 git 带的环境变量：要账号、口令、确认主机密钥的马上失败。
const UNATTENDED: [(&str, &str); 5] = [
    ("GIT_TERMINAL_PROMPT", "0"),
    // 空的：git 不去问任何 askpass 程序
    ("GIT_ASKPASS", ""),
    // Git Credential Manager 不弹登录窗口
    ("GCM_INTERACTIVE", "never"),
    // ssh 要问的都去问它，它总是答不上来：不在看不见的控制台里等
    ("SSH_ASKPASS", "false"),
    ("SSH_ASKPASS_REQUIRE", "force"),
];

/// [`unattended_with`] 跑到什么时候为止，到了连它的子进程一起结束。
pub struct Bounds<'a> {
    /// 最多等多久
    pub time: Duration,
    /// 标准输出要这么多，后面的不要了
    pub output: usize,
    /// 每隔 [`WATCH`] 问一次，返回真就结束
    pub stop: Option<&'a (dyn Fn() -> bool + Sync)>,
}

const WATCH: Duration = Duration::from_millis(500);

/// [`unattended_with`] 怎么完的。
pub enum Ended {
    Done(Vec<u8>, Finished),
    /// 标准输出够了
    Enough(Vec<u8>),
    Late,
    Stopped,
}

/// 在 `dir` 里跑一条没有人可以问的 git（后台的、替插件取代码的），读完它的输出。最多等 `limit`，到时连它的
/// 子进程一起结束，返回 None。`env` 是另外再带的环境变量。
pub fn unattended(
    dir: &Path,
    args: &[&str],
    limit: Duration,
    env: &[(String, String)],
) -> Result<Option<(Vec<u8>, Finished)>> {
    let bounds = Bounds {
        time: limit,
        output: usize::MAX,
        stop: None,
    };
    Ok(match unattended_with(dir, args, None, env, bounds)? {
        Ended::Done(out, finished) => Some((out, finished)),
        _ => None,
    })
}

/// 同 [`unattended`]，`stdin` 从标准输入给它，到 `bounds` 为止。
pub fn unattended_with(
    dir: &Path,
    args: &[&str],
    stdin: Option<Vec<u8>>,
    env: &[(String, String)],
    bounds: Bounds,
) -> Result<Ended> {
    let mut all = UNATTENDED
        .map(|(key, value)| (key.into(), value.into()))
        .to_vec();
    all.extend_from_slice(env);
    let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    let (running, killer) = spawn_env(dir, &args, stdin, None, &all)?;
    let (done, waiting) = mpsc::channel::<()>();
    let until = Instant::now() + bounds.time;
    std::thread::scope(|scope| {
        let (tree, stop) = (killer.clone(), bounds.stop);
        let watching = scope.spawn(move || {
            loop {
                let left = until.saturating_duration_since(Instant::now());
                let tick = stop.map_or(left, |_| left.min(WATCH));
                if waiting.recv_timeout(tick) != Err(RecvTimeoutError::Timeout) {
                    return None;
                }
                let ended = match stop {
                    _ if Instant::now() >= until => Ended::Late,
                    Some(stop) if stop() => Ended::Stopped,
                    _ => continue,
                };
                tree.kill();
                return Some(ended);
            }
        });
        let (mut out, mut enough) = (Vec::new(), false);
        let finished = running.finish(|chunk| {
            let room = bounds.output - out.len();
            out.extend_from_slice(&chunk[..chunk.len().min(room)]);
            if chunk.len() > room && !std::mem::replace(&mut enough, true) {
                killer.kill();
            }
        });
        drop(done);
        match watching.join() {
            Ok(Some(ended)) => Ok(ended),
            _ if enough => Ok(Ended::Enough(out)),
            _ => finished.map(|finished| Ended::Done(out, finished)),
        }
    })
}

/// 等 git 的输出：它退出以后，总共再等 [`LEFT_BEHIND`]（已经在管道里的不用等）。
struct Waiting<'a> {
    tree: &'a Tree,
    spent: Duration,
}

impl Waiting<'_> {
    /// 下一块；到头了、不再等了是 None。
    fn next<T>(&mut self, from: &Receiver<T>) -> Option<T> {
        loop {
            let left = self.tree.left();
            let since = Instant::now();
            let got = from.recv_timeout(match left {
                true => LEFT_BEHIND.saturating_sub(self.spent),
                false => POLL,
            });
            if left {
                self.spent += since.elapsed();
            }
            match got {
                Ok(item) => return Some(item),
                Err(RecvTimeoutError::Timeout) if self.spent < LEFT_BEHIND => {}
                Err(_) => return None,
            }
        }
    }
}

/// 在自己的线程里读到头。没人收了也接着读掉：管道关了，留在后台的程序再写就会出错。
fn read_on(mut from: ChildStdout) -> Receiver<io::Result<Vec<u8>>> {
    let (tx, rx) = mpsc::sync_channel(4);
    std::thread::spawn(move || {
        let mut buf = vec![0u8; CHUNK_SIZE];
        let mut wanted = true;
        loop {
            let read = match from.read(&mut buf) {
                Ok(0) => return,
                Ok(n) => Ok(n),
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(err) => Err(err),
            };
            let failed = read.is_err();
            wanted = wanted && tx.send(read.map(|n| buf[..n].to_vec())).is_ok();
            if failed {
                return;
            }
        }
    });
    rx
}

impl Running {
    /// 读完标准输出，每读到一块就调用一次 `on_chunk`，然后等进程结束。它留在后台的（钩子里的 `… &`）还占着
    /// 输出时不等，也不结束它。
    pub fn finish(self, mut on_chunk: impl FnMut(&[u8])) -> Result<Finished> {
        let stdout = read_on(self.stdout);
        let mut waiting = Waiting {
            tree: &self.tree,
            spent: Duration::ZERO,
        };
        while let Some(chunk) = waiting.next(&stdout) {
            on_chunk(&chunk.context(tr("读取 git 的输出失败"))?);
        }
        let _ = waiting.next(&self.stderr_end);
        let status = self.tree.wait().context(tr("等待 git 退出失败"))?;
        let stderr = {
            let mut kept = self.stderr.lock().unwrap_or_else(PoisonError::into_inner);
            kept.on = None;
            std::mem::take(&mut kept.buf)
        };
        Ok(Finished {
            code: status.code(),
            stderr: String::from_utf8_lossy(&stderr).trim_end().to_string(),
            elapsed: self.started.elapsed(),
        })
    }

    /// 读完全部标准输出。
    pub fn collect(self) -> Result<(Vec<u8>, Finished)> {
        let mut out = Vec::new();
        let finished = self.finish(|chunk| out.extend_from_slice(chunk))?;
        Ok((out, finished))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn 读出标准输出和退出码() {
        let (running, _) = spawn(Path::new("."), &args(&["--version"]), None).unwrap();
        let (out, finished) = running.collect().unwrap();
        assert_eq!(finished.code, Some(0));
        assert!(String::from_utf8_lossy(&out).starts_with("git version"));
    }

    #[cfg(windows)]
    #[test]
    fn 绑在一起的_我们没了跟着结束_自己做完的后台不动() {
        let start = |line: &str| {
            let mut cmd = Command::new("cmd");
            cmd.args(["/d", "/c", line]).stdin(Stdio::null());
            cmd.stdout(Stdio::piped()).stderr(Stdio::null());
            let (tree, pipes) = Tree::spawn_tied(&mut cmd).unwrap();
            (tree, pipes.stdout.unwrap())
        };
        // 句柄关掉和进程退出是一回事
        let (tree, mut out) = start("ping -n 60 127.0.0.1");
        let since = Instant::now();
        out.read_exact(&mut [0u8; 1]).unwrap();
        drop(tree);
        out.read_to_end(&mut Vec::new()).unwrap();
        assert!(since.elapsed() < Duration::from_secs(20));
        // 最外层自己退了，留在后台的接着跑完
        let (tree, mut out) = start("start /b ping -n 3 127.0.0.1");
        assert!(tree.wait().unwrap().success());
        drop(tree);
        let mut said = Vec::new();
        out.read_to_end(&mut said).unwrap();
        let said = String::from_utf8_lossy(&said).into_owned();
        assert!(said.matches("127.0.0.1").count() >= 5, "{said}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn 起它的线程没了_跟着结束() {
        use std::os::unix::process::ExitStatusExt as _;
        let start = |tied: bool| {
            let starting = std::thread::spawn(move || {
                let mut cmd = Command::new("sleep");
                cmd.arg(if tied { "60" } else { "1" });
                if tied {
                    end_with_us(&mut cmd);
                }
                Tree::spawn(&mut cmd).unwrap().0
            });
            starting.join().unwrap().wait().unwrap()
        };
        assert_eq!(start(true).signal(), Some(libc::SIGTERM));
        assert!(start(false).success());
    }

    #[test]
    fn 没有人可以问的_要登录的马上失败_没有回音的到时结束() {
        use std::net::TcpListener;
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://{}/a.git", listener.local_addr().unwrap());
        let (tx, rx) = mpsc::channel::<String>();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut buf = [0u8; 4096];
                let read = stream.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..read]).to_string();
                let silent = request.starts_with("GET /a.git/slow");
                let _ = tx.send(request);
                if silent {
                    std::thread::sleep(Duration::from_secs(20));
                }
                let answer = "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"x\"\r\n\
                              Content-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(answer.as_bytes());
            }
        });
        let dir = std::env::temp_dir();
        // 凭据管理器把问过的主机记进全局配置：另给一份，不写进这台电脑的（同时在跑的测试也会正好读不了）
        let config = dir.join(format!("fr-exec-test-{}.gitconfig", std::process::id()));
        let env = [(
            "GIT_CONFIG_GLOBAL".to_string(),
            config.to_string_lossy().into_owned(),
        )];
        // CI 上头一次起 git 的凭据程序很慢，15 秒不够
        let limit = Duration::from_secs(60);
        let done = unattended(&dir, &["ls-remote", "--", &url], limit, &env);
        let (_, finished) = done.unwrap().expect("没有在时限内失败");
        assert_ne!(finished.code, Some(0));
        assert!(rx.recv().unwrap().starts_with("GET /a.git/info/refs"));
        // 没有回音的：到时结束，不等子进程自己退
        let slow = format!("{url}/slow");
        let since = Instant::now();
        let limit = Duration::from_millis(500);
        let done = unattended(&dir, &["ls-remote", "--", &slow], limit, &env);
        assert!(done.unwrap().is_none());
        assert!(since.elapsed() < Duration::from_secs(10));
        // 说不要了的
        let bounds = Bounds {
            time: Duration::from_secs(60),
            output: 10,
            stop: Some(&|| true),
        };
        let done = unattended_with(&dir, &["ls-remote", "--", &slow], None, &env, bounds);
        assert!(matches!(done.unwrap(), Ended::Stopped));
        assert!(since.elapsed() < Duration::from_secs(15));
        // 输出只要前面这些
        let bounds = Bounds {
            time: Duration::from_secs(60),
            output: 11,
            stop: None,
        };
        let done = unattended_with(&dir, &["--version"], None, &env, bounds);
        assert!(matches!(done.unwrap(), Ended::Enough(out) if out == b"git version"));
        let _ = std::fs::remove_file(&config);
    }

    #[test]
    fn 标准输入写进git() {
        let (running, _) = spawn(
            Path::new("."),
            &args(&["hash-object", "--stdin"]),
            Some(b"hello\n".to_vec()),
        )
        .unwrap();
        let (out, finished) = running.collect().unwrap();
        assert_eq!(finished.code, Some(0));
        // `echo hello | git hash-object --stdin` 的结果
        assert_eq!(
            String::from_utf8_lossy(&out).trim(),
            "ce013625030ba8dba906f756967f9e9ca394464a"
        );
    }

    #[test]
    fn 失败时带回标准错误() {
        let (running, _) = spawn(Path::new("."), &args(&["no-such-command"]), None).unwrap();
        let (_, finished) = running.collect().unwrap();
        assert_ne!(finished.code, Some(0));
        assert!(!finished.stderr.is_empty());
    }

    #[test]
    fn 杀掉时连子进程一起() {
        // 别名里的 shell 命令是 git 的子进程；它活着就一直占着标准输出，finish 不会返回
        let (running, killer) = spawn(
            Path::new("."),
            &args(&["-c", "alias.frwait=!sleep 30", "frwait"]),
            None,
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(500));
        let started = Instant::now();
        killer.kill();
        running.finish(|_| {}).unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "子进程没被杀掉"
        );
    }

    #[test]
    fn 收场时_最外层早退了_它留下的也结束() {
        // git 起了后台的 sleep 就退，sleep 还占着标准输出
        let list = args(&["-c", "alias.frleave=!sleep 30 &", "frleave"]);
        let mut cmd = crate::git::command(Path::new("."), &list);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let (tree, pipes) = Tree::spawn(&mut cmd).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        let started = Instant::now();
        tree.end(Duration::from_secs(5));
        let mut rest = Vec::new();
        pipes.stdout.unwrap().read_to_end(&mut rest).unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "留下的没结束掉"
        );
        // 再来一次什么也不做
        tree.end(Duration::from_secs(5));
    }

    #[test]
    fn 可以从别的线程杀掉() {
        // 一直等标准输入的 git：不杀就不会结束
        let (running, killer) = spawn(
            Path::new("."),
            &args(&["hash-object", "--stdin"]),
            Some(Vec::new()),
        )
        .unwrap();
        killer.kill();
        let finished = running.finish(|_| {}).unwrap();
        // 被杀掉或者读到空输入正常结束都可以，关键是不会卡住
        assert!(finished.elapsed < Duration::from_secs(10));
    }

    #[test]
    fn 最外层退出了_占着输出的子进程也结束() {
        // 别名里的 shell 把 sleep 放到后台就退出，git 跟着退出；sleep 还占着标准输出，finish 不会返回
        let (running, killer) = spawn(
            Path::new("."),
            &args(&["-c", "alias.frbg=!sleep 30 &", "frbg"]),
            None,
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        let started = Instant::now();
        killer.kill();
        running.finish(|_| {}).unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "后台的子进程没被结束"
        );
    }

    /// 提交后的钩子里 `npm install &`：git 退了就算完，后台的不等也不结束。
    #[test]
    fn 钩子留在后台的不等_也不结束() {
        let dir = std::env::temp_dir().join(format!("fr-left-behind-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let said = Arc::new(Mutex::new(Vec::new()));
        let heard = said.clone();
        let on = Box::new(move |chunk: &[u8]| heard.lock().unwrap().extend_from_slice(chunk));
        let script = "!f() { (sleep 3; echo late; echo late >&2; echo ok > done.txt) & echo out; echo err >&2; }; f";
        let alias = format!("alias.frleft={script}");
        let line = args(&["-c", &alias, "frleft"]);
        let (running, _) = spawn_with(&dir, &line, None, Some(on)).unwrap();
        let started = Instant::now();
        let mut out = Vec::new();
        let finished = running
            .finish(|chunk| out.extend_from_slice(chunk))
            .unwrap();
        assert!(
            started.elapsed() < Duration::from_millis(2900),
            "{:?}",
            started.elapsed()
        );
        assert_eq!((finished.code, finished.stderr.as_str()), (Some(0), "err"));
        assert_eq!(String::from_utf8_lossy(&out).trim(), "out");
        // 它接着干完；再说的话不往外报了
        while !dir.join("done.txt").is_file() {
            assert!(started.elapsed() < Duration::from_secs(20), "后台的没了");
            std::thread::sleep(Duration::from_millis(50));
        }
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(String::from_utf8_lossy(&said.lock().unwrap()).trim(), "err");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 等结束时取消拿得到锁() {
        // 标准输入输出都不接：等的那一头一直在等进程结束，取消要插得进去
        let mut cmd = crate::git::command(
            Path::new("."),
            &args(&["-c", "alias.frwait=!sleep 30", "frwait"]),
        );
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let (tree, _) = Tree::spawn(&mut cmd).unwrap();
        let killer = tree.killer();
        let waiting = std::thread::spawn(move || tree.wait().unwrap());
        std::thread::sleep(Duration::from_millis(500));
        let started = Instant::now();
        killer.kill();
        waiting.join().unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "取消被等结束挡住了"
        );
    }

    /// 常驻进程升级时结束了对话程序就退出：结束的线程没跑完，程序留了下来（2.13.0）。
    #[cfg(windows)]
    #[test]
    fn 退出前等得到另起的线程把进程树结束完() {
        let mut cmd = Command::new("cmd.exe");
        cmd.args(["/d", "/c", "ping -n 30 127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let (tree, _) = Tree::spawn(&mut cmd).unwrap();
        let reaper = tree.clone();
        std::thread::spawn(move || reaper.wait());
        std::thread::sleep(Duration::from_millis(500));
        tree.killer().kill();
        wait_kills(Duration::from_secs(10));
        assert!(tree.proc().reaped, "返回时已经结束、回收");
    }

    #[test]
    fn 没人等的进程结束后也回收() {
        let mut cmd = crate::git::command(
            Path::new("."),
            &args(&["-c", "alias.frwait=!sleep 30", "frwait"]),
        );
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let (tree, _) = Tree::spawn(&mut cmd).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        tree.killer().end();
        let started = Instant::now();
        while !tree.proc().reaped {
            assert!(started.elapsed() < Duration::from_secs(10), "没有回收");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
