//! 任务详情、一次运行里和步骤、规则有关的：「步骤」一行、收场规则、各步的结果、先看哪一步、时限和重试的提示。

use std::borrow::Cow;
use std::collections::BTreeSet;

use fr_core::agent::Status;
use fr_core::i18n::tr;
use fr_core::rules::{Do, Quota};
use fr_core::runners::Picked;
use fr_core::steps::{self, End, Job, Step, StepRun, StepState, When, filled_cells};
use fr_core::task_text;
use fr_core::task_time::Times;
use fr_core::tasks::{Outcome, Run, RunState, Task};
use fr_core::tf;
use serde::Serialize;

use crate::runner::Runners;
use crate::task_edit::{KindMark, Kit};

/// 信息卡上的一格：「等待回答 最多 2 小时」。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Fact {
    pub label: String,
    pub value: String,
}

fn fact(label: &str, value: String) -> Fact {
    Fact {
        label: label.to_string(),
        value,
    }
}

/// 「步骤」一行里的一块：运行前的，运行内容，运行后的。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ChainStep {
    /// 「插件/编号」；运行 AI 程序的是空的
    pub key: String,
    /// 命令写它的头一行
    pub name: String,
    pub code: bool,
    /// 运行内容是 AI 程序的画它的图标，不看这个
    pub mark: KindMark,
    /// 是运行内容
    pub core: bool,
    /// 悬停：「运行命令：npm ci」
    pub tip: String,
    /// 提供它的插件停用、卸载了
    pub gone: bool,
}

/// 一次运行里的一步，运行内容也算一步。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RunStep {
    /// 第几步（`task.step` 的 `index`）；运行内容没有
    pub index: Option<u32>,
    /// `before`、`run`、`after`
    pub part: String,
    /// 「运行前」「运行」「运行后」
    pub part_name: String,
    pub name: String,
    pub code: bool,
    pub mark: KindMark,
    /// 是 AI 程序：画它的图标，不看 `mark`
    pub ai: bool,
    /// `wait`、`busy`、`ask`、`ok`、`fail`、`skip`
    pub state: String,
    /// 「成功」
    pub label: String,
    /// 颜色（`acc`、`warn`、`ok`、`bad`、`mute`）
    pub tone: String,
    /// 一句结果；失败的是原因
    pub text: String,
    /// 看输出时接在末尾的：失败的原因，命令的是退出码
    pub end: String,
    /// 有网页可看的（合并请求）
    pub url: String,
    /// 有输出可看（`task.step`）；正在做的也看得到
    pub output: bool,
    /// 「用时 9 秒」；没做的是空的
    pub took: String,
}

/// 自动回答过的一次。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct AnswerView {
    /// 「09:12」
    pub at: String,
    /// 那时主机是几点（「主机 17:12」）；一样的是空的
    pub at_host: String,
    /// 「命令」「文件」「网址」「提问」
    pub on: String,
    pub asked: String,
    /// 「允许」「拒绝」，提问的写回答了什么
    pub said: String,
    pub denied: bool,
    /// 照的规则，一条一行
    pub rules: String,
}

/// 一行命令；还有别的行的末尾加「…」。
fn short(text: &str) -> String {
    let mut lines = text.trim().lines();
    let first = lines.next().unwrap_or_default().trim_end();
    match lines.next() {
        Some(_) => format!("{first} …"),
        None => first.to_string(),
    }
}

/// 「将运行」一栏：命令类的写命令，插件的没有。
pub fn command_of(task: &Task) -> Option<Cow<'_, str>> {
    let job = task.job.as_ref()?;
    Some(match job.job.as_str() {
        steps::COMMAND => short(job.line()).into(),
        _ => "".into(),
    })
}

/// 插件带来的任务种类填了的几样；命令写在「将运行」里。
pub fn facts(kit: &Kit, task: &Task) -> Vec<Fact> {
    let Some(job) = task.job.as_ref().filter(|job| job.job != steps::COMMAND) else {
        return Vec::new();
    };
    (kit.kinds.job(&job.job).into_iter())
        .flat_map(|kind| filled_cells(&kind.fields, &job.values))
        .map(|(field, text)| fact(field.shown(), text))
        .collect()
}

/// 收场规则里设了的；照默认的不写。
pub fn rules(task: &Task) -> Vec<Fact> {
    let (set, ai) = (&task.rules, task.job.is_none());
    let mut out = Vec::new();
    if ai && set.wait > 0 {
        let time = fr_core::rules::span(set.wait);
        out.push(fact(tr("等待回答"), tf!("最多 {time}", time)));
    }
    if ai && !set.answers.is_empty() {
        let n = set.answers.len();
        out.push(fact(tr("自动回答"), tf!("{n} 条", n)));
    }
    if ai && set.quota == Quota::Stop {
        out.push(fact(tr("额度用完时"), tr("结束本次运行").to_string()));
    }
    if let Some(retry) = &set.retry {
        let time = fr_core::rules::span(retry.every);
        let text = tf!("重试 {n} 次，间隔 {time}", n = retry.times, time);
        out.push(fact(tr("运行失败"), text));
    }
    out
}

/// 「步骤」一行；一步也没设的是空的。`program` 是 AI 程序的名字。
pub fn chain(kit: &Kit, task: &Task, program: &str) -> Vec<ChainStep> {
    if task.before.is_empty() && task.after.is_empty() {
        return Vec::new();
    }
    let one = |step: &Step| {
        let kind = kit.step_name(&step.step);
        let code = matches!(step.step.as_str(), steps::COMMAND | steps::CHECK);
        let text = kit.kinds.step_text(step);
        ChainStep {
            key: step.step.clone(),
            name: match code {
                true => short(step.line()),
                false => kind.clone(),
            },
            code,
            mark: kit.step_mark(&step.step),
            core: false,
            tip: match code {
                true => format!("{kind}{}{}", tr("："), step.line().trim()),
                false => text,
            },
            gone: step.plugged().is_some() && kit.kinds.step(&step.step).is_none(),
        }
    };
    let job = task.job.as_ref().map_or("", |job| job.job.as_str());
    let core = ChainStep {
        key: job.to_string(),
        name: match job {
            "" => program.to_string(),
            _ => kit.job_name(job),
        },
        code: false,
        mark: kit.job_mark(job),
        core: true,
        tip: String::new(),
        gone: (task.job.as_ref()).is_some_and(|job| job_gone(kit, job)),
    };
    (task.before.iter().map(one))
        .chain([core])
        .chain(task.after.iter().map(one))
        .collect()
}

/// 任务种类的插件停用、卸载了。
fn job_gone(kit: &Kit, job: &Job) -> bool {
    job.plugged().is_some() && kit.kinds.job(&job.job).is_none()
}

/// 任务用着、现在没有的一样。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Lost {
    /// `job`、`runner`、`step`
    pub kind: String,
    /// 「插件/编号」
    pub key: String,
    /// 带来它的插件
    pub plugin: String,
}

/// 用着的插件停用、卸载了的：任务种类、运行环境（`runner`，[`Task::runner_in`] 说的）、步骤，一个插件一条。
pub fn lost(kit: &Kit, runners: &Runners, task: &Task, runner: Option<&Picked>) -> Vec<Lost> {
    let job = (task.job.iter())
        .filter(|job| job_gone(kit, job))
        .map(|job| ("job", job.job.as_str()));
    let runner = (runner.iter())
        .map(|runner| runner.runner.as_str())
        .filter(|key| !key.is_empty() && !runners.has(key))
        .map(|key| ("runner", key));
    let steps = (task.before.iter().chain(&task.after))
        .filter(|step| step.plugged().is_some() && kit.kinds.step(&step.step).is_none())
        .map(|step| ("step", step.step.as_str()));
    let mut told = BTreeSet::new();
    (job.chain(runner).chain(steps))
        .map(|(kind, key)| Lost {
            kind: kind.to_string(),
            key: key.to_string(),
            plugin: key.split('/').next().unwrap_or_default().to_string(),
        })
        .filter(|one| told.insert(one.plugin.clone()))
        .collect()
}

/// 一次运行的各步；没设步骤的是空的。`talk`：结束以后接着聊的对话报的状态。
pub fn run_steps(
    kit: &Kit,
    task: &Task,
    run: &Run,
    state: RunState,
    talk: Option<Status>,
    program: &str,
) -> Vec<RunStep> {
    if run.steps.is_empty() {
        return Vec::new();
    }
    let part = |when: When| match when {
        When::Before => ("before", When::Before.label()),
        When::After => ("after", When::After.label()),
    };
    let one = |(ix, step): (usize, &StepRun)| {
        let (state, tone) = match step.state {
            StepState::Waiting => ("wait", "mute"),
            StepState::Running => ("busy", "acc"),
            StepState::Ok => ("ok", "ok"),
            StepState::Failed => ("fail", "bad"),
            StepState::Skipped => ("skip", "mute"),
        };
        let (id, name) = part(step.when);
        let code = matches!(step.step.as_str(), steps::COMMAND | steps::CHECK);
        // 记着的是运行时的名字：照现在的语言写，插件没了才用它
        let known = (!code).then(|| kit.known_step(&step.step)).flatten();
        RunStep {
            index: Some(ix as u32),
            part: id.to_string(),
            part_name: name.to_string(),
            name: known.unwrap_or_else(|| task_text::reason(&step.name)),
            code,
            mark: kit.step_mark(&step.step),
            ai: false,
            state: state.to_string(),
            label: step.state.label().to_string(),
            tone: tone.to_string(),
            text: task_text::reason(&step.message),
            end: match (step.state, step.exit) {
                (StepState::Failed, Some(code)) => tf!("退出码 {code}", code),
                (StepState::Failed, None) => task_text::reason(&step.message),
                _ => String::new(),
            },
            url: step.url.clone(),
            output: step.output || step.state == StepState::Running && step.step != steps::WORKTREE,
            took: (step.seconds.filter(|_| step.state != StepState::Skipped))
                .map(|seconds| tf!("用时 {took}", took = task_text::duration(seconds)))
                .unwrap_or_default(),
        }
    };
    let mut all: Vec<RunStep> = run.steps.iter().enumerate().map(one).collect();
    let after = (run.steps.iter())
        .position(|step| step.when == When::After)
        .unwrap_or(all.len());
    all.insert(after, core(kit, task, run, state, talk, program));
    all
}

/// 运行内容这一步。
fn core(
    kit: &Kit,
    task: &Task,
    run: &Run,
    now: RunState,
    talk: Option<Status>,
    program: &str,
) -> RunStep {
    let why = || task_text::reason(&run.reason);
    let exit = || match (run.last.is_empty(), run.exit) {
        (true, Some(code)) if code != 0 => tf!("退出码 {code}", code),
        _ => run.last.clone(),
    };
    let or = |text: String, other: &dyn Fn() -> String| match text.is_empty() {
        true => other(),
        false => text,
    };
    let stopped = (run.steps.iter()).any(|step| step.when == When::Before && halted(step));
    let none = String::new;
    let (state, label, text) = match (run.outcome, run.end) {
        (Outcome::Waiting, _) if run.wait.is_some() => ("wait", now.label(), none()),
        (Outcome::Waiting, _) => ("wait", StepState::Waiting.label(), none()),
        // 运行前的一步拦下的，原因写在那一步
        (Outcome::Skipped | Outcome::Failed, _) if stopped => {
            ("skip", StepState::Skipped.label(), none())
        }
        (Outcome::Skipped, _) => ("skip", StepState::Skipped.label(), why()),
        (Outcome::Failed, _) => ("fail", StepState::Failed.label(), why()),
        _ if run.detached => ("skip", now.label(), none()),
        _ if run.ended.is_some() && talk == Some(Status::Waiting) => (
            "ask",
            RunState::Asking.label(),
            RunState::Asking.label().to_string(),
        ),
        _ if run.ended.is_some() && matches!(talk, Some(Status::Starting | Status::Running)) => {
            ("busy", StepState::Running.label(), none())
        }
        _ if run.stopped => ("skip", RunState::Stopped.label(), none()),
        (_, Some(End::Failed)) => ("fail", StepState::Failed.label(), or(why(), &exit)),
        (_, Some(End::Timeout | End::Interrupted)) => {
            ("fail", now.label(), or(why(), &|| now.label().to_string()))
        }
        // 主体成了：失败的是运行后的一步
        (_, Some(End::Ok | End::Step)) => ("ok", StepState::Ok.label(), run.last.clone()),
        (_, None) => match now {
            RunState::Asking => (
                "ask",
                now.label(),
                or(run.asked.clone(), &|| now.label().to_string()),
            ),
            RunState::Quota => ("ask", now.label(), now.label().to_string()),
            RunState::Unknown => ("wait", now.label(), now.label().to_string()),
            state if state.finished() => ("ok", StepState::Ok.label(), run.last.clone()),
            _ => ("busy", StepState::Running.label(), none()),
        },
    };
    let tone = match state {
        "busy" => "acc",
        "ask" => "warn",
        "ok" => "ok",
        "fail" => "bad",
        _ => "mute",
    };
    let (key, line) = ran(task, run);
    let (name, code) = match key {
        "" => (program.to_string(), false),
        _ if line.is_empty() => (kit.job_name(key), false),
        _ => (line, true),
    };
    RunStep {
        index: None,
        part: "run".to_string(),
        part_name: tr("运行").to_string(),
        name,
        code,
        mark: kit.job_mark(key),
        ai: key.is_empty(),
        state: state.to_string(),
        label: label.to_string(),
        tone: tone.to_string(),
        text,
        end: String::new(),
        url: String::new(),
        output: false,
        took: String::new(),
    }
}

/// 这次运行的是哪一种（任务后来可能改过）、命令的头一行；AI 程序的是空的。
fn ran<'a>(task: &'a Task, run: &Run) -> (&'a str, String) {
    let line = short(&run.launch);
    match &task.job {
        // 会自己退出、后面还有步骤的 AI 程序也直接运行
        _ if !run.direct => ("", String::new()),
        None if line.is_empty() || run.launch == task.program_command() => ("", String::new()),
        Some(job) if line.is_empty() => (&job.job, line),
        _ => (steps::COMMAND, line),
    }
}

/// 这次运行的是 AI 程序，不是命令。
pub fn is_ai(task: &Task, run: &Run) -> bool {
    ran(task, run).0.is_empty()
}

/// 这一步拦下了后面的：失败了，或者做过以后说不用运行。
fn halted(step: &StepRun) -> bool {
    match step.state {
        StepState::Failed => true,
        StepState::Skipped => step.started.is_some(),
        _ => false,
    }
}

/// 打开一次运行先看第几步：拦下的、失败的那步；还没到运行内容的看正在做的；别的看运行内容。
pub fn first_look(run: &Run, all: &[RunStep]) -> u32 {
    let core = all.iter().position(|one| one.part == "run").unwrap_or(0);
    // 记录里的第几步 → 连着运行内容数第几
    let at = |ix: usize| if ix < core { ix } else { ix + 1 };
    let bad = run.steps.iter().position(|step| match step.when {
        When::Before => halted(step),
        When::After => step.state == StepState::Failed,
    });
    let busy = (run.steps.iter())
        .position(|step| step.when == When::Before && step.state == StepState::Running);
    bad.or(busy).map_or(core, at) as u32
}

/// 失败的那一步叫什么（「步骤失败」的）；没有是空的。
pub fn failed_step(run: &Run) -> Option<&StepRun> {
    (run.steps.iter()).find(|step| step.state == StepState::Failed)
}

/// 各步合起来的一句：「5 步均已完成」「「npm test」失败」「正在运行「npm ci」」；没设步骤的是空的。
pub fn steps_text(all: &[RunStep]) -> String {
    let named = |state: &str| all.iter().find(|one| one.state == state);
    if all.is_empty() {
        return String::new();
    }
    if let Some(one) = named("fail") {
        return tf!("「{name}」失败", name = one.name.as_str());
    }
    if let Some(one) = named("ask") {
        return tf!(
            "「{name}」{state}",
            name = one.name.as_str(),
            state = one.label.as_str()
        );
    }
    if let Some(one) = named("busy") {
        return tf!("正在运行「{name}」", name = one.name.as_str());
    }
    let skipped = all.iter().filter(|one| one.state == "skip").count();
    let left = all.iter().filter(|one| one.state == "wait").count();
    match (left, skipped) {
        (0, 0) => tf!("{n} 步均已完成", n = all.len()),
        (0, n) => tf!("{n} 步已跳过", n),
        _ => tr("步骤未完成").to_string(),
    }
}

/// `task.cancel` 现在停得下什么：`run`（还没轮到运行内容、断了还没接上，这次不再运行）、`now`（正在做的运行内容，会话一起结束）、
/// `after`（运行后剩下的步骤）、`retry`（等着的重试）；空的是没有。
pub fn cancel(run: &Run) -> &'static str {
    match run.outcome {
        Outcome::Waiting => "run",
        // 断了、等着接着跑的：会话还没有，没有「结束」可点
        _ if run.cut && run.stoppable() => "run",
        _ if run.stoppable() => "now",
        Outcome::Started if run.end == Some(End::Ok) && run.unfinished() => "after",
        _ if run.retry.is_some() => "retry",
        _ => "",
    }
}

/// 几点，今天的只写时分。
fn clock_text(times: Option<&Times>, at: u64) -> String {
    times.map_or_else(String::new, |times| times.short(at as i64))
}

/// 同 [`clock_text`]，主机的不一样时附上：写在句子里的。
fn both(times: Option<&Times>, at: u64) -> String {
    times.map_or_else(String::new, |times| {
        times.clocks.within(times.short(at as i64), at as i64)
    })
}

/// 要提醒的一句：断了、等着接着跑，到时限前没人回答就结束、额度重置后接着跑、什么时候重试；没有是空的。
pub fn notice(run: &Run, state: RunState, times: Option<&Times>) -> String {
    let open = run.ended.is_none();
    match (run.deadline, &run.limit, run.retry) {
        _ if open && run.cut => tr("主机或 Kuai 重新启动，运行已中断，稍后自动继续。").to_string(),
        (Some(at), _, _) if open => tf!("{time} 前未回答将结束本次运行。", time = both(times, at)),
        (_, Some(limit), _) if open && state == RunState::Quota => match limit.resets {
            Some(at) => tf!(
                "额度将于 {time} 重置，届时自动继续。",
                time = both(times, at)
            ),
            None => tr("额度已用完，重置后自动继续。").to_string(),
        },
        (_, _, Some(at)) => tf!("将于 {time} 重试。", time = both(times, at)),
        _ => String::new(),
    }
}

/// 等着的重试：「14:30 重试」；没有是空的。
pub fn retry(run: &Run, times: Option<&Times>) -> String {
    match run.retry {
        Some(at) => tf!("{time} 重试", time = clock_text(times, at)),
        None => String::new(),
    }
}

/// 自动回答过的，先答的在前。
pub fn answers(run: &Run, times: Option<&Times>) -> Vec<AnswerView> {
    (run.answered.iter())
        .map(|one| AnswerView {
            at: clock_text(times, one.at),
            at_host: times
                .and_then(|times| times.clocks.host_said(one.at as i64))
                .unwrap_or_default(),
            on: one.on.label().to_string(),
            asked: one.asked.clone(),
            said: match one.r#do {
                Do::Allow | Do::Deny => one.r#do.label().to_string(),
                _ if one.text.is_empty() => one.r#do.label().to_string(),
                _ => one.text.clone(),
            },
            denied: one.r#do == Do::Deny,
            rules: (one.rules.iter().map(|rule| rule.line()))
                .collect::<Vec<_>>()
                .join("\n"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use fr_core::rules::{On, Retry, Rule, Rules};
    use fr_core::steps::{Job, Kinds};
    use fr_core::tasks::Limited;

    use super::*;

    fn kit() -> Kit {
        Kit::with(Vec::new())
    }

    /// 运行 Claude Code 的任务。
    fn task() -> Task {
        serde_json::from_value(serde_json::json!({
            "id": "t1",
            "name": "更新依赖",
            "prompt": "更新依赖",
            "repo": "/srv/webapp",
            "preset": { "id": "claude", "name": "Claude Code", "icon": "claude-code", "command": "claude" },
            "launch": { "command": "claude", "prompt": "arg" },
            "schedule": { "kind": "manual" },
        }))
        .unwrap()
    }

    fn step(when: When, name: &str, state: StepState) -> StepRun {
        StepRun {
            step: steps::COMMAND.into(),
            name: name.into(),
            when,
            state,
            started: (state != StepState::Waiting).then_some(100),
            ..StepRun::default()
        }
    }

    fn started(steps: Vec<StepRun>) -> Run {
        Run {
            outcome: Outcome::Started,
            term: Some("t1".into()),
            steps,
            ..Run::default()
        }
    }

    fn states(run: &Run, now: RunState) -> Vec<String> {
        let all = run_steps(&kit(), &task(), run, now, None, "Claude Code");
        (all.iter())
            .map(|one| format!("{} {} {}", one.part, one.name, one.state))
            .collect()
    }

    fn look(run: &Run, now: RunState) -> u32 {
        let all = run_steps(&kit(), &task(), run, now, None, "Claude Code");
        first_look(run, &all)
    }

    #[test]
    fn 步骤一行_依次是运行前的_运行内容_运行后的() {
        let mut task = Task {
            before: vec![
                Step::worktree(Default::default()),
                Step::command("npm ci\nnpm run build"),
            ],
            after: vec![Step::command("npm test")],
            ..task()
        };
        let names = |task: &Task| -> Vec<(String, bool)> {
            (chain(&kit(), task, "Claude Code").into_iter())
                .map(|one| (one.name, one.core))
                .collect()
        };
        let own = Kinds::own();
        assert_eq!(
            names(&task),
            [
                (own.step(steps::WORKTREE).unwrap().name.clone(), false),
                ("npm ci …".into(), false),
                ("Claude Code".into(), true),
                ("npm test".into(), false),
            ]
        );
        task.job = Some(Job::command("./backup.sh"));
        assert_eq!(names(&task)[2], (tr("命令").into(), true));
        // 插件不在的标出来
        task.after = vec![Step {
            step: "git-publish/publish".into(),
            ..Step::default()
        }];
        assert!(chain(&kit(), &task, "")[3].gone);
        task.before.clear();
        task.after.clear();
        assert!(chain(&kit(), &task, "").is_empty(), "没设步骤的不画");
    }

    #[test]
    fn 插件不在了的_任务种类_运行环境_步骤各写一条_同一个插件只一条() {
        let runners = Runners::with(Vec::new());
        let step = |key: &str| Step {
            step: key.into(),
            ..Step::default()
        };
        let mut task = Task {
            before: vec![step("box/pull"), Step::command("npm ci")],
            after: vec![step("git-publish/publish")],
            ..task()
        };
        let own = Picked {
            runner: "box/docker".into(),
            ..Picked::default()
        };
        let keys = |task: &Task, runner: Option<&Picked>| -> Vec<(String, String)> {
            (lost(&kit(), &runners, task, runner).into_iter())
                .map(|one| (one.kind, one.key))
                .collect()
        };
        let said = |all: &[(&str, &str)]| -> Vec<(String, String)> {
            (all.iter())
                .map(|(kind, key)| (kind.to_string(), key.to_string()))
                .collect()
        };
        let publish = ("step", "git-publish/publish");
        let wanted = said(&[("runner", "box/docker"), publish]);
        assert_eq!(keys(&task, Some(&own)), wanted);
        assert_eq!(keys(&task, None), said(&[("step", "box/pull"), publish]));
        // 选的是主机
        assert_eq!(keys(&task, Some(&Picked::default())).len(), 2);
        task.job = Some(Job {
            job: "http-check/get".into(),
            ..Job::default()
        });
        assert_eq!(keys(&task, None)[0], said(&[("job", "http-check/get")])[0]);
        let docker: fr_core::offers::Offer = serde_json::from_value(serde_json::json!({
            "plugin": "box", "id": "docker", "kind": "runner",
        }))
        .unwrap();
        let here = Runners::with(vec![docker]);
        assert!(
            lost(&kit(), &here, &task, Some(&own))
                .iter()
                .all(|one| one.kind != "runner")
        );
    }

    #[test]
    fn 规则_只写设了的_命令类的只有重试() {
        let mut task = task();
        assert!(rules(&task).is_empty());
        task.rules = Rules {
            wait: 7200,
            quota: Quota::Stop,
            retry: Some(Retry {
                times: 2,
                every: 600,
            }),
            answers: vec![Rule {
                on: On::Command,
                r#match: "npm install*".into(),
                r#do: Do::Allow,
                text: String::new(),
            }],
        };
        assert_eq!(rules(&task).len(), 4);
        task.job = Some(Job::command("./backup.sh"));
        let left = rules(&task);
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].label, tr("运行失败"));
    }

    #[test]
    fn 运行内容插在中间_先看失败的那步() {
        use StepState::{Failed, Ok, Running, Skipped, Waiting};
        use When::{After, Before};
        // 正在运行：看运行内容
        let mut run = started(vec![
            step(Before, "npm ci", Ok),
            step(After, "npm test", Waiting),
        ]);
        assert_eq!(
            states(&run, RunState::Running),
            [
                "before npm ci ok",
                "run Claude Code busy",
                "after npm test wait"
            ]
        );
        assert_eq!(look(&run, RunState::Running), 1);
        assert_eq!(states(&run, RunState::Asking)[1], "run Claude Code ask");
        assert_eq!(states(&run, RunState::Quota)[1], "run Claude Code ask");
        // 运行后的失败了：运行内容是成的
        run.end = Some(End::Step);
        run.steps[1].state = Failed;
        assert_eq!(states(&run, RunState::StepFailed)[1], "run Claude Code ok");
        assert_eq!(look(&run, RunState::StepFailed), 2);
        // 运行后的在做：运行内容做完了
        run.end = Some(End::Ok);
        run.steps[1].state = Running;
        assert_eq!(states(&run, RunState::Running)[1], "run Claude Code ok");
        assert_eq!(look(&run, RunState::Running), 1);
        assert_eq!(cancel(&run), "after");
        // 运行内容自己失败、超时
        run.steps[1].state = Skipped;
        run.steps[1].started = None;
        run.end = Some(End::Timeout);
        assert_eq!(states(&run, RunState::Timeout)[1], "run Claude Code fail");
        assert_eq!(look(&run, RunState::Timeout), 1);
        assert_eq!(cancel(&run), "");
        // 还在做运行前的
        let mut run = Run {
            outcome: Outcome::Waiting,
            steps: vec![
                step(Before, "npm ci", Ok),
                step(Before, "npm run build", Running),
                step(After, "npm test", Waiting),
            ],
            ..Run::default()
        };
        assert_eq!(states(&run, RunState::Running)[2], "run Claude Code wait");
        assert_eq!(look(&run, RunState::Running), 1);
        assert_eq!(cancel(&run), "run");
        // 运行前的没过：后面的都没做，看它
        run.outcome = Outcome::Skipped;
        run.steps[1].state = Skipped;
        run.steps[2].state = Skipped;
        run.steps[2].started = None;
        assert_eq!(states(&run, RunState::Skipped)[2], "run Claude Code skip");
        assert_eq!(look(&run, RunState::Skipped), 1);
        // 没设步骤的不画
        run.steps.clear();
        assert!(states(&run, RunState::Skipped).is_empty());
    }

    #[test]
    fn 命令类的写命令_步骤都做完的说一句() {
        let run = Run {
            direct: true,
            launch: "./scripts/backup.sh --keep 7".into(),
            end: Some(End::Ok),
            last: "已写入".into(),
            ended: Some(9),
            ..started(vec![step(When::After, "./verify.sh", StepState::Ok)])
        };
        let task = Task {
            job: Some(Job::command("./other.sh")),
            ..task()
        };
        let all = run_steps(&kit(), &task, &run, RunState::Ended, None, "");
        assert_eq!(all[0].name, "./scripts/backup.sh --keep 7", "照这次运行的");
        assert!(all[0].code && all[0].text == "已写入");
        assert!(steps_text(&all).contains('2'));
        assert!(steps_text(&[]).is_empty());
    }

    #[test]
    fn 时限_额度_重试各提醒一句() {
        let mut run = started(Vec::new());
        assert!(notice(&run, RunState::Running, None).is_empty());
        run.limit = Some(Limited::default());
        assert_eq!(
            notice(&run, RunState::Quota, None),
            tr("额度已用完，重置后自动继续。")
        );
        run.deadline = Some(100);
        assert!(
            notice(&run, RunState::Asking, None)
                .contains(&tf!("{time} 前未回答将结束本次运行。", time = ""))
        );
        run.ended = Some(200);
        run.limit = None;
        assert!(
            notice(&run, RunState::Timeout, None).is_empty(),
            "结束了的不提"
        );
        run.retry = Some(800);
        assert_eq!(
            notice(&run, RunState::Timeout, None),
            tf!("将于 {time} 重试。", time = "")
        );
        assert_eq!(cancel(&run), "retry");
    }

    #[test]
    fn 断了等着接着跑的_写明会继续_能取消() {
        let mut run = started(Vec::new());
        assert_eq!(cancel(&run), "now");
        run.sever();
        let now = fr_core::tasks::run_state(&run, None, None, true);
        assert_eq!(now, RunState::Running);
        assert_eq!(
            notice(&run, now, None),
            tr("主机或 Kuai 重新启动，运行已中断，稍后自动继续。")
        );
        assert_eq!(cancel(&run), "run");
        // 停下了的不提
        (run.ended, run.end) = (Some(200), Some(End::Interrupted));
        assert!(notice(&run, RunState::Interrupted, None).is_empty());
        assert_eq!(cancel(&run), "");
    }
}
