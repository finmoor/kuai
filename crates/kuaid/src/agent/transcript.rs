//! 读程序自己存下的对话：定时任务的运行在终端里跑，没有对话会话的记录。Claude Code 读它的会话记录
//! 文件（`projects/<目录>/<会话号>.jsonl`），Codex 问它的服务（`thread/read`）。换成对话会话的条
//! （[`Item`]）：手机上看这次运行的回答，「继续对话」开的对话会话先放上它们。

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context as _, Result};
use fr_core::agent::{Body, Item, ItemStatus, TurnEnd};
use fr_core::i18n::tr;
use serde_json::{Value, json};

use super::{claude, codex};

/// 最多留这么多条：太长的会话只留后面的
const MAX_ITEMS: usize = 2000;

/// Claude Code 的会话记录文件。
pub(super) fn claude_file(path: &Path) -> Result<Vec<Item>> {
    let text = std::fs::read_to_string(path).context(tr("无法读取会话记录"))?;
    Ok(claude_lines(&text))
}

/// Claude Code 的会话记录（一行一条 JSON）。子任务（`isSidechain`）、程序自己垫的话（`isMeta`）不算。
pub(super) fn claude_lines(text: &str) -> Vec<Item> {
    let mut reader = Reader::default();
    for line in text.lines() {
        if let Ok(value) = serde_json::from_str::<Value>(line) {
            reader.line(&value);
        }
    }
    reader.finish()
}

/// Codex：问服务要整个线程（`thread/read`），各轮的条照对话会话的换法（`codex::item_body`）。
pub(super) fn codex_thread(command: &str, store: Option<&Path>, thread: &str) -> Result<Vec<Item>> {
    let server = codex::server(command, store)?;
    let read = server.call(
        "thread/read",
        json!({ "threadId": thread, "includeTurns": true }),
    );
    // 只为读开的服务：没有会话要用，闲一阵自己结束
    server.touch();
    Ok(codex_turns(&read?))
}

/// `thread/read` 的回答 → 条。各轮先是人说的话，最后一条是这一轮的结束（用时、怎么结束的）。
pub(super) fn codex_turns(read: &Value) -> Vec<Item> {
    let mut items = Vec::new();
    let turns = read["thread"]["turns"].as_array().into_iter().flatten();
    for (index, turn) in turns.enumerate() {
        let number = index as u32 + 1;
        let start = turn["startedAt"].as_u64().map_or(0, |secs| secs * 1000);
        let end = turn["completedAt"].as_u64().map(|secs| secs * 1000);
        let mut count = 0;
        for item in turn["items"].as_array().into_iter().flatten() {
            let id = item["id"].as_str().unwrap_or_default().to_string();
            let found = match item["type"].as_str() {
                Some("userMessage") => Some((
                    Body::User {
                        text: user_text(&item["content"]),
                        images: Vec::new(),
                    },
                    ItemStatus::Done,
                )),
                _ => codex::item_body(item, true),
            };
            let Some((body, status)) = found else {
                continue;
            };
            count += 1;
            items.push(Item {
                id: match id.is_empty() {
                    true => format!("x{number}-{count}"),
                    false => id,
                },
                turn: number,
                at: start,
                end: end.or(Some(start)),
                status,
                body,
            });
        }
        if let Some(text) = turn["error"]["message"].as_str().filter(|t| !t.is_empty()) {
            items.push(Item {
                id: format!("e{number}"),
                turn: number,
                at: end.unwrap_or(start),
                end: end.or(Some(start)),
                status: ItemStatus::Done,
                body: Body::Error {
                    text: text.to_string(),
                    fail: Default::default(),
                    retries: 0,
                    limit: String::new(),
                    resets: None,
                },
            });
        }
        let outcome = match turn["status"].as_str() {
            Some("interrupted") => TurnEnd::Stopped,
            Some("failed") => TurnEnd::Failed,
            Some("inProgress") => continue,
            _ => TurnEnd::Done,
        };
        let ms = (turn["durationMs"].as_u64())
            .or_else(|| end.map(|end| end.saturating_sub(start)))
            .unwrap_or(0);
        items.push(turn_end(number, end.unwrap_or(start), ms, outcome));
    }
    keep_tail(items)
}

/// Codex 的人说的话：各段文字连起来（图不带）。
fn user_text(content: &Value) -> String {
    (content.as_array().into_iter().flatten())
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn turn_end(turn: u32, at: u64, ms: u64, outcome: TurnEnd) -> Item {
    Item {
        id: format!("t{turn}"),
        turn,
        at,
        end: Some(at),
        status: ItemStatus::Done,
        body: Body::Turn { ms, outcome },
    }
}

/// 太长的只留后面 [`MAX_ITEMS`] 条，从一轮的开头留起。
fn keep_tail(mut items: Vec<Item>) -> Vec<Item> {
    if items.len() <= MAX_ITEMS {
        return items;
    }
    let mut from = items.len() - MAX_ITEMS;
    let turn = items[from].turn;
    while from < items.len() && items[from].turn == turn {
        from += 1;
    }
    items.split_off(from)
}

/// 一行行读 Claude Code 的会话记录。
#[derive(Default)]
struct Reader {
    items: Vec<Item>,
    /// 工具调用的编号 → 在 `items` 里的位置（等结果）
    tools: HashMap<String, usize>,
    turn: u32,
    /// 这一轮从什么时候开始、最近一行的时刻
    started: u64,
    last: u64,
    /// 这一轮被停止了（`[Request interrupted by user]`）
    stopped: bool,
    /// 编号用的
    count: u64,
}

impl Reader {
    fn line(&mut self, value: &Value) {
        if value["isSidechain"].as_bool() == Some(true) {
            return;
        }
        let at = (value["timestamp"].as_str())
            .and_then(fr_core::quota::parse_time_ms)
            .unwrap_or(self.last);
        match value["type"].as_str() {
            Some("user") => self.user(value, at),
            // 没认出第一句人说的话：回答照样记，不整段丢掉
            Some("assistant") => {
                if self.turn == 0 {
                    self.open_turn(at);
                }
                self.assistant(value, at)
            }
            Some("system") if self.turn > 0 => self.system(value, at),
            _ => return,
        }
        self.last = self.last.max(at);
    }

    fn user(&mut self, value: &Value, at: u64) {
        if value["isMeta"].as_bool() == Some(true) {
            return;
        }
        let content = &value["message"]["content"];
        // 压缩时垫的总结
        if value["isCompactSummary"].as_bool() == Some(true) {
            return;
        }
        let mut texts = Vec::new();
        match content {
            Value::String(text) => texts.push(text.as_str()),
            Value::Array(blocks) => {
                for block in blocks {
                    match block["type"].as_str() {
                        Some("tool_result") => self.result(block, &value["toolUseResult"], at),
                        Some("text") => texts.extend(block["text"].as_str()),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        let text = unwrap_pasted(&texts.join("\n"));
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        if text.starts_with("[Request interrupted by user") {
            self.stopped = true;
            return;
        }
        if let Some(out) = claude::local_output(text) {
            if self.turn > 0 {
                let body = Body::Notice {
                    text: claude::keep_lines(&out),
                    warn: false,
                };
                self.push(None, at, ItemStatus::Done, body);
            }
            return;
        }
        // `/model` 这类命令：记的是 `<command-name>/model</command-name>…`，写成人敲的样子
        let text = match command_line(text) {
            Some(line) => line,
            None if text.starts_with('<') && text.contains("</") => return,
            None => text.to_string(),
        };
        self.close_turn();
        self.open_turn(at);
        let body = Body::User {
            text,
            images: Vec::new(),
        };
        self.push(None, at, ItemStatus::Done, body);
    }

    fn open_turn(&mut self, at: u64) {
        self.turn += 1;
        self.started = at;
        self.stopped = false;
    }

    fn assistant(&mut self, value: &Value, at: u64) {
        let message = &value["message"];
        // 本地命令、出错时程序自己写的（不是模型写的 Markdown，按行排好的）
        let local = message["model"] == "<synthetic>";
        let line = value["uuid"].as_str().unwrap_or_default();
        for (index, block) in message["content"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let id = format!("{line}:{index}");
            match block["type"].as_str() {
                Some("text") => {
                    let text = block["text"].as_str().unwrap_or_default();
                    if text.trim().is_empty() {
                        continue;
                    }
                    let text = match local {
                        true => claude::keep_lines(text),
                        false => text.to_string(),
                    };
                    self.push(Some(id), at, ItemStatus::Done, Body::Assistant { text });
                }
                Some("thinking") => {
                    let text = block["thinking"].as_str().unwrap_or_default();
                    if text.trim().is_empty() {
                        continue;
                    }
                    let body = Body::Reasoning {
                        text: text.to_string(),
                    };
                    self.push(Some(id), at, ItemStatus::Done, body);
                }
                Some("tool_use") => {
                    let id = block["id"].as_str().map_or(id, str::to_string);
                    let name = block["name"].as_str().unwrap_or_default();
                    let body = claude::tool_body(name, &block["input"]);
                    let index = self.push(Some(id.clone()), at, ItemStatus::Running, body);
                    self.tools.insert(id, index);
                }
                _ => {}
            }
        }
    }

    fn system(&mut self, value: &Value, at: u64) {
        if value["subtype"] != "compact_boundary" {
            return;
        }
        let meta = match value["compactMetadata"].is_object() {
            true => &value["compactMetadata"],
            false => &value["compact_metadata"],
        };
        let before = meta["preTokens"].as_u64().or(meta["pre_tokens"].as_u64());
        let after = meta["postTokens"].as_u64().or(meta["post_tokens"].as_u64());
        let text = fr_core::agent_view::compacted_note(before, after);
        self.push(
            None,
            at,
            ItemStatus::Done,
            Body::Notice { text, warn: false },
        );
    }

    /// 工具的结果放回那一条。
    fn result(&mut self, block: &Value, detail: &Value, at: u64) {
        let id = block["tool_use_id"].as_str().unwrap_or_default();
        let Some(item) = self.tools.remove(id).and_then(|at| self.items.get_mut(at)) else {
            return;
        };
        let error = block["is_error"].as_bool() == Some(true);
        let text = claude::result_text(&block["content"]);
        claude::apply_result(&mut item.body, &text, detail, error);
        item.status = match error {
            true => ItemStatus::Failed,
            false => ItemStatus::Done,
        };
        item.end = Some(at);
    }

    fn push(&mut self, id: Option<String>, at: u64, status: ItemStatus, body: Body) -> usize {
        self.count += 1;
        let done = status != ItemStatus::Running;
        self.items.push(Item {
            id: id.unwrap_or_else(|| format!("c{}", self.count)),
            turn: self.turn,
            at,
            end: done.then_some(at),
            status,
            body,
        });
        self.items.len() - 1
    }

    /// 上一轮结束：还没有结果的工具算没做完（停止了的算失败），末尾记用时。
    fn close_turn(&mut self) {
        if self.turn == 0 {
            return;
        }
        let outcome = match self.stopped {
            true => TurnEnd::Stopped,
            false => TurnEnd::Done,
        };
        for (_, at) in self.tools.drain() {
            if let Some(item) = self.items.get_mut(at) {
                item.status = match outcome {
                    TurnEnd::Stopped => ItemStatus::Failed,
                    _ => ItemStatus::Done,
                };
                item.end = Some(self.last);
            }
        }
        let ms = self.last.saturating_sub(self.started);
        self.items.push(turn_end(self.turn, self.last, ms, outcome));
    }

    fn finish(mut self) -> Vec<Item> {
        self.close_turn();
        keep_tail(self.items)
    }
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
    let inner = |tag: &str| {
        let open = format!("<{tag}>");
        let close = format!("</{tag}>");
        let from = text.find(&open)? + open.len();
        let to = from + text[from..].find(&close)?;
        Some(text[from..to].trim())
    };
    let name = inner("command-name")?;
    let line = match inner("command-args").filter(|args| !args.is_empty()) {
        Some(args) => format!("{name} {args}"),
        None => name.to_string(),
    };
    Some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(value: Value) -> String {
        value.to_string()
    }

    #[test]
    fn claude_的记录_一轮是人说的话到回答完() {
        let text = [
            line(json!({"type": "user", "isMeta": true, "message": {"content": "Caveat"}, "timestamp": "2026-12-15T01:00:00Z"})),
            line(json!({"type": "user", "uuid": "u1", "message": {"role": "user", "content": "看看测试"}, "timestamp": "2026-12-15T01:00:00Z"})),
            line(json!({"type": "assistant", "uuid": "a1", "message": {"id": "m1", "content": [{"type": "thinking", "thinking": "先跑测试"}]}, "timestamp": "2026-12-15T01:00:02Z"})),
            line(json!({"type": "assistant", "uuid": "a2", "message": {"id": "m1", "content": [{"type": "tool_use", "id": "toolu_1", "name": "Bash", "input": {"command": "cargo test"}}]}, "timestamp": "2026-12-15T01:00:03Z"})),
            line(json!({"type": "assistant", "uuid": "s1", "isSidechain": true, "message": {"id": "m9", "content": [{"type": "text", "text": "子任务"}]}, "timestamp": "2026-12-15T01:00:04Z"})),
            line(json!({"type": "user", "uuid": "u2", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "toolu_1", "content": "ok", "is_error": false}]}, "toolUseResult": {"stdout": "test result: ok", "stderr": ""}, "timestamp": "2026-12-15T01:00:30Z"})),
            line(json!({"type": "assistant", "uuid": "a3", "message": {"id": "m2", "content": [{"type": "text", "text": "**全部通过**"}]}, "timestamp": "2026-12-15T01:00:45Z"})),
            "{坏的一行".to_string(),
            line(json!({"type": "user", "uuid": "u3", "message": {"role": "user", "content": "<command-name>/model</command-name>\n<command-args>opus</command-args>"}, "timestamp": "2026-12-15T02:00:00Z"})),
            line(json!({"type": "user", "uuid": "u4", "message": {"role": "user", "content": "<local-command-stdout>Set model to opus</local-command-stdout>"}, "timestamp": "2026-12-15T02:00:01Z"})),
        ]
        .join("\n");
        let items = claude_lines(&text);
        let bodies: Vec<&Body> = items.iter().map(|item| &item.body).collect();
        assert!(matches!(bodies[0], Body::User { text, .. } if text == "看看测试"));
        assert!(matches!(bodies[1], Body::Reasoning { text } if text == "先跑测试"));
        match (bodies[2], items[2].status) {
            (
                Body::Command {
                    command, output, ..
                },
                ItemStatus::Done,
            ) => {
                assert_eq!(command, "cargo test");
                assert_eq!(output, "test result: ok");
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(bodies[3], Body::Assistant { text } if text == "**全部通过**"));
        assert!(
            matches!(
                bodies[4],
                Body::Turn {
                    ms: 45_000,
                    outcome: TurnEnd::Done
                }
            ),
            "{:?}",
            bodies[4]
        );
        assert!(matches!(bodies[5], Body::User { text, .. } if text == "/model opus"));
        assert!(
            matches!(bodies[6], Body::Notice { text, .. } if text.contains("Set model to opus"))
        );
        assert!(matches!(bodies[7], Body::Turn { .. }));
        assert_eq!(items.len(), 8, "子任务、垫的话不算");
        assert_eq!((items[0].turn, items[5].turn), (1, 2));
    }

    #[test]
    fn claude_的记录_命令行传的长提示词包着标签() {
        let prompt = "\n\n<pasted_content id=\"e10c\">\n你是定时任务。\n先读 <赛道>/docs 照做。\n</pasted_content id=\"e10c\">\n";
        let text = [
            line(json!({"type": "user", "uuid": "u1", "message": {"role": "user", "content": prompt}, "timestamp": "2026-12-15T01:00:00Z"})),
            line(json!({"type": "assistant", "uuid": "a1", "message": {"id": "m1", "content": [{"type": "text", "text": "都排好了"}]}, "timestamp": "2026-12-15T01:00:09Z"})),
        ]
        .join("\n");
        let items = claude_lines(&text);
        assert!(
            matches!(&items[0].body, Body::User { text, .. } if text == "你是定时任务。\n先读 <赛道>/docs 照做。"),
            "{:?}",
            items[0].body
        );
        assert!(matches!(&items[1].body, Body::Assistant { text } if text == "都排好了"));
        assert_eq!(items.len(), 3);
        assert_eq!(
            unwrap_pasted(
                "看这段 <pasted_content id=\"1\">\nA\n</pasted_content id=\"1\"> 和 <pasted_content id=\"2\">B</pasted_content id=\"2\">"
            ),
            "看这段 A 和 B"
        );
    }

    #[test]
    fn claude_的记录_认不出第一句也留回答() {
        let text = [
            line(json!({"type": "user", "uuid": "u1", "message": {"role": "user", "content": "<some-new-wrapper>做点事</some-new-wrapper>"}, "timestamp": "2026-12-15T01:00:00Z"})),
            line(json!({"type": "assistant", "uuid": "a1", "message": {"id": "m1", "content": [{"type": "text", "text": "做完了"}]}, "timestamp": "2026-12-15T01:00:05Z"})),
        ]
        .join("\n");
        let items = claude_lines(&text);
        assert!(matches!(&items[0].body, Body::Assistant { text } if text == "做完了"));
        assert!(matches!(items[1].body, Body::Turn { .. }));
        assert_eq!(items[0].turn, 1);
    }

    #[test]
    fn claude_的记录_停止了的一轮() {
        let text = [
            line(json!({"type": "user", "uuid": "u1", "message": {"content": "改一下"}, "timestamp": "2026-12-15T01:00:00Z"})),
            line(json!({"type": "assistant", "uuid": "a1", "message": {"id": "m1", "content": [{"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "sleep 100"}}]}, "timestamp": "2026-12-15T01:00:01Z"})),
            line(json!({"type": "user", "uuid": "u2", "message": {"content": [{"type": "text", "text": "[Request interrupted by user for tool use]"}]}, "timestamp": "2026-12-15T01:00:05Z"})),
        ]
        .join("\n");
        let items = claude_lines(&text);
        assert_eq!(items[1].status, ItemStatus::Failed);
        assert!(matches!(
            items[2].body,
            Body::Turn {
                ms: 5000,
                outcome: TurnEnd::Stopped
            }
        ));
    }

    #[test]
    fn codex_的线程_各轮带结束() {
        let read = json!({"thread": {"turns": [
            {"id": "turn-1", "status": "completed", "startedAt": 100, "completedAt": 160, "durationMs": 60_000, "items": [
                {"type": "userMessage", "id": "i1", "content": [{"type": "text", "text": "检查依赖"}]},
                {"type": "reasoning", "id": "i2", "summary": ["看看"], "content": []},
                {"type": "agentMessage", "id": "i3", "text": "都是最新的"},
                {"type": "somethingNew", "id": "i4"}
            ]},
            {"id": "turn-2", "status": "failed", "startedAt": 200, "completedAt": 205, "error": {"message": "stream disconnected"}, "items": [
                {"type": "userMessage", "id": "i5", "content": [{"type": "text", "text": "再看"}]}
            ]}
        ]}});
        let items = codex_turns(&read);
        let kinds: Vec<String> = items
            .iter()
            .map(|item| format!("{}:{:?}", item.turn, std::mem::discriminant(&item.body)))
            .collect();
        assert_eq!(items.len(), 7, "{kinds:?}");
        assert!(matches!(&items[0].body, Body::User { text, .. } if text == "检查依赖"));
        assert!(matches!(&items[2].body, Body::Assistant { text } if text == "都是最新的"));
        assert!(matches!(
            items[3].body,
            Body::Turn {
                ms: 60_000,
                outcome: TurnEnd::Done
            }
        ));
        assert_eq!(items[0].at, 100_000);
        assert!(
            matches!(&items[5].body, Body::Error { text, .. } if text == "stream disconnected")
        );
        assert!(matches!(
            items[6].body,
            Body::Turn {
                ms: 5000,
                outcome: TurnEnd::Failed
            }
        ));
    }
}
