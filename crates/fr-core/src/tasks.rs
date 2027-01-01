//! 定时任务和它们的运行记录。
//!
//! 任务存在仓库所在的主机上，由那台主机的 kuaid 保存（[`path`]）、按时运行；连上来的各台电脑看到
//! 的都是这一份。改动按动作（[`TaskOp`]）发给 kuaid，改完它把整份（连同运行记录和主机现在的时间）
//! 推给所有订阅着的客户端。和仓库列表分成两个文件：旧版的 kuaid、Kuai 只认得那一份，读写它时
//! 不会把任务弄丢。
//!
//! 时间都是主机的本地时间（[`Wall`]），见 [`crate::schedule`]。要运行的命令由客户端保存时按终端
//! 预设拼好（[`crate::task::compose`]），连同预设的名字、图标存进任务（[`PresetRef`]）：之后预设
//! 改了、删了，任务照存下的运行，编辑时才按主机上现在的预设（[`crate::preset`]）重拼。

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

use crate::i18n::tr;
use crate::moment::Moment;
use crate::program::Program;
use crate::rules::{Answered, Rules};
use crate::schedule::{Schedule, Wall};
use crate::steps::{self, End, Job, Step, StepRun, StepState, When};
use crate::task::{Confirm, Launch};
use crate::tf;

/// 文件名，和仓库列表（`workspaces.json`）放在同一个目录里。
const FILE: &str = "tasks.json";
/// 写入前留着的上一份
const BACKUP: &str = "tasks.json.bak";
/// 每个任务最多留几条运行记录（跳过的、失败的也算）
pub const RUNS_KEPT: usize = 50;

/// 平时用的那个文件。
pub fn path() -> PathBuf {
    crate::store::dir().join(FILE)
}

/// 一个定时任务。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    /// 在这台主机上唯一，由新建的一方起
    pub id: String,
    pub name: String,
    /// 每次运行时发给程序的第一条消息
    pub prompt: String,
    /// 仓库（这台主机上的路径，客户端看到的写法）；空着是没选仓库，在 `dir` 里运行
    pub repo: String,
    /// 没选仓库时运行的目录：kuaid 的 `~/.kuai/tasks/` 下的这个名字（[`task_dir_name`]），
    /// 第一次运行时新建。选了仓库的是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dir: String,
    /// 每次运行新建一个工作树；None 是直接在仓库里运行。跟着 `before` 里的 [`steps::WORKTREE`]
    /// （[`Task::align`]）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<WorktreeBase>,
    /// 替程序信任运行的目录：每次运行前 kuaid 看程序信任了没有，没有就写进它自己记
    /// 信任的地方（Claude Code 的 `~/.claude.json` 这些），和在它的确认框上选「信任」一样；新建的
    /// 工作树也先信任。不然没人在场时程序停在确认上
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub trust: bool,
    pub preset: PresetRef,
    /// 模型；空着是按程序自己的设置
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    /// 思考深度；空着是默认
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub effort: String,
    #[serde(default)]
    pub confirm: Confirm,
    /// 拼好的命令（[`crate::task::compose`]）；`custom` 时是人写的（[`crate::task::custom_launch`]）
    pub launch: Launch,
    /// 命令是自定义的：模型、思考深度、需要确认时不加进命令，编辑时也不按预设重新拼
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub custom: bool,
    /// Windows 主机上用哪个 shell（程序和参数，本机的 Kuai 设置里选的）；空着由 kuaid 定
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shell: Vec<String>,
    pub schedule: Schedule,
    /// `schedule` 按哪个时区的钟（IANA 的名字，`Asia/Shanghai`）；空的是主机的。存名字，不换算成主机时间存：
    /// 两边的夏令时不一样，换算了存就会差一小时。总是写出来，同 `job`（能力 `task_zone`）
    #[serde(default)]
    pub zone: String,
    /// 运行前检查：到点先在仓库（没选仓库的在任务目录）里像在终端里那样运行这条命令，退出码不为 0
    /// 就跳过这次（记「已跳过」和退出码），不建工作树、不开程序。空着不检查（能力 `task_check`）。跟着
    /// `before` 里的 [`steps::CHECK`]（[`Task::align`]）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub check: String,
    /// 命令类的：直接运行它，不开 AI 程序，不用提示词、预设。下面这几样总是写出来：发来的任务里没有
    /// 这一项，是客户端不认得它（[`fill_absent`]）
    #[serde(default)]
    pub job: Option<Job>,
    /// 运行前依次做的：一步失败，这次就不运行
    #[serde(default)]
    pub before: Vec<Step>,
    /// 运行后依次做的：AI 答完这一轮、命令的退出码是 0 才做，一步失败，后面的不做
    #[serde(default)]
    pub after: Vec<Step>,
    /// 等人回答、额度用完、没成时怎么办，自动回答
    #[serde(default)]
    pub rules: Rules,
    /// 在运行环境里运行（[`crate::protocol::CAP_RUNNERS`]）：没说的照它的预设现在选的，编号是空的就是不用。
    /// 运行前后的步骤、准备命令仍在主机上运行
    #[serde(default)]
    pub runner: Option<crate::runners::Picked>,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub missed: Missed,
    #[serde(default)]
    pub overlap: Overlap,
    /// 保留最近几次运行的会话；0 是全部保留
    #[serde(default = "default_keep")]
    pub keep: u32,
    /// 跑完时也通知（[`RunState::Done`]、[`RunState::Ended`]）。等待确认、启动失败总是通知
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub notify_done: bool,
    /// 除了按时间，还由插件的触发器叫起来运行（文件变了、有新提交）。照「上次运行尚未结束时」的规矩
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<On>,
    /// 修订号：每改一次加一，由 kuaid 维护（[`TaskFile::apply`]）。保存时带着打开时的号，
    /// 号对不上说明别处改过或删了，保存被拒；0 是没有号（新建的、旧客户端发来的），不检查
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rev: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// 任务挂着的触发器：哪个插件的哪一种、填的参数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct On {
    pub plugin: String,
    pub trigger: String,
    #[serde(default, skip_serializing_if = "crate::form::Values::is_empty")]
    pub params: crate::form::Values,
}

impl On {
    /// 是哪一种：「插件/编号」。
    pub fn key(&self) -> String {
        format!("{}/{}", self.plugin, self.trigger)
    }
}

/// 一种触发器（插件清单里的 `[[trigger]]`）：`task.triggers` 列出来的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggerKind {
    pub plugin: String,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub fields: Vec<crate::form::Field>,
}

/// `task.triggers` 回的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Triggers {
    #[serde(default)]
    pub triggers: Vec<TriggerKind>,
    /// 挂着的触发器没生效的任务：编号 → 原因
    #[serde(default)]
    pub errors: std::collections::BTreeMap<String, String>,
}

impl Triggers {
    /// 任务挂着的那一种；提供它的插件不在的是 None。
    pub fn kind_of(&self, on: &On) -> Option<&TriggerKind> {
        (self.triggers.iter()).find(|one| one.plugin == on.plugin && one.id == on.trigger)
    }

    /// 任务详情里写的一句：「文件有改动 · ~/app/src」。读不到是哪一种时写编号。
    pub fn text(&self, on: &On) -> String {
        let kind = self.kind_of(on);
        let name = kind.map_or(on.trigger.clone(), |kind| kind.name.clone());
        let fields = kind.map_or(&[][..], |kind| kind.fields.as_slice());
        let params = (fields.iter())
            .map(|field| crate::form::value_text(field, on.params.get(&field.id)))
            .filter(|text| !text.is_empty());
        std::iter::once(name)
            .chain(params)
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

/// 任务编辑框里的「触发器」一栏。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TriggerDraft {
    /// 选着的哪一种（[`On::key`]）；空的是不使用
    pub key: String,
    pub choices: Vec<TriggerChoice>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TriggerChoice {
    pub key: String,
    pub name: String,
    pub cells: Vec<crate::form::Cell>,
}

/// 任务详情里写的触发器。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TriggerLook {
    /// 「文件有改动 · ~/app/src」
    pub text: String,
    /// 没生效的原因；生效着、任务暂停着的是空的
    pub error: String,
}

/// 一种要填的几样、存着的值、已经填了的密码类。
type Filled = (Vec<crate::form::Field>, crate::form::Values, Vec<String>);

impl Triggers {
    fn kind(&self, key: &str) -> Option<&TriggerKind> {
        let (plugin, id) = key.split_once('/')?;
        (self.triggers.iter()).find(|one| one.plugin == plugin && one.id == id)
    }

    /// `key` 那一种要填的；`old`（任务原来挂着的）是同一种的带上它填着的。
    pub fn filled(&self, key: &str, old: Option<&On>) -> Option<Filled> {
        let fields = self.kind(key)?.fields.clone();
        let (values, set) = old
            .filter(|on| on.key() == key)
            .map(|on| crate::form::public(&fields, &on.params))
            .unwrap_or_default();
        Some((fields, values, set))
    }

    /// 编辑框里能选哪些、各要填什么；`on` 是任务原来挂着的。提供它的插件不在的也列着，不选别的就不动它。
    pub fn draft(&self, on: Option<&On>) -> TriggerDraft {
        let mut choices: Vec<TriggerChoice> = (self.triggers.iter())
            .map(|kind| {
                let key = format!("{}/{}", kind.plugin, kind.id);
                let (fields, values, set) = self.filled(&key, on).unwrap_or_default();
                TriggerChoice {
                    name: kind.name.clone(),
                    cells: crate::form::cells(&fields, &values, &set),
                    key,
                }
            })
            .collect();
        if let Some(on) = on.filter(|on| self.kind_of(on).is_none()) {
            choices.push(TriggerChoice {
                key: on.key(),
                name: tf!("{name}（不可用）", name = on.trigger.as_str()),
                cells: Vec::new(),
            });
        }
        TriggerDraft {
            key: on.map(On::key).unwrap_or_default(),
            choices,
        }
    }

    /// 选的、填的收成任务挂着的触发器；没填对的说是哪一项。
    pub fn build(
        &self,
        key: &str,
        typed: &std::collections::BTreeMap<String, String>,
        old: Option<&On>,
    ) -> Result<Option<On>, String> {
        if key.is_empty() {
            return Ok(None);
        }
        let old = old.filter(|on| on.key() == key);
        let Some((fields, _, set)) = self.filled(key, old) else {
            return match old {
                Some(on) => Ok(Some(on.clone())),
                None => Err(tr("没有这种触发器").to_string()),
            };
        };
        let mut params = crate::form::submit(&fields, typed, &set)?;
        if let Some(old) = old {
            params = crate::form::merge(&fields, &old.params, &params)?;
        }
        let (plugin, trigger) = key.split_once('/').unwrap_or_default();
        Ok(Some(On {
            plugin: plugin.to_string(),
            trigger: trigger.to_string(),
            params,
        }))
    }

    /// 任务详情里写的；没挂触发器的是 None。
    pub fn look(&self, task: &Task) -> Option<TriggerLook> {
        let on = task.on.as_ref()?;
        Some(TriggerLook {
            text: self.text(on),
            error: self.errors.get(&task.id).cloned().unwrap_or_default(),
        })
    }
}

/// 有哪些触发器（回 [`Triggers`]）。
pub const TRIGGERS: &str = "task.triggers";

impl Task {
    /// 运行的是哪个程序（程序表里写了参数写法的，[`Program::with_args`]）：命令是自定义的看命令本身，
    /// 不然看预设。命令类的不算哪家。
    pub fn program(&self) -> Option<Program> {
        Program::with_args(self.program_command()).filter(|_| self.job.is_none())
    }

    /// 运行的程序的命令（认是哪家 AI 助手用）：自定义的是写的那条，不然是预设的。命令类的是它的命令，
    /// 插件带来的没有。
    pub fn program_command(&self) -> &str {
        match (&self.job, self.custom) {
            (Some(job), _) => job.line(),
            (None, true) => &self.launch.command,
            (None, false) => &self.preset.command,
        }
    }

    /// 直接运行命令，不在 shell 里输入：运行完终端就结束，退出码说成没成。命令类的，和会自己退出、后面
    /// 还有事要做的（运行后的步骤要看退出码）。
    pub fn direct(&self) -> bool {
        self.job.is_some() || !self.stays() && !self.after.is_empty()
    }

    /// `worktree`、`check` 两格和 `before` 里对应的两步是同一回事，改了哪边另一边跟着：只认得那两格的
    /// 客户端改的是格子，别的改的是步骤。`old` 是存着的那一份。
    pub(crate) fn align(&mut self, old: Option<&Task>) {
        let find = |key: &str| self.before.iter().position(|one| one.step == key);
        let (at, step) = match find(steps::CHECK) {
            Some(at) => (Some(at), self.before[at].line().to_string()),
            None => (None, String::new()),
        };
        // 新来的两边都写了：照步骤的
        let moved = self.check != old.map_or("", |old| old.check.as_str());
        if self.check.trim() != step {
            match moved && (old.is_some() || at.is_none()) {
                true => self.set_check(&self.check.clone()),
                false => self.check = step,
            }
        }
        let step = (self.before.iter().find(|one| one.step == steps::WORKTREE)).map(Step::base);
        let moved = self.worktree != old.and_then(|old| old.worktree);
        if self.worktree != step {
            match moved && (old.is_some() || step.is_none()) {
                true => self.set_worktree(self.worktree),
                false => self.worktree = step,
            }
        }
    }

    /// 改过 `worktree`、`check` 两格以后，让步骤跟着它们。
    pub fn follow_cells(&mut self) {
        self.set_check(&self.check.clone());
        self.set_worktree(self.worktree);
    }

    /// 改过步骤以后，让 `worktree`、`check` 两格跟着它们。
    pub fn follow_steps(&mut self) {
        let find = |key: &str| self.before.iter().find(|one| one.step == key);
        let check = find(steps::CHECK).map(|step| step.line().to_string());
        self.worktree = find(steps::WORKTREE).map(Step::base);
        self.check = check.unwrap_or_default();
    }

    /// 运行前检查改成 `line`，空的去掉。原来没有的放在最前面：不通过就不用建工作树。
    pub fn set_check(&mut self, line: &str) {
        let at = (self.before.iter()).position(|one| one.step == steps::CHECK);
        self.check = line.trim().to_string();
        match (at, line.trim().is_empty()) {
            (Some(at), true) => drop(self.before.remove(at)),
            (Some(at), false) => self.before[at] = Step::check(line),
            (None, true) => {}
            (None, false) => self.before.insert(0, Step::check(line)),
        }
    }

    /// 改成从 `base` 新建工作树，None 是不建。原来没有的放在检查后面、别的前面。
    pub fn set_worktree(&mut self, base: Option<WorktreeBase>) {
        let at = (self.before.iter()).position(|one| one.step == steps::WORKTREE);
        self.worktree = base;
        match (at, base) {
            (Some(at), None) => drop(self.before.remove(at)),
            (Some(at), Some(base)) => self.before[at] = Step::worktree(base),
            (None, None) => {}
            (None, Some(base)) => {
                let checked = (self.before.iter()).position(|one| one.step == steps::CHECK);
                (self.before).insert(checked.map_or(0, |at| at + 1), Step::worktree(base));
            }
        }
    }

    /// 在哪个运行环境里运行：自己说的，没说的照它的预设（`presets` 里的）现在选的；不是 AI 程序的不看预设，
    /// 插件的种类一律在主机上运行。
    pub fn runner_in(&self, presets: &[crate::preset::Preset]) -> Option<crate::runners::Picked> {
        if self.job.as_ref().is_some_and(|job| job.plugged().is_some()) {
            return None;
        }
        let preset = (presets.iter())
            .find(|preset| self.job.is_none() && preset.id == self.preset.id)
            .and_then(|preset| preset.runner.as_ref());
        crate::runners::chosen(self.runner.as_ref(), preset)
    }

    /// 没选仓库，在任务自己的目录里运行。
    pub fn in_task_dir(&self) -> bool {
        self.repo.is_empty()
    }

    /// 运行的是交互的 AI 程序：回答完不退出，停在输入框上等下一句，kuaid 闲置久了结束它，不按「保留
    /// 会话」结束。`opencode run` 这类运行结束即退出的不算。
    pub fn stays(&self) -> bool {
        self.job.is_none() && self.program().is_some() && !self.launch.exits
    }

    /// 改成 `schedule`、时区 `zone` 以后启不启用（没说要启用、暂停时）：仅一次的任务运行过就停用了，改了时间算
    /// 重新安排，重新启用；没改时间保持原样（可能是人暂停的）。桌面和命令行同一个规矩。
    pub fn enabled_after(&self, schedule: &Schedule, zone: &str) -> bool {
        self.enabled
            || (matches!(schedule, Schedule::Once { .. })
                && (*schedule != self.schedule || zone != self.zone))
    }
}

fn yes() -> bool {
    true
}

fn default_keep() -> u32 {
    3
}

/// 任务用的终端预设在保存那时的样子：显示用的名字、图标、颜色，和预设本来的命令（编辑时重新拼命令用）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresetRef {
    /// 预设的 id（`claude`、`custom-1`）：主机上的预设（旧版本是客户端设置里的，迁移时照搬了 id）
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hue: Option<usize>,
    /// 预设运行的命令（[`crate::preset::Preset::run`]：前面带着指定的程序、配置目录）
    pub command: String,
}

/// 工作树从哪个提交开出来。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorktreeBase {
    /// 仓库当前检出的提交
    #[default]
    Head,
    /// 先获取，再用远程默认分支的最新提交
    Remote,
}

/// 错过的运行（主机关机、kuaid 没在运行）怎么办。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Missed {
    /// 恢复后补运行最近的一次
    #[default]
    CatchUp,
    Skip,
}

/// 到点时上一次还在运行怎么办。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Overlap {
    #[default]
    Skip,
    Run,
}

/// 一次运行是怎么开始的。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trigger {
    /// 到点
    #[default]
    Scheduled,
    /// 错过以后补的
    CatchUp,
    /// 点了「立即运行」
    Manual,
    /// 触发器叫起来的（[`Task::on`]）
    Event,
    /// 上一次没成，照规则再跑一次（[`crate::rules::Retry`]）
    Retry,
}

impl Trigger {
    /// 到点、触发器叫起来的：任务停用了、改了计划的不再运行。
    pub fn planned(self) -> bool {
        self.timed() || self == Trigger::Event
    }

    /// 照计划的时刻运行的（补的也算）。
    pub fn timed(self) -> bool {
        matches!(self, Trigger::Scheduled | Trigger::CatchUp)
    }
}

/// 一次运行的结果。会话还在不在、程序在不在输出，看终端列表。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// 开了终端、输入了命令
    #[default]
    Started,
    /// 没运行：原因在 [`Run::reason`]
    Skipped,
    /// 运行不了（工作树建不了、终端开不了）：原因在 [`Run::reason`]
    Failed,
    /// 还没开终端：在等代理就绪（[`Run::wait`]），或者在做运行前的步骤。等代理的只出现在推给客户端的那份
    /// 里，不存盘：常驻进程中途退出时，到期的运行在重启后照「错过的」重新排
    Waiting,
}

/// 一次运行。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    /// 在这台主机上唯一
    pub id: String,
    pub task: String,
    /// 本该运行的时间（主机的本地时间）；立即运行的是点的那一刻
    pub at: Wall,
    /// 实际开始的时间（1970 年以来的秒数）
    #[serde(default)]
    pub started: u64,
    #[serde(default)]
    pub trigger: Trigger,
    #[serde(default)]
    pub outcome: Outcome,
    /// 跳过、失败的原因
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    /// 终端会话的编号（`session.list` 里的 `term`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub term: Option<String>,
    /// 会话已经结束（1970 年以来的秒数）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<u64>,
    /// 会话里最后要紧的一行：AI 助手是它最后的回复，别的程序是它最后的输出（见 kuaid 的
    /// `Screen::summary_text`、`note_last`）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub last: String,
    /// `last` 是 AI 助手的回复（开头的符号去掉了）：只换成它新的回复
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replied: bool,
    /// 用了多久（秒）：程序停下输出时记下，从开始到屏幕最后一次变化；停下后一分钟之内、没人在终端
    /// 里按过回车又有了输出的，先清掉，再停下时重记（见 kuaid 的 `settle`）。会话结束时还没记的，
    /// 记到结束
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<u64>,
    /// 存了会话结束时的画面（`task.screen` 读）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub screen: bool,
    /// 存下的画面在备用屏上（全屏程序）：历史在程序自己手里，存下的只有最后一屏
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub full_screen: bool,
    /// 存下的画面有几列、几行：照这个大小还原。0 是没记（旧版本存的，任务终端开出来是 120×36）
    #[serde(default, skip_serializing_if = "is_zero_u16")]
    pub cols: u16,
    #[serde(default, skip_serializing_if = "is_zero_u16")]
    pub rows: u16,
    /// 新建的工作树（路径）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
    /// 工作树的分支
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// 工作树是从哪个提交开出来的（算改了几个文件用）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// 会话结束时工作树里改了几个文件（含新的提交改的）。0 是没改、工作树已经删了；
    /// None 是还没结束或者没有工作树
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<u32>,
    /// 运行前替程序信任了新建的工作树：删工作树时把这条信任一起删掉
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub trusted: bool,
    /// 会话开出来的时刻（1970 年以来的秒数）：终端编号在 kuaid 重启后会从头再用，认会话时一起比对。
    /// 0 是没记（旧版本的记录）
    #[serde(default, skip_serializing_if = "is_zero")]
    pub term_at: u64,
    /// 启动时任务选的仓库：清理工作树、分支、「继续对话」只认这个，不看之后改过的任务（旧版本只在新建
    /// 工作树时记）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub repo: String,
    /// 启动时运行的程序的命令（清理时认是哪家 AI 助手）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub command: String,
    /// 替程序信任工作树时写的是哪个配置文件：撤销就去那个文件，不重新推算
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust_file: Option<String>,
    /// 会话转成了普通会话（[`TaskOp::Detach`]）：会话照常开着、列在会话页里，不再算这个
    /// 任务的。`ended` 记的是转的时候，所以「保留会话」、跟着会话记最后一行这些都不再管它
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub detached: bool,
    /// 触发器叫起来的：它说的原因（「src/main.rs 有改动」）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cause: String,
    /// 叫起它的那次改动落在这个任务另一次运行期间：多半是任务自己改的
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub inside: bool,
    /// [`Outcome::Waiting`] 时：等的是哪个代理、从什么时候开始等
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait: Option<crate::proxy::Wait>,
    /// 结束时认出的 AI 程序（`claude`、`codex`、`opencode`、`agy`）；没认出是空
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub program: String,
    /// 结束时认出的 `program` 的会话号：「继续对话」用
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<String>,
    /// AI 程序回答完、没人在看，闲置久了由 kuaid 结束的
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub idle_closed: bool,
    /// 开了终端、命令还没输完（等提示符、等程序起来再粘贴提示词）。输完清掉；常驻进程这时退出了，
    /// 重启后记成失败，到点的那次照错过的重新排
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pending: bool,
    /// 启动时任务拼好的命令（没加钩子、代理）和它是不是交互的 AI 程序（[`Task::stays`]）：「继续对话」
    /// 照这次的，不看之后改过的任务。空的是旧版本的记录
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub launch: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stays: bool,
    /// 「继续对话」开的对话会话（`task.continue`）。它算这次运行的：只在任务页这次运行里看、接着聊，
    /// 会话页不列；会话结束了由 kuaid 清掉。还在的运行不裁剪（[`TaskFile::add_run`]）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<String>,
    /// 那个对话会话转成了普通会话（[`TaskOp::Detach`]）：列在会话页里，不再算这次运行的
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chat_free: bool,
    /// 终端里直接运行命令，运行完就结束（[`Task::direct`]）；退出码在 `exit`
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub direct: bool,
    /// 在哪个运行环境里运行的，带着插件给的那一句
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner: Option<crate::runners::Picked>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<i32>,
    /// 怎么结束的；没有步骤、不是命令类的不记
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<End>,
    /// 用户停下的（点了「停止运行」、在终端里按了 Ctrl+C）：`end` 是 [`End::Interrupted`]，不算没成
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopped: bool,
    /// 失败的那一步能重试（`task.redo`）。只在推给客户端的那份里，不存盘
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub redo: bool,
    /// 各步怎么样：运行前的，接着运行后的。没设步骤的是空的
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<StepRun>,
    /// 有一步说改动已经交出去了（合并请求开好了）：那时工作树在哪个提交。没有别的改动就删工作树
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clean: Option<String>,
    /// 自动回答过的
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answered: Vec<Answered>,
    /// 设了等待时限的：现在在等人回答什么。超时结束的留着
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub asked: String,
    /// 到这时还没人回答就结束这次（1970 年以来的秒数）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline: Option<u64>,
    /// 快到时限了，已经再提醒过一次
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reminded: bool,
    /// 额度用完了，在等重置
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<Limited>,
    /// 这是第几次重试；0 不是重试的
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub attempt: u32,
    /// 没成，到这时再跑一次（1970 年以来的秒数）；跑了、不跑了的清掉
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<u64>,
    /// AI 干到一半，终端跟着主机、常驻进程一起没了：等着接回原来的会话、接着跑。这时没有 `term`
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
    /// 这样接着跑过几次
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub cuts: u32,
}

/// 额度用完了。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limited {
    /// 哪一项：`5h`、`7d` 这样的编号，不知道是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub which: String,
    /// 什么时候接着跑（1970 年以来的秒数）；还不知道是 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets: Option<u64>,
}

impl Run {
    /// 收场规则管着的：AI 的第一轮还没完。
    pub fn ruled(&self) -> bool {
        self.outcome == Outcome::Started
            && self.term.is_some()
            && self.ended.is_none()
            && self.end.is_none()
            && !(self.detached || self.direct || self.pending)
    }

    /// 还有步骤没做完：运行前的在做，或者运行后的还没做、在做。
    pub fn unfinished(&self) -> bool {
        self.outcome == Outcome::Waiting || self.steps.iter().any(|step| step.state.left())
    }

    /// 正在做运行内容（断了、等着接着跑的也算），停得下来。
    pub fn stoppable(&self) -> bool {
        self.outcome == Outcome::Started
            && (self.term.is_some() || self.cut)
            && self.ended.is_none()
            && self.end.is_none()
            && !self.detached
    }

    /// 运行后的一步失败了，能从它接着做。
    pub fn redoable(&self) -> bool {
        self.outcome == Outcome::Started
            && self.end == Some(End::Step)
            && (self.steps.iter())
                .any(|step| step.when == When::After && step.state == StepState::Failed)
    }

    /// 运行后失败的那一步和它后面的，回到还没做的样子。
    pub fn redo(&mut self) {
        let failed = (self.steps.iter())
            .position(|step| step.when == When::After && step.state == StepState::Failed);
        for step in self.steps.iter_mut().skip(failed.unwrap_or(usize::MAX)) {
            *step = StepRun {
                step: std::mem::take(&mut step.step),
                name: std::mem::take(&mut step.name),
                when: step.when,
                ..StepRun::default()
            };
        }
        self.end = Some(End::Ok);
        self.reason.clear();
    }

    /// 不再等人回答、等额度了。
    pub fn heard(&mut self) {
        self.asked.clear();
        self.deadline = None;
        self.reminded = false;
        self.limit = None;
    }

    /// 终端没了，等着接着跑（[`Self::cut`]）：那个终端里的都不作数了。
    pub fn sever(&mut self) {
        (self.cut, self.pending) = (true, false);
        (self.term, self.term_at) = (None, 0);
        self.seconds = None;
        self.heard();
    }

    /// 开了终端、命令还没输完就断了的：回到运行前的步骤都做完、还没开终端的样子。
    pub fn reopen(&mut self) {
        let old = std::mem::take(self);
        *self = Run {
            id: old.id,
            task: old.task,
            at: old.at,
            started: old.started,
            trigger: old.trigger,
            outcome: Outcome::Waiting,
            worktree: old.worktree,
            branch: old.branch,
            base: old.base,
            trusted: old.trusted,
            trust_file: old.trust_file,
            repo: old.repo,
            command: old.command,
            cause: old.cause,
            inside: old.inside,
            launch: old.launch,
            stays: old.stays,
            steps: old.steps,
            attempt: old.attempt,
            ..Run::default()
        };
    }

    /// 没做到的步骤不做了。
    pub fn skip_rest(&mut self) {
        for step in &mut self.steps {
            if step.state.left() {
                step.state = StepState::Skipped;
            }
        }
    }

    /// 会话还开着、能进它的终端（`state` 是 [`run_state`] 说的）。
    pub fn enterable(&self, state: RunState) -> bool {
        self.term.is_some()
            && self.ended.is_none()
            && !matches!(state, RunState::Ended | RunState::Detached)
    }

    /// 这次运行名下的对话会话（「继续对话」开的、没转成普通会话的）。不能开成对话的程序是终端，见
    /// [`crate::protocol::TermInfo::plain`]。
    pub fn own_chat(&self) -> Option<&str> {
        self.chat.as_deref().filter(|_| !self.chat_free)
    }
}

/// 一次运行现在怎么样（电脑版的运行记录、手机的任务页共用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunState {
    /// 程序在跑（含一阵没有输出）
    Running,
    /// 程序在等人确认（终端的钩子报的）
    Asking,
    /// 程序停下了，会话还开着：AI 答完了、命令跑完回到了提示符
    Done,
    /// 会话结束了
    Ended,
    /// 主机没连着，不知道
    Unknown,
    /// 会话转成了普通会话，在会话页里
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

impl Task {
    /// 会自己运行（按时间，或挂着触发器），不只是点了才运行。
    pub fn timed(&self) -> bool {
        !matches!(self.schedule, Schedule::Manual) || self.on.is_some()
    }
}

impl RunState {
    pub fn label(self) -> &'static str {
        match self {
            RunState::Running => tr("运行中"),
            RunState::Asking => tr("等待确认"),
            RunState::Done | RunState::Ended => tr("已完成"),
            RunState::Unknown => tr("状态未知"),
            RunState::Detached => tr("已转为会话"),
            RunState::Skipped => tr("已跳过"),
            RunState::Failed => tr("启动失败"),
            RunState::Proxy => tr("等待代理就绪"),
            RunState::StepFailed => tr("步骤失败"),
            RunState::RunFailed => tr("运行失败"),
            RunState::Timeout => tr("已超时"),
            RunState::Interrupted => tr("已中断"),
            RunState::Stopped => tr("已停止"),
            RunState::Quota => tr("等待额度重置"),
        }
    }

    /// 还没跑完，自己会接着跑：在跑，在等代理、额度重置。
    pub fn going(self) -> bool {
        matches!(self, RunState::Running | RunState::Proxy | RunState::Quota)
    }

    /// 还没完：在跑，在等，等人确认。停下过又接着干的，记着的用时是上次停下时的，不作数。
    pub fn unfinished(self) -> bool {
        self.going() || self == RunState::Asking
    }

    /// 没成。
    pub fn failed(self) -> bool {
        matches!(
            self,
            RunState::Failed
                | RunState::StepFailed
                | RunState::RunFailed
                | RunState::Timeout
                | RunState::Interrupted
        )
    }

    /// 要人处理的（等待确认、没成的）。算不算数还要看是哪一次，见 [`attention`]。
    pub fn needs_hand(self) -> bool {
        self == RunState::Asking || self.failed()
    }

    /// 跑完了（「完成时通知」的那种）。
    pub fn finished(self) -> bool {
        matches!(self, RunState::Done | RunState::Ended)
    }

    /// 运行过、现在停着：看得到它的回答，能接着聊。
    pub fn over(self) -> bool {
        self.finished() || self == RunState::Stopped || self.failed() && self != RunState::Failed
    }
}

/// 一次运行开的终端在会话列表里的样子（[`run_state`] 要看的）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunLook {
    pub state: crate::session_state::TermState,
    /// 程序自己报的状态（[`crate::session_state::reported`]）；没有是 None
    pub hook: Option<crate::protocol::HookState>,
    /// 看过它最近一次输出以后的样子
    pub seen: bool,
}

/// 这次运行现在怎么样。`term`：它的终端在会话列表里的样子（不在是 None）；`chat`：它名下的对话会话
/// （[`Run::own_chat`]）在会话列表里报的状态（没有、不在是 None）；`online`：主机连着。
/// 程序报着状态的照它；别的看屏幕：静默了没看过的可能还在想，算运行中。
/// 终端结束以后接着聊的：对话在等确认、在回答的照它，答完了、休眠着的仍是已完成。
pub fn run_state(
    run: &Run,
    term: Option<RunLook>,
    chat: Option<crate::agent::Status>,
    online: bool,
) -> RunState {
    use crate::agent::Status;
    use crate::protocol::HookState;
    use crate::session_state::TermState;
    match run.outcome {
        Outcome::Skipped => return RunState::Skipped,
        Outcome::Failed if run.end == Some(End::Step) => return RunState::StepFailed,
        Outcome::Failed => return RunState::Failed,
        Outcome::Waiting if run.wait.is_some() => return RunState::Proxy,
        Outcome::Waiting => return RunState::Running,
        Outcome::Started => {}
    }
    if run.detached {
        return RunState::Detached;
    }
    // 跑完了：运行后的步骤还没做完的不算
    let over = |state: RunState| match run.end {
        _ if run.unfinished() => RunState::Running,
        _ if run.stopped => RunState::Stopped,
        Some(End::Step) => RunState::StepFailed,
        Some(End::Failed) => RunState::RunFailed,
        Some(End::Timeout) => RunState::Timeout,
        Some(End::Interrupted) => RunState::Interrupted,
        Some(End::Ok) | None => state,
    };
    if run.ended.is_some() {
        return match chat.filter(|_| run.own_chat().is_some()) {
            Some(Status::Waiting) => RunState::Asking,
            Some(Status::Starting | Status::Running) => RunState::Running,
            _ => over(RunState::Ended),
        };
    }
    let Some(look) = term else {
        // 会话已经没了，kuaid 下一次看的时候记上结束
        return match online {
            true if run.cut => RunState::Running,
            true => over(RunState::Ended),
            false => RunState::Unknown,
        };
    };
    if run.limit.is_some() && look.state != TermState::Unknown {
        return RunState::Quota;
    }
    let state = match (look.state, look.hook) {
        (TermState::Unknown, _) => RunState::Unknown,
        (_, Some(HookState::Asking)) => RunState::Asking,
        (_, Some(HookState::Working | HookState::Ready)) => RunState::Running,
        (_, Some(HookState::Done)) => RunState::Done,
        (TermState::Running, None) => RunState::Running,
        (TermState::Quiet, None) if !look.seen => RunState::Running,
        (TermState::Quiet | TermState::Waiting | TermState::Idle, None) => RunState::Done,
    };
    match state {
        RunState::Done => over(state),
        _ => state,
    }
}

/// 这次运行要人处理（任务上计数、进「待查看」、通知）：等待确认的；没成的只算任务最近的一次，
/// 任务还启用着（再运行成功了、暂停了就不算）。正常跑完的不算，要通知见 [`Task::notify_done`]。
pub fn attention(file: &TaskFile, run: &Run, state: RunState) -> bool {
    match state {
        RunState::Asking => true,
        state if state.failed() => {
            file.task(&run.task).is_some_and(|task| task.enabled)
                && file
                    .runs_of(&run.task)
                    .next()
                    .is_some_and(|last| last.id == run.id)
        }
        _ => false,
    }
}

/// 「继续对话」接着哪个程序的哪个会话；接不上的写为什么。只看交互的 AI 程序开过终端的运行。
pub fn continue_target(run: &Run) -> std::result::Result<(Program, &str), &'static str> {
    // 接得上的：能开对话的程序，不能的看程序表里写没写怎么接着旧会话（开成终端）；结束时认出了会话号
    let agent = Program::by_bin(&run.program)
        .filter(|program| program.talks() || program.spec().term.resume.is_some())
        .ok_or_else(|| tr("未识别到原会话，无法继续对话"))?;
    match run.resume.as_deref() {
        Some(id) if crate::claude_code::valid_session(id) => Ok((agent, id)),
        _ => Err(tr("未识别到原会话，无法继续对话")),
    }
}

impl Run {
    /// 程序自己存的对话读得出（`term.transcript`）：哪家。要有 agent 实现读它的记录、认出了会话号。
    pub fn talk(&self) -> Option<Program> {
        let read = self.outcome == Outcome::Started && !self.detached;
        (read.then(|| continue_target(self).ok()).flatten())
            .map(|(agent, _)| agent)
            .filter(|agent| agent.talks())
    }

    /// 结束以后显示它的对话、不显示存下的画面：同归档的（[`crate::protocol::Archived::transcript`]），
    /// 画面没存下的也是。`chat`：选的是看对话。
    pub fn transcript(&self, chat: bool) -> Option<Program> {
        let only = self.full_screen || !self.screen;
        (self.talk()).filter(|_| crate::protocol::shows_talk(chat, only))
    }

    /// 存下的画面和对话能切换着看。
    pub fn switches(&self) -> bool {
        let only = self.full_screen || !self.screen;
        crate::protocol::switches(self.talk().is_some(), only)
    }
}

/// 一个修改动作。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum TaskOp {
    /// 新建，或者按 id 整个换掉
    Set {
        task: Box<Task>,
        /// 是新建：编号已经有了就拒绝，两处同时新建撞了号不会互相覆盖。旧版 kuaid 不认，照旧换掉
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        new: bool,
    },
    /// 删除任务和它的运行记录（运行出来的会话不动）
    Remove { id: String },
    /// 启用、暂停
    Enable { id: String, enabled: bool },
    /// 把一次运行的会话转成普通会话：会话不结束，运行记成结束（[`Run::detached`]）。终端已经结束、
    /// 名下有接着聊的对话的，转的是那个对话（[`Run::chat_free`]）
    Detach { run: String },
}

/// 主机的钟：推给客户端时带上，客户端拿它算「下次运行」、显示时区。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Clock {
    /// 主机现在的本地时间
    pub now: Wall,
    /// `now` 那一分钟的第几秒
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub second: u32,
    /// 客户端收到的时刻（不传）：客户端按它从 `now` 往后数，不用自己的钟，两台电脑的钟差多少都不影响
    #[serde(skip, default = "Moment::now")]
    pub seen: Moment,
    /// 比 UTC 快多少分钟（东八区是 480）
    pub offset: i32,
    /// 前后一年里各段的 `offset`（有夏令时的会变）：从 1970 年以来的第几秒起是多少，先后排好，头一项管到
    /// 它以前。没给的（没有夏令时的、旧版）一直是 `offset`
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shifts: Vec<(i64, i32)>,
    /// 时区的名字（`Asia/Shanghai`、`中国标准时间`）；不知道是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub zone: String,
    /// 时区的 IANA 名字：`zone` 在 Windows 上是系统显示的名字，这里另外给。旧版的没有
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub iana: String,
}

fn is_zero_u32(n: &u32) -> bool {
    *n == 0
}

fn is_zero_u16(n: &u16) -> bool {
    *n == 0
}

impl Default for Clock {
    fn default() -> Clock {
        Clock {
            now: Wall::default(),
            second: 0,
            seen: Moment::now(),
            offset: 0,
            shifts: Vec::new(),
            zone: String::new(),
            iana: String::new(),
        }
    }
}

impl Clock {
    /// 它报的那一刻是 1970 年以来的第几秒（照主机的钟）。
    pub fn reported(&self) -> i64 {
        (self.now.minutes() - i64::from(self.offset)) * 60 + i64::from(self.second)
    }

    /// 现在是 1970 年以来的第几秒：从它报的那一刻按收到后流逝的时间往后数，不用这台电脑的钟。
    pub fn now_secs(&self) -> i64 {
        self.reported() + i64::try_from(self.seen.elapsed().as_secs()).unwrap_or(0)
    }

    /// 主机现在的本地时间：从它报的那一刻（精确到秒）按收到后流逝的时间往后数。
    pub fn host_now(&self) -> Wall {
        let seconds = self.now.minutes() * 60
            + i64::from(self.second)
            + i64::try_from(self.seen.elapsed().as_secs()).unwrap_or(0);
        Wall::from_minutes(seconds.div_euclid(60))
    }

    /// 1970 年以来第 `secs` 秒是主机本地时间的哪一分钟（运行记录的开始时间按主机时区显示）。
    pub fn wall_at(&self, secs: u64) -> Wall {
        let secs = i64::try_from(secs).unwrap_or(i64::MAX);
        Wall::from_minutes(secs.div_euclid(60) + i64::from(self.offset_at(secs)))
    }

    /// 1970 年以来第 `secs` 秒那一刻比 UTC 快多少分钟。
    fn offset_at(&self, secs: i64) -> i32 {
        let next = self.shifts.partition_point(|(from, _)| *from <= secs);
        let shift = self.shifts.get(next.saturating_sub(1));
        shift.map_or(self.offset, |(_, offset)| *offset)
    }

    /// 主机本地时间 `at` 那一刻比 UTC 快多少分钟。拨回去时重复的那一小时算头一遍；拨快时跳过的那一小时
    /// 照拨快以前的算。
    pub fn offset_for(&self, at: &Wall) -> i32 {
        let utc = |offset: i32| (at.minutes() - i64::from(offset)) * 60;
        let mut offsets = self.shifts.iter().map(|(_, offset)| *offset);
        (offsets.find(|offset| self.offset_at(utc(*offset)) == *offset))
            .unwrap_or_else(|| self.offset_at(utc(self.offset) - 3600))
    }

    /// `UTC+8`、`UTC-3:30`、`UTC+0`。
    pub fn offset_text(&self) -> String {
        crate::zone::offset_text(self.offset)
    }
}

/// 触发器叫起来的、要重试的一次，见 [`TaskFile::owed`]。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Owed {
    /// 占好的运行记录编号
    pub run: String,
    pub task: String,
    /// 触发器说的原因
    #[serde(default)]
    pub summary: String,
    /// 重试的是第几次（[`Run::attempt`]）；0 是触发器叫的
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub attempt: u32,
    /// 到这时才启动（1970 年以来的秒数），0 是马上；重试的是哪一次运行
    #[serde(default, skip_serializing_if = "is_zero")]
    pub due: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub of: String,
    /// 触发器说的改动时刻（1970 年以来的毫秒），不知道是 0
    #[serde(default, skip_serializing_if = "is_zero")]
    pub changed: u64,
}

/// 有步骤没做完的运行，启动时那一刻的任务，见 [`TaskFile::snaps`]。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snap {
    /// 运行记录编号
    pub run: String,
    pub task: Task,
    /// 运行前的步骤给后面的环境变量
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<(String, String)>,
    /// AI 最后一条回复，给运行后的步骤
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reply: String,
}

/// 一台主机上的全部任务和运行记录。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskFile {
    /// 每改一次加一
    #[serde(default)]
    pub version: u64,
    #[serde(default)]
    pub tasks: Vec<Task>,
    /// 运行记录，新的在前
    #[serde(default)]
    pub runs: Vec<Run>,
    /// 调度上次看到的时间（主机的本地时间）：kuaid 没在运行的这段时间错过了什么从它算
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<Wall>,
    /// 同一刻是 1970 年以来的第几分钟：自己带时区的任务从它算，主机的钟跳了、换了时区都不影响。
    /// 旧版存的没有，照 `checked` 换算
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_utc: Option<i64>,
    /// 下一个运行记录的编号
    #[serde(default)]
    pub next_run: u64,
    /// 触发器叫了、等着重试的，还没启动完（命令还没输完）：kuaid 退出、换成新程序的，下一个接着启动。
    /// 不推给客户端
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub owed: Vec<Owed>,
    /// 步骤没做完的几次运行启动时的任务：步骤照这一份做，之后改了、删了任务不影响；kuaid 退出、换成新程序
    /// 的，下一个照它接着做。不推给客户端
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub snaps: Vec<Snap>,
    /// 推给客户端时带上的主机的钟，不存盘
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<Clock>,
    /// 常驻进程以 root 运行（Claude Code 不许 root 跳过全部确认，见
    /// [`Program::confirm_usable`]）：客户端按握手的 `root` 填，不传不存
    #[serde(skip)]
    pub root: bool,
    /// 启动时任务文件读不了（不是没有，也不是内容坏了）的原因：这时任务是空的、不许存盘（见
    /// [`load`]）。不传不存
    #[serde(skip)]
    pub unreadable: Option<String>,
}

impl TaskFile {
    pub fn task(&self, id: &str) -> Option<&Task> {
        self.tasks.iter().find(|task| task.id == id)
    }

    pub fn task_mut(&mut self, id: &str) -> Option<&mut Task> {
        self.tasks.iter_mut().find(|task| task.id == id)
    }

    /// 这个任务的运行记录，新的在前。
    pub fn runs_of<'a>(&'a self, task: &'a str) -> impl Iterator<Item = &'a Run> + 'a {
        self.runs.iter().filter(move |run| run.task == task)
    }

    pub fn run_mut(&mut self, id: &str) -> Option<&mut Run> {
        self.runs.iter_mut().find(|run| run.id == id)
    }

    /// 依次执行这串动作，返回有没有改动（有就把版本号加一）。做不了的报错，这时 `self` 不动。
    pub fn apply(&mut self, ops: &[TaskOp]) -> Result<bool> {
        let mut next = self.clone();
        for op in ops {
            match op {
                TaskOp::Set { task, new } => {
                    let mut task = (**task).clone();
                    if *new && next.task(&task.id).is_some() {
                        bail!(tr("任务编号已存在，请重试"));
                    }
                    task.align(next.task(&task.id));
                    if let Some(old) = next.task(&task.id)
                        && task.rev != 0
                        && task.rev != old.rev
                    {
                        bail!(tr("任务已在别处修改，请关闭后重新打开"));
                    }
                    check(&task)?;
                    task.rules.check().map_err(|why| anyhow::anyhow!(why))?;
                    if !task.dir.is_empty()
                        && next.tasks.iter().any(|other| {
                            other.id != task.id && other.dir.eq_ignore_ascii_case(&task.dir)
                        })
                    {
                        bail!(tr("任务目录已被别的任务使用，请改任务名称"));
                    }
                    match next.task_mut(&task.id) {
                        Some(old) => {
                            let (id, calm) = (
                                task.id.clone(),
                                task.rules.retry.is_none() || old.enabled && !task.enabled,
                            );
                            task.rev = old.rev;
                            if task != *old {
                                task.rev += 1;
                                *old = task;
                            }
                            // 不再重试了、暂停了的，等着的也不跑了
                            if calm {
                                next.drop_retries(&id);
                            }
                        }
                        None => {
                            // 带着修订号却找不到：已经被别处删了，不能再建回来
                            if task.rev != 0 {
                                bail!(tr("任务已在别处删除，请关闭后重新打开"));
                            }
                            task.rev = 1;
                            next.tasks.push(task);
                        }
                    }
                }
                TaskOp::Remove { id } => {
                    if next.task(id).is_none() {
                        bail!("{}", tf!("任务 {id} 不存在", id));
                    }
                    next.tasks.retain(|task| task.id != *id);
                    next.runs.retain(|run| run.task != *id);
                    next.drop_retries(id);
                }
                TaskOp::Enable { id, enabled } => {
                    let task = next
                        .task_mut(id)
                        .with_context(|| tf!("任务 {id} 不存在", id))?;
                    if task.enabled != *enabled {
                        task.enabled = *enabled;
                        task.rev += 1;
                    }
                    // 暂停了：等着的重试也不跑了
                    if !*enabled {
                        next.drop_retries(id);
                    }
                }
                TaskOp::Detach { run } => {
                    // 没选仓库的任务：会话页按仓库分组，放不进去，运行只在任务页里看
                    let task = next
                        .runs
                        .iter()
                        .find(|r| r.id == *run)
                        .and_then(|r| next.task(&r.task));
                    if task.is_some_and(Task::in_task_dir) {
                        bail!(tr("没有仓库的任务，运行不能转为普通会话"));
                    }
                    let run = next.run_mut(run).context(tr("运行记录不存在"))?;
                    if run.detached {
                        continue;
                    }
                    // 终端结束了、接着聊的对话还在：转的是对话
                    if run.ended.is_some() && run.chat.is_some() {
                        run.chat_free = true;
                        continue;
                    }
                    if run.term.is_none() || run.ended.is_some() {
                        bail!(tr("本次运行无活动会话"));
                    }
                    let now = now_secs();
                    run.detached = true;
                    run.ended = Some(now);
                    run.skip_rest();
                    // 还没停下过：用时记到转的时候
                    run.seconds.get_or_insert(now.saturating_sub(run.started));
                }
            }
        }
        let changed = next != *self;
        if changed {
            next.trim_snaps();
            next.version = self.version + 1;
            *self = next;
        }
        Ok(changed)
    }

    /// 任务 `id` 等着的重试不跑了。
    pub fn drop_retries(&mut self, id: &str) {
        self.owed.retain(|one| one.task != id || one.attempt == 0);
        for run in self.runs.iter_mut().filter(|run| run.task == id) {
            run.retry = None;
        }
    }

    /// 运行 `id` 没成、等着的重试不跑了；没有在等的是 false。
    pub fn drop_retry(&mut self, id: &str) -> bool {
        let before = self.owed.len();
        self.owed.retain(|one| one.of != id || id.is_empty());
        if let Some(run) = self.run_mut(id) {
            run.retry = None;
        }
        self.owed.len() != before
    }

    /// 做完了的、运行记录已经没有了的，启动时的任务不再留着。命令还没输完的（[`Self::resumable`]）、失败的那步
    /// 还能重试的留着；步骤给过环境变量的留到 AI 答完：中途断了，接着跑时还要带上。
    pub fn trim_snaps(&mut self) {
        let runs = &self.runs;
        (self.snaps).retain(|snap| {
            (runs.iter()).filter(|run| run.id == snap.run).any(|run| {
                let given = !snap.env.is_empty() && run.stoppable();
                run.unfinished() || run.pending || run.redoable() || given
            })
        });
    }

    /// 命令没输完常驻进程就退出了的运行，记着启动时的任务：接着原来那次开终端，做过的步骤不重做。
    pub fn resumable(&self, run: &Run) -> bool {
        run.pending && run.ended.is_none() && self.snap(&run.id).is_some()
    }

    pub fn snap(&self, run: &str) -> Option<&Snap> {
        self.snaps.iter().find(|snap| snap.run == run)
    }

    /// 先占一个运行记录的编号：等代理时显示的和记下来的是同一个编号，客户端拿它跟到底。
    pub fn reserve_run(&mut self) -> String {
        self.next_run += 1;
        format!("r{}", self.next_run)
    }

    /// 加一条运行记录（放在最前面），返回它的编号（占好了的照用，见 [`Self::reserve_run`]）。每个任务
    /// 的历史（已结束、跳过、失败的）只留最近 [`RUNS_KEPT`] 条；会话还开着的、名下有对话会话的运行
    /// 不裁剪，免得重叠检查、会话归属和工作树清理失去依据。
    pub fn add_run(&mut self, mut run: Run) -> String {
        if run.id.is_empty() {
            run.id = self.reserve_run();
        }
        let id = run.id.clone();
        let task = run.task.clone();
        // 触发器叫的，上一条也因为同样的原因没运行：只留这一条，不然一直在改的文件把历史都挤掉
        let skipped = |one: &Run| one.outcome == Outcome::Skipped && one.trigger == Trigger::Event;
        if skipped(&run) {
            let last = (self.runs.iter()).position(|old| old.task == task && old.id != id);
            if let Some(at) = last.filter(|at| {
                let old = &self.runs[*at];
                skipped(old) && old.reason == run.reason
            }) {
                self.runs.remove(at);
            }
        }
        // 做运行前的步骤时已经有一条了：原地换掉
        if let Some(kept) = self.run_mut(&id) {
            *kept = run;
            self.version += 1;
            return id;
        }
        self.runs.insert(0, run);
        let mut seen = 0;
        self.runs.retain(|run| {
            if run.task != task {
                return true;
            }
            let open = (run.term.is_some() || run.cut) && run.ended.is_none();
            if open || run.own_chat().is_some() || run.unfinished() {
                return true;
            }
            seen += 1;
            seen <= RUNS_KEPT
        });
        self.version += 1;
        id
    }

    /// 有没有启用的、会按时运行的任务，步骤还没做完、等着接着跑的运行：有就不该因为空闲退出。
    pub fn has_scheduled(&self) -> bool {
        !self.owed.is_empty()
            || self.tasks.iter().any(|task| task.enabled && task.timed())
            || self.runs.iter().any(|run| run.unfinished() || run.cut)
    }

    /// 运行 `id` 没成：照任务的规则排一次重试。不用重试了的是 false。
    pub fn owe(&mut self, id: &str, now: u64) -> bool {
        let Some(run) = self.runs.iter().find(|run| run.id == id) else {
            return false;
        };
        let retry = (self.task(&run.task)).and_then(|task| task.rules.retry);
        let Some(retry) = retry.filter(|retry| run.attempt < retry.times && run.retry.is_none())
        else {
            return false;
        };
        let due = now + retry.every;
        let (task, summary, attempt) = (run.task.clone(), run.cause.clone(), run.attempt + 1);
        let run = self.reserve_run();
        self.owed.push(Owed {
            run,
            task,
            summary,
            attempt,
            due,
            of: id.to_string(),
            changed: 0,
        });
        if let Some(run) = self.run_mut(id) {
            run.retry = Some(due);
        }
        true
    }
}

/// 整个换掉任务（[`TaskOp::Set`]）时，发来的客户端（握手的 `client`：`kuai/2.3.1`、`kuai-cli/2.3.1`）
/// 比哪些任务字段早：它不认得那些字段，发来的一定是空的，照旧值留下，不清掉。没报名字、认不出的写法
/// 不动。
pub fn keep_unknown(ops: &mut [TaskOp], file: &TaskFile, client: &str) {
    let Some(version) = client_version(client) else {
        return;
    };
    for op in ops {
        let TaskOp::Set { task, .. } = op else {
            continue;
        };
        let Some(old) = file.task(&task.id) else {
            continue;
        };
        // 运行前检查：2.4.0 加的
        if version < (2, 4, 0) {
            task.check = old.check.clone();
        }
    }
}

/// 不认得就不会写出来的几项（认得的总是写，见 [`Task::job`]）
const LATER: [&str; 6] = ["job", "before", "after", "rules", "runner", "zone"];

/// 发来的 `task.apply`（没解析的）里整个换掉的任务少了 [`LATER`] 里的：发来的一方不认得，照存着的补上。
pub fn fill_absent(params: &mut serde_json::Value, file: &TaskFile) {
    let ops = params.get_mut("ops").and_then(|ops| ops.as_array_mut());
    for op in ops.into_iter().flatten() {
        let Some(task) = op.get_mut("task").and_then(|task| task.as_object_mut()) else {
            continue;
        };
        let Some(old) = (task.get("id").and_then(|id| id.as_str())).and_then(|id| file.task(id))
        else {
            continue;
        };
        if LATER.iter().all(|key| task.contains_key(*key)) {
            continue;
        }
        let old = serde_json::to_value(old).unwrap_or_default();
        for key in LATER {
            if !task.contains_key(key) {
                task.insert(key.to_string(), old[key].clone());
            }
        }
    }
}

/// 握手的 `client` 里的版本号。空的（测试、探测工具这类不报名字的，2.0 起 Kuai 都报）认不出，不动。
pub fn client_version(client: &str) -> Option<(u32, u32, u32)> {
    let (_, version) = client.rsplit_once('/')?;
    let mut parts = version.split(['.', '-', '+']).map(str::parse::<u32>);
    Some((
        parts.next()?.ok()?,
        parts.next()?.ok()?,
        parts.next()?.ok()?,
    ))
}

/// `models.list` 的参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelAsk {
    /// 预设的命令：运行哪个程序（[`Program::with_args`]）、前面设的环境变量
    pub command: String,
    /// 不用存着的，重新读
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refresh: bool,
    /// 上次回的是旧的（[`ModelList::stale`]）：等重读的读完
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wait: bool,
}

/// `models.list` 的回答：一个程序在主机上能用的模型，按程序列的先后。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelList {
    pub models: Vec<ModelInfo>,
    /// 什么时候读的（1970 年以来的秒数）：Codex 是它自己记下模型的时候
    #[serde(default)]
    pub fetched: u64,
    /// 存了一阵的，正在重读：先照这个列，再带 `wait` 问一次换成新的
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stale: bool,
}

/// 一个模型。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInfo {
    /// 填进命令的名字（`gpt-6.2-sol`、`openai/gpt-6.2-sol`、`gemini-4-hydrogen-high`）
    pub id: String,
    /// 程序显示的名字（`GPT-6.2-Sol`、`Gemini 4 Hydrogen (High)`）；没有是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
}

/// `task_trust` 的参数：`repo` 和 `dir` 只给一个，和 [`Task`] 一样。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustAsk {
    /// 预设的命令：运行哪个程序（[`Program::with_args`]）、前面设的环境变量（`CLAUDE_CONFIG_DIR=…`）决定信任记在哪
    pub command: String,
    #[serde(default)]
    pub repo: String,
    /// 任务目录的名字
    #[serde(default)]
    pub dir: String,
    /// 没信任就替它信任
    #[serde(default)]
    pub grant: bool,
}

/// `task_trust` 的回答。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustState {
    /// 程序信任了这个目录没有；None 是看不出来：程序的配置文件还没有（还没在这台主机上运行过，
    /// 第一次运行先要登录），或者这个程序不问
    #[serde(default)]
    pub trusted: Option<bool>,
}

/// `session.dir` 的参数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionDirAsk {
    /// 会话里要运行的命令（预设的）；只开 shell 是空的。认得出是哪家 AI 助手、它会问信任的，就替它
    /// 信任新建的目录
    #[serde(default)]
    pub command: String,
}

/// `session.dir` 的回答。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionDir {
    /// 新建的目录（主机上的写法，和握手时报的主目录一样）
    pub path: String,
}

/// 现在是 1970 年以来的第几秒。
fn now_secs() -> u64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// 检查一个任务能不能存：名字、提示词、仓库、命令不能空，步骤、表达式不能写错。
pub fn check(task: &Task) -> Result<()> {
    if task.id.trim().is_empty() {
        bail!(tr("任务 ID 为空"));
    }
    if task.name.trim().is_empty() {
        bail!(tr("请填写名称"));
    }
    match &task.job {
        Some(job) => {
            if let Some(problem) = job.problem() {
                bail!(problem);
            }
        }
        None if task.prompt.trim().is_empty() => bail!(tr("请填写提示词")),
        None => {}
    }
    match (task.repo.trim().is_empty(), task.dir.is_empty()) {
        (true, true) => bail!(tr("请选择仓库")),
        (false, false) => bail!(tr("指定仓库后不能设置任务目录")),
        (false, true) => {}
        (true, false) => {
            if !dir_name_ok(&task.dir) {
                bail!(
                    "{}",
                    tf!("任务目录名称无效：{dir}", dir = task.dir.as_str())
                );
            }
            if task.worktree.is_some() {
                bail!(tr("无仓库的任务不能在新工作树中运行"));
            }
        }
    }
    for (when, list) in [(When::Before, &task.before), (When::After, &task.after)] {
        if let Some(problem) = list.iter().find_map(|step| step.problem(when)) {
            bail!(problem);
        }
    }
    let trees = (task.before.iter()).filter(|one| one.step == steps::WORKTREE);
    if trees.count() > 1 {
        bail!(tr("只能新建一个工作树"));
    }
    if task.job.is_none() && task.launch.command.trim().is_empty() {
        bail!(tr("预设命令为空"));
    }
    // 自定义的命令里不加模型，填着也不用
    if let Some(problem) = (!task.custom && task.job.is_none())
        .then(|| crate::task::model_problem(&task.model))
        .flatten()
    {
        bail!(problem);
    }
    if let Err(err) = task.schedule.check() {
        bail!("{}", cron_error_text(&err));
    }
    if !task.zone.is_empty() && crate::zone::Zone::named(&task.zone).is_none() {
        bail!("{}", tf!("未知时区：{zone}", zone = task.zone.as_str()));
    }
    // 选了命令提示符（Windows 主机，本机设置里选的）：`opencode run` 收不到提示词。没选的由 kuaid 定
    // （默认是 PowerShell），运行前再查一遍
    let cmd = task.shell.first().is_some_and(|program| {
        let name = program.rsplit(['\\', '/']).next().unwrap_or_default();
        name.to_lowercase().trim_end_matches(".exe") == "cmd"
    });
    if cmd && task.job.is_none() && task.launch.unreachable_in(crate::task::Shell::Cmd) {
        bail!(tr(CMD_NO_PROMPT));
    }
    Ok(())
}

/// 命令提示符、有的插件带来的 shell 里给 `opencode run` 传不了提示词（[`crate::task::Launch::unreachable_in`]）。
pub const CMD_NO_PROMPT: &str =
    crate::i18n::tr_key("此 shell 中无法给 opencode run 传提示词，请改用 PowerShell 或不指定模型");

/// 表达式写错了的说明，界面上也用它。
pub fn cron_error_text(err: &crate::schedule::CronError) -> String {
    use crate::schedule::CronError;
    const NAMES: [&str; 5] = ["分", "时", "日", "月", "周"];
    match err {
        CronError::Fields(count) => tf!(
            "表达式须为五段（分 时 日 月 周），现在是 {count} 段",
            count = count.to_string()
        ),
        CronError::Field { index, text } => tf!(
            "表达式的第 {n} 段（{name}）有误：{text}",
            n = (index + 1).to_string(),
            name = tr(NAMES[(*index).min(4)]),
            text = text.as_str()
        ),
    }
}

/// 读任务文件。没有就是空的；坏了读上一份，也坏了就从空的开始，坏的那份改名留着。
/// 读不了（不是没有，也不是坏了；升级交接时旧的 kuaid 正在换文件，Windows 上会一时打不开）多试
/// 几次，还是读不了就空着、不许存盘（[`TaskFile::unreadable`]）：拿上一份顶着再存，会把读不到的
/// 任务冲掉。
pub fn load(path: &Path) -> TaskFile {
    let io = |err: &anyhow::Error| err.downcast_ref::<std::io::Error>().is_some();
    let unreadable = |err: &anyhow::Error| TaskFile {
        unreadable: Some(format!("{err:#}")),
        ..Default::default()
    };
    let backup = || match read(&path.with_file_name(BACKUP)) {
        Ok(file) => file.unwrap_or_default(),
        Err(err) if io(&err) => {
            eprintln!("{err:#}");
            unreadable(&err)
        }
        Err(_) => TaskFile::default(),
    };
    let mut tries = 0;
    let first = loop {
        match read(path) {
            Err(err) if io(&err) && tries < 5 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            other => break other,
        }
    };
    let mut file = match first {
        Ok(Some(file)) => file,
        Ok(None) => backup(),
        Err(err) if io(&err) => {
            eprintln!("{err:#}");
            return unreadable(&err);
        }
        Err(err) => {
            eprintln!("{err:#}");
            let _ = std::fs::rename(path, path.with_extension("json.broken"));
            backup()
        }
    };
    for task in &mut file.tasks {
        // 旧版本存的任务没有修订号：从 1 起，保存时才查得出别处改过（从上一份读的也一样）
        task.rev = task.rev.max(1);
        // 旧版本存的「在新工作树中运行」「运行前检查」转成步骤
        task.align(None);
    }
    file
}

/// 任务文件 `path` 的上一份（保存时留下的）；没有、读不出是空的。
pub fn load_backup(path: &Path) -> TaskFile {
    read(&path.with_file_name(BACKUP))
        .ok()
        .flatten()
        .unwrap_or_default()
}

fn read(path: &Path) -> Result<Option<TaskFile>> {
    let text = match std::fs::read(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(err).with_context(|| tf!("无法读取 {path}", path = path.display()));
        }
    };
    serde_json::from_slice(&text)
        .map(Some)
        .with_context(|| tf!("{path} 格式错误", path = path.display()))
}

/// 写任务文件：先写临时文件再改名，原来那份留作上一份。主机的钟不存。启动时读不了的不存。
pub fn save(path: &Path, file: &TaskFile) -> Result<()> {
    if let Some(why) = &file.unreadable {
        bail!("{why}");
    }
    let dir = path.parent().context(tr("状态文件的路径无效"))?;
    std::fs::create_dir_all(dir).with_context(|| tf!("无法创建 {path}", path = dir.display()))?;
    let mut file = file.clone();
    file.clock = None;
    let text = serde_json::to_string_pretty(&file)?;
    // 任务的命令里可能有令牌：同状态文件，只有自己能读
    crate::store::replace_private(path, text.as_bytes(), &path.with_file_name(BACKUP))
}

/// 工作树的目录名和分支名：任务名里路径和分支名用不了的字符换成横线，后面加运行的月日和时分
/// （`夜间测试与修复-1127-0200`）。
pub fn worktree_name(task_name: &str, at: &Wall) -> String {
    format!(
        "{}-{:02}{:02}-{:02}{:02}",
        safe_name(task_name),
        at.month,
        at.day,
        at.hour,
        at.minute
    )
}

/// 没选仓库的任务运行的目录名（kuaid 的 `~/.kuai/tasks/` 下的）：和工作树一样把任务名
/// 里路径用不了的字符换成横线，不加时间；和 `taken`（这台主机上别的任务的）重了的加 `-2`、`-3`
/// （不分大小写，Windows 上是同一个目录）。Windows 的设备名（`con`、`nul` 这些）后面加 `-task`。
pub fn task_dir_name(task_name: &str, taken: &[&str]) -> String {
    let mut base = safe_name(task_name);
    if is_device_name(&base) {
        base.push_str("-task");
    }
    spare_dir_name(&base, |name| {
        taken.iter().any(|t| t.eq_ignore_ascii_case(name))
    })
}

/// `base` 有人占着就加 `-2`、`-3`，直到没人占着。
pub fn spare_dir_name(base: &str, used: impl Fn(&str) -> bool) -> String {
    (1..1000)
        .map(|n| match n {
            1 => base.to_string(),
            n => format!("{base}-{n}"),
        })
        .find(|name| !used(name))
        .unwrap_or_else(|| base.to_string())
}

/// 任务目录的名字能不能用：只有一层、不以点开头、没有路径里用不了的字符、不是 Windows 的设备名。
pub fn dir_name_ok(dir: &str) -> bool {
    let bad = |c: char| {
        c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
    };
    !dir.is_empty()
        && dir.chars().count() <= 80
        && !dir.starts_with('.')
        && !dir.ends_with([' ', '.'])
        && !dir.chars().any(bad)
        && !is_device_name(dir)
}

/// Windows 上不能当文件名的设备名（不分大小写，带后缀的也不行：`nul.txt`）。
fn is_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).to_ascii_lowercase();
    let numbered = stem.len() == 4
        && (stem.starts_with("com") || stem.starts_with("lpt"))
        && matches!(stem.as_bytes()[3], b'1'..=b'9');
    numbered || matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
}

/// 任务名里路径和分支名用不了的字符换成横线（连着的算一个，头尾的去掉），最多 40 个字；剩下空的
/// 是 `task`。
fn safe_name(task_name: &str) -> String {
    let mut name = String::new();
    for c in task_name.trim().chars() {
        let bad = c.is_whitespace()
            || c.is_control()
            || matches!(
                c,
                '/' | '\\'
                    | ':'
                    | '*'
                    | '?'
                    | '"'
                    | '<'
                    | '>'
                    | '|'
                    | '~'
                    | '^'
                    | '['
                    | ']'
                    | '@'
                    | '{'
                    | '}'
                    | '.'
            );
        let c = if bad { '-' } else { c };
        if c == '-' && (name.is_empty() || name.ends_with('-')) {
            continue;
        }
        name.push(c);
    }
    let name = name.trim_end_matches('-');
    match name.chars().count() {
        0 => "task".to_string(),
        n if n > 40 => name
            .chars()
            .take(40)
            .collect::<String>()
            .trim_end_matches('-')
            .to_string(),
        _ => name.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedule::Time;
    use crate::task::{PromptVia, compose};

    #[test]
    fn 运行环境_插件的种类在主机上运行() {
        let mut task = task("t1");
        task.runner = Some(crate::runners::Picked {
            runner: "box/docker".into(),
            ..Default::default()
        });
        assert!(task.runner_in(&[]).is_some());
        task.job = Some(Job::command("make"));
        assert!(task.runner_in(&[]).is_some());
        // 编辑框里没有这一栏，以前存着的也不算
        task.job = Some(Job {
            job: "web/http".into(),
            ..Job::default()
        });
        assert_eq!(task.runner_in(&[]), None);
    }

    #[test]
    fn 触发器一栏_选了填了收成任务挂着的_插件不在的原样留着() {
        let got: Triggers = serde_json::from_value(serde_json::json!({
            "triggers": [{
                "plugin": "triggers-official", "id": "file", "name": "文件有改动",
                "fields": [{ "id": "path", "label": "文件或目录", "required": true }],
            }],
            "errors": { "k1": "目录不存在" },
        }))
        .unwrap();
        let draft = got.draft(None);
        assert_eq!((draft.key.as_str(), draft.choices.len()), ("", 1));
        let key = "triggers-official/file";
        assert_eq!(got.build("", &Default::default(), None), Ok(None));
        assert_eq!(
            got.build(key, &Default::default(), None),
            Err("请填写「文件或目录」".to_string())
        );
        let typed = [("path".to_string(), " ~/app ".to_string())].into();
        let on = got.build(key, &typed, None).unwrap().unwrap();
        assert_eq!(on.key(), key);
        assert_eq!(got.draft(Some(&on)).choices[0].cells[0].text, "~/app");
        let mut one = task("k1");
        assert_eq!(got.look(&one), None);
        one.on = Some(on);
        assert_eq!(
            got.look(&one),
            Some(TriggerLook {
                text: "文件有改动 · ~/app".into(),
                error: "目录不存在".into(),
            })
        );
        // 提供它的插件不在：列着，不动它就原样留着
        let gone = On {
            plugin: "mine".into(),
            trigger: "mail".into(),
            params: Default::default(),
        };
        let draft = got.draft(Some(&gone));
        assert_eq!(
            (draft.key.as_str(), draft.choices[1].name.as_str()),
            ("mine/mail", "mail（不可用）")
        );
        assert_eq!(
            got.build("mine/mail", &Default::default(), Some(&gone)),
            Ok(Some(gone.clone()))
        );
        assert!(got.build("mine/mail", &Default::default(), None).is_err());
    }

    fn task(id: &str) -> Task {
        Task {
            id: id.into(),
            name: "每日提交评审".into(),
            prompt: "评审昨天合并到 main 的提交".into(),
            repo: "/home/me/mochi-api".into(),
            dir: String::new(),
            worktree: None,
            trust: false,
            preset: PresetRef {
                id: "claude".into(),
                name: "Claude Code".into(),
                icon: "claude-code".into(),
                hue: None,
                command: "claude".into(),
            },
            model: "fable".into(),
            effort: "high".into(),
            confirm: Confirm::ReadOnly,
            launch: compose(
                "claude",
                Some(Program::CLAUDE),
                "fable",
                "high",
                Confirm::ReadOnly,
            ),
            custom: false,
            shell: Vec::new(),
            schedule: Schedule::Daily {
                time: Time::new(9, 0),
            },
            zone: String::new(),
            check: String::new(),
            job: None,
            before: Vec::new(),
            after: Vec::new(),
            rules: Default::default(),
            enabled: true,
            missed: Missed::CatchUp,
            overlap: Overlap::Skip,
            keep: 3,
            notify_done: false,
            rev: 0,
            on: None,
            runner: None,
        }
    }

    #[test]
    fn 工作树和检查两格跟着步骤走_只认得格子的改了也算() {
        let keys = |task: &Task| -> Vec<String> {
            (task.before.iter())
                .map(|one| one.step.trim_start_matches("kuai/").to_string())
                .collect()
        };
        // 旧的存下来的：转成步骤，先检查再建工作树，两格不变
        let mut kept = task("a");
        kept.check = "test -f ready".into();
        kept.worktree = Some(WorktreeBase::Remote);
        let wanted = (kept.check.clone(), kept.worktree);
        kept.align(None);
        assert_eq!(keys(&kept), ["check", "worktree"]);
        assert_eq!((kept.check.clone(), kept.worktree), wanted);
        assert_eq!(kept.before[1].base(), WorktreeBase::Remote);
        let again = kept.clone();
        kept.align(Some(&again));
        assert_eq!(kept, again, "转好了的不再动");
        // 只认得格子的：步骤原样带回来，改的是格子
        let mut sent = kept.clone();
        sent.before.push(Step::command("npm ci"));
        let stored = sent.clone();
        sent.check = String::new();
        sent.worktree = Some(WorktreeBase::Head);
        sent.align(Some(&stored));
        assert_eq!(keys(&sent), ["worktree", "command"]);
        assert_eq!(sent.before[0].base(), WorktreeBase::Head);
        // 改步骤的：格子跟着
        let mut sent = stored.clone();
        sent.before.retain(|one| one.step != steps::WORKTREE);
        sent.before[0] = Step::check("true");
        sent.align(Some(&stored));
        assert_eq!((sent.check.as_str(), sent.worktree), ("true", None));
        // 新建的两边都写了：照步骤的
        let mut fresh = task("b");
        fresh.check = "one".into();
        fresh.before = vec![Step::command("npm ci"), Step::check("two")];
        fresh.align(None);
        assert_eq!((fresh.check.as_str(), fresh.before.len()), ("two", 2));
    }

    #[test]
    fn 不认得步骤的客户端发来的_照存着的补上() {
        let mut file = TaskFile::default();
        let mut kept = task("a");
        kept.after = vec![Step::command("npm test")];
        kept.job = Some(Job::command("make"));
        file.apply(&[TaskOp::Set {
            task: Box::new(kept),
            new: true,
        }])
        .unwrap();
        let mut sent = serde_json::json!({ "ops": [
            { "op": "set", "task": task("a") },
            { "op": "set", "task": task("b") },
            { "op": "remove", "id": "a" },
        ]});
        let old = sent["ops"][0]["task"].as_object_mut().unwrap();
        old.remove("job");
        old.remove("after");
        old.insert("before".into(), serde_json::json!([]));
        fill_absent(&mut sent, &file);
        let task = &sent["ops"][0]["task"];
        assert_eq!(task["after"][0]["values"]["line"], "npm test");
        assert_eq!(task["job"]["job"], steps::COMMAND);
        assert_eq!(task["before"], serde_json::json!([]), "写了的照写的");
        assert_eq!(sent["ops"][1]["task"]["after"], serde_json::json!([]));
    }

    #[test]
    fn 命令类的不用提示词和预设_步骤写错了存不了() {
        let _zh = crate::i18n::scoped(Some(crate::i18n::Lang::Zh));
        let mut one = task("a");
        one.prompt.clear();
        one.launch.command.clear();
        assert!(check(&one).is_err());
        one.job = Some(Job::command("make"));
        check(&one).unwrap();
        assert!(one.direct() && !one.stays() && one.program().is_none());
        assert_eq!(one.program_command(), "make");
        one.job = Some(Job::command(""));
        assert_eq!(check(&one).unwrap_err().to_string(), "请填写命令");
        let mut one = task("a");
        assert!(!one.direct());
        one.after = vec![Step::command("npm test")];
        check(&one).unwrap();
        assert!(!one.direct(), "AI 程序答完不退出");
        one.after.push(Step::worktree(WorktreeBase::Head));
        assert!(check(&one).is_err());
        one.after.pop();
        one.before = vec![Step::worktree(WorktreeBase::Head); 2];
        assert_eq!(check(&one).unwrap_err().to_string(), "只能新建一个工作树");
    }

    #[test]
    fn 步骤没做完的运行_算运行中_不裁掉_启动时的任务留着() {
        let step = |when, state| StepRun {
            when,
            state,
            ..StepRun::default()
        };
        let mut run = Run {
            id: "r1".into(),
            task: "a".into(),
            outcome: Outcome::Waiting,
            steps: vec![
                step(When::Before, StepState::Running),
                step(When::After, StepState::Waiting),
            ],
            ..Run::default()
        };
        let state = |run: &Run| run_state(run, None, None, true);
        assert_eq!(state(&run), RunState::Running);
        let mut file = TaskFile::default();
        file.apply(&[TaskOp::Set {
            task: Box::new(task("a")),
            new: true,
        }])
        .unwrap();
        file.add_run(run.clone());
        file.snaps.push(Snap {
            run: "r1".into(),
            task: task("a"),
            env: Vec::new(),
            reply: String::new(),
        });
        for n in 2..70 {
            file.add_run(Run {
                id: format!("r{n}"),
                task: "a".into(),
                outcome: Outcome::Skipped,
                ..Run::default()
            });
        }
        file.trim_snaps();
        assert_eq!(file.runs.len(), RUNS_KEPT + 1);
        assert!(file.snap("r1").is_some());
        // 任务自己不按时运行，步骤还在做：不空闲退出
        file.tasks[0].enabled = false;
        assert!(file.has_scheduled());
        // 步骤做完、开了终端，命令还没输完就断了：启动时的任务留着，回到还没开终端的样子
        let mut cut = Run {
            outcome: Outcome::Started,
            term: Some("t1".into()),
            term_at: 7,
            pending: true,
            worktree: Some("/w".into()),
            attempt: 2,
            ..run.clone()
        };
        cut.steps[0].state = StepState::Ok;
        *file.run_mut("r1").unwrap() = cut.clone();
        file.trim_snaps();
        assert!(file.resumable(&cut));
        cut.reopen();
        assert_eq!(cut.outcome, Outcome::Waiting);
        assert!(cut.unfinished() && !cut.pending && cut.term.is_none() && cut.term_at == 0);
        assert_eq!((cut.worktree.as_deref(), cut.attempt), (Some("/w"), 2));
        assert_eq!(cut.steps[0].state, StepState::Ok);
        *file.run_mut("r1").unwrap() = run.clone();
        // 终端结束了、运行后的步骤还没做完：还在运行
        run.outcome = Outcome::Started;
        run.steps[0].state = StepState::Ok;
        run.ended = Some(9);
        run.end = Some(End::Ok);
        assert_eq!(state(&run), RunState::Running);
        file.add_run(run.clone());
        assert_eq!(file.runs.len(), RUNS_KEPT + 1, "原地换掉，不多一条");
        run.steps[1].state = StepState::Failed;
        run.end = Some(End::Step);
        assert_eq!(state(&run), RunState::StepFailed);
        assert!(!run.unfinished());
        // 失败的那步还能重试：启动时的任务留着
        *file.run_mut("r1").unwrap() = run.clone();
        file.trim_snaps();
        assert!(file.snap("r1").is_some());
        let mut again = run.clone();
        again.steps[1].message = "推不上去".into();
        again.steps[1].seconds = Some(3);
        again.reason = "推不上去".into();
        assert!(again.redoable());
        again.redo();
        assert!(again.unfinished() && !again.redoable() && again.reason.is_empty());
        assert_eq!(again.steps[0], run.steps[0]);
        assert_eq!(again.steps[1], step(When::After, StepState::Waiting));
        assert_eq!(state(&again), RunState::Running);
        // 运行前的一步失败的没得接着做，整次重来
        again.steps[0].state = StepState::Failed;
        again.steps[1].state = StepState::Skipped;
        again.end = Some(End::Step);
        assert!(!again.redoable());
        *file.run_mut("r1").unwrap() = again;
        file.trim_snaps();
        assert!(file.snaps.is_empty());
        assert!(!file.has_scheduled());
        for (end, wanted) in [
            (End::Ok, RunState::Ended),
            (End::Failed, RunState::RunFailed),
            (End::Timeout, RunState::Timeout),
            (End::Interrupted, RunState::Interrupted),
        ] {
            run.end = Some(end);
            assert_eq!(state(&run), wanted);
        }
        run.stopped = true;
        assert_eq!(state(&run), RunState::Stopped);
        assert!(!RunState::Stopped.needs_hand() && RunState::Stopped.over());
        run.stopped = false;
        // 运行前就失败的：没开过终端
        run.outcome = Outcome::Failed;
        run.end = Some(End::Step);
        assert_eq!(state(&run), RunState::StepFailed);
        assert!(RunState::StepFailed.needs_hand());
    }

    #[test]
    fn 断了等着接着跑的_算运行中_停得下来_不空闲退出_给过的环境变量留着() {
        let mut run = Run {
            id: "r1".into(),
            task: "a".into(),
            term: Some("t1".into()),
            term_at: 7,
            seconds: Some(30),
            limit: Some(Limited::default()),
            asked: "运行 make".into(),
            deadline: Some(9),
            ..Run::default()
        };
        let state = |run: &Run, online| run_state(run, None, None, online);
        assert_eq!(state(&run, true), RunState::Ended);
        run.sever();
        assert!(run.cut && run.term.is_none() && run.term_at == 0 && run.seconds.is_none());
        assert!(run.limit.is_none() && run.deadline.is_none() && run.asked.is_empty());
        assert_eq!(state(&run, true), RunState::Running);
        assert_eq!(state(&run, false), RunState::Unknown);
        assert!(run.stoppable() && !run.ruled() && !run.unfinished());
        assert!(!run.enterable(RunState::Running), "还没有终端可进");

        let snap = |env: &[(&str, &str)]| Snap {
            run: "r1".into(),
            task: task("a"),
            env: (env.iter())
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect(),
            reply: String::new(),
        };
        let mut file = TaskFile {
            runs: vec![run.clone()],
            snaps: vec![snap(&[("PORT", "3000")])],
            ..TaskFile::default()
        };
        assert!(file.has_scheduled());
        file.trim_snaps();
        assert!(file.snap("r1").is_some(), "接着跑时还要带上");
        // 跑完了
        run = Run {
            end: Some(End::Ok),
            cut: false,
            cuts: 1,
            term: Some("t2".into()),
            ..run
        };
        *file.run_mut("r1").unwrap() = run;
        file.trim_snaps();
        assert!(file.snap("r1").is_none() && !file.has_scheduled());
        // 步骤什么都没给的，开了终端就不留
        (file.run_mut("r1").unwrap()).end = None;
        file.snaps = vec![snap(&[])];
        file.trim_snaps();
        assert!(file.snaps.is_empty());
    }

    #[test]
    fn 新建_改_暂停_删除() {
        let mut file = TaskFile::default();
        assert!(
            file.apply(&[TaskOp::Set {
                task: Box::new(task("a")),
                new: false,
            }])
            .unwrap()
        );
        assert_eq!(file.version, 1);
        assert!(file.has_scheduled());
        // 一样的再存一遍不算改动
        assert!(
            !file
                .apply(&[TaskOp::Set {
                    task: Box::new(task("a")),
                    new: false,
                }])
                .unwrap()
        );
        assert_eq!(file.version, 1);
        let mut renamed = task("a");
        renamed.name = "评审".into();
        assert!(
            file.apply(&[TaskOp::Set {
                task: Box::new(renamed),
                new: false,
            }])
            .unwrap()
        );
        assert_eq!(file.tasks.len(), 1);
        assert_eq!(file.tasks[0].name, "评审");
        file.apply(&[TaskOp::Enable {
            id: "a".into(),
            enabled: false,
        }])
        .unwrap();
        assert!(!file.has_scheduled());
        file.add_run(Run {
            task: "a".into(),
            ..Default::default()
        });
        assert!(file.apply(&[TaskOp::Remove { id: "a".into() }]).unwrap());
        assert!(file.tasks.is_empty());
        assert!(file.runs.is_empty(), "删任务连同运行记录");
    }

    #[test]
    fn 做不了的整串都不算() {
        let mut file = TaskFile::default();
        let mut bad = task("b");
        bad.prompt = "  ".into();
        let err = file
            .apply(&[
                TaskOp::Set {
                    task: Box::new(task("a")),
                    new: false,
                },
                TaskOp::Set {
                    task: Box::new(bad),
                    new: false,
                },
            ])
            .unwrap_err();
        assert_eq!(err.to_string(), "请填写提示词");
        assert_eq!(file, TaskFile::default());
        assert!(file.apply(&[TaskOp::Remove { id: "x".into() }]).is_err());
        let mut cron = task("c");
        cron.schedule = Schedule::Cron {
            expr: "0 25 * * *".into(),
        };
        let err = file
            .apply(&[TaskOp::Set {
                task: Box::new(cron),
                new: false,
            }])
            .unwrap_err();
        assert_eq!(err.to_string(), "表达式的第 2 段（时）有误：25");
        // 手动的不算按时运行
        let mut manual = task("m");
        manual.schedule = Schedule::Manual;
        file.apply(&[TaskOp::Set {
            task: Box::new(manual),
            new: false,
        }])
        .unwrap();
        assert!(!file.has_scheduled());
    }

    #[test]
    fn 接着聊的对话算这次运行的_转成普通会话后不算() {
        use crate::agent::Status;
        let mut file = TaskFile::default();
        file.apply(&[TaskOp::Set {
            task: Box::new(task("a")),
            new: false,
        }])
        .unwrap();
        let id = file.add_run(Run {
            task: "a".into(),
            term: Some("t1".into()),
            ended: Some(10),
            chat: Some("a1".into()),
            ..Default::default()
        });
        let run = file.runs[0].clone();
        assert_eq!(run.own_chat(), Some("a1"));
        // 对话在等确认、在回答的照它；答完了、不在列表里的仍是已完成
        let at = |chat| run_state(&run, None, chat, true);
        assert_eq!(at(Some(Status::Waiting)), RunState::Asking);
        assert_eq!(at(Some(Status::Running)), RunState::Running);
        assert_eq!(at(Some(Status::Idle)), RunState::Ended);
        assert_eq!(at(None), RunState::Ended);
        assert!(attention(&file, &run, RunState::Asking));
        // 名下有对话的运行不裁剪
        for _ in 0..RUNS_KEPT + 5 {
            file.add_run(Run {
                task: "a".into(),
                outcome: Outcome::Skipped,
                ..Default::default()
            });
        }
        assert!(file.runs.iter().any(|run| run.id == id));
        // 转成普通会话：终端结束了的转的是对话，之后不算这次运行的，状态也不跟它
        assert!(file.apply(&[TaskOp::Detach { run: id.clone() }]).unwrap());
        let run = file.runs.iter().find(|run| run.id == id).unwrap().clone();
        assert!(run.chat_free && !run.detached);
        assert_eq!(run.own_chat(), None);
        assert_eq!(
            run_state(&run, None, Some(Status::Waiting), true),
            RunState::Ended
        );
        assert!(!file.apply(&[TaskOp::Detach { run: id.clone() }]).unwrap());
        // 之后照常裁剪
        file.add_run(Run {
            task: "a".into(),
            outcome: Outcome::Skipped,
            ..Default::default()
        });
        assert!(!file.runs.iter().any(|run| run.id == id));
    }

    #[test]
    fn 运行的状态_钩子优先_正常跑完的不要人处理() {
        use crate::protocol::HookState;
        use crate::session_state::TermState;
        let started = Run {
            term: Some("t1".into()),
            ..Default::default()
        };
        let look = |state, hook, seen| Some(RunLook { state, hook, seen });
        let at = |term| run_state(&started, term, None, true);
        assert_eq!(
            at(look(TermState::Waiting, Some(HookState::Asking), false)),
            RunState::Asking
        );
        assert_eq!(
            at(look(TermState::Quiet, Some(HookState::Done), true)),
            RunState::Done
        );
        assert_eq!(
            at(look(TermState::Waiting, Some(HookState::Done), false)),
            RunState::Done
        );
        assert_eq!(
            at(look(TermState::Running, Some(HookState::Working), false)),
            RunState::Running
        );
        // 没有钩子：静默没看过的可能还在想，算运行中；待查看、看过的、回到提示符的算跑完
        assert_eq!(at(look(TermState::Quiet, None, false)), RunState::Running);
        assert_eq!(at(look(TermState::Quiet, None, true)), RunState::Done);
        assert_eq!(at(look(TermState::Waiting, None, false)), RunState::Done);
        assert_eq!(at(look(TermState::Idle, None, false)), RunState::Done);
        assert_eq!(
            at(look(TermState::Unknown, Some(HookState::Asking), false)),
            RunState::Unknown
        );
        // 终端不在列表里：连着是结束了，没连着不知道
        assert_eq!(run_state(&started, None, None, true), RunState::Ended);
        assert_eq!(run_state(&started, None, None, false), RunState::Unknown);
        let failed = Run {
            outcome: Outcome::Failed,
            ..Default::default()
        };
        assert_eq!(run_state(&failed, None, None, true), RunState::Failed);
        let need: Vec<bool> = [
            RunState::Asking,
            RunState::Failed,
            RunState::Done,
            RunState::Ended,
        ]
        .iter()
        .map(|state| state.needs_hand())
        .collect();
        assert_eq!(need, [true, true, false, false]);
    }

    #[test]
    fn 要人处理的_启动失败只算最近一次() {
        let mut file = TaskFile::default();
        file.tasks.push(task("t1"));
        let run = |id: &str, outcome| Run {
            id: id.into(),
            task: "t1".into(),
            outcome,
            ..Default::default()
        };
        file.runs = vec![run("r2", Outcome::Failed), run("r1", Outcome::Failed)];
        let (latest, older) = (file.runs[0].clone(), file.runs[1].clone());
        assert!(attention(&file, &latest, RunState::Failed));
        assert!(!attention(&file, &older, RunState::Failed), "之后又运行过");
        assert!(attention(&file, &older, RunState::Asking));
        assert!(!attention(&file, &latest, RunState::Done));
        file.tasks[0].enabled = false;
        assert!(!attention(&file, &latest, RunState::Failed), "暂停了");
    }

    #[test]
    fn 继续对话_认出程序和会话号才接得上() {
        let mut run = Run {
            program: "claude".into(),
            resume: Some("6f1c2a9e-1111-2222-3333-444455556666".into()),
            ..Default::default()
        };
        assert_eq!(
            continue_target(&run).map(|(agent, _)| agent),
            Ok(Program::CLAUDE)
        );
        assert_eq!(run.talk(), Some(Program::CLAUDE));
        run.program = "opencode".into();
        assert!(continue_target(&run).is_ok() && run.talk().is_some());
        // 没有 agent 实现的开终端接着，读不出对话
        run.program = "agy".into();
        assert!(continue_target(&run).is_ok() && run.talk().is_none());
        run.program = "claude".into();
        run.resume = Some("bad id; rm".into());
        assert!(continue_target(&run).is_err());
        run.program = "vim".into();
        assert!(continue_target(&run).is_err());

        // 插件带来的程序：会话号是插件认的
        let id = "demo/task-robot".to_string();
        let hosted = crate::program::Hosted {
            extra: vec![crate::program::Defined {
                id: id.clone(),
                name: "Robot".into(),
                bins: vec!["task-robot".into()],
                ..Default::default()
            }],
            chats: vec![id],
            ..Default::default()
        };
        crate::program::hosted("host-tasks", &hosted);
        run.program = "task-robot".into();
        assert!(continue_target(&run).is_err(), "没认出会话号");
        run.resume = Some("6f1c2a9e-1111-2222-3333-444455556666".into());
        assert!(continue_target(&run).is_ok() && run.talk().is_some());
    }

    #[test]
    fn 结束的运行_全屏的程序显示对话_别的能切换着看() {
        let run = |screen, full_screen| Run {
            program: "claude".into(),
            resume: Some("6f1c2a9e-1111-2222-3333-444455556666".into()),
            screen,
            full_screen,
            ..Default::default()
        };
        // 主屏的先看画面，能换成对话
        let main = run(true, false);
        assert!(main.transcript(false).is_none() && main.transcript(true).is_some());
        assert!(main.switches());
        // 全屏的只剩最后一屏，画面没存下的什么都没有：都没得选
        for only in [run(true, true), run(false, false)] {
            assert_eq!(only.transcript(false), Some(Program::CLAUDE));
            assert!(!only.switches());
        }
        // 读不出对话的照旧是画面
        let vim = Run {
            program: "vim".into(),
            ..run(true, true)
        };
        assert!(vim.transcript(true).is_none() && !vim.switches());
    }

    #[test]
    fn 转为普通会话_运行记成结束_会话不算任务的了() {
        let mut file = TaskFile::default();
        file.apply(&[TaskOp::Set {
            task: Box::new(task("a")),
            new: false,
        }])
        .unwrap();
        let started = now_secs() - 90;
        let open = file.add_run(Run {
            task: "a".into(),
            started,
            term: Some("t3".into()),
            ..Default::default()
        });
        let stopped = file.add_run(Run {
            task: "a".into(),
            started,
            term: Some("t4".into()),
            seconds: Some(40),
            ..Default::default()
        });
        let version = file.version;
        assert!(
            file.apply(&[
                TaskOp::Detach { run: open.clone() },
                TaskOp::Detach {
                    run: stopped.clone()
                },
            ])
            .unwrap()
        );
        assert_eq!(file.version, version + 1);
        let run = file.runs.iter().find(|run| run.id == open).unwrap();
        assert!(run.detached);
        let ended = run.ended.expect("记成结束");
        assert!(ended >= started + 90);
        assert_eq!(
            run.seconds,
            Some(ended - started),
            "没停下过的用时记到转的时候"
        );
        assert_eq!(run.term.as_deref(), Some("t3"), "会话还是那一个");
        let run = file.runs.iter().find(|run| run.id == stopped).unwrap();
        assert_eq!(run.seconds, Some(40), "停下过的用时不动");
        // 再转一遍不算改动
        assert!(!file.apply(&[TaskOp::Detach { run: open }]).unwrap());
        // 已经结束的、没开终端的、不存在的转不了
        let ended = file.add_run(Run {
            task: "a".into(),
            term: Some("t5".into()),
            ended: Some(started),
            ..Default::default()
        });
        let skipped = file.add_run(Run {
            task: "a".into(),
            outcome: Outcome::Skipped,
            ..Default::default()
        });
        for run in [ended, skipped] {
            let err = file.apply(&[TaskOp::Detach { run }]).unwrap_err();
            assert_eq!(err.to_string(), "本次运行无活动会话");
        }
        let err = file
            .apply(&[TaskOp::Detach { run: "r99".into() }])
            .unwrap_err();
        assert_eq!(err.to_string(), "运行记录不存在");
        // 存成的样子：没转的不写这一项
        let json = serde_json::to_string(&TaskOp::Detach { run: "r1".into() }).unwrap();
        assert_eq!(json, r#"{"op":"detach","run":"r1"}"#);
        assert!(
            !serde_json::to_string(&Run::default())
                .unwrap()
                .contains("detached")
        );
        assert!(
            !serde_json::to_string(&task("a"))
                .unwrap()
                .contains("custom")
        );
    }

    #[test]
    fn 运行记录_新的在前_每个任务留五十条() {
        let mut file = TaskFile::default();
        for minute in 0..55 {
            for id in ["a", "b"] {
                file.add_run(Run {
                    task: id.into(),
                    at: Wall::new(2026, 11, 27, 9, minute),
                    ..Default::default()
                });
            }
        }
        assert_eq!(file.runs_of("a").count(), RUNS_KEPT);
        assert_eq!(file.runs_of("b").count(), RUNS_KEPT);
        let newest = file.runs_of("a").next().unwrap();
        assert_eq!(newest.at.minute, 54);
        assert_eq!(newest.id, "r109");
        assert_eq!(file.runs_of("a").last().unwrap().at.minute, 5);
    }

    #[test]
    fn 存盘不带主机的钟_读回来一样() {
        let dir = std::env::temp_dir().join(format!("kuai-tasks-test-{}", std::process::id()));
        let path = dir.join(FILE);
        let mut file = TaskFile::default();
        file.apply(&[TaskOp::Set {
            task: Box::new(task("a")),
            new: false,
        }])
        .unwrap();
        file.add_run(Run {
            task: "a".into(),
            at: Wall::new(2026, 11, 27, 9, 0),
            term: Some("t3".into()),
            worktree: Some("/home/me/mochi-api.worktrees/x".into()),
            ..Default::default()
        });
        file.clock = Some(Clock {
            now: Wall::new(2026, 11, 27, 12, 14),
            offset: 0,
            zone: "Etc/UTC".into(),
            ..Default::default()
        });
        save(&path, &file).unwrap();
        let back = load(&path);
        assert_eq!(back.clock, None);
        file.clock = None;
        assert_eq!(back, file);
        // 坏了读上一份
        save(&path, &file).unwrap();
        std::fs::write(&path, "{").unwrap();
        assert_eq!(load(&path), file);
        // 读不了（这里拿目录顶着）：不拿上一份顶着，空着、不许存，原处不动
        let _ = std::fs::remove_file(&path);
        std::fs::create_dir(&path).unwrap();
        let blocked = load(&path);
        assert!(blocked.unreadable.is_some() && blocked.tasks.is_empty());
        assert!(save(&path, &blocked).is_err());
        assert!(path.is_dir());
        let _ = std::fs::remove_dir_all(&dir);
        // 旧文件里没有的字段取默认
        let text = r#"{"tasks":[{"id":"a","name":"n","prompt":"p","repo":"/r",
            "preset":{"name":"Claude Code","command":"claude"},
            "launch":{"command":"claude","prompt":"arg"},
            "schedule":{"kind":"hourly"}}]}"#;
        let old: TaskFile = serde_json::from_str(text).unwrap();
        let task = &old.tasks[0];
        assert!(task.enabled && !task.notify_done);
        assert_eq!(task.keep, 3);
        assert_eq!(task.missed, Missed::CatchUp);
        assert_eq!(task.overlap, Overlap::Skip);
        assert_eq!(task.launch.prompt, PromptVia::Arg);
    }

    #[test]
    fn 模型名有空格的保存不了_自定义命令的不管() {
        let mut bad = task("a");
        bad.model = "Haiku 5.5".into();
        assert!(check(&task("a")).is_ok());
        assert!(check(&bad).is_err());
        bad.custom = true;
        assert!(check(&bad).is_ok());
    }

    #[test]
    fn 主机现在几点从它报的那一刻往后数() {
        let mut clock = Clock {
            now: Wall::new(2026, 11, 27, 23, 59),
            second: 30,
            ..Default::default()
        };
        // 刚收到
        assert_eq!(clock.host_now(), Wall::new(2026, 11, 27, 23, 59));
        // 收到以后过了 45 秒：跨到下一分钟（跨天）
        clock.seen = clock.seen - std::time::Duration::from_secs(45);
        assert_eq!(clock.host_now(), Wall::new(2026, 11, 28, 0, 0));
        // 不报秒的旧 kuaid 按 0 算
        let mut json = serde_json::to_value(&clock).unwrap();
        assert!(json.get("seen").is_none());
        json.as_object_mut().unwrap().remove("second");
        let old: Clock = serde_json::from_value(json).unwrap();
        assert_eq!(old.second, 0);
    }

    /// 纽约 2026 年：3 月 8 日 2 点拨快，11 月 1 日 2 点拨回。
    #[test]
    fn 换夏令时前后的时刻照那时候的时差算() {
        let (fast, back) = (1_772_953_200, 1_793_512_800);
        let clock = Clock {
            offset: -240,
            shifts: vec![
                (1_760_000_000, -240),
                (1_762_063_200, -300),
                (fast, -240),
                (back, -300),
            ],
            ..Default::default()
        };
        assert_eq!(
            clock.wall_at(back as u64 - 60),
            Wall::new(2026, 11, 1, 1, 59)
        );
        assert_eq!(clock.wall_at(back as u64), Wall::new(2026, 11, 1, 1, 0));
        let at = |month, day, hour| clock.offset_for(&Wall::new(2026, month, day, hour, 0));
        assert_eq!((at(3, 7, 9), at(3, 8, 9)), (-300, -240));
        assert_eq!((at(10, 31, 9), at(11, 1, 9)), (-240, -300));
        // 拨快跳过的那一小时
        assert_eq!(at(3, 8, 2), -300);
        // 没给的一直是现在的
        let fixed = Clock {
            offset: 480,
            ..Default::default()
        };
        assert_eq!(fixed.offset_for(&Wall::new(2026, 3, 8, 2, 0)), 480);
        assert_eq!(fixed.wall_at(0), Wall::new(1970, 1, 1, 8, 0));
    }

    #[test]
    fn 时区写成_utc_加几() {
        let clock = |offset| Clock {
            offset,
            ..Default::default()
        };
        assert_eq!(clock(480).offset_text(), "UTC+8");
        assert_eq!(clock(0).offset_text(), "UTC+0");
        assert_eq!(clock(-210).offset_text(), "UTC-3:30");
        assert_eq!(clock(345).offset_text(), "UTC+5:45");
    }

    #[test]
    fn 工作树的名字() {
        let at = Wall::new(2026, 11, 27, 2, 0);
        assert_eq!(
            worktree_name("夜间测试与修复", &at),
            "夜间测试与修复-1127-0200"
        );
        assert_eq!(
            worktree_name(" fix: api/usage v2 ", &at),
            "fix-api-usage-v2-1127-0200"
        );
        assert_eq!(worktree_name("...", &at), "task-1127-0200");
        assert_eq!(
            worktree_name("a~b^c", &Wall::new(2026, 1, 5, 23, 9)),
            "a-b-c-0105-2309"
        );
        let long = "很".repeat(60);
        assert_eq!(
            worktree_name(&long, &at).chars().count(),
            40 + "-1127-0200".len()
        );
    }

    #[test]
    fn 任务目录的名字_和工作树一样去掉符号_重了加序号() {
        assert_eq!(
            task_dir_name("额度窗口 15:15 启动", &[]),
            "额度窗口-15-15-启动"
        );
        assert_eq!(
            task_dir_name(" fix: api/usage v2 ", &[]),
            "fix-api-usage-v2"
        );
        assert_eq!(task_dir_name("...", &[]), "task");
        // 别的任务用着的（不分大小写）
        assert_eq!(task_dir_name("Report", &["report"]), "Report-2");
        assert_eq!(task_dir_name("report", &["report", "report-2"]), "report-3");
        // Windows 的设备名
        assert_eq!(task_dir_name("NUL", &[]), "NUL-task");
        assert_eq!(task_dir_name("com3", &[]), "com3-task");
        assert_eq!(task_dir_name("com0", &[]), "com0");
        // 截到 40 个字以后不留结尾的横线
        let name = format!("{}-b", "a".repeat(39));
        assert_eq!(task_dir_name(&name, &[]), "a".repeat(39));
        // 起出来的都能存
        for name in ["额度窗口 15:15 启动", "...", "NUL", "a/b\\c"] {
            assert!(dir_name_ok(&task_dir_name(name, &[])), "{name}");
        }
    }

    #[test]
    fn 没选仓库的任务_在任务目录里运行() {
        let mut free = task("a");
        free.repo = String::new();
        // 仓库、任务目录都没有
        assert!(check(&free).is_err());
        free.dir = "每日提交评审".into();
        assert!(check(&free).is_ok());
        for bad in ["", "..", ".hidden", "a/b", "a\\b", "c:", "nul", "x."] {
            free.dir = bad.into();
            assert!(check(&free).is_err(), "{bad}");
        }
        free.dir = "ok".into();
        // 没有仓库就没有工作树
        free.worktree = Some(WorktreeBase::Head);
        assert!(check(&free).is_err());
        free.worktree = None;
        // 选了仓库的不带任务目录
        let mut both = task("b");
        both.dir = "ok".into();
        assert!(check(&both).is_err());
        // 运行不能转为普通会话
        let mut file = TaskFile::default();
        file.apply(&[TaskOp::Set {
            task: Box::new(free),
            new: false,
        }])
        .unwrap();
        let run = file.add_run(Run {
            task: "a".into(),
            term: Some("7".into()),
            ..Default::default()
        });
        assert!(file.apply(&[TaskOp::Detach { run }]).is_err());
    }

    #[test]
    fn 旧版存的任务读出来_没有任务目录_不替程序信任() {
        let json = serde_json::to_value(task("a")).unwrap();
        assert!(json.get("dir").is_none() && json.get("trust").is_none());
        let back: Task = serde_json::from_value(json).unwrap();
        assert!(back.dir.is_empty() && !back.trust);
    }
    fn set(task: &Task) -> TaskOp {
        TaskOp::Set {
            task: Box::new(task.clone()),
            new: false,
        }
    }

    #[test]
    fn 旧的编辑快照不能覆盖别处的修改_也不能复活删掉的任务() {
        let mut file = TaskFile::default();
        file.apply(&[set(&task("a"))]).unwrap();
        // 编辑窗口打开时的快照
        let snapshot = file.task("a").unwrap().clone();
        assert_eq!(snapshot.rev, 1);
        // 别处暂停了它
        file.apply(&[TaskOp::Enable {
            id: "a".into(),
            enabled: false,
        }])
        .unwrap();
        // 旧快照保存：被拒，任务仍是暂停的
        let mut edited = snapshot.clone();
        edited.name = "改名".into();
        assert!(file.apply(&[set(&edited)]).is_err());
        assert!(!file.task("a").unwrap().enabled);
        assert_eq!(file.task("a").unwrap().name, "每日提交评审");
        // 重新打开再改：通过，修订号加一
        let mut fresh = file.task("a").unwrap().clone();
        fresh.name = "改名".into();
        file.apply(&[set(&fresh)]).unwrap();
        assert_eq!(file.task("a").unwrap().rev, fresh.rev + 1);
        // 别处删了：旧快照保存不会建回来
        file.apply(&[TaskOp::Remove { id: "a".into() }]).unwrap();
        assert!(file.apply(&[set(&fresh)]).is_err());
        assert!(file.task("a").is_none());
        // 没有修订号的（新建）照常建
        file.apply(&[set(&task("a"))]).unwrap();
        assert_eq!(file.task("a").unwrap().rev, 1);
    }

    #[test]
    fn 一次性任务停用后改了时间重新启用_没改时间或人暂停的照旧() {
        use crate::schedule::Date;
        let once = |hour| Schedule::Once {
            date: Date {
                year: 2026,
                month: 12,
                day: 1,
            },
            time: Time::new(hour, 0),
        };
        let mut done = task("a");
        done.schedule = once(3);
        done.enabled = false;
        assert!(done.enabled_after(&once(4), ""));
        assert!(!done.enabled_after(&once(3), ""));
        // 周期任务停用了是人暂停的，改时间不动
        let daily = Schedule::Daily {
            time: Time::new(3, 0),
        };
        assert!(!done.enabled_after(&daily, ""));
        done.enabled = true;
        assert!(done.enabled_after(&once(3), ""));
    }

    #[test]
    fn 从上一份读出来的旧任务也补修订号() {
        let dir = std::env::temp_dir().join(format!("fr-tasks-bak-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut old = task("a");
        old.rev = 0;
        let text = serde_json::to_string(&TaskFile {
            tasks: vec![old],
            ..Default::default()
        })
        .unwrap();
        std::fs::write(dir.join(BACKUP), text).unwrap();
        // 主文件没有（或坏了）：读上一份
        let file = load(&dir.join(FILE));
        assert_eq!(file.task("a").unwrap().rev, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 新建时编号撞上已有的任务_拒绝不覆盖() {
        let mut file = TaskFile::default();
        file.apply(&[set(&task("a"))]).unwrap();
        let mut other = task("a");
        other.name = "别处同时新建的".into();
        let add = TaskOp::Set {
            task: Box::new(other),
            new: true,
        };
        assert!(file.apply(&[add]).is_err());
        assert_eq!(file.task("a").unwrap().name, "每日提交评审");
        // 旧版的新建不带标记，发出去的 JSON 和原来一样
        let json = serde_json::to_value(set(&task("b"))).unwrap();
        assert!(json.get("new").is_none());
    }

    #[test]
    fn 旧客户端整个换掉任务时_不认得的运行前检查照旧留着() {
        let mut file = TaskFile::default();
        let mut checked = task("a");
        checked.check = "test -f ready".into();
        file.apply(&[set(&checked)]).unwrap();
        let edit = |client: &str| {
            let mut sent = file.task("a").unwrap().clone();
            sent.check = String::new();
            sent.prompt = "改了".into();
            let mut ops = vec![set(&sent)];
            keep_unknown(&mut ops, &file, client);
            let TaskOp::Set { task, .. } = &ops[0] else {
                unreachable!()
            };
            (task.check.clone(), task.prompt.clone())
        };
        assert_eq!(edit("kuai/2.3.1"), ("test -f ready".into(), "改了".into()));
        // 不报名字的（测试、探测工具）不猜
        assert_eq!(edit(""), (String::new(), "改了".into()));
        // 认得这个字段的客户端清空了就是清空
        assert_eq!(edit("kuai/2.4.0"), (String::new(), "改了".into()));
        assert_eq!(edit("kuai-cli/2.6.0"), (String::new(), "改了".into()));
        assert_eq!(edit("别的写法"), (String::new(), "改了".into()));
    }

    #[test]
    fn 命令提示符里指定了模型的_opencode_任务保存时拒绝() {
        use crate::task::Confirm;
        let mut one = task("a");
        one.preset.command = "opencode".into();
        one.launch = compose(
            "opencode",
            Some(Program::OPENCODE),
            "anthropic/claude",
            "",
            Confirm::ReadOnly,
        );
        assert!(one.launch.exits);
        one.shell = vec![r"C:\Windows\System32\cmd.exe".into()];
        assert!(check(&one).is_err());
        // PowerShell、没选（kuaid 定）的照常
        one.shell = vec!["pwsh.exe".into()];
        assert!(check(&one).is_ok());
        one.shell = Vec::new();
        assert!(check(&one).is_ok());
        // 交互的 OpenCode 起来以后粘贴，cmd 里也行
        one.launch = compose(
            "opencode",
            Some(Program::OPENCODE),
            "",
            "",
            Confirm::ReadOnly,
        );
        one.shell = vec!["cmd.exe".into()];
        assert!(check(&one).is_ok());
    }

    #[test]
    fn 没有改动的保存不加修订号() {
        let mut file = TaskFile::default();
        file.apply(&[set(&task("a"))]).unwrap();
        let same = file.task("a").unwrap().clone();
        assert!(!file.apply(&[set(&same)]).unwrap());
        assert_eq!(file.task("a").unwrap().rev, 1);
    }

    #[test]
    fn 没成的照规则排重试_暂停了去掉了的不再跑() {
        use crate::rules::Retry;
        let mut file = TaskFile::default();
        let mut one = task("a");
        one.schedule = Schedule::Manual;
        one.enabled = true;
        file.apply(&[set(&one)]).unwrap();
        let failed = |file: &mut TaskFile, attempt| {
            file.add_run(Run {
                task: "a".into(),
                outcome: Outcome::Failed,
                attempt,
                cause: "b.txt".into(),
                ..Default::default()
            })
        };
        let first = failed(&mut file, 0);
        assert!(!file.owe(&first, 100), "没设重试");
        assert!(!file.has_scheduled());

        let retry = |file: &mut TaskFile, times| {
            let mut one = file.task("a").unwrap().clone();
            one.rules.retry = Some(Retry { times, every: 60 });
            file.apply(&[set(&one)]).unwrap();
        };
        retry(&mut file, 2);
        assert!(file.owe(&first, 100));
        assert!(!file.owe(&first, 100), "一次只排一回");
        assert!(file.has_scheduled(), "等着重试的不空闲退出");
        let owed = file.owed[0].clone();
        assert_eq!(
            (owed.attempt, owed.due, owed.of.as_str()),
            (1, 160, &*first)
        );
        assert_eq!((owed.task.as_str(), owed.summary.as_str()), ("a", "b.txt"));
        assert_ne!(owed.run, first);
        assert_eq!(file.run_mut(&first).unwrap().retry, Some(160));
        // 用完了次数
        let last = failed(&mut file, 2);
        assert!(!file.owe(&last, 100));

        // 改别的不影响；暂停、次数改成 0、点取消、删了任务的不再跑
        retry(&mut file, 3);
        assert_eq!(file.owed.len(), 1);
        assert!(file.drop_retry(&first) && !file.drop_retry(&first));
        assert_eq!(file.run_mut(&first).unwrap().retry, None);
        assert!(file.owe(&first, 100));
        let enable = |enabled| TaskOp::Enable {
            id: "a".into(),
            enabled,
        };
        file.apply(&[enable(false)]).unwrap();
        assert!(file.owed.is_empty() && file.run_mut(&first).unwrap().retry.is_none());
        // 停用着的（一次性的用掉了计划）照样重试
        assert!(file.owe(&first, 100));
        retry(&mut file, 0);
        assert!(file.owed.is_empty());
        assert!(file.task("a").unwrap().rules.retry.is_none());
        retry(&mut file, 1);
        assert!(file.owe(&first, 100));
        file.apply(&[TaskOp::Remove { id: "a".into() }]).unwrap();
        assert!(file.owed.is_empty());
    }

    #[test]
    fn 等额度重置的状态_规则填错了存不下() {
        let run = Run {
            outcome: Outcome::Started,
            term: Some("t1".into()),
            limit: Some(Limited {
                which: "5h".into(),
                resets: Some(1),
            }),
            ..Default::default()
        };
        let look = RunLook {
            state: crate::session_state::TermState::Idle,
            seen: true,
            hook: None,
        };
        assert_eq!(run_state(&run, Some(look), None, true), RunState::Quota);
        // 会话结束了就不等了
        assert_ne!(run_state(&run, None, None, true), RunState::Quota);

        let mut one = task("a");
        one.rules.wait = 31 * 86400;
        let mut file = TaskFile::default();
        assert_eq!(
            file.apply(&[set(&one)]).unwrap_err().to_string(),
            "等待时限最多 30 天"
        );
        // 不认得规则的客户端发来的，照存着的留下
        one.rules.wait = 60;
        file.apply(&[set(&one)]).unwrap();
        let mut old = serde_json::to_value(&one).unwrap();
        assert_eq!(old["rules"], serde_json::json!({"wait": 60}));
        old.as_object_mut().unwrap().remove("rules");
        let mut params = serde_json::json!({"ops": [{"op": "set", "task": old}]});
        fill_absent(&mut params, &file);
        assert_eq!(params["ops"][0]["task"]["rules"]["wait"], 60);
    }

    #[test]
    fn 任务目录不能和别的任务重复() {
        let mut file = TaskFile::default();
        let mut one = task("a");
        one.repo = String::new();
        one.dir = "nightly".into();
        file.apply(&[set(&one)]).unwrap();
        let mut two = task("b");
        two.repo = String::new();
        two.dir = "Nightly".into();
        assert!(file.apply(&[set(&two)]).is_err());
        two.dir = "nightly-2".into();
        assert!(file.apply(&[set(&two)]).is_ok());
    }

    #[test]
    fn 还开着会话的运行不被五十条的上限挤掉() {
        let mut file = TaskFile::default();
        let live = file.add_run(Run {
            task: "a".into(),
            term: Some("7".into()),
            ..Default::default()
        });
        for minute in 0..(RUNS_KEPT as u32 + 10) {
            file.add_run(Run {
                task: "a".into(),
                outcome: Outcome::Skipped,
                at: Wall::new(2026, 11, 27, 9, minute % 60),
                ..Default::default()
            });
        }
        assert!(file.runs.iter().any(|run| run.id == live));
        // 历史仍只留 RUNS_KEPT 条，活动的另算
        assert_eq!(file.runs_of("a").count(), RUNS_KEPT + 1);
        // 断了、等着接着跑的也不裁
        file.run_mut(&live).unwrap().sever();
        file.add_run(Run {
            task: "a".into(),
            outcome: Outcome::Skipped,
            ..Default::default()
        });
        assert!(file.runs.iter().any(|run| run.id == live));
        // 结束以后才参与裁剪
        file.run_mut(&live).unwrap().ended = Some(1);
        file.add_run(Run {
            task: "a".into(),
            outcome: Outcome::Skipped,
            ..Default::default()
        });
        assert_eq!(file.runs_of("a").count(), RUNS_KEPT);
        assert!(!file.runs.iter().any(|run| run.id == live));
    }
}
