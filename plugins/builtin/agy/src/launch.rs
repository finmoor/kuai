//! 启动、恢复的参数表，能选什么。

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use fr_core::agent::{Caps, Command as Slash, Mode, Model};
use fr_core::exec::Tree;
use fr_plugin::proto::{Ctx, LaunchAsk, Plan, Refused, WithPrompt};
use fr_plugin::rpc::RpcError;
use fr_plugin::run::{Output, output};
use fr_plugin::serve::Reply;
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};

use crate::models::{EFFORTS, Models, group, split, split_name};
use crate::{data, re, sessions};

/// 启动时给了它，在哪种模式下都不问
pub const SKIP: &str = "--dangerously-skip-permissions";
/// 统一的权限模式 → 启动参数。「每次询问」没有参数，另写一份只管这一次的设置（[`supervised`]）
const MODES: [(&str, &[&str]); 4] = [
    ("edits", &["--mode", "accept-edits"]),
    ("auto", &["--mode", "auto"]),
    ("plan", &["--mode", "plan"]),
    ("full", &[SKIP]),
];
/// 从启动到能收字最多等多久（毫秒）
const READY_MS: u64 = 60_000;
/// 模型最多问这么久：程序要去服务器上取
const ASK_WAIT: Duration = Duration::from_secs(90);

/// 「/」菜单里列的：在对话里用得上的几个，说明是程序自己写的。
const COMMANDS: [(&str, &str); 9] = [
    ("artifact", "View and review artifacts"),
    (
        "compact",
        "Compact the conversation now (summarize history to free up the context window)",
    ),
    (
        "goal",
        "Run until the specified goal is completely finished",
    ),
    (
        "btw",
        "Ask a side question without interrupting the current task",
    ),
    (
        "boost",
        "Invoke the Boost multi-agent orchestrator for complex tasks",
    ),
    (
        "teamwork",
        "Invoke a team of agents to autonomously tackle large projects",
    ),
    (
        "schedule",
        "Run an instruction on a recurring schedule or as a one-time timer",
    ),
    (
        "learn",
        "Reflect on recent successes or corrections to capture reusable skills or rules",
    ),
    ("context", "Visualize current context usage"),
];

/// 命令里自己写的 `--settings`：直接写着的 JSON，或者一个文件。没写是空的，读不出来是 `None`。
fn own_settings(ctx: &Ctx) -> Option<Map<String, Value>> {
    // 写了几份的，程序只认最后一份
    let mut from = (0..ctx.argv.len()).rev();
    let own = from.find_map(
        |at| match sessions::flag(&ctx.argv[at..], &["--settings"]) {
            "" => None,
            own => Some(own),
        },
    );
    let Some(own) = own else {
        return Some(Map::new());
    };
    let text = match own.trim_start().starts_with('{') {
        true => own.to_string(),
        false => {
            let own = fr_core::clone::expand_home(own, &ctx.home);
            std::fs::read_to_string(Path::new(&ctx.cwd).join(own)).ok()?
        }
    };
    serde_json::from_str(&text).ok()
}

/// 「每次询问」：程序没有这样的参数，用 `--settings` 只给这一次的设置。写成文件，免得引号过不了命令行。命令里自己写的
/// 那份（`own`）并进来：程序只认最后一份。
fn supervised(own: Map<String, Value>) -> Reply<PathBuf> {
    let mut settings = own;
    settings.insert("agentMode".into(), "".into());
    // 平时设成命令不用问的（`always-proceed`），这一次也要问
    let asks = |value: &Value| matches!(value.as_str(), Some("request-review" | "strict"));
    if !settings.get("toolPermission").is_some_and(asks) {
        settings.insert("toolPermission".into(), "request-review".into());
    }
    let text = Value::from(settings).to_string();
    let hash = Sha256::digest(&text);
    let name: String = hash[..4].iter().map(|byte| format!("{byte:02x}")).collect();
    let file = data()
        .unwrap_or_else(std::env::temp_dir)
        .join(format!("supervised-{name}.json"));
    if !std::fs::read(&file).is_ok_and(|now| now == text.as_bytes()) {
        std::fs::write(&file, text)
            .map_err(|err| RpcError::other(format!("{}: {err}", file.display())))?;
    }
    Ok(file)
}

/// 出的是参数表，不是一行命令：在哪种 shell 里怎么加引号是 kuaid 的事。
pub fn plan(ask: &LaunchAsk, resume: bool) -> Reply<Plan> {
    let mut argv = match ask.ctx.argv.is_empty() {
        true => vec!["agy".to_string()],
        false => ask.ctx.argv.clone(),
    };
    let mut refused = Vec::new();
    // 启动时指定不了会话号，里面的进程从外面又看不见：认不出是哪个对话
    if ask.runner.is_some() {
        refused.push(Refused::new(
            "chat",
            "Antigravity CLI 在运行环境中只能以终端方式使用",
            "In a runner, Antigravity CLI can only be used as a terminal",
        ));
    }
    let mut conversation = None;
    if resume {
        let id = ask.reference.as_ref().map_or("", |one| &one.conversation);
        if !sessions::proper(id) {
            return Err(RpcError::new(RpcError::INVALID_PARAMS, "会话号不正确")
                .en("Invalid conversation ID"));
        }
        argv.extend(["--conversation".to_string(), id.to_string()]);
        conversation = Some(id.to_string());
    }
    let text = |option: &str| match ask.options.get(option) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
    };
    let (model, effort, mode) = (text("model"), text("effort"), text("mode"));
    if !model.is_empty() {
        argv.extend(["--model".to_string(), model]);
    }
    if EFFORTS.contains(&&*effort) {
        argv.extend(["--effort".to_string(), effort]);
    } else if !effort.is_empty() {
        let why = "没有这一档思考深度";
        refused.push(Refused::new("effort", why, "Unknown effort level"));
    }
    if mode == "supervised" {
        match own_settings(&ask.ctx) {
            Some(own) => {
                let file = supervised(own)?.to_string_lossy().into_owned();
                argv.extend(["--settings".to_string(), file]);
            }
            None => refused.push(Refused::new(
                "mode",
                "无法读取命令中的 --settings，未能使用「每次询问」",
                "Could not read --settings in the command, so the permission mode was not changed",
            )),
        }
    } else if let Some((_, args)) = MODES.iter().find(|(id, _)| *id == mode) {
        argv.extend(args.iter().map(|arg| arg.to_string()));
    } else if !mode.is_empty() {
        let why = "没有这种权限模式";
        refused.push(Refused::new("mode", why, "Unknown permission mode"));
    }
    for option in ask.options.keys() {
        if !["model", "effort", "mode"].contains(&&**option) && !text(option).is_empty() {
            refused.push(Refused::new(option, "不支持这个选项", "Unsupported option"));
        }
    }
    let mut with_prompt = argv.clone();
    with_prompt.extend(["-i".to_string(), "{prompt}".to_string()]);
    Ok(Plan {
        argv,
        with_prompt: Some(WithPrompt { argv: with_prompt }),
        conversation,
        ready_ms: READY_MS,
        refused,
        ..Plan::default()
    })
}

/// 请 kuaid 问 `command` 能用哪些模型：它用一套空的配置跑，不会带起用户配的 MCP 服务。
pub fn ask_models(command: &str) -> Reply<Output> {
    let other = |err: std::io::Error| RpcError::other(err.to_string());
    // 编进 kuaid 的，自己就是 `kuai` 命令
    let kuai = match std::env::var_os("KUAI_BIN") {
        Some(kuai) => PathBuf::from(kuai),
        None => std::env::current_exe().map_err(other)?,
    };
    let mut cmd = Command::new(kuai);
    cmd.args(["api", "models.list"])
        // 存着的由问的那边管，来问就是要新的
        .arg(json!({ "command": command, "refresh": true }).to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        // CREATE_NO_WINDOW
        cmd.creation_flags(0x0800_0000);
    }
    output(Tree::spawn(&mut cmd).map_err(other)?, ASK_WAIT)
}

/// 能选的模型、思考深度、权限模式。
pub fn caps(ctx: &Ctx, models: &Models, ask: impl Fn(&str) -> Reply<Output>) -> Reply<Caps> {
    let command = match ctx.command.is_empty() {
        true => "agy",
        false => &ctx.command,
    };
    let answer = ask(command)?;
    let listed = if answer.code == Some(0) {
        let answer: Value = serde_json::from_str(&answer.stdout)
            .map_err(|err| RpcError::other(format!("models.list: {err}")))?;
        let listed = group(answer.get("models").unwrap_or(&answer));
        models.learn(&listed);
        listed
    } else if re!(r"(?i)sign in|未登录|not (logged|signed) in").is_match(&answer.stderr) {
        return Err(RpcError::new(RpcError::LOGIN, "请先登录 Antigravity CLI")
            .en("Sign in to Antigravity CLI first"));
    } else {
        // 一时问不到：照上次问到的、内置的
        eprintln!("Could not list models: {}", answer.stderr.trim());
        models.known()
    };
    let config = sessions::config_dir(ctx, &ctx.argv);
    let settings = std::fs::read(sessions::data_dir(&config).join("settings.json")).ok();
    let settings: Value = (settings.and_then(|text| serde_json::from_slice(&text).ok()))
        // 没有设置文件
        .unwrap_or_default();
    let written = |name: &str| settings[name].as_str().unwrap_or_default();
    let flag = |name: &str| sessions::flag(&ctx.argv, &[name]);
    // 命令里写了的照命令，没写的照设置
    let (chosen, chosen_effort) = split(flag("--model"));
    let (name, effort) = split_name(written("model"));
    let effort = match (flag("--effort"), chosen) {
        ("", "") => effort,
        ("", _) => chosen_effort.to_string(),
        (effort, _) => effort.to_string(),
    };
    let mode = (MODES.iter())
        .find(|(_, args)| args.get(1).is_some_and(|value| *value == flag("--mode")))
        .map(|(id, _)| *id);
    let mode = match written("agentMode") {
        _ if ctx.argv.iter().any(|arg| arg == SKIP) => "full",
        _ if mode.is_some() => mode.unwrap_or_default(),
        // 写着空的是每次询问，没写的是自动
        "" if settings["agentMode"].is_string() => "supervised",
        "accept-edits" => "edits",
        "plan" => "plan",
        _ => "auto",
    };
    let models = listed.into_iter().map(|one| {
        let default = match chosen {
            "" => one.name == name,
            chosen => one.id == chosen,
        };
        Model {
            id: one.id,
            name: one.name,
            efforts: one.efforts,
            effort: if default {
                effort.clone()
            } else {
                String::new()
            },
            default,
            ..Model::default()
        }
    });
    Ok(Caps {
        models: models.collect(),
        modes: ["supervised", "edits", "auto", "plan", "full"]
            .map(|id| Mode {
                id: id.into(),
                default: id == mode,
            })
            .into(),
        commands: COMMANDS
            .map(|(name, detail)| Slash {
                name: name.into(),
                detail: detail.into(),
                ..Slash::default()
            })
            .into(),
        // 干活时说的话默认排到这一轮完了，设置里能改成马上插进去
        steer: written("queuedMessages") == "send-immediately",
        ..Caps::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_plugin::proto::Ref;

    fn asked(value: Value) -> LaunchAsk {
        serde_json::from_value(value).unwrap()
    }

    fn refused(plan: &Plan) -> Vec<&str> {
        plan.refused.iter().map(|one| &*one.option).collect()
    }

    #[test]
    fn 启动_恢复的参数表() {
        let options =
            json!({ "model": "gemini-4-neon", "effort": "low", "mode": "edits", "speed": "fast" });
        let made = plan(&asked(json!({ "ctx": {}, "options": options })), false).unwrap();
        let argv = "agy --model gemini-4-neon --effort low --mode accept-edits";
        assert_eq!(made.argv.join(" "), argv);
        let prompt = made.with_prompt.as_ref().unwrap();
        assert_eq!(prompt.argv.join(" "), format!("{argv} -i {{prompt}}"));
        assert_eq!((&made.conversation, refused(&made)), (&None, vec!["speed"]));

        let mut back = asked(json!({ "ctx": { "argv": ["agy", "--sandbox"] },
            "options": { "mode": "full" } }));
        back.reference = Some(Ref {
            conversation: "c1".into(),
            ..Ref::default()
        });
        let made = plan(&back, true).unwrap();
        let argv = "agy --sandbox --conversation c1 --dangerously-skip-permissions";
        assert_eq!(made.argv.join(" "), argv);
        assert_eq!(made.conversation.as_deref(), Some("c1"));

        back.reference.as_mut().unwrap().conversation = "a b".into();
        assert!(plan(&back, true).unwrap_err().is(RpcError::INVALID_PARAMS));

        let odd = json!({ "ctx": {}, "options": { "mode": "x", "effort": "y" },
            "runner": { "key": "k", "cwd": "" } });
        let made = plan(&asked(odd), false).unwrap();
        assert_eq!(refused(&made), ["chat", "effort", "mode"]);
    }

    #[test]
    fn 每次询问_用只管这一次的设置() {
        let ask = asked(json!({ "ctx": {}, "options": { "mode": "supervised" } }));
        let argv = plan(&ask, false).unwrap().argv;
        assert_eq!(argv[..2], ["agy", "--settings"]);
        let written = |file: &str| -> Value {
            serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap()
        };
        let asks = json!({ "agentMode": "", "toolPermission": "request-review" });
        assert_eq!(written(&argv[2]), asks);

        // 命令里自己写了的并进来，文件、直接写着的都行；比「要问」还严的照旧
        let dir = crate::tests::temp("own-settings");
        let own = json!({ "toolPermission": "strict", "model": "x" });
        std::fs::write(dir.join("own.json"), own.to_string()).unwrap();
        let made = |own: &[&str]| {
            let argv = [&["agy"], own].concat();
            let ctx = json!({ "argv": argv, "cwd": dir });
            plan(
                &asked(json!({ "ctx": ctx, "options": { "mode": "supervised" } })),
                false,
            )
            .unwrap()
        };
        let merged = json!({ "agentMode": "", "toolPermission": "strict", "model": "x" });
        for own in [
            &["--settings", "own.json"][..],
            &["--settings={}", "--settings", &own.to_string()],
        ] {
            let argv = made(own).argv;
            assert_eq!(argv[argv.len() - 2], "--settings");
            assert_eq!(written(argv.last().unwrap()), merged, "{own:?}");
        }
        let odd = made(&["--settings", "none.json"]);
        assert_eq!(odd.argv, ["agy", "--settings", "none.json"]);
        assert_eq!(refused(&odd), ["mode"]);
    }

    #[test]
    fn 能选什么_照设置_照命令() {
        let config = crate::tests::temp("caps");
        let dir = config.join("antigravity-cli");
        std::fs::create_dir_all(&dir).unwrap();
        let settings = json!({ "model": "Gemini Helium (High)", "agentMode": "plan",
            "queuedMessages": "send-immediately" });
        std::fs::write(dir.join("settings.json"), settings.to_string()).unwrap();
        let answer = |code: i32, stdout: Value, stderr: &str| {
            let done = Output {
                code: Some(code),
                stdout: stdout.to_string(),
                stderr: stderr.into(),
            };
            move |_: &str| Ok(done.clone())
        };
        let listed = json!({ "models": [
            { "id": "gemini-helium-high", "name": "Gemini Helium (High)" },
            { "id": "gemini-helium-low", "name": "Gemini Helium (Low)" }] });
        let ctx = |more: &[&str]| Ctx {
            argv: [&["agy", "--gemini_dir", &config.to_string_lossy()], more]
                .concat()
                .iter()
                .map(|arg| arg.to_string())
                .collect(),
            ..Ctx::default()
        };
        let models = Models::default();
        let mode = |caps: &Caps| {
            caps.modes
                .iter()
                .find(|mode| mode.default)
                .unwrap()
                .id
                .clone()
        };
        let got = caps(&ctx(&[]), &models, answer(0, listed.clone(), "")).unwrap();
        assert_eq!(
            json!(got.models),
            json!([{ "id": "gemini-helium", "name": "Gemini Helium", "efforts": ["low", "high"],
                "default": true, "effort": "high" }])
        );
        assert_eq!(
            (&*mode(&got), got.steer, got.commands.len()),
            ("plan", true, 9)
        );

        let more = ctx(&["--model=gemini-helium-low", SKIP]);
        let got = caps(&more, &models, answer(0, listed, "")).unwrap();
        assert_eq!((&*got.models[0].effort, &*mode(&got)), ("low", "full"));
        // 一时问不到：照上次问到的，没问到过的是内置的那份
        let failed = answer(1, Value::Null, "timed out");
        let ids = |models: &Models| -> Vec<String> {
            let got = caps(&ctx(&[]), models, &failed).unwrap();
            got.models.into_iter().map(|model| model.id).collect()
        };
        assert_eq!(ids(&models), ["gemini-helium"]);
        assert!(ids(&Models::default()).contains(&"gemini-4-neon".to_string()));
        let login = caps(&ctx(&[]), &models, answer(1, Value::Null, "Please sign in"));
        assert!(login.unwrap_err().is(RpcError::LOGIN));
    }
}
