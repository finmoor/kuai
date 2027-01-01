//! 检查连接：连一次，列出工具，断开。

use std::io::{BufRead, BufReader, Read as _, Write as _};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use fr_core::exec::{Killer, Tree};
use fr_core::i18n::tr;
use fr_core::mcp::{End, Kind, Opened};
use serde_json::{Value, json};

use super::http::{self, To};

/// 最多等多久：`npx` 头一次要下载
const WAIT: Duration = Duration::from_secs(60);
/// 工具一页一页列，最多几页
const PAGES: usize = 20;

/// 说自己是哪一版协议
pub const PROTOCOL: &str = "2025-06-18";

pub fn hello(id: u64) -> Value {
    json!({
        "jsonrpc": "2.0", "id": id, "method": "initialize",
        "params": {
            "protocolVersion": PROTOCOL,
            "capabilities": {},
            "clientInfo": { "name": "Kuai", "version": env!("CARGO_PKG_VERSION") },
        },
    })
}

pub fn ready() -> Value {
    json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })
}

fn list(id: u64, cursor: &str) -> Value {
    let params = match cursor {
        "" => json!({}),
        cursor => json!({ "cursor": cursor }),
    };
    json!({ "jsonrpc": "2.0", "id": id, "method": "tools/list", "params": params })
}

pub fn run(one: &Opened) -> End {
    match &one.kind {
        Kind::Cmd { command, args } => run_command(one, command, args),
        Kind::Url { url, sse } => {
            let to = To {
                url: url.clone(),
                headers: (one.env.iter())
                    .map(|(name, value)| (name.clone(), value.clone()))
                    .collect(),
            };
            match sse {
                true => over_sse(&to),
                false => over_http(&to),
            }
        }
    }
}

fn failed(why: impl Into<String>) -> End {
    End::Failed { why: why.into() }
}

/// 请求没发出去的。界面在前面写着「无法连接：」，`fr_plugin::curl` 给的开头那几个字不重复。
fn unreached(why: String) -> End {
    let rest = ["无法连接 ", "Cannot reach "]
        .iter()
        .find_map(|start| why.strip_prefix(start));
    failed(rest.unwrap_or(&why))
}

/// 回答里的错误。
fn wrong(message: &Value) -> Option<End> {
    let error = message.get("error").filter(|error| !error.is_null())?;
    Some(failed(error["message"].as_str().unwrap_or("error")))
}

fn names(message: &Value) -> Vec<String> {
    (message["result"]["tools"].as_array().into_iter().flatten())
        .filter_map(|tool| Some(tool["name"].as_str()?.to_string()))
        .collect()
}

/// 到点了把 `Killer` 说的那个断开。
struct Clock {
    until: Instant,
    kill: mpsc::Sender<Killer>,
}

impl Clock {
    fn new() -> Clock {
        let until = Instant::now() + WAIT;
        let (kill, killed) = mpsc::channel::<Killer>();
        std::thread::spawn(move || {
            let mut last: Option<Killer> = None;
            loop {
                match killed.recv_timeout(until.saturating_duration_since(Instant::now())) {
                    Ok(killer) => last = Some(killer),
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        return last.into_iter().for_each(|killer| killer.kill());
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
        });
        Clock { until, kill }
    }

    fn left(&self) -> Duration {
        self.until.saturating_duration_since(Instant::now())
    }
}

fn over_http(to: &To) -> End {
    let clock = Clock::new();
    let mut session = String::new();
    let mut version = String::new();
    let ask = |message: &Value, session: &str, version: &str| {
        let mut heard = Value::Null;
        let mut hold = |killer| drop(clock.kill.send(killer));
        let place = (session, version);
        let got = http::send(
            to,
            place,
            message,
            Some(clock.left()),
            &mut hold,
            &mut |one, _| {
                if one["id"] == message["id"] && !message["id"].is_null() {
                    heard = one;
                }
            },
        );
        got.map(|got| (got, heard))
    };
    let (got, first) = match ask(&hello(1), "", "") {
        Ok(done) => done,
        Err(why) => return unreached(why),
    };
    match got.status {
        200..300 if !first.is_null() => {}
        401 => return End::Login,
        400 | 404 | 405 => {
            // 只有旧的传输：GET 开着一条 SSE
            let mut hold = |killer| drop(clock.kill.send(killer));
            let there = http::old_sse(to, &[], clock.left(), &mut hold, &mut |_| false);
            return match there {
                Ok(200) => End::Sse,
                _ => failed(format!("HTTP {}", got.status)),
            };
        }
        200..300 => return failed(tr("对方没有按 MCP 协议回应")),
        status => return failed(format!("HTTP {status}")),
    }
    if let Some(wrong) = wrong(&first) {
        return wrong;
    }
    session.push_str(&got.session);
    version.push_str(
        first["result"]["protocolVersion"]
            .as_str()
            .unwrap_or_default(),
    );
    let _ = ask(&ready(), &session, &version);
    let mut tools = Vec::new();
    let mut end = None;
    if first["result"]["capabilities"].get("tools").is_some() {
        let mut cursor = String::new();
        for page in 0..PAGES {
            match ask(&list(page as u64 + 2, &cursor), &session, &version) {
                Ok((got, _)) if got.status == 401 => end = Some(End::Login),
                Ok((_, reply)) => {
                    end = wrong(&reply);
                    tools.extend(names(&reply));
                    cursor = (reply["result"]["nextCursor"].as_str())
                        .unwrap_or_default()
                        .to_string();
                }
                Err(why) => end = Some(failed(why)),
            }
            if end.is_some() || cursor.is_empty() {
                break;
            }
        }
    }
    if !session.is_empty() {
        let _ = ask(&Value::Null, &session, &version);
    }
    end.unwrap_or(End::Ok { tools })
}

fn over_sse(to: &To) -> End {
    let clock = Clock::new();
    let mut end = None;
    let mut hold = |killer| drop(clock.kill.send(killer));
    let messages = [hello(1), ready(), list(2, "")];
    let status = http::old_sse(to, &messages, clock.left(), &mut hold, &mut |one| {
        end = wrong(&one).or_else(|| (one["id"] == 2).then(|| End::Ok { tools: names(&one) }));
        end.is_none()
    });
    match status {
        Ok(200) => end.unwrap_or_else(|| failed(tr("没有响应"))),
        Ok(401) => End::Login,
        Ok(0) => failed(tr("对方没有按 MCP 协议回应")),
        Ok(status) => failed(format!("HTTP {status}")),
        Err(why) => unreached(why),
    }
}

/// 起命令型的服务：`run`、`check` 用同一种找法。找不到的是 Err(命令)。
pub fn command(one: &Opened, command: &str, args: &[String]) -> Result<Command, String> {
    let path = one.env.get("PATH").cloned();
    let path = path.or_else(crate::launch_env::known_path);
    let path = path.unwrap_or_else(|| std::env::var("PATH").unwrap_or_default());
    let home = crate::launch_env::expand_home(command);
    let wanted = home.as_deref().unwrap_or(command);
    // 插件自带的写相对它目录的
    let near = std::path::Path::new(&one.dir).join(wanted);
    let wanted = match !one.dir.is_empty() && wanted.contains(['/', '\\']) && near.is_file() {
        true => near.to_string_lossy().into_owned(),
        false => wanted.to_string(),
    };
    let file = fr_plugin::program::find(&wanted, std::ffi::OsStr::new(&path))
        .ok_or_else(|| command.to_string())?;
    let mut made = Command::new(file);
    made.args(args).env("PATH", &path).envs(&one.env);
    if !one.dir.is_empty() {
        made.current_dir(&one.dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        // CREATE_NO_WINDOW：不弹出控制台窗口
        made.creation_flags(0x0800_0000);
    }
    Ok(made)
}

fn run_command(one: &Opened, name: &str, args: &[String]) -> End {
    let mut made = match command(one, name, args) {
        Ok(made) => made,
        Err(command) => return End::NoCommand { command },
    };
    made.envs(crate::proxy::cover(one.env.clone().into_iter().collect()))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if one.dir.is_empty() {
        made.current_dir(fr_core::dir::home());
    }
    let (tree, pipes) = match Tree::spawn_tied(&mut made) {
        Ok(started) => started,
        Err(err) => return failed(err.to_string()),
    };
    let (Some(mut stdin), Some(stdout), Some(mut stderr)) =
        (pipes.stdin, pipes.stdout, pipes.stderr)
    else {
        return failed("");
    };
    let clock = Clock::new();
    let _ = clock.kill.send(tree.killer());
    let said = std::thread::spawn(move || {
        let mut said = Vec::new();
        let _ = stderr.read_to_end(&mut said);
        said
    });
    let mut say = |message: Value| writeln!(stdin, "{message}").and_then(|()| stdin.flush());
    let mut end = None;
    if say(hello(1)).is_ok() {
        let mut tools = Vec::new();
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            match message["id"]
                .as_u64()
                .filter(|_| message["method"].is_null())
            {
                None => continue,
                Some(id) => {
                    end = wrong(&message);
                    if end.is_some() {
                        break;
                    }
                    let more = match id {
                        1 => {
                            let _ = say(ready());
                            (message["result"]["capabilities"].get("tools").is_some())
                                .then(String::new)
                        }
                        _ => {
                            tools.extend(names(&message));
                            (message["result"]["nextCursor"].as_str())
                                .filter(|_| id < PAGES as u64)
                                .map(str::to_string)
                        }
                    };
                    match more {
                        Some(cursor) => drop(say(list(id + 1, &cursor))),
                        None => {
                            end = Some(End::Ok {
                                tools: std::mem::take(&mut tools),
                            });
                            break;
                        }
                    }
                }
            }
        }
    }
    let late = clock.left().is_zero();
    tree.killer().kill();
    let _ = tree.wait();
    let said = said.join().unwrap_or_default();
    end.unwrap_or_else(|| {
        if late {
            return failed(tr("没有响应"));
        }
        // 它自己说的最后一行
        let said = String::from_utf8_lossy(&said);
        let last = said
            .lines()
            .rev()
            .map(str::trim)
            .find(|line| !line.is_empty());
        failed(last.map_or(tr("程序已退出").to_string(), |line| {
            line.chars().take(200).collect()
        }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(url: &str, token: &str) -> Opened {
        Opened {
            kind: Kind::Url {
                url: url.into(),
                sse: false,
            },
            env: [("Authorization".to_string(), format!("Bearer {token}"))].into(),
            ..Opened::default()
        }
    }

    #[test]
    fn 网址型的列得出工具_要登录的认得出() {
        let url = http::tests::serve("k2", true);
        let tools = vec!["one".to_string(), "two".to_string()];
        assert_eq!(run(&at(&url, "k2")), End::Ok { tools });
        assert_eq!(run(&at(&url, "")), End::Login);
        let nobody = run(&at("http://127.0.0.1:9/mcp", ""));
        let End::Failed { why } = nobody else {
            panic!("{nobody:?}")
        };
        assert!(why.starts_with("127.0.0.1:"), "{why}");
    }

    /// 旧的传输不断开：看出来是它就走，不等。
    #[test]
    fn 没写明是旧的_sse_也认得出() {
        let began = Instant::now();
        assert_eq!(run(&at(&http::tests::old_server(), "")), End::Sse);
        assert!(began.elapsed() < WAIT / 2, "{:?}", began.elapsed());
    }

    #[test]
    fn 没有的命令说是哪个() {
        let one = Opened {
            kind: Kind::Cmd {
                command: "no-such-mcp".into(),
                args: Vec::new(),
            },
            ..Opened::default()
        };
        let command = "no-such-mcp".to_string();
        assert_eq!(run(&one), End::NoCommand { command });
    }
}
