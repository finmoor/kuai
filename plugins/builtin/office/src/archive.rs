//! 压缩包当目录看（zip、tar、tar.gz、tgz）：打开时把里面有什么读成一棵树，列目录、问情况都照它答；要读哪个文件
//! 才解哪个，边解边写，不整个读进内存。
//!
//! - [`tree`]：有什么、链接指向哪
//! - [`zip`]、[`tar`]：各一种格式

mod tar;
#[cfg(test)]
mod tests;
mod tree;
mod zip;

use std::collections::HashMap;
use std::fs::File;
use std::io::{ErrorKind, Read, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use flate2::Crc;
use fr_plugin::proto::{
    FileEntry, FilesAt, FilesClose, FilesGet, FilesListed, FilesOpen, FilesOpened, HostProgress,
    Initialize, Initialized,
};
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::{Agent, Host, Reply, cancelled};
use tree::{Id, Kind, Tree};

/// 一个文件的内容怎么取。
enum Body {
    Zip(zip::Packed),
    Tar(tar::Place),
}

impl Body {
    /// 另占多少内存。
    fn heavy(&self) -> usize {
        match self {
            Body::Zip(_) => 0,
            Body::Tar(place) => place.heavy(),
        }
    }
}

/// 解过去多少字节了、一共要解多少。
type Passed<'a> = &'a dyn Fn(u64, u64);

struct Opened {
    source: PathBuf,
    tree: Tree,
}

/// 插件 `archive`。
#[derive(Default)]
pub struct Archive {
    host: OnceLock<Host>,
    /// 开着的：kuaid 起的 `key` → 哪一个
    opened: Mutex<HashMap<String, Arc<Opened>>>,
}

fn missing() -> RpcError {
    RpcError::new(RpcError::MISSING, "不存在").en("Not found")
}

/// 系统、解压报的错写成给人看的。
fn said(err: std::io::Error) -> RpcError {
    // 系统的错都带着编号；没有的是解压报的
    match (err.kind(), err.raw_os_error()) {
        (_, None) => RpcError::new(RpcError::BROKEN, err.to_string()),
        (ErrorKind::PermissionDenied, _) => {
            RpcError::new(RpcError::DENIED, "没有权限").en("Permission denied")
        }
        (ErrorKind::NotFound, _) => missing(),
        _ => RpcError::other(err.to_string()),
    }
}

/// 尽量读满 `buffer`，回读到了多少。
fn fill(input: &mut impl Read, buffer: &mut [u8]) -> std::io::Result<usize> {
    let mut read = 0;
    while read < buffer.len() {
        match input.read(&mut buffer[read..]) {
            Ok(0) => break,
            Ok(more) => read += more,
            Err(err) if err.kind() == ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
    Ok(read)
}

/// 小端的数，最多 8 个字节。
fn le(bytes: &[u8]) -> u64 {
    (bytes.iter().rev()).fold(0, |all, byte| (all << 8) | u64::from(*byte))
}

/// 读成一棵树。照内容认，不看扩展名：叫 .tar 的多半也有压过的。
fn index(source: &Path) -> Reply<Tree> {
    let mut head = [0; 512];
    let mut file = File::open(source).map_err(said)?;
    fill(&mut file, &mut head).map_err(said)?;
    // 先看是不是 tar 再看末尾：最后一个文件是 zip 的 tar，末尾也有 zip 的目录
    match zip::is(&head) || (!tar::is(&head) && zip::ends(&mut file)?) {
        true => zip::index(source),
        false => tar::index(source),
    }
}

/// 取一个文件的内容。
fn read(source: &Path, (size, body): (u64, &Body), passed: Passed) -> Reply<Box<dyn Read>> {
    match body {
        Body::Zip(packed) => zip::read(source, packed),
        Body::Tar(place) => tar::read(source, place, size, passed),
    }
}

/// 一项写成协议的样子。链接照它指向的写；指向的不在压缩包里的当成空文件。
fn entry(tree: &Tree, id: Id) -> FileEntry {
    let node = tree.node(id);
    let real = tree.real(id).map(|id| tree.node(id));
    let told = real.unwrap_or(node);
    FileEntry {
        name: node.name.clone(),
        dir: real.is_some_and(|real| matches!(real.kind, Kind::Dir(_))),
        link: matches!(node.kind, Kind::Link { hard: false, .. }),
        size: match told.kind {
            Kind::File { size, .. } => size,
            _ => 0,
        },
        mtime: told.mtime,
        mode: told.mode,
    }
}

impl Archive {
    fn opened(&self) -> MutexGuard<'_, HashMap<String, Arc<Opened>>> {
        self.opened.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn at(&self, key: &str) -> Reply<Arc<Opened>> {
        let found = self.opened().get(key).cloned();
        found.ok_or_else(|| RpcError::stale("压缩包没有打开").en("The archive is not open"))
    }
}

/// 把压缩包 `source` 整个解到目录 `into`（已经建好的）：有链接的、解开超过 `most` 字节的不要。kuaid 装网站上的技能用。
pub fn unpack(source: &Path, into: &Path, most: u64) -> Reply<()> {
    let tree = index(source)?;
    let mut left = most;
    let mut dirs = vec![(tree::ROOT, into.to_path_buf())];
    while let Some((id, at)) = dirs.pop() {
        let Kind::Dir(children) = &tree.node(id).kind else {
            continue;
        };
        for child in children.values() {
            let node = tree.node(*child);
            let to = at.join(&node.name);
            match &node.kind {
                Kind::Dir(_) => {
                    std::fs::create_dir_all(&to).map_err(said)?;
                    dirs.push((*child, to));
                }
                Kind::Link { .. } => {
                    let why = format!("压缩包中包含链接：{}", node.name);
                    let en = format!("The archive contains a link: {}", node.name);
                    return Err(RpcError::new(RpcError::BROKEN, why).en(en));
                }
                Kind::File { size, body } => {
                    let mut input = read(source, (*size, body), &|_, _| {})?.take(left + 1);
                    let mut out = File::create(&to).map_err(said)?;
                    let written = std::io::copy(&mut input, &mut out).map_err(said)?;
                    left = (left.checked_sub(written)).ok_or_else(|| {
                        RpcError::new(RpcError::BROKEN, "内容过大").en("The content is too large")
                    })?;
                    if written < *size {
                        return Err(RpcError::new(RpcError::BROKEN, "内容不全")
                            .en("The content is incomplete"));
                    }
                }
            }
        }
    }
    Ok(())
}

impl Agent for Archive {
    fn initialize(&self, _: Initialize, host: Host) -> Initialized {
        let _ = self.host.set(host);
        Initialized {
            protocol: fr_plugin::PROTOCOL,
            lanes: Default::default(),
            methods: None,
        }
    }

    fn files_open(&self, open: FilesOpen) -> Reply<FilesOpened> {
        let source = PathBuf::from(open.source);
        let tree = index(&source)?;
        let opened = Arc::new(Opened { source, tree });
        self.opened().insert(open.key, opened);
        Ok(FilesOpened {
            root: "/".to_string(),
            can: Vec::new(),
        })
    }

    fn files_list(&self, at: FilesAt) -> Reply<FilesListed> {
        let opened = self.at(&at.key)?;
        let tree = &opened.tree;
        let dir = tree.find(&at.path, true).map(|id| &tree.node(id).kind);
        let Some(Kind::Dir(children)) = dir else {
            return Err(missing());
        };
        let entries = children.values().map(|id| entry(tree, *id)).collect();
        Ok(FilesListed { entries })
    }

    fn files_stat(&self, at: FilesAt) -> Reply<FileEntry> {
        let opened = self.at(&at.key)?;
        let found = opened.tree.find(&at.path, false).ok_or_else(missing)?;
        Ok(entry(&opened.tree, found))
    }

    /// 解一个文件，边解边写进 `to`，最多写 `limit` 个字节。
    fn files_get(&self, get: FilesGet) -> Reply<()> {
        let opened = self.at(&get.key)?;
        let found = opened.tree.find(&get.path, true);
        let Some(Kind::File { size, body }) = found.map(|id| &opened.tree.node(id).kind) else {
            return Err(missing());
        };
        let mut out = File::create(&get.to).map_err(|err| RpcError::other(err.to_string()))?;
        // 压过的 tar 要从头解到那里，大的要几十秒
        let passed = |done, total| {
            if let Some(host) = self.host.get().filter(|_| !get.by.ask.is_empty()) {
                host.progress(&HostProgress {
                    ask: get.by.ask.clone(),
                    text: String::new(),
                    done,
                    total,
                });
            }
        };
        let mut input = read(&opened.source, (*size, body), &passed)?.take(get.limit);
        let mut buffer = vec![0; 64 << 10];
        let mut written = 0;
        let mut sum = Crc::new();
        loop {
            if cancelled() {
                return Err(RpcError::cancelled());
            }
            let read = fill(&mut input, &mut buffer).map_err(said)?;
            if read == 0 {
                break;
            }
            out.write_all(&buffer[..read]).map_err(said)?;
            sum.update(&buffer[..read]);
            written += read as u64;
        }
        if written < get.limit && written < *size {
            return Err(RpcError::new(RpcError::BROKEN, "内容不全").en("The content is incomplete"));
        }
        // 只取了开头的对不了；tar 里没有校验
        match body {
            Body::Zip(packed) if written == *size && sum.sum() != packed.crc => {
                Err(RpcError::new(RpcError::BROKEN, "校验不对").en("Checksum mismatch"))
            }
            _ => Ok(()),
        }
    }

    fn files_close(&self, close: FilesClose) {
        self.opened().remove(&close.key);
    }
}
