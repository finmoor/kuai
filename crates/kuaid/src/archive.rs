//! 归档的会话（什么时候归档见 `fr_core::protocol` 开头「归档」一节）。
//!
//! - 存在 `~/.kuai/archive/`：一条一个 `<编号>.json`（[`Stored`]）和 `<编号>.bin`（还原画面用的输出）。
//! - 在跑的会话每 [`TICK`] 看一次里面的 AI 程序和它的会话号（Claude Code 按登记文件，Codex 按会话
//!   记录，见 [`codex_session`]；OpenCode、Antigravity CLI 见 `resume.rs`），每 [`SAVE_EVERY`] 次把画面
//!   变了的存进 `live/<会话编号>.*`：常驻进程意外退出时来不及归档，下次启动按它补（[`Archive::recover`]）。
//! - 定时任务的终端不归档（任务页自己存画面），也一样认 AI 程序和它的会话号：一次运行结束时记进运行
//!   记录（[`Archive::resume_of`]）。
//! - 有变化推给订阅 `archives` 的客户端（见 `events`）。

use fr_core::i18n::tr;
use fr_core::protocol::ApiError;
use fr_core::tf;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result};
use fr_core::events::Topic;
use fr_core::protocol::{ARCHIVE_KEEP, ArchiveReason, Archived};
use serde::{Deserialize, Serialize};

use crate::conn::Shared;
use crate::events::{Events, Item, Now};
use crate::out::Outbox;
use crate::term::{Procs, Session};

/// 多久看一次在跑的会话
const TICK: Duration = Duration::from_secs(10);
/// 每看这么多次存一次画面（变了的）
const SAVE_EVERY: u64 = 3;
/// 找 Codex 的会话记录时，比第一次看到它早这么久写的也算（看的间隔）
const CODEX_SLACK: Duration = Duration::from_secs(60);
/// Codex 会话记录的第一行最多读这么多
const CODEX_HEAD: usize = 64 * 1024;
/// 不在跑了的会话认过的 Codex 会话号最多记这么多
const RETIRED_KEEP: usize = 256;
/// 不在跑了以后这么久之内写的还算它的（Codex 退出时最后写一次）
const RETIRED_SLACK: Duration = Duration::from_secs(15);

/// 认作 AI 程序的进程名（去掉 `.exe`、小写）。
const AGENTS: [&str; 5] = ["claude", "codex", "opencode", "agy", "gemini"];

/// 盘上的一条。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Stored {
    #[serde(flatten)]
    info: Archived,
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
    #[serde(default)]
    entered: bool,
    /// 第一次看到这个 AI 程序在跑的时候（Codex、OpenCode、Antigravity CLI 找会话号用）
    #[serde(skip)]
    since: Option<SystemTime>,
    /// 认出的 Antigravity CLI 日志
    #[serde(skip)]
    agy: Option<crate::resume::AgyLog>,
    /// 什么时候去问 OpenCode
    #[serde(skip)]
    opencode: crate::resume::OpenCodeAsk,
    /// 上次存画面时屏幕最后一次变的时候
    #[serde(skip)]
    saved: Option<Option<Instant>>,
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
}

impl State {
    /// 不再记这个会话：认过的 Codex 会话号记进 `retired`。
    fn drop_live(&mut self, term: &str) -> Option<Live> {
        let live = self.live.remove(term)?;
        if live.program == "codex"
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
                serde_json::from_str(&text).ok()
            })
            .collect();
        list.sort_by_key(|stored| stored.info.ended);
        Archive {
            dir: Some(dir),
            state: Mutex::new(State {
                list,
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
        let state = self.state.lock().unwrap();
        state
            .list
            .iter()
            .map(|stored| stored.info.clone())
            .collect()
    }

    /// 订阅 `archives`：持着锁登记、推快照，和改动的推送不会交错。
    pub fn join(&self, events: &Events, conn: u64, id: u64, out: &Outbox, since: Option<u64>) {
        let state = self.state.lock().unwrap();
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

    /// 归档这个会话（不结束它）。`force`：没输入过、没跑过 AI 程序的也留（用户点的）。返回存下的；
    /// 不该留的是 None。
    pub fn save(
        &self,
        session: &Session,
        reason: ArchiveReason,
        name: &str,
        force: bool,
    ) -> Result<Option<Archived>> {
        let Some(dir) = &self.dir else {
            return Ok(None);
        };
        let view = session.archive_view();
        let live = {
            let mut state = self.state.lock().unwrap();
            state
                .drop_live(&session.id)
                .filter(|live| live.created == session.created_at())
                .unwrap_or_default()
        };
        let live_dir = Self::live_dir(dir);
        let drop_live = || remove_pair(&live_dir, &session.id);
        if !force && !view.entered && !live.entered && live.program.is_empty() {
            drop_live();
            return Ok(None);
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let info = Archived {
            id: format!("{}-{}", now.as_millis(), session.id),
            term: session.id.clone(),
            key: session.key.clone(),
            cwd: session.cwd.clone(),
            name: name.trim().to_string(),
            title: view.title,
            program: live.program,
            resume: live.resume,
            agent: None,
            created: session.created_at(),
            ended: now.as_secs(),
            reason,
            exit: match reason {
                ArchiveReason::Exited => view.exit.flatten(),
                _ => None,
            },
            cols: view.cols,
            rows: view.rows,
            last: view.last,
            made: session.made(),
        };
        let stored = Stored { info: info.clone() };
        write_pair(dir, &info.id, &stored, &view.dump)?;
        drop_live();
        self.add(dir, stored);
        Ok(Some(info))
    }

    /// 登记一条新存下的，删掉同一个目录里多出来的最旧的，告诉订阅的。
    fn add(&self, dir: &Path, stored: Stored) {
        let mut state = self.state.lock().unwrap();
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

    /// 存下一个对话会话（[`crate::agent::Agents::close`] 给的）：对话记录留在会话自己的目录里，这里
    /// 只记一条，画面是空的。`name` 是客户端起的名字。
    pub fn save_agent(&self, mut info: Archived, name: &str) -> Result<Archived> {
        let dir = self.dir.as_ref().context(tr("当前主机未开启归档"))?;
        info.name = name.trim().to_string();
        let stored = Stored { info: info.clone() };
        write_pair(dir, &info.id, &stored, &[])?;
        self.add(dir, stored);
        Ok(info)
    }

    /// 一条对话会话的归档（恢复用）。
    pub fn agent_entry(&self, id: &str) -> Result<Archived> {
        let state = self.state.lock().unwrap();
        state
            .list
            .iter()
            .find(|stored| stored.info.id == id && stored.info.agent.is_some())
            .map(|stored| stored.info.clone())
            .ok_or_else(|| ApiError::not_found(tr("未找到归档")))
    }

    /// 对话会话恢复了：去掉这条归档，对话记录不删（会话接着用）。
    pub fn forget_agent(&self, id: &str) {
        let Some(dir) = &self.dir else {
            return;
        };
        let mut state = self.state.lock().unwrap();
        state.list.retain(|stored| stored.info.id != id);
        remove_pair(dir, id);
        self.notify(&state);
    }

    /// 在跑的会话不用再记了（`session.close` 结束的）。
    pub fn forget_live(&self, term: &str) {
        let Some(dir) = &self.dir else {
            return;
        };
        self.state.lock().unwrap().drop_live(term);
        remove_pair(&Self::live_dir(dir), term);
    }

    /// 删掉一条，返回删掉的。
    pub fn delete(&self, id: &str) -> Result<Archived> {
        let Some(dir) = &self.dir else {
            return Err(ApiError::not_found(tr("未找到归档")));
        };
        let mut state = self.state.lock().unwrap();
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
        let mut state = self.state.lock().unwrap();
        let stored = state
            .list
            .iter_mut()
            .find(|stored| stored.info.id == id)
            .ok_or_else(|| ApiError::not_found(tr("未找到归档")))?;
        stored.info.name = name.trim().to_string();
        let text = serde_json::to_string_pretty(stored)?;
        write_atomic(&dir.join(format!("{id}.json")), text.as_bytes())?;
        self.notify(&state);
        Ok(())
    }

    /// 一条归档和它存下的画面。
    pub fn screen(&self, id: &str) -> Result<(Archived, Vec<u8>)> {
        let dir = self
            .dir
            .as_ref()
            .ok_or_else(|| ApiError::not_found(tr("未找到归档")))?;
        let info = self
            .state
            .lock()
            .unwrap()
            .list
            .iter()
            .find(|stored| stored.info.id == id)
            .map(|stored| stored.info.clone())
            .ok_or_else(|| ApiError::not_found(tr("未找到归档")))?;
        let dump = std::fs::read(dir.join(format!("{id}.bin"))).unwrap_or_default();
        Ok((info, dump))
    }

    /// 启动时：上次在跑、这次接过来了的（`adopted`：会话编号和开出来的时刻）接着记；没接过来的
    /// （常驻进程意外退出了）按最后存下的归档。
    pub fn recover(&self, adopted: &[(String, u64)]) {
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
            let live: Option<Live> = std::fs::read_to_string(&path)
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok());
            let Some(live) = live else {
                remove_pair(&live_dir, &term);
                continue;
            };
            if adopted.contains(&(term.clone(), live.created)) {
                self.state.lock().unwrap().live.insert(term, live);
                continue;
            }
            if !live.entered && live.program.is_empty() {
                remove_pair(&live_dir, &term);
                continue;
            }
            let bin = live_dir.join(format!("{term}.bin"));
            let ended = std::fs::metadata(&bin)
                .or_else(|_| std::fs::metadata(&path))
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
                .unwrap_or_default();
            let info = Archived {
                id: format!("{}-{term}", ended.as_millis()),
                term: term.clone(),
                key: live.key,
                cwd: live.cwd,
                name: String::new(),
                title: live.title,
                program: live.program,
                resume: live.resume,
                agent: None,
                created: live.created,
                ended: ended.as_secs(),
                reason: ArchiveReason::Lost,
                exit: None,
                cols: live.cols,
                rows: live.rows,
                last: live.last,
                made: None,
            };
            let dump = std::fs::read(&bin).unwrap_or_default();
            let stored = Stored { info };
            match write_pair(dir, &stored.info.id, &stored, &dump) {
                Ok(()) => {
                    remove_pair(&live_dir, &term);
                    self.add(dir, stored);
                }
                Err(err) => crate::daemon::log(&format!("无法补存终端 {term} 的归档：{err:#}")),
            }
        }
    }

    /// 看一次在跑的会话：认 AI 程序和它的会话号，`save` 时把画面变了的存下来。`task`：定时任务的
    /// 终端，只认不存（不归档）。
    fn tick(&self, mut sessions: Vec<Arc<Session>>, task: impl Fn(&Session) -> bool, save: bool) {
        let Some(dir) = &self.dir else {
            return;
        };
        let procs = Procs::take();
        // 还没认出会话号的先认、后开的先认：Codex 按目录和最近写的找，同一个目录里先开的终端会把
        // 后开的那个刚写的记录认走
        {
            let state = self.state.lock().unwrap();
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
                let state = self.state.lock().unwrap();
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
            // 换了程序：上一个的会话号接不上这一个
            if let Some(agent) = agent
                && live.program != agent
            {
                live = Live {
                    program: agent.to_string(),
                    resume: None,
                    since: None,
                    agy: None,
                    opencode: Default::default(),
                    ..live
                };
            }
            let since = *live.since.get_or_insert_with(SystemTime::now);
            let shell = session.shell_pid();
            match (agent, shell) {
                (Some("claude"), Some(shell)) => {
                    let found = crate::claude_code::find(&crate::claude_code::claude_dir(), shell);
                    if let Some((_, _, registered)) = found
                        && fr_core::claude_code::valid_session(&registered.session)
                    {
                        live.resume = Some(registered.session);
                    }
                }
                (Some("codex"), _) => {
                    let taken = self.taken("codex", &session.id);
                    let retired = self.state.lock().unwrap().retired.clone();
                    let home = codex_home();
                    if let Some(id) = codex_session(&home, &session.cwd, since, &taken, &retired) {
                        live.resume = Some(id);
                    }
                }
                (Some("agy"), Some(shell)) => {
                    let dir = crate::resume::agy_dir();
                    if let Some(id) =
                        crate::resume::agy_session(&dir, &procs, shell, &mut live.agy, since)
                    {
                        live.resume = Some(id);
                    }
                }
                (Some("opencode"), Some(shell)) => {
                    let title = session.title();
                    let title = crate::resume::opencode_title(&title);
                    if live.opencode.due(title) {
                        let taken = self.taken("opencode", &session.id);
                        let found = crate::resume::opencode_session(
                            &procs,
                            shell,
                            &session.cwd,
                            title,
                            since,
                            &taken,
                        );
                        live.opencode.asked(found.is_some());
                        if let Some(id) = found {
                            live.resume = Some(id);
                        }
                    }
                }
                _ => {}
            }
            let changed = session.changed_at();
            if save && live.saved != Some(changed) {
                let view = session.archive_view();
                live.title = view.title;
                live.last = view.last;
                live.cols = view.cols;
                live.rows = view.rows;
                live.entered |= view.entered;
                match write_pair(&Self::live_dir(dir), &session.id, &live, &view.dump) {
                    Ok(()) => live.saved = Some(changed),
                    Err(err) => crate::daemon::log(&format!("无法存下终端画面：{err:#}")),
                }
            }
            self.state
                .lock()
                .unwrap()
                .live
                .insert(session.id.clone(), live);
        }
        // 已经不在了、没归档的（定时任务的终端）：忘掉
        let mut state = self.state.lock().unwrap();
        let gone: Vec<String> = (state.live.keys())
            .filter(|term| !seen.contains(*term))
            .cloned()
            .collect();
        for term in gone {
            state.drop_live(&term);
        }
    }

    /// 认出的 AI 程序（`claude` 这样）和它的会话号；没认出程序是 None。定时任务结束一次运行时记下。
    pub fn resume_of(&self, session: &Session) -> Option<(String, Option<String>)> {
        let state = self.state.lock().unwrap();
        let live = (state.live.get(&session.id))
            .filter(|live| live.created == session.created_at() && !live.program.is_empty())?;
        Some((live.program.clone(), live.resume.clone()))
    }

    /// 别的在跑的会话已经认了的 `program`（`codex` 这样）的会话号。
    fn taken(&self, program: &str, term: &str) -> HashSet<String> {
        let state = self.state.lock().unwrap();
        state
            .live
            .iter()
            .filter(|(other, live)| *other != term && live.program == program)
            .filter_map(|(_, live)| live.resume.clone())
            .collect()
    }

    /// 常驻进程要停了：还在跑的都归档（之后结束时不再归档）。
    pub fn stop_all(&self, shared: &Shared) {
        for session in shared.terms.all() {
            if !session.is_alive() || session.discarded() || shared.tasks.owns(&session) {
                continue;
            }
            if let Err(err) = self.save(&session, ArchiveReason::Stopped, "", false) {
                crate::daemon::log(&format!("无法归档终端 {}：{err:#}", session.id));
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
        let _ = std::thread::Builder::new()
            .name("kuaid-archive".into())
            .spawn(move || {
                let mut round = 0u64;
                loop {
                    std::thread::sleep(TICK);
                    let Some(shared) = weak.upgrade() else {
                        return;
                    };
                    round += 1;
                    shared.archive.tick(
                        shared.terms.all(),
                        |session| shared.tasks.owns(session),
                        round.is_multiple_of(SAVE_EVERY),
                    );
                }
            });
    }

    /// 程序结束时（[`crate::term::Registry::on_end`]）：不是定时任务的就归档。返回归档了没有。
    pub fn ended(shared: &Shared, session: &Session) -> bool {
        if shared.tasks.owns(session) {
            return false;
        }
        match shared
            .archive
            .save(session, ArchiveReason::Exited, "", false)
        {
            Ok(saved) => saved.is_some(),
            Err(err) => {
                crate::daemon::log(&format!("无法归档终端 {}：{err:#}", session.id));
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

/// 进程名是哪个 AI 程序；不是的是 None。
pub(crate) fn agent_of(name: &str) -> Option<&'static str> {
    let name = name.trim().to_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    AGENTS.into_iter().find(|agent| *agent == name)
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

/// Codex 的目录：环境变量 `CODEX_HOME`，没有就是主目录下的 `.codex`。
fn codex_home() -> PathBuf {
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

/// 终端里的 Codex 在写哪份会话记录，返回会话号。记录在 `sessions/年/月/日/rollout-*.jsonl`，第一行
/// `session_meta` 写着会话号和目录；Codex 不按进程登记，只能按「目录是 `cwd`、`since`（第一次看到
/// 它在跑）以后还写过、别的终端没认」找，取最近写的。`retired` 里的（不在跑了的终端认过的）在那以后
/// 又写过才算。同一个目录里同时开两个 Codex 时仍可能认错。
fn codex_session(
    home: &Path,
    cwd: &str,
    since: SystemTime,
    taken: &HashSet<String>,
    retired: &HashMap<String, SystemTime>,
) -> Option<String> {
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
    days.into_iter()
        .rev()
        .take(3)
        .flat_map(|day| std::fs::read_dir(day).into_iter().flatten().flatten())
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_name()?.to_str()?;
            if !(name.starts_with("rollout-") && name.ends_with(".jsonl")) {
                return None;
            }
            let modified = entry.metadata().ok()?.modified().ok()?;
            (modified >= since).then_some((modified, path))
        })
        .filter_map(|(modified, path)| {
            let (id, dir) = codex_meta(&path)?;
            let stale = retired
                .get(&id)
                .is_some_and(|at| modified <= *at + RETIRED_SLACK);
            (place_key(&dir) == place && !taken.contains(&id) && !stale).then_some((modified, id))
        })
        .max_by_key(|(modified, _)| *modified)
        .map(|(_, id)| id)
}

/// Codex 会话记录第一行里的会话号和目录。
fn codex_meta(path: &Path) -> Option<(String, String)> {
    use std::io::Read as _;
    let mut head = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(CODEX_HEAD as u64)
        .read_to_end(&mut head)
        .ok()?;
    let line = head.split(|byte| *byte == b'\n').next()?;
    let value: serde_json::Value = serde_json::from_slice(line).ok()?;
    if value["type"] != "session_meta" {
        return None;
    }
    let payload = &value["payload"];
    let id = payload["id"].as_str()?.to_string();
    let dir = payload["cwd"].as_str()?.to_string();
    fr_core::claude_code::valid_session(&id).then_some((id, dir))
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
        archive.recover(&[("t2".to_string(), 20)]);
        let list = archive.list();
        assert_eq!(list.len(), 1);
        let info = &list[0];
        assert_eq!(
            (info.term.as_str(), info.reason, info.program.as_str()),
            ("t1", ArchiveReason::Lost, "claude")
        );
        assert_eq!(info.title, "✳ 评审");
        assert_eq!(archive.screen(&info.id).unwrap().1, b"screen");
        assert!(!live_dir.join("t1.json").exists() && !live_dir.join("t3.json").exists());
        // 接过来的还在记
        assert!(live_dir.join("t2.json").exists());
        assert_eq!(archive.state.lock().unwrap().live["t2"].program, "codex");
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
        assert_eq!(
            codex_session(home, "/repo", since, &none, &gone).as_deref(),
            Some(mine)
        );
        // 别的终端认了的不要
        write("rollout-2026-12-03T08-42-00-c.jsonl", taken, "/repo");
        let claimed: HashSet<String> = [taken.to_string()].into();
        let found = codex_session(home, "/repo", since, &claimed, &gone);
        assert_eq!(found.as_deref(), Some(mine));
        // 第一次看到它以前很久就不写了的不算
        let later = SystemTime::now() + Duration::from_secs(600);
        assert_eq!(codex_session(home, "/repo", later, &none, &gone), None);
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
        // 先开的终端自己的记录早些写的；刚结束的定时任务的晚些
        write("rollout-a.jsonl", mine, now - Duration::from_secs(20));
        write("rollout-b.jsonl", ended, now - Duration::from_secs(5));
        let (since, none) = (now - Duration::from_secs(30), HashSet::new());
        let found = codex_session(home, "/repo", since, &none, &HashMap::new());
        assert_eq!(found.as_deref(), Some(ended), "不记的话认的是最近写的");
        let retired: HashMap<String, SystemTime> = [(ended.to_string(), now)].into();
        let found = codex_session(home, "/repo", since, &none, &retired);
        assert_eq!(found.as_deref(), Some(mine));
        // 退出时最后写的一次还算它的
        write("rollout-b.jsonl", ended, now + Duration::from_secs(5));
        let found = codex_session(home, "/repo", since, &none, &retired);
        assert_eq!(found.as_deref(), Some(mine));
        // 过后又有人接着写了（继续对话）：又能认
        write("rollout-b.jsonl", ended, now + Duration::from_secs(60));
        let found = codex_session(home, "/repo", since, &none, &retired);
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
        assert_eq!(agent_of("Claude.exe"), Some("claude"));
        assert_eq!(agent_of("codex"), Some("codex"));
        assert_eq!(agent_of("node"), None);
    }
}
