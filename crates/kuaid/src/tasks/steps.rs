//! 定时任务运行前后的步骤（格式见 `fr_core::steps`）。
//!
//! - 运行前只有「运行前检查」「新建工作树」的：在启动线程里做，做完才有这次运行的记录，中途退出的重启后
//!   重新排。
//! - 还有别的步骤的（[`slow`]）：一开始就记下这次运行（[`Outcome::Waiting`]）和那时的任务
//!   （[`fr_core::tasks::Snap`]），另起线程做，不占启动线程。
//! - 运行后的：[`Tasks::follow`] 看到这次运行成了（[`End::Ok`]），由 [`Tasks::carry_on`] 另起线程做。
//! - 常驻进程要退出、换成新程序（[`Tasks::halt`]）：正在做的那一步停手，盘上还是「运行中」，下一个常驻进程
//!   从头重做这一步，做完了的不重做。没换成的自己接着做。
//! - 做的时候都不拿任务文件的锁，只在记结果时拿。

use std::sync::atomic::AtomicBool;

use fr_core::steps::{self, End, Step, StepOutput, StepRun, StepState, When};
use fr_core::tasks::RunState;
use fr_core::worktree::Made;
use fr_plugin::proto::{StepAt, TaskName};

use super::*;
use crate::launch_env::Left;

/// 运行前检查最多等多久
const CHECK_WAIT: Duration = Duration::from_secs(30);
/// 在输出的一步，隔这么久存一次
const SAVE: Duration = Duration::from_secs(1);
/// 停手最多等多久
const HALT_WAIT: Duration = Duration::from_secs(4);
/// 一句结果最多几个字
const MESSAGE: usize = 200;

/// 在启动、在做步骤的运行：运行记录编号 → 怎么叫它停手。
#[derive(Clone, Default)]
pub(super) struct Going(Arc<Mutex<HashMap<String, Doing>>>);

#[derive(Default)]
struct Doing {
    /// 停手：取消了，或者常驻进程要退出、换成新程序
    stop: Arc<AtomicBool>,
    /// 取消了
    off: bool,
    /// 主体已经开了，取消不了了
    late: bool,
}

/// 占着的一个，丢掉就是做完了。
pub(super) struct Turn {
    going: Going,
    run: String,
    stop: Arc<AtomicBool>,
}

impl Turn {
    pub(super) fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    /// 取消了。停手了不一定是：常驻进程要退出、换成新程序时也停手。
    pub(super) fn cancelled(&self) -> bool {
        (self.going.0.locked().get(&self.run)).is_some_and(|doing| doing.off)
    }

    /// 主体开好了，从这时起取消不了；已经取消了的是 false。
    pub(super) fn seal(&self) -> bool {
        let mut all = self.going.0.locked();
        let Some(doing) = all.get_mut(&self.run) else {
            return true;
        };
        doing.late = !doing.off;
        doing.late
    }

    /// 让开，等到 `held` 不成立了再占回来。
    fn rest(&self, held: impl Fn() -> bool) {
        self.going.0.locked().remove(&self.run);
        while held() {
            std::thread::sleep(Duration::from_millis(100));
        }
        self.stop.store(false, Ordering::SeqCst);
        let doing = Doing {
            stop: self.stop.clone(),
            ..Default::default()
        };
        self.going.0.locked().insert(self.run.clone(), doing);
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.going.0.locked().remove(&self.run);
    }
}

impl Going {
    /// 已经有人在做的是 None。
    pub(super) fn enter(&self, run: &str) -> Option<Turn> {
        let mut all = self.0.locked();
        if all.contains_key(run) {
            return None;
        }
        let doing = Doing::default();
        let stop = doing.stop.clone();
        all.insert(run.to_string(), doing);
        Some(Turn {
            going: self.clone(),
            run: run.to_string(),
            stop,
        })
    }

    /// `runs` 里的不做了。返回有没有取消得了的。
    pub(super) fn cancel(&self, runs: impl Fn(&str) -> bool) -> bool {
        let mut any = false;
        for (run, doing) in self.0.locked().iter_mut() {
            if runs(run) && !doing.late {
                any = true;
                doing.off = true;
                doing.stop.store(true, Ordering::SeqCst);
            }
        }
        any
    }

    /// 都先停手。返回有没有在做的。
    fn halt(&self) -> bool {
        let all = self.0.locked();
        for doing in all.values() {
            doing.stop.store(true, Ordering::SeqCst);
        }
        !all.is_empty()
    }
}

/// 做完一步得到的。
#[derive(Default)]
struct Done {
    message: String,
    url: String,
    env: Vec<(String, String)>,
    clean: bool,
    made: Option<Made>,
}

enum Did {
    Done(Done),
    /// 不用做（运行前的：这次不运行），原因
    Skipped(String),
    Failed(String),
    /// 命令失败：退出码，原因
    Exited(i32, String),
    /// 停手了：取消了，或者常驻进程要退出
    Halted,
}

/// 在哪做一步。
struct Site<'a> {
    shared: &'a Arc<Shared>,
    task: &'a Task,
    run: &'a Run,
    when: When,
    env: &'a [(String, String)],
    reply: &'a str,
    stop: &'a Arc<AtomicBool>,
}

/// 运行前的步骤做完以后。
pub(super) enum Before {
    /// 接着开终端，带上这些环境变量
    Go(Vec<(String, String)>),
    /// 不运行了，原因写在运行记录里
    Over,
    /// 停手了，留给下一个常驻进程（或者换程序没换成的自己）接着做
    Left,
}

/// 运行后的步骤接下来做哪个。
enum Next {
    Step(Box<Run>, Box<tasks::Snap>, usize),
    /// 都做完了，该收尾了
    Over,
    /// 运行记录、启动时的任务没了，不知道该做什么
    Lost,
}

fn next(file: &tasks::TaskFile, id: &str) -> Next {
    let Some(run) = file.runs.iter().find(|run| run.id == id) else {
        return Next::Lost;
    };
    // 做完了的，启动时的任务随时会清掉（[`tasks::TaskFile::trim_snaps`]）：先看还有没有要做的
    let Some(ix) = run.steps.iter().position(|step| step.state.left()) else {
        return Next::Over;
    };
    match file.snap(id) {
        Some(snap) => Next::Step(Box::new(run.clone()), Box::new(snap.clone()), ix),
        None => Next::Lost,
    }
}

/// 运行前有「运行前检查」「新建工作树」以外的步骤。
pub(super) fn slow(task: &Task) -> bool {
    (task.before.iter()).any(|one| one.step != steps::CHECK && one.step != steps::WORKTREE)
}

/// 还没做的几步。
pub(super) fn listed(shared: &Shared, task: &Task) -> Vec<StepRun> {
    if task.before.is_empty() && task.after.is_empty() {
        return Vec::new();
    }
    let kinds = shared.native.task_kinds();
    let one = |when: When, step: &Step| StepRun {
        step: step.step.clone(),
        name: match step.step.as_str() {
            steps::COMMAND | steps::CHECK => first_line(step.line()),
            key => (kinds.step(key)).map_or_else(|| steps::own_name(key), |kind| kind.name.clone()),
        },
        when,
        ..StepRun::default()
    };
    (task.before.iter().map(|step| one(When::Before, step)))
        .chain(task.after.iter().map(|step| one(When::After, step)))
        .collect()
}

/// 头一行，太长的截断。
fn first_line(text: &str) -> String {
    let line = text.trim().lines().next().unwrap_or_default().trim_end();
    match line.chars().nth(MESSAGE) {
        Some(_) => line.chars().take(MESSAGE).chain(['…']).collect(),
        None => line.to_string(),
    }
}

/// 步骤失败写进运行记录的原因：哪一步、为什么。
fn blame(name: &str, why: &str) -> String {
    match why.is_empty() {
        true => name.to_string(),
        false => format!("{name}{}{why}", tr("：")),
    }
}

impl Tasks {
    // ---------- 运行前 ----------

    /// 记下这次运行在做运行前的步骤，和这时的任务。任务刚被删了的是 false。
    pub(super) fn begin(&self, task: &Task, run: &mut Run) -> bool {
        run.outcome = Outcome::Waiting;
        let mut file = self.file.locked();
        self.unshow(&run.id);
        if file.task(&task.id).is_none() {
            return false;
        }
        file.snaps.push(tasks::Snap {
            run: run.id.clone(),
            task: task.clone(),
            env: Vec::new(),
            reply: String::new(),
        });
        file.add_run(run.clone());
        self.commit(&file);
        true
    }

    /// 记着的（[`Self::begin`]）换成现在的样子。
    fn show(&self, run: &Run, env: &[(String, String)]) {
        let mut file = self.file.locked();
        if !file.runs.iter().any(|one| one.id == run.id) {
            return;
        }
        file.add_run(run.clone());
        if let Some(snap) = file.snaps.iter_mut().find(|snap| snap.run == run.id) {
            snap.env = env.to_vec();
        }
        self.commit(&file);
    }

    /// 依次做运行前的步骤，做过了的跳过。每一步之后按现在的任务来（[`Self::recheck`]），步骤照开始时的。
    /// `shown`：这次运行已经记下了，每一步怎么样随时写进去。
    pub(super) fn before(
        &self,
        shared: &Arc<Shared>,
        task: &mut Task,
        run: &mut Run,
        shown: bool,
        mut env: Vec<(String, String)>,
        turn: &Turn,
    ) -> Before {
        for ix in 0..task.before.len() {
            let Some(at) = run.steps.get_mut(ix).filter(|at| at.state.left()) else {
                continue;
            };
            at.state = StepState::Running;
            at.started = Some(now_secs());
            if shown {
                self.show(run, &env);
            }
            let log = self.log(&run.id, ix);
            let did = loop {
                let site = Site {
                    shared,
                    task,
                    run,
                    when: When::Before,
                    env: &env,
                    reply: "",
                    stop: &turn.stop,
                };
                let did = match turn.stopped() {
                    true => Did::Halted,
                    false => self.step(&site, &task.before[ix], &log),
                };
                match did {
                    Did::Halted if turn.cancelled() => break did,
                    Did::Halted if self.halted() && shown => return Before::Left,
                    // 没记下的：退出了由下一个常驻进程重新排，没换成的重做这一步
                    Did::Halted => turn.rest(|| self.halted()),
                    did => break did,
                }
            };
            let checks = task.before[ix].step == steps::CHECK;
            let trees = task.before[ix].step == steps::WORKTREE;
            finish(&mut run.steps[ix], &did, log.save());
            let name = run.steps[ix].name.clone();
            match did {
                Did::Done(done) => {
                    env.extend(done.env);
                    if let Some(made) = done.made {
                        run.worktree = Some(made.path);
                        run.branch = Some(made.branch);
                        run.base = Some(made.base);
                    }
                }
                Did::Skipped(why) => {
                    crate::daemon::log(&format!("Skipped scheduled task '{}': {why}", task.name));
                    run.outcome = Outcome::Skipped;
                    run.reason = match checks {
                        true => why,
                        false => blame(&name, &why),
                    };
                }
                Did::Failed(why) | Did::Exited(_, why) => {
                    crate::daemon::log(&format!(
                        "Step failed in scheduled task '{}': {why}",
                        task.name
                    ));
                    run.outcome = Outcome::Failed;
                    // 工作树建不了和终端开不了一样，算启动失败
                    (run.end, run.reason) = match trees {
                        true => (None, why),
                        false => (Some(End::Step), blame(&name, &why)),
                    };
                }
                Did::Halted => {
                    run.outcome = Outcome::Skipped;
                    run.reason = tr("已取消").to_string();
                }
            }
            if matches!(run.outcome, Outcome::Skipped | Outcome::Failed) {
                return Before::Over;
            }
            if !self.catch_up(task, run) {
                return Before::Over;
            }
            if shown {
                self.show(run, &env);
            }
        }
        if turn.cancelled() {
            run.outcome = Outcome::Skipped;
            run.reason = tr("已取消").to_string();
            return Before::Over;
        }
        Before::Go(env)
    }

    /// 步骤以外的按现在的任务来（[`Self::recheck`]），在哪个仓库运行照开始时的：前面的步骤是在那里做的。不该
    /// 运行了的记进 `run`，返回 false。
    fn catch_up(&self, task: &mut Task, run: &mut Run) -> bool {
        match self.recheck(task, run.trigger) {
            Ok(now) => {
                *task = Task {
                    repo: std::mem::take(&mut task.repo),
                    before: std::mem::take(&mut task.before),
                    after: std::mem::take(&mut task.after),
                    worktree: task.worktree,
                    check: std::mem::take(&mut task.check),
                    ..now
                };
                true
            }
            Err(why) => {
                run.outcome = Outcome::Skipped;
                run.reason = why.map(tr).unwrap_or_default().to_string();
                false
            }
        }
    }

    // ---------- 做一步 ----------

    fn step(&self, site: &Site, step: &Step, log: &Arc<Log>) -> Did {
        let cwd = match run_cwd(site.task, site.run) {
            Ok(cwd) if Path::new(&cwd).is_dir() => cwd,
            Ok(cwd) => return Did::Failed(tf!("目录不存在：{dir}", dir = cwd.as_str())),
            Err(err) => return Did::Failed(format!("{err:#}")),
        };
        match step.step.as_str() {
            steps::WORKTREE => tree(site, step),
            steps::CHECK => match command(site, step, &cwd, CHECK_WAIT, log) {
                Ok(Left::Exit(Some(0))) => Did::Done(Done::default()),
                Ok(Left::Exit(Some(code))) => Did::Skipped(tf!("检查退出码 {code}", code)),
                Ok(Left::Exit(None)) => Did::Skipped(tr("检查被终止").to_string()),
                Ok(Left::Late) => {
                    let n = CHECK_WAIT.as_secs().to_string();
                    let err = tf!("命令超时（{n} 秒）", n);
                    Did::Skipped(tf!("检查失败：{err}", err))
                }
                Ok(Left::Stopped) => Did::Halted,
                Err(err) => Did::Skipped(tf!("检查失败：{err}", err = format!("{err:#}"))),
            },
            steps::COMMAND => {
                let wait = Duration::from_secs(step.limit() * 60);
                match command(site, step, &cwd, wait, log) {
                    Ok(Left::Exit(Some(0))) => Did::Done(Done {
                        message: log.last(),
                        ..Done::default()
                    }),
                    Ok(Left::Exit(code)) => match (code, log.last()) {
                        (Some(code), last) if last.is_empty() => {
                            Did::Exited(code, tf!("退出码 {code}", code))
                        }
                        (Some(code), last) => Did::Exited(code, last),
                        (None, last) if last.is_empty() => {
                            Did::Failed(tr("命令被终止").to_string())
                        }
                        (None, last) => Did::Failed(last),
                    },
                    Ok(Left::Late) => {
                        Did::Failed(tf!("超过 {n} 分钟，已结束", n = step.limit().to_string()))
                    }
                    Ok(Left::Stopped) => Did::Halted,
                    Err(err) => Did::Failed(format!("{err:#}")),
                }
            }
            _ => plugged(site, step, cwd, log),
        }
    }

    // ---------- 运行后、接着做 ----------

    /// 步骤没做完、现在没人在做的：接着做。上一个常驻进程留下的、换程序没换成时停下的、刚跑完该做运行后的。
    pub(super) fn carry_on(&self, shared: &Arc<Shared>) {
        if self.halted() || shared.terms.opens_held() {
            return;
        }
        let (mut before, mut after) = (Vec::new(), Vec::new());
        {
            let mut file = self.file.locked();
            let mut lost = Vec::new();
            for run in file.runs.iter().filter(|run| run.unfinished()) {
                let Some(snap) = file.snap(&run.id) else {
                    lost.push(run.id.clone());
                    continue;
                };
                match (run.outcome, run.end) {
                    (Outcome::Waiting, _) => {
                        before.extend((self.going.enter(&run.id)).map(|t| (t, snap.clone())));
                    }
                    (Outcome::Started, Some(End::Ok)) => {
                        after.extend(self.going.enter(&run.id));
                    }
                    _ => {}
                }
            }
            // 启动时的任务没了（存盘的文件坏过）：不知道该做什么
            if !lost.is_empty() {
                for id in lost {
                    if let Some(run) = file.run_mut(&id) {
                        run.skip_rest();
                        if run.outcome == Outcome::Waiting {
                            run.outcome = Outcome::Failed;
                            run.end = Some(End::Interrupted);
                        }
                    }
                }
                self.commit(&file);
            }
        }
        for (turn, snap) in before {
            let shared = shared.clone();
            std::thread::spawn(move || shared.tasks.resume(&shared, snap, turn));
        }
        for turn in after {
            let shared = shared.clone();
            std::thread::spawn(move || shared.tasks.after(&shared, &turn));
        }
    }

    /// 接着做一次运行前的步骤：和启动时一样先等代理，任务改了、停用了、删了的也一样。
    fn resume(&self, shared: &Arc<Shared>, snap: tasks::Snap, turn: Turn) {
        let run = (self.file.locked().runs.iter())
            .find(|run| run.id == snap.run)
            .cloned();
        let Some(mut run) = run else {
            return;
        };
        let mut task = snap.task;
        let waited = self.wait_proxy(&task, &run, || turn.stopped());
        // 停手了、没取消的留着，以后接着来
        if waited.is_some() && turn.stopped() && !turn.cancelled() {
            return;
        }
        if let Some((outcome, reason)) = waited {
            (run.outcome, run.reason) = (outcome, reason);
        } else if self.catch_up(&mut task, &mut run) {
            self.go_on(shared, task, run, true, false, snap.env, turn);
            return;
        }
        self.wrap(&task, &mut run);
        self.record(shared, &task, run);
    }

    /// 改运行记录 `id` 并存盘；已经没有了的是 false。
    pub(super) fn edit(&self, id: &str, change: impl FnOnce(&mut Run)) -> bool {
        let mut file = self.file.locked();
        let Some(run) = file.run_mut(id) else {
            return false;
        };
        change(run);
        self.commit(&file);
        true
    }

    /// 依次做运行后的步骤。
    fn after(&self, shared: &Arc<Shared>, turn: &Turn) {
        let id = turn.run.clone();
        // 做着的时候任务可能被删，运行记录跟着没了：收拾工作树照这一份
        let mut last: Option<(Run, Task)> = None;
        loop {
            let (run, snap, ix) = match next(&self.file.locked(), &id) {
                Next::Step(run, snap, ix) => (*run, *snap, ix),
                Next::Lost if last.is_none() => return,
                Next::Over | Next::Lost => break,
            };
            last = Some((run.clone(), snap.task.clone()));
            let Some(step) = ix
                .checked_sub(snap.task.before.len())
                .and_then(|ix| snap.task.after.get(ix))
            else {
                self.edit(&id, Run::skip_rest);
                break;
            };
            self.edit(&id, |run| {
                run.steps[ix].state = StepState::Running;
                run.steps[ix].started = Some(now_secs());
            });
            let log = self.log(&id, ix);
            let site = Site {
                shared,
                task: &snap.task,
                run: &run,
                when: When::After,
                env: &snap.env,
                reply: &snap.reply,
                stop: &turn.stop,
            };
            let did = self.step(&site, step, &log);
            // 没取消的留着，以后从头重做这一步
            if matches!(did, Did::Halted) && !turn.cancelled() {
                return;
            }
            let output = log.save();
            let head = match &did {
                Did::Done(done) if done.clean => head_of(&site),
                _ => None,
            };
            self.edit(&id, |run| {
                finish(&mut run.steps[ix], &did, output);
                match did {
                    Did::Done(_) => run.clean = head.or(run.clean.take()),
                    Did::Failed(why) | Did::Exited(_, why) => {
                        run.end = Some(End::Step);
                        run.reason = blame(&run.steps[ix].name, &why);
                        run.skip_rest();
                    }
                    Did::Halted => run.skip_rest(),
                    Did::Skipped(_) => {}
                }
            });
        }
        self.wind_up(shared, &id, !turn.cancelled(), last);
    }

    /// 运行后的步骤都做完了：会话已经结束的收拾工作树；`report`：报结果（取消的不报）。`last`：做最后一步
    /// 时的运行和任务，运行记录跟着任务删了的照它收拾。
    fn wind_up(&self, shared: &Shared, id: &str, report: bool, last: Option<(Run, Task)>) {
        let mut file = self.file.locked();
        let Some(run) = file.runs.iter().find(|run| run.id == id).cloned() else {
            drop(file);
            if let Some((mut run, task)) = last {
                let open =
                    (run.term.as_deref()).is_some_and(|term| shared.terms.get(term).is_some());
                if run.ended.is_some() || !open {
                    self.tidy(&mut run, Some(&task));
                }
            }
            return;
        };
        let task = file.task(&run.task).cloned();
        if run.ended.is_some()
            && let Some(run) = file.run_mut(id)
        {
            self.tidy(run, task.as_ref());
        }
        file.trim_snaps();
        self.commit(&file);
        drop(file);
        if report {
            self.report(shared, task.as_ref(), &run);
        }
    }

    /// 一次运行结束了，发到通知渠道：没成的、（没有别人替它报的）做完了的。
    pub(super) fn report(&self, shared: &Shared, task: Option<&Task>, run: &Run) {
        // 用户自己停下的，不用告诉他
        if run.stopped {
            return;
        }
        let state = match run.end {
            Some(End::Step) => RunState::StepFailed,
            Some(End::Failed) => RunState::RunFailed,
            Some(End::Timeout) => RunState::Timeout,
            Some(End::Interrupted) => RunState::Interrupted,
            Some(End::Ok) => RunState::Done,
            None => return,
        };
        let about = fr_core::notice::TaskRef {
            id: run.task.clone(),
            name: task.map(|task| task.name.clone()).unwrap_or_default(),
            run: run.id.clone(),
        };
        let text = match (run.reason.is_empty(), run.exit) {
            (false, _) => run.reason.clone(),
            (true, Some(code)) if state.failed() && run.last.is_empty() => {
                tf!("退出码 {code}", code)
            }
            _ => run.last.clone(),
        };
        shared.native.task_ended(about, state, &text);
    }

    // ---------- 停手 ----------

    pub(super) fn halted(&self) -> bool {
        self.halted.load(Ordering::SeqCst)
    }

    /// 常驻进程要退出、换成新程序：在做的步骤停手，等它们停下来。没换成的再 [`Self::go`]。
    pub fn halt(&self) {
        self.halted.store(true, Ordering::SeqCst);
        let since = Instant::now();
        // 刚要开始的一步也叫得停
        while self.going.halt() {
            if since.elapsed() >= HALT_WAIT {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        // 触发器连着叫、合成一次的，盘上写的还是头一次的原因
        let file = self.file.locked();
        if !file.owed.is_empty() {
            self.commit(&file);
        }
    }

    /// 没换成：下一次看时间时接着做。
    pub fn go(&self) {
        self.halted.store(false, Ordering::SeqCst);
    }

    // ---------- 输出 ----------

    /// 第 `ix` 步的输出存在哪。
    fn log(&self, run: &str, ix: usize) -> Arc<Log> {
        let path = self.outputs.join(run).join(format!("{ix}.json"));
        let _ = std::fs::remove_file(&path);
        Log::open(path)
    }

    /// `task.step`：一次运行的第 `index` 步（从 0 数）的输出；没有输出的是空的。
    pub fn output(&self, run: &str, index: usize) -> Result<StepOutput> {
        let known =
            (self.file.locked().runs.iter()).any(|one| one.id == run && index < one.steps.len());
        if !known {
            bail!(fr_core::protocol::ApiError::not_found(tr("没有这一步")));
        }
        let path = self.outputs.join(run).join(format!("{index}.json"));
        Log::flush(&path);
        Ok(std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default())
    }

    /// 常驻进程刚启动：上一个没来得及停下的步骤，命令还在跑的结束掉（Windows 上系统已经结束了）。
    pub(super) fn reap(&self) {
        #[cfg(target_os = "linux")]
        for run in (std::fs::read_dir(&self.outputs).into_iter().flatten()).flatten() {
            for file in (std::fs::read_dir(run.path()).into_iter().flatten()).flatten() {
                let path = file.path();
                // 这次启动后已经在做的不算：「立即运行」可能比头一次看时间还早
                let ours =
                    || (self.going.0.locked()).contains_key(&*run.file_name().to_string_lossy());
                if path.extension().is_some_and(|ext| ext == "pid") && !ours() {
                    crate::launch_env::reap(&path);
                }
            }
        }
    }

    /// 运行记录里已经没有了的，输出也删掉。`kept` 说一次运行还在不在。
    pub(super) fn prune_outputs(&self, kept: impl Fn(&str) -> bool) {
        for entry in (std::fs::read_dir(&self.outputs).into_iter().flatten()).flatten() {
            let run = entry.file_name().to_string_lossy().into_owned();
            // 正在做、还没记下的也留着
            if !kept(&run) && !self.going.0.locked().contains_key(&run) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
}

/// 这一步做完了的样子。
fn finish(at: &mut StepRun, did: &Did, output: bool) {
    let (state, message) = match did {
        Did::Done(done) => (StepState::Ok, done.message.as_str()),
        Did::Skipped(why) => (StepState::Skipped, why.as_str()),
        Did::Failed(why) | Did::Exited(_, why) => (StepState::Failed, why.as_str()),
        Did::Halted => (StepState::Skipped, tr("已取消")),
    };
    at.state = state;
    at.message = first_line(message);
    at.output = output;
    at.seconds = at.started.map(|since| now_secs().saturating_sub(since));
    match did {
        Did::Done(done) => at.url = done.url.clone(),
        Did::Exited(code, _) => at.exit = Some(*code),
        _ => {}
    }
}

/// 新建工作树。没选仓库的不建。
fn tree(site: &Site, step: &Step) -> Did {
    let task = site.task;
    if task.in_task_dir() {
        return Did::Done(Done::default());
    }
    // 命令提示符这样的 shell 里 `opencode run` 收不到提示词：不建
    if task.job.is_none() && task.launch.unreachable_in(shell_kind(&task.shell)) {
        return Did::Failed(tr(tasks::CMD_NO_PROMPT).to_string());
    }
    let name = tasks::worktree_name(&task.name, &site.run.at);
    match crate::worktree::make(&task.repo, &name, step.base(), "") {
        Ok(made) => {
            let setup = (site.shared.workspaces.get()).worktree_of(&task.repo, cfg!(windows));
            let failed = crate::worktree::copy_ignored(
                Path::new(&made.repo),
                Path::new(&made.path),
                &setup.copy,
            );
            crate::worktree::log_failed(&made, &failed);
            let mut last: Vec<&str> = made.path.rsplit(['/', '\\']).take(2).collect();
            last.reverse();
            Did::Done(Done {
                message: last.join("/"),
                made: Some(made),
                ..Done::default()
            })
        }
        Err(err) => Did::Failed(format!("{err:#}")),
    }
}

fn command(site: &Site, step: &Step, cwd: &str, wait: Duration, log: &Log) -> Result<Left> {
    let mut env = vec![(TASK_ENV.to_string(), site.task.id.clone())];
    env.extend(site.env.iter().cloned());
    crate::launch_env::follow(
        step.line(),
        &site.task.shell,
        Path::new(cwd),
        &env,
        Some(&log.path.with_extension("pid")),
        wait,
        || site.stop.load(Ordering::SeqCst),
        |bytes| log.add(bytes),
    )
}

/// 插件带来的一步。
fn plugged(site: &Site, step: &Step, cwd: String, log: &Arc<Log>) -> Did {
    let (task, run) = (site.task, site.run);
    let text = |one: &Option<String>| one.clone().unwrap_or_default();
    let trigger = serde_json::to_value(run.trigger).unwrap_or_default();
    let at = StepAt {
        id: run.id.clone(),
        task: TaskName {
            id: task.id.clone(),
            name: task.name.clone(),
        },
        repo: run.repo.clone(),
        cwd,
        worktree: text(&run.worktree),
        branch: text(&run.branch),
        base: text(&run.base),
        session: text(&run.term),
        program: match site.when {
            When::Before => String::new(),
            When::After => run.program.clone(),
        },
        conversation: text(&run.resume),
        exit: run.exit,
        reply: match site.reply.is_empty() {
            true => run.last.clone(),
            false => site.reply.to_string(),
        },
        trigger: trigger.as_str().unwrap_or_default().to_string(),
        cause: run.cause.clone(),
    };
    let said = {
        let log = log.clone();
        Arc::new(move |text: &str| log.add(text.as_bytes()))
    };
    let done = (site.shared.native).run_step(step, site.when, at, site.stop, said);
    match done {
        _ if site.stop.load(Ordering::SeqCst) => Did::Halted,
        Ok(done) if done.skip => Did::Skipped(done.message),
        Ok(done) => Did::Done(Done {
            message: match done.message.is_empty() {
                true => log.last(),
                false => done.message,
            },
            url: Some(done.url)
                .filter(|url| url.starts_with("https://") || url.starts_with("http://"))
                .unwrap_or_default(),
            env: done.env.into_iter().collect(),
            clean: done.clean,
            made: None,
        }),
        Err(err) => Did::Failed(format!("{err:#}")),
    }
}

/// 工作树现在在哪个提交。
fn head_of(site: &Site) -> Option<String> {
    let dir = site.run.worktree.as_deref()?;
    let out = fr_core::git::run(Path::new(dir), &["rev-parse", "HEAD"]).ok()?;
    Some(String::from_utf8_lossy(&out).trim().to_string())
}

/// 一步的输出：边来边存，只留最后 [`steps::OUTPUT`] 字节。
struct Log {
    path: PathBuf,
    kept: Mutex<Kept>,
}

struct Kept {
    bytes: Vec<u8>,
    /// 前面丢掉了多少字节
    cut: u64,
    saved: Instant,
    /// 有还没存的
    dirty: bool,
}

/// 正在写的几份。
static WRITING: Mutex<Vec<Weak<Log>>> = Mutex::new(Vec::new());

impl Log {
    fn open(path: PathBuf) -> Arc<Log> {
        let log = Arc::new(Log {
            path,
            kept: Mutex::new(Kept {
                bytes: Vec::new(),
                cut: 0,
                saved: Instant::now(),
                dirty: false,
            }),
        });
        let mut all = WRITING.locked();
        all.retain(|one| one.strong_count() > 0);
        all.push(Arc::downgrade(&log));
        log
    }

    /// 有人要读 `path`：写着它的那一份还没存的先存下。写了一句就半天不出声的，不等下一句也读得到。
    fn flush(path: &Path) {
        let all: Vec<Arc<Log>> = (WRITING.locked().iter().filter_map(Weak::upgrade)).collect();
        for log in all.iter().filter(|log| log.path == path) {
            log.save();
        }
    }

    fn add(&self, bytes: &[u8]) {
        let mut kept = self.kept.locked();
        kept.bytes.extend_from_slice(bytes);
        kept.dirty = true;
        if kept.bytes.len() > steps::OUTPUT * 2 {
            kept.trim();
        }
        if kept.saved.elapsed() >= SAVE {
            self.write(&mut kept);
        }
    }

    /// 最后一行有字的。
    fn last(&self) -> String {
        let text = self.kept.locked().text();
        let last = text.lines().rev().find(|line| !line.trim().is_empty());
        first_line(last.unwrap_or_default())
    }

    /// 存下来，返回有没有输出。
    fn save(&self) -> bool {
        let mut kept = self.kept.locked();
        if kept.dirty {
            self.write(&mut kept);
        }
        !kept.text().trim().is_empty()
    }

    fn write(&self, kept: &mut Kept) {
        kept.trim();
        let output = StepOutput {
            output: kept.text(),
            cut: kept.cut,
        };
        // 正在读的不会读到半份
        let draft = self.path.with_extension("tmp");
        let written = (self.path.parent().map_or(Ok(()), std::fs::create_dir_all))
            .and_then(|()| std::fs::write(&draft, serde_json::to_vec(&output)?))
            .and_then(|()| std::fs::rename(&draft, &self.path));
        if let Err(err) = written {
            crate::daemon::log(&format!("Could not save step output: {err}"));
        }
        (kept.saved, kept.dirty) = (Instant::now(), false);
    }
}

impl Kept {
    /// 多的从前面去掉，去到一行的开头。
    fn trim(&mut self) {
        let over = self.bytes.len().saturating_sub(steps::OUTPUT);
        if over == 0 {
            return;
        }
        let at = (self.bytes[over..].iter())
            .position(|byte| *byte == b'\n')
            .map_or(over, |at| over + at + 1);
        self.bytes.drain(..at);
        self.cut += at as u64;
    }

    /// 一行一行解（中间混着别的编码的也不连累别的行），去掉控制序列、原地重写的进度、shell 自己说的话。
    fn text(&self) -> String {
        let mut text = String::new();
        for line in self.bytes.split_inclusive(|byte| *byte == b'\n') {
            let line = crate::launch_env::text_of(line);
            let shown = line.trim_end_matches(['\r', '\n']);
            let shown = shown.rsplit('\r').next().unwrap_or_default();
            let shown = crate::models::strip_ansi(shown);
            if crate::launch_env::noise(&shown) {
                continue;
            }
            text.push_str(&shown);
            if line.ends_with('\n') {
                text.push('\n');
            }
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 输出只留后面_去掉控制序列和原地重写的进度() {
        let dir = std::env::temp_dir().join(format!("kuaid-steps-{}", std::process::id()));
        let one = Log::open(dir.join("r1").join("0.json"));
        one.add("bash: no job control in this shell\n".as_bytes());
        one.add("\u{1b}[32m下载 10%\r下载 100%\u{1b}[0m\r\n".as_bytes());
        // 一个字分两次来
        let word = "好\n".as_bytes();
        one.add(&word[..1]);
        one.add(&word[1..]);
        assert_eq!(one.kept.locked().text(), "下载 100%\n好\n");
        assert_eq!(one.last(), "好");
        assert!(one.save());
        let line = "0123456789".repeat(10) + "\n";
        for _ in 0..steps::OUTPUT / 40 {
            one.add(line.as_bytes());
        }
        assert!(one.save());
        let saved: StepOutput = serde_json::from_slice(&std::fs::read(&one.path).unwrap()).unwrap();
        assert!(saved.output.len() <= steps::OUTPUT && saved.output.starts_with("0123"));
        let total = steps::OUTPUT / 40 * line.len();
        assert!(saved.cut as usize + saved.output.len() >= total);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn 写了一句就不出声的_要读时先存下() {
        let dir = std::env::temp_dir().join(format!("kuaid-steps-quiet-{}", std::process::id()));
        let one = Log::open(dir.join("r1").join("0.json"));
        one.add(b"started\n");
        assert!(!one.path.exists(), "刚开始写，还没到存的时候");
        Log::flush(&dir.join("r1").join("1.json"));
        assert!(!one.path.exists(), "读的是别的");
        Log::flush(&one.path);
        let saved: StepOutput = serde_json::from_slice(&std::fs::read(&one.path).unwrap()).unwrap();
        assert_eq!(saved.output, "started\n");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn 最后一步做完_启动时的任务先清掉了也照样收尾() {
        let mut file = tasks::TaskFile::default();
        let step = |state| StepRun {
            state,
            ..Default::default()
        };
        file.runs.push(Run {
            id: "r1".into(),
            steps: vec![step(StepState::Ok), step(StepState::Waiting)],
            ..Default::default()
        });
        let task = serde_json::json!({
            "id": "t", "name": "t", "prompt": "", "repo": "", "schedule": {"kind": "hourly"},
            "preset": {"id": "", "name": "", "icon": "", "command": ""},
            "launch": {"command": "", "prompt": "arg"},
        });
        file.snaps.push(tasks::Snap {
            run: "r1".into(),
            task: serde_json::from_value(task).unwrap(),
            env: Vec::new(),
            reply: String::new(),
        });
        assert!(matches!(next(&file, "r1"), Next::Step(_, _, 1)));
        file.runs[0].steps[1].state = StepState::Ok;
        file.trim_snaps();
        assert!(file.snap("r1").is_none());
        assert!(matches!(next(&file, "r1"), Next::Over));
        // 还有要做的、不知道是什么
        file.runs[0].steps[1].state = StepState::Waiting;
        assert!(matches!(next(&file, "r1"), Next::Lost));
        assert!(matches!(next(&file, "r2"), Next::Lost));
    }

    #[test]
    fn 同一次运行只有一个线程在做() {
        let going = Going::default();
        let turn = going.enter("r1").unwrap();
        assert!(going.enter("r1").is_none());
        // 停手不是取消
        assert!(going.halt() && turn.stopped() && !turn.cancelled());
        turn.rest(|| false);
        assert!(!turn.stopped());
        assert!(!going.cancel(|run| run == "r2"));
        assert!(going.cancel(|run| run == "r1") && turn.stopped() && turn.cancelled());
        assert!(!turn.seal());
        // 主体开好了：来不及了
        let late = going.enter("r3").unwrap();
        assert!(late.seal() && !going.cancel(|run| run == "r3") && !late.stopped());
        drop(late);
        drop(turn);
        assert!(going.enter("r1").is_some());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn 收拾上次留下的步骤_这次刚起的不动() {
        use crate::term::keep::{alive, stat};
        let dir = crate::files::tests::TempDir::new();
        let tasks = Tasks::new(dir.0.join("tasks.json"));
        let mark = tasks.outputs.join("r1").join("0.pid");
        std::fs::create_dir_all(mark.parent().unwrap()).unwrap();
        let mut cmd = std::process::Command::new("sleep");
        let (tree, _) = fr_core::exec::Tree::spawn(cmd.arg("60")).unwrap();
        let pid = tree.killer().pid().unwrap();
        let (_, started) = stat(pid as i32).unwrap();
        std::fs::write(&mark, format!("{pid} {started}")).unwrap();
        // 头一次看时间以前就点了「立即运行」
        let turn = tasks.going.enter("r1").unwrap();
        tasks.reap();
        assert!(alive(pid as i32, started) && mark.exists());
        drop(turn);
        tasks.reap();
        assert!(!alive(pid as i32, started) && !mark.exists());
        let _ = tree.wait();
    }
}
