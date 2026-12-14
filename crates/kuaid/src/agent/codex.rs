//! 驱动 Codex：`codex app-server`，JSON-RPC 一行一条（不带 `jsonrpc` 字段）。
//!
//! - 启动：`initialize` → `initialized` → `thread/start`（或 `thread/resume` 接着原来的会话），握手在
//!   [`start`] 里同步做完，拿到会话号再交出去。
//! - 一句话一个 `turn/start`；干活时说的用 `turn/steer` 插进这一轮。
//! - 批准、提问是 Codex 发来的请求（`item/commandExecution/requestApproval` 这些），回答用同一个编号。

use std::collections::{HashMap, HashSet};
use std::io::{BufReader, Write as _};
use std::process::{ChildStdin, ChildStdout};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use fr_core::agent::{
    Answer, Ask, AskKind, Body, Caps, Choice, ChoiceKind, Command, EditOp, Fail, FileEdit,
    ItemStatus, Limit, Mode, Model, Question, QuestionOption, Retry, Set, Status, Tier, Todo,
    TodoState, ToolClass, TurnEnd,
};
use fr_core::i18n::tr;
use serde_json::{Value, json};

use super::{Delivery, Driver, Message, Sink, StartArgs, lock, now_ms, shell};

/// 握手每一步最多等多久（`thread/start` 要等 MCP 服务起来）
const HANDSHAKE_WAIT: Duration = Duration::from_secs(90);
/// 命令、工具的输出最多留这么多（尾部）
const OUTPUT_MAX: usize = 64 * 1024;

/// 我们的一种权限模式在 Codex 那边怎么设。
struct Policy {
    /// 审批策略（`approvalPolicy`）
    approval: &'static str,
    /// 沙箱：`thread/start` 用的名字和 `turn/start` 用的写法
    sandbox: &'static str,
    sandbox_policy: Value,
    /// 要批准的交给谁（`approvalsReviewer`）：`user` 问人，`auto_review` 由 Codex 的审阅代理判断。
    /// 每次都给：不给时用用户配置里的，配置了 `auto_review` 的话「每次询问」也不会问人
    reviewer: &'static str,
}

/// 我们的权限模式 → Codex 的设置。没选过（空着）是「自动」。
fn policy(mode: &str) -> Policy {
    let workspace = |approval, reviewer| Policy {
        approval,
        sandbox: "workspace-write",
        sandbox_policy: json!({ "type": "workspaceWrite" }),
        reviewer,
    };
    match mode {
        "supervised" => workspace("untrusted", "user"),
        "edits" => workspace("on-request", "user"),
        "full" => Policy {
            approval: "never",
            sandbox: "danger-full-access",
            sandbox_policy: json!({ "type": "dangerFullAccess" }),
            reviewer: "user",
        },
        _ => workspace("on-request", "auto_review"),
    }
}

fn modes() -> Vec<Mode> {
    ["supervised", "edits", "auto", "full"]
        .into_iter()
        .map(|id| Mode {
            id: id.to_string(),
            default: id == "auto",
        })
        .collect()
}

/// Codex 报的速度档 → 我们记的：没有是标准。
fn tier_of(value: &Value) -> String {
    match value.as_str() {
        Some(tier) if !tier.is_empty() => tier.to_string(),
        _ => fr_core::agent::TIER_STANDARD.to_string(),
    }
}

/// 配置里写的速度档（`service_tier`，旧写法是名字，如 `fast`）→ 模型列表里的编号（`priority`）。
/// 对不上的照原样。
fn configured_tier(value: &str, models: &[Model]) -> String {
    let tiers = || models.iter().flat_map(|model| &model.tiers);
    tiers()
        .find(|tier| tier.id == value)
        .or_else(|| tiers().find(|tier| tier.name.eq_ignore_ascii_case(value)))
        .map_or_else(|| value.to_string(), |tier| tier.id.clone())
}

/// 读 Codex 的输出：一行行，握手时同步读，之后交给读线程。
struct Lines {
    reader: BufReader<ChildStdout>,
}

impl Lines {
    /// 读到编号是 `id` 的回答为止（中间的通知交给 `other`）。
    fn until(&mut self, id: u64, mut other: impl FnMut(&Value)) -> Result<Value> {
        let mut line = String::new();
        loop {
            if !crate::launch_env::read_json_line(&mut self.reader, &mut line)? {
                bail!(tr("程序已退出"));
            }
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if value["id"].as_u64() == Some(id) && value.get("method").is_none() {
                if let Some(error) = value.get("error") {
                    bail!("{}", error["message"].as_str().unwrap_or("error"));
                }
                return Ok(value["result"].clone());
            }
            other(&value);
        }
    }
}

/// 握手：依次发 `steps`、等各自的回答（`initialize` 回了先发 `initialized`）。超过
/// [`HANDSHAKE_WAIT`] 还没完就结束程序（读的那头随之读到结尾、报错）。
fn handshake(
    stdin: &mut ChildStdin,
    lines: &mut Lines,
    steps: &[(u64, &str, Value)],
    killer: &fr_core::exec::Killer,
) -> Result<Vec<Value>> {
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
    let mut results = Vec::new();
    let run = (|| -> Result<()> {
        for (id, method, params) in steps {
            write_line(
                stdin,
                &json!({ "id": id, "method": method, "params": params }),
            )?;
            results.push(lines.until(*id, |_| {})?);
            if *method == "initialize" {
                write_line(stdin, &json!({ "method": "initialized", "params": {} }))?;
            }
        }
        Ok(())
    })();
    done.store(true, Ordering::SeqCst);
    if timed_out.load(Ordering::SeqCst) {
        bail!(tr("Codex 未响应"));
    }
    run.map(|()| results)
}

fn write_line(stdin: &mut ChildStdin, value: &Value) -> Result<()> {
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    stdin
        .write_all(&line)
        .and_then(|()| stdin.flush())
        .context(tr("程序已退出"))
}

fn client_info() -> Value {
    json!({ "clientInfo": { "name": "kuai", "title": "Kuai", "version": env!("CARGO_PKG_VERSION") } })
}

pub(crate) fn start(sink: Sink, start: &StartArgs) -> Result<Arc<dyn Driver>> {
    let (tree, pipes) = crate::launch_env::spawn(
        &start.command,
        &["app-server".to_string()],
        &start.cwd,
        &[],
        &super::kuai_env(start),
    )?;
    let killer = tree.killer();
    let mut stdin = pipes.stdin.context(tr("无法获取标准输入"))?;
    let stdout = pipes.stdout.context(tr("无法获取标准输出"))?;
    let stderr = pipes.stderr.context(tr("无法获取标准错误"))?;
    let tail = Arc::new(crate::launch_env::Tail::default());
    {
        let tail = tail.clone();
        std::thread::spawn(move || {
            keep_stderr(stderr, &tail.lines, crate::launch_env::text_of);
            tail.finish();
        });
    }
    let policy = policy(&start.mode);
    let cwd = start.cwd.to_string_lossy().to_string();
    let mut thread = json!({
        "cwd": cwd,
        "approvalPolicy": policy.approval,
        "sandbox": policy.sandbox,
        "approvalsReviewer": policy.reviewer,
    });
    if !start.model.is_empty() {
        thread["model"] = json!(start.model);
    }
    if !start.tier.is_empty() {
        thread["serviceTier"] = json!(start.tier);
    }
    // 自动压缩阈值：只改这个会话（不动 config.toml）
    if start.prefs.compact_at > 0 {
        thread["config"] = json!({ "model_auto_compact_token_limit": start.prefs.compact_at });
    }
    let (method, params) = match start.resume.is_empty() {
        true => ("thread/start", thread),
        false => {
            let mut params = thread;
            params["threadId"] = json!(start.resume);
            ("thread/resume", params)
        }
    };
    let mut lines = Lines {
        reader: BufReader::new(stdout),
    };
    let shaken = handshake(
        &mut stdin,
        &mut lines,
        &[(1, "initialize", client_info()), (2, method, params)],
        &killer,
    );
    let results = match shaken {
        Ok(done) => done,
        Err(err) => {
            killer.kill();
            let tail = tail.settled().join("\n");
            match tail.is_empty() {
                true => return Err(err),
                false => bail!("{err:#}\n{tail}"),
            }
        }
    };
    let version = results[0]["userAgent"]
        .as_str()
        .and_then(|agent| agent.split('/').nth(1))
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap_or_default()
        .to_string();
    let thread_id = results[1]["thread"]["id"]
        .as_str()
        .context(tr("Codex 未返回会话 ID"))?
        .to_string();
    // 实际的速度档：没指定时是配置里的；模型不支持指定的那档时 Codex 去掉它（标准）
    let tier = tier_of(&results[1]["serviceTier"]);
    sink.info(|info| {
        info.session = thread_id.clone();
        info.version = version.clone();
        if info.mode.is_empty() {
            info.mode = "auto".into();
        }
        info.tier = tier.clone();
    });
    sink.caps(Caps {
        modes: modes(),
        steer: true,
        ..Default::default()
    });
    if sink.current().status == Status::Starting {
        sink.status(Status::Idle);
    }
    let codex = Arc::new(Codex {
        inner: Mutex::new(Inner {
            stdin,
            next_id: 10,
            pending: HashMap::new(),
            handler: Handler {
                thread: thread_id,
                cwd,
                command: start.command.clone(),
                ..Default::default()
            },
        }),
        killer,
        killed: AtomicBool::new(false),
        sink: sink.clone(),
        settings: Mutex::new(Settings {
            model: start.model.clone(),
            effort: start.effort.clone(),
            mode: start.mode.clone(),
            tier: start.tier.clone(),
        }),
    });
    {
        let codex = codex.clone();
        std::thread::spawn(move || {
            let mut reader = lines.reader;
            let mut line = String::new();
            loop {
                match crate::launch_env::read_json_line(&mut reader, &mut line) {
                    Ok(false) | Err(_) => break,
                    Ok(true) => {}
                }
                super::debug_log("codex", line.trim_end());
                if let Ok(value) = serde_json::from_str::<Value>(&line) {
                    codex.on_line(&value);
                }
            }
            let status = tree.wait();
            if codex.killed.load(Ordering::SeqCst) {
                return;
            }
            let failed = !status.as_ref().is_ok_and(|status| status.success());
            let tail = tail.settled().join("\n");
            let error = match (failed, tail.is_empty()) {
                (false, _) => None,
                (true, true) => Some(tr("程序意外退出").to_string()),
                (true, false) => Some(tail),
            };
            codex.sink.exited(error);
        });
    }
    codex.request("model/list", json!({}), Pending::Models)?;
    codex.request("account/rateLimits/read", json!({}), Pending::Limits)?;
    let cwd = lock(&codex.inner).handler.cwd.clone();
    codex.request(
        "skills/list",
        json!({ "cwds": [cwd.clone()] }),
        Pending::Skills,
    )?;
    codex.request("config/read", json!({ "cwd": cwd }), Pending::Config)?;
    Ok(codex)
}

/// `skills/list` 的回答：(名字和路径, `$` 菜单列的)。关掉的不列。
fn skills_of(result: &Value) -> (Vec<(String, String)>, Vec<Command>) {
    let mut skills = Vec::new();
    let mut commands = Vec::new();
    for entry in result["data"].as_array().into_iter().flatten() {
        for skill in entry["skills"].as_array().into_iter().flatten() {
            if skill["enabled"].as_bool() == Some(false) {
                continue;
            }
            let Some(name) = skill["name"].as_str() else {
                continue;
            };
            skills.push((
                name.to_string(),
                skill["path"].as_str().unwrap_or_default().to_string(),
            ));
            commands.push(Command {
                name: name.to_string(),
                detail: skill["shortDescription"]
                    .as_str()
                    .or_else(|| skill["description"].as_str())
                    .unwrap_or_default()
                    .to_string(),
                hint: String::new(),
                skill: true,
            });
        }
    }
    (skills, commands)
}

/// 新建会话页列模型、技能用：启动一次、问 `model/list` 和用户的技能（仓库里的开了会话才有），
/// 读完就结束。
pub(crate) fn probe(command: &str) -> Result<Caps> {
    let home = std::path::PathBuf::from(fr_core::dir::home());
    let (tree, pipes) =
        crate::launch_env::spawn(command, &["app-server".to_string()], &home, &[], &[])?;
    let killer = tree.killer();
    std::thread::spawn(move || {
        let _ = tree.wait();
    });
    let mut stdin = pipes.stdin.context(tr("无法获取标准输入"))?;
    let stdout = pipes.stdout.context(tr("无法获取标准输出"))?;
    let mut lines = Lines {
        reader: BufReader::new(stdout),
    };
    let shaken = handshake(
        &mut stdin,
        &mut lines,
        &[
            (1, "initialize", client_info()),
            (2, "model/list", json!({})),
        ],
        &killer,
    );
    // 技能、配置问不到（旧版没有这些方法）不影响模型列表
    let skills = shaken.is_ok().then(|| {
        let ask = json!({ "cwds": [home.to_string_lossy()] });
        handshake(&mut stdin, &mut lines, &[(3, "skills/list", ask)], &killer)
    });
    let config = shaken.is_ok().then(|| {
        let ask = json!({ "cwd": home.to_string_lossy() });
        handshake(&mut stdin, &mut lines, &[(4, "config/read", ask)], &killer)
    });
    killer.kill();
    let results = shaken?;
    let commands = match skills {
        Some(Ok(skills)) => skills_of(&skills[0]).1,
        _ => Vec::new(),
    };
    let models = models(&results[1]);
    let tier = match config {
        Some(Ok(config)) => config_tier(&config[0], &models),
        _ => String::new(),
    };
    Ok(Caps {
        models,
        modes: modes(),
        commands,
        steer: true,
        tier,
    })
}

/// 额度（`quota.get`，见 `quota.rs`）：启动一次 `app-server`，返回 `account/read`、
/// `account/rateLimits/read` 的回答（不花额度）。
pub(crate) fn usage(command: &str) -> Result<(Value, Value)> {
    let home = std::path::PathBuf::from(fr_core::dir::home());
    let (tree, pipes) =
        crate::launch_env::spawn(command, &["app-server".to_string()], &home, &[], &[])?;
    let killer = tree.killer();
    std::thread::spawn(move || {
        let _ = tree.wait();
    });
    let mut stdin = pipes.stdin.context(tr("无法获取标准输入"))?;
    let stdout = pipes.stdout.context(tr("无法获取标准输出"))?;
    let mut lines = Lines {
        reader: BufReader::new(stdout),
    };
    let results = handshake(
        &mut stdin,
        &mut lines,
        &[
            (1, "initialize", client_info()),
            (2, "account/read", json!({})),
            (3, "account/rateLimits/read", json!({})),
        ],
        &killer,
    );
    killer.kill();
    let mut results = results?;
    let limits = results.pop().unwrap_or_default();
    let account = results.pop().unwrap_or_default();
    Ok((account, limits))
}

/// `config/read` 回的 → 配置里的速度档（模型列表里的编号）；没配是空的。
fn config_tier(result: &Value, models: &[Model]) -> String {
    match result["config"]["service_tier"].as_str() {
        Some(tier) if !tier.is_empty() => configured_tier(tier, models),
        _ => String::new(),
    }
}

fn models(result: &Value) -> Vec<Model> {
    result["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|model| model["hidden"].as_bool() != Some(true))
        .filter_map(|model| {
            let id = model["id"]
                .as_str()
                .or_else(|| model["model"].as_str())?
                .to_string();
            Some(Model {
                name: model["displayName"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                detail: model["description"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                efforts: model["supportedReasoningEfforts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|e| e["reasoningEffort"].as_str().map(str::to_string))
                    .collect(),
                effort: model["defaultReasoningEffort"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                default: model["isDefault"].as_bool() == Some(true),
                tiers: model["serviceTiers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|tier| {
                        let id = tier["id"].as_str().filter(|id| !id.is_empty())?;
                        // 标准速度我们自己列
                        (id != fr_core::agent::TIER_STANDARD).then(|| Tier {
                            id: id.to_string(),
                            name: tier["name"].as_str().unwrap_or_default().to_string(),
                            detail: tier["description"].as_str().unwrap_or_default().to_string(),
                        })
                    })
                    .collect(),
                id,
            })
        })
        .collect()
}

/// 去掉日志里的颜色序列。
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

enum Pending {
    Models,
    Limits,
    Skills,
    /// `config/read`：配置里的速度档
    Config,
    /// `turn/start`：回的里面有这一轮的编号
    Turn,
    /// `turn/steer`：插进这一轮的那句话（被拒——比如这一轮刚好结束——就标未送达）
    Steer(String),
    /// `turn/interrupt`：被拒（这一轮已经完了）就不再显示正在停止
    Interrupt,
    /// `thread/compact/start`
    Compact,
}

/// 下一轮用的（Codex 每一轮带着）。空着的不带，用会话原来的。
struct Settings {
    model: String,
    effort: String,
    mode: String,
    tier: String,
}

struct Codex {
    inner: Mutex<Inner>,
    killer: fr_core::exec::Killer,
    killed: AtomicBool,
    sink: Sink,
    settings: Mutex<Settings>,
}

struct Inner {
    stdin: ChildStdin,
    next_id: u64,
    pending: HashMap<u64, Pending>,
    handler: Handler,
}

impl Codex {
    fn request(&self, method: &str, params: Value, pending: Pending) -> Result<()> {
        let mut inner = lock(&self.inner);
        inner.next_id += 1;
        let id = inner.next_id;
        inner.pending.insert(id, pending);
        write_line(
            &mut inner.stdin,
            &json!({ "id": id, "method": method, "params": params }),
        )
    }

    fn on_line(&self, value: &Value) {
        self.sink.alive();
        let mut inner = lock(&self.inner);
        let has_method = value.get("method").is_some();
        let has_id = value.get("id").is_some_and(|id| !id.is_null());
        if !has_method && has_id {
            // 我们发的请求的回答
            let Some(pending) = value["id"]
                .as_u64()
                .and_then(|id| inner.pending.remove(&id))
            else {
                return;
            };
            let error = value
                .get("error")
                .map(|e| e["message"].as_str().unwrap_or("error").to_string());
            inner
                .handler
                .on_response(&self.sink, pending, &value["result"], error);
            return;
        }
        let replies = match has_id {
            true => inner.handler.on_request(&self.sink, value),
            false => {
                inner.handler.on_notification(&self.sink, value);
                Vec::new()
            }
        };
        for reply in replies {
            let _ = write_line(&mut inner.stdin, &reply);
        }
    }

    fn input(&self, message: &Message) -> Vec<Value> {
        let mut input = Vec::new();
        if !message.text.is_empty() {
            input.push(json!({ "type": "text", "text": message.text, "text_elements": [] }));
        }
        for image in &message.images {
            input.push(json!({ "type": "localImage", "path": image.path.to_string_lossy() }));
        }
        // 文字里提到的技能（`$名字`）
        let inner = lock(&self.inner);
        for (name, path) in &inner.handler.skills {
            if mentions(&message.text, name) {
                input.push(json!({ "type": "skill", "name": name, "path": path }));
            }
        }
        input
    }
}

/// 文字里有没有 `$名字`（后面不接名字里能有的字符）。OpenCode 认技能也用它。
pub(super) fn mentions(text: &str, name: &str) -> bool {
    let needle = format!("${name}");
    text.match_indices(&needle).any(|(at, _)| {
        text[at + needle.len()..]
            .chars()
            .next()
            .is_none_or(|c| !(c.is_alphanumeric() || c == '-' || c == '_'))
    })
}

impl Driver for Codex {
    fn send(&self, message: &Message, how: Delivery) -> Result<()> {
        let input = self.input(message);
        let (thread, turn) = {
            let inner = lock(&self.inner);
            (inner.handler.thread.clone(), inner.handler.turn.clone())
        };
        match (how, turn) {
            (Delivery::Steer, Some(turn)) | (Delivery::Queue, Some(turn)) => self.request(
                "turn/steer",
                json!({ "threadId": thread, "expectedTurnId": turn, "input": input }),
                Pending::Steer(message.id.clone()),
            ),
            _ => {
                let params = {
                    let settings = lock(&self.settings);
                    let policy = policy(&settings.mode);
                    let mut params = json!({
                        "threadId": thread,
                        "input": input,
                        "approvalPolicy": policy.approval,
                        "sandboxPolicy": policy.sandbox_policy,
                        "approvalsReviewer": policy.reviewer,
                    });
                    for (key, value) in [
                        ("model", &settings.model),
                        ("effort", &settings.effort),
                        ("serviceTier", &settings.tier),
                    ] {
                        if !value.is_empty() {
                            params[key] = json!(value);
                        }
                    }
                    params
                };
                self.request("turn/start", params, Pending::Turn)
            }
        }
    }

    fn answer(&self, ask: &Ask, answer: &Answer) -> Result<()> {
        let mut inner = lock(&self.inner);
        let pending = inner
            .handler
            .asks
            .remove(&ask.id)
            .context(tr("此问题已回答"))?;
        let result = match &pending.kind {
            AskSource::Question => {
                let mut answers = serde_json::Map::new();
                if let AskKind::Question { questions } = &ask.kind {
                    for (question, picked) in questions.iter().zip(&answer.answers) {
                        answers.insert(question.id.clone(), json!({ "answers": picked }));
                    }
                }
                json!({ "answers": answers })
            }
            AskSource::Permissions(requested) => {
                let allowed = matches!(
                    choice_kind(ask, &answer.choice),
                    Some(ChoiceKind::Allow | ChoiceKind::Session | ChoiceKind::Always)
                );
                match allowed {
                    true => json!({ "permissions": requested, "scope": "turn" }),
                    false => json!({ "permissions": {} }),
                }
            }
            AskSource::Decisions(decisions) => {
                let picked = answer
                    .choice
                    .strip_prefix('d')
                    .and_then(|n| n.parse::<usize>().ok())
                    .and_then(|n| decisions.get(n))
                    .cloned()
                    .unwrap_or_else(|| json!("decline"));
                if picked == "decline" || picked == "cancel" {
                    inner.handler.declined.insert(pending.item.clone());
                }
                json!({ "decision": picked })
            }
        };
        let written = write_line(
            &mut inner.stdin,
            &json!({ "id": pending.request, "result": result }),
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

    fn interrupt(&self) -> Result<()> {
        let (thread, turn) = {
            let inner = lock(&self.inner);
            (inner.handler.thread.clone(), inner.handler.turn.clone())
        };
        let Some(turn) = turn else {
            return Ok(());
        };
        lock(&self.inner).handler.interrupted = true;
        self.request(
            "turn/interrupt",
            json!({ "threadId": thread, "turnId": turn }),
            Pending::Interrupt,
        )
    }

    /// 压缩对话：Codex 照常报一轮（开始、压缩那一条、结束）。
    fn compact(&self) -> Result<()> {
        let thread = lock(&self.inner).handler.thread.clone();
        self.request(
            "thread/compact/start",
            json!({ "threadId": thread }),
            Pending::Compact,
        )
    }

    fn set(&self, set: &Set) -> Result<()> {
        let mut guard = lock(&self.settings);
        let settings = &mut *guard;
        for (value, field) in [
            (&set.model, &mut settings.model),
            (&set.effort, &mut settings.effort),
            (&set.mode, &mut settings.mode),
            (&set.tier, &mut settings.tier),
        ] {
            if let Some(value) = value {
                *field = value.clone();
            }
        }
        let (model, effort, mode) = (
            settings.model.clone(),
            settings.effort.clone(),
            settings.mode.clone(),
        );
        drop(guard);
        // Codex 每一轮带着这些：下一轮生效。速度档没换的照旧（启动时记的是 Codex 报的实际那档）
        self.sink.info(|info| {
            info.model = model.clone();
            info.effort = effort.clone();
            info.mode = mode.clone();
            if let Some(tier) = &set.tier {
                info.tier = tier.clone();
            }
        });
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

fn choice_kind(ask: &Ask, id: &str) -> Option<ChoiceKind> {
    match &ask.kind {
        AskKind::Approve { choices, .. } | AskKind::Plan { choices, .. } => choices
            .iter()
            .find(|choice| choice.id == id)
            .map(|choice| choice.kind),
        _ => None,
    }
}

/// 一个要回答的请求从哪来、怎么回。
enum AskSource {
    /// 批准：可选的决定（`accept`、`{acceptWithExecpolicyAmendment: …}` 这些）
    Decisions(Vec<Value>),
    Question,
    /// 要更多权限：要的那些
    Permissions(Value),
}

struct PendingAsk {
    /// Codex 那边的请求编号（原样回）
    request: Value,
    item: String,
    kind: AskSource,
}

/// 读 Codex 的通知和请求、改会话（不碰进程，测试直接喂 JSON）。
#[derive(Default)]
struct Handler {
    thread: String,
    cwd: String,
    /// 正在进行的这一轮
    turn: Option<String>,
    asks: HashMap<String, PendingAsk>,
    declined: HashSet<String>,
    /// 读文件这类命令：输出不往条里接
    quiet: HashSet<String>,
    /// 思考摘要接到第几段了
    summary_index: HashMap<String, i64>,
    skills: Vec<(String, String)>,
    interrupted: bool,
    /// 这一轮是用量到上限停下的
    limited: bool,
    /// 这一轮报的出错（不再重试的 `error`）：这一轮结束时写成出错的一条（`turn/completed` 自己带着
    /// 出错的用它的）
    error: Option<Body>,
    /// 开始压缩时的上下文大小
    compact_before: Option<u64>,
    /// 压完写的那条提示、压缩前多大：下次报上下文时补上压完的大小
    compacted: Option<(String, Option<u64>)>,
    /// 配置里写的速度档（原样）
    config_tier: Option<String>,
    /// 开会话的预设命令（额度按它找是哪个登录）
    command: String,
}

impl Handler {
    fn on_response(
        &mut self,
        sink: &Sink,
        pending: Pending,
        result: &Value,
        error: Option<String>,
    ) {
        if let Some(error) = error {
            match pending {
                Pending::Turn => {
                    let id = sink.local_id();
                    let fail = super::guess_fail(&error);
                    let mut item =
                        sink.new_item(id, ItemStatus::Failed, Body::failure(error, fail));
                    item.end = Some(item.at);
                    sink.item(item);
                    sink.end_turn(TurnEnd::Failed);
                }
                // 插话被拒：这句没交给程序，原文留在对话里（标未送达），这一轮照旧
                Pending::Steer(id) => {
                    super::debug_log("codex", &format!("turn/steer 被拒：{error}"));
                    sink.undelivered(&id);
                }
                Pending::Interrupt => sink.not_stopping(),
                Pending::Compact => sink.compact_failed(&error),
                _ => {}
            }
            return;
        }
        match pending {
            Pending::Models => {
                let list = models(result);
                let mut caps = sink_caps(sink);
                caps.models = list;
                // 配置先回来的：有了模型列表再认一次速度档的名字
                if let Some(tier) = &self.config_tier {
                    caps.tier = configured_tier(tier, &caps.models);
                }
                sink.caps(caps);
            }
            Pending::Config => {
                let mut caps = sink_caps(sink);
                caps.tier = config_tier(result, &caps.models);
                self.config_tier = result["config"]["service_tier"]
                    .as_str()
                    .filter(|tier| !tier.is_empty())
                    .map(str::to_string);
                sink.caps(caps);
            }
            Pending::Limits => {
                on_limits(sink, &result["rateLimits"]);
                super::quota::codex_update(&self.command, &result["rateLimits"]);
            }
            Pending::Skills => {
                let (skills, commands) = skills_of(result);
                self.skills = skills;
                let mut caps = sink_caps(sink);
                caps.commands = commands;
                sink.caps(caps);
            }
            Pending::Turn => {
                if let Some(turn) = result["turn"]["id"].as_str() {
                    self.turn = Some(turn.to_string());
                }
            }
            Pending::Steer(_) | Pending::Interrupt | Pending::Compact => {}
        }
    }

    fn on_notification(&mut self, sink: &Sink, value: &Value) {
        let params = &value["params"];
        match value["method"].as_str().unwrap_or_default() {
            "turn/started" => {
                if let Some(turn) = params["turn"]["id"].as_str() {
                    self.turn = Some(turn.to_string());
                }
                sink.begin_turn();
            }
            "item/started" | "item/completed" => {
                let completed = value["method"] == "item/completed";
                self.on_item(sink, &params["item"], completed);
            }
            "item/agentMessage/delta" | "item/commandExecution/outputDelta" => {
                let id = params["itemId"].as_str().unwrap_or_default();
                if !self.quiet.contains(id) {
                    sink.append(id, params["delta"].as_str().unwrap_or_default());
                }
            }
            "item/reasoning/summaryTextDelta" => {
                let id = params["itemId"].as_str().unwrap_or_default();
                let index = params["summaryIndex"].as_i64().unwrap_or(0);
                let last = self.summary_index.insert(id.to_string(), index);
                if last.is_some_and(|last| last != index) {
                    sink.append(id, "\n\n");
                }
                sink.append(id, params["delta"].as_str().unwrap_or_default());
            }
            "turn/plan/updated" => {
                let turn = params["turnId"].as_str().unwrap_or_default();
                let todos: Vec<Todo> = params["plan"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|step| Todo {
                        text: step["step"].as_str().unwrap_or_default().to_string(),
                        state: match step["status"].as_str() {
                            Some("completed") => TodoState::Done,
                            Some("inProgress" | "in_progress") => TodoState::Active,
                            _ => TodoState::Pending,
                        },
                    })
                    .collect();
                let id = format!("plan-{turn}");
                let item = match sink.get(&id) {
                    Some(mut item) => {
                        item.body = Body::Todo { todos };
                        item
                    }
                    None => sink.new_item(id, ItemStatus::Done, Body::Todo { todos }),
                };
                sink.item(item);
            }
            "thread/tokenUsage/updated" => {
                let usage = &params["tokenUsage"];
                let used = usage["last"]["totalTokens"].as_u64().unwrap_or(0);
                let max = usage["modelContextWindow"].as_u64().unwrap_or(0);
                if max > 0 {
                    sink.info(|info| info.context = Some(fr_core::agent::Context { used, max }));
                }
                // 刚压完：补上压完的大小
                if let Some((id, before)) = self.compacted.take() {
                    let text = fr_core::agent_view::compacted_note(before, Some(used));
                    sink.note(Some(id), text, false);
                }
            }
            "account/rateLimits/updated" => {
                on_limits(sink, &params["rateLimits"]);
                super::quota::codex_update(&self.command, &params["rateLimits"]);
            }
            "thread/name/updated" => {
                if let Some(name) = params["threadName"].as_str() {
                    let name = name.to_string();
                    sink.info(|info| info.title = name.clone());
                }
            }
            "serverRequest/resolved" => {
                let request = &params["requestId"];
                let found = self
                    .asks
                    .iter()
                    .find(|(_, ask)| &ask.request == request)
                    .map(|(id, _)| id.clone());
                if let Some(id) = found {
                    self.asks.remove(&id);
                    sink.answered(&id);
                }
            }
            "error" => {
                let error = &params["error"];
                let text = error["message"].as_str().unwrap_or_default().to_string();
                let fail = codex_fail(&error["codexErrorInfo"], &text);
                if fail == Fail::Limit {
                    self.limited = true;
                }
                // 在重试：写原因、第几次（「Reconnecting... 2/5」），有了输出就不再显示
                if params["willRetry"].as_bool() == Some(true) {
                    let (attempt, max) = retry_count(&text).unwrap_or((sink.retries() + 1, 0));
                    sink.retry(Retry {
                        attempt,
                        max,
                        at: None,
                        fail,
                    });
                    return;
                }
                let body = error_body(sink, text, fail);
                // 这一轮结束时再写（`turn/completed` 带着同一个出错）；没在一轮里的马上写
                match self.turn {
                    Some(_) => self.error = Some(body),
                    None => error_item(sink, body),
                }
            }
            "turn/completed" => {
                let turn = &params["turn"];
                let end = match (turn["status"].as_str(), self.interrupted) {
                    (_, true) | (Some("interrupted"), _) => TurnEnd::Stopped,
                    (Some("failed"), _) => TurnEnd::Failed,
                    _ => TurnEnd::Done,
                };
                let error = &turn["error"];
                let reported = (error["message"].as_str())
                    .filter(|message| !message.trim().is_empty())
                    .map(|message| {
                        let fail = codex_fail(&error["codexErrorInfo"], message);
                        error_body(sink, message.to_string(), fail)
                    });
                let body = match end {
                    TurnEnd::Failed => reported.or(self.error.take()),
                    _ => self.error.take(),
                };
                let limited = std::mem::take(&mut self.limited)
                    || matches!(
                        &body,
                        Some(Body::Error {
                            fail: Fail::Limit,
                            ..
                        })
                    );
                let limit = (limited && end == TurnEnd::Failed)
                    .then(|| full_limit(&sink.current().limits))
                    .flatten();
                if let Some(mut body) = body {
                    if let Body::Error {
                        fail,
                        limit: name,
                        resets,
                        ..
                    } = &mut body
                        && limited
                    {
                        *fail = Fail::Limit;
                        if let Some((full, at)) = &limit {
                            *name = full.clone();
                            *resets = *at;
                        }
                    }
                    error_item(sink, body);
                }
                self.error = None;
                for id in self.asks.keys() {
                    sink.answered(id);
                }
                self.asks.clear();
                self.turn = None;
                self.interrupted = false;
                sink.end_turn(end);
                // 用量到上限停下的：用满的那项重置后自动接着做
                if let Some((_, Some(at))) = limit {
                    sink.limit_reset(at);
                }
            }
            _ => {}
        }
    }

    fn on_item(&mut self, sink: &Sink, item: &Value, completed: bool) {
        let id = item["id"].as_str().unwrap_or_default().to_string();
        if id.is_empty() {
            return;
        }
        // 压缩对话：开始时显示正在压缩，压完写一条（压完的大小等下次报上下文时补上）
        if item["type"] == "contextCompaction" {
            if !completed {
                self.compact_before = sink.current().context.map(|context| context.used);
                sink.compacting(true);
                return;
            }
            let before = self.compact_before.take();
            sink.compacting(false);
            let text = fr_core::agent_view::compacted_note(before, None);
            let id = sink.note(Some(id), text, false);
            self.compacted = Some((id, before));
            return;
        }
        let Some((body, mut status)) = item_body(item, completed) else {
            return;
        };
        if matches!(
            body,
            Body::Tool {
                class: ToolClass::Read | ToolClass::List | ToolClass::Search,
                ..
            }
        ) {
            self.quiet.insert(id.clone());
        }
        if completed && self.declined.remove(&id) {
            status = ItemStatus::Declined;
        }
        let mut next = match sink.get(&id) {
            Some(mut old) => {
                // 逐字接上的文字比开始时的长：开始时的空着，完成时用完整的
                old.body = body;
                old.status = status;
                old
            }
            None => sink.new_item(id, status, body),
        };
        if completed {
            next.end = Some(now_ms());
            self.quiet.remove(&next.id);
            self.summary_index.remove(&next.id);
        }
        sink.item(next);
    }

    fn on_request(&mut self, sink: &Sink, value: &Value) -> Vec<Value> {
        let request = value["id"].clone();
        let params = &value["params"];
        let item = params["itemId"].as_str().unwrap_or_default().to_string();
        let ask_id = format!("r{}", request.to_string().trim_matches('"'));
        let (kind, source) = match value["method"].as_str().unwrap_or_default() {
            "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
                let file = value["method"] == "item/fileChange/requestApproval";
                let decisions: Vec<Value> = match params["availableDecisions"].as_array() {
                    Some(list) if !list.is_empty() => list.clone(),
                    _ => ["accept", "acceptForSession", "decline", "cancel"]
                        .map(|d| json!(d))
                        .to_vec(),
                };
                let mut choices = Vec::new();
                let deny = decisions
                    .iter()
                    .position(|d| d == "decline")
                    .or_else(|| decisions.iter().position(|d| d == "cancel"));
                for (n, decision) in decisions.iter().enumerate() {
                    let (kind, label) = match decision {
                        Value::String(s) if s == "accept" => (ChoiceKind::Allow, String::new()),
                        Value::String(s) if s == "acceptForSession" => {
                            (ChoiceKind::Session, String::new())
                        }
                        Value::String(s) if s == "decline" || s == "cancel" => {
                            if Some(n) != deny {
                                continue;
                            }
                            (ChoiceKind::Deny, String::new())
                        }
                        Value::Object(map) if map.contains_key("acceptWithExecpolicyAmendment") => {
                            let words =
                                map["acceptWithExecpolicyAmendment"]["execpolicy_amendment"]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .filter_map(Value::as_str)
                                    .collect::<Vec<_>>()
                                    .join(" ");
                            (ChoiceKind::Always, words)
                        }
                        _ => continue,
                    };
                    choices.push(Choice {
                        id: format!("d{n}"),
                        kind,
                        label,
                    });
                }
                // 还没画出来的那条（批准先于 item/started 到）补一条
                if !item.is_empty() && sink.get(&item).is_none() && !file {
                    let body = Body::Command {
                        command: shell::shown(params["command"].as_str().unwrap_or_default()),
                        cwd: params["cwd"].as_str().unwrap_or_default().to_string(),
                        detail: String::new(),
                        output: String::new(),
                        exit: None,
                        background: false,
                    };
                    sink.item(sink.new_item(item.clone(), ItemStatus::Running, body));
                }
                (
                    AskKind::Approve {
                        title: match file {
                            true => "fileChange".into(),
                            false => "commandExecution".into(),
                        },
                        detail: params["reason"].as_str().unwrap_or_default().to_string(),
                        choices,
                        custom: false,
                    },
                    AskSource::Decisions(decisions),
                )
            }
            "item/tool/requestUserInput" => (
                AskKind::Question {
                    questions: params["questions"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|q| Question {
                            id: q["id"].as_str().unwrap_or_default().to_string(),
                            header: q["header"].as_str().unwrap_or_default().to_string(),
                            text: q["question"].as_str().unwrap_or_default().to_string(),
                            options: q["options"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|o| {
                                    Some(QuestionOption {
                                        label: o["label"].as_str()?.to_string(),
                                        detail: o["description"]
                                            .as_str()
                                            .unwrap_or_default()
                                            .to_string(),
                                    })
                                })
                                .collect(),
                            multi: false,
                            other: q["isOther"].as_bool() != Some(false),
                        })
                        .collect(),
                },
                AskSource::Question,
            ),
            "item/permissions/requestApproval" => (
                AskKind::Approve {
                    title: "permissions".into(),
                    detail: permissions_detail(
                        params["reason"].as_str().unwrap_or_default(),
                        &params["permissions"],
                    ),
                    choices: vec![
                        Choice {
                            id: "allow".into(),
                            kind: ChoiceKind::Allow,
                            label: String::new(),
                        },
                        Choice {
                            id: "deny".into(),
                            kind: ChoiceKind::Deny,
                            label: String::new(),
                        },
                    ],
                    custom: false,
                },
                AskSource::Permissions(params["permissions"].clone()),
            ),
            other => {
                // MCP 的表单这类：不支持，回绝
                let result = match other {
                    "mcpServer/elicitation/request" => json!({ "action": "decline" }),
                    _ => {
                        return vec![json!({
                            "id": request,
                            "error": { "code": -32601, "message": format!("unsupported: {other}") },
                        })];
                    }
                };
                return vec![json!({ "id": request, "result": result })];
            }
        };
        self.asks.insert(
            ask_id.clone(),
            PendingAsk {
                request,
                item: item.clone(),
                kind: source,
            },
        );
        sink.ask(Ask {
            id: ask_id,
            item,
            kind,
        });
        Vec::new()
    }
}

/// 现在的能力（改一部分再交回去）。
fn sink_caps(sink: &Sink) -> Caps {
    sink.with(|_, core| core.state.caps.clone())
        .unwrap_or_default()
}

/// Codex 的一条 → 我们的一条。不画的（用户的话：我们自己加了）是 None。
fn item_body(item: &Value, completed: bool) -> Option<(Body, ItemStatus)> {
    let text = |key: &str| item[key].as_str().unwrap_or_default().to_string();
    let running = if completed {
        ItemStatus::Done
    } else {
        ItemStatus::Running
    };
    let status_of = |status: &Value| match status.as_str() {
        Some("inProgress") => ItemStatus::Running,
        Some("failed") => ItemStatus::Failed,
        Some("declined") => ItemStatus::Declined,
        Some("completed") => ItemStatus::Done,
        _ => running,
    };
    let body = match item["type"].as_str()? {
        "agentMessage" => (Body::Assistant { text: text("text") }, running),
        "reasoning" => {
            let join = |key: &str| {
                item[key]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n\n")
            };
            let summary = join("summary");
            let text = match summary.is_empty() {
                true => join("content"),
                false => summary,
            };
            (Body::Reasoning { text }, running)
        }
        "commandExecution" => {
            let mut status = status_of(&item["status"]);
            let exit = item["exitCode"].as_i64().map(|code| code as i32);
            if status == ItemStatus::Done && exit.is_some_and(|code| code != 0) {
                status = ItemStatus::Failed;
            }
            let output = tail(&text("aggregatedOutput"), OUTPUT_MAX);
            let raw = text("command");
            let command = shell::shown(&raw);
            let quiet = item["commandActions"]
                .as_array()
                .map(Vec::as_slice)
                .and_then(action_quiet)
                .or_else(|| shell::classify(&raw));
            let body = match quiet {
                Some(quiet) => Body::Tool {
                    class: quiet.class,
                    name: "command".into(),
                    target: quiet.target,
                    detail: quiet.detail,
                    input: command,
                    output: match (quiet.class, status) {
                        (ToolClass::Read, ItemStatus::Done) => String::new(),
                        _ => output,
                    },
                },
                None => Body::Command {
                    command,
                    cwd: text("cwd"),
                    detail: String::new(),
                    output,
                    exit,
                    background: false,
                },
            };
            (body, status)
        }
        "fileChange" => {
            let files = item["changes"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|change| {
                    let path = change["path"].as_str().unwrap_or_default();
                    let diff = change["diff"].as_str().unwrap_or_default();
                    let kind = &change["kind"];
                    let op = match kind["type"].as_str() {
                        Some("add") => EditOp::Add,
                        Some("delete") => EditOp::Delete,
                        _ if kind["move_path"].is_string() => EditOp::Move,
                        _ => EditOp::Update,
                    };
                    let hunks = match (op, diff.contains("@@")) {
                        (EditOp::Add, false) => fr_core::agent::whole_file(diff),
                        _ => fr_core::agent::parse_hunks(diff),
                    };
                    let mut file = FileEdit::new(path, op, hunks);
                    file.to = kind["move_path"].as_str().unwrap_or_default().to_string();
                    file
                })
                .collect();
            (
                Body::Edit {
                    files,
                    output: String::new(),
                },
                status_of(&item["status"]),
            )
        }
        "mcpToolCall" => {
            let output = match item["error"]["message"].as_str() {
                Some(error) => error.to_string(),
                None => content_text(&item["result"]["content"]),
            };
            let status = match item["error"].is_object() {
                true => ItemStatus::Failed,
                false => status_of(&item["status"]),
            };
            (
                Body::Tool {
                    class: ToolClass::Mcp,
                    name: text("tool"),
                    target: format!("{} · {}", text("server"), text("tool")),
                    detail: String::new(),
                    input: pretty(&item["arguments"]),
                    output: tail(&output, OUTPUT_MAX),
                },
                status,
            )
        }
        "dynamicToolCall" => (
            Body::Tool {
                class: ToolClass::Other,
                name: text("tool"),
                target: String::new(),
                detail: String::new(),
                input: pretty(&item["arguments"]),
                output: tail(&content_text(&item["contentItems"]), OUTPUT_MAX),
            },
            match item["success"].as_bool() {
                Some(false) => ItemStatus::Failed,
                _ => status_of(&item["status"]),
            },
        ),
        "webSearch" => (
            Body::Tool {
                class: ToolClass::Web,
                name: "webSearch".into(),
                target: text("query"),
                detail: String::new(),
                input: String::new(),
                output: String::new(),
            },
            running,
        ),
        "imageView" => (
            Body::Tool {
                class: ToolClass::Read,
                name: "imageView".into(),
                target: text("path"),
                detail: String::new(),
                input: String::new(),
                output: String::new(),
            },
            running,
        ),
        "collabAgentToolCall" | "subAgentActivity" => (
            Body::Tool {
                class: ToolClass::Agent,
                name: text("type"),
                target: item["prompt"]
                    .as_str()
                    .or_else(|| item["agentPath"].as_str())
                    .unwrap_or_default()
                    .chars()
                    .take(200)
                    .collect(),
                detail: text("model"),
                input: String::new(),
                output: String::new(),
            },
            running,
        ),
        "plan" => (Body::Plan { text: text("text") }, running),
        _ => return None,
    };
    Some(body)
}

fn content_text(content: &Value) -> String {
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

fn pretty(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Object(map) if map.is_empty() => String::new(),
        _ => serde_json::to_string_pretty(value).unwrap_or_default(),
    }
}

/// Codex 自己归了类、全是读取、列出、搜索的命令：第一项当目标，其余列在后面。
fn action_quiet(actions: &[Value]) -> Option<shell::Quiet> {
    let first = actions.first()?;
    let all = actions
        .iter()
        .all(|a| matches!(a["type"].as_str(), Some("read" | "listFiles" | "search")));
    if !all {
        return None;
    }
    let class = match first["type"].as_str() {
        Some("read") => ToolClass::Read,
        Some("search") => ToolClass::Search,
        _ => ToolClass::List,
    };
    let target = match class {
        ToolClass::Search => first["query"].as_str(),
        _ => first["path"].as_str(),
    };
    let names: Vec<&str> = actions
        .iter()
        .skip(1)
        .filter_map(|a| a["path"].as_str().or_else(|| a["name"].as_str()))
        .collect();
    Some(shell::Quiet {
        class,
        target: target.unwrap_or_default().to_string(),
        detail: names.join(", "),
    })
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

/// 额外权限的确认卡上写的：程序给的原因，批准后给出去的范围（网络、读写哪些路径，这一轮内有效）。
/// 认不出的项原样列出。
fn permissions_detail(reason: &str, permissions: &Value) -> String {
    let mut lines = Vec::new();
    if !reason.trim().is_empty() {
        lines.push(reason.trim().to_string());
    }
    for (key, value) in permissions.as_object().into_iter().flatten() {
        match key.as_str() {
            "network" => {
                if value["enabled"].as_bool() == Some(true) {
                    lines.push(tr("网络访问").to_string());
                }
            }
            "fileSystem" => {
                let paths = |key: &str| -> Vec<&str> {
                    (value[key].as_array().into_iter().flatten())
                        .filter_map(Value::as_str)
                        .collect()
                };
                let (read, write) = (paths("read"), paths("write"));
                if !read.is_empty() {
                    lines.push(fr_core::tf!("读取：{paths}", paths = read.join("、")));
                }
                if !write.is_empty() {
                    lines.push(fr_core::tf!("写入：{paths}", paths = write.join("、")));
                }
            }
            _ if !value.is_null() => lines.push(format!("{key}: {value}")),
            _ => {}
        }
    }
    lines.push(tr("批准后本轮内有效").to_string());
    lines.join("\n")
}

/// 用量：`primary`、`secondary` 两个窗口。和左栏的额度同一套换算（[`super::quota::codex_windows`]：
/// 往上取整，没写长度的按 5 小时、每周）。
fn on_limits(sink: &Sink, limits: &Value) {
    let list: Vec<Limit> = (super::quota::codex_windows(limits).into_iter())
        .map(|window| Limit {
            name: window.span,
            label: String::new(),
            used: window.used,
            resets: window.resets,
        })
        .collect();
    if !list.is_empty() {
        sink.info(|info| info.limits = list.clone());
    }
}

/// 用量到上限停下后，是哪一档、等哪个时刻再接着做：用满了的那档（几档都满了的等最晚重置的）；
/// 程序说用满了、各档却都没到 100 的（只报了别的档），用得最多的那档。不知道重置时刻的不自动继续。
fn full_limit(limits: &[Limit]) -> Option<(String, Option<u64>)> {
    let full = (limits.iter())
        .filter(|limit| limit.used >= 100)
        .max_by_key(|limit| limit.resets);
    let limit = full.or_else(|| limits.iter().max_by_key(|limit| limit.used))?;
    Some((limit.name.clone(), limit.resets))
}

/// 出错的那一条；请求失败的写上这一轮重试了几次。
fn error_body(sink: &Sink, text: String, fail: Fail) -> Body {
    let mut body = Body::failure(text, fail);
    if let Body::Error { retries, .. } = &mut body
        && fail.transient()
    {
        *retries = sink.retries();
    }
    body
}

fn error_item(sink: &Sink, body: Body) {
    let mut item = sink.new_item(sink.local_id(), ItemStatus::Failed, body);
    item.end = Some(item.at);
    sink.item(item);
}

/// 重试的第几次：「Reconnecting... 2/5」里的 (2, 5)。
fn retry_count(text: &str) -> Option<(u32, u32)> {
    let slash = text.rfind('/')?;
    let digits = |s: &str| -> Option<u32> { s.parse().ok() };
    let before = &text[..slash];
    let start = before
        .rfind(|c: char| !c.is_ascii_digit())
        .map_or(0, |at| at + 1);
    let after = &text[slash + 1..];
    let end = after
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(after.len());
    Some((digits(&before[start..])?, digits(&after[..end])?))
}

/// Codex 的出错类别（`codexErrorInfo`）归类；没给的按原话猜。
fn codex_fail(info: &Value, text: &str) -> Fail {
    if let Some(kind) = info.as_str() {
        return match kind {
            "contextWindowExceeded" => Fail::ContextFull,
            "usageLimitExceeded"
            | "sessionBudgetExceeded"
            | "apiKeySpendLimitExceeded"
            | "projectSpendLimitExceeded"
            | "organizationSpendLimitExceeded" => Fail::Limit,
            "rateLimitExceeded" => Fail::RateLimited,
            "serverOverloaded" | "flexUnavailable" | "policyCapacityUnavailable" => {
                Fail::Overloaded
            }
            "internalServerError" => Fail::Server,
            "unauthorized" => Fail::Auth,
            "cyberPolicy" | "bioPolicy" | "misalignmentPolicyViolation" | "inferenceHookDenied" => {
                Fail::Refused
            }
            "sandboxError" => Fail::Execution,
            _ => super::guess_fail(text),
        };
    }
    let Some((kind, detail)) = info.as_object().and_then(|object| object.iter().next()) else {
        return super::guess_fail(text);
    };
    let by_status = (detail["httpStatusCode"].as_u64())
        .map(Fail::of_status)
        .filter(|fail| !fail.is_other());
    match kind.as_str() {
        "httpConnectionFailed"
        | "responseStreamConnectionFailed"
        | "responseStreamDisconnected" => by_status.unwrap_or(Fail::Network),
        "responseTooManyFailedAttempts" => by_status.unwrap_or(Fail::Server),
        _ => by_status.unwrap_or_else(|| super::guess_fail(text)),
    }
}

/// 记下标准错误的最后几行，去掉颜色（按字节读，照 `decode` 解：中文 Windows 上报错是 GBK 的，见
/// [`crate::launch_env::lines_with`]）。
fn keep_stderr(from: impl std::io::Read, tail: &Mutex<Vec<String>>, decode: fn(&[u8]) -> String) {
    for line in crate::launch_env::lines_with(from, decode) {
        let line = strip_ansi(line.trim());
        if line.is_empty() || crate::launch_env::noise(&line) {
            continue;
        }
        crate::launch_env::keep_line(tail, line);
    }
}

#[cfg(test)]
#[path = "codex_tests.rs"]
mod tests;
