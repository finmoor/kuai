//! 列出一个目录下有过的对话：Codex 的记录按天存，不按目录分，要看每份的第一行写的目录。从新往旧
//! 找，凑够一页就停；读过的第一行记着（[`Scan`]），不重读。Kuai 之外开的也列得出。

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use fr_plugin::proto::{Origin, Ref, SessionEntry, Sessions, SessionsAsk};
use serde_json::{Value, json};

use crate::config;
use crate::locate::{self, Scan};

/// 标题从文件开头这么多字节里找（第一句话前面是系统提示、环境的快照，都不小）
const PEEK: u64 = 4 * 1024 * 1024;
/// 标题最多这么多字
const TITLE_MAX: usize = 80;

fn made_by() -> String {
    let manifest = fr_plugin::manifest::Manifest::parse(crate::MANIFEST);
    manifest.map(|m| m.label()).unwrap_or_default()
}

pub fn list(scan: &mut Scan, ask: &SessionsAsk) -> Sessions {
    let home = config::dir(&ask.ctx);
    let place = locate::place_key(&ask.ctx.cwd);
    let from: usize = (ask.after.as_deref())
        .and_then(|after| after.parse().ok())
        .unwrap_or(0);
    let limit = match ask.limit {
        0 => 50,
        limit => limit.min(500),
    };
    let made_by = made_by();
    let mut sessions = Vec::new();
    let (mut matched, mut more) = (0, false);
    for path in locate::rollouts(&home, None).into_iter().rev() {
        let Some(head) = scan.head(&path) else {
            continue;
        };
        if locate::place_key(&head.cwd) != place {
            continue;
        }
        if matched >= from + limit {
            more = true;
            break;
        }
        matched += 1;
        if matched <= from {
            continue;
        }
        let updated = (std::fs::metadata(&path)
            .and_then(|meta| meta.modified())
            .ok())
        .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
        .map_or(head.created, |at| (at.as_millis() as u64).max(head.created));
        sessions.push(SessionEntry {
            reference: Ref {
                program: crate::PROGRAM.into(),
                conversation: head.id,
                origin: Origin {
                    config_dir: home.to_string_lossy().into(),
                    cwd: head.cwd,
                    ..Origin::default()
                },
                made_by: made_by.clone(),
                records: json!({ "path": path.to_string_lossy() }),
                config: Some(home.to_string_lossy().into()),
            },
            title: title(&path).unwrap_or_default(),
            updated,
        });
    }
    Sessions {
        sessions,
        next: more.then(|| (from + limit).to_string()),
        indexing: false,
    }
}

/// 一个引用指的记录文件：记着的路径还在就用它；不在了照 `origin` 的目录和会话号重新找。不到默认的
/// 目录里去猜。
pub fn records_of(scan: &mut Scan, reference: &Ref) -> Option<PathBuf> {
    if let Some(path) = locate::records_path(&reference.records).filter(|path| path.is_file()) {
        return Some(path);
    }
    if reference.origin.config_dir.is_empty() {
        return None;
    }
    scan.find(
        Path::new(&reference.origin.config_dir),
        &reference.conversation,
    )
}

/// 对话的标题：第一句话的第一行。
pub fn title(path: &Path) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut reader = BufReader::with_capacity(256 * 1024, file.take(PEEK));
    let mut line = Vec::new();
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line).ok()? == 0 {
            return None;
        }
        const MARK: &[u8] = b"\"UserMessage\"";
        if !line.windows(MARK.len()).any(|part| part == MARK) {
            continue;
        }
        let Ok(value) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        let item = &value["payload"]["item"];
        if value["type"] != "event_msg" || item["type"] != "UserMessage" {
            continue;
        }
        let text = (item["content"].as_array().into_iter().flatten())
            .filter_map(|part| part["text"].as_str())
            .find(|text| !text.trim().is_empty())?;
        let first = text.trim().lines().next().unwrap_or_default();
        return Some(first.chars().take(TITLE_MAX).collect());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locate::tests::{rollout, temp};
    use fr_plugin::proto::Ctx;

    #[test]
    fn 按目录列_新的在前_标题取第一句话() {
        let home = temp("list");
        let said = |text: &str| {
            let item = json!({"timestamp": "2026-12-20T09:00:00.000Z", "type": "event_msg",
                "payload": {"type": "item_completed", "item": {"type": "UserMessage", "id": "u",
                    "content": [{"type": "text", "text": text}]}}});
            format!(
                "{}\n{item}\n",
                json!({"type": "response_item", "payload": {"type": "UserMessage"}})
            )
        };
        let a = "aaaaaaaa-0000-7000-8000-000000000001";
        let b = "bbbbbbbb-0000-7000-8000-000000000002";
        rollout(&home, a, "/work/repo", 10, &said("修登录页\n第二行"));
        rollout(&home, b, "/work/repo/", 20, &said("重构配置"));
        rollout(
            &home,
            "cccccccc-0000-7000-8000-000000000003",
            "/elsewhere",
            30,
            &said("别处"),
        );
        let mut ctx = Ctx {
            cwd: "/work/repo".into(),
            ..Ctx::default()
        };
        ctx.env
            .insert("CODEX_HOME".into(), home.to_string_lossy().into());
        let mut scan = Scan::default();
        let ask = SessionsAsk {
            ctx,
            limit: 1,
            after: None,
        };
        let first = list(&mut scan, &ask);
        assert_eq!(first.sessions.len(), 1);
        assert_eq!(first.sessions[0].reference.conversation, b);
        assert_eq!(first.sessions[0].title, "重构配置");
        assert_eq!(first.next.as_deref(), Some("1"));
        let second = list(
            &mut scan,
            &SessionsAsk {
                after: first.next,
                ..ask
            },
        );
        assert_eq!(second.sessions[0].title, "修登录页");
        assert!(second.next.is_none());
        // 引用里记的路径没了：照 origin 重新找
        let mut reference = second.sessions[0].reference.clone();
        reference.records = json!({ "path": "/nowhere/x.jsonl" });
        assert!(records_of(&mut scan, &reference).is_some_and(|path| path.is_file()));
        let _ = std::fs::remove_dir_all(&home);
    }
}
