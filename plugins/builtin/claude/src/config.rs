//! 这次运行用的是哪个配置目录。先后：命令行 `--settings` 里的 `CLAUDE_CONFIG_DIR`、环境变量
//! `CLAUDE_CONFIG_DIR`、主目录下的 `.claude`。

use std::path::{Path, PathBuf};

use fr_plugin::proto::{ConfigResolved, Ctx, Origin};

const NAME: &str = "CLAUDE_CONFIG_DIR";

/// 配置目录。`argv` 是那个进程的命令行（没有就用预设里写的 `ctx.argv`）。
pub fn dir(ctx: &Ctx, argv: &[String]) -> PathBuf {
    let cwd = (!ctx.cwd.is_empty()).then(|| Path::new(&ctx.cwd));
    let args = match argv.is_empty() {
        true => &ctx.argv,
        false => argv,
    };
    let set = (fr_core::task::settings_env(args, cwd).into_iter().rev())
        .find(|(name, _)| name == NAME)
        .map(|(_, value)| value)
        .or_else(|| ctx.env.get(NAME).cloned())
        .filter(|value| !value.is_empty());
    match set {
        Some(dir) => {
            let dir = match dir.strip_prefix('~') {
                Some(rest) => PathBuf::from(format!("{}{rest}", home(ctx))),
                None => PathBuf::from(dir),
            };
            match (dir.is_absolute(), cwd) {
                (false, Some(cwd)) => cwd.join(dir),
                _ => dir,
            }
        }
        None => default(ctx),
    }
}

/// 没另外指定时的配置目录。
pub fn default(ctx: &Ctx) -> PathBuf {
    Path::new(&home(ctx)).join(".claude")
}

fn home(ctx: &Ctx) -> String {
    match ctx.home.is_empty() {
        true => fr_core::dir::home(),
        false => ctx.home.clone(),
    }
}

/// `config.resolve`：哪个配置目录。
pub fn resolve(ctx: &Ctx) -> ConfigResolved {
    ConfigResolved {
        origin: Origin {
            config_dir: dir(ctx, &[]).to_string_lossy().into_owned(),
            cwd: ctx.cwd.clone(),
        },
        ..ConfigResolved::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 配置目录的先后() {
        let mut ctx = Ctx {
            home: "/home/me".into(),
            cwd: "/work".into(),
            ..Ctx::default()
        };
        assert_eq!(dir(&ctx, &[]), Path::new("/home/me").join(".claude"));
        ctx.env.insert(NAME.into(), "/data/claude-b".into());
        assert_eq!(dir(&ctx, &[]), PathBuf::from("/data/claude-b"));
        // 命令行里写的比环境变量优先
        let argv: Vec<String> = [
            "claude",
            "--settings",
            r#"{"env":{"CLAUDE_CONFIG_DIR":"/data/claude-c"}}"#,
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(dir(&ctx, &argv), PathBuf::from("/data/claude-c"));
        ctx.env.insert(NAME.into(), "~/.claude-f".into());
        assert_eq!(dir(&ctx, &[]), PathBuf::from("/home/me/.claude-f"));
    }
}
