//! 读对话：问服务要这个会话的消息（`GET /api/session/{号}/message`），出对话的条目。
//!
//! 消息一条条带类型（2.5.1 上核对过）：`user`；`assistant`（`content` 里是 `text`、`reasoning`、`tool`，
//! 工具带状态和结果）；`idle`（一轮结束，`outcome` 是 `succeeded`、`failed`、`interrupted`）；`compaction`；
//! 换模型、换 agent 这些不出条目。默认新的在前，带往前、往后翻的游标。
//!
//! - 最近的一段每次重新要一遍（干活时内容一直在变），条目变了才加版本号，kuaid 只收变了的。
//! - 一页的开头不在一轮中间：不是用户的话就接着往前要，到一轮的开头为止。
//! - 第几轮：接口不给，从后往前读也数不出来。用这一轮第一句话的时刻当轮号（十分之一秒，只增不重）。

use std::collections::HashMap;
use std::hash::{Hash as _, Hasher as _};
use std::sync::Mutex;

use fr_core::agent::{Body, EditOp, Fail, FileEdit, Item, ItemStatus, Todo, TodoState, ToolClass};
use fr_plugin::proto::{
    ContextUse, ReadMode, RecInfo, RecItem, Records, RecordsAsk, RecordsState, Stop, TurnStop,
};
use serde_json::Value;

use crate::http::Http;
use crate::service::CALL_WAIT;

/// 跟着读时每次重新要最近这么多条消息
const TAIL_MESSAGES: usize = 40;
/// 服务一次最多给这么多条消息
const PAGE_MAX: usize = 200;
/// 导出整个对话时最多要这么多页
const EXPORT_PAGES: usize = 25;
/// 为了凑到一轮的开头，最多再往前要这么多次
const EXTEND: usize = 6;
/// 命令、工具的输出最多留这么多（尾部）
const OUTPUT_MAX: usize = 64 * 1024;

/// 各会话的条目上次是什么样、第几版。
#[derive(Default)]
pub struct Books {
    /// 这个进程什么时候起来的：换了进程版本号重新数，`gen` 跟着换
    boot: u64,
    seen: Mutex<HashMap<String, HashMap<String, (u64, u64)>>>,
}

impl Books {
    pub fn new(boot: u64) -> Books {
        Books {
            boot,
            seen: Mutex::default(),
        }
    }

    /// 这一份记录的代：会话号加进程起来的时刻。
    fn generation(&self, session: &str) -> String {
        format!("{session}@{}", self.boot)
    }

    pub fn forget(&self, session: &str) {
        (self.seen.lock().unwrap_or_else(|e| e.into_inner())).remove(session);
    }

    /// 给条目定版本号：和上次一样的不变，变了的加一。
    fn stamp(&self, session: &str, items: &mut [RecItem]) {
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        let seen = seen.entry(session.to_string()).or_default();
        for rec in items {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            serde_json::to_string(&rec.item)
                .unwrap_or_default()
                .hash(&mut hasher);
            let hash = hasher.finish();
            let entry = seen.entry(rec.item.id.clone()).or_insert((hash, 0));
            if entry.1 == 0 || entry.0 != hash {
                *entry = (hash, entry.1 + 1);
            }
            rec.rev = entry.1;
        }
    }
}

type Failed = (u16, String);

/// `records.read`。
pub fn read(
    http: &Http,
    books: &Books,
    session: &str,
    ask: &RecordsAsk,
    window: impl Fn(&str) -> u64,
) -> Records {
    let generation = books.generation(session);
    let gone = |state| Records {
        state,
        r#gen: generation.clone(),
        ..Records::default()
    };
    let info = match http.call("GET", &format!("/api/session/{session}"), None, CALL_WAIT) {
        Ok(info) => info["data"].clone(),
        Err((404, _)) => return gone(RecordsState::Gone),
        Err(_) => return gone(RecordsState::Busy),
    };
    // 游标是上一代的（插件重启过）：从头来
    let stale = ask.mode != ReadMode::Open && ask.r#gen.as_deref() != Some(generation.as_str());
    if stale {
        return gone(RecordsState::Cursor);
    }
    let older = ask.mode == ReadMode::Before;
    let limit = match (ask.mode, ask.limit) {
        (ReadMode::Tail, _) => TAIL_MESSAGES,
        (_, 0) => TAIL_MESSAGES,
        (_, limit) => limit.min(PAGE_MAX),
    };
    let cursor = match older {
        true => ask.head.clone().filter(|head| !head.is_empty()),
        false => None,
    };
    if older && cursor.is_none() {
        return gone(RecordsState::Cursor);
    }
    let (messages, head, full) = match page(http, session, cursor.as_deref(), limit) {
        Ok(found) => found,
        Err(_) => return gone(RecordsState::Busy),
    };
    let busy = info["time"]["busy"].as_u64() > info["time"]["idle"].as_u64();
    let mut maker = Maker::default();
    for message in &messages {
        maker.message(message);
    }
    let open_turn = !older && (busy || maker.open);
    let mut items = maker.items;
    if !older {
        if ask.mode == ReadMode::Open {
            books.forget(session);
        }
        books.stamp(session, &mut items);
    }
    Records {
        state: RecordsState::Ok,
        r#gen: generation,
        tail: (messages.last())
            .and_then(|message| message["id"].as_str())
            .unwrap_or_default()
            .to_string(),
        head: head.unwrap_or_default(),
        more_before: full,
        open_turn,
        through: maker.through,
        info: (!older).then(|| {
            let mut info = info_of(&info, maker.turn);
            // 上下文的上限照模型查
            if let (Some(context), Some(model)) = (info.context.as_mut(), info.model.as_deref()) {
                context.max = window(model);
            }
            info
        }),
        items,
        ..Records::default()
    }
}

/// 一页消息，旧的在前：游标 `cursor` 之前的（没给就是最近的）最多 `limit` 条，再往前凑到一轮的开头。
/// 返回消息、再往前翻的游标、这一页满没满（满了才可能还有更早的）。
fn page(
    http: &Http,
    session: &str,
    cursor: Option<&str>,
    limit: usize,
) -> Result<(Vec<Value>, Option<String>, bool), Failed> {
    let fetch =
        |cursor: Option<&str>, limit: usize| -> Result<(Vec<Value>, Option<String>), Failed> {
            let mut path = format!("/api/session/{session}/message?limit={limit}");
            if let Some(cursor) = cursor {
                path.push_str(&format!("&cursor={cursor}"));
            }
            let found = http.call("GET", &path, None, CALL_WAIT)?;
            let list = found["data"].as_array().cloned().unwrap_or_default();
            Ok((list, found["cursor"]["next"].as_str().map(str::to_string)))
        };
    // 新的在前
    let (mut newest_first, mut next) = fetch(cursor, limit)?;
    let mut full = newest_first.len() >= limit;
    for _ in 0..EXTEND {
        let starts_turn = newest_first
            .last()
            .is_none_or(|oldest| oldest["type"] == "user");
        let Some(more) = next.clone().filter(|_| full && !starts_turn) else {
            break;
        };
        let (mut older, after) = fetch(Some(&more), TAIL_MESSAGES)?;
        full = older.len() >= TAIL_MESSAGES;
        next = after;
        newest_first.append(&mut older);
    }
    newest_first.reverse();
    Ok((newest_first, next.filter(|_| full), full))
}

/// 整个对话导出成一个文件（接续时交给接手的那家读）：会话的信息和一条条消息，旧的在前，原样。
pub fn export(http: &Http, session: &str, to: &std::path::Path) -> Result<(), String> {
    let failed = |(_, text): Failed| text;
    let info =
        (http.call("GET", &format!("/api/session/{session}"), None, CALL_WAIT)).map_err(failed)?;
    let mut messages: Vec<Value> = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..EXPORT_PAGES {
        let mut path = format!("/api/session/{session}/message?limit={PAGE_MAX}");
        if let Some(cursor) = &cursor {
            path.push_str(&format!("&cursor={cursor}"));
        }
        let found = http.call("GET", &path, None, CALL_WAIT).map_err(failed)?;
        let list = found["data"].as_array().cloned().unwrap_or_default();
        let full = list.len() >= PAGE_MAX;
        messages.extend(list);
        cursor = found["cursor"]["next"].as_str().map(str::to_string);
        if !full || cursor.is_none() {
            break;
        }
    }
    messages.reverse();
    let whole = serde_json::json!({ "session": info["data"], "messages": messages });
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir).map_err(|err| err.to_string())?;
    }
    let text = serde_json::to_string_pretty(&whole).map_err(|err| err.to_string())?;
    std::fs::write(to, text).map_err(|err| err.to_string())
}

fn info_of(info: &Value, turn: u32) -> RecInfo {
    let text = |value: &Value| value.as_str().filter(|s| !s.is_empty()).map(str::to_string);
    let model = &info["model"];
    let used = ["input", "output", "reasoning"]
        .iter()
        .filter_map(|key| info["tokens"][key].as_u64())
        .sum::<u64>()
        + info["tokens"]["cache"]["read"].as_u64().unwrap_or(0);
    RecInfo {
        turn,
        model: match (model["providerID"].as_str(), model["id"].as_str()) {
            (Some(provider), Some(id)) => Some(format!("{provider}/{id}")),
            _ => None,
        },
        effort: text(&model["variant"]),
        mode: info["agent"]
            .as_str()
            .map(|agent| mode_of(agent).to_string()),
        title: text(&info["title"]),
        cwd: text(&info["location"]["directory"]),
        context: (used > 0).then_some(ContextUse { used, max: 0 }),
        ..RecInfo::default()
    }
}

/// OpenCode 的主代理 → 统一的权限模式。
pub fn mode_of(agent: &str) -> &'static str {
    match agent {
        "plan" => "plan",
        _ => "edits",
    }
}

/// 统一的权限模式 → OpenCode 的主代理。
pub fn agent_of(mode: &str) -> &'static str {
    match mode {
        "plan" => "plan",
        _ => "build",
    }
}

/// 一条条消息变成条目。
#[derive(Default)]
struct Maker {
    items: Vec<RecItem>,
    turn: u32,
    started: u64,
    /// 这一轮还没读到结束
    open: bool,
    through: u32,
}

impl Maker {
    fn push(&mut self, id: String, at: u64, end: Option<u64>, status: ItemStatus, body: Body) {
        self.items.push(RecItem {
            rev: 1,
            call: None,
            item: Item {
                id,
                turn: self.turn,
                at,
                end,
                status,
                body,
            },
            stop: None,
        });
    }

    fn begin(&mut self, at: u64) {
        // 轮号：这一轮第一句话的时刻（十分之一秒）
        self.turn = (((at / 100) & 0x7fff_ffff) as u32).max(self.turn + 1);
        self.started = at;
        self.open = true;
    }

    fn message(&mut self, message: &Value) {
        let id = message["id"].as_str().unwrap_or_default().to_string();
        let at = message["time"]["created"].as_u64().unwrap_or(0);
        let text = |key: &str| message[key].as_str().unwrap_or_default().to_string();
        match message["type"].as_str().unwrap_or_default() {
            "user" => {
                self.begin(at);
                let body = Body::User {
                    text: text("text"),
                    images: Vec::new(),
                };
                self.push(id, at, Some(at), ItemStatus::Done, body);
            }
            "assistant" => {
                if !self.open {
                    self.begin(at);
                }
                for (nth, part) in (message["content"].as_array().into_iter().flatten()).enumerate()
                {
                    self.part(&id, nth, part, at);
                }
                // 被打断的不算出错（这一轮的结束那一条会写「已停止」）
                let failed = (message.get("error"))
                    .filter(|error| !error.is_null() && error["type"] != "aborted");
                if let Some(error) = failed {
                    let text = error_text(error);
                    let end = message["time"]["completed"].as_u64().unwrap_or(at);
                    let body = Body::failure(text, Fail::Other);
                    self.push(format!("{id}:e"), end, Some(end), ItemStatus::Done, body);
                }
            }
            "idle" => {
                if !self.open {
                    return;
                }
                let stop = match message["outcome"].as_str() {
                    Some("interrupted") => Stop::Interrupted,
                    Some("failed") => Stop::Error,
                    _ => Stop::Done,
                };
                let failed = match stop {
                    Stop::Error => error_text(&message["error"]),
                    _ => String::new(),
                };
                let mut rec = RecItem::turn(
                    self.turn,
                    at,
                    at.saturating_sub(self.started),
                    TurnStop {
                        stop,
                        resets: None,
                        text: failed,
                        turn_id: None,
                    },
                );
                rec.item.id = id;
                self.items.push(rec);
                self.open = false;
                self.through = self.turn;
            }
            "compaction" => {
                let note = match message["status"].as_str() {
                    Some("completed") => "对话已压缩",
                    Some("failed") => "压缩对话失败",
                    _ => return,
                };
                let body = Body::Notice {
                    text: note.to_string(),
                    warn: message["status"] == "failed",
                };
                self.push(id, at, Some(at), ItemStatus::Done, body);
            }
            _ => {}
        }
    }

    fn part(&mut self, message: &str, nth: usize, part: &Value, at: u64) {
        let text = part["text"].as_str().unwrap_or_default();
        let created = part["time"]["created"].as_u64().unwrap_or(at);
        let done = part["time"]["completed"].as_u64();
        let id = format!("{message}:{nth}");
        match part["type"].as_str().unwrap_or_default() {
            "text" if !text.trim().is_empty() => {
                let body = Body::Assistant {
                    text: text.to_string(),
                };
                self.push(id, created, done.or(Some(created)), ItemStatus::Done, body);
            }
            "reasoning" if !text.trim().is_empty() => {
                let body = Body::Reasoning {
                    text: text.to_string(),
                };
                self.push(id, created, done.or(Some(created)), ItemStatus::Done, body);
            }
            "tool" => {
                let state = &part["state"];
                let name = part["name"].as_str().unwrap_or_default();
                let mut body = tool_body(name, &state["input"]);
                let status = match state["status"].as_str() {
                    Some("completed") => ItemStatus::Done,
                    Some("error") => ItemStatus::Failed,
                    _ => ItemStatus::Running,
                };
                if status != ItemStatus::Running {
                    let out = match status {
                        ItemStatus::Failed if state["content"].is_null() => {
                            error_text(&state["error"])
                        }
                        _ => content_text(&state["content"]),
                    };
                    let failed = status == ItemStatus::Failed;
                    apply_result(&mut body, &out, &state["metadata"], failed);
                }
                let status = match (&body, status) {
                    (
                        Body::Command {
                            exit: Some(code), ..
                        },
                        ItemStatus::Done,
                    ) if *code != 0 => ItemStatus::Failed,
                    (_, status) => status,
                };
                let id = (part["id"].as_str().map(str::to_string)).unwrap_or(id);
                self.push(id, created, done, status, body);
            }
            _ => {}
        }
    }
}

fn error_text(error: &Value) -> String {
    (error["message"].as_str())
        .or_else(|| error["data"]["message"].as_str())
        .or_else(|| error.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| match error.is_null() {
            true => String::new(),
            false => error.to_string(),
        })
}

fn content_text(content: &Value) -> String {
    (content.as_array().into_iter().flatten())
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn tail(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut from = text.len() - max;
    while !text.is_char_boundary(from) {
        from += 1;
    }
    text[from..].to_string()
}

/// 一次工具调用 → 条目（照它的名字和参数）。
fn tool_body(name: &str, input: &Value) -> Body {
    let arg = |key: &str| input[key].as_str().unwrap_or_default().to_string();
    let path = || {
        (input["filePath"].as_str())
            .or_else(|| input["path"].as_str())
            .unwrap_or_default()
            .to_string()
    };
    let tool = |class: ToolClass, target: String, detail: String| Body::Tool {
        class,
        name: name.to_string(),
        target,
        detail,
        input: String::new(),
        output: String::new(),
        images: Vec::new(),
        sub: None,
    };
    match name {
        "bash" | "shell" => Body::Command {
            command: arg("command"),
            cwd: arg("workdir"),
            detail: arg("description"),
            output: String::new(),
            exit: None,
            background: false,
        },
        "edit" => Body::Edit {
            files: vec![FileEdit::new(
                path(),
                EditOp::Update,
                vec![fr_core::agent::replace_hunk(
                    input["oldString"].as_str().unwrap_or_default(),
                    input["newString"].as_str().unwrap_or_default(),
                )],
            )],
            output: String::new(),
        },
        "write" => Body::Edit {
            files: vec![FileEdit::new(
                path(),
                EditOp::Add,
                fr_core::agent::whole_file(input["content"].as_str().unwrap_or_default()),
            )],
            output: String::new(),
        },
        "patch" | "apply_patch" => Body::Edit {
            files: fr_core::agent::parse_apply_patch(
                input["patchText"].as_str().unwrap_or_default(),
            ),
            output: String::new(),
        },
        "multiedit" => Body::Edit {
            files: vec![FileEdit::new(path(), EditOp::Update, Vec::new())],
            output: String::new(),
        },
        "read" => {
            let lines = match (input["offset"].as_u64(), input["limit"].as_u64()) {
                (Some(offset), Some(limit)) => format!("{offset}-{}", offset + limit),
                _ => String::new(),
            };
            tool(ToolClass::Read, path(), lines)
        }
        "glob" => tool(ToolClass::List, arg("pattern"), arg("path")),
        "list" | "ls" => tool(ToolClass::List, path(), String::new()),
        "grep" => tool(ToolClass::Search, arg("pattern"), arg("path")),
        "websearch" => tool(ToolClass::Web, arg("query"), String::new()),
        "webfetch" => tool(ToolClass::Fetch, arg("url"), String::new()),
        "task" => tool(ToolClass::Agent, arg("description"), arg("subagent_type")),
        "todowrite" => Body::Todo {
            todos: (input["todos"].as_array().into_iter().flatten())
                .map(|todo| Todo {
                    text: todo["content"].as_str().unwrap_or_default().to_string(),
                    state: match todo["status"].as_str() {
                        Some("completed") => TodoState::Done,
                        Some("in_progress") => TodoState::Active,
                        _ => TodoState::Pending,
                    },
                })
                .collect(),
        },
        _ => Body::Tool {
            class: match name.contains('_') && !name.starts_with("todo") {
                true => ToolClass::Mcp,
                false => ToolClass::Other,
            },
            name: name.to_string(),
            target: (input.as_object())
                .and_then(|map| map.values().find_map(|v| v.as_str()))
                .unwrap_or_default()
                .chars()
                .take(200)
                .collect(),
            detail: String::new(),
            input: match input.as_object().is_some_and(|map| !map.is_empty()) {
                true => serde_json::to_string_pretty(input).unwrap_or_default(),
                false => String::new(),
            },
            output: String::new(),
            images: Vec::new(),
            sub: None,
        },
    }
}

/// 结果放进那一条：命令的输出、改文件的对比（`metadata.files`、`metadata.diff`）。
fn apply_result(body: &mut Body, text: &str, metadata: &Value, failed: bool) {
    match body {
        Body::Command { output, exit, .. } => {
            let out = metadata["output"].as_str().unwrap_or(text);
            *output = tail(out.trim_end(), OUTPUT_MAX);
            *exit = metadata["exit"].as_i64().map(|code| code as i32);
        }
        Body::Edit { files, output } => {
            if failed {
                *output = tail(text, OUTPUT_MAX);
                return;
            }
            // 补丁：一个文件一段 `patch`
            if let Some(list) = metadata["files"].as_array().filter(|list| !list.is_empty()) {
                *files = (list.iter())
                    .map(|file| {
                        let op = match file["status"].as_str() {
                            Some("added") => EditOp::Add,
                            Some("deleted") => EditOp::Delete,
                            Some("moved" | "renamed") => EditOp::Move,
                            _ => EditOp::Update,
                        };
                        let hunks =
                            fr_core::agent::parse_hunks(file["patch"].as_str().unwrap_or_default());
                        FileEdit::new(file["file"].as_str().unwrap_or_default(), op, hunks)
                    })
                    .collect();
                return;
            }
            if let Some(diff) = metadata["diff"].as_str().filter(|diff| !diff.is_empty()) {
                let hunks = fr_core::agent::parse_hunks(diff);
                match files.first_mut() {
                    Some(file) => {
                        let op = file.op;
                        *file = FileEdit::new(file.path.clone(), op, hunks);
                    }
                    None => files.push(FileEdit::new(
                        metadata["filepath"].as_str().unwrap_or_default(),
                        EditOp::Update,
                        hunks,
                    )),
                }
            }
            if metadata["exists"].as_bool() == Some(true)
                && let Some(file) = files.first_mut()
                && file.op == EditOp::Add
            {
                file.op = EditOp::Update;
            }
        }
        Body::Tool { class, output, .. } => {
            *output = match (class, failed) {
                (ToolClass::Read, false) => String::new(),
                _ => tail(text, OUTPUT_MAX),
            };
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::agent::TurnEnd;
    use serde_json::json;

    #[test]
    fn 消息变成条目_一轮从用户的话到_idle() {
        let messages = [
            json!({"id": "m1", "type": "user", "text": "跑一下", "time": {"created": 1_000_000}}),
            json!({"id": "m2", "type": "assistant", "agent": "build", "time": {"created": 1_000_100},
            "content": [
                {"type": "reasoning", "text": "想一想", "time": {"created": 1_000_200, "completed": 1_000_300}},
                {"type": "tool", "id": "call_1", "name": "shell",
                 "state": {"status": "completed", "input": {"command": "echo hi", "workdir": "/w"},
                           "content": [{"type": "text", "text": "hi\n"}], "metadata": {"exit": 0}},
                 "time": {"created": 1_000_400, "completed": 1_000_900}},
            ]}),
            json!({"id": "m3", "type": "assistant", "agent": "build", "time": {"created": 1_001_000},
            "content": [
                {"type": "tool", "id": "call_2", "name": "patch",
                 "state": {"status": "completed", "input": {"patchText": "*** Begin Patch\n*** Add File: a.txt\n+hi\n*** End Patch\n"},
                           "content": [{"type": "text", "text": "Success"}],
                           "metadata": {"files": [{"file": "a.txt", "status": "added", "patch": "@@ -0,0 +1 @@\n+hi\n"}]}},
                 "time": {"created": 1_001_100, "completed": 1_001_200}},
                {"type": "tool", "id": "call_3", "name": "shell",
                 "state": {"status": "running", "input": {"command": "sleep 9"}},
                 "time": {"created": 1_001_300}},
                {"type": "text", "text": "好了。"},
            ]}),
            json!({"id": "m4", "type": "idle", "outcome": "interrupted", "time": {"created": 1_003_000}}),
            json!({"id": "m5", "type": "model-switched", "time": {"created": 1_003_500}}),
            json!({"id": "m6", "type": "user", "text": "再来", "time": {"created": 1_004_000}}),
        ];
        let mut maker = Maker::default();
        for message in &messages {
            maker.message(message);
        }
        let kinds: Vec<String> = (maker.items.iter())
            .map(|rec| {
                let value = serde_json::to_value(&rec.item).unwrap();
                format!(
                    "{}:{}",
                    value["kind"].as_str().unwrap(),
                    value["status"].as_str().unwrap()
                )
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "user:done",
                "reasoning:done",
                "command:done",
                "edit:done",
                "command:running",
                "assistant:done",
                "turn:done",
                "user:done"
            ]
        );
        let first = maker.items[0].item.turn;
        assert!(first > 0 && maker.items[..7].iter().all(|rec| rec.item.turn == first));
        assert!(maker.items[7].item.turn > first, "第二轮的轮号更大");
        assert!(maker.open && maker.through == first);
        assert!(matches!(&maker.items[2].item.body,
            Body::Command { command, output, exit: Some(0), .. } if command == "echo hi" && output == "hi"));
        assert!(matches!(&maker.items[3].item.body,
            Body::Edit { files, .. } if files.len() == 1 && files[0].path == "a.txt" && files[0].op == EditOp::Add));
        assert!(matches!(
            &maker.items[6].item.body,
            Body::Turn {
                ms: 3000,
                outcome: TurnEnd::Stopped
            }
        ));
        assert_eq!(maker.items[6].item.id, "m4");
        assert_eq!(maker.items[2].item.id, "call_1");
    }

    #[test]
    fn 条目变了才加版本号() {
        let books = Books::new(7);
        let rec = |text: &str| RecItem {
            rev: 1,
            call: None,
            item: Item {
                id: "a".into(),
                turn: 1,
                at: 0,
                end: None,
                status: ItemStatus::Done,
                body: Body::Assistant { text: text.into() },
            },
            stop: None,
        };
        let mut items = [rec("好")];
        books.stamp("ses_1", &mut items);
        assert_eq!(items[0].rev, 1);
        books.stamp("ses_1", &mut items);
        assert_eq!(items[0].rev, 1);
        let mut items = [rec("好了")];
        books.stamp("ses_1", &mut items);
        assert_eq!(items[0].rev, 2);
        assert_eq!(books.generation("ses_1"), "ses_1@7");
    }
}
