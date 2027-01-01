//! 发生的事（[`fr_core::notice`]）：会话等人回答、一轮做完、定时任务跑完或没跑成。记下来，经配好的
//! 通知渠道发到外面，也交给订阅了的插件。没人连着时照发。
//!
//! - 有哪几类：内置的四类，和插件声明的（`[[notice]]`，插件用 `host.notice` 报）。
//! - 从哪知道：盯终端的线程每看一遍，把各个对话现在的样子交过来（[`Notices::observe`]），这里和上一次
//!   比；定时任务没跑成的由它自己报（[`Notices::task_failed`]）。
//! - 会话的状态（[`SESSION`]）只给订阅的插件，是状态、不是发生的事：不攒着，交的时候照现在的给，没收到的
//!   同一个会话只有最新一条。插件每次起来先给一遍现有的（[`Notices::sessions`]）。
//! - 只给订阅的插件的另外几类（[`fr_core::notice::TOLD`]）：会话里起了 AI 程序、项目记忆改了、MCP 服务要登录。
//! - 发：各个去处（渠道、订阅的插件）各排各的，一处卡住不耽误别处。渠道没发出去的隔一阵再试两次；
//!   订阅的插件没收下的攒着（每家最多 [`PENDING`] 件），下次有事、隔一阵再交。
//! - 存：`~/.kuai/notify.json`，密码类的另存（[`super::safe`]）。没发完的也在里面，重启后接着发；编号
//!   接着往下编，重启不重复。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use fr_core::agent::{AskBrief, AskKind, Brief, Status};
use fr_core::agent_view::Ctx;
use fr_core::form;
use fr_core::i18n::{Lang, scoped, tr};
use fr_core::notice::{
    Board, Destination, Kind, LOGIN, MEMORY, Notice, SESSION, START, SessionRef, TaskRef,
};
use fr_core::protocol::TermInfo;
use fr_core::session_state::{Doing, doing, program_in};
use fr_core::tasks::RunState;
use fr_core::term_status::{self, Record};
use fr_core::tf;
use fr_plugin::proto::{EventsPush, HostNotice, NotifySend};
use fr_plugin::rpc::RpcError;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::host::{TEXT, TITLE, plain};
use super::plugins::Plugins;
use crate::private::Stored;

mod sync;

const FILE: &str = "notify.json";
/// 一轮至少做了这么久，做完才算一件事（一问一答的不报）
const DONE_MIN: Duration = Duration::from_secs(20);
/// 起来后这么久以内头一次看到的提问不报：是重启前就挂着的
const SETTLE: Duration = Duration::from_secs(30);
/// 渠道没发出去：隔这么久再试，试完为止
const RETRY: [Duration; 2] = [Duration::from_secs(10), Duration::from_secs(60)];
/// 一个渠道最多排着这么多件（多了丢最早的）
const UNSENT: usize = 50;
/// 过了这么久还没发出去的不发了（毫秒）：电脑睡了一夜，醒来再发没有意义
const STALE: u64 = 3600 * 1000;
/// 给订阅的插件攒着的，每家最多这么多件（多了丢最早的）
const PENDING: usize = 200;
/// 订阅的插件没收下的，隔这么久再交
const AGAIN: Duration = Duration::from_secs(300);
/// 插件报同一类事（`host.notice`）至少隔这么久
const PLUGIN_GAP: Duration = Duration::from_secs(2);

/// 存盘的。
#[derive(Default, Clone, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    seq: u64,
    /// 值里没有密码类的（见 [`whole`]）
    #[serde(default)]
    destinations: Vec<Destination>,
    /// 去处的编号 → 存的时候填了哪几格密码：后来找不到了的是丢了，不是用户清掉的。以前存的没有
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    filled: BTreeMap<String, BTreeSet<String>>,
    /// 还没发出去的
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    unsent: Vec<Unsent>,
    /// 订阅的插件还没收下的
    #[serde(default)]
    pending: BTreeMap<String, Vec<Notice>>,
}

/// 一个对话上一次看到的样子。
#[derive(Default)]
struct Seen {
    /// 这一轮从什么时候干起的
    running: Option<Instant>,
    /// 报过的那一问
    ask: String,
}

/// 要发的一件：中文的一份，和英文的两行。
#[derive(Clone, Serialize, Deserialize)]
struct Job {
    notice: Notice,
    en: (String, String),
}

/// 一件事里，一个渠道还没发出去的那份。
#[derive(Clone, Serialize, Deserialize)]
struct Unsent {
    /// 去处的编号
    to: String,
    job: Job,
    /// 试过几次
    #[serde(default)]
    tries: usize,
}

impl Unsent {
    fn same(&self, other: &Unsent) -> bool {
        self.to == other.to && self.job.notice.seq == other.job.notice.seq
    }
}

/// 发给谁。
#[derive(Clone, PartialEq, Eq, Hash)]
enum To {
    /// 渠道：去处的编号
    Channel(String),
    /// 订阅了的插件
    Plugin(String),
}

/// 到时候了的一份。
enum Due {
    Send(Unsent),
    Push(String),
}

/// 会话状态的订阅：各个会话最近一次变成了哪样（`seq` 是第几件），和各个插件知道到第几件。
#[derive(Default)]
struct Sessions {
    now: BTreeMap<String, Notice>,
    told: HashMap<String, Told>,
}

/// 一个订阅的插件知道到哪了。
#[derive(Default)]
struct Told {
    /// 告诉的是哪一个进程（[`Running`] 的 `instance`）：换了一个要从头给
    to: Option<u64>,
    seq: u64,
}

impl Sessions {
    /// 看了一遍，现在有这些会话。变了的编号接着 `seq`，回有没有变。
    /// `host` 是这台电脑叫什么。
    fn look(&mut self, list: &[TermInfo], host: &str, seq: &mut u64) -> bool {
        let before = *seq;
        let mut stamp = || {
            *seq += 1;
            (*seq, now_ms())
        };
        let mut open = HashSet::new();
        for info in list {
            open.insert(info.term.as_str());
            let state = doing(info);
            let session = SessionRef {
                id: info.term.clone(),
                name: fr_core::session_name::shown(info),
                program: program_in(info),
                cwd: info.cwd.clone(),
            };
            let same = |one: &&mut Notice| {
                let was = one.session.as_ref().map(|session| &session.program);
                // 退出时程序也没了，不另算一次
                one.state == Some(state)
                    && (state == Doing::Closed || was == Some(&session.program))
            };
            if let Some(one) = self.now.get_mut(&info.term).filter(same) {
                // 改了名字的不另报，下次变的时候带上
                one.session = Some(session);
                continue;
            }
            if state == Doing::Closed && !self.now.contains_key(&info.term) {
                continue;
            }
            let (seq, at) = stamp();
            let one = Notice {
                seq,
                kind: SESSION.to_string(),
                at,
                host: host.to_string(),
                session: Some(session),
                state: Some(state),
                ..Notice::default()
            };
            self.now.insert(info.term.clone(), one);
        }
        for (_, one) in (self.now.iter_mut()).filter(|(term, _)| !open.contains(term.as_str())) {
            if one.state != Some(Doing::Closed) {
                one.state = Some(Doing::Closed);
                (one.seq, one.at) = stamp();
            }
        }
        before != *seq
    }

    /// 最近变的是第几件。
    fn last(&self) -> u64 {
        (self.now.values()).map(|one| one.seq).max().unwrap_or(0)
    }

    /// 要给 `name` 的：它知道的以后变了的；`fresh`：刚起来的，给开着的每一个。
    fn owed(&self, name: &str, fresh: bool) -> Vec<Notice> {
        let Some(told) = self.told.get(name) else {
            return Vec::new();
        };
        (self.now.values())
            .filter(|one| match fresh {
                true => one.state != Some(Doing::Closed),
                false => one.seq > told.seq,
            })
            .map(|one| Notice {
                first: fresh,
                ..one.clone()
            })
            .collect()
    }

    /// 都知道已经结束了的不用再记。一直不收的插件不拖着：只留最近的 [`PENDING`] 个。
    fn tidy(&mut self) {
        let known = self.told.values().map(|one| one.seq).min().unwrap_or(0);
        let mut closed: Vec<u64> = (self.now.values())
            .filter(|one| one.state == Some(Doing::Closed))
            .map(|one| one.seq)
            .collect();
        closed.sort_unstable();
        let old = (closed.len().checked_sub(PENDING + 1)).map_or(0, |at| closed[at]);
        self.now
            .retain(|_, one| one.state != Some(Doing::Closed) || one.seq > known.max(old));
    }
}

/// 2.24 里「插件的消息」是一类，现在各插件的各类分开勾：换成现在有的各类。
fn every_plugin(state: &mut State, plugins: &Plugins) {
    const OLD: &str = "plugin";
    let old = |one: &Destination| one.kinds.iter().any(|kind| kind == OLD);
    if !state.file.get().destinations.iter().any(old) {
        return;
    }
    let now: Vec<String> = (plugins.notice_kinds().into_iter())
        .filter(|kind| !kind.plugin.is_empty())
        .map(|kind| kind.id)
        .collect();
    state.file.apply(|kept| {
        for one in kept.destinations.iter_mut().filter(|one| old(one)) {
            one.kinds.retain(|kind| kind != OLD && !now.contains(kind));
            one.kinds.extend(now.iter().cloned());
        }
    });
}

#[derive(Default)]
struct State {
    file: Stored<Kept>,
    sessions: Sessions,
    /// 各个会话里现在是哪家程序（[`Notices::starts`]）；没人订阅的是 None
    started: Option<BTreeMap<String, String>>,
    /// 正在发的：一处同时只发一份
    busy: HashSet<To>,
    /// 没发出去的什么时候再试：发给谁、哪一件（交给插件的是攒着的一起交，写 0）
    later: HashMap<(To, u64), Instant>,
}

impl State {
    /// 到时候了的，和离下一份还有多久。
    fn due(&mut self) -> (Vec<(To, u64, Due)>, Duration) {
        let State {
            file,
            sessions,
            busy,
            later,
            ..
        } = self;
        let kept = file.get();
        let sends = (kept.unsent.iter()).map(|one| {
            let to = To::Channel(one.to.clone());
            (to, one.job.notice.seq, Due::Send(one.clone()))
        });
        let last = sessions.last();
        let waiting: BTreeSet<&String> = (kept.pending.iter())
            .filter(|(_, events)| !events.is_empty())
            .map(|(name, _)| name)
            .chain(
                (sessions.told.iter()).filter_map(|(name, one)| (one.seq < last).then_some(name)),
            )
            .collect();
        let pushes = (waiting.into_iter())
            .map(|name| (To::Plugin(name.clone()), 0, Due::Push(name.clone())));
        let now = Instant::now();
        let mut wait = Duration::from_secs(3600);
        let mut due = Vec::new();
        for (to, seq, one) in sends.chain(pushes) {
            if busy.contains(&to) {
                continue;
            }
            match later.get(&(to.clone(), seq)) {
                Some(at) if *at > now => wait = wait.min(*at - now),
                _ => {
                    busy.insert(to.clone());
                    due.push((to, seq, one));
                }
            }
        }
        (due, wait)
    }
}

/// 正在往一处发：丢掉时放开它，叫醒排着的。
struct Sending {
    notices: Notices,
    to: To,
}

impl Drop for Sending {
    fn drop(&mut self) {
        self.notices.state().busy.remove(&self.to);
        self.notices.0.wake.notify_all();
    }
}

/// 这台电脑叫什么。
pub type HostName = Box<dyn Fn() -> String + Send + Sync>;

/// 按终端找它是哪个定时任务的哪次运行；`true`：答完了不用在这里报，后面还有步骤，做完由定时任务报
/// （[`Notices::task_ended`]）。
pub type TaskOf = Box<dyn Fn(&str) -> Option<(TaskRef, crate::tasks::Quiet)> + Send + Sync>;

/// 看出来的一件事。
enum Fired {
    /// 连着的对话等人回答
    Ask(AskBrief),
    /// 连着的对话一轮做完了；没起来的 `failed`
    Done { failed: bool },
    /// 没连着对话的程序自己往终端报的：等人、做完、出错
    Told(Record),
}

/// 一个会话给人看的几样（要发的时候才问）。
#[derive(Default)]
pub struct Described {
    /// 列表里写的名字；空着是还没有名字（照 `key` 写「终端 N」）
    pub name: String,
    pub key: String,
    pub cwd: String,
    /// 最后一段回复的头一行
    pub reply: String,
    /// 里面的 AI 程序；没有是空的
    pub program: String,
}

struct Inner {
    state: Mutex<State>,
    /// 各个去处最近一次没发出去的原因
    errors: Mutex<HashMap<String, RpcError>>,
    seen: Mutex<HashMap<String, Seen>>,
    wake: Condvar,
    tasks: Mutex<Option<TaskOf>>,
    host: Mutex<Option<HostName>>,
    /// 插件的各类事上一次报的时刻
    plugin_last: Mutex<HashMap<String, Instant>>,
    started: Instant,
    stop: AtomicBool,
}

#[derive(Clone)]
pub struct Notices(Arc<Inner>);

impl Default for Notices {
    fn default() -> Notices {
        Notices(Arc::new(Inner {
            state: Mutex::default(),
            errors: Mutex::default(),
            seen: Mutex::default(),
            wake: Condvar::new(),
            tasks: Mutex::default(),
            host: Mutex::default(),
            plugin_last: Mutex::default(),
            started: Instant::now(),
            stop: AtomicBool::new(false),
        }))
    }
}

fn lang_id(lang: Lang) -> &'static str {
    lang.bilingual_code()
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

impl Notices {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 读存着的（`root` 是 `~/.kuai`），起发的线程。`machine` 是这台的机器标识。
    pub fn start(&self, root: PathBuf, machine: &str, plugins: Arc<Plugins>) {
        {
            let mut state = self.state();
            state.file = Stored::open(root.join(FILE));
            if let Err(err) = sync::renumber(&mut state, &plugins, machine) {
                crate::daemon::log(&format!("Could not change notification channel ID: {err}"));
            }
            every_plugin(&mut state, &plugins);
        }
        let notices = self.clone();
        let spawned = std::thread::Builder::new()
            .name("notices".into())
            .spawn(move || notices.work(&plugins));
        if let Err(err) = spawned {
            crate::daemon::log(&format!("Could not start notification thread: {err}"));
        }
    }

    /// 存着的读到了没有：没读到的列出来是空的，也改不了。
    pub fn ready(&self) -> Result<(), String> {
        (self.state().file.ready()).map_err(|err| format!("{err:#}"))
    }

    pub fn stop(&self) {
        self.0.stop.store(true, Ordering::SeqCst);
        self.0.wake.notify_all();
    }

    pub fn set_host(&self, host: HostName) {
        *self.0.host.lock().unwrap_or_else(|e| e.into_inner()) = Some(host);
    }

    /// 这台电脑叫什么：没给怎么问的（单元测试）是计算机名。
    fn host(&self) -> String {
        let host = self.0.host.lock().unwrap_or_else(|e| e.into_inner());
        host.as_ref()
            .map_or_else(fr_core::pair::computer_name, |name| name())
    }

    pub fn set_tasks(&self, tasks: TaskOf) {
        *self.0.tasks.lock().unwrap_or_else(|e| e.into_inner()) = Some(tasks);
    }

    // ---------- 配（`notify.*`） ----------

    /// 有哪些渠道、配了哪些。值里不带密码类的。
    pub fn board(&self, plugins: &Plugins) -> Board {
        move_secrets(&mut self.state(), plugins);
        let channels = plugins.channels();
        // 先拷出来放开：两把锁一起拿着，和别处次序反了就都放不开
        let errors = (self.0.errors.lock().unwrap_or_else(|e| e.into_inner())).clone();
        let destinations = (self.state().file.get().destinations.iter())
            .map(|kept| {
                let channel = (channels.iter())
                    .find(|one| one.plugin == kept.plugin && one.id == kept.channel);
                let (values, set) = match channel {
                    Some(channel) => {
                        form::public(&channel.fields, &whole(plugins, &channel.fields, kept))
                    }
                    None => Default::default(),
                };
                Destination {
                    values,
                    set,
                    error: match channel {
                        Some(_) => (errors.get(&kept.id))
                            .map(RpcError::said)
                            .unwrap_or_default(),
                        None => tr("提供此渠道的插件未安装或未启用").to_string(),
                    },
                    ..kept.clone()
                }
            })
            .collect();
        Board {
            channels,
            kinds: plugins.notice_kinds(),
            destinations,
        }
    }

    /// 加一个（`id` 空着）、改一个。`lang`：新加的发什么语言。
    pub fn set(
        &self,
        plugins: &Plugins,
        mut wanted: Destination,
        lang: Lang,
    ) -> Result<(), String> {
        let channels = plugins.channels();
        let channel = (channels.iter())
            .find(|one| one.plugin == wanted.plugin && one.id == wanted.channel)
            .ok_or_else(|| tr("没有这种通知渠道").to_string())?;
        let mut state = self.state();
        (state.file.ready()).map_err(|err| format!("{err:#}"))?;
        let kept = state.file.get();
        let at = kept.destinations.iter().position(|one| one.id == wanted.id);
        if !wanted.id.is_empty() && at.is_none() {
            return Err(tr("通知渠道不存在").to_string());
        }
        let before = at.map(|at| kept.destinations[at].clone());
        // 换了渠道的：原来填的不带过去
        let same = (before.as_ref())
            .filter(|one| one.plugin == wanted.plugin && one.channel == wanted.channel);
        let old = (same.map(|one| whole(plugins, &channel.fields, one))).unwrap_or_default();
        wanted.values = form::merge(&channel.fields, &old, &wanted.values)?;
        form::check(&channel.fields, &wanted.values)?;
        plugins.vouch_all(&channel.fields, &wanted.values, &old)?;
        // 照表里的先后。表里没有的只留原来就选了的：提供它的插件停用着，再启用时还算数
        let had = (before.as_ref()).map_or(&[][..], |one| one.kinds.as_slice());
        let mut picked: Vec<String> = (plugins.notice_kinds().into_iter())
            .map(|one| one.id)
            .filter(|id| wanted.kinds.contains(id))
            .collect();
        for id in &wanted.kinds {
            if had.contains(id) && !picked.contains(id) {
                picked.push(id.clone());
            }
        }
        wanted.kinds = picked;
        wanted.set.clear();
        wanted.error.clear();
        wanted.name = wanted.name.trim().to_string();
        wanted.lang = match (wanted.lang.as_str(), &before) {
            ("zh" | "en", _) => wanted.lang,
            (_, Some(before)) => before.lang.clone(),
            (_, None) => lang_id(lang).to_string(),
        };
        if at.is_none() {
            wanted.id = sync::new_id(&kept.destinations);
        }
        let what = safe_id(&wanted.id);
        let plugin = wanted.plugin.clone();
        let filled = form::public(&channel.fields, &wanted.values).1;
        wanted.values = plugins.put_away(&plugin, &what, &channel.fields, wanted.values)?;
        let saved = state.file.change(|kept| {
            (kept.filled).insert(wanted.id.clone(), filled.into_iter().collect());
            match at {
                Some(at) => kept.destinations[at] = wanted,
                None => kept.destinations.push(wanted),
            }
        });
        match (saved, before) {
            (Err(err), before) => {
                // 没存成：密码也换回原来的
                match before.is_some_and(|one| one.plugin == plugin) {
                    true => drop(plugins.put_away(&plugin, &what, &channel.fields, old)),
                    false => plugins.forget(&plugin, &what),
                }
                Err(format!("{err:#}"))
            }
            (Ok(()), Some(before)) if before.plugin != plugin => {
                plugins.forget(&before.plugin, &what);
                Ok(())
            }
            (Ok(()), _) => Ok(()),
        }
    }

    pub fn remove(&self, plugins: &Plugins, id: &str) -> Result<(), String> {
        let gone = {
            let mut state = self.state();
            let gone = (state.file.get().destinations.iter())
                .find(|one| one.id == id)
                .cloned()
                .ok_or_else(|| tr("通知渠道不存在").to_string())?;
            let removed = state.file.change(|kept| {
                kept.destinations.retain(|one| one.id != id);
                kept.filled.remove(id);
                kept.unsent.retain(|one| one.to != id);
            });
            removed.map_err(|err| format!("{err:#}"))?;
            gone
        };
        plugins.forget(&gone.plugin, &safe_id(id));
        self.note(id, None);
        Ok(())
    }

    /// 往一个去处发一条测试的，等它发完。
    pub fn test(&self, plugins: &Plugins, id: &str) -> Result<(), String> {
        let destination = (self.state().file.get().destinations.iter())
            .find(|one| one.id == id)
            .cloned()
            .ok_or_else(|| tr("通知渠道不存在").to_string())?;
        let sent = self.send_test(plugins, &destination);
        self.note(id, sent.as_ref().err());
        sent.map_err(|err| err.said())
    }

    /// 照对话框里填着的发一条测试的，不存。改着的（带 `id`）密码类空着照存着的。
    pub fn test_draft(
        &self,
        plugins: &Plugins,
        mut wanted: Destination,
        lang: Lang,
    ) -> Result<(), String> {
        let channels = plugins.channels();
        let channel = (channels.iter())
            .find(|one| one.plugin == wanted.plugin && one.id == wanted.channel)
            .ok_or_else(|| tr("没有这种通知渠道").to_string())?;
        let old = (self.state().file.get().destinations.iter())
            .find(|one| {
                one.id == wanted.id && one.plugin == wanted.plugin && one.channel == wanted.channel
            })
            .map(|one| whole(plugins, &channel.fields, one))
            .unwrap_or_default();
        wanted.values = form::merge(&channel.fields, &old, &wanted.values)?;
        form::check(&channel.fields, &wanted.values)?;
        // 值已经合好了：别再照编号补存着的（可能是换渠道之前的）
        wanted.id.clear();
        if wanted.lang.is_empty() {
            wanted.lang = lang_id(lang).to_string();
        }
        (self.send_test(plugins, &wanted)).map_err(|err| err.said())
    }

    fn send_test(&self, plugins: &Plugins, destination: &Destination) -> Result<(), RpcError> {
        let words = || {
            (
                tr("Kuai 测试通知").to_string(),
                tr("通知渠道可用。").to_string(),
            )
        };
        let job = job(&self.host(), Kind::Ask.id(), (None, None), &words);
        send(plugins, destination, &job)
    }

    fn note(&self, id: &str, error: Option<&RpcError>) {
        let mut errors = self.0.errors.lock().unwrap_or_else(|e| e.into_inner());
        match error {
            Some(error) => errors.insert(id.to_string(), error.clone()),
            None => errors.remove(id),
        };
    }

    // ---------- 记 ----------

    /// 这一类有没有人要（配了的去处、订阅的插件）。
    fn wants(&self, plugins: &Plugins, kind: &str) -> bool {
        (self.state().file.get().destinations.iter()).any(|one| one.wants(kind))
            || !plugins.subscribers(kind).is_empty()
    }

    /// 记一件，排给要它的各处。`words` 照现在的语言写两行（各种语言各调一次）。
    fn emit(
        &self,
        plugins: &Plugins,
        kind: &str,
        session: Option<SessionRef>,
        task: Option<TaskRef>,
        words: &dyn Fn() -> (String, String),
    ) {
        self.emit_with(plugins, kind, (session, task), Default::default(), words);
    }

    /// 同上，`more` 是这一类自己的几样。
    fn emit_with(
        &self,
        plugins: &Plugins,
        kind: &str,
        about: (Option<SessionRef>, Option<TaskRef>),
        more: serde_json::Map<String, Value>,
        words: &dyn Fn() -> (String, String),
    ) {
        let mut job = job(&self.host(), kind, about, words);
        job.notice.more = more;
        let subscribers = plugins.subscribers(kind);
        let mut state = self.state();
        state.file.apply(|kept| {
            kept.seq += 1;
            job.notice.seq = kept.seq;
            let wanted: Vec<String> = (kept.destinations.iter())
                .filter(|one| one.wants(kind))
                .map(|one| one.id.clone())
                .collect();
            for to in wanted {
                let mine = kept.unsent.iter().filter(|one| one.to == to).count();
                if mine >= UNSENT
                    && let Some(first) = kept.unsent.iter().position(|one| one.to == to)
                {
                    kept.unsent.remove(first);
                }
                kept.unsent.push(Unsent {
                    to,
                    job: job.clone(),
                    tries: 0,
                });
            }
            for name in &subscribers {
                let pending = kept.pending.entry(name.clone()).or_default();
                pending.push(job.notice.clone());
                let over = pending.len().saturating_sub(PENDING);
                pending.drain(..over);
            }
        });
        // 有新的了：连同没收下的马上再交
        for name in subscribers {
            state.later.remove(&(To::Plugin(name), 0));
        }
        drop(state);
        self.0.wake.notify_all();
    }

    /// 各个对话现在的样子（终端的编号、程序的编号、连着的对话），没连着对话的程序自己往终端报的
    /// （`told`）。`describe`：要发的时候问这个会话给人看的几样。
    pub fn observe(
        &self,
        plugins: &Plugins,
        talks: &[(String, String, Option<Brief>)],
        told: &[(String, Record)],
        describe: &dyn Fn(&str) -> Described,
    ) {
        let settled = self.0.started.elapsed() >= SETTLE;
        let mut fired: Vec<(&str, Fired)> = Vec::new();
        {
            let mut seen = self.0.seen.lock().unwrap_or_else(|e| e.into_inner());
            seen.retain(|term, _| {
                talks.iter().any(|(one, _, _)| one == term)
                    || told.iter().any(|(one, _)| one == term)
            });
            for (term, record) in told {
                let fresh = !seen.contains_key(term);
                let state = seen.entry(term.clone()).or_default();
                let took = match record.state {
                    term_status::State::Working => {
                        state.running.get_or_insert_with(Instant::now);
                        state.ask.clear();
                        continue;
                    }
                    term_status::State::Blocked => {
                        let ask = format!("{:?} {}", record.kind, record.msg);
                        if state.ask != ask {
                            state.ask = ask;
                            if settled || !fresh {
                                fired.push((term, Fired::Told(record.clone())));
                            }
                        }
                        continue;
                    }
                    _ => state.running.take().map(|since| since.elapsed()),
                };
                state.ask.clear();
                if took.is_some_and(|took| took >= DONE_MIN) {
                    fired.push((term, Fired::Told(record.clone())));
                }
            }
            for (term, _, brief) in talks {
                let fresh = !seen.contains_key(term);
                let state = seen.entry(term.clone()).or_default();
                let Some(brief) = brief else {
                    continue;
                };
                match &brief.ask {
                    Some(asked) if asked.ask.id != state.ask => {
                        state.ask = asked.ask.id.clone();
                        // 头一次看到就挂着的：是重启前的，不再报一次
                        if settled || !fresh {
                            fired.push((term, Fired::Ask(asked.clone())));
                        }
                    }
                    Some(_) => {}
                    None => state.ask.clear(),
                }
                match brief.status {
                    Status::Running => {
                        state.running.get_or_insert_with(Instant::now);
                    }
                    // 启动不是干活；等人回答时这一轮还没完
                    Status::Starting | Status::Waiting => {}
                    Status::Idle
                    | Status::Stopped
                    | Status::Failed
                    | Status::Unsent
                    | Status::Other => {
                        let took = state.running.take().map(|since| since.elapsed());
                        // 启动得慢的：还没问过它，没有回复
                        if took.is_some_and(|took| took >= DONE_MIN) && !brief.blank {
                            let failed = brief.status == Status::Failed;
                            fired.push((term, Fired::Done { failed }));
                        }
                    }
                }
            }
        }
        for (term, what) in fired {
            let (kind, failed) = match &what {
                Fired::Ask(_) => (Kind::Ask, false),
                Fired::Done { failed } => (Kind::Done, *failed),
                Fired::Told(record) => match record.state {
                    term_status::State::Blocked => (Kind::Ask, false),
                    state => (Kind::Done, state == term_status::State::Error),
                },
            };
            let tasks = self.0.tasks.lock().unwrap_or_else(|e| e.into_inner());
            let task = tasks.as_ref().and_then(|tasks| tasks(term));
            drop(tasks);
            let kind = match (kind, &task) {
                (Kind::Done, Some((_, quiet))) if quiet.done || failed && quiet.failed => continue,
                (Kind::Done, Some(_)) => Kind::TaskDone,
                (kind, _) => kind,
            };
            let task = task.map(|(task, _)| task);
            if !self.wants(plugins, kind.id()) {
                continue;
            }
            let described = describe(term);
            let session = SessionRef {
                id: term.to_string(),
                name: described.name.clone(),
                program: (talks.iter())
                    .find(|(one, _, _)| one == term)
                    .map_or(described.program.clone(), |(_, program, _)| program.clone()),
                cwd: described.cwd.clone(),
            };
            let words = || -> (String, String) {
                let name = match (&task, described.name.as_str()) {
                    (Some(task), _) if !task.name.is_empty() => {
                        tf!("定时任务「{name}」", name = task.name.as_str())
                    }
                    (_, "") => fr_core::session_name::fallback(&described.key),
                    (_, name) => name.to_string(),
                };
                match &what {
                    Fired::Ask(asked) => {
                        let items: Vec<_> = asked.item.iter().cloned().collect();
                        let ctx = Ctx {
                            items: &items,
                            cwd: &described.cwd,
                            asked: &asked.ask.item,
                        };
                        let why = match &asked.ask.kind {
                            AskKind::Question { .. } => tr("等待回答"),
                            AskKind::Plan { .. } => tr("等待确认计划"),
                            _ => tr("等待确认"),
                        };
                        let what = match ctx.ask_doing(&asked.ask) {
                            Some(doing) => doing,
                            None => ctx.ask_title(&asked.ask),
                        };
                        (format!("{name}{}{why}", tr("：")), what)
                    }
                    Fired::Told(record) if kind == Kind::Ask => {
                        let why = record.needs();
                        (format!("{name}{}{why}", tr("：")), record.msg.clone())
                    }
                    what => {
                        let (wrong, said) = match what {
                            Fired::Told(record) => (tr("出错"), record.msg.as_str()),
                            _ => (tr("启动失败"), ""),
                        };
                        let why = match (failed, &task) {
                            (true, _) => wrong,
                            (false, Some(_)) => tr("已完成"),
                            (false, None) => tr("有新回复"),
                        };
                        let text = match said {
                            "" => described.reply.clone(),
                            said => said.to_string(),
                        };
                        (format!("{name}{}{why}", tr("：")), text)
                    }
                }
            };
            self.emit(plugins, kind.id(), Some(session), task.clone(), &words);
        }
    }

    /// 会话现在的样子（`list`，有人订阅才问）：变了的交给订阅了 [`SESSION`] 的插件。
    pub fn sessions(&self, plugins: &Plugins, list: impl FnOnce() -> Vec<TermInfo>) {
        let subscribers = plugins.subscribers(SESSION);
        if subscribers.is_empty() {
            self.state().sessions = Sessions::default();
            return;
        }
        let (list, host) = (list(), self.host());
        let up: Vec<(String, Option<u64>)> = (subscribers.into_iter())
            .map(|name| {
                let instance = plugins.instance(&name);
                (name, instance)
            })
            .collect();
        let mut state = self.state();
        let State {
            file,
            sessions,
            later,
            ..
        } = &mut *state;
        (sessions.told).retain(|name, _| up.iter().any(|(one, _)| one == name));
        let mut seq = file.get().seq;
        let mut changed = sessions.look(&list, &host, &mut seq);
        if changed {
            file.apply(|kept| kept.seq = seq);
        }
        for (name, instance) in &up {
            let told = sessions.told.entry(name.clone()).or_default();
            // 自己退出又起来的：从头给，不等下一次变
            if instance.is_some() && told.seq > 0 && told.to != *instance {
                told.seq = 0;
                changed = true;
            }
        }
        sessions.tidy();
        if changed {
            for (name, _) in up {
                later.remove(&(To::Plugin(name), 0));
            }
            drop(state);
            self.0.wake.notify_all();
        }
    }

    /// 哪个会话里起了 AI 程序，交给订阅了 [`START`] 的。刚订上、kuaid 刚起来时已经开着的不算；`opened` 说会话是什么
    /// 时候开的，秒数（和它同一秒开的算新的）。
    pub fn starts(
        &self,
        plugins: &Plugins,
        list: impl FnOnce() -> Vec<TermInfo>,
        opened: impl Fn(&str) -> u64,
    ) {
        if plugins.subscribers(START).is_empty() {
            self.state().started = None;
            return;
        }
        let list: Vec<TermInfo> = (list().into_iter())
            .filter(|info| info.slept.is_none() && !program_in(info).is_empty())
            .collect();
        let of = |info: &TermInfo| (info.term.clone(), program_in(info));
        let now = list.iter().map(of).collect();
        let before = self.state().started.replace(now);
        let before = before.unwrap_or_else(|| {
            let since = plugins.starts_since() / 1000;
            let old = list.iter().filter(|info| opened(&info.term) < since);
            old.map(of).collect()
        });
        for info in list {
            let program = program_in(&info);
            if before.get(&info.term) == Some(&program) {
                continue;
            }
            let carried = crate::mcp::hub().map_or_else(Vec::new, |hub| hub.carried(&info.term));
            let project = crate::projects::here().and_then(|here| here.of(&info.cwd));
            let mut more = serde_json::Map::new();
            if let Some(project) = project {
                more.insert("project".into(), project.name.into());
            }
            more.insert("mcp".into(), serde_json::json!(carried));
            let name = fr_core::session_name::shown(&info);
            let words = || (tf!("会话「{name}」已启动", name), carried.join(tr("、")));
            let session = SessionRef {
                id: info.term.clone(),
                name: name.clone(),
                program,
                cwd: info.cwd.clone(),
            };
            self.emit_with(plugins, START, (Some(session), None), more, &words);
        }
    }

    /// 项目记忆改了（[`MEMORY`]）。
    pub fn memory(&self, plugins: &Plugins, change: &crate::memory::Edited) {
        if plugins.subscribers(MEMORY).is_empty() {
            return;
        }
        for note in &change.notes {
            let more = serde_json::json!({
                "project": change.project, "dir": change.dir, "note": note, "did": change.did,
            });
            let Value::Object(more) = more else { continue };
            let words = || (tf!("项目记忆有改动：{name}", name = note), String::new());
            self.emit_with(plugins, MEMORY, (None, None), more, &words);
        }
    }

    /// 一个 MCP 服务要登录（[`LOGIN`]）。
    pub fn mcp_login(&self, plugins: &Plugins, id: &str, name: &str) {
        if plugins.subscribers(LOGIN).is_empty() {
            return;
        }
        let Value::Object(more) = serde_json::json!({ "mcp": id, "name": name }) else {
            return;
        };
        let words = || (tf!("{name} 需要登录", name), String::new());
        self.emit_with(plugins, LOGIN, (None, None), more, &words);
    }

    /// 插件自己报的一件（`host.notice`）：两行照它给的，去处选了英文的发它写的英文。同一类
    /// [`PLUGIN_GAP`] 以内再报的不收。返回有没有人收。
    pub fn plugin_notice(
        &self,
        plugins: &Plugins,
        plugin: &str,
        notice: &HostNotice,
    ) -> Result<bool, RpcError> {
        let invalid = |text: String| RpcError::new(RpcError::INVALID_PARAMS, text);
        let id = format!("{plugin}/{}", notice.kind);
        if !plugins.notice_kinds().iter().any(|one| one.id == id) {
            let text = format!("清单的 [[notice]] 里没有这一类：{}", notice.kind);
            return Err(invalid(text));
        }
        if notice.title.trim().is_empty() {
            return Err(invalid("没写 title".to_string()));
        }
        {
            let mut last = self.0.plugin_last.lock().unwrap_or_else(|e| e.into_inner());
            if last.get(&id).is_some_and(|at| at.elapsed() < PLUGIN_GAP) {
                return Err(RpcError::new(RpcError::BUSY, "报得太勤".to_string())
                    .en("Notices are sent too often"));
            }
            last.insert(id.clone(), Instant::now());
        }
        let heard = self.wants(plugins, &id);
        if heard {
            let words = || {
                let said = |text: &str, english: &str, most, lines| {
                    let english = Some(english.trim()).filter(|text| !text.is_empty());
                    let english = english.filter(|_| !fr_core::i18n::lang().is_chinese());
                    plain(english.unwrap_or(text.trim()), most, lines)
                };
                (
                    said(&notice.title, &notice.title_en, TITLE, false),
                    said(&notice.text, &notice.text_en, TEXT, true),
                )
            };
            self.emit(plugins, &id, None, None, &words);
        }
        Ok(heard)
    }

    /// 定时任务的一次运行运行不了（启动失败）。
    pub fn task_failed(&self, plugins: &Plugins, task: TaskRef, reason: &str) {
        if !self.wants(plugins, Kind::TaskFailed.id()) {
            return;
        }
        let name = task.name.clone();
        let words = || {
            let title = tf!("定时任务「{name}」未能运行", name = name.as_str());
            (title, reason.to_string())
        };
        self.emit(plugins, Kind::TaskFailed.id(), None, Some(task), &words);
    }

    /// 定时任务的一次运行还在等人回答，快到时限了。
    pub fn task_asks(&self, plugins: &Plugins, task: TaskRef, text: &str) {
        if !self.wants(plugins, Kind::Ask.id()) {
            return;
        }
        let name = task.name.clone();
        let words = || {
            let title = tf!("定时任务「{name}」", name = name.as_str());
            (
                format!("{title}{}{}", tr("："), tr("仍在等待确认")),
                text.to_string(),
            )
        };
        self.emit(plugins, Kind::Ask.id(), None, Some(task), &words);
    }

    /// 定时任务的一次运行（含运行后的步骤）做完了、没做成。
    pub fn task_ended(&self, plugins: &Plugins, task: TaskRef, state: RunState, text: &str) {
        let kind = match state.failed() {
            true => Kind::TaskFailed,
            false => Kind::TaskDone,
        };
        if !self.wants(plugins, kind.id()) {
            return;
        }
        let name = task.name.clone();
        let words = || {
            let title = tf!("定时任务「{name}」", name = name.as_str());
            (
                format!("{title}{}{}", tr("："), state.label()),
                text.to_string(),
            )
        };
        self.emit(plugins, kind.id(), None, Some(task), &words);
    }

    // ---------- 发 ----------

    fn work(&self, plugins: &Arc<Plugins>) {
        let mut state = self.state();
        move_secrets(&mut state, plugins);
        while !self.0.stop.load(Ordering::SeqCst) {
            let wait = match plugins.closing() {
                // 要换成新程序了，插件都停了：没发的留给它发
                true => Duration::from_secs(1),
                false => {
                    let (due, wait) = state.due();
                    for (to, seq, one) in due {
                        if !self.begin(plugins, to.clone(), one) {
                            state.busy.remove(&to);
                            state.later.insert((to, seq), Instant::now() + RETRY[0]);
                        }
                    }
                    wait
                }
            };
            state = (self.0.wake.wait_timeout(state, wait))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// 另起线程发一份；起不了线程是 false。
    fn begin(&self, plugins: &Arc<Plugins>, to: To, due: Due) -> bool {
        let (notices, plugins) = (self.clone(), plugins.clone());
        let run = move || {
            let sending = Sending {
                notices: notices.clone(),
                to,
            };
            match due {
                Due::Send(one) => notices.deliver(&plugins, &one),
                Due::Push(name) => notices.push(&plugins, &name),
            }
            drop(sending);
        };
        (std::thread::Builder::new().name("notice-send".into()))
            .spawn(run)
            .is_ok()
    }

    /// 往一个渠道发一份：没发出去的隔一阵再试，试完为止。
    fn deliver(&self, plugins: &Plugins, one: &Unsent) {
        let fresh = now_ms().saturating_sub(one.job.notice.at) < STALE;
        let destination = (self.state().file.get().destinations.iter())
            .find(|found| found.id == one.to && found.enabled && fresh)
            .cloned();
        let sent = match destination {
            Some(destination) => send(plugins, &destination, &one.job),
            // 停用了、放太久了
            None => Ok(()),
        };
        // 插件都停了才没发成的，不算试过
        if sent.is_err() && plugins.closing() {
            return;
        }
        // 密钥来源锁着的，等一阵也不会自己解开
        let locked = matches!(&sent, Err(err) if err.is(RpcError::LOCKED));
        let again = (RETRY.get(one.tries)).filter(|_| sent.is_err() && !locked);
        {
            let mut state = self.state();
            // 发的时候渠道删了
            if !state.file.get().unsent.iter().any(|kept| kept.same(one)) {
                return;
            }
            state.file.apply(|kept| match again {
                Some(_) => (kept.unsent.iter_mut().filter(|kept| kept.same(one)))
                    .for_each(|kept| kept.tries += 1),
                None => kept.unsent.retain(|kept| !kept.same(one)),
            });
            let key = (To::Channel(one.to.clone()), one.job.notice.seq);
            match again {
                Some(wait) => state.later.insert(key, Instant::now() + *wait),
                None => state.later.remove(&key),
            };
        }
        self.note(&one.to, sent.as_ref().err());
        if let Err(err) = sent {
            crate::daemon::log(&format!(
                "Notification delivery failed for channel {}: {}",
                one.to,
                err.log_message()
            ));
        }
    }

    /// 攒着的，和会话的状态变成了哪样，照先后；到第几件为止。
    fn owed(&self, name: &str, instance: u64) -> (Vec<Notice>, u64) {
        let mut state = self.state();
        let State { file, sessions, .. } = &mut *state;
        let kept = file.get();
        let mut events = kept.pending.get(name).cloned().unwrap_or_default();
        let fresh = (sessions.told.get(name)).is_some_and(|told| told.to != Some(instance));
        events.extend(sessions.owed(name, fresh));
        events.sort_by_key(|one| one.seq);
        // 存不了盘时编号没记下，照会话的
        (events, kept.seq.max(sessions.last()))
    }

    /// 把攒着的交给订阅的插件：收下了的清掉，没收下的留着。不订阅了、卸了的那几家的丢掉。
    fn push(&self, plugins: &Plugins, name: &str) {
        let given = match plugins.subscribes(name) {
            false => Ok((None, u64::MAX)),
            true => plugins.steady(name).and_then(|running| {
                let (events, last) = self.owed(name, running.instance);
                if !events.is_empty() {
                    running.call::<Value>("events.push", EventsPush { events })?;
                }
                Ok((Some(running.instance), last))
            }),
        };
        let mut state = self.state();
        let key = (To::Plugin(name.to_string()), 0);
        match given {
            Ok((to, last)) => {
                if (state.file.get().pending.get(name)).is_some_and(|left| !left.is_empty()) {
                    state.file.apply(|kept| {
                        if let Some(left) = kept.pending.get_mut(name) {
                            left.retain(|one| one.seq > last);
                        }
                        kept.pending.retain(|_, left| !left.is_empty());
                    });
                }
                if let Some(told) = state.sessions.told.get_mut(name) {
                    *told = Told { to, seq: last };
                }
                state.later.remove(&key);
            }
            Err(err) => {
                let err = err.log_message();
                crate::daemon::log(&format!(
                    "Plugin {name} could not receive subscribed event: {err}"
                ));
                state.later.insert(key, Instant::now() + AGAIN);
            }
        }
    }
}

fn job(
    host: &str,
    kind: &str,
    (session, task): (Option<SessionRef>, Option<TaskRef>),
    words: &dyn Fn() -> (String, String),
) -> Job {
    let said = |lang| {
        let _lang = scoped(Some(lang));
        words()
    };
    let (title, text) = said(Lang::Zh);
    let notice = Notice {
        seq: 0,
        kind: kind.to_string(),
        at: now_ms(),
        host: host.to_string(),
        session,
        task,
        title,
        text,
        ..Notice::default()
    };
    Job {
        notice,
        en: said(Lang::En),
    }
}

/// 以前写在文件里的密码类搬走（插件没装着的没有清单可看，装上了再搬）。
fn move_secrets(state: &mut State, plugins: &Plugins) {
    let mut destinations = state.file.get().destinations.clone();
    let mut changed = false;
    for one in &mut destinations {
        if let Some(fields) = plugins.channel_fields(&one.plugin, &one.channel) {
            let what = safe_id(&one.id);
            changed |= plugins.take_in(&one.plugin, &what, &fields, &mut one.values);
        }
    }
    if changed {
        state.file.apply(|kept| kept.destinations = destinations);
    }
}

/// 去处 `id` 的密码类存在 [`super::safe`] 的哪一份里。
fn safe_id(id: &str) -> String {
    format!("notify/{id}")
}

/// 一个去处的值，密码类的也在。正在填的（还没存的）照填着的。
fn whole(plugins: &Plugins, fields: &[form::Field], one: &Destination) -> form::Values {
    plugins.whole(&one.plugin, &safe_id(&one.id), fields, &one.values)
}

/// 经一个去处发出去：照它的语言写两行。
fn send(plugins: &Plugins, destination: &Destination, job: &Job) -> Result<(), RpcError> {
    let mut notice = job.notice.clone();
    if destination.lang == "en" {
        (notice.title, notice.text) = job.en.clone();
    }
    let channel = (plugins.channels().into_iter())
        .find(|one| one.plugin == destination.plugin && one.id == destination.channel);
    // 插件停用着的没有清单可看，这里起它时报错
    let running = plugins.get(&destination.plugin)?;
    let fields = channel.map(|channel| channel.fields).unwrap_or_default();
    let values = plugins.reveal(&fields, whole(plugins, &fields, destination))?;
    running.hide(&fields, &values);
    let send = NotifySend {
        channel: destination.channel.clone(),
        // 没填的写上清单里的默认值
        values: form::filled(&fields, &values),
        notice,
    };
    running.call::<Value>("notify.send", &send).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::agent::{Ask, Choice, ChoiceKind};
    use fr_core::program::Program;
    use serde_json::json;
    use std::io::{BufRead, BufReader, Read, Write};

    /// 本机起一个 HTTP 服务：每个请求回 200，把请求体交回来。
    fn hook() -> (String, std::sync::mpsc::Receiver<Value>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/hook", listener.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream);
                let mut length = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                        break;
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0u8; length];
                let _ = reader.read_exact(&mut body);
                let mut stream = reader.into_inner();
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                );
                if tx
                    .send(serde_json::from_slice(&body).unwrap_or_default())
                    .is_err()
                {
                    return;
                }
            }
        });
        (url, rx)
    }

    #[test]
    fn 会话的状态_变了才算_没给的只留最新一条_都知道结束了的不再记() {
        let term = |term: &str, program: &str, status: Option<Status>| TermInfo {
            term: term.into(),
            name: "修登录".into(),
            cwd: "/app".into(),
            alive: true,
            programs: Some(vec![program.to_string()]),
            talk: status.map(|status| Brief {
                agent: Program::CLAUDE,
                status,
                ..Brief::default()
            }),
            ..TermInfo::default()
        };
        let mut all = Sessions::default();
        all.told.insert("log".into(), Told::default());
        let mut seq = 7;
        let owed = |all: &Sessions, fresh: bool| -> Vec<(u64, String, Doing, bool)> {
            (all.owed("log", fresh).into_iter())
                .map(|one| {
                    let session = one.session.unwrap();
                    let who = format!("{} {}", session.id, session.program);
                    (one.seq, who, one.state.unwrap(), one.first)
                })
                .collect()
        };
        let is = |seq, who: &str, state, first| (seq, who.to_string(), state, first);
        // 头一次看到就已经退出的不算
        let mut gone = term("t3", "claude", None);
        gone.alive = false;
        let shell = term("t1", "bash", None);
        assert!(all.look(&[shell.clone(), gone], "PC", &mut seq));
        assert!(!all.look(&[shell.clone()], "PC", &mut seq), "没变");
        assert_eq!(owed(&all, true), [is(8, "t1 ", Doing::Idle, true)]);
        assert_eq!(owed(&all, false), [is(8, "t1 ", Doing::Idle, false)]);
        // 里面起了程序；连着变了几次，没给的只有最后一次
        all.told.get_mut("log").unwrap().seq = 8;
        assert!(all.look(&[term("t1", "claude", Some(Status::Idle))], "PC", &mut seq));
        assert!(all.look(
            &[term("t1", "claude", Some(Status::Running))],
            "PC",
            &mut seq
        ));
        assert!(all.look(
            &[term("t1", "claude", Some(Status::Waiting))],
            "PC",
            &mut seq
        ));
        let waiting = is(11, "t1 claude", Doing::Waiting, false);
        assert_eq!(owed(&all, false), [waiting]);
        // 没了的：没给过的留着，给过了清掉；刚起来的不用知道
        assert!(all.look(&[], "PC", &mut seq) && !all.look(&[], "PC", &mut seq));
        all.tidy();
        assert_eq!(
            owed(&all, false),
            [is(12, "t1 claude", Doing::Closed, false)]
        );
        assert_eq!(owed(&all, true), []);
        all.told.get_mut("log").unwrap().seq = 12;
        all.tidy();
        assert!(all.now.is_empty());
        // 有一家一直不收：只留最近的
        all.told.get_mut("log").unwrap().seq = 0;
        for at in 0..PENDING + 5 {
            all.look(
                &[term(&format!("t{}", at + 10), "bash", None)],
                "PC",
                &mut seq,
            );
        }
        all.tidy();
        assert_eq!(all.now.len(), PENDING + 1);
    }

    fn brief(status: Status, ask: Option<&str>) -> Option<Brief> {
        let ask = ask.map(|id| AskBrief {
            ask: Ask {
                id: id.to_string(),
                item: String::new(),
                what: None,
                later: false,
                screen: None,
                kind: AskKind::Approve {
                    title: "选一个".into(),
                    detail: String::new(),
                    choices: vec![Choice::new("ok", ChoiceKind::Allow, "好")],
                    custom: true,
                    terminal: false,
                    code: false,
                    row: false,
                },
            },
            item: None,
        });
        Some(Brief {
            agent: Program::by_id("claude").unwrap(),
            status,
            ask,
            ..Brief::default()
        })
    }

    fn talks(brief: Option<Brief>) -> Vec<(String, String, Option<Brief>)> {
        vec![("t1".to_string(), "claude".to_string(), brief)]
    }

    #[test]
    fn 配渠道_密码不读出来_提问发到渠道_同一问只发一次() {
        let plugins = Arc::new(Plugins::default());
        let notices = Notices::default();
        let dir = std::env::temp_dir().join(format!("kuai-notices-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        notices.start(dir.clone(), "m1", plugins.clone());
        let (url, got) = hook();
        let wanted = Destination {
            plugin: "notify-official".into(),
            channel: "webhook".into(),
            kinds: vec!["ask".into(), "nope".into()],
            enabled: true,
            values: [
                ("url".to_string(), json!(url)),
                ("auth".to_string(), json!("Bearer abcdef")),
            ]
            .into(),
            ..Destination::default()
        };
        // 必填的没填
        let empty = Destination {
            values: Default::default(),
            ..wanted.clone()
        };
        assert!(notices.set(&plugins, empty, Lang::En).is_err());
        notices.set(&plugins, wanted, Lang::En).unwrap();
        let board = notices.board(&plugins);
        let [one] = board.destinations.as_slice() else {
            panic!("{board:?}");
        };
        let id = one.id.clone();
        assert!(id.starts_with("to-") && one.lang == "en", "{one:?}");
        assert_eq!(one.kinds, ["ask"]);
        assert!(!one.values.contains_key("auth") && one.set == ["auth"]);
        assert!(board.channel("notify-official", "telegram").is_some());
        // 存下来了，密码不在里面；以前写在里面的会搬走
        let kept: Kept = crate::private::load(&dir.join(FILE));
        assert!(!kept.destinations[0].values.contains_key("auth"));
        notices.state().file.apply(|kept| {
            (kept.destinations[0].values).insert("auth".into(), json!("Bearer old"));
        });
        assert_eq!(notices.board(&plugins).destinations[0].set, ["auth"]);
        let first = || notices.state().file.get().destinations[0].clone();
        let moved = first();
        assert!(!moved.values.contains_key("auth"));
        let fields = &board.channel("notify-official", "webhook").unwrap().fields;
        assert_eq!(whole(&plugins, fields, &moved)["auth"], json!("Bearer old"));

        notices.test(&plugins, &id).unwrap();
        assert_eq!(
            got.recv_timeout(Duration::from_secs(10)).unwrap()["title"],
            "Kuai test notification"
        );

        // 照填着的测试：改着的密码空着用存着的，不存；没填对的报错
        let mut draft = notices.board(&plugins).destinations.remove(0);
        draft.lang = "zh".into();
        notices
            .test_draft(&plugins, draft.clone(), Lang::En)
            .unwrap();
        assert_eq!(
            got.recv_timeout(Duration::from_secs(10)).unwrap()["title"],
            "Kuai 测试通知"
        );
        assert_eq!(notices.board(&plugins).destinations[0].lang, "en");
        draft.values.clear();
        assert!(notices.test_draft(&plugins, draft, Lang::En).is_err());

        let describe = |_: &str| Described {
            name: "修登录".into(),
            ..Described::default()
        };
        // 起来后头一次看到就挂着的不报；之后新的一问报，同一问不重报
        notices.observe(
            &plugins,
            &talks(brief(Status::Waiting, Some("a1"))),
            &[],
            &describe,
        );
        notices.observe(
            &plugins,
            &talks(brief(Status::Waiting, Some("a2"))),
            &[],
            &describe,
        );
        notices.observe(
            &plugins,
            &talks(brief(Status::Waiting, Some("a2"))),
            &[],
            &describe,
        );
        let sent = got.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(sent["kind"], "ask");
        assert_eq!(sent["title"], "修登录: Waiting for approval");
        assert_eq!(sent["text"], "选一个");
        assert_eq!(sent["session"]["id"], "t1");
        assert!(got.recv_timeout(Duration::from_millis(600)).is_err());
        // 没连着对话、自己往终端报着等人的：写它说的
        let told = |body: &str| match term_status::parse(body) {
            Some(term_status::Report::Set(one)) => [("t2".to_string(), one)],
            other => panic!("{other:?}"),
        };
        for body in [
            "state=working",
            "state=blocked:kind=question:msg=5ZOq5LiA5Liq",
            "state=blocked:kind=question:msg=5ZOq5LiA5Liq",
        ] {
            notices.observe(&plugins, &[], &told(body), &describe);
        }
        let sent = got.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(sent["title"], "修登录: Waiting for an answer");
        assert_eq!(
            (&sent["text"], &sent["session"]["id"]),
            (&json!("哪一个"), &json!("t2"))
        );
        assert!(got.recv_timeout(Duration::from_millis(600)).is_err());
        // 没要「做完了」的不发
        notices.observe(&plugins, &talks(brief(Status::Idle, None)), &[], &describe);
        assert!(got.recv_timeout(Duration::from_millis(300)).is_err());

        let gone = first();
        notices.remove(&plugins, &id).unwrap();
        assert!(!whole(&plugins, fields, &gone).contains_key("auth"));
        assert!(notices.remove(&plugins, &id).is_err());
        assert!(notices.board(&plugins).destinations.is_empty());
        notices.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 一处卡住不耽误别处_没发完的重启后接着发_放久了的不发() {
        let dir = std::env::temp_dir().join(format!("kuai-unsent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let destination = |url: String| Destination {
            plugin: "notify-official".into(),
            channel: "webhook".into(),
            kinds: vec!["task_failed".into()],
            enabled: true,
            values: [("url".to_string(), json!(url))].into(),
            ..Destination::default()
        };
        let task = |name: &str| TaskRef {
            name: name.into(),
            ..TaskRef::default()
        };
        // 接了连接不回话的
        let stuck = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let slow = format!("http://{}/", stuck.local_addr().unwrap());
        let (url, got) = hook();
        let plugins = Arc::new(Plugins::default());
        let notices = Notices::default();
        notices.start(dir.clone(), "m1", plugins.clone());
        notices.set(&plugins, destination(slow), Lang::En).unwrap();
        notices.set(&plugins, destination(url), Lang::En).unwrap();
        notices.task_failed(&plugins, task("a"), "why");
        notices.task_failed(&plugins, task("b"), "why");
        for name in ["a", "b"] {
            let sent = got.recv_timeout(Duration::from_secs(10)).unwrap();
            assert_eq!(sent["task"]["name"], name);
        }
        let kept = || Stored::<Kept>::open(dir.join(FILE)).get().clone();
        let since = Instant::now();
        while kept().unsent.len() != 2 {
            assert!(since.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(20));
        }
        let slow = kept().destinations[0].id.clone();
        assert!(kept().unsent.iter().all(|one| one.to == slow));
        notices.stop();

        // 重启：第一件放太久了，第二件接着发
        let (url, got) = hook();
        Stored::<Kept>::open(dir.join(FILE)).apply(|kept| {
            kept.destinations[0].values.insert("url".into(), json!(url));
            kept.unsent[0].job.notice.at -= STALE;
        });
        let plugins = Arc::new(Plugins::default());
        let notices = Notices::default();
        notices.start(dir.clone(), "m1", plugins.clone());
        let sent = got.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(sent["task"]["name"], "b");
        let since = Instant::now();
        while !kept().unsent.is_empty() {
            assert!(since.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(20));
        }
        // 编号接着编，渠道删了排着的也不发
        assert_eq!(kept().seq, 2);
        notices.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 做完一轮的报有新回复_启动慢还没问过的不报() {
        let plugins = Arc::new(Plugins::default());
        let notices = Notices::default();
        let dir = std::env::temp_dir().join(format!("kuai-done-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        notices.start(dir.clone(), "m1", plugins.clone());
        let (url, got) = hook();
        let wanted = Destination {
            plugin: "notify-official".into(),
            channel: "webhook".into(),
            kinds: vec!["done".into()],
            enabled: true,
            values: [("url".to_string(), json!(url))].into(),
            ..Destination::default()
        };
        notices.set(&plugins, wanted, Lang::En).unwrap();
        // 先是 `busy`，过了半分钟闲下来
        let round = |busy: Status, blank: bool| {
            let describe = |_: &str| Described::default();
            notices.observe(&plugins, &talks(brief(busy, None)), &[], &describe);
            let since = Instant::now().checked_sub(Duration::from_secs(30));
            let mut seen = notices.0.seen.lock().unwrap();
            let running = &mut seen.get_mut("t1").unwrap().running;
            *running = running.and(since);
            drop(seen);
            let idle = brief(Status::Idle, None).map(|brief| Brief { blank, ..brief });
            notices.observe(&plugins, &talks(idle), &[], &describe);
        };
        round(Status::Starting, false);
        round(Status::Running, true);
        assert!(got.recv_timeout(Duration::from_millis(600)).is_err());
        round(Status::Running, false);
        let sent = got.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(sent["kind"], "done");
        notices.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 插件声明的通知类型_勾了的渠道才收_停用后勾着的留着() {
        const DISK: &str = r#"
protocol = 4
name = "disk-watch"
version = "0.1.0"
run = ["node", "main.js"]

[[notice]]
id = "low"
name = "磁盘将满"
default = true

[[notice]]
id = "daily"
name = "每日用量"
"#;
        let root = std::env::temp_dir().join(format!("kuai-kinds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let source = root.join("source");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("plugin.toml"), DISK).unwrap();
        std::fs::write(source.join("main.js"), "// 1").unwrap();
        let plugins = Arc::new(Plugins::default());
        plugins.load(root.join("home"));
        plugins.add(&source.to_string_lossy(), false).unwrap();
        let notices = Notices::default();
        notices.start(root.join("kept"), "m1", plugins.clone());
        // 没启用的不列，也报不了
        assert_eq!(notices.board(&plugins).kinds.len(), 4);
        let report = |kind: &str| {
            let notice = HostNotice {
                kind: kind.to_string(),
                title: "只剩 2 GB".into(),
                title_en: "2 GB left".into(),
                ..HostNotice::default()
            };
            (notices.plugin_notice(&plugins, "disk-watch", &notice)).map_err(|err| err.code)
        };
        assert_eq!(report("low"), Err(RpcError::INVALID_PARAMS));

        let digest = (plugins.list().plugins.into_iter())
            .find(|one| one.name == "disk-watch")
            .unwrap()
            .digest;
        plugins.enable("disk-watch", &digest).unwrap();
        let board = notices.board(&plugins);
        assert_eq!(
            board.default_kinds(),
            ["ask", "task_failed", "disk-watch/low"]
        );
        assert_eq!(board.kind_name("disk-watch/daily"), "每日用量");

        let (url, got) = hook();
        let wanted = Destination {
            plugin: "notify-official".into(),
            channel: "webhook".into(),
            kinds: vec!["disk-watch/low".into(), "gone/x".into(), "ask".into()],
            enabled: true,
            values: [("url".to_string(), json!(url))].into(),
            ..Destination::default()
        };
        notices.set(&plugins, wanted.clone(), Lang::Zh).unwrap();
        let one = notices.board(&plugins).destinations.remove(0);
        assert_eq!(one.kinds, ["ask", "disk-watch/low"]);
        notices.set(&plugins, wanted, Lang::En).unwrap();

        // 没勾的不发；勾了的发；两秒内同一类再报的不收；没声明的报不了
        report("daily").unwrap();
        report("low").unwrap();
        // 选了英文的去处发它写的英文。两处各发各的，先后不定
        let mut titles: Vec<String> = (0..2)
            .map(|_| {
                let sent = got.recv_timeout(Duration::from_secs(10)).unwrap();
                assert_eq!(sent["kind"], "disk-watch/low");
                sent["title"].as_str().unwrap().to_string()
            })
            .collect();
        titles.sort();
        assert_eq!(titles, ["2 GB left", "只剩 2 GB"]);
        assert_eq!(report("low"), Err(RpcError::BUSY));
        assert_eq!(report("nope"), Err(RpcError::INVALID_PARAMS));

        // 停用后再改别的，勾着的还在
        plugins.disable("disk-watch").unwrap();
        notices.set(&plugins, one, Lang::Zh).unwrap();
        let one = notices.board(&plugins).destinations.remove(0);
        assert_eq!(one.kinds, ["ask", "disk-watch/low"]);
        notices.stop();
        let _ = std::fs::remove_dir_all(&root);
    }
}
