//! OpenCode 的 agent 实现。
//!
//! 终端里的界面只是 OpenCode 后台服务（`opencode serve --service`）的一个客户端，所以这一家不认画面：
//! 读对话、状态、提问都问服务，发话、打断、回答、换模型也交给服务，界面跟着显示。
//!
//! - [`service`]：找服务、连服务
//! - [`http`]：连本机服务用的 HTTP
//! - [`records`]：读对话（服务给的消息 → 条目）
//!
//! 启动：先经服务建好会话，再起 `opencode --session <号>`（会话不存在时界面停在首页、等说第一句话才
//! 建，那时经服务发的话它不跟）。会话号写在命令里，认会话就看命令。

pub mod http;
pub mod records;
pub mod service;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fr_plugin::manifest::Group;
use fr_plugin::proto::*;
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::{Agent, Reply};
use serde_json::{Value, json};

use http::Http;
use service::CALL_WAIT;

/// 清单（`plugin.toml`）。
pub const MANIFEST: &str = include_str!("../plugin.toml");

/// 程序表里的编号。
pub const PROGRAM: &str = "opencode";

/// 状态、提问问到的留这么久（界面一直在重画，kuaid 每变一次问一次）
const VIEW_KEEP: Duration = Duration::from_millis(400);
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

/// `提供方/模型` → 服务认的写法（思考深度是 `variant`）。
fn model_ref(model: &str, effort: &str) -> Option<Value> {
    let (provider, id) = model.split_once('/')?;
    let mut value = json!({ "providerID": provider, "id": id });
    if !effort.is_empty() {
        value["variant"] = json!(effort);
    }
    Some(value)
}

fn failed(err: (u16, String)) -> RpcError {
    RpcError::other(match err {
        (0, text) => format!("连不上 OpenCode 的后台服务：{text}"),
        (_, text) => text,
    })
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
            _ => Err(RpcError::stale("没有这个会话")),
        }
    }

    /// 这个终端里的会话号。
    fn conversation(&self, at: &At) -> Reply<String> {
        (self.open(at)?.conversation).ok_or_else(|| RpcError::other("还没认出是哪个会话"))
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
        let found =
            service::connect(&ctx.home, &ctx.env, &ctx.bin, start).map_err(RpcError::other)?;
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
            ));
        }
        let option = |name: &str| {
            (ask.options.get(name))
                .and_then(Value::as_str)
                .unwrap_or_default()
        };
        let (model, effort, mode) = (option("model"), option("effort"), option("mode"));
        let mut refused = Vec::new();
        if !option("tier").is_empty() {
            refused.push(Refused {
                option: "tier".into(),
                why: "OpenCode 不分速度档".into(),
            });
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
                    return Err(RpcError::bad_params("会话号不对"));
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
            stays: true,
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
                tokens: None,
                why: "work".into(),
                retry: Value::Null,
            });
        }
        let model = &info["model"];
        view.status = Status {
            state: Presence::Present,
            model: match (model["providerID"].as_str(), model["id"].as_str()) {
                (Some(provider), Some(id)) => Some(format!("{provider}/{id}")),
                _ => None,
            },
            effort: model["variant"].as_str().map(str::to_string),
            mode: Some(records::mode_of(info["agent"].as_str().unwrap_or("build")).to_string()),
        };
        view.ask = match asks["data"].as_array().and_then(|list| list.first()) {
            Some(request) => ask_of(request),
            None => AskView {
                state: Presence::None,
                ..AskView::default()
            },
        };
        if view.ask.state == Presence::Present {
            view.screen = ScreenKind::Ask;
        }
        Ok(view)
    }

    /// kuaid 交来的动作（清单里这几样是插件自己做）。
    fn act(&self, method: &str, params: &Value) -> Reply<Value> {
        let at: At = serde_json::from_value(params["at"].clone()).map_err(RpcError::bad_params)?;
        let open = self.open(&at)?;
        let id = self.conversation(&at)?;
        let ctx = &open.open.ctx;
        let text = |name: &str| params[name].as_str().unwrap_or_default();
        let post = |path: &str, body: Value| {
            self.call(
                ctx,
                "POST",
                &format!("/api/session/{id}{path}"),
                Some(&body),
            )
        };
        match method {
            // 干活时说的插进这一轮（OpenCode 的默认做法）
            "act.send" => post("/prompt", json!({ "text": text("text") }))?,
            "act.interrupt" => post("/interrupt", json!({}))?,
            "act.answer" => {
                let request = text("mark");
                let decision = match text("choice") {
                    "allow" => "once",
                    "always" => "always",
                    "deny" => "reject",
                    _ => return Err(RpcError::bad_params("没有这一项")),
                };
                post(
                    &format!("/permission/{request}/reply"),
                    json!({ "decision": decision }),
                )?
            }
            "option.set" => {
                let info = self.call(ctx, "GET", &format!("/api/session/{id}"), None)?;
                let now = &info["data"]["model"];
                let value = text("value");
                match text("id") {
                    "model" => {
                        let model = model_ref(value, "")
                            .ok_or_else(|| RpcError::bad_params("模型要写成 提供方/模型"))?;
                        post("/model", json!({ "model": model }))?
                    }
                    // 思考深度是模型的一档：模型不变，换这一档
                    "effort" => {
                        let mut model = json!({ "providerID": now["providerID"], "id": now["id"] });
                        if !value.is_empty() {
                            model["variant"] = json!(value);
                        }
                        post("/model", json!({ "model": model }))?
                    }
                    "mode" => post("/agent", json!({ "agent": records::agent_of(value) }))?,
                    _ => return Err(RpcError::unsupported()),
                }
            }
            _ => {
                return Err(RpcError::new(
                    RpcError::METHOD_NOT_FOUND,
                    format!("没有这个方法：{method}"),
                ));
            }
        };
        // 动过了：下次问状态不用记着的
        (self.views.lock().unwrap_or_else(|e| e.into_inner())).remove(&at.session);
        Ok(json!({}))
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
        call: request["source"]["id"].as_str().map(str::to_string),
        choices: vec![
            choice("allow", String::new()),
            choice("always", list("save").join(", ")),
            choice("deny", String::new()),
        ],
        note: "no".into(),
        ..AskView::default()
    }
}

impl Agent for OpenCode {
    fn session_open(&self, open: SessionOpen) -> Reply<()> {
        // 两个组记同一份：状态、动作也要知道是哪个会话
        let kept = Open {
            conversation: session_arg(&open.argv).or_else(|| open.conversation.clone()),
            open,
        };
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
        }
    }

    /// 运行配置：状态目录里服务的那个文件在哪（哪一个后台服务）。
    fn config_resolve(&self, ctx: Ctx) -> Reply<ConfigResolved> {
        let home = match ctx.home.is_empty() {
            true => fr_core::dir::home(),
            false => ctx.home.clone(),
        };
        let file = service::state_file(&home, &ctx.env);
        let dir = (file.parent().unwrap_or(&file).to_string_lossy()).into_owned();
        Ok(ConfigResolved {
            config: dir.clone(),
            origin: Origin {
                config_dir: dir,
                cwd: ctx.cwd.clone(),
                ..Origin::default()
            },
            ..ConfigResolved::default()
        })
    }

    fn launch(&self, ask: LaunchAsk) -> Reply<Plan> {
        self.plan(&ask, None)
    }

    fn resume(&self, ask: LaunchAsk) -> Reply<Plan> {
        let Some(reference) = ask.reference.clone() else {
            return Err(RpcError::bad_params("没给要恢复的对话"));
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
        if ask.quick {
            return Ok(Located {
                quick: Some(Quick::Same),
                ..Located::default()
            });
        }
        let version =
            (self.http_kept(&open.open.ctx).ok()).and_then(|http| service::version(&http));
        Ok(Located {
            state: LocateState::Bound,
            conversation: Some(id),
            by: "launch".into(),
            sure: true,
            version: version.filter(|version| !version.is_empty()),
            ..Located::default()
        })
    }

    fn records_read(&self, ask: RecordsAsk) -> Reply<Records> {
        let (ctx, id) = match (&ask.at, &ask.reference) {
            (Some(at), _) => {
                let open = self.open(at)?;
                match open.conversation {
                    Some(id) => (open.open.ctx, id),
                    None => return Ok(Records::default()),
                }
            }
            (None, Some(reference)) => {
                let ctx = Ctx {
                    home: fr_core::dir::home(),
                    cwd: reference.origin.cwd.clone(),
                    ..Ctx::default()
                };
                (ctx, reference.conversation.clone())
            }
            (None, None) => return Err(RpcError::bad_params("没说读哪个对话")),
        };
        // 没在跑的对话也要服务在：没起就起
        let http = match ask.at.is_some() {
            true => self.http_kept(&ctx)?,
            false => self.http(&ctx, true)?,
        };
        let window = |model: &str| self.window(&http, model);
        Ok(records::read(&http, &self.books, &id, &ask, window))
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
            indexing: false,
        })
    }

    fn caps(&self, ask: CapsQuery) -> Reply<fr_core::agent::Caps> {
        use fr_core::agent::{Caps, Command, Mode, Model};
        let http = self.http(&ask.ctx, true)?;
        let list = |path: &str| -> Reply<Vec<Value>> {
            let found = http.call("GET", path, None, CALL_WAIT).map_err(failed)?;
            Ok(found["data"].as_array().cloned().unwrap_or_default())
        };
        // 服务刚起来时模型还没加载完（2.4 起听上端口以后才去加载）：空的等一等再问
        let since = Instant::now();
        let found = loop {
            let found = list("/api/model")?;
            if !found.is_empty() || since.elapsed() >= MODELS_WAIT {
                break found;
            }
            std::thread::sleep(Duration::from_millis(300));
        };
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
            tier: String::new(),
        })
    }

    fn handoff_path(&self, ask: HandoffAsk) -> Reply<HandoffPath> {
        let id = &ask.reference.conversation;
        let safe =
            id.starts_with("ses") && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if !safe {
            return Err(RpcError::bad_params("会话号不对"));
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

    fn other(&self, method: &str, params: Value) -> Reply<Value> {
        self.act(method, &params)
    }
}

/// 在标准输入输出上服务（`kuaid agent-impl opencode-official`）。
pub fn serve() {
    fr_plugin::serve::serve(OpenCode::new());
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
        assert_eq!(ask.call.as_deref(), Some("call_9"));
    }
}
