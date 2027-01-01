//! 定时任务：`task`。改动经 `task.apply` 交给常驻进程，和桌面端的任务页是同一份。

mod rules;
mod steps;

use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use fr_core::form;
use fr_core::i18n::{tr, trc};
use fr_core::program::Program;
use fr_core::schedule::{Cron, Date, Schedule, Time};
use fr_core::steps::{End, Kinds, When};
use fr_core::task::{self, Confirm};
use fr_core::task_text;
use fr_core::task_time::Times;
use fr_core::tasks::{
    Missed, On, Outcome, Overlap, PresetRef, Run, Task, TaskFile, TaskOp, TriggerKind, WorktreeBase,
};
use fr_core::tf;
use fr_core::zone::Zone;
use serde_json::{Value, json};

use super::args::{ConfirmArg, MissedArg, OverlapArg, TaskCmd, TaskFields, Toggle, WorktreeArg};
use super::client::Client;
use super::data::{is_dir, read_json, repo_path, toggle};
use super::out::{self, Ctx, Table};

/// 等运行结束时多久看一次
const POLL: Duration = Duration::from_secs(2);
/// 连着这么多次看到命令跑完了才算：一次没动静可能是程序还没起来
const CALM: u32 = 2;
/// 命令跑完以后等这么久再读运行记录：最后一行由常驻进程隔几秒记一次（`tasks::TICK`）
const NOTED: Duration = Duration::from_secs(6);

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

/// 运行实际开始的时刻，按主机的时区（和桌面一样；不知道主机时区时按本机的）。
fn started_at(file: &TaskFile, run: &Run) -> String {
    match &file.clock {
        Some(clock) if run.started > 0 => out::wall(clock.wall_at(run.started)),
        _ => out::local(run.started),
    }
}

/// 下次运行（主机的本地时间）。
fn next_run(file: &TaskFile, task: &Task) -> String {
    let Some(clock) = &file.clock else {
        return String::new();
    };
    let times = Times::on_host(clock);
    (times.next(task))
        .map(|secs| out::wall(times.clocks.mine.wall_at(secs)))
        .unwrap_or_default()
}

/// 什么时候运行，照填的写；不按主机的钟的带上时区。
fn runs_at(task: &Task) -> String {
    let text = task_text::runs(&task.schedule, task.on.is_some());
    zoned(text, task)
}

fn zoned(text: String, task: &Task) -> String {
    match task.zone.as_str() {
        "" => text,
        zone => tf!("{text}（{zone}）", text, zone),
    }
}

fn run_json(run: &Run) -> Value {
    let mut value = serde_json::to_value(run).unwrap_or_default();
    let secs = [
        "started",
        "ended",
        "term_at",
        "deadline",
        "retry",
        "limit.resets",
        "steps[].started",
        "answered[].at",
    ];
    out::times(&mut value, &secs, &["wait.since"]);
    value
}

/// `task run --wait` 跟着运行 `id`：等代理、做运行前步骤的等它启动；启动了等这次跑完（命令结束了、AI 程序
/// 答完停在输入上，见 [`look`]）、运行后的步骤做完，或者会话结束。没成的、停在等人确认的报错。返回最后
/// 看到的运行记录和超时没有。
fn follow_run(
    client: &mut Client,
    id: &str,
    stays: bool,
    limit: Option<Duration>,
) -> Result<(Run, bool)> {
    let started = std::time::Instant::now();
    // 连着几次看到停下了、在等人确认
    let (mut calm, mut asked) = (0, 0);
    loop {
        std::thread::sleep(POLL);
        let file = tasks(client)?;
        let Some(run) = file.runs.iter().find(|item| item.id == id).cloned() else {
            bail!("{}", tr("运行记录已删除"));
        };
        let failed = run.end.is_some_and(|end| end != End::Ok);
        match run.outcome {
            Outcome::Skipped | Outcome::Failed => bail!("{}", steps::outcome(&run)),
            // 命令的最后一行多半写着原因
            _ if failed && !run.last.is_empty() => {
                bail!("{}\n{}", steps::outcome(&run), run.last)
            }
            _ if failed => bail!("{}", steps::outcome(&run)),
            Outcome::Started if !run.unfinished() && (run.ended.is_some() || run.end.is_some()) => {
                return Ok((run, false));
            }
            // 命令还没输完的、断了等着接着跑的不看；等额度重置、等人回答（有时限的），都还没完
            Outcome::Started
                if run.end.is_none()
                    && !(run.pending
                        || run.cut
                        || run.limit.is_some()
                        || run.deadline.is_some()) =>
            {
                (calm, asked) = match look(client, &run, stays)? {
                    Look::Asking => (0, asked + 1),
                    // 直接运行命令的、后面还有步骤的，等常驻进程记上
                    Look::Over if !(run.direct || run.unfinished()) => (calm + 1, 0),
                    Look::Over | Look::Busy => (0, 0),
                };
                if asked >= CALM {
                    return Err(out::failed(tr("程序正在等待确认。请在 Kuai 中处理。")));
                }
                // 停稳以后再读一遍：没成的、最后一行，常驻进程隔几秒才记上
                match calm {
                    CALM if !stays => std::thread::sleep(NOTED),
                    calm if calm > CALM => return Ok((run, false)),
                    _ => {}
                }
            }
            _ => (calm, asked) = (0, 0),
        }
        if limit.is_some_and(|limit| started.elapsed() >= limit) {
            return Ok((run, true));
        }
    }
}

/// 一次运行的终端现在怎么样。
enum Look {
    Busy,
    /// AI 程序停在那里等人确认
    Asking,
    Over,
}

/// 这次运行的终端里命令跑完了没有：和常驻进程判断「上一次仍在运行」同一个规矩
/// （[`crate::tasks::running`]）。会话没了、程序退出了算跑完。
fn look(client: &mut Client, run: &Run, stays: bool) -> Result<Look> {
    use fr_core::protocol::{ApiError, ErrorCode, TermInfo};
    let Some(term) = run.term.as_deref() else {
        return Ok(Look::Over);
    };
    let got = client.call_as::<TermInfo>(
        fr_core::protocol::method::SESSION_GET,
        json!({ "id": term }),
    );
    let info = match got {
        Ok(info) => info,
        Err(err) if ApiError::code_of(&err) == Some(ErrorCode::NotFound) => {
            return Ok(Look::Over);
        }
        Err(err) => return Err(err),
    };
    let said = fr_core::session_state::reported(info.talk.as_ref(), info.hook);
    if info.alive && said == Some(fr_core::protocol::HookState::Asking) {
        return Ok(Look::Asking);
    }
    let ms = Duration::from_millis;
    let glance = crate::term::Glance {
        alive: info.alive,
        column: None,
        quiet: info.idle_ms.map(ms),
        work: info.work_ms.map(ms),
        stirred: None,
        entered: None,
        viewed: None,
    };
    // 列不出程序的（旧版本、刚换过程序）当作还在跑
    let busy = || (info.programs.as_ref()).is_none_or(|programs| !programs.is_empty());
    Ok(
        match crate::tasks::running(stays, &glance, info.age, busy) {
            true => Look::Busy,
            false => Look::Over,
        },
    )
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
            let at = |seconds: u64| match &file.clock {
                Some(clock) => out::wall(clock.wall_at(seconds)),
                None => out::local(seconds),
            };
            let asking = rules::asking(&mut client)?;
            for task in &file.tasks {
                let last = (file.runs_of(&task.id).next())
                    .map(|run| {
                        let state =
                            rules::waiting(run, &asking, at).unwrap_or_else(|| steps::outcome(run));
                        format!("{} {state}", started_at(&file, run))
                    })
                    .unwrap_or_default();
                table.row(vec![
                    task.id.clone(),
                    task.name.clone(),
                    state_of(task).into(),
                    runs_at(task),
                    next_run(&file, task),
                    last,
                ]);
            }
            table.print()
        }
        TaskCmd::Triggers => {
            let kinds = trigger_kinds(&mut client)?;
            if ctx.json {
                return out::json(&json!({ "triggers": kinds }));
            }
            if ctx.quiet {
                return out::ids(kinds.iter().map(|kind| kind.id.as_str()));
            }
            let mut table = Table::new(&[tr("触发器"), tr("名称"), tr("插件"), tr("要填的")]);
            for kind in &kinds {
                let fields: Vec<String> = (kind.fields.iter())
                    .map(|field| match field.required {
                        true => field.id.clone(),
                        false => format!("[{}]", field.id),
                    })
                    .collect();
                table.row(vec![
                    kind.id.clone(),
                    kind.name.clone(),
                    kind.plugin.clone(),
                    fields.join(" "),
                ]);
            }
            table.print()
        }
        TaskCmd::Kinds => steps::print_kinds(ctx, &mut client),
        TaskCmd::Step { run, step } => steps::print_step(ctx, &mut client, &file, &run, step),
        TaskCmd::Answers { run } => rules::print_answers(ctx, &file, &run),
        TaskCmd::Stop { run } => {
            use fr_core::protocol::method::TASK_CANCEL;
            client.call(TASK_CANCEL, json!({ "run": run })).map(drop)
        }
        TaskCmd::Redo { run } => {
            use fr_core::protocol::method::TASK_REDO;
            client.call(TASK_REDO, json!({ "run": run })).map(drop)
        }
        TaskCmd::Show { task } => {
            let task = find(&file, &task)?;
            if ctx.json {
                return out::json(task);
            }
            let stepped = !task.before.is_empty() || !task.after.is_empty();
            let kinds = match stepped || task.job.is_some() {
                true => steps::kinds(&mut client)?,
                false => Kinds::own(),
            };
            let place = match task.repo.is_empty() {
                true => task_text::task_dir(&task.dir),
                false => task.repo.clone(),
            };
            let worktree = match task.worktree {
                None => tr("否"),
                Some(WorktreeBase::Head) => tr("从当前检出的提交新建工作树"),
                Some(WorktreeBase::Remote) => tr("获取后从远程默认分支新建工作树"),
            };
            let [wait, quota, retry, answers] = rules::rows(&task.rules);
            let runner = {
                let store = client.store()?;
                task.runner_in(&fr_core::preset::resolved(&client.hello.machine, &store))
            };
            let runner = super::pick::runner_text(&mut client, runner.as_ref());
            out::fields(&[
                (tr("编号"), task.id.clone()),
                (tr("名称"), task.name.clone()),
                (tr("状态"), state_of(task).into()),
                (tr("时间"), zoned(task_text::schedule(&task.schedule), task)),
                (tr("下次运行"), next_run(&file, task)),
                (tr("运行目录"), place),
                (tr("预设"), task.preset.name.clone()),
                (tr("模型"), task.model.clone()),
                (tr("思考深度"), task_text::effort(&task.effort)),
                (tr("需要确认时"), task_text::confirm(task.confirm).into()),
                (
                    tr("将运行"),
                    match &task.job {
                        Some(job) => kinds.job_text(job),
                        None => fr_core::task::shown_command(&task.launch.command),
                    },
                ),
                (trc("字段", "运行环境"), runner),
                (tr("运行前检查"), task.check.clone()),
                (tr("运行前的步骤"), steps::lines(&kinds, &task.before)),
                (tr("运行后的步骤"), steps::lines(&kinds, &task.after)),
                (
                    tr("触发器"),
                    match &task.on {
                        Some(on) => {
                            let params: Vec<String> = (on.params.iter())
                                .map(|(id, value)| match value {
                                    Value::String(text) => format!("{id}={text}"),
                                    other => format!("{id}={other}"),
                                })
                                .collect();
                            let shown = format!("{} {}", on.trigger, params.join(" "));
                            // 插件盯不了的：写原因
                            let listed = client.call(fr_core::tasks::TRIGGERS, json!({}))?;
                            match listed["errors"][task.id.as_str()].as_str() {
                                Some(error) => {
                                    format!(
                                        "{}（{}{}{error}）",
                                        shown.trim(),
                                        tr("未生效"),
                                        tr("：")
                                    )
                                }
                                None => shown.trim().to_string(),
                            }
                        }
                        None => String::new(),
                    },
                ),
                (tr("新建工作树"), worktree.into()),
                (tr("替程序信任目录"), out::yes_no(task.trust)),
                // 交互的 AI 程序闲置久了自己结束，不按保留会话的数目结束
                (
                    tr("保留会话"),
                    match task.stays() {
                        true => String::new(),
                        false => task_text::keep(task.keep),
                    },
                ),
                (tr("错过的运行"), task_text::missed(task.missed).into()),
                (
                    tr("上次运行尚未结束时"),
                    task_text::overlap(task.overlap).into(),
                ),
                wait,
                quota,
                retry,
                answers,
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
            // 都没有步骤的不占一列
            let stepped = runs.iter().any(|run| !run.steps.is_empty());
            let mut heads = vec![
                tr("编号"),
                tr("任务"),
                tr("开始时间"),
                tr("触发原因"),
                tr("结果"),
                tr("会话"),
                tr("用时"),
                tr("最后一行"),
            ];
            if stepped {
                heads.push(tr("步骤"));
            }
            let mut table = Table::new(&heads).cap(1, 24).cap(3, 32).cap(7, 48);
            let at = |seconds: u64| match &file.clock {
                Some(clock) => out::wall(clock.wall_at(seconds)),
                None => out::local(seconds),
            };
            let asking = rules::asking(&mut client)?;
            for run in runs {
                let mut state =
                    rules::waiting(run, &asking, at).unwrap_or_else(|| steps::outcome(run));
                if let Some(due) = run.retry {
                    state += &format!(" · {}", tf!("{time} 重试", time = at(due)));
                }
                let mut row = vec![
                    run.id.clone(),
                    name(&run.task),
                    started_at(&file, run),
                    match run.attempt {
                        0 => run.cause.clone(),
                        n => tf!("第 {n} 次重试", n),
                    },
                    state,
                    run.term.clone().unwrap_or_default(),
                    run.seconds.map(out::span).unwrap_or_default(),
                    run.last.clone(),
                ];
                if stepped {
                    row.push(steps::summary(run));
                }
                table.row(row);
            }
            table.print()
        }
        TaskCmd::Run {
            task,
            wait,
            timeout,
        } => {
            let limit = timeout.as_deref().map(out::parse_span).transpose()?;
            let task = find(&file, &task)?.clone();
            let run: Run = client.call_as(
                fr_core::protocol::method::TASK_RUN,
                json!({ "id": task.id }),
            )?;
            // 等代理就绪的已经交给常驻进程了（就绪后照常运行），不是失败
            if matches!(run.outcome, Outcome::Skipped | Outcome::Failed) {
                bail!("{}", steps::outcome(&run));
            }
            if !wait {
                return match (ctx.json, ctx.quiet) {
                    (true, _) => out::json(&run_json(&run)),
                    (_, true) => out::ids([run.id.as_str()]),
                    _ if run.outcome == Outcome::Waiting => {
                        outln!("{} {}", run.id, steps::outcome(&run));
                        Ok(())
                    }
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
            // 旧版的常驻进程等代理时不给编号，跟不了
            if run.id.is_empty() {
                bail!("{}", tr("主机的常驻进程版本过旧，无法等待此次运行"));
            }
            let (done, expired) = follow_run(&mut client, &run.id, task.stays(), limit)?;
            match (ctx.json, ctx.quiet) {
                (true, _) => out::json(&run_json(&done))?,
                (_, true) => out::ids([done.id.as_str()])?,
                _ => outln!("{}", done.last),
            }
            match expired {
                true => Err(out::failed(tr("等待超时：程序仍在运行"))),
                false => Ok(()),
            }
        }
        TaskCmd::Enable { tasks: wanted } => enable(&mut client, &file, wanted, true),
        TaskCmd::Disable { tasks: wanted } => enable(&mut client, &file, wanted, false),
        TaskCmd::Add(fields) => {
            let store = client.store()?;
            // 文件里写了 `trust`（明确关掉的也算）照它；没写的才按新建的默认
            let (mut task, has_trust) = match &fields.from {
                Some(path) => {
                    let value: Value = read_json(path)?;
                    let has_trust = mentions_trust(&value);
                    (task_of(path, value, &blank())?, has_trust)
                }
                None => (blank(), false),
            };
            task.id = new_id(&file);
            task.rev = 0;
            edit(&mut task, &fields, &store, &file, &mut client, !has_trust)?;
            // 新建：编号撞上别处同时新建的，主机拒绝（不覆盖），换个编号再试
            let mut tries = 0;
            let id = loop {
                let id = task.id.clone();
                let op = TaskOp::Set {
                    task: Box::new(task.clone()),
                    new: true,
                };
                match apply(&mut client, vec![op]) {
                    Ok(_) => break id,
                    Err(err) => {
                        let now = tasks(&mut client)?;
                        tries += 1;
                        if tries >= 3 || now.task(&id).is_none() {
                            return Err(err);
                        }
                        task.id = new_id(&now);
                    }
                }
            };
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
                let mut read = task_of(path, read_json(path)?, &task)?;
                read.id = task.id.clone();
                read.rev = task.rev;
                task = read;
            }
            edit(&mut task, &fields, &store, &file, &mut client, false)?;
            apply(
                &mut client,
                vec![TaskOp::Set {
                    task: Box::new(task),
                    new: false,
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
                "删除 {n} 个任务和运行记录？已打开的会话将保留。",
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
        TaskCmd::Export {
            run,
            format,
            output,
        } => {
            let term = format!("{}{run}", fr_core::protocol::RUN_TERM);
            super::session::export(ctx, &mut client, &term, format, output)
        }
        TaskCmd::Screen { run } => {
            out::raw_only(ctx)?;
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

/// 主机上有哪些触发器。
fn trigger_kinds(client: &mut Client) -> Result<Vec<TriggerKind>> {
    let listed = client.call(fr_core::tasks::TRIGGERS, json!({}))?;
    serde_json::from_value(listed["triggers"].clone()).context(tr("常驻进程返回的结果格式错误"))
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
        zone: String::new(),
        check: String::new(),
        enabled: true,
        missed: Missed::CatchUp,
        overlap: Overlap::Skip,
        keep: 3,
        notify_done: false,
        rev: 0,
        on: None,
        job: None,
        before: Vec::new(),
        after: Vec::new(),
        rules: Default::default(),
        runner: None,
    }
}

/// `--from` 的文件里写了 `trust` 没有（明确关掉的也算写了）。
fn mentions_trust(value: &Value) -> bool {
    value.get("trust").is_some()
}

/// 存下去的「替程序信任目录」：给了 `--trust` 照它；`default_trust` 时按新建的默认（`asks`：会问
/// 信任的程序替它信任）；不然照原来的 `current`。
fn trust_of(given: Option<Toggle>, default_trust: bool, current: bool, asks: bool) -> bool {
    match (given, default_trust) {
        (Some(_), _) => toggle(given, current),
        (None, true) => asks,
        (None, false) => current,
    }
}

/// `--from` 读出来的 JSON：写了的几样盖在 `old` 上。
fn task_of(path: &std::path::Path, value: Value, old: &Task) -> Result<Task> {
    let read = match value {
        Value::Object(given) => {
            let mut all = serde_json::to_value(old)?;
            for (key, value) in given {
                all[key] = value;
            }
            serde_json::from_value(all).map_err(|err| err.to_string())
        }
        _ => Err("not a JSON object".to_string()),
    };
    read.map_err(|err| {
        out::usage(tf!(
            "{path} 的内容无效：{err}",
            path = path.display(),
            err = err
        ))
    })
}

/// 「需要确认时」各种的参数写法（`--confirm` 的值）。
const CONFIRMS: [(Confirm, &str); 5] = [
    (Confirm::Default, "default"),
    (Confirm::ReadOnly, "read-only"),
    (Confirm::AcceptEdits, "accept-edits"),
    (Confirm::Auto, "auto"),
    (Confirm::SkipAll, "skip-all"),
];

/// 「需要确认时」选的这种在这台主机上用不了的原因：程序没有这种写法（列出能用的），和 root 上不许
/// 全部跳过的，分开说。
fn confirm_problem(program: Program, confirm: Confirm, root: bool) -> Option<String> {
    if program.confirm_usable(confirm, root) {
        return None;
    }
    if program.confirm_args(confirm).is_some() {
        return Some(tf!(
            "以 root 运行时 {program} 不能跳过全部确认",
            program = program.name
        ));
    }
    let id = |wanted: Confirm| (CONFIRMS.iter()).find(|(confirm, _)| *confirm == wanted);
    let usable: Vec<&str> = (CONFIRMS.iter())
        .filter(|(confirm, _)| program.confirm_usable(*confirm, root))
        .map(|(_, id)| *id)
        .collect();
    Some(tf!(
        "{program} 不支持确认方式 {mode}，可用：{modes}",
        program = program.short,
        mode = id(confirm).map_or("", |(_, id)| *id),
        modes = usable.join(", ")
    ))
}

/// `--tz`：`host` 是主机的（存成空的），别的是 IANA 的名字。
fn zone_of(text: &str) -> Result<String> {
    match text.trim() {
        "host" | "-" | "" => Ok(String::new()),
        name => Zone::named(name)
            .map(|zone| zone.name().to_string())
            .ok_or_else(|| out::usage(tf!("未知时区：{zone}", zone = name))),
    }
}

/// 照选项改任务，再按预设、模型、思考深度、需要确认时重新拼命令。`default_trust`：没给 `--trust`
/// 时按新建的默认（会问信任的程序替它信任），不然照任务原来的。
fn edit(
    task: &mut Task,
    fields: &TaskFields,
    store: &fr_core::store::Store,
    file: &TaskFile,
    client: &mut Client,
    default_trust: bool,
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
        let preset = super::session::find_preset(&client.hello.machine, store, query)?;
        task.preset = PresetRef {
            id: preset.id.clone(),
            name: preset.name.clone(),
            icon: preset.icon.clone(),
            hue: preset.hue,
            command: preset.run(),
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
    if fields.schedule.is_some() || fields.tz.is_some() {
        let schedule = match &fields.schedule {
            Some(schedule) => parse_schedule(schedule)?,
            None => task.schedule.clone(),
        };
        let zone = match &fields.tz {
            Some(zone) => {
                // 旧的常驻进程不认得这一项，会照主机的钟运行
                client.require(fr_core::protocol::CAP_TASK_ZONE)?;
                zone_of(zone)?
            }
            None => task.zone.clone(),
        };
        // 和桌面一样：运行过停用了的一次性任务改了时间算重新安排（`--enabled` 另说的照它）
        task.enabled = task.enabled_after(&schedule, &zone);
        task.schedule = schedule;
        task.zone = zone;
    }
    if let Some(runner) = &fields.runner {
        task.runner = match runner.trim() {
            "preset" => None,
            text => Some(super::pick::runner(client, text, &[])?),
        };
    }
    if fields.job.is_some() || !fields.before.is_empty() || !fields.after.is_empty() {
        let kinds = steps::kinds(client)?;
        if let Some(job) = &fields.job {
            task.job = steps::job(&kinds, job)?;
        }
        if !fields.before.is_empty() {
            task.before = steps::list(&kinds, &task.before, &fields.before, When::Before)?;
            // 那两格跟着写的步骤（下面的 `--worktree`、`--check` 再改）
            let line = (task.before.iter()).find(|one| one.step == fr_core::steps::CHECK);
            task.check = line.map(|one| one.line().to_string()).unwrap_or_default();
            let tree = (task.before.iter()).find(|one| one.step == fr_core::steps::WORKTREE);
            task.worktree = tree.map(|one| one.base());
        }
        if !fields.after.is_empty() {
            task.after = steps::list(&kinds, &task.after, &fields.after, When::After)?;
        }
    }
    if let Some(worktree) = fields.worktree {
        task.set_worktree(match worktree {
            WorktreeArg::No => None,
            WorktreeArg::Head => Some(WorktreeBase::Head),
            WorktreeArg::Remote => Some(WorktreeBase::Remote),
        });
    }
    if let Some(check) = &fields.check {
        // 旧的常驻进程不认得这一项，存下去会丢掉
        client.require(fr_core::protocol::CAP_TASK_CHECK)?;
        task.set_check(match check.trim() {
            "-" => "",
            text => text,
        });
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
    if rules::edit(&mut task.rules, fields)? {
        client.require(fr_core::protocol::CAP_STEPS)?;
    }
    task.notify_done = toggle(fields.notify_done, task.notify_done);
    // 触发器：`-` 是不用；只写 `--with` 是改现在这个的参数
    match fields.on.as_deref() {
        Some("-") => task.on = None,
        Some(wanted) => {
            let kinds = trigger_kinds(client)?;
            let found: Vec<&TriggerKind> = match wanted.split_once('/') {
                Some((plugin, id)) => (kinds.iter())
                    .filter(|kind| kind.plugin == plugin && kind.id == id)
                    .collect(),
                None => kinds.iter().filter(|kind| kind.id == wanted).collect(),
            };
            let kind = match found.as_slice() {
                [kind] => *kind,
                [] => return Err(out::not_found(tr("触发器"), wanted)),
                _ => {
                    return Err(out::usage(tf!(
                        "多个插件提供 {id}，请写成「插件名/{id}」",
                        id = wanted
                    )));
                }
            };
            task.on = Some(On {
                plugin: kind.plugin.clone(),
                trigger: kind.id.clone(),
                params: form::given(
                    &kind.fields,
                    &super::notify::parse(&kind.fields, &fields.with)?,
                ),
            });
        }
        None if !fields.with.is_empty() => {
            let Some(on) = task.on.as_mut() else {
                return Err(out::usage(tr("--with 要和 --on 一起用")));
            };
            let kinds = trigger_kinds(client)?;
            let fields_of = (kinds.iter())
                .find(|kind| kind.plugin == on.plugin && kind.id == on.trigger)
                .map(|kind| kind.fields.clone())
                .unwrap_or_default();
            // 写成空的（`path=`）是清掉
            let mut params = on.params.clone();
            params.extend(super::notify::parse(&fields_of, &fields.with)?);
            on.params = form::given(&fields_of, &params);
        }
        None => {}
    }
    task.enabled = toggle(fields.enabled, task.enabled);
    if task.repo.is_empty() {
        task.set_worktree(None);
    }
    // 没选仓库的在自己的目录里运行：新建时起名
    if task.repo.is_empty() && task.dir.is_empty() {
        let taken: Vec<&str> = file.tasks.iter().map(|task| task.dir.as_str()).collect();
        task.dir = fr_core::tasks::task_dir_name(&task.name, &taken);
    }
    if !task.repo.is_empty() {
        task.dir.clear();
    }
    if !task.custom && task.job.is_none() {
        if task.preset.command.is_empty() {
            return Err(out::usage(tr(
                "请使用 --preset 选择预设，或使用 --command 指定命令",
            )));
        }
        let program = Program::with_args(&task.preset.command);
        // 程序没有思考深度的参数：不存（界面上也不让选）
        if let Some(program) = program.filter(|program| !program.term_effort())
            && !task.effort.is_empty()
        {
            return Err(out::usage(tf!(
                "{program} 不支持指定思考深度。",
                program = program.name
            )));
        }
        task.launch = task::compose(
            &task.preset.command,
            program,
            &task.model,
            &task.effort,
            task.confirm,
        );
    }
    // 新建时：替会问信任的程序信任运行的目录，没人在场时才不会停在确认上
    let asks = task.program().is_some_and(Program::asks_trust);
    task.trust = trust_of(fields.trust, default_trust, task.trust, asks);
    if let Some(program) = task.program()
        && let Some(problem) = confirm_problem(program, task.confirm, client.hello.root)
    {
        return Err(out::usage(problem));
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
    fn 导入任务_文件里明确关掉的信任照留_没写的按新建默认() {
        let file = json!({ "name": "x", "trust": false });
        assert!(!trust_of(None, !mentions_trust(&file), false, true));
        let file = json!({ "name": "x" });
        assert!(trust_of(None, !mentions_trust(&file), false, true));
        // 命令行给了的照命令行
        assert!(trust_of(Some(Toggle::Yes), false, false, true));
        assert!(!trust_of(Some(Toggle::No), true, true, true));
    }

    #[test]
    fn 确认方式用不了_程序不支持和_root_限制分开说() {
        let problem = confirm_problem(Program::OPENCODE, Confirm::ReadOnly, false).unwrap();
        assert!(
            problem.contains("read-only") && problem.contains("auto"),
            "{problem}"
        );
        assert!(!problem.contains("root"), "{problem}");
        let problem = confirm_problem(Program::CLAUDE, Confirm::SkipAll, true).unwrap();
        assert!(problem.contains("root"), "{problem}");
        assert_eq!(
            confirm_problem(Program::CLAUDE, Confirm::SkipAll, false),
            None
        );
        assert_eq!(
            confirm_problem(Program::OPENCODE, Confirm::Auto, true),
            None
        );
    }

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
