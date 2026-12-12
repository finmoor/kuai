//! 一台主机的会话列表：kuaid 推来的会话、仓库、归档、定时任务，算好状态（和电脑版同一套，
//! [`fr_core::session_state`]）、按仓库分组交给界面。
//!
//! 「看过」是这台手机自己的：在手机上打开过才算。第一次拿到一台的列表（没记过）时已经停着的都算看过，
//! 只提醒之后停下来的。

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fr_core::protocol::{Archived, SessionKind, TermInfo, is_session_dir};
use fr_core::session_name::{shown, split_key};
use fr_core::session_state::{
    self, Agent, Kind, Look, Slept, TermState, agent_state, hook_state, kind_of_info, state_of,
};
use fr_core::store::Store;
use fr_core::tasks::{Run, TaskFile};

use crate::tasks::{RunTerm, TaskView};

/// 一组会话：一个仓库、一个目录，或者临时会话。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SessionGroup {
    /// 仓库、目录的路径；临时会话是空的
    pub key: String,
    pub kind: GroupKind,
    pub name: String,
    /// 仓库所在的工作区（在几个里的写第一个）；不在工作区里是空的
    pub workspace: String,
    pub sessions: Vec<SessionRow>,
    /// 新的在前
    pub archived: Vec<ArchivedRow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum GroupKind {
    Repo,
    Dir,
    Scratch,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SessionRow {
    pub id: String,
    /// 对话会话；否则是终端
    pub chat: bool,
    pub tool: Tool,
    pub title: String,
    pub state: RowState,
    /// 状态写成的字（「待查看 · 3 分钟」）
    pub status: String,
    /// 屏幕上最后一行字；对话会话是最近一段回复的头一行
    pub preview: String,
}

/// 图标画哪个程序。
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Tool {
    Claude,
    Codex,
    OpenCode,
    Agy,
    /// 别的 AI 程序
    Agent,
    /// 别的命令
    Command,
    /// 只有 shell
    Shell,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RowState {
    Running,
    Waiting,
    Quiet,
    Idle,
    /// 休眠了
    Asleep,
    /// 正在恢复
    Waking,
    Exited,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ArchivedRow {
    pub id: String,
    pub chat: bool,
    pub tool: Tool,
    pub title: String,
    /// 结束的时刻（1970 年以来的秒数）
    pub ended: u64,
    /// 为什么归档的
    pub reason: String,
}

/// 一个会话和按收到时倒推的时刻。
struct Listed {
    info: TermInfo,
    /// 最近一次输出；不知道是 None
    last_output: Option<Instant>,
    /// 最近一次干活；还没干过是 None
    last_work: Option<Instant>,
}

impl Listed {
    /// AI 终端看干活，别的看输出（见 [`fr_core::session_state`]）。
    fn active(&self, kind: Kind) -> Option<Instant> {
        match kind {
            Kind::Agent(_) => self.last_work,
            Kind::Shell | Kind::Command => self.last_output,
        }
    }
}

#[derive(Default)]
pub struct Board {
    listed: Vec<Listed>,
    /// 定时任务正在运行的会话：只在任务页看，列表里不列
    tasks: HashSet<String>,
    /// 整份定时任务和运行记录
    task_file: TaskFile,
    store: Store,
    archives: Vec<Archived>,
    /// 各会话在这台手机上看过的时刻（1970 年以来的毫秒）
    seen: HashMap<String, u64>,
    /// 还没拿到过列表、也没记过看过：拿到时已经停着的都算看过
    fresh: bool,
    /// 主机是 Windows：路径不分大小写
    windows: bool,
    /// 看过的有变化，要存
    dirty: bool,
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default()
}

/// 1970 年以来的毫秒换成 [`Instant`]（比现在早的）。
fn instant_of(ms: u64, now: Instant, now_ms: u64) -> Option<Instant> {
    now.checked_sub(Duration::from_millis(now_ms.saturating_sub(ms)))
}

impl Board {
    /// `seen`：上次记下的看过；没记过这台是 None。
    pub fn new(seen: Option<HashMap<String, u64>>, windows: bool) -> Board {
        Board {
            fresh: seen.is_none(),
            seen: seen.unwrap_or_default(),
            windows,
            ..Board::default()
        }
    }

    pub fn set_windows(&mut self, windows: bool) {
        self.windows = windows;
    }

    pub fn seen(&self) -> &HashMap<String, u64> {
        &self.seen
    }

    /// 列表里的这个会话。
    pub fn info(&self, id: &str) -> Option<&TermInfo> {
        self.listed
            .iter()
            .map(|item| &item.info)
            .find(|info| info.term == id)
    }

    /// kuaid 推来的会话列表。
    pub fn set_sessions(&mut self, list: Vec<TermInfo>) {
        let now = Instant::now();
        let back = |ms: Option<u64>| ms.and_then(|ms| now.checked_sub(Duration::from_millis(ms)));
        self.listed = list
            .into_iter()
            .map(|info| Listed {
                last_output: back(info.idle_ms),
                last_work: back(info.work_ms),
                info,
            })
            .collect();
        // 已经没有的会话不用再记
        let ids: HashSet<&str> = self
            .listed
            .iter()
            .map(|item| item.info.term.as_str())
            .collect();
        let before = self.seen.len();
        self.seen.retain(|id, _| ids.contains(id.as_str()));
        self.dirty |= self.seen.len() != before;
        if self.fresh {
            self.fresh = false;
            self.dirty = true;
            let stamp = now_ms();
            for item in &self.listed {
                let kind = kind_of_info(&item.info);
                let stopped = item
                    .active(kind)
                    .is_none_or(|at| now.saturating_duration_since(at) >= session_state::QUIET);
                if stopped {
                    self.seen.insert(item.info.term.clone(), stamp);
                }
            }
        }
    }

    pub fn set_store(&mut self, store: Store) {
        self.store = store;
    }

    /// 一条归档。
    pub(crate) fn archive(&self, id: &str) -> Option<&Archived> {
        self.archives.iter().find(|info| info.id == id)
    }

    pub fn set_archives(&mut self, archives: Vec<Archived>) {
        self.archives = archives;
    }

    pub fn set_tasks(&mut self, file: &TaskFile) {
        self.tasks = file
            .runs
            .iter()
            .filter(|run| run.ended.is_none())
            .filter_map(|run| run.term.clone())
            .collect();
        self.task_file = file.clone();
    }

    /// 定时任务（`online`：主机连着）。
    pub(crate) fn tasks(&self, online: bool) -> Vec<TaskView> {
        crate::tasks::views(self, &self.task_file, online)
    }

    /// SSH 页（`online`：主机连着）。
    pub(crate) fn ssh_page(&self, online: bool) -> crate::sshpage::SshPage {
        crate::sshpage::page(self, online)
    }

    /// 一次运行的记录。
    pub(crate) fn task_run(&self, id: &str) -> Option<&Run> {
        self.task_file.runs.iter().find(|run| run.id == id)
    }

    /// 定时任务一次运行开的终端现在怎么样；不在列表里是 None。
    pub(crate) fn run_term(&self, term: &str, online: bool) -> Option<RunTerm> {
        let item = self.listed.iter().find(|item| item.info.term == term)?;
        let (now, now_ms) = (Instant::now(), now_ms());
        let state = self.state(item, online, now, now_ms);
        let seen_at = (self.seen.get(term)).and_then(|ms| instant_of(*ms, now, now_ms));
        let seen = match (item.active(kind_of_info(&item.info)), seen_at) {
            (Some(at), Some(seen)) => seen >= at,
            (None, Some(_)) => true,
            (_, None) => false,
        };
        Some(RunTerm {
            state,
            seen,
            last: item.info.last.clone(),
        })
    }

    /// 看过的变了（要存），取走这个标记。
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// 在手机上看了这个会话。
    pub fn see(&mut self, id: &str) {
        self.seen.insert(id.to_string(), now_ms());
    }

    /// 列表里列的会话：定时任务的、SSH 页的不列。
    fn shown(&self) -> impl Iterator<Item = &Listed> {
        self.listed.iter().filter(|item| {
            item.info.kind != SessionKind::Ssh && !self.tasks.contains(&item.info.term)
        })
    }

    fn state(&self, item: &Listed, online: bool, now: Instant, now_ms: u64) -> TermState {
        if !online {
            return TermState::Unknown;
        }
        let kind = kind_of_info(&item.info);
        let seen = self
            .seen
            .get(&item.info.term)
            .and_then(|ms| instant_of(*ms, now, now_ms));
        match (&item.info.agent, item.info.hook) {
            (Some(brief), _) => agent_state(brief.status, item.last_work, seen),
            (None, Some(hook)) => hook_state(hook, item.last_work, seen),
            (None, None) => {
                let wait = match kind {
                    Kind::Agent(agent) => session_state::wait_after(agent.default_wait_minutes()),
                    _ => Duration::MAX,
                };
                state_of(item.active(kind), seen, kind, wait, now)
            }
        }
    }

    /// 待查看的有几个（主机列表、切换主机的小圆点）。
    pub fn waiting(&self, online: bool) -> u32 {
        let (now, now_ms) = (Instant::now(), now_ms());
        self.shown()
            .filter(|item| {
                item.info.alive && self.state(item, online, now, now_ms) == TermState::Waiting
            })
            .count() as u32
    }

    fn row(&self, item: &Listed, online: bool, now: Instant, now_ms: u64) -> SessionRow {
        let info = &item.info;
        let state = self.state(item, online, now, now_ms);
        let kind = kind_of_info(info);
        let slept = match (&info.slept, &info.agent) {
            (Some(slept), _) => Some(Slept {
                waking: slept.waking,
                failed: slept.failed.is_some(),
            }),
            (None, Some(brief)) if brief.slept => Some(Slept {
                waking: false,
                failed: false,
            }),
            _ => None,
        };
        let quiet_for = match state {
            TermState::Quiet | TermState::Waiting if info.alive => item
                .active(kind)
                .map(|at| now.saturating_duration_since(at)),
            _ => None,
        };
        let wants_look = state == TermState::Waiting;
        let look = Look {
            online,
            alive: info.alive,
            slept,
            wants_look,
            state,
            quiet_for,
            handed: info.agent.as_ref().is_some_and(|brief| brief.handed),
        };
        let row_state = match (online, info.alive, slept.filter(|_| !wants_look), state) {
            (false, ..) => RowState::Unknown,
            (_, false, ..) => RowState::Exited,
            (_, _, Some(slept), _) if slept.waking => RowState::Waking,
            (_, _, Some(_), _) => RowState::Asleep,
            (_, _, None, TermState::Running) => RowState::Running,
            (_, _, None, TermState::Waiting) => RowState::Waiting,
            (_, _, None, TermState::Quiet) => RowState::Quiet,
            (_, _, None, TermState::Idle) => RowState::Idle,
            (_, _, None, TermState::Unknown) => RowState::Unknown,
        };
        SessionRow {
            id: info.term.clone(),
            chat: info.kind == SessionKind::Chat,
            tool: tool_of(info, kind),
            title: shown(info),
            state: row_state,
            status: session_state::words(&look),
            preview: info.last.clone(),
        }
    }

    /// 按仓库分好组的会话（`online`：主机连着）。仓库按主机上的仓库列表排，之后是别的目录，临时会话
    /// 最后；只列有会话或归档的组。
    pub fn groups(&self, online: bool) -> Vec<SessionGroup> {
        let (now, now_ms) = (Instant::now(), now_ms());
        let mut groups: Vec<SessionGroup> = Vec::new();
        let rows: Vec<(String, SessionRow)> = self
            .shown()
            .map(|item| {
                let (path, _) = split_key(&item.info.key);
                (path.to_string(), self.row(item, online, now, now_ms))
            })
            .collect();
        let mut archives: Vec<&Archived> = self.archives.iter().collect();
        archives.sort_by_key(|info| std::cmp::Reverse(info.ended));
        let archived: Vec<(String, ArchivedRow)> = archives
            .into_iter()
            .map(|info| {
                let (path, _) = split_key(&info.key);
                (path.to_string(), archived_row(info))
            })
            .collect();
        let mut order: Vec<(GroupKind, String)> = self
            .store
            .repos
            .iter()
            .map(|repo| (GroupKind::Repo, repo.clone()))
            .collect();
        let place = |path: &str| -> (GroupKind, String) {
            if path.is_empty() || is_session_dir(path) {
                return (GroupKind::Scratch, String::new());
            }
            match self.store.repos.iter().find(|repo| self.same(repo, path)) {
                Some(repo) => (GroupKind::Repo, repo.clone()),
                None => (GroupKind::Dir, path.to_string()),
            }
        };
        let paths: Vec<&String> = rows
            .iter()
            .map(|(path, _)| path)
            .chain(archived.iter().map(|(path, _)| path))
            .collect();
        for path in paths {
            let spot = place(path);
            if spot.0 == GroupKind::Dir && !order.contains(&spot) {
                order.push(spot);
            }
        }
        order.push((GroupKind::Scratch, String::new()));
        for (kind, key) in order {
            let sessions: Vec<SessionRow> = rows
                .iter()
                .filter(|(path, _)| place(path) == (kind, key.clone()))
                .map(|(_, row)| row.clone())
                .collect();
            let archived: Vec<ArchivedRow> = archived
                .iter()
                .filter(|(path, _)| place(path) == (kind, key.clone()))
                .map(|(_, row)| row.clone())
                .collect();
            if sessions.is_empty() && archived.is_empty() {
                continue;
            }
            groups.push(SessionGroup {
                name: self.name_of(kind, &key),
                workspace: match kind {
                    GroupKind::Repo => self.workspace_of(&key),
                    _ => String::new(),
                },
                key,
                kind,
                sessions,
                archived,
            });
        }
        groups
    }

    /// 列表里全部会话（终端、对话、SSH，定时任务开的也算）。
    pub(crate) fn infos(&self) -> impl Iterator<Item = &TermInfo> {
        self.listed.iter().map(|item| &item.info)
    }

    /// 列表里全部会话的名字（终端、对话，定时任务开的也算）。
    pub(crate) fn keys(&self) -> Vec<String> {
        self.listed
            .iter()
            .map(|item| item.info.key.clone())
            .collect()
    }

    /// 主机推来的仓库、工作区、预设。
    pub(crate) fn store(&self) -> &Store {
        &self.store
    }

    /// 新建会话能选的仓库：登记在主机上的，加上它的工作区里放着的（这台上的），再加上开过会话的别的
    /// 目录（首页按目录分的那几组）。
    pub(crate) fn repo_views(&self) -> Vec<crate::start::RepoView> {
        let mut paths: Vec<String> = self.store.repos.clone();
        let add = |path: &str, paths: &mut Vec<String>| {
            if !path.is_empty()
                && !is_session_dir(path)
                && !paths.iter().any(|known| self.same(known, path))
            {
                paths.push(path.to_string());
            }
        };
        for ws in &self.store.workspaces {
            for repo in ws.repos.iter().filter(|repo| repo.server.is_none()) {
                add(&repo.path, &mut paths);
            }
        }
        for item in self.shown() {
            add(split_key(&item.info.key).0, &mut paths);
        }
        for info in &self.archives {
            add(split_key(&info.key).0, &mut paths);
        }
        paths
            .into_iter()
            .map(|path| crate::start::RepoView {
                name: self.name_of(GroupKind::Repo, &path),
                workspace: self.workspace_of(&path),
                path,
            })
            .collect()
    }

    fn norm(&self, path: &str) -> String {
        let path = path.replace('\\', "/");
        let path = path.trim_end_matches('/');
        match self.windows {
            true => path.to_lowercase(),
            false => path.to_string(),
        }
    }

    fn same(&self, a: &str, b: &str) -> bool {
        self.norm(a) == self.norm(b)
    }

    pub(crate) fn name_of(&self, kind: GroupKind, key: &str) -> String {
        if kind == GroupKind::Scratch {
            return fr_core::i18n::tr("临时会话").to_string();
        }
        if let Some((_, name)) = self
            .store
            .names
            .iter()
            .find(|(path, _)| self.same(path, key))
        {
            return name.clone();
        }
        let path = key.replace('\\', "/");
        let path = path.trim_end_matches('/');
        path.rsplit('/').next().unwrap_or(path).to_string()
    }

    fn workspace_of(&self, repo: &str) -> String {
        self.store
            .workspaces
            .iter()
            .find(|ws| {
                ws.repos
                    .iter()
                    .any(|r| r.server.is_none() && self.same(&r.path, repo))
            })
            .map(|ws| ws.name.clone())
            .unwrap_or_default()
    }
}

/// 认得出的程序画它的图标，别的按在跑什么画（AI 程序、命令、shell）。
fn tool_of(info: &TermInfo, kind: Kind) -> Tool {
    if let Some(brief) = &info.agent {
        return match brief.agent {
            fr_core::agent::Agent::Claude => Tool::Claude,
            fr_core::agent::Agent::Codex => Tool::Codex,
            fr_core::agent::Agent::OpenCode => Tool::OpenCode,
            fr_core::agent::Agent::Agy => Tool::Agy,
        };
    }
    let named = info
        .programs
        .iter()
        .flatten()
        .map(String::as_str)
        .chain(info.start.as_ref().map(|start| start.command.as_str()))
        .find_map(|name| tool_named(&fr_core::preset::program_of(name)));
    match (kind, named) {
        (Kind::Shell, _) if !info.alive => Tool::Shell,
        (Kind::Agent(_) | Kind::Command, Some(tool)) => tool,
        (Kind::Agent(_), None) => Tool::Agent,
        (Kind::Command, None) => Tool::Command,
        (Kind::Shell, _) => Tool::Shell,
    }
}

pub(crate) fn tool_named(program: &str) -> Option<Tool> {
    let name = program.trim().to_lowercase();
    match name.strip_suffix(".exe").unwrap_or(&name) {
        "claude" => Some(Tool::Claude),
        "codex" => Some(Tool::Codex),
        "opencode" => Some(Tool::OpenCode),
        "agy" => Some(Tool::Agy),
        _ => None,
    }
}

fn archived_row(info: &Archived) -> ArchivedRow {
    let tool = match info.agent {
        Some(fr_core::agent::Agent::Claude) => Tool::Claude,
        Some(fr_core::agent::Agent::Codex) => Tool::Codex,
        Some(fr_core::agent::Agent::OpenCode) => Tool::OpenCode,
        Some(fr_core::agent::Agent::Agy) => Tool::Agy,
        None => tool_named(&info.program).unwrap_or(match Agent::of(&info.program) {
            Some(_) => Tool::Agent,
            None if info.program.is_empty() => Tool::Shell,
            None => Tool::Command,
        }),
    };
    let title = match (info.name.is_empty(), info.title.is_empty()) {
        (false, _) => info.name.clone(),
        (true, false) => info.title.clone(),
        (true, true) => fr_core::session_name::fallback(&info.key),
    };
    ArchivedRow {
        id: info.id.clone(),
        chat: info.agent.is_some(),
        tool,
        title,
        ended: info.ended,
        reason: info.reason_text().unwrap_or_default(),
    }
}
