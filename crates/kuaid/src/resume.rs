//! 认出终端里 OpenCode、Antigravity CLI 在用的会话号，归档的会话「继续」时用（`opencode --session
//! <会话号>`、`agy --conversation <会话号>`）。Claude Code 见 `claude_code.rs`，Codex 见 `archive.rs`。
//!
//! - Antigravity CLI（[`AgySeen`]）：先看到可能的会话号，再照锁文件核实是不是这个终端里的在用（[`Owner`]）。
//!   从这几处看到：
//!   - 它的日志 `~/.gemini/antigravity-cli/log/cli-<启动时间>.log`：开头写着进程号（`Starting language
//!     server process with pid N`），开、换会话时写 `Created conversation <会话号>`、`Streaming
//!     conversation <会话号>`。按秒起名：同一秒启动的几个写在同一份里，互相盖；
//!   - 输入记录 `history.jsonl`：每发一句记一行，带着会话号，几个 agy 共用一份；
//!   - 它的启动参数 `--conversation <会话号>`。
//! - OpenCode 的会话存在它的服务里，不按进程登记：在终端的目录里直接运行终端里那份程序的
//!   `session list --format json`（带上它的 `--standalone`、`--server`；不经 shell），取目录对得上、
//!   别的终端没认的；标题和终端标题（`OC | 会话名`）对得上的只有一个才算，没有再看 `since` 以后更新过的，
//!   也只有一个才算：拿不准的不认（不休眠、归档不能「继续」），免得接到别的对话上。每问一次起一个进程，
//!   只在终端标题换了（开了、换了会话）时问（[`OpenCodeAsk`]）。

use std::collections::HashSet;
use std::io::{BufRead as _, BufReader, Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fr_core::program::{Finder, Program, Server};
use serde::Deserialize;

use crate::term::holds::{self, Opened};
use crate::term::{Procs, Session};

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

/// 认终端里的 Antigravity CLI 在用哪个对话，认到哪了。
#[derive(Debug, Clone, Default)]
pub(crate) struct AgySeen {
    /// 它的进程号
    pid: Option<u32>,
    /// 它什么时候启动的
    started: Option<SystemTime>,
    /// 它的日志、读到了哪
    log: Option<(PathBuf, u64)>,
    /// 输入记录读到了哪
    history: Option<u64>,
    /// 看到了、还没核实的会话号，新的在后
    maybe: Vec<Maybe>,
    /// 输入记录里核实过不是它的
    others: HashSet<String>,
}

/// 可能是它在用的会话号。
#[derive(Debug, Clone, PartialEq)]
struct Maybe {
    id: String,
    /// 从它自己的日志、启动参数里看到的；输入记录是几个 agy 共用的，不算
    own: bool,
    /// 核实过几次，都没有人占着
    looks: u8,
}

/// 一个对话是谁开着的：开着它的 agy 一直占着锁文件 `presence/<会话号>.lock`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Owner {
    /// 这个终端里的
    Ours,
    /// 别的 agy
    Other,
    /// 没有人占着：刚建、还没来得及占，或者已经关了
    Nobody,
    /// 看不出：没有锁文件（早先的版本不写）、查不了，或者占着它的是几个终端共用的服务（`agy server`）
    Unknown,
}

/// 没有人占着的会话号看几次还是这样就算了
const AGY_LOOKS: u8 = 3;
/// 输入记录头一次最多从末尾读这么多
const AGY_HISTORY: u64 = 1024 * 1024;

impl AgySeen {
    /// 终端里的 agy 是进程 `pid`；`known`：已经知道会话号了。换了一个进程（退出后又开的）时从头认，回
    /// true：原来的会话号不是它的。
    pub(crate) fn follow(&mut self, pid: Option<u32>, known: bool) -> bool {
        if pid.is_none() || self.pid == pid {
            return false;
        }
        let changed = self.pid.is_some();
        let started = pid.and_then(crate::term::process_started);
        *self = AgySeen {
            pid,
            started: started.map(|ms| UNIX_EPOCH + Duration::from_millis(ms)),
            ..Default::default()
        };
        if changed || !known {
            let args = pid.map(crate::term::process_args).unwrap_or_default();
            if let Some(id) = agy_resumed(&args) {
                self.note(id, true);
            }
        }
        changed
    }

    /// 它现在用的会话号，没有新看到的是 None（照旧用上次的）。`inside`：进程在不在这个终端里；
    /// `known`：上次认出的；`since`：第一次看到它在跑的时候，只看这之后写的。
    pub(crate) fn look(
        &mut self,
        dir: &Path,
        inside: &dyn Fn(u32) -> bool,
        known: Option<&str>,
        since: SystemTime,
    ) -> Option<String> {
        // 常驻进程换过程序的，第一次看到比它启动晚得多
        let since = self.started.map_or(since, |started| started.min(since));
        let since = since.checked_sub(SLACK).unwrap_or(UNIX_EPOCH);
        self.read_log(&dir.join("log"), inside, since);
        self.read_history(&dir.join("history.jsonl"), known, since);
        self.settle(|id| agy_owner(dir, id, inside))
    }

    /// 读它的日志新写的；还没找到是哪一份的先找：登记的进程在这个终端里的那份。
    fn read_log(&mut self, dir: &Path, inside: &dyn Fn(u32) -> bool, since: SystemTime) {
        let scan = match &mut self.log {
            Some((path, read)) => {
                let Some(scan) = scan_agy(path, *read) else {
                    return;
                };
                *read = scan.end;
                scan
            }
            None => {
                let found = (std::fs::read_dir(dir).into_iter().flatten().flatten())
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
                        (scan.pid.is_some_and(inside)).then_some((modified, path, scan))
                    })
                    .max_by_key(|(modified, ..)| *modified);
                let Some((_, path, scan)) = found else {
                    return;
                };
                self.log = Some((path, scan.end));
                scan
            }
        };
        for id in scan.conversations {
            self.note(id, true);
        }
    }

    /// 读输入记录新写的：每发一句记一行，带着会话号。
    fn read_history(&mut self, path: &Path, known: Option<&str>, since: SystemTime) {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Said {
            /// 1970 年以来的毫秒数
            #[serde(default)]
            timestamp: u64,
            conversation_id: String,
        }
        let since = (since.duration_since(UNIX_EPOCH)).map_or(0, |past| past.as_millis() as u64);
        let read = || -> std::io::Result<(u64, Vec<u8>)> {
            let mut file = std::fs::File::open(path)?;
            let len = file.metadata()?.len();
            // 短了的是清过的，从头读
            let from = (self.history.filter(|read| *read <= len))
                .unwrap_or(len.saturating_sub(AGY_HISTORY));
            file.seek(SeekFrom::Start(from))?;
            let mut new = Vec::new();
            file.take(AGY_HISTORY).read_to_end(&mut new)?;
            // 最后一行可能还没写完：下次再读
            new.truncate(
                new.iter()
                    .rposition(|byte| *byte == b'\n')
                    .map_or(0, |at| at + 1),
            );
            Ok((from + new.len() as u64, new))
        };
        let Ok((end, new)) = read() else {
            return;
        };
        self.history = Some(end);
        for line in new.split(|byte| *byte == b'\n') {
            let Ok(said) = serde_json::from_slice::<Said>(line) else {
                continue;
            };
            let id = said.conversation_id;
            if said.timestamp >= since
                && Some(id.as_str()) != known
                && fr_core::claude_code::valid_session(&id)
                && !self.others.contains(&id)
            {
                self.note(id, false);
            }
        }
    }

    /// 看到一个会话号。
    fn note(&mut self, id: String, own: bool) {
        let before = self.maybe.iter().position(|maybe| maybe.id == id);
        let own = before.is_some_and(|at| self.maybe.remove(at).own) || own;
        self.maybe.push(Maybe { id, own, looks: 0 });
    }

    /// 核实看到的会话号，新的先看：是它的就是正在用的，更早的不用再看。几个 agy 同一秒启动时写在同一份
    /// 日志里（按秒起名，互相盖），自己日志里的也要核实。
    fn settle(&mut self, owner: impl Fn(&str) -> Owner) -> Option<String> {
        let mut waiting = Vec::new();
        let mut found = None;
        for mut maybe in std::mem::take(&mut self.maybe).into_iter().rev() {
            match owner(&maybe.id) {
                Owner::Ours => found = Some(maybe.id),
                Owner::Unknown if maybe.own => found = Some(maybe.id),
                Owner::Other => {
                    self.others.insert(maybe.id);
                }
                Owner::Nobody | Owner::Unknown => {
                    maybe.looks += 1;
                    if maybe.looks < AGY_LOOKS {
                        waiting.push(maybe);
                    }
                }
            }
            if found.is_some() {
                break;
            }
        }
        waiting.reverse();
        self.maybe = waiting;
        found
    }
}

/// 跟着一个终端里的 AI 程序认它在用哪个对话，给对话用：归档那边 10 秒才看一轮。只看插件自己认不准的：`agy`
/// 和占着锁的（程序表的 `locks`）。
#[derive(Debug, Default)]
pub(crate) struct Spotted {
    agy: AgySeen,
    id: Option<String>,
    /// 占着锁的程序的配置目录：看过没有、看到的
    home: Option<Option<PathBuf>>,
}

/// kuaid 看到的，带给插件的 `locate`。
#[derive(Debug, Default)]
pub(crate) struct Spot {
    /// 在用的会话号
    pub conversation: Option<String>,
    /// 开着的对话
    pub opened: Opened,
}

impl Spotted {
    /// 终端 `session` 里的程序 `program`（进程 `pid`、参数 `argv`，不早于 `since` 启动）。
    pub(crate) fn look(
        &mut self,
        session: &Session,
        program: Program,
        (pid, argv): (u32, &[String]),
        since: SystemTime,
    ) -> Spot {
        let Some(shell) = session.shell_pid() else {
            return Spot::default();
        };
        // 看到新的会话号才要查是谁的进程
        let procs = std::cell::OnceCell::new();
        let inside = |other| {
            other == pid || crate::term::descends(procs.get_or_init(Procs::take), other, shell)
        };
        if let Some(locks) = &program.term.locks {
            let home =
                (self.home).get_or_insert_with(|| crate::homes::dir_in_use(program, pid, argv));
            let opened = home
                .as_deref()
                .map(|home| holds::opened(home, locks, &inside));
            return Spot {
                opened: opened.unwrap_or_default(),
                ..Spot::default()
            };
        }
        if program.term.finder != Some(Finder::Agy) {
            return Spot::default();
        }
        if self.agy.follow(Some(pid), false) {
            self.id = None;
        }
        if let Some(id) = (self.agy).look(&agy_dir(), &inside, self.id.as_deref(), since) {
            self.id = Some(id);
        }
        Spot {
            conversation: self.id.clone(),
            ..Spot::default()
        }
    }
}

/// 见 [`Owner`]。
fn agy_owner(dir: &Path, id: &str, inside: &dyn Fn(u32) -> bool) -> Owner {
    let lock = dir.join("presence").join(format!("{id}.lock"));
    if !lock.exists() {
        return Owner::Unknown;
    }
    let Some(by) = crate::term::opened_by(&lock) else {
        return Owner::Unknown;
    };
    let server = |pid: &u32| {
        let args = crate::term::process_args(*pid);
        args.iter().skip(1).any(|arg| arg == "server")
    };
    match &by[..] {
        [] => Owner::Nobody,
        by if by.iter().any(server) => Owner::Unknown,
        by if by.iter().any(|pid| inside(*pid)) => Owner::Ours,
        _ => Owner::Other,
    }
}

/// 启动参数 `args` 里指名继续的会话号（`--conversation <会话号>`、`--resume=<会话号>`）。
fn agy_resumed(args: &[String]) -> Option<String> {
    let flags = Program::AGY.term.resume.as_ref()?.valued;
    let id = args.iter().enumerate().find_map(|(at, arg)| {
        let (name, value) = match arg.split_once('=') {
            Some((name, value)) => (name, Some(value.to_string())),
            None => (arg.as_str(), args.get(at + 1).cloned()),
        };
        flags.contains(&name).then_some(value)?
    })?;
    fr_core::claude_code::valid_session(&id).then_some(id)
}

/// 读一段 Antigravity CLI 日志看到的。
#[derive(Debug, Default, PartialEq)]
struct AgyScan {
    /// 读到了哪：最后一个完整的行之后（正写着的半行下次再读）
    end: u64,
    pid: Option<u32>,
    /// 写过的会话号，新的在后
    conversations: Vec<String>,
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
                scan.conversations.retain(|known| known != id);
                scan.conversations.push(id.to_string());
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
    let (pid, program, flags) = opencode_process(procs, shell)?;
    // 它的状态、数据放在别处的，会话也在那里
    let env: Vec<(String, String)> = (Program::OPENCODE.config_vars())
        .filter_map(|var| Some((var.to_string(), crate::term::process_var(pid, var)??)))
        .collect();
    let mut args: Vec<String> = ["session", "list", "--format", "json", "-n", "50"]
        .map(str::to_string)
        .into();
    args.extend(flags);
    let cwd_dir = Path::new(cwd);
    let out = crate::launch_env::run_exe(&program, &args, &env, cwd_dir, OPENCODE_WAIT).ok()?;
    if out.code != Some(0) {
        return None;
    }
    let list: Vec<OpenCodeSession> = serde_json::from_slice(&out.stdout).ok()?;
    pick_opencode(&list, cwd, title, since, taken)
}

/// 终端里的 OpenCode：进程号、程序的完整路径和它命令行里要照带的 `--standalone`、`--server <网址>`（用的是哪个
/// 服务，会话就在哪），一个参数一项。它自己起的服务（`serve`）也叫 opencode，先认界面那个。没有在跑的、
/// 查不到程序路径的是 None（不按名字去找别的 opencode）。
fn opencode_process(procs: &Procs, shell: u32) -> Option<(u32, PathBuf, Vec<String>)> {
    let (pid, args) = crate::term::descendants(procs, shell)
        .into_iter()
        .filter(|pid| {
            crate::term::started_as(procs, *pid).as_deref() == Some(Program::OPENCODE.bin())
        })
        .map(|pid| (pid, crate::term::process_args(pid)))
        .min_by_key(|(pid, _)| crate::term::is_service(procs, *pid))?;
    let program = PathBuf::from(image(pid)?);
    Some((pid, program, service_flags(&args)))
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
            first.conversations,
            ["f52a339d-3cb6-42ce-a2ba-2dff222bdbf8"]
        );
        assert_eq!(first.end, LOG.len() as u64);
        // 换了会话：接着读到新的
        let more = "I1209 19:30:00.0  1 x.go:1] Streaming conversation 11111111-2222-3333-4444-555555555555\n";
        std::fs::write(&path, format!("{LOG}{more}")).unwrap();
        let next = scan_agy(&path, first.end).unwrap();
        assert_eq!(next.pid, None);
        assert_eq!(next.conversations, ["11111111-2222-3333-4444-555555555555"]);
        // 没有新写的
        let idle = scan_agy(&path, next.end).unwrap();
        assert_eq!((idle.end, idle.conversations), (next.end, Vec::new()));
    }

    #[test]
    fn antigravity_只认这个终端里的进程写的日志_认出来以后接着读() {
        let temp = TempDir::new();
        let dir = temp.0.clone();
        std::fs::create_dir_all(dir.join("log")).unwrap();
        let me = std::process::id();
        let other = LOG.replace("pid 4242", "pid 1");
        std::fs::write(dir.join("log").join("cli-20261209_100000.log"), other).unwrap();
        let since = SystemTime::now();
        let mut seen = AgySeen::default();
        let mut look = || seen.look(&dir, &|pid| pid == me, None, since);
        // 只有别的进程写的：不认
        assert_eq!(look(), None);
        let mine = LOG.replace("pid 4242", &format!("pid {me}"));
        let path = dir.join("log").join("cli-20261209_100001.log");
        std::fs::write(&path, &mine).unwrap();
        assert_eq!(
            look().as_deref(),
            Some("f52a339d-3cb6-42ce-a2ba-2dff222bdbf8")
        );
        // 没有新写的：没有新会话号（照旧用上次的）
        assert_eq!(look(), None);
        let more = "I1209 19:30:00.0  1 x.go:1] Created conversation aaaaaaaa-2222-3333-4444-555555555555\n";
        std::fs::write(&path, format!("{mine}{more}")).unwrap();
        assert_eq!(
            look().as_deref(),
            Some("aaaaaaaa-2222-3333-4444-555555555555")
        );
    }

    /// 会话号：`n` 重复成的。
    fn id(n: char) -> String {
        [8, 4, 4, 4, 12]
            .map(|len| n.to_string().repeat(len))
            .join("-")
    }

    #[test]
    fn antigravity_同一秒启动的写在同一份日志里_照锁文件认出自己的() {
        let temp = TempDir::new();
        let dir = temp.0.clone();
        for sub in ["log", "presence"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        let me = std::process::id();
        let lock = |n: char| dir.join("presence").join(format!("{}.lock", id(n)));
        let since = SystemTime::now();
        let at = (since.duration_since(UNIX_EPOCH).unwrap()).as_millis() as u64;
        let say = |n: char, at: u64| {
            format!(
                r#"{{"display":"x","timestamp":{at},"workspace":"w","conversationId":"{}"}}"#,
                id(n)
            ) + "\n"
        };
        std::fs::write(lock('b'), "").unwrap();
        // 自己的是 a；日志登记的是自己，后面却混进了别人的 b
        let log = format!(
            "x] Starting language server process with pid {me}\nx] Created conversation {}\nx] Streaming conversation {}\n",
            id('a'),
            id('b')
        );
        std::fs::write(dir.join("log").join("cli-20261209_100000.log"), log).unwrap();
        let held = std::fs::File::create(lock('a')).unwrap();
        let mut seen = AgySeen::default();
        assert_eq!(
            seen.look(&dir, &|pid| pid == me, None, since),
            Some(id('a'))
        );
        // 日志被盖掉、登记的是别人的：照输入记录认，早先发的不算
        std::fs::remove_dir_all(dir.join("log")).unwrap();
        let history = dir.join("history.jsonl");
        let mut said = say('c', at - 3_600_000) + &say('a', at) + &say('b', at);
        std::fs::write(&history, &said).unwrap();
        let mut seen = AgySeen::default();
        assert_eq!(
            seen.look(&dir, &|pid| pid == me, None, since),
            Some(id('a'))
        );
        // 换了对话：旧的放开、占上新的。最后一行还没写完，下次再读
        drop(held);
        let _held = std::fs::File::create(lock('d')).unwrap();
        said += &(say('b', at) + &say('d', at) + r#"{"timest"#);
        std::fs::write(&history, &said).unwrap();
        let known = id('a');
        let mut look = || seen.look(&dir, &|pid| pid == me, Some(&known), since);
        assert_eq!(look(), Some(id('d')));
        assert_eq!(look(), None);
        // 常驻进程换过程序：从它启动的时候起找，不从现在起
        let later = since + Duration::from_secs(3600);
        let mut again = AgySeen::default();
        assert_eq!(again.look(&dir, &|pid| pid == me, None, later), None);
        let mut again = AgySeen {
            started: Some(since),
            ..Default::default()
        };
        assert_eq!(
            again.look(&dir, &|pid| pid == me, None, later),
            Some(id('d'))
        );
        // 占着它的不在这个终端里：是别人的
        let mut other = AgySeen::default();
        assert_eq!(other.look(&dir, &|_| false, None, since), None);
        assert!(other.others.contains(&id('d')));
    }

    #[test]
    fn antigravity_还没占上锁的等几次_换了进程从头认() {
        let mut seen = AgySeen::default();
        seen.note(id('a'), true);
        seen.note(id('b'), false);
        let asked = std::cell::RefCell::new(Vec::new());
        let nobody = |id: &str| {
            asked.borrow_mut().push(id[..1].to_string());
            Owner::Nobody
        };
        for _ in 0..4 {
            assert_eq!(seen.settle(nobody), None);
        }
        // 新的先看，各看三次
        assert_eq!(asked.take(), ["b", "a", "b", "a", "b", "a"]);
        // 占上了：是正在用的，更早的不用再看
        seen.note(id('a'), true);
        seen.note(id('b'), false);
        assert_eq!(seen.settle(nobody), None);
        assert_eq!(seen.settle(|_| Owner::Ours), Some(id('b')));
        assert!(seen.maybe.is_empty());
        // 看不出是谁的：自己日志里的照旧认，输入记录里的不认
        seen.note(id('a'), true);
        seen.note(id('b'), false);
        assert_eq!(seen.settle(|_| Owner::Unknown), Some(id('a')));
        // 头一次看到进程不算换；换了才说原来的会话号不是它的
        assert!(!seen.follow(Some(1), true));
        assert!(!seen.follow(Some(1), true));
        assert!(!seen.follow(None, true));
        assert!(seen.follow(Some(2), true));
    }

    #[test]
    fn antigravity_启动参数里指名继续的会话号() {
        let resumed = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
            agy_resumed(&args)
        };
        assert_eq!(resumed(&["agy", "--conversation", &id('a')]), Some(id('a')));
        assert_eq!(
            resumed(&["agy", "--model", "m", &format!("-r={}", id('b'))]),
            Some(id('b'))
        );
        assert_eq!(resumed(&["agy", "-c"]), None);
        assert_eq!(resumed(&["agy", "--resume"]), None);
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
