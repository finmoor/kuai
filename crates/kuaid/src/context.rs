//! `kuai mcp run kuai.context`：插件给 AI 会话开头加的资料（清单 `[[context]]`）怎么到各家手里。
//!
//! Claude Code 开会话、清空、压缩以后会运行 Kuai 的钩子，写到标准输出的就进它的开头（[`hooked`]）。别家没有这样
//! 的口子，给它们一个 MCP 服务，里面一个工具，说明里叫它干活以前先看一遍，同项目记忆（[`crate::memory::serve`]）。

use fr_core::memory::{Told, Tool};
use fr_core::plugins::{Background, BackgroundAsk, method};
use serde_json::{Value, json};

use crate::cli::client::Client;

/// 服务的编号，和给程序看的名字
pub const SERVICE: &str = "kuai.context";
pub const WIRE: &str = "kuai_context";
const TOOL: &str = "project_background";

/// 握手时说的话。Codex 只留约 250 个字符。
const INSTRUCTIONS: &str = "Background for this project, such as team guidelines. \
    Call project_background once before starting work.";

/// 标准输入输出上说 MCP；`ticket` 是凭条。
pub fn run(ticket: &str) -> i32 {
    let tools = json!([{
        "name": TOOL,
        "description": "Read the background the user's plugins provide for this project, such as team \
            guidelines. Call it once before starting work.",
        "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
        "annotations": { "readOnlyHint": true, "destructiveHint": false, "openWorldHint": false },
    }]);
    crate::memory::serve::talk(WIRE, INSTRUCTIONS, &tools, ticket)
}

/// 会话里的程序用了工具（常驻进程里）。
pub fn told(native: &crate::native::Native, program: &str, cwd: &str, ask: &Tool) -> Option<Told> {
    if ask.name != TOOL {
        return None;
    }
    let text = native
        .background(&BackgroundAsk {
            cwd: cwd.to_string(),
            program: program.to_string(),
            how: String::new(),
        })
        .write();
    Some(Told {
        text: match text.is_empty() {
            true => "There is no background for this project.".into(),
            false => text,
        },
        error: false,
    })
}

/// Claude Code 的 `SessionStart`：要写到标准输出的。接着以前的对话不再给，里面已经有了。
pub fn hooked(client: &mut Client, program: &str, payload: &Value) -> Option<String> {
    let text = |name: &str| payload[name].as_str().unwrap_or_default();
    let how = match text("source") {
        _ if text("hook_event_name") != "SessionStart" => return None,
        "resume" => return None,
        "startup" => "start",
        how => how,
    };
    let ask = BackgroundAsk {
        cwd: text("cwd").to_string(),
        program: program.to_string(),
        how: how.to_string(),
    };
    let found: Background = client.call_as(method::CONTEXT, json!(ask)).ok()?;
    Some(found.write()).filter(|text| !text.is_empty())
}
