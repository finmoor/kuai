//! 问一句、答一句（`oneshot`）：`agy -p`，提示词走标准输入。在 1.6.7 上核对过。
//!
//! 它没有不留会话、不加载 MCP 的开关：另给一个配置目录（插件自己的），里面没有用户的 MCP、插件、规则；问完把这次的
//! 会话从里面删掉。登录照平时的那份，工具用规则全拦下。答案边写边出，想的时候没有动静。

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use fr_core::program::Program;
use fr_plugin::oneshot::{BLIND, Said};
use fr_plugin::proto::{Oneshot, OneshotAsk};
use fr_plugin::rpc::RpcError;
use fr_plugin::run::{Launch, Lines};
use fr_plugin::serve::{Reply, cancelled};
use serde_json::{Value, json};

use crate::models::{Models, split_name};
use crate::{PROGRAM, data, records, sessions};

/// 换不掉它的系统提示词，写在问题前面
const LEAD: &str = "Reply with the answer only. Do not use any tools.\n\n";
/// 只管这一次的设置：什么都不让它动
const SETTINGS: &str = r#"{"toolPermission":"strict","permissions":{"deny":["command(*)","read_file(*)","read_file(/)","write_file(*)","read_url(*)","mcp(*)"]}}"#;
/// 配置目录里这几样不是会话的，留着下次用
const KEPT: [&str; 7] = [
    "bin",
    "builtin",
    "cache",
    "updater",
    "installation_id",
    "last_check.timestamp",
    "ask.json",
];

/// 正在问的有几个：都问完了才清。
static ASKING: Mutex<usize> = Mutex::new(0);

/// 在 `own` 里问着；丢掉时把留下的会话清掉。
struct Stay(PathBuf);

impl Stay {
    fn new(own: PathBuf) -> Stay {
        let mut asking = ASKING.lock().unwrap_or_else(|e| e.into_inner());
        // 上次没来得及清的
        if *asking == 0 {
            wipe(&own);
        }
        *asking += 1;
        Stay(own)
    }
}

impl Drop for Stay {
    fn drop(&mut self) {
        let mut asking = ASKING.lock().unwrap_or_else(|e| e.into_inner());
        *asking -= 1;
        // 程序刚退出时文件可能还占着
        for _ in 0..10 {
            if *asking > 0 || wipe(&self.0) {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

/// 只留 [`KEPT`] 和登录；删干净了没有。
fn wipe(own: &Path) -> bool {
    let data = sessions::data_dir(own);
    let Ok(found) = std::fs::read_dir(&data) else {
        return true;
    };
    let login = |name: &str| name.contains("oauth");
    let stuck = (found.flatten())
        .filter(|one| {
            (one.file_name().to_str()).is_none_or(|name| !KEPT.contains(&name) && !login(name))
        })
        .filter(|one| {
            let removed = match one.file_type().is_ok_and(|kind| kind.is_dir()) {
                true => std::fs::remove_dir_all(one.path()),
                false => std::fs::remove_file(one.path()),
            };
            removed.is_err()
        });
    stuck.count() == 0
}

/// 没选模型的照用户的设置；思考深度没选的用低的，不分深度的模型不给。
fn chosen(ask: &OneshotAsk, models: &Models) -> (String, String) {
    let config = sessions::config_dir(&ask.ctx, &ask.ctx.argv);
    let settings = || -> Option<Value> {
        let text = std::fs::read(sessions::data_dir(&config).join("settings.json")).ok()?;
        serde_json::from_slice(&text).ok()
    };
    let known = models.known();
    let model = match ask.model.as_str() {
        "" => {
            let settings = settings().unwrap_or_default();
            let (name, _) = split_name(settings["model"].as_str().unwrap_or_default());
            let found = known.iter().find(|one| one.name == name);
            found.map_or(String::new(), |one| one.id.clone())
        }
        model => model.to_string(),
    };
    let plain = (known.iter()).any(|one| one.id == model && one.efforts.is_empty());
    let effort = match ask.effort.as_str() {
        _ if plain => "",
        "" => "low",
        effort => effort,
    };
    (model, effort.to_string())
}

fn args(own: &Path, model: &str, effort: &str) -> Vec<String> {
    let mut args = vec!["--gemini_dir".to_string(), own.to_string_lossy().into()];
    let settings = own.join("antigravity-cli").join("ask.json");
    args.extend(["--settings".into(), settings.to_string_lossy().into()]);
    for (flag, value) in [("--model", model), ("--effort", effort)] {
        if !value.is_empty() {
            args.extend([flag.to_string(), value.to_string()]);
        }
    }
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    args.extend(
        [
            "--log-file",
            null,
            "--no-server",
            "--disable-slash-commands",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "-p",
            "",
        ]
        .map(String::from),
    );
    args
}

pub fn ask(ask: &OneshotAsk, models: &Models) -> Reply<Oneshot> {
    let other = |err: std::io::Error| RpcError::other(err.to_string());
    let own = data()
        .unwrap_or_else(|| std::env::temp_dir().join("kuai-agy"))
        .join("ask");
    let stay = Stay::new(own.clone());
    let inner = sessions::data_dir(&own);
    std::fs::create_dir_all(&inner).map_err(other)?;
    std::fs::write(inner.join("ask.json"), SETTINGS).map_err(other)?;
    let config = sessions::config_dir(&ask.ctx, &ask.ctx.argv);
    let program = Program::by_id(PROGRAM);
    if let Some(bare) = program.as_ref().and_then(|one| one.setup.bare.as_ref()) {
        bare.link_login(&config, &own).map_err(other)?;
    }
    let (model, effort) = chosen(ask, models);
    let mut lines = Lines::start(&Launch {
        ctx: &ask.ctx,
        args: &args(&own, &model, &effort),
        drop_env: &["ANTIGRAVITY_CONVERSATION_ID"],
        env: &[],
    })
    .map_err(RpcError::other)?;
    let content = format!("{LEAD}{}", ask.prompt);
    let said = json!({ "event": "user", "message": { "role": "user", "content": content } });
    lines.finish(format!("{said}\n"));
    let said = Said::new(&ask.key);
    let result = said.blind(|| {
        lines.follow(BLIND, |value| {
            said.heard(piece(value));
            value["event"] == "result"
        })
    });
    let answer = match &result {
        Some(result) => read(&result["result"], || lines.complaint()),
        None if cancelled() => Err(RpcError::cancelled()),
        None => Err(match lines.silent() {
            err if err.is(RpcError::TIMEOUT) => RpcError::timeout(),
            err => blamed(&err.said()),
        }),
    };
    match result {
        Some(_) => lines.leave_then(move || drop(stay)),
        // 不等了的：先结束它，再清
        None => {
            drop(lines);
            std::thread::spawn(move || drop(stay));
        }
    }
    answer
}

/// 这一行里答案新写出来的一段；别的是空的。
fn piece(value: &Value) -> &str {
    let step = &value["step_update"];
    match step["step_type"].as_str() {
        Some("agent_response") => step["text_delta"].as_str().unwrap_or_default(),
        _ => "",
    }
}

/// 没答成的：照它的原话归类。
fn blamed(said: &str) -> RpcError {
    use fr_plugin::proto::Stop;
    let code = match records::blame(said).1 {
        Stop::Auth => RpcError::LOGIN,
        Stop::Limit => RpcError::LIMIT,
        _ => RpcError::OTHER,
    };
    RpcError::new(code, said)
}

/// 最后那一行：答的，或没答成的原因。`more`：没有答话时它另外说的（想用工具、没让用）。
fn read(result: &Value, more: impl FnOnce() -> String) -> Reply<Oneshot> {
    let text = |name: &str| result[name].as_str().unwrap_or_default().trim();
    let (answer, error) = (text("response"), text("error"));
    match (text("status"), answer, error) {
        ("SUCCESS", answer, _) if !answer.is_empty() => Ok(Oneshot {
            text: answer.into(),
        }),
        (_, _, "") => Err(blamed(&more())),
        (_, _, error) => Err(blamed(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 参数里没有提示词_配置目录是自己的() {
        let args = args(Path::new("/data/ask"), "gemini-4-neon", "low").join(" ");
        assert!(args.starts_with("--gemini_dir /data/ask --settings "));
        assert!(args.contains(" --model gemini-4-neon --effort low "));
        assert!(args.ends_with(" --output-format stream-json -p "));
        let settings: Value = serde_json::from_str(SETTINGS).unwrap();
        let deny = settings["permissions"]["deny"].as_array().unwrap();
        assert!(deny.iter().any(|one| one == "command(*)"));
    }

    #[test]
    fn 不分深度的模型不给深度_没选的用低的() {
        let models = Models::default();
        let ask = |model: &str, effort: &str| {
            let ask = OneshotAsk {
                model: model.into(),
                effort: effort.into(),
                ..OneshotAsk::default()
            };
            chosen(&ask, &models).1
        };
        assert_eq!(ask("gemini-4-neon", ""), "low");
        assert_eq!(ask("gemini-4-neon", "high"), "high");
        assert_eq!(ask("gemini-pro-orchestrator", "high"), "");
    }

    #[test]
    fn 答了的和没答成的() {
        let read = |value: Value| read(&value, || "a tool required permission".into());
        let done = read(json!({ "status": "SUCCESS", "response": "OK\n" }));
        assert_eq!(done.unwrap().text, "OK");
        let empty = read(json!({ "status": "SUCCESS", "response": "" })).unwrap_err();
        assert_eq!(empty.said(), "a tool required permission");
        let login =
            read(json!({ "status": "ERROR", "response": "", "error": "You are not logged in" }));
        assert!(login.unwrap_err().is(RpcError::LOGIN));
        let limit = read(json!({ "status": "ERROR", "error": "model is out of quota until 3pm" }));
        assert!(limit.unwrap_err().is(RpcError::LIMIT));
    }

    #[test]
    fn 问完清掉会话_登录和程序自己的留着() {
        let own = std::env::temp_dir().join(format!("kuai-agy-ask-{}", std::process::id()));
        let data = sessions::data_dir(&own);
        std::fs::create_dir_all(data.join("brain/c1")).unwrap();
        std::fs::create_dir_all(data.join("builtin")).unwrap();
        for name in [
            "conversation_summaries.db",
            "antigravity-oauth-token",
            "installation_id",
        ] {
            std::fs::write(data.join(name), "x").unwrap();
        }
        assert!(wipe(&own));
        let mut left: Vec<String> = std::fs::read_dir(&data)
            .unwrap()
            .map(|one| one.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(
            left,
            ["antigravity-oauth-token", "builtin", "installation_id"]
        );
        let _ = std::fs::remove_dir_all(&own);
    }
}
