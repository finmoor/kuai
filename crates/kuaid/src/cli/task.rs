//! 定时任务：`task`。改动经 `task.apply` 交给常驻进程，和桌面端的任务页是同一份。

use std::time::Duration;

use anyhow::{Result, bail};
use fr_core::i18n::{tr, trc};
use fr_core::schedule::{Cron, Date, Schedule, Time};
use fr_core::task::{self, ArgStyle, Confirm};
use fr_core::task_text;
use fr_core::tasks::{
    Missed, Outcome, Overlap, PresetRef, Run, Task, TaskFile, TaskOp, WorktreeBase,
};
use fr_core::tf;
use serde_json::{Value, json};

use super::args::{ConfirmArg, MissedArg, OverlapArg, TaskCmd, TaskFields, WorktreeArg};
use super::client::Client;
use super::data::{is_dir, read_json, repo_path, toggle};
use super::out::{self, Ctx, Table};

/// 等运行结束时多久看一次
const POLL: Duration = Duration::from_secs(2);

fn tasks(client: &mut Client) -> Result<TaskFile> {
    let mut file: TaskFile = client.call_as(fr_core::protocol::method::TASK_GET, json!({}))?;
    file.root = client.hello.root;
    Ok(file)
}

fn apply(client: &mut Client, ops: Vec<TaskOp>) -> Result<TaskFile> {
    client.call_as(fr_core::protocol::method::TASK_APPLY, json!({ "ops": ops }))
}

fn find<'a>(file: &'a TaskFile, query: &str) -> Result<&'a Task> {
    out::resolve(&file.tasks, query, trc("对象", "任务"), |task| {
        (&task.id, &task.name)
    })
}

/// `--schedule` 的写法 → 时间。
pub fn parse_schedule(text: &str) -> Result<Schedule> {
    let text = text.trim();
    let bad = || out::usage(tf!("时间格式无效：{text}", text = text));
    let time = |part: &str| Time::parse(part).ok_or_else(bad);
    let words: Vec<&str> = text.split_whitespace().collect();
    let schedule = match words.as_slice() {
        ["manual"] => Schedule::Manual,
        ["hourly"] => Schedule::Hourly,
        ["daily", at] => Schedule::Daily { time: time(at)? },
        ["weekdays", at] => Schedule::Weekdays { time: time(at)? },
        ["weekly", days, at] => {
            let days = (days.split(','))
                .map(|day| {
                    day.trim()
                        .parse::<u32>()
                        .ok()
                        .filter(|d| *d <= 7)
                        .map(|d| d % 7)
                })
                .collect::<Option<Vec<u32>>>()
                .filter(|days| !days.is_empty())
                .ok_or_else(bad)?;
            Schedule::Weekly {
                days,
                time: time(at)?,
            }
        }
        ["once", date, at] => Schedule::Once {
            date: Date::parse(date).ok_or_else(bad)?,
            time: time(at)?,
        },
        ["cron", rest @ ..] => cron(&rest.join(" "))?,
        // 直接写的 cron 表达式
        parts if parts.len() == 5 => cron(text)?,
        _ => return Err(bad()),
    };
    Ok(schedule)
}

fn cron(expr: &str) -> Result<Schedule> {
    Cron::parse(expr).map_err(|err| out::usage(fr_core::tasks::cron_error_text(&err)))?;
    Ok(Schedule::Cron {
        expr: expr.to_string(),
    })
}

/// 启用着还是暂停了（列表、详情同一种写法）。
fn state_of(task: &Task) -> &'static str {
    match task.enabled {
        true => tr("已启用"),
        false => tr("已暂停"),
    }
}

/// 下次运行（主机的本地时间）。
fn next_run(file: &TaskFile, task: &Task) -> String {
    let Some(clock) = &file.clock else {
        return String::new();
    };
    if !task.enabled {
        return String::new();
    }
    (task.schedule.next_after(&clock.host_now()))
        .map(out::wall)
        .unwrap_or_default()
}

fn outcome_text(run: &Run) -> String {
    match run.outcome {
        Outcome::Started if run.ended.is_some() => tr("已结束").into(),
        Outcome::Started => tr("运行中").into(),
        Outcome::Skipped => tf!("已跳过：{reason}", reason = task_text::reason(&run.reason)),
        Outcome::Failed => tf!("失败：{reason}", reason = task_text::reason(&run.reason)),
        Outcome::Waiting => match &run.wait {
            Some(wait) => tf!("等待代理就绪 · {proxy}", proxy = wait.proxy.as_str()),
            None => tr("等待代理就绪").into(),
        },
    }
}

fn run_json(run: &Run) -> Value {
    let mut value = serde_json::to_value(run).unwrap_or_default();
    out::times(&mut value, &["started", "ended", "term_at"], &[]);
    value
}

pub fn task(ctx: &Ctx, cmd: TaskCmd) -> Result<()> {
    let mut client = Client::connect(true)?;
    let file = tasks(&mut client)?;
    match cmd {
        TaskCmd::List => {
            if ctx.json {
                return out::json(&json!({ "items": file.tasks }));
            }
            if ctx.quiet {
                return out::ids(file.tasks.iter().map(|task| task.id.as_str()));
            }
            if file.tasks.is_empty() {
                errln!("{}", tr("暂无定时任务"));
                return Ok(());
            }
            let mut table = Table::new(&[
                tr("编号"),
                tr("名称"),
                tr("状态"),
                tr("时间"),
                tr("下次运行"),
                tr("上次运行"),
            ])
            .cap(1, 32);
            for task in &file.tasks {
                let last = (file.runs_of(&task.id).next())
                    .map(|run| format!("{} {}", out::local(run.started), outcome_text(run)))
                    .unwrap_or_default();
                table.row(vec![
                    task.id.clone(),
                    task.name.clone(),
                    state_of(task).into(),
                    task_text::schedule(&task.schedule),
                    next_run(&file, task),
                    last,
                ]);
            }
            table.print()
        }
        TaskCmd::Show { task } => {
            let task = find(&file, &task)?;
            if ctx.json {
                return out::json(task);
            }
            let place = match task.repo.is_empty() {
                true => task_text::task_dir(&task.dir),
                false => task.repo.clone(),
            };
            let worktree = match task.worktree {
                None => tr("否"),
                Some(WorktreeBase::Head) => tr("从当前检出的提交新建工作树"),
                Some(WorktreeBase::Remote) => tr("获取后从远程默认分支新建工作树"),
            };
            out::fields(&[
                (tr("编号"), task.id.clone()),
                (tr("名称"), task.name.clone()),
                (tr("状态"), state_of(task).into()),
                (tr("时间"), task_text::schedule(&task.schedule)),
                (tr("下次运行"), next_run(&file, task)),
                (tr("运行目录"), place),
                (tr("预设"), task.preset.name.clone()),
                (tr("模型"), task.model.clone()),
                (tr("思考深度"), task_text::effort(&task.effort)),
                (tr("需要确认时"), task_text::confirm(task.confirm).into()),
                (tr("将运行"), task.launch.command.clone()),
                (tr("运行前检查"), task.check.clone()),
                (tr("新建工作树"), worktree.into()),
                (tr("替程序信任目录"), out::yes_no(task.trust)),
                (tr("保留会话"), task_text::keep(task.keep)),
                (tr("错过的运行"), task_text::missed(task.missed).into()),
                (
                    tr("上次运行尚未结束时"),
                    task_text::overlap(task.overlap).into(),
                ),
                (tr("提示词"), task.prompt.clone()),
            ])
        }
        TaskCmd::Runs { task, tail } => {
            let only = match &task {
                Some(query) => Some(find(&file, query)?.id.clone()),
                None => None,
            };
            let mut runs: Vec<&Run> = (file.runs.iter())
                .filter(|run| only.as_deref().is_none_or(|id| run.task == id))
                .collect();
            if let Some(tail) = tail {
                runs.truncate(tail);
            }
            if ctx.json {
                let items: Vec<Value> = runs.iter().map(|run| run_json(run)).collect();
                return out::json(&json!({ "items": items }));
            }
            if ctx.quiet {
                return out::ids(runs.iter().map(|run| run.id.as_str()));
            }
            if runs.is_empty() {
                errln!("{}", tr("暂无运行记录"));
                return Ok(());
            }
            let name = |id: &str| {
                file.task(id)
                    .map(|task| task.name.clone())
                    .unwrap_or_default()
            };
            let mut table = Table::new(&[
                tr("编号"),
                tr("任务"),
                tr("开始时间"),
                tr("结果"),
                tr("会话"),
                tr("用时"),
                tr("最后一行"),
            ])
            .cap(1, 24)
            .cap(6, 48);
            for run in runs {
                table.row(vec![
                    run.id.clone(),
                    name(&run.task),
                    out::local(run.started),
                    outcome_text(run),
                    run.term.clone().unwrap_or_default(),
                    run.seconds.map(out::span).unwrap_or_default(),
                    run.last.clone(),
                ]);
            }
            table.print()
        }
        TaskCmd::Run { task, wait } => {
            let id = find(&file, &task)?.id.clone();
            let run: Run =
                client.call_as(fr_core::protocol::method::TASK_RUN, json!({ "id": id }))?;
            if run.outcome != Outcome::Started {
                bail!("{}", outcome_text(&run));
            }
            if !wait {
                return match (ctx.json, ctx.quiet) {
                    (true, _) => out::json(&run_json(&run)),
                    (_, true) => out::ids([run.id.as_str()]),
                    _ => {
                        let term = run.term.clone().unwrap_or_default();
                        outln!(
                            "{}",
                            tf!("已开始运行 {run}，会话 {term}", run = run.id, term = term)
                        );
                        Ok(())
                    }
                };
            }
            let ended = loop {
                std::thread::sleep(POLL);
                let file = tasks(&mut client)?;
                let Some(now) = file.runs.iter().find(|item| item.id == run.id) else {
                    bail!("{}", tr("运行记录已删除"));
                };
                if now.ended.is_some() {
                    break now.clone();
                }
            };
            match ctx.json {
                true => out::json(&run_json(&ended)),
                false => {
                    outln!("{}", ended.last);
                    Ok(())
                }
            }
        }
        TaskCmd::Enable { tasks: wanted } => enable(&mut client, &file, wanted, true),
        TaskCmd::Disable { tasks: wanted } => enable(&mut client, &file, wanted, false),
        TaskCmd::Add(fields) => {
            let store = client.store()?;
            let mut task = match &fields.from {
                Some(path) => read_json(path)?,
                None => blank(),
            };
            task.id = new_id(&file);
            task.rev = 0;
            edit(&mut task, &fields, &store, &file, &mut client, true)?;
            let id = task.id.clone();
            apply(
                &mut client,
                vec![TaskOp::Set {
                    task: Box::new(task),
                }],
            )?;
            match (ctx.json, ctx.quiet) {
                (true, _) => out::json(&json!({ "id": id })),
                (_, true) => out::ids([id.as_str()]),
                _ => {
                    outln!("{}", tf!("已新建 {id}", id = id));
                    Ok(())
                }
            }
        }
        TaskCmd::Set { task, fields } => {
            let store = client.store()?;
            let mut task = find(&file, &task)?.clone();
            if let Some(path) = &fields.from {
                let mut read: Task = read_json(path)?;
                read.id = task.id.clone();
                read.rev = task.rev;
                task = read;
            }
            edit(&mut task, &fields, &store, &file, &mut client, false)?;
            apply(
                &mut client,
                vec![TaskOp::Set {
                    task: Box::new(task),
                }],
            )?;
            Ok(())
        }
        TaskCmd::Delete { tasks: wanted } => {
            let picked = (out::targets(wanted)?.iter())
                .map(|query| find(&file, query))
                .collect::<Result<Vec<_>>>()?;
            let impact: Vec<String> = (picked.iter())
                .map(|task| format!("  {}  {}", task.id, task.name))
                .collect();
            let question = tf!(
                "删除这 {n} 个任务和运行记录吗？已打开的会话将保留。",
                n = picked.len()
            );
            out::confirm(ctx, &impact, &question)?;
            let ops = (picked.iter())
                .map(|task| TaskOp::Remove {
                    id: task.id.clone(),
                })
                .collect();
            apply(&mut client, ops)?;
            Ok(())
        }
        TaskCmd::Screen { run } => {
            let found = (file.runs.iter())
                .find(|item| item.id == run)
                .ok_or_else(|| out::not_found(trc("对象", "运行记录"), &run))?;
            let (_, bytes) = client.call_with(
                fr_core::protocol::method::TASK_SCREEN,
                json!({ "run": found.id }),
                &[],
            )?;
            use std::io::Write as _;
            let mut stdout = out::stdout();
            stdout.write_all(&bytes)?;
            stdout.write_all(b"\x1b[0m\r\n")?;
            Ok(())
        }
    }
}

fn enable(client: &mut Client, file: &TaskFile, wanted: Vec<String>, on: bool) -> Result<()> {
    let ops = (out::targets(wanted)?.iter())
        .map(|query| {
            let id = find(file, query)?.id.clone();
            Ok(TaskOp::Enable { id, enabled: on })
        })
        .collect::<Result<Vec<_>>>()?;
    apply(client, ops)?;
    Ok(())
}

/// 新任务的 id：`t` 加毫秒数，重了往后加。
fn new_id(file: &TaskFile) -> String {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis());
    (millis..)
        .map(|n| format!("task{n}"))
        .find(|id| file.task(id).is_none())
        .unwrap_or_default()
}

fn blank() -> Task {
    Task {
        id: String::new(),
        name: String::new(),
        prompt: String::new(),
        repo: String::new(),
        dir: String::new(),
        worktree: None,
        trust: false,
        preset: PresetRef::default(),
        model: String::new(),
        effort: String::new(),
        confirm: Confirm::Default,
        launch: task::custom_launch(""),
        custom: false,
        shell: Vec::new(),
        schedule: Schedule::Manual,
        check: String::new(),
        enabled: true,
        missed: Missed::CatchUp,
        overlap: Overlap::Skip,
        keep: 3,
        notify: true,
        rev: 0,
    }
}

/// 照选项改任务，再按预设、模型、思考深度、需要确认时重新拼命令。`new`：新建的。
fn edit(
    task: &mut Task,
    fields: &TaskFields,
    store: &fr_core::store::Store,
    file: &TaskFile,
    client: &mut Client,
    new: bool,
) -> Result<()> {
    if let Some(name) = &fields.name {
        task.name = name.clone();
    }
    if let Some(prompt) = &fields.prompt {
        task.prompt = match prompt.as_str() {
            "-" => out::stdin_text()?,
            text => text.to_string(),
        };
    }
    if let Some(repo) = &fields.repo {
        task.repo = match repo.trim() {
            "-" | "" => String::new(),
            query => {
                let windows = client.windows();
                repo_path(store, query, windows, |full| is_dir(client, full))?
            }
        };
    }
    if let Some(query) = &fields.preset {
        let preset = super::session::find_preset(store, query)?;
        task.preset = PresetRef {
            id: preset.id.clone(),
            name: preset.name.clone(),
            icon: preset.icon.clone(),
            hue: preset.hue,
            style: ArgStyle::detect(&preset.command),
            command: preset.command.clone(),
        };
    }
    if let Some(model) = &fields.model {
        task.model = optional(model);
    }
    if let Some(effort) = &fields.effort {
        task.effort = optional(effort);
    }
    if let Some(confirm) = fields.confirm {
        task.confirm = match confirm {
            ConfirmArg::Default => Confirm::Default,
            ConfirmArg::ReadOnly => Confirm::ReadOnly,
            ConfirmArg::AcceptEdits => Confirm::AcceptEdits,
            ConfirmArg::Auto => Confirm::Auto,
            ConfirmArg::SkipAll => Confirm::SkipAll,
        };
    }
    if let Some(command) = &fields.command {
        task.custom = !matches!(command.trim(), "" | "-");
        if task.custom {
            task.launch = task::custom_launch(command);
        }
    }
    if let Some(schedule) = &fields.schedule {
        task.schedule = parse_schedule(schedule)?;
    }
    if let Some(worktree) = fields.worktree {
        task.worktree = match worktree {
            WorktreeArg::No => None,
            WorktreeArg::Head => Some(WorktreeBase::Head),
            WorktreeArg::Remote => Some(WorktreeBase::Remote),
        };
    }
    if let Some(check) = &fields.check {
        // 旧的常驻进程不认得这一项，存下去会丢掉
        client.require(fr_core::protocol::CAP_TASK_CHECK)?;
        task.check = match check.trim() {
            "-" => String::new(),
            text => text.to_string(),
        };
    }
    if let Some(keep) = fields.keep {
        task.keep = keep;
    }
    if let Some(missed) = fields.missed {
        task.missed = match missed {
            MissedArg::CatchUp => Missed::CatchUp,
            MissedArg::Skip => Missed::Skip,
        };
    }
    if let Some(overlap) = fields.overlap {
        task.overlap = match overlap {
            OverlapArg::Skip => Overlap::Skip,
            OverlapArg::Run => Overlap::Run,
        };
    }
    task.notify = toggle(fields.notify, task.notify);
    task.enabled = toggle(fields.enabled, task.enabled);
    if task.repo.is_empty() {
        task.worktree = None;
    }
    // 没选仓库的在自己的目录里运行：新建时起名
    if task.repo.is_empty() && task.dir.is_empty() {
        let taken: Vec<&str> = file.tasks.iter().map(|task| task.dir.as_str()).collect();
        task.dir = fr_core::tasks::task_dir_name(&task.name, &taken);
    }
    if !task.repo.is_empty() {
        task.dir.clear();
    }
    if !task.custom {
        if task.preset.command.is_empty() {
            return Err(out::usage(tr(
                "请使用 --preset 选择预设，或使用 --command 指定命令",
            )));
        }
        task.launch = task::compose(
            &task.preset.command,
            task.preset.style,
            &task.model,
            &task.effort,
            task.confirm,
        );
    }
    // 新建时：替会问信任的程序信任运行的目录，没人在场时才不会停在确认上
    let asks = task.style().is_some_and(ArgStyle::asks_trust);
    task.trust = match (fields.trust, new) {
        (Some(_), _) => toggle(fields.trust, task.trust),
        (None, true) => asks,
        (None, false) => task.trust,
    };
    if let Some(style) = task.style()
        && !style.confirm_usable(task.confirm, client.hello.root)
    {
        return Err(out::usage(tr(
            "以 root 运行时 Claude Code 不能跳过全部确认",
        )));
    }
    fr_core::tasks::check(task).map_err(|err| out::usage(format!("{err:#}")))?;
    Ok(())
}

fn optional(value: &str) -> String {
    match value.trim() {
        "-" => String::new(),
        text => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 时间的写法() {
        assert_eq!(parse_schedule("manual").unwrap(), Schedule::Manual);
        assert_eq!(
            parse_schedule("daily 9:05").unwrap(),
            Schedule::Daily {
                time: Time::new(9, 5)
            }
        );
        assert_eq!(
            parse_schedule("weekly 1,3,7 09:00").unwrap(),
            Schedule::Weekly {
                days: vec![1, 3, 0],
                time: Time::new(9, 0)
            }
        );
        assert!(matches!(
            parse_schedule("0 9 * * 1-5").unwrap(),
            Schedule::Cron { .. }
        ));
        assert!(matches!(
            parse_schedule("cron */5 * * * *").unwrap(),
            Schedule::Cron { .. }
        ));
        assert!(matches!(
            parse_schedule("once 2026-12-24 08:00").unwrap(),
            Schedule::Once { .. }
        ));
        for bad in ["", "daily", "weekly 8 09:00", "0 9 * *", "cron 99 * * * *"] {
            assert!(parse_schedule(bad).is_err(), "{bad}");
        }
    }
}
