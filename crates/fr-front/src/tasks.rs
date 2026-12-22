//! 定时任务：查看、启用、立即运行，看运行的回答、继续对话（原型第六版）。kuaid 推来整份任务和运行
//! 记录，运行的状态照电脑版（`fr_core::tasks::run_state`）用会话列表算。要人处理的只有等待确认、启动
//! 失败（[`fr_core::tasks::attention`]）；正常跑完的写「已完成」，任务开着「完成时通知」时只发通知。

use fr_core::i18n::tr;
use fr_core::protocol::HookState;
use fr_core::session_state::TermState;
use fr_core::task_text;
use fr_core::tasks::{self, Outcome, Run, RunLook, Task, TaskFile};
use fr_core::tf;

use crate::board::{Board, GroupKind, Tool, tool_named};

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
    /// 什么时候运行（「每天 02:00」）
    pub schedule: String,
    /// 在哪运行：仓库的名字，没选仓库的写「不选仓库」
    pub place: String,
    /// 运行的程序（预设的名字）
    pub program: String,
    pub tool: Tool,
    /// 下一次（「明天 02:00」）；暂停了、不会再运行的是空的
    pub next: String,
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
    /// 主机的时区（「UTC+8」）；没读到主机的钟是空的
    pub zone: String,
    /// 下一次（「明天 02:00」）、还有多久（「21 小时后」）；暂停了、不会再运行的是空的
    pub next_until: String,
    /// 下一次是主机时间的第几分钟（`Wall::minutes`）、主机比 UTC 快几分钟：界面换算本机时间
    pub next_minutes: Option<i64>,
    pub offset: i32,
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
}

/// 一次运行（详情页的运行记录、运行页）。
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RunView {
    pub id: String,
    /// 本该运行的时间（「今天 02:00」），按主机的时区
    pub at: String,
    pub state: RunState,
    /// 状态写成的字（「已完成」）
    pub label: String,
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
    /// 读得到 AI 的回答（Claude Code、Codex，跑完了的）：运行页先显示回答
    pub answer: bool,
    /// 能「继续对话」
    pub can_continue: bool,
    /// 交互的 AI 程序不能继续对话的原因；能的、不是 AI 程序的是空的
    pub no_continue: String,
    /// 「继续对话」开的对话会话还在、算这次运行的：运行页原地是它，接着聊
    pub chat: Option<String>,
    /// 那个对话会话转成了普通会话、还在：「打开对话」到会话列表里看它
    pub moved_chat: Option<String>,
    /// 运行记录（同电脑版 `render_runs`）：实际开始的时刻（没记的是本该运行的）、「补运行」「手动」
    pub started: String,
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
            tasks::RunState::Quota => RunState::Quota,
        }
    }
}

/// 一次运行开的终端在会话列表里的样子（[`Board::run_term`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunTerm {
    pub state: TermState,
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
    let now = file.clock.as_ref().map(|clock| clock.host_now());
    let mut views: Vec<TaskView> = file
        .tasks
        .iter()
        .map(|task| {
            let runs: Vec<RunView> = file
                .runs_of(&task.id)
                .map(|run| run_view(board, file, task, run, now.as_ref(), online))
                .collect();
            let next = match (task.enabled, &now) {
                (true, Some(now)) => task
                    .schedule
                    .next_after(now)
                    .map(|at| task_text::when(&at, now))
                    .unwrap_or_default(),
                _ => String::new(),
            };
            // 预设的名字；没有的写程序，认不出的（自定义命令）写命令本身
            let program = match (task.preset.name.trim(), task.program()) {
                ("", Some(program)) => program.name.to_string(),
                ("", None) => task.program_command().trim().to_string(),
                (name, _) => name.to_string(),
            };
            let next_at = match &now {
                Some(now) if task.enabled => task.schedule.next_after(now),
                _ => None,
            };
            // 卡片右上角：最近一次运行中、要人处理的那次的状态，不然已暂停、多久以后（同电脑版）
            let latest = runs
                .iter()
                .find(|run| run.state == RunState::Running || run.attention);
            let (badge, badge_tone, badge_dot) = match latest {
                Some(run) => (run.label.clone(), run.tone.clone(), true),
                None if !task.enabled => (tr("已暂停").to_string(), "mute".into(), false),
                None => match (&next_at, &now) {
                    (Some(next), Some(now)) => (task_text::until(next, now), "mute".into(), false),
                    _ => (String::new(), "mute".into(), false),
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
                schedule: task_text::when_runs(task),
                place: place_of(board, task),
                program,
                tool: tool_of(task),
                next,
                attention: runs.iter().filter(|run| run.attention).count() as u32,
                icon: task.preset.icon.clone(),
                icon_color: icon_color(&task.preset.icon, task.preset.hue),
                event: task.on.is_some(),
                manual: matches!(task.schedule, fr_core::schedule::Schedule::Manual),
                zone: (file.clock.as_ref())
                    .map(|clock| clock.offset_text())
                    .unwrap_or_default(),
                next_until: match (&next_at, &now) {
                    (Some(next), Some(now)) => tf!(
                        "下次运行 {when}（{until}",
                        when = task_text::when(next, now),
                        until = task_text::until(next, now)
                    ),
                    _ => String::new(),
                },
                next_minutes: next_at.map(|at| at.minutes()),
                offset: file.clock.as_ref().map_or(0, |clock| clock.offset),
                badge,
                badge_tone,
                badge_dot,
                running: runs.iter().any(|run| run.state == RunState::Running),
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
                preset: task.preset.name.clone(),
                model: task.model.clone(),
                custom: task.custom,
                effort: task_text::effort(in_model.unwrap_or(&task.effort)),
                confirm: task_text::confirm(task.confirm).to_string(),
                check: task.check.clone(),
                command: fr_core::task::shown_command(&task.launch.command),
                command_line: task.launch.line(fr_core::task::Shell::Posix),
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

/// 预设图标的颜色（同电脑版 `presets::color`、网页 `icon_view`）：挑了颜色的是 `hue<n>`，程序的标志用
/// 程序表的颜色，黑白的标志是 `fg`，线条图标是空的。
fn icon_color(icon: &str, hue: Option<usize>) -> String {
    let program = fr_core::program::Program::all().find(|program| program.logo == Some(icon));
    match (hue, program.and_then(|program| program.hue)) {
        (Some(hue), _) => format!("hue{}", hue % 6),
        (None, Some(hex)) => format!("#{hex:06x}"),
        (None, None) if program.is_some() => "fg".to_string(),
        (None, None) => String::new(),
    }
}

/// 运行记录旁的说明（同电脑版 `render_runs`）。
fn keep_note(task: &Task) -> String {
    match (task.keep, task.worktree.is_some()) {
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

/// 状态的颜色（同电脑版 `state_color`）。
fn tone_of(state: tasks::RunState) -> &'static str {
    match state {
        tasks::RunState::Running => "acc",
        tasks::RunState::Asking | tasks::RunState::Proxy | tasks::RunState::Quota => "warn",
        tasks::RunState::Done => "ok",
        state if state.failed() => "bad",
        _ => "mute",
    }
}

fn now_secs() -> u64 {
    crate::board::now_ms() / 1000
}

fn run_view(
    board: &Board,
    file: &TaskFile,
    task: &Task,
    run: &Run,
    now: Option<&fr_core::schedule::Wall>,
    online: bool,
) -> RunView {
    let term = run
        .term
        .as_deref()
        .and_then(|id| board.run_term(id, online));
    let state = run_state(run, term.as_ref(), board.run_chat(run), online);
    // 接着聊的对话：会话列表里还有它才算（结束了的 kuaid 过一会儿清掉记录）
    let chat = (run.chat.clone()).filter(|chat| board.info(chat).is_some());
    let last = match state {
        tasks::RunState::Skipped => task_text::reason(&run.reason).to_string(),
        state if state.failed() && !run.reason.is_empty() => {
            task_text::reason(&run.reason).to_string()
        }
        // 会话还开着：屏幕上现在的最后一行
        _ => match term.as_ref().filter(|term| !term.last.is_empty()) {
            Some(term) if run.enterable(state) => term.last.clone(),
            _ => run.last.clone(),
        },
    };
    let interactive = match run.launch.is_empty() {
        false => run.stays,
        true => task.stays(),
    };
    let target = tasks::continue_target(run);
    let started = run.outcome == Outcome::Started && !run.detached;
    // 接着聊的对话还在、会话还开着的能打开；结束了、存了画面的能查看（同电脑版）
    let chatting = run
        .own_chat()
        .is_some_and(|chat| board.info(chat).is_some());
    let opens = (run.enterable(state) || chatting) && online;
    let views = state.over() && run.ended.is_some() && run.screen && online;
    let session = (run.term.clone())
        .filter(|term| state == tasks::RunState::Detached && board.info(term).is_some());
    let action = match state {
        _ if opens => "open",
        tasks::RunState::Proxy => "cancel",
        tasks::RunState::Detached if session.is_some() => "session",
        _ if views => "view",
        _ => "",
    };
    let (line, line_tone) = match state {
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
        tasks::RunState::Skipped => (task_text::reason(&run.reason).to_string(), "mute"),
        state if state.failed() && !run.reason.is_empty() => (run.reason.clone(), "bad"),
        // 运行了但要人处理（信任没写上、提示词没送到）：写原因
        _ if !run.reason.is_empty() => (run.reason.clone(), "warn"),
        _ => (run.last.clone(), ""),
    };
    let (tree, changes) = match (&run.worktree, run.changes) {
        (None, _) => ("", 0),
        (Some(_), Some(n)) if n > 0 => ("changed", n),
        (Some(_), Some(_)) => ("gone", 0),
        // 结束了却没记成删了：读不出有没有改动、没删掉，留着
        (Some(_), None) if run.ended.is_some() && !run.detached => ("kept", 0),
        (Some(_), None) => ("live", 0),
    };
    let mut ended_note = match run.idle_closed {
        true => tr("· 闲置 10 分钟后结束").to_string(),
        false => String::new(),
    };
    if let (Err(why), true) = (&target, interactive) {
        let why = format!("· {why}");
        ended_note = match ended_note.is_empty() {
            true => why,
            false => format!("{ended_note} {why}"),
        };
    }
    RunView {
        started: match (file.clock.as_ref(), now) {
            (Some(clock), Some(now)) if run.started > 0 => {
                task_text::when(&clock.wall_at(run.started), now)
            }
            (_, Some(now)) => task_text::when(&run.at, now),
            (_, None) => task_text::short_when(&run.at, None),
        },
        trigger: match run.trigger {
            tasks::Trigger::CatchUp => tr("补运行").to_string(),
            tasks::Trigger::Manual => tr("手动").to_string(),
            // 触发器叫起来的：写它说的原因
            tasks::Trigger::Event if !run.cause.is_empty() => run.cause.clone(),
            tasks::Trigger::Event => tr("事件触发").to_string(),
            tasks::Trigger::Retry => tf!("第 {n} 次重试", n = run.attempt),
            tasks::Trigger::Scheduled => String::new(),
        },
        took_cell: match (&run.wait, run.seconds) {
            (Some(wait), _) => {
                task_text::duration(crate::board::now_ms().saturating_sub(wait.since) / 1000)
            }
            (None, Some(seconds)) => task_text::duration(seconds),
            (None, None) => "—".to_string(),
        },
        tone: tone_of(state).to_string(),
        hollow: matches!(
            state,
            tasks::RunState::Ended | tasks::RunState::Skipped | tasks::RunState::Detached
        ),
        line,
        line_tone: line_tone.to_string(),
        tree: tree.to_string(),
        tree_path: run.worktree.clone().unwrap_or_default(),
        changes,
        action: action.to_string(),
        session,
        // 停下过就是记下的用时；还在干的写已经运行了多久
        elapsed: match run.seconds {
            Some(seconds) => tf!("用时 {took}", took = task_text::duration(seconds)),
            None => tf!(
                "已运行 {took}",
                took = task_text::duration(now_secs().saturating_sub(run.started))
            ),
        },
        ended: run.ended.is_some(),
        ended_note,
        kept_tree: (run.worktree.clone()).filter(|_| run.ended.is_some() && run.changes != Some(0)),
        id: run.id.clone(),
        at: match now {
            Some(now) => task_text::when(&run.at, now),
            None => task_text::short_when(&run.at, None),
        },
        state: state.into(),
        label: state.label().to_string(),
        attention: tasks::attention(file, run, state),
        took: run.seconds.map(task_text::duration).unwrap_or_default(),
        last,
        term: (run.term.clone()).filter(|_| run.enterable(state)),
        screen: run.screen && run.ended.is_some(),
        answer: tasks::turn_readable(run) && state.over(),
        can_continue: started && interactive && target.is_ok() && state.over(),
        no_continue: match (target, interactive && started) {
            (Err(why), true) => why.to_string(),
            _ => String::new(),
        },
        chat: chat.clone().filter(|_| !run.chat_free),
        moved_chat: chat.filter(|_| run.chat_free),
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
