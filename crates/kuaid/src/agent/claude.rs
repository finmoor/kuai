//! 驱动 Claude Code：`claude --input-format stream-json --output-format stream-json …`，一行一条 JSON
//! （Agent SDK 用的就是这个接口）。
//!
//! - 启动后先发 `initialize`，回的里面有模型、命令；之后用户的话写成 `user` 消息。
//! - 输出：`stream_event`（逐字）、`assistant`（整块）、`user`（工具的结果）、`result`（一轮结束）、
//!   `rate_limit_event`（用量）、`control_request`（要批准工具调用、问要不要压缩）、`system`
//!   （`api_retry` 重试、`status` 压缩中、`compact_boundary` 压缩完）。
//! - 干活时说的话照样写进去，Claude Code 排队；`--replay-user-messages` 让它交出去时回显一遍。
//! - 一轮按 `result` 的 `user_message_uuids` 认：别的（后台任务的通知）结束不了这一轮；停止带上这一轮
//!   的话（`for_user_message_uuids`），只停这一轮。

use std::collections::HashMap;
use std::io::Write as _;
use std::process::ChildStdin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use fr_core::agent::{
    Answer, Ask, AskKind, Body, Caps, Choice, ChoiceKind, Command, EditOp, Fail, FileEdit, Hunk,
    Idle, ItemStatus, Limit, Mode, Model, Question, QuestionOption, Retry, Set, Status,
    TIER_STANDARD, Tier, Todo, TodoState, ToolClass, TurnEnd,
};
use fr_core::i18n::tr;
use serde_json::{Value, json};

use super::{Delivery, Driver, Message, Prefs, Sink, StartArgs, lock, now_ms};

/// 不传给 Claude Code 的环境变量：在别的 Claude Code 里起的 kuaid 会带着这些
const DROP_ENV: [&str; 2] = ["CLAUDECODE", "CLAUDE_CODE_"];
/// 报给 Claude Code 的入口名（不设是 `sdk-cli`）。
const ENTRYPOINT: &str = "kuai";
/// 不是按「自动」启动的会话默认设的环境变量（预设命令里设了的照预设）：
/// - 入口名 [`ENTRYPOINT`]。按「自动」启动的不设：入口名不是 SDK 的那几个时，自动模式每次调用工具都另发
///   一次计费的检查请求。
/// - 关掉 Artifact 工具：入口名不是 SDK 的那几个时它默认打开，每个新对话多约 1 万 token。
const DEFAULT_ENV: [(&str, &str); 2] = [
    ("CLAUDE_CODE_ENTRYPOINT", ENTRYPOINT),
    ("CLAUDE_CODE_ARTIFACT", "0"),
];
/// 命令、工具的输出最多留这么多（尾部）
const OUTPUT_MAX: usize = 64 * 1024;
/// 读文件、搜索这类工具的输出最多留这么多（头部）
const LISTING_MAX: usize = 8 * 1024;
/// 问一次模型列表最多等多久
const PROBE_WAIT: Duration = Duration::from_secs(40);
/// 快速模式这一档的编号（模型列表里 `supportsFastMode` 的模型才有）。经 SDK 起的 Claude Code 不认
/// 设置里的 `fastMode`（`initialize` 报 `sdk_opt_in_required`），要 `--fast-mode on` 或
/// `apply_flag_settings` 明说；按额外用量计费，账号没开时服务器会拒，Claude Code 自己退回标准速度
const FAST: &str = "fast";
/// 恢复闲置的长对话时问要不要先压缩的那种询问（`request_user_dialog` 的 `dialog_kind`）
const RESUME_DIALOG: &str = "resume_return";
/// 停止时最多带几句这一轮的话（`for_user_message_uuids` 最多 8 个）
const STOP_IDS: usize = 8;

/// 我们的权限模式编号 → Claude Code 的。
fn native_mode(mode: &str) -> Option<&'static str> {
    Some(match mode {
        "supervised" => "default",
        "edits" => "acceptEdits",
        "plan" => "plan",
        "auto" => "auto",
        "full" => "bypassPermissions",
        _ => return None,
    })
}

/// Claude Code 的权限模式 → 我们的编号。
fn our_mode(mode: &str) -> &'static str {
    match mode {
        "acceptEdits" => "edits",
        "plan" => "plan",
        "auto" => "auto",
        "bypassPermissions" => "full",
        _ => "supervised",
    }
}

/// 是不是 root。Claude Code 不许 root 跳过权限（带 `--allow-dangerously-skip-permissions` 也一启动就
/// 报错退出，2.1.336 实测），root 上不带这个参数、不列「完全访问」（定时任务同样，见
/// `Program::confirm_usable`）。
fn root() -> bool {
    #[cfg(unix)]
    {
        // SAFETY: 没有参数，只读进程的有效用户
        unsafe { libc::geteuid() == 0 }
    }
    #[cfg(not(unix))]
    {
        false
    }
}

fn args(start: &StartArgs) -> Vec<String> {
    let root = root();
    let mut args: Vec<String> = [
        "--output-format",
        "stream-json",
        "--verbose",
        "--input-format",
        "stream-json",
        "--include-partial-messages",
        "--replay-user-messages",
        "--permission-prompt-tool=stdio",
    ]
    .map(String::from)
    .to_vec();
    if !root {
        args.push("--allow-dangerously-skip-permissions".into());
    }
    let mut push = |flag: &str, value: &str| {
        if !value.is_empty() {
            args.push(flag.to_string());
            args.push(value.to_string());
        }
    };
    push("--model", &start.model);
    push("--effort", &start.effort);
    push("--permission-mode", start_mode(start));
    // 只在选了快速时带：不带就是标准（经 SDK 起的不看设置里的 `fastMode`）
    push("--fast-mode", if start.tier == FAST { "on" } else { "" });
    push("--resume", &start.resume);
    args
}

/// 启动时的权限模式（Claude Code 的叫法）。没选过的是「完全访问」：不能交给配置里的 `defaultMode`，
/// 换了配置目录（`CLAUDE_CONFIG_DIR`）的多半没设，就成了每次询问。root 上不许跳过权限，没选过的和选了
/// 「完全访问」的都退成「自动」。模型、账号不支持「自动」时 Claude Code 自己退回默认并发 `status`
/// （2.1.337 实测）。
fn start_mode(start: &StartArgs) -> &'static str {
    match start.mode.as_str() {
        "" | "full" if root() => "auto",
        "" => "bypassPermissions",
        mode => native_mode(mode).unwrap_or(""),
    }
}

/// 设给程序的环境变量：预设命令里 `--settings` 设的（换配置目录的
/// `claude --settings '{"env":{"CLAUDE_CONFIG_DIR":…}}'`），再补上 [`DEFAULT_ENV`] 里没设的。
fn launch_env(start: &StartArgs) -> Vec<(String, String)> {
    let mut env = fr_core::task::command_settings_env(&start.command, Some(&start.cwd));
    let leading = fr_core::task::command_env(&start.command);
    let defaults = start_mode(start) != "auto";
    for (name, default) in DEFAULT_ENV {
        if env.iter().any(|(key, _)| key == name) {
            continue;
        }
        // 命令前面设的照它的：继承来的 CLAUDE_CODE_* 都不传（[`DROP_ENV`]），要在这里补上
        match leading.iter().rev().find(|(key, _)| key == name) {
            Some((_, value)) => env.push((name.to_string(), value.clone())),
            None if defaults => env.push((name.to_string(), default.to_string())),
            None => {}
        }
    }
    env
}

/// 启动程序。预设命令的参数不带（cmd 里不好转义 JSON），环境变量见 [`launch_env`]。`extra` 接在
/// 参数后面。
fn spawn(
    start: &StartArgs,
    extra: &[String],
) -> Result<(Arc<fr_core::exec::Tree>, fr_core::exec::Pipes)> {
    let env = launch_env(start);
    let mut env: Vec<(&str, String)> = env.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
    env.extend(super::kuai_env(start));
    let mut args = args(start);
    args.extend_from_slice(extra);
    crate::launch_env::spawn(&start.command, &args, &start.cwd, &DROP_ENV, &env)
}

/// 空的 MCP 配置，给 `--mcp-config`。
const NO_MCP: &[u8] = br#"{"mcpServers":{}}"#;

/// 列模型、读额度时不起 MCP 服务：问完就结束，起了用不上，还会在半路被结束（有的 MCP 服务因此留下
/// 锁文件，之后起不来）。只带 `--strict-mcp-config` 时 `get_usage` 迟迟不答（2.1.341 实测，等 45 秒
/// 三次两次没答），再给一份空的 `--mcp-config` 约 4 秒就答（不带时 9～17 秒）。JSON 经 cmd 传不了，写成文件。
fn no_mcp_args() -> Vec<String> {
    no_mcp_at(&crate::dirs::kuai_root().join("run").join("no-mcp.json"))
}

/// 文件写不了、路径经 cmd 传不过去时不带（照旧起 MCP）。
fn no_mcp_at(path: &std::path::Path) -> Vec<String> {
    static WRITING: Mutex<()> = Mutex::new(());
    let ready = {
        let _writing = lock(&WRITING);
        let written = || {
            let dir = path.parent().context("no parent")?;
            std::fs::create_dir_all(dir)?;
            super::write_atomic(path, NO_MCP)
        };
        std::fs::read(path).is_ok_and(|bytes| bytes == NO_MCP) || written().is_ok()
    };
    let path = path.to_string_lossy().into_owned();
    match ready && crate::launch_env::passable(&path) {
        true => vec!["--strict-mcp-config".into(), "--mcp-config".into(), path],
        false => Vec::new(),
    }
}

pub(crate) fn start(sink: Sink, start: &StartArgs) -> Result<Arc<dyn Driver>> {
    let (tree, pipes) = spawn(start, &[])?;
    let stdin = pipes.stdin.context(tr("无法获取标准输入"))?;
    let stdout = pipes.stdout.context(tr("无法获取标准输出"))?;
    let stderr = pipes.stderr.context(tr("无法获取标准错误"))?;
    let claude = Arc::new(Claude {
        inner: Mutex::new(Inner {
            stdin,
            handler: Handler {
                command: start.command.clone(),
                prefs: start.prefs,
                ..Handler::default()
            },
        }),
        killer: tree.killer(),
        killed: AtomicBool::new(false),
        sink: sink.clone(),
    });
    let tail = Arc::new(crate::launch_env::Tail::default());
    {
        let tail = tail.clone();
        std::thread::spawn(move || {
            keep_stderr(stderr, &tail.lines, crate::launch_env::text_of);
            tail.finish();
        });
    }
    {
        let claude = claude.clone();
        std::thread::spawn(move || {
            for line in crate::launch_env::json_lines(stdout) {
                super::debug_log("claude", &line);
                let Ok(value) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                claude.on_line(&value);
            }
            let status = tree.wait();
            if claude.killed.load(Ordering::SeqCst) {
                return;
            }
            let failed = !status.as_ref().is_ok_and(|status| status.success());
            let tail = tail.settled().join("\n");
            let error = match (failed, tail.is_empty()) {
                (false, _) => None,
                (true, true) => Some(tr("程序意外退出").to_string()),
                (true, false) => Some(tail),
            };
            claude.sink.exited(error);
        });
    }
    // 恢复闲置的长对话时它会问要不要先压缩（`request_user_dialog`），按设置答或问人
    claude.request(
        json!({
            "subtype": "initialize",
            "hooks": null,
            "supportedDialogKinds": [RESUME_DIALOG],
        }),
        Pending::Init,
    )?;
    if start.prefs.compact_at > 0 {
        claude.request(window_request(start.prefs.compact_at), Pending::Window)?;
    }
    Ok(claude)
}

/// 新建会话页列模型用：启动一次、问 `initialize`，读完就结束。
pub(crate) fn probe(command: &str) -> Result<Caps> {
    let start = StartArgs {
        command: command.to_string(),
        cwd: std::path::PathBuf::from(fr_core::dir::home()),
        term: String::new(),
        model: String::new(),
        effort: String::new(),
        mode: String::new(),
        tier: String::new(),
        resume: String::new(),
        prefs: Prefs::default(),
    };
    let (tree, pipes) = spawn(&start, &no_mcp_args())?;
    let killer = tree.killer();
    let mut stdin = pipes.stdin.context(tr("无法获取标准输入"))?;
    let stdout = pipes.stdout.context(tr("无法获取标准输出"))?;
    let mut stderr = pipes.stderr.context(tr("无法获取标准错误"))?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in crate::launch_env::json_lines(stdout) {
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if value["type"] == "control_response" && value["response"]["request_id"] == "init" {
                let _ = tx.send(value["response"].clone());
                return;
            }
        }
    });
    std::thread::spawn(move || {
        let _ = tree.wait();
    });
    let request = json!({
        "type": "control_request",
        "request_id": "init",
        "request": { "subtype": "initialize", "hooks": null },
    });
    let written = writeln!(stdin, "{request}").and_then(|()| stdin.flush());
    let answer = written.ok().and_then(|()| rx.recv_timeout(PROBE_WAIT).ok());
    killer.kill();
    let Some(response) = answer else {
        return Err(no_answer(&mut stderr));
    };
    if response["subtype"] == "error" {
        bail!("{}", response["error"].as_str().unwrap_or_default());
    }
    Ok(caps(&response["response"], &[]))
}

/// 记下标准错误的最后几行（按字节读，照 `decode` 解：中文 Windows 上报错是 GBK 的，见
/// [`crate::launch_env::lines_with`]）。
fn keep_stderr(from: impl std::io::Read, tail: &Mutex<Vec<String>>, decode: fn(&[u8]) -> String) {
    for line in crate::launch_env::lines_with(from, decode) {
        let line = line.trim();
        if line.is_empty() || crate::launch_env::noise(line) {
            continue;
        }
        crate::launch_env::keep_line(tail, line.to_string());
    }
}

/// 启动的程序没回答：标准错误的最后几行，没有就是「Claude 没有回应」。按字节读，照系统的编码解
/// （读成 UTF-8 的话，有一个字节不对就全丢了）。
fn no_answer(stderr: &mut impl std::io::Read) -> anyhow::Error {
    let mut bytes = Vec::new();
    let _ = stderr.read_to_end(&mut bytes);
    let text = crate::launch_env::text_of(&bytes);
    let tail: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty() && !crate::launch_env::noise(line))
        .rev()
        .take(3)
        .collect();
    match tail.is_empty() {
        true => anyhow::anyhow!("{}", tr("Claude 未响应")),
        false => anyhow::anyhow!("{}", tail.into_iter().rev().collect::<Vec<_>>().join("\n")),
    }
}

/// 额度（`quota.get`，见 `quota.rs`）：启动一次，`initialize` 以后问 `get_usage`（不花额度），
/// 返回两个回答。
pub(crate) fn usage(command: &str) -> Result<(Value, Value)> {
    let start = StartArgs {
        command: command.to_string(),
        cwd: std::path::PathBuf::from(fr_core::dir::home()),
        term: String::new(),
        model: String::new(),
        effort: String::new(),
        mode: String::new(),
        tier: String::new(),
        resume: String::new(),
        prefs: Prefs::default(),
    };
    let (tree, pipes) = spawn(&start, &no_mcp_args())?;
    let killer = tree.killer();
    let mut stdin = pipes.stdin.context(tr("无法获取标准输入"))?;
    let stdout = pipes.stdout.context(tr("无法获取标准输出"))?;
    let mut stderr = pipes.stderr.context(tr("无法获取标准错误"))?;
    let (tx, rx) = mpsc::channel::<Value>();
    std::thread::spawn(move || {
        for line in crate::launch_env::json_lines(stdout) {
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if value["type"] == "control_response" && tx.send(value["response"].clone()).is_err() {
                return;
            }
        }
    });
    std::thread::spawn(move || {
        let _ = tree.wait();
    });
    let mut ask = |id: &str, request: Value| -> Option<Value> {
        let line = json!({ "type": "control_request", "request_id": id, "request": request });
        writeln!(stdin, "{line}")
            .and_then(|()| stdin.flush())
            .ok()?;
        let deadline = std::time::Instant::now() + PROBE_WAIT;
        loop {
            let left = deadline.checked_duration_since(std::time::Instant::now())?;
            let response = rx.recv_timeout(left).ok()?;
            if response["request_id"] == id {
                return Some(response);
            }
        }
    };
    let init = ask("init", json!({ "subtype": "initialize", "hooks": null }));
    let usage = match &init {
        Some(init) if init["subtype"] != "error" => ask("usage", json!({ "subtype": "get_usage" })),
        _ => None,
    };
    killer.kill();
    let Some(init) = init else {
        return Err(no_answer(&mut stderr));
    };
    for response in [Some(&init), usage.as_ref()].into_iter().flatten() {
        if response["subtype"] == "error" {
            bail!("{}", response["error"].as_str().unwrap_or_default());
        }
    }
    let usage = usage.ok_or_else(|| anyhow::anyhow!("{}", tr("Claude 未响应")))?;
    Ok((init["response"].clone(), usage["response"].clone()))
}

/// `initialize` 回的 → 模型、模式、命令。`slash` 是 `system/init` 里列的命令名（没有说明的也列）。
fn caps(init: &Value, slash: &[String]) -> Caps {
    let models: Vec<Model> = init["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|model| {
            let id = model["value"].as_str()?.to_string();
            let efforts = match model["supportsEffort"].as_bool() {
                Some(true) => strings(&model["supportedEffortLevels"]),
                _ => Vec::new(),
            };
            // 说明由客户端按语言给（Claude Code 只有英文的「同一模型、输出更快」）
            let tiers = match model["supportsFastMode"].as_bool() {
                Some(true) => vec![Tier {
                    id: FAST.to_string(),
                    name: "Fast".to_string(),
                    detail: String::new(),
                }],
                _ => Vec::new(),
            };
            Some(Model {
                default: id == "default",
                name: model["displayName"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                detail: model["description"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                efforts,
                tiers,
                id,
                ..Default::default()
            })
        })
        .collect();
    let auto = init["models"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|model| model["supportsAutoMode"].as_bool() == Some(true));
    let current = our_mode(
        init["current_permission_mode"]
            .as_str()
            .unwrap_or("default"),
    );
    let mut modes: Vec<Mode> = ["supervised", "edits"]
        .into_iter()
        .chain(auto.then_some("auto"))
        .chain((!root()).then_some("full"))
        .chain(["plan"])
        .map(|id| Mode {
            id: id.to_string(),
            default: id == current,
        })
        .collect();
    if !modes.iter().any(|mode| mode.default)
        && let Some(first) = modes.first_mut()
    {
        first.default = true;
    }
    let mut commands: Vec<Command> = init["commands"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|command| {
            Some(Command {
                name: command["name"].as_str()?.to_string(),
                detail: command["description"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                hint: command["argumentHint"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                skill: false,
            })
        })
        .collect();
    for name in slash {
        if !commands.iter().any(|command| &command.name == name) {
            commands.push(Command {
                name: name.clone(),
                ..Default::default()
            });
        }
    }
    commands.sort_by(|a, b| a.name.cmp(&b.name));
    Caps {
        models,
        modes,
        commands,
        ..Default::default()
    }
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

/// 我们发出去、等回答的请求。
enum Pending {
    Init,
    Context,
    /// 一轮结束后问的额度（交给 `quota.rs`）
    Usage,
    Model(String),
    Mode(String),
    Effort(String),
    Tier(String),
    Interrupt,
    /// 自动压缩阈值（`autoCompactWindow`）
    Window,
}

struct Claude {
    inner: Mutex<Inner>,
    killer: fr_core::exec::Killer,
    killed: AtomicBool,
    sink: Sink,
}

struct Inner {
    stdin: ChildStdin,
    handler: Handler,
}

impl Inner {
    fn write(&mut self, value: &Value) -> Result<()> {
        let mut line = serde_json::to_vec(value)?;
        line.push(b'\n');
        self.stdin
            .write_all(&line)
            .and_then(|()| self.stdin.flush())
            .context(tr("程序已退出"))
    }
}

impl Claude {
    fn request(&self, request: Value, pending: Pending) -> Result<()> {
        let mut inner = lock(&self.inner);
        inner.handler.next_request += 1;
        let id = format!("k{}", inner.handler.next_request);
        inner.handler.pending.insert(id.clone(), pending);
        inner.write(&json!({
            "type": "control_request",
            "request_id": id,
            "request": request,
        }))
    }

    fn on_line(&self, value: &Value) {
        self.sink.alive();
        let mut inner = lock(&self.inner);
        let replies = inner.handler.on_line(&self.sink, value);
        let context = std::mem::take(&mut inner.handler.want_context);
        for reply in replies {
            let _ = inner.write(&reply);
        }
        drop(inner);
        if context {
            let _ = self.request(json!({ "subtype": "get_context_usage" }), Pending::Context);
            let _ = self.request(json!({ "subtype": "get_usage" }), Pending::Usage);
        }
    }
}

impl Driver for Claude {
    fn send(&self, message: &Message, how: Delivery) -> Result<()> {
        let mut content = vec![];
        for image in &message.images {
            content.push(json!({
                "type": "image",
                "source": {
                    "type": "base64",
                    "media_type": image.image.mime,
                    "data": fr_core::b64::encode(&image.bytes),
                },
            }));
        }
        if !message.text.is_empty() {
            content.push(json!({ "type": "text", "text": message.text }));
        }
        let mut inner = lock(&self.inner);
        let handler = &mut inner.handler;
        match how {
            Delivery::Queue => handler.queued.push(message.id.clone()),
            Delivery::Start => {
                handler.turn_ids = vec![message.id.clone()];
                handler.unattended = message.unattended;
            }
            Delivery::Steer => handler.turn_ids.push(message.id.clone()),
        }
        inner.write(&json!({
            "type": "user",
            "uuid": message.id,
            "message": { "role": "user", "content": content },
            "parent_tool_use_id": null,
            "session_id": "",
        }))
    }

    fn answer(&self, ask: &Ask, answer: &Answer) -> Result<()> {
        let mut inner = lock(&self.inner);
        if inner.handler.dialog.as_deref() == Some(ask.id.as_str()) {
            let compact = answer.choice == fr_core::agent::COMPACT;
            inner.write(&dialog_reply(&ask.id, compact))?;
            inner.handler.dialog = None;
            return Ok(());
        }
        let pending = inner
            .handler
            .asks
            .remove(&ask.id)
            .context(tr("此问题已回答"))?;
        let response = permission_response(&pending, ask, answer);
        let denied = response["behavior"] == "deny";
        let written = inner.write(&json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": ask.id,
                "response": response,
            },
        }));
        // 没写进去：放回待答，卡片还能再点（同 OpenCode）
        match (&written, denied) {
            (Ok(()), true) => {
                inner.handler.declined.insert(pending.tool_use_id.clone());
            }
            (Ok(()), false) => {}
            (Err(_), _) => {
                inner.handler.asks.insert(ask.id.clone(), pending);
            }
        }
        written
    }

    /// 只停这一轮：带上这一轮的话（第一句一定带上，其余带最近的），排着的话照样接着做。旧版本不认
    /// `for_user_message_uuids`，照旧停下在做的。
    fn interrupt(&self) -> Result<()> {
        let request = {
            let mut inner = lock(&self.inner);
            inner.handler.interrupted = true;
            interrupt_request(&inner.handler.turn_ids)
        };
        self.request(request, Pending::Interrupt)
    }

    fn set(&self, set: &Set) -> Result<()> {
        if let Some(model) = &set.model {
            self.request(
                json!({ "subtype": "set_model", "model": model }),
                Pending::Model(model.clone()),
            )?;
        }
        if let Some(mode) = &set.mode {
            let native = native_mode(mode).context(tr("不支持的权限模式"))?;
            self.request(
                json!({ "subtype": "set_permission_mode", "mode": native }),
                Pending::Mode(mode.clone()),
            )?;
        }
        if let Some(effort) = &set.effort {
            let level = match effort.as_str() {
                "" => Value::Null,
                level => json!(level),
            };
            self.request(
                json!({ "subtype": "apply_flag_settings", "settings": { "effortLevel": level } }),
                Pending::Effort(effort.clone()),
            )?;
        }
        if let Some(tier) = &set.tier {
            self.request(
                json!({ "subtype": "apply_flag_settings", "settings": { "fastMode": tier == FAST } }),
                Pending::Tier(tier.clone()),
            )?;
        }
        Ok(())
    }

    fn kill(&self) {
        self.killed.store(true, Ordering::SeqCst);
        self.killer.kill();
    }

    fn process(&self) -> Option<(u32, bool)> {
        self.killer.pid().map(|pid| (pid, true))
    }

    /// 自动压缩阈值马上改（`autoCompactWindow`，跟随程序的设置就清掉 Kuai 设的）；问要不要压缩时
    /// 按新的答。
    fn prefs(&self, prefs: Prefs) {
        let window = {
            let mut inner = lock(&self.inner);
            let changed = inner.handler.prefs.compact_at != prefs.compact_at;
            inner.handler.prefs = prefs;
            changed
        };
        if window {
            let _ = self.request(window_request(prefs.compact_at), Pending::Window);
        }
    }
}

/// 停止这一轮：带上这一轮的话（第一句一定带上，其余带最近的，一共最多 [`STOP_IDS`] 句）。
fn interrupt_request(ids: &[String]) -> Value {
    let mut request = json!({ "subtype": "interrupt" });
    if let Some(first) = ids.first() {
        let rest = ids.len().saturating_sub(STOP_IDS - 1).max(1);
        let mut named = vec![first.clone()];
        named.extend(ids[rest..].iter().cloned());
        request["for_user_message_uuids"] = json!(named);
    }
    request
}

/// 设自动压缩阈值（`autoCompactWindow`，token）；0 是清掉 Kuai 设的，用 Claude Code 自己的设置。
fn window_request(compact_at: u64) -> Value {
    let window = match compact_at {
        0 => Value::Null,
        at => json!(at),
    };
    json!({ "subtype": "apply_flag_settings", "settings": { "autoCompactWindow": window } })
}

/// 回答要不要先压缩（`request_user_dialog`）：压缩后继续，或保留全部接着做。
fn dialog_reply(id: &str, compact: bool) -> Value {
    json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": id,
            "response": {
                "behavior": "completed",
                "result": if compact { "compact" } else { "continue" },
            },
        },
    })
}

/// 逐字输出时开的一块。
struct Block {
    id: String,
    message: String,
    kind: BlockKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BlockKind {
    Text,
    Thinking,
    Tool,
}

/// 等用户回答的一次工具调用。
struct PendingAsk {
    tool: String,
    input: Value,
    suggestions: Vec<Value>,
    tool_use_id: String,
}

/// 读 Claude Code 的输出、改会话（不碰进程，测试直接喂一行行 JSON）。
#[derive(Default)]
struct Handler {
    next_request: u64,
    pending: HashMap<String, Pending>,
    asks: HashMap<String, PendingAsk>,
    /// 逐字输出的块：块序号 → 哪一条
    blocks: HashMap<u64, Block>,
    /// 没有逐字输出的块编到几了
    extra: u64,
    /// 现在这条回复的编号
    message: String,
    /// 排着队、还没交出去的话
    queued: Vec<String>,
    /// 用户拒绝了的工具调用
    declined: std::collections::HashSet<String>,
    /// 这一轮里按过停止
    interrupted: bool,
    /// `system/init` 列的命令名
    slash: Vec<String>,
    init: Value,
    /// 一轮结束了，要问一次上下文用了多少
    want_context: bool,
    /// 这一轮是用量到上限停下的
    limited: bool,
    /// 最近一次被拒的那项用量：哪一项（[`Limit::name`]）、什么时候重置（1970 年以来的秒数）。只
    /// 认被拒的，别的项的用量报告不覆盖它
    rejected: Option<(String, Option<u64>)>,
    /// 到上限停下了，还没等到重置的时刻：那一条的编号（知道了时刻再改它）
    await_reset: Option<String>,
    /// 会话的设置：程序问要不要压缩时按它答，自动压缩阈值
    prefs: Prefs,
    /// 这一轮的第一句是没人在看时替他说的（到点自动继续）：程序问要不要压缩时不等人
    unattended: bool,
    /// 这一轮说的话（发给 Claude Code 的 `uuid`）：认 `result` 是不是这一轮的，停止只停这一轮
    turn_ids: Vec<String>,
    /// 这一轮有回答（没有的用 `result` 的话补上）
    said: bool,
    /// 程序报的接口出错（带 `error` 的那条合成的回复）：出错的那一条用它的话、归类，不当回答显示
    api_error: Option<(String, Fail)>,
    /// 在问要不要压缩（`request_user_dialog`）的那件事的编号
    dialog: Option<String>,
    /// 用户选了快速（开会话时或之后换的），还没说过为什么用不了
    wanted_fast: bool,
    /// 开会话的预设命令（额度按它找是哪个登录）
    command: String,
}

impl Handler {
    /// 处理一行。返回要写回去的。
    fn on_line(&mut self, sink: &Sink, value: &Value) -> Vec<Value> {
        let mut replies = Vec::new();
        // 子任务（Task）里的消息不画
        let nested = !value["parent_tool_use_id"].is_null();
        match value["type"].as_str().unwrap_or_default() {
            "system" => self.on_system(sink, value),
            "stream_event" if !nested => self.on_stream(sink, &value["event"]),
            "assistant" if !nested => {
                if value["error"] == "rate_limit" {
                    self.limited = true;
                }
                // 接口出错时合成的那条回复：记下，这一轮结束时写成出错的一条（不当回答）
                if let Some(error) = value["error"].as_str()
                    && value["message"]["model"] == "<synthetic>"
                {
                    let text = message_text(&value["message"]);
                    if !text.is_empty() {
                        let fail = error_fail(error, api_status(&text));
                        self.api_error = Some((text, fail));
                        return replies;
                    }
                }
                self.on_assistant(sink, &value["message"])
            }
            "user" => self.on_user(sink, value, nested),
            "result" => self.on_result(sink, value),
            "rate_limit_event" => {
                let info = &value["rate_limit_info"];
                on_rate_limit(sink, info);
                let Some((name, at)) = rejected_limit(info) else {
                    return replies;
                };
                // 上一轮到上限停下、当时还不知道是哪一项、什么时候重置的：现在知道了（又开始了一轮的
                // 不算）
                match self.await_reset.take() {
                    Some(id) if sink.current().turn.is_none() => {
                        if let Some(mut item) = sink.get(&id)
                            && let Body::Error { limit, resets, .. } = &mut item.body
                        {
                            *limit = name;
                            *resets = at;
                            sink.item(item);
                        }
                        if let Some(at) = at {
                            sink.limit_reset(at);
                        }
                    }
                    _ => self.rejected = Some((name, at)),
                }
            }
            "control_request" => {
                if let Some(reply) = self.on_control(sink, value) {
                    replies.push(reply);
                }
            }
            "control_cancel_request" => {
                let id = value["request_id"].as_str().unwrap_or_default();
                let dialog = self.dialog.as_deref() == Some(id);
                if dialog {
                    self.dialog = None;
                }
                if self.asks.remove(id).is_some() || dialog {
                    sink.answered(id);
                }
            }
            "control_response" => self.on_response(sink, &value["response"]),
            _ => {}
        }
        replies
    }

    fn on_system(&mut self, sink: &Sink, value: &Value) {
        match value["subtype"].as_str().unwrap_or_default() {
            "init" => {
                let session = value["session_id"].as_str().unwrap_or_default().to_string();
                let mode = value["permissionMode"].as_str().map(our_mode);
                let resolved = value["model"].as_str().unwrap_or_default().to_string();
                let slash = strings(&value["slash_commands"]);
                if slash != self.slash && !self.init.is_null() {
                    self.slash = slash;
                    sink.caps(caps(&self.init, &self.slash));
                } else {
                    self.slash = slash;
                }
                // 排着队的话：Claude Code 没回显（旧版本）时，下一轮开始就是交出去了
                if sink.current().turn.is_none() && !self.queued.is_empty() {
                    let id = self.queued.remove(0);
                    self.turn_ids = vec![id.clone()];
                    sink.delivered(&id);
                }
                let init = self.init.clone();
                sink.info(|info| {
                    if !session.is_empty() {
                        info.session = session.clone();
                    }
                    if let Some(mode) = mode {
                        info.mode = mode.to_string();
                    }
                    if info.model.is_empty() {
                        info.model = model_value(&init, &resolved);
                    }
                });
                on_fast_mode(sink, value);
            }
            "status" => {
                if let Some(mode) = value["permissionMode"].as_str() {
                    let mode = our_mode(mode);
                    sink.info(|info| info.mode = mode.to_string());
                }
                // 压缩中：`status` 是 compacting，压完（成不成）换成别的或 null
                if value.get("status").is_some() {
                    sink.compacting(value["status"] == "compacting");
                }
            }
            "compact_boundary" => {
                let meta = &value["compact_metadata"];
                let before = meta["pre_tokens"].as_u64();
                let after = meta["post_tokens"].as_u64();
                sink.note(
                    None,
                    fr_core::agent_view::compacted_note(before, after),
                    false,
                );
                sink.compacting(false);
                if let Some(used) = after {
                    sink.info(|info| {
                        if let Some(context) = &mut info.context {
                            context.used = used;
                        }
                    });
                }
            }
            // 接口出错、隔一会儿重试：写原因、几秒后、第几次
            "api_retry" => {
                let status = value["error_status"].as_u64();
                let error = value["error"].as_str().unwrap_or_default();
                let delay = value["retry_delay_ms"].as_u64();
                sink.retry(Retry {
                    attempt: value["attempt"].as_u64().unwrap_or(1) as u32,
                    max: value["max_retries"].as_u64().unwrap_or(0) as u32,
                    at: delay.map(|ms| now_ms() + ms),
                    fail: error_fail(error, status),
                });
            }
            _ => {}
        }
    }

    fn on_stream(&mut self, sink: &Sink, event: &Value) {
        match event["type"].as_str().unwrap_or_default() {
            "message_start" => {
                self.message = event["message"]["id"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                self.blocks.clear();
                self.await_reset = None;
                sink.begin_turn();
            }
            "content_block_start" => {
                let index = event["index"].as_u64().unwrap_or(0);
                let block = &event["content_block"];
                let (id, kind, body) = match block["type"].as_str().unwrap_or_default() {
                    "text" => {
                        self.said = true;
                        (
                            format!("{}:{index}", self.message),
                            BlockKind::Text,
                            Body::Assistant {
                                text: String::new(),
                            },
                        )
                    }
                    "thinking" => (
                        format!("{}:{index}", self.message),
                        BlockKind::Thinking,
                        Body::Reasoning {
                            text: String::new(),
                        },
                    ),
                    "tool_use" => {
                        let id = block["id"].as_str().unwrap_or_default().to_string();
                        let name = block["name"].as_str().unwrap_or_default();
                        (id, BlockKind::Tool, tool_body(name, &json!({})))
                    }
                    _ => return,
                };
                if id.is_empty() {
                    return;
                }
                self.blocks.insert(
                    index,
                    Block {
                        id: id.clone(),
                        message: self.message.clone(),
                        kind,
                    },
                );
                if sink.get(&id).is_none() {
                    sink.item(sink.new_item(id, ItemStatus::Running, body));
                }
            }
            "content_block_delta" => {
                let index = event["index"].as_u64().unwrap_or(0);
                let Some(id) = self.blocks.get(&index).map(|block| &block.id) else {
                    return;
                };
                let delta = &event["delta"];
                let text = match delta["type"].as_str().unwrap_or_default() {
                    "text_delta" => delta["text"].as_str(),
                    "thinking_delta" => delta["thinking"].as_str(),
                    _ => None,
                };
                if let Some(text) = text {
                    sink.append(id, text);
                }
            }
            _ => {}
        }
    }

    /// 整块：文字、思考做完了；工具调用的参数齐了。
    fn on_assistant(&mut self, sink: &Sink, message: &Value) {
        let id = message["id"].as_str().unwrap_or_default().to_string();
        // `/usage` 这类本地命令的输出不是模型写的 Markdown，是按行排好的
        let local = message["model"] == "<synthetic>";
        for block in message["content"].as_array().into_iter().flatten() {
            let (item_id, body, status) = match block["type"].as_str().unwrap_or_default() {
                "text" => {
                    let text = block["text"].as_str().unwrap_or_default();
                    self.said = true;
                    (
                        self.block_id(sink, &id, BlockKind::Text),
                        Body::Assistant {
                            text: match local {
                                true => keep_lines(text),
                                false => text.to_string(),
                            },
                        },
                        ItemStatus::Done,
                    )
                }
                "thinking" => (
                    self.block_id(sink, &id, BlockKind::Thinking),
                    Body::Reasoning {
                        text: block["thinking"].as_str().unwrap_or_default().to_string(),
                    },
                    ItemStatus::Done,
                ),
                "tool_use" => {
                    let name = block["name"].as_str().unwrap_or_default();
                    (
                        block["id"].as_str().unwrap_or_default().to_string(),
                        tool_body(name, &block["input"]),
                        ItemStatus::Running,
                    )
                }
                _ => continue,
            };
            if item_id.is_empty() {
                continue;
            }
            let mut item = match sink.get(&item_id) {
                Some(mut item) => {
                    item.body = body;
                    item.status = status;
                    item
                }
                None => sink.new_item(item_id, status, body),
            };
            if status == ItemStatus::Done {
                item.end = Some(now_ms());
            }
            sink.item(item);
        }
    }

    /// 整块消息里的文字、思考对应的条：逐字输出时开过的同类块里第一个还没做完的；没有逐字输出的
    /// 编一个。Claude Code 把一条回复的各块分几次发，每次 `content` 里只有那一块，按块序号认不了。
    fn block_id(&mut self, sink: &Sink, message: &str, kind: BlockKind) -> String {
        let mut open: Vec<(u64, String)> = self
            .blocks
            .iter()
            .filter(|(_, block)| block.kind == kind && block.message == message)
            .map(|(index, block)| (*index, block.id.clone()))
            .collect();
        open.sort();
        for (_, id) in open {
            if sink.get(&id).is_some_and(|item| item.running()) {
                return id;
            }
        }
        self.extra += 1;
        format!("{message}:x{}", self.extra)
    }

    fn on_user(&mut self, sink: &Sink, value: &Value, nested: bool) {
        // 排着队的话交出去了
        if value["isReplay"].as_bool() == Some(true) {
            if let Some(uuid) = value["uuid"].as_str()
                && let Some(at) = self.queued.iter().position(|id| id == uuid)
            {
                self.queued.remove(at);
                // 在做的这一轮里交出去的并进这一轮（停止时一起带上），闲着的开新的一轮
                match sink.current().turn {
                    Some(_) => self.turn_ids.push(uuid.to_string()),
                    None => self.turn_ids = vec![uuid.to_string()],
                }
                sink.delivered(uuid);
                return;
            }
            // `/model` 这类本地命令的输出
            if let Some(text) = value["message"]["content"].as_str()
                && let Some(out) = local_output(text)
            {
                let id = sink.local_id();
                let mut item = sink.new_item(
                    id,
                    ItemStatus::Done,
                    Body::Notice {
                        text: out,
                        warn: false,
                    },
                );
                item.end = Some(item.at);
                sink.item(item);
            }
            return;
        }
        if nested {
            return;
        }
        let meta: HashMap<&str, &Value> = value["tool_result_meta"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|meta| Some((meta["id"].as_str()?, meta)))
            .collect();
        for block in value["message"]["content"].as_array().into_iter().flatten() {
            if block["type"] != "tool_result" {
                continue;
            }
            let id = block["tool_use_id"].as_str().unwrap_or_default();
            let Some(mut item) = sink.get(id) else {
                continue;
            };
            let error = block["is_error"].as_bool() == Some(true);
            let declined = self.declined.remove(id)
                || meta.get(id).is_some_and(|meta| {
                    matches!(
                        meta["non_execution_kind"].as_str(),
                        Some("user-rejected" | "permission-rule")
                    )
                });
            let text = result_text(&block["content"]);
            apply_result(&mut item.body, &text, &value["tool_use_result"], error);
            item.status = match (declined, error) {
                (true, _) => ItemStatus::Declined,
                (false, true) => ItemStatus::Failed,
                (false, false) => ItemStatus::Done,
            };
            item.end = Some(now_ms());
            sink.item(item);
        }
    }

    /// 这个 `result` 是不是这一轮的：后台任务的通知那种（`num_turns` 是 0）不是；说了是哪几句话的，
    /// 得有这一轮的一句。没说的（旧版本）、这一轮是程序自己开的，都算。
    fn ours(&self, value: &Value) -> bool {
        let human = value["origin"]["kind"]
            .as_str()
            .is_none_or(|kind| kind == "human");
        if !human && value["num_turns"].as_u64() == Some(0) {
            return false;
        }
        let mut ids: Vec<&str> = (value["user_message_uuids"].as_array().into_iter().flatten())
            .filter_map(Value::as_str)
            .collect();
        if ids.is_empty()
            && let Some(id) = value["user_message_uuid"].as_str()
        {
            ids.push(id);
        }
        match (self.turn_ids.is_empty(), ids.is_empty()) {
            (true, _) => true,
            (false, true) => human,
            (false, false) => ids
                .iter()
                .any(|id| self.turn_ids.iter().any(|ours| ours == id)),
        }
    }

    fn on_result(&mut self, sink: &Sink, value: &Value) {
        self.want_context = true;
        self.context_window(sink, value);
        if !self.ours(value) {
            on_fast_mode(sink, value);
            return;
        }
        let error = value["is_error"].as_bool() == Some(true) || self.api_error.is_some();
        let stopped = match value["terminal_reason"].as_str() {
            Some(reason) => reason.starts_with("aborted"),
            None => self.interrupted,
        };
        // 用量到上限（报了哪一项被拒，或原话这么说）；只是请求太频繁的按请求失败
        let rejected = self.rejected.take();
        if self.limited
            && rejected.is_none()
            && !(self.api_error.as_ref()).is_some_and(|(text, _)| usage_limit_text(text))
        {
            self.limited = false;
            if let Some((_, fail)) = &mut self.api_error {
                *fail = Fail::RateLimited;
            }
        }
        let end = match (stopped, error || self.limited) {
            (true, _) => TurnEnd::Stopped,
            (false, true) => TurnEnd::Failed,
            (false, false) => TurnEnd::Done,
        };
        // 没有回答（输出没逐条报出来）：用 `result` 的话
        let answer = value["result"]
            .as_str()
            .filter(|text| !text.trim().is_empty());
        if end == TurnEnd::Done
            && !self.said
            && value["num_turns"].as_u64().unwrap_or(0) > 0
            && let Some(text) = answer
        {
            let mut item = sink.new_item(
                sink.local_id(),
                ItemStatus::Done,
                Body::Assistant {
                    text: text.to_string(),
                },
            );
            item.end = Some(item.at);
            sink.item(item);
        }
        let mut limit_item = None;
        if end == TurnEnd::Failed {
            let (text, fail) = match self.api_error.take() {
                Some((text, fail)) => (text, fail),
                None => {
                    let text = answer
                        .map(str::to_string)
                        .or_else(|| value["errors"].as_array().map(|e| join_strings(e)))
                        .filter(|text| !text.trim().is_empty())
                        .unwrap_or_else(|| tr("未知错误").to_string());
                    let fail = result_fail(value, &text);
                    (text, fail)
                }
            };
            let mut body = Body::failure(text, fail);
            if let Body::Error {
                fail,
                retries,
                limit,
                resets,
                ..
            } = &mut body
            {
                if self.limited {
                    *fail = Fail::Limit;
                    if let Some((name, at)) = rejected.clone() {
                        *limit = name;
                        *resets = at;
                    }
                } else if fail.transient() {
                    *retries = sink.retries();
                }
            }
            let id = sink.local_id();
            let mut item = sink.new_item(id.clone(), ItemStatus::Failed, body);
            item.end = Some(item.at);
            sink.item(item);
            limit_item = self.limited.then_some(id);
        }
        for id in self.asks.keys() {
            sink.answered(id);
        }
        self.asks.clear();
        if let Some(id) = self.dialog.take() {
            sink.answered(&id);
        }
        self.interrupted = false;
        self.turn_ids.clear();
        self.said = false;
        self.unattended = false;
        self.api_error = None;
        sink.end_turn(end);
        self.on_fast_result(sink, value);
        // 用量到上限停下的：重置后自动接着做；还不知道什么时候重置的，等报了再定
        self.await_reset = None;
        if std::mem::take(&mut self.limited)
            && let Some(id) = limit_item
        {
            match rejected {
                Some((_, Some(at))) => sink.limit_reset(at),
                Some((_, None)) => {}
                None => self.await_reset = Some(id),
            }
        }
    }

    /// 上下文窗口多大（`result` 的 `modelUsage` 报的）。
    fn context_window(&self, sink: &Sink, value: &Value) {
        if let Some(window) = value["modelUsage"]
            .as_object()
            .and_then(|usage| usage.values().find_map(|m| m["contextWindow"].as_u64()))
        {
            sink.info(|info| {
                let used = info.context.map_or(0, |c| c.used);
                info.context = Some(fr_core::agent::Context { used, max: window });
            });
        }
    }

    /// 一轮结束（已经写了这一轮的结尾）时报的快速模式状态。选了快速、Claude Code 说用不了的（账号没开
    /// 额外用量、组织关了……），在这一轮后面单独写一句原因：写在一轮里会排在回答后面，回答就被当成
    /// 过程折起来了。同一次选择只说一次。
    fn on_fast_result(&mut self, sink: &Sink, value: &Value) {
        on_fast_mode(sink, value);
        if !self.wanted_fast || value["fast_mode_state"] != "off" {
            return;
        }
        let Some(text) = fast_off_text(value["fast_mode_disabled_reason"].as_str()) else {
            return;
        };
        self.wanted_fast = false;
        let id = sink.local_id();
        let mut item = sink.new_item(
            id,
            ItemStatus::Done,
            Body::Notice {
                text: text.to_string(),
                warn: true,
            },
        );
        item.end = Some(item.at);
        sink.item(item);
    }

    fn on_control(&mut self, sink: &Sink, value: &Value) -> Option<Value> {
        let id = value["request_id"].as_str().unwrap_or_default().to_string();
        let request = &value["request"];
        if request["subtype"] == "request_user_dialog" {
            return self.on_dialog(sink, id, request);
        }
        if request["subtype"] != "can_use_tool" {
            return Some(json!({
                "type": "control_response",
                "response": {
                    "subtype": "error",
                    "request_id": id,
                    "error": format!("unsupported request {}", request["subtype"]),
                },
            }));
        }
        let tool = request["tool_name"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let input = request["input"].clone();
        let tool_use_id = request["tool_use_id"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let suggestions = request["permission_suggestions"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let kind = match tool.as_str() {
            "AskUserQuestion" => AskKind::Question {
                questions: questions(&input),
            },
            "ExitPlanMode" => AskKind::Plan {
                text: input["plan"].as_str().unwrap_or_default().to_string(),
                choices: vec![
                    choice("allow", ChoiceKind::Allow, ""),
                    choice("edits", ChoiceKind::Session, ""),
                    choice("deny", ChoiceKind::Deny, ""),
                ],
            },
            _ => {
                let mut choices = vec![choice("allow", ChoiceKind::Allow, "")];
                for (n, suggestion) in suggestions.iter().enumerate() {
                    let kind = match suggestion["destination"].as_str() {
                        Some("session") | None => ChoiceKind::Session,
                        _ => ChoiceKind::Always,
                    };
                    choices.push(choice(
                        &format!("s{n}"),
                        kind,
                        &suggestion_label(suggestion),
                    ));
                }
                choices.push(choice("deny", ChoiceKind::Deny, ""));
                AskKind::Approve {
                    title: request["display_name"]
                        .as_str()
                        .unwrap_or(&tool)
                        .to_string(),
                    detail: request["description"]
                        .as_str()
                        .filter(|text| *text != input["description"].as_str().unwrap_or("\0"))
                        .unwrap_or_default()
                        .to_string(),
                    choices,
                    custom: false,
                }
            }
        };
        // 要批准的那次调用还没画出来（参数还没到）时补一条
        if !tool_use_id.is_empty() && sink.get(&tool_use_id).is_none() {
            sink.item(sink.new_item(
                tool_use_id.clone(),
                ItemStatus::Running,
                tool_body(&tool, &input),
            ));
        }
        self.asks.insert(
            id.clone(),
            PendingAsk {
                tool,
                input,
                suggestions,
                tool_use_id: tool_use_id.clone(),
            },
        );
        sink.ask(Ask {
            id,
            item: tool_use_id,
            kind,
        });
        None
    }

    /// 恢复闲置的长对话前问要不要先压缩：设置是压缩后继续、保留全部的直接答；每次询问的问人，没人在看
    /// （到点自动继续）的按保留全部答。别的询问回取消。
    fn on_dialog(&mut self, sink: &Sink, id: String, request: &Value) -> Option<Value> {
        let kind = (request["dialog_kind"].as_str()).or(request["dialogKind"].as_str());
        if kind != Some(RESUME_DIALOG) {
            return Some(json!({
                "type": "control_response",
                "response": {
                    "subtype": "success",
                    "request_id": id,
                    "response": { "behavior": "cancelled" },
                },
            }));
        }
        match (self.prefs.idle(), self.unattended) {
            (Idle::Compact, _) => return Some(dialog_reply(&id, true)),
            (Idle::Ask, false) => {}
            _ => return Some(dialog_reply(&id, false)),
        }
        let payload = &request["payload"];
        self.dialog = Some(id.clone());
        sink.ask(Ask {
            id,
            item: String::new(),
            kind: AskKind::Compact {
                idle: payload["sessionAgeMinutes"].as_u64().unwrap_or(0),
                tokens: payload["estimatedTokens"].as_u64().unwrap_or(0),
            },
        });
        None
    }

    fn on_response(&mut self, sink: &Sink, response: &Value) {
        let id = response["request_id"].as_str().unwrap_or_default();
        let Some(pending) = self.pending.remove(id) else {
            return;
        };
        let ok = response["subtype"] == "success";
        let body = &response["response"];
        match pending {
            Pending::Init if ok => {
                self.init = body.clone();
                sink.caps(caps(body, &self.slash));
                let version = body["claude_code_version"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                sink.info(|info| info.version = version.clone());
                // 开会话时选的（`--fast-mode on`），换成 Claude Code 报的之前记下
                self.wanted_fast = sink.current().tier == FAST;
                on_fast_mode(sink, body);
                if sink.current().status == Status::Starting {
                    sink.status(Status::Idle);
                }
            }
            Pending::Init => {
                let error = response["error"].as_str().unwrap_or_default().to_string();
                sink.info(|info| info.error = error.clone());
            }
            Pending::Context if ok => {
                let used = body["totalTokens"].as_u64().unwrap_or(0);
                let max = body["maxTokens"].as_u64().unwrap_or(0);
                if max > 0 {
                    sink.info(|info| info.context = Some(fr_core::agent::Context { used, max }));
                }
            }
            Pending::Usage if ok => {
                if let Ok(read) = super::quota::claude_read(&self.init, body) {
                    super::quota::update(
                        fr_core::program::Program::CLAUDE,
                        self.command.clone(),
                        read,
                    );
                }
            }
            Pending::Model(model) if ok => sink.info(|info| info.model = model.clone()),
            Pending::Mode(mode) if ok => sink.info(|info| info.mode = mode.clone()),
            Pending::Effort(effort) if ok => sink.info(|info| info.effort = effort.clone()),
            Pending::Tier(tier) if ok => {
                self.wanted_fast = tier == FAST;
                sink.info(|info| info.tier = tier.clone());
            }
            // 停止没碰到这一轮（这一轮已经完了，在做的是别的）：不再显示正在停止；什么也没在做的，这一轮
            // 按停下收尾（等不到它的 `result` 了）
            Pending::Interrupt if ok => match body["turn"].as_str() {
                Some("spared") => {
                    self.interrupted = false;
                    sink.not_stopping();
                }
                Some("idle") if sink.current().turn.is_some() => {
                    for id in self.asks.keys() {
                        sink.answered(id);
                    }
                    self.asks.clear();
                    self.interrupted = false;
                    self.turn_ids.clear();
                    self.said = false;
                    self.api_error = None;
                    sink.end_turn(TurnEnd::Stopped);
                }
                _ => {}
            },
            Pending::Interrupt => sink.not_stopping(),
            Pending::Model(_)
            | Pending::Mode(_)
            | Pending::Effort(_)
            | Pending::Tier(_)
            | Pending::Window => {
                let error = response["error"].as_str().unwrap_or_default().to_string();
                let id = sink.local_id();
                let mut item = sink.new_item(
                    id,
                    ItemStatus::Done,
                    Body::Notice {
                        text: error,
                        warn: true,
                    },
                );
                item.end = Some(item.at);
                sink.item(item);
            }
            _ => {}
        }
    }
}

/// `system/init` 里的模型（解析后的全名）对应列表里的哪个（`default`、`sonnet` 这样的）。
fn model_value(init: &Value, resolved: &str) -> String {
    let models = init["models"].as_array();
    models
        .into_iter()
        .flatten()
        .find(|model| model["value"] == "default" && model["resolvedModel"] == resolved)
        .or_else(|| {
            models
                .into_iter()
                .flatten()
                .find(|model| model["resolvedModel"] == resolved)
        })
        .and_then(|model| model["value"].as_str())
        .unwrap_or(resolved)
        .to_string()
}

fn choice(id: &str, kind: ChoiceKind, label: &str) -> Choice {
    Choice {
        id: id.to_string(),
        kind,
        label: label.to_string(),
    }
}

/// 「以后都允许」这类建议的说法：规则的内容（`npm test`），切换模式的写模式。
fn suggestion_label(suggestion: &Value) -> String {
    match suggestion["type"].as_str().unwrap_or_default() {
        "addRules" | "replaceRules" => suggestion["rules"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|rule| {
                rule["ruleContent"]
                    .as_str()
                    .filter(|text| !text.is_empty())
                    .unwrap_or_else(|| rule["toolName"].as_str().unwrap_or_default())
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join(", "),
        "setMode" => format!(
            "mode:{}",
            our_mode(suggestion["mode"].as_str().unwrap_or(""))
        ),
        "addDirectories" => strings(&suggestion["directories"]).join(", "),
        _ => String::new(),
    }
}

/// 回答 `can_use_tool`。
fn permission_response(pending: &PendingAsk, ask: &Ask, answer: &Answer) -> Value {
    let choice = match &ask.kind {
        AskKind::Approve { choices, .. } | AskKind::Plan { choices, .. } => {
            choices.iter().find(|choice| choice.id == answer.choice)
        }
        _ => None,
    };
    if let AskKind::Question { questions } = &ask.kind {
        if answer.answers.is_empty() {
            return deny(answer, false);
        }
        let mut answers = serde_json::Map::new();
        for (question, picked) in questions.iter().zip(&answer.answers) {
            answers.insert(question.text.clone(), json!(picked.join(", ")));
        }
        let mut input = pending.input.clone();
        input["answers"] = Value::Object(answers);
        return json!({ "behavior": "allow", "updatedInput": input });
    }
    let Some(choice) = choice else {
        return deny(answer, false);
    };
    match choice.kind {
        ChoiceKind::Deny => deny(answer, false),
        ChoiceKind::Abort => deny(answer, true),
        ChoiceKind::Allow if pending.tool == "ExitPlanMode" => json!({
            "behavior": "allow",
            "updatedInput": pending.input,
            "updatedPermissions": [{ "type": "setMode", "mode": "default", "destination": "session" }],
        }),
        ChoiceKind::Session if pending.tool == "ExitPlanMode" => json!({
            "behavior": "allow",
            "updatedInput": pending.input,
            "updatedPermissions": [{ "type": "setMode", "mode": "acceptEdits", "destination": "session" }],
        }),
        ChoiceKind::Session | ChoiceKind::Always => {
            let n: Option<usize> = choice.id.strip_prefix('s').and_then(|n| n.parse().ok());
            let suggestion = n.and_then(|n| pending.suggestions.get(n)).cloned();
            json!({
                "behavior": "allow",
                "updatedInput": pending.input,
                "updatedPermissions": suggestion.into_iter().collect::<Vec<_>>(),
            })
        }
        _ => json!({ "behavior": "allow", "updatedInput": pending.input }),
    }
}

fn deny(answer: &Answer, interrupt: bool) -> Value {
    let message = match answer.message.trim() {
        "" => "The user declined this tool use.".to_string(),
        text => text.to_string(),
    };
    let mut value = json!({ "behavior": "deny", "message": message });
    if interrupt {
        value["interrupt"] = json!(true);
    }
    value
}

/// AskUserQuestion 的问题。
fn questions(input: &Value) -> Vec<Question> {
    input["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|question| {
            let text = question["question"].as_str()?.to_string();
            Some(Question {
                id: text.clone(),
                header: question["header"].as_str().unwrap_or_default().to_string(),
                options: question["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|option| {
                        Some(QuestionOption {
                            label: option["label"].as_str()?.to_string(),
                            detail: option["description"]
                                .as_str()
                                .unwrap_or_default()
                                .to_string(),
                        })
                    })
                    .collect(),
                multi: question["multiSelect"].as_bool() == Some(true),
                other: true,
                text,
            })
        })
        .collect()
}

/// `Write` 要写的文件已经有了是改写：和现在的内容对比（等确认时就看得出改了哪些），太大的不读。
/// 没有这个文件是新建，整份都是加的。
fn write_edit(path: &str, content: &str) -> FileEdit {
    /// 改写的文件不超过这么大才读出来对比
    const DIFF_MAX: u64 = 512 * 1024;
    let Some(meta) = std::fs::metadata(path).ok().filter(|meta| meta.is_file()) else {
        return FileEdit::new(
            path.to_string(),
            EditOp::Add,
            fr_core::agent::whole_file(content),
        );
    };
    let hunks = (meta.len() <= DIFF_MAX)
        .then(|| std::fs::read_to_string(path).ok())
        .flatten()
        .map(|old| vec![fr_core::agent::replace_hunk(&old, content)])
        .unwrap_or_else(|| fr_core::agent::whole_file(content));
    FileEdit::new(path.to_string(), EditOp::Update, hunks)
}

/// 工具调用 → 一条的内容（还没有结果）。
pub(super) fn tool_body(name: &str, input: &Value) -> Body {
    let arg = |key: &str| input[key].as_str().unwrap_or_default().to_string();
    let tool = |class: ToolClass, target: String, detail: String| Body::Tool {
        class,
        name: name.to_string(),
        target,
        detail,
        input: String::new(),
        output: String::new(),
    };
    match name {
        "Bash" | "PowerShell" => Body::Command {
            command: arg("command"),
            cwd: String::new(),
            detail: arg("description"),
            output: String::new(),
            exit: None,
            background: input["run_in_background"].as_bool() == Some(true),
        },
        "Edit" => Body::Edit {
            files: vec![FileEdit::new(
                arg("file_path"),
                EditOp::Update,
                vec![fr_core::agent::replace_hunk(
                    input["old_string"].as_str().unwrap_or_default(),
                    input["new_string"].as_str().unwrap_or_default(),
                )],
            )],
            output: String::new(),
        },
        "MultiEdit" => Body::Edit {
            files: vec![FileEdit::new(
                arg("file_path"),
                EditOp::Update,
                input["edits"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|edit| {
                        fr_core::agent::replace_hunk(
                            edit["old_string"].as_str().unwrap_or_default(),
                            edit["new_string"].as_str().unwrap_or_default(),
                        )
                    })
                    .collect(),
            )],
            output: String::new(),
        },
        "Write" => Body::Edit {
            files: vec![write_edit(
                &arg("file_path"),
                input["content"].as_str().unwrap_or_default(),
            )],
            output: String::new(),
        },
        "NotebookEdit" => Body::Edit {
            files: vec![FileEdit::new(
                arg("notebook_path"),
                EditOp::Update,
                fr_core::agent::whole_file(input["new_source"].as_str().unwrap_or_default()),
            )],
            output: String::new(),
        },
        "Read" => {
            let lines = match (input["offset"].as_u64(), input["limit"].as_u64()) {
                (Some(offset), Some(limit)) => format!("{offset}-{}", offset + limit),
                (Some(offset), None) => format!("{offset}-"),
                _ => String::new(),
            };
            tool(ToolClass::Read, arg("file_path"), lines)
        }
        "Glob" => tool(ToolClass::List, arg("pattern"), arg("path")),
        "LS" => tool(ToolClass::List, arg("path"), String::new()),
        "Grep" => tool(ToolClass::Search, arg("pattern"), arg("path")),
        "WebSearch" => tool(ToolClass::Web, arg("query"), String::new()),
        "WebFetch" => tool(ToolClass::Fetch, arg("url"), String::new()),
        "Task" | "Agent" => tool(ToolClass::Agent, arg("description"), arg("subagent_type")),
        "TodoWrite" => Body::Todo {
            todos: input["todos"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|todo| Todo {
                    text: todo["content"].as_str().unwrap_or_default().to_string(),
                    state: match todo["status"].as_str() {
                        Some("completed") => TodoState::Done,
                        Some("in_progress") => TodoState::Active,
                        _ => TodoState::Pending,
                    },
                })
                .collect(),
        },
        "ExitPlanMode" => Body::Plan { text: arg("plan") },
        _ => {
            let class = match name.starts_with("mcp__") {
                true => ToolClass::Mcp,
                false => ToolClass::Other,
            };
            let target = match class {
                ToolClass::Mcp => name.trim_start_matches("mcp__").replacen("__", " · ", 1),
                _ => input
                    .as_object()
                    .and_then(|map| map.values().find_map(|v| v.as_str()))
                    .unwrap_or_default()
                    .chars()
                    .take(200)
                    .collect(),
            };
            Body::Tool {
                class,
                name: name.to_string(),
                target,
                detail: String::new(),
                input: match input.as_object().is_some_and(|map| !map.is_empty()) {
                    true => serde_json::to_string_pretty(input).unwrap_or_default(),
                    false => String::new(),
                },
                output: String::new(),
            }
        }
    }
}

/// 工具结果的文字（字符串，或者一组 `{type: text}`）。
pub(super) fn result_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// 把结果放进那一条：命令的输出、改文件的对比（Claude Code 记的 `structuredPatch`）。
pub(super) fn apply_result(body: &mut Body, text: &str, detail: &Value, error: bool) {
    match body {
        Body::Command { output, .. } => {
            let stdout = detail["stdout"].as_str().unwrap_or_default();
            let stderr = detail["stderr"].as_str().unwrap_or_default();
            let joined = match (stdout.trim().is_empty(), stderr.trim().is_empty()) {
                (false, false) => format!("{}\n{}", stdout.trim_end(), stderr.trim_end()),
                (false, true) => stdout.trim_end().to_string(),
                (true, false) => stderr.trim_end().to_string(),
                (true, true) if detail.is_object() && !error => String::new(),
                (true, true) => text.trim_end().to_string(),
            };
            *output = tail(&joined, OUTPUT_MAX);
        }
        Body::Edit { files, output } => {
            if error {
                *output = tail(text, OUTPUT_MAX);
                return;
            }
            let Some(file) = files.first_mut() else {
                return;
            };
            if let Some(patch) = detail["structuredPatch"].as_array()
                && !patch.is_empty()
            {
                let hunks: Vec<Hunk> = patch
                    .iter()
                    .map(|hunk| Hunk {
                        old_start: hunk["oldStart"].as_u64().unwrap_or(0),
                        new_start: hunk["newStart"].as_u64().unwrap_or(0),
                        lines: strings(&hunk["lines"]),
                    })
                    .collect();
                *file = FileEdit::new(file.path.clone(), EditOp::Update, hunks);
            }
            match detail["type"].as_str() {
                Some("create") => file.op = EditOp::Add,
                Some("update") => file.op = EditOp::Update,
                _ => {}
            }
        }
        Body::Tool { class, output, .. } => {
            *output = match (class, error) {
                // 读的文件内容不留，只留出错的话
                (ToolClass::Read, false) => String::new(),
                (ToolClass::Read | ToolClass::List | ToolClass::Search, _) => {
                    head(text, LISTING_MAX)
                }
                _ => tail(text, OUTPUT_MAX),
            };
        }
        _ => {}
    }
}

fn head(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n…", &text[..end])
}

fn tail(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut start = text.len() - max;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    format!("…\n{}", &text[start..])
}

fn join_strings(values: &[Value]) -> String {
    values
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("\n")
}

/// 本地命令的输出（`<local-command-stdout>Set model to …</local-command-stdout>`）。
pub(super) fn local_output(text: &str) -> Option<String> {
    let inner = text
        .strip_prefix("<local-command-stdout>")?
        .trim_end()
        .strip_suffix("</local-command-stdout>")
        .unwrap_or(text);
    let clean = inner.replace('`', "").trim().to_string();
    (!clean.is_empty()).then_some(clean)
}

/// 按行排好的文字（本地命令的输出）当 Markdown 画时不走样：行尾加硬换行，行首的空格换成不会被
/// 吃掉的。本来就是 Markdown 的行（标题、列表、表格、引用、代码块）不动。
pub(super) fn keep_lines(text: &str) -> String {
    fn fence(line: &str) -> bool {
        let line = line.trim_start();
        line.starts_with("```") || line.starts_with("~~~")
    }
    fn markdown(line: &str) -> bool {
        let line = line.trim_start();
        let numbered = line.split_once(['.', ')']).is_some_and(|(number, rest)| {
            !number.is_empty()
                && number.bytes().all(|b| b.is_ascii_digit())
                && rest.starts_with(' ')
        });
        numbered
            || line.starts_with(['#', '|', '>'])
            || ["- ", "* ", "+ "].iter().any(|mark| line.starts_with(mark))
            || (line.len() >= 3 && line.bytes().all(|b| matches!(b, b'-' | b'=' | b'*' | b'_')))
    }
    let lines: Vec<&str> = text.lines().collect();
    let mut out = String::with_capacity(text.len() + lines.len() * 2);
    let mut fenced = false;
    for (at, line) in lines.iter().enumerate() {
        if at > 0 {
            out.push('\n');
        }
        if fence(line) {
            fenced = !fenced;
            out.push_str(line);
            continue;
        }
        if fenced || line.trim().is_empty() || markdown(line) {
            out.push_str(line);
            continue;
        }
        let body = line.trim_start_matches(' ');
        out.extend(std::iter::repeat_n('\u{a0}', line.len() - body.len()));
        out.push_str(body.trim_end());
        let next = lines.get(at + 1).copied().unwrap_or_default();
        if !next.trim().is_empty() && !fence(next) && !markdown(next) {
            out.push_str("  ");
        }
    }
    out
}

/// 用量到上限、请求被拒时：哪一项（[`Limit::name`] 的编号）、什么时候重置（1970 年以来的秒数）。
/// 没被拒是 None。
fn rejected_limit(info: &Value) -> Option<(String, Option<u64>)> {
    if info["status"] != "rejected" {
        return None;
    }
    let windows = info["unifiedWindows"].as_object();
    let name = (info["rateLimitType"].as_str().map(str::to_string)).or_else(|| {
        (windows?.iter())
            .find(|(_, window)| window["status"] == "rejected")
            .map(|(name, _)| name.clone())
    });
    let of_type = || windows?.get(name.as_deref()?)?["resetsAt"].as_u64();
    let rejected = || {
        windows?
            .values()
            .filter(|window| window["status"] == "rejected")
            .filter_map(|window| window["resetsAt"].as_u64())
            .max()
    };
    let resets = info["resetsAt"].as_u64().or_else(of_type).or_else(rejected);
    Some((limit_name(name.as_deref().unwrap_or_default()), resets))
}

/// 原话说的是用量到上限（「You've hit your session limit」），不是请求太频繁。
fn usage_limit_text(text: &str) -> bool {
    let lower = text.to_lowercase();
    !lower.contains("rate limit")
        && [
            "hit your",
            "usage limit",
            "limit reached",
            "out of extra usage",
        ]
        .iter()
        .any(|words| lower.contains(words))
}

/// Claude Code 的用量项 → [`Limit::name`] 的编号。
fn limit_name(name: &str) -> String {
    match name {
        "five_hour" => "5h".to_string(),
        "seven_day" => "7d".to_string(),
        other => other.replace("seven_day_", "7d_"),
    }
}

/// 一条回复里的文字。
fn message_text(message: &Value) -> String {
    let blocks = message["content"].as_array().into_iter().flatten();
    let texts: Vec<&str> = blocks.filter_map(|block| block["text"].as_str()).collect();
    texts.join("\n").trim().to_string()
}

/// 原话里的 HTTP 状态码：「API Error: 529 …」。
fn api_status(text: &str) -> Option<u64> {
    let rest = text.split("API Error: ").nth(1)?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits
        .parse()
        .ok()
        .filter(|status| (100..600).contains(status))
}

/// 接口出错归类：`error` 是 Claude Code 的出错类别（合成回复的 `error`、`api_retry` 的 `error`），
/// `status` 是 HTTP 状态码。
fn error_fail(error: &str, status: Option<u64>) -> Fail {
    let by_status = status.map(Fail::of_status).filter(|fail| !fail.is_other());
    match error {
        "authentication_failed" | "oauth_org_not_allowed" => Fail::Auth,
        "rate_limit" if status.is_none() => Fail::RateLimited,
        "server_error" => by_status.unwrap_or(Fail::Server),
        "max_output_tokens" | "invalid_request" | "billing_error" => by_status.unwrap_or_default(),
        _ => match status {
            Some(_) => by_status.unwrap_or_default(),
            // 没有状态码：没连上、连接断了
            None => Fail::Network,
        },
    }
}

/// 一轮出错的 `result` 归类（没有合成回复时）：压缩失败、上下文满了、执行出错，接口出错按状态码和
/// 原话认。
fn result_fail(value: &Value, text: &str) -> Fail {
    let lower = text.to_lowercase();
    if lower.starts_with("error during compaction") {
        return Fail::Compaction;
    }
    if lower.contains("prompt is too long") || lower.contains("context window") {
        return Fail::ContextFull;
    }
    if let Some(fail) = (value["api_error_status"].as_u64())
        .or_else(|| api_status(text))
        .map(Fail::of_status)
        .filter(|fail| !fail.is_other())
    {
        return fail;
    }
    if lower.contains("/login") || lower.contains("oauth token") || lower.contains("api key") {
        return Fail::Auth;
    }
    if lower.contains("overloaded") {
        return Fail::Overloaded;
    }
    if lower.contains("connection error") || lower.contains("fetch failed") {
        return Fail::Network;
    }
    if value["subtype"] == "error_during_execution" {
        return Fail::Execution;
    }
    Fail::Other
}

/// 用量（5 小时、7 天）。
fn on_rate_limit(sink: &Sink, info: &Value) {
    let Some(windows) = info["unifiedWindows"].as_object() else {
        return;
    };
    let limits: Vec<Limit> = windows
        .iter()
        .filter_map(|(name, window)| {
            let used = window["utilization"].as_f64()?;
            Some(Limit {
                name: limit_name(name),
                label: String::new(),
                used: (used * 100.0).round().clamp(0.0, 100.0) as u8,
                resets: window["resetsAt"].as_u64(),
            })
        })
        .collect();
    if !limits.is_empty() {
        sink.info(|info| info.limits = limits.clone());
    }
}

/// `initialize`、`system/init`、`result` 里的快速模式状态 → 会话的速度档（没报的不动）。
fn on_fast_mode(sink: &Sink, value: &Value) {
    let tier = match value["fast_mode_state"].as_str() {
        // 冷却：快速的额度暂时用完、先按标准跑，选的还是快速
        Some("on" | "cooldown") => FAST,
        Some("off") => TIER_STANDARD,
        _ => return,
    };
    sink.info(|info| info.tier = tier.to_string());
}

/// 快速模式用不了的原因（`fast_mode_disabled_reason`）写成一句。没开（`sdk_opt_in_required`）、
/// 还在查（`pending`）、没说原因（换了不支持的模型）的不写。
fn fast_off_text(reason: Option<&str>) -> Option<&'static str> {
    Some(match reason? {
        "sdk_opt_in_required" | "pending" => return None,
        "extra_usage_disabled" => tr("快速模式需要开启额外用量。已改用标准速度。"),
        "free" => tr("快速模式需要付费订阅，已改用标准速度。"),
        "preference" => tr("组织已停用快速模式。已改用标准速度。"),
        "model_not_allowed" => tr("此模型不支持快速模式，已改用标准速度。"),
        _ => tr("快速模式暂不可用，已改用标准速度。"),
    })
}

#[cfg(test)]
#[path = "claude_tests.rs"]
mod tests;
