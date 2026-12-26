//! 远程页的「文件」：这台电脑的 kuaid 起 `ssh -s … sftp` 连 `Store` 里的主机，自己说 SFTP
//! 第 3 版（OpenSSH 的 sftp-server 说的就是这一版）。登录见 [`super::subsystem`]：
//! 存着的密码自动回答，别的问发起的客户端。
//!
//! 一个客户端用到的连接留着复用（[`Pool`]），闲置一阵就断开，客户端断开时都结束。传文件（[`copy`]）
//! 两头各用一条连接，在途的读、写请求有多个（一问一答太慢）。[`Place::host`] 为空的一头是这台电脑
//! 自己的文件（[`local`]）。
//!
//! 插件连的主机（FTP 这些）也走这里：一头换成 [`Drive`]，别的一样。

use crate::sync::LockExt as _;
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, ChildStdout, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use fr_core::exec::{Killer, Tree};
use fr_core::i18n::tr;
use fr_core::protocol::{Place, SftpCopy, SftpEntry, SftpListing, SftpProgress};
use fr_core::store::Store;
use fr_core::transfer::Unsent;
use fr_core::{ssh, tf};

use self::drive::{Drive, Getting};
use crate::native::Native;

mod direct;
mod drive;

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
/// 和 [`OPEN_CREATE`] 一起：已经有了就失败
const OPEN_EXCL: u32 = 0x20;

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
    /// 属主、属组（只读，设属性时不带）
    owner: Option<(u32, u32)>,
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
            attrs.owner = Some((self.u32()?, self.u32()?));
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
#[derive(Clone)]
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
    /// 插件连的主机要问插件
    pub native: Native,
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
    /// 连的时候这台主机连到哪、怎么登录（[`super::route_sig`]）：主机改过就不再复用
    sig: String,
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
            .with_context(|| tf!("无法写入 {path}", path = log.display()))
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
            sig: super::route_sig(&dial.store, host),
        };
        client.greet()?;
        Ok(client)
    }

    /// 握手：等到这里才算登录上了（中间可能在问密码、确认主机密钥）。
    fn greet(&mut self) -> Result<()> {
        let hello = [&5u32.to_be_bytes()[..], &[kind::INIT], &3u32.to_be_bytes()].concat();
        let (kind, version) = match self.write(&hello).and_then(|()| self.read()) {
            Ok(reply) => reply,
            Err(err) => {
                super::answers::reject(&self.tags);
                return Err(err);
            }
        };
        super::answers::confirm(&self.tags);
        if kind != kind::VERSION {
            self.broken = true;
            bail!(tr("主机返回的数据格式错误"));
        }
        let mut body = In(&version);
        body.u32()?;
        while let (Ok(name), Ok(_)) = (body.text(), body.bytes()) {
            self.posix_rename |= name == POSIX_RENAME;
        }
        Ok(())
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
                // 带 `/` 的、`..` 这样的名字拼出来的路径会走出这个目录：不列
                if fr_core::protocol::sftp_listable(&name) {
                    entries.push(attrs.entry(name));
                }
            }
        })();
        let closed = self.call(kind::CLOSE, Out::default().bytes(&handle));
        listed.and(closed.map(drop))?;
        // 符号链接的大小、权限、是不是目录都看它指向的（传的是那里面的内容）；断了的留它自己的。一起问，再一起收
        let mut asked = Vec::new();
        for (index, entry) in entries.iter().enumerate().filter(|(_, entry)| entry.link) {
            let target = join(path, &entry.name);
            asked.push((index, self.send(kind::STAT, Out::default().text(&target))?));
        }
        for (index, id) in asked {
            let reply = self.wait(id)?;
            if reply.0 == kind::ATTRS {
                let attrs = In(&reply.1).attrs()?;
                let entry = &mut entries[index];
                *entry = SftpEntry {
                    link: true,
                    ..attrs.entry(std::mem::take(&mut entry.name))
                };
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

    /// 在 `path` 旁边新建一个这次独用的临时文件（[`part_path`]）来写；建不了是 None。
    fn create_temp(&mut self, path: &str) -> Option<(Vec<u8>, String)> {
        for _ in 0..3 {
            let temp = part_path(path);
            if let Ok(handle) = self.open(&temp, OPEN_WRITE | OPEN_CREATE | OPEN_EXCL) {
                return Some((handle, temp));
            }
            if self.broken {
                return None;
            }
        }
        None
    }

    /// 写好的 `temp` 换成 `to`（`to` 原来有的连同换掉）。主机不支持一步换掉的：原来的先挪到一边，
    /// 新的就位了再删它，没就位就挪回来。
    fn swap(&mut self, temp: &str, to: &str) -> Result<()> {
        if self.posix_rename {
            let body = Out::default().text(POSIX_RENAME).text(temp).text(to);
            return done(self.call(kind::EXTENDED, body)?);
        }
        let rename = |client: &mut Client, from: &str, to: &str| {
            done(client.call(kind::RENAME, Out::default().text(from).text(to))?)
        };
        if self.stat(to, false)?.is_none() {
            return rename(self, temp, to);
        }
        let aside = part_path(to);
        rename(self, to, &aside)?;
        match rename(self, temp, to) {
            Ok(()) => {
                let _ = self.remove_file(&aside);
                Ok(())
            }
            Err(err) => {
                let _ = rename(self, &aside, to);
                Err(err)
            }
        }
    }

    /// 换不上去时（被别的程序占着、容器里单独挂载的文件）：把 `temp` 的内容原地写进 `to`。一块一块
    /// 地来，慢，只在这时用。
    fn fill(&mut self, temp: &str, to: &str) -> Result<()> {
        let source = self.open(temp, OPEN_READ)?;
        let target = match self.open(to, OPEN_WRITE | OPEN_TRUNCATE) {
            Ok(target) => target,
            Err(err) => {
                let _ = self.call(kind::CLOSE, Out::default().bytes(&source));
                return Err(err);
            }
        };
        let mut at = 0u64;
        let copied = loop {
            let body = Out::default().bytes(&source).u64(at).u32(BLOCK as u32);
            let reply = match self.call(kind::READ, body) {
                Ok(reply) => reply,
                Err(err) => break Err(err),
            };
            match status(&reply) {
                Ok(Some((STATUS_EOF, _))) => break Ok(()),
                Ok(_) => {}
                Err(err) => break Err(err),
            }
            let data =
                match expect(reply, kind::DATA).and_then(|body| Ok(In(&body).bytes()?.to_vec())) {
                    Ok(data) => data,
                    Err(err) => break Err(err),
                };
            if data.is_empty() {
                break Ok(());
            }
            let body = Out::default().bytes(&target).u64(at).bytes(&data);
            if let Err(err) = self.call(kind::WRITE, body).and_then(done) {
                break Err(err);
            }
            at += data.len() as u64;
        };
        let closed = self.call(kind::CLOSE, Out::default().bytes(&target));
        let _ = self.call(kind::CLOSE, Out::default().bytes(&source));
        copied.and(closed.and_then(done))
    }
}

/// 到一台主机的一条连接。
enum Line {
    Sftp(Client),
    /// 插件连的
    Plugin(Drive),
}

impl Line {
    fn connect(dial: &Dial, host: &str, spawned: &mut dyn FnMut(Killer)) -> Result<Line> {
        match dial.store.host(host).filter(|one| one.connect.is_some()) {
            Some(plugged) => Ok(Line::Plugin(Drive::connect(dial, plugged)?)),
            None => Ok(Line::Sftp(Client::connect(dial, host, spawned)?)),
        }
    }

    fn broken(&self) -> bool {
        match self {
            Line::Sftp(client) => client.broken,
            Line::Plugin(drive) => drive.broken,
        }
    }

    /// 断了；停在半路上（可能做成了）的不算。
    fn gone(&self) -> bool {
        match self {
            Line::Sftp(client) => client.broken,
            Line::Plugin(drive) => drive.gone,
        }
    }

    fn sig(&self) -> &str {
        match self {
            Line::Sftp(client) => &client.sig,
            Line::Plugin(drive) => &drive.sig,
        }
    }

    fn list(&mut self, path: &str) -> Result<SftpListing> {
        let (path, mut entries, can) = match self {
            Line::Sftp(client) => {
                let path = client.realpath(path)?;
                let entries = client.list(&path)?;
                (path, entries, None)
            }
            Line::Plugin(drive) => {
                let path = drive.resolve(path)?;
                let entries = drive.list(&path)?;
                (path, entries, Some(drive.can().to_vec()))
            }
        };
        sort(&mut entries);
        Ok(SftpListing {
            parent: parent(&path),
            path,
            entries,
            can,
        })
    }

    fn stat(&mut self, path: &str) -> Result<Option<SftpEntry>> {
        let name = (path.trim_end_matches('/').rsplit('/').next()).unwrap_or_default();
        let client = match self {
            Line::Sftp(client) => client,
            Line::Plugin(drive) => {
                let found = drive.stat(&drive.resolve(path)?)?;
                return Ok(found.map(|entry| SftpEntry {
                    name: name.to_string(),
                    ..entry
                }));
            }
        };
        let Some(own) = client.stat(path, false)? else {
            return Ok(None);
        };
        let mut entry = own.entry(name.to_string());
        if entry.link
            && let Some(target) = client.stat(path, true)?
        {
            entry.dir = target.is_dir();
            entry.size = target.size.unwrap_or(0);
        }
        Ok(Some(entry))
    }

    fn mkdir(&mut self, path: &str) -> Result<()> {
        match self {
            Line::Sftp(client) => client.mkdir(path),
            Line::Plugin(drive) => drive.mkdir(&drive.resolve(path)?),
        }
    }

    fn remove(&mut self, path: &str) -> Result<()> {
        match self {
            Line::Sftp(client) => client.remove(path),
            Line::Plugin(drive) => drive.remove(&drive.resolve(path)?),
        }
    }

    fn rename(&mut self, from: &str, to: &str, replace: bool) -> Result<()> {
        match self {
            Line::Sftp(client) => client.rename(from, to, replace),
            Line::Plugin(drive) => {
                let (from, to) = (drive.resolve(from)?, drive.resolve(to)?);
                drive.rename(&from, &to, replace)
            }
        }
    }

    fn chmod(&mut self, path: &str, mode: u32) -> Result<()> {
        match self {
            Line::Sftp(client) => {
                let attrs = Attrs {
                    mode: Some(mode & 0o7777),
                    ..Attrs::default()
                };
                client.set(path, &attrs)
            }
            Line::Plugin(drive) => drive.chmod(&drive.resolve(path)?, mode),
        }
    }
}

/// 没传完时在目标旁边叫这个（见 [`End::write_open`]）：每次各起各的，同时往同一处传的不会写进
/// 同一个临时文件。
fn part_path(path: &str) -> String {
    format!("{path}.{}.kuaipart", tag())
}

/// 临时文件名里那一段：这台电脑上不重。
fn tag() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let serial = NEXT.fetch_add(1, Ordering::Relaxed);
    let token = fr_core::askpass::random_token();
    format!("{}{serial:x}", &token[..8])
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
            let entries = (drives.items.into_iter())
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
                can: None,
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
            can: None,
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

    /// 在 `path` 旁边新建一个这次独用的临时文件（[`part_path`]）来写；建不了是 None。
    pub(super) fn create_temp(path: &str) -> Option<(std::fs::File, String)> {
        for _ in 0..3 {
            let temp = part_path(path);
            let created = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(real(&temp));
            if let Ok(file) = created {
                return Some((file, temp));
            }
        }
        None
    }

    /// 刚建的临时文件 `temp` 和原来的文件（`meta`）属主一样：换上去不会把别人的文件变成自己的。
    pub(super) fn same_owner(meta: &std::fs::Metadata, temp: &str) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            std::fs::symlink_metadata(real(temp))
                .is_ok_and(|ours| (ours.uid(), ours.gid()) == (meta.uid(), meta.gid()))
        }
        #[cfg(not(unix))]
        {
            let _ = (meta, temp);
            true
        }
    }

    /// 原来的文件的权限位（来源没有时照它设）。
    pub(super) fn mode_of(meta: &std::fs::Metadata) -> Option<u32> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            Some(meta.permissions().mode() & 0o7777)
        }
        #[cfg(not(unix))]
        {
            let _ = meta;
            None
        }
    }

    /// 换不上去时：把 `temp` 的内容原地写进 `to`（两个都是系统认的路径）。
    pub(super) fn fill(temp: &str, to: &str) -> Result<()> {
        let mut source = std::fs::File::open(temp).context(tr("读取文件失败"))?;
        let mut target = std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(to)
            .with_context(|| tf!("无法写入 {path}", path = to))?;
        std::io::copy(&mut source, &mut target).context(tr("写入文件失败"))?;
        target.sync_all().context(tr("写入文件失败"))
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
        for killer in self.killers.locked().drain(..) {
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
    idle: Mutex<HashMap<String, Vec<(Line, Instant)>>>,
    jobs: Mutex<HashMap<u64, Arc<Job>>>,
    /// [`open`] 打开着的文件
    opened: Mutex<HashMap<u64, Arc<Opened>>>,
    handles: AtomicU64,
    /// 新连上的、插件连的主机，还没记进「最近」（[`Pool::fresh`]）
    fresh: Mutex<Vec<String>>,
    reaping: AtomicBool,
    closed: AtomicBool,
}

impl Pool {
    /// 上次问过以后新连上的、插件连的主机。用 SSH 的由它的终端记。
    pub fn fresh(&self) -> Vec<String> {
        let mut fresh = std::mem::take(&mut *self.fresh.locked());
        fresh.dedup();
        fresh
    }

    /// 记下客户端带来的密码，返回到现在为止带来过的全部。
    pub fn remember(&self, secrets: BTreeMap<String, String>) -> BTreeMap<String, String> {
        let mut kept = self.secrets.locked();
        kept.extend(secrets);
        kept.clone()
    }

    /// 登记编号是 `id` 的请求（取消时找得到它）。
    pub fn begin(&self, id: u64) -> Arc<Job> {
        let job = Arc::new(Job::default());
        self.jobs.locked().insert(id, job.clone());
        job
    }

    pub fn end(&self, id: u64) {
        if let Some(job) = self.jobs.locked().remove(&id) {
            job.finished.store(true, Ordering::Relaxed);
        }
    }

    /// 客户端取消了编号是 `id` 的请求。
    pub fn cancel(&self, id: u64) {
        if let Some(job) = self.jobs.locked().get(&id) {
            job.cancel();
        }
    }

    /// 这几台主机删了、登录变了、存着的密码清除了：客户端带来过的密码、口令不再用，闲着的连接断开。
    pub fn forget_hosts(&self, hosts: &[String]) {
        self.secrets
            .locked()
            .retain(|host, _| !hosts.contains(host));
        self.idle.locked().retain(|host, _| !hosts.contains(host));
    }

    /// 客户端断开了：正在传的都停下，闲着的连接都结束。
    pub fn close(self: &Arc<Self>) {
        self.closed.store(true, Ordering::Relaxed);
        for job in self.jobs.locked().values() {
            job.cancelled.store(true, Ordering::Relaxed);
            job.kill();
        }
        self.abandon();
        self.idle.locked().clear();
        self.secrets.locked().clear();
    }

    fn file(&self, handle: u64) -> Result<Arc<Opened>> {
        let file = self.opened.locked().get(&handle).cloned();
        file.context(tr("操作失败"))
    }

    /// 打开着没关的都当没传完：写了一半的删掉（要用那条连接，放到后台做）。
    fn abandon(self: &Arc<Self>) {
        let files: Vec<Arc<Opened>> = (self.opened.locked().drain())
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
        let mut idle = self.idle.locked();
        for clients in idle.values_mut() {
            clients.retain(|(_, since)| since.elapsed() < IDLE);
        }
        idle.retain(|_, clients| !clients.is_empty());
    }

    /// 取一条到 `host` 的连接：有闲着的用闲着的（`true`），没有就连。
    fn take(&self, dial: &Dial, host: &str, job: &Job) -> Result<(Line, bool)> {
        self.prune();
        // 主机改过（地址、跳板机、登录方式）：闲着的连的还是原来那台，不用
        let sig = super::route_sig(&dial.store, host);
        let spare = (self.idle.locked().get_mut(host)).and_then(|clients| {
            clients.retain(|(line, _)| line.sig() == sig);
            clients.pop()
        });
        let (line, pooled) = match spare {
            Some((line, _)) => (line, true),
            None => {
                let mut spawned = |killer: Killer| job.killers.locked().push(killer);
                let line = Line::connect(dial, host, &mut spawned)?;
                if matches!(line, Line::Plugin(_)) {
                    self.fresh.locked().push(host.to_string());
                }
                (line, false)
            }
        };
        if pooled && let Line::Sftp(client) = &line {
            job.killers.locked().push(client.tree.killer());
        }
        Ok((line, pooled))
    }

    /// 用完放回去；出过错的、多出来的不留。
    fn give(self: &Arc<Self>, host: &str, line: Line) {
        if line.broken() || self.closed.load(Ordering::Relaxed) {
            return;
        }
        {
            let mut idle = self.idle.locked();
            let clients = idle.entry(host.to_string()).or_default();
            if clients.len() >= SPARE {
                return;
            }
            clients.push((line, Instant::now()));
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
                let idle = pool.idle.locked();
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
        work: impl Fn(&mut Line) -> Result<T>,
    ) -> Result<T> {
        let job = Job::default();
        let (mut line, pooled) = self.take(dial, host, &job)?;
        let mut outcome = work(&mut line);
        if outcome.is_err() && line.gone() && pooled {
            drop(line);
            line = self.take(dial, host, &job)?.0;
            outcome = work(&mut line);
        }
        self.give(host, line);
        outcome
    }
}

/// `sftp.list`：列出一个目录。
pub fn list(pool: &Arc<Pool>, dial: &Dial, place: &Place) -> Result<SftpListing> {
    match &place.host {
        Some(host) => pool.with(dial, host, |line| line.list(&place.path)),
        None => local::list(&place.path),
    }
}

/// `sftp.stat`：一个文件或目录；不存在是 None。
pub fn stat(pool: &Arc<Pool>, dial: &Dial, place: &Place) -> Result<Option<SftpEntry>> {
    match &place.host {
        Some(host) => pool.with(dial, host, |line| line.stat(&place.path)),
        None => Ok(local::stat(&place.path)),
    }
}

pub fn mkdir(pool: &Arc<Pool>, dial: &Dial, place: &Place) -> Result<()> {
    match &place.host {
        Some(host) => pool.with(dial, host, |line| line.mkdir(&place.path)),
        None => local::mkdir(&place.path),
    }
}

pub fn remove(pool: &Arc<Pool>, dial: &Dial, place: &Place) -> Result<()> {
    match &place.host {
        Some(host) => pool.with(dial, host, |line| line.remove(&place.path)),
        None => local::remove(&place.path),
    }
}

pub fn rename(pool: &Arc<Pool>, dial: &Dial, place: &Place, to: &str, replace: bool) -> Result<()> {
    match &place.host {
        Some(host) => pool.with(dial, host, |line| line.rename(&place.path, to, replace)),
        None => local::rename(&place.path, to, replace),
    }
}

pub fn chmod(pool: &Arc<Pool>, dial: &Dial, place: &Place, mode: u32) -> Result<()> {
    match &place.host {
        Some(host) => pool.with(dial, host, |line| line.chmod(&place.path, mode)),
        None => local::chmod(&place.path, mode),
    }
}

/// 传输的一头。
enum End {
    Local,
    Remote(Box<Client>),
    Plugin(Box<Drive>),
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
    /// 插件正往这台电脑上的 `path` 里取，跟着读
    Fetched {
        file: File,
        path: PathBuf,
        getting: Getting,
    },
}

/// 正在写的文件（见 [`End::write_open`]）。
struct Writing {
    sink: Sink,
    how: How,
}

/// 数据写到哪。
enum Sink {
    Local(std::fs::File),
    Remote {
        handle: Vec<u8>,
        at: u64,
        /// 在途的写请求有几个
        waiting: usize,
    },
}

/// 写完怎么就位。不管成没成，删的只是这次建的东西，目标原来就有的文件不删。
enum How {
    /// 写在这次新建的临时名里（[`part_path`]），写完再换上去：原来的文件到那时才被换掉，没写完、
    /// 出错都不动它。`existed`：目标原来就有；`keep`：来源没有权限位（Windows 上的文件）时照原来的
    /// 文件设
    Temp {
        temp: String,
        existed: bool,
        keep: Option<u32>,
    },
    /// 目标原来没有、旁边建不了临时名：直接新建的目标
    Fresh,
    /// 目标原来就有、又不能换一个上去（符号链接、旁边建不了临时名、换上去属主会变）：先收在这台
    /// 电脑的临时文件里，收齐了再原地写进目标（属主、链接不变）
    Spool(PathBuf),
}

impl End {
    fn open(pool: &Arc<Pool>, dial: &Dial, place: &Place, job: &Job) -> Result<End> {
        match &place.host {
            Some(host) => Ok(match pool.take(dial, host, job)?.0 {
                Line::Sftp(client) => End::Remote(Box::new(client)),
                Line::Plugin(drive) => End::Plugin(Box::new(drive)),
            }),
            None => Ok(End::Local),
        }
    }

    /// 连接断了：后面的也不用传了。
    fn lost(&self) -> bool {
        match self {
            End::Local => false,
            End::Remote(client) => client.broken,
            End::Plugin(drive) => drive.gone,
        }
    }

    fn close(self, pool: &Arc<Pool>, place: &Place) {
        let line = match self {
            End::Local => return,
            End::Remote(client) => Line::Sftp(*client),
            End::Plugin(drive) => Line::Plugin(*drive),
        };
        if let Some(host) = &place.host {
            pool.give(host, line);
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
            End::Plugin(drive) => drive.resolve(path),
        }
    }

    /// 文件或目录（符号链接看它指向的）；不存在是 None。
    fn stat(&mut self, path: &str) -> Result<Option<SftpEntry>> {
        match self {
            End::Local => Ok(local::stat(path)),
            End::Remote(client) => Ok(client
                .stat(path, true)?
                .map(|attrs| attrs.entry(String::new()))),
            End::Plugin(drive) => drive.stat(path),
        }
    }

    fn list(&mut self, path: &str) -> Result<Vec<SftpEntry>> {
        match self {
            End::Local => Ok(local::list(path)?.entries),
            End::Remote(client) => client.list(path),
            End::Plugin(drive) => drive.list(path),
        }
    }

    fn mkdir(&mut self, path: &str) -> Result<()> {
        match self {
            End::Local => local::mkdir(path),
            End::Remote(client) => client.mkdir(path),
            End::Plugin(drive) => drive.mkdir(path),
        }
    }

    fn read_open(&mut self, path: &str, size: u64, spool: &Path) -> Result<Reading> {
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
            End::Plugin(drive) => {
                let (file, spooled) = spool_file(spool)?;
                match drive.get(path, &spooled, size) {
                    Ok(getting) => Ok(Reading::Fetched {
                        file,
                        path: spooled,
                        getting,
                    }),
                    Err(err) => {
                        let _ = std::fs::remove_file(&spooled);
                        Err(err)
                    }
                }
            }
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
            (_, Reading::Fetched { file, getting, .. }) => loop {
                // 先看完没完再读：反过来的话，最后写的那几个字节会漏
                let finished = getting.finished();
                let mut buf = vec![0u8; 8 * BLOCK];
                let got = file.read(&mut buf).context(tr("读取文件失败"))?;
                if got > 0 {
                    buf.truncate(got);
                    return Ok(Some(buf));
                }
                if finished {
                    return getting.outcome().map(|()| None);
                }
                drive::pause()?;
            },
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
        if let Reading::Fetched {
            file,
            path,
            getting,
        } = reading
        {
            if let (End::Plugin(drive), false) = (&mut *self, getting.finished()) {
                drive.spoiled();
            }
            drop((getting, file));
            let _ = std::fs::remove_file(path);
            return;
        }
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

    /// 往 `path` 写文件（见 [`How`]）。默认先写到旁边新建的临时名里，写完再换上去：没写完、出错时
    /// 原来的文件不动，同时往同一处传的各写各的临时名。原来就有的文件换不了（符号链接、旁边建不了
    /// 临时名、换上去属主会变）时，先收在这台电脑的 `spool` 目录里，收齐了再原地写进去。
    fn write_open(&mut self, path: &str, spool: &Path) -> Result<Writing> {
        match self {
            End::Local => {
                let real = local::real(path);
                let before = std::fs::symlink_metadata(&real).ok();
                if before.as_ref().is_some_and(|meta| meta.is_dir()) {
                    bail!(tr("目标已存在同名目录"));
                }
                let link = before.as_ref().is_some_and(|meta| meta.is_symlink());
                if !link && let Some((file, temp)) = local::create_temp(path) {
                    let Some(meta) = &before else {
                        let how = How::Temp {
                            temp,
                            existed: false,
                            keep: None,
                        };
                        return Ok(Writing {
                            sink: Sink::Local(file),
                            how,
                        });
                    };
                    if local::same_owner(meta, &temp) {
                        let how = How::Temp {
                            temp,
                            existed: true,
                            keep: local::mode_of(meta),
                        };
                        return Ok(Writing {
                            sink: Sink::Local(file),
                            how,
                        });
                    }
                    drop(file);
                    let _ = std::fs::remove_file(local::real(&temp));
                }
                if before.is_some() {
                    return spool_open(spool);
                }
                let file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&real)
                    .with_context(|| tf!("无法写入 {path}", path = real))?;
                Ok(Writing {
                    sink: Sink::Local(file),
                    how: How::Fresh,
                })
            }
            End::Remote(client) => {
                let before = client.stat(path, false)?;
                if before.is_some_and(|attrs| attrs.is_dir()) {
                    bail!(tr("目标已存在同名目录"));
                }
                let link = before.is_some_and(|attrs| attrs.is_link());
                if !link && let Some((handle, temp)) = client.create_temp(path) {
                    let sink = Sink::Remote {
                        handle,
                        at: 0,
                        waiting: 0,
                    };
                    let Some(attrs) = before else {
                        let how = How::Temp {
                            temp,
                            existed: false,
                            keep: None,
                        };
                        return Ok(Writing { sink, how });
                    };
                    // 属主不一样（别人的文件，自己有写权限）：换上去就成了自己的，改成原地写
                    let ours = client.stat(&temp, false).ok().flatten();
                    let theirs = attrs.owner;
                    if theirs.is_none() || ours.and_then(|ours| ours.owner) == theirs {
                        let keep = attrs.mode.map(|mode| mode & 0o7777);
                        let how = How::Temp {
                            temp,
                            existed: true,
                            keep,
                        };
                        return Ok(Writing { sink, how });
                    }
                    let _ = self.seal(sink);
                    self.discard(&temp);
                }
                if before.is_some() {
                    return spool_open(spool);
                }
                let End::Remote(client) = self else {
                    bail!(tr("操作失败"));
                };
                let handle = client.open(path, OPEN_WRITE | OPEN_CREATE | OPEN_EXCL)?;
                Ok(Writing {
                    sink: Sink::Remote {
                        handle,
                        at: 0,
                        waiting: 0,
                    },
                    how: How::Fresh,
                })
            }
            End::Plugin(drive) => {
                drive.writable(path)?;
                spool_open(spool)
            }
        }
    }

    fn write(&mut self, writing: &mut Writing, data: &[u8]) -> Result<()> {
        self.write_sink(&mut writing.sink, data)
    }

    fn write_sink(&mut self, sink: &mut Sink, data: &[u8]) -> Result<()> {
        match (self, sink) {
            (_, Sink::Local(file)) => file.write_all(data).context(tr("写入文件失败")),
            (
                End::Remote(client),
                Sink::Remote {
                    handle,
                    at,
                    waiting,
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

    /// 写进去的落了盘：在途的写请求收完（有一个失败就是失败），关上。
    fn seal(&mut self, sink: Sink) -> Result<()> {
        match (self, sink) {
            (_, Sink::Local(file)) => {
                let synced = file.sync_all().context(tr("写入文件失败"));
                drop(file);
                synced
            }
            (
                End::Remote(client),
                Sink::Remote {
                    handle, waiting, ..
                },
            ) => {
                let mut outcome = Ok(());
                for _ in 0..waiting {
                    let (_, reply) = client.recv()?;
                    outcome = outcome.and(done(reply));
                }
                let closed = client.call(kind::CLOSE, Out::default().bytes(&handle));
                outcome.and(closed.and_then(done))
            }
            _ => bail!(tr("操作失败")),
        }
    }

    /// 删掉这次建的 `path`（临时名、新建的目标）；删不了不管。
    fn discard(&mut self, path: &str) {
        match self {
            End::Local => {
                let _ = std::fs::remove_file(local::real(path));
            }
            End::Remote(client) if !client.broken => {
                let _ = client.remove_file(path);
            }
            End::Remote(_) | End::Plugin(_) => {}
        }
    }

    /// 照来源设修改时间和权限（设不了不算错）。来源没有权限位时设成 `keep`。
    fn finish(&mut self, path: &str, from: &SftpEntry, keep: Option<u32>) {
        let mode = match from.mode {
            0 => keep.unwrap_or(0),
            mode => mode,
        };
        match self {
            End::Local => local::finish(path, from.mtime, mode),
            End::Remote(client) => {
                let mtime = from.mtime.min(u64::from(u32::MAX)) as u32;
                let attrs = Attrs {
                    mode: (mode != 0).then_some(mode & 0o777),
                    mtime: (from.mtime > 0).then_some(mtime),
                    ..Attrs::default()
                };
                if attrs != Attrs::default() {
                    let _ = client.set(path, &attrs);
                }
            }
            // 交给插件时一起说了
            End::Plugin(_) => {}
        }
    }

    /// 写好的临时文件 `temp` 换成 `path`。原来就有、又换不上去的（被别的程序占着、容器里单独挂载的
    /// 文件）：把内容原地写进去。
    fn replace(&mut self, temp: &str, path: &str, existed: bool) -> Result<()> {
        match self {
            End::Local => {
                let (from, to) = (local::real(temp), local::real(path));
                match std::fs::rename(&from, &to) {
                    Ok(()) => Ok(()),
                    Err(_) if existed => {
                        local::fill(&from, &to)?;
                        let _ = std::fs::remove_file(&from);
                        Ok(())
                    }
                    Err(err) => Err(err).with_context(|| tf!("无法写入 {path}", path = to)),
                }
            }
            End::Remote(client) => match client.swap(temp, path) {
                Ok(()) => Ok(()),
                Err(_) if existed && !client.broken => {
                    client.fill(temp, path)?;
                    let _ = client.remove_file(temp);
                    Ok(())
                }
                Err(err) => Err(err),
            },
            End::Plugin(_) => bail!(tr("操作失败")),
        }
    }

    /// 收在这台电脑上的 `spool` 原地写进 `path`。插件连的由插件写，照来源 `from` 设修改时间和权限，
    /// `moved` 是又写了几个字节。
    fn unspool(
        &mut self,
        spool: &Path,
        path: &str,
        from: &SftpEntry,
        moved: &mut dyn FnMut(u64),
    ) -> Result<()> {
        if let End::Plugin(drive) = self {
            return drive.put(path, spool, from, moved);
        }
        let mut source = std::fs::File::open(spool).context(tr("读取文件失败"))?;
        let mut sink = match self {
            End::Local => {
                let real = local::real(path);
                let file = std::fs::OpenOptions::new()
                    .write(true)
                    .truncate(true)
                    .open(&real)
                    .with_context(|| tf!("无法写入 {path}", path = real))?;
                Sink::Local(file)
            }
            End::Remote(client) => Sink::Remote {
                handle: client.open(path, OPEN_WRITE | OPEN_TRUNCATE)?,
                at: 0,
                waiting: 0,
            },
            End::Plugin(_) => bail!(tr("操作失败")),
        };
        let mut buf = vec![0u8; 8 * BLOCK];
        let pumped = loop {
            let got = match source.read(&mut buf) {
                Ok(got) => got,
                Err(err) => break Err(anyhow!(err).context(tr("读取文件失败"))),
            };
            if got == 0 {
                break Ok(());
            }
            if let Err(err) = self.write_sink(&mut sink, &buf[..got]) {
                break Err(err);
            }
        };
        let sealed = self.seal(sink);
        pumped.and(sealed)
    }

    /// 写完：落了盘，照来源设修改时间和权限，就位（见 [`How`]）。没成的只删这次建的，原来的文件
    /// 不删。`moved` 见 [`Self::unspool`]。
    fn write_close(
        &mut self,
        writing: Writing,
        path: &str,
        from: &SftpEntry,
        moved: &mut dyn FnMut(u64),
    ) -> Result<()> {
        let Writing { sink, how } = writing;
        let placed = self.seal(sink).and_then(|()| match &how {
            How::Temp {
                temp,
                existed,
                keep,
            } => {
                self.finish(temp, from, *keep);
                self.replace(temp, path, *existed)
            }
            How::Fresh => {
                self.finish(path, from, None);
                Ok(())
            }
            How::Spool(spool) => {
                self.unspool(spool, path, from, moved)?;
                self.finish(path, from, None);
                Ok(())
            }
        });
        match (&how, &placed) {
            (How::Temp { temp, .. }, Err(_)) => self.discard(temp),
            (How::Fresh, Err(_)) => self.discard(path),
            _ => {}
        }
        if let How::Spool(spool) = &how {
            let _ = std::fs::remove_file(spool);
        }
        placed
    }

    /// 没写完（出错、取消）：关上，删掉这次建的（临时名、新建的目标、收在这台电脑上的）；原来就有
    /// 的文件不动。
    fn write_abort(&mut self, writing: Writing, path: &str) {
        let Writing { sink, how } = writing;
        match (&mut *self, sink) {
            (_, Sink::Local(file)) => drop(file),
            (
                End::Remote(client),
                Sink::Remote {
                    handle, waiting, ..
                },
            ) if !client.broken => {
                let mut left = waiting;
                while left > 0 && client.recv().is_ok() {
                    left -= 1;
                }
                let _ = client.call(kind::CLOSE, Out::default().bytes(&handle));
            }
            _ => {}
        }
        match &how {
            How::Temp { temp, .. } => self.discard(temp),
            How::Fresh => self.discard(path),
            How::Spool(spool) => {
                let _ = std::fs::remove_file(spool);
            }
        }
    }
}

fn spool_open(dir: &Path) -> Result<Writing> {
    let (file, path) = spool_file(dir)?;
    Ok(Writing {
        sink: Sink::Local(file),
        how: How::Spool(path),
    })
}

/// 收在 `dir` 里的临时文件（见 [`How::Spool`]）：只有自己能读。
fn spool_file(dir: &Path) -> Result<(File, PathBuf)> {
    let dir = dir.join("spool");
    std::fs::create_dir_all(&dir).with_context(|| tf!("无法创建 {path}", path = dir.display()))?;
    let mut last = None;
    for _ in 0..4 {
        let path = dir.join(format!("{}.part", tag()));
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(file) => return Ok((file, path)),
            Err(err) => last = Some(err),
        }
    }
    let err = last.map_or_else(|| anyhow!(tr("操作失败")), anyhow::Error::from);
    Err(err.context(tf!("无法写入 {path}", path = dir.display())))
}

/// 要传的一项（相对来源的路径，目录在它里面的东西前面）。
struct Item {
    rel: String,
    entry: SftpEntry,
}

/// 目录里要传的全部：目录、文件，一层层往下。指向目录的符号链接不跟（可能绕回来），遇到了 `linked`
/// 记下。名字用不了的、打不开的目录记在 `unsent` 里。
fn walk(
    src: &mut End,
    (root, rel): (&str, &str),
    (items, linked, unsent): (&mut Vec<Item>, &mut bool, &mut Unsent),
    job: &Job,
) -> Result<()> {
    job.check()?;
    let dir = match rel.is_empty() {
        true => root.to_string(),
        false => join(root, rel),
    };
    let entries = match src.list(&dir) {
        Err(err) if !rel.is_empty() && !src.lost() => {
            unsent.add(rel, &format!("{err:#}"));
            return Ok(());
        }
        listed => listed?,
    };
    for entry in entries {
        let child = match rel.is_empty() {
            true => entry.name.clone(),
            false => join(rel, &entry.name),
        };
        if !unsent.name_ok(&child, &entry.name) {
            continue;
        }
        match (entry.dir, entry.link) {
            (true, true) => *linked = true,
            (true, false) => {
                items.push(Item {
                    rel: child.clone(),
                    entry,
                });
                walk(src, (root, &child), (items, linked, unsent), job)?;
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
    (entry, spool): (&SftpEntry, &Path),
    job: &Job,
    moved: &mut dyn FnMut(u64),
) -> Result<()> {
    // 一头是这台电脑的文件、一头是插件连的：插件直接读写它，不另收一份
    match (&mut *src, &mut *dst) {
        (End::Local, End::Plugin(drive)) => {
            return drive.put(to, Path::new(&local::real(from)), entry, moved);
        }
        (End::Plugin(drive), End::Local) => {
            let writing = dst.write_open(to, spool)?;
            let file = match &writing.how {
                How::Temp { temp, .. } => PathBuf::from(local::real(temp)),
                How::Fresh => PathBuf::from(local::real(to)),
                How::Spool(spool) => spool.clone(),
            };
            let got = (drive.get(from, &file, entry.size)).and_then(|getting| getting.wait(moved));
            return match got {
                Ok(()) => dst.write_close(writing, to, entry, &mut |_| {}),
                Err(err) => {
                    drive.spoiled();
                    dst.write_abort(writing, to);
                    Err(err)
                }
            };
        }
        _ => {}
    }
    let mut reading = src.read_open(from, entry.size, spool)?;
    let mut writing = match dst.write_open(to, spool) {
        Ok(writing) => writing,
        Err(err) => {
            src.read_close(reading);
            return Err(err);
        }
    };
    // 先收在这台电脑上、再交给插件的：收和交各算一半
    let twice = matches!(dst, End::Plugin(_));
    let (mut got, mut told) = (0, 0);
    let mut tell = |got: u64, sent: u64| {
        let now = if twice { (got + sent) / 2 } else { got };
        moved(now - told);
        told = now;
    };
    let pumped = (|| {
        while let Some(data) = src.read(&mut reading)? {
            job.check()?;
            dst.write(&mut writing, &data)?;
            got += data.len() as u64;
            tell(got, 0);
        }
        job.check()
    })();
    src.read_close(reading);
    match pumped {
        Ok(()) => {
            let mut sent = 0;
            dst.write_close(writing, to, entry, &mut |more| {
                sent += more;
                tell(got, sent);
            })
        }
        Err(err) => {
            dst.write_abort(writing, to);
            Err(err)
        }
    }
}

/// `sftp.copy`：把 `from` 传到 `to`（完整的目标路径）。文件，或者目录连同里面的全部内容。返回传了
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
    let outcome = copy_between(&mut src, &mut dst, (ask, dial), job, progress);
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
    (ask, dial): (&SftpCopy, &Dial),
    job: &Job,
    progress: &mut dyn FnMut(SftpProgress),
) -> Result<(u32, u64)> {
    let spool = dial.run.as_path();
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
    let (mut items, mut linked) = (Vec::new(), false);
    let mut unsent = Unsent::new(&to);
    if root.dir {
        let found = (&mut items, &mut linked, &mut unsent);
        walk(src, (&from, ""), found, job)?;
    }
    let total: u64 = match root.dir {
        true => (items.iter().filter(|item| !item.entry.dir))
            .map(|item| item.entry.size)
            .sum(),
        false => root.size,
    };
    let direct = std::cell::Cell::new(false);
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
                direct: direct.get(),
            });
        }
    };
    // 直传：目标已有的（要合并、覆盖）、目录里有指向目录的链接的（scp 会跟进去）、有传不了的照常中转
    if let (true, None, false, Some(from_host), Some(to_host), End::Remote(client)) = (
        ask.direct && matches!(src, End::Remote(_)) && unsent.is_empty(),
        &target,
        linked,
        &ask.from.host,
        &ask.to.host,
        &mut *dst,
    ) {
        direct.set(true);
        report("", 0, 0, true);
        let plan = direct::Plan {
            from: from_host,
            to: to_host,
            source: &from,
            target: &to,
            dir: root.dir,
            items: &items,
            total,
        };
        let sent = direct::send(dial, &plan, client, job, &mut |file, files, bytes| {
            report(file, files, bytes, false)
        })?;
        if let Some(sent) = sent {
            report("", sent.0, sent.1, true);
            return Ok(sent);
        }
        direct.set(false);
    }
    if root.dir && target.is_none() {
        dst.mkdir(&to)?;
    }
    let (mut files, mut bytes) = (0u32, 0u64);
    report("", 0, 0, true);
    if !root.dir {
        copy_file(
            (src, &from),
            (dst, &to),
            (&root, spool),
            job,
            &mut |moved| {
                bytes += moved;
                report("", 0, bytes, false);
            },
        )?;
        return Ok((1, bytes));
    }
    for item in &items {
        job.check()?;
        let (source, dest) = (join(&from, &item.rel), join(&to, &item.rel));
        if item.entry.dir {
            if unsent.within_closed(&item.rel) {
                continue;
            }
            // 合并进已有的目录
            let made = match dst.stat(&dest) {
                Ok(Some(there)) if there.dir => Ok(()),
                Ok(Some(_)) => Err(anyhow!(tr("目标已存在同名文件"))),
                Ok(None) => dst.mkdir(&dest),
                Err(err) => Err(err),
            };
            if let Err(err) = made {
                if dst.lost() {
                    return Err(err);
                }
                unsent.close(&item.rel, &format!("{err:#}"));
            }
            continue;
        }
        if !unsent.begin(&item.rel) {
            continue;
        }
        let copied = copy_file(
            (src, &source),
            (dst, &dest),
            (&item.entry, spool),
            job,
            &mut |moved| {
                bytes += moved;
                report(&item.rel, files, bytes, false);
            },
        );
        if let Err(err) = copied {
            job.check()?;
            // 断了、这台电脑的盘满了：后面的也传不了
            let full = (err.chain()).any(|cause| {
                (cause.downcast_ref::<std::io::Error>())
                    .is_some_and(|err| err.kind() == std::io::ErrorKind::StorageFull)
            });
            if full || src.lost() || dst.lost() {
                return Err(err);
            }
            unsent.add(&item.rel, &format!("{err:#}"));
            continue;
        }
        files += 1;
        report(&item.rel, files, bytes, true);
    }
    unsent.outcome(files, bytes)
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
        let Some((mut end, flow)) = self.live.locked().take() else {
            return Ok(());
        };
        let outcome = match (flow, from) {
            (Flow::Reading(reading), _) => {
                end.read_close(reading);
                Ok(())
            }
            (Flow::Writing(writing), Some(from)) => {
                end.write_close(writing, &self.path, from, &mut |_| {})
            }
            (Flow::Writing(writing), None) => {
                end.write_abort(writing, &self.path);
                Ok(())
            }
        };
        end.close(pool, &self.place);
        outcome
    }
}

/// `sftp.open`：打开一个文件，之后一块块读（[`read`]）或者写（[`write`]），最后 [`close`]。两头不在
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
            let writing = end.write_open(&path, &dial.run)?;
            return Ok((path, Flow::Writing(writing), None));
        }
        let entry = end.stat(&path)?.context(tr("文件或目录不存在"))?;
        if entry.dir {
            bail!(tr("操作失败"));
        }
        let reading = end.read_open(&path, entry.size, &dial.run)?;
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
    pool.opened.locked().insert(handle, file);
    // 这当口客户端断开了：不留
    if pool.closed.load(Ordering::Relaxed) {
        pool.abandon();
        bail!(tr("连接已断开"));
    }
    Ok((handle, entry))
}

/// `sftp.read`：接着读一块；读完了是空的。
pub fn read(pool: &Pool, handle: u64) -> Result<Vec<u8>> {
    let file = pool.file(handle)?;
    let mut live = file.live.locked();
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

/// `sftp.write`：接着写一块。
pub fn write(pool: &Pool, handle: u64, data: &[u8]) -> Result<()> {
    let file = pool.file(handle)?;
    let mut live = file.live.locked();
    let Some((end, Flow::Writing(writing))) = live.as_mut() else {
        bail!(tr("操作失败"));
    };
    end.write(writing, data)
}

/// `sftp.close`：见 [`Opened::close`]。
pub fn close(pool: &Arc<Pool>, handle: u64, from: Option<&SftpEntry>) -> Result<()> {
    let file = pool.opened.locked().remove(&handle);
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
        assert_eq!(attrs.owner, Some((1000, 1000)));
        let out = Out::default().attrs(&Attrs {
            mode: Some(0o644),
            mtime: Some(9),
            ..Attrs::default()
        });
        let back = In(&out.0).attrs().unwrap();
        assert_eq!(
            (back.mode, back.mtime, back.size),
            (Some(0o644), Some(9), None)
        );
        // 截断的包是错误，不是崩溃
        assert!(In(&[0, 0, 0, 1, 0]).attrs().is_err());
    }

    /// `dir` 里 `name` 的临时名（[`part_path`]）有几个。
    fn parts(dir: &std::path::Path, name: &str) -> usize {
        let prefix = format!("{name}.");
        (std::fs::read_dir(dir).unwrap().flatten())
            .filter(|item| {
                let item = item.file_name().to_string_lossy().into_owned();
                item.starts_with(&prefix) && item.ends_with(".kuaipart")
            })
            .count()
    }

    #[test]
    fn 名字带分隔符_点点_控制字符的不当成目录里的一项() {
        use fr_core::protocol::{sftp_listable, sftp_name_ok};
        for bad in ["", ".", "..", "a/b", "../x", "a\0b"] {
            assert!(!sftp_listable(bad), "{bad:?}");
            assert!(!sftp_name_ok(bad), "{bad:?}");
        }
        // 列得出来（Linux 上合法），但拼到 Windows 的目录下面会走出去：不传
        for odd in ["..\\x", "a\\b", "a\nb"] {
            assert!(!sftp_name_ok(odd), "{odd:?}");
        }
        assert!(sftp_listable("..\\x"));
        for good in ["a.txt", ".bashrc", "日志 2024-01-01T10:00", "a..b"] {
            assert!(sftp_name_ok(good), "{good:?}");
        }
    }

    #[test]
    fn 自己传给自己_内容不变() {
        let dir = std::env::temp_dir().join(format!("kuai-sftp-self-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("d")).unwrap();
        std::fs::write(dir.join("d/a.txt"), b"hello").unwrap();
        std::fs::write(dir.join("one.txt"), b"one").unwrap();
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
            run: dir.join("run"),
            native: Default::default(),
        };
        let job = Job::default();
        for (from, to) in [("one.txt", "one.txt"), ("d", "d")] {
            let ask = SftpCopy {
                from: place(from),
                to: place(to),
                overwrite: true,
                ..SftpCopy::default()
            };
            copy(&pool, &dial, &ask, &job, &mut |_| {}).unwrap();
        }
        assert_eq!(std::fs::read(dir.join("one.txt")).unwrap(), b"one");
        assert_eq!(std::fs::read(dir.join("d/a.txt")).unwrap(), b"hello");
        assert_eq!(parts(&dir, "one.txt") + parts(&dir.join("d"), "a.txt"), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn 覆盖符号链接_链接不变_没写完时它指向的文件不动() {
        let dir = std::env::temp_dir().join(format!("kuai-sftp-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("real.txt"), b"old").unwrap();
        std::os::unix::fs::symlink(dir.join("real.txt"), dir.join("link.txt")).unwrap();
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
            run: dir.join("run"),
            native: Default::default(),
        };
        let from = SftpEntry::default();
        let (half, _) = open(&pool, &dial, &place("link.txt"), true).unwrap();
        write(&pool, half, b"new").unwrap();
        close(&pool, half, None).unwrap();
        assert_eq!(std::fs::read(dir.join("real.txt")).unwrap(), b"old");
        let (full, _) = open(&pool, &dial, &place("link.txt"), true).unwrap();
        write(&pool, full, b"new").unwrap();
        close(&pool, full, Some(&from)).unwrap();
        assert!(
            std::fs::symlink_metadata(dir.join("link.txt"))
                .unwrap()
                .is_symlink()
        );
        assert_eq!(std::fs::read(dir.join("real.txt")).unwrap(), b"new");
        // 收在这台电脑上的临时文件不留
        let spooled = std::fs::read_dir(dir.join("run/spool")).unwrap().count();
        assert_eq!(spooled, 0);
        let _ = std::fs::remove_dir_all(&dir);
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

    /// 系统带的 sftp-server，不经 ssh 直接连上；没装是 None。
    fn server(run: &Path) -> Option<Client> {
        let known = [
            "/usr/lib/openssh/sftp-server",
            "/usr/libexec/openssh/sftp-server",
            "C:/Windows/System32/OpenSSH/sftp-server.exe",
        ];
        let program = known.into_iter().find(|path| Path::new(path).exists())?;
        let mut cmd = std::process::Command::new(program);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        ssh::no_window(&mut cmd);
        let (tree, pipes) = Tree::spawn(&mut cmd).unwrap();
        let mut client = Client {
            tree,
            stdin: pipes.stdin.unwrap(),
            stdout: BufReader::new(pipes.stdout.unwrap()),
            next: 1,
            log: run.join("none.log"),
            tags: Vec::new(),
            posix_rename: false,
            early: HashMap::new(),
            broken: false,
            sig: String::new(),
        };
        client.greet().unwrap();
        Some(client)
    }

    /// 目录里有传不了的：别的照样到，最后写明是哪几个。
    #[test]
    fn 传目录_一个传不了的不挡别的() {
        let dir = std::env::temp_dir().join(format!("kuai-sftp-skip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src/d")).unwrap();
        std::fs::create_dir_all(dir.join("run")).unwrap();
        for name in ["a.txt", "d/c.txt", "z.txt"] {
            std::fs::write(dir.join("src").join(name), name).unwrap();
        }
        // 打不开的：断了的链接；Windows 上建链接要权限，用别的程序独占着的
        #[cfg(unix)]
        std::os::unix::fs::symlink("nowhere", dir.join("src/b.txt")).unwrap();
        #[cfg(windows)]
        let _held = {
            use std::os::windows::fs::OpenOptionsExt as _;
            let mut open = std::fs::OpenOptions::new();
            (open.write(true).create(true).share_mode(0))
                .open(dir.join("src/b.txt"))
                .unwrap()
        };
        // 目标那里有个同名的文件，目录建不成
        std::fs::create_dir_all(dir.join("dst")).unwrap();
        std::fs::write(dir.join("dst/d"), b"file").unwrap();
        let root = crate::dirs::shown(&dir.to_string_lossy());
        let dial = Dial {
            store: Store::default(),
            secrets: BTreeMap::new(),
            conn: 1,
            env: Vec::new(),
            helper: PathBuf::from("kuaid"),
            run: dir.join("run"),
            native: Default::default(),
        };
        let place = |path: &str| Place {
            host: None,
            path: join(&root, path),
        };
        let ask = SftpCopy {
            from: place("src"),
            to: place("dst"),
            overwrite: true,
            ..SftpCopy::default()
        };
        let mut ends = vec![End::Local];
        ends.extend(server(&dir).map(|client| End::Remote(Box::new(client))));
        for mut src in ends {
            let sent = copy_between(
                &mut src,
                &mut End::Local,
                (&ask, &dial),
                &Job::default(),
                &mut |_| {},
            );
            let said = format!("{:#}", sent.unwrap_err());
            assert!(
                said.starts_with("3 项未传输，其余 2 个文件已传输"),
                "{said}"
            );
            assert!(
                said.contains("b.txt（") && said.contains("d/c.txt（"),
                "{said}"
            );
            for name in ["a.txt", "z.txt"] {
                let path = dir.join("dst").join(name);
                assert_eq!(std::fs::read_to_string(&path).unwrap(), name);
                std::fs::remove_file(path).unwrap();
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 目录里指向文件的链接：传的是它指向的全部内容，不是链接自己那几个字节。
    #[cfg(unix)]
    #[test]
    fn 从主机传目录_链接照它指向的传() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("kuai-sftp-real-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let body = vec![b'x'; 100_000];
        std::fs::write(dir.join("real.conf"), &body).unwrap();
        let mode = |mode| std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(dir.join("real.conf"), mode(0o640)).unwrap();
        std::os::unix::fs::symlink("../real.conf", dir.join("src/on.conf")).unwrap();
        let Some(client) = server(&dir) else { return };
        let dial = Dial {
            store: Store::default(),
            secrets: BTreeMap::new(),
            conn: 1,
            env: Vec::new(),
            helper: PathBuf::from("kuaid"),
            run: dir.clone(),
            native: Default::default(),
        };
        let place = |path: &str| Place {
            host: None,
            path: dir.join(path).to_string_lossy().into_owned(),
        };
        let ask = SftpCopy {
            from: place("src"),
            to: place("dst"),
            ..SftpCopy::default()
        };
        let (mut src, mut dst) = (End::Remote(Box::new(client)), End::Local);
        let asked = (&ask, &dial);
        let sent = copy_between(&mut src, &mut dst, asked, &Job::default(), &mut |_| {});
        assert_eq!(sent.unwrap(), (1, 100_000));
        assert_eq!(std::fs::read(dir.join("dst/on.conf")).unwrap(), body);
        let got = std::fs::metadata(dir.join("dst/on.conf")).unwrap();
        assert_eq!(got.permissions().mode() & 0o777, 0o640);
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
            native: Default::default(),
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
            ..SftpCopy::default()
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
        assert!(!dir.join("half.bin").exists() && parts(&dir, "half.bin") == 1);
        close(&pool, half, None).unwrap();
        assert!(!dir.join("half.bin").exists() && parts(&dir, "half.bin") == 0);
        let (fresh, _) = open(&pool, &dial, &place("fresh.bin"), true).unwrap();
        write(&pool, fresh, b"abc").unwrap();
        close(&pool, fresh, Some(&entry)).unwrap();
        assert_eq!(std::fs::read(dir.join("fresh.bin")).unwrap(), b"abc");
        assert_eq!(parts(&dir, "fresh.bin"), 0);
        // 已经有的文件也先写在临时名里：没写完、取消时原来的不动，写完才换上去
        let (again, _) = open(&pool, &dial, &place("fresh.bin"), true).unwrap();
        write(&pool, again, b"xy").unwrap();
        assert_eq!(std::fs::read(dir.join("fresh.bin")).unwrap(), b"abc");
        close(&pool, again, None).unwrap();
        assert_eq!(std::fs::read(dir.join("fresh.bin")).unwrap(), b"abc");
        assert_eq!(parts(&dir, "fresh.bin"), 0);
        let (again, _) = open(&pool, &dial, &place("fresh.bin"), true).unwrap();
        write(&pool, again, b"xy").unwrap();
        close(&pool, again, Some(&entry)).unwrap();
        assert_eq!(std::fs::read(dir.join("fresh.bin")).unwrap(), b"xy");
        assert_eq!(parts(&dir, "fresh.bin"), 0);
        // 同时往同一处传：各写各的临时名，不互相破坏
        let (one, _) = open(&pool, &dial, &place("both.bin"), true).unwrap();
        let (two, _) = open(&pool, &dial, &place("both.bin"), true).unwrap();
        write(&pool, one, b"first").unwrap();
        write(&pool, two, b"second").unwrap();
        assert_eq!(parts(&dir, "both.bin"), 2);
        close(&pool, one, Some(&entry)).unwrap();
        assert_eq!(std::fs::read(dir.join("both.bin")).unwrap(), b"first");
        close(&pool, two, Some(&entry)).unwrap();
        assert_eq!(std::fs::read(dir.join("both.bin")).unwrap(), b"second");
        assert_eq!(parts(&dir, "both.bin"), 0);
        // 关上以后不能再读；目录打不开
        assert!(read(&pool, reader).is_err());
        assert!(open(&pool, &dial, &place("src"), false).is_err());
        // 客户端断开：没关的当没传完
        let (left, _) = open(&pool, &dial, &place("left.bin"), true).unwrap();
        write(&pool, left, b"abc").unwrap();
        pool.close();
        for _ in 0..100 {
            if parts(&dir, "left.bin") == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(parts(&dir, "left.bin") == 0 && !dir.join("left.bin").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
