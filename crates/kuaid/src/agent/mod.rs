//! 对话会话（格式见 [`fr_core::agent`]）：kuaid 直接驱动 Claude Code、Codex、OpenCode，和经 ACP
//! 的 Antigravity CLI（[`acp`]）。
//!
//! - 每个会话一个 [`Session`]：记着整份状态（[`State`]），订阅的客户端收到同样的 [`Event`]。程序
//!   由各家的驱动（[`Driver`]）管，驱动读程序的输出，经 [`Sink`] 改会话。
//! - 存在 `~/.kuai/agents/<编号>/`：`meta.json`（[`Meta`]）、`items.jsonl`（做完的条，一行一条，同
//!   编号的后面的为准）、`caps.json`（程序最后报的能力）、`img/`（发过的图）。kuaid 重启后会话还在、程序没在运行（[`Status::Stopped`]），
//!   下一句话时接着程序那边的会话。闲置久了的会话也这样休眠（[`start_sleep`]）。
//! - 转交（[`handoff`]）：新会话带上原会话的对话，原会话的程序结束。
//! - 锁的先后：驱动自己的锁 → 会话的 `core` → 放驱动的 `driver`。拿着 `core` 时不调驱动。

mod acp;
mod claude;
mod codex;
mod files;
mod handoff;
mod http;
mod opencode;
pub(crate) mod quota;
mod shell;

use fr_core::protocol::ApiError;
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, bail};
use fr_core::agent::{
    Agent, Answer, Ask, Body, Caps, CapsAsk, Changed, Event, History, HistoryAsk, Image, Info,
    Item, ItemStatus, NewImage, Open, Queued, Set, State, Status, TurnEnd,
};
use fr_core::i18n::tr;
use fr_core::protocol::{ArchiveReason, Archived, Response, TermInfo};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::out::Outbox;
use crate::term::Procs;

pub use files::files;

/// 改动攒这么久再推给订阅的（逐字输出一个字一推太碎）
const FLUSH_DELAY: Duration = Duration::from_millis(40);
/// 用量重置后过这么久（秒）才自动继续：程序报的时刻到了，那边不一定马上放行
const RESUME_MARGIN: u64 = 30;
/// 等自动继续时最多睡这么久（秒）看一次钟：电脑睡眠过，按时长睡会晚
const RESUME_POLL: u64 = 30;
/// 自动继续的时刻过了这么久（秒，kuaid 当时没在运行）就不再发
const RESUME_STALE: u64 = 24 * 3600;
/// `chat.caps` 读到的存多久
const CAPS_KEPT: Duration = Duration::from_secs(600);
/// 新工作树的准备命令最多运行多久，到了结束掉、照样启动程序
const PREP_WAIT: Duration = Duration::from_secs(30 * 60);

/// 设了环境变量 `FR_AGENT_LOG` 时把程序的原始输出记进日志（查驱动的问题用），每条最多 2000 字。
pub(crate) fn debug_log(agent: &str, text: &str) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("FR_AGENT_LOG").is_some()) {
        let cut: String = text.chars().take(2000).collect();
        eprintln!("[{agent}] {cut}");
    }
}

/// 1970 年以来的毫秒数。
pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 说的一句话（交给驱动的）。
pub(crate) struct Message {
    pub id: String,
    pub text: String,
    pub images: Vec<SavedImage>,
}

/// 存下的一张图。
pub(crate) struct SavedImage {
    pub image: Image,
    pub path: PathBuf,
    pub bytes: Vec<u8>,
}

/// 这句话怎么交给程序。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Delivery {
    /// 闲着：开始新的一轮
    Start,
    /// 干活时插进这一轮
    Steer,
    /// 干活时排队，这一轮完了再交给它（交出去时驱动调 [`Sink::delivered`]）
    Queue,
}

/// 启动驱动用的。
pub(crate) struct StartArgs {
    pub command: String,
    pub cwd: PathBuf,
    /// Kuai 的会话编号（`a…`）：设成程序的 `KUAI_TERM`，程序里运行的 `kuai` 认得出自己在哪个会话里
    /// （`--current`）。问模型、额度时起的没有
    pub term: String,
    pub model: String,
    pub effort: String,
    pub mode: String,
    /// 速度档（只有 Codex 用）；空着是程序的默认
    pub tier: String,
    /// 接着程序那边的这个会话
    pub resume: String,
}

/// 给程序多设的环境变量：会话编号（`KUAI_TERM`，见 [`StartArgs::term`]）。OpenCode 的服务几个会话
/// 共用，设不了。
pub(crate) fn kuai_env(start: &StartArgs) -> Vec<(&'static str, String)> {
    match start.term.is_empty() {
        true => Vec::new(),
        false => vec![("KUAI_TERM", start.term.clone())],
    }
}

/// 一家程序的驱动。方法里可以调 [`Sink`]。
pub(crate) trait Driver: Send + Sync {
    fn send(&self, message: &Message, how: Delivery) -> Result<()>;
    fn answer(&self, ask: &Ask, answer: &Answer) -> Result<()>;
    fn interrupt(&self) -> Result<()>;
    /// 换模型、思考深度、权限模式；换成了由驱动改 [`Info`]
    fn set(&self, set: &Set) -> Result<()>;
    /// 结束程序（不再调 [`Sink::exited`] 报错）
    fn kill(&self);
    /// 程序的进程号，和结束会话时它跟不跟着结束（OpenCode 几个会话共用一个服务，不结束）。休眠前看
    /// 它下面有没有命令在跑、占了多少内存。不知道是 None
    fn process(&self) -> Option<(u32, bool)> {
        None
    }
}

/// 盘上的 `meta.json`。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Meta {
    id: String,
    agent: Agent,
    #[serde(default)]
    command: String,
    #[serde(default)]
    key: String,
    #[serde(default)]
    cwd: String,
    /// 开出来的时刻（秒）
    #[serde(default)]
    created: u64,
    #[serde(default)]
    model: String,
    #[serde(default)]
    effort: String,
    #[serde(default)]
    mode: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    tier: String,
    #[serde(default)]
    session: String,
    #[serde(default)]
    title: String,
    /// 已经归档（目录留着，恢复时接着用）
    #[serde(default)]
    archived: bool,
    /// [`Info::resume`]：kuaid 重启后接着等
    #[serde(default, skip_serializing_if = "Option::is_none")]
    resume: Option<u64>,
    /// 用户关了「用量重置后自动继续」（最近一句话带来的）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    no_resume: bool,
    /// [`Info::work`]
    #[serde(default, skip_serializing_if = "String::is_empty")]
    work: String,
    /// [`Core::preface`]：kuaid 重启后照样垫上
    #[serde(default, skip_serializing_if = "String::is_empty")]
    preface: String,
    /// [`Core::made`]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    made: Option<fr_core::worktree::Made>,
}

struct Watcher {
    conn: u64,
    id: u64,
    out: Outbox,
}

struct Core {
    state: State,
    /// 驱动报的状态；有要回答的事时 [`Info::status`] 是 [`Status::Waiting`]
    base: Status,
    watchers: Vec<Watcher>,
    /// 改了、还没推出去的
    pending: Vec<Event>,
    flushing: bool,
    /// 现在是第几轮
    turn: u32,
    last_event: Instant,
    /// 最近一次程序干活（有输出、调工具）
    last_work: Option<Instant>,
    /// 程序这次启动的时刻：闲置从它和 `last_work` 里晚的那个算起（休眠，见 [`Session::doze`]）
    started: Option<Instant>,
    /// 最近一次有人看着（订阅着）的时候：看着的、刚看过的不休眠
    viewed: Option<Instant>,
    /// kuaid 自己编的编号用到几了
    next_local: u64,
    log: Option<File>,
    saved: Meta,
    closed: bool,
    /// 用量到上限后不自动继续
    no_resume: bool,
    /// 最近一次改文件、运行命令在哪个目录（变了才去认它在哪个工作树）
    last_dir: PathBuf,
    /// 交给程序的第一句话前面垫的：转交带过来的原对话（[`handoff::Carried::preface`]），交出去就没了
    preface: Option<String>,
    /// 为这个会话新建的工作树（[`Open::worktree`]，见 `crate::worktree`）
    made: Option<fr_core::worktree::Made>,
}

pub struct Session {
    pub id: String,
    pub agent: Agent,
    command: String,
    key: String,
    cwd: String,
    created: u64,
    /// 存在哪；单元测试里是 None
    dir: Option<PathBuf>,
    core: Mutex<Core>,
    driver: Mutex<Option<Arc<dyn Driver>>>,
    /// 正在启动程序（启动要一会儿，别的请求等它）
    starting: Mutex<()>,
    /// 排着队的话：交出去时成为一条
    queued_bodies: Mutex<HashMap<String, Body>>,
    /// 程序没在运行、代理没就绪时排着的事（见 [`Session::hold`]）
    held: Mutex<Hold>,
    /// 第几回等代理：点了取消加一，在等的线程看到变了就停下、不再碰会话
    wait_gen: AtomicU64,
}

/// 等代理时排着的事。
#[derive(Default)]
struct Hold {
    /// 有线程在等代理或在依次交出：这时说的话一律排在后面，先后不乱
    busy: bool,
    /// 已就绪、在依次交出：不能再取消
    ready: bool,
    /// 就绪后启动程序（新会话没带首条消息：读模型列表、命令）
    start: bool,
    /// 有人在等：一直等。只有自动继续排着的最多等 [`crate::proxy::background_limit`]
    patient: bool,
    /// 排着的话（列在 [`Info::queued`] 里），就绪后依次交给程序
    items: Vec<Held>,
    /// 新工作树的准备命令（[`fr_core::store::WorktreeSetup::prep`]）：先运行它，再等代理、启动程序
    prep: Option<String>,
}

/// 等代理时排着的一句话。
struct Held {
    /// [`Info::queued`] 里的编号
    id: String,
    text: String,
    images: Vec<SavedImage>,
}

/// 驱动改会话用的。会话没了就什么也不做。
#[derive(Clone)]
pub(crate) struct Sink(Weak<Session>);

impl Sink {
    fn with<R>(&self, f: impl FnOnce(&Arc<Session>, &mut Core) -> R) -> Option<R> {
        let session = self.0.upgrade()?;
        let mut core = lock(&session.core);
        if core.closed {
            return None;
        }
        let result = f(&session, &mut core);
        Some(result)
    }

    pub fn emit(&self, events: Vec<Event>) {
        self.with(|session, core| session.apply(core, events));
    }

    /// 新的一条，或者换掉同编号的。
    pub fn item(&self, item: Item) {
        self.emit(vec![Event::Item(Box::new(item))]);
    }

    pub fn append(&self, id: &str, text: &str) {
        if text.is_empty() {
            return;
        }
        self.emit(vec![Event::Append {
            id: id.to_string(),
            text: text.to_string(),
        }]);
    }

    /// 改信息（状态用 [`Self::status`]）。
    pub fn info(&self, change: impl FnOnce(&mut Info)) {
        self.with(|session, core| {
            let mut info = core.state.info.clone();
            change(&mut info);
            if info != core.state.info {
                session.apply(core, vec![Event::Info(Box::new(info))]);
            }
        });
    }

    /// 程序报的能力。存一份到盘上：kuaid 重启后程序还没起来时，模型列表照样能列。
    pub fn caps(&self, caps: Caps) {
        self.with(|session, core| {
            if caps != core.state.caps {
                if let Some(dir) = &session.dir
                    && let Ok(text) = serde_json::to_vec(&caps)
                {
                    let _ = write_atomic(&dir.join("caps.json"), &text);
                }
                session.apply(core, vec![Event::Caps(Box::new(caps))]);
            }
        });
    }

    pub fn ask(&self, ask: Ask) {
        self.emit(vec![Event::Ask(Box::new(ask))]);
    }

    pub fn answered(&self, id: &str) {
        self.with(|session, core| {
            if core.state.asks.iter().any(|ask| ask.id == id) {
                session.apply(core, vec![Event::Answered { id: id.to_string() }]);
            }
        });
    }

    pub fn status(&self, status: Status) {
        self.with(|session, core| {
            core.base = status;
            session.apply(core, Vec::new());
        });
    }

    /// 这一条现在的样子。
    pub fn get(&self, id: &str) -> Option<Item> {
        self.with(|_, core| core.state.item(id).cloned()).flatten()
    }

    /// 现在的信息。
    pub fn current(&self) -> Info {
        self.with(|_, core| core.state.info.clone())
            .unwrap_or_default()
    }

    /// 现在是第几轮。
    pub fn turn(&self) -> u32 {
        self.with(|_, core| core.turn).unwrap_or(0)
    }

    /// kuaid 自己编一个编号。
    pub fn local_id(&self) -> String {
        self.with(|_, core| {
            core.next_local += 1;
            format!("k{}", core.next_local)
        })
        .unwrap_or_default()
    }

    /// 一条新的（现在开始、属于这一轮）。
    pub fn new_item(&self, id: impl Into<String>, status: ItemStatus, body: Body) -> Item {
        Item {
            id: id.into(),
            turn: self.turn(),
            at: now_ms(),
            end: None,
            status,
            body,
        }
    }

    /// 程序自己开始了一轮（排队的话交出去了、程序自己接着干）：没在一轮里就开一轮。
    pub fn begin_turn(&self) {
        self.with(|session, core| {
            if core.state.info.turn.is_none() {
                core.turn += 1;
                core.base = Status::Running;
                let mut info = core.state.info.clone();
                info.turn = Some(now_ms());
                session.apply(core, vec![Event::Info(Box::new(info))]);
            }
        });
    }

    /// 这一轮结束：加一条 [`Body::Turn`]，还在跑的条按结束的样子收尾，回到闲着。
    pub fn end_turn(&self, end: TurnEnd) {
        self.with(|session, core| {
            let Some(started) = core.state.info.turn else {
                return;
            };
            let now = now_ms();
            let mut events = finish_running(core, now, end);
            core.next_local += 1;
            events.push(Event::Item(Box::new(Item {
                id: format!("k{}", core.next_local),
                turn: core.turn,
                at: now,
                end: Some(now),
                status: ItemStatus::Done,
                body: Body::Turn {
                    ms: now.saturating_sub(started),
                    outcome: end,
                },
            })));
            let mut info = core.state.info.clone();
            info.turn = None;
            events.push(Event::Info(Box::new(info)));
            core.base = Status::Idle;
            session.apply(core, events);
        });
    }

    /// 用量到上限了，`resets`（1970 年以来的秒数）重置：过一会儿自动接着做。
    pub fn limit_reset(&self, resets: u64) {
        self.resume_at(resets + RESUME_MARGIN);
    }

    /// 到 `at`（1970 年以来的秒数）自动发一句「继续」。已经过了的不记。
    pub fn resume_at(&self, at: u64) {
        let Some(session) = self.0.upgrade() else {
            return;
        };
        if at <= now_ms() / 1000 || lock(&session.core).no_resume {
            return;
        }
        self.info(|info| info.resume = Some(at));
        session.arm();
    }

    /// 排着队的这句话交给程序了：从队里拿出来，成为新一轮的第一句。
    pub fn delivered(&self, id: &str) {
        self.with(|session, core| {
            let Some(at) = core.state.info.queued.iter().position(|q| q.id == id) else {
                return;
            };
            let mut info = core.state.info.clone();
            info.queued.remove(at);
            let mut events = Vec::new();
            if info.turn.is_none() {
                core.turn += 1;
                info.turn = Some(now_ms());
                core.base = Status::Running;
            }
            events.push(Event::Info(Box::new(info)));
            if let Some(item) = session.take_queued_item(id, core.turn) {
                events.push(Event::Item(Box::new(item)));
            }
            session.apply(core, events);
        });
    }

    /// 程序退出了。`error` 是没料到的退出时的原因（被 [`Driver::kill`] 的不调）。
    pub fn exited(&self, error: Option<String>) {
        let Some(session) = self.0.upgrade() else {
            return;
        };
        *lock(&session.driver) = None;
        let mut core = lock(&session.core);
        if core.closed {
            return;
        }
        let now = now_ms();
        let mut events = finish_running(&mut core, now, TurnEnd::Failed);
        let mut info = core.state.info.clone();
        if let Some(error) = &error {
            core.next_local += 1;
            events.push(Event::Item(Box::new(Item {
                id: format!("k{}", core.next_local),
                turn: core.turn,
                at: now,
                end: Some(now),
                status: ItemStatus::Failed,
                body: Body::Error {
                    text: error.clone(),
                },
            })));
            info.error = error.clone();
        }
        info.turn = None;
        info.queued.clear();
        events.push(Event::Info(Box::new(info)));
        for ask in core.state.asks.clone() {
            events.push(Event::Answered { id: ask.id });
        }
        core.base = match error {
            Some(_) => Status::Failed,
            None => Status::Stopped,
        };
        session.apply(&mut core, events);
    }
}

/// 这一条是在哪个目录里干的：改的文件所在的目录、命令的工作目录。
fn item_dir(item: &Item, cwd: &str) -> Option<PathBuf> {
    match &item.body {
        Body::Edit { files, .. } => {
            let path = PathBuf::from(&files.last()?.path);
            let path = match path.is_absolute() {
                true => path,
                false => Path::new(cwd).join(path),
            };
            path.parent().map(Path::to_path_buf)
        }
        Body::Command { cwd: dir, .. } if !dir.is_empty() => Some(PathBuf::from(dir)),
        _ => None,
    }
}

/// 目录在哪个工作树里：工作树的根、仓库各工作树共用的 `.git` 目录。不在仓库里、目录不在是 None。
fn worktree_of(dir: &Path) -> Option<(String, String)> {
    let args = [
        "rev-parse",
        "--path-format=absolute",
        "--show-toplevel",
        "--git-common-dir",
    ];
    let out = fr_core::git::run(dir, &args).ok()?;
    let text = String::from_utf8_lossy(&out);
    let mut lines = text.lines().map(str::trim);
    Some((lines.next()?.to_string(), lines.next()?.to_string()))
}

/// 两个路径是不是同一个（Windows 上不分大小写、斜杠）。
fn same_path(a: &str, b: &str) -> bool {
    let norm = |path: &str| {
        let path = path.replace('\\', "/");
        let path = path.trim_end_matches('/').to_string();
        match cfg!(windows) {
            true => path.to_lowercase(),
            false => path,
        }
    };
    norm(a) == norm(b)
}

/// 还在跑的条按一轮结束的样子收尾。
fn finish_running(core: &mut Core, now: u64, end: TurnEnd) -> Vec<Event> {
    let status = match end {
        TurnEnd::Done => ItemStatus::Done,
        TurnEnd::Failed => ItemStatus::Failed,
        _ => ItemStatus::Stopped,
    };
    core.state
        .items
        .iter()
        .filter(|item| item.running())
        .map(|item| {
            let mut item = item.clone();
            item.status = status;
            item.end = Some(now);
            Event::Item(Box::new(item))
        })
        .collect()
}

impl Session {
    fn sink(self: &Arc<Self>) -> Sink {
        Sink(Arc::downgrade(self))
    }

    /// 照着改、记下、攒着推出去。
    fn apply(self: &Arc<Self>, core: &mut Core, events: Vec<Event>) {
        for event in events {
            let logged = match &event {
                Event::Item(item) if !item.running() => Some((**item).clone()),
                _ => None,
            };
            let work = matches!(
                &event,
                Event::Append { .. } | Event::Item(_) | Event::Ask(_)
            );
            if core.state.apply(event.clone()) == Changed::Nothing {
                continue;
            }
            core.last_event = Instant::now();
            if work {
                core.last_work = Some(Instant::now());
            }
            if let Some(item) = logged {
                self.log_item(core, &item);
                // 转交搬过来的不认工作树（原会话的 `work` 照抄）
                if !item.carried() {
                    self.follow(core, &item);
                }
            }
            core.pending.push(event);
        }
        // 状态：有要回答的事是等确认
        let status = match core.state.asks.is_empty() {
            true => core.base,
            false => Status::Waiting,
        };
        if status != core.state.info.status {
            let mut info = core.state.info.clone();
            info.status = status;
            core.state.info = info.clone();
            core.pending.push(Event::Info(Box::new(info)));
        }
        self.save_meta(core);
        if !core.pending.is_empty() && !core.flushing {
            core.flushing = true;
            let session = Arc::downgrade(self);
            std::thread::spawn(move || {
                std::thread::sleep(FLUSH_DELAY);
                if let Some(session) = session.upgrade() {
                    let mut core = lock(&session.core);
                    core.flushing = false;
                    flush(&mut core);
                }
            });
        }
    }

    /// 程序在哪个工作树里干活：改的文件、命令的工作目录换了地方，就认一下它在哪个工作树；是这个
    /// 仓库的另一个工作树就记进 [`Info::work`]，回到 `cwd` 那个就清掉。别的仓库、不是仓库的不管。
    fn follow(self: &Arc<Self>, core: &mut Core, item: &Item) {
        let Some(dir) = item_dir(item, &self.cwd) else {
            return;
        };
        if core.last_dir == dir {
            return;
        }
        core.last_dir = dir.clone();
        let weak = Arc::downgrade(self);
        let cwd = self.cwd.clone();
        std::thread::spawn(move || {
            let Some((top, common)) = worktree_of(&dir) else {
                return;
            };
            let Some((home, home_common)) = worktree_of(Path::new(&cwd)) else {
                return;
            };
            if !same_path(&common, &home_common) {
                return;
            }
            let work = match same_path(&top, &home) {
                true => String::new(),
                false => crate::dirs::shown(&top),
            };
            let Some(session) = weak.upgrade() else {
                return;
            };
            // 等的时候又换了地方：以后来的为准
            if lock(&session.core).last_dir != dir {
                return;
            }
            session.sink().info(|info| info.work = work.clone());
        });
    }

    fn log_item(&self, core: &mut Core, item: &Item) {
        let Some(dir) = &self.dir else {
            return;
        };
        if core.log.is_none() {
            core.log = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("items.jsonl"))
                .ok();
        }
        if let Some(log) = &mut core.log
            && let Ok(mut line) = serde_json::to_vec(item)
        {
            line.push(b'\n');
            let _ = log.write_all(&line);
        }
    }

    fn meta(&self, core: &Core) -> Meta {
        let info = &core.state.info;
        Meta {
            id: self.id.clone(),
            agent: self.agent,
            command: self.command.clone(),
            key: self.key.clone(),
            cwd: self.cwd.clone(),
            created: self.created,
            model: info.model.clone(),
            effort: info.effort.clone(),
            mode: info.mode.clone(),
            tier: info.tier.clone(),
            session: info.session.clone(),
            title: info.title.clone(),
            // 在跑的会话都没归档（从归档恢复的也写回 false）；归档时 `close` 另写一份 true 的
            archived: false,
            resume: info.resume,
            no_resume: core.no_resume,
            work: info.work.clone(),
            preface: core.preface.clone().unwrap_or_default(),
            made: core.made.clone(),
        }
    }

    /// 用户设置里「用量重置后自动继续」关没关（跟着他最近说的一句话）。
    fn set_no_resume(&self, no_resume: bool) {
        let mut core = lock(&self.core);
        if core.no_resume != no_resume {
            core.no_resume = no_resume;
            self.save_meta(&mut core);
        }
    }

    /// 等到 [`Info::resume`] 的时刻替用户发一句「继续」。等的时候时刻改了、取消了、会话结束了就不发。
    fn arm(self: &Arc<Self>) {
        let Some(at) = lock(&self.core).state.info.resume else {
            return;
        };
        let weak = Arc::downgrade(self);
        std::thread::spawn(move || {
            loop {
                let now = now_ms() / 1000;
                if now < at {
                    std::thread::sleep(Duration::from_secs((at - now).min(RESUME_POLL)));
                }
                let Some(session) = weak.upgrade() else {
                    return;
                };
                let now = now_ms() / 1000;
                {
                    let mut core = lock(&session.core);
                    if core.closed || core.state.info.resume != Some(at) {
                        return;
                    }
                    if now < at {
                        continue;
                    }
                    let mut info = core.state.info.clone();
                    info.resume = None;
                    session.apply(&mut core, vec![Event::Info(Box::new(info))]);
                }
                // 开机后到点的：代理可能还没起来，最多等它 10 分钟
                if now - at <= RESUME_STALE
                    && let Err(err) = session.send_as(tr("继续").to_string(), Vec::new(), true)
                {
                    debug_log("resume", &format!("{} {err:#}", session.id));
                }
                return;
            }
        });
    }

    fn save_meta(&self, core: &mut Core) {
        let meta = self.meta(core);
        if meta == core.saved {
            return;
        }
        if let Some(dir) = &self.dir
            && let Ok(text) = serde_json::to_vec_pretty(&meta)
        {
            let _ = write_atomic(&dir.join("meta.json"), &text);
        }
        core.saved = meta;
    }

    /// 排着队的那句话成为一条（图从盘上的记录里认）。
    fn take_queued_item(&self, id: &str, turn: u32) -> Option<Item> {
        let body = lock(&self.queued_bodies).remove(id)?;
        let now = now_ms();
        Some(Item {
            id: id.to_string(),
            turn,
            at: now,
            end: Some(now),
            status: ItemStatus::Done,
            body,
        })
    }

    /// 程序没在运行就启动它（接着程序那边的会话）。
    fn driver(self: &Arc<Self>) -> Result<Arc<dyn Driver>> {
        if let Some(driver) = lock(&self.driver).clone() {
            return Ok(driver);
        }
        let _starting = lock(&self.starting);
        if let Some(driver) = lock(&self.driver).clone() {
            return Ok(driver);
        }
        let args = {
            let mut core = lock(&self.core);
            if core.closed {
                return Err(ApiError::not_found(tr("会话已结束")));
            }
            core.base = Status::Starting;
            let mut info = core.state.info.clone();
            info.error.clear();
            info.slept = false;
            info.handed = false;
            self.apply(&mut core, vec![Event::Info(Box::new(info.clone()))]);
            StartArgs {
                command: self.command.clone(),
                cwd: PathBuf::from(&self.cwd),
                term: self.id.clone(),
                model: info.model,
                effort: info.effort,
                mode: info.mode,
                tier: info.tier,
                resume: info.session,
            }
        };
        let sink = self.sink();
        let started = match self.agent {
            Agent::Claude => claude::start(sink.clone(), &args),
            Agent::Codex => codex::start(sink.clone(), &args),
            Agent::OpenCode => opencode::start(sink.clone(), &args),
            Agent::Agy => acp::start(sink.clone(), &args),
        };
        match started {
            Ok(driver) => {
                lock(&self.core).started = Some(Instant::now());
                *lock(&self.driver) = Some(driver.clone());
                Ok(driver)
            }
            Err(err) => {
                let text = format!("{err:#}");
                sink.info(|info| info.error = text.clone());
                sink.status(Status::Failed);
                Err(err)
            }
        }
    }

    fn save_images(&self, images: &[NewImage]) -> Result<Vec<SavedImage>> {
        let mut saved = Vec::new();
        for (n, image) in images.iter().enumerate() {
            let bytes = fr_core::b64::decode(&image.data).context(tr("图片数据无效"))?;
            if bytes.len() > fr_core::agent::IMAGE_MAX {
                bail!(tr("图片过大"));
            }
            let ext = match image.mime.as_str() {
                "image/png" => "png",
                "image/jpeg" | "image/jpg" => "jpg",
                "image/gif" => "gif",
                "image/webp" => "webp",
                _ => bail!(tr("不支持的图片格式")),
            };
            let id = format!("{}-{n}.{ext}", now_ms());
            let path = match &self.dir {
                Some(dir) => {
                    let path = dir.join("img").join(&id);
                    std::fs::create_dir_all(dir.join("img"))?;
                    std::fs::write(&path, &bytes)?;
                    path
                }
                None => PathBuf::from(&id),
            };
            saved.push(SavedImage {
                image: Image {
                    id,
                    mime: image.mime.clone(),
                    name: image.name.clone(),
                },
                path,
                bytes,
            });
        }
        Ok(saved)
    }

    /// 说一句话。程序没在运行、设了代理还没就绪时先排着，等代理就绪再启动程序交给它（一直等）。
    fn send(self: &Arc<Self>, text: String, images: Vec<SavedImage>) -> Result<()> {
        self.send_as(text, images, false)
    }

    /// 同 [`Self::send`]；`background`（自动继续）的等代理最多等 [`crate::proxy::background_limit`]。
    fn send_as(
        self: &Arc<Self>,
        text: String,
        images: Vec<SavedImage>,
        background: bool,
    ) -> Result<()> {
        match self.hold(text, images, background) {
            Some((text, images)) => self.deliver(text, images),
            None => Ok(()),
        }
    }

    /// 新会话没带首条消息：启动程序（读模型列表、命令）。设了代理还没就绪的等它就绪再启动（一直等）。
    fn start(self: &Arc<Self>) -> Result<()> {
        {
            let mut hold = lock(&self.held);
            if hold.busy || hold.prep.is_some() || crate::proxy::blocked().is_some() {
                hold.start = true;
                hold.patient = true;
                self.wait_once(&mut hold);
                return Ok(());
            }
        }
        self.driver().map(|_| ())
    }

    /// 程序没在运行、设了代理还没就绪，或者已经有排着的：这句话排进 [`Info::queued`]，没在等的起一个
    /// 线程等代理（[`Self::wait_proxy`]），返回 None。不用等的原样还回来。
    fn hold(
        self: &Arc<Self>,
        text: String,
        images: Vec<SavedImage>,
        background: bool,
    ) -> Option<(String, Vec<SavedImage>)> {
        let mut hold = lock(&self.held);
        let ready = lock(&self.driver).is_some() || crate::proxy::blocked().is_none();
        if !hold.busy && hold.prep.is_none() && ready {
            return Some((text, images));
        }
        let id = {
            let mut core = lock(&self.core);
            core.next_local += 1;
            let id = format!("u{}", core.next_local);
            let mut info = core.state.info.clone();
            info.queued.push(Queued {
                id: id.clone(),
                text: text.clone(),
                images: images.len(),
            });
            info.error.clear();
            info.resume = None;
            if info.title.is_empty() {
                info.title = default_title(&text);
            }
            self.apply(&mut core, vec![Event::Info(Box::new(info))]);
            id
        };
        hold.items.push(Held { id, text, images });
        hold.patient |= !background;
        self.wait_once(&mut hold);
        None
    }

    /// 没有线程在等代理就起一个（[`Self::wait_proxy`]）。
    fn wait_once(self: &Arc<Self>, hold: &mut Hold) {
        if hold.busy {
            return;
        }
        hold.busy = true;
        let round = self.wait_gen.load(Ordering::SeqCst);
        let session = self.clone();
        std::thread::spawn(move || session.wait_proxy(round));
    }

    /// 等代理就绪（见 [`crate::proxy::wait_ready`]），再依次交出排着的话（要启动的先启动）。超时的
    /// 不交、记下原因；会话关了的作罢；取消了的由 [`Self::cancel_wait`] 收拾，这里不再碰。
    fn wait_proxy(self: &Arc<Self>, round: u64) {
        let prep = lock(&self.held).prep.take();
        if let Some(prep) = prep {
            self.run_prep(&prep);
        }
        let begun = Instant::now();
        let mut timed_out = false;
        let waited = crate::proxy::wait_ready(
            self.agent.label(),
            None,
            || {
                if self.wait_gen.load(Ordering::SeqCst) != round || lock(&self.core).closed {
                    return true;
                }
                timed_out = !lock(&self.held).patient
                    && begun.elapsed() >= crate::proxy::background_limit();
                timed_out
            },
            |wait| {
                let mut core = lock(&self.core);
                if self.wait_gen.load(Ordering::SeqCst) != round {
                    return;
                }
                let mut info = core.state.info.clone();
                if wait.is_some() {
                    core.base = Status::Starting;
                }
                info.wait = wait;
                self.apply(&mut core, vec![Event::Info(Box::new(info))]);
            },
        );
        let start = {
            let mut hold = lock(&self.held);
            if self.wait_gen.load(Ordering::SeqCst) != round {
                return;
            }
            if waited != crate::proxy::Waited::Ready {
                let items = std::mem::take(&mut *hold).items;
                drop(hold);
                self.drop_held(&items, timed_out);
                return;
            }
            hold.ready = true;
            std::mem::take(&mut hold.start)
        };
        if start && let Err(err) = self.driver() {
            debug_log("proxy", &format!("{} {err:#}", self.id));
        }
        loop {
            let next = {
                let mut hold = lock(&self.held);
                if hold.items.is_empty() {
                    *hold = Hold::default();
                    return;
                }
                hold.items.remove(0)
            };
            self.drop_held(std::slice::from_ref(&next), false);
            if let Err(err) = self.deliver(next.text, next.images) {
                debug_log("proxy", &format!("{} {err:#}", self.id));
                let items = std::mem::take(&mut *lock(&self.held)).items;
                self.drop_held(&items, false);
                return;
            }
        }
    }

    /// 新工作树的准备命令：在会话的目录里像在终端里那样运行（`crate::launch_env::check`，最多
    /// [`PREP_WAIT`]），前后在会话里写一条提示（同一条，运行完改成结果）。失败了照样启动程序。
    fn run_prep(self: &Arc<Self>, prep: &str) {
        let id = {
            let mut core = lock(&self.core);
            core.base = Status::Starting;
            let text = fr_core::tf!("正在运行准备命令：{command}", command = prep);
            self.note(&mut core, None, text, false)
        };
        let ran = crate::launch_env::check(prep, &[], Path::new(&self.cwd), PREP_WAIT);
        let (text, warn) = match ran {
            Ok(out) if out.code == Some(0) => (
                fr_core::tf!("准备命令已完成：{command}", command = prep),
                false,
            ),
            Ok(out) => {
                let code = out.code.map_or("-".to_string(), |code| code.to_string());
                let last = out
                    .stderr
                    .trim()
                    .lines()
                    .last()
                    .unwrap_or_default()
                    .to_string();
                let mut text = fr_core::tf!(
                    "准备命令失败（退出码 {code}）：{command}",
                    code = code.as_str(),
                    command = prep
                );
                if !last.is_empty() {
                    text.push('\n');
                    text.push_str(&last);
                }
                (text, true)
            }
            Err(err) => (
                fr_core::tf!("准备命令失败：{err}", err = format!("{err:#}")),
                true,
            ),
        };
        let mut core = lock(&self.core);
        self.note(&mut core, Some(id), text, warn);
    }

    /// 写一条提示（给了 `id` 的改那一条），不算干活。返回它的编号。
    fn note(
        self: &Arc<Self>,
        core: &mut Core,
        id: Option<String>,
        text: String,
        warn: bool,
    ) -> String {
        let id = id.unwrap_or_else(|| {
            core.next_local += 1;
            format!("k{}", core.next_local)
        });
        let now = now_ms();
        let item = Item {
            id: id.clone(),
            turn: core.turn,
            at: now,
            end: Some(now),
            status: ItemStatus::Done,
            body: Body::Notice { text, warn },
        };
        self.apply_quiet(core, vec![Event::Item(Box::new(item))]);
        id
    }

    /// 记下为它新建的工作树（[`Core::made`]）；拷不了的文件写一条提示。
    fn set_made(self: &Arc<Self>, made: fr_core::worktree::Made, failed: &[String]) {
        let mut core = lock(&self.core);
        core.made = Some(made);
        if !failed.is_empty() {
            let text = fr_core::tf!(
                "以下文件未能拷进新工作树：{files}",
                files = failed.join(tr("；"))
            );
            self.note(&mut core, None, text, true);
        }
        self.save_meta(&mut core);
    }

    /// 排着的这几句从 [`Info::queued`] 里拿掉（要交出去了，或者作罢了）。`timed_out`：等代理超时，
    /// 会话里写上原因。
    fn drop_held(self: &Arc<Self>, items: &[Held], timed_out: bool) {
        if items.is_empty() && !timed_out {
            return;
        }
        let mut core = lock(&self.core);
        let mut info = core.state.info.clone();
        info.queued
            .retain(|queued| !items.iter().any(|held| held.id == queued.id));
        if timed_out {
            let proxy = crate::proxy::current().map(|proxy| proxy.addr());
            info.error = crate::proxy::timed_out(&proxy.unwrap_or_default());
            core.base = Status::Failed;
        }
        self.apply(&mut core, vec![Event::Info(Box::new(info))]);
    }

    /// `session.cancel_launch`：不再等代理，程序不启动；排着的话（原文）还回去，客户端放回输入框。
    fn cancel_wait(self: &Arc<Self>) -> Result<Vec<String>> {
        let mut hold = lock(&self.held);
        if !hold.busy || hold.ready {
            bail!(ApiError::new(
                fr_core::protocol::ErrorCode::Conflict,
                tr("未在等待代理")
            ));
        }
        let items = std::mem::take(&mut *hold).items;
        let mut core = lock(&self.core);
        self.wait_gen.fetch_add(1, Ordering::SeqCst);
        let mut info = core.state.info.clone();
        info.queued
            .retain(|queued| !items.iter().any(|held| held.id == queued.id));
        info.wait = None;
        core.base = Status::Stopped;
        self.apply(&mut core, vec![Event::Info(Box::new(info))]);
        Ok(items.into_iter().map(|held| held.text).collect())
    }

    /// 交给程序（没在运行就启动它）。
    fn deliver(self: &Arc<Self>, text: String, images: Vec<SavedImage>) -> Result<()> {
        let driver = self.driver()?;
        let id = {
            let mut core = lock(&self.core);
            core.next_local += 1;
            format!("u{}", core.next_local)
        };
        let body = Body::User {
            text: text.clone(),
            images: images.iter().map(|saved| saved.image.clone()).collect(),
        };
        let how = {
            let mut core = lock(&self.core);
            // 拿到驱动以后刚休眠了（程序已结束）：重新启动再交
            if !(lock(&self.driver).as_ref()).is_some_and(|now| Arc::ptr_eq(now, &driver)) {
                drop(core);
                return self.deliver(text, images);
            }
            let busy = matches!(core.base, Status::Running) || !core.state.asks.is_empty();
            let how = match (busy, core.state.caps.steer) {
                (false, _) => Delivery::Start,
                (true, true) => Delivery::Steer,
                (true, false) => Delivery::Queue,
            };
            let mut info = core.state.info.clone();
            let mut events = Vec::new();
            match how {
                Delivery::Queue => {
                    info.queued.push(Queued {
                        id: id.clone(),
                        text: text.clone(),
                        images: images.len(),
                    });
                    lock(&self.queued_bodies).insert(id.clone(), body);
                }
                Delivery::Start | Delivery::Steer => {
                    if how == Delivery::Start {
                        core.turn += 1;
                        info.turn = Some(now_ms());
                        core.base = Status::Running;
                    }
                    let now = now_ms();
                    events.push(Event::Item(Box::new(Item {
                        id: id.clone(),
                        turn: core.turn,
                        at: now,
                        end: Some(now),
                        status: ItemStatus::Done,
                        body,
                    })));
                }
            }
            info.error.clear();
            // 说了话就不用到点替他说了
            info.resume = None;
            // 程序没给标题（Claude）：先用第一句话，程序之后起了名字再换
            if info.title.is_empty() {
                info.title = default_title(&text);
            }
            events.insert(0, Event::Info(Box::new(info)));
            let preface = core.preface.take();
            self.apply(&mut core, events);
            (how, preface)
        };
        let (how, preface) = how;
        let text = match &preface {
            Some(preface) => format!("{preface}\n{text}"),
            None => text,
        };
        let message = Message { id, text, images };
        if let Err(err) = driver.send(&message, how) {
            // 没交出去：这一轮算失败，垫的下次再垫
            if let Some(preface) = preface {
                let mut core = lock(&self.core);
                core.preface = Some(preface);
                self.save_meta(&mut core);
            }
            self.sink().end_turn(TurnEnd::Failed);
            return Err(err);
        }
        Ok(())
    }

    /// 闲置够久就休眠：结束程序，会话留着（[`Status::Stopped`]、[`Info::slept`]），下一句话时接着
    /// 程序那边的会话（[`Self::driver`]）。程序下面有命令在跑（后台任务，见
    /// [`crate::term::commands_running`]）的不休眠。会话里加一条提示：闲置了多久、释放了多少内存；
    /// 这条不算干活、不算新输出（列表里不显示待查看）。`minutes` 是设置里的闲置时长（写进提示）。
    fn doze(
        self: &Arc<Self>,
        after: Duration,
        minutes: u32,
        procs: &mut Option<Procs>,
        keep: &dyn Fn(&str, u64) -> bool,
    ) -> bool {
        if lock(&self.held).busy || keep(&self.id, self.created) {
            return false;
        }
        {
            // 开着的（有人订阅着）、刚看过的不休眠
            let mut core = lock(&self.core);
            let now = Instant::now();
            if core.watchers.iter().any(|watcher| !watcher.out.is_closed()) {
                core.viewed = Some(now);
                return false;
            }
            if core.viewed.is_some_and(|at| now.duration_since(at) < after) {
                return false;
            }
        }
        let Some(driver) = lock(&self.driver).clone() else {
            return false;
        };
        if !dozy(&lock(&self.core), after) {
            return false;
        }
        let process = driver.process();
        let procs = procs.get_or_insert_with(Procs::take);
        if let Some((pid, _)) = process
            && crate::term::commands_running(procs, pid)
        {
            return false;
        }
        let freed = (process.filter(|(_, own)| *own))
            .and_then(|(pid, _)| crate::term::tree_memory(procs, pid));
        {
            let mut core = lock(&self.core);
            let mut slot = lock(&self.driver);
            // 量的时候说了话、程序退出了：作罢
            if !dozy(&core, after) || !(slot.as_ref()).is_some_and(|now| Arc::ptr_eq(now, &driver))
            {
                return false;
            }
            *slot = None;
            drop(slot);
            let span = fr_core::store::sleep_text(minutes);
            let text = match freed {
                Some(bytes) => fr_core::tf!(
                    "闲置 {span}，已休眠 · 释放 {size}",
                    span = span.as_str(),
                    size = fr_core::files::human_size(bytes)
                ),
                None => fr_core::tf!("闲置 {span}，已休眠", span = span.as_str()),
            };
            let now = now_ms();
            core.next_local += 1;
            let item = Item {
                id: format!("k{}", core.next_local),
                turn: core.turn,
                at: now,
                end: Some(now),
                status: ItemStatus::Done,
                body: Body::Notice { text, warn: false },
            };
            let mut info = core.state.info.clone();
            info.slept = true;
            core.base = Status::Stopped;
            self.apply_quiet(
                &mut core,
                vec![Event::Item(Box::new(item)), Event::Info(Box::new(info))],
            );
        }
        driver.kill();
        crate::daemon::log(&format!("对话会话 {} 闲置 {minutes} 分钟，已休眠", self.id));
        true
    }

    /// 同 [`Self::apply`]，但不算干活、不算新输出：休眠、转交写的提示（列表里不因此显示待查看）。
    fn apply_quiet(self: &Arc<Self>, core: &mut Core, events: Vec<Event>) {
        let (work, event) = (core.last_work, core.last_event);
        self.apply(core, events);
        core.last_work = work;
        core.last_event = event;
    }

    /// 转交出去了（[`Agents::open`] 带 `from`）：结束程序，会话留着（[`Info::handed`]，再说话就在
    /// 这里接着），写一句转给了哪家；这一轮按停下收尾，不再到点自动继续，排着的话作罢。
    fn retire(self: &Arc<Self>, to: Agent) {
        // 正在启动的等它起来再结束，不然起来以后又在跑
        let _starting = lock(&self.starting);
        {
            let mut hold = lock(&self.held);
            if hold.busy {
                self.wait_gen.fetch_add(1, Ordering::SeqCst);
                *hold = Hold::default();
            }
        }
        let driver = lock(&self.driver).take();
        {
            let mut core = lock(&self.core);
            let now = now_ms();
            let mut events = finish_running(&mut core, now, TurnEnd::Stopped);
            if let Some(started) = core.state.info.turn {
                core.next_local += 1;
                events.push(Event::Item(Box::new(Item {
                    id: format!("k{}", core.next_local),
                    turn: core.turn,
                    at: now,
                    end: Some(now),
                    status: ItemStatus::Done,
                    body: Body::Turn {
                        ms: now.saturating_sub(started),
                        outcome: TurnEnd::Stopped,
                    },
                })));
            }
            core.next_local += 1;
            events.push(Event::Item(Box::new(Item {
                id: format!("k{}", core.next_local),
                turn: core.turn,
                at: now,
                end: Some(now),
                status: ItemStatus::Done,
                body: Body::Notice {
                    text: fr_core::tf!("已转交给 {program}", program = to.label()),
                    warn: false,
                },
            })));
            let mut info = core.state.info.clone();
            info.handed = true;
            info.turn = None;
            info.queued.clear();
            info.resume = None;
            info.wait = None;
            events.push(Event::Info(Box::new(info)));
            for ask in core.state.asks.clone() {
                events.push(Event::Answered { id: ask.id });
            }
            core.base = Status::Stopped;
            self.apply_quiet(&mut core, events);
        }
        lock(&self.queued_bodies).clear();
        if let Some(driver) = driver {
            driver.kill();
        }
    }

    fn list_info(&self) -> TermInfo {
        let core = lock(&self.core);
        let info = &core.state.info;
        let last = session_last(&core.state.items);
        let created = UNIX_EPOCH + Duration::from_secs(self.created);
        TermInfo {
            term: self.id.clone(),
            kind: fr_core::protocol::SessionKind::Chat,
            key: self.key.clone(),
            cwd: self.cwd.clone(),
            title: (!info.title.is_empty()).then(|| info.title.clone()),
            cols: 0,
            rows: 0,
            alive: true,
            attached: core.watchers.len(),
            age: SystemTime::now()
                .duration_since(created)
                .map_or(0, |age| age.as_secs()),
            idle_ms: Some(core.last_event.elapsed().as_millis() as u64),
            work_ms: core.last_work.map(|at| at.elapsed().as_millis() as u64),
            last,
            programs: None,
            agent: Some(info.brief()),
            ssh: None,
            wait: info.wait.clone(),
            made: core.made.clone(),
            // 起的名字、列表里写的名字由登记表填（见 `crate::names`）
            ..TermInfo::default()
        }
    }
}

/// 会话闲着够久、能休眠：程序闲着（没在干活、没有要回答的、没有排着的话），说过话、有程序那边的会话号
/// （接得上），`after` 以内没干过活（从程序这次启动和最近一次干活里晚的那个算起）。
fn dozy(core: &Core, after: Duration) -> bool {
    let info = &core.state.info;
    let since = core.last_work.into_iter().chain(core.started).max();
    core.base == Status::Idle
        && core.state.asks.is_empty()
        && info.queued.is_empty()
        && info.turn.is_none()
        && !info.session.is_empty()
        && (core.state.items.iter().rev()).any(|item| matches!(item.body, Body::User { .. }))
        && since.is_some_and(|at| at.elapsed() >= after)
}

/// 休眠：多久看一次、设置里的一分钟实际多长。测试设 `FR_KUAID_SLEEP_FAST`：0.3 秒看一次，一分钟算一秒。
fn sleep_timing() -> (Duration, Duration) {
    static TIMING: std::sync::OnceLock<(Duration, Duration)> = std::sync::OnceLock::new();
    *TIMING.get_or_init(|| match std::env::var_os("FR_KUAID_SLEEP_FAST") {
        Some(_) => (Duration::from_millis(300), Duration::from_secs(1)),
        None => (Duration::from_secs(60), Duration::from_secs(60)),
    })
}

/// 起休眠闲置会话的线程（常驻进程启动时）：照「常驻进程」里的设置（[`fr_core::store::Store::sleep_off`]、
/// [`fr_core::store::Store::sleep_minutes`]），每分钟看一次。
pub fn start_sleep(shared: &Arc<crate::conn::Shared>) {
    let weak = Arc::downgrade(shared);
    let _ = std::thread::Builder::new()
        .name("kuaid-sleep".into())
        .spawn(move || {
            let (tick, minute) = sleep_timing();
            loop {
                std::thread::sleep(tick);
                let Some(shared) = weak.upgrade() else {
                    return;
                };
                let store = shared.workspaces.get();
                if !store.sleep_off {
                    let minutes = store.sleep_minutes();
                    let names = shared.terms.names();
                    let keep = |id: &str, created: u64| names.no_sleep(id, created);
                    shared.agents.sleep_idle(minute * minutes, minutes, &keep);
                    crate::doze::sleep_idle(&shared, minute * minutes, minutes);
                }
            }
        });
}

/// 把攒着的推给订阅的。连着的逐字输出并成一件。
fn flush(core: &mut Core) {
    if core.pending.is_empty() {
        return;
    }
    // 信息、能力是整份换：一批里只留最后一份
    let last_info = core
        .pending
        .iter()
        .rposition(|event| matches!(event, Event::Info(_)));
    let last_caps = core
        .pending
        .iter()
        .rposition(|event| matches!(event, Event::Caps(_)));
    let mut batch: Vec<Event> = Vec::with_capacity(core.pending.len());
    for (at, event) in core.pending.drain(..).enumerate() {
        match &event {
            Event::Info(_) if Some(at) != last_info => continue,
            Event::Caps(_) if Some(at) != last_caps => continue,
            _ => {}
        }
        if let Event::Append { id, text } = &event
            && let Some(Event::Append {
                id: last_id,
                text: last_text,
            }) = batch.last_mut()
            && last_id == id
        {
            last_text.push_str(text);
            continue;
        }
        batch.push(event);
    }
    core.watchers.retain(|watcher| !watcher.out.is_closed());
    for watcher in &core.watchers {
        watcher.out.push(&events_chunk(watcher.id, &batch), &[]);
    }
}

fn events_chunk(id: u64, events: &[Event]) -> Response {
    Response {
        id,
        chunk: true,
        result: Some(json!({ "events": events })),
        ..Default::default()
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

struct Inner {
    /// `~/.kuai/agents`；单元测试里是 None（不存）
    dir: Option<PathBuf>,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    caps: Mutex<HashMap<(Agent, String), (Instant, Caps)>>,
}

/// 全部对话会话。
#[derive(Clone)]
pub struct Agents(Arc<Inner>);

impl Agents {
    /// 存在 `dir` 里，读出上次没归档的会话（程序都没在运行）。
    pub fn new(dir: Option<PathBuf>) -> Agents {
        let mut sessions = HashMap::new();
        if let Some(dir) = &dir {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                let Some(meta) = std::fs::read(path.join("meta.json"))
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<Meta>(&bytes).ok())
                else {
                    continue;
                };
                if meta.archived || !fr_core::agent::is_agent_id(&meta.id) {
                    continue;
                }
                let session = Session::load(meta, path);
                session.arm();
                sessions.insert(session.id.clone(), session);
            }
        }
        Agents(Arc::new(Inner {
            dir,
            sessions: Mutex::new(sessions),
            caps: Mutex::default(),
        }))
    }

    pub fn get(&self, id: &str) -> Option<Arc<Session>> {
        lock(&self.0.sessions).get(id).cloned()
    }

    fn session(&self, id: &str) -> Result<Arc<Session>> {
        self.get(id)
            .ok_or_else(|| ApiError::not_found(tr("会话已结束")))
    }

    /// 在跑的会话，或者只读地读出一个归档了的（看归档、取它的图、翻更早的）。
    fn session_or_archived(&self, id: &str) -> Result<Arc<Session>> {
        if let Some(session) = self.get(id) {
            return Ok(session);
        }
        let root = self
            .0
            .dir
            .as_ref()
            .ok_or_else(|| ApiError::not_found(tr("会话已结束")))?;
        if !fr_core::agent::is_agent_id(id) || id.contains(['/', '\\', '.']) {
            return Err(ApiError::not_found(tr("会话已结束")));
        }
        let dir = root.join(id);
        let bytes = std::fs::read(dir.join("meta.json"))
            .map_err(|_| ApiError::not_found(tr("会话已结束")))?;
        let meta: Meta = serde_json::from_slice(&bytes)?;
        Ok(Session::load(meta, dir))
    }

    /// `chat.open`（测试用；接口经 [`Self::open_with`]）。
    #[cfg(test)]
    pub fn open(&self, open: Open, archive: Option<&crate::archive::Archive>) -> Result<String> {
        self.open_with(open, None, archive)
    }

    /// 同 [`Self::open`]；带 `worktree` 的按 `setup`（仓库的工作树设置）先新开工作树、拷文件（见
    /// `crate::worktree`），会话开在里面；设了准备命令的先运行它，再启动程序。
    pub fn open_with(
        &self,
        mut open: Open,
        setup: Option<fr_core::store::WorktreeSetup>,
        archive: Option<&crate::archive::Archive>,
    ) -> Result<String> {
        // 新开工作树（第三项：刚建的，开不成要删）；继续归档的、为它新建的工作树删了的照分支建回来
        let mut made = match (open.worktree.take(), &setup) {
            (Some(new), Some(setup)) => {
                let (made, failed) = crate::worktree::for_session(&open.cwd, &new, setup)?;
                open.cwd = made.path.clone();
                Some((made, failed, true))
            }
            _ => None,
        };
        if made.is_none()
            && !open.archive.is_empty()
            && let Some(archive) = archive
            && let Some(old) = (archive.agent_entry(&open.archive).ok()).and_then(|info| info.made)
        {
            let setup = setup.clone().unwrap_or_default();
            let (failed, again) = crate::worktree::restore(&old, &setup)?;
            if again {
                made = Some((old, failed, false));
            }
        }
        let images = open.images.clone();
        let created = (|| -> Result<Arc<Session>> {
            let cwd = PathBuf::from(&open.cwd);
            if !cwd.is_dir() {
                bail!(
                    "{}",
                    fr_core::tf!("目录不存在：{dir}", dir = open.cwd.as_str())
                );
            }
            let restored = match (&open.archive, archive) {
                (archive_id, Some(archive)) if !archive_id.is_empty() => {
                    let info = archive.agent_entry(archive_id)?;
                    let session = self.restore(&info, &open.key)?;
                    archive.forget_agent(archive_id);
                    Some(session)
                }
                _ => None,
            };
            let session = match restored {
                Some(session) => session,
                None => self.create(&open)?,
            };
            if !open.from.is_empty()
                && let Err(err) = self.hand_over(&open.from, &session)
            {
                if let Some(dir) = &session.dir {
                    let _ = std::fs::remove_dir_all(dir);
                }
                return Err(err);
            }
            Ok(session)
        })();
        // 开不成：刚建的工作树和分支一起删掉（还没人动过）
        let session = match created {
            Ok(session) => session,
            Err(err) => {
                if let Some((made, _, true)) = &made {
                    let repo = std::path::Path::new(&made.repo);
                    crate::worktree::remove(repo, &made.path, Some(&made.branch), Some(&made.base));
                }
                return Err(err);
            }
        };
        let id = session.id.clone();
        session.set_no_resume(open.no_resume);
        if let Some((made, failed, _)) = made {
            session.set_made(made, &failed);
            let prep = setup
                .map(|setup| setup.prep)
                .filter(|prep| !prep.is_empty());
            lock(&session.held).prep = prep;
        }
        lock(&self.0.sessions).insert(id.clone(), session.clone());
        // 先把程序启动起来（读模型列表、命令），出错时会话里写着原因
        let first = (!open.text.trim().is_empty() || !images.is_empty())
            .then(|| (open.text.clone(), images));
        let starter = session.clone();
        let agents = self.clone();
        std::thread::spawn(move || {
            let result = match first {
                Some((text, images)) => starter
                    .save_images(&images)
                    .and_then(|saved| starter.send(text, saved)),
                None => starter.start(),
            };
            if let Err(err) = result {
                crate::daemon::log(&format!("对话会话 {} 启动失败：{err:#}", starter.id));
            }
            agents.remember_caps(&starter);
        });
        Ok(id)
    }

    /// 转交（见 [`handoff`]）：刚开的 `session` 带上 `from`（在跑的或归档了的）的对话：条目、图、
    /// 标题、在改的工作树，交给程序的第一句话前面垫上原来的对话。`from` 在跑的话结束它的程序。
    fn hand_over(&self, from: &str, session: &Arc<Session>) -> Result<()> {
        let old = self.session_or_archived(from)?;
        if old.id == session.id {
            bail!(tr("不能转交给自己"));
        }
        let (items, title, work) = {
            let core = lock(&old.core);
            let info = &core.state.info;
            (
                core.state.items.clone(),
                info.title.clone(),
                info.work.clone(),
            )
        };
        let mut carried = handoff::carry(&items, old.agent, &old.id);
        if !work.is_empty() {
            let line = fr_core::tf!("之前在此工作树中修改：{dir}", dir = work.as_str());
            carried.preface = format!("{line}\n{}", carried.preface);
        }
        if let (Some(src), Some(dst)) = (&old.dir, &session.dir) {
            let images = handoff::images(&carried.items);
            if !images.is_empty() {
                std::fs::create_dir_all(dst.join("img"))?;
                for image in images {
                    let _ =
                        std::fs::copy(src.join("img").join(&image), dst.join("img").join(&image));
                }
            }
        }
        {
            let mut core = lock(&session.core);
            core.turn = carried
                .items
                .iter()
                .map(|item| item.turn)
                .max()
                .unwrap_or(0);
            let text = handoff::divider(old.agent, carried.messages, carried.full);
            let mut events: Vec<Event> = (carried.items.into_iter())
                .map(|item| Event::Item(Box::new(item)))
                .collect();
            core.next_local += 1;
            let now = now_ms();
            events.push(Event::Item(Box::new(Item {
                id: format!("k{}", core.next_local),
                turn: core.turn,
                at: now,
                end: Some(now),
                status: ItemStatus::Done,
                body: Body::Notice { text, warn: false },
            })));
            let mut info = core.state.info.clone();
            if info.title.is_empty() {
                info.title = title;
            }
            info.work = work;
            events.push(Event::Info(Box::new(info)));
            core.preface = Some(carried.preface);
            session.apply_quiet(&mut core, events);
        }
        if self.get(from).is_some() {
            old.retire(session.agent);
        }
        crate::daemon::log(&format!("对话会话 {} 转交给 {}", old.id, session.id));
        Ok(())
    }

    fn create(&self, open: &Open) -> Result<Arc<Session>> {
        let id = loop {
            let id = format!("{}{:x}", fr_core::agent::ID_PREFIX, now_ms());
            if self.get(&id).is_none() {
                break id;
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        let dir = match &self.0.dir {
            Some(root) => {
                let dir = root.join(&id);
                std::fs::create_dir_all(&dir).context(tr("无法创建会话目录"))?;
                Some(dir)
            }
            None => None,
        };
        let command = match open.command.trim() {
            "" => open.agent.program().to_string(),
            command => command.to_string(),
        };
        let info = Info {
            agent: open.agent,
            status: Status::Starting,
            cwd: crate::dirs::shown(&open.cwd),
            model: open.model.clone(),
            effort: open.effort.clone(),
            mode: open.mode.clone(),
            tier: open.tier.clone(),
            session: open.resume.clone(),
            ..Default::default()
        };
        let session = Session::build(
            id,
            open.agent,
            command,
            open.key.clone(),
            crate::dirs::shown(&open.cwd),
            now_ms() / 1000,
            dir,
            State {
                info,
                ..Default::default()
            },
            Meta::default(),
        );
        {
            let mut core = lock(&session.core);
            session.save_meta(&mut core);
        }
        Ok(session)
    }

    /// 从归档恢复：同一个编号、同一份记录。`key` 是客户端给的新名字（原来的序号可能已经被别的会话
    /// 用了）；空着照旧。
    fn restore(&self, archived: &Archived, key: &str) -> Result<Arc<Session>> {
        let root = self
            .0
            .dir
            .as_ref()
            .ok_or_else(|| ApiError::not_found(tr("未找到归档")))?;
        let path = root.join(&archived.term);
        let bytes = std::fs::read(path.join("meta.json"))
            .map_err(|_| ApiError::not_found(tr("未找到归档的对话记录")))?;
        let mut meta: Meta = serde_json::from_slice(&bytes)?;
        meta.archived = false;
        meta.resume = None;
        if !key.is_empty() {
            meta.key = key.to_string();
        }
        let session = Session::load(meta, path);
        {
            let mut core = lock(&session.core);
            core.saved.archived = true; // 让下面写一次
            session.save_meta(&mut core);
        }
        Ok(session)
    }

    fn remember_caps(&self, session: &Session) {
        let caps = lock(&session.core).state.caps.clone();
        if !caps.models.is_empty() {
            lock(&self.0.caps).insert(
                (session.agent, session.command.clone()),
                (Instant::now(), caps),
            );
        }
    }

    /// `chat.watch`：先推整份，之后推改动。归档了的只推整份，返回 false（订阅就此结束）。
    pub fn watch(&self, conn: u64, request: u64, id: &str, out: &Outbox) -> Result<bool> {
        if self.get(id).is_none() {
            let session = self.session_or_archived(id)?;
            let snapshot = lock(&session.core).state.snapshot();
            out.push(
                &events_chunk(request, &[Event::Snapshot(Box::new(snapshot))]),
                &[],
            );
            return Ok(false);
        }
        let session = self.session(id)?;
        let mut core = lock(&session.core);
        // 攒着的先推给原来的订阅：新的这个的整份里已经有了
        flush(&mut core);
        let snapshot = core.state.snapshot();
        out.push(
            &events_chunk(request, &[Event::Snapshot(Box::new(snapshot))]),
            &[],
        );
        core.watchers.push(Watcher {
            conn,
            id: request,
            out: out.clone(),
        });
        Ok(true)
    }

    pub fn unwatch(&self, conn: u64, request: Option<u64>) {
        let sessions: Vec<Arc<Session>> = lock(&self.0.sessions).values().cloned().collect();
        for session in sessions {
            let mut core = lock(&session.core);
            let before = core.watchers.len();
            core.watchers
                .retain(|w| !(w.conn == conn && request.is_none_or(|id| id == w.id)));
            if core.watchers.len() < before {
                core.viewed = Some(Instant::now());
            }
        }
    }

    /// `chat.send`。
    pub fn send(&self, send: fr_core::agent::Send) -> Result<()> {
        let session = self.session(&send.id)?;
        if send.text.trim().is_empty() && send.images.is_empty() {
            bail!(tr("消息不能为空"));
        }
        let images = session.save_images(&send.images)?;
        session.set_no_resume(send.no_resume);
        session.send(send.text, images)?;
        self.remember_caps(&session);
        Ok(())
    }

    /// `session.cancel_launch`（对话会话）：不再等代理；返回排着的话的原文。
    pub fn cancel_wait(&self, id: &str) -> Result<Vec<String>> {
        self.session(id)?.cancel_wait()
    }

    /// `chat.answer`。
    pub fn answer(&self, answer: Answer) -> Result<()> {
        let session = self.session(&answer.id)?;
        let ask = lock(&session.core)
            .state
            .asks
            .iter()
            .find(|ask| ask.id == answer.ask)
            .cloned()
            .context(tr("此问题已回答"))?;
        let driver = lock(&session.driver).clone().context(tr("程序未运行"))?;
        driver.answer(&ask, &answer)?;
        session.sink().answered(&ask.id);
        Ok(())
    }

    /// `chat.cancel`：停下这一轮。
    pub fn stop(&self, id: &str) -> Result<()> {
        let session = self.session(id)?;
        let driver = lock(&session.driver).clone();
        match driver {
            Some(driver) => driver.interrupt(),
            None => Ok(()),
        }
    }

    /// `chat.set`。程序没在运行就记下，下次启动时用。
    pub fn set(&self, set: Set) -> Result<()> {
        let session = self.session(&set.id)?;
        if set.cancel_resume {
            session.sink().info(|info| info.resume = None);
            if set.model.is_none()
                && set.effort.is_none()
                && set.mode.is_none()
                && set.tier.is_none()
            {
                return Ok(());
            }
        }
        let driver = lock(&session.driver).clone();
        match driver {
            Some(driver) => driver.set(&set),
            None => {
                session.sink().info(|info| {
                    if let Some(model) = &set.model {
                        info.model = model.clone();
                    }
                    if let Some(effort) = &set.effort {
                        info.effort = effort.clone();
                    }
                    if let Some(mode) = &set.mode {
                        info.mode = mode.clone();
                    }
                    if let Some(tier) = &set.tier {
                        info.tier = tier.clone();
                    }
                });
                Ok(())
            }
        }
    }

    /// 结束会话。`archive`：存成归档（目录留着），否则连目录删掉（`session.close`）。返回存下的归档
    /// 要的信息；没说过话的不存。
    pub fn close(&self, id: &str, archive: bool) -> Option<Archived> {
        let session = lock(&self.0.sessions).remove(id)?;
        if let Some(driver) = lock(&session.driver).take() {
            driver.kill();
        }
        let mut core = lock(&session.core);
        core.closed = true;
        flush(&mut core);
        core.watchers.clear();
        core.log = None;
        let talked = core
            .state
            .items
            .iter()
            .any(|item| matches!(item.body, Body::User { .. }));
        let keep = archive && talked && session.dir.is_some();
        if !keep {
            drop(core);
            if let Some(dir) = &session.dir {
                let _ = std::fs::remove_dir_all(dir);
            }
            return None;
        }
        core.saved.archived = false;
        let mut meta = session.meta(&core);
        meta.archived = true;
        if let Some(dir) = &session.dir
            && let Ok(text) = serde_json::to_vec_pretty(&meta)
        {
            let _ = write_atomic(&dir.join("meta.json"), &text);
        }
        let info = &core.state.info;
        let last = session_last(&core.state.items);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        Some(Archived {
            id: format!("{}-{}", now.as_millis(), session.id),
            term: session.id.clone(),
            key: session.key.clone(),
            cwd: session.cwd.clone(),
            name: String::new(),
            title: info.title.clone(),
            program: session.agent.program().to_string(),
            resume: (!info.session.is_empty()).then(|| info.session.clone()),
            agent: Some(session.agent),
            created: session.created,
            ended: now.as_secs(),
            reason: ArchiveReason::Manual,
            exit: None,
            cols: 0,
            rows: 0,
            last,
            made: core.made.clone(),
        })
    }

    /// 归档删掉时，连同存下的对话删掉。
    pub fn delete_archived(&self, term: &str) {
        if let Some(root) = &self.0.dir
            && fr_core::agent::is_agent_id(term)
            && self.get(term).is_none()
        {
            let _ = std::fs::remove_dir_all(root.join(term));
        }
    }

    /// `chat.image`。
    pub fn image(&self, id: &str, image: &str) -> Result<(String, Vec<u8>)> {
        let session = self.session_or_archived(id)?;
        let dir = session
            .dir
            .as_ref()
            .ok_or_else(|| ApiError::not_found(tr("未找到图片")))?;
        if image.contains(['/', '\\']) || image.starts_with('.') {
            return Err(ApiError::not_found(tr("未找到图片")));
        }
        let bytes = std::fs::read(dir.join("img").join(image))
            .map_err(|_| ApiError::not_found(tr("未找到图片")))?;
        let mime = match image.rsplit('.').next().unwrap_or_default() {
            "png" => "image/png",
            "jpg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            _ => "application/octet-stream",
        };
        Ok((mime.to_string(), bytes))
    }

    /// `chat.history`。
    pub fn history(&self, ask: &HistoryAsk) -> Result<History> {
        let session = self.session_or_archived(&ask.id)?;
        let core = lock(&session.core);
        let first = core.state.first;
        let end = ask.before.saturating_sub(first).min(core.state.items.len());
        let start = end.saturating_sub(ask.limit.clamp(1, 1000));
        Ok(History {
            items: core.state.items[start..end].to_vec(),
            first: first + start,
        })
    }

    /// `chat.caps`：新建会话页列模型用。开着的会话读到过就用它的，没有就启动程序问一次。
    pub fn caps(&self, ask: &CapsAsk) -> Result<Caps> {
        let command = match ask.command.trim() {
            "" => ask.agent.program().to_string(),
            command => command.to_string(),
        };
        let key = (ask.agent, command.clone());
        if !ask.refresh
            && let Some((at, caps)) = lock(&self.0.caps).get(&key)
            && at.elapsed() < CAPS_KEPT
        {
            return Ok(caps.clone());
        }
        let caps = match ask.agent {
            Agent::Claude => claude::probe(&command)?,
            Agent::Codex => codex::probe(&command)?,
            Agent::OpenCode => opencode::probe(&command)?,
            Agent::Agy => acp::probe(&command)?,
        };
        lock(&self.0.caps).insert(key, (Instant::now(), caps.clone()));
        Ok(caps)
    }

    /// 会话列表里的对话会话。
    pub fn list(&self) -> Vec<TermInfo> {
        let sessions: Vec<Arc<Session>> = lock(&self.0.sessions).values().cloned().collect();
        let mut list: Vec<TermInfo> = sessions.iter().map(|s| s.list_info()).collect();
        list.sort_by(|a, b| a.term.cmp(&b.term));
        list
    }

    /// 有程序在干活、等回答、等着到点自动继续的会话：常驻进程不因闲着退出。
    pub fn busy(&self) -> bool {
        let sessions: Vec<Arc<Session>> = lock(&self.0.sessions).values().cloned().collect();
        sessions.iter().any(|session| {
            let (status, resume) = {
                let core = lock(&session.core);
                (core.state.info.status, core.state.info.resume)
            };
            resume.is_some()
                || (lock(&session.driver).is_some()
                    && matches!(status, Status::Starting | Status::Running | Status::Waiting))
        })
    }

    /// 程序在启动、干活的会话有几个（等回答的不算）：AI 干活时不睡眠（`crate::awake`）用。
    pub fn working(&self) -> usize {
        let sessions: Vec<Arc<Session>> = lock(&self.0.sessions).values().cloned().collect();
        (sessions.iter())
            .filter(|session| {
                let status = lock(&session.core).state.info.status;
                lock(&session.driver).is_some()
                    && matches!(status, Status::Starting | Status::Running)
            })
            .count()
    }

    /// 休眠闲置的会话（见 [`Session::doze`]）：`after` 以内没干过活、没人看过的。`minutes` 是设置里的
    /// 闲置时长，写进提示里；`keep`（会话编号、开出来的时刻）：标了不自动休眠的。返回休眠了几个。
    pub fn sleep_idle(
        &self,
        after: Duration,
        minutes: u32,
        keep: &dyn Fn(&str, u64) -> bool,
    ) -> usize {
        let sessions: Vec<Arc<Session>> = lock(&self.0.sessions).values().cloned().collect();
        let mut procs = None;
        (sessions.iter())
            .filter(|session| session.doze(after, minutes, &mut procs, keep))
            .count()
    }

    /// 常驻进程退出前：结束全部程序（会话留着，下次启动接着）。
    pub fn stop_all(&self) {
        let sessions: Vec<Arc<Session>> = lock(&self.0.sessions).values().cloned().collect();
        for session in sessions {
            if let Some(driver) = lock(&session.driver).take() {
                driver.kill();
            }
            let mut core = lock(&session.core);
            flush(&mut core);
            core.log = None;
        }
        opencode::stop_all();
    }
}

/// 归档里显示的最后一句。
/// 会话的默认标题：第一句话的头一行，最多 60 个字。
fn default_title(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    let mut title: String = line.chars().take(60).collect();
    if line.chars().count() > 60 {
        title.push('…');
    }
    title
}

/// 列表里看一眼用的（`TermInfo::last`、`Archived::last`）：最近一段回复或你的话的头一行，去掉 Markdown 记号。
fn session_last(items: &[Item]) -> String {
    items
        .iter()
        .rev()
        .find_map(|item| match &item.body {
            Body::Assistant { text } | Body::User { text, .. } if !text.trim().is_empty() => {
                Some(glance(text))
            }
            _ => None,
        })
        .unwrap_or_default()
        .chars()
        .take(200)
        .collect()
}

/// 一段 Markdown 的头一行有字的（跳过代码块的围栏），去掉行首的标题、引用、列表记号和行内的反引号、
/// 粗体的星号，链接、图片只留文字。单个星号、下划线留着（`a * b`、`__init__`）。
fn glance(text: &str) -> String {
    let fence = |line: &str| line.starts_with("```") || line.starts_with("~~~");
    let mut line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !fence(line))
        .unwrap_or_default();
    line = line.trim_start_matches('#').trim_start();
    while let Some(rest) = line.strip_prefix('>') {
        line = rest.trim_start();
    }
    for marker in ["- ", "* ", "+ "] {
        if let Some(rest) = line.strip_prefix(marker) {
            line = rest.trim_start();
        }
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0
        && let Some(rest) = line[digits..]
            .strip_prefix(". ")
            .or_else(|| line[digits..].strip_prefix(") "))
    {
        line = rest.trim_start();
    }
    let mut out = String::with_capacity(line.len());
    let mut rest = line.replace("**", "");
    rest.retain(|c| c != '`');
    let mut chars = rest.as_str();
    // [文字](地址) → 文字；前面带 ! 的图片同样
    while let Some(open) = chars.find('[') {
        let (before, after) = chars.split_at(open);
        let link = after[1..]
            .split_once("](")
            .and_then(|(label, tail)| Some((label, tail.split_once(')')?.1)));
        match link {
            Some((label, tail)) if !label.contains('[') => {
                out.push_str(before.strip_suffix('!').unwrap_or(before));
                out.push_str(label);
                chars = tail;
            }
            _ => {
                out.push_str(before);
                out.push('[');
                chars = &after[1..];
            }
        }
    }
    out.push_str(chars);
    out.trim().to_string()
}

impl Session {
    #[allow(clippy::too_many_arguments)]
    fn build(
        id: String,
        agent: Agent,
        command: String,
        key: String,
        cwd: String,
        created: u64,
        dir: Option<PathBuf>,
        state: State,
        saved: Meta,
    ) -> Arc<Session> {
        let turn = state.items.iter().map(|item| item.turn).max().unwrap_or(0);
        let next_local = state
            .items
            .iter()
            .filter_map(|item| {
                item.id
                    .strip_prefix(['k', 'u'])
                    .and_then(|n| n.parse::<u64>().ok())
            })
            .max()
            .unwrap_or(0);
        let base = state.info.status;
        let no_resume = saved.no_resume;
        let preface = (!saved.preface.is_empty()).then(|| saved.preface.clone());
        let made = saved.made.clone();
        Arc::new(Session {
            id,
            agent,
            command,
            // 和终端一样统一成一种写法（Windows 上同一个目录有几种）：本机的 Kuai 和别的电脑上的
            // Kuai 才认作同一个仓库的。1.39.0 原样存下的，读回来时在这里统一
            key: crate::term::session_key(&key),
            cwd,
            created,
            dir,
            core: Mutex::new(Core {
                state,
                base,
                watchers: Vec::new(),
                pending: Vec::new(),
                flushing: false,
                turn,
                last_event: Instant::now(),
                last_work: None,
                started: None,
                viewed: None,
                next_local,
                log: None,
                saved,
                closed: false,
                no_resume,
                last_dir: PathBuf::new(),
                preface,
                made,
            }),
            driver: Mutex::new(None),
            starting: Mutex::new(()),
            queued_bodies: Mutex::default(),
            held: Mutex::default(),
            wait_gen: AtomicU64::new(0),
        })
    }

    /// 读盘上的会话：程序没在运行。
    fn load(meta: Meta, dir: PathBuf) -> Arc<Session> {
        let mut items: Vec<Item> = Vec::new();
        let mut at: HashMap<String, usize> = HashMap::new();
        if let Ok(file) = File::open(dir.join("items.jsonl")) {
            for line in std::io::BufReader::new(file).lines().map_while(Result::ok) {
                let Ok(item) = serde_json::from_str::<Item>(&line) else {
                    continue;
                };
                match at.get(&item.id) {
                    Some(&n) => items[n] = item,
                    None => {
                        at.insert(item.id.clone(), items.len());
                        items.push(item);
                    }
                }
            }
        }
        let caps = std::fs::read(dir.join("caps.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Caps>(&bytes).ok())
            .unwrap_or_default();
        let info = Info {
            agent: meta.agent,
            status: Status::Stopped,
            cwd: meta.cwd.clone(),
            title: meta.title.clone(),
            model: meta.model.clone(),
            effort: meta.effort.clone(),
            mode: meta.mode.clone(),
            tier: meta.tier.clone(),
            session: meta.session.clone(),
            // 归档过的不再等
            resume: meta.resume.filter(|_| !meta.archived),
            work: meta.work.clone(),
            ..Default::default()
        };
        Session::build(
            meta.id.clone(),
            meta.agent,
            meta.command.clone(),
            meta.key.clone(),
            meta.cwd.clone(),
            meta.created,
            Some(dir),
            State {
                info,
                items,
                caps,
                ..Default::default()
            },
            meta,
        )
    }
}

#[cfg(test)]
mod tests;
