//! `kuai mcp run <编号> [--ticket <文件>]`：写进各家程序配置里的就是它。标准输入输出上说 MCP。
//!
//! - 命令型的：拿凭条换来命令和变量，起它，输入输出直接接过去。
//! - 网址型的：每条消息交给常驻进程代发（`mcp.send`），密钥不经过这里。常驻进程重启了接着用；服务器忘了会话
//!   （404）就重新握手，再发一遍。
//! - 不在由 Kuai 启动的会话里、这次启动没给它的：当一个没有工具的服务，不让程序报错。

use std::collections::HashMap;
use std::io::{BufRead as _, Write as _};
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::mcp::{Kind, Open, Opened, Send, Sent, method as m};
use fr_core::protocol::{ApiError, ErrorCode, method};
use serde_json::{Value, json};

use super::launch::{Ticket, ticket};
use crate::cli::client::{Client, Writer};
use crate::sync::LockExt as _;

/// 常驻进程不在了，最多等它回来多久
const BACK: Duration = Duration::from_secs(60);
/// 「握手好了」最多等它送到多久：有的服务器没收到以前不理别的请求
const SETTLE: Duration = Duration::from_secs(10);

/// 退出码。
pub fn run(id: &str, given: Option<&Path>) -> i32 {
    let Some(ticket) = ticket(given) else {
        return empty(None);
    };
    if !ticket.home.is_empty() {
        // SAFETY: 还没有别的线程
        unsafe { std::env::set_var("FR_KUAID_HOME", &ticket.home) };
    }
    if !ticket.sock.is_empty() {
        // SAFETY: 同上
        unsafe { std::env::set_var(crate::cli::client::SOCK, &ticket.sock) };
    }
    if id == fr_core::memory::SERVICE {
        return crate::memory::serve::run(&ticket.key);
    }
    if id == crate::context::SERVICE {
        return crate::context::run(&ticket.key);
    }
    let opened = connect().and_then(|mut client| {
        let ask = Open {
            ticket: ticket.key.clone(),
            id: id.to_string(),
        };
        let opened: Opened = client.call_as(m::OPEN, serde_json::to_value(ask)?)?;
        Ok((client, opened))
    });
    match opened {
        Ok((client, opened)) => match &opened.kind {
            Kind::Cmd { command, args } => {
                drop(client);
                start(&opened, command, args)
            }
            Kind::Url { .. } => relay(client, ticket, id),
        },
        // 这次启动没给它：文件里写着、范围不对的
        Err(err) if ApiError::from_anyhow(&err).code == ErrorCode::NotFound => empty(None),
        Err(err) => empty(Some(ApiError::from_anyhow(&err).message)),
    }
}

fn connect() -> Result<Client> {
    Client::nearby()
}

/// 起命令，接上标准输入输出，跟着它退出。
fn start(opened: &Opened, name: &str, args: &[String]) -> i32 {
    let mut command = match super::check::command(opened, name, args) {
        Ok(command) => command,
        Err(name) => {
            eprintln!("Kuai: {}", fr_core::tf!("未找到命令 {name}", name));
            return 127;
        }
    };
    // 程序传了代理变量的（Claude Code，里面可能是预设另写的）照它的，没传的（Codex）用主机设的
    let passed = fr_core::proxy::inherited();
    let given = |name: &str| passed && fr_core::proxy::is_var(name);
    command
        .envs(opened.proxied.iter().filter(|(name, _)| !given(name)))
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        let err = command.exec();
        eprintln!("Kuai: {err}");
        126
    }
    #[cfg(not(unix))]
    match fr_core::exec::Tree::spawn_tied(&mut command) {
        Ok((tree, _)) => tree.wait().ok().and_then(|end| end.code()).unwrap_or(1),
        Err(err) => {
            eprintln!("Kuai: {err}");
            126
        }
    }
}

pub(crate) fn say(message: &Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{message}").and_then(|()| out.flush());
}

fn error(id: &Value, why: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32000, "message": why } })
}

/// 标准输入里的一条条消息；一行里有一批的拆开。
pub(crate) fn heard() -> impl Iterator<Item = Value> {
    (std::io::stdin().lock().lines().map_while(Result::ok))
        .filter_map(|line| serde_json::from_str::<Value>(&line).ok())
        .flat_map(|message| match message {
            Value::Array(all) => all,
            one => vec![one],
        })
}

/// 没有工具的服务；`why` 是连不上的原因，握手时说。
fn empty(why: Option<String>) -> i32 {
    for message in heard() {
        let id = &message["id"];
        if id.is_null() || message["method"].is_null() {
            continue;
        }
        let result = match (message["method"].as_str().unwrap_or_default(), &why) {
            ("initialize", Some(why)) => {
                say(&error(id, why));
                continue;
            }
            ("initialize", None) => json!({
                "protocolVersion": message["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "Kuai", "version": env!("CARGO_PKG_VERSION") },
            }),
            ("tools/list", _) => json!({ "tools": [] }),
            ("ping", _) => json!({}),
            _ => {
                let error = json!({ "code": -32601, "message": "Method not found" });
                say(&json!({ "jsonrpc": "2.0", "id": id, "error": error }));
                continue;
            }
        };
        say(&json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    }
    0
}

/// 发出去、还没完的一条。
struct Going {
    message: Value,
    /// 重新握手以后再发的
    again: bool,
    /// 重新握手的那两句，回答不给程序看
    quiet: bool,
    /// 带着哪个会话发的
    session: String,
}

impl Going {
    fn new(message: Value) -> Going {
        Going {
            message,
            again: false,
            quiet: false,
            session: String::new(),
        }
    }

    fn again(message: Value) -> Going {
        Going {
            again: true,
            ..Going::new(message)
        }
    }

    fn quiet(message: Value) -> Going {
        Going {
            quiet: true,
            ..Going::new(message)
        }
    }
}

#[derive(Default)]
struct State {
    /// 断了的是 None
    writer: Option<Writer>,
    /// 请求的编号，换了连接也不重
    next: u64,
    going: HashMap<u64, Going>,
    session: String,
    version: String,
    /// 程序的握手：重新握手时照它
    hello: Value,
    /// 正在重新握手，等着再发的
    renewing: Option<Vec<Value>>,
    over: bool,
}

struct Relay {
    ticket: Ticket,
    id: String,
    state: Mutex<State>,
    back: Condvar,
}

impl Relay {
    fn send(&self, mut going: Going) {
        let mut state = self.state.locked();
        let until = Instant::now() + BACK;
        while state.writer.is_none() && !state.over {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                drop(state);
                return refuse(&going.message, tr("Kuai 的常驻进程未运行"));
            }
            state = (self.back.wait_timeout(state, left))
                .map_or_else(|e| e.into_inner().0, |got| got.0);
        }
        let Some(writer) = state.writer.clone() else {
            return;
        };
        state.next += 1;
        let number = state.next;
        going.session.clone_from(&state.session);
        let ask = Send {
            ticket: self.ticket.key.clone(),
            id: self.id.clone(),
            session: state.session.clone(),
            version: state.version.clone(),
            message: going.message.clone(),
        };
        state.going.insert(number, going);
        drop(state);
        let ask = serde_json::to_value(ask).unwrap_or_default();
        // 写不进去的：读的那头会看到断了，一起交代
        let _ = writer.send(number, m::SEND, ask, &[]);
    }

    /// 等 `message` 这样的都送到，后面的才能发。
    fn settle(&self, message: &Value) {
        let state = self.state.locked();
        let _ = self.back.wait_timeout_while(state, SETTLE, |state| {
            state.going.values().any(|going| going.message == *message)
        });
    }

    /// 程序取消了 `id` 那一条：断开它。
    fn cancel(&self, id: &Value) {
        let state = self.state.locked();
        let found = (state.going.iter()).find(|(_, going)| going.message["id"] == *id);
        if let (Some((number, _)), Some(writer)) = (found, &state.writer) {
            let _ = writer.send(0, method::CANCEL, json!({ "id": number }), &[]);
        }
    }

    /// 读常驻进程推回来的，直到断开。
    fn read(&self, client: &mut Client) {
        while let Ok((response, _)) = client.next() {
            let sent: Sent = (response.result.clone())
                .and_then(|value| serde_json::from_value(value).ok())
                .unwrap_or_default();
            let mut state = self.state.locked();
            if !sent.session.is_empty() {
                state.session.clone_from(&sent.session);
            }
            if !sent.message.is_null() {
                let version = sent.message["result"]["protocolVersion"].as_str();
                let going = state.going.get(&response.id);
                let begins = going.is_some_and(|going| going.message["method"] == "initialize");
                let quiet = going.is_some_and(|going| going.quiet);
                if let Some(version) = version.filter(|_| begins) {
                    state.version = version.to_string();
                }
                if !quiet {
                    say(&sent.message);
                    // 答过了：后面断了也不用再说
                    if let Some(going) = state.going.get_mut(&response.id)
                        && sent.message["method"].is_null()
                        && sent.message["id"] == going.message["id"]
                    {
                        going.message["id"] = Value::Null;
                    }
                }
            }
            if response.chunk {
                continue;
            }
            let Some(going) = state.going.remove(&response.id) else {
                continue;
            };
            self.back.notify_all();
            // 服务器忘了会话：重新握手一次，这期间的都排在后面
            let known = !going.session.is_empty() || state.renewing.is_some();
            let forgot = sent.status == Some(404) && known && !going.again && !going.quiet;
            if forgot && !state.hello.is_null() {
                if let Some(waiting) = &mut state.renewing {
                    waiting.push(going.message);
                } else if !state.session.is_empty() && state.session != going.session {
                    drop(state);
                    self.send(Going::again(going.message));
                } else {
                    state.renewing = Some(vec![going.message]);
                    state.session.clear();
                    state.version.clear();
                    let mut hello = state.hello.clone();
                    hello["id"] = json!("kuai-again");
                    drop(state);
                    self.send(Going::quiet(hello));
                }
                continue;
            }
            let bad = match (&response.error, sent.status) {
                (Some(error), _) => Some(error.message.clone()),
                (None, Some(401)) => Some(tr("需要登录").to_string()),
                (None, Some(status)) if !(200..300).contains(&status) => {
                    Some(format!("HTTP {status}"))
                }
                _ => None,
            };
            if !going.quiet {
                drop(state);
                if let Some(why) = bad {
                    refuse(&going.message, &why);
                }
                continue;
            }
            // 重新握手：两句都送到了，等着的才发
            if bad.is_none() && going.message["method"] == "initialize" {
                drop(state);
                self.send(Going::quiet(super::check::ready()));
                continue;
            }
            let waiting = state.renewing.take().unwrap_or_default();
            drop(state);
            for message in waiting {
                match &bad {
                    None => self.send(Going::again(message)),
                    Some(why) => refuse(&message, why),
                }
            }
        }
    }
}

/// 没发成的一条：等着回答的告诉程序。
fn refuse(message: &Value, why: &str) {
    let id = &message["id"];
    if !id.is_null() && id != "kuai-again" {
        say(&error(id, why));
    }
}

fn relay(mut client: Client, ticket: Ticket, id: &str) -> i32 {
    let relay = Arc::new(Relay {
        ticket,
        id: id.to_string(),
        state: Mutex::new(State {
            writer: Some(client.writer.clone()),
            // 前面已经用这条连接问过
            next: 1000,
            ..State::default()
        }),
        back: Condvar::new(),
    });
    let reading = relay.clone();
    std::thread::spawn(move || {
        loop {
            reading.read(&mut client);
            let lost: Vec<Value> = {
                let mut state = reading.state.locked();
                state.writer = None;
                if state.over {
                    return;
                }
                let waiting = state.renewing.take().unwrap_or_default();
                let going = state.going.drain().map(|(_, going)| going.message);
                going.chain(waiting).collect()
            };
            for one in &lost {
                refuse(one, tr("与 Kuai 的连接已断开，请重试"));
            }
            client = loop {
                std::thread::sleep(Duration::from_millis(500));
                if reading.state.locked().over {
                    return;
                }
                if let Ok(client) = connect() {
                    break client;
                }
            };
            reading.state.locked().writer = Some(client.writer.clone());
            reading.back.notify_all();
        }
    });
    for message in heard() {
        if message["method"] == "initialize" {
            relay.state.locked().hello = message.clone();
        }
        let cancelled = (message["method"] == "notifications/cancelled")
            .then(|| message["params"]["requestId"].clone());
        let ready = message["method"] == "notifications/initialized";
        let kept = ready.then(|| message.clone());
        relay.send(Going::new(message));
        if let Some(message) = kept {
            relay.settle(&message);
        }
        if let Some(id) = cancelled {
            relay.cancel(&id);
        }
    }
    // 程序不要了：结束服务器上的会话，等一小会儿
    if !relay.state.locked().session.is_empty() {
        relay.send(Going::again(Value::Null));
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until && !relay.state.locked().going.is_empty() {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    relay.state.locked().over = true;
    0
}
