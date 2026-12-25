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
//!
//! 启动：先经服务建好会话，再起 `opencode --session <号>`（会话不存在时界面停在首页、等说第一句话才
//! 建，那时经服务发的话它不跟）。会话号写在命令里，认会话就看命令。

pub mod forms;
pub mod http;
pub mod records;
pub mod search;
pub mod service;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fr_plugin::manifest::Group;
use fr_plugin::proto::*;
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::{Agent, Builtin, Reply, cancelled};
use serde_json::{Value, json};

use http::Http;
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
/// 问一句最多等这么久：比 kuaid 的时限（5 分钟）早一点，好说得出原因
const ONESHOT_WAIT: Duration = Duration::from_secs(290);
/// 服务刚起来、模型列表还是空的：最多等这么久
const MODELS_WAIT: Duration = Duration::from_secs(15);
/// 屏幕不变时 kuaid 隔这么久再来问一次（状态在服务那边，不看屏幕）
const VIEW_TTL_MS: u64 = 1000;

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

pub struct OpenCode {
    sessions: Mutex<HashMap<String, Open>>,
    /// 连着的服务（连不上了重新找）
    http: Mutex<Option<Http>>,
    books: records::Books,
    /// 各会话上次问到的状态
    views: Mutex<HashMap<String, (Instant, View)>>,
    forms: forms::Forms,
    /// 生成会话号用：同一毫秒里的第几个
    made: Mutex<u64>,
    /// 各模型的上下文上限（问到过的）
    windows: Mutex<Option<HashMap<String, u64>>>,
}

impl Default for OpenCode {
    fn default() -> Self {
        OpenCode {
            sessions: Mutex::default(),
            http: Mutex::default(),
            books: records::Books::new(now_ms()),
            views: Mutex::default(),
            forms: forms::Forms::default(),
            made: Mutex::default(),
            windows: Mutex::default(),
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

/// 在运行环境里起的计划：里面连不上主机的后台服务，它自己起一个的话又会改掉主机上服务的那个文件，所以不用服务
/// （`--standalone`）。读对话、发话都要问服务，这样起的只能在终端里用。
fn standalone(ask: &LaunchAsk, resume: Option<&Ref>) -> Reply<Plan> {
    let mut argv = match ask.ctx.argv.is_empty() {
        true => vec!["opencode".to_string()],
        false => ask.ctx.argv.clone(),
    };
    if !(argv.iter()).any(|arg| arg == "--standalone" || arg == "--server") {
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

/// `提供方/模型` → 服务认的写法（思考深度是 `variant`）。
fn model_ref(model: &str, effort: &str) -> Option<Value> {
    let (provider, id) = model.split_once('/')?;
    let mut value = json!({ "providerID": provider, "id": id });
    if !effort.is_empty() {
        value["variant"] = json!(effort);
    }
    Some(value)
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
        let mut found = (http.call("GET", "/api/model", None, CALL_WAIT)).map_err(failed)?;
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

fn failed(err: (u16, String)) -> RpcError {
    match err {
        (0, text) => RpcError::other(format!("连不上 OpenCode 的后台服务：{text}"))
            .en(format!("Cannot connect to the OpenCode service: {text}")),
        (_, text) => RpcError::other(text),
    }
}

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

    /// 连着的服务；`start`：没在运行就起。
    fn http(&self, ctx: &Ctx, start: bool) -> Reply<Http> {
        let mut kept = self.http.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(http) = kept
            .as_ref()
            .filter(|http| service::version(http).is_some())
        {
            return Ok(http.clone());
        }
        let found = service::connect(&ctx.home, &ctx.env, start)?;
        *kept = Some(found.clone());
        Ok(found)
    }

    /// 已经连着的就用它（不每次探活）；没有再找。
    fn http_kept(&self, ctx: &Ctx) -> Reply<Http> {
        let kept = (self.http.lock().unwrap_or_else(|e| e.into_inner())).clone();
        match kept {
            Some(http) => Ok(http),
            None => self.http(ctx, false),
        }
    }

    /// 读哪个对话、问哪个服务：运行中的会话的（还没认出是哪个对话的是 None），或者说好的那个。
    fn kept(&self, at: Option<&At>, reference: Option<&Ref>) -> Reply<Option<(Http, String)>> {
        match (at, reference) {
            (Some(at), _) => {
                let open = self.open(at)?;
                let Some(id) = open.conversation else {
                    return Ok(None);
                };
                Ok(Some((self.http_kept(&open.open.ctx)?, id)))
            }
            // 没在跑的对话也要服务在：没起就起
            (None, Some(reference)) => {
                let ctx = Ctx {
                    home: fr_core::dir::home(),
                    cwd: reference.origin.cwd.clone(),
                    ..Ctx::default()
                };
                Ok(Some((
                    self.http(&ctx, true)?,
                    reference.conversation.clone(),
                )))
            }
            (None, None) => {
                Err(RpcError::bad_params("没说读哪个对话").en("No conversation to read was given"))
            }
        }
    }

    /// 问服务；连不上的重新找一次服务再问（服务重启过，端口、密码都换了）。
    fn call(&self, ctx: &Ctx, method: &str, path: &str, body: Option<&Value>) -> Reply<Value> {
        let http = self.http_kept(ctx)?;
        match http.call(method, path, body, CALL_WAIT) {
            Err((0 | 401, _)) => {
                let http = self.http(ctx, false)?;
                http.call(method, path, body, CALL_WAIT).map_err(failed)
            }
            other => other.map_err(failed),
        }
    }

    /// 这个模型（`提供方/模型`）的上下文上限；不知道是 0。头一次问服务要一遍模型列表，记着。
    fn window(&self, http: &Http, model: &str) -> u64 {
        let mut kept = self.windows.lock().unwrap_or_else(|e| e.into_inner());
        if kept.as_ref().is_none_or(|known| !known.contains_key(model)) {
            let Ok(found) = http.call("GET", "/api/model", None, CALL_WAIT) else {
                return 0;
            };
            let mut known: HashMap<String, u64> = (found["data"].as_array().into_iter().flatten())
                .filter_map(|one| {
                    let id = format!("{}/{}", one["providerID"].as_str()?, one["id"].as_str()?);
                    Some((id, one["limit"]["context"].as_u64()?))
                })
                .collect();
            // 列表里没有的记成不知道，不每次都问
            known.entry(model.to_string()).or_insert(0);
            *kept = Some(known);
        }
        (kept.as_ref())
            .and_then(|known| known.get(model).copied())
            .unwrap_or(0)
    }

    /// 新的会话号，照 OpenCode 自己的写法（`ses_` + 12 位十六进制 + 14 位字母数字；前 12 位是毫秒数左移
    /// 12 位加序号、按位取反，新的排在前面）。
    fn new_id(&self) -> String {
        let serial = {
            let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
            *made += 1;
            *made
        };
        let now = now_ms();
        let head = !((now << 12) + (serial & 0xfff)) & 0xffff_ffff_ffff;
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
        format!("ses_{head:012x}{tail}")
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
        if argv
            .iter()
            .any(|arg| arg == "--standalone" || arg == "--server")
        {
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
        let http = self.http(&ask.ctx, true)?;
        let call = |method: &str, path: &str, body: &Value| {
            http.call(method, path, Some(body), CALL_WAIT)
                .map_err(failed)
        };
        let id = match resume {
            Some(reference) => {
                let id = reference.conversation.clone();
                if !id.starts_with("ses") {
                    return Err(RpcError::bad_params("会话号不对").en("Invalid conversation ID"));
                }
                if let Some(model) = model_ref(model, effort) {
                    call(
                        "POST",
                        &format!("/api/session/{id}/model"),
                        &json!({ "model": model }),
                    )?;
                }
                if !mode.is_empty() {
                    let agent = records::agent_of(mode);
                    call(
                        "POST",
                        &format!("/api/session/{id}/agent"),
                        &json!({ "agent": agent }),
                    )?;
                }
                id
            }
            None => {
                let id = self.new_id();
                let mut body = json!({ "id": id, "location": { "directory": ask.ctx.cwd } });
                if let Some(model) = model_ref(model, effort) {
                    body["model"] = model;
                }
                if !mode.is_empty() {
                    body["agent"] = json!(records::agent_of(mode));
                }
                call("POST", "/api/session", &body)?;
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
        let info = self.call(ctx, "GET", &format!("/api/session/{id}"), None)?;
        let info = &info["data"];
        let asks = self.call(ctx, "GET", &format!("/api/session/{id}/permission"), None)?;
        let busy = info["time"]["busy"].as_u64() > info["time"]["idle"].as_u64();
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
            view.progress = Some(Progress {
                secs: (info["time"]["busy"].as_u64())
                    .map(|since| now_ms().saturating_sub(since) / 1000),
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
        };
        let session = &open.open.at.session;
        let asked = asks["data"].as_array().and_then(|list| list.first());
        let form = match asked {
            Some(_) => None,
            None => self.form(ctx, id)?,
        };
        view.ask = match (asked, form) {
            (Some(request), _) => ask_of(request),
            (None, Some(form)) => self.forms.ask(session, &form),
            (None, None) => {
                self.forms.forget(session);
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

    /// 会话 `id` 等着填的头一张表单。旧版没有这个地址。
    fn form(&self, ctx: &Ctx, id: &str) -> Reply<Option<Value>> {
        let path = format!("/api/session/{id}/form");
        let found = (self.http_kept(ctx)?).call("GET", &path, None, CALL_WAIT);
        if matches!(found, Err((404, _))) {
            return Ok(None);
        }
        let mut found = found.map_err(failed)?;
        let list = found["data"].as_array_mut();
        Ok(list.and_then(|list| (!list.is_empty()).then(|| list.swap_remove(0))))
    }

    /// 做一个动作：请求服务里这个会话的 `path`。
    fn post(&self, at: &At, path: &str, body: Value) -> Reply<()> {
        self.act(at, "POST", path, Some(&body))
    }

    fn act(&self, at: &At, method: &str, path: &str, body: Option<&Value>) -> Reply<()> {
        let open = self.open(at)?;
        let id = self.conversation(at)?;
        let path = format!("/api/session/{id}{path}");
        self.call(&open.open.ctx, method, &path, body)?;
        self.acted(at);
        Ok(())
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
        if picked.is_empty() {
            return self.act(&act.at, "DELETE", &format!("/form/{id}"), None);
        }
        match (self.forms).answer(&act.at.session, (id, at), &picked)? {
            Some(answer) => {
                let path = format!("/form/{id}/reply");
                self.post(&act.at, &path, json!({ "answer": answer }))
            }
            // 还有下一题
            None => {
                self.acted(&act.at);
                Ok(())
            }
        }
    }
}

/// 一个等着批准的请求 → 提问。`mark` 就是请求的编号（回答时照它回）。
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
    fn session_open(&self, open: SessionOpen) -> Reply<()> {
        // 两个组记同一份：状态、动作也要知道是哪个会话。在运行环境里的不经主机的服务，认了也管不着
        let conversation = match &open.runner {
            Some(_) => None,
            None => session_arg(&open.argv).or_else(|| open.conversation.clone()),
        };
        let kept = Open { conversation, open };
        let mut sessions = self.sessions();
        let newer = (sessions.get(&kept.open.at.session))
            .is_none_or(|old| old.open.at.run <= kept.open.at.run);
        if newer {
            sessions.insert(kept.open.at.session.clone(), kept);
        }
        Ok(())
    }

    fn session_close(&self, close: SessionClose) {
        if close.group != Group::Session {
            return;
        }
        let mut sessions = self.sessions();
        if (sessions.get(&close.at.session)).is_some_and(|open| open.open.at.run == close.at.run) {
            if let Some(gone) = sessions.remove(&close.at.session)
                && let Some(id) = gone.conversation
            {
                self.books.forget(&id);
            }
            (self.views.lock().unwrap_or_else(|e| e.into_inner())).remove(&close.at.session);
            self.forms.forget(&close.at.session);
        }
    }

    /// 运行配置：状态目录里服务的那个文件在哪（哪一个后台服务）。
    fn config_resolve(&self, ConfigAsk { ctx }: ConfigAsk) -> Reply<ConfigResolved> {
        let home = match ctx.home.is_empty() {
            true => fr_core::dir::home(),
            false => ctx.home.clone(),
        };
        let file = service::state_file(&home, &ctx.env);
        let dir = (file.parent().unwrap_or(&file).to_string_lossy()).into_owned();
        Ok(ConfigResolved {
            origin: Origin {
                config_dir: dir,
                cwd: ctx.cwd.clone(),
            },
            ..ConfigResolved::default()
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
        let version =
            (self.http_kept(&open.open.ctx).ok()).and_then(|http| service::version(&http));
        Ok(Located {
            state: LocateState::Bound,
            conversation: Some(id),
            sure: true,
            version: version.filter(|version| !version.is_empty()),
            ..Located::default()
        })
    }

    fn records_read(&self, ask: RecordsAsk) -> Reply<Records> {
        let Some((http, id)) = self.kept(ask.at.as_ref(), ask.reference.as_ref())? else {
            return Ok(Records::default());
        };
        let window = |model: &str| self.window(&http, model);
        Ok(records::read(&http, &self.books, &id, &ask, window))
    }

    fn records_image(&self, ask: ImageAsk) -> Reply<ImageData> {
        self.kept(ask.at.as_ref(), ask.reference.as_ref())?
            .and_then(|(http, id)| records::image(&http, &id, &ask.id))
            .ok_or_else(|| RpcError::other("未找到图片").en("Image not found"))
    }

    fn sessions_list(&self, ask: SessionsAsk) -> Reply<Sessions> {
        let http = self.http(&ask.ctx, true)?;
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
            .filter(|one| plain(one["location"]["directory"].as_str().unwrap_or_default()) == here)
            .filter_map(|one| {
                Some(SessionEntry {
                    reference: Ref {
                        program: PROGRAM.into(),
                        conversation: one["id"].as_str()?.to_string(),
                        origin: Origin {
                            cwd: ask.ctx.cwd.clone(),
                            ..Origin::default()
                        },
                        ..Ref::default()
                    },
                    title: one["title"].as_str().unwrap_or_default().to_string(),
                    updated: one["time"]["updated"].as_u64().unwrap_or(0),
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
            body["model"] = model_ref(&ask.model, "").ok_or_else(|| {
                RpcError::bad_params(format!("模型要写成「提供方/模型」：{}", ask.model))
                    .en(format!("Write the model as provider/model: {}", ask.model))
            })?;
        }
        // 服务刚起来时模型、登录还没加载完：先说没有模型，接着拿错的登录去问。出错的隔一会儿再问。不去等
        // `/api/model` 有东西：它另外加载主目录的配置，MCP 服务又多起一份
        let mut cold = self.http(&ask.ctx, false).is_err();
        let http = self.http(&ask.ctx, true)?;
        let path = "/api/experimental/generate/text";
        let since = Instant::now();
        let found = loop {
            let found = http.call("POST", path, Some(&body), ONESHOT_WAIT);
            cold |= matches!(&found, Err((_, text)) if text.starts_with(NO_MODEL));
            // 到了上限、没有这个地址（不带说明）的，再问也一样
            let over = match &found {
                Ok(_) | Err((429, _)) => true,
                Err((_, text)) => text == "null",
            };
            if over || !cold || since.elapsed() >= MODELS_WAIT || cancelled() {
                break found;
            }
            std::thread::sleep(Duration::from_secs(2));
        };
        let found = found.map_err(|(status, text)| match status {
            404 if text == "null" => RpcError::other("此版本的 OpenCode 不支持一次性问答，请更新")
                .en("This version of OpenCode cannot answer a single question. Please update it"),
            401 | 403 => RpcError::new(RpcError::LOGIN, text),
            429 => RpcError::new(RpcError::LIMIT, text),
            _ if text.starts_with(NO_MODEL) => RpcError::new(RpcError::LOGIN, text),
            _ => failed((status, text)),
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
        let http = self.http(&ask.ctx, true)?;
        let list = |path: &str| -> Reply<Vec<Value>> {
            let found = http.call("GET", path, None, CALL_WAIT).map_err(failed)?;
            Ok(found["data"].as_array().cloned().unwrap_or_default())
        };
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
            for entry in list(path).unwrap_or_default() {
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
        let ctx = Ctx {
            home: fr_core::dir::home(),
            cwd: ask.reference.origin.cwd.clone(),
            ..Ctx::default()
        };
        let http = self.http(&ctx, true)?;
        let path = (std::env::temp_dir().join("kuai-handoff")).join(format!("opencode-{id}.json"));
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
        // 干活时说的插进这一轮（OpenCode 的默认做法）
        let files: Vec<Value> = (act.images.iter())
            .map(|path| {
                let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
                json!({ "uri": fr_core::term_link::file_url(path), "name": name })
            })
            .collect();
        self.post(
            &act.at,
            "/prompt",
            json!({ "text": act.text, "files": files }),
        )
    }

    fn act_interrupt(&self, act: ActInterrupt) -> Reply<()> {
        self.post(&act.at, "/interrupt", json!({}))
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
        let path = format!("/permission/{}/reply", act.mark);
        self.post(&act.at, &path, json!({ "decision": decision }))
    }

    fn option_set(&self, set: OptionSet) -> Reply<()> {
        match set.id.as_str() {
            "model" => {
                let model = model_ref(&set.value, "").ok_or_else(|| {
                    RpcError::bad_params("模型要写成 提供方/模型")
                        .en("The model must be written as provider/model")
                })?;
                self.post(&set.at, "/model", json!({ "model": model }))
            }
            // 思考深度是模型的一档：模型不变，换这一档
            "effort" => {
                let open = self.open(&set.at)?;
                let id = self.conversation(&set.at)?;
                let info = self.call(&open.open.ctx, "GET", &format!("/api/session/{id}"), None)?;
                let now = &info["data"]["model"];
                let mut model = json!({ "providerID": now["providerID"], "id": now["id"] });
                if !set.value.is_empty() {
                    model["variant"] = json!(set.value);
                }
                self.post(&set.at, "/model", json!({ "model": model }))
            }
            "mode" => {
                let agent = records::agent_of(&set.value);
                self.post(&set.at, "/agent", json!({ "agent": agent }))
            }
            _ => Err(RpcError::unsupported()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(
            model_ref("openai/gpt-6.2-sol", "low"),
            Some(json!({"providerID": "openai", "id": "gpt-6.2-sol", "variant": "low"}))
        );
        assert_eq!(model_ref("gpt-6.2-sol", ""), None);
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

    type Asked = Arc<Mutex<Vec<(String, Value)>>>;

    /// 假的服务：会话 `ses_1` 在干活，等着填 `form`（空的是旧版，没有这个地址）。收到的回答、取消记下来，
    /// 收到以后就没有表单了。
    fn service(form: Option<Value>) -> (Http, Asked) {
        use std::io::{BufRead as _, Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let http = Http::new(listener.local_addr().unwrap().port(), "u", "p");
        let told = Asked::default();
        let kept = told.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                let (mut first, mut line, mut len) = (String::new(), String::new(), 0);
                reader.read_line(&mut first).unwrap();
                while reader.read_line(&mut line).unwrap() > 2 {
                    if let Some(rest) = line.to_lowercase().strip_prefix("content-length:") {
                        len = rest.trim().parse().unwrap();
                    }
                    line.clear();
                }
                let mut body = vec![0; len];
                reader.read_exact(&mut body).unwrap();
                let what = first.trim_end_matches(" HTTP/1.1\r\n").to_string();
                let mut told = kept.lock().unwrap();
                let (status, body) = match what.as_str() {
                    "GET /api/session/ses_1" => (200, json!({"data": {"time": {"busy": 2}}})),
                    "GET /api/session/ses_1/permission" => (200, json!({"data": []})),
                    "GET /api/session/ses_1/form" => match &form {
                        None => (404, Value::Null),
                        Some(_) if !told.is_empty() => (200, json!({"data": []})),
                        Some(form) => (200, json!({"data": [form]})),
                    },
                    _ => {
                        told.push((what, serde_json::from_slice(&body).unwrap_or_default()));
                        (200, Value::Null)
                    }
                };
                let body = body.to_string();
                let head = "Connection: close\r\nContent-Length: ";
                write!(
                    stream,
                    "HTTP/1.1 {status} x\r\n{head}{}\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        (http, told)
    }

    fn at() -> At {
        At {
            session: "t1".into(),
            run: 1,
            ..At::default()
        }
    }

    fn agent(http: Http) -> OpenCode {
        let agent = OpenCode::default();
        *agent.http.lock().unwrap() = Some(http);
        let open =
            json!({ "at": at(), "group": Group::Session, "argv": ["opencode", "-s", "ses_1"] });
        agent
            .session_open(serde_json::from_value(open).unwrap())
            .unwrap();
        agent
    }

    #[test]
    fn 附的图照文件的网址交() {
        let (http, told) = service(None);
        let send = |text: &str, images: &[&str]| ActSend {
            at: at(),
            text: text.into(),
            images: images.iter().map(|path| path.to_string()).collect(),
        };
        let agent = agent(http);
        agent
            .act_send(send("看这张", &["C:\\a b\\图#1.png"]))
            .unwrap();
        agent.act_send(send("你好", &[])).unwrap();
        let want = [
            json!({"text": "看这张", "files": [
                {"uri": "file:///C:/a%20b/%E5%9B%BE%231.png", "name": "图#1.png"}]}),
            json!({"text": "你好", "files": []}),
        ];
        let told: Vec<Value> = told
            .lock()
            .unwrap()
            .iter()
            .map(|one| one.1.clone())
            .collect();
        assert_eq!(told, want);
    }

    fn asked(agent: &OpenCode) -> AskView {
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
        let (http, told) = service(Some(form.clone()));
        let one = agent(http);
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
        assert!(told.lock().unwrap().is_empty(), "还有一题");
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
        assert_eq!(*told.lock().unwrap(), [(reply, want)]);
        assert_eq!(asked(&one).state, Presence::None);

        // 一样都没选是不回答：整张取消
        let (http, told) = service(Some(form));
        let one = agent(http);
        answer(&one, &asked(&one), &[]).unwrap();
        assert_eq!(
            told.lock().unwrap()[0].0,
            "DELETE /api/session/ses_1/form/frm_1"
        );
        assert_eq!(asked(&one).state, Presence::None);
    }

    /// 认不得的字段请人到终端里填，只给一个取消；旧版没有表单，照没有提问。
    #[test]
    fn 要登录网页的表单到终端里填_旧版没有表单() {
        let form = json!({"id": "frm_2", "sessionID": "ses_1", "title": "MCP authorization",
            "fields": [{"key": "a", "type": "external", "url": "https://example.com/login"}]});
        let (http, _) = service(Some(form));
        let ask = asked(&agent(http));
        assert_eq!(
            (ask.kind.as_str(), ask.title.as_str()),
            ("dialog", "MCP authorization")
        );
        assert_eq!(ask.choices.len(), 1);
        assert_eq!(asked(&agent(service(None).0)).state, Presence::None);
    }
}
