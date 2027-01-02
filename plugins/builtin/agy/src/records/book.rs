//! 一份记录文件读到哪了：只读新增的行，攒成条目，答 `records.read`。

use std::fs::File;
use std::io::{BufRead, BufReader, ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use fr_core::agent::{Body, Item};
use fr_plugin::proto::{ReadMode, RecInfo, Records, RecordsAsk, RecordsState, Stop};
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::Reply;
use serde::Deserialize;
use serde_json::Value;

use super::{Items, Reader};
use crate::sessions;

/// 不说要几条时一次几条、最多几条
const PAGE: usize = 200;
const PAGE_MAX: usize = 2000;
/// 接着读以前，看上次读到的地方前面这么多字节还是不是原来的：文件被重写过的要从头读
const SEAM: usize = 256;
/// 手上最多留几份读过的
const KEPT: usize = 32;
/// 头一行最多读这么多字节
const OPENING: u64 = 8 << 20;

type Shared = Arc<Mutex<Book>>;

/// 读过的各份记录文件。
pub struct Books {
    /// 这个进程起来的时刻：代次里带着它，插件重启以后旧的游标对不上
    boot: String,
    /// 最近用过的排在后面
    books: Mutex<Vec<(PathBuf, Shared)>>,
}

impl Default for Books {
    fn default() -> Books {
        let now = (SystemTime::now().duration_since(SystemTime::UNIX_EPOCH))
            .map_or(0, |since| since.as_millis());
        Books {
            boot: format!("{now:x}"),
            books: Mutex::new(Vec::new()),
        }
    }
}

impl Books {
    /// `records.read`。没有这个文件：运行中的还没说第一句话，没在跑的是记录没了。
    pub fn read(&self, file: Option<&Path>, ask: &RecordsAsk) -> Reply<Records> {
        let Some(file) = file else {
            return Ok(Records {
                state: match ask.at {
                    Some(_) => RecordsState::Ok,
                    None => RecordsState::Gone,
                },
                r#gen: format!("{}-0", self.boot),
                tail: "0:0".into(),
                head: "0".into(),
                info: Some(RecInfo::default()),
                ..Records::default()
            });
        };
        let book = self.book(file);
        let mut book = book.lock().unwrap_or_else(|e| e.into_inner());
        (book.refresh()).map_err(|err| RpcError::other(format!("{}: {err}", file.display())))?;
        Ok(book.answer(&self.boot, ask))
    }

    /// 派出去、还在跑的几个子代理的记录在哪些目录。
    pub fn outside(&self, file: &Path) -> Vec<PathBuf> {
        let book = self.book(file);
        let book = book.lock().unwrap_or_else(|e| e.into_inner());
        (book.reader.iter().flat_map(|reader| &reader.agents))
            .filter(|agent| agent.log.starts_with("file:"))
            .filter_map(|agent| Some(sessions::local(&agent.log).parent()?.to_path_buf()))
            .collect()
    }

    /// 读到的最后一条是出错，这一轮还没写完：是哪一条、会算怎么停的。
    pub fn failing(&self, file: &Path) -> Option<(String, Stop)> {
        let book = self.book(file);
        let book = book.lock().unwrap_or_else(|e| e.into_inner());
        let (errors, stop) = book.reader.as_ref()?.failing.as_ref()?;
        Some((errors.last()?.clone(), *stop))
    }

    /// 这一轮里还没做完的几条；读不成的是空的。
    pub fn waiting(&self, file: &Path) -> Vec<Item> {
        let book = self.book(file);
        let mut book = book.lock().unwrap_or_else(|e| e.into_inner());
        if book.refresh().is_err() {
            return Vec::new();
        }
        let items = || book.items.list.iter().map(|entry| &entry.rec.item);
        let said = (items().rev()).position(|item| matches!(item.body, Body::User { .. }));
        let turn = items().rev().take(said.unwrap_or(usize::MAX));
        turn.filter(|item| item.running()).cloned().collect()
    }

    fn book(&self, file: &Path) -> Shared {
        let mut books = self.books.lock().unwrap_or_else(|e| e.into_inner());
        let known = books.iter().position(|(path, _)| path == file);
        let one = match known {
            Some(at) => books.remove(at),
            None => (file.to_path_buf(), Arc::new(Mutex::new(Book::new(file)))),
        };
        let book = one.1.clone();
        books.push(one);
        if books.len() > KEPT {
            books.remove(0);
        }
        book
    }
}

/// 整份读一遍出的条目（搜对话用）。
pub fn items(file: &Path) -> std::io::Result<impl Iterator<Item = Item> + use<>> {
    let mut book = Book::new(file);
    book.refresh()?;
    Ok(book.items.list.into_iter().map(|entry| entry.rec.item))
}

/// 一行 → 一条；空行、写坏了的是 None。
fn parse(line: &[u8]) -> Option<Value> {
    let entry: Value = serde_json::from_slice(line).ok()?;
    entry.is_object().then_some(entry)
}

/// 文件开头（`end`：末尾）这么多字节里的各条，切断了的那一行不要。读不了是空的。
pub fn peek(file: &Path, bytes: u64, end: bool) -> Vec<Value> {
    let read = || -> std::io::Result<(Vec<u8>, bool)> {
        let mut file = File::open(file)?;
        let size = file.metadata()?.len();
        let from = if end { size.saturating_sub(bytes) } else { 0 };
        file.seek(SeekFrom::Start(from))?;
        let mut some = Vec::new();
        file.take(bytes).read_to_end(&mut some)?;
        Ok((some, from > 0))
    };
    let Ok((some, cut)) = read() else {
        return Vec::new();
    };
    let lines = some.split_inclusive(|byte| *byte == b'\n');
    (lines.skip(usize::from(cut)))
        .filter(|line| line.ends_with(b"\n"))
        .filter_map(parse)
        .collect()
}

/// 只读一行里要的几样；不是一条的是 None。
fn glance<'a, T: Deserialize<'a>>(line: &'a [u8]) -> Option<T> {
    // 数组也能读成结构体
    let entry = line.trim_ascii_start().starts_with(b"{");
    entry.then(|| serde_json::from_slice(line).ok()).flatten()
}

/// 文件里头一条。
pub fn opening(file: &Path) -> Option<Value> {
    let mut reader = BufReader::new(File::open(file).ok()?.take(OPENING));
    let mut line = Vec::new();
    while reader.read_until(b'\n', &mut line).ok()? > 0 && line.ends_with(b"\n") {
        if let Some(entry) = parse(&line) {
            return Some(entry);
        }
        line.clear();
    }
    None
}

/// 第 `step` 步附的图：回退过的对话里一步可能有几份，后写的算数。
pub fn media(file: &Path, step: i64) -> Option<Vec<Value>> {
    #[derive(Deserialize)]
    struct Step {
        step_index: i64,
        #[serde(default)]
        media: Vec<Value>,
    }
    let mut lines = Lines::new(&File::open(file).ok()?, 0, Vec::new()).ok()?;
    let mut found = None;
    while let Some(line) = lines.next().ok()? {
        if let Some(one) = glance::<Step>(line)
            && one.step_index == step
        {
            found = Some(one.media);
        }
    }
    found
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
    missing: bool,
    /// 接着读用的；上次读到一半出了错的没有，要从头来
    reader: Option<Reader>,
    /// 读到了哪
    at: u64,
    /// 它前面的 [`SEAM`] 个字节
    seam: Vec<u8>,
}

/// 从 `at` 起一行行读，没写完的最后一行不要。
struct Lines {
    file: BufReader<File>,
    line: Vec<u8>,
    at: u64,
    seam: Vec<u8>,
}

impl Lines {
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

    fn next(&mut self) -> std::io::Result<Option<&[u8]>> {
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

/// 各步写在哪：第几步、从哪起、多长。回退过的只留最后写的那份：后面的步号不比它大的都不算数了。
fn kept_steps(file: &File) -> std::io::Result<Vec<(i64, u64, usize)>> {
    #[derive(Deserialize)]
    struct Step {
        step_index: i64,
    }
    let mut kept: Vec<(i64, u64, usize)> = Vec::new();
    let mut lines = Lines::new(file, 0, Vec::new())?;
    loop {
        let from = lines.at;
        let Some(line) = lines.next()? else {
            return Ok(kept);
        };
        if let Some(Step { step_index }) = glance(line) {
            while kept.last().is_some_and(|(step, ..)| *step >= step_index) {
                kept.pop();
            }
            kept.push((step_index, from, line.len()));
        }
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
            missing: false,
            reader: None,
            at: 0,
            seam: Vec::new(),
        }
    }

    /// 文件变了就接着读。
    fn refresh(&mut self) -> std::io::Result<()> {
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
        if self.stamp == Some(stamp) {
            // 主对话没动，派出去的可能又做了几步、停掉了
            self.items.epoch += 1;
            let subs = (self.reader.as_mut()).map(|one| one.going(&mut self.items));
            match self.items.info.subs != subs && subs.is_some() {
                true => {
                    self.items.info.subs = subs;
                    self.info_changed = self.items.epoch;
                }
                false => self.items.epoch -= 1,
            }
            return Ok(());
        }
        let same = self.stamp.is_some_and(|old| old.id == stamp.id);
        if !same {
            self.items.spoken.clear();
        }
        let follows = same && self.at <= stamp.size;
        let info = self.items.info.clone();
        self.items.epoch += 1;
        if !(follows && self.more(&file)?) {
            self.again(&file)?;
        }
        let at = (stamp.at).and_then(|at| at.duration_since(SystemTime::UNIX_EPOCH).ok());
        if let (Some(reader), Some(at)) = (&self.reader, at) {
            reader.written(&mut self.items, at.as_millis() as u64);
        }
        if let Some(reader) = &mut self.reader {
            self.items.info.subs = Some(reader.going(&mut self.items));
            self.items.info.background = Some(reader.jobs(&self.items));
        }
        if self.items.info != info {
            self.info_changed = self.items.epoch;
        }
        self.stamp = Some(stamp);
        Ok(())
    }

    /// 接着上次的往下读。接不上回假。
    fn more(&mut self, file: &File) -> std::io::Result<bool> {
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
                && !reader.add(&mut self.items, &entry)
            {
                return Ok(false);
            }
        }
        (self.at, self.seam) = (lines.at, lines.seam);
        self.reader = Some(reader);
        Ok(true)
    }

    /// 从头读一遍，没变的条目照旧。
    fn again(&mut self, file: &File) -> std::io::Result<()> {
        let (epoch, spoken) = (self.items.epoch, std::mem::take(&mut self.items.spoken));
        let fresh = || Items {
            epoch,
            spoken: spoken.clone(),
            ..Items::default()
        };
        let (mut items, mut reader) = (fresh(), Reader::new());
        let mut lines = Lines::new(file, 0, Vec::new())?;
        let mut turned = false;
        while let Some(line) = lines.next()? {
            // 回退过的接着看完有多长，再照算数的那几步读
            if !turned && let Some(entry) = parse(line) {
                turned = !reader.add(&mut items, &entry);
            }
        }
        if turned {
            (items, reader) = (fresh(), Reader::new());
            let mut line = Vec::new();
            let mut from = file;
            // 第一遍读完以后写的下次再读
            let kept = kept_steps(file)?
                .into_iter()
                .filter(|(_, at, _)| *at < lines.at);
            for (_, at, len) in kept {
                line.resize(len, 0);
                from.seek(SeekFrom::Start(at))?;
                from.read_exact(&mut line)?;
                if let Some(entry) = parse(&line) {
                    reader.add(&mut items, &entry);
                }
            }
        }
        let old = std::mem::replace(&mut self.items, items);
        if !self.items.follow(old.list) {
            self.generation += 1;
        }
        (self.at, self.seam) = (lines.at, lines.seam);
        self.reader = Some(reader);
        Ok(())
    }

    /// 先 [`Self::refresh`]。
    fn answer(&self, boot: &str, ask: &RecordsAsk) -> Records {
        let generation = format!("{boot}-{}", self.generation);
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
                let start = ask
                    .head
                    .as_deref()
                    .and_then(|head| head.parse::<usize>().ok());
                let Some(start) = start.filter(|start| *start <= list.len()) else {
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
