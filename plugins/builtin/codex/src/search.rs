//! 在存着的全部对话里搜字（`sessions.search`）：`sessions/年/月/日/rollout-*.jsonl` 从最近写的往前看。原文里
//! 没有的不解析，也不看是不是终端里的主会话；有的才读开头、整份读一遍。

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use fr_core::agent::Body;
use fr_plugin::proto::{Matched, Origin, Ref, SearchAsk, Searched};
use fr_plugin::search::{Needle, hits, newest_first, real};
use serde_json::{Value, json};

use crate::locate::{self, Scan};
use crate::sessions::TITLE_MAX;
use crate::{config, records};

struct Rollout {
    /// Codex 的目录
    home: PathBuf,
    path: PathBuf,
    updated: u64,
}

pub fn search(scan: &Mutex<Scan>, ask: &SearchAsk) -> Searched {
    let Some(needle) = Needle::new(&ask.query) else {
        return Searched::default();
    };
    // 几套配置的 `sessions` 可能连到同一处（目录联接）：只看一遍
    let mut seen = HashSet::new();
    let mut list: Vec<Rollout> = Vec::new();
    for ctx in &ask.ctxs {
        let home = config::dir(ctx);
        if seen.insert(real(&home.join("sessions"))) {
            list.extend(rollouts(home));
        }
    }
    list.sort_by(|a, b| (b.updated, &b.path).cmp(&(a.updated, &a.path)));
    let (sessions, until) = newest_first(
        &list,
        |one| one.updated,
        ask,
        || (),
        |(), one| look(scan, &needle, one),
    );
    Searched { sessions, until }
}

fn rollouts(home: PathBuf) -> impl Iterator<Item = Rollout> {
    (locate::rollouts(&home, None).into_iter()).filter_map(move |path| {
        let meta = std::fs::metadata(&path).ok()?;
        // Windows 上写着的时候修改时间不变，不早于建的时刻
        let at = |at: std::io::Result<std::time::SystemTime>| {
            Some(at.ok()?.duration_since(UNIX_EPOCH).ok()?.as_millis() as u64)
        };
        Some(Rollout {
            home: home.clone(),
            updated: at(meta.modified())?.max(at(meta.created()).unwrap_or(0)),
            path,
        })
    })
}

fn look(scan: &Mutex<Scan>, needle: &Needle, one: &Rollout) -> Option<Matched> {
    if !needle.in_lines(&one.path, |line| said(needle, line)) {
        return None;
    }
    let head = (scan.lock().unwrap_or_else(|e| e.into_inner())).head(&one.path)?;
    let items = records::whole(&one.path);
    let (found, more) = hits(needle, items.iter());
    if found.is_empty() {
        return None;
    }
    let title = items.iter().find_map(|item| match &item.body {
        Body::User { text, .. } => Some(text.lines().next()?.chars().take(TITLE_MAX).collect()),
        _ => None,
    });
    Some(Matched {
        reference: Ref {
            program: crate::PROGRAM.into(),
            conversation: head.id,
            origin: Origin {
                config_dir: one.home.to_string_lossy().into(),
                cwd: head.cwd,
            },
            records: json!({ "path": one.path.to_string_lossy() }),
        },
        title: title.unwrap_or_default(),
        updated: one.updated,
        hits: found,
        more,
    })
}

/// 这一行是一句话、一段回答，里面有要找的字。
fn said(needle: &Needle, line: &[u8]) -> bool {
    let Ok(value) = serde_json::from_slice::<Value>(line) else {
        return false;
    };
    let item = &value["payload"]["item"];
    value["type"] == "event_msg"
        && (item["type"] == "UserMessage" || item["type"] == "AgentMessage")
        && (item["content"].as_array().into_iter().flatten())
            .any(|part| needle.is_in(part["text"].as_str().unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locate::tests::{rollout, temp};
    use fr_core::talk_search::Role;
    use fr_plugin::proto::Ctx;

    fn row(kind: &str, id: &str, text: &str) -> String {
        json!({"timestamp": "2026-12-20T09:00:00.000Z", "type": "event_msg",
            "payload": {"type": "item_completed", "item": {"type": kind, "id": id,
                "content": [{"type": "text", "text": text}]}}})
        .to_string()
            + "\n"
    }

    #[test]
    fn 只算说的话和回答_不是终端里的不列() {
        let home = temp("search");
        let a = "aaaaaaaa-0000-7000-8000-000000000001";
        let b = "bbbbbbbb-0000-7000-8000-000000000002";
        let c = "cccccccc-0000-7000-8000-000000000003";
        let output = json!({"timestamp": "2026-12-20T09:00:00.000Z", "type": "response_item",
            "payload": {"type": "function_call_output", "output": "重试"}});
        let talk =
            row("UserMessage", "u1", "修登录\n第二行") + &row("AgentMessage", "a1", "加了重试");
        rollout(&home, a, "/work/repo", 10, &talk);
        rollout(&home, b, "/work/repo", 20, &format!("{output}\n"));
        // `codex exec` 开的
        let path = rollout(&home, c, "/work/repo", 30, &talk);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(
            &path,
            text.replace("\"source\":\"cli\"", "\"source\":\"exec\""),
        )
        .unwrap();
        let ctx = |dir: PathBuf| Ctx {
            env: [("CODEX_HOME".to_string(), dir.to_string_lossy().into())].into(),
            ..Ctx::default()
        };
        let again = home.join("..").join(home.file_name().unwrap());
        let ask = SearchAsk {
            ctxs: vec![ctx(home.clone()), ctx(again)],
            query: "重试".into(),
            limit: 10,
            ms: 60_000,
            ..SearchAsk::default()
        };
        let found = search(&Mutex::default(), &ask);
        assert_eq!((found.sessions.len(), found.until), (1, None));
        let one = &found.sessions[0];
        assert_eq!(one.reference.conversation, a);
        assert_eq!(one.reference.origin.cwd, "/work/repo");
        assert_eq!(one.title, "修登录");
        let hits: Vec<_> = (one.hits.iter())
            .map(|hit| (&*hit.item, hit.role, &*hit.text))
            .collect();
        assert_eq!(hits, [("a1", Role::Assistant, "加了重试")]);
        let _ = std::fs::remove_dir_all(&home);
    }
}
