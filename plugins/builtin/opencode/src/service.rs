//! 找 OpenCode 的后台服务（`opencode serve --service`，各会话、各终端里的界面共用）。它把地址和密码写在
//! 状态目录的 `opencode/service.json`（`url`、`password`），HTTP 基本认证，用户名 `opencode`。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fr_plugin::proto::{Ctx, Ref};
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::Reply;
use serde_json::Value;

use crate::http::Http;

/// 一问一答最多等多久
pub const CALL_WAIT: Duration = Duration::from_secs(20);
/// 看服务在不在最多等多久
const PING_WAIT: Duration = Duration::from_secs(3);
/// 起服务最多等多久
const START_WAIT: Duration = Duration::from_secs(40);

/// 它的四个目录在哪些变量里、没设时在主目录下的哪里：配置、数据（登录和对话）、状态、缓存。换一套就是换一个
/// 账号，各套有各套的后台服务。
const DIRS: [(&str, &str); 4] = [
    ("XDG_CONFIG_HOME", ".config"),
    ("XDG_DATA_HOME", ".local/share"),
    ("XDG_STATE_HOME", ".local/state"),
    ("XDG_CACHE_HOME", ".cache"),
];

/// 那四个目录，次序同 [`DIRS`]：起程序的命令前面设的优先。
pub fn dirs(ctx: &Ctx) -> [PathBuf; 4] {
    let home = match ctx.home.is_empty() {
        true => fr_core::dir::home(),
        false => ctx.home.clone(),
    };
    DIRS.map(|(name, usual)| {
        let base = (ctx.env.get(name).cloned())
            .or_else(|| std::env::var(name).ok())
            .filter(|dir| !dir.is_empty())
            .map_or_else(|| Path::new(&home).join(usual), PathBuf::from);
        base.join("opencode")
    })
}

/// 后台服务写地址的那个文件，在状态目录里。
pub fn state_file(ctx: &Ctx) -> PathBuf {
    let [_, _, state, _] = dirs(ctx);
    state.join("service.json")
}

/// 记在对话引用里的：命令前面设的那几个目录。没设的（用默认的那套）是 null。
pub fn told(ctx: &Ctx) -> Value {
    let set: BTreeMap<&str, &String> = (DIRS.iter())
        .filter_map(|(name, _)| Some((*name, ctx.env.get(*name).filter(|dir| !dir.is_empty())?)))
        .collect();
    match set.is_empty() {
        true => Value::Null,
        false => serde_json::json!({ "env": set }),
    }
}

/// 引用里的对话是在哪套目录里开的（[`told`]）。
pub fn place(reference: &Ref) -> Ctx {
    let env = reference.records["env"].clone();
    Ctx {
        home: fr_core::dir::home(),
        cwd: reference.origin.cwd.clone(),
        env: serde_json::from_value(env).unwrap_or_default(),
        ..Ctx::default()
    }
}

/// 文件里写的服务。读不出、地址不是本机的是 None。
pub fn read(file: &Path) -> Option<Http> {
    let value: Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    let port = port_of(value["url"].as_str()?)?;
    Some(Http::new(port, "opencode", value["password"].as_str()?))
}

fn port_of(url: &str) -> Option<u16> {
    let (host, port) = url.strip_prefix("http://")?.rsplit_once(':')?;
    // 在所有地址上听的，本机的也通
    let here = ["127.0.0.1", "localhost", "0.0.0.0"].contains(&host);
    port.trim_end_matches('/').parse().ok().filter(|_| here)
}

/// 服务在听、认这个密码：给它的版本号。
pub fn version(http: &Http) -> Option<String> {
    let info = http.call("GET", "/api/info", None, PING_WAIT).ok()?;
    Some(info["version"].as_str().unwrap_or_default().to_string())
}

/// 连上服务。没在运行的：`start` 时起一个（`opencode service start`），不然报错。
pub fn connect(ctx: &Ctx, start: bool) -> Reply<Http> {
    let file = state_file(ctx);
    let live = || read(&file).filter(|http| version(http).is_some());
    if let Some(http) = live() {
        return Ok(http);
    }
    if !start {
        return Err(
            RpcError::other("OpenCode 的后台服务未运行").en("The OpenCode service is not running")
        );
    }
    let mut command = shell("opencode");
    command.args(["service", "start"]).envs(ctx.env.iter());
    let mut child = command.spawn().map_err(|err| {
        RpcError::other(format!("无法启动 OpenCode 的后台服务：{err}"))
            .en(format!("Failed to start the OpenCode service: {err}"))
    })?;
    let since = Instant::now();
    loop {
        if let Some(http) = live() {
            return Ok(http);
        }
        // 没装的、起不来的，命令自己已经退出了：不用等满
        let gone = matches!(child.try_wait(), Ok(Some(status)) if !status.success());
        if gone || since.elapsed() >= START_WAIT {
            let _ = child.kill();
            return Err(RpcError::other("OpenCode 的后台服务未能启动")
                .en("The OpenCode service did not start"));
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// 起 `bin`：Windows 上它多半是个 `.cmd`，经 `cmd /c`；不开窗口。
fn shell(bin: &str) -> std::process::Command {
    use std::process::{Command, Stdio};
    #[cfg(windows)]
    let mut command = {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut command = Command::new("cmd");
        command.args(["/c", bin]).creation_flags(CREATE_NO_WINDOW);
        command
    };
    #[cfg(not(windows))]
    let mut command = Command::new(bin);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 状态文件的位置_只认本机的地址() {
        let mut ctx = Ctx {
            home: "/home/u".into(),
            ..Ctx::default()
        };
        assert_eq!(told(&ctx), Value::Null);
        if std::env::var("XDG_STATE_HOME").is_err() {
            let file = state_file(&ctx);
            assert!(file.ends_with("opencode/service.json"));
            assert!(file.starts_with("/home/u/.local/state"));
        }
        for (name, dir) in [("XDG_STATE_HOME", "/elsewhere"), ("PATH", "/bin")] {
            ctx.env.insert(name.into(), dir.into());
        }
        assert!(state_file(&ctx).starts_with("/elsewhere"));
        // 记进引用、照引用找，还是那一套
        let reference = Ref {
            records: told(&ctx),
            ..Ref::default()
        };
        assert_eq!(place(&reference).env.len(), 1);
        assert_eq!(state_file(&place(&reference)), state_file(&ctx));
        assert_eq!(port_of("http://127.0.0.1:28894"), Some(28894));
        assert_eq!(port_of("http://127.0.0.1:28894/"), Some(28894));
        assert_eq!(port_of("http://0.0.0.0:4096"), Some(4096));
        for other in [
            "https://127.0.0.1:443",
            "http://example.com:80",
            "http://127.0.0.1",
        ] {
            assert_eq!(port_of(other), None, "{other}");
        }
    }
}
