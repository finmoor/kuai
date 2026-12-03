//! 定时任务和它们的运行记录（协议 18 起）。
//!
//! 任务存在仓库所在的主机上，由那台主机的 kuaid 保存（[`path`]）、按时运行；连上来的各台电脑看到
//! 的都是这一份。改动按动作（[`TaskOp`]）发给 kuaid，改完它把整份（连同运行记录和主机现在的时间）
//! 推给所有订阅着的客户端。和仓库列表分成两个文件：旧版的 kuaid、Kuai 只认得那一份，读写它时
//! 不会把任务弄丢。
//!
//! 时间都是主机的本地时间（[`Wall`]），见 [`crate::schedule`]。要运行的命令由客户端保存时按终端
//! 预设拼好（[`crate::task::compose`]）：预设存在各台电脑的设置里，主机上没有。

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

use crate::i18n::tr;
use crate::schedule::{Schedule, Wall};
use crate::task::{ArgStyle, Confirm, Launch};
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
    /// 仓库（这台主机上的路径，客户端看到的写法）；空着是没选仓库（协议 21 起），在 `dir` 里运行
    pub repo: String,
    /// 没选仓库时运行的目录（协议 21 起）：kuaid 的 `~/.kuai/tasks/` 下的这个名字（[`task_dir_name`]），
    /// 第一次运行时新建。选了仓库的是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dir: String,
    /// 每次运行新建一个工作树；None 是直接在仓库里运行
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<WorktreeBase>,
    /// 替程序信任运行的目录（协议 21 起）：每次运行前 kuaid 看程序信任了没有，没有就写进它自己记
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
    /// 命令是自定义的（协议 19 起）：模型、思考深度、需要确认时不加进命令，编辑时也不按预设重新拼
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub custom: bool,
    /// Windows 主机上用哪个 shell（程序和参数，本机的 Kuai 设置里选的）；空着由 kuaid 定
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shell: Vec<String>,
    pub schedule: Schedule,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub missed: Missed,
    #[serde(default)]
    pub overlap: Overlap,
    /// 保留最近几次运行的会话；0 是全部保留
    #[serde(default = "default_keep")]
    pub keep: u32,
    /// 停下时通知
    #[serde(default = "yes")]
    pub notify: bool,
    /// 修订号：每改一次加一，由 kuaid 维护（[`TaskFile::apply_as`]）。保存时带着打开时的号，
    /// 号对不上说明别处改过或删了，保存被拒；0 是没有号（新建的、旧客户端发来的），不检查
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rev: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl Task {
    /// 运行的是哪个程序（认得出的话）：命令是自定义的看命令本身，不然看预设。
    pub fn style(&self) -> Option<ArgStyle> {
        match self.custom {
            true => ArgStyle::detect(&self.launch.command),
            false => self.preset.style,
        }
    }

    /// 运行的程序的命令（认是哪家 AI 助手用）：自定义的是写的那条，不然是预设的。
    pub fn program_command(&self) -> &str {
        match self.custom {
            true => &self.launch.command,
            false => &self.preset.command,
        }
    }

    /// 没选仓库，在任务自己的目录里运行（协议 21 起）。
    pub fn in_task_dir(&self) -> bool {
        self.repo.is_empty()
    }
}

fn yes() -> bool {
    true
}

fn default_keep() -> u32 {
    3
}

/// 任务用的终端预设：显示用的名字、图标、颜色，和预设本来的命令（编辑时重新拼命令用）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresetRef {
    /// 客户端设置里预设的 id（`claude`、`custom-1`）
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hue: Option<usize>,
    /// 预设的命令
    pub command: String,
    /// 模型、思考深度这些参数按哪个工具的写法；None 是认不出
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<ArgStyle>,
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
    /// 终端会话的编号（`term_list` 里的 `term`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub term: Option<String>,
    /// 会话已经结束（1970 年以来的秒数）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<u64>,
    /// 会话里最后要紧的一行：AI 助手是它最后的回复，别的程序是它最后的输出（见 kuaid 的
    /// `Screen::summary_text`、`note_last`）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub last: String,
    /// 用了多久（秒）：程序停下输出时记下，从开始到屏幕最后一次变化；停下后一分钟之内、没人在终端
    /// 里按过回车又有了输出的，先清掉，再停下时重记（见 kuaid 的 `settle`）。会话结束时还没记的，
    /// 记到结束
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<u64>,
    /// 存了会话结束时的画面（`task_screen` 读）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub screen: bool,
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
    /// 运行前替程序信任了新建的工作树（协议 21 起）：删工作树时把这条信任一起删掉
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub trusted: bool,
    /// 会话开出来的时刻（1970 年以来的秒数）：终端编号在 kuaid 重启后会从头再用，认会话时一起比对。
    /// 0 是没记（旧版本的记录）
    #[serde(default, skip_serializing_if = "is_zero")]
    pub term_at: u64,
    /// 启动时任务选的仓库：清理工作树、分支只认这个，不看之后改过的任务
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub repo: String,
    /// 启动时运行的程序的命令（清理时认是哪家 AI 助手）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub command: String,
    /// 替程序信任工作树时写的是哪个配置文件：撤销就去那个文件，不重新推算
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust_file: Option<String>,
    /// 会话转成了普通会话（协议 19 起，[`TaskOp::Detach`]）：会话照常开着、列在会话页里，不再算这个
    /// 任务的。`ended` 记的是转的时候，所以「保留会话」、跟着会话记最后一行这些都不再管它
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub detached: bool,
}

/// 一个修改动作。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum TaskOp {
    /// 新建，或者按 id 整个换掉
    Set { task: Box<Task> },
    /// 删除任务和它的运行记录（运行出来的会话不动）
    Remove { id: String },
    /// 启用、暂停
    Enable { id: String, enabled: bool },
    /// 把一次运行的会话转成普通会话（协议 19 起）：会话不结束，运行记成结束（[`Run::detached`]）
    Detach { run: String },
}

/// 主机的钟：推给客户端时带上，客户端拿它算「下次运行」、显示时区。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Clock {
    /// 主机现在的本地时间
    pub now: Wall,
    /// `now` 那一分钟的第几秒（旧的 kuaid 不报，是 0）
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub second: u32,
    /// 客户端收到的时刻（不传）：客户端按它从 `now` 往后数，不用自己的钟，两台电脑的钟差多少都不影响
    #[serde(skip, default = "std::time::Instant::now")]
    pub seen: std::time::Instant,
    /// 比 UTC 快多少分钟（东八区是 480）
    pub offset: i32,
    /// 时区的名字（`Asia/Shanghai`、`中国标准时间`）；不知道是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub zone: String,
}

fn is_zero_u32(n: &u32) -> bool {
    *n == 0
}

impl Default for Clock {
    fn default() -> Clock {
        Clock {
            now: Wall::default(),
            second: 0,
            seen: std::time::Instant::now(),
            offset: 0,
            zone: String::new(),
        }
    }
}

impl Clock {
    /// 主机现在的本地时间：从它报的那一刻（精确到秒）按收到后流逝的时间往后数。
    pub fn host_now(&self) -> Wall {
        let seconds = self.now.minutes() * 60
            + i64::from(self.second)
            + i64::try_from(self.seen.elapsed().as_secs()).unwrap_or(0);
        Wall::from_minutes(seconds.div_euclid(60))
    }

    /// `UTC+8`、`UTC-3:30`、`UTC+0`。
    pub fn offset_text(&self) -> String {
        let sign = if self.offset < 0 { '-' } else { '+' };
        let minutes = self.offset.unsigned_abs();
        match minutes % 60 {
            0 => format!("UTC{sign}{}", minutes / 60),
            rest => format!("UTC{sign}{}:{rest:02}", minutes / 60),
        }
    }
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
    /// 下一个运行记录的编号
    #[serde(default)]
    pub next_run: u64,
    /// 推给客户端时带上的主机的钟，不存盘
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<Clock>,
    /// 推给客户端时带上：常驻进程以 root 运行（Claude Code 不许 root 跳过全部确认，见
    /// [`crate::task::ArgStyle::confirm_usable`]），不存盘
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub root: bool,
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
        self.apply_as(ops, u32::MAX)
    }

    /// 同 [`TaskFile::apply`]，`protocol` 是发来动作的客户端的协议版本：旧客户端的任务结构里没有
    /// 后来加的字段（`custom` 协议 19、`trust` 和 `dir` 协议 21），整个换掉时这些字段按已存的保留，
    /// 不被清成默认值。
    pub fn apply_as(&mut self, ops: &[TaskOp], protocol: u32) -> Result<bool> {
        let mut next = self.clone();
        for op in ops {
            match op {
                TaskOp::Set { task } => {
                    let mut task = (**task).clone();
                    if let Some(old) = next.task(&task.id) {
                        if task.rev != 0 && task.rev != old.rev {
                            bail!(tr("任务已在别处修改，请关闭后重新打开"));
                        }
                        keep_unknown(&mut task, old, protocol);
                    }
                    check(&task)?;
                    if !task.dir.is_empty()
                        && next.tasks.iter().any(|other| {
                            other.id != task.id && other.dir.eq_ignore_ascii_case(&task.dir)
                        })
                    {
                        bail!(tr("任务目录已被别的任务使用，请改任务名称"));
                    }
                    match next.task_mut(&task.id) {
                        Some(old) => {
                            task.rev = old.rev;
                            if task != *old {
                                task.rev += 1;
                                *old = task;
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
                }
                TaskOp::Enable { id, enabled } => {
                    let task = next
                        .task_mut(id)
                        .with_context(|| tf!("任务 {id} 不存在", id))?;
                    if task.enabled != *enabled {
                        task.enabled = *enabled;
                        task.rev += 1;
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
                    if run.term.is_none() || run.ended.is_some() {
                        bail!(tr("本次运行无活动会话"));
                    }
                    let now = now_secs();
                    run.detached = true;
                    run.ended = Some(now);
                    // 还没停下过：用时记到转的时候
                    run.seconds.get_or_insert(now.saturating_sub(run.started));
                }
            }
        }
        let changed = next != *self;
        if changed {
            next.version = self.version + 1;
            *self = next;
        }
        Ok(changed)
    }

    /// 加一条运行记录（放在最前面），返回它的编号。每个任务的历史（已结束、跳过、失败的）只留最近
    /// [`RUNS_KEPT`] 条；会话还开着的运行不裁剪，免得重叠检查、会话归属和工作树清理失去依据。
    pub fn add_run(&mut self, mut run: Run) -> String {
        self.next_run += 1;
        run.id = format!("r{}", self.next_run);
        let id = run.id.clone();
        let task = run.task.clone();
        self.runs.insert(0, run);
        let mut seen = 0;
        self.runs.retain(|run| {
            if run.task != task {
                return true;
            }
            if run.term.is_some() && run.ended.is_none() {
                return true;
            }
            seen += 1;
            seen <= RUNS_KEPT
        });
        self.version += 1;
        id
    }

    /// 有没有启用的、会按时运行的任务：有就不该因为空闲退出。
    pub fn has_scheduled(&self) -> bool {
        self.tasks
            .iter()
            .any(|task| task.enabled && !matches!(task.schedule, Schedule::Manual))
    }
}

/// 旧客户端不认得的字段按已存的 `old` 保留（见 [`TaskFile::apply_as`]）。
fn keep_unknown(task: &mut Task, old: &Task, protocol: u32) {
    if protocol < 19 {
        // 命令是自定义的：旧客户端按预设重拼了命令，换回已存的
        if old.custom {
            task.custom = true;
            task.launch = old.launch.clone();
        }
    }
    if protocol < 21 {
        task.trust = old.trust;
        if task.repo.is_empty() {
            task.dir = old.dir.clone();
        }
    }
}

/// `task_models` 的参数（协议 21 起）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelAsk {
    pub style: ArgStyle,
    /// 预设的命令：运行哪个程序、前面设的环境变量
    pub command: String,
    /// 不用存着的，重新读
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refresh: bool,
}

/// `task_models` 的回答：一个程序在主机上能用的模型，按程序列的先后。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelList {
    pub models: Vec<ModelInfo>,
    /// 什么时候读的（1970 年以来的秒数）：Codex 是它自己记下模型的时候
    #[serde(default)]
    pub fetched: u64,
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

/// `task_trust` 的参数（协议 21 起）：`repo` 和 `dir` 只给一个，和 [`Task`] 一样。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustAsk {
    pub style: ArgStyle,
    /// 预设的命令：前面设的环境变量（`CLAUDE_CONFIG_DIR=…`）决定信任记在哪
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

/// `session_dir` 的参数（协议 22 起）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionDirAsk {
    /// 会话里要运行的命令（预设的）；只开 shell 是空的。认得出是哪家 AI 助手、它会问信任的，就替它
    /// 信任新建的目录
    #[serde(default)]
    pub command: String,
}

/// `session_dir` 的回答。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionDir {
    /// 新建的目录（主机上的写法，和握手时报的主目录一样）
    pub path: String,
}

/// 现在是 1970 年以来的第几秒。
fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// 检查一个任务能不能存：名字、提示词、仓库、命令不能空，表达式不能写错。
pub fn check(task: &Task) -> Result<()> {
    if task.id.trim().is_empty() {
        bail!(tr("任务 ID 为空"));
    }
    if task.name.trim().is_empty() {
        bail!(tr("请填写名称"));
    }
    if task.prompt.trim().is_empty() {
        bail!(tr("请填写提示词"));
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
    if task.launch.command.trim().is_empty() {
        bail!(tr("预设命令为空"));
    }
    // 自定义的命令里不加模型，填着也不用
    if let Some(problem) = (!task.custom)
        .then(|| crate::task::model_problem(&task.model))
        .flatten()
    {
        bail!(problem);
    }
    if let Err(err) = task.schedule.check() {
        bail!("{}", cron_error_text(&err));
    }
    Ok(())
}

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
pub fn load(path: &Path) -> TaskFile {
    match read(path) {
        Ok(Some(mut file)) => {
            // 旧版本存的任务没有修订号：从 1 起，保存时才查得出别处改过
            for task in &mut file.tasks {
                task.rev = task.rev.max(1);
            }
            return file;
        }
        Ok(None) => {}
        Err(err) => {
            eprintln!("{err:#}");
            let _ = std::fs::rename(path, path.with_extension("json.broken"));
        }
    }
    read(&path.with_file_name(BACKUP))
        .ok()
        .flatten()
        .unwrap_or_default()
}

fn read(path: &Path) -> Result<Option<TaskFile>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(err).with_context(|| tf!("无法读取 {path}", path = path.display()));
        }
    };
    serde_json::from_str(&text)
        .map(Some)
        .with_context(|| tf!("{path} 格式错误", path = path.display()))
}

/// 写任务文件：先写临时文件再改名，原来那份留作上一份。主机的钟、是不是 root 不存。
pub fn save(path: &Path, file: &TaskFile) -> Result<()> {
    let dir = path.parent().context(tr("状态文件的路径无效"))?;
    std::fs::create_dir_all(dir).with_context(|| tf!("无法创建 {path}", path = dir.display()))?;
    let mut file = file.clone();
    file.clock = None;
    file.root = false;
    let text = serde_json::to_string_pretty(&file)?;
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, text).with_context(|| tf!("无法写入 {path}", path = temp.display()))?;
    if path.exists() {
        let _ = std::fs::copy(path, path.with_file_name(BACKUP));
    }
    std::fs::rename(&temp, path).with_context(|| tf!("无法写入 {path}", path = path.display()))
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

/// 没选仓库的任务运行的目录名（kuaid 的 `~/.kuai/tasks/` 下的，协议 21 起）：和工作树一样把任务名
/// 里路径用不了的字符换成横线，不加时间；和 `taken`（这台主机上别的任务的）重了的加 `-2`、`-3`
/// （不分大小写，Windows 上是同一个目录）。Windows 的设备名（`con`、`nul` 这些）后面加 `-task`。
pub fn task_dir_name(task_name: &str, taken: &[&str]) -> String {
    let mut base = safe_name(task_name);
    if is_device_name(&base) {
        base.push_str("-task");
    }
    (1..)
        .map(|n| match n {
            1 => base.clone(),
            n => format!("{base}-{n}"),
        })
        .find(|name| !taken.iter().any(|t| t.eq_ignore_ascii_case(name)))
        .unwrap_or(base)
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
                style: Some(ArgStyle::Claude),
            },
            model: "fable".into(),
            effort: "high".into(),
            confirm: Confirm::ReadOnly,
            launch: compose(
                "claude",
                Some(ArgStyle::Claude),
                "fable",
                "high",
                Confirm::ReadOnly,
            ),
            custom: false,
            shell: Vec::new(),
            schedule: Schedule::Daily {
                time: Time::new(9, 0),
            },
            enabled: true,
            missed: Missed::CatchUp,
            overlap: Overlap::Skip,
            keep: 3,
            notify: true,
            rev: 0,
        }
    }

    #[test]
    fn 新建_改_暂停_删除() {
        let mut file = TaskFile::default();
        assert!(
            file.apply(&[TaskOp::Set {
                task: Box::new(task("a"))
            }])
            .unwrap()
        );
        assert_eq!(file.version, 1);
        assert!(file.has_scheduled());
        // 一样的再存一遍不算改动
        assert!(
            !file
                .apply(&[TaskOp::Set {
                    task: Box::new(task("a"))
                }])
                .unwrap()
        );
        assert_eq!(file.version, 1);
        let mut renamed = task("a");
        renamed.name = "评审".into();
        assert!(
            file.apply(&[TaskOp::Set {
                task: Box::new(renamed)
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
                },
                TaskOp::Set {
                    task: Box::new(bad),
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
            }])
            .unwrap_err();
        assert_eq!(err.to_string(), "表达式的第 2 段（时）有误：25");
        // 手动的不算按时运行
        let mut manual = task("m");
        manual.schedule = Schedule::Manual;
        file.apply(&[TaskOp::Set {
            task: Box::new(manual),
        }])
        .unwrap();
        assert!(!file.has_scheduled());
    }

    #[test]
    fn 转为普通会话_运行记成结束_会话不算任务的了() {
        let mut file = TaskFile::default();
        file.apply(&[TaskOp::Set {
            task: Box::new(task("a")),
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
        let _ = std::fs::remove_dir_all(&dir);
        // 旧文件里没有的字段取默认
        let text = r#"{"tasks":[{"id":"a","name":"n","prompt":"p","repo":"/r",
            "preset":{"name":"Claude Code","command":"claude"},
            "launch":{"command":"claude","prompt":"arg"},
            "schedule":{"kind":"hourly"}}]}"#;
        let old: TaskFile = serde_json::from_str(text).unwrap();
        let task = &old.tasks[0];
        assert!(task.enabled && task.notify);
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
        clock.seen -= std::time::Duration::from_secs(45);
        assert_eq!(clock.host_now(), Wall::new(2026, 11, 28, 0, 0));
        // 不报秒的旧 kuaid 按 0 算
        let mut json = serde_json::to_value(&clock).unwrap();
        assert!(json.get("seen").is_none());
        json.as_object_mut().unwrap().remove("second");
        let old: Clock = serde_json::from_value(json).unwrap();
        assert_eq!(old.second, 0);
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
    fn 没有改动的保存不加修订号() {
        let mut file = TaskFile::default();
        file.apply(&[set(&task("a"))]).unwrap();
        let same = file.task("a").unwrap().clone();
        assert!(!file.apply(&[set(&same)]).unwrap());
        assert_eq!(file.task("a").unwrap().rev, 1);
    }

    #[test]
    fn 旧协议的客户端保存不清掉新字段() {
        let mut file = TaskFile::default();
        let mut stored = task("a");
        stored.trust = true;
        stored.custom = true;
        stored.launch = crate::task::custom_launch("claude --my-flag");
        file.apply(&[set(&stored)]).unwrap();
        // 协议 18 的客户端：结构里没有 custom、trust，按预设重拼了命令，只改了名字
        let mut old_client = task("a");
        old_client.name = "新名字".into();
        file.apply_as(&[set(&old_client)], 18).unwrap();
        let now = file.task("a").unwrap();
        assert_eq!(now.name, "新名字");
        assert!(now.custom && now.trust);
        assert_eq!(now.launch.command, "claude --my-flag");
        // 协议 20 的客户端有 custom、没有 trust
        let mut client20 = file.task("a").unwrap().clone();
        client20.trust = false;
        client20.name = "再改".into();
        file.apply_as(&[set(&client20)], 20).unwrap();
        assert!(file.task("a").unwrap().trust);
        // 新协议的客户端可以关掉信任
        let mut client21 = file.task("a").unwrap().clone();
        client21.trust = false;
        file.apply_as(&[set(&client21)], 21).unwrap();
        assert!(!file.task("a").unwrap().trust);
    }

    #[test]
    fn 旧协议的客户端改没有仓库的任务_目录保留() {
        let mut file = TaskFile::default();
        let mut free = task("a");
        free.repo = String::new();
        free.dir = "夜间整理".into();
        file.apply(&[set(&free)]).unwrap();
        // 协议 20 的客户端不认得 dir，发来的 repo、dir 都是空的
        let mut old_client = free.clone();
        old_client.dir = String::new();
        old_client.name = "改名".into();
        file.apply_as(&[set(&old_client)], 20).unwrap();
        assert_eq!(file.task("a").unwrap().dir, "夜间整理");
        assert_eq!(file.task("a").unwrap().name, "改名");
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
