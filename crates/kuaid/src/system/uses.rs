//! 谁在占着这台主机（`system.uses`）：各个进程占多少、是哪个会话起的，在听着的端口是谁的；结束一个进程
//! （`system.end`）。
//!
//! 只有本人的能结束；系统的、别的账号的、Kuai 自己的写着不能（[`Running::fixed`]）。运行的脚本只给文件名：命令行里
//! 可能有密钥。

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use fr_core::i18n::tr;
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::system::{EndAsk, Listening, Running, Uses, UsesAsk};

use super::{EVERY, FIRST, Meter, Proc, local, rest};
use crate::term::programs::whose::{self, Marks};
use crate::term::programs::{self, Procs};

/// 脚本名最长多少个字
const SCRIPT: usize = 64;
/// 叫停以后最多等这么久；Linux 上先好好说，到时候还在就强制结束
const PATIENCE: Duration = Duration::from_secs(3);

/// 一份份量，直到 `stopped`。`shells`：现在各会话的编号和 shell 的进程号。返回这个系统量不量得了。
pub fn watch(
    ask: UsesAsk,
    shells: &dyn Fn() -> Vec<(String, u32)>,
    stopped: &dyn Fn() -> bool,
    each: &mut dyn FnMut(Uses),
) -> bool {
    let Some(first) = local::scan() else {
        return false;
    };
    let mut looker = Looker::default();
    looker.meter.cpu(first.cpu);
    looker.meter.shares(&first.procs);
    let mut wait = FIRST;
    while !rest(wait, stopped) {
        if let Some(uses) = looker.look(ask, &shells()) {
            each(uses);
        }
        wait = EVERY;
    }
    true
}

/// 一个进程里不会变的，只查一次。
#[derive(Clone, Debug)]
struct Known {
    script: String,
    fixed: bool,
}

/// 一直看着时留着的。
#[derive(Default)]
struct Looker {
    meter: Meter,
    marks: Marks,
    known: HashMap<(u32, u64), Known>,
    #[cfg(target_os = "linux")]
    sockets: ports::Sockets,
}

/// 启动的时刻：网页上的数装不下 Windows 的那么多位，少几位一样认得出。
fn stamp(start: u64) -> u64 {
    if cfg!(windows) { start / 10_000 } else { start }
}

impl Looker {
    fn look(&mut self, ask: UsesAsk, shells: &[(String, u32)]) -> Option<Uses> {
        let scan = local::scan()?;
        self.meter.cpu(scan.cpu);
        let shares = self.meter.shares(&scan.procs);
        let pids: Vec<u32> = shells.iter().map(|(_, pid)| *pid).collect();
        let owners = match pids.is_empty() {
            true => HashMap::new(),
            false => whose::owners(&Procs::take(), &pids, &mut self.marks),
        };
        let term_of = |pid: u32| {
            let shell = owners.get(&pid)?;
            let found = shells.iter().find(|(_, pid)| pid == shell)?;
            Some(found.0.clone())
        };
        let alive: HashSet<(u32, u64)> =
            scan.procs.iter().map(|one| (one.pid, one.start)).collect();
        self.known.retain(|key, _| alive.contains(key));
        let listening = self.listeners(&scan.procs);
        let heard: HashSet<u32> = listening.iter().map(|(_, _, pid)| *pid).collect();
        let (count, mem) = (scan.procs.len() as u32, scan.mem);
        let mut by_pid: HashMap<u32, Running> = HashMap::new();
        let mut procs = Vec::new();
        for (one, cpu) in scan.procs.into_iter().zip(shares) {
            let term = term_of(one.pid);
            let (wanted, port) = (ask.all || term.is_some(), heard.contains(&one.pid));
            if !wanted && !port {
                continue;
            }
            let known = self.know(&one);
            let running = Running {
                pid: one.pid,
                started: stamp(one.start),
                name: one.name,
                script: known.script,
                cpu: cpu.unwrap_or_default(),
                mem: one.mem,
                term: term.unwrap_or_default(),
                fixed: known.fixed,
            };
            if port {
                by_pid.insert(running.pid, running.clone());
            }
            if wanted {
                procs.push(running);
            }
        }
        let unknown = || Running {
            fixed: true,
            ..Default::default()
        };
        let ports = (listening.into_iter())
            .map(|(port, local, pid)| Listening {
                port,
                local,
                by: by_pid.get(&pid).cloned().unwrap_or_else(unknown),
            })
            .collect();
        Some(Uses {
            count,
            mem,
            procs,
            ports,
        })
    }

    fn know(&mut self, one: &Proc) -> Known {
        let key = (one.pid, one.start);
        let look = || Known {
            script: match scripted(&one.name) {
                true => script(&one.name, &programs::process_args(one.pid)).unwrap_or_default(),
                false => String::new(),
            },
            fixed: fixed(one.pid, &one.name),
        };
        self.known.entry(key).or_insert_with(look).clone()
    }

    /// 在听着的端口：端口、是不是只听回环地址、哪个进程（看不到的是 0）。一个进程的同一个端口一项。
    fn listeners(&mut self, _procs: &[Proc]) -> Vec<(u16, bool, u32)> {
        #[cfg(windows)]
        let all = crate::term::shared::listeners();
        #[cfg(target_os = "linux")]
        let all = self.sockets.listeners(_procs);
        #[cfg(not(any(windows, target_os = "linux")))]
        let all = Vec::new();
        merged(all)
    }
}

/// 同一个进程在几个地址上听同一个端口的合成一项：有一个别处连得上就是。
fn merged(all: Vec<(u16, bool, u32)>) -> Vec<(u16, bool, u32)> {
    let mut found: Vec<(u16, bool, u32)> = Vec::new();
    for (port, local, pid) in all {
        match (found.iter_mut()).find(|(at, _, by)| (*at, *by) == (port, pid)) {
            Some((_, known, _)) => *known &= local,
            None => found.push((port, local, pid)),
        }
    }
    found.sort_unstable();
    found
}

/// 不能结束的。
fn fixed(pid: u32, name: &str) -> bool {
    let me = crate::exe().ok();
    let me = me.as_ref().and_then(|exe| exe.file_name()?.to_str());
    // 常驻进程、终端的托管进程：结束了会话就没了；桌面端：没保存的就没了
    let ours = me.is_some_and(|me| name.eq_ignore_ascii_case(me)) || plain(name) == "kuai";
    if pid == std::process::id() || ours {
        return true;
    }
    #[cfg(windows)]
    {
        !crate::pipe::mine(pid)
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt as _;
        // SAFETY: 没有参数，只读进程的有效用户
        let own = unsafe { libc::geteuid() };
        let theirs = std::fs::metadata(format!("/proc/{pid}")).map(|meta| meta.uid());
        // 内核线程没有程序文件
        pid <= 2
            || theirs.ok() != Some(own)
            || above().contains(&pid)
            || vital(name)
            || std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|line| line.is_empty())
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        true
    }
}

/// 这个常驻进程的上级（`systemd --user` 这些）：结束了它也跟着没了。
#[cfg(target_os = "linux")]
fn above() -> &'static [u32] {
    static ABOVE: std::sync::OnceLock<Vec<u32>> = std::sync::OnceLock::new();
    ABOVE.get_or_init(|| {
        let up = |pid: &u32| {
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
            // 进程名里可以有空格、括号：从最后一个右括号往后数
            let rest = stat.rsplit_once(')')?.1;
            rest.split_whitespace().nth(1)?.parse().ok()
        };
        std::iter::successors(up(&std::process::id()), up)
            .take_while(|pid| *pid > 1)
            .collect()
    })
}

/// 结束了就连不上、登不进这台主机的：以 root 运行时这些也是「自己的」。
#[cfg(target_os = "linux")]
fn vital(name: &str) -> bool {
    name.starts_with("systemd")
        || matches!(
            name,
            "sshd" | "dropbear" | "init" | "dbus-daemon" | "dbus-broker" | "NetworkManager"
        )
}

/// 进程名小写、去掉 `.exe`。
fn plain(name: &str) -> String {
    let name = name.to_ascii_lowercase();
    name.strip_suffix(".exe").unwrap_or(&name).to_string()
}

/// 单看名字分不清在跑什么的：运行脚本的。
fn scripted(name: &str) -> bool {
    let name = plain(name);
    name.starts_with("python")
        || matches!(
            &name[..],
            "node"
                | "node-mainthread"
                | "mainthread"
                | "bun"
                | "deno"
                | "java"
                | "javaw"
                | "ruby"
                | "perl"
                | "php"
                | "lua"
                | "dotnet"
                | "bash"
                | "sh"
                | "zsh"
                | "dash"
                | "fish"
                | "pwsh"
                | "powershell"
                | "cmd"
        )
}

/// 程序 `name` 照命令行 `args`（第一个是它自己）运行的是哪个脚本，只要文件名。直接给代码的（`-e`、`-c`）没有。
fn script(name: &str, args: &[String]) -> Option<String> {
    let name = plain(name);
    let rest: Vec<&str> = args.iter().skip(1).map(String::as_str).collect();
    let found = match &name[..] {
        "node" | "node-mainthread" | "mainthread" | "bun" | "deno" => {
            return programs::command_of(args).or_else(|| {
                let ran = rest.first() == Some(&"run");
                let script = match ran {
                    true => rest
                        .iter()
                        .skip(1)
                        .find(|arg| !arg.starts_with('-'))
                        .copied(),
                    false => programs::script_of(args),
                };
                file(script?)
            });
        }
        "java" | "javaw" => java(&rest),
        "bash" | "sh" | "zsh" | "dash" | "fish" => {
            let inline = |arg: &&&str| arg.starts_with('-') && !arg.starts_with("--");
            let first = rest.iter().find(|arg| !arg.starts_with('-'));
            let options = rest.iter().take_while(|arg| arg.starts_with('-'));
            let code = options.filter(inline).any(|arg| arg.contains('c'));
            first.filter(|_| !code).copied()
        }
        "pwsh" | "powershell" | "cmd" => (rest.iter())
            .find(|arg| {
                let arg = arg.to_ascii_lowercase();
                [".ps1", ".cmd", ".bat"]
                    .iter()
                    .any(|end| arg.ends_with(end))
            })
            .copied(),
        _ if name.starts_with("python") => python(&rest),
        _ => rest.iter().find(|arg| !arg.starts_with('-')).copied(),
    };
    file(found?)
}

fn python<'a>(rest: &[&'a str]) -> Option<&'a str> {
    let mut rest = rest.iter();
    while let Some(arg) = rest.next() {
        match *arg {
            "-m" => return rest.next().copied(),
            "-c" => return None,
            "-X" | "-W" => {
                rest.next();
            }
            arg if arg.starts_with('-') => {}
            arg => return Some(arg),
        }
    }
    None
}

fn java<'a>(rest: &[&'a str]) -> Option<&'a str> {
    let mut rest = rest.iter();
    while let Some(arg) = rest.next() {
        match *arg {
            "-jar" => return rest.next().copied(),
            "-cp" | "-classpath" | "--class-path" | "-p" | "--module-path" | "--add-modules"
            | "--add-opens" | "--add-exports" => {
                rest.next();
            }
            arg if arg.starts_with('-') => {}
            // 主类只要最后一段
            arg => return arg.rsplit(['.', '/']).next(),
        }
    }
    None
}

/// 路径的最后一段。
fn file(path: &str) -> Option<String> {
    let name = path
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()?;
    let name: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(SCRIPT)
        .collect();
    (!name.trim().is_empty()).then_some(name)
}

/// 结束一个进程，等它退出。
pub fn end(ask: EndAsk) -> anyhow::Result<()> {
    let find = || {
        let procs = local::scan().map(|scan| scan.procs).unwrap_or_default();
        (procs.into_iter()).find(|one| (one.pid, stamp(one.start)) == (ask.pid, ask.started))
    };
    let Some(one) = find() else {
        return Err(ApiError::not_found(tr("该进程已退出")));
    };
    let denied = || ApiError::new(ErrorCode::Denied, tr("没有权限结束此进程"));
    if fixed(one.pid, &one.name) {
        return Err(denied().into());
    }
    let wait = |patience: Duration| {
        let since = Instant::now();
        while alive(&one) {
            if since.elapsed() >= patience {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        true
    };
    #[cfg(windows)]
    let sent = programs::end(one.pid, one.start);
    #[cfg(target_os = "linux")]
    let sent = {
        let send = |signal: libc::c_int| {
            // SAFETY: 只发信号
            unsafe { libc::kill(one.pid as libc::pid_t, signal) == 0 }
        };
        // 号被别的进程用了的不动：发之前刚看过
        send(libc::SIGTERM) && (wait(PATIENCE) || send(libc::SIGKILL))
    };
    #[cfg(not(any(windows, target_os = "linux")))]
    let sent = false;
    match (sent, wait(PATIENCE)) {
        (_, true) => Ok(()),
        (false, _) => Err(denied().into()),
        (true, false) => Err(anyhow::anyhow!("{}", tr("该进程未能结束"))),
    }
}

/// 还在。Linux 上已经结束、只等人收的不算。
fn alive(one: &Proc) -> bool {
    #[cfg(windows)]
    {
        programs::running_still(one.pid, one.start)
    }
    #[cfg(target_os = "linux")]
    {
        programs::left::look(one.pid).is_some_and(|now| now.born == one.start)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = one;
        false
    }
}

/// Linux 上在听着的端口。
#[cfg(any(target_os = "linux", test))]
mod ports {
    /// `/proc/net/tcp`、`tcp6` 里在听着的：端口、是不是只听回环地址、套接字的号。
    pub fn parse(table: &str) -> Vec<(u16, bool, String)> {
        (table.lines().skip(1))
            .filter_map(|line| {
                let words: Vec<&str> = line.split_whitespace().collect();
                let (address, port) = words.get(1)?.split_once(':')?;
                let port = u16::from_str_radix(port, 16).ok()?;
                let inode = words.get(9)?.to_string();
                (words[3] == "0A").then(|| (port, loopback(address), inode))
            })
            .collect()
    }

    /// 地址四个字节一组，每组按这台机器的字节序写（x86、ARM 是倒着的）。
    fn loopback(address: &str) -> bool {
        match address.len() {
            8 => address.ends_with("7F"),
            _ => {
                address == "00000000000000000000000001000000"
                    || address.starts_with("0000000000000000FFFF0000") && address.ends_with("7F")
            }
        }
    }

    /// 各个套接字是哪个进程的。套接字没变就不再去翻各个进程开着什么。
    #[cfg(target_os = "linux")]
    #[derive(Default)]
    pub struct Sockets {
        seen: std::collections::BTreeSet<String>,
        by: std::collections::HashMap<String, u32>,
    }

    #[cfg(target_os = "linux")]
    impl Sockets {
        pub fn listeners(&mut self, procs: &[super::super::Proc]) -> Vec<(u16, bool, u32)> {
            let all: Vec<(u16, bool, String)> = (["/proc/net/tcp", "/proc/net/tcp6"].iter())
                .filter_map(|path| std::fs::read_to_string(path).ok())
                .flat_map(|table| parse(&table))
                .collect();
            let now = all.iter().map(|(_, _, inode)| inode.clone()).collect();
            let gone = |pid: &u32| !procs.iter().any(|one| one.pid == *pid);
            if self.seen != now || self.by.values().any(gone) {
                // 几个进程共用一个的（nginx 的各个 worker）：算最早启动的那个
                let mut order: Vec<&super::super::Proc> = procs.iter().collect();
                order.sort_by_key(|one| (std::cmp::Reverse(one.start), std::cmp::Reverse(one.pid)));
                self.by.clear();
                for one in order {
                    let files = std::fs::read_dir(format!("/proc/{}/fd", one.pid));
                    for file in files.into_iter().flatten().flatten() {
                        let Ok(to) = std::fs::read_link(file.path()) else {
                            continue;
                        };
                        let inode = to.to_str().and_then(crate::term::programs::socket_of);
                        if let Some(inode) = inode.filter(|inode| now.contains(*inode)) {
                            self.by.insert(inode.to_string(), one.pid);
                        }
                    }
                }
                self.seen = now;
            }
            (all.into_iter())
                .map(|(port, local, inode)| {
                    let pid = self.by.get(&inode).copied().unwrap_or(0);
                    (port, local, pid)
                })
                .collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ran(line: &str) -> Option<String> {
        let args: Vec<String> = line.split(' ').map(str::to_string).collect();
        scripted(&args[0]).then(|| script(&args[0], &args))?
    }

    #[test]
    fn 脚本只写文件名() {
        let found = |line: &str| ran(line).unwrap_or_default();
        assert_eq!(
            found("node --inspect /srv/app/server.js --token=x"),
            "server.js"
        );
        assert_eq!(found(r"node.exe C:\app\vite.js"), "vite.js");
        assert_eq!(found("bun run dev"), "dev");
        assert_eq!(found("deno run -A main.ts"), "main.ts");
        assert_eq!(
            found("python3.12 -X dev -m http.server 8000"),
            "http.server"
        );
        assert_eq!(found("python -u tools/serve.py --key abc"), "serve.py");
        assert_eq!(
            found("java -Xmx1g -cp a.jar:b.jar com.example.Main arg"),
            "Main"
        );
        assert_eq!(found("java -Dkey=1 -jar /opt/app.jar"), "app.jar");
        assert_eq!(found("bash -e deploy.sh"), "deploy.sh");
        assert_eq!(found("pwsh -NoProfile -File C:/a/Build.ps1"), "Build.ps1");
        assert_eq!(found("dotnet App.dll"), "App.dll");
        // 直接给代码的、不是运行脚本的没有
        for line in [
            "node -e secret()",
            "python -c secret",
            "bash -lc secret",
            "pwsh -Command secret",
            "chrome --type=gpu",
            "bash",
        ] {
            assert_eq!(ran(line), None, "{line}");
        }
    }

    #[test]
    fn 同一个进程的同一个端口一项() {
        let all = vec![
            (3000, true, 7),
            (22, false, 1),
            (3000, false, 7),
            (3000, true, 8),
            (80, true, 2),
            (80, true, 2),
        ];
        assert_eq!(
            merged(all),
            [
                (22, false, 1),
                (80, true, 2),
                (3000, false, 7),
                (3000, true, 8)
            ]
        );
    }

    #[test]
    fn linux_在听着的端口() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
   0: 0100007F:0BB8 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 101 1 0\n\
   1: 00000000:0016 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 102 1 0\n\
   2: 0100007F:0BB8 0100007F:9999 01 00000000:00000000 00:00000000 00000000  1000        0 103 1 0\n";
        assert_eq!(
            ports::parse(table),
            [(3000, true, "101".into()), (22, false, "102".into())]
        );
        let six = "h\n\
   0: 00000000000000000000000001000000:1F90 0:0 0A 0 0 0 1000 0 201 1\n\
   1: 00000000000000000000000000000000:1F91 0:0 0A 0 0 0 1000 0 202 1\n\
   2: 0000000000000000FFFF00000100007F:1F92 0:0 0A 0 0 0 1000 0 203 1\n";
        let locals: Vec<(u16, bool)> = (ports::parse(six).iter())
            .map(|(port, local, _)| (*port, *local))
            .collect();
        assert_eq!(locals, [(8080, true), (8081, false), (8082, true)]);
    }

    /// 真的量这台电脑：会话的 shell 是这里起的一个，它起的也算它的；端口写着是自己在听，自己不能结束；起的那个能。
    #[test]
    #[cfg(any(windows, target_os = "linux"))]
    fn 量得出是哪个会话的_能结束() {
        use std::process::{Command, Stdio};
        let mut shell = match cfg!(windows) {
            true => Command::new("cmd"),
            false => Command::new("sh"),
        };
        match cfg!(windows) {
            true => shell.args(["/c", "ping -n 60 127.0.0.1 >nul"]),
            false => shell.args(["-c", "sleep 60; true"]),
        };
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut shell, 0x0800_0000);
        let mut shell = shell
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let heard = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = heard.local_addr().unwrap().port();
        let (me, pid) = (std::process::id(), shell.id());
        let shells = || vec![("t1".to_string(), pid)];
        let look = |all: bool, want: &dyn Fn(&Uses) -> bool| {
            let (mut found, done) = (None, std::cell::Cell::new(false));
            let since = Instant::now();
            let over = || done.get() || since.elapsed() > Duration::from_secs(20);
            assert!(watch(UsesAsk { all }, &shells, &over, &mut |uses| {
                done.set(want(&uses));
                found = Some(uses);
            }));
            assert!(done.get(), "{found:?}");
            found.unwrap()
        };
        // 里面起的那个也出来了
        let inner = |uses: &Uses| uses.procs.len() >= 2;
        let uses = look(false, &inner);
        assert!(uses.procs.iter().all(|one| one.term == "t1"), "{uses:?}");
        assert!(uses.procs.iter().any(|one| one.pid == pid && !one.fixed));
        assert!(uses.count as usize > uses.procs.len());
        let own = (uses.ports.iter()).find(|one| one.port == port).unwrap();
        assert!(own.local && own.by.pid == me && own.by.fixed, "{own:?}");
        let all = look(true, &|uses| uses.procs.iter().any(|one| one.pid == me));
        assert_eq!(all.count as usize, all.procs.len());

        let child = (uses.procs.iter()).find(|one| one.pid == pid).unwrap();
        let ask = |pid: u32, started: u64| EndAsk { pid, started };
        assert!(
            end(ask(pid, child.started + 1)).is_err(),
            "号给了别的进程的不动"
        );
        let mine = (all.procs.iter()).find(|one| one.pid == me).unwrap();
        assert!(end(ask(me, mine.started)).is_err());
        end(ask(pid, child.started)).unwrap();
        shell.wait().unwrap();
        for one in uses.procs.iter().filter(|one| one.pid != pid) {
            end(ask(one.pid, one.started)).ok();
        }
    }
}
