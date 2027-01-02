//! 定时任务（格式见 `fr_core::tasks`）：保存、推给订阅的客户端、到点运行。
//!
//! - 所有客户端共用一份：`task.apply` 改完存盘，推给订阅 `tasks` 的客户端（任务、运行记录、主机
//!   现在的时间，见 `events`）。只有常驻进程写这个文件，不用跨进程的锁。
//! - 调度（[`Tasks::start`]，只在常驻进程里）：隔几秒看一次本地时间，到了新的一分钟就运行这一分钟
//!   该运行的任务。两次之间隔了好几分钟（kuaid 没在运行、主机睡着了）时，按任务的设置补运行错过的
//!   最近一次，或者记一条「已跳过」。调度线程只登记到期的任务，开终端、建工作树（可能要等网络）放在
//!   有并发上限的工作线程里；到期的都启动完以前，存盘的游标停在登记之前，中途退出重启后接着补，
//!   已经启动过的（按任务和计划时刻）不再启动。
//! - 运行：（需要的话）新建工作树，不接客户端开一个终端，等提示符出来输入命令（提示词放在环境变量
//!   里，见 `fr_core::task`），记一条运行记录。超出「保留会话」的旧会话：存下最后的画面再结束，
//!   工作树里没有改动的连同分支删除（读不出有没有改动、有新提交、有改动的都留着，绝不强删）。
//! - 跟着：每次看时间顺便看一遍各次运行的会话，记下最后一行、用了多久、结束没有。会话按「编号加开出
//!   来的时刻」认，kuaid 重启后编号会重用，旧记录认不到新开的终端。
//! - 闲置结束：交互的 AI 程序回答完不退出，没人在看、闲置 [`IDLE`] 以后结束它（见 [`idle_out`]），同样
//!   存下最后的画面。在等后台命令、子任务的不算闲着（`crate::doze::engaged`），从它们停了算起。结束时都记下认出的 AI 程序和它的会话号（归档那边认的），「继续对话」用。
//! - 主机重启打断了的，开机后自动接着跑，见 `revive`。
//! - 运行前后的步骤见 `steps`。命令类的（[`Task::direct`]）直接在终端里运行，不在 shell 里输入，退出码说成没成。
//! - 转为普通会话（`TaskOp::Detach`）：运行记成结束，会话不动。上面这几样都只管没结束的
//!   运行，转过去的会话就不再算任务的：不算进「保留会话」、不跟着、结束它时不存画面也不删工作树。

mod mind;
mod revive;
mod steps;

use crate::sync::LockExt as _;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use fr_core::events::Topic;
use fr_core::i18n::tr;
use fr_core::preset::Preset;
use fr_core::program::Program;
use fr_core::schedule::{Schedule, Wall};
use fr_core::steps::End;
use fr_core::task::{self, PromptVia, Shell, TASK_ENV, TERM_KEY_SEPARATOR};
use fr_core::task_time::Times;
use fr_core::tasks::{
    self, Missed, Outcome, Overlap, Run, Task, TaskFile, TaskOp, Trigger, TrustAsk, TrustState,
};
use fr_core::tf;
use fr_core::zone::Zone;
use fr_plugin::proto::TriggerFired;

use crate::carry::{For, Line, Way, prepare};
use crate::clock;
use crate::conn::{Shared, TermSource};
use crate::deliver;
use crate::events::{Events, Item, Now};
use crate::native::Native;
use crate::out::Outbox;
use crate::term::{Glance, Procs, Session, Size, session_key};
use crate::trust::Granted;
use fr_core::program::is_reply;

/// 隔这么久看一次时间（`FR_KUAID_TASK_TICK` 毫秒可以改，测试用）
const TICK: Duration = Duration::from_secs(5);
/// 两次看时间隔的分钟数不超过这个，算一直在运行（中间的每一分钟都照常运行）；超过了算错过了
const GAP: i64 = 3;
/// 时钟往回拨不超过这么多分钟，算对时：游标不动，等时间追上，免得刚运行过的又运行一次
const BACKWARD: i64 = 10;
/// 同时最多几个线程在启动任务（建工作树、开终端）
const MAX_STARTS: usize = 3;
/// 触发器叫同一个任务：至少隔这么久启动一次，这中间叫的合成一次
const FIRE_GAP: Duration = Duration::from_secs(5);
/// 一次运行干完活以后这么几秒以内的改动，还算它自己改的
const TRAIL: u64 = 2;
/// 「同时运行」的任务连着这么多次都是自己运行期间的改动叫起来的，不再运行，等到有别的改动
const ECHOES: usize = 10;
/// 新工作树的准备命令最多等多久运行完，到了照样输入要运行的命令
const PREP_WAIT: Duration = Duration::from_secs(30 * 60);
/// 新开的终端多大（有客户端接上时会改成它的大小）
const SIZE: (u16, u16) = (120, 36);
/// 等提示符最多等多久，到了照样输入（tty 会把先打的字留给 shell）
const PROMPT_WAIT: Duration = Duration::from_secs(8);
/// 屏幕上还一个字都没有的（启动脚本跑得慢）多等到这么久
const BLANK_WAIT: Duration = Duration::from_secs(60);
/// 屏幕上的字这么久没变、光标不在行首，算提示符出来了
const PROMPT_QUIET: Duration = Duration::from_millis(300);
/// 刚开的会话这么久之内算「仍在运行」（命令还没敲完、程序还没起来）
const LAUNCHING: Duration = Duration::from_secs(20);
/// 刚开的会话还没输出过（AI 助手还没干过活）时，这么久之内也算「仍在运行」
const STARTING: Duration = Duration::from_secs(120);
/// 交互的 AI 助手这么久以内干过活才算「仍在运行」，和客户端终端列表的「运行中」一样长
/// （`term_board::QUIET`）。干活时转圈、计时每秒都在变
const WORKING: Duration = Duration::from_secs(10);
/// 交互的 AI 程序回答完、没人在看，闲置这么久就结束它（`FR_KUAID_TASK_IDLE` 毫秒可以改，测试用）
const IDLE: Duration = Duration::from_secs(10 * 60);
/// 额度重置以后过这么久再接着跑（`FR_KUAID_TASK_RESUME` 毫秒可以改，测试用）
const RESUME: Duration = Duration::from_secs(30);
/// 接着聊以前，等后台删工作树的停手、删完，最多这么久
const SPARE_WAIT: Duration = Duration::from_secs(10);
/// 报过「没成」的运行，这么久以内会话自己的「出错」不再报
const REPORTED: Duration = Duration::from_secs(15);
/// 旧版本的记录没存会话开出来的时刻：会话是在运行开始后这么久之内开的才认
const LEGACY_SPAN: u64 = 60;
/// 没选仓库的任务目录里记着归哪个任务（内容是任务编号）的文件
const DIR_MARK: &str = ".kuai-task";
/// 屏幕这么久没变，记下用了多久
const SETTLED: Duration = Duration::from_secs(10);
/// 记下用时以后这么久之内屏幕又变了（中间没人按过回车），算程序接着在干，用时等它再停下来重记
/// （见 `settle`）
const RESUMED: Duration = Duration::from_secs(60);
/// 提示词没送到的原因（记在运行记录的 `reason`）
const NOT_DELIVERED: &str = fr_core::i18n::tr_key("提示词发送失败：程序未启动或已退出");
const NOT_READY: &str = fr_core::i18n::tr_key("提示词发送失败：程序一直在忙或在等待确认");
const TOO_LOOSE: &str = fr_core::i18n::tr_key(
    "提示词未发送：程序以更高的权限启动，「需要确认时」未生效。请检查预设的命令、脚本或别名是否写有跳过确认的参数",
);
/// 工作树留着的原因（记在运行记录的 `reason`）
const KEPT_UNKNOWN: &str = fr_core::i18n::tr_key("无法确认工作树是否有改动，已保留");
const KEPT_IGNORED: &str = fr_core::i18n::tr_key("工作树中有新的被 Git 忽略的文件，已保留");
const KEPT_FAILED: &str = fr_core::i18n::tr_key("工作树删除失败，已保留");
/// 等代理、运行前检查的时候任务被暂停了、改了计划：这次不再运行（记成跳过）
const PAUSED: &str = fr_core::i18n::tr_key("任务已暂停");
const RESCHEDULED: &str = fr_core::i18n::tr_key("任务计划已更改");
/// 开了终端、命令没输完常驻进程就退出了（见 [`Run::pending`]）
const INTERRUPTED: &str = fr_core::i18n::tr_key("命令发送失败：常驻进程已退出");

/// 到期、等着启动的一次运行。
struct Job {
    task: String,
    at: Wall,
    trigger: Trigger,
}

/// 开了终端、等着输入的命令（[`Tasks::launch`] 返回，记下运行记录以后才输）。直接运行命令的没有 `line`。
struct Typing {
    session: Arc<Session>,
    line: Option<Line>,
    paste: Option<Paste>,
}

/// 停在确认框上的，等人答多久再交提示词。刚启动的不多等：这次运行记着「没输完」，存盘的游标停着。接着跑的等：程序
/// 可能先问要不要接着这么长的对话。
fn asking_wait(run: &Run) -> Duration {
    match run.cuts {
        0 => Duration::ZERO,
        _ => deliver::ANSWER_WAIT,
    }
}

/// 命令里选了「需要确认时」的，对应哪种权限模式：等程序起来、核对过生效了（[`Native::too_loose`]）再交提示词。运行完就
/// 退出的核对不了。
fn chosen_mode(native: &Native, launch: &task::Launch) -> Option<&'static str> {
    let program = Program::of_command(&launch.command).filter(|_| !launch.exits)?;
    let mode = program.mode_of(task::own_confirm(program, &launch.command)??)?;
    native.proves(program, mode).then_some(mode)
}

/// 程序起来以后粘贴进去的提示词。
pub(crate) struct Paste {
    text: String,
    /// 运行的程序（程序表里的命令名；表里没有的是 None）：等它起来、能收字
    program: Option<&'static str>,
    /// 交以前要核对的权限模式（[`chosen_mode`]）
    mode: Option<&'static str>,
}

impl Paste {
    /// `launch` 要粘贴提示词（[`Launch::prompt_via`]）时的 `text`。
    fn of(launch: &task::Launch, shell: Shell, text: String) -> Option<Paste> {
        (launch.prompt_via(shell) == PromptVia::Paste).then(|| Paste {
            text,
            program: Program::of_command(&launch.command).map(Program::bin),
            mode: None,
        })
    }

    /// 运行环境包好的命令看不出是哪家：照包的时候认的。
    fn inside(self, wrapped: Option<&crate::native::runners::Wrapped>) -> Paste {
        match wrapped {
            Some(wrapped) => Paste {
                program: Program::by_bin(&wrapped.program).map(Program::bin),
                ..self
            },
            None => self,
        }
    }

    /// 等程序能收字再粘贴、回车，回车没算数再补按（见 [`crate::deliver`]）。没有送到的返回原因：程序没起来、
    /// 已经退出（不粘贴，免得粘进 shell 的提示词被当成命令执行），一直没闲下来（在等人确认，最多等 `asking`），
    /// 权限比选的宽松。
    fn hand(self, session: &Session, native: &Native, asking: Duration) -> Option<&'static str> {
        let Paste {
            text,
            program,
            mode,
        } = self;
        let mut eye = deliver::eye(native, program);
        let look = || match eye.as_mut().and_then(|eye| eye.look(session)) {
            Some((Some(false), steady)) if steady >= deliver::STEADY => deliver::Look::Input,
            _ => deliver::Look::Wait,
        };
        let up = deliver::wait_ready(session, program, Instant::now(), asking, look);
        if up == deliver::Up::Gone {
            return Some(NOT_DELIVERED);
        }
        let want = || mode.map(str::to_string);
        if mode.is_some() && native.too_loose(session, eye.as_mut(), want) {
            return Some(TOO_LOOSE);
        }
        let known = program.and_then(Program::by_bin);
        let said = match known {
            Some(program) => fr_core::keys::said(&text, program),
            None => text.as_str().into(),
        };
        let (words, images) = match known.is_some_and(|program| program.term.attach) {
            true => crate::native::apart(&said),
            false => (&*said, Vec::new()),
        };
        let handed = match images.is_empty() {
            true => deliver::deliver(session, program, words, true, deliver::Via::Input),
            false => deliver::deliver_pictured(session, program, words, &images, &mut eye),
        };
        if handed {
            return None;
        }
        match session.is_alive() && deliver::runs(session, &crate::term::Procs::take(), program) {
            true => Some(NOT_READY),
            false => Some(NOT_DELIVERED),
        }
    }
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    /// 正在取任务启动的线程数
    workers: usize,
}

/// 到期登记了、还没启动完的几次运行：存盘的游标停在登记之前。
#[derive(Default)]
struct Hold {
    inflight: usize,
    /// 登记之前的 [`TaskFile::checked`]、[`TaskFile::checked_utc`]
    cursor: Option<(Wall, Option<i64>)>,
}

pub struct Tasks {
    path: PathBuf,
    /// 结束的会话最后的画面放在这里，一次运行一个文件
    screens: PathBuf,
    /// 各步的输出放在这里，一次运行一个目录
    outputs: PathBuf,
    /// 正在做步骤的运行
    going: steps::Going,
    /// 常驻进程要退出、换成新程序：步骤都停手
    halted: AtomicBool,
    file: Mutex<TaskFile>,
    /// 改动推给哪（见 [`Self::attach`]）
    events: OnceLock<Arc<Events>>,
    /// 还没记成结束的各次运行的会话（终端编号 → 会话）。程序结束时正好有人接着看的会话，会立刻
    /// 从登记表里拿掉（见 `Session::finish`），自己留一份才存得下它最后的画面。只放认过是这次运行
    /// 的会话（见 [`mine`]）。只在持着 `file` 的锁时动它
    held: Mutex<HashMap<String, Arc<Session>>>,
    /// 上一次看时间时主机的时区偏移（分钟）：变了是夏令时，墙上的钟跳了
    offset: Mutex<Option<i32>>,
    /// 还没看过第一次时间（常驻进程刚启动）
    first: AtomicBool,
    /// 读进来时就「命令还没输完」的运行（上一个常驻进程留下的，见 [`Self::undelivered`]）：只收拾
    /// 这些，不碰这个进程刚开、还在输命令的
    left_pending: Mutex<HashSet<String>>,
    queue: Mutex<Queue>,
    hold: Mutex<Hold>,
    /// 触发器最近一次叫各个任务的时刻
    fired: Mutex<HashMap<String, Instant>>,
    /// 触发器叫的里面，这个进程已经在启动的（[`TaskFile::owed`] 的运行记录编号）
    owing: Mutex<HashSet<String>>,
    /// 常驻进程要退出了：触发器再叫的只记下，下一个常驻进程启动它
    closing: AtomicBool,
    /// 「上一次仍在运行」就跳过的任务，正在检查、启动中的：检查和登记之间没有空隙
    starting: Mutex<HashSet<String>>,
    /// 在等代理的运行（[`Outcome::Waiting`]，编号是占好的运行记录编号）：不存盘，推给订阅的、
    /// `task.get` 时放在运行记录的最前面；记下运行记录时换掉（[`Self::unshow`]），中间不断档。只在
    /// 持着 `file` 的锁时动它
    waiting: Mutex<Vec<Run>>,
    /// 点了取消（`task.cancel`）、还没停下的等代理的运行
    cancelled: Mutex<HashSet<String>>,
    /// 闲置多久结束（[`IDLE`]）
    idle: Duration,
    /// 见 [`RESUME`]
    resume: Duration,
    /// 见 [`revive::BOOTED`]
    booted: Duration,
    /// 收场规则管着的各次运行现在等着什么（见 `mind`）
    minds: Mutex<HashMap<String, mind::Mind>>,
    /// 报过没成的运行，和什么时候报的（[`REPORTED`]）
    reported: Mutex<HashMap<String, Instant>>,
    /// 后台删工作树删不掉的运行和原因，下一次看时间时记进运行记录（见 [`Self::take_cleanups`]）
    cleaned: Arc<Mutex<Vec<(String, &'static str)>>>,
    /// 正在后台删工作树的运行，和叫它停手的开关（见 [`Self::spare`]）
    tidying: Tidying,
}

/// 见 [`Tasks::tidying`]。
type Tidying = Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>;

/// 在 [`Tasks::tidying`] 里的一个，丢掉就是删完了、不删了。
struct Tidy(Tidying, String);

impl Drop for Tidy {
    fn drop(&mut self) {
        self.0.locked().remove(&self.1);
    }
}

/// `starting` 里的一个占位，离开时拿掉。
struct Slot<'a> {
    tasks: &'a Tasks,
    id: String,
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.tasks
            .starting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
    }
}

/// 一条到期的运行启动完（或放弃）了：都启动完时存盘的游标跟上来。
struct Finish<'a>(&'a Tasks);

impl Drop for Finish<'_> {
    fn drop(&mut self) {
        self.0.finish_job();
    }
}

/// 这个会话是不是这次运行开出来的：终端编号在 kuaid 重启后会从头再用，光看编号会认错。
fn mine(run: &Run, session: &Session) -> bool {
    let created = session.created_at();
    match run.term_at {
        0 => created >= run.started && created <= run.started + LEGACY_SPAN,
        at => created == at,
    }
}

impl Tasks {
    /// 任务存在 `path`。
    pub fn new(path: PathBuf) -> Tasks {
        let mut file = tasks::load(&path);
        kept_leftovers(&mut file);
        // 2.24 以前记的回复带着开头的符号
        for run in file.runs.iter_mut().filter(|run| is_reply(&run.last)) {
            (run.last, run.replied) = (said(&run.last), true);
        }
        // 命令没输完就退出了的，那次已经有了记录（见 [`Self::undelivered`]）：另算一次。还在做运行前的步骤
        // 的、接着原来那次开终端的（[`Self::carry_on`]）不再启动一次
        let mut owing = HashSet::new();
        for ix in 0..file.owed.len() {
            let id = file.owed[ix].run.clone();
            match file.runs.iter().find(|run| run.id == id) {
                Some(run) if run.outcome == Outcome::Waiting || file.resumable(run) => {
                    owing.insert(id);
                }
                Some(_) => file.owed[ix].run = file.reserve_run(),
                None => {}
            }
        }
        let left_pending = (file.runs.iter())
            .filter(|run| run.pending)
            .map(|run| run.id.clone())
            .collect();
        let given = |name: &str, usual: Duration| {
            let given = std::env::var(name).ok().and_then(|ms| ms.parse().ok());
            given.map_or(usual, Duration::from_millis)
        };
        Tasks {
            screens: path.with_file_name("task-screens"),
            outputs: path.with_file_name("task-runs"),
            going: Default::default(),
            halted: AtomicBool::default(),
            path,
            file: Mutex::new(file),
            events: OnceLock::new(),
            held: Mutex::default(),
            offset: Mutex::default(),
            first: AtomicBool::new(true),
            left_pending: Mutex::new(left_pending),
            queue: Mutex::default(),
            hold: Mutex::default(),
            fired: Mutex::default(),
            owing: Mutex::new(owing),
            closing: AtomicBool::default(),
            starting: Mutex::default(),
            waiting: Mutex::default(),
            cancelled: Mutex::default(),
            idle: given("FR_KUAID_TASK_IDLE", IDLE),
            resume: given("FR_KUAID_TASK_RESUME", RESUME),
            booted: given("FR_KUAID_TASK_BOOTED", revive::BOOTED),
            minds: Mutex::default(),
            reported: Mutex::default(),
            cleaned: Arc::default(),
            tidying: Arc::default(),
        }
    }

    /// 改动推给 `events`（建 `Shared` 时接上）。
    pub fn attach(&self, events: Arc<Events>) {
        let _ = self.events.set(events);
    }

    /// 一次运行的会话：先找自己留着的，再找登记表（重启、升级后接手的会话只在登记表里，找到了
    /// 也留一份）。登记表里的编号可能是重启后别人新开的，对不上开出来的时刻就不是这次运行的。
    /// 调用时持着 `file` 的锁。
    fn session_of(&self, shared: &Shared, run: &Run) -> Option<Arc<Session>> {
        let term = run.term.as_deref()?;
        let mut held = self.held.locked();
        if let Some(session) = held.get(term) {
            return Some(session.clone());
        }
        let session = shared.terms.get(term)?;
        if !mine(run, &session) {
            return None;
        }
        held.insert(term.to_string(), session.clone());
        Some(session)
    }

    /// 现在的整份，带上主机的钟和在等代理的运行。
    pub fn get(&self) -> TaskFile {
        let file = self.file.locked();
        pushed(&file, &self.waiting.locked())
    }

    /// 存着的任务 `id`。
    pub fn task(&self, id: &str) -> Option<Task> {
        self.file.locked().task(id).cloned()
    }

    /// 有没有启用的、会按时运行的任务，步骤还没做完的运行：有就不空闲退出。
    pub fn has_scheduled(&self) -> bool {
        self.file.locked().has_scheduled()
    }

    /// 启用的、按时运行的任务有几个；任务开出来、还没结束的终端有几个。
    pub fn counts(&self) -> (usize, usize) {
        let file = self.file.locked();
        let scheduled = file
            .tasks
            .iter()
            .filter(|task| task.enabled && task.timed())
            .count();
        let terms = file
            .runs
            .iter()
            .filter(|run| run.term.is_some() && run.ended.is_none())
            .count();
        (scheduled, terms)
    }

    /// 订阅 `tasks`：持着锁登记、推快照，和改动的推送不会交错。
    pub fn join(&self, events: &Events, conn: u64, id: u64, out: &Outbox, since: Option<u64>) {
        let file = self.file.locked();
        let now = Now::Items(items(&file, &self.waiting.locked()));
        events.join(conn, id, out, Topic::Tasks, now, since);
    }

    /// 发来的改动（没解析的）里，不认得步骤、任务种类的客户端没写的几项照存着的补上
    /// （[`tasks::fill_absent`]）。
    pub fn fill(&self, params: &mut serde_json::Value) {
        tasks::fill_absent(params, &self.file.locked());
    }

    /// 客户端 `client`（握手报的版本）发来的一串改动：它不认得的任务字段照旧值留下
    /// （[`tasks::keep_unknown`]），任务目录换成没人占着的（[`settle_dirs`]），再照 [`Self::apply`] 执行。
    pub fn apply_from(&self, mut ops: Vec<TaskOp>, client: &str) -> Result<TaskFile> {
        let file = self.file.locked().clone();
        too_late(&ops, &file, &clock::now())?;
        tasks::keep_unknown(&mut ops, &file, client);
        settle_dirs(&mut ops, &file, &crate::dirs::kuai_root().join("tasks"));
        self.apply(&ops)
    }

    /// 执行一串改动，存盘，推给订阅的。
    pub fn apply(&self, ops: &[TaskOp]) -> Result<TaskFile> {
        let mut file = self.file.locked();
        let mut next = file.clone();
        let changed = next.apply(ops)?;
        if changed {
            // 第一次有任务：从现在算起，之前的不算错过
            if next.checked.is_none() {
                let now = clock::now();
                next.checked = Some(now.wall);
                next.checked_utc = Some(utc_minute(&now));
            }
            self.save(&next)?;
            let doing: Vec<String> = (file.runs.iter())
                .filter(|run| run.unfinished())
                .map(|run| run.id.clone())
                .collect();
            *file = next;
            self.notify(&file);
            self.prune_screens(&file);
            // 删了任务、转成了普通会话的：在做的步骤停手
            let kept = |id: &str| file.runs.iter().any(|run| run.id == id && run.unfinished());
            self.going
                .cancel(|id| doing.iter().any(|one| one == id) && !kept(id));
        }
        Ok(pushed(&file, &self.waiting.locked()))
    }

    /// 预设从 `before` 改成了 `after`。没了的：用着它的任务接着在它选的运行环境里运行，不会改到主机上；
    /// 并进了另一个的（`folded`：并掉的、留下的）、撞了编号另起一条的（原来的、新的）：任务改指后一个。
    pub fn follow_presets(
        &self,
        before: &[Preset],
        after: &[Preset],
        folded: Option<(&str, &str)>,
    ) {
        let mut file = self.file.locked();
        let mut next = file.clone();
        for task in &mut next.tasks {
            if let Some((_, to)) = folded.filter(|(from, _)| *from == task.preset.id) {
                task.preset.id = to.to_string();
                continue;
            }
            let gone = (before.iter())
                .find(|preset| preset.id == task.preset.id)
                .filter(|preset| !after.iter().any(|now| now.id == preset.id));
            if let Some(gone) = gone.filter(|_| task.job.is_none() && task.runner.is_none()) {
                task.runner = gone.runner.clone();
            }
        }
        if next != *file {
            *file = next;
            self.commit(&file);
        }
    }

    /// 存盘。到期的还没启动完时，游标停在登记之前（见 [`Hold`]）。
    fn save(&self, file: &TaskFile) -> Result<()> {
        let held = self.hold.lock().unwrap_or_else(|e| e.into_inner()).cursor;
        match held {
            Some((wall, utc)) if file.checked > Some(wall) || file.checked_utc > utc => {
                let mut copy = file.clone();
                copy.checked = file.checked.min(Some(wall));
                copy.checked_utc = file.checked_utc.min(utc);
                tasks::save(&self.path, &copy)
            }
            _ => tasks::save(&self.path, file),
        }
    }

    /// 改了内存里的这一份以后：存盘、推给订阅的，返回存上了没有。存不了盘记日志，内存里的照用。
    fn commit(&self, file: &TaskFile) -> bool {
        let saved = self.save(file);
        if let Err(err) = &saved {
            crate::daemon::log(&format!("Could not save scheduled tasks: {err:#}"));
        }
        self.notify(file);
        saved.is_ok()
    }

    /// 推给订阅的。持着 `file` 的锁调用：推出去的先后和改的先后一致。
    fn notify(&self, file: &TaskFile) {
        if let Some(events) = self.events.get() {
            let now = Now::Items(items(file, &self.waiting.locked()));
            events.publish(Topic::Tasks, now);
        }
    }

    /// `task.screen`：一次运行结束时存下的画面。
    pub fn screen(&self, run: &str) -> Result<Vec<u8>> {
        if !run.starts_with('r') || !run[1..].bytes().all(|b| b.is_ascii_digit()) {
            bail!(tr("运行记录不存在"));
        }
        std::fs::read(self.screens.join(format!("{run}.bin")))
            .map_err(|_| anyhow::anyhow!(tr("未保存终端画面")))
    }

    /// 这次运行的对话，程序自己存的。认不出程序、会话号的报错。
    pub fn talk(&self, id: &str) -> Result<TermSource> {
        let (task, run) = self.task_run(id)?;
        let agent = run.talk();
        let (Some(agent), Some(session)) = (agent, run.resume.as_deref()) else {
            bail!(tr("无法读取该运行的对话"));
        };
        Ok(TermSource {
            agent,
            command: run_launch(&task, &run).to_string(),
            cwd: run_cwd(&task, &run).unwrap_or_default(),
            session: session.to_string(),
        })
    }

    /// 这次运行的任务叫什么、在哪个目录运行：导出它的对话时写。
    pub fn called(&self, id: &str) -> Result<(String, String)> {
        let (task, run) = self.task_run(id)?;
        let cwd = run_cwd(&task, &run).unwrap_or_default();
        Ok((task.name, cwd))
    }

    /// `task.continue`：接着这次运行的程序会话聊；返回会话编号。开终端照会话号恢复原生的程序（对话由
    /// 它读程序自己的记录）；这家程序没有 agent 实现能起会话的，开出来的只是终端。
    /// 会话还开着的先像闲置结束那样结束（存下画面，记成结束）。新建的工作树交给新的会话管，删了的
    /// 建回原处（Claude Code 按目录找会话）。开出来的对话算这次运行的（[`Run::own_chat`]）：已经开着
    /// 的不再开一个，回它的编号。
    pub fn continue_run(
        &self,
        shared: &Arc<Shared>,
        conn: &Arc<crate::conn::Conn>,
        id: &str,
    ) -> Result<String> {
        let (_, run) = self.task_run(id)?;
        if let Some(chat) = (run.chat.as_ref()).filter(|chat| shared.terms.get(chat).is_some()) {
            return Ok(chat.clone());
        }
        // 步骤要用工作树，做完了还收拾它：做完了再接着聊，接上以前也不让它开始
        let turn = self.going.enter(id);
        let (task, mut run) = self.task_run(id)?;
        if turn.is_none() || run.end == Some(End::Ok) && run.unfinished() {
            bail!("{}", tr("请等待运行后的步骤完成，或先停止步骤"));
        }
        let (agent, session) = tasks::continue_target(&run)
            .map(|(agent, session)| (agent, session.to_string()))
            .map_err(|err| anyhow::anyhow!(err))?;
        if run.detached || run.outcome != Outcome::Started {
            bail!(tr("未识别到原会话，无法继续对话"));
        }
        let confirm = match task.custom {
            true => Default::default(),
            false => task.confirm,
        };
        let command = run_launch(&task, &run).to_string();
        // 开不成对话的：命令先拼好，拼不出的不动这次运行
        let plain = match shared.native.launches(agent.id) {
            true => None,
            false => Some(resume_line(&task, agent, &command, confirm, &session)?),
        };
        if run.ended.is_none() {
            let mut file = self.file.locked();
            self.close_run_with(shared, &mut file, id, true, true);
            self.commit(&file);
            if let Some(closed) = file.runs.iter().find(|r| r.id == id) {
                run = closed.clone();
            }
        }
        let repo = match run.repo.is_empty() {
            false => run.repo.clone(),
            true => task.repo.clone(),
        };
        let made = match (&run.worktree, &run.branch) {
            (Some(path), Some(branch)) if !repo.is_empty() => Some(fr_core::worktree::Made {
                repo: repo.clone(),
                path: path.clone(),
                branch: branch.clone(),
                base: run.base.clone().unwrap_or_default(),
            }),
            _ => None,
        };
        if let Some(made) = &made {
            self.spare(id)?;
            let setup = (shared.workspaces.get()).worktree_of(&made.repo, cfg!(windows));
            let failed = (shared.repos).with_write_lock(Path::new(&made.repo), || {
                crate::worktree::rebuild(made, &setup)
            })?;
            crate::worktree::log_failed(made, &failed);
        }
        let cwd = run_cwd(&task, &run)?;
        let open = fr_core::agent::Open {
            agent,
            key: free_key(&shared.terms.keys(), &cwd, 1),
            cwd,
            // 那次在哪里运行的还在哪里
            runner: Some(run.runner.clone().unwrap_or_default()),
            ..Default::default()
        };
        let chat = match plain {
            Some(line) => {
                let open = fr_core::agent::Open {
                    command: line,
                    ..open
                };
                crate::conn::term_open_native(shared, conn, open, &command, made)?
            }
            None => {
                let open = fr_core::agent::Open {
                    command,
                    model: task.model.clone(),
                    effort: task.effort.clone(),
                    resume: session,
                    ..open
                };
                let more = crate::conn::ChatMore {
                    kept: made,
                    confirm,
                    ..Default::default()
                };
                crate::conn::chat_open_native(shared, conn, open, more)?
            }
        };
        self.own_chat(shared, id, &task.name, chat)
    }

    /// 运行 `id` 的工作树要接着用了：正在后台删的停手，已经删开了的等它删完（之后建回来）。
    fn spare(&self, id: &str) -> Result<()> {
        let since = Instant::now();
        loop {
            match self.tidying.locked().get(id) {
                Some(stop) => stop.store(true, Ordering::SeqCst),
                None => return Ok(()),
            }
            if since.elapsed() >= SPARE_WAIT {
                bail!("{}", tr("正在删除此次运行的工作树，请稍后重试"));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// 接着聊开出来的会话算运行 `id` 的：列表里叫任务的名字，记到运行上。
    fn own_chat(&self, shared: &Shared, id: &str, name: &str, chat: String) -> Result<String> {
        if let Err(err) = shared.terms.set(&chat, Some(name), None, None) {
            crate::daemon::log(&format!("Could not name follow-up chat {chat}: {err:#}"));
        }
        let mut file = self.file.locked();
        if let Some(run) = file.run_mut(id) {
            run.chat = Some(chat.clone());
            run.chat_free = false;
            // 删了的工作树建回来了
            run.changes = run.changes.filter(|changes| *changes > 0);
            self.commit(&file);
        }
        Ok(chat)
    }

    /// 编号是 `id` 的运行和它的任务。
    fn task_run(&self, id: &str) -> Result<(Task, Run)> {
        let file = self.file.locked();
        let missing = || fr_core::protocol::ApiError::not_found(tr("运行记录不存在"));
        let run = file
            .runs
            .iter()
            .find(|run| run.id == id)
            .ok_or_else(missing)?;
        let task = file.task(&run.task).ok_or_else(missing)?;
        Ok((task.clone(), run.clone()))
    }

    /// 删掉运行记录里已经没有了的画面：存上盘的这一份、上一份（主文件坏了读它）都没有了的才删。
    /// 只在存盘成功后调用：没存上时盘上的记录还指着它们。
    fn prune_screens(&self, file: &TaskFile) {
        let backup = tasks::load_backup(&self.path);
        self.prune_outputs(|run| file.runs.iter().chain(&backup.runs).any(|r| r.id == run));
        let Ok(entries) = std::fs::read_dir(&self.screens) else {
            return;
        };
        let kept =
            |run: &str| (file.runs.iter().chain(&backup.runs)).any(|r| r.id == run && r.screen);
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !kept(name.trim_end_matches(".bin")) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    /// 常驻进程启动后调用：起调度的线程。
    pub fn start(shared: &Arc<Shared>) {
        let weak = Arc::downgrade(shared);
        let tick = std::env::var("FR_KUAID_TASK_TICK")
            .ok()
            .and_then(|ms| ms.parse().ok())
            .map_or(TICK, Duration::from_millis);
        let spawned = std::thread::Builder::new()
            .name("kuaid-tasks".into())
            .spawn(move || schedule_loop(weak, tick));
        if let Err(err) = spawned {
            crate::daemon::log(&format!("Could not start scheduler thread: {err}"));
        }
    }

    /// `task.run`：立即运行一次。
    pub fn run_now(&self, shared: &Arc<Shared>, id: &str) -> Result<Run> {
        let task = self
            .file
            .locked()
            .task(id)
            .cloned()
            .with_context(|| tf!("任务 {id} 不存在", id))?;
        // 设了代理、还没就绪：先回「等待代理就绪」（带着占好的运行记录编号，记下来还是它），在后台等
        // （最多 10 分钟）再照常启动、记录
        if let Some(proxy) = crate::proxy::blocked() {
            let at = clock::now().wall;
            let waiting = Run {
                id: self.file.locked().reserve_run(),
                task: task.id.clone(),
                at,
                started: now_secs(),
                trigger: Trigger::Manual,
                outcome: Outcome::Waiting,
                wait: Some(fr_core::proxy::Wait {
                    proxy,
                    since: now_secs() * 1000,
                    run: run_name(&task),
                }),
                ..Default::default()
            };
            let (shared, id) = (shared.clone(), waiting.id.clone());
            std::thread::spawn(move || {
                let tasks = &shared.tasks;
                tasks.start_run(&shared, &task, at, Trigger::Manual, None, id);
            });
            return Ok(waiting);
        }
        let at = clock::now().wall;
        Ok(self.start_run(shared, &task, at, Trigger::Manual, None, String::new()))
    }

    /// 看一次时间：登记到点的，跟着在运行的。
    fn tick(&self, shared: &Arc<Shared>) {
        // 刚启动的第一次：上次中途退出的，已经启动过的不再启动；命令没输完的（`retry`）照没启动过算
        let startup = self.first.swap(false, Ordering::SeqCst);
        let retry = match startup {
            true => {
                self.reap();
                self.undelivered(shared)
            }
            false => HashSet::new(),
        };
        // 先跟着已有的运行：kuaid 重启后旧记录先结清，再开新的会话
        self.follow(shared);
        let current = clock::now();
        let (now, offset) = (current.wall, current.clock.offset);
        let shifted = self
            .offset
            .locked()
            .replace(offset)
            .is_some_and(|old| old != offset);
        let (host, utc) = (Zone::of_clock(&current.clock), utc_minute(&current));
        let mut file = self.file.locked();
        let before = file.checked.map(|checked| (checked, file.checked_utc));
        let mut changed = false;
        let mut jobs: Vec<Job> = Vec::new();
        let mut over = Vec::new();
        if let Some((checked, checked_utc)) = before {
            // 自己带时区的任务另用一个游标，主机的钟跳了、换了时区都不影响
            let since = checked_utc.unwrap_or_else(|| host.secs_of(&checked).div_euclid(60));
            // 时区偏移变了（夏令时）：墙上的钟跳了，不当成停机或回拨，也不补跑拨快时不存在的时刻；
            // 从这一分钟起算
            let prev = start_from(checked, now, shifted);
            let span = Span {
                prev,
                now,
                since,
                utc,
                host,
            };
            if now > prev || utc > since {
                let (due, skipped, spent) = derive(&file, &span, |task, at| {
                    startup && launched(&file, task, at, &retry)
                });
                jobs = due;
                for run in skipped {
                    file.add_run(run);
                    changed = true;
                }
                if startup {
                    over = self.replaced(shared, &mut file, &jobs);
                    changed |= !over.is_empty();
                }
                // 错过以后选了跳过的一次性任务：这一次的计划用掉了，停用（和运行过的一样加修订号）
                for id in spent {
                    if let Some(task) = file.task(&id).cloned() {
                        changed |= spend(&mut file, &task);
                    }
                }
            }
            let next = advance(checked, now);
            let next_utc = match utc < since && since - utc <= BACKWARD {
                true => since,
                false => utc,
            };
            if next != checked || prev != checked || Some(next_utc) != checked_utc {
                file.checked = Some(next);
                file.checked_utc = Some(next_utc);
                changed |= !file.tasks.is_empty();
            }
        } else {
            file.checked = Some(now);
            file.checked_utc = Some(utc);
        }
        if !jobs.is_empty() {
            let mut hold = self.hold.locked();
            if hold.inflight == 0 {
                hold.cursor = before;
            }
            hold.inflight += jobs.len();
        }
        if changed {
            self.commit(&file);
        }
        drop(file);
        for (task, run) in over {
            self.report(shared, task.as_ref(), &run);
        }
        if !jobs.is_empty() {
            self.dispatch(shared, jobs);
        }
        // 上一个常驻进程留下的、换程序没换成时留着的
        self.start_owed(shared);
        self.carry_on(shared);
        self.revive(shared);
    }

    /// 到期的交给工作线程启动（最多 [`MAX_STARTS`] 个线程），调度线程不等。
    fn dispatch(&self, shared: &Arc<Shared>, jobs: Vec<Job>) {
        let spawn = {
            let mut queue = self.queue.locked();
            queue.jobs.extend(jobs);
            let spawn = queue
                .jobs
                .len()
                .min(MAX_STARTS.saturating_sub(queue.workers));
            queue.workers += spawn;
            spawn
        };
        for _ in 0..spawn {
            let worker = shared.clone();
            let started = std::thread::Builder::new()
                .name("kuaid-task-start".into())
                .spawn(move || Tasks::drain(&worker));
            if let Err(err) = started {
                crate::daemon::log(&format!(
                    "Could not start scheduled task worker thread: {err}"
                ));
                Tasks::drain(shared);
            }
        }
    }

    /// 工作线程：一条一条取到期的运行启动，取空了退出。
    fn drain(shared: &Arc<Shared>) {
        let tasks = &shared.tasks;
        loop {
            let job = {
                let mut queue = tasks.queue.locked();
                match queue.jobs.pop_front() {
                    Some(job) => job,
                    None => {
                        queue.workers -= 1;
                        return;
                    }
                }
            };
            // 等的时候任务可能被删了、停用了：启动前按现在的任务来
            let task = {
                let file = tasks.file.locked();
                file.task(&job.task).filter(|task| task.enabled).cloned()
            };
            let Some(task) = task else {
                drop(Finish(tasks));
                continue;
            };
            let slow = steps::slow(&task);
            let start = {
                let shared = shared.clone();
                move || {
                    let hold = Some(Finish(&shared.tasks));
                    let id = String::new();
                    (shared.tasks).start_run(&shared, &task, job.at, job.trigger, hold, id);
                }
            };
            // 运行前有步骤要做的可能很久：不占着启动线程
            match slow {
                true => drop(std::thread::spawn(start)),
                false => start(),
            }
        }
    }

    /// 一条到期的运行启动完了：都完了，存盘的游标放开、跟上来。
    fn finish_job(&self) {
        let released = {
            let mut hold = self.hold.lock().unwrap_or_else(|e| e.into_inner());
            hold.inflight = hold.inflight.saturating_sub(1);
            let released = hold.inflight == 0 && hold.cursor.is_some();
            if released {
                hold.cursor = None;
            }
            released
        };
        if released {
            let file = self.file.locked();
            self.commit(&file);
        }
    }

    /// 运行一次：开终端，记一条运行记录（跳过、失败的也记），再输入命令。`hold`：到点登记的
    /// （存盘的游标停着，见 [`Hold`]），命令输完才放开：常驻进程在这之前退出的，重启后重新排。
    /// `id`：占好的运行记录编号（等代理的立即运行），空着现在占。
    /// 运行前有步骤要做的，「立即运行」的马上回，步骤在后台做。
    fn start_run(
        &self,
        shared: &Arc<Shared>,
        task: &Task,
        at: Wall,
        trigger: Trigger,
        mut hold: Option<Finish>,
        id: String,
    ) -> Run {
        let id = match id.is_empty() {
            true => self.file.locked().reserve_run(),
            false => id,
        };
        let mut run = Run {
            id,
            task: task.id.clone(),
            at,
            started: now_secs(),
            trigger,
            ..Default::default()
        };
        // 触发器叫起来的：它说的原因；重试的：第几次
        let owed = (self.file.locked().owed.iter())
            .find(|one| one.run == run.id)
            .cloned();
        if let Some(owed) = owed {
            run.cause = owed.summary;
            run.attempt = owed.attempt;
            run.inside = self.during(shared, &task.id, owed.changed);
        }
        // 检查「上一次仍在运行」和登记这一次之间占着位，同时来的两次不会都通过。仅一次的也跳过：能和它撞上的只有
        // 刚点的「立即运行」
        let _slot = match task.overlap {
            Overlap::Skip => match self.reserve(shared, task) {
                Some(slot) => Some(slot),
                None => {
                    run.outcome = Outcome::Skipped;
                    run.reason = tr("上一次仍在运行").to_string();
                    return self.record(shared, task, run);
                }
            },
            Overlap::Run => None,
        };
        // 改动是上一次运行时有的：多半是它自己改的，再运行就没完没了
        if run.inside {
            let why = match task.overlap {
                Overlap::Skip => Some(tr("改动发生在上一次运行期间")),
                _ if self.echoes(&task.id) >= ECHOES => {
                    Some(tr("连续多次由任务运行期间的改动触发，已停止"))
                }
                _ => None,
            };
            if let Some(why) = why {
                run.outcome = Outcome::Skipped;
                run.reason = why.to_string();
                return self.record(shared, task, run);
            }
        }
        // 设了代理、还没就绪：先等它，再建工作树、开终端（等的时候占着上面的位，算「仍在运行」）
        if let Some((outcome, reason)) = self.wait_proxy(task, &run, || false) {
            run.outcome = outcome;
            run.reason = reason;
            return self.record(shared, task, run);
        }
        // 等代理、做步骤都要一会儿：每一步之后按现在的任务来
        let task = match self.recheck(task, trigger) {
            Ok(task) => task,
            Err(reason) => return self.dropped(shared, task, run, reason),
        };
        run.steps = steps::listed(shared, &task);
        // 编号是刚占的，没有别人在做
        let Some(turn) = self.going.enter(&run.id) else {
            return run;
        };
        let shown = steps::slow(&task);
        if shown {
            if !self.begin(&task, &mut run) {
                return run;
            }
            // 已经记在盘上了，不用再停着游标
            drop(hold.take());
            if trigger == Trigger::Manual {
                let (shared, begun) = (shared.clone(), run.clone());
                std::thread::spawn(move || {
                    (shared.tasks).go_on(&shared, task, run, shown, false, Vec::new(), turn)
                });
                return begun;
            }
        }
        self.go_on(shared, task, run, shown, hold.is_some(), Vec::new(), turn)
    }

    /// 做运行前的步骤（做过了的跳过），开终端，记下这次运行，输入命令。`shown`：步骤怎么样随时写进运行记录
    /// （见 `steps`）；`env`：做过的步骤给的环境变量。
    #[allow(clippy::too_many_arguments)]
    fn go_on(
        &self,
        shared: &Arc<Shared>,
        mut task: Task,
        mut run: Run,
        mut shown: bool,
        hold: bool,
        mut env: Vec<(String, String)>,
        turn: steps::Turn,
    ) -> Run {
        // 清理工作树、「继续对话」只认启动时的这几样，任务之后改了也不跟着变
        run.repo = task.repo.clone();
        run.command = task.program_command().to_string();
        run.launch = task.program_command().to_string();
        run.stays = task.stays();
        if !task.before.is_empty() {
            // 步骤在这次运行的目录里做：仓库不在了、任务目录用不了的照运行失败记
            if let Err(err) = self.place(&task) {
                run.outcome = Outcome::Failed;
                run.reason = format!("{err:#}");
                run.skip_rest();
                return self.record(shared, &task, run);
            }
            match self.before(shared, &mut task, &mut run, shown, env, &turn) {
                steps::Before::Go(given) => env = given,
                steps::Before::Left => return run,
                steps::Before::Over => {
                    self.wrap(&task, &mut run);
                    return self.record(shared, &task, run);
                }
            }
        }
        let opened = loop {
            // 正在换成新程序：等着。换成了由它接着启动（没启动完的都记在盘上），没换成的接着来。工作树
            // 已经建了的也先记下，不然它又建一个
            if shared.terms.opens_held() && !shown && run.worktree.is_some() {
                shown = self.begin(&task, &mut run);
            }
            shared.terms.wait_opens();
            run.outcome = Outcome::Started;
            let opened = match turn.cancelled() {
                true => Ok(None),
                false => self.launch(shared, &task, &env, &mut run, &turn),
            };
            match opened {
                // 刚要开就换了
                Err(_) if shared.terms.opens_held() && !turn.cancelled() => {}
                opened => break opened,
            }
        };
        // 开的时候取消了：开好了的也结束掉
        if !turn.seal() {
            if let Some(term) = run.term.take() {
                shared.terms.close(&term);
            }
            (run.outcome, run.pending, run.term_at) = (Outcome::Skipped, false, 0);
            run.reason = tr("已取消").to_string();
            self.wrap(&task, &mut run);
            return self.record(shared, &task, run);
        }
        let typing = opened.unwrap_or_else(|err| {
            run.outcome = Outcome::Failed;
            run.reason = format!("{err:#}");
            // 步骤可能改过文件：和步骤失败一样，有改动的留着、写明
            match steps::slow(&task) {
                true => self.wrap(&task, &mut run),
                false => self.undo(&mut run),
            }
            run.skip_rest();
            crate::daemon::log(&format!("Scheduled task '{}' failed: {err:#}", task.name));
            None
        });
        let recorded = self.record(shared, &task, run);
        if let Some(typing) = typing {
            self.type_in(shared, typing, &task, &recorded, hold);
        }
        recorded
    }

    /// 等代理、运行前检查这些要等一会儿的步骤之后，按现在的任务来（改了的用改过的）。删了的是
    /// `Err(None)`：不再运行、不记；到点、触发器叫的，任务暂停了、计划或触发器改了的是 `Err(Some(原因))`：记成跳过。
    /// 点「立即运行」的、重试的只看删没删。
    fn recheck(&self, task: &Task, trigger: Trigger) -> Result<Task, Option<&'static str>> {
        let file = self.file.locked();
        let current = file.task(&task.id).ok_or(None)?;
        if trigger.planned() {
            if !current.enabled {
                return Err(Some(PAUSED));
            }
            let changed = match trigger {
                Trigger::Event => current.on != task.on,
                _ => current.schedule != task.schedule,
            };
            if changed {
                return Err(Some(RESCHEDULED));
            }
        }
        Ok(current.clone())
    }

    /// [`Self::recheck`] 不让运行的这一次：删了的不记，别的记成跳过。
    fn dropped(
        &self,
        shared: &Shared,
        task: &Task,
        mut run: Run,
        why: Option<&'static str>,
    ) -> Run {
        run.outcome = Outcome::Skipped;
        if let Some(why) = why {
            run.reason = tr(why).to_string();
        }
        self.record(shared, task, run)
    }

    /// 这次运行不再算在等代理（要记下运行记录了、或者不记了）：从推给客户端的那份里拿掉，返回有没有
    /// 拿掉。持着 `file` 的锁调用。
    fn unshow(&self, id: &str) -> bool {
        self.cancelled.locked().remove(id);
        let mut waiting = self.waiting.locked();
        let before = waiting.len();
        waiting.retain(|shown| shown.id != id);
        waiting.len() != before
    }

    /// 记下运行记录以后在后台输入命令。输完（[`Self::delivered`]）以前运行记录带着
    /// [`Run::pending`]；`hold` 的，存盘的游标也停到那时。
    fn type_in(&self, shared: &Arc<Shared>, typing: Typing, task: &Task, run: &Run, hold: bool) {
        if hold {
            // 这一张占位由输命令的线程放开：工作线程放开它自己那张时游标还停着
            self.hold.lock().unwrap_or_else(|e| e.into_inner()).inflight += 1;
        }
        let (weak, native) = (Arc::downgrade(shared), shared.native.clone());
        let (task, run, asking) = (task.clone(), run.id.clone(), asking_wait(run));
        std::thread::spawn(move || {
            let Typing {
                session,
                line,
                paste,
            } = typing;
            let (term, term_at) = (session.id.clone(), session.created_at());
            let typed = line.is_none_or(|line| type_line(&session, line));
            let reason =
                (paste.filter(|_| typed)).and_then(|paste| paste.hand(&session, &native, asking));
            // 常驻进程在退出，终端是它结束的：运行记录还带着「还没输完」，重启后重新排
            let Some(shared) = Weak::upgrade(&weak) else {
                return;
            };
            let closing = shared.tasks.closing.load(Ordering::SeqCst);
            if closing && (!typed || reason.is_some()) {
                return;
            }
            shared
                .tasks
                .delivered(&shared, &term, term_at, reason, &task);
            shared.tasks.settle(&run);
            if hold {
                shared.tasks.finish_job();
            }
        });
    }

    /// 启动前等代理就绪（最多 [`crate::proxy::background_limit`]）：等的时候这次运行以
    /// [`Outcome::Waiting`] 推给订阅的（不存盘）。就绪了是 None；取消了（`stop` 说不等了也是）、超时了是
    /// 要记的结果和原因。
    fn wait_proxy(
        &self,
        task: &Task,
        run: &Run,
        stop: impl Fn() -> bool,
    ) -> Option<(Outcome, String)> {
        let id = run.id.clone();
        let waited = crate::proxy::wait_ready(
            &run_name(task),
            Some(crate::proxy::background_limit()),
            || stop() || self.cancelled.locked().contains(&id),
            |wait| {
                // 等完了（无论结果）不在这里拿掉：记下运行记录时一起换掉（[`Self::unshow`]），
                // 客户端跟着这个编号不会断档
                let Some(wait) = wait else {
                    return;
                };
                let file = self.file.locked();
                {
                    let mut waiting = self.waiting.locked();
                    waiting.retain(|shown| shown.id != id);
                    let shown = Run {
                        id: id.clone(),
                        outcome: Outcome::Waiting,
                        wait: Some(wait),
                        ..run.clone()
                    };
                    waiting.insert(0, shown);
                }
                self.notify(&file);
            },
        );
        match waited {
            crate::proxy::Waited::Ready => None,
            crate::proxy::Waited::Cancelled => {
                Some((Outcome::Skipped, tr("已取消等待代理").to_string()))
            }
            crate::proxy::Waited::TimedOut(proxy) => {
                Some((Outcome::Failed, crate::proxy::timed_out(&proxy)))
            }
        }
    }

    /// `task.cancel`：在等代理的、在做运行前的步骤的不再运行，记成「已跳过」；在做运行后的步骤的，剩下的
    /// 不做；没成、等着重试的不再重试。在做运行内容的见 [`Self::stop`]。
    pub fn cancel(&self, run: &str) -> Result<()> {
        if self.going.cancel(|id| id == run) {
            return Ok(());
        }
        {
            let mut file = self.file.locked();
            if file.drop_retry(run) {
                self.commit(&file);
                return Ok(());
            }
        }
        let waiting = self.waiting.locked().iter().any(|shown| shown.id == run);
        if !waiting {
            bail!(fr_core::protocol::ApiError::not_found(tr(
                "该运行没有可取消的步骤"
            )));
        }
        self.cancelled.locked().insert(run.to_string());
        Ok(())
    }

    /// `task.cancel` 时在做运行内容的：结束会话，记成「已停止」，不重试、不报。不在做的返回 false。
    pub fn stop(&self, shared: &Shared, run: &str) -> bool {
        let mut file = self.file.locked();
        let Some(going) = file.run_mut(run).filter(|run| run.stoppable()) else {
            return false;
        };
        going.end = Some(End::Interrupted);
        (going.stopped, going.pending) = (true, false);
        self.close_run(shared, &mut file, run, true);
        file.trim_snaps();
        self.commit(&file);
        // 断了、正要接着跑的
        self.going.cancel(|id| id == run);
        true
    }

    /// `task.redo`：运行后失败的那一步从头重做，接着做后面的。
    pub fn redo(&self, shared: &Arc<Shared>, run: &str) -> Result<()> {
        {
            let mut file = self.file.locked();
            let ready = file.snap(run).is_some();
            let Some(failed) = (file.run_mut(run)).filter(|run| ready && run.redoable()) else {
                bail!(fr_core::protocol::ApiError::not_found(tr(
                    "该运行没有可重试的步骤"
                )));
            };
            if let Some(tree) = &failed.worktree
                && !Path::new(tree).is_dir()
            {
                bail!(tf!("工作树 {path} 已删除，无法重试", path = tree));
            }
            failed.redo();
            self.commit(&file);
        }
        self.carry_on(shared);
        Ok(())
    }

    /// 时刻 `changed`（1970 年以来的毫秒，0 是不知道）落在任务 `id` 的哪一次运行期间没有。
    fn during(&self, shared: &Shared, id: &str, changed: u64) -> bool {
        let runs: Vec<Run> = (self.file.locked().runs_of(id))
            .filter(|run| run.started * 1000 <= changed)
            // 没开终端、没做过步骤的什么都没动过
            .filter(|run| run.term.is_some() || run.steps.iter().any(|step| step.started.is_some()))
            .cloned()
            .collect();
        (runs.iter()).any(|run| changed <= (self.worked_until(shared, run) + TRAIL) * 1000)
    }

    /// 这次运行干活干到什么时候（1970 年以来的秒数）：会话里的、步骤都算，还在干的是现在。
    fn worked_until(&self, shared: &Shared, run: &Run) -> u64 {
        let now = now_secs();
        let session = (run.ended.is_none())
            .then(|| self.session_of(shared, run))
            .flatten();
        let own = match session {
            None => run.started + run.seconds.unwrap_or_default(),
            Some(session) => {
                let glance = session.glance();
                let idle = match session.over() {
                    Some(over) => over,
                    None if run.direct => Duration::ZERO,
                    None => glance.work.or(glance.quiet).unwrap_or_default(),
                };
                now.saturating_sub(idle.as_secs())
            }
        };
        let steps = (run.steps.iter()).filter_map(|step| {
            let since = step.started?;
            Some(match step.seconds {
                Some(seconds) => since + seconds,
                None if step.state.left() => now,
                None => since,
            })
        });
        steps.fold(own, u64::max)
    }

    /// 任务 `id` 最近连着几次是自己运行期间的改动叫起来的。
    fn echoes(&self, id: &str) -> usize {
        (self.file.locked().runs_of(id))
            .take_while(|run| run.inside)
            .count()
    }

    /// 占位：这个任务已经有一次在启动、或者上一次仍在运行时没有。
    fn reserve(&self, shared: &Shared, task: &Task) -> Option<Slot<'_>> {
        let mut starting = self.starting.locked();
        if starting.contains(&task.id) || self.still_running(shared, task) {
            return None;
        }
        starting.insert(task.id.clone());
        Some(Slot {
            tasks: self,
            id: task.id.clone(),
        })
    }

    /// 替程序信任运行的目录（需要的话）、开终端，返回要输入的命令（由 [`Self::type_in`] 等提示符出来再
    /// 输；直接运行命令的多半没有）。没选仓库的在任务目录里运行，没有就新建。准备的时候取消了的不开。
    fn launch(
        &self,
        shared: &Arc<Shared>,
        task: &Task,
        given: &[(String, String)],
        run: &mut Run,
        turn: &steps::Turn,
    ) -> Result<Option<Typing>> {
        // 命令提示符这样的 shell 里 `opencode run` 收不到提示词：不开终端（不然带着空消息运行一次）
        if task.job.is_none() && task.launch.unreachable_in(shell_kind(&task.shell)) {
            bail!("{}", tr(tasks::CMD_NO_PROMPT));
        }
        // 终端会话按这个目录起名（`目录␟序号`）
        let place = self.place(task)?;
        let mut cwd = match task.in_task_dir() {
            true => crate::dirs::shown(&place.to_string_lossy()),
            false => task.repo.clone(),
        };
        let key_base = cwd.clone();
        if let Some(path) = &run.worktree {
            cwd = path.clone();
        }
        // 任务目录是 Kuai 建的，一律信任
        if (task.trust || task.in_task_dir())
            && let Some(note) = ensure_trust(task, &cwd, run)
        {
            run.reason = note;
        }
        run.direct = task.direct();
        let runner = runner_of(shared, task);
        // 直接运行的：命令经 shell，插件给的程序直接起。带了什么等终端开出来再认领
        let mut carried = String::new();
        let (mut shell, mut program) = match (run.direct, &task.job) {
            (false, _) => (task.shell.clone(), None),
            (true, Some(job)) if job.plugged().is_some() => {
                let about = fr_plugin::proto::TaskName {
                    id: task.id.clone(),
                    name: task.name.clone(),
                };
                let plan = (shared.native).job_plan(job, &cwd, about)?;
                (Vec::new(), Some(plan))
            }
            (true, _) => {
                let (shell, key) = direct_shell(task, &cwd, runner.is_none());
                carried = key;
                (shell, None)
            }
        };
        let boxed = match runner {
            Some(picked) => {
                let boxed = box_task(shared, task, picked, &cwd, given)?;
                run.runner = Some(boxed.picked.clone());
                Some(boxed)
            }
            None => None,
        };
        let own_shell = shell_kind(&task.shell);
        let launch = match &boxed {
            Some(boxed) if task.job.is_some() => {
                program = Some(shared.native.boxed_program(boxed)?);
                None
            }
            Some(boxed) => {
                let launch = boxed.launch(&task.launch.typed(), own_shell)?;
                let launch = prepare(&launch, &cwd, Way::Boxed, For::Nobody).carrying(&task.prompt);
                if run.direct {
                    shell = in_shell(task, &launch.line(own_shell, true, &[], ""));
                }
                Some(launch)
            }
            None => None,
        };
        if turn.cancelled() {
            return Ok(None);
        }
        // 取序号和开终端放在一起：两个任务同时开，不会挑到同一个序号
        static OPEN: Mutex<()> = Mutex::new(());
        let opened = {
            let _open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
            // 从 2 起：1.5 里第 1 个是仓库页自己开的
            let key = free_key(&shared.terms.keys(), &key_base, 2);
            let mut env = vec![(TASK_ENV.to_string(), task.id.clone())];
            env.extend(task::prompt_env(task.program_command(), &task.prompt));
            env.extend(given.iter().cloned());
            env.extend(boxed.iter().flat_map(|boxed| boxed.env.iter().cloned()));
            let size = Size::new(SIZE.0, SIZE.1);
            // 会话叫任务的名字，图标照它的预设
            let start = fr_core::protocol::SessionStart {
                name: task.name.clone(),
                command: task.program_command().to_string(),
                icon: task.preset.icon.clone(),
                hue: task.preset.hue,
                chat: false,
                term: false,
                runner: run.runner.clone(),
            };
            match program {
                Some(plan) => {
                    env.extend(plan.env);
                    (shared.terms).open_program(&key, &plan.cwd, size, env, plan.argv, Some(start))
                }
                None if run.direct => {
                    (shared.terms).open_program(&key, &cwd, size, env, shell, Some(start))
                }
                None => (shared.terms).open_detached(&key, &cwd, size, env, shell, Some(start)),
            }
        };
        let session = opened?;
        crate::mcp::attach(&carried, &session.id);
        run.term = Some(session.id.clone());
        run.term_at = session.created_at();
        let shell = own_shell;
        if let Some(boxed) = boxed {
            session.wrap(boxed.wrapped, &boxed.picked.label);
        }
        if run.direct {
            let paste = (task.job.is_none())
                .then(|| {
                    let launch = launch.unwrap_or_else(|| {
                        prepare(&task.launch, &session.cwd, Way::Own, For::Nobody)
                            .carrying(&task.prompt)
                    });
                    Paste::of(launch.launch(), shell, task.prompt.clone())
                })
                .flatten();
            run.pending = paste.is_some();
            return Ok(paste.map(|paste| Typing {
                session,
                line: None,
                paste: Some(paste),
            }));
        }
        run.pending = true;
        // 带上状态钩子（见 `crate::hooks`）：程序做完了就知道，不用看屏幕猜
        let (launch, mode) = match launch {
            Some(launch) => (launch, None),
            None => {
                let who = For::Term(&session.id);
                let launch =
                    prepare(&task.launch, &session.cwd, Way::Own, who).carrying(&task.prompt);
                match chosen_mode(&shared.native, launch.launch()) {
                    Some(mode) => (launch.pasted(), Some(mode)),
                    None => (launch, None),
                }
            }
        };
        let line = launch.line(shell, true, &session.lifted(), "");
        let paste = Paste::of(launch.launch(), shell, task.prompt.clone())
            .map(|paste| Paste { mode, ..paste });
        Ok(Some(Typing {
            session,
            line: Some(line),
            paste,
        }))
    }

    /// 不运行了：运行前建的工作树照结束时那样收拾。
    fn wrap(&self, task: &Task, run: &mut Run) {
        run.skip_rest();
        if run.worktree.is_some() {
            run.ended = Some(now_secs());
            self.tidy(run, Some(task));
        }
    }

    /// 没开成：为它建的工作树删掉。
    fn undo(&self, run: &mut Run) {
        let Some(path) = run.worktree.take() else {
            return;
        };
        let (branch, base) = (run.branch.take(), run.base.take());
        let repo = Path::new(&run.repo);
        crate::worktree::remove(repo, &path, branch.as_deref(), base.as_deref());
        if std::mem::take(&mut run.trusted) {
            untrust(&run.command, run.trust_file.as_deref(), &path);
        }
        run.trust_file = None;
    }

    /// 这次运行在哪个目录：选了仓库的是仓库（不在了报错）；没选的是任务目录，没有就新建、认领
    /// （[`claim_dir`]）。
    fn place(&self, task: &Task) -> Result<PathBuf> {
        if !task.in_task_dir() {
            let repo = PathBuf::from(&task.repo);
            if !repo.is_dir() {
                bail!("{}", tf!("仓库不存在：{path}", path = task.repo.as_str()));
            }
            return Ok(repo);
        }
        let dir = run_dir("", &task.dir)?;
        // 真在这个目录里开过终端才算运行过：因目录被占而失败、跳过的不算
        let file = self.file.locked().clone();
        let ran = (file.runs_of(&task.id))
            .any(|run| run.outcome == Outcome::Started && run.term.is_some());
        claim_dir(&dir, &task.id, ran, &file)?;
        Ok(dir)
    }

    /// 命令输完了（`reason` 是没送到的原因）：这次运行（按终端编号和开出来的时刻找）去掉「还没
    /// 输完」，补上说明；到点的一次性任务这时才用掉计划。权限比选的宽松的算运行失败：什么都还没做，结束掉。
    fn delivered(
        &self,
        shared: &Shared,
        term: &str,
        term_at: u64,
        reason: Option<&'static str>,
        task: &Task,
    ) {
        let mut file = self.file.locked();
        let Some(id) = (file.runs.iter())
            .find(|run| run.term.as_deref() == Some(term) && run.term_at == term_at)
            .map(|run| run.id.clone())
        else {
            return;
        };
        // 接着跑的没接上：程序没起来、会话号认不得了
        if let Some(reason) = reason
            && let Some(run) = file.run_mut(&id).filter(|run| run.cuts > 0)
        {
            run.pending = false;
            self.commit(&file);
            drop(file);
            return self.unable(shared, &id, tr(reason));
        }
        let failed = reason == Some(TOO_LOOSE);
        if failed {
            self.close_run(shared, &mut file, &id, true);
        }
        let Some(run) = file.run_mut(&id) else {
            return;
        };
        run.pending = false;
        // 还没输完就被用户停下的，不是没送到
        if let Some(reason) = reason.filter(|_| !run.stopped) {
            add_reason(run, tr(reason));
        }
        if failed {
            run.outcome = Outcome::Failed;
            let about = fr_core::notice::TaskRef {
                id: task.id.clone(),
                name: task.name.clone(),
                run: id.clone(),
            };
            shared.native.task_failed(about, &run.reason);
        }
        let spends = spends_once(run, task);
        if spends {
            spend(&mut file, task);
        }
        self.paid(&mut file, &id);
        self.commit(&file);
    }

    /// 常驻进程刚启动：上次开了终端、命令没输完（[`Run::pending`]）就退出了的运行，记成失败（还开着的
    /// 终端结束掉，工作树照常收拾），返回它们的编号：到点的那次不算启动过，照错过的重新排。记着启动时的
    /// 任务的（[`tasks::TaskFile::resumable`]，开始做步骤时就不停着游标了）不算失败：由 [`Self::carry_on`] 接着
    /// 开终端，做过的步骤不重做。接着跑的（[`Run::cuts`]）活干过一半，不从头运行，再接一次。
    fn undelivered(&self, shared: &Shared) -> HashSet<String> {
        let left = std::mem::take(&mut *self.left_pending.locked());
        let mut file = self.file.locked();
        let (again, left): (Vec<Run>, Vec<Run>) = (file.runs.iter())
            .filter(|run| run.pending && left.contains(&run.id))
            .cloned()
            .partition(|run| run.cuts > 0);
        let (kept, ids): (Vec<Run>, Vec<Run>) =
            left.into_iter().partition(|run| file.resumable(run));
        let changed = !(again.is_empty() && kept.is_empty() && ids.is_empty());
        let mut over = Vec::new();
        for run in again {
            if let Some(session) = run.term.as_deref().and_then(|t| shared.terms.get(t))
                && mine(&run, &session)
            {
                shared.terms.close(&session.id);
            }
            match run.ended {
                Some(_) => file.run_mut(&run.id).expect("上面刚找到").pending = false,
                None => over.extend(self.bereft(shared, &mut file, &run.id)),
            }
        }
        for run in kept {
            if let Some(session) = run.term.as_deref().and_then(|t| shared.terms.get(t))
                && mine(&run, &session)
            {
                shared.terms.close(&session.id);
            }
            if let Some(run) = file.run_mut(&run.id) {
                run.reopen();
            }
        }
        let ids: Vec<String> = ids.into_iter().map(|run| run.id).collect();
        // 点「立即运行」的不会再排，说一声
        let mut lost: Vec<Run> = Vec::new();
        for id in &ids {
            let Some(run) = file.runs.iter().find(|run| run.id == *id).cloned() else {
                continue;
            };
            if run.ended.is_none() {
                self.close_run(shared, &mut file, id, true);
            } else if let Some(session) = run.term.as_deref().and_then(|t| shared.terms.get(t))
                && mine(&run, &session)
            {
                // 退出前已记成结束，终端交接给了新的常驻进程
                shared.terms.close(&session.id);
            }
            if let Some(run) = file.run_mut(id) {
                run.pending = false;
                run.outcome = Outcome::Failed;
                add_reason(run, tr(INTERRUPTED));
            }
            // 到点的照错过的重新排，触发器叫的、重试的还记着；点「立即运行」的照重试的规则来
            if run.trigger == Trigger::Manual && !file.owe(id, now_secs()) {
                lost.extend(file.runs.iter().find(|run| run.id == *id).cloned());
            }
        }
        if changed {
            self.commit(&file);
        }
        let lost: Vec<_> = (lost.into_iter())
            .map(|run| {
                let name = file.task(&run.task).map(|task| task.name.clone());
                let about = fr_core::notice::TaskRef {
                    id: run.task,
                    name: name.unwrap_or_default(),
                    run: run.id,
                };
                (about, run.reason)
            })
            .collect();
        drop(file);
        for (about, reason) in lost {
            shared.native.task_failed(about, &reason);
        }
        for (task, run) in over {
            self.report(shared, task.as_ref(), &run);
        }
        ids.into_iter().collect()
    }

    /// 这个任务有没有一次还在运行（开着的运行里有一次 [`running`]）。
    fn still_running(&self, shared: &Shared, task: &Task) -> bool {
        let stays = stays(task);
        let file = self.file.locked();
        let open: Vec<Run> = file
            .runs_of(&task.id)
            .filter(|run| {
                run.unfinished() || run.outcome == Outcome::Started && run.ended.is_none()
            })
            .cloned()
            .collect();
        open.iter().any(|run| {
            // 在做运行前、运行后的步骤；断了，等着接着跑
            let doing = run.unfinished() && run.end == Some(End::Ok);
            if run.outcome == Outcome::Waiting || doing || run.cut {
                return true;
            }
            let Some(session) = self.session_of(shared, run) else {
                return false;
            };
            // 停在那里等人的不算：一直没人答，之后的都不运行了。等额度重置的算
            if run.limit.is_some() {
                return session.is_alive();
            }
            if self.asking(shared, run, &session) {
                return false;
            }
            // 第一轮答完了：人接着聊、正在答的才算
            if run.end.is_some() && !run.unfinished() {
                use fr_core::agent::Status;
                return shared.native.stage(&session.id) == Some(Status::Running);
            }
            // 直接运行命令的，运行完会话就结束；AI 刚答完、还没轮到运行后的步骤的也算
            if run.direct || run.unfinished() {
                return session.is_alive();
            }
            let age = now_secs().saturating_sub(opened_at(run));
            running(stays, &session.glance(), age, || session.busy())
        })
    }

    /// 记下一次运行；正式的一次性触发用掉计划，任务停用（点「立即运行」的试运行不算；命令还没输完
    /// 的输完再算，见 [`Self::delivered`]）；超出「保留会话」的旧会话结束掉（交互的 AI 程序只算停在
    /// 那里等人的，别的闲置久了自己结束，见 [`idle_out`]）。没成的照规则排重试。任务在这之前被删了的不记
    /// （开出来的会话照删任务的规矩不动）。
    fn record(&self, shared: &Shared, task: &Task, run: Run) -> Run {
        // 运行不了的记一件事（发通知渠道）。跳过的不记：上一次还在运行、运行前检查没过，都是照设定来的
        if run.outcome == Outcome::Failed {
            let failed = fr_core::notice::TaskRef {
                id: task.id.clone(),
                name: task.name.clone(),
                run: run.id.clone(),
            };
            match run.end {
                Some(End::Step) => self.report(shared, Some(task), &run),
                _ => shared.native.task_failed(failed, &run.reason),
            }
        }
        let mut file = self.file.locked();
        let shown = self.unshow(&run.id);
        // 命令还要输的，输完才算启动完
        let paid = !run.pending && self.paid(&mut file, &run.id);
        let Some(keep) = file.task(&task.id).map(|task| task.keep) else {
            match (paid, shown) {
                (true, _) => drop(self.commit(&file)),
                (false, true) => self.notify(&file),
                (false, false) => {}
            }
            return run;
        };
        // 刚开的会话还没人接过，不会被拿掉，这时一定在登记表里
        self.session_of(shared, &run);
        let spends = !run.pending && spends_once(&run, task);
        if run.unfinished() && file.snap(&run.id).is_none() {
            file.snaps.push(tasks::Snap {
                run: run.id.clone(),
                task: task.clone(),
                env: Vec::new(),
                reply: String::new(),
            });
        }
        let failed = run.outcome == Outcome::Failed;
        let id = file.add_run(run);
        file.trim_snaps();
        if spends {
            spend(&mut file, task);
        }
        if failed {
            file.owe(&id, now_secs());
        }
        // 没跑完就结束了的
        let mut cut: Vec<Run> = Vec::new();
        if keep > 0 {
            let old: Vec<String> = file
                .runs_of(&task.id)
                .filter(|run| run.term.is_some() && run.ended.is_none())
                .skip(keep as usize)
                // 运行完自己会结束的、步骤没做完的不管
                .filter(|run| match stays(task) {
                    true => (self.session_of(shared, run))
                        .is_some_and(|session| self.asking(shared, run, &session)),
                    false => !run.direct && !run.unfinished(),
                })
                .map(|run| run.id.clone())
                .collect();
            for id in old {
                let halfway = file.run_mut(&id).is_some_and(|run| run.end.is_none());
                self.close_run(shared, &mut file, &id, true);
                if let Some(run) = file.run_mut(&id)
                    && halfway
                    && run.end == Some(End::Interrupted)
                {
                    add_reason(run, tr("超出保留会话的个数，已结束"));
                    cut.push(run.clone());
                }
            }
        }
        if self.commit(&file) {
            self.prune_screens(&file);
        }
        let recorded = (file.runs.iter().find(|run| run.id == id).cloned()).unwrap_or_default();
        drop(file);
        for run in cut {
            self.report(shared, Some(task), &run);
        }
        recorded
    }

    /// 等 [`Self::stopping`] 返回的线程删完工作树，一共最多等 `wait`。
    pub fn wait_cleanups(handles: Vec<std::thread::JoinHandle<()>>, wait: Duration) {
        let deadline = std::time::Instant::now() + wait;
        for handle in handles {
            while !handle.is_finished() && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }

    /// 常驻进程要退出了（`shutdown`，重启和 `kuaid --stop` 都是）：还开着的各次运行先存下画面、记成
    /// 结束，不然重启以后这几次只剩「已结束」，看不到最后的画面。返回删没有改动的工作树的线程：
    /// 终端结束以后才删得掉（Windows 上 shell 还在时目录删不掉），退出前等它们一会儿。
    pub fn stopping(&self, shared: &Shared) -> Vec<std::thread::JoinHandle<()>> {
        self.closing.store(true, Ordering::SeqCst);
        self.halt();
        let mut file = self.file.locked();
        // 命令没输完、重启后接着开终端的（见 [`Self::undelivered`]）不动：它的工作树还要用
        let open: Vec<String> = (file.runs.iter())
            .filter(|run| run.ended.is_none() && run.term.is_some() && !file.resumable(run))
            .map(|run| run.id.clone())
            .collect();
        if open.is_empty() {
            return Vec::new();
        }
        // 还没运行完的是被打断的，不再运行一次
        for id in &open {
            let Some(run) = file.runs.iter().find(|run| run.id == *id).cloned() else {
                continue;
            };
            let session = self.session_of(shared, &run);
            if session.is_some_and(|session| self.halfway(shared, &run, &session))
                && let Some(run) = file.run_mut(id)
            {
                run.end = Some(End::Interrupted);
                run.skip_rest();
            }
        }
        let cleanups = open
            .iter()
            .filter_map(|id| self.close_run(shared, &mut file, id, false))
            .collect();
        self.commit(&file);
        cleanups
    }

    /// 一次运行的会话结束了（`close`：还开着的由这里结束）：存下最后的画面、认出的 AI 程序和它的会话号，
    /// 工作树里没有改动的删掉（在后台删，返回那个线程）。清理只按启动时记在运行记录里的仓库、命令、信任文件，任务之后改了
    /// 也不跟着变；对不上、读不出有没有改动、有改动的都留着。
    fn close_run(
        &self,
        shared: &Shared,
        file: &mut TaskFile,
        id: &str,
        close: bool,
    ) -> Option<std::thread::JoinHandle<()>> {
        self.close_run_with(shared, file, id, close, false)
    }

    /// 会话还开着、这次运行还没跑完：命令在跑，AI 的第一轮在干活、在等人、在等额度重置，或者后面还有步骤。
    fn halfway(&self, shared: &Shared, run: &Run, session: &Session) -> bool {
        use fr_core::agent::Status;
        let doing = || {
            run.direct
                || run.unfinished()
                || run.limit.is_some()
                // 接回来了，还没交代完
                || run.cuts > 0 && run.pending
                || self.asking(shared, run, session)
                || shared.native.stage(&session.id) == Some(Status::Running)
        };
        run.end.is_none() && !run.detached && session.is_alive() && doing()
    }

    /// 同 [`Self::close_run`]；`keep_tree`：工作树不收拾（交给接着聊的对话会话）。
    fn close_run_with(
        &self,
        shared: &Shared,
        file: &mut TaskFile,
        id: &str,
        close: bool,
        keep_tree: bool,
    ) -> Option<std::thread::JoinHandle<()>> {
        let screens = self.screens.clone();
        let snap = file.runs.iter().find(|run| run.id == id)?.clone();
        let task = file.task(&snap.task).cloned();
        let replies = task.as_ref().is_some_and(replies);
        let session = self.session_of(shared, &snap);
        if let Some(term) = &snap.term {
            self.held.locked().remove(term);
        }
        let halfway = (session.as_ref().filter(|_| close && !keep_tree))
            .is_some_and(|session| self.halfway(shared, &snap, session));
        let run = file.run_mut(id)?;
        run.cut = false;
        if halfway {
            run.end = Some(End::Interrupted);
        }
        let over = (session.as_ref())
            .and_then(|session| session.over())
            .unwrap_or_default();
        if let Some(session) = session {
            let (dump, size) = session.snapshot();
            run.full_screen = crate::archive::full_screen(&dump);
            let saved = std::fs::create_dir_all(&screens)
                .and_then(|()| std::fs::write(screens.join(format!("{id}.bin")), dump));
            run.screen = saved.is_ok();
            (run.cols, run.rows) = (size.cols, size.rows);
            let last = session.summary(replies, run.direct);
            note_last(run, last, replies);
            if let Some((program, resume)) = shared.resume_of(&session) {
                // 这会儿认不出会话号的（常驻进程刚换过程序、程序刚清空了对话）留着先前记下的
                let before = run.resume.take().filter(|_| run.program == program);
                run.resume = resume.or(before);
                run.program = program;
            }
            // 命令运行完了
            if run.direct && run.end.is_none() && !session.is_alive() {
                run.exit = session.exit_code();
                run.stopped = run.exit != Some(0) && session.interrupted();
                run.end = Some(match run.exit {
                    Some(0) => End::Ok,
                    _ if run.stopped => End::Interrupted,
                    _ => End::Failed,
                });
            }
            // 自己退出了的也不留在会话列表里：画面存下了
            if close || run.screen && !session.is_alive() {
                shared.terms.close(&session.id);
            }
        }
        // 每隔几秒才看一次：按程序真正结束的时候记
        let ended = now_secs().saturating_sub(over.as_secs()).max(run.started);
        run.ended = Some(ended);
        run.seconds.get_or_insert(ended.saturating_sub(run.started));
        // 超时的留着问的是什么
        let asked = std::mem::take(&mut run.asked);
        run.heard();
        if run.end == Some(End::Timeout) {
            run.asked = asked;
        }
        if run.end != Some(End::Ok) {
            run.skip_rest();
        }
        // 运行后的步骤要用工作树，做完了再收拾
        if keep_tree || run.unfinished() {
            return None;
        }
        self.tidy(run, task.as_ref())
    }

    /// 收拾结束了的运行 `run` 的工作树：没有改动的在后台删掉，返回那个线程；别的留着，写明原因。
    fn tidy(&self, run: &mut Run, task: Option<&Task>) -> Option<std::thread::JoinHandle<()>> {
        // 转成了普通会话、接着聊的还在里面干活
        if run.detached || run.chat.is_some() {
            return None;
        }
        let path = run.worktree.clone()?;
        // 改动已经交出去了的，从那时算起有没有别的
        let base = run.clean.clone().or(run.base.clone());
        let Some(target) = cleanup_target(run, task) else {
            crate::daemon::log(&format!(
                "Could not determine which repository owns worktree {path}, keeping it"
            ));
            add_reason(run, tr(KEPT_UNKNOWN));
            return None;
        };
        let counted = cleanup_changes(
            Path::new(&target.repo),
            Path::new(&path),
            base.as_deref(),
            run.branch.as_deref(),
        );
        let changes = match counted {
            Ok((changes, 0)) => changes,
            Ok((changes, ignored)) => {
                let n = ignored.to_string();
                add_reason(run, &tf!("工作树中有 {n} 个被 Git 忽略的文件，已保留", n));
                changes
            }
            Err(err) => {
                crate::daemon::log(&format!(
                    "Could not check worktree {path} for changes, keeping it: {err:#}"
                ));
                add_reason(run, tr(KEPT_UNKNOWN));
                return None;
            }
        };
        run.changes = Some(changes);
        if changes > 0 {
            return None;
        }
        // 终端里的 shell 刚结束：Windows 上它还没退出时目录删不掉，放到后台多试几次。删不掉的由
        // [`Self::take_cleanups`] 改回「保留」
        let branch = run.branch.clone();
        let trusted = run.trusted;
        let (id, cleaned) = (run.id.clone(), self.cleaned.clone());
        let guard = crate::worktree::guard(&path);
        let stop = Arc::new(AtomicBool::new(false));
        self.tidying.locked().insert(id.clone(), stop.clone());
        let doing = Tidy(self.tidying.clone(), id.clone());
        Some(std::thread::spawn(move || {
            let _doing = doing;
            let kept = |reason: &'static str| {
                let mut cleaned = cleaned.lock().unwrap_or_else(|e| e.into_inner());
                cleaned.push((id.clone(), reason));
            };
            for attempt in 0..20 {
                if attempt > 0 {
                    std::thread::sleep(Duration::from_millis(300));
                }
                // 还是工作树的（git 没删过）每次删之前再数一遍被忽略的文件：程序刚退出时可能还在写。
                // 删到一半的 `.git` 可能还在（被占着），git 已经不认得它，数不了
                let dir = Path::new(&path);
                if dir.join(".git").is_file() && !crate::worktree::unlinked(dir) {
                    // 要接着用了，还没删开：留着
                    if stop.load(Ordering::SeqCst) {
                        return kept("");
                    }
                    match crate::worktree::ignored_outputs(Path::new(&target.repo), dir) {
                        Ok(found) if found.is_empty() => {}
                        Ok(_) => return kept(KEPT_IGNORED),
                        Err(_) => return kept(KEPT_UNKNOWN),
                    }
                }
                if crate::worktree::try_remove(
                    Path::new(&target.repo),
                    &path,
                    branch.as_deref(),
                    base.as_deref(),
                    guard.as_ref(),
                    attempt == 19,
                ) {
                    if trusted {
                        untrust(&target.command, target.trust_file.as_deref(), &path);
                    }
                    return;
                }
            }
            kept(KEPT_FAILED);
        }))
    }

    /// 后台删工作树删不掉的（[`Self::close_run`]）：运行记录从「已删除」改回保留，写上原因。改了返回
    /// true。持着 `file` 的锁调用。
    fn take_cleanups(&self, file: &mut TaskFile) -> bool {
        let done: Vec<(String, &'static str)> = {
            let mut cleaned = self.cleaned.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *cleaned)
        };
        let mut changed = false;
        for (id, reason) in done {
            if let Some(run) = file.run_mut(&id) {
                if run.changes == Some(0) {
                    run.changes = None;
                }
                add_reason(run, tr(reason));
                changed = true;
            }
        }
        changed
    }

    /// 是定时任务开出来、还算那个任务的终端（不归档：任务页自己存画面）。转成普通会话的不算。
    pub fn owns(&self, session: &Session) -> bool {
        self.file.locked().runs.iter().any(|run| {
            run.term.as_deref() == Some(session.id.as_str()) && !run.detached && mine(run, session)
        })
    }

    /// 启用着、挂了触发器的任务：交给插件盯的。
    pub fn wanted_triggers(&self) -> Vec<crate::native::triggers::Want> {
        let file = self.file.locked();
        (file.tasks.iter())
            .filter(|task| task.enabled)
            .filter_map(|task| {
                Some(crate::native::triggers::Want {
                    key: task.id.clone(),
                    on: task.on.clone()?,
                })
            })
            .collect()
    }

    /// 触发器说这个任务该运行了：照到点运行那样起一次（「上次运行尚未结束时」的规矩照旧），离上一次叫的
    /// 不到 [`FIRE_GAP`] 的等满了再起。先记在盘上（[`TaskFile::owed`]）再启动：没启动完常驻进程就退出、
    /// 换成新程序的，由下一个启动。
    pub fn fire(&self, shared: &Arc<Shared>, fired: &TriggerFired) {
        let id = fired.key.as_str();
        let changed = fired.at.unwrap_or_default();
        {
            let mut file = self.file.locked();
            if !(file.task(id)).is_some_and(|task| task.enabled && task.on.is_some()) {
                return;
            }
            // 上一次叫的还在等：合成一次，原因用新的。退出、换新程序时才存盘（[`Self::halt`]），叫得再勤也
            // 不要紧
            let owing = self.owing.locked();
            let waiting = (file.owed.iter_mut())
                .find(|one| one.task == id && one.attempt == 0 && !owing.contains(&one.run));
            if let Some(one) = waiting {
                one.summary = fired.summary.clone();
                // 有一次不知道是什么时候改的，就不知道
                one.changed = match one.changed.min(changed) {
                    0 => 0,
                    _ => one.changed.max(changed),
                };
                return;
            }
            drop(owing);
            let now = Instant::now();
            let mut last = self.fired.locked();
            let wait = (last.get(id)).map_or(Duration::ZERO, |at| {
                (*at + FIRE_GAP).saturating_duration_since(now)
            });
            last.insert(id.to_string(), now + wait);
            let run = file.reserve_run();
            file.owed.push(tasks::Owed {
                run,
                task: id.to_string(),
                summary: fired.summary.clone(),
                attempt: 0,
                due: match wait.is_zero() {
                    true => 0,
                    false => now_secs() + wait.as_secs() + 1,
                },
                of: String::new(),
                changed,
            });
            self.commit(&file);
        }
        self.start_owed(shared);
    }

    /// 触发器叫了、还没在启动的，到点重试的，各起一个线程启动。常驻进程正要退出、换成新程序的留给下一个。
    fn start_owed(&self, shared: &Arc<Shared>) {
        if self.closing.load(Ordering::SeqCst) || shared.terms.opens_held() {
            return;
        }
        let now = now_secs();
        let owed: Vec<tasks::Owed> = {
            let file = self.file.locked();
            let mut owing = self.owing.locked();
            (file.owed.iter())
                .filter(|one| one.due <= now && owing.insert(one.run.clone()))
                .cloned()
                .collect()
        };
        for one in owed {
            let (shared, run) = (shared.clone(), one.run.clone());
            let spawned = std::thread::Builder::new()
                .name("kuaid-task-fire".into())
                .spawn(move || {
                    let tasks = &shared.tasks;
                    let again = one.attempt > 0;
                    let task = (tasks.file.locked().task(&one.task))
                        .filter(|task| again || task.enabled && task.on.is_some())
                        .cloned();
                    match task {
                        Some(task) => {
                            let at = clock::now().wall;
                            let trigger = match again {
                                true => Trigger::Retry,
                                false => Trigger::Event,
                            };
                            tasks.start_run(&shared, &task, at, trigger, None, one.run);
                        }
                        // 这一阵里删了、停用了
                        None => tasks.settle(&one.run),
                    }
                });
            if let Err(err) = spawned {
                self.owing.locked().remove(&run);
                crate::daemon::log(&format!("Could not start triggered task: {err}"));
            }
        }
    }

    /// 触发器叫起来的、重试的这一次启动完了（跳过、失败的也算）：不再记着。原来就没记着的是 false。
    fn paid(&self, file: &mut TaskFile, run: &str) -> bool {
        self.owing.locked().remove(run);
        let Some(at) = file.owed.iter().position(|one| one.run == run) else {
            return false;
        };
        let one = file.owed.remove(at);
        if let Some(run) = file.run_mut(&one.of) {
            run.retry = None;
        }
        true
    }

    fn settle(&self, run: &str) {
        let mut file = self.file.locked();
        if self.paid(&mut file, run) {
            self.commit(&file);
        }
    }

    /// 这个终端是哪个任务的哪次运行开的（转成普通会话的不算）；程序答完了、出错了哪样不用报：运行后还有
    /// 步骤的，做完了由 [`Self::report`] 报；第一轮出的错也由它报（额度用完、等重置的不报）。
    pub fn task_of(&self, term: &str) -> Option<(fr_core::notice::TaskRef, Quiet)> {
        let file = self.file.locked();
        let run =
            (file.runs.iter()).find(|run| run.term.as_deref() == Some(term) && !run.detached)?;
        let about = fr_core::notice::TaskRef {
            id: run.task.clone(),
            name: file
                .task(&run.task)
                .map(|task| task.name.clone())
                .unwrap_or_default(),
            run: run.id.clone(),
        };
        let reported = self.reported.locked();
        let quiet = Quiet {
            done: run.unfinished(),
            failed: run.ruled()
                || (reported.get(&run.id)).is_some_and(|at| at.elapsed() < REPORTED),
        };
        Some((about, quiet))
    }

    /// 定时任务跑出来的对话（程序、会话号），转成普通会话的不算。`of_term`：还在跑的，终端里连着哪个。
    pub fn talks(
        &self,
        of_term: impl Fn(&str) -> Option<(String, String)>,
    ) -> HashSet<(String, String)> {
        let (mut made, mut terms) = (HashSet::new(), Vec::new());
        for run in (self.file.locked().runs.iter()).filter(|run| !run.detached) {
            if let Some(talk) = &run.resume {
                made.insert((run.program.clone(), talk.clone()));
            }
            terms.extend(run.term.clone());
        }
        made.extend(terms.iter().filter_map(|term| of_term(term)));
        made
    }

    /// 说的是不是某个任务的提示词。只看开头一段：运行记录已经清掉的、后半段改过的也认得。
    pub fn sends(&self, text: &str) -> bool {
        let opening = |text: &str| -> String {
            let words: Vec<&str> = text.split_whitespace().collect();
            words.join(" ").chars().take(40).collect()
        };
        let said = opening(text);
        let file = self.file.locked();
        !said.is_empty() && (file.tasks.iter()).any(|task| opening(&task.prompt) == said)
    }

    /// 是某次运行名下接着聊的对话（[`Run::own_chat`]）：只在任务页里看，结束了不归档（那次运行可以再
    /// 「继续对话」）。
    pub fn owns_chat(&self, term: &str) -> bool {
        let file = self.file.locked();
        file.runs.iter().any(|run| run.own_chat() == Some(term))
    }

    /// `session.close`：是哪次运行的终端，就先存下画面再结束它、收拾工作树，返回 true；不是的不动。
    /// 编号对得上、开出来的时刻对不上的，是 kuaid 重启前遗留的旧记录：只把它记成结束，终端交给
    /// 调用的人照常结束。
    pub fn close_term(&self, shared: &Shared, term: &str) -> bool {
        let mut file = self.file.locked();
        let found = file
            .runs
            .iter()
            .find(|run| run.term.as_deref() == Some(term) && run.ended.is_none())
            .map(|run| {
                let stale = shared
                    .terms
                    .get(term)
                    .is_some_and(|session| !mine(run, &session));
                (run.id.clone(), stale)
            });
        let Some((id, stale)) = found else {
            return false;
        };
        // 没跑完就结束的是用户停下的
        let halfway = (shared.terms.get(term).filter(|_| !stale)).is_some_and(|session| {
            (file.runs.iter().find(|run| run.id == id))
                .is_some_and(|run| run.pending || self.halfway(shared, run, &session))
        });
        if let Some(run) = file.run_mut(&id).filter(|_| halfway) {
            run.end = Some(End::Interrupted);
            (run.stopped, run.pending) = (true, false);
        }
        self.close_run(shared, &mut file, &id, !stale);
        self.commit(&file);
        !stale
    }

    /// 跟着各次运行的会话：最后一行、用了多久、结束没有；交互的 AI 程序闲置久了结束它。
    fn follow(&self, shared: &Shared) {
        let minding = self.minding();
        let mut file = self.file.locked();
        let open: Vec<(Run, bool, bool)> = file
            .runs
            .iter()
            .filter(|run| run.ended.is_none() && run.term.is_some())
            .map(|run| {
                let task = file.task(&run.task);
                (
                    run.clone(),
                    task.is_some_and(replies),
                    task.is_some_and(stays),
                )
            })
            .collect();
        // 运行记录已经删掉了的（超出 50 条），不再替它留着会话
        self.held.locked().retain(|term, _| {
            open.iter()
                .any(|(run, ..)| run.term.as_deref() == Some(term.as_str()))
        });
        let mut changed = self.take_cleanups(&mut file);
        // 接着聊的对话已经不在了（结束了、归档了）：不再记着，这次运行可以再「继续对话」
        for run in &mut file.runs {
            if (run.chat.as_ref()).is_some_and(|chat| shared.terms.get(chat).is_none()) {
                run.chat = None;
                run.chat_free = false;
                changed = true;
            }
        }
        // 结束了、要报的，放开锁再报
        let mut over: Vec<(Option<Task>, Run)> = Vec::new();
        let mut procs = None;
        for (run, replies, stays) in open {
            let id = run.id.clone();
            let Some(session) = self.session_of(shared, &run) else {
                // 会话已经不在了（或编号被重启后新开的终端用了），存不了画面
                over.extend(self.bereft(shared, &mut file, &id));
                changed = true;
                continue;
            };
            let glance = session.glance();
            if !glance.alive {
                self.close_run(shared, &mut file, &id, false);
                changed = true;
                // 还有步骤的做完再报
                if run.direct && run.end.is_none() {
                    let run = file.run_mut(&id).expect("上面刚找到");
                    let failed = run.end == Some(End::Failed);
                    if failed || !run.unfinished() {
                        if failed {
                            file.owe(&id, now_secs());
                        }
                        let run = file.run_mut(&id).expect("上面刚找到").clone();
                        over.push((file.task(&run.task).cloned(), run));
                    }
                }
                continue;
            }
            // 答完了、活没完的（渲染这类放到后台的命令跑完，它会自己接着干）：每次都记，不等闲够了再看
            let working = glance.work.is_some_and(|ago| ago.is_zero());
            let engaged = (stays || run.ruled())
                && !working
                && crate::doze::engaged(shared, &session, procs.get_or_insert_with(Procs::take));
            if engaged {
                session.stir();
            }
            // AI 答完了这一轮，该做运行后的步骤了；出错了的不做。正替人回答着的、额度用完了的不算
            let asking = self.asking(shared, &run, &session);
            let ripe = run.ruled()
                && !engaged
                && !asking
                && run.limit.is_none()
                && !minding.contains(&id)
                && revive::asked_again(&run, &session);
            if ripe
                && let Some((end, reply, reason)) =
                    answered(shared, &session, &glance, run.unfinished())
            {
                if let Some(snap) = file.snaps.iter_mut().find(|snap| snap.run == id) {
                    snap.reply = reply;
                }
                let run = file.run_mut(&id).expect("上面刚找到");
                run.end = Some(end);
                run.heard();
                if end != End::Ok {
                    run.reason = reason;
                    run.skip_rest();
                    self.reported.locked().insert(id.clone(), Instant::now());
                    file.owe(&id, now_secs());
                    let run = file.run_mut(&id).expect("上面刚找到").clone();
                    over.push((file.task(&run.task).cloned(), run));
                }
                changed = true;
            }
            let age = Duration::from_secs(now_secs().saturating_sub(opened_at(&run)));
            // 输入区里有没发出去的字的不结束（和普通终端休眠一样）
            let doing = (file.run_mut(&id))
                .is_some_and(|run| run.unfinished() && run.end == Some(End::Ok))
                || asking
                || run.limit.is_some();
            if stays
                && !doing
                && !engaged
                && idle_out(&glance, age, self.idle)
                && !crate::doze::has_draft(shared, &session)
            {
                let run = file.run_mut(&id).expect("上面刚找到");
                run.idle_closed = true;
                self.close_run(shared, &mut file, &id, true);
                changed = true;
                continue;
            }
            let run = file.run_mut(&id).expect("上面刚找到");
            let last = session.summary(replies, run.direct);
            changed |= note_last(run, last, replies);
            // 直接运行命令的用时到它结束为止
            if !run.direct {
                changed |= settle(run, glance.quiet, glance.entered, now_secs());
            }
            // 认出了程序的会话号就记上：还开着时也能看回答、继续对话
            if let Some((program, Some(resume))) = shared.resume_of(&session)
                && (run.program != program || run.resume.as_deref() != Some(resume.as_str()))
            {
                run.program = program;
                run.resume = Some(resume);
                changed = true;
            }
        }
        file.trim_snaps();
        if changed && self.commit(&file) {
            self.prune_screens(&file);
        }
        drop(file);
        (self.reported.locked()).retain(|_, at| at.elapsed() < REPORTED);
        for (task, run) in over {
            self.report(shared, task.as_ref(), &run);
        }
    }
}

/// 会话自己的「答完了」「出错」哪样不用报（[`Tasks::task_of`]）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Quiet {
    pub done: bool,
    pub failed: bool,
}

/// AI 程序答完了没有：成没成、最后一条回复、出错的原因。读不了对话的，后面有步骤要做（`steps`）时看钩子
/// 报的，也没有钩子的看它多久没干活了。
fn answered(
    shared: &Shared,
    session: &Session,
    glance: &Glance,
    steps: bool,
) -> Option<(End, String, String)> {
    use fr_core::agent::{Body, Fail};
    use fr_core::protocol::HookState;
    /// 读不出对话说完了没有：停下这么久才算
    const STILL: Duration = Duration::from_secs(60);
    let end = match shared.native.turned(&session.id) {
        Some(turned) => match turned.error {
            // 照规则等重置，或者结束（见 `mind`）
            Some(Body::Error {
                fail: Fail::Limit, ..
            }) => return None,
            Some(error @ Body::Error { .. }) => {
                let why = match error.said().trim() {
                    "" => tr("程序执行出错").to_string(),
                    text => text.to_string(),
                };
                (End::Failed, turned.reply, why)
            }
            _ => (End::Ok, turned.reply, String::new()),
        },
        None if !steps => return None,
        None => {
            let rested = (glance.work.and(glance.still())).is_some_and(|idle| idle >= STILL);
            let done = matches!(session.hook_state(), Some(HookState::Done) | None);
            if !rested || !done || shared.native.bound(&session.id) {
                return None;
            }
            (End::Ok, String::new(), String::new())
        }
    };
    Some(end)
}

/// 任务在哪个运行环境里运行：它自己说的，没说的照它的预设现在选的。
fn runner_of(shared: &Shared, task: &Task) -> Option<fr_core::runners::Picked> {
    task.runner_in(&fr_core::preset::resolved("", &shared.workspaces.get()))
}

/// 存任务之前：选的运行环境在不在、要填的填了没有，命令拆不拆得开。没动过的不查（插件停用了的任务照样改得了
/// 别的）。
pub(crate) fn check_runner(shared: &Shared, task: &Task, old: Option<&Task>) -> Result<()> {
    let same = old.is_some_and(|old| {
        old.runner == task.runner
            && old.preset.id == task.preset.id
            && old.launch.command == task.launch.command
            && old.job.is_some() == task.job.is_some()
    });
    match runner_of(shared, task).filter(|_| !same) {
        Some(picked) => {
            let command = task.job.is_none().then_some(task.launch.command.as_str());
            shared.native.check_runner(&picked, command)
        }
        None => Ok(()),
    }
}

/// 请插件把任务要运行的包起来：命令类的里面用 `sh` 运行，不经用户的 shell。
/// `given`：运行前的步骤给的变量，带进去。
fn box_task(
    shared: &Shared,
    task: &Task,
    picked: fr_core::runners::Picked,
    cwd: &str,
    given: &[(String, String)],
) -> Result<crate::native::runners::Boxed> {
    let mut env: std::collections::BTreeMap<String, String> = given.iter().cloned().collect();
    let own = task.launch.typed();
    let mut want = crate::native::runners::Want {
        picked,
        cwd,
        tty: true,
        ..Default::default()
    };
    match &task.job {
        Some(job) => {
            want.argv = match cfg!(windows) {
                true => direct_shell(task, cwd, false).0,
                false => ["sh", "-c", job.line()].map(String::from).to_vec(),
            }
        }
        None => {
            env.extend(crate::launch_env::lift(task.program_command()));
            want.command = &own.command;
            want.program = Program::of_command(task.program_command());
        }
    }
    want.env = env;
    shared.native.wrap(want)
}

/// 经任务的 shell 直接运行一行（不在 shell 里输入）的参数表。
fn in_shell(task: &Task, line: &Line) -> Vec<String> {
    let program = match task.shell.first() {
        Some(program) => program.clone(),
        None => crate::term::default_shell(),
    };
    let line = until_broken(&program, line.text());
    let args = shell_kind(&task.shell).run_args(&line);
    std::iter::once(program).chain(args).collect()
}

/// 精简系统的 `sh`（dash、ash）带着 `-i` 运行一行，按 Ctrl+C 停下的是那一行，自己回到提示符：这次运行就一直不算
/// 完。让它也跟着退出；程序自己处理了 Ctrl+C 的照它的退出码。别的 shell 本来就这样，照原样。
fn until_broken(program: &str, line: &str) -> String {
    match program.rsplit('/').next().unwrap_or_default() {
        "sh" | "dash" | "ash" => format!("trap 'exit 130' INT; {line}"),
        _ => line.to_string(),
    }
}

/// 直接运行命令的（[`Task::direct`]）：开哪个 shell、带什么参数；哪次启动（[`crate::carry::Carried::key`]），
/// `real` 是真的照它起，不再另外包。
fn direct_shell(task: &Task, cwd: &str, real: bool) -> (Vec<String>, String) {
    let shell = shell_kind(&task.shell);
    let (line, key) = match &task.job {
        Some(job) => (Line::plain(job.line().to_string()), String::new()),
        None => {
            let who = match real {
                true => For::Later,
                false => For::Nobody,
            };
            let launch = prepare(&task.launch, cwd, Way::Own, who).carrying(&task.prompt);
            let lifted = crate::launch_env::lift(&launch.launch().command);
            let key = launch.key().to_string();
            (launch.line(shell, true, &lifted, ""), key)
        }
    };
    (in_shell(task, &line), key)
}

fn schedule_loop(shared: Weak<Shared>, tick: Duration) {
    let nap = tick.min(mind::MIND);
    let mut ticked = Instant::now();
    loop {
        std::thread::sleep(nap);
        let Some(shared) = shared.upgrade() else {
            return;
        };
        shared.tasks.mind(&shared);
        if ticked.elapsed() >= tick {
            ticked = Instant::now();
            shared.tasks.tick(&shared);
        }
    }
}

/// 墙上的钟跳了（`shifted`，夏令时）时，从现在这一分钟的前一分钟查起，不看旧游标；平时从旧游标起。
fn start_from(checked: Wall, now: Wall, shifted: bool) -> Wall {
    match shifted {
        true => now.plus_minutes(-1),
        false => checked,
    }
}

/// 看完这一次以后游标放哪：平时是现在；时钟往回拨了不多（对时）就不动，等时间追上，免得刚运行过
/// 的又运行一次。
fn advance(checked: Wall, now: Wall) -> Wall {
    match now < checked && checked.minutes() - now.minutes() <= BACKWARD {
        true => checked,
        false => now,
    }
}

/// 现在是 1970 年以来的第几分钟。
fn utc_minute(now: &clock::Now) -> i64 {
    now.clock.reported().div_euclid(60)
}

/// 这一次要查的一段时间。
struct Span {
    /// 主机的钟：从哪一分钟（不含）到哪一分钟（含）
    prev: Wall,
    now: Wall,
    /// 自己带时区的任务用的：1970 年以来的第几分钟
    since: i64,
    utc: i64,
    /// 主机的时区：运行记录里的计划时刻都是主机的钟
    host: Zone,
}

/// 一个任务在一段时间里到点的（计划时刻，主机的钟）。
#[derive(Default)]
struct Hits {
    /// 照常运行的
    due: Vec<Wall>,
    /// 停了一阵：错过的里面最近的一次
    missed: Option<Wall>,
}

impl Span {
    fn hits(&self, task: &Task) -> Hits {
        match Zone::named(&task.zone).filter(|_| !task.zone.is_empty()) {
            None => self.by_host(&task.schedule),
            Some(zone) => self.by_zone(&task.schedule, &zone),
        }
    }

    /// 照主机的钟。
    fn by_host(&self, schedule: &Schedule) -> Hits {
        let (prev, now) = (self.prev, self.now);
        let mut hits = Hits::default();
        if now.minutes() - prev.minutes() <= GAP {
            let mut at = prev;
            while let Some(next) = schedule.next_after(&at).filter(|next| *next <= now) {
                hits.due.push(next);
                at = next;
            }
        } else if let Some(latest) = schedule.latest_between(&prev, &now) {
            // 恢复时这一分钟也到点：之前错过的最近一次另外按设置处理（补运行的和这一次挨着，按
            // 「上一次仍在运行」的设置决定是否都运行），再照常运行这一次
            hits.missed = match latest == now {
                true => {
                    hits.due.push(now);
                    schedule.latest_between(&prev, &now.plus_minutes(-1))
                }
                false => Some(latest),
            };
        }
        hits
    }

    /// 照任务自己的时区，规矩同 [`Self::by_host`]。
    fn by_zone(&self, schedule: &Schedule, zone: &Zone) -> Hits {
        let (since, utc) = (self.since * 60, self.utc * 60);
        let on_host = |secs: i64| self.host.wall_at(secs);
        let mut hits = Hits::default();
        if self.utc - self.since <= GAP {
            let mut at = since;
            while let Some(next) = zone.next(schedule, at).filter(|next| *next <= utc) {
                hits.due.push(on_host(next));
                at = next;
            }
        } else if let Some(latest) = zone.latest(schedule, since, utc) {
            hits.missed = match latest == utc {
                true => {
                    hits.due.push(on_host(utc));
                    zone.latest(schedule, since, utc - 60).map(on_host)
                }
                false => Some(on_host(latest)),
            };
        }
        hits
    }
}

/// 这段时间里该运行的：到期的、错过选了跳过的运行记录、错过后跳过了所以该停用的一次性任务。
/// `seen(任务, 计划时刻)` 为真的是已经启动过的，不再登记。
fn derive(
    file: &TaskFile,
    span: &Span,
    seen: impl Fn(&str, &Wall) -> bool,
) -> (Vec<Job>, Vec<Run>, Vec<String>) {
    let (mut due, mut skipped, mut spent) = (Vec::new(), Vec::new(), Vec::new());
    for task in file.tasks.iter().filter(|task| task.enabled) {
        let mut want = |at: Wall, trigger: Trigger| {
            if !seen(&task.id, &at) {
                due.push(Job {
                    task: task.id.clone(),
                    at,
                    trigger,
                });
            }
        };
        let hits = span.hits(task);
        match (hits.missed, task.missed) {
            (None, _) => {}
            (Some(at), Missed::CatchUp) => want(at, Trigger::CatchUp),
            (Some(at), Missed::Skip) => {
                if !seen(&task.id, &at) {
                    skipped.push(Run {
                        task: task.id.clone(),
                        at,
                        started: now_secs(),
                        outcome: Outcome::Skipped,
                        reason: tr("主机未运行").to_string(),
                        ..Default::default()
                    });
                    // 一次性任务只有一个时刻：错过了就用掉了（这一分钟不会再到点）
                    if matches!(task.schedule, Schedule::Once { .. }) {
                        spent.push(task.id.clone());
                    }
                }
            }
        }
        for at in hits.due {
            want(at, Trigger::Scheduled);
        }
    }
    (due, skipped, spent)
}

/// `task_trust`：所选程序信任了任务运行的目录没有，`grant` 时没信任就替它信任。
pub fn trust(ask: &TrustAsk) -> Result<TrustState> {
    let dir = run_dir(&ask.repo, &ask.dir)?;
    let Some(program) = Program::with_args(&ask.command) else {
        return Ok(TrustState { trusted: None });
    };
    let trusted = match ask.grant {
        true => match crate::trust::grant(program, &ask.command, &dir)? {
            Granted::NoConfig => None,
            Granted::Already | Granted::Added => Some(true),
        },
        false => crate::trust::check(program, &ask.command, &dir)?,
    };
    Ok(TrustState { trusted })
}

/// `session.dir`：给一个不绑仓库的会话新建目录 `~/.kuai/sessions/<日期-时间>`（重名就在
/// 后面加序号），要运行的程序会问信任的就替它信任（信任不了只记日志，会停在程序的确认上）。
/// 目录会话结束后留着（里面可能有程序的产物），卸载时也不删。
pub fn session_dir(ask: &fr_core::tasks::SessionDirAsk) -> Result<fr_core::tasks::SessionDir> {
    let root = crate::dirs::kuai_root().join(fr_core::protocol::SESSION_DIR);
    std::fs::create_dir_all(&root)
        .with_context(|| tf!("无法创建 {path}", path = root.display()))?;
    let now = clock::now().wall;
    let base = format!(
        "{:04}{:02}{:02}-{:02}{:02}",
        now.year, now.month, now.day, now.hour, now.minute
    );
    let dir = (1..1000)
        .map(|n| match n {
            1 => root.join(&base),
            n => root.join(format!("{base}-{n}")),
        })
        .find(|dir| std::fs::create_dir(dir).is_ok())
        .with_context(|| tf!("无法在 {dir} 中新建目录", dir = root.display()))?;
    if let Some(program) = Program::of_command(&ask.command).filter(|p| p.asks_trust())
        && let Err(err) = crate::trust::grant(program, &ask.command, &dir)
    {
        crate::daemon::log(&format!(
            "Could not mark session directory {} as trusted for the program: {err:#}",
            dir.display()
        ));
    }
    Ok(fr_core::tasks::SessionDir {
        path: crate::dirs::shown(&dir.to_string_lossy()),
    })
}

/// 这次运行的程序在哪个目录里跑的：新建的工作树、仓库，没选仓库的是任务目录。
fn run_cwd(task: &Task, run: &Run) -> Result<String> {
    if let Some(path) = &run.worktree {
        return Ok(path.clone());
    }
    let repo = match run.repo.is_empty() {
        false => run.repo.as_str(),
        true => task.repo.as_str(),
    };
    let dir = run_dir(repo, &task.dir)?;
    Ok(crate::dirs::shown(&dir.to_string_lossy()))
}

/// 在终端里接着 `program` 的会话 `session`：那次的命令 `command` 加上任务选的模型、思考深度、「需要确认时」。
fn resume_line(
    task: &Task,
    program: Program,
    command: &str,
    confirm: task::Confirm,
    session: &str,
) -> Result<String> {
    let picked = task::compose(command, Some(program), &task.model, &task.effort, confirm);
    // 指定了模型只能运行完就退出的（`opencode run`）：不带模型
    let picked = match picked.exits {
        true => task::with_confirm(program, command, confirm),
        false => picked.command,
    };
    fr_core::preset::resume_command("", program.bin(), &picked, session)
        .ok_or_else(|| anyhow::anyhow!(tr("未识别到原会话，无法继续对话")))
}

/// 这次运行启动时的命令（[`Run::launch`]）；旧记录没记的用任务现在的。
fn run_launch<'a>(task: &'a Task, run: &'a Run) -> &'a str {
    match run.launch.is_empty() {
        false => &run.launch,
        true => task.program_command(),
    }
}

/// 任务运行的目录：选了仓库是仓库，没选是 `~/.kuai/tasks/<dir>`。
fn run_dir(repo: &str, dir: &str) -> Result<PathBuf> {
    match (repo.is_empty(), dir.is_empty()) {
        (false, _) => Ok(PathBuf::from(repo)),
        (true, false) if tasks::dir_name_ok(dir) => {
            Ok(crate::dirs::kuai_root().join("tasks").join(dir))
        }
        _ => bail!("{}", tf!("任务目录名称无效：{dir}", dir)),
    }
}

/// 一个任务目录现在归谁。
#[derive(Debug, PartialEq, Eq)]
enum Holder {
    /// 没人占着：还没有，或里面什么也没有（删了的任务只留下标记的也算）
    Nobody,
    Mine,
    /// 有文件、没有标记（旧版本建的）
    Unmarked,
    /// 别的任务的、删了的任务留着文件的，或者不是目录、是链接
    Other,
}

fn holder(dir: &Path, id: &str, file: &TaskFile) -> Holder {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
        Ok(_) => return Holder::Other,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Holder::Nobody,
        Err(_) => return Holder::Other,
    }
    let bare = std::fs::read_dir(dir).is_ok_and(|items| {
        (items.map(|item| item.is_ok_and(|item| item.file_name() == DIR_MARK))).all(|mark| mark)
    });
    match std::fs::read_to_string(dir.join(DIR_MARK)) {
        Ok(owner) if owner.trim() == id => Holder::Mine,
        Ok(owner) if bare && file.task(owner.trim()).is_none() => Holder::Nobody,
        Ok(_) => Holder::Other,
        Err(_) if bare => Holder::Nobody,
        Err(_) => Holder::Unmarked,
    }
}

/// 没选仓库的任务，目录换成没人占着的：别的任务在用的、删了的任务留着文件的，名字后面加序号。
/// 原来就是这个目录的不动。`root`：任务目录都在哪里面。
fn settle_dirs(ops: &mut [TaskOp], file: &TaskFile, root: &Path) {
    for op in ops {
        let TaskOp::Set { task, .. } = op else {
            continue;
        };
        let kept = (file.task(&task.id)).is_some_and(|old| old.dir == task.dir);
        if kept || !task.in_task_dir() || !tasks::dir_name_ok(&task.dir) {
            continue;
        }
        let others: Vec<&str> = (file.tasks.iter())
            .filter(|other| other.id != task.id)
            .map(|other| other.dir.as_str())
            .collect();
        task.dir = tasks::spare_dir_name(&task.dir, |name| {
            others.iter().any(|dir| dir.eq_ignore_ascii_case(name))
                || matches!(
                    holder(&root.join(name), &task.id, file),
                    Holder::Unmarked | Holder::Other
                )
        });
    }
}

/// 没选仓库的任务目录归这个任务独占：没有就新建、写上 [`DIR_MARK`]；已有的只认标记是这个任务的、
/// 里面什么也没有的。没有标记的（旧版本建的）只在这个任务运行过时接着用、补上标记。别的不用，免得
/// 用上里面的文件和信任。`ran`：这个任务有没有运行记录。
fn claim_dir(dir: &Path, id: &str, ran: bool, file: &TaskFile) -> Result<()> {
    match holder(dir, id, file) {
        Holder::Mine => return Ok(()),
        Holder::Nobody => {}
        Holder::Unmarked if ran => {}
        Holder::Unmarked | Holder::Other => bail!(
            "{}",
            tf!(
                "任务目录 {path} 已被占用。请重命名任务。",
                path = dir.display()
            )
        ),
    }
    std::fs::create_dir_all(dir).with_context(|| tf!("无法创建 {path}", path = dir.display()))?;
    std::fs::write(dir.join(DIR_MARK), id)
        .with_context(|| tf!("无法创建 {path}", path = dir.join(DIR_MARK).display()))
}

/// 每次运行前（[`Task::trust`]）：程序没信任运行的目录就替它信任。新建的工作树是这次信任的，记在
/// 运行记录里（[`Run::trusted`]、写的是哪个配置文件），删工作树时一起删掉。写不了、配置还没有
/// 时照样运行（会停在程序的确认上），返回原因，记进这次运行（[`Run::reason`]）。
fn ensure_trust(task: &Task, dir: &str, run: &mut Run) -> Option<String> {
    let program = task.program().filter(|program| program.asks_trust())?;
    match crate::trust::grant_at(program, task.program_command(), Path::new(dir)) {
        Ok((Granted::Added, file)) => {
            if run.worktree.is_some() {
                run.trusted = true;
                run.trust_file = file.map(|path| path.to_string_lossy().into_owned());
            }
            None
        }
        Ok((Granted::Already, _)) => None,
        Ok((Granted::NoConfig, _)) => {
            Some(tr("未找到程序配置，无法信任运行目录。运行时可能需要确认。").to_string())
        }
        Err(err) => {
            let err = format!("{err:#}");
            crate::daemon::log(&format!(
                "Scheduled task '{}': could not mark {dir} as trusted for the program: {err}",
                task.name
            ));
            Some(tf!("无法信任此目录：{err}", err = err.as_str()))
        }
    }
}

/// 清理一次运行的工作树时要用的，来自启动时记下的快照。
struct Target {
    repo: String,
    command: String,
    trust_file: Option<String>,
}

/// 这次运行的工作树该去哪个仓库清理。新记录里存着启动时的仓库；旧版本的记录没存，任务没改过才认：
/// 工作树的位置是按任务的仓库和分支算出来的，对得上才算。认不出是 None（工作树留着）。
fn cleanup_target(run: &Run, task: Option<&Task>) -> Option<Target> {
    let path = run.worktree.as_deref()?;
    if !run.repo.is_empty() {
        return Some(Target {
            repo: run.repo.clone(),
            command: run.command.clone(),
            trust_file: run.trust_file.clone(),
        });
    }
    let task = task?;
    let branch = run.branch.as_deref()?;
    (fr_core::worktree::default_path(&task.repo, branch) == path).then(|| Target {
        repo: task.repo.clone(),
        command: task.program_command().to_string(),
        trust_file: None,
    })
}

/// 删掉替程序写的对 `dir` 的信任（工作树删掉了）：写在哪个文件就去哪个文件撤，旧记录没存文件的
/// 才按命令重新找。删不了记日志。
fn untrust(command: &str, file: Option<&str>, dir: &str) {
    let Some(program) = Program::of_command(command) else {
        return;
    };
    let result = match file {
        Some(file) => crate::trust::revoke_file(program, Path::new(file), Path::new(dir)),
        None => crate::trust::revoke(program, command, Path::new(dir)),
    };
    if let Err(err) = result {
        crate::daemon::log(&format!("Could not remove trust record for {dir}: {err:#}"));
    }
}

/// 这个任务运行的是不是 AI 助手（预设认得出是 Claude Code、Codex 这类；命令是自定义的看命令本身）：
/// 运行记录的「最后一行」找它的回复（见 `Screen::summary_text`）。
fn replies(task: &Task) -> bool {
    task.program().is_some()
}

/// 运行的是交互的 AI 助手：回答完不退出，停在输入框上等下一句。`opencode run` 这类运行结束即退出的
/// 不算。
fn stays(task: &Task) -> bool {
    task.stays()
}

/// 一次运行算不算仍在运行：会话还活着，刚开（命令还没敲完、程序还没起来），或者还在干。交互的
/// AI 助手（`stays`）回答完、等人确认时程序都还在，只看它 [`WORKING`] 以内干没干活、有没有动静（在等
/// 后台命令，见 [`Glance::still`]）；别的看 shell 里还有没有程序在跑（`busy`），静默的程序不是停了。还没干过活、
/// 没输出过的，开出来 [`STARTING`] 以内也算。`age`：终端开了几秒。`kuai task run --wait` 也照这个算。
pub(crate) fn running(stays: bool, glance: &Glance, age: u64, busy: impl FnOnce() -> bool) -> bool {
    if !glance.alive {
        return false;
    }
    if age < LAUNCHING.as_secs() {
        return true;
    }
    let starting = age < STARTING.as_secs();
    match stays {
        true => (glance.still()).map_or(starting, |idle| idle < WORKING),
        false => (glance.quiet.is_none() && starting) || busy(),
    }
}

/// 交互的 AI 程序该不该闲置结束：回答完（`idle` 以上没干活、没动静，见 [`Glance::still`]；都没有过的从开
/// 终端算，`age` 是开了多久）、`idle` 以上没有客户端接着（只看的也算）、也没人在里面按过回车。等人确认的也算闲置：存下的
/// 画面上看得到它在问什么，继续对话时再答。
fn idle_out(glance: &Glance, age: Duration, idle: Duration) -> bool {
    glance.alive
        && glance.still().unwrap_or(age) >= idle
        && glance.viewed.is_none_or(|viewed| viewed >= idle)
        && glance.entered.is_none_or(|entered| entered >= idle)
}

/// 运行记录的「最后一行」换成 `last`，改了返回 true。空的不换；AI 助手的回复（[`is_reply`]）去掉开头的符号，
/// 记下了就只换成新的回复：它退出了（Linux 上的 Claude Code 用的是备用屏，退出时整屏的内容跟着没了）、清了屏、
/// 一条回复长得把开头顶出了屏幕，都还留着它最后说的。
fn note_last(run: &mut Run, last: String, replies: bool) -> bool {
    let replied = replies && is_reply(&last);
    if last.is_empty() || (replies && run.replied && !replied) {
        return false;
    }
    let last = match replied {
        true => said(&last),
        false => last,
    };
    let changed = (&run.last, run.replied) != (&last, replied);
    (run.last, run.replied) = (last, replied);
    changed
}

/// 回复去掉开头的符号。
fn said(reply: &str) -> String {
    let mut rest = reply.chars();
    rest.next();
    rest.as_str().trim().to_string()
}

/// 运行的会话屏幕停了够久（[`SETTLED`]，`quiet` 是多久没变了）时记下用了多久：从开始到最后一次
/// 变化。停下以后 [`RESUMED`] 之内又有了输出，是程序接着在干（Codex 冷启动时常常先停十几秒才开始），
/// 先清掉，等再停下来重记。停了更久以后的变化（程序原地重画）不算；停下以后有人在终端里按过回车
/// （`entered` 是多久以前：答了它问的、接着问、退出了它）的，是人在接着用，也不算。改了返回 true。
fn settle(run: &mut Run, quiet: Option<Duration>, entered: Option<Duration>, now: u64) -> bool {
    let Some(quiet) = quiet else {
        return false;
    };
    // 屏幕最后一次变化的时候（1970 年以来的秒数）
    let changed = now.saturating_sub(quiet.as_secs());
    match run.seconds {
        None if quiet >= SETTLED => {
            run.seconds = Some(changed.saturating_sub(run.started));
            true
        }
        Some(seconds) if quiet < SETTLED => {
            let stopped = run.started + seconds;
            let typed = entered.is_some_and(|ago| now.saturating_sub(ago.as_secs()) > stopped);
            let resumed = !typed && changed.saturating_sub(stopped) <= RESUMED.as_secs();
            if resumed {
                run.seconds = None;
            }
            resumed
        }
        _ => false,
    }
}

/// 一次运行收尾时工作树算几个改动：改的文件、新的提交（[`crate::worktree::count_changes`]），没有的
/// 再数新出现的被 Git 忽略的文件（常见缓存目录里的不算，见 [`crate::worktree::ignored_outputs`]）：
/// `git worktree remove` 会把它们连同目录删掉。返回（改动数，其中被忽略的文件数）。
fn cleanup_changes(
    repo: &Path,
    worktree: &Path,
    base: Option<&str>,
    branch: Option<&str>,
) -> Result<(u32, usize)> {
    let changes = crate::worktree::count_changes(repo, worktree, base, branch)?;
    if changes > 0 || !worktree.is_dir() {
        return Ok((changes, 0));
    }
    let ignored = crate::worktree::ignored_outputs(repo, worktree)?.len();
    Ok((ignored as u32, ignored))
}

/// 「仅一次」的时刻已经过了（含这一分钟），再也不会运行：新建、改期、重新启用的不收。时刻没动的照收：
/// 可能正在启动。
fn too_late(ops: &[TaskOp], file: &TaskFile, now: &clock::Now) -> Result<()> {
    for op in ops {
        let (id, set) = match op {
            TaskOp::Set { task, .. } => (&task.id, Some(&**task)),
            TaskOp::Enable { id, enabled: true } => (id, None),
            _ => continue,
        };
        let old = file.task(id);
        let Some(task) = set.or(old).filter(|task| set.is_none() || task.enabled) else {
            continue;
        };
        let same = old.is_some_and(|old| old.enabled && same_time(old, task));
        let once = matches!(task.schedule, Schedule::Once { .. }) && task.on.is_none();
        let times = Times::on_host(&now.clock);
        let next = || times.zone(&task.zone).next(&task.schedule, times.now);
        if once && !same && next().is_none() {
            bail!("{}", tf!("任务「{name}」的计划时间已过", name = task.name));
        }
    }
    Ok(())
}

/// 两份任务的计划是同一个。
fn same_time(a: &Task, b: &Task) -> bool {
    a.schedule == b.schedule && a.zone == b.zone
}

/// 刚启动时补排以前看：这个任务的这个计划时刻已经启动过（有到点的运行记录；命令没输完、在 `retry`
/// 里的不算）。
fn launched(file: &TaskFile, task: &str, at: &Wall, retry: &HashSet<String>) -> bool {
    file.runs.iter().any(|run| {
        run.task == task && run.at == *at && run.trigger.timed() && !retry.contains(&run.id)
    })
}

/// 这次运行用掉一次性任务的计划：到点（含补运行）的、仅一次的任务。点「立即运行」的试运行、重试的不算。
fn spends_once(run: &Run, task: &Task) -> bool {
    run.trigger.timed() && matches!(task.schedule, Schedule::Once { .. })
}

/// 用掉一次性任务 `task`（启动时那一份）的计划：停用，加修订号（开着的旧编辑窗口保存时会被拒）。
/// 计划已经改了（改到了别的时间）、已经停用了的不动：改期后的那次照常运行。改了返回 true。
fn spend(file: &mut TaskFile, task: &Task) -> bool {
    match file.task_mut(&task.id) {
        Some(current) if current.enabled && same_time(current, task) => {
            current.enabled = false;
            current.rev += 1;
            true
        }
        _ => false,
    }
}

/// 这次运行的会话开出来的时刻（1970 年以来的秒数）：等代理、建工作树、准备命令都在开终端之前，
/// 闲置、「刚开」都从这时算。旧版本的记录没记，用开始的时间。
fn opened_at(run: &Run) -> u64 {
    run.term_at.max(run.started)
}

/// 在运行记录的说明（[`Run::reason`]）后面加一句，已经有了的不重复加。前一句末尾的句号去掉。
fn add_reason(run: &mut Run, text: &str) {
    let bare = |text: &str| text.trim_end_matches('。').to_string();
    if text.is_empty() || run.reason.split('；').any(|part| bare(part) == bare(text)) {
        return;
    }
    if !run.reason.is_empty() {
        run.reason = bare(&run.reason) + "；";
    }
    run.reason.push_str(text);
}

/// 常驻进程启动时：记成工作树已删除（改动 0）、目录却还在的运行（上次退出前没删完，或者旧版本没记
/// 删不掉的），改回保留。
fn kept_leftovers(file: &mut TaskFile) {
    for run in &mut file.runs {
        let left = run.changes == Some(0)
            && run.ended.is_some()
            && run
                .worktree
                .as_deref()
                .is_some_and(|path| Path::new(path).exists());
        if left {
            run.changes = None;
            add_reason(run, tr(KEPT_FAILED));
        }
    }
}

/// 任务运行的程序叫什么（等代理时界面上写「就绪后运行 …」）。
fn run_name(task: &Task) -> String {
    task::program_word(task.program_command())
        .map(task::program_name)
        .unwrap_or_default()
}

/// 给客户端的一份：带上主机的钟、常驻进程是不是 root、在等代理的运行（这几样不存盘）。
fn pushed(file: &TaskFile, waiting: &[Run]) -> TaskFile {
    let mut copy = file.clone();
    copy.clock = Some(clock::now().clock);
    copy.owed.clear();
    for run in &mut copy.runs {
        run.redo = can_redo(file, run);
    }
    copy.snaps.clear();
    copy.runs.retain(|run| !again(waiting, run));
    copy.runs.splice(0..0, waiting.iter().cloned());
    copy
}

/// 失败的那一步能重试。没有改动的工作树运行完就删了，没处接着做。
fn can_redo(file: &TaskFile, run: &Run) -> bool {
    let there = || (run.worktree.as_ref()).is_none_or(|tree| Path::new(tree).is_dir());
    run.redoable() && file.snap(&run.id).is_some() && there()
}

/// 已经记下了、又在等代理的（重启后接着做运行前的步骤）：只推在等的那份。
fn again(waiting: &[Run], run: &Run) -> bool {
    waiting.iter().any(|shown| shown.id == run.id)
}

/// 订阅 `tasks` 推的对象：任务、运行记录（新的在前，在等代理的最前）、主机的钟（编号为空）。
fn items(file: &TaskFile, waiting: &[Run]) -> Vec<Item> {
    let item = |kind, id: &str, data| Item {
        kind,
        id: id.to_string(),
        data,
        mark: None,
    };
    let tasks = (file.tasks.iter()).map(|task| {
        item(
            "task",
            &task.id,
            serde_json::to_value(task).unwrap_or_default(),
        )
    });
    let kept = file.runs.iter().filter(|run| !again(waiting, run));
    let runs = waiting.iter().chain(kept).map(|run| {
        let mut data = serde_json::to_value(run).unwrap_or_default();
        if can_redo(file, run) {
            data["redo"] = true.into();
        }
        item("run", &run.id, data)
    });
    let clock = serde_json::to_value(clock::now().clock).unwrap_or_default();
    tasks
        .chain(runs)
        .chain([item("clock", "", clock)])
        .collect()
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// 这个仓库的终端从 `from` 起还没用过的最小序号，拼成会话的名字。
pub(crate) fn free_key(keys: &[String], repo: &str, from: u32) -> String {
    let normalized = session_key(repo);
    let used: Vec<u32> = keys
        .iter()
        .filter_map(|key| {
            let rest = key.strip_prefix(&normalized)?;
            match rest {
                "" => Some(1),
                _ => rest.strip_prefix(TERM_KEY_SEPARATOR)?.parse().ok(),
            }
        })
        .collect();
    let number = (from..).find(|n| !used.contains(n)).unwrap_or(from);
    task::term_key(repo, number)
}

/// 命令在哪种 shell 里输入：要开的 `shell`（没指定就是 kuaid 默认开的那个）。认不出的照 sh 的写。
pub(crate) fn shell_kind(shell: &[String]) -> Shell {
    let program = match shell.first() {
        Some(program) => program.clone(),
        None => crate::term::default_shell(),
    };
    Shell::of_program("", &program).unwrap_or(Shell::Posix)
}

/// 新开的会话里要运行的命令（`term.open` 的 `launch`：新建会话页、预设、归档的「继续」）：和任务
/// 的运行一样替用户输入命令和第一句话。设了代理、还没就绪时先等它，一直等到就绪；点了取消、等的时候
/// 有人在这个终端里敲了键、会话结束了就不输入。`name`：开它的预设的名称（`term.open` 的 `start`），
/// 等代理时界面上写，空着写程序名。
pub(crate) fn type_first(
    native: &Native,
    session: Arc<Session>,
    first: fr_core::protocol::TermLaunch,
    name: &str,
    shell: &[String],
) {
    let (native, name, shell) = (native.clone(), name.to_string(), shell.to_vec());
    let mut within = Within::opened(Vec::new());
    std::thread::spawn(move || {
        type_first_now(&native, &session, first, &name, &shell, &mut within);
    });
}

/// 命令要输入到的 shell 现在是什么环境：和要的不一样的，写在命令前面改掉。
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Within {
    proxy: Option<fr_core::proxy::Proxy>,
    own: Vec<(String, String)>,
    changed: Vec<(String, Option<String>)>,
}

impl Within {
    /// 刚开的：带着这时的代理（见 `crate::term::pty::shell_env`）和 `own`。
    pub(crate) fn opened(own: Vec<(String, String)>) -> Within {
        Within {
            proxy: crate::proxy::current(),
            own,
            changed: Vec::new(),
        }
    }

    /// 再输入一次的要带着 `own`。
    pub(crate) fn want(&mut self, own: Vec<(String, String)>) {
        self.changed = crate::proxy::env_between(&self.own, &own);
        self.own = own;
    }

    fn prefix(&mut self, shell: Shell) -> String {
        let mut changed = std::mem::take(&mut self.changed);
        changed.extend(crate::proxy::env_changes(self.proxy.as_ref()));
        self.proxy = crate::proxy::current();
        shell.env_prefix(&changed)
    }
}

/// 同 [`type_first`]，在调用的线程里做，做完才返回。
fn type_first_now(
    native: &Native,
    session: &Arc<Session>,
    first: fr_core::protocol::TermLaunch,
    name: &str,
    shell: &[String],
    within: &mut Within,
) {
    let Some((typed, paste)) = first_line(session, first, Way::Own, name, shell, within) else {
        return;
    };
    if type_line(session, typed.line)
        && let Some(why) = paste.and_then(|paste| paste.hand(session, native, deliver::ANSWER_WAIT))
    {
        crate::daemon::log(&format!("First message for session {}: {why}", session.id));
    }
}

/// 等代理、等提示符，回要输入哪一行；提示词要另外粘贴的带着它。等代理时取消了、会话结束了的是 None。
/// `way`：没包运行环境的照它改。
pub(crate) fn first_line(
    session: &Arc<Session>,
    first: fr_core::protocol::TermLaunch,
    way: Way,
    name: &str,
    shell: &[String],
    within: &mut Within,
) -> Option<(deliver::Typed, Option<Paste>)> {
    let shell = shell_kind(shell);
    let run = match name.trim() {
        "" => task::program_word(&first.launch.command)
            .map(task::program_name)
            .unwrap_or_default(),
        name => name.to_string(),
    };
    if session.wait_launch(&run, None, || false) != crate::proxy::Waited::Ready {
        return None;
    }
    // 等完再拼：等的时候代理的设置可能改了
    let wrapped = session.wrapped();
    let way = match wrapped {
        Some(_) => Way::Boxed,
        None => way,
    };
    let who = For::Term(&session.id);
    let launch = prepare(&first.launch, &session.cwd, way, who).carrying(&first.prompt);
    // 带第一句话的加上界面上不写的参数（Codex 不在启动时问要不要更新）；只运行命令的照原样输入
    let asked = !first.prompt.trim().is_empty();
    // 等的时候改了、清了代理：shell 里还是开的时候那份，先换成现在的
    let line = launch.line(shell, asked, &session.lifted(), &within.prefix(shell));
    let paste = asked
        .then(|| Paste::of(launch.launch(), shell, first.prompt))
        .flatten()
        .map(|paste| paste.inside(wrapped.as_ref()));
    if !wait_prompt(session) {
        return None;
    }
    let before = session.tail_text(usize::MAX);
    Some((deliver::Typed { line, before }, paste))
}

/// 新工作树里新开的终端（`term.open` 带 `worktree`，见 `crate::worktree`）：先输入准备命令 `prep`，等它
/// 运行完（shell 又闲下来，最多 [`PREP_WAIT`]），再照 [`type_first`] 输入要运行的命令；没有要运行的只
/// 输入准备命令。会话结束了就不再输入。
pub(crate) fn type_prep(
    native: &Native,
    session: Arc<Session>,
    prep: String,
    first: Option<fr_core::protocol::TermLaunch>,
    name: &str,
    shell: &[String],
) {
    let (native, name, shell) = (native.clone(), name.to_string(), shell.to_vec());
    let mut within = Within::opened(Vec::new());
    std::thread::spawn(move || {
        if type_prep_now(&session, prep)
            && let Some(first) = first
        {
            type_first_now(&native, &session, first, &name, &shell, &mut within);
        }
    });
}

/// [`type_prep`] 的前一半，在调用的线程里做：输入准备命令 `prep`，等它运行完才返回。会话结束了是 false。
fn type_prep_now(session: &Session, prep: String) -> bool {
    type_line(session, Line::plain(prep)) && prep_over(session)
}

/// 等输入了的准备命令运行完。会话结束了是 false。
pub(crate) fn prep_over(session: &Session) -> bool {
    let typed = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(500));
        if !session.glance().alive {
            return false;
        }
        // 刚输入时程序可能还没起来：过一会儿再看
        let done = typed.elapsed() >= Duration::from_secs(2) && !session.busy();
        if done || typed.elapsed() >= PREP_WAIT {
            return true;
        }
    }
}

/// 等提示符出来（屏幕安静了、光标不在行首），最多等 [`PROMPT_WAIT`]、[`BLANK_WAIT`]。会话结束了是 false。
pub(crate) fn wait_prompt(session: &Session) -> bool {
    let start = Instant::now();
    loop {
        let glance = session.glance();
        let ready = glance.quiet.is_some_and(|quiet| quiet >= PROMPT_QUIET)
            && glance.column.is_some_and(|column| column > 0);
        let blank = || session.tail_text(usize::MAX).trim().is_empty();
        let over = match start.elapsed() {
            waited if waited < PROMPT_WAIT => false,
            waited => waited >= BLANK_WAIT || !blank(),
        };
        if !glance.alive || ready || over {
            return glance.alive;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// 提示符出来了就输入命令、回车；等不到也照样输入。会话结束了是 false。
fn type_line(session: &Session, line: Line) -> bool {
    let ready = wait_prompt(session);
    if ready {
        session.input(line.keys());
    }
    ready
}

#[cfg(test)]
mod tests {
    use fr_core::tasks::Clock;

    use super::*;
    use crate::worktree::{count_changes, try_remove as try_remove_worktree};

    #[test]
    fn 任务目录归一个任务_别人的和没标记的不接着用() {
        let root = std::env::temp_dir().join(format!("kuaid-claim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("tasks").join("夜间");
        let task = |id: &str, dir: &str| -> Task {
            serde_json::from_value(serde_json::json!({
                "id": id, "name": dir, "repo": "", "dir": dir, "prompt": "做事",
                "schedule": { "kind": "manual" },
                "preset": { "name": "p", "command": "codex" },
                "launch": { "command": "codex", "prompt": "paste" },
            }))
            .unwrap()
        };
        let mut book = TaskFile {
            tasks: vec![task("t1", "夜间")],
            ..TaskFile::default()
        };
        claim_dir(&dir, "t1", false, &book).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join(DIR_MARK)).unwrap(), "t1");
        // 自己的接着用，别的任务不行
        claim_dir(&dir, "t1", false, &book).unwrap();
        assert!(claim_dir(&dir, "t2", true, &book).is_err());
        // 没标记的：空目录、运行过的任务接着用；有文件又没运行过的（删了的任务留下的）不用
        let old = root.join("tasks").join("旧的");
        std::fs::create_dir_all(&old).unwrap();
        claim_dir(&old, "t3", false, &book).unwrap();
        std::fs::remove_file(old.join(DIR_MARK)).unwrap();
        std::fs::write(old.join("产物.txt"), "x").unwrap();
        assert!(claim_dir(&old, "t4", false, &book).is_err());
        claim_dir(&old, "t3", true, &book).unwrap();
        // 同名的文件不是目录
        let file = root.join("tasks").join("文件");
        std::fs::write(&file, "x").unwrap();
        assert!(claim_dir(&file, "t5", false, &book).is_err());

        // 新建时换成没人占着的：t1 还在，用「夜间」的加序号；大小写不同也算同一个
        let settle = |id: &str, dir: &str, book: &TaskFile| {
            let mut ops = [TaskOp::Set {
                task: Box::new(task(id, dir)),
                new: true,
            }];
            settle_dirs(&mut ops, book, &root.join("tasks"));
            match &ops[0] {
                TaskOp::Set { task, .. } => task.dir.clone(),
                _ => unreachable!(),
            }
        };
        assert_eq!(settle("t6", "夜间", &book), "夜间-2");
        assert_eq!(settle("t1", "夜间", &book), "夜间");
        assert_eq!(settle("t6", "文件", &book), "文件-2");
        assert_eq!(settle("t6", "没有过", &book), "没有过");
        // t1 删了：目录里只有它的标记，能接着用；有文件的留给用户，换一个
        book.tasks.clear();
        assert_eq!(settle("t6", "夜间", &book), "夜间");
        claim_dir(&dir, "t6", false, &book).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join(DIR_MARK)).unwrap(), "t6");
        std::fs::write(dir.join("报告.md"), "x").unwrap();
        assert_eq!(settle("t7", "夜间", &book), "夜间-2");
        assert!(claim_dir(&dir, "t7", false, &book).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn 挑没用过的最小序号() {
        let sep = TERM_KEY_SEPARATOR;
        let repo = "/home/me/app";
        assert_eq!(free_key(&[], repo, 2), format!("{repo}{sep}2"));
        assert_eq!(free_key(&[format!("{repo}{sep}2")], repo, 1), repo);
        let keys = vec![
            repo.to_string(),
            format!("{repo}{sep}2"),
            format!("{repo}{sep}4"),
            format!("/home/me/app2{sep}3"),
        ];
        assert_eq!(free_key(&keys, repo, 1), format!("{repo}{sep}3"));
    }

    #[test]
    fn 用时_启动时停过一会儿_接着干完的按最后停下的算() {
        let secs = Duration::from_secs;
        let mut run = Run {
            started: 1000,
            ..Default::default()
        };
        // 还没输出过、刚有输出：不记
        assert!(!settle(&mut run, None, None, 1002));
        assert!(!settle(&mut run, Some(secs(1)), None, 1003));
        assert_eq!(run.seconds, None);
        // 启动后第 3 秒起屏幕停了 10 秒（冷启动在等）：先记成 3 秒
        assert!(settle(&mut run, Some(secs(10)), None, 1013));
        assert_eq!(run.seconds, Some(3));
        assert!(!settle(&mut run, Some(secs(15)), None, 1018));
        // 停了 17 秒后干起活来：清掉，干完停下以后按最后一次变化重记
        assert!(settle(&mut run, Some(secs(1)), None, 1021));
        assert_eq!(run.seconds, None);
        assert!(!settle(&mut run, Some(secs(2)), None, 1030));
        assert!(settle(&mut run, Some(secs(12)), None, 1045));
        assert_eq!(run.seconds, Some(33));
        // 停下半小时后屏幕又变了（程序原地重画）：不再改
        assert!(!settle(&mut run, Some(secs(1)), None, 2900));
        assert!(!settle(&mut run, Some(secs(20)), None, 2920));
        assert_eq!(run.seconds, Some(33));
    }

    #[test]
    fn 用时_停下以后有人按了回车_接着的变化不算() {
        let secs = Duration::from_secs;
        let mut run = Run {
            started: 1000,
            seconds: Some(11),
            ..Default::default()
        };
        // 停下 45 秒后有人输入 /exit、回车（第 1056 秒），屏幕随即变了：不清掉
        assert!(!settle(&mut run, Some(secs(0)), Some(secs(0)), 1056));
        assert!(!settle(&mut run, Some(secs(11)), Some(secs(11)), 1067));
        assert_eq!(run.seconds, Some(11));
        // 回车是在停下之前按的（第 1010 秒，答了一开始问的）：之后屏幕又变了，照样是程序接着在干
        let mut asked = Run {
            started: 1000,
            seconds: Some(11),
            ..Default::default()
        };
        assert!(settle(&mut asked, Some(secs(0)), Some(secs(30)), 1040));
        assert_eq!(asked.seconds, None);
    }

    #[test]
    fn 仍在运行_交互的ai助手看干没干活_别的看程序在不在() {
        let secs = Duration::from_secs;
        let glance = |work: Option<u64>, quiet: Option<u64>| Glance {
            alive: true,
            column: Some(2),
            quiet: quiet.map(secs),
            work: work.map(secs),
            stirred: None,
            entered: None,
            viewed: None,
        };
        let busy = || true;
        // 昨天 03:00 开始、半小时后干完，停在输入框上（程序一直在）：今天 03:00 不算仍在运行
        let day = 24 * 3600;
        let yesterday = glance(Some(day - 1800), Some(60));
        assert!(!running(true, &yesterday, day, busy));
        // 回答完十几秒（会话页已是静默）不算；正在干活的算
        assert!(!running(true, &glance(Some(12), Some(12)), 600, busy));
        assert!(running(true, &glance(Some(2), Some(1)), 3600, busy));
        // 刚开的都算；还没干过活的，开出来两分钟以内算
        assert!(running(true, &glance(Some(15), Some(15)), 18, busy));
        assert!(running(true, &glance(None, None), 60, busy));
        assert!(!running(true, &glance(None, None), 300, busy));
        // 别的程序：还在跑就算，多久没输出都一样；回到了提示符的不算
        assert!(running(false, &glance(None, Some(day)), day, busy));
        assert!(!running(false, &glance(None, Some(5)), 300, || false));
        assert!(running(false, &glance(None, None), 60, || false));
        // 会话里的程序结束了
        let ended = Glance {
            alive: false,
            ..glance(Some(1), Some(1))
        };
        assert!(!running(true, &ended, 5, busy));
        assert!(!running(false, &ended, 5, busy));
    }

    #[test]
    fn 闲置结束_回答完没人看_过了时长才结束() {
        let min = |n: u64| Duration::from_secs(n * 60);
        let glance = |work: Option<u64>, viewed: Option<u64>| Glance {
            alive: true,
            column: Some(2),
            quiet: work.map(min),
            work: work.map(min),
            stirred: None,
            entered: None,
            viewed: viewed.map(min),
        };
        let idle = min(10);
        // 回答完 10 分钟、没人接过：结束
        let done = glance(Some(10), None);
        assert!(idle_out(&done, min(40), idle));
        // 回答完 9 分钟：还不到
        assert!(!idle_out(&glance(Some(9), None), min(40), idle));
        // 正接着看的（只看的也算）、刚走开不到 10 分钟的：不结束
        assert!(!idle_out(&glance(Some(30), Some(0)), min(40), idle));
        assert!(!idle_out(&glance(Some(30), Some(5)), min(40), idle));
        // 干完以后看过、走开 10 分钟了：结束
        assert!(idle_out(&glance(Some(30), Some(12)), min(40), idle));
        // 一直没干过活（提示词没送到）：从开始算
        assert!(idle_out(&glance(None, None), min(11), idle));
        assert!(!idle_out(&glance(None, None), min(9), idle));
        // 程序已经结束的不归这里
        let ended = Glance {
            alive: false,
            ..done
        };
        assert!(!idle_out(&ended, min(40), idle));
        // 有人不到 10 分钟以前在里面按过回车：不结束
        let typed = |ago: u64| Glance {
            entered: Some(min(ago)),
            ..done
        };
        assert!(!idle_out(&typed(3), min(40), idle));
        assert!(idle_out(&typed(10), min(40), idle));
        // 答完 40 分钟、后台的渲染刚跑完：从渲染停了算起
        let rendered = |ago: u64| Glance {
            work: Some(min(40)),
            stirred: Some(min(ago)),
            ..done
        };
        assert!(!idle_out(&rendered(0), min(60), idle));
        assert!(!idle_out(&rendered(9), min(60), idle));
        assert!(idle_out(&rendered(10), min(60), idle));
        assert!(
            running(true, &rendered(0), 3600, || true),
            "还在等渲染的算仍在运行"
        );
    }

    #[test]
    fn 闲置和刚开都从开终端算_等代理建工作树的时间不算() {
        let run = Run {
            started: 1_000,
            term_at: 1_700,
            ..Default::default()
        };
        assert_eq!(opened_at(&run), 1_700);
        // 旧版本的记录没记开终端的时刻
        let old = Run {
            started: 1_000,
            ..Default::default()
        };
        assert_eq!(opened_at(&old), 1_000);
    }

    #[test]
    fn 交互的ai助手才按干没干活算() {
        let make = |preset: &str, custom: Option<&str>, model: &str| -> Task {
            let mut task: Task = serde_json::from_value(serde_json::json!({
                "id": "t1",
                "name": "夜间",
                "prompt": "hi",
                "repo": "",
                "preset": { "name": "p", "command": preset },
                "launch": { "command": preset, "prompt": "paste" },
                "schedule": { "kind": "daily", "time": "03:00" },
            }))
            .unwrap();
            task.launch = match custom {
                Some(text) => task::custom_launch(text),
                None => task::compose(
                    preset,
                    Program::with_args(preset),
                    model,
                    "",
                    Default::default(),
                ),
            };
            task.custom = custom.is_some();
            task
        };
        let preset = |command: &str, model: &str| stays(&make(command, None, model));
        let custom = |text: &str| stays(&make("pwsh", Some(text), ""));
        assert!(preset("claude", "sonnet"));
        assert!(preset("agy", ""));
        assert!(preset("opencode", ""));
        assert!(custom(r"C:\tools\claude.cmd --verbose"));
        // 运行结束即退出的、认不出的程序：看程序在不在
        assert!(!preset("opencode", "openai/gpt-6.2-sol"));
        assert!(!custom("opencode run -m openai/x"));
        assert!(!preset("pwsh -File nightly.ps1", ""));
    }

    #[test]
    fn 最后一行_ai_助手记下了回复就只换成新的回复() {
        let mut run = Run::default();
        // 空的不记；先弹出来的框照记
        assert!(!note_last(&mut run, String::new(), true));
        assert!(note_last(
            &mut run,
            "enter continue \u{b7} esc back".into(),
            true
        ));
        assert!(note_last(&mut run, "\u{25cf} kuai-42".into(), true));
        assert!(!note_last(&mut run, "\u{25cf} kuai-42".into(), true));
        // 退出以后屏幕上只剩 shell 的输出：留着回复
        assert!(!note_last(&mut run, "claude --resume 1234".into(), true));
        assert_eq!(run.last, "kuai-42", "开头的符号不要");
        assert!(note_last(&mut run, "\u{2022} done".into(), true));
        assert_eq!(run.last, "done");
        // 不是 AI 助手的：照换
        let mut script = Run {
            last: "step 1".into(),
            replied: true,
            ..Default::default()
        };
        assert!(note_last(&mut script, "all done".into(), false));
        assert_eq!(script.last, "all done");
    }

    #[test]
    fn 照要开的_shell_引用() {
        if !cfg!(windows) {
            assert_eq!(shell_kind(&[]), Shell::Posix);
        }
        let kind = |program: &str| shell_kind(&[program.to_string()]);
        assert_eq!(
            kind(r"C:\Program Files\PowerShell\7\pwsh.exe"),
            Shell::PowerShell
        );
        assert_eq!(kind(r"C:\Windows\system32\cmd.exe"), Shell::Cmd);
        assert_eq!(kind("/usr/bin/fish"), Shell::Posix);
        assert_eq!(kind("/opt/xonsh"), Shell::Posix);
    }

    pub(super) fn sample(id: &str, schedule: Schedule, missed: Missed) -> Task {
        use fr_core::task::{Confirm, compose};
        Task {
            id: id.into(),
            name: "评审".into(),
            prompt: "看一下".into(),
            repo: "/srv/app".into(),
            dir: String::new(),
            worktree: None,
            trust: false,
            preset: fr_core::tasks::PresetRef {
                id: "claude".into(),
                name: "Claude Code".into(),
                icon: "claude-code".into(),
                hue: None,
                command: "claude".into(),
            },
            model: String::new(),
            effort: String::new(),
            confirm: Confirm::ReadOnly,
            launch: compose("claude", Some(Program::CLAUDE), "", "", Confirm::ReadOnly),
            custom: false,
            shell: Vec::new(),
            schedule,
            zone: String::new(),
            check: String::new(),
            enabled: true,
            missed,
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

    fn at(hour: u32, minute: u32) -> Wall {
        Wall::new(2026, 11, 28, hour, minute)
    }

    fn file_of(tasks: Vec<Task>) -> TaskFile {
        TaskFile {
            tasks,
            ..Default::default()
        }
    }

    #[test]
    fn 一次性任务_错过后选跳过_记一条跳过并停用() {
        use fr_core::schedule::{Date, Time};
        let once = Schedule::Once {
            date: Date {
                year: 2026,
                month: 11,
                day: 28,
            },
            time: Time::new(9, 0),
        };
        let file = file_of(vec![sample("a", once, Missed::Skip)]);
        // 主机一直没运行，10:30 才看到 9:00 的计划
        let (due, skipped, spent) = derive(&file, &span(at(8, 0), at(10, 30)), |_, _| false);
        assert!(due.is_empty());
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0].outcome, Outcome::Skipped);
        assert_eq!(spent, ["a"]);
        // 补运行的不在这里停用（运行记录那一步停用）
        let file = file_of(vec![sample(
            "a",
            Schedule::Daily {
                time: Time::new(9, 0),
            },
            Missed::CatchUp,
        )]);
        let (due, skipped, spent) = derive(&file, &span(at(8, 0), at(10, 30)), |_, _| false);
        assert_eq!((due.len(), skipped.len(), spent.len()), (1, 0, 0));
        assert_eq!(due[0].trigger, Trigger::CatchUp);
    }

    #[test]
    fn 恢复时这一分钟也到点_之前错过的照设置补运行或记跳过() {
        let file = file_of(vec![sample("a", Schedule::Hourly, Missed::CatchUp)]);
        let (due, skipped, _) = derive(&file, &span(at(8, 0), at(10, 0)), |_, _| false);
        let got: Vec<(Wall, Trigger)> = due.iter().map(|job| (job.at, job.trigger)).collect();
        assert_eq!(
            got,
            [
                (at(9, 0), Trigger::CatchUp),
                (at(10, 0), Trigger::Scheduled)
            ]
        );
        assert!(skipped.is_empty());
        let file = file_of(vec![sample("a", Schedule::Hourly, Missed::Skip)]);
        let (due, skipped, _) = derive(&file, &span(at(8, 0), at(10, 0)), |_, _| false);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].at, at(10, 0));
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0].at, at(9, 0));
        // 之前没有错过的（上一次就在恢复前）：只运行这一次
        let (due, skipped, _) = derive(&file, &span(at(9, 0), at(10, 0)), |_, _| false);
        assert_eq!((due.len(), skipped.len()), (1, 0));
    }

    #[test]
    fn 运行前检查在运行的目录里跑_仓库不在了照失败算() {
        let dir = crate::files::tests::TempDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let tasks = Tasks::new(dir.0.join("tasks.json"));
        let mut task = sample("a", Schedule::Manual, Missed::Skip);
        task.repo = dir.0.join("没了").to_string_lossy().into_owned();
        assert!(tasks.place(&task).is_err());
        task.repo = dir.0.to_string_lossy().into_owned();
        assert_eq!(tasks.place(&task).unwrap(), dir.0);
    }

    #[test]
    fn 以前记的回复带着符号_读回来就去掉() {
        use serde_json::json;
        let dir = crate::files::tests::TempDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let run =
            |id: &str, last: &str| json!({ "id": id, "task": "a", "at": at(9, 0), "last": last });
        let kept = json!({ "runs": [run("r1", "\u{25cf} 已完成"), run("r2", "all done")] });
        std::fs::write(dir.0.join("tasks.json"), kept.to_string()).unwrap();
        let runs = Tasks::new(dir.0.join("tasks.json")).get().runs;
        let read: Vec<_> = (runs.iter())
            .map(|run| (run.last.as_str(), run.replied))
            .collect();
        assert_eq!(read, [("已完成", true), ("all done", false)]);
    }

    #[test]
    fn 画面只删存上盘的和上一份都不再引用的_存不上盘时不删() {
        let dir = crate::files::tests::TempDir::new();
        std::fs::create_dir_all(dir.0.join("task-screens")).unwrap();
        for run in ["r1", "r2", "r3"] {
            std::fs::write(dir.0.join("task-screens").join(format!("{run}.bin")), "x").unwrap();
        }
        let with = |id: &str| Run {
            id: id.into(),
            task: "a".into(),
            screen: true,
            ..Default::default()
        };
        let backup = TaskFile {
            runs: vec![with("r1")],
            ..Default::default()
        };
        std::fs::write(
            dir.0.join("tasks.json.bak"),
            serde_json::to_string(&backup).unwrap(),
        )
        .unwrap();
        let tasks = Tasks::new(dir.0.join("tasks.json"));
        let file = TaskFile {
            runs: vec![with("r2")],
            ..Default::default()
        };
        tasks.prune_screens(&file);
        let left = |run: &str| {
            dir.0
                .join("task-screens")
                .join(format!("{run}.bin"))
                .exists()
        };
        assert!(left("r1") && left("r2") && !left("r3"));
        // 存不上盘（目录的位置是个文件）：commit 报没存上
        std::fs::write(dir.0.join("blocked"), "").unwrap();
        let stuck = Tasks::new(dir.0.join("blocked").join("tasks.json"));
        assert!(!stuck.commit(&file));
    }

    fn once_at(hour: u32) -> Schedule {
        use fr_core::schedule::{Date, Time};
        Schedule::Once {
            date: Date {
                year: 2026,
                month: 11,
                day: 28,
            },
            time: Time::new(hour, 0),
        }
    }

    #[test]
    fn 一次性任务改了时间_旧的那次不停用新计划_停用时加修订号() {
        let mut file = file_of(vec![sample("a", once_at(3), Missed::CatchUp)]);
        let old = file.task("a").cloned().unwrap();
        file.task_mut("a").unwrap().schedule = once_at(4);
        assert!(!spend(&mut file, &old));
        assert!(file.task("a").unwrap().enabled);
        let current = file.task("a").cloned().unwrap();
        assert!(spend(&mut file, &current));
        let after = file.task("a").unwrap();
        assert!(!after.enabled);
        assert_eq!(after.rev, current.rev + 1);
        // 已经停用的不再加
        assert!(!spend(&mut file, &current));
    }

    #[test]
    fn 等代理的时候任务暂停_删除_改了计划_按现在的任务来() {
        use fr_core::schedule::Time;
        let dir = crate::files::tests::TempDir::new();
        let tasks = Tasks::new(dir.0.join("tasks.json"));
        let daily = |hour| Schedule::Daily {
            time: Time::new(hour, 0),
        };
        let set = |task: Task| {
            tasks
                .apply(&[TaskOp::Set {
                    task: Box::new(task),
                    new: false,
                }])
                .unwrap()
        };
        set(sample("a", daily(3), Missed::Skip));
        let old = tasks.get().task("a").cloned().unwrap();
        // 只改了提示词：照改过的运行
        set(Task {
            prompt: "新的".into(),
            ..old.clone()
        });
        assert_eq!(
            tasks.recheck(&old, Trigger::Scheduled).unwrap().prompt,
            "新的"
        );
        // 暂停了：到点的跳过，立即运行的照样运行
        let enable = |enabled| {
            tasks
                .apply(&[TaskOp::Enable {
                    id: "a".into(),
                    enabled,
                }])
                .unwrap()
        };
        enable(false);
        assert_eq!(tasks.recheck(&old, Trigger::Scheduled), Err(Some(PAUSED)));
        assert_eq!(tasks.recheck(&old, Trigger::CatchUp), Err(Some(PAUSED)));
        assert!(tasks.recheck(&old, Trigger::Manual).is_ok());
        // 改了计划：旧计划的这次跳过
        enable(true);
        let current = tasks.get().task("a").cloned().unwrap();
        set(Task {
            schedule: daily(4),
            ..current
        });
        assert_eq!(
            tasks.recheck(&old, Trigger::Scheduled),
            Err(Some(RESCHEDULED))
        );
        // 触发器叫的不看时间改没改，看触发器
        assert!(tasks.recheck(&old, Trigger::Event).is_ok());
        let watched = Task {
            on: Some(fr_core::tasks::On {
                plugin: "triggers".into(),
                trigger: "file".into(),
                ..Default::default()
            }),
            ..old.clone()
        };
        assert_eq!(
            tasks.recheck(&watched, Trigger::Event),
            Err(Some(RESCHEDULED))
        );
        // 仅一次的只有到点的那次用掉计划
        let once = Task {
            schedule: Schedule::Once {
                date: fr_core::schedule::Date::new(2026, 12, 1),
                time: fr_core::schedule::Time::new(3, 0),
            },
            ..old.clone()
        };
        let spends = |trigger| {
            let run = Run {
                trigger,
                ..Run::default()
            };
            spends_once(&run, &once)
        };
        assert!(spends(Trigger::Scheduled) && spends(Trigger::CatchUp));
        assert!(
            ![Trigger::Event, Trigger::Manual, Trigger::Retry]
                .map(spends)
                .contains(&true)
        );
        // 删了：都不再运行、不记
        tasks.apply(&[TaskOp::Remove { id: "a".into() }]).unwrap();
        assert_eq!(tasks.recheck(&old, Trigger::Scheduled), Err(None));
        assert_eq!(tasks.recheck(&old, Trigger::Manual), Err(None));
    }

    #[test]
    fn 命令没输完常驻进程就退出_重启后记成失败_到点的那次重新排() {
        let dir = crate::files::tests::TempDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let workspaces = || crate::workspaces::Workspaces::new(dir.0.join("workspaces.json"));
        let (terms, _) = crate::term::tests::fake_registry();
        let shared = Shared::with_dirs(terms, None, "1.0.0".into(), dir.0.clone(), workspaces());
        let mut task = sample("a", once_at(3), Missed::CatchUp);
        task.repo = dir.0.to_string_lossy().into_owned();
        task.custom = true;
        task.launch = fr_core::task::custom_launch("kuai-test-program");
        shared
            .tasks
            .apply(&[TaskOp::Set {
                task: Box::new(task),
                new: false,
            }])
            .unwrap();
        let task = shared.tasks.get().task("a").cloned().unwrap();
        let run = shared.tasks.start_run(
            &shared,
            &task,
            at(3, 0),
            Trigger::Scheduled,
            Some(Finish(&shared.tasks)),
            String::new(),
        );
        // 记下了、命令还没输完：一次性任务的计划还没用掉
        assert_eq!(run.outcome, Outcome::Started);
        assert!(run.pending);
        assert!(shared.tasks.get().task("a").unwrap().enabled);
        // 这个进程自己刚开的不算上次留下的：第一次看时间时不收拾它
        assert!(shared.tasks.undelivered(&shared).is_empty());
        assert!((shared.tasks.get().runs.iter()).any(|r| r.id == run.id && r.pending));
        // 常驻进程这时退出了，重启
        let (terms, _) = crate::term::tests::fake_registry();
        let again = Shared::with_dirs(terms, None, "1.0.0".into(), dir.0.clone(), workspaces());
        let retry = again.tasks.undelivered(&again);
        assert!(retry.contains(&run.id));
        let file = again.tasks.get();
        let failed = file.runs.iter().find(|r| r.id == run.id).unwrap();
        assert_eq!(failed.outcome, Outcome::Failed);
        assert!(!failed.pending);
        assert!(failed.ended.is_some());
        assert_eq!(failed.reason, tr(INTERRUPTED));
        // 到点的那次不算启动过，照错过的重新排；别的照旧算
        assert!(!launched(&file, "a", &at(3, 0), &retry));
        assert!(launched(&file, "a", &at(3, 0), &HashSet::new()));
        assert!(file.task("a").unwrap().enabled);
    }

    /// 每次是另一个常驻进程，读同一份文件。
    fn daemon(dir: &Path) -> Arc<Shared> {
        let workspaces = crate::workspaces::Workspaces::new(dir.join("workspaces.json"));
        let (terms, _) = crate::term::tests::fake_registry();
        Shared::with_dirs(terms, None, "1.0.0".into(), dir.to_path_buf(), workspaces)
    }

    /// 等到 `ready`，最多 15 秒。
    fn until(what: &str, ready: impl Fn() -> bool) {
        let since = Instant::now();
        while !ready() {
            assert!(since.elapsed() < Duration::from_secs(15), "等不到：{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// 先建一个目录（做第二遍会失败）、再开终端的「仅一次」任务。
    fn stepped(dir: &Path) -> Task {
        let mut task = sample("a", once_at(3), Missed::CatchUp);
        task.repo = dir.to_string_lossy().into_owned();
        task.custom = true;
        task.launch = fr_core::task::custom_launch("kuai-test-program");
        task.before = vec![fr_core::steps::Step::command("mkdir made")];
        task
    }

    #[test]
    fn 步骤做完_命令没输完就退出_重启后接着开终端_步骤不重做() {
        let dir = crate::files::tests::TempDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let shared = daemon(&dir.0);
        let set = TaskOp::Set {
            task: Box::new(stepped(&dir.0)),
            new: false,
        };
        shared.tasks.apply(&[set]).unwrap();
        let task = shared.tasks.get().task("a").cloned().unwrap();
        let hold = Some(Finish(&shared.tasks));
        let trigger = Trigger::Scheduled;
        (shared.tasks).start_run(&shared, &task, at(3, 0), trigger, hold, String::new());
        let one = |shared: &Shared| shared.tasks.get().runs[0].clone();
        until("开了终端", || one(&shared).pending);
        let first = one(&shared);
        assert_eq!(first.steps[0].state, fr_core::steps::StepState::Ok);

        // 另一个常驻进程：同一次运行，回到等着开终端，不算失败、也不另排一次
        let again = daemon(&dir.0);
        let retry = again.tasks.undelivered(&again);
        assert!(retry.is_empty());
        let run = one(&again);
        assert_eq!((run.outcome, run.pending), (Outcome::Waiting, false));
        assert!(run.term.is_none());
        assert!(launched(&again.tasks.get(), "a", &at(3, 0), &retry));
        // 收拾没了的会话时不碰它
        again.tasks.follow(&again);
        again.tasks.carry_on(&again);
        until("接着开了终端", || {
            let run = one(&again);
            run.outcome == Outcome::Started && run.term.is_some()
        });
        let file = again.tasks.get();
        assert_eq!(file.runs.len(), 1);
        assert_eq!(file.runs[0].id, first.id);
        assert!(dir.0.join("made").is_dir());
        // 输完了才用掉「仅一次」的计划
        let run = one(&again);
        assert!(run.pending && file.task("a").unwrap().enabled);
        let term = run.term.unwrap();
        (again.tasks).delivered(&again, &term, run.term_at, None, &task);
        assert!(!one(&again).pending);
        assert!(!again.tasks.get().task("a").unwrap().enabled);
    }

    #[test]
    fn 常驻进程退出时结束了终端_不当成输完了() {
        let dir = crate::files::tests::TempDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let shared = daemon(&dir.0);
        let mut task = stepped(&dir.0);
        task.before.clear();
        let set = TaskOp::Set {
            task: Box::new(task),
            new: false,
        };
        shared.tasks.apply(&[set]).unwrap();
        let task = shared.tasks.get().task("a").cloned().unwrap();
        let hold = Some(Finish(&shared.tasks));
        let trigger = Trigger::Scheduled;
        let run = (shared.tasks).start_run(&shared, &task, at(3, 0), trigger, hold, String::new());
        assert!(run.pending);
        // 正等着输的时候要退出
        shared.tasks.closing.store(true, Ordering::SeqCst);
        shared.terms.close(run.term.as_deref().unwrap());
        std::thread::sleep(Duration::from_millis(1500));
        let file = shared.tasks.get();
        assert!(file.runs[0].pending);
        assert!(file.task("a").unwrap().enabled, "计划还没用掉");
        let again = daemon(&dir.0);
        assert!(again.tasks.undelivered(&again).contains(&run.id));
    }

    #[test]
    fn 接着聊以前_正在后台删工作树的先停手() {
        let dir = crate::files::tests::TempDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let shared = daemon(&dir.0);
        let tasks = &shared.tasks;
        tasks.spare("r1").unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        tasks.tidying.locked().insert("r1".into(), stop.clone());
        let doing = Tidy(tasks.tidying.clone(), "r1".into());
        let deleting = std::thread::spawn(move || {
            let _doing = doing;
            while !stop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        tasks.spare("r1").unwrap();
        deleting.join().unwrap();
        assert!(tasks.tidying.locked().is_empty());
    }

    #[test]
    fn 时刻过了的仅一次任务不收_没动时刻的照收() {
        let now = clock::Now {
            wall: at(3, 0),
            clock: Clock {
                now: at(3, 0),
                ..Default::default()
            },
        };
        let set = |schedule: Schedule, enabled: bool| TaskOp::Set {
            task: Box::new(Task {
                enabled,
                ..sample("a", schedule, Missed::Skip)
            }),
            new: false,
        };
        let empty = file_of(Vec::new());
        assert!(too_late(&[set(once_at(3), true)], &empty, &now).is_err());
        assert!(too_late(&[set(once_at(4), true)], &empty, &now).is_ok());
        assert!(too_late(&[set(once_at(3), false)], &empty, &now).is_ok());
        assert!(too_late(&[set(Schedule::Hourly, true)], &empty, &now).is_ok());
        // 正在启动的那次还没停用它：改别的照收，改到更早的不收
        let file = file_of(vec![sample("a", once_at(3), Missed::Skip)]);
        assert!(too_late(&[set(once_at(3), true)], &file, &now).is_ok());
        assert!(too_late(&[set(once_at(2), true)], &file, &now).is_err());
        // 用掉了的重新启用
        let mut used = file.clone();
        used.tasks[0].enabled = false;
        let on = |enabled| TaskOp::Enable {
            id: "a".into(),
            enabled,
        };
        assert!(too_late(&[on(true)], &used, &now).is_err());
        assert!(too_late(&[on(false)], &file, &now).is_ok());
        assert!(too_late(&[on(true)], &file, &now).is_ok());
    }

    #[test]
    fn 触发器叫了_没启动完常驻进程就退出_下一个接着启动() {
        let dir = crate::files::tests::TempDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        // 每次是另一个常驻进程，读同一份文件
        let daemon = || {
            let workspaces = crate::workspaces::Workspaces::new(dir.0.join("workspaces.json"));
            let (terms, _) = crate::term::tests::fake_registry();
            Shared::with_dirs(terms, None, "1.0.0".into(), dir.0.clone(), workspaces)
        };
        let runs = |shared: &Arc<Shared>, count: usize| {
            let since = Instant::now();
            loop {
                let file = shared.tasks.get();
                // 推给客户端的不带
                assert!(file.owed.is_empty());
                if file.runs.len() == count {
                    return file.runs;
                }
                assert!(since.elapsed() < Duration::from_secs(10), "{:?}", file.runs);
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let shared = daemon();
        let mut task = sample("a", Schedule::Manual, Missed::Skip);
        task.repo = dir.0.to_string_lossy().into_owned();
        task.custom = true;
        task.launch = fr_core::task::custom_launch("kuai-test-program");
        task.on = Some(fr_core::tasks::On::default());
        let set = TaskOp::Set {
            task: Box::new(task),
            new: false,
        };
        shared.tasks.apply(&[set]).unwrap();
        // 正在换成新程序：记下，不启动；还没启动又叫的合成一次，停手时存下
        assert!(shared.terms.hold_opens(Duration::ZERO));
        shared.tasks.fire(&shared, &fired("b.txt", None));
        shared.tasks.fire(&shared, &fired("a.txt", None));
        shared.tasks.start_owed(&shared);
        assert!(shared.tasks.get().runs.is_empty());
        shared.tasks.halt();

        // 换过来的接着启动；命令还没输完它也退出了
        let second = daemon();
        second.tasks.start_owed(&second);
        second.tasks.start_owed(&second);
        let first = runs(&second, 1).remove(0);
        assert_eq!((first.outcome, first.pending), (Outcome::Started, true));
        assert_eq!(
            (first.trigger, first.cause.as_str()),
            (Trigger::Event, "a.txt")
        );

        // 再下一个：那次记成失败，另起一次
        let third = daemon();
        third.tasks.undelivered(&third);
        third.tasks.start_owed(&third);
        let kept = runs(&third, 2);
        assert_eq!(kept[1].outcome, Outcome::Failed);
        assert_eq!(
            (kept[0].outcome, kept[0].cause.as_str()),
            (Outcome::Started, "a.txt")
        );
        assert_ne!(kept[0].id, first.id);

        // 启动完了：不再记着。停用了的任务再叫不理
        third.tasks.settle(&kept[0].id);
        let last = daemon();
        assert!(last.tasks.file.locked().owed.is_empty());
        let off = TaskOp::Enable {
            id: "a".into(),
            enabled: false,
        };
        last.tasks.apply(&[off]).unwrap();
        last.tasks.fire(&last, &fired("c.txt", None));
        assert!(last.tasks.file.locked().owed.is_empty());
    }

    /// 触发器叫任务 `a`。
    fn fired(summary: &str, at: Option<u64>) -> TriggerFired {
        TriggerFired {
            key: "a".into(),
            summary: summary.into(),
            at,
        }
    }

    #[test]
    fn 触发器连着叫的_隔满了再启动一次_不丢() {
        let dir = crate::files::tests::TempDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let workspaces = crate::workspaces::Workspaces::new(dir.0.join("workspaces.json"));
        let (terms, _) = crate::term::tests::fake_registry();
        let shared = Shared::with_dirs(terms, None, "1.0.0".into(), dir.0.clone(), workspaces);
        let mut task = sample("a", Schedule::Manual, Missed::Skip);
        task.repo = dir.0.to_string_lossy().into_owned();
        task.custom = true;
        task.launch = fr_core::task::custom_launch("kuai-test-program");
        task.on = Some(fr_core::tasks::On::default());
        task.overlap = Overlap::Run;
        let set = TaskOp::Set {
            task: Box::new(task),
            new: false,
        };
        shared.tasks.apply(&[set]).unwrap();
        let wait = |what: &str, ok: &dyn Fn(&TaskFile) -> bool| {
            let since = Instant::now();
            while !ok(&shared.tasks.file.locked()) {
                assert!(since.elapsed() < Duration::from_secs(10), "{what}");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        shared.tasks.fire(&shared, &fired("a.txt", Some(1)));
        wait("头一次马上启动", &|file| file.runs.len() == 1);
        for name in ["b.txt", "c.txt"] {
            shared.tasks.fire(&shared, &fired(name, Some(2)));
        }
        {
            let mut file = shared.tasks.file.locked();
            assert_eq!(file.runs.len(), 1);
            // 头一次的命令还没输完，也记着
            let told: Vec<&str> = file.owed.iter().map(|one| one.summary.as_str()).collect();
            assert_eq!(told, ["a.txt", "c.txt"]);
            let owed = &mut file.owed[1];
            assert_eq!(owed.changed, 2);
            let left = owed.due - now_secs();
            assert!((3..=6).contains(&left), "{left}");
            // 到点了
            owed.due = 0;
        }
        shared.tasks.start_owed(&shared);
        wait("第二次", &|file| file.runs.len() == 2);
        assert_eq!(shared.tasks.get().runs[0].cause, "c.txt");
    }

    #[test]
    fn 改动落在任务自己运行期间的_不再叫它运行() {
        let dir = crate::files::tests::TempDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let workspaces = crate::workspaces::Workspaces::new(dir.0.join("workspaces.json"));
        let (terms, _) = crate::term::tests::fake_registry();
        let shared = Shared::with_dirs(terms, None, "1.0.0".into(), dir.0.clone(), workspaces);
        let mut task = sample("a", Schedule::Manual, Missed::Skip);
        task.repo = dir.0.to_string_lossy().into_owned();
        task.on = Some(fr_core::tasks::On::default());
        let set = |task: &Task| TaskOp::Set {
            task: Box::new(task.clone()),
            new: false,
        };
        shared.tasks.apply(&[set(&task)]).unwrap();
        let task = shared.tasks.task("a").unwrap();
        // 上一次从 1000 秒干到 1060 秒，运行后的步骤又做了 5 秒
        let step = fr_core::steps::StepRun {
            step: String::new(),
            name: String::new(),
            when: Default::default(),
            state: fr_core::steps::StepState::Ok,
            message: String::new(),
            url: String::new(),
            output: false,
            started: Some(1062),
            seconds: Some(5),
            exit: None,
        };
        let done = Run {
            id: "r1".into(),
            task: "a".into(),
            started: 1000,
            term: Some("gone".into()),
            ended: Some(2000),
            seconds: Some(60),
            ..Default::default()
        };
        shared.tasks.file.locked().runs = vec![done.clone()];
        let during = |changed: u64| shared.tasks.during(&shared, "a", changed);
        assert!(during(1_030_000) && during(1_062_000) && !during(1_062_001));
        assert!(!during(999_999) && !during(0));
        shared.tasks.file.locked().runs[0].steps = vec![step];
        assert!(during(1_069_000) && !during(1_069_001));
        // 跳过的那几次什么都没动过
        shared.tasks.file.locked().runs[0] = Run {
            outcome: Outcome::Skipped,
            term: None,
            seconds: None,
            ..done.clone()
        };
        assert!(!during(1_001_000));

        // 「跳过」的：不运行，写明原因；连着几次只留最近一条
        let start = |task: &Task, id: &str, changed: u64| {
            shared.tasks.file.locked().owed.push(tasks::Owed {
                run: id.into(),
                task: "a".into(),
                summary: id.into(),
                attempt: 0,
                due: 0,
                of: String::new(),
                changed,
            });
            let at = at(3, 0);
            (shared.tasks).start_run(&shared, task, at, Trigger::Event, None, id.into())
        };
        shared.tasks.file.locked().runs = vec![done.clone()];
        for id in ["r2", "r3"] {
            let run = start(&task, id, 1_030_000);
            assert_eq!(
                (run.outcome, run.reason.as_str(), run.cause.as_str()),
                (Outcome::Skipped, tr("改动发生在上一次运行期间"), id)
            );
        }
        let ids = || -> Vec<String> {
            (shared.tasks.file.locked().runs.iter())
                .map(|run| run.id.clone())
                .collect()
        };
        assert_eq!(ids(), ["r3", "r1"]);

        // 「同时运行」的照样运行，连着太多次才停
        let mut parallel = task.clone();
        parallel.overlap = Overlap::Run;
        shared.tasks.apply(&[set(&parallel)]).unwrap();
        let parallel = shared.tasks.task("a").unwrap();
        let echo = |at: usize| Run {
            id: format!("e{at}"),
            inside: true,
            ..done.clone()
        };
        let started = Run {
            outcome: Outcome::Started,
            ..done.clone()
        };
        let mut runs: Vec<Run> = (1..ECHOES).map(echo).collect();
        runs.push(started);
        shared.tasks.file.locked().runs = runs;
        assert_ne!(start(&parallel, "r4", 1_030_000).outcome, Outcome::Skipped);
        let run = start(&parallel, "r5", 1_030_000);
        assert_eq!(run.outcome, Outcome::Skipped);
        assert!(run.reason.contains("连续多次"), "{}", run.reason);
        // 别的改动照旧叫得动
        let run = start(&parallel, "r6", 9_030_000);
        assert!(run.outcome != Outcome::Skipped && !run.inside);
    }

    #[test]
    fn 重启后已经启动过的计划时刻不再登记() {
        use fr_core::schedule::Time;
        let file = file_of(vec![
            sample(
                "a",
                Schedule::Daily {
                    time: Time::new(9, 0),
                },
                Missed::CatchUp,
            ),
            sample(
                "b",
                Schedule::Daily {
                    time: Time::new(9, 0),
                },
                Missed::CatchUp,
            ),
        ]);
        // 9:00 到了，a 已经启动过（有运行记录），b 还没有
        let (due, _, _) = derive(&file, &span(at(8, 59), at(9, 0)), |task, at| {
            task == "a" && *at == self::at(9, 0)
        });
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].task, "b");
    }

    #[test]
    fn 夏令时和对时_游标的走法() {
        // 平时：从旧游标起，看完放到现在
        assert_eq!(start_from(at(1, 59), at(2, 0), false), at(1, 59));
        assert_eq!(advance(at(1, 59), at(2, 0)), at(2, 0));
        // 偏移变了（拨快 01:59 -> 03:00 或拨回 02:59 -> 02:00）：从现在的前一分钟起查，不当成停机
        assert_eq!(start_from(at(1, 59), at(3, 0), true), at(2, 59));
        assert_eq!(start_from(at(2, 59), at(2, 0), true), at(1, 59));
        // 对时往回拨了几分钟：游标不动，等追上；拨了很久的重新从现在算
        assert_eq!(advance(at(9, 0), at(8, 59)), at(9, 0));
        assert_eq!(advance(at(9, 0), at(8, 30)), at(8, 30));
    }

    #[test]
    fn 拨快的那一小时不补跑_夏令时当天的任务照常到点() {
        use fr_core::schedule::Time;
        let file = file_of(vec![
            sample(
                "skipped",
                Schedule::Daily {
                    time: Time::new(2, 30),
                },
                Missed::CatchUp,
            ),
            sample(
                "after",
                Schedule::Daily {
                    time: Time::new(3, 0),
                },
                Missed::CatchUp,
            ),
        ]);
        // 01:59 拨快到 03:00：从 02:59 查起，02:30 不存在不补，03:00 的照常运行
        let prev = start_from(at(1, 59), at(3, 0), true);
        let (due, _, _) = derive(&file, &span(prev, at(3, 0)), |_, _| false);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].task, "after");
        assert_eq!(due[0].trigger, Trigger::Scheduled);
    }

    /// 主机的钟从 `prev` 到 `now`，主机在 UTC。
    fn span(prev: Wall, now: Wall) -> Span {
        Span {
            prev,
            now,
            since: prev.minutes(),
            utc: now.minutes(),
            host: Zone::utc(),
        }
    }

    #[test]
    fn 自己带时区的任务照那边的钟到点_记主机的时刻() {
        use fr_core::schedule::Time;
        let nine = Schedule::Daily {
            time: Time::new(9, 0),
        };
        let sample = |id: &str, missed: Missed| Task {
            zone: "Asia/Shanghai".into(),
            ..sample(id, nine.clone(), missed)
        };
        let file = file_of(vec![
            sample("a", Missed::CatchUp),
            sample("b", Missed::Skip),
        ]);
        let west = Zone::named("America/Los_Angeles").unwrap();
        // 主机在洛杉矶，`now` 是 UTC 的几点
        let span = |since: Wall, now: Wall| Span {
            prev: west.wall_at(since.minutes() * 60),
            now: west.wall_at(now.minutes() * 60),
            since: since.minutes(),
            utc: now.minutes(),
            host: west.clone(),
        };
        let none = |_: &str, _: &Wall| false;
        // 上海 9:00 是 UTC 1:00、洛杉矶前一天 17:00
        let (due, skipped, _) = derive(&file, &span(at(0, 59), at(1, 0)), none);
        let got: Vec<(&str, Wall)> = due.iter().map(|job| (job.task.as_str(), job.at)).collect();
        let host = Wall::new(2026, 11, 27, 17, 0);
        assert_eq!(got, [("a", host), ("b", host)]);
        assert!(skipped.is_empty());
        let (due, ..) = derive(&file, &span(at(16, 59), at(17, 0)), none);
        assert!(due.is_empty());
        // 停了一阵：补运行、记跳过，也是主机的时刻
        let (due, skipped, _) = derive(&file, &span(at(0, 0), at(5, 0)), none);
        assert_eq!(
            (due.len(), due[0].at, due[0].trigger),
            (1, host, Trigger::CatchUp)
        );
        assert_eq!((skipped.len(), skipped[0].at), (1, host));
        // 主机的钟拨快了一小时（3 月 14 日 UTC 10:00）：和它没关系，到点照常
        let day = |hour, minute| Wall::new(2027, 3, 15, hour, minute);
        let (due, ..) = derive(&file, &span(day(0, 59), day(1, 0)), none);
        assert_eq!(due[0].at, Wall::new(2027, 3, 14, 18, 0));
    }

    #[test]
    fn 旧版存的游标没有另一个_照主机的时区换算_改期算上时区() {
        let dir = crate::files::tests::TempDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let shared = daemon(&dir.0);
        let now = clock::now();
        let hourly = |zone: &str| Task {
            zone: zone.into(),
            ..sample("a", Schedule::Hourly, Missed::Skip)
        };
        let set = TaskOp::Set {
            task: Box::new(hourly("Asia/Tokyo")),
            new: true,
        };
        let file = shared.tasks.apply(&[set]).unwrap();
        let utc = utc_minute(&now);
        assert!((utc..utc + 2).contains(&file.checked_utc.unwrap()));
        shared.tasks.file.locked().checked_utc = None;
        shared.tasks.tick(&shared);
        let file = shared.tasks.get();
        assert!((utc..utc + 3).contains(&file.checked_utc.unwrap()));
        // 时区写错的不收
        let bad = TaskOp::Set {
            task: Box::new(hourly("Mars/Base")),
            new: false,
        };
        assert!(shared.tasks.apply(&[bad]).is_err());
        let once = |zone: &str| Task {
            zone: zone.into(),
            ..sample("b", once_at(9), Missed::Skip)
        };
        assert!(!same_time(&once(""), &once("Asia/Tokyo")));
        let done = Task {
            enabled: false,
            ..once("")
        };
        assert!(done.enabled_after(&once_at(9), "Asia/Tokyo"));
        assert!(!done.enabled_after(&once_at(9), ""));
    }

    /// 临时目录里建一个有一个提交的仓库，返回（仓库, 起点提交）。
    fn repo(name: &str) -> (PathBuf, String) {
        let dir = std::env::temp_dir().join(format!("kuaid-tasks-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |dir: &Path, args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        git(&dir, &["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("a.txt"), "1").unwrap();
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-q", "-m", "init"]);
        let sha = git(&dir, &["rev-parse", "HEAD"]);
        (dir, sha)
    }

    fn git_in(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn 数改动_读不出来报错_提交过的不算没改动() {
        let (repo, base) = repo("count");
        let wt = repo.with_extension("wt");
        git_in(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "task",
                wt.to_str().unwrap(),
                &base,
            ],
        );
        // 干净的：0
        assert_eq!(
            count_changes(&repo, &wt, Some(&base), Some("task")).unwrap(),
            0
        );
        // 提交了又还原：文件净差异是 0，提交数不是 0，不能删
        std::fs::write(wt.join("a.txt"), "2").unwrap();
        git_in(&wt, &["commit", "-q", "-am", "change"]);
        git_in(&wt, &["revert", "--no-edit", "HEAD"]);
        assert!(count_changes(&repo, &wt, Some(&base), Some("task")).unwrap() >= 2);
        // 工作树切回起点的游离 HEAD：分支上的提交还在，照样要留
        git_in(&wt, &["checkout", "-q", "--detach", &base]);
        assert!(count_changes(&repo, &wt, Some(&base), Some("task")).unwrap() >= 2);
        // 没记起点、仓库不对：报错，不当成 0
        assert!(count_changes(&repo, &wt, None, Some("task")).is_err());
        let moved = repo.with_extension("gone");
        assert!(count_changes(&moved, &wt, Some(&base), Some("task")).is_err());
        // 没提交的新文件
        let _ = std::fs::remove_dir_all(&wt);
        git_in(&repo, &["worktree", "prune"]);
        git_in(&repo, &["branch", "-D", "task"]);
        git_in(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "task2",
                wt.to_str().unwrap(),
                &base,
            ],
        );
        std::fs::write(wt.join("new.txt"), "x").unwrap();
        assert_eq!(
            count_changes(&repo, &wt, Some(&base), Some("task2")).unwrap(),
            1
        );
        let _ = std::fs::remove_dir_all(&repo);
        let _ = std::fs::remove_dir_all(&wt);
    }

    #[test]
    fn 删工作树_有改动或git不认得时不删_干净的才删() {
        let (repo, base) = repo("remove");
        let wt = repo.with_extension("wt");
        git_in(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "task",
                wt.to_str().unwrap(),
                &base,
            ],
        );
        let path = wt.to_string_lossy().into_owned();
        let guard = crate::worktree::guard(&path);
        // 有没跟踪的文件：git 拒绝，目录和分支都在
        std::fs::write(wt.join("keep.txt"), "x").unwrap();
        assert!(!try_remove_worktree(
            &repo,
            &path,
            Some("task"),
            Some(&base),
            guard.as_ref(),
            true
        ));
        assert!(wt.join("keep.txt").exists());
        // 仓库指错了（git 出错）：不退到直接删目录
        let wrong = repo.with_extension("nope");
        assert!(!try_remove_worktree(
            &wrong,
            &path,
            Some("task"),
            Some(&base),
            guard.as_ref(),
            true
        ));
        assert!(wt.join("keep.txt").exists());
        // 清掉文件：删，分支也删
        std::fs::remove_file(wt.join("keep.txt")).unwrap();
        assert!(try_remove_worktree(
            &repo,
            &path,
            Some("task"),
            Some(&base),
            guard.as_ref(),
            true
        ));
        assert!(!wt.exists());
        let branches = std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["branch", "--list", "task"])
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&branches.stdout).trim().is_empty());
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn git删到一半的工作树_剩下的目录自己删() {
        let (repo, base) = repo("leftover");
        let wt = repo.with_extension("wt");
        git_in(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "task",
                wt.to_str().unwrap(),
                &base,
            ],
        );
        let path = wt.to_string_lossy().into_owned();
        let guard = crate::worktree::guard(&path);
        let admin = std::process::Command::new("git")
            .arg("-C")
            .arg(&wt)
            .args(["rev-parse", "--absolute-git-dir"])
            .output()
            .unwrap();
        let admin = PathBuf::from(String::from_utf8_lossy(&admin.stdout).trim());
        assert!(admin.is_dir(), "{}", admin.display());
        // 只是 `.git` 没了、git 还记着它：不删
        std::fs::remove_file(wt.join(".git")).unwrap();
        assert!(!try_remove_worktree(
            &repo,
            &path,
            Some("task"),
            Some(&base),
            guard.as_ref(),
            true
        ));
        assert!(wt.join("a.txt").exists());
        // git 删到一半（注销了、目录被占着没删完）：剩下的删掉，分支也删
        std::fs::remove_dir_all(&admin).unwrap();
        assert!(try_remove_worktree(
            &repo,
            &path,
            Some("task"),
            Some(&base),
            guard.as_ref(),
            true
        ));
        assert!(!wt.exists());
        let branches = std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["branch", "--list", "task"])
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&branches.stdout).trim().is_empty());
        let _ = std::fs::remove_dir_all(&repo);
    }

    /// Windows 上目录是别的进程的当前目录时删不掉：git 照样注销工作树，进程退出后接着删完。
    #[cfg(windows)]
    #[test]
    fn 目录被占着_git删到一半_进程退出后删完() {
        let (repo, base) = repo("busy");
        let wt = repo.with_extension("wt");
        git_in(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "task",
                wt.to_str().unwrap(),
                &base,
            ],
        );
        let path = wt.to_string_lossy().into_owned();
        let guard = crate::worktree::guard(&path);
        let mut busy = std::process::Command::new("ping")
            .args(["-n", "60", "127.0.0.1"])
            .current_dir(&wt)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        assert!(!try_remove_worktree(
            &repo,
            &path,
            Some("task"),
            Some(&base),
            guard.as_ref(),
            false
        ));
        assert!(wt.exists());
        busy.kill().unwrap();
        busy.wait().unwrap();
        let removed = (0..50).any(|_| {
            std::thread::sleep(Duration::from_millis(100));
            try_remove_worktree(
                &repo,
                &path,
                Some("task"),
                Some(&base),
                guard.as_ref(),
                false,
            )
        });
        assert!(removed && !wt.exists());
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn 分支上有提交_删工作树时分支留着() {
        let (repo, base) = repo("branch");
        let wt = repo.with_extension("wt");
        git_in(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "task",
                wt.to_str().unwrap(),
                &base,
            ],
        );
        std::fs::write(wt.join("a.txt"), "2").unwrap();
        git_in(&wt, &["commit", "-q", "-am", "work"]);
        let path = wt.to_string_lossy().into_owned();
        let guard = crate::worktree::guard(&path);
        // 直接问删：工作树干净能删，但分支上有提交，分支必须留着
        assert!(try_remove_worktree(
            &repo,
            &path,
            Some("task"),
            Some(&base),
            guard.as_ref(),
            true
        ));
        let branches = std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["branch", "--list", "task"])
            .output()
            .unwrap();
        assert!(!String::from_utf8_lossy(&branches.stdout).trim().is_empty());
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn 收尾时新出现的被忽略文件算改动_缓存目录里的不算() {
        let (repo, _) = repo("ignored");
        std::fs::write(
            repo.join(".gitignore"),
            "out/\ntarget/\nnode_modules/\n.env\n",
        )
        .unwrap();
        git_in(&repo, &["add", ".gitignore"]);
        git_in(&repo, &["commit", "-q", "-m", "ignore"]);
        let base = String::from_utf8_lossy(
            &std::process::Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(["rev-parse", "HEAD"])
                .output()
                .unwrap()
                .stdout,
        )
        .trim()
        .to_string();
        let wt = repo.with_extension("wt");
        let wt_path = wt.to_str().unwrap();
        git_in(
            &repo,
            &["worktree", "add", "-q", "-b", "task", wt_path, &base],
        );
        let count = || cleanup_changes(&repo, &wt, Some(&base), Some("task")).unwrap();
        assert_eq!(count(), (0, 0));
        // 编译产物、依赖目录（哪一层都算）不算
        std::fs::create_dir_all(wt.join("target/debug")).unwrap();
        std::fs::write(wt.join("target/debug/app"), "x").unwrap();
        std::fs::create_dir_all(wt.join("web/node_modules/pkg")).unwrap();
        std::fs::write(wt.join("web/node_modules/pkg/i.js"), "x").unwrap();
        assert_eq!(count(), (0, 0));
        // AI 写进被忽略目录的报告、.env：算改动，留着
        std::fs::create_dir_all(wt.join("out")).unwrap();
        std::fs::write(wt.join("out/report.md"), "x").unwrap();
        std::fs::write(wt.join(".env"), "KEY=1").unwrap();
        assert_eq!(count(), (2, 2));
        // 有普通改动的照旧只数改动
        std::fs::write(wt.join("a.txt"), "2").unwrap();
        assert_eq!(count(), (1, 0));
        let _ = std::fs::remove_dir_all(&repo);
        let _ = std::fs::remove_dir_all(&wt);
    }

    #[test]
    fn git删到一半后同一路径换成了别的目录_不删() {
        let (repo, base) = repo("replaced");
        let wt = repo.with_extension("wt");
        let wt_path = wt.to_str().unwrap();
        git_in(
            &repo,
            &["worktree", "add", "-q", "-b", "task", wt_path, &base],
        );
        let path = wt.to_string_lossy().into_owned();
        let guard = crate::worktree::guard(&path);
        // 原来的工作树已经注销、删掉，同一路径上新建了别的目录
        let admin = std::process::Command::new("git")
            .arg("-C")
            .arg(&wt)
            .args(["rev-parse", "--absolute-git-dir"])
            .output()
            .unwrap();
        let admin = PathBuf::from(String::from_utf8_lossy(&admin.stdout).trim());
        std::fs::remove_dir_all(&wt).unwrap();
        std::fs::remove_dir_all(&admin).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join("别人的.txt"), "x").unwrap();
        assert!(!try_remove_worktree(
            &repo,
            &path,
            Some("task"),
            Some(&base),
            guard.as_ref(),
            true
        ));
        assert!(wt.join("别人的.txt").exists());
        // 没记下删之前的目录：也不自己删
        assert!(!try_remove_worktree(
            &repo,
            &path,
            Some("task"),
            Some(&base),
            None,
            true
        ));
        assert!(wt.join("别人的.txt").exists());
        let _ = std::fs::remove_dir_all(&repo);
        let _ = std::fs::remove_dir_all(&wt);
    }

    #[test]
    fn 记成已删除_目录却还在的_启动时改回保留() {
        let dir = std::env::temp_dir().join(format!("kuaid-kept-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut file = TaskFile::default();
        let left = file.add_run(Run {
            task: "a".into(),
            ended: Some(1),
            worktree: Some(dir.to_string_lossy().into_owned()),
            changes: Some(0),
            ..Default::default()
        });
        let gone = file.add_run(Run {
            task: "a".into(),
            ended: Some(1),
            worktree: Some(dir.join("没了").to_string_lossy().into_owned()),
            changes: Some(0),
            ..Default::default()
        });
        kept_leftovers(&mut file);
        let run = |id: &str| file.runs.iter().find(|run| run.id == id).unwrap().clone();
        assert_eq!(run(&left).changes, None);
        assert_eq!(run(&left).reason, tr(KEPT_FAILED));
        assert_eq!(run(&gone).changes, Some(0));
        // 说明不重复加
        let mut again = run(&left);
        add_reason(&mut again, tr(KEPT_FAILED));
        assert_eq!(again.reason, tr(KEPT_FAILED));
        // 接着写的，前一句末尾的句号去掉
        again.reason = "没有配置。可能需要确认。".into();
        for _ in 0..2 {
            add_reason(&mut again, "可能需要确认");
            add_reason(&mut again, "没有配置。可能需要确认。");
        }
        assert_eq!(again.reason, "没有配置。可能需要确认；可能需要确认");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 清理按启动时记的仓库_旧记录对不上就不动() {
        let mut task = sample("a", Schedule::Manual, Missed::Skip);
        task.repo = "/srv/b".into();
        // 新记录：只认记下的仓库，任务改成 /srv/b 也不跟着
        let run = Run {
            worktree: Some("/srv/a.worktrees/x".into()),
            branch: Some("x".into()),
            repo: "/srv/a".into(),
            command: "claude".into(),
            ..Default::default()
        };
        assert_eq!(cleanup_target(&run, Some(&task)).unwrap().repo, "/srv/a");
        // 旧记录：任务的仓库和工作树位置对得上才认
        let old = Run {
            worktree: Some(fr_core::worktree::default_path("/srv/b", "x")),
            branch: Some("x".into()),
            ..Default::default()
        };
        assert_eq!(cleanup_target(&old, Some(&task)).unwrap().repo, "/srv/b");
        let moved = Run {
            worktree: Some("/srv/a.worktrees/x".into()),
            branch: Some("x".into()),
            ..Default::default()
        };
        assert!(cleanup_target(&moved, Some(&task)).is_none());
        assert!(cleanup_target(&moved, None).is_none());
    }
}
