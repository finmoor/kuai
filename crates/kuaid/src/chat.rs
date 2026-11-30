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
}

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
    dir: PathBuf,
    current: Option<Current>,
    /// 上一次推的状态
    status: Option<String>,
    /// 上一次找 Claude Code 是什么时候
    scanned: Option<Instant>,
    /// 已经说过「没有会话」了
    told_none: bool,
}

struct Current {
    session: ChatSession,
    tail: Option<Tail>,
    /// 上一次找记录是什么时候
    looked: Option<Instant>,
    /// 已经说过「读完了」
    loaded: bool,
}

impl Follow {
    fn new(dir: PathBuf) -> Follow {
        Follow {
            dir,
            current: None,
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
            match read_registered(&self.dir, current.session.pid) {
                Some(registered) if registered.session == current.session.id => {
                    self.status_change(&registered.status, &mut pushes);
                }
                Some(registered) => {
                    let pid = current.session.pid;
                    self.begin(pid, registered, &mut pushes);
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
            match find(&self.dir, shell) {
                Some((pid, registered)) => self.begin(pid, registered, &mut pushes),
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
            if let Some(path) = transcript(&self.dir, &current.session.cwd, &current.session.id) {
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
    fn begin(&mut self, pid: u32, registered: Registered, pushes: &mut Vec<ChatPush>) {
        let session = ChatSession {
            id: registered.session.clone(),
            pid,
            cwd: registered.cwd.clone(),
            version: registered.version.clone(),
            found: false,
        };
        self.current = Some(Current {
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

/// 找这个终端里在跑的 Claude Code：登记了的进程里，是 `shell` 后代的；有几个时取进程号大的那个
/// （一般是后起的，在 Claude Code 里又开了一个的情况几乎没有）。
fn find(dir: &Path, shell: u32) -> Option<(u32, Registered)> {
    let entries = std::fs::read_dir(dir.join("sessions")).ok()?;
    let pids: Vec<u32> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            name.to_str()?.strip_suffix(".json")?.parse().ok()
        })
        .collect();
    if pids.is_empty() {
        return None;
    }
    let procs = crate::term::Procs::take();
    pids.into_iter()
        .filter(|pid| crate::term::descends(&procs, *pid, shell))
        .filter_map(|pid| Some((pid, read_registered(dir, pid)?)))
        .max_by_key(|(pid, _)| *pid)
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
/// 张图。返回类型和内容。
pub fn image(session: &str, at: u64, index: u32) -> Result<(String, Vec<u8>)> {
    let dir = claude_dir();
    let Some(path) = transcript(&dir, "", session) else {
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

    fn temp() -> (TempDir, PathBuf) {
        let temp = TempDir::new();
        std::fs::create_dir_all(&temp.0).unwrap();
        let dir = temp.0.clone();
        (temp, dir)
    }

    /// 终端 shell 就是登记的进程本身（测试里没有真的进程树）。
    #[test]
    fn 跟着会话_状态_新写的行_换会话_退出() {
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
        let (_temp, dir) = temp();
        // 进程号 1 不是这个进程的后代
        register(&dir, 1, "s1", "idle");
        assert!(find(&dir, std::process::id()).is_none());
        register(&dir, std::process::id(), "s2", "idle");
        assert_eq!(find(&dir, std::process::id()).unwrap().1.session, "s2");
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
