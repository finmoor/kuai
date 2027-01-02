//! 问一句、答一句（`oneshot`）：`codex exec`，提示词走标准输入，不留下会话。
//!
//! 配置照用户的（模型、自己接的服务都写在那里），只把用不上的逐样关掉。不用 `--ignore-user-config`：
//! 自己接的服务就没了；写到命令行里又会露出密钥。`~/.codex/AGENTS.md` 没有开关，还是会读。
//!
//! 它想完才一次写出来，中间多半没有动静。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use fr_plugin::oneshot::{self, BLIND};
use fr_plugin::proto::{Oneshot, OneshotAsk};
use fr_plugin::rpc::RpcError;
use fr_plugin::run::{Launch, Lines};
use fr_plugin::serve::{Reply, cancelled};
use serde_json::Value;

use crate::config;

/// 不留会话、不看规则，在空目录里跑
const ARGS: [&str; 9] = [
    "exec",
    "--json",
    "--ephemeral",
    "--ignore-rules",
    "--skip-git-repo-check",
    "--color",
    "never",
    "--sandbox",
    "read-only",
];
/// 关掉的：工具、子代理、插件和应用带来的 MCP、钩子、记忆、项目的说明，跑完时通知的程序。认不得的
/// 键 Codex 不管，各个版本都能带
const OFF: [&str; 19] = [
    "features.shell_tool=false",
    "features.unified_exec=false",
    "features.view_image=false",
    "features.image_generation=false",
    "features.multi_agent=false",
    "features.sleep_tool=false",
    "features.goals=false",
    "features.apps=false",
    "features.plugins=false",
    "features.hooks=false",
    "features.memories=false",
    "agents.enabled=false",
    "skills.include_instructions=false",
    "include_apps_instructions=false",
    "include_permissions_instructions=false",
    "include_environment_context=false",
    "web_search=disabled",
    "project_doc_max_bytes=0",
    "notify=[]",
];

fn args(ask: &OneshotAsk, servers: &BTreeSet<String>) -> Vec<String> {
    let mut args: Vec<String> = ARGS.map(String::from).to_vec();
    if !ask.model.is_empty() {
        args.extend(["--model".into(), ask.model.clone()]);
    }
    let effort = match ask.effort.as_str() {
        "" => "low",
        effort => effort,
    };
    let tier = (!ask.tier.is_empty()).then(|| format!("service_tier={}", ask.tier));
    let own = [format!("model_reasoning_effort={effort}")]
        .into_iter()
        .chain(tier);
    let servers = (servers.iter()).map(|name| format!("mcp_servers.{name}.enabled=false"));
    for one in OFF.map(String::from).into_iter().chain(own).chain(servers) {
        args.extend(["-c".into(), one]);
    }
    // 提示词从标准输入读
    args.push("-".into());
    args
}

/// 配置里写的 MCP 服务。读不了的当没有：这样的配置 Codex 自己也起不来。
fn servers(files: &[PathBuf]) -> BTreeSet<String> {
    let names = |file: &PathBuf| -> Option<Vec<String>> {
        let config: toml::Table = std::fs::read_to_string(file).ok()?.parse().ok()?;
        Some(
            config
                .get("mcp_servers")?
                .as_table()?
                .keys()
                .cloned()
                .collect(),
        )
    };
    (files.iter().filter_map(names).flatten())
        // Codex 只认这样的名字
        .filter(|name| {
            name.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
        })
        .collect()
}

/// 用户的，和整台主机的。
fn files(home: &Path) -> Vec<PathBuf> {
    let system = match cfg!(windows) {
        true => (std::env::var_os("ProgramData"))
            .map(|dir| Path::new(&dir).join("OpenAI").join("Codex")),
        false => Some("/etc/codex".into()),
    };
    (system.into_iter())
        .chain([home.to_path_buf()])
        .map(|dir| dir.join("config.toml"))
        .collect()
}

pub fn ask(ask: &OneshotAsk) -> Reply<Oneshot> {
    let servers = servers(&files(&config::dir(&ask.ctx)));
    let mut lines = Lines::start(&Launch {
        ctx: &ask.ctx,
        args: &args(ask, &servers),
        drop_env: &[],
        env: &[],
    })
    .map_err(RpcError::other)?;
    lines.finish(ask.prompt.clone());
    let mut said = Said::default();
    let done = oneshot::Said::new(&ask.key).blind(|| lines.follow(BLIND, |event| said.take(event)));
    match said.failed.or(done.is_none().then(String::new)) {
        None => {
            lines.leave();
            Ok(Oneshot {
                text: said.text.trim().into(),
            })
        }
        Some(_) if cancelled() => Err(RpcError::cancelled()),
        Some(why) => {
            let why = [why, said.error].into_iter().find(|text| !text.is_empty());
            Err(match why {
                Some(why) => refused(&why),
                None if done.is_some() => refused(&lines.complaint()),
                None => match lines.silent() {
                    err if err.is(RpcError::TIMEOUT) => RpcError::timeout(),
                    err => refused(&err.said()),
                },
            })
        }
    }
}

/// 各行 JSON 里要的。
#[derive(Default)]
struct Said {
    text: String,
    /// 路上报的错（多半在重试）
    error: String,
    failed: Option<String>,
}

impl Said {
    /// 收下一行；回真的是说完了。
    fn take(&mut self, event: &Value) -> bool {
        let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
        match event["type"].as_str() {
            Some("item.completed") if event["item"]["type"] == "agent_message" => {
                self.text = text(&event["item"]["text"]);
            }
            Some("error") => self.error = text(&event["message"]),
            Some("turn.failed") => {
                self.failed = Some(text(&event["error"]["message"]));
                return true;
            }
            Some("turn.completed") => return true,
            _ => {}
        }
        false
    }
}

/// 它的原话；没登录、到了用量上限的分出来。
fn refused(why: &str) -> RpcError {
    // 出错的常常是一整段 JSON：`{"error": {"message": …}}`
    let inner = (serde_json::from_str::<Value>(why).ok())
        .and_then(|value| Some(value["error"]["message"].as_str()?.to_string()));
    let why = inner.unwrap_or_else(|| why.to_string());
    let code = match why.contains("401 Unauthorized") || why.contains("Not logged in") {
        true => RpcError::LOGIN,
        false if crate::records::limited(&why) => RpcError::LIMIT,
        false => RpcError::OTHER,
    };
    RpcError::new(code, why)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn 配置里的_mcp_逐个关掉() {
        let dir = crate::locate::tests::temp("oneshot");
        let write = |name: &str, text: &str| {
            let file = dir.join(name);
            std::fs::write(&file, text).unwrap();
            file
        };
        let own = write(
            "own.toml",
            "model = \"m\"\n[mcp_servers.docs]\ncommand = \"docs\"\n[mcp_servers.\"a b\"]\nurl = \"x\"\n",
        );
        let host = write("host.toml", "[mcp_servers]\nweb_1 = { url = \"y\" }\n");
        let broken = write("broken.toml", "[mcp_servers");
        let found = servers(&[own, host, broken, dir.join("none.toml")]);
        assert_eq!(found, ["docs", "web_1"].map(String::from).into());
        let ask = |effort: &str, tier: &str| OneshotAsk {
            model: "gpt".into(),
            effort: effort.into(),
            tier: tier.into(),
            ..OneshotAsk::default()
        };
        let deep = args(&ask("high", "priority"), &found);
        for one in ["model_reasoning_effort=high", "service_tier=priority"] {
            assert!(deep.windows(2).any(|pair| pair == ["-c", one]), "{one}");
        }
        let args = args(&ask("", ""), &found);
        assert!(!args.iter().any(|arg| arg.starts_with("service_tier")));
        assert_eq!(
            (args[0].as_str(), args.last().unwrap().as_str()),
            ("exec", "-")
        );
        for one in [
            "model_reasoning_effort=low",
            "mcp_servers.docs.enabled=false",
            "mcp_servers.web_1.enabled=false",
        ] {
            assert!(args.windows(2).any(|pair| pair == ["-c", one]), "{one}");
        }
        assert!(args.windows(2).any(|pair| pair == ["--model", "gpt"]));
    }

    #[test]
    fn 答了的和没答成的() {
        let feed = |events: &[Value]| {
            let mut said = Said::default();
            let done = events.iter().any(|event| said.take(event));
            (done, said)
        };
        let (done, said) = feed(&[
            json!({"type": "thread.started", "thread_id": "t"}),
            json!({"type": "item.completed", "item": {"type": "reasoning", "text": "想"}}),
            json!({"type": "item.completed", "item": {"type": "agent_message", "text": "OK"}}),
            json!({"type": "turn.completed", "usage": {}}),
        ]);
        assert!(done && said.text == "OK" && said.failed.is_none());
        let (done, said) = feed(&[
            json!({"type": "error", "message": "Reconnecting... 1/5"}),
            json!({"type": "turn.failed", "error": {"message": "You've hit your usage limit."}}),
        ]);
        assert!(done);
        assert_eq!(said.failed.as_deref(), Some("You've hit your usage limit."));

        let login =
            "unexpected status 401 Unauthorized: Missing bearer or basic authentication in header";
        assert!(refused(login).is(RpcError::LOGIN));
        assert!(refused("You've hit your usage limit.").is(RpcError::LIMIT));
        let inner = refused(
            r#"{"type":"error","status":400,"error":{"message":"The model is not supported"}}"#,
        );
        assert_eq!(inner.said(), "The model is not supported");
    }
}
