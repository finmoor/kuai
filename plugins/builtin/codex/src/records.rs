//! 读 Codex 存的记录（`sessions/年/月/日/rollout-*.jsonl`，一行一条 JSON），出对话的条目。
//!
//! 记录的写法（0.172～0.179 一样，0.179 上逐行核对过）：
//!
//! - 只往后加，没有分支：照行的先后就是对话的先后。
//! - `event_msg` 的 `task_started`、`task_complete`（或 `turn_aborted`）圈出一轮，带用时。
//! - `event_msg` 的 `item_completed` 是整理好的一条（`UserMessage`、`AgentMessage`、`Reasoning`、
//!   `CommandExecution`、`FileChange`、`McpToolCall`、`ImageView`、`Extension`），**做完才写**：跑着的
//!   命令在记录里看不到，只有画面上的「在干活」。
//! - `turn_context`、`thread_settings_applied` 是现在的模型、思考深度、批准方式；`token_count` 是上下文
//!   用了多少。
//! - `response_item`（发给模型的原文）、`world_state`、`token_usage_record` 不用，不展开。只有图例外：
//!   `ImageView`、`UserMessage` 里只有路径（文件多半已经删了、又被别的图盖掉），图本身在原文里。看了几张，
//!   接着的工具输出里就照先后带几张；用户发的在他那句话前面的原文里。记下是哪一行的第几张，要时再取。
//!
//! 派出去的子代理见 [`subs`]。
//!
//! 文件能很大（一张生成的图就几 MB）：记住读到哪，只读新增的行。

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use fr_core::agent::{Body, EditOp, Fail, FileEdit, Image, Item, ItemStatus, Sub, ToolClass};
use fr_core::i18n::{tr, tr_key};
use fr_core::term_text::strip_images;
use fr_plugin::proto::{
    ContextUse, ImageData, ReadMode, RecInfo, RecItem, RecLater, Records, RecordsAsk, RecordsState,
    Stop,
};
use fr_plugin::recent::Recent;
use serde_json::Value;

use crate::launch::unified_mode;
use crate::{later, marks};

pub mod subs;

/// 一次最多给这么多条
const PAGE: usize = 200;
/// 拿文件开头这么多字节认「还是不是原来那一份」
const HEAD: usize = 256;
/// 命令的输出最多留这么多（末尾的）
const OUTPUT_MAX: usize = 64 * 1024;
/// 命令的 `source`：人在终端里敲的 `!命令`
const USER_SHELL: &str = "user_shell";
/// 标题最多这么多字
const TITLE_MAX: usize = 80;

/// 各个记录文件读到哪了。
#[derive(Default)]
pub struct Books(Recent<Book>);

impl Books {
    /// `records.read`。`path` 是 None：认出了会话、记录找不到。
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

    /// 除了记录自己，还要盯哪几个目录（还在做的子代理的记录在里面）。
    pub fn outside(&self, path: &Path) -> Vec<PathBuf> {
        let (_, book) = self.0.get(path, || Book::new(path));
        book.lock().unwrap_or_else(|e| e.into_inner()).outside()
    }
}

/// 整份读一遍。
pub fn whole(path: &Path) -> Vec<Item> {
    let mut book = Book::new(path);
    book.refresh();
    let items = book.reader.items.into_iter();
    items.map(|entry| entry.rec.item).collect()
}

/// 一个记录文件。
struct Book {
    path: PathBuf,
    /// 读到哪（只到最后一个完整的行）
    offset: u64,
    /// 文件开头的一小段
    head: Vec<u8>,
    existed: bool,
    gone: bool,
    reader: Reader,
    /// 第几代：文件换了一份时加一
    generation: u64,
    /// 每次读到变化加一；条目记着自己是哪一次读到的
    epoch: u64,
}

impl Book {
    fn new(path: &Path) -> Book {
        Book {
            path: path.to_path_buf(),
            offset: 0,
            head: Vec::new(),
            existed: false,
            gone: false,
            reader: Reader::default(),
            generation: 1,
            epoch: 0,
        }
    }

    /// 读新增的行，再看派出去的子代理做到哪了。
    fn refresh(&mut self) {
        self.feed();
        self.look_subs();
    }

    fn feed(&mut self) {
        let Ok(mut file) = File::open(&self.path) else {
            self.gone = self.existed;
            return;
        };
        self.existed = true;
        self.gone = false;
        let len = file.metadata().map_or(0, |meta| meta.len());
        let mut head = vec![0; HEAD.min(len as usize)];
        if file.read_exact(&mut head).is_err() {
            return;
        }
        // 变短了、开头不一样了：不是原来那一份，从头再来
        if len < self.offset || !head.starts_with(&self.head) {
            let (generation, epoch) = (self.generation + 1, self.epoch);
            *self = Book::new(&self.path.clone());
            (self.generation, self.epoch, self.existed) = (generation, epoch, true);
        }
        self.head = head;
        if len == self.offset || file.seek(SeekFrom::Start(self.offset)).is_err() {
            return;
        }
        self.epoch += 1;
        self.reader.epoch = self.epoch;
        let mut reader = BufReader::with_capacity(256 * 1024, &mut file);
        let mut line = Vec::new();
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
            self.reader.offset = self.offset;
            self.offset += line.len() as u64;
            self.reader.line(&line);
        }
        self.reader.after_feed();
    }

    fn answer(&self, mark: &str, ask: &RecordsAsk) -> Records {
        let generation = format!("{mark}-{}", self.generation);
        let mut out = Records {
            r#gen: generation.clone(),
            open_turn: self.reader.open,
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
                out.info = Some(self.reader.info.clone());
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
                if self.reader.info_changed > epoch {
                    out.info = Some(self.reader.info.clone());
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
}

struct Entry {
    rec: RecItem,
    /// 是第几次读的时候读到的
    changed: u64,
}

/// 一行行读，出条目。
#[derive(Default)]
struct Reader {
    items: Vec<Entry>,
    ids: HashSet<String>,
    turn: u32,
    /// 这一轮从什么时候开始、最近一行的时刻
    started: u64,
    last: u64,
    /// 这一轮开着（还没读到它结束）
    open: bool,
    /// 这一轮出过错：结束时照它写怎么停的
    stop: Option<Stop>,
    count: u64,
    epoch: u64,
    info: RecInfo,
    info_changed: u64,
    /// 上下文一共多大（一轮开始时写的）
    window: u64,
    /// 正在读的这一行从文件的哪里开始
    offset: u64,
    /// 看了图、图还没读到的那几条（在 `items` 里的位置），照先后
    views: VecDeque<usize>,
    /// 用户最近发的图：原文写在他那句话前面
    sent: Vec<Image>,
    /// 派出去的子代理
    spawns: Vec<subs::Spawn>,
    /// 派它们的话（读得出的）：调用的编号 → 原文
    asked: HashMap<String, String>,
    /// 这份记录就是一个子代理的：它是谁（`/root/helper`）；主对话的是空的
    agent: String,
    /// 它自己的会话号
    own: String,
    /// 正在读照抄的前文（见 [`subs`]）：读到派给它的话为止都不要
    copied: bool,
}

/// 出的错归类：先照 `codex_error_info`（一个名字，或者 `{名字: {http_status_code}}`），没有的（旧版）照
/// 原话认。
fn blame(info: &Value, text: &str) -> (Fail, Stop) {
    let (kind, status) = match info.as_object().and_then(|one| one.iter().next()) {
        Some((kind, more)) => (Some(kind.as_str()), more["http_status_code"].as_u64()),
        None => (info.as_str(), None),
    };
    let fail = match kind {
        Some("usage_limit_exceeded") => return (Fail::Limit, Stop::Limit),
        Some("unauthorized") => return (Fail::Auth, Stop::Auth),
        Some("context_window_exceeded") => Fail::ContextFull,
        Some("rate_limit_exceeded" | "flex_unavailable") => Fail::RateLimited,
        Some("server_overloaded" | "policy_capacity_unavailable") => Fail::Overloaded,
        Some("internal_server_error") => Fail::Server,
        Some(
            "cyber_policy"
            | "bio_policy"
            | "misalignment_policy_violation"
            | "invalid_prompt"
            | "inference_hook_denied",
        ) => Fail::Refused,
        Some(
            "http_connection_failed"
            | "response_stream_connection_failed"
            | "response_stream_disconnected"
            | "response_too_many_failed_attempts",
        ) => status.map_or(Fail::Network, Fail::of_status),
        None if limited(text) => return (Fail::Limit, Stop::Limit),
        _ => Fail::Other,
    };
    match fail {
        Fail::Auth => (fail, Stop::Auth),
        _ => (fail, Stop::Error),
    }
}

/// 它说到了用量上限。
pub fn limited(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.contains("usage limit") || lower.contains("rate limit")
}

/// 这一行是哪一类：开头的几个字段里找 `"type":"…"`，不为了跳过一行把它整个展开。
fn kind(line: &[u8]) -> Option<&str> {
    const KEY: &[u8] = b"\"type\":\"";
    let head = &line[..line.len().min(160)];
    let from = head.windows(KEY.len()).position(|part| part == KEY)? + KEY.len();
    let len = head[from..].iter().position(|byte| *byte == b'"')?;
    std::str::from_utf8(&head[from..from + len]).ok()
}

/// 一行里的图：`response_item` 的原文（`input_image`，`data:` 网址），MCP 工具的结果，或者生成的图。给类型和
/// base64 的数据。
fn shots(payload: &Value) -> impl Iterator<Item = (&str, &str)> {
    let parts = (payload["output"].as_array())
        .or_else(|| payload["content"].as_array())
        .or_else(|| payload["item"]["result"]["content"].as_array());
    let made = (payload["item"]["result"].as_str())
        .filter(|data| payload["item"]["kind"] == MADE && !data.is_empty())
        .map(|data| (mime_of(data), data));
    made.into_iter().chain(shown(parts))
}

fn shown(parts: Option<&Vec<Value>>) -> impl Iterator<Item = (&str, &str)> {
    parts
        .into_iter()
        .flatten()
        .filter_map(|part| match part["type"].as_str()? {
            "input_image" => {
                let (mime, data) = (part["image_url"].as_str()?)
                    .strip_prefix("data:")?
                    .split_once(";base64,")?;
                Some((mime, data))
            }
            "image" => Some((part["mimeType"].as_str()?, part["data"].as_str()?)),
            _ => None,
        })
}

/// 生成的图是什么格式：记录里没写，看开头几个字节（base64 之后的）。
fn mime_of(data: &str) -> &'static str {
    match data.as_bytes() {
        [b'/', b'9', b'j', ..] => "image/jpeg",
        [b'U', b'k', b'l', b'G', ..] => "image/webp",
        _ => "image/png",
    }
}

/// `records.image`：编号是「这一行从哪里开始:第几张」。
pub fn image(path: &Path, id: &str) -> Option<ImageData> {
    let (offset, nth) = id.split_once(':')?;
    let (offset, nth): (u64, usize) = (offset.parse().ok()?, nth.parse().ok()?);
    let mut file = File::open(path).ok()?;
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut line = Vec::new();
    BufReader::with_capacity(256 * 1024, file)
        .read_until(b'\n', &mut line)
        .ok()?;
    let value: Value = serde_json::from_slice(&line).ok()?;
    let (mime, data) = shots(&value["payload"]).nth(nth)?;
    Some(ImageData {
        mime: mime.to_string(),
        data: data.to_string(),
    })
}

impl Reader {
    /// 正在读的这一行里的图。
    fn shots(&self, payload: &Value) -> Vec<Image> {
        (shots(payload).enumerate())
            .map(|(nth, (mime, _))| Image {
                mime: mime.to_string(),
                id: format!("{}:{nth}", self.offset),
                name: String::new(),
            })
            .collect()
    }

    /// 发给模型的原文：只为里面的图展开（有看了图还没读到图的，或者是用户发的）。
    fn raw(&mut self, line: &[u8]) {
        const IMAGE: &str = "\"type\":\"input_image\"";
        let head = &line[..line.len().min(400)];
        let has = |text: &[u8]| head.windows(text.len()).any(|part| part == text);
        if !self.agent.is_empty() && has(b"\"type\":\"agent_message\"") {
            return self.told(line);
        }
        if self.copied {
            return;
        }
        if has(b"\"name\":\"spawn_agent\"") {
            return self.asks(line);
        }
        let output = !self.views.is_empty() && has(b"_call_output\"");
        let user = has(b"\"role\":\"user\"");
        if !(output || user) || !std::str::from_utf8(line).is_ok_and(|text| text.contains(IMAGE)) {
            return;
        }
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        let found = self.shots(&value["payload"]);
        if user {
            self.sent = found;
            return;
        }
        for shot in found {
            let entry = (self.views.pop_front()).and_then(|at| self.items.get_mut(at));
            let Some(entry) = entry else {
                return;
            };
            if let Body::Tool { images, .. } = &mut entry.rec.item.body
                && images.is_empty()
            {
                images.push(shot);
                entry.rec.rev += 1;
                entry.changed = self.epoch;
            }
        }
    }

    /// 派子代理的那次调用：记下派它的话。
    fn asks(&mut self, line: &[u8]) {
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        let call = &value["payload"];
        let input: Option<Value> =
            (call["arguments"].as_str()).and_then(|text| serde_json::from_str(text).ok());
        let asked = input.and_then(|input| input["message"].as_str().map(str::to_string));
        if let (Some(id), Some(asked)) = (call["call_id"].as_str(), asked)
            && !subs::sealed(&asked)
        {
            self.asked.insert(id.to_string(), asked);
        }
    }

    /// 子代理的记录里，别的代理给它的话：当成用户说的。头一句就是派它的，前面照抄的前文到此为止。
    fn told(&mut self, line: &[u8]) {
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        let message = &value["payload"];
        if message["recipient"] != self.agent.as_str() {
            return;
        }
        let at = (value["timestamp"].as_str())
            .and_then(fr_core::quota::parse_time_ms)
            .unwrap_or(self.last);
        self.copied = false;
        self.last = self.last.max(at);
        if !self.open {
            self.begin_turn(at);
        }
        let Some(text) = subs::said(message) else {
            return;
        };
        let body = Body::User {
            text,
            images: Vec::new(),
        };
        let id = message["id"].as_str().map(str::to_string);
        self.push(id, at, at, ItemStatus::Done, body);
    }

    /// 派出去的子代理有动静：派了一个、又给它发了话、它做完了。
    fn spawned(&mut self, item: &Value, at: u64) {
        let Some(id) = item["agent_thread_id"].as_str() else {
            return;
        };
        let known = self.spawns.iter_mut().rfind(|spawn| spawn.id == id);
        match (item["kind"].as_str(), known) {
            (Some("started"), None) => {
                let call = item["id"].as_str().unwrap_or_default();
                let asked = self.asked.remove(call).unwrap_or_default();
                let path = item["agent_path"].as_str().unwrap_or_default();
                let name = path.rsplit('/').next().unwrap_or(path);
                if !self.open {
                    self.begin_turn(at);
                }
                let spawn = subs::Spawn::new(id, self.items.len(), name, &asked, at);
                self.spawns.push(spawn);
                let body = Body::Tool {
                    class: ToolClass::Agent,
                    name: "spawn_agent".to_string(),
                    target: name.to_string(),
                    detail: String::new(),
                    input: asked,
                    output: String::new(),
                    images: Vec::new(),
                    sub: Some(Sub {
                        id: id.to_string(),
                        ..Sub::default()
                    }),
                };
                self.push(Some(call.to_string()), at, at, ItemStatus::Done, body);
            }
            (Some("interacted"), Some(spawn)) => (spawn.done, spawn.settled) = (false, false),
            (Some("completed" | "interrupted"), Some(spawn)) => {
                spawn.done = true;
                if item["kind"] == "interrupted"
                    && let Some(entry) = self.items.get_mut(spawn.item)
                {
                    entry.rec.item.status = ItemStatus::Stopped;
                    entry.rec.rev += 1;
                    entry.changed = self.epoch;
                }
            }
            _ => {}
        }
    }

    fn line(&mut self, line: &[u8]) {
        if kind(line) == Some("response_item") {
            return self.raw(line);
        }
        // 环境的快照、用量的流水：不用，也不展开（都很大）
        if matches!(kind(line), Some("world_state" | "token_usage_record")) {
            return;
        }
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        let at = (value["timestamp"].as_str())
            .and_then(fr_core::quota::parse_time_ms)
            .unwrap_or(self.last);
        let payload = &value["payload"];
        match value["type"].as_str() {
            Some("session_meta") => {
                let id = payload["id"].as_str().unwrap_or_default();
                if payload["thread_source"] == "subagent" && self.agent.is_empty() {
                    self.agent = payload["agent_path"].as_str().unwrap_or("/").to_string();
                    self.own = id.to_string();
                } else {
                    // 又一条开头，写的是主对话：带着它的前文派的，后面照抄着
                    self.copied = !self.agent.is_empty() && id != self.own;
                }
                self.note(|info| &mut info.cwd, payload["cwd"].as_str());
            }
            Some("turn_context") => {
                self.note(|info| &mut info.cwd, payload["cwd"].as_str());
                self.note(|info| &mut info.model, payload["model"].as_str());
                self.note(|info| &mut info.effort, payload["effort"].as_str());
                // 对不上统一的五个的不硬套
                let mode = unified_mode(payload).map(str::to_string);
                if self.info.mode != mode {
                    self.info.mode = mode;
                    self.info_changed = self.epoch;
                }
            }
            _ if self.copied => return,
            Some("compacted") => {
                let note = || fr_core::agent_view::compacted_note(None, None);
                self.push(None, at, at, ItemStatus::Done, Body::note(note, false));
            }
            Some("event_msg") => self.event(payload, at),
            _ => return,
        }
        self.last = self.last.max(at);
    }

    fn event(&mut self, payload: &Value, at: u64) {
        match payload["type"].as_str() {
            Some("task_started") => {
                self.begin_turn(at);
                self.window = (payload["model_context_window"].as_u64()).unwrap_or(self.window);
            }
            Some("task_complete") => {
                // 0.179 起出的错写在这里，不再单写一行 `error`
                self.fault(&payload["error"], at);
                let stop = self.stop.take().unwrap_or(Stop::Done);
                self.close_turn(stop, payload["duration_ms"].as_u64(), at);
            }
            Some("turn_aborted") => {
                let stop = match payload["reason"].as_str() {
                    Some("interrupted") => Stop::Interrupted,
                    _ => Stop::Done,
                };
                self.close_turn(stop, payload["duration_ms"].as_u64(), at);
            }
            Some("item_completed") => self.item(payload, at),
            Some("thread_settings_applied") => {
                let settings = &payload["thread_settings"];
                self.note(|info| &mut info.model, settings["model"].as_str());
                self.note(
                    |info| &mut info.effort,
                    settings["reasoning_effort"].as_str(),
                );
            }
            Some("token_count") => {
                let info = &payload["info"];
                let used = info["last_token_usage"]["total_tokens"].as_u64();
                if let Some(used) = used.filter(|used| *used > 0) {
                    let max = (info["model_context_window"].as_u64()).unwrap_or(self.window);
                    let context = ContextUse { used, max };
                    if self.info.context != Some(context) {
                        self.info.context = Some(context);
                        self.info_changed = self.epoch;
                    }
                }
            }
            Some("error") => self.fault(payload, at),
            _ => {}
        }
    }

    /// 出的错（`{message, codex_error_info}`）：写一条，记下这一轮是怎么停的。没有出错的不动。
    fn fault(&mut self, error: &Value, at: u64) {
        let text = error["message"].as_str().unwrap_or_default().trim();
        if text.is_empty() {
            return;
        }
        let (fail, stop) = blame(&error["codex_error_info"], text);
        // 中途的一行 `error` 说过的，轮末不再说一遍
        let told = (self.items.iter().rev())
            .take_while(|entry| entry.rec.item.turn == self.turn)
            .any(|entry| matches!(&entry.rec.item.body, Body::Error { text: said, .. } if said == text));
        if !told {
            let body = Body::failure(text, fail);
            self.push(None, at, at, ItemStatus::Done, body);
        }
        self.stop = Some(stop);
    }

    fn item(&mut self, payload: &Value, at: u64) {
        let item = &payload["item"];
        let started = payload["started_at_ms"].as_u64().unwrap_or(at);
        let ended = payload["completed_at_ms"].as_u64().unwrap_or(at);
        if item["type"] == "SubAgentActivity" {
            return self.spawned(item, started);
        }
        let sent = match item["type"] == "UserMessage" {
            true => std::mem::take(&mut self.sent),
            false => Vec::new(),
        };
        let Some((mut body, status)) = item_body(item) else {
            return;
        };
        let asked = later::asked(item);
        match &mut body {
            Body::User { text, .. } if let Some((ids, said)) = later::replied(text) => {
                *text = said;
                self.later(|list| list.retain(|one| !ids.contains(&one.question.id)));
            }
            // 张数对得上的才算是这句话的
            Body::User { text, images } if !sent.is_empty() && sent.len() == attached(item) => {
                if text == tr(NO_TEXT) {
                    text.clear();
                }
                *images = sent;
            }
            Body::Tool { images, .. } if item["type"] == "McpToolCall" || item["kind"] == MADE => {
                *images = self.shots(payload);
            }
            _ => {}
        }
        // 一轮之外写的（旧记录、接着上次的）：算新的一轮
        if !self.open {
            self.begin_turn(started);
        }
        if let Body::User { text, .. } = &body
            && self.info.title.is_none()
        {
            let line = text.lines().next().unwrap_or_default();
            let title: String = line.chars().take(TITLE_MAX).collect();
            self.note(|info| &mut info.title, Some(&title));
        }
        let id = item["id"].as_str().map(str::to_string);
        if !asked.is_empty() {
            let fresh = (asked.into_iter()).map(|question| RecLater {
                question,
                at: started,
            });
            self.later(|list| list.extend(fresh));
        }
        // 人在终端里敲的 `!命令`：敲的那句也写出来
        if item["source"] == USER_SHELL {
            let said = Body::User {
                text: format!("!{}", shown_command(&item["command"])),
                images: Vec::new(),
            };
            let id = id.as_ref().map(|id| format!("{id}:said"));
            self.push(id, started, started, ItemStatus::Done, said);
        }
        // 生成的图随后在原文里又写一遍：照样排着，免得算成下一张看的图
        if item["type"] == "ImageView" || (item["kind"] == MADE && status == ItemStatus::Done) {
            self.views.push_back(self.items.len());
        }
        self.push(id, started, ended, status, body);
    }

    /// 改没答的那几题。
    fn later(&mut self, change: impl FnOnce(&mut Vec<RecLater>)) {
        let list = self.info.later.get_or_insert_default();
        let before = list.clone();
        change(list);
        if *list != before {
            self.info_changed = self.epoch;
        }
    }

    /// 一批读完：会话信息是哪一轮之后的。
    fn after_feed(&mut self) {
        if self.info.turn != self.turn && self.info_changed == self.epoch {
            self.info.turn = self.turn;
        }
    }

    fn note(&mut self, slot: impl Fn(&mut RecInfo) -> &mut Option<String>, value: Option<&str>) {
        let Some(value) = value.filter(|value| !value.is_empty()) else {
            return;
        };
        let slot = slot(&mut self.info);
        if slot.as_deref() != Some(value) {
            *slot = Some(value.to_string());
            self.info_changed = self.epoch;
            self.info.turn = self.turn;
        }
    }

    fn push(&mut self, id: Option<String>, at: u64, end: u64, status: ItemStatus, body: Body) {
        self.count += 1;
        let mut id = (id.filter(|id| !id.is_empty())).unwrap_or_else(|| format!("c{}", self.count));
        // 编号重了的（接着上次的对话时见过）另起一个
        if !self.ids.insert(id.clone()) {
            id = format!("{id}:{}", self.count);
            self.ids.insert(id.clone());
        }
        let rec = RecItem {
            rev: 1,
            item: Item {
                id,
                turn: self.turn,
                at,
                end: Some(end.max(at)),
                status,
                body,
            },
            stop: None,
        };
        self.items.push(Entry {
            rec,
            changed: self.epoch,
        });
    }

    /// 新的一轮。上一轮还开着（没读到它的结束：程序中途被结束了）就先收掉。
    fn begin_turn(&mut self, at: u64) {
        if self.open {
            let last = self.last;
            self.close_turn(Stop::Interrupted, None, last);
        }
        self.turn += 1;
        self.stop = None;
        // 上一轮问的，没答就接着说别的了
        self.later(Vec::clear);
        self.views.clear();
        self.started = at;
        self.open = true;
    }

    /// 这一轮结束：末尾记怎么停的、用时。
    fn close_turn(&mut self, stop: Stop, ms: Option<u64>, at: u64) {
        if !self.open {
            return;
        }
        let end = self.last.max(at);
        let ms = ms.unwrap_or_else(|| end.saturating_sub(self.started));
        let rec = RecItem::turn(self.turn, end, ms, stop);
        self.items.push(Entry {
            rec,
            changed: self.epoch,
        });
        self.open = false;
    }
}

/// 生成图片的那种扩展
const MADE: &str = "image_gen.generation";
/// 用户只发了图、图又没读到时写的
const NO_TEXT: &str = tr_key("[图片]");

/// 用户的一句话，一段文字一行。附的图在正文里留着记号（`[Image #1]`，`text_elements` 写着各在哪）：去掉。
pub fn user_text(item: &Value) -> String {
    let texts = (item["content"].as_array().into_iter().flatten()).filter_map(|part| {
        let mut text = part["text"].as_str()?.to_string();
        let marks = part["text_elements"].as_array().into_iter().flatten();
        for mark in marks.rev() {
            let at = |key: &str| Some(mark["byte_range"][key].as_u64()? as usize);
            let (Some(start), Some(end)) = (at("start"), at("end")) else {
                continue;
            };
            let shown = text.get(start..end).unwrap_or_default();
            if strip_images(shown) == (String::new(), 1) {
                let space = usize::from(text[end..].starts_with(' '));
                text.replace_range(start..end + space, "");
            }
        }
        Some(text).filter(|text| !text.is_empty())
    });
    texts.collect::<Vec<_>>().join("\n").trim().to_string()
}

/// 用户的一句话带了几张图。
fn attached(item: &Value) -> usize {
    (item["content"].as_array().into_iter().flatten())
        .filter(|part| matches!(part["type"].as_str(), Some("local_image" | "image")))
        .count()
}

/// Codex 的一条 → 我们的一条。不画的（空的回答、空的思考、不认得的）是 None。
fn item_body(item: &Value) -> Option<(Body, ItemStatus)> {
    let text = |key: &str| item[key].as_str().unwrap_or_default().to_string();
    let status = match item["status"].as_str() {
        Some("failed") => ItemStatus::Failed,
        Some("declined") => ItemStatus::Declined,
        _ => ItemStatus::Done,
    };
    let texts = |value: &Value, sep: &str| -> String {
        (value.as_array().into_iter().flatten())
            .filter_map(|part| part.as_str().or_else(|| part["text"].as_str()))
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(sep)
    };
    Some(match item["type"].as_str()? {
        "UserMessage" => {
            let text = user_text(item);
            let text = match (text.is_empty(), attached(item)) {
                (true, 0) => return None,
                (true, _) => tr(NO_TEXT).to_string(),
                (false, _) => text,
            };
            let body = Body::User {
                text,
                images: Vec::new(),
            };
            (body, ItemStatus::Done)
        }
        "AgentMessage" => {
            let text = texts(&item["content"], "\n");
            let text = marks::readable(&text).into_owned();
            if text.trim().is_empty() {
                return None;
            }
            (Body::Assistant { text }, ItemStatus::Done)
        }
        "Reasoning" => {
            let summary = texts(&item["summary_text"], "\n\n");
            let text = match summary.is_empty() {
                true => texts(&item["raw_content"], "\n\n"),
                false => summary,
            };
            if text.trim().is_empty() {
                return None;
            }
            let folded = false;
            (Body::Reasoning { text, folded }, ItemStatus::Done)
        }
        "CommandExecution" => {
            let exit = item["exit_code"].as_i64().map(|code| code as i32);
            let status = match (status, exit) {
                (ItemStatus::Done, Some(code)) if code != 0 => ItemStatus::Failed,
                _ => status,
            };
            let command = shown_command(&item["command"]);
            let output = tail(&text("aggregated_output"), OUTPUT_MAX);
            // 人自己敲的照命令写：输出是给人看的
            let own = item["source"] == USER_SHELL;
            let parsed = item["parsed_cmd"].as_array().filter(|_| !own);
            let body = match parsed.and_then(|parsed| quiet(parsed)) {
                Some((class, target, detail)) => Body::Tool {
                    class,
                    name: "command".into(),
                    target,
                    detail,
                    input: command,
                    output: match (class, status) {
                        (ToolClass::Read, ItemStatus::Done) => String::new(),
                        _ => output,
                    },
                    images: Vec::new(),
                    sub: None,
                },
                None => Body::Command {
                    command,
                    cwd: plain_path(&text("cwd")),
                    detail: String::new(),
                    output,
                    exit,
                    background: false,
                },
            };
            (body, status)
        }
        "FileChange" => {
            let files = (item["changes"].as_object().into_iter().flatten())
                .map(|(path, change)| {
                    let field = |key: &str| change[key].as_str().unwrap_or_default();
                    let moved = change["move_path"].as_str().filter(|to| !to.is_empty());
                    let (op, hunks) = match change["type"].as_str() {
                        Some("add") => (EditOp::Add, fr_core::agent::whole_file(field("content"))),
                        Some("delete") => (EditOp::Delete, Vec::new()),
                        _ => {
                            let op = match moved {
                                Some(_) => EditOp::Move,
                                None => EditOp::Update,
                            };
                            (op, fr_core::agent::parse_hunks(field("unified_diff")))
                        }
                    };
                    let mut file = FileEdit::new(path.as_str(), op, hunks);
                    file.to = moved.unwrap_or_default().to_string();
                    file
                })
                .collect();
            let output = match status {
                ItemStatus::Failed => tail(&text("stderr"), OUTPUT_MAX),
                _ => String::new(),
            };
            (Body::Edit { files, output }, status)
        }
        "McpToolCall" => {
            let result = &item["result"];
            let failed = result["isError"] == true || item["error"].is_object();
            let output = match item["error"]["message"].as_str() {
                Some(error) => error.to_string(),
                None => texts(&result["content"], "\n"),
            };
            let body = Body::Tool {
                class: ToolClass::Mcp,
                name: text("tool"),
                target: format!("{} · {}", text("server"), text("tool")),
                detail: String::new(),
                input: pretty(&item["arguments"]),
                output: tail(&output, OUTPUT_MAX),
                images: Vec::new(),
                sub: None,
            };
            let status = match failed {
                true => ItemStatus::Failed,
                false => status,
            };
            (body, status)
        }
        "ImageView" => (
            Body::Tool {
                class: ToolClass::Read,
                name: "imageView".into(),
                target: plain_path(&text("path")),
                detail: String::new(),
                input: String::new(),
                output: String::new(),
                images: Vec::new(),
                sub: None,
            },
            ItemStatus::Done,
        ),
        // 扩展的工具：搜网页、生成图片……
        "Extension" => {
            let kind = text("kind");
            let (class, target) = match kind.as_str() {
                "web.search" => {
                    let query = text("query");
                    let target = match query.is_empty() {
                        true => (item["action"]["url"].as_str())
                            .unwrap_or_default()
                            .to_string(),
                        false => query,
                    };
                    (ToolClass::Web, target)
                }
                MADE => (ToolClass::Other, plain_path(&text("savedPath"))),
                _ => (ToolClass::Other, String::new()),
            };
            let body = Body::Tool {
                class,
                name: kind,
                target,
                detail: String::new(),
                input: text("revisedPrompt"),
                output: String::new(),
                images: Vec::new(),
                sub: None,
            };
            (body, status)
        }
        "Plan" => (Body::Plan { text: text("text") }, ItemStatus::Done),
        _ => return None,
    })
}

/// 命令：记的是参数表，多数是 `[shell, "-Command" | "-lc", 脚本]`，显示脚本那一段。
fn shown_command(command: &Value) -> String {
    let parts: Vec<&str> = (command.as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .collect();
    match parts.as_slice() {
        [_, flag, script] if matches!(*flag, "-Command" | "-c" | "-lc" | "/c") => {
            script.to_string()
        }
        _ if command.is_string() => command.as_str().unwrap_or_default().to_string(),
        _ => parts.join(" "),
    }
}

/// Codex 自己归了类、全是读取、列出、搜索的命令：第一项当目标，其余列在后面。
fn quiet(parsed: &[Value]) -> Option<(ToolClass, String, String)> {
    let first = parsed.first()?;
    let known =
        |one: &Value| matches!(one["type"].as_str(), Some("read" | "list_files" | "search"));
    if !parsed.iter().all(known) {
        return None;
    }
    let class = match first["type"].as_str() {
        Some("read") => ToolClass::Read,
        Some("search") => ToolClass::Search,
        _ => ToolClass::List,
    };
    let target = match class {
        ToolClass::Search => first["query"].as_str().or(first["path"].as_str()),
        _ => first["path"].as_str().or(first["name"].as_str()),
    };
    let names: Vec<&str> = (parsed.iter().skip(1))
        .filter_map(|one| one["path"].as_str().or_else(|| one["name"].as_str()))
        .collect();
    Some((
        class,
        target.unwrap_or_default().to_string(),
        names.join(", "),
    ))
}

/// `file:///C:/x`、`file:///home/x` → 普通的路径。
fn plain_path(path: &str) -> String {
    match path.strip_prefix("file://") {
        Some(rest) => fr_core::term_link::file_url_path(rest),
        None => path.to_string(),
    }
}

fn pretty(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Object(map) if map.is_empty() => String::new(),
        _ => serde_json::to_string_pretty(value).unwrap_or_default(),
    }
}

/// 末尾的 `max` 个字节（不切在字中间），前面的换成省略号。
fn tail(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut from = text.len() - max;
    while !text.is_char_boundary(from) {
        from += 1;
    }
    format!("…{}", &text[from..])
}

#[cfg(test)]
mod tests;
