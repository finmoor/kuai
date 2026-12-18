//! 新建、编辑定时任务的表单。界面只管填（[`Draft`]），这里给选项和跟着填的内容变的说明
//! （[`look`]：能选哪些确认方式、将运行什么命令、接下来几次在什么时候），保存时收拢成任务
//! （[`save`]）。规矩和电脑版的编辑器、命令行的 `kuai task add` 是同一套：命令按预设、模型、思考
//! 深度、确认方式拼（[`fr_core::task::compose`]），能不能存由 [`fr_core::tasks::check`] 说了算。

use anyhow::{Result, anyhow, bail};
use fr_core::i18n::tr;
use fr_core::preset::{self, Preset};
use fr_core::program::Program;
use fr_core::schedule::{Date, Schedule, Time, Wall};
use fr_core::task::{self, Confirm, Launch, PromptVia};
use fr_core::tasks::{self, Missed, Overlap, PresetRef, Task, TaskOp, WorktreeBase};
use fr_core::{task_text, tf};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::board::{Board, RepoView, Tool, tool_named};
use crate::start::{Call, term_efforts, term_takes_model};

/// 表单里填的。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    /// 改的是哪个任务；空的是新建
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub prompt: String,
    /// 仓库；空的是不选仓库，在任务目录里运行
    pub repo: String,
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
    /// 每次运行新建工作树
    pub worktree: bool,
    pub base: WorktreeBase,
    pub check: String,
    pub missed: Missed,
    pub overlap: Overlap,
    pub keep: u32,
    pub notify_done: bool,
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

/// 跟着填的内容变的选项和说明。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Look {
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
    /// 选了「在新工作树中运行」时的说明
    pub worktree_note: String,
    /// 按哪台的时间、下次什么时候
    pub time_note: String,
    /// 表达式接下来几次
    pub next: Vec<String>,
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
}

/// 能给任务选的预设：显示着的、有命令的。
fn listed(board: &Board) -> Vec<Preset> {
    preset::resolved(board.store())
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
            let old = &board.task_def(&draft.id)?.preset;
            (old.id == draft.preset).then(|| old.clone())
        })
}

/// 主机现在的本地时间；还没收到任务那一份时不知道。
fn host_now(board: &Board) -> Option<Wall> {
    (board.task_file().clock.as_ref()).map(|clock| clock.host_now())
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
    let today = host_now(board).map_or_else(String::new, |now| {
        Date::new(now.year, now.month, now.day).to_string()
    });
    if id.is_empty() {
        let presets = listed(board);
        let preset = (presets.iter())
            .find(|preset| Program::with_args(&preset.run()).is_some())
            .or(presets.first());
        return Ok(Draft {
            id: String::new(),
            name: String::new(),
            prompt: String::new(),
            repo: String::new(),
            preset: preset.map(|preset| preset.id.clone()).unwrap_or_default(),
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
            worktree: false,
            base: WorktreeBase::Head,
            check: String::new(),
            missed: Missed::CatchUp,
            overlap: Overlap::Skip,
            keep: 3,
            notify_done: false,
        });
    }
    let task = board
        .task_def(id)
        .ok_or_else(|| anyhow!(tf!("任务 {id} 不存在", id)))?;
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
        name: task.name.clone(),
        prompt: task.prompt.clone(),
        repo: task.repo.clone(),
        preset: task.preset.id.clone(),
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
        worktree: task.worktree.is_some(),
        base: task.worktree.unwrap_or_default(),
        check: task.check.clone(),
        missed: task.missed,
        overlap: task.overlap,
        keep: task.keep,
        notify_done: task.notify_done,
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
fn program_of(draft: &Draft, preset: Option<&PresetRef>) -> Option<Program> {
    match draft.custom {
        true => Program::with_args(&draft.command),
        false => preset.and_then(|preset| Program::with_args(&preset.command)),
    }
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

fn launch_of(draft: &Draft, preset: Option<&PresetRef>, root: bool) -> Launch {
    if draft.custom {
        return task::custom_launch(&draft.command);
    }
    let program = program_of(draft, preset);
    let (model, effort) = model_used(draft, program);
    task::compose(
        preset.map_or("", |preset| preset.command.as_str()),
        program,
        &model,
        &effort,
        confirm_used(draft, program, root),
    )
}

/// 仓库路径的最后一段。
fn leaf(path: &str) -> &str {
    let path = path.trim_end_matches(['/', '\\']);
    path.rsplit(['/', '\\']).next().unwrap_or(path)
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

/// 选项和说明。`host`：这台主机的名称；`root`：它的常驻进程以 root 运行。
pub fn look(board: &Board, draft: &Draft, host: &str, root: bool) -> Look {
    let preset = chosen(board, draft);
    let mut presets: Vec<PresetChoice> = listed(board)
        .iter()
        .map(|preset| PresetChoice {
            id: preset.id.clone(),
            name: preset.name.clone(),
            tool: tool_named(&preset::program_of(&preset.run())).unwrap_or(Tool::Command),
            gone: false,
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
        });
    }
    let program = program_of(draft, preset.as_ref());
    let takes_model = !draft.custom && term_takes_model(program);
    let efforts = match program.filter(|_| takes_model) {
        Some(program) if !(program.effort_needs_model() && draft.model.trim().is_empty()) => {
            term_efforts(program, draft.model.trim())
        }
        _ => Vec::new(),
    };
    let model_note = match program {
        _ if draft.custom => tr("模型、思考深度及确认方式以自定义命令为准。").to_string(),
        None => tr("无法识别预设程序。请在预设命令中指定模型和思考深度。").to_string(),
        Some(program) if program.effort_in_model(draft.model.trim()).is_some() => {
            tr("模型名称已含思考深度。").to_string()
        }
        Some(program) if program.effort_needs_model() && draft.model.trim().is_empty() => {
            tf!("请先选择 {program} 模型。", program = program.name)
        }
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
    let launch = launch_of(draft, preset.as_ref(), root);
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
    let worktree_note = match draft.worktree && !draft.repo.is_empty() {
        true => tf!(
            "每次新建工作树 {repo}.worktrees/任务名-月日-时分 及同名分支，未提交改动不受影响。会话结束时仅删除无改动的工作树。",
            repo = leaf(&draft.repo)
        ),
        false => String::new(),
    };
    let schedule = schedule_of(draft);
    let clock = board.task_file().clock.as_ref();
    let now = clock.map(|clock| clock.host_now());
    let mut time_note = String::new();
    let mut next = Vec::new();
    if let (Some(clock), Some(now)) = (clock, &now)
        && draft.kind != Kind::Manual
    {
        time_note = tf!(
            "{host} 时间 {now}（{zone}）。",
            host,
            zone = clock.offset_text(),
            now = format!("{:02}:{:02}", now.hour, now.minute)
        );
        if let Ok(schedule) = &schedule {
            match schedule.next_after(now) {
                Some(at) => {
                    time_note.push_str(&tf!(
                        "下次运行：{when}（{until}",
                        when = task_text::when(&at, now),
                        until = task_text::until(&at, now)
                    ));
                    time_note.push_str(tr("）"));
                }
                None => time_note.push_str(tr("计划时间已过，不再运行。")),
            }
            // 表达式：列接下来几次，写错了一眼看得出
            if draft.kind == Kind::Cron {
                let mut from = *now;
                for _ in 0..3 {
                    let Some(at) = schedule.next_after(&from) else {
                        break;
                    };
                    next.push(task_text::when(&at, now));
                    from = at;
                }
            }
        }
    }
    Look {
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
        command: launch.command.clone(),
        prompt_chip: task_text::prompt_chip(&launch),
        prompt_via: prompt_via.to_string(),
        place_note,
        worktree_note,
        time_note,
        next,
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

/// 新任务的 id：`task` 加毫秒数，重了往后加（同命令行）。
fn new_id(file: &tasks::TaskFile, millis: u64) -> String {
    (millis..)
        .map(|n| format!("task{n}"))
        .find(|id| file.task(id).is_none())
        .unwrap_or_default()
}

/// 「保存」要调的（`task.apply`）；缺了、填错了的是 Err（说明）。`millis`：现在（1970 年以来的毫秒数，
/// 给新任务起 id）；`can_check`：主机认得「运行前检查」（不认得的编辑时原样留着）。
pub fn save(
    board: &Board,
    draft: &Draft,
    root: bool,
    millis: u64,
    can_check: bool,
) -> Result<Save> {
    let file = board.task_file();
    let old = match draft.id.is_empty() {
        true => None,
        false => Some(
            file.task(&draft.id)
                .ok_or_else(|| anyhow!(tf!("任务 {id} 不存在", id = draft.id.as_str())))?,
        ),
    };
    let name = draft.name.trim().to_string();
    let prompt = draft.prompt.trim().to_string();
    if name.is_empty() {
        bail!(tr("请填写名称"));
    }
    if prompt.is_empty() {
        bail!(tr("请填写提示词"));
    }
    let preset = chosen(board, draft).ok_or_else(|| anyhow!(tr("请选择终端预设").to_string()))?;
    let launch = launch_of(draft, Some(&preset), root);
    if draft.custom && launch.command.is_empty() {
        bail!(tr("请填写命令"));
    }
    let schedule = schedule_of(draft)?;
    let program = program_of(draft, Some(&preset));
    let (model, effort) = model_used(draft, program);
    let repo = draft.repo.trim().to_string();
    let dir = match repo.is_empty() {
        true => dir_name(board, draft),
        false => String::new(),
    };
    // 替程序信任运行的目录：新建的，程序会问信任就替它记着（没人在场时才不会停在确认上）；编辑的
    // 换了程序、换了地方按新建的来，不然照原来的
    let asks = Program::with_args(&launch.command)
        .or(program)
        .is_some_and(Program::asks_trust);
    let trust = match old {
        Some(old) if old.repo == repo && old.program() == Program::with_args(&launch.command) => {
            old.trust
        }
        _ => asks,
    };
    let task = Task {
        id: match old {
            Some(old) => old.id.clone(),
            None => new_id(file, millis),
        },
        name,
        prompt,
        worktree: (draft.worktree && !repo.is_empty()).then_some(draft.base),
        repo,
        dir,
        trust,
        preset,
        model,
        effort,
        confirm: confirm_used(draft, program, root),
        launch,
        custom: draft.custom,
        // Windows 主机上用哪个 shell：编辑的照旧，新建的由主机定
        shell: old.map(|old| old.shell.clone()).unwrap_or_default(),
        // 运行过停用了的一次性任务改了时间算重新安排
        enabled: old.is_none_or(|old| old.enabled_after(&schedule)),
        schedule,
        check: match (can_check, old) {
            (true, _) => draft.check.trim().to_string(),
            (false, Some(old)) => old.check.clone(),
            (false, None) => String::new(),
        },
        missed: draft.missed,
        overlap: draft.overlap,
        keep: draft.keep,
        notify_done: draft.notify_done,
        rev: old.map_or(0, |old| old.rev),
    };
    tasks::check(&task)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::store::Store;
    use fr_core::tasks::TaskFile;

    fn board() -> Board {
        let mut board = Board::new(None, false);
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

    #[test]
    fn 新建_默认选头一个_ai_程序_每天九点_命令照预设拼() {
        let board = board();
        let mut draft = filled(&board);
        assert_eq!(draft.preset, "claude");
        draft.model = "opus".into();
        draft.effort = "high".into();
        draft.confirm = Confirm::ReadOnly;
        let done = save(&board, &draft, false, 1_000, true).unwrap();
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
        assert!(save(&board, &draft, false, 1, true).is_err());
        let mut draft = filled(&board);
        draft.prompt.clear();
        assert!(save(&board, &draft, false, 1, true).is_err());
        let mut draft = filled(&board);
        draft.time = "25:00".into();
        assert!(save(&board, &draft, false, 1, true).is_err());
        assert!(
            !look(&board, &draft, "host", false)
                .schedule_problem
                .is_empty()
        );
        let mut draft = filled(&board);
        draft.kind = Kind::Weekly;
        draft.days.clear();
        assert!(save(&board, &draft, false, 1, true).is_err());
        let mut draft = filled(&board);
        draft.kind = Kind::Cron;
        draft.cron = "* * *".into();
        assert!(save(&board, &draft, false, 1, true).is_err());
    }

    #[test]
    fn 自定义命令_不加模型和确认方式() {
        let board = board();
        let mut draft = filled(&board);
        draft.custom = true;
        draft.command = "claude --model sonnet".into();
        draft.model = "opus".into();
        draft.confirm = Confirm::SkipAll;
        let task = saved(&save(&board, &draft, false, 1, true).unwrap());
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
        let mut task = saved(&save(&board, &first, false, 42, true).unwrap());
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
        let done = save(&board, &again, false, 99, true).unwrap();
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
        let as_user = saved(&save(&board, &draft, false, 1, true).unwrap());
        assert_eq!(as_user.confirm, Confirm::SkipAll);
        let as_root = saved(&save(&board, &draft, true, 1, true).unwrap());
        assert_eq!(as_root.confirm, Confirm::Default);
    }
}
