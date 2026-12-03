//! 对话视图（协议 20，记录怎么精简见 `fr_core::chat`）：订阅一个终端里在跑的 Claude Code 的会话记录，
//! 取记录里的图。
//!
//! - 找会话：`~/.claude/sessions/<进程号>.json` 是 Claude Code 登记的运行中的会话，进程号是终端 shell
//!   的后代（[`crate::term::descends`]）的就是这个终端里的。登记里的会话号变了（`/clear`、`/resume`）
//!   就换一份记录；登记文件没了（退出了）告诉客户端现在没有会话。状态（空闲、干活、等确认）也取自登记。
//! - 读记录（`~/.claude/projects/<目录>/<会话号>.jsonl`）：先从头读，之后每 [`POLL`] 看一次变长了
//!   没有，读新写完的整行。记录被截短了（不该有）就从头再来。
//! - 每个订阅一个线程；客户端取消、断开，或者终端结束了就停。
//!
//! Claude Code 的目录：环境变量 `CLAUDE_CONFIG_DIR`（Claude Code 自己认的），没有就是主目录下的 `.claude`。
//! 终端里的 Claude Code 另设了的（命令行 `--settings` 里写的，Linux 上还有它启动时的环境变量）到它的
//! 目录里找；找到过的目录记下来，取图时也找。

use std::fs::File;
use std::io::{BufRead as _, BufReader, Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use fr_core::chat::{ChatEntry, ChatPush, ChatSession, Reader, Registered};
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
    /// 在默认目录以外找到过会话的 Claude Code 目录（取图时找记录）
    dirs: Mutex<Vec<PathBuf>>,
}

/// 最多记几个别的目录
const DIRS_MAX: usize = 16;

struct Watcher {
    conn: u64,
    id: u64,
    stop: Arc<AtomicBool>,
}

impl Chats {
    /// `chat_watch {term}`：起一个线程跟着这个终端里的 Claude Code，推到 `out`，挂在请求 `id` 上。
    pub fn watch(&self, shared: &Arc<Shared>, conn: u64, id: u64, term: String, out: &Outbox) {
        let stop = Arc::new(AtomicBool::new(false));
        self.watchers.lock().unwrap().push(Watcher {
            conn,
            id,
            stop: stop.clone(),
        });
        let (shared, out) = (shared.clone(), out.clone());
        std::thread::spawn(move || {
            follow(&shared, &term, &out, id, &stop);
            shared.chats.forget(conn, id);
        });
    }

    /// 停掉一条连接上的订阅（`id` 为空时是这条连接上所有的）。
    pub fn unwatch(&self, conn: u64, id: Option<u64>) {
        for watcher in self.watchers.lock().unwrap().iter() {
            if watcher.conn == conn && id.is_none_or(|id| id == watcher.id) {
                watcher.stop.store(true, Ordering::Release);
            }
        }
    }

    /// 在默认目录以外找到过会话的目录。
    pub fn dirs(&self) -> Vec<PathBuf> {
        self.dirs.lock().unwrap().clone()
    }

    fn remember(&self, dir: PathBuf) {
        let mut dirs = self.dirs.lock().unwrap();
        if !dirs.contains(&dir) {
            if dirs.len() >= DIRS_MAX {
                dirs.remove(0);
            }
            dirs.push(dir);
        }
    }

    fn forget(&self, conn: u64, id: u64) {
        self.watchers
            .lock()
            .unwrap()
            .retain(|watcher| !(watcher.conn == conn && watcher.id == id));
    }
}

/// Claude Code 的目录。
fn claude_dir() -> PathBuf {
    match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(fr_core::dir::home()).join(".claude"),
    }
}

/// 订阅的线程：直到停下、连接断了、终端结束。
fn follow(shared: &Shared, term: &str, out: &Outbox, id: u64, stop: &AtomicBool) {
    let mut follow = Follow::new(claude_dir());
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
        if let Some(dir) = follow.other_dir.take() {
            shared.chats.remember(dir);
        }
        for push in &pushes {
            send(out, id, push);
        }
        // 从头读一份长的记录时不歇
        if !more {
            std::thread::sleep(POLL);
        }
    }
}

fn send(out: &Outbox, id: u64, push: &ChatPush) {
    let response = Response {
        id,
        chunk: true,
        result: Some(json!(push)),
        ..Default::default()
    };
    out.send(&response, &[]);
}

/// 跟着一个终端里的 Claude Code 走到哪了。
struct Follow {
    /// 默认的 Claude Code 目录（[`claude_dir`]）
    default: PathBuf,
    current: Option<Current>,
    /// 刚在默认目录以外找到了会话：那个目录（交给 [`Chats::remember`]）
    other_dir: Option<PathBuf>,
    /// 上一次推的状态
    status: Option<String>,
    /// 上一次找 Claude Code 是什么时候
    scanned: Option<Instant>,
    /// 已经说过「没有会话」了
    told_none: bool,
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
}

impl Follow {
    fn new(default: PathBuf) -> Follow {
        Follow {
            default,
            current: None,
            other_dir: None,
            status: None,
            scanned: None,
            told_none: false,
        }
    }

    /// 看一次：返回要推的，和是不是还有没读完的记录（有就别歇）。
    fn step(&mut self, shell: u32) -> (Vec<ChatPush>, bool) {
        let mut pushes = Vec::new();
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
                current.tail = Some(Tail::new(path));
                current.session.found = true;
                pushes.push(ChatPush {
                    session: Some(current.session.clone()),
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
        if dir != self.default {
            self.other_dir = Some(dir.clone());
        }
        self.current = Some(Current {
            dir,
            session: session.clone(),
            tail: None,
            looked: None,
            loaded: false,
        });
        self.status = Some(registered.status.clone());
        self.told_none = false;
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
fn find(default: &Path, shell: u32) -> Option<(PathBuf, u32, Registered)> {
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
/// 它启动时的环境变量。都没有是 None。
fn own_dir(pid: u32) -> Option<PathBuf> {
    const NAME: &str = "CLAUDE_CONFIG_DIR";
    fr_core::task::settings_env(&crate::term::process_args(pid))
        .into_iter()
        .rev()
        .find(|(name, _)| name == NAME)
        .map(|(_, value)| value)
        .or_else(|| crate::term::process_env(pid, NAME))
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// 会话号是 `session` 的记录在哪：先看工作目录对应的那个目录，没有再到各个目录下找。
fn transcript(dir: &Path, cwd: &str, session: &str) -> Option<PathBuf> {
    if !fr_core::chat::valid_session(session) {
        return None;
    }
    let projects = dir.join("projects");
    let name = format!("{session}.jsonl");
    let guess = projects.join(fr_core::chat::project_dir(cwd)).join(&name);
    if guess.is_file() {
        return Some(guess);
    }
    std::fs::read_dir(&projects)
        .ok()?
        .flatten()
        .map(|entry| entry.path().join(&name))
        .find(|path| path.is_file())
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
    reader: Reader,
}

impl Tail {
    fn new(path: PathBuf) -> Tail {
        Tail {
            path,
            offset: 0,
            partial: Vec::new(),
            reader: Reader::default(),
        }
    }

    fn read(&mut self) -> Result<Read> {
        let len = std::fs::metadata(&self.path)?.len();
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
        self.partial.extend_from_slice(&chunk);
        let mut entries = Vec::new();
        let mut start = 0;
        while let Some(end) = self.partial[start..].iter().position(|byte| *byte == b'\n') {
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
        Ok(Read::Entries(entries, more))
    }
}

/// `chat_image {session, at, index}`：会话 `session` 的记录里，从第 `at` 字节开始的那一行的第 `index`
/// 张图，记录先在默认目录里找，再到 `others`（[`Chats::dirs`]）里找。返回类型和内容。
pub fn image(session: &str, at: u64, index: u32, others: &[PathBuf]) -> Result<(String, Vec<u8>)> {
    let found = std::iter::once(claude_dir())
        .chain(others.iter().cloned())
        .find_map(|dir| transcript(&dir, "", session));
    let Some(path) = found else {
        bail!("找不到会话 {session} 的记录");
    };
    let mut file = File::open(&path).with_context(|| format!("无法打开 {}", path.display()))?;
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
        let mut follow = Follow::new(dir.clone());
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
        let mut follow = Follow::new(default.clone());
        let (pushes, _) = follow.step(std::process::id());
        let other_dir = follow.other_dir.take();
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
        assert_eq!(other_dir.as_ref(), Some(&own));
        // 取图时也到记下的目录里找记录
        let missing = image("s1", 0, 0, &[]).unwrap_err().to_string();
        let no_image = image("s1", 0, 0, std::slice::from_ref(&own))
            .unwrap_err()
            .to_string();
        assert!(missing.contains("找不到会话"), "{missing}");
        assert!(no_image.contains("没有这张图"), "{no_image}");
        assert_eq!(later[0].status.as_deref(), Some("busy"));
        assert!(!later[0].reset);
        assert_eq!(default_first.unwrap().0, default);
        #[cfg(target_os = "linux")]
        assert_eq!(env_dir, Some(root.join("env")));
        #[cfg(windows)]
        assert_eq!(env_dir, None);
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
