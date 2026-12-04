//! 对话视图（协议 20，记录怎么精简见 `fr_core::chat`）：订阅一个终端里在跑的 Claude Code 的会话记录，
//! 取记录里的图。
//!
//! - 找会话：`~/.claude/sessions/<进程号>.json` 是 Claude Code 登记的运行中的会话，进程号是终端 shell
//!   的后代（[`crate::term::descends`]）的就是这个终端里的。登记里的会话号变了（`/clear`、`/resume`）
//!   就换一份记录；登记文件没了（退出了）告诉客户端现在没有会话。状态（空闲、干活、等确认）也取自登记。
//! - 读记录（`~/.claude/projects/<目录>/<会话号>.jsonl`）：先从头读，之后每 [`POLL`] 看一次变长了
//!   没有，读新写完的整行。记录被截短了（不该有）就从头再来。请求带 `tail` 时，打开时已有的先读完、
//!   只推最后一段（[`fr_core::chat::tail_start`]），前面的条数记在 `older` 里：很长的会话整份有十几
//!   MB，慢线路上要传好几秒；要看更早的，客户端不带 `tail` 再订阅一次。
//! - 每个订阅一个线程；客户端取消、断开，或者终端结束了就停。
//!
//! Claude Code 的目录：环境变量 `CLAUDE_CONFIG_DIR`（Claude Code 自己认的），没有就是主目录下的 `.claude`。
//! 终端里的 Claude Code 另设了的（命令行 `--settings` 里写的，Linux 上还有它启动时的环境变量）到它的
//! 目录里找。取图只读订阅正在读的那份记录（[`Chats::bound`]），不另按会话号找。

use std::fs::File;
use std::io::{BufRead as _, BufReader, Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use fr_core::chat::{ChatEntry, ChatPush, ChatSession, Reader, Registered, TAIL_BYTES};
use fr_core::protocol::Response;
use serde_json::json;

use crate::conn::Shared;
use crate::out::Outbox;

/// 多久看一次登记和记录
const POLL: Duration = Duration::from_millis(250);
/// 终端里还没认出 Claude Code 时，多久找一次（Windows 上要拍进程快照）
const SCAN_EVERY: Duration = Duration::from_secs(1);
/// 认出了会话、还没找到记录时，多久找一次（新会话发第一条消息才建记录）
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// 一次最多读这么多字节的记录（从头读一份很长的记录时分几次）
const READ_CHUNK: usize = 4 << 20;
/// 一次推送最多带这么多条
const BATCH: usize = 400;
/// 一行记录最长这么多（取图时读一整行）
const LINE_MAX: u64 = 64 << 20;

/// 所有的订阅。
#[derive(Default)]
pub struct Chats {
    watchers: Mutex<Vec<Watcher>>,
    /// 各订阅（连接号，请求编号）正在读的会话号和记录文件：取图只认这里的，不另按会话号找
    files: Mutex<Vec<Bound>>,
}

/// （连接号，请求编号）、会话号、记录文件
type Bound = ((u64, u64), String, PathBuf);

struct Watcher {
    conn: u64,
    id: u64,
    stop: Arc<AtomicBool>,
}

impl Chats {
    /// `chat_watch {term, tail}`：起一个线程跟着这个终端里的 Claude Code，推到 `out`，挂在请求 `id` 上。
    pub fn watch(
        &self,
        shared: &Arc<Shared>,
        conn: u64,
        id: u64,
        term: String,
        tail: bool,
        out: &Outbox,
    ) {
        let stop = Arc::new(AtomicBool::new(false));
        self.watchers.lock().unwrap().push(Watcher {
            conn,
            id,
            stop: stop.clone(),
        });
        let (shared, out) = (shared.clone(), out.clone());
        std::thread::spawn(move || {
            follow(&shared, &term, tail, &out, (conn, id), &stop);
            // 取消了的订阅，队列里还没写的不用再发
            if stop.load(Ordering::Acquire) {
                out.discard(id);
            }
            shared.chats.forget(conn, id);
        });
    }

    /// `chat_watch {term: "archive:<编号>", tail}`：读这条归档记下的 Claude Code 对话记录，读完回 `{}`
    /// 结束。读的那份记录留着给取图用，直到取消、断开。
    pub fn watch_archive(
        &self,
        shared: &Arc<Shared>,
        conn: u64,
        id: u64,
        archive: String,
        tail: bool,
        out: &Outbox,
    ) {
        let stop = Arc::new(AtomicBool::new(false));
        self.watchers.lock().unwrap().push(Watcher {
            conn,
            id,
            stop: stop.clone(),
        });
        let (shared, out) = (shared.clone(), out.clone());
        std::thread::spawn(move || {
            match shared.archive.transcript(&archive) {
                Some((session, cwd, path)) => {
                    shared.chats.bind((conn, id), session.clone(), path.clone());
                    let session = ChatSession {
                        id: session,
                        pid: 0,
                        cwd,
                        version: String::new(),
                        found: true,
                    };
                    read_archive(&out, id, session, path, tail, &stop);
                }
                None => {
                    let none = ChatPush {
                        reset: true,
                        loaded: true,
                        ..Default::default()
                    };
                    send(&out, id, &none, &stop);
                }
            }
            out.push(
                &Response {
                    id,
                    result: Some(json!({})),
                    ..Default::default()
                },
                &[],
            );
            if stop.load(Ordering::Acquire) {
                out.discard(id);
            }
            shared
                .chats
                .watchers
                .lock()
                .unwrap()
                .retain(|watcher| !(watcher.conn == conn && watcher.id == id));
        });
    }

    /// 停掉一条连接上的订阅（`id` 为空时是这条连接上所有的），忘掉它们读的记录。
    pub fn unwatch(&self, conn: u64, id: Option<u64>) {
        let hit = |c: u64, i: u64| c == conn && id.is_none_or(|id| id == i);
        for watcher in self.watchers.lock().unwrap().iter() {
            if hit(watcher.conn, watcher.id) {
                watcher.stop.store(true, Ordering::Release);
            }
        }
        self.files
            .lock()
            .unwrap()
            .retain(|((c, i), ..)| !hit(*c, *i));
    }

    /// 连接 `conn` 上的订阅正在读的、会话 `session` 的记录文件；没有订阅在读它是 None。
    pub fn bound(&self, conn: u64, session: &str) -> Option<PathBuf> {
        self.files
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|((c, _), s, _)| *c == conn && s == session)
            .map(|(_, _, path)| path.clone())
    }

    fn bind(&self, key: (u64, u64), session: String, path: PathBuf) {
        let mut files = self.files.lock().unwrap();
        files.retain(|(k, ..)| *k != key);
        files.push((key, session, path));
    }

    fn forget(&self, conn: u64, id: u64) {
        self.files
            .lock()
            .unwrap()
            .retain(|(key, ..)| *key != (conn, id));
        self.watchers
            .lock()
            .unwrap()
            .retain(|watcher| !(watcher.conn == conn && watcher.id == id));
    }
}

/// Claude Code 的目录。
pub(crate) fn claude_dir() -> PathBuf {
    match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(fr_core::dir::home()).join(".claude"),
    }
}

/// 订阅的线程：直到停下、连接断了、终端结束。
fn follow(
    shared: &Shared,
    term: &str,
    tail: bool,
    out: &Outbox,
    key: (u64, u64),
    stop: &AtomicBool,
) {
    let id = key.1;
    let mut follow = Follow::new(claude_dir(), tail);
    loop {
        if stop.load(Ordering::Acquire) || out.is_closed() {
            return;
        }
        let shell = shared
            .terms
            .get(term)
            .and_then(|session| session.shell_pid());
        let Some(shell) = shell else {
            // 终端结束了：告诉客户端没有会话，流到此为止
            if follow.current.is_some() || !follow.told_none {
                send(
                    out,
                    id,
                    &ChatPush {
                        reset: true,
                        loaded: true,
                        ..Default::default()
                    },
                    stop,
                );
            }
            out.push(
                &Response {
                    id,
                    result: Some(json!({})),
                    ..Default::default()
                },
                &[],
            );
            return;
        };
        let (pushes, more) = follow.step(shell);
        if let Some((session, path)) = follow.bound.take() {
            shared.chats.bind(key, session, path);
        }
        for push in &pushes {
            if !send(out, id, push, stop) {
                return;
            }
        }
        // 从头读一份长的记录时不歇
        if !more {
            std::thread::sleep(POLL);
        }
    }
}

/// 读完归档的一份记录，推给 `out`（挂在请求 `id` 上）；`tail` 只推最后一段。
fn read_archive(
    out: &Outbox,
    id: u64,
    session: ChatSession,
    path: PathBuf,
    tail: bool,
    stop: &AtomicBool,
) {
    let begin = ChatPush {
        reset: true,
        session: Some(session),
        ..Default::default()
    };
    if !send(out, id, &begin, stop) {
        return;
    }
    let mut reading = Tail::new(path);
    let mut entries = Vec::new();
    // 读不了的就推读到的
    while let Ok(Read::Entries(more_entries, more)) = reading.read() {
        entries.extend(more_entries);
        if !more || stop.load(Ordering::Acquire) {
            break;
        }
    }
    for push in loaded_pushes(entries, tail.then_some(TAIL_BYTES)) {
        if !send(out, id, &push, stop) {
            return;
        }
    }
}

/// 打开时已有的记录（读完了）分块推：最后一块带 `loaded`。给了 `budget` 只推最后这么多字节（见
/// [`fr_core::chat::tail_start`]），前面的条数记在带 `loaded` 的那块的 `older` 里。
fn loaded_pushes(entries: Vec<ChatEntry>, budget: Option<usize>) -> Vec<ChatPush> {
    let start = budget.map_or(0, |budget| fr_core::chat::tail_start(&entries, budget));
    let mut pushes: Vec<ChatPush> = entries[start..]
        .chunks(BATCH)
        .map(|batch| ChatPush {
            entries: batch.to_vec(),
            ..Default::default()
        })
        .collect();
    if pushes.is_empty() {
        pushes.push(ChatPush::default());
    }
    if let Some(last) = pushes.last_mut() {
        last.loaded = true;
        last.older = start as u32;
    }
    pushes
}

/// 推一份；队列满了会等，等的时候取消（`stop`）了就放弃，返回 false。
fn send(out: &Outbox, id: u64, push: &ChatPush, stop: &AtomicBool) -> bool {
    let response = Response {
        id,
        chunk: true,
        result: Some(json!(push)),
        ..Default::default()
    };
    out.send_keyed(id, &response, &[], stop)
}

/// 跟着一个终端里的 Claude Code 走到哪了。
struct Follow {
    /// 默认的 Claude Code 目录（[`claude_dir`]）
    default: PathBuf,
    current: Option<Current>,
    /// 刚打开了记录：会话号和文件（交给 [`Chats::bind`]）
    bound: Option<(String, PathBuf)>,
    /// 上一次推的状态
    status: Option<String>,
    /// 上一次找 Claude Code 是什么时候
    scanned: Option<Instant>,
    /// 已经说过「没有会话」了
    told_none: bool,
    /// 上一次核对认定的进程还在不在、有没有更新的
    checked: Option<Instant>,
    /// 打开时已有的记录只推最后一段（请求带 `tail`）
    tail_first: bool,
}

struct Current {
    /// 这个 Claude Code 的目录
    dir: PathBuf,
    session: ChatSession,
    tail: Option<Tail>,
    /// 上一次找记录是什么时候
    looked: Option<Instant>,
    /// 已经说过「读完了」
    loaded: bool,
    /// 打开过记录（之后再打开是重读）
    had_tail: bool,
    /// 只推最后一段时，打开时已有的记录读完以前先攒在这里
    held: Vec<ChatEntry>,
}

impl Follow {
    fn new(default: PathBuf, tail_first: bool) -> Follow {
        Follow {
            default,
            current: None,
            bound: None,
            status: None,
            scanned: None,
            told_none: false,
            checked: None,
            tail_first,
        }
    }

    /// 看一次：返回要推的，和是不是还有没读完的记录（有就别歇）。
    fn step(&mut self, shell: u32) -> (Vec<ChatPush>, bool) {
        let mut pushes = Vec::new();
        // 认定的进程还在不在、是不是还在这个终端里、有没有后起的：强杀、崩溃时登记文件可能没删，Ctrl+Z
        // 挂起后再开一个也一样；不核对就一直停在旧会话上
        if let Some(pid) = self.current.as_ref().map(|c| c.session.pid)
            && self.checked.is_none_or(|at| at.elapsed() >= SCAN_EVERY)
        {
            self.checked = Some(Instant::now());
            let procs = crate::term::Procs::take();
            if !crate::term::descends(&procs, pid, shell) {
                self.current = None;
                self.status = None;
                self.told_none = true;
                self.scanned = None;
                pushes.push(ChatPush {
                    reset: true,
                    loaded: true,
                    ..Default::default()
                });
            } else if let Some((dir, newer, registered)) = find(&self.default, shell)
                && newer > pid
            {
                self.begin(dir, newer, registered, &mut pushes);
            }
        }
        // 登记的会话还在不在、换没换
        if let Some(current) = &self.current {
            match read_registered(&current.dir, current.session.pid) {
                Some(registered) if registered.session == current.session.id => {
                    self.status_change(&registered.status, &mut pushes);
                }
                Some(registered) => {
                    let (dir, pid) = (current.dir.clone(), current.session.pid);
                    self.begin(dir, pid, registered, &mut pushes);
                }
                None => {
                    self.current = None;
                    self.status = None;
                    self.told_none = true;
                    pushes.push(ChatPush {
                        reset: true,
                        loaded: true,
                        ..Default::default()
                    });
                }
            }
        }
        // 还没认出来：找一找
        if self.current.is_none() && self.scanned.is_none_or(|at| at.elapsed() >= SCAN_EVERY) {
            self.scanned = Some(Instant::now());
            match find(&self.default, shell) {
                Some((dir, pid, registered)) => self.begin(dir, pid, registered, &mut pushes),
                None if !self.told_none => {
                    self.told_none = true;
                    pushes.push(ChatPush {
                        reset: true,
                        loaded: true,
                        ..Default::default()
                    });
                }
                None => {}
            }
        }
        let Some(current) = &mut self.current else {
            return (pushes, false);
        };
        // 记录：还没找到的找一找，找到了的读新写的
        if current.tail.is_none() && current.looked.is_none_or(|at| at.elapsed() >= LOOK_EVERY) {
            current.looked = Some(Instant::now());
            if let Some(path) = transcript(&current.dir, &current.session.cwd, &current.session.id)
            {
                self.bound = Some((current.session.id.clone(), path.clone()));
                current.tail = Some(Tail::new(path));
                current.session.found = true;
                // 读失败后又找到了：从头重读，客户端也要清掉已有的记录，不然重复追加
                let reload = std::mem::replace(&mut current.had_tail, true);
                if reload {
                    current.loaded = false;
                    current.held.clear();
                }
                pushes.push(ChatPush {
                    reset: reload,
                    session: Some(current.session.clone()),
                    status: reload.then(|| self.status.clone()).flatten(),
                    ..Default::default()
                });
            } else if !current.loaded {
                // 新会话还没有记录：已有的（没有）算读完了
                current.loaded = true;
                pushes.push(ChatPush {
                    loaded: true,
                    ..Default::default()
                });
            }
        }
        let Some(tail) = &mut current.tail else {
            return (pushes, false);
        };
        match tail.read() {
            // 只推最后一段：打开时已有的读完以前先攒着
            Ok(Read::Entries(entries, more)) if self.tail_first && !current.loaded => {
                current.held.extend(entries);
                if !more {
                    current.loaded = true;
                    let held = std::mem::take(&mut current.held);
                    pushes.extend(loaded_pushes(held, Some(TAIL_BYTES)));
                }
                (pushes, more)
            }
            Ok(Read::Entries(entries, more)) => {
                let finished = !more && !current.loaded;
                let count = entries.len();
                for (index, batch) in entries.chunks(BATCH).enumerate() {
                    let last = (index + 1) * BATCH >= count;
                    pushes.push(ChatPush {
                        entries: batch.to_vec(),
                        loaded: finished && last,
                        ..Default::default()
                    });
                }
                if finished {
                    current.loaded = true;
                    if count == 0 {
                        pushes.push(ChatPush {
                            loaded: true,
                            ..Default::default()
                        });
                    }
                }
                (pushes, more)
            }
            // 被截短了：从头再来
            Ok(Read::Shrunk) => {
                let path = tail.path.clone();
                current.tail = Some(Tail::new(path));
                current.loaded = false;
                current.held.clear();
                pushes.push(ChatPush {
                    reset: true,
                    session: Some(current.session.clone()),
                    status: self.status.clone(),
                    ..Default::default()
                });
                (pushes, true)
            }
            // 读不了（被删了、换了名）：过一会儿重新找
            Err(_) => {
                current.tail = None;
                current.session.found = false;
                (pushes, false)
            }
        }
    }

    /// 换成（开始跟着）这个会话：从头读它的记录。
    fn begin(
        &mut self,
        dir: PathBuf,
        pid: u32,
        registered: Registered,
        pushes: &mut Vec<ChatPush>,
    ) {
        let session = ChatSession {
            id: registered.session.clone(),
            pid,
            cwd: registered.cwd.clone(),
            version: registered.version.clone(),
            found: false,
        };
        self.current = Some(Current {
            dir,
            session: session.clone(),
            tail: None,
            looked: None,
            loaded: false,
            had_tail: false,
            held: Vec::new(),
        });
        self.status = Some(registered.status.clone());
        self.told_none = false;
        self.checked = Some(Instant::now());
        pushes.push(ChatPush {
            reset: true,
            session: Some(session),
            status: Some(registered.status),
            ..Default::default()
        });
    }

    fn status_change(&mut self, status: &str, pushes: &mut Vec<ChatPush>) {
        if self.status.as_deref() != Some(status) {
            self.status = Some(status.to_string());
            pushes.push(ChatPush {
                status: Some(status.to_string()),
                ..Default::default()
            });
        }
    }
}

/// 读登记文件 `sessions/<pid>.json`。没有、读不了是 None。
fn read_registered(dir: &Path, pid: u32) -> Option<Registered> {
    let text = std::fs::read_to_string(dir.join("sessions").join(format!("{pid}.json"))).ok()?;
    Registered::parse(&text)
}

/// 找这个终端里在跑的 Claude Code，返回它的目录、进程号和登记：先找默认目录 `default` 里登记了的；
/// 没有再看 `shell` 起的各个进程自己设的目录（[`own_dir`]）里有没有它的登记。
pub(crate) fn find(default: &Path, shell: u32) -> Option<(PathBuf, u32, Registered)> {
    let procs = crate::term::Procs::take();
    if let Some((pid, registered)) = find_in(default, &procs, shell) {
        return Some((default.to_path_buf(), pid, registered));
    }
    crate::term::descendants(&procs, shell)
        .into_iter()
        .filter_map(|pid| {
            let dir = own_dir(pid).filter(|dir| dir != default)?;
            let registered = read_registered(&dir, pid)?;
            Some((dir, pid, registered))
        })
        .max_by_key(|(_, pid, _)| *pid)
}

/// 目录 `dir` 里登记了的进程里，是 `shell` 后代的；有几个时取进程号大的那个（一般是后起的，在
/// Claude Code 里又开了一个的情况几乎没有）。
fn find_in(dir: &Path, procs: &crate::term::Procs, shell: u32) -> Option<(u32, Registered)> {
    std::fs::read_dir(dir.join("sessions"))
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            name.to_str()?.strip_suffix(".json")?.parse().ok()
        })
        .filter(|pid| crate::term::descends(procs, *pid, shell))
        .filter_map(|pid| Some((pid, read_registered(dir, pid)?)))
        .max_by_key(|(pid, _)| *pid)
}

/// 进程 `pid` 自己设的 Claude Code 目录：命令行 `--settings` 里的 `CLAUDE_CONFIG_DIR`，其次（Linux）
/// 它启动时的环境变量。都没有是 None。相对路径按它的工作目录解析，取不到工作目录时不按 kuaid 的
/// 目录猜。
fn own_dir(pid: u32) -> Option<PathBuf> {
    const NAME: &str = "CLAUDE_CONFIG_DIR";
    let cwd = crate::term::process_cwd(pid);
    let dir = fr_core::task::settings_env(&crate::term::process_args(pid), cwd.as_deref())
        .into_iter()
        .rev()
        .find(|(name, _)| name == NAME)
        .map(|(_, value)| value)
        .or_else(|| crate::term::process_env(pid, NAME))
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)?;
    match (dir.is_absolute(), cwd) {
        (true, _) => Some(dir),
        (false, Some(cwd)) => Some(cwd.join(dir)),
        (false, None) => None,
    }
}

/// 会话号是 `session` 的记录在哪：先看工作目录对应的那个目录，没有再到各个目录下找。
pub(crate) fn transcript(dir: &Path, cwd: &str, session: &str) -> Option<PathBuf> {
    if !fr_core::chat::valid_session(session) {
        return None;
    }
    let projects = dir.join("projects");
    let name = format!("{session}.jsonl");
    let guess = projects.join(fr_core::chat::project_dir(cwd)).join(&name);
    if plain_file(&projects, &guess) {
        return Some(guess);
    }
    std::fs::read_dir(&projects)
        .ok()?
        .flatten()
        .map(|entry| entry.path().join(&name))
        .find(|path| plain_file(&projects, path))
}

/// 是 `root` 里面的普通文件：链接不算，解开后也不能出了 `root`（链接指到别处的记录不读）。
fn plain_file(root: &Path, path: &Path) -> bool {
    let plain = std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file());
    plain
        && match (root.canonicalize(), path.canonicalize()) {
            (Ok(root), Ok(path)) => path.starts_with(root),
            _ => false,
        }
}

enum Read {
    /// 新读到的条目；`more`：后面还有没读的
    Entries(Vec<ChatEntry>, bool),
    /// 文件比读过的还短了
    Shrunk,
}

/// 跟着一份记录的尾巴读。
struct Tail {
    path: PathBuf,
    /// 读过、交出去了的整行到第几个字节
    offset: u64,
    /// 读了、还没换行的半行
    partial: Vec<u8>,
    /// 半行里前这么多字节已经扫过、没有换行
    scanned: usize,
    /// 正在跳过一行超长的（还没读到它的换行）
    skipping: bool,
    /// 打开时那份文件的身份（见 [`identity`]）
    ident: Option<u128>,
    reader: Reader,
}

/// 一行记录最多缓存这么多：超了的整行跳过（不解析），免得一行没写完的超长内容一直占内存。
const PARTIAL_MAX: usize = 64 << 20;

/// 文件的身份：被换成了另一个文件（改名覆盖、重建）时和原来的不一样。Unix 是设备号加 inode，
/// 别的系统看创建时间；读不到是 None（不判断）。
fn identity(meta: &std::fs::Metadata) -> Option<u128> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        Some((u128::from(meta.dev()) << 64) | u128::from(meta.ino()))
    }
    #[cfg(not(unix))]
    {
        let created = meta.created().ok()?;
        Some(
            created
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?
                .as_nanos(),
        )
    }
}

impl Tail {
    fn new(path: PathBuf) -> Tail {
        Tail {
            path,
            offset: 0,
            partial: Vec::new(),
            scanned: 0,
            skipping: false,
            ident: None,
            reader: Reader::default(),
        }
    }

    fn read(&mut self) -> Result<Read> {
        let meta = std::fs::metadata(&self.path)?;
        // 换了文件：旧的游标、半行都不能用，从头再来
        let now = identity(&meta);
        if self.ident.is_some() && now.is_some() && self.ident != now {
            return Ok(Read::Shrunk);
        }
        self.ident = now;
        let len = meta.len();
        let read_to = self.offset + self.partial.len() as u64;
        if len < read_to {
            return Ok(Read::Shrunk);
        }
        if len == read_to {
            return Ok(Read::Entries(Vec::new(), false));
        }
        let mut file = File::open(&self.path)?;
        file.seek(SeekFrom::Start(read_to))?;
        let want = (len - read_to).min(READ_CHUNK as u64);
        let mut chunk = Vec::with_capacity(want as usize);
        file.take(want).read_to_end(&mut chunk)?;
        let more = read_to + (chunk.len() as u64) < len;
        // 正在跳过超长的一行：丢到换行为止，位置照样往前走
        if self.skipping {
            match chunk.iter().position(|byte| *byte == b'\n') {
                Some(end) => {
                    self.offset += end as u64 + 1;
                    chunk.drain(..=end);
                    self.skipping = false;
                }
                None => {
                    self.offset += chunk.len() as u64;
                    chunk.clear();
                }
            }
        }
        self.partial.extend_from_slice(&chunk);
        let mut entries = Vec::new();
        let mut start = 0;
        // 半行里已经扫过、没有换行的那一截不再扫
        while let Some(end) = self.partial[start.max(self.scanned)..]
            .iter()
            .position(|byte| *byte == b'\n')
            .map(|end| end + start.max(self.scanned) - start)
        {
            let line = &self.partial[start..start + end];
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if !line.is_empty() {
                entries.extend(
                    self.reader
                        .line(&String::from_utf8_lossy(line), self.offset + start as u64),
                );
            }
            start += end + 1;
        }
        self.offset += start as u64;
        self.partial.drain(..start);
        self.scanned = self.partial.len();
        if self.partial.len() > PARTIAL_MAX {
            eprintln!(
                "kuaid: 对话记录里有超长的一行（超过 {} MB），已跳过",
                PARTIAL_MAX >> 20
            );
            self.offset += self.partial.len() as u64;
            self.partial.clear();
            self.scanned = 0;
            self.skipping = true;
        }
        Ok(Read::Entries(entries, more))
    }
}

/// `chat_image {session, at, index}`：这个连接上订阅正在读的记录（`path`，见 [`Chats::bound`]）里，
/// 从第 `at` 字节开始的那一行的第 `index` 张图。不按会话号另找：同号的记录可能在别的目录里。
/// 返回类型和内容。
pub fn image(path: Option<&Path>, at: u64, index: u32) -> Result<(String, Vec<u8>)> {
    let Some(path) = path else {
        bail!("没有在读这个会话的记录");
    };
    let mut file = File::open(path).with_context(|| format!("无法打开 {}", path.display()))?;
    file.seek(SeekFrom::Start(at))?;
    let mut line = Vec::new();
    BufReader::new(file.take(LINE_MAX)).read_until(b'\n', &mut line)?;
    let line = String::from_utf8_lossy(&line);
    fr_core::chat::image_at(line.trim_end(), index).context("记录里没有这张图")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::TempDir;
    use fr_core::chat::ChatBody;
    use std::io::Write as _;

    fn line(file: &Path, value: serde_json::Value) {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(file)
            .unwrap();
        writeln!(f, "{value}").unwrap();
    }

    fn register(dir: &Path, pid: u32, session: &str, status: &str) {
        std::fs::create_dir_all(dir.join("sessions")).unwrap();
        let text = json!({"pid": pid, "sessionId": session, "cwd": "/w/repo", "status": status, "version": "2.1.332"});
        std::fs::write(
            dir.join("sessions").join(format!("{pid}.json")),
            text.to_string(),
        )
        .unwrap();
    }

    fn user(uuid: &str, parent: Option<&str>, text: &str) -> serde_json::Value {
        json!({"type": "user", "uuid": uuid, "parentUuid": parent, "message": {"role": "user", "content": text}})
    }

    /// 以测试进程当终端找 Claude Code 的测试一个一个跑：别的测试起的带 `--settings` 的子进程也是
    /// 这个进程的后代，同时跑会被认出来。
    static SCAN: Mutex<()> = Mutex::new(());

    fn scan_lock() -> std::sync::MutexGuard<'static, ()> {
        SCAN.lock().unwrap_or_else(|err| err.into_inner())
    }

    fn temp() -> (TempDir, PathBuf) {
        let temp = TempDir::new();
        std::fs::create_dir_all(&temp.0).unwrap();
        let dir = temp.0.clone();
        (temp, dir)
    }

    /// 终端 shell 就是登记的进程本身（测试里没有真的进程树）。
    #[test]
    fn 跟着会话_状态_新写的行_换会话_退出() {
        let _scan = scan_lock();
        let (_temp, dir) = temp();
        let me = std::process::id();
        let mut follow = Follow::new(dir.clone(), false);
        // 还没有 Claude Code：说一次没有
        let (pushes, _) = follow.step(me);
        assert_eq!(
            pushes,
            [ChatPush {
                reset: true,
                loaded: true,
                ..Default::default()
            }]
        );
        assert!(follow.step(me).0.is_empty());
        // 登记了、还没有记录
        register(&dir, me, "s1", "idle");
        follow.scanned = None;
        let (pushes, _) = follow.step(me);
        assert!(pushes[0].reset);
        assert_eq!(pushes[0].session.as_ref().unwrap().id, "s1");
        assert_eq!(pushes[0].status.as_deref(), Some("idle"));
        assert!(pushes[1].loaded);
        // 记录出现了，半行不读
        let projects = dir.join("projects").join("-w-repo");
        std::fs::create_dir_all(&projects).unwrap();
        let file = projects.join("s1.jsonl");
        line(&file, user("u1", None, "你好"));
        std::fs::OpenOptions::new()
            .append(true)
            .open(&file)
            .unwrap()
            .write_all(br#"{"type":"user","uuid":"u2""#)
            .unwrap();
        follow.current.as_mut().unwrap().looked = None;
        let (pushes, _) = follow.step(me);
        assert!(pushes[0].session.as_ref().unwrap().found);
        let entries: Vec<&ChatEntry> = pushes.iter().flat_map(|p| &p.entries).collect();
        assert_eq!(entries.len(), 1);
        assert!(matches!(&entries[0].body, ChatBody::User { text, .. } if text == "你好"));
        // 写完那半行
        std::fs::OpenOptions::new()
            .append(true)
            .open(&file)
            .unwrap()
            .write_all(
                r#","parentUuid":"u1","message":{"role":"user","content":"再见"}}
"#
                .as_bytes(),
            )
            .unwrap();
        register(&dir, me, "s1", "busy");
        let (pushes, _) = follow.step(me);
        assert_eq!(pushes[0].status.as_deref(), Some("busy"));
        let entries: Vec<&ChatEntry> = pushes.iter().flat_map(|p| &p.entries).collect();
        assert_eq!(entries[0].parent.as_deref(), Some("u1"));
        // /clear：同一个进程换了会话号
        register(&dir, me, "s2", "idle");
        let (pushes, _) = follow.step(me);
        assert!(pushes[0].reset);
        assert_eq!(pushes[0].session.as_ref().unwrap().id, "s2");
        // 退出：登记文件没了
        std::fs::remove_file(dir.join("sessions").join(format!("{me}.json"))).unwrap();
        let (pushes, _) = follow.step(me);
        assert_eq!(
            pushes[0],
            ChatPush {
                reset: true,
                loaded: true,
                ..Default::default()
            }
        );
    }

    /// 只推最后一段：从一轮的开头起，前面的条数记在带 `loaded` 的那块上。
    #[test]
    fn 只推最后一段() {
        let entry = |uuid: &str, body: ChatBody| ChatEntry {
            uuid: uuid.into(),
            parent: None,
            at: String::new(),
            body,
        };
        let ask = |uuid: &str| {
            entry(
                uuid,
                ChatBody::User {
                    text: "问".into(),
                    images: Vec::new(),
                },
            )
        };
        let answer = |uuid: &str| {
            entry(
                uuid,
                ChatBody::Text {
                    text: "答".repeat(300),
                    model: String::new(),
                },
            )
        };
        let entries = vec![ask("u1"), answer("a1"), ask("u2"), answer("a2")];
        let pushes = loaded_pushes(entries.clone(), Some(100));
        let sent: Vec<&str> = pushes
            .iter()
            .flat_map(|p| &p.entries)
            .map(|e| e.uuid.as_str())
            .collect();
        assert_eq!(sent, ["u2", "a2"]);
        let last = pushes.last().unwrap();
        assert!(last.loaded && last.older == 2);
        // 不限：整份，`older` 是 0
        let pushes = loaded_pushes(entries, None);
        assert_eq!(pushes.iter().map(|p| p.entries.len()).sum::<usize>(), 4);
        assert!(pushes.last().unwrap().loaded && pushes.last().unwrap().older == 0);
        // 没有条目也说读完了
        assert_eq!(
            loaded_pushes(Vec::new(), Some(100)),
            [ChatPush {
                loaded: true,
                ..Default::default()
            }]
        );
    }

    /// 带 `tail` 跟着会话：已有的读完才推（一块里带 `loaded`），之后新写的照常推。
    #[test]
    fn 带_tail_跟着会话() {
        let _scan = scan_lock();
        let (_temp, dir) = temp();
        let me = std::process::id();
        register(&dir, me, "s1", "idle");
        let projects = dir.join("projects").join("-w-repo");
        std::fs::create_dir_all(&projects).unwrap();
        let file = projects.join("s1.jsonl");
        line(&file, user("u1", None, "你好"));
        line(&file, user("u2", Some("u1"), "在吗"));
        let mut follow = Follow::new(dir.clone(), true);
        let mut pushes = Vec::new();
        for _ in 0..3 {
            pushes.extend(follow.step(me).0);
        }
        let loaded: Vec<&ChatPush> = pushes.iter().filter(|p| p.loaded).collect();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].entries.len(), 2);
        assert_eq!(loaded[0].older, 0);
        line(&file, user("u3", Some("u2"), "再见"));
        let (pushes, _) = follow.step(me);
        let entries: Vec<&ChatEntry> = pushes.iter().flat_map(|p| &p.entries).collect();
        assert_eq!(entries.len(), 1);
        assert!(!pushes.iter().any(|p| p.loaded));
    }

    /// 认定的进程没了（登记文件却还在）：丢掉重新找，不停在旧会话上。
    #[test]
    fn 认定的进程不在了就丢掉() {
        let _scan = scan_lock();
        let (_temp, dir) = temp();
        let me = std::process::id();
        let dead = 4_000_000_000;
        register(&dir, dead, "s1", "idle");
        let mut follow = Follow::new(dir.clone(), false);
        let mut pushes = Vec::new();
        let registered = read_registered(&dir, dead).unwrap();
        follow.begin(dir.clone(), dead, registered, &mut pushes);
        follow.checked = None;
        let (pushes, _) = follow.step(me);
        assert!(follow.current.is_none());
        assert_eq!(
            pushes[0],
            ChatPush {
                reset: true,
                loaded: true,
                ..Default::default()
            }
        );
    }

    #[test]
    fn 别的终端里的不认() {
        let _scan = scan_lock();
        let (_temp, dir) = temp();
        // 进程号 1 不是这个进程的后代
        register(&dir, 1, "s1", "idle");
        assert!(find(&dir, std::process::id()).is_none());
        register(&dir, std::process::id(), "s2", "idle");
        let (found, _, registered) = find(&dir, std::process::id()).unwrap();
        assert_eq!((found, registered.session.as_str()), (dir, "s2"));
    }

    /// 起一个命令行里带 `--settings`（Linux 上再设环境变量）的子进程，等它的命令行读得出来。
    #[cfg(any(windows, target_os = "linux"))]
    fn spawn_with_settings(settings: &str, env_dir: &Path) -> std::process::Child {
        use std::process::{Command, Stdio};
        // Windows：cmd 运行完 rem 留着等输入；Linux：sh 等着读一行，后面的参数是 $0、$1……
        #[cfg(windows)]
        let mut cmd = {
            let mut cmd = Command::new("cmd.exe");
            cmd.args(["/d", "/q", "/k", "rem", "--settings", settings]);
            cmd
        };
        #[cfg(unix)]
        let mut cmd = {
            let mut cmd = Command::new("sh");
            cmd.args(["-c", "read line", "sh", "--settings", settings]);
            cmd
        };
        let child = cmd
            .env("CLAUDE_CONFIG_DIR", env_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !crate::term::process_args(child.id()).contains(&settings.to_string())
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        child
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn 终端里的_claude_code_用_settings_换了目录也认得() {
        let _scan = scan_lock();
        let (_temp, root) = temp();
        let (default, own) = (root.join("default"), root.join("own"));
        std::fs::create_dir_all(&default).unwrap();
        let settings = json!({"env": {"CLAUDE_CONFIG_DIR": own}}).to_string();
        let mut child = spawn_with_settings(&settings, &root.join("env"));
        let pid = child.id();
        assert_eq!(own_dir(pid).as_deref(), Some(own.as_path()));
        register(&own, pid, "s1", "idle");
        let found = find(&default, std::process::id());
        // 跟着它：记录、状态都到它的目录里读，目录记下来
        let projects = own.join("projects").join("-w-repo");
        std::fs::create_dir_all(&projects).unwrap();
        line(&projects.join("s1.jsonl"), user("u1", None, "你好"));
        let mut follow = Follow::new(default.clone(), false);
        let (pushes, _) = follow.step(std::process::id());
        let bound = follow.bound.take();
        register(&own, pid, "s1", "busy");
        let (later, _) = follow.step(std::process::id());
        // 默认目录里登记了的先认
        register(&default, std::process::id(), "s0", "idle");
        let default_first = find(&default, std::process::id());
        // 没有 --settings 时（Linux）认启动时的环境变量
        let mut plain = spawn_with_settings("{}", &root.join("env"));
        let env_dir = own_dir(plain.id());
        let _ = (child.kill(), plain.kill());
        let _ = (child.wait(), plain.wait());
        let (dir, found_pid, registered) = found.unwrap();
        assert_eq!(
            (dir, found_pid, registered.session.as_str()),
            (own.clone(), pid, "s1")
        );
        assert_eq!(pushes[0].session.as_ref().unwrap().id, "s1");
        assert!(
            pushes
                .iter()
                .any(|p| p.session.as_ref().is_some_and(|s| s.found))
        );
        let entries: Vec<&ChatEntry> = pushes.iter().flat_map(|p| &p.entries).collect();
        assert!(
            matches!(&entries[..], [entry] if matches!(&entry.body, ChatBody::User { text, .. } if text == "你好"))
        );
        // 取图只读订阅正在读的那份记录，不按会话号另找
        let (session, path) = bound.unwrap();
        assert_eq!(session, "s1");
        assert!(path.starts_with(&own));
        let missing = image(None, 0, 0).unwrap_err().to_string();
        let no_image = image(Some(&path), 0, 0).unwrap_err().to_string();
        assert!(missing.contains("没有在读"), "{missing}");
        assert!(no_image.contains("没有这张图"), "{no_image}");
        assert_eq!(later[0].status.as_deref(), Some("busy"));
        assert!(!later[0].reset);
        assert_eq!(default_first.unwrap().0, default);
        #[cfg(target_os = "linux")]
        assert_eq!(env_dir, Some(root.join("env")));
        #[cfg(windows)]
        assert_eq!(env_dir, None);
    }

    /// 一行分几次写出来：半行不解析，写完整了才出；已经扫过的半行不重扫但结果一样。
    #[test]
    fn 半行写完整了才解析() {
        let (_temp, dir) = temp();
        let file = dir.join("s.jsonl");
        let text = user("u1", None, "你好，世界").to_string();
        let (head, rest) = text.split_at(text.len() / 2);
        let append = |bytes: &str| {
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&file)
                .unwrap();
            f.write_all(bytes.as_bytes()).unwrap();
        };
        let mut tail = Tail::new(file.clone());
        append(head);
        let Read::Entries(entries, _) = tail.read().unwrap() else {
            panic!()
        };
        assert!(entries.is_empty());
        append(&rest[..rest.len() / 2]);
        let Read::Entries(entries, _) = tail.read().unwrap() else {
            panic!()
        };
        assert!(entries.is_empty());
        append(&format!("{}\n", &rest[rest.len() / 2..]));
        let Read::Entries(entries, _) = tail.read().unwrap() else {
            panic!()
        };
        assert_eq!(entries.len(), 1);
        assert_eq!(tail.offset, text.len() as u64 + 1);
    }

    /// 超长的一行跳过：位置照样往前走，下一行正常读。
    #[test]
    fn 超长的一行跳过_位置不乱() {
        let (_temp, dir) = temp();
        let file = dir.join("s.jsonl");
        let mut tail = Tail::new(file.clone());
        // 不用真写 64 MB：直接进入跳过状态
        tail.skipping = true;
        let long = "x".repeat(1000);
        std::fs::write(&file, format!("{long}\n")).unwrap();
        let next = user("u2", None, "下一行").to_string();
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&file)
            .unwrap();
        writeln!(f, "{next}").unwrap();
        let Read::Entries(entries, _) = tail.read().unwrap() else {
            panic!()
        };
        assert_eq!(entries.len(), 1);
        assert!(!tail.skipping);
        assert_eq!(tail.offset, 1001 + next.len() as u64 + 1);
    }

    #[test]
    fn 读一份长记录_分几次_位置对得上() {
        let (_temp, dir) = temp();
        let file = dir.join("s.jsonl");
        let mut expect = Vec::new();
        let mut at = 0;
        for n in 0..3 {
            let value = user(&format!("u{n}"), None, &format!("第 {n} 条"));
            expect.push(at);
            at += value.to_string().len() as u64 + 1;
            line(&file, value);
        }
        let mut tail = Tail::new(file.clone());
        let Read::Entries(entries, more) = tail.read().unwrap() else {
            panic!()
        };
        assert!(!more);
        assert_eq!(entries.len(), 3);
        assert_eq!(tail.offset, at);
        // 截短了
        std::fs::write(&file, "").unwrap();
        assert!(matches!(tail.read().unwrap(), Read::Shrunk));
    }
}
