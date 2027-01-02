//! 找 OpenCode 的后台服务（`opencode serve --service`，各会话、各终端里的界面共用）。它把地址和密码写在
//! 状态目录的 `opencode/service.json`（`url`、`password`），HTTP 基本认证，用户名 `opencode`。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fr_plugin::proto::{Ctx, Ref, SharedService};
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::Reply;
use serde_json::Value;

use crate::http::{Failed, Http};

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

/// 后台服务自己的配置（`opencode service set` 改的那个），在配置目录里。
pub fn config_file(ctx: &Ctx) -> PathBuf {
    let [config, ..] = dirs(ctx);
    config.join("service.json")
}

fn told_in(file: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

/// 文件里写的服务。读不出、地址不是本机的是 None。
pub fn read(file: &Path) -> Option<Http> {
    let value = told_in(file)?;
    let port = port_of(value["url"].as_str()?)?;
    Some(Http::new(port, "opencode", value["password"].as_str()?))
}

/// 文件里写的是哪一个服务：重新启动过就不一样。端口、密码存在它的配置里，重新启动以后还是那些，照它们认不出来。
pub fn which(file: &Path) -> Option<String> {
    let value = told_in(file)?;
    Some(format!("{} {}", value["id"], value["pid"]))
}

/// `ctx` 那套目录在运行的服务，给 kuaid 看要不要重新启动。没在运行的、旧版问不出有没有会话在干活的是 None。
pub fn running(ctx: &Ctx) -> Option<SharedService> {
    let file = state_file(ctx);
    let http = live(&file)?;
    let port = told_in(&config_file(ctx)).and_then(|config| config["port"].as_u64());
    Some(SharedService {
        pid: told_in(&file)?["pid"].as_u64()?.try_into().ok()?,
        busy: working(&http)?,
        stale: port.is_some_and(|port| port != u64::from(http.port)),
        restart: vec!["service".into(), "restart".into()],
    })
}

/// 有会话、后台任务在干活；没问成的当有，没有这个接口的是 None。
fn working(http: &Http) -> Option<bool> {
    let any = |path: &str| match http.call("GET", path, None, PING_WAIT) {
        Ok(found) => match &found["data"] {
            Value::Object(all) => Some(!all.is_empty()),
            Value::Array(all) => Some(!all.is_empty()),
            _ => None,
        },
        Err(Failed::Said(404, _)) => None,
        Err(_) => Some(true),
    };
    Some(any("/api/session/active")? || any("/api/experimental/job?status=running")?)
}

fn port_of(url: &str) -> Option<u16> {
    let (host, port) = url.strip_prefix("http://")?.rsplit_once(':')?;
    // 在所有地址上听的，本机的也通
    let here = ["127.0.0.1", "localhost", "0.0.0.0"].contains(&host);
    port.trim_end_matches('/').parse().ok().filter(|_| here)
}

/// 文件里写的、正在运行的服务。
pub fn live(file: &Path) -> Option<Http> {
    read(file).filter(|http| version(http).is_some())
}

/// 服务在听、认这个密码：给它的版本号。
pub fn version(http: &Http) -> Option<String> {
    let info = http.call("GET", "/api/info", None, PING_WAIT).ok()?;
    Some(info["version"].as_str().unwrap_or_default().to_string())
}

/// 连上服务。没在运行的：`start` 时起一个（`opencode service start`），不然报错。
pub fn connect(ctx: &Ctx, start: bool) -> Reply<Http> {
    let file = state_file(ctx);
    if let Some(http) = live(&file) {
        return Ok(http);
    }
    if !start {
        return Err(
            RpcError::other("OpenCode 的后台服务未运行").en("The OpenCode service is not running")
        );
    }
    let mut command = shell("opencode");
    command.args(["service", "start"]).envs(ctx.env.iter());
    command.stderr(std::process::Stdio::piped());
    let mut child = command.spawn().map_err(|err| {
        RpcError::other(format!("无法启动 OpenCode 的后台服务：{err}"))
            .en(format!("Failed to start the OpenCode service: {err}"))
    })?;
    let since = Instant::now();
    loop {
        if let Some(http) = live(&file) {
            return Ok(http);
        }
        // 没装的、起不来的，命令自己已经退出了：不用等满
        let gone = matches!(child.try_wait(), Ok(Some(status)) if !status.success());
        if gone || since.elapsed() >= START_WAIT {
            let _ = child.kill();
            let why = child.stderr.take().map(said).unwrap_or_default();
            return Err(match why.is_empty() {
                true => RpcError::other("OpenCode 的后台服务未能启动")
                    .en("The OpenCode service did not start"),
                false => RpcError::other(format!("OpenCode 的后台服务未能启动：{why}"))
                    .en(format!("The OpenCode service did not start: {why}")),
            });
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// 命令出错时写的原因：最后一行 `Error: …`，后面跟着的是堆栈。它起的进程还占着这一头的，不等它关。
fn said(from: impl std::io::Read + Send + 'static) -> String {
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = std::io::Read::read_to_end(&mut from.take(1 << 16), &mut text);
        let _ = tell.send(text);
    });
    let text = told
        .recv_timeout(Duration::from_secs(1))
        .unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let why = (text.lines().rev()).find_map(|line| line.strip_prefix("Error: "));
    why.unwrap_or_default().trim().to_string()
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
    fn 没启动成的原因是最后一行_error_不带堆栈() {
        let text = "Error: Server process exited with code 1\nError: Port 1 is in use.\n    at x (y.js:1)\n  [cause]: Error: no\n";
        assert_eq!(said(text.as_bytes()), "Port 1 is in use.");
        assert_eq!(said(&b"'opencode' is not recognized"[..]), "");
    }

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
