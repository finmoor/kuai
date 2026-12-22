//! 定时任务运行前后的步骤，和命令类的任务运行什么。
//!
//! 步骤、任务种类都写成「插件/编号」（插件清单里的 `[[step]]`、`[[job]]`），Kuai 自带的几样插件名是
//! [`OWN`]。「在新工作树中运行」「运行前检查」就是 [`WORKTREE`]、[`CHECK`] 两步，任务上原来的那两格跟着
//! 它们走（[`crate::tasks::Task::align`]）。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Number, Value, json};

use crate::form::{self, Field, Kind, Values};
use crate::i18n::tr;
use crate::tasks::WorktreeBase;
use crate::tf;

/// Kuai 自带的几样写在「/」前面的
pub const OWN: &str = "kuai";
/// 运行一条命令（`line`、`limit`）：退出码不是 0 算失败。运行前后都能用，也是一种任务
pub const COMMAND: &str = "kuai/command";
/// 新建工作树（`base`），后面的都在里面。只在运行前，只有一步
pub const WORKTREE: &str = "kuai/worktree";
/// 运行一条命令（`line`）：退出码不是 0 就跳过这次。只在运行前
pub const CHECK: &str = "kuai/check";

/// 「运行命令」没填时限的，最多等几分钟
const LIMIT: u64 = 10;
/// 时限最多填几分钟
const LIMIT_MAX: u64 = 24 * 60;
/// 一步的输出最多存多少字节，多的只留后面
pub const OUTPUT: usize = 256 << 10;

/// 运行前，运行后。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum When {
    #[default]
    Before,
    After,
}

impl When {
    pub fn id(self) -> &'static str {
        match self {
            When::Before => "before",
            When::After => "after",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            When::Before => tr("运行前"),
            When::After => tr("运行后"),
        }
    }
}

/// 任务上的一步。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    /// 哪一种：「插件/编号」
    pub step: String,
    /// 填的（清单里的 `[[step.field]]`）
    #[serde(default, skip_serializing_if = "Values::is_empty")]
    pub values: Values,
}

/// 命令类的任务运行什么。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    /// 哪一种：「插件/编号」，或 [`COMMAND`]
    pub job: String,
    #[serde(default, skip_serializing_if = "Values::is_empty")]
    pub values: Values,
}

/// `values` 里写成文字的那一项。
fn text<'a>(values: &'a Values, key: &str) -> &'a str {
    (values.get(key).and_then(Value::as_str)).map_or("", str::trim)
}

fn line_of(key: &str, line: &str) -> Values {
    [(key.to_string(), json!(line.trim()))].into()
}

impl Step {
    pub fn command(line: &str) -> Step {
        Step {
            step: COMMAND.into(),
            values: line_of("line", line),
        }
    }

    pub fn check(line: &str) -> Step {
        Step {
            step: CHECK.into(),
            values: line_of("line", line),
        }
    }

    pub fn worktree(base: WorktreeBase) -> Step {
        Step {
            step: WORKTREE.into(),
            values: line_of("base", base_id(base)),
        }
    }

    /// 要运行的命令（[`COMMAND`]、[`CHECK`]）。
    pub fn line(&self) -> &str {
        text(&self.values, "line")
    }

    /// 从哪开出工作树（[`WORKTREE`]）。
    pub fn base(&self) -> WorktreeBase {
        match text(&self.values, "base") {
            "remote" => WorktreeBase::Remote,
            _ => WorktreeBase::Head,
        }
    }

    /// 最多等几分钟（[`COMMAND`]）。
    pub fn limit(&self) -> u64 {
        (self.values.get("limit"))
            .and_then(|limit| limit.as_f64())
            .map_or(LIMIT, |limit| (limit as u64).clamp(1, LIMIT_MAX))
    }

    /// 插件带来的：插件、编号。Kuai 自带的是 None。
    pub fn plugged(&self) -> Option<(&str, &str)> {
        plugged(&self.step)
    }

    /// 写得对不对（插件要的几样由主机上的 kuaid 照清单查）。
    pub fn problem(&self, when: When) -> Option<String> {
        let nowhere = || Some(tf!("没有这种步骤：{step}", step = self.step.as_str()));
        match self.step.as_str() {
            COMMAND | CHECK if self.line().is_empty() => Some(tr("请填写步骤中的命令").to_string()),
            WORKTREE | CHECK if when == When::After => {
                Some(tf!("「{step}」只能用于运行前", step = own_name(&self.step)))
            }
            COMMAND | CHECK | WORKTREE => form::check(&own_fields(&self.step), &self.values).err(),
            _ if self.plugged().is_none() => nowhere(),
            _ => None,
        }
    }
}

impl Job {
    pub fn command(line: &str) -> Job {
        Job {
            job: COMMAND.into(),
            values: line_of("line", line),
        }
    }

    pub fn line(&self) -> &str {
        text(&self.values, "line")
    }

    pub fn plugged(&self) -> Option<(&str, &str)> {
        plugged(&self.job)
    }

    pub fn problem(&self) -> Option<String> {
        match self.job.as_str() {
            COMMAND if self.line().is_empty() => Some(tr("请填写命令").to_string()),
            COMMAND => None,
            _ if self.plugged().is_none() => {
                Some(tf!("没有这种任务：{job}", job = self.job.as_str()))
            }
            _ => None,
        }
    }
}

fn plugged(key: &str) -> Option<(&str, &str)> {
    (key.split_once('/'))
        .filter(|(plugin, id)| *plugin != OWN && !plugin.is_empty() && !id.is_empty())
}

fn base_id(base: WorktreeBase) -> &'static str {
    match base {
        WorktreeBase::Head => "head",
        WorktreeBase::Remote => "remote",
    }
}

// ---------- 这次运行的 ----------

/// 一步怎么样了。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StepState {
    /// 还没轮到
    #[default]
    Waiting,
    Running,
    Ok,
    Failed,
    /// 没走到（前面失败了、这次没运行），或者它自己说不用做
    Skipped,
}

impl StepState {
    pub fn label(self) -> &'static str {
        match self {
            StepState::Waiting => tr("未开始"),
            StepState::Running => tr("运行中"),
            StepState::Ok => tr("成功"),
            StepState::Failed => tr("失败"),
            StepState::Skipped => tr("已跳过"),
        }
    }

    /// 还没做完。
    pub fn left(self) -> bool {
        matches!(self, StepState::Waiting | StepState::Running)
    }
}

/// 一次运行里的一步：运行前的在前，运行后的接着。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepRun {
    /// 哪一种：「插件/编号」
    pub step: String,
    /// 给人看的：命令写它的第一行，别的写种类的名字
    pub name: String,
    #[serde(default)]
    pub when: When,
    #[serde(default)]
    pub state: StepState,
    /// 一句结果；失败的是原因
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
    /// 有网页可看的（合并请求）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// 存下了输出（`task.step` 读）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub output: bool,
    /// 什么时候开始的（1970 年以来的秒数）、用了几秒
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<u64>,
}

/// `task.step` 的回答：一步的输出。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepOutput {
    pub output: String,
    /// 前面还有多少字节没存下（[`OUTPUT`]）
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cut: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// 一次运行怎么结束的（命令类的、有步骤的、有收场规则的才记）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum End {
    Ok,
    /// 退出码不是 0，AI 程序报错
    Failed,
    /// 有一步失败了
    Step,
    /// 等人等到了时限
    Timeout,
    /// 常驻进程断了，不知道做到哪了
    Interrupted,
}

/// `task.kinds` 回的：能用的步骤、任务种类，Kuai 自带的在前。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kinds {
    pub steps: Vec<StepKind>,
    pub jobs: Vec<JobKind>,
}

/// 有哪些步骤、任务种类（回 [`Kinds`]）。
pub const KINDS: &str = "task.kinds";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepKind {
    /// 「插件/编号」
    pub key: String,
    pub name: String,
    /// 能放在哪
    pub when: Vec<When>,
    #[serde(default)]
    pub fields: Vec<Field>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobKind {
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub fields: Vec<Field>,
}

/// Kuai 自带的那一种叫什么；不是自带的写编号。
pub fn own_name(key: &str) -> String {
    match key {
        COMMAND => tr("运行命令").to_string(),
        WORKTREE => tr("新建工作树").to_string(),
        CHECK => tr("运行前检查").to_string(),
        other => other.to_string(),
    }
}

/// 名字、选项照现在的语言写好。
fn own_fields(key: &str) -> Vec<Field> {
    let named = |id: &str, label: &str| Field {
        id: id.into(),
        label: label.into(),
        ..Field::default()
    };
    let line = |example: &str| Field {
        required: true,
        example: example.into(),
        ..named("line", tr("命令"))
    };
    match key {
        COMMAND => vec![
            line("npm test"),
            Field {
                kind: Kind::Number,
                default: Some(json!(LIMIT)),
                min: Some(Number::from(1)),
                max: Some(Number::from(LIMIT_MAX)),
                ..named("limit", tr("时限（分钟）"))
            },
        ],
        CHECK => vec![line("git diff --quiet")],
        WORKTREE => vec![Field {
            kind: Kind::Choice,
            options: vec!["head".into(), "remote".into()],
            option_names: vec![
                tr("仓库检出的提交").into(),
                tr("远程默认分支的最新提交（先获取）").into(),
            ],
            default: Some(json!("head")),
            ..named("base", tr("基于"))
        }],
        _ => Vec::new(),
    }
}

impl Kinds {
    /// Kuai 自带的几种。
    pub fn own() -> Kinds {
        let step = |key: &str, when: &[When]| StepKind {
            key: key.into(),
            name: own_name(key),
            when: when.to_vec(),
            fields: own_fields(key),
        };
        Kinds {
            steps: vec![
                step(WORKTREE, &[When::Before]),
                step(CHECK, &[When::Before]),
                step(COMMAND, &[When::Before, When::After]),
            ],
            jobs: vec![JobKind {
                key: COMMAND.into(),
                name: own_name(COMMAND),
                // 任务没有时限：不想等了结束它的会话
                fields: own_fields(COMMAND).into_iter().take(1).collect(),
            }],
        }
    }

    pub fn step(&self, key: &str) -> Option<&StepKind> {
        self.steps.iter().find(|one| one.key == key)
    }

    pub fn job(&self, key: &str) -> Option<&JobKind> {
        self.jobs.iter().find(|one| one.key == key)
    }

    /// 一步写成一句：命令写命令，别的写名字和填的几样（「提交并开合并请求 · main」）。
    pub fn step_text(&self, step: &Step) -> String {
        let (name, fields) = match self.step(&step.step) {
            Some(kind) => (kind.name.clone(), kind.fields.as_slice()),
            None => (own_name(&step.step), &[][..]),
        };
        said(&step.step, name, fields, &step.values)
    }

    pub fn job_text(&self, job: &Job) -> String {
        let (name, fields) = match self.job(&job.job) {
            Some(kind) => (kind.name.clone(), kind.fields.as_slice()),
            None => (own_name(&job.job), &[][..]),
        };
        said(&job.job, name, fields, &job.values)
    }

    /// 编辑框里这一步要填的几格：存着的填好。
    pub fn cells(&self, step: &Step) -> Vec<form::Cell> {
        (self.step(&step.step))
            .map(|kind| form::cells(&kind.fields, &step.values, &[]))
            .unwrap_or_default()
    }

    /// 编辑框里填的收成一步；没填对的说是哪一项。
    pub fn build(&self, key: &str, typed: &BTreeMap<String, String>) -> Result<Step, String> {
        let kind = (self.step(key)).ok_or_else(|| tf!("没有这种步骤：{step}", step = key))?;
        Ok(Step {
            step: key.to_string(),
            values: form::submit(&kind.fields, typed, &[])?,
        })
    }
}

fn said(key: &str, name: String, fields: &[Field], values: &Values) -> String {
    let line = text(values, "line");
    if matches!(key, COMMAND) && !line.is_empty() {
        return line.to_string();
    }
    let shown = (fields.iter())
        .map(|field| form::value_text(field, values.get(&field.id)))
        .filter(|text| !text.is_empty());
    std::iter::once(name)
        .chain(shown)
        .collect::<Vec<_>>()
        .join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 自带的几种_填错了说得出() {
        let _zh = crate::i18n::scoped(Some(crate::i18n::Lang::Zh));
        assert_eq!(Step::command("npm test").problem(When::After), None);
        assert_eq!(
            Step::command(" ").problem(When::Before).unwrap(),
            "请填写步骤中的命令"
        );
        assert_eq!(
            Step::check("true").problem(When::After).unwrap(),
            "「运行前检查」只能用于运行前"
        );
        assert_eq!(
            Step::worktree(WorktreeBase::Remote).problem(When::Before),
            None
        );
        for wrong in ["", "x", "kuai/other", "/a", "a/"] {
            let step = Step {
                step: wrong.into(),
                ..Step::default()
            };
            assert!(step.problem(When::Before).is_some(), "{wrong}");
        }
        let mut slow = Step::command("make");
        slow.values.insert("limit".into(), json!(0));
        assert_eq!(
            slow.problem(When::Before).unwrap(),
            "「时限（分钟）」应为 1～1440"
        );
        slow.values.insert("limit".into(), json!(30));
        assert_eq!((slow.problem(When::Before), slow.limit()), (None, 30));
        assert_eq!(Step::command("make").limit(), LIMIT);
        assert!(Job::command("").problem().is_some());
        assert_eq!(Job::command("make").problem(), None);
    }

    #[test]
    fn 写成一句_收回来() {
        let _zh = crate::i18n::scoped(Some(crate::i18n::Lang::Zh));
        let kinds = Kinds::own();
        assert_eq!(kinds.step_text(&Step::command("npm test")), "npm test");
        assert_eq!(
            kinds.step_text(&Step::check("test -f a")),
            "运行前检查 · test -f a"
        );
        assert_eq!(
            kinds.step_text(&Step::worktree(WorktreeBase::Head)),
            "新建工作树 · 仓库检出的提交"
        );
        // 提供它的插件不在：写编号
        let gone = Step {
            step: "mine/send".into(),
            ..Step::default()
        };
        assert_eq!(kinds.step_text(&gone), "mine/send");
        for step in [
            Step::command("npm test"),
            Step::worktree(WorktreeBase::Remote),
        ] {
            let typed = (kinds.cells(&step).into_iter())
                .map(|cell| (cell.id, cell.text))
                .collect();
            assert_eq!(kinds.build(&step.step, &typed).unwrap(), step);
        }
        assert!(kinds.build("mine/send", &BTreeMap::new()).is_err());
        for kind in &kinds.steps {
            form::check_fields(&kind.fields).unwrap();
        }
    }
}
