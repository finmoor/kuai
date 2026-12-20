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
mod transcript;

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
    Answer, Ask, AskKind, Body, Caps, CapsAsk, Changed, Event, Fail, History, HistoryAsk, Idle,
    Image, Info, Item, ItemStatus, NewImage, Open, Queued, Retry, Set, State, Status, TurnEnd,
};
use fr_core::i18n::tr;
use fr_core::program::{Driver as ChatDriver, Program};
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
/// 自动继续时程序起不来：隔这么久（秒）再试，一共试 [`RESUME_TRIES`] 次
const RESUME_RETRY: u64 = 60;
const RESUME_TRIES: u32 = 3;
/// 恢复长对话前问要不要压缩（Codex、OpenCode，见 [`Session::idle_ask`]）：闲置这么久（毫秒）以上
const IDLE_ASK_AFTER: u64 = 3600 * 1000;
/// 同上：上下文这么大（token）以上
const IDLE_ASK_TOKENS: u64 = 200_000;
/// 盯未响应、停止未生效（[`Agents::watch`]）多久看一次
const WATCH_EVERY: Duration = Duration::from_secs(2);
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
    /// 没人在看：用量重置后 kuaid 替他说的「继续」。程序这时问要不要压缩，按设置答、不等人
    pub unattended: bool,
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
    /// 会话的两项设置
    pub prefs: Prefs,
}

/// 会话的两项设置（[`fr_core::agent::Send::idle`]、[`fr_core::agent::Send::compact_at`]）：每句话
/// 带来，按会话记，也记成这台主机新会话的默认（手机不带）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Prefs {
    /// 恢复闲置的长对话时怎么办；没人设过的是保留全部（不问，同以前）
    #[serde(default = "keep")]
    pub idle: Idle,
    /// 自动压缩阈值（token）；0 是跟随程序自己的设置
    #[serde(default)]
    pub compact_at: u64,
}

fn keep() -> Idle {
    Idle::Keep
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            idle: Idle::Keep,
            compact_at: 0,
        }
    }
}

impl Prefs {
    /// 照这句话带来的改（没带的不动）。
    fn with(mut self, idle: Option<Idle>, compact_at: Option<u64>) -> Prefs {
        if let Some(idle) = idle {
            self.idle = idle;
        }
        if let Some(at) = compact_at {
            self.compact_at = at;
        }
        self
    }

    /// 要不要问、压缩：认不得的当保留全部。
    pub fn idle(&self) -> Idle {
        match self.idle {
            Idle::Other => Idle::Keep,
            idle => idle,
        }
    }
}

/// 给程序多设的环境变量：会话编号（`KUAI_TERM`，见 [`StartArgs::term`]）。Codex 的服务几个会话共用，
/// 按线程设（`shell_environment_policy`）；OpenCode 的设不了。
pub(crate) fn kuai_env(start: &StartArgs) -> Vec<(&'static str, String)> {
    match start.term.is_empty() {
        true => Vec::new(),
        false => vec![("KUAI_TERM", start.term.clone())],
    }
}

/// 进程 `pid` 下面有没有命令在跑（[`crate::term::commands_running`]）。
fn commands_below(pid: u32, procs: &mut Option<Procs>) -> bool {
    crate::term::commands_running(procs.get_or_insert_with(Procs::take), pid)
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
    /// 强制结束（`chat.kill`：停不下、未响应）：同 [`Self::kill`]；Codex、OpenCode 几个会话共用的服务
    /// 没有别的会话在干活时一起结束
    fn force(&self) {
        self.kill();
    }
    /// 程序的进程号，和结束会话时它跟不跟着结束（Codex、OpenCode 几个会话共用一个服务，不结束）。休眠
    /// 前看它占了多少内存。不知道是 None
    fn process(&self) -> Option<(u32, bool)> {
        None
    }
    /// 有没有命令在跑（后台任务）：有的不休眠。默认看 [`Self::process`] 下面（[`commands_below`]）；
    /// `procs` 是这一轮共用的进程快照，用到时才拍
    fn commands_running(&self, procs: &mut Option<Procs>) -> bool {
        self.process()
            .is_some_and(|(pid, _)| commands_below(pid, procs))
    }
    /// 回答（拒绝、跳过）时附的话能跟着回答交给程序。Codex、Antigravity 只认选项：附的话由
    /// [`Agents::answer`] 当下一句话交过去
    fn notes(&self) -> bool {
        true
    }
    /// [`Delivery::Queue`] 的话先留在驱动这边、这一轮完了才发给程序（Antigravity），发之前能撤回
    /// （[`Self::unqueue`]）。别的收下就交给程序了
    fn queues(&self) -> bool {
        false
    }
    /// 撤回留在驱动这边、还没发给程序的这句（`id` 是 [`Message::id`]）；撤回了回 true
    fn unqueue(&self, _id: &str) -> bool {
        false
    }
    /// 会话的设置变了（[`Prefs`]）：Claude Code 马上改自动压缩阈值，别的下次启动时用
    fn prefs(&self, _prefs: Prefs) {}
    /// 压缩对话（`chat.compact`；恢复长对话时选了压缩）。压缩照常是一轮：程序报开始、结束
    fn compact(&self) -> Result<()> {
        bail!(tr("此程序不支持压缩对话"))
    }
    /// 压缩排在下一句话之前做（OpenCode）：叫它压缩后马上交出排着的话，不用等压完
    fn compact_queues(&self) -> bool {
        false
    }
}

/// 盘上的 `meta.json`。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Meta {
    id: String,
    agent: Program,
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
    /// [`Core::unsent`]：kuaid 退出时还没交给程序的话，下次读出来改成没送达的一条
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    unsent: Vec<Unsent>,
    /// [`Core::prefs`]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prefs: Option<Prefs>,
    /// [`Info::context`]：kuaid 重启后恢复长对话时照它判断要不要问压缩
    #[serde(default, skip_serializing_if = "Option::is_none")]
    context: Option<fr_core::agent::Context>,
}

/// 收下了、还没交给程序的一句话（[`Info::queued`] 里的那些）。存进 `meta.json`：程序退出、kuaid
/// 重启时不丢，在对话里留一条没送达的（原文、图都在），见 [`Session::undelivered`]。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Unsent {
    id: String,
    text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    images: Vec<Image>,
}

impl Unsent {
    fn of(id: &str, text: &str, images: &[SavedImage]) -> Unsent {
        Unsent {
            id: id.to_string(),
            text: text.to_string(),
            images: images.iter().map(|saved| saved.image.clone()).collect(),
        }
    }

    /// 没送达的这句话在对话里的一条（[`ItemStatus::Failed`]，界面标「未送达」）。
    fn item(self, turn: u32) -> Item {
        let now = now_ms();
        Item {
            id: self.id,
            turn,
            at: now,
            end: Some(now),
            status: ItemStatus::Failed,
            body: Body::User {
                text: self.text,
                images: self.images,
            },
        }
    }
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
    /// 升级打断了这一轮、标成了关了（[`Session::cut_for_upgrade`]）
    cut: bool,
    /// 用量到上限后不自动继续
    no_resume: bool,
    /// 最近一次改文件、运行命令在哪个目录（变了才去认它在哪个工作树）
    last_dir: PathBuf,
    /// 交给程序的第一句话前面垫的：转交带过来的原对话（[`handoff::Carried::preface`]），交出去就没了
    preface: Option<String>,
    /// 为这个会话新建的工作树（[`Open::worktree`]，见 `crate::worktree`）
    made: Option<fr_core::worktree::Made>,
    /// 收下了、还没交给程序的话（[`Unsent`]），跟着 `meta.json` 存
    unsent: Vec<Unsent>,
    /// 读盘时由 [`Meta::unsent`] 改成的没送达的条，还没记进 `items.jsonl`（见 [`Session::settle`]）
    settle: Vec<Item>,
    /// 没写进 `items.jsonl` 的行：下次写时先补上
    unlogged: Vec<Vec<u8>>,
    /// 写 `items.jsonl` 出过错：重新打开后先写一个换行，把可能写了半截的那行隔开
    log_failed: bool,
    /// 最近一次写 `meta.json` 出错
    meta_failed: bool,
    /// 已经提示过记录保存失败（两份都写成功后清掉，再失败再提示）
    unsaved_warned: bool,
    /// 程序最近一次有输出（[`Sink::alive`]）：未响应从它算起
    last_output: Instant,
    /// 会话的两项设置（最近一句话带来的）
    prefs: Prefs,
    /// 这一轮重试了：为什么、第几次（有了输出时在过程里留一行，见 [`Session::apply`]）
    retried: Option<(Fail, u32)>,
}

pub struct Session {
    pub id: String,
    pub agent: Program,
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
    /// 启动程序时要人答的（ACP 程序要先登录，见 [`Sink::ask_while_starting`]）：驱动还没有，回答
    /// 交给在启动的线程
    starting_answers: Mutex<Option<std::sync::mpsc::Sender<Answer>>>,
    /// 下一句话交出去时不问要不要压缩（刚答过、刚压缩完，见 [`Session::idle_ask`]）
    skip_idle: std::sync::atomic::AtomicBool,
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
    /// 恢复长对话前排着：在等回答、在压缩（见 [`Session::idle_ask`]）
    idle: Option<IdleWait>,
}

/// 恢复长对话前怎么办（[`Session::idle_ask`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IdlePlan {
    /// 问：闲置了多久（分钟）、上下文多大
    Ask { idle: u64, tokens: u64 },
    /// 先压缩
    Compact,
}

/// 恢复长对话前排着的话在等什么（[`Hold::idle`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
enum IdleWait {
    /// 等回答这件事（[`AskKind::Compact`] 的编号）
    Asking(String),
    /// 在压缩：这一轮结束后交出排着的话
    Compacting,
}

/// 排着的话怎么拿掉（[`Session::drop_held`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gone {
    /// 要交给程序了，或者会话关了
    Sent,
    /// 交不出去：留一条没送达的
    Failed,
    /// 等代理超时：留一条没送达的，写上原因
    TimedOut,
}

/// 等代理时排着的一句话。
struct Held {
    /// [`Info::queued`] 里的编号
    id: String,
    text: String,
    images: Vec<SavedImage>,
}

/// 开一个终端运行一条命令（ACP 程序在终端里登录）：(目录, 输入的那一行, 会话名) → 开好的终端。
/// 那一行已经照主机的 shell 拼好、加好引号（[`crate::tasks::shell_kind`]）。kuaid 启动时设（终端在
/// `conn::Shared` 里）；没设的（单元测试）开不了。
pub(crate) type TermOpener = dyn Fn(&str, &str, &str) -> Result<LoginTerm> + Send + Sync;

/// [`TermOpener`] 开好的终端。
pub(crate) struct LoginTerm {
    /// 终端的名字（卡片上说在哪个终端里）
    pub name: String,
    /// 输入的命令运行完了没有（终端关了、没输入成也算完了）
    pub done: Box<dyn Fn() -> bool + Send + Sync>,
}

static TERM_OPENER: Mutex<Option<Arc<TermOpener>>> = Mutex::new(None);

pub(crate) fn set_term_opener(opener: Arc<TermOpener>) {
    *lock(&TERM_OPENER) = Some(opener);
}

pub(crate) fn term_opener() -> Option<Arc<TermOpener>> {
    lock(&TERM_OPENER).clone()
}

/// 驱动改会话用的。会话没了就什么也不做。
#[derive(Clone)]
pub(crate) struct Sink(Weak<Session>);

impl Sink {
    /// 会话存在哪个目录下（[`Agents`] 的目录）：共用的服务按它分（常驻进程里只有一套会话；单元测试里
    /// 各个 `Agents` 各用各的）。不存盘的是 None。
    pub fn store(&self) -> Option<PathBuf> {
        let session = self.0.upgrade()?;
        session.dir.as_deref()?.parent().map(Path::to_path_buf)
    }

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

    /// 程序有输出（驱动每读到一行、一件事调一次）：未响应从这时重新算，提示去掉。
    pub fn alive(&self) {
        self.with(|session, core| {
            core.last_output = Instant::now();
            if core.state.info.silent.is_some() {
                let mut info = core.state.info.clone();
                info.silent = None;
                session.apply(core, vec![Event::Info(Box::new(info))]);
            }
        });
    }

    /// 程序在重试请求。有了输出就不再显示（重试过的在过程里留一行），见 [`Session::apply`]。
    pub fn retry(&self, retry: Retry) {
        self.with(|session, core| {
            core.retried = Some((retry.fail, retry.attempt));
            let mut info = core.state.info.clone();
            info.retry = Some(retry);
            session.apply(core, vec![Event::Info(Box::new(info))]);
        });
    }

    /// 这一轮重试了几次（出错的那一条写上）。
    pub fn retries(&self) -> u32 {
        self.with(|_, core| core.retried.map_or(0, |(_, n)| n))
            .unwrap_or(0)
    }

    /// 开始、结束压缩对话。结束时没在一轮里的（Kuai 叫它压的、它没报一轮），排着等压完的话接着交。
    pub fn compacting(&self, on: bool) {
        let ended = self
            .with(|session, core| {
                let mut info = core.state.info.clone();
                info.compacting = match on {
                    true => info.compacting.or(Some(now_ms())),
                    false => None,
                };
                let ended = !on && core.state.info.compacting.is_some() && info.turn.is_none();
                if info != core.state.info {
                    session.apply(core, vec![Event::Info(Box::new(info))]);
                }
                ended
            })
            .unwrap_or(false);
        if ended && let Some(session) = self.0.upgrade() {
            session.after_turn();
        }
    }

    /// 叫程序压缩没压成：写一句原因，在等压完的排着的话照样交。
    pub fn compact_failed(&self, error: &str) {
        let text = match error.trim() {
            "" => tr("压缩对话失败").to_string(),
            error => fr_core::tf!("压缩对话失败：{err}", err = error),
        };
        self.note(None, text, true);
        self.compacting(false);
        if let Some(session) = self.0.upgrade() {
            session.after_turn();
        }
    }

    /// 不再停：程序说这一轮已经完了（Claude Code 回的 `spared`、`idle`）。
    pub fn not_stopping(&self) {
        self.info(|info| {
            info.stopping = None;
            info.stuck = false;
        });
    }

    /// 写一条提示（属于这一轮），返回它的编号；同编号的改那一条。
    pub fn note(&self, id: Option<String>, text: String, warn: bool) -> String {
        let id = id.unwrap_or_else(|| self.local_id());
        let mut item = self.new_item(id.clone(), ItemStatus::Done, Body::Notice { text, warn });
        if let Some(old) = self.get(&id) {
            item.at = old.at;
            item.turn = old.turn;
        }
        item.end = Some(item.at);
        self.item(item);
        id
    }

    /// 这一条现在的样子。
    pub fn get(&self, id: &str) -> Option<Item> {
        self.with(|_, core| core.state.item(id).cloned()).flatten()
    }

    /// 启动程序时问人（驱动还没起来）：卡片照常列出，回答从返回的那头收。会话关了、没了的是 None。
    pub fn ask_while_starting(&self, ask: Ask) -> Option<std::sync::mpsc::Receiver<Answer>> {
        let session = self.0.upgrade()?;
        let (send, receive) = std::sync::mpsc::channel();
        *lock(&session.starting_answers) = Some(send);
        self.ask(ask);
        Some(receive)
    }

    /// 启动时问的答完了、不问了。
    pub fn done_asking_while_starting(&self) {
        if let Some(session) = self.0.upgrade() {
            *lock(&session.starting_answers) = None;
        }
    }

    /// 会话关了（关闭、归档）或者没了。
    pub fn closed(&self) -> bool {
        self.with(|_, _| ()).is_none()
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
                core.retried = None;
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
            clear_live(&mut info);
            core.retried = None;
            events.push(Event::Info(Box::new(info)));
            core.base = Status::Idle;
            session.apply(core, events);
        });
        if let Some(session) = self.0.upgrade() {
            session.after_turn();
        }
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
            core.unsent.retain(|unsent| unsent.id != id);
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

    /// 交给程序的这句话其实没交成（程序拒收、写不进去）：改成没送达（界面标「未送达」，原文、图都
    /// 在）。已经记进对话的改状态；还排着的（[`Delivery::Queue`]）从排队里拿出来留一条。
    pub fn undelivered(&self, id: &str) {
        self.with(|session, core| {
            let Some(item) = core.state.item(id) else {
                let body = lock(&session.queued_bodies).remove(id);
                if let Some(Body::User { text, images }) = body {
                    let id = id.to_string();
                    session.undelivered(core, vec![Unsent { id, text, images }]);
                }
                return;
            };
            if !matches!(item.body, Body::User { .. }) || item.status == ItemStatus::Failed {
                return;
            }
            let mut item = item.clone();
            item.status = ItemStatus::Failed;
            session.apply(core, vec![Event::Item(Box::new(item))]);
        });
    }

    /// 程序退出了。`error` 是没料到的退出时的原因（被 [`Driver::kill`] 的不调）。交给了程序、还排在
    /// 它那边的话没送达，在对话里留一条（[`Session::undelivered`]）；等代理排着的照旧排着。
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
                body: Body::error(error.clone()),
            })));
            info.error = error.clone();
        }
        info.turn = None;
        clear_live(&mut info);
        core.retried = None;
        events.push(Event::Info(Box::new(info)));
        for id in program_asks(&core) {
            events.push(Event::Answered { id });
        }
        core.base = match error {
            Some(_) => Status::Failed,
            None => Status::Stopped,
        };
        session.apply(&mut core, events);
        // 排在程序那边的（`Delivery::Queue` 交出去、还没 `delivered` 的）随程序没了
        let mut bodies = std::mem::take(&mut *lock(&session.queued_bodies));
        let lost: Vec<Unsent> = (core.state.info.queued.iter())
            .filter_map(|queued| match bodies.remove(&queued.id)? {
                Body::User { text, images } => Some(Unsent {
                    id: queued.id.clone(),
                    text,
                    images,
                }),
                _ => None,
            })
            .collect();
        session.undelivered(&mut core, lost);
        drop(core);
        // 在等压缩完的：压不成了，排着的话照样交
        session.after_turn();
    }
}

/// 程序没说是哪类出错时，按原话猜（各家通用的说法）；猜不出是 [`Fail::Other`]，照原话显示。
pub(crate) fn guess_fail(text: &str) -> Fail {
    let lower = text.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    if has(&[
        "context length",
        "context window",
        "maximum context",
        "prompt is too long",
        "too many tokens",
    ]) {
        Fail::ContextFull
    } else if has(&["overloaded", "service unavailable", "server is busy"]) {
        Fail::Overloaded
    } else if has(&["rate limit", "rate_limit", "too many requests"]) {
        Fail::RateLimited
    } else if has(&["usage limit", "quota", "credits"]) {
        Fail::Limit
    } else if has(&[
        "unauthorized",
        "authentication",
        "invalid api key",
        "not logged in",
        "token has expired",
    ]) {
        Fail::Auth
    } else if has(&["internal server error", "bad gateway", "gateway timeout"]) {
        Fail::Server
    } else if has(&[
        "connection",
        "network",
        "timed out",
        "timeout",
        "econnreset",
        "fetch failed",
        "stream disconnected",
    ]) {
        Fail::Network
    } else {
        Fail::Other
    }
}

/// 一轮里才有的那些（重试、压缩、停止、未响应）：一轮结束、程序退出时清掉。
fn clear_live(info: &mut Info) {
    info.retry = None;
    info.compacting = None;
    info.stopping = None;
    info.stuck = false;
    info.silent = None;
}

/// kuaid 自己问的（恢复长对话前要不要压缩）的编号开头：程序退出、被结束时不跟着收起。
const IDLE_ASK: &str = "idle-";

/// 程序问的那些（程序退出、被结束时收起；kuaid 自己问的留着，见 [`IDLE_ASK`]）。
fn program_asks(core: &Core) -> Vec<String> {
    (core.state.asks.iter())
        .filter(|ask| !ask.id.starts_with(IDLE_ASK))
        .map(|ask| ask.id.clone())
        .collect()
}

/// 对话里最后一次有动静的时刻（毫秒）：说话、回答、工具、一轮结束。提示（休眠、转交写的）不算。
fn last_activity(items: &[Item]) -> u64 {
    (items.iter().rev())
        .filter(|item| !matches!(item.body, Body::Notice { .. }))
        .take(50)
        .map(|item| item.end.unwrap_or(item.at))
        .max()
        .unwrap_or(0)
}

/// 程序在跑一个工具（命令、子任务……）：这时没有输出不算未响应。
fn tool_running(core: &Core) -> bool {
    (core.state.items.iter().rev().take(200))
        .any(|item| item.running() && fr_core::agent_view::is_tool(item))
}

/// 这件事是程序的输出（说的话、思考、工具），在重试的就算重试成了；出错算重试没成。
fn output_kind(event: &Event) -> Option<bool> {
    match event {
        Event::Append { .. } => Some(true),
        Event::Item(item) => match &item.body {
            Body::Error { .. } => Some(false),
            Body::Notice { .. } | Body::Turn { .. } | Body::User { .. } | Body::Unknown => None,
            _ => Some(true),
        },
        _ => None,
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

/// 发来的一张图：解出来的内容和存盘用的扩展名。数据坏了、太大、格式不认的报错。
pub(crate) fn decode_image(image: &NewImage) -> Result<(Vec<u8>, &'static str)> {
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
    Ok((bytes, ext))
}

/// 对话记录写不进盘（磁盘满、目录不可写）：在对话里提示一次（这条不记进记录、不算干活）。
/// `items.jsonl`、`meta.json` 都写成功以后再失败再提示。
fn warn_unsaved(core: &mut Core, err: &str) {
    if core.unsaved_warned {
        return;
    }
    core.unsaved_warned = true;
    core.next_local += 1;
    let now = now_ms();
    let item = Item {
        id: format!("k{}", core.next_local),
        turn: core.turn,
        at: now,
        end: Some(now),
        status: ItemStatus::Done,
        body: Body::Notice {
            text: fr_core::tf!("对话记录保存失败：{err}", err),
            warn: true,
        },
    };
    let event = Event::Item(Box::new(item));
    core.state.apply(event.clone());
    core.pending.push(event);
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
    /// 会话列表里的名字（仓库或目录、名字）。
    pub fn key(&self) -> &str {
        &self.key
    }

    /// 现在的信息。
    pub fn info_now(&self) -> Info {
        lock(&self.core).state.info.clone()
    }
    fn sink(self: &Arc<Self>) -> Sink {
        Sink(Arc::downgrade(self))
    }

    /// 照着改、记下、攒着推出去。
    fn apply(self: &Arc<Self>, core: &mut Core, events: Vec<Event>) {
        for event in events {
            if let Some(succeeded) = output_kind(&event)
                && (core.state.info.retry.is_some() || core.retried.is_some())
            {
                self.retry_over(core, succeeded);
            }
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

    /// 重试以后有了输出：不再显示在重试；重试成了的在过程里留一行「服务器过载，重试 2 次」（没成的，
    /// 出错的那一条自己写着重试了几次）。
    fn retry_over(self: &Arc<Self>, core: &mut Core, succeeded: bool) {
        let retried = core.retried.take();
        let mut events = Vec::new();
        if core.state.info.retry.is_some() {
            let mut info = core.state.info.clone();
            info.retry = None;
            events.push(Event::Info(Box::new(info)));
        }
        if succeeded && let Some((fail, times)) = retried.filter(|(_, times)| *times > 0) {
            core.next_local += 1;
            let now = now_ms();
            events.push(Event::Item(Box::new(Item {
                id: format!("k{}", core.next_local),
                turn: core.turn,
                at: now,
                end: Some(now),
                status: ItemStatus::Done,
                body: Body::Notice {
                    text: fr_core::agent_view::retried_note(fail, times),
                    warn: true,
                },
            })));
        }
        self.apply(core, events);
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

    /// 记进 `items.jsonl`。写不进去的攒着（[`Core::unlogged`]），下次先补写；写不进时在对话里提示一次
    /// （[`warn_unsaved`]）。
    fn log_item(&self, core: &mut Core, item: &Item) {
        let Some(dir) = &self.dir else {
            return;
        };
        if let Ok(mut line) = serde_json::to_vec(item) {
            line.push(b'\n');
            core.unlogged.push(line);
        }
        let written = (|| -> std::io::Result<()> {
            if core.log.is_none() {
                let mut log = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(dir.join("items.jsonl"))?;
                if core.log_failed {
                    log.write_all(b"\n")?;
                }
                core.log = Some(log);
            }
            let Some(log) = &mut core.log else {
                return Ok(());
            };
            while let Some(line) = core.unlogged.first() {
                log.write_all(line)?;
                core.unlogged.remove(0);
            }
            Ok(())
        })();
        match written {
            Ok(()) => {
                core.log_failed = false;
                core.unsaved_warned &= core.meta_failed;
            }
            Err(err) => {
                core.log = None;
                core.log_failed = true;
                warn_unsaved(core, &err.to_string());
            }
        }
    }

    /// 收下了、交不出去的话（程序退出、等代理超时、交给程序时出错）：从排队里拿掉，在对话里留一条没
    /// 送达的（原文、图都在，界面标「未送达」）。
    fn undelivered(self: &Arc<Self>, core: &mut Core, lost: Vec<Unsent>) {
        if lost.is_empty() || core.closed {
            return;
        }
        core.unsent
            .retain(|unsent| !lost.iter().any(|gone| gone.id == unsent.id));
        let mut info = core.state.info.clone();
        info.queued
            .retain(|queued| !lost.iter().any(|gone| gone.id == queued.id));
        let mut events = vec![Event::Info(Box::new(info))];
        events.extend(
            lost.into_iter()
                .map(|unsent| Event::Item(Box::new(unsent.item(core.turn)))),
        );
        self.apply(core, events);
    }

    /// 读盘时改成没送达的那几条（[`Core::settle`]）记进 `items.jsonl`，`meta.json` 里不再留着。
    fn settle(&self) {
        let mut core = lock(&self.core);
        for item in std::mem::take(&mut core.settle) {
            self.log_item(&mut core, &item);
        }
        self.save_meta(&mut core);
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
            // 在跑的会话都没归档（从归档恢复的也写回 false）；归档时 `archive` 另写一份 true 的
            archived: false,
            resume: info.resume,
            no_resume: core.no_resume,
            work: info.work.clone(),
            preface: core.preface.clone().unwrap_or_default(),
            made: core.made.clone(),
            unsent: core.unsent.clone(),
            prefs: Some(core.prefs).filter(|prefs| *prefs != Prefs::default()),
            context: info.context,
        }
    }

    /// 归档要存的一条（[`Agents::archive`]）。
    fn archived(&self, core: &Core) -> Archived {
        let info = &core.state.info;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        Archived {
            id: format!("{}-{}", now.as_millis(), self.id),
            term: self.id.clone(),
            key: self.key.clone(),
            cwd: self.cwd.clone(),
            name: String::new(),
            title: info.title.clone(),
            // 记命令里的程序名（归档列表照它画图标、写名字；表里没有的 ACP 程序也认得出）
            program: match fr_core::preset::program_of(&self.command) {
                program if program.is_empty() => self.agent.bin().to_string(),
                program => program,
            },
            resume: (!info.session.is_empty()).then(|| info.session.clone()),
            agent: Some(self.agent),
            created: self.created,
            ended: now.as_secs(),
            reason: ArchiveReason::Manual,
            exit: None,
            cols: 0,
            rows: 0,
            last: session_last(&core.state.items),
            made: core.made.clone(),
            // 对话会话照存下的对话恢复，没有画面
            start: None,
            full_screen: false,
        }
    }

    /// 停掉程序，不再推送、不再写记录（结束、归档时）。
    fn end(&self) {
        // 先标关了再取驱动：正在启动的程序起来后自己结束（见 `Session::driver`）
        lock(&self.core).closed = true;
        if let Some(driver) = lock(&self.driver).take() {
            driver.kill();
        }
        let mut core = lock(&self.core);
        flush(&mut core);
        core.watchers.clear();
        core.log = None;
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
                    // 过点太久（kuaid 当时没在运行）：不再替他说，计划作罢
                    if now - at > RESUME_STALE {
                        let mut info = core.state.info.clone();
                        info.resume = None;
                        session.apply(&mut core, vec![Event::Info(Box::new(info))]);
                        return;
                    }
                }
                session.resume_now(at);
                return;
            }
        });
    }

    /// 到点替他说「继续」（[`Self::arm`]）。计划到记下这句话时才清掉（[`Self::send_as`]），中途 kuaid
    /// 退出了下次照样续；程序起不来的隔一会儿再试，都不成的这句留在对话里（标「未送达」，会话里写着
    /// 原因），计划作罢。开机后到点的：代理可能还没起来，最多等它 10 分钟。
    fn resume_now(self: &Arc<Self>, at: u64) {
        let text = tr("继续").to_string();
        let pending = || {
            let core = lock(&self.core);
            !core.closed && core.state.info.resume == Some(at)
        };
        for attempt in 1..=RESUME_TRIES {
            let Err(err) = self.send_as(text.clone(), Vec::new(), Some(at)) else {
                return;
            };
            debug_log("resume", &format!("{} {err:#}", self.id));
            // 已经记下（交出去出错的标了未送达）、他自己说了话、取消了的：不再试
            if !pending() {
                return;
            }
            if attempt < RESUME_TRIES {
                std::thread::sleep(Duration::from_secs(RESUME_RETRY));
            }
        }
        let mut core = lock(&self.core);
        if core.closed || core.state.info.resume != Some(at) {
            return;
        }
        let mut info = core.state.info.clone();
        info.resume = None;
        self.apply(&mut core, vec![Event::Info(Box::new(info))]);
        core.next_local += 1;
        let id = format!("u{}", core.next_local);
        let images = Vec::new();
        self.undelivered(&mut core, vec![Unsent { id, text, images }]);
    }

    /// 写 `meta.json`。写成了才算存下（[`Core::saved`]）：写不进去的下次改动时再写，并在对话里提示一次。
    fn save_meta(&self, core: &mut Core) {
        let meta = self.meta(core);
        if meta == core.saved {
            return;
        }
        if let Some(dir) = &self.dir {
            let written = serde_json::to_vec_pretty(&meta)
                .map_err(anyhow::Error::from)
                .and_then(|text| write_atomic(&dir.join("meta.json"), &text));
            if let Err(err) = written {
                core.meta_failed = true;
                warn_unsaved(core, &format!("{err:#}"));
                return;
            }
        }
        core.meta_failed = false;
        core.unsaved_warned &= core.log_failed;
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

    /// 程序没在运行就启动它（接着程序那边的会话）。起不来的写上原因（[`Self::launch_failed`]）。
    fn driver(self: &Arc<Self>) -> Result<Arc<dyn Driver>> {
        self.try_driver().inspect_err(|err| self.launch_failed(err))
    }

    /// 同 [`Self::driver`]，起不来时不写原因：要先把没送达的话标好、原因写在它们后面的用。
    fn try_driver(self: &Arc<Self>) -> Result<Arc<dyn Driver>> {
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
                prefs: core.prefs,
            }
        };
        let sink = self.sink();
        let driver = match self.agent.driver() {
            Some(ChatDriver::Claude) => claude::start(sink, &args),
            Some(ChatDriver::Codex) => codex::start(sink, &args),
            Some(ChatDriver::OpenCode) => opencode::start(sink, &args),
            Some(ChatDriver::Agy) => acp::start(sink, &args, self.agent),
            Some(ChatDriver::Acp) => acp::start(sink, &args, self.agent),
            None => Err(anyhow::anyhow!(tr("此程序不能开成对话会话"))),
        }?;
        // 启动的时候会话关了（关闭、归档；`Agents::close` 先标 `closed` 再取驱动）：刚起来的程序结束掉，
        // 不再交话
        let mut core = lock(&self.core);
        if core.closed {
            drop(core);
            driver.kill();
            return Err(ApiError::not_found(tr("会话已结束")));
        }
        core.started = Some(Instant::now());
        core.last_output = Instant::now();
        *lock(&self.driver) = Some(driver.clone());
        Ok(driver)
    }

    /// 程序起不来（[`Self::failed`]）。这期间别人已经把程序启动起来了的、会话关了的不管。
    fn launch_failed(self: &Arc<Self>, err: &anyhow::Error) {
        let _starting = lock(&self.starting);
        if lock(&self.driver).is_some() {
            return;
        }
        let mut core = lock(&self.core);
        if !core.closed {
            self.failed(&mut core, &format!("{err:#}"));
        }
    }

    /// 出错了（程序起不来、存不了图、等代理超时）：会话标出错，原因写进信息，也在对话里写一条（各端
    /// 都看得到，原来只在信息里，对话页只看到「未送达」）。同样的原因接连几次（到点继续时重试）只写
    /// 一条；往回找时跳过没送达的话。
    fn failed(self: &Arc<Self>, core: &mut Core, text: &str) {
        core.base = Status::Failed;
        let mut info = core.state.info.clone();
        info.error = text.to_string();
        let mut events = vec![Event::Info(Box::new(info))];
        let undelivered = |item: &&Item| {
            matches!(item.body, Body::User { .. }) && item.status == ItemStatus::Failed
        };
        let said = (core.state.items.iter().rev())
            .find(|item| !undelivered(item))
            .is_some_and(
                |item| matches!(&item.body, Body::Error { text: last, .. } if last == text),
            );
        if !said {
            core.next_local += 1;
            let now = now_ms();
            events.push(Event::Item(Box::new(Item {
                id: format!("k{}", core.next_local),
                turn: core.turn,
                at: now,
                end: Some(now),
                status: ItemStatus::Failed,
                body: Body::error(text),
            })));
        }
        self.apply(core, events);
    }

    fn save_images(&self, images: &[NewImage]) -> Result<Vec<SavedImage>> {
        let mut saved = Vec::new();
        for (n, image) in images.iter().enumerate() {
            let (bytes, ext) = decode_image(image)?;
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
    /// 返回这句话的编号：排着时是 [`Queued::id`]，交出去后是对话里那一条的 [`Item::id`]，前后一样。
    fn send(self: &Arc<Self>, text: String, images: Vec<SavedImage>) -> Result<String> {
        self.send_as(text, images, None)
    }

    /// 同 [`Self::send`]；`plan` 是到点自动继续的那次（[`Info::resume`] 的时刻）：计划还在才交，
    /// 期间他自己说了话、取消了的不交（回 `Ok`）。记下这句话时在同一把锁里清掉计划，不会两边都交。
    /// 等代理最多等 [`crate::proxy::background_limit`]。
    fn send_as(
        self: &Arc<Self>,
        text: String,
        images: Vec<SavedImage>,
        plan: Option<u64>,
    ) -> Result<String> {
        let id = self.message_id();
        match self.hold(&id, text, images, plan) {
            Some((text, images)) => self.deliver_as(id.clone(), text, images, plan).map(|()| id),
            None => Ok(id),
        }
    }

    /// 新的一句话的编号（`u` 加序号）。
    fn message_id(&self) -> String {
        let mut core = lock(&self.core);
        core.next_local += 1;
        format!("u{}", core.next_local)
    }

    /// 新会话带来的第一句话（`chat.open` 已经回了编号）：存图、启动程序、交出去。哪一步不成，这句话都
    /// 留在对话里（标「未送达」，原文、存下的图都在），会话里写着原因。
    fn first_message(self: &Arc<Self>, text: String, images: Vec<NewImage>) -> Result<()> {
        let lost = |saved: &[SavedImage]| {
            let mut core = lock(&self.core);
            core.next_local += 1;
            let id = format!("u{}", core.next_local);
            if core.state.info.title.is_empty() {
                let mut info = core.state.info.clone();
                info.title = default_title(&text);
                self.apply(&mut core, vec![Event::Info(Box::new(info))]);
            }
            self.undelivered(&mut core, vec![Unsent::of(&id, &text, saved)]);
        };
        let saved = match self.save_images(&images) {
            Ok(saved) => saved,
            Err(err) => {
                lost(&[]);
                let mut core = lock(&self.core);
                if !core.closed {
                    let why = fr_core::tf!("保存图片失败：{err}", err = format!("{err:#}"));
                    self.failed(&mut core, &why);
                }
                return Err(err);
            }
        };
        // 要等准备命令、等代理的照常排着（排着的存在 `meta.json` 里）；不用等的先把程序启动起来
        let deferred = {
            let hold = lock(&self.held);
            hold.busy || hold.prep.is_some()
        } || crate::proxy::blocked().is_some();
        if !deferred && let Err(err) = self.try_driver() {
            lost(&saved);
            self.launch_failed(&err);
            return Err(err);
        }
        self.send(text, saved).map(drop)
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

    /// 程序没在运行、设了代理还没就绪，或者已经有排着的：这句话（编号 `id`）排进 [`Info::queued`]，
    /// 没在等的起一个线程等代理（[`Self::wait_proxy`]），返回 None。不用等的原样还回来。`plan` 见
    /// [`Self::send_as`]：作罢了的不排，返回 None。
    fn hold(
        self: &Arc<Self>,
        id: &str,
        text: String,
        images: Vec<SavedImage>,
        plan: Option<u64>,
    ) -> Option<(String, Vec<SavedImage>)> {
        let mut hold = lock(&self.held);
        let ready = lock(&self.driver).is_some() || crate::proxy::blocked().is_none();
        if !hold.busy && hold.prep.is_none() && hold.idle.is_none() && ready {
            return Some((text, images));
        }
        let id = {
            let mut core = lock(&self.core);
            if plan.is_some_and(|at| core.state.info.resume != Some(at)) {
                return None;
            }
            let id = id.to_string();
            let mut info = core.state.info.clone();
            info.queued.push(Queued {
                id: id.clone(),
                text: text.clone(),
                images: images.len(),
                sent: false,
            });
            info.error.clear();
            info.resume = None;
            if info.title.is_empty() {
                info.title = default_title(&text);
            }
            core.unsent.push(Unsent::of(&id, &text, &images));
            self.apply(&mut core, vec![Event::Info(Box::new(info))]);
            id
        };
        hold.items.push(Held { id, text, images });
        hold.patient |= plan.is_none();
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
        let label = lock(&self.core).state.info.label().to_string();
        let waited = crate::proxy::wait_ready(
            &label,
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
                let gone = match timed_out {
                    true => Gone::TimedOut,
                    false => Gone::Sent,
                };
                self.drop_held(&items, gone);
                return;
            }
            hold.ready = true;
            std::mem::take(&mut hold.start)
        };
        if start && let Err(err) = self.driver() {
            debug_log("proxy", &format!("{} {err:#}", self.id));
        }
        self.deliver_held();
    }

    /// 依次交出排着的话（要启动程序的先启动）。交到一半又排上了（恢复长对话前要问、要压缩，见
    /// [`Self::idle_ask`]）的停下，剩下的等那边交。
    fn deliver_held(self: &Arc<Self>) {
        loop {
            let next = {
                let mut hold = lock(&self.held);
                if hold.idle.is_some() {
                    return;
                }
                if hold.items.is_empty() {
                    *hold = Hold::default();
                    return;
                }
                hold.items.remove(0)
            };
            // 程序起不来：这句和后面排着的都没送达（会话里写着原因），原文、图留在对话里
            if let Err(err) = self.try_driver() {
                debug_log("proxy", &format!("{} {err:#}", self.id));
                let mut lost = vec![next];
                lost.extend(std::mem::take(&mut *lock(&self.held)).items);
                self.drop_held(&lost, Gone::Failed);
                self.launch_failed(&err);
                return;
            }
            self.drop_held(std::slice::from_ref(&next), Gone::Sent);
            // 交给程序时出错的那句由 `deliver_as` 标「未送达」；后面排着的也不再交。沿用排队时的编号：
            // `chat.send` 回给客户端的是它
            if let Err(err) = self.deliver_as(next.id, next.text, next.images, None) {
                debug_log("proxy", &format!("{} {err:#}", self.id));
                let items = std::mem::take(&mut *lock(&self.held)).items;
                self.drop_held(&items, Gone::Failed);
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
            let text = fr_core::tf!("正在运行准备命令：{command}…", command = prep);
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
                "以下文件未能复制到新工作树：{files}",
                files = failed.join(tr("；"))
            );
            self.note(&mut core, None, text, true);
        }
        self.save_meta(&mut core);
    }

    /// 排着的这几句从 [`Info::queued`] 里拿掉：要交出去了、会话关了（[`Gone::Sent`]），交不出去
    /// （[`Gone::Failed`]、[`Gone::TimedOut`]：在对话里留一条没送达的，等代理超时的写上原因）。
    fn drop_held(self: &Arc<Self>, items: &[Held], gone: Gone) {
        if items.is_empty() && gone != Gone::TimedOut {
            return;
        }
        let mut core = lock(&self.core);
        if core.closed {
            return;
        }
        if gone != Gone::Sent {
            let lost = (items.iter())
                .map(|held| Unsent::of(&held.id, &held.text, &held.images))
                .collect();
            self.undelivered(&mut core, lost);
        }
        core.unsent
            .retain(|unsent| !items.iter().any(|held| held.id == unsent.id));
        let mut info = core.state.info.clone();
        info.queued
            .retain(|queued| !items.iter().any(|held| held.id == queued.id));
        self.apply(&mut core, vec![Event::Info(Box::new(info))]);
        if gone == Gone::TimedOut {
            let proxy = crate::proxy::current().map(|proxy| proxy.addr());
            self.failed(
                &mut core,
                &crate::proxy::timed_out(&proxy.unwrap_or_default()),
            );
        }
    }

    /// `session.cancel_launch`：不再等代理，程序不启动；排着的话（原文和附的图）还回去，客户端放回
    /// 输入框。
    fn cancel_wait(self: &Arc<Self>) -> Result<Vec<(String, Vec<NewImage>)>> {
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
        core.unsent
            .retain(|unsent| !items.iter().any(|held| held.id == unsent.id));
        core.base = Status::Stopped;
        self.apply(&mut core, vec![Event::Info(Box::new(info))]);
        Ok(items
            .into_iter()
            .map(|held| {
                let images = (held.images.into_iter())
                    .map(|saved| NewImage {
                        mime: saved.image.mime,
                        data: fr_core::b64::encode(&saved.bytes),
                        name: saved.image.name,
                    })
                    .collect();
                (held.text, images)
            })
            .collect())
    }

    /// `chat.unqueue`：撤回还排着、没交给程序的一句（等代理、准备命令时排的；留在驱动这边的，见
    /// [`Driver::queues`]），返回原文和附的图，客户端放回输入框。已经交给程序的撤回不了。
    fn unqueue(self: &Arc<Self>, queued: &str) -> Result<(String, Vec<NewImage>)> {
        let (held, withdrawn) = {
            let mut hold = lock(&self.held);
            let at = hold.items.iter().position(|held| held.id == queued);
            let held = at.map(|at| hold.items.remove(at));
            // 排着等问要不要压缩的都撤回了：不再问
            let withdrawn = match &hold.idle {
                Some(IdleWait::Asking(ask)) if held.is_some() && hold.items.is_empty() => {
                    let ask = ask.clone();
                    *hold = Hold::default();
                    Some(ask)
                }
                _ => None,
            };
            (held, withdrawn)
        };
        if let Some(ask) = withdrawn {
            self.sink().answered(&ask);
        }
        let (text, images) = match held {
            Some(held) => (held.text, held.images),
            None => {
                let driver = lock(&self.driver).clone();
                if !driver.is_some_and(|driver| driver.unqueue(queued)) {
                    bail!(ApiError::new(
                        fr_core::protocol::ErrorCode::Conflict,
                        tr("消息已发送，无法撤回")
                    ));
                }
                let body = lock(&self.queued_bodies).remove(queued);
                match body {
                    Some(Body::User { text, images }) => {
                        let images = (images.into_iter())
                            .filter_map(|image| self.saved_image(image))
                            .collect();
                        (text, images)
                    }
                    _ => (String::new(), Vec::new()),
                }
            }
        };
        let mut core = lock(&self.core);
        core.unsent.retain(|unsent| unsent.id != queued);
        let mut info = core.state.info.clone();
        info.queued.retain(|item| item.id != queued);
        self.apply(&mut core, vec![Event::Info(Box::new(info))]);
        let images = (images.into_iter())
            .map(|saved| NewImage {
                mime: saved.image.mime,
                data: fr_core::b64::encode(&saved.bytes),
                name: saved.image.name,
            })
            .collect();
        Ok((text, images))
    }

    /// 存下的一张图读回来（排着的话撤回时还给客户端）。读不到的是 None。
    fn saved_image(&self, image: Image) -> Option<SavedImage> {
        let path = self.dir.as_ref()?.join("img").join(&image.id);
        let bytes = std::fs::read(&path).ok()?;
        Some(SavedImage { image, path, bytes })
    }

    /// 交给程序（没在运行就启动它）。测试用，编号现编。
    #[cfg(test)]
    fn deliver(self: &Arc<Self>, text: String, images: Vec<SavedImage>) -> Result<()> {
        let id = self.message_id();
        self.deliver_as(id, text, images, None)
    }

    /// 交给程序（没在运行就启动它），这句话的编号是 `id`（对话里那一条的编号）；`plan` 见
    /// [`Self::send_as`]。
    fn deliver_as(
        self: &Arc<Self>,
        id: String,
        text: String,
        images: Vec<SavedImage>,
        plan: Option<u64>,
    ) -> Result<()> {
        let dropped = |core: &Core| plan.is_some_and(|at| core.state.info.resume != Some(at));
        // 计划作罢了：不为它启动程序
        if dropped(&lock(&self.core)) {
            return Ok(());
        }
        let driver = self.driver()?;
        let body = Body::User {
            text: text.clone(),
            images: images.iter().map(|saved| saved.image.clone()).collect(),
        };
        let how = {
            let mut core = lock(&self.core);
            // 拿到驱动以后刚休眠了（程序已结束）：重新启动再交
            if !(lock(&self.driver).as_ref()).is_some_and(|now| Arc::ptr_eq(now, &driver)) {
                drop(core);
                return self.deliver_as(id, text, images, plan);
            }
            // 启动程序期间他自己说了话、取消了计划：不交
            if dropped(&core) {
                return Ok(());
            }
            let busy = matches!(core.base, Status::Running) || !core.state.asks.is_empty();
            let how = match (busy, core.state.caps.steer) {
                (false, _) => Delivery::Start,
                (true, true) => Delivery::Steer,
                (true, false) => Delivery::Queue,
            };
            // 闲置久了的长对话：先问要不要压缩、先压缩（这句话先排着）
            if how == Delivery::Start
                && let Some(idle) = self.idle_ask(&core, plan.is_some())
            {
                drop(core);
                self.park_idle(id, text, images, idle, &driver);
                return Ok(());
            }
            let mut info = core.state.info.clone();
            let mut events = Vec::new();
            match how {
                Delivery::Queue => {
                    info.queued.push(Queued {
                        id: id.clone(),
                        text: text.clone(),
                        images: images.len(),
                        // 程序收下就排在它那边的（Claude）撤回不了
                        sent: !driver.queues(),
                    });
                    core.unsent.push(Unsent::of(&id, &text, &images));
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
        let message = Message {
            id,
            text,
            images,
            unattended: plan.is_some(),
        };
        if let Err(err) = driver.send(&message, how) {
            // 没交出去：这句话标「未送达」，垫的下次再垫；新开的这一轮算失败，插话的不影响在干的这一轮
            let mut core = lock(&self.core);
            if let Some(preface) = preface {
                core.preface = Some(preface);
                self.save_meta(&mut core);
            }
            match how {
                Delivery::Queue => {
                    let body = lock(&self.queued_bodies).remove(&message.id);
                    let lost = match body {
                        Some(Body::User { text, images }) => Unsent {
                            id: message.id.clone(),
                            text,
                            images,
                        },
                        _ => Unsent::of(&message.id, &message.text, &message.images),
                    };
                    self.undelivered(&mut core, vec![lost]);
                    drop(core);
                }
                Delivery::Start | Delivery::Steer => {
                    drop(core);
                    self.sink().undelivered(&message.id);
                    if how == Delivery::Start {
                        self.sink().end_turn(TurnEnd::Failed);
                    }
                }
            }
            return Err(err);
        }
        Ok(())
    }

    /// 恢复闲置的长对话（Codex、OpenCode；Claude Code 自己问）：这句话交出去前要不要先问、先压缩。
    /// 闲置超过 [`IDLE_ASK_AFTER`]、上下文超过 [`IDLE_ASK_TOKENS`] 才问；设置是保留全部的不问，
    /// 压缩后继续的直接压。`unattended`：没人在看（到点自动继续）时不问，按保留全部。OpenCode 设了
    /// 自动压缩阈值的，到了阈值也先压（它几个会话共用一个服务，阈值设不到会话上）。刚答过、刚压完的
    /// 不再问。
    fn idle_ask(&self, core: &Core, unattended: bool) -> Option<IdlePlan> {
        if !self.agent.driver().is_some_and(ChatDriver::asks_compact)
            || self.skip_idle.swap(false, Ordering::SeqCst)
        {
            return None;
        }
        let used = core.state.info.context.map_or(0, |context| context.used);
        let prefs = core.prefs;
        // 自动压缩阈值设不到会话上的（几个会话共用一个服务）
        if self.agent.driver() == Some(ChatDriver::OpenCode)
            && prefs.compact_at > 0
            && used >= prefs.compact_at
        {
            return Some(IdlePlan::Compact);
        }
        let idle = now_ms().saturating_sub(last_activity(&core.state.items));
        if idle < IDLE_ASK_AFTER || used < IDLE_ASK_TOKENS {
            return None;
        }
        match (prefs.idle(), unattended) {
            (Idle::Compact, _) => Some(IdlePlan::Compact),
            (Idle::Ask, false) => Some(IdlePlan::Ask {
                idle: idle / 60_000,
                tokens: used,
            }),
            _ => None,
        }
    }

    /// 这句话先排着（[`Hold::idle`]，列在 [`Info::queued`] 最前面），问要不要压缩，或者先压缩。之后
    /// 说的话排在它后面。
    fn park_idle(
        self: &Arc<Self>,
        id: String,
        text: String,
        images: Vec<SavedImage>,
        plan: IdlePlan,
        driver: &Arc<dyn Driver>,
    ) {
        {
            let mut hold = lock(&self.held);
            let mut core = lock(&self.core);
            let mut info = core.state.info.clone();
            info.queued.insert(
                0,
                Queued {
                    id: id.clone(),
                    text: text.clone(),
                    images: images.len(),
                    sent: false,
                },
            );
            info.error.clear();
            info.resume = None;
            if info.title.is_empty() {
                info.title = default_title(&text);
            }
            core.unsent.push(Unsent::of(&id, &text, &images));
            let mut events = vec![Event::Info(Box::new(info))];
            match plan {
                IdlePlan::Ask { idle, tokens } => {
                    core.next_local += 1;
                    let ask = format!("{IDLE_ASK}{}", core.next_local);
                    hold.idle = Some(IdleWait::Asking(ask.clone()));
                    events.push(Event::Ask(Box::new(Ask {
                        id: ask,
                        item: String::new(),
                        kind: AskKind::Compact { idle, tokens },
                    })));
                }
                IdlePlan::Compact => hold.idle = Some(IdleWait::Compacting),
            }
            self.apply(&mut core, events);
            hold.items.insert(0, Held { id, text, images });
            hold.busy = true;
            hold.ready = true;
        }
        if plan == IdlePlan::Compact {
            self.start_compact(driver);
        }
    }

    /// 叫程序压缩：压完（这一轮结束，见 [`Self::after_turn`]）交出排着的话；叫不动的写一句，照样交。
    fn start_compact(self: &Arc<Self>, driver: &Arc<dyn Driver>) {
        match driver.compact() {
            Ok(()) if driver.compact_queues() => self.release_idle(),
            Ok(()) => {}
            Err(err) => {
                let text = fr_core::tf!("压缩对话失败：{err}", err = format!("{err:#}"));
                {
                    let mut core = lock(&self.core);
                    self.note(&mut core, None, text, true);
                }
                self.release_idle();
            }
        }
    }

    /// 回答 kuaid 自己问的要不要压缩（[`IDLE_ASK`]）：压缩后继续的先压，保留全部的直接交。
    fn answer_idle(self: &Arc<Self>, ask: &Ask, answer: &Answer) -> Result<()> {
        {
            let mut hold = lock(&self.held);
            if hold.idle != Some(IdleWait::Asking(ask.id.clone())) {
                bail!(tr("此问题已回答"));
            }
            if answer.choice == fr_core::agent::COMPACT {
                hold.idle = Some(IdleWait::Compacting);
            }
        }
        self.sink().answered(&ask.id);
        if answer.choice == fr_core::agent::COMPACT {
            match self.driver() {
                Ok(driver) => self.start_compact(&driver),
                Err(_) => self.release_idle(),
            }
            return Ok(());
        }
        self.release_idle();
        Ok(())
    }

    /// 一轮结束了、程序退出了（[`Sink::end_turn`]、[`Sink::exited`]）：在等压缩完的，排着的话接着交。
    fn after_turn(self: &Arc<Self>) {
        let compacting = lock(&self.held).idle == Some(IdleWait::Compacting);
        if compacting {
            self.release_idle();
        }
    }

    /// 不再等了（答了、压完了）：排着的话依次交给程序，第一句不再问。
    fn release_idle(self: &Arc<Self>) {
        if lock(&self.held).idle.take().is_none() {
            return;
        }
        self.skip_idle.store(true, Ordering::SeqCst);
        let session = self.clone();
        std::thread::spawn(move || session.deliver_held());
    }

    /// 点了停止：显示「正在停止…」（没在干活的不算）。
    fn mark_stopping(self: &Arc<Self>) {
        let mut core = lock(&self.core);
        if core.state.info.turn.is_none() && core.base != Status::Running {
            return;
        }
        let mut info = core.state.info.clone();
        info.stopping = Some(now_ms());
        info.stuck = false;
        self.apply_quiet(&mut core, vec![Event::Info(Box::new(info))]);
    }

    /// 强制结束（`chat.kill`）：结束程序，这一轮按停下收尾，会话留着（下一句话时接着程序那边的会话）；
    /// 交给了程序、还排在它那边的话留成没送达的。kuaid 自己问的、排着等的照旧。
    fn force_end(self: &Arc<Self>) {
        let driver = lock(&self.driver).take();
        {
            let mut core = lock(&self.core);
            if core.closed {
                return;
            }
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
            let mut info = core.state.info.clone();
            info.turn = None;
            clear_live(&mut info);
            events.push(Event::Info(Box::new(info)));
            for id in program_asks(&core) {
                events.push(Event::Answered { id });
            }
            core.retried = None;
            core.base = Status::Stopped;
            self.apply(&mut core, events);
            let mut bodies = std::mem::take(&mut *lock(&self.queued_bodies));
            let lost: Vec<Unsent> = (core.state.info.queued.iter())
                .filter_map(|queued| match bodies.remove(&queued.id)? {
                    Body::User { text, images } => Some(Unsent {
                        id: queued.id.clone(),
                        text,
                        images,
                    }),
                    _ => None,
                })
                .collect();
            self.undelivered(&mut core, lost);
        }
        if let Some(driver) = driver {
            driver.force();
        }
        crate::daemon::log(&format!("对话会话 {} 已强制结束", self.id));
        self.after_turn();
    }

    /// 看一眼（[`Agents::watch_stalls`]）：点了停止 [`fr_core::agent::STOP_GRACE`] 还没停下的标停止未
    /// 生效；程序在干活、[`fr_core::agent::SILENT_AFTER`] 没有任何输出的标未响应（等确认、工具在运行、
    /// 正在压缩、在重试、点了停止的不算）。
    fn watch(self: &Arc<Self>) {
        let running = lock(&self.driver).is_some();
        let mut core = lock(&self.core);
        if core.closed {
            return;
        }
        let now = now_ms();
        let info = &core.state.info;
        let mut next = info.clone();
        if let Some(at) = info.stopping
            && now.saturating_sub(at) >= fr_core::agent::STOP_GRACE
        {
            next.stuck = true;
        }
        let quiet = core.last_output.elapsed();
        let watched = running
            && matches!(core.base, Status::Running | Status::Starting)
            && core.state.asks.is_empty()
            && info.compacting.is_none()
            && info.retry.is_none()
            && info.stopping.is_none()
            && !tool_running(&core);
        next.silent = match (watched, info.silent) {
            (false, _) => None,
            (true, Some(since)) => Some(since),
            (true, None) if quiet >= Duration::from_millis(fr_core::agent::SILENT_AFTER) => {
                Some(now.saturating_sub(quiet.as_millis() as u64))
            }
            (true, None) => None,
        };
        if next != core.state.info {
            self.apply_quiet(&mut core, vec![Event::Info(Box::new(next))]);
        }
    }

    /// 会话的设置（[`Prefs`]）照这句话带来的改，变了告诉程序。
    fn set_prefs(self: &Arc<Self>, idle: Option<Idle>, compact_at: Option<u64>) {
        let changed = {
            let mut core = lock(&self.core);
            let next = core.prefs.with(idle, compact_at);
            let changed = next != core.prefs;
            if changed {
                core.prefs = next;
                self.save_meta(&mut core);
            }
            changed.then_some(next)
        };
        if let Some(prefs) = changed
            && let Some(driver) = lock(&self.driver).clone()
        {
            driver.prefs(prefs);
        }
    }

    /// 闲置够久就休眠：结束程序（Codex、OpenCode 几个会话共用的服务留着），会话留着（[`Status::Stopped`]、
    /// [`Info::slept`]），下一句话时接着程序那边的会话（[`Self::driver`]）。有命令在跑（后台任务，见
    /// [`Driver::commands_running`]）的不休眠。会话里加一条提示：闲置了多久、释放了多少内存；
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
        if driver.commands_running(procs) {
            return false;
        }
        let freed = (driver.process().filter(|(_, own)| *own)).and_then(|(pid, _)| {
            crate::term::tree_memory(procs.get_or_insert_with(Procs::take), pid)
        });
        let span = fr_core::store::sleep_text(minutes);
        let text = match freed {
            Some(bytes) => fr_core::tf!(
                "已休眠 · 闲置 {span} · 释放 {size}",
                span = span.as_str(),
                size = fr_core::files::human_size(bytes)
            ),
            None => fr_core::tf!("已休眠 · 闲置 {span}", span = span.as_str()),
        };
        if !self.put_down(&driver, text, |core| dozy(core, after)) {
            return false;
        }
        crate::daemon::log(&format!("对话会话 {} 闲置 {minutes} 分钟，已休眠", self.id));
        true
    }

    /// 马上休眠（右键「休眠」、`kuai session sleep`）：不看闲了多久、有没有人在看，别的同 [`Self::doze`]。
    /// 已经休眠了的不用做；休眠不了回原因（给人看的一句）。
    fn sleep_now(self: &Arc<Self>) -> std::result::Result<(), String> {
        if lock(&self.held).busy {
            return Err(fr_core::i18n::tr("AI 正在工作，无法休眠。").to_string());
        }
        let Some(driver) = lock(&self.driver).clone() else {
            // 已经休眠了不用做；程序退出了（停着）没什么可释放的
            return match lock(&self.core).state.info.slept {
                true => Ok(()),
                false => Err(fr_core::i18n::tr("程序未在运行，无需休眠。").to_string()),
            };
        };
        restful(&lock(&self.core)).map_err(|why| fr_core::i18n::tr(why).to_string())?;
        let mut procs = None;
        if driver.commands_running(&mut procs) {
            return Err(fr_core::i18n::tr("有后台命令在运行，无法休眠。").to_string());
        }
        let freed = (driver.process().filter(|(_, own)| *own)).and_then(|(pid, _)| {
            crate::term::tree_memory(procs.get_or_insert_with(Procs::take), pid)
        });
        let text = match freed {
            Some(bytes) => fr_core::tf!(
                "已休眠 · 释放 {size}",
                size = fr_core::files::human_size(bytes)
            ),
            None => fr_core::i18n::tr("已休眠").to_string(),
        };
        if !self.put_down(&driver, text, |core| restful(core).is_ok()) {
            return Err(fr_core::i18n::tr("会话状态已变化，未休眠。").to_string());
        }
        crate::daemon::log(&format!("对话会话 {} 已手动休眠", self.id));
        Ok(())
    }

    /// 休眠的最后一步：程序还是 `driver`、`still` 还成立（量内存的工夫里说了话、程序退出了就作罢）时
    /// 结束程序，会话里加一条提示 `text`。休眠了回真。
    fn put_down(
        self: &Arc<Self>,
        driver: &Arc<dyn Driver>,
        text: String,
        still: impl Fn(&Core) -> bool,
    ) -> bool {
        {
            let mut core = lock(&self.core);
            let mut slot = lock(&self.driver);
            if !still(&core) || !(slot.as_ref()).is_some_and(|now| Arc::ptr_eq(now, driver)) {
                return false;
            }
            *slot = None;
            drop(slot);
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
    fn retire(self: &Arc<Self>, to: &str) {
        // 正在启动的等它起来再结束，不然起来以后又在跑
        let _starting = lock(&self.starting);
        // 排着的话作罢：在对话里留成没送达的
        let mut lost: Vec<Unsent> = Vec::new();
        {
            let mut hold = lock(&self.held);
            if hold.busy {
                self.wait_gen.fetch_add(1, Ordering::SeqCst);
                let held = std::mem::take(&mut *hold).items;
                lost.extend(
                    (held.iter()).map(|held| Unsent::of(&held.id, &held.text, &held.images)),
                );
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
                    text: fr_core::tf!("已转交给 {program}", program = to),
                    warn: false,
                },
            })));
            let mut info = core.state.info.clone();
            info.handed = true;
            info.turn = None;
            info.resume = None;
            info.wait = None;
            events.push(Event::Info(Box::new(info)));
            for ask in core.state.asks.clone() {
                events.push(Event::Answered { id: ask.id });
            }
            core.base = Status::Stopped;
            self.apply_quiet(&mut core, events);
            let mut bodies = std::mem::take(&mut *lock(&self.queued_bodies));
            for queued in core.state.info.queued.clone() {
                if let Some(Body::User { text, images }) = bodies.remove(&queued.id) {
                    lost.push(Unsent {
                        id: queued.id,
                        text,
                        images,
                    });
                }
            }
            self.undelivered(&mut core, lost);
            // 还有对不上的（不该有）：一并清掉
            core.unsent.clear();
            if !core.state.info.queued.is_empty() {
                let mut info = core.state.info.clone();
                info.queued.clear();
                self.apply_quiet(&mut core, vec![Event::Info(Box::new(info))]);
            }
            self.save_meta(&mut core);
        }
        if let Some(driver) = driver {
            driver.kill();
        }
    }

    /// 常驻进程要换新版本，程序跟着结束（[`Agents::stop_for_upgrade`]）：干到一半的这一轮按停下收尾、
    /// 写一句，记下马上自动继续（[`Info::resume`]），新程序读回来就替用户说「继续」。之后标成关了：
    /// 程序结束前吐的输出不再记。没在干活的不动。
    fn cut_for_upgrade(self: &Arc<Self>) {
        let mut core = lock(&self.core);
        let Some(started) = core.state.info.turn else {
            return;
        };
        if core.closed {
            return;
        }
        let now = now_ms();
        let mut events = finish_running(&mut core, now, TurnEnd::Stopped);
        let turn = Body::Turn {
            ms: now.saturating_sub(started),
            outcome: TurnEnd::Stopped,
        };
        let notice = Body::Notice {
            text: tr("常驻进程已更新，这一轮已中断").to_string(),
            warn: false,
        };
        for body in [turn, notice] {
            core.next_local += 1;
            events.push(Event::Item(Box::new(Item {
                id: format!("k{}", core.next_local),
                turn: core.turn,
                at: now,
                end: Some(now),
                status: ItemStatus::Done,
                body,
            })));
        }
        let mut info = core.state.info.clone();
        info.turn = None;
        info.resume = Some(now / 1000);
        events.push(Event::Info(Box::new(info)));
        for ask in core.state.asks.clone() {
            events.push(Event::Answered { id: ask.id });
        }
        core.base = Status::Stopped;
        self.apply_quiet(&mut core, events);
        core.closed = true;
        core.cut = true;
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
            reply: session_reply(&core.state.items),
            // 表里没有的 ACP 程序报命令里的程序名，界面照它画图标
            programs: (self.agent == Program::ACP)
                .then(|| vec![fr_core::preset::program_of(&self.command)]),
            agent: Some(fr_core::agent::Brief {
                ask: (core.state.asks.first())
                    .map(|ask| fr_core::agent::AskBrief::of(ask, &core.state.items)),
                ..info.brief()
            }),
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
    let since = core.last_work.into_iter().chain(core.started).max();
    restful(core).is_ok() && since.is_some_and(|at| at.elapsed() >= after)
}

/// 会话闲着、休眠了接得回来：没在干活、没在等人确认、没有排着的话，程序那边有会话、说过话。不能的回
/// 原因（[`fr_core::i18n::tr`] 的原文）。
fn restful(core: &Core) -> std::result::Result<(), &'static str> {
    let info = &core.state.info;
    if !core.state.asks.is_empty() {
        return Err("AI 正在等待确认，无法休眠。");
    }
    if core.base != Status::Idle || !info.queued.is_empty() || info.turn.is_some() {
        return Err("AI 正在工作，无法休眠。");
    }
    let talked = (core.state.items.iter().rev()).any(|item| matches!(item.body, Body::User { .. }));
    if info.session.is_empty() || !talked {
        return Err("对话尚未开始，无法休眠。");
    }
    Ok(())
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

/// 起盯未响应、停止未生效的线程（常驻进程启动时），每 [`WATCH_EVERY`] 看一遍（[`Agents::watch_stalls`]），
/// 顺带看共用的服务还要不要留着（[`Agents::keep_servers`]）。
pub fn start_watch(agents: &Agents) {
    let weak = Arc::downgrade(&agents.0);
    let _ = std::thread::Builder::new()
        .name("kuaid-chat-watch".into())
        .spawn(move || {
            loop {
                std::thread::sleep(WATCH_EVERY);
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                let agents = Agents(inner);
                agents.watch_stalls();
                agents.keep_servers();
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
    caps: Mutex<HashMap<(Program, String), (Instant, Caps)>>,
    /// 上一个新会话编号用的数（见 [`Agents::create`]）
    last_id: Mutex<u64>,
    /// 这台主机上最近一句带了设置的话的 [`Prefs`]：没带设置的新会话（手机开的）照它
    defaults: Mutex<Prefs>,
}

/// 存 [`Inner::defaults`] 的文件（在 `~/.kuai/agents/` 里）。
const PREFS_FILE: &str = "prefs.json";

/// 开会话时先放上的对话：定时任务的「继续对话」带上那次运行的（见 `crate::tasks`）。
pub struct Seed {
    /// 程序那边的对话（[`Agents::program_items`]）
    pub items: Vec<Item>,
    /// 放在末尾的一句说明
    pub note: String,
    /// 那次运行新建的工作树：交给这个会话管（结束时问删不删）
    pub made: Option<fr_core::worktree::Made>,
}

/// 刚开的会话放上 `seed` 的对话（不交给程序：程序接着自己那边的会话）。
fn plant(session: &Arc<Session>, seed: Seed) {
    let mut core = lock(&session.core);
    core.turn = (seed.items.iter()).map(|item| item.turn).max().unwrap_or(0);
    let mut events: Vec<Event> = (seed.items.into_iter())
        .map(|item| Event::Item(Box::new(item)))
        .collect();
    if !seed.note.is_empty() {
        core.next_local += 1;
        let now = now_ms();
        events.push(Event::Item(Box::new(Item {
            id: format!("k{}", core.next_local),
            turn: core.turn,
            at: now,
            end: Some(now),
            status: ItemStatus::Done,
            body: Body::Notice {
                text: seed.note,
                warn: false,
            },
        })));
    }
    session.apply_quiet(&mut core, events);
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
                session.settle();
                session.arm();
                sessions.insert(session.id.clone(), session);
            }
        }
        let defaults = (dir.as_ref())
            .and_then(|dir| std::fs::read(dir.join(PREFS_FILE)).ok())
            .and_then(|bytes| serde_json::from_slice::<Prefs>(&bytes).ok())
            .unwrap_or_default();
        Agents(Arc::new(Inner {
            dir,
            sessions: Mutex::new(sessions),
            caps: Mutex::default(),
            last_id: Mutex::default(),
            defaults: Mutex::new(defaults),
        }))
    }

    /// 这句话带来的设置：记进会话（变了告诉程序），也记成这台主机新会话的默认（手机开的会话用）。
    fn set_prefs(&self, session: &Arc<Session>, idle: Option<Idle>, compact_at: Option<u64>) {
        if idle.is_none() && compact_at.is_none() {
            return;
        }
        {
            let mut defaults = lock(&self.0.defaults);
            let next = defaults.with(idle, compact_at);
            if next != *defaults {
                *defaults = next;
                if let Some(dir) = &self.0.dir
                    && let Ok(bytes) = serde_json::to_vec(&next)
                {
                    let _ = std::fs::create_dir_all(dir);
                    let _ = write_atomic(&dir.join(PREFS_FILE), &bytes);
                }
            }
        }
        session.set_prefs(idle, compact_at);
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

    /// 对话会话 `id`（在跑的或归档了的）是哪家程序、起它的命令、目录、程序那边的会话号（没说过话的是
    /// 空的）。转交给终端里原生的程序时照它指回原来的对话。
    pub fn origin_of(&self, id: &str) -> Result<(Program, String, String, String)> {
        let session = self.session_or_archived(id)?;
        let resume = lock(&session.core).state.info.session.clone();
        Ok((
            session.agent,
            session.command.clone(),
            session.cwd.clone(),
            resume,
        ))
    }

    /// 转交时垫在第一句话前面的原对话（见 [`handoff::carry`]）：原来那家的记录读不了时用。
    pub fn preface_of(&self, id: &str) -> Result<String> {
        let session = self.session_or_archived(id)?;
        let (items, label) = {
            let core = lock(&session.core);
            (
                core.state.items.clone(),
                core.state.info.label().to_string(),
            )
        };
        Ok(handoff::carry(&items, &label, &session.id).preface)
    }

    /// `chat.open`（测试用；接口经 [`Self::open_with`]）。
    #[cfg(test)]
    pub fn open(&self, open: Open, archive: Option<&crate::archive::Archive>) -> Result<String> {
        self.open_with(open, None, archive, &[], None, None)
    }

    /// 同 [`Self::open`]；带 `worktree` 的按 `setup`（仓库的工作树设置）先新开工作树、拷文件（见
    /// `crate::worktree`），会话开在里面；设了准备命令的先运行它，再启动程序。`git_env` 是发起的
    /// 客户端的 git 环境（从远程默认分支开时获取用，见 `worktree::for_session`）。`repos`：建、建回
    /// 工作树时进仓库的写锁，和 Git 页的写操作排队。`seed`：先放上的对话（[`Seed`]）。
    pub fn open_with(
        &self,
        mut open: Open,
        setup: Option<fr_core::store::WorktreeSetup>,
        archive: Option<&crate::archive::Archive>,
        git_env: &[(String, String)],
        repos: Option<&crate::repo::Repos>,
        mut seed: Option<Seed>,
    ) -> Result<String> {
        // 附的图先核对：坏的、太大的、格式不认的当场报错，客户端把这句话放回输入框
        for image in &open.images {
            decode_image(image)?;
        }
        let locked = |root: &str, work: &mut dyn FnMut()| match repos {
            Some(repos) => repos.with_write_lock(Path::new(root), work),
            None => work(),
        };
        // 新开工作树（第三项：刚建的，开不成要删）；继续归档的、为它新建的工作树删了的照分支建回来
        let mut made = match (open.worktree.take(), &setup) {
            (Some(new), Some(setup)) => {
                let mut result = None;
                locked(&open.cwd, &mut || {
                    result = Some(crate::worktree::for_session(
                        &open.cwd, &new, setup, git_env,
                    ));
                });
                let (made, failed) = result.expect("工作树已建")?;
                open.cwd = made.path.clone();
                Some((made, failed, true))
            }
            _ => None,
        };
        if made.is_none()
            && let Some(old) = seed.as_mut().and_then(|seed| seed.made.take())
        {
            made = Some((old, Vec::new(), false));
        }
        if made.is_none()
            && !open.archive.is_empty()
            && let Some(archive) = archive
            && let Some(old) = (archive.agent_entry(&open.archive).ok()).and_then(|info| info.made)
        {
            let setup = setup.clone().unwrap_or_default();
            let mut result = None;
            locked(&old.repo, &mut || {
                result = Some(crate::worktree::restore(&old, &setup));
            });
            let (failed, again) = result.expect("工作树已建回")?;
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
            if let Some(seed) = seed.take() {
                plant(&session, seed);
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
        self.set_prefs(&session, open.idle, open.compact_at);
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
                Some((text, images)) => starter.first_message(text, images),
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
            bail!(tr("无法转交给自身"));
        }
        let (items, title, work, label) = {
            let core = lock(&old.core);
            let info = &core.state.info;
            (
                core.state.items.clone(),
                info.title.clone(),
                info.work.clone(),
                info.label().to_string(),
            )
        };
        let mut carried = handoff::carry(&items, &label, &old.id);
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
            let text = handoff::divider(&label, carried.messages, carried.full);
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
            let name = lock(&session.core).state.info.name.clone();
            old.retire(session.agent.label(&name));
        }
        crate::daemon::log(&format!("对话会话 {} 转交给 {}", old.id, session.id));
        Ok(())
    }

    /// 程序那边会话 `session` 的对话（定时任务在终端里跑的一次，见 [`transcript`]）：Claude Code 读它
    /// 存的记录，Codex 问它的服务；别的读不了。`command` 是运行的命令（认配置目录），`cwd` 是程序运行
    /// 的目录（Claude Code 按目录存记录）。
    pub fn program_items(
        &self,
        agent: Program,
        command: &str,
        cwd: &str,
        session: &str,
    ) -> Result<Vec<Item>> {
        match agent.driver() {
            Some(ChatDriver::Claude) => {
                let path = crate::claude_code::transcript_of(command, cwd, session)
                    .ok_or_else(|| ApiError::not_found(tr("未找到会话记录")))?;
                transcript::claude_file(&path)
            }
            Some(ChatDriver::Codex) => {
                let command = match command.trim() {
                    "" => agent.bin(),
                    command => command,
                };
                transcript::codex_thread(command, self.0.dir.as_deref(), session)
            }
            _ => bail!(tr("无法读取该程序的对话")),
        }
    }

    /// 各对话会话在会话列表里的名字（起新名字时避开）。
    pub fn keys(&self) -> Vec<String> {
        (lock(&self.0.sessions).values())
            .map(|session| session.key.clone())
            .collect()
    }

    /// 新会话：编号按毫秒取、在这个进程里只增不重（几个 `chat.open` 同时来也各是各的），目录独占地建
    /// （已有的——以前用过这个编号——换下一个）。
    fn create(&self, open: &Open) -> Result<Arc<Session>> {
        let command = match open.command.trim() {
            "" => open.agent.bin().to_string(),
            command => command.to_string(),
        };
        if command.is_empty() {
            anyhow::bail!(tr("预设未填写 ACP 命令"));
        }
        if let Some(root) = &self.0.dir {
            std::fs::create_dir_all(root).context(tr("无法创建会话目录"))?;
        }
        let (id, dir) = loop {
            let n = {
                let mut last = lock(&self.0.last_id);
                *last = (*last + 1).max(now_ms());
                *last
            };
            let id = format!("{}{:x}", fr_core::agent::ID_PREFIX, n);
            if self.get(&id).is_some() {
                continue;
            }
            let Some(root) = &self.0.dir else {
                break (id, None);
            };
            let dir = root.join(&id);
            match std::fs::create_dir(&dir) {
                Ok(()) => break (id, Some(dir)),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(anyhow::Error::from(err).context(tr("无法创建会话目录"))),
            }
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
            core.prefs = lock(&self.0.defaults).with(open.idle, open.compact_at);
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
        session.settle();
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

    /// `chat.send`：返回这句话的编号（见 [`fr_core::agent::Sent`]）。
    pub fn send(&self, send: fr_core::agent::Send) -> Result<String> {
        let session = self.session(&send.id)?;
        if send.text.trim().is_empty() && send.images.is_empty() {
            bail!(tr("消息不能为空"));
        }
        let images = session.save_images(&send.images)?;
        session.set_no_resume(send.no_resume);
        self.set_prefs(&session, send.idle, send.compact_at);
        let id = session.send(send.text, images)?;
        self.remember_caps(&session);
        Ok(id)
    }

    /// `chat.unqueue`：撤回还排着的一句，返回原文和附的图。
    pub fn unqueue(&self, id: &str, queued: &str) -> Result<(String, Vec<NewImage>)> {
        self.session(id)?.unqueue(queued)
    }

    /// `session.cancel_launch`（对话会话）：不再等代理；返回排着的话的原文。
    pub fn cancel_wait(&self, id: &str) -> Result<Vec<(String, Vec<NewImage>)>> {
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
        // kuaid 自己问的（恢复长对话前要不要压缩）
        if ask.id.starts_with(IDLE_ASK) {
            return session.answer_idle(&ask, &answer);
        }
        // 还在启动、启动时问的（要先登录）：交给启动的线程
        let waiting = lock(&session.starting_answers).clone();
        if let Some(waiting) = waiting
            && lock(&session.driver).is_none()
        {
            waiting
                .send(answer.clone())
                .map_err(|_| anyhow::anyhow!(tr("此问题已回答")))?;
            session.sink().answered(&ask.id);
            return Ok(());
        }
        let driver = lock(&session.driver).clone().context(tr("程序未运行"))?;
        driver.answer(&ask, &answer)?;
        session.sink().answered(&ask.id);
        // 程序收不了回答附的话（拒绝的原因）：当下一句话交给它，对话里看得见，不悄悄丢掉
        let note = answer.message.trim();
        if !note.is_empty()
            && !driver.notes()
            && let Err(err) = session.send(note.to_string(), Vec::new())
        {
            debug_log("answer", &format!("{} {err:#}", session.id));
        }
        Ok(())
    }

    /// `chat.cancel`：停下这一轮。点了就显示「正在停止…」，[`fr_core::agent::STOP_GRACE`] 没停下的
    /// 显示停止未生效（见 [`Self::watch_stalls`]），可以强制结束（[`Self::kill`]）。
    pub fn stop(&self, id: &str) -> Result<()> {
        let session = self.session(id)?;
        let Some(driver) = lock(&session.driver).clone() else {
            return Ok(());
        };
        session.mark_stopping();
        let result = driver.interrupt();
        if result.is_err() {
            session.sink().not_stopping();
        }
        result
    }

    /// `chat.kill`：强制结束程序（停止未生效、未响应时），见 [`Session::force_end`]。
    pub fn kill(&self, id: &str) -> Result<()> {
        self.session(id)?.force_end();
        Ok(())
    }

    /// `chat.compact`：压缩对话。Claude Code 发「/compact」（同输入框里打的）；别的调程序的压缩接口
    /// （没在运行先启动）。干活时不压。
    pub fn compact(&self, id: &str) -> Result<()> {
        let session = self.session(id)?;
        if session.agent.driver() == Some(ChatDriver::Claude) {
            return session.send("/compact".to_string(), Vec::new()).map(drop);
        }
        if lock(&session.core).state.info.status.busy() {
            bail!(ApiError::new(
                fr_core::protocol::ErrorCode::Conflict,
                tr("正在处理，请稍后再压缩")
            ));
        }
        session.driver()?.compact()
    }

    /// `chat.retry`：出错的那一轮（`item` 是出错的那一条）把那一轮最后说的话（连同图）再发一遍。
    /// 返回这句话的编号（同 [`Self::send`]）。
    pub fn retry(&self, id: &str, item: &str) -> Result<String> {
        let session = self.session(id)?;
        let (text, images) = {
            let core = lock(&session.core);
            let failed = core.state.item(item).context(tr("未找到这条消息"))?;
            let turn = failed.turn;
            (core.state.items.iter().rev())
                .filter(|said| said.turn == turn)
                .find_map(|said| match &said.body {
                    Body::User { text, images } => Some((text.clone(), images.clone())),
                    _ => None,
                })
                .context(tr("未找到这一轮的消息"))?
        };
        let images = (images.into_iter())
            .filter_map(|image| session.saved_image(image))
            .collect();
        session.send(text, images)
    }

    /// 看一遍各会话有没有停止未生效、未响应的（见 [`Session::watch`]）。
    pub fn watch_stalls(&self) {
        let sessions: Vec<Arc<Session>> = lock(&self.0.sessions).values().cloned().collect();
        for session in sessions {
            session.watch();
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
    /// 要的信息；没说过话的不存。归档条目要由调用方存的用 [`Self::archive`]：存成之前会话不动。
    pub fn close(&self, id: &str, archive: bool) -> Option<Archived> {
        if archive {
            return self.archive(id, Ok).ok().flatten();
        }
        let session = lock(&self.0.sessions).remove(id)?;
        session.end();
        if let Some(dir) = &session.dir {
            let _ = std::fs::remove_dir_all(dir);
        }
        None
    }

    /// 归档会话：先把归档条目交给 `save` 存下，存成了才停程序、移出在线列表、标记已归档；`save` 出错
    /// 时会话原样留着（程序照常运行），返回这个错误。没说过话的不存，直接结束、删掉目录，回 `Ok(None)`。
    pub fn archive(
        &self,
        id: &str,
        save: impl FnOnce(Archived) -> Result<Archived>,
    ) -> Result<Option<Archived>> {
        let Some(session) = lock(&self.0.sessions).get(id).cloned() else {
            return Ok(None);
        };
        let info = {
            let mut core = lock(&session.core);
            flush(&mut core);
            let talked = core
                .state
                .items
                .iter()
                .any(|item| matches!(item.body, Body::User { .. }));
            (talked && session.dir.is_some()).then(|| session.archived(&core))
        };
        let Some(info) = info else {
            self.close(id, false);
            return Ok(None);
        };
        let saved = save(info)?;
        lock(&self.0.sessions).remove(id);
        session.end();
        let mut core = lock(&session.core);
        core.saved.archived = false;
        let mut meta = session.meta(&core);
        meta.archived = true;
        if let Some(dir) = &session.dir
            && let Ok(text) = serde_json::to_vec_pretty(&meta)
            && let Err(err) = write_atomic(&dir.join("meta.json"), &text)
        {
            // 归档条目已存下：重启后它同时出现在在线列表和归档里，不会两边都找不到
            debug_log("archive", &format!("{id} {err:#}"));
        }
        Ok(Some(saved))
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
            "" => ask.agent.bin().to_string(),
            command => command.to_string(),
        };
        if command.is_empty() {
            anyhow::bail!(tr("预设未填写 ACP 命令"));
        }
        let key = (ask.agent, command.clone());
        if !ask.refresh
            && let Some((at, caps)) = lock(&self.0.caps).get(&key)
            && at.elapsed() < CAPS_KEPT
        {
            return Ok(caps.clone());
        }
        let caps = match ask.agent.driver() {
            Some(ChatDriver::Claude) => claude::probe(&command)?,
            Some(ChatDriver::Codex) => codex::probe(&command, self.0.dir.as_deref())?,
            Some(ChatDriver::OpenCode) => opencode::probe(&command)?,
            Some(ChatDriver::Agy | ChatDriver::Acp) => {
                acp::probe(&command, ask.refresh, ask.agent)?
            }
            None => bail!(tr("此程序不能开成对话会话")),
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

    /// 程序在启动、干活、等你确认或回答的会话有几个：AI 干活时不睡眠（`crate::awake`）用。等你的也算：
    /// 睡了就没法在手机上批。
    pub fn working(&self) -> usize {
        let sessions: Vec<Arc<Session>> = lock(&self.0.sessions).values().cloned().collect();
        (sessions.iter())
            .filter(|session| {
                let status = lock(&session.core).state.info.status;
                lock(&session.driver).is_some()
                    && matches!(status, Status::Starting | Status::Running | Status::Waiting)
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

    /// 马上休眠会话 `id`（见 [`Session::sleep_now`]）：`Ok(Err)` 是休眠不了的原因，`Err` 是没有这个会话。
    pub fn sleep_now(&self, id: &str) -> Result<std::result::Result<(), String>> {
        let session = lock(&self.0.sessions).get(id).cloned();
        let session = session.ok_or_else(|| ApiError::not_found(tr("会话已结束")))?;
        Ok(session.sleep_now())
    }

    /// 常驻进程换新版本前：同 [`Self::stop_all`]，干到一半的会话新程序读回来自动继续
    /// （[`Session::cut_for_upgrade`]）。
    pub fn stop_for_upgrade(&self) {
        // 写进对话的那句用常驻进程的语言（和新程序替用户说的「继续」一样），不跟发起升级的客户端
        let _lang = fr_core::i18n::scoped(None);
        let sessions: Vec<Arc<Session>> = lock(&self.0.sessions).values().cloned().collect();
        for session in &sessions {
            session.cut_for_upgrade();
        }
        self.stop_all();
    }

    /// 没换成新版本、接着用这个程序（Linux 上换程序失败）：[`Self::stop_for_upgrade`] 打断的会话
    /// 重新开着，马上自动继续。
    #[cfg(any(unix, test))]
    pub fn upgrade_failed(&self) {
        let sessions: Vec<Arc<Session>> = lock(&self.0.sessions).values().cloned().collect();
        for session in sessions {
            let cut = {
                let mut core = lock(&session.core);
                let cut = std::mem::take(&mut core.cut);
                core.closed &= !cut;
                cut
            };
            if cut {
                session.arm();
            }
        }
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
        codex::stop_all(self.0.dir.as_deref());
        opencode::stop_all();
    }

    /// 共用的服务（Codex、OpenCode）还有会话要用的留着：会话休眠了、程序没在运行也算，下一句话不用再等
    /// 服务启动。没有会话要用的过一会儿结束（各自的 `keep`）。
    pub fn keep_servers(&self) {
        let sessions: Vec<Arc<Session>> = lock(&self.0.sessions).values().cloned().collect();
        let commands = |driver: ChatDriver| -> Vec<&str> {
            (sessions.iter())
                .filter(|session| session.agent.driver() == Some(driver))
                .map(|session| session.command.as_str())
                .collect()
        };
        codex::keep(self.0.dir.as_deref(), &commands(ChatDriver::Codex));
        opencode::keep(&commands(ChatDriver::OpenCode));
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
/// 最后一段回复的头一行（列表的 `reply`，通知正文用）：最后一句是用户说的、还没回复时是空的。
fn session_reply(items: &[Item]) -> String {
    items
        .iter()
        .rev()
        .find_map(|item| match &item.body {
            Body::Assistant { text } if !text.trim().is_empty() => Some(glance(text)),
            Body::User { .. } => Some(String::new()),
            _ => None,
        })
        .unwrap_or_default()
        .chars()
        .take(200)
        .collect()
}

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
        agent: Program,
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
        let prefs = saved.prefs.unwrap_or_default();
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
                cut: false,
                no_resume,
                last_dir: PathBuf::new(),
                preface,
                made,
                unsent: Vec::new(),
                settle: Vec::new(),
                unlogged: Vec::new(),
                log_failed: false,
                meta_failed: false,
                unsaved_warned: false,
                last_output: Instant::now(),
                prefs,
                retried: None,
            }),
            driver: Mutex::new(None),
            starting: Mutex::new(()),
            starting_answers: Mutex::new(None),
            queued_bodies: Mutex::default(),
            held: Mutex::default(),
            wait_gen: AtomicU64::new(0),
            skip_idle: std::sync::atomic::AtomicBool::new(false),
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
        // 上次收下了、没交给程序的话（kuaid 退出了，送没送到不知道）：改成没送达的一条，原文、图都在。
        // 由 [`Session::settle`] 记进 `items.jsonl`；只读地看归档时不写盘
        let turn = items.iter().map(|item| item.turn).max().unwrap_or(0);
        let settle: Vec<Item> = (meta.unsent.iter())
            .filter(|unsent| !at.contains_key(&unsent.id))
            .map(|unsent| unsent.clone().item(turn))
            .collect();
        items.extend(settle.iter().cloned());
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
            context: meta.context,
            ..Default::default()
        };
        let session = Session::build(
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
        );
        lock(&session.core).settle = settle;
        session
    }
}

#[cfg(test)]
mod fake_acp_tests;
#[cfg(test)]
mod fake_codex_tests;
#[cfg(test)]
mod tests;
