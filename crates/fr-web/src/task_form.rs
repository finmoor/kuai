//! 新建、编辑定时任务的表单，分四页（[`Page`]）。界面只管填（[`Draft`]），这里给选项和跟着填的内容变的说明
//! （[`look`]：能选哪些确认方式、将运行什么命令、接下来几次在什么时候、前后步骤各写什么），保存时收拢成任务
//! （[`save`]）。规矩和电脑版的编辑器、命令行的 `kuai task add` 是同一套：命令按预设、模型、思考
//! 深度、确认方式拼（[`fr_core::task::compose`]），步骤、规则照 [`fr_front::task_edit`]，能不能存由
//! [`fr_core::tasks::check`] 说了算。

use anyhow::{Result, anyhow, bail};
use fr_core::i18n::{tr, trc};
use fr_core::preset::{self, Preset};
use fr_core::program::Program;
use fr_core::schedule::{Date, Schedule, Time};
use fr_core::steps::{self, Step, When};
use fr_core::task::{self, Confirm, Launch, PromptVia};
use fr_core::task_time::Times;
use fr_core::tasks::{self, Missed, Overlap, PresetRef, Task, TaskOp};
use fr_core::{task_text, tf};
use fr_front::form::FormCell;
use fr_front::runner::{self, RunnerLook, Runners, Runs, Spot};
use fr_front::task_edit::{
    AskChoice, Filling, KindChoice, Kit, RulesDraft, StepRow, Unit, asks, steps_text,
};
use fr_front::task_merge;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::board::{Board, RepoView, Tool, tool_named};
use crate::presets::{IconView, icon_view};
use crate::start::{Call, term_takes_model};
use fr_core::task::term_efforts;

/// 时间按谁的时区：存的名字（空的是主机的）、怎么叫（「上海（我的时区）」）、时差。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ZoneChoice {
    pub value: String,
    pub label: String,
    pub offset: String,
}

/// 表达式接下来的一次：我的（「明天 09:00」）、主机的（「12-30 17:00」，一样的是空的）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NextTime {
    pub mine: String,
    pub host: String,
}

/// 表单里填的。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    /// 改的是哪个任务；空的是新建
    #[serde(default)]
    pub id: String,
    /// 打开时它是什么样：存的时候只把改过的套到最新的那份上
    #[serde(default)]
    pub base: Option<Box<Task>>,
    /// 复制的是哪个任务
    #[serde(default)]
    pub copy: String,
    pub name: String,
    pub prompt: String,
    /// 仓库；空的是不选仓库，在任务目录里运行
    pub repo: String,
    /// 运行什么：`key` 空的是 AI 程序（下面那几样），别的是命令、插件带来的任务种类
    #[serde(default)]
    pub job: Filling,
    /// 预设的 id
    pub preset: String,
    pub model: String,
    pub effort: String,
    pub confirm: Confirm,
    /// 命令自己写（`command`），不按预设拼
    pub custom: bool,
    pub command: String,
    pub kind: Kind,
    /// `年-月-日`（仅一次）
    pub date: String,
    /// `时:分`
    pub time: String,
    /// 每周的哪几天：0 是周日……6 是周六
    pub days: Vec<u32>,
    pub cron: String,
    /// 上面的时间按哪个时区（[`Task::zone`]）；空的是主机的
    #[serde(default)]
    pub zone: String,
    /// 运行前、运行后的步骤
    #[serde(default)]
    pub before: Vec<Filling>,
    #[serde(default)]
    pub after: Vec<Filling>,
    #[serde(default)]
    pub rules: RulesDraft,
    /// 运行环境选了哪种、填到哪了；没有是照预设的
    #[serde(default)]
    pub runner: Option<Filling>,
    pub missed: Missed,
    pub overlap: Overlap,
    pub keep: u32,
    pub notify_done: bool,
    /// 程序还没信任所选的仓库（界面照 [`Look::trust`] 问主机 `trust.get` 问到的）
    #[serde(default)]
    pub untrusted: bool,
    /// 「保存时信任此目录」勾着（编辑时沿用任务原来的授权）
    #[serde(default = "yes")]
    pub trust_on_save: bool,
    /// 挂着的触发器（界面用 `trigger_draft`、`trigger_build` 选、收）；没读到有哪些时照原来的
    #[serde(default)]
    pub on: Option<tasks::On>,
}

fn yes() -> bool {
    true
}

/// 什么时候运行的几种。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Once,
    Hourly,
    Daily,
    Weekdays,
    Weekly,
    Cron,
    Manual,
}

/// 编辑框的四页。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Page {
    /// 运行内容
    Content,
    /// 运行时间
    Time,
    /// 前后步骤
    Steps,
    /// 运行规则
    Rules,
}

/// 各页现在的设置，写成一句。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Briefs {
    pub content: String,
    /// 时间没填对的是空的
    pub time: String,
    pub steps: String,
    pub rules: String,
}

/// 跟着填的内容变的选项和说明。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Look {
    pub briefs: Briefs,
    /// 运行内容能选的几种
    pub jobs: Vec<KindChoice>,
    /// 选的那种（不是 AI 程序）要填的几格
    pub job_cells: Vec<FormCell>,
    /// 「运行」一行：运行的叫什么、后面的一句（提示词、命令的第一行）、后面那句是命令
    pub run_name: String,
    /// AI 程序的图标；别的照 `jobs` 里的
    pub run_icon: Option<IconView>,
    pub run_text: String,
    pub run_code: bool,
    /// 命令类下面的说明
    pub job_note: String,
    pub before: Vec<StepRow>,
    pub after: Vec<StepRow>,
    /// 「添加步骤」能加的几种
    pub add_before: Vec<KindChoice>,
    pub add_after: Vec<KindChoice>,
    /// 自动回答能答的几类
    pub asks: Vec<AskChoice>,
    /// 等待回答的时限按什么写、到了怎么办
    pub units: Vec<Choice<Unit>>,
    pub wait_note: String,
    pub presets: Vec<PresetChoice>,
    pub repos: Vec<RepoView>,
    /// 预设的程序认得、能在命令里加模型
    pub takes_model: bool,
    /// 能选的思考深度（头一个空的是默认）；不能选的是空的
    pub efforts: Vec<String>,
    /// 模型、思考深度下面的说明；没有是空的
    pub model_note: String,
    pub confirms: Vec<Choice<Confirm>>,
    /// 现在选的确认方式的说明
    pub confirm_tip: String,
    /// 将运行的命令
    pub command: String,
    /// 命令后面跟的提示词怎么写（「-p 提示词」）
    pub prompt_chip: String,
    /// 提示词怎么给程序
    pub prompt_via: String,
    /// 不选仓库时在哪运行
    pub place_note: String,
    pub runner: RunnerLook,
    /// 能选按谁的时区，只有一个的不用选
    pub zones: Vec<ZoneChoice>,
    /// 时间下面：换成另一边是几点（「主机 前一天 17:00，03-15 起 18:00」，空的不写）、下次什么时候
    pub other_time: String,
    pub next_time: String,
    /// 表达式接下来几次
    pub next: Vec<NextTime>,
    /// 接下来几次两边都写时，前一栏是谁的（「上海」）
    pub mine: String,
    /// 时间填得不对的说明；没有是空的
    pub schedule_problem: String,
    /// 什么时候运行的几种
    pub kinds: Vec<Choice<Kind>>,
    /// 星期几，周一在前
    pub weekdays: Vec<Choice<u32>>,
    pub missed: Vec<Choice<Missed>>,
    pub overlap: Vec<Choice<Overlap>>,
    /// 保留几次会话（0 是全部）
    pub keeps: Vec<Choice<u32>>,
    /// 程序会问信任、选了仓库：「尚未信任」那一块（问主机 `trust.get`）；不用问的是 None
    pub trust: Option<TrustNote>,
    /// 模型能填：认得出程序、不是自定义命令
    pub model_usable: bool,
    /// 模型名写错了的说明
    pub model_problem: String,
    /// 思考深度一排（头一个空的是默认）、能不能选、现在亮的那一档、下面的说明（同电脑版 `render_effort`）
    pub effort_items: Vec<Choice<String>>,
    pub effort_usable: bool,
    pub effort_now: String,
    pub effort_tip: String,
    /// 需要确认时：全部列出，这个程序、这台主机用不了的灰着；现在的写法
    pub confirm_items: Vec<ConfirmItem>,
    pub confirm_name: String,
    /// 表达式太密（每天超过 24 次）时的提醒
    pub busy_note: String,
    /// 交互的 AI 程序：没有「保留会话」，闲置结束
    pub stays: bool,
    /// 提示词作为参数（「将运行」后面带参数的牌子）
    pub prompt_arg: bool,
    /// 现在填的时间写成表达式（切到「高级」时带过去）；写不成的是空的
    pub cron_text: String,
}

/// 「尚未信任」那一块。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TrustNote {
    pub ask: tasks::TrustAsk,
    /// 「{program} 尚未信任 {repo}，无人确认时任务将暂停。」
    pub text: String,
    /// 勾下面的说明
    pub after: String,
}

/// 确认方式的一项。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ConfirmItem {
    pub id: Confirm,
    pub name: String,
    pub usable: bool,
}

/// 能选的一项和它写成的字。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Choice<T> {
    pub id: T,
    pub name: String,
}

fn choice<T>(id: T, name: impl Into<String>) -> Choice<T> {
    Choice {
        id,
        name: name.into(),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PresetChoice {
    pub id: String,
    pub name: String,
    pub tool: Tool,
    /// 预设已经删了（任务留着原来的命令）
    pub gone: bool,
    pub icon: IconView,
}

/// 能给任务选的预设：显示着的、有命令的。
fn listed(board: &Board) -> Vec<Preset> {
    board
        .presets()
        .into_iter()
        .filter(|preset| preset.shown && !preset.background && !preset.command.trim().is_empty())
        .collect()
}

fn preset_ref(preset: &Preset) -> PresetRef {
    PresetRef {
        id: preset.id.clone(),
        name: preset.name.clone(),
        icon: preset.icon.clone(),
        hue: preset.hue,
        command: preset.run(),
    }
}

/// 表单里选的预设：主机上现在的；删了的用任务存着的那份。
fn chosen(board: &Board, draft: &Draft) -> Option<PresetRef> {
    (listed(board).iter())
        .find(|preset| preset.id == draft.preset)
        .map(preset_ref)
        .or_else(|| {
            let source = [&draft.id, &draft.copy]
                .into_iter()
                .find(|id| !id.is_empty())?;
            let old = &board.task_def(source)?.preset;
            (old.id == draft.preset).then(|| old.clone())
        })
}

/// 新任务选着的预设：头一个 AI 程序的。
fn first_preset(board: &Board) -> String {
    let presets = listed(board);
    (presets.iter())
        .find(|preset| Program::with_args_on(board.machine(), &preset.run()).is_some())
        .or(presets.first())
        .map(|preset| preset.id.clone())
        .unwrap_or_default()
}

/// 看时间用的两只钟；还没收到任务那一份时不知道。
fn times(board: &Board) -> Option<Times> {
    board.task_file().clock.as_ref().map(Times::new)
}

/// 打开表单时填好的：编辑的照任务，新建的是默认（头一个 AI 程序的预设、每天 09:00）。
/// 「设为定时任务…」：照会话 `session` 新建，带入仓库 `repo`（空的是不选仓库）、开它的预设和命令里的模型、
/// 思考深度（同电脑版 `make_task`）。
pub fn draft_from(board: &Board, session: &str, repo: &str) -> Result<Draft> {
    let mut draft = draft(board, "")?;
    draft.repo = repo.to_string();
    let started = (board.info(session)).and_then(|info| info.start.clone());
    if let Some((preset, model, effort)) = started.and_then(|start| {
        fr_core::preset::started_with(&listed(board), &start.name, &start.command)
    }) {
        (draft.preset, draft.model, draft.effort) = (preset, model, effort);
    }
    Ok(draft)
}

pub fn draft(board: &Board, id: &str) -> Result<Draft> {
    let old = match id {
        "" => None,
        id => Some(
            board
                .task_def(id)
                .ok_or_else(|| anyhow!(tf!("任务 {id} 不存在", id)))?,
        ),
    };
    let times = times(board);
    let zone = match (old, &times) {
        (Some(old), _) => old.zone.clone(),
        (None, Some(times)) => times.fresh(),
        (None, None) => String::new(),
    };
    let today = times.map_or_else(String::new, |times| {
        let now = times.zone(&zone).wall_at(times.now);
        Date::new(now.year, now.month, now.day).to_string()
    });
    let Some(task) = old else {
        return Ok(Draft {
            id: String::new(),
            base: None,
            copy: String::new(),
            name: String::new(),
            prompt: String::new(),
            repo: String::new(),
            job: Filling::default(),
            preset: first_preset(board),
            model: String::new(),
            effort: String::new(),
            confirm: Confirm::Default,
            custom: false,
            command: String::new(),
            kind: Kind::Daily,
            date: today,
            time: "09:00".into(),
            days: vec![1],
            cron: String::new(),
            zone,
            before: Vec::new(),
            after: Vec::new(),
            rules: RulesDraft::default(),
            runner: None,
            missed: Missed::CatchUp,
            overlap: Overlap::Skip,
            keep: 3,
            notify_done: false,
            untrusted: false,
            trust_on_save: true,
            on: None,
        });
    };
    let (kind, date, time, days, cron) = match &task.schedule {
        Schedule::Once { date, time } => {
            (Kind::Once, date.to_string(), time.to_string(), vec![1], "")
        }
        Schedule::Hourly => (Kind::Hourly, today, "09:00".into(), vec![1], ""),
        Schedule::Daily { time } => (Kind::Daily, today, time.to_string(), vec![1], ""),
        Schedule::Weekdays { time } => (Kind::Weekdays, today, time.to_string(), vec![1], ""),
        Schedule::Weekly { days, time } => {
            (Kind::Weekly, today, time.to_string(), days.clone(), "")
        }
        Schedule::Cron { expr } => (Kind::Cron, today, "09:00".into(), vec![1], expr.as_str()),
        Schedule::Manual => (Kind::Manual, today, "09:00".into(), vec![1], ""),
    };
    Ok(Draft {
        id: task.id.clone(),
        base: Some(Box::new(task.clone())),
        copy: String::new(),
        name: task.name.clone(),
        prompt: task.prompt.clone(),
        repo: task.repo.clone(),
        job: (task.job.as_ref()).map(Filling::from).unwrap_or_default(),
        // 命令类的没有预设：换成 AI 程序时选着头一个
        preset: match task.job.is_some() && task.preset.id.is_empty() {
            true => first_preset(board),
            false => task.preset.id.clone(),
        },
        model: task.model.clone(),
        effort: task.effort.clone(),
        confirm: task.confirm,
        custom: task.custom,
        command: match task.custom {
            true => task.launch.command.clone(),
            false => String::new(),
        },
        kind,
        date,
        time,
        days,
        cron: cron.to_string(),
        zone,
        before: task.before.iter().map(Filling::from).collect(),
        after: task.after.iter().map(Filling::from).collect(),
        rules: RulesDraft::from(&task.rules),
        runner: task.runner.as_ref().map(Filling::from),
        missed: task.missed,
        overlap: task.overlap,
        keep: task.keep,
        notify_done: task.notify_done,
        untrusted: false,
        trust_on_save: task.trust,
        on: task.on.clone(),
    })
}

/// 填的时间收拢成 [`Schedule`]；填得不对的是 Err（说明）。
fn schedule_of(draft: &Draft) -> Result<Schedule> {
    let time = || {
        Time::parse(draft.time.trim())
            .ok_or_else(|| anyhow!(tr("时间格式：时:分（如 09:30）").to_string()))
    };
    let schedule = match draft.kind {
        Kind::Once => Schedule::Once {
            date: Date::parse(draft.date.trim())
                .ok_or_else(|| anyhow!(tr("日期格式：年-月-日（如 2026-11-28）").to_string()))?,
            time: time()?,
        },
        Kind::Hourly => Schedule::Hourly,
        Kind::Daily => Schedule::Daily { time: time()? },
        Kind::Weekdays => Schedule::Weekdays { time: time()? },
        Kind::Weekly => {
            let days = task_text::sorted_days(&draft.days);
            if days.is_empty() {
                bail!(tr("请至少选一天"));
            }
            Schedule::Weekly {
                days,
                time: time()?,
            }
        }
        Kind::Cron => Schedule::Cron {
            expr: draft.cron.trim().to_string(),
        },
        Kind::Manual => Schedule::Manual,
    };
    (schedule.check()).map_err(|err| anyhow!(tasks::cron_error_text(&err)))?;
    Ok(schedule)
}

/// 命令按哪个程序的写法拼：自定义的看写的命令，不然看预设。
fn program_of(board: &Board, draft: &Draft, preset: Option<&PresetRef>) -> Option<Program> {
    let command = match draft.custom {
        true => &draft.command,
        false => &preset?.command,
    };
    Program::with_args_on(board.machine(), command)
}

/// 这个程序、这台主机上用得了的确认方式；选的用不了的当「按程序设置」。
fn confirm_used(draft: &Draft, program: Option<Program>, root: bool) -> Confirm {
    match program {
        Some(program) if !draft.custom && program.confirm_usable(draft.confirm, root) => {
            draft.confirm
        }
        _ => Confirm::Default,
    }
}

/// 存下去的模型、思考深度：程序不认的不存。
fn model_used(draft: &Draft, program: Option<Program>) -> (String, String) {
    let Some(program) = program.filter(|_| !draft.custom) else {
        return (String::new(), String::new());
    };
    let model = draft.model.trim().to_string();
    let usable = term_efforts(program, &model).contains(&draft.effort)
        && !(program.effort_needs_model() && model.is_empty());
    let effort = match usable {
        true => draft.effort.clone(),
        false => String::new(),
    };
    (model, effort)
}

fn launch_of(board: &Board, draft: &Draft, preset: Option<&PresetRef>, root: bool) -> Launch {
    if draft.custom {
        return task::custom_launch(&draft.command);
    }
    let program = program_of(board, draft, preset);
    let (model, effort) = model_used(draft, program);
    task::compose(
        preset.map_or("", |preset| preset.command.as_str()),
        program,
        &model,
        &effort,
        confirm_used(draft, program, root),
    )
}

/// 不选仓库的任务在哪个目录里运行：编辑的照旧，新建的按名称起。
fn dir_name(board: &Board, draft: &Draft) -> String {
    let file = board.task_file();
    if let Some(old) = file.task(&draft.id).filter(|old| !old.dir.is_empty()) {
        return old.dir.clone();
    }
    let taken: Vec<&str> = file.tasks.iter().map(|task| task.dir.as_str()).collect();
    tasks::task_dir_name(draft.name.trim(), &taken)
}

/// 「运行环境」一项。没动过的照选着的预设（在后台按编号找，删了的预设没有）；插件带来的运行内容没有这一项。
fn runner_look(
    board: &Board,
    draft: &Draft,
    launch: &Launch,
    program: Option<Program>,
) -> RunnerLook {
    let presets = board.presets();
    let preset = (presets.iter()).find(|preset| preset.id == draft.preset);
    let spot = match (draft.before.iter()).any(|one| one.key == steps::WORKTREE) {
        _ if draft.repo.is_empty() => Spot::Task,
        true => Spot::Tree,
        false => Spot::Repo,
    };
    let runners = Runners::of(board.machine());
    let (home, windows) = (board.home(), board.windows());
    match draft.job.key.as_str() {
        "" => {
            let own = preset.and_then(|preset| preset.runner.as_ref());
            let config = preset.map_or("", |preset| preset.home.as_str());
            let runs = match launch.command.trim() {
                // 还没写命令：先不说写得对不对
                "" => Runs::Any,
                line => Runs::Command { line, resume: "" },
            };
            let reach = runner::reach(spot, program, config, home, windows);
            runners.look(draft.runner.as_ref(), own, &runs, &reach, windows)
        }
        steps::COMMAND => {
            let reach = runner::reach(spot, None, "", home, windows);
            runners.look(draft.runner.as_ref(), None, &Runs::Any, &reach, windows)
        }
        _ => RunnerLook::default(),
    }
}

/// 选项和说明。`host`：这台主机的名称；`root`：它的常驻进程以 root 运行。
pub fn look(board: &Board, draft: &Draft, host: &str, root: bool) -> Look {
    let kit = Kit::of(board.machine());
    let ai = draft.job.key.is_empty();
    let preset = chosen(board, draft);
    let mut presets: Vec<PresetChoice> = listed(board)
        .iter()
        .map(|preset| PresetChoice {
            id: preset.id.clone(),
            name: preset.name.clone(),
            tool: tool_named(&preset::program_of(&preset.run())).unwrap_or(Tool::Command),
            gone: false,
            icon: icon_view(&preset.icon, preset.hue),
        })
        .collect();
    // 任务存着的预设主机上已经没有了：照列，标出来。只给了命令的任务（命令行建的）没有预设，不列
    if let Some(old) = (preset.as_ref())
        .filter(|old| !old.name.is_empty() && !presets.iter().any(|one| one.id == old.id))
    {
        presets.push(PresetChoice {
            id: old.id.clone(),
            name: old.name.clone(),
            tool: tool_named(&preset::program_of(&old.command)).unwrap_or(Tool::Command),
            gone: true,
            icon: icon_view(
                Program::with_args(&old.command)
                    .and_then(|program| program.logo)
                    .unwrap_or("prompt"),
                None,
            ),
        });
    }
    let program = program_of(board, draft, preset.as_ref());
    let takes_model = !draft.custom && term_takes_model(program);
    let efforts = match program.filter(|_| takes_model) {
        Some(program) if !(program.effort_needs_model() && draft.model.trim().is_empty()) => {
            term_efforts(program, draft.model.trim())
        }
        _ => Vec::new(),
    };
    // 模型下面的说明（同电脑版 `render_model`）：自定义的说明写在思考深度下面
    let model_note = match program {
        _ if draft.custom => String::new(),
        None => tr("无法识别预设程序。请在预设命令中指定模型和思考深度。").to_string(),
        Some(program) if !program.term_model() && !draft.model.trim().is_empty() => tf!(
            "指定模型时使用 {command}，完成即退出，输出保留在终端。",
            command = format!("{} run", program.bin())
        ),
        Some(_) => String::new(),
    };
    let confirms: Vec<Choice<Confirm>> = std::iter::once(Confirm::Default)
        .chain(Confirm::CHOICES.into_iter().filter(|confirm| {
            !draft.custom && program.is_some_and(|program| program.confirm_args(*confirm).is_some())
        }))
        .map(|confirm| choice(confirm, task_text::confirm(confirm)))
        .collect();
    let shown = match confirms.iter().any(|choice| choice.id == draft.confirm) {
        true => draft.confirm,
        false => Confirm::Default,
    };
    let launch = launch_of(board, draft, preset.as_ref(), root);
    let prompt_via = match (launch.prompt, launch.exits) {
        (PromptVia::Paste, _) => tr("提示词粘贴为首条消息"),
        (PromptVia::Arg, true) => tr("提示词作为参数，运行结束即退出"),
        (PromptVia::Arg, false) => tr("提示词作为第一条消息"),
    };
    let place_note = match draft.repo.is_empty() {
        true => task_text::fit_host(
            tf!(
                "任务目录：{host} · {dir}（首次运行时新建）",
                host,
                dir = task_text::task_dir(&dir_name(board, draft))
            ),
            host,
        ),
        false => String::new(),
    };
    let schedule = schedule_of(draft);
    let times = times(board);
    // 表达式：列接下来几次，写错了一眼看得出
    let rows = if draft.kind == Kind::Cron { 3 } else { 0 };
    let preview = match (&times, &schedule) {
        (Some(times), Ok(schedule)) => times.preview(schedule, &draft.zone, rows),
        _ => Default::default(),
    };
    let needs_zone = !matches!(draft.kind, Kind::Manual | Kind::Hourly);
    let zones = (times.as_ref().filter(|_| needs_zone))
        .map(|times| times.picks(&draft.zone))
        .unwrap_or_default();
    let usable_model = program.is_some() && !draft.custom;
    let model = draft.model.trim();
    let in_model = program.and_then(|program| program.effort_in_model(model));
    let effort_usable = program.is_some_and(|program| {
        (!program.effort_needs_model() || !model.is_empty())
            && in_model.is_none()
            && program.term_effort()
    });
    let effort_tip = match program {
        _ if draft.custom => tr("模型、思考深度及确认方式以自定义命令为准。").to_string(),
        _ if in_model.is_some() => tr("模型名称已含思考深度。").to_string(),
        Some(program) if program.term_model() && !program.term_effort() => {
            tf!("{program} 不支持指定思考深度。", program = program.name)
        }
        Some(program) if program.effort_needs_model() && !effort_usable => {
            tf!("请先选择 {program} 模型。", program = program.name)
        }
        _ => String::new(),
    };
    let stays = ai
        && Program::with_args_on(board.machine(), &launch.command)
            .or(program)
            .is_some()
        && !launch.exits;
    let trust = (program.filter(|program| program.asks_trust()))
        .filter(|_| ai && !draft.repo.is_empty() && !draft.custom)
        .and_then(|program| {
            let command = task::program_prefix(&preset.as_ref()?.command)?.to_string();
            let trees = match draft.before.iter().any(|one| one.key == steps::WORKTREE) {
                true => tr("新工作树也将自动信任。"),
                false => "",
            };
            let after = fr_core::i18n::sentences([
                tr("信任后将启用项目设置（钩子、MCP 服务器等）。"),
                trees,
            ]);
            Some(TrustNote {
                ask: tasks::TrustAsk {
                    command,
                    repo: draft.repo.clone(),
                    dir: String::new(),
                    grant: false,
                },
                text: tf!(
                    "{program} 尚未信任 {repo}，无人确认时任务将暂停。",
                    program = program.name,
                    repo = board.name_of(crate::board::GroupKind::Repo, &draft.repo)
                ),
                after,
            })
        });
    let per_day = (times.as_ref().zip(schedule.as_ref().ok()))
        .map(|(times, schedule)| schedule.per_day(&times.zone(&draft.zone).wall_at(times.now)));
    let busy_note = match per_day {
        Some(per_day) if ai && draft.kind == Kind::Cron && per_day > 24. => {
            tf!(
                "每天约 {n} 次，每次运行均消耗额度。",
                n = format!("{per_day:.0}")
            )
        }
        _ => String::new(),
    };
    let run_name = match (ai, program, &preset) {
        (false, ..) => kit.job_name(&draft.job.key),
        // 自定义的命令和预设不一定是一回事
        (true, Some(program), _) if draft.custom => program.name.to_string(),
        (true, _, Some(preset)) if !draft.custom && !preset.name.is_empty() => preset.name.clone(),
        (true, Some(program), _) => program.name.to_string(),
        (true, None, _) => trc("种类", "AI 程序").to_string(),
    };
    let run_icon = match program {
        _ if !ai => None,
        Some(program) if draft.custom => Some(icon_view(program.logo.unwrap_or("prompt"), None)),
        _ => (presets.iter())
            .find(|one| one.id == draft.preset)
            .map(|one| one.icon.clone()),
    };
    let first = |text: &str| text.trim().lines().next().unwrap_or_default().to_string();
    let place = match draft.repo.is_empty() {
        true => tr("不选仓库").to_string(),
        false => board.name_of(crate::board::GroupKind::Repo, &draft.repo),
    };
    Look {
        briefs: Briefs {
            content: format!("{run_name} · {place}"),
            time: match (&schedule, &times) {
                (Ok(schedule), Some(times)) => times.brief(schedule, &draft.zone),
                (Ok(schedule), None) => task_text::schedule(schedule),
                (Err(_), _) => String::new(),
            },
            steps: steps_text(draft.before.len(), draft.after.len()),
            rules: draft.rules.text(ai),
        },
        jobs: kit.jobs(&draft.job.key),
        job_cells: kit.job_cells(&draft.job),
        run_text: match ai {
            true => first(&draft.prompt),
            false => kit.job_text(&draft.job),
        },
        run_code: draft.job.key == steps::COMMAND,
        run_name,
        run_icon,
        job_note: match draft.job.key == steps::COMMAND {
            true => tf!(
                "退出码为 0 时算作成功。输出保留最后 {n} 行。",
                n = fr_core::protocol::TERM_HISTORY
            ),
            false => String::new(),
        },
        before: kit.rows(When::Before, &draft.before, &draft.repo),
        after: kit.rows(When::After, &draft.after, &draft.repo),
        add_before: kit.addable(When::Before, &draft.before, &draft.repo),
        add_after: kit.addable(When::After, &draft.after, &draft.repo),
        asks: asks(),
        units: Unit::ALL.map(|unit| choice(unit, unit.label())).into(),
        wait_note: draft.rules.wait_note(),
        trust,
        model_usable: usable_model,
        model_problem: match usable_model {
            true => task::model_problem(model).unwrap_or_default().to_string(),
            false => String::new(),
        },
        effort_items: std::iter::once(String::new())
            .chain(task::EFFORTS.iter().map(|effort| effort.to_string()))
            .map(|effort| choice(effort.clone(), task_text::effort(&effort)))
            .collect(),
        effort_usable: effort_usable && !draft.custom,
        effort_now: match (in_model, effort_usable) {
            (Some(effort), _) => effort.to_string(),
            (None, true) => draft.effort.clone(),
            (None, false) => String::new(),
        },
        effort_tip,
        confirm_items: std::iter::once(Confirm::Default)
            .chain(Confirm::CHOICES)
            .map(|confirm| ConfirmItem {
                id: confirm,
                name: task_text::confirm(confirm).to_string(),
                usable: program.is_some_and(|program| program.confirm_usable(confirm, root)),
            })
            .collect(),
        confirm_name: task_text::confirm(draft.confirm).to_string(),
        busy_note,
        stays,
        prompt_arg: launch.prompt == PromptVia::Arg,
        cron_text: (schedule.as_ref().ok())
            .and_then(|schedule| schedule.cron_text())
            .unwrap_or_default(),
        presets,
        repos: board.repo_views(),
        takes_model,
        efforts,
        model_note,
        confirm_tip: match draft.custom {
            true => String::new(),
            false => task_text::confirm_tip(program, shown, root),
        },
        confirms,
        runner: runner_look(board, draft, &launch, program),
        command: launch.command.clone(),
        prompt_chip: task_text::prompt_chip(&launch),
        prompt_via: prompt_via.to_string(),
        place_note,
        zones: match zones.len() {
            0 | 1 => Vec::new(),
            _ => (zones.into_iter())
                .map(|(value, label, offset)| ZoneChoice {
                    value,
                    label,
                    offset,
                })
                .collect(),
        },
        other_time: preview.other,
        next_time: preview.next,
        next: (preview.rows.into_iter())
            .map(|(mine, host)| NextTime { mine, host })
            .collect(),
        mine: times.map_or_else(String::new, |times| times.clocks.mine.city()),
        schedule_problem: match schedule {
            Ok(_) => String::new(),
            Err(err) => format!("{err:#}"),
        },
        kinds: vec![
            choice(Kind::Once, tr("仅一次")),
            choice(Kind::Hourly, tr("每小时")),
            choice(Kind::Daily, tr("每天")),
            choice(Kind::Weekdays, tr("工作日")),
            choice(Kind::Weekly, tr("每周")),
            choice(Kind::Manual, tr("手动")),
            choice(Kind::Cron, tr("高级")),
        ],
        weekdays: [1, 2, 3, 4, 5, 6, 0]
            .map(|day| choice(day, task_text::weekday(day)))
            .into(),
        missed: [Missed::CatchUp, Missed::Skip]
            .map(|missed| choice(missed, task_text::missed(missed)))
            .into(),
        overlap: [Overlap::Skip, Overlap::Run]
            .map(|overlap| choice(overlap, task_text::overlap(overlap)))
            .into(),
        keeps: [1, 3, 10, 0]
            .into_iter()
            .chain(Some(draft.keep).filter(|keep| ![1, 3, 10, 0].contains(keep)))
            .map(|keep| choice(keep, task_text::keep(keep)))
            .collect(),
    }
}

/// 「保存」。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Save {
    pub call: Call,
    /// 存的是哪个任务（新建的是刚起的 id）
    pub id: String,
}

/// 没填对的：说什么、在哪一页、是哪一步（`before/0`；不是步骤的是空的）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Miss {
    pub error: String,
    pub page: Page,
    pub step: String,
}

impl Page {
    fn miss(self, error: impl ToString) -> Miss {
        Miss {
            error: error.to_string(),
            page: self,
            step: String::new(),
        }
    }
}

/// 一段步骤收成任务上的。
fn steps_of(kit: &Kit, when: When, list: &[Filling]) -> Result<Vec<Step>, Miss> {
    let one = |(at, one): (usize, &Filling)| {
        kit.step(one, when).map_err(|problem| Miss {
            step: format!("{}/{at}", when.id()),
            ..Page::Steps.miss(format!("{} · {problem}", kit.step_name(&one.key)))
        })
    };
    list.iter().enumerate().map(one).collect()
}

/// 新任务的 id：`task` 加毫秒数，重了往后加（同命令行）。
fn new_id(file: &tasks::TaskFile, millis: u64) -> String {
    (millis..)
        .map(|n| format!("task{n}"))
        .find(|id| file.task(id).is_none())
        .unwrap_or_default()
}

/// 「保存」要调的（`task.apply`）；缺了、填错了的是 Err。`millis`：现在（1970 年以来的毫秒数，给新任务起 id）。
pub fn save(board: &Board, draft: &Draft, root: bool, millis: u64) -> Result<Save, Miss> {
    let file = board.task_file();
    let gone = || Page::Content.miss(tr("任务已在别处删除，请关闭后重新打开"));
    let now = match draft.id.is_empty() {
        true => None,
        false => Some(file.task(&draft.id).ok_or_else(gone)?),
    };
    let old = now.map(|now| draft.base.as_deref().unwrap_or(now));
    let kit = Kit::of(board.machine());
    let ai = draft.job.key.is_empty();
    let name = draft.name.trim().to_string();
    if name.is_empty() {
        return Err(Page::Content.miss(tr("请填写名称")));
    }
    let job = kit.job(&draft.job).map_err(|err| Page::Content.miss(err))?;
    // 提示词、预设、模型这几样只有 AI 程序有
    let prompt = match ai {
        true => draft.prompt.trim().to_string(),
        false => String::new(),
    };
    if ai && prompt.is_empty() {
        return Err(Page::Content.miss(tr("请填写提示词")));
    }
    let (preset, launch) = match ai {
        true => {
            let preset = chosen(board, draft);
            let preset = preset.ok_or_else(|| Page::Content.miss(tr("请选择终端预设")))?;
            let launch = launch_of(board, draft, Some(&preset), root);
            (preset, launch)
        }
        false => (PresetRef::default(), task::custom_launch("")),
    };
    if ai && draft.custom && launch.command.is_empty() {
        return Err(Page::Content.miss(tr("请填写命令")));
    }
    let schedule = schedule_of(draft).map_err(|err| Page::Time.miss(err))?;
    let program = program_of(board, draft, Some(&preset)).filter(|_| ai);
    let (model, effort) = model_used(draft, program);
    let repo = draft.repo.trim().to_string();
    let before = steps_of(&kit, When::Before, &draft.before)?;
    let after = steps_of(&kit, When::After, &draft.after)?;
    let tree = before.iter().position(|one| one.step == steps::WORKTREE);
    if let Some(at) = tree.filter(|_| repo.is_empty()) {
        return Err(Miss {
            step: format!("{}/{at}", When::Before.id()),
            ..Page::Steps.miss(tr("无仓库的任务不能在新工作树中运行"))
        });
    }
    let rules = (draft.rules.collect(ai)).map_err(|err| Page::Rules.miss(err))?;
    let dir = match repo.is_empty() {
        true => dir_name(board, draft),
        false => String::new(),
    };
    let runner = match ai || draft.job.key == steps::COMMAND {
        // 插件的种类没有这一栏：不带
        false => None,
        true => {
            let look = runner_look(board, draft, &launch, program);
            if !look.problem.is_empty() {
                return Err(Page::Content.miss(look.problem));
            }
            let presets = board.presets();
            let own = (presets.iter())
                .find(|one| ai && one.id == preset.id)
                .and_then(|one| one.runner.as_ref());
            match runner::untouched(
                draft.runner.as_ref(),
                old.and_then(|old| old.runner.as_ref()),
            ) {
                Some(old) => Some(old.clone()),
                None => Runners::of(board.machine())
                    .pick(draft.runner.as_ref(), own)
                    .map_err(|err| Page::Content.miss(err))?,
            }
        }
    };
    // 替程序信任运行的目录：新建的，程序会问信任就替它记着（没人在场时才不会停在确认上）；编辑的
    // 换了程序、换了地方按新建的来，不然照原来的
    let asks = Program::with_args_on(board.machine(), &launch.command)
        .or(program)
        .is_some_and(Program::asks_trust);
    // 提示了「尚未信任」又把「保存时信任此目录」取消了的不信任；任务目录一律信任（同电脑版 `save`）
    let trust = asks
        && match old {
            Some(old) if !repo.is_empty() && !draft.untrusted => old.trust,
            _ => repo.is_empty() || !draft.untrusted || draft.trust_on_save,
        };
    let mut task = Task {
        id: match old {
            Some(old) => old.id.clone(),
            None => new_id(file, millis),
        },
        name,
        prompt,
        worktree: None,
        repo,
        dir,
        trust,
        preset,
        model,
        effort,
        confirm: confirm_used(draft, program, root),
        launch,
        custom: ai && draft.custom,
        // Windows 主机上用哪个 shell：编辑的照旧，新建的由主机定
        shell: old.map(|old| old.shell.clone()).unwrap_or_default(),
        // 运行过停用了的一次性任务改了时间算重新安排
        enabled: old.is_none_or(|old| old.enabled_after(&schedule, &draft.zone)),
        schedule,
        zone: draft.zone.clone(),
        check: String::new(),
        job,
        before,
        after,
        rules,
        runner,
        missed: draft.missed,
        overlap: draft.overlap,
        keep: draft.keep,
        notify_done: draft.notify_done,
        rev: old.map_or(0, |old| old.rev),
        on: draft.on.clone(),
    };
    task.follow_steps();
    // 编辑的这会儿它在别处变了（到点跑过、别处暂停）：只把这次改过的套上去
    if let (Some(base), Some(now)) = (old, now) {
        task = task_merge::merge(base, &task, now).map_err(|err| Page::Content.miss(err))?;
    }
    tasks::check(&task).map_err(|err| Page::Content.miss(err))?;
    let new = old.is_none();
    let id = task.id.clone();
    let op = TaskOp::Set {
        task: Box::new(task),
        new,
    };
    Ok(Save {
        call: Call {
            method: fr_core::protocol::method::TASK_APPLY,
            params: json!({ "ops": [op] }),
        },
        id,
    })
}

/// 任务详情的「尚未信任」提示（同电脑版 `TrustKey::of`）：问主机的 `trust.get`、程序名、仓库名。程序不问
/// 信任、没选仓库（任务目录每次运行前都信任）的是 None。
#[derive(Debug, Serialize)]
pub struct TrustLook {
    pub ask: tasks::TrustAsk,
    pub program: String,
    pub repo: String,
}

pub fn trust_look(board: &Board, id: &str) -> Option<TrustLook> {
    let task = board.task_def(id).filter(|task| !task.in_task_dir())?;
    let program = task.program().filter(|program| program.asks_trust())?;
    let command = task::program_prefix(task.program_command())?.to_string();
    Some(TrustLook {
        ask: tasks::TrustAsk {
            command,
            repo: task.repo.clone(),
            dir: task.dir.clone(),
            grant: false,
        },
        program: program.name.to_string(),
        repo: board.name_of(crate::board::GroupKind::Repo, &task.repo),
    })
}

/// 「信任此目录」成功后：任务还没记着替程序信任的记上（新建的工作树以后也先信任），要发的 `task.apply`
/// 动作；已经记着的是空的。
pub fn trust_ops(board: &Board, id: &str) -> Vec<TaskOp> {
    match board.task_def(id).filter(|task| !task.trust) {
        Some(task) => {
            let mut task = task.clone();
            task.trust = true;
            vec![TaskOp::Set {
                task: Box::new(task),
                new: false,
            }]
        }
        None => Vec::new(),
    }
}

/// 运行转为普通会话以后终端的名字（同电脑版 `detach_run`）：「任务名 时间」，会话页里认得出是哪一次。
pub fn detach_label(board: &Board, run: &str) -> Option<String> {
    let file = board.task_file();
    let run = file.runs.iter().find(|one| one.id == run)?;
    let task = file.task(&run.task)?;
    // 名字各台看着都一样：照主机的钟
    let now = file.clock.as_ref().map(|clock| clock.host_now());
    Some(format!(
        "{} {}",
        task.name,
        task_text::short_when(&run.at, now.as_ref())
    ))
}

/// 编辑框的模型列表读到哪了（界面去主机读，传进来）。
#[derive(Debug, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ListIn {
    Loading,
    Failed { err: String },
    Ready { list: tasks::ModelList },
}

/// 编辑框的模型一块（同电脑版 `render_model`、`model_list`）。
#[derive(Debug, Serialize)]
pub struct ModelsView {
    /// 下面直接点的几个
    pub chips: Vec<String>,
    /// 列表一共几个（不筛）；0 是没有列表
    pub total: usize,
    /// 模型下面写一句（读着、读不到）；`loading` 时前面转圈
    pub status: String,
    pub loading: bool,
    /// 按 `query` 筛过、分好组的
    pub groups: Vec<ModelGroup>,
    /// 列表里没有可列的时写的
    pub empty: String,
    /// 列表下面：从哪读的
    pub source: String,
    /// 能「重新读取」
    pub reload: bool,
    /// 要去主机上读：调它（`models.list`）；不用读的是 None
    pub ask: Option<Call>,
}

#[derive(Debug, Serialize)]
pub struct ModelGroup {
    pub name: String,
    pub models: Vec<tasks::ModelInfo>,
}

/// 模型多于这么多个时列表上面有搜索框（同电脑版 `SEARCH_FROM`）。
pub const SEARCH_FROM: usize = 12;

fn model_hit(query: &str, id: &str, name: &str) -> bool {
    let text = format!("{id} {name}").to_lowercase();
    (query.to_lowercase().split_whitespace()).all(|word| text.contains(word))
}

/// 模型一块怎么画：`list` 是界面读到哪了（还没去读的当在读），`now` 是现在（秒）、`online` 主机连着。
pub fn models_view(
    board: &Board,
    draft: &Draft,
    host: &str,
    list: ListIn,
    query: &str,
    now: u64,
    online: bool,
) -> ModelsView {
    let preset = chosen(board, draft);
    let program = preset
        .as_ref()
        .and_then(|preset| Program::with_args_on(board.machine(), &preset.command));
    let command = preset
        .as_ref()
        .map_or_else(String::new, |preset| preset.command.clone());
    let at_host = |text: String| task_text::fit_host(text, host);
    let mut view = ModelsView {
        chips: Vec::new(),
        total: 0,
        status: String::new(),
        loading: false,
        groups: Vec::new(),
        empty: String::new(),
        source: String::new(),
        reload: false,
        ask: None,
    };
    let push = |chips: &mut Vec<String>, id: &str, most: usize| {
        if !id.is_empty() && !chips.iter().any(|chip| chip == id) && chips.len() < most {
            chips.push(id.to_string());
        }
    };
    let common = program.map_or(&[][..], Program::common_models);
    let mut groups: Vec<ModelGroup> = Vec::new();
    let mut add = |group: String, model: tasks::ModelInfo| match groups.last_mut() {
        Some(last) if last.name == group => last.models.push(model),
        _ => groups.push(ModelGroup {
            name: group,
            models: vec![model],
        }),
    };
    let word = task::program_word(&command)
        .map(task::program_name)
        .unwrap_or_default();
    match program {
        // 认不出程序、主机没连着：只有几个常用的
        None => {
            for id in common {
                push(&mut view.chips, id, 4);
            }
        }
        Some(program) if !program.lists_models() => {
            for id in common {
                push(&mut view.chips, id, 4);
            }
            let aliases = task_text::claude_aliases();
            view.total = aliases.len();
            for (id, name, group) in aliases {
                let model = tasks::ModelInfo {
                    id: id.to_string(),
                    name: name.to_string(),
                };
                if model_hit(query, &model.id, &model.name) {
                    add(group.to_string(), model);
                }
            }
            view.source = tr("Claude Code 内置别名，也可输入完整模型名称。").to_string();
        }
        Some(_) if !online => {
            for id in common {
                push(&mut view.chips, id, 4);
            }
        }
        Some(program) => {
            view.ask = Some(Call {
                method: fr_core::protocol::method::MODELS_LIST,
                params: json!(tasks::ModelAsk {
                    command: command.clone(),
                    refresh: false,
                    wait: false,
                }),
            });
            let source = program.model_list();
            match list {
                ListIn::Loading => {
                    view.loading = true;
                    view.status = at_host(tf!("正在读取 {host} 上的模型…", host));
                    view.empty = at_host(match source {
                        Some(fr_core::program::Models::CodexCache) => {
                            tf!("正在读取 {host} 的 Codex 模型记录…", host)
                        }
                        _ => tf!(
                            "{host} · {command} · 运行中…",
                            host,
                            command = task_text::models_command(source, &word)
                        ),
                    });
                }
                ListIn::Failed { err } => {
                    view.status = tr("模型列表读取失败，请手动输入。").to_string();
                    view.empty = at_host(tf!(
                        "无法读取 {host} 的模型列表：{err}。请手动输入模型名称。",
                        host,
                        err
                    ));
                    view.reload = true;
                }
                ListIn::Ready { list } => {
                    let by_provider = source.is_some_and(fr_core::program::Models::by_provider);
                    let listed = |id: &str| list.models.iter().any(|model| model.id == id);
                    // 这台主机上别的任务用这个程序时填过的，加上常用的（主机上有的）
                    let used: Vec<String> = (board.task_file().tasks.iter())
                        .filter(|task| task.program() == Some(program) && !task.custom)
                        .map(|task| task.model.clone())
                        .collect();
                    for id in used
                        .iter()
                        .map(String::as_str)
                        .chain(common.iter().copied())
                    {
                        if listed(id) {
                            push(&mut view.chips, id, 3);
                        }
                    }
                    if !by_provider {
                        for model in &list.models {
                            push(&mut view.chips, &model.id, 3);
                        }
                    }
                    view.total = list.models.len();
                    for model in (list.models.iter())
                        .filter(|model| model_hit(query, &model.id, &model.name))
                    {
                        let group = match by_provider {
                            true => model.id.split('/').next().unwrap_or_default().to_string(),
                            false => String::new(),
                        };
                        add(group, model.clone());
                    }
                    let ago = task_text::ago(list.fetched, now);
                    view.source = at_host(match source {
                        Some(fr_core::program::Models::CodexCache) => {
                            tf!("{host} · Codex 账号可用模型 · {ago}", host, ago)
                        }
                        _ => tf!(
                            "{host} · {command} · {n} 个模型 · {ago}",
                            host,
                            command = task_text::models_command(source, &word),
                            n = list.models.len(),
                            ago
                        ),
                    });
                    view.reload = true;
                }
            }
        }
    }
    if view.total > 0 && groups.is_empty() {
        view.empty = tf!(
            "未找到匹配「{query}」的模型，可手动输入。",
            query = query.trim()
        );
    }
    view.groups = groups;
    view
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::store::Store;
    use fr_core::tasks::TaskFile;

    fn board() -> Board {
        let mut board = Board::new(false);
        board.set_store(Store::default());
        board.set_tasks(&TaskFile::default());
        board
    }

    fn filled(board: &Board) -> Draft {
        let mut draft = draft(board, "").unwrap();
        draft.name = "每日评审".into();
        draft.prompt = "评审昨天的提交，只读".into();
        draft
    }

    fn saved(save: &Save) -> Task {
        serde_json::from_value(save.call.params["ops"][0]["task"].clone()).unwrap()
    }

    fn filling(key: &str, typed: &[(&str, &str)]) -> Filling {
        Filling {
            key: key.into(),
            typed: Some(
                (typed.iter())
                    .map(|(id, text)| (id.to_string(), text.to_string()))
                    .collect(),
            ),
            ..Filling::default()
        }
    }

    #[test]
    fn 命令类的_不要提示词和预设_只留重试() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let mut board = board();
        let mut draft = draft(&board, "").unwrap();
        draft.name = "每日备份".into();
        draft.model = "opus".into();
        draft.job = filling(steps::COMMAND, &[("line", "")]);
        let miss = save(&board, &draft, false, 1).unwrap_err();
        assert_eq!(
            (miss.page, miss.error.as_str()),
            (Page::Content, "请填写「命令」")
        );
        draft.job = filling(steps::COMMAND, &[("line", "./backup.sh\n./verify.sh")]);
        draft.rules.limited = true;
        draft.rules.retry = true;
        let look = look(&board, &draft, "dev", false);
        assert_eq!(look.briefs.content, "命令 · 不选仓库");
        assert_eq!(
            (look.run_text.as_str(), look.run_code),
            ("./backup.sh", true)
        );
        assert_eq!(look.briefs.rules, "重试 2 次");
        assert!(look.trust.is_none() && !look.stays);
        let mut task = saved(&save(&board, &draft, false, 1).unwrap());
        assert_eq!(
            task.job.as_ref().unwrap().line(),
            "./backup.sh\n./verify.sh"
        );
        assert!(task.preset.id.is_empty() && task.model.is_empty() && !task.trust);
        assert_eq!((task.rules.wait, task.rules.retry.unwrap().times), (0, 2));

        // 再打开还是它；换成 AI 程序时选着头一个预设
        task.rev = 3;
        board.set_tasks(&TaskFile {
            tasks: vec![task.clone()],
            ..TaskFile::default()
        });
        let again = super::draft(&board, &task.id).unwrap();
        assert_eq!(again.job.values["line"], json!("./backup.sh\n./verify.sh"));
        assert_eq!(again.preset, "claude");
        assert_eq!(saved(&save(&board, &again, false, 1).unwrap()), task);
    }

    #[test]
    fn 运行环境_没动过照预设_动过的留着() {
        use crate::start::tests::{in_box, with_box};
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let mut board = board();
        with_box(&mut board, "定时任务的主机");
        let mut draft = filled(&board);
        assert_eq!(look(&board, &draft, "dev", false).runner.text, "主机");
        assert!(
            saved(&save(&board, &draft, false, 1).unwrap())
                .runner
                .is_none()
        );
        // 选了没填
        draft.runner = Some(in_box(""));
        let miss = save(&board, &draft, false, 1).unwrap_err();
        assert_eq!(
            (miss.page, miss.error.as_str()),
            (Page::Content, "请填写「镜像」")
        );
        draft.runner = Some(in_box("node:22"));
        let one = look(&board, &draft, "dev", false).runner;
        assert_eq!(one.text, "Docker 容器 · node:22");
        assert_eq!(one.note, "可访问 任务目录、~/.claude");
        draft.repo = "/src/demo".into();
        let note = |draft: &Draft| look(&board, draft, "dev", false).runner.note;
        assert_eq!(note(&draft), "可访问 仓库目录、~/.claude");
        draft.before = vec![filling(steps::WORKTREE, &[])];
        assert_eq!(note(&draft), "可访问 新工作树、~/.claude");
        // 自定义命令放不进去
        (draft.custom, draft.command) = (true, "claude | tee log".into());
        let miss = save(&board, &draft, false, 1).unwrap_err();
        assert!(miss.error.starts_with("命令含「|」"), "{}", miss.error);
        draft.custom = false;
        let task = saved(&save(&board, &draft, false, 1).unwrap());
        assert_eq!(task.runner.as_ref().unwrap().runner, "box/docker");
        // 命令类的怎么写都行；插件带来的没有这一项
        draft.job = filling(steps::COMMAND, &[("line", "a && b")]);
        let one = look(&board, &draft, "dev", false).runner;
        assert_eq!((one.shown, one.problem.as_str()), (true, ""));
        assert_eq!(one.note, "可访问 新工作树");
        assert!(save(&board, &draft, false, 1).is_ok());
        draft.job = filling("none/http", &[]);
        assert!(!look(&board, &draft, "dev", false).runner.shown);

        // 任务上写明了在主机上运行：预设没选运行环境，改别的也不丢
        let mut host = task;
        host.runner = Some(fr_core::runners::Picked::none());
        board.set_tasks(&TaskFile {
            tasks: vec![host.clone()],
            ..TaskFile::default()
        });
        let mut again = super::draft(&board, &host.id).unwrap();
        again.name = "改了名".into();
        let task = saved(&save(&board, &again, false, 1).unwrap());
        assert_eq!(task.runner, host.runner);
    }

    #[test]
    fn 换成插件的种类_不带运行环境() {
        use crate::start::tests::{in_box, with_box};
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let mut board = board();
        with_box(&mut board, "定时任务换种类的主机");
        let mut draft = filled(&board);
        draft.runner = Some(in_box("node:22"));
        assert!(
            saved(&save(&board, &draft, false, 1).unwrap())
                .runner
                .is_some()
        );
        // 这一栏不画了，选过的不算
        let hosted = json!({ "offers": [
            { "plugin": "box", "id": "docker", "name": "Docker 容器", "kind": "runner",
              "fields": [{ "id": "image", "label": "镜像", "kind": "text", "required": true }] },
            { "plugin": "web", "id": "http", "name": "请求网址", "kind": "job" },
        ] });
        let hosted = serde_json::from_value(hosted).unwrap();
        fr_core::program::hosted("定时任务换种类的主机", &hosted);
        draft.job = filling("web/http", &[]);
        assert!(!look(&board, &draft, "dev", false).runner.shown);
        assert_eq!(saved(&save(&board, &draft, false, 1).unwrap()).runner, None);
    }

    #[test]
    fn 编辑的时候别处也改了_各改各的都留着_同一样的写明是哪样() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let mut board = board();
        let mut task = saved(&save(&board, &filled(&board), false, 42).unwrap());
        task.rev = 7;
        let put = |board: &mut Board, task: &Task| {
            board.set_tasks(&TaskFile {
                tasks: vec![task.clone()],
                ..TaskFile::default()
            })
        };
        put(&mut board, &task);
        // 打开、改了提示词；这会儿别处暂停了它、改了名
        let mut mine = draft(&board, &task.id).unwrap();
        let text = serde_json::to_string(&mine).unwrap();
        mine = serde_json::from_str(&text).unwrap();
        mine.prompt = "仔细看".into();
        let mut there = task.clone();
        (there.rev, there.enabled, there.name) = (9, false, "别处改的名".into());
        put(&mut board, &there);
        let done = saved(&save(&board, &mine, false, 99).unwrap());
        assert_eq!((done.rev, done.enabled), (9, false));
        assert_eq!(
            (done.name.as_str(), done.prompt.as_str()),
            ("别处改的名", "仔细看")
        );
        // 两边改了同一样
        mine.name = "这边改的名".into();
        let miss = save(&board, &mine, false, 99).unwrap_err();
        assert_eq!(miss.error, "「名称」已在别处修改，请关闭后重新打开");
        // 别处删掉了
        board.set_tasks(&TaskFile::default());
        let miss = save(&board, &mine, false, 99).unwrap_err();
        assert_eq!(miss.error, "任务已在别处删除，请关闭后重新打开");
    }

    #[test]
    fn 前后步骤_运行规则_没填对的说在哪一页哪一步() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let board = board();
        let mut draft = filled(&board);
        draft.repo = "/src/demo".into();
        draft.before = vec![
            filling(steps::CHECK, &[("line", "git diff --quiet")]),
            filling(steps::WORKTREE, &[("base", "remote")]),
        ];
        draft.after = vec![filling(steps::COMMAND, &[("line", ""), ("limit", "5")])];
        let miss = save(&board, &draft, false, 1).unwrap_err();
        assert_eq!((miss.page, miss.step.as_str()), (Page::Steps, "after/0"));
        assert_eq!(miss.error, "运行命令 · 请填写「命令」");
        draft.after[0] = filling(steps::COMMAND, &[("line", "npm test"), ("limit", "5")]);
        let look = look(&board, &draft, "dev", false);
        assert_eq!(look.briefs.steps, "运行前 2 · 运行后 1");
        assert!(look.trust.unwrap().after.contains("新工作树"));
        let task = saved(&save(&board, &draft, false, 1).unwrap());
        assert_eq!(task.check, "git diff --quiet");
        assert_eq!(task.worktree, Some(tasks::WorktreeBase::Remote));
        assert_eq!((task.before.len(), task.after[0].limit()), (2, 5));

        draft.repo.clear();
        let miss = save(&board, &draft, false, 1).unwrap_err();
        assert_eq!((miss.page, miss.step.as_str()), (Page::Steps, "before/1"));
        draft.before.truncate(1);
        draft.rules.limited = true;
        draft.rules.wait = "0".into();
        assert_eq!(
            save(&board, &draft, false, 1).unwrap_err().page,
            Page::Rules
        );
        draft.time = "x".into();
        assert_eq!(save(&board, &draft, false, 1).unwrap_err().page, Page::Time);
    }

    #[test]
    fn 新建_默认选头一个_ai_程序_每天九点_命令照预设拼() {
        let board = board();
        let mut draft = filled(&board);
        assert_eq!(draft.preset, "claude");
        draft.model = "opus".into();
        draft.effort = "high".into();
        draft.confirm = Confirm::ReadOnly;
        let done = save(&board, &draft, false, 1_000).unwrap();
        assert_eq!(done.call.method, "task.apply");
        assert_eq!(done.call.params["ops"][0]["new"], true);
        assert_eq!(done.id, "task1000");
        let task = saved(&done);
        assert_eq!(task.id, "task1000");
        assert_eq!(
            task.schedule,
            Schedule::Daily {
                time: Time::new(9, 0)
            }
        );
        assert!(task.launch.command.starts_with("claude"));
        assert!(task.launch.command.contains("--model opus"));
        assert!(task.launch.command.contains("--effort high"));
        // 不选仓库：在任务目录里运行，替程序信任它
        assert!(task.repo.is_empty() && !task.dir.is_empty());
        assert!(task.trust);
        assert!(task.enabled);
    }

    #[test]
    fn 缺名称_缺提示词_时间写错都不让存() {
        let board = board();
        let mut draft = filled(&board);
        draft.name = " ".into();
        assert!(save(&board, &draft, false, 1).is_err());
        let mut draft = filled(&board);
        draft.prompt.clear();
        assert!(save(&board, &draft, false, 1).is_err());
        let mut draft = filled(&board);
        draft.time = "25:00".into();
        assert!(save(&board, &draft, false, 1).is_err());
        assert!(
            !look(&board, &draft, "host", false)
                .schedule_problem
                .is_empty()
        );
        let mut draft = filled(&board);
        draft.kind = Kind::Weekly;
        draft.days.clear();
        assert!(save(&board, &draft, false, 1).is_err());
        let mut draft = filled(&board);
        draft.kind = Kind::Cron;
        draft.cron = "* * *".into();
        assert!(save(&board, &draft, false, 1).is_err());
    }

    #[test]
    fn 自定义命令_不加模型和确认方式() {
        let board = board();
        let mut draft = filled(&board);
        draft.custom = true;
        draft.command = "claude --model sonnet".into();
        draft.model = "opus".into();
        draft.confirm = Confirm::SkipAll;
        let task = saved(&save(&board, &draft, false, 1).unwrap());
        assert_eq!(task.launch.command, "claude --model sonnet");
        assert!(task.model.is_empty());
        assert_eq!(task.confirm, Confirm::Default);
        let look = look(&board, &draft, "host", false);
        assert_eq!(look.confirms.len(), 1);
        assert!(!look.takes_model);
    }

    #[test]
    fn 编辑_保留修订号和_id_表单读回原来的值() {
        let mut board = board();
        let mut first = filled(&board);
        first.kind = Kind::Weekly;
        first.days = vec![5, 1];
        first.time = "07:30".into();
        let mut task = saved(&save(&board, &first, false, 42).unwrap());
        task.rev = 7;
        task.enabled = false;
        board.set_tasks(&TaskFile {
            tasks: vec![task.clone()],
            ..TaskFile::default()
        });
        let mut again = draft(&board, &task.id).unwrap();
        assert_eq!(again.kind, Kind::Weekly);
        assert_eq!(again.days, vec![1, 5]);
        assert_eq!(again.time, "07:30");
        again.name = "改名".into();
        let done = save(&board, &again, false, 99).unwrap();
        assert!(done.call.params["ops"][0].get("new").is_none());
        let changed = saved(&done);
        assert_eq!((changed.id.as_str(), changed.rev), (task.id.as_str(), 7));
        assert_eq!(changed.dir, task.dir);
        // 人暂停的任务没改时间：还是暂停
        assert!(!changed.enabled);
    }

    #[test]
    fn root_上全部跳过用不了的程序改回按程序设置() {
        let board = board();
        let mut draft = filled(&board);
        draft.confirm = Confirm::SkipAll;
        let as_user = saved(&save(&board, &draft, false, 1).unwrap());
        assert_eq!(as_user.confirm, Confirm::SkipAll);
        let as_root = saved(&save(&board, &draft, true, 1).unwrap());
        assert_eq!(as_root.confirm, Confirm::Default);
    }

    #[test]
    fn 选了仓库_尚未信任_取消保存时信任就不替程序信任() {
        let board = board();
        let mut draft = filled(&board);
        draft.repo = "/src/demo".into();
        assert!(saved(&save(&board, &draft, false, 1).unwrap()).trust);
        draft.untrusted = true;
        draft.trust_on_save = false;
        assert!(!saved(&save(&board, &draft, false, 1).unwrap()).trust);
        draft.trust_on_save = true;
        assert!(saved(&save(&board, &draft, false, 1).unwrap()).trust);
        // 选了仓库、程序会问信任：位置下面要问主机
        let look = look(&board, &draft, "dev", false);
        assert!(
            look.trust
                .is_some_and(|trust| trust.ask.repo == "/src/demo")
        );
    }

    #[test]
    fn 切到高级带过去表达式_claude_的模型列内置别名() {
        let board = board();
        let draft = filled(&board);
        let look = look(&board, &draft, "dev", false);
        assert_eq!(look.cron_text, "0 9 * * *");
        assert!(look.model_usable && look.effort_usable);
        let view = models_view(&board, &draft, "dev", ListIn::Loading, "", 0, true);
        assert!(view.ask.is_none() && view.total > 0);
        assert!(
            view.groups
                .iter()
                .any(|group| group.models.iter().any(|model| model.id == "opus"))
        );
        let view = models_view(&board, &draft, "dev", ListIn::Loading, "sonnet", 0, true);
        let ids: Vec<&str> = (view.groups.iter())
            .flat_map(|group| group.models.iter().map(|model| model.id.as_str()))
            .collect();
        // 编号、名字里有就算（opusplan 写着「Sonnet 执行」）
        assert!(ids.contains(&"sonnet") && ids.contains(&"opusplan") && !ids.contains(&"opus"));
    }
}
