//! 压缩包里有什么：一棵树。名字、链接在这里查一遍，走不到压缩包外面。

use std::collections::BTreeMap;

use super::Body;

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

pub struct Tree(Vec<Node>);

impl Tree {
    pub fn new() -> Tree {
        Tree(vec![Node {
            name: String::new(),
            mtime: 0,
            mode: 0,
            kind: Kind::Dir(BTreeMap::new()),
            parent: ROOT,
        }])
    }

    pub fn node(&self, id: Id) -> &Node {
        &self.0[id]
    }

    /// 放进一项。同一个名字有两份的，后面的算数，和解压出来一样；`kind` 是目录的，已经在里面的留着。
    pub fn put(&mut self, path: &str, mtime: u64, mode: u32, kind: Kind) {
        let names = parts(path).unwrap_or_default();
        let Some((name, dirs)) = names.split_last() else {
            return;
        };
        let mut at = ROOT;
        for step in dirs {
            at = match self.dir(at, step) {
                Some(next) => next,
                // 没单独写着的目录
                None => self.add(at, step, (mtime, 0), Kind::Dir(BTreeMap::new())),
            };
        }
        match self.dir(at, name) {
            Some(old) if matches!(kind, Kind::Dir(_)) => {
                (self.0[old].mtime, self.0[old].mode) = (mtime, mode);
            }
            _ => drop(self.add(at, name, (mtime, mode), kind)),
        }
    }

    fn add(&mut self, parent: Id, name: &str, (mtime, mode): (u64, u32), kind: Kind) -> Id {
        let id = self.0.len();
        self.0.push(Node {
            name: name.to_string(),
            mtime,
            mode,
            kind,
            parent,
        });
        if let Kind::Dir(children) = &mut self.0[parent].kind {
            children.insert(name.to_string(), id);
        }
        id
    }

    fn child(&self, at: Id, name: &str) -> Option<Id> {
        match &self.0[at].kind {
            Kind::Dir(children) => children.get(name).copied(),
            _ => None,
        }
    }

    fn dir(&self, at: Id, name: &str) -> Option<Id> {
        (self.child(at, name)).filter(|id| matches!(self.0[*id].kind, Kind::Dir(_)))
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
        let node = &self.0[id];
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
                ".." => self.0[at].parent,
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

/// 要放进来的路径 → 一段段名字。带 `..`、控制字符的不要。
fn parts(path: &str) -> Option<Vec<&str>> {
    let bad = |name: &str| name == ".." || name.bytes().any(|byte| byte.is_ascii_control());
    steps(path)
        .map(|name| (!bad(name)).then_some(name))
        .collect()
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
