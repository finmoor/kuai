//! 给安卓的入口（[`Core`]）：连接手机添加的电脑和经它连接的主机，订阅会话列表，有变化时告诉界面
//! （[`Listener`]）。
//!
//! 手机只登录电脑（[`HUB`]）：一个线程管登录（[`Session`]），在会话上开一条通道接电脑的常驻进程，订阅
//! 会话、仓库、归档、定时任务；名单（电脑上配的主机）也从这里来。名单里的每台主机一个线程，在同一个会话
//! 上各开一条通道，请电脑的常驻进程转接过去（不问人，要密码就算连不上）。电脑连不上时它们都不可用。
//!
//! 连不上时隔 1、2、5、10、30 秒重试；切到后台不重试，回到前台、换了网络马上重连。换网络时连着的先登录
//! 一个新会话，连上了再换下旧的（新网络里线路可能不同），各台跟着换到新会话上。主机密钥变了、此手机的
//! 公钥被移除不重试，等人处理。
//!
//! 开着通知时（[`Core::set_keep`]，安卓那头有前台服务）切到后台也保持连接：断了照样重试（隔得久些），
//! 定时重算待查看（静默久了的 AI 终端）。在后台会话列表只订阅状态变了的（`glance`，省电），打开着的终端、
//! 对话不再收输出，回到前台再接。
//!
//! 打开着的终端、对话（[`Core::open_term`]、[`Core::open_chat`]）记在主机上：连上、换了连接时接上，断了等
//! 重连；会话列表变了终端跟着改大小。各台待查看的会话合成一份（[`Listener::waiting_changed`]）：首页的
//! 「待查看」、通知。

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::Duration;

use fr_channel::{Connection, HostOptions};
use fr_core::offers::Offer;
use fr_core::program::Program;
use fr_core::protocol::{ApiError, CAP_SYSTEM};
use fr_core::store::Server;
use fr_front::os::OsView;
use fr_front::servers::ServerWay;
use fr_front::view::ViewTab;
use futures::StreamExt as _;

use crate::asks::FormView;
use crate::board::{ArchiveGroup, Board, SessionGroup, WaitingRow, now_ms};
use crate::chat::{self, ChatHandle, ChatListener, Still};
use crate::forge::RepoForge;
use crate::hosts::{self, Config, KEY_FILE};
use crate::keys::{Identity, KeySigner, Keys};
use crate::looks::Systems;
use crate::prompts::PromptView;
use crate::remote::Webs;
use crate::servers::{self, HostSource};
use crate::ssh::{self, KeyChanged, Line, Rejected, Session, Via, runtime};
use crate::sshpage::SshPage;
use crate::store::PluginStore;
use crate::tasks::TaskView;
use crate::term::{Shared, TermHandle, TermListener, TermPhase};
use crate::view;
use crate::work::{JobView, Jobs};

/// 电脑在主机列表里的编号（经它连接的主机用电脑上的编号）
pub const HUB: &str = "hub";
/// 连不上时依次隔这么久重试，之后都是最后一个
const RETRY: [u64; 5] = [1, 2, 5, 10, 30];
/// 在后台、开着通知时
const RETRY_KEEP: [u64; 4] = [5, 30, 60, 300];
/// 隔这么久看一次：后台、开着通知的重算待查看，前台的看过没过零点
const KEEP_TICK: Duration = Duration::from_secs(30);

/// 我这里是哪天。
fn today() -> (i32, u32, u32) {
    let at = fr_core::zone::mine().wall_at((fr_core::store::now_ms() / 1000) as i64);
    (at.year, at.month, at.day)
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct HostView {
    pub id: String,
    /// 它的机器标识；电脑没连上过它的是空的
    pub machine: String,
    pub name: String,
    pub address: String,
    pub status: HostStatus,
    /// 要人处理的（等确认、等回答、出错）有几个
    pub waiting: u32,
    /// 有新回复的会话有几个
    pub unread: u32,
    /// 上次连上的时刻（1970 年以来的秒数）；没连上过是 0
    pub connected_at: u64,
    /// 是手机登录的那台电脑；别的经它连接
    pub hub: bool,
    /// 收到过它的会话列表：没收到时列表空着、没有某个会话，都不能当真
    pub listed: bool,
    /// 怎么接入、由哪个来源自动列出；电脑自己是空的
    pub way: ServerWay,
    /// 来源说它现在没开着
    pub off: bool,
    /// 是什么系统；没连上过的是空的
    pub os: OsView,
}

/// 一台主机上的会话（[`Core::session_ids`]）。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct HostSessions {
    /// 主机的标识：手机换了一台电脑登录，会话的编号会和以前那台的一样
    pub machine: String,
    pub ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum HostStatus {
    Connecting,
    /// `jump`：经跳板机（经电脑连接的主机：电脑那段经跳板机）
    Connected {
        jump: bool,
    },
    Failed {
        reason: String,
    },
    /// 它的常驻进程被人关闭了：不再自己连，等人点「启动」（[`Core::reconnect`]）
    Closed,
    /// 电脑或跳板机的密钥和添加时记的不一样：不再重试
    KeyChanged {
        reason: String,
    },
    /// 电脑拒绝登录：此手机的公钥已被移除。不再重试，要重新添加
    Revoked {
        reason: String,
    },
    Disabled,
    /// 自动列出的主机：还没点过（[`Core::open_host`]）
    Idle,
    /// 经电脑连接的主机：电脑还没连上、连不上
    Unavailable,
}

/// 界面实现：在 Rust 的线程上调用，要自己切到界面线程。
#[uniffi::export(with_foreign)]
pub trait Listener: Send + Sync {
    /// 主机列表、某台的状态变了，或者自动列出的各段（`sources`）变了
    fn hosts_changed(&self, hosts: Vec<HostView>, sources: Vec<HostSource>);
    /// 一台主机的会话列表变了
    fn sessions_changed(&self, host: String, groups: Vec<SessionGroup>);
    /// 一台主机的归档变了（按仓库分好组的）
    fn archives_changed(&self, host: String, groups: Vec<ArchiveGroup>);
    /// 一台主机的定时任务（或运行记录、运行的状态）变了
    fn tasks_changed(&self, host: String, tasks: Vec<TaskView>);
    /// 一台主机的远程页变了
    fn ssh_changed(&self, host: String, page: SshPage);
    /// kuaid 替远程页的 ssh 问话（主机密钥、密码）：弹框，答了调 [`Core::answer_prompt`]
    fn prompt(&self, prompt: PromptView);
    /// 这一问不用答了（等太久）：关掉弹框
    fn prompt_closed(&self, id: u64);
    /// 各台待查看的会话变了（新停下的在前）
    fn waiting_changed(&self, rows: Vec<WaitingRow>);
    /// 一台主机上插件给的页面、面板变了
    fn places_changed(&self, host: String, places: PluginPlaces);
    /// 一台主机和别的主机同步的情况可能变了：开着的「同步」页重新问（[`Core::sync_board`]）
    fn sync_changed(&self, host: String);
    /// 插件正在做的、做得久的几件变了（[`crate::work`]）
    fn jobs_changed(&self, jobs: Vec<JobView>);
    /// 插件要人填的（[`crate::asks`]）：弹这一张，换了的、空的是上一张不用填了。答了调 [`Core::answer_form`]
    fn form_asked(&self, form: Option<FormView>);
}

/// 一台主机上的插件在界面上加了哪些地方：首页「插件」标签里的页面、会话「⋯」里的面板。
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct PluginPlaces {
    pub pages: Vec<ViewTab>,
    pub panels: Vec<ViewTab>,
    /// 插件带来的东西、文件由谁打开，变一次加一：别处问来的（命令、[`Core::opened_by`]……）照它重新问
    pub turn: u32,
}

impl PluginPlaces {
    /// `machine` 是主机的标识；还没连上过的没有。
    fn of(machine: &str, turn: u32) -> PluginPlaces {
        match machine.is_empty() {
            true => PluginPlaces::default(),
            false => PluginPlaces {
                pages: fr_front::view::tabs(machine, "page"),
                panels: fr_front::view::tabs(machine, "panel"),
                turn,
            },
        }
    }
}

#[derive(Debug, uniffi::Error)]
pub enum CoreError {
    Failed { reason: String },
}

impl std::fmt::Display for CoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CoreError::Failed { reason } => f.write_str(reason),
        }
    }
}

impl std::error::Error for CoreError {}

impl From<anyhow::Error> for CoreError {
    fn from(err: anyhow::Error) -> Self {
        CoreError::Failed {
            reason: format!("{err:#}"),
        }
    }
}

/// 一台主机现在的样子。
struct HostRun {
    status: HostStatus,
    connected_at: u64,
    /// 这一次开始连的时刻（连着、出错时是 None）
    connecting: Option<std::time::Instant>,
    /// 上次连上用了多久（毫秒）；还没连上过是 0
    took_ms: u64,
    board: Board,
    /// 上次交给界面的会话列表：没变就不再给
    shown: Option<Vec<SessionGroup>>,
    /// 刚从新建会话页开的对话：编号、程序、第一句话。打开它时先照这个画
    begun: Option<(String, Program, String)>,
    /// 上次交给界面的归档
    shown_archives: Option<Vec<ArchiveGroup>>,
    /// 上次交给界面的定时任务
    shown_tasks: Option<Vec<TaskView>>,
    /// 上次交给界面的远程页
    shown_ssh: Option<SshPage>,
    /// 上次交给界面的插件的页面、面板
    shown_places: PluginPlaces,
    /// 上次告诉界面的是第几次改动：状态文件的、同步的情况的
    shown_sync: (u64, u64),
    /// 插件带来的全部，和变过几次
    offers: (Vec<Offer>, BTreeMap<String, String>),
    offers_turn: u32,
    /// 线程看的信号：数变了就醒
    wake: u64,
    /// 管它的线程是第几个：旧的线程看到不是自己的就退出
    generation: u64,
    /// 换了网络、点了重新连接：连着的也重新连
    reroute: bool,
    /// 人点的：下一次连可以问人（密码、主机密钥、插件要填的），可以把没开着的开起来
    ask: bool,
    /// 连着时的连接
    conn: Option<Arc<Connection>>,
    /// 打开着的终端
    terms: Vec<Weak<Shared>>,
    /// 打开着的对话
    chats: Vec<Weak<chat::Shared>>,
    /// 打开着的、只看的对话（休眠的、归档的、外部的、任务的一次运行）
    stills: Vec<Weak<chat::Shared>>,
    /// 打开着的插件页面、面板
    views: Vec<Weak<view::Shared>>,
    /// 「远程」页打开着的网页视图
    webs: Webs,
}

impl HostRun {
    fn new(board: Board, generation: u64, status: HostStatus) -> HostRun {
        HostRun {
            connecting: matches!(status, HostStatus::Connecting).then(std::time::Instant::now),
            status,
            connected_at: 0,
            took_ms: 0,
            board,
            shown: None,
            begun: None,
            shown_archives: None,
            shown_tasks: None,
            shown_ssh: None,
            shown_places: PluginPlaces::default(),
            shown_sync: (0, 0),
            offers: Default::default(),
            offers_turn: 0,
            wake: 0,
            generation,
            reroute: false,
            ask: false,
            conn: None,
            terms: Vec::new(),
            chats: Vec::new(),
            stills: Vec::new(),
            views: Vec::new(),
            webs: Webs::default(),
        }
    }

    /// 还开着的终端（顺手去掉关了的）。
    fn open_terms(&mut self) -> Vec<Arc<Shared>> {
        self.terms.retain(|term| term.strong_count() > 0);
        self.terms.iter().filter_map(Weak::upgrade).collect()
    }

    /// 还开着的对话。
    fn open_chats(&mut self) -> Vec<Arc<chat::Shared>> {
        self.chats.retain(|chat| chat.strong_count() > 0);
        self.chats.iter().filter_map(Weak::upgrade).collect()
    }

    /// 还开着的插件页面、面板。
    fn open_views(&mut self) -> Vec<Arc<view::Shared>> {
        self.views.retain(|view| view.strong_count() > 0);
        self.views.iter().filter_map(Weak::upgrade).collect()
    }
}

struct State {
    config: Config,
    keys: Keys,
    runs: HashMap<String, HostRun>,
    /// 经电脑连接的主机：电脑上的名单（去掉电脑自己），顺序照它，插件自动列出的在后面
    servers: Vec<Server>,
    /// 电脑的会话：接上了电脑的常驻进程才有，各台经它连接
    session: Option<Arc<Session>>,
    /// 换一次会话加一：各台看到不是自己连接时的就换过去
    session_gen: u64,
    /// 上一个线程的编号（[`HostRun::generation`]）
    last_generation: u64,
    foreground: bool,
    /// 开着通知：在后台也保持连接
    keep: bool,
    /// 上次交给界面的主机列表、自动列出的各段
    shown: Option<(Vec<HostView>, Vec<HostSource>)>,
    /// 上次交给界面的待查看
    shown_waiting: Option<Vec<WaitingRow>>,
    /// 各台主机是什么系统
    systems: Systems,
}

impl State {
    fn next_generation(&mut self) -> u64 {
        self.last_generation += 1;
        self.last_generation
    }

    fn online(&self) -> bool {
        self.session.is_some()
    }

    /// 是插件自动列出的。
    fn listed(&self, id: &str) -> bool {
        let hub = self.runs.get(HUB);
        hub.is_some_and(|hub| servers::listed(hub.board.store(), id))
    }
}

pub(crate) struct Inner {
    pub(crate) dir: PathBuf,
    pub(crate) listener: Arc<dyn Listener>,
    state: Mutex<State>,
    changed: Condvar,
    /// 算好、交给界面在这把锁里一起做：晚算的列表不会被早算的盖掉
    out: Mutex<()>,
    /// 密钥库里的密钥（[`Core::set_signer`]）
    pub(crate) signer: Mutex<Option<(Arc<dyn KeySigner>, russh::keys::PublicKey)>>,
    /// 在前台：各台的会话列表订阅跟着换
    foreground_tx: tokio::sync::watch::Sender<bool>,
    /// 在后台、开着通知时定时重算待查看
    keep_ticker: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// 切到后台了，等一会儿放下「远程」页的网页视图
    pub(crate) webs_linger: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// 插件正在做的
    pub(crate) jobs: Jobs,
    /// 各台主机的「插件」管理页
    pub(crate) stores: Mutex<HashMap<String, Arc<PluginStore>>>,
    /// 看过的仓库的合并请求和检查，最近的在后
    pub(crate) forges: Mutex<Vec<Arc<RepoForge>>>,
}

#[derive(uniffi::Object)]
pub struct Core {
    pub(crate) inner: Arc<Inner>,
}

#[uniffi::export]
impl Core {
    /// `dir`：App 自己的目录；`lang`：界面语言的 BCP 47 标记。
    #[uniffi::constructor]
    pub fn new(dir: String, lang: String, listener: Arc<dyn Listener>) -> Arc<Core> {
        #[cfg(target_os = "android")]
        android_logger::init_once(
            android_logger::Config::default()
                .with_max_level(log::LevelFilter::Info)
                .with_tag("kuai-core")
                // russh 锁不住密钥内存时每次都警告（安卓的 RLIMIT_MEMLOCK 很小），没用
                .with_filter(
                    android_logger::FilterBuilder::new()
                        .parse("info,russh_cryptovec=error")
                        .build(),
                ),
        );
        fr_core::offers::Client::Mobile.set();
        fr_core::i18n::set_lang(
            fr_core::i18n::Lang::parse(&lang).unwrap_or(fr_core::i18n::Lang::En),
        );
        crate::prompts::install(listener.clone());
        let dir = PathBuf::from(dir);
        let systems = Systems::load(&dir);
        let core = Arc::new(Core {
            inner: Arc::new(Inner {
                dir,
                listener,
                state: Mutex::new(State {
                    config: Config::default(),
                    keys: Keys::default(),
                    runs: HashMap::new(),
                    servers: Vec::new(),
                    session: None,
                    session_gen: 0,
                    last_generation: 0,
                    foreground: true,
                    keep: false,
                    shown: None,
                    shown_waiting: None,
                    systems,
                }),
                changed: Condvar::new(),
                out: Mutex::new(()),
                signer: Mutex::new(None),
                foreground_tx: tokio::sync::watch::Sender::new(true),
                keep_ticker: Mutex::new(None),
                webs_linger: Mutex::new(None),
                jobs: Jobs::default(),
                stores: Mutex::default(),
                forges: Mutex::default(),
            }),
        });
        crate::asks::install(&core.inner);
        core
    }

    /// 调试版：`dir` 里有 `hosts.json` 和私钥 `key` 就搬进来（见 [`hosts::import_debug`]）。
    pub fn import_debug(&self, dir: String) -> Result<bool, CoreError> {
        Ok(hosts::import_debug(&PathBuf::from(dir), &self.inner.dir)?)
    }

    /// 用密钥库里的密钥登录（[`KeySigner`]，没有就生成），返回它的公钥（OpenSSH 格式的一行）。
    /// 在 [`Self::start`] 之前调。
    pub fn set_signer(&self, signer: Arc<dyn KeySigner>) -> Result<String, CoreError> {
        let public = crate::keys::store_public(signer.as_ref())?;
        let line = crate::keys::openssh_line(&public);
        *self.inner.signer.lock().unwrap() = Some((signer, public));
        Ok(line)
    }

    /// 此手机的公钥指纹（SHA256），没有密钥是空的。
    pub fn key_fingerprint(&self) -> String {
        let signer = self.inner.signer.lock().unwrap();
        signer.as_ref().map_or(String::new(), |(_, public)| {
            public.fingerprint(Default::default()).to_string()
        })
    }

    /// 读存着的电脑、连接它。再调用会重来。
    pub fn start(&self) -> Result<(), CoreError> {
        self.restart()
    }

    /// 存着的是旧版逐台添加的主机：已不再使用，要在电脑上移除此手机后重新添加。
    pub fn legacy_hosts(&self) -> bool {
        Config::load(&self.inner.dir).is_ok_and(|config| config.legacy())
    }
}

impl Core {
    /// 按存着的重来：连电脑，名单里的主机等电脑的名单来了再连。
    pub(crate) fn restart(&self) -> Result<(), CoreError> {
        let config = Config::load(&self.inner.dir)?;
        let keys = self.inner.keys()?;
        let (generation, opened) = {
            let mut state = self.inner.state.lock().unwrap();
            let mut opened = (Vec::new(), Vec::new());
            for run in state.runs.values_mut() {
                opened.0.extend(run.open_terms());
                opened.1.extend(run.open_chats());
            }
            state.runs.clear();
            self.inner.stores.lock().unwrap().clear();
            self.inner.forges.lock().unwrap().clear();
            state.servers.clear();
            state.session = None;
            state.session_gen += 1;
            let generation = state.next_generation();
            if config.hub.is_some() {
                let board = Board::new(false);
                let run = HostRun::new(board, generation, HostStatus::Connecting);
                state.runs.insert(HUB.to_string(), run);
            } else {
                state.systems.clear(&self.inner.dir);
            }
            state.config = config.clone();
            state.keys = keys;
            (generation, opened)
        };
        // 打开着的终端、对话不再有主机：等重连（换了电脑的接不上）
        for term in opened.0 {
            term.detach();
        }
        for chat in opened.1 {
            chat.detach();
        }
        self.inner.changed.notify_all();
        if config.hub.is_some() {
            let inner = self.inner.clone();
            std::thread::Builder::new()
                .name("host-hub".into())
                .spawn(move || run_hub(inner, 0, generation))
                .map_err(anyhow::Error::from)?;
        }
        self.inner.publish_hosts();
        self.inner.publish_waiting();
        Ok(())
    }
}

#[uniffi::export]
impl Core {
    pub fn hosts(&self) -> Vec<HostView> {
        self.inner.host_views().0
    }

    /// App 回到前台、切到后台。回到前台时断了的马上重连，打开着的终端改成手机的大小（人在看手机）、
    /// 对话接着收；切到后台时它们不再收。
    pub fn set_foreground(&self, on: bool) {
        crate::term::set_foreground(on);
        let mut state = self.inner.state.lock().unwrap();
        state.foreground = on;
        let (mut terms, mut chats, mut views) = (Vec::new(), Vec::new(), Vec::new());
        for run in state.runs.values_mut() {
            if on {
                run.wake += 1;
            }
            terms.extend(run.open_terms());
            chats.extend(run.open_chats());
            views.extend(run.open_views());
        }
        drop(state);
        self.inner.foreground_tx.send_replace(on);
        self.inner.changed.notify_all();
        for term in terms {
            match on {
                true => term.take(),
                false => term.pause(),
            }
        }
        for chat in chats {
            match on {
                true => chat.resume(),
                false => chat.pause(),
            }
        }
        for view in views {
            match on {
                true => view.resume(),
                false => view.pause(),
            }
        }
        self.inner.linger_webs(on);
        self.inner.update_keep_ticker();
    }

    /// 开着通知（安卓那头的前台服务在跑）：切到后台也保持连接，断了照样重试。
    pub fn set_keep(&self, on: bool) {
        let mut state = self.inner.state.lock().unwrap();
        if state.keep == on {
            return;
        }
        state.keep = on;
        // 在后台等着的线程（不重试的）重新算等多久
        for run in state.runs.values_mut() {
            run.wake += 1;
        }
        drop(state);
        self.inner.changed.notify_all();
        self.inner.update_keep_ticker();
    }

    /// 界面语言换了：之后的文字按新的写，主机、会话列表、待查看重算一次。
    /// 开着通知时进程一直在，不重开就一直是旧的语言。
    pub fn set_lang(&self, lang: String) {
        let lang = fr_core::i18n::Lang::parse(&lang).unwrap_or(fr_core::i18n::Lang::En);
        if fr_core::i18n::lang() == lang {
            return;
        }
        fr_core::i18n::set_lang(lang);
        fr_channel::relang(lang.code());
        self.inner.publish_hosts();
        self.inner.publish_all();
    }

    /// 各台待查看的会话（新停下的在前）：前台服务起来时先拿一份，之后看 [`Listener::waiting_changed`]。
    pub fn waiting(&self) -> Vec<WaitingRow> {
        self.inner.waiting_rows()
    }

    /// 主机 `host` 上现在有哪些会话；没收到过列表的是 None，不能当成都结束了。
    pub fn session_ids(&self, host: String) -> Option<HostSessions> {
        self.inner
            .read_board(&host, |board| {
                board.arrived().then(|| HostSessions {
                    machine: board.machine().to_string(),
                    ids: board.ids(),
                })
            })
            .flatten()
    }

    /// 在通知上回答确认（[`WaitingRow::ask`] 里的选项）。要等主机回话，最多 `wait` 毫秒，在 IO 线程上调。
    pub fn answer_ask(
        &self,
        host: String,
        session: String,
        ask: String,
        choice: String,
        wait: u32,
    ) -> Result<(), CoreError> {
        let failed = |text| CoreError::Failed {
            reason: fr_core::i18n::tr(text).to_string(),
        };
        let conn = (self.inner.conn_of(&host)).ok_or_else(|| failed("主机未连接"))?;
        let answer = fr_core::agent::Answer {
            id: session,
            ask,
            choice,
            ..Default::default()
        };
        // 网络断在半路：不等保活判断出来，系统只给广播十来秒
        let wait = std::time::Duration::from_millis(wait.into());
        let told = async { tokio::time::timeout(wait, conn.agent_answer(&answer)).await };
        runtime()
            .block_on(told)
            .map_err(|_| failed("主机未响应"))??;
        Ok(())
    }

    /// 网络变了（换了 Wi-Fi、切到移动数据）：电脑重新选线路，各台跟着换到新会话上。
    pub fn network_changed(&self) {
        log::info!("Network changed, selecting a route");
        self.inner.reroute(HUB, false);
    }

    /// 马上重连这一台（「连接」「重新连接」「启动」）。经电脑连接的主机因电脑连不上而不可用时重连电脑。
    pub fn reconnect(&self, host: String) {
        let (idle, away) = {
            let state = self.inner.state.lock().unwrap();
            let status = state.runs.get(&host).map(|run| &run.status);
            let idle = status == Some(&HostStatus::Idle);
            let away = status == Some(&HostStatus::Unavailable) || (idle && !state.online());
            (idle, away)
        };
        match (away, idle) {
            (true, _) => self.inner.reroute(HUB, true),
            (_, true) => self.inner.open_listed(&host, true),
            _ => self.inner.reroute(&host, true),
        }
    }

    /// 在手机上看了这个会话。
    pub fn see(&self, host: String, session: String) {
        let mut state = self.inner.state.lock().unwrap();
        if let Some(run) = state.runs.get_mut(&host) {
            run.board.see(&session);
        }
        drop(state);
        self.inner.tell_seen(&host);
        self.inner.publish(&host);
    }

    /// 打开一个终端：画面和状态推给 `listener`，照手机的大小（打开算手机操作）。界面关掉时放下返回的
    /// 对象（Kotlin 里 `close()`）。
    pub fn open_term(
        &self,
        host: String,
        term: String,
        listener: Arc<dyn TermListener>,
    ) -> Arc<TermHandle> {
        let shared = {
            let mut state = self.inner.state.lock().unwrap();
            match state.runs.get_mut(&host) {
                Some(run) => {
                    let shared = Shared::new(&term, run.board.info(&term), listener);
                    shared.claim();
                    run.open_terms();
                    run.terms.push(Arc::downgrade(&shared));
                    // 在锁里接上：和换连接（`set_conn`）排着先后，不会接到换下来的旧连接上
                    if let Some(conn) = run.conn.clone() {
                        shared.attach(conn, true);
                    }
                    shared
                }
                None => {
                    let shared = Shared::new(&term, None, listener.clone());
                    listener.phase_changed(TermPhase::Lost {
                        reason: String::new(),
                    });
                    shared
                }
            }
        };
        self.see(host, term);
        Arc::new(TermHandle { shared })
    }

    /// 打开一个对话会话：排好的行和状态推给 `listener`。界面关掉时放下返回的对象（Kotlin 里 `close()`）。`sub`：看它
    /// 派出去的哪个子会话（[`fr_front::chat::SubRow::id`]，只看），空着是它自己。
    pub fn open_chat(
        &self,
        host: String,
        session: String,
        sub: String,
        listener: Arc<dyn ChatListener>,
    ) -> Arc<ChatHandle> {
        let shared = {
            let mut state = self.inner.state.lock().unwrap();
            match state.runs.get_mut(&host) {
                Some(run) => {
                    let (cwd, root, inside) = run
                        .board
                        .info(&session)
                        .map(|info| {
                            let start = info.start.as_ref();
                            let inside = (run.board)
                                .runner_mark(start.and_then(|start| start.runner.as_ref()));
                            (info.cwd.clone(), root_of(&info.key), inside)
                        })
                        .unwrap_or_default();
                    let shared = chat::Shared::new(&session, &sub, &cwd, listener);
                    shared.set_root(&root);
                    shared.set_inside(&inside.map(|mark| mark.name).unwrap_or_default());
                    let begun = run
                        .begun
                        .take_if(|(id, ..)| *id == session && sub.is_empty());
                    shared.recall(format!("{host}|{session}|{sub}|{cwd}"));
                    if let Some((_, agent, text)) = begun {
                        shared.opened(agent, &text);
                    }
                    run.open_chats();
                    run.chats.push(Arc::downgrade(&shared));
                    if let Some(conn) = run.conn.clone() {
                        shared.attach(conn);
                    }
                    shared
                }
                None => {
                    let shared = chat::Shared::new(&session, &sub, "", listener.clone());
                    listener.phase_changed(TermPhase::Lost {
                        reason: String::new(),
                    });
                    shared
                }
            }
        };
        self.see(host, session);
        Arc::new(ChatHandle { shared })
    }

    /// 打开休眠的、归档的终端，任务的一次运行里那个 AI 程序存的对话（只看，读得出的才有：
    /// [`crate::term::TermSlept`]、[`crate::board::ArchivedRow`] 的 `transcript`、`talk_saved`，
    /// [`crate::tasks::RunView`] 的 `answer`；归档的 `term` 是 `archive:` 加归档的编号，运行的是 `run:` 加运行的编号）：
    /// kuaid 读出来（`term.transcript`），读到了推给 `listener`；读不到时推「连接中断」写原因，界面照旧
    /// 显示存下的画面。`sub` 同 [`Self::open_chat`]。
    pub fn open_term_chat(
        &self,
        host: String,
        term: String,
        sub: String,
        listener: Arc<dyn ChatListener>,
    ) -> Arc<ChatHandle> {
        let found = (self.inner)
            .read_board(&host, |board| {
                if let Some(id) = term.strip_prefix(fr_core::protocol::ARCHIVE_TERM) {
                    let info = board.archive(id)?;
                    return Some((info.cwd.clone(), root_of(&info.key), info.talk()?));
                }
                if let Some(id) = term.strip_prefix(fr_core::protocol::RUN_TERM) {
                    let run = board.task_run(id)?;
                    let (root, cwd) = board.run_dirs(run);
                    return Some((cwd, root, run.talk()?));
                }
                let info = board.info(&term)?;
                let agent = info.slept.as_ref()?.talk()?;
                Some((info.cwd.clone(), root_of(&info.key), agent))
            })
            .flatten();
        let cwd = found.as_ref().map_or("", |(cwd, _, _)| cwd.as_str());
        let shared = chat::Shared::archived(&term, &sub, cwd, listener);
        if let Some((_, root, _)) = &found {
            shared.set_root(root);
        }
        let still = found.map(|(_, _, agent)| Still {
            agent,
            reference: None,
        });
        self.open_still(&host, shared, still)
    }

    /// 每秒调一次（界面显示着时）：状态里有时长（静默 3 分钟），到时候会变。
    pub fn tick(&self) {
        self.inner.publish_all();
    }
}

impl Core {
    /// 打开只看的对话 `still`；没有的是列表里没有它，或者读不出它的程序。没连着的先写原因，连上以后读
    /// （[`Inner::set_conn`]）。
    pub(crate) fn open_still(
        &self,
        host: &str,
        shared: Arc<chat::Shared>,
        still: Option<Still>,
    ) -> Arc<ChatHandle> {
        if let Some(still) = &still {
            shared.want(still.clone());
        }
        self.inner.keep_still(host, &shared);
        let lose = |reason: String| shared.set_phase(TermPhase::Lost { reason });
        match (still, self.live(host)) {
            (Some(still), Ok(conn)) => shared.read(still, conn),
            (None, _) => {
                log::warn!("Cannot open read-only chat: missing from list or program unknown");
                lose(fr_core::i18n::tr("无法读取该程序的对话").to_string())
            }
            (_, Err(err)) => lose(err.to_string()),
        }
        Arc::new(ChatHandle { shared })
    }
}

impl Inner {
    /// 登录用的密钥：密钥库的在前，调试版导入的私钥文件在后。
    pub(crate) fn keys(&self) -> anyhow::Result<Keys> {
        let mut identities = Vec::new();
        if let Some((signer, public)) = self.signer.lock().unwrap().clone() {
            identities.push(Identity::Store { public, signer });
        }
        let key_path = self.dir.join(KEY_FILE);
        if key_path.exists() {
            identities.push(Identity::File(ssh::load_key(&key_path)?));
        }
        Ok(Keys::new(identities))
    }

    /// 连着时这台的连接。
    pub(crate) fn conn_of(&self, host: &str) -> Option<Arc<Connection>> {
        let state = self.state.lock().unwrap();
        state.runs.get(host).and_then(|run| run.conn.clone())
    }

    /// 连着的这台这次连上用了多久（毫秒）；没连着、不知道是 None。
    pub(crate) fn took_ms(&self, host: &str) -> Option<u64> {
        let state = self.state.lock().unwrap();
        let run = state.runs.get(host)?;
        let connected = matches!(run.status, HostStatus::Connected { .. });
        (connected && run.took_ms > 0).then_some(run.took_ms)
    }

    /// 刚开了一个对话（[`HostRun::begun`]）。
    pub(crate) fn begun(&self, host: &str, begun: (String, Program, String)) {
        if let Some(run) = self.state.lock().unwrap().runs.get_mut(host) {
            run.begun = Some(begun);
        }
    }

    /// 看这台的会话列表（还有仓库、预设）。没有这台是 None。
    pub(crate) fn read_board<T>(&self, host: &str, f: impl FnOnce(&Board) -> T) -> Option<T> {
        let state = self.state.lock().unwrap();
        state.runs.get(host).map(|run| f(&run.board))
    }

    /// 同 [`Self::read_board`]，连同「远程」页打开着的网页视图。
    pub(crate) fn read_remote<T>(
        &self,
        host: &str,
        f: impl FnOnce(&Board, &Webs) -> T,
    ) -> Option<T> {
        let state = self.state.lock().unwrap();
        state.runs.get(host).map(|run| f(&run.board, &run.webs))
    }

    /// 改「远程」页打开着的网页视图；没有这台主机是 None。改完另外调 [`Self::publish`]。
    pub(crate) fn with_webs<T>(&self, host: &str, f: impl FnOnce(&mut Webs) -> T) -> Option<T> {
        let mut state = self.state.lock().unwrap();
        state.runs.get_mut(host).map(|run| f(&mut run.webs))
    }

    /// 各台主机的编号。
    pub(crate) fn run_ids(&self) -> Vec<String> {
        self.state.lock().unwrap().runs.keys().cloned().collect()
    }

    /// 主机 `machine`（它的标识）的远程页上那台 `id` 叫什么。
    pub(crate) fn ssh_name(&self, machine: &str, id: &str) -> Option<String> {
        let state = self.state.lock().unwrap();
        let run = (state.runs.values()).find(|run| run.board.machine() == machine)?;
        Some(run.board.store().host(id)?.name.clone())
    }

    /// 开着的对话会话 `session` 现在的工作目录（见 [`chat::Shared::cwd_now`]）；没开着是 None。
    pub(crate) fn chat_cwd(&self, host: &str, session: &str) -> Option<String> {
        let mut state = self.state.lock().unwrap();
        let run = state.runs.get_mut(host)?;
        let chat = run
            .open_chats()
            .into_iter()
            .find(|chat| chat.id == session && chat.sub.is_empty())?;
        drop(state);
        Some(chat.cwd_now())
    }

    /// 电脑和经它连接的主机（电脑上的那条）。
    pub(crate) fn with_hosts<T>(&self, f: impl FnOnce(&Config, &[Server]) -> T) -> T {
        let state = self.state.lock().unwrap();
        f(&state.config, &state.servers)
    }

    /// 这个线程还管着这台（没删、没停用、没重新开始）。
    fn owns(&self, id: &str, generation: u64) -> bool {
        let state = self.state.lock().unwrap();
        state
            .runs
            .get(id)
            .is_some_and(|run| run.generation == generation)
    }

    /// 叫这台重新连（连着的先连新的再换下旧的）。`ask`：是人点的。
    fn reroute(&self, id: &str, ask: bool) {
        let mut state = self.state.lock().unwrap();
        if let Some(run) = state.runs.get_mut(id) {
            run.wake += 1;
            run.reroute = true;
            run.ask |= ask;
        }
        drop(state);
        self.changed.notify_all();
    }

    /// 打开自动列出的一台：没连过的现在开线程连，没连上的再试一次；连着的、别的主机不动。
    /// `ask`：是人点的（见 [`dial_host`]）。
    pub(crate) fn open_listed(self: &Arc<Self>, id: &str, ask: bool) {
        let spawn = {
            let mut state = self.state.lock().unwrap();
            if !state.listed(id) {
                return;
            }
            let (generation, online) = (state.next_generation(), state.online());
            let Some(run) = state.runs.get_mut(id) else {
                return;
            };
            match run.status {
                HostStatus::Idle => {
                    run.generation = generation;
                    run.status = match online {
                        true => HostStatus::Connecting,
                        false => HostStatus::Unavailable,
                    };
                }
                HostStatus::Failed { .. } | HostStatus::Closed => run.reroute = true,
                _ => return,
            }
            run.ask |= ask;
            run.wake += 1;
            (run.generation == generation).then_some(generation)
        };
        self.changed.notify_all();
        if let Some(generation) = spawn {
            self.spawn_host(id.to_string(), generation);
            self.publish_hosts();
        }
    }

    /// 开这台的线程（[`run_host`]）。
    fn spawn_host(self: &Arc<Self>, id: String, generation: u64) {
        let inner = self.clone();
        let wake = {
            let state = self.state.lock().unwrap();
            state.runs.get(&id).map_or(0, |run| run.wake)
        };
        let spawned = std::thread::Builder::new()
            .name(format!("host-{id}"))
            .spawn(move || run_host(inner, id, wake, generation));
        if let Err(err) = spawned {
            log::warn!("Could not start host thread: {err}");
        }
    }

    /// 取走「人点的」。
    fn take_ask(&self, id: &str) -> bool {
        let mut state = self.state.lock().unwrap();
        let run = state.runs.get_mut(id);
        run.is_some_and(|run| std::mem::take(&mut run.ask))
    }

    /// 取走「重新连」。
    fn take_reroute(&self, id: &str) -> bool {
        let mut state = self.state.lock().unwrap();
        state
            .runs
            .get_mut(id)
            .is_some_and(|run| std::mem::take(&mut run.reroute))
    }

    /// 在前台，开着通知。
    fn foreground(&self) -> (bool, bool) {
        let state = self.state.lock().unwrap();
        (state.foreground, state.keep)
    }

    /// 写着几点的过了零点、换了时区要重写：会话列表、开着的对话。
    pub(crate) fn retime(self: &Arc<Self>) {
        self.publish_all();
        let chats: Vec<_> = (self.state.lock().unwrap().runs.values_mut())
            .flat_map(|run| run.open_chats())
            .collect();
        chats.iter().for_each(|chat| chat.schedule());
    }

    /// 每隔 [`KEEP_TICK`]：在后台、开着通知的重算待查看（静默久了的 AI 终端到时候才算）；在前台的过了零点
    /// 重写时间。
    fn update_keep_ticker(self: &Arc<Self>) {
        let want = self.foreground() != (false, false);
        let mut ticker = self.keep_ticker.lock().unwrap();
        match (want, ticker.is_some()) {
            (true, false) => {
                let weak = Arc::downgrade(self);
                *ticker = Some(runtime().spawn(async move {
                    let mut day = today();
                    loop {
                        tokio::time::sleep(KEEP_TICK).await;
                        let Some(inner) = weak.upgrade() else {
                            return;
                        };
                        let was = std::mem::replace(&mut day, today());
                        match inner.foreground() {
                            (false, _) => inner.publish_all(),
                            _ if was != day => inner.retime(),
                            _ => {}
                        }
                    }
                }));
            }
            (false, true) => {
                if let Some(ticker) = ticker.take() {
                    ticker.abort();
                }
            }
            _ => {}
        }
    }

    /// 等到这台的信号变了（`seen` 以外的数），最多等 `limit`。返回新的数；这台没了、换了线程是 None。
    fn wait(&self, id: &str, generation: u64, seen: u64, limit: Option<Duration>) -> Option<u64> {
        let mut state = self.state.lock().unwrap();
        let deadline = limit.map(|limit| std::time::Instant::now() + limit);
        loop {
            let run = state
                .runs
                .get(id)
                .filter(|run| run.generation == generation)?;
            if run.wake != seen {
                return Some(run.wake);
            }
            match deadline {
                None => state = self.changed.wait(state).unwrap(),
                Some(deadline) => {
                    let left = deadline.saturating_duration_since(std::time::Instant::now());
                    if left.is_zero() {
                        return Some(seen);
                    }
                    state = self.changed.wait_timeout(state, left).unwrap().0;
                }
            }
        }
    }

    /// 电脑的会话和第几个。
    /// 电脑现在的 SSH 会话（没连上是 None）。
    pub(crate) fn hub_session(&self) -> Option<Arc<Session>> {
        self.state.lock().unwrap().session.clone()
    }

    fn session(&self) -> (Option<Arc<Session>>, u64) {
        let state = self.state.lock().unwrap();
        (state.session.clone(), state.session_gen)
    }

    /// 换上电脑的会话（None 是电脑连不上）：叫醒各台跟着换。`generation` 是电脑的线程，旧的不算数。
    fn set_session(&self, session: Option<Arc<Session>>, generation: u64) {
        {
            let mut state = self.state.lock().unwrap();
            let ours = (state.runs.get(HUB)).is_some_and(|run| run.generation == generation);
            let same = match (&state.session, &session) {
                (Some(old), Some(new)) => Arc::ptr_eq(old, new),
                (None, None) => true,
                _ => false,
            };
            if !ours || same {
                return;
            }
            state.session = session;
            state.session_gen += 1;
            for (id, run) in state.runs.iter_mut() {
                if id != HUB {
                    run.wake += 1;
                }
            }
        }
        self.changed.notify_all();
    }

    /// 电脑改了名字：跟着换，存下来（没连上时也写新的）。
    fn rename_hub(&self) {
        let config = {
            let mut state = self.state.lock().unwrap();
            let called = (state.runs.get(HUB))
                .map(|run| run.board.store().called.clone())
                .unwrap_or_default();
            match &mut state.config.hub {
                Some(hub) if !called.is_empty() && hub.name != called => hub.name = called,
                _ => return,
            }
            state.config.clone()
        };
        if let Err(err) = config.save(&self.dir) {
            log::warn!("Could not save computer name: {err:#}");
        }
        self.publish_hosts();
    }

    /// 电脑的名单来了：去掉电脑自己那条（`hub_machine` 是它的标识），新加的开线程连（自动列出的等人点）、
    /// 删了的去掉，停用、启用了的重来。
    fn sync_servers(self: &Arc<Self>, hub_machine: &str) {
        let mut spawn = Vec::new();
        {
            let mut state = self.state.lock().unwrap();
            let Some(hub) = state.runs.get(HUB) else {
                return;
            };
            let servers = servers::named(hub.board.store(), hub_machine);
            if servers == state.servers {
                drop(state);
                // 各台没变，来源说的（谁没开着、没列成）可能变了
                return self.publish_hosts();
            }
            let old = std::mem::replace(&mut state.servers, servers.clone());
            state
                .runs
                .retain(|id, _| id == HUB || servers.iter().any(|server| server.id == *id));
            let online = state.online();
            for server in &servers {
                let before = old.iter().find(|old| old.id == server.id);
                if before.is_some_and(|old| old.disabled == server.disabled) {
                    continue;
                }
                let generation = state.next_generation();
                let status = servers::first(server, state.listed(&server.id), online);
                let connects = !matches!(status, HostStatus::Disabled | HostStatus::Idle);
                match state.runs.get_mut(&server.id) {
                    Some(run) => {
                        run.generation = generation;
                        run.wake += 1;
                        run.status = status;
                    }
                    None => {
                        let board = Board::new(false);
                        let run = HostRun::new(board, generation, status);
                        state.runs.insert(server.id.clone(), run);
                    }
                }
                if connects {
                    spawn.push((server.id.clone(), generation));
                }
            }
        }
        self.changed.notify_all();
        self.publish_waiting();
        for (id, generation) in spawn {
            self.spawn_host(id, generation);
        }
        self.publish_hosts();
    }

    /// 电脑上的插件变了（装了、启用了）：刚才没连上的可能就是缺它，各台再试一次。
    fn retry_failed(&self) {
        let mut state = self.state.lock().unwrap();
        for (id, run) in state.runs.iter_mut() {
            if id != HUB && matches!(run.status, HostStatus::Failed { .. }) {
                run.wake += 1;
            }
        }
        drop(state);
        self.changed.notify_all();
    }

    fn set_status(&self, id: &str, status: HostStatus) {
        {
            let mut state = self.state.lock().unwrap();
            let Some(run) = state.runs.get_mut(id) else {
                return;
            };
            match &status {
                HostStatus::Connecting => {
                    run.connecting.get_or_insert_with(std::time::Instant::now);
                }
                HostStatus::Connected { .. } => {
                    run.connected_at = now_ms() / 1000;
                    if let Some(since) = run.connecting.take() {
                        run.took_ms = since.elapsed().as_millis() as u64;
                    }
                }
                _ => run.connecting = None,
            }
            run.status = status;
        }
        self.publish(id);
        self.publish_hosts();
    }

    fn with_board(&self, id: &str, change: impl FnOnce(&mut Board)) {
        let first = {
            let mut state = self.state.lock().unwrap();
            let Some(run) = state.runs.get_mut(id) else {
                return;
            };
            let before = run.board.arrived();
            change(&mut run.board);
            run.board.arrived() != before
        };
        self.tell_seen(id);
        self.publish(id);
        // 头一份列表是空的：会话没有变化，「收到过了」要另外交给界面
        if first {
            self.publish_hosts();
        }
    }

    /// 主机列表：电脑在前，经它连接的照电脑上的名单（自己加的、自动列出的一个来源一段）；和这些来源。
    pub(crate) fn host_views(&self) -> (Vec<HostView>, Vec<HostSource>) {
        let state = self.state.lock().unwrap();
        let (Some(hub), Some(board)) =
            (&state.config.hub, state.runs.get(HUB).map(|run| &run.board))
        else {
            return Default::default();
        };
        let view = |id: &str, machine: String, name: String, address: String| {
            let run = state.runs.get(id)?;
            let online = matches!(run.status, HostStatus::Connected { .. });
            let (waiting, unread) = run.board.counts(online);
            Some(HostView {
                id: id.to_string(),
                machine,
                name,
                address,
                // 电脑没连上时点它也连不了
                status: match run.status {
                    HostStatus::Idle if !state.online() => HostStatus::Unavailable,
                    _ => run.status.clone(),
                },
                waiting,
                unread,
                connected_at: run.connected_at,
                hub: id == HUB,
                listed: run.board.arrived(),
                way: ServerWay::default(),
                off: false,
                os: state.systems.view(id),
            })
        };
        let (items, sources) = servers::table(board.store(), board.machine());
        let others = items.into_iter().filter_map(|item| {
            let server = state.servers.iter().find(|server| server.id == item.id)?;
            Some(HostView {
                way: item.way,
                off: item.off,
                ..view(
                    &item.id,
                    server.machine.clone().unwrap_or_default(),
                    item.name,
                    server.shown_target(),
                )?
            })
        });
        let me = board.machine().to_string();
        let hosts = (view(HUB, me, hub.name.clone(), hub.hop.shown()).into_iter())
            .chain(others)
            .collect();
        (hosts, sources)
    }

    /// 各台待查看的会话：电脑在前，经它连接的照名单，合起来新停下的在前。停用了、要人处理（密钥变了、
    /// 公钥被移除）的主机不算；暂时连不上的照最后知道的算。
    fn waiting_rows(&self) -> Vec<WaitingRow> {
        let state = self.state.lock().unwrap();
        let Some(hub) = &state.config.hub else {
            return Vec::new();
        };
        let hosts = std::iter::once((HUB, hub.name.as_str()))
            .chain((state.servers.iter()).map(|server| (server.id.as_str(), server.name.as_str())));
        let mut rows: Vec<WaitingRow> = hosts
            .filter_map(|(id, name)| {
                let run = state.runs.get(id)?;
                let counted = !matches!(
                    run.status,
                    HostStatus::Disabled
                        | HostStatus::KeyChanged { .. }
                        | HostStatus::Revoked { .. }
                );
                counted.then(|| run.board.waiting_rows(id, name))
            })
            .flatten()
            .collect();
        rows.sort_by_key(|row| std::cmp::Reverse(row.since));
        rows
    }

    /// 待查看变了就交给界面。
    fn publish_waiting(&self) {
        let _out = self.out.lock().unwrap();
        let rows = self.waiting_rows();
        {
            let mut state = self.state.lock().unwrap();
            if state.shown_waiting.as_ref() == Some(&rows) {
                return;
            }
            state.shown_waiting = Some(rows.clone());
        }
        self.listener.waiting_changed(rows);
    }

    /// 各台都重算一次（状态里有时长，到时候会变）。
    pub(crate) fn publish_all(&self) {
        for id in self.run_ids() {
            self.publish(&id);
        }
    }

    /// 量到了 `id` 的系统：换了的交给界面。
    pub(crate) fn learn_os(&self, id: &str, os: &str) {
        let changed = (self.state.lock().unwrap())
            .systems
            .learn(id, os, &self.dir);
        if changed {
            self.publish_hosts();
        }
    }

    /// 主机列表变了就交给界面。
    pub(crate) fn publish_hosts(&self) {
        let _out = self.out.lock().unwrap();
        let views = self.host_views();
        {
            let mut state = self.state.lock().unwrap();
            if state.shown.as_ref() == Some(&views) {
                return;
            }
            state.shown = Some(views.clone());
        }
        self.listener.hosts_changed(views.0, views.1);
    }

    /// 这台的会话列表、归档、定时任务变了就交给界面（待查看的个数也可能变了）。
    pub(crate) fn publish(&self, id: &str) {
        let me = self.name_of(id);
        let out = self.out.lock().unwrap();
        let (groups, archives, tasks, ssh, places, synced, followers) = {
            let mut state = self.state.lock().unwrap();
            let Some(run) = state.runs.get_mut(id) else {
                return;
            };
            let online = matches!(run.status, HostStatus::Connected { .. });
            let groups =
                Some(run.board.groups(online)).filter(|groups| run.shown.as_ref() != Some(groups));
            let archives = Some(run.board.archive_groups())
                .filter(|groups| run.shown_archives.as_ref() != Some(groups));
            let tasks = Some(run.board.tasks(online))
                .filter(|tasks| run.shown_tasks.as_ref() != Some(tasks));
            if online {
                run.webs.prune(run.board.store());
            }
            let ssh = Some(crate::sshpage::page(&run.board, online, &me, &run.webs))
                .filter(|page| run.shown_ssh.as_ref() != Some(page));
            let offers = fr_core::offers::kept(run.board.machine());
            let mut followers = None;
            if run.offers != offers {
                run.offers = offers;
                run.offers_turn += 1;
                followers = Some((run.open_chats(), run.open_terms()));
            }
            let places = Some(PluginPlaces::of(run.board.machine(), run.offers_turn))
                .filter(|places| run.shown_places != *places);
            if let Some(places) = &places {
                run.shown_places = places.clone();
            }
            let store = run.board.store();
            let turns = (store.version, store.sync);
            let synced = std::mem::replace(&mut run.shown_sync, turns) != turns;
            if let Some(groups) = &groups {
                run.shown = Some(groups.clone());
            }
            if let Some(archives) = &archives {
                run.shown_archives = Some(archives.clone());
            }
            if let Some(tasks) = &tasks {
                run.shown_tasks = Some(tasks.clone());
            }
            if let Some(ssh) = &ssh {
                run.shown_ssh = Some(ssh.clone());
            }
            (groups, archives, tasks, ssh, places, synced, followers)
        };
        let plugins = id == HUB && followers.is_some();
        if let Some((chats, terms)) = followers {
            chats.iter().for_each(|chat| chat.offers_changed());
            terms.iter().for_each(|term| term.ask_web());
        }
        if let Some(places) = places {
            self.listener.places_changed(id.to_string(), places);
        }
        if synced {
            self.listener.sync_changed(id.to_string());
        }
        if let Some(archives) = archives {
            self.listener.archives_changed(id.to_string(), archives);
        }
        if let Some(tasks) = tasks {
            self.listener.tasks_changed(id.to_string(), tasks);
        }
        if let Some(ssh) = ssh {
            self.listener.ssh_changed(id.to_string(), ssh);
        }
        let changed = groups.is_some();
        if let Some(groups) = groups {
            self.listener.sessions_changed(id.to_string(), groups);
        }
        drop(out);
        self.publish_waiting();
        if plugins {
            self.retry_failed();
        }
        if changed || plugins {
            self.publish_hosts();
        }
    }

    /// 这台连上了（换了连接）：打开着的终端接到新连接上。
    fn set_conn(&self, id: &str, conn: Arc<Connection>) {
        let mut state = self.state.lock().unwrap();
        let Some(run) = state.runs.get_mut(id) else {
            return;
        };
        run.conn = Some(conn.clone());
        for term in run.open_terms() {
            term.attach(conn.clone(), true);
        }
        for chat in run.open_chats() {
            chat.attach(conn.clone());
        }
        for view in run.open_views() {
            view.attach(conn.clone());
        }
        run.stills.retain(|chat| chat.strong_count() > 0);
        for chat in run.stills.iter().filter_map(Weak::upgrade) {
            chat.relink(conn.clone());
        }
    }

    /// 记下界面刚打开的、只看的对话：重新连上以后经新的连接问。
    pub(crate) fn keep_still(&self, id: &str, chat: &Arc<chat::Shared>) {
        let mut state = self.state.lock().unwrap();
        if let Some(run) = state.runs.get_mut(id) {
            run.stills.retain(|chat| chat.strong_count() > 0);
            run.stills.push(Arc::downgrade(chat));
        }
    }

    /// 记下界面刚打开的插件页面、面板；连着的现在就打开。
    pub(crate) fn keep_view(&self, id: &str, view: &Arc<view::Shared>) {
        let mut state = self.state.lock().unwrap();
        let Some(run) = state.runs.get_mut(id) else {
            return;
        };
        run.open_views();
        run.views.push(Arc::downgrade(view));
        // 在锁里打开：和换连接（`set_conn`）排着先后，不会接到换下来的旧连接上
        if let Some(conn) = run.conn.clone() {
            view.attach(conn);
        }
    }

    /// 这台的连接 `conn` 断开了：打开着的终端等重连（已经换上新连接的不动）。
    fn clear_conn(&self, id: &str, conn: &Arc<Connection>) {
        let (terms, chats, views) = {
            let mut state = self.state.lock().unwrap();
            let Some(run) = state.runs.get_mut(id) else {
                return;
            };
            if !run.conn.as_ref().is_some_and(|now| Arc::ptr_eq(now, conn)) {
                return;
            }
            run.conn = None;
            (run.open_terms(), run.open_chats(), run.open_views())
        };
        for term in terms {
            term.detach();
        }
        for chat in chats {
            chat.detach();
        }
        for view in views {
            view.detach();
        }
        self.rest_webs(id);
        self.publish(id);
    }

    /// 会话列表变了：打开着的终端跟着改大小、休眠。
    fn follow_terms(&self, id: &str) {
        let terms: Vec<_> = {
            let mut state = self.state.lock().unwrap();
            let Some(run) = state.runs.get_mut(id) else {
                return;
            };
            let terms = run.open_terms();
            terms
                .into_iter()
                .filter_map(|term| {
                    let info = run.board.info(&term.id)?.clone();
                    Some((term, info))
                })
                .collect()
        };
        for (term, info) in terms {
            term.follow(&info);
        }
    }

    /// 手机上看过、主机还不知道的会话告诉它：电脑、网页就不再提示没看。
    fn tell_seen(&self, id: &str) {
        let Some(conn) = self.conn_of(id) else {
            return;
        };
        let ids = (self.state.lock().unwrap().runs.get_mut(id))
            .map(|run| run.board.tell_seen())
            .unwrap_or_default();
        if ids.is_empty() {
            return;
        }
        let call = conn.session_seen(&ids);
        runtime().spawn(async move {
            if let Err(err) = call.await {
                log::info!("Could not mark as read on host: {err:#}");
            }
        });
    }
}

/// 连着的一台：连接和各个订阅（丢弃时取消，打开着的终端等重连）。
struct Live {
    inner: Arc<Inner>,
    id: String,
    conn: Arc<Connection>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl Drop for Live {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
        self.inner.clear_conn(&self.id, &self.conn);
        self.conn.close(fr_core::i18n::tr("主机连接已断开").into());
    }
}

/// 订阅这台的会话、仓库、归档、定时任务；有一个断了（连接断了）就叫醒线程。电脑（`hub_machine` 是它的
/// 标识）的名单变了交给 [`Inner::sync_servers`]。会话列表在前台订阅整份，在后台只订阅状态变了的。
fn subscribe(
    inner: &Arc<Inner>,
    id: &str,
    conn: Arc<Connection>,
    hub_machine: Option<String>,
) -> Live {
    let hello = &conn.hello;
    inner.with_board(id, |board| {
        board.set_windows(hello.os == "windows");
        board.set_machine(hello.machine.clone());
        board.set_home(hello.home.clone());
    });
    let mut tasks = Vec::new();
    // 是什么系统：先照 kuaid 说的哪种，再问一次具体的
    let (met, ask) = {
        let mut state = inner.state.lock().unwrap();
        let met = state.systems.meet(id, &hello.os, &inner.dir);
        let ask = conn.can(CAP_SYSTEM) && state.systems.first(&hello.machine);
        (met, ask)
    };
    if met {
        inner.publish_hosts();
    }
    if ask {
        let (inner, id, conn) = (inner.clone(), id.to_string(), conn.clone());
        tasks.push(runtime().spawn(async move {
            if let Some(Ok(info)) = conn.system_brief().next().await {
                inner.learn_os(&id, &info.os);
            }
        }));
    }
    let down = {
        let (inner, id) = (inner.clone(), id.to_string());
        move || {
            let mut state = inner.state.lock().unwrap();
            if let Some(run) = state.runs.get_mut(&id) {
                run.wake += 1;
            }
            drop(state);
            inner.changed.notify_all();
        }
    };
    macro_rules! watch {
        ($stream:expr, $apply:expr) => {
            watch!($stream, $apply, |_: &Arc<Inner>, _: &str| {})
        };
        ($stream:expr, $apply:expr, $after:expr) => {{
            let (inner, id, down) = (inner.clone(), id.to_string(), down.clone());
            let mut stream = $stream;
            let after = $after;
            tasks.push(runtime().spawn(async move {
                while let Some(Ok(item)) = stream.next().await {
                    inner.with_board(&id, |board| $apply(board, item));
                    after(&inner, &id);
                }
                down();
            }));
        }};
    }
    // 会话列表：前后台换了就换一种订阅
    {
        let (inner, id, down, conn) = (inner.clone(), id.to_string(), down.clone(), conn.clone());
        let mut foreground = inner.foreground_tx.subscribe();
        tasks.push(runtime().spawn(async move {
            loop {
                let front = *foreground.borrow_and_update();
                let mut stream = match front {
                    true => conn.term_watch(),
                    false => conn.glance_watch(),
                };
                let switched = loop {
                    tokio::select! {
                        item = stream.next() => match item {
                            Some(Ok(list)) => {
                                inner.with_board(&id, |board| board.set_sessions(list));
                                inner.follow_terms(&id);
                            }
                            _ => break false,
                        },
                        changed = foreground.changed() => match changed {
                            Ok(()) if *foreground.borrow_and_update() != front => break true,
                            Ok(()) => {}
                            Err(_) => break false,
                        },
                    }
                };
                if !switched {
                    break;
                }
            }
            down();
        }));
    }
    match hub_machine {
        Some(machine) => watch!(
            conn.state_watch(),
            |board: &mut Board, store| board.set_store(store),
            move |inner: &Arc<Inner>, _: &str| {
                inner.rename_hub();
                inner.sync_servers(&machine)
            }
        ),
        None => watch!(conn.state_watch(), |board: &mut Board, store| board
            .set_store(store)),
    }
    watch!(conn.archive_watch(), |board: &mut Board, list| board
        .set_archives(list));
    watch!(conn.task_watch(), |board: &mut Board, file| board
        .set_tasks(&file));
    inner.set_conn(id, conn.clone());
    Live {
        inner: inner.clone(),
        id: id.to_string(),
        conn,
        tasks,
    }
}

fn connected(line: Line) -> HostStatus {
    HostStatus::Connected {
        jump: line == Line::Jump,
    }
}

/// 第 `failures` 次没连上以后隔多久再试；在后台不试（等回到前台），开着通知的隔得久些照样试。
fn retry_after(inner: &Inner, failures: usize) -> Option<Duration> {
    let pick = |list: &[u64]| Duration::from_secs(list[failures.min(list.len() - 1)]);
    match inner.foreground() {
        (true, _) => Some(pick(&RETRY)),
        (false, true) => Some(pick(&RETRY_KEEP)),
        (false, false) => None,
    }
}

/// 会话名字里的目录（仓库根，或临时会话自己的目录）：回复里的相对路径从这里算。
pub(crate) fn root_of(key: &str) -> String {
    fr_core::session_name::split_key(key).0.to_string()
}

/// 登录电脑、接上它的常驻进程：添加了电脑才连。`start` 见 [`Session::connect`]。
fn dial_hub(inner: &Arc<Inner>, start: bool) -> Option<anyhow::Result<(Arc<Session>, Connection)>> {
    let (route, keys) = {
        let state = inner.state.lock().unwrap();
        (state.config.route()?, state.keys.clone())
    };
    let result = (|| {
        let route = route?;
        if keys.is_empty() {
            anyhow::bail!("{}", fr_core::i18n::tr("此手机尚无密钥"));
        }
        let session = Session::open(&route, &keys, Via::Auto)?;
        let (conn, timings) = session.connect(start)?;
        log::info!(
            "Connected to computer via {:?} in {} ms (login {} ms, handshake {} ms)",
            timings.line,
            timings.total.as_millis(),
            timings.target_login.as_millis(),
            timings.handshake.as_millis()
        );
        Ok((session, conn))
    })();
    Some(result)
}

/// 连电脑没成：主机密钥变了、此手机的公钥被移除、常驻进程被关闭了的不再自己重试。
fn hub_failed(err: &anyhow::Error) -> (HostStatus, bool) {
    if ApiError::closed_in(err) {
        return (HostStatus::Closed, false);
    }
    let reason = format!("{err:#}");
    if err.downcast_ref::<KeyChanged>().is_some() {
        return (HostStatus::KeyChanged { reason }, false);
    }
    if err
        .downcast_ref::<Rejected>()
        .is_some_and(|rejected| !rejected.jump)
    {
        return (HostStatus::Revoked { reason }, false);
    }
    (HostStatus::Failed { reason }, true)
}

/// 电脑的线程：登录、接上它的常驻进程、订阅（名单交给 [`Inner::sync_servers`]），把会话交给各台；断了
/// 重连，换了网络先登录新会话、连上了再换下旧的。直到重新开始（由新线程接手）。
fn run_hub(inner: Arc<Inner>, mut wake: u64, generation: u64) {
    let mut failures = 0usize;
    let mut session: Option<Arc<Session>> = None;
    let mut live: Option<Live> = None;
    // 上一次没连上是因为常驻进程被关闭了：人再点就是要启动它
    let mut closed = false;
    loop {
        if !inner.owns(HUB, generation) {
            return;
        }
        if live.is_none() {
            inner.set_status(HUB, HostStatus::Connecting);
            // 从头连：之前点的「重新连接」用不着了
            inner.take_reroute(HUB);
            let start = inner.take_ask(HUB) && closed;
            // 会话还在（只是常驻进程那条断了）的接着用
            let reused = session.clone().filter(|session| session.is_alive());
            let dialed = match reused {
                Some(session) => Some(session.connect(start).map(|(conn, _)| (session, conn))),
                None => dial_hub(&inner, start),
            };
            closed = (dialed.as_ref())
                .is_some_and(|dialed| dialed.as_ref().is_err_and(ApiError::closed_in));
            // 连的时候重新开始了（重新添加、移除）：交给新线程
            if !inner.owns(HUB, generation) {
                return;
            }
            match dialed {
                None => return,
                Some(Ok((new, conn))) => {
                    failures = 0;
                    inner.set_status(HUB, connected(new.line()));
                    let machine = conn.hello.machine.clone();
                    live = Some(subscribe(&inner, HUB, Arc::new(conn), Some(machine)));
                    session = Some(new.clone());
                    inner.set_session(Some(new), generation);
                }
                Some(Err(err)) => {
                    session = None;
                    inner.set_session(None, generation);
                    let (status, retry) = hub_failed(&err);
                    log::warn!("Computer connection error: {err:#}");
                    inner.set_status(HUB, status);
                    // 密钥变了、公钥被移除的等人处理；别的过一会儿重试，在后台时等回到前台
                    let limit = retry_after(&inner, failures).filter(|_| retry);
                    failures += 1;
                    match inner.wait(HUB, generation, wake, limit) {
                        Some(next) => {
                            if next != wake {
                                failures = 0;
                            }
                            wake = next;
                        }
                        None => return,
                    }
                    continue;
                }
            }
        }
        // 连着：等信号（断了、换了网络、要重连）
        let Some(next) = inner.wait(HUB, generation, wake, None) else {
            return;
        };
        wake = next;
        if !live.as_ref().is_some_and(|live| live.conn.is_alive()) {
            live = None;
            inner.set_session(None, generation);
            continue;
        }
        if !inner.take_reroute(HUB) {
            continue;
        }
        // 还连着（换了网络、点了重新连接）：先登录一个新会话，连上了再换下旧的
        let dialed = dial_hub(&inner, false);
        if !inner.owns(HUB, generation) {
            return;
        }
        match dialed {
            None => return,
            Some(Ok((new, conn))) => {
                // 先停掉旧的订阅，免得旧连接上晚到的列表盖掉新的
                drop(live.take());
                inner.set_status(HUB, connected(new.line()));
                let machine = conn.hello.machine.clone();
                live = Some(subscribe(&inner, HUB, Arc::new(conn), Some(machine)));
                session = Some(new.clone());
                inner.set_session(Some(new), generation);
            }
            Some(Err(err)) => {
                log::warn!("Route change failed, keeping the previous connection: {err:#}");
                if !live.as_ref().is_some_and(|live| live.conn.is_alive()) {
                    live = None;
                    inner.set_session(None, generation);
                }
            }
        }
    }
}

/// 经电脑连接一台：在电脑的会话上开一条通道，请电脑的常驻进程转接过去。名单里没了、停用了是 None。
/// 不是人点的（`ask`）不问人、不把没开着的开起来：要密码、要确认主机密钥的算连不上，电脑上存了的照用。
fn dial_host(
    inner: &Arc<Inner>,
    id: &str,
    session: &Arc<Session>,
    ask: bool,
) -> Option<anyhow::Result<Connection>> {
    let (name, jumps) = {
        let state = inner.state.lock().unwrap();
        let server = state.servers.iter().find(|server| server.id == id)?;
        if server.disabled {
            return None;
        }
        let hub = state.runs.get(HUB)?.board.store();
        // 问话时写明是哪一台：途中的跳板机也要问
        let jumps = hub.route(id).map_or_else(
            |_| Vec::new(),
            |(_, route)| {
                let one = |jump: &&Server| (jump.id.clone(), jump.name.clone());
                route.iter().map(one).collect()
            },
        );
        (server.name.clone(), jumps)
    };
    let result = (|| {
        let (conn, _) = session.connect(false)?;
        let options = HostOptions {
            quiet: !ask,
            start: ask,
            name: Some(name),
            jumps,
            ..Default::default()
        };
        runtime().block_on(conn.onward(id, options))
    })();
    Some(result)
}

/// 经电脑连接的一台主机的线程：等电脑的会话，经它连上、订阅；断了重连，电脑换了会话跟着换（先连新的
/// 再换下旧的）。直到这台从名单里删掉、停用或重新开始。
fn run_host(inner: Arc<Inner>, id: String, mut wake: u64, generation: u64) {
    let mut failures = 0usize;
    // 连着的和连它时电脑的会话是第几个
    let mut live: Option<(Live, u64)> = None;
    loop {
        if !inner.owns(&id, generation) {
            return;
        }
        let (session, session_gen) = inner.session();
        let reroute = inner.take_reroute(&id);
        let current = live
            .as_ref()
            .is_some_and(|(live, used)| *used == session_gen && live.conn.is_alive() && !reroute);
        if !current {
            let Some(session) = session else {
                drop(live.take());
                inner.set_status(&id, HostStatus::Unavailable);
                match inner.wait(&id, generation, wake, None) {
                    Some(next) => wake = next,
                    None => return,
                }
                continue;
            };
            if live.is_none() {
                inner.set_status(&id, HostStatus::Connecting);
            }
            let ask = inner.take_ask(&id);
            let dialed = dial_host(&inner, &id, &session, ask);
            // 连的时候这台删了、停用了、重新开始了
            if !inner.owns(&id, generation) {
                return;
            }
            match dialed {
                None => return,
                Some(Ok(conn)) => {
                    failures = 0;
                    // 换下旧的（旧会话上的、断了的）
                    drop(live.take());
                    inner.set_status(&id, connected(session.line()));
                    live = Some((subscribe(&inner, &id, Arc::new(conn), None), session_gen));
                }
                Some(Err(err)) => {
                    let reason = format!("{err:#}");
                    log::warn!("{id}: {reason}");
                    // 登录被拒绝、主机密钥变了：要在电脑上处理，自己再试也一样；被关闭了的等人点「启动」
                    let closed = ApiError::closed_in(&err);
                    let needs_user = closed
                        || fr_channel::login_failure(&err)
                            .is_some_and(|failure| failure.needs_user());
                    if !live.as_ref().is_some_and(|(live, _)| live.conn.is_alive()) {
                        live = None;
                        let status = match closed {
                            true => HostStatus::Closed,
                            false => HostStatus::Failed { reason },
                        };
                        inner.set_status(&id, status);
                    }
                    // 自动列出的可能已经关了：试几次就停，等人点
                    let tired = failures >= RETRY.len() && inner.state.lock().unwrap().listed(&id);
                    let limit = retry_after(&inner, failures).filter(|_| !needs_user && !tired);
                    failures += 1;
                    match inner.wait(&id, generation, wake, limit) {
                        Some(next) => {
                            if next != wake {
                                failures = 0;
                            }
                            wake = next;
                        }
                        None => return,
                    }
                    continue;
                }
            }
        }
        // 连着：等信号（断了、电脑换了会话、要重连）
        let Some(next) = inner.wait(&id, generation, wake, None) else {
            return;
        };
        wake = next;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use fr_core::store::{Found, Store};

    #[derive(Default)]
    pub(crate) struct Seen(
        Mutex<Vec<(Vec<HostView>, Vec<HostSource>)>>,
        Option<fn(Option<FormView>)>,
    );

    impl Seen {
        /// 要人填的交给 `asked`。
        pub(crate) fn asking(asked: fn(Option<FormView>)) -> Seen {
            Seen(Mutex::default(), Some(asked))
        }
    }

    impl Listener for Seen {
        fn hosts_changed(&self, hosts: Vec<HostView>, sources: Vec<HostSource>) {
            self.0.lock().unwrap().push((hosts, sources));
        }
        fn sessions_changed(&self, _: String, _: Vec<SessionGroup>) {}
        fn archives_changed(&self, _: String, _: Vec<ArchiveGroup>) {}
        fn tasks_changed(&self, _: String, _: Vec<TaskView>) {}
        fn ssh_changed(&self, _: String, _: SshPage) {}
        fn prompt(&self, _: PromptView) {}
        fn prompt_closed(&self, _: u64) {}
        fn waiting_changed(&self, _: Vec<WaitingRow>) {}
        fn places_changed(&self, _: String, _: PluginPlaces) {}
        fn sync_changed(&self, _: String) {}
        fn jobs_changed(&self, _: Vec<JobView>) {}
        fn form_asked(&self, form: Option<FormView>) {
            if let Some(asked) = self.1 {
                asked(form);
            }
        }
    }

    fn server(id: &str) -> Server {
        Server {
            id: id.into(),
            name: id.into(),
            ..Server::default()
        }
    }

    fn found(servers: &[&str], error: &str) -> Vec<Found> {
        vec![Found {
            id: "docker/list".into(),
            name: "容器".into(),
            servers: servers.iter().map(|id| server(id)).collect(),
            error: error.into(),
            ..Found::default()
        }]
    }

    #[test]
    fn 电脑改了名字手机跟着换_旧版不说的照原来的() {
        let seen = Arc::new(Seen::default());
        let dir = std::env::temp_dir().join(format!("kuai-hub-name-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let core = Core::new(dir.display().to_string(), "zh".into(), seen.clone());
        let inner = &core.inner;
        {
            let mut state = inner.state.lock().unwrap();
            state.config.hub = Some(hosts::HubConfig {
                name: "PC-1".into(),
                hop: hosts::HopConfig {
                    address: "10.0.0.2".into(),
                    port: 22,
                    user: "dev".into(),
                    host_key: String::new(),
                },
            });
            let hub = HostRun::new(Board::new(false), 1, HostStatus::Connecting);
            state.runs.insert(HUB.into(), hub);
        }
        let named = |called: &str| {
            let store = Store {
                called: called.into(),
                ..Store::default()
            };
            inner.with_board(HUB, |board| board.set_store(store));
            inner.rename_hub();
            core.hosts()[0].name.clone()
        };
        assert_eq!(named(""), "PC-1");
        assert_eq!(named("书房"), "书房");
        let saved = hosts::Config::load(&dir).unwrap();
        assert_eq!(saved.hub.unwrap().name, "书房");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn 自动列出的主机点了才连_来源说的变了界面也知道() {
        let seen = Arc::new(Seen::default());
        let core = Core::new(String::new(), "zh".into(), seen.clone());
        let inner = &core.inner;
        {
            let mut state = inner.state.lock().unwrap();
            state.config.hub = Some(hosts::HubConfig {
                name: "dev".into(),
                hop: hosts::HopConfig {
                    address: "10.0.0.2".into(),
                    port: 22,
                    user: "dev".into(),
                    host_key: String::new(),
                },
            });
            let hub = HostRun::new(Board::new(false), 1, HostStatus::Connecting);
            state.runs.insert(HUB.into(), hub);
        }
        let store = |servers: &[&str], listed: &[&str], error: &str| {
            let store = Store {
                servers: servers.iter().map(|id| server(id)).collect(),
                found: found(listed, error),
                ..Store::default()
            };
            inner.with_board(HUB, |board| board.set_store(store));
            inner.sync_servers("");
        };
        let ids = || -> Vec<String> { core.hosts().into_iter().map(|one| one.id).collect() };
        let status = |id: &str| {
            let state = inner.state.lock().unwrap();
            state.runs.get(id).map(|run| run.status.clone())
        };

        store(&["nas"], &["docker.list.web"], "");
        assert_eq!(ids(), [HUB, "nas", "docker.list.web"]);
        assert_eq!(status("nas"), Some(HostStatus::Unavailable));
        assert_eq!(status("docker.list.web"), Some(HostStatus::Idle));
        // 电脑没连上：写不可用，点了也不留在「未连接」
        assert_eq!(core.hosts()[2].status, HostStatus::Unavailable);

        // 自己加的不归它管；自动列出的点了才有线程
        core.open_host("nas".into(), true);
        core.open_host("docker.list.web".into(), true);
        assert_eq!(status("docker.list.web"), Some(HostStatus::Unavailable));
        let asked = |id: &str| inner.state.lock().unwrap().runs[id].ask;
        assert!(!asked("nas"));
        assert!(asked("docker.list.web"));

        // 各台没变，只是这次没列成
        store(&["nas"], &["docker.list.web"], "未运行");
        let last = seen.0.lock().unwrap().last().cloned().unwrap();
        assert_eq!(last.1[0].note, "更新失败：未运行");
        // 来源里没了的跟着没
        store(&["nas"], &[], "");
        assert_eq!(ids(), [HUB, "nas"]);
        assert_eq!(status("docker.list.web"), None);
    }
}
