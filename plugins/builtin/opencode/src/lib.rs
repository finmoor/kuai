//! OpenCode 的 agent 实现。
//!
//! 终端里的界面只是 OpenCode 后台服务（`opencode serve --service`）的一个客户端，所以这一家不认画面：
//! 读对话、状态、提问都问服务，发话、打断、回答、换模型也交给服务，界面跟着显示。
//!
//! - [`service`]：找服务、连服务
//! - [`http`]：连本机服务用的 HTTP
//! - [`records`]：读对话（服务给的消息 → 条目）
//! - [`forms`]：要人填的（提问工具问的）
//! - [`search`]：在存着的全部对话里搜字，直接读它的库（[`fr_plugin::sqlite`]）
//! - [`config`]：后台服务自己的配置：代理、端口
//!
//! 启动：先经服务建好会话，再起 `opencode --session <号>`（会话不存在时界面停在首页、等说第一句话才
//! 建，那时经服务发的话它不跟）。会话号写在命令里，认会话就看命令。

mod carry;
pub mod config;
#[cfg(test)]
mod fake;
pub mod forms;
pub mod http;
pub mod records;
pub mod search;
pub mod service;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use fr_plugin::manifest::Group;
use fr_plugin::oneshot::{BLIND, Said};
use fr_plugin::proto::*;
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::{Agent, Builtin, Host, Reply, cancelled};
use serde_json::{Value, json};

use fr_core::agent::Body;
use http::{Failed, Http, at_dir};
use service::CALL_WAIT;

/// 清单（`plugin.toml`）。
pub const MANIFEST: &str = include_str!("../plugin.toml");

/// 编进 kuaid 的。
pub const PLUGINS: &[Builtin] = &[Builtin {
    manifest: MANIFEST,
    icons: &[],
    agent: || OpenCode::new(),
    shelf: false,
}];

/// 程序表里的编号。
pub const PROGRAM: &str = "opencode";

/// 状态、提问问到的留这么久（界面一直在重画，kuaid 每变一次问一次）
const VIEW_KEEP: Duration = Duration::from_millis(400);
/// 旁问最多等这么久：比 kuaid 的时限（5 分钟）早一点，好说得出原因
const ASIDE_WAIT: Duration = Duration::from_secs(290);
/// 旁问前面交代的，和它自己的界面写的一样
const ASIDE: &str = "The user is asking a quick side question about the conversation so far. \
                     Answer directly and concisely in markdown from what you already know. \
                     Do not call any tools and do not take any actions.";
/// 服务刚起来、模型列表还是空的：最多等这么久
const MODELS_WAIT: Duration = Duration::from_secs(15);
/// 屏幕不变时 kuaid 隔这么久再来问一次（状态在服务那边，不看屏幕）
const VIEW_TTL_MS: u64 = 1000;
/// 只能做一次的（批准、运行命令）最多等这么久：不能再来一遍，比 kuaid 的时限（1 分钟）早一点
const ONCE_WAIT: Duration = Duration::from_secs(45);
/// 命令转到后台以后，程序最多这么久去看收件箱
const TAKEN: Duration = Duration::from_millis(1500);
/// 子任务最多几层
const DEPTH: usize = 8;
/// 压缩对话的命令
const COMPACT: &str = "compact";

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

/// 一个开着的会话：kuaid `session.open` 时给的，和命令里写的会话号。
#[derive(Clone)]
struct Open {
    open: SessionOpen,
    conversation: Option<String>,
}

/// 连着的一个后台服务，和问过它的几样。
#[derive(Clone)]
struct Served {
    http: Http,
    /// 是哪一个（[`service::which`]）；没有的不看它换过没有
    which: Option<String>,
    known: Arc<Mutex<Known>>,
}

#[derive(Default)]
struct Known {
    /// 各模型（`提供方/模型`）的上下文上限
    windows: HashMap<String, u64>,
    /// 各会话的上级；主会话的是空的
    parents: HashMap<String, String>,
    /// 替 Kuai 登记的 MCP 服务：（目录，名称）→ 内容
    carried: HashMap<(String, String), Value>,
    /// 说到过的目录
    met: HashSet<String>,
    /// 看着它重新启动了没有（`carry::watch`）
    watched: bool,
}

impl Served {
    /// 还是 `file` 里写的那一个，没有重新启动过。
    fn same(&self, file: &Path) -> bool {
        self.which.is_none() || self.which == service::which(file)
    }

    /// 登记着的：（目录，名称）。
    fn carried(&self) -> Vec<(String, String)> {
        self.known().carried.keys().cloned().collect()
    }

    fn known(&self) -> MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// 一套目录的后台服务，连不上了重新找。
type Slot = Arc<Mutex<Option<Served>>>;

pub struct OpenCode {
    sessions: Mutex<HashMap<String, Open>>,
    /// 各套目录（各个账号）的后台服务，照它写地址的文件分
    services: Mutex<HashMap<PathBuf, Slot>>,
    books: records::Books,
    /// 各会话上次问到的状态
    views: Mutex<HashMap<String, (Instant, View)>>,
    forms: forms::Forms,
    /// 编号用：同一毫秒里的第几个
    made: Mutex<u64>,
    host: OnceLock<Host>,
}

impl Default for OpenCode {
    fn default() -> Self {
        OpenCode {
            sessions: Mutex::default(),
            services: Mutex::default(),
            books: records::Books::new(now_ms()),
            views: Mutex::default(),
            forms: forms::Forms::default(),
            made: Mutex::default(),
            host: OnceLock::new(),
        }
    }
}

/// 命令里写的会话号：`--session <号>`、`-s <号>`、`--session=<号>`。
fn session_arg(argv: &[String]) -> Option<String> {
    let mut args = argv.iter();
    while let Some(arg) = args.next() {
        let found = match arg.as_str() {
            "--session" | "-s" => args.next().cloned(),
            other => other.strip_prefix("--session=").map(str::to_string),
        };
        if let Some(id) = found.filter(|id| id.starts_with("ses")) {
            return Some(id);
        }
    }
    None
}

/// 用的不是共用的后台服务：自己另起一个（`--standalone`），或者连别处的（`--server`）。
fn apart(argv: &[String]) -> bool {
    (argv.iter())
        .any(|arg| arg == "--standalone" || arg == "--server" || arg.starts_with("--server="))
}

/// 在运行环境里起的计划：里面连不上主机的后台服务，它自己起一个的话又会改掉主机上服务的那个文件，所以不用服务
/// （`--standalone`）。读对话、发话都要问服务，这样起的只能在终端里用。
fn standalone(ask: &LaunchAsk, resume: Option<&Ref>) -> Reply<Plan> {
    let mut argv = match ask.ctx.argv.is_empty() {
        true => vec!["opencode".to_string()],
        false => ask.ctx.argv.clone(),
    };
    if !apart(&argv) {
        argv.push("--standalone".into());
    }
    if let Some(reference) = resume {
        if !reference.conversation.starts_with("ses") {
            return Err(RpcError::bad_params("会话号不对").en("Invalid conversation ID"));
        }
        argv.extend(["--session".into(), reference.conversation.clone()]);
    }
    let dirs = service::dirs(&ask.ctx);
    for dir in &dirs {
        let _ = std::fs::create_dir_all(dir);
    }
    Ok(Plan {
        argv,
        conversation: resume.map(|reference| reference.conversation.clone()),
        ready_ms: 20_000,
        refused: vec![Refused::new(
            "chat",
            "OpenCode 在运行环境中只能在终端里使用",
            "OpenCode can only be used in the terminal when it runs in an environment",
        )],
        mounts: (dirs.iter())
            .map(|dir| Mount::rw("config", dir.to_string_lossy()))
            .collect(),
        ..Plan::default()
    })
}

/// `提供方/模型` → 服务认的写法。
fn model_ref(model: &str) -> Reply<Value> {
    let (provider, id) = model.split_once('/').ok_or_else(|| {
        RpcError::bad_params(format!("模型要写成「提供方/模型」：{model}"))
            .en(format!("Write the model as provider/model: {model}"))
    })?;
    Ok(json!({ "providerID": provider, "id": id }))
}

/// 思考深度是模型的一档（`variant`）；空着是不指定。
fn with_effort(mut model: Value, effort: &str) -> Value {
    if !effort.is_empty() {
        model["variant"] = json!(effort);
    }
    model
}

/// 斜杠命令：名字、后面的字。
fn slash(text: &str) -> Option<(&str, &str)> {
    let text = text.trim().strip_prefix('/')?;
    let (name, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    (!name.is_empty()).then(|| (name, rest.trim_start()))
}

/// 派出去的子会话 `sub` 的编号；空的是主对话。
fn child(sub: &str) -> Reply<Option<&str>> {
    match sub {
        "" => Ok(None),
        sub if sub.starts_with("ses") && !sub.contains(['/', '?', '#']) => Ok(Some(sub)),
        _ => Err(RpcError::bad_params("会话号不对").en("Invalid conversation ID")),
    }
}

/// 话里提到了技能 `name`（`$名字`，前后不连着别的字母、数字）。
fn mentions(text: &str, name: &str) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    let tag = format!("${name}");
    (text.match_indices(&tag)).any(|(at, _)| {
        !text[..at]
            .chars()
            .next_back()
            .is_some_and(|c| word(c) || c == '$')
            && !text[at + tag.len()..].chars().next().is_some_and(word)
    })
}

/// 一个能用的模型也没有
const NO_MODEL: &str = "No model specified";

/// 能用的模型。服务刚起来时还没加载完（2.4 起头一次问才去加载）：空的等一等再问，有了再等到不变——先是
/// 全部模型，照登录、配置筛过的不到一秒后才换上。
fn models(http: &Http) -> Reply<Vec<Value>> {
    let since = Instant::now();
    // 空过以后，上一次问到几个
    let mut early: Option<usize> = None;
    loop {
        let mut found = http
            .call("GET", "/api/model", None, CALL_WAIT)
            .map_err(failed)?;
        let found = match found["data"].take() {
            Value::Array(found) => found,
            _ => Vec::new(),
        };
        let settled = !found.is_empty() && early.is_none_or(|count| count == found.len());
        if settled || since.elapsed() >= MODELS_WAIT || cancelled() {
            return Ok(found);
        }
        early = Some(found.len());
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn failed(err: Failed) -> RpcError {
    match err {
        Failed::Away(text) => RpcError::other(format!("连不上 OpenCode 的后台服务：{text}"))
            .en(format!("Cannot connect to the OpenCode service: {text}")),
        Failed::Lost(text) => RpcError::other(format!("OpenCode 的后台服务未回应：{text}"))
            .en(format!("The OpenCode service did not respond: {text}")),
        Failed::Said(_, text) => RpcError::other(text),
    }
}

/// 问什么：方法、地址、正文。
type Request<'a> = (&'a str, &'a str, Option<&'a Value>);

impl OpenCode {
    pub fn new() -> Arc<OpenCode> {
        Arc::new(OpenCode::default())
    }

    fn sessions(&self) -> std::sync::MutexGuard<'_, HashMap<String, Open>> {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn open(&self, at: &At) -> Reply<Open> {
        match self.sessions().get(&at.session) {
            Some(open) if open.open.at.run == at.run => Ok(open.clone()),
            _ => Err(RpcError::stale("没有这个会话").en("No such session")),
        }
    }

    /// 这个终端里的会话号。
    fn conversation(&self, at: &At) -> Reply<String> {
        (self.open(at)?.conversation).ok_or_else(|| {
            RpcError::other("还没认出是哪个会话").en("The conversation is not identified yet")
        })
    }

    fn slot(&self, ctx: &Ctx) -> Slot {
        let mut services = self.services.lock().unwrap_or_else(|e| e.into_inner());
        (services.entry(service::state_file(ctx)).or_default()).clone()
    }

    /// `ctx` 那套目录的服务；`start`：没在运行就起。
    fn served(&self, ctx: &Ctx, start: bool) -> Reply<Served> {
        let (slot, file) = (self.slot(ctx), service::state_file(ctx));
        let mut kept = slot.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(served) = (kept.as_ref())
            .filter(|served| served.same(&file) && service::version(&served.http).is_some())
        {
            return Ok(served.clone());
        }
        let found = Served {
            http: service::connect(ctx, start)?,
            which: service::which(&file),
            known: Arc::default(),
        };
        // 换了一个：以前登记的 MCP 服务没了
        let lost = kept.replace(found.clone());
        if lost.is_some_and(|lost| !std::mem::take(&mut lost.known().carried).is_empty())
            && let Some(host) = self.host.get()
        {
            host.carry_lost("opencode");
        }
        Ok(found)
    }

    /// 已经连着的就用它（不每次探活）；没有再找。
    fn served_kept(&self, ctx: &Ctx) -> Reply<Served> {
        let slot = self.slot(ctx);
        let kept = slot.lock().unwrap_or_else(|e| e.into_inner()).clone();
        match kept {
            Some(served) if served.same(&service::state_file(ctx)) => Ok(served),
            _ => self.served(ctx, false),
        }
    }

    /// 读哪个对话、问哪个服务：运行中的会话的（还没认出是哪个对话的是 None），或者说好的那个。
    fn kept(
        &self,
        at: Option<&At>,
        reference: Option<&Ref>,
        sub: &str,
    ) -> Reply<Option<(Served, String)>> {
        let (ctx, id, served) = match (at, reference) {
            (Some(at), _) => {
                let open = self.open(at)?;
                let Some(id) = open.conversation else {
                    return Ok(None);
                };
                let served = self.served_kept(&open.open.ctx)?;
                (open.open.ctx, id, served)
            }
            // 没在跑的对话也要服务在：没起就起
            (None, Some(reference)) => {
                let ctx = service::place(reference);
                let served = self.served(&ctx, true)?;
                (ctx, reference.conversation.clone(), served)
            }
            (None, None) => {
                return Err(
                    RpcError::bad_params("没说读哪个对话").en("No conversation to read was given")
                );
            }
        };
        if sub.is_empty() {
            return Ok(Some((served, id)));
        }
        let plain = sub.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        match plain && self.under(&ctx, sub, &id) {
            true => Ok(Some((served, sub.to_string()))),
            false => Err(RpcError::bad_params("没有这个子会话").en("No such subagent")),
        }
    }

    /// 问服务。没发出去的重新找一次服务再问（服务重启过，端口、密码都换了）；发出去了没等到回答的，`once`（再来
    /// 一遍会多做一次）的不重来。
    fn ask(
        &self,
        ctx: &Ctx,
        (method, path, body): Request,
        once: bool,
    ) -> Reply<Result<Value, Failed>> {
        let wait = if once { ONCE_WAIT } else { CALL_WAIT };
        let first = (self.served_kept(ctx)?.http).call(method, path, body, wait);
        let again = match &first {
            Err(Failed::Away(_) | Failed::Said(401, _)) => true,
            Err(Failed::Lost(_)) => !once,
            _ => false,
        };
        if !again {
            return Ok(first);
        }
        Ok((self.served(ctx, false)?.http).call(method, path, body, wait))
    }

    /// 读一样东西。没有的、旧版没有这个地址的是 None。
    fn find(&self, ctx: &Ctx, path: &str) -> Reply<Option<Value>> {
        match self.ask(ctx, ("GET", path, None), false)? {
            Err(Failed::Said(400 | 404, _)) => Ok(None),
            found => found.map(Some).map_err(failed),
        }
    }

    /// 服务列出来的一样东西（命令、技能），照会话所在的目录。
    fn listed(&self, ctx: &Ctx, path: &str) -> Reply<Vec<Value>> {
        let found = self.find(ctx, &at_dir(path, &ctx.cwd))?;
        match found.unwrap_or_default()["data"].take() {
            Value::Array(list) => Ok(list),
            _ => Ok(Vec::new()),
        }
    }

    /// 会话 `id` 的信息。
    fn info(&self, ctx: &Ctx, id: &str) -> Reply<Value> {
        let path = format!("/api/session/{id}");
        let mut found = self
            .ask(ctx, ("GET", &path, None), false)?
            .map_err(failed)?;
        Ok(found["data"].take())
    }

    /// 这个模型（`提供方/模型`）的上下文上限；不知道是 0。头一次问服务要一遍模型列表，记着。
    fn window(&self, served: &Served, model: &str) -> u64 {
        if let Some(max) = served.known().windows.get(model) {
            return *max;
        }
        let Ok(found) = served.http.call("GET", "/api/model", None, CALL_WAIT) else {
            return 0;
        };
        let all = (found["data"].as_array().into_iter().flatten()).filter_map(|one| {
            let id = format!("{}/{}", one["providerID"].as_str()?, one["id"].as_str()?);
            Some((id, one["limit"]["context"].as_u64()?))
        });
        let windows = &mut served.known().windows;
        windows.extend(all);
        // 列表里没有的记成不知道，不每次都问
        *windows.entry(model.to_string()).or_insert(0)
    }

    /// 没选模型时用的，照目录 `dir` 那里的配置。
    fn default_model(&self, ctx: &Ctx, dir: &str) -> Reply<Value> {
        let found = self.find(ctx, &at_dir("/api/model/default", dir))?;
        let model = found.unwrap_or_default()["data"].take();
        match model["id"].is_string() {
            true => Ok(json!({ "providerID": model["providerID"], "id": model["id"] })),
            false => Err(RpcError::other("OpenCode 没有默认模型，请先选择模型")
                .en("OpenCode has no default model. Choose a model first")),
        }
    }

    /// 会话 `id` 现在用的模型，不带思考深度。
    fn model_now(&self, ctx: &Ctx, id: &str) -> Reply<Value> {
        let info = self.info(ctx, id)?;
        let mut messages = Vec::new();
        if !info["model"]["id"].is_string() {
            let found = self.find(ctx, &format!("/api/session/{id}/message?limit=20"))?;
            if let Value::Array(found) = found.unwrap_or_default()["data"].take() {
                messages = found;
                messages.reverse();
            }
        }
        match records::model_of(&info, &messages) {
            Some(model) => Ok(json!({ "providerID": model["providerID"], "id": model["id"] })),
            None => {
                let dir = info["location"]["directory"].as_str();
                self.default_model(ctx, dir.unwrap_or(&ctx.cwd))
            }
        }
    }

    /// 会话 `id` 的上级，主会话的是空的。问不到是 None。
    fn parent(&self, ctx: &Ctx, id: &str) -> Option<String> {
        let served = self.served_kept(ctx).ok()?;
        if let Some(up) = served.known().parents.get(id) {
            return Some(up.clone());
        }
        let info = self.info(ctx, id).ok()?;
        let up = (info["parentID"].as_str().unwrap_or_default()).to_string();
        (served.known().parents).insert(id.to_string(), up.clone());
        Some(up)
    }

    /// `child` 是 `id` 派出去的，隔几层都算。
    fn under(&self, ctx: &Ctx, child: &str, id: &str) -> bool {
        let mut at = child.to_string();
        for _ in 0..DEPTH {
            match self.parent(ctx, &at) {
                Some(up) if up == id => return true,
                Some(up) if !up.is_empty() => at = up,
                _ => return false,
            }
        }
        false
    }

    /// 会话 `id`（信息是 `info`）自己在不在跑、派出去的哪些在跑。子任务起在后台，主会话那一轮先结束。
    fn running(&self, ctx: &Ctx, id: &str, info: &Value) -> Reply<(bool, Vec<String>)> {
        let Some(found) = self.find(ctx, "/api/session/active")? else {
            let busy = info["time"]["busy"].as_u64() > info["time"]["idle"].as_u64();
            return Ok((busy, Vec::new()));
        };
        let all = || (found["data"].as_object().into_iter()).flat_map(|all| all.keys());
        let children = all().filter(|one| *one != id && self.under(ctx, one, id));
        Ok((all().any(|one| one == id), children.cloned().collect()))
    }

    /// 新的消息号，照 OpenCode 自己的写法。同一个号交两遍只算一次。
    fn message_id(&self) -> String {
        let (head, tail) = self.serial();
        format!("msg_{head:012x}{tail}")
    }

    /// 新的会话号，照 OpenCode 自己的写法：前 12 位按位取反，新的排在前面。
    fn new_id(&self) -> String {
        let (head, tail) = self.serial();
        format!("ses_{:012x}{tail}", !head & 0xffff_ffff_ffff)
    }

    /// 编号里的两段：12 位十六进制（毫秒数左移 12 位加序号）、14 位字母数字。
    fn serial(&self) -> (u64, String) {
        let serial = {
            let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
            *made += 1;
            *made
        };
        let now = now_ms();
        let head = ((now << 12) + (serial & 0xfff)) & 0xffff_ffff_ffff;
        // 后 14 位：不用随机数的包，拿时刻、进程号、序号搅一搅
        const ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.subsec_nanos() as u64);
        let mut state = now ^ (nanos << 20) ^ ((std::process::id() as u64) << 40) ^ serial;
        let tail: String = (0..14)
            .map(|_| {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ALPHABET[((state >> 33) % ALPHABET.len() as u64) as usize] as char
            })
            .collect();
        (head, tail)
    }

    /// 启动、恢复的计划。新开的先经服务建好会话（带目录、模型、权限模式）；恢复的照选的换模型、模式。
    fn plan(&self, ask: &LaunchAsk, resume: Option<&Ref>) -> Reply<Plan> {
        if ask.runner.is_some() {
            return standalone(ask, resume);
        }
        let mut argv = match ask.ctx.argv.is_empty() {
            true => vec!["opencode".to_string()],
            false => ask.ctx.argv.clone(),
        };
        if apart(&argv) {
            return Err(RpcError::other(
                "OpenCode 带 --standalone、--server 时没法在对话中使用，请切换到终端",
            ).en("OpenCode started with --standalone or --server cannot be used as a chat. Switch to the terminal"));
        }
        let option = |name: &str| {
            (ask.options.get(name))
                .and_then(Value::as_str)
                .unwrap_or_default()
        };
        let (model, effort, mode) = (option("model"), option("effort"), option("mode"));
        let mut refused = Vec::new();
        if !option("tier").is_empty() {
            refused.push(Refused::new(
                "tier",
                "OpenCode 不分速度档",
                "OpenCode has no speed tiers",
            ));
        }
        self.served(&ask.ctx, true)?;
        let post = |path: &str, body: &Value| {
            (self.ask(&ask.ctx, ("POST", path, Some(body)), true)?).map_err(failed)
        };
        let id = match resume {
            Some(reference) => {
                let id = reference.conversation.clone();
                if !id.starts_with("ses") {
                    return Err(RpcError::bad_params("会话号不对").en("Invalid conversation ID"));
                }
                let model = match (model, effort) {
                    ("", "") => None,
                    ("", _) => Some(self.model_now(&ask.ctx, &id)?),
                    (model, _) => Some(model_ref(model)?),
                };
                if let Some(model) = model {
                    let model = json!({ "model": with_effort(model, effort) });
                    post(&format!("/api/session/{id}/model"), &model)?;
                }
                if !mode.is_empty() {
                    let agent = json!({ "agent": records::agent_of(mode) });
                    post(&format!("/api/session/{id}/agent"), &agent)?;
                }
                id
            }
            None => {
                let id = self.new_id();
                let mut body = json!({ "id": id, "location": { "directory": ask.ctx.cwd } });
                let model = match (model, effort) {
                    ("", "") => None,
                    ("", _) => Some(self.default_model(&ask.ctx, &ask.ctx.cwd)?),
                    (model, _) => Some(model_ref(model)?),
                };
                if let Some(model) = model {
                    body["model"] = with_effort(model, effort);
                }
                if !mode.is_empty() {
                    body["agent"] = json!(records::agent_of(mode));
                }
                post("/api/session", &body)?;
                id
            }
        };
        argv.extend(["--session".to_string(), id.clone()]);
        Ok(Plan {
            argv,
            conversation: Some(id),
            ready_ms: 20_000,
            refused,
            ..Plan::default()
        })
    }

    /// 状态和提问：问服务这个会话在不在干活、有没有等着批准的。
    fn look(&self, open: &Open, rows: u16) -> Reply<View> {
        let mut view = View {
            // 不依据屏幕：哪一行变了都不作废
            noise: vec![[0, rows.saturating_sub(1)]],
            ttl_ms: VIEW_TTL_MS,
            ..View::default()
        };
        let Some(id) = &open.conversation else {
            return Ok(view);
        };
        let ctx = &open.open.ctx;
        let info = &self.info(ctx, id)?;
        let (own, children) = self.running(ctx, id, info)?;
        let busy = own || !children.is_empty();
        view.only_subtasks = busy && !own;
        view.screen = ScreenKind::Input;
        view.can_send = true;
        view.busy = match busy {
            true => Tri::Yes,
            false => Tri::No,
        };
        view.draft = Draft {
            state: DraftState::Empty,
            ..Draft::default()
        };
        if busy {
            let since = match own {
                true => info["time"]["busy"].as_u64(),
                false => (children.iter())
                    .filter_map(|child| self.info(ctx, child).ok()?["time"]["busy"].as_u64())
                    .min(),
            };
            view.progress = Some(Progress {
                secs: since.map(|since| now_ms().saturating_sub(since) / 1000),
                why: "work".into(),
                ..Progress::default()
            });
        }
        let model = &info["model"];
        view.status = Status {
            model: match (model["providerID"].as_str(), model["id"].as_str()) {
                (Some(provider), Some(id)) => Some(format!("{provider}/{id}")),
                _ => None,
            },
            effort: model["variant"].as_str().map(str::to_string),
            mode: Some(records::mode_of(info["agent"].as_str().unwrap_or("build")).to_string()),
            tier: None,
        };
        view.ask = match self.asked(open, id, &children)? {
            Some(ask) => ask,
            None => {
                self.forms.forget(&open.open.at.session);
                AskView {
                    state: Presence::None,
                    ..AskView::default()
                }
            }
        };
        if view.ask.state == Presence::Present {
            view.screen = ScreenKind::Ask;
        }
        Ok(view)
    }

    /// 等着人的头一件：会话 `id` 自己的在前，再是在跑的 `children` 的——终端里的界面一样把它们问的都摆出来。
    fn asked(&self, open: &Open, id: &str, children: &[String]) -> Reply<Option<AskView>> {
        let ctx = &open.open.ctx;
        // 旧版没有表单这个地址
        let first = |owner: &str, what: &str| -> Reply<Option<Value>> {
            let found = self.find(ctx, &format!("/api/session/{owner}/{what}"))?;
            let list = found.unwrap_or_default()["data"].take();
            Ok(list.as_array().and_then(|list| list.first()).cloned())
        };
        for owner in std::iter::once(id).chain(children.iter().map(String::as_str)) {
            if let Some(request) = first(owner, "permission")? {
                return Ok(Some(match owner == id {
                    true => ask_of(&request),
                    false => self.child_ask(ctx, owner, &request)?,
                }));
            }
            if let Some(form) = first(owner, "form")? {
                return Ok(Some(self.forms.ask(&open.open.at.session, &form)));
            }
        }
        Ok(None)
    }

    /// 子会话 `child` 等着批准的 `request`。这个对话的记录里没有这一条：要做的事照子会话自己的消息写，`detail` 写是
    /// 哪个子任务。
    fn child_ask(&self, ctx: &Ctx, child: &str, request: &Value) -> Reply<AskView> {
        let mut ask = ask_of(request);
        ask.mark = format!("{child}/{}", ask.mark);
        let call = std::mem::take(&mut ask.item);
        let info = self.info(ctx, child)?;
        let named = |key: &str| info[key].as_str().filter(|name| !name.trim().is_empty());
        let who = named("title").or_else(|| named("agent")).unwrap_or(child);
        // 去项目外的目录、反复做同一件事：问的不是这一条，范围留在 `detail`
        if matches!(&*ask.title, "external_directory" | "doom_loop") {
            return Ok(ask);
        }
        let message = request["source"]["messageID"].as_str().unwrap_or_default();
        let found = match message.is_empty() {
            true => None,
            false => self.find(ctx, &format!("/api/session/{child}/message/{message}"))?,
        };
        let found = found.unwrap_or_default();
        let part = (found["data"]["content"].as_array().into_iter().flatten())
            .find(|part| part["id"].as_str() == Some(&*call));
        let lines = |text: &str| text.lines().map(str::to_string).collect();
        match part.map(records::call_body) {
            Some(Body::Command { command, cwd, .. }) => {
                (ask.about, ask.body, ask.cwd) = ("command".into(), lines(&command), cwd);
                ask.detail = who.to_string();
            }
            Some(Body::Edit { files, .. }) => {
                (ask.about, ask.files) = ("edit".into(), files);
                ask.detail = who.to_string();
            }
            _ => ask.detail = format!("{who}\n{}", ask.detail),
        }
        Ok(ask)
    }

    /// 做一个动作：请求服务里会话 `owner`（没写是这个终端里的）的 `path`。`once` 见 [`Self::ask`]。
    fn act(&self, at: &At, owner: Option<&str>, request: Request, once: bool) -> Reply<()> {
        let open = self.open(at)?;
        let id = match owner {
            Some(owner) => owner.to_string(),
            None => self.conversation(at)?,
        };
        let (method, path, body) = request;
        let path = format!("/api/session/{id}{path}");
        match self.ask(&open.open.ctx, (method, &path, body), once)? {
            Err(Failed::Lost(_)) => {
                return Err(
                    RpcError::other("OpenCode 的后台服务未回应，不确定是否已生效")
                        .en("The OpenCode service did not respond, so this may or may not have taken effect"),
                );
            }
            done => done.map_err(failed)?,
        };
        self.acted(at);
        Ok(())
    }

    /// 换这个会话的一样设置：再来一遍结果一样。
    fn put(&self, at: &At, path: &str, body: Value) -> Reply<()> {
        self.act(at, None, ("POST", path, Some(&body)), false)
    }

    /// 动过了：下次问状态不用记着的。
    fn acted(&self, at: &At) {
        (self.views.lock().unwrap_or_else(|e| e.into_inner())).remove(&at.session);
    }

    /// 回答表单的一题；一样都没选的是不回答，整张取消。
    fn fill(&self, act: &ActAnswer, (id, at): (&str, usize)) -> Reply<()> {
        let picked: Vec<&str> = (act.answers.iter().flatten())
            .map(|text| text.trim())
            .filter(|text| !text.is_empty())
            .collect();
        let owner = self.forms.owner(&act.at.session, id);
        let owner = owner.as_deref();
        if picked.is_empty() {
            let path = format!("/form/{id}");
            return self.act(&act.at, owner, ("DELETE", &path, None), true);
        }
        match (self.forms).answer(&act.at.session, (id, at), &picked)? {
            Some(answer) => {
                let (path, body) = (format!("/form/{id}/reply"), json!({ "answer": answer }));
                self.act(&act.at, owner, ("POST", &path, Some(&body)), true)
            }
            // 还有下一题
            None => {
                self.acted(&act.at);
                Ok(())
            }
        }
    }
}

/// 一个等着批准的请求 → 提问。`mark` 就是请求的编号（回答时照它回），子会话的前面加上它的会话号。
fn ask_of(request: &Value) -> AskView {
    let list = |key: &str| -> Vec<String> {
        (request[key].as_array().into_iter().flatten())
            .filter_map(|value| value.as_str().map(str::to_string))
            .collect()
    };
    let choice = |id: &str, scope: String| AskChoice {
        id: id.to_string(),
        kind: id.to_string(),
        scope,
        ..AskChoice::default()
    };
    AskView {
        state: Presence::Present,
        mark: request["id"].as_str().unwrap_or_default().to_string(),
        kind: "approve".into(),
        title: request["action"].as_str().unwrap_or_default().to_string(),
        detail: (request["message"].as_str().map(str::to_string))
            .unwrap_or_else(|| list("resources").join("\n")),
        complete: true,
        // 记录里调用的编号就是它
        item: (request["source"]["id"].as_str().unwrap_or_default()).to_string(),
        choices: vec![
            choice("allow", String::new()),
            choice("always", list("save").join(", ")),
            choice("deny", String::new()),
        ],
        ..AskView::default()
    }
}

impl Agent for OpenCode {
    fn initialize(&self, _init: Initialize, host: Host) -> Initialized {
        let _ = self.host.set(host);
        Initialized {
            protocol: fr_plugin::PROTOCOL,
            lanes: Lanes::default(),
            methods: None,
        }
    }

    fn carry_apply(&self, ask: CarryAsk) -> Reply<CarryPlan> {
        carry::plan(&ask)
    }

    fn carry_sync(&self, ask: CarrySync) -> Reply<CarrySynced> {
        self.carried(&ask)
    }

    fn service_sync(&self, ask: ServiceSync) -> Reply<ServiceSynced> {
        config::sync(&ask)
    }

    fn session_open(&self, open: SessionOpen) -> Reply<()> {
        // 两个组记同一份：状态、动作也要知道是哪个会话、哪一套目录。变量只给会话组，画面组的不能盖掉它，单有画面组的
        // 先不认。在运行环境里的、自己另起服务的不经共用的服务，认了也管不着
        let told = open.group == Group::Session;
        let conversation = match !told || open.runner.is_some() || apart(&open.argv) {
            true => None,
            false => session_arg(&open.argv).or_else(|| open.conversation.clone()),
        };
        let kept = Open { conversation, open };
        let mut sessions = self.sessions();
        let run = kept.open.at.run;
        let newer = (sessions.get(&kept.open.at.session)).is_none_or(|old| {
            let old = old.open.at.run;
            old < run || old == run && told
        });
        if newer {
            let session = kept.open.at.session.clone();
            let old = sessions.insert(session.clone(), kept);
            drop(sessions);
            // 同一个终端里换了一次运行：上一次的样子不算
            if old.is_some_and(|old| old.open.at.run < run) {
                let mut views = self.views.lock().unwrap_or_else(|e| e.into_inner());
                views.remove(&session);
            }
        }
        Ok(())
    }

    fn session_close(&self, close: SessionClose) {
        if close.group != Group::Session {
            return;
        }
        let mut sessions = self.sessions();
        if (sessions.get(&close.at.session)).is_some_and(|open| open.open.at.run == close.at.run) {
            let gone = sessions.remove(&close.at.session);
            // 别的终端还开着同一个对话的留着
            if let Some(id) = gone.and_then(|gone| gone.conversation)
                && !(sessions.values()).any(|open| open.conversation.as_ref() == Some(&id))
            {
                self.books.forget(&id);
            }
            (self.views.lock().unwrap_or_else(|e| e.into_inner())).remove(&close.at.session);
            self.forms.forget(&close.at.session);
        }
    }

    /// 运行配置：状态目录里服务的那个文件在哪（哪一个后台服务）。
    fn config_resolve(&self, ConfigAsk { ctx }: ConfigAsk) -> Reply<ConfigResolved> {
        let file = service::state_file(&ctx);
        let dir = (file.parent().unwrap_or(&file).to_string_lossy()).into_owned();
        Ok(ConfigResolved {
            origin: Origin {
                config_dir: dir,
                cwd: ctx.cwd.clone(),
            },
            records: service::told(&ctx),
        })
    }

    fn launch(&self, ask: LaunchAsk) -> Reply<Plan> {
        self.plan(&ask, None)
    }

    fn resume(&self, ask: LaunchAsk) -> Reply<Plan> {
        let Some(reference) = ask.reference.clone() else {
            return Err(
                RpcError::bad_params("没给要恢复的对话").en("No conversation to resume was given")
            );
        };
        self.plan(&ask, Some(&reference))
    }

    fn locate(&self, ask: LocateAsk) -> Reply<Located> {
        let open = self.open(&ask.at)?;
        // 会话号写在命令里；没写的（手敲 `opencode` 起来的）认不出
        let Some(id) = open.conversation else {
            return Ok(Located {
                state: LocateState::Pending,
                ..Located::default()
            });
        };
        let version = (self.served_kept(&open.open.ctx).ok())
            .and_then(|served| service::version(&served.http));
        Ok(Located {
            state: LocateState::Bound,
            conversation: Some(id),
            records: service::told(&open.open.ctx),
            sure: true,
            version: version.filter(|version| !version.is_empty()),
            ..Located::default()
        })
    }

    fn records_read(&self, ask: RecordsAsk) -> Reply<Records> {
        let kept = self.kept(ask.at.as_ref(), ask.reference.as_ref(), &ask.sub)?;
        let Some((served, id)) = kept else {
            return Ok(Records::default());
        };
        let window = |model: &str| self.window(&served, model);
        Ok(records::read(&served.http, &self.books, &id, &ask, window))
    }

    fn records_image(&self, ask: ImageAsk) -> Reply<ImageData> {
        self.kept(ask.at.as_ref(), ask.reference.as_ref(), &ask.sub)?
            .and_then(|(served, id)| records::image(&served.http, &id, &ask.id))
            .ok_or_else(|| RpcError::other("未找到图片").en("Image not found"))
    }

    fn sessions_list(&self, ask: SessionsAsk) -> Reply<Sessions> {
        let http = self.served(&ask.ctx, true)?.http;
        let limit = ask.limit.clamp(1, 200);
        let mut path = format!("/api/session?limit={limit}&parentID=null");
        if let Some(after) = &ask.after {
            path.push_str(&format!("&cursor={after}"));
        }
        let found = http.call("GET", &path, None, CALL_WAIT).map_err(failed)?;
        let plain = |dir: &str| dir.replace('\\', "/").trim_end_matches('/').to_lowercase();
        let here = plain(&ask.ctx.cwd);
        let list = found["data"].as_array().cloned().unwrap_or_default();
        let full = list.len() >= limit;
        let sessions = (list.iter())
            .filter_map(|one| {
                let cwd = one["location"]["directory"].as_str().unwrap_or_default();
                if !here.is_empty() && plain(cwd) != here {
                    return None;
                }
                Some(SessionEntry {
                    reference: Ref {
                        program: PROGRAM.into(),
                        conversation: one["id"].as_str()?.to_string(),
                        origin: Origin {
                            cwd: match here.is_empty() {
                                true => cwd.to_string(),
                                false => ask.ctx.cwd.clone(),
                            },
                            ..Origin::default()
                        },
                        records: service::told(&ask.ctx),
                    },
                    title: one["title"].as_str().unwrap_or_default().to_string(),
                    updated: one["time"]["updated"].as_u64().unwrap_or(0),
                    branch: String::new(),
                    scheduled: false,
                })
            })
            .collect();
        Ok(Sessions {
            sessions,
            next: (found["cursor"]["next"].as_str().map(str::to_string)).filter(|_| full),
        })
    }

    fn sessions_search(&self, ask: SearchAsk) -> Reply<Searched> {
        search::search(&ask)
    }

    /// 问它的后台服务：不建会话，不带工具。
    fn oneshot(&self, ask: OneshotAsk) -> Reply<Oneshot> {
        let mut body = json!({ "prompt": ask.prompt });
        if !ask.model.is_empty() {
            // 没有这一档的模型它不管，照默认的想
            body["model"] = with_effort(model_ref(&ask.model)?, &ask.effort);
        }
        // 服务刚起来时模型、登录还没加载完：先说没有模型，接着拿错的登录去问。出错的隔一会儿再问。不去等
        // `/api/model` 有东西：它另外加载主目录的配置，MCP 服务又多起一份
        let mut cold = self.served(&ask.ctx, false).is_err();
        let http = self.served(&ask.ctx, true)?.http;
        let path = "/api/experimental/generate/text";
        let since = Instant::now();
        // 想完才一次答出来，中间没有动静
        let found = Said::new(&ask.key).blind(|| {
            loop {
                let found = http.call("POST", path, Some(&body), BLIND);
                cold |= matches!(&found, Err(Failed::Said(_, text)) if text.starts_with(NO_MODEL));
                // 到了上限、没有这个地址（不带说明）的，再问也一样
                let over = match &found {
                    _ if cancelled() => true,
                    Ok(_) | Err(Failed::Said(429, _)) => true,
                    Err(Failed::Said(_, text)) => text == "null",
                    Err(_) => false,
                };
                if over || !cold || since.elapsed() >= MODELS_WAIT || cancelled() {
                    break found;
                }
                std::thread::sleep(Duration::from_secs(2));
            }
        });
        let found = found.map_err(|err| match err {
            Failed::Said(404, text) if text == "null" => RpcError::other(
                "此版本的 OpenCode 不支持一次性问答，请更新",
            )
            .en("This version of OpenCode cannot answer a single question. Please update it"),
            Failed::Said(401 | 403, text) => RpcError::new(RpcError::LOGIN, text),
            Failed::Said(429, text) => RpcError::new(RpcError::LIMIT, text),
            Failed::Said(_, text) if text.starts_with(NO_MODEL) => {
                RpcError::new(RpcError::LOGIN, text)
            }
            err => failed(err),
        })?;
        Ok(Oneshot {
            text: found["data"]["text"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .into(),
        })
    }

    fn caps(&self, ask: CapsQuery) -> Reply<fr_core::agent::Caps> {
        use fr_core::agent::{Caps, Command, Mode, Model};
        let http = self.served(&ask.ctx, !ask.quiet)?.http;
        let found = models(&http)?;
        let default =
            (http.call("GET", "/api/model/default", None, CALL_WAIT).ok()).and_then(|value| {
                let model = &value["data"];
                Some(format!(
                    "{}/{}",
                    model["providerID"].as_str()?,
                    model["id"].as_str()?
                ))
            });
        let models = (found.iter())
            .filter(|model| model["enabled"].as_bool() != Some(false))
            .filter(|model| model["status"] != "deprecated")
            .filter_map(|model| {
                let provider = model["providerID"].as_str()?;
                let id = format!("{provider}/{}", model["id"].as_str()?);
                Some(Model {
                    default: Some(&id) == default.as_ref(),
                    id,
                    name: model["name"].as_str().unwrap_or_default().to_string(),
                    detail: provider.to_string(),
                    efforts: (model["variants"].as_array().into_iter().flatten())
                        .filter_map(|variant| variant["id"].as_str().map(str::to_string))
                        .collect(),
                    ..Model::default()
                })
            })
            .collect();
        let mut commands = Vec::new();
        for (path, skill) in [("/api/command", false), ("/api/skill", true)] {
            for entry in self.listed(&ask.ctx, path).unwrap_or_default() {
                let Some(name) = entry["name"].as_str() else {
                    continue;
                };
                commands.push(Command {
                    name: name.to_string(),
                    detail: entry["description"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                    hint: match skill {
                        true => entry["id"].as_str().unwrap_or_default().to_string(),
                        false => String::new(),
                    },
                    skill,
                });
            }
        }
        // 它的界面自己的命令，服务不列；做得了的只有这一条（见 [`Self::act_send`]）
        if !(commands.iter()).any(|command| command.name == COMPACT) {
            commands.push(Command {
                name: COMPACT.to_string(),
                detail: "compact the session".to_string(),
                ..Command::default()
            });
        }
        Ok(Caps {
            models,
            // 权限模式：它的两个主代理
            modes: ["edits", "plan"]
                .into_iter()
                .map(|id| Mode {
                    id: id.to_string(),
                    default: id == "edits",
                })
                .collect(),
            commands,
            // 干活时说的话插进这一轮
            steer: true,
            ..Caps::default()
        })
    }

    fn handoff_path(&self, ask: HandoffAsk) -> Reply<HandoffPath> {
        let id = &ask.reference.conversation;
        let safe =
            id.starts_with("ses") && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if !safe {
            return Err(RpcError::bad_params("会话号不对").en("Invalid conversation ID"));
        }
        let http = (self.served(&service::place(&ask.reference), true)?).http;
        let data = std::env::var_os("KUAI_PLUGIN_DATA").filter(|dir| !dir.is_empty());
        let dir = data.map_or_else(std::env::temp_dir, PathBuf::from);
        let path = (dir.join("handoff")).join(format!("opencode-{id}.json"));
        records::export(&http, id, &path).map_err(RpcError::other)?;
        Ok(HandoffPath {
            path: path.to_string_lossy().into(),
            conversation: None,
        })
    }

    fn view(&self, ask: ViewAsk) -> Reply<View> {
        let open = self.open(&ask.at)?;
        let kept = {
            let views = self.views.lock().unwrap_or_else(|e| e.into_inner());
            (views.get(&ask.at.session))
                .filter(|(at, _)| at.elapsed() < VIEW_KEEP)
                .map(|(_, view)| view.clone())
        };
        let mut view = match kept {
            Some(view) => view,
            None => {
                let view = self.look(&open, ask.screen.rows)?;
                let mut views = self.views.lock().unwrap_or_else(|e| e.into_inner());
                views.insert(ask.at.session.clone(), (Instant::now(), view.clone()));
                view
            }
        };
        view.noise = vec![[0, ask.screen.rows.saturating_sub(1)]];
        Ok(view)
    }

    fn act_send(&self, act: ActSend) -> Reply<()> {
        let open = self.open(&act.at)?;
        let ctx = &open.open.ctx;
        // 派出去的子会话也是一个会话，直接发给它
        let owner = child(&act.sub)?;
        let files: Vec<Value> = (act.images.iter())
            .map(|path| {
                let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
                json!({ "uri": fr_core::term_link::file_url(path), "name": name })
            })
            .collect();
        let mut body = json!({ "files": files });
        // 提到的技能要另外写明，不然只是几个字
        if act.text.contains('$') {
            let skills: Vec<Value> = (self.listed(ctx, "/api/skill")?.iter())
                .filter(|skill| {
                    (skill["name"].as_str()).is_some_and(|name| mentions(&act.text, name))
                })
                .map(|skill| json!({ "id": skill["id"] }))
                .collect();
            if !skills.is_empty() {
                body["skills"] = json!(skills);
            }
        }
        if let Some((name, rest)) = slash(&act.text) {
            let known = self.listed(ctx, "/api/command")?;
            if known.iter().any(|command| command["name"] == name) {
                (body["name"], body["text"]) = (json!(name), json!(rest));
                return self.act(&act.at, owner, ("POST", "/command", Some(&body)), true);
            }
            if name == COMPACT && rest.is_empty() && act.images.is_empty() {
                let body = json!({ "id": self.message_id() });
                return self.act(&act.at, owner, ("POST", "/compact", Some(&body)), false);
            }
        }
        // 干活时说的插进这一轮（OpenCode 的默认做法）。自己编了号：没等到回答时再交一遍也只算一次
        (body["id"], body["text"]) = (json!(self.message_id()), json!(act.text));
        self.act(&act.at, owner, ("POST", "/prompt", Some(&body)), false)
    }

    /// 自己在干活的停自己的；只剩派出去的在跑，停它们。
    fn act_interrupt(&self, act: ActInterrupt) -> Reply<()> {
        if let Some(owner) = child(&act.sub)? {
            let request = ("POST", "/interrupt", Some(&json!({})));
            return self.act(&act.at, Some(owner), request, false);
        }
        let (open, id) = (self.open(&act.at)?, self.conversation(&act.at)?);
        let ctx = &open.open.ctx;
        let (own, children) = self.running(ctx, &id, &self.info(ctx, &id)?)?;
        let targets = match own || children.is_empty() {
            true => vec![id],
            false => children,
        };
        for target in &targets {
            let request = ("POST", "/interrupt", Some(&json!({})));
            self.act(&act.at, Some(target), request, false)?;
        }
        Ok(())
    }

    /// 排着的在会话的收件箱里，下一次问模型以前交给它：卡在命令上的把命令转到后台，正往外写的停下、接着干。
    fn act_push(&self, act: ActPush) -> Reply<()> {
        let (open, id) = (self.open(&act.at)?, self.conversation(&act.at)?);
        let inbox = format!("/api/session/{id}/inbox");
        self.act(
            &act.at,
            None,
            ("POST", "/background", Some(&json!({}))),
            false,
        )?;
        let until = Instant::now() + TAKEN;
        let left = || -> Reply<bool> {
            let found = self.find(&open.open.ctx, &inbox)?.unwrap_or_default();
            Ok(found["data"]
                .as_array()
                .is_some_and(|list| !list.is_empty()))
        };
        while left()? {
            if Instant::now() >= until {
                let stop = ("POST", "/interrupt?resume=true", Some(&json!({})));
                return self.act(&act.at, None, stop, true);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }

    /// 界面上的 `/btw` 用的也是这个接口。它只看会话里的，前几条旁问另外带上。
    fn act_aside(&self, act: ActAside) -> Reply<Asided> {
        let (open, id) = (self.open(&act.at)?, self.conversation(&act.at)?);
        let mut parts = vec![ASIDE.to_string()];
        if !act.before.is_empty() {
            let said = (act.before.iter()).map(|one| format!("Q: {}\nA: {}", one.ask, one.answer));
            parts.push(format!(
                "Earlier side questions and your answers:\n\n{}",
                said.collect::<Vec<_>>().join("\n\n")
            ));
        }
        parts.push(act.text);
        let body = json!({ "prompt": parts.join("\n\n") });
        let http = self.served(&open.open.ctx, false)?.http;
        let path = format!("/api/session/{id}/generate");
        let found =
            (http.call("POST", &path, Some(&body), ASIDE_WAIT)).map_err(|err| match err {
                Failed::Said(404, text) if text == "null" => RpcError::other(
                    "此版本的 OpenCode 不支持 /btw，请更新",
                )
                .en(
                    "This version of OpenCode does not support /btw. Update it to use this command",
                ),
                err => failed(err),
            })?;
        let text = found["data"]["text"].as_str().unwrap_or_default().trim();
        Ok(Asided { text: text.into() })
    }

    fn act_answer(&self, act: ActAnswer) -> Reply<()> {
        if let Some(form) = forms::marked(&act.mark) {
            return self.fill(&act, form);
        }
        let decision = match act.choice.as_str() {
            "allow" => "once",
            "always" => "always",
            "deny" => "reject",
            _ => return Err(RpcError::bad_params("没有这一项").en("No such item")),
        };
        // 子会话问的，记号前面写着它的会话号
        let (owner, request) = match act.mark.split_once('/') {
            Some((owner, request)) => (Some(owner), request),
            None => (None, &*act.mark),
        };
        let (path, body) = (
            format!("/permission/{request}/reply"),
            json!({ "decision": decision }),
        );
        self.act(&act.at, owner, ("POST", &path, Some(&body)), true)
    }

    fn option_set(&self, set: OptionSet) -> Reply<()> {
        match set.id.as_str() {
            "model" => {
                let model = model_ref(&set.value)?;
                self.put(&set.at, "/model", json!({ "model": model }))
            }
            // 思考深度是模型的一档：模型不变，换这一档
            "effort" => {
                let open = self.open(&set.at)?;
                let id = self.conversation(&set.at)?;
                let model = with_effort(self.model_now(&open.open.ctx, &id)?, &set.value);
                self.put(&set.at, "/model", json!({ "model": model }))
            }
            "mode" => {
                let agent = records::agent_of(&set.value);
                self.put(&set.at, "/agent", json!({ "agent": agent }))
            }
            _ => Err(RpcError::unsupported()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fake::Fake;

    #[test]
    fn 会话号_从命令里认_新编的照它的写法() {
        let argv = |text: &str| -> Vec<String> { text.split(' ').map(str::to_string).collect() };
        assert_eq!(
            session_arg(&argv("opencode --session ses_abc")).as_deref(),
            Some("ses_abc")
        );
        assert_eq!(
            session_arg(&argv("opencode -s ses_abc --auto")).as_deref(),
            Some("ses_abc")
        );
        assert_eq!(
            session_arg(&argv("opencode --session=ses_abc")).as_deref(),
            Some("ses_abc")
        );
        assert_eq!(session_arg(&argv("opencode --continue")), None);
        assert_eq!(session_arg(&argv("opencode --session nope")), None);

        let agent = OpenCode::default();
        let (first, second) = (agent.new_id(), agent.new_id());
        for id in [&first, &second] {
            assert!(id.starts_with("ses_") && id.len() == 30, "{id}");
            assert!(id[4..16].bytes().all(|b| b.is_ascii_hexdigit()));
            assert!(id[16..].bytes().all(|b| b.is_ascii_alphanumeric()));
        }
        assert_ne!(first, second);
        // 新的排在前面（前 12 位越来越小）
        assert!(second[4..16] <= first[4..16]);
    }

    #[test]
    fn 运行环境里不用后台服务_带上四个目录() {
        let home = std::env::temp_dir().join(format!("opencode-inside-{}", std::process::id()));
        let mut ask = LaunchAsk {
            runner: Some(Inside::default()),
            ..LaunchAsk::default()
        };
        ask.ctx.home = home.to_string_lossy().into_owned();
        ask.ctx.argv = vec!["opencode".into(), "--auto".into()];
        for (name, dir) in [
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_DATA_HOME", "share"),
            ("XDG_STATE_HOME", "state"),
            ("XDG_CACHE_HOME", "cache"),
        ] {
            let dir = home.join(dir).to_string_lossy().into_owned();
            ask.ctx.env.insert(name.into(), dir);
        }
        let agent = OpenCode::default();
        let plan = agent.launch(ask.clone()).unwrap();
        assert_eq!(plan.argv.join(" "), "opencode --auto --standalone");
        assert_eq!(plan.refused[0].option, "chat");
        let names: Vec<String> = (plan.mounts.iter())
            .map(|mount| mount.path.replace('\\', "/"))
            .collect();
        for (name, dir) in names.iter().zip(["config", "share", "state", "cache"]) {
            assert!(name.ends_with(&format!("{dir}/opencode")), "{names:?}");
        }
        ask.reference = Some(Ref {
            conversation: "ses_abc".into(),
            ..Ref::default()
        });
        let plan = agent.resume(ask).unwrap();
        assert_eq!(
            plan.argv.join(" "),
            "opencode --auto --standalone --session ses_abc"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn 模型的写法_等批准的请求出成提问() {
        let model = model_ref("openai/gpt-6.2-sol").unwrap();
        assert_eq!(model, json!({"providerID": "openai", "id": "gpt-6.2-sol"}));
        assert_eq!(with_effort(model.clone(), ""), model);
        assert_eq!(with_effort(model, "low")["variant"], "low");
        assert!(model_ref("gpt-6.2-sol").is_err());
        let ask = ask_of(
            &json!({"id": "per_1", "sessionID": "ses_1", "action": "bash",
            "resources": ["rm -rf x"], "save": ["rm *"], "source": {"id": "call_9"}}),
        );
        assert_eq!(
            (ask.mark.as_str(), ask.title.as_str(), ask.detail.as_str()),
            ("per_1", "bash", "rm -rf x")
        );
        let ids: Vec<&str> = ask.choices.iter().map(|one| one.id.as_str()).collect();
        assert_eq!(ids, ["allow", "always", "deny"]);
        assert_eq!(ask.choices[1].scope, "rm *");
        assert_eq!(ask.item, "call_9");
        // 去项目外的目录、反复做同一件事也问，带着同一个调用的编号：照名字分得开
        let ask = ask_of(
            &json!({"id": "per_2", "sessionID": "ses_1", "action": "external_directory",
            "resources": ["/srv/other/*"], "save": ["/srv/other/*"], "source": {"id": "call_9"}}),
        );
        assert_eq!(
            (ask.title.as_str(), ask.detail.as_str(), ask.item.as_str()),
            ("external_directory", "/srv/other/*", "call_9")
        );
    }

    /// 会话 `ses_1` 在干活、没有等着人的服务。
    fn service() -> Fake {
        let fake = Fake::new();
        fake.data(
            "/api/session/ses_1",
            json!({"id": "ses_1", "time": {"busy": 2}}),
        );
        fake.data("/api/session/active", json!({"ses_1": {"type": "running"}}));
        fake.data("/api/session/ses_1/permission", json!([]));
        fake
    }

    fn at() -> At {
        At {
            session: "t1".into(),
            run: 1,
            ..At::default()
        }
    }

    fn put(agent: &OpenCode, ctx: &Ctx, http: &Http) {
        let served = Served {
            http: http.clone(),
            which: None,
            known: Arc::default(),
        };
        *agent.slot(ctx).lock().unwrap() = Some(served);
    }

    fn open(agent: &OpenCode, at: At, ctx: &Ctx, argv: &[&str]) {
        let open = json!({ "at": at, "group": Group::Session, "argv": argv, "ctx": ctx });
        (agent.session_open(serde_json::from_value(open).unwrap())).unwrap();
    }

    fn agent(fake: &Fake) -> OpenCode {
        let agent = OpenCode::default();
        put(&agent, &Ctx::default(), &fake.http);
        open(&agent, at(), &Ctx::default(), &["opencode", "-s", "ses_1"]);
        agent
    }

    fn say(text: &str) -> ActSend {
        ActSend {
            at: at(),
            text: text.into(),
            images: Vec::new(),
            sub: String::new(),
        }
    }

    /// 用单独一套目录的：后台服务写地址的文件指着 `port`。
    fn set(name: &str, port: u16) -> Ctx {
        let dir = std::env::temp_dir().join(format!("opencode-{name}-{}", std::process::id()));
        let mut ctx = Ctx::default();
        let base = dir.to_string_lossy().into_owned();
        ctx.env.insert("XDG_STATE_HOME".into(), base);
        let file = service::state_file(&ctx);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let told = json!({"url": format!("http://127.0.0.1:{port}"), "password": "p"});
        std::fs::write(&file, told.to_string()).unwrap();
        ctx
    }

    /// 没有人在听的端口。
    fn dead() -> Http {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        Http::new(listener.local_addr().unwrap().port(), "opencode", "p")
    }

    fn whats(told: &[(String, Value)]) -> Vec<&str> {
        told.iter().map(|(what, _)| what.as_str()).collect()
    }

    #[test]
    fn 附的图照文件的网址交() {
        let fake = service();
        let agent = agent(&fake);
        let images = vec!["C:\\a b\\图#1.png".into()];
        (agent.act_send(ActSend {
            images,
            ..say("看这张")
        }))
        .unwrap();
        agent.act_send(say("你好")).unwrap();
        let want = [
            json!({"text": "看这张", "files": [
                {"uri": "file:///C:/a%20b/%E5%9B%BE%231.png", "name": "图#1.png"}]}),
            json!({"text": "你好", "files": []}),
        ];
        let told: Vec<Value> = (fake.told().into_iter())
            .map(|(_, mut body)| {
                let id = body.as_object_mut().unwrap().remove("id").unwrap();
                assert!(id.as_str().unwrap().starts_with("msg_"));
                body
            })
            .collect();
        assert_eq!(told, want);
    }

    fn asked(agent: &OpenCode) -> AskView {
        // 不用刚才记着的
        agent.acted(&at());
        let screen = Screen::default();
        agent.view(ViewAsk { at: at(), screen }).unwrap().ask
    }

    fn answer(agent: &OpenCode, ask: &AskView, picked: &[&str]) -> Reply<()> {
        agent.act_answer(ActAnswer {
            at: at(),
            mark: ask.mark.clone(),
            choice: String::new(),
            answers: vec![picked.iter().map(|one| one.to_string()).collect()],
        })
    }

    /// 提问工具（`question`）问的在服务里是一张表单。
    #[test]
    fn 提问工具问的_一题一个提问_答完一起交() {
        let option = |name: &str| json!({"value": name, "label": name, "description": "说明"});
        let form = json!({"id": "frm_1", "sessionID": "ses_1", "title": "Questions",
        "metadata": {"kind": "question", "tool": {"messageID": "msg_1", "id": "call_1"}},
        "fields": [
            {"key": "q0", "title": "颜色", "description": "用哪个颜色？", "type": "string",
             "options": [option("红"), option("蓝")], "custom": true},
            {"key": "q1", "title": "配料", "description": "要哪几样？", "type": "multiselect",
             "options": [option("奶酪"), option("火腿")], "custom": true},
        ]});
        let fake = service();
        let forms = "/api/session/ses_1/form";
        fake.data(forms, json!([form]));
        let one = agent(&fake);
        let first = asked(&one);
        assert_eq!(
            (
                first.kind.as_str(),
                first.title.as_str(),
                first.detail.as_str()
            ),
            ("question", "用哪个颜色？", "颜色")
        );
        let kinds = |ask: &AskView| -> Vec<String> {
            ask.choices.iter().map(|one| one.kind.clone()).collect()
        };
        assert_eq!(kinds(&first), ["other", "other", "text", "cancel"]);
        assert_eq!(
            (
                first.choices[1].label.as_str(),
                first.choices[1].hint.as_str()
            ),
            ("蓝", "说明")
        );
        answer(&one, &first, &["蓝"]).unwrap();
        assert!(fake.told().is_empty(), "还有一题");
        // 接着问第二题；头一题的卡片再点不算
        let second = asked(&one);
        assert_eq!(second.title, "要哪几样？");
        assert_eq!(
            kinds(&second),
            ["other", "other", "text", "submit", "cancel"]
        );
        assert_ne!(second.mark, first.mark);
        assert!(answer(&one, &first, &["红"]).is_err());
        answer(&one, &second, &["火腿", "多放点"]).unwrap();
        let want = json!({"answer": {"q0": "蓝", "q1": ["火腿", "多放点"]}});
        let reply = "POST /api/session/ses_1/form/frm_1/reply".to_string();
        assert_eq!(fake.told(), [(reply, want)]);
        fake.data(forms, json!([]));
        assert_eq!(asked(&one).state, Presence::None);

        // 一样都没选是不回答：整张取消
        fake.data(forms, json!([form]));
        answer(&one, &asked(&one), &[]).unwrap();
        assert_eq!(
            whats(&fake.told()),
            ["DELETE /api/session/ses_1/form/frm_1"]
        );
    }

    /// 认不得的字段请人到终端里填，只给一个取消；旧版没有表单，照没有提问。
    #[test]
    fn 要登录网页的表单到终端里填_旧版没有表单() {
        let form = json!({"id": "frm_2", "sessionID": "ses_1", "title": "MCP authorization",
            "fields": [{"key": "a", "type": "external", "url": "https://example.com/login"}]});
        let fake = service();
        let one = agent(&fake);
        assert_eq!(asked(&one).state, Presence::None);
        fake.data("/api/session/ses_1/form", json!([form]));
        let ask = asked(&one);
        assert_eq!(
            (ask.kind.as_str(), ask.title.as_str()),
            ("dialog", "MCP authorization")
        );
        assert_eq!(ask.choices.len(), 1);
    }

    #[test]
    fn 几套目录各连各的服务() {
        let agent = OpenCode::default();
        let fakes = [service(), service()];
        let ctxs = [set("one", fakes[0].port), set("two", fakes[1].port)];
        let place = |n: usize| At {
            session: format!("t{n}"),
            ..at()
        };
        for (n, ctx) in ctxs.iter().enumerate() {
            open(&agent, place(n), ctx, &["opencode", "-s", "ses_1"]);
            // 画面组的不带变量
            let screen = json!({ "at": place(n), "group": Group::Screen, "argv": ["opencode", "-s", "ses_1"] });
            (agent.session_open(serde_json::from_value(screen).unwrap())).unwrap();
        }
        for n in [0, 1, 0] {
            (agent.act_send(ActSend {
                at: place(n),
                ..say("你好")
            }))
            .unwrap();
            assert_eq!(fakes[n].told().len(), 1);
            assert!(fakes[1 - n].told().is_empty());
        }
        // 没在跑的照引用里记着的那一套
        fakes[1].data("/api/session/ses_1/message", json!([]));
        let located = agent.locate(LocateAsk {
            at: place(1),
            ..LocateAsk::default()
        });
        let reference = Ref {
            conversation: "ses_1".into(),
            records: located.unwrap().records,
            ..Ref::default()
        };
        let read = agent.records_read(RecordsAsk {
            reference: Some(reference),
            ..RecordsAsk::default()
        });
        assert_eq!(read.unwrap().state, fr_plugin::proto::RecordsState::Ok);
        assert_eq!(fakes[1].asked("/api/session/ses_1/message").len(), 1);
        assert!(fakes[0].asked("/api/session/ses_1/message").is_empty());
        for ctx in ctxs {
            let _ = std::fs::remove_dir_all(&ctx.env["XDG_STATE_HOME"]);
        }
    }

    /// 服务重启过，端口、密码还是那些：看得出换了一个，登记过的 MCP 服务重新登记。
    #[test]
    fn 服务在同一个端口重启过_重新登记_mcp() {
        let fake = service();
        let agent = OpenCode::default();
        let ctx = set("again", fake.port);
        let (file, url) = (
            service::state_file(&ctx),
            format!("http://127.0.0.1:{}", fake.port),
        );
        let start = |id: &str| {
            let told = json!({"id": id, "pid": 1, "url": url, "password": "p"});
            std::fs::write(&file, told.to_string()).unwrap();
        };
        let one = CarryServer {
            name: "docs".into(),
            command: "docs".into(),
            ..CarryServer::default()
        };
        let place = CarryPlace {
            cwd: "/w".into(),
            mcp: vec![one],
        };
        let ask = CarrySync {
            ctx,
            places: vec![place],
            ours: vec!["docs".into()],
        };
        let puts = || {
            assert!(!agent.carry_sync(ask.clone()).unwrap().away);
            let told = fake.told();
            whats(&told)
                .iter()
                .filter(|what| what.starts_with("PUT"))
                .count()
        };
        start("a");
        assert_eq!((puts(), puts()), (1, 0));
        start("b");
        assert_eq!((puts(), puts()), (1, 0));
    }

    /// 服务重启过，端口换了：没发出去的重新找一次服务再交。
    #[test]
    fn 没发出去的重新找服务再交() {
        let fake = service();
        let ctx = set("moved", fake.port);
        let agent = OpenCode::default();
        put(&agent, &ctx, &dead());
        open(&agent, at(), &ctx, &["opencode", "-s", "ses_1"]);
        agent.act_send(say("你好")).unwrap();
        assert_eq!(whats(&fake.told()), ["POST /api/session/ses_1/prompt"]);
        let _ = std::fs::remove_dir_all(&ctx.env["XDG_STATE_HOME"]);
    }

    #[test]
    fn 没等到回答的_只能做一次的不重来() {
        let fake = service();
        fake.data("/api/command", json!([{"name": "count"}]));
        let agent = agent(&fake);
        // 说的话带着自己编的号，再交一遍还是那一条
        fake.lose("POST /api/session/ses_1/prompt");
        agent.act_send(say("你好")).unwrap();
        let told = fake.told();
        assert_eq!(told.len(), 2);
        assert_eq!(told[0], told[1]);

        let lost = |what: &str, done: Reply<()>| {
            let err = done.unwrap_err();
            assert!(err.said().contains("不确定"), "{err:?}");
            assert_eq!(whats(&fake.told()), [what]);
        };
        let what = "POST /api/session/ses_1/command";
        fake.lose(what);
        lost(what, agent.act_send(say("/count 苹果")));
        let what = "POST /api/session/ses_1/permission/per_1/reply";
        fake.lose(what);
        let reply = ActAnswer {
            at: at(),
            mark: "per_1".into(),
            choice: "allow".into(),
            answers: Vec::new(),
        };
        lost(what, agent.act_answer(reply));
    }

    #[test]
    fn 命令和技能照它的写法交() {
        let fake = service();
        fake.data("/api/command", json!([{"name": "count"}, {"name": "init"}]));
        let skills = json!([{"id": "sk_1", "name": "tidy-notes"}, {"id": "sk_2", "name": "tidy"}]);
        fake.data("/api/skill", skills);
        let agent = agent(&fake);
        let send = |text: &str| {
            agent.act_send(say(text)).unwrap();
            let (what, mut body) = fake.told().remove(0);
            let id = body.as_object_mut().unwrap().remove("id");
            (what.rsplit('/').next().unwrap().to_string(), body, id)
        };
        let (what, body, id) = send("/count 苹果 梨\n桃");
        let want = json!({"name": "count", "text": "苹果 梨\n桃", "files": []});
        assert_eq!((what.as_str(), body, id), ("command", want, None));
        let (what, body, _) = send("/compact");
        assert_eq!((what.as_str(), body), ("compact", json!({})));
        // 不认得的命令、写在话中间的照普通的话
        for text in ["/usr/bin 下面有什么", "先 /count", "/compact 一下"] {
            let (what, body, id) = send(text);
            let want = json!({"text": text, "files": []});
            assert_eq!((what.as_str(), body), ("prompt", want));
            assert!(id.is_some());
        }
        let used = |text: &str| send(text).1["skills"].clone();
        assert_eq!(used("用 $tidy-notes 理一下"), json!([{"id": "sk_1"}]));
        assert_eq!(used("（$tidy，$tidy-notes）").as_array().unwrap().len(), 2);
        assert_eq!(used("$tidy-notesx a$tidy $$tidy $5"), Value::Null);
        let (what, body, _) = send("/count $tidy");
        assert_eq!(what, "command");
        assert_eq!(body["skills"], json!([{"id": "sk_2"}]));
    }

    /// 子任务起在后台：主会话那一轮早完了，批准只列在子会话自己那里。
    #[test]
    fn 子任务要批准的也列出来_停止时停它() {
        let fake = service();
        let one = |id: &str, up: &str, title: &str| json!({"id": id, "parentID": up, "title": title, "time": {"busy": 5, "idle": 4}});
        fake.data(
            "/api/session/ses_1",
            json!({"id": "ses_1", "time": {"busy": 2, "idle": 3}}),
        );
        fake.data("/api/session/ses_2", one("ses_2", "ses_1", "查调用方"));
        fake.data("/api/session/ses_3", one("ses_3", "ses_2", "再往下一层"));
        fake.data("/api/session/ses_9", json!({"id": "ses_9", "time": {}}));
        let all = json!({"ses_3": {"type": "running"}, "ses_9": {"type": "running"}});
        fake.data("/api/session/active", all);
        let request = json!({"id": "per_7", "sessionID": "ses_3", "action": "shell",
            "resources": ["ping -n 3 x"], "save": ["ping *"],
            "source": {"type": "tool", "messageID": "msg_5", "id": "call_5"}});
        fake.data("/api/session/ses_3/permission", json!([request]));
        let call = json!({"type": "tool", "id": "call_5", "name": "shell",
            "state": {"status": "running", "input": {"command": "ping -n 3 x\necho 好", "workdir": "/w"}}});
        fake.data(
            "/api/session/ses_3/message/msg_5",
            json!({"id": "msg_5", "content": [call]}),
        );
        let agent = agent(&fake);
        let screen = Screen::default();
        let view = agent.view(ViewAsk { at: at(), screen }).unwrap();
        assert!(view.only_subtasks);
        assert_eq!(view.screen, ScreenKind::Ask);
        let ask = view.ask;
        assert_eq!(ask.mark, "ses_3/per_7");
        // 这个对话的记录里没有这一条
        assert_eq!(ask.item, "");
        assert_eq!(ask.detail, "再往下一层");
        assert_eq!((ask.about.as_str(), ask.cwd.as_str()), ("command", "/w"));
        assert_eq!(ask.body, ["ping -n 3 x", "echo 好"]);
        assert_eq!(ask.choices[1].scope, "ping *");
        let reply = ActAnswer {
            at: at(),
            mark: ask.mark,
            choice: "allow".into(),
            answers: Vec::new(),
        };
        agent.act_answer(reply).unwrap();
        (agent.act_interrupt(ActInterrupt {
            at: at(),
            ..ActInterrupt::default()
        }))
        .unwrap();
        let want = [
            "POST /api/session/ses_3/permission/per_7/reply",
            "POST /api/session/ses_3/interrupt",
        ];
        assert_eq!(whats(&fake.told()), want);

        // 指明了哪个子会话的，发给它、停它
        let say = |sub: &str| ActSend {
            at: at(),
            text: "先别动".into(),
            images: Vec::new(),
            sub: sub.into(),
        };
        agent.act_send(say("ses_2")).unwrap();
        (agent.act_interrupt(ActInterrupt {
            at: at(),
            sub: "ses_2".into(),
        }))
        .unwrap();
        let want = [
            "POST /api/session/ses_2/prompt",
            "POST /api/session/ses_2/interrupt",
        ];
        assert_eq!(whats(&fake.told()), want);
        assert!(agent.act_send(say("ses_2/../ses_1")).is_err());
        assert!(agent.act_send(say("别的")).is_err());

        // 自己也在干活：停自己的，自己问的在前
        let all = json!({"ses_1": {"type": "running"}, "ses_3": {"type": "running"}});
        fake.data("/api/session/active", all);
        let own = json!({"id": "per_1", "sessionID": "ses_1", "action": "shell", "source": {"id": "call_1"}});
        fake.data("/api/session/ses_1/permission", json!([own]));
        let ask = asked(&agent);
        assert_eq!((ask.mark.as_str(), ask.item.as_str()), ("per_1", "call_1"));
        (agent.act_interrupt(ActInterrupt {
            at: at(),
            ..ActInterrupt::default()
        }))
        .unwrap();
        assert_eq!(whats(&fake.told()), ["POST /api/session/ses_1/interrupt"]);
    }

    #[test]
    fn 只选思考深度的_照现在用的模型换() {
        let fake = service();
        let agent = agent(&fake);
        let model = |id: &str| json!({"providerID": "p", "id": id});
        let set = |value: &str| {
            agent.option_set(OptionSet {
                at: at(),
                id: "effort".into(),
                value: value.into(),
            })
        };
        // 会话上没写、没回答过、没有默认的：不发空的
        fake.data("/api/model/default", Value::Null);
        assert!(set("high").is_err());
        assert!(fake.told().is_empty());
        fake.data("/api/model/default", model("usual"));
        fake.data("/api/session/ses_1/message", json!([]));
        set("high").unwrap();
        let answered = json!([{"id": "m1", "type": "assistant", "model": model("last")}]);
        fake.data("/api/session/ses_1/message", answered);
        set("high").unwrap();
        let info =
            json!({"time": {}, "model": {"providerID": "p", "id": "picked", "variant": "low"}});
        fake.data("/api/session/ses_1", info);
        set("").unwrap();
        let told: Vec<Value> = (fake.told().into_iter())
            .map(|(_, mut body)| body["model"].take())
            .collect();
        let want = [
            json!({"providerID": "p", "id": "usual", "variant": "high"}),
            json!({"providerID": "p", "id": "last", "variant": "high"}),
            json!({"providerID": "p", "id": "picked"}),
        ];
        assert_eq!(told, want);

        // 新开的只选了思考深度：照那个目录的默认模型
        let mut ask = LaunchAsk::default();
        ask.ctx.cwd = "C:\\a b".into();
        ask.options.insert("effort".into(), json!("high"));
        agent.launch(ask).unwrap();
        let (what, body) = fake.told().remove(0);
        assert_eq!(what, "POST /api/session");
        assert_eq!(body["model"]["id"], "usual");
        let asked = fake.asked("/api/model/default");
        let want = "/api/model/default?location[directory]=C%3A%5Ca%20b";
        assert_eq!(asked.last().unwrap(), want);
    }

    /// 自己另起服务的、连别处的，共用的服务里没有它的对话。
    #[test]
    fn 不用共用服务的不认对话() {
        let agent = OpenCode::default();
        for argv in [
            vec!["opencode", "--standalone", "-s", "ses_1"],
            vec!["opencode", "--server=http://x", "-s", "ses_1"],
        ] {
            open(&agent, at(), &Ctx::default(), &argv);
            let located = agent.locate(LocateAsk {
                at: at(),
                ..LocateAsk::default()
            });
            assert_eq!(located.unwrap().conversation, None, "{argv:?}");
        }
    }
}
