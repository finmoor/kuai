//! 归档的会话（什么时候归档见 `fr_core::protocol` 开头「归档」一节）。
//!
//! - 存在 `~/.kuai/archive/`：一条一个 `<编号>.json`（[`Stored`]）和 `<编号>.bin`（还原画面用的输出）。
//! - 在跑的会话每 [`TICK`] 看一次里面的 AI 程序和它的会话号（Claude Code 按登记文件，Codex 按会话
//!   记录，见 [`codex_session`]；OpenCode、Antigravity CLI 见 `resume.rs`），每 [`SAVE_EVERY`] 次把画面
//!   变了的存进 `live/<会话编号>.*`：常驻进程意外退出时来不及归档，下次启动按它补（[`Archive::recover`]）。
//! - 定时任务的终端不归档（任务页自己存画面），也一样认 AI 程序和它的会话号：一次运行结束时记进运行
//!   记录（[`Archive::resume_of`]）。
//! - 有变化推给订阅 `archives` 的客户端（见 `events`）。

use crate::sync::LockExt as _;
use fr_core::i18n::tr;
use fr_core::program::{Finder, Program};
use fr_core::protocol::ApiError;
use fr_core::session_name::titled;
use fr_core::tf;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result};
use fr_core::events::Topic;
use fr_core::moment::Moment;
use fr_core::preset::Preset;
use fr_core::protocol::{ARCHIVE_KEEP, ArchiveReason, Archived};
use serde::{Deserialize, Serialize};

use crate::conn::Shared;
use crate::events::{Events, Item, Now};
use crate::homes::Used;
use crate::out::Outbox;
use crate::term::{Procs, Session, holds};

/// 多久看一次在跑的会话（`FR_KUAID_ARCHIVE_TICK` 毫秒可以改，测试用）
const TICK: Duration = Duration::from_secs(10);
/// 每看这么多次存一次画面（变了的）
const SAVE_EVERY: u64 = 3;
/// 「继续」的归档：程序这么久还没起来、起来又退出了，算没接上，归档留着
const CONTINUE_WAIT: Duration = Duration::from_secs(60);
/// 「继续」的归档：归档的那个程序一直跑了这么久（会话号还没认出来），算接上了
const CONTINUE_STEADY: Duration = Duration::from_secs(10);
/// 找 Codex 的会话记录时，比第一次看到它早这么久写的也算（看的间隔）
const CODEX_SLACK: Duration = Duration::from_secs(60);
/// Codex 会话记录的第一行最多读这么多
const CODEX_HEAD: usize = 64 * 1024;
/// Codex 会话记录找最后一条的时间时，末尾读这么多
const CODEX_TAIL: usize = 64 * 1024;
/// 不在跑了的会话认过的 Codex 会话号最多记这么多
const RETIRED_KEEP: usize = 256;
/// 不在跑了以后这么久之内写的还算它的（Codex 退出时最后写一次）
const RETIRED_SLACK: Duration = Duration::from_secs(15);

/// 常驻进程意外退出时在跑、里面跑着 AI 程序的会话（[`Archive::recover`] 交给 `crate::doze`）。
pub struct Recovered {
    pub term: String,
    pub key: String,
    pub cwd: String,
    pub created: u64,
    pub cols: u16,
    pub rows: u16,
    pub program: String,
    pub resume: String,
    /// AI 程序实际的工作目录（见 `Live::dir`）
    pub dir: Option<String>,
    /// AI 程序用着哪几个目录（见 `Live::used`）
    pub used: Option<Used>,
    /// 最后存下的画面
    pub dump: Vec<u8>,
    /// 最近一次干活（见 `Live::work`）
    pub work: Option<Moment>,
    /// 当时的权限模式（统一的编号），恢复的命令带上；不知道的是 None
    pub mode: Option<String>,
    /// 对话的标题（见 `Live::talk`）
    pub title: String,
}

/// 终端里现在连着的对话。
pub struct Linked {
    /// 程序的进程名
    pub program: &'static str,
    pub conversation: String,
    /// 状态行上的权限模式（统一的编号）；看不到的是 None
    pub mode: Option<String>,
    /// 对话的标题；还没有的是空的
    pub title: String,
}

/// 补归档时照会话编号、开出来的时刻查到的（见 [`Archive::recover`]）。
#[derive(Default)]
pub struct Named {
    pub name: String,
    pub made: Option<fr_core::worktree::Made>,
    pub start: Option<fr_core::protocol::SessionStart>,
}

/// 一份空的、在备用屏上的画面（没有画面可存、对话在程序自己手里的会话）。
pub const EMPTY_FULL_SCREEN: &[u8] = b"\x1b[?1049h";

/// 存下的画面 `dump` 在备用屏上（全屏程序）：画面里写的只有格子里的字，换到备用屏的这一句只在拍的时候
/// 在备用屏上才有（见 `Screen::picture`）。
pub fn full_screen(dump: &[u8]) -> bool {
    const ALT: &[u8] = b"\x1b[?1049h";
    dump.windows(ALT.len()).any(|bytes| bytes == ALT)
}

/// 在跑的会话最后存下的画面。
#[cfg(windows)]
pub struct Saved {
    pub size: crate::term::Size,
    /// 画到第几个字节的输出（见 `term::Frozen::fed`）
    pub fed: u64,
    dump: Vec<u8>,
}

#[cfg(windows)]
impl Saved {
    /// 还原画面用的输出，终端现在是 `size` 这么大。
    pub fn at(&self, size: crate::term::Size) -> Vec<u8> {
        if self.size == size {
            return self.dump.clone();
        }
        let mut screen = crate::term::screen::Screen::new(self.size);
        screen.advance(&self.dump);
        screen.resize(size);
        screen.dump()
    }
}

/// 上一个常驻进程给会话 `term`（`created` 开出来的）最后存下的画面。没存过、不知道画到哪了的是 None。
#[cfg(windows)]
pub fn last_picture(term: &str, created: u64) -> Option<Saved> {
    let dir = Archive::live_dir(&crate::dirs::kuai_root().join("archive"));
    let text = std::fs::read_to_string(dir.join(format!("{term}.json"))).ok()?;
    let live = serde_json::from_str::<Live>(&text)
        .ok()
        .filter(|live| live.created == created)?;
    let dump = std::fs::read(dir.join(format!("{term}.bin"))).ok()?;
    // 存的是给人看的，末尾关掉了程序要的鼠标、焦点：接着跑的不关
    let dump = dump.strip_suffix(crate::term::READ_ONLY_MODES)?.to_vec();
    Some(Saved {
        size: crate::term::Size::new(live.cols, live.rows),
        fed: live.fed?,
        dump,
    })
}

/// 盘上的一条。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Stored {
    #[serde(flatten)]
    info: Archived,
    /// 在哪个终端里「继续」着（见 [`Archive::continue_from`]）：换了程序以后接着等
    #[serde(default, skip_serializing_if = "Option::is_none")]
    next: Option<Next>,
}

/// 见 [`Stored::next`]。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Next {
    term: String,
    created: u64,
}

/// 在跑的会话记下的（`live/<会话编号>.json`）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Live {
    /// 会话开出来的时刻：编号在 kuaid 重启后重用，对得上才算同一个
    created: u64,
    #[serde(default)]
    key: String,
    #[serde(default)]
    cwd: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    last: String,
    #[serde(default)]
    cols: u16,
    #[serde(default)]
    rows: u16,
    #[serde(default)]
    program: String,
    #[serde(default)]
    resume: Option<String>,
    /// AI 程序实际的工作目录（在终端里 `cd` 过再开的和终端的目录不一样）：Claude Code 按它登记的，
    /// Linux 上按进程的；查不到是 None（当终端的目录）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dir: Option<String>,
    /// AI 程序用着哪几个目录（哪个账号）；读不到是 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    used: Option<Used>,
    /// 最近一次看到的权限模式（见 [`Archived::mode`]）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    mode: String,
    /// 连着的对话的标题：窗口标题里没有会话名的照它起名（见 [`titled`]）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    talk: String,
    /// AI 程序是哪个进程：换了才重读上面那项
    #[serde(skip)]
    pid: Option<u32>,
    #[serde(default)]
    entered: bool,
    /// 存这份画面时最近一次干活的时候（见 `term::Session::last_work`；没干过存成 0）。更早的程序存的没有，按
    /// 画面存下的时候算：闲着时屏幕也会变（底栏闪一下），看过的会又成了没看过
    #[serde(default, skip_serializing_if = "Option::is_none")]
    work: Option<Moment>,
    /// 上一轮看的时候这个 AI 程序还在跑：终端连同它一起没了（电脑重启、常驻进程意外退出）的按休眠
    /// 留着，不归档（见 `crate::doze`）
    #[serde(default)]
    running: bool,
    /// 画面画到第几个字节的输出（见 `term::Frozen::fed`）；更早的程序存的没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fed: Option<u64>,
    /// Claude Code 登记的状态（`idle`、`busy`、`waiting`）：休眠只挑闲着的
    #[serde(skip)]
    status: Option<String>,
    /// 第一次看到这个 AI 程序在跑的时候（Codex、OpenCode、Antigravity CLI 找会话号用）
    #[serde(skip)]
    since: Option<SystemTime>,
    /// 认 Antigravity CLI 的会话号认到哪了
    #[serde(skip)]
    agy: crate::resume::AgySeen,
    /// 什么时候去问 OpenCode
    #[serde(skip)]
    opencode: crate::resume::OpenCodeAsk,
    /// 上次存画面时屏幕最后一次变的时候
    #[serde(skip)]
    saved: Option<Option<Moment>>,
    /// 上次写盘时的那几样：变了的画面没变也要写（意外退出后按盘上的补）
    #[serde(skip)]
    written: Option<Identity>,
}

/// 见 [`Live::identity`]。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Identity {
    program: String,
    resume: Option<String>,
    used: Option<Used>,
    mode: String,
    running: bool,
}

impl Live {
    /// 里面跑的是 `program` 了：换了程序的，上一个的会话号、目录接不上这一个。
    fn switch(&mut self, program: &str) {
        if self.program == program {
            return;
        }
        self.program = program.to_string();
        self.resume = None;
        self.dir = None;
        self.used = None;
        self.mode = String::new();
        self.talk = String::new();
        self.pid = None;
        self.since = None;
        self.agy = Default::default();
        self.opencode = Default::default();
    }

    /// AI 程序 `agent` 是终端（shell 进程号 `shell`）里的哪个进程、用着哪几个目录：进程换了才重读。在运行
    /// 环境里的看不见，是 None。
    fn follow(&mut self, procs: &Procs, shell: u32, agent: Program) {
        let same = self.pid.is_some_and(|pid| {
            crate::term::descends(procs, pid, shell) && crate::term::is_program(procs, pid, agent)
        });
        if same && self.used.is_some() {
            return;
        }
        self.pid = crate::term::find_program(procs, shell, agent);
        self.used =
            (self.pid).and_then(|pid| Used::of(agent, pid, &crate::term::process_args(pid)));
    }

    /// 意外退出后补存、按休眠放回要的那几样（见 [`Archive::recover`]）。
    fn identity(&self) -> Identity {
        Identity {
            program: self.program.clone(),
            resume: self.resume.clone(),
            used: self.used.clone(),
            mode: self.mode.clone(),
            running: self.running,
        }
    }

    /// 这一轮该写盘：画面变了（`changed` 是屏幕最后一次变的时候），或者程序、会话号、在不在跑变了。
    fn needs_write(&self, changed: Option<Moment>) -> bool {
        self.saved != Some(changed) || self.written.as_ref() != Some(&self.identity())
    }
}

#[derive(Default)]
struct State {
    /// 按结束的先后
    list: Vec<Stored>,
    /// 在跑的会话（按会话编号）
    live: HashMap<String, Live>,
    /// 不在跑了的会话认过的 Codex 会话号和那时候：之后没人接着写的记录不再分给别的终端（不然同一个
    /// 目录里还开着的 Codex 会把它当成自己最近写的）
    retired: HashMap<String, SystemTime>,
    /// 认 Codex 会话号时读过的记录
    codex: CodexScan,
    /// 「继续」的归档：接上了再删（见 [`Archive::continue_from`]）
    pending: Vec<Pending>,
}

/// 一个「继续」了的归档：接上了（认出的会话号对得上，或者会话号认不出、归档的程序跑稳了）删掉它；
/// 认出的是别的会话、没接上（程序没起来、起来又退出了、终端结束了）留着，可以再「继续」。
struct Pending {
    archive: String,
    term: String,
    created: u64,
    at: Instant,
    /// 归档的那个程序这一阵一直在跑：从什么时候起
    running: Option<Instant>,
}

impl Pending {
    fn new(archive: &str, next: &Next) -> Pending {
        Pending {
            archive: archive.to_string(),
            term: next.term.clone(),
            created: next.created,
            at: Instant::now(),
            running: None,
        }
    }
}

/// 认 Codex 会话号时读过的记录（见 [`codex_session`]）：第一行不会变，按文件记着；最近一次写的时刻
/// 按文件的大小记着，大小没变就不再读末尾。
#[derive(Default)]
struct CodexScan {
    /// 第一行认出的（见 [`codex_head`]）：主会话的会话号和目录，不是主会话的是 None
    heads: HashMap<PathBuf, Option<(String, String)>>,
    /// 读末尾时文件多大、读出的最近一次写的时刻
    tails: HashMap<PathBuf, (u64, Option<SystemTime>)>,
}

impl State {
    /// 不再记这个会话：认过的 Codex 会话号记进 `retired`。
    fn drop_live(&mut self, term: &str) -> Option<Live> {
        let live = self.live.remove(term)?;
        if live.program == Program::CODEX.bin()
            && let Some(id) = &live.resume
        {
            self.retired.insert(id.clone(), SystemTime::now());
            if self.retired.len() > RETIRED_KEEP
                && let Some(oldest) = (self.retired.iter())
                    .min_by_key(|(_, at)| **at)
                    .map(|(id, _)| id.clone())
            {
                self.retired.remove(&oldest);
            }
        }
        Some(live)
    }
}

pub struct Archive {
    /// 空着是不归档（单元测试）
    dir: Option<PathBuf>,
    state: Mutex<State>,
    /// 改动推给哪（见 [`Self::attach`]）
    events: OnceLock<Arc<Events>>,
}

impl Archive {
    /// 存在 `dir` 里，读出已有的。
    pub fn new(dir: PathBuf) -> Archive {
        let mut list: Vec<Stored> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
            .filter_map(|entry| {
                let text = std::fs::read_to_string(entry.path()).ok()?;
                let mut stored: Stored = serde_json::from_str(&text).ok()?;
                // 读得出对话的才用得上；以前存的没记，照画面补
                let info = &mut stored.info;
                if info.resume.is_some() && !info.program.is_empty() {
                    let dump = std::fs::read(entry.path().with_extension("bin"));
                    info.full_screen = dump.is_ok_and(|dump| full_screen(&dump));
                }
                Some(stored)
            })
            .collect();
        list.sort_by_key(|stored| stored.info.ended);
        let pending = (list.iter())
            .filter_map(|stored| Some(Pending::new(&stored.info.id, stored.next.as_ref()?)))
            .collect();
        Archive {
            dir: Some(dir),
            state: Mutex::new(State {
                list,
                pending,
                ..Default::default()
            }),
            events: OnceLock::new(),
        }
    }

    /// 不归档。
    pub fn off() -> Archive {
        Archive {
            dir: None,
            state: Mutex::default(),
            events: OnceLock::new(),
        }
    }

    /// 改动推给 `events`（建 `Shared` 时接上）。
    pub fn attach(&self, events: Arc<Events>) {
        let _ = self.events.set(events);
    }

    /// 默认的目录：`~/.kuai/archive`。
    pub fn default_dir() -> PathBuf {
        crate::dirs::kuai_root().join("archive")
    }

    /// 存在哪；不归档时为空。
    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    fn live_dir(dir: &Path) -> PathBuf {
        dir.join("live")
    }

    /// `archive.list`：按结束的先后。
    pub fn list(&self) -> Vec<Archived> {
        let state = self.state.locked();
        state
            .list
            .iter()
            .map(|stored| stored.info.clone())
            .collect()
    }

    /// 订阅 `archives`：持着锁登记、推快照，和改动的推送不会交错。
    pub fn join(&self, events: &Events, conn: u64, id: u64, out: &Outbox, since: Option<u64>) {
        let state = self.state.locked();
        events.join(
            conn,
            id,
            out,
            Topic::Archives,
            Now::Items(items(&state.list)),
            since,
        );
    }

    /// 推给订阅的。持着 `state` 的锁调用：推出去的先后和改的先后一致。
    fn notify(&self, state: &State) {
        if let Some(events) = self.events.get() {
            events.publish(Topic::Archives, Now::Items(items(&state.list)));
        }
    }

    /// 终端里现在连着的对话 `talk` 记到这个会话上（见 `Shared::note_talk`）。
    pub fn note_talk(&self, session: &Session, talk: Option<Linked>) {
        let Some(talk) = talk else {
            return;
        };
        let mut state = self.state.locked();
        let live = state.live.entry(session.id.clone()).or_default();
        if live.created != session.created_at() {
            *live = Live {
                created: session.created_at(),
                key: session.key.clone(),
                cwd: session.cwd.clone(),
                ..Default::default()
            };
        }
        live.switch(talk.program);
        live.resume = Some(talk.conversation);
        live.mode = talk.mode.unwrap_or(std::mem::take(&mut live.mode));
        live.talk = talk.title;
        // 连着对话就是在跑
        live.running = true;
    }

    /// 归档这个会话（不结束它）。`force`：没输入过、没跑过 AI 程序的也留（用户点的）。`presets`：主机上的
    /// 预设，「继续」时照哪条命令开要看它（见 [`crate::homes::start_of`]）。返回存下的；不该留的是 None。
    pub fn save(
        &self,
        session: &Session,
        reason: ArchiveReason,
        name: &str,
        force: bool,
        presets: &[Preset],
    ) -> Result<Option<Archived>> {
        let Some(dir) = &self.dir else {
            return Ok(None);
        };
        let view = session.archive_view();
        let mut live = {
            let mut state = self.state.locked();
            state
                .drop_live(&session.id)
                .filter(|live| live.created == session.created_at())
                .unwrap_or_default()
        };
        // 休眠的（常驻进程重启后读回来的没有在跑记录）：程序和会话号照恢复计划，「继续」才接得上
        if let Some(asleep) = session.asleep()
            && live.resume.is_none()
        {
            live.program = asleep.plan.program.clone();
            live.resume = Some(asleep.plan.resume.clone());
            live.used = asleep.plan.used.clone();
            live.talk = asleep.plan.title.clone();
        }
        if let Some(asleep) = session.asleep() {
            live.mode = asleep.plan.mode.clone();
        }
        let live_dir = Self::live_dir(dir);
        let start = start(session.start(), &live, presets);
        let drop_live = || remove_pair(&live_dir, &session.id);
        if !force && !view.entered && !live.entered && live.program.is_empty() {
            drop_live();
            return Ok(None);
        }
        let last = shown_last(view.last, view.reply, &live.program);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let info = Archived {
            id: format!("{}-{}", now.as_millis(), session.id),
            term: session.id.clone(),
            key: session.key.clone(),
            cwd: session.cwd.clone(),
            // 没给名字（程序退出、常驻进程停下时自动归档的）用会话起的名字，和手动归档一样
            name: match name.trim() {
                "" => session.given_name(),
                name => name.to_string(),
            },
            title: titled(&view.title, &live.talk).to_string(),
            program: live.program,
            resume: live.resume,
            created: session.created_at(),
            ended: now.as_secs(),
            reason,
            exit: match reason {
                ArchiveReason::Exited => view.exit.flatten(),
                _ => None,
            },
            cols: view.cols,
            rows: view.rows,
            last,
            made: session.made(),
            start,
            full_screen: view.full_screen,
            mode: live.mode,
        };
        let stored = Stored {
            info: info.clone(),
            next: None,
        };
        write_pair(dir, &info.id, &stored, &view.dump)?;
        drop_live();
        self.add(dir, stored);
        Ok(Some(info))
    }

    /// 登记一条新存下的，删掉同一个目录里多出来的最旧的，告诉订阅的。
    fn add(&self, dir: &Path, stored: Stored) {
        let mut state = self.state.locked();
        let place = place_key(&stored.info.cwd);
        state.list.push(stored);
        state.list.sort_by_key(|stored| stored.info.ended);
        let same: Vec<String> = state
            .list
            .iter()
            .filter(|other| place_key(&other.info.cwd) == place)
            .map(|other| other.info.id.clone())
            .collect();
        let extra: HashSet<String> = same
            .iter()
            .take(same.len().saturating_sub(ARCHIVE_KEEP))
            .cloned()
            .collect();
        for id in &extra {
            remove_pair(dir, id);
        }
        state.list.retain(|other| !extra.contains(&other.info.id));
        self.notify(&state);
    }

    /// 旧的对话会话（原来的编号是 `term`）的那条归档照终端的归档来（见 `crate::old_chats`）：没有画面，
    /// 显示程序自己存的对话（存一份空的备用屏，[`full_screen`]）；补上开它的预设 `start`（没记的话）。
    pub fn adopt_chat(&self, term: &str, start: Option<fr_core::protocol::SessionStart>) {
        let Some(dir) = &self.dir else {
            return;
        };
        let mut state = self.state.locked();
        let Some(stored) = (state.list.iter_mut()).find(|stored| stored.info.term == term) else {
            return;
        };
        stored.info.full_screen = true;
        if stored.info.start.is_none() {
            stored.info.start = start;
        }
        let screen = dir.join(format!("{}.bin", stored.info.id));
        let written = rewrite(dir, stored).and_then(|()| write_atomic(&screen, EMPTY_FULL_SCREEN));
        if let Err(err) = written {
            crate::daemon::log(&format!("Could not rewrite archive {term}: {err:#}"));
        }
    }

    /// 记下归档 `archive` 在 `next` 里「继续」着，None 是不等了。
    fn mark(&self, state: &mut State, archive: &str, next: Option<Next>) {
        let stored = (state.list.iter_mut()).find(|stored| stored.info.id == archive);
        if let Some(stored) = stored
            && let Some(dir) = &self.dir
        {
            stored.next = next;
            if let Err(err) = rewrite(dir, stored) {
                crate::daemon::log(&format!("Could not rewrite archive {archive}: {err:#}"));
            }
        }
    }

    /// 归档 `archive` 的「继续」开的终端 `session`（`term.open` 带 `archive`）：接上了再删归档（看在跑的
    /// 会话时，见 [`Self::settle`]）。
    pub fn continue_from(&self, session: &Session, archive: &str) {
        let next = Next {
            term: session.id.clone(),
            created: session.created_at(),
        };
        let mut state = self.state.locked();
        state.pending.push(Pending::new(archive, &next));
        self.mark(&mut state, archive, Some(next));
    }

    /// 看「继续」的归档接上了没有：接上了的删掉。`starting`：还在起、没起来等人重新启动的终端，接着等。
    fn settle(&self, starting: impl Fn(&str) -> bool) {
        let now = Instant::now();
        let mut done = Vec::new();
        {
            let mut guard = self.state.locked();
            let before: Vec<String> = (guard.pending.iter())
                .map(|pending| pending.archive.clone())
                .collect();
            let State {
                pending,
                live,
                list,
                ..
            } = &mut *guard;
            pending.retain_mut(|pending| {
                let Some((want, program)) = (list.iter())
                    .find(|stored| stored.info.id == pending.archive)
                    .map(|stored| (stored.info.resume.clone(), stored.info.program.clone()))
                else {
                    return false;
                };
                let Some(live) =
                    (live.get(&pending.term)).filter(|live| live.created == pending.created)
                else {
                    // 终端结束了；还没看过它（刚开）的再等等
                    return pending.at.elapsed() < CONTINUE_WAIT || starting(&pending.term);
                };
                // 认出了会话号：对得上才算接上；对不上（接到了别的会话）留着归档，不再等
                if let Some(found) = &live.resume {
                    match want.as_ref() == Some(found) {
                        true => done.push(pending.archive.clone()),
                        false => crate::daemon::log(&format!(
                            "Resuming archive {} opened a different session {found}, keeping the archive",
                            pending.archive
                        )),
                    }
                    return false;
                }
                // 会话号还没认出来：归档的那个程序跑稳了算接上；不跑了、终端结束了，归档留着
                let running = live.running && (program.is_empty() || live.program == program);
                if running
                    && pending
                        .running
                        .is_some_and(|at| now - at >= CONTINUE_STEADY)
                {
                    done.push(pending.archive.clone());
                    return false;
                }
                pending.running = match running {
                    true => pending.running.or(Some(now)),
                    false => None,
                };
                running || pending.at.elapsed() < CONTINUE_WAIT || starting(&pending.term)
            });
            // 没接上，不等了
            for archive in before {
                let waits = guard.pending.iter().any(|one| one.archive == archive);
                if !waits && !done.contains(&archive) {
                    self.mark(&mut guard, &archive, None);
                }
            }
        }
        for id in done {
            if self.delete(&id).is_ok() {
                crate::daemon::log(&format!("Removing resumed archive {id}"));
            }
        }
    }

    /// 在跑的会话不用再记了（`session.close` 结束的）。
    pub fn forget_live(&self, term: &str) {
        let Some(dir) = &self.dir else {
            return;
        };
        self.state.locked().drop_live(term);
        remove_pair(&Self::live_dir(dir), term);
    }

    /// 删掉一条，返回删掉的。
    pub fn delete(&self, id: &str) -> Result<Archived> {
        let Some(dir) = &self.dir else {
            return Err(ApiError::not_found(tr("未找到归档")));
        };
        let mut state = self.state.locked();
        let at = state
            .list
            .iter()
            .position(|stored| stored.info.id == id)
            .ok_or_else(|| ApiError::not_found(tr("未找到归档")))?;
        let removed = state.list.remove(at);
        remove_pair(dir, id);
        self.notify(&state);
        Ok(removed.info)
    }

    pub fn rename(&self, id: &str, name: &str) -> Result<()> {
        let Some(dir) = &self.dir else {
            return Err(ApiError::not_found(tr("未找到归档")));
        };
        let mut state = self.state.locked();
        let stored = state
            .list
            .iter_mut()
            .find(|stored| stored.info.id == id)
            .ok_or_else(|| ApiError::not_found(tr("未找到归档")))?;
        stored.info.name = name.trim().to_string();
        rewrite(dir, stored)?;
        self.notify(&state);
        Ok(())
    }

    /// 一条归档。
    pub fn info(&self, id: &str) -> Result<Archived> {
        (self.state.locked().list.iter())
            .find(|stored| stored.info.id == id)
            .map(|stored| stored.info.clone())
            .ok_or_else(|| ApiError::not_found(tr("未找到归档")))
    }

    /// 一条归档和它存下的画面。
    pub fn screen(&self, id: &str) -> Result<(Archived, Vec<u8>)> {
        let dir = self
            .dir
            .as_ref()
            .ok_or_else(|| ApiError::not_found(tr("未找到归档")))?;
        let info = self.info(id)?;
        let dump = std::fs::read(dir.join(format!("{id}.bin"))).unwrap_or_default();
        Ok((info, dump))
    }

    /// 启动时：Codex 的归档存成了子线程（审核）会话号的，换成它的主会话（2.4.0 以前认错的，见
    /// [`codex_head`]），「继续」才接得上。`home` 是 Codex 的目录。
    pub fn repair_codex(&self, home: &Path) {
        let Some(dir) = &self.dir else {
            return;
        };
        let mut state = self.state.locked();
        let mut changed = false;
        for stored in state.list.iter_mut() {
            if stored.info.program != Program::CODEX.bin() {
                continue;
            }
            let Some(parent) =
                (stored.info.resume.as_deref()).and_then(|id| codex_parent(home, id))
            else {
                continue;
            };
            crate::daemon::log(&format!(
                "Archive {} used a Codex child thread ID, switching to parent session {parent}",
                stored.info.id
            ));
            stored.info.resume = Some(parent);
            match serde_json::to_string_pretty(stored) {
                Ok(text) => {
                    let path = dir.join(format!("{}.json", stored.info.id));
                    if let Err(err) = write_atomic(&path, text.as_bytes()) {
                        crate::daemon::log(&format!("Could not rewrite archive: {err:#}"));
                    }
                }
                Err(err) => crate::daemon::log(&format!("Could not rewrite archive: {err:#}")),
            }
            changed = true;
        }
        if changed {
            self.notify(&state);
        }
    }

    /// 启动时：上次在跑、这次接过来了的（`adopted`：会话编号和开出来的时刻）接着记；没接过来的
    /// （常驻进程意外退出了）按最后存下的归档，名字、为它新建的工作树、开它的预设照 `named`（会话编号、
    /// 开出来的时刻 → [`Named`]）。读不了的留着下次再补；记录坏了的照存下的画面归档，画面不丢。`presets` 同
    /// [`Self::save`]。
    pub fn recover(
        &self,
        adopted: &[(String, u64)],
        asleep: impl Fn(Recovered) -> bool,
        named: impl Fn(&str, u64) -> Named,
        presets: &[Preset],
    ) {
        let Some(dir) = &self.dir else {
            return;
        };
        let live_dir = Self::live_dir(dir);
        let Ok(entries) = std::fs::read_dir(&live_dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            let Some(term) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            let term = term.to_string();
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                Err(err) => {
                    crate::daemon::log(&format!(
                        "Could not read running state for terminal {term}: {err}"
                    ));
                    continue;
                }
            };
            let bin = live_dir.join(format!("{term}.bin"));
            let dump = match std::fs::read(&bin) {
                Ok(dump) => dump,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
                Err(err) => {
                    crate::daemon::log(&format!(
                        "Could not read screen for terminal {term}: {err}"
                    ));
                    continue;
                }
            };
            let changed = std::fs::metadata(&bin)
                .or_else(|_| std::fs::metadata(&path))
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
                .unwrap_or_default();
            let live = match serde_json::from_str::<Live>(&text) {
                Ok(live) => live,
                Err(err) => {
                    crate::daemon::log(&format!(
                        "Running state for terminal {term} is corrupt. Archiving the saved screen: {err}"
                    ));
                    // 只剩画面：大小照默认的
                    Live {
                        cols: 120,
                        rows: 36,
                        entered: !dump.is_empty(),
                        ..Default::default()
                    }
                }
            };
            if adopted.contains(&(term.clone(), live.created)) {
                self.state.locked().live.insert(term, live);
                continue;
            }
            if !live.entered && live.program.is_empty() {
                remove_pair(&live_dir, &term);
                continue;
            }
            // AI 程序还在跑时常驻进程没了（电脑重启、被结束）：按休眠留在原处（见 `crate::doze`）
            if live.running
                && let Some(resume) = live.resume.clone()
            {
                let recovered = Recovered {
                    term: term.clone(),
                    key: live.key.clone(),
                    cwd: live.cwd.clone(),
                    created: live.created,
                    cols: live.cols,
                    rows: live.rows,
                    program: live.program.clone(),
                    resume,
                    dir: live.dir.clone(),
                    used: live.used.clone(),
                    dump: dump.clone(),
                    work: (live.work)
                        .or(Some(Moment::from_unix_ms(changed.as_millis() as u64)))
                        .filter(|at| at.unix_ms() > 0),
                    mode: Some(live.mode.clone()).filter(|mode| !mode.is_empty()),
                    title: live.talk.clone(),
                };
                if asleep(recovered) {
                    // 接着记：休眠的会话就是它
                    self.state.locked().live.insert(term, live);
                    continue;
                }
            }
            let Named {
                name,
                made,
                start: own,
            } = named(&term, live.created);
            let start = start(own, &live, presets);
            let info = Archived {
                id: format!("{}-{term}", changed.as_millis()),
                term: term.clone(),
                key: live.key,
                cwd: live.cwd,
                name,
                title: titled(&live.title, &live.talk).to_string(),
                program: live.program,
                resume: live.resume,
                created: live.created,
                ended: changed.as_secs(),
                reason: ArchiveReason::Lost,
                exit: None,
                cols: live.cols,
                rows: live.rows,
                last: live.last,
                made,
                start,
                full_screen: full_screen(&dump),
                mode: live.mode,
            };
            let stored = Stored { info, next: None };
            match write_pair(dir, &stored.info.id, &stored, &dump) {
                Ok(()) => {
                    remove_pair(&live_dir, &term);
                    self.add(dir, stored);
                }
                Err(err) => crate::daemon::log(&format!(
                    "Could not recover the archive for terminal {term}: {err:#}"
                )),
            }
        }
    }

    /// 看一次在跑的会话：认 AI 程序和它的会话号，`save` 时把画面变了的存下来。`task`：定时任务的
    /// 终端，只认不存（不归档）。`talk`：终端连着的对话认的（[`crate::native::Native::term_resume`]），
    /// 有的照它的。
    fn tick(
        &self,
        mut sessions: Vec<Arc<Session>>,
        task: impl Fn(&Session) -> bool,
        talk: impl Fn(&str) -> Option<Linked>,
        save: bool,
    ) {
        let Some(dir) = &self.dir else {
            return;
        };
        let procs = Procs::take();
        // 还没认出会话号的先认、后开的先认：Codex 按目录和最近写的找，同一个目录里先开的终端会把
        // 后开的那个刚写的记录认走
        {
            let state = self.state.locked();
            let now = SystemTime::now();
            sessions.sort_by_cached_key(|session| {
                let live = (state.live.get(&session.id))
                    .filter(|live| live.created == session.created_at());
                claim_order(live, now)
            });
        }
        let mut seen = HashSet::new();
        for session in sessions {
            if !session.is_alive() || session.discarded() {
                continue;
            }
            let save = save && !task(&session);
            seen.insert(session.id.clone());
            let mut live = {
                let state = self.state.locked();
                state
                    .live
                    .get(&session.id)
                    .filter(|live| live.created == session.created_at())
                    .cloned()
                    .unwrap_or_else(|| Live {
                        created: session.created_at(),
                        key: session.key.clone(),
                        cwd: session.cwd.clone(),
                        ..Default::default()
                    })
            };
            let agent = session
                .running(&procs)
                .iter()
                .find_map(|name| agent_of(name));
            if let Some(agent) = agent {
                live.switch(agent.bin());
            }
            let since = *live.since.get_or_insert_with(SystemTime::now);
            let shell = session.shell_pid();
            // 休眠的没有进程：上一轮的照旧；常驻进程重启后读回来的照恢复计划记上（别的终端认会话号时
            // 让开，归档时带上）
            match session.asleep() {
                Some(asleep) => {
                    if live.resume.is_none() {
                        live.program = asleep.plan.program.clone();
                        live.resume = Some(asleep.plan.resume.clone());
                        live.used = asleep.plan.used.clone();
                    }
                }
                None => {
                    live.running = agent.is_some();
                    live.status = None;
                }
            }
            let finder = agent.and_then(|agent| agent.term.finder);
            if let (Some(agent), Some(shell)) = (agent, shell) {
                live.follow(&procs, shell, agent);
                // Linux 上读得到进程的工作目录（Claude Code 的按它登记的，见下面）
                if finder != Some(Finder::Claude)
                    && cfg!(target_os = "linux")
                    && let Some(dir) = live.pid.and_then(crate::term::process_cwd)
                {
                    live.dir = Some(dir.to_string_lossy().into_owned());
                }
            }
            let cwd = live.dir.clone().unwrap_or_else(|| session.cwd.clone());
            // 连着对话的：agent 实现认的更准（它问得到程序自己），不用再按目录、标题猜
            let told = talk(&session.id).filter(|told| told.program == live.program);
            // 认会话号（程序表的 [`Finder`]）
            match (finder, shell) {
                (Some(Finder::Claude), Some(shell)) => {
                    let lifted = session.lifted_dir("CLAUDE_CONFIG_DIR");
                    let found = crate::claude_code::find(
                        &crate::claude_code::claude_dir(),
                        lifted.as_deref(),
                        shell,
                    );
                    if let Some((dir, _, registered)) = found
                        && fr_core::claude_code::valid_session(&registered.session)
                    {
                        // 还没发过消息（刚打开、/clear 以后）没有对话记录，接不上
                        let session = &registered.session;
                        live.resume =
                            crate::claude_code::has_transcript(&dir, &registered.cwd, session)
                                .then(|| session.clone());
                        live.status = Some(registered.status);
                        live.dir = Some(registered.cwd).filter(|cwd| !cwd.is_empty());
                    }
                }
                (Some(Finder::Codex), shell) if told.is_none() => {
                    let taken = self.taken(&live.program, &session.id);
                    // 读过的记录只有这个线程用：拿出来用完放回去，读文件时不拿着锁
                    let (retired, mut scan) = {
                        let mut state = self.state.locked();
                        (state.retired.clone(), std::mem::take(&mut state.codex))
                    };
                    // 程序自己设的目录（预设命令里写了 `CODEX_HOME=…`）优先；读不到进程环境的（Windows）
                    // 用开终端时设进去的（预设的「配置目录」）
                    let home = (shell.and_then(|shell| codex_home_of(&procs, shell)))
                        .or_else(|| session.lifted_dir("CODEX_HOME"))
                        .unwrap_or_else(codex_home);
                    let inside =
                        |pid| shell.is_some_and(|shell| crate::term::descends(&procs, pid, shell));
                    let opened = (agent.and_then(|agent| agent.term.locks))
                        .map(|locks| holds::opened(&home, &locks, &inside))
                        .unwrap_or_default();
                    if opened.here.is_empty() {
                        let others = Others {
                            taken: &taken,
                            elsewhere: &opened.elsewhere,
                            retired: &retired,
                        };
                        let found = codex_session(&home, &cwd, since, &others, &mut scan);
                        live.resume = found.or(live.resume);
                    } else {
                        // 占着锁的就是它开着的，说过话的才接得上
                        let said = |id: &&String| {
                            codex_record(&home, id)
                                .is_some_and(|path| matches!(codex_head(&path), Some(Some(_))))
                        };
                        live.resume = opened.here.iter().rev().find(said).cloned();
                    }
                    self.state.locked().codex = scan;
                }
                (Some(Finder::Agy), Some(shell)) => {
                    // 换了一个 agy 进程（退出后又开了一个）：旧的会话号不是它的
                    if live.agy.follow(live.pid, live.resume.is_some()) {
                        live.resume = None;
                    }
                    let dir = crate::resume::agy_dir();
                    let inside = |pid| crate::term::descends(&procs, pid, shell);
                    let known = live.resume.as_deref();
                    if let Some(id) = live.agy.look(&dir, &inside, known, since) {
                        live.resume = Some(id);
                    }
                }
                (Some(Finder::OpenCode), Some(shell)) if told.is_none() => {
                    let title = session.title();
                    let title = crate::resume::opencode_title(&title);
                    // 换了会话（标题里的会话名变了）：旧的会话号不是现在这个对话的，问到以前不认
                    if !live.opencode.title().is_empty() && live.opencode.title() != title {
                        live.resume = None;
                    }
                    if live.opencode.due(title) {
                        let taken = self.taken(&live.program, &session.id);
                        let found = crate::resume::opencode_session(
                            &procs, shell, &cwd, title, since, &taken,
                        );
                        live.opencode.asked(found.is_some());
                        if let Some(id) = found {
                            live.resume = Some(id);
                        }
                    }
                }
                _ => {}
            }
            if let Some(told) = told {
                live.resume = Some(told.conversation);
                live.mode = told.mode.unwrap_or(std::mem::take(&mut live.mode));
                live.talk = told.title;
            }
            let changed = session.changed_at();
            let identity = live.identity();
            if save && live.needs_write(changed) {
                let view = session.archive_view();
                live.title = view.title;
                live.last = shown_last(view.last, view.reply, &live.program);
                live.cols = view.cols;
                live.rows = view.rows;
                live.entered |= view.entered;
                live.fed = Some(view.fed);
                live.work = session.last_work().or(Some(Moment::from_unix_ms(0)));
                match write_pair(&Self::live_dir(dir), &session.id, &live, &view.dump) {
                    Ok(()) => {
                        live.saved = Some(changed);
                        live.written = Some(identity);
                    }
                    Err(err) => {
                        crate::daemon::log(&format!("Could not save terminal screen: {err:#}"))
                    }
                }
            }
            // 认会话号要几秒：这一阵里归档、关掉了的，刚写上的不留
            if session.discarded() || self.filed(&session) {
                remove_pair(&Self::live_dir(dir), &session.id);
                seen.remove(&session.id);
                continue;
            }
            self.state.locked().live.insert(session.id.clone(), live);
        }
        // 已经不在了、没归档的（定时任务的终端）：忘掉
        let mut state = self.state.locked();
        let gone: Vec<String> = (state.live.keys())
            .filter(|term| !seen.contains(*term))
            .cloned()
            .collect();
        for term in gone {
            state.drop_live(&term);
        }
    }

    /// 这个会话归档好了。
    fn filed(&self, session: &Session) -> bool {
        (self.state.locked().list.iter()).any(|stored| {
            stored.info.term == session.id && stored.info.created == session.created_at()
        })
    }

    /// 上一轮认出的 AI 程序（`claude` 这样）和它的会话号；没认出程序是 None。要现在的用 `Shared::resume_of`。
    pub fn resume_of(&self, session: &Session) -> Option<(String, Option<String>)> {
        let state = self.state.locked();
        let live = (state.live.get(&session.id))
            .filter(|live| live.created == session.created_at() && !live.program.is_empty())?;
        Some((live.program.clone(), live.resume.clone()))
    }

    /// 会话里的 AI 程序实际的工作目录（见 `Live::dir`）；查不到是 None。
    pub fn agent_dir(&self, session: &Session) -> Option<String> {
        let state = self.state.locked();
        (state.live.get(&session.id))
            .filter(|live| live.created == session.created_at())
            .and_then(|live| live.dir.clone())
    }

    /// 会话里的 AI 程序用着哪几个目录（见 `Live::used`），上一轮看的；没看到是 None。
    pub fn agent_used(&self, session: &Session) -> Option<Used> {
        let state = self.state.locked();
        (state.live.get(&session.id))
            .filter(|live| live.created == session.created_at())
            .and_then(|live| live.used.clone())
    }

    /// 会话连着的对话的标题；没有的是空的。
    pub fn talk_title(&self, session: &Session) -> String {
        let state = self.state.locked();
        (state.live.get(&session.id))
            .filter(|live| live.created == session.created_at())
            .map_or_else(String::new, |live| live.talk.clone())
    }

    /// 上一轮看的时候会话里的 AI 程序还在跑，和 Claude Code 登记的状态（别的程序是 None）。
    pub fn agent_state(&self, session: &Session) -> (bool, Option<String>) {
        let state = self.state.locked();
        (state.live.get(&session.id))
            .filter(|live| live.created == session.created_at())
            .map_or((false, None), |live| (live.running, live.status.clone()))
    }

    /// 别的在跑的会话已经认了的 `program`（`codex` 这样）的会话号。
    fn taken(&self, program: &str, term: &str) -> HashSet<String> {
        let state = self.state.locked();
        state
            .live
            .iter()
            .filter(|(other, live)| *other != term && live.program == program)
            .filter_map(|(_, live)| live.resume.clone())
            .collect()
    }

    /// 常驻进程要停了：还在跑的都归档（之后结束时不再归档）。
    pub fn stop_all(&self, shared: &Shared) {
        // 存成休眠的下次启动接回来：会话关掉以后记下的名字、预设不跟着去掉
        shared.terms.names().freeze();
        let presets = shared.presets();
        for session in shared.terms.all() {
            // 休眠的存在盘上，下次启动读回来；当初没存下的现在存
            if session.asleep().is_some() {
                if let Err(err) = shared.terms.keep_asleep(&session) {
                    crate::daemon::log(&format!(
                        "Could not save suspended terminal {}: {err:#}",
                        session.id
                    ));
                }
                continue;
            }
            if !session.is_alive() || session.discarded() || shared.tasks.owns(&session) {
                continue;
            }
            shared.note_talk(&session);
            // 里面跑着接得上的 AI 程序：存成休眠的，下次启动还在原处（见 `crate::doze`）
            if crate::doze::on_stop(shared, &session) {
                self.forget_live(&session.id);
                session.discard();
                continue;
            }
            // 定时任务名下接着聊的对话不归档（那次运行可以再「继续对话」）
            if shared.tasks.owns_chat(&session.id) {
                continue;
            }
            if let Err(err) = self.save(&session, ArchiveReason::Stopped, "", false, &presets) {
                crate::daemon::log(&format!(
                    "Could not archive terminal {}: {err:#}",
                    session.id
                ));
            }
            session.discard();
        }
    }

    /// 起看在跑的会话的线程。
    pub fn start(shared: &Arc<Shared>) {
        if shared.archive.dir.is_none() {
            return;
        }
        let weak = Arc::downgrade(shared);
        let tick = std::env::var("FR_KUAID_ARCHIVE_TICK")
            .ok()
            .and_then(|ms| ms.parse().ok())
            .map_or(TICK, Duration::from_millis);
        let _ = std::thread::Builder::new()
            .name("kuaid-archive".into())
            .spawn(move || {
                let mut round = 0u64;
                loop {
                    std::thread::sleep(tick);
                    let Some(shared) = weak.upgrade() else {
                        return;
                    };
                    round += 1;
                    shared.archive.tick(
                        shared.terms.all(),
                        |session| shared.tasks.owns(session),
                        |term| shared.linked(term),
                        round.is_multiple_of(SAVE_EVERY),
                    );
                    let starts = shared.terms.starts();
                    (shared.archive).settle(|term| starts.get(term).is_some());
                }
            });
    }

    /// 程序结束时（[`crate::term::Registry::on_end`]，`code` 是退出码）：不是定时任务的（它的终端、接着聊的
    /// 对话）就归档。返回
    /// 归档了没有（改成休眠的也算）。
    pub fn ended(shared: &Shared, session: &Session, code: Option<i32>) -> bool {
        if shared.tasks.owns(session) {
            return false;
        }
        shared.note_talk(session);
        // AI 程序还在跑时连同终端一起没了（电脑重启、托管进程被结束）：按休眠留着，不进归档
        if crate::doze::on_end(shared, session, code) {
            return true;
        }
        if shared.tasks.owns_chat(&session.id) {
            return false;
        }
        let presets = shared.presets();
        match (shared.archive).save(session, ArchiveReason::Exited, "", false, &presets) {
            Ok(saved) => saved.is_some(),
            Err(err) => {
                crate::daemon::log(&format!(
                    "Could not archive terminal {}: {err:#}",
                    session.id
                ));
                false
            }
        }
    }
}

/// 订阅 `archives` 推的对象，按结束的先后。
fn items(list: &[Stored]) -> Vec<Item> {
    (list.iter())
        .map(|stored| Item {
            kind: "archive",
            id: stored.info.id.clone(),
            data: serde_json::to_value(&stored.info).unwrap_or_default(),
            mark: None,
        })
        .collect()
}

/// 归档的会话「继续」时照哪条命令开（见 [`crate::homes::start_of`]）；没跑过 AI 程序的照开它的 `own`。
fn start(
    own: Option<fr_core::protocol::SessionStart>,
    live: &Live,
    presets: &[Preset],
) -> Option<fr_core::protocol::SessionStart> {
    if Program::by_bin(&live.program).is_none() {
        return own;
    }
    crate::homes::start_of(own.clone(), &live.program, live.used.as_ref(), presets).or(own)
}

/// 进程名是哪个 AI 程序（程序表里的）；不是的是 None。
pub(crate) fn agent_of(name: &str) -> Option<Program> {
    Program::by_bin(name)
}

/// 同一个目录的归档放在一起数：Windows 上目录的写法统一了再比。
fn place_key(cwd: &str) -> String {
    match cfg!(windows) {
        true => fr_core::dir::windows_key(cwd),
        false => cwd.trim_end_matches('/').to_string(),
    }
}

/// 写 `<name>.json` 和 `<name>.bin`（先写临时文件再改名）。
fn write_pair(dir: &Path, name: &str, meta: &impl Serialize, dump: &[u8]) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| tf!("无法创建 {path}", path = dir.display()))?;
    write_atomic(&dir.join(format!("{name}.bin")), dump)?;
    let text = serde_json::to_string_pretty(meta)?;
    write_atomic(&dir.join(format!("{name}.json")), text.as_bytes())
}

/// 只改写 `<编号>.json`。
fn rewrite(dir: &Path, stored: &Stored) -> Result<()> {
    let text = serde_json::to_string_pretty(stored)?;
    write_atomic(
        &dir.join(format!("{}.json", stored.info.id)),
        text.as_bytes(),
    )
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, bytes).with_context(|| tf!("无法写入 {path}", path = temp.display()))?;
    std::fs::rename(&temp, path).with_context(|| tf!("无法写入 {path}", path = path.display()))
}

fn remove_pair(dir: &Path, name: &str) {
    for ext in ["json", "bin"] {
        let _ = std::fs::remove_file(dir.join(format!("{name}.{ext}")));
    }
}

/// 终端 `shell` 下面跑着的程序自己设的 Codex 目录（Linux 上读进程启动时的 `CODEX_HOME`，相对路径
/// 按它的工作目录）。读不到、没设的是 None，照 [`codex_home`]。
fn codex_home_of(procs: &crate::term::Procs, shell: u32) -> Option<PathBuf> {
    (crate::term::descendants(procs, shell).into_iter())
        .filter_map(|pid| {
            let dir = crate::term::process_env(pid, "CODEX_HOME").filter(|dir| !dir.is_empty())?;
            let dir = PathBuf::from(dir);
            let dir = match dir.is_absolute() {
                true => dir,
                false => crate::term::process_cwd(pid)?.join(dir),
            };
            Some((pid, dir))
        })
        .max_by_key(|(pid, _)| *pid)
        .map(|(_, dir)| dir)
}

/// Codex 的目录：环境变量 `CODEX_HOME`，没有就是主目录下的 `.codex`。
pub(crate) fn codex_home() -> PathBuf {
    match std::env::var_os("CODEX_HOME").filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(fr_core::dir::home()).join(".codex"),
    }
}

/// 一轮里先认谁（[`Archive::tick`] 按这个排）：还没认出会话号的在前，同一类里后开的在前。
fn claim_order(live: Option<&Live>, now: SystemTime) -> (bool, std::cmp::Reverse<SystemTime>) {
    let claimed = live.is_some_and(|live| live.resume.is_some());
    let since = live.and_then(|live| live.since).unwrap_or(now);
    (claimed, std::cmp::Reverse(since))
}

/// 不是这个终端的 Codex 会话号。
struct Others<'a> {
    /// 别的终端认了的
    taken: &'a HashSet<String>,
    /// 别的进程占着锁的
    elsewhere: &'a [String],
    /// 不在跑了的终端认过的、那是什么时候：在那以后又写过才算
    retired: &'a HashMap<String, SystemTime>,
}

/// 终端里的 Codex 在写哪份会话记录，返回会话号。记录在 `sessions/年/月/日/rollout-*.jsonl`，第一行
/// `session_meta` 写着会话号和目录；Codex 不按进程登记，只能按「是主会话（见 [`codex_head`]）、目录是
/// `cwd`、`since`（第一次看到它在跑）以后还写过、别的终端没认」找，取最近写的（见 [`codex_written`]）。
/// `scan` 记着读过的，下一轮不重读。看不出它占着哪把锁（[`holds`]）时才这样找：同一个目录里同时开两个时仍可能
/// 认错。
fn codex_session(
    home: &Path,
    cwd: &str,
    since: SystemTime,
    others: &Others,
    scan: &mut CodexScan,
) -> Option<String> {
    let retired = others.retired;
    let since = since.checked_sub(CODEX_SLACK).unwrap_or(UNIX_EPOCH);
    let place = place_key(cwd);
    let mut days = Vec::new();
    for year in sorted_dirs(&home.join("sessions"))
        .into_iter()
        .rev()
        .take(2)
    {
        for month in sorted_dirs(&year).into_iter().rev().take(2) {
            days.extend(sorted_dirs(&month).into_iter().rev().take(3));
        }
    }
    days.sort();
    let paths: Vec<PathBuf> = days
        .into_iter()
        .rev()
        .take(3)
        .flat_map(|day| std::fs::read_dir(day).into_iter().flatten().flatten())
        .map(|entry| entry.path())
        .filter(|path| {
            (path.file_name().and_then(|name| name.to_str()))
                .is_some_and(|name| name.starts_with("rollout-") && name.ends_with(".jsonl"))
        })
        .collect();
    // 不在这几天里的不再记着
    let seen: HashSet<&PathBuf> = paths.iter().collect();
    scan.heads.retain(|path, _| seen.contains(path));
    scan.tails.retain(|path, _| seen.contains(path));
    let mut best: Option<(SystemTime, String)> = None;
    for path in &paths {
        // 第一行还没写完的不记，下一轮再读
        let head = match scan.heads.get(path) {
            Some(head) => head.clone(),
            None => {
                let Some(head) = codex_head(path) else {
                    continue;
                };
                scan.heads.insert(path.clone(), head.clone());
                head
            }
        };
        let Some((id, dir)) = head else {
            continue;
        };
        if place_key(&dir) != place || others.taken.contains(&id) || others.elsewhere.contains(&id)
        {
            continue;
        }
        // 大小用文件自己的：目录项里的在 Windows 上写着时不更新
        let Ok(len) = std::fs::metadata(path).map(|meta| meta.len()) else {
            continue;
        };
        let written = match scan.tails.get(path) {
            Some((read, at)) if *read == len => *at,
            _ => {
                let at = codex_written(path);
                scan.tails.insert(path.clone(), (len, at));
                at
            }
        };
        let Some(written) = written else {
            continue;
        };
        let stale = retired
            .get(&id)
            .is_some_and(|at| written <= *at + RETIRED_SLACK);
        if written >= since && !stale && best.as_ref().is_none_or(|(at, _)| written > *at) {
            best = Some((written, id));
        }
    }
    best.map(|(_, id)| id)
}

/// Codex 会话记录第一行：终端里的 Codex 自己的主会话是会话号和目录，别的是 Some(None)，第一行还没
/// 写完、读不出来是 None。只认主会话：审核、子代理这些子线程带 `parent_thread_id`、`source` 是对象，
/// `codex exec`、对话会话、桌面版的 `source` 不是 `cli`，它们的号 `codex resume` 接不上或接错（归档
/// 存成过审核线程的号，「继续」报「Cannot resume a Guardian review thread」）。旧版没有 `source`
/// 的照认。
fn codex_head(path: &Path) -> Option<Option<(String, String)>> {
    use std::io::Read as _;
    let mut head = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(CODEX_HEAD as u64)
        .read_to_end(&mut head)
        .ok()?;
    // 第一行要整行写完了（后面有换行）才算
    let end = head.iter().position(|byte| *byte == b'\n')?;
    let value: serde_json::Value = serde_json::from_slice(&head[..end]).ok()?;
    if value["type"] != "session_meta" {
        return Some(None);
    }
    let payload = &value["payload"];
    let child = payload["parent_thread_id"]
        .as_str()
        .is_some_and(|id| !id.is_empty());
    let terminal = match &payload["source"] {
        serde_json::Value::Null => true,
        serde_json::Value::String(source) => source == "cli",
        _ => false,
    };
    if child || !terminal {
        return Some(None);
    }
    let id = payload["id"].as_str().unwrap_or_default().to_string();
    let dir = payload["cwd"].as_str().unwrap_or_default().to_string();
    Some(fr_core::claude_code::valid_session(&id).then_some((id, dir)))
}

/// Codex 会话 `id` 的记录。
fn codex_record(home: &Path, id: &str) -> Option<PathBuf> {
    let suffix = format!("-{id}.jsonl");
    // 新的先找
    (sorted_dirs(&home.join("sessions")).into_iter().rev())
        .flat_map(|year| sorted_dirs(&year).into_iter().rev())
        .flat_map(|month| sorted_dirs(&month).into_iter().rev())
        .flat_map(|day| std::fs::read_dir(day).into_iter().flatten().flatten())
        .map(|entry| entry.path())
        .find(|path| {
            (path.file_name().and_then(|name| name.to_str()))
                .is_some_and(|name| name.starts_with("rollout-") && name.ends_with(&suffix))
        })
}

/// Codex 会话 `id` 是子线程（审核、子代理）时它的主会话号；不是子线程、找不到记录的是 None。
fn codex_parent(home: &Path, id: &str) -> Option<String> {
    use std::io::Read as _;
    let path = codex_record(home, id)?;
    let mut head = Vec::new();
    std::fs::File::open(&path)
        .ok()?
        .take(CODEX_HEAD as u64)
        .read_to_end(&mut head)
        .ok()?;
    let line = head.split(|byte| *byte == b'\n').next()?;
    let value: serde_json::Value = serde_json::from_slice(line).ok()?;
    let parent = value["payload"]["parent_thread_id"].as_str()?;
    (parent != id && fr_core::claude_code::valid_session(parent)).then(|| parent.to_string())
}

/// Codex 会话记录最近一次写的时刻：末尾那条记录的 `timestamp`，读不出来退回文件的修改时间。不直接用
/// 修改时间：Windows 上 Codex 写着记录时它一直停在建文件的时候（0.172 以后的记录都这样，写了十一个
/// 小时的也是），审核子线程的记录晚几分钟才建，就成了「最近写的」；接着写的旧记录（`codex
/// resume`）也认不出。
fn codex_written(path: &Path) -> Option<SystemTime> {
    use std::io::{Read as _, Seek as _};
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(std::io::SeekFrom::Start(
        len.saturating_sub(CODEX_TAIL as u64),
    ))
    .ok()?;
    let mut tail = Vec::new();
    file.take(CODEX_TAIL as u64).read_to_end(&mut tail).ok()?;
    // 最后一行可能正写到一半：倒着找第一条读得出时间的
    let last = tail
        .split(|byte| *byte == b'\n')
        .rev()
        .filter_map(|line| serde_json::from_slice::<serde_json::Value>(line).ok())
        .find_map(|value| fr_core::quota::parse_time(value["timestamp"].as_str()?));
    match last {
        Some(secs) => Some(UNIX_EPOCH + Duration::from_secs(secs)),
        None => std::fs::metadata(path).ok()?.modified().ok(),
    }
}

/// 目录下的子目录，按名字排。
fn sorted_dirs(dir: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
        .collect();
    dirs.sort();
    dirs
}

/// 列表里写的最后一行：AI 程序的终端取它最后一条回复（同会话列表），没有的取屏幕上最后一行有字的
/// （AI 程序的是状态行）。
fn shown_last(last: String, reply: String, program: &str) -> String {
    match program.is_empty() || reply.is_empty() {
        true => last,
        false => reply,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::TempDir;
    use serde_json::json;

    fn stored(id: &str, cwd: &str, ended: u64) -> Stored {
        Stored {
            info: Archived {
                id: id.into(),
                cwd: cwd.into(),
                ended,
                ..Default::default()
            },
            next: None,
        }
    }

    #[test]
    fn 同一个目录最多留五十条_删最旧的() {
        let temp = TempDir::new();
        let dir = temp.0.clone();
        let archive = Archive::new(dir.clone());
        for n in 0..ARCHIVE_KEEP as u64 + 2 {
            let one = stored(&format!("a{n}"), "/repo", 100 + n);
            write_pair(&dir, &one.info.id, &one, b"x").unwrap();
            archive.add(&dir, one);
        }
        let other = stored("b", "/other", 1);
        write_pair(&dir, "b", &other, b"x").unwrap();
        archive.add(&dir, other);
        let ids: Vec<String> = archive.list().into_iter().map(|info| info.id).collect();
        assert_eq!(ids.len(), ARCHIVE_KEEP + 1);
        assert_eq!(ids[0], "b");
        assert!(!ids.contains(&"a0".to_string()) && !ids.contains(&"a1".to_string()));
        assert!(!dir.join("a0.json").exists() && !dir.join("a1.bin").exists());
        // 重新读出来一样
        let again = Archive::new(dir);
        assert_eq!(again.list().len(), ARCHIVE_KEEP + 1);
    }

    #[test]
    fn 意外退出时在跑的_下次启动补成归档_接过来的接着记() {
        let temp = TempDir::new();
        let dir = temp.0.clone();
        let live_dir = Archive::live_dir(&dir);
        let live = |created, program: &str| Live {
            created,
            key: "/repo".into(),
            cwd: "/repo".into(),
            title: "✳ 评审".into(),
            program: program.into(),
            resume: Some("01a23958-b516-7df2-90d1-49fe1dbefabc".into()),
            ..Default::default()
        };
        write_pair(&live_dir, "t1", &live(10, "claude"), b"screen").unwrap();
        write_pair(&live_dir, "t2", &live(20, "codex"), b"two").unwrap();
        // 什么都没做过的不留
        write_pair(&live_dir, "t3", &live(30, ""), b"").unwrap();
        let archive = Archive::new(dir.clone());
        archive.recover(
            &[("t2".to_string(), 20)],
            |_| false,
            |term, created| match (term, created) {
                ("t1", 10) => Named {
                    name: "评审".to_string(),
                    ..Default::default()
                },
                _ => Default::default(),
            },
            &[],
        );
        let list = archive.list();
        assert_eq!(list.len(), 1);
        let info = &list[0];
        assert_eq!(
            (info.term.as_str(), info.reason, info.program.as_str()),
            ("t1", ArchiveReason::Lost, "claude")
        );
        assert_eq!(info.title, "✳ 评审");
        assert_eq!(info.name, "评审", "名字照会话起的");
        assert_eq!(archive.screen(&info.id).unwrap().1, b"screen");
        assert!(!live_dir.join("t1.json").exists() && !live_dir.join("t3.json").exists());
        // 接过来的还在记
        assert!(live_dir.join("t2.json").exists());
        assert_eq!(archive.state.locked().live["t2"].program, "codex");
    }

    #[test]
    fn 意外退出时在跑的按休眠放回_干活的时刻照记下的() {
        let temp = TempDir::new();
        let live_dir = Archive::live_dir(&temp.0);
        let live = |work: Option<Moment>| Live {
            created: 10,
            program: "claude".into(),
            resume: Some("01a23958-b516-7df2-90d1-49fe1dbefabc".into()),
            entered: true,
            running: true,
            work,
            ..Default::default()
        };
        let worked = Moment::from_unix_ms(1_700_000_000_123);
        write_pair(&live_dir, "t1", &live(Some(worked)), b"done").unwrap();
        let never = Moment::from_unix_ms(0);
        write_pair(&live_dir, "t2", &live(Some(never)), b"fresh").unwrap();
        write_pair(&live_dir, "t3", &live(None), b"old").unwrap();
        let found = std::cell::RefCell::new(HashMap::new());
        Archive::new(temp.0.clone()).recover(
            &[],
            |one| {
                found.borrow_mut().insert(one.term, one.work);
                true
            },
            |_, _| Default::default(),
            &[],
        );
        let found = found.into_inner();
        assert_eq!(found["t1"], Some(worked));
        assert_eq!(found["t2"], None, "没干过的还是没干过");
        assert!(found["t3"] > Some(worked), "更早的程序没记：画面存下的时候");
    }

    #[test]
    fn 补存时读不了的留着下次再补_记录坏了的照画面归档() {
        let temp = TempDir::new();
        let dir = temp.0.clone();
        let live_dir = Archive::live_dir(&dir);
        let live = Live {
            created: 10,
            program: "claude".into(),
            entered: true,
            ..Default::default()
        };
        // 画面读不了（这里是个目录）
        write_pair(&live_dir, "t4", &live, b"").unwrap();
        std::fs::remove_file(live_dir.join("t4.bin")).unwrap();
        std::fs::create_dir(live_dir.join("t4.bin")).unwrap();
        // 记录坏了，画面还在
        std::fs::write(live_dir.join("t5.json"), b"{broken").unwrap();
        std::fs::write(live_dir.join("t5.bin"), b"last screen").unwrap();
        let archive = Archive::new(dir.clone());
        archive.recover(&[], |_| false, |_, _| Default::default(), &[]);
        assert!(live_dir.join("t4.json").exists(), "读不了的留着");
        let list = archive.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].term, "t5");
        assert_eq!(archive.screen(&list[0].id).unwrap().1, b"last screen");
        assert!(!live_dir.join("t5.json").exists());
    }

    #[test]
    fn 程序_会话号_在不在跑变了_画面没变也写盘() {
        let changed = Some(Moment::now());
        let mut live = Live {
            program: "opencode".into(),
            running: true,
            ..Default::default()
        };
        assert!(live.needs_write(changed), "没写过");
        live.saved = Some(changed);
        live.written = Some(live.identity());
        assert!(!live.needs_write(changed));
        live.resume = Some("ses_abc".into());
        assert!(live.needs_write(changed), "认出了会话号");
        live.written = Some(live.identity());
        live.running = false;
        assert!(live.needs_write(changed), "程序退出了");
    }

    #[test]
    fn 继续的归档_接上了或跑稳了才删_没接上的留着() {
        let temp = TempDir::new();
        let dir = temp.0.clone();
        let archive = Archive::new(dir.clone());
        let id = "49fe8e84-b38b-4794-9ba4-5e4da514d632";
        let other = "1c2d3e4f-b38b-4794-9ba4-5e4da514d632";
        for name in [
            "matched",
            "steady",
            "unverified",
            "gone",
            "exited",
            "failed",
            "wrong",
            "elsewhere",
        ] {
            let mut one = stored(name, "/repo", 1);
            one.info.resume = Some(id.into());
            one.info.program = "claude".into();
            write_pair(&dir, name, &one, b"x").unwrap();
            archive.add(&dir, one);
        }
        let long_ago = |secs| {
            Instant::now()
                .checked_sub(Duration::from_secs(secs))
                .unwrap()
        };
        {
            let mut state = archive.state.locked();
            let mut pending = |archive: &str, term: &str, at, running| {
                state.pending.push(Pending {
                    archive: archive.into(),
                    term: term.into(),
                    created: 10,
                    at,
                    running,
                })
            };
            // 认出的会话号对得上；程序跑稳了、会话号还没认出来；刚跑起来；终端结束了；程序起来又
            // 退出了；没起来、等人重新启动；认出的是另一个会话；跑着的是别的程序
            pending("matched", "t1", Instant::now(), None);
            pending("steady", "t2", long_ago(20), Some(long_ago(11)));
            pending("unverified", "t7", long_ago(5), None);
            pending("gone", "t3", long_ago(61), None);
            pending("exited", "t4", long_ago(61), None);
            pending("failed", "t8", long_ago(61), None);
            pending("wrong", "t5", long_ago(20), None);
            pending("elsewhere", "t6", long_ago(20), None);
            let live = |program: &str, resume: Option<&str>, running| Live {
                created: 10,
                program: program.into(),
                resume: resume.map(str::to_string),
                running,
                ..Default::default()
            };
            state
                .live
                .insert("t1".into(), live("claude", Some(id), true));
            state.live.insert("t2".into(), live("claude", None, true));
            state.live.insert("t7".into(), live("claude", None, true));
            state.live.insert("t4".into(), live("claude", None, false));
            state.live.insert("t8".into(), live("", None, false));
            state
                .live
                .insert("t5".into(), live("claude", Some(other), true));
            state.live.insert("t6".into(), live("codex", None, true));
        }
        archive.settle(|term| term == "t8");
        let left: Vec<String> = archive.list().into_iter().map(|info| info.id).collect();
        assert_eq!(
            left,
            [
                "unverified",
                "gone",
                "exited",
                "failed",
                "wrong",
                "elsewhere"
            ]
        );
        // 刚跑起来的、等人重新启动的接着等；跑着别的程序的等到超时
        let pending: Vec<String> = (archive.state.locked().pending.iter())
            .map(|pending| pending.archive.clone())
            .collect();
        assert_eq!(pending, ["unverified", "failed", "elsewhere"]);
        assert!(!dir.join("matched.json").exists());
        assert!(!dir.join("steady.json").exists());
    }

    #[test]
    fn 继续以后换了程序_接着等_接上了照样删() {
        use crate::term::tests::{fake_registry, mailbox};
        let temp = TempDir::new();
        let archive = Archive::new(temp.0.clone());
        let id = "49fe8e84-b38b-4794-9ba4-5e4da514d632";
        let (registry, fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        let params = fr_core::protocol::TermOpen {
            key: "/repo".into(),
            cwd: "/repo".into(),
            cols: 20,
            rows: 4,
            ..Default::default()
        };
        let caller = crate::term::Caller {
            conn: 1,
            request: 1,
        };
        registry.open(&params, Vec::new(), caller, &out).unwrap();
        inbox.opened();
        let session = (fakes.locked()[0].session.locked().clone()).unwrap();
        for name in ["on", "off"] {
            let mut one = stored(name, "/repo", 1);
            one.info.resume = Some(id.into());
            one.info.program = "claude".into();
            write_pair(&temp.0, name, &one, b"x").unwrap();
            archive.add(&temp.0, one);
            archive.continue_from(&session, name);
        }
        let waits = |archive: &Archive| -> Vec<String> {
            let state = archive.state.locked();
            state
                .pending
                .iter()
                .map(|one| one.archive.clone())
                .collect()
        };
        // 换了程序：两条都还等着
        let archive = Archive::new(temp.0.clone());
        assert_eq!(waits(&archive), ["off", "on"]);
        {
            // 一条的终端没了、等到时了；另一条接上了
            let mut state = archive.state.locked();
            for one in &mut state.pending {
                if one.archive == "off" {
                    one.term = "t99".into();
                    one.at = Instant::now().checked_sub(CONTINUE_WAIT).unwrap();
                }
            }
            let live = Live {
                created: session.created_at(),
                program: "claude".into(),
                resume: Some(id.into()),
                running: true,
                ..Default::default()
            };
            state.live.insert(session.id.clone(), live);
        }
        archive.settle(|_| false);
        // 没接上的留着，不再等：再换一次程序也不等
        let archive = Archive::new(temp.0.clone());
        let left: Vec<String> = archive.list().into_iter().map(|info| info.id).collect();
        assert_eq!((left, waits(&archive)), (vec!["off".to_string()], vec![]));
    }

    #[test]
    fn 归档休眠的终端_程序和会话号照恢复计划() {
        use crate::term::tests::{fake_registry, mailbox};
        let temp = TempDir::new();
        let archive = Archive::new(temp.0.clone());
        let (registry, fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        let params = fr_core::protocol::TermOpen {
            key: "/repo".into(),
            cwd: "/repo".into(),
            cols: 20,
            rows: 4,
            ..Default::default()
        };
        let caller = crate::term::Caller {
            conn: 1,
            request: 1,
        };
        registry.open(&params, Vec::new(), caller, &out).unwrap();
        inbox.opened();
        let live = (fakes.locked()[0].session.locked().clone()).unwrap();
        let id = "49fe8e84-b38b-4794-9ba4-5e4da514d632";
        let plan = crate::term::Plan {
            program: "claude".into(),
            resume: id.into(),
            command: format!("CLAUDE_CONFIG_DIR=~/.claude-b claude --resume {id}"),
            mode: String::new(),
            cwd: None,
            used: serde_json::from_str(r#"{"dirs":{"CLAUDE_CONFIG_DIR":"~/.claude-b"}}"#).unwrap(),
            title: String::new(),
            linked: false,
            reason: fr_core::protocol::SleepReason::Restart,
            freed: None,
            at: 1,
        };
        let dormant = (registry)
            .put_to_sleep(&live, plan, crate::term::Sleep::Gone)
            .unwrap();
        let info = (archive
            .save(&dormant, ArchiveReason::Manual, "", true, &[])
            .unwrap())
        .unwrap();
        assert_eq!(
            (info.program.as_str(), info.resume.as_deref()),
            ("claude", Some(id))
        );
        // 用着哪个账号也照恢复计划
        assert_eq!(
            info.start.unwrap().command,
            "CLAUDE_CONFIG_DIR=~/.claude-b claude"
        );
    }

    #[test]
    fn 归档前再记一次连着的对话_换了程序的不带上一个的目录() {
        use crate::term::tests::fake_registry;
        let temp = TempDir::new();
        let archive = Archive::new(temp.0.clone());
        let (registry, fakes) = fake_registry();
        let session = opened(&fakes, &registry, None);
        let linked = |program, id: &str, mode: Option<&str>| {
            Some(Linked {
                program,
                conversation: id.into(),
                mode: mode.map(str::to_string),
                title: format!("{id} 的标题"),
            })
        };
        let mode = |archive: &Archive| archive.state.locked().live[&session.id].mode.clone();
        // 还没轮到看它（隔 10 秒看一次）
        archive.note_talk(&session, linked("pi", "s1", Some("supervised")));
        let resume = |archive: &Archive| {
            let state = archive.state.locked();
            let live = &state.live[&session.id];
            assert_eq!(live.created, session.created_at());
            (live.program.clone(), live.resume.clone(), live.dir.clone())
        };
        assert_eq!(resume(&archive), ("pi".into(), Some("s1".into()), None));
        assert!(archive.agent_state(&session).0, "马上就能休眠");

        let dir = Some("/repo/web".to_string());
        (archive.state.locked().live.get_mut(&session.id).unwrap()).dir = dir.clone();
        archive.note_talk(&session, linked("pi", "s2", None));
        assert_eq!(resume(&archive), ("pi".into(), Some("s2".into()), dir));
        assert_eq!(mode(&archive), "supervised", "这一会儿看不到的照上一次的");
        archive.note_talk(&session, linked("codex", "s3", None));
        assert_eq!(resume(&archive), ("codex".into(), Some("s3".into()), None));
        assert_eq!(mode(&archive), "", "换了程序的不带上一个的");
        archive.note_talk(&session, linked("codex", "s3", Some("plan")));
        // 没连着对话的不动
        archive.note_talk(&session, None);

        let info = archive.save(&session, ArchiveReason::Manual, "", true, &[]);
        let info = info.unwrap().unwrap();
        assert_eq!(
            (
                info.program.as_str(),
                info.resume.as_deref(),
                info.mode.as_str()
            ),
            ("codex", Some("s3"), "plan")
        );
        assert_eq!(info.title, "s3 的标题", "窗口标题里没有会话名");
    }

    #[test]
    fn 正在认会话号时归档_关掉的_不再写回在跑的记录() {
        let temp = TempDir::new();
        let archive = Archive::new(temp.0.clone());
        let (registry, fakes) = crate::term::tests::fake_registry();
        let kept = || {
            let files = std::fs::read_dir(Archive::live_dir(&temp.0));
            files.map_or(0, |files| files.count())
        };
        let look = |session: &Arc<Session>, meanwhile: &dyn Fn()| {
            let talk = |_: &str| {
                meanwhile();
                None
            };
            archive.tick(vec![session.clone()], |_| false, talk, true);
        };
        let session = opened(&fakes, &registry, None);
        session.output(b"hello");
        look(&session, &|| {});
        assert!(kept() > 0);
        let filed = || {
            let info = archive.save(&session, ArchiveReason::Manual, "", true, &[]);
            assert!(info.unwrap().is_some());
        };
        session.output(b" again");
        look(&session, &filed);
        assert_eq!(kept(), 0);
        assert!(archive.state.locked().live.is_empty());

        let session = opened(&fakes, &registry, None);
        session.output(b"hello");
        look(&session, &|| {
            registry.close(&session.id);
        });
        assert_eq!(kept(), 0);
        assert!(archive.state.locked().live.is_empty());
    }

    #[test]
    fn 列表里的最后一行_ai_程序的取最后一条回复_别的取最后一行() {
        use crate::term::tests::fake_registry;
        let temp = TempDir::new();
        let archive = Archive::new(temp.0.clone());
        let (registry, fakes) = fake_registry();
        let rule = "─".repeat(30);
        let screen = format!("● 改完了\r\n{rule}\r\n❯ \r\n{rule}\r\n  ⏵⏵ auto mode on\x1b[3;3H");
        let saved = |program: &str| {
            saved_screen(&archive, (&registry, &fakes), None, program, &screen).last
        };
        assert_eq!(saved("claude"), "改完了");
        assert_eq!(saved(""), "⏵⏵ auto mode on");
    }

    /// 开一个 40×8 的终端（从预设 `start` 开的）。
    fn opened(
        fakes: &Mutex<Vec<Arc<crate::term::tests::Fake>>>,
        registry: &crate::term::Registry,
        start: Option<fr_core::protocol::SessionStart>,
    ) -> Arc<Session> {
        let (out, mut inbox) = crate::term::tests::mailbox();
        // 名字不同：同名的会接回已有的那个
        let params = fr_core::protocol::TermOpen {
            key: format!("/repo\x1f{}", fakes.locked().len() + 1),
            cwd: "/repo".into(),
            cols: 40,
            rows: 8,
            start,
            ..Default::default()
        };
        let caller = crate::term::Caller {
            conn: 1,
            request: 1,
        };
        registry.open(&params, Vec::new(), caller, &out).unwrap();
        inbox.opened();
        (fakes.locked().last().unwrap().session.locked().clone()).unwrap()
    }

    /// 开一个终端，画上 `screen`，在跑记录记着程序 `program`（空的不记）和会话号，归档。
    fn saved_screen(
        archive: &Archive,
        (registry, fakes): (
            &crate::term::Registry,
            &Mutex<Vec<Arc<crate::term::tests::Fake>>>,
        ),
        start: Option<fr_core::protocol::SessionStart>,
        program: &str,
        screen: &str,
    ) -> Archived {
        let live = opened(fakes, registry, start);
        live.output(screen.as_bytes());
        if !program.is_empty() {
            archive.state.locked().live.insert(
                live.id.clone(),
                Live {
                    created: live.created_at(),
                    program: program.into(),
                    resume: Some("49fe8e84-b38b-4794-9ba4-5e4da514d632".into()),
                    ..Default::default()
                },
            );
        }
        let info = archive.save(&live, ArchiveReason::Manual, "", true, &[]);
        info.unwrap().unwrap()
    }

    #[test]
    fn 记下开它的预设和画面在不在备用屏_读回来时照画面补() {
        use crate::term::tests::fake_registry;
        let temp = TempDir::new();
        let archive = Archive::new(temp.0.clone());
        let (registry, fakes) = fake_registry();
        let start = fr_core::protocol::SessionStart {
            name: "Claude B".into(),
            command: "KUAI_PROGRAM=claude claude-b".into(),
            ..Default::default()
        };
        let full = saved_screen(
            &archive,
            (&registry, &fakes),
            Some(start.clone()),
            "claude",
            "\x1b[?1049h\x1b[Hfull",
        );
        assert_eq!(full.start, Some(start));
        assert!(full.full_screen && full.transcript(false).is_some());
        let main = saved_screen(&archive, (&registry, &fakes), None, "codex", "1\r\n2");
        assert!(!main.full_screen);

        // 以前存的没记：读回来时照画面补上
        let path = temp.0.join(format!("{}.json", full.id));
        let mut stored: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        stored.as_object_mut().unwrap().remove("full_screen");
        std::fs::write(&path, stored.to_string()).unwrap();
        let list = Archive::new(temp.0.clone()).list();
        let shown = |id: &str| list.iter().find(|info| info.id == id).unwrap().full_screen;
        assert!(shown(&full.id));
        assert!(!shown(&main.id));
    }

    #[test]
    fn 删除和改名() {
        let temp = TempDir::new();
        let dir = temp.0.clone();
        let archive = Archive::new(dir.clone());
        let one = stored("a", "/repo", 1);
        write_pair(&dir, "a", &one, b"x").unwrap();
        archive.add(&dir, one);
        archive.rename("a", " 评审 ").unwrap();
        assert_eq!(Archive::new(dir.clone()).list()[0].name, "评审");
        archive.delete("a").unwrap();
        assert!(archive.list().is_empty() && !dir.join("a.bin").exists());
        assert!(archive.delete("a").is_err());
    }

    fn others<'a>(
        taken: &'a HashSet<String>,
        retired: &'a HashMap<String, SystemTime>,
    ) -> Others<'a> {
        Others {
            taken,
            elsewhere: &[],
            retired,
        }
    }

    #[test]
    fn 认终端里的_codex_写的会话记录() {
        let temp = TempDir::new();
        let home = temp.0.as_path();
        let day = home.join("sessions").join("2026").join("12").join("03");
        std::fs::create_dir_all(&day).unwrap();
        let write = |name: &str, id: &str, cwd: &str| {
            let meta = json!({"type": "session_meta", "payload": {"id": id, "cwd": cwd}});
            std::fs::write(day.join(name), format!("{meta}\n{{}}\n")).unwrap();
        };
        let (mine, other, taken) = (
            "01a23958-b516-7df2-90d1-49fe1dbefabc",
            "02a23958-b516-7df2-90d1-49fe1dbefabc",
            "03a23958-b516-7df2-90d1-49fe1dbefabc",
        );
        write("rollout-2026-12-03T08-40-46-a.jsonl", mine, "/repo");
        write("rollout-2026-12-03T08-41-00-b.jsonl", other, "/elsewhere");
        let since = SystemTime::now();
        let (none, gone) = (HashSet::new(), HashMap::new());
        let scan = &mut CodexScan::default();
        assert_eq!(
            codex_session(home, "/repo", since, &others(&none, &gone), scan).as_deref(),
            Some(mine)
        );
        // 别的终端认了的不要
        write("rollout-2026-12-03T08-42-00-c.jsonl", taken, "/repo");
        let claimed: HashSet<String> = [taken.to_string()].into();
        let found = codex_session(home, "/repo", since, &others(&claimed, &gone), scan);
        assert_eq!(found.as_deref(), Some(mine));
        // 第一次看到它以前很久就不写了的不算
        let later = SystemTime::now() + Duration::from_secs(600);
        assert_eq!(
            codex_session(home, "/repo", later, &others(&none, &gone), scan),
            None
        );
    }

    #[test]
    fn codex_只认终端里的主会话_最近写看末尾记录的时间() {
        let temp = TempDir::new();
        let home = temp.0.as_path();
        let day = home.join("sessions").join("2026").join("12").join("09");
        std::fs::create_dir_all(&day).unwrap();
        let now = SystemTime::now();
        let secs = |at: SystemTime| at.duration_since(UNIX_EPOCH).unwrap().as_secs();
        let stamp = |at: SystemTime| {
            let secs = secs(at);
            let wall = fr_core::schedule::Wall::from_minutes((secs / 60) as i64);
            format!(
                "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.123Z",
                wall.year,
                wall.month,
                wall.day,
                wall.hour,
                wall.minute,
                secs % 60
            )
        };
        // 照 Codex 0.174 写：修改时间停在建文件的时候，记录里的时间是写的时候
        let write = |name: &str, payload: serde_json::Value, last: SystemTime, born: SystemTime| {
            let path = day.join(name);
            let meta =
                json!({"type": "session_meta", "timestamp": stamp(born), "payload": payload});
            let item = json!({"type": "event_msg", "timestamp": stamp(last), "payload": {}});
            // 最后一行写到一半
            std::fs::write(&path, format!("{meta}\n{item}\n{{\"type\":\"resp")).unwrap();
            let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
            file.set_modified(born).unwrap();
        };
        let ago = |s: u64| now - Duration::from_secs(s);
        let main = "01a25b59-0227-7fa2-b7e3-aaee7fe5204b";
        let guardian = "01a25b59-2200-7601-9212-25ec0523df0c";
        write(
            &format!("rollout-2026-12-09T23-08-10-{main}.jsonl"),
            json!({"id": main, "cwd": "/repo", "source": "cli", "thread_source": "user"}),
            ago(10),
            ago(3600),
        );
        // 审核子线程晚建、最后写得也晚：不认
        write(
            &format!("rollout-2026-12-09T23-08-18-{guardian}.jsonl"),
            json!({"id": guardian, "session_id": main, "parent_thread_id": main, "cwd": "/repo",
                   "source": {"subagent": {"other": "guardian"}}, "thread_source": "guardian_review"}),
            ago(5),
            ago(600),
        );
        // codex exec、对话会话的也不认
        write(
            "rollout-2026-12-09T23-09-00-exec.jsonl",
            json!({"id": "01a25b59-3300-7601-9212-25ec0523df0c", "cwd": "/repo", "source": "exec"}),
            ago(3),
            ago(3),
        );
        write(
            "rollout-2026-12-09T23-09-30-chat.jsonl",
            json!({"id": "01a25b59-4400-7601-9212-25ec0523df0c", "cwd": "/repo", "source": "vscode"}),
            ago(2),
            ago(2),
        );
        let (none, gone) = (HashSet::new(), HashMap::new());
        let scan = &mut CodexScan::default();
        let found = codex_session(home, "/repo", ago(30), &others(&none, &gone), scan);
        assert_eq!(
            found.as_deref(),
            Some(main),
            "修改时间旧，末尾的记录是新写的"
        );
        // 很久没写的不算，哪怕修改时间新
        let quiet = "02a25b59-0227-7fa2-b7e3-aaee7fe5204b";
        write(
            "rollout-2026-12-09T23-10-00-quiet.jsonl",
            json!({"id": quiet, "cwd": "/elsewhere", "source": "cli"}),
            ago(7200),
            now,
        );
        assert_eq!(
            codex_session(home, "/elsewhere", ago(30), &others(&none, &gone), scan),
            None
        );
        // 接着写了（继续对话）：记的大小变了，重读末尾
        write(
            "rollout-2026-12-09T23-10-00-quiet.jsonl",
            json!({"id": quiet, "cwd": "/elsewhere", "source": "cli", "x": "长一点"}),
            ago(1),
            ago(7200),
        );
        assert_eq!(
            codex_session(home, "/elsewhere", ago(30), &others(&none, &gone), scan).as_deref(),
            Some(quiet)
        );
        // 归档里存成了子线程的号：启动时换成主会话
        let temp_archive = TempDir::new();
        let dir = temp_archive.0.clone();
        let archive = Archive::new(dir.clone());
        let mut wrong = stored("1-t22", "/repo", 1);
        wrong.info.program = "codex".into();
        wrong.info.resume = Some(guardian.into());
        let mut right = stored("2-t23", "/repo", 2);
        right.info.program = "codex".into();
        right.info.resume = Some(main.into());
        for one in [wrong, right] {
            write_pair(&dir, &one.info.id, &one, b"x").unwrap();
            archive.add(&dir, one);
        }
        archive.repair_codex(home);
        let resumes: Vec<Option<String>> =
            archive.list().into_iter().map(|info| info.resume).collect();
        assert_eq!(resumes, [Some(main.to_string()), Some(main.to_string())]);
        assert_eq!(
            Archive::new(dir).list()[0].resume.as_deref(),
            Some(main),
            "改写了文件"
        );
        // 第一行还没写完的这一轮不认、不记着
        std::fs::write(
            day.join("rollout-2026-12-09T23-11-00-new.jsonl"),
            "{\"type\":\"sess",
        )
        .unwrap();
        assert!(codex_head(&day.join("rollout-2026-12-09T23-11-00-new.jsonl")).is_none());
    }

    #[test]
    fn 不在跑了的终端认过的记录_没人接着写就不再分给别人() {
        let temp = TempDir::new();
        let home = temp.0.as_path();
        let day = home.join("sessions").join("2026").join("12").join("10");
        std::fs::create_dir_all(&day).unwrap();
        let now = SystemTime::now();
        // 写入时间直接设：文件系统记的时间比 SystemTime 粗
        let write = |name: &str, id: &str, at: SystemTime| {
            let meta = json!({"type": "session_meta", "payload": {"id": id, "cwd": "/repo"}});
            let path = day.join(name);
            std::fs::write(&path, format!("{meta}\n")).unwrap();
            let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
            file.set_modified(at).unwrap();
        };
        let (mine, ended) = (
            "01a23958-b516-7df2-90d1-49fe1dbefabc",
            "02a23958-b516-7df2-90d1-49fe1dbefabc",
        );
        // 先开的终端自己的记录早些写的；刚结束的定时任务的晚些。记录里没有时间，按修改时间算；
        // 每次都重读（内容不变、大小不变，记着的话读不到新设的修改时间）
        write("rollout-a.jsonl", mine, now - Duration::from_secs(20));
        write("rollout-b.jsonl", ended, now - Duration::from_secs(5));
        let (since, none) = (now - Duration::from_secs(30), HashSet::new());
        let fresh = &mut CodexScan::default();
        let found = codex_session(home, "/repo", since, &others(&none, &HashMap::new()), fresh);
        assert_eq!(found.as_deref(), Some(ended), "不记的话认的是最近写的");
        let retired: HashMap<String, SystemTime> = [(ended.to_string(), now)].into();
        let others = others(&none, &retired);
        let again = || codex_session(home, "/repo", since, &others, &mut CodexScan::default());
        let found = again();
        assert_eq!(found.as_deref(), Some(mine));
        // 退出时最后写的一次还算它的
        write("rollout-b.jsonl", ended, now + Duration::from_secs(5));
        let found = again();
        assert_eq!(found.as_deref(), Some(mine));
        // 过后又有人接着写了（继续对话）：又能认
        write("rollout-b.jsonl", ended, now + Duration::from_secs(60));
        let found = again();
        assert_eq!(found.as_deref(), Some(ended));
    }

    #[test]
    fn 不再记的终端认过的_codex_会话号记进_retired() {
        let mut state = State::default();
        let live = |program: &str, resume: &str| Live {
            program: program.into(),
            resume: Some(resume.into()),
            ..Default::default()
        };
        state.live.insert("t1".into(), live("codex", "a"));
        state.live.insert("t2".into(), live("claude", "b"));
        state.drop_live("t1");
        state.drop_live("t2");
        assert!(state.retired.contains_key("a"));
        assert!(!state.retired.contains_key("b"));
        assert!(state.live.is_empty());
    }

    #[test]
    fn 一轮里先认没认出会话号的_后开的先认() {
        let now = SystemTime::now();
        let live = |resume: Option<&str>, ago: u64| Live {
            resume: resume.map(str::to_string),
            since: Some(now - Duration::from_secs(ago)),
            ..Default::default()
        };
        let (old_claimed, new_open, old_open) =
            (live(Some("x"), 300), live(None, 10), live(None, 100));
        let mut order = [
            ("先开、认出了", claim_order(Some(&old_claimed), now)),
            ("后开、没认出", claim_order(Some(&new_open), now)),
            ("先开、没认出", claim_order(Some(&old_open), now)),
            ("头一回看到", claim_order(None, now)),
        ];
        order.sort_by_key(|(_, key)| *key);
        let names: Vec<&str> = order.iter().map(|(name, _)| *name).collect();
        assert_eq!(
            names,
            ["头一回看到", "后开、没认出", "先开、没认出", "先开、认出了"]
        );
    }

    #[test]
    fn ai_程序的进程名() {
        assert_eq!(agent_of("Claude.exe"), Some(Program::CLAUDE));
        assert_eq!(agent_of("codex"), Some(Program::CODEX));
        assert_eq!(agent_of("pi"), Some(Program::PI));
        assert_eq!(agent_of("node"), None);
    }
}
