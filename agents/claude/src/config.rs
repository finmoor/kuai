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
        None => Path::new(&home(ctx)).join(".claude"),
    }
}

fn home(ctx: &Ctx) -> String {
    match ctx.home.is_empty() {
        true => fr_core::dir::home(),
        false => ctx.home.clone(),
    }
}

/// `config.resolve`：运行配置的编号就是配置目录；哪个登录读 `.claude.json` 里记的账号。
pub fn resolve(ctx: &Ctx) -> ConfigResolved {
    let dir = dir(ctx, &[]);
    let account = account(&dir, &home(ctx)).unwrap_or_default();
    let text = dir.to_string_lossy().into_owned();
    ConfigResolved {
        config: text.clone(),
        origin: Origin {
            config_dir: text,
            account: account.clone(),
            cwd: ctx.cwd.clone(),
            endpoint: None,
            preset: String::new(),
        },
        subscription: account.clone(),
        account,
    }
}

/// 登录的账号（不透明的编号，不是邮箱）：换了配置目录的记在目录里的 `.claude.json`，默认的记在
/// 主目录下的 `.claude.json`。
fn account(dir: &Path, home: &str) -> Option<String> {
    let own = dir.join(".claude.json");
    let path = match own.is_file() {
        true => own,
        false => Path::new(home).join(".claude.json"),
    };
    let meta = std::fs::metadata(&path).ok()?;
    // 这个文件会很大（各项目的历史），太大的不读
    if meta.len() > 16 * 1024 * 1024 {
        return None;
    }
    let value: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    (value["oauthAccount"]["accountUuid"].as_str())
        .filter(|id| !id.is_empty())
        .map(str::to_string)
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
