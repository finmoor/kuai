//! 认出终端里 OpenCode、Antigravity CLI 在用的会话号，归档的会话「继续」时用（`opencode --session
//! <会话号>`、`agy --conversation <会话号>`）。Claude Code 见 `claude_code.rs`，Codex 见 `archive.rs`。
//!
//! - Antigravity CLI 每次启动写一份日志 `~/.gemini/antigravity-cli/log/cli-<启动时间>.log`：开头写着自己
//!   的进程号（`Starting language server process with pid N`），开、换会话时写 `Created conversation
//!   <会话号>`、`Streaming conversation <会话号>`。进程号是终端 shell 的后代（[`crate::term::descends`]）的
//!   日志就是这个终端里的，取最后写的会话号；认出来以后只接着读新写的。
//! - OpenCode 的会话存在它的服务里，不按进程登记：在终端的目录里直接运行终端里那份程序的
//!   `session list --format json`（带上它的 `--standalone`、`--server`；不经 shell），取目录对得上、
//!   别的终端没认的；标题和终端标题（`OC | 会话名`）对得上的只有一个才算，没有再看 `since` 以后更新过的，
//!   也只有一个才算：拿不准的不认（不休眠、归档不能「继续」），免得接到别的对话上。每问一次起一个进程，
//!   只在终端标题换了（开了、换了会话）时问（[`OpenCodeAsk`]）。

use std::collections::HashSet;
use std::io::{BufRead as _, BufReader, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fr_core::program::{Program, Server};
use serde::Deserialize;

use crate::term::Procs;

/// 找日志、会话时，比第一次看到程序在跑早这么久写的也算（看的间隔）
const SLACK: Duration = Duration::from_secs(60);
/// Antigravity CLI 日志里写进程号的那句
const AGY_PID: &str = "Starting language server process with pid ";
/// Antigravity CLI 日志里写会话号的几句
const AGY_CONVERSATION: [&str; 2] = ["Streaming conversation ", "Created conversation "];
/// 等 `opencode session list` 最多多久
const OPENCODE_WAIT: Duration = Duration::from_secs(20);
/// 同一个标题问不到时，隔这么久再问
const OPENCODE_EVERY: Duration = Duration::from_secs(30);
/// 同一个标题最多问几次
const OPENCODE_TRIES: u32 = 3;

/// Antigravity CLI 的目录（日志在 `log/` 下）。
pub(crate) fn agy_dir() -> PathBuf {
    PathBuf::from(fr_core::dir::home())
        .join(".gemini")
        .join("antigravity-cli")
}

/// 认出来的 Antigravity CLI 日志：写它的进程号、读到了哪。
#[derive(Debug, Clone)]
pub(crate) struct AgyLog {
    path: PathBuf,
    pid: u32,
    read: u64,
}

impl AgyLog {
    /// 写这份日志的进程号。
    pub(crate) fn pid(&self) -> u32 {
        self.pid
    }
}

/// 终端（shell 进程号 `shell`）里的 Antigravity CLI 新写的会话号；没有新写的是 None（照旧用上次的）。
/// `log`：认出的日志，进程还是这个终端里的就接着读，不是了重新找；`since`：第一次看到它在跑的时候，
/// 只找这之后还写过的日志。
pub(crate) fn agy_session(
    dir: &Path,
    procs: &Procs,
    shell: u32,
    log: &mut Option<AgyLog>,
    since: SystemTime,
) -> Option<String> {
    if let Some(known) = log.as_mut() {
        if crate::term::descends(procs, known.pid, shell) {
            let scan = scan_agy(&known.path, known.read)?;
            known.read = scan.end;
            return scan.conversation;
        }
        *log = None;
    }
    let since = since.checked_sub(SLACK).unwrap_or(UNIX_EPOCH);
    let (_, found, scan) = std::fs::read_dir(dir.join("log"))
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_name()?.to_str()?;
            if !(name.starts_with("cli-") && name.ends_with(".log")) {
                return None;
            }
            let modified = entry.metadata().ok()?.modified().ok()?;
            (modified >= since).then_some((modified, path))
        })
        .filter_map(|(modified, path)| {
            let scan = scan_agy(&path, 0)?;
            let pid = scan
                .pid
                .filter(|pid| crate::term::descends(procs, *pid, shell))?;
            let found = AgyLog {
                path,
                pid,
                read: scan.end,
            };
            Some((modified, found, scan))
        })
        .max_by_key(|(modified, ..)| *modified)?;
    *log = Some(found);
    scan.conversation
}

/// 读一段 Antigravity CLI 日志看到的。
#[derive(Debug, Default, PartialEq)]
struct AgyScan {
    /// 读到了哪：最后一个完整的行之后（正写着的半行下次再读）
    end: u64,
    pid: Option<u32>,
    /// 最后写的会话号
    conversation: Option<String>,
}

/// 从 `from` 起读日志 `path`。打不开、读不了是 None。
fn scan_agy(path: &Path, from: u64) -> Option<AgyScan> {
    let mut file = std::fs::File::open(path).ok()?;
    file.seek(SeekFrom::Start(from)).ok()?;
    let mut scan = AgyScan {
        end: from,
        ..Default::default()
    };
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = reader.read_until(b'\n', &mut line).ok()?;
        if read == 0 || !line.ends_with(b"\n") {
            break;
        }
        scan.end += read as u64;
        agy_line(&String::from_utf8_lossy(&line), &mut scan);
    }
    Some(scan)
}

/// 日志的一行：写进程号、会话号的记下。
fn agy_line(line: &str, scan: &mut AgyScan) {
    if scan.pid.is_none()
        && let Some(at) = line.find(AGY_PID)
    {
        let rest = &line[at + AGY_PID.len()..];
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        scan.pid = digits.parse().ok();
    }
    for mark in AGY_CONVERSATION {
        if let Some(at) = line.find(mark) {
            let id = line[at + mark.len()..]
                .split_whitespace()
                .next()
                .unwrap_or_default();
            if fr_core::claude_code::valid_session(id) {
                scan.conversation = Some(id.to_string());
            }
        }
    }
}

/// 终端标题是 OpenCode 的 `OC | 会话名` 时的会话名；不是的（首页写 `OpenCode`）是空的。
pub(crate) fn opencode_title(title: &str) -> &str {
    title
        .trim()
        .strip_prefix("OC | ")
        .map(str::trim)
        .unwrap_or_default()
}

/// 什么时候去问 OpenCode：终端标题里的会话名换了才问；问不到隔 [`OPENCODE_EVERY`] 再问，同一个名字
/// 最多 [`OPENCODE_TRIES`] 次。
#[derive(Debug, Clone, Default)]
pub(crate) struct OpenCodeAsk {
    title: String,
    tries: u32,
    at: Option<Instant>,
}

impl OpenCodeAsk {
    /// 上次问时终端标题里的会话名。
    pub(crate) fn title(&self) -> &str {
        &self.title
    }

    /// 会话名是 `title` 时，现在该不该问。
    pub(crate) fn due(&mut self, title: &str) -> bool {
        if title.is_empty() {
            return false;
        }
        if self.title != title {
            *self = OpenCodeAsk {
                title: title.to_string(),
                ..Default::default()
            };
        }
        self.tries < OPENCODE_TRIES && self.at.is_none_or(|at| at.elapsed() >= OPENCODE_EVERY)
    }

    /// 问过了：问到了就不再问（直到会话名再换）。
    pub(crate) fn asked(&mut self, found: bool) {
        self.at = Some(Instant::now());
        self.tries = match found {
            true => OPENCODE_TRIES,
            false => self.tries + 1,
        };
    }
}

/// `opencode session list --format json` 的一项。
#[derive(Debug, Deserialize)]
struct OpenCodeSession {
    id: String,
    #[serde(default)]
    title: String,
    /// 最后更新的时刻（1970 年以来的毫秒数）
    #[serde(default)]
    updated: u64,
    #[serde(default)]
    directory: String,
}

/// 终端（shell 进程号 `shell`、目录 `cwd`）里的 OpenCode 在用的会话号。`title`：终端标题里的会话名
/// （[`opencode_title`]）；`since`：第一次看到它在跑的时候；`taken`：别的终端认了的。问不到是 None。
pub(crate) fn opencode_session(
    procs: &Procs,
    shell: u32,
    cwd: &str,
    title: &str,
    since: SystemTime,
    taken: &HashSet<String>,
) -> Option<String> {
    let (program, flags) = opencode_process(procs, shell)?;
    let mut args: Vec<String> = ["session", "list", "--format", "json", "-n", "50"]
        .map(str::to_string)
        .into();
    args.extend(flags);
    let out = crate::launch_env::run_exe(&program, &args, Path::new(cwd), OPENCODE_WAIT).ok()?;
    if out.code != Some(0) {
        return None;
    }
    let list: Vec<OpenCodeSession> = serde_json::from_slice(&out.stdout).ok()?;
    pick_opencode(&list, cwd, title, since, taken)
}

/// 终端里的 OpenCode：程序的完整路径和它命令行里要照带的 `--standalone`、`--server <网址>`（用的是哪个
/// 服务，会话就在哪），一个参数一项。它自己起的服务（`serve`）也叫 opencode，先认界面那个。没有在跑的、
/// 查不到程序路径的是 None（不按名字去找别的 opencode）。
fn opencode_process(procs: &Procs, shell: u32) -> Option<(PathBuf, Vec<String>)> {
    let service = opencode_server()?.service;
    let (pid, args) = crate::term::descendants(procs, shell)
        .into_iter()
        .filter(|pid| program_name(*pid).as_deref() == Some(Program::OPENCODE.bin()))
        .map(|pid| (pid, crate::term::process_args(pid)))
        .min_by_key(|(_, args)| args.get(1).is_some_and(|sub| sub == service))?;
    let program = PathBuf::from(image(pid)?);
    Some((program, service_flags(&args)))
}

/// OpenCode 命令行 `args` 里要照带的 `--standalone`、`--server <网址>`。
fn service_flags(args: &[String]) -> Vec<String> {
    let mut flags = Vec::new();
    let Some(server) = opencode_server() else {
        return flags;
    };
    if args.iter().any(|arg| arg == server.standalone) {
        flags.push(server.standalone.to_string());
    }
    let prefix = format!("{}=", server.url);
    let url = (args.iter())
        .position(|arg| arg == server.url)
        .and_then(|at| args.get(at + 1))
        .cloned()
        .or_else(|| (args.iter()).find_map(|arg| arg.strip_prefix(&prefix).map(str::to_string)));
    if let Some(url) = url {
        flags.extend([server.url.to_string(), url]);
    }
    flags
}

/// 程序表里 OpenCode 连服务的参数。
fn opencode_server() -> Option<&'static Server> {
    Program::OPENCODE.spec().term.server.as_ref()
}

/// 进程的程序名（小写，去掉 `.exe`）。
pub(crate) fn program_name(pid: u32) -> Option<String> {
    #[cfg(windows)]
    let name = image(pid)?.rsplit(['\\', '/']).next()?.to_lowercase();
    #[cfg(target_os = "linux")]
    let name = std::fs::read_to_string(format!("/proc/{pid}/comm"))
        .ok()?
        .trim_end()
        .to_lowercase();
    #[cfg(not(any(windows, target_os = "linux")))]
    let name = {
        let _ = pid;
        return None;
    };
    Some(name.strip_suffix(".exe").unwrap_or(&name).to_string())
}

/// 进程的程序文件的完整路径。
fn image(pid: u32) -> Option<String> {
    #[cfg(windows)]
    {
        crate::term::process_image(pid)
    }
    #[cfg(target_os = "linux")]
    {
        let path = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
        Some(path.to_string_lossy().into_owned())
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = pid;
        None
    }
}

/// 从 OpenCode 列的会话里挑这个终端的（见模块说明）。
fn pick_opencode(
    list: &[OpenCodeSession],
    cwd: &str,
    title: &str,
    since: SystemTime,
    taken: &HashSet<String>,
) -> Option<String> {
    let place = dir_key(cwd);
    let since = since
        .checked_sub(SLACK)
        .unwrap_or(UNIX_EPOCH)
        .duration_since(UNIX_EPOCH)
        .map_or(0, |at| at.as_millis() as u64);
    let mine = || {
        list.iter().filter(|session| {
            fr_core::claude_code::valid_session(&session.id)
                && !taken.contains(&session.id)
                && dir_key(&session.directory) == place
        })
    };
    // 只有一个的才算：同名的好几个、这次开起来以后更新过的好几个都拿不准
    let only = |found: Vec<&OpenCodeSession>| match found.as_slice() {
        [one] => Some(one.id.clone()),
        _ => None,
    };
    let named: Vec<&OpenCodeSession> = mine()
        .filter(|session| !title.is_empty() && same_title(&session.title, title))
        .collect();
    match named.len() {
        0 => only(mine().filter(|session| session.updated >= since).collect()),
        1 => only(named),
        _ => only(
            named
                .into_iter()
                .filter(|session| session.updated >= since)
                .collect(),
        ),
    }
}

/// 比目录用的写法：Windows 上不分大小写、斜杠统一；末尾的斜杠不算。
fn dir_key(dir: &str) -> String {
    let key = match cfg!(windows) {
        true => fr_core::dir::windows_key(dir),
        false => dir.to_string(),
    };
    key.trim_end_matches('/').to_string()
}

/// 终端标题里的会话名 `shown` 是不是这个会话的名字 `full`：截短了的（末尾 `…`、`...`）按开头比。
fn same_title(full: &str, shown: &str) -> bool {
    let (full, shown) = (full.trim(), shown.trim());
    match shown
        .strip_suffix('…')
        .or_else(|| shown.strip_suffix("..."))
    {
        Some(head) => !head.trim().is_empty() && full.starts_with(head.trim_end()),
        None => full == shown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::TempDir;

    const LOG: &str = "\
I1209 19:23:06.974205      66 server.go:3103] Starting language server process with pid 4242
I1209 19:23:07.041747       1 server.go:332] Creating CLI server backend: product=antigravity workspaceDirs=[C:\\w\\app]
I1209 19:23:08.100000       1 server.go:1270] Created conversation f52a339d-3cb6-42ce-a2ba-2dff222bdbf8 (backend=X)
I1209 19:23:08.200000       1 conversation_manager.go:1300] Streaming conversation f52a339d-3cb6-42ce-a2ba-2dff222bdbf8
";

    #[test]
    fn antigravity_日志里的进程号和最后的会话号() {
        let temp = TempDir::new();
        std::fs::create_dir_all(&temp.0).unwrap();
        let path = temp.0.join("cli-20261209_192306.log");
        // 最后一行还没写完：不算，下次接着读
        std::fs::write(
            &path,
            format!("{LOG}I1209 19:24:00.0  1 x.go:1] Streaming conversation 0"),
        )
        .unwrap();
        let first = scan_agy(&path, 0).unwrap();
        assert_eq!(first.pid, Some(4242));
        assert_eq!(
            first.conversation.as_deref(),
            Some("f52a339d-3cb6-42ce-a2ba-2dff222bdbf8")
        );
        assert_eq!(first.end, LOG.len() as u64);
        // 换了会话：接着读到新的
        let more = "I1209 19:30:00.0  1 x.go:1] Streaming conversation 11111111-2222-3333-4444-555555555555\n";
        std::fs::write(&path, format!("{LOG}{more}")).unwrap();
        let next = scan_agy(&path, first.end).unwrap();
        assert_eq!(next.pid, None);
        assert_eq!(
            next.conversation.as_deref(),
            Some("11111111-2222-3333-4444-555555555555")
        );
        // 没有新写的
        let idle = scan_agy(&path, next.end).unwrap();
        assert_eq!((idle.end, idle.conversation), (next.end, None));
    }

    #[test]
    fn antigravity_只认这个终端里的进程写的日志_认出来以后接着读() {
        let temp = TempDir::new();
        let dir = temp.0.clone();
        std::fs::create_dir_all(dir.join("log")).unwrap();
        let me = std::process::id();
        let other = LOG.replace("pid 4242", "pid 1");
        std::fs::write(dir.join("log").join("cli-20261209_100000.log"), other).unwrap();
        let procs = Procs::take();
        let since = SystemTime::now();
        let mut log = None;
        // 只有别的进程写的：不认
        assert_eq!(agy_session(&dir, &procs, me, &mut log, since), None);
        assert!(log.is_none());
        let mine = LOG.replace("pid 4242", &format!("pid {me}"));
        let path = dir.join("log").join("cli-20261209_100001.log");
        std::fs::write(&path, &mine).unwrap();
        assert_eq!(
            agy_session(&dir, &procs, me, &mut log, since).as_deref(),
            Some("f52a339d-3cb6-42ce-a2ba-2dff222bdbf8")
        );
        assert!(log.is_some());
        // 没有新写的：没有新会话号（照旧用上次的）
        assert_eq!(agy_session(&dir, &procs, me, &mut log, since), None);
        let more = "I1209 19:30:00.0  1 x.go:1] Created conversation aaaaaaaa-2222-3333-4444-555555555555\n";
        std::fs::write(&path, format!("{mine}{more}")).unwrap();
        assert_eq!(
            agy_session(&dir, &procs, me, &mut log, since).as_deref(),
            Some("aaaaaaaa-2222-3333-4444-555555555555")
        );
    }

    fn session(id: &str, title: &str, updated: u64, directory: &str) -> OpenCodeSession {
        OpenCodeSession {
            id: id.into(),
            title: title.into(),
            updated,
            directory: directory.into(),
        }
    }

    #[test]
    fn opencode_按目录_标题_时间挑() {
        let since = UNIX_EPOCH + Duration::from_secs(10_000);
        let ms = |secs: u64| secs * 1000;
        let (dir, other) = match cfg!(windows) {
            true => (r"C:\w\App", r"C:\w\other"),
            false => ("/w/app", "/w/other"),
        };
        let cwd = match cfg!(windows) {
            true => "c:/w/app/",
            false => "/w/app",
        };
        let list = vec![
            session("ses_old", "以前的", ms(5_000), dir),
            session("ses_new", "修复登录", ms(10_100), dir),
            session("ses_newer", "别的", ms(10_200), dir),
            session("ses_elsewhere", "修复登录", ms(10_300), other),
            session("bad id!", "修复登录", ms(10_400), dir),
        ];
        let none = HashSet::new();
        // 标题对得上的优先（别的目录、不合格的会话号不算）
        assert_eq!(
            pick_opencode(&list, cwd, "修复登录", since, &none).as_deref(),
            Some("ses_new")
        );
        // 标题截短了：按开头比
        assert_eq!(
            pick_opencode(&list, cwd, "以前…", since, &none).as_deref(),
            Some("ses_old")
        );
        // 标题对不上：since 以后更新过的只有一个才算（好几个拿不准，不认），别的终端认了的跳过
        assert_eq!(pick_opencode(&list, cwd, "", since, &none), None);
        let taken = HashSet::from(["ses_newer".to_string()]);
        assert_eq!(
            pick_opencode(&list, cwd, "", since, &taken).as_deref(),
            Some("ses_new")
        );
        let late = since + Duration::from_secs(3600);
        assert_eq!(pick_opencode(&list, cwd, "", late, &none), None);
        // 同名的好几个：这次开起来以后更新过的只有一个才算
        let twins = vec![
            session("ses_a", "新会话", ms(5_000), dir),
            session("ses_b", "新会话", ms(10_100), dir),
        ];
        assert_eq!(
            pick_opencode(&twins, cwd, "新会话", since, &none).as_deref(),
            Some("ses_b")
        );
        assert_eq!(
            pick_opencode(&twins, cwd, "新会话", UNIX_EPOCH, &none),
            None
        );
    }

    #[test]
    fn opencode_的服务参数一个一项_不拼成命令行() {
        let args = |line: &[&str]| line.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
        assert_eq!(
            service_flags(&args(&[
                "opencode",
                "--standalone",
                "--server",
                "http://a b/&x"
            ])),
            args(&["--standalone", "--server", "http://a b/&x"])
        );
        assert_eq!(
            service_flags(&args(&["opencode", "--server=http://h:1"])),
            args(&["--server", "http://h:1"])
        );
        assert!(service_flags(&args(&["opencode", "C:\\w\\repo"])).is_empty());
    }

    #[test]
    fn opencode_终端标题里的会话名_问的节奏() {
        assert_eq!(opencode_title("OC | 修复登录"), "修复登录");
        assert_eq!(opencode_title("OpenCode"), "");
        let mut ask = OpenCodeAsk::default();
        assert!(!ask.due(""));
        assert!(ask.due("修复登录"));
        ask.asked(false);
        // 刚问过：等一会儿再问
        assert!(!ask.due("修复登录"));
        // 换了会话：马上问
        assert!(ask.due("别的"));
        ask.asked(true);
        assert!(!ask.due("别的"));
    }
}
