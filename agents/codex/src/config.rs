//! 这次运行用的是哪个目录：环境变量 `CODEX_HOME`，没有就是主目录下的 `.codex`。

use std::path::{Path, PathBuf};

use fr_plugin::proto::{ConfigResolved, Ctx, Origin};

const NAME: &str = "CODEX_HOME";

pub fn dir(ctx: &Ctx) -> PathBuf {
    match ctx.env.get(NAME).filter(|value| !value.is_empty()) {
        Some(dir) => {
            let dir = match dir.strip_prefix('~') {
                Some(rest) => PathBuf::from(format!("{}{rest}", home(ctx))),
                None => PathBuf::from(dir),
            };
            match (dir.is_absolute(), ctx.cwd.is_empty()) {
                (false, false) => Path::new(&ctx.cwd).join(dir),
                _ => dir,
            }
        }
        None => Path::new(&home(ctx)).join(".codex"),
    }
}

fn home(ctx: &Ctx) -> String {
    match ctx.home.is_empty() {
        true => fr_core::dir::home(),
        false => ctx.home.clone(),
    }
}

/// `config.resolve`：运行配置的编号就是这个目录。登录的是谁记在 `auth.json` 里，和令牌在一起，不读。
pub fn resolve(ctx: &Ctx) -> ConfigResolved {
    let text = dir(ctx).to_string_lossy().into_owned();
    ConfigResolved {
        config: text.clone(),
        origin: Origin {
            config_dir: text,
            cwd: ctx.cwd.clone(),
            ..Origin::default()
        },
        ..ConfigResolved::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 目录的先后() {
        let mut ctx = Ctx {
            home: "/home/me".into(),
            cwd: "/work".into(),
            ..Ctx::default()
        };
        assert_eq!(dir(&ctx), Path::new("/home/me").join(".codex"));
        ctx.env.insert(NAME.into(), "~/codex-b".into());
        assert_eq!(dir(&ctx), PathBuf::from("/home/me/codex-b"));
        ctx.env.insert(NAME.into(), "/data/codex-c".into());
        assert_eq!(dir(&ctx), PathBuf::from("/data/codex-c"));
    }
}
