//! AI 程序留在后台的命令（`nohup … &`、`… &` 起的，只有 Linux 上另外管）：起它们的 shell 早退了，会话结束时
//! 挂断传不到，没有人管。用户关闭、归档会话时找出来，一起结束（[`end_after`]）。Windows 上的见 `escaped`。
//!
//! 几样都对上的才是：
//!
//! - 环境里带着这个会话的标记（[`MARK`]）：开终端时放进去，一路传下去；
//! - 环境里有 AI 程序给命令加的变量（[`fr_core::program::command_vars`]）：人在终端里敲的 `nohup` 没有，不动；
//! - 起它的已经退了，归 init 这类的管。还在的归起它的：OpenCode 的命令是它的后台服务起的。
//!
//! 找到的里面，这几种留下，连同它们起的：
//!
//! - 自己脱离了的后台服务：自成一个会话（`setsid`：adb、tmux、Gradle），或者照老规矩再分身一次、换到根目录
//!   （sccache）。AI 程序跑命令的 shell 也自成一个会话，不算；不开窗口的浏览器也不算，是测试脚本起的；
//! - 各个会话共用的（[`SHARED`]、AI 程序自己的后台服务）和 kuaid；
//! - 有窗口的：看得见，用户自己会关。
//!
//! 休眠时不动它们，恢复以后还在；定时任务自己收会话时也不动：任务里起的服务要留着。

use std::collections::HashSet;

#[cfg(target_os = "linux")]
pub use linux::{end_after, kuaid, look, mark};

/// 认的时候要看的一个进程。
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pid: u32,
    /// 起它的；那个退了的，是接手的 init
    ppid: u32,
    /// 它那个会话（`setsid`）的组长
    leader: u32,
    /// 什么时候启动的（开机以来的时钟滴答数）：进程号被别的进程重用时认得出来
    pub born: u64,
    /// 进程名，小写
    name: String,
}

/// 只有挨个问才知道的，用到才问。
trait Ask {
    /// 是这个会话里的 AI 程序起的命令
    fn ours(&self, pid: u32) -> bool;
    /// 各个会话共用的，或者是 kuaid
    fn shared(&self, one: &Look) -> bool;
    /// 有窗口
    fn windowed(&self, pid: u32) -> bool;
    /// 命令行说了不开窗口（`--headless`）
    fn headless(&self, pid: u32) -> bool;
    /// 工作目录是根目录
    fn at_root(&self, pid: u32) -> bool;
}

/// `all` 里要结束的：AI 程序留下的，和它们起的。`inits` 是接手孤儿的那几个；`told` 是前面已经叫停的，起它的
/// 先退了也还算。
fn find<'a>(
    all: &'a [Look],
    inits: &HashSet<u32>,
    told: &HashSet<(u32, u64)>,
    ask: &impl Ask,
) -> Vec<&'a Look> {
    let left = |one: &Look| {
        inits.contains(&one.ppid)
            && ask.ours(one.pid)
            && !ask.shared(one)
            && !apart(all, one, ask)
            && !ask.windowed(one.pid)
    };
    let mut found: Vec<&Look> = (all.iter())
        .filter(|one| told.contains(&(one.pid, one.born)) || left(one))
        .collect();
    let mut known: HashSet<u32> = found.iter().map(|one| one.pid).collect();
    let mut at = 0;
    while at < found.len() {
        let up = found[at].pid;
        for one in all.iter().filter(|one| one.ppid == up) {
            if !ask.shared(one) && known.insert(one.pid) {
                found.push(one);
            }
        }
        at += 1;
    }
    found
}

/// 自己脱离了终端的后台服务，见模块说明。
fn apart(all: &[Look], one: &Look, ask: &impl Ask) -> bool {
    match one.leader == one.pid {
        true => !super::shell_name(&one.name) && !ask.headless(one.pid),
        // 分身时前面那个做组长、马上退出；AI 程序的 shell 也是组长、也退了，但不会换到根目录
        false => !all.iter().any(|up| up.pid == one.leader) && ask.at_root(one.pid),
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashSet;
    use std::time::{Duration, Instant};

    use super::super::{MARK, SHARED, cmdline, is_service, parse_comm, parse_ppid, parse_start};
    use super::{Ask, Look, find};

    /// 会话的程序最多等这么久退出；挂断以后不退的，2 秒就强杀了
    const WAIT: Duration = Duration::from_secs(10);
    /// 叫停以后等这么久，还不退就强杀：数据库这类要存盘
    const GRACE: Duration = Duration::from_secs(5);
    /// 强杀以后再找这么久：结束的当口可能又起了新的
    const LAST: Duration = Duration::from_secs(2);
    /// 往上数父进程最多数几层
    const DEPTH: usize = 64;

    /// 会话的标记：编号、开出来的时刻、是哪个主目录的 kuaid（开发版各用各的，编号会重）。休眠、恢复、升级前后
    /// 都一样，不用另外存。
    pub fn mark(id: &str, created: u64) -> String {
        use std::os::unix::ffi::OsStrExt as _;
        let root = crate::dirs::kuai_root();
        let home = crate::hooks::fnv(root.as_os_str().as_bytes());
        format!("{id}-{created:x}-{home:x}")
    }

    /// 等会话的程序退出（`alive` 变成假），再结束 AI 程序在里面留下的命令。在自己的线程里做，不等它。
    pub fn end_after(mark: String, alive: impl Fn() -> bool + Send + 'static) {
        let run = move || {
            let since = Instant::now();
            while alive() && since.elapsed() < WAIT {
                std::thread::sleep(Duration::from_millis(50));
            }
            end(&mark);
        };
        let _ = std::thread::Builder::new()
            .name("kuaid-left".into())
            .spawn(run);
    }

    fn end(mark: &str) {
        let (since, mut told) = (Instant::now(), HashSet::new());
        let ask = Proc::new(mark);
        while since.elapsed() < GRACE + LAST {
            let all = snapshot();
            let found = find(&all, &inits(&all), &told, &ask);
            if found.is_empty() {
                return;
            }
            let force = since.elapsed() >= GRACE;
            for one in found {
                let first = told.insert((one.pid, one.born));
                if force || first {
                    signal(one, if force { libc::SIGKILL } else { libc::SIGTERM });
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn signal(one: &Look, signal: libc::c_int) {
        // 号被别的进程用了的不动
        if look(one.pid).is_some_and(|now| now.born == one.born) {
            // SAFETY: 只发信号
            unsafe { libc::kill(one.pid as libc::pid_t, signal) };
        }
    }

    fn snapshot() -> Vec<Look> {
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        (entries.flatten())
            .filter_map(|entry| look(entry.file_name().to_str()?.parse().ok()?))
            .collect()
    }

    /// 查不到、已经结束只等人收的是 None。
    pub fn look(pid: u32) -> Option<Look> {
        let stat = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
        let stat = String::from_utf8_lossy(&stat);
        let mut rest = stat[stat.rfind(')')? + 1..].split_whitespace();
        if matches!(rest.next()?, "Z" | "X") {
            return None;
        }
        Some(Look {
            pid,
            ppid: parse_ppid(&stat)?,
            leader: rest.nth(2)?.parse().ok()?,
            born: parse_start(&stat)?,
            name: parse_comm(&stat)?.to_ascii_lowercase(),
        })
    }

    /// 起它的退了，进程归谁：往上最近的那个肯接手的（`systemd --user`、容器里的 init），没有就是 1 号。终端都是
    /// kuaid 起的，所以一定是 kuaid 上面的哪一个。
    fn inits(all: &[Look]) -> HashSet<u32> {
        let mut found = HashSet::from([1]);
        let mut at = std::process::id();
        for _ in 0..DEPTH {
            let Some(up) = all.iter().find(|one| one.pid == at).map(|one| one.ppid) else {
                break;
            };
            if up == 0 || !found.insert(up) && up != 1 {
                break;
            }
            at = up;
        }
        found
    }

    pub(super) struct Proc<'a> {
        mark: &'a str,
        vars: Vec<&'static str>,
    }

    impl Proc<'_> {
        pub(super) fn new(mark: &str) -> Proc<'_> {
            Proc {
                mark,
                vars: fr_core::program::command_vars(),
            }
        }
    }

    /// 进程启动时的环境变量：名字、值。没有权限看的是空的。
    fn environ(pid: u32) -> Vec<(String, String)> {
        let bytes = std::fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
        (bytes.split(|byte| *byte == 0))
            .filter_map(|item| {
                let item = String::from_utf8_lossy(item);
                let (name, value) = item.split_once('=')?;
                Some((name.to_string(), value.to_string()))
            })
            .collect()
    }

    impl Ask for Proc<'_> {
        fn ours(&self, pid: u32) -> bool {
            let env = environ(pid);
            (env.iter()).any(|(name, value)| name == MARK && value == self.mark)
                && (env.iter()).any(|(name, _)| self.vars.contains(&&name[..]))
        }

        fn shared(&self, one: &Look) -> bool {
            // tmux 的服务进程叫 `tmux: server`
            let name = one.name.split(':').next().unwrap_or_default();
            SHARED.contains(&name) || kuaid(one.pid) || is_service(&Default::default(), one.pid)
        }

        fn windowed(&self, pid: u32) -> bool {
            let env = environ(pid);
            let desktop = (env.iter()).any(|(name, value)| {
                matches!(&name[..], "DISPLAY" | "WAYLAND_DISPLAY") && !value.is_empty()
            });
            desktop && !self.headless(pid) && draws(pid)
        }

        fn headless(&self, pid: u32) -> bool {
            super::super::headless(&cmdline(pid as i32))
        }

        fn at_root(&self, pid: u32) -> bool {
            std::fs::read_link(format!("/proc/{pid}/cwd")).is_ok_and(|dir| dir.as_os_str() == "/")
        }
    }

    /// 常驻进程、终端持有进程：不管是谁起的，都归自己管。
    pub fn kuaid(pid: u32) -> bool {
        let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok();
        let name = exe.as_ref().and_then(|exe| exe.file_name()?.to_str());
        // 升级以后旧文件删了，名字后面多 ` (deleted)`
        name.is_some_and(|name| name.starts_with("kuaid"))
            && (cmdline(pid as i32).iter())
                .any(|arg| arg == "--daemon" || arg == crate::term::keep::FLAG)
    }

    /// 装着画窗口的库。
    fn draws(pid: u32) -> bool {
        let maps = std::fs::read(format!("/proc/{pid}/maps")).unwrap_or_default();
        let maps = String::from_utf8_lossy(&maps);
        ["/libX11.so", "/libxcb.so", "/libwayland-client.so"]
            .iter()
            .any(|lib| maps.contains(lib))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 各问各的答案：写在集合里的是「是」。
    #[derive(Default)]
    struct Told {
        ours: HashSet<u32>,
        shared: HashSet<u32>,
        windowed: HashSet<u32>,
        headless: HashSet<u32>,
        at_root: HashSet<u32>,
    }

    impl Ask for Told {
        fn ours(&self, pid: u32) -> bool {
            self.ours.contains(&pid)
        }
        fn shared(&self, one: &Look) -> bool {
            self.shared.contains(&one.pid)
        }
        fn windowed(&self, pid: u32) -> bool {
            self.windowed.contains(&pid)
        }
        fn headless(&self, pid: u32) -> bool {
            self.headless.contains(&pid)
        }
        fn at_root(&self, pid: u32) -> bool {
            self.at_root.contains(&pid)
        }
    }

    fn one(pid: u32, ppid: u32, leader: u32, name: &str) -> Look {
        Look {
            pid,
            ppid,
            leader,
            born: u64::from(pid),
            name: name.into(),
        }
    }

    fn found(all: &[Look], told: &[(u32, u64)], ask: &Told) -> Vec<u32> {
        let (inits, told) = (HashSet::from([1, 2]), told.iter().copied().collect());
        let mut pids: Vec<u32> = find(all, &inits, &told, ask)
            .iter()
            .map(|one| one.pid)
            .collect();
        pids.sort_unstable();
        pids
    }

    /// 1 是 init，2 是 `systemd --user`，10 是 kuaid，20 是终端的 shell，30 是里面的 AI 程序。
    fn terminal() -> Vec<Look> {
        vec![
            one(1, 0, 1, "systemd"),
            one(2, 1, 2, "systemd"),
            one(10, 2, 10, "kuaid"),
            one(20, 10, 20, "bash"),
            one(30, 20, 20, "claude"),
        ]
    }

    #[test]
    fn 起它的_shell_退了的后台命令要结束_连同它起的() {
        let mut all = terminal();
        // `nohup npm run dev &`：40 是起它的 shell，已经退了
        all.extend([
            one(41, 2, 40, "npm run dev"),
            one(42, 41, 40, "sh"),
            one(43, 42, 40, "node"),
            // 另一个会话的、别人的
            one(50, 2, 49, "node"),
        ]);
        let ask = Told {
            ours: HashSet::from([41, 42, 43]),
            ..Told::default()
        };
        assert_eq!(found(&all, &[], &ask), [41, 42, 43]);
        // 1 号接手的也算
        all[5].ppid = 1;
        assert_eq!(found(&all, &[], &ask), [41, 42, 43]);
    }

    #[test]
    fn 起它的还在的归起它的管() {
        let mut all = terminal();
        all.extend([
            // AI 程序正在跑的命令
            one(41, 30, 41, "bash"),
            one(42, 41, 41, "sleep"),
            // OpenCode 的命令：它的后台服务起的
            one(60, 2, 60, "opencode"),
            one(61, 60, 61, "bash"),
        ]);
        let ask = Told {
            ours: HashSet::from([41, 42, 60, 61]),
            shared: HashSet::from([60]),
            ..Told::default()
        };
        assert!(found(&all, &[], &ask).is_empty());
        // AI 程序被强杀，它的命令没人收：那个 shell 也是组长，照样要结束
        all.retain(|one| one.pid != 30);
        all[4].ppid = 2;
        assert_eq!(found(&all, &[], &ask), [41, 42]);
    }

    #[test]
    fn 自己脱离了的服务_共用的_有窗口的留下_连同它们起的() {
        let mut all = terminal();
        all.extend([
            // setsid 出去的，和它起的
            one(41, 2, 41, "adb"),
            one(42, 41, 41, "adb"),
            // 分身两次、换到根目录的
            one(44, 1, 43, "sccache"),
            // 桌面上的程序
            one(46, 2, 45, "firefox"),
            one(47, 46, 45, "web content"),
            one(48, 1, 40, "ssh-agent"),
        ]);
        let ask = Told {
            ours: HashSet::from([41, 42, 44, 46, 47, 48]),
            shared: HashSet::from([48]),
            windowed: HashSet::from([46]),
            at_root: HashSet::from([44]),
            ..Told::default()
        };
        assert!(found(&all, &[], &ask).is_empty());
        // 测试脚本起的浏览器：也自成一个会话，脚本没了它还在
        all.push(one(70, 2, 70, "chrome"));
        all.push(one(71, 70, 70, "chrome"));
        let ask = Told {
            ours: ask.ours.into_iter().chain([70, 71]).collect(),
            headless: HashSet::from([70]),
            ..ask
        };
        assert_eq!(found(&all, &[], &ask), [70, 71]);
    }

    #[test]
    fn 叫停了一次的_起它的先退了也还算_共用的不跟着结束() {
        let mut all = terminal();
        // 41 起了 42（自成一个会话）和 43（kuaid）；41 先退了
        all.extend([one(42, 2, 42, "esbuild"), one(43, 2, 43, "kuaid")]);
        let ask = Told {
            ours: HashSet::from([42, 43]),
            shared: HashSet::from([43]),
            ..Told::default()
        };
        assert!(found(&all, &[], &ask).is_empty());
        assert_eq!(found(&all, &[(42, 42)], &ask), [42]);
        // 号被别的进程用了的不算
        assert!(found(&all, &[(42, 7)], &ask).is_empty());
        // 起它的还在：kuaid 和它管的不动
        let mut all = terminal();
        all.extend([
            one(41, 2, 40, "start.sh"),
            one(42, 41, 42, "esbuild"),
            one(43, 41, 43, "kuaid"),
            one(44, 43, 44, "bash"),
        ]);
        let ask = Told {
            ours: HashSet::from([41]),
            ..ask
        };
        assert_eq!(found(&all, &[], &ask), [41, 42]);
    }
}
