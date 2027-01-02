//! 原生会话：对话底下是终端里各家原生的界面。kuaid 经插件协议（`fr_plugin`）问各家的 agent 实现：
//! 这个终端连着哪个对话、屏幕上是什么、记录里写了什么，合成对话推给客户端。
//!
//! - [`plugins`]：有哪些 agent 实现、起进程、握手、心跳、时限
//! - [`talk`]：一个终端里的一次运行连着的对话
//!
//! 认程序、认会话、读屏、读记录；往终端里写的有发话、打断、回答、改选项（`talk/act.rs`）。「新建对话」
//! 开的终端照插件给的启动计划起程序（[`Native::plan`]），认出来以前先报「正在启动」（[`Native::expect`]）。
//! 设计见 `docs/design/native-chat/`。

mod archives;
pub mod caller;
pub mod carry;
mod catalog;
mod compare;
pub mod connects;
mod context;
#[cfg(debug_assertions)]
pub mod fake;
#[cfg(debug_assertions)]
pub mod fake_codex;
mod forges;
mod host;
mod images;
mod installed;
pub mod library;
pub mod lint;
mod mask;
mod mention;
pub mod notices;
pub mod oneshot;
pub mod open;
mod pages;
mod plugins;
mod points;
pub mod runners;
mod running;
mod safe;
mod search;
mod secrets;
mod services;
mod share;
pub mod source;
mod steps;
pub(crate) mod talk;
mod trace;
pub mod tree;
pub mod triggers;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use anyhow::Result;
use fr_core::agent::{Brief, Event, History, HistoryAsk, Info, State, Status};
use fr_core::i18n::tr;
use fr_core::offers::What;
use fr_core::program::Program;
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::tf;
use fr_plugin::manifest::Group;
use fr_plugin::proto::{
    Ctx, LaunchAsk, Plan, ReadMode, Records, RecordsAsk, RecordsState, Ref, Sessions, SessionsAsk,
};

pub use installed::{MANIFEST, read_manifest, several};
pub use library::CHANGES;
pub use oneshot::installed as has_command;
#[cfg(test)]
pub use plugins::ALSO;
use plugins::{BEAT, Plugins};
pub use plugins::{builtin_names, hosted_item, hosted_programs, provides, serve, set_machine};
use running::Running;
pub use running::{HANDSHAKE, find_in, missing, plugin_command, search_path, stray};
pub use services::forget_services;
pub use source::{is_git, split_login};
use talk::Talk;
pub use talk::plain_screen;
pub use talk::{Answered, Limited as Hit, Pending as Asked, Picks, Wanted};

use crate::kept::{Kept, Want};
use crate::out::Outbox;
use crate::term::{Procs, Registry, Session};

/// 目录装上以后的摘要：`.git` 不拷，不算。
pub fn digest(dir: &std::path::Path) -> Result<String, String> {
    tree::digest(dir, false)
}

/// 多久看一遍各个终端里在跑什么
const SCAN: Duration = Duration::from_secs(1);
/// 看插件的来源里有没有新版：常驻进程起来后过这么久看第一次，之后隔这么久
const UPDATES_FIRST: Duration = Duration::from_secs(120);
const UPDATES_EVERY: Duration = Duration::from_secs(6 * 3600);
/// 程序刚能收字，最多等这么久连上它的对话
const LINK_WAIT: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 5_000 });
/// 「新建对话」刚开的，发话时最多等程序起来这么久
const START_WAIT: Duration = match cfg!(test) {
    true => Duration::from_secs(3),
    false => Duration::from_secs(120),
};
/// 整段读一个对话时最多读这么多条
const WHOLE_ITEMS: usize = 5000;
/// 整段对话最多往回读多少页（一页 500 条）：插件写错了不会一直读下去
const PAGES: usize = 2000;
/// 拒绝以后附的话：最多等程序回到输入框这么久
const AFTER_ANSWER: Duration = Duration::from_secs(8);
/// 程序连着这么多次没找到才算退出了（进程表偶尔读不全）
const MISSES: u32 = 2;
/// 程序启动后多久以内读不到命令行，算是还没读到（见 [`loading`]）
const LOADING: Duration = Duration::from_secs(10);
/// 换成新程序前连着的对话，最多等这么久认回来
const RECALL: Duration = Duration::from_secs(20);
/// 往回翻时「第几条」从这里往下数：记录一共多少条要读到头才知道
const FAR: usize = 1_000_000_000;
/// 记着多少个没在跑的对话翻到了哪
const COVERS: usize = 64;

/// 一个没在跑的对话翻到了哪：记录的代次、最后一条是哪条，各页的「第几条」对着插件给的游标。「第几条」从
/// 最后往前数：后面又写了的，原来记的就都对不上了。
struct Cover {
    r#gen: String,
    last: String,
    pages: Vec<(usize, String)>,
}

struct Entry {
    talk: Arc<Talk>,
    missed: u32,
}

/// `talks` 里终端 `term` 连着的对话。刚结束、归档、休眠，表里还没去掉的不算（[`Talk::live`]）。
fn live(talks: &HashMap<String, Entry>, term: &str) -> Option<Arc<Talk>> {
    let talk = &talks.get(term)?.talk;
    talk.live().then(|| talk.clone())
}

/// 从「新建对话」开的终端、程序还没连上对话的那一阵：会话列表里先报「正在启动」，先来的订阅记着，
/// 认出来了交给它的 [`Talk`]。换成新程序（升级、重启）以后、认回来以前也用它（[`Native::recall`]）。
struct Pending {
    program: Program,
    /// 「新建对话」写的第一句话，记录里有它以前照排着的话报
    first: Option<String>,
    /// 第一句话由 kuaid 拿着，等程序停在输入框上再交（见 [`Talk::hold`]）；假的是写在启动的命令里了
    held: bool,
    /// 没起来：程序最后写的几行，什么都没写是空的
    failed: Option<String>,
    /// 起来了，拿着的第一句话没交成：原因（见 [`Talk::held_stuck`]）
    unsent: Option<String>,
    /// 什么时候判的没起来
    fell: Option<Instant>,
    /// 没起来的那时，人在终端里敲过几次键
    keys: u64,
    /// 点了「重新启动」「重新发送」，还没动手
    again: bool,
    /// 起了很久还没认出来，多半停在要人处理的界面上
    slow: bool,
    /// 启动的命令在等代理就绪（[`Session::awaiting`]）
    wait: Option<fr_core::proxy::Wait>,
    /// 启动时选的模型、思考深度、权限模式（见 [`Talk::launched`]）
    picks: talk::Picks,
    watchers: Vec<(u64, u64, Outbox)>,
    recalled: Option<Recalled>,
}

/// 换成新程序前连着的对话。
struct Recalled {
    /// 那时的样子：认回来以前列表照它报
    brief: Brief,
    /// 等到什么时候
    until: Instant,
    /// 连着几次没看到程序在跑
    missed: u32,
}

impl Recalled {
    /// 认回来了：记录也读过。那时还没有会话号的（刚打开、还没问过）认得出界面就算。
    fn back(&self, talk: &Talk) -> bool {
        match self.brief.session.is_empty() {
            true => talk.brief().is_some(),
            false => talk.settled(),
        }
    }

    /// 还等不等。`running`：这一次看到程序在跑。
    fn waits(&mut self, running: bool) -> bool {
        self.missed = match running {
            true => 0,
            false => self.missed + 1,
        };
        self.missed < MISSES && Instant::now() < self.until
    }
}

impl Pending {
    fn info(&self) -> Info {
        Info {
            agent: self.program,
            status: match (&self.failed, &self.unsent) {
                (Some(_), _) => Status::Failed,
                (_, Some(_)) => Status::Unsent,
                _ => Status::Starting,
            },
            error: (self.failed.clone())
                .or_else(|| self.unsent.clone())
                .unwrap_or_default(),
            model: self.picks.model.clone(),
            effort: self.picks.effort.clone(),
            mode: self.picks.mode.clone(),
            queued: self.first.iter().map(|text| images::held(text)).collect(),
            unseen: self.slow,
            wait: self.wait.clone(),
            ..Info::default()
        }
    }

    /// 来了订阅：先推一份「正在启动」（没起来的写原因），认出来了接着推它的。
    fn watch(&mut self, conn: u64, request: u64, out: Outbox) {
        let state = State {
            info: self.info(),
            ..State::default()
        };
        let snapshot = Event::Snapshot(Box::new(state.snapshot()));
        out.push(&talk::events_chunk(request, &[snapshot]), &[]);
        self.watchers.push((conn, request, out));
    }

    /// 换了状态：告诉先来的订阅。
    fn tell(&self) {
        let changed = [Event::Info(Box::new(self.info()))];
        for (_, request, out) in &self.watchers {
            out.push(&talk::events_chunk(*request, &changed), &[]);
        }
    }

    /// 不等了：还记着的订阅结束。
    fn give_up(&mut self) {
        let info = Info {
            status: Status::Stopped,
            ..self.info()
        };
        for (_, request, out) in self.watchers.drain(..) {
            out.push(
                &talk::events_chunk(request, &[Event::Info(Box::new(info.clone()))]),
                &[],
            );
            let done = fr_core::protocol::Response {
                id: request,
                result: Some(serde_json::json!({})),
                ..Default::default()
            };
            out.push(&done, &[]);
        }
    }
}

#[derive(Default)]
struct Inner {
    plugins: Arc<Plugins>,
    notices: notices::Notices,
    triggers: triggers::Triggers,
    archives: archives::Archives,
    compare: compare::Compare,
    slow: mention::Slow,
    searches: search::Searches,
    oneshots: oneshot::Oneshots,
    pages: pages::Pages,
    /// 放进运行环境里、还没收拾的
    wraps: runners::Runs,
    /// 各个终端（[`Native::start`]）：插件往里插字、问有哪些会话
    terms: std::sync::OnceLock<Registry>,
    talks: Mutex<HashMap<String, Entry>>,
    /// 等着程序起来的（[`Native::expect`]）。和 `talks` 一起拿时先拿 `talks`
    pending: Mutex<HashMap<String, Pending>>,
    /// 各终端里的程序运行过几次
    runs: Mutex<HashMap<String, u64>>,
    /// 休眠、归档的终端各翻到了哪（[`Native::page`]）
    covers: Mutex<HashMap<String, Cover>>,
    /// agent 实现答过的能选什么（[`caps_key`]）
    caps_kept: Arc<Kept<fr_core::agent::Caps>>,
    stop: AtomicBool,
}

impl Inner {
    /// 插件问 kuaid 的（`host.*`）里要会话、要通知渠道的：
    /// - `host.sessions`：这台主机上现在的会话。
    /// - `host.mcp.list`、`host.skill.list`：清单里的 MCP 服务、技能，只有名称和开关。
    /// - `host.notice`：报一件事（清单里声明过的类型），经通知渠道发出去。
    /// - `host.memory.*`：读写项目记忆，要 `[grant] memory`。
    /// - `host.share.*`：它自己的数据，各台主机共用（[`share`]）。
    fn answer(
        &self,
        plugin: &str,
        method: &str,
        params: serde_json::Value,
    ) -> Option<std::result::Result<serde_json::Value, fr_plugin::rpc::RpcError>> {
        use fr_plugin::proto::{
            HostNotice, HostNoticed, HostServers, HostSession, HostSessions, HostSkills,
        };
        use fr_plugin::rpc;
        Some(match method {
            "host.sessions" => {
                let sessions = (self.terms.get()?.sessions().into_iter())
                    .map(|info| HostSession {
                        id: info.term.clone(),
                        name: fr_core::session_name::shown(&info),
                        program: (info.talk.as_ref())
                            .map(|talk| talk.agent.id.to_string())
                            .unwrap_or_default(),
                        status: info.talk.as_ref().map(|talk| talk.status),
                        cwd: info.cwd,
                    })
                    .collect();
                rpc::result(HostSessions { sessions })
            }
            "host.mcp.list" => {
                let hub = crate::mcp::hub()?;
                rpc::result(HostServers {
                    servers: hub.told(),
                })
            }
            "host.skill.list" => {
                let lib = crate::skills::lib()?;
                rpc::result(HostSkills { skills: lib.told() })
            }
            "host.notice" => (rpc::params::<HostNotice>(params))
                .and_then(|notice| self.notices.plugin_notice(&self.plugins, plugin, &notice))
                .and_then(|heard| rpc::result(HostNoticed { heard })),
            _ if method.starts_with("host.share.") => {
                self.plugins.share.answer(plugin, method, params)
            }
            _ if method.starts_with("host.memory.") => {
                let access = self.plugins.grant(plugin).memory;
                crate::memory::here()?.plugin(plugin, access, method, params)
            }
            _ => return None,
        })
    }

    /// 会话列表里带的（[`fr_core::protocol::TermInfo::talk`]）：连着的对话；换成新程序前连着、还没认回来的
    /// 照那时的；「新建对话」刚开的是「正在启动」。
    fn brief(&self, term: &str) -> Option<Brief> {
        let waiting = {
            let pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            pending.get(term).map(|entry| match &entry.recalled {
                Some(recalled) => (true, recalled.brief.clone()),
                // 没起来的，它的对话还没从表里去掉
                None => (entry.failed.is_some(), entry.info().brief()),
            })
        };
        if let Some((true, brief)) = waiting {
            return Some(brief);
        }
        let bound = self.talk(term).and_then(|talk| talk.brief());
        bound.or(waiting.map(|(_, brief)| brief))
    }

    /// 终端 `term` 连着的对话（[`live`]）。
    fn talk(&self, term: &str) -> Option<Arc<Talk>> {
        live(&self.talks.lock().unwrap_or_else(|e| e.into_inner()), term)
    }

    /// 「新建对话」开的开始、不再等代理了：告诉来了的订阅。
    fn waits(&self, sessions: &[Arc<Session>]) {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        for session in sessions {
            let wait = session.awaiting();
            if let Some(entry) = pending.get_mut(&session.id)
                && entry.wait != wait
            {
                entry.wait = wait;
                entry.tell();
            }
        }
    }

    /// 终端 `term` 里的程序 `seen` 那时在跑、已经连上对话。在那以前判了没起来的不算：判之前要等它写的话停下来，
    /// 正好在这时起来了。不然它一直标着没起来，第一句话也不交。
    fn rose(&self, term: &str, seen: Instant) {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let entry = (pending.get_mut(term))
            .filter(|entry| entry.failed.is_some() && entry.fell.is_some_and(|at| at < seen));
        if let Some(entry) = entry {
            entry.failed = None;
            entry.tell();
        }
    }

    /// 垫着的认出来了：先来的订阅交给它，连上对话了不用再垫着；「新建对话」开的等到第一句话也交了，没起来的
    /// 还要再来。`running`：这一次看到有认得的程序在跑的终端。
    fn settle(&self, running: &HashSet<String>) {
        let talks = self.talks.lock().unwrap_or_else(|e| e.into_inner());
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        pending.retain(|term, entry| {
            let found = live(&talks, term);
            if let Some(recalled) = &mut entry.recalled {
                let back = found.as_ref().is_some_and(|talk| recalled.back(talk));
                if !back && recalled.waits(running.contains(term)) {
                    return true;
                }
            }
            let Some(talk) = found else {
                let over = entry.recalled.is_some();
                if over {
                    entry.give_up();
                }
                return !over;
            };
            for (conn, request, out) in entry.watchers.drain(..) {
                talk.watch(conn, request, &out);
                ask_caps(self, talk.clone());
            }
            entry.recalled.is_none() && (entry.held || !talk.begun())
        });
    }
}

/// 各个终端连着的对话。
#[derive(Clone, Default)]
pub struct Native(Arc<Inner>);

impl Native {
    /// 开始盯着 `terms` 里的终端：一个线程隔 [`SCAN`] 看一遍里面在跑什么，认得的 AI 程序各起一个
    /// [`Talk`]。会话列表里带上各终端连着的对话。
    pub fn start(&self, terms: &Registry) {
        let weak = Arc::downgrade(&self.0);
        terms.set_talks(Box::new(move |term| weak.upgrade()?.brief(term)));
        for (term, talk) in terms.take_recalled() {
            if let Ok(brief) = serde_json::from_value(talk) {
                self.recall(&term, brief);
            }
        }
        let _ = self.0.terms.set(terms.clone());
        let weak = Arc::downgrade(&self.0);
        (self.0.plugins).set_outside(Box::new(move |plugin, method, params| {
            weak.upgrade()?.answer(plugin, method, params)
        }));
        let (weak, terms) = (Arc::downgrade(&self.0), terms.clone());
        let spawned = std::thread::Builder::new()
            .name("native".into())
            .spawn(move || scan_loop(weak, terms));
        if let Err(err) = spawned {
            crate::daemon::log(&format!(
                "Could not start terminal monitoring thread: {err}"
            ));
        }
    }

    /// 这台主机上另有的 AI 程序（插件带来的）、哪些程序能开成对话：握手时报给各端。
    /// 说给订阅的插件：MCP 服务要登录、项目记忆改了。
    pub fn told_login(&self, id: &str, name: &str) {
        (self.0.notices).mcp_login(&self.0.plugins, id, name);
    }

    pub fn told_memory(&self, change: &crate::memory::Edited) {
        (self.0.notices).memory(&self.0.plugins, change);
    }

    pub fn plugins(&self) -> &Arc<Plugins> {
        &self.0.plugins
    }

    pub fn hosted(&self) -> fr_core::program::Hosted {
        self.0.plugins.hosted()
    }

    /// 读另装的插件和各家程序的选择（`root` 是 `~/.kuai`）。`machine` 是这台的机器标识。
    pub fn load_plugins(&self, root: std::path::PathBuf, machine: &str) {
        self.0.plugins.meet(machine);
        self.0.plugins.load(root.clone());
        self.0.archives.load(&root);
        self.0.compare.load(&root);
        self.0.oneshots.load(&root);
        (self.0.notices).start(root, machine, self.0.plugins.clone());
    }

    /// 定时任务挂着的触发器。
    pub fn triggers(&self) -> &triggers::Triggers {
        &self.0.triggers
    }

    /// 有哪些触发器（`task.triggers`）。
    pub fn trigger_kinds(&self) -> Vec<fr_core::tasks::TriggerKind> {
        self.0.plugins.triggers()
    }

    /// 任务挂的触发器对不对：有这一种、要填的填了。
    /// 和存着的 `old` 一样的不查（插件停用了的任务照样改得了别的）。
    pub fn check_on(
        &self,
        on: &fr_core::tasks::On,
        old: Option<&fr_core::tasks::On>,
    ) -> std::result::Result<(), String> {
        if old == Some(on) {
            return Ok(());
        }
        let kinds = self.0.plugins.triggers();
        let kind = (kinds.iter())
            .find(|kind| kind.plugin == on.plugin && kind.id == on.trigger)
            .ok_or_else(|| tr("没有这种触发器").to_string())?;
        fr_core::form::check(&kind.fields, &on.params)
    }

    /// 任务改了：把要盯的和交给插件的对一遍。要起插件，另起线程。
    pub fn sync_triggers(&self) {
        let inner = self.0.clone();
        let _ = std::thread::Builder::new()
            .name("triggers-sync".into())
            .spawn(move || inner.triggers.sync(&inner.plugins));
    }

    /// 发生的事和通知渠道。
    pub fn notices(&self) -> &notices::Notices {
        &self.0.notices
    }

    /// 定时任务的一次运行没跑成。
    pub fn task_failed(&self, task: fr_core::notice::TaskRef, reason: &str) {
        self.0.notices.task_failed(&self.0.plugins, task, reason);
    }

    /// 定时任务的一次运行还在等人回答，快到时限了。
    pub fn task_asks(&self, task: fr_core::notice::TaskRef, text: &str) {
        self.0.notices.task_asks(&self.0.plugins, task, text);
    }

    /// 定时任务的一次运行（含运行后的步骤）做完了、没做成。
    pub fn task_ended(
        &self,
        task: fr_core::notice::TaskRef,
        state: fr_core::tasks::RunState,
        text: &str,
    ) {
        (self.0.notices).task_ended(&self.0.plugins, task, state, text);
    }

    /// `notify.*`：有哪些通知渠道、配了哪些；加、改、删、发一条测试的。改完回新的一份。
    pub fn notify_request(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value> {
        use fr_core::notice::method as m;
        let (plugins, notices) = (&self.0.plugins, &self.0.notices);
        let id = || params["id"].as_str().unwrap_or_default().to_string();
        let done = match method {
            m::LIST => notices.ready(),
            m::SET => {
                let wanted = serde_json::from_value(params.clone())
                    .map_err(|err| ApiError::new(ErrorCode::BadRequest, err.to_string()))?;
                notices.set(plugins, wanted, fr_core::i18n::lang())
            }
            m::REMOVE => notices.remove(plugins, &id()),
            m::TEST if params.get("destination").is_some() => {
                let wanted = serde_json::from_value(params["destination"].clone())
                    .map_err(|err| ApiError::new(ErrorCode::BadRequest, err.to_string()))?;
                notices.test_draft(plugins, wanted, fr_core::i18n::lang())
            }
            m::TEST => notices.test(plugins, &id()),
            other => Err(format!("没有这个方法：{other}")),
        };
        done.map_err(|err| anyhow::Error::from(ApiError::new(ErrorCode::Failed, err)))?;
        Ok(serde_json::to_value(notices.board(plugins))?)
    }

    /// `plugin.*`：装着哪些插件、各家程序的各组由谁做；装、更新、卸、启用、停用、指定。改完回新的一份。
    pub fn plugin_request(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value> {
        use fr_core::plugins::{Named, Opener, Pick, Source};
        let plugins = &self.0.plugins;
        let bad = |err: serde_json::Error| {
            anyhow::Error::from(ApiError::new(ErrorCode::BadRequest, err.to_string()))
        };
        let failed = |err: String| anyhow::Error::from(ApiError::new(ErrorCode::Failed, err));
        let done: std::result::Result<(), String> = match method {
            "plugin.list" => Ok(()),
            "plugin.outdated" => {
                plugins.check_updates(true);
                Ok(())
            }
            fr_core::library::method::LIST => {
                let ask = serde_json::from_value(params).map_err(bad)?;
                return Ok(serde_json::to_value(plugins.shelf(&ask))?);
            }
            fr_core::library::method::SHOW => {
                let ask = serde_json::from_value(params).map_err(bad)?;
                return Ok(serde_json::to_value(plugins.intro(&ask).map_err(failed)?)?);
            }
            "plugin.add" => {
                let ask: Source = serde_json::from_value(params).map_err(bad)?;
                match ask.store.is_empty() {
                    true => plugins.add(&ask.source, ask.dev).map(drop),
                    false => plugins.add_shelved(&ask.store, &ask.source),
                }
            }
            "plugin.update" => {
                let ask: Source = serde_json::from_value(params).map_err(bad)?;
                plugins.update(&ask.name)
            }
            "plugin.remove" => {
                let ask: Named = serde_json::from_value(params).map_err(bad)?;
                plugins.remove(&ask.name, ask.data)
            }
            "plugin.enable" => {
                let ask: Named = serde_json::from_value(params).map_err(bad)?;
                plugins.enable(&ask.name, &ask.digest)
            }
            "plugin.disable" => {
                let ask: Named = serde_json::from_value(params).map_err(bad)?;
                plugins.disable(&ask.name)
            }
            fr_core::plugins::method::SPAN => {
                let ask: fr_core::plugins::Spread = serde_json::from_value(params).map_err(bad)?;
                plugins.spread(&ask.name, ask.span)
            }
            "plugin.configure" => {
                let ask: fr_core::plugins::Configure =
                    serde_json::from_value(params).map_err(bad)?;
                plugins.configure(&ask.name, &ask.values)
            }
            "plugin.pick" => {
                let ask: Pick = serde_json::from_value(params).map_err(bad)?;
                plugins.set_pick(&ask.program, &ask.group, &ask.plugin)
            }
            "plugin.opener.set" => {
                let ask: Opener = serde_json::from_value(params).map_err(bad)?;
                plugins.set_opener(&ask)
            }
            other => Err(format!("没有这个方法：{other}")),
        };
        done.map_err(failed)?;
        if method != "plugin.list" {
            self.plugins_changed();
        }
        Ok(serde_json::to_value(plugins.list())?)
    }

    /// 换了人做、改了设置：问过的「能选什么」、额度不算数了。
    pub fn plugins_changed(&self) {
        self.0.caps_kept.expire();
        crate::quota::recheck();
    }

    /// 能用的插件带来的主机来源：插件、清单里写的。
    pub fn host_sources(&self) -> Vec<(String, fr_plugin::manifest::HostsDef)> {
        self.0.plugins.host_sources()
    }

    /// `hosts.list`：请插件 `plugin` 的来源 `def` 列一遍。
    pub fn list_hosts(
        &self,
        plugin: &str,
        def: &fr_plugin::manifest::HostsDef,
        values: fr_core::form::Values,
    ) -> std::result::Result<Vec<fr_plugin::proto::ListedHost>, String> {
        let revealed = self.0.plugins.reveal(&def.fields, values);
        let done = revealed.and_then(|values| {
            let plugin = self.0.plugins.get(plugin)?;
            plugin.hide(&def.fields, &values);
            let ask = fr_plugin::proto::HostsAsk {
                hosts: def.id.clone(),
                values,
                by: Default::default(),
            };
            plugin.call::<fr_plugin::proto::HostsListed>("hosts.list", ask)
        });
        done.map(|listed| listed.hosts).map_err(|err| err.said())
    }

    /// `fs.preview`：把一个文件交给能预览它的插件转成能画的。
    pub fn preview(&self, params: serde_json::Value) -> Result<serde_json::Value> {
        use fr_core::preview::{Accept, Purpose};
        let text = |name: &str| params[name].as_str().unwrap_or_default();
        let (repo, path) = (text("repo"), text("path"));
        let purpose: Purpose =
            serde_json::from_value(params["purpose"].clone()).unwrap_or_default();
        let accept: Vec<Accept> =
            serde_json::from_value(params["accept"].clone()).unwrap_or_default();
        let missing = || ApiError::new(ErrorCode::NotFound, tr("文件不存在"));
        let confine = params["confine"] == true;
        // 压缩包里的先取出来
        let Inner {
            archives, plugins, ..
        } = &*self.0;
        if let Some(at) = archives.find(plugins, (repo, path), false, confine)? {
            let shown = archives.with_file(plugins, &at, None, |file, _| {
                self.preview_file(file, purpose, &accept)
            })?;
            return Ok(serde_json::to_value(shown.map_err(|_| missing())?)?);
        }
        let full = match confine {
            true => fr_core::files::confined(repo, path)?.ok_or_else(missing)?,
            false => fr_core::files::resolve(repo, path)?,
        };
        match full.is_file() {
            true => {
                let preview = self.preview_file(&full, purpose, &accept)?;
                Ok(serde_json::to_value(preview)?)
            }
            false => Err(missing().into()),
        }
    }

    /// `accept`：客户端另外画得了什么；给 AI 程序读的不看。
    fn preview_file(
        &self,
        full: &std::path::Path,
        purpose: fr_core::preview::Purpose,
        accept: &[fr_core::preview::Accept],
    ) -> Result<fr_core::preview::Preview> {
        use fr_core::preview::{Accept, IMAGES_MAX, Preview, Purpose};
        use fr_plugin::rpc::RpcError;
        let file = (full.file_name().and_then(|name| name.to_str())).unwrap_or_default();
        let plugins = &self.0.plugins;
        let openers = plugins.openers();
        let by = openers
            .of("preview", file)
            .ok_or_else(|| ApiError::new(ErrorCode::Unsupported, tr("没有可预览此类文件的插件")))?;
        let name = by.plugin.as_str();
        let failed = |err: RpcError| {
            crate::daemon::log(&format!(
                "Preview failed for plugin {name}: {}",
                err.log_message()
            ));
            let message = match err.code {
                RpcError::BROKEN => tr("文件已损坏或格式不符").to_string(),
                RpcError::TOO_BIG => tr("文件过大，无法预览").to_string(),
                RpcError::LOCKED => tr("文件已加密，无法预览").to_string(),
                RpcError::TIMEOUT => tr("文件过大，转换超时").to_string(),
                _ => tf!("无法预览此文件：{reason}", reason = err.said()),
            };
            ApiError::new(ErrorCode::Failed, message)
                .with_details(serde_json::json!({ "plugin": name, "reason": err.message }))
        };
        // 不认得的不往下传
        let accept: Vec<Accept> = (accept.iter().copied())
            .filter(|one| purpose == Purpose::View && *one != Accept::Unknown)
            .collect();
        let ask = fr_plugin::proto::PreviewAsk {
            path: full.to_string_lossy().into_owned(),
            limit: purpose.limit(),
            purpose,
            images: match accept.contains(&Accept::Html) {
                true => IMAGES_MAX,
                false => 0,
            },
            accept,
            by: Default::default(),
        };
        let plugin = plugins.get(name).map_err(failed)?;
        let mut preview: Preview = plugin.call("preview.open", ask).map_err(failed)?;
        preview.fit();
        if preview.is_blank() {
            let message = tr("文件中没有可显示的文字");
            return Err(ApiError::new(ErrorCode::Failed, message).into());
        }
        preview.by = by.key();
        Ok(preview)
    }

    /// `fs.*` 说的地方在压缩包里：由插件读，回结果和跟在后面的原始字节。不在的是 None，照普通文件办。
    pub fn archive_request(
        &self,
        method: &str,
        params: &serde_json::Value,
    ) -> Result<Option<(serde_json::Value, Vec<u8>)>> {
        use serde_json::{json, to_value};
        let Inner {
            archives, plugins, ..
        } = &*self.0;
        let text = |name: &str| params[name].as_str().unwrap_or_default();
        let number = |name: &str| params[name].as_u64();
        let (repo, confine) = (text("repo"), params["confine"] == true);
        let find = |path: &str| {
            let whole = method == "fs.list";
            archives.find(plugins, (repo, path), whole, confine)
        };
        let Some(at) = find(text("path"))? else {
            // 普通文件改名改进压缩包里的
            let to = match method {
                "fs.rename" => find(text("to"))?,
                _ => None,
            };
            return to.map_or(Ok(None), |at| Err(at.read_only()));
        };
        let done = |result| Ok(Some((result, Vec::new())));
        match method {
            "fs.list" => {
                let all = params["all"] == true;
                done(json!({ "items": archives.list(plugins, &at, all)? }))
            }
            "fs.stat" => done(to_value(archives.stat(plugins, &at)?)?),
            "fs.read" => {
                let part = (
                    number("offset").unwrap_or(0),
                    number("len").unwrap_or(fr_core::files::READ_MAX),
                );
                let (stat, bytes) = archives.read(plugins, &at, part, number("whole"))?;
                Ok(Some((to_value(stat)?, bytes)))
            }
            "repo.subrepos" => done(to_value(fr_core::protocol::SubRepos::default())?),
            // 剩多少空间照压缩包所在的盘
            "fs.space" => done(to_value(at.space()?)?),
            _ => Err(at.read_only()),
        }
    }

    /// `plugin.export`：一份打好的插件和它各个文件的内容。
    pub fn plugin_export(&self, params: serde_json::Value) -> Result<(serde_json::Value, Vec<u8>)> {
        let failed = |err: String| anyhow::Error::from(ApiError::new(ErrorCode::Failed, err));
        let name = params["name"].as_str().unwrap_or_default();
        let (pack, bytes) = self.0.plugins.export(name).map_err(failed)?;
        Ok((serde_json::to_value(pack)?, bytes))
    }

    /// `plugin.store.shot`：一张配图是什么，和它的内容。
    pub fn plugin_shot(&self, params: serde_json::Value) -> Result<(serde_json::Value, Vec<u8>)> {
        let ask = serde_json::from_value(params)
            .map_err(|err| ApiError::new(ErrorCode::BadRequest, err.to_string()))?;
        let failed = |err: String| anyhow::Error::from(ApiError::new(ErrorCode::Failed, err));
        let (info, bytes) = self.0.plugins.shot(&ask).map_err(failed)?;
        Ok((serde_json::to_value(info)?, bytes))
    }

    /// `plugin.import`：装一份打好的，回新的清单。
    pub fn plugin_import(
        &self,
        params: serde_json::Value,
        bytes: &[u8],
    ) -> Result<serde_json::Value> {
        let pack: fr_core::plugins::Pack = serde_json::from_value(params)
            .map_err(|err| ApiError::new(ErrorCode::BadRequest, err.to_string()))?;
        (self.0.plugins.import(&pack, bytes))
            .map_err(|err| anyhow::Error::from(ApiError::new(ErrorCode::Failed, err)))?;
        self.0.caps_kept.expire();
        Ok(serde_json::to_value(self.0.plugins.list())?)
    }

    fn talk(&self, term: &str) -> Result<Arc<Talk>> {
        match self.0.talk(term) {
            Some(talk) => Ok(talk),
            None => Err(match self.expected(term) {
                Some(false) => not_yet(),
                Some(true) => anyhow::anyhow!(tr("程序启动失败，请先重新启动。")),
                None => ApiError::not_found(tr("该终端没有关联的对话")),
            }),
        }
    }

    /// `chat.watch`（编号是终端的）：先推整份，之后推改动；这次运行结束时流结束。
    pub fn watch(&self, conn: u64, request: u64, term: &str, out: &Outbox) -> Result<()> {
        // 两份一起看：认出来交接的那一下（[`Inner::settle`]）不会哪边都没有
        let talks = self.0.talks.lock().unwrap_or_else(|e| e.into_inner());
        let mut pending = self.0.pending.lock().unwrap_or_else(|e| e.into_inner());
        let found = live(&talks, term);
        match (pending.get_mut(term), found) {
            // 换成新程序前连着的：认回来再推，先推一份空的会把各端手上的对话清掉
            (Some(entry), _) if entry.recalled.is_some() => {
                entry.watchers.push((conn, request, out.clone()));
            }
            (_, Some(talk)) => {
                drop(pending);
                drop(talks);
                talk.watch(conn, request, out);
                ask_caps(&self.0, talk);
            }
            (Some(entry), None) => entry.watch(conn, request, out.clone()),
            (None, None) => {
                return Err(ApiError::not_found(tr("该终端没有关联的对话")));
            }
        }
        Ok(())
    }

    /// `chat.watch` 带着 `sub`：看终端 `term` 里的对话派出去的那个子会话。
    pub fn watch_side(
        &self,
        conn: u64,
        request: u64,
        term: &str,
        sub: &str,
        out: &Outbox,
    ) -> Result<()> {
        self.talk(term)?.watch_side(conn, request, sub, out);
        Ok(())
    }

    pub fn unwatch(&self, conn: u64, request: Option<u64>) {
        let talks = self.0.talks.lock().unwrap_or_else(|e| e.into_inner());
        for entry in talks.values() {
            entry.talk.unwatch(conn, request);
        }
        drop(talks);
        let mut pending = self.0.pending.lock().unwrap_or_else(|e| e.into_inner());
        for entry in pending.values_mut() {
            (entry.watchers).retain(|(by, id, _)| {
                !(*by == conn && request.is_none_or(|request| request == *id))
            });
        }
    }

    /// 有没有 agent 实现能起 `program` 的会话：「新建对话」开终端跑原生的程序。
    pub fn launches(&self, program: &str) -> bool {
        (self.0.plugins.pick(program, Group::Session, None)).is_some_and(|manifest| {
            let os = fr_plugin::manifest::Os::here();
            manifest.does(Group::Session, "launch", None, os) == fr_plugin::manifest::By::Plugin
        })
    }

    /// 启动计划：在 `cwd` 里带着 `options`（模型、思考深度、模式）起 `program`，`resume` 是接着哪个对话。
    /// `command` 是预设的命令，插件照它认是哪一套配置。
    pub fn plan(
        &self,
        program: &str,
        command: &str,
        cwd: &str,
        options: std::collections::BTreeMap<String, serde_json::Value>,
        resume: Option<Ref>,
    ) -> Result<Plan> {
        let ask = LaunchAsk {
            ctx: Ctx {
                env: config_dirs(program, command),
                command: command.to_string(),
                ..ctx_of(program, cwd)
            },
            options,
            reference: resume,
            ..LaunchAsk::default()
        };
        self.ask_plan(program, &ask)
    }

    /// 照 `ask` 问 `program` 的启动计划：写了接着哪个对话的问 `resume`。
    fn ask_plan(&self, program: &str, ask: &LaunchAsk) -> Result<Plan> {
        let plugin = self.session_plugin(program)?;
        let method = match ask.reference {
            Some(_) => "resume",
            None => "launch",
        };
        plugin.call(method, ask).map_err(|err| {
            use fr_plugin::rpc::RpcError;
            let label = || Program::by_id(program).map_or(program, |found| found.label());
            // 没做这个方法的：用 Rust 写的回「不支持」
            let undone = err.is(RpcError::METHOD_NOT_FOUND) || err == RpcError::unsupported();
            match method == "resume" && undone {
                true => anyhow::anyhow!(tf!("{program} 的插件不支持继续对话", program = label())),
                false => anyhow::anyhow!(err.said()),
            }
        })
    }

    /// 终端 `term` 是「新建对话」开的、正要起 `program`：认出来以前会话列表里先报「正在启动」。`first`：写的
    /// 第一句话；`held`：由 kuaid 拿着（等程序停在输入框上再交，交完调 [`Self::held_sent`]）。
    pub fn expect(
        &self,
        term: &str,
        program: Program,
        first: Option<String>,
        held: bool,
        picks: talk::Picks,
    ) {
        let entry = Pending {
            program,
            first,
            held,
            failed: None,
            unsent: None,
            fell: None,
            keys: 0,
            again: false,
            slow: false,
            wait: None,
            picks,
            watchers: Vec::new(),
            recalled: None,
        };
        let mut pending = self.0.pending.lock().unwrap_or_else(|e| e.into_inner());
        pending.insert(term.to_string(), entry);
    }

    fn expecting<R>(&self, term: &str, then: impl FnOnce(&mut Pending) -> R) -> Option<R> {
        let mut pending = self.0.pending.lock().unwrap_or_else(|e| e.into_inner());
        pending.get_mut(term).map(then)
    }

    /// 又来一次：第一句话这次是不是 kuaid 拿着。
    pub fn retried(&self, term: &str, held: bool) {
        self.expecting(term, |entry| entry.held = held);
    }

    /// 起了很久还没认出来：各端写明要到终端处理。
    pub fn slow(&self, term: &str) {
        self.expecting(term, |entry| {
            entry.slow = true;
            entry.tell();
        });
    }

    /// 没起来，程序最后写的是 `why`：各端留在对话里，第一句话还排着，等人点「重新启动」。`keys`：这时人在终端里
    /// 敲过几次键。
    pub fn fell(&self, term: &str, why: String, keys: u64) {
        let session = self.0.terms.get().and_then(|terms| terms.get(term));
        if let Some(wrapped) = session.and_then(|session| session.wrapped()) {
            self.0.wraps.fell(&wrapped.key);
        }
        self.expecting(term, |entry| {
            (entry.failed, entry.keys) = (Some(why), keys);
            entry.fell = Some(Instant::now());
            (entry.slow, entry.wait) = (false, None);
            entry.tell();
        });
    }

    /// `chat.restart`：没起来的再来一次，第一句话没交成的再交一次，由开它的那个线程动手（[`Self::again`]）。
    /// `busy`：终端里有程序在跑。
    pub fn restart(&self, term: &str, busy: impl FnOnce() -> bool) -> Result<()> {
        let unsent = self.expecting(term, |entry| entry.unsent.is_some());
        if unsent != Some(true) && busy() {
            anyhow::bail!(ApiError::new(
                ErrorCode::Conflict,
                tr("终端中有程序正在运行，请先结束它。")
            ));
        }
        let mut left = None;
        let asked = self.expecting(term, |entry| {
            if entry.unsent.take().is_some() {
                left = entry.first.clone();
            }
            let stuck = left.is_some() || entry.failed.take().is_some();
            if stuck {
                entry.again = true;
                entry.tell();
            }
            stuck
        });
        if let (Some(first), Some(talk)) = (left, self.0.talk(term)) {
            talk.hold(first);
        }
        match asked {
            Some(true) => Ok(()),
            Some(false) => Err(not_yet()),
            None if self.bound(term) => anyhow::bail!(tr("程序正在运行")),
            None => Err(ApiError::not_found(tr("该终端没有关联的对话"))),
        }
    }

    /// 拿着的第一句话没交成（`why`）：各端写明，点「重新发送」再来（[`Self::again`]）。
    pub fn unsent(&self, term: &str, why: String) {
        self.expecting(term, |entry| {
            entry.unsent = Some(why.clone());
            entry.tell();
        });
        if let Some(talk) = self.0.talk(term) {
            talk.held_stuck(why);
        }
    }

    /// 没交成的那句话还在等人看：人没有接着说别的。没连着对话（程序退出了）是 None。
    pub fn stuck(&self, term: &str) -> Option<bool> {
        Some(self.0.talk(term)?.stuck())
    }

    /// 点了「重新启动」「重新发送」没有；只答一次。
    pub fn again(&self, term: &str) -> bool {
        (self.expecting(term, |entry| std::mem::take(&mut entry.again))).unwrap_or(false)
    }

    /// 终端 `term` 在换成新程序（升级、重启）前连着对话，那时是 `brief` 这样：认回来要几秒，这期间列表照它
    /// 报、来的订阅先等着。不然各端以为没有对话了，从对话换成终端再换回来。
    fn recall(&self, term: &str, brief: Brief) {
        let entry = Pending {
            program: brief.agent,
            first: None,
            held: false,
            failed: None,
            unsent: None,
            fell: None,
            keys: 0,
            again: false,
            slow: false,
            wait: None,
            picks: talk::Picks::default(),
            watchers: Vec::new(),
            recalled: Some(Recalled {
                brief,
                until: Instant::now() + RECALL,
                missed: 0,
            }),
        };
        let mut pending = self.0.pending.lock().unwrap_or_else(|e| e.into_inner());
        pending.insert(term.to_string(), entry);
    }

    /// 从「新建对话」开的、第一句话还没交给程序：没起来的是真。
    pub fn expected(&self, term: &str) -> Option<bool> {
        self.expecting(term, |entry| entry.failed.is_some())
    }

    /// kuaid 还替人拿着的第一句话。
    pub fn holding(&self, term: &str) -> Option<String> {
        self.expecting(term, |entry| entry.first.clone().filter(|_| entry.held))?
    }

    /// 不等了（会话结束了、取消了启动）：还记着的订阅结束，列表里不再报。
    pub fn unexpect(&self, term: &str) {
        let gone = (self.0.pending.lock().unwrap_or_else(|e| e.into_inner())).remove(term);
        if let Some(mut entry) = gone {
            entry.give_up();
        }
    }

    /// 拿着的第一句话交给程序了。
    pub fn held_sent(&self, term: &str) {
        if let Some(talk) = self.0.talk(term) {
            talk.held_sent();
        }
    }

    /// 终端 `term` 连着的对话现在的状态；没连着是 None。
    pub fn status(&self, term: &str) -> Option<Status> {
        (self.0.talk(term)?.brief()).map(|brief| brief.status)
    }

    /// 有没有插件认 `program` 的画面。
    pub fn sees(&self, program: Program) -> bool {
        (self.0.plugins.pick(program.id, Group::Screen, None)).is_some()
    }

    /// 选了权限模式 `mode` 的，要不要等 `program` 起来、核对过（[`talk::Talk::astray`]）再交第一句话：读得出、换得了的
    /// 才能核对，选最宽松的不用。
    pub fn proves(&self, program: Program, mode: &str) -> bool {
        !matches!(mode, "" | "full") && self.turns_mode(program)
    }

    /// `program` 的状态行上写着权限模式，在对话里按键能换。
    pub fn turns_mode(&self, program: Program) -> bool {
        let shown = |manifest: &fr_plugin::manifest::Manifest| {
            let os = fr_plugin::manifest::Os::here();
            (manifest.feature(Group::Screen, "option:mode", None, os))
                .is_some_and(|feature| feature.cycle.is_some())
        };
        (self.0.plugins.pick(program.id, Group::Screen, None))
            .is_some_and(|manifest| shown(&manifest))
    }

    /// 终端 `term` 的状态行上写着的权限模式（[`talk::Talk::mode`]）。
    pub fn mode(&self, term: &str) -> Option<String> {
        self.0.talk(term)?.mode()
    }

    /// 终端 `term` 连着的对话的标题；没连着、还没有的是空的。
    pub fn title(&self, term: &str) -> String {
        let brief = self.0.talk(term).and_then(|talk| talk.brief());
        brief.map(|brief| brief.title).unwrap_or_default()
    }

    /// 替人往终端里交话以前：权限比 `want` 宽松、也换不过去的是真（见 [`talk::Talk::astray`]）。`want` 等对话连上了
    /// 再问：等的这一会儿人自己换过的是 None，不用看。
    pub fn too_loose(
        &self,
        session: &Session,
        eye: Option<&mut talk::Eye>,
        want: impl FnOnce() -> Option<String>,
    ) -> bool {
        let talk = self.linked(session);
        let Some(want) = want() else {
            return false;
        };
        // 以「完全访问」启动的 Antigravity 不写在状态行上：连着的对话才知道
        match talk.and_then(|talk| talk.astray(&want)) {
            Ok(why) => why.is_some(),
            Err(_) => (eye.and_then(|eye| eye.mode(session)))
                .is_some_and(|now| fr_core::agent::looser(&now, &want)),
        }
    }

    /// 程序刚能收字，等它的对话连上，最多 [`LINK_WAIT`]。
    fn linked(&self, session: &Session) -> Result<Arc<Talk>> {
        let since = Instant::now();
        while self.status(&session.id).is_none()
            && session.is_alive()
            && since.elapsed() < LINK_WAIT
        {
            std::thread::sleep(Duration::from_millis(200));
        }
        self.talk(&session.id)
    }

    /// 看 `program` 停在什么上（画面由插件认）：等它起来、恢复好用，那时还没连着对话。没有插件认的是 None。
    pub fn eye(&self, program: Program) -> Option<talk::Eye> {
        let manifest = self.0.plugins.pick(program.id, Group::Screen, None)?;
        let plugin = self.0.plugins.get(&manifest.name).ok()?;
        Some(talk::Eye::new(plugin))
    }

    /// 同 [`Self::status`]，但不管「新建对话」的第一句话交了没有（没交时 [`Self::status`] 一直是正在启动）：
    /// 等程序停在输入框上好交给它的看这个。
    pub fn stage(&self, term: &str) -> Option<Status> {
        self.0.talk(term)?.stage()
    }

    /// 终端 `term` 里的程序答完了也还没完（[`talk::Talk::behind`]）；没连着对话的看不出，是假。
    pub fn behind(&self, term: &str) -> bool {
        self.0.talk(term).is_some_and(|talk| talk.behind())
    }

    /// 终端 `term` 里的程序停下了，派出去的子任务、放到后台的命令还在做事（[`fr_core::agent::Brief::subs`]、
    /// [`fr_core::agent::Brief::jobs`]）。不像 [`Self::behind`]，只等人来连的开发服务器不算。没连着对话的看不出，是假。
    pub fn pursuing(&self, term: &str) -> bool {
        let brief = self.0.talk(term).and_then(|talk| talk.brief());
        brief.is_some_and(|brief| brief.subs || brief.jobs)
    }

    /// 终端 `term` 的输入框里有没有没发出去的字（[`talk::Talk::draft`]）；没连着对话、认不出是 None。
    pub fn draft(&self, term: &str) -> Option<bool> {
        self.0.talk(term)?.draft()
    }

    /// 终端 `term` 里的程序答完了这一轮没有：没连着对话、还在干活、在等人的是 None。
    pub fn turned(&self, term: &str) -> Option<talk::Turned> {
        self.0.talk(term)?.turned()
    }

    /// 终端 `term` 里的程序在等人回答的事。
    pub fn pending(&self, term: &str) -> Option<talk::Pending> {
        self.0.talk(term)?.pending()
    }

    /// 见 [`Talk::guard`]。
    pub fn guard(&self, term: &str, on: bool) {
        if let Some(talk) = self.0.talk(term) {
            talk.guard(on);
        }
    }

    /// 见 [`Talk::show`]。
    pub fn show_ask(&self, term: &str, ask: &str) {
        if let Some(talk) = self.0.talk(term) {
            talk.show(ask);
        }
    }

    /// 见 [`Talk::limited`]。
    pub fn limited(&self, term: &str) -> Option<Option<talk::Limited>> {
        self.0.talk(term)?.limited()
    }

    /// 见 [`Talk::answered`]。
    pub fn answered(&self, term: &str, id: &str) -> Answered {
        (self.0.talk(term)).map_or(Answered::Working, |talk| talk.answered(id))
    }

    /// 终端 `term` 的对话里「用户的话」，旧的在前。
    pub fn said(&self, term: &str) -> Vec<String> {
        self.0
            .talk(term)
            .map(|talk| talk.said())
            .unwrap_or_default()
    }

    /// 见 [`Talk::awaits`]。
    pub fn awaits(&self, term: &str, awaits: Vec<fr_core::mail::Await>) {
        if let Some(talk) = self.0.talk(term) {
            talk.awaits(awaits);
        }
    }

    /// 见 [`Talk::rest`]。
    pub fn rest(&self, term: &str, rest: Option<fr_core::agent::Rest>) {
        if let Some(talk) = self.0.talk(term) {
            talk.rest(rest);
        }
    }

    /// 终端 `term` 里的程序用的登录，用满的那几项额度都重置是什么时候（1970 年以来的秒数）；查不到是
    /// None。会去读一次，要一会儿。
    pub fn quota_resets(&self, term: &str) -> Option<u64> {
        let talk = self.0.talk(term)?;
        crate::quota::resets(self, &talk.login, &talk.command)
    }

    /// 额度重置了：关掉程序自己开的菜单，发一句「继续」。
    pub fn go_on(&self, term: &str) -> Result<()> {
        let talk = self.talk(term)?;
        let _writing = talk.writing();
        if let Some(pending) = talk.pending()
            && let fr_core::agent::AskKind::Approve { choices, .. } = &pending.ask.kind
            && let Some(cancel) =
                (choices.iter()).find(|choice| choice.kind == fr_core::agent::ChoiceKind::Cancel)
        {
            talk.answer(&pending.ask.id, &cancel.id, "", &[])?;
        }
        let since = Instant::now();
        loop {
            match talk.send(tr("继续")) {
                Err(err) if not_ready(&err) && since.elapsed() < AFTER_ANSWER => {
                    std::thread::sleep(Duration::from_millis(300));
                }
                sent => return sent,
            }
        }
    }

    /// 终端 `term` 里的程序连上对话了。
    pub fn bound(&self, term: &str) -> bool {
        (self.0.talk(term)).is_some_and(|talk| talk.brief().is_some())
    }

    /// 终端 `term` 里的程序起来了（见 [`Talk::begun`]）。
    pub fn begun(&self, term: &str) -> bool {
        (self.0.talk(term)).is_some_and(|talk| talk.begun())
    }

    /// 有人在对话里操作（见 [`Talk::spoken`]）。
    pub fn spoken(&self, term: &str) {
        if let Some(talk) = self.0.talk(term) {
            talk.spoken();
        }
    }

    /// `chat.send`（编号是终端的）：把这句话交给终端里的程序。程序还在起的先等好（[`Self::ready`]）。
    pub fn send(
        &self,
        term: &str,
        text: &str,
        images: &[fr_core::agent::NewImage],
    ) -> Result<fr_core::agent::Sent> {
        let talk = self.talk(term)?;
        if images.is_empty()
            && let Some(asked) = talk.aside_of(text)
        {
            let aside = talk.aside(fr_core::agent::AsideAct::Ask, &asked)?;
            return Ok(fr_core::agent::Sent {
                aside,
                ..Default::default()
            });
        }
        let after = talk.last_said();
        talk.tuck_aside();
        talk.say(&self.attach(text, images)?)?;
        Ok(fr_core::agent::Sent {
            after,
            ..Default::default()
        })
    }

    /// `chat.aside`（编号是终端的），见 [`talk::Talk::aside`]。
    pub fn aside(&self, ask: &fr_core::agent::AsideAsk) -> Result<fr_core::agent::Sent> {
        Ok(fr_core::agent::Sent {
            aside: self.talk(&ask.id)?.aside(ask.act, &ask.text)?,
            ..Default::default()
        })
    }

    /// `chat.send` 带着 `sub`：把这句话交给派出去的子任务。
    pub fn send_sub(&self, send: &fr_core::agent::Send) -> Result<fr_core::agent::Sent> {
        let talk = self.talk(&send.id)?;
        talk.say_sub(&send.sub, &self.attach(&send.text, &send.images)?)?;
        Ok(fr_core::agent::Sent::default())
    }

    /// 图片存到主机上，路径接在这句话后面（程序自己去读）。
    pub fn attach(&self, text: &str, images: &[fr_core::agent::NewImage]) -> Result<String> {
        Ok(images::with_paths(text, &images::save(images)?))
    }

    /// `chat.image`（编号是终端的）：对话里用户发的一张图。`reference`：终端休眠、归档了时那个对话的
    /// 引用（运行中的不用）。
    pub fn image(
        &self,
        term: &str,
        sub: &str,
        image: &str,
        reference: impl FnOnce() -> Option<Ref>,
    ) -> Result<(String, Vec<u8>)> {
        if let Some(found) = images::dropped(image) {
            return found;
        }
        let gone = || ApiError::not_found(tr("未找到图片"));
        let running = (self.0.talk(term)).and_then(|talk| match sub.is_empty() {
            true => talk.image(image).ok(),
            false => talk.side_image(sub, image).ok(),
        });
        let found: fr_plugin::proto::ImageData = match running {
            Some(found) => found,
            None => {
                let reference = reference().ok_or_else(gone)?;
                let plugin = self.session_plugin(&reference.program)?;
                let ask = fr_plugin::proto::ImageAsk {
                    at: None,
                    reference: Some(reference),
                    sub: sub.to_string(),
                    id: image.to_string(),
                };
                plugin.call("records.image", &ask).map_err(|_| gone())?
            }
        };
        let bytes = fr_core::b64::decode(&found.data).ok_or_else(gone)?;
        Ok((found.mime, bytes))
    }

    /// 把 kuaid 拿着的第一句话交给程序：程序停在输入框上了才来调。
    pub fn hand(&self, term: &str, text: &str) -> Result<()> {
        self.talk(term)?.send(text)
    }

    /// 要往里发话的对话。「新建对话」刚开的、程序还在起（没认出来，界面还没出来，第一句话还没交）：等它，
    /// 最多 [`START_WAIT`]。
    pub fn ready(&self, term: &str) -> Result<Arc<Talk>> {
        let since = Instant::now();
        let starting = || match self.status(term) {
            Some(status) => status == Status::Starting,
            None => self.expected(term) == Some(false),
        };
        while starting() {
            if since.elapsed() >= START_WAIT {
                return Err(not_yet());
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        self.talk(term)
    }

    /// 终端 `term` 里的程序，「画面和操作」组还有没有别的插件能做。
    fn can_swap(&self, term: &str) -> bool {
        self.talk(term).is_ok_and(|talk| talk.can_swap())
    }

    /// `chat.cancel`（编号是终端的）：打断正在干的这一轮。
    pub fn interrupt(&self, term: &str) -> Result<()> {
        self.talk(term)?.interrupt()
    }

    /// `chat.cancel` 带着 `sub`：停下派出去的子任务。
    pub fn interrupt_sub(&self, term: &str, sub: &str) -> Result<()> {
        self.talk(term)?.interrupt_sub(sub)
    }

    /// `chat.context`（编号是终端的）：上下文用在了哪些地方。
    pub fn usage(&self, term: &str) -> Result<fr_core::mods::Usage> {
        self.talk(term)?.usage()
    }

    /// `chat.about`、`chat.memory`、`chat.memory.delete` 要的（编号是终端的）；在运行环境里跑的没有。
    pub fn seat(&self, term: &str) -> Result<Option<(crate::about::Seat, crate::about::Told)>> {
        Ok(self.talk(term)?.seat())
    }

    /// `chat.mcp.reconnect`（编号是终端的）：重新连接一个 MCP 服务。Claude Code 的命令；它不进对话（见
    /// Claude 插件的 `records`）。
    pub fn reconnect(&self, ask: &fr_core::about::ServerAsk) -> Result<()> {
        let talk = self.talk(&ask.id)?;
        let name = ask.name.trim();
        if talk.program.id != "claude" || name.is_empty() || name.contains(['\n', '\r']) {
            anyhow::bail!(tr("请到终端重新连接"));
        }
        talk.send(&format!("/mcp reconnect {name}"))
    }

    /// `chat.pane`（编号是终端的）：程序的 mod 开着的一个面板现在的画面。
    pub fn pane(&self, ask: &fr_core::mods::PaneAsk) -> Result<fr_core::mods::PaneView> {
        self.talk(&ask.id)?.pane(&ask.key)
    }

    /// `chat.pane.close`（编号是终端的）：关掉它。
    pub fn close_pane(&self, ask: &fr_core::mods::PaneAsk) -> Result<()> {
        self.talk(&ask.id)?.close_pane(&ask.key)
    }

    /// `chat.push`（编号是终端的）：排着队的话马上交给程序。
    pub fn push(&self, term: &str) -> Result<()> {
        self.talk(term)?.push()
    }

    /// `chat.answer`（编号是终端的）：选屏幕上那个提问的一项。
    /// `message`：拒绝时附的话。各家的做法都是拒绝以后回到输入框等人说怎么办，所以答完接着把它当
    /// 下一句话发（程序回到输入框要一会儿，等它）。
    pub fn answer(&self, answer: &fr_core::agent::Answer) -> Result<()> {
        let message = &answer.message;
        let talk = self.talk(&answer.id)?;
        let _writing = talk.writing();
        if !answer.keys.is_empty() || !answer.text.is_empty() {
            return talk.touch(&answer.ask, &answer.keys, &answer.text);
        }
        let told = talk.answer(&answer.ask, &answer.choice, message, &answer.answers)?;
        if told || message.trim().is_empty() {
            return Ok(());
        }
        let since = Instant::now();
        loop {
            match talk.send(message) {
                Err(err) if not_ready(&err) && since.elapsed() < AFTER_ANSWER => {
                    std::thread::sleep(Duration::from_millis(300));
                }
                sent => return sent,
            }
        }
    }

    /// `chat.set`（编号是终端的）：换模型、思考深度（都只管这一个会话）、权限模式、速度档。
    pub fn set(&self, set: &fr_core::agent::Set) -> Result<()> {
        let talk = self.talk(&set.id)?;
        for (id, value) in [("model", &set.model), ("effort", &set.effort)] {
            // 空的是「默认」：照程序自己的设置，不动
            if let Some(value) = value.as_ref().filter(|value| !value.is_empty()) {
                talk.set_option(id, value)?;
            }
        }
        if let Some(mode) = &set.mode {
            talk.set_mode(mode)?;
        }
        match set.tier.as_deref() {
            Some(tier) if !tier.is_empty() => talk.set_tier(tier),
            _ => Ok(()),
        }
    }

    /// `chat.history`（编号是终端的）。
    pub fn history(&self, ask: &HistoryAsk) -> Result<History> {
        let talk = self.talk(&ask.id)?;
        let page = match ask.sub.is_empty() {
            true => talk.history(ask.before, ask.limit),
            false => talk.side_history(&ask.sub, ask.before, ask.limit),
        };
        page.map_err(|err| anyhow::anyhow!(err.said()))
    }

    /// `chat.formats`：对话能导出成哪些格式。Markdown 是自己写的，别的是插件带来的。
    pub fn formats(&self) -> Vec<fr_core::export::Format> {
        use fr_core::export::Format;
        let client = caller::current().and_then(|caller| caller.client);
        let plugged = (self.0.plugins.of_kind("export"))
            .filter(|offer| client.is_none_or(|client| offer.fits(client)))
            .filter_map(|offer| match &offer.what {
                What::Export { extension } => Some(Format {
                    id: offer.key(),
                    name: offer.shown().to_string(),
                    extension: extension.clone(),
                }),
                _ => None,
            });
        std::iter::once(Format::markdown()).chain(plugged).collect()
    }

    /// 终端 `term` 连着的整段对话，和模型。
    pub fn whole(&self, term: &str) -> Result<(Vec<fr_core::agent::Item>, String)> {
        let talk = self.talk(term)?;
        // 一页页往回读到头
        let mut items: Vec<fr_core::agent::Item> = Vec::new();
        let mut before = 0;
        loop {
            let page = (talk.history(before, 500)).map_err(|err| anyhow::anyhow!(err.said()))?;
            // 插件写错了，没再往前走：当到头，这一页是重复的
            if before != 0 && page.first >= before {
                break;
            }
            let done = page.items.is_empty() || page.first == 0;
            before = page.first;
            let mut older = page.items;
            older.append(&mut items);
            items = older;
            if done {
                break;
            }
        }
        Ok((
            items,
            talk.brief().map(|brief| brief.model).unwrap_or_default(),
        ))
    }

    /// 没在跑的对话（休眠、归档的）程序存下的整段，和模型（最后一次用的）。
    pub fn whole_saved(&self, reference: Ref) -> Result<(Vec<fr_core::agent::Item>, String)> {
        self.saved(reference, usize::MAX)
    }

    /// `chat.export`：把一段对话写成 `format` 这种格式。
    pub fn export(
        &self,
        items: Vec<fr_core::agent::Item>,
        format: &str,
        meta: fr_core::export::Meta,
    ) -> Result<fr_core::export::Exported> {
        use fr_core::export::{self, Exported, MARKDOWN};
        if items.is_empty() {
            anyhow::bail!(tr("对话还没有内容"));
        }
        let format = match format {
            "" => MARKDOWN,
            format => format,
        };
        let formats = self.formats();
        let found = (formats.iter())
            .find(|one| one.id == format)
            .ok_or_else(|| ApiError::new(ErrorCode::BadRequest, tr("没有这种导出格式")))?;
        let name = export::file_name(&meta.title, &found.extension);
        if format == MARKDOWN {
            let text = export::markdown(&items, &meta);
            return Ok(Exported { name, text });
        }
        let (plugin, id) = format.split_once('/').unwrap_or_default();
        let render = fr_plugin::proto::ExportRender {
            format: id.to_string(),
            meta,
            items,
            by: Default::default(),
        };
        let failed = |err: fr_plugin::rpc::RpcError| {
            crate::daemon::log(&format!(
                "Export failed for plugin {plugin}: {}",
                err.log_message()
            ));
            let message = tf!("导出失败：{reason}", reason = err.said());
            ApiError::new(ErrorCode::Failed, message)
                .with_details(serde_json::json!({ "plugin": plugin, "reason": err.message }))
        };
        let running = self.0.plugins.get(plugin).map_err(failed)?;
        let mut done: Exported = running.call("export.render", &render).map_err(failed)?;
        // 插件起的名字只当文件名：不许带目录
        done.name = match done.name.trim() {
            "" => name,
            given => given.replace(['/', '\\'], "-"),
        };
        Ok(done)
    }

    /// `chat.caps`：这家程序能选什么。问它的 agent 实现，问到的存着（见 [`Kept`]）；不给的是 None。
    /// `command`：起它的预设命令（前面设的配置目录）。
    pub fn caps(
        &self,
        program: Program,
        command: &str,
        want: Want,
    ) -> Option<Result<fr_core::agent::CapsReply>> {
        self.ask_caps(program, command, want, false)
    }

    fn ask_caps(
        &self,
        program: Program,
        command: &str,
        want: Want,
        quiet: bool,
    ) -> Option<Result<fr_core::agent::CapsReply>> {
        if !gives_caps(&self.0.plugins, program) {
            return None;
        }
        let (plugins, ctx) = (self.0.plugins.clone(), probe_ctx(program, command));
        let ask = move || plugin_caps(&plugins, program, ctx, quiet);
        let got = (self.0.caps_kept).get(&caps_key(program, command), want, ask);
        Some(got.map(|(caps, stale)| fr_core::agent::CapsReply { caps, stale }))
    }

    /// 上次存的能选什么在 `path`。
    pub fn load_caps(&self, path: std::path::PathBuf) {
        self.0.caps_kept.load(path);
    }

    /// 能选什么问到多久了；没问过是 None。
    pub fn caps_age(&self, program: Program, command: &str) -> Option<Duration> {
        self.0.caps_kept.age(&caps_key(program, command))
    }

    /// 提前问好能选什么（[`crate::warm`]），不为它起常驻的服务。回问成了没有。
    pub fn warm(&self, program: Program, command: &str) -> bool {
        matches!(
            self.ask_caps(program, command, Want::Fresh, true),
            Some(Ok(_))
        )
    }

    /// 没选权限模式的新对话用哪种（`command` 是预设的命令）：这家能选什么问过的照问到的。
    pub fn unpicked(&self, program: Program, command: &str) -> fr_core::agent::Unpicked {
        let kept = &self.0.caps_kept;
        let modes =
            (kept.peek(&caps_key(program, command), |caps| caps.modes.clone())).unwrap_or_default();
        fr_core::agent::unpicked(program, command, &modes, talk::is_root())
    }

    /// 查一次这个登录的订阅额度（`command`：起它的预设命令）。这家的 agent 实现不查的是 None。
    pub fn quota(
        &self,
        program: Program,
        command: &str,
    ) -> Option<Result<fr_plugin::proto::QuotaRead>> {
        let plugins = &self.0.plugins;
        let manifest = plugins.pick(program.id, Group::Quota, None)?;
        let os = fr_plugin::manifest::Os::here();
        if manifest.does(Group::Quota, "quota", None, os) != fr_plugin::manifest::By::Plugin {
            return None;
        }
        let asked = (plugins.get(&manifest.name))
            .and_then(|plugin| {
                let ask = serde_json::json!({ "ctx": probe_ctx(program, command) });
                plugin.call("quota", &ask)
            })
            .map_err(|err| probe_error(&err));
        Some(asked)
    }

    /// `program` 的重置卡能不能在 Kuai 里用。
    pub fn quota_resets_by(&self, program: Program) -> bool {
        use fr_plugin::manifest::{By, Os};
        (self.0.plugins.pick(program.id, Group::Quota, None)).is_some_and(|manifest| {
            manifest.does(Group::Quota, "quota.reset", None, Os::here()) == By::Plugin
        })
    }

    /// 用掉这个登录的一张重置卡（`command`：起它的预设命令；`id`：这一次的编号，同一个编号只用掉一张）。
    pub fn quota_reset(
        &self,
        program: Program,
        command: &str,
        id: &str,
    ) -> Result<fr_core::quota::Reset> {
        let plugins = &self.0.plugins;
        let name = (plugins.pick(program.id, Group::Quota, None))
            .filter(|_| self.quota_resets_by(program))
            .map(|manifest| manifest.name.clone())
            .ok_or_else(|| anyhow::anyhow!(tr("此程序的重置卡不能在 Kuai 中使用")))?;
        let ask = fr_plugin::proto::QuotaResetAsk {
            ctx: probe_ctx(program, command),
            id: id.to_string(),
        };
        (plugins.get(&name))
            .and_then(|plugin| plugin.call("quota.reset", &serde_json::json!(ask)))
            .map_err(|err| probe_error(&err))
    }

    /// 做 `program` 这家会话组的插件（照装着的算：认不出版本当最新）。
    fn session_plugin(&self, program: &str) -> Result<Arc<Running>> {
        let name = (self.0.plugins.pick(program, Group::Session, None))
            .map(|manifest| manifest.name.clone())
            .ok_or_else(|| anyhow::anyhow!(tr("无法读取该程序的对话")))?;
        (self.0.plugins.get(&name)).map_err(|err| anyhow::anyhow!(err.said()))
    }

    /// `conversations.list`：这个目录下有过的对话（Kuai 之外开的也有），新的在前。
    pub fn conversations(&self, ask: &ConversationsAsk) -> Result<Sessions> {
        self.stored(SessionsAsk {
            ctx: ctx_of(&ask.program, &ask.cwd),
            limit: page(ask.limit, 50),
            after: ask.after.clone(),
        })
    }

    /// `session.past`：同上，目录空着的是全部目录；配置目录照会话 `ask.id` 的。没说过话的不列。
    pub fn past(&self, ask: &fr_core::talk_search::PastAsk) -> Result<fr_core::talk_search::Found> {
        use fr_core::talk_search::{Found, Talk};
        let own = (self.0.talk(&ask.id)).filter(|talk| talk.program.id == ask.program);
        let branch = (own.as_ref())
            .and_then(|talk| talk.seat())
            .map_or(String::new(), |(seat, _)| seat.branch());
        let ctx = (own.and_then(|talk| talk.config())).unwrap_or_else(|| ctx_of(&ask.program, ""));
        let listed = self.stored(SessionsAsk {
            ctx: Ctx {
                cwd: ask.cwd.clone(),
                ..ctx
            },
            limit: page(ask.limit, 50),
            after: ask.cursor.clone(),
        })?;
        let talks = (listed.sessions.into_iter())
            .filter(|one| !one.title.trim().is_empty())
            .map(|one| Talk {
                program: one.reference.program.clone(),
                conversation: one.reference.conversation.clone(),
                cwd: one.reference.origin.cwd.clone(),
                title: one.title,
                updated: one.updated,
                branch: one.branch,
                reference: serde_json::json!(one.reference),
                ..Talk::default()
            })
            .collect();
        Ok(Found {
            talks,
            cursor: listed.next,
            branch,
            ..Found::default()
        })
    }

    /// 各家在这几个目录里存着的对话（各个预设的配置都看），`since`（Unix 毫秒）以后写过的。列不出的那家跳过。
    pub fn stored_talks(
        &self,
        presets: &[fr_core::preset::Preset],
        dirs: &[String],
        since: u64,
    ) -> Vec<fr_plugin::proto::SessionEntry> {
        let mut made = Vec::new();
        for program in Program::all().filter(|program| self.reads(program.id)) {
            let mut commands: Vec<String> = (presets.iter())
                .filter(|preset| preset.program() == Some(program))
                .map(|preset| preset.run())
                .collect();
            if commands.is_empty() {
                commands.push(program.bin().to_string());
            }
            // 同一套配置的只看一遍
            let mut seen = HashSet::new();
            for command in commands {
                let env = config_dirs(program.id, &command);
                if !seen.insert(format!("{env:?}")) {
                    continue;
                }
                for dir in dirs {
                    let mut after = None;
                    for _ in 0..PAGES {
                        let ask = SessionsAsk {
                            ctx: Ctx {
                                env: env.clone(),
                                ..ctx_of(program.id, dir)
                            },
                            limit: 100,
                            after: after.take(),
                        };
                        let Ok(page) = self.stored(ask) else {
                            break;
                        };
                        let old = page.sessions.iter().any(|one| one.updated <= since);
                        let fresh = page.sessions.into_iter();
                        made.extend(fresh.filter(|one| one.updated > since));
                        after = page.next;
                        if old || after.is_none() {
                            break;
                        }
                    }
                }
            }
        }
        made
    }

    /// 存着的一个对话里 `since`（Unix 毫秒）以后人和 AI 说的话，别的不要；0 是全部。会多出前面的一段：接着哪句说的。
    pub fn talk_words(&self, reference: &Ref, since: u64) -> Result<Vec<fr_core::agent::Item>> {
        use fr_core::agent::{Body, Item};
        let page = |from| -> Result<Records> {
            let mut records = self.records(reference, "", 500, from)?;
            (records.items)
                .retain(|rec| matches!(rec.item.body, Body::User { .. } | Body::Assistant { .. }));
            Ok(records)
        };
        let seen =
            |item: &Item| matches!(item.body, Body::User { .. }) && item.at > 0 && item.at <= since;
        Ok(read_back(|all| all.iter().any(seen), page)?.0)
    }

    fn stored(&self, ask: SessionsAsk) -> Result<Sessions> {
        let plugin = self.session_plugin(&ask.ctx.program)?;
        match plugin.call("sessions.list", &ask) {
            Ok(sessions) => Ok(sessions),
            // 没做的：列不出，当没有
            Err(err) if err.missing() => Ok(Sessions::default()),
            Err(err) => Err(anyhow::anyhow!(err.said())),
        }
    }

    /// `chat.read`：只读地看一个不在 Kuai 里开着、也没归档的对话，一次一页（见 [`Native::page`]）。
    pub fn read(&self, ask: &fr_core::talk_search::ReadAsk) -> Result<History> {
        let reference: Ref = serde_json::from_value(ask.reference.clone())
            .map_err(|err| ApiError::new(ErrorCode::BadRequest, err.to_string()))?;
        let key = format!("{}/{}", reference.program, reference.conversation);
        let limit = page(ask.limit, 300);
        self.page(&key, &reference, &ask.sub, ask.before, limit)
    }

    /// 没在跑的对话（`sub`：它派出去的那个子会话）的一段记录：不带 `from` 是最近的，带着（上一段回的 `gen`、`head`）是往前翻。
    fn records(
        &self,
        reference: &Ref,
        sub: &str,
        limit: usize,
        from: Option<(String, String)>,
    ) -> Result<Records> {
        let plugin = self.session_plugin(&reference.program)?;
        let (r#gen, head) = from.unzip();
        let ask = RecordsAsk {
            at: None,
            reference: Some(reference.clone()),
            sub: sub.to_string(),
            mode: match head {
                Some(_) => ReadMode::Before,
                None => ReadMode::Open,
            },
            r#gen,
            tail: None,
            head,
            limit,
        };
        let mut records: Records =
            (plugin.call("records.read", &ask)).map_err(|err| anyhow::anyhow!(err.said()))?;
        for rec in &mut records.items {
            images::shown(&mut rec.item);
        }
        Ok(records)
    }

    /// 有没有 agent 实现读得了 `program` 这家的记录。
    pub fn reads(&self, program: &str) -> bool {
        (self.0.plugins.pick(program, Group::Session, None)).is_some_and(|manifest| {
            let os = fr_plugin::manifest::Os::here();
            manifest.does(Group::Session, "records", None, os) == fr_plugin::manifest::By::Plugin
        })
    }

    /// 没在跑的对话的引用：哪家程序、起它的命令（认配置目录）、目录、程序那边的会话号。Claude Code 的
    /// 记录文件照起它的命令去找（命令里的 `--settings` 也能换配置目录）；别的几家让 agent 实现自己照
    /// 命令前面设的配置目录和会话号找。没有 agent 实现读得了、找不到的是 None。
    pub fn reference_of(
        &self,
        program: Program,
        command: &str,
        cwd: &str,
        conversation: &str,
    ) -> Option<Ref> {
        if !self.reads(program.id) {
            return None;
        }
        if program != Program::CLAUDE {
            return self.reference(program.id, command, cwd, conversation);
        }
        let path = crate::claude_code::transcript_of(command, cwd, conversation)?;
        Some(Ref {
            program: program.id.to_string(),
            conversation: conversation.to_string(),
            origin: fr_plugin::proto::Origin {
                cwd: cwd.to_string(),
                ..Default::default()
            },
            records: serde_json::json!({ "path": path }),
        })
    }

    /// 程序那边会话 `conversation` 的整段对话（定时任务在终端里跑的一次、会话里提到的文件）：agent
    /// 实现读程序自己存的记录。太长的只给最后 [`WHOLE_ITEMS`] 条上下。
    pub fn items(
        &self,
        program: Program,
        command: &str,
        cwd: &str,
        conversation: &str,
    ) -> Result<Vec<fr_core::agent::Item>> {
        if !self.reads(program.id) {
            anyhow::bail!(tr("无法读取该程序的对话"));
        }
        let reference = (self.reference_of(program, command, cwd, conversation))
            .ok_or_else(|| ApiError::not_found(tr("未找到会话记录")))?;
        Ok(self.saved(reference, WHOLE_ITEMS)?.0)
    }

    /// 从后往前读一份存下的记录，到 `most` 条上下为止。
    fn saved(&self, reference: Ref, most: usize) -> Result<(Vec<fr_core::agent::Item>, String)> {
        let page = |from| self.records(&reference, "", 500, from);
        read_back(|all| all.len() >= most, page)
    }

    /// 终端 `term` 里在跑的那个对话的引用。没连着对话的是 None。
    pub fn term_reference(&self, term: &str) -> Option<Ref> {
        self.0.talk(term)?.reference()
    }

    /// 终端 `term` 里能接着聊的对话：哪个程序（命令名）的哪个会话（[`Talk::resumable`]）。
    pub fn term_resume(&self, term: &str) -> Option<(&'static str, String)> {
        self.0.talk(term)?.resumable()
    }

    /// 接续：这个对话的记录在哪（交给新那家的开场白里写的路径）。这家给不出的不能接续。
    pub fn handoff_path(&self, reference: &Ref) -> Result<fr_plugin::proto::HandoffPath> {
        let unable = || anyhow::anyhow!(tr("无法转交：未找到原会话的记录"));
        let plugin = self
            .session_plugin(&reference.program)
            .map_err(|_| unable())?;
        let ask = fr_plugin::proto::HandoffAsk {
            reference: reference.clone(),
        };
        let mut found: fr_plugin::proto::HandoffPath =
            plugin.call("handoff.path", &ask).map_err(|_| unable())?;
        // 配置目录是人填的，斜杠的写法和别的几段不一样：统一成系统的
        let path = std::path::Path::new(&found.path).components();
        found.path = path.collect::<std::path::PathBuf>().display().to_string();
        Ok(found)
    }

    /// 没在跑的对话的引用：让这家的 agent 实现照起它的命令（前面设的配置目录）认是哪一份配置，记录由它
    /// 照配置和会话号去找。
    pub fn reference(
        &self,
        program: &str,
        command: &str,
        cwd: &str,
        conversation: &str,
    ) -> Option<Ref> {
        let plugin = self.session_plugin(program).ok()?;
        let ctx = Ctx {
            argv: fr_core::task::argv(command),
            env: config_dirs(program, command),
            ..ctx_of(program, cwd)
        };
        let ask = fr_plugin::proto::ConfigAsk { ctx };
        let resolved = match plugin.call("config.resolve", &ask) {
            Ok(resolved) => resolved,
            // 没做的：只有一套配置，照目录和会话号找
            Err(err) if err.missing() => fr_plugin::proto::ConfigResolved {
                origin: fr_plugin::proto::Origin {
                    cwd: cwd.to_string(),
                    ..Default::default()
                },
                ..Default::default()
            },
            Err(_) => return None,
        };
        Some(Ref {
            program: program.to_string(),
            conversation: conversation.to_string(),
            origin: resolved.origin,
            records: resolved.records,
        })
    }

    /// `term.transcript`、`chat.read`：没在跑的对话（`key`：休眠、归档的终端，或者程序和会话号；`sub`：它的子会话）的一页，
    /// 沿用「第几条」翻页：`before` 为 0 是最后一页，回的 `first` 是下一次的 `before`，为 0 是到头了。条数
    /// 要读到头才知道，没到头时「第几条」从 [`FAR`] 往下数：几端各要各的条数，同一个数指的总是同一处。
    pub fn page(
        &self,
        key: &str,
        reference: &Ref,
        sub: &str,
        before: usize,
        limit: usize,
    ) -> Result<History> {
        let key = match sub {
            "" => key.to_string(),
            sub => format!("{key}#{sub}"),
        };
        let key = key.as_str();
        let covers = || self.0.covers.lock().unwrap_or_else(|e| e.into_inner());
        let limit = limit.clamp(1, 500);
        let known = match before {
            0 => None,
            before => {
                let covers = covers();
                let found = covers.get(key).and_then(|cover| {
                    let (_, head) = cover.pages.iter().find(|(number, _)| *number == before)?;
                    Some((cover.r#gen.clone(), head.clone()))
                });
                Some(found.ok_or_else(|| anyhow::anyhow!(tr("对话已更新，请重新打开")))?)
            }
        };
        let records = self.records(reference, sub, limit, known.clone())?;
        match records.state {
            RecordsState::Ok => {}
            RecordsState::Gone => return Err(ApiError::not_found(tr("未找到会话记录"))),
            _ => anyhow::bail!(tr("对话已更新，请重新打开")),
        }
        if known
            .as_ref()
            .is_some_and(|(generation, _)| *generation != records.r#gen)
        {
            anyhow::bail!(tr("对话已更新，请重新打开"));
        }
        let items: Vec<_> = records.items.into_iter().map(|rec| rec.item).collect();
        let from = if before == 0 { FAR } else { before };
        let first = match records.more_before {
            true => from.saturating_sub(items.len().max(1)),
            false => 0,
        };
        let mut covers = covers();
        if before == 0 {
            let last = (items.last()).map_or(String::new(), |item| item.id.clone());
            // 没变的留着：别的端正照着它往前翻
            let same = (covers.get(key))
                .is_some_and(|cover| cover.r#gen == records.r#gen && cover.last == last);
            if !same {
                if covers.len() >= COVERS {
                    covers.clear();
                }
                let cover = Cover {
                    r#gen: records.r#gen.clone(),
                    last,
                    pages: Vec::new(),
                };
                covers.insert(key.to_string(), cover);
            }
        }
        // 读的时候别的端重新打开过、换了一代的不记
        let cover = covers
            .get_mut(key)
            .filter(|cover| records.more_before && cover.r#gen == records.r#gen);
        if let Some(cover) = cover {
            cover.pages.retain(|(number, _)| *number != first);
            cover.pages.push((first, records.head));
        }
        Ok(History { items, first })
    }

    /// 排查用：各终端现在认成了什么。
    pub fn inspect(&self, term: Option<&str>) -> serde_json::Value {
        let talks = self.0.talks.lock().unwrap_or_else(|e| e.into_inner());
        let mut list: Vec<serde_json::Value> = (talks.values())
            .filter(|entry| term.is_none_or(|term| entry.talk.term == term))
            .map(|entry| entry.talk.inspect())
            .collect();
        list.sort_by_key(|value| value["term"].as_str().map(str::to_string));
        serde_json::Value::Array(list)
    }

    /// 录样本用：一个终端现在的一屏和对它的判断。
    pub fn sample(&self, term: &str) -> Result<serde_json::Value> {
        let talk = self.talk(term)?;
        let (screen, view) =
            (talk.sample()).ok_or_else(|| anyhow::anyhow!(tr("尚未读取到该终端的画面")))?;
        Ok(serde_json::json!({
            "program": talk.program.id,
            "inspect": talk.inspect(),
            "screen": screen,
            "view": view,
        }))
    }

    /// 常驻进程换成新程序前（升级、重启）：结束各个插件的进程并等它们退出。不等的话：Linux 上它们在换了
    /// 以后才退，新程序不认得这些子进程，留成僵尸；Windows 上卡住的、它们起的留下来，占着端口和插件的
    /// 目录。连着的对话不动，新程序用到时再起。
    pub fn stop_plugins(&self) {
        self.0.triggers.hand(self.0.plugins.stop_all());
    }

    /// 没换成：又可以起插件了。
    #[cfg(unix)]
    pub fn resume_plugins(&self) {
        self.0.plugins.reopen();
    }

    pub fn stop_all(&self) {
        self.0.stop.store(true, Ordering::SeqCst);
        self.0.notices.stop();
        let mut talks = self.0.talks.lock().unwrap_or_else(|e| e.into_inner());
        for (_, entry) in talks.drain() {
            entry.talk.end();
        }
        drop(talks);
        self.stop_plugins();
    }
}

/// `conversations.list` 的参数。
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct ConversationsAsk {
    /// 程序表里的编号
    pub program: String,
    pub cwd: String,
    #[serde(default)]
    pub limit: usize,
    #[serde(default)]
    pub after: Option<String>,
}

/// 这个错是「现在做不了」（屏幕上不是输入框、正要按键时屏幕换了）：要做的还没生效，过一会儿可以原样再试；话写进了
/// 输入框、没按回车的也是，再发时先清掉。
pub fn not_ready(err: &anyhow::Error) -> bool {
    err.downcast_ref::<talk::NotReady>().is_some()
}

/// 回给各端的错误：怪做「画面和操作」组的插件、又有别的插件能做这一组时，带上「能换」（各端给「更换提供
/// 方」，见 [`fr_core::agent::swappable`]）。
pub fn with_swap(native: &Native, term: &str, err: anyhow::Error) -> anyhow::Error {
    // 各端把话留在输入框里，占着键盘的那个框会作为提问发过去
    if err.is::<talk::glimpse::Held>() {
        return ApiError::new(ErrorCode::Conflict, format!("{err:#}"))
            .with_details(serde_json::json!({ "held": true }))
            .into();
    }
    match talk::blamed(&err) && native.can_swap(term) {
        true => ApiError::new(ErrorCode::Failed, format!("{err:#}"))
            .with_details(serde_json::json!({ "swap": true }))
            .into(),
        false => err,
    }
}

fn not_yet() -> anyhow::Error {
    anyhow::anyhow!(tr("程序正在启动。请稍后重试。"))
}

pub(crate) use images::apart;

/// 这句话附着图（见 [`Native::attach`]）。
pub fn pictured(text: &str) -> bool {
    !images::split(text).1.is_empty()
}

/// 一页最多几条：没说的是 `usual`。插件收到的一定是正数。
fn page(limit: usize, usual: usize) -> usize {
    match limit {
        0 => usual,
        limit => limit,
    }
}

/// 程序级的请求带的上下文：在这台主机上、这个目录里、用默认的配置。
fn ctx_of(program: &str, cwd: &str) -> Ctx {
    Ctx {
        os: fr_plugin::manifest::Os::here().id().into(),
        home: fr_core::dir::home(),
        cwd: cwd.to_string(),
        program: program.to_string(),
        user: fr_plugin::proto::User {
            root: talk::is_root(),
        },
        ..Ctx::default()
    }
}

/// 命令 `command` 起的程序 `program`（编号）用哪几个配置目录。
fn config_dirs(program: &str, command: &str) -> std::collections::BTreeMap<String, String> {
    (Program::by_id(program)).map_or_else(Default::default, |program| {
        crate::launch_env::config_dirs(program, command)
    })
}

/// 要起程序问的（能选什么、额度）：带上起它的预设命令 `command`（空的是程序自己的名字）、命令前面
/// 设的变量。
fn probe_ctx(program: Program, command: &str) -> Ctx {
    Ctx {
        env: config_dirs(program.id, command),
        command: command.to_string(),
        ..ctx_of(program.id, &fr_core::dir::home())
    }
}

/// 起程序问的没问成：给人看的一句。程序自己说了什么的照它说的。
fn probe_error(err: &fr_plugin::rpc::RpcError) -> anyhow::Error {
    use fr_core::i18n::Phrase;
    use fr_plugin::rpc::RpcError;
    let said = err.said();
    let phrase = match said.trim() {
        "" if err.is(RpcError::TIMEOUT) => Phrase(|| tr("程序未响应")),
        "" if err.is(RpcError::LOGIN) => Phrase(|| tr("未登录")),
        "" if err.is(RpcError::UNEXPECTED) => Phrase(|| tr("未返回额度数据")),
        "" => Phrase(|| tr("无法启动程序")),
        text => return anyhow::anyhow!("{text}"),
    };
    phrase.into()
}

fn scan_loop(inner: Weak<Inner>, terms: Registry) {
    // 头一次马上做：触发器早点交给插件盯
    let mut beat: Option<Instant> = None;
    let mut looked: Option<Instant> = None;
    // 看插件的来源里有没有新版：起来后过一阵看第一次，之后隔 [`UPDATES_EVERY`]
    let mut updates = Instant::now() + UPDATES_FIRST;
    loop {
        std::thread::sleep(SCAN);
        let Some(inner) = inner.upgrade() else {
            return;
        };
        if inner.stop.load(Ordering::SeqCst) {
            return;
        }
        if Instant::now() >= updates {
            updates = Instant::now() + UPDATES_EVERY;
            // 要联网，另起线程：不挡着认终端
            let checking = inner.clone();
            let _ = std::thread::Builder::new()
                .name("plugin-updates".into())
                .spawn(move || {
                    checking.plugins.check_updates(false);
                });
        }
        let procs = scan(&inner, &terms);
        runners::sweep(&inner, &terms, procs.as_ref());
        if let Some(procs) = &procs
            && looked.is_none_or(|at| at.elapsed() >= talk::LOOK)
        {
            looked = Some(Instant::now());
            let talks: Vec<Arc<Talk>> = {
                let talks = inner.talks.lock().unwrap_or_else(|e| e.into_inner());
                talks.values().map(|entry| entry.talk.clone()).collect()
            };
            talks.iter().for_each(|talk| talk.look_jobs(procs));
        }
        observe(&inner, &terms);
        inner.triggers.poll(&inner.plugins);
        inner.plugins.opens.revive(&inner.plugins);
        if beat.is_none_or(|at| at.elapsed() >= BEAT) {
            beat = Some(Instant::now());
            // 插件重起过、任务改了没对上的：补上。要等插件回，另起线程：不挡着认终端
            let syncing = inner.clone();
            let _ = std::thread::Builder::new()
                .name("triggers-sync".into())
                .spawn(move || syncing.triggers.recheck(&syncing.plugins));
            let used: HashSet<String> = {
                let talks = inner.talks.lock().unwrap_or_else(|e| e.into_inner());
                (talks.values())
                    .flat_map(|entry| entry.talk.plugins_used())
                    .chain(inner.triggers.used())
                    .collect()
            };
            inner.plugins.beat(&used);
            inner.archives.sweep();
            inner.compare.sweep();
        }
    }
}

/// 各个对话、会话现在的样子交给 [`notices::Notices`]：等人回答了、一轮做完了的记一件事，状态变了的交给
/// 订阅的插件。
fn observe(inner: &Arc<Inner>, terms: &Registry) {
    let talks: Vec<(String, String, Option<fr_core::agent::Brief>)> = {
        let talks = inner.talks.lock().unwrap_or_else(|e| e.into_inner());
        (talks.iter())
            .map(|(term, entry)| {
                let program = entry.talk.program.id.to_string();
                (term.clone(), program, entry.talk.brief())
            })
            .collect()
    };
    let describe = |term: &str| {
        let found = terms.sessions().into_iter().find(|info| info.term == term);
        found.map_or_else(notices::Described::default, |info| notices::Described {
            program: fr_core::session_state::program_in(&info),
            name: info.label,
            key: info.key,
            cwd: info.cwd,
            reply: info.reply,
        })
    };
    let told = terms.told();
    (inner.notices).observe(&inner.plugins, &talks, &told, &describe);
    (inner.notices).sessions(&inner.plugins, || terms.sessions());
    let opened = |term: &str| {
        let all = terms.all();
        (all.iter().find(|one| one.id == term)).map_or(0, |one| one.created_at())
    };
    (inner.notices).starts(&inner.plugins, || terms.sessions(), opened);
}

/// 看一遍各个终端：里面起了认得的 AI 程序的开一个 [`Talk`]，程序退出、换了一个进程的结束原来的。回这次看的进程
/// 表，没有终端的没看。
fn scan(inner: &Arc<Inner>, terms: &Registry) -> Option<Procs> {
    let sessions = terms.all();
    // 没有终端时不拍进程表
    if sessions.is_empty()
        && inner
            .talks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    {
        return None;
    }
    inner.waits(&sessions);
    let seen = Instant::now();
    let procs = Procs::take();
    let mut found: HashMap<String, (Arc<Session>, Found)> = HashMap::new();
    for session in sessions {
        if let Some(one) = detect(inner, &session, &procs) {
            found.insert(session.id.clone(), (session, one));
        }
    }
    let running: HashSet<String> = found.keys().cloned().collect();
    let mut talks = inner.talks.lock().unwrap_or_else(|e| e.into_inner());
    talks.retain(|term, entry| {
        let same = (found.get(term))
            .is_some_and(|(_, one)| one.program == entry.talk.program && one.pid == entry.talk.pid);
        match same {
            true => entry.missed = 0,
            false => entry.missed += 1,
        }
        // 换了一个进程的马上结束原来的；找不到的多看一次
        let gone = !same && (found.contains_key(term) || entry.missed >= MISSES);
        if gone {
            // 「新建对话」开的，没起来就退出了：订阅还给垫着的，各端留在对话里
            let mut pending = inner.pending.lock().unwrap_or_else(|e| e.into_inner());
            // 再起的是人自己起的，和启动时选的权限模式没关系
            if !pending.contains_key(term)
                && let Some(session) = entry.talk.session()
            {
                session.prove("");
            }
            let begun = pending
                .get_mut(term)
                .filter(|entry| entry.recalled.is_none());
            if let Some(begun) = begun {
                for (conn, request, out) in entry.talk.leave() {
                    begun.watch(conn, request, out);
                }
            }
            entry.talk.end();
        }
        !gone
    });
    for (term, (session, one)) in found {
        if talks.contains_key(&term) {
            inner.rose(&term, seen);
            continue;
        }
        let run = {
            let mut runs = inner.runs.lock().unwrap_or_else(|e| e.into_inner());
            let run = runs.entry(term.clone()).or_insert(0);
            *run += 1;
            *run
        };
        let talk = Talk::new(&session, one, run, inner.plugins.clone());
        // 「新建对话」开的：启动时选的先照着显示，第一句话接着报
        let begun = {
            let mut pending = inner.pending.lock().unwrap_or_else(|e| e.into_inner());
            (pending
                .get_mut(&term)
                .filter(|entry| entry.recalled.is_none()))
            .map(|entry| {
                // 没起来，人自己在终端里起来的：第一句话没有写在命令里。没人敲过键的，是 kuaid 输入的那一行
                // 这时才运行（shell 的启动脚本跑得慢）
                if entry.failed.take().is_some() && session.keystrokes() != entry.keys {
                    entry.held = entry.first.is_some();
                }
                let first = entry.first.clone();
                (first, entry.held, entry.unsent.clone(), entry.picks.clone())
            })
        };
        if let Some((first, held, unsent, picks)) = begun {
            talk.launched(picks);
            if let Some(first) = first {
                talk.hold(first);
                match unsent {
                    Some(why) => talk.held_stuck(why),
                    // 写在启动的命令里的，程序一起来就收到了
                    None if !held => talk.held_sent(),
                    None => {}
                }
            }
        }
        let worker = talk.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("talk-{term}"))
            .spawn(move || worker.run());
        match spawned {
            Ok(_) => {
                talks.insert(term, Entry { talk, missed: 0 });
            }
            Err(err) => crate::daemon::log(&format!(
                "Could not start thread for terminal {term}: {err}"
            )),
        }
    }
    drop(talks);
    inner.settle(&running);
    Some(procs)
}

/// 这家的 agent 实现给不给「能选什么」。
fn gives_caps(plugins: &Plugins, program: Program) -> bool {
    (plugins.pick(program.id, Group::Session, None)).is_some_and(|manifest| {
        let os = fr_plugin::manifest::Os::here();
        manifest.does(Group::Session, "caps", None, os) == fr_plugin::manifest::By::Plugin
    })
}

/// 能选什么照哪家程序、起它的哪条命令存。
fn caps_key(program: Program, command: &str) -> String {
    format!("{}\n{}", program.id, command.trim())
}

/// 问 agent 实现这家程序能选什么。`ctx`：见 [`probe_ctx`]；`quiet`：见 [`fr_plugin::proto::CapsQuery`]。
fn plugin_caps(
    plugins: &Plugins,
    program: Program,
    ctx: Ctx,
    quiet: bool,
) -> Result<fr_core::agent::Caps> {
    let name = (plugins.pick(program.id, Group::Session, None))
        .map(|manifest| manifest.name.clone())
        .ok_or_else(|| anyhow::anyhow!(tr("无法读取该程序的对话")))?;
    let plugin = plugins
        .get(&name)
        .map_err(|err| anyhow::anyhow!(err.said()))?;
    let command = ctx.command.clone();
    let ask = fr_plugin::proto::CapsQuery { ctx, quiet };
    let mut caps: fr_core::agent::Caps =
        (plugin.call("caps", &ask)).map_err(|err| probe_error(&err))?;
    caps.settle_mode(program, &command);
    Ok(caps)
}

/// 头一次有人看这个对话：问这家程序能选什么（要启动程序问，另起线程）。
fn ask_caps(inner: &Inner, talk: Arc<Talk>) {
    if !talk.wants_caps() {
        return;
    }
    let (plugins, kept) = (inner.plugins.clone(), inner.caps_kept.clone());
    let asked = std::thread::Builder::new()
        .name("talk-caps".into())
        .spawn(move || {
            #[cfg(debug_assertions)]
            if talk.fake() {
                return talk.set_caps(fake::caps());
            }
            // 这家的 agent 实现不给的就没有
            if !gives_caps(&plugins, talk.program) {
                return;
            }
            let ctx = talk.probed();
            // 先照存着的列出来：问它要几秒，这个会话的目录里另有的命令、技能问到了再换
            if let Some(caps) = kept.peek(&caps_key(talk.program, &ctx.command), Clone::clone) {
                talk.set_caps(caps);
            }
            match plugin_caps(&plugins, talk.program, ctx, false) {
                Ok(caps) => talk.set_caps(caps),
                Err(err) => crate::daemon::log(&format!(
                    "Could not list available models for {}: {err:#}",
                    talk.program.id
                )),
            }
        });
    if let Err(err) = asked {
        crate::daemon::log(&format!("Could not start model query thread: {err}"));
    }
}

/// 这个终端里在跑哪家认得的 AI 程序、是哪个进程（它自己的那个，不是 shell 和包装脚本）。SSH 会话、
/// 休眠的、结束了的不看。
fn detect(inner: &Inner, session: &Session, procs: &Procs) -> Option<Found> {
    if session.ssh.is_some() || session.asleep().is_some() {
        return None;
    }
    // 在运行环境里：看得到的只有包好的那条命令
    if let Some((pid, wrapped)) = session.inside(procs) {
        return Some(Found {
            program: Program::by_bin(&wrapped.program)
                .filter(|program| inner.plugins.knows(program.id))?,
            pid,
            argv: wrapped.argv.clone(),
            wrapped: Some(wrapped),
        });
    }
    let shell = session.shell_pid()?;
    let names = session.running(procs);
    let program = Program::of_names(names.iter().map(String::as_str))?;
    if !inner.plugins.knows(program.id) {
        return None;
    }
    let pid = crate::term::find_program(procs, shell, program)?;
    let argv = crate::term::process_args(pid);
    if argv.is_empty() && loading(crate::term::process_started(pid), fr_core::store::now_ms()) {
        return None;
    }
    Some(Found {
        program,
        pid,
        argv,
        wrapped: None,
    })
}

/// 读不到命令行的程序是不是才启动（`started`，毫秒）：Linux 上刚换成它的那一下，名字已经是它的，命令行还是空的，
/// 过一会儿再看。一直读不到的（没有权限）照样认。
fn loading(started: Option<u64>, now: u64) -> bool {
    started.is_some_and(|started| now.saturating_sub(started) < LOADING.as_millis() as u64)
}

/// 终端里在跑的程序（[`detect`]）。
struct Found {
    program: Program,
    /// 它的进程；在运行环境里的是包好的那条命令
    pid: u32,
    argv: Vec<String>,
    wrapped: Option<runners::Wrapped>,
}

/// 从后往前一页页读一份记录，到 `enough`（已经读到的）为止，和模型（最后用的那个）。`page`：读某处以前的一页。
fn read_back(
    enough: impl Fn(&[fr_core::agent::Item]) -> bool,
    page: impl Fn(Option<(String, String)>) -> Result<Records>,
) -> Result<(Vec<fr_core::agent::Item>, String)> {
    let mut from = None;
    let mut all: Vec<fr_core::agent::Item> = Vec::new();
    let mut model = None;
    let mut seen = HashSet::new();
    loop {
        let records = page(from)?;
        match records.state {
            RecordsState::Ok => {}
            RecordsState::Gone => return Err(ApiError::not_found(tr("未找到会话记录"))),
            _ => anyhow::bail!(tr("对话已更新，请重新打开")),
        }
        // 第一次读的是最后一页：模型是最后用的那个
        model = model.or_else(|| records.info.and_then(|info| info.model));
        // 插件写错了，一直说前面还有：读过的那一页又来了，当到头
        if !seen.insert(records.head.clone()) {
            return Ok((all, model.unwrap_or_default()));
        }
        let mut older: Vec<_> = records.items.into_iter().map(|rec| rec.item).collect();
        older.append(&mut all);
        all = older;
        if !records.more_before || enough(&all) || seen.len() >= PAGES {
            return Ok((all, model.unwrap_or_default()));
        }
        from = Some((records.r#gen, records.head));
    }
}

#[cfg(test)]
mod tests;
