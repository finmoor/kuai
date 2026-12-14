//! 驱动 OpenCode：`opencode serve`（v2 HTTP 接口加事件流），同一个预设命令一个服务、各会话共用。
//!
//! - 服务：挑一个空端口、设好密码（`OPENCODE_SERVER_PASSWORD`）启动，等它打出「Server listening」；
//!   一条 `/api/event` 事件流收全部会话的事件，按 `sessionID` 分给各会话。会话结束、休眠时服务留着；
//!   还有会话要用（休眠的、程序没在运行的也算，见 [`keep`]）就一直留着，没有了过 [`IDLE_STOP`] 才结束。
//! - 会话：`POST /api/session` 新建（或按会话号接着用），一句话一个 `prompt`，干活时说的 `delivery: steer`。
//! - 批准：`permission.asked` 事件，回 `permission/{编号}/reply`；提问是表单（`form.created`）。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak, mpsc};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use fr_core::agent::{
    Answer, Ask, AskKind, Body, Caps, Choice, ChoiceKind, Command, EditOp, Fail, FileEdit,
    ItemStatus, Mode, Model, Question, QuestionOption, Retry, Set, Status, Todo, TodoState,
    ToolClass, TurnEnd,
};
use fr_core::i18n::tr;
use serde_json::{Value, json};

use super::http::Http;
use super::{Delivery, Driver, Message, Sink, StartArgs, lock, now_ms};

/// 等服务起来最多多久
const START_WAIT: Duration = Duration::from_secs(60);
/// 服务起来后多久内问到的模型列表是空的就再问：2.4 起听上端口以后才去加载各家的模型
/// （2.4.3 实测约 1～3 秒），默认模型也跟着变
const MODELS_WAIT: Duration = Duration::from_secs(15);
/// 再问模型列表的间隔
const MODELS_POLL: Duration = Duration::from_millis(300);
/// 没有会话在用、也没有会话要用以后，服务留多久
const IDLE_STOP: Duration = Duration::from_secs(300);
/// 命令、工具的输出最多留这么多（尾部）
const OUTPUT_MAX: usize = 64 * 1024;
/// 事件流重连后过这么久再校准（等订阅生效）
const RESYNC_DELAY: Duration = Duration::from_millis(500);

/// 一个 `opencode serve`。
struct Server {
    http: Http,
    killer: fr_core::exec::Killer,
    /// OpenCode 的会话号 → 驱动
    drivers: Mutex<HashMap<String, Weak<OpenCode>>>,
    alive: AtomicBool,
    /// 还有会话要用（[`keep`]）
    wanted: AtomicBool,
    /// 从什么时候起没有会话在用、也没有会话要用
    idle_since: Mutex<Option<Instant>>,
    tail: Arc<Mutex<Vec<String>>>,
    /// 听上端口的时刻
    started: Instant,
}

static SERVERS: Mutex<Option<HashMap<String, Arc<Server>>>> = Mutex::new(None);

/// 服务按什么分：预设命令，和启动时的代理（代理的环境变量在启动服务时定：改了代理的另起一个，新会话
/// 用新的，旧的没人用了自己停，见 [`IDLE_STOP`]）。
fn server_key(command: &str, proxy: Option<&fr_core::proxy::Proxy>) -> String {
    match proxy {
        Some(proxy) => format!("{command}\n{}", proxy.url),
        None => command.to_string(),
    }
}

/// 这个预设命令的服务；没有就启动一个。
fn server(command: &str) -> Result<Arc<Server>> {
    let key = server_key(command, crate::proxy::current().as_ref());
    let mut servers = lock(&SERVERS);
    let servers = servers.get_or_insert_default();
    if let Some(server) = servers.get(&key)
        && server.alive.load(Ordering::SeqCst)
    {
        // 交出去以后马上要用：这时不算闲着（闲着的结束也拿着这把锁，见 [`Server::stop_if_idle`]）
        *lock(&server.idle_since) = None;
        return Ok(server.clone());
    }
    let server = Server::start(command)?;
    servers.insert(key, server.clone());
    Ok(server)
}

/// 随便一个没人用的口令。
fn password() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::new();
    for n in 0..4u64 {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u64(now_ms() ^ (std::process::id() as u64) << 20 ^ n);
        out.push_str(&format!("{:016x}", hasher.finish()));
    }
    out
}

impl Server {
    fn start(command: &str) -> Result<Arc<Server>> {
        let port = std::net::TcpListener::bind("127.0.0.1:0")?
            .local_addr()?
            .port();
        let password = password();
        let home = std::path::PathBuf::from(fr_core::dir::home());
        let args: Vec<String> = ["serve", "--hostname", "127.0.0.1", "--port"]
            .map(String::from)
            .into_iter()
            .chain([port.to_string()])
            .collect();
        let (tree, pipes) = crate::launch_env::spawn(
            command,
            &args,
            &home,
            &[],
            &[("OPENCODE_SERVER_PASSWORD", password.clone())],
        )?;
        let killer = tree.killer();
        let stdout = pipes.stdout.context(tr("无法获取标准输出"))?;
        let stderr = pipes.stderr.context(tr("无法获取标准错误"))?;
        let tail = Arc::new(Mutex::new(Vec::<String>::new()));
        let (tx, rx) = mpsc::channel();
        for pipe in [
            Box::new(stdout) as Box<dyn std::io::Read + Send>,
            Box::new(stderr),
        ] {
            let (tail, tx) = (tail.clone(), tx.clone());
            std::thread::spawn(move || keep_output(pipe, &tail, &tx, crate::launch_env::text_of));
        }
        if rx.recv_timeout(START_WAIT).is_err() {
            killer.kill();
            let tail = lock(&tail).join("\n");
            match tail.is_empty() {
                true => bail!(tr("OpenCode 服务启动失败")),
                false => bail!("{}\n{tail}", tr("OpenCode 服务启动失败")),
            }
        }
        let server = Arc::new(Server {
            http: Http::new(port, "opencode", &password),
            killer,
            drivers: Mutex::default(),
            alive: AtomicBool::new(true),
            wanted: AtomicBool::new(false),
            idle_since: Mutex::new(Some(Instant::now())),
            tail,
            started: Instant::now(),
        });
        // 进程结束：告诉各会话
        {
            let weak = Arc::downgrade(&server);
            std::thread::spawn(move || {
                let _ = tree.wait();
                if let Some(server) = weak.upgrade() {
                    server.died();
                }
            });
        }
        // 事件流：断了重连（服务还在的话），重连上以后照服务现在的样子校准各会话（[`Server::resync`]）
        {
            let weak = Arc::downgrade(&server);
            std::thread::spawn(move || {
                let mut again = false;
                loop {
                    let Some(server) = weak.upgrade() else {
                        return;
                    };
                    if !server.alive.load(Ordering::SeqCst) {
                        return;
                    }
                    let http = server.http.clone();
                    drop(server);
                    if std::mem::replace(&mut again, true) {
                        // 订阅上了再读：读完以后的变化由事件流送来，不会漏在两者之间
                        let weak = weak.clone();
                        std::thread::spawn(move || {
                            std::thread::sleep(RESYNC_DELAY);
                            if let Some(server) = weak.upgrade() {
                                server.resync();
                            }
                        });
                    }
                    let weak = weak.clone();
                    let _ = http.events("/api/event", |data| {
                        let Some(server) = weak.upgrade() else {
                            return false;
                        };
                        super::debug_log("opencode", data);
                        if let Ok(event) = serde_json::from_str::<Value>(data) {
                            server.route(&event);
                        }
                        server.alive.load(Ordering::SeqCst)
                    });
                    std::thread::sleep(Duration::from_millis(500));
                }
            });
        }
        // 闲着就结束
        {
            let weak = Arc::downgrade(&server);
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_secs(30));
                    let Some(server) = weak.upgrade() else {
                        return;
                    };
                    if !server.alive.load(Ordering::SeqCst) || server.stop_if_idle() {
                        return;
                    }
                }
            });
        }
        Ok(server)
    }

    fn route(&self, event: &Value) {
        let data = &event["data"];
        let session = data["sessionID"]
            .as_str()
            .or_else(|| data["form"]["sessionID"].as_str())
            .unwrap_or_default();
        let driver = lock(&self.drivers).get(session).and_then(Weak::upgrade);
        if let Some(driver) = driver {
            driver.on_event(event);
        }
    }

    /// 事件流断过、重连上了：断着时的事件收不到了，照服务现在的样子校准各会话（在不在跑、待答的
    /// 确认和表单）。读不到的那项不动。
    fn resync(&self) {
        let drivers: Vec<Arc<OpenCode>> = (lock(&self.drivers).values())
            .filter_map(Weak::upgrade)
            .collect();
        if drivers.is_empty() {
            return;
        }
        let active = self.http.call("GET", "/api/session/active", None).ok();
        for driver in drivers {
            let running =
                (active.as_ref()).map(|active| active["data"].get(&driver.session).is_some());
            let list = |rest: &str| {
                let value = self.http.call("GET", &driver.path(rest), None).ok()?;
                value["data"].as_array().cloned()
            };
            let (permissions, forms) = (list("/permission"), list("/form"));
            let mut handler = lock(&driver.handler);
            handler.resync(&driver.sink, running, permissions, forms);
        }
    }

    fn register(&self, session: &str, driver: &Arc<OpenCode>) {
        lock(&self.drivers).insert(session.to_string(), Arc::downgrade(driver));
        self.touch();
    }

    fn unregister(&self, session: &str) {
        {
            let mut drivers = lock(&self.drivers);
            drivers.remove(session);
            drivers.retain(|_, driver| driver.strong_count() > 0);
        }
        self.touch();
    }

    /// 有没有会话在用、要用变了：重算从什么时候起闲着。
    fn touch(&self) {
        let used = !lock(&self.drivers).is_empty() || self.wanted.load(Ordering::SeqCst);
        let mut since = lock(&self.idle_since);
        match (used, *since) {
            (true, _) => *since = None,
            (false, None) => *since = Some(Instant::now()),
            (false, Some(_)) => {}
        }
    }

    fn stop(&self) {
        self.alive.store(false, Ordering::SeqCst);
        self.killer.kill();
        let mut servers = lock(&SERVERS);
        if let Some(servers) = servers.as_mut() {
            servers.retain(|_, server| !std::ptr::eq(Arc::as_ptr(server), self));
        }
    }

    /// 闲了 [`IDLE_STOP`] 就结束，返回结束了没有。拿着 [`SERVERS`] 的锁看：[`server`] 刚把它交给要用的
    /// 会话的，不会在这时结束。
    fn stop_if_idle(&self) -> bool {
        let mut servers = lock(&SERVERS);
        if !lock(&self.idle_since).is_some_and(|since| since.elapsed() > IDLE_STOP) {
            return false;
        }
        self.alive.store(false, Ordering::SeqCst);
        if let Some(servers) = servers.as_mut() {
            servers.retain(|_, server| !std::ptr::eq(Arc::as_ptr(server), self));
        }
        drop(servers);
        self.killer.kill();
        true
    }

    /// 进程没了：没被我们结束的话告诉各会话。
    fn died(&self) {
        let expected = !self.alive.swap(false, Ordering::SeqCst);
        let drivers: Vec<Arc<OpenCode>> = lock(&self.drivers)
            .drain()
            .filter_map(|(_, driver)| driver.upgrade())
            .collect();
        let tail = lock(&self.tail).join("\n");
        for driver in drivers {
            if driver.killed.load(Ordering::SeqCst) {
                continue;
            }
            let error = match (expected, tail.is_empty()) {
                (true, _) => None,
                (false, true) => Some(tr("OpenCode 服务意外退出").to_string()),
                (false, false) => Some(tail.clone()),
            };
            driver.sink.exited(error);
        }
        let mut servers = lock(&SERVERS);
        if let Some(servers) = servers.as_mut() {
            servers.retain(|_, server| !std::ptr::eq(Arc::as_ptr(server), self));
        }
    }
}

/// 接着用原会话时要补交的设置（[`OpenCode::catch_up`]），和会话现在实际的模型、深度、权限模式。
/// `found` 是 `GET /api/session/{id}` 的 `data`；读不出的那项不补交。
fn catch_up_set(found: &Value, start: &StartArgs) -> (Set, (String, String, String)) {
    let model = &found["model"];
    let now_model = match (model["providerID"].as_str(), model["id"].as_str()) {
        (Some(provider), Some(id)) => format!("{provider}/{id}"),
        _ => String::new(),
    };
    let now_effort = model["variant"].as_str().unwrap_or_default().to_string();
    let now_mode = match found["agent"].as_str() {
        Some("plan") => "plan",
        Some(_) => "edits",
        None => "",
    };
    let mut set = Set::default();
    let mut actual = (
        start.model.clone(),
        start.effort.clone(),
        start.mode.clone(),
    );
    if !start.model.is_empty()
        && !now_model.is_empty()
        && (start.model != now_model || start.effort != now_effort)
    {
        set.model = Some(start.model.clone());
        set.effort = Some(start.effort.clone());
        (actual.0, actual.1) = (now_model, now_effort);
    }
    if !now_mode.is_empty() && agent_of(&start.mode) != agent_of(now_mode) {
        set.mode = Some(start.mode.clone());
        actual.2 = now_mode.to_string();
    }
    (set, actual)
}

/// `providerID/id` → `Model.Ref`（思考深度是 `variant`）。
fn model_ref(model: &str, effort: &str) -> Option<Value> {
    let (provider, id) = model.split_once('/')?;
    let mut value = json!({ "providerID": provider, "id": id });
    if !effort.is_empty() {
        value["variant"] = json!(effort);
    }
    Some(value)
}

fn modes() -> Vec<Mode> {
    ["edits", "plan"]
        .into_iter()
        .map(|id| Mode {
            id: id.to_string(),
            default: id == "edits",
        })
        .collect()
}

/// 我们的模式 → OpenCode 的主代理。
fn agent_of(mode: &str) -> &'static str {
    match mode {
        "plan" => "plan",
        _ => "build",
    }
}

/// 服务上的模型（`/api/model` 的 `data`）。问到空的、出错的，还没到 `until` 就隔一会儿再问（服务刚
/// 起来时还没加载，见 [`MODELS_WAIT`]）。到时候还是出错的报错：不当成没有模型（会被记住）。
fn model_list(http: &Http, until: Instant) -> Result<Vec<Value>> {
    loop {
        let list = match http.call("GET", "/api/model", None) {
            Ok(value) => (value["data"].as_array().cloned())
                .ok_or_else(|| anyhow::anyhow!("{}", tr("无法读取 OpenCode 的模型列表"))),
            Err(err) => Err(err.context(tr("无法读取 OpenCode 的模型列表"))),
        };
        let done = Instant::now() >= until;
        match list {
            Ok(list) if !list.is_empty() || done => return Ok(list),
            Err(err) if done => return Err(err),
            _ => std::thread::sleep(MODELS_POLL),
        }
    }
}

/// 服务上能用的模型、命令、技能。模型列表读不出来是错。
fn read_caps(server: &Server) -> Result<Caps> {
    let http = &server.http;
    let models: Vec<Model> = model_list(http, server.started + MODELS_WAIT)?
        .into_iter()
        .filter(|model| model["enabled"].as_bool() != Some(false))
        .filter(|model| model["status"] != "deprecated")
        .filter_map(|model| {
            let provider = model["providerID"].as_str()?;
            let id = model["id"].as_str()?;
            Some(Model {
                id: format!("{provider}/{id}"),
                name: model["name"].as_str().unwrap_or_default().to_string(),
                detail: provider.to_string(),
                efforts: model["variants"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v["id"].as_str().map(str::to_string))
                    .collect(),
                ..Default::default()
            })
        })
        .collect();
    let default = http
        .call("GET", "/api/model/default", None)
        .ok()
        .and_then(|value| {
            let model = &value["data"];
            Some(format!(
                "{}/{}",
                model["providerID"].as_str()?,
                model["id"].as_str()?
            ))
        });
    let mut models = models;
    for model in &mut models {
        model.default = Some(&model.id) == default.as_ref();
    }
    let mut commands: Vec<Command> = Vec::new();
    for (path, skill) in [("/api/command", false), ("/api/skill", true)] {
        let list = http
            .call("GET", path, None)
            .ok()
            .and_then(|value| value["data"].as_array().cloned())
            .unwrap_or_default();
        for entry in list {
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
        modes: modes(),
        commands,
        steer: true,
        ..Default::default()
    })
}

/// 还有会话要用的服务留着，没有的过 [`IDLE_STOP`] 结束（[`super::Agents::keep_servers`] 隔一会儿
/// 叫一次）。`commands`：现有 OpenCode 对话会话（休眠的、程序没在运行的也算）的预设命令。别的线程
/// 正在启动服务（拿着锁）时这次不看。
pub(crate) fn keep(commands: &[&str]) {
    let servers = match SERVERS.try_lock() {
        Ok(servers) => servers,
        Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return,
    };
    let Some(servers) = servers.as_ref() else {
        return;
    };
    let proxy = crate::proxy::current();
    let wanted: std::collections::HashSet<String> = (commands.iter())
        .map(|command| server_key(command, proxy.as_ref()))
        .collect();
    for (key, server) in servers {
        server.wanted.store(wanted.contains(key), Ordering::SeqCst);
        server.touch();
    }
}

/// 常驻进程退出前：结束全部服务，结束完才返回（服务不读标准输入，我们退出了它也不走）。
pub(crate) fn stop_all() {
    let servers: Vec<Arc<Server>> = lock(&SERVERS)
        .as_mut()
        .map(|servers| servers.drain().map(|(_, server)| server).collect())
        .unwrap_or_default();
    for server in servers {
        server.alive.store(false, Ordering::SeqCst);
        server.killer.kill_wait();
    }
}

pub(crate) fn probe(command: &str) -> Result<Caps> {
    let server = server(command)?;
    read_caps(&server)
}

pub(crate) fn start(sink: Sink, start: &StartArgs) -> Result<Arc<dyn Driver>> {
    let server = server(&start.command)?;
    // 先等模型加载完（见 `model_list`）再建会话：选的模型这时才认得。读不出模型的照样开（选的模型
    // 交给 OpenCode 自己认），只是列不出来
    let caps = read_caps(&server).unwrap_or_else(|err| {
        crate::daemon::log(&format!("OpenCode 模型列表读取失败：{err:#}"));
        Caps {
            modes: modes(),
            steer: true,
            ..Default::default()
        }
    });
    let cwd = start.cwd.to_string_lossy().to_string();
    // 接着用的原会话现在的样子（模型、主代理）：休眠时换了的设置启动后交给它（[`OpenCode::catch_up`]）
    let mut resumed = None;
    let session = match start.resume.is_empty() {
        false => {
            let found = server
                .http
                .call("GET", &format!("/api/session/{}", start.resume), None)
                .context(tr("未找到原 OpenCode 会话"))?;
            resumed = Some(found);
            start.resume.clone()
        }
        true => {
            let mut body = json!({ "location": { "directory": cwd } });
            if let Some(model) = model_ref(&start.model, &start.effort) {
                body["model"] = model;
            }
            if start.mode == "plan" {
                body["agent"] = json!("plan");
            }
            let created = server.http.call("POST", "/api/session", Some(&body))?;
            created["data"]["id"]
                .as_str()
                .or_else(|| created["id"].as_str())
                .context(tr("OpenCode 未返回会话 ID"))?
                .to_string()
        }
    };
    let driver = Arc::new(OpenCode {
        server: server.clone(),
        session: session.clone(),
        sink: sink.clone(),
        killed: AtomicBool::new(false),
        handler: Mutex::new(Handler::default()),
        settings: Mutex::new((
            start.model.clone(),
            start.effort.clone(),
            start.mode.clone(),
        )),
    });
    server.register(&session, &driver);
    sink.info(|info| {
        info.session = session.clone();
        if info.mode.is_empty() {
            info.mode = "edits".into();
        }
    });
    let version = server
        .http
        .call("GET", "/api/info", None)
        .ok()
        .and_then(|info| version_of(&info))
        .unwrap_or_default();
    sink.info(|info| info.version = version.clone());
    if let Some(window) = context_windows(&server.http).get(&start.model) {
        lock(&driver.handler).window = *window;
    }
    sink.caps(caps);
    if let Some(found) = resumed {
        driver.catch_up(&found["data"], start);
    }
    if sink.current().status == Status::Starting {
        sink.status(Status::Idle);
    }
    Ok(driver)
}

/// `/api/info` 里的版本号（`ServerInfo` 不套 `data`）。
fn version_of(info: &Value) -> Option<String> {
    info["version"]
        .as_str()
        .or_else(|| info["data"]["version"].as_str())
        .map(str::to_string)
}

/// 各模型的上下文上限。
fn context_windows(http: &Http) -> HashMap<String, u64> {
    http.call("GET", "/api/model", None)
        .ok()
        .and_then(|value| value["data"].as_array().cloned())
        .into_iter()
        .flatten()
        .filter_map(|model| {
            Some((
                format!(
                    "{}/{}",
                    model["providerID"].as_str()?,
                    model["id"].as_str()?
                ),
                model["limit"]["context"].as_u64()?,
            ))
        })
        .collect()
}

struct OpenCode {
    server: Arc<Server>,
    session: String,
    sink: Sink,
    killed: AtomicBool,
    handler: Mutex<Handler>,
    settings: Mutex<(String, String, String)>,
}

impl OpenCode {
    fn path(&self, rest: &str) -> String {
        format!("/api/session/{}{rest}", self.session)
    }

    fn on_event(&self, event: &Value) {
        self.sink.alive();
        let mut handler = lock(&self.handler);
        handler.on_event(&self.sink, event);
    }

    /// 接着用原来的会话：休眠时换了的模型、深度、权限模式（`start` 里的）和会话现在的（`found`，
    /// `GET /api/session/{id}` 的 `data`）不一样就先交给服务；交不成的照会话实际的写回，提示一句。
    fn catch_up(&self, found: &Value, start: &StartArgs) {
        let (set, actual) = catch_up_set(found, start);
        if set.model.is_none() && set.mode.is_none() {
            return;
        }
        // 先记下会话实际的：交不成的那项照它显示（[`Driver::set`] 成了才改）
        *lock(&self.settings) = actual;
        if let Err(err) = self.set(&set) {
            notice(
                &self.sink,
                fr_core::tf!("更换失败：{err}", err = format!("{err:#}")),
                true,
            );
        }
    }

    /// 现在交给服务的模型、深度、权限模式（换成了才改，见 [`Driver::set`]）。
    fn settings_now(&self) -> (String, String, String) {
        lock(&self.settings).clone()
    }

    /// 回答程序的一件事：权限的批准、拒绝（附的话一起交）；表单的各项答案，没答的是作罢。
    fn reply(&self, pending: &Pending, ask: &Ask, answer: &Answer) -> Result<()> {
        match pending {
            Pending::Permission(request) => {
                let kind = match &ask.kind {
                    AskKind::Approve { choices, .. } => choices
                        .iter()
                        .find(|choice| choice.id == answer.choice)
                        .map(|choice| choice.kind),
                    _ => None,
                };
                let decision = match kind {
                    Some(ChoiceKind::Allow) => "once",
                    Some(ChoiceKind::Session | ChoiceKind::Always) => "always",
                    _ => "reject",
                };
                let mut body = json!({ "decision": decision });
                if !answer.message.trim().is_empty() {
                    body["message"] = json!(answer.message.trim());
                }
                self.server
                    .http
                    .call(
                        "POST",
                        &self.path(&format!("/permission/{request}/reply")),
                        Some(&body),
                    )
                    .map(|_| ())
            }
            Pending::Form(form, fields) => {
                if answer.answers.is_empty() {
                    let path = self.path(&format!("/form/{form}"));
                    return self.server.http.call("DELETE", &path, None).map(|_| ());
                }
                let mut values = serde_json::Map::new();
                for ((key, kind), picked) in fields.iter().zip(&answer.answers) {
                    let value = match kind.as_str() {
                        "multiselect" => json!(picked),
                        "boolean" => json!(picked.first().is_some_and(|v| v == "Yes" || v == "是")),
                        "number" | "integer" => picked
                            .first()
                            .and_then(|v| v.parse::<f64>().ok())
                            .map_or(Value::Null, |n| json!(n)),
                        _ => json!(picked.join(", ")),
                    };
                    values.insert(key.clone(), value);
                }
                self.server
                    .http
                    .call(
                        "POST",
                        &self.path(&format!("/form/{form}/reply")),
                        Some(&json!({ "answer": values })),
                    )
                    .map(|_| ())
            }
        }
    }
}

impl Driver for OpenCode {
    fn send(&self, message: &Message, how: Delivery) -> Result<()> {
        let files: Vec<Value> = message
            .images
            .iter()
            .map(|image| {
                json!({
                    "uri": format!("data:{};base64,{}", image.image.mime, fr_core::b64::encode(&image.bytes)),
                    "name": image.image.name.clone(),
                })
            })
            .collect();
        let skills: Vec<Value> = {
            let caps = self
                .sink
                .with(|_, core| core.state.caps.clone())
                .unwrap_or_default();
            caps.commands
                .iter()
                .filter(|command| command.skill && !command.hint.is_empty())
                .filter(|command| super::codex::mentions(&message.text, &command.name))
                .map(|command| json!({ "id": command.hint }))
                .collect()
        };
        let mut body = json!({ "text": message.text });
        if how != Delivery::Start {
            body["delivery"] = json!("steer");
        }
        if !files.is_empty() {
            body["files"] = json!(files);
        }
        if !skills.is_empty() {
            body["skills"] = json!(skills);
        }
        self.server
            .http
            .call("POST", &self.path("/prompt"), Some(&body))
            .map(|_| ())
    }

    /// 先从待答里拿出来（同时另一下点击拿不到，不重复回），没送到放回去：卡片还能再点。
    fn answer(&self, ask: &Ask, answer: &Answer) -> Result<()> {
        let pending = lock(&self.handler)
            .asks
            .remove(&ask.id)
            .context(tr("此问题已回答"))?;
        let replied = self.reply(&pending, ask, answer);
        if replied.is_err() {
            lock(&self.handler).asks.insert(ask.id.clone(), pending);
        }
        replied
    }

    fn interrupt(&self) -> Result<()> {
        lock(&self.handler).interrupted = true;
        self.server
            .http
            .call("POST", &self.path("/interrupt"), None)
            .map(|_| ())
    }

    /// 服务答应了的才记下、才改显示：换模型成了、换模式失败的，模型照新的。
    fn set(&self, set: &Set) -> Result<()> {
        let (mut model, mut effort, mut mode) = self.settings_now();
        let result = (|| -> Result<()> {
            if set.model.is_some() || set.effort.is_some() {
                let new_model = set.model.clone().unwrap_or_else(|| model.clone());
                let new_effort = set.effort.clone().unwrap_or_else(|| effort.clone());
                if let Some(model_ref) = model_ref(&new_model, &new_effort) {
                    self.server.http.call(
                        "POST",
                        &self.path("/model"),
                        Some(&json!({ "model": model_ref })),
                    )?;
                    if let Some(window) = context_windows(&self.server.http).get(&new_model) {
                        lock(&self.handler).window = *window;
                    }
                }
                (model, effort) = (new_model, new_effort);
            }
            if let Some(new_mode) = &set.mode {
                self.server.http.call(
                    "POST",
                    &self.path("/agent"),
                    Some(&json!({ "agent": agent_of(new_mode) })),
                )?;
                mode = new_mode.clone();
            }
            Ok(())
        })();
        *lock(&self.settings) = (model.clone(), effort.clone(), mode.clone());
        self.sink.info(|info| {
            info.model = model.clone();
            info.effort = effort.clone();
            info.mode = mode.clone();
        });
        result
    }

    fn kill(&self) {
        self.killed.store(true, Ordering::SeqCst);
        if lock(&self.handler).turn {
            let _ = self
                .server
                .http
                .call("POST", &self.path("/interrupt"), None);
        }
        self.server.unregister(&self.session);
    }

    /// 服务几个会话共用：结束会话时不跟着结束（没有会话以后过一会儿自己停，见 [`IDLE_STOP`]）
    fn process(&self) -> Option<(u32, bool)> {
        self.server.killer.pid().map(|pid| (pid, false))
    }

    /// 强制结束：服务可能卡住了，停止请求不等它回；别的会话都没在干活的，服务一起结束（下一句话时
    /// 重新启动）。
    fn force(&self) {
        self.killed.store(true, Ordering::SeqCst);
        self.server.unregister(&self.session);
        let (server, path) = (self.server.clone(), self.path("/interrupt"));
        std::thread::spawn(move || {
            let _ = server.http.call("POST", &path, None);
        });
        let others: Vec<Arc<OpenCode>> = (lock(&self.server.drivers).values())
            .filter_map(Weak::upgrade)
            .collect();
        if !others.iter().any(|driver| lock(&driver.handler).turn) {
            self.server.stop();
        }
    }

    /// 压缩对话：排在下一次调用模型之前（排着的话之前）做。
    fn compact(&self) -> Result<()> {
        self.server
            .http
            .call("POST", &self.path("/compact"), Some(&json!({})))
            .map(|_| ())
    }

    fn compact_queues(&self) -> bool {
        true
    }
}

/// 要回答的事从哪来。
enum Pending {
    /// 批准：OpenCode 的请求编号
    Permission(String),
    /// 表单：编号、各字段（键、类型）
    Form(String, Vec<(String, String)>),
}

/// 读事件、改会话（不碰网络，测试直接喂 JSON）。
#[derive(Default)]
struct Handler {
    /// 工具调用的编号 → 工具名
    tools: HashMap<String, String>,
    asks: HashMap<String, Pending>,
    /// 正在一轮里
    turn: bool,
    interrupted: bool,
    /// 当前模型的上下文上限
    window: u64,
    /// 开始压缩时的上下文大小
    compact_before: Option<u64>,
    /// 压完写的那条提示、压缩前多大：下次报上下文时补上压完的大小
    compacted: Option<(String, Option<u64>)>,
}

impl Handler {
    fn on_event(&mut self, sink: &Sink, event: &Value) {
        let data = &event["data"];
        let message = data["assistantMessageID"].as_str().unwrap_or_default();
        let ordinal = data["ordinal"].as_i64().unwrap_or(0);
        match event["type"].as_str().unwrap_or_default() {
            "session.execution.started" => {
                self.turn = true;
                sink.begin_turn();
            }
            "session.execution.succeeded" => self.end(sink, TurnEnd::Done, None),
            "session.execution.interrupted" => self.end(sink, TurnEnd::Stopped, None),
            "session.execution.failed" => {
                let error = error_text(&data["error"]);
                let fail = error_fail(&data["error"], &error);
                self.end(sink, TurnEnd::Failed, Some((error, fail)));
            }
            "session.text.started" => self.open(
                sink,
                format!("{message}:t{ordinal}"),
                Body::Assistant {
                    text: String::new(),
                },
            ),
            "session.reasoning.started" => self.open(
                sink,
                format!("{message}:r{ordinal}"),
                Body::Reasoning {
                    text: String::new(),
                },
            ),
            "session.text.delta" => sink.append(
                &format!("{message}:t{ordinal}"),
                data["delta"].as_str().unwrap_or(""),
            ),
            "session.reasoning.delta" => sink.append(
                &format!("{message}:r{ordinal}"),
                data["delta"].as_str().unwrap_or(""),
            ),
            "session.text.ended" | "session.reasoning.ended" => {
                let text = data["text"].as_str().unwrap_or_default().to_string();
                let (id, body) = match event["type"] == "session.text.ended" {
                    true => (format!("{message}:t{ordinal}"), Body::Assistant { text }),
                    false => (format!("{message}:r{ordinal}"), Body::Reasoning { text }),
                };
                let mut item = sink
                    .get(&id)
                    .unwrap_or_else(|| sink.new_item(id.clone(), ItemStatus::Done, body.clone()));
                item.body = body;
                item.status = ItemStatus::Done;
                item.end = Some(now_ms());
                sink.item(item);
            }
            "session.tool.input.started" => {
                let id = data["id"].as_str().unwrap_or_default().to_string();
                let name = data["name"].as_str().unwrap_or_default().to_string();
                self.tools.insert(id.clone(), name.clone());
                self.open(sink, id, tool_body(&name, &json!({})));
            }
            "session.tool.called" => {
                let id = data["id"].as_str().unwrap_or_default().to_string();
                let name = self.tools.get(&id).cloned().unwrap_or_default();
                let body = tool_body(&name, &data["input"]);
                let mut item = sink.get(&id).unwrap_or_else(|| {
                    sink.new_item(id.clone(), ItemStatus::Running, body.clone())
                });
                item.body = body;
                sink.item(item);
            }
            "session.tool.progress" => {
                let id = data["id"].as_str().unwrap_or_default();
                if let Some(mut item) = sink.get(id)
                    && let Body::Command { output, .. } = &mut item.body
                    && let Some(text) = data["metadata"]["output"].as_str()
                {
                    *output = tail(text, OUTPUT_MAX);
                    sink.item(item);
                }
            }
            "session.tool.success" | "session.tool.failed" => {
                let failed = event["type"] == "session.tool.failed";
                let id = data["id"].as_str().unwrap_or_default().to_string();
                let Some(mut item) = sink.get(&id) else {
                    return;
                };
                let text = match failed {
                    true => error_text(&data["error"]),
                    false => content_text(&data["content"]),
                };
                apply_result(&mut item.body, &text, &data["metadata"], failed);
                item.status = match failed {
                    true => ItemStatus::Failed,
                    false => ItemStatus::Done,
                };
                item.end = Some(now_ms());
                sink.item(item);
            }
            "session.step.ended" => {
                let tokens = &data["tokens"];
                let used = ["input", "output"]
                    .iter()
                    .filter_map(|key| tokens[key].as_f64())
                    .sum::<f64>()
                    + tokens["cache"]["read"].as_f64().unwrap_or(0.0)
                    + tokens["cache"]["write"].as_f64().unwrap_or(0.0);
                if self.window > 0 {
                    let max = self.window;
                    sink.info(|info| {
                        info.context = Some(fr_core::agent::Context {
                            used: used as u64,
                            max,
                        })
                    });
                }
                // 刚压完：补上压完的大小
                if let Some((id, before)) = self.compacted.take() {
                    let text = fr_core::agent_view::compacted_note(before, Some(used as u64));
                    sink.note(Some(id), text, false);
                }
            }
            "session.renamed" => {
                let title = data["title"].as_str().unwrap_or_default().to_string();
                sink.info(|info| info.title = title.clone());
            }
            "session.model.selected" => {
                let model = &data["model"];
                if let (Some(provider), Some(id)) =
                    (model["providerID"].as_str(), model["id"].as_str())
                {
                    let full = format!("{provider}/{id}");
                    let variant = model["variant"].as_str().unwrap_or_default().to_string();
                    sink.info(|info| {
                        info.model = full.clone();
                        info.effort = variant.clone();
                    });
                }
            }
            "session.compaction.started" => {
                self.compact_before = sink.current().context.map(|context| context.used);
                sink.compacting(true);
            }
            "session.compaction.ended" => {
                let before = self.compact_before.take();
                sink.compacting(false);
                let text = fr_core::agent_view::compacted_note(before, None);
                let id = sink.note(None, text, false);
                self.compacted = Some((id, before));
            }
            "session.compaction.failed" => {
                self.compact_before = None;
                sink.compact_failed(&error_text(&data["error"]));
            }
            // 隔一会儿重试：写原因、几秒后、第几次，有了输出就不再显示
            "session.retry.scheduled" => {
                let error = &data["error"];
                let at = data["at"].as_u64().map(|at| match at < 10_000_000_000 {
                    true => at * 1000,
                    false => at,
                });
                sink.retry(Retry {
                    attempt: data["attempt"].as_u64().unwrap_or(1) as u32,
                    max: 0,
                    at,
                    fail: error_fail(error, &error_text(error)),
                });
            }
            "permission.asked" => self.on_permission(sink, data),
            "permission.replied" => {
                let id = format!("p{}", data["requestID"].as_str().unwrap_or_default());
                if self.asks.remove(&id).is_some() {
                    sink.answered(&id);
                }
            }
            "form.created" => self.on_form(sink, &data["form"]),
            "form.replied" | "form.cancelled" => {
                let id = format!("f{}", data["id"].as_str().unwrap_or_default());
                if self.asks.remove(&id).is_some() {
                    sink.answered(&id);
                }
            }
            _ => {}
        }
    }

    fn open(&mut self, sink: &Sink, id: String, body: Body) {
        if sink.get(&id).is_none() {
            sink.item(sink.new_item(id, ItemStatus::Running, body));
        }
    }

    /// 事件流重连后校准（[`Server::resync`]）：服务那边已经答了的确认、表单收起，断着时新来的补上；
    /// 这一轮在服务那边已经停了的收尾（断着时的输出可能没收到，写一句），断着时开始的接上。None 是
    /// 那项没读到，不动。
    fn resync(
        &mut self,
        sink: &Sink,
        running: Option<bool>,
        permissions: Option<Vec<Value>>,
        forms: Option<Vec<Value>>,
    ) {
        for (prefix, list) in [('p', permissions), ('f', forms)] {
            let Some(list) = list else {
                continue;
            };
            let live: Vec<(String, &Value)> = (list.iter())
                .filter_map(|request| {
                    Some((format!("{prefix}{}", request["id"].as_str()?), request))
                })
                .collect();
            let gone: Vec<String> = (self.asks.keys())
                .filter(|id| id.starts_with(prefix) && !live.iter().any(|(live, _)| live == *id))
                .cloned()
                .collect();
            for id in gone {
                self.asks.remove(&id);
                sink.answered(&id);
            }
            for (id, request) in &live {
                if self.asks.contains_key(id) {
                    continue;
                }
                match prefix {
                    'p' => self.on_permission(sink, request),
                    _ => self.on_form(sink, request),
                }
            }
        }
        match running {
            Some(false) if self.turn => {
                notice(
                    sink,
                    tr("与 OpenCode 的连接曾中断，本轮部分输出可能未显示").to_string(),
                    true,
                );
                self.end(sink, TurnEnd::Done, None);
            }
            Some(true) if !self.turn => {
                self.turn = true;
                sink.begin_turn();
            }
            _ => {}
        }
    }

    fn end(&mut self, sink: &Sink, end: TurnEnd, error: Option<(String, Fail)>) {
        if let Some((text, fail)) = error.filter(|(text, _)| !text.is_empty()) {
            let id = sink.local_id();
            let mut body = Body::failure(text, fail);
            if let Body::Error { retries, .. } = &mut body
                && fail.transient()
            {
                *retries = sink.retries();
            }
            let mut item = sink.new_item(id, ItemStatus::Failed, body);
            item.end = Some(item.at);
            sink.item(item);
        }
        for id in self.asks.keys() {
            sink.answered(id);
        }
        self.asks.clear();
        let end = match self.interrupted {
            true => TurnEnd::Stopped,
            false => end,
        };
        self.turn = false;
        self.interrupted = false;
        sink.end_turn(end);
    }

    fn on_permission(&mut self, sink: &Sink, data: &Value) {
        let request = data["id"].as_str().unwrap_or_default().to_string();
        let id = format!("p{request}");
        let item = data["source"]["id"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let save: Vec<String> = data["save"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        let mut choices = vec![Choice {
            id: "once".into(),
            kind: ChoiceKind::Allow,
            label: String::new(),
        }];
        choices.push(Choice {
            id: "always".into(),
            kind: ChoiceKind::Always,
            label: save.join(", "),
        });
        choices.push(Choice {
            id: "reject".into(),
            kind: ChoiceKind::Deny,
            label: String::new(),
        });
        let resources: Vec<&str> = data["resources"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        self.asks.insert(id.clone(), Pending::Permission(request));
        sink.ask(Ask {
            id,
            item,
            kind: AskKind::Approve {
                title: data["action"].as_str().unwrap_or_default().to_string(),
                detail: data["message"]
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| resources.join("\n")),
                choices,
                custom: false,
            },
        });
    }

    fn on_form(&mut self, sink: &Sink, form: &Value) {
        let form_id = form["id"].as_str().unwrap_or_default().to_string();
        let mut fields = Vec::new();
        let mut questions = Vec::new();
        for field in form["fields"].as_array().into_iter().flatten() {
            if field["hidden"].as_bool() == Some(true) {
                continue;
            }
            let key = field["key"].as_str().unwrap_or_default().to_string();
            let kind = field["type"].as_str().unwrap_or("string").to_string();
            let mut options: Vec<QuestionOption> = field["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|o| {
                    Some(QuestionOption {
                        label: o["value"].as_str()?.to_string(),
                        detail: o["label"]
                            .as_str()
                            .filter(|label| Some(*label) != o["value"].as_str())
                            .or_else(|| o["description"].as_str())
                            .unwrap_or_default()
                            .to_string(),
                    })
                })
                .collect();
            if kind == "boolean" {
                options = ["Yes", "No"]
                    .map(|label| QuestionOption {
                        label: label.to_string(),
                        detail: String::new(),
                    })
                    .to_vec();
            }
            let title = field["title"].as_str().unwrap_or_default();
            questions.push(Question {
                id: key.clone(),
                header: title.to_string(),
                text: field["description"]
                    .as_str()
                    .filter(|text| !text.is_empty())
                    .unwrap_or(if title.is_empty() { &key } else { title })
                    .to_string(),
                multi: kind == "multiselect",
                other: options.is_empty() || field["custom"].as_bool() == Some(true),
                options,
            });
            fields.push((key, kind));
        }
        let id = format!("f{form_id}");
        self.asks.insert(id.clone(), Pending::Form(form_id, fields));
        sink.ask(Ask {
            id,
            item: String::new(),
            kind: AskKind::Question { questions },
        });
    }
}

fn notice(sink: &Sink, text: String, warn: bool) {
    if text.is_empty() {
        return;
    }
    let id = sink.local_id();
    let mut item = sink.new_item(id, ItemStatus::Done, Body::Notice { text, warn });
    item.end = Some(item.at);
    sink.item(item);
}

/// OpenCode 的出错归类：登录（`ProviderAuthError`）、上下文满了、接口的状态码；别的按原话猜。
fn error_fail(error: &Value, text: &str) -> Fail {
    let name = error["name"].as_str().unwrap_or_default();
    if name == "ProviderAuthError" {
        return Fail::Auth;
    }
    if name.contains("ContextOverflow") || name.contains("ContextWindow") {
        return Fail::ContextFull;
    }
    if name == "MessageAbortedError" {
        return Fail::Other;
    }
    let status = (error["data"]["statusCode"].as_u64()).or(error["statusCode"].as_u64());
    match status.map(Fail::of_status).filter(|fail| !fail.is_other()) {
        Some(fail) => fail,
        None => super::guess_fail(text),
    }
}

fn error_text(error: &Value) -> String {
    match error {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        _ => error["message"]
            .as_str()
            .or_else(|| error["data"]["message"].as_str())
            .map(str::to_string)
            .unwrap_or_else(|| error.to_string()),
    }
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

/// OpenCode 的工具 → 一条（还没有结果）。
fn tool_body(name: &str, input: &Value) -> Body {
    let arg = |key: &str| input[key].as_str().unwrap_or_default().to_string();
    let path = || {
        input["filePath"]
            .as_str()
            .or_else(|| input["path"].as_str())
            .unwrap_or_default()
            .to_string()
    };
    let tool = |class: ToolClass, target: String, detail: String| Body::Tool {
        class,
        name: name.to_string(),
        target,
        detail,
        input: String::new(),
        output: String::new(),
    };
    match name {
        "bash" | "shell" => Body::Command {
            command: arg("command"),
            cwd: arg("workdir"),
            detail: arg("description"),
            output: String::new(),
            exit: None,
            background: false,
        },
        "edit" => Body::Edit {
            files: vec![FileEdit::new(
                path(),
                EditOp::Update,
                vec![fr_core::agent::replace_hunk(
                    input["oldString"].as_str().unwrap_or_default(),
                    input["newString"].as_str().unwrap_or_default(),
                )],
            )],
            output: String::new(),
        },
        "write" => Body::Edit {
            files: vec![FileEdit::new(
                path(),
                EditOp::Add,
                fr_core::agent::whole_file(input["content"].as_str().unwrap_or_default()),
            )],
            output: String::new(),
        },
        "patch" | "apply_patch" => Body::Edit {
            files: fr_core::agent::parse_apply_patch(
                input["patchText"].as_str().unwrap_or_default(),
            ),
            output: String::new(),
        },
        "multiedit" => Body::Edit {
            files: vec![FileEdit::new(path(), EditOp::Update, Vec::new())],
            output: String::new(),
        },
        "read" => {
            let lines = match (input["offset"].as_u64(), input["limit"].as_u64()) {
                (Some(offset), Some(limit)) => format!("{offset}-{}", offset + limit),
                _ => String::new(),
            };
            tool(ToolClass::Read, path(), lines)
        }
        "glob" => tool(ToolClass::List, arg("pattern"), arg("path")),
        "list" | "ls" => tool(ToolClass::List, path(), String::new()),
        "grep" => tool(ToolClass::Search, arg("pattern"), arg("path")),
        "websearch" => tool(ToolClass::Web, arg("query"), String::new()),
        "webfetch" => tool(ToolClass::Fetch, arg("url"), String::new()),
        "task" => tool(ToolClass::Agent, arg("description"), arg("subagent_type")),
        "todowrite" => Body::Todo {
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
        _ => Body::Tool {
            class: match name.contains("_") && !name.starts_with("todo") {
                true => ToolClass::Mcp,
                false => ToolClass::Other,
            },
            name: name.to_string(),
            target: input
                .as_object()
                .and_then(|map| map.values().find_map(|v| v.as_str()))
                .unwrap_or_default()
                .chars()
                .take(200)
                .collect(),
            detail: String::new(),
            input: match input.as_object().is_some_and(|map| !map.is_empty()) {
                true => serde_json::to_string_pretty(input).unwrap_or_default(),
                false => String::new(),
            },
            output: String::new(),
        },
    }
}

/// 结果放进那一条：命令的输出、改文件的对比（`metadata.diff`）。
fn apply_result(body: &mut Body, text: &str, metadata: &Value, failed: bool) {
    match body {
        Body::Command { output, exit, .. } => {
            let out = metadata["output"].as_str().unwrap_or(text);
            *output = tail(out.trim_end(), OUTPUT_MAX);
            *exit = metadata["exit"].as_i64().map(|code| code as i32);
        }
        Body::Edit { files, output } => {
            if failed {
                *output = tail(text, OUTPUT_MAX);
                return;
            }
            // 补丁：一个文件一段 `patch`
            if let Some(list) = metadata["files"].as_array().filter(|list| !list.is_empty()) {
                *files = list
                    .iter()
                    .map(|file| {
                        let op = match file["status"].as_str() {
                            Some("added") => EditOp::Add,
                            Some("deleted") => EditOp::Delete,
                            Some("moved" | "renamed") => EditOp::Move,
                            _ => EditOp::Update,
                        };
                        let hunks =
                            fr_core::agent::parse_hunks(file["patch"].as_str().unwrap_or_default());
                        FileEdit::new(file["file"].as_str().unwrap_or_default(), op, hunks)
                    })
                    .collect();
                return;
            }
            if let Some(diff) = metadata["diff"].as_str().filter(|diff| !diff.is_empty()) {
                let hunks = fr_core::agent::parse_hunks(diff);
                match files.first_mut() {
                    Some(file) => {
                        let op = file.op;
                        *file = FileEdit::new(file.path.clone(), op, hunks);
                    }
                    None => files.push(FileEdit::new(
                        metadata["filepath"].as_str().unwrap_or_default(),
                        EditOp::Update,
                        hunks,
                    )),
                }
            }
            if metadata["exists"].as_bool() == Some(true)
                && let Some(file) = files.first_mut()
                && file.op == EditOp::Add
            {
                file.op = EditOp::Update;
            }
        }
        Body::Tool { class, output, .. } => {
            *output = match (class, failed) {
                (ToolClass::Read, false) => String::new(),
                _ => tail(text, OUTPUT_MAX),
            };
        }
        _ => {}
    }
}

/// 读服务的输出：说在听了就告诉启动的线程，别的记下最后几行（密码不留）。按字节读，照 `decode` 解
/// （中文 Windows 上报错是 GBK 的，见 [`crate::launch_env::lines_with`]）。
fn keep_output(
    from: impl std::io::Read,
    tail: &Mutex<Vec<String>>,
    listening: &mpsc::Sender<()>,
    decode: fn(&[u8]) -> String,
) {
    for line in crate::launch_env::lines_with(from, decode) {
        let line = line.trim();
        if line.contains("listening on") {
            let _ = listening.send(());
        }
        if line.is_empty() || line.contains("password") || crate::launch_env::noise(line) {
            continue;
        }
        crate::launch_env::keep_line(tail, line.to_string());
    }
}

#[cfg(test)]
#[path = "opencode_tests.rs"]
mod tests;

/// 测试收尾：删掉 OpenCode 里的会话。
#[cfg(test)]
pub(super) fn delete_session(command: &str, session: &str) -> Result<()> {
    let server = server(command)?;
    server
        .http
        .call("DELETE", &format!("/api/session/{session}"), None)
        .map(|_| ())
}
