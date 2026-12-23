//! 认会话：Claude Code 给每个在跑的进程登记一个文件 `sessions/<进程号>.json`，里面是它现在的会话号。
//! 按进程号认，所以认的就是这个终端里的这一个，不靠目录和时间猜。在运行环境里的登记的是里面的进程号，外面对
//! 不上：照启动时指定的会话号认。

use std::path::{Path, PathBuf};

use fr_core::claude_code::{Registered, valid_session};
use fr_plugin::proto::{LocateState, Located, SessionOpen};
use serde_json::{Value, json};

/// 读登记文件。没有、读不了、会话号不像样是 None。
fn registered(dir: &Path, pid: u32) -> Option<Registered> {
    let text = std::fs::read_to_string(dir.join("sessions").join(format!("{pid}.json"))).ok()?;
    Registered::parse(&text).filter(|found| valid_session(&found.session))
}

/// 认这次运行连着哪个对话。
///
/// - 登记了：认出来了（记录还没建也算，那是刚开、还没说话）。Kuai 启动时指定了会话号而登记的不是
///   它：分不清。
/// - 没登记：还认不出（程序刚起来）。
pub fn locate(dir: &Path, open: &SessionOpen) -> Located {
    let Some(pid) = open.pid else {
        return inside(dir, open);
    };
    let Some(found) = registered(dir, pid) else {
        return Located::default();
    };
    let cwd = match found.cwd.is_empty() {
        true => open.ctx.cwd.as_str(),
        false => found.cwd.as_str(),
    };
    let path = transcript(dir, cwd, &found.session);
    let version = (!found.version.is_empty()).then(|| found.version.clone());
    if (open.conversation.as_ref()).is_some_and(|asked| *asked != found.session) {
        return Located {
            state: LocateState::Ambiguous,
            version,
            ..Located::default()
        };
    }
    Located {
        state: LocateState::Bound,
        records: json!({
            "path": path.as_ref().map(|path| path.to_string_lossy()),
            "cwd": cwd,
        }),
        conversation: Some(found.session),
        sure: true,
        version,
        status: found.status,
        ..Located::default()
    }
}

/// 在运行环境里的：指定了会话号就是它。没指定的（预设里写着 `--continue`）认这个目录里起来以后动过的那一份记录，
/// 不止一份的分不清。
fn inside(dir: &Path, open: &SessionOpen) -> Located {
    let cwd = open.ctx.cwd.as_str();
    let (session, path) = match &open.conversation {
        Some(session) => (session.clone(), transcript(dir, cwd, session)),
        None => {
            let touched = touched(&dir.join("projects").join(project_dir(cwd)), open.started);
            match touched.as_slice() {
                [] => return Located::default(),
                [path] => {
                    let name = path.file_stem().unwrap_or_default().to_string_lossy();
                    (name.into_owned(), Some(path.clone()))
                }
                _ => {
                    return Located {
                        state: LocateState::Ambiguous,
                        ..Located::default()
                    };
                }
            }
        }
    };
    if !valid_session(&session) {
        return Located::default();
    }
    Located {
        state: LocateState::Bound,
        records: json!({
            "path": path.as_ref().map(|path| path.to_string_lossy()),
            "cwd": cwd,
        }),
        sure: open.conversation.is_some(),
        conversation: Some(session),
        ..Located::default()
    }
}

/// 目录 `dir` 里从 `since`（1970 年以来的毫秒）起改过的记录。
fn touched(dir: &Path, since: u64) -> Vec<PathBuf> {
    let since = std::time::UNIX_EPOCH + std::time::Duration::from_millis(since);
    (std::fs::read_dir(dir).into_iter().flatten().flatten())
        .filter(|entry| {
            let at = entry.metadata().and_then(|meta| meta.modified());
            at.is_ok_and(|at| at >= since)
        })
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
        .collect()
}

/// [`Located::records`] 里的记录文件。
pub fn records_path(records: &Value) -> Option<PathBuf> {
    records["path"].as_str().map(PathBuf::from)
}

/// 目录 `dir` 里会话 `session` 的记录 `projects/<工作目录>/<会话号>.jsonl`。工作目录里字母数字以外的
/// 字符都换成 `-` 是所在的目录名；太长的被截短、加了散列，对不上时各个目录找一遍。刚打开、还没说过
/// 话的会话没有这个文件。
pub fn transcript(dir: &Path, cwd: &str, session: &str) -> Option<PathBuf> {
    if !valid_session(session) {
        return None;
    }
    let projects = dir.join("projects");
    let file = format!("{session}.jsonl");
    let name = project_dir(cwd);
    let direct = projects.join(&name).join(&file);
    if !name.is_empty() && direct.is_file() {
        return Some(direct);
    }
    std::fs::read_dir(&projects)
        .ok()?
        .flatten()
        .map(|entry| entry.path().join(&file))
        .find(|path| path.is_file())
}

/// 工作目录 → `projects` 下的目录名。
pub fn project_dir(cwd: &str) -> String {
    (cwd.chars())
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_plugin::manifest::Group;
    use fr_plugin::proto::{At, Ctx};

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("agent-claude-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sessions")).unwrap();
        dir
    }

    fn open(pid: u32, conversation: Option<&str>) -> SessionOpen {
        SessionOpen {
            at: At::default(),
            group: Group::Session,
            ctx: Ctx {
                cwd: "C:\\work\\repo".into(),
                ..Ctx::default()
            },
            pid: Some(pid),
            started: 0,
            argv: Vec::new(),
            title: String::new(),
            conversation: conversation.map(str::to_string),
            runner: None,
        }
    }

    #[test]
    fn 运行环境里照指定的会话号认_没指定的照动过的记录() {
        let dir = temp("inside");
        let session = "c323b398-7bc2-40fc-9210-a4de57fa9f5e";
        let mut one = open(7, Some(session));
        one.pid = None;
        let found = locate(&dir, &one);
        assert_eq!(found.state, LocateState::Bound);
        assert!(found.sure && records_path(&found.records).is_none());

        one.conversation = None;
        assert_eq!(locate(&dir, &one).state, LocateState::Pending);
        let project = dir.join("projects").join("C--work-repo");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join(format!("{session}.jsonl")), "{}\n").unwrap();
        let found = locate(&dir, &one);
        assert_eq!(found.conversation.as_deref(), Some(session));
        assert!(!found.sure && records_path(&found.records).is_some());
        // 起来以前的不算
        one.started = u64::MAX / 2_000_000;
        assert_eq!(locate(&dir, &one).state, LocateState::Pending);
        one.started = 0;
        std::fs::write(
            project.join("11111111-1111-1111-1111-111111111111.jsonl"),
            "",
        )
        .unwrap();
        assert_eq!(locate(&dir, &one).state, LocateState::Ambiguous);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 按进程号认_记录没建也算认出来_指定的对不上是分不清() {
        let dir = temp("locate");
        // 还没登记
        assert_eq!(locate(&dir, &open(7, None)).state, LocateState::Pending);
        let session = "c323b398-7bc2-40fc-9210-a4de57fa9f5e";
        std::fs::write(
            dir.join("sessions").join("7.json"),
            format!(
                r#"{{"pid":7,"sessionId":"{session}","cwd":"C:\\work\\repo","status":"idle","version":"2.1.353"}}"#
            ),
        )
        .unwrap();
        let found = locate(&dir, &open(7, None));
        assert_eq!(found.state, LocateState::Bound);
        assert_eq!(found.conversation.as_deref(), Some(session));
        assert!(found.sure);
        assert_eq!(found.version.as_deref(), Some("2.1.353"));
        assert!(records_path(&found.records).is_none());
        // 说过话以后有记录
        let project = dir.join("projects").join("C--work-repo");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join(format!("{session}.jsonl")), "{}\n").unwrap();
        let found = locate(&dir, &open(7, Some(session)));
        assert!(records_path(&found.records).is_some_and(|path| path.is_file()));
        // Kuai 指定的是另一个：分不清
        let other = locate(&dir, &open(7, Some("11111111-1111-1111-1111-111111111111")));
        assert_eq!(other.state, LocateState::Ambiguous);
        // 别的进程的登记不认
        assert_eq!(locate(&dir, &open(8, None)).state, LocateState::Pending);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
