//! 启动、恢复的参数表。出的是参数表，不是一行命令：在哪种 shell 里怎么加引号是 kuaid 的事。
//!
//! 0.179 上核对过的：
//!
//! - `-a` 只有 `on-request`、`never`；`approval_policy = "untrusted"` 不认了（报错退出）。
//! - 问不问人还看 `approvals_reviewer`：配置里写了自动审阅的，不带 `-c approvals_reviewer=user` 就不
//!   来问人。`-c` 提示已弃用，但没有顶替它的参数，还管用。
//! - 思考深度、速度档没有专门的参数，用 `-c model_reasoning_effort=`、`-c service_tier=`。
//! - 会话号是它自己起的，启动时指定不了。

use std::path::Path;

use fr_core::claude_code::valid_session;
use fr_plugin::proto::{EnvPlan, LaunchAsk, Mount, Plan, Ref, Refused, WithPrompt};
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::Reply;
use serde_json::Value;

/// 启动时不问要不要更新：那一问挡在输入框前面，第一句话交不进去。
const NO_UPDATE: &str = "check_for_update_on_startup=false";

/// 统一的五个模式 → Codex 的参数。启动时指定不了的是 None。
fn mode_args(mode: &str) -> Option<&'static [&'static str]> {
    Some(match mode {
        "supervised" => &[
            "-s",
            "read-only",
            "-a",
            "on-request",
            "-c",
            "approvals_reviewer=user",
        ],
        "edits" => &[
            "-s",
            "workspace-write",
            "-a",
            "on-request",
            "-c",
            "approvals_reviewer=user",
        ],
        "auto" => &["--approve-for-me"],
        "full" => &["--dangerously-bypass-approvals-and-sandbox"],
        _ => return None,
    })
}

/// 记录里写的批准方式（`turn_context`、`thread_settings_applied`）→ 统一的五个。对不上的是 None。
pub fn unified_mode(settings: &Value) -> Option<&'static str> {
    if settings["collaboration_mode"]["mode"] == "plan" {
        return Some("plan");
    }
    let sandbox = settings["sandbox_policy"]["type"].as_str();
    let policy = settings["approval_policy"].as_str()?;
    let by_user = settings["approvals_reviewer"].as_str()? == "user";
    Some(match (policy, by_user, sandbox) {
        ("never", _, Some("danger-full-access")) => "full",
        ("on-request", true, Some("read-only")) => "supervised",
        ("on-request", true, Some("workspace-write")) => "edits",
        ("on-request", false, Some("workspace-write")) => "auto",
        _ => return None,
    })
}

pub fn plan(ask: &LaunchAsk, resume: Option<&Ref>) -> Reply<Plan> {
    // 进不进备用屏照预设里写的（kuaid 把这里给的参数接在预设的命令后面）
    let mut argv = match ask.ctx.argv.is_empty() {
        true => vec!["codex".to_string()],
        false => ask.ctx.argv.clone(),
    };
    let mut env = EnvPlan::default();
    let conversation = match resume {
        Some(reference) => {
            if !valid_session(&reference.conversation) {
                return Err(RpcError::bad_params("会话号不对").en("Invalid conversation ID"));
            }
            argv.extend(["resume".to_string(), reference.conversation.clone()]);
            // 回到当初的目录（哪个账号）
            let dir = &reference.origin.config_dir;
            let default = Path::new(&fr_core::dir::home()).join(".codex");
            if !dir.is_empty() && Path::new(dir) != default {
                env.set.insert("CODEX_HOME".into(), dir.clone());
            }
            Some(reference.conversation.clone())
        }
        None => None,
    };
    argv.extend(["-c".to_string(), NO_UPDATE.to_string()]);
    let mut refused = Vec::new();
    for (option, value) in &ask.options {
        let text = value.as_str().unwrap_or_default();
        match option.as_str() {
            _ if value.is_null() || (value.is_string() && text.is_empty()) => {}
            "model" => argv.extend(["-m".to_string(), text.to_string()]),
            "effort" => argv.extend(["-c".to_string(), format!("model_reasoning_effort={text}")]),
            // 速度档（`default` 是标准）
            "tier" => argv.extend(["-c".to_string(), format!("service_tier={text}")]),
            "mode" if text == "plan" => refused.push(Refused::new(
                option,
                "启动时不能指定计划模式，请在程序中切换",
                "Plan mode cannot be set at launch. Switch to it in the program",
            )),
            "mode" => match mode_args(text) {
                Some(args) => argv.extend(args.iter().map(|arg| arg.to_string())),
                None => refused.push(Refused::new(
                    option,
                    format!("没有「{text}」这个模式"),
                    format!("No such mode: {text}"),
                )),
            },
            _ => refused.push(Refused::new(option, "不认得这个选项", "Unknown option")),
        }
    }
    let mut with_prompt = argv.clone();
    with_prompt.extend(["--".to_string(), "{prompt}".to_string()]);
    // 带进运行环境的：登录、配置、记录都在它的目录里
    let mounts = match &ask.runner {
        Some(_) => {
            let mut ctx = ask.ctx.clone();
            ctx.env.extend(env.set.clone());
            let dir = crate::config::dir(&ctx);
            let _ = std::fs::create_dir_all(&dir);
            vec![Mount::rw("config", dir.to_string_lossy())]
        }
        None => Vec::new(),
    };
    Ok(Plan {
        argv,
        with_prompt: Some(WithPrompt { argv: with_prompt }),
        env,
        conversation,
        ready_ms: 90_000,
        refused,
        mounts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_plugin::proto::{Ctx, Origin};
    use serde_json::json;

    fn ask(options: Value) -> LaunchAsk {
        LaunchAsk {
            ctx: Ctx::default(),
            options: serde_json::from_value(options).unwrap(),
            ..LaunchAsk::default()
        }
    }

    #[test]
    fn 选项换成参数_用不上的说原因() {
        let plan = plan(
            &ask(json!({"model": "gpt-6.2-sol", "effort": "low", "mode": "supervised"})),
            None,
        )
        .unwrap();
        assert_eq!(
            plan.argv.join(" "),
            "codex -c check_for_update_on_startup=false \
             -c model_reasoning_effort=low -s read-only -a on-request -c approvals_reviewer=user \
             -m gpt-6.2-sol"
        );
        let with_prompt = plan.with_prompt.unwrap().argv;
        assert_eq!(with_prompt[with_prompt.len() - 2..], ["--", "{prompt}"]);
        assert!(plan.conversation.is_none() && plan.refused.is_empty());

        let plan = super::plan(
            &ask(json!({"mode": "plan", "tier": "priority", "color": "red"})),
            None,
        )
        .unwrap();
        assert_eq!(plan.argv[3..], ["-c", "service_tier=priority"]);
        let refused: Vec<&str> = plan.refused.iter().map(|one| one.option.as_str()).collect();
        assert_eq!(refused, ["color", "mode"]);

        // 预设里写的命令原样用
        let mut preset = ask(json!({"mode": "full"}));
        preset.ctx.argv = vec!["codex".into(), "-p".into(), "work".into()];
        assert_eq!(
            super::plan(&preset, None).unwrap().argv.join(" "),
            "codex -p work -c check_for_update_on_startup=false \
             --dangerously-bypass-approvals-and-sandbox"
        );
    }

    #[test]
    fn 运行环境里带它的目录() {
        let home = std::env::temp_dir().join(format!("codex-mounts-{}", std::process::id()));
        let mut one = ask(json!({}));
        one.ctx.home = home.to_string_lossy().into_owned();
        assert_eq!(plan(&one, None).unwrap().mounts, []);
        one.runner = Some(Default::default());
        let own = home.join(".codex");
        let mounts = plan(&one, None).unwrap().mounts;
        assert_eq!(mounts, [Mount::rw("config", own.to_string_lossy())]);
        assert!(own.is_dir());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn 恢复回到当初的目录() {
        let reference = Ref {
            program: "codex".into(),
            conversation: "01900000-aaaa-7000-8000-000000000001".into(),
            origin: Origin {
                config_dir: "/data/codex-b".into(),
                ..Origin::default()
            },
            ..Ref::default()
        };
        let plan = plan(&ask(json!({"model": "gpt-6.2-sol"})), Some(&reference)).unwrap();
        assert_eq!(
            plan.argv.join(" "),
            "codex resume 01900000-aaaa-7000-8000-000000000001 \
             -c check_for_update_on_startup=false -m gpt-6.2-sol"
        );
        assert_eq!(plan.env.set["CODEX_HOME"], "/data/codex-b");
        assert_eq!(
            plan.conversation.as_deref(),
            Some("01900000-aaaa-7000-8000-000000000001")
        );
        let bad = Ref {
            conversation: "x; rm -rf".into(),
            ..Ref::default()
        };
        assert!(super::plan(&ask(json!({})), Some(&bad)).is_err());
    }

    #[test]
    fn 记录里的批准方式对回统一的模式() {
        let settings = |policy: &str, reviewer: &str, sandbox: &str| {
            json!({
                "approval_policy": policy,
                "approvals_reviewer": reviewer,
                "sandbox_policy": { "type": sandbox },
            })
        };
        assert_eq!(
            unified_mode(&settings("on-request", "user", "read-only")),
            Some("supervised")
        );
        assert_eq!(
            unified_mode(&settings("on-request", "user", "workspace-write")),
            Some("edits")
        );
        assert_eq!(
            unified_mode(&settings("on-request", "auto_review", "workspace-write")),
            Some("auto")
        );
        assert_eq!(
            unified_mode(&settings("never", "user", "danger-full-access")),
            Some("full")
        );
        // 对不上的不硬套
        assert_eq!(unified_mode(&settings("never", "user", "read-only")), None);
        assert_eq!(
            unified_mode(&json!({"collaboration_mode": {"mode": "plan"}})),
            Some("plan")
        );
    }
}
