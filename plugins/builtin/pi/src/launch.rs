//! 启动、恢复的参数表；问一句（`oneshot`）；能选什么。

use std::io::Write as _;
use std::time::Duration;

use fr_core::agent::{Caps, Model};
use fr_core::worktree::same_path;
use fr_plugin::oneshot::{BLIND, Said};
use fr_plugin::proto::{
    Ctx, EnvPlan, LaunchAsk, Mount, Oneshot, OneshotAsk, Plan, Refused, WithPrompt,
};
use fr_plugin::rpc::RpcError;
use fr_plugin::run::{Launch, Lines, Output, output, spawn};
use fr_plugin::serve::{Reply, cancelled};
use serde_json::Value;

use crate::sessions::{agent_dir, flag, moved_to, referred, settings};
use crate::{commands, lost, re, sessions};

const EFFORTS: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];
/// 从启动到能收字最多等多久（毫秒）
const READY_MS: u64 = 60_000;
/// 问模型最多等多久：它自己最多等网络 15 秒
const MODELS_WAIT: Duration = Duration::from_secs(60);
/// 问版本最多等多久
const VERSION_WAIT: Duration = Duration::from_secs(20);
/// 问一句时关掉的：会话、工具、MCP、扩展、技能、模板、主题、说明文件、项目里的设置。输出一行一条事件，答案边写边出
const BARE: [&str; 14] = [
    "-p",
    "--mode",
    "json",
    "--no-session",
    "--no-tools",
    "--no-mcp",
    "--no-extensions",
    "--no-skills",
    "--no-prompt-templates",
    "--no-themes",
    "--no-context-files",
    "--no-approve",
    "--system-prompt",
    "You answer a single request. Reply with the answer only.",
];

/// 新的会话号，写成 UUID 的样子。
fn fresh() -> String {
    let token = fr_core::askpass::random_token();
    let part = |from: usize, to: usize| &token[from..to];
    format!(
        "{}-{}-4{}-8{}-{}",
        part(0, 8),
        part(8, 12),
        part(13, 16),
        part(17, 20),
        part(20, 32)
    )
}

/// 出的是参数表，不是一行命令：在哪种 shell 里怎么加引号是 kuaid 的事。
pub fn plan(ask: &LaunchAsk, resume: bool) -> Reply<Plan> {
    let mut argv = match ask.ctx.argv.is_empty() {
        true => vec!["pi".to_string()],
        false => ask.ctx.argv.clone(),
    };
    let mut env = EnvPlan::default();
    let mut conversation = None;
    if resume {
        let reference = ask.reference.as_ref();
        let file = referred(reference).ok_or_else(lost)?;
        argv.extend(["--session".to_string(), file.to_string_lossy().into()]);
        conversation = reference.map(|one| one.conversation.clone());
        // 回到当初的配置目录（哪个账号）
        let own = reference.map_or("", |one| &one.origin.config_dir);
        if !own.is_empty() && !same_path(own, &agent_dir(&ask.ctx).to_string_lossy()) {
            env.set.insert("PI_CODING_AGENT_DIR".into(), own.into());
        }
    } else if ask.conversation.is_some() || ask.runner.is_none() {
        // 会话号自己定：说第一句话之前 pi 不写记录文件，定了号才认得出是哪次运行。在运行环境里而没给号的，命令里
        // 已经写着接哪个对话
        let id = ask.conversation.clone().unwrap_or_else(fresh);
        argv.extend(["--session-id".to_string(), id.clone()]);
        conversation = Some(id);
    }
    let mut refused = Vec::new();
    for (option, value) in &ask.options {
        let text = value.as_str().unwrap_or_default();
        let mut refuse = |why: &str, why_en: &str| refused.push(Refused::new(option, why, why_en));
        match &**option {
            _ if value.is_null() || value == "" => {}
            "model" => argv.extend(["--model".to_string(), text.into()]),
            "effort" if EFFORTS.contains(&text) => {
                argv.extend(["--thinking".to_string(), text.into()]);
            }
            "effort" => refuse("没有这一档思考深度", "Unknown effort level"),
            "mode" => refuse("pi 没有权限模式", "pi has no permission modes"),
            _ => refuse("不支持这个选项", "Unsupported option"),
        }
    }
    let mut with_prompt = argv.clone();
    with_prompt.extend(["--".to_string(), "{prompt}".to_string()]);
    Ok(Plan {
        mounts: match ask.runner {
            Some(_) => mounts(&ask.ctx),
            None => Vec::new(),
        },
        argv,
        with_prompt: Some(WithPrompt { argv: with_prompt }),
        env,
        conversation,
        ready_ms: READY_MS,
        refused,
    })
}

/// 带进运行环境的：配置目录（登录、设置、会话），和另放在别处的会话目录。
fn mounts(ctx: &Ctx) -> Vec<Mount> {
    let dirs = [Some(agent_dir(ctx)), moved_to(ctx)].into_iter().flatten();
    dirs.map(|dir| {
        let _ = std::fs::create_dir_all(&dir);
        Mount::rw("config", dir.to_string_lossy())
    })
    .collect()
}

/// 起 pi 跑一次：`input` 写进标准输入。
fn run(ctx: &Ctx, args: &[String], input: String, wait: Duration) -> Reply<Output> {
    let launch = Launch {
        ctx,
        args,
        drop_env: &[],
        env: &[],
    };
    let (tree, mut pipes) = spawn(&launch).map_err(RpcError::other)?;
    if let Some(mut stdin) = pipes.stdin.take() {
        // 另起线程写：它一时不读也不卡在这里。写不进去的是它先退出了，原因在它说的话里
        std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    }
    output((tree, pipes), wait)
}

/// 问一句、答一句。提示词从标准输入给。在 1.12.0 上核对过。
pub fn oneshot(ask: OneshotAsk) -> Reply<Oneshot> {
    let mut args: Vec<String> = BARE.map(String::from).into();
    let effort = match EFFORTS.contains(&ask.effort.as_str()) {
        true => ask.effort,
        false => "low".to_string(),
    };
    args.extend(["--thinking".to_string(), effort]);
    if !ask.model.is_empty() {
        args.extend(["--model".to_string(), ask.model]);
    }
    let mut lines = Lines::start(&Launch {
        ctx: &ask.ctx,
        args: &args,
        drop_env: &[],
        env: &[],
    })
    .map_err(RpcError::other)?;
    lines.finish(ask.prompt);
    let (said, mut told) = (Said::new(&ask.key), Told::default());
    // 有的模型想的时候没有动静
    let done = said.blind(|| {
        lines.follow(BLIND, |event| {
            said.heard(piece(event));
            told.take(event)
        })
    });
    match told.0 {
        _ if done.is_none() && cancelled() => Err(RpcError::cancelled()),
        Some(answer) => {
            lines.leave();
            answer.map(|text| Oneshot { text })
        }
        // 没登录这些是还没开始就退出的，写在标准错误输出里
        None => Err(match lines.silent() {
            err if err.is(RpcError::TIMEOUT) => RpcError::timeout(),
            _ => refused(&lines.errors()),
        }),
    }
}

/// 这一行里答案新写出来的一段；别的是空的。
fn piece(event: &Value) -> &str {
    let piece = &event["assistantMessageEvent"];
    match piece["type"].as_str() {
        Some("text_delta") => piece["delta"].as_str().unwrap_or_default(),
        _ => "",
    }
}

/// 它最后答的，或没答成的原因；出了错它自己会再试，照后面的。
#[derive(Default)]
struct Told(Option<Reply<String>>);

impl Told {
    /// 收下一行；回真的是做完了。
    fn take(&mut self, event: &Value) -> bool {
        let message = &event["message"];
        if event["type"] == "message_end" && message["role"] == "assistant" {
            let why = message["errorMessage"].as_str().unwrap_or_default();
            self.0 = Some(match message["stopReason"].as_str() {
                Some("error" | "aborted") => Err(refused(why)),
                Some("length") => Err(RpcError::other("回答过长，已被截断")
                    .en("The answer was cut off: the model reached its output limit")),
                _ => {
                    let text = (message["content"].as_array().into_iter().flatten())
                        .filter(|part| part["type"] == "text")
                        .filter_map(|part| part["text"].as_str());
                    Ok(text.collect::<Vec<_>>().join("\n").trim().to_string())
                }
            });
        }
        event["type"] == "agent_settled"
    }
}

/// 它的原话；没登录、到了用量上限的分出来。
fn refused(said: &str) -> RpcError {
    let code = if re!(r"No API key|No models available").is_match(said) {
        RpcError::LOGIN
    } else if re!(r"(?i)usage limit|rate limit|quota").is_match(said) {
        RpcError::LIMIT
    } else {
        RpcError::OTHER
    };
    RpcError::new(code, said.trim().lines().next().unwrap_or_default())
}

/// 能选的模型、思考深度：各套配置登录的不一样。
pub fn caps(ctx: &Ctx) -> Reply<Caps> {
    listed(
        ctx,
        run(ctx, &["--list-models".into()], String::new(), MODELS_WAIT)?,
    )
}

fn listed(ctx: &Ctx, done: Output) -> Reply<Caps> {
    let project = commands::project(ctx);
    // 项目里的设置盖过配置目录里的
    let mut settings = settings(&agent_dir(ctx));
    if let Some(dir) = project
        && let (Some(all), Value::Object(own)) = (
            settings.as_object_mut(),
            sessions::settings(&dir.join(".pi")),
        )
    {
        all.extend(own);
    }
    let argv = match ctx.argv.is_empty() {
        true => fr_core::task::words(&ctx.command),
        false => ctx.argv.clone(),
    };
    let models = models(&done.stdout, &settings, &argv);
    let said = done.stderr.trim();
    if models.is_empty() {
        return Err(match said.lines().last() {
            Some(line) if done.code != Some(0) => RpcError::other(line),
            _ => RpcError::new(RpcError::LOGIN, "pi 没有可用的模型，请先登录")
                .en("pi has no models available. Log in first"),
        });
    }
    let skills = settings["enableSkillCommands"] != false;
    Ok(Caps {
        models,
        commands: commands::all(ctx, project, skills),
        // 干活时发的话排着，这一步做完交给模型
        steer: true,
        ..Caps::default()
    })
}

/// `pi --list-models` 打印的表里的各个模型。一个也没有时它打印的是一段说明，不是表：回空的。默认用哪个，命令里写了
/// 的照命令，没写的照设置。
fn models(text: &str, settings: &Value, argv: &[String]) -> Vec<Model> {
    let written = |name: &str| settings[name].as_str().unwrap_or_default();
    // 模型后面可以接着写思考深度：`acme/big:high`
    let chosen = flag(argv, &["--model"]);
    let (chosen, suffix) = (chosen.rsplit_once(':'))
        .filter(|(_, effort)| EFFORTS.contains(effort))
        .unwrap_or((chosen, ""));
    let thinking = [flag(argv, &["--thinking"]), suffix];
    let thinking = thinking.into_iter().find(|effort| !effort.is_empty());
    let default = |provider: &str, model: &str| match chosen {
        "" => provider == written("defaultProvider") && model == written("defaultModel"),
        chosen => {
            let one = flag(argv, &["--provider"]);
            chosen.eq_ignore_ascii_case(&format!("{provider}/{model}"))
                || chosen.eq_ignore_ascii_case(model)
                    && (one.is_empty() || one.eq_ignore_ascii_case(provider))
        }
    };
    let mut rows = text.lines().map(|line| line.split_whitespace().collect());
    let head = |row: &Vec<&str>| row.starts_with(&["provider", "model"]);
    if !rows.by_ref().any(|row| head(&row)) {
        return Vec::new();
    }
    let rows = rows.filter(|row: &Vec<&str>| row.len() >= 5);
    rows.map(|row| {
        let (provider, model, context) = (row[0], row[1], row[2]);
        let id = format!("{provider}/{model}");
        let deep = row[4] == "yes";
        let effort = (thinking.or_else(|| settings["modelThinkingLevels"][&id].as_str()))
            .unwrap_or(written("defaultThinkingLevel"));
        Model {
            name: model.into(),
            detail: format!("{provider} · {context}"),
            efforts: match deep {
                true => EFFORTS.map(String::from).into(),
                false => Vec::new(),
            },
            effort: if deep { effort.into() } else { String::new() },
            default: default(provider, model),
            id,
            ..Model::default()
        }
    })
    .collect()
}

/// 版本号：`pi --version` 只打印它。
pub fn version(ctx: &Ctx) -> Option<String> {
    let said = run(ctx, &["--version".into()], String::new(), VERSION_WAIT).ok()?;
    let found = re!(r"\d+\.\d+\.\d+").find(&said.stdout)?;
    Some(found.as_str().into())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::tests::{ran, temp};

    const TABLE: &str = "provider  model  context  max-out  thinking  images\nacme      big    200K     32K      yes       no    \nacme      small  8K       4K       no        no    \n";

    fn words(command: &str) -> Vec<String> {
        command.split(' ').map(str::to_string).collect()
    }

    #[test]
    fn 模型列表_只认表里的行_默认的照命令_照设置() {
        let settings = json!({ "defaultProvider": "acme", "defaultModel": "small",
            "defaultThinkingLevel": "low" });
        let listed = |settings: &Value, command: &str| -> Vec<(String, String, bool)> {
            let models = models(TABLE, settings, &words(command)).into_iter();
            models
                .map(|one| (one.id, one.effort, one.default))
                .collect()
        };
        let row = |id: &str, effort: &str, default| (id.to_string(), effort.to_string(), default);
        let got = listed(&settings, "pi");
        assert_eq!(
            got,
            [row("acme/big", "low", false), row("acme/small", "", true)]
        );
        let one = &models(TABLE, &settings, &[])[0];
        assert_eq!(
            (&*one.name, &*one.detail, one.efforts.len()),
            ("big", "acme · 200K", 7)
        );
        // 各个模型另记着的思考深度
        let mut own = settings.clone();
        own["modelThinkingLevels"] = json!({ "acme/big": "xhigh" });
        assert_eq!(listed(&own, "pi")[0].1, "xhigh");
        // 命令里写了的在前
        for command in [
            "pi --model acme/big:high",
            "pi --model BIG --thinking high",
            "pi --provider acme --model big --thinking high",
        ] {
            let got = listed(&own, command);
            let want = [row("acme/big", "high", true), row("acme/small", "", false)];
            assert_eq!(got, want, "{command}");
        }
        assert!(!listed(&own, "pi --provider other --model big")[0].2);
        let help = "No models available. Use /login or set an API key. See:\n  /opt/my tools/pi/docs/providers.md\n  /opt/my tools/pi/docs/models.md\n";
        assert!(models(help, &settings, &[]).is_empty());
        assert!(models("", &settings, &[]).is_empty());
    }

    #[test]
    fn 能选什么_没有模型的是没登录_起不来的照它说的() {
        let config = temp("caps");
        let ctx = Ctx {
            env: [(
                "PI_CODING_AGENT_DIR".into(),
                config.to_string_lossy().into(),
            )]
            .into(),
            command: "pi --model small".into(),
            ..Ctx::default()
        };
        let got = listed(&ctx, ran(0, TABLE, "")).unwrap();
        assert!(got.steer && got.modes.is_empty() && got.models[1].default);
        assert!(got.commands.iter().any(|one| one.name == "compact"));
        let none = listed(&ctx, ran(0, "No models available.\n", "")).unwrap_err();
        assert!(none.is(RpcError::LOGIN));
        let broken = listed(&ctx, ran(1, "", "at x\nError: bad settings\n")).unwrap_err();
        assert_eq!(broken.said(), "Error: bad settings");
    }

    #[test]
    fn 问一句_答的_没答成的归类() {
        let end = |reason: &str, why: &str, text: &str| {
            let content =
                json!([{ "type": "thinking", "thinking": "想" }, { "type": "text", "text": text }]);
            json!({ "type": "message_end", "message": { "role": "assistant", "content": content,
                "stopReason": reason, "errorMessage": why } })
        };
        let user = json!({ "type": "message_end", "message": { "role": "user", "content": [] } });
        let settled = json!({ "type": "agent_settled", "aborted": false });
        let feed = |events: &[&Value]| {
            let mut told = Told::default();
            let done = events.iter().any(|event| told.take(event));
            (done, told.0)
        };
        // 出过错、自己又试成了的照后面的
        let failed = end("error", "overloaded", "");
        let (done, got) = feed(&[&user, &failed, &end("stop", "", " 好\n"), &settled]);
        assert!(done && got.unwrap().unwrap() == "好");
        assert!(matches!(feed(&[&user]), (false, None)));
        let (_, got) = feed(&[
            &end("error", "429: {\"message\":\"usage limit\"}", ""),
            &settled,
        ]);
        assert!(got.unwrap().unwrap_err().is(RpcError::LIMIT));
        let (_, got) = feed(&[&end("length", "", "半句")]);
        assert!(got.unwrap().unwrap_err().said().contains("截断"));
        let login = refused("No API key found for acme.\nUse /login");
        assert!(login.is(RpcError::LOGIN) && login.said() == "No API key found for acme.");
        assert!(refused("boom").is(RpcError::OTHER) && refused("").said().is_empty());

        let update =
            |piece: Value| json!({ "type": "message_update", "assistantMessageEvent": piece });
        let wrote = update(json!({ "type": "text_delta", "delta": "[{" }));
        let thought = update(json!({ "type": "thinking_delta", "delta": "想" }));
        assert_eq!((piece(&wrote), piece(&thought)), ("[{", ""));
    }
}
