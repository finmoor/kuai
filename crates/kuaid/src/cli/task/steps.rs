//! `kuai task` 里步骤和任务种类的写法、看法。
//!
//! 一步写成一条：`command npm ci`、`check git diff --quiet`、`worktree remote`，插件的写
//! `git-publish/publish target=main`（编号不和别的重复时可以只写 `publish`）。

use anyhow::Result;
use fr_core::form::{self, Field, Values};
use fr_core::i18n::tr;
use fr_core::steps::{self, End, Job, Kinds, Step, StepOutput, StepRun, When};
use fr_core::task;
use fr_core::task_text;
use fr_core::tasks::{Outcome, Run, TaskFile, WorktreeBase};
use fr_core::tf;
use serde_json::json;

use super::super::client::Client;
use super::super::out::{self, Ctx, Table};

/// 主机上能用的步骤、任务种类。
pub fn kinds(client: &mut Client) -> Result<Kinds> {
    client.require(fr_core::protocol::CAP_STEPS)?;
    client.call_as(steps::KINDS, json!({}))
}

/// 第一个词，和后面的原文。
fn head(text: &str) -> (&str, &str) {
    let text = text.trim();
    match text.split_once(char::is_whitespace) {
        Some((head, rest)) => (head, rest.trim()),
        None => (text, ""),
    }
}

/// 第一个词说的是 `keys`（「插件/编号」）里的哪一种。
fn pick<'a>(keys: impl Iterator<Item = &'a str>, wanted: &str) -> Result<&'a str> {
    let keys: Vec<&str> = keys.collect();
    let found: Vec<&str> = (keys.iter().copied())
        .filter(|key| *key == wanted || key.split_once('/').is_some_and(|(_, id)| id == wanted))
        .collect();
    let names = |keys: &[&str]| -> String {
        let own = format!("{}/", steps::OWN);
        let shown: Vec<&str> = (keys.iter())
            .map(|key| key.strip_prefix(&own).unwrap_or(key))
            .collect();
        shown.join(", ")
    };
    match found.as_slice() {
        [key] => Ok(key),
        [] => Err(out::usage(tf!(
            "没有 {kind}，可用：{kinds}",
            kind = wanted,
            kinds = names(&keys)
        ))),
        _ => Err(out::usage(tf!(
            "多个插件提供 {id}，请写成「插件名/{id}」",
            id = wanted
        ))),
    }
}

/// `名称=值 …`：值里有空格的加引号。
fn values(fields: &[Field], rest: &str) -> Result<Values> {
    let values = super::super::notify::parse(fields, &task::words(rest))?;
    let values = form::given(fields, &values);
    form::check(fields, &values).map_err(out::usage)?;
    Ok(values)
}

/// 命令写在后面的（`command [limit=30] npm ci`、`check …`）：整条原样。
fn line_values(rest: &str, limited: bool) -> Values {
    let (first, after) = head(rest);
    let limit = (first.strip_prefix("limit="))
        .and_then(|limit| limit.parse::<u64>().ok())
        .filter(|_| limited && !after.is_empty());
    match limit {
        Some(limit) => [
            ("line".to_string(), json!(after)),
            ("limit".to_string(), json!(limit)),
        ]
        .into(),
        None => [("line".to_string(), json!(rest))].into(),
    }
}

/// 一步。
fn step(kinds: &Kinds, text: &str, when: When) -> Result<Step> {
    let (wanted, rest) = head(text);
    let usable = (kinds.steps.iter()).filter(|kind| kind.when.contains(&when));
    let key = pick(usable.map(|kind| kind.key.as_str()), wanted)?;
    let step = Step {
        step: key.to_string(),
        values: match key {
            steps::COMMAND => line_values(rest, true),
            steps::CHECK => line_values(rest, false),
            steps::WORKTREE => match rest.strip_prefix("base=").unwrap_or(rest) {
                "" | "head" => return Ok(Step::worktree(WorktreeBase::Head)),
                "remote" => return Ok(Step::worktree(WorktreeBase::Remote)),
                other => {
                    return Err(out::usage(tf!(
                        "worktree 后应为 head 或 remote：{text}",
                        text = other
                    )));
                }
            },
            _ => values(&kinds.step(key).expect("刚挑出来的").fields, rest)?,
        },
    };
    match step.problem(when) {
        Some(problem) => Err(out::usage(problem)),
        None => Ok(step),
    }
}

/// `--before`、`--after` 写的几步：写了哪几步就是哪几步，照先后。`-` 是不要了；`+` 开头的接在原来的后面。
pub fn list(kinds: &Kinds, old: &[Step], given: &[String], when: When) -> Result<Vec<Step>> {
    let mut steps = match given.first().is_some_and(|text| text.starts_with('+')) {
        true => old.to_vec(),
        false => Vec::new(),
    };
    for text in given {
        match text.trim() {
            "-" => steps.clear(),
            text => steps.push(step(kinds, text.strip_prefix('+').unwrap_or(text), when)?),
        }
    }
    Ok(steps)
}

/// `--job` 写的；`-` 是不要了。
pub fn job(kinds: &Kinds, text: &str) -> Result<Option<Job>> {
    let (wanted, rest) = head(text);
    if wanted == "-" {
        return Ok(None);
    }
    let key = pick(kinds.jobs.iter().map(|kind| kind.key.as_str()), wanted)?;
    let job = Job {
        job: key.to_string(),
        values: match key {
            steps::COMMAND => line_values(rest, false),
            _ => values(&kinds.job(key).expect("刚挑出来的").fields, rest)?,
        },
    };
    match job.problem() {
        Some(problem) => Err(out::usage(problem)),
        None => Ok(Some(job)),
    }
}

/// `kuai task kinds`。
pub fn print_kinds(ctx: &Ctx, client: &mut Client) -> Result<()> {
    let kinds = kinds(client)?;
    if ctx.json {
        return out::json(&json!(kinds));
    }
    let keys = (kinds.steps.iter().map(|kind| &kind.key))
        .chain(kinds.jobs.iter().map(|kind| &kind.key))
        .map(String::as_str);
    if ctx.quiet {
        return out::ids(keys);
    }
    let fields = |fields: &[Field]| -> String {
        let shown = fields.iter().map(|field| match field.required {
            true => field.id.clone(),
            false => format!("[{}]", field.id),
        });
        shown.collect::<Vec<_>>().join(" ")
    };
    let mut table = Table::new(&[tr("步骤"), tr("名称"), tr("时机"), tr("要填的")]);
    for kind in &kinds.steps {
        let when: Vec<&str> = kind.when.iter().map(|when| when.label()).collect();
        table.row(vec![
            kind.key.clone(),
            kind.name.clone(),
            when.join(tr("、")),
            fields(&kind.fields),
        ]);
    }
    table.print()?;
    outln!();
    let mut table = Table::new(&[tr("任务种类"), tr("名称"), tr("要填的")]);
    for kind in &kinds.jobs {
        table.row(vec![
            kind.key.clone(),
            kind.name.clone(),
            fields(&kind.fields),
        ]);
    }
    table.print()
}

/// 任务上的几步，一行一步，带序号。
pub fn lines(kinds: &Kinds, steps: &[Step]) -> String {
    let lines = (steps.iter().enumerate())
        .map(|(ix, step)| format!("{}. {}", ix + 1, kinds.step_text(step)));
    lines.collect::<Vec<_>>().join("\n")
}

/// 一次运行的几步写成一行：「npm ci 成功、npm test 运行中」。
pub fn summary(run: &Run) -> String {
    let steps = (run.steps.iter()).map(|step| format!("{} {}", step.name, step.state.label()));
    steps.collect::<Vec<_>>().join(tr("、"))
}

/// 一次运行怎么样了，能由运行记录定下的。
pub fn outcome(run: &Run) -> String {
    let why = |state: &str| match task_text::reason(&run.reason) {
        why if !why.is_empty() => format!("{state}{}{why}", tr("：")),
        _ => state.to_string(),
    };
    // 启动了、但有事要说的（提示词没发出去）跟在后面
    let started = |state: &str| match task_text::reason(&run.reason) {
        why if !why.is_empty() => format!("{state} · {why}"),
        _ => state.to_string(),
    };
    let doing = |step: &StepRun| tf!("运行中 · {step}", step = step.name.as_str());
    let step = (run.steps.iter()).find(|step| step.state.left());
    match (run.outcome, run.end) {
        (Outcome::Skipped, _) => {
            tf!("已跳过：{reason}", reason = task_text::reason(&run.reason))
        }
        (_, Some(End::Step)) => why(tr("步骤失败")),
        (Outcome::Failed, None) => {
            tf!("失败：{reason}", reason = task_text::reason(&run.reason))
        }
        (_, Some(End::Failed)) => match run.exit {
            Some(code) if run.reason.is_empty() => tf!("运行失败：退出码 {code}", code),
            _ => why(tr("运行失败")),
        },
        (_, Some(End::Timeout)) => why(tr("已超时")),
        (_, Some(End::Interrupted)) => why(tr("已中断")),
        (Outcome::Waiting, _) => match (&run.wait, step) {
            (Some(wait), _) => tf!("等待代理就绪 · {proxy}", proxy = wait.proxy.as_str()),
            (None, Some(step)) => doing(step),
            (None, None) => tr("等待代理就绪").into(),
        },
        _ if run.detached => started(tr("已转为会话")),
        (_, Some(End::Ok)) if step.is_some() => step.map(doing).unwrap_or_default(),
        _ if run.ended.is_some() => started(tr("已完成")),
        _ => started(tr("运行中")),
    }
}

/// `kuai task step <运行> [第几步]`：不写第几步的列出各步，写了的输出它的输出。
pub fn print_step(
    ctx: &Ctx,
    client: &mut Client,
    file: &TaskFile,
    run: &str,
    nth: Option<usize>,
) -> Result<()> {
    let found = (file.runs.iter().find(|item| item.id == run))
        .ok_or_else(|| out::not_found(fr_core::i18n::trc("对象", "运行记录"), run))?;
    let Some(nth) = nth else {
        if ctx.json {
            return out::json(&json!({ "items": found.steps }));
        }
        if found.steps.is_empty() {
            errln!("{}", tr("此运行没有步骤"));
            return Ok(());
        }
        let mut table = Table::new(&["#", tr("步骤"), tr("状态"), tr("用时"), tr("结果")])
            .cap(1, 48)
            .cap(4, 64);
        for (ix, step) in found.steps.iter().enumerate() {
            let said = [step.message.as_str(), step.url.as_str()];
            let said: Vec<&str> = said.into_iter().filter(|text| !text.is_empty()).collect();
            table.row(vec![
                (ix + 1).to_string(),
                step.name.clone(),
                step.state.label().into(),
                step.seconds.map(out::span).unwrap_or_default(),
                said.join(" "),
            ]);
        }
        return table.print();
    };
    let index = nth.checked_sub(1).filter(|ix| *ix < found.steps.len());
    let index = index.ok_or_else(|| out::usage(tf!("此运行共 {n} 步", n = found.steps.len())))?;
    client.require(fr_core::protocol::CAP_STEPS)?;
    let output: StepOutput = client.call_as(
        fr_core::protocol::method::TASK_STEP,
        json!({ "run": found.id, "index": index }),
    )?;
    if ctx.json {
        return out::json(
            &json!({ "step": found.steps[index], "output": output.output, "cut": output.cut }),
        );
    }
    if output.cut > 0 {
        let size = fr_core::files::human_size(output.cut);
        errln!("{}", tf!("输出过长，前 {size} 未保存", size = size));
    }
    outln!("{}", output.output.trim_end_matches('\n'));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::steps::{JobKind, StepKind};

    fn kinds() -> Kinds {
        let mut kinds = Kinds::own();
        let field = |id: &str, required: bool| Field {
            id: id.into(),
            label: id.into(),
            required,
            ..Field::default()
        };
        for plugin in ["git-publish", "mine"] {
            kinds.steps.push(StepKind {
                key: format!("{plugin}/publish"),
                name: "发布".into(),
                when: vec![When::After],
                fields: vec![field("target", true), field("title", false)],
            });
        }
        kinds.jobs.push(JobKind {
            key: "http-check/http".into(),
            name: "检查网址".into(),
            fields: vec![field("url", true)],
        });
        kinds
    }

    #[test]
    fn 步骤的写法() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let kinds = kinds();
        let list = |old: &[Step], given: &[&str], when| {
            let given: Vec<String> = given.iter().map(|text| text.to_string()).collect();
            super::list(&kinds, old, &given, when).map_err(|err| format!("{err:#}"))
        };
        let before = [
            "check git diff --quiet",
            "worktree remote",
            "command limit=30 X=\"a b\" npm ci",
        ];
        let steps = list(&[], &before, When::Before).unwrap();
        assert_eq!(steps[0], Step::check("git diff --quiet"));
        assert_eq!(steps[1], Step::worktree(WorktreeBase::Remote));
        assert_eq!(steps[2].line(), "X=\"a b\" npm ci");
        assert_eq!(steps[2].limit(), 30);
        // 接在后面、清空、整个换掉
        let more = list(&steps, &["+command make"], When::Before).unwrap();
        assert_eq!((more.len(), more[3].line()), (4, "make"));
        assert!(list(&steps, &["-"], When::Before).unwrap().is_empty());
        assert_eq!(
            list(&steps, &["command make"], When::Before).unwrap().len(),
            1
        );
        // 插件的
        let given = "git-publish/publish target=main title=\"每日 更新\"";
        let steps = list(&[], &[given], When::After).unwrap();
        assert_eq!(steps[0].step, "git-publish/publish");
        assert_eq!(steps[0].values["title"], "每日 更新");
        for (text, when) in [
            ("publish target=main", When::After),
            ("git-publish/publish", When::After),
            ("git-publish/publish target=main", When::Before),
            ("check true", When::After),
            ("npm ci", When::Before),
            ("command", When::Before),
            ("worktree main", When::Before),
        ] {
            assert!(list(&[], &[text], when).is_err(), "{text}");
        }
        assert_eq!(job(&kinds, "-").unwrap(), None);
        let made = job(&kinds, "http url=https://example.com/a?b=c")
            .unwrap()
            .unwrap();
        assert_eq!(made.job, "http-check/http");
        assert_eq!(made.values["url"], "https://example.com/a?b=c");
        assert_eq!(
            job(&kinds, "command ./sync.sh -a").unwrap(),
            Some(Job::command("./sync.sh -a"))
        );
    }

    #[test]
    fn 运行到哪一步了_为什么没成() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let step = |name: &str, state| StepRun {
            name: name.into(),
            state,
            ..StepRun::default()
        };
        use fr_core::steps::StepState as S;
        let mut run = Run {
            outcome: Outcome::Waiting,
            steps: vec![step("npm ci", S::Ok), step("npm test", S::Running)],
            ..Run::default()
        };
        assert_eq!(outcome(&run), "运行中 · npm test");
        assert_eq!(summary(&run), "npm ci 成功、npm test 运行中");
        run.outcome = Outcome::Failed;
        run.end = Some(End::Step);
        run.reason = "npm test：3 failed".into();
        assert_eq!(outcome(&run), "步骤失败：npm test：3 failed");
        let run = Run {
            end: Some(End::Failed),
            exit: Some(2),
            ended: Some(9),
            ..Run::default()
        };
        assert_eq!(outcome(&run), "运行失败：退出码 2");
    }
}
