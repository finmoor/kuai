//! 插件连的主机的「文件」：`files.*` 交给插件做，接成和 SFTP 一样的一头。
//!
//! 一条连接（`connect.open` 的 `files` 视图）同一时间只做一件事，和 SFTP 的一样由 [`super::Pool`] 留着
//! 复用，丢掉就关。文件的内容不经协议走：插件直接读写这台电脑上的文件。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use fr_core::i18n::tr;
use fr_core::protocol::{AskForm, SftpEntry, sftp_listable};
use fr_core::store::Host;
use fr_plugin::proto::{
    Can, FileEntry, FilesAt, FilesChmod, FilesGet, FilesListed, FilesPut, FilesRemove, FilesRename,
};
use fr_plugin::rpc::RpcError;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::{Dial, join};
use crate::native::caller::{self, Caller, Person, Progress};
use crate::native::connects::Open;

/// 收在这台电脑上的，收完盘上至少还剩这么多
const SPARE: u64 = 64 << 20;
/// 隔这么久看一眼传到哪了
const LOOK: Duration = Duration::from_millis(50);
/// JSON 里的整数各家都认得的最大一个
const MOST: u64 = (1 << 53) - 1;

pub struct Drive {
    open: Arc<Open>,
    /// 从哪个目录看起
    root: String,
    can: Vec<Can>,
    /// 插件没了、停在半路上：不再留着复用
    pub broken: bool,
    /// 插件没了
    pub gone: bool,
    /// 同 [`super::Client::sig`]
    pub sig: String,
}

impl Drive {
    pub fn connect(dial: &Dial, host: &Host) -> Result<Drive> {
        let sig = super::super::route_sig(&dial.store, &host.id);
        let secrets = dial.secrets.get(&host.id).map(String::as_str);
        let ready = super::super::plugged::dial_with(&dial.native, host, secrets)?;
        let (open, files) = dial.native.open_files(&ready)?;
        Ok(Drive {
            open: Arc::new(open),
            root: match files.root.trim_end_matches('/') {
                "" => "/".into(),
                root => root.into(),
            },
            can: files.can,
            broken: false,
            gone: false,
            sig,
        })
    }

    /// 能做哪几样。
    pub fn can(&self) -> &[Can] {
        &self.can
    }

    fn may(&self, what: Can) -> Result<()> {
        match self.can.contains(&what) {
            true => Ok(()),
            false => bail!(tr("主机不支持此操作")),
        }
    }

    fn call<T: DeserializeOwned>(&mut self, method: &str, params: impl Serialize) -> Result<T> {
        let done = self.open.call(method, params, || 0);
        done.map_err(|err| self.failed(err))
    }

    fn failed(&mut self, err: RpcError) -> anyhow::Error {
        self.gone |= err.is(RpcError::CLOSED) || err.is(RpcError::STALE);
        // 停在半路上的，插件那边的连接还不知道收拾好没有
        self.broken |= self.gone || err.is(RpcError::CANCELLED) || err.is(RpcError::TIMEOUT);
        said(&self.open, err)
    }

    fn at(&self, path: &str) -> FilesAt {
        FilesAt {
            key: self.open.key().to_string(),
            path: path.to_string(),
        }
    }

    /// 规范化的绝对路径。空的、`~` 是插件给的那个目录。
    pub fn resolve(&self, path: &str) -> Result<String> {
        let whole = match path.trim() {
            "" | "~" => self.root.clone(),
            path => match path.strip_prefix("~/") {
                Some(rest) => join(&self.root, rest),
                None if path.starts_with('/') => path.to_string(),
                None => join(&self.root, path),
            },
        };
        let mut parts: Vec<&str> = Vec::new();
        for part in whole.split('/') {
            match part {
                "" | "." => {}
                ".." => drop(parts.pop()),
                part if part.chars().any(char::is_control) => bail!(tr("名称无效")),
                part => parts.push(part),
            }
        }
        Ok(format!("/{}", parts.join("/")))
    }

    /// 一个文件或目录（符号链接看它指向的）；不存在是 None。
    pub fn stat(&mut self, path: &str) -> Result<Option<SftpEntry>> {
        if path == "/" {
            return Ok(Some(SftpEntry {
                dir: true,
                ..SftpEntry::default()
            }));
        }
        let ask = self.at(path);
        match self.open.call::<FileEntry>("files.stat", ask, || 0) {
            Ok(found) => Ok(Some(entry(found))),
            Err(err) if err.is(RpcError::MISSING) => Ok(None),
            Err(err) => Err(self.failed(err)),
        }
    }

    pub fn list(&mut self, path: &str) -> Result<Vec<SftpEntry>> {
        let ask = self.at(path);
        let listed: FilesListed = self.call("files.list", ask)?;
        Ok((listed.entries.into_iter().map(entry))
            .filter(|one| sftp_listable(&one.name))
            .collect())
    }

    pub fn mkdir(&mut self, path: &str) -> Result<()> {
        self.may(Can::Mkdir)?;
        let ask = self.at(path);
        self.call::<Value>("files.mkdir", ask).map(drop)
    }

    /// 删掉文件，或者目录连同里面的全部内容。
    pub fn remove(&mut self, path: &str) -> Result<()> {
        self.may(Can::Remove)?;
        let ask = FilesRemove {
            key: self.open.key().to_string(),
            path: path.to_string(),
            by: Default::default(),
        };
        self.call::<Value>("files.remove", ask).map(drop)
    }

    /// 改名、移动。`replace`：目标已有文件时换掉它。
    pub fn rename(&mut self, from: &str, to: &str, replace: bool) -> Result<()> {
        self.may(Can::Rename)?;
        if !replace && self.stat(to)?.is_some() {
            bail!(tr("目标已存在"));
        }
        let ask = FilesRename {
            key: self.open.key().to_string(),
            path: from.to_string(),
            to: to.to_string(),
            replace,
        };
        self.call::<Value>("files.rename", ask).map(drop)
    }

    pub fn chmod(&mut self, path: &str, mode: u32) -> Result<()> {
        self.may(Can::Chmod)?;
        let ask = FilesChmod {
            key: self.open.key().to_string(),
            path: path.to_string(),
            mode: mode & 0o7777,
        };
        self.call::<Value>("files.chmod", ask).map(drop)
    }

    /// 能不能写到 `path`：在传内容之前看。
    pub fn writable(&mut self, path: &str) -> Result<()> {
        self.may(Can::Write)?;
        match self.stat(path)? {
            Some(there) if there.dir => bail!(tr("目标已存在同名目录")),
            _ => Ok(()),
        }
    }

    /// 请插件把 `path` 的内容（`size` 字节）写进这台电脑上的 `to`（建好了的空文件），在后台写。
    pub fn get(&mut self, path: &str, to: &Path, size: u64) -> Result<Getting> {
        let dir = to.parent().unwrap_or(to).to_string_lossy().into_owned();
        let room = fr_core::files::space(&dir).map_or(MOST, |space| space.free);
        let room = room.saturating_sub(SPARE).min(MOST);
        if size > room {
            bail!(tr("主机磁盘空间不足"));
        }
        let ask = FilesGet {
            key: self.open.key().to_string(),
            path: path.to_string(),
            to: to.to_string_lossy().into_owned(),
            // 读着读着变长的（日志）也读到头；盘上放不下才停
            limit: room,
        };
        let stop = Arc::new(AtomicBool::new(false));
        let caller = match caller::current() {
            Some(caller) => Caller {
                stopped: stop.clone(),
                ..caller.silent()
            },
            None => Caller::nobody(stop.clone()),
        };
        let (open, target) = (self.open.clone(), to.to_path_buf());
        let thread = std::thread::spawn(move || {
            let _caller = caller::scoped(Some(caller));
            open.call::<Value>("files.get", ask, || len(&target))
        });
        Ok(Getting {
            open: self.open.clone(),
            to: to.to_path_buf(),
            room,
            stop,
            thread: Some(thread),
        })
    }

    /// 请插件把这台电脑上的 `from` 写到 `path`，照 `entry` 设修改时间和权限（来源没有权限位的，照
    /// 原来的文件）。`moved`：又写了几个字节。
    pub fn put(
        &mut self,
        path: &str,
        from: &Path,
        entry: &SftpEntry,
        moved: &mut dyn FnMut(u64),
    ) -> Result<()> {
        self.may(Can::Write)?;
        let before = self.stat(path)?;
        if before.as_ref().is_some_and(|there| there.dir) {
            bail!(tr("目标已存在同名目录"));
        }
        let mode = match (entry.mode, &before) {
            (0, Some(there)) => there.mode,
            (mode, _) => mode,
        };
        let size = len(from);
        let ask = FilesPut {
            key: self.open.key().to_string(),
            path: path.to_string(),
            from: from.to_string_lossy().into_owned(),
            replace: before.is_some(),
            mtime: entry.mtime * 1000,
            mode: mode & 0o777,
            by: Default::default(),
        };
        let sent = Arc::new(Sent::default());
        let caller = Caller {
            client: caller::current().and_then(|caller| caller.client),
            stopped: caller::current().map_or_else(Arc::default, |caller| caller.stopped),
            person: sent.clone(),
        };
        let open = self.open.clone();
        let done = std::thread::scope(|scope| {
            let putting = scope.spawn(move || {
                let _caller = caller::scoped(Some(caller));
                open.call::<Value>("files.put", ask, || 0)
            });
            let mut seen = 0;
            while !putting.is_finished() {
                std::thread::sleep(LOOK);
                // 断了重来的会从头报：等它超过报过的
                let now = sent.0.load(Ordering::Relaxed).min(size);
                if now > seen {
                    moved(now - seen);
                    seen = now;
                }
            }
            let done = putting.join();
            if matches!(done, Ok(Ok(_))) {
                moved(size - seen);
            }
            done
        });
        match done {
            Ok(done) => done.map(drop).map_err(|err| self.failed(err)),
            Err(_) => bail!(tr("操作失败")),
        }
    }

    /// 叫停了、没成的一次 [`Getting`]：插件那边的连接不知道收拾好没有。
    pub fn spoiled(&mut self) {
        self.broken = true;
    }
}

/// 插件报的写了几个字节。不问人。
#[derive(Default)]
struct Sent(AtomicU64);

impl Person for Sent {
    fn ask(&self, _: AskForm) -> Option<String> {
        None
    }

    fn progress(&self, progress: &Progress) {
        self.0.store(progress.done, Ordering::Relaxed);
    }
}

/// 插件正在往这台电脑上的一个文件里写；丢掉就叫停。
pub struct Getting {
    open: Arc<Open>,
    to: PathBuf,
    /// 盘上最多放得下这么多
    room: u64,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<Result<Value, RpcError>>>,
}

impl Drop for Getting {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Getting {
    /// 写完了，或者没写成。
    pub fn finished(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// 写完了的：成没成。
    pub fn outcome(&mut self) -> Result<()> {
        let Some(thread) = self.thread.take() else {
            return Ok(());
        };
        match thread.join() {
            Ok(Ok(_)) if len(&self.to) >= self.room => bail!(tr("主机磁盘空间不足")),
            Ok(Ok(_)) => Ok(()),
            Ok(Err(err)) => Err(said(&self.open, err)),
            Err(_) => bail!(tr("操作失败")),
        }
    }

    /// 等它写完。`moved`：又写了几个字节。
    pub fn wait(mut self, moved: &mut dyn FnMut(u64)) -> Result<()> {
        let mut seen = 0;
        loop {
            let finished = self.finished();
            let now = len(&self.to);
            if now > seen {
                moved(now - seen);
                seen = now;
            }
            if finished {
                return self.outcome();
            }
            pause()?;
        }
    }
}

/// 歇一下再看；发起的人不等了就到此为止。
pub fn pause() -> Result<()> {
    if caller::current().is_some_and(|caller| caller.stopped()) {
        bail!(tr("已取消"));
    }
    std::thread::sleep(LOOK);
    Ok(())
}

fn len(file: &Path) -> u64 {
    std::fs::metadata(file).map_or(0, |meta| meta.len())
}

fn entry(found: FileEntry) -> SftpEntry {
    SftpEntry {
        name: found.name,
        dir: found.dir,
        link: found.link,
        size: if found.dir { 0 } else { found.size },
        mtime: found.mtime / 1000,
        mode: found.mode & 0o7777,
    }
}

/// 插件报的错写成给人看的，和 SFTP 的一个说法。
fn said(open: &Open, err: RpcError) -> anyhow::Error {
    match err.code {
        RpcError::MISSING => anyhow!(tr("文件或目录不存在")),
        RpcError::DENIED => anyhow!(tr("权限不足")),
        RpcError::EXISTS => anyhow!(tr("目标已存在")),
        RpcError::UNSUPPORTED | RpcError::METHOD_NOT_FOUND => anyhow!(tr("主机不支持此操作")),
        RpcError::CANCELLED => anyhow!(tr("已取消")),
        RpcError::CLOSED => anyhow!(tr("连接已断开")),
        RpcError::TIMEOUT => anyhow!(tr("主机响应超时")),
        _ => open.failed(err),
    }
}
