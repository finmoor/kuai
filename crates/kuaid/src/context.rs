//! `kuai mcp run kuai.context`：插件给 AI 会话开头加的资料（清单 `[[context]]`）、会话所在项目的说明
//! （[`fr_core::folders`]）怎么到各家手里。
//!
//! Claude Code 开会话、清空、压缩以后会运行 Kuai 的钩子，写到标准输出的就进它的开头（[`hooked`]）。别家没有这样
//! 的口子，给它们一个 MCP 服务，里面一个工具，说明里叫它干活以前先看一遍，同项目记忆（[`crate::memory::serve`]）。
//! 项目的说明多半有更直接的给法，见 [`crate::mcp::launch`]。

use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::Path;

use fr_core::memory::{Told, Tool};
use fr_core::plugins::{Background, BackgroundAsk, method};
use serde_json::{Value, json};

use crate::cli::client::Client;

/// 服务的编号，和给程序看的名字
pub const SERVICE: &str = "kuai.context";
pub const WIRE: &str = "kuai_context";
const TOOL: &str = "project_background";

/// 握手时说的话。Codex 只留约 250 个字符。
const INSTRUCTIONS: &str = "Background for this project, such as its folders and team guidelines. \
    Call project_background once before starting work.";
/// 认对话里有没有给过说明时，最多看记录末尾这么多字节
const TAIL: u64 = 32 * 1024 * 1024;

/// 标准输入输出上说 MCP；`ticket` 是凭条。
pub fn run(ticket: &str) -> i32 {
    let tools = json!([{
        "name": TOOL,
        "description": "Read the background for this project, such as the folders it spans and team \
            guidelines. Call it once before starting work, and again after the conversation has \
            been summarized.",
        "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
        "annotations": { "readOnlyHint": true, "destructiveHint": false, "openWorldHint": false },
    }]);
    crate::memory::serve::talk(WIRE, INSTRUCTIONS, &tools, ticket)
}

/// 会话里的程序用了工具（常驻进程里）。`note`：会话所在项目的说明，没有的是空的。
pub fn told(
    native: &crate::native::Native,
    program: &str,
    cwd: &str,
    ask: &Tool,
    note: impl FnOnce() -> String,
) -> Option<Told> {
    if ask.name != TOOL {
        return None;
    }
    let ask = BackgroundAsk {
        cwd: cwd.to_string(),
        program: program.to_string(),
        ..BackgroundAsk::default()
    };
    let text = joined(&note(), &native.background(&ask).write());
    Some(Told {
        text: match text.is_empty() {
            true => "There is no background for this project.".into(),
            false => text,
        },
        error: false,
    })
}

fn joined(note: &str, background: &str) -> String {
    let all = [note, background].into_iter().filter(|one| !one.is_empty());
    all.collect::<Vec<_>>().join("\n\n")
}

/// 这个钩子来取要加进对话的话，不报状态。
pub fn asks(payload: &Value) -> bool {
    payload["hook_event_name"] == "SubagentStart"
}

/// Claude Code 在终端 `term` 里运行的钩子：要写到标准输出的。
///
/// - 开会话、清空、压缩以后（`SessionStart`）：项目的说明、插件的资料。接着以前的对话，里面已经有了；项目后来改过的、以前
///   没给过的，补上说明。
/// - 开子代理（`SubagentStart`）：它看不到对话的开头，给项目的说明。这件事只认 JSON。
pub fn hooked(client: &mut Client, program: &str, term: &str, payload: &Value) -> Option<String> {
    let text = |name: &str| payload[name].as_str().unwrap_or_default();
    let how = match (text("hook_event_name"), text("source")) {
        ("SubagentStart", _) => "subagent",
        ("SessionStart", "startup") => "start",
        ("SessionStart", how) => how,
        _ => return None,
    };
    let ask = BackgroundAsk {
        cwd: text("cwd").to_string(),
        program: program.to_string(),
        how: how.to_string(),
        term: term.to_string(),
    };
    let found: Background = client.call_as(method::CONTEXT, json!(ask)).ok()?;
    if how == "resume" && knows(Path::new(text("transcript_path")), &found.project) {
        return None;
    }
    let said = joined(&found.project, &found.write());
    match how {
        _ if said.is_empty() => None,
        "subagent" => Some(
            json!({ "hookSpecificOutput": {
                "hookEventName": "SubagentStart",
                "additionalContext": said,
            } })
            .to_string(),
        ),
        _ => Some(said),
    }
}

/// 对话的记录 `transcript` 里最近给的就是这份说明，给过以后没有压缩过。
fn knows(transcript: &Path, note: &str) -> bool {
    let tail = || -> std::io::Result<Vec<u8>> {
        let mut file = std::fs::File::open(transcript)?;
        let size = file.metadata()?.len();
        file.seek(SeekFrom::Start(size.saturating_sub(TAIL)))?;
        let mut bytes = Vec::new();
        file.take(TAIL).read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    let Ok(tail) = tail() else {
        return false;
    };
    let tail = String::from_utf8_lossy(&tail);
    // 记录里是 JSON 的写法
    let written = |text: &str| json!(text).to_string().trim_matches('"').to_string();
    let Some(at) = tail.rfind(&written(note)) else {
        return false;
    };
    let later = |mark: &str| tail.rfind(mark).is_some_and(|other| other > at);
    !later(&written("<project name=\"")) && !later(r#""subtype":"compact_boundary""#)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 接着的对话里给过就不再给_改过了_压缩过的再给() {
        let file = std::env::temp_dir().join(format!("kuai-knows-{}.jsonl", std::process::id()));
        let note = "<project name=\"Mochi\">\n- a (Git): D:/a. 需求\n</project>";
        let told = |note: &str| json!({ "attachment": { "stdout": note } }).to_string();
        let knows = |lines: &[String]| {
            std::fs::write(&file, lines.join("\n")).unwrap();
            super::knows(&file, note)
        };
        let other = || r#"{"type":"user","message":"hi"}"#.to_string();
        assert!(knows(&[told(note), other()]));
        assert!(!knows(&[other()]), "以前没给过");
        assert!(!knows(&[told(note), told(&note.replace("D:/a", "D:/b"))]));
        let packed = || r#"{"type":"system","subtype":"compact_boundary"}"#.to_string();
        assert!(!knows(&[told(note), packed()]));
        assert!(knows(&[told(note), packed(), told(note)]));
        let _ = std::fs::remove_file(&file);
        assert!(!super::knows(&file, note), "读不到记录的照给");
    }
}
