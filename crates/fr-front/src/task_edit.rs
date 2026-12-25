//! 定时任务编辑框里的运行内容、前后步骤、运行规则：各行画什么、能加什么、填的怎么收。
//!
//! 填着的一律是文字（[`Filling`]、[`RulesDraft`]），存的时候才收成任务上的那几样。提供它的插件停用、卸载了的，
//! 任务上原来有的照样列着、原样留着，标出缺哪个插件。

use std::collections::BTreeMap;

use fr_core::form::{self, Values};
use fr_core::i18n::{tr, trc};
use fr_core::offers::{self, Offer};
use fr_core::rules::{self, Do, On, Quota, Retry, Rule, Rules, span};
use fr_core::runners::Picked;
use fr_core::steps::{self, Job, Kinds, Step, When};
use fr_core::tf;
use serde::{Deserialize, Serialize};

use crate::form::{FormCell, filled};

/// 步骤、任务种类的图标：`name` 是图标名（同网页 `icons.tsx`），`svg` 是插件自己的。都空着的画通用的插件图标。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct KindMark {
    pub name: String,
    pub svg: String,
}

pub(crate) fn named(name: &str) -> KindMark {
    KindMark {
        name: name.to_string(),
        svg: String::new(),
    }
}

/// 一台主机上有哪些步骤、任务种类。
pub struct Kit {
    pub kinds: Kinds,
    /// 哪台主机：插件停用了的，名字从那里问
    machine: String,
    /// 插件带来的图标：（种类，「插件/编号」）→ SVG
    icons: BTreeMap<(&'static str, String), String>,
}

/// 能选的一种任务、能加的一种步骤。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KindChoice {
    /// 「插件/编号」；空的是 AI 程序
    pub key: String,
    pub name: String,
    pub mark: KindMark,
    /// 带来它的插件；自带的是空的
    pub plugin: String,
    /// 界面上写是哪个插件的；随 Kuai 提供的也是空的
    pub by: String,
    /// 插件停用、卸载了
    pub gone: bool,
    /// 现在不能加的原因（「已添加」）；能加的是空的
    pub blocked: String,
    /// 加进来放在第几个
    pub at: usize,
}

/// 一步、一种任务填到哪了。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Filling {
    /// 「插件/编号」；空的是 AI 程序
    pub key: String,
    /// 存着的
    #[serde(default)]
    pub values: Values,
    /// 各格里写着的（编号 → 文字）；没动过的没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typed: Option<BTreeMap<String, String>>,
}

impl From<&Step> for Filling {
    fn from(step: &Step) -> Filling {
        Filling {
            key: step.step.clone(),
            values: step.values.clone(),
            typed: None,
        }
    }
}

impl From<&Job> for Filling {
    fn from(job: &Job) -> Filling {
        Filling {
            key: job.job.clone(),
            values: job.values.clone(),
            typed: None,
        }
    }
}

impl From<&Picked> for Filling {
    fn from(picked: &Picked) -> Filling {
        Filling {
            key: picked.runner.clone(),
            values: picked.values.clone(),
            typed: None,
        }
    }
}

impl Filling {
    /// 现在填着的，填了一半、不对的不带。
    pub(crate) fn now(&self, cells: &[FormCell]) -> Values {
        match &self.typed {
            Some(typed) => filled(cells, typed, ""),
            None => self.values.clone(),
        }
    }
}

/// 编辑框里的一行步骤。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct StepRow {
    pub key: String,
    pub name: String,
    pub mark: KindMark,
    pub plugin: String,
    /// 插件停用、卸载了
    pub gone: bool,
    /// 名字后面的一句：命令，或者填了的几样
    pub text: String,
    /// `text` 是命令
    pub code: bool,
    /// 还没填对的；没有是空的
    pub problem: String,
    pub cells: Vec<FormCell>,
    /// 表单下面的说明
    pub note: String,
}

fn plugin_of(key: &str) -> String {
    match key.split_once('/') {
        Some((plugin, _)) if plugin != steps::OWN => plugin.to_string(),
        _ => String::new(),
    }
}

fn by(key: &str) -> String {
    match plugin_of(key).is_empty() {
        true => String::new(),
        false => offers::by(key).to_string(),
    }
}

fn first_line(text: &str) -> &str {
    text.trim().lines().next().unwrap_or_default()
}

/// 仓库路径的最后一段。
fn leaf(path: &str) -> &str {
    let path = path.trim_end_matches(['/', '\\']);
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

impl Kit {
    /// 主机 `machine`（机器标识）上的。
    pub fn of(machine: &str) -> Kit {
        let steps = offers::anywhere(machine, "step");
        Kit {
            machine: machine.to_string(),
            ..Kit::with([steps, offers::anywhere(machine, "job")].concat())
        }
    }

    pub fn with(offers: Vec<Offer>) -> Kit {
        let icons = (offers.iter())
            .map(|one| ((one.what.kind(), one.key()), one.icon.clone()))
            .collect();
        Kit {
            kinds: Kinds::with(offers),
            machine: String::new(),
            icons,
        }
    }

    /// 任务种类 `key` 的图标；空的是 AI 程序。
    pub fn job_mark(&self, key: &str) -> KindMark {
        match key {
            "" => named("bolt"),
            steps::COMMAND => named("prompt"),
            _ => self.plugged("job", key),
        }
    }

    pub fn step_mark(&self, key: &str) -> KindMark {
        match key {
            steps::COMMAND => named("prompt"),
            steps::WORKTREE => named("gitBranch"),
            steps::CHECK => named("circleCheck"),
            _ => self.plugged("step", key),
        }
    }

    fn plugged(&self, kind: &'static str, key: &str) -> KindMark {
        match self.icons.get(&(kind, key.to_string())) {
            Some(svg) => KindMark {
                name: String::new(),
                svg: svg.clone(),
            },
            None => named("unplug"),
        }
    }

    /// 任务种类叫什么；空的是 AI 程序，没装的写编号。
    pub fn job_name(&self, key: &str) -> String {
        match (key, self.kinds.job(key)) {
            ("", _) => trc("种类", "AI 程序").to_string(),
            (steps::COMMAND, _) => tr("命令").to_string(),
            (_, Some(kind)) => kind.name.clone(),
            (_, None) => {
                offers::name_of(&self.machine, "job", key).unwrap_or_else(|| steps::own_name(key))
            }
        }
    }

    pub fn step_name(&self, key: &str) -> String {
        self.known_step(key).unwrap_or_else(|| steps::own_name(key))
    }

    /// 同 [`Self::step_name`]，插件没装的没有。
    pub fn known_step(&self, key: &str) -> Option<String> {
        (self.kinds.step(key).map(|kind| kind.name.clone()))
            .or_else(|| offers::name_of(&self.machine, "step", key))
    }

    /// 「运行内容」能选的几种，AI 程序在前。`now` 是现在选着的：插件不在了的只列它。
    pub fn jobs(&self, now: &str) -> Vec<KindChoice> {
        let known = (self.kinds.jobs.iter()).map(|kind| kind.key.as_str());
        let gone = !now.is_empty() && self.kinds.job(now).is_none();
        std::iter::once("")
            .chain(known)
            .chain(gone.then_some(now))
            .map(|key| KindChoice {
                name: self.job_name(key),
                mark: self.job_mark(key),
                plugin: plugin_of(key),
                by: by(key),
                gone: gone && key == now,
                blocked: String::new(),
                at: 0,
                key: key.to_string(),
            })
            .collect()
    }

    /// 这种任务要填的几格。
    pub fn job_cells(&self, one: &Filling) -> Vec<FormCell> {
        let job = Job {
            job: one.key.clone(),
            values: one.values.clone(),
        };
        (self.kinds.job_cells(&job).into_iter())
            .map(FormCell::from)
            .collect()
    }

    /// 任务运行什么写成一句：命令写第一行，别的写填了的几样。
    pub fn job_text(&self, one: &Filling) -> String {
        let values = one.now(&self.job_cells(one));
        let kind = self.kinds.job(&one.key);
        said(&one.key, kind.map(|kind| kind.fields.as_slice()), &values).0
    }

    /// 收成任务上的（AI 程序是 None）；没填对的说是哪一项。插件不在的原样留着。
    pub fn job(&self, one: &Filling) -> Result<Option<Job>, String> {
        if one.key.is_empty() {
            return Ok(None);
        }
        let job = match (self.kinds.job(&one.key), &one.typed) {
            (Some(_), Some(typed)) => self.kinds.build_job(&one.key, typed)?,
            (kind, _) => {
                let values = one.values.clone();
                kind.map_or(Ok(()), |kind| form::check(&kind.fields, &values))?;
                Job {
                    job: one.key.clone(),
                    values,
                }
            }
        };
        match job.problem() {
            Some(problem) => Err(problem),
            None => Ok(Some(job)),
        }
    }

    /// 「添加步骤」能加的几种。`list` 是这一段现在有的，`repo` 是任务选的仓库（没选是空的）。
    pub fn addable(&self, when: When, list: &[Filling], repo: &str) -> Vec<KindChoice> {
        (self.kinds.steps.iter())
            .filter(|kind| kind.when.contains(&when))
            .map(|kind| {
                let tree = kind.key == steps::WORKTREE;
                let blocked = match tree {
                    true if list.iter().any(|one| one.key == kind.key) => tr("已添加"),
                    true if repo.is_empty() => tr("须选仓库"),
                    _ => "",
                };
                // 工作树在别的步骤前面，它们都在里面做；检查不通过就不用建，留在它前面
                let checks = (list.iter()).take_while(|one| one.key == steps::CHECK);
                KindChoice {
                    key: kind.key.clone(),
                    name: kind.name.clone(),
                    mark: self.step_mark(&kind.key),
                    plugin: plugin_of(&kind.key),
                    by: by(&kind.key),
                    gone: false,
                    blocked: blocked.to_string(),
                    at: match tree {
                        true => checks.count(),
                        false => list.len(),
                    },
                }
            })
            .collect()
    }

    /// 编辑框里的一段步骤，`repo` 同 [`Self::addable`]。
    pub fn rows(&self, when: When, list: &[Filling], repo: &str) -> Vec<StepRow> {
        (list.iter())
            .map(|one| {
                let kind = self.kinds.step(&one.key);
                let step = Step {
                    step: one.key.clone(),
                    values: one.values.clone(),
                };
                let cells: Vec<FormCell> = (self.kinds.cells(&step).into_iter())
                    .map(FormCell::from)
                    .collect();
                let fields = kind.map(|kind| kind.fields.as_slice());
                let (text, code) = said(&one.key, fields, &one.now(&cells));
                let tree = one.key == steps::WORKTREE;
                let problem = match self.step(one, when) {
                    _ if tree && repo.is_empty() => tr("须选仓库").to_string(),
                    Err(problem) => problem,
                    Ok(_) => String::new(),
                };
                StepRow {
                    name: self.step_name(&one.key),
                    mark: self.step_mark(&one.key),
                    plugin: plugin_of(&one.key),
                    gone: kind.is_none(),
                    note: match tree && !repo.is_empty() {
                        true => tf!(
                            "每次新建工作树 {repo}.worktrees/任务名-月日-时分 及同名分支，未提交改动不受影响。会话结束时仅删除无改动的工作树。",
                            repo = leaf(repo)
                        ),
                        false => String::new(),
                    },
                    key: one.key.clone(),
                    text,
                    code,
                    problem,
                    cells,
                }
            })
            .collect()
    }

    /// 收成一步；没填对的说是哪一项。插件不在的原样留着。
    pub fn step(&self, one: &Filling, when: When) -> Result<Step, String> {
        let step = match (self.kinds.step(&one.key), &one.typed) {
            (Some(_), Some(typed)) => self.kinds.build(&one.key, typed)?,
            (kind, _) => {
                let values = one.values.clone();
                kind.map_or(Ok(()), |kind| form::check(&kind.fields, &values))?;
                Step {
                    step: one.key.clone(),
                    values,
                }
            }
        };
        match step.problem(when) {
            Some(problem) => Err(problem),
            None => Ok(step),
        }
    }
}

/// 名字后面的一句，和它是不是命令。
fn said(key: &str, fields: Option<&[form::Field]>, values: &Values) -> (String, bool) {
    match key {
        steps::COMMAND | steps::CHECK => {
            let line = values.get("line").and_then(|line| line.as_str());
            (first_line(line.unwrap_or_default()).to_string(), true)
        }
        steps::WORKTREE => {
            let remote = values.get("base").and_then(|base| base.as_str()) == Some("remote");
            let said = match remote {
                true => tr("基于远程默认分支的最新提交"),
                false => tr("基于仓库检出的提交"),
            };
            (said.to_string(), false)
        }
        _ => (
            steps::filled_text(fields.unwrap_or_default(), values),
            false,
        ),
    }
}

/// 「前后步骤」写成一句：「运行前 2 · 运行后 1」。
pub fn steps_text(before: usize, after: usize) -> String {
    let said: Vec<String> = [(When::Before, before), (When::After, after)]
        .into_iter()
        .filter(|(_, count)| *count > 0)
        .map(|(when, count)| format!("{} {count}", when.label()))
        .collect();
    match said.is_empty() {
        true => tr("未设置").to_string(),
        false => said.join(" · "),
    }
}

// ---------- 运行规则 ----------

/// 时限按什么写。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Unit {
    Minutes,
    #[default]
    Hours,
    Days,
}

impl Unit {
    pub const ALL: [Unit; 3] = [Unit::Minutes, Unit::Hours, Unit::Days];

    fn seconds(self) -> u64 {
        match self {
            Unit::Minutes => 60,
            Unit::Hours => 3600,
            Unit::Days => 86400,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Unit::Minutes => trc("单位", "分钟"),
            Unit::Hours => trc("单位", "小时"),
            Unit::Days => trc("单位", "天"),
        }
    }
}

/// 「运行规则」填到哪了。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RulesDraft {
    /// 等待回答有时限，`wait` 个 `unit`
    pub limited: bool,
    pub wait: String,
    pub unit: Unit,
    /// 额度用完时结束这次；不然等重置后继续
    pub stop: bool,
    /// 失败了重试 `times` 次，隔 `every` 分钟
    pub retry: bool,
    pub times: String,
    pub every: String,
    pub answers: Vec<Rule>,
}

impl Default for RulesDraft {
    fn default() -> RulesDraft {
        RulesDraft {
            limited: false,
            wait: "2".into(),
            unit: Unit::Hours,
            stop: false,
            retry: false,
            times: "2".into(),
            every: "10".into(),
            answers: Vec::new(),
        }
    }
}

/// `seconds` 秒是几个 `unit`。除不尽的留两位，收回来四舍五入还是它。
fn amount(seconds: u64, unit: Unit) -> String {
    let text = format!("{:.2}", seconds as f64 / unit.seconds() as f64);
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn seconds(text: &str, unit: Unit) -> Option<u64> {
    let count = text.trim().parse::<f64>().ok()?;
    let sane = count.is_finite() && (0.0..1e9).contains(&count);
    sane.then(|| (count * unit.seconds() as f64).round() as u64)
}

impl From<&Rules> for RulesDraft {
    fn from(rules: &Rules) -> RulesDraft {
        let mut draft = RulesDraft {
            stop: rules.quota == Quota::Stop,
            answers: rules.answers.clone(),
            ..RulesDraft::default()
        };
        if rules.wait > 0 {
            let whole = |unit: &Unit| rules.wait.is_multiple_of(unit.seconds());
            draft.unit = (Unit::ALL.into_iter().rev().find(whole)).unwrap_or(Unit::Minutes);
            draft.wait = amount(rules.wait, draft.unit);
            draft.limited = true;
        }
        if let Some(retry) = rules.retry.filter(|retry| retry.times > 0) {
            draft.retry = true;
            draft.times = retry.times.to_string();
            draft.every = amount(retry.every, Unit::Minutes);
        }
        draft
    }
}

impl RulesDraft {
    /// 等待有时限的说明；没有时限、没填对的是空的。
    pub fn wait_note(&self) -> String {
        let wait = seconds(&self.wait, self.unit).filter(|wait| self.limited && *wait > 0);
        let lead = |wait| {
            Rules {
                wait,
                ..Rules::default()
            }
            .lead()
        };
        wait.map_or_else(String::new, |wait| {
            tf!(
                "到时限前 {time}再次通知，仍未回答则结束本次运行。",
                time = span(lead(wait))
            )
        })
    }

    /// 收成任务上的；没填对的说为什么。`ai`：运行的是 AI 程序，别的只有重试。
    pub fn collect(&self, ai: bool) -> Result<Rules, String> {
        let mut rules = Rules::default();
        if ai {
            if self.limited {
                let wait = seconds(&self.wait, self.unit).filter(|wait| *wait > 0);
                rules.wait = wait.ok_or_else(|| tr("等待时限应大于 0").to_string())?;
            }
            if self.stop {
                rules.quota = Quota::Stop;
            }
            rules.answers = self.answers.clone();
        }
        if self.retry {
            let times = (self.times.trim().parse::<u32>().ok())
                .filter(|times| (1..=rules::TIMES).contains(times));
            let most = rules::TIMES.to_string();
            rules.retry = Some(Retry {
                times: times.ok_or_else(|| tf!("重试次数应为 1～{n}", n = most.as_str()))?,
                every: seconds(&self.every, Unit::Minutes)
                    .ok_or_else(|| tr("重试间隔须为数字").to_string())?,
            });
        }
        rules.check()?;
        Ok(rules)
    }

    /// 写成一句：「限时 2 小时 · 重试 2 次 · 自动回答 3」；都没改的是「默认」。
    pub fn text(&self, ai: bool) -> String {
        let wait = seconds(&self.wait, self.unit).filter(|_| ai && self.limited);
        let said: Vec<String> = [
            wait.map(|wait| tf!("限时 {time}", time = span(wait))),
            (ai && self.stop).then(|| tr("额度用完时结束").to_string()),
            (self.retry).then(|| tf!("重试 {n} 次", n = self.times.trim())),
            (ai && !self.answers.is_empty()).then(|| tf!("自动回答 {n}", n = self.answers.len())),
        ]
        .into_iter()
        .flatten()
        .collect();
        match said.is_empty() {
            true => tr("默认").to_string(),
            false => said.join(" · "),
        }
    }
}

/// 自动回答能答的一类。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AskChoice {
    pub id: On,
    pub name: &'static str,
    /// 匹配框里的灰字
    pub example: String,
    /// 匹配的是命令、路径、网址
    pub code: bool,
    pub answers: Vec<AnswerChoice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AnswerChoice {
    pub id: Do,
    pub name: &'static str,
}

pub fn asks() -> Vec<AskChoice> {
    (On::ALL.into_iter())
        .map(|on| AskChoice {
            id: on,
            name: on.label(),
            example: match on {
                On::Command => tf!("例如 {example}", example = "npm test*"),
                On::Edit => tf!("例如 {example}", example = "docs/*"),
                On::Web => tf!("例如 {example}", example = "docs.example.com"),
                On::Question => tr("问题包含的文字").to_string(),
            },
            code: on != On::Question,
            answers: (on.answers().iter())
                .map(|one| AnswerChoice {
                    id: *one,
                    name: one.label(),
                })
                .collect(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::form::{Field, Kind};
    use fr_core::i18n::{Lang, scoped};
    use fr_core::offers::What;
    use fr_core::tasks::WorktreeBase;
    use serde_json::json;

    fn kit() -> Kit {
        let field = |id: &str, required: bool| Field {
            id: id.into(),
            label: id.into(),
            required,
            ..Field::default()
        };
        let offer = |id: &str, name: &str, what: What, fields: Vec<Field>| Offer {
            plugin: "mine".into(),
            id: id.into(),
            name: name.into(),
            icon: format!("<svg {id}/>"),
            fields,
            what,
            ..Offer::default()
        };
        let draft = Field {
            kind: Kind::Bool,
            default: Some(json!(false)),
            ..field("draft", false)
        };
        let when = vec![When::After];
        Kit::with(vec![
            offer(
                "publish",
                "发布",
                What::Step { when },
                vec![field("target", false), draft],
            ),
            offer("http", "检查网址", What::Job {}, vec![field("url", true)]),
        ])
    }

    fn typed(key: &str, cells: &[(&str, &str)]) -> Filling {
        Filling {
            key: key.into(),
            typed: Some(
                (cells.iter())
                    .map(|(a, b)| (a.to_string(), b.to_string()))
                    .collect(),
            ),
            ..Filling::default()
        }
    }

    fn fresh(key: &str) -> Filling {
        Filling {
            key: key.into(),
            ..Filling::default()
        }
    }

    #[test]
    fn 插件停用了的写得出名字_没装的写编号() {
        let _lang = scoped(Some(Lang::Zh));
        let idle = |kind: &str, key: &str, name: &str| fr_core::offers::Idle {
            kind: kind.into(),
            key: key.into(),
            name: name.into(),
            ..Default::default()
        };
        fr_core::program::hosted(
            "停用插件的主机",
            &fr_core::program::Hosted {
                idle: vec![
                    idle("job", "off/http", "检查网址"),
                    idle("step", "off/publish", "发布"),
                ],
                ..Default::default()
            },
        );
        // 随 Kuai 提供的不写是哪个插件，另装的写
        let job = |plugin: &str, builtin: bool| Offer {
            plugin: plugin.into(),
            id: "job".into(),
            builtin,
            what: What::Job {},
            ..Offer::default()
        };
        fr_core::program::hosted(
            "两种都有的主机",
            &fr_core::program::Hosted {
                offers: vec![job("随带", true), job("另装", false)],
                ..Default::default()
            },
        );
        let by: Vec<(String, String)> = (Kit::of("两种都有的主机").jobs("").into_iter())
            .map(|one| (one.plugin, one.by))
            .collect();
        let pair = |plugin: &str, by: &str| (plugin.to_string(), by.to_string());
        assert_eq!(
            by,
            [
                pair("", ""),
                pair("", ""),
                pair("随带", ""),
                pair("另装", "另装")
            ]
        );
        let kit = Kit::of("停用插件的主机");
        assert_eq!(kit.job_name("off/http"), "检查网址");
        assert_eq!(kit.step_name("off/publish"), "发布");
        assert_eq!(kit.step_name("off/http"), "off/http", "种类不同的不算");
        assert_eq!(kit.job_name("none/http"), "none/http");
        let jobs = kit.jobs("off/http");
        let last = jobs.last().unwrap();
        assert_eq!((last.name.as_str(), last.gone), ("检查网址", true));
    }

    #[test]
    fn 运行内容_填的收成任务种类_插件不在的原样留着() {
        let _zh = scoped(Some(Lang::Zh));
        let kit = kit();
        let names = |now: &str| -> Vec<String> {
            (kit.jobs(now).into_iter())
                .map(|one| format!("{}{}", one.name, if one.gone { "？" } else { "" }))
                .collect()
        };
        assert_eq!(names(""), ["AI 程序", "命令", "检查网址"]);
        assert_eq!(names("gone/x"), ["AI 程序", "命令", "检查网址", "gone/x？"]);
        assert_eq!(kit.job_mark("mine/http").svg, "<svg http/>");
        assert_eq!(kit.job_mark("gone/x"), named("unplug"));
        assert_eq!(kit.job(&fresh("")), Ok(None));

        let command = typed(steps::COMMAND, &[("line", "./a.sh\n./b.sh")]);
        assert_eq!(kit.job_text(&command), "./a.sh");
        assert_eq!(kit.job(&command), Ok(Some(Job::command("./a.sh\n./b.sh"))));
        assert_eq!(
            kit.job(&fresh(steps::COMMAND)),
            Err("请填写「命令」".into())
        );

        let http = typed("mine/http", &[("url", "https://example.com")]);
        assert_eq!(kit.job_text(&http), "url https://example.com");
        let job = kit.job(&http).unwrap().unwrap();
        assert_eq!(kit.job(&Filling::from(&job)), Ok(Some(job)));
        assert!(kit.job(&fresh("mine/http")).is_err());

        let gone = Filling {
            values: [("a".to_string(), json!(1))].into(),
            ..fresh("gone/x")
        };
        assert_eq!(kit.job(&gone).unwrap().unwrap().values, gone.values);
        assert!(kit.job_cells(&gone).is_empty());
    }

    #[test]
    fn 前后步骤_能加什么_加在哪() {
        let _zh = scoped(Some(Lang::Zh));
        let kit = kit();
        let list = |when: When, now: &[&str], repo: &str| -> Vec<String> {
            let now: Vec<Filling> = now.iter().map(|key| fresh(key)).collect();
            (kit.addable(when, &now, repo).into_iter())
                .map(|one| format!("{}@{} {}", one.name, one.at, one.blocked))
                .collect()
        };
        assert_eq!(
            list(When::Before, &[], ""),
            ["新建工作树@0 须选仓库", "运行前检查@0 ", "运行命令@0 "]
        );
        assert_eq!(
            list(When::Before, &[steps::CHECK, steps::COMMAND], "/srv/app"),
            ["新建工作树@1 ", "运行前检查@2 ", "运行命令@2 "]
        );
        assert_eq!(
            list(When::Before, &[steps::WORKTREE], "/srv/app")[0],
            "新建工作树@0 已添加"
        );
        assert_eq!(list(When::After, &[], ""), ["运行命令@0 ", "发布@0 "]);
        assert_eq!(steps_text(0, 0), "未设置");
        assert_eq!(steps_text(2, 0), "运行前 2");
        assert_eq!(steps_text(2, 1), "运行前 2 · 运行后 1");
    }

    #[test]
    fn 前后步骤_每一行写现在填着的() {
        let _zh = scoped(Some(Lang::Zh));
        let kit = kit();
        let tree = Filling::from(&Step::worktree(WorktreeBase::Head));
        let list = [
            tree,
            fresh(steps::COMMAND),
            typed(steps::COMMAND, &[("line", "npm ci"), ("limit", "x")]),
            fresh("gone/send"),
        ];
        let rows = kit.rows(When::Before, &list, "/srv/webapp/");
        assert_eq!(rows[0].text, "基于仓库检出的提交");
        assert!(rows[0].note.contains("webapp.worktrees/"));
        assert_eq!((rows[0].problem.as_str(), rows[0].code), ("", false));
        assert_eq!(rows[1].problem, "请填写「命令」");
        assert_eq!((rows[2].text.as_str(), rows[2].code), ("npm ci", true));
        assert_eq!(rows[2].problem, "「时限（分钟）」须为数字");
        assert!(rows[3].gone && rows[3].cells.is_empty());
        assert_eq!(
            (rows[3].plugin.as_str(), rows[3].problem.as_str()),
            ("gone", "")
        );
        assert_eq!(rows[3].mark, named("unplug"));
        // 不选仓库了：工作树那步标出来
        assert_eq!(kit.rows(When::Before, &list, "")[0].problem, "须选仓库");

        let publish = typed("mine/publish", &[("target", "main"), ("draft", "true")]);
        let row = kit.rows(When::After, &[publish.clone()], "").remove(0);
        assert_eq!(row.text, "target main · draft");
        assert_eq!(row.mark.svg, "<svg publish/>");
        let step = kit.step(&publish, When::After).unwrap();
        assert_eq!(step.values["draft"], json!(true));
        // 没动过的原样留着
        assert_eq!(kit.step(&Filling::from(&step), When::After), Ok(step));
    }

    #[test]
    fn 运行规则_填着的收回来还是它() {
        let _zh = scoped(Some(Lang::Zh));
        let rule = Rule {
            on: On::Command,
            r#match: "npm test*".into(),
            r#do: Do::Allow,
            text: String::new(),
        };
        for wait in [0, 60, 100, 101, 5400, 7200, 86400, 90000] {
            let rules = Rules {
                wait,
                quota: Quota::Stop,
                retry: Some(Retry {
                    times: 2,
                    every: 90,
                }),
                answers: vec![rule.clone()],
            };
            let draft = RulesDraft::from(&rules);
            assert_eq!(draft.collect(true), Ok(rules), "{wait}");
        }
        let day = RulesDraft::from(&Rules {
            wait: 86400,
            ..Rules::default()
        });
        assert_eq!((day.wait.as_str(), day.unit), ("1", Unit::Days));
        assert_eq!(RulesDraft::default().text(true), "默认");
        assert_eq!(RulesDraft::default().collect(true), Ok(Rules::default()));

        let mut draft = RulesDraft {
            limited: true,
            stop: true,
            retry: true,
            answers: vec![rule],
            ..RulesDraft::default()
        };
        assert_eq!(
            draft.text(true),
            "限时 2 小时 · 额度用完时结束 · 重试 2 次 · 自动回答 1"
        );
        assert_eq!(
            draft.wait_note(),
            "到时限前 10 分钟再次通知，仍未回答则结束本次运行。"
        );
        // 命令类的只有重试
        assert_eq!(draft.text(false), "重试 2 次");
        let only = draft.collect(false).unwrap();
        assert_eq!((only.wait, only.answers.len()), (0, 0));
        assert_eq!(
            only.retry,
            Some(Retry {
                times: 2,
                every: 600
            })
        );

        for (wrong, said) in [("0", "等待时限应大于 0"), ("两", "等待时限应大于 0")]
        {
            draft.wait = wrong.into();
            assert_eq!(draft.collect(true), Err(said.into()));
            assert_eq!(draft.wait_note(), "");
        }
        draft.limited = false;
        draft.times = "11".into();
        assert_eq!(draft.collect(true), Err("重试次数应为 1～10".into()));
        draft.times = "1".into();
        draft.every = "-1".into();
        assert_eq!(draft.collect(true), Err("重试间隔须为数字".into()));
        draft.every = "0".into();
        draft.answers[0].r#match = " ".into();
        assert_eq!(draft.collect(true), Err("请填写自动回答的匹配内容".into()));
        assert_eq!(asks().len(), 4);
    }
}
