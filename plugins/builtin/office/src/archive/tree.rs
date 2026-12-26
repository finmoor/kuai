//! 压缩包里有什么：一棵树。名字、链接在这里查一遍，走不到压缩包外面。

use std::collections::BTreeMap;

use fr_plugin::rpc::RpcError;
use fr_plugin::serve::Reply;

use super::Body;

/// 整棵树最多占这么多内存，一百来万项：压得很小的包里能写出多得多的来。
const ROOM: usize = match cfg!(test) {
    true => 32 << 20,
    false => 256 << 20,
};
/// 每一项除了名字还占的。
const EACH: usize = size_of::<Node>() + 64;
/// 名字比这长、比这深的不列：真的文件不会这样。
const PATH_MAX: usize = 4096;
const STEPS_MAX: usize = 256;
/// 找一次最多跟这么多个链接：指来指去的不会转不出来，套着套着变多的也停得下。
const LINKS: usize = 1000;
/// 链接里再有链接，最多这么多层。
const DEEP: usize = 40;

/// 最外面那一层。
pub const ROOT: Id = 0;

/// 树里的第几个。
pub type Id = usize;

pub struct Node {
    pub name: String,
    /// 修改时间，毫秒；不知道是 0
    pub mtime: u64,
    pub mode: u32,
    pub kind: Kind,
    parent: Id,
}

pub enum Kind {
    Dir(BTreeMap<String, Id>),
    File {
        size: u64,
        body: Body,
    },
    Link {
        to: String,
        /// 硬链接：从最外面算起，和指向的是同一个文件
        hard: bool,
    },
}

impl Kind {
    /// 名字以外另占多少内存。
    fn heavy(&self) -> usize {
        match self {
            Kind::Dir(_) => 0,
            Kind::File { body, .. } => body.heavy(),
            Kind::Link { to, .. } => to.len(),
        }
    }
}

pub struct Tree {
    nodes: Vec<Node>,
    /// 还能占多少（[`ROOM`]）
    room: usize,
}

impl Tree {
    pub fn new() -> Tree {
        Tree {
            nodes: vec![Node {
                name: String::new(),
                mtime: 0,
                mode: 0,
                kind: Kind::Dir(BTreeMap::new()),
                parent: ROOT,
            }],
            room: ROOM,
        }
    }

    pub fn node(&self, id: Id) -> &Node {
        &self.nodes[id]
    }

    /// 放进一项。同一个名字有两份的，后面的算数，和解压出来一样；`kind` 是目录的，已经在里面的留着。
    pub fn put(&mut self, path: &str, mtime: u64, mode: u32, kind: Kind) -> Reply<()> {
        let names = parts(path).unwrap_or_default();
        let Some((name, dirs)) = names.split_last() else {
            return Ok(());
        };
        let mut at = ROOT;
        for step in dirs {
            at = match self.dir(at, step) {
                Some(next) => next,
                // 没单独写着的目录
                None => self.add(at, step, (mtime, 0), Kind::Dir(BTreeMap::new()))?,
            };
        }
        match self.dir(at, name) {
            Some(old) if matches!(kind, Kind::Dir(_)) => {
                let old = &mut self.nodes[old];
                (old.mtime, old.mode) = (mtime, mode);
            }
            _ => _ = self.add(at, name, (mtime, mode), kind)?,
        }
        Ok(())
    }

    fn add(&mut self, parent: Id, name: &str, (mtime, mode): (u64, u32), kind: Kind) -> Reply<Id> {
        // 名字存两份
        let new = EACH + 2 * name.len() + kind.heavy();
        self.room = (self.room.checked_sub(new)).ok_or_else(|| {
            RpcError::new(RpcError::TOO_BIG, "压缩包里的文件太多")
                .en("The archive contains too many files")
        })?;
        let id = self.nodes.len();
        self.nodes.push(Node {
            name: name.to_string(),
            mtime,
            mode,
            kind,
            parent,
        });
        if let Kind::Dir(children) = &mut self.nodes[parent].kind {
            children.insert(name.to_string(), id);
        }
        Ok(id)
    }

    fn child(&self, at: Id, name: &str) -> Option<Id> {
        match &self.nodes[at].kind {
            Kind::Dir(children) => children.get(name).copied(),
            _ => None,
        }
    }

    fn dir(&self, at: Id, name: &str) -> Option<Id> {
        (self.child(at, name)).filter(|id| matches!(self.nodes[*id].kind, Kind::Dir(_)))
    }

    /// 走到 `path`。`last`：最后一段是链接时跟过去。
    pub fn find(&self, path: &str, last: bool) -> Option<Id> {
        self.walk(ROOT, path, last, 0, &mut { LINKS })
    }

    /// 链接最后指向的；不在压缩包里的是 None。不是链接的是它自己。
    pub fn real(&self, id: Id) -> Option<Id> {
        self.follow(id, 0, &mut { LINKS })
    }

    /// `links`：这一次还能跟几个链接。
    fn follow(&self, id: Id, deep: usize, links: &mut usize) -> Option<Id> {
        let node = &self.nodes[id];
        let Kind::Link { to, hard } = &node.kind else {
            return Some(id);
        };
        // 指到绝对路径的是压缩包外面
        if *links == 0 || deep >= DEEP || to.starts_with('/') {
            return None;
        }
        *links -= 1;
        let from = if *hard { ROOT } else { node.parent };
        self.walk(from, to, true, deep + 1, links)
    }

    fn walk(&self, from: Id, path: &str, last: bool, deep: usize, links: &mut usize) -> Option<Id> {
        let mut at = from;
        let mut names = steps(path).peekable();
        while let Some(name) = names.next() {
            at = match name {
                ".." if at == ROOT => return None,
                ".." => self.nodes[at].parent,
                name => self.child(at, name)?,
            };
            if last || names.peek().is_some() {
                at = self.follow(at, deep, links)?;
            }
        }
        Some(at)
    }
}

/// 路径 → 一段段名字，`.`、空的去掉。
fn steps(path: &str) -> impl Iterator<Item = &str> {
    path.split('/').filter(|name| !matches!(*name, "" | "."))
}

/// 要放进来的路径 → 一段段名字。带 `..`、控制字符的，太长、太深的不要。
fn parts(path: &str) -> Option<Vec<&str>> {
    let bad = |name: &str| name == ".." || name.bytes().any(|byte| byte.is_ascii_control());
    let names: Option<Vec<&str>> = (path.len() <= PATH_MAX).then_some(path).and_then(|path| {
        (steps(path).take(STEPS_MAX + 1))
            .map(|name| (!bad(name)).then_some(name))
            .collect()
    });
    names.filter(|names| names.len() <= STEPS_MAX)
}

/// 名字里的字：UTF-8；不是的照国标认（Windows 上旧的压缩软件写的中文）。
pub fn text(bytes: &[u8]) -> String {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.strip_prefix('\u{feff}').unwrap_or(text).to_string();
    }
    (encoding_rs::GB18030.decode_without_bom_handling_and_without_replacement(bytes)).map_or_else(
        || bytes.iter().copied().map(char::from).collect(),
        |text| text.into_owned(),
    )
}
