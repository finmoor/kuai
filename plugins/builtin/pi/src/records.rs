//! 读 pi 存的会话记录（一行一条 JSON），出对话的条目。
//!
//! 记录的写法（1.2.0～1.12.0 上核对过）：
//!
//! - 第一行是会话的头；之后每条有 `id`、`parentId`，连成一棵树：在程序里回到前面另起一支（`/tree`）时，新的一条
//!   接在前面那条下面。现在这一支 = 从最后一行往上走到头。
//! - `message` 的 `role`：`user`、`assistant`（`content` 里是 `thinking`、`text`、`toolCall`）、`toolResult`（用
//!   `toolCallId` 对上调用）、`bashExecution`（人用 `!` 运行的命令）、`system`（不显示）。`assistant` 的 `stopReason`
//!   是 `toolUse` 时这一轮还没完；是 `error`、`errorMessage` 写着被中止的，是在命令运行时按了停止。
//! - 出了错要自己再试、上下文满了要压缩了再来的：跟着写一条 `context_edit`（`targetId` 是那条回答，`replacement` 是
//!   null）。等着再试时按了 Esc、没有东西可压缩的，后面不再写什么。
//! - `model_change`、`thinking_level_change` 是现在的模型、思考深度，`session_info` 是用 `/name` 起的名字。
//! - `edit` 的结果里有 `details.patch`（带行号的补丁）；`bash`、`powershell` 的退出码不是 0 时写在输出末尾。
//! - 图在 `content` 里：`{"type":"image","data":…,"mimeType":…}`，人附的和 `read` 读出来的都是。

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::SystemTime;

use fr_core::agent::{Body, EditOp, Fail, FileEdit, Hunk, Image, Item, ItemStatus, ToolClass};
use fr_core::quota::parse_time_ms;
use fr_plugin::proto::{ContextUse, ImageData, RecInfo, RecItem, Stop};
use serde_json::Value;

use crate::re;

mod book;

pub use book::{Books, items};
use book::{Lines, holds, parse};

/// 命令、工具的输出留末尾这么多字
const OUTPUT_MAX: usize = 64 * 1024;
/// 标题最多这么多字
const TITLE_MAX: usize = 80;
/// 找人最后说的几句时看文件末尾这么多字节
const SAID: u64 = 512 * 1024;
/// 人说的话、起的名字在原文里的样子
const FROM_USER: &str = r#""role":"user""#;
const NAMED: &str = r#""type":"session_info""#;

fn clip(text: &str) -> String {
    let from = text.char_indices().rev().nth(OUTPUT_MAX - 1);
    text[from.map_or(0, |(at, _)| at)..].into()
}

fn parts(content: &Value) -> impl Iterator<Item = &Value> {
    content.as_array().into_iter().flatten()
}

fn text_of(content: &Value) -> String {
    if let Some(text) = content.as_str() {
        return text.into();
    }
    let texts = parts(content).filter(|part| part["type"] == "text");
    let texts: Vec<_> = texts
        .map(|part| part["text"].as_str().unwrap_or_default())
        .collect();
    texts.join("\n")
}

/// 人说的那句话。用了技能的，记录里是 `/skill:名字` 展开成的整篇说明、后面跟着人写的：还写成敲进去的样子。
fn said_in(content: &Value) -> String {
    let text = text_of(content);
    if !text.starts_with("<skill ") {
        return text;
    }
    let skill = re!(r#"(?s)^<skill name="([^"]+)" location="[^"]*">\n.*?\n</skill>(?:\n\n(.+))?$"#);
    let Some(found) = skill.captures(&text) else {
        return text;
    };
    let more = found.get(2).map_or("", |more| more.as_str().trim());
    format!("/skill:{} {more}", &found[1]).trim_end().into()
}

fn first_line(text: &str) -> &str {
    text.trim().split('\n').next().unwrap_or_default()
}

fn pictures(content: &Value) -> impl Iterator<Item = &Value> {
    parts(content).filter(|part| part["type"] == "image")
}

/// 内容里的图，编号是 `<这一条的 id>#<第几张>`。只写编号和格式，要看时再取（[`image`]）。
fn images_of(id: &str, content: &Value) -> Vec<Image> {
    let images = pictures(content).enumerate();
    images
        .map(|(at, part)| Image {
            id: format!("{id}#{at}"),
            mime: part["mimeType"].as_str().unwrap_or_default().into(),
            name: String::new(),
        })
        .collect()
}

/// 记录里的一张图。
pub fn image(file: &Path, id: &str) -> Option<ImageData> {
    let (wanted, at) = id.rsplit_once('#')?;
    let at: usize = at.parse().ok()?;
    let mut lines = Lines::open(file).ok()?;
    while let Some(line) = lines.next().ok()? {
        let Some(entry) = holds(line, wanted).then(|| parse(line)).flatten() else {
            continue;
        };
        if entry["id"] == wanted
            && let Some(part) = pictures(&entry["message"]["content"]).nth(at)
        {
            return Some(ImageData {
                mime: part["mimeType"].as_str().unwrap_or_default().into(),
                data: part["data"].as_str()?.into(),
            });
        }
    }
    None
}

/// 一段字的各行，前面加上 `sign`：空的没有行，末尾的换行不另算一行。
fn signed(sign: char, text: &Value) -> Vec<String> {
    let text = text.as_str().unwrap_or_default();
    if text.is_empty() {
        return Vec::new();
    }
    let body = text.strip_suffix('\n').unwrap_or(text);
    let body = match body.len() < text.len() {
        true => body.strip_suffix('\r').unwrap_or(body),
        false => body,
    };
    body.split('\n')
        .map(|line| format!("{sign}{line}"))
        .collect()
}

/// 读了哪几行；整个读的是空的。
fn span(args: &Value) -> String {
    let count = |name: &str| args[name].as_f64().map_or(0, |count| count as i64);
    match (count("offset"), count("limit")) {
        (0, 0) => String::new(),
        (from, 0) => format!("{from}-"),
        (from, limit) => format!("{}-{}", from.max(1), from.max(1) + limit - 1),
    }
}

/// 补丁里的一处处改动，带着真的行号。不是补丁的是空的。
fn hunks_of(patch: &Value) -> Vec<Hunk> {
    let mut hunks: Vec<Hunk> = Vec::new();
    for line in patch.as_str().unwrap_or_default().split('\n') {
        let head = re!(r"^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@").captures(line);
        if let Some(head) = head {
            let start = |nth: usize| head[nth].parse().unwrap_or(0);
            hunks.push(Hunk {
                old_start: start(1),
                new_start: start(2),
                lines: Vec::new(),
            });
        } else if line.starts_with([' ', '+', '-'])
            && let Some(hunk) = hunks.last_mut()
        {
            hunk.lines.push(line.into());
        }
    }
    hunks
}

/// 一次工具调用 → 条目的内容。
fn tool_body(name: &str, args: &Value) -> Body {
    let arg = |name: &str| args[name].as_str().unwrap_or_default().to_string();
    let path = match args["path"].is_null() {
        true => arg("file_path"),
        false => arg("path"),
    };
    let tool = |class: ToolClass, target: String, detail: String| Body::Tool {
        class,
        name: name.into(),
        target,
        detail,
        input: String::new(),
        output: String::new(),
        images: Vec::new(),
        sub: None,
    };
    let edit = |op: EditOp, hunks: Vec<Hunk>| Body::Edit {
        files: vec![FileEdit::new(path.clone(), op, hunks)],
        output: String::new(),
    };
    match name {
        "bash" | "powershell" => Body::Command {
            command: arg("command"),
            cwd: String::new(),
            detail: String::new(),
            output: String::new(),
            exit: None,
            background: false,
        },
        "read" => tool(ToolClass::Read, path, span(args)),
        "ls" | "find" => match args["pattern"].is_null() {
            true => tool(ToolClass::List, path, String::new()),
            false => tool(ToolClass::List, arg("pattern"), path),
        },
        "grep" => tool(ToolClass::Search, arg("pattern"), path),
        "write" => edit(
            EditOp::Add,
            vec![Hunk {
                old_start: 0,
                new_start: 1,
                lines: signed('+', &args["content"]),
            }],
        ),
        "edit" => {
            // 一处或几处「把这段换成那段」
            let one = std::slice::from_ref(args);
            let edits = args["edits"].as_array().map_or(one, Vec::as_slice);
            let hunks = edits.iter().map(|edit| Hunk {
                old_start: 0,
                new_start: 0,
                lines: [signed('-', &edit["oldText"]), signed('+', &edit["newText"])].concat(),
            });
            edit(EditOp::Update, hunks.collect())
        }
        _ => {
            // MCP 的工具叫 `mcp__<服务>__<工具>`
            let mut body = match name.strip_prefix("mcp__") {
                Some(name) => tool(ToolClass::Mcp, name.replacen("__", " · ", 1), String::new()),
                None => tool(ToolClass::Other, path, String::new()),
            };
            if let Body::Tool { input, .. } = &mut body
                && args.as_object().is_some_and(|args| !args.is_empty())
            {
                *input = serde_json::to_string_pretty(args).unwrap_or_default();
            }
            body
        }
    }
}

/// 结果写进哪次调用。
fn answered(body: &mut Body, id: &str, message: &Value) {
    let text = text_of(&message["content"]);
    let failed = message["isError"] == true;
    match body {
        Body::Command { output, exit, .. } => {
            let found = re!(r"\n*Command exited with code (-?\d+)$").captures(&text);
            let (said, code) = match &found {
                Some(found) => (
                    &text[..found.get(0).map_or(0, |whole| whole.start())],
                    found[1].parse().ok(),
                ),
                None => (&*text, (!failed).then_some(0)),
            };
            *exit = code;
            *output = match said {
                "(no output)" => String::new(),
                said => clip(said),
            };
        }
        Body::Edit { files, output } => {
            if failed {
                *output = clip(&text);
            }
            let hunks = hunks_of(&message["details"]["patch"]);
            if let Some(file) = files.first_mut().filter(|_| !hunks.is_empty()) {
                *file = FileEdit::new(file.path.clone(), file.op, hunks);
            }
        }
        Body::Tool { output, images, .. } => {
            *output = clip(&text);
            *images = images_of(id, &message["content"]);
        }
        _ => {}
    }
}

/// 出错归成哪一类。原话里多半有状态码：`Anthropic API error (529): …`、`429 {…}`。先看说得最明白的。
fn blame(text: &str) -> Fail {
    let kinds = [
        (
            Fail::Limit,
            re!(
                r"(?i)usage.?limit|insufficient_quota|exceeded your current quota|quota exceeded|out of budget|available balance|credit balance|billing"
            ),
        ),
        (
            Fail::RateLimited,
            re!(r"(?i)rate.?limit|too many requests|throttl"),
        ),
        (
            Fail::ContextFull,
            re!(
                r"(?i)(?:prompt|input).{0,40}too l(?:ong|arge)|request_too_large|context.?(?:length|window|size)|maximum prompt length|maximum allowed input length|exceeds max length|range of input length|too many tokens|token limit exceeded|reduce the length"
            ),
        ),
        (
            Fail::Auth,
            re!(
                r"(?i)\b40[13]\b|api key|unauthorized|authentication|permission.?denied|not logged in|log ?in\b"
            ),
        ),
        (Fail::RateLimited, re!(r"\b429\b")),
        (
            Fail::Overloaded,
            re!(
                r"(?i)\b5(?:03|29)\b|overloaded|server_busy|currently busy|high demand|at capacity|service.?unavailable"
            ),
        ),
        (
            Fail::Network,
            re!(
                r"(?i)network|connection|connect\b|closed|fetch failed|getaddrinfo|ENOTFOUND|EAI_AGAIN|ECONN|socket|timed? ?out|terminated|ended (?:without|before)|before headers"
            ),
        ),
        (
            Fail::Server,
            re!(r"(?i)\b5\d\d\b|server.?error|internal.?error|provider.?returned"),
        ),
    ];
    (kinds.into_iter())
        .find(|(_, kind)| kind.is_match(text))
        .map_or(Fail::Other, |(fail, _)| fail)
}

/// 出错的一条里写什么。`at` 是出错的时刻：额度用完的，原话里有的写着过多少分钟再试。
fn failure(text: &str, at: u64, retries: u32) -> Body {
    let fail = blame(text);
    let wait = re!(r"(?i)try again in ~?(\d+) min").captures(text);
    let wait = wait.filter(|_| fail == Fail::Limit);
    let wait = wait.and_then(|wait| wait[1].parse::<u64>().ok());
    Body::Error {
        text: text.into(),
        text_en: String::new(),
        fail,
        retries,
        limit: String::new(),
        resets: wait.map(|minutes| (at + 500) / 1000 + minutes * 60),
    }
}

/// 按了停止，记成一条出错，写的是这样一句
fn aborted(text: &str) -> bool {
    re!(r"^(?:This operation|Request) was aborted\.?$").is_match(text)
}

fn notice(text: impl Into<String>, text_en: &str) -> Body {
    Body::Notice {
        text: text.into(),
        text_en: text_en.into(),
        warn: false,
    }
}

/// 攒着的条目。
#[derive(Default)]
struct Items {
    /// 第几次读到变化；条目记着自己是哪一次变的
    epoch: u64,
    list: Vec<Entry>,
    places: HashMap<String, usize>,
    info: RecInfo,
    /// 最后一轮还没写完
    open: bool,
}

struct Entry {
    rec: RecItem,
    changed: u64,
}

impl Items {
    fn put(&mut self, item: Item) {
        self.put_rec(RecItem::new(item));
    }

    /// 放一条：编号没见过的接在最后，见过的换掉原来那条、位置不动。
    fn put_rec(&mut self, rec: RecItem) {
        let epoch = self.epoch;
        let Some(&at) = self.places.get(&rec.item.id) else {
            self.places.insert(rec.item.id.clone(), self.list.len());
            self.list.push(Entry {
                rec,
                changed: epoch,
            });
            return;
        };
        let old = &mut self.list[at];
        if same(&old.rec, &rec) {
            return;
        }
        // 一次读里改了几回只算一回
        let rev = old.rec.rev + u64::from(old.changed != epoch);
        *old = Entry {
            rec: RecItem { rev, ..rec },
            changed: epoch,
        };
    }

    /// 改见过的一条。
    fn change(&mut self, id: &str, change: impl FnOnce(&mut Item)) {
        let known = self.places.get(id).map(|at| &self.list[*at].rec.item);
        if let Some(mut item) = known.cloned() {
            change(&mut item);
            self.put(item);
        }
    }

    /// 从头又读了一遍：和原来的 `old` 比，没变的照旧。前面的对不上了（记录被重写、换了一支）回假。
    fn follow(&mut self, old: Vec<Entry>) -> bool {
        let id = |entry: &Entry| entry.rec.item.id.clone();
        let kept = |(at, was): (usize, &Entry)| self.list.get(at).map(id) == Some(id(was));
        if !old.iter().enumerate().all(kept) {
            return false;
        }
        for (now, was) in self.list.iter_mut().zip(old) {
            match same(&now.rec, &was.rec) {
                true => *now = was,
                false => now.rec.rev = was.rec.rev + 1,
            }
        }
        true
    }
}

/// 除了修订号以外一样。
fn same(a: &RecItem, b: &RecItem) -> bool {
    a.item == b.item && a.stop == b.stop
}

/// 最后一条回答，等着看是不是这一轮的末尾。
struct Ending {
    entry: Value,
    at: u64,
    end: u64,
    /// 程序去掉了它，要再来一次
    again: bool,
}

/// 照先后一条条读，往 [`Items`] 里放。
#[derive(Default)]
struct Reader {
    /// 见过的调用，编号也是条目的编号
    calls: HashSet<String>,
    /// 还没等到结果的几条
    waiting: Vec<String>,
    /// 上一条的编号
    last: Option<String>,
    turn: u32,
    began: u64,
    /// 第一句话的开头：没起名字时拿它当标题
    first: Option<String>,
    ending: Option<Ending>,
    /// 当成末尾放进去了的那一条：编号，和放的时候知不知道程序要再来一次
    ended: Option<(String, bool)>,
    /// 这一轮里自己重试过几次
    retries: u32,
    /// 从头读时先知道的：程序去掉了、要再来一次的几条
    redone: HashSet<String>,
}

impl Reader {
    fn new(redone: HashSet<String>) -> Reader {
        Reader {
            redone,
            ..Reader::default()
        }
    }

    /// 收一条。接不上（回到前面另起了一支、当成末尾的其实要再来）的回假，要照现在这一支从头再读。
    fn add(&mut self, items: &mut Items, entry: Value) -> bool {
        let text = |name: &str| entry[name].as_str();
        let (kind, id) = match (text("type"), text("id")) {
            (Some("session") | None, _) | (_, None) => return true,
            (Some(kind), Some(id)) => (kind.to_string(), id.to_string()),
        };
        if self.last.is_some() && text("parentId") != self.last.as_deref() {
            return false;
        }
        let role = match &*kind {
            "message" => entry["message"]["role"].as_str().unwrap_or_default(),
            _ => "",
        };
        let edit = kind == "context_edit" && entry["replacement"].is_null();
        let redone = edit.then(|| text("targetId")).flatten();
        if let Some((ended, again)) = &self.ended
            && match again {
                true => role == "assistant",
                false => redone == Some(&**ended),
            }
        {
            return false;
        }
        self.last = Some(id.clone());
        if let Some(ending) = &mut self.ending {
            if redone.is_some() && redone == ending.entry["id"].as_str() {
                ending.again = true;
            } else if !ending.again || role == "user" {
                self.finish(items);
            } else if role == "assistant" {
                // 再来的这一次：上一次的不算了
                self.retries += u32::from(ending.entry["message"]["stopReason"] == "error");
                self.ending = None;
            }
        }
        let at = text("timestamp").and_then(parse_time_ms).unwrap_or(0);
        let info = &mut items.info;
        match &*kind {
            "message" => match role {
                "user" => self.asked(items, &id, &entry["message"], at),
                "assistant" => self.answer(items, entry, at),
                "toolResult" => self.returned(items, &id, &entry["message"], at),
                "bashExecution" => self.ran(items, &id, &entry["message"], at),
                _ => {}
            },
            "model_change" => {
                let (provider, model) = (text("provider"), text("modelId"));
                info.model = provider.zip(model).map(|(a, b)| format!("{a}/{b}"));
            }
            "thinking_level_change" => info.effort = text("thinkingLevel").map(str::to_string),
            // 空的是去掉了名字
            "session_info" => {
                let name = text("name").unwrap_or_default().trim();
                let name = (!name.is_empty()).then(|| name.to_string());
                info.title = name.or_else(|| self.first.clone());
            }
            "compaction" => {
                let note = notice("对话已压缩", "Conversation compacted");
                self.put(items, id, at, note, ItemStatus::Done);
            }
            "branch_summary" => {
                let note = notice("已总结离开的分支", "Summarized the branch you left");
                self.put(items, id, at, note, ItemStatus::Done);
            }
            // 扩展给人看的话
            "custom_message" if entry["display"] == true => {
                let said = text_of(&entry["content"]);
                if !said.trim().is_empty() {
                    self.put(items, id, at, notice(said.trim(), ""), ItemStatus::Done);
                }
            }
            _ => {}
        }
        true
    }

    /// 读到末尾了：等着看的那条，程序没说要再来的、已经停着的（`stopped`），就是这一轮的末尾。
    fn end(&mut self, items: &mut Items, stopped: bool) {
        if (self.ending.as_ref()).is_some_and(|ending| stopped || !ending.again) {
            self.finish(items);
        }
    }

    fn put(&self, items: &mut Items, id: String, at: u64, body: Body, status: ItemStatus) {
        items.put(Item {
            id,
            turn: self.turn,
            at,
            end: None,
            status,
            body,
        });
    }

    fn begin(&mut self, items: &mut Items, at: u64) {
        (self.turn, self.began, self.retries) = (self.turn + 1, at, 0);
        self.ended = None;
        items.open = true;
    }

    fn close(&mut self, items: &mut Items, at: u64, stop: Stop) {
        let ms = at.saturating_sub(self.began);
        items.put_rec(RecItem::turn(self.turn, at, ms, stop));
        items.open = false;
        // 被打断的：没等到结果的调用
        for id in self.waiting.drain(..) {
            items.change(&id, |item| item.status = ItemStatus::Stopped);
        }
    }

    /// 等着看的那条就是这一轮的末尾。
    fn finish(&mut self, items: &mut Items) {
        let Some(Ending {
            entry,
            at,
            end,
            again,
        }) = self.ending.take()
        else {
            return;
        };
        self.spoken(items, &entry, at);
        let id = entry["id"].as_str().unwrap_or_default();
        self.ended = Some((id.into(), again));
        let message = &entry["message"];
        let why = message["errorMessage"].as_str().unwrap_or_default();
        let stop = match message["stopReason"].as_str() {
            _ if aborted(why) => Stop::Interrupted,
            Some("aborted") => Stop::Interrupted,
            Some("error") => {
                let body = failure(why, end, self.retries);
                let stop = match &body {
                    Body::Error { fail, .. } if *fail == Fail::Limit => Stop::Limit,
                    Body::Error { fail, .. } if *fail == Fail::Auth => Stop::Auth,
                    _ => Stop::Error,
                };
                self.put(items, format!("{id}.error"), end, body, ItemStatus::Done);
                stop
            }
            _ => Stop::Done,
        };
        self.close(items, end, stop);
    }

    /// 一条回答里的思考、说的话、调用。
    fn spoken(&mut self, items: &mut Items, entry: &Value, at: u64) {
        for (index, part) in parts(&entry["message"]["content"]).enumerate() {
            let id = format!("{}.{index}", entry["id"].as_str().unwrap_or_default());
            let text = |name: &str| {
                let text = part[name].as_str().unwrap_or_default();
                (!text.is_empty()).then(|| text.to_string())
            };
            let said = match part["type"].as_str() {
                Some("thinking") => text("thinking").map(|text| Body::Reasoning {
                    text,
                    folded: false,
                }),
                Some("text") => text("text").map(|text| Body::Assistant { text }),
                Some("toolCall") => {
                    let call = text("id").unwrap_or(id);
                    let name = part["name"].as_str().unwrap_or_default();
                    let body = tool_body(name, &part["arguments"]);
                    self.put(items, call.clone(), at, body, ItemStatus::Running);
                    self.calls.insert(call.clone());
                    self.waiting.push(call);
                    continue;
                }
                _ => None,
            };
            if let Some(body) = said {
                self.put(items, id, at, body, ItemStatus::Done);
            }
        }
    }

    fn asked(&mut self, items: &mut Items, id: &str, message: &Value, at: u64) {
        // 干活时插进来的一句，等手上的调用都有了结果才写，还算这一轮。有没结果的：上一轮没写完就说了下一句
        if items.open && !self.waiting.is_empty() {
            self.close(items, at, Stop::Interrupted);
        }
        if !items.open {
            self.begin(items, at);
        }
        let text = said_in(&message["content"]);
        if self.first.is_none() {
            self.first = shortened(&text);
            let title = &mut items.info.title;
            *title = title.take().or_else(|| self.first.clone());
        }
        let body = Body::User {
            text,
            images: images_of(id, &message["content"]),
        };
        self.put(items, id.into(), at, body, ItemStatus::Done);
    }

    fn answer(&mut self, items: &mut Items, entry: Value, at: u64) {
        // 没人说话自己接着干的（扩展叫的）
        if !items.open {
            self.begin(items, at);
        }
        let message = &entry["message"];
        items.info.turn = self.turn;
        if let Some(used) = message["usage"]["totalTokens"]
            .as_u64()
            .filter(|used| *used > 0)
        {
            items.info.context = Some(ContextUse { used, max: 0 });
        }
        if message["stopReason"] == "toolUse" {
            return self.spoken(items, &entry, at);
        }
        let time = |name: &str| message[name].as_u64().filter(|time| *time > 0);
        let end = (time("timestamp").zip(time("durationMs"))).map_or(at, |(at, ms)| at + ms);
        let again = (entry["id"].as_str()).is_some_and(|id| self.redone.contains(id));
        self.ending = Some(Ending {
            entry,
            at,
            end,
            again,
        });
    }

    fn returned(&mut self, items: &mut Items, id: &str, message: &Value, at: u64) {
        let call = message["toolCallId"].as_str();
        let Some(call) = call.and_then(|call| self.calls.get(call)) else {
            return;
        };
        self.waiting.retain(|waiting| waiting != call);
        let stopped = || re!(r"Command aborted$").is_match(&text_of(&message["content"]));
        let status = match message["isError"] == true {
            false => ItemStatus::Done,
            true if stopped() => ItemStatus::Stopped,
            true => ItemStatus::Failed,
        };
        items.change(call, |item| {
            answered(&mut item.body, id, message);
            (item.status, item.end) = (status, Some(at));
        });
    }

    /// 人用 `!`（`!!`：不交给模型）运行的命令，自成一轮；干活时运行的算这一轮。
    fn ran(&mut self, items: &mut Items, id: &str, message: &Value, at: u64) {
        let alone = !items.open;
        if alone {
            self.begin(items, at);
        }
        let text = |name: &str| message[name].as_str().unwrap_or_default();
        let mark = match message["excludeFromContext"] == true {
            true => "!!",
            false => "!",
        };
        let said = Body::User {
            text: format!("{mark}{}", text("command")),
            images: Vec::new(),
        };
        self.put(items, format!("{id}:said"), at, said, ItemStatus::Done);
        let exit = message["exitCode"].as_i64().map(|exit| exit as i32);
        let status = match exit {
            _ if message["cancelled"] == true => ItemStatus::Stopped,
            None | Some(0) => ItemStatus::Done,
            Some(_) => ItemStatus::Failed,
        };
        let body = Body::Command {
            command: text("command").into(),
            cwd: String::new(),
            detail: String::new(),
            output: clip(text("output")),
            exit,
            background: false,
        };
        self.put(items, id.into(), at, body, status);
        if alone {
            self.close(items, at, Stop::Done);
        }
    }
}

/// 一句话当标题用：第一行，太长的截断。没有字的（只发了图）没有。
fn shortened(said: &str) -> Option<String> {
    let line = first_line(said);
    (!line.is_empty()).then(|| line.chars().take(TITLE_MAX).collect())
}

/// 一份记录的标题：用 `/name` 起的名字，没有的是第一句话的开头。还没说话、读不了的是空的。文件没变的用上次的。
pub fn title(file: &Path) -> String {
    type Known = HashMap<PathBuf, ((u64, Option<SystemTime>), String)>;
    static KNOWN: LazyLock<Mutex<Known>> = LazyLock::new(Mutex::default);
    let known = || KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(meta) = file.metadata() else {
        return String::new();
    };
    let stamp = (meta.len(), meta.modified().ok());
    if let Some((_, title)) = known().get(file).filter(|(kept, _)| *kept == stamp) {
        return title.clone();
    }
    let mut first = None;
    let mut name = String::new();
    let Ok(mut lines) = Lines::open(file) else {
        return String::new();
    };
    while let Ok(Some(line)) = lines.next() {
        if !holds(line, NAMED) && (first.is_some() || !holds(line, FROM_USER)) {
            continue;
        }
        let entry = parse(line).unwrap_or_default();
        if entry["type"] == "session_info" {
            name = entry["name"].as_str().unwrap_or_default().trim().into();
        } else if first.is_none() && entry["message"]["role"] == "user" {
            first = shortened(&said_in(&entry["message"]["content"]));
        }
    }
    let title = match name.is_empty() {
        true => first.unwrap_or_default(),
        false => name,
    };
    known().insert(file.to_path_buf(), (stamp, title.clone()));
    title
}

/// 一份记录里人最后说的几句话（各取第一行），早的在前。只看末尾一段。
pub fn said(file: &Path, count: usize) -> Vec<String> {
    let read = || -> std::io::Result<Vec<u8>> {
        let mut file = File::open(file)?;
        let from = file.metadata()?.len().saturating_sub(SAID);
        file.seek(SeekFrom::Start(from))?;
        let mut some = Vec::new();
        file.take(SAID).read_to_end(&mut some)?;
        // 切断了的那一行不要
        if from > 0 {
            let cut = some.iter().position(|byte| *byte == b'\n');
            some.drain(..cut.map_or(some.len(), |cut| cut + 1));
        }
        Ok(some)
    };
    let mut found: Vec<String> = (read().unwrap_or_default())
        .split_inclusive(|byte| *byte == b'\n')
        .filter(|line| line.ends_with(b"\n") && holds(line, FROM_USER))
        .filter_map(parse)
        .filter(|entry| entry["message"]["role"] == "user")
        .map(|entry| first_line(&said_in(&entry["message"]["content"])).to_string())
        .filter(|said| !said.is_empty())
        .collect();
    found.drain(..found.len().saturating_sub(count));
    found
}

#[cfg(test)]
mod tests;
