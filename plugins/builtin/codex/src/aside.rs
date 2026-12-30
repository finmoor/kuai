//! 旁问（`/btw`、`/side`）：从主对话分出来的一条旁支，画在右边一栏，记录另写一份，开头写着
//! `thread_source: tui_side_chat` 和从哪个对话分出来的。答案从那里读原文，不照画面还原。

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Read as _};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use fr_plugin::proto::AsideView;
use serde_json::Value;

use crate::locate;

/// 刚开的：只看最近建的这么多份
const RECENT: usize = 40;
/// 开头那一行最长这么多字节
const HEAD_MAX: u64 = 1024 * 1024;

/// 开头写着的 `thread_source`。
pub const SOURCE: &str = "tui_side_chat";

#[derive(Default)]
pub struct Sides {
    /// 各份记录是从哪个对话分出来的；不是旁支的是空的。开头写好了不会变
    heads: Mutex<HashMap<PathBuf, String>>,
}

impl Sides {
    /// 对话 `conversation` 最近一条旁支现在的样子。
    pub fn latest(&self, home: &Path, conversation: &str) -> Option<AsideView> {
        let files = locate::rollouts(home, None);
        let recent = files.iter().rev().take(RECENT);
        let path = recent
            .into_iter()
            .find(|path| self.parent(path) == conversation)?;
        read(path)
    }

    fn parent(&self, path: &Path) -> String {
        let mut heads = self.heads.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(parent) = heads.get(path) {
            return parent.clone();
        }
        let Some(parent) = parent(path) else {
            return String::new();
        };
        heads.insert(path.to_path_buf(), parent.clone());
        parent
    }
}

/// 第一行还没写完的是 None。
fn parent(path: &Path) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut line = Vec::new();
    (BufReader::new(file.take(HEAD_MAX)).read_until(b'\n', &mut line)).ok()?;
    if line.last() != Some(&b'\n') {
        return None;
    }
    let head = serde_json::from_slice::<Value>(&line).unwrap_or_default();
    let payload = &head["payload"];
    let parent = (payload["thread_source"] == SOURCE)
        .then(|| payload["forked_from_id"].as_str())
        .flatten();
    Some(parent.unwrap_or_default().to_string())
}

/// 最后一轮问的和答的。
fn read(path: &Path) -> Option<AsideView> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut aside = None::<AsideView>;
    for line in text.lines() {
        let Ok(line) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let payload = &line["payload"];
        match (payload["type"].as_str(), &mut aside) {
            (Some("task_started"), aside) => {
                *aside = Some(AsideView {
                    busy: true,
                    ..AsideView::default()
                });
            }
            (Some("message"), Some(aside)) if payload["role"] == "user" => {
                if let Some(text) = payload["content"][0]["text"].as_str() {
                    aside.ask = text.to_string();
                }
            }
            (Some("task_complete"), Some(aside)) => {
                aside.busy = false;
                let said = payload["last_agent_message"].as_str();
                aside.text = said.unwrap_or_default().to_string();
            }
            (Some("turn_aborted"), Some(aside)) => aside.busy = false,
            _ => {}
        }
    }
    // 建好了、那一轮还没开始
    Some(aside.unwrap_or(AsideView {
        busy: true,
        ..AsideView::default()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn write(home: &Path, id: &str, rows: &[Value]) {
        let day = home.join("sessions/2026/12/30");
        std::fs::create_dir_all(&day).unwrap();
        let rows: String = rows.iter().map(|row| format!("{row}\n")).collect();
        std::fs::write(
            day.join(format!("rollout-2026-12-30T13-56-53-{id}.jsonl")),
            rows,
        )
        .unwrap();
    }

    fn head(id: &str, source: &str, from: &str) -> Value {
        json!({"type": "session_meta", "timestamp": "2026-12-30T05:56:53.579Z", "payload": {
            "id": id, "cwd": "/repo", "source": "cli", "thread_source": source,
            "forked_from_id": from, "cli_version": "0.179.0"}})
    }

    #[test]
    fn 旁支的答案从它自己的记录里读_不当成一个会话() {
        let home = std::env::temp_dir().join(format!("kuai-codex-aside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let home = home.as_path();
        let (main, side) = (
            "01a2c585-c170-7092-85ab-fd9dd9f89bf5",
            "01a2c585-dac3-7152-8a07-0de9848ae93d",
        );
        write(home, main, &[head(main, "user", "")]);
        let sides = Sides::default();
        assert_eq!(sides.latest(home, main), None);

        let said = |role: &str, text: &str| {
            json!({"type": "response_item", "payload": {"type": "message", "role": role,
                "content": [{"type": "input_text", "text": text}]}})
        };
        let event = |kind: &str, text: &str| {
            json!({"type": "event_msg",
                "payload": {"type": kind, "last_agent_message": text}})
        };
        let mut rows = vec![
            head(side, SOURCE, main),
            said("user", "Side conversation boundary."),
            event("task_started", ""),
            said("user", "用的是哪个？"),
        ];
        write(home, side, &rows);
        let busy = sides.latest(home, main).unwrap();
        assert!(busy.busy && busy.ask == "用的是哪个？" && busy.text.is_empty());

        rows.push(event("task_complete", "用的是 `bucket()`。"));
        write(home, side, &rows);
        let done = sides.latest(home, main).unwrap();
        assert!(!done.busy && done.text == "用的是 `bucket()`。");

        // 会话列表里只有主对话
        let scan = Mutex::new(locate::Scan::default());
        let files = locate::rollouts(home, None);
        let heads: Vec<_> = (files.iter())
            .filter_map(|path| locate::head(&scan, path))
            .map(|head| head.id)
            .collect();
        assert_eq!(heads, [main]);
        let _ = std::fs::remove_dir_all(home);
    }
}
