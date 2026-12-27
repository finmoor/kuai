//! 一份记录文件读到哪了：只读新增的行，攒成条目，答 `records.read`。

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use fr_core::agent::Item;
use fr_plugin::proto::{ReadMode, RecInfo, Records, RecordsAsk, RecordsState};
use fr_plugin::recent::Recent;
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::Reply;
use serde::Deserialize;
use serde_json::Value;

use super::{Items, Reader};

/// 不说要几条时一次几条、最多几条
const PAGE: usize = 200;
const PAGE_MAX: usize = 2000;
/// 接着读以前，看上次读到的地方前面这么多字节还是不是原来的：文件被重写过的要从头读
const SEAM: usize = 256;

/// 读过的各份记录文件。
#[derive(Default)]
pub struct Books(Recent<Book>);

impl Books {
    /// `records.read`。没有这个文件：运行中的还没说第一句话，没在跑的是记录没了。`stopped`：程序停着，不会接着写了。
    pub fn read(&self, file: Option<&Path>, ask: &RecordsAsk, stopped: bool) -> Reply<Records> {
        let Some(file) = file else {
            return Ok(Records {
                state: match ask.at {
                    Some(_) => RecordsState::Ok,
                    None => RecordsState::Gone,
                },
                r#gen: format!("{}-none", self.0.boot()),
                tail: "0:0".into(),
                head: "0".into(),
                info: Some(RecInfo::default()),
                ..Records::default()
            });
        };
        let (mark, book) = self.0.get(file, || Book::new(file));
        let mut book = book.lock().unwrap_or_else(|e| e.into_inner());
        (book.refresh(stopped))
            .map_err(|err| RpcError::other(format!("{}: {err}", file.display())))?;
        Ok(book.answer(&mark, ask))
    }
}

/// 整份读一遍出的条目（搜对话用）。
pub fn items(file: &Path) -> std::io::Result<Vec<Item>> {
    let mut book = Book::new(file);
    book.refresh(true)?;
    let list = book.items.list.into_iter();
    Ok(list.map(|entry| entry.rec.item).collect())
}

/// 一行 → 一条；空行、写坏了的是 None。
pub fn parse(line: &[u8]) -> Option<Value> {
    let entry: Value = serde_json::from_slice(line).ok()?;
    entry.is_object().then_some(entry)
}

/// 原文里有 `wanted` 的一行（先照字面挑出来，再解析）。
pub fn holds(line: &[u8], wanted: &str) -> bool {
    std::str::from_utf8(line).is_ok_and(|line| line.contains(wanted))
}

/// 文件是不是还是原来那个、有没有变。
#[derive(Clone, Copy, PartialEq)]
struct Stamp {
    id: u64,
    size: u64,
    at: Option<SystemTime>,
}

struct Book {
    path: PathBuf,
    generation: u32,
    items: Items,
    /// 会话信息是哪一次变的
    info_changed: u64,
    /// 上次读的时候；还没读到过是 None
    stamp: Option<Stamp>,
    /// 上次读的时候程序停着
    stopped: bool,
    missing: bool,
    /// 接着读用的；上次读到一半出了错的没有，要从头来
    reader: Option<Reader>,
    /// 读到了哪
    at: u64,
    /// 它前面的 [`SEAM`] 个字节
    seam: Vec<u8>,
}

/// 从 `at` 起一行行读，没写完的最后一行不要。
pub struct Lines {
    file: BufReader<File>,
    line: Vec<u8>,
    at: u64,
    seam: Vec<u8>,
}

impl Lines {
    /// 从头读一份文件。
    pub fn open(file: &Path) -> std::io::Result<Lines> {
        Lines::new(&File::open(file)?, 0, Vec::new())
    }

    fn new(file: &File, at: u64, seam: Vec<u8>) -> std::io::Result<Lines> {
        let mut file = file.try_clone()?;
        file.seek(SeekFrom::Start(at))?;
        Ok(Lines {
            file: BufReader::with_capacity(256 << 10, file),
            line: Vec::new(),
            at,
            seam,
        })
    }

    pub fn next(&mut self) -> std::io::Result<Option<&[u8]>> {
        self.line.clear();
        // 偶尔一行很长的，不一直占着那么多内存
        self.line.shrink_to(1 << 20);
        self.file.read_until(b'\n', &mut self.line)?;
        if !self.line.ends_with(b"\n") {
            return Ok(None);
        }
        self.at += self.line.len() as u64;
        self.seam
            .extend_from_slice(&self.line[self.line.len().saturating_sub(SEAM)..]);
        self.seam.drain(..self.seam.len().saturating_sub(SEAM));
        Ok(Some(&self.line))
    }
}

/// 现在这一支：从最后一条往上走到头。
struct Branch {
    /// 各条在文件里从哪起、多长，早的在前
    lines: Vec<(u64, usize)>,
    /// 程序去掉了、要再来一次的几条
    redone: HashSet<String>,
}

impl Branch {
    /// 看到 `end` 为止：后来写的下次再读。
    fn of(file: &File, end: u64) -> std::io::Result<Branch> {
        #[derive(Deserialize)]
        struct Node {
            #[serde(rename = "type")]
            kind: String,
            id: String,
            #[serde(rename = "parentId")]
            parent: Option<String>,
            #[serde(rename = "targetId")]
            target: Option<String>,
            replacement: Option<serde::de::IgnoredAny>,
        }
        let mut nodes: Vec<(Node, u64, usize)> = Vec::new();
        let mut places = HashMap::new();
        let mut lines = Lines::new(file, 0, Vec::new())?;
        while lines.at < end {
            let from = lines.at;
            let Some(line) = lines.next()? else {
                break;
            };
            // 没有编号的不在树上
            if let Ok(node) = serde_json::from_slice::<Node>(line)
                && node.kind != "session"
            {
                places.insert(node.id.clone(), nodes.len());
                nodes.push((node, from, line.len()));
            }
        }
        let mut branch = Branch {
            lines: Vec::new(),
            redone: HashSet::new(),
        };
        let mut next = nodes.len().checked_sub(1);
        while let Some((node, from, len)) = next.map(|at| &nodes[at]) {
            branch.lines.push((*from, *len));
            if node.kind == "context_edit" && node.replacement.is_none() {
                branch.redone.extend(node.target.clone());
            }
            // 坏了的记录里绕成一圈的，走到走过的为止
            places.remove(&node.id);
            let parent = node.parent.as_ref();
            next = parent.and_then(|parent| places.get(parent).copied());
        }
        branch.lines.reverse();
        Ok(branch)
    }
}

impl Book {
    fn new(path: &Path) -> Book {
        Book {
            path: path.to_path_buf(),
            generation: 1,
            items: Items::default(),
            info_changed: 0,
            stamp: None,
            stopped: false,
            missing: false,
            reader: None,
            at: 0,
            seam: Vec::new(),
        }
    }

    /// 文件变了就接着读。
    fn refresh(&mut self, stopped: bool) -> std::io::Result<()> {
        let file = match File::open(&self.path) {
            Ok(file) => file,
            Err(err) => {
                self.missing = err.kind() == ErrorKind::NotFound;
                // 别的错是一时打不开，手上有的照旧
                return match self.missing || self.stamp.is_some() {
                    true => Ok(()),
                    false => Err(err),
                };
            }
        };
        self.missing = false;
        let meta = file.metadata()?;
        let stamp = Stamp {
            id: fr_core::files::file_id(&file),
            size: meta.len(),
            at: meta.modified().ok(),
        };
        if self.stamp == Some(stamp) && (self.stopped || !stopped) {
            return Ok(());
        }
        let follows = self.stamp.is_some_and(|old| old.id == stamp.id) && self.at <= stamp.size;
        let info = self.items.info.clone();
        self.items.epoch += 1;
        if !(follows && self.more(&file, stopped)?) {
            self.again(&file, stopped)?;
        }
        if self.items.info != info {
            self.info_changed = self.items.epoch;
        }
        (self.stamp, self.stopped) = (Some(stamp), stopped);
        Ok(())
    }

    /// 接着上次的往下读。接不上回假。
    fn more(&mut self, file: &File, stopped: bool) -> std::io::Result<bool> {
        // 读到一半出了错：条目可能已经放进去几条，下次从头来
        let Some(mut reader) = self.reader.take() else {
            return Ok(false);
        };
        let mut seam = vec![0; self.seam.len()];
        let mut from = file;
        from.seek(SeekFrom::Start(self.at - seam.len() as u64))?;
        from.read_exact(&mut seam)?;
        if seam != self.seam {
            return Ok(false);
        }
        let mut lines = Lines::new(file, self.at, seam)?;
        while let Some(line) = lines.next()? {
            if let Some(entry) = parse(line)
                && !reader.add(&mut self.items, entry)
            {
                return Ok(false);
            }
        }
        reader.end(&mut self.items, stopped);
        (self.at, self.seam) = (lines.at, lines.seam);
        self.reader = Some(reader);
        Ok(true)
    }

    /// 从头读一遍，没变的条目照旧。
    fn again(&mut self, file: &File, stopped: bool) -> std::io::Result<()> {
        let epoch = self.items.epoch;
        let fresh = || Items {
            epoch,
            ..Items::default()
        };
        let (mut items, mut reader) = (fresh(), Reader::default());
        let mut lines = Lines::new(file, 0, Vec::new())?;
        let mut straight = true;
        while let Some(line) = lines.next()? {
            // 另起过一支的接着看完有多长，再照现在这一支读
            if straight && let Some(entry) = parse(line) {
                straight = reader.add(&mut items, entry);
            }
        }
        if !straight {
            let branch = Branch::of(file, lines.at)?;
            (items, reader) = (fresh(), Reader::new(branch.redone));
            let mut line = Vec::new();
            let mut from = file;
            for (at, len) in branch.lines {
                line.resize(len, 0);
                from.seek(SeekFrom::Start(at))?;
                from.read_exact(&mut line)?;
                if let Some(entry) = parse(&line) {
                    reader.add(&mut items, entry);
                }
            }
        }
        reader.end(&mut items, stopped);
        let old = std::mem::replace(&mut self.items, items);
        if !self.items.follow(old.list) {
            self.generation += 1;
        }
        (self.at, self.seam) = (lines.at, lines.seam);
        self.reader = Some(reader);
        Ok(())
    }

    /// 先 [`Self::refresh`]。
    fn answer(&self, mark: &str, ask: &RecordsAsk) -> Records {
        let generation = format!("{mark}-{}", self.generation);
        let Items {
            epoch, list, info, ..
        } = &self.items;
        let mut out = Records {
            r#gen: generation.clone(),
            open_turn: self.items.open,
            ..Records::default()
        };
        // 运行中、还没读到过的：说了第一句话才有文件
        if self.missing && (self.stamp.is_some() || ask.at.is_none()) {
            out.state = RecordsState::Gone;
            return out;
        }
        let limit = match ask.limit {
            0 => PAGE,
            limit => limit.min(PAGE_MAX),
        };
        let pick = |from: usize, to: usize| {
            let some = list[from..to].iter().map(|entry| entry.rec.clone());
            some.collect::<Vec<_>>()
        };
        match ask.mode {
            ReadMode::Open => {
                let start = list.len().saturating_sub(limit);
                out.items = pick(start, list.len());
                out.head = start.to_string();
                out.tail = format!("{epoch}:{start}");
                out.more_before = start > 0;
                out.info = Some(info.clone());
            }
            // 这一代没了：只回现在的代次，kuaid 看到对不上会重新打开
            _ if ask.r#gen.as_deref() != Some(&*generation) => {}
            ReadMode::Tail => {
                let cursor = ask.tail.as_deref().and_then(|tail| {
                    let (since, floor) = tail.split_once(':')?;
                    Some((since.parse::<u64>().ok()?, floor.parse::<usize>().ok()?))
                });
                let Some((since, floor)) = cursor.filter(|(_, floor)| *floor <= list.len()) else {
                    out.state = RecordsState::Cursor;
                    return out;
                };
                out.items = (list[floor..].iter())
                    .filter(|entry| entry.changed > since)
                    .map(|entry| entry.rec.clone())
                    .collect();
                out.tail = format!("{epoch}:{floor}");
                out.info = (self.info_changed > since).then(|| info.clone());
            }
            ReadMode::Before => {
                let start = ask.head.as_deref().and_then(|head| head.parse().ok());
                let Some(start) = start.filter(|start: &usize| *start <= list.len()) else {
                    out.state = RecordsState::Cursor;
                    return out;
                };
                let from = start.saturating_sub(limit);
                out.items = pick(from, start);
                out.head = from.to_string();
                out.more_before = from > 0;
            }
        }
        out
    }
}
