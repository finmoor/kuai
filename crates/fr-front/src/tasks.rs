//! 定时任务：查看、启用、立即运行，看运行的回答、继续对话（原型第六版）。kuaid 推来整份任务和运行
//! 记录，运行的状态照电脑版（`fr_core::tasks::run_state`）用会话列表算。要人处理的只有等待确认、启动
//! 失败（[`fr_core::tasks::attention`]）；正常跑完的写「已完成」，任务开着「完成时通知」时只发通知。

use fr_core::i18n::tr;
use fr_core::protocol::HookState;
use fr_core::session_state::TermState;
use fr_core::task_text;
use fr_core::task_time::Times;
use fr_core::tasks::{self, Outcome, Run, RunLook, Task, TaskFile};
use fr_core::tf;

use crate::board::{Board, GroupKind, Tool, tool_named};
use crate::runner::{RunnerMark, Runners};
use crate::task_edit::{KindMark, Kit};
use crate::task_run::{self, AnswerView, ChainStep, Fact, Lost, RunStep};

/// 跑完的「完成时通知」留多久（之后不再算，通知收回）
const NOTICE_SECS: u64 = 24 * 3600;

/// 一个定时任务（任务页的卡片、详情页）。
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct TaskView {
    pub id: String,
    pub name: String,
    /// 每次运行发给程序的提示词；没有的是空的
    pub prompt: String,
    pub enabled: bool,
    /// 什么时候运行，按我的时区写（「每天 02:00」）
    pub schedule: String,
    /// 主机那边是几点（「主机 前一天 17:00」）；一样的、换不了的是空的
    pub schedule_host: String,
    /// 不按我的时区运行的：「按主机时区」；按我的是空的
    pub schedule_by: String,
    /// 在哪运行：仓库的名字，没选仓库的写「不选仓库」
    pub place: String,
    /// 运行的程序（预设的名字）
    pub program: String,
    pub tool: Tool,
    /// 下一次，按我的时区写（「明天 02:00」）；暂停了、不会再运行的是空的
    pub next: String,
    /// 下一次主机那边是几点（「主机 12-30 17:00」）；一样的是空的
    pub next_host: String,
    /// 要人处理的运行有几次（等待确认、启动失败）
    pub attention: u32,
    /// 新的在前
    pub runs: Vec<RunView>,
    /// 预设的图标和颜色（同网页 `IconView` 的 `color`：`hue<n>`、`#rrggbb`、`fg`，空的是次要文字色）
    pub icon: String,
    pub icon_color: String,
    /// 不按时间运行（只手动、只由触发器）
    pub manual: bool,
    /// 挂着触发器
    pub event: bool,
    /// 下一次是多久以后（「21 小时后」）；暂停了、不会再运行的是空的
    pub next_until: String,
    /// 卡片右上角（同电脑版 `render_card`）：运行中、待查看那次的状态、已暂停，别的是多久以后；
    /// `badge_tone` 是颜色（`acc`、`warn`、`ok`、`bad`、`mute`），`badge_dot` 画小圆点
    pub badge: String,
    pub badge_tone: String,
    pub badge_dot: bool,
    /// 有一次正在运行
    pub running: bool,
    /// 没选仓库
    pub in_task_dir: bool,
    /// 卡片上的位置：仓库名，没选仓库的是「任务目录」
    pub short_place: String,
    /// 详情「位置」：仓库名，没选仓库的是任务目录
    pub location: String,
    pub worktree: bool,
    /// 详情：终端预设、模型（空的是按程序设置）、思考深度、需要确认时、运行前检查；`custom` 时前三样由命令指定
    pub preset: String,
    pub model: String,
    pub custom: bool,
    pub effort: String,
    pub confirm: String,
    pub check: String,
    /// 「将运行」：显示的命令、整行（悬停看）、提示词怎么交、运行结束即退出
    pub command: String,
    pub command_line: String,
    pub prompt_chip: String,
    pub exits: bool,
    /// 交互的 AI 程序：闲置结束，没有「保留会话」
    pub stays: bool,
    /// 「运行记录」旁的说明
    pub keep_note: String,
    /// 没有运行记录时写的
    pub empty_note: String,
    /// 运行内容：「插件/编号」，空的是 AI 程序；不是 AI 程序的 `mark` 是它的图标，`preset` 是它的名字
    pub job: String,
    pub mark: KindMark,
    /// 用着的插件停用、卸载了的，见 [`task_run::lost`]
    pub lost: Vec<Lost>,
    /// 插件带来的种类填了的几样
    pub facts: Vec<Fact>,
    /// 设了的收场规则
    pub rules: Vec<Fact>,
    /// 「步骤」一行；没设步骤的是空的
    pub chain: Vec<ChainStep>,
    /// 在哪个运行环境里运行；在主机上的没有
    pub runner: Option<RunnerMark>,
}

/// 一次运行（详情页的运行记录、运行页）。
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RunView {
    pub id: String,
    /// 本该运行的时间（「今天 02:00」），按我的时区
    pub at: String,
    /// 那时主机是几点（「主机 12-30 17:00」）；一样的是空的
    pub at_host: String,
    pub state: RunState,
    /// 状态写成的字（「已完成」）
    pub label: String,
    /// 还没跑完，自己会接着跑（在跑，在等代理、额度重置）
    pub going: bool,
    /// 要人处理（等待确认，最近一次启动失败）
    pub attention: bool,
    /// 用了多久（「5 分 48 秒」）；没记的是空的
    pub took: String,
    /// 最后要紧的一行；跳过、失败的是原因
    pub last: String,
    /// 会话还开着：它的编号，点开进它的终端
    pub term: Option<String>,
    /// 结束了、存着最后的画面
    pub screen: bool,
    /// 跑完了、读得出它的对话（`term.transcript`）：手机的运行页先显示对话
    pub answer: bool,
    /// 存下的画面和对话能切换着看（[`tasks::Run::switches`]）
    pub talk_saved: bool,
    /// 能「继续对话」
    pub can_continue: bool,
    /// 交互的 AI 程序不能继续对话的原因；能的、不是 AI 程序的是空的
    pub no_continue: String,
    /// 「继续对话」开的对话会话还在、算这次运行的：运行页原地是它，接着聊
    pub chat: Option<String>,
    /// 还开着的会话（`chat`，没有就是 `term`）连着对话：能看对话页，也能看终端。不能开成对话的、休眠了的
    /// 是终端
    pub live_talk: bool,
    /// 它休眠了，存下的画面和对话能切换着看
    pub live_saved: bool,
    /// 它的对话能导出
    pub live_export: bool,
    /// 那个对话会话转成了普通会话、还在：「打开对话」到会话列表里看它
    pub moved_chat: Option<String>,
    /// 运行记录（同电脑版 `render_runs`）：实际开始的时刻（没记的是本该运行的）、「补运行」「手动」
    pub started: String,
    /// 那时主机是几点；一样的是空的
    pub started_host: String,
    pub trigger: String,
    /// 「用时」一栏：等代理的是已等多久，没记的是「—」
    pub took_cell: String,
    /// 状态的颜色（`acc`、`warn`、`ok`、`bad`、`mute`）；结束、跳过、转走的是空心点
    pub tone: String,
    pub hollow: bool,
    /// 「最后一行」一栏和颜色（空的是正文色）
    pub line: String,
    pub line_tone: String,
    /// 工作树：`live`、`changed`（`changes` 个文件有改动）、`kept`、`gone`；没有是空的
    pub tree: String,
    pub tree_path: String,
    pub changes: u32,
    /// 行尾：`open`（打开）、`cancel`（取消等代理）、`session`（打开会话）、`view`（查看）；没有是空的
    pub action: String,
    /// 转成了普通会话、还在的终端
    pub session: Option<String>,
    /// 运行页顶上：「用时 …」「已运行 …」
    pub elapsed: String,
    pub ended: bool,
    /// 结束了的横幅上的说明（「· 闲置 10 分钟后结束」「· 不能继续的原因」）
    pub ended_note: String,
    /// 结束了还留着的工作树（「打开工作树」）
    pub kept_tree: Option<String>,
    /// 运行的是 AI 程序，不是命令
    pub ai: bool,
    /// 各步的结果，运行内容也算一步；没设步骤的是空的。先看第 `look` 个
    pub steps: Vec<RunStep>,
    pub look: u32,
    /// 各步合起来的一句（「5 步均已完成」）
    pub steps_text: String,
    /// 有网页可看的那步：它的话（「已创建合并请求 !128」）、网址
    pub link: String,
    pub link_url: String,
    /// 失败的是哪一步（「npm test」）
    pub failed: String,
    /// 顶上提醒的一句：回答的时限、额度什么时候重置、什么时候重试
    pub notice: String,
    /// 等着的重试（「14:30 重试」）
    pub retry: String,
    /// `task.cancel` 停得下什么：`run`、`now`、`after`、`retry`；没有是空的
    pub cancel: String,
    /// 失败的那一步能重试（`task.redo`）
    pub redo: bool,
    /// 自动回答过的
    pub answers: Vec<AnswerView>,
    /// 这次在哪个运行环境里；在主机上的没有
    pub runner: Option<RunnerMark>,
    /// 能转为普通会话
    pub can_detach: bool,
}

/// 一次运行现在怎么样（`fr_core::tasks::RunState`，电脑版同一套）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Running,
    /// 程序在等人确认
    Asking,
    /// 程序停下了，会话还开着
    Done,
    /// 会话结束了
    Ended,
    /// 主机没连着，不知道
    Unknown,
    /// 会话转成了普通会话，在会话列表里
    Detached,
    Skipped,
    Failed,
    /// 在等主机的代理就绪，还没开终端
    Proxy,
    /// 运行前、运行后有一步失败了
    StepFailed,
    /// 命令的退出码不是 0，AI 程序报错
    RunFailed,
    /// 等人回答等到了时限
    Timeout,
    /// 常驻进程断了，不知道做到哪了
    Interrupted,
    /// 用户停下的
    Stopped,
    /// 额度用完了，在等重置
    Quota,
}

impl From<tasks::RunState> for RunState {
    fn from(state: tasks::RunState) -> RunState {
        match state {
            tasks::RunState::Running => RunState::Running,
            tasks::RunState::Asking => RunState::Asking,
            tasks::RunState::Done => RunState::Done,
            tasks::RunState::Ended => RunState::Ended,
            tasks::RunState::Unknown => RunState::Unknown,
            tasks::RunState::Detached => RunState::Detached,
            tasks::RunState::Skipped => RunState::Skipped,
            tasks::RunState::Failed => RunState::Failed,
            tasks::RunState::Proxy => RunState::Proxy,
            tasks::RunState::StepFailed => RunState::StepFailed,
            tasks::RunState::RunFailed => RunState::RunFailed,
            tasks::RunState::Timeout => RunState::Timeout,
            tasks::RunState::Interrupted => RunState::Interrupted,
            tasks::RunState::Stopped => RunState::Stopped,
            tasks::RunState::Quota => RunState::Quota,
        }
    }
}

/// 一次运行开的终端在会话列表里的样子（[`Board::run_term`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunTerm {
    pub state: TermState,
    /// 程序自己报的（[`fr_core::session_state::reported`]）
    pub hook: Option<HookState>,
    /// 在手机上看过它最近一次输出以后的样子
    pub seen: bool,
    /// 屏幕上最后一行
    pub last: String,
}

/// 这次运行现在怎么样。`term`：它的终端在会话列表里的样子（不在是 None）；`chat`：它名下接着聊的
/// 对话会话报的状态（[`Board::run_chat`]）；`online`：主机连着。
pub fn run_state(
    run: &Run,
    term: Option<&RunTerm>,
    chat: Option<fr_core::agent::Status>,
    online: bool,
) -> tasks::RunState {
    let look = term.map(|term| RunLook {
        state: term.state,
        hook: term.hook,
        seen: term.seen,
    });
    tasks::run_state(run, look, chat, online)
}

/// 任务运行的程序画哪个图标。
pub fn tool_of(task: &Task) -> Tool {
    let command = task.program_command();
    match tool_named(&fr_core::preset::program_of(command)) {
        Some(tool) => tool,
        None if command.trim().is_empty() => Tool::Shell,
        None => Tool::Command,
    }
}

/// 任务在哪运行：仓库的名字，没选仓库的写「不选仓库」。
pub fn place_of(board: &Board, task: &Task) -> String {
    match task.in_task_dir() {
        true => tr("不选仓库").to_string(),
        false => board.name_of(GroupKind::Repo, &task.repo),
    }
}

/// 跑完的时刻（1970 年以来的秒数）：开始加用时；还没记用时的是 None。
pub fn done_at(run: &Run) -> Option<u64> {
    run.seconds.map(|took| run.started + took)
}

/// 开着「完成时通知」（`notify_done`）的任务刚跑完的这一次（只发通知，不算要人处理）。`now`：现在（秒）。
pub fn notice(notify_done: bool, run: &Run, state: tasks::RunState, now: u64) -> bool {
    notify_done
        && state.finished()
        && done_at(run).is_some_and(|at| now.saturating_sub(at) < NOTICE_SECS)
}

/// 任务页要的全部任务（`online`：主机连着）：有要人处理的排前面。
pub fn views(board: &Board, file: &TaskFile, online: bool) -> Vec<TaskView> {
    if file.tasks.is_empty() {
        return Vec::new();
    }
    let times = file.clock.as_ref().map(Times::new);
    let kit = Kit::of(board.machine());
    let presets = board.presets();
    let runners = Runners::of(board.machine());
    let mut views: Vec<TaskView> = file
        .tasks
        .iter()
        .map(|task| {
            let job = task.job.as_ref().map_or("", |job| job.job.as_str());
            let runner = task.runner_in(&presets);
            let preset = preset_name(&kit, task);
            let program = program_name(&kit, task);
            let place = Place {
                board,
                file,
                kit: &kit,
                times: times.as_ref(),
                online,
            };
            let runs: Vec<RunView> = file
                .runs_of(&task.id)
                .map(|run| place.run_view(task, run, &program))
                .collect();
            let zone = times.as_ref().map(|times| times.zone(&task.zone));
            let zoned = times.as_ref().zip(zone.as_ref());
            // 下一次是哪一刻
            let next = (times.as_ref()).and_then(|times| Some((times, times.next(task)?)));
            // 卡片右上角：最近一次没跑完、要人处理的那次的状态，不然已暂停、多久以后（同电脑版）
            let latest = runs.iter().find(|run| run.going || run.attention);
            let (badge, badge_tone, badge_dot) = match latest {
                Some(run) => (run.label.clone(), run.tone.clone(), true),
                None if !task.enabled => (tr("已暂停").to_string(), "mute".into(), false),
                None => match next {
                    Some((times, next)) => (times.until(next), "mute".into(), false),
                    None => (String::new(), "mute".into(), false),
                },
            };
            let in_model = task
                .program()
                .and_then(|program| program.effort_in_model(&task.model));
            TaskView {
                id: task.id.clone(),
                name: task.name.clone(),
                prompt: task.prompt.trim().to_string(),
                enabled: task.enabled,
                schedule: match &times {
                    Some(times) => times.runs(task),
                    None => task_text::runs(&task.schedule, task.on.is_some()),
                },
                schedule_host: zoned
                    .and_then(|(times, zone)| times.host_runs(&task.schedule, zone))
                    .unwrap_or_default(),
                schedule_by: zoned
                    .and_then(|(times, zone)| times.by(&task.schedule, zone))
                    .unwrap_or_default(),
                place: place_of(board, task),
                lost: task_run::lost(&kit, &runners, task, runner.as_ref()),
                facts: task_run::facts(&kit, task),
                rules: task_run::rules(task),
                chain: task_run::chain(&kit, task, &program),
                runner: board.runner_mark(runner.as_ref()),
                job: job.to_string(),
                mark: kit.job_mark(job),
                program,
                tool: tool_of(task),
                next: next.map_or_else(String::new, |(times, next)| times.when(next)),
                next_host: next
                    .and_then(|(times, next)| times.clocks.host_said(next))
                    .unwrap_or_default(),
                attention: runs.iter().filter(|run| run.attention).count() as u32,
                icon: task.preset.icon.clone(),
                icon_color: crate::board::icon_color(&task.preset.icon, task.preset.hue),
                event: task.on.is_some(),
                manual: matches!(task.schedule, fr_core::schedule::Schedule::Manual),
                next_until: next.map_or_else(String::new, |(times, next)| times.until(next)),
                badge,
                badge_tone,
                badge_dot,
                running: runs.iter().any(|run| run.going),
                in_task_dir: task.in_task_dir(),
                short_place: match task.in_task_dir() {
                    true => tr("任务目录").to_string(),
                    false => board.name_of(GroupKind::Repo, &task.repo),
                },
                location: match task.in_task_dir() {
                    true => task_text::task_dir(&task.dir),
                    false => board.name_of(GroupKind::Repo, &task.repo),
                },
                worktree: task.worktree.is_some(),
                preset,
                model: task.model.clone(),
                custom: task.custom,
                effort: task_text::effort(in_model.unwrap_or(&task.effort)),
                confirm: task_text::confirm(task.confirm).to_string(),
                check: task.check.clone(),
                command: match task_run::command_of(task) {
                    Some(line) => line.into_owned(),
                    None => fr_core::task::shown_command(&task.launch.command),
                },
                command_line: match &task.job {
                    Some(job) => job.line().trim().to_string(),
                    None => task.launch.line(fr_core::task::Shell::Posix),
                },
                prompt_chip: match task.launch.prompt {
                    fr_core::task::PromptVia::Arg => task_text::prompt_chip(&task.launch),
                    fr_core::task::PromptVia::Paste => tr("提示词粘贴为首条消息").to_string(),
                },
                exits: task.launch.exits,
                stays: task.stays(),
                keep_note: keep_note(task),
                // 没连着时程序会先问信任目录（同电脑版）
                empty_note: match task.program().is_some_and(|program| program.asks_trust())
                    && !online
                {
                    true => tr("暂无运行记录。首次运行可能需要确认信任目录。").to_string(),
                    false => tr("暂无运行记录").to_string(),
                },
                runs,
            }
        })
        .collect();
    views.sort_by_key(|view| view.attention == 0);
    views
}

/// 信息卡上运行内容叫什么：预设的名字，不是 AI 程序的写种类。
pub fn preset_name(kit: &Kit, task: &Task) -> String {
    match &task.job {
        None => task.preset.name.clone(),
        Some(job) => kit.job_name(&job.job),
    }
}

/// 步骤里运行内容叫什么：同 [`preset_name`]；没有的写程序，认不出的（自定义命令）写命令本身。
pub fn program_name(kit: &Kit, task: &Task) -> String {
    match (preset_name(kit, task).trim(), task.program()) {
        ("", Some(program)) => program.name.to_string(),
        ("", None) => task.program_command().trim().to_string(),
        (name, _) => name.to_string(),
    }
}

/// 运行记录旁的说明。
pub fn keep_note(task: &Task) -> String {
    match (task.keep, task.worktree.is_some()) {
        _ if task.job.is_some() => String::new(),
        (_, false) if task.stays() => {
            tr("回答完闲置 10 分钟后结束程序，仅保留最终画面，可继续对话。").to_string()
        }
        (_, true) if task.stays() => tr(
            "回答完闲置 10 分钟后结束程序，仅保留最终画面，可继续对话。删除会话时一并删除无改动的工作树。",
        )
        .to_string(),
        (0, false) => tr("保留全部运行会话。").to_string(),
        (0, true) => tr("保留全部运行会话；删除会话时一并删除无改动的工作树。").to_string(),
        (n, false) => tf!("保留最近 {n} 次运行的会话，更早的仅保留最终画面。", n),
        (n, true) => tf!(
            "保留最近 {n} 次运行的会话，更早的仅保留最终画面。删除会话时一并删除无改动的工作树。",
            n
        ),
    }
}

/// 状态的颜色（`acc`、`warn`、`ok`、`bad`、`mute`）。
pub fn tone_of(state: tasks::RunState) -> &'static str {
    match state {
        tasks::RunState::Running => "acc",
        tasks::RunState::Asking
        | tasks::RunState::Proxy
        | tasks::RunState::Quota
        | tasks::RunState::Timeout => "warn",
        state if state.finished() => "ok",
        state if state.failed() => "bad",
        _ => "mute",
    }
}

/// 几个任务最近一次没成、要人处理（左栏「定时任务」右边的「N 个失败」）。`state` 给一次运行现在的状态。
pub fn failures(file: &TaskFile, state: impl Fn(&Run) -> tasks::RunState) -> usize {
    let failed = |task: &Task| {
        let shown = |run: &Run| {
            let state = state(run);
            (state.going() || tasks::attention(file, run, state)).then_some(state)
        };
        (file.runs_of(&task.id).find_map(shown)).is_some_and(|state| tone_of(state) == "bad")
    };
    file.tasks.iter().filter(|task| failed(task)).count()
}

/// 状态前面是空心点：结束、跳过、转走、超时的。
pub fn hollow(state: tasks::RunState) -> bool {
    matches!(
        state,
        tasks::RunState::Ended
            | tasks::RunState::Skipped
            | tasks::RunState::Detached
            | tasks::RunState::Timeout
            | tasks::RunState::Stopped
    )
}

/// 不是按时间运行的，运行记录里写怎么来的；按时间的是空的。
pub fn trigger_text(run: &Run) -> String {
    match run.trigger {
        tasks::Trigger::CatchUp => tr("补运行").to_string(),
        tasks::Trigger::Manual => tr("手动").to_string(),
        // 触发器叫起来的：写它说的原因
        tasks::Trigger::Event if !run.cause.is_empty() => run.cause.clone(),
        tasks::Trigger::Event => tr("事件触发").to_string(),
        tasks::Trigger::Retry => tf!("第 {n} 次重试", n = run.attempt),
        tasks::Trigger::Scheduled => String::new(),
    }
}

/// 运行记录的行尾：`open`（打开）、`cancel`（取消等代理）、`session`（打开会话）、`view`（查看）；没有是
/// 空的。`opens`：终端或接着聊的对话还开着；`session`：转成的普通会话还在。
pub fn action(
    run: &Run,
    state: tasks::RunState,
    online: bool,
    opens: bool,
    session: bool,
) -> &'static str {
    let shown = run.ended.is_some() && run.screen || run.talk().is_some();
    let shown = state.over() && shown;
    match state {
        _ if opens => "open",
        tasks::RunState::Proxy => "cancel",
        tasks::RunState::Detached if session => "session",
        _ if online && run.outcome == Outcome::Waiting && !run.steps.is_empty() => "open",
        // 没存画面的也看得到各步怎么样
        _ if online && (shown || run.steps.iter().any(|step| step.started.is_some())) => "view",
        _ => "",
    }
}

/// 实际开始的时刻（没记的是计划的）。
pub fn started_at<'a>(run: &Run, times: Option<&'a Times>) -> Option<(&'a Times, i64)> {
    let times = times?;
    Some(match i64::try_from(run.started) {
        Ok(at) if at > 0 => (times, at),
        _ => (times, times.secs_of(&run.at)),
    })
}

/// 运行记录的「最后一行」和颜色（空的是正文色）。
pub fn last_line(
    run: &Run,
    state: tasks::RunState,
    times: Option<&Times>,
) -> (String, &'static str) {
    // 失败的那一步，前面的小牌写了是哪一步
    let failed = task_run::failed_step(run);
    match state {
        tasks::RunState::Proxy => (
            tf!(
                "无法连接 {proxy}",
                proxy = run
                    .wait
                    .as_ref()
                    .map(|wait| wait.proxy.as_str())
                    .unwrap_or_default()
            ),
            "mute",
        ),
        tasks::RunState::Skipped => (task_text::reason(&run.reason), "mute"),
        // 屏幕最后一行是程序的状态栏，不说明什么
        tasks::RunState::Quota => (task_run::notice(run, state, times), ""),
        // 前面的小牌写了是哪一步
        tasks::RunState::StepFailed if failed.is_some_and(|step| !step.message.is_empty()) => (
            (failed.map(|step| task_text::reason(&step.message))).unwrap_or_default(),
            "bad",
        ),
        tasks::RunState::Timeout if !run.asked.is_empty() => {
            let what = run.asked.lines().next().unwrap_or_default();
            (tf!("曾等待确认：{what}", what), "")
        }
        tasks::RunState::Asking if !run.asked.is_empty() => {
            (run.asked.lines().next().unwrap_or_default().to_string(), "")
        }
        state if state.failed() && !run.reason.is_empty() => {
            (task_text::reason(&run.reason), "bad")
        }
        // 命令的、检查网址这类的，原因在最后一行
        tasks::RunState::RunFailed => (run.last.clone(), "bad"),
        // 运行了但要人处理（信任没写上、提示词没送到）：写原因
        _ if !run.reason.is_empty() => (task_text::reason(&run.reason), "warn"),
        _ => (run.last.clone(), ""),
    }
}

/// 运行页顶上的用时：停下过就是记下的用时，还在干的写已经运行了多久；没运行起来的是空的。中途断过、接着跑的写明。
pub fn elapsed(task: &Task, run: &Run, state: tasks::RunState) -> String {
    let took = took(task, run, state);
    match run.cuts > 0 && !took.is_empty() {
        true => format!("{took} · {}", tr("曾中断，已自动继续")),
        false => took,
    }
}

fn took(task: &Task, run: &Run, state: tasks::RunState) -> String {
    // 运行内容结束了、后面的步骤还在做的，接着算
    match run.seconds.filter(|_| !state.unfinished()) {
        Some(seconds) => {
            let took = tf!("用时 {took}", took = task_text::duration(seconds));
            // 没有步骤的命令，别处看不到退出码
            match run.exit.filter(|_| state == tasks::RunState::RunFailed) {
                Some(code) if run.steps.is_empty() && task_run::command_of(task).is_some() => {
                    format!("{} · {took}", tf!("退出码 {code}", code))
                }
                _ => took,
            }
        }
        None if matches!(run.outcome, Outcome::Skipped | Outcome::Failed) => String::new(),
        None => tf!(
            "已运行 {took}",
            took = task_text::duration(now_secs().saturating_sub(run.started))
        ),
    }
}

/// 这次运行的程序能接着聊（结束以后「继续对话」）。
fn interactive(task: &Task, run: &Run) -> bool {
    match run.launch.is_empty() {
        false => run.stays,
        true => task.stays(),
    }
}

/// 结束了的横幅上的说明：为什么结束，不能继续对话的为什么。
pub fn ended_note(task: &Task, run: &Run) -> String {
    let mut note = match run.idle_closed {
        true => tr("· 闲置 10 分钟后结束").to_string(),
        false => String::new(),
    };
    if run.end == Some(fr_core::steps::End::Timeout) && !run.reason.is_empty() {
        note = format!("· {}", task_text::reason(&run.reason));
    }
    if let (Err(why), true) = (tasks::continue_target(run), interactive(task, run)) {
        let why = format!("· {why}");
        note = match note.is_empty() {
            true => why,
            false => format!("{note} {why}"),
        };
    }
    note
}

fn now_secs() -> u64 {
    crate::board::now_ms() / 1000
}

/// 算一台主机上的运行记录要的。
struct Place<'a> {
    board: &'a Board,
    file: &'a TaskFile,
    kit: &'a Kit,
    times: Option<&'a Times>,
    online: bool,
}

impl Place<'_> {
    fn run_view(&self, task: &Task, run: &Run, program: &str) -> RunView {
        run_view(self, task, run, program)
    }
}

fn run_view(at: &Place, task: &Task, run: &Run, program: &str) -> RunView {
    let Place {
        board,
        file,
        kit,
        times,
        online,
    } = *at;
    let term = run
        .term
        .as_deref()
        .and_then(|id| board.run_term(id, online));
    let state = run_state(run, term.as_ref(), board.run_chat(run), online);
    // 接着聊的对话：会话列表里还有它才算（结束了的 kuaid 过一会儿清掉记录）
    let chat = (run.chat.clone()).filter(|chat| board.info(chat).is_some());
    let last = match state {
        tasks::RunState::Skipped => task_text::reason(&run.reason),
        state if state.failed() && !run.reason.is_empty() => task_text::reason(&run.reason),
        // 会话还开着：屏幕上现在的最后一行；AI 助手的那一行是状态栏，写它的回复
        _ => match term.as_ref().filter(|term| !term.last.is_empty()) {
            Some(term) if run.enterable(state) && !run.replied => term.last.clone(),
            _ => run.last.clone(),
        },
    };
    let interactive = interactive(task, run);
    let shell = (run.term.clone()).filter(|_| run.enterable(state));
    let live = (chat.as_ref().filter(|_| !run.chat_free))
        .or(shell.as_ref())
        .and_then(|id| board.info(id));
    let target = tasks::continue_target(run);
    let started = run.outcome == Outcome::Started && !run.detached;
    // 接着聊的对话还在、会话还开着的能打开；结束了、存了画面的能查看（同电脑版）
    let chatting = run
        .own_chat()
        .is_some_and(|chat| board.info(chat).is_some());
    let opens = (run.enterable(state) || chatting) && online;
    let session = (run.term.clone())
        .filter(|term| state == tasks::RunState::Detached && board.info(term).is_some());
    let ran = (program, task_run::is_ai(task, run));
    let steps = task_run::run_steps(kit, task, run, state, board.run_chat(run), ran.0);
    let failed = task_run::failed_step(run);
    let link = (run.steps.iter()).rfind(|step| !step.url.is_empty());
    let action = action(run, state, online, opens, session.is_some());
    let (line, line_tone) = last_line(run, state, times);
    let planned = times.map(|times| (times, times.secs_of(&run.at)));
    let (tree, changes) = match (&run.worktree, run.changes) {
        (None, _) => ("", 0),
        (Some(_), Some(n)) if n > 0 => ("changed", n),
        (Some(_), Some(_)) => ("gone", 0),
        // 结束了却没记成删了：读不出有没有改动、没删掉，留着
        (Some(_), None) if run.ended.is_some() && !run.detached => ("kept", 0),
        (Some(_), None) => ("live", 0),
    };
    RunView {
        started: match started_at(run, times) {
            Some((times, at)) => times.when(at),
            None => task_text::short_when(&run.at, None),
        },
        started_host: started_at(run, times)
            .and_then(|(times, at)| times.clocks.host_said(at))
            .unwrap_or_default(),
        trigger: trigger_text(run),
        took_cell: match (&run.wait, run.seconds) {
            (Some(wait), _) => {
                task_text::duration(crate::board::now_ms().saturating_sub(wait.since) / 1000)
            }
            (None, Some(seconds)) if !state.unfinished() => task_text::duration(seconds),
            _ => "—".to_string(),
        },
        tone: tone_of(state).to_string(),
        hollow: hollow(state),
        line,
        line_tone: line_tone.to_string(),
        tree: tree.to_string(),
        tree_path: run.worktree.clone().unwrap_or_default(),
        changes,
        action: action.to_string(),
        session,
        elapsed: elapsed(task, run, state),
        ended: run.ended.is_some(),
        ended_note: ended_note(task, run),
        kept_tree: (run.worktree.clone()).filter(|_| run.ended.is_some() && run.changes != Some(0)),
        id: run.id.clone(),
        at: match planned {
            Some((times, at)) => times.when(at),
            None => task_text::short_when(&run.at, None),
        },
        at_host: planned
            .and_then(|(times, at)| times.clocks.host_said(at))
            .unwrap_or_default(),
        state: state.into(),
        label: state.label().to_string(),
        going: state.going(),
        attention: tasks::attention(file, run, state),
        // 还没完的（停下过又接着干、在等人确认）：记下的是上次停下时的
        took: (run.seconds.filter(|_| !state.unfinished()))
            .map(task_text::duration)
            .unwrap_or_default(),
        last,
        live_talk: live.is_some_and(|info| info.talking().is_some()),
        live_saved: online
            && live.is_some_and(|info| info.slept.as_ref().is_some_and(|slept| slept.switches())),
        live_export: live.is_some_and(|info| info.talks()),
        term: shell,
        screen: run.screen && run.ended.is_some(),
        answer: run.talk().is_some() && state.over(),
        talk_saved: run.switches() && state.over(),
        can_continue: started && interactive && target.is_ok() && state.over(),
        no_continue: match (target, interactive && started) {
            (Err(why), true) => why.to_string(),
            _ => String::new(),
        },
        can_detach: !task.in_task_dir() && ran.1 && (run.enterable(state) || chatting),
        chat: chat.clone().filter(|_| !run.chat_free),
        moved_chat: chat.filter(|_| run.chat_free),
        ai: ran.1,
        look: task_run::first_look(run, &steps),
        steps_text: task_run::steps_text(&steps),
        steps,
        link: link.map_or_else(String::new, |step| match step.message.is_empty() {
            true => task_text::reason(&step.name),
            false => task_text::reason(&step.message),
        }),
        link_url: link.map(|step| step.url.clone()).unwrap_or_default(),
        failed: (failed.map(|step| task_text::reason(&step.name))).unwrap_or_default(),
        notice: task_run::notice(run, state, times),
        retry: task_run::retry(run, times),
        cancel: task_run::cancel(run).to_string(),
        redo: run.redo && online,
        answers: task_run::answers(run, times),
        runner: board.runner_mark(run.runner.as_ref()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn started() -> Run {
        Run {
            id: "r1".into(),
            task: "t1".into(),
            outcome: Outcome::Started,
            term: Some("t7".into()),
            started: 1000,
            ..Run::default()
        }
    }

    #[test]
    fn 完成时通知_只算刚跑完的() {
        let mut run = started();
        run.seconds = Some(60);
        let finished = tasks::RunState::Done;
        assert!(!notice(false, &run, finished, 1100), "没开「完成时通知」");
        assert!(notice(true, &run, finished, 1100));
        assert!(!notice(true, &run, tasks::RunState::Running, 1100));
        assert!(
            !notice(true, &run, finished, 1060 + NOTICE_SECS),
            "过了一天"
        );
        run.seconds = None;
        assert!(!notice(true, &run, finished, 1100), "还没记用时");
    }

    #[test]
    fn 几个任务没成_每个任务只看最近一次_等着确认的不算() {
        let task = |id: &str, enabled: bool| -> Task {
            serde_json::from_value(serde_json::json!({
                "id": id, "name": id, "prompt": "看看", "repo": "/work/demo", "enabled": enabled,
                "preset": {"id": "p1", "name": "一号", "command": "ai"},
                "launch": {"command": "ai", "prompt": "arg"},
                "schedule": fr_core::schedule::Schedule::Manual,
            }))
            .unwrap()
        };
        let run = |id: &str, task: &str| Run {
            id: id.into(),
            task: task.into(),
            ..started()
        };
        let mut file = TaskFile {
            tasks: vec![
                task("成过又没成", true),
                task("没成过又成了", true),
                task("等着", true),
                task("停用的", false),
                task("没跑过", true),
            ],
            // 最近的在最前
            runs: vec![
                run("坏1", "成过又没成"),
                run("好1", "成过又没成"),
                run("好2", "没成过又成了"),
                run("坏2", "没成过又成了"),
                run("问", "等着"),
                run("坏3", "停用的"),
            ],
            ..TaskFile::default()
        };
        let state = |run: &Run| match run.id.chars().next() {
            Some('坏') => tasks::RunState::RunFailed,
            Some('问') => tasks::RunState::Asking,
            _ => tasks::RunState::Done,
        };
        assert_eq!(failures(&file, state), 1);
        file.tasks.clear();
        assert_eq!(failures(&file, state), 0);
    }

    #[test]
    fn 开着的会话_连着对话的能看对话页_别的是终端() {
        use fr_core::agent::Brief;
        use fr_core::protocol::{TermInfo, TermSlept};
        let run = Run {
            ended: Some(2000),
            chat: Some("a1".into()),
            ..started()
        };
        let talking = TermInfo {
            term: "a1".into(),
            talk: Some(Brief::default()),
            ..TermInfo::default()
        };
        let slept = |program: &str| TermInfo {
            talk: None,
            slept: Some(TermSlept {
                program: program.into(),
                ..TermSlept::default()
            }),
            ..talking.clone()
        };
        let plain = TermInfo {
            talk: None,
            ..talking.clone()
        };
        let task: Task = serde_json::from_value(serde_json::json!({
            "id": "t1", "name": "更新依赖", "prompt": "更新依赖", "repo": "/srv/webapp",
            "preset": { "id": "claude", "name": "Claude Code", "command": "claude" },
            "launch": { "command": "claude", "prompt": "arg" },
            "schedule": { "kind": "manual" },
        }))
        .unwrap();
        // 这次运行自己的终端还开着的一样
        let open = Run {
            term: Some("a1".into()),
            ..started()
        };
        // 休眠了的看存下的画面、程序存的对话；不能开成对话的没有对话可导出
        for (info, wanted) in [
            (talking.clone(), (true, false, true)),
            (slept("claude"), (false, true, true)),
            (slept("agy"), (false, false, false)),
            (plain, (false, false, false)),
        ] {
            let mut board = Board::new(false);
            board.set_sessions(vec![info]);
            let place = Place {
                board: &board,
                file: &TaskFile::default(),
                kit: &Kit::with(Vec::new()),
                times: None,
                online: true,
            };
            let look = |view: &RunView| (view.live_talk, view.live_saved, view.live_export);
            let view = place.run_view(&task, &run, "claude");
            assert_eq!(view.chat.as_deref(), Some("a1"));
            assert_eq!(look(&view), wanted);
            let view = place.run_view(&task, &open, "claude");
            assert_eq!(view.term.as_deref(), Some("a1"));
            assert_eq!(look(&view), wanted);
        }
    }

    #[test]
    fn 停下过又接着干的_不写停下时记的用时() {
        let mut run = started();
        run.seconds = Some(60);
        let task: Task = serde_json::from_value(serde_json::json!({
            "id": "t1", "name": "补做", "prompt": "补做", "repo": "/srv/webapp",
            "preset": { "id": "claude", "name": "Claude Code", "command": "claude" },
            "launch": { "command": "claude", "prompt": "arg" },
            "schedule": { "kind": "manual" },
        }))
        .unwrap();
        for (status, wanted) in [
            (fr_core::agent::Status::Running, true),
            (fr_core::agent::Status::Waiting, true),
            (fr_core::agent::Status::Idle, false),
        ] {
            let mut board = Board::new(false);
            board.set_sessions(vec![fr_core::protocol::TermInfo {
                term: "t7".into(),
                alive: true,
                talk: Some(fr_core::agent::Brief {
                    status,
                    ..Default::default()
                }),
                ..Default::default()
            }]);
            let place = Place {
                board: &board,
                file: &TaskFile::default(),
                kit: &Kit::with(Vec::new()),
                times: None,
                online: true,
            };
            let view = place.run_view(&task, &run, "claude");
            assert_eq!(view.took.is_empty(), wanted, "{:?}", view.state);
            assert_eq!(view.took_cell == "—", wanted);
            assert_eq!(
                view.elapsed.starts_with("已运行"),
                wanted,
                "{}",
                view.elapsed
            );
            assert!(!view.elapsed.contains("中断"));
            // 中途断过、接着跑的写明
            let again = Run {
                cuts: 1,
                ..run.clone()
            };
            let said = place.run_view(&task, &again, "claude").elapsed;
            assert!(said.ends_with(" · 曾中断，已自动继续"), "{said}");
        }
    }

    #[test]
    fn 终端的钩子_算等待确认() {
        let run = started();
        let term = RunTerm {
            state: TermState::Waiting,
            hook: Some(HookState::Asking),
            seen: false,
            last: String::new(),
        };
        assert_eq!(
            run_state(&run, Some(&term), None, true),
            tasks::RunState::Asking
        );
        // 终端结束了、接着聊的对话在等确认：也算等待确认；转成了普通会话的不算
        let mut run = Run {
            ended: Some(2000),
            chat: Some("a1".into()),
            ..run
        };
        let asking = Some(fr_core::agent::Status::Waiting);
        assert_eq!(run_state(&run, None, asking, true), tasks::RunState::Asking);
        run.chat_free = true;
        assert_eq!(run_state(&run, None, asking, true), tasks::RunState::Ended);
        assert_eq!(RunState::from(tasks::RunState::Asking), RunState::Asking);
    }
}
