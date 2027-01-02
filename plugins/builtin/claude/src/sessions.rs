//! 列出一个目录下有过的对话：Claude Code 按目录存，直接列 `projects/<目录>/` 下的记录文件，要全部目录的
//! 都列。Kuai 之外开的也列得出。

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use fr_core::claude_code::valid_session;
use fr_plugin::proto::{Origin, Ref, SessionEntry, Sessions, SessionsAsk};
use serde_json::{Value, json};

use crate::{config, locate};

/// 标题从文件两头各看这么多字节里找，不整份读（记录能有几百 MB）
const PEEK: u64 = 256 * 1024;

pub fn list(ask: &SessionsAsk) -> Sessions {
    let dir = config::dir(&ask.ctx, &[]);
    let projects = dir.join("projects");
    let folders = match ask.ctx.cwd.is_empty() {
        true => (std::fs::read_dir(&projects).into_iter().flatten().flatten())
            .map(|entry| entry.path())
            .collect(),
        false => vec![projects.join(locate::project_dir(&ask.ctx.cwd))],
    };
    let mut files: Vec<(u64, PathBuf)> = (folders.iter())
        .filter_map(|folder| std::fs::read_dir(folder).ok())
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let stem = path.file_stem()?.to_str()?;
            if path.extension()?.to_str()? != "jsonl" || !valid_session(stem) {
                return None;
            }
            let meta = entry.metadata().ok()?;
            let at = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
            (meta.is_file() && meta.len() > 0).then_some((at.as_millis() as u64, path))
        })
        .collect();
    files.sort_by(|a, b| b.cmp(a));
    let from: usize = (ask.after.as_deref())
        .and_then(|after| after.parse().ok())
        .unwrap_or(0);
    let limit = match ask.limit {
        0 => 50,
        limit => limit.min(500),
    };
    let sessions: Vec<SessionEntry> = (files.iter().skip(from).take(limit))
        .map(|(updated, path)| {
            let About {
                title,
                branch,
                scheduled,
            } = about(path).unwrap_or_default();
            SessionEntry {
                reference: Ref {
                    program: crate::PROGRAM.into(),
                    conversation: path
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into(),
                    origin: Origin {
                        config_dir: dir.to_string_lossy().into(),
                        cwd: match ask.ctx.cwd.is_empty() {
                            true => crate::search::cwd_of(path).unwrap_or_default(),
                            false => ask.ctx.cwd.clone(),
                        },
                    },
                    records: json!({ "path": path.to_string_lossy() }),
                },
                title: title.unwrap_or_default(),
                updated: *updated,
                branch,
                scheduled,
            }
        })
        .collect();
    let end = from + sessions.len();
    Sessions {
        sessions,
        next: (end < files.len()).then(|| end.to_string()),
    }
}

/// 一个引用指的记录文件：记着的路径还在就用它；不在了（换过插件、挪过目录）照 `origin` 的配置目录、
/// 工作目录和会话号重新找。不到默认的配置目录里去猜。
pub fn records_of(reference: &Ref) -> Option<PathBuf> {
    if let Some(path) = locate::records_path(&reference.records).filter(|path| path.is_file()) {
        return Some(path);
    }
    if reference.origin.config_dir.is_empty() {
        return None;
    }
    locate::transcript(
        Path::new(&reference.origin.config_dir),
        &reference.origin.cwd,
        &reference.conversation,
    )
}

/// 对话的标题：用户起的（`custom-title`）、程序起的（`ai-title`，隔一阵重写一行，看文件末尾），都没有
/// 取第一句话。
pub fn title(path: &Path) -> Option<String> {
    about(path)?.title
}

#[derive(Default)]
struct About {
    title: Option<String>,
    /// 最近一次说话时在哪个分支上；不在分支上的、没记的是空的
    branch: String,
    scheduled: bool,
}

/// 头一句是桌面端的定时任务发的。
fn scheduled(head: &str) -> bool {
    let mut lines = (head.lines()).filter_map(|line| serde_json::from_str::<Value>(line).ok());
    let first = lines.find(|value| value["type"] == "user" && value["isMeta"] != true);
    first.is_some_and(|value| value["origin"]["subkind"] == "scheduled-trigger")
}

fn about(path: &Path) -> Option<About> {
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let mut read = |from: u64, most: u64| -> Option<String> {
        file.seek(SeekFrom::Start(from)).ok()?;
        let mut bytes = Vec::new();
        (&mut file).take(most).read_to_end(&mut bytes).ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    };
    let tail = read(len.saturating_sub(PEEK), PEEK)?;
    let (mut own, mut ai, mut branch) = (None, None, None);
    for line in tail.lines().rev() {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if branch.is_none() {
            branch = value["gitBranch"].as_str().map(str::to_string);
        }
        if own.is_some() && branch.is_some() {
            break;
        }
        match value["type"].as_str() {
            Some("custom-title") if own.is_none() => {
                own = (value["customTitle"].as_str().filter(|t| !t.is_empty())).map(str::to_string);
            }
            Some("ai-title") if ai.is_none() => {
                ai = value["aiTitle"]
                    .as_str()
                    .filter(|t| !t.is_empty())
                    .map(str::to_string);
            }
            _ => {}
        }
    }
    let branch = branch.filter(|name| name != "HEAD").unwrap_or_default();
    if let Some(title) = own.or(ai) {
        return Some(About {
            title: Some(title),
            branch,
            scheduled: scheduled(&read(0, PEEK / 4)?),
        });
    }
    let head = read(0, PEEK)?;
    let said = head.lines().find_map(|line| {
        let value: Value = serde_json::from_str(line).ok()?;
        if value["type"] != "user" || value["isMeta"] == true || value["isSidechain"] == true {
            return None;
        }
        let text = match &value["message"]["content"] {
            Value::String(text) => text.clone(),
            Value::Array(blocks) => (blocks.iter())
                .filter_map(|block| block["text"].as_str())
                .collect::<Vec<_>>()
                .join(" "),
            _ => return None,
        };
        let text = text.trim();
        (!text.is_empty() && !text.starts_with('<')).then(|| {
            let line = text.lines().next().unwrap_or_default();
            line.chars().take(80).collect::<String>()
        })
    });
    Some(About {
        title: said,
        branch,
        scheduled: scheduled(&head),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_plugin::proto::Ctx;

    #[test]
    fn 按目录列_新的在前_标题取程序起的() {
        let dir = std::env::temp_dir().join(format!("agent-claude-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let project = dir.join("projects").join("-work-repo");
        std::fs::create_dir_all(&project).unwrap();
        let a = "aaaaaaaa-0000-0000-0000-000000000001";
        let b = "bbbbbbbb-0000-0000-0000-000000000002";
        std::fs::write(
            project.join(format!("{a}.jsonl")),
            concat!(
                r#"{"type":"user","uuid":"u0","origin":{"kind":"task-notification","subkind":"scheduled-trigger"},"message":{"role":"user","content":"<scheduled-task name=\"nightly\">"}}"#,
                "\n",
                r#"{"type":"user","uuid":"u1","message":{"role":"user","content":"修登录页\n第二行"}}"#,
                "\n",
            ),
        )
        .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(
            project.join(format!("{b}.jsonl")),
            concat!(
                r#"{"type":"user","uuid":"u1","gitBranch":"main","message":{"role":"user","content":"x"}}"#,
                "\n",
                r#"{"type":"user","uuid":"u2","gitBranch":"feature/a","message":{"role":"user","content":"y"}}"#,
                "\n",
                r#"{"type":"ai-title","aiTitle":"重构配置","sessionId":"b"}"#,
                "\n",
            ),
        )
        .unwrap();
        std::fs::write(project.join("notes.txt"), "x").unwrap();
        let mut ctx = Ctx {
            cwd: "/work/repo".into(),
            ..Ctx::default()
        };
        ctx.env
            .insert("CLAUDE_CONFIG_DIR".into(), dir.to_string_lossy().into());
        let ask = SessionsAsk {
            ctx,
            limit: 1,
            after: None,
        };
        let first = list(&ask);
        assert_eq!(first.sessions.len(), 1);
        assert_eq!(first.sessions[0].reference.conversation, b);
        assert_eq!(first.sessions[0].title, "重构配置");
        assert_eq!(first.sessions[0].branch, "feature/a");
        assert!(!first.sessions[0].scheduled);
        assert_eq!(first.next.as_deref(), Some("1"));
        let second = list(&SessionsAsk {
            after: first.next,
            ..ask
        });
        assert_eq!(second.sessions[0].title, "修登录页");
        assert!(second.sessions[0].scheduled);
        assert!(second.next.is_none());
        // 引用里记的路径没了：照 origin 重新找
        let mut reference = second.sessions[0].reference.clone();
        reference.records = json!({ "path": "/nowhere/x.jsonl" });
        assert!(records_of(&reference).is_some_and(|path| path.is_file()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
