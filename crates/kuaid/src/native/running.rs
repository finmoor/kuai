//! 一个起着的插件：起进程、握手、收发、心跳、停。请求分两条道（[`Lanes`]），各有时限（[`limit`]）；
//! 是谁发起的照 [`super::caller`] 填进 `by`。插件问 kuaid 的见 [`super::host`]。

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fr_core::exec::Tree;
use fr_core::form;
use fr_core::i18n::tr;
use fr_core::plugins::LogKind;
use fr_core::proxy::Proxy;
use fr_core::tf;
use fr_core::uses::Uses;
use fr_plugin::manifest::{Manifest, Os};
use fr_plugin::proto::{
    By, ConnectState, Initialize, Initialized, Lanes, TriggerFired, TriggerState,
};
use fr_plugin::rpc::{self, Answered, Heard, Incoming, Peer, RpcError};
use fr_plugin::serve::Agent;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::caller;
use super::host::{Doing, Host, Lane, Limit};
use super::pages::Mail;
use super::trace::{Seen, Sent};

/// 握手最多等多久。磁盘慢的电脑头一次载入 Node.js 就要十来秒
pub const HANDSHAKE: Duration = Duration::from_secs(30);
/// 关了标准输入等它自己退的时间，过了就结束它
const LEAVE: Duration = Duration::from_millis(500);
/// 停了以后读完它的输出最多等多久
const LAST: Duration = Duration::from_millis(200);
/// 心跳连着这么多次没回算没了
const MISSED: u64 = 3;
/// 它写到标准错误输出的一行最多记这么多字节
const STDERR: usize = 64 << 10;
/// 它往标准输出写了不是消息的：一次起来最多记几行，一行最多几个字
const STRAYS: usize = 10;
const STRAY: usize = 200;

/// 一个请求最多等多久（从交给插件算起，等人的时间不算）。
pub fn limit(method: &str, params: &Value) -> Limit {
    Limit::Total(Duration::from_secs(match method {
        "files.get" | "files.put" | "files.remove" => return Limit::Still(Duration::from_secs(30)),
        // 想得久的模型要好几分钟：还在做就接着等
        "oneshot" => return Limit::Still(Duration::from_secs(300)),
        // 单元测试一起跑时电脑很忙，一秒回不来
        "view" if cfg!(test) => 20,
        "view" => 1,
        "mention.list" | "context.open" => 2,
        "catalog.search" => 20,
        "records.read" if params["mode"] == "open" => 60,
        "locate" | "records.read" | "session.open" => 10,
        "carry.apply" | "carry.own" | "carry.sync" => 10,
        // 页面先开出来再慢慢取数据
        "view.open" => 30,
        "field.options" | "view.select" | "files.list" | "files.stat" => 10,
        "notify.send" | "events.push" | "trigger.watch" | "trigger.unwatch" => 30,
        // 可能等他在密码管理器里点一下
        "secret.get" | "secret.list" => 120,
        // 要起一次程序问
        "caps" | "quota" | "quota.reset" => 100,
        "act.aside" => 300,
        "step.run" => 600,
        _ => 60,
    }))
}

/// 从哪来的。
#[derive(Clone)]
pub enum Origin {
    /// 编进来的
    Builtin {
        #[cfg_attr(not(test), allow(dead_code))]
        agent: fn() -> Arc<dyn Agent>,
    },
    /// 另装的：装在哪个目录；`dev` 是开发模式（直接运行那个目录）
    Installed { dir: PathBuf, dev: bool },
}

/// 怎么起一个插件。
#[derive(Default)]
pub struct Start {
    /// 给它放数据的目录
    pub data: Option<PathBuf>,
    /// 照哪个 PATH 找解释器、给它什么 PATH；None 是常驻进程自己的
    pub path: Option<String>,
    /// 开发模式的：起它时目录的样子
    pub stamp: String,
    /// 插件的设置现在填的
    pub settings: form::Values,
}

/// 插件说的触发器的事，照来的先后。
pub enum TriggerNews {
    /// 该运行了
    Fired(TriggerFired),
    /// 盯不了了、又好了
    State(TriggerState),
}

/// 插件发来、等着取的。
#[derive(Default)]
struct Inbox {
    pongs: AtomicU64,
    /// 记录变了的会话（`records.dirty`）
    dirty: Mutex<HashSet<String>>,
    /// 登记的 MCP 没了的程序（`carry.lost`）
    carry_lost: Mutex<HashSet<String>>,
    /// 触发器的（`trigger.*`）
    triggers: Mutex<Vec<TriggerNews>>,
    /// 开着的页面、面板：`key` → 变了的往哪放
    pages: Mutex<HashMap<String, Arc<Mail>>>,
    /// 在做的步骤、一次性问答：`key` → 它的输出往哪放（`step.output`、`oneshot.output`）
    said: Mutex<HashMap<String, super::steps::Said>>,
    /// 它的输出读完了
    ended: AtomicBool,
}

/// 一个起着的插件。
pub struct Running {
    /// `名字@版本`
    pub label: String,
    /// 认画面时要颜色（[`Manifest::colors`]）
    pub colors: bool,
    /// 这个进程里第几个起来的插件进程：同一个插件重起以后是另一个数
    pub instance: u64,
    /// 开发模式的：起它时目录的样子（`Installed::dev_stamp`）；别的是空的
    pub stamp: String,
    /// 起它时设的代理：它的环境里是这个
    pub proxy: Option<Proxy>,
    /// 什么时候起来的
    pub started: Instant,
    /// 上次看目录变没变是什么时候
    pub checked: Mutex<Instant>,
    peer: Arc<Peer>,
    child: Mutex<Option<Arc<Tree>>>,
    watch: Arc<Lane>,
    act: Arc<Lane>,
    dead: AtomicBool,
    pings: AtomicU64,
    used: Mutex<Instant>,
    /// 几个正用着它：交给了它、还没答的请求，[`InUse`]
    working: AtomicU32,
    /// 插件发来、等着取的
    inbox: Arc<Inbox>,
    host: Arc<Host>,
}

/// 给人看的错，两种语言各写一份：记下来的（触发器没交成的原因）到给人看时才知道用哪种。
pub fn both(words: impl Fn() -> String) -> RpcError {
    use fr_core::i18n::{Lang, scoped};
    let said = |lang: Lang| {
        let _lang = scoped(Some(lang));
        words()
    };
    RpcError::other(said(Lang::Zh)).en(said(Lang::En))
}

/// 插件自己退了。
pub fn exited() -> RpcError {
    both(|| tr("插件已退出，请查看插件日志").to_string())
}

/// 要一直盯着的请求数：丢掉就减一。
struct Working<'a>(&'a Running);

impl Drop for Working<'_> {
    fn drop(&mut self) {
        self.0.touch();
        self.0.working.fetch_sub(1, Ordering::SeqCst);
    }
}

/// 拿着它做一件分几步的事（发话、换模型）：两步之间也不算闲，不会被停下换掉。
pub struct InUse(Arc<Running>);

impl InUse {
    pub fn new(running: Arc<Running>) -> InUse {
        running.working.fetch_add(1, Ordering::SeqCst);
        InUse(running)
    }
}

impl std::ops::Deref for InUse {
    type Target = Arc<Running>;

    fn deref(&self) -> &Arc<Running> {
        &self.0
    }
}

impl Drop for InUse {
    fn drop(&mut self) {
        drop(Working(&self.0));
    }
}

impl Running {
    /// 起一个、握手。起不来的写明原因和它需要什么。
    pub fn start(
        manifest: &Manifest,
        origin: &Origin,
        start: Start,
        host: Host,
    ) -> Result<Arc<Running>, RpcError> {
        Running::open(manifest, origin, start, host).map_err(|err| {
            let name = &manifest.name;
            both(|| match manifest.needs() {
                "" => tf!("无法启动插件「{name}」：{err}", name, err = err.said()),
                needs => tf!(
                    "无法启动插件「{name}」：{err}（需要 {needs}）",
                    name,
                    err = err.said(),
                    needs
                ),
            })
        })
    }

    fn open(
        manifest: &Manifest,
        origin: &Origin,
        start: Start,
        host: Host,
    ) -> Result<Arc<Running>, RpcError> {
        let name = manifest.name.clone();
        let inbox: Arc<Inbox> = Arc::default();
        // 先取再起：起的时候改了的，下次用到时再换一个，不会漏
        let proxy = crate::proxy::current();
        hide(&host, &manifest.settings, &start.settings);
        let (peer, child, host) = match origin {
            Origin::Builtin { agent } => {
                let host = Arc::new(host);
                let (peer, child) =
                    spawn_builtin(*agent, &name, &start, inbox.clone(), host.clone())?;
                (peer, child, host)
            }
            Origin::Installed { dir, dev } => {
                if *dev {
                    crate::daemon::log(&format!(
                        "Plugin {name} is in development mode, running unverified code from {}",
                        dir.display()
                    ));
                }
                let host = Arc::new(host);
                let command = external(manifest, dir, &start)?;
                let (peer, child) = spawn_process(command, &name, inbox.clone(), host.clone())?;
                (peer, child, host)
            }
        };
        let init = Initialize {
            protocol: fr_plugin::PROTOCOL,
            kuaid: crate::VERSION.to_string(),
            os: Os::here().id().to_string(),
            settings: start.settings,
        };
        let stop = |child: Option<Arc<Tree>>| {
            peer.close();
            if let Some(child) = child {
                child.end(Duration::ZERO);
            }
        };
        let answer = (peer.call("initialize", json!(init), HANDSHAKE))
            .and_then(|value| rpc::answer::<Initialized>("initialize", value))
            .map_err(|err| host.clean(err));
        let (lanes, methods) = match answer {
            Ok(answer) if answer.protocol == fr_plugin::PROTOCOL => (answer.lanes, answer.methods),
            Ok(answer) => {
                stop(child);
                return Err(both(|| {
                    tf!(
                        "协议版本不一致：插件为 {theirs}，此版本的 Kuai 为 {ours}",
                        theirs = answer.protocol,
                        ours = fr_plugin::PROTOCOL
                    )
                }));
            }
            Err(err) => {
                stop(child);
                // 一起来就退出了：原因在它写到标准错误输出的那几行里，已经进了日志
                return Err(match err.is(RpcError::CLOSED) {
                    true => exited(),
                    false => err,
                });
            }
        };
        crate::daemon::log(&format!("Agent provider {} started", manifest.label()));
        (host.trace).note(|| tf!("已启动：{plugin}", plugin = manifest.label()));
        for method in super::lint::unmet(manifest, methods.as_deref()) {
            (host.trace).note(|| method.say());
        }
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Ok(Arc::new(Running {
            label: manifest.label(),
            colors: manifest.colors(),
            instance: NEXT.fetch_add(1, Ordering::Relaxed),
            stamp: start.stamp,
            proxy,
            started: Instant::now(),
            checked: Mutex::new(Instant::now()),
            peer,
            child: Mutex::new(child),
            watch: Lane::new(lanes.watch),
            act: Lane::new(lanes.act),
            dead: AtomicBool::new(false),
            pings: AtomicU64::new(0),
            used: Mutex::new(Instant::now()),
            working: AtomicU32::new(0),
            inbox,
            host,
        }))
    }

    /// 发一个请求，等回答，最多等 [`limit`]。排队、等人的时间不算；不等了的（到时候了、发起的人取消了、
    /// 断开了）请插件停手。参数里有 `by` 的照现在替谁做事填上。
    pub fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        params: impl Serialize,
    ) -> Result<T, RpcError> {
        self.call_with(method, params, || Ok(0), None, None)
    }

    /// 打开页面、连接、压缩包这些（`*.open`）：不等了的（取消了、到时候了）它多半接着打开完，没有人再关。它
    /// 后来答了打开成了，就给它发 `close`（`*.close`，参数是 `key`）。`heard` 同 [`Self::call_heard`]。
    pub fn call_open<T: DeserializeOwned>(
        &self,
        method: &str,
        params: impl Serialize,
        (close, key): (&'static str, &str),
        heard: Option<Heard>,
    ) -> Result<T, RpcError> {
        let (peer, key) = (Arc::downgrade(&self.peer), key.to_string());
        let answered = move |opened: bool| {
            if let Some(peer) = peer.upgrade().filter(|_| opened) {
                peer.notify(close, json!({ "key": key }));
            }
        };
        self.call_with(method, params, || Ok(0), heard, Some(Box::new(answered)))
    }

    /// 同 [`Self::call`]，`heard` 在读到回答的那一刻先看一眼（[`Peer::call_heard`]）。
    pub fn call_heard<T: DeserializeOwned>(
        &self,
        method: &str,
        params: impl Serialize,
        heard: impl FnOnce(&Value) + Send + 'static,
    ) -> Result<T, RpcError> {
        self.call_with(method, params, || Ok(0), Some(Box::new(heard)), None)
    }

    /// 同 [`Self::call`]。没动静才算到时候的（[`Limit::Still`]）：`size` 变了、它报了进度都算有动静。`size`
    /// 报错就不等了，请它停手。
    pub fn call_moving<T: DeserializeOwned>(
        &self,
        method: &str,
        params: impl Serialize,
        size: impl Fn() -> Result<u64, RpcError>,
    ) -> Result<T, RpcError> {
        self.call_with(method, params, size, None, None)
    }

    fn call_with<T: DeserializeOwned>(
        &self,
        method: &str,
        params: impl Serialize,
        size: impl Fn() -> Result<u64, RpcError>,
        heard: Option<Heard>,
        answered: Option<Answered>,
    ) -> Result<T, RpcError> {
        let gone = || RpcError::new(RpcError::CLOSED, "插件已退出").en("The plugin has exited");
        if !self.alive() {
            return Err(gone());
        }
        let mut params = rpc::result(params)?;
        let limit = limit(method, &params);
        let caller = caller::current();
        let lane = match Lanes::ACT.contains(&method) {
            true => &self.act,
            false => &self.watch,
        };
        self.working.fetch_add(1, Ordering::SeqCst);
        let _working = Working(self);
        let stopped = || caller.as_ref().is_some_and(|caller| caller.stopped());
        (lane.enter(|| stopped() || !self.alive())).map_err(|err| match self.alive() {
            true => err,
            false => gone(),
        })?;
        let client = caller.as_ref().and_then(|caller| caller.client);
        // 照动静算时限的，没人在场也要能报进度
        let asks = matches!(limit, Limit::Still(_))
            || (caller.as_ref()).is_some_and(|caller| caller.person.here());
        let doing = Doing::new(lane.clone(), limit, caller);
        let token = asks.then(|| self.host.token(&doing));
        if let Some(by) = params.get_mut("by") {
            *by = json!(By {
                lang: fr_core::i18n::lang().code().to_string(),
                client,
                ask: token.as_ref().map_or(String::new(), |one| one.text.clone()),
            });
        }
        let mut last = size()?;
        let wait = || {
            let now = size()?;
            if std::mem::replace(&mut last, now) != now {
                doing.moved();
            }
            doing.left()
        };
        let late = || (doing.late(), answered);
        let answer = (self.peer).call_heard(method, params, heard, wait, late);
        drop(token);
        doing.done();
        let answer = answer.and_then(|answer| {
            self.host.review(method, true, &answer);
            let name = &self.host.plugin;
            rpc::read(answer).map_err(|err| {
                both(|| {
                    tf!(
                        "插件「{name}」对 {method} 的回答格式错误：{err}",
                        name,
                        method,
                        err
                    )
                })
            })
        });
        answer.map_err(|err| self.host.clean(err))
    }

    /// 要交给它的这些值里密码类的：不写进收发记录、日志、报错。
    pub fn hide(&self, fields: &[form::Field], values: &form::Values) {
        hide(&self.host, fields, values);
    }

    /// `secret` 不写进它的收发记录、日志、报错。
    pub fn mask(&self, secret: &str) {
        self.host.masks.add(secret);
    }

    pub fn notify(&self, method: &str, params: impl Serialize) {
        if let Ok(params) = serde_json::to_value(params) {
            self.peer.notify(method, params);
        }
    }

    pub fn alive(&self) -> bool {
        !self.dead.load(Ordering::SeqCst) && !self.peer.is_closed()
    }

    /// 自己退了的，不是我们停的。
    pub fn quit(&self) -> bool {
        !self.dead.load(Ordering::SeqCst) && self.peer.is_closed()
    }

    /// 它说的触发器的事（取走）。
    pub fn take_triggers(&self) -> Vec<TriggerNews> {
        std::mem::take(&mut *(self.inbox.triggers.lock()).unwrap_or_else(|e| e.into_inner()))
    }

    /// 页面 `key` 变了的往 `mail` 里放（`view.changed`）；None 是关了，不再收。
    pub fn deliver(&self, key: &str, mail: Option<Arc<Mail>>) {
        let mut pages = self.inbox.pages.lock().unwrap_or_else(|e| e.into_inner());
        match mail {
            Some(mail) => pages.insert(key.to_string(), mail),
            None => pages.remove(key),
        };
    }

    /// 步骤、一次性问答 `key` 的输出交给 `said`；None 是做完了，不再收。
    pub fn listen(&self, key: &str, said: Option<super::steps::Said>) {
        let mut all = self.inbox.said.lock().unwrap_or_else(|e| e.into_inner());
        match said {
            Some(said) => all.insert(key.to_string(), said),
            None => all.remove(key),
        };
    }

    /// 停了以后取它最后说的：等读完它的输出，最多 [`LAST`]。
    pub fn last_triggers(&self) -> Vec<TriggerNews> {
        let since = Instant::now();
        while !self.inbox.ended.load(Ordering::SeqCst) && since.elapsed() < LAST {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.take_triggers()
    }

    /// 插件说过这个会话的记录变了没有（问过就清掉）。
    pub fn take_carry_lost(&self) -> HashSet<String> {
        std::mem::take(
            &mut *self
                .inbox
                .carry_lost
                .lock()
                .unwrap_or_else(|e| e.into_inner()),
        )
    }

    pub fn take_dirty(&self, session: &str) -> bool {
        (self.inbox.dirty.lock().unwrap_or_else(|e| e.into_inner())).remove(session)
    }

    pub fn touch(&self) {
        *self.used.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    }

    /// 起它以后改了、清了代理。
    pub fn dated(&self) -> bool {
        self.proxy != fr_core::proxy::followed()
    }

    /// 闲了多久；正用着的不算闲。
    pub fn idle(&self) -> Duration {
        self.rested().unwrap_or_default()
    }

    /// 上次用完有多久了；正用着的是 None。
    pub fn rested(&self) -> Option<Duration> {
        (self.working.load(Ordering::SeqCst) == 0)
            .then(|| (self.used.lock().unwrap_or_else(|e| e.into_inner())).elapsed())
    }

    /// 它回过第几次心跳。
    #[cfg(test)]
    pub fn pongs(&self) -> u64 {
        self.inbox.pongs.load(Ordering::SeqCst)
    }

    /// 发一次心跳；连着 [`MISSED`] 次没回的当它没了，返回 false。
    pub fn ping(&self) -> bool {
        let sent = self.pings.load(Ordering::SeqCst);
        if sent.saturating_sub(self.inbox.pongs.load(Ordering::SeqCst)) >= MISSED {
            crate::daemon::log(&format!(
                "Agent provider {} missed a heartbeat, terminating it",
                self.label
            ));
            self.note(|| tr("没有响应，将结束").to_string());
            return false;
        }
        let n = self.pings.fetch_add(1, Ordering::SeqCst) + 1;
        self.peer.notify("ping", json!({ "n": n }));
        true
    }

    /// 关了它的标准输入：插件读到头就自己退。
    /// kuaid 对它说的一句，进它的日志。
    pub fn note(&self, words: impl Fn() -> String) {
        self.host.trace.note(words);
    }

    #[cfg(test)]
    pub fn close(&self) {
        self.peer.close();
    }

    /// 结束它，连同它起的进程：先让它自己退，等不到就结束。
    pub fn stop(&self) {
        let quit = self.quit();
        if !self.dead.swap(true, Ordering::SeqCst) {
            let said = || {
                if quit {
                    tr("已退出")
                } else {
                    tr("已停止")
                }
            };
            self.note(|| said().to_string());
        }
        self.peer.close();
        let child = self.child.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(child) = child {
            end(&child);
        }
    }
}

fn hide(host: &Host, fields: &[form::Field], values: &form::Values) {
    for field in fields.iter().filter(|one| one.kind == form::Kind::Secret) {
        if let Some(secret) = values.get(&field.id).and_then(Value::as_str) {
            host.masks.add(secret);
        }
    }
}

/// 结束插件的进程和它起的。它起的后台服务别处正连着的留下（OpenCode 的插件会起各会话共用的那个）：
/// Linux 上这类程序自成一个会话，本来就不在这一组里。
fn end(child: &Tree) {
    #[cfg(windows)]
    child.end_with(LEAVE, |job| {
        use std::os::windows::io::AsRawHandle as _;
        crate::term::shared::end(job.as_raw_handle());
        // 紧接着多半要更新、卸载：有还没退完的，它的目录挪不动
        crate::term::shared::settle(job.as_raw_handle());
    });
    #[cfg(not(windows))]
    child.end(LEAVE);
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 插件发来的：心跳的回话、日志、进度、记录变了、触发器该运行了当场收下；它问 kuaid 的（`host.*`）
/// 另起线程答。
fn incoming(peer: &Arc<Peer>, inbox: &Inbox, host: &Arc<Host>, incoming: Incoming) {
    let (Incoming::Notify { method, params } | Incoming::Request { method, params, .. }) =
        &incoming;
    host.review(method, false, params);
    match incoming {
        Incoming::Notify { method, params } => match method.as_str() {
            "pong" => {
                if let Some(n) = params["n"].as_u64() {
                    inbox.pongs.fetch_max(n, Ordering::SeqCst);
                }
            }
            "host.log" => {
                let text = params["text"].as_str().unwrap_or_default();
                host.jot(&host.masks.text(text));
            }
            "host.progress" => {
                if let Ok(progress) = rpc::read(params) {
                    host.progress(progress);
                }
            }
            "connect.state" => {
                if let Ok(ConnectState { key, state, text }) = rpc::read(params) {
                    host.opens.state(&host.plugin, &key, state, text);
                }
            }
            // 只收开着的、发给这个插件的
            "view.changed" => {
                let key = params["key"].as_str().unwrap_or_default();
                let mail = (inbox.pages.lock().unwrap_or_else(|e| e.into_inner()))
                    .get(key)
                    .cloned();
                if let Some(mail) = mail {
                    mail.changed(params);
                }
            }
            "step.output" | "oneshot.output" => {
                let key = params["key"].as_str().unwrap_or_default();
                let said = (inbox.said.lock().unwrap_or_else(|e| e.into_inner()))
                    .get(key)
                    .cloned();
                if let Some(said) = said {
                    said(&host.masks.text(params["text"].as_str().unwrap_or_default()));
                }
            }
            "records.dirty" => {
                if let Some(session) = params["at"]["session"].as_str() {
                    (inbox.dirty.lock().unwrap_or_else(|e| e.into_inner()))
                        .insert(session.to_string());
                }
            }
            "carry.lost" => {
                if let Some(program) = params["program"].as_str() {
                    (inbox.carry_lost.lock().unwrap_or_else(|e| e.into_inner()))
                        .insert(program.to_string());
                }
            }
            "trigger.fired" | "trigger.state" => {
                let news = match method.as_str() {
                    "trigger.fired" => rpc::read(params).map(TriggerNews::Fired),
                    _ => rpc::read(params).map(TriggerNews::State),
                };
                if let Ok(news) = news {
                    (inbox.triggers.lock().unwrap_or_else(|e| e.into_inner())).push(news);
                }
            }
            _ => {}
        },
        Incoming::Request { id, method, params } if method.starts_with("host.") => {
            let peer = peer.clone();
            host.answer(method, params, move |result| peer.respond(id, result));
        }
        Incoming::Request { id, method, .. } => peer.respond(id, Err(RpcError::no_method(&method))),
    }
}

/// 把读的那一头接上：一个线程读到头为止。
fn read_from(
    peer: Arc<Peer>,
    input: impl BufRead + Send + 'static,
    inbox: Arc<Inbox>,
    host: Arc<Host>,
) {
    let spawned = std::thread::Builder::new()
        .name(format!("plugin-{}", host.plugin))
        .spawn(move || {
            let reader = peer.clone();
            let mut strays = 0;
            let on = |message| incoming(&peer, &inbox, &host, message);
            reader.read(input, on, |line| {
                strays += 1;
                let log = |text: &str| {
                    crate::daemon::log(&format!("Plugin {} {text}", host.plugin));
                };
                if line.len() >= rpc::LINE {
                    // 不读了就算断开，跟着结束它
                    log("Received a line longer than 64 MB, terminating process");
                    (host.trace).note(|| tr("发来的一行超过 64 MB，不再读取").to_string());
                } else if strays <= STRAYS {
                    let line = host.masks.text(&stray(line));
                    log(&format!("Unexpected non-message line on stdout: {line}"));
                }
            });
            inbox.ended.store(true, Ordering::SeqCst);
        });
    if let Err(err) = spawned {
        crate::daemon::log(&format!("Could not start plugin reader thread: {err}"));
    }
}

/// 往标准输出写的、不是消息的一行，写成给人看的。
pub fn stray(line: &[u8]) -> String {
    let line = whole(&line[..line.len().min(STRAY * 4)]);
    (crate::launch_env::text_of(line).chars())
        .take(STRAY)
        .collect()
}

/// 截断在半个字上的去掉那半个：不然整行都不像 UTF-8，会照系统的编码去读。
fn whole(line: &[u8]) -> &[u8] {
    match std::str::from_utf8(line) {
        Err(err) if err.error_len().is_none() => &line[..err.valid_up_to()],
        _ => line,
    }
}

/// 另装的插件照登录 shell 的 PATH 找解释器（`node`、`python`）：开机时起的常驻进程自己的 PATH 里多半
/// 没有 nvm 这类装的。
pub fn search_path() -> Option<String> {
    // 单元测试里不问登录 shell
    if cfg!(test) {
        return None;
    }
    // 集成测试里插件要找到的是替身程序，不是这台机器上装的
    #[cfg(debug_assertions)]
    if let Ok(path) = std::env::var("FR_TEST_PATH") {
        return Some(path);
    }
    let env = crate::launch_env::Env::for_command("");
    env.get("PATH").map(str::to_string)
}

/// 同 [`search_path`]，只是看看有没有时用：登录 shell 的读过一次就照那次的，不等它再读。
pub fn known_path() -> Option<String> {
    #[cfg(debug_assertions)]
    if cfg!(test) || std::env::var_os("FR_TEST_PATH").is_some() {
        return search_path();
    }
    crate::launch_env::known_path()
}

/// 作者声明会运行的程序里，`path` 上没有的。
pub fn missing(uses: Option<&Uses>, path: Option<&str>) -> Vec<String> {
    let (Some(uses), Some(path)) = (uses, path) else {
        return Vec::new();
    };
    let there = |place: &&str| match place.contains(['/', '\\']) {
        true => Path::new(place).is_file(),
        false => find_in(path, place).is_some(),
    };
    // 相对的在插件自己的目录里
    let own = |place: &&str| place.contains('/') && !place.starts_with('/') && !place.contains(':');
    (uses.programs().into_iter())
        .filter(|(_, places)| !places.iter().any(|place| own(place) || there(place)))
        .map(|(name, _)| name.to_string())
        .collect()
}

/// 命令 `name` 在 `path` 的哪个目录里。
pub fn find_in(path: &str, name: &str) -> Option<PathBuf> {
    all_in(path, name).next()
}

/// `path` 上叫 `name` 的程序，照先后。Windows 上没写扩展名的试几个。
fn all_in(path: &str, name: &str) -> impl Iterator<Item = PathBuf> {
    let tails: &[&str] = match cfg!(windows) && Path::new(name).extension().is_none() {
        true => &[".exe", ".cmd", ".bat", ".com"],
        false => &[""],
    };
    // 带目录的不是照 PATH 找的
    let path = match name.contains(['/', '\\']) {
        true => "",
        false => path,
    };
    let dirs: Vec<PathBuf> = std::env::split_paths(path).collect();
    (dirs.into_iter())
        .filter(|dir| !dir.as_os_str().is_empty())
        .flat_map(move |dir| {
            tails
                .iter()
                .map(move |tail| dir.join(format!("{name}{tail}")))
        })
        .filter(|file| file.is_file())
}

/// Python 是哪个程序：`name`（清单里写的）没有就试别的名字。Windows 上装了 Python 常常只有 `python`、`py`，
/// 叫 `python3` 的是应用商店的占位，运行它只会叫人去装。
fn python(path: &str, name: &str) -> Option<PathBuf> {
    let others: &[&str] = match cfg!(windows) {
        true => &["python3", "python", "py"],
        false => &["python3", "python"],
    };
    (std::iter::once(&name).chain(others))
        .flat_map(|name| all_in(path, name))
        .find(|exe| !cfg!(windows) || !fr_core::pwsh::is_store(exe) || runs(exe))
}

/// 商店目录里的 Python 运行得了吗：真的、占位的看文件分不出来。
fn runs(exe: &Path) -> bool {
    let mut command = Command::new(exe);
    hide_window(&mut command);
    (command.args(["-c", ""]))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// 另装的插件怎么起：照清单的 `run`，在它自己的目录里。第一个词是目录里的文件就用它，不是的照
/// PATH 找（`node`、`python3`；`start.path` 是登录 shell 里的）。告诉它自己装在哪、数据放哪、
/// `kuai` 命令在哪（`KUAI_PLUGIN_DIR`、`KUAI_PLUGIN_DATA`、`KUAI_BIN`）。
fn external(manifest: &Manifest, dir: &Path, start: &Start) -> Result<Command, RpcError> {
    let (first, rest) = (manifest.run.split_first()).ok_or_else(|| {
        RpcError::other(format!("{} 的清单没写怎么运行", manifest.name)).en(format!(
            "The manifest of {} does not say how to run it",
            manifest.name
        ))
    })?;
    let found = program(first, dir, start.path.as_deref());
    let mut command = Command::new(found.unwrap_or_else(|| first.into()));
    command.args(rest).current_dir(dir);
    if is_python(first) {
        // 编译的缓存不写进插件的目录：文件变了就要重新确认。Windows 上读写文件也用 UTF-8；写出来的马上到
        for name in ["PYTHONDONTWRITEBYTECODE", "PYTHONUTF8", "PYTHONUNBUFFERED"] {
            command.env(name, "1");
        }
    }
    command.env("KUAI_PLUGIN_DIR", dir);
    equip(&mut command, start);
    command.envs(crate::proxy::cover(Vec::new()));
    Ok(command)
}

fn is_python(name: &str) -> bool {
    matches!(name, "python3" | "python")
}

/// 清单里写的程序 `name` 在哪：插件自己的目录 `dir` 里的在前，再照 `path` 找。
fn program(name: &str, dir: &Path, path: Option<&str>) -> Option<PathBuf> {
    let inside = dir.join(name);
    if inside.is_file() {
        return Some(inside);
    }
    match is_python(name) {
        true => python(path?, name),
        false => find_in(path?, name),
    }
}

/// `dir` 里的插件要用、这台主机上找不到的程序。不知道照哪个 PATH 找的不判断。
pub fn lacks<'a>(manifest: &'a Manifest, dir: &Path) -> Option<&'a str> {
    let (first, path) = (manifest.run.first()?, search_path()?);
    program(first, dir, Some(&path)).is_none().then_some(first)
}

/// 告诉它数据放哪、`kuai` 命令在哪、照哪个 PATH 找程序。
fn equip(command: &mut Command, start: &Start) {
    // kuaid 自己就是 `kuai` 命令；测试实例的主目录在环境变量里，插件跟着带上
    if let Ok(exe) = crate::exe() {
        command.env("KUAI_BIN", exe);
    }
    if let Some(path) = &start.path {
        command.env("PATH", path);
    }
    if let Some(data) = &start.data {
        let _ = std::fs::create_dir_all(data);
        command.env("KUAI_PLUGIN_DATA", data);
    }
}

/// 照常驻进程起它的办法拼出命令（`kuai plugin check` 用）：数据放 `data`。
pub fn plugin_command(manifest: &Manifest, dir: &Path, data: PathBuf) -> Result<Command, RpcError> {
    let start = Start {
        data: Some(data),
        path: search_path(),
        ..Start::default()
    };
    let mut command = external(manifest, dir, &start)?;
    hide_window(&mut command);
    Ok(command)
}

/// Windows 上不给它新开控制台（CREATE_NO_WINDOW）：常驻进程自己没有控制台，不加就会开一个。
fn hide_window(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    #[cfg(not(windows))]
    let _ = command;
}

type Spawned = Result<(Arc<Peer>, Option<Arc<Tree>>), RpcError>;

/// 起编进来的那一家：`kuaid agent-impl <名字>`。
#[cfg(not(test))]
fn spawn_builtin(
    _agent: fn() -> Arc<dyn Agent>,
    name: &str,
    start: &Start,
    inbox: Arc<Inbox>,
    host: Arc<Host>,
) -> Spawned {
    let exe = crate::exe().map_err(|err| {
        RpcError::other(format!("找不到 kuaid 自己：{err}"))
            .en(format!("Cannot find the kuaid program: {err}"))
    })?;
    let mut command = Command::new(exe);
    command.args(["agent-impl", name]);
    equip(&mut command, start);
    // 要联网的（通知渠道）照主机设的代理走
    command.envs(fr_core::proxy::overlay(Vec::new()));
    spawn_process(command, name, inbox, host)
}

/// 起插件进程：标准输入输出接成管子，标准错误输出进日志。收发的每一行都记进它自己的那一份（[`Trace`]）。
fn spawn_process(mut command: Command, name: &str, inbox: Arc<Inbox>, host: Arc<Host>) -> Spawned {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_window(&mut command);
    let (child, pipes) = Tree::spawn(&mut command).map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound => {
            let program = Path::new(command.get_program());
            let program = program.file_name().unwrap_or_default().to_string_lossy();
            both(|| tf!("未找到 {program} 命令", program))
        }
        _ => RpcError::other(err.to_string()),
    })?;
    let (Some(stdin), Some(stdout), Some(stderr)) = (pipes.stdin, pipes.stdout, pipes.stderr)
    else {
        child.end(Duration::ZERO);
        return Err(both(|| tr("无法运行插件").to_string()));
    };
    let stdout = BufReader::new(stdout);
    let (trace, wrote) = (host.trace.clone(), host.clone());
    let peer = Peer::new(Sent::new(stdin, trace.clone()));
    let seen = Seen::new(stdout, trace.clone());
    read_from(peer.clone(), seen, inbox, host);
    let _ = std::thread::Builder::new()
        .name(format!("plugin-{name}-err"))
        .spawn(move || {
            // 不是 UTF-8 的（Windows 上它起的程序报的错）也要读完：没人读了它再写就出错
            rpc::lines(BufReader::new(stderr), STDERR, |line, cut| {
                let line = if cut { whole(line) } else { line };
                let line = wrote.masks.text(&crate::launch_env::text_of(line));
                trace.line(LogKind::Stderr, line.as_bytes(), line.len());
                wrote.jot(&line);
                true
            });
        });
    Ok((peer, Some(child)))
}

/// 测试里编进来的：在进程里起，用两根管子接上，走的还是那一套收发。
#[cfg(test)]
fn spawn_builtin(
    agent: fn() -> Arc<dyn Agent>,
    _name: &str,
    _start: &Start,
    inbox: Arc<Inbox>,
    host: Arc<Host>,
) -> Spawned {
    let pipe = || std::io::pipe().map_err(|err| RpcError::other(err.to_string()));
    let (to_plugin_read, to_plugin_write) = pipe()?;
    let (from_plugin_read, from_plugin_write) = pipe()?;
    let agent = agent();
    std::thread::spawn(move || {
        fr_plugin::serve::serve_on(agent, BufReader::new(to_plugin_read), from_plugin_write);
    });
    let peer = Peer::new(to_plugin_write);
    read_from(peer.clone(), BufReader::new(from_plugin_read), inbox, host);
    Ok((peer, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 协议文档里的时限表和代码一样() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/docs/protocol.md");
        let text = std::fs::read_to_string(file).unwrap().replace("\r\n", "\n");
        let table = text.split_once("\n## 时限\n").unwrap().1;
        let table = table.split_once("\n## ").unwrap().0;
        let mut listed = std::collections::BTreeMap::new();
        for row in table.lines().filter(|line| line.starts_with("| `")) {
            let cells: Vec<&str> = row.trim_matches('|').split(" | ").map(str::trim).collect();
            for name in cells[0].split('`').skip(1).step_by(2) {
                if fr_plugin::shape::from_kuaid(name).is_some() {
                    listed.insert(name.to_string(), cells[1].to_string());
                }
            }
        }
        for method in fr_plugin::shape::FROM_KUAID {
            let said = match limit(method.name, &Value::Null) {
                Limit::Still(span) => format!("{} 秒没报", span.as_secs()),
                // 测试时放宽了
                Limit::Total(_) if method.name == "view" => "1 秒".to_string(),
                Limit::Total(span) if span == Duration::from_secs(60) => {
                    assert!(!listed.contains_key(method.name), "{}", method.name);
                    continue;
                }
                Limit::Total(span) if span >= Duration::from_secs(300) => {
                    format!("{} 分钟", span.as_secs() / 60)
                }
                Limit::Total(span) => format!("{} 秒", span.as_secs()),
            };
            let shown = listed.get(method.name).map_or("", String::as_str);
            assert!(
                shown.starts_with(&said),
                "{}：{said}，文档写的是 {shown}",
                method.name
            );
        }
    }

    #[test]
    fn 找_python_写的名字没有就试别的() {
        let root = std::env::temp_dir().join(format!("kuaid-python-{}", std::process::id()));
        let place = |dir: &str, name: &str| {
            let dir = root.join(dir);
            std::fs::create_dir_all(&dir).unwrap();
            let file = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
            // 不是程序：运行不了
            std::fs::write(&file, "").unwrap();
            file
        };
        let path = |dirs: &[&str]| {
            let dirs = dirs.iter().map(|dir| root.join(dir));
            std::env::join_paths(dirs).unwrap().into_string().unwrap()
        };
        let (three, plain) = (place("a", "python3"), place("b", "python"));
        assert_eq!(python(&path(&["b", "a"]), "python3"), Some(three));
        assert_eq!(python(&path(&["a", "b"]), "python"), Some(plain.clone()));
        assert_eq!(python(&path(&["b"]), "python3"), Some(plain.clone()));
        assert_eq!(python(&path(&["none"]), "python3"), None);
        if cfg!(windows) {
            // 应用商店的占位运行不了：用后面真的
            place("WindowsApps", "python3");
            place("WindowsApps", "python");
            let found = python(&path(&["WindowsApps", "b"]), "python3");
            assert_eq!(found, Some(plain));
            let launcher = place("c", "py");
            let found = python(&path(&["WindowsApps", "c"]), "python3");
            assert_eq!(found, Some(launcher));
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}
