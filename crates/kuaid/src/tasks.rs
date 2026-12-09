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
//! - 闲置结束：交互的 AI 程序回答完不退出，没人在看、闲置 [`IDLE`]、下面没有命令在跑（后台任务）
//!   以后结束它（见 [`idle_out`]），同样存下最后的画面。结束时都记下认出的 AI 程序和它的会话号（归档那边认的），「继续对话」用。
//! - 转为普通会话（`TaskOp::Detach`）：运行记成结束，会话不动。上面这几样都只管没结束的
//!   运行，转过去的会话就不再算任务的：不算进「保留会话」、不跟着、结束它时不存画面也不删工作树。

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use fr_core::events::Topic;
use fr_core::i18n::tr;
use fr_core::schedule::{Schedule, Wall};
use fr_core::task::{self, ArgStyle, PROMPT_ENV, PromptVia, Shell, TASK_ENV, TERM_KEY_SEPARATOR};
use fr_core::tasks::{
    self, Missed, Outcome, Overlap, Run, Task, TaskFile, TaskOp, Trigger, TrustAsk, TrustState,
    WorktreeBase,
};
use fr_core::tf;

use crate::clock;
use crate::conn::Shared;
use crate::events::{Events, Item, Now};
use crate::out::Outbox;
use crate::term::screen::is_reply;
use crate::term::{Glance, Session, Size, session_key};
use crate::trust::Granted;

/// 隔这么久看一次时间（`FR_KUAID_TASK_TICK` 毫秒可以改，测试用）
const TICK: Duration = Duration::from_secs(5);
/// 两次看时间隔的分钟数不超过这个，算一直在运行（中间的每一分钟都照常运行）；超过了算错过了
const GAP: i64 = 3;
/// 时钟往回拨不超过这么多分钟，算对时：游标不动，等时间追上，免得刚运行过的又运行一次
const BACKWARD: i64 = 10;
/// 同时最多几个线程在启动任务（建工作树、开终端）
const MAX_STARTS: usize = 3;
/// 新建工作树前 `git fetch` 最多等多久
const FETCH_WAIT: Duration = Duration::from_secs(120);
/// 新开的终端多大（有客户端接上时会改成它的大小）
const SIZE: (u16, u16) = (120, 36);
/// 等提示符最多等多久，到了照样输入（tty 会把先打的字留给 shell）
const PROMPT_WAIT: Duration = Duration::from_secs(8);
/// 屏幕上的字这么久没变、光标不在行首，算提示符出来了
const PROMPT_QUIET: Duration = Duration::from_millis(300);
/// 要粘贴提示词的：程序启动后屏幕这么久没变再粘贴
const PASTE_QUIET: Duration = Duration::from_secs(3);
/// 刚开的会话这么久之内算「仍在运行」（命令还没敲完、程序还没起来）
const LAUNCHING: Duration = Duration::from_secs(20);
/// 刚开的会话还没输出过（AI 助手还没干过活）时，这么久之内也算「仍在运行」
const STARTING: Duration = Duration::from_secs(120);
/// 交互的 AI 助手这么久以内干过活才算「仍在运行」，和客户端终端列表的「运行中」一样长
/// （`term_board::QUIET`）。干活时转圈、计时每秒都在变
const WORKING: Duration = Duration::from_secs(10);
/// 交互的 AI 程序回答完、没人在看，闲置这么久就结束它（`FR_KUAID_TASK_IDLE` 毫秒可以改，测试用）
const IDLE: Duration = Duration::from_secs(10 * 60);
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

/// 到期、等着启动的一次运行。
struct Job {
    task: String,
    at: Wall,
    trigger: Trigger,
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
    cursor: Option<Wall>,
}

pub struct Tasks {
    path: PathBuf,
    /// 结束的会话最后的画面放在这里，一次运行一个文件
    screens: PathBuf,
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
    queue: Mutex<Queue>,
    hold: Mutex<Hold>,
    /// 「上一次仍在运行」就跳过的任务，正在检查、启动中的：检查和登记之间没有空隙
    starting: Mutex<HashSet<String>>,
    /// 在等代理的运行（[`Outcome::Waiting`]，编号 `w…`）：不存盘，推给订阅的、`task.get` 时放在
    /// 运行记录的最前面。只在持着 `file` 的锁时动它
    waiting: Mutex<Vec<Run>>,
    /// 点了取消（`task.cancel`）、还没停下的等代理的运行
    cancelled: Mutex<HashSet<String>>,
    next_wait: std::sync::atomic::AtomicU64,
    /// 闲置多久结束（[`IDLE`]）
    idle: Duration,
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
        let file = tasks::load(&path);
        Tasks {
            screens: path.with_file_name("task-screens"),
            path,
            file: Mutex::new(file),
            events: OnceLock::new(),
            held: Mutex::default(),
            offset: Mutex::default(),
            first: AtomicBool::new(true),
            queue: Mutex::default(),
            hold: Mutex::default(),
            starting: Mutex::default(),
            waiting: Mutex::default(),
            cancelled: Mutex::default(),
            next_wait: Default::default(),
            idle: std::env::var("FR_KUAID_TASK_IDLE")
                .ok()
                .and_then(|ms| ms.parse().ok())
                .map_or(IDLE, Duration::from_millis),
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
        let mut held = self.held.lock().unwrap();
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
        let file = self.file.lock().unwrap();
        pushed(&file, &self.waiting.lock().unwrap())
    }

    /// 有没有启用的、会按时运行的任务：有就不空闲退出。
    pub fn has_scheduled(&self) -> bool {
        self.file.lock().unwrap().has_scheduled()
    }

    /// 启用的、按时运行的任务有几个；任务开出来、还没结束的终端有几个。
    pub fn counts(&self) -> (usize, usize) {
        let file = self.file.lock().unwrap();
        let scheduled = file
            .tasks
            .iter()
            .filter(|task| task.enabled && !matches!(task.schedule, Schedule::Manual))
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
        let file = self.file.lock().unwrap();
        let now = Now::Items(items(&file, &self.waiting.lock().unwrap()));
        events.join(conn, id, out, Topic::Tasks, now, since);
    }

    /// 执行一串改动，存盘，推给订阅的。
    pub fn apply(&self, ops: &[TaskOp]) -> Result<TaskFile> {
        let mut file = self.file.lock().unwrap();
        let mut next = file.clone();
        let changed = next.apply(ops)?;
        if changed {
            // 第一次有任务：从现在算起，之前的不算错过
            if next.checked.is_none() {
                next.checked = Some(clock::now().wall);
            }
            self.save(&next)?;
            *file = next;
            self.notify(&file);
            self.prune_screens(&file);
        }
        Ok(pushed(&file, &self.waiting.lock().unwrap()))
    }

    /// 存盘。到期的还没启动完时，游标停在登记之前（见 [`Hold`]）。
    fn save(&self, file: &TaskFile) -> Result<()> {
        let held = self.hold.lock().unwrap_or_else(|e| e.into_inner()).cursor;
        match held {
            Some(cursor) if file.checked.is_some_and(|checked| checked > cursor) => {
                let mut copy = file.clone();
                copy.checked = Some(cursor);
                tasks::save(&self.path, &copy)
            }
            _ => tasks::save(&self.path, file),
        }
    }

    /// 改了内存里的这一份以后：存盘、推给订阅的。存不了盘记日志，内存里的照用。
    fn commit(&self, file: &TaskFile) {
        if let Err(err) = self.save(file) {
            crate::daemon::log(&format!("无法保存定时任务：{err:#}"));
        }
        self.notify(file);
    }

    /// 推给订阅的。持着 `file` 的锁调用：推出去的先后和改的先后一致。
    fn notify(&self, file: &TaskFile) {
        if let Some(events) = self.events.get() {
            let now = Now::Items(items(file, &self.waiting.lock().unwrap()));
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

    /// 删掉运行记录里已经没有了的画面。
    fn prune_screens(&self, file: &TaskFile) {
        let Ok(entries) = std::fs::read_dir(&self.screens) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let run = name.trim_end_matches(".bin");
            if !file.runs.iter().any(|r| r.id == run && r.screen) {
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
            crate::daemon::log(&format!("无法启动定时任务的线程：{err}"));
        }
    }

    /// `task.run`：立即运行一次。
    pub fn run_now(&self, shared: &Arc<Shared>, id: &str) -> Result<Run> {
        let task = self
            .file
            .lock()
            .unwrap()
            .task(id)
            .cloned()
            .with_context(|| tf!("任务 {id} 不存在", id))?;
        // 设了代理、还没就绪：先回「等待代理就绪」，在后台等（最多 10 分钟）再照常启动、记录
        if let Some(proxy) = crate::proxy::blocked() {
            let at = clock::now().wall;
            let waiting = Run {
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
            let shared = shared.clone();
            std::thread::spawn(move || {
                shared.tasks.start_run(&shared, &task, at, Trigger::Manual);
            });
            return Ok(waiting);
        }
        Ok(self.start_run(shared, &task, clock::now().wall, Trigger::Manual))
    }

    /// 看一次时间：登记到点的，跟着在运行的。
    fn tick(&self, shared: &Arc<Shared>) {
        // 先跟着已有的运行：kuaid 重启后旧记录先结清，再开新的会话
        self.follow(shared);
        let current = clock::now();
        let (now, offset) = (current.wall, current.clock.offset);
        // 刚启动的第一次：上次中途退出的，已经启动过的不再启动
        let startup = self.first.swap(false, Ordering::SeqCst);
        let shifted = self
            .offset
            .lock()
            .unwrap()
            .replace(offset)
            .is_some_and(|old| old != offset);
        let mut file = self.file.lock().unwrap();
        let before = file.checked;
        let mut changed = false;
        let mut jobs: Vec<Job> = Vec::new();
        if let Some(checked) = before {
            // 时区偏移变了（夏令时）：墙上的钟跳了，不当成停机或回拨，也不补跑拨快时不存在的时刻；
            // 从这一分钟起算
            let prev = start_from(checked, now, shifted);
            if now > prev {
                let (due, skipped, spent) = derive(&file, prev, now, |task, at| {
                    startup
                        && file.runs.iter().any(|run| {
                            run.task == task && run.at == *at && run.trigger != Trigger::Manual
                        })
                });
                jobs = due;
                for run in skipped {
                    file.add_run(run);
                    changed = true;
                }
                // 错过以后选了跳过的一次性任务：这一次的计划用掉了，停用
                for id in spent {
                    if let Some(task) = file.task_mut(&id) {
                        task.enabled = false;
                        changed = true;
                    }
                }
            }
            let next = advance(checked, now);
            if next != checked || prev != checked {
                file.checked = Some(next);
                changed |= !file.tasks.is_empty();
            }
        } else {
            file.checked = Some(now);
        }
        if !jobs.is_empty() {
            let mut hold = self.hold.lock().unwrap();
            if hold.inflight == 0 {
                hold.cursor = before;
            }
            hold.inflight += jobs.len();
        }
        if changed {
            self.commit(&file);
        }
        drop(file);
        if !jobs.is_empty() {
            self.dispatch(shared, jobs);
        }
    }

    /// 到期的交给工作线程启动（最多 [`MAX_STARTS`] 个线程），调度线程不等。
    fn dispatch(&self, shared: &Arc<Shared>, jobs: Vec<Job>) {
        let spawn = {
            let mut queue = self.queue.lock().unwrap();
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
                crate::daemon::log(&format!("无法启动定时任务的工作线程：{err}"));
                Tasks::drain(shared);
            }
        }
    }

    /// 工作线程：一条一条取到期的运行启动，取空了退出。
    fn drain(shared: &Arc<Shared>) {
        let tasks = &shared.tasks;
        loop {
            let job = {
                let mut queue = tasks.queue.lock().unwrap();
                match queue.jobs.pop_front() {
                    Some(job) => job,
                    None => {
                        queue.workers -= 1;
                        return;
                    }
                }
            };
            let _finish = Finish(tasks);
            // 等的时候任务可能被删了、停用了：启动前按现在的任务来
            let task = {
                let file = tasks.file.lock().unwrap();
                file.task(&job.task).filter(|task| task.enabled).cloned()
            };
            if let Some(task) = task {
                tasks.start_run(shared, &task, job.at, job.trigger);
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
            let file = self.file.lock().unwrap();
            self.commit(&file);
        }
    }

    /// 运行一次：开终端、输入命令，记一条运行记录（跳过、失败的也记）。
    fn start_run(&self, shared: &Arc<Shared>, task: &Task, at: Wall, trigger: Trigger) -> Run {
        let mut run = Run {
            task: task.id.clone(),
            at,
            started: now_secs(),
            trigger,
            ..Default::default()
        };
        // 检查「上一次仍在运行」和登记这一次之间占着位，同时来的两次不会都通过。仅一次的到点运行
        // 不看：跳过就再也不运行，开着的只会是手动试运行的
        let only_chance =
            trigger != Trigger::Manual && matches!(task.schedule, Schedule::Once { .. });
        let _slot = match task.overlap {
            Overlap::Skip if !only_chance => match self.reserve(shared, task) {
                Some(slot) => Some(slot),
                None => {
                    run.outcome = Outcome::Skipped;
                    run.reason = tr("上一次仍在运行").to_string();
                    return self.record(shared, task, run);
                }
            },
            _ => None,
        };
        // 设了代理、还没就绪：先等它，再建工作树、开终端（等的时候占着上面的位，算「仍在运行」）
        if let Some((outcome, reason)) = self.wait_proxy(task, &run) {
            run.outcome = outcome;
            run.reason = reason;
            return self.record(shared, task, run);
        }
        match self.launch(shared, task, &at, &mut run) {
            Ok(()) => {}
            Err(err) => {
                run.outcome = Outcome::Failed;
                run.reason = format!("{err:#}");
                crate::daemon::log(&format!("定时任务「{}」运行失败：{err:#}", task.name));
            }
        }
        self.record(shared, task, run)
    }

    /// 启动前等代理就绪（最多 [`crate::proxy::background_limit`]）：等的时候这次运行以
    /// [`Outcome::Waiting`] 推给订阅的（不存盘）。就绪了是 None；取消了、超时了是要记的结果和原因。
    fn wait_proxy(&self, task: &Task, run: &Run) -> Option<(Outcome, String)> {
        let id = format!("w{}", self.next_wait.fetch_add(1, Ordering::SeqCst) + 1);
        let waited = crate::proxy::wait_ready(
            &run_name(task),
            Some(crate::proxy::background_limit()),
            || self.cancelled.lock().unwrap().contains(&id),
            |wait| {
                let file = self.file.lock().unwrap();
                {
                    let mut waiting = self.waiting.lock().unwrap();
                    waiting.retain(|shown| shown.id != id);
                    if let Some(wait) = wait {
                        let shown = Run {
                            id: id.clone(),
                            outcome: Outcome::Waiting,
                            wait: Some(wait),
                            ..run.clone()
                        };
                        waiting.insert(0, shown);
                    }
                }
                self.notify(&file);
            },
        );
        self.cancelled.lock().unwrap().remove(&id);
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

    /// `task.cancel`：在等代理的那次运行不再等，记成「已跳过」。
    pub fn cancel(&self, run: &str) -> Result<()> {
        let waiting = self
            .waiting
            .lock()
            .unwrap()
            .iter()
            .any(|shown| shown.id == run);
        if !waiting {
            bail!(fr_core::protocol::ApiError::not_found(tr(
                "该运行未在等待代理"
            )));
        }
        self.cancelled.lock().unwrap().insert(run.to_string());
        Ok(())
    }

    /// 占位：这个任务已经有一次在启动、或者上一次仍在运行时没有。
    fn reserve(&self, shared: &Shared, task: &Task) -> Option<Slot<'_>> {
        let mut starting = self.starting.lock().unwrap();
        if starting.contains(&task.id) || self.still_running(shared, task) {
            return None;
        }
        starting.insert(task.id.clone());
        Some(Slot {
            tasks: self,
            id: task.id.clone(),
        })
    }

    /// 新建工作树（需要的话）、替程序信任运行的目录（需要的话）、开终端、等提示符输入命令。失败时
    /// 建了的工作树删掉。没选仓库的在任务目录里运行，没有就新建。
    fn launch(&self, shared: &Arc<Shared>, task: &Task, at: &Wall, run: &mut Run) -> Result<()> {
        let repo = Path::new(&task.repo);
        // 终端会话按这个目录起名（`目录␟序号`）
        let mut cwd = match task.in_task_dir() {
            true => {
                let dir = run_dir("", &task.dir)?;
                let ran = self.file.lock().unwrap().runs_of(&task.id).next().is_some();
                claim_dir(&dir, &task.id, ran)?;
                crate::dirs::shown(&dir.to_string_lossy())
            }
            false if !repo.is_dir() => {
                bail!("{}", tf!("仓库不存在：{path}", path = task.repo.as_str()))
            }
            false => task.repo.clone(),
        };
        let key_base = cwd.clone();
        if let Some(base) = task.worktree.filter(|_| !task.in_task_dir()) {
            let made = make_worktree(task, at, base)?;
            cwd = made.path.clone();
            run.worktree = Some(made.path);
            run.branch = Some(made.branch);
            run.base = Some(made.base);
            // 之后清理只认这几样，任务改了也不跟着变
            run.repo = task.repo.clone();
            run.command = task.program_command().to_string();
        }
        // 任务目录是 Kuai 建的，一律信任
        if (task.trust || task.in_task_dir())
            && let Some(note) = ensure_trust(task, &cwd, run)
        {
            run.reason = note;
        }
        // 取序号和开终端放在一起：两个任务同时开，不会挑到同一个序号
        static OPEN: Mutex<()> = Mutex::new(());
        let opened = {
            let _open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
            // 从 2 起：1.5 里第 1 个是仓库页自己开的
            let key = free_key(&shared.terms.keys(), &key_base, 2);
            let env = vec![
                (PROMPT_ENV.to_string(), task.prompt.clone()),
                (TASK_ENV.to_string(), task.id.clone()),
            ];
            let size = Size::new(SIZE.0, SIZE.1);
            // 会话叫任务的名字，图标照它的预设
            let start = fr_core::protocol::SessionStart {
                name: task.name.clone(),
                command: task.program_command().to_string(),
                icon: task.preset.icon.clone(),
                hue: task.preset.hue,
            };
            shared
                .terms
                .open_detached(&key, &cwd, size, env, task.shell.clone(), Some(start))
        };
        let session = match opened {
            Ok(session) => session,
            Err(err) => {
                if let Some(path) = &run.worktree {
                    remove_worktree(repo, path, run.branch.as_deref(), run.base.as_deref());
                    if run.trusted {
                        untrust(&run.command, run.trust_file.as_deref(), path);
                    }
                    run.worktree = None;
                    run.branch = None;
                    run.base = None;
                    run.trusted = false;
                    run.trust_file = None;
                }
                return Err(err);
            }
        };
        run.term = Some(session.id.clone());
        run.term_at = session.created_at();
        let shell = shell_kind(&task.shell);
        let launch = crate::proxy::adjust(&task.launch);
        let line = launch.typed_line(shell);
        let paste = (launch.prompt_via(shell) == PromptVia::Paste).then(|| task.prompt.clone());
        let weak = Arc::downgrade(shared);
        let (term, term_at) = (session.id.clone(), session.created_at());
        std::thread::spawn(move || {
            if let Some(reason) = type_when_ready(session, line, paste)
                && let Some(shared) = Weak::upgrade(&weak)
            {
                shared.tasks.note(&term, term_at, reason);
            }
        });
        Ok(())
    }

    /// 在这次运行（还没结束的，按终端编号和开出来的时刻找）的记录里补一句说明。
    fn note(&self, term: &str, term_at: u64, reason: &'static str) {
        let mut file = self.file.lock().unwrap();
        let Some(run) = file
            .runs
            .iter_mut()
            .find(|run| run.term.as_deref() == Some(term) && run.term_at == term_at)
        else {
            return;
        };
        if !run.reason.is_empty() {
            run.reason.push('；');
        }
        run.reason.push_str(tr(reason).as_ref());
        self.commit(&file);
    }

    /// 这个任务有没有一次还在运行（开着的运行里有一次 [`running`]）。
    fn still_running(&self, shared: &Shared, task: &Task) -> bool {
        let stays = stays(task);
        let file = self.file.lock().unwrap();
        let open: Vec<Run> = file
            .runs_of(&task.id)
            .filter(|run| run.outcome == Outcome::Started && run.ended.is_none())
            .cloned()
            .collect();
        open.iter().any(|run| {
            let Some(session) = self.session_of(shared, run) else {
                return false;
            };
            let age = now_secs().saturating_sub(run.started);
            running(stays, &session.glance(), age, || session.busy())
        })
    }

    /// 记下一次运行；正式的一次性触发用掉计划，任务停用（点「立即运行」的试运行不算）；超出「保留
    /// 会话」的旧会话结束掉（交互的 AI 程序不算：闲置久了自己结束，见 [`idle_out`]）。
    fn record(&self, shared: &Shared, task: &Task, run: Run) -> Run {
        let mut file = self.file.lock().unwrap();
        // 刚开的会话还没人接过，不会被拿掉，这时一定在登记表里
        self.session_of(shared, &run);
        let spends_once =
            run.trigger != Trigger::Manual && matches!(task.schedule, Schedule::Once { .. });
        let id = file.add_run(run);
        if spends_once && let Some(task) = file.task_mut(&task.id) {
            task.enabled = false;
            task.rev += 1;
        }
        let keep = file.task(&task.id).map_or(task.keep, |task| task.keep);
        if keep > 0 && !stays(task) {
            let old: Vec<String> = file
                .runs_of(&task.id)
                .filter(|run| run.term.is_some() && run.ended.is_none())
                .skip(keep as usize)
                .map(|run| run.id.clone())
                .collect();
            for id in old {
                self.close_run(shared, &mut file, &id, true);
            }
        }
        self.commit(&file);
        self.prune_screens(&file);
        file.runs
            .iter()
            .find(|run| run.id == id)
            .cloned()
            .unwrap_or_default()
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
        let mut file = self.file.lock().unwrap();
        let open: Vec<String> = file
            .runs
            .iter()
            .filter(|run| run.ended.is_none() && run.term.is_some())
            .map(|run| run.id.clone())
            .collect();
        if open.is_empty() {
            return Vec::new();
        }
        let cleanups = open
            .iter()
            .filter_map(|id| self.close_run(shared, &mut file, id, false))
            .collect();
        self.commit(&file);
        cleanups
    }

    /// 一次运行的会话结束了（`close` 时由这里结束它）：存下最后的画面、认出的 AI 程序和它的会话号，
    /// 工作树里没有改动的删掉（在后台删，返回那个线程）。清理只按启动时记在运行记录里的仓库、命令、信任文件，任务之后改了
    /// 也不跟着变；对不上、读不出有没有改动、有改动的都留着。
    fn close_run(
        &self,
        shared: &Shared,
        file: &mut TaskFile,
        id: &str,
        close: bool,
    ) -> Option<std::thread::JoinHandle<()>> {
        let screens = self.screens.clone();
        let snap = file.runs.iter().find(|run| run.id == id)?.clone();
        let task = file.task(&snap.task);
        let replies = task.is_some_and(replies);
        let target = cleanup_target(&snap, task);
        let session = self.session_of(shared, &snap);
        if let Some(term) = &snap.term {
            self.held.lock().unwrap().remove(term);
        }
        let run = file.run_mut(id)?;
        if let Some(session) = session {
            let saved = std::fs::create_dir_all(&screens).and_then(|()| {
                std::fs::write(screens.join(format!("{id}.bin")), session.snapshot())
            });
            run.screen = saved.is_ok();
            note_last(run, session.summary(replies), replies);
            if let Some((program, resume)) = shared.archive.resume_of(&session) {
                run.program = program;
                run.resume = resume;
            }
            if close {
                shared.terms.close(&session.id);
            }
        }
        let ended = now_secs();
        run.ended = Some(ended);
        run.seconds.get_or_insert(ended.saturating_sub(run.started));
        let path = run.worktree.clone()?;
        let Some(target) = target else {
            crate::daemon::log(&format!("无法确认工作树 {path} 属于哪个仓库，保留"));
            return None;
        };
        let counted = count_changes(
            Path::new(&target.repo),
            Path::new(&path),
            run.base.as_deref(),
            run.branch.as_deref(),
        );
        let changes = match counted {
            Ok(changes) => changes,
            Err(err) => {
                crate::daemon::log(&format!("无法确认工作树 {path} 有没有改动，保留：{err:#}"));
                return None;
            }
        };
        run.changes = Some(changes);
        if changes > 0 {
            return None;
        }
        // 终端里的 shell 刚结束：Windows 上它还没退出时目录删不掉，放到后台多试几次
        let (branch, base) = (run.branch.clone(), run.base.clone());
        let trusted = run.trusted;
        Some(std::thread::spawn(move || {
            for attempt in 0..20 {
                if attempt > 0 {
                    std::thread::sleep(Duration::from_millis(300));
                }
                if try_remove_worktree(
                    Path::new(&target.repo),
                    &path,
                    branch.as_deref(),
                    base.as_deref(),
                    attempt == 19,
                ) {
                    if trusted {
                        untrust(&target.command, target.trust_file.as_deref(), &path);
                    }
                    return;
                }
            }
        }))
    }

    /// 是定时任务开出来、还算那个任务的终端（不归档：任务页自己存画面）。转成普通会话的不算。
    pub fn owns(&self, session: &Session) -> bool {
        self.file.lock().unwrap().runs.iter().any(|run| {
            run.term.as_deref() == Some(session.id.as_str()) && !run.detached && mine(run, session)
        })
    }

    /// `session.close`：是哪次运行的终端，就先存下画面再结束它、收拾工作树，返回 true；不是的不动。
    /// 编号对得上、开出来的时刻对不上的，是 kuaid 重启前遗留的旧记录：只把它记成结束，终端交给
    /// 调用的人照常结束。
    pub fn close_term(&self, shared: &Shared, term: &str) -> bool {
        let mut file = self.file.lock().unwrap();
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
        self.close_run(shared, &mut file, &id, !stale);
        self.commit(&file);
        !stale
    }

    /// 跟着各次运行的会话：最后一行、用了多久、结束没有；交互的 AI 程序闲置久了结束它。
    fn follow(&self, shared: &Shared) {
        let mut file = self.file.lock().unwrap();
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
        self.held.lock().unwrap().retain(|term, _| {
            open.iter()
                .any(|(run, ..)| run.term.as_deref() == Some(term.as_str()))
        });
        let mut changed = false;
        for (run, replies, stays) in open {
            let id = run.id.clone();
            let Some(session) = self.session_of(shared, &run) else {
                // 会话已经不在了（或编号被重启后新开的终端用了），存不了画面
                self.close_run(shared, &mut file, &id, false);
                changed = true;
                continue;
            };
            let glance = session.glance();
            if !glance.alive {
                self.close_run(shared, &mut file, &id, false);
                changed = true;
                continue;
            }
            let age = Duration::from_secs(now_secs().saturating_sub(run.started));
            // 在等后台命令的（Claude Code 的后台任务跑完会自己接着干）不算闲着
            if stays && idle_out(&glance, age, self.idle) && !session.commands_running() {
                let run = file.run_mut(&id).expect("上面刚找到");
                run.idle_closed = true;
                run.unseen = unseen(&glance, age);
                self.close_run(shared, &mut file, &id, true);
                changed = true;
                continue;
            }
            let last = session.summary(replies);
            let run = file.run_mut(&id).expect("上面刚找到");
            changed |= note_last(run, last, replies);
            changed |= settle(run, glance.quiet, glance.entered, now_secs());
        }
        if changed {
            self.commit(&file);
            self.prune_screens(&file);
        }
    }
}

fn schedule_loop(shared: Weak<Shared>, tick: Duration) {
    loop {
        std::thread::sleep(tick);
        let Some(shared) = shared.upgrade() else {
            return;
        };
        shared.tasks.tick(&shared);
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

/// `prev`（不含）到 `now`（含）之间该运行的：到期的、错过选了跳过的运行记录、错过后跳过了所以该
/// 停用的一次性任务。`seen(任务, 计划时刻)` 为真的是已经启动过的，不再登记。
fn derive(
    file: &TaskFile,
    prev: Wall,
    now: Wall,
    seen: impl Fn(&str, &Wall) -> bool,
) -> (Vec<Job>, Vec<Run>, Vec<String>) {
    let gap = now.minutes() - prev.minutes();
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
        if gap <= GAP {
            let mut at = prev;
            while let Some(next) = task.schedule.next_after(&at).filter(|next| *next <= now) {
                want(next, Trigger::Scheduled);
                at = next;
            }
        } else if let Some(at) = task.schedule.latest_between(&prev, &now) {
            match (at == now, task.missed) {
                (true, _) => want(at, Trigger::Scheduled),
                (false, Missed::CatchUp) => want(at, Trigger::CatchUp),
                (false, Missed::Skip) => {
                    if !seen(&task.id, &at) {
                        skipped.push(Run {
                            task: task.id.clone(),
                            at,
                            started: now_secs(),
                            outcome: Outcome::Skipped,
                            reason: tr("主机未运行").to_string(),
                            ..Default::default()
                        });
                        if matches!(task.schedule, Schedule::Once { .. }) {
                            spent.push(task.id.clone());
                        }
                    }
                }
            }
        }
    }
    (due, skipped, spent)
}

/// `task_trust`：所选程序信任了任务运行的目录没有，`grant` 时没信任就替它信任。
pub fn trust(ask: &TrustAsk) -> Result<TrustState> {
    let dir = run_dir(&ask.repo, &ask.dir)?;
    let trusted = match ask.grant {
        true => match crate::trust::grant(ask.style, &ask.command, &dir)? {
            Granted::NoConfig => None,
            Granted::Already | Granted::Added => Some(true),
        },
        false => crate::trust::check(ask.style, &ask.command, &dir)?,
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
    if let Some(style) = ArgStyle::detect(&ask.command).filter(|style| style.asks_trust())
        && let Err(err) = crate::trust::grant(style, &ask.command, &dir)
    {
        crate::daemon::log(&format!(
            "无法替程序信任会话目录 {}：{err:#}",
            dir.display()
        ));
    }
    Ok(fr_core::tasks::SessionDir {
        path: crate::dirs::shown(&dir.to_string_lossy()),
    })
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

/// 没选仓库的任务目录归这个任务独占：没有就新建、写上 [`DIR_MARK`]；已有的只认标记是这个任务的。
/// 没有标记的（旧版本建的）只在这个任务运行过或目录是空的时接着用、补上标记。别的任务的、删了的任务
/// 留下的、链接不用，免得用上里面的文件和信任。`ran`：这个任务有没有运行记录。
fn claim_dir(dir: &Path, id: &str, ran: bool) -> Result<()> {
    let taken = || {
        anyhow::anyhow!(
            "{}",
            tf!(
                "任务目录 {path} 已被占用。请重命名任务。",
                path = dir.display()
            )
        )
    };
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| tf!("无法创建 {path}", path = parent.display()))?;
    }
    match std::fs::create_dir(dir) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            let meta = std::fs::symlink_metadata(dir)
                .with_context(|| tf!("无法创建 {path}", path = dir.display()))?;
            if !meta.is_dir() || meta.file_type().is_symlink() {
                return Err(taken());
            }
            match std::fs::read_to_string(dir.join(DIR_MARK)) {
                Ok(owner) if owner.trim() == id => return Ok(()),
                Ok(_) => return Err(taken()),
                Err(_) => {
                    let empty =
                        std::fs::read_dir(dir).is_ok_and(|mut items| items.next().is_none());
                    if !ran && !empty {
                        return Err(taken());
                    }
                }
            }
        }
        Err(err) => {
            return Err(err).with_context(|| tf!("无法创建 {path}", path = dir.display()));
        }
    }
    std::fs::write(dir.join(DIR_MARK), id)
        .with_context(|| tf!("无法创建 {path}", path = dir.join(DIR_MARK).display()))
}

/// 每次运行前（[`Task::trust`]）：程序没信任运行的目录就替它信任。新建的工作树是这次信任的，记在
/// 运行记录里（[`Run::trusted`]、写的是哪个配置文件），删工作树时一起删掉。写不了、配置还没有
/// 时照样运行（会停在程序的确认上），返回原因，记进这次运行（[`Run::reason`]）。
fn ensure_trust(task: &Task, dir: &str, run: &mut Run) -> Option<String> {
    let style = task.style().filter(|style| style.asks_trust())?;
    match crate::trust::grant_at(style, task.program_command(), Path::new(dir)) {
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
                "定时任务「{}」无法替程序信任 {dir}：{err}",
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
    let Some(style) = ArgStyle::detect(command) else {
        return;
    };
    let result = match file {
        Some(file) => crate::trust::revoke_file(style, Path::new(file), Path::new(dir)),
        None => crate::trust::revoke(style, command, Path::new(dir)),
    };
    if let Err(err) = result {
        crate::daemon::log(&format!("无法删除对 {dir} 的信任记录：{err:#}"));
    }
}

/// 这个任务运行的是不是 AI 助手（预设认得出是 Claude Code、Codex 这类；命令是自定义的看命令本身）：
/// 运行记录的「最后一行」找它的回复（见 `Screen::summary_text`）。
fn replies(task: &Task) -> bool {
    task.style().is_some()
}

/// 运行的是交互的 AI 助手：回答完不退出，停在输入框上等下一句。`opencode run` 这类运行结束即退出的
/// 不算。
fn stays(task: &Task) -> bool {
    task.stays()
}

/// 一次运行算不算仍在运行：会话还活着，刚开（命令还没敲完、程序还没起来），或者还在干。交互的
/// AI 助手（`stays`）回答完、等人确认时程序都还在，只看它 [`WORKING`] 以内干没干活（和会话页的
/// 「运行中」一致）；别的看 shell 里还有没有程序在跑（`busy`），静默的程序不是停了。还没干过活、
/// 没输出过的，开出来 [`STARTING`] 以内也算。`age`：开始了几秒。
fn running(stays: bool, glance: &Glance, age: u64, busy: impl FnOnce() -> bool) -> bool {
    if !glance.alive {
        return false;
    }
    if age < LAUNCHING.as_secs() {
        return true;
    }
    let starting = age < STARTING.as_secs();
    match stays {
        true => glance.work.map_or(starting, |idle| idle < WORKING),
        false => (glance.quiet.is_none() && starting) || busy(),
    }
}

/// 交互的 AI 程序该不该闲置结束：回答完（`idle` 以上没干活；没干过活的从开始算，`age` 是开始了
/// 多久）、`idle` 以上没有客户端接着（只看的也算）。等人确认的也算闲置：存下的画面上看得到它在问
/// 什么，继续对话时再答。
fn idle_out(glance: &Glance, age: Duration, idle: Duration) -> bool {
    glance.alive
        && glance.work.unwrap_or(age) >= idle
        && glance.viewed.is_none_or(|viewed| viewed >= idle)
}

/// 闲置结束时算不算没看过：它最后一次干活以后（没干过活的从开始算）没有客户端接着过。
fn unseen(glance: &Glance, age: Duration) -> bool {
    let done = glance.work.unwrap_or(age);
    glance.viewed.is_none_or(|viewed| viewed > done)
}

/// 运行记录的「最后一行」换成 `last`，改了返回 true。空的不换；AI 助手的运行已经记下了它的回复
/// （[`is_reply`]）时只换成新的回复：它退出了（Linux 上的 Claude Code 用的是备用屏，退出时整屏的
/// 内容跟着没了）、清了屏、一条回复长得把开头顶出了屏幕，都还留着它最后说的。
fn note_last(run: &mut Run, last: String, replies: bool) -> bool {
    let kept = replies && is_reply(&run.last) && !is_reply(&last);
    if last.is_empty() || last == run.last || kept {
        return false;
    }
    run.last = last;
    true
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
    copy.runs.splice(0..0, waiting.iter().cloned());
    copy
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
    let runs = (waiting.iter().chain(&file.runs)).map(|run| {
        item(
            "run",
            &run.id,
            serde_json::to_value(run).unwrap_or_default(),
        )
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

/// 命令在哪种 shell 里输入。Linux 上是登录 shell（bash、zsh、fish 引用变量的写法一样）；Windows
/// 上看要开的 shell（没指定就是 kuaid 默认开的那个）。
fn shell_kind(shell: &[String]) -> Shell {
    if !cfg!(windows) {
        return Shell::Posix;
    }
    #[cfg(windows)]
    let shell = if shell.is_empty() {
        crate::term::hosted::default_shell()
    } else {
        shell.to_vec()
    };
    let program = shell
        .first()
        .map(|program| {
            program
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or_default()
                .to_lowercase()
        })
        .unwrap_or_default();
    match program.trim_end_matches(".exe") {
        "pwsh" | "powershell" => Shell::PowerShell,
        "cmd" => Shell::Cmd,
        _ => Shell::Posix,
    }
}

/// 新开的会话里要运行的命令（`term.open` 的 `launch`：新建会话页、预设、归档的「继续」）：和任务
/// 的运行一样替用户输入命令和第一句话。设了代理、还没就绪时先等它，一直等到就绪；点了取消、等的时候
/// 有人在这个终端里敲了键、会话结束了就不输入。`name`：开它的预设的名称（`term.open` 的 `start`），
/// 等代理时界面上写，空着写程序名。
pub(crate) fn type_first(
    session: Arc<Session>,
    first: fr_core::protocol::TermLaunch,
    name: &str,
    shell: &[String],
) {
    let shell = shell_kind(shell);
    let run = match name.trim() {
        "" => task::program_word(&first.launch.command)
            .map(task::program_name)
            .unwrap_or_default(),
        name => name.to_string(),
    };
    std::thread::spawn(move || {
        if session.wait_launch(&run, None) != crate::proxy::Waited::Ready {
            return;
        }
        // 等完再拼：等的时候代理的设置可能改了
        let launch = crate::proxy::adjust(&first.launch);
        let asked = !first.prompt.trim().is_empty();
        // 带第一句话的：Codex 不在启动时问要不要更新（见 `typed_line`）；只运行命令的照原样输入
        let line = match asked {
            true => launch.typed_line(shell),
            false => launch.line(shell),
        };
        let paste = (asked && launch.prompt_via(shell) == PromptVia::Paste).then_some(first.prompt);
        type_when_ready(session, line, paste);
    });
}

/// 等提示符出来（屏幕安静了、光标不在行首），输入命令、回车；等不到也照样输入。提示词要粘贴的，
/// 等程序起来（屏幕又安静下来）再粘贴、回车。提示词没有送到的返回原因：程序没起来、粘贴前后已经
/// 退出，这时不发回车，免得粘进 shell 的提示词被当成命令执行。
fn type_when_ready(
    session: Arc<Session>,
    line: String,
    paste: Option<String>,
) -> Option<&'static str> {
    let start = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(100));
        let glance = session.glance();
        if !glance.alive {
            return None;
        }
        let ready = glance.quiet.is_some_and(|quiet| quiet >= PROMPT_QUIET)
            && glance.column.is_some_and(|column| column > 0);
        if ready || start.elapsed() >= PROMPT_WAIT {
            break;
        }
    }
    session.input(format!("{line}\r").into_bytes());
    let text = paste?;
    let typed = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(200));
        let glance = session.glance();
        if !glance.alive {
            return Some(NOT_DELIVERED);
        }
        let settled = typed.elapsed() >= Duration::from_secs(1)
            && glance.quiet.is_some_and(|quiet| quiet >= PASTE_QUIET);
        if settled || typed.elapsed() >= Duration::from_secs(60) {
            break;
        }
    }
    // 程序没起来（没装、马上退出了）：屏幕上是 shell 的提示符，粘贴进去会被当成命令执行，不粘贴
    if !session.busy() {
        return Some(NOT_DELIVERED);
    }
    // 括号粘贴：多行的提示词不会被当成几次回车
    let mut bytes = b"\x1b[200~".to_vec();
    bytes.extend_from_slice(text.as_bytes());
    bytes.extend_from_slice(b"\x1b[201~");
    session.input(bytes);
    std::thread::sleep(Duration::from_millis(300));
    // 回车之前再看一眼：程序在这一会儿里退出了，提示词停在 shell 的输入行上，不回车就不会执行
    if !session.glance().alive || !session.busy() {
        return Some(NOT_DELIVERED);
    }
    session.input(b"\r".to_vec());
    None
}

/// 新建的工作树。
struct Made {
    path: String,
    branch: String,
    base: String,
}

/// 在仓库旁边新建工作树和同名分支（`仓库.worktrees/任务名-月日-时分`），重名的加 `-2`、`-3`。
fn make_worktree(task: &Task, at: &Wall, base: WorktreeBase) -> Result<Made> {
    let repo = Path::new(&task.repo);
    let start = match base {
        WorktreeBase::Head => "HEAD".to_string(),
        WorktreeBase::Remote => {
            git_wait(repo, &["fetch", "--quiet", "origin"], FETCH_WAIT)
                .context(tr("获取远程仓库失败"))?;
            remote_default(repo)
        }
    };
    let sha = text(fr_core::git::run(
        repo,
        &["rev-parse", "--verify", &format!("{start}^{{commit}}")],
    )?);
    let name = tasks::worktree_name(&task.name, at);
    for n in 1..100 {
        let branch = match n {
            1 => name.clone(),
            n => format!("{name}-{n}"),
        };
        let path = fr_core::worktree::default_path(&task.repo, &branch);
        let taken = Path::new(&path).exists()
            || fr_core::git::run(
                repo,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("refs/heads/{branch}"),
                ],
            )
            .is_ok();
        if taken {
            continue;
        }
        fr_core::git::run(repo, &["worktree", "add", "-b", &branch, &path, &sha])?;
        return Ok(Made {
            path,
            branch,
            base: sha,
        });
    }
    bail!(tr("无法新建工作树：同名的目录和分支过多"))
}

/// 执行 git，最多等 `wait`，到了连同子进程（ssh）结束掉、报错。网络不通时 `fetch` 不会自己结束。
fn git_wait(repo: &Path, args: &[&str], wait: Duration) -> Result<Vec<u8>> {
    let owned: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    let (running, killer) = fr_core::exec::spawn(repo, &owned, None)?;
    let done = Arc::new(AtomicBool::new(false));
    let watchdog = {
        let done = done.clone();
        std::thread::spawn(move || {
            let end = Instant::now() + wait;
            while Instant::now() < end {
                if done.load(Ordering::SeqCst) {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            killer.kill();
            true
        })
    };
    let result = running.collect();
    done.store(true, Ordering::SeqCst);
    if watchdog.join().unwrap_or(false) {
        bail!(
            "{}",
            tf!(
                "git {join} 超时（{n} 秒）",
                join = args.join(" "),
                n = wait.as_secs().to_string()
            )
        );
    }
    let (out, finished) = result?;
    if finished.code != Some(0) {
        bail!(
            "{}",
            tf!(
                "git {join} 失败：{stderr}",
                join = args.join(" "),
                stderr = finished.stderr.trim()
            )
        );
    }
    Ok(out)
}

/// 远程的默认分支（`origin/HEAD` 指向的）；没有就用当前分支的上游，再没有就是当前的提交。
fn remote_default(repo: &Path) -> String {
    let found = |args: &[&str]| {
        fr_core::git::run(repo, args)
            .ok()
            .map(text)
            .filter(|name| !name.is_empty() && name != "origin/HEAD")
    };
    found(&["rev-parse", "--abbrev-ref", "origin/HEAD"])
        .or_else(|| found(&["rev-parse", "--abbrev-ref", "@{upstream}"]))
        .unwrap_or_else(|| "HEAD".into())
}

/// `base..rev` 之间有几个提交。
fn commits_beyond(dir: &Path, base: &str, rev: &str) -> Result<u32> {
    let out = fr_core::git::run(dir, &["rev-list", "--count", &format!("{base}..{rev}")])?;
    text(out).parse::<u32>().context(tr("无法读取提交数"))
}

/// 工作树、分支相对开出来的那个提交 `base` 改了什么：改了的文件（已提交的、暂存的、没提交的、新加的
/// 一起算，不算被忽略的）加上新的提交数（`HEAD` 的、`branch` 的各算，提交了又还原的也有提交）。
/// 任何一条 git 命令失败都报错，由调用的人保留工作树：读不出来绝不当成没有改动。工作树目录已经没了的
/// 只看分支上有没有提交。
fn count_changes(
    repo: &Path,
    worktree: &Path,
    base: Option<&str>,
    branch: Option<&str>,
) -> Result<u32> {
    let base = base.context(tr("未记录工作树的起点"))?;
    // 起点在仓库里还认得：认不得说明仓库不对（改名、移走了）
    fr_core::git::run(
        repo,
        &["rev-parse", "--verify", &format!("{base}^{{commit}}")],
    )?;
    let mut files: Vec<String> = Vec::new();
    let mut total = 0u32;
    if worktree.is_dir() {
        for args in [
            &["diff", "--name-only", base][..],
            &["ls-files", "--others", "--exclude-standard"][..],
        ] {
            let out = fr_core::git::run(worktree, args)?;
            files.extend(
                String::from_utf8_lossy(&out)
                    .lines()
                    .filter(|line| !line.is_empty())
                    .map(str::to_string),
            );
        }
        total += commits_beyond(worktree, base, "HEAD")?;
    }
    if let Some(branch) = branch {
        let reference = format!("refs/heads/{branch}");
        let exists = fr_core::git::run(repo, &["rev-parse", "--verify", "--quiet", &reference]);
        if exists.is_ok() {
            total += commits_beyond(repo, base, &reference)?;
        }
    }
    files.sort();
    files.dedup();
    Ok(files.len() as u32 + total)
}

/// 删除工作树和它的分支。删不了的记日志，不报错。
fn remove_worktree(repo: &Path, path: &str, branch: Option<&str>, base: Option<&str>) {
    try_remove_worktree(repo, path, branch, base, true);
}

/// 删除工作树和它的分支，删掉了返回 true。`last`：这是最后一次尝试，删不了记日志。
/// 不加 `--force`：有没提交的改动、没跟踪的文件 git 自己会拒绝；拒绝了（git 出错）也不改成直接删
/// 目录，下一次再试。只有 git 删到一半的（见 [`left_over`]）剩下的目录自己删。分支上有 `base` 以外的
/// 提交的留着。
fn try_remove_worktree(
    repo: &Path,
    path: &str,
    branch: Option<&str>,
    base: Option<&str>,
    last: bool,
) -> bool {
    let dir = Path::new(path);
    if dir.exists()
        && let Err(err) = fr_core::git::run(repo, &["worktree", "remove", path])
        && !(left_over(repo, dir) && std::fs::remove_dir_all(dir).is_ok())
    {
        if last {
            crate::daemon::log(&format!("无法删除工作树 {path}：{err:#}"));
        }
        return false;
    }
    let _ = fr_core::git::run(repo, &["worktree", "prune"]);
    if let Some(branch) = branch {
        // 删之前再确认一次分支上没有新的提交
        let untouched = base.is_some_and(|base| {
            matches!(
                commits_beyond(repo, base, &format!("refs/heads/{branch}")),
                Ok(0)
            )
        });
        match untouched {
            true => {
                if let Err(err) = fr_core::git::run(repo, &["branch", "-D", branch]) {
                    crate::daemon::log(&format!("无法删除分支 {branch}：{err:#}"));
                }
            }
            false => crate::daemon::log(&format!("分支 {branch} 无法确认没有新的提交，保留")),
        }
    }
    // 最后删仓库旁边空着的 `仓库.worktrees`（里面还有别的就删不掉，不动）：它没了说明这次删完了
    if let Some(parent) = dir.parent()
        && parent
            .file_name()
            .is_some_and(|name| name.to_string_lossy().ends_with(".worktrees"))
    {
        let _ = std::fs::remove_dir(parent);
    }
    true
}

/// git 删到一半剩下的工作树目录：git 核对过干净才删，删目录时被占着（Windows 上终端里的程序还没
/// 退干净）也照样注销这个工作树，之后再 `worktree remove` 只会说它不是工作树。要两样都对上：目录里
/// 的 `.git` 没了或指的地方没了，`git worktree list` 也没有它（git 出错不算）。
fn left_over(repo: &Path, dir: &Path) -> bool {
    let link = dir.join(".git");
    let unlinked = match std::fs::read_to_string(&link) {
        Ok(text) => text
            .trim()
            .strip_prefix("gitdir:")
            .is_some_and(|target| !dir.join(target.trim()).exists()),
        // `.git` 是目录（不是工作树）、读不了的都不算
        Err(_) => !link.exists(),
    };
    if !unlinked {
        return false;
    }
    let args = fr_core::worktree::list_args(false);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let Ok(out) = fr_core::git::run(repo, &args) else {
        return false;
    };
    let real = std::fs::canonicalize(dir).ok();
    let path = dir.to_string_lossy();
    !fr_core::worktree::parse(&out, false).iter().any(|wt| {
        fr_core::worktree::same_path(&wt.path, &path)
            || (real.is_some() && std::fs::canonicalize(&wt.path).ok() == real)
    })
}

fn text(out: Vec<u8>) -> String {
    String::from_utf8_lossy(&out).trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 任务目录归一个任务_别人的和没标记的不接着用() {
        let root = std::env::temp_dir().join(format!("kuaid-claim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("tasks").join("夜间");
        claim_dir(&dir, "t1", false).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join(DIR_MARK)).unwrap(), "t1");
        // 自己的接着用，别的任务不行
        claim_dir(&dir, "t1", false).unwrap();
        assert!(claim_dir(&dir, "t2", true).is_err());
        // 没标记的：空目录、运行过的任务接着用；有文件又没运行过的（删了的任务留下的）不用
        let old = root.join("tasks").join("旧的");
        std::fs::create_dir_all(&old).unwrap();
        claim_dir(&old, "t3", false).unwrap();
        std::fs::remove_file(old.join(DIR_MARK)).unwrap();
        std::fs::write(old.join("产物.txt"), "x").unwrap();
        assert!(claim_dir(&old, "t4", false).is_err());
        claim_dir(&old, "t3", true).unwrap();
        // 同名的文件不是目录
        let file = root.join("tasks").join("文件");
        std::fs::write(&file, "x").unwrap();
        assert!(claim_dir(&file, "t5", false).is_err());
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
            entered: None,
            viewed: viewed.map(min),
        };
        let idle = min(10);
        // 回答完 10 分钟、没人接过：结束，算没看过
        let done = glance(Some(10), None);
        assert!(idle_out(&done, min(40), idle));
        assert!(unseen(&done, min(40)));
        // 回答完 9 分钟：还不到
        assert!(!idle_out(&glance(Some(9), None), min(40), idle));
        // 正接着看的（只看的也算）、刚走开不到 10 分钟的：不结束
        assert!(!idle_out(&glance(Some(30), Some(0)), min(40), idle));
        assert!(!idle_out(&glance(Some(30), Some(5)), min(40), idle));
        // 干完以后看过、走开 10 分钟了：结束，算看过
        let seen = glance(Some(30), Some(12));
        assert!(idle_out(&seen, min(40), idle));
        assert!(!unseen(&seen, min(40)));
        // 只在它干活时看过：算没看过
        assert!(unseen(&glance(Some(30), Some(35)), min(40)));
        // 一直没干过活（提示词没送到）：从开始算
        assert!(idle_out(&glance(None, None), min(11), idle));
        assert!(!idle_out(&glance(None, None), min(9), idle));
        assert!(!unseen(&glance(None, Some(10)), min(11)));
        // 程序已经结束的不归这里
        let ended = Glance {
            alive: false,
            ..done
        };
        assert!(!idle_out(&ended, min(40), idle));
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
            task.preset.style = ArgStyle::detect(preset);
            task.launch = match custom {
                Some(text) => task::custom_launch(text),
                None => task::compose(preset, task.preset.style, model, "", Default::default()),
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
        // 退出以后屏幕上只剩 shell 的输出：留着回复
        assert!(!note_last(&mut run, "claude --resume 1234".into(), true));
        assert_eq!(run.last, "\u{25cf} kuai-42");
        assert!(note_last(&mut run, "\u{2022} done".into(), true));
        // 不是 AI 助手的：照换
        let mut script = Run {
            last: "\u{2022} step 1".into(),
            ..Default::default()
        };
        assert!(note_last(&mut script, "all done".into(), false));
        assert_eq!(script.last, "all done");
    }

    #[test]
    fn linux_上一律按_sh_的写法引用() {
        if !cfg!(windows) {
            assert_eq!(shell_kind(&[]), Shell::Posix);
        }
        #[cfg(windows)]
        {
            let kind = |program: &str| shell_kind(&[program.to_string()]);
            assert_eq!(
                kind(r"C:\Program Files\PowerShell\7\pwsh.exe"),
                Shell::PowerShell
            );
            assert_eq!(kind("powershell.exe"), Shell::PowerShell);
            assert_eq!(kind(r"C:\Windows\system32\cmd.exe"), Shell::Cmd);
            assert_eq!(kind(r"C:\Program Files\Git\bin\bash.exe"), Shell::Posix);
        }
    }

    fn sample(id: &str, schedule: Schedule, missed: Missed) -> Task {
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
                style: Some(ArgStyle::Claude),
            },
            model: String::new(),
            effort: String::new(),
            confirm: Confirm::ReadOnly,
            launch: compose("claude", Some(ArgStyle::Claude), "", "", Confirm::ReadOnly),
            custom: false,
            shell: Vec::new(),
            schedule,
            enabled: true,
            missed,
            overlap: Overlap::Skip,
            keep: 3,
            notify: true,
            rev: 0,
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
        let (due, skipped, spent) = derive(&file, at(8, 0), at(10, 30), |_, _| false);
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
        let (due, skipped, spent) = derive(&file, at(8, 0), at(10, 30), |_, _| false);
        assert_eq!((due.len(), skipped.len(), spent.len()), (1, 0, 0));
        assert_eq!(due[0].trigger, Trigger::CatchUp);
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
        let (due, _, _) = derive(&file, at(8, 59), at(9, 0), |task, at| {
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
        let (due, _, _) = derive(&file, prev, at(3, 0), |_, _| false);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].task, "after");
        assert_eq!(due[0].trigger, Trigger::Scheduled);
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
        // 有没跟踪的文件：git 拒绝，目录和分支都在
        std::fs::write(wt.join("keep.txt"), "x").unwrap();
        assert!(!try_remove_worktree(
            &repo,
            &path,
            Some("task"),
            Some(&base),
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
            false
        ));
        assert!(wt.exists());
        busy.kill().unwrap();
        busy.wait().unwrap();
        let removed = (0..50).any(|_| {
            std::thread::sleep(Duration::from_millis(100));
            try_remove_worktree(&repo, &path, Some("task"), Some(&base), false)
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
        // 直接问删：工作树干净能删，但分支上有提交，分支必须留着
        assert!(try_remove_worktree(
            &repo,
            &path,
            Some("task"),
            Some(&base),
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
