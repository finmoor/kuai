//! 读 Antigravity CLI 存的会话记录（`transcript_full.jsonl`、`transcript.jsonl`，一行一步 JSON），出对话的条目。
//!
//! 记录的写法（1.6.4、1.6.7 上核对过）：每行有 `step_index source type status created_at content`。
//!
//! - `USER_INPUT`：用户的话在 `<USER_REQUEST>` 里，后面跟着时间、换过的设置这些元数据；附的图在 `media`。
//!   规划模式下程序在话前面加 `/plan `。
//! - `PLANNER_RESPONSE`：模型这一次说的，说完才写，`created_at` 却是开始说的时候。`thinking`、`content`、
//!   `tool_calls`；没有调用的就是这一轮最后的回答。`model` 是 `gemini-4-neon-low`（带着思考深度）。
//! - `GENERIC`：一次调用的结果，接在那一步后面，几个调用就依次几行。开头两行是起止时间；人拒绝的 `status` 是
//!   `ERROR`，被打断的是 `CANCELED`，这两样以后没有别的行，这一轮就停下。模型正说着时打断的什么都不写，由画面认
//!   （见 [`crate::halt`]）；出错的也不写，只是空着一个步号。命令跑过十来秒转到后台，`status` 是 `RUNNING`，内容里有
//!   任务号。
//! - `SYSTEM_MESSAGE`：子代理的回话、后台命令的结果（跑完的写 `finished`，停掉的写 `was canceled`）。它会在回答以后
//!   把模型叫醒，接着干。程序闲着时人在 `/tasks` 里停掉的不写；停掉的子代理到说下一句时才写（`Subagent "…" has been
//!   explicitly canceled`），它自己的记录里当时就有（见 [`dropped`]）。
//! - `ERROR_MESSAGE`：请求出错、回答不合规矩、被拦下。多半自己重试，接着说的还是这一轮。
//! - `CHECKPOINT`：压缩了对话。
//!
//! 回退对话（`/rewind`）不改前面的，从退到的那一步起接着写，步号又小回去：后写的算数，见 [`Reader::add`]。
//!
//! `transcript.jsonl` 里长的内容截断了，调用的参数是再编码一次的 JSON；`transcript_full.jsonl` 是全的，参数是原样的。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use fr_core::agent::{
    Body, EditOp, Fail, FileEdit, Hunk, Image, Item, ItemStatus, Sub, SubTalk, Todo, TodoState,
    ToolClass,
};
use fr_core::quota::parse_time_ms;
use fr_plugin::proto::{ContextUse, ImageData, RecBackground, RecInfo, RecItem, RecSub, Stop};
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::Reply;
use serde_json::{Map, Value};

use crate::models::split;
use crate::{re, sessions};

mod book;

pub use book::{Books, items, peek};

/// 命令、工具的输出留末尾这么多字
const OUTPUT_MAX: usize = 64 * 1024;
/// 读文件、列目录、搜索的结果留开头这么多字
const LISTING_MAX: usize = 8 * 1024;
/// 后台来的话留开头这么多字
const TOLD_MAX: usize = 2000;
/// 子代理的记录看开头这么多字节，取最后这么多步
const SUB_PEEK: u64 = 512 * 1024;
const SUB_STEPS: usize = 20;
/// 列出子代理时，派它做什么最多写这么多字
const TITLE_MAX: usize = 120;
/// 模型说一次最多这么久（毫秒）：文件修改的时刻比它晚得多的，是拷过、动过，不是说完的时候
const SPEAK_MAX: u64 = 10 * 60 * 1000;
/// 对话里的一张图最大多少字节
const IMAGE_MAX: u64 = 32 << 20;
/// 生成图片的工具
const DRAW: &str = "generate_image";
/// 看、停后台命令的工具
const MANAGE: &str = "manage_task";

fn tail(text: &str, max: usize) -> String {
    match text.char_indices().rev().nth(max.saturating_sub(1)) {
        Some((from, _)) if from > 0 => format!("…\n{}", &text[from..]),
        _ => text.into(),
    }
}

fn head(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((to, _)) => format!("{}\n…", &text[..to]),
        None => text.into(),
    }
}

fn time(text: &str) -> u64 {
    parse_time_ms(text).unwrap_or(0)
}

/// 换行都写成 `\n` 的内容。
fn content(entry: &Value) -> String {
    let text = entry["content"].as_str().unwrap_or_default();
    text.replace("\r\n", "\n")
}

/// 人说的话，去掉元数据。规划模式下程序加的 `/plan ` 也去掉。
pub fn said(entry: &Value) -> String {
    const OPEN: &str = "<USER_REQUEST>";
    let content = content(entry);
    let Some(start) = content.find(OPEN) else {
        return content.trim().into();
    };
    let inner = &content[start + OPEN.len()..];
    let end = re!(r"</USER_REQUEST>\s*(?:<[A-Z_]+>|$)").find(inner);
    let (text, rest) = inner.split_at(end.map_or(inner.len(), |end| end.start()));
    // 没写完的：元数据也可能在里面
    let rest = if rest.is_empty() { inner } else { rest };
    let text = text.trim();
    match rest.contains("\n/plan is a [Slash Command]") {
        true => re!(r"^/plan\s+").replace(text, "").into(),
        false => text.into(),
    }
}

/// 换过的模型：``setting `Model Selection` from A to B.``。刚开对话的那次（从 None 换来）不算。
fn switched(entry: &Value) -> Option<String> {
    let text = entry["content"].as_str()?;
    let found = re!(r"setting `Model Selection` from (.+?) to (.+?)\. No need").captures(text)?;
    (&found[1] != "None" && found[1] != found[2]).then(|| found[2].to_string())
}

/// 一次调用的参数。
fn args_of(call: &Value, whole: bool) -> Map<String, Value> {
    let mut args = call["args"].as_object().cloned().unwrap_or_default();
    if !whole {
        for value in args.values_mut() {
            // 截断了的读不出，照原样
            if let Some(read) = value
                .as_str()
                .and_then(|text| serde_json::from_str(text).ok())
            {
                *value = read;
            }
        }
    }
    args
}

/// 字、数写成字；别的是空的。
fn text_of(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// 参数里头一个有的：同一样东西各个工具叫法不同。
fn arg<'a>(args: &Map<String, Value>, names: impl IntoIterator<Item = &'a str>) -> String {
    (names.into_iter())
        .find_map(|name| text_of(args.get(name)?))
        .unwrap_or_default()
}

/// 一组里各项的这个参数。
fn each(list: Option<&Value>) -> impl Iterator<Item = &Value> {
    list.and_then(Value::as_array).into_iter().flatten()
}

const PATHS: [&str; 7] = [
    "Path",
    "AbsolutePath",
    "TargetFile",
    "FilePath",
    "DirectoryPath",
    "SearchPath",
    "SearchDirectory",
];

/// 一处改动：两头没变的行当上下文。
fn hunk(before: &str, after: &str, start: u64) -> Hunk {
    let (before, after) = (before.replace("\r\n", "\n"), after.replace("\r\n", "\n"));
    let rows = |text: &'_ str| -> Vec<String> {
        match text {
            "" => Vec::new(),
            text => (text.strip_suffix('\n').unwrap_or(text).split('\n'))
                .map(str::to_string)
                .collect(),
        }
    };
    let (old, now) = (rows(&before), rows(&after));
    let top = old.iter().zip(&now).take_while(|(a, b)| a == b).count();
    let same = (old[top..].iter().rev())
        .zip(now[top..].iter().rev())
        .take_while(|(a, b)| a == b);
    let end = same.count();
    let mark = |sign: char, rows: &[String]| -> Vec<String> {
        rows.iter().map(|row| format!("{sign}{row}")).collect()
    };
    let lines = [
        mark(' ', &old[..top]),
        mark('-', &old[top..old.len() - end]),
        mark('+', &now[top..now.len() - end]),
        mark(' ', &old[old.len() - end..]),
    ];
    Hunk {
        old_start: 0,
        new_start: start,
        lines: lines.concat(),
    }
}

fn edited(path: &str, op: EditOp, pairs: &[(String, String)]) -> Body {
    let start = u64::from(op == EditOp::Add);
    let hunks = pairs
        .iter()
        .map(|(before, after)| hunk(before, after, start));
    Body::Edit {
        files: vec![FileEdit::new(path, op, hunks.collect())],
        output: String::new(),
    }
}

/// 参数写成 JSON，展开时看。
fn written(args: &Value) -> String {
    serde_json::to_string_pretty(args).unwrap_or_default()
}

/// 一次工具调用 → 条目的内容。
fn tool_body(name: &str, args: Map<String, Value>) -> Body {
    let path = || arg(&args, PATHS);
    let arg = |names: &[&str]| arg(&args, names.iter().copied());
    let tool = |class: ToolClass, target: String, detail: String, input: String| Body::Tool {
        class,
        name: name.into(),
        target,
        detail,
        input,
        output: String::new(),
        images: Vec::new(),
        sub: None,
    };
    let none = String::new;
    match name {
        "run_command" => Body::Command {
            command: arg(&["CommandLine"]),
            cwd: arg(&["Cwd"]),
            detail: arg(&["toolSummary"]),
            output: String::new(),
            exit: None,
            background: false,
        },
        "write_file" | "write_to_file" => {
            let text = arg(&["Content", "CodeContent"]);
            let meta = args.get("ArtifactMetadata").unwrap_or(&Value::Null);
            // 请用户过目的那份计划
            if meta["RequestFeedback"] == true {
                return Body::Plan { text };
            }
            let op = match args.get("Append") == Some(&Value::Bool(true)) {
                true => EditOp::Update,
                false => EditOp::Add,
            };
            edited(&path(), op, &[(String::new(), text)])
        }
        "edit_file" | "replace_file_content" => {
            let before = arg(&["Target", "TargetContent"]);
            let after = arg(&["Replacement", "ReplacementContent"]);
            edited(&path(), EditOp::Update, &[(before, after)])
        }
        "multi_replace_file_content" => {
            let pairs = each(args.get("ReplacementChunks")).map(|one| {
                let of = |name: &str| text_of(&one[name]).unwrap_or_default();
                (of("TargetContent"), of("ReplacementContent"))
            });
            edited(&path(), EditOp::Update, &pairs.collect::<Vec<_>>())
        }
        "delete_file" => edited(&path(), EditOp::Delete, &[]),
        "read_file" | "view_file" => {
            let detail = match arg(&["StartLine", "Offset"]) {
                from if from.is_empty() => from,
                from => format!("{from}-{}", arg(&["EndLine"])),
            };
            tool(ToolClass::Read, path(), detail, none())
        }
        "list_dir" | "list_directory" => tool(ToolClass::List, path(), none(), none()),
        "find_by_name" | "glob" => {
            tool(ToolClass::List, arg(&["Pattern", "Query"]), path(), none())
        }
        "grep_search" | "code_search" => tool(
            ToolClass::Search,
            arg(&["Query", "Pattern"]),
            path(),
            none(),
        ),
        "search_web" | "google_search" => {
            tool(ToolClass::Web, arg(&["query", "Query"]), none(), none())
        }
        "read_url_content" => tool(ToolClass::Fetch, arg(&["Url", "url"]), none(), none()),
        "invoke_subagent" => {
            let (role, kind) = (arg(&["Role", "TypeName"]), arg(&["TypeName"]));
            tool(ToolClass::Agent, role, kind, arg(&["Prompt"]))
        }
        "call_mcp_tool" => {
            let target = format!("{} · {}", arg(&["ServerName"]), arg(&["ToolName"]));
            let empty = Value::Object(Map::new());
            let given = args.get("Arguments").filter(|given| !given.is_null());
            tool(
                ToolClass::Mcp,
                target,
                none(),
                written(given.unwrap_or(&empty)),
            )
        }
        "update_steps" => Body::Todo {
            todos: each(args.get("steps"))
                .map(|one| Todo {
                    text: text_of(&one["title"]).unwrap_or_default(),
                    state: match one["status"].as_str() {
                        Some("done") => TodoState::Done,
                        Some("skipped") => TodoState::Skipped,
                        Some("failed") => TodoState::Failed,
                        Some("in_progress") => TodoState::Active,
                        _ => TodoState::Pending,
                    },
                })
                .collect(),
        },
        // 看、停后台的命令：是哪一条由 [`Reader::answered`] 填
        MANAGE => Body::Tool {
            class: ToolClass::Other,
            name: format!("{MANAGE}.{}", arg(&["Action"]).to_lowercase()),
            target: String::new(),
            detail: String::new(),
            input: String::new(),
            output: String::new(),
            images: Vec::new(),
            sub: None,
        },
        DRAW => tool(
            ToolClass::Other,
            arg(&["ImageName"]),
            none(),
            arg(&["Prompt"]),
        ),
        "ask_question" => {
            let asked = each(args.get("questions"))
                .map(|one| text_of(&one["question"]).unwrap_or_default());
            let asked = asked.collect::<Vec<_>>().join("\n");
            tool(ToolClass::Other, asked, none(), none())
        }
        _ => {
            let names = [&["toolSummary"], &PATHS[..], &["Action"]].concat();
            let target = arg(&names);
            tool(ToolClass::Other, target, none(), written(&args.into()))
        }
    }
}

/// 一次调用的结果。
struct Outcome {
    text: String,
    began: u64,
    ended: u64,
}

/// 一次调用的结果：去掉开头的起止时间，时间另给。
fn result_of(entry: &Value) -> Outcome {
    let text = content(entry);
    let stamps = re!(r"^Created At: (\S+)\n(?:Completed At: (\S+)(?:\n|$))?").captures(&text);
    let written = entry["created_at"].as_str().map_or(0, time);
    let stamp = |nth: usize| {
        let stamp = stamps.as_ref().and_then(|found| found.get(nth));
        (stamp.map(|stamp| time(stamp.as_str())))
            .filter(|at| *at > 0)
            .unwrap_or(written)
    };
    let (began, ended) = (stamp(1), stamp(2));
    let rest = &text[stamps.as_ref().map_or(0, |found| found[0].len())..];
    let rest = rest
        .strip_prefix("Encountered error in step execution: ")
        .unwrap_or(rest);
    Outcome {
        text: rest.into(),
        began,
        ended,
    }
}

/// 一次调用做成了没有。`text` 是它的结果。
fn status_of(entry: &Value, text: &str) -> ItemStatus {
    let error = entry["error"].as_str().unwrap_or(text);
    match entry["status"].as_str() {
        Some("ERROR") if re!(r"\buser denied permission\b").is_match(error) => ItemStatus::Declined,
        // `INVALID`：参数不对，没有做
        Some("ERROR" | "INVALID") => ItemStatus::Failed,
        Some("CANCELED" | "INTERRUPTED") => ItemStatus::Stopped,
        _ => ItemStatus::Done,
    }
}

/// 命令的结果。
struct Ran {
    /// 转到后台的任务号
    task: Option<String>,
    exit: Option<i32>,
    output: String,
}

/// 命令的结果：`Command exited with code 0.` 下面是输出；转到后台的是任务号和到现在为止的输出。
fn ran(text: &str) -> Ran {
    const LOG: &str = "\nLog output:\n";
    let clean = |text: &str| tail(text.trim_start_matches('\n').trim_end(), OUTPUT_MAX);
    let task = text.strip_prefix("Tool is running as a background task with task id: ");
    let task = task.and_then(|rest| rest.split_whitespace().next());
    if let Some(task) = task {
        return Ran {
            task: Some(task.into()),
            exit: None,
            output: text
                .find(LOG)
                .map_or_else(String::new, |at| clean(&text[at + LOG.len()..])),
        };
    }
    let done =
        re!(r"^(?:Duration: .*\n)?Command exited with code (-?\d+)\.\s*(?:Command output:\n)?");
    let found = done.captures(text);
    Ran {
        task: None,
        exit: found.as_ref().and_then(|found| found[1].parse().ok()),
        output: clean(&text[found.map_or(0, |found| found[0].len())..]),
    }
}

/// 附的图：编号里写着第几步、第几张。
fn pictures(entry: &Value) -> Vec<Image> {
    (each(entry.get("media")).enumerate())
        .filter_map(|(nth, one)| {
            let mime = one["mime_type"].as_str()?;
            mime.starts_with("image/").then(|| Image {
                id: format!("{}#{nth}", entry["step_index"]),
                mime: mime.into(),
                name: String::new(),
            })
        })
        .collect()
}

/// `created the following subagent` 后面的几段 JSON 里的会话号、记录在哪。
fn spawned(text: &str) -> Vec<(String, String)> {
    let ids = re!(r#""conversationId":\s*"([^"]+)""#).captures_iter(text);
    let mut logs = re!(r#""logAbsoluteUri":\s*"([^"]+)""#).captures_iter(text);
    ids.map(|id| {
        let log = logs.next().map_or_else(String::new, |log| log[1].into());
        (id[1].into(), log)
    })
    .collect()
}

/// 子代理做的几步，从它自己的记录里取。
fn steps(id: &str, log: &str, turn: u32) -> Option<Sub> {
    let file = log.starts_with("file:").then(|| sessions::local(log))?;
    let entries = peek(&file, SUB_PEEK, false);
    let mut calls = Vec::new();
    for entry in &entries {
        let at = entry["created_at"].as_str().map_or(0, time);
        let whole = entry.get("response_id").is_some();
        let made = each(entry.get("tool_calls")).filter(|call| call["name"] != "send_message");
        for (nth, call) in made.enumerate() {
            // 只留画一行要的
            let mut body = tool_body(
                call["name"].as_str().unwrap_or_default(),
                args_of(call, whole),
            );
            match &mut body {
                Body::Tool { input, .. } => input.clear(),
                Body::Plan { text } => text.clear(),
                Body::Edit { files, .. } => files.iter_mut().for_each(|file| file.hunks.clear()),
                _ => {}
            }
            calls.push(Item {
                id: format!("{}.{nth}", entry["step_index"]),
                turn,
                at,
                end: Some(at),
                status: ItemStatus::Done,
                body,
            });
        }
    }
    let total = calls.len();
    (total > 0).then(|| Sub {
        id: id.to_string(),
        total: total as u32,
        steps: calls.split_off(total.saturating_sub(SUB_STEPS)),
    })
}

/// 人停掉了、拒绝了它的子代理停在那里：记录（`log`）的最后一步写着，是什么时候停的。主对话的记录要到下一句话才写。
fn dropped(log: &str) -> Option<u64> {
    let file = log.starts_with("file:").then(|| sessions::local(log))?;
    let last = peek(&file, SUB_PEEK, true).pop()?;
    let Outcome { text, ended, .. } = result_of(&last);
    let status = status_of(&last, &text);
    matches!(status, ItemStatus::Declined | ItemStatus::Stopped).then_some(ended)
}

/// 子代理生成的图（模型派专门的一个去画，图记在它自己的记录里）：编号前面写着是哪个子代理的。
fn drawn(agent: &Agent) -> Vec<Image> {
    if !agent.log.starts_with("file:") || !sessions::proper(&agent.id) {
        return Vec::new();
    }
    let entries = peek(&sessions::local(&agent.log), SUB_PEEK, false);
    let asked: Vec<i64> = (entries.iter())
        .filter_map(|entry| Some((entry["step_index"].as_i64()?, entry.get("tool_calls"))))
        .flat_map(|(step, calls)| {
            let calls = each(calls).zip(step + 1..);
            calls.filter_map(|(call, back)| (call["name"] == DRAW).then_some(back))
        })
        .collect();
    let backs = entries.iter().filter(|entry| {
        entry["type"] == "GENERIC"
            && (entry["step_index"].as_i64()).is_some_and(|step| asked.contains(&step))
    });
    (backs.flat_map(pictures))
        .map(|image| Image {
            id: format!("{}/{}", agent.id, image.id),
            ..image
        })
        .collect()
}

/// 出错的原话 → 归哪一类、这一轮怎么停的。
pub fn blame(text: &str) -> (Fail, Stop) {
    let kinds = [
        (
            re!(r"(?i)quota|limit reached|usage limit|out of credits"),
            (Fail::Limit, Stop::Limit),
        ),
        (
            re!(r"(?i)sign in|not logged in|unauthenticated|\b401\b"),
            (Fail::Auth, Stop::Auth),
        ),
        (
            re!(r"(?i)overloaded|no capacity|\b503\b|unavailable"),
            (Fail::Overloaded, Stop::Error),
        ),
        (
            re!(r"(?i)rate.?limit|too many requests|\b429\b"),
            (Fail::RateLimited, Stop::Error),
        ),
        (
            re!(r"(?i)\b5\d\d\b|internal error|bad gateway"),
            (Fail::Server, Stop::Error),
        ),
        (
            re!(r"(?i)connection|network|dial tcp|no such host|timed? ?out|proxy"),
            (Fail::Network, Stop::Error),
        ),
        (
            re!(r"(?i)context (window|length)|too many tokens"),
            (Fail::ContextFull, Stop::Error),
        ),
    ];
    (kinds.into_iter())
        .find(|(kind, _)| kind.is_match(text))
        .map_or((Fail::Other, Stop::Error), |(_, how)| how)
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
    /// 知道哪几步是几时说完的（[`Reader::written`]）
    spoken: HashMap<i64, u64>,
}

struct Entry {
    rec: RecItem,
    changed: u64,
}

impl Items {
    fn get(&self, id: &str) -> Option<&Item> {
        let at = *self.places.get(id)?;
        Some(&self.list[at].rec.item)
    }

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
        if let Some(mut item) = self.get(id).cloned() {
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

/// 派出去的一个子代理。
struct Agent {
    /// 它的会话号
    id: String,
    /// 是哪一条派出去的
    item: String,
    /// 记录在哪
    log: String,
    /// 上次看它的记录：什么时候写的和多大、做了几步
    seen: Option<((SystemTime, u64), u32)>,
}

/// 照先后一步步读，往 [`Items`] 里放。
struct Reader {
    /// 结果在第几步 → 它是哪一条的
    calls: HashMap<i64, String>,
    /// 还没等到结果的几条
    waiting: Vec<String>,
    /// 还没回话的子代理
    agents: Vec<Agent>,
    /// 转到过后台的命令：任务号 → 是哪一条
    tasks: HashMap<String, String>,
    /// 其中还在跑的
    going: HashSet<String>,
    /// 停后台命令的调用：结果在第几步 → 停哪个（任务号，不一定写全）
    kills: HashMap<i64, String>,
    last: i64,
    /// 上一轮是说完第几步做完的
    done: i64,
    /// 这一行和上一行之间空着步号
    skipped: bool,
    turn: u32,
    began: u64,
    latest: u64,
    /// 这一轮头一句话，模型还没说过什么
    fresh: String,
    /// 这是子代理的对话：派它的那个对话的会话号
    parent: String,
    /// 刚读到的是命令转到了后台
    parked: bool,
    /// 出错了，还没接着说：是哪几条、这一轮会算怎么停的
    failing: Option<(Vec<String>, Stop)>,
}

impl Reader {
    fn new() -> Reader {
        Reader {
            calls: HashMap::new(),
            waiting: Vec::new(),
            agents: Vec::new(),
            tasks: HashMap::new(),
            going: HashSet::new(),
            kills: HashMap::new(),
            last: -1,
            done: -1,
            skipped: false,
            turn: 0,
            began: 0,
            latest: 0,
            fresh: String::new(),
            parent: String::new(),
            parked: false,
            failing: None,
        }
    }

    /// 收一步。接不上（回退过，步号没往上走）的回假，要从头再来：同一步只有后写的算数。
    fn add(&mut self, items: &mut Items, entry: &Value) -> bool {
        // 没写第几步的不是一步
        let Some(step) = entry["step_index"].as_i64() else {
            return true;
        };
        if step <= self.last {
            return false;
        }
        self.skipped = step > self.last + 1;
        self.last = step;
        let at = entry["created_at"].as_str().map_or(0, time);
        let kind = entry["type"].as_str().unwrap_or_default();
        self.parked &= kind == "USER_INPUT";
        match kind {
            "USER_INPUT" => self.asked(items, entry, step, at),
            "PLANNER_RESPONSE" => self.answered(items, entry, step, at),
            "GENERIC" => self.returned(items, entry, step),
            "SYSTEM_MESSAGE" => self.told(items, entry, step, at),
            "CHECKPOINT" => {
                self.latest = self.latest.max(at);
                let note = notice("对话已压缩".into(), "Conversation compacted".into());
                self.put(items, step.to_string(), at, note);
                // 自己敲的 /compact：压缩完就停下。干活时自动压缩的接着干
                if re!(r"^/compact\b").is_match(&self.fresh) {
                    self.close(items, at, Stop::Done);
                }
            }
            "ERROR_MESSAGE" => self.failed(items, entry, step, at),
            _ => {}
        }
        true
    }

    /// 转到后台、还没跑完的命令，先起的在前。
    fn jobs(&self, items: &Items) -> Vec<RecBackground> {
        let listed = |task: &String| {
            let at = items.get(self.tasks.get(task)?)?.at;
            Some(RecBackground {
                id: task.clone(),
                at,
            })
        };
        let mut jobs: Vec<_> = self.going.iter().filter_map(listed).collect();
        jobs.sort_by(|a, b| (a.at, &a.id).cmp(&(b.at, &b.id)));
        jobs
    }

    /// 还在跑的子代理。它的记录变了的重新数一遍做了几步，停在那里的收掉。
    fn going(&mut self, items: &mut Items) -> Vec<RecSub> {
        let turn = self.turn;
        let mut over = Vec::new();
        let mut listed = |agent: &mut Agent| {
            let item = items.get(&agent.item)?;
            let Body::Tool { target, input, .. } = &item.body else {
                return None;
            };
            let log = agent.log.starts_with("file:");
            let meta = (log.then(|| sessions::local(&agent.log))).map(std::fs::metadata);
            // 时间只精确到几毫秒，挨着写的两次要看大小
            let meta = meta.and_then(|meta| meta.ok());
            let wrote = meta.and_then(|meta| Some((meta.modified().ok()?, meta.len())));
            if let Some(wrote) = wrote
                && agent.seen.is_none_or(|(seen, _)| seen != wrote)
            {
                let made = steps(&agent.id, &agent.log, turn).map_or(0, |sub| sub.total);
                agent.seen = Some((wrote, made));
                over.extend(dropped(&agent.log).map(|at| (agent.id.clone(), at)));
            }
            let since = |at: SystemTime| at.duration_since(SystemTime::UNIX_EPOCH).ok();
            let last = wrote.and_then(|(at, _)| since(at));
            let last = last.map_or(0, |at| at.as_millis() as u64);
            let asked = input.lines().next().unwrap_or_default().trim();
            Some(RecSub {
                talk: SubTalk {
                    id: agent.id.clone(),
                    name: target.clone(),
                    title: asked.chars().take(TITLE_MAX).collect(),
                    at: item.at,
                    steps: agent.seen.map_or(0, |(_, steps)| steps),
                },
                last: last.max(item.at),
            })
        };
        let mut subs: Vec<_> = self.agents.iter_mut().filter_map(&mut listed).collect();
        for (id, at) in over {
            self.dismissed(items, &id, at);
            subs.retain(|sub| sub.talk.id != id);
        }
        subs
    }

    /// 子代理 `id` 停掉了。
    fn dismissed(&mut self, items: &mut Items, id: &str, at: u64) {
        let Some(found) = self.agents.iter().position(|agent| agent.id == id) else {
            return;
        };
        let agent = self.agents.remove(found);
        // 一次派了几个的，都停了才算
        if self.agents.iter().all(|one| one.item != agent.item) {
            items.change(&agent.item, |item| {
                (item.status, item.end) = (ItemStatus::Stopped, Some(at));
            });
        }
    }

    fn put(&self, items: &mut Items, id: String, at: u64, body: Body) {
        items.put(Item {
            id,
            turn: self.turn,
            at,
            end: Some(at),
            status: ItemStatus::Done,
            body,
        });
    }

    /// 后台的命令停掉了。已经跑完的不算。
    fn halted(&mut self, items: &mut Items, task: &str, at: u64) {
        if self.going.remove(task)
            && let Some(id) = self.tasks.get(task)
        {
            items.change(id, |item| {
                (item.status, item.end) = (ItemStatus::Stopped, Some(at));
            });
        }
    }

    /// `name` 说的是哪一条后台命令：可能没写前面的会话号。
    fn task(&self, name: &str) -> Option<String> {
        let same = |task: &&String| {
            (task.strip_suffix(name)).is_some_and(|rest| rest.is_empty() || rest.ends_with('/'))
        };
        let found = self.tasks.keys().find(same).filter(|_| !name.is_empty());
        found.cloned()
    }

    fn start(&mut self, items: &mut Items, at: u64) {
        self.turn += 1;
        (self.began, self.latest) = (at, at);
        items.open = true;
        items.info.turn = self.turn;
    }

    fn close(&mut self, items: &mut Items, at: u64, stop: Stop) {
        if !items.open {
            return;
        }
        let end = at.max(self.latest);
        let status = match stop {
            Stop::Done => ItemStatus::Done,
            _ => ItemStatus::Stopped,
        };
        let halt = |item: &mut Item| (item.end, item.status) = (Some(end), status);
        // 停下的这一轮里没等到结果的调用
        for id in self.waiting.drain(..) {
            items.change(&id, halt);
        }
        // 派出去的子代理还在跑（画面上看得到）：回话来了再写进去
        for agent in &self.agents {
            if items.get(&agent.item).is_some_and(Item::running) {
                items.change(&agent.item, halt);
            }
        }
        items.put_rec(RecItem::turn(self.turn, end, end - self.began, stop));
        items.open = false;
        self.failing = None;
    }

    /// 读到了末尾，文件是 `at` 时写的：上一轮最后的回答就是那时说完的，用时照它算。看不到这个时刻的（再往后又写了
    /// 别的才读）少算这一次说的，只问答了一句的是 0。
    fn written(&self, items: &mut Items, at: u64) {
        // 记录里的时刻只到秒
        let at = at / 1000 * 1000;
        let spoke = self.done >= 0 && self.done == self.last;
        let known = items
            .spoken
            .get(&self.done)
            .is_some_and(|end| *end >= self.latest);
        if spoke && !known && (self.latest..self.latest + SPEAK_MAX).contains(&at) {
            items.spoken.insert(self.done, at);
            items.put_rec(RecItem::turn(self.turn, at, at - self.began, Stop::Done));
        }
    }

    /// `USER_INPUT`
    fn asked(&mut self, items: &mut Items, entry: &Value, step: i64, at: u64) {
        let text = said(entry);
        let images = pictures(entry);
        if text.is_empty() && images.is_empty() {
            return;
        }
        // 上一轮没写完就说了下一句：空着一个步号的是出错了，没空的是模型正说着时被打断的
        let failed = self.failing.take().map(|(_, stop)| stop);
        if items.open && self.skipped && failed.is_none() {
            let lost = Body::Error {
                text: "本轮出错，记录中没有原因".into(),
                text_en: "This turn failed. The record does not say why".into(),
                fail: Fail::Other,
                retries: 0,
                limit: String::new(),
                resets: None,
            };
            self.put(items, format!("e{}", self.turn), self.latest, lost);
        }
        let stop = match self.skipped {
            _ if failed.is_some() => failed.unwrap_or(Stop::Error),
            true => Stop::Error,
            // 排着的话马上交了出去：在跑的命令转到后台接着跑，不是停了
            false if self.parked => Stop::Done,
            false => Stop::Interrupted,
        };
        self.close(items, self.latest, stop);
        if let Some(model) = switched(entry) {
            let note = notice(
                format!("模型已切换为 {model}"),
                format!("Switched the model to {model}"),
            );
            self.put(items, format!("{step}.m"), at, note);
        }
        self.start(items, at);
        self.fresh = text.clone();
        self.put(items, step.to_string(), at, Body::User { text, images });
    }

    /// `PLANNER_RESPONSE`
    fn answered(&mut self, items: &mut Items, entry: &Value, step: i64, at: u64) {
        // 一轮结束以后模型又接着说：被子代理、后台命令叫醒的
        if !items.open {
            self.start(items, at);
        }
        let broken = entry["status"] == "ERROR";
        // 出过错、自己重试成了：那几条不写了
        if let Some((errors, _)) = self.failing.take_if(|_| !broken) {
            for id in errors {
                items.change(&id, |item| item.body = Body::notice("", false));
            }
        }
        let (model, effort) = split(entry["model"].as_str().unwrap_or_default());
        if !model.is_empty() {
            items.info.model = Some(model.into());
            items.info.effort = Some(effort.into());
        }
        let count = |name: &str| entry[name].as_u64().unwrap_or(0);
        let used = count("input_tokens") + count("cache_read_tokens");
        if used > 0 {
            items.info.context = Some(ContextUse { used, max: 0 });
        }
        self.fresh.clear();
        self.latest = self.latest.max(at);
        let text = |name: &str| {
            let text = entry[name].as_str().filter(|text| !text.trim().is_empty());
            text.map(str::to_string)
        };
        if let Some(text) = text("thinking") {
            // 写的是英文的摘要，和对话不是一种语言
            let body = Body::Reasoning { text, folded: true };
            self.put(items, format!("{step}.r"), at, body);
        }
        if let Some(text) = text("content") {
            self.put(items, step.to_string(), at, Body::Assistant { text });
        }
        let whole = entry.get("response_id").is_some();
        let mut made = 0;
        for call in each(entry.get("tool_calls")) {
            let id = format!("{step}.{made}");
            made += 1;
            let name = call["name"].as_str().unwrap_or_default();
            if let Some(text) = self.replied(name, &args_of(call, whole)) {
                self.put(items, id, at, Body::Assistant { text });
                continue;
            }
            let args = args_of(call, whole);
            let task = (name == MANAGE).then(|| arg(&args, ["TaskId"]));
            let stops = args.get("Action").and_then(Value::as_str) == Some("kill");
            let mut body = tool_body(name, args);
            if let (Some(task), Body::Tool { target, .. }) = (&task, &mut body) {
                *target = self.command(items, task);
            }
            if let Some(task) = task.filter(|_| stops) {
                self.kills.insert(step + made, task);
            }
            items.put(Item {
                id: id.clone(),
                turn: self.turn,
                at,
                end: None,
                status: ItemStatus::Running,
                body,
            });
            self.calls.insert(step + made, id.clone());
            self.waiting.push(id);
        }
        match entry["status"].as_str() {
            Some("CANCELED" | "INTERRUPTED") => self.close(items, at, Stop::Interrupted),
            _ if broken => self.failed(items, entry, step, at),
            _ if made == 0 => {
                self.done = step;
                let spoken = items.spoken.get(&step).copied().unwrap_or(0);
                self.close(items, spoken.max(at), Stop::Done);
            }
            _ => {}
        }
    }

    /// 一条后台命令是做什么的：它的说明，没写的是命令头一行。
    fn command(&self, items: &Items, task: &str) -> String {
        let item = self
            .task(task)
            .and_then(|task| items.get(self.tasks.get(&task)?));
        let Some(Body::Command {
            command, detail, ..
        }) = item.map(|item| &item.body)
        else {
            return String::new();
        };
        let first = |text: &str| text.trim().lines().next().map(str::to_string);
        (first(detail).or_else(|| first(command))).unwrap_or_default()
    }

    /// 子代理用 `send_message` 回派它的那个对话的话，就是它的回答。
    fn replied(&self, name: &str, args: &Map<String, Value>) -> Option<String> {
        let back = !self.parent.is_empty()
            && name == "send_message"
            && args.get("Recipient").and_then(Value::as_str) == Some(&self.parent);
        let text = args.get("Message").filter(|_| back)?.as_str()?;
        Some(text.to_string())
    }

    /// `GENERIC`
    fn returned(&mut self, items: &mut Items, entry: &Value, step: i64) {
        let Some(mut item) = (self.calls.get(&step)).and_then(|id| items.get(id).cloned()) else {
            return;
        };
        self.waiting.retain(|id| *id != item.id);
        let Outcome { text, began, ended } = result_of(entry);
        self.latest = self.latest.max(ended);
        (item.at, item.end) = (began, Some(ended));
        item.status = status_of(entry, &text);
        if item.status == ItemStatus::Done
            && let Some(task) = self.kills.remove(&step).and_then(|name| self.task(&name))
        {
            self.halted(items, &task, ended);
        }
        // 没做成的、停下的，写着的不是它的输出
        let cut = matches!(item.status, ItemStatus::Declined | ItemStatus::Stopped);
        let failed = item.status == ItemStatus::Failed;
        match &mut item.body {
            Body::Command {
                output,
                exit,
                background,
                ..
            } => {
                let done = ran(&text);
                let code = entry["exit_code"]
                    .as_i64()
                    .and_then(|code| code.try_into().ok());
                match (done.task, done.exit.or(code)) {
                    (Some(task), _) => {
                        self.going.insert(task.clone());
                        self.tasks.insert(task, item.id.clone());
                        *background = true;
                        self.parked = true;
                    }
                    (None, Some(code)) => {
                        *exit = Some(code);
                        if code != 0 && !cut {
                            item.status = ItemStatus::Failed;
                        }
                    }
                    (None, None) => {}
                }
                if !cut || exit.is_some() {
                    *output = done.output;
                }
            }
            Body::Edit { files, output } => {
                // `Made 1 replacement in … starting at line 3 (+1/-1 lines).`
                let line = re!(r"starting at line (\d+)").captures(&text);
                let line = line.and_then(|line| line[1].parse().ok()).unwrap_or(0);
                if let [file] = &mut files[..] {
                    if let ([hunk], 1..) = (&mut file.hunks[..], line) {
                        (hunk.old_start, hunk.new_start) = (line, line);
                    }
                    let there = ["Overwrote", "Updated", "Appended"];
                    if file.op == EditOp::Add && there.iter().any(|how| text.starts_with(how)) {
                        file.op = EditOp::Update;
                    }
                }
                if failed {
                    *output = text;
                }
            }
            Body::Tool {
                class,
                output,
                images,
                ..
            } => {
                *images = pictures(entry);
                let born = match *class == ToolClass::Agent && !failed {
                    true => spawned(&text),
                    false => Vec::new(),
                };
                if !born.is_empty() {
                    // 派出去了：它答的话随后才来
                    (item.status, item.end) = (ItemStatus::Running, None);
                } else if !cut {
                    *output = match class {
                        ToolClass::Read | ToolClass::List | ToolClass::Search => {
                            head(&text, LISTING_MAX)
                        }
                        _ => tail(&text, OUTPUT_MAX),
                    };
                }
                for (id, log) in born {
                    self.agents.retain(|agent| agent.id != id);
                    let item = item.id.clone();
                    self.agents.push(Agent {
                        id,
                        item,
                        log,
                        seen: None,
                    });
                }
            }
            _ => {}
        }
        items.put(item);
        if cut {
            self.close(items, ended, Stop::Interrupted);
        }
    }

    /// `SYSTEM_MESSAGE`
    fn told(&mut self, items: &mut Items, entry: &Value, step: i64, at: u64) {
        let text = entry["content"].as_str().unwrap_or_default();
        let found = re!(
            r"\[Message\] timestamp=(\S+) sender=(\S+) priority=\S+ content=((?s:.*?))\s*</SYSTEM_MESSAGE>"
        )
        .captures(text);
        if items.open {
            self.latest = self.latest.max(at);
        }
        let from = (found.as_ref()).and_then(|found| {
            let agent = self.agents.iter().position(|agent| agent.id == found[2])?;
            Some((self.agents.remove(agent), found[3].to_string()))
        });
        if let Some((agent, reply)) = from {
            let more = self.agents.iter().any(|one| one.item == agent.item);
            let made = steps(&agent.id, &agent.log, self.turn);
            let shots = drawn(&agent);
            items.change(&agent.item, |item| {
                if let Body::Tool {
                    output,
                    sub,
                    images,
                    ..
                } = &mut item.body
                {
                    images.extend(shots);
                    let parts = [&**output, &*reply]
                        .into_iter()
                        .filter(|text| !text.is_empty());
                    *output = tail(&parts.collect::<Vec<_>>().join("\n\n"), OUTPUT_MAX);
                    if made.is_some() {
                        *sub = made;
                    }
                }
                if !more {
                    (item.status, item.end) = (ItemStatus::Done, Some(at));
                }
            });
            return;
        }
        let said = match &found {
            Some(found) => found[3].to_string(),
            None => re!("</?SYSTEM_MESSAGE>").replace_all(text, "").into(),
        };
        let said = said.replace("\r\n", "\n");
        let said = said.trim();
        // 开头就是别的对话发来的：这是它派出来的子代理，它发来的都是派的活
        if let Some(found) = &found
            && (step == 0 || found[2] == self.parent)
        {
            self.parent = found[2].to_string();
            if !items.open {
                self.start(items, at);
            }
            let images = Vec::new();
            let text = said.to_string();
            return self.put(items, step.to_string(), at, Body::User { text, images });
        }
        // 程序告诉模型的：恢复对话时，原来在跑的都停了（子代理有的会自己接着跑）；闲了很久还有在跑的，也说一声
        if said.starts_with("[Notice]") {
            let stopped =
                re!(r"^\[Notice\] All your (subagents and )?background tasks have been stopped\b");
            let Some(found) = stopped.captures(said) else {
                return;
            };
            for task in self.going.clone() {
                self.halted(items, &task, at);
            }
            let agents = self.agents.iter().filter(|_| found.get(1).is_some());
            let agents: Vec<String> = agents.map(|agent| agent.id.clone()).collect();
            for id in agents {
                self.dismissed(items, &id, at);
            }
            return;
        }
        // 人停掉的子代理，说下一句时才写
        if let Some(found) =
            re!(r#"^Subagent "([^"]+)" has been explicitly cancell?ed\b"#).captures(said)
        {
            return self.dismissed(items, &found[1], at);
        }
        // 没写是谁发来的：插件的钩子、程序自己说给模型听的
        if found.is_none() {
            return;
        }
        if !items.open {
            self.start(items, at);
        }
        // 后台的命令跑完了、停掉了：结果写回那一条
        let done = re!(r#"^Task id "([^"]+)" ([^\n]*)\n?((?s:.*))$"#).captures(said);
        let back = done.and_then(|done| {
            let id = self.tasks.get(&done[1])?.clone();
            self.going.remove(&done[1]);
            Some((id, done[2].starts_with("finished"), ran(&done[3])))
        });
        let Some((id, finished, done)) = back else {
            let note = Body::notice(head(said, TOLD_MAX), false);
            return self.put(items, step.to_string(), at, note);
        };
        let sent = found.map_or(0, |found| time(&found[1]));
        items.change(&id, |item| {
            item.end = Some(if sent > 0 { sent } else { at });
            item.status = match done.exit {
                _ if !finished => ItemStatus::Stopped,
                Some(0) => ItemStatus::Done,
                _ => ItemStatus::Failed,
            };
            if let Body::Command { exit, output, .. } = &mut item.body {
                *exit = done.exit.or(*exit);
                *output = done.output;
            }
        });
    }

    /// 出错了。多半自己重试，这一轮先不算完；不再重试的，画面停下（[`crate::halt`]）、说了下一句才算。
    fn failed(&mut self, items: &mut Items, entry: &Value, step: i64, at: u64) {
        let text = match &entry["error"] {
            Value::Null | Value::Bool(false) => result_of(entry).text,
            Value::String(text) if text.is_empty() => result_of(entry).text,
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        let text = text.trim();
        let (fail, stop) = blame(text);
        if !items.open {
            self.start(items, at);
        }
        self.latest = self.latest.max(at);
        let id = format!("{step}.e");
        self.put(items, id.clone(), at, Body::failure(text, fail));
        // 接连几次的只留最后一次
        let mut errors = self
            .failing
            .take()
            .map_or_else(Vec::new, |(errors, _)| errors);
        for id in &errors {
            items.change(id, |item| item.body = Body::notice("", false));
        }
        errors.push(id);
        self.failing = Some((errors, stop));
    }
}

/// Kuai 自己写的一句提示，两种语言。
fn notice(text: String, text_en: String) -> Body {
    Body::Notice {
        text,
        text_en,
        warn: false,
    }
}

/// 子代理 `id` 自己的记录，`file` 是派它的那个对话的：都在 `brain/<会话号>/.system_generated/logs/` 里。
pub fn sub_record(file: &Path, id: &str) -> Option<PathBuf> {
    sessions::logged(file.ancestors().nth(4)?, id)
}

/// 对话里的一张图：编号是第几步的第几张，子代理生成的前面写着是哪个子代理；图在哪写在记录里。
pub fn image(file: Option<&Path>, id: &str) -> Reply<ImageData> {
    let missing = || RpcError::new(RpcError::MISSING, "未找到图片").en("Image not found");
    let found = id.split_once('#').and_then(|(step, nth)| {
        let (file, step) = match step.split_once('/') {
            Some((agent, step)) => (sub_record(file?, agent)?, step),
            None => (file?.to_path_buf(), step),
        };
        let media = book::media(&file, step.parse().ok()?)?;
        let one = media.into_iter().nth(nth.parse().ok()?)?;
        let mime = one["mime_type"]
            .as_str()
            .filter(|mime| mime.starts_with("image/"))?;
        Some((mime.to_string(), sessions::local(one["uri"].as_str()?)))
    });
    let (mime, from) = found.ok_or_else(missing)?;
    let meta = std::fs::metadata(&from).map_err(|_| missing())?;
    if meta.len() > IMAGE_MAX {
        return Err(RpcError::new(RpcError::TOO_BIG, "图片过大").en("The image is too large"));
    }
    let bytes = std::fs::read(&from).map_err(|_| missing())?;
    Ok(ImageData {
        mime,
        data: fr_core::b64::encode(&bytes),
    })
}

/// 一份记录的头一句话。子代理的记录开头不是人说的话，是 None。
pub fn first(file: &Path) -> Option<String> {
    let entry = book::opening(file)?;
    if entry["type"] != "USER_INPUT" {
        return None;
    }
    let said = said(&entry);
    let line: String = said
        .split('\n')
        .next()
        .unwrap_or_default()
        .chars()
        .take(80)
        .collect();
    Some(if line.is_empty() {
        "图片".into()
    } else {
        line
    })
}

#[cfg(test)]
mod tests;
