//! 读 Claude Code 存的记录（`projects/<目录>/<会话号>.jsonl`，一行一条 JSON），出对话的条目。
//!
//! 记录的写法（2.1.347～2.1.353 上核对过）：
//!
//! - 对话里的行（`user`、`assistant`、`system`、`attachment`）带 `uuid` 和 `parentUuid`，连成一棵树。
//!   回退、改写以后旧的那一支还留在文件里：**只给当前这一支**，从最后一行顺着父编号往回找。压缩
//!   对话处（`compact_boundary`）父编号是空的，另有 `logicalParentUuid` 接回压缩前的。
//! - 同时发出的几个工具调用，结果行的父编号各指各的调用，有的不在这一支上：结果按调用编号
//!   （`tool_use_id`）对回去，不靠它在不在这一支上。
//! - 一轮结束有专门的一行（`system` 的 `turn_duration`）；被打断的是一行 `[Request interrupted by user`；
//!   接口报错是一行带 `isApiErrorMessage` 的回答。都没有、文件到头了：这一轮还没写完整。
//! - 人在终端里敲的 `!命令` 是两行 `user`：`<bash-input>命令</bash-input>`（原文），跑完了的
//!   `<bash-stdout>…</bash-stdout><bash-stderr>…</bash-stderr>`（`<`、`>`、`&` 转义过）。模型接着答的，后一行
//!   带 `turnPosition`。
//! - 别的行（请求的存档、文件快照、标题、权限模式）没有 `uuid`，不在树上。
//!
//! 文件能有几百 MB：记住读到哪，只读新增的行；树上只记每行在文件里的位置，用到时再读那一行。

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use fr_core::agent::{Body, Fail, Item, ItemStatus, ToolClass, same_words};
use fr_core::i18n::tr;
use fr_plugin::proto::{
    ContextUse, ReadMode, RecInfo, RecItem, RecQueued, Records, RecordsAsk, RecordsState, Stop,
};
use fr_plugin::recent::Recent;
use serde::Deserialize;
use serde_json::Value;

use crate::launch::unified_mode;
use crate::tools;

mod jobs;
mod subs;

pub use subs::record_of as sub_record;

/// 一次最多给这么多条
const PAGE: usize = 200;
/// 后台任务的总结最多写这么多字
const SUMMARY_MAX: usize = 120;
/// 人敲的命令在 [`Reader::tools`] 里的编号
const TYPED: &str = "bash-input";
/// 起子任务的调用，结果里写着这几种的是起在后台、起了名字的
const BEHIND: [&str; 2] = ["async_launched", "teammate_spawned"];
/// 拿文件开头这么多字节认「还是不是原来那一份」
const HEAD: usize = 256;

/// 各个记录文件读到哪了。
#[derive(Default)]
pub struct Books(Recent<Book>);

impl Books {
    /// `records.read`。`path` 是 None：认出了会话、记录还没建（刚开、还没说话）。
    pub fn read(&self, path: Option<&Path>, ask: &RecordsAsk) -> Records {
        let Some(path) = path else {
            return Records {
                r#gen: format!("{}-none", self.0.boot()),
                tail: "0:0".into(),
                head: "0".into(),
                info: Some(RecInfo::default()),
                ..Records::default()
            };
        };
        let (mark, book) = self.0.get(path, || Book::new(path));
        let mut book = book.lock().unwrap_or_else(|e| e.into_inner());
        book.refresh();
        book.answer(&mark, ask)
    }
}

/// 一轮没有回复时程序补的占位
const QUIET: &str = "No response requested.";

/// 模型说的话：文字块，和干活途中说的（记成思考块，这一行的 `thinkingDisplay` 是 `updates`）。`row` 是
/// 整行，`block` 是里面的一块。别的思考块不是。
///
/// 后台任务叫醒的一轮没什么要说的，程序自己补一句 [`QUIET`]，终端里不显示：也不算说了话。
pub(crate) fn spoken<'a>(row: &Value, block: &'a Value) -> Option<&'a str> {
    match block["type"].as_str()? {
        "text" => (block["text"].as_str())
            .filter(|text| text.trim() != QUIET || row["message"]["model"] != "<synthetic>"),
        "thinking" if row["thinkingDisplay"] == "updates" => block["thinking"].as_str(),
        _ => None,
    }
}

/// 现在这一支上，原文里 `wanted` 认的那几行出的条目；会话信息只有标题（没有的是头一句话）、目录。搜对话
/// 用：记录能有几百 MB，别的行只看接在哪，不解析。
pub fn matching(path: &Path, wanted: impl Fn(&[u8]) -> bool) -> (Vec<Item>, RecInfo) {
    let mut book = Book::new(path);
    let Ok(mut file) = File::open(path) else {
        return Default::default();
    };
    let mut marked = HashSet::new();
    let mut lines = BufReader::with_capacity(1 << 20, &mut file);
    let mut line = Vec::new();
    while lines.read_until(b'\n', &mut line).is_ok() && line.last() == Some(&b'\n') {
        let start = book.offset;
        book.offset += line.len() as u64;
        if let Some(index) = book.scan(start, &line)
            && wanted(&line)
        {
            marked.insert(index);
        }
        line.clear();
    }
    drop(lines);
    let chain = book.branch().map_or(Vec::new(), |(_, chain)| chain);
    let mut read = |rows: &mut Reader, index: usize| {
        if let Some(value) = read_row(&mut file, &book.nodes[index]) {
            rows.line(&value);
        }
    };
    let mut rows = Reader::default();
    for &index in chain.iter().filter(|index| marked.contains(index)) {
        read(&mut rows, index);
    }
    let title = book.custom_title.clone().or_else(|| book.title.clone());
    let title = title.or_else(|| {
        let mut head = Reader::default();
        chain.iter().find_map(|&index| {
            read(&mut head, index);
            head.items
                .iter()
                .find_map(|entry| match &entry.rec.item.body {
                    Body::User { text, .. } => {
                        Some(text.lines().next()?.chars().take(80).collect())
                    }
                    _ => None,
                })
        })
    });
    let info = RecInfo {
        title,
        cwd: rows.info.cwd.take(),
        ..RecInfo::default()
    };
    let items = rows.items.into_iter().map(|entry| entry.rec.item);
    (items.collect(), info)
}

/// 树上的一行。
struct Node {
    parent: Option<String>,
    logical: Option<String>,
    /// 在文件里从哪到哪
    offset: u64,
    len: usize,
    /// 只带工具结果的一行
    result: bool,
}

/// 一行里先读的这几样（别的字段跳过，不展开）。
#[derive(Deserialize)]
struct Head {
    #[serde(rename = "type")]
    kind: Option<String>,
    uuid: Option<String>,
    #[serde(rename = "parentUuid")]
    parent: Option<String>,
    #[serde(rename = "logicalParentUuid")]
    logical: Option<String>,
    #[serde(rename = "isSidechain", default)]
    side: bool,
    #[serde(rename = "aiTitle")]
    ai_title: Option<String>,
    #[serde(rename = "customTitle")]
    custom_title: Option<String>,
    #[serde(rename = "permissionMode")]
    permission: Option<String>,
}

/// 一个记录文件。
struct Book {
    path: PathBuf,
    /// 是子任务的记录：各行都带 `isSidechain`
    side: bool,
    /// 读到哪（只到最后一个完整的行）
    offset: u64,
    /// 文件开头的一小段
    head: Vec<u8>,
    existed: bool,
    gone: bool,
    nodes: Vec<Node>,
    by_uuid: HashMap<String, usize>,
    /// 调用编号 → 带着它的结果的那一行
    results: HashMap<String, usize>,
    /// 当前这一支，从头到尾
    chain: Vec<usize>,
    /// 这一支的末尾之后来的结果行：下一行的父编号指着它们也算接在末尾
    tips: HashSet<usize>,
    reader: Reader,
    /// 第几代：换了一支、文件换了一份时加一
    generation: u64,
    /// 每次读到变化加一；条目记着自己最后一次变是在哪一次
    epoch: u64,
    title: Option<String>,
    custom_title: Option<String>,
    title_changed: u64,
    subs: subs::Subs,
    jobs: jobs::Jobs,
    jobs_changed: u64,
}

impl Book {
    fn new(path: &Path) -> Book {
        let side = (path.parent()).is_some_and(|dir| dir.ends_with(subs::DIR));
        Book {
            path: path.to_path_buf(),
            side,
            offset: 0,
            head: Vec::new(),
            existed: false,
            gone: false,
            nodes: Vec::new(),
            by_uuid: HashMap::new(),
            results: HashMap::new(),
            chain: Vec::new(),
            tips: HashSet::new(),
            reader: Reader {
                side,
                ..Reader::default()
            },
            generation: 1,
            epoch: 0,
            title: None,
            custom_title: None,
            title_changed: 0,
            subs: subs::Subs::new(path),
            jobs: jobs::Jobs::default(),
            jobs_changed: 0,
        }
    }

    /// 从头再来（文件换了一份）。
    fn reset(&mut self) {
        let generation = self.generation + 1;
        let epoch = self.epoch;
        *self = Book::new(&self.path.clone());
        self.generation = generation;
        self.epoch = epoch;
        self.existed = true;
    }

    /// 读新增的行，再把子任务做的事挂到起它的那次调用上。
    fn refresh(&mut self) {
        let fed = self.feed();
        let moved = self.subs.refresh();
        if !fed && !moved {
            return;
        }
        let mut bumped = fed;
        let mut going = Vec::new();
        for (id, task) in self.subs.tasks() {
            let call = task.call.as_ref().or_else(|| self.reader.born.get(id));
            let Some(call) = call else {
                if task.forked() {
                    going.push(task.listed(id));
                }
                continue;
            };
            let entry =
                (self.reader.agents.get(call)).and_then(|&at| self.reader.items.get_mut(at));
            let Some(entry) = entry else {
                continue;
            };
            // 起在后台的调用马上就有结果，做完、被停下另有一条通知；别的调用有了结果就是完了
            let over = match self.reader.behind.get(call) {
                Some(over) => *over >= task.last(),
                None => entry.rec.item.status != ItemStatus::Running,
            };
            if !task.done() && !over {
                going.push(task.listed(id));
            }
            let Body::Tool { sub, output, .. } = &mut entry.rec.item.body else {
                continue;
            };
            let now = Some(task.sub(id));
            let report = task.report().filter(|_| output.is_empty());
            if *sub == now && report.is_none() {
                continue;
            }
            *sub = now;
            if let Some(report) = report {
                *output = tools::tail(report, tools::OUTPUT_MAX);
            }
            if !bumped {
                self.epoch += 1;
                self.reader.epoch = self.epoch;
                bumped = true;
            }
            entry.rec.rev += 1;
            entry.changed = self.epoch;
        }
        going.sort_by(|a, b| (a.talk.at, &a.talk.id).cmp(&(b.talk.at, &b.talk.id)));
        if self.reader.info.subs.as_ref() != Some(&going) {
            if !bumped {
                self.epoch += 1;
                self.reader.epoch = self.epoch;
            }
            self.reader.info.subs = Some(going);
            self.reader.info_changed = self.epoch;
        }
    }

    /// 读记录文件里新增的行。读到了返回 true。
    fn feed(&mut self) -> bool {
        let Ok(mut file) = File::open(&self.path) else {
            self.gone = self.existed;
            return false;
        };
        self.existed = true;
        self.gone = false;
        let len = file.metadata().map_or(0, |meta| meta.len());
        let mut head = vec![0; HEAD.min(len as usize)];
        if file.read_exact(&mut head).is_err() {
            return false;
        }
        // 变短了、开头不一样了：不是原来那一份
        if len < self.offset || !head.starts_with(&self.head) {
            self.reset();
        }
        self.head = head;
        if len == self.offset || file.seek(SeekFrom::Start(self.offset)).is_err() {
            return false;
        }
        self.epoch += 1;
        self.reader.epoch = self.epoch;
        let first = self.chain.is_empty();
        let mut reader = BufReader::with_capacity(256 * 1024, &mut file);
        let mut line = Vec::new();
        let mut stray = false;
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            // 没写完的一行：下次再读
            if line.last() != Some(&b'\n') {
                break;
            }
            let start = self.offset;
            self.offset += line.len() as u64;
            let Some(index) = self.scan(start, &line) else {
                continue;
            };
            // 第一次读：先把整棵树记下来，读完再找当前这一支
            if !first && !stray {
                stray = !self.place(index, &line);
            }
        }
        drop(reader);
        if first || stray {
            self.rebuild(&mut file);
        }
        self.reader.after_feed();
        true
    }

    /// 一行：记进树里，返回它是第几个；不在树上的（没有 `uuid`、子任务的）是 None。
    fn scan(&mut self, start: u64, line: &[u8]) -> Option<usize> {
        let head: Head = serde_json::from_slice(line).ok()?;
        let Some(uuid) = head.uuid else {
            match head.kind.as_deref() {
                Some("ai-title") if head.ai_title != self.title => {
                    self.title = head.ai_title;
                    self.title_changed = self.epoch;
                }
                Some("custom-title") if head.custom_title != self.custom_title => {
                    self.custom_title = head.custom_title;
                    self.title_changed = self.epoch;
                }
                Some("permission-mode") => {
                    if let Some(mode) = head.permission {
                        self.reader.set_mode(&mode);
                    }
                }
                Some("queue-operation") => {
                    if let Ok(value) = serde_json::from_slice::<Value>(line) {
                        self.reader.queue_moved(&value);
                    }
                }
                _ => {}
            }
            return None;
        };
        if head.side != self.side {
            return None;
        }
        if matches!(head.kind.as_deref(), Some("user" | "attachment")) && self.jobs.read(line) {
            self.jobs_changed = self.epoch;
        }
        let index = self.nodes.len();
        let mut result = false;
        if head.kind.as_deref() == Some("user") {
            for id in tool_result_ids(line) {
                result = true;
                self.results.insert(id, index);
            }
            // 既有结果又有人说的话的一行（少见）当普通的行
            result = result && !speaks(line);
        }
        self.by_uuid.insert(uuid, index);
        self.nodes.push(Node {
            parent: head.parent,
            logical: head.logical,
            offset: start,
            len: line.len(),
            result,
        });
        Some(index)
    }

    /// 新来的一行接到这一支上。接不上（父编号不指着末尾：回退、改写了）返回 false，要重新找一遍。
    fn place(&mut self, index: usize, line: &[u8]) -> bool {
        // 结果行：按调用编号对回去，不管它的父编号；之后的行可能接在它后面
        if self.nodes[index].result {
            if let Ok(value) = serde_json::from_slice::<Value>(line) {
                self.reader.line(&value);
            }
            self.tips.insert(index);
            return true;
        }
        let joins = {
            let node = &self.nodes[index];
            let lookup = |uuid: &Option<String>| uuid.as_ref().and_then(|u| self.by_uuid.get(u));
            let at_tip = |uuid: &Option<String>| match lookup(uuid) {
                Some(parent) => self.chain.last() == Some(parent) || self.tips.contains(parent),
                None => false,
            };
            match (&node.parent, &node.logical) {
                (Some(_), _) => at_tip(&node.parent),
                // 压缩对话处：接回压缩前的；压缩前的那一行不在文件里也算接上
                (None, Some(_)) => at_tip(&node.logical) || lookup(&node.logical).is_none(),
                (None, None) => false,
            }
        };
        if !joins {
            return false;
        }
        self.chain.push(index);
        self.tips.clear();
        if let Ok(value) = serde_json::from_slice::<Value>(line) {
            self.reader.line(&value);
        }
        true
    }

    /// 当前这一支：末尾是哪一行（不算只带结果的），从头到尾是哪几行。
    fn branch(&self) -> Option<(usize, Vec<usize>)> {
        let leaf = (0..self.nodes.len())
            .rev()
            .find(|&at| !self.nodes[at].result)?;
        let mut chain = Vec::new();
        let mut seen = HashSet::new();
        let mut at = Some(leaf);
        while let Some(index) = at {
            if !seen.insert(index) {
                break;
            }
            chain.push(index);
            let node = &self.nodes[index];
            let lookup =
                |uuid: &Option<String>| uuid.as_ref().and_then(|u| self.by_uuid.get(u)).copied();
            at = match (&node.parent, &node.logical) {
                (Some(_), _) => lookup(&node.parent),
                // 压缩前的那一行不在文件里：接到文件里它前面最近的一行（压缩是在当时的末尾做的）
                (None, Some(_)) => lookup(&node.logical)
                    .or_else(|| (0..index).rev().find(|&before| !self.nodes[before].result)),
                (None, None) => None,
            };
        }
        chain.reverse();
        Some((leaf, chain))
    }

    /// 重新找当前这一支：从最后一行（不算只带结果的）顺着父编号往回，再从头读一遍出条目。条目和
    /// 原来的对得上（原来的都在、先后没变，只是后面多了）就还是这一代，不然换代。
    fn rebuild(&mut self, file: &mut File) {
        let Some((leaf, chain)) = self.branch() else {
            return;
        };
        let old = std::mem::take(&mut self.reader);
        let mut reader = Reader {
            epoch: self.epoch,
            side: self.side,
            ..Reader::default()
        };
        reader.info.subs = old.info.subs.clone();
        // 权限模式记在树外面的行里，读的时候已经收过了
        if let Some(mode) = &old.mode {
            reader.set_mode(mode);
        }
        let on_chain: HashSet<usize> = chain.iter().copied().collect();
        let mut tried: HashSet<String> = HashSet::new();
        for &index in &chain {
            if let Some(value) = read_row(file, &self.nodes[index]) {
                reader.line(&value);
            }
            // 这一行发出的调用里，结果不在这一支上的：按编号去找，现在就对回去（等到一轮结束就晚了）
            let waiting: Vec<String> = (reader.tools.keys())
                .filter(|id| !tried.contains(*id))
                .cloned()
                .collect();
            for id in waiting {
                if let Some(&from) = self.results.get(&id)
                    && !on_chain.contains(&from)
                    && let Some(value) = read_row(file, &self.nodes[from])
                {
                    reader.results_only(&value);
                }
                tried.insert(id);
            }
        }
        self.tips = (leaf + 1..self.nodes.len())
            .filter(|&at| self.nodes[at].result)
            .collect();
        self.chain = chain;
        // 排着队的也记在树外面的行里。轮到的是哪一句，照条目里有的认
        reader.queue = old.queue.clone();
        reader.lined = old.lined;
        reader.taken = old.taken;
        reader.list_queue();
        for at in 0..reader.items.len() {
            if reader.taken == 0 {
                break;
            }
            let item = &reader.items[at].rec.item;
            if let Body::User { text, .. } = &item.body {
                let (text, at) = (text.clone(), item.at);
                reader.heard(&text, at);
            }
        }
        // 和原来的比
        let same = old.items.len() <= reader.items.len()
            && (old.items.iter().zip(&reader.items)).all(|(a, b)| a.rec.item.id == b.rec.item.id);
        if !same {
            self.generation += 1;
        } else {
            for (new, old) in reader.items.iter_mut().zip(&old.items) {
                if content_eq(&new.rec, &old.rec) {
                    new.rec.rev = old.rec.rev;
                    new.changed = old.changed;
                } else {
                    new.rec.rev = old.rec.rev + 1;
                }
            }
            if reader.info == old.info {
                reader.info_changed = old.info_changed;
            }
        }
        self.reader = reader;
    }

    fn answer(&self, mark: &str, ask: &RecordsAsk) -> Records {
        let generation = format!("{mark}-{}", self.generation);
        let mut out = Records {
            r#gen: generation.clone(),
            open_turn: self.reader.open && !self.reader.ended,
            ..Records::default()
        };
        if self.gone {
            out.state = RecordsState::Gone;
            return out;
        }
        let entries = &self.reader.items;
        let limit = match ask.limit {
            0 => PAGE,
            limit => limit.min(2000),
        };
        let pick = |from: usize, to: usize| -> Vec<RecItem> {
            entries[from..to]
                .iter()
                .map(|entry| entry.rec.clone())
                .collect()
        };
        match ask.mode {
            ReadMode::Open => {
                let start = entries.len().saturating_sub(limit);
                out.items = pick(start, entries.len());
                out.head = start.to_string();
                out.tail = format!("{}:{start}", self.epoch);
                out.more_before = start > 0;
                out.info = Some(self.info());
            }
            // 这一代没了：只回现在的代次，kuaid 看到对不上就重新 open
            _ if ask.r#gen.as_deref() != Some(generation.as_str()) => {}
            ReadMode::Tail => {
                let cursor = ask.tail.as_deref().and_then(|tail| {
                    let (epoch, floor) = tail.split_once(':')?;
                    Some((epoch.parse::<u64>().ok()?, floor.parse::<usize>().ok()?))
                });
                let Some((epoch, floor)) = cursor.filter(|(_, floor)| *floor <= entries.len())
                else {
                    out.state = RecordsState::Cursor;
                    return out;
                };
                out.items = (entries[floor..].iter())
                    .filter(|entry| entry.changed > epoch)
                    .map(|entry| entry.rec.clone())
                    .collect();
                out.tail = format!("{}:{floor}", self.epoch);
                let changed =
                    (self.reader.info_changed.max(self.title_changed)).max(self.jobs_changed);
                if changed > epoch {
                    out.info = Some(self.info());
                }
            }
            ReadMode::Before => {
                let start = (ask.head.as_deref())
                    .and_then(|head| head.parse::<usize>().ok())
                    .filter(|start| *start <= entries.len());
                let Some(start) = start else {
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

    fn info(&self) -> RecInfo {
        RecInfo {
            title: self.custom_title.clone().or_else(|| self.title.clone()),
            background: Some(self.jobs.list()),
            ..self.reader.info.clone()
        }
    }
}

/// 它说到了用量上限（`You've hit your limit · resets 3pm`）。
pub fn limited(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.contains("limit") && (lower.contains("reset") || lower.contains("usage"))
}

/// 读文件里的那一行。
fn read_row(file: &mut File, node: &Node) -> Option<Value> {
    file.seek(SeekFrom::Start(node.offset)).ok()?;
    let mut bytes = vec![0; node.len];
    file.read_exact(&mut bytes).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// 这一行里各个工具结果对的调用编号。直接在原文里找 `"tool_use_id":"…"`：JSON 的字符串里引号都是
/// 转义过的，这串字不会出现在别的字段的内容里；结果的内容可能很大，不为了几个编号把它整个展开。
fn tool_result_ids(line: &[u8]) -> Vec<String> {
    const KEY: &[u8] = b"\"tool_use_id\":\"";
    let mut ids = Vec::new();
    let mut at = 0;
    while let Some(found) = find(&line[at..], KEY) {
        let from = at + found + KEY.len();
        let Some(len) = line[from..].iter().position(|byte| *byte == b'"') else {
            break;
        };
        if let Ok(id) = std::str::from_utf8(&line[from..from + len]) {
            ids.push(id.to_string());
        }
        at = from + len;
    }
    ids
}

/// 带着结果的一行里另有人说的话、附的图。结果自己的内容也是一组文字块、图（子任务、MCP 工具的）：只看最外层。
fn speaks(line: &[u8]) -> bool {
    let kinds = ["text", "image"];
    let has = |kind: &&str| find(line, format!("\"{kind}\"").as_bytes()).is_some();
    if !kinds.iter().any(has) {
        return false;
    }
    let value: Value = serde_json::from_slice(line).unwrap_or_default();
    let blocks = value["message"]["content"].as_array();
    (blocks.into_iter().flatten())
        .any(|block| (block["type"].as_str()).is_some_and(|kind| kinds.contains(&kind)))
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    memchr::memmem::find(haystack, needle)
}

/// 两条除了修订号以外一样。
fn content_eq(a: &RecItem, b: &RecItem) -> bool {
    a.item == b.item && a.stop == b.stop
}

struct Entry {
    rec: RecItem,
    /// 最后一次变是在第几次读的时候
    changed: u64,
}

/// 顺着当前这一支一行行读，出条目。
#[derive(Default)]
struct Reader {
    items: Vec<Entry>,
    /// 等结果的调用：编号 → 在 `items` 里的位置
    tools: HashMap<String, usize>,
    /// 起子任务的调用：编号 → 在 `items` 里的位置
    agents: HashMap<String, usize>,
    /// 子任务的编号 → 起它的调用（调用的结果里写着）
    born: HashMap<String, String>,
    /// 起在后台的调用 → 最近一次说它做完、停下了是什么时候（没有是 0）
    behind: HashMap<String, u64>,
    /// 读的是子任务的记录；它说完了（没有「一轮结束」那一行）
    side: bool,
    ended: bool,
    turn: u32,
    /// 这一轮从什么时候开始、最近一行的时刻
    started: u64,
    last: u64,
    /// 这一轮开着（还没读到它结束）
    open: bool,
    /// 这一轮里有过回答
    replied: bool,
    /// 刚才那条本地命令不写进对话，它的结果也不写
    hushed: bool,
    count: u64,
    epoch: u64,
    info: RecInfo,
    info_changed: u64,
    /// 记录里记的权限模式（Claude Code 的写法）
    mode: Option<String>,
    /// 排着队、还没交给模型的：人说的话，还有后台任务的结果、别的会话捎来的话。没读到过进队出队的行（老版本
    /// 不写）是 None
    queue: Option<Vec<Lined>>,
    /// 一共进过几次队
    lined: u64,
    /// 里面有几个已经轮到了，还不知道是哪几个（[`Reader::queue_moved`]）
    taken: usize,
}

/// 排着队的一句。
#[derive(Clone)]
struct Lined {
    id: String,
    at: u64,
    /// 闲着时说的马上就交给模型，不写内容；压缩对话时说的（要排到压缩完）、别的会话捎来的也不写
    text: Option<String>,
    images: usize,
}

impl Lined {
    /// 内容是不是这个，空白不算。
    fn is(&self, text: Option<&str>) -> bool {
        match (&self.text, text) {
            (Some(own), Some(text)) => same_words(own, text),
            (own, text) => own.is_none() && text.is_none(),
        }
    }
}

impl Reader {
    /// 进队、出队。中途交给模型的（`remove`）写着内容；这一轮完了轮到的（`dequeue`）不写是哪一句，也不一定是排在
    /// 最前的：记下出去了几个，接着写的那句话对得出是哪一句（[`Reader::heard`]），对不出的等都出去了一起去掉。
    fn queue_moved(&mut self, value: &Value) {
        let queue = self.queue.get_or_insert_default();
        let said = (value["content"].as_str())
            .map(|text| fr_core::term_text::strip_images(&unwrap_pasted(text)));
        match value["operation"].as_str() {
            Some("enqueue") => {
                self.lined += 1;
                let (text, images) = said.map_or((None, 0), |(text, images)| (Some(text), images));
                queue.push(Lined {
                    id: format!("queue-{}", self.lined),
                    at: time_of(value).unwrap_or(self.last),
                    text,
                    images,
                });
            }
            Some("dequeue") => self.taken += 1,
            Some("remove") => {
                let own = said.as_ref().map(|(text, _)| text.as_str());
                let own = queue.iter().position(|one| one.is(own));
                if let Some(at) = own.or_else(|| queue.iter().position(|one| one.is(None))) {
                    queue.remove(at);
                }
            }
            Some("popAll") => {
                queue.clear();
                self.taken = 0;
            }
            _ => {}
        }
        self.list_queue();
    }

    /// 记录里有了 `at` 时说的这句话：不再排着。
    fn heard(&mut self, text: &str, at: u64) {
        // 中途交给模型的那一行写的是进队的时刻，早一点点
        let sound = |one: &Lined| one.is(Some(text)) && one.at <= at + 1000;
        let Some(queue) = self.queue.as_mut() else {
            return;
        };
        if let Some(at) = queue.iter().position(sound) {
            queue.remove(at);
            self.taken = self.taken.saturating_sub(1);
            self.list_queue();
        }
    }

    /// 人说的、还排着的写进会话信息，别的不列。没写内容的分不出是谁说的，留空列着。
    fn list_queue(&mut self) {
        let Some(queue) = &mut self.queue else {
            return;
        };
        if self.taken >= queue.len() {
            queue.clear();
            self.taken = 0;
        }
        let listed = (queue.iter()).filter_map(|one| {
            let text = one.text.as_deref().unwrap_or_default().trim();
            let ours = text.starts_with('<') && text.contains("</");
            let empty = one.text.is_some() && text.is_empty() && one.images == 0;
            (!ours && !empty).then(|| RecQueued {
                id: one.id.clone(),
                at: one.at,
                text: text.to_string(),
                images: one.images,
            })
        });
        let listed: Vec<RecQueued> = listed.collect();
        if self.info.queued.as_ref() != Some(&listed) {
            self.info.queued = Some(listed);
            self.info_changed = self.epoch;
        }
    }

    fn line(&mut self, value: &Value) {
        let at = time_of(value).unwrap_or(self.last);
        if let Some(cwd) = value["cwd"].as_str().filter(|cwd| !cwd.is_empty()) {
            self.note(|info| &mut info.cwd, cwd);
        }
        match value["type"].as_str() {
            Some("user") => self.user(value, at),
            Some("assistant") => self.assistant(value, at),
            Some("system") => self.system(value, at),
            Some("attachment") => self.attachment(value, at),
            _ => return,
        }
        self.last = self.last.max(at);
    }

    /// 只收这一行里的工具结果（结果不在当前这一支上的）。
    fn results_only(&mut self, value: &Value) {
        let at = time_of(value).unwrap_or(self.last);
        let mut seen = 0;
        for block in value["message"]["content"].as_array().into_iter().flatten() {
            match block["type"].as_str() {
                Some("tool_result") => {
                    let shots = shot_types(block);
                    let row = value["uuid"].as_str().map(|uuid| (uuid, seen));
                    seen += shots.len();
                    self.result(block, &value["toolUseResult"], at, row, &shots);
                }
                Some("image") => seen += 1,
                _ => {}
            }
        }
    }

    /// 一批读完：会话信息是哪一轮之后的。
    fn after_feed(&mut self) {
        if self.info.turn != self.turn && self.info_changed == self.epoch {
            self.info.turn = self.turn;
        }
    }

    fn note(&mut self, slot: impl Fn(&mut RecInfo) -> &mut Option<String>, value: &str) {
        let slot = slot(&mut self.info);
        if slot.as_deref() != Some(value) {
            *slot = Some(value.to_string());
            self.info_changed = self.epoch;
            self.info.turn = self.turn;
        }
    }

    fn set_mode(&mut self, native: &str) {
        if self.mode.as_deref() == Some(native) {
            return;
        }
        self.mode = Some(native.to_string());
        // 对不上统一的五个的（`dontAsk` 这类）不硬套
        let unified = unified_mode(native).map(str::to_string);
        if self.info.mode != unified {
            self.info.mode = unified;
            self.info_changed = self.epoch;
        }
    }

    fn user(&mut self, value: &Value, at: u64) {
        let mut texts = Vec::new();
        // 这一行里的图：第几张（连工具结果里的一起数，[`image`] 照它取）、类型
        let mut images: Vec<(usize, &str)> = Vec::new();
        let mut seen = 0;
        match &value["message"]["content"] {
            Value::String(text) => texts.push(text.as_str()),
            Value::Array(blocks) => {
                for block in blocks {
                    match block["type"].as_str() {
                        Some("tool_result") => {
                            let shots = shot_types(block);
                            let row = value["uuid"].as_str().map(|uuid| (uuid, seen));
                            seen += shots.len();
                            self.result(block, &value["toolUseResult"], at, row, &shots);
                        }
                        Some("text") => texts.extend(block["text"].as_str()),
                        Some("image") => {
                            let mime = block["source"]["media_type"].as_str().unwrap_or_default();
                            images.push((seen, mime));
                            seen += 1;
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        // 程序自己垫的话、压缩时垫的总结
        if value["isMeta"] == true || value["isCompactSummary"] == true {
            return;
        }
        if let Some(mode) = value["permissionMode"].as_str() {
            self.set_mode(mode);
        }
        let text = without_marks(&texts.join("\n"), images.len(), &value["imagePasteIds"]);
        let text = text.trim();
        if text.is_empty() && images.is_empty() {
            return;
        }
        if text.starts_with("[Request interrupted by user") {
            self.close_turn(Stop::Interrupted, None, at);
            return;
        }
        if let Some(out) = tools::local_output(text) {
            if std::mem::take(&mut self.hushed) {
                return;
            }
            if self.turn > 0 {
                let body = Body::notice(tools::keep_lines(&out), false);
                self.push(None, at, ItemStatus::Done, body);
            }
            // `/model` 这类本地命令：出了结果就是做完了，没有模型的回答
            if self.open && !self.replied {
                self.close_turn(Stop::Done, Some(0), at);
            }
            return;
        }
        if text.starts_with("<bash-stdout>") || text.starts_with("<bash-stderr>") {
            self.typed_output(text, at);
            // 不交给模型的（老版本）到这里就完了
            if value["turnPosition"].is_null() {
                self.close_turn(Stop::Done, None, at);
            }
            return;
        }
        let id = value["uuid"].as_str().map(str::to_string);
        if text.starts_with("<bash-input>")
            && let Some(command) = tag(text, TYPED)
        {
            self.typed(id, command, at);
            return;
        }
        // 派活的、别的子任务捎来的话
        let text = match self.side {
            true => {
                self.ended = false;
                handed(text)
            }
            false => text,
        };
        // 后台任务有了结果：不是人说的，程序接着干
        if value["origin"]["kind"] == "task-notification" || text.starts_with("<task-notification>")
        {
            let known = self.notified(text, at);
            self.begin_turn(at);
            if !known {
                self.push(id, at, ItemStatus::Done, summary(text));
            }
            return;
        }
        // `/model opus` 这类命令：记的是 `<command-name>…`，写成人敲的样子
        let text = match command_line(text) {
            // 重新连接 MCP 服务：不是对话，它和它的结果都不写（Kuai 替人点的也是这一条）
            Some(line) if line.starts_with("/mcp reconnect ") => {
                self.hushed = true;
                return;
            }
            Some(line) => line,
            None if text.starts_with('<') && text.contains("</") => return,
            // 没有行号的取不回图：只说有图
            None if text.is_empty() && id.is_none() => tr("[图片]").to_string(),
            None => text.to_string(),
        };
        self.begin_turn(at);
        let images = numbered(id.as_deref(), images);
        let body = Body::User { text, images };
        self.push(id, at, ItemStatus::Done, body);
    }

    /// 人在终端里敲的 `!命令`：敲的那句，和在跑的命令。
    fn typed(&mut self, id: Option<String>, command: &str, at: u64) {
        self.begin_turn(at);
        // 排着队的不带感叹号
        self.heard(command, at);
        let run = id.as_ref().map(|id| format!("{id}:run"));
        let said = Body::User {
            text: format!("!{command}"),
            images: Vec::new(),
        };
        self.push(id, at, ItemStatus::Done, said);
        let body = tools::tool_body("Bash", &serde_json::json!({ "command": command }));
        let index = self.push(run, at, ItemStatus::Running, body);
        self.tools.insert(TYPED.to_string(), index);
    }

    /// 它的输出。
    fn typed_output(&mut self, text: &str, at: u64) {
        let Some(index) = self.tools.remove(TYPED) else {
            return;
        };
        let part = |name| tag(text, name).map(unescape).unwrap_or_default();
        let detail = serde_json::json!({
            "stdout": part("bash-stdout"),
            "stderr": part("bash-stderr"),
        });
        let code = tag(text, "bash-exit-code").and_then(|code| code.parse().ok());
        let entry = &mut self.items[index];
        tools::apply_result(&mut entry.rec.item.body, "", &detail, false);
        if let Body::Command { exit, .. } = &mut entry.rec.item.body {
            *exit = code;
        }
        entry.rec.item.status = match code {
            Some(code) if code != 0 => ItemStatus::Failed,
            _ => ItemStatus::Done,
        };
        entry.rec.item.end = Some(at);
        entry.rec.rev += 1;
        entry.changed = self.epoch;
    }

    fn assistant(&mut self, value: &Value, at: u64) {
        let message = &value["message"];
        let line = value["uuid"].as_str().unwrap_or_default();
        let text_of = || {
            (message["content"].as_array().into_iter().flatten())
                .filter_map(|block| block["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        };
        if value["isApiErrorMessage"] == true {
            let text = text_of();
            let status = value["apiErrorStatus"].as_u64();
            let (fail, stop) = if limited(&text) {
                (Fail::Limit, Stop::Limit)
            } else if status == Some(401) || value["error"] == "authentication_failed" {
                (Fail::Auth, Stop::Auth)
            } else {
                (status.map_or(Fail::Other, Fail::of_status), Stop::Error)
            };
            let body = Body::failure(text, fail);
            self.push(Some(line.to_string()), at, ItemStatus::Done, body);
            self.last = self.last.max(at);
            self.close_turn(stop, None, at);
            return;
        }
        // 本地命令、出错时程序自己写的（不是模型写的 Markdown，按行排好的）
        let local = message["model"] == "<synthetic>";
        if !local {
            if let Some(model) = message["model"].as_str().filter(|m| !m.is_empty()) {
                self.note(|info| &mut info.model, model);
            }
            if let Some(effort) = value["effort"].as_str().filter(|e| !e.is_empty()) {
                self.note(|info| &mut info.effort, effort);
            }
            let usage = &message["usage"];
            let used = [
                "input_tokens",
                "cache_read_input_tokens",
                "cache_creation_input_tokens",
            ]
            .iter()
            .filter_map(|key| usage[*key].as_u64())
            .sum::<u64>();
            if used > 0 && self.info.context.map(|context| context.used) != Some(used) {
                self.info.context = Some(ContextUse { used, max: 0 });
                self.info_changed = self.epoch;
            }
        }
        // 一轮结束以后模型又接着写（后台任务叫醒的没有提示行）：新的一轮。程序自己写的不算
        if !self.open && !local {
            self.begin_turn(at);
        }
        self.replied = true;
        self.ended = self.side && message["stop_reason"] == "end_turn";
        for (index, block) in (message["content"].as_array().into_iter().flatten()).enumerate() {
            let id = format!("{line}:{index}");
            if let Some(text) = spoken(value, block) {
                if text.trim().is_empty() {
                    continue;
                }
                let text = match local {
                    true => tools::keep_lines(text),
                    false => text.trim_end().to_string(),
                };
                self.push(Some(id), at, ItemStatus::Done, Body::Assistant { text });
                continue;
            }
            match block["type"].as_str() {
                Some("thinking") => {
                    let text = block["thinking"].as_str().unwrap_or_default();
                    if text.trim().is_empty() {
                        continue;
                    }
                    let body = Body::Reasoning {
                        text: text.to_string(),
                        folded: false,
                    };
                    self.push(Some(id), at, ItemStatus::Done, body);
                }
                Some("tool_use") => {
                    let call = block["id"].as_str().map_or(id, str::to_string);
                    let name = block["name"].as_str().unwrap_or_default();
                    // 子任务交回的报告：当它说的最后一段话
                    if self.side && name == subs::HANDBACK {
                        let text = block["input"]["message"].as_str().unwrap_or_default();
                        let text = text.trim().to_string();
                        self.push(Some(call), at, ItemStatus::Done, Body::Assistant { text });
                        self.ended = true;
                        continue;
                    }
                    let mut body = tools::tool_body(name, &block["input"]);
                    if let Body::Sent { files, .. } = &mut body {
                        let cwd = value["cwd"].as_str().unwrap_or_default();
                        let attach = block["input"]["display"] == "attach";
                        tools::settle_sent(files, &call, cwd, attach);
                    }
                    let agent = matches!(
                        body,
                        Body::Tool {
                            class: ToolClass::Agent,
                            ..
                        }
                    );
                    let index = self.push(Some(call.clone()), at, ItemStatus::Running, body);
                    if agent {
                        self.agents.insert(call.clone(), index);
                    }
                    self.tools.insert(call, index);
                }
                _ => {}
            }
        }
    }

    fn system(&mut self, value: &Value, at: u64) {
        let id = value["uuid"].as_str().map(str::to_string);
        match value["subtype"].as_str() {
            Some("turn_duration") => {
                self.close_turn(Stop::Done, value["durationMs"].as_u64(), at);
            }
            Some("compact_boundary") => {
                let meta = match value["compactMetadata"].is_object() {
                    true => &value["compactMetadata"],
                    false => &value["compact_metadata"],
                };
                let before = meta["preTokens"].as_u64().or(meta["pre_tokens"].as_u64());
                let after = meta["postTokens"].as_u64().or(meta["post_tokens"].as_u64());
                let note = || fr_core::agent_view::compacted_note(before, after);
                self.push(id, at, ItemStatus::Done, Body::note(note, false));
            }
            // 本地命令（`/clear`、`/model`）的输出：2.1.353 记成这样一行（更早的是一行 `user`）
            Some("local_command") => {
                let content = value["content"].as_str().unwrap_or_default().trim();
                if !content.starts_with("<local-command-std") || std::mem::take(&mut self.hushed) {
                    return;
                }
                if let Some(out) = tools::local_output(content) {
                    let body = Body::notice(tools::keep_lines(&out), false);
                    self.push(id, at, ItemStatus::Done, body);
                }
                // 出了结果就是做完了，没有模型的回答
                if self.open && !self.replied {
                    self.close_turn(Stop::Done, Some(0), at);
                }
            }
            Some("informational") => {
                let Some(text) = value["content"].as_str().filter(|t| !t.trim().is_empty()) else {
                    return;
                };
                let body = Body::notice(text, value["level"] == "warning");
                self.push(id, at, ItemStatus::Done, body);
            }
            _ => {}
        }
    }

    /// 干活时排着队发的话，中途交给模型的那一刻记成一行附件（不是普通的 `user` 行）。
    fn attachment(&mut self, value: &Value, at: u64) {
        let attachment = &value["attachment"];
        if attachment["type"] != "queued_command" || attachment["isMeta"] == true {
            return;
        }
        let blocks = attachment["prompt"].as_array();
        let texts = match &attachment["prompt"] {
            Value::String(text) => text.clone(),
            _ => (blocks.into_iter().flatten())
                .filter_map(|block| block["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n"),
        };
        let blocks = image_blocks(&attachment["prompt"])
            .map(|image| image["source"]["media_type"].as_str().unwrap_or_default());
        let (texts, spilled) = spilled(&texts);
        let images: Vec<(usize, &str)> = blocks
            .chain(spilled.iter().map(|(_, mime)| *mime))
            .enumerate()
            .collect();
        let text = without_marks(&texts, images.len(), &attachment["imagePasteIds"]);
        let text = text.trim();
        if text.is_empty() && images.is_empty() {
            return;
        }
        let id = value["uuid"].as_str().map(str::to_string);
        if !self.open {
            self.begin_turn(at);
        }
        let body = if attachment["origin"]["kind"] == "task-notification"
            || text.starts_with("<task-notification>")
        {
            if self.notified(text, at) {
                return;
            }
            summary(text)
        } else if text.starts_with('<') && text.contains("</") {
            return;
        } else {
            Body::User {
                text: text.to_string(),
                images: numbered(id.as_deref(), images),
            }
        };
        self.push(id, at, ItemStatus::Done, body);
    }

    /// 工具的结果放回那一条。`row`：这一行的行号、结果里的第一张图是这一行的第几张；`shots`：结果里各张
    /// 图的类型（读了一张图片、截的屏）。
    fn result(
        &mut self,
        block: &Value,
        detail: &Value,
        at: u64,
        row: Option<(&str, usize)>,
        shots: &[&str],
    ) {
        let id = block["tool_use_id"].as_str().unwrap_or_default();
        let Some(index) = self.tools.remove(id) else {
            return;
        };
        if self.agents.contains_key(id) {
            let agent = detail["agentId"].as_str().or(detail["agent_id"].as_str());
            if let Some(agent) = agent {
                self.born.insert(agent.to_string(), id.to_string());
            }
            // 结果只是一句「已启动」
            if (detail["status"].as_str()).is_some_and(|status| BEHIND.contains(&status)) {
                self.behind.insert(id.to_string(), 0);
            }
        }
        let epoch = self.epoch;
        let Some(entry) = self.items.get_mut(index) else {
            return;
        };
        let error = block["is_error"] == true;
        let text = tools::result_text(&block["content"]);
        tools::apply_result(&mut entry.rec.item.body, &text, detail, error);
        if let (Body::Tool { images, .. }, Some((uuid, first))) = (&mut entry.rec.item.body, row) {
            *images = (shots.iter().enumerate())
                .map(|(nth, mime)| fr_core::agent::Image {
                    id: format!("{uuid}:{}", first + nth),
                    mime: mime.to_string(),
                    name: String::new(),
                })
                .collect();
        }
        entry.rec.item.status = match error {
            true => ItemStatus::Failed,
            false => ItemStatus::Done,
        };
        entry.rec.item.end = Some(at);
        entry.rec.rev += 1;
        entry.changed = epoch;
    }

    /// 后台任务有了结果，写回起它的那一步（子任务另记下时刻）；对话里有那一步的是真，不用另写一行。
    fn notified(&mut self, text: &str, at: u64) -> bool {
        let Some(call) = tag(text, "tool-use-id") else {
            return false;
        };
        if let Some(over) = self.behind.get_mut(call) {
            *over = at;
        }
        let epoch = self.epoch;
        let started = |entry: &&mut Entry| entry.rec.item.id == call;
        let Some(entry) = self.items.iter_mut().rev().find(started) else {
            return false;
        };
        let item = &mut entry.rec.item;
        if let Body::Command { exit, .. } = &mut item.body {
            let told = tag(text, "summary").and_then(|told| told.rsplit_once("exit code "));
            let code = told.and_then(|(_, code)| code.trim_end_matches(')').parse().ok());
            *exit = code.or(*exit);
            item.status = match (tag(text, "status"), *exit) {
                (Some("killed" | "stopped"), _) => ItemStatus::Stopped,
                (Some("failed"), _) => ItemStatus::Failed,
                (_, Some(code)) if code != 0 => ItemStatus::Failed,
                _ => ItemStatus::Done,
            };
            item.end = Some(at);
            entry.rec.rev += 1;
            entry.changed = epoch;
        }
        true
    }

    fn push(&mut self, id: Option<String>, at: u64, status: ItemStatus, body: Body) -> usize {
        if let Body::User { text, .. } = &body {
            self.heard(text, at);
        }
        self.count += 1;
        let done = status != ItemStatus::Running;
        let rec = RecItem {
            rev: 1,
            item: Item {
                id: (id.filter(|id| !id.is_empty())).unwrap_or_else(|| format!("c{}", self.count)),
                turn: self.turn,
                at,
                end: done.then_some(at),
                status,
                body,
            },
            stop: None,
        };
        self.items.push(Entry {
            rec,
            changed: self.epoch,
        });
        self.items.len() - 1
    }

    /// 新的一轮。上一轮还开着（没读到它的结束：旧版本不写那一行）就先收掉。
    fn begin_turn(&mut self, at: u64) {
        if self.open {
            let last = self.last;
            self.close_turn(Stop::Done, None, last);
        }
        self.turn += 1;
        self.started = at;
        self.open = true;
        self.replied = false;
    }

    /// 这一轮结束：还没有结果的调用收尾，末尾记怎么停的、用时。
    fn close_turn(&mut self, stop: Stop, ms: Option<u64>, at: u64) {
        if !self.open {
            return;
        }
        let end = self.last.max(at);
        let epoch = self.epoch;
        for (_, index) in self.tools.drain() {
            if let Some(entry) = self.items.get_mut(index) {
                entry.rec.item.status = match stop {
                    Stop::Done => ItemStatus::Done,
                    _ => ItemStatus::Stopped,
                };
                entry.rec.item.end = Some(end);
                entry.rec.rev += 1;
                entry.changed = epoch;
            }
        }
        let ms = ms.unwrap_or_else(|| end.saturating_sub(self.started));
        let rec = RecItem::turn(self.turn, end, ms, stop);
        self.items.push(Entry {
            rec,
            changed: epoch,
        });
        self.open = false;
    }
}

/// 捎来的话去掉外面写着谁说的那一层：`<teammate-message teammate_id="…">…</teammate-message>`。
fn handed(text: &str) -> &str {
    let inner = text.strip_prefix("<teammate-message").and_then(|rest| {
        // 引号里的 `>` 是别人起的摘要里的
        let mut quoted = false;
        let end = rest.find(|c| {
            quoted ^= c == '"';
            c == '>' && !quoted
        })?;
        rest[end + 1..]
            .trim_end()
            .strip_suffix("</teammate-message>")
    });
    inner.map_or(text, str::trim)
}

/// 派给子任务的话写成一行：别的会话派的用它写的摘要，人说的用头一行。程序自己塞进来的（`<…>` 开头）是 None。
fn assigned(text: &str) -> Option<String> {
    let line = match text.strip_prefix("<teammate-message") {
        Some(rest) => {
            let from = rest.find(" summary=\"")? + " summary=\"".len();
            unescape(rest[from..].split('"').next()?)
        }
        None if text.trim_start().starts_with('<') => return None,
        None => text.trim().lines().next()?.to_string(),
    };
    let line = line.trim();
    (!line.is_empty()).then(|| line.chars().take(SUMMARY_MAX).collect())
}

/// 不知道是哪一步起的后台任务，它的结果写什么：程序的一句总结，只要开头一行。
fn summary(text: &str) -> Body {
    match tag(text, "summary") {
        Some(text) => {
            let text = unescape(text);
            let line = text.lines().next().unwrap_or_default();
            let cut: String = line.chars().take(SUMMARY_MAX).collect();
            let more = cut.len() < text.len();
            Body::notice(cut + if more { "…" } else { "" }, false)
        }
        None => Body::note(|| tr("后台任务有了结果").to_string(), false),
    }
}

/// `<名字>…</名字>` 里面的字。
fn tag<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let from = text.find(&open)? + open.len();
    let to = from + text[from..].find(&close)?;
    Some(text[from..to].trim()).filter(|inner| !inner.is_empty())
}

/// 转义过的字换回来。
fn unescape(text: &str) -> String {
    (text.replace("&lt;", "<").replace("&gt;", ">"))
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

/// 这一行的时刻（毫秒）。
fn time_of(value: &Value) -> Option<u64> {
    fr_core::quota::parse_time_ms(value["timestamp"].as_str()?)
}

/// 人说的话去掉附了 `images` 张图时留的记号（`[Image #1]`）。编号写在 `ids`（`imagePasteIds`）里，别的是人自己写的。
fn without_marks(text: &str, images: usize, ids: &Value) -> String {
    let text = unwrap_pasted(text);
    if images == 0 {
        return text;
    }
    let ids = ids.as_array();
    let ours = |nth: u64| ids.is_none_or(|ids| ids.iter().any(|id| *id == nth));
    fr_core::term_text::strip_images_of(&text, ours).0
}

/// 一行里的图（第几张、类型）编上号：行号加它是第几张，[`image`] 照它取。
fn numbered(row: Option<&str>, images: Vec<(usize, &str)>) -> Vec<fr_core::agent::Image> {
    let Some(row) = row else {
        return Vec::new();
    };
    (images.into_iter())
        .map(|(nth, mime)| fr_core::agent::Image {
            id: format!("{row}:{nth}"),
            mime: mime.to_string(),
            name: String::new(),
        })
        .collect()
}

/// 说给子任务的话里附的图不在记录里：程序存成会话目录下 `tool-results` 里的文件，在话里写
/// `[Image not shown, read it from <路径>]`。拿出来，给回剩下的话，和各张的文件名、类型。
fn spilled(text: &str) -> (String, Vec<(String, &'static str)>) {
    const OPEN: &str = "[Image not shown, read it from ";
    let (mut out, mut found, mut rest) = (String::new(), Vec::new(), text);
    while let Some(from) = rest.find(OPEN) {
        let tail = &rest[from + OPEN.len()..];
        // 路径里也可能有 `]`：到第一个像图片的为止
        let line = tail.lines().next().unwrap_or_default();
        let end = (line.match_indices(']')).find_map(|(at, _)| {
            let mime = tools::picture(std::path::Path::new(&line[..at]))?;
            Some((at, mime))
        });
        let Some((end, mime)) = end else {
            out.push_str(&rest[..from + OPEN.len()]);
            rest = tail;
            continue;
        };
        out.push_str(rest[..from].trim_end_matches(' '));
        let name = line[..end].rsplit(['/', '\\']).next().unwrap_or_default();
        found.push((name.to_string(), mime));
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    (out, found)
}

/// 记录 `path`（主对话的，或者 `subagents` 里子任务的）的会话另存的文件 `name`。
fn spill_file(path: &std::path::Path, name: &str) -> Option<std::path::PathBuf> {
    let dir = match (path.parent()).filter(|dir| dir.ends_with(subs::DIR)) {
        Some(dir) => dir.parent()?.to_path_buf(),
        None => path.with_extension(""),
    };
    Some(dir.join("tool-results").join(name))
}

/// 内容（工具的结果、插进来的话）里的图。
fn image_blocks(content: &Value) -> impl Iterator<Item = &Value> {
    (content.as_array().into_iter().flatten()).filter(|part| part["type"] == "image")
}

/// 一个工具结果里各张图的类型。
fn shot_types(result: &Value) -> Vec<&str> {
    image_blocks(&result["content"])
        .map(|image| image["source"]["media_type"].as_str().unwrap_or_default())
        .collect()
}

/// 取对话里的一张图：`id` 是「行号:第几张」，记录里存的是 base64，照原样给；「调用编号/第几个文件」的是发来的
/// 文件（[`tools::sent_image`]）。
pub fn image(path: &std::path::Path, id: &str) -> Option<fr_plugin::proto::ImageData> {
    use std::io::BufRead as _;
    if let Some((call, _)) = id.rsplit_once('/') {
        let file = std::io::BufReader::new(std::fs::File::open(path).ok()?);
        return (file.lines().map_while(Result::ok))
            .filter(|row| row.contains(call) && row.contains(tools::SEND))
            .find_map(|row| tools::sent_image(&serde_json::from_str(&row).ok()?, id));
    }
    let (line, nth) = id.rsplit_once(':')?;
    let nth: usize = nth.parse().ok()?;
    let safe = !line.is_empty() && line.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if !safe {
        return None;
    }
    let needle = format!("\"uuid\":\"{line}\"");
    let file = std::io::BufReader::new(std::fs::File::open(path).ok()?);
    for row in file.lines() {
        let row = row.ok()?;
        if !row.contains(&needle) {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(&row) else {
            continue;
        };
        if value["uuid"] != line {
            continue;
        }
        if let Some(text) = value["attachment"]["prompt"].as_str() {
            let (name, _) = spilled(text).1.into_iter().nth(nth)?;
            return tools::read_picture(&spill_file(path, &name)?);
        }
        // 干活时说的记成一行附件
        let blocks = (value["message"]["content"].as_array())
            .or_else(|| value["attachment"]["prompt"].as_array())?;
        // 人发的图是这一行的块，工具结果里的图在结果的内容里：一起数
        let source = &(blocks.iter())
            .flat_map(|block| -> Box<dyn Iterator<Item = &Value>> {
                match block["type"].as_str() {
                    Some("image") => Box::new(std::iter::once(block)),
                    Some("tool_result") => Box::new(image_blocks(&block["content"])),
                    _ => Box::new(std::iter::empty()),
                }
            })
            .nth(nth)?["source"];
        return Some(fr_plugin::proto::ImageData {
            mime: source["media_type"].as_str()?.to_string(),
            data: source["data"].as_str()?.to_string(),
        });
    }
    None
}

/// 命令行传进去的长提示词，Claude Code 记成 `<pasted_content id="e10c">…</pasted_content id="e10c">`：
/// 换回原文。
fn unwrap_pasted(text: &str) -> String {
    const OPEN: &str = "<pasted_content";
    const CLOSE: &str = "</pasted_content";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(from) = rest.find(OPEN) {
        let Some(body) = rest[from..].find('>').map(|end| from + end + 1) else {
            break;
        };
        let Some(close) = rest[body..].find(CLOSE).map(|at| body + at) else {
            break;
        };
        let Some(after) = rest[close..].find('>').map(|end| close + end + 1) else {
            break;
        };
        out.push_str(&rest[..from]);
        out.push_str(rest[body..close].trim_matches(['\r', '\n']));
        rest = &rest[after..];
    }
    out.push_str(rest);
    out
}

/// `<command-name>/model</command-name><command-args>opus</command-args>` → `/model opus`。
fn command_line(text: &str) -> Option<String> {
    let name = tag(text, "command-name")?;
    Some(match tag(text, "command-args") {
        Some(args) => format!("{name} {args}"),
        None => name.to_string(),
    })
}

#[cfg(test)]
mod tests;
