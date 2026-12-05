//! SSH 页的「文件」（协议 27）：这台电脑的 kuaid 起 `ssh -s … sftp` 连 `Store` 里的主机，自己说 SFTP
//! 第 3 版（OpenSSH 的 sftp-server 说的就是这一版）。登录见 [`super::subsystem`]：
//! 存着的密码自动回答，别的问发起的客户端。
//!
//! 一个客户端用到的连接留着复用（[`Pool`]），闲置一阵就断开，客户端断开时都结束。传文件（[`copy`]）
//! 两头各用一条连接，在途的读、写请求有多个（一问一答太慢）。[`Place::host`] 为空的一头是这台电脑
//! 自己的文件（[`local`]）。

use std::collections::{BTreeMap, HashMap};
use std::io::{BufReader, Read as _, Write as _};
use std::path::PathBuf;
use std::process::{ChildStdin, ChildStdout, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use fr_core::exec::{Killer, Tree};
use fr_core::i18n::tr;
use fr_core::protocol::{Place, SftpCopy, SftpEntry, SftpListing, SftpProgress};
use fr_core::store::Store;
use fr_core::{ssh, tf};

/// 一块读写这么多字节：各家服务器都认
const BLOCK: usize = 32 * 1024;
/// 在途的读、写请求最多这么多个
const WINDOW: usize = 32;
/// 一个包最大这么多字节（防着坏数据要一大块内存）
const PACKET_MAX: usize = 4 << 20;
/// 连接闲置这么久断开
const IDLE: Duration = Duration::from_secs(180);
/// 一台主机最多留这么多条闲着的连接
const SPARE: usize = 2;
/// 取消后这么久还没停下（卡在网络上）就结束 ssh
const CANCEL_GRACE: Duration = Duration::from_secs(3);
/// [`read`] 一次交出这么多字节（太大的话同一条连接上的终端输出要等它发完）
const CHUNK: usize = 256 * 1024;

mod kind {
    pub const INIT: u8 = 1;
    pub const VERSION: u8 = 2;
    pub const OPEN: u8 = 3;
    pub const CLOSE: u8 = 4;
    pub const READ: u8 = 5;
    pub const WRITE: u8 = 6;
    pub const LSTAT: u8 = 7;
    pub const SETSTAT: u8 = 9;
    pub const OPENDIR: u8 = 11;
    pub const READDIR: u8 = 12;
    pub const REMOVE: u8 = 13;
    pub const MKDIR: u8 = 14;
    pub const RMDIR: u8 = 15;
    pub const REALPATH: u8 = 16;
    pub const STAT: u8 = 17;
    pub const RENAME: u8 = 18;
    pub const STATUS: u8 = 101;
    pub const HANDLE: u8 = 102;
    pub const DATA: u8 = 103;
    pub const NAME: u8 = 104;
    pub const ATTRS: u8 = 105;
    pub const EXTENDED: u8 = 200;
}

const STATUS_OK: u32 = 0;
const STATUS_EOF: u32 = 1;
const STATUS_NO_FILE: u32 = 2;
const STATUS_DENIED: u32 = 3;
const STATUS_UNSUPPORTED: u32 = 8;

const OPEN_READ: u32 = 0x01;
const OPEN_WRITE: u32 = 0x02;
const OPEN_CREATE: u32 = 0x08;
const OPEN_TRUNCATE: u32 = 0x10;

const ATTR_SIZE: u32 = 0x1;
const ATTR_OWNER: u32 = 0x2;
const ATTR_MODE: u32 = 0x4;
const ATTR_TIME: u32 = 0x8;
const ATTR_EXTENDED: u32 = 0x8000_0000;

const MODE_KIND: u32 = 0o170000;
const MODE_DIR: u32 = 0o040000;
const MODE_LINK: u32 = 0o120000;

const POSIX_RENAME: &str = "posix-rename@openssh.com";

/// 文件的属性里用得上的几样。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Attrs {
    size: Option<u64>,
    mode: Option<u32>,
    mtime: Option<u32>,
}

impl Attrs {
    fn is_dir(&self) -> bool {
        self.mode.is_some_and(|mode| mode & MODE_KIND == MODE_DIR)
    }

    fn is_link(&self) -> bool {
        self.mode.is_some_and(|mode| mode & MODE_KIND == MODE_LINK)
    }

    fn entry(&self, name: String) -> SftpEntry {
        SftpEntry {
            name,
            dir: self.is_dir(),
            link: self.is_link(),
            size: match self.is_dir() {
                true => 0,
                false => self.size.unwrap_or(0),
            },
            mtime: u64::from(self.mtime.unwrap_or(0)),
            mode: self.mode.unwrap_or(0) & 0o7777,
        }
    }
}

/// 拼一个包的内容。
#[derive(Default)]
struct Out(Vec<u8>);

impl Out {
    fn u32(mut self, value: u32) -> Self {
        self.0.extend(value.to_be_bytes());
        self
    }

    fn u64(mut self, value: u64) -> Self {
        self.0.extend(value.to_be_bytes());
        self
    }

    fn bytes(mut self, value: &[u8]) -> Self {
        self = self.u32(value.len() as u32);
        self.0.extend(value);
        self
    }

    fn text(self, value: &str) -> Self {
        self.bytes(value.as_bytes())
    }

    fn attrs(self, attrs: &Attrs) -> Self {
        let flags = attrs.mode.map_or(0, |_| ATTR_MODE) | attrs.mtime.map_or(0, |_| ATTR_TIME);
        let mut out = self.u32(flags);
        if let Some(mode) = attrs.mode {
            out = out.u32(mode);
        }
        if let Some(mtime) = attrs.mtime {
            out = out.u32(mtime).u32(mtime);
        }
        out
    }
}

/// 拆一个包的内容。
struct In<'a>(&'a [u8]);

impl<'a> In<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        if self.0.len() < len {
            bail!(tr("主机返回的数据格式错误"));
        }
        let (head, rest) = self.0.split_at(len);
        self.0 = rest;
        Ok(head)
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into()?))
    }

    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_be_bytes(self.take(8)?.try_into()?))
    }

    fn bytes(&mut self) -> Result<&'a [u8]> {
        let len = self.u32()? as usize;
        self.take(len)
    }

    fn text(&mut self) -> Result<String> {
        Ok(String::from_utf8_lossy(self.bytes()?).into_owned())
    }

    fn attrs(&mut self) -> Result<Attrs> {
        let flags = self.u32()?;
        let mut attrs = Attrs::default();
        if flags & ATTR_SIZE != 0 {
            attrs.size = Some(self.u64()?);
        }
        if flags & ATTR_OWNER != 0 {
            self.take(8)?;
        }
        if flags & ATTR_MODE != 0 {
            attrs.mode = Some(self.u32()?);
        }
        if flags & ATTR_TIME != 0 {
            self.u32()?;
            attrs.mtime = Some(self.u32()?);
        }
        if flags & ATTR_EXTENDED != 0 {
            for _ in 0..self.u32()? {
                self.bytes()?;
                self.bytes()?;
            }
        }
        Ok(attrs)
    }
}

/// 主机回的不是成功：换成给人看的话。
fn refused(code: u32, message: &str) -> anyhow::Error {
    match code {
        STATUS_NO_FILE => anyhow!(tr("文件或目录不存在")),
        STATUS_DENIED => anyhow!(tr("权限不足")),
        STATUS_UNSUPPORTED => anyhow!(tr("主机不支持此操作")),
        _ if message.trim().is_empty() || message == "Failure" => anyhow!(tr("操作失败")),
        _ => anyhow!(message.trim().to_string()),
    }
}

/// 一个回答是 STATUS 的话：它的码和附的话。
fn status(reply: &(u8, Vec<u8>)) -> Result<Option<(u32, String)>> {
    if reply.0 != kind::STATUS {
        return Ok(None);
    }
    let mut body = In(&reply.1);
    let code = body.u32()?;
    Ok(Some((code, body.text().unwrap_or_default())))
}

/// 只回成功、失败的请求。
fn done(reply: (u8, Vec<u8>)) -> Result<()> {
    match status(&reply)? {
        Some((STATUS_OK, _)) => Ok(()),
        Some((code, message)) => Err(refused(code, &message)),
        None => bail!(tr("主机返回的数据格式错误")),
    }
}

/// 回的应当是 `want` 这一种，不然是出错了。
fn expect(reply: (u8, Vec<u8>), want: u8) -> Result<Vec<u8>> {
    if reply.0 == want {
        return Ok(reply.1);
    }
    match status(&reply)? {
        Some((code, message)) => Err(refused(code, &message)),
        None => bail!(tr("主机返回的数据格式错误")),
    }
}

/// 连接要的东西。
pub struct Dial {
    pub store: Store,
    /// 存着的密码、口令（按主机 id）：这台电脑存的，加上客户端带来的
    pub secrets: BTreeMap<String, String>,
    /// 发起的客户端：存着的答不了时问它
    pub conn: u64,
    pub env: Vec<(String, String)>,
    /// kuaid 自己（转接跳板机用）
    pub helper: PathBuf,
    /// 放 ssh 日志的目录
    pub run: PathBuf,
}

/// 到一台主机的一条 SFTP 连接。
pub struct Client {
    tree: Arc<Tree>,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next: u32,
    /// ssh 的标准错误：连不上时从里面取原因
    log: PathBuf,
    tags: Vec<String>,
    posix_rename: bool,
    /// 先到的、别的请求的回答
    early: HashMap<u32, (u8, Vec<u8>)>,
    /// 读写出过错：不再留着复用
    broken: bool,
}

impl Drop for Client {
    fn drop(&mut self) {
        // 结束后要回收：只发信号的话，Unix 上每断一条连接留一个僵尸
        self.tree.killer().end();
        let _ = std::fs::remove_file(&self.log);
        for tag in &self.tags {
            super::answers::forget(tag);
        }
    }
}

impl Client {
    /// 连 `host`。`spawned`：ssh 起来了（还没登录上），拿去登记，取消时结束它。
    fn connect(dial: &Dial, host: &str, spawned: &mut dyn FnMut(Killer)) -> Result<Client> {
        let (mut cmd, tags) = super::subsystem(dial, host, "sftp")?;
        let forget = |tags: &[String]| tags.iter().for_each(|tag| super::answers::forget(tag));
        let log = match super::log_path(&dial.run) {
            Ok(log) => log,
            Err(err) => {
                forget(&tags);
                return Err(err);
            }
        };
        let started = super::open_log(&log, false)
            .with_context(|| format!("无法写入 {}", log.display()))
            .and_then(|file| {
                cmd.stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::from(file));
                ssh::no_window(&mut cmd);
                Tree::spawn(&mut cmd).map_err(|err| match err.kind() {
                    std::io::ErrorKind::NotFound => anyhow!(ssh::missing()),
                    _ => anyhow!(err).context(tr("无法启动 ssh")),
                })
            });
        let (tree, pipes) = match started {
            Ok(started) => started,
            Err(err) => {
                forget(&tags);
                let _ = std::fs::remove_file(&log);
                return Err(err);
            }
        };
        spawned(tree.killer());
        let (Some(stdin), Some(stdout)) = (pipes.stdin, pipes.stdout) else {
            tree.killer().end();
            forget(&tags);
            let _ = std::fs::remove_file(&log);
            bail!(tr("无法启动 ssh"));
        };
        let mut client = Client {
            tree,
            stdin,
            stdout: BufReader::with_capacity(1 << 16, stdout),
            next: 1,
            log,
            tags,
            posix_rename: false,
            early: HashMap::new(),
            broken: false,
        };
        // 握手：等到这里才算登录上了（中间可能在问密码、确认主机密钥）
        let hello = [&5u32.to_be_bytes()[..], &[kind::INIT], &3u32.to_be_bytes()].concat();
        let (kind, version) = match client.write(&hello).and_then(|()| client.read()) {
            Ok(reply) => reply,
            Err(err) => {
                super::answers::reject(&client.tags);
                return Err(err);
            }
        };
        super::answers::confirm(&client.tags);
        if kind != kind::VERSION {
            client.broken = true;
            bail!(tr("主机返回的数据格式错误"));
        }
        let mut body = In(&version);
        body.u32()?;
        while let (Ok(name), Ok(_)) = (body.text(), body.bytes()) {
            client.posix_rename |= name == POSIX_RENAME;
        }
        Ok(client)
    }

    /// 读写断了：ssh 最后报的错，没有就说断开了。
    fn lost(&mut self) -> anyhow::Error {
        self.broken = true;
        let log = std::fs::read(&self.log)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_default();
        match ssh::failure(&log) {
            Some(reason) => anyhow!(reason),
            None => anyhow!(tr("连接已断开")),
        }
    }

    fn write(&mut self, packet: &[u8]) -> Result<()> {
        let written = self
            .stdin
            .write_all(packet)
            .and_then(|()| self.stdin.flush());
        written.map_err(|_| self.lost())
    }

    /// 读一个包：种类和后面的内容（握手以外的，内容开头是请求的编号）。
    fn read(&mut self) -> Result<(u8, Vec<u8>)> {
        let mut head = [0u8; 5];
        if self.stdout.read_exact(&mut head).is_err() {
            return Err(self.lost());
        }
        let len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        if !(1..=PACKET_MAX).contains(&len) {
            self.broken = true;
            bail!(tr("主机返回的数据格式错误"));
        }
        let mut body = vec![0u8; len - 1];
        if self.stdout.read_exact(&mut body).is_err() {
            return Err(self.lost());
        }
        Ok((head[4], body))
    }

    /// 发一个请求，不等回答。
    fn send(&mut self, kind: u8, body: Out) -> Result<u32> {
        let id = self.next;
        self.next = self.next.wrapping_add(1);
        let mut packet = Vec::with_capacity(body.0.len() + 9);
        packet.extend((body.0.len() as u32 + 5).to_be_bytes());
        packet.push(kind);
        packet.extend(id.to_be_bytes());
        packet.extend(body.0);
        self.write(&packet)?;
        Ok(id)
    }

    /// 读下一个回答：是哪个请求的、种类、内容。
    fn recv(&mut self) -> Result<(u32, (u8, Vec<u8>))> {
        let (kind, mut body) = self.read()?;
        if body.len() < 4 {
            self.broken = true;
            bail!(tr("主机返回的数据格式错误"));
        }
        let rest = body.split_off(4);
        let id = u32::from_be_bytes([body[0], body[1], body[2], body[3]]);
        Ok((id, (kind, rest)))
    }

    /// 等 `id` 这个请求的回答。
    fn wait(&mut self, id: u32) -> Result<(u8, Vec<u8>)> {
        if let Some(reply) = self.early.remove(&id) {
            return Ok(reply);
        }
        loop {
            let (got, reply) = self.recv()?;
            if got == id {
                return Ok(reply);
            }
            self.early.insert(got, reply);
        }
    }

    fn call(&mut self, kind: u8, body: Out) -> Result<(u8, Vec<u8>)> {
        let id = self.send(kind, body)?;
        self.wait(id)
    }

    /// 规范化的绝对路径。空的、`~` 是主目录（SFTP 的当前目录）。
    fn realpath(&mut self, path: &str) -> Result<String> {
        let path = match path.trim() {
            "" | "~" => ".",
            path => path.strip_prefix("~/").unwrap_or(path),
        };
        let reply = self.call(kind::REALPATH, Out::default().text(path))?;
        let body = expect(reply, kind::NAME)?;
        let mut body = In(&body);
        body.u32()?;
        body.text()
    }

    /// 属性；不存在是 None。`follow`：符号链接看它指向的。
    fn stat(&mut self, path: &str, follow: bool) -> Result<Option<Attrs>> {
        let kind = match follow {
            true => kind::STAT,
            false => kind::LSTAT,
        };
        let reply = self.call(kind, Out::default().text(path))?;
        if let Some((STATUS_NO_FILE, _)) = status(&reply)? {
            return Ok(None);
        }
        let body = expect(reply, kind::ATTRS)?;
        Ok(Some(In(&body).attrs()?))
    }

    fn list(&mut self, path: &str) -> Result<Vec<SftpEntry>> {
        let reply = self.call(kind::OPENDIR, Out::default().text(path))?;
        let handle = In(&expect(reply, kind::HANDLE)?).bytes()?.to_vec();
        let mut entries = Vec::new();
        let listed = (|| loop {
            let reply = self.call(kind::READDIR, Out::default().bytes(&handle))?;
            if let Some((STATUS_EOF, _)) = status(&reply)? {
                return Ok(());
            }
            let body = expect(reply, kind::NAME)?;
            let mut body = In(&body);
            for _ in 0..body.u32()? {
                let name = body.text()?;
                body.bytes()?;
                let attrs = body.attrs()?;
                if name != "." && name != ".." {
                    entries.push(attrs.entry(name));
                }
            }
        })();
        let closed = self.call(kind::CLOSE, Out::default().bytes(&handle));
        listed.and(closed.map(drop))?;
        // 符号链接指向的是不是目录：一起问，再一起收
        let mut asked = Vec::new();
        for (index, entry) in entries.iter().enumerate().filter(|(_, entry)| entry.link) {
            let target = join(path, &entry.name);
            asked.push((index, self.send(kind::STAT, Out::default().text(&target))?));
        }
        for (index, id) in asked {
            let reply = self.wait(id)?;
            if reply.0 == kind::ATTRS {
                entries[index].dir = In(&reply.1).attrs()?.is_dir();
            }
        }
        Ok(entries)
    }

    fn mkdir(&mut self, path: &str) -> Result<()> {
        let body = Out::default().text(path).attrs(&Attrs::default());
        let made = done(self.call(kind::MKDIR, body)?);
        // 已经有了的，主机只回一句「失败」
        if made.is_err() && !self.broken && self.stat(path, false)?.is_some() {
            bail!(tr("目标已存在"));
        }
        made
    }

    fn remove_file(&mut self, path: &str) -> Result<()> {
        done(self.call(kind::REMOVE, Out::default().text(path))?)
    }

    /// 删掉文件，或者目录连同里面的全部内容。符号链接只删它自己。
    fn remove(&mut self, path: &str) -> Result<()> {
        let attrs = self.stat(path, false)?.context(tr("文件或目录不存在"))?;
        if !attrs.is_dir() {
            return self.remove_file(path);
        }
        for entry in self.list(path)? {
            let child = join(path, &entry.name);
            match entry.dir && !entry.link {
                true => self.remove(&child)?,
                false => self.remove_file(&child)?,
            }
        }
        done(self.call(kind::RMDIR, Out::default().text(path))?)
    }

    /// 改名、移动。`replace`：目标已有文件时换掉它。
    fn rename(&mut self, from: &str, to: &str, replace: bool) -> Result<()> {
        if !replace && self.stat(to, false)?.is_some() {
            bail!(tr("目标已存在"));
        }
        if self.posix_rename {
            let body = Out::default().text(POSIX_RENAME).text(from).text(to);
            return done(self.call(kind::EXTENDED, body)?);
        }
        if replace && self.stat(to, false)?.is_some() {
            self.remove_file(to)?;
        }
        done(self.call(kind::RENAME, Out::default().text(from).text(to))?)
    }

    fn set(&mut self, path: &str, attrs: &Attrs) -> Result<()> {
        done(self.call(kind::SETSTAT, Out::default().text(path).attrs(attrs))?)
    }

    fn open(&mut self, path: &str, flags: u32) -> Result<Vec<u8>> {
        let body = Out::default()
            .text(path)
            .u32(flags)
            .attrs(&Attrs::default());
        let reply = self.call(kind::OPEN, body)?;
        Ok(In(&expect(reply, kind::HANDLE)?).bytes()?.to_vec())
    }
}

/// 新文件没传完时在目标目录里叫这个（见 [`End::write_open`]）。
fn part_path(path: &str) -> String {
    format!("{path}.kuaipart")
}

/// 路径后面接一段名字（两头都用 `/`）。
pub fn join(dir: &str, name: &str) -> String {
    match dir.ends_with('/') {
        true => format!("{dir}{name}"),
        false => format!("{dir}/{name}"),
    }
}

/// 主机上的路径的上一级；根目录没有。
fn parent(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches('/');
    let at = trimmed.rfind('/')?;
    match at {
        0 if trimmed.len() > 1 => Some("/".to_string()),
        0 => None,
        _ => Some(trimmed[..at].to_string()),
    }
}

/// 目录在前，再按名字（不分大小写）。
fn sort(entries: &mut [SftpEntry]) {
    entries.sort_by_cached_key(|entry| (!entry.dir, entry.name.to_lowercase(), entry.name.clone()));
}

/// 这台电脑自己的文件。路径的写法同 [`crate::dirs`]：Windows 上用正斜杠，盘符之上有一层虚拟的 `/`。
pub mod local {
    use std::path::Path;
    use std::time::UNIX_EPOCH;

    use super::*;

    /// 客户端给的路径换成系统认的。Windows 上手输的反斜杠换成正斜杠：给客户端的路径一律正斜杠，
    /// 它按 `/` 拆上一级和名字。
    pub fn real(path: &str) -> String {
        let home = crate::dirs::home();
        match path.trim() {
            "" | "~" => home,
            path => match path.strip_prefix("~/") {
                Some(rest) => join(&home, rest),
                None => crate::dirs::shown(&crate::dirs::real(path)),
            },
        }
    }

    fn entry(name: String, path: &Path) -> Option<SftpEntry> {
        let own = std::fs::symlink_metadata(path).ok()?;
        let link = own.file_type().is_symlink();
        // 指向的东西没了的符号链接也列出来
        let meta = match link {
            true => std::fs::metadata(path).unwrap_or(own),
            false => own,
        };
        let mtime = (meta.modified().ok())
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_secs());
        #[cfg(unix)]
        let mode = std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o7777;
        #[cfg(not(unix))]
        let mode = 0;
        Some(SftpEntry {
            name,
            dir: meta.is_dir(),
            link,
            size: if meta.is_dir() { 0 } else { meta.len() },
            mtime,
            mode,
        })
    }

    pub fn stat(path: &str) -> Option<SftpEntry> {
        let real = real(path);
        let name = real.trim_end_matches('/').rsplit('/').next()?.to_string();
        entry(name, Path::new(&real))
    }

    pub fn list(path: &str) -> Result<SftpListing> {
        #[cfg(windows)]
        if path.trim() == "/" {
            let drives = crate::dirs::list_dir("/", true)?;
            let entries = (drives.entries.into_iter())
                .map(|drive| SftpEntry {
                    name: drive.name,
                    dir: true,
                    ..SftpEntry::default()
                })
                .collect();
            return Ok(SftpListing {
                path: "/".into(),
                parent: None,
                entries,
            });
        }
        let real = real(path);
        let shown = match real.len() > 1 && !real.ends_with(":/") {
            true => real.trim_end_matches('/').to_string(),
            false => real.clone(),
        };
        let read = std::fs::read_dir(&real).with_context(|| tf!("无法读取 {dir}", dir = shown))?;
        let mut entries: Vec<SftpEntry> = read
            .filter_map(|item| {
                let item = item.ok()?;
                entry(
                    item.file_name().to_string_lossy().into_owned(),
                    &item.path(),
                )
            })
            .collect();
        sort(&mut entries);
        // Windows 上盘的根目录再往上是列着各个盘的那一层
        let up =
            parent(&shown).or_else(|| (cfg!(windows) && shown != "/").then(|| "/".to_string()));
        Ok(SftpListing {
            parent: up,
            path: shown,
            entries,
        })
    }

    pub fn mkdir(path: &str) -> Result<()> {
        let real = real(path);
        std::fs::create_dir(&real).with_context(|| tf!("无法创建 {path}", path = real))
    }

    pub fn remove(path: &str) -> Result<()> {
        let real = real(path);
        let meta = std::fs::symlink_metadata(&real).context(tr("文件或目录不存在"))?;
        let removed = match meta.is_dir() {
            true => std::fs::remove_dir_all(&real),
            false => std::fs::remove_file(&real),
        };
        removed.with_context(|| tf!("无法删除 {path}", path = real))
    }

    pub fn rename(from: &str, to: &str, replace: bool) -> Result<()> {
        let (from, to) = (real(from), real(to));
        if !replace && std::fs::symlink_metadata(&to).is_ok() {
            bail!(tr("目标已存在"));
        }
        std::fs::rename(&from, &to).with_context(|| tf!("无法重命名 {path}", path = from))
    }

    pub fn chmod(path: &str, mode: u32) -> Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let real = real(path);
            std::fs::set_permissions(&real, std::fs::Permissions::from_mode(mode & 0o7777))
                .with_context(|| tf!("无法修改 {path} 的权限", path = real))
        }
        #[cfg(not(unix))]
        {
            let _ = (path, mode);
            bail!(tr("主机不支持此操作"))
        }
    }

    /// 传完后照来源设修改时间和权限，设不了不算错。
    pub fn finish(path: &str, mtime: u64, mode: u32) {
        let real = real(path);
        if mtime > 0
            && let Ok(file) = std::fs::OpenOptions::new().write(true).open(&real)
        {
            let _ = file.set_modified(UNIX_EPOCH + Duration::from_secs(mtime));
        }
        #[cfg(unix)]
        if mode != 0 {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = std::fs::set_permissions(&real, std::fs::Permissions::from_mode(mode & 0o777));
        }
        #[cfg(not(unix))]
        let _ = mode;
    }
}

/// 正在做的一次传输：取消用。
#[derive(Default)]
pub struct Job {
    cancelled: AtomicBool,
    finished: AtomicBool,
    killers: Mutex<Vec<Killer>>,
}

impl Job {
    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    fn check(&self) -> Result<()> {
        match self.cancelled() {
            true => bail!(tr("已取消")),
            false => Ok(()),
        }
    }

    fn kill(&self) {
        for killer in self.killers.lock().unwrap().drain(..) {
            killer.kill();
        }
    }

    /// 取消：先等它自己停（停得下来的话传了一半的文件会删掉），卡住了再结束 ssh。
    fn cancel(self: &Arc<Self>) {
        if self.cancelled.swap(true, Ordering::Relaxed) {
            return;
        }
        let job = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(CANCEL_GRACE);
            if !job.finished.load(Ordering::Relaxed) {
                job.kill();
            }
        });
    }
}

/// 一个客户端的 SFTP 连接：闲着的留着复用。
#[derive(Default)]
pub struct Pool {
    /// 客户端随请求带来的密码、口令（本机的 Kuai 从系统的凭据管理器取的），之后的请求接着用
    secrets: Mutex<BTreeMap<String, String>>,
    idle: Mutex<HashMap<String, Vec<(Client, Instant)>>>,
    jobs: Mutex<HashMap<u64, Arc<Job>>>,
    /// [`open`] 打开着的文件
    opened: Mutex<HashMap<u64, Arc<Opened>>>,
    handles: AtomicU64,
    reaping: AtomicBool,
    closed: AtomicBool,
}

impl Pool {
    /// 记下客户端带来的密码，返回到现在为止带来过的全部。
    pub fn remember(&self, secrets: BTreeMap<String, String>) -> BTreeMap<String, String> {
        let mut kept = self.secrets.lock().unwrap();
        kept.extend(secrets);
        kept.clone()
    }

    /// 登记编号是 `id` 的请求（取消时找得到它）。
    pub fn begin(&self, id: u64) -> Arc<Job> {
        let job = Arc::new(Job::default());
        self.jobs.lock().unwrap().insert(id, job.clone());
        job
    }

    pub fn end(&self, id: u64) {
        if let Some(job) = self.jobs.lock().unwrap().remove(&id) {
            job.finished.store(true, Ordering::Relaxed);
        }
    }

    /// 客户端取消了编号是 `id` 的请求。
    pub fn cancel(&self, id: u64) {
        if let Some(job) = self.jobs.lock().unwrap().get(&id) {
            job.cancel();
        }
    }

    /// 客户端断开了：正在传的都停下，闲着的连接都结束。
    pub fn close(self: &Arc<Self>) {
        self.closed.store(true, Ordering::Relaxed);
        for job in self.jobs.lock().unwrap().values() {
            job.cancelled.store(true, Ordering::Relaxed);
            job.kill();
        }
        self.abandon();
        self.idle.lock().unwrap().clear();
        self.secrets.lock().unwrap().clear();
    }

    fn file(&self, handle: u64) -> Result<Arc<Opened>> {
        let file = self.opened.lock().unwrap().get(&handle).cloned();
        file.context(tr("操作失败"))
    }

    /// 打开着没关的都当没传完：写了一半的删掉（要用那条连接，放到后台做）。
    fn abandon(self: &Arc<Self>) {
        let files: Vec<Arc<Opened>> = (self.opened.lock().unwrap().drain())
            .map(|(_, file)| file)
            .collect();
        if files.is_empty() {
            return;
        }
        let pool = self.clone();
        std::thread::spawn(move || {
            for file in files {
                let _ = file.close(&pool, None);
            }
        });
    }

    fn prune(&self) {
        let mut idle = self.idle.lock().unwrap();
        for clients in idle.values_mut() {
            clients.retain(|(_, since)| since.elapsed() < IDLE);
        }
        idle.retain(|_, clients| !clients.is_empty());
    }

    /// 取一条到 `host` 的连接：有闲着的用闲着的（`true`），没有就连。
    fn take(&self, dial: &Dial, host: &str, job: &Job) -> Result<(Client, bool)> {
        self.prune();
        let spare = (self.idle.lock().unwrap().get_mut(host)).and_then(|clients| clients.pop());
        let (client, pooled) = match spare {
            Some((client, _)) => (client, true),
            None => {
                let mut spawned = |killer: Killer| job.killers.lock().unwrap().push(killer);
                (Client::connect(dial, host, &mut spawned)?, false)
            }
        };
        if pooled {
            job.killers.lock().unwrap().push(client.tree.killer());
        }
        Ok((client, pooled))
    }

    /// 用完放回去；出过错的、多出来的不留。
    fn give(self: &Arc<Self>, host: &str, client: Client) {
        if client.broken || self.closed.load(Ordering::Relaxed) {
            return;
        }
        {
            let mut idle = self.idle.lock().unwrap();
            let clients = idle.entry(host.to_string()).or_default();
            if clients.len() >= SPARE {
                return;
            }
            clients.push((client, Instant::now()));
        }
        // 闲置的到时候断开：有闲着的连接期间留一个线程看着
        if self.reaping.swap(true, Ordering::Relaxed) {
            return;
        }
        let pool = Arc::downgrade(self);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(20));
                let Some(pool) = pool.upgrade() else { return };
                pool.prune();
                let idle = pool.idle.lock().unwrap();
                if idle.is_empty() {
                    // 拿着锁改：这时候放回来的连接等得到下一个线程
                    pool.reaping.store(false, Ordering::Relaxed);
                    return;
                }
            }
        });
    }

    /// 在到 `host` 的连接上做一件事。闲着的那条已经断了（还没发出去就失败）就重连再做一次。
    fn with<T>(
        self: &Arc<Self>,
        dial: &Dial,
        host: &str,
        work: impl Fn(&mut Client) -> Result<T>,
    ) -> Result<T> {
        let job = Job::default();
        let (mut client, pooled) = self.take(dial, host, &job)?;
        let mut outcome = work(&mut client);
        if outcome.is_err() && client.broken && pooled {
            drop(client);
            client = self.take(dial, host, &job)?.0;
            outcome = work(&mut client);
        }
        self.give(host, client);
        outcome
    }
}

/// `sftp_list`：列出一个目录。
pub fn list(pool: &Arc<Pool>, dial: &Dial, place: &Place) -> Result<SftpListing> {
    let Some(host) = &place.host else {
        return local::list(&place.path);
    };
    pool.with(dial, host, |client| {
        let path = client.realpath(&place.path)?;
        let mut entries = client.list(&path)?;
        sort(&mut entries);
        Ok(SftpListing {
            parent: parent(&path),
            path,
            entries,
        })
    })
}

/// `sftp_stat`：一个文件或目录；不存在是 None。
pub fn stat(pool: &Arc<Pool>, dial: &Dial, place: &Place) -> Result<Option<SftpEntry>> {
    let Some(host) = &place.host else {
        return Ok(local::stat(&place.path));
    };
    pool.with(dial, host, |client| {
        let name = (place.path.trim_end_matches('/').rsplit('/').next()).unwrap_or_default();
        let Some(own) = client.stat(&place.path, false)? else {
            return Ok(None);
        };
        let mut entry = own.entry(name.to_string());
        if entry.link
            && let Some(target) = client.stat(&place.path, true)?
        {
            entry.dir = target.is_dir();
            entry.size = target.size.unwrap_or(0);
        }
        Ok(Some(entry))
    })
}

pub fn mkdir(pool: &Arc<Pool>, dial: &Dial, place: &Place) -> Result<()> {
    match &place.host {
        Some(host) => pool.with(dial, host, |client| client.mkdir(&place.path)),
        None => local::mkdir(&place.path),
    }
}

pub fn remove(pool: &Arc<Pool>, dial: &Dial, place: &Place) -> Result<()> {
    match &place.host {
        Some(host) => pool.with(dial, host, |client| client.remove(&place.path)),
        None => local::remove(&place.path),
    }
}

pub fn rename(pool: &Arc<Pool>, dial: &Dial, place: &Place, to: &str, replace: bool) -> Result<()> {
    match &place.host {
        Some(host) => pool.with(dial, host, |client| client.rename(&place.path, to, replace)),
        None => local::rename(&place.path, to, replace),
    }
}

pub fn chmod(pool: &Arc<Pool>, dial: &Dial, place: &Place, mode: u32) -> Result<()> {
    let attrs = Attrs {
        mode: Some(mode & 0o7777),
        ..Attrs::default()
    };
    match &place.host {
        Some(host) => pool.with(dial, host, |client| client.set(&place.path, &attrs)),
        None => local::chmod(&place.path, mode),
    }
}

/// 传输的一头。
enum End {
    Local,
    Remote(Box<Client>),
}

/// 正在读的文件。
enum Reading {
    Local(std::fs::File),
    Remote {
        handle: Vec<u8>,
        /// 要到哪了（下一个请求从这里读）
        asked: u64,
        /// 在途的请求：从哪读、读多少
        waiting: HashMap<u32, (u64, u32)>,
        /// 到了、还没轮到交出去的
        ready: BTreeMap<u64, Vec<u8>>,
        /// 交到哪了
        at: u64,
        /// 读到这里为止
        end: u64,
    },
}

/// 正在写的文件。`temp`：写在临时名里（见 [`End::write_open`]），没有是直接往目标里写。
enum Writing {
    Local {
        file: std::fs::File,
        temp: Option<String>,
    },
    Remote {
        handle: Vec<u8>,
        at: u64,
        /// 在途的写请求有几个
        waiting: usize,
        temp: Option<String>,
    },
}

impl End {
    fn open(pool: &Arc<Pool>, dial: &Dial, place: &Place, job: &Job) -> Result<End> {
        match &place.host {
            Some(host) => Ok(End::Remote(Box::new(pool.take(dial, host, job)?.0))),
            None => Ok(End::Local),
        }
    }

    fn close(self, pool: &Arc<Pool>, place: &Place) {
        if let (End::Remote(client), Some(host)) = (self, &place.host) {
            pool.give(host, *client);
        }
    }

    /// 路径规范化（主机上的 `~`、相对路径）。
    fn resolve(&mut self, path: &str) -> Result<String> {
        match self {
            End::Local => Ok(local::real(path)),
            End::Remote(client) if path.is_empty() || path.starts_with('~') => {
                let home = client.realpath("")?;
                Ok(match path.strip_prefix("~/") {
                    Some(rest) => join(&home, rest),
                    None => home,
                })
            }
            End::Remote(_) => Ok(path.to_string()),
        }
    }

    /// 文件或目录（符号链接看它指向的）；不存在是 None。
    fn stat(&mut self, path: &str) -> Result<Option<SftpEntry>> {
        match self {
            End::Local => Ok(local::stat(path)),
            End::Remote(client) => Ok(client
                .stat(path, true)?
                .map(|attrs| attrs.entry(String::new()))),
        }
    }

    fn list(&mut self, path: &str) -> Result<Vec<SftpEntry>> {
        match self {
            End::Local => Ok(local::list(path)?.entries),
            End::Remote(client) => client.list(path),
        }
    }

    fn mkdir(&mut self, path: &str) -> Result<()> {
        match self {
            End::Local => local::mkdir(path),
            End::Remote(client) => client.mkdir(path),
        }
    }

    fn read_open(&mut self, path: &str, size: u64) -> Result<Reading> {
        match self {
            End::Local => {
                let real = local::real(path);
                let file = std::fs::File::open(&real)
                    .with_context(|| tf!("无法读取 {dir}", dir = real))?;
                Ok(Reading::Local(file))
            }
            End::Remote(client) => Ok(Reading::Remote {
                handle: client.open(path, OPEN_READ)?,
                asked: 0,
                waiting: HashMap::new(),
                ready: BTreeMap::new(),
                at: 0,
                // 报的大小是 0 的（/proc 里的）读到头为止
                end: if size == 0 { u64::MAX } else { size },
            }),
        }
    }

    /// 下一块；读完了是 None。
    fn read(&mut self, reading: &mut Reading) -> Result<Option<Vec<u8>>> {
        match (self, reading) {
            (_, Reading::Local(file)) => {
                let mut buf = vec![0u8; 8 * BLOCK];
                let got = file.read(&mut buf).context(tr("读取文件失败"))?;
                buf.truncate(got);
                Ok((got > 0).then_some(buf))
            }
            (
                End::Remote(client),
                Reading::Remote {
                    handle,
                    asked,
                    waiting,
                    ready,
                    at,
                    end,
                },
            ) => loop {
                // 在途的请求补满
                while waiting.len() < WINDOW && *asked < *end {
                    let len = (*end - *asked).min(BLOCK as u64) as u32;
                    let body = Out::default().bytes(handle).u64(*asked).u32(len);
                    waiting.insert(client.send(kind::READ, body)?, (*asked, len));
                    *asked += u64::from(len);
                }
                if let Some(data) = ready.remove(at) {
                    *at += data.len() as u64;
                    return Ok(Some(data));
                }
                if *at >= *end || waiting.is_empty() {
                    return Ok(None);
                }
                let (id, reply) = client.recv()?;
                let Some((offset, len)) = waiting.remove(&id) else {
                    continue;
                };
                if let Some((code, message)) = status(&reply)? {
                    match code {
                        // 文件比报的短（或者大小不知道）：到这里为止
                        STATUS_EOF => *end = (*end).min(offset),
                        _ => return Err(refused(code, &message)),
                    }
                    *asked = (*asked).min(*end);
                    continue;
                }
                let body = expect(reply, kind::DATA)?;
                let data = In(&body).bytes()?.to_vec();
                if data.is_empty() {
                    *end = (*end).min(offset);
                    continue;
                }
                // 没读满的，剩下的再要一次
                let got = data.len() as u32;
                if got < len {
                    let rest = offset + u64::from(got);
                    let body = Out::default().bytes(handle).u64(rest).u32(len - got);
                    waiting.insert(client.send(kind::READ, body)?, (rest, len - got));
                }
                ready.insert(offset, data);
            },
            _ => bail!(tr("操作失败")),
        }
    }

    fn read_close(&mut self, reading: Reading) {
        if let (
            End::Remote(client),
            Reading::Remote {
                handle, waiting, ..
            },
        ) = (self, reading)
        {
            if client.broken {
                return;
            }
            // 在途的回答收完再关
            let mut left = waiting.len();
            while left > 0 && client.recv().is_ok() {
                left -= 1;
            }
            let _ = client.call(kind::CLOSE, Out::default().bytes(&handle));
        }
    }

    /// 往 `path` 写文件。原来没有的：先写到旁边的临时名（[`part_path`]），写完才改成原名，中途断了
    /// 不会留下一个看着像传完了的半截文件。已经有的直接往里写：换一个文件上去，属主、符号链接、
    /// 容器里单独挂载的文件都会变。目录里不让新建别的文件的也直接写。
    fn write_open(&mut self, path: &str) -> Result<Writing> {
        let part = part_path(path);
        match self {
            End::Local => {
                let real = local::real(path);
                if std::fs::symlink_metadata(&real).is_err()
                    && let Ok(file) = std::fs::File::create(local::real(&part))
                {
                    let temp = Some(part);
                    return Ok(Writing::Local { file, temp });
                }
                let file = std::fs::File::create(&real)
                    .with_context(|| tf!("无法写入 {path}", path = real))?;
                Ok(Writing::Local { file, temp: None })
            }
            End::Remote(client) => {
                let flags = OPEN_WRITE | OPEN_CREATE | OPEN_TRUNCATE;
                if client.stat(path, false)?.is_none()
                    && let Ok(handle) = client.open(&part, flags)
                {
                    return Ok(Writing::Remote {
                        handle,
                        at: 0,
                        waiting: 0,
                        temp: Some(part),
                    });
                }
                Ok(Writing::Remote {
                    handle: client.open(path, flags)?,
                    at: 0,
                    waiting: 0,
                    temp: None,
                })
            }
        }
    }

    fn write(&mut self, writing: &mut Writing, data: &[u8]) -> Result<()> {
        match (self, writing) {
            (_, Writing::Local { file, .. }) => file.write_all(data).context(tr("写入文件失败")),
            (
                End::Remote(client),
                Writing::Remote {
                    handle,
                    at,
                    waiting,
                    ..
                },
            ) => {
                for piece in data.chunks(BLOCK) {
                    let body = Out::default().bytes(handle).u64(*at).bytes(piece);
                    client.send(kind::WRITE, body)?;
                    *at += piece.len() as u64;
                    *waiting += 1;
                    while *waiting >= WINDOW {
                        *waiting -= 1;
                        done(client.recv()?.1)?;
                    }
                }
                Ok(())
            }
            _ => bail!(tr("操作失败")),
        }
    }

    /// 写完：在途的收完、关上，照来源设修改时间和权限（设不了不算错），写在临时名里的改成原名。
    /// 没写成的（主机上盘满了）不留半截的。
    fn write_close(&mut self, writing: Writing, path: &str, from: &SftpEntry) -> Result<()> {
        match (self, writing) {
            (_, Writing::Local { file, temp }) => {
                let written = temp.as_deref().unwrap_or(path);
                let synced = file.sync_all().context(tr("写入文件失败"));
                drop(file);
                let placed = synced.and_then(|()| {
                    local::finish(written, from.mtime, from.mode);
                    match &temp {
                        Some(part) => local::rename(part, path, true),
                        None => Ok(()),
                    }
                });
                if placed.is_err() {
                    let _ = std::fs::remove_file(local::real(written));
                }
                placed
            }
            (
                End::Remote(client),
                Writing::Remote {
                    handle,
                    waiting,
                    temp,
                    ..
                },
            ) => {
                let written = temp.as_deref().unwrap_or(path);
                let placed = (|| {
                    for _ in 0..waiting {
                        done(client.recv()?.1)?;
                    }
                    done(client.call(kind::CLOSE, Out::default().bytes(&handle))?)?;
                    let mtime = from.mtime.min(u64::from(u32::MAX)) as u32;
                    let attrs = Attrs {
                        size: None,
                        mode: (from.mode != 0).then_some(from.mode & 0o777),
                        mtime: (from.mtime > 0).then_some(mtime),
                    };
                    if attrs != Attrs::default() {
                        let _ = client.set(written, &attrs);
                    }
                    match &temp {
                        Some(part) => client.rename(part, path, true),
                        None => Ok(()),
                    }
                })();
                if placed.is_err() && !client.broken {
                    // 可能已经关过：再关一次主机回失败，不管
                    let _ = client.call(kind::CLOSE, Out::default().bytes(&handle));
                    let _ = client.remove_file(written);
                }
                placed
            }
            _ => bail!(tr("操作失败")),
        }
    }

    /// 没写完（出错、取消）：关上，传了一半的删掉。
    fn write_abort(&mut self, writing: Writing, path: &str) {
        match (self, writing) {
            (_, Writing::Local { file, temp }) => {
                drop(file);
                let _ = std::fs::remove_file(local::real(temp.as_deref().unwrap_or(path)));
            }
            (
                End::Remote(client),
                Writing::Remote {
                    handle,
                    waiting,
                    temp,
                    ..
                },
            ) => {
                if client.broken {
                    return;
                }
                let mut left = waiting;
                while left > 0 && client.recv().is_ok() {
                    left -= 1;
                }
                let _ = client.call(kind::CLOSE, Out::default().bytes(&handle));
                let _ = client.remove_file(temp.as_deref().unwrap_or(path));
            }
            _ => {}
        }
    }
}

/// 要传的一项（相对来源的路径，目录在它里面的东西前面）。
struct Item {
    rel: String,
    entry: SftpEntry,
}

/// 目录里要传的全部：目录、文件，一层层往下。指向目录的符号链接不跟（可能绕回来）。
fn walk(src: &mut End, root: &str, rel: &str, items: &mut Vec<Item>, job: &Job) -> Result<()> {
    job.check()?;
    let dir = match rel.is_empty() {
        true => root.to_string(),
        false => join(root, rel),
    };
    for entry in src.list(&dir)? {
        let child = match rel.is_empty() {
            true => entry.name.clone(),
            false => join(rel, &entry.name),
        };
        match (entry.dir, entry.link) {
            (true, true) => {}
            (true, false) => {
                items.push(Item {
                    rel: child.clone(),
                    entry,
                });
                walk(src, root, &child, items, job)?;
            }
            (false, _) => items.push(Item { rel: child, entry }),
        }
    }
    Ok(())
}

/// 传一个文件。`moved` 每写一块调用一次（这一块的字节数）。
fn copy_file(
    (src, from): (&mut End, &str),
    (dst, to): (&mut End, &str),
    entry: &SftpEntry,
    job: &Job,
    moved: &mut dyn FnMut(u64),
) -> Result<()> {
    let mut reading = src.read_open(from, entry.size)?;
    let mut writing = match dst.write_open(to) {
        Ok(writing) => writing,
        Err(err) => {
            src.read_close(reading);
            return Err(err);
        }
    };
    let pumped = (|| {
        while let Some(data) = src.read(&mut reading)? {
            job.check()?;
            dst.write(&mut writing, &data)?;
            moved(data.len() as u64);
        }
        job.check()
    })();
    src.read_close(reading);
    match pumped {
        Ok(()) => dst.write_close(writing, to, entry),
        Err(err) => {
            dst.write_abort(writing, to);
            Err(err)
        }
    }
}

/// `sftp_copy`：把 `from` 传到 `to`（完整的目标路径）。文件，或者目录连同里面的全部内容。返回传了
/// 几个文件、多少字节。`progress` 不会调用得太密。
pub fn copy(
    pool: &Arc<Pool>,
    dial: &Dial,
    ask: &SftpCopy,
    job: &Job,
    progress: &mut dyn FnMut(SftpProgress),
) -> Result<(u32, u64)> {
    let mut src = End::open(pool, dial, &ask.from, job)?;
    let mut dst = match End::open(pool, dial, &ask.to, job) {
        Ok(dst) => dst,
        Err(err) => {
            src.close(pool, &ask.from);
            return Err(err);
        }
    };
    let outcome = copy_between(&mut src, &mut dst, ask, job, progress);
    src.close(pool, &ask.from);
    dst.close(pool, &ask.to);
    match job.cancelled() {
        true => bail!(tr("已取消")),
        false => outcome,
    }
}

fn copy_between(
    src: &mut End,
    dst: &mut End,
    ask: &SftpCopy,
    job: &Job,
    progress: &mut dyn FnMut(SftpProgress),
) -> Result<(u32, u64)> {
    let from = src.resolve(&ask.from.path)?;
    let to = dst.resolve(&ask.to.path)?;
    let root = src.stat(&from)?.context(tr("文件或目录不存在"))?;
    let target = dst.stat(&to)?;
    match (&target, root.dir) {
        (Some(_), _) if !ask.overwrite => bail!(tr("目标已存在")),
        (Some(target), true) if !target.dir => bail!(tr("目标已存在同名文件")),
        (Some(target), false) if target.dir => bail!(tr("目标已存在同名目录")),
        _ => {}
    }
    let mut items = Vec::new();
    if root.dir {
        walk(src, &from, "", &mut items, job)?;
        if target.is_none() {
            dst.mkdir(&to)?;
        }
    }
    let total: u64 = match root.dir {
        true => (items.iter().filter(|item| !item.entry.dir))
            .map(|item| item.entry.size)
            .sum(),
        false => root.size,
    };
    let (mut files, mut bytes) = (0u32, 0u64);
    let mut last = Instant::now();
    let mut report = |file: &str, files: u32, bytes: u64, force: bool| {
        if force || last.elapsed() >= Duration::from_millis(120) {
            last = Instant::now();
            progress(SftpProgress {
                file: file.to_string(),
                done: bytes,
                // 传的时候文件变大了：总数跟着涨，不出现超过 100%
                total: total.max(bytes),
                files,
            });
        }
    };
    report("", 0, 0, true);
    if !root.dir {
        copy_file((src, &from), (dst, &to), &root, job, &mut |moved| {
            bytes += moved;
            report("", 0, bytes, false);
        })?;
        return Ok((1, bytes));
    }
    for item in &items {
        job.check()?;
        let (source, dest) = (join(&from, &item.rel), join(&to, &item.rel));
        if item.entry.dir {
            // 合并进已有的目录
            match dst.stat(&dest)? {
                Some(there) if there.dir => {}
                Some(_) => bail!(tf!("目标已存在同名文件：{path}", path = item.rel)),
                None => dst.mkdir(&dest)?,
            }
            continue;
        }
        copy_file(
            (src, &source),
            (dst, &dest),
            &item.entry,
            job,
            &mut |moved| {
                bytes += moved;
                report(&item.rel, files, bytes, false);
            },
        )?;
        files += 1;
        report(&item.rel, files, bytes, true);
    }
    Ok((files, bytes))
}

/// [`open`] 打开着的文件。
struct Opened {
    place: Place,
    /// 规范化后的路径
    path: String,
    /// 关上以后是 None
    live: Mutex<Option<(End, Flow)>>,
}

enum Flow {
    Reading(Reading),
    Writing(Writing),
}

impl Opened {
    /// 关上。写的：`from` 是来源的修改时间和权限，照着设；None 是没传完，写了一半的删掉。
    fn close(&self, pool: &Arc<Pool>, from: Option<&SftpEntry>) -> Result<()> {
        let Some((mut end, flow)) = self.live.lock().unwrap().take() else {
            return Ok(());
        };
        let outcome = match (flow, from) {
            (Flow::Reading(reading), _) => {
                end.read_close(reading);
                Ok(())
            }
            (Flow::Writing(writing), Some(from)) => end.write_close(writing, &self.path, from),
            (Flow::Writing(writing), None) => {
                end.write_abort(writing, &self.path);
                Ok(())
            }
        };
        end.close(pool, &self.place);
        outcome
    }
}

/// `sftp_open`：打开一个文件，之后一块块读（[`read`]）或者写（[`write`]），最后 [`close`]。两头不在
/// 同一个 kuaid 这边的传输用它，客户端在中间传。读的返回文件的大小、修改时间、权限。
pub fn open(
    pool: &Arc<Pool>,
    dial: &Dial,
    place: &Place,
    write: bool,
) -> Result<(u64, Option<SftpEntry>)> {
    let mut end = End::open(pool, dial, place, &Job::default())?;
    let opened = (|| {
        let path = end.resolve(&place.path)?;
        if write {
            let writing = end.write_open(&path)?;
            return Ok((path, Flow::Writing(writing), None));
        }
        let entry = end.stat(&path)?.context(tr("文件或目录不存在"))?;
        if entry.dir {
            bail!(tr("操作失败"));
        }
        let reading = end.read_open(&path, entry.size)?;
        Ok((path, Flow::Reading(reading), Some(entry)))
    })();
    let (path, flow, entry) = match opened {
        Ok(opened) => opened,
        Err(err) => {
            end.close(pool, place);
            return Err(err);
        }
    };
    let handle = pool.handles.fetch_add(1, Ordering::Relaxed) + 1;
    let file = Arc::new(Opened {
        place: place.clone(),
        path,
        live: Mutex::new(Some((end, flow))),
    });
    pool.opened.lock().unwrap().insert(handle, file);
    // 这当口客户端断开了：不留
    if pool.closed.load(Ordering::Relaxed) {
        pool.abandon();
        bail!(tr("连接已断开"));
    }
    Ok((handle, entry))
}

/// `sftp_read`：接着读一块；读完了是空的。
pub fn read(pool: &Pool, handle: u64) -> Result<Vec<u8>> {
    let file = pool.file(handle)?;
    let mut live = file.live.lock().unwrap();
    let Some((end, Flow::Reading(reading))) = live.as_mut() else {
        bail!(tr("操作失败"));
    };
    let mut data = Vec::new();
    while data.len() < CHUNK {
        match end.read(reading)? {
            Some(block) => data.extend_from_slice(&block),
            None => break,
        }
    }
    Ok(data)
}

/// `sftp_write`：接着写一块。
pub fn write(pool: &Pool, handle: u64, data: &[u8]) -> Result<()> {
    let file = pool.file(handle)?;
    let mut live = file.live.lock().unwrap();
    let Some((end, Flow::Writing(writing))) = live.as_mut() else {
        bail!(tr("操作失败"));
    };
    end.write(writing, data)
}

/// `sftp_close`：见 [`Opened::close`]。
pub fn close(pool: &Arc<Pool>, handle: u64, from: Option<&SftpEntry>) -> Result<()> {
    let file = pool.opened.lock().unwrap().remove(&handle);
    match file {
        Some(file) => file.close(pool, from),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 属性按标志位拆和拼() {
        // 大小、属主、权限、时间、扩展都带着
        let body = Out::default()
            .u32(ATTR_SIZE | ATTR_OWNER | ATTR_MODE | ATTR_TIME | ATTR_EXTENDED)
            .u64(4096)
            .u32(1000)
            .u32(1000)
            .u32(0o040755)
            .u32(1_700_000_000)
            .u32(1_700_000_123)
            .u32(1)
            .text("a@b")
            .text("c")
            .u32(7);
        let mut input = In(&body.0);
        let attrs = input.attrs().unwrap();
        assert_eq!(attrs.size, Some(4096));
        assert!(attrs.is_dir() && !attrs.is_link());
        assert_eq!(attrs.mtime, Some(1_700_000_123));
        // 后面的没被吃掉
        assert_eq!(input.u32().unwrap(), 7);
        let entry = attrs.entry("www".into());
        assert_eq!(
            (entry.dir, entry.mode, entry.mtime),
            (true, 0o755, 1_700_000_123)
        );
        // 拼：只带权限和时间
        let out = Out::default().attrs(&Attrs {
            size: None,
            mode: Some(0o644),
            mtime: Some(9),
        });
        let back = In(&out.0).attrs().unwrap();
        assert_eq!(
            (back.mode, back.mtime, back.size),
            (Some(0o644), Some(9), None)
        );
        // 截断的包是错误，不是崩溃
        assert!(In(&[0, 0, 0, 1, 0]).attrs().is_err());
    }

    #[test]
    fn 上一级和拼路径() {
        assert_eq!(parent("/var/www/"), Some("/var".into()));
        assert_eq!(parent("/var"), Some("/".into()));
        assert_eq!(parent("/"), None);
        assert_eq!(parent("/C:/Users"), Some("/C:".into()));
        assert_eq!(join("/", "etc"), "/etc");
        assert_eq!(join("/var", "log"), "/var/log");
    }

    #[test]
    fn 目录排在前面_名字不分大小写() {
        let entry = |name: &str, dir: bool| SftpEntry {
            name: name.into(),
            dir,
            ..SftpEntry::default()
        };
        let mut entries = vec![
            entry("b.txt", false),
            entry("Zed", true),
            entry("A.txt", false),
            entry("app", true),
        ];
        sort(&mut entries);
        let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["app", "Zed", "A.txt", "b.txt"]);
    }

    #[test]
    fn 失败的回答换成给人看的话() {
        let reply = |code: u32, message: &str| {
            (
                kind::STATUS,
                Out::default().u32(code).text(message).text("").0,
            )
        };
        assert!(done(reply(STATUS_OK, "")).is_ok());
        assert_eq!(
            done(reply(STATUS_DENIED, "Permission denied"))
                .unwrap_err()
                .to_string(),
            tr("权限不足")
        );
        assert_eq!(
            done(reply(4, "Failure")).unwrap_err().to_string(),
            tr("操作失败")
        );
        assert_eq!(
            done(reply(4, "No space left on device"))
                .unwrap_err()
                .to_string(),
            "No space left on device"
        );
        // 该回句柄的回了状态
        assert_eq!(
            expect(reply(STATUS_NO_FILE, ""), kind::HANDLE)
                .unwrap_err()
                .to_string(),
            tr("文件或目录不存在")
        );
    }

    #[cfg(windows)]
    #[test]
    fn 本机手输的反斜杠路径换成正斜杠() {
        let dir = std::env::temp_dir().join(format!("kuai-sftp-slash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("inner")).unwrap();
        let typed = dir.join("inner").to_string_lossy().replace('/', "\\");
        let listing = local::list(&format!("{typed}\\")).unwrap();
        let root = crate::dirs::shown(&dir.to_string_lossy());
        assert_eq!(listing.path, join(&root, "inner"));
        assert_eq!(listing.parent.as_deref(), Some(root.as_str()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 本机的文件_列出_新建_改名_传_删除() {
        let dir = std::env::temp_dir().join(format!("kuai-sftp-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src/inner")).unwrap();
        std::fs::write(dir.join("src/a.txt"), b"hello").unwrap();
        std::fs::write(dir.join("src/inner/b.bin"), vec![7u8; 300_000]).unwrap();
        let root = crate::dirs::shown(&dir.to_string_lossy());
        let place = |path: &str| Place {
            host: None,
            path: join(&root, path),
        };
        let pool = Arc::new(Pool::default());
        let dial = Dial {
            store: Store::default(),
            secrets: BTreeMap::new(),
            conn: 1,
            env: Vec::new(),
            helper: PathBuf::from("kuaid"),
            run: dir.clone(),
        };
        let listing = list(&pool, &dial, &place("src")).unwrap();
        let names: Vec<&str> = listing
            .entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(names, ["inner", "a.txt"]);
        assert_eq!(listing.parent.as_deref(), Some(root.as_str()));
        // 整个目录传过去：进度最后一条是全部
        let ask = SftpCopy {
            from: place("src"),
            to: place("dst"),
            overwrite: false,
            secrets: BTreeMap::new(),
        };
        let mut seen = Vec::new();
        let job = Job::default();
        let (files, bytes) = copy(&pool, &dial, &ask, &job, &mut |step| seen.push(step)).unwrap();
        assert_eq!((files, bytes), (2, 300_005));
        let last = seen.last().unwrap();
        assert_eq!((last.done, last.total, last.files), (300_005, 300_005, 2));
        assert_eq!(
            std::fs::read(dir.join("dst/inner/b.bin")).unwrap().len(),
            300_000
        );
        // 目标已有：不覆盖就报错，覆盖就合并
        let again = copy(&pool, &dial, &ask, &job, &mut |_| {});
        assert_eq!(again.unwrap_err().to_string(), tr("目标已存在"));
        let over = SftpCopy {
            overwrite: true,
            ..ask.clone()
        };
        assert!(copy(&pool, &dial, &over, &job, &mut |_| {}).is_ok());
        // 改名、删除
        rename(
            &pool,
            &dial,
            &place("dst/a.txt"),
            &place("dst/c.txt").path,
            false,
        )
        .unwrap();
        assert!(stat(&pool, &dial, &place("dst/a.txt")).unwrap().is_none());
        assert_eq!(
            stat(&pool, &dial, &place("dst/c.txt"))
                .unwrap()
                .unwrap()
                .size,
            5
        );
        let clash = rename(
            &pool,
            &dial,
            &place("dst/c.txt"),
            &place("src/a.txt").path,
            false,
        );
        assert!(clash.is_err());
        remove(&pool, &dial, &place("dst")).unwrap();
        assert!(!dir.join("dst").exists());
        // 取消了的不接着传，传了一半的不留
        let cancelled = Job::default();
        cancelled.cancelled.store(true, Ordering::Relaxed);
        let stopped = copy(&pool, &dial, &ask, &cancelled, &mut |_| {});
        assert_eq!(stopped.unwrap_err().to_string(), tr("已取消"));
        // 一块块读、一块块写：内容一样，修改时间照来源设；没传完的不留
        let (reader, entry) = open(&pool, &dial, &place("src/inner/b.bin"), false).unwrap();
        let entry = entry.unwrap();
        assert_eq!(entry.size, 300_000);
        let (writer, _) = open(&pool, &dial, &place("piped.bin"), true).unwrap();
        let mut blocks = 0;
        loop {
            let block = read(&pool, reader).unwrap();
            if block.is_empty() {
                break;
            }
            blocks += 1;
            write(&pool, writer, &block).unwrap();
        }
        assert!(blocks >= 2);
        close(&pool, reader, None).unwrap();
        close(&pool, writer, Some(&entry)).unwrap();
        assert_eq!(
            std::fs::read(dir.join("piped.bin")).unwrap(),
            vec![7u8; 300_000]
        );
        let piped = stat(&pool, &dial, &place("piped.bin")).unwrap().unwrap();
        assert_eq!(piped.mtime, entry.mtime);
        let (half, _) = open(&pool, &dial, &place("half.bin"), true).unwrap();
        write(&pool, half, b"abc").unwrap();
        // 新文件先写在临时名里：传完才以原名出现，没传完不留
        assert!(!dir.join("half.bin").exists() && dir.join("half.bin.kuaipart").exists());
        close(&pool, half, None).unwrap();
        assert!(!dir.join("half.bin").exists() && !dir.join("half.bin.kuaipart").exists());
        let (fresh, _) = open(&pool, &dial, &place("fresh.bin"), true).unwrap();
        write(&pool, fresh, b"abc").unwrap();
        close(&pool, fresh, Some(&entry)).unwrap();
        assert_eq!(std::fs::read(dir.join("fresh.bin")).unwrap(), b"abc");
        assert!(!dir.join("fresh.bin.kuaipart").exists());
        // 已经有的文件直接往里写，不另起临时名
        let (again, _) = open(&pool, &dial, &place("fresh.bin"), true).unwrap();
        assert!(!dir.join("fresh.bin.kuaipart").exists());
        write(&pool, again, b"xy").unwrap();
        close(&pool, again, Some(&entry)).unwrap();
        assert_eq!(std::fs::read(dir.join("fresh.bin")).unwrap(), b"xy");
        // 关上以后不能再读；目录打不开
        assert!(read(&pool, reader).is_err());
        assert!(open(&pool, &dial, &place("src"), false).is_err());
        // 客户端断开：没关的当没传完
        let (left, _) = open(&pool, &dial, &place("left.bin"), true).unwrap();
        write(&pool, left, b"abc").unwrap();
        pool.close();
        let left = dir.join("left.bin.kuaipart");
        for _ in 0..100 {
            if !left.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!left.exists() && !dir.join("left.bin").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
