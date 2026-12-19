//! 认会话：Claude Code 给每个在跑的进程登记一个文件 `sessions/<进程号>.json`，里面是它现在的会话号。
//! 按进程号认，所以认的就是这个终端里的这一个，不靠目录和时间猜。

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
pub fn locate(dir: &Path, open: &SessionOpen, prefer: Option<&str>) -> Located {
    let Some(found) = registered(dir, open.pid) else {
        return Located::default();
    };
    let cwd = match found.cwd.is_empty() {
        true => open.ctx.cwd.as_str(),
        false => found.cwd.as_str(),
    };
    let path = transcript(dir, cwd, &found.session);
    let version = (!found.version.is_empty()).then(|| found.version.clone());
    // 登记的是这个进程自己的，用户指的（`prefer`）用不上：对不上就是分不清
    let asked = open.conversation.as_deref().or(prefer);
    if asked.is_some_and(|asked| asked != found.session) {
        return Located {
            state: LocateState::Ambiguous,
            version,
            ..Located::default()
        };
    }
    Located {
        state: LocateState::Bound,
        by: match open.conversation {
            Some(_) => "launch".into(),
            None => "program".into(),
        },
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
            pid,
            started: 0,
            argv: Vec::new(),
            size: Default::default(),
            title: String::new(),
            conversation: conversation.map(str::to_string),
        }
    }

    #[test]
    fn 按进程号认_记录没建也算认出来_指定的对不上是分不清() {
        let dir = temp("locate");
        // 还没登记
        assert_eq!(
            locate(&dir, &open(7, None), None).state,
            LocateState::Pending
        );
        let session = "c323b398-7bc2-40fc-9210-a4de57fa9f5e";
        std::fs::write(
            dir.join("sessions").join("7.json"),
            format!(
                r#"{{"pid":7,"sessionId":"{session}","cwd":"C:\\work\\repo","status":"idle","version":"2.1.353"}}"#
            ),
        )
        .unwrap();
        let found = locate(&dir, &open(7, None), None);
        assert_eq!(found.state, LocateState::Bound);
        assert_eq!(found.conversation.as_deref(), Some(session));
        assert_eq!((found.by.as_str(), found.sure), ("program", true));
        assert_eq!(found.version.as_deref(), Some("2.1.353"));
        assert!(records_path(&found.records).is_none());
        // 说过话以后有记录
        let project = dir.join("projects").join("C--work-repo");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join(format!("{session}.jsonl")), "{}\n").unwrap();
        let found = locate(&dir, &open(7, Some(session)), None);
        assert_eq!(found.by, "launch");
        assert!(records_path(&found.records).is_some_and(|path| path.is_file()));
        // Kuai 指定的是另一个：分不清
        let other = locate(
            &dir,
            &open(7, Some("11111111-1111-1111-1111-111111111111")),
            None,
        );
        assert_eq!(other.state, LocateState::Ambiguous);
        // 别的进程的登记不认
        assert_eq!(
            locate(&dir, &open(8, None), None).state,
            LocateState::Pending
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
