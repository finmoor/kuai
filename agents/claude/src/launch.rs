//! 启动、恢复的参数表。出的是参数表，不是一行命令：在哪种 shell 里怎么加引号是 kuaid 的事。

use std::path::Path;

use fr_core::claude_code::valid_session;
use fr_plugin::proto::{EnvPlan, LaunchAsk, Plan, Ref, Refused, WithPrompt};
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::Reply;

/// 统一的五个模式 → Claude Code 的参数。
fn mode_args(mode: &str) -> Option<&'static [&'static str]> {
    Some(match mode {
        "supervised" => &["--permission-mode", "default"],
        "edits" => &["--permission-mode", "acceptEdits"],
        "auto" => &["--permission-mode", "auto"],
        "plan" => &["--permission-mode", "plan"],
        "full" => &["--dangerously-skip-permissions"],
        _ => return None,
    })
}

/// Claude Code 记录里、状态行上的权限模式 → 统一的五个。对不上的是 None（不硬套）。
pub fn unified_mode(native: &str) -> Option<&'static str> {
    Some(match native {
        "default" => "supervised",
        "acceptEdits" => "edits",
        "auto" => "auto",
        "plan" => "plan",
        "bypassPermissions" => "full",
        _ => return None,
    })
}

pub fn plan(ask: &LaunchAsk, resume: Option<&Ref>) -> Reply<Plan> {
    let mut argv = match ask.ctx.argv.is_empty() {
        true => vec!["claude".to_string()],
        false => ask.ctx.argv.clone(),
    };
    let mut refused = Vec::new();
    for (option, value) in &ask.options {
        let text = value.as_str().unwrap_or_default();
        match option.as_str() {
            _ if value.is_null() || (value.is_string() && text.is_empty()) => {}
            "model" => argv.extend(["--model".to_string(), text.to_string()]),
            "effort" => argv.extend(["--effort".to_string(), text.to_string()]),
            // root 用 `--dangerously-skip-permissions` 一启动就报错退出
            "mode" if text == "full" && ask.ctx.user.root => refused.push(Refused {
                option: option.clone(),
                why: "root 用户不能用「完全访问」".into(),
            }),
            "mode" => match mode_args(text) {
                Some(args) => argv.extend(args.iter().map(|arg| arg.to_string())),
                None => refused.push(Refused {
                    option: option.clone(),
                    why: format!("没有「{text}」这个模式"),
                }),
            },
            _ => refused.push(Refused {
                option: option.clone(),
                why: "不认得这个选项".into(),
            }),
        }
    }
    let mut env = EnvPlan::default();
    let conversation = match (resume, &ask.conversation) {
        (Some(reference), _) => {
            if !valid_session(&reference.conversation) {
                return Err(RpcError::bad_params("会话号不对"));
            }
            argv.extend(["--resume".to_string(), reference.conversation.clone()]);
            // 回到当初的配置目录（哪个账号）
            let dir = &reference.origin.config_dir;
            let default = Path::new(&fr_core::dir::home()).join(".claude");
            if !dir.is_empty() && Path::new(dir) != default {
                env.set.insert("CLAUDE_CONFIG_DIR".into(), dir.clone());
            }
            Some(reference.conversation.clone())
        }
        (None, Some(id)) if uuid_like(id) => {
            argv.extend(["--session-id".to_string(), id.clone()]);
            Some(id.clone())
        }
        // 指定的不是它认的写法：不指定，起来以后照登记的认
        (None, _) => None,
    };
    let mut with_prompt = argv.clone();
    with_prompt.extend(["--".to_string(), "{prompt}".to_string()]);
    Ok(Plan {
        argv,
        with_prompt: Some(WithPrompt { argv: with_prompt }),
        env,
        conversation,
        config: ask.ctx.config.clone(),
        stays: true,
        ready_ms: 90_000,
        hooked: Vec::new(),
        refused,
    })
}

/// `--session-id` 只收 UUID。
fn uuid_like(id: &str) -> bool {
    let parts: Vec<&str> = id.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&parts)
            .all(|(len, part)| part.len() == *len && part.bytes().all(|b| b.is_ascii_hexdigit()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_plugin::proto::{Ctx, Origin, User};
    use serde_json::json;

    fn ask(options: serde_json::Value) -> LaunchAsk {
        LaunchAsk {
            ctx: Ctx {
                argv: vec!["claude".into(), "--verbose".into()],
                ..Ctx::default()
            },
            purpose: "chat".into(),
            options: serde_json::from_value(options).unwrap(),
            ..LaunchAsk::default()
        }
    }

    #[test]
    fn 选项换成参数_用不上的说原因() {
        let mut one =
            ask(json!({"model": "opus", "effort": "high", "mode": "auto", "tier": "fast"}));
        one.conversation = Some("c323b398-7bc2-40fc-9210-a4de57fa9f5e".into());
        let plan = plan(&one, None).unwrap();
        assert_eq!(
            plan.argv.join(" "),
            "claude --verbose --effort high --permission-mode auto --model opus \
             --session-id c323b398-7bc2-40fc-9210-a4de57fa9f5e"
        );
        assert_eq!(plan.with_prompt.unwrap().argv.last().unwrap(), "{prompt}");
        assert_eq!(plan.refused.len(), 1);
        assert_eq!(plan.refused[0].option, "tier");
        assert!(plan.stays);

        // root 上不开「完全访问」，也不拿别的模式顶替
        let mut root = ask(json!({"mode": "full"}));
        root.ctx.user = User { root: true };
        let plan = super::plan(&root, None).unwrap();
        assert_eq!(plan.argv.join(" "), "claude --verbose");
        assert_eq!(plan.refused[0].option, "mode");
    }

    #[test]
    fn 恢复回到当初的配置目录() {
        let reference = Ref {
            program: "claude".into(),
            conversation: "c323b398-7bc2-40fc-9210-a4de57fa9f5e".into(),
            origin: Origin {
                config_dir: "/data/claude-b".into(),
                ..Origin::default()
            },
            ..Ref::default()
        };
        let plan = plan(&ask(json!({})), Some(&reference)).unwrap();
        assert!(
            plan.argv
                .join(" ")
                .ends_with("--resume c323b398-7bc2-40fc-9210-a4de57fa9f5e")
        );
        assert_eq!(plan.env.set["CLAUDE_CONFIG_DIR"], "/data/claude-b");
        let bad = Ref {
            conversation: "x; rm -rf".into(),
            ..Ref::default()
        };
        assert!(super::plan(&ask(json!({})), Some(&bad)).is_err());
    }
}
