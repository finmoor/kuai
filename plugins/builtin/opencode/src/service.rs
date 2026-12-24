//! 找 OpenCode 的后台服务（`opencode serve --service`，各会话、各终端里的界面共用）。它把地址和密码写在
//! 状态目录的 `opencode/service.json`（`url`、`password`），HTTP 基本认证，用户名 `opencode`。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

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

/// 状态目录里那个文件：`XDG_STATE_HOME`（起程序的命令前面设的优先）或 `~/.local/state`。
pub fn state_file(home: &str, env: &BTreeMap<String, String>) -> PathBuf {
    let base = (env.get("XDG_STATE_HOME").cloned())
        .or_else(|| std::env::var("XDG_STATE_HOME").ok())
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(home).join(".local").join("state"));
    base.join("opencode").join("service.json")
}

/// 它用的四个目录：配置、数据（登录和对话）、状态、缓存。
pub fn dirs(ctx: &fr_plugin::proto::Ctx) -> Vec<PathBuf> {
    let home = match ctx.home.is_empty() {
        true => fr_core::dir::home(),
        false => ctx.home.clone(),
    };
    [
        ("XDG_CONFIG_HOME", ".config"),
        ("XDG_DATA_HOME", ".local/share"),
        ("XDG_STATE_HOME", ".local/state"),
        ("XDG_CACHE_HOME", ".cache"),
    ]
    .into_iter()
    .map(|(name, usual)| {
        let base = (ctx.env.get(name).cloned())
            .or_else(|| std::env::var(name).ok())
            .filter(|dir| !dir.is_empty())
            .map_or_else(|| Path::new(&home).join(usual), PathBuf::from);
        base.join("opencode")
    })
    .collect()
}

/// 文件里写的服务。读不出、地址不是本机的是 None。
pub fn read(file: &Path) -> Option<Http> {
    let value: Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    let port = port_of(value["url"].as_str()?)?;
    Some(Http::new(port, "opencode", value["password"].as_str()?))
}

fn port_of(url: &str) -> Option<u16> {
    let rest = url.strip_prefix("http://127.0.0.1:")?;
    rest.trim_end_matches('/').parse().ok()
}

/// 服务在听、认这个密码：给它的版本号。
pub fn version(http: &Http) -> Option<String> {
    let info = http.call("GET", "/api/info", None, PING_WAIT).ok()?;
    Some(info["version"].as_str().unwrap_or_default().to_string())
}

/// 连上服务。没在运行的：`start` 时起一个（`opencode service start`），不然报错。
pub fn connect(home: &str, env: &BTreeMap<String, String>, start: bool) -> Reply<Http> {
    let file = state_file(home, env);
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
    command.args(["service", "start"]).envs(env.iter());
    let mut child = command.spawn().map_err(|err| {
        RpcError::other(format!("无法启动 OpenCode 的后台服务：{err}"))
            .en(format!("Failed to start the OpenCode service: {err}"))
    })?;
    let since = Instant::now();
    loop {
        if let Some(http) = live() {
            return Ok(http);
        }
        if since.elapsed() >= START_WAIT {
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
        let mut env = BTreeMap::new();
        if std::env::var("XDG_STATE_HOME").is_err() {
            let file = state_file("/home/u", &env);
            assert!(file.ends_with("opencode/service.json"));
            assert!(file.starts_with("/home/u/.local/state"));
        }
        env.insert("XDG_STATE_HOME".to_string(), "/elsewhere".to_string());
        assert!(state_file("/home/u", &env).starts_with("/elsewhere"));
        assert_eq!(port_of("http://127.0.0.1:28894"), Some(28894));
        assert_eq!(port_of("http://127.0.0.1:28894/"), Some(28894));
        assert_eq!(port_of("https://example.com:443"), None);
    }
}
