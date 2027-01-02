//! 终端里除了 shell 还有什么程序在跑（`term.programs`也随终端列表推）。客户端结束、重启
//! 终端前用它决定要不要先问：只看有没有输出不够，Claude Code 这类程序在后台干活时屏幕上可以很久不动。
//! 会话页、仓库终端页的侧栏按它画终端的图标，也按它认出 AI 助手（静默久了提醒待查看）。
//!
//! - Linux：伪终端的前台那一组进程不是 shell 自己，就是有程序在跑，名字取这一组的组长。后台的作业
//!   不算：zsh 的提示符插件（gitstatusd 这类）一直挂在后台，算上的话 shell 闲着也像在跑东西。
//! - Windows：没有前台进程组，看 shell 起的子进程。只替别的程序开路的（[`WRAPPERS`]、[`RUNNERS`]）
//!   看它起的程序。Git Bash 里有的程序从 shell 往下找不到（npm 装的命令就是），照连着的控制台认
//!   （[`Procs::strays`]）。
//! - Windows 上跑到终端作业外面的（[`escaped`]）、Linux 上 AI 程序留在后台的（[`left`]）另外认：不列在这里，
//!   结束会话时一起结束。
//! - npm 装的命令报命令名，不报 node（[`npm_command`]）：Windows 上敲 `codex` 运行的是 npm 生成的
//!   `.ps1`、`.cmd` 包装，里面用 node 运行包里的脚本（Codex 的 node 下面才是 `codex.exe`）；Linux 上
//!   没改进程名的（Gemini CLI、旧版 Node 上的 Codex）也叫 node。

#[cfg(windows)]
pub mod escaped;
#[cfg(any(target_os = "linux", test))]
pub mod left;
pub mod whose;

use fr_core::program::Program;

/// 环境变量：会话的标记，照它认出跑到终端外面的程序是哪个会话里的（[`escaped`]、[`left`]）。名字里不能有 KEY、
/// TOKEN 这类字：Codex 运行命令时把它们去掉。
pub const MARK: &str = "KUAI_TERM_MARK";

/// 各个终端共用的后台程序：谁先用到就在谁的终端里，别的终端照它写的文件接着用。
#[cfg(any(windows, target_os = "linux"))]
const SHARED: [&str; 7] = [
    "ssh-agent",
    "gpg-agent",
    "keyboxd",
    "scdaemon",
    "dirmngr",
    "tmux",
    "screen",
];

/// 命令行说了不开窗口（Chrome、Edge 的 `--headless`）。
#[cfg(any(windows, target_os = "linux"))]
fn headless(args: &[String]) -> bool {
    (args.iter().skip(1)).any(|arg| arg == "--headless" || arg.starts_with("--headless="))
}

/// 前台那一组进程不是 shell 自己时，返回它的名字；shell 在等输入时是空的。查不到名字（/proc 挂了
/// hidepid 看不到别的用户的进程、组长刚退出）时是一个空串：客户端照样当作有程序在跑，结束前先问，
/// 只是确认框里写不出名字。
#[cfg(unix)]
pub fn foreground(fd: std::os::fd::RawFd, shell: i32) -> Vec<String> {
    let mut group: libc::pid_t = 0;
    // SAFETY: 只读伪终端的前台进程组号，group 是有效的指针
    let got = unsafe { libc::ioctl(fd, libc::TIOCGPGRP as _, &mut group) };
    if got != 0 || group <= 1 || group == shell {
        return Vec::new();
    }
    vec![group_name(group).unwrap_or_default()]
}

/// 一组进程的名字：组长一般就是命令本身；组长先退了就找组里别的。组里一个进程都没有了是 None。
/// node 这类运行的是 npm 装的命令时是命令名（见 [`npm_name`]）。
#[cfg(target_os = "linux")]
fn group_name(group: i32) -> Option<String> {
    let name = |pid: i32| comm(pid).map(|comm| npm_name(pid, comm));
    if let Some(found) = name(group) {
        return Some(found);
    }
    std::fs::read_dir("/proc")
        .ok()?
        .flatten()
        .find_map(|entry| {
            let pid: i32 = entry.file_name().to_str()?.parse().ok()?;
            (pgrp_of(pid)? == group).then(|| name(pid)).flatten()
        })
}

/// 读不了 /proc 的系统上不知道名字，只知道有程序在跑。
#[cfg(all(unix, not(target_os = "linux")))]
fn group_name(_group: i32) -> Option<String> {
    Some(String::new())
}

/// 进程名。不是 UTF-8 的照样给（换掉认不出的字节），不当成查不到。
#[cfg(target_os = "linux")]
fn comm(pid: i32) -> Option<String> {
    let bytes = std::fs::read(format!("/proc/{pid}/comm")).ok()?;
    let name = String::from_utf8_lossy(&bytes)
        .trim_end_matches('\n')
        .to_string();
    if !MAIN_THREADS.contains(&name.as_str()) {
        return Some(name);
    }
    let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok();
    let exe = exe.and_then(|exe| Some(exe.file_name()?.to_string_lossy().into_owned()));
    // 运行着的时候文件被换掉了（升级），名字后面多这几个字
    let exe = exe.map(|exe| exe.trim_end_matches(" (deleted)").to_string());
    Some(exe.unwrap_or_else(|| "node".into()))
}

/// 新版 Node 给主线程起了名字，Linux 上进程名就是它：改照程序文件的名字。
#[cfg(target_os = "linux")]
const MAIN_THREADS: [&str; 2] = ["MainThread", "node-MainThread"];

/// 进程名是 node 这类（[`SCRIPT_HOSTS`]），运行的又是 npm 装的命令时换成命令名；别的照旧。
#[cfg(target_os = "linux")]
fn npm_name(pid: i32, comm: String) -> String {
    if !SCRIPT_HOSTS.contains(&comm.as_str()) {
        return comm;
    }
    let args = cmdline(pid);
    if args.is_empty() {
        return comm;
    }
    command_of(&args).unwrap_or(comm)
}

/// `/proc/<pid>/cmdline` 拆成的参数。读不出是空的。
#[cfg(target_os = "linux")]
fn cmdline(pid: i32) -> Vec<String> {
    let Ok(bytes) = std::fs::read(format!("/proc/{pid}/cmdline")) else {
        return Vec::new();
    };
    bytes
        .split(|byte| *byte == 0)
        .filter(|arg| !arg.is_empty())
        .map(|arg| String::from_utf8_lossy(arg).into_owned())
        .collect()
}

/// `/proc/<pid>/stat` 里的进程组号。名字在括号里、可能带空格和括号，从最后一个 `)` 往后数：
/// 状态、父进程号、进程组号。
#[cfg(target_os = "linux")]
fn pgrp_of(pid: i32) -> Option<i32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    parse_pgrp(&stat)
}

#[cfg(any(target_os = "linux", test))]
fn parse_pgrp(stat: &str) -> Option<i32> {
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(2)?.parse().ok()
}

/// 一次看好几个终端时共用的进程表：Windows 上拍一次快照，各个终端都从里面找（终端列表每秒看一次，
/// 不能一个终端拍一次）；别的系统用不着。
#[derive(Default)]
pub struct Procs {
    #[cfg(windows)]
    all: Vec<Proc>,
    /// 控制台主机的进程号 → 连着它的进程，用到时才查
    #[cfg(windows)]
    consoles: std::sync::OnceLock<std::collections::HashMap<u32, Vec<u32>>>,
    /// 读过的终端标记，见 [`escaped`]
    #[cfg(windows)]
    marks: std::sync::Mutex<std::collections::HashMap<u32, Option<String>>>,
}

impl Procs {
    pub fn take() -> Procs {
        Procs {
            #[cfg(windows)]
            all: win::snapshot(),
            #[cfg(windows)]
            consoles: Default::default(),
            #[cfg(windows)]
            marks: Default::default(),
        }
    }

    /// Git Bash（MSYS2、Cygwin 也是）终端 `shell` 里从它往下找不到的程序。bash 起另一个 MSYS 程序（npm 给它
    /// 的包装脚本用的 sh，还有 vim、less、winpty）时，中间那个进程随即退出，父子关系断了：照连着的是不是同一个
    /// 控制台认，当作 shell 自己起的。脱离了终端的后台服务（ssh-agent）没连着，不算。
    #[cfg(windows)]
    fn strays(&self, shell: u32) -> Vec<u32> {
        let find = |pid: u32| self.all.iter().find(|p| p.pid == pid);
        let posix = |name: &str| ["bash", "sh", "zsh", "fish", "dash"].contains(&name);
        if !find(shell).is_some_and(|top| posix(&plain(&top.name))) {
            return Vec::new();
        }
        let Some(console) = win::console_host(shell) else {
            return Vec::new();
        };
        let consoles = self.consoles.get_or_init(|| {
            let mut found: std::collections::HashMap<u32, Vec<u32>> = Default::default();
            for pid in self.all.iter().map(|p| p.pid) {
                if let Some(host) = win::console_host(pid) {
                    found.entry(host).or_default().push(pid);
                }
            }
            found
        });
        let near = consoles.get(&console).map_or(&[][..], Vec::as_slice);
        let parent = |pid: u32| find(pid).map(|p| p.ppid);
        unlinked(near, shell, parent, win::created, win::msys)
    }
}

/// 连着同一个控制台的 `near` 里，父进程不在了的 MSYS 程序。号被别的进程用了的（比它晚启动）也是不在了。
#[cfg(any(windows, test))]
fn unlinked(
    near: &[u32],
    shell: u32,
    parent: impl Fn(u32) -> Option<u32>,
    created: impl Fn(u32) -> Option<u64>,
    msys: impl Fn(u32) -> bool,
) -> Vec<u32> {
    let linked = |pid: u32| {
        let up = parent(pid).filter(|up| near.contains(up));
        up.is_some_and(|up| !matches!((created(up), created(pid)), (Some(up), Some(at)) if up > at))
    };
    (near.iter().copied())
        .filter(|pid| *pid != shell && !linked(*pid) && msys(*pid))
        .collect()
}

/// shell 起的子进程的名字（见 [`pick`]）。拍不了进程快照时不知道里面有什么：给一个空串，客户端
/// 当作有程序在跑，结束前先问。
#[cfg(windows)]
pub fn children(procs: &Procs, shell: u32) -> Vec<String> {
    if procs.all.is_empty() {
        return vec![String::new()];
    }
    let strays = procs.strays(shell);
    let mut names = pick(&procs.all, shell, win::created, win::image, win::command);
    add(
        &mut names,
        inside(&procs.all, &strays, win::created, win::command),
    );
    names
}

/// 往上最多数几层父进程（[`descends`]）：Claude Code 经 npm 的包装起是 pwsh → cmd → node 三四层。
const ANCESTRY: usize = 12;

/// `pid` 是不是 `shell` 起的（它自己、它的父进程……往上数到 `shell`，最多 [`ANCESTRY`] 层）。对话视图
/// 用它认出 Claude Code 登记的会话是哪个终端里的（`chat.rs`）。查不到的（进程已经退出、读不了）不算。
pub fn descends(procs: &Procs, pid: u32, shell: u32) -> bool {
    #[cfg(windows)]
    {
        let strays = procs.strays(shell);
        let parent = |pid: u32| match strays.contains(&pid) {
            true => Some(shell),
            false => procs.all.iter().find(|p| p.pid == pid).map(|p| p.ppid),
        };
        ancestry(pid, shell, parent, win::created)
    }
    #[cfg(target_os = "linux")]
    {
        let _ = procs;
        let parent = |pid: u32| {
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
            parse_ppid(&stat)
        };
        ancestry(pid, shell, parent, |_| None)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (procs, pid, shell);
        false
    }
}

/// 从 `pid` 往上数父进程，数到 `shell` 是真。`created` 查启动时间（查不到是 None）：父进程比子进程晚
/// 启动，说明原来的父进程退了、号被别的进程用了，不再往上数。
#[cfg(any(windows, target_os = "linux", test))]
fn ancestry(
    pid: u32,
    shell: u32,
    parent: impl Fn(u32) -> Option<u32>,
    created: impl Fn(u32) -> Option<u64>,
) -> bool {
    let mut at = pid;
    for _ in 0..ANCESTRY {
        if at == shell {
            return true;
        }
        let Some(up) = parent(at).filter(|up| *up != at && *up != 0) else {
            return false;
        };
        if let (Some(child), Some(born)) = (created(at), created(up))
            && born > child
        {
            return false;
        }
        at = up;
    }
    at == shell
}

/// `pid` 的父进程。比它晚启动的不是（原来的父进程退了，号被别的进程用了）。
#[cfg(windows)]
pub fn parent(procs: &Procs, pid: u32) -> Option<u32> {
    let up = procs.all.iter().find(|p| p.pid == pid)?.ppid;
    let later = (win::created(pid).zip(win::created(up))).is_some_and(|(at, born)| born > at);
    (up != pid && up != 0 && !later).then_some(up)
}

/// 脱离了终端的程序：启动它时要求不带控制台（`DETACHED_PROCESS`）。看不见的控制台也是控制台；窗口
/// 程序本来就没有，不算。读不了的不算。
#[cfg(windows)]
pub fn detached(pid: u32) -> bool {
    win::console(pid) == Some(false)
}

/// 有自己的控制台，不是终端的那个：起它时要求了一个看不见的（`CREATE_NO_WINDOW`）。
#[cfg(windows)]
pub fn own_console(procs: &Procs, pid: u32) -> bool {
    win::console_host(pid).and_then(|host| parent(procs, host)) == Some(pid)
}

/// 是 kuaid（按程序文件的名字，哪个版本都算）。
#[cfg(windows)]
pub fn is_kuaid(procs: &Procs, pid: u32) -> bool {
    let me = crate::exe().ok();
    let me = me.as_ref().and_then(|exe| exe.file_name()?.to_str());
    let name = (procs.all.iter()).find(|p| p.pid == pid).map(|p| &p.name);
    name.zip(me)
        .is_some_and(|(name, me)| name.eq_ignore_ascii_case(me))
}

/// 是 shell（按程序名）。
#[cfg(windows)]
pub fn is_shell(procs: &Procs, pid: u32) -> bool {
    let name = (procs.all.iter())
        .find(|p| p.pid == pid)
        .map(|p| plain(&p.name));
    name.is_some_and(|name| shell_name(&name))
}

/// `shell` 起的进程（子进程、孙进程……，往下最多 [`ANCESTRY`] 层，不含它自己）。对话视图在默认目录里
/// 找不到 Claude Code 的登记时，挨个看它们用的配置目录（`chat.rs`）。
pub fn descendants(procs: &Procs, shell: u32) -> Vec<u32> {
    #[cfg(windows)]
    {
        let strays = procs.strays(shell);
        let up = |p: &Proc| {
            if strays.contains(&p.pid) {
                shell
            } else {
                p.ppid
            }
        };
        let all: Vec<(u32, u32)> = procs.all.iter().map(|p| (p.pid, up(p))).collect();
        subtree(&all, shell, win::created)
    }
    #[cfg(target_os = "linux")]
    {
        let _ = procs;
        // 父进程退了的会过继给别的进程，父进程号不会是别人用过的旧号，不用看启动时间
        let all: Vec<(u32, u32)> = std::fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let pid: u32 = entry.file_name().to_str()?.parse().ok()?;
                let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
                Some((pid, parse_ppid(&stat)?))
            })
            .collect();
        subtree(&all, shell, |_| None)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (procs, shell);
        Vec::new()
    }
}

/// 进程表 `all`（进程号、父进程号）里 `shell` 下面的进程。`created` 查启动时间：比父进程早启动的
/// 不是它起的（父进程号是之前用过这个号的进程留下的）。
#[cfg(any(windows, target_os = "linux", test))]
fn subtree(all: &[(u32, u32)], shell: u32, created: impl Fn(u32) -> Option<u64>) -> Vec<u32> {
    let mut found = Vec::new();
    let mut level = vec![shell];
    for _ in 0..ANCESTRY {
        let mut next = Vec::new();
        for parent in level {
            let born = created(parent);
            for &(pid, _) in all
                .iter()
                .filter(|(pid, ppid)| *ppid == parent && *pid != parent)
            {
                let early = born.zip(created(pid)).is_some_and(|(born, at)| at < born);
                if !early && pid != shell && !found.contains(&pid) {
                    found.push(pid);
                    next.push(pid);
                }
            }
        }
        if next.is_empty() {
            break;
        }
        level = next;
    }
    found
}

/// 进程名（小写、去掉 `.exe`）是 shell 的（[`fr_core::shell`]）。
#[cfg(any(windows, target_os = "linux", test))]
fn shell_name(name: &str) -> bool {
    fr_core::task::Shell::of_program("", name).is_some()
}

/// 程序启动后这么久以内起的 shell 不算它在跑的命令：MCP 服务这类常驻的辅助进程在程序启动时就起；AI 程序跑
/// 命令前至少要等模型回一次话。起得慢的另外认，见 [`serving`]。
#[cfg(any(windows, target_os = "linux", test))]
const HELPER_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// 起它的 shell 已经退了的后台命令在做什么（[`escaped::loose`]）。
#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Behind {
    /// 没有命令在跑
    None,
    /// 只有等人来连的：开发服务器、Gradle 的守护进程
    Serving,
    /// 有在做事的
    Working,
}

/// 终端的 `shell` 里运行的程序下面有没有命令在跑：[`commands`]，Windows 上还有起它的 shell 已经退了的
/// （`nohup … &`，只等人来连的不算，见 [`left_running`]）。定时任务用它判断回答完、闲着的 AI 程序是不是在等
/// 后台命令。拍不了进程快照时当作在跑。
pub fn commands_running(procs: &Procs, shell: u32) -> bool {
    #[cfg(windows)]
    if procs.all.is_empty() || escaped::loose(procs, shell) == Behind::Working {
        return true;
    }
    !commands(procs, shell).is_empty()
}

/// 程序起的命令在做什么。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Commands {
    None,
    Working,
    /// 每一条都有进程听着口：开发服务器，也可能是正好听一下口的测试，要接着看它们忙不忙
    Serving(Load),
}

/// 几条命令的所有进程，和它们一共用了多少 CPU 时间。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Load {
    pub pids: std::collections::BTreeSet<u32>,
    pub cpu: std::time::Duration,
}

/// 终端的 `shell` 里运行的程序起的、跑了 `age` 以上的命令在做什么。Windows 上拍不了进程快照时当作在做事。
pub fn commands_doing(procs: &Procs, shell: u32, age: std::time::Duration) -> Commands {
    #[cfg(windows)]
    if procs.all.is_empty() {
        return Commands::Working;
    }
    let mut tops = commands(procs, shell);
    let before = fr_core::store::now_ms().saturating_sub(age.as_millis() as u64);
    tops.retain(|pid| process_started(*pid).is_none_or(|at| at <= before));
    if tops.is_empty() {
        return Commands::None;
    }
    #[cfg(windows)]
    let serving = escaped::all_serve(procs, &tops);
    #[cfg(target_os = "linux")]
    let serving: Option<std::collections::BTreeSet<u32>> = {
        let whole = |top: &u32| std::iter::once(*top).chain(descendants(procs, *top));
        let sockets = listening_sockets();
        (tops
            .iter()
            .all(|top| whole(top).any(|pid| holds_any(pid, &sockets))))
        .then(|| tops.iter().flat_map(whole).collect())
    };
    #[cfg(not(any(windows, target_os = "linux")))]
    let serving: Option<std::collections::BTreeSet<u32>> = None;
    serving.map_or(Commands::Working, |pids| {
        let cpu = pids.iter().filter_map(|pid| cpu_time(*pid)).sum();
        Commands::Serving(Load { pids, cpu })
    })
}

/// 进程 `pid` 到现在用了多少 CPU 时间。
fn cpu_time(pid: u32) -> Option<std::time::Duration> {
    #[cfg(windows)]
    {
        // 一格 100 纳秒
        Some(std::time::Duration::from_nanos(win::cpu(pid)? * 100))
    }
    #[cfg(target_os = "linux")]
    {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // SAFETY: 只读一个系统常量
        let tick = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) }).ok()?;
        Some(std::time::Duration::from_millis(
            parse_cpu(&stat)? * 1000 / tick.max(1),
        ))
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = pid;
        None
    }
}

/// `/proc/<pid>/stat` 里的 CPU 时间（用户态、内核态，时钟滴答数，第 14、15 项）。
#[cfg(any(target_os = "linux", test))]
fn parse_cpu(stat: &str) -> Option<u64> {
    let mut words = stat[stat.rfind(')')? + 1..].split_whitespace().skip(11);
    Some(words.next()?.parse::<u64>().ok()? + words.next()?.parse::<u64>().ok()?)
}

/// 进程 `pid` 开着 `sockets` 里的套接字。
#[cfg(target_os = "linux")]
fn holds_any(pid: u32, sockets: &std::collections::HashSet<String>) -> bool {
    let files = std::fs::read_dir(format!("/proc/{pid}/fd"));
    (files.into_iter().flatten().flatten())
        .filter_map(|file| std::fs::read_link(file.path()).ok())
        .any(|to| (to.to_str().and_then(socket_of)).is_some_and(|id| sockets.contains(id)))
}

/// `socket:[123]` 里的号。
#[cfg(any(target_os = "linux", test))]
pub fn socket_of(link: &str) -> Option<&str> {
    link.strip_prefix("socket:[")?.strip_suffix(']')
}

/// 在听着口的 TCP 套接字的号。
#[cfg(target_os = "linux")]
fn listening_sockets() -> std::collections::HashSet<String> {
    (["/proc/net/tcp", "/proc/net/tcp6"].iter())
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .flat_map(|table| parse_listening(&table))
        .collect()
}

/// `/proc/net/tcp` 里在听着的（状态是第 4 列，`0A`）的套接字号（第 10 列）。
#[cfg(any(target_os = "linux", test))]
fn parse_listening(table: &str) -> Vec<String> {
    (table.lines().skip(1))
        .filter_map(|line| {
            let mut words = line.split_whitespace().skip(3);
            (words.next()? == "0A").then(|| words.nth(5))?
        })
        .map(str::to_string)
        .collect()
}

/// 终端的 `shell` 里运行的程序启动 [`HELPER_GRACE`] 以后起的 shell，一条命令一个：Claude Code 的后台任务、
/// Codex 的后台终端都是这样。
fn commands(procs: &Procs, shell: u32) -> Vec<u32> {
    #[cfg(windows)]
    {
        let below = descendants(procs, shell);
        let strays = procs.strays(shell);
        let find = |pid: u32| procs.all.iter().find(|p| p.pid == pid);
        commands_in(
            &below,
            shell,
            |pid| match strays.contains(&pid) {
                true => Some(shell),
                false => find(pid).map(|p| p.ppid),
            },
            |pid| find(pid).map(|p| plain(&p.name)),
            win::created,
            process_args,
            // FILETIME 是 100 纳秒一格
            HELPER_GRACE.as_secs() * 10_000_000,
        )
    }
    #[cfg(target_os = "linux")]
    {
        let below = descendants(procs, shell);
        let stat = |pid: u32| std::fs::read_to_string(format!("/proc/{pid}/stat")).ok();
        // SAFETY: 只读一个系统常量
        let tick = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) })
            .ok()
            .filter(|tick| *tick > 0)
            .unwrap_or(100);
        commands_in(
            &below,
            shell,
            |pid| parse_ppid(&stat(pid)?),
            |pid| parse_comm(&stat(pid)?).map(|name| plain(&name)),
            |pid| parse_start(&stat(pid)?),
            process_args,
            HELPER_GRACE.as_secs() * tick,
        )
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (procs, shell);
        Vec::new()
    }
}

/// 终端里有起它的 shell 已经退了的后台命令，等人来连的（开发服务器）也算：休眠会把它们一起结束。只有
/// Windows 上认得出；Linux 上休眠不结束它们。
pub fn left_running(procs: &Procs, shell: u32) -> bool {
    #[cfg(windows)]
    {
        escaped::loose(procs, shell) != Behind::None
    }
    #[cfg(not(windows))]
    {
        let _ = (procs, shell);
        false
    }
}

/// `root` 和它下面的进程一共占的私有内存（Windows 是私有提交，Linux 是 RssAnon）：休眠对话会话时
/// 写「释放多少」。读不出的进程不算，一个也读不出是 None。
pub fn tree_memory(procs: &Procs, root: u32) -> Option<u64> {
    let all = std::iter::once(root).chain(descendants(procs, root));
    #[cfg(windows)]
    let sizes: Vec<u64> = all.filter_map(win::private_bytes).collect();
    #[cfg(target_os = "linux")]
    let sizes: Vec<u64> = all
        .filter_map(|pid| {
            let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
            parse_rss_anon(&status)
        })
        .collect();
    #[cfg(not(any(windows, target_os = "linux")))]
    let sizes: Vec<u64> = all.filter_map(|_| None).collect();
    (!sizes.is_empty()).then(|| sizes.iter().sum())
}

/// `/proc/<pid>/status` 里的 `RssAnon`（字节）。
#[cfg(any(target_os = "linux", test))]
fn parse_rss_anon(status: &str) -> Option<u64> {
    let line = status.lines().find(|line| line.starts_with("RssAnon:"))?;
    let kb: u64 = line["RssAnon:".len()..]
        .trim()
        .trim_end_matches("kB")
        .trim()
        .parse()
        .ok()?;
    Some(kb * 1024)
}

/// 进程名小写、去掉 `.exe`。
#[cfg(any(windows, target_os = "linux", test))]
fn plain(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    lower.strip_suffix(".exe").unwrap_or(&lower).to_string()
}

/// `shell` 下面的进程 `below` 里程序起的命令（见 [`commands`]），各给最上面的那个 shell：是 shell，往上找最近的
/// 不是 shell 的进程（起它的程序），它比那个程序晚启动 `grace` 以上。一直到终端的 shell 都是 shell 的
/// 不算：npm 的 `.cmd` 包装、在终端里敲的脚本；起 MCP 服务的也不算（见 [`serving`]）。`born` 是启动时间，
/// 单位和 `grace` 一样；查不到的当作在跑。`args` 是命令行拆成的参数。
#[cfg(any(windows, target_os = "linux", test))]
fn commands_in(
    below: &[u32],
    shell: u32,
    parent: impl Fn(u32) -> Option<u32>,
    name: impl Fn(u32) -> Option<String>,
    born: impl Fn(u32) -> Option<u64>,
    args: impl Fn(u32) -> Vec<String>,
    grace: u64,
) -> Vec<u32> {
    let is_shell = |pid: u32| name(pid).is_some_and(|name| shell_name(&name));
    let top = |pid: u32| {
        let mut at = pid;
        for _ in 0..ANCESTRY {
            let up = parent(at).filter(|up| *up != at && *up != shell)?;
            if !is_shell(up) {
                let late = match (born(pid), born(up)) {
                    (Some(command), Some(program)) => command >= program.saturating_add(grace),
                    _ => true,
                };
                let named = |pid: u32| name(pid).unwrap_or_default();
                // Claude Code 的 PowerShell 工具：`cmd /c "chcp 65001 & pwsh …"`
                let powershell = named(at) == "cmd"
                    && matches!(&named(pid)[..], "pwsh" | "powershell")
                    && !runs_package(&args(at));
                let hired =
                    !powershell && serving(&named(at), || args(at), &named(up), || args(up));
                return (late && !hired).then_some(at);
            }
            at = up;
        }
        None
    };
    let mut tops: Vec<u32> = (below.iter())
        .filter(|pid| is_shell(**pid))
        .filter_map(|pid| top(*pid))
        .collect();
    tops.sort_unstable();
    tops.dedup();
    tops
}

/// 程序 `starter` 起的 `shell` 是用来起 MCP 服务的，不是在跑命令。电脑忙、npx 要现下载时，它们比程序晚起
/// 好几秒，只看时间会当成命令，终端就一直休眠不了、定时任务一直不算做完：
///
/// - Windows 上 Claude Code、Codex、OpenCode、Antigravity CLI 跑命令用 bash、PowerShell，`cmd` 只用来起
///   `.cmd`、`.bat` 的服务；
/// - 别的程序经 `cmd /c npx …` 起的；
/// - npx 自己为了运行装好的包再起的那个 shell。
#[cfg(any(windows, target_os = "linux", test))]
fn serving(
    shell: &str,
    shell_args: impl Fn() -> Vec<String>,
    starter: &str,
    starter_args: impl Fn() -> Vec<String>,
) -> bool {
    let by_cmd = shell == "cmd"
        && (matches!(starter, "claude" | "codex" | "opencode" | "agy")
            || runs_package(&shell_args()));
    by_cmd || (starter == "node" || starter.starts_with("npm")) && runs_package(&starter_args())
}

/// 命令行 `args` 是现取一个包来运行的：`npx …`、`cmd /c npx …`、`node …/npx-cli.js …`，Linux 上 npx 把
/// 自己的标题改成 `npm exec …`。
#[cfg(any(windows, target_os = "linux", test))]
fn runs_package(args: &[String]) -> bool {
    let line = args.join(" ").to_ascii_lowercase();
    // cmd 的参数里带着引号和它的转义符 ^；`/d` 这类开关跳过
    let words: Vec<&str> = (line.split([' ', '"', '^']))
        .filter(|word| !word.is_empty() && !(word.starts_with('/') && !word[1..].contains('/')))
        .map(|word| word.rsplit(['/', '\\']).next().unwrap_or(word))
        .map(|word| word.split('.').next().unwrap_or(word))
        .take(5)
        .collect();
    (words.iter()).any(|word| matches!(*word, "npx" | "npx-cli" | "uvx" | "bunx" | "pnpx"))
        || words.starts_with(&["npm", "exec"])
}

/// `/proc/<pid>/stat` 里的进程名（括号里的）。
#[cfg(any(target_os = "linux", test))]
fn parse_comm(stat: &str) -> Option<String> {
    let start = stat.find('(')? + 1;
    let end = stat.rfind(')')?;
    Some(stat.get(start..end)?.to_string())
}

/// `/proc/<pid>/stat` 里的启动时间（开机以来的时钟滴答数，第 22 项）。
#[cfg(any(target_os = "linux", test))]
fn parse_start(stat: &str) -> Option<u64> {
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(19)?.parse().ok()
}

/// 进程 `pid` 启动时的程序名（小写、去掉 `.exe`）。查不到是 None。
///
/// Windows 上看进程表，不看程序文件现在叫什么：Claude Code 自动更新时把正在跑的改名成
/// `claude.exe.old.<时刻>.<进程号>`。
pub fn started_as(procs: &Procs, pid: u32) -> Option<String> {
    #[cfg(windows)]
    {
        let name = (procs.all.iter().find(|entry| entry.pid == pid)?.name).to_lowercase();
        Some(name.strip_suffix(".exe").unwrap_or(&name).to_string())
    }
    #[cfg(target_os = "linux")]
    {
        let _ = procs;
        comm(pid as i32).map(|comm| comm.to_lowercase())
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (procs, pid);
        None
    }
}

/// 进程 `pid` 算作哪个程序：[`started_as`]；node 这类运行的是 npm 装的命令时是那个命令（和终端列表报的
/// 名字同一套认法）。查不到是 None。
pub fn process_name(procs: &Procs, pid: u32) -> Option<String> {
    #[cfg(windows)]
    {
        let name = started_as(procs, pid)?;
        match SCRIPT_HOSTS.contains(&name.as_str()) {
            true => Some(win::command(pid).unwrap_or(name)),
            false => Some(name),
        }
    }
    #[cfg(target_os = "linux")]
    {
        let _ = procs;
        comm(pid as i32).map(|comm| npm_name(pid as i32, comm))
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (procs, pid);
        None
    }
}

/// `shell` 起的进程里 AI 程序 `program` 自己的那个（不是包装脚本），由近到远头一个。
pub fn find_program(procs: &Procs, shell: u32, program: Program) -> Option<u32> {
    (descendants(procs, shell).into_iter()).find(|pid| is_program(procs, *pid, program))
}

/// 进程 `pid` 是 AI 程序 `program`。
pub fn is_program(procs: &Procs, pid: u32, program: Program) -> bool {
    process_name(procs, pid).is_some_and(|name| Program::by_bin(&name) == Some(program))
}

/// 进程 `pid` 是 AI 程序的后台服务（程序表的 [`fr_core::program::Term::service`]）。
pub fn is_service(procs: &Procs, pid: u32) -> bool {
    let program = process_name(procs, pid).and_then(|name| Program::by_bin(&name));
    program.is_some_and(|program| serves(program, &process_args(pid)))
}

/// 命令行 `args` 是 `program` 的后台服务。
fn serves(program: Program, args: &[String]) -> bool {
    let words = program.term.service;
    !words.is_empty() && args.windows(words.len()).skip(1).any(|at| at == words)
}

/// 进程的命令行拆成的参数（第一个是程序）。读不出是空的。
pub fn process_args(pid: u32) -> Vec<String> {
    #[cfg(windows)]
    {
        win::command_line(pid)
            .map(|line| split_command_line(&line))
            .unwrap_or_default()
    }
    #[cfg(target_os = "linux")]
    {
        cmdline(pid as i32)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = pid;
        Vec::new()
    }
}

/// 进程什么时候启动的（1970 年以来的毫秒数）。查不到是 None。
pub fn process_started(pid: u32) -> Option<u64> {
    #[cfg(windows)]
    {
        // FILETIME：1601 年以来的 100 纳秒数
        const TO_1970_MS: u64 = 11_644_473_600_000;
        (win::created(pid)? / 10_000).checked_sub(TO_1970_MS)
    }
    #[cfg(target_os = "linux")]
    {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let ticks = parse_start(&stat)?;
        // SAFETY: 只读一个系统常量
        let tick = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) })
            .ok()
            .filter(|tick| *tick > 0)
            .unwrap_or(100);
        // 开机的时刻：`/proc/stat` 的 `btime`（秒）
        let boot = std::fs::read_to_string("/proc/stat").ok()?;
        let boot: u64 = (boot.lines())
            .find_map(|line| line.strip_prefix("btime "))?
            .trim()
            .parse()
            .ok()?;
        Some(boot * 1000 + ticks * 1000 / tick)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = pid;
        None
    }
}

/// 进程的程序文件的完整路径。打不开是 None。
#[cfg(windows)]
pub fn process_image(pid: u32) -> Option<String> {
    win::image(pid)
}

/// 结束 `born` 那时启动的进程 `pid`。已经退了的、打不开的是 false。
#[cfg(windows)]
pub fn end(pid: u32, born: u64) -> bool {
    win::end(pid, born)
}

/// `born` 那时启动的进程 `pid` 还在跑。
#[cfg(windows)]
pub fn running_still(pid: u32, born: u64) -> bool {
    win::running(pid, born)
}

/// 有没有一个在跑的 `exe` 是 `since` 以后启动的。
#[cfg(windows)]
pub fn started_after(exe: &std::path::Path, since: std::time::SystemTime) -> bool {
    // 路径的写法可能不一样（短文件名、大小写）
    let full = |path: &std::path::Path| std::fs::canonicalize(path).ok();
    let since = (since.duration_since(std::time::UNIX_EPOCH)).map_or(0, |at| at.as_millis() as u64);
    let (want, name) = (full(exe), exe.file_name().unwrap_or_default());
    win::snapshot().iter().any(|proc| {
        name.eq_ignore_ascii_case(&proc.name)
            && process_started(proc.pid).is_some_and(|started| started >= since)
            && win::image(proc.pid).is_some_and(|image| full(image.as_ref()) == want)
    })
}

/// 进程当前的工作目录。只有 Linux 读得到（`/proc/<pid>/cwd`），别的系统是 None。
pub fn process_cwd(pid: u32) -> Option<std::path::PathBuf> {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        None
    }
}

/// 正开着文件 `path` 的进程（只看得到本人的）；查不了是 None。Windows 上问一次一百毫秒左右，别反复问。
pub fn opened_by(path: &std::path::Path) -> Option<Vec<u32>> {
    #[cfg(windows)]
    {
        win::opened_by(path)
    }
    #[cfg(target_os = "linux")]
    {
        path.canonicalize().ok()?;
        opened_by_all(&[path]).pop()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = path;
        None
    }
}

/// 几个文件各被哪些进程开着，见 [`opened_by`]；查不了的是空的。
pub fn opened_by_all(paths: &[&std::path::Path]) -> Vec<Vec<u32>> {
    #[cfg(not(target_os = "linux"))]
    {
        let one = |path: &&std::path::Path| opened_by(path).unwrap_or_default();
        paths.iter().map(one).collect()
    }
    // 看一遍各个进程开着什么，几个文件一起对
    #[cfg(target_os = "linux")]
    {
        let mut by = vec![Vec::new(); paths.len()];
        let places: std::collections::HashMap<std::path::PathBuf, usize> = (paths.iter())
            .enumerate()
            .filter_map(|(at, path)| Some((path.canonicalize().ok()?, at)))
            .collect();
        if places.is_empty() {
            return by;
        }
        let all = std::fs::read_dir("/proc").into_iter().flatten().flatten();
        for pid in all.filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok()) {
            let open = std::fs::read_dir(format!("/proc/{pid}/fd"));
            for entry in open.into_iter().flatten().flatten() {
                let at = std::fs::read_link(entry.path()).ok();
                if let Some(at) = at.and_then(|path| places.get(&path))
                    && by[*at].last() != Some(&pid)
                {
                    by[*at].push(pid);
                }
            }
        }
        by
    }
}

/// 进程的环境变量 `name`；没设、读不到都是 None，要分开的用 [`process_var`]。
pub fn process_env(pid: u32, name: &str) -> Option<String> {
    process_var(pid, name).flatten()
}

/// 进程的环境变量 `name`（Linux 上是它启动时的）：没设是 `Some(None)`；读不到它的环境（进程没了、没有
/// 权限、macOS）是 None。
pub fn process_var(pid: u32, name: &str) -> Option<Option<String>> {
    #[cfg(target_os = "linux")]
    {
        let bytes = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
        // 刚起来、环境还没建好的，已经结束还没收的，读出来是空的
        if bytes.is_empty() {
            return None;
        }
        let prefix = format!("{name}=");
        Some(bytes.split(|byte| *byte == 0).find_map(|item| {
            let value = item.strip_prefix(prefix.as_bytes())?;
            Some(String::from_utf8_lossy(value).into_owned())
        }))
    }
    #[cfg(windows)]
    {
        Some(env_value(&win::environment(pid)?, name))
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = (pid, name);
        None
    }
}

/// 进程的全部环境变量（Linux 上是它启动时的）。读不到是 None。
pub fn process_vars(pid: u32) -> Option<Vec<(std::ffi::OsString, std::ffi::OsString)>> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::ffi::OsStrExt as _;
        let bytes = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
        let text = |bytes: &[u8]| std::ffi::OsStr::from_bytes(bytes).to_os_string();
        let pairs = bytes.split(|byte| *byte == 0).filter_map(|item| {
            let at = item.iter().position(|byte| *byte == b'=')?;
            (at > 0).then(|| (text(&item[..at]), text(&item[at + 1..])))
        });
        Some(pairs.collect()).filter(|all: &Vec<_>| !all.is_empty())
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt as _;
        let block = win::environment(pid)?;
        // 等号开头的是各个盘的当前目录
        let pairs = (block.split(|unit| *unit == 0))
            .take_while(|item| !item.is_empty())
            .filter_map(|item| {
                let at = item.iter().position(|unit| *unit == u16::from(b'='))?;
                let text = std::ffi::OsString::from_wide;
                (at > 0).then(|| (text(&item[..at]), text(&item[at + 1..])))
            });
        Some(pairs.collect())
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = pid;
        None
    }
}

/// Windows 的环境块（`名字=值` 一个接一个，各以 0 结尾，空的一个收尾）里 `name` 的值；名字不分大小写。
#[cfg(any(windows, test))]
fn env_value(block: &[u16], name: &str) -> Option<String> {
    (block.split(|unit| *unit == 0))
        .take_while(|item| !item.is_empty())
        .find_map(|item| {
            let item = String::from_utf16_lossy(item);
            let (found, value) = item.split_once('=')?;
            found.eq_ignore_ascii_case(name).then(|| value.to_string())
        })
}

/// `/proc/<pid>/stat` 里的父进程号（名字后面：状态、父进程号）。
#[cfg(any(target_os = "linux", test))]
fn parse_ppid(stat: &str) -> Option<u32> {
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(1)?.parse().ok()
}

/// 列进程时的一项。
#[cfg(any(windows, test))]
pub struct Proc {
    pub pid: u32,
    pub ppid: u32,
    /// 程序文件名，比如 `pwsh.exe`
    pub name: String,
}

/// 只替别的程序开路、自己不算一个程序的：cmd（npm 的 `.cmd` 包装、`cmd /c`）、sh（npm 给 Git Bash
/// 生成的包装）、Git Bash 里每个外部 Windows 程序上面垫着的那个 bash（fork 出来、等着它结束的）、
/// `env`，Git Bash 替 node、python 垫的 winpty，和又开了一层的 shell。下面有程序就报下面的，没有（在 pwsh 里又开了
/// cmd、闲着）报它自己。
#[cfg(any(windows, test))]
const WRAPPERS: &[&str] = &[
    "cmd",
    "sh",
    "bash",
    "env",
    "pwsh",
    "powershell",
    "winpty",
    "winpty-agent",
];

/// npm 装的命令里替别的命令开路的（npx、`npm exec`、`pnpm dlx`）：一样看它起的程序。
#[cfg(any(windows, test))]
const RUNNERS: &[&str] = &["npm", "npx", "pnpm", "pnpx", "yarn", "yarnpkg", "corepack"];

/// 往下最多看几层（npx 起 cmd、cmd 再起 node 是三层）。
#[cfg(any(windows, test))]
const DEPTH: usize = 6;

/// 从进程列表里挑出 shell 起的子进程，返回名字（小写、去掉 `.exe`，同名的只留一个）。
/// `created` 查进程什么时候启动的，`image` 查程序的完整路径，`command` 查 node 这类运行的是哪个
/// npm 装的命令（`win::command`），查不到都是 None。
///
/// - Git Bash 的 `bin\bash.exe` 只是个启动器，真的 shell 是它起的 `usr\bin\bash.exe`：开出来的那个
///   进程有个同名、路径不同的子进程时，看那个子进程的。同一个程序（在 pwsh 里又敲了 `pwsh`）闲着时
///   算在跑的程序。
/// - 每个子进程算作哪些程序见 [`running`]。
/// - `conhost.exe` 不算：不在伪控制台里的控制台程序各带一个，不是用户起的程序。
/// - 进程号会被重用：比父进程早启动的不是它的子进程（父进程号是之前用过这个号的进程留下的）。
#[cfg(any(windows, test))]
fn pick(
    all: &[Proc],
    shell: u32,
    created: impl Fn(u32) -> Option<u64>,
    image: impl Fn(u32) -> Option<String>,
    command: impl Fn(u32) -> Option<String>,
) -> Vec<String> {
    let kids = |parent: u32| kids_of(all, parent, &created);
    let Some(top) = all.iter().find(|p| p.pid == shell) else {
        return Vec::new();
    };
    let mut shell = top.pid;
    let launcher = kids(shell).into_iter().find(|kid| {
        kid.name.eq_ignore_ascii_case(&top.name)
            && matches!(
                (image(top.pid), image(kid.pid)),
                (Some(outer), Some(inner)) if !outer.eq_ignore_ascii_case(&inner)
            )
    });
    if let Some(inner) = launcher {
        shell = inner.pid;
    }
    let mut names = Vec::new();
    for kid in kids(shell) {
        add(&mut names, running(kid, &kids, &command, 0));
    }
    names
}

/// `parent` 起的进程，见 [`pick`]。
#[cfg(any(windows, test))]
fn kids_of<'a>(
    all: &'a [Proc],
    parent: u32,
    created: &impl Fn(u32) -> Option<u64>,
) -> Vec<&'a Proc> {
    let born = created(parent);
    all.iter()
        .filter(|p| p.ppid == parent && p.pid != parent)
        .filter(|p| !p.name.eq_ignore_ascii_case("conhost.exe"))
        .filter(|p| match (born, created(p.pid)) {
            (Some(born), Some(at)) => at >= born,
            // 打不开的（别的用户的、刚退出的）认不出是不是，算上：多问一句不要紧
            _ => true,
        })
        .collect()
}

/// 从 shell 往下找不到的 `strays`（[`Procs::strays`]）算作哪些在跑的程序。
#[cfg(any(windows, test))]
fn inside(
    all: &[Proc],
    strays: &[u32],
    created: impl Fn(u32) -> Option<u64>,
    command: impl Fn(u32) -> Option<String>,
) -> Vec<String> {
    let kids = |parent: u32| kids_of(all, parent, &created);
    let mut names = Vec::new();
    for stray in all.iter().filter(|p| strays.contains(&p.pid)) {
        add(&mut names, running(stray, &kids, &command, 0));
    }
    names
}

/// 一个进程算作哪些在跑的程序（名字小写、去掉 `.exe`）：node 这类运行的是 npm 装的命令时算那个命令；
/// 开路的（[`WRAPPERS`]、[`RUNNERS`]）下面有程序就算下面的，`depth` 是已经往下看了几层。
#[cfg(any(windows, test))]
fn running<'a>(
    entry: &Proc,
    kids: &dyn Fn(u32) -> Vec<&'a Proc>,
    command: &dyn Fn(u32) -> Option<String>,
    depth: usize,
) -> Vec<String> {
    let lower = entry.name.to_lowercase();
    let short = lower.strip_suffix(".exe").unwrap_or(&lower);
    let npm = if SCRIPT_HOSTS.contains(&short) {
        command(entry.pid)
    } else {
        None
    };
    let (own, opens) = match npm {
        Some(npm) => {
            let runner = RUNNERS.contains(&npm.as_str());
            (npm, runner)
        }
        None => (short.to_string(), WRAPPERS.contains(&short)),
    };
    if opens && depth < DEPTH {
        let mut inner = Vec::new();
        for kid in kids(entry.pid) {
            add(&mut inner, running(kid, kids, command, depth + 1));
        }
        if !inner.is_empty() {
            return inner;
        }
    }
    vec![own]
}

/// 名字加进列表，同名的只留一个。
#[cfg(any(windows, test))]
fn add(names: &mut Vec<String>, more: Vec<String>) {
    for name in more {
        if !names.contains(&name) {
            names.push(name);
        }
    }
}

/// 照 Windows 程序拆命令行的规矩（MSVC 运行库那一套）拆成参数：空格、制表符分开，引号里的不分；
/// 引号前面成对的反斜杠减半，单个的让引号成为字面的引号，别处的反斜杠照原样。第一个（程序路径）
/// 只看引号。
#[cfg(any(windows, test))]
fn split_command_line(line: &str) -> Vec<String> {
    let mut chars = line.chars().peekable();
    let mut program = String::new();
    if chars.next_if_eq(&'"').is_some() {
        program.extend(chars.by_ref().take_while(|c| *c != '"'));
    } else {
        while let Some(c) = chars.next_if(|c| *c != ' ' && *c != '\t') {
            program.push(c);
        }
    }
    let mut args = vec![program];
    loop {
        while chars.next_if(|c| *c == ' ' || *c == '\t').is_some() {}
        if chars.peek().is_none() {
            return args;
        }
        let mut arg = String::new();
        let mut quoted = false;
        let mut slashes = 0;
        while let Some(&c) = chars.peek() {
            if !quoted && (c == ' ' || c == '\t') {
                break;
            }
            chars.next();
            match c {
                '\\' => slashes += 1,
                '"' => {
                    arg.extend(std::iter::repeat_n('\\', slashes / 2));
                    if slashes % 2 == 1 {
                        arg.push('"');
                    } else if quoted && chars.next_if_eq(&'"').is_some() {
                        // 引号里连着两个：一个字面的引号
                        arg.push('"');
                    } else {
                        quoted = !quoted;
                    }
                    slashes = 0;
                }
                _ => {
                    arg.extend(std::iter::repeat_n('\\', slashes));
                    slashes = 0;
                    arg.push(c);
                }
            }
        }
        arg.extend(std::iter::repeat_n('\\', slashes));
        args.push(arg);
    }
}

/// 运行脚本的程序：npm 装的命令进程名是它们，要看运行的是哪个包的哪个命令（[`npm_command`]）。
#[cfg(any(windows, target_os = "linux", test))]
const SCRIPT_HOSTS: &[&str] = &["node", "bun", "deno"];

#[cfg(any(windows, target_os = "linux", test))]
use crate::sync::LockExt as _;

/// 认过的命令行（[`command_of`]）：终端列表每秒看一次，同一个命令行不用每次都去找 package.json。
/// 记满 [`KNOWN_MAX`] 个就清空重记。
#[cfg(any(windows, target_os = "linux", test))]
static KNOWN: std::sync::Mutex<Vec<Known>> = std::sync::Mutex::new(Vec::new());
#[cfg(any(windows, target_os = "linux", test))]
const KNOWN_MAX: usize = 64;
/// 没认出来的过这么久再找一次：程序自己升级时（Gemini CLI 一启动就在后台 `npm install -g`）包里的
/// 文件正在换，那一下找不到，升完就找得到了
#[cfg(any(windows, target_os = "linux", test))]
const RETRY: std::time::Duration = std::time::Duration::from_secs(10);

#[cfg(any(windows, target_os = "linux", test))]
struct Known {
    args: Vec<String>,
    /// 认出来的命令名，没认出来是 None
    name: Option<String>,
    /// 什么时候找的
    at: std::time::Instant,
}

/// node（bun、deno）照这个命令行运行时跑的是哪个 npm 装的命令（`args` 的第一个是它自己）。
#[cfg(any(windows, target_os = "linux", test))]
pub fn command_of(args: &[String]) -> Option<String> {
    if let Some(known) = KNOWN.locked().iter().find(|known| known.args == args)
        && (known.name.is_some() || known.at.elapsed() < RETRY)
    {
        return known.name.clone();
    }
    // 找 package.json 要读盘：不拿着锁
    let name = script_of(args).and_then(|script| npm_command(std::path::Path::new(script)));
    let mut known = KNOWN.locked();
    known.retain(|known| known.args != args);
    if known.len() >= KNOWN_MAX {
        known.clear();
    }
    known.push(Known {
        args: args.to_vec(),
        name: name.clone(),
        at: std::time::Instant::now(),
    });
    name
}

/// 运行的脚本：跳过前面的选项（值写在下一个参数里的连值一起跳）。`-e`、`-p` 这类直接给代码的没有脚本。
#[cfg(any(windows, target_os = "linux", test))]
pub fn script_of(args: &[String]) -> Option<&str> {
    const VALUED: &[&str] = &[
        "-r",
        "--require",
        "--import",
        "--loader",
        "--experimental-loader",
        "-C",
        "--conditions",
        "--title",
        "--inspect-port",
        "--env-file",
        "--input-type",
    ];
    let mut rest = args.iter().skip(1).map(String::as_str);
    while let Some(arg) = rest.next() {
        match arg {
            "--" => return rest.next(),
            "-e" | "--eval" | "-p" | "--print" | "-i" | "--interactive" => return None,
            _ if VALUED.contains(&arg) => {
                rest.next();
            }
            _ if arg.starts_with('-') => {}
            _ => return Some(arg),
        }
    }
    None
}

/// 往上找 package.json 最多找几层：脚本一般在包里的 `bin/`、`dist/`，深的有 `dist/esm/bin/`。
#[cfg(any(windows, target_os = "linux", test))]
const PACKAGE_DEPTH: usize = 6;

/// `script` 是哪个 npm 包（pnpm、yarn 装的一样）的哪个命令，返回命令名（小写）：从脚本所在的目录
/// 往上找写着 `bin` 的 package.json（到 node_modules 为止，最多 [`PACKAGE_DEPTH`] 层），取 `bin` 里
/// 指向这个脚本的那一项。好几个名字指向同一个脚本时（`yarn` 和 `yarnpkg`，CodeBuddy 的 `cbc` 和
/// `codebuddy`），挑和敲的命令同名的（Linux 上的命令是指过去的符号链接，名字就是敲的）、和脚本同名的、
/// 和包同名的。不是 npm 装的、相对路径的是 None。
#[cfg(any(windows, target_os = "linux", test))]
fn npm_command(script: &std::path::Path) -> Option<String> {
    use serde_json::Value;
    if !script.is_absolute() {
        return None;
    }
    let real = std::fs::canonicalize(script).ok()?;
    for dir in real.ancestors().skip(1).take(PACKAGE_DEPTH) {
        if dir
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("node_modules"))
        {
            return None;
        }
        let Ok(text) = std::fs::read_to_string(dir.join("package.json")) else {
            continue;
        };
        let Ok(package) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let Some(bin) = package.get("bin") else {
            continue;
        };
        // 包名去掉 `@作用域/`
        let package_name = package
            .get("name")
            .and_then(Value::as_str)
            .map(|name| name.rsplit('/').next().unwrap_or(name));
        let here =
            |target: &str| std::fs::canonicalize(dir.join(target)).is_ok_and(|path| path == real);
        let names: Vec<&str> = match bin {
            Value::String(target) if here(target) => package_name.into_iter().collect(),
            Value::Object(map) => map
                .iter()
                .filter(|(_, target)| target.as_str().is_some_and(here))
                .map(|(name, _)| name.as_str())
                .collect(),
            _ => Vec::new(),
        };
        let stem = |path: &std::path::Path| {
            path.file_stem()
                .and_then(|stem| stem.to_str())
                .map(str::to_lowercase)
        };
        let wanted = [
            stem(script),
            stem(&real),
            package_name.map(str::to_lowercase),
        ];
        let chosen = wanted
            .iter()
            .flatten()
            .find_map(|want| names.iter().find(|name| name.to_lowercase() == *want))
            .or(names.first());
        return chosen.map(|name| name.to_lowercase());
    }
    None
}

#[cfg(windows)]
mod win {
    use windows_sys::Wdk::System::Threading::{
        NtQueryInformationProcess, ProcessBasicInformation, ProcessCommandLineInformation,
    };
    use windows_sys::Win32::Foundation::{
        CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE, UNICODE_STRING,
    };
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, PROCESS_VM_READ,
        QueryFullProcessImageNameW, TerminateProcess,
    };

    use super::Proc;

    /// 见 [`super::opened_by`]：问文件系统；答不了的（网络盘）问重启管理器，慢好几倍。
    pub fn opened_by(path: &std::path::Path) -> Option<Vec<u32>> {
        using(path).or_else(|| registered(path))
    }

    /// 文件系统记着的：哪些进程开着它。
    fn using(path: &std::path::Path) -> Option<Vec<u32>> {
        use std::os::windows::fs::OpenOptionsExt as _;
        use std::os::windows::io::AsRawHandle as _;

        use windows_sys::Wdk::Storage::FileSystem::{
            FileProcessIdsUsingFileInformation, NtQueryInformationFile,
        };
        use windows_sys::Win32::Foundation::{
            STATUS_BUFFER_OVERFLOW, STATUS_INFO_LENGTH_MISMATCH, STATUS_SUCCESS,
        };
        use windows_sys::Win32::Storage::FileSystem::FILE_READ_ATTRIBUTES;

        let file = (std::fs::OpenOptions::new())
            .access_mode(FILE_READ_ATTRIBUTES)
            .open(path)
            .ok()?;
        let mut room = 64;
        while room <= 4096 {
            // 头一个是有几个，后面一个个进程号
            let mut list = vec![0usize; room + 1];
            // SAFETY: 句柄开着，缓冲区和它的长度如实给了
            let status = unsafe {
                let mut io = std::mem::zeroed();
                NtQueryInformationFile(
                    file.as_raw_handle(),
                    &mut io,
                    list.as_mut_ptr().cast(),
                    size_of_val(&list[..]) as u32,
                    FileProcessIdsUsingFileInformation,
                )
            };
            match status {
                STATUS_SUCCESS => {
                    let count = list[0] as u32 as usize;
                    return Some(
                        list[1..]
                            .iter()
                            .take(count)
                            .map(|pid| *pid as u32)
                            .collect(),
                    );
                }
                STATUS_INFO_LENGTH_MISMATCH | STATUS_BUFFER_OVERFLOW => room *= 8,
                _ => return None,
            }
        }
        None
    }

    /// 问系统的重启管理器（安装程序用它查谁占着要换的文件）。
    fn registered(path: &std::path::Path) -> Option<Vec<u32>> {
        use std::os::windows::ffi::OsStrExt as _;

        use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS};
        use windows_sys::Win32::System::RestartManager::{
            CCH_RM_SESSION_KEY, RM_PROCESS_INFO, RmEndSession, RmGetList, RmRegisterResources,
            RmStartSession,
        };

        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut found = None;
        // SAFETY: 缓冲区和它们的长度如实给了，会话用完关掉；只问，不结束谁
        unsafe {
            let (mut session, mut key) = (0u32, [0u16; CCH_RM_SESSION_KEY as usize + 1]);
            if RmStartSession(&mut session, 0, key.as_mut_ptr()) != ERROR_SUCCESS {
                return found;
            }
            let (files, none) = ([wide.as_ptr()], std::ptr::null());
            let named =
                RmRegisterResources(session, 1, files.as_ptr(), 0, std::ptr::null(), 0, none);
            // 问完有几个到读之间可能又多了：不够再来
            let mut room = 4;
            while named == ERROR_SUCCESS && room <= 256 {
                let mut list: Vec<RM_PROCESS_INFO> = vec![std::mem::zeroed(); room];
                let (mut needed, mut count, mut why) = (0u32, room as u32, 0u32);
                let got = RmGetList(
                    session,
                    &mut needed,
                    &mut count,
                    list.as_mut_ptr(),
                    &mut why,
                );
                if got == ERROR_MORE_DATA {
                    room = (needed as usize).max(room * 2);
                    continue;
                }
                if got == ERROR_SUCCESS {
                    let by = list.iter().take(count as usize);
                    found = Some(by.map(|one| one.Process.dwProcessId).collect());
                }
                break;
            }
            RmEndSession(session);
        }
        found
    }

    /// 现在所有的进程。拍不了快照是空的。
    pub fn snapshot() -> Vec<Proc> {
        let mut all = Vec::new();
        // SAFETY: 快照句柄用完关掉；entry 按要求先填好大小
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE {
                return all;
            }
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            let mut more = Process32FirstW(snap, &mut entry) != 0;
            while more {
                let len = entry
                    .szExeFile
                    .iter()
                    .position(|c| *c == 0)
                    .unwrap_or(entry.szExeFile.len());
                all.push(Proc {
                    pid: entry.th32ProcessID,
                    ppid: entry.th32ParentProcessID,
                    name: String::from_utf16_lossy(&entry.szExeFile[..len]),
                });
                more = Process32NextW(snap, &mut entry) != 0;
            }
            CloseHandle(snap);
        }
        all
    }

    /// 进程什么时候启动的（FILETIME 的值）。打不开是 None。
    pub fn created(pid: u32) -> Option<u64> {
        // SAFETY: 句柄用完关掉
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return None;
            }
            let created = born(process);
            CloseHandle(process);
            created
        }
    }

    /// 进程到现在用了多少 CPU 时间（用户态加内核态，一格 100 纳秒）。
    pub fn cpu(pid: u32) -> Option<u64> {
        // SAFETY: 句柄用完关掉
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return None;
            }
            let found = times(process);
            CloseHandle(process);
            found.map(|(_, cpu)| cpu)
        }
    }

    /// 同 [`created`]，照打开着的句柄问。
    fn born(process: HANDLE) -> Option<u64> {
        times(process).map(|(created, _)| created)
    }

    /// 什么时候启动的、用了多少 CPU 时间。
    fn times(process: HANDLE) -> Option<(u64, u64)> {
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: 四个时间都是有效的指针
        let ok =
            unsafe { GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) };
        let whole =
            |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
        (ok != 0).then(|| (whole(created), whole(kernel) + whole(user)))
    }

    /// 结束 `at` 那时启动的进程 `pid`：号给了别的进程的不动。返回结束了没有；已经退了的、打不开的是 false。
    pub fn end(pid: u32, at: u64) -> bool {
        const STILL_ACTIVE: u32 = 259;
        // SAFETY: 句柄用完关掉；开着句柄时号不会给别的进程
        unsafe {
            let access = PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION;
            let process = OpenProcess(access, 0, pid);
            if process.is_null() {
                return false;
            }
            let mut code = 0;
            let alive = GetExitCodeProcess(process, &mut code) != 0 && code == STILL_ACTIVE;
            let ended = alive && born(process) == Some(at) && TerminateProcess(process, 1) != 0;
            CloseHandle(process);
            ended
        }
    }

    /// `at` 那时启动的进程 `pid` 还在跑。
    pub fn running(pid: u32, at: u64) -> bool {
        const STILL_ACTIVE: u32 = 259;
        // SAFETY: 句柄用完关掉
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return false;
            }
            let mut code = 0;
            let alive = GetExitCodeProcess(process, &mut code) != 0 && code == STILL_ACTIVE;
            let same = born(process) == Some(at);
            CloseHandle(process);
            alive && same
        }
    }

    /// 进程的私有提交（字节，任务管理器「详细信息」里的「提交大小」）。打不开是 None。
    pub fn private_bytes(pid: u32) -> Option<u64> {
        // SAFETY: 句柄用完关掉；结构按要求先填好大小，按扩展版的大小传
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, 0, pid);
            if process.is_null() {
                return None;
            }
            let mut counters: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
            counters.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
            let ok = K32GetProcessMemoryInfo(
                process,
                (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
                counters.cb,
            );
            CloseHandle(process);
            (ok != 0).then_some(counters.PrivateUsage as u64)
        }
    }

    /// 进程的程序文件的完整路径。打不开是 None。
    pub fn image(pid: u32) -> Option<String> {
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        // SAFETY: 句柄用完关掉；缓冲区和它的长度如实给了
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return None;
            }
            let ok =
                QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
            CloseHandle(process);
            (ok != 0).then(|| String::from_utf16_lossy(&buf[..len as usize]))
        }
    }

    /// 进程连着的控制台：控制台主机（conhost、OpenConsole）的进程号。没连着、打不开是 None。
    pub fn console_host(pid: u32) -> Option<u32> {
        const PROCESS_CONSOLE_HOST_PROCESS: i32 = 49;
        // SAFETY: 句柄用完关掉；结果的大小如实给了
        let (status, host) = unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return None;
            }
            let mut host = 0usize;
            let status = NtQueryInformationProcess(
                process,
                PROCESS_CONSOLE_HOST_PROCESS,
                (&raw mut host).cast(),
                size_of::<usize>() as u32,
                std::ptr::null_mut(),
            );
            CloseHandle(process);
            (status, host)
        };
        // 低两位是标记
        let host = u32::try_from(host & !3).ok()?;
        (status >= 0 && host != 0).then_some(host)
    }

    /// 进程是 MSYS（Git Bash 里的那些）、Cygwin 的程序：运行库和它在同一个目录里。
    pub fn msys(pid: u32) -> bool {
        let image = image(pid).map(std::path::PathBuf::from);
        let dir = image.as_deref().and_then(std::path::Path::parent);
        let has = |dll: &str| dir.is_some_and(|dir| dir.join(dll).exists());
        has("msys-2.0.dll") || has("cygwin1.dll")
    }

    /// 这个 node（bun、deno）运行的是哪个 npm 装的命令（见 [`super::command_of`]）。
    pub fn command(pid: u32) -> Option<String> {
        let line = command_line(pid)?;
        super::command_of(&super::split_command_line(&line))
    }

    /// 看别的进程的内存：它的 PEB、启动参数（`PEB.ProcessParameters`）在哪。环境块、有没有控制台没有
    /// 现成的接口，从这里找。
    struct Memory {
        process: HANDLE,
        peb: usize,
        parameters: usize,
    }

    impl Memory {
        const PARAMETERS: usize = 0x20;

        /// 打不开（没有权限、进程没了）、读不出是 None。偏移都是 64 位的。
        fn open(pid: u32) -> Option<Memory> {
            if size_of::<usize>() != 8 {
                return None;
            }
            // SAFETY: 句柄归 Memory 管；结构的大小如实给了
            unsafe {
                let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ;
                let process = OpenProcess(access, 0, pid);
                if process.is_null() {
                    return None;
                }
                let mut memory = Memory {
                    process,
                    peb: 0,
                    parameters: 0,
                };
                // PROCESS_BASIC_INFORMATION：第二个是 PEB 的地址
                let mut basic = [0usize; 6];
                let status = NtQueryInformationProcess(
                    process,
                    ProcessBasicInformation,
                    basic.as_mut_ptr().cast(),
                    size_of_val(&basic) as u32,
                    std::ptr::null_mut(),
                );
                if status < 0 || basic[1] == 0 {
                    return None;
                }
                memory.peb = basic[1];
                memory.parameters = memory.pointer(memory.peb + Self::PARAMETERS)?;
                Some(memory)
            }
        }

        /// 读 `at` 处的若干个数。读不全的当读不出。
        fn read<T: Copy + Default>(&self, at: usize, count: usize) -> Option<Vec<T>> {
            let mut into = vec![T::default(); count];
            let len = size_of_val(&into[..]);
            let mut got = 0;
            // SAFETY: 缓冲区和它的长度如实给了；只用来读整数，什么值都合法
            let ok = unsafe {
                let into = into.as_mut_ptr().cast();
                ReadProcessMemory(self.process, at as _, into, len, &mut got)
            };
            (ok != 0 && got == len).then_some(into)
        }

        /// 读一个地址（或长度），空的是 None。
        fn pointer(&self, at: usize) -> Option<usize> {
            self.read::<usize>(at, 1).map(|v| v[0]).filter(|v| *v != 0)
        }

        /// 命令行程序是 3，窗口程序是 2。
        fn subsystem(&self) -> Option<u32> {
            const SUBSYSTEM: usize = 0x128;
            Some(self.read::<u32>(self.peb + SUBSYSTEM, 1)?[0])
        }
    }

    impl Drop for Memory {
        fn drop(&mut self) {
            // SAFETY: 句柄是自己开的，只关这一次
            unsafe { CloseHandle(self.process) };
        }
    }

    /// 进程的环境块。打不开、读不出是 None。
    pub fn environment(pid: u32) -> Option<Vec<u16>> {
        const ENVIRONMENT: usize = 0x80;
        const ENVIRONMENT_SIZE: usize = 0x3f0;
        /// 环境块最多读这么多字节
        const MOST: usize = 1 << 20;
        let memory = Memory::open(pid)?;
        let at = memory.pointer(memory.parameters + ENVIRONMENT)?;
        let size = memory.pointer(memory.parameters + ENVIRONMENT_SIZE)?;
        memory.read(at, size.min(MOST) / 2)
    }

    /// 命令行程序有没有控制台（`ConsoleHandle`，-1 是启动时要求不带、还没初始化好）。窗口程序、读不出
    /// 的是 None。
    pub fn console(pid: u32) -> Option<bool> {
        const CONSOLE: usize = 0x10;
        const COMMAND_LINE: u32 = 3;
        let memory = Memory::open(pid)?;
        let handle = memory.read::<usize>(memory.parameters + CONSOLE, 1)?[0];
        (memory.subsystem()? == COMMAND_LINE).then_some(handle != 0 && handle != usize::MAX)
    }

    /// 是窗口程序。读不出的不算。
    pub fn windowed(pid: u32) -> bool {
        const WINDOWS: u32 = 2;
        Memory::open(pid).and_then(|memory| memory.subsystem()) == Some(WINDOWS)
    }

    /// 开着看得见的窗口的进程。命令行窗口不算：那是里面的命令的。
    pub fn with_windows() -> std::collections::HashSet<u32> {
        use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            EnumWindows, GetClassNameW, GetWindowThreadProcessId, IsWindowVisible,
        };

        unsafe extern "system" fn each(window: HWND, into: LPARAM) -> BOOL {
            // SAFETY: `into` 是下面给的那个集合，EnumWindows 返回以前一直在；缓冲区的长度如实给了
            unsafe {
                if IsWindowVisible(window) != 0 {
                    let mut name = [0u16; 64];
                    let len = GetClassNameW(window, name.as_mut_ptr(), name.len() as i32).max(0);
                    let console = String::from_utf16_lossy(&name[..len as usize]);
                    let mut pid = 0;
                    GetWindowThreadProcessId(window, &mut pid);
                    if console != "ConsoleWindowClass" {
                        (*(into as *mut std::collections::HashSet<u32>)).insert(pid);
                    }
                }
            }
            1
        }
        let mut found = std::collections::HashSet::new();
        // SAFETY: 只在这次调用里用 `found`
        unsafe { EnumWindows(Some(each), (&raw mut found) as LPARAM) };
        found
    }

    /// 进程的命令行（启动它时给的那一整行）。打不开、读不出是 None。
    pub fn command_line(pid: u32) -> Option<String> {
        // 开头是带指针的 UNICODE_STRING，后面跟着字：按 8 个字节对齐
        let mut buf = vec![0u64; 256];
        // SAFETY: 句柄用完关掉；缓冲区和它的长度如实给了，读出来的字在这块缓冲区里，长度是它说的
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return None;
            }
            // 读进 buf，返回结果和要多大
            let query = |buf: &mut Vec<u64>| {
                let mut need = 0u32;
                let status = NtQueryInformationProcess(
                    process,
                    ProcessCommandLineInformation,
                    buf.as_mut_ptr().cast(),
                    (buf.len() * 8) as u32,
                    &mut need,
                );
                (status, need as usize)
            };
            let (mut status, need) = query(&mut buf);
            if status < 0 && need > buf.len() * 8 {
                buf = vec![0u64; need.div_ceil(8)];
                status = query(&mut buf).0;
            }
            CloseHandle(process);
            if status < 0 {
                return None;
            }
            let text = &*buf.as_ptr().cast::<UNICODE_STRING>();
            if text.Buffer.is_null() {
                return None;
            }
            let chars = std::slice::from_raw_parts(text.Buffer, usize::from(text.Length) / 2);
            Some(String::from_utf16_lossy(chars))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::TempDir;

    /// 不带控制台、带看不见的、跟着这个终端的。
    #[cfg(windows)]
    #[test]
    fn 认得出脱离了终端的程序() {
        use std::os::windows::process::CommandExt as _;
        const DETACHED_PROCESS: u32 = 0x8;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        for (flags, want) in [(DETACHED_PROCESS, true), (CREATE_NO_WINDOW, false)] {
            let mut child = std::process::Command::new("ping.exe")
                .args(["-n", "30", "127.0.0.1"])
                .stdout(std::process::Stdio::null())
                .creation_flags(flags)
                .spawn()
                .unwrap();
            // 刚起来的一瞬间还没初始化好：等一下再看
            std::thread::sleep(std::time::Duration::from_millis(300));
            let got = detached(child.id());
            let own = own_console(&Procs::take(), child.id());
            let _ = (child.kill(), child.wait());
            assert_eq!((got, own), (want, !want), "{flags:#x}");
        }
        assert!(!detached(4), "读不了的不算");
        let procs = Procs::take();
        assert!(parent(&procs, std::process::id()).is_some());
        assert!(!is_shell(&procs, std::process::id()));
    }

    #[test]
    fn 认出_ai_程序的后台服务() {
        let args = |line: &str| line.split(' ').map(str::to_string).collect::<Vec<_>>();
        let opencode = |line: &str| serves(Program::OPENCODE, &args(line));
        assert!(opencode("opencode.exe serve --service --port 0"));
        assert!(!opencode(r"opencode.exe C:\w\repo"));
        let agy = |line: &str| serves(Program::AGY, &args(line));
        assert!(agy("agy --gemini_dir=/h --log-file=/h/a.log server run"));
        assert!(!agy("agy server start"));
        assert!(!agy("agy --server"));
        assert!(!serves(Program::CODEX, &args("codex serve")));
        assert!(!serves(Program::OPENCODE, &[]));
    }

    #[test]
    fn 环境块里找变量_名字不分大小写() {
        let block: Vec<u16> = "=C:=C:\\w\0Path=C:\\bin\0A=x=y\0\0B=1\0"
            .encode_utf16()
            .collect();
        assert_eq!(env_value(&block, "PATH").as_deref(), Some(r"C:\bin"));
        assert_eq!(env_value(&block, "a").as_deref(), Some("x=y"));
        // 空的一个以后不是环境了
        assert_eq!(env_value(&block, "B"), None);
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn 读得到别的进程的环境变量_没设和读不到分得开() {
        let mut command = match cfg!(windows) {
            true => std::process::Command::new("cmd"),
            false => std::process::Command::new("cat"),
        };
        let mut child = (command.env("KUAI_TEST_VAR", "目录 a"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        // 刚起来的一瞬间环境还没建好；Linux 上还可能没换成新程序，读到的是我们自己的：等到读得到
        let mut set = None;
        for _ in 0..200 {
            set = process_var(pid, "KUAI_TEST_VAR");
            if matches!(set, Some(Some(_))) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let unset = process_var(pid, "KUAI_TEST_NONE");
        let _ = (child.kill(), child.wait());
        assert_eq!(set, Some(Some("目录 a".to_string())));
        assert_eq!(unset, Some(None));
        assert_eq!(process_var(u32::MAX - 3, "PATH"), None);
    }

    #[test]
    fn 程序起的命令_包装和启动时就起的辅助进程不算() {
        // (进程号, 父进程号, 名字, 启动时间)；1 是终端的 shell
        let table = [
            (2, 1, "cmd", 0),  // npm 的 claude.cmd 包装
            (3, 2, "node", 1), // Claude Code
            (4, 3, "cmd", 2),  // 启动时经 cmd /c npx 起的 MCP 服务
            (5, 4, "node", 2),
            (6, 3, "uvx", 2),
            (7, 3, "bash", 40), // 后台任务
            (8, 7, "bash", 40), // Git Bash 垫在外部程序上面的那个
            (9, 8, "ping", 40),
        ];
        let tops = |rows: &[(u32, u32, &str, u64)]| {
            let below: Vec<u32> = rows.iter().map(|row| row.0).collect();
            let row = |pid: u32| rows.iter().find(|row| row.0 == pid);
            commands_in(
                &below,
                1,
                |pid| row(pid).map(|row| row.1),
                |pid| row(pid).map(|row| row.2.to_string()),
                // u64::MAX 当作查不到
                |pid| row(pid).map(|row| row.3).filter(|at| *at != u64::MAX),
                |_| Vec::new(),
                5,
            )
        };
        let run = |rows: &[(u32, u32, &str, u64)]| !tops(rows).is_empty();
        assert_eq!(tops(&table), [7], "一条命令只算一个");
        assert!(run(&table), "后台任务在跑");
        assert!(!run(&table[..5]), "只有包装和 MCP 服务");
        // 程序启动 5 秒以内起的 shell 算辅助进程；查不到启动时间的当作在跑
        assert!(!run(&[(3, 1, "codex", 10), (4, 3, "pwsh", 14)]));
        assert!(run(&[(3, 1, "codex", 10), (4, 3, "pwsh", 15)]));
        assert!(run(&[(3, 1, "codex", 10), (4, 3, "pwsh", u64::MAX)]));
        // 在终端里敲的脚本（一路都是 shell）不算
        assert!(!run(&[(2, 1, "bash", 50), (3, 2, "sh", 60)]));
    }

    #[test]
    fn 听着口的套接字认得出() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
            \x20  0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4242 1 0 100 0 0 10 0\n\
            \x20  1: 0100007F:1F90 0100007F:C350 01 00000000:00000000 00:00000000 00000000  1000        0 4343 1 0 20 4 30 10 -1\n";
        assert_eq!(parse_listening(table), ["4242"]);
        assert_eq!(socket_of("socket:[4242]"), Some("4242"));
        assert_eq!(socket_of("pipe:[4242]"), None);
        let stat = "7 (a ) b) S 1 7 7 0 -1 4194560 1 2 3 4 150 25 9 9 20 0 1 0 8800 1 1";
        assert_eq!(parse_cpu(stat), Some(175));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn 真的进程_linux_上听着口的认得出() {
        let _held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut other = std::process::Command::new("sleep")
            .arg("9")
            .spawn()
            .unwrap();
        let sockets = listening_sockets();
        let seen = (
            holds_any(std::process::id(), &sockets),
            holds_any(other.id(), &sockets),
        );
        let _ = (other.kill(), other.wait());
        assert_eq!(seen, (true, false));
        assert!(cpu_time(std::process::id()).is_some());
    }

    #[test]
    fn 起得慢的_mcp_服务不算命令() {
        type Row = (u32, u32, &'static str, u64, &'static str);
        let run = |rows: &[Row]| {
            let below: Vec<u32> = rows.iter().map(|row| row.0).collect();
            let row = |pid: u32| rows.iter().find(|row| row.0 == pid);
            commands_in(
                &below,
                1,
                |pid| row(pid).map(|row| row.1),
                |pid| row(pid).map(|row| row.2.to_string()),
                |pid| row(pid).map(|row| row.3),
                |pid| row(pid).map_or_else(Vec::new, |row| split_command_line(row.4)),
                5,
            )
            .len()
                == 1
        };
        let npx = r#"cmd.exe /d /e:on /v:off /s /c "npx ^"-y^" ^"@some/files@latest^"""#;
        let cli = r#""C:\Program Files\nodejs\node.exe" "C:\Program Files\nodejs\node_modules\npm\bin\npx-cli.js" "-y" "@some/files@latest""#;
        // 程序起来 8 秒后才起服务，npx 下载完又过了 16 秒
        let slow: [Row; 5] = [
            (2, 1, "claude", 0, "claude"),
            (3, 2, "cmd", 8, npx),
            (4, 3, "node", 8, cli),
            (5, 4, "cmd", 24, "cmd.exe /d /s /c files"),
            (6, 5, "node", 24, "node index.js"),
        ];
        assert!(!run(&slow), "只有 MCP 服务");
        // 装好的服务是 .cmd，不经 npx
        assert!(!run(&[
            (2, 1, "codex", 0, "codex"),
            (3, 2, "cmd", 9, "cmd.exe /e:ON /v:OFF /d /c files-mcp.cmd"),
        ]));
        // Claude Code 的 PowerShell 工具也经 cmd
        let tool = r#"cmd.exe /d /s /c ""chcp.com" 65001 >nul & "pwsh.exe" -Command "npm test"""#;
        assert!(run(&[
            (2, 1, "claude", 0, "claude"),
            (3, 2, "cmd", 9, tool),
            (4, 3, "pwsh", 9, "pwsh.exe -Command \"npm test\""),
        ]));
        // Antigravity CLI 的插件带的服务是 .bat，起得晚；它跑命令用 PowerShell
        let dart = r#"cmd.exe /c ""C:\flutter\bin\dart.bat" mcp-server""#;
        let served: [Row; 2] = [(2, 1, "agy", 0, "agy"), (3, 2, "cmd", 24, dart)];
        assert!(!run(&served));
        let test = (4, 2, "pwsh", 60, r#"pwsh.exe -Command "npm test""#);
        assert!(run(&[served[0], served[1], test]));
        // 不知道用哪种 shell 跑命令的程序：npx 的不算，别的照旧算
        assert!(!run(&[(2, 1, "goose", 0, "goose"), (3, 2, "cmd", 9, npx)]));
        let ping = "cmd /c ping -t 127.0.0.1";
        assert!(run(&[(2, 1, "goose", 0, "goose"), (3, 2, "cmd", 9, ping)]));
        // Linux：npx 直接起，再起一个 sh
        assert!(!run(&[
            (2, 1, "claude", 0, "claude"),
            (
                3,
                2,
                "npm exec @some/f",
                8,
                r#""npm exec @some/files@latest""#
            ),
            (4, 3, "sh", 30, "sh -c files"),
        ]));
        // 服务还在，AI 也真在跑命令；命令里的 cmd、npx 归外面那个 shell
        let mut busy = slow.to_vec();
        busy.push((7, 2, "bash", 60, r#"bash -c "npx vite""#));
        busy.push((8, 7, "node", 60, cli));
        busy.push((9, 8, "cmd", 61, "cmd.exe /d /s /c vite"));
        assert!(run(&busy));
        assert!(run(&[
            (2, 1, "claude", 0, "claude"),
            (3, 2, "bash", 60, "bash -c run.bat"),
            (4, 3, "cmd", 60, "cmd /c run.bat"),
        ]));
        // 服务自己后来又起的命令（替 AI 跑命令的那种服务）照旧算
        let mut through = slow.to_vec();
        through.push((7, 6, "pwsh", 300, "pwsh -Command ping"));
        assert!(run(&through));
    }

    #[test]
    fn 读_proc_stat_的进程名和启动时间() {
        let stat =
            "4321 (bash (x)) S 1 4321 4321 0 -1 4194560 500 0 0 0 1 2 0 0 20 0 1 0 98765 1 2";
        assert_eq!(parse_comm(stat).as_deref(), Some("bash (x)"));
        assert_eq!(parse_start(stat), Some(98765));
        assert_eq!(parse_ppid(stat), Some(1));
        assert_eq!(plain("PowerShell.EXE"), "powershell");
    }

    #[test]
    fn 读_proc_status_的私有内存() {
        let status =
            "Name:\tnode\nVmRSS:\t  512000 kB\nRssAnon:\t  421888 kB\nRssFile:\t 90112 kB\n";
        assert_eq!(parse_rss_anon(status), Some(421888 * 1024));
        assert_eq!(parse_rss_anon("Name:\tkthreadd\n"), None);
    }

    #[test]
    #[cfg(any(windows, target_os = "linux"))]
    fn 量得出自己占的内存() {
        let me = std::process::id();
        let size = tree_memory(&Procs::take(), me);
        assert!(size.is_some_and(|size| size > 1 << 20), "{size:?}");
    }

    #[test]
    fn 往上数父进程认出是哪个终端起的() {
        // shell 10 → cmd 11 → node 12 → claude 13；20 是别的终端里的
        let tree = [(11, 10), (12, 11), (13, 12), (21, 20)];
        let parent = |pid: u32| tree.iter().find(|(p, _)| *p == pid).map(|(_, up)| *up);
        let born = |pid: u32| Some(u64::from(pid));
        assert!(ancestry(13, 10, parent, born));
        assert!(ancestry(10, 10, parent, born));
        assert!(!ancestry(21, 10, parent, born));
        assert!(!ancestry(99, 10, parent, born));
        // 父进程比子进程晚启动：号被重用了，不算
        let reused = |pid: u32| Some(if pid == 10 { 100 } else { u64::from(pid) });
        assert!(!ancestry(13, 10, parent, reused));
        assert_eq!(parse_ppid("123 (my (odd) prog) S 77 123 123 0"), Some(77));
    }

    #[test]
    fn 往下找出终端起的所有进程() {
        // shell 10 → cmd 11 → node 12 → mcp 14；10 还起了 15；21 是别的终端里的；5 比 10 早启动，
        // 父进程号是之前用过 10 号的进程留下的
        let tree = [(11, 10), (12, 11), (14, 12), (15, 10), (21, 20), (5, 10)];
        let born = |pid: u32| Some(u64::from(pid));
        let mut found = subtree(&tree, 10, born);
        found.sort();
        assert_eq!(found, [11, 12, 14, 15]);
        // 查不到启动时间的照样算
        let mut found = subtree(&tree, 10, |_| None);
        found.sort();
        assert_eq!(found, [5, 11, 12, 14, 15]);
        assert!(subtree(&tree, 99, born).is_empty());
        // 绕成圈的不会没完
        assert_eq!(subtree(&[(1, 2), (2, 1)], 1, |_| None), [2]);
    }

    #[test]
    fn 进程组号从最后一个括号往后数() {
        assert_eq!(parse_pgrp("123 (bash) S 1 123 123 34816"), Some(123));
        // 名字里带空格和括号
        assert_eq!(parse_pgrp("77 (my (odd) prog) R 5 70 5 0"), Some(70));
        assert_eq!(parse_pgrp("garbage"), None);
    }

    /// 假的进程列表：(进程号, 父进程号, 名字, 启动时间, 路径)；`commands` 是哪个 node 运行的是 npm
    /// 装的哪个命令。
    fn pick_with(
        shell: u32,
        procs: &[(u32, u32, &str, u64, &str)],
        commands: &[(u32, &str)],
    ) -> Vec<String> {
        let all: Vec<Proc> = procs
            .iter()
            .map(|&(pid, ppid, name, _, _)| Proc {
                pid,
                ppid,
                name: name.into(),
            })
            .collect();
        let find = |pid: u32| procs.iter().find(|p| p.0 == pid);
        pick(
            &all,
            shell,
            |pid| find(pid).map(|p| p.3),
            |pid| find(pid).map(|p| p.4.to_string()),
            |pid| {
                commands
                    .iter()
                    .find(|c| c.0 == pid)
                    .map(|c| c.1.to_string())
            },
        )
    }

    fn pick_from(shell: u32, procs: &[(u32, u32, &str, u64, &str)]) -> Vec<String> {
        pick_with(shell, procs, &[])
    }

    #[test]
    fn 挑出_shell_起的程序() {
        const PWSH: &str = r"C:\Program Files\PowerShell\7\pwsh.exe";
        // 闲着：只有不在伪控制台里的程序带的 conhost
        assert!(
            pick_from(
                10,
                &[
                    (10, 1, "pwsh.exe", 100, PWSH),
                    (11, 10, "conhost.exe", 101, "c")
                ]
            )
            .is_empty()
        );
        // 名字小写、去掉 .exe，同名的只留一个；孙进程不列
        let names = pick_from(
            10,
            &[
                (10, 1, "pwsh.exe", 100, PWSH),
                (11, 10, "Claude.exe", 101, "c"),
                (12, 11, "node.exe", 102, "n"),
                (13, 10, "claude.exe", 103, "c"),
                (14, 10, "PING.EXE", 104, "p"),
            ],
        );
        assert_eq!(names, ["claude", "ping"]);
        // 进程号被重用：比 shell 早启动的不是它起的
        assert!(
            pick_from(
                10,
                &[(10, 1, "pwsh.exe", 100, PWSH), (11, 10, "old.exe", 50, "o")]
            )
            .is_empty()
        );
        // 在 pwsh 里又开了 pwsh：同一个程序，算在跑的程序
        let nested = pick_from(
            10,
            &[
                (10, 1, "pwsh.exe", 100, PWSH),
                (11, 10, "pwsh.exe", 101, PWSH),
            ],
        );
        assert_eq!(nested, ["pwsh"]);
        // 没有这个进程
        assert!(pick_from(99, &[(10, 1, "pwsh.exe", 100, PWSH)]).is_empty());
    }

    #[test]
    fn git_bash_的启动器往里找一层() {
        const OUTER: &str = r"C:\Program Files\Git\bin\bash.exe";
        const INNER: &str = r"C:\Program Files\Git\usr\bin\bash.exe";
        let launcher = [
            (10, 1, "bash.exe", 100, OUTER),
            (11, 10, "bash.exe", 101, INNER),
        ];
        assert!(pick_from(10, &launcher).is_empty(), "真的 shell 闲着");
        let mut busy = launcher.to_vec();
        busy.push((12, 11, "claude.exe", 102, "c"));
        assert_eq!(pick_from(10, &busy), ["claude"]);
        // 真的 shell 里又敲了 bash：和它同一个程序，算在跑的程序
        busy.push((13, 11, "bash.exe", 103, INNER));
        assert_eq!(pick_from(10, &busy), ["claude", "bash"]);
        // 真的 shell 起的 Windows 程序上面垫着一个 bash（fork 出来、等着它结束的）：看它下面的
        let mut stub = launcher.to_vec();
        stub.extend([
            (12, 11, "bash.exe", 102, INNER),
            (13, 12, "node.exe", 103, "n"),
            (14, 13, "codex.exe", 104, "c"),
        ]);
        assert_eq!(pick_with(10, &stub, &[(13, "codex")]), ["codex"]);
        stub.truncate(3);
        stub.push((13, 12, "PING.EXE", 103, "p"));
        assert_eq!(pick_from(10, &stub), ["ping"]);
    }

    #[test]
    fn git_bash_里断了父进程的算_shell_起的() {
        // shell 10 → 启动器起的 11；12 是 npm 包装脚本的 sh，起它的 99 退了；13 是它起的 node。14 的父进程号
        // 被后来的 15 用了。16 也断了，但不是 MSYS 的程序
        let near = [10, 11, 12, 13, 14, 15, 16];
        let ups = [
            (10, 1),
            (11, 10),
            (12, 99),
            (13, 12),
            (14, 15),
            (15, 11),
            (16, 98),
        ];
        let up = |pid: u32| ups.iter().find(|one| one.0 == pid).map(|one| one.1);
        let born = |pid: u32| Some(u64::from(pid));
        let found = unlinked(&near, 10, up, born, |pid| pid != 16);
        assert_eq!(found, [12, 14]);

        let all: Vec<Proc> = [
            (12, 99, "sh.exe"),
            (13, 12, "node.exe"),
            (14, 97, "winpty.exe"),
        ]
        .into_iter()
        .chain([
            (20, 14, "winpty-agent.exe"),
            (21, 20, "node.exe"),
            (22, 20, "conhost.exe"),
        ])
        .map(|(pid, ppid, name)| Proc {
            pid,
            ppid,
            name: name.into(),
        })
        .collect();
        let npm = |pid: u32| (pid == 13).then(|| "codex".to_string());
        assert_eq!(inside(&all, &[12, 14], born, npm), ["codex", "node"]);
        assert!(inside(&all, &[], born, npm).is_empty());
    }

    #[test]
    fn npm_装的命令和开路的程序看里面() {
        const PWSH: &str = r"C:\Program Files\PowerShell\7\pwsh.exe";
        let pwsh = (10, 1, "pwsh.exe", 100, PWSH);
        // 敲 codex：npm 的 .ps1 包装在 pwsh 里用 node 运行 Codex 的脚本，node 再起 codex.exe
        let codex = [
            pwsh,
            (11, 10, "node.exe", 101, "n"),
            (12, 11, "codex.exe", 102, "c"),
        ];
        assert_eq!(pick_with(10, &codex, &[(11, "codex")]), ["codex"]);
        // 认不出运行的是什么（`node server.js`）：还叫 node，它起的程序不算
        assert_eq!(pick_from(10, &codex), ["node"]);
        // npm 装的别的命令起的程序也不算（vite 起的 esbuild）
        assert_eq!(pick_with(10, &codex, &[(11, "vite")]), ["vite"]);
        // .cmd 包装（cmd 里敲的、`cmd /c`）
        let cmd = [
            pwsh,
            (11, 10, "cmd.exe", 101, "c"),
            (12, 11, "node.exe", 102, "n"),
            (13, 12, "codex.exe", 103, "x"),
        ];
        assert_eq!(pick_with(10, &cmd, &[(12, "codex")]), ["codex"]);
        // 又开了一层 cmd、闲着：就是它自己
        assert_eq!(pick_from(10, &cmd[..2]), ["cmd"]);
        // npx：npx（node）起 cmd，cmd 再用 node 运行 Codex 的脚本；还没起来时是 npx
        let npx = [
            pwsh,
            (11, 10, "node.exe", 101, "n"),
            (12, 11, "cmd.exe", 102, "c"),
            (13, 12, "node.exe", 103, "n"),
        ];
        assert_eq!(
            pick_with(10, &npx, &[(11, "npx"), (13, "codex")]),
            ["codex"]
        );
        assert_eq!(pick_with(10, &npx[..2], &[(11, "npx")]), ["npx"]);
        // 两个包装起的是同一个程序：只列一次
        let twice = [
            pwsh,
            (11, 10, "cmd.exe", 101, "c"),
            (12, 11, "node.exe", 102, "n"),
            (13, 10, "node.exe", 103, "n"),
        ];
        assert_eq!(
            pick_with(10, &twice, &[(12, "codex"), (13, "codex")]),
            ["codex"]
        );
        // 一层包一层：最多往下看 DEPTH 层，再往下的不看
        let chain = |wrappers: u32| {
            let mut procs = vec![pwsh];
            for level in 0..wrappers {
                procs.push((
                    11 + level,
                    10 + level,
                    "cmd.exe",
                    101 + u64::from(level),
                    "c",
                ));
            }
            let ping = (
                11 + wrappers,
                10 + wrappers,
                "PING.EXE",
                101 + u64::from(wrappers),
                "p",
            );
            procs.push(ping);
            procs
        };
        assert_eq!(pick_from(10, &chain(DEPTH as u32)), ["ping"]);
        assert_eq!(pick_from(10, &chain(DEPTH as u32 + 1)), ["cmd"]);
    }

    #[test]
    fn 命令行照_windows_的规矩拆开() {
        // npm 的 .ps1 包装让 pwsh 运行 node 时的样子：路径带空格，斜杠混着写
        assert_eq!(
            split_command_line(
                r#""C:\Program Files\nodejs\node.exe"  "C:\Users\a b\nvm\.nodejs/node_modules/@openai/codex/bin/codex.js" --yolo"#
            ),
            [
                r"C:\Program Files\nodejs\node.exe",
                r"C:\Users\a b\nvm\.nodejs/node_modules/@openai/codex/bin/codex.js",
                "--yolo"
            ]
        );
        // 引号前面的反斜杠成对的减半，单个的让引号成为字面的，别处的照原样；引号里连着两个是一个引号
        assert_eq!(
            split_command_line(r#"node.exe a\\"b c" d\"e f\\g "x""y" h\"#),
            ["node.exe", r"a\b c", r#"d"e"#, r"f\\g", r#"x"y"#, r"h\"]
        );
        // 程序路径里的反斜杠不管；空着的参数
        assert_eq!(
            split_command_line(r#"C:\a\node.exe "" z"#),
            [r"C:\a\node.exe", "", "z"]
        );
        assert_eq!(split_command_line(""), [""]);
    }

    #[test]
    fn 跳过选项找到运行的脚本() {
        let args = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            script_of(&args(&["node", "/x/codex.js", "--yolo"])),
            Some("/x/codex.js")
        );
        assert_eq!(
            script_of(&args(&[
                "node",
                "--no-warnings",
                "--max-old-space-size=8192",
                "-r",
                "dotenv/config",
                "/x/a.js",
                "-r"
            ])),
            Some("/x/a.js")
        );
        assert_eq!(
            script_of(&args(&["node", "--", "/x/b.js"])),
            Some("/x/b.js")
        );
        // 直接给代码的、只有选项的、什么都没有的
        assert_eq!(script_of(&args(&["node", "-e", "/x/c.js"])), None);
        assert_eq!(script_of(&args(&["node", "--inspect"])), None);
        assert_eq!(script_of(&args(&["node"])), None);
        assert_eq!(script_of(&[]), None);
    }

    /// 在 `dir` 下面写一个文件，目录没有就建。
    fn write(dir: &std::path::Path, path: &str, text: &str) {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn 认出脚本是哪个_npm_包的哪个命令() {
        let dir = TempDir::new();
        let modules = dir.0.join("lib").join("node_modules");
        let file = |path: &str, text: &str| write(&modules, path, text);
        file(
            "@openai/codex/package.json",
            r#"{"name":"@openai/codex","bin":{"codex":"bin/codex.js"}}"#,
        );
        file("@openai/codex/bin/codex.js", "");
        file("@openai/codex/lib/util.js", "");
        // 好几个名字指向同一个脚本（CodeBuddy 的）：挑和脚本同名的
        file(
            "@t/buddy/package.json",
            r#"{"name":"@t/buddy","bin":{"cbc":"./bin/codebuddy","codebuddy":"./bin/codebuddy","Buddy-X":"./bin/other"}}"#,
        );
        file("@t/buddy/bin/codebuddy", "");
        file("@t/buddy/bin/other", "");
        // bin 只写了一个路径：命令名是包名（去掉作用域）；dist 里另有不带 bin 的 package.json
        file(
            "@x/solo/package.json",
            r#"{"name":"@x/solo","bin":"./dist/cli.js"}"#,
        );
        file("@x/solo/dist/package.json", r#"{"type":"module"}"#);
        file("@x/solo/dist/cli.js", "");
        // 不是命令的包
        file("app/package.json", r#"{"name":"app"}"#);
        file("app/src/server.js", "");
        file("server.js", "");
        let command = |path: &str| npm_command(&modules.join(path));
        assert_eq!(
            command("@openai/codex/bin/codex.js").as_deref(),
            Some("codex")
        );
        assert_eq!(
            command("@t/buddy/bin/codebuddy").as_deref(),
            Some("codebuddy")
        );
        assert_eq!(command("@t/buddy/bin/other").as_deref(), Some("buddy-x"));
        assert_eq!(command("@x/solo/dist/cli.js").as_deref(), Some("solo"));
        // 包里不是命令的脚本、不是命令的包、不在包里的、不存在的、相对路径都认不出
        assert_eq!(command("@openai/codex/lib/util.js"), None);
        assert_eq!(command("app/src/server.js"), None);
        assert_eq!(command("server.js"), None);
        assert_eq!(command("@openai/codex/bin/nope.js"), None);
        assert_eq!(npm_command(std::path::Path::new("bin/codex.js")), None);
        // 照命令行认：跳过选项，认过的记下
        let line = |script: &std::path::Path| {
            vec![
                "node".to_string(),
                "--no-warnings".to_string(),
                script.to_string_lossy().into_owned(),
            ]
        };
        let codex = line(&modules.join("@openai/codex/bin/codex.js"));
        assert_eq!(command_of(&codex).as_deref(), Some("codex"));
        assert_eq!(command_of(&codex).as_deref(), Some("codex"));
        assert_eq!(command_of(&line(&modules.join("server.js"))), None);
        // 没认出来的过一阵再找：程序自己升级时包里的文件正在换
        file(
            "late/package.json",
            r#"{"name":"late","bin":{"late":"cli.js"}}"#,
        );
        let late = line(&modules.join("late/cli.js"));
        assert_eq!(command_of(&late), None, "脚本还没放好");
        file("late/cli.js", "");
        assert_eq!(command_of(&late), None, "刚找过，先不再找");
        for known in KNOWN.locked().iter_mut() {
            if known.args == late {
                known.at = std::time::Instant::now().checked_sub(RETRY).unwrap();
            }
        }
        assert_eq!(command_of(&late).as_deref(), Some("late"));
    }

    #[cfg(windows)]
    #[test]
    fn 真的进程_列得出子进程() {
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};
        // cmd 里再起一个 cmd（只是开路的），它再起 ping
        let mut outer = Command::new("cmd.exe")
            .args(["/d", "/c", "cmd.exe /d /c ping.exe -n 30 127.0.0.1"])
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let names = loop {
            let names = children(&Procs::take(), outer.id());
            if names == ["ping"] || Instant::now() > deadline {
                break names;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        // 结束整棵树，免得 ping 留下来
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &outer.id().to_string()])
            .output();
        let _ = outer.wait();
        assert_eq!(names, ["ping"]);
        // 不存在的进程
        assert!(children(&Procs::take(), u32::MAX - 3).is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn 真的进程_node_运行_npm_装的命令报命令名() {
        use std::process::{Command, Stdio};
        // 放在测试程序旁边：Defender 盯着临时目录里新出现的程序
        let dir = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join(format!("programs-npm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        write(
            &dir,
            "a b/node_modules/fake-ai/package.json",
            r#"{"name":"fake-ai","bin":{"fake-ai":"bin/fake.js"}}"#,
        );
        write(&dir, "a b/node_modules/fake-ai/bin/fake.js", "");
        // 拿 findstr 冒充 node：第一个参数当要找的字，没给文件就一直读输入
        let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let node = dir.join("a b").join("node.exe");
        std::fs::copy(format!(r"{system}\System32\findstr.exe"), &node).unwrap();
        let script = dir.join(r"a b\node_modules/fake-ai/bin/fake.js");
        let mut child = Command::new(&node)
            .arg(&script)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let line = win::command_line(child.id());
        let names = children(&Procs::take(), std::process::id());
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir);
        let args = split_command_line(&line.unwrap());
        assert_eq!(args[1], script.to_string_lossy());
        // 测试程序自己起的别的进程（并行的测试）也在里面
        assert!(names.contains(&"fake-ai".to_string()), "{names:?}");
        assert!(!names.contains(&"node".to_string()), "{names:?}");
        assert_eq!(win::command_line(u32::MAX - 3), None);
    }

    #[cfg(windows)]
    #[test]
    fn 真的进程_跑着时程序文件被改名_仍按启动时的名字认() {
        use std::process::{Command, Stdio};
        let dir = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join(format!("programs-renamed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // 拿 findstr 冒充：没给文件就一直读输入
        let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let program = dir.join("claude.exe");
        std::fs::copy(format!(r"{system}\System32\findstr.exe"), &program).unwrap();
        let mut child = Command::new(&program)
            .arg("x")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let old = format!("claude.exe.old.1797918920795.{}", child.id());
        std::fs::rename(&program, dir.join(&old)).unwrap();
        let (procs, image) = (Procs::take(), win::image(child.id()));
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(image.unwrap().ends_with(&old));
        assert_eq!(process_name(&procs, child.id()).as_deref(), Some("claude"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn 真的进程_linux_上_node_运行_npm_装的命令报敲的名字() {
        use std::os::unix::fs::symlink;
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};
        let dir = TempDir::new();
        write(
            &dir.0,
            "lib/node_modules/fake-ai/package.json",
            r#"{"name":"fake-ai","bin":{"fake-ai":"bin/fake.js","fai":"bin/fake.js"}}"#,
        );
        // sh 冒充 node 来运行它：等着读一行（read 是 sh 自己的，不另起进程）
        write(
            &dir.0,
            "lib/node_modules/fake-ai/bin/fake.js",
            "read line; true\n",
        );
        std::fs::create_dir_all(dir.0.join("bin")).unwrap();
        symlink(
            "../lib/node_modules/fake-ai/bin/fake.js",
            dir.0.join("bin/fai"),
        )
        .unwrap();
        // 进程名取自运行时的文件名：叫 node 的链接
        symlink("/bin/sh", dir.0.join("bin/node")).unwrap();
        let mut child = Command::new(dir.0.join("bin/node"))
            .arg(dir.0.join("bin/fai"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id() as i32;
        // 换成新程序时进程名先变，命令行要等内核把参数摆好才读得出来，中间有一小段读到的是空的
        // （多核的机器上 spawn 一返回就去读，常落在这一段里）：两样都好了再认
        let ready = || {
            let args = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            comm(pid).as_deref() == Some("node")
                && args
                    .split(|byte| *byte == 0)
                    .filter(|arg| !arg.is_empty())
                    .count()
                    >= 2
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let name = npm_name(pid, "node".into());
        let plain = npm_name(pid, "sh".into());
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(name, "fai");
        assert_eq!(plain, "sh", "不是 node 这类的不看命令行");
        assert_eq!(npm_name(i32::MAX - 3, "node".into()), "node");
    }
}
