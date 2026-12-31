//! 一台主机的会话列表：kuaid 推来的会话、仓库、归档、定时任务，算好状态（和电脑版同一套，
//! [`fr_core::session_state`]）、按仓库分组交给界面。
//!
//! 看没看过是主机记的（[`TermInfo::seen_ms`]）：这边打开过的告诉它（[`Board::tell_seen`]），别的电脑、
//! 手机、网页看过的它推来，都不再提示。
//!
//! 离开期间（同电脑版 `TermBoard::came_back`）：界面记下最后一次还在收这台列表的时刻，重开、重连后交给
//! [`Board::came_back`]；头一次拿到列表时，那以后干过活、还没人看过的 AI 会话标成「离开期间有更新」。
//!
//! 待查看的会话另列一份（[`Board::waiting_rows`]），各台合起来是首页的「待查看」和通知。

use std::collections::{HashMap, HashSet};
use std::time::Duration;
use web_time::{SystemTime, UNIX_EPOCH};

use fr_core::agent_view::Ctx;
use fr_core::i18n::tr;
use fr_core::moment::Moment;
use fr_core::program::Program;
use fr_core::protocol::{Archived, HookState, SessionKind, TermInfo, is_session_dir};
use fr_core::session_name::{shown, split_key};
use fr_core::session_state::{
    self, Kind, Look, Slept, TermState, chat_state, hook_state, kind_of_info, state_of,
};
use fr_core::store::{Store, Workspace};
use fr_core::tasks::{Run, TaskFile};
use fr_core::term_status;
use fr_core::tf;

use crate::chat::AskView;
use crate::runner::{RunnerMark, Runners};
use crate::tasks::{RunTerm, TaskView};

/// 一组会话：一个仓库、一个目录，或者临时会话。
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SessionGroup {
    /// 仓库、目录的路径；临时会话是空的
    pub key: String,
    pub kind: GroupKind,
    pub name: String,
    /// 仓库所在的工作区（在几个里的写第一个）；不在工作区里是空的
    pub workspace: String,
    pub sessions: Vec<SessionRow>,
}

/// 一个仓库、一个目录（或者临时会话）的归档：「已归档」页里的一行，点开是它的归档。
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ArchiveGroup {
    /// 仓库、目录的路径；临时会话是空的
    pub key: String,
    pub kind: GroupKind,
    pub name: String,
    /// 新的在前
    pub rows: Vec<ArchivedRow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum GroupKind {
    Repo,
    Dir,
    Scratch,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SessionRow {
    pub id: String,
    /// 会话号（见 [`fr_core::session_no`]），顶栏上显示、点了复制；旧版主机没有是空的
    pub number: String,
    /// 终端里的 AI 程序连着对话：能切换成对话来看、在对话里发话（休眠的不算）。主机断开时照最后说的：
    /// 对话页留着等重连，不换成终端
    pub talk: bool,
    /// 休眠着，里面那个程序存的对话读得出、存下的画面往回翻得了：画面和对话能切换着看
    /// （[`fr_core::protocol::TermSlept::switches`]；全屏程序的只显示对话，不用切）
    pub talk_saved: bool,
    /// 从「新建对话」开的：先显示对话（没切过时），别的照设置
    pub chat_first: bool,
    pub tool: Tool,
    /// 前面画的图标（同电脑版 `term_icon`）：预设的图标、程序的标志的名字（[`program_icon`]）；空的照
    /// `tool` 画（AI 程序、命令、shell）
    pub icon: String,
    pub title: String,
    pub state: RowState,
    /// 状态写成的字：「等待确认」「出错」「运行中」，有新回复、闲着的写多久以前（「6 分钟前」）
    pub status: String,
    /// 左栏的样子（同电脑版会话页左栏，见 [`SideLook`]）
    pub side: SideLook,
    /// 在哪个运行环境里；在主机上的没有
    pub runner: Option<RunnerMark>,
}

/// 会话在电脑版会话页左栏里的样子（`term_look::agent_icon`、`row_status`，`rows.rs` 的名字和提示）。
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SideLook {
    /// 名字、图标的深浅：`fg` 照常，`half` 淡一半（休眠的），`mute` 淡一档（主机没连着、程序结束了）
    pub tone: String,
    /// 名字加粗：要人处理、有新回复
    pub bold: bool,
    /// 图标：程序的标志、预设的图标，认不出的 `sparkles`（AI 程序）、`play`（别的命令）、`prompt`（只有
    /// shell）；kuaid 没报程序的是空的，画状态圆点（[`Self::dot`]）
    pub icon: String,
    /// 图标的颜色：`#rrggbb`、`hue<n>`、`fg`；空的是次要文字的颜色
    pub color: String,
    /// 状态圆点（图标空的时候画）：`run` 实心主色，`quiet` 实心灰，`idle` 空心，`unknown` 淡空心
    pub dot: String,
    /// 行尾：`offline`、`exited`、`proxy`（等待代理）、`trouble`、`ask`、`question`、`unread`、`running`、
    /// `waking`，别的是 `ago`
    pub badge: String,
    /// 行尾的字
    pub text: String,
    /// 行尾那一格画什么（一行只有一格）：`word` 写 [`Self::text`]，`run` 筷子，`new` 蓝点，`moon` 休眠，
    /// `logo` 程序图标（[`Self::icon`]）
    pub cell: String,
    /// 写字时的颜色：`wait` 琥珀，`bad` 红，空的是次要文字
    pub tint: String,
    /// 屏幕上最后一行（设置里开了「显示最后一行」时画在名字下面）；主机没连着是「—」
    pub last: String,
    /// 鼠标停上去的提示（同电脑版 `term_tip`；主机没连着的那句界面上加）
    pub tip: String,
}

/// 图标画哪个程序。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Tool {
    /// 程序表里的一家（[`fr_core::program::Spec::id`]），没有图标的画 AI 程序
    Program { id: String },
    /// 别的 AI 程序
    Agent,
    /// 别的命令
    Command,
    /// 只有 shell
    Shell,
}

impl Tool {
    /// 程序表里的一家；表里没有的画 AI 程序。
    pub fn of(program: Program) -> Tool {
        match program == Program::OTHER {
            true => Tool::Agent,
            false => Tool::Program {
                id: program.id.to_string(),
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum RowState {
    Running,
    /// 等待确认、等待回答
    Waiting,
    /// 新建的对话没起来，还没看过
    Failed,
    /// 做完一轮（终端静默久了）还没看：有新回复
    Unread,
    Quiet,
    Idle,
    /// 休眠了
    Asleep,
    /// 正在恢复
    Waking,
    Exited,
    Unknown,
}

/// 为什么待查看。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum WaitWhy {
    /// 等确认：对话会话的确认、计划，终端里程序的钩子报的
    Ask,
    /// 等回答提问
    Question,
    /// 一轮做完了，还没看
    Done,
    /// 出错停下了，还没看
    Failed,
    /// AI 终端静默久了（不知道在等什么）
    Quiet,
}

impl WaitWhy {
    /// 要人处理：等确认、等回答、出错（首页「待查看」）；别的是有新回复。
    pub fn needs(self) -> bool {
        matches!(self, WaitWhy::Ask | WaitWhy::Question | WaitWhy::Failed)
    }
}

/// 待查看的一个会话（首页「待查看」、通知），或者定时任务的一次运行。
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct WaitingRow {
    pub host: String,
    pub host_name: String,
    /// 会话的编号；定时任务启动失败、跑完的是运行的编号
    pub session: String,
    /// 定时任务的哪个任务、哪一次；别的会话是空的
    pub task: String,
    pub run: String,
    /// 只发通知，不进「待查看」、不计数（开着「完成时通知」的任务跑完了）
    pub notice: bool,
    /// 连着对话（点开先看对话）
    pub chat: bool,
    pub tool: Tool,
    pub title: String,
    /// 仓库、目录的名字；临时会话是「临时会话」
    pub place: String,
    pub why: WaitWhy,
    /// 要人处理（[`WaitWhy::needs`]，定时任务的运行等确认、启动失败）：进首页「待查看」；别的是新回复
    pub needs: bool,
    /// 一句：「等待确认 · 运行 npm test」「有新回复」「静默超过 3 分钟」
    pub text: String,
    /// 通知正文：AI 最后一段文字回复的头一行（认不出的是空的）；定时任务跑完是运行记录的最后一行、
    /// 启动失败是原因
    pub preview: String,
    /// 停下的时刻（1970 年以来的秒数）。照「多久以前」倒推的，每收一次列表差一点，认是不是同一次用 `mark`
    pub since: u64,
    /// 同一次等待一直是同一串（在这个会话里）：见过的不再通知
    pub mark: String,
    /// 对话在等的确认、提问（通知上直接回答）
    pub ask: Option<AskView>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ArchivedRow {
    pub id: String,
    pub tool: Tool,
    /// 程序的图标（同电脑版归档页：认得出的程序画它的预设图标、标志，用它自己的颜色）；空的画终端
    pub icon: String,
    /// 标志的颜色（`#rrggbb`）；空的是文字的颜色（黑白的标志），线条图标是 `mute`
    pub icon_color: String,
    pub title: String,
    /// 结束的时刻（1970 年以来的秒数）
    pub ended: u64,
    /// 为什么归档的
    pub reason: String,
    /// 原来的会话编号、工作目录
    pub term: String,
    pub cwd: String,
    /// 能「继续」（[`can_continue`]）
    pub resume: bool,
    /// 全屏的 AI 程序存下的只有最后一屏：盖上它自己存的对话（[`Archived::transcript`]）
    pub transcript: bool,
    /// 存下的画面和程序存的对话能切换着看（[`Archived::switches`]）：照会话选的展示盖不盖对话
    pub talk_saved: bool,
    /// 从「新建对话」开的：没切过时显示对话，别的照设置
    pub chat_first: bool,
    /// 最后一句话（归档页够宽时排一列，也参与搜索）
    pub last: String,
    /// 在哪个运行环境里，「继续」时也开在里面；在主机上的没有
    pub runner: Option<RunnerMark>,
}

/// 一个会话和按收到时倒推的时刻。
struct Listed {
    info: TermInfo,
    /// 最近一次输出；不知道是 None
    last_output: Option<Moment>,
    /// 最近一次干活；还没干过是 None
    last_work: Option<Moment>,
}

impl Listed {
    /// AI 终端看干活，别的看输出（见 [`fr_core::session_state`]）。
    fn active(&self, kind: Kind) -> Option<Moment> {
        match kind {
            Kind::Agent(_) => self.last_work,
            Kind::Shell | Kind::Command => self.last_output,
        }
    }

    /// 同上，1970 年以来的毫秒（写「多久以前」用）。
    fn active_at(&self, kind: Kind) -> Option<u64> {
        self.active(kind).map(Moment::unix_ms)
    }
}

/// 新建会话能选的一个仓库（目录）。
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RepoView {
    pub path: String,
    pub name: String,
    /// 在哪几组里（[`SpaceView::key`]，「全部」不写）；别的目录是空的
    pub spaces: Vec<String>,
    /// 在主机的仓库列表里（登记的、工作区里的）；假的是开过会话的别的目录
    pub listed: bool,
}

/// 新建会话选仓库时的一组：全部、一个工作区、未加入工作区。
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SpaceView {
    /// 空的是全部，`-` 是未加入工作区，别的是工作区的 id
    pub key: String,
    pub name: String,
    pub count: u32,
}

/// [`SpaceView::key`]：未加入工作区
const LOOSE: &str = "-";

/// 列哪几组：空着的工作区不列，没有未加入的也不列；一个能列的工作区都没有时不分组，是空的。
pub fn spaces_of(store: &Store, repos: &[RepoView]) -> Vec<SpaceView> {
    let listed: Vec<&RepoView> = repos.iter().filter(|repo| repo.listed).collect();
    let space = |key: &str, name: &str| SpaceView {
        key: key.to_string(),
        name: name.to_string(),
        count: (listed.iter())
            .filter(|repo| key.is_empty() || repo.spaces.iter().any(|one| one == key))
            .count() as u32,
    };
    let mine: Vec<SpaceView> = (store.workspaces.iter())
        .map(|ws| space(&ws.id, &ws.name))
        .filter(|space| space.count > 0)
        .collect();
    if mine.is_empty() {
        return mine;
    }
    let loose = space(LOOSE, tr("未加入工作区"));
    (std::iter::once(space("", tr("全部"))).chain(mine))
        .chain((loose.count > 0).then_some(loose))
        .collect()
}

#[derive(Default)]
pub struct Board {
    listed: Vec<Listed>,
    /// 收到过会话列表（一个会话都没有的也算）
    arrived: bool,
    /// 定时任务正在运行的会话：只在任务页看，列表里不列
    tasks: HashSet<String>,
    /// 整份定时任务和运行记录
    task_file: TaskFile,
    store: Store,
    archives: Vec<Archived>,
    /// 各会话最近一次看过的时刻：这边看的，和主机推来的（别的客户端看的）取晚的
    seen: HashMap<String, Moment>,
    /// 告诉过主机「看过了」的时刻：它还没推回来之前不重复说
    told: HashMap<String, Moment>,
    /// 主机是 Windows：路径不分大小写
    windows: bool,
    /// 主机的机器标识（握手时报的）：远程页看它连各台走哪条
    machine: String,
    /// 主机的主目录（握手时报的）
    home: String,
    /// 离开前最后一次还在收列表的时刻、要不要标出来：头一次拿到列表时用掉
    back: Option<(u64, bool)>,
    /// 离开期间有更新、还没看过的会话
    away: HashSet<String>,
}

/// 告诉主机「看过了」以后，过这么久它还没推回来就再说一次
const TELL_AGAIN: Duration = Duration::from_secs(30);

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default()
}

impl Board {
    pub fn new(windows: bool) -> Board {
        Board {
            windows,
            ..Board::default()
        }
    }

    /// 主机是 Windows（路径不分大小写）。
    pub fn windows(&self) -> bool {
        self.windows
    }

    /// 目录 `dir` 里（含子目录）开着的会话有几个，SSH 的不算（同电脑版 `TermBoard::sessions_in`）。
    pub fn sessions_in(&self, dir: &str) -> usize {
        (self.listed.iter())
            .filter(|listed| listed.info.ssh.is_none())
            .filter(|listed| fr_core::worktree::inside(&listed.info.cwd, dir))
            .count()
    }

    pub fn set_windows(&mut self, windows: bool) {
        self.windows = windows;
    }

    pub fn set_machine(&mut self, machine: String) {
        self.machine = machine;
    }

    pub fn set_home(&mut self, home: String) {
        self.home = home;
    }

    /// 这台主机的主目录（握手时报的）。
    pub fn home(&self) -> &str {
        &self.home
    }

    /// 主机上现在的预设，按排的先后。
    pub fn presets(&self) -> Vec<fr_core::preset::Preset> {
        fr_core::preset::resolved(&self.machine, &self.store)
    }

    /// 这台主机的机器标识（握手时报的）。
    pub fn machine(&self) -> &str {
        &self.machine
    }

    /// 列表里的全部会话（SSH 的也在）。
    pub fn infos(&self) -> impl Iterator<Item = &TermInfo> {
        self.listed.iter().map(|item| &item.info)
    }

    /// 收到过会话列表没有：没收到时，列表里没有的会话不能当成结束了。
    pub fn arrived(&self) -> bool {
        self.arrived
    }

    /// 有哪些会话，列表里不列的（定时任务的、远程页的）也在里面。
    pub fn ids(&self) -> Vec<String> {
        let id = |item: &Listed| item.info.term.clone();
        self.listed.iter().map(id).collect()
    }

    /// 列表里的这个会话。
    pub fn info(&self, id: &str) -> Option<&TermInfo> {
        self.listed
            .iter()
            .map(|item| &item.info)
            .find(|info| info.term == id)
    }

    /// 会话开在哪：登记的仓库（照登记的写法），别的是它开在的目录（工作目录就是那里的用工作目录的写法，
    /// key 里的是改成小写的）。不在列表里是 None。
    pub fn root_of(&self, id: &str) -> Option<String> {
        let info = self.info(id)?;
        let dir = self.dir_of(&info.key, &info.cwd);
        let repo = self.store.repos.iter().find(|repo| self.same(repo, &dir));
        Some(repo.cloned().unwrap_or(dir))
    }

    /// 会话、归档开在的目录：名字（`key`）里的路径。Windows 上名字里是改成小写、正斜杠的，工作目录就是
    /// 那里的话用工作目录的写法（同电脑版 `term_board::owner`）。
    fn dir_of(&self, key: &str, cwd: &str) -> String {
        let dir = split_key(key).0;
        match self.same(cwd, dir) {
            true => cwd.to_string(),
            false => dir.to_string(),
        }
    }

    /// kuaid 推来的会话列表。
    pub fn set_sessions(&mut self, list: Vec<TermInfo>) {
        let now = Moment::now();
        let back = |ms: Option<u64>| ms.map(|ms| now - Duration::from_millis(ms));
        self.arrived = true;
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
        self.seen.retain(|id, _| ids.contains(id.as_str()));
        self.told.retain(|id, _| ids.contains(id.as_str()));
        self.away.retain(|id| ids.contains(id.as_str()));
        // 主机推来的「多久以前有人看过」并进来：别处看过的，这边也算看过
        for item in &self.listed {
            let Some(at) = back(item.info.seen_ms) else {
                continue;
            };
            let seen = self.seen.entry(item.info.term.clone()).or_insert(at);
            *seen = (*seen).max(at);
            if item.info.seen() {
                self.away.remove(&item.info.term);
            }
        }
        if let Some((until, mark)) = self.back.take() {
            self.mark_away(until, mark, now);
        }
    }

    /// 重开页面、重连以后：`until` 是离开前最后一次还在收列表的时刻（1970 年以来的毫秒），`mark` 是设置里
    /// 要不要标出来。头一次拿到列表时用（[`Self::set_sessions`]）。
    pub fn came_back(&mut self, until: u64, mark: bool) {
        self.back = Some((until, mark));
    }

    /// 离开期间干过活的 AI 会话标出来（设置里关了的、别的会话停下了的算看过）；离开期间没动过的照旧。
    fn mark_away(&mut self, until: u64, mark: bool, now: Moment) {
        for item in &self.listed {
            let id = &item.info.term;
            let kind = kind_of_info(&item.info);
            let Some(active) = item.active(kind) else {
                continue;
            };
            // 离开期间没动过，或者别处已经看过、刚打开还没问过
            let seen = self.seen.get(id).is_some_and(|seen| *seen >= active);
            if active.unix_ms() <= until || seen || item.info.blank() {
                continue;
            }
            if mark && matches!(kind, Kind::Agent(_)) {
                self.away.insert(id.clone());
            } else if now.since(active) >= session_state::QUIET {
                // 只是这边的设置：不告诉主机
                self.seen.insert(id.clone(), now);
                self.told.insert(id.clone(), now);
            }
        }
    }

    /// 列表里离开期间有更新、还没看过的有几个（主机没连着时不算）。
    pub fn away_count(&self, online: bool) -> u32 {
        match online {
            true => self.away_ids().len() as u32,
            false => 0,
        }
    }

    /// 「全部标为已看」：列表里离开期间有更新的都算看过（定时任务的不动）。
    pub fn clear_away(&mut self) {
        for id in self.away_ids() {
            self.see(&id);
        }
    }

    fn away_ids(&self) -> Vec<String> {
        (self.shown())
            .filter(|item| self.away.contains(&item.info.term))
            .map(|item| item.info.term.clone())
            .collect()
    }

    pub fn set_store(&mut self, store: Store) {
        self.store = store;
    }

    pub fn archives(&self) -> impl Iterator<Item = &Archived> {
        self.archives.iter()
    }

    /// 一条归档。
    pub fn archive(&self, id: &str) -> Option<&Archived> {
        self.archives.iter().find(|info| info.id == id)
    }

    pub fn set_archives(&mut self, archives: Vec<Archived>) {
        self.archives = archives;
    }

    pub fn set_tasks(&mut self, file: &TaskFile) {
        // 任务的会话：还开着的终端，和「继续对话」开的、还算那次运行的对话
        let terms = (file.runs.iter())
            .filter(|run| run.ended.is_none())
            .filter_map(|run| run.term.clone());
        let chats = (file.runs.iter()).filter_map(|run| run.own_chat().map(str::to_string));
        self.tasks = terms.chain(chats).collect();
        self.task_file = file.clone();
    }

    /// 定时任务（`online`：主机连着）。
    pub fn tasks(&self, online: bool) -> Vec<TaskView> {
        crate::tasks::views(self, &self.task_file, online)
    }

    /// 一次运行的记录。
    pub fn task_run(&self, id: &str) -> Option<&Run> {
        self.task_file.runs.iter().find(|run| run.id == id)
    }

    /// 一次运行在哪个仓库、哪个目录：在工作树里的是工作树。
    pub fn run_dirs(&self, run: &Run) -> (String, String) {
        let task = || self.task_def(&run.task).map(|task| task.repo.clone());
        let root = match run.repo.is_empty() {
            true => task().unwrap_or_default(),
            false => run.repo.clone(),
        };
        let cwd = run.worktree.clone().unwrap_or_else(|| root.clone());
        (root, cwd)
    }

    /// 定时任务一次运行开的终端现在怎么样；不在列表里是 None。
    pub fn run_term(&self, term: &str, online: bool) -> Option<RunTerm> {
        let item = self.listed.iter().find(|item| item.info.term == term)?;
        let state = self.state(item, online, Moment::now());
        let seen = match (item.active(kind_of_info(&item.info)), self.seen.get(term)) {
            (Some(at), Some(seen)) => *seen >= at,
            (None, Some(_)) => true,
            (_, None) => false,
        };
        Some(RunTerm {
            state,
            hook: session_state::reported(item.info.talking(), item.info.hook),
            seen,
            last: item.info.last.clone(),
        })
    }

    /// 一次运行名下接着聊的会话（[`Run::own_chat`]）怎么样；没有、不在列表里是 None。
    pub fn run_chat(&self, run: &Run) -> Option<fr_core::agent::Status> {
        let info = self.info(run.own_chat()?)?;
        session_state::chat_status(info.talking(), info.hook)
    }

    /// 主机推来的那份任务和运行记录。
    pub fn task_file(&self) -> &TaskFile {
        &self.task_file
    }

    /// 一个任务的定义。
    pub fn task_def(&self, id: &str) -> Option<&fr_core::tasks::Task> {
        self.task_file.task(id)
    }

    /// 在手机上、浏览器里看了这个会话。之后用 [`Self::tell_seen`] 告诉主机。
    pub fn see(&mut self, id: &str) {
        self.seen.insert(id.to_string(), Moment::now());
        self.away.remove(id);
    }

    /// 这边看过、主机还不知道的会话：告诉它（`session.seen`），别的电脑、手机就不再提示。在干活的先不
    /// 说，停下来再看。看了、列表变了以后调。
    pub fn tell_seen(&mut self) -> Vec<String> {
        let now = Moment::now();
        let ids: Vec<String> = (self.listed.iter())
            .filter(|item| {
                let id = &item.info.term;
                let after = |at: &&Moment| item.last_work.is_none_or(|work| **at >= work);
                let told =
                    (self.told.get(id).filter(after)).is_some_and(|at| now.since(*at) < TELL_AGAIN);
                self.seen.get(id).filter(after).is_some()
                    && !item.info.seen()
                    && !told
                    && self.state(item, true, now) != TermState::Running
            })
            .map(|item| item.info.term.clone())
            .collect();
        for id in &ids {
            self.told.insert(id.clone(), now);
        }
        ids
    }

    /// 列表里列的会话：定时任务的、远程页的不列。
    fn shown(&self) -> impl Iterator<Item = &Listed> {
        self.listed.iter().filter(|item| {
            item.info.kind != SessionKind::Ssh && !self.tasks.contains(&item.info.term)
        })
    }

    fn state(&self, item: &Listed, online: bool, now: Moment) -> TermState {
        if !online {
            return TermState::Unknown;
        }
        let kind = kind_of_info(&item.info);
        let seen = self.seen.get(&item.info.term).copied();
        match (item.info.talking(), item.info.hook) {
            (Some(brief), _) => chat_state(brief, item.last_work, seen),
            (None, Some(hook)) => hook_state(hook, item.last_work, seen),
            (None, None) => {
                let wait = match kind {
                    Kind::Agent(agent) => session_state::wait_after(agent.wait_minutes()),
                    _ => Duration::MAX,
                };
                state_of(item.active(kind), seen, kind, wait, now)
            }
        }
    }

    /// 要人处理的（会话，加上定时任务要人处理的运行）、有新回复的各有几个：主机列表、切换主机的小圆点。
    pub fn counts(&self, online: bool) -> (u32, u32) {
        let now = Moment::now();
        let (mut needs, mut unread) = (0, 0);
        for item in self.shown() {
            if !item.info.alive || self.state(item, online, now) != TermState::Waiting {
                continue;
            }
            match why_of(&item.info, kind_of_info(&item.info)).0.needs() {
                true => needs += 1,
                false => unread += 1,
            }
        }
        needs += (self.task_rows("", "").iter())
            .filter(|row| !row.notice)
            .count() as u32;
        (needs, unread)
    }

    /// 待查看的会话（`host`、`host_name`：这台在主机列表里的编号、名字），连同定时任务要人处理的、
    /// 只发通知的运行（[`Self::task_rows`]）。照最后知道的算，不管现在连没连着：断一下线，通知不会没了
    /// 又来。
    pub fn waiting_rows(&self, host: &str, host_name: &str) -> Vec<WaitingRow> {
        let mut rows = self.session_rows(host, host_name);
        rows.extend(self.task_rows(host, host_name));
        rows
    }

    /// 定时任务的运行：等待确认的、最近一次启动失败的（进「待查看」），开着「完成时通知」刚跑完的
    /// （只发通知）。
    fn task_rows(&self, host: &str, host_name: &str) -> Vec<WaitingRow> {
        let file = &self.task_file;
        let now = now_ms() / 1000;
        let mut rows = Vec::new();
        for run in &file.runs {
            let Some(task) = file.task(&run.task) else {
                continue;
            };
            let term = (run.term.as_deref()).and_then(|id| self.run_term(id, true));
            let state = crate::tasks::run_state(run, term.as_ref(), self.run_chat(run), true);
            let attention = fr_core::tasks::attention(file, run, state);
            let notice = !attention && crate::tasks::notice(task.notify_done, run, state, now);
            if !attention && !notice {
                continue;
            }
            // 等确认的是哪个会话：终端还开着是它，结束了是接着聊的对话
            let asking = match run.ended {
                None => run.term.as_deref(),
                Some(_) => run.own_chat(),
            };
            let listed = asking.and_then(|id| self.info(id));
            let own = |why: WaitWhy| format!("{why:?}");
            let (session, why, text, preview, since, mark) = match (state, listed) {
                (fr_core::tasks::RunState::Asking, Some(info)) => {
                    let (why, text, _) = why_of(info, kind_of_info(info));
                    let since = (self.listed.iter())
                        .find(|item| item.info.term == info.term)
                        .and_then(|item| item.active_at(kind_of_info(info)))
                        .map_or(now, |ms| ms / 1000);
                    let mark = mark_of(info, why, None, since);
                    (
                        info.term.clone(),
                        why,
                        text,
                        info.reply.clone(),
                        since,
                        mark,
                    )
                }
                (state, _) if state.failed() => (
                    run.id.clone(),
                    WaitWhy::Failed,
                    state.label().to_string(),
                    fr_core::task_text::reason(&run.reason),
                    run.started,
                    own(WaitWhy::Failed),
                ),
                _ => (
                    run.id.clone(),
                    WaitWhy::Done,
                    tr("已完成").to_string(),
                    run.last.clone(),
                    crate::tasks::done_at(run).unwrap_or(run.started),
                    own(WaitWhy::Done),
                ),
            };
            rows.push(WaitingRow {
                host: host.to_string(),
                host_name: host_name.to_string(),
                session,
                task: task.id.clone(),
                run: run.id.clone(),
                notice,
                chat: false,
                tool: crate::tasks::tool_of(task),
                title: task.name.clone(),
                place: crate::tasks::place_of(self, task),
                why,
                needs: attention,
                text,
                preview,
                since,
                mark,
                ask: None,
            });
        }
        rows
    }

    fn session_rows(&self, host: &str, host_name: &str) -> Vec<WaitingRow> {
        let (now, now_ms) = (Moment::now(), now_ms());
        self.shown()
            .filter(|item| item.info.alive && self.state(item, true, now) == TermState::Waiting)
            .map(|item| {
                let info = &item.info;
                let kind = kind_of_info(info);
                let (why, text, ask) = why_of(info, kind);
                let (place, key) = self.place(&self.dir_of(&info.key, &info.cwd), &[]);
                let since = item.active_at(kind).unwrap_or(now_ms) / 1000;
                WaitingRow {
                    host: host.to_string(),
                    host_name: host_name.to_string(),
                    session: info.term.clone(),
                    task: String::new(),
                    run: String::new(),
                    notice: false,
                    chat: info.talking().is_some(),
                    tool: tool_of(info, kind),
                    title: shown(info),
                    place: self.name_of(place, &key),
                    why,
                    needs: why.needs(),
                    text,
                    preview: info.reply.clone(),
                    since,
                    mark: mark_of(info, why, ask.as_ref(), since),
                    ask,
                }
            })
            .collect()
    }

    fn row(&self, item: &Listed, online: bool, now: Moment, now_ms: u64) -> SessionRow {
        let info = &item.info;
        let state = self.state(item, online, now);
        let kind = kind_of_info(info);
        let slept = info.slept.as_ref().map(|slept| Slept {
            waking: slept.waking,
            failed: slept.failed.is_some(),
        });
        let quiet_for = match state {
            TermState::Quiet | TermState::Waiting if info.alive => {
                item.active(kind).map(|at| now.since(at))
            }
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
        };
        // 在等什么：等确认、等回答、出错的写这个（「等待确认 · 运行 npm test」只写前半句）
        let why = (wants_look && info.alive).then(|| why_of(info, kind));
        let row_state = match (online, info.alive, slept.filter(|_| !wants_look), state) {
            (false, ..) => RowState::Unknown,
            (_, false, ..) => RowState::Exited,
            (_, _, Some(slept), _) if slept.waking => RowState::Waking,
            (_, _, Some(_), _) => RowState::Asleep,
            (_, _, None, TermState::Running) => RowState::Running,
            (_, _, None, TermState::Waiting) => match why.as_ref().map(|(why, ..)| *why) {
                Some(WaitWhy::Ask | WaitWhy::Question) => RowState::Waiting,
                Some(WaitWhy::Failed) => RowState::Failed,
                _ => RowState::Unread,
            },
            (_, _, None, TermState::Quiet) => RowState::Quiet,
            (_, _, None, TermState::Idle) => RowState::Idle,
            (_, _, None, TermState::Unknown) => RowState::Unknown,
        };
        // 多久以前停下的（AI 看最近一次干活，别的看最近一次输出）
        let ago =
            (item.active_at(kind)).map(|ms| fr_core::task_text::ago(ms / 1000, now_ms / 1000));
        let status = match (row_state, &why, ago) {
            (RowState::Waiting | RowState::Failed, Some((_, text, _)), _) => {
                text.split(" · ").next().unwrap_or_default().to_string()
            }
            (RowState::Unread, _, Some(ago)) => ago,
            (RowState::Unread, ..) => tr("有新回复").to_string(),
            (RowState::Quiet | RowState::Idle, _, Some(ago)) => ago,
            _ => session_state::words(&look),
        };
        SessionRow {
            number: fr_core::session_no::full(&self.store.codes, &info.term).unwrap_or_default(),
            id: info.term.clone(),
            talk: info.talking().is_some(),
            talk_saved: online && info.slept.as_ref().is_some_and(|slept| slept.switches()),
            chat_first: info.start.as_ref().is_some_and(|start| start.chat),
            tool: tool_of(info, kind),
            icon: self.icon_of(info, kind),
            title: shown(info),
            state: row_state,
            status,
            side: self.side_look(item, &look, kind, now_ms),
            runner: self.runner_mark(info.start.as_ref().and_then(|start| start.runner.as_ref())),
        }
    }

    /// 标在会话、归档、任务上的运行环境；在主机上运行的没有。
    pub fn runner_mark(&self, picked: Option<&fr_core::runners::Picked>) -> Option<RunnerMark> {
        picked.filter(|picked| !picked.runner.is_empty())?;
        Runners::of(&self.machine).mark(picked)
    }

    /// 电脑版会话页左栏里这一行的样子：名字、图标（`term_look::agent_icon`）、行尾（`row_status`）、提示
    /// （`rows.rs` 的 `term_tip`）。
    fn side_look(&self, item: &Listed, look: &Look, kind: Kind, now_ms: u64) -> SideLook {
        use fr_core::agent::AskKind;
        let info = &item.info;
        let (online, alive) = (look.online, info.alive);
        let away = online && self.away.contains(&info.term);
        let wants_look = online && (look.state == TermState::Waiting || away);
        let agent = info.talking();
        // 没起来的一直标着，看过以后不再算要人处理
        let now = now_ms / 1000;
        let failed = agent.filter(|brief| online && alive && brief.trouble(now).is_some());
        let asking = session_state::reported(agent, info.hook) == Some(HookState::Asking);
        let trouble = failed.is_some() && look.state == TermState::Waiting;
        let needs = online && alive && (asking || trouble);
        let unread = wants_look && !needs;
        let slept = info.slept.clone();
        let dimmed = online && slept.as_ref().is_some_and(|slept| !slept.waking) && !wants_look;
        let tone = match (alive && online, dimmed) {
            (true, false) => "fg",
            (true, true) => "half",
            (false, _) => "mute",
        };
        // 认得出的程序画它的标志（没挑颜色的用它自己的颜色），认不出的按哪一类画
        let program = match (alive, kind, &info.programs) {
            (false, ..) => "shell",
            (_, Kind::Agent(_), _) => "agent",
            (_, _, None) => "unknown",
            (_, _, Some(names)) if names.is_empty() => "shell",
            (_, _, Some(names)) => match names.iter().any(|name| Program::by_bin(name).is_some()) {
                true => "agent",
                false => "command",
            },
        };
        let known = match program {
            "agent" | "command" => {
                let presets = self.presets();
                let names: Vec<String> = info.programs.iter().flatten().cloned().collect();
                program_icon(&presets, &names)
                    .map(|icon| (icon, None))
                    .or_else(|| (info.start.as_ref()).map(|start| (start.icon.clone(), start.hue)))
                    .filter(|(icon, _)| !icon.is_empty())
            }
            _ => None,
        };
        let (icon, color) = match known {
            Some((icon, hue)) => {
                let color = icon_color(&icon, hue);
                (icon, color)
            }
            None => match program {
                "agent" => ("sparkles".to_string(), String::new()),
                "command" => ("play".to_string(), String::new()),
                "shell" => ("prompt".to_string(), String::new()),
                _ => (String::new(), String::new()),
            },
        };
        let dot = match look.state {
            TermState::Running | TermState::Waiting => "run",
            TermState::Quiet => "quiet",
            TermState::Idle => "idle",
            TermState::Unknown => "unknown",
        };
        // 多久以前：最近一次输出（AI 是最近一次干活），没有的从开出来算
        let ago = {
            let at = (item.active_at(kind))
                .map_or((now_ms / 1000).saturating_sub(info.age), |ms| ms / 1000);
            fr_core::task_text::ago(at, now_ms / 1000)
        };
        let told = info.told.as_ref().filter(|_| agent.is_none());
        let answer = (agent.and_then(|brief| brief.ask.as_ref()))
            .is_some_and(|asked| matches!(asked.ask.kind, AskKind::Question { .. }))
            || told.is_some_and(|told| told.kind == Some(term_status::Kind::Question));
        let waits = told
            .map(|told| told.needs())
            .filter(|text| !text.is_empty());
        let (badge, text): (&str, String) = match () {
            _ if !online => ("offline", tr("未连接").to_string()),
            _ if !alive => ("exited", tr("已退出").to_string()),
            _ if info.wait.is_some() => ("proxy", tr("等待代理").to_string()),
            _ if failed.is_some() => {
                let text = failed.and_then(|brief| brief.trouble(now));
                ("trouble", text.unwrap_or_default().to_string())
            }
            _ if needs && answer => ("question", tr("等待回答").to_string()),
            _ if needs => ("ask", waits.unwrap_or(tr("等待确认")).to_string()),
            _ if unread => ("unread", ago.clone()),
            _ if look.state == TermState::Running => ("running", tr("运行中").to_string()),
            _ if slept.as_ref().is_some_and(|slept| slept.waking) => {
                ("waking", tr("正在恢复").to_string())
            }
            _ => ("ago", ago.clone()),
        };
        let asleep = online && slept.as_ref().is_some_and(|slept| !slept.waking);
        let (cell, tint) = match badge {
            "trouble" => ("word", "bad"),
            "ask" | "question" | "proxy" => ("word", "wait"),
            "exited" | "waking" => ("word", ""),
            "unread" => ("new", ""),
            "running" => ("run", ""),
            _ if asleep => ("moon", ""),
            _ => ("logo", ""),
        };
        let last = match (online, info.last.trim()) {
            (false, _) => "—".to_string(),
            (true, last) => last.to_string(),
        };
        // 提示：名字 · 组 · 状态，在跑的程序，状态的说明，休眠的原因，起过名字
        let (place, key) = self.place(&self.dir_of(&info.key, &info.cwd), &[]);
        let state_words = match (needs || failed.is_some(), away) {
            (true, _) => text.clone(),
            (false, true) => tr("离开期间有更新").to_string(),
            (false, false) => session_state::words(look),
        };
        let mut tip = vec![tf!(
            "{name} · {repo} · {state}",
            name = shown(info),
            repo = self.name_of(place, &key),
            state = state_words
        )];
        if away {
            tip.push(tr("选中终端即清除标记。").to_string());
        }
        tip.extend(
            failed
                .map(|brief| brief.error.clone())
                .filter(|why| !why.is_empty()),
        );
        let slept_line = slept
            .as_ref()
            .filter(|_| online && agent.is_none() && !away);
        let programs = (info.programs.as_ref()).filter(|names| {
            slept_line.is_none() && agent.is_none() && alive && online && !names.is_empty()
        });
        if let Some(names) = programs {
            let names: Vec<&str> = names
                .iter()
                .map(|name| name.trim())
                .filter(|name| !name.is_empty())
                .collect();
            tip.push(match names.is_empty() {
                true => tr("程序运行中").to_string(),
                false => tf!("正在运行：{names}", names = names.join(tr("、"))),
            });
        }
        let agentish = matches!(kind, Kind::Agent(_));
        if online && slept_line.is_none() && alive && !agentish && look.state == TermState::Quiet {
            tip.push(tr("普通命令静默时不提醒。").to_string());
        }
        if let Some(slept) = slept_line {
            tip.push(match (&slept.failed, slept.reason, slept.freed) {
                (Some(why), ..) => tf!(
                    "恢复失败：{why}",
                    why = why.lines().next().unwrap_or_default()
                ),
                (None, fr_core::protocol::SleepReason::Restart, _) => tr("重启时结束").to_string(),
                (None, _, Some(bytes)) => {
                    tf!("已释放 {size}", size = fr_core::files::human_size(bytes))
                }
                (None, ..) => tr("已休眠").to_string(),
            });
        }
        if !info.name.is_empty() {
            tip.push(tr("自定义名称").to_string());
        }
        SideLook {
            tone: tone.to_string(),
            bold: needs || unread,
            icon,
            color,
            dot: dot.to_string(),
            badge: badge.to_string(),
            text,
            cell: cell.to_string(),
            tint: tint.to_string(),
            last,
            tip: tip.join("\n"),
        }
    }

    /// 会话前面画的图标（同电脑版 `term_icon`）：在跑的程序认得出的画
    /// [`program_icon`]；再不然这个终端是从预设开的，画那个预设的。只有 shell 的是空串。
    fn icon_of(&self, info: &TermInfo, kind: Kind) -> String {
        if matches!(kind, Kind::Shell) {
            return String::new();
        }
        let presets = self.presets();
        let names: Vec<String> = info.programs.iter().flatten().cloned().collect();
        program_icon(&presets, &names)
            .or_else(|| info.start.as_ref().map(|start| start.icon.clone()))
            .unwrap_or_default()
    }

    /// 一个会话、一条归档算哪一组：主机上登记的仓库、别的目录，或者临时会话。同一个目录不同的写法
    /// （Windows 上不分大小写、斜杠）算一组，键用先看到的那种写法（`dirs` 里已有的）。
    fn place(&self, path: &str, dirs: &[String]) -> (GroupKind, String) {
        if path.is_empty() || is_session_dir(path) {
            return (GroupKind::Scratch, String::new());
        }
        if let Some(repo) = self.store.repos.iter().find(|repo| self.same(repo, path)) {
            return (GroupKind::Repo, repo.clone());
        }
        let known = dirs.iter().find(|dir| self.same(dir, path));
        (GroupKind::Dir, known.cloned().unwrap_or(path.to_string()))
    }

    /// 这台主机上有没有跑过 `program` 的会话、归档。
    pub fn uses(&self, program: Program) -> bool {
        let is = |name: &str| Program::by_bin(name) == Some(program);
        let running = |info: &TermInfo| info.programs.iter().flatten().any(|name| is(name));
        self.infos().any(running) || self.archives.iter().any(|info| is(&info.program))
    }

    /// 名字是 `key`、工作目录是 `cwd` 的会话、对话写哪个仓库、目录：同 [`Self::place`]，开在仓库的子目录里的
    /// 也算它的。
    pub fn spot_of(&self, key: &str, cwd: &str) -> (GroupKind, String) {
        let dir = self.dir_of(key, cwd);
        let spot = self.place(&dir, &[]);
        let repo = (self.store.repos.iter())
            .filter(|repo| spot.0 == GroupKind::Dir && fr_core::worktree::inside(&dir, repo))
            .max_by_key(|repo| repo.len());
        match repo {
            Some(repo) => (GroupKind::Repo, repo.clone()),
            None => spot,
        }
    }

    /// 按仓库分好组的会话（`online`：主机连着）。仓库按主机上的仓库列表排，之后是别的目录，临时会话
    /// 最后；只列有会话的组（只剩归档的不占位置，归档在 [`Self::archive_groups`]）。
    pub fn groups(&self, online: bool) -> Vec<SessionGroup> {
        let (now, now_ms) = (Moment::now(), now_ms());
        let mut dirs: Vec<String> = Vec::new();
        let mut rows: Vec<((GroupKind, String), SessionRow)> = Vec::new();
        for item in self.shown() {
            let spot = self.place(&self.dir_of(&item.info.key, &item.info.cwd), &dirs);
            if spot.0 == GroupKind::Dir && !dirs.contains(&spot.1) {
                dirs.push(spot.1.clone());
            }
            rows.push((spot, self.row(item, online, now, now_ms)));
        }
        let repos = self.store.repos.iter().cloned();
        let order = repos
            .map(|repo| (GroupKind::Repo, repo))
            .chain(dirs.into_iter().map(|dir| (GroupKind::Dir, dir)))
            .chain([(GroupKind::Scratch, String::new())]);
        let mut groups: Vec<SessionGroup> = Vec::new();
        for (kind, key) in order {
            let spot = (kind, key);
            let sessions: Vec<SessionRow> = (rows.iter())
                .filter(|(at, _)| *at == spot)
                .map(|(_, row)| row.clone())
                .collect();
            let (kind, key) = spot;
            // 主机上同一个仓库登记了两次的只列一次
            if sessions.is_empty() || groups.iter().any(|g| g.kind == kind && g.key == key) {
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
            });
        }
        groups
    }

    /// 归档按仓库（目录）分组：「已归档」页。最近归档的那一组在前，临时会话合成一组放最后；组里新的
    /// 在前。和电脑版归档页同一个排法。
    pub fn archive_groups(&self) -> Vec<ArchiveGroup> {
        let mut archives: Vec<&Archived> = self.archives.iter().collect();
        archives.sort_by_key(|info| std::cmp::Reverse(info.ended));
        let presets = self.presets();
        let mut dirs: Vec<String> = Vec::new();
        let mut groups: Vec<ArchiveGroup> = Vec::new();
        for info in archives {
            let (kind, key) = self.place(&self.dir_of(&info.key, &info.cwd), &dirs);
            if kind == GroupKind::Dir && !dirs.contains(&key) {
                dirs.push(key.clone());
            }
            let mut row = archived_row(&self.machine, info, &presets);
            if !info.program.is_empty() {
                row.icon =
                    program_icon(&presets, std::slice::from_ref(&info.program)).unwrap_or_default();
                row.icon_color = icon_color(&row.icon, None);
            }
            row.runner =
                self.runner_mark(info.start.as_ref().and_then(|start| start.runner.as_ref()));
            match (groups.iter_mut()).find(|group| group.kind == kind && group.key == key) {
                Some(group) => group.rows.push(row),
                None => groups.push(ArchiveGroup {
                    name: self.name_of(kind, &key),
                    key,
                    kind,
                    rows: vec![row],
                }),
            }
        }
        // 稳定排序：临时会话挪到最后，别的先后不动
        groups.sort_by_key(|group| group.kind == GroupKind::Scratch);
        groups
    }

    /// 列表里全部会话的名字（终端、对话，定时任务开的也算）。
    pub fn keys(&self) -> Vec<String> {
        self.listed
            .iter()
            .map(|item| item.info.key.clone())
            .collect()
    }

    /// 主机推来的仓库、工作区、预设。
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// 新建会话能选的仓库：登记在主机上的，加上它的工作区里放着的（这台上的），再加上开过会话的别的
    /// 目录（首页按目录分的那几组）。
    pub fn repo_views(&self) -> Vec<RepoView> {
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
        let listed = paths.len();
        for item in self.shown() {
            add(&self.dir_of(&item.info.key, &item.info.cwd), &mut paths);
        }
        for info in &self.archives {
            add(&self.dir_of(&info.key, &info.cwd), &mut paths);
        }
        (paths.into_iter().enumerate())
            .map(|(ix, path)| RepoView {
                name: self.name_of(GroupKind::Repo, &path),
                spaces: match ix < listed {
                    true => self.spaces_with(&path),
                    false => Vec::new(),
                },
                path,
                listed: ix < listed,
            })
            .collect()
    }

    pub fn norm(&self, path: &str) -> String {
        let path = path.replace('\\', "/");
        let path = path.trim_end_matches('/');
        match self.windows {
            true => path.to_lowercase(),
            false => path.to_string(),
        }
    }

    pub fn same(&self, a: &str, b: &str) -> bool {
        self.norm(a) == self.norm(b)
    }

    pub fn name_of(&self, kind: GroupKind, key: &str) -> String {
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

    fn workspaces_with(&self, repo: &str) -> impl Iterator<Item = &Workspace> {
        self.store.workspaces.iter().filter(move |ws| {
            (ws.repos.iter()).any(|r| r.server.is_none() && self.same(&r.path, repo))
        })
    }

    fn workspace_of(&self, repo: &str) -> String {
        let first = self.workspaces_with(repo).next();
        first.map(|ws| ws.name.clone()).unwrap_or_default()
    }

    /// 仓库在哪几组里（[`RepoView::spaces`]）。
    fn spaces_with(&self, repo: &str) -> Vec<String> {
        let mine: Vec<String> = self.workspaces_with(repo).map(|ws| ws.id.clone()).collect();
        match mine.is_empty() {
            true => vec![LOOSE.to_string()],
            false => mine,
        }
    }
}

/// 这一次等待的印记（见 [`WaitingRow::mark`]）：在等的确认照它的编号；别的照停下的那一刻，主机的钟。
/// 主机没给的（旧版）只好用倒推的 `since`。
fn mark_of(info: &TermInfo, why: WaitWhy, ask: Option<&AskView>, since: u64) -> String {
    if let Some(ask) = ask {
        return format!("ask:{}", ask.id);
    }
    let at = match kind_of_info(info) {
        Kind::Agent(_) => info.work_at,
        Kind::Shell | Kind::Command => info.idle_at,
    };
    format!("{why:?}@{}", at.unwrap_or(since * 1000))
}

/// 待查看的原因、写的那一句、在等的确认（连着对话的）。说法同电脑版「待查看」通知的第二行。
fn why_of(info: &TermInfo, kind: Kind) -> (WaitWhy, String, Option<AskView>) {
    use fr_core::agent::{AskKind, Status};
    let say = |why: WaitWhy, text: &'static str| (why, tr(text).to_string(), None);
    match (info.talking(), info.hook) {
        (Some(brief), _) => match (brief.status, &brief.ask) {
            (Status::Waiting, Some(asked)) => {
                let items: Vec<_> = asked.item.iter().cloned().collect();
                let ctx = Ctx {
                    items: &items,
                    cwd: &info.cwd,
                    asked: &asked.ask.item,
                };
                let (why, text) = match &asked.ask.kind {
                    AskKind::Question { .. } => (WaitWhy::Question, tr("等待回答").to_string()),
                    AskKind::Plan { .. } => (WaitWhy::Ask, tr("等待确认计划").to_string()),
                    _ => (
                        WaitWhy::Ask,
                        match ctx.ask_doing(&asked.ask) {
                            Some(what) => tf!("等待确认 · {what}", what),
                            None => tr("等待确认").to_string(),
                        },
                    ),
                };
                let ask = crate::chat::ask_view(&ctx, brief.agent.label(), &asked.ask);
                (why, text, Some(ask))
            }
            (Status::Waiting, None) => say(WaitWhy::Ask, "等待确认"),
            _ => match brief.trouble(now_ms() / 1000) {
                Some(text) => (WaitWhy::Failed, text.to_string(), None),
                None => say(WaitWhy::Done, "有新回复"),
            },
        },
        (None, Some(HookState::Asking)) => match &info.told {
            Some(told) => {
                let why = match told.kind {
                    Some(term_status::Kind::Question) => WaitWhy::Question,
                    _ => WaitWhy::Ask,
                };
                let text = match told.msg.as_str() {
                    "" => told.needs().to_string(),
                    what => format!("{} · {what}", told.needs()),
                };
                (why, text, None)
            }
            None => say(WaitWhy::Ask, "等待确认"),
        },
        (None, Some(_)) => say(WaitWhy::Done, "有新回复"),
        (None, None) => {
            let wait = match kind {
                Kind::Agent(agent) => session_state::wait_after(agent.wait_minutes()),
                Kind::Shell | Kind::Command => session_state::QUIET,
            };
            let text = tf!("静默超过 {span}", span = session_state::span(wait));
            (WaitWhy::Quiet, text, None)
        }
    }
}

/// 认得出的程序画它的图标，别的按在跑什么画（AI 程序、命令、shell）。
fn tool_of(info: &TermInfo, kind: Kind) -> Tool {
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

/// 在跑的程序（进程名、命令）画哪个图标（同电脑版 `presets::program_icon`）：先按预设的命令认（第一个词是
/// 这个程序），用那个预设的图标；再按程序表认，用它的标志（内置的预设删了、手敲的 `claude` 也认得出）。
/// 认不出是 None。
pub fn program_icon(presets: &[fr_core::preset::Preset], programs: &[String]) -> Option<String> {
    programs.iter().find_map(|name| {
        let name = fr_core::preset::program_of(name);
        if name.is_empty() {
            return None;
        }
        (presets.iter())
            .find(|preset| fr_core::preset::program_of(&preset.run()) == name)
            .map(|preset| preset.icon.clone())
            .or_else(|| {
                (Program::by_bin(&name).and_then(|program| program.spec().logo)).map(str::to_string)
            })
            .filter(|icon| !icon.is_empty())
    })
}

/// 图标的颜色（同电脑版 `presets::color`）：挑了颜色的是 `hue<n>`；没挑的，程序的标志用程序表的颜色
/// （`#rrggbb`），黑白的标志是 `fg`（文字的颜色），线条图标是空的（次要文字的灰）。
pub fn icon_color(icon: &str, hue: Option<usize>) -> String {
    let program = Program::all().find(|program| program.logo == Some(icon));
    match (hue, program.map(|program| program.hue)) {
        (Some(hue), _) => format!("hue{}", hue % fr_core::chip::HUES),
        (None, Some(Some(hex))) => format!("#{hex:06x}"),
        (None, Some(None)) => "fg".to_string(),
        (None, None) => String::new(),
    }
}

/// 程序名 `program`（`pi`、`Gemini.exe`）是程序表里的哪家。
pub fn tool_named(program: &str) -> Option<Tool> {
    Program::by_bin(program.trim())
        .filter(|program| *program != Program::OTHER)
        .map(Tool::of)
}

fn archived_row(host: &str, info: &Archived, presets: &[fr_core::preset::Preset]) -> ArchivedRow {
    let tool = match tool_named(&info.program) {
        Some(tool) => tool,
        None if info.program.is_empty() => Tool::Shell,
        None => Tool::Command,
    };
    ArchivedRow {
        id: info.id.clone(),
        tool,
        icon: String::new(),
        icon_color: String::new(),
        title: fr_core::session_name::archived(info, presets),
        ended: info.ended,
        reason: info.reason_text().unwrap_or_default(),
        term: info.term.clone(),
        cwd: info.cwd.clone(),
        resume: can_continue(host, info),
        transcript: info.transcript(false).is_some(),
        talk_saved: info.switches(),
        chat_first: info.chat_first(),
        last: info.last.clone(),
        runner: None,
    }
}

/// 主机 `host` 上的归档能「继续」：认得出接着原来对话的命令的程序。
pub fn can_continue(host: &str, info: &Archived) -> bool {
    (info.resume.as_deref()).is_some_and(|id| {
        fr_core::preset::resume_command(host, &info.program, &info.program, id).is_some()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(term: &str, key: &str) -> TermInfo {
        TermInfo {
            term: term.into(),
            key: key.into(),
            alive: true,
            ..TermInfo::default()
        }
    }

    fn archived(id: &str, key: &str, ended: u64) -> Archived {
        Archived {
            id: id.into(),
            key: key.into(),
            ended,
            ..Archived::default()
        }
    }

    fn repos(list: &[&str]) -> Store {
        Store {
            repos: list.iter().map(|repo| repo.to_string()).collect(),
            ..Store::default()
        }
    }

    /// 选仓库时的分组：空着的工作区、没有的「未加入」都不列；一个工作区都没用上就不分组。
    #[test]
    fn 选仓库的分组_空着的不列() {
        use fr_core::store::{RepoRef, Workspace};
        let space = |id: &str, name: &str, repos: &[(&str, Option<&str>)]| Workspace {
            id: id.into(),
            name: name.into(),
            repos: (repos.iter())
                .map(|(path, server)| RepoRef {
                    server: server.map(str::to_string),
                    path: path.to_string(),
                })
                .collect(),
        };
        let shown = |store: &Store| -> Vec<(String, u32)> {
            let mut board = Board::new(false);
            board.set_store(store.clone());
            let groups = spaces_of(store, &board.repo_views());
            (groups.into_iter())
                .map(|one| (one.key, one.count))
                .collect()
        };
        let mut store = repos(&["/a", "/b", "/c"]);
        assert_eq!(shown(&store), []);
        // 别的主机上的仓库不在这里选：只有它们的工作区也算空着
        store.workspaces = vec![
            space("w1", "默认", &[]),
            space("w2", "别处", &[("/x", Some("s1"))]),
        ];
        assert_eq!(shown(&store), []);
        store
            .workspaces
            .push(space("w3", "产品", &[("/a", None), ("/b", None)]));
        store.workspaces.push(space("w4", "工具", &[("/b", None)]));
        let group = |key: &str, count: u32| (key.to_string(), count);
        let used = [group("", 3), group("w3", 2), group("w4", 1)];
        assert_eq!(shown(&store), [&used[..], &[group("-", 1)]].concat());
        store.workspaces[3].repos.push(RepoRef {
            server: None,
            path: "/c".into(),
        });
        let used = [group("", 3), group("w3", 2), group("w4", 2)];
        assert_eq!(shown(&store), used);
    }

    /// 没有钩子的程序（插件接进来的），对话在等确认：任务也标「等待确认」。
    #[test]
    fn 任务的终端_照连着的对话报状态() {
        use fr_core::agent::{Brief, Status};
        use fr_core::tasks::{Outcome, RunState};
        let mut board = Board::new(false);
        let run = Run {
            outcome: Outcome::Started,
            term: Some("t1".into()),
            ..Run::default()
        };
        for (status, wanted) in [
            (Status::Running, RunState::Running),
            (Status::Waiting, RunState::Asking),
            (Status::Idle, RunState::Done),
        ] {
            board.set_sessions(vec![TermInfo {
                talk: Some(Brief {
                    status,
                    ..Brief::default()
                }),
                ..session("t1", "/w/app")
            }]);
            let term = board.run_term("t1", true);
            let state = crate::tasks::run_state(&run, term.as_ref(), None, true);
            assert_eq!(state, wanted);
        }
    }

    #[test]
    fn 新建的对话_启动时就画它的图标_没起来的一直标着_看过不再算待处理() {
        use fr_core::agent::{Brief, Status};
        use fr_core::protocol::SessionStart;
        let info = |status, error: &str| TermInfo {
            programs: Some(Vec::new()),
            start: Some(SessionStart {
                command: "claude-work".into(),
                icon: "claude".into(),
                chat: true,
                ..Default::default()
            }),
            work_ms: (status == Status::Failed).then_some(1_000),
            talk: Some(Brief {
                agent: fr_core::program::Program::CLAUDE,
                status,
                error: error.into(),
                ..Brief::default()
            }),
            ..session("t1", "/work/a")
        };
        let mut board = Board::new(false);
        let row = |board: &Board| board.groups(true)[0].sessions[0].clone();
        board.set_sessions(vec![info(Status::Starting, "")]);
        let starting = row(&board);
        assert_eq!(starting.side.badge, "running");
        assert_eq!(
            (starting.icon.as_str(), starting.side.icon.as_str()),
            ("claude", "claude")
        );

        board.set_sessions(vec![info(Status::Failed, "没有这个镜像")]);
        let failed = row(&board);
        assert_eq!(failed.state, RowState::Failed);
        assert_eq!(
            (
                failed.side.badge.as_str(),
                failed.side.text.as_str(),
                failed.side.bold
            ),
            ("trouble", tr("启动失败"), true)
        );
        assert!(
            failed.side.tip.ends_with("没有这个镜像"),
            "{}",
            failed.side.tip
        );
        assert_eq!(board.counts(true), (1, 0));

        board.see("t1");
        let seen = row(&board);
        assert_eq!(
            (seen.side.badge.as_str(), seen.side.bold),
            ("trouble", false)
        );
        assert_eq!(board.counts(true), (0, 0));
    }

    #[test]
    fn 停在用量上限上的_写额度用完_重置以后不算() {
        use fr_core::agent::{Brief, Status};
        let info = |resets: u64| TermInfo {
            programs: Some(vec!["claude".into()]),
            work_ms: Some(1_000),
            talk: Some(Brief {
                agent: fr_core::program::Program::CLAUDE,
                status: Status::Idle,
                capped: Some(resets),
                ..Brief::default()
            }),
            ..session("t1", "/work/a")
        };
        let mut board = Board::new(false);
        let row = |board: &Board| board.groups(true)[0].sessions[0].clone();
        let now = now_ms() / 1000;
        board.set_sessions(vec![info(now + 600)]);
        let full = row(&board);
        assert_eq!(
            (full.state, full.status.as_str()),
            (RowState::Failed, tr("额度用完"))
        );
        let side = (full.side.cell.as_str(), full.side.tint.as_str());
        assert_eq!(
            (side, full.side.text.as_str()),
            (("word", "bad"), tr("额度用完"))
        );
        assert_eq!(board.counts(true), (1, 0));
        assert_eq!(board.waiting_rows("", "")[0].why, WaitWhy::Failed);
        // 重置过了：就是一条没看的新回复
        board.set_sessions(vec![info(now - 1)]);
        assert_eq!(row(&board).side.cell, "new");
        board.see("t1");
        assert_eq!(row(&board).side.cell, "logo");
    }

    #[test]
    fn 离开期间干过活的_ai_会话标出来_看过就去掉() {
        let ai = |term: &str, work_ms: u64| TermInfo {
            programs: Some(vec!["claude".into()]),
            work_ms: Some(work_ms),
            idle_ms: Some(work_ms),
            ..session(term, "/work/a")
        };
        let shell = TermInfo {
            idle_ms: Some(1_000),
            ..session("sh", "/work/a")
        };
        let mut board = Board::new(false);
        // 一分钟前离开：t1 10 秒前还在干活，t2 两分钟前就停了
        board.came_back(now_ms() - 60_000, true);
        board.set_sessions(vec![ai("t1", 10_000), ai("t2", 120_000), shell]);
        assert_eq!(board.away_count(true), 1);
        assert_eq!(board.away_count(false), 0);
        let look = |board: &Board, id: &str| {
            let groups = board.groups(true);
            let row = groups
                .iter()
                .flat_map(|group| &group.sessions)
                .find(|row| row.id == id);
            row.unwrap().side.clone()
        };
        let t1 = look(&board, "t1");
        assert_eq!(t1.badge, "unread");
        assert!(t1.bold);
        assert!(t1.tip.contains(tr("离开期间有更新")));
        // 只标一次：之后再推来的列表不再标
        board.see("t1");
        board.set_sessions(vec![ai("t1", 10_000), ai("t2", 120_000)]);
        assert_eq!(board.away_count(true), 0);
        assert!(!look(&board, "t1").tip.contains(tr("离开期间有更新")));
    }

    #[test]
    fn 别处看过的不提示_这边看过的告诉主机一次() {
        let ai = |work_ms: u64, seen_ms: Option<u64>| TermInfo {
            programs: Some(vec!["claude".into()]),
            work_ms: Some(work_ms),
            idle_ms: Some(work_ms),
            hook: Some(fr_core::protocol::HookState::Ready),
            seen_ms,
            ..session("t1", "/work/a")
        };
        let unread = |board: &Board| board.counts(true).1;
        // 离开期间做完、在别的电脑上看过了：不标、不提示
        let mut board = Board::new(false);
        board.came_back(now_ms() - 600_000, true);
        board.set_sessions(vec![ai(60_000, Some(30_000))]);
        assert_eq!((board.away_count(true), unread(&board)), (0, 0));
        assert!(board.tell_seen().is_empty(), "主机本来就知道");
        // 又做完一轮，没人看过
        board.set_sessions(vec![ai(5_000, Some(60_000))]);
        assert_eq!(unread(&board), 1);
        assert!(board.tell_seen().is_empty(), "这边也没看");
        // 在别的电脑上看了：跟着去掉
        board.set_sessions(vec![ai(6_000, Some(1_000))]);
        assert_eq!(unread(&board), 0);
        // 还在干活时看着：先不说；停下来以后看的才说，说一次
        board.set_sessions(vec![TermInfo {
            hook: Some(fr_core::protocol::HookState::Working),
            ..ai(0, Some(10_000))
        }]);
        board.see("t1");
        assert!(board.tell_seen().is_empty());
        board.set_sessions(vec![ai(0, Some(12_000))]);
        board.see("t1");
        assert_eq!(board.tell_seen(), ["t1"]);
        assert!(board.tell_seen().is_empty());
        assert_eq!(unread(&board), 0);
    }

    #[test]
    fn 开机以前_打开网页以前做完的_没看过的照样提示() {
        const YEARS: u64 = 10 * 365 * 24 * 3_600_000;
        let unread = |seen_ms: Option<u64>| {
            let mut board = Board::new(false);
            board.set_sessions(vec![TermInfo {
                programs: Some(vec!["claude".into()]),
                work_ms: Some(YEARS),
                idle_ms: Some(YEARS),
                hook: Some(fr_core::protocol::HookState::Done),
                seen_ms,
                ..session("t1", "/work/a")
            }]);
            board.counts(true).1
        };
        assert_eq!(unread(None), 1);
        assert_eq!(unread(Some(YEARS + 1_000)), 1, "看过以后又做完一轮");
        assert_eq!(unread(Some(YEARS - 1_000)), 0, "做完以后看过");
    }

    #[test]
    fn 设置里关了_离开期间停下的算看过() {
        let ai = TermInfo {
            programs: Some(vec!["claude".into()]),
            work_ms: Some(400_000),
            idle_ms: Some(400_000),
            ..session("t1", "/work/a")
        };
        let mut board = Board::new(false);
        board.came_back(now_ms() - 600_000, false);
        board.set_sessions(vec![ai]);
        assert_eq!(board.away_count(true), 0);
        assert!(board.seen.contains_key("t1"));
        assert!(board.tell_seen().is_empty(), "只是这边的设置");
    }

    #[test]
    fn 会话的编号_列表里不列的也在里面() {
        let mut board = Board::new(false);
        let ssh = TermInfo {
            kind: SessionKind::Ssh,
            ..session("t2", "")
        };
        board.set_sessions(vec![session("t1", "/work/a"), ssh]);
        assert_eq!(board.shown().count(), 1);
        assert_eq!(board.ids(), ["t1", "t2"]);
    }

    #[test]
    fn 首页只列有会话的组_只剩归档的不列() {
        let mut board = Board::new(false);
        board.set_store(repos(&["/work/a", "/work/b"]));
        board.set_sessions(vec![session("t1", "/work/b"), session("t2", "/tmp/dir")]);
        board.set_archives(vec![
            archived("x1", "/work/a", 10),
            archived("x2", "/work/b", 20),
            archived("x3", "/home/me/.kuai/sessions/one", 30),
        ]);
        let groups = board.groups(true);
        let shape: Vec<(GroupKind, &str, usize)> = groups
            .iter()
            .map(|group| (group.kind, group.key.as_str(), group.sessions.len()))
            .collect();
        // 登记的仓库在前，别的目录在后；/work/a 和临时会话只有归档，不列
        assert_eq!(
            shape,
            [
                (GroupKind::Repo, "/work/b", 1),
                (GroupKind::Dir, "/tmp/dir", 1)
            ]
        );
    }

    #[test]
    fn 主机断开时_连着对话的照旧是对话() {
        let mut board = Board::new(false);
        assert!(!board.arrived());
        board.set_sessions(Vec::new());
        assert!(board.arrived(), "一个会话都没有的也算收到了");
        board.set_sessions(vec![
            TermInfo {
                talk: Some(fr_core::agent::Brief::default()),
                ..session("t1", "/work/a")
            },
            session("t2", "/work/a"),
        ]);
        for online in [true, false] {
            let talks: Vec<_> = (board.groups(online).iter())
                .flat_map(|group| &group.sessions)
                .map(|row| (row.id.clone(), row.talk))
                .collect();
            assert_eq!(talks.len(), 2);
            for (id, talk) in talks {
                assert_eq!(talk, id == "t1", "{id} {online}");
            }
        }
    }

    #[test]
    fn 休眠归档不改变展示_画面往回翻得了的能切换_全屏的只显示对话() {
        use fr_core::protocol::{SessionStart, TermSlept};
        let slept = |term: &str, program: &str, full_screen| TermInfo {
            slept: Some(TermSlept {
                program: program.into(),
                full_screen,
                ..TermSlept::default()
            }),
            ..session(term, "/work/a")
        };
        let mut board = Board::new(false);
        board.set_sessions(vec![
            slept("t1", "claude", false),
            slept("t2", "claude", true),
            slept("t3", "bash", false),
        ]);
        let saved = |board: &Board, online| -> Vec<(String, bool, bool)> {
            let groups = board.groups(online);
            let mut rows: Vec<_> = (groups.iter().flat_map(|group| &group.sessions))
                .map(|row| (row.id.clone(), row.talk, row.talk_saved))
                .collect();
            rows.sort();
            rows
        };
        let row = |id: &str, talk_saved| (id.to_string(), false, talk_saved);
        assert_eq!(
            saved(&board, true),
            [row("t1", true), row("t2", false), row("t3", false)]
        );
        // 主机没连着读不到对话：不给切
        assert!(saved(&board, false).iter().all(|row| !row.2));

        let codex = |id: &str, ended, full_screen, chat| Archived {
            program: "codex".into(),
            resume: Some("s1".into()),
            full_screen,
            start: Some(SessionStart {
                chat,
                ..SessionStart::default()
            }),
            ..archived(id, "/work/a", ended)
        };
        board.set_archives(vec![
            codex("x1", 10, false, true),
            codex("x2", 20, true, false),
            archived("x3", "/work/a", 30),
        ]);
        let groups = board.archive_groups();
        let rows: Vec<_> = (groups[0].rows.iter())
            .map(|row| {
                (
                    row.id.as_str(),
                    row.transcript,
                    row.talk_saved,
                    row.chat_first,
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("x3", false, false, false),
                ("x2", true, false, false),
                ("x1", false, true, true),
            ]
        );
    }

    #[test]
    fn 新建会话能选的_登记的仓库和开过会话的目录分得开() {
        let mut board = Board::new(false);
        board.set_store(repos(&["/work/a"]));
        board.set_sessions(vec![session("t1", "/work/a"), session("t2", "/tmp/x")]);
        let views = board.repo_views();
        let views: Vec<(&str, bool)> = (views.iter())
            .map(|view| (view.path.as_str(), view.listed))
            .collect();
        assert_eq!(views, [("/work/a", true), ("/tmp/x", false)]);
    }

    #[test]
    fn 归档按仓库分组_最近归档的组在前_临时会话在最后() {
        // Windows 主机：同一个目录有几种写法
        let mut board = Board::new(true);
        board.set_store(repos(&["C:/work/a"]));
        board.set_archives(vec![
            archived("a1", "c:/work/a", 10),
            archived("t1", "C:/Users/me/.kuai/sessions/one", 50),
            archived("d1", "C:/other/dir", 30),
            archived("d2", "c:\\other\\DIR", 40),
            archived("a2", "C:/work/a", 20),
        ]);
        let groups = board.archive_groups();
        let shape: Vec<(GroupKind, &str, Vec<&str>)> = groups
            .iter()
            .map(|group| {
                let ids = group.rows.iter().map(|row| row.id.as_str()).collect();
                (group.kind, group.key.as_str(), ids)
            })
            .collect();
        assert_eq!(
            shape,
            [
                // 没登记的目录：键是先看到的那种写法
                (GroupKind::Dir, "c:\\other\\DIR", vec!["d2", "d1"]),
                // 登记的仓库：键是登记的写法
                (GroupKind::Repo, "C:/work/a", vec!["a2", "a1"]),
                (GroupKind::Scratch, "", vec!["t1"]),
            ]
        );
        assert_eq!(groups[0].name, "DIR");
        assert!(board.groups(true).is_empty(), "没有会话：首页不列组");
    }

    #[test]
    fn windows_主机上登记的仓库和会话名的写法不同_仍是同一组() {
        let mut board = Board::new(true);
        board.set_store(repos(&[
            "C:\\Users\\me\\work\\alpha",
            "C:\\Users\\me\\work\\beta",
        ]));
        board.set_sessions(vec![
            session("t2", "c:/users/me/work/alpha"),
            session("t3", "c:/users/me/work/alpha\u{1f}2"),
            TermInfo {
                cwd: "C:\\Users\\me\\work\\Notes".into(),
                ..session("t4", "c:/users/me/work/notes")
            },
        ]);
        let groups = board.groups(true);
        let shape: Vec<(GroupKind, &str, usize)> = groups
            .iter()
            .map(|group| (group.kind, group.key.as_str(), group.sessions.len()))
            .collect();
        assert_eq!(
            shape,
            [
                (GroupKind::Repo, "C:\\Users\\me\\work\\alpha", 2),
                // 没登记的目录：照开会话时的写法，不是会话名里改成小写的
                (GroupKind::Dir, "C:\\Users\\me\\work\\Notes", 1)
            ]
        );
        assert_eq!(groups[1].name, "Notes");
    }

    #[test]
    fn 待查看说清在等什么_对话的确认带上选项() {
        use crate::chat::AskViewKind;
        use fr_core::agent::{
            Ask, AskBrief, AskKind, Body, Brief, Choice, ChoiceKind, Item, Status,
        };
        let choice = |id: &str, kind| Choice::new(id, kind, "");
        let ask = Ask {
            id: "q1".into(),
            item: "c1".into(),
            what: None,
            later: false,
            screen: None,
            kind: AskKind::Approve {
                title: String::new(),
                detail: String::new(),
                choices: vec![
                    choice("yes", ChoiceKind::Allow),
                    choice("no", ChoiceKind::Deny),
                ],
                custom: false,
                terminal: false,
                code: false,
                row: false,
            },
        };
        let command = Item {
            id: "c1".into(),
            body: Body::Command {
                command: "npm test".into(),
                cwd: String::new(),
                detail: String::new(),
                output: String::new(),
                exit: None,
                background: false,
            },
            ..Default::default()
        };
        let chat = |term: &str, status: Status, ask: Option<AskBrief>, work: u64| TermInfo {
            cwd: "/w/app".into(),
            work_ms: Some(work),
            programs: Some(vec!["codex".to_string()]),
            talk: Some(Brief {
                agent: Program::CODEX,
                status,
                ask,
                ..Default::default()
            }),
            ..session(term, "/w/app")
        };
        let term = |term: &str, program: &str, idle: u64| TermInfo {
            idle_ms: Some(idle),
            work_ms: Some(idle),
            programs: Some(vec![program.to_string()]),
            ..session(term, "/w/app")
        };
        let mut board = Board::new(false);
        board.set_sessions(vec![
            chat(
                "a1",
                Status::Waiting,
                Some(AskBrief::of(&ask, &[command])),
                10_000,
            ),
            chat("a2", Status::Idle, None, 120_000),
            // 在别处答过了，钩子还报着等确认：照对话
            TermInfo {
                hook: Some(HookState::Asking),
                ..chat("a3", Status::Running, None, 0)
            },
            TermInfo {
                hook: Some(HookState::Asking),
                ..term("t1", "claude", 30_000)
            },
            TermInfo {
                hook: Some(HookState::Asking),
                told: match term_status::parse("state=blocked:kind=question:msg=5ZOq5LiA5Liq") {
                    Some(term_status::Report::Set(told)) => Some(told),
                    other => panic!("{other:?}"),
                },
                ..term("t5", "agy", 40_000)
            },
            term("t2", "opencode", 5 * 60_000),
            term("t3", "opencode", 30_000),
            TermInfo {
                idle_ms: Some(10 * 60_000),
                ..session("t4", "/w/app")
            },
        ]);
        let rows = board.waiting_rows("hub", "台式机");
        let shape: Vec<(&str, WaitWhy, &str)> = (rows.iter())
            .map(|row| (row.session.as_str(), row.why, row.text.as_str()))
            .collect();
        assert_eq!(
            shape,
            [
                ("a1", WaitWhy::Ask, "等待确认 · 运行 npm test"),
                ("a2", WaitWhy::Done, "有新回复"),
                ("t1", WaitWhy::Ask, "等待确认"),
                ("t5", WaitWhy::Question, "等待回答 · 哪一个"),
                ("t2", WaitWhy::Quiet, "静默超过 2 分钟"),
            ],
            "在干活的、没静默够的、shell 不算"
        );
        assert_eq!(
            (rows[0].host.as_str(), rows[0].place.as_str()),
            ("hub", "app")
        );
        let Some(AskView {
            id,
            kind: AskViewKind::Approve { allow, deny, .. },
            own: false,
            later: _,
        }) = &rows[0].ask
        else {
            panic!("对话的确认带上选项");
        };
        assert_eq!(id, "q1");
        assert_eq!(allow.as_ref().map(|c| c.id.as_str()), Some("yes"));
        assert_eq!(deny.as_ref().map(|c| c.id.as_str()), Some("no"));
        let needs: Vec<_> = rows.iter().map(|row| row.needs).collect();
        assert_eq!(
            needs,
            [true, false, true, true, false],
            "等确认的要处理，做完的是新回复"
        );
        assert_eq!(board.counts(true), (3, 2));

        // 列表的一行：要处理的写在等什么，新回复、闲着的写多久以前
        let groups = board.groups(true);
        let shape: Vec<(&str, RowState, &str)> = (groups[0].sessions.iter())
            .map(|row| (row.id.as_str(), row.state, row.status.as_str()))
            .collect();
        assert_eq!(
            shape,
            [
                ("a1", RowState::Waiting, "等待确认"),
                ("a2", RowState::Unread, "2 分钟前"),
                ("a3", RowState::Running, "运行中"),
                ("t1", RowState::Waiting, "等待确认"),
                ("t5", RowState::Waiting, "等待回答"),
                ("t2", RowState::Unread, "5 分钟前"),
                ("t3", RowState::Quiet, "刚刚"),
                ("t4", RowState::Quiet, "10 分钟前"),
            ]
        );

        // 看过的不再待查看；等确认的看过了也还在等
        board.see("a1");
        board.see("a2");
        let left: Vec<_> = (board.waiting_rows("hub", "台式机").into_iter())
            .map(|row| row.session)
            .collect();
        assert_eq!(left, ["a1", "t1", "t5", "t2"]);
    }

    /// 通知照印记认是不是同一次等待：同一次隔多久再收列表都一样，又停下一次就换。
    #[test]
    fn 同一次等待的印记一直一样() {
        let marks = |idle_at: u64, passed: u64| {
            let term = |id: &str, program: &str, hook| TermInfo {
                idle_ms: Some(passed),
                work_ms: Some(passed),
                idle_at: Some(idle_at),
                work_at: Some(idle_at),
                hook,
                programs: Some(vec![program.to_string()]),
                ..session(id, "/w/app")
            };
            let mut board = Board::new(false);
            board.set_sessions(vec![
                term("t1", "claude", Some(HookState::Asking)),
                term("t2", "opencode", None),
            ]);
            let rows = board.waiting_rows("hub", "台式机");
            rows.into_iter().map(|row| row.mark).collect::<Vec<_>>()
        };
        let first = marks(1_785_000_000_400, 300_000);
        assert_eq!(first, ["Ask@1785000000400", "Quiet@1785000000400"]);
        assert_eq!(marks(1_785_000_000_400, 300_700), first);
        assert_ne!(marks(1_785_000_100_000, 300_000), first);
    }

    #[test]
    fn 程序表里的程序按_id_画图标() {
        let tool = |id: &str| Tool::Program { id: id.into() };
        assert_eq!(tool_named("pi"), Some(tool("pi")));
        assert_eq!(tool_named("Gemini.exe"), Some(tool("gemini")));
        assert_eq!(tool_named("npm"), None);
        // 归档：表里的程序画它的，别的画命令
        let archived = |program: &str| Archived {
            program: program.into(),
            ..Default::default()
        };
        assert_eq!(archived_row("", &archived("pi"), &[]).tool, tool("pi"));
        assert_eq!(archived_row("", &archived("mine"), &[]).tool, Tool::Command);
    }
}
