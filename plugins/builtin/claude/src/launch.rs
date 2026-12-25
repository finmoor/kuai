//! 启动、恢复的参数表。出的是参数表，不是一行命令：在哪种 shell 里怎么加引号是 kuaid 的事。

use std::path::Path;

use fr_core::claude_code::valid_session;
use fr_plugin::proto::{Ctx, EnvPlan, LaunchAsk, Mount, Plan, Ref, Refused, WithPrompt};
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::Reply;

const SKIP: &str = "--dangerously-skip-permissions";
/// 用别的模式启动、之后能换到「完全访问」。带着它的会话在「规划」里也不拦，改文件、运行命令都不问（官方文档的
/// permission-modes 写明的），所以用「规划」启动的不带
const ALLOW: &str = "--allow-dangerously-skip-permissions";

/// 照命令行上的参数看，这次运行能换到「完全访问」。写在程序设置里的看不出来。
pub fn skips(argv: &[String]) -> bool {
    let value = |at: usize| argv.get(at + 1).map(String::as_str);
    argv.iter().enumerate().any(|(at, arg)| {
        [SKIP, ALLOW, "--permission-mode=bypassPermissions"].contains(&arg.as_str())
            || arg == "--permission-mode" && value(at) == Some("bypassPermissions")
    })
}

/// 统一的五个模式 → Claude Code 的参数。
fn mode_args(mode: &str) -> Option<&'static [&'static str]> {
    Some(match mode {
        "supervised" => &["--permission-mode", "default"],
        "edits" => &["--permission-mode", "acceptEdits"],
        "auto" => &["--permission-mode", "auto"],
        "plan" => &["--permission-mode", "plan"],
        "full" => &[SKIP],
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

/// [`unified_mode`] 反过来。
pub fn native_mode(mode: &str) -> Option<&'static str> {
    const NATIVE: [&str; 5] = [
        "default",
        "acceptEdits",
        "auto",
        "plan",
        "bypassPermissions",
    ];
    (NATIVE.into_iter()).find(|native| unified_mode(native) == Some(mode))
}

/// 在这套配置里接受过「完全访问」的提示。用别的模式启动时没带 [`ALLOW`] 的，之后切不到「完全访问」；没接受过
/// 的带上它，一启动就弹出那个提示，所以不带。
fn accepted(ctx: &Ctx) -> bool {
    let argv = match ctx.argv.is_empty() {
        true => fr_core::task::words(&ctx.command),
        false => ctx.argv.clone(),
    };
    std::fs::read_to_string(crate::config::dir(ctx, &argv).join("settings.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .is_some_and(|set| set["skipDangerousModePermissionPrompt"] == true)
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
            "mode" if text == "full" && ask.ctx.user.root => refused.push(Refused::new(
                option,
                "root 用户不能用「完全访问」",
                "Full access is not available to root",
            )),
            "mode" => match mode_args(text) {
                Some(args) => {
                    argv.extend(args.iter().map(|arg| arg.to_string()));
                    let later = !["full", "plan"].contains(&text) && !ask.ctx.user.root;
                    if later && accepted(&ask.ctx) {
                        argv.push(ALLOW.into());
                    }
                }
                None => refused.push(Refused::new(
                    option,
                    format!("没有「{text}」这个模式"),
                    format!("No such mode: {text}"),
                )),
            },
            _ => refused.push(Refused::new(option, "不认得这个选项", "Unknown option")),
        }
    }
    let mut env = EnvPlan::default();
    let conversation = match (resume, &ask.conversation) {
        (Some(reference), _) => {
            if !valid_session(&reference.conversation) {
                return Err(RpcError::bad_params("会话号不对").en("Invalid conversation ID"));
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
    let mounts = match &ask.runner {
        Some(_) => mounts(ask, &env),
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

/// 带进运行环境的：配置目录（登录、记录都在里面）。用默认目录时登录的是谁、信任过哪些目录另记在主目录的
/// `.claude.json`。
fn mounts(ask: &LaunchAsk, env: &EnvPlan) -> Vec<Mount> {
    let mut ctx = ask.ctx.clone();
    ctx.env.extend(env.set.clone());
    let dir = crate::config::dir(&ctx, &[]);
    let _ = std::fs::create_dir_all(&dir);
    let mut mounts = vec![Mount::rw("config", dir.to_string_lossy())];
    if dir == crate::config::default(&ctx) {
        let file = dir.with_extension("json");
        let made = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&file);
        if let Ok(mut made) = made {
            let _ = std::io::Write::write_all(&mut made, b"{}");
        }
        mounts.push(Mount::rw("config", file.to_string_lossy()));
    }
    mounts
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
    use fr_plugin::proto::{Origin, User};
    use serde_json::json;

    fn ask(options: serde_json::Value) -> LaunchAsk {
        LaunchAsk {
            ctx: Ctx {
                argv: vec!["claude".into(), "--verbose".into()],
                ..Ctx::default()
            },
            options: serde_json::from_value(options).unwrap(),
            ..LaunchAsk::default()
        }
    }

    #[test]
    fn 选项换成参数_用不上的说原因() {
        let mut one =
            ask(json!({"model": "opus", "effort": "high", "mode": "auto", "tier": "fast"}));
        one.ctx.home = "/no/such/home".into();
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

        // root 上不开「完全访问」，也不拿别的模式顶替
        let mut root = ask(json!({"mode": "full"}));
        root.ctx.user = User { root: true };
        let plan = super::plan(&root, None).unwrap();
        assert_eq!(plan.argv.join(" "), "claude --verbose");
        assert_eq!(plan.refused[0].option, "mode");
    }

    #[test]
    fn 接受过完全访问的_用别的模式启动也允许之后切过去_规划除外() {
        let dir = std::env::temp_dir().join(format!("claude-accepted-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let line = |mode: &str, root: bool| {
            let mut one = ask(json!({ "mode": mode }));
            one.ctx.argv.clear();
            // 预设的命令里写着哪套配置
            let set = json!({"env": {"CLAUDE_CONFIG_DIR": dir.to_string_lossy()}});
            one.ctx.command = format!("claude --settings '{set}'");
            one.ctx.user = User { root };
            plan(&one, None).unwrap().argv.join(" ")
        };
        let edits = "claude --permission-mode acceptEdits";
        assert_eq!(line("edits", false), edits);
        let settings = dir.join("settings.json");
        std::fs::write(&settings, r#"{"skipDangerousModePermissionPrompt": true}"#).unwrap();
        assert_eq!(
            line("edits", false),
            format!("{edits} --allow-dangerously-skip-permissions")
        );
        // 带着它的，规划时改文件、运行命令都不问
        assert_eq!(line("plan", false), "claude --permission-mode plan");
        assert_eq!(line("full", false), "claude --dangerously-skip-permissions");
        assert_eq!(line("edits", true), edits, "root 不许");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 照参数认得出能不能换到完全访问() {
        let skips = |line: &str| skips(&fr_core::task::words(line));
        assert!(!skips("claude"));
        assert!(!skips("claude --permission-mode plan"));
        assert!(!skips("claude --permission-mode"));
        assert!(skips("claude --dangerously-skip-permissions"));
        assert!(skips(&format!("claude --permission-mode plan {ALLOW}")));
        assert!(skips("claude --permission-mode bypassPermissions"));
        assert!(skips("claude --permission-mode=bypassPermissions"));
    }

    #[test]
    fn 运行环境里带配置目录_默认的还带主目录里的那个文件() {
        let home = std::env::temp_dir().join(format!("claude-mounts-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let mut one = ask(json!({}));
        one.ctx.home = home.to_string_lossy().into_owned();
        assert_eq!(plan(&one, None).unwrap().mounts, []);
        one.runner = Some(Default::default());
        let path = |name: &str| home.join(name).to_string_lossy().into_owned();
        assert_eq!(
            plan(&one, None).unwrap().mounts,
            [
                Mount::rw("config", path(".claude")),
                Mount::rw("config", path(".claude.json"))
            ]
        );
        assert_eq!(std::fs::read(home.join(".claude.json")).unwrap(), b"{}");
        one.ctx.env.insert("CLAUDE_CONFIG_DIR".into(), path("work"));
        assert_eq!(
            plan(&one, None).unwrap().mounts,
            [Mount::rw("config", path("work"))]
        );
        let _ = std::fs::remove_dir_all(&home);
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
