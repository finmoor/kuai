//! 问一句、答一句（`oneshot`）：`claude -p`，提示词走标准输入，不留下会话。
//!
//! `--safe-mode` 不读 CLAUDE.md、技能、插件、钩子、MCP、自动记忆，登录和模型照用户的设置；
//! `--tools ""` 一个工具也不给，MCP 再照 [`probe::no_mcp_args`] 关一遍。

use std::time::{Duration, Instant};

use fr_plugin::proto::{Oneshot, OneshotAsk};
use fr_plugin::rpc::RpcError;
use fr_plugin::run::{Launch, Lines};
use fr_plugin::serve::{Reply, cancelled};
use serde_json::Value;

use crate::probe;

/// 比 kuaid 的时限（5 分钟）早一点，好说得出原因
const WAIT: Duration = Duration::from_secs(290);
/// 换掉平时的系统提示词：那份讲怎么用工具改代码，用不上
const SYSTEM: &str = "You answer a single request. Reply with the answer only.";

fn args(model: &str, effort: &str) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--safe-mode",
        "--no-session-persistence",
        "--no-chrome",
        "--tools",
        "",
        "--system-prompt",
        SYSTEM,
    ]
    .map(String::from)
    .to_vec();
    let effort = if effort.is_empty() { "low" } else { effort };
    args.extend(["--effort".into(), effort.to_string()]);
    if !model.is_empty() {
        args.extend(["--model".into(), model.to_string()]);
    }
    args.extend(probe::no_mcp_args());
    args
}

pub fn ask(ask: &OneshotAsk) -> Reply<Oneshot> {
    let mut lines = Lines::start(&Launch {
        ctx: &ask.ctx,
        args: &args(&ask.model, &ask.effort),
        drop_env: &probe::DROP_ENV,
        env: &probe::env(&ask.ctx),
    })
    .map_err(RpcError::other)?;
    lines.finish(ask.prompt.clone());
    // 出错时先有一行 `assistant`，写着是哪一种
    let mut kind = String::new();
    let result = lines.wait(Instant::now() + WAIT, |value| {
        if let Some(error) = value["error"].as_str() {
            kind = error.into();
        }
        value["type"] == "result"
    });
    match result {
        Some(result) => {
            lines.leave();
            read(&result, &kind)
        }
        None if cancelled() => Err(RpcError::cancelled()),
        None => Err(match lines.silent() {
            err if err.is(RpcError::TIMEOUT) => RpcError::timeout(),
            err => err,
        }),
    }
}

/// 最后那一行：答的，或没答成的原因（它的原话）。`kind`：前面说过是哪一种错。
fn read(result: &Value, kind: &str) -> Reply<Oneshot> {
    let text = result["result"].as_str().unwrap_or_default().trim();
    if result["is_error"] != true && result["subtype"] == "success" {
        return Ok(Oneshot { text: text.into() });
    }
    let said = match text {
        "" => (result["errors"].as_array().into_iter().flatten())
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("\n"),
        text => text.to_string(),
    };
    let status = result["api_error_status"].as_u64();
    let code = match kind {
        "authentication_failed" => RpcError::LOGIN,
        "rate_limit" | "billing_error" => RpcError::LIMIT,
        _ if status == Some(401) => RpcError::LOGIN,
        _ if status == Some(429) || crate::records::limited(&said) => RpcError::LIMIT,
        _ => RpcError::OTHER,
    };
    Err(RpcError::new(code, said))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn 参数里没有提示词_工具和_mcp_都关着() {
        let args = args("haiku", "");
        let at = |name: &str| args.iter().position(|arg| arg == name);
        assert_eq!(args[at("--tools").unwrap() + 1], "");
        assert_eq!(args[at("--model").unwrap() + 1], "haiku");
        for name in [
            "--safe-mode",
            "--strict-mcp-config",
            "--no-session-persistence",
        ] {
            assert!(at(name).is_some(), "{name}");
        }
        assert_eq!(args[at("--effort").unwrap() + 1], "low");
        let plain = super::args("", "high");
        assert!(!plain.contains(&"--model".to_string()));
        assert!(plain.windows(2).any(|pair| pair == ["--effort", "high"]));
    }

    #[test]
    fn 答了的和没答成的() {
        let read = |value: Value, kind: &str| read(&value, kind);
        let done =
            json!({"type": "result", "subtype": "success", "is_error": false, "result": " OK\n"});
        assert_eq!(read(done, "").unwrap().text, "OK");
        let limit = json!({"type": "result", "subtype": "success", "is_error": true,
            "result": "You've hit your limit · resets 3pm"});
        let err = read(limit, "").unwrap_err();
        assert!(err.is(RpcError::LIMIT) && err.said().contains("hit your limit"));
        let login = json!({"type": "result", "subtype": "success", "is_error": true,
            "result": "Not logged in · Please run /login"});
        let err = read(login, "authentication_failed").unwrap_err();
        assert!(err.is(RpcError::LOGIN));
        let broken = json!({"type": "result", "subtype": "error_during_execution",
            "is_error": true, "errors": ["model not found"]});
        assert_eq!(read(broken, "").unwrap_err().said(), "model not found");
    }
}
