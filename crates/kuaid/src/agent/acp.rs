//! 驱动 ACP（Agent Client Protocol）程序：先接 Antigravity CLI（`agy acp`），以后支持 ACP 的程序都走
//! 这里。JSON-RPC 2.0，一行一条。
//!
//! - 启动：`initialize` → `session/new`（接着原来的会话：程序支持就 `session/resume`，不然
//!   `session/load`，它重放的对话不画），再按选的模型、模式设好，都在 [`start`] 里同步做完。
//! - 一句话一个 `session/prompt`，它的回答（`stopReason`）就是这一轮完了。不能插进这一轮：干活时说的
//!   排着，这一轮完了再发。
//! - 输出是 `session/update` 通知；要批准的是程序发来的 `session/request_permission`。我们不提供读写
//!   文件、终端（`clientCapabilities` 都是 false），程序用自己的。
//! - 思考深度写在模型名里（`gemini-4-hydrogen-high`）：列成一个模型、几档深度（[`group_models`]）。
//! - 「完全访问」：程序没有这个模式，用它的 `auto`，要批准的由我们直接放行。

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead as _, BufReader, Write as _};
use std::process::{ChildStdin, ChildStdout};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use fr_core::agent::{
    Answer, Ask, AskKind, Body, Caps, Choice, ChoiceKind, Command, EditOp, FileEdit, ItemStatus,
    Mode, Model, Set, Status, Todo, TodoState, ToolClass, TurnEnd,
};
use fr_core::i18n::tr;
use serde_json::{Value, json};

use super::{Delivery, Driver, Message, Sink, StartArgs, lock, now_ms};

/// 握手每一步最多等多久
const HANDSHAKE_WAIT: Duration = Duration::from_secs(90);
/// 命令、工具的输出最多留这么多（尾部）
const OUTPUT_MAX: usize = 64 * 1024;

/// 我们的权限模式 → 程序的模式。完全访问用 `auto`，要批准的我们放行。
fn mode_id(mode: &str) -> &'static str {
    match mode {
        "supervised" => "default",
        "edits" => "accept-edits",
        "plan" => "plan",
        _ => "auto",
    }
}

/// 程序的模式 → 我们的；认不出的是 None。
fn our_mode(id: &str) -> Option<&'static str> {
    match id {
        "default" => Some("supervised"),
        "accept-edits" | "acceptEdits" => Some("edits"),
        "plan" => Some("plan"),
        "auto" => Some("auto"),
        _ => None,
    }
}

/// 程序列的模式（`availableModes`）里我们认得的，加上完全访问。没列的照我们知道的。
fn modes(available: &Value) -> Vec<Mode> {
    let mut ids: Vec<&str> = (available.as_array().into_iter().flatten())
        .filter_map(|mode| our_mode(mode["id"].as_str()?))
        .collect();
    if ids.is_empty() {
        ids = vec!["supervised", "edits", "plan", "auto"];
    }
    ids.push("full");
    (ids.into_iter())
        .map(|id| Mode {
            id: id.to_string(),
            default: id == "auto",
        })
        .collect()
}

/// 模型名拆成名字和思考深度（`gemini-4-hydrogen-high` → `gemini-4-hydrogen`、`high`）；不带深度的
/// 深度是空的。
fn split_effort(id: &str) -> (&str, &str) {
    match id.rsplit_once('-') {
        Some((base, tail)) if fr_core::task::EFFORTS.contains(&tail) => (base, tail),
        _ => (id, ""),
    }
}

/// 只换模型时的深度：原来的新模型也有就沿用，没有的用新模型默认的（模型列表里没有它的照旧）。
fn keep_effort(caps: &Caps, base: &str, effort: &str) -> String {
    match caps.model(base) {
        Some(model) if !model.efforts.iter().any(|e| e == effort) => model.effort.clone(),
        _ => effort.to_string(),
    }
}

/// 名字和深度拼回程序认的模型名。
fn join_effort(base: &str, effort: &str) -> String {
    match effort.is_empty() {
        true => base.to_string(),
        false => format!("{base}-{effort}"),
    }
}

/// 程序列的模型（名字、显示的名字）按思考深度并成一个个模型；`current` 是程序现在用的那个。
fn group_models(list: &[(String, String)], current: &str) -> Vec<Model> {
    let (current_base, current_effort) = split_effort(current);
    let mut models: Vec<Model> = Vec::new();
    for (id, name) in list {
        let (base, effort) = split_effort(id);
        let at = match models.iter().position(|model| model.id == base) {
            Some(at) => at,
            None => {
                // 「Gemini 4 Hydrogen (High)」去掉括号里的深度
                let name = match (effort.is_empty(), name.rsplit_once(" (")) {
                    (false, Some((head, _))) => head.to_string(),
                    _ => name.clone(),
                };
                models.push(Model {
                    id: base.to_string(),
                    name,
                    default: base == current_base,
                    ..Default::default()
                });
                models.len() - 1
            }
        };
        if !effort.is_empty() {
            models[at].efforts.push(effort.to_string());
        }
    }
    let rank = |effort: &String| fr_core::task::EFFORTS.iter().position(|e| e == effort);
    for model in &mut models {
        model.efforts.sort_by_key(rank);
        if model.id == current_base && model.efforts.iter().any(|e| e == current_effort) {
            model.effort = current_effort.to_string();
        }
    }
    if !models.iter().any(|model| model.default)
        && let Some(first) = models.first_mut()
    {
        first.default = true;
    }
    models
}

/// `session/new` 这类回答里的模型列表。
fn models_of(result: &Value) -> Vec<Model> {
    let list: Vec<(String, String)> = (result["models"]["availableModels"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|model| {
            Some((
                model["modelId"].as_str()?.to_string(),
                model["name"].as_str().unwrap_or_default().to_string(),
            ))
        })
        .collect();
    group_models(
        &list,
        result["models"]["currentModelId"]
            .as_str()
            .unwrap_or_default(),
    )
}

/// 读回答用的：一行一条。
struct Io {
    stdin: ChildStdin,
    reader: BufReader<ChildStdout>,
    next_id: u64,
}

impl Io {
    /// 发一个请求、等它的回答（中间别的消息不管）。
    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.next_id += 1;
        let id = self.next_id;
        write_line(
            &mut self.stdin,
            &json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }),
        )?;
        let mut line = String::new();
        loop {
            line.clear();
            if self.reader.read_line(&mut line)? == 0 {
                bail!(tr("程序已退出"));
            }
            super::debug_log("acp", line.trim_end());
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if value["id"].as_u64() == Some(id) && value.get("method").is_none() {
                if let Some(error) = value.get("error") {
                    bail!("{}", error["message"].as_str().unwrap_or("error"));
                }
                return Ok(value["result"].clone());
            }
        }
    }
}

fn write_line(stdin: &mut ChildStdin, value: &Value) -> Result<()> {
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    stdin
        .write_all(&line)
        .and_then(|()| stdin.flush())
        .context(tr("程序已退出"))
}

/// 握手：`steps` 在超过 [`HANDSHAKE_WAIT`] 还没做完时结束程序（读的那头随之读到结尾、报错）。
fn within<T>(killer: &fr_core::exec::Killer, steps: impl FnOnce() -> Result<T>) -> Result<T> {
    let done = Arc::new(AtomicBool::new(false));
    let timed_out = Arc::new(AtomicBool::new(false));
    {
        let (done, timed_out, killer) = (done.clone(), timed_out.clone(), killer.clone());
        std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + HANDSHAKE_WAIT;
            while std::time::Instant::now() < deadline {
                if done.load(Ordering::SeqCst) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            timed_out.store(true, Ordering::SeqCst);
            killer.kill();
        });
    }
    let result = steps();
    done.store(true, Ordering::SeqCst);
    if timed_out.load(Ordering::SeqCst) {
        bail!(tr("程序未响应"));
    }
    result
}

fn initialize_params() -> Value {
    json!({
        "protocolVersion": 1,
        "clientCapabilities": { "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false },
        "clientInfo": { "name": "kuai", "title": "Kuai", "version": env!("CARGO_PKG_VERSION") },
    })
}

pub(crate) fn start(sink: Sink, start: &StartArgs) -> Result<Arc<dyn Driver>> {
    let (tree, pipes) = crate::launch_env::spawn(
        &start.command,
        &["acp".to_string()],
        &start.cwd,
        &[],
        &super::kuai_env(start),
    )?;
    let killer = tree.killer();
    let stdin = pipes.stdin.context(tr("无法获取标准输入"))?;
    let stdout = pipes.stdout.context(tr("无法获取标准输出"))?;
    let stderr = pipes.stderr.context(tr("无法获取标准错误"))?;
    let tail = Arc::new(Mutex::new(Vec::<String>::new()));
    {
        let tail = tail.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let line = line.trim().to_string();
                if line.is_empty() || crate::launch_env::noise(&line) {
                    continue;
                }
                let mut tail = lock(&tail);
                tail.push(line);
                let extra = tail.len().saturating_sub(12);
                tail.drain(..extra);
            }
        });
    }
    let cwd = start.cwd.to_string_lossy().to_string();
    let mut io = Io {
        stdin,
        reader: BufReader::new(stdout),
        next_id: 0,
    };
    let shaken = within(&killer, || -> Result<(Value, String, Value)> {
        let init = io.call("initialize", initialize_params())?;
        let open = json!({ "cwd": cwd, "mcpServers": [] });
        let (session, opened) = match start.resume.is_empty() {
            true => {
                let opened = io.call("session/new", open)?;
                let session = (opened["sessionId"].as_str())
                    .context(tr("程序未返回会话 ID"))?
                    .to_string();
                (session, opened)
            }
            false => {
                let mut params = open;
                params["sessionId"] = json!(start.resume);
                let caps = &init["agentCapabilities"];
                let method = match (
                    caps["sessionCapabilities"].get("resume").is_some(),
                    caps["loadSession"].as_bool() == Some(true),
                ) {
                    (true, _) => "session/resume",
                    (false, true) => "session/load",
                    _ => bail!(tr("程序不支持接着原来的会话")),
                };
                (start.resume.clone(), io.call(method, params)?)
            }
        };
        // 选的模式、模型（带深度）和程序现在的不一样才设
        let current_mode = opened["modes"]["currentModeId"]
            .as_str()
            .unwrap_or_default();
        let wanted_mode = mode_id(&start.mode);
        if opened["modes"].is_object() && current_mode != wanted_mode {
            io.call(
                "session/set_mode",
                json!({ "sessionId": session, "modeId": wanted_mode }),
            )?;
        }
        let current = opened["models"]["currentModelId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let (base, effort) = split_effort(&current);
        let (want_base, want_effort) = split_effort(&start.model);
        let want_base = if want_base.is_empty() {
            base
        } else {
            want_base
        };
        let want_effort = match (want_effort, start.effort.as_str()) {
            ("", "") => effort,
            ("", chosen) => chosen,
            (named, _) => named,
        };
        let wanted = join_effort(want_base, want_effort);
        let mut opened = opened;
        if !current.is_empty() && wanted != current {
            io.call(
                "session/set_model",
                json!({ "sessionId": session, "modelId": wanted }),
            )?;
            opened["models"]["currentModelId"] = json!(wanted);
        }
        Ok((init, session, opened))
    });
    let (init, session, opened) = match shaken {
        Ok(done) => done,
        Err(err) => {
            killer.kill();
            let tail = lock(&tail).join("\n");
            match tail.is_empty() {
                true => return Err(err),
                false => bail!("{err:#}\n{tail}"),
            }
        }
    };
    let models = models_of(&opened);
    let current = opened["models"]["currentModelId"]
        .as_str()
        .unwrap_or_default();
    let (model, effort) = split_effort(current);
    let version = init["agentInfo"]["version"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let mode = match start.mode.is_empty() {
        true => "auto".to_string(),
        false => start.mode.clone(),
    };
    sink.info(|info| {
        info.session = session.clone();
        info.version = version.clone();
        info.model = model.to_string();
        info.effort = effort.to_string();
        info.mode = mode.clone();
    });
    sink.caps(Caps {
        models,
        modes: modes(&opened["modes"]["availableModes"]),
        ..Default::default()
    });
    if sink.current().status == Status::Starting {
        sink.status(Status::Idle);
    }
    let acp = Arc::new(Acp {
        inner: Mutex::new(Inner {
            stdin: io.stdin,
            next_id: io.next_id + 10,
            pending: HashMap::new(),
            handler: Handler {
                session,
                full: mode == "full",
                ..Default::default()
            },
        }),
        killer,
        killed: AtomicBool::new(false),
        sink: sink.clone(),
    });
    {
        let acp = acp.clone();
        let mut reader = io.reader;
        std::thread::spawn(move || {
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                super::debug_log("acp", line.trim_end());
                if let Ok(value) = serde_json::from_str::<Value>(&line) {
                    acp.on_line(&value);
                }
            }
            let status = tree.wait();
            if acp.killed.load(Ordering::SeqCst) {
                return;
            }
            let failed = !status.as_ref().is_ok_and(|status| status.success());
            let tail = lock(&tail).join("\n");
            let error = match (failed, tail.is_empty()) {
                (false, _) => None,
                (true, true) => Some(tr("程序意外退出").to_string()),
                (true, false) => Some(tail),
            };
            acp.sink.exited(error);
        });
    }
    Ok(acp)
}

/// 新建会话页列模型（`chat.caps`）：不开会话（`session/new` 会在程序那边留下一个会话），问
/// `agy models`。
/// 模型列表（借定时任务的那份，见 `crate::models`）。`refresh`：不用存着的，重新问程序。
pub(crate) fn probe(command: &str, refresh: bool) -> Result<Caps> {
    let list = crate::models::list(&fr_core::tasks::ModelAsk {
        style: fr_core::task::ArgStyle::Antigravity,
        command: command.to_string(),
        refresh,
    })?;
    let pairs: Vec<(String, String)> = (list.models.into_iter())
        .map(|model| (model.id, model.name))
        .collect();
    Ok(Caps {
        models: group_models(&pairs, ""),
        modes: modes(&Value::Null),
        ..Default::default()
    })
}

/// 我们发的请求等的是什么回答。
enum Pending {
    /// `session/prompt`：回答就是这一轮完了
    Prompt,
    /// `session/set_model`：程序答应了才换（名字、深度）
    Model(String, String),
    /// `session/set_mode`：程序答应了才换（连同本地的完全访问）
    Mode(String),
}

struct Acp {
    inner: Mutex<Inner>,
    killer: fr_core::exec::Killer,
    killed: AtomicBool,
    sink: Sink,
}

struct Inner {
    stdin: ChildStdin,
    next_id: u64,
    pending: HashMap<u64, Pending>,
    handler: Handler,
}

impl Inner {
    fn request(&mut self, method: &str, params: Value, pending: Pending) -> Result<()> {
        self.next_id += 1;
        let id = self.next_id;
        self.pending.insert(id, pending);
        write_line(
            &mut self.stdin,
            &json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }),
        )
    }

    fn prompt(&mut self, content: Vec<Value>) -> Result<()> {
        self.handler.running = true;
        let session = self.handler.session.clone();
        self.request(
            "session/prompt",
            json!({ "sessionId": session, "prompt": content }),
            Pending::Prompt,
        )
    }
}

impl Acp {
    fn on_line(&self, value: &Value) {
        let mut guard = lock(&self.inner);
        let inner = &mut *guard;
        let has_method = value.get("method").is_some();
        let has_id = value.get("id").is_some_and(|id| !id.is_null());
        let replies = match (has_method, has_id) {
            (false, true) => {
                let Some(pending) = (value["id"].as_u64()).and_then(|id| inner.pending.remove(&id))
                else {
                    return;
                };
                let error = (value.get("error"))
                    .map(|e| e["message"].as_str().unwrap_or("error").to_string());
                match (pending, error) {
                    (Pending::Model(base, effort), None) => self.sink.info(|info| {
                        info.model = base.clone();
                        info.effort = effort.clone();
                    }),
                    (Pending::Mode(mode), None) => {
                        inner.handler.full = mode == "full";
                        self.sink.info(|info| info.mode = mode.clone());
                    }
                    // 程序不答应：原来的不动，对话里写原因
                    (Pending::Model(..) | Pending::Mode(_), Some(error)) => {
                        let text = fr_core::tf!("更换失败：{err}", err = error);
                        let id = self.sink.local_id();
                        let mut item = self.sink.new_item(
                            id,
                            ItemStatus::Done,
                            Body::Notice { text, warn: true },
                        );
                        item.end = Some(item.at);
                        self.sink.item(item);
                    }
                    (Pending::Prompt, error) => {
                        inner
                            .handler
                            .on_prompt_done(&self.sink, &value["result"], error);
                        // 排着的话：这一轮完了接着发。写不进去的标未送达，这一轮算失败
                        if let Some((id, content)) = inner.handler.queue.pop_front() {
                            self.sink.delivered(&id);
                            self.sink.begin_turn();
                            if inner.prompt(content).is_err() {
                                inner.handler.running = false;
                                self.sink.undelivered(&id);
                                self.sink.end_turn(TurnEnd::Failed);
                            }
                        }
                    }
                }
                Vec::new()
            }
            (true, true) => inner.handler.on_request(&self.sink, value),
            (true, false) => {
                if value["method"] == "session/update" {
                    inner
                        .handler
                        .on_update(&self.sink, &value["params"]["update"]);
                }
                Vec::new()
            }
            (false, false) => Vec::new(),
        };
        for reply in replies {
            let _ = write_line(&mut inner.stdin, &reply);
        }
    }
}

/// 一句话 → `session/prompt` 的内容。
fn content_of(message: &Message) -> Vec<Value> {
    let mut content = Vec::new();
    for image in &message.images {
        content.push(json!({
            "type": "image",
            "mimeType": image.image.mime,
            "data": fr_core::b64::encode(&image.bytes),
        }));
    }
    if !message.text.is_empty() {
        content.push(json!({ "type": "text", "text": message.text }));
    }
    content
}

impl Driver for Acp {
    fn send(&self, message: &Message, how: Delivery) -> Result<()> {
        let content = content_of(message);
        let mut inner = lock(&self.inner);
        match (how, inner.handler.running) {
            (Delivery::Start, _) => inner.prompt(content),
            // 排着的，这一轮刚好完了：照交出排着的那样记进对话再发；写不进去的这一轮算失败
            (_, false) => {
                self.sink.delivered(&message.id);
                self.sink.begin_turn();
                let sent = inner.prompt(content);
                if sent.is_err() {
                    inner.handler.running = false;
                    self.sink.undelivered(&message.id);
                    self.sink.end_turn(TurnEnd::Failed);
                }
                sent
            }
            (_, true) => {
                inner.handler.queue.push_back((message.id.clone(), content));
                Ok(())
            }
        }
    }

    fn answer(&self, ask: &Ask, answer: &Answer) -> Result<()> {
        let mut inner = lock(&self.inner);
        let pending = (inner.handler.asks.remove(&ask.id)).context(tr("此问题已回答"))?;
        // 选的是程序给的选项（编号原样）；别的（客户端通用的「拒绝」）找它的拒绝
        let option = match pending.options.iter().any(|(id, _)| *id == answer.choice) {
            true => answer.choice.clone(),
            false => (pending.options.iter())
                .find(|(_, kind)| kind.starts_with("reject"))
                .map(|(id, _)| id.clone())
                .unwrap_or_default(),
        };
        let outcome = match option.is_empty() {
            true => json!({ "outcome": "cancelled" }),
            false => json!({ "outcome": "selected", "optionId": option }),
        };
        let written = write_line(
            &mut inner.stdin,
            &json!({ "jsonrpc": "2.0", "id": pending.request, "result": { "outcome": outcome } }),
        );
        // 没写进去：放回待答，卡片还能再点（同 OpenCode）
        if written.is_err() {
            inner.handler.asks.insert(ask.id.clone(), pending);
        }
        written
    }

    fn notes(&self) -> bool {
        false
    }

    fn queues(&self) -> bool {
        true
    }

    fn unqueue(&self, id: &str) -> bool {
        let mut inner = lock(&self.inner);
        let queue = &mut inner.handler.queue;
        let before = queue.len();
        queue.retain(|(queued, _)| queued != id);
        queue.len() != before
    }

    fn interrupt(&self) -> Result<()> {
        let mut guard = lock(&self.inner);
        let inner = &mut *guard;
        if !inner.handler.running {
            return Ok(());
        }
        inner.handler.interrupted = true;
        // 等着回答的请求先回「取消」
        for (id, ask) in inner.handler.asks.drain() {
            self.sink.answered(&id);
            let _ = write_line(
                &mut inner.stdin,
                &json!({ "jsonrpc": "2.0", "id": ask.request, "result": { "outcome": { "outcome": "cancelled" } } }),
            );
        }
        let session = inner.handler.session.clone();
        write_line(
            &mut inner.stdin,
            &json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": session } }),
        )
    }

    /// 换模型、深度、权限模式：程序答应了才改显示和本地的完全访问（见 [`Pending::Model`]）。
    fn set(&self, set: &Set) -> Result<()> {
        let info = self.sink.current();
        let caps = sink_caps(&self.sink);
        let mut inner = lock(&self.inner);
        let session = inner.handler.session.clone();
        if let Some(mode) = &set.mode {
            inner.request(
                "session/set_mode",
                json!({ "sessionId": session, "modeId": mode_id(mode) }),
                Pending::Mode(mode.clone()),
            )?;
        }
        if set.model.is_some() || set.effort.is_some() {
            let model = set.model.clone().unwrap_or(info.model.clone());
            let (base, named) = split_effort(&model);
            let effort = match (named, &set.effort) {
                ("", Some(effort)) => effort.clone(),
                ("", None) => keep_effort(&caps, base, &info.effort),
                (named, _) => named.to_string(),
            };
            inner.request(
                "session/set_model",
                json!({ "sessionId": session, "modelId": join_effort(base, &effort) }),
                Pending::Model(base.to_string(), effort),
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
}

/// 等人回答的批准。
struct PendingAsk {
    /// 程序那边的请求编号（原样回）
    request: Value,
    /// 程序给的选项：(编号, 类别 `allow_once` 这些)
    options: Vec<(String, String)>,
}

/// 读程序的通知和请求、改会话（不碰进程，测试直接喂 JSON）。
#[derive(Default)]
struct Handler {
    session: String,
    /// `session/prompt` 还没回
    running: bool,
    /// 干活时说的：(编号, 内容)，这一轮完了再发
    queue: VecDeque<(String, Vec<Value>)>,
    asks: HashMap<String, PendingAsk>,
    /// 工具调用到现在为止的样子（`tool_call_update` 只带变了的，合进来）
    calls: HashMap<String, Value>,
    /// 正逐字接着的回复、思考
    message: Option<String>,
    thought: Option<String>,
    /// 完全访问：要批准的直接放行
    full: bool,
    interrupted: bool,
}

impl Handler {
    /// 正接着的回复、思考收尾（后面来了别的）。
    fn close_text(&mut self, sink: &Sink) {
        for id in [self.message.take(), self.thought.take()]
            .into_iter()
            .flatten()
        {
            if let Some(mut item) = sink.get(&id) {
                item.status = ItemStatus::Done;
                item.end = Some(now_ms());
                sink.item(item);
            }
        }
    }

    /// 接一段逐字的回复（`thought` 时是思考）。
    fn chunk(&mut self, sink: &Sink, text: &str, thought: bool) {
        if text.is_empty() {
            return;
        }
        let open = match thought {
            true => self.thought.clone(),
            false => self.message.clone(),
        };
        let id = match open {
            Some(id) => id,
            None => {
                self.close_text(sink);
                let id = sink.local_id();
                let body = match thought {
                    true => Body::Reasoning {
                        text: String::new(),
                    },
                    false => Body::Assistant {
                        text: String::new(),
                    },
                };
                sink.item(sink.new_item(id.clone(), ItemStatus::Running, body));
                match thought {
                    true => self.thought = Some(id.clone()),
                    false => self.message = Some(id.clone()),
                }
                id
            }
        };
        sink.append(&id, text);
    }

    fn on_update(&mut self, sink: &Sink, update: &Value) {
        let text = |value: &Value| value["text"].as_str().unwrap_or_default().to_string();
        match update["sessionUpdate"].as_str().unwrap_or_default() {
            "agent_message_chunk" => self.chunk(sink, &text(&update["content"]), false),
            "agent_thought_chunk" => self.chunk(sink, &text(&update["content"]), true),
            "tool_call" | "tool_call_update" => {
                self.close_text(sink);
                self.on_call(sink, update);
            }
            "plan" => {
                let todos: Vec<Todo> = (update["entries"].as_array().into_iter().flatten())
                    .map(|entry| Todo {
                        text: entry["content"].as_str().unwrap_or_default().to_string(),
                        state: match entry["status"].as_str() {
                            Some("completed") => TodoState::Done,
                            Some("in_progress") => TodoState::Active,
                            _ => TodoState::Pending,
                        },
                    })
                    .collect();
                let id = format!("plan-{}", sink.turn());
                let item = match sink.get(&id) {
                    Some(mut item) => {
                        item.body = Body::Todo { todos };
                        item
                    }
                    None => sink.new_item(id, ItemStatus::Done, Body::Todo { todos }),
                };
                sink.item(item);
            }
            "available_commands_update" => {
                let commands: Vec<Command> =
                    (update["availableCommands"].as_array().into_iter().flatten())
                        .filter_map(|command| {
                            Some(Command {
                                name: command["name"]
                                    .as_str()?
                                    .trim_start_matches('/')
                                    .to_string(),
                                detail: command["description"]
                                    .as_str()
                                    .unwrap_or_default()
                                    .to_string(),
                                hint: command["input"]["hint"]
                                    .as_str()
                                    .unwrap_or_default()
                                    .to_string(),
                                skill: false,
                            })
                        })
                        .collect();
                let mut caps = sink_caps(sink);
                caps.commands = commands;
                sink.caps(caps);
            }
            "current_mode_update" => {
                if let Some(mode) = update["currentModeId"].as_str().and_then(our_mode) {
                    // 完全访问在程序那边是 auto：报了别的就不再是完全访问，本地放行跟着关
                    if self.full && mode != "auto" {
                        self.full = false;
                    }
                    if !self.full {
                        sink.info(|info| info.mode = mode.to_string());
                    }
                }
            }
            "session_info_update" => {
                if let Some(title) = update["title"].as_str().filter(|title| !title.is_empty()) {
                    let title = title.to_string();
                    sink.info(|info| info.title = title.clone());
                }
            }
            "usage_update" => {
                let (used, max) = (update["used"].as_u64(), update["size"].as_u64());
                if let (Some(used), Some(max)) = (used, max.filter(|max| *max > 0)) {
                    sink.info(|info| info.context = Some(fr_core::agent::Context { used, max }));
                }
            }
            _ => {}
        }
    }

    /// 工具调用（新的或更新的）→ 一条。
    fn on_call(&mut self, sink: &Sink, update: &Value) {
        let Some(id) = update["toolCallId"].as_str().filter(|id| !id.is_empty()) else {
            return;
        };
        let call = self
            .calls
            .entry(id.to_string())
            .or_insert_with(|| json!({}));
        if let (Some(call), Some(update)) = (call.as_object_mut(), update.as_object()) {
            for (key, value) in update {
                if !value.is_null() {
                    call.insert(key.clone(), value.clone());
                }
            }
        }
        let call = call.clone();
        let status = match call["status"].as_str() {
            Some("completed") => ItemStatus::Done,
            Some("failed") => ItemStatus::Failed,
            _ => ItemStatus::Running,
        };
        let body = call_body(&call);
        let mut item = match sink.get(id) {
            Some(mut item) => {
                item.body = body;
                item.status = status;
                item
            }
            None => sink.new_item(id, status, body),
        };
        if status != ItemStatus::Running {
            item.end = Some(now_ms());
            self.calls.remove(id);
        }
        sink.item(item);
    }

    fn on_request(&mut self, sink: &Sink, value: &Value) -> Vec<Value> {
        let request = value["id"].clone();
        let params = &value["params"];
        if value["method"] != "session/request_permission" {
            // 读写文件、终端：没说我们提供
            return vec![json!({
                "jsonrpc": "2.0",
                "id": request,
                "error": { "code": -32601, "message": "method not found" },
            })];
        }
        let call = &params["toolCall"];
        self.close_text(sink);
        self.on_call(sink, call);
        let options: Vec<(String, String)> = (params["options"].as_array().into_iter().flatten())
            .filter_map(|option| {
                Some((
                    option["optionId"].as_str()?.to_string(),
                    option["kind"].as_str().unwrap_or_default().to_string(),
                ))
            })
            .collect();
        if self.full {
            // 完全访问：放行（只有一次的先，没有用「以后都允许」）
            let allow = (options.iter().find(|(_, kind)| kind == "allow_once"))
                .or_else(|| options.iter().find(|(_, kind)| kind.starts_with("allow")));
            if let Some((option, _)) = allow {
                return vec![json!({
                    "jsonrpc": "2.0",
                    "id": request,
                    "result": { "outcome": { "outcome": "selected", "optionId": option } },
                })];
            }
        }
        let mut choices: Vec<Choice> = Vec::new();
        for (option, kind) in &options {
            let kind = match kind.as_str() {
                "allow_once" => ChoiceKind::Allow,
                "allow_always" => ChoiceKind::Always,
                "reject_once" | "reject_always" => ChoiceKind::Deny,
                _ => ChoiceKind::Other,
            };
            if choices.iter().any(|choice| choice.kind == kind) {
                continue;
            }
            choices.push(Choice {
                id: option.clone(),
                kind,
                label: String::new(),
            });
        }
        let ask_id = format!("r{}", request.to_string().trim_matches('"'));
        let item = call["toolCallId"].as_str().unwrap_or_default().to_string();
        self.asks
            .insert(ask_id.clone(), PendingAsk { request, options });
        sink.ask(Ask {
            id: ask_id,
            item,
            kind: AskKind::Approve {
                title: call["title"].as_str().unwrap_or_default().to_string(),
                detail: String::new(),
                choices,
            },
        });
        Vec::new()
    }

    /// `session/prompt` 回了：这一轮完了。
    fn on_prompt_done(&mut self, sink: &Sink, result: &Value, error: Option<String>) {
        self.close_text(sink);
        let end = match (error, result["stopReason"].as_str(), self.interrupted) {
            (Some(text), ..) => {
                let id = sink.local_id();
                let mut item = sink.new_item(id, ItemStatus::Failed, Body::Error { text });
                item.end = Some(item.at);
                sink.item(item);
                TurnEnd::Failed
            }
            (None, Some("cancelled"), _) | (None, _, true) => TurnEnd::Stopped,
            (None, Some("refusal"), _) => TurnEnd::Failed,
            (None, Some(reason @ ("max_tokens" | "max_turn_requests")), _) => {
                let id = sink.local_id();
                let text = format!("{}（{reason}）", tr("已达到上限，这一轮停下了"));
                let mut item =
                    sink.new_item(id, ItemStatus::Done, Body::Notice { text, warn: true });
                item.end = Some(item.at);
                sink.item(item);
                TurnEnd::Done
            }
            _ => TurnEnd::Done,
        };
        for id in self.asks.keys() {
            sink.answered(id);
        }
        self.asks.clear();
        self.calls.clear();
        self.running = false;
        self.interrupted = false;
        sink.end_turn(end);
    }
}

/// 现在的能力（改一部分再交回去）。
fn sink_caps(sink: &Sink) -> Caps {
    sink.with(|_, core| core.state.caps.clone())
        .unwrap_or_default()
}

/// 程序报的路径：agy 在 Windows 上写成 `/C:/x`，去掉开头的 `/`。
fn local_path(path: &str) -> String {
    let bytes = path.as_bytes();
    match bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':'
    {
        true => path[1..].to_string(),
        false => path.to_string(),
    }
}

/// 工具调用的内容里的文字。
fn call_text(call: &Value) -> String {
    let parts: Vec<&str> = (call["content"].as_array().into_iter().flatten())
        .filter_map(|block| match block["type"].as_str() {
            Some("content") => block["content"]["text"].as_str(),
            Some("text") => block["text"].as_str(),
            _ => None,
        })
        .collect();
    parts.join("\n")
}

/// 留尾部 `max` 字节（在字符边界上）。
fn tail(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut at = text.len() - max;
    while !text.is_char_boundary(at) {
        at += 1;
    }
    text[at..].to_string()
}

/// 工具调用 → 一条的内容。按 ACP 的 `kind` 分：运行命令、改文件、读、搜、取网页，别的是通用的工具。
fn call_body(call: &Value) -> Body {
    let title = call["title"].as_str().unwrap_or_default().to_string();
    let raw = &call["rawInput"];
    let field = |keys: &[&str]| {
        (keys.iter())
            .find_map(|key| raw[*key].as_str())
            .unwrap_or_default()
            .to_string()
    };
    let path = local_path(
        (call["locations"].as_array().into_iter().flatten())
            .find_map(|location| location["path"].as_str())
            .unwrap_or_default(),
    );
    let output = match call["rawOutput"]["output"].as_str() {
        Some(output) => output.to_string(),
        None => call_text(call),
    };
    let tool = |class: ToolClass, target: String| Body::Tool {
        class,
        name: call["name"].as_str().unwrap_or(&title).to_string(),
        target,
        detail: String::new(),
        input: match raw.is_null() {
            true => String::new(),
            false => serde_json::to_string_pretty(raw).unwrap_or_default(),
        },
        output: tail(&call_text(call), OUTPUT_MAX),
    };
    match call["kind"].as_str().unwrap_or_default() {
        "execute" => Body::Command {
            command: match field(&["CommandLine", "command", "cmd"]) {
                command if command.is_empty() => title,
                command => command,
            },
            cwd: field(&["Cwd", "cwd"]),
            detail: field(&["toolSummary", "description"]),
            output: tail(&output, OUTPUT_MAX),
            exit: call["rawOutput"]["exit_code"]
                .as_i64()
                .map(|code| code as i32),
            background: false,
        },
        "edit" | "delete" | "move" => {
            let mut files: Vec<FileEdit> = (call["content"].as_array().into_iter().flatten())
                .filter(|block| block["type"] == "diff")
                .map(|diff| {
                    let path = local_path(diff["path"].as_str().unwrap_or_default());
                    let new = diff["newText"].as_str().unwrap_or_default();
                    match diff["oldText"].as_str() {
                        None => FileEdit::new(path, EditOp::Add, fr_core::agent::whole_file(new)),
                        Some(old) => FileEdit::new(
                            path,
                            EditOp::Update,
                            vec![fr_core::agent::replace_hunk(old, new)],
                        ),
                    }
                })
                .collect();
            if files.is_empty() && !path.is_empty() {
                let op = match call["kind"].as_str() {
                    Some("delete") => EditOp::Delete,
                    Some("move") => EditOp::Move,
                    _ => EditOp::Update,
                };
                files.push(FileEdit::new(path, op, Vec::new()));
            }
            let failed = call["status"] == "failed";
            Body::Edit {
                files,
                output: match failed {
                    true => tail(&output, OUTPUT_MAX),
                    false => String::new(),
                },
            }
        }
        "read" => tool(
            ToolClass::Read,
            if path.is_empty() { title.clone() } else { path },
        ),
        "search" => tool(ToolClass::Search, title.clone()),
        "fetch" => tool(ToolClass::Fetch, title.clone()),
        _ => tool(ToolClass::Other, title.clone()),
    }
}

#[cfg(test)]
#[path = "acp_tests.rs"]
mod tests;
