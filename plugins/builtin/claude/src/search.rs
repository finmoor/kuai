//! 在存着的全部对话里搜字（`sessions.search`）：`projects/*/<会话号>.jsonl` 从最近写的往前看。原文里没有的
//! 不解析；只算现在这一支上的，编号和看对话时的一样。子任务的记录在更里面，不看。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use fr_core::claude_code::valid_session;
use fr_plugin::proto::{Matched, Origin, Ref, SearchAsk, Searched};
use fr_plugin::search::{Needle, hits, newest_first, real};
use serde_json::{Value, json};

use crate::{config, locate, records};

/// 目录从记录开头这么多字节里找
const PEEK: usize = 256 * 1024;

struct Record {
    /// 配置目录
    dir: PathBuf,
    path: PathBuf,
    updated: u64,
}

pub fn search(ask: &SearchAsk) -> Searched {
    let Some(needle) = Needle::new(&ask.query) else {
        return Searched::default();
    };
    // 几套配置的 `projects` 可能连到同一处（目录联接）：只看一遍
    let mut seen = HashSet::new();
    let mut list: Vec<Record> = Vec::new();
    for ctx in &ask.ctxs {
        let dir = config::dir(ctx, &[]);
        let projects = dir.join("projects");
        if seen.insert(real(&projects)) {
            list.extend(records_in(&dir, &projects));
        }
    }
    list.sort_by(|a, b| (b.updated, &b.path).cmp(&(a.updated, &a.path)));
    let (sessions, until) = newest_first(
        &list,
        |one| one.updated,
        ask,
        || (),
        |(), one| look(&needle, one),
    );
    Searched { sessions, until }
}

fn records_in(dir: &Path, projects: &Path) -> Vec<Record> {
    let inside = |dir: &Path| std::fs::read_dir(dir).into_iter().flatten().flatten();
    inside(projects)
        .flat_map(|project| inside(&project.path()))
        .filter_map(|entry| {
            let path = entry.path();
            let id = path.file_stem()?.to_str()?;
            // `agent-…`：旧版本把子任务的记录放在一起
            if path.extension()? != "jsonl" || !valid_session(id) || id.starts_with("agent-") {
                return None;
            }
            let meta = entry.metadata().ok()?;
            let at = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
            (meta.is_file() && meta.len() > 0).then(|| Record {
                dir: dir.to_path_buf(),
                updated: at.as_millis() as u64,
                path,
            })
        })
        .collect()
}

fn look(needle: &Needle, one: &Record) -> Option<Matched> {
    if !needle.in_lines(&one.path, |line| said(needle, line)) {
        return None;
    }
    let (items, info) = records::matching(&one.path, |line| needle.maybe(line));
    let (found, more) = hits(needle, items.iter());
    if found.is_empty() {
        return None;
    }
    Some(Matched {
        reference: Ref {
            program: crate::PROGRAM.into(),
            conversation: one.path.file_stem()?.to_string_lossy().into(),
            origin: Origin {
                config_dir: one.dir.to_string_lossy().into(),
                cwd: cwd_of(&one.path).or(info.cwd).unwrap_or_default(),
            },
            records: json!({ "path": one.path.to_string_lossy() }),
        },
        title: info.title.unwrap_or_default(),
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
    if value["isSidechain"] == true || !(value["type"] == "user" || value["type"] == "assistant") {
        return false;
    }
    match &value["message"]["content"] {
        Value::String(text) => needle.is_in(text),
        Value::Array(blocks) => (blocks.iter())
            .filter(|block| block["type"] == "text")
            .any(|block| needle.is_in(block["text"].as_str().unwrap_or_default())),
        _ => false,
    }
}

/// 对话是在哪个目录里开的：`--resume` 要在那里才接得上。做到一半会换目录，认和 `projects` 下那个目录的
/// 名字对得上的。
fn cwd_of(path: &Path) -> Option<String> {
    let project = path.parent()?.file_name()?.to_str()?;
    let mut head = Vec::new();
    let file = std::fs::File::open(path).ok()?;
    std::io::Read::read_to_end(&mut std::io::Read::take(file, PEEK as u64), &mut head).ok()?;
    let found = head.split(|byte| *byte == b'\n').filter_map(|line| {
        let value: Value = serde_json::from_slice(line).ok()?;
        Some(value["cwd"].as_str()?.to_string())
    });
    let mut first = None;
    for cwd in found {
        if locate::project_dir(&cwd) == project {
            return Some(cwd);
        }
        first.get_or_insert(cwd);
    }
    first
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::talk_search::Role;
    use fr_plugin::proto::Ctx;

    const A: &str = "aaaaaaaa-0000-0000-0000-000000000001";
    const B: &str = "bbbbbbbb-0000-0000-0000-000000000002";

    fn row(id: &str, parent: Option<&str>, kind: &str, content: Value) -> String {
        json!({"type": kind, "uuid": id, "parentUuid": parent, "cwd": "/work/repo",
            "message": {"role": kind, "content": content}})
        .to_string()
    }

    fn ctx(dir: &Path) -> Ctx {
        let env = [(
            "CLAUDE_CONFIG_DIR".to_string(),
            dir.to_string_lossy().into(),
        )];
        Ctx {
            env: env.into(),
            ..Ctx::default()
        }
    }

    fn write(dir: &Path, project: &str, id: &str, rows: &[String]) {
        let dir = dir.join("projects").join(project);
        std::fs::create_dir_all(&dir).unwrap();
        let text: String = rows.iter().map(|row| format!("{row}\n")).collect();
        std::fs::write(dir.join(format!("{id}.jsonl")), text).unwrap();
    }

    #[test]
    fn 只算说的话和回答_只算现在这一支() {
        let dir = std::env::temp_dir().join(format!("agent-claude-search-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let text = |text: &str| json!([{ "type": "text", "text": text }]);
        let used = json!([{ "type": "tool_use", "id": "t1", "name": "Bash",
            "input": { "command": "grep 重试" } }]);
        let result = json!([{ "type": "tool_result", "tool_use_id": "t1", "content": "重试" }]);
        write(
            &dir,
            "-work-repo",
            A,
            &[
                row("u1", None, "user", json!("修登录\n失败要重试")),
                // 改写过的那一支
                row("u9", Some("u1"), "assistant", text("旧的重试")),
                row("a1", Some("u1"), "assistant", used.clone()),
                row("r1", Some("a1"), "user", result.clone()),
                row("a2", Some("r1"), "assistant", text("好了")),
                json!({ "type": "ai-title", "aiTitle": "登录重试" }).to_string(),
            ],
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
        // 只有工具里有的不算；子任务的不算
        write(
            &dir,
            "-elsewhere",
            B,
            &[
                row("u1", None, "user", json!("看看")),
                row("a1", Some("u1"), "assistant", used),
                row("r1", Some("a1"), "user", result),
            ],
        );
        write(
            &dir,
            "-elsewhere",
            "agent-1",
            &[row("u1", None, "user", json!("重试"))],
        );
        let mut ask = SearchAsk {
            // 同一处不搜两遍
            ctxs: vec![
                ctx(&dir),
                ctx(&dir.join("..").join(dir.file_name().unwrap())),
            ],
            query: "重试".into(),
            limit: 10,
            ms: 60_000,
            ..SearchAsk::default()
        };
        let found = search(&ask);
        assert_eq!((found.sessions.len(), found.until), (1, None));
        let one = &found.sessions[0];
        assert_eq!(one.reference.conversation, A);
        assert_eq!(one.reference.origin.cwd, "/work/repo");
        assert_eq!(one.title, "登录重试");
        let hits: Vec<_> = (one.hits.iter())
            .map(|hit| (&*hit.item, hit.role, &*hit.text))
            .collect();
        assert_eq!(hits, [("u1", Role::User, "修登录\n失败要重试")]);
        // 没有标题的用头一句话
        ask.query = "看看".into();
        assert_eq!(search(&ask).sessions[0].title, "看看");
        ask.query = "没有的字".into();
        assert_eq!(search(&ask), Searched::default());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
