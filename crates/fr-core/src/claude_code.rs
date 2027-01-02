//! 终端里在跑的 Claude Code 登记的会话（`~/.claude/sessions/<进程号>.json`）：kuaid 靠它认出终端里的
//! Claude Code 的会话号，归档的会话「继续」时用（`claude --resume <会话号>`）。

use std::path::Path;
use std::time::Duration;

use serde::Deserialize;

/// Claude Code 登记的一个运行中的会话。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Registered {
    #[serde(default)]
    pub pid: u32,
    #[serde(rename = "sessionId", default)]
    pub session: String,
    #[serde(default)]
    pub cwd: String,
    /// `idle`、`busy`、`waiting`
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub version: String,
}

impl Registered {
    pub fn parse(text: &str) -> Option<Registered> {
        let registered: Registered = serde_json::from_str(text).ok()?;
        (!registered.session.is_empty()).then_some(registered)
    }
}

/// 读目录 `dir` 里进程 `pid` 的登记文件。没有、读不了、没有会话号的是 None。它换了状态就重写一遍，不是一次换掉的：
/// 正好读到清空了、写了一半的，稍等再读。
pub fn registered(dir: &Path, pid: u32) -> Option<Registered> {
    let path = dir.join("sessions").join(format!("{pid}.json"));
    whole(&path, &[5, 10, 20, 40, 0])
}

/// 读到写完整的为止；没写完的隔几毫秒再读，照 `waits`。
fn whole(path: &Path, waits: &[u64]) -> Option<Registered> {
    for wait in waits {
        let text = std::fs::read_to_string(path).ok()?;
        match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(_) => return Registered::parse(&text),
            Err(_) => std::thread::sleep(Duration::from_millis(*wait)),
        }
    }
    None
}

/// 会话号只能是这些字符（拿它拼命令行、路径，不能带 `..`、分隔符、空格）。
pub fn valid_session(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// 一个目录的会话记录、记忆在配置目录的 `projects` 下叫什么。
pub fn project_dir(cwd: &str) -> String {
    (cwd.chars())
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{Registered, registered, valid_session, whole};

    #[test]
    fn 登记文件和会话号() {
        let text = r#"{"pid":1234,"sessionId":"c323b398-7bc2","cwd":"C:\\x","status":"waiting","version":"2.1.332","kind":"interactive"}"#;
        let registered = Registered::parse(text).unwrap();
        assert_eq!(registered.pid, 1234);
        assert_eq!(registered.status, "waiting");
        assert!(Registered::parse(r#"{"pid":1}"#).is_none());
        assert!(valid_session("c323b398-7bc2-40fc-9210-a4de57fa9f5e"));
        assert!(!valid_session("../x") && !valid_session("") && !valid_session("a b"));
    }

    #[test]
    fn 登记文件写了一半的_等它写完() {
        let dir = std::env::temp_dir().join(format!("kuai-registered-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sessions")).unwrap();
        let path = dir.join("sessions").join("7.json");
        assert_eq!(registered(&dir, 7), None);

        std::fs::write(&path, "").unwrap();
        let writing = std::thread::spawn({
            let path = path.clone();
            move || {
                std::thread::sleep(Duration::from_millis(15));
                std::fs::write(path, r#"{"pid":7,"sessionId":"c323b398"}"#).unwrap();
            }
        });
        // 机器忙时写的那边会晚很多，多等几次
        let read = whole(&path, &[5; 2000]);
        assert_eq!(read.unwrap().session, "c323b398");
        writing.join().unwrap();

        // 一直是坏的不等下去
        std::fs::write(&path, r#"{"pid":7,"sess"#).unwrap();
        assert_eq!(registered(&dir, 7), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
