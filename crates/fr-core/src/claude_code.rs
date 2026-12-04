//! 终端里在跑的 Claude Code 登记的会话（`~/.claude/sessions/<进程号>.json`）：kuaid 靠它认出终端里的
//! Claude Code 的会话号，归档的会话「继续」时用（`claude --resume <会话号>`）。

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

/// 会话号只能是这些字符（拿它拼命令行、路径，不能带 `..`、分隔符、空格）。
pub fn valid_session(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

#[cfg(test)]
mod tests {
    use super::{Registered, valid_session};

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
}
