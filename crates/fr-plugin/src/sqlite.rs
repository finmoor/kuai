//! 只读一个 SQLite 库：OpenCode 的全部对话（几个 GB，经它的服务要一遍太慢，服务没起来时还得先起它）、
//! Antigravity CLI 的会话列表都存在这样的文件里。
//!
//! 自己读文件，不用现成的库：那些都带着 C 代码，Linux 版是交叉编译的，没有 C 编译器。只做要用的几样：照
//! 索引找、照行号取一行、从头看到尾、长的内容用到了才读、盖上 WAL 里提交了的页。
//!
//! 不加锁，也不写。读到一半别人整理了 WAL，页就对不上，报 [`Broken`]：重开一次再读。文件里的数一概不信，
//! 越界的都是 [`Broken`]。

use std::cmp::Ordering;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read as _};
use std::path::Path;
use std::sync::{Arc, RwLock};

/// 读不了：不是这种文件、坏了、读到一半变了。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Broken;

pub type Read<T> = Result<T, Broken>;

/// 树最多几层
const DEPTH: usize = 24;
/// 一条记录最长多少字节（SQLite 自己的上限）
const LONGEST: usize = 1 << 30;
/// 记着多少个中间页（每次照行号找都要经过）
const KEPT: usize = 4096;

pub struct Db {
    file: File,
    /// 一页多大、去掉末尾保留的还剩多少
    size: usize,
    usable: usize,
    pages: u32,
    wal: Option<Wal>,
    inner: RwLock<HashMap<u32, Arc<Vec<u8>>>>,
}

/// 还没并进主文件的页：页号 → 在 WAL 文件里的哪个位置（那一帧的开头）。
struct Wal {
    file: File,
    salt: [u8; 8],
    at: HashMap<u32, u64>,
}

/// 一格的值。小数、二进制用不上，不解。
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Int(i64),
    Text(Vec<u8>),
    Other,
}

impl Value {
    pub fn text(&self) -> &str {
        match self {
            Value::Text(text) => std::str::from_utf8(text).unwrap_or_default(),
            _ => "",
        }
    }

    pub fn int(&self) -> Option<i64> {
        match self {
            Value::Int(int) => Some(*int),
            _ => None,
        }
    }

    fn order(&self, other: &Value) -> Ordering {
        let rank = |value: &Value| match value {
            Value::Null => 0,
            Value::Int(_) => 1,
            Value::Text(_) => 2,
            Value::Other => 3,
        };
        match (self, other) {
            (Value::Int(a), Value::Int(b)) => a.cmp(b),
            (Value::Text(a), Value::Text(b)) => a.cmp(b),
            _ => rank(self).cmp(&rank(other)),
        }
    }
}

/// 一张表：各列的名字、索引。
#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    root: u32,
    columns: Vec<String>,
    /// 索引的根、各列
    indexes: Vec<(u32, Vec<String>)>,
}

impl Table {
    pub fn column(&self, name: &str) -> Read<usize> {
        (self.columns.iter().position(|column| column == name)).ok_or(Broken)
    }

    /// 头几列是这几列的索引。
    pub fn index(&self, columns: &[&str]) -> Read<u32> {
        (self.indexes.iter())
            .find(|(_, of)| {
                of.len() >= columns.len() && of.iter().zip(columns).all(|(a, b)| a == b)
            })
            .map(|(root, _)| *root)
            .ok_or(Broken)
    }
}

/// 一条记录。内容长的只读了开头，要哪一列再接着读。
pub struct Row {
    bytes: Vec<u8>,
    /// 接着的那一页，0 是没有了
    next: u32,
    total: usize,
    /// 各列的类型、从哪开始
    columns: Vec<(u64, usize)>,
}

fn u16_at(bytes: &[u8], at: usize) -> Read<usize> {
    let two = bytes.get(at..at + 2).ok_or(Broken)?;
    Ok(usize::from(two[0]) << 8 | usize::from(two[1]))
}

fn u32_at(bytes: &[u8], at: usize) -> Read<u32> {
    let four = bytes.get(at..at + 4).ok_or(Broken)?;
    Ok(u32::from_be_bytes([four[0], four[1], four[2], four[3]]))
}

/// 变长的数，和它后面的位置。
fn varint(bytes: &[u8], at: usize) -> Read<(u64, usize)> {
    let mut value = 0u64;
    for nth in 0..9 {
        let byte = *bytes.get(at + nth).ok_or(Broken)?;
        if nth == 8 {
            return Ok((value << 8 | u64::from(byte), at + 9));
        }
        value = value << 7 | u64::from(byte & 0x7f);
        if byte & 0x80 == 0 {
            return Ok((value, at + nth + 1));
        }
    }
    Err(Broken)
}

/// 这种类型占几个字节。
fn width(kind: u64) -> Read<usize> {
    Ok(match kind {
        0 | 8 | 9 => 0,
        1..=4 => kind as usize,
        5 => 6,
        6 | 7 => 8,
        10 | 11 => return Err(Broken),
        long => usize::try_from((long - 12) / 2).map_err(|_| Broken)?,
    })
}

/// 从 `at` 起正好读满 `into`，不动别的线程的位置。
fn read_at(file: &File, into: &mut [u8], at: u64) -> Read<()> {
    #[cfg(unix)]
    let read = |into: &mut [u8], at: u64| std::os::unix::fs::FileExt::read_at(file, into, at);
    #[cfg(windows)]
    let read = |into: &mut [u8], at: u64| std::os::windows::fs::FileExt::seek_read(file, into, at);
    let mut done = 0;
    while done < into.len() {
        match read(&mut into[done..], at + done as u64) {
            Ok(0) => return Err(Broken),
            Ok(count) => done += count,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Err(Broken),
        }
    }
    Ok(())
}

/// 一页里的格子。第 1 页前面有 100 个字节的文件头。
struct Page {
    bytes: Arc<Vec<u8>>,
    head: usize,
}

/// 页的四种
const INDEX_INNER: u8 = 2;
const TABLE_INNER: u8 = 5;
const INDEX_LEAF: u8 = 10;
const TABLE_LEAF: u8 = 13;

impl Page {
    fn kind(&self) -> u8 {
        self.bytes[self.head]
    }

    fn is_inner(&self) -> bool {
        matches!(self.kind(), INDEX_INNER | TABLE_INNER)
    }

    fn cells(&self) -> Read<usize> {
        u16_at(&self.bytes, self.head + 3)
    }

    /// 第几格从哪开始。
    fn cell(&self, nth: usize) -> Read<usize> {
        let from = self.head + if self.is_inner() { 12 } else { 8 };
        u16_at(&self.bytes, from + nth * 2)
    }

    /// 中间页第几格左边的那一页；格数那么多的是最右边的。
    fn child(&self, nth: usize) -> Read<u32> {
        match nth < self.cells()? {
            true => u32_at(&self.bytes, self.cell(nth)?),
            false => u32_at(&self.bytes, self.head + 8),
        }
    }
}

impl Db {
    pub fn open(path: &Path) -> Read<Db> {
        let file = File::open(path).map_err(|_| Broken)?;
        let mut head = [0u8; 100];
        read_at(&file, &mut head, 0)?;
        let size = match u16_at(&head, 16)? {
            1 => 65536,
            size => size,
        };
        let usable = size.saturating_sub(usize::from(head[20]));
        // 只认 UTF-8 的；建表那几句还在 WAL 里时是 0
        let known = head.starts_with(b"SQLite format 3\0") && u32_at(&head, 56)? <= 1;
        if !known || !size.is_power_of_two() || size < 512 || usable < 480 {
            return Err(Broken);
        }
        let len = file.metadata().map_err(|_| Broken)?.len();
        let mut beside = path.as_os_str().to_owned();
        beside.push("-wal");
        let wal = read_wal(Path::new(&beside), size);
        let grown = wal.as_ref().map_or(0, |(_, pages)| *pages);
        Ok(Db {
            file,
            size,
            usable,
            pages: grown.max((len / size as u64) as u32),
            wal: wal.map(|(wal, _)| wal),
            inner: RwLock::default(),
        })
    }

    fn page(&self, no: u32) -> Read<Page> {
        let head = if no == 1 { 100 } else { 0 };
        let kept = self.inner.read().unwrap_or_else(|e| e.into_inner());
        if let Some(bytes) = kept.get(&no) {
            let bytes = bytes.clone();
            return Ok(Page { bytes, head });
        }
        drop(kept);
        let bytes = Arc::new(self.raw(no)?);
        let page = Page { bytes, head };
        match page.kind() {
            INDEX_LEAF | TABLE_LEAF => {}
            INDEX_INNER | TABLE_INNER => {
                let mut kept = self.inner.write().unwrap_or_else(|e| e.into_inner());
                if kept.len() >= KEPT {
                    kept.clear();
                }
                kept.insert(no, page.bytes.clone());
            }
            _ => return Err(Broken),
        }
        Ok(page)
    }

    fn raw(&self, no: u32) -> Read<Vec<u8>> {
        if no == 0 || no > self.pages {
            return Err(Broken);
        }
        if let Some(wal) = &self.wal
            && let Some(at) = wal.at.get(&no)
        {
            let mut frame = vec![0; FRAME + self.size];
            read_at(&wal.file, &mut frame, *at)?;
            // 从头写过了：这里是别的页
            if u32_at(&frame, 0)? != no || frame[8..16] != wal.salt {
                return Err(Broken);
            }
            return Ok(frame.split_off(FRAME));
        }
        let mut bytes = vec![0; self.size];
        read_at(&self.file, &mut bytes, u64::from(no - 1) * self.size as u64)?;
        Ok(bytes)
    }

    /// 页里从 `at` 起、一共 `total` 个字节的一条记录。
    fn record(&self, page: &Page, at: usize, total: u64) -> Read<Row> {
        let total = usize::try_from(total).map_err(|_| Broken)?;
        if total > LONGEST {
            return Err(Broken);
        }
        let most = match page.kind() {
            TABLE_LEAF => self.usable - 35,
            _ => (self.usable - 12) * 64 / 255 - 23,
        };
        let (local, next) = match total <= most {
            true => (total, 0),
            false => {
                let least = (self.usable - 12) * 32 / 255 - 23;
                let fit = least + (total - least) % (self.usable - 4);
                let local = if fit <= most { fit } else { least };
                (local, u32_at(&page.bytes, at + local)?)
            }
        };
        let mut row = Row {
            bytes: page.bytes.get(at..at + local).ok_or(Broken)?.to_vec(),
            next,
            total,
            columns: Vec::new(),
        };
        // 头上是各列的类型；头的长度最多写 9 个字节
        row.fill(self, total.min(9))?;
        let (head, mut at) = varint(&row.bytes, 0)?;
        let head = usize::try_from(head).map_err(|_| Broken)?;
        row.fill(self, head)?;
        let mut body = head;
        while at < head {
            let (kind, next) = varint(&row.bytes, at)?;
            row.columns.push((kind, body));
            body = body.checked_add(width(kind)?).ok_or(Broken)?;
            at = next;
        }
        Ok(row)
    }

    /// 表里各行，照行号的先后。
    fn walk(&self, no: u32, depth: usize, each: &mut dyn FnMut(Row) -> Read<()>) -> Read<()> {
        let page = self.page(no)?;
        let cells = page.cells()?;
        match page.kind() {
            TABLE_INNER if depth < DEPTH => {
                (0..=cells).try_for_each(|nth| self.walk(page.child(nth)?, depth + 1, each))
            }
            TABLE_LEAF => (0..cells).try_for_each(|nth| {
                let (total, at) = varint(&page.bytes, page.cell(nth)?)?;
                let (_, at) = varint(&page.bytes, at)?;
                each(self.record(&page, at, total)?)
            }),
            _ => Err(Broken),
        }
    }

    /// 表里各行，照行号的先后交给 `each`。
    pub fn rows(&self, table: &Table, mut each: impl FnMut(Row) -> Read<()>) -> Read<()> {
        self.walk(table.root, 0, &mut each)
    }

    /// 行号是 `id` 的一行。
    pub fn row(&self, table: &Table, id: i64) -> Read<Option<Row>> {
        let mut no = table.root;
        for _ in 0..DEPTH {
            let page = self.page(no)?;
            let inner = page.is_inner();
            // 第几格的行号
            let key = |nth: usize| -> Read<(i64, u64, usize)> {
                let at = page.cell(nth)?;
                let (total, at) = match inner {
                    true => (0, at + 4),
                    false => varint(&page.bytes, at)?,
                };
                let (key, at) = varint(&page.bytes, at)?;
                Ok((key as i64, total, at))
            };
            let nth = first(page.cells()?, |nth| Ok(key(nth)?.0 >= id))?;
            match page.kind() {
                TABLE_INNER => no = page.child(nth)?,
                TABLE_LEAF if nth < page.cells()? => {
                    let (found, total, at) = key(nth)?;
                    return match found == id {
                        true => Ok(Some(self.record(&page, at, total)?)),
                        false => Ok(None),
                    };
                }
                TABLE_LEAF => return Ok(None),
                _ => return Err(Broken),
            }
        }
        Err(Broken)
    }

    /// 索引里头几列是 `wanted` 的各条，照索引的先后：各列的值，最后一个是行号。
    pub fn keys(&self, index: u32, wanted: &[Value]) -> Read<Vec<Vec<Value>>> {
        let mut found = Vec::new();
        self.matching(index, 0, wanted, &mut found)?;
        Ok(found)
    }

    /// 后面的都比要找的大了是 false。
    fn matching(
        &self,
        no: u32,
        depth: usize,
        wanted: &[Value],
        found: &mut Vec<Vec<Value>>,
    ) -> Read<bool> {
        let page = self.page(no)?;
        let inner = match page.kind() {
            INDEX_INNER if depth < DEPTH => true,
            INDEX_LEAF => false,
            _ => return Err(Broken),
        };
        let key = |nth: usize| -> Read<Row> {
            let at = page.cell(nth)? + if inner { 4 } else { 0 };
            let (total, at) = varint(&page.bytes, at)?;
            self.record(&page, at, total)
        };
        let order = |row: &mut Row| -> Read<Ordering> {
            for (nth, wanted) in wanted.iter().enumerate() {
                let order = row.get(self, nth)?.order(wanted);
                if order != Ordering::Equal {
                    return Ok(order);
                }
            }
            Ok(Ordering::Equal)
        };
        let cells = page.cells()?;
        for nth in first(cells, |nth| Ok(order(&mut key(nth)?)? != Ordering::Less))?..cells {
            if inner && !self.matching(page.child(nth)?, depth + 1, wanted, found)? {
                return Ok(false);
            }
            let mut row = key(nth)?;
            if order(&mut row)? == Ordering::Greater {
                return Ok(false);
            }
            let columns = 0..row.columns.len();
            found.push((columns.map(|nth| row.get(self, nth))).collect::<Read<_>>()?);
        }
        match inner {
            true => self.matching(page.child(cells)?, depth + 1, wanted, found),
            false => Ok(true),
        }
    }

    /// 叫这个名字的表。没有的是 None。
    pub fn table(&self, name: &str) -> Read<Option<Table>> {
        let mut table: Option<Table> = None;
        let mut indexes = Vec::new();
        // sqlite_master 在第 1 页：type、name、tbl_name、rootpage、sql
        self.walk(1, 0, &mut |mut row| {
            if row.get(self, 2)?.text() != name {
                return Ok(());
            }
            let root = row.get(self, 3)?.int().unwrap_or(0) as u32;
            let sql = row.get(self, 4)?;
            let (columns, rest) = columns_of(sql.text());
            match row.get(self, 0)?.text() {
                "table" => {
                    table = Some(Table {
                        root,
                        columns,
                        indexes: Vec::new(),
                    })
                }
                // 只管一部分行的、倒着排的不用
                "index" if rest.trim().is_empty() && !columns.is_empty() => {
                    indexes.push((root, columns))
                }
                _ => {}
            }
            Ok(())
        })?;
        Ok(table.map(|table| Table { indexes, ..table }))
    }
}

impl Row {
    /// 读到至少有 `upto` 个字节。
    fn fill(&mut self, db: &Db, upto: usize) -> Read<()> {
        if upto > self.total {
            return Err(Broken);
        }
        while self.bytes.len() < upto {
            let page = db.raw(self.next)?;
            self.next = u32_at(&page, 0)?;
            let left = (self.total - self.bytes.len()).min(db.usable - 4);
            self.bytes.extend_from_slice(&page[4..4 + left]);
        }
        Ok(())
    }

    /// 第几列。后来加的列，旧的行里没有：当是空的。
    pub fn get(&mut self, db: &Db, column: usize) -> Read<Value> {
        let Some((kind, at)) = self.columns.get(column).copied() else {
            return Ok(Value::Null);
        };
        let end = at.checked_add(width(kind)?).ok_or(Broken)?;
        self.fill(db, end)?;
        let bytes = &self.bytes[at..end];
        Ok(match kind {
            0 => Value::Null,
            1..=6 => {
                // 补码，高位在前
                let first = if bytes[0] & 0x80 == 0 { 0 } else { -1 };
                Value::Int((bytes.iter()).fold(first, |sum, byte| sum << 8 | i64::from(*byte)))
            }
            8 => Value::Int(0),
            9 => Value::Int(1),
            text if text >= 13 && text % 2 == 1 => Value::Text(bytes.to_vec()),
            _ => Value::Other,
        })
    }
}

/// `0..count` 里头一个 `yes` 的，都不是的给 `count`（`yes` 从某个起全是）。
fn first(count: usize, yes: impl Fn(usize) -> Read<bool>) -> Read<usize> {
    let (mut from, mut to) = (0, count);
    while from < to {
        let half = (from + to) / 2;
        match yes(half)? {
            true => to = half,
            false => from = half + 1,
        }
    }
    Ok(from)
}

/// 建表、建索引的那句话里各列的名字，和括号后面剩下的。有倒着排的列的索引给空的。
fn columns_of(sql: &str) -> (Vec<String>, &str) {
    let Some(start) = sql.find('(') else {
        return (Vec::new(), "");
    };
    let mut parts = vec![String::new()];
    let (mut depth, mut quote, mut end) = (0, None, sql.len());
    for (at, one) in sql[start + 1..].char_indices() {
        match (quote, one) {
            (Some(open), _) if one == open => quote = None,
            (Some(_), _) => {}
            (None, '"' | '`' | '\'') => quote = Some(one),
            (None, '(') => depth += 1,
            (None, ')') if depth == 0 => {
                end = start + 1 + at + 1;
                break;
            }
            (None, ')') => depth -= 1,
            (None, ',') if depth == 0 => {
                parts.push(String::new());
                continue;
            }
            _ => {}
        }
        if let Some(part) = parts.last_mut() {
            part.push(one);
        }
    }
    let mut names = Vec::new();
    for part in &parts {
        let mut words = part.split_whitespace();
        let first = words.next().unwrap_or_default();
        if words.any(|word| word.eq_ignore_ascii_case("desc")) {
            return (Vec::new(), "");
        }
        // 不是列：表的约束
        let rule = ["constraint", "primary", "unique", "check", "foreign"];
        if !rule.contains(&first.to_lowercase().as_str()) {
            names.push(first.trim_matches(['"', '`', '[', ']']).to_string());
        }
    }
    (names, &sql[end..])
}

/// WAL 一帧前面的头
const FRAME: usize = 24;

/// 提交了的各页在哪、那时一共几页。没有这个文件、里面没有提交了的是 None。
fn read_wal(path: &Path, size: usize) -> Option<(Wal, u32)> {
    let file = File::open(path).ok()?;
    let mut reader = BufReader::with_capacity(1 << 20, &file);
    let mut head = [0u8; 32];
    reader.read_exact(&mut head).ok()?;
    let little = match u32_at(&head, 0).ok()? {
        0x377f_0682 => true,
        0x377f_0683 => false,
        _ => return None,
    };
    let mut sum = checksum(little, (0, 0), &head[..24]);
    if u32_at(&head, 8).ok()? as usize != size || !agrees(sum, &head[24..]) {
        return None;
    }
    let salt: [u8; 8] = head[16..24].try_into().ok()?;
    let (mut at, mut kept, mut pages) = (HashMap::new(), HashMap::new(), 0);
    let mut frame = vec![0; FRAME + size];
    let mut offset = 32;
    // 到第一帧对不上的为止：后面是上一轮留下的，或者正在写
    while reader.read_exact(&mut frame).is_ok() && frame[8..16] == salt {
        sum = checksum(little, sum, &frame[..8]);
        sum = checksum(little, sum, &frame[FRAME..]);
        if !agrees(sum, &frame[16..24]) {
            break;
        }
        kept.insert(u32_at(&frame, 0).ok()?, offset);
        let commit = u32_at(&frame, 4).ok()?;
        if commit != 0 {
            at.extend(kept.drain());
            pages = commit;
        }
        offset += frame.len() as u64;
    }
    (pages > 0).then_some((Wal { file, salt, at }, pages))
}

fn checksum(little: bool, sum: (u32, u32), bytes: &[u8]) -> (u32, u32) {
    let number = |four: &[u8]| {
        let four = [four[0], four[1], four[2], four[3]];
        match little {
            true => u32::from_le_bytes(four),
            false => u32::from_be_bytes(four),
        }
    };
    bytes.chunks_exact(8).fold(sum, |(a, b), eight| {
        let a = a.wrapping_add(number(&eight[..4])).wrapping_add(b);
        (a, b.wrapping_add(number(&eight[4..])).wrapping_add(a))
    })
}

fn agrees(sum: (u32, u32), written: &[u8]) -> bool {
    u32_at(written, 0) == Ok(sum.0) && u32_at(written, 4) == Ok(sum.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// 用 Python 自带的 sqlite3 建一个库。
    fn python(dir: &Path, code: &str) {
        let script = dir.join("make.py");
        std::fs::write(&script, code).unwrap();
        let bin = if cfg!(windows) { "python" } else { "python3" };
        let mut command = std::process::Command::new(bin);
        command.arg("-I").arg(&script).current_dir(dir);
        let out = command.output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fr-plugin-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// 页只有 512 字节：树有好几层，长的内容拐好几页，索引里的也放不下。
    const MAKE: &str = r#"
import os, sqlite3
db = sqlite3.connect("t.db")
db.execute("pragma page_size = 512")
db.execute("pragma journal_mode = wal")
db.execute("pragma wal_autocheckpoint = 0")
db.execute("create table `t` (`id` text primary key, `kind` text default 'a,b)' not null, n integer, body text, constraint x check (n < 9999999999999))")
db.execute("create index t_part on t (kind) where n > 3")
db.execute("create index t_down on t (kind desc, n)")
db.execute("create index t_kind on t (`kind`, `n`)")
def row(n):
    kind = None if n % 7 == 0 else ["short", "long" * 60][n % 2]
    return (f"id{n}", kind or "none", n * 1000003 - 5000, f"{n}:" + "字" * (n % 900))
db.executemany("insert into t values (?, ?, ?, ?)", [row(n) for n in range(2000)])
db.commit()
db.execute("pragma wal_checkpoint(truncate)")
# 在 WAL 里的：改了的、新的、后来加的列；没提交的不算
db.execute("alter table t add extra integer default 5")
db.execute("update t set body = 'changed' where id = 'id42'")
db.execute("delete from t where id = 'id44'")
db.execute("insert into t values ('new', 'short', -7, 'later', 8)")
db.commit()
db.execute("pragma cache_size = 2")
db.executemany("insert into t values (?, 'short', ?, 'lost', 0)", [(f"x{n}", n) for n in range(300)])
os._exit(0)
"#;

    #[test]
    fn 照索引找_照行号取_长的内容_盖上_wal() {
        let dir = temp("db");
        python(&dir, MAKE);
        let db = Db::open(&dir.join("t.db")).unwrap();
        assert!(db.wal.is_some());
        assert_eq!(db.table("nothing"), Ok(None));
        let table = db.table("t").unwrap().unwrap();
        assert_eq!(table.columns, ["id", "kind", "n", "body", "extra"]);
        // 只管一部分行的、倒着排的不用
        assert_eq!(table.indexes.len(), 1);
        let index = table.index(&["kind", "n"]).unwrap();
        assert!(table.index(&["n"]).is_err());
        let mut rows = 0;
        for (kind, start) in [("short", 0), ("none", 0), (&*"long".repeat(60), 1)] {
            let kind = Value::Text(kind.into());
            let keys = db.keys(index, std::slice::from_ref(&kind)).unwrap();
            let sorted = |keys: &[Vec<Value>]| {
                (keys.windows(2)).all(|pair| pair[0][1].order(&pair[1][1]) == Ordering::Less)
            };
            assert!(sorted(&keys), "{kind:?} {start}");
            rows += keys.len();
            for key in keys {
                assert_eq!(key[0], kind);
                let mut row = db.row(&table, key[2].int().unwrap()).unwrap().unwrap();
                let n = key[1].int().unwrap();
                assert_eq!(row.get(&db, 2), Ok(Value::Int(n)));
                let (id, body) = (row.get(&db, 0).unwrap(), row.get(&db, 3).unwrap());
                if n == -7 {
                    assert_eq!((id.text(), body.text()), ("new", "later"));
                    assert_eq!(row.get(&db, 4), Ok(Value::Int(8)));
                    continue;
                }
                let n = (n + 5000) / 1_000_003;
                assert_eq!(id.text(), format!("id{n}"));
                match n {
                    42 => assert_eq!(body.text(), "changed"),
                    _ => assert_eq!(
                        body.text(),
                        format!("{n}:{}", "字".repeat(n as usize % 900))
                    ),
                }
            }
        }
        // 2000 行，删了一行、加了一行；没提交的不在里面
        assert_eq!(rows, 2000);
        let mut all = Vec::new();
        let walked = db.rows(&table, |mut row| {
            all.push(row.get(&db, 0)?.text().to_string());
            Ok(())
        });
        assert_eq!((walked, all.len()), (Ok(()), 2000));
        assert_eq!((&*all[0], &*all[1999]), ("id0", "new"));
        let both = [Value::Text("short".into()), Value::Int(-7)];
        assert_eq!(db.keys(index, &both).unwrap().len(), 1);
        assert!(db.row(&table, 999_999).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 坏的文件报错，不崩。
    #[test]
    fn 坏的库() {
        let dir = temp("db-bad");
        python(&dir, MAKE);
        let path = dir.join("t.db");
        let good = std::fs::read(&path).unwrap();
        std::fs::remove_file(dir.join("t.db-wal")).unwrap();
        std::fs::write(&path, "not a database").unwrap();
        assert!(Db::open(&path).is_err());
        let all = |db: Db| -> Read<usize> {
            let table = db.table("t")?.ok_or(Broken)?;
            let keys = db.keys(table.index(&["kind"])?, &[Value::Text("short".into())])?;
            for key in &keys {
                let id = key.last().and_then(Value::int).ok_or(Broken)?;
                if let Some(mut row) = db.row(&table, id)? {
                    row.get(&db, 3)?;
                }
            }
            Ok(keys.len())
        };
        std::fs::write(&path, &good).unwrap();
        assert!(all(Db::open(&path).unwrap()).unwrap() > 0);
        // 每隔几百个字节改坏一处：可以少，不可以崩、不可以转不完
        let mut seed = 7u32;
        for round in 0..200 {
            let mut bad = good.clone();
            for _ in 0..40 {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                let at = 100 + seed as usize % (bad.len() - 100);
                bad[at] = (seed >> 16) as u8;
            }
            if round % 5 == 0 {
                bad.truncate(bad.len() / 2);
            }
            std::fs::write(&path, bad).unwrap();
            if let Ok(db) = Db::open(&path) {
                let _ = all(db);
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
