//! 终端休眠：什么时候让跑着 AI 程序的终端休眠、怎么恢复（终端那一层见 `crate::term::sleep`）。
//!
//! - 闲置：「常驻进程」设置里开着休眠时每分钟看一次（[`sleep_idle`]）。终端里跑着接得上的 AI 程序
//!   （Claude Code、Codex、OpenCode、Antigravity CLI，认出了会话号），程序闲着（没在干活、没在等人
//!   确认、输入区没有没发的字、没有在跑的命令和子任务，见 [`engaged`]），设置的时长
//!   内没干过活、没人按过回车、没人接着看，就结束程序、留下画面：程序自己起的常驻进程（dev server
//!   这些）跟着结束。标了「不自动休眠」的、在等额度重置
//!   的（`crate::go_on`）、定时任务的、SSH 会话不休眠。
//! - 电脑重启、常驻进程停了：里面跑着 AI 程序的终端照样留着，按休眠（[`on_end`]、[`on_stop`]、
//!   [`recovered`]）。
//! - 恢复：往休眠的终端里输入就开始（[`wake`]）：照原来的 shell 另开一个终端，输入恢复的命令（照开它的
//!   预设、程序用着的配置目录，带上会话号；Claude Code 带上原来的权限模式），程序就绪后换上去，再交出
//!   输入的字。

use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fr_core::i18n::tr;
use fr_core::protocol::{HookState, SleepReason};
use fr_core::task::{Launch, PromptVia};
use fr_core::tf;
use fr_plugin::proto::Ref;

use agent_claude::launch::{native_mode, unified_mode};
use fr_core::program::Program;

use crate::archive::{Recovered, agent_of};
use crate::carry::{For, Line, Way, prepare};
use crate::conn::Shared;
use crate::deliver::{self, Look};
use crate::homes::Used;
use crate::term::{Plan, Procs, Session, Size, Sleep, Snapshot};

/// 没接上时看整个屏幕（恢复时新开的 shell，屏幕上只有输入的命令和程序写的）
const FAILURE_ROWS: usize = 100;
/// 等 shell 的提示符最多多久，到了照样输入（同 `crate::tasks`）
const PROMPT_WAIT: Duration = Duration::from_secs(8);
/// 屏幕这么久没变、光标不在行首，算提示符出来了
const PROMPT_QUIET: Duration = Duration::from_millis(300);
/// 人答完以后屏幕静了这么久，或一直是输入框这么久，再交
const FREE_QUIET: Duration = Duration::from_secs(3);
const FREE_STEADY: Duration = Duration::from_secs(8);
/// 插件这么久还认不出画面，字放进去、不按回车
const UNSEEN_WAIT: Duration = Duration::from_secs(10);

/// 常驻进程启动时：休眠的终端存在哪、点「继续」时恢复；读回存着的。
pub fn start(shared: &Arc<Shared>) {
    shared
        .terms
        .set_sleep_dir(crate::dirs::kuai_root().join("asleep"));
    let weak = Arc::downgrade(shared);
    shared
        .terms
        .on_wake(Box::new(move |dormant| match weak.upgrade() {
            Some(shared) => wake(&shared, dormant),
            None => cancel(&dormant),
        }));
    let restored = shared.terms.restore_asleep();
    if restored > 0 {
        crate::daemon::log(&format!("Restored {restored} suspended terminals"));
    }
}

/// 休眠：多久看一次、设置里的一分钟实际多长。测试设 `FR_KUAID_SLEEP_FAST`：0.3 秒看一次，一分钟算一秒。
pub(crate) fn timing() -> (Duration, Duration) {
    static TIMING: std::sync::OnceLock<(Duration, Duration)> = std::sync::OnceLock::new();
    *TIMING.get_or_init(|| match std::env::var_os("FR_KUAID_SLEEP_FAST") {
        Some(_) => (Duration::from_millis(300), Duration::from_secs(1)),
        None => (Duration::from_secs(60), Duration::from_secs(60)),
    })
}

/// 起休眠闲置终端的线程（常驻进程启动时）：照「常驻进程」里的设置（[`fr_core::store::Store::sleep_off`]、
/// [`fr_core::store::Store::sleep_minutes`]），每分钟看一次。
pub fn start_idle(shared: &Arc<Shared>) {
    let weak = Arc::downgrade(shared);
    let _ = std::thread::Builder::new()
        .name("kuaid-sleep".into())
        .spawn(move || {
            let (tick, minute) = timing();
            loop {
                std::thread::sleep(tick);
                let Some(shared) = weak.upgrade() else {
                    return;
                };
                let store = shared.workspaces.get();
                if !store.sleep_off {
                    let minutes = store.sleep_minutes();
                    sleep_idle(&shared, minute * minutes, minutes);
                }
            }
        });
}

/// 休眠闲置的 AI 终端（见模块说明）：`after` 以内没干过活、没人按过回车、没人看过的。`minutes` 是设置
/// 里的闲置时长，写进日志。返回休眠了几个。
pub fn sleep_idle(shared: &Shared, after: Duration, minutes: u32) -> usize {
    let mut procs = None;
    let mut slept = 0;
    for session in shared.terms.all() {
        let Some(plan) = idle_plan(shared, &session, after, &mut procs) else {
            continue;
        };
        let freed = plan.freed;
        // 量的时候有人接上来了、又动过了：作罢（结束程序前在登记表的锁里再核对一遍）
        if !session.watched()
            && (shared.terms)
                .put_to_sleep(&session, plan, Sleep::Idle(after))
                .is_some()
        {
            let size = freed.map(fr_core::files::human_size).unwrap_or_default();
            crate::daemon::log(&format!(
                "Suspended terminal {} after {minutes} min of inactivity {size}",
                session.id
            ));
            slept += 1;
        }
    }
    slept
}

/// 马上休眠（右键「休眠」、`kuai session sleep`）：不看闲了多久、有没有人在看，别的同闲置休眠（见
/// [`idle_plan`]）。休眠不了回原因（给人看的一句）。
pub fn sleep_now(shared: &Shared, session: &Session) -> Result<(), String> {
    use fr_core::i18n::tr;
    if session.asleep().is_some() {
        return Ok(());
    }
    if session.ssh.is_some() || shared.tasks.owns(session) {
        return Err(tr("此会话不能休眠。").to_string());
    }
    let unknown = || tr("未识别出可继续的 AI 程序会话，无法休眠。").to_string();
    let procs = Procs::take();
    let agent = resumable(shared, session, &procs).ok_or_else(unknown)?;
    let (running, status) = shared.archive.agent_state(session);
    if !session.glance().alive || !running {
        return Err(unknown());
    }
    // 连着对话的照对话现在的状态：登记的状态是上一轮看的，刚回答完的那几秒还是「等确认」
    let status = match shared.native.status(&session.id) {
        Some(fr_core::agent::Status::Waiting) => Some("waiting".to_string()),
        Some(fr_core::agent::Status::Running) => Some("busy".to_string()),
        Some(fr_core::agent::Status::Idle) => Some("idle".to_string()),
        _ => status,
    };
    match session.hook_state() {
        Some(HookState::Asking) => return Err(tr("AI 正在等待确认，无法休眠。").to_string()),
        Some(HookState::Working) => return Err(tr("AI 正在工作，无法休眠。").to_string()),
        _ => {}
    }
    // Claude Code 登记的状态：等确认时是 waiting（没装上钩子时只有它报）
    if status.as_deref() == Some("waiting") {
        return Err(tr("AI 正在等待确认，无法休眠。").to_string());
    }
    if status.is_some_and(|status| status != "idle") || session.shows_busy() {
        return Err(tr("AI 正在工作，无法休眠。").to_string());
    }
    if has_draft(shared, session) {
        return Err(tr("输入区有未发送的文字，无法休眠。").to_string());
    }
    let shell = session.shell_pid().ok_or_else(unknown)?;
    if !runs(session, &procs, &agent.program) {
        return Err(unknown());
    }
    // 休眠会连它们一起结束
    if unfinished(shared, session, &procs) || leaves_running(&procs, shell) {
        return Err(tr("终端中有命令在运行，无法休眠。").to_string());
    }
    let freed = freed_of(session, &procs, shell);
    let mode = mode_of(shared, session, &agent.program);
    let plan = plan_for(
        shared,
        (session.id.as_str(), session.created_at()),
        agent,
        mode.as_deref(),
        SleepReason::Idle,
        freed,
    )
    .ok_or_else(unknown)?;
    match shared.terms.put_to_sleep(session, plan, Sleep::Now) {
        Some(_) => {
            let size = freed.map(fr_core::files::human_size).unwrap_or_default();
            crate::daemon::log(&format!(
                "Manually suspended terminal {} {size}",
                session.id
            ));
            Ok(())
        }
        None => Err(tr("无法保存终端画面，未休眠。").to_string()),
    }
}

/// 会话 `session` 闲着够久、能休眠时，恢复要用的（见 [`sleep_idle`]）。
fn idle_plan(
    shared: &Shared,
    session: &Session,
    after: Duration,
    procs: &mut Option<Procs>,
) -> Option<Plan> {
    if session.asleep().is_some()
        || session.discarded()
        || session.ssh.is_some()
        || shared.tasks.owns(session)
        || (shared.terms.names()).no_sleep(&session.id, session.created_at())
        || crate::go_on::waiting(shared, session)
        || shared.mail.busy(&session.id)
    {
        return None;
    }
    // 开着的（有客户端接着）不休眠
    if session.watched() {
        return None;
    }
    let glance = session.glance();
    // 还没干过活的不休眠
    let still = glance.work.and(glance.still()).filter(|_| glance.alive)?;
    let procs = procs.get_or_insert_with(Procs::take);
    // 没到时长的也要看：命令停了多久从最后一次看到算起
    if engaged(shared, session, procs) {
        session.stir();
        return None;
    }
    let long = |ago: Option<Duration>| ago.is_none_or(|ago| ago >= after);
    if still < after || !long(glance.entered) || !long(glance.viewed) {
        return None;
    }
    let agent = resumable(shared, session, procs)?;
    let (running, status) = shared.archive.agent_state(session);
    // Claude Code 登记着在忙、在等人确认的不动
    if !running || status.is_some_and(|status| status != "idle") {
        return None;
    }
    if matches!(
        session.hook_state(),
        Some(HookState::Working | HookState::Asking)
    ) || session.shows_busy()
        || has_draft(shared, session)
    {
        return None;
    }
    let shell = session.shell_pid()?;
    // 在跑的命令上面看过了。程序自己起的常驻进程不算
    if !runs(session, procs, &agent.program) || leaves_running(procs, shell) {
        return None;
    }
    let freed = freed_of(session, procs, shell);
    let id = (session.id.as_str(), session.created_at());
    let mode = mode_of(shared, session, &agent.program);
    plan_for(shared, id, agent, mode.as_deref(), SleepReason::Idle, freed)
}

/// 会话里的 AI 程序没闲着，这一轮答完了的也算：下面有命令在跑、它自己登记着在忙、照对话的记录还有没完的
/// （子任务、后台命令）。三样要一起看，各有看不到的：
///
/// - 进程看不到运行环境里的命令、OpenCode 的后台服务替它跑的命令、只等模型回话的子任务；
/// - 登记的状态只有 Claude Code 有，是归档上一轮看的，慢几秒；
/// - 没连着对话的没有记录可看，Codex 的记录里没写哪条命令还在后台跑。
///
/// 停下来等人确认的不算。
pub(crate) fn engaged(shared: &Shared, session: &Session, procs: &Procs) -> bool {
    let busy = |status: String| !matches!(&status[..], "idle" | "waiting");
    unfinished(shared, session, procs) || (shared.archive.agent_state(session).1).is_some_and(busy)
}

/// [`engaged`] 里照现在看的两样。刚答完就手动休眠的只看它们：登记的状态那时还是「在忙」。
fn unfinished(shared: &Shared, session: &Session, procs: &Procs) -> bool {
    session.commands_in(procs) || shared.native.behind(&session.id)
}

/// 休眠能腾出多少内存；在运行环境里的量不到。
fn freed_of(session: &Session, procs: &Procs, shell: u32) -> Option<u64> {
    match session.inside(procs) {
        Some(_) => None,
        None => crate::term::tree_memory(procs, shell),
    }
}

/// 终端里认出的、接得上的 AI 程序：恢复时照它拼命令（见 [`plan_for`]）。
struct Agent {
    /// 程序名（`claude` 这样）
    program: String,
    /// 会话号
    resume: String,
    /// 程序实际的工作目录；查不到是 None
    dir: Option<String>,
    /// 用着哪几个目录（哪个账号）；查不到是 None
    used: Option<Used>,
    /// 对话的标题
    title: String,
}

/// 终端里认出的 AI 程序：接得上的才有（见 [`resumes`]）。用着哪个账号照它的进程，进程没了的照上一轮记的。
fn resumable(shared: &Shared, session: &Session, procs: &Procs) -> Option<Agent> {
    let (program, resume) = shared.resume_of(session)?;
    let resume = resume.filter(|id| fr_core::claude_code::valid_session(id))?;
    if !resumes(&program) {
        return None;
    }
    let now = || {
        let program = Program::by_bin(&program)?;
        let pid = crate::term::find_program(procs, session.shell_pid()?, program)?;
        Used::of(program, pid, &crate::term::process_args(pid))
    };
    Some(Agent {
        dir: shared.archive.agent_dir(session),
        used: now().or_else(|| shared.archive.agent_used(session)),
        title: shared.archive.talk_title(session),
        program,
        resume,
    })
}

/// 醒着的终端里认得出、接得上的 AI 程序：照休眠时的算法算出恢复要用的（读它的对话记录用，见
/// `crate::mentions`）。认不出是 None。
pub(crate) fn live_plan(shared: &Shared, session: &Session) -> Option<Plan> {
    let agent = resumable(shared, session, &Procs::take())?;
    plan_for(
        shared,
        (session.id.as_str(), session.created_at()),
        agent,
        None,
        SleepReason::Idle,
        None,
    )
}

/// 输入区里有没发出去的字：连着对话的照它的 agent 实现认的画面说（程序给的灰字建议不算），别的照屏幕
/// 和按键猜（[`Session::has_draft`]）。
pub(crate) fn has_draft(shared: &Shared, session: &Session) -> bool {
    shared.native.stuck(&session.id) == Some(true)
        || (shared.native.draft(&session.id)).unwrap_or_else(|| session.has_draft())
}

/// 程序 `program` 接得上：程序表写了怎么按会话号继续（[`fr_core::program::Resume`]）。
fn resumes(program: &str) -> bool {
    Program::by_bin(program).is_some_and(|program| program.term.resume.is_some())
}

/// `program` 正在 `session` 里跑。
fn runs(session: &Session, procs: &Procs, program: &str) -> bool {
    (session.running(procs).iter()).any(|name| agent_of(name).is_some_and(|p| p.bin() == program))
}

/// 休眠结束整个终端，会连这些一起结束，AI 程序闲着也不休眠：
///
/// - AI 程序的后台服务（`opencode serve --service`、`agy server run`）：第一个用到它的拉起、挂在那个终端
///   下面，别的共用；
/// - 用 `nohup` 这样留在后台的命令（[`crate::term::left_running`]）。
fn leaves_running(procs: &Procs, shell: u32) -> bool {
    (crate::term::descendants(procs, shell).into_iter())
        .any(|pid| crate::term::is_service(procs, pid))
        || crate::term::left_running(procs, shell)
}

/// 终端的程序结束时（[`crate::archive::Archive::ended`]，`code` 是退出码）：终端是被结束的（电脑重启、
/// 注销，见 [`killed`]）、上一轮看的时候里面接得上的 AI 程序还在跑，按休眠留着。返回留着了没有。
pub fn on_end(shared: &Shared, session: &Session, code: Option<i32>) -> bool {
    if !killed(code) || session.asleep().is_some() || session.ssh.is_some() {
        return false;
    }
    let Some(agent) = resumable(shared, session, &Procs::take()) else {
        return false;
    };
    if !shared.archive.agent_state(session).0 {
        return false;
    }
    let id = (session.id.as_str(), session.created_at());
    let mode = mode_of(shared, session, &agent.program);
    let Some(plan) = plan_for(
        shared,
        id,
        agent,
        mode.as_deref(),
        SleepReason::Restart,
        None,
    ) else {
        return false;
    };
    let kept = (shared.terms)
        .put_to_sleep(session, plan, Sleep::Gone)
        .is_some();
    if kept {
        crate::daemon::log(&format!(
            "Terminal {} ended, keeping it suspended",
            session.id
        ));
    }
    kept
}

/// 退出码说明终端是被结束的，不是在里面输入了 `exit`、程序自己退出：没有退出码（Linux 上是被信号
/// 结束的，Windows 上是托管进程没了），或者 Windows 注销、关机时结束进程留下的。
fn killed(code: Option<i32>) -> bool {
    // DBG_TERMINATE_PROCESS（注销、关机时结束）、STATUS_CONTROL_C_EXIT（控制台被关）
    const WINDOWS: [u32; 2] = [0x4001_0004, 0xC000_013A];
    match code {
        None => true,
        Some(code) => cfg!(windows) && WINDOWS.contains(&(code as u32)),
    }
}

/// 常驻进程要停了（[`crate::archive::Archive::stop_all`]）：里面正跑着接得上的 AI 程序的终端存成休眠的，
/// 下次启动读回来。返回存了没有（存不下的调用的照常归档）。
pub fn on_stop(shared: &Shared, session: &Session) -> bool {
    if session.ssh.is_some() {
        return false;
    }
    let procs = Procs::take();
    let Some(agent) = resumable(shared, session, &procs) else {
        return false;
    };
    if !runs(session, &procs, &agent.program) {
        return false;
    }
    let id = (session.id.as_str(), session.created_at());
    let mode = mode_of(shared, session, &agent.program);
    let Some(plan) = plan_for(
        shared,
        id,
        agent,
        mode.as_deref(),
        SleepReason::Restart,
        None,
    ) else {
        return false;
    };
    match shared.terms.save_asleep(session, &plan) {
        Ok(()) => true,
        Err(err) => {
            crate::daemon::log(&format!(
                "Could not save suspended terminal {}, archiving instead: {err:#}",
                session.id
            ));
            false
        }
    }
}

/// 常驻进程意外退出前在跑、里面跑着 AI 程序的终端（[`crate::archive::Archive::recover`]）：按休眠放回
/// 登记表。旧的对话会话接到终端上（见 `crate::old_chats`）也用它。不知道权限模式的，照存下的画面上状态行写的。
/// 返回放回去了没有（没放的照旧归档）。
pub fn recovered(shared: &Shared, recovered: Recovered) -> bool {
    let Recovered {
        term,
        key,
        cwd,
        created,
        cols,
        rows,
        program,
        resume,
        dir,
        used,
        dump,
        work,
        mode,
        title,
    } = recovered;
    if !resumes(&program) || !fr_core::claude_code::valid_session(&resume) {
        return false;
    }
    let size = match (cols, rows) {
        (0, _) | (_, 0) => Size::new(120, 36),
        _ => Size::new(cols, rows),
    };
    let Some(plan) = plan_for(
        shared,
        (&term, created),
        Agent {
            program,
            resume,
            dir,
            used,
            title,
        },
        (mode.as_deref()).or_else(|| unified_mode(crate::term::dump_claude_mode(&dump, size)?)),
        SleepReason::Restart,
        None,
    ) else {
        return false;
    };
    let snapshot = Snapshot {
        id: term,
        key,
        cwd,
        created,
        size,
        dump,
        marks: Vec::new(),
        work,
    };
    shared.terms.put_asleep(snapshot, plan).is_some()
}

/// 休眠前状态行上的权限模式（统一的编号）：连着对话的照它认的画面，没连着的只认 Claude Code。读不出是 None。
fn mode_of(shared: &Shared, session: &Session, program: &str) -> Option<String> {
    (shared.native.mode(&session.id)).or_else(|| {
        let claude = Program::by_bin(program) == Some(Program::CLAUDE);
        let mode = session.claude_mode().filter(|_| claude)?;
        unified_mode(mode).map(str::to_string)
    })
}

/// 恢复要用的：照哪条命令开见 [`crate::homes::start_of`]，去掉原来的「继续」参数，带上会话号、休眠前的权限模式
/// `mode`。`id`：会话编号和开出来的时刻。
fn plan_for(
    shared: &Shared,
    id: (&str, u64),
    agent: Agent,
    mode: Option<&str>,
    reason: SleepReason,
    freed: Option<u64>,
) -> Option<Plan> {
    let Agent {
        program,
        resume,
        dir,
        used,
        title,
    } = agent;
    let own = shared.terms.names().start(id.0, id.1);
    let base = crate::homes::start_of(own, &program, used.as_ref(), &shared.presets())
        .map_or_else(|| program.clone(), |start| start.command);
    let command = fr_core::preset::resume_command("", &program, &base, &resume)?;
    let command = carry(&program, command, mode);
    Some(Plan {
        program,
        resume,
        command,
        mode: mode.unwrap_or_default().to_string(),
        cwd: dir,
        used,
        title,
        linked: shared.native.term_resume(id.0).is_some(),
        reason,
        freed,
        at: unix_now(),
    })
}

/// 恢复 `program` 的命令 `command` 带上权限模式 `mode`（统一的编号）。
fn carry(program: &str, command: String, mode: Option<&str>) -> String {
    match Program::by_bin(program) {
        Some(program) if program == Program::CLAUDE => {
            with_mode(&command, mode.and_then(native_mode))
        }
        Some(program) => start_as(program, &command, mode),
        None => command,
    }
}

/// 归档 `info`「继续」的命令 `command`（带着会话号）带上归档时的权限模式，同休眠恢复的；没记下的照原样。`dir`、
/// `shell`：开在哪个目录、哪个 shell 里。`boxed`：放进运行环境里的不请插件拼。
pub fn keep_mode(
    shared: &Shared,
    info: &fr_core::protocol::Archived,
    command: &str,
    dir: &str,
    shell: &[String],
    boxed: bool,
) -> String {
    let resume = info.resume.as_deref().unwrap_or_default();
    if info.mode.is_empty() || resume.is_empty() {
        return command.to_string();
    }
    let ask = Spell {
        term: &info.id,
        program: &info.program,
        command,
        resume,
        dir,
        shell,
        mode: &info.mode,
    };
    (!boxed)
        .then(|| by_plugin(shared, &ask))
        .flatten()
        .unwrap_or_else(|| carry(&info.program, command.to_string(), Some(&info.mode)))
}

/// 别家恢复的命令 `command` 带上权限模式 `mode`：照程序表里的参数，没有对应的去掉命令里原来写的。插件在的恢复时重拼
/// 一遍（[`by_plugin`]）。
fn start_as(program: Program, command: &str, mode: Option<&str>) -> String {
    use fr_core::task::{Confirm, with_confirm, without_confirm};
    let Some(mode) = mode else {
        return command.to_string();
    };
    match (Confirm::CHOICES.into_iter()).find(|one| program.mode_of(*one) == Some(mode)) {
        Some(confirm) => with_confirm(program, command, confirm),
        None => without_confirm(program, command),
    }
}

/// 要请插件拼的恢复命令：终端（归档）的编号、哪家、照哪条命令、接哪个对话、开在哪个目录、哪个 shell 里、哪种权限
/// 模式。
struct Spell<'a> {
    term: &'a str,
    program: &'a str,
    command: &'a str,
    resume: &'a str,
    dir: &'a str,
    shell: &'a [String],
    mode: &'a str,
}

/// 恢复的命令请插件照「继续对话」拼，带上休眠前的权限模式：有的写法只有它知道（Antigravity 的「每次询问」没有参数，要
/// 另给一份设置；不给的过几秒自己变成「自动」）。拼不了的（Claude Code 见 [`with_mode`]）是 None，照存下的。
fn by_plugin(shared: &Shared, ask: &Spell) -> Option<String> {
    let program = Program::by_bin(ask.program).filter(|program| *program != Program::CLAUDE)?;
    let native = &shared.native;
    if ask.mode.is_empty() || !native.turns_mode(program) {
        return None;
    }
    let base = fr_core::preset::without_resume(program, ask.command);
    let base = fr_core::task::without_confirm(program, base.trim());
    let options = BTreeMap::from([("mode".to_string(), ask.mode.into())]);
    let conversation = Ref {
        program: program.id.to_string(),
        conversation: ask.resume.to_string(),
        ..Ref::default()
    };
    let made = (native.plan(
        program.id,
        &base,
        ask.dir,
        options.clone(),
        Some(conversation),
    ))
    .inspect_err(|err| {
        crate::daemon::log(&format!(
            "Plugin could not build resume command for terminal {}: {err:#}",
            ask.term
        ));
    })
    .ok()
    .filter(|made| crate::native::runners::unmet(made, &options, true).is_none())?;
    let args = (crate::tasks::shell_kind(ask.shell).args_line(made.argv.get(1..)?)).ok()?;
    Some(format!("{base} {args}"))
}

/// Claude Code 恢复的命令 `command` 带上休眠前的权限模式 `mode`：只认输入框下面状态行上写的（见
/// [`fr_core::term_text::claude_mode`]，回答、工具输出里的字不算）。读不出（`None`，确认框、菜单开着）
/// 照命令原样；命令里写了别的换成读出的。写了 `--dangerously-skip-permissions`、休眠前换成了别的模式的，恢复
/// 后仍能换回去；换成「规划」的不带：能换到「完全访问」的，规划时也不拦。
fn with_mode(command: &str, mode: Option<&str>) -> String {
    const SKIP: &str = "--dangerously-skip-permissions";
    let Some(mode) = mode else {
        return command.to_string();
    };
    let skips = (fr_core::task::word_spans(command).iter()).any(|(_, _, word)| word == SKIP);
    let bare = fr_core::task::without_confirm(Program::CLAUDE, command);
    match (skips, mode) {
        (true, "bypassPermissions") => format!("{bare} {SKIP}"),
        (true, "plan") => format!("{bare} --permission-mode plan"),
        (true, _) => {
            format!("{bare} --allow-dangerously-skip-permissions --permission-mode {mode}")
        }
        (false, _) => format!("{bare} --permission-mode {mode}"),
    }
}

/// 往休眠的终端 `dormant` 里输入了（[`crate::term::Registry::on_wake`]）：在别的线程里恢复。
pub fn wake(shared: &Arc<Shared>, dormant: Arc<Session>) {
    let weak = Arc::downgrade(shared);
    let woken = dormant.clone();
    let spawned = std::thread::Builder::new()
        .name("kuaid-wake".into())
        .spawn(move || match weak.upgrade() {
            Some(shared) => wake_now(&shared, &woken),
            None => cancel(&woken),
        });
    if spawned.is_err() {
        cancel(&dormant);
    }
}

/// 没人管恢复了（常驻进程在退出）：不再算在恢复。
fn cancel(dormant: &Session) {
    if let Some(asleep) = dormant.asleep() {
        asleep.wake_cancelled();
    }
}

fn wake_now(shared: &Shared, dormant: &Arc<Session>) {
    let Some(asleep) = dormant.asleep() else {
        return;
    };
    let mut plan = asleep.plan.clone();
    let boxed = match box_again(shared, dormant, &plan) {
        Ok(boxed) => boxed,
        Err(err) => {
            let why = format!("{err:#}");
            crate::daemon::log(&format!("Could not resume terminal {}: {why}", dormant.id));
            shared.terms.wake_failed(dormant, None, why);
            return;
        }
    };
    if boxed.is_none() {
        let shell = (shared.terms.names()).shell(&dormant.id, dormant.created_at());
        let ask = Spell {
            term: &dormant.id,
            program: &plan.program,
            command: &plan.command,
            resume: &plan.resume,
            dir: plan.cwd.as_deref().unwrap_or(&dormant.cwd),
            shell: &shell,
            mode: &plan.mode,
        };
        if let Some(command) = by_plugin(shared, &ask) {
            plan.command = command;
        }
    }
    let mut env: Vec<(String, String)> =
        (boxed.iter().flat_map(|boxed| boxed.env.iter().cloned())).collect();
    // 终端里的 ssh 用连接转发过来的 ssh-agent（Linux 上常驻进程给它的固定地址，见 `term_env`）
    if !cfg!(windows) {
        let sock = crate::sshx::run_dir().join("auth.sock");
        if sock.exists() {
            env.push((
                "SSH_AUTH_SOCK".to_string(),
                sock.to_string_lossy().into_owned(),
            ));
        }
    }
    // 换上去以前留着：升级交接等它
    let (woke, waking) = match shared.terms.wake_begin(dormant, env) {
        Ok(begun) => begun,
        Err(_) if shared.terms.opens_held() => return shared.terms.wake_later(dormant, None),
        Err(err) => {
            let why = format!("{err:#}");
            crate::daemon::log(&format!("Could not resume terminal {}: {why}", dormant.id));
            shared.terms.wake_failed(dormant, None, why);
            return;
        }
    };
    // 换上去以前终端表里还没有 `woke`：不占着就当没用上、请插件收拾了
    let _held = boxed.inspect(|boxed| woke.wrap(boxed.wrapped.clone(), &boxed.picked.label));
    let program = Program::by_bin(&plan.program);
    if program.is_some_and(|program| shared.native.proves(program, &plan.mode)) {
        woke.prove(&plan.mode);
    }
    match bring_up(shared, &woke, &plan) {
        Came::Later => {
            crate::daemon::log(&format!(
                "Deferring resume of terminal {} until after update",
                dormant.id
            ));
            shared.terms.wake_later(dormant, Some(&woke));
        }
        came @ (Came::Ready | Came::Busy) => {
            let ready = matches!(came, Came::Ready);
            if ready {
                shared.terms.wake_quiet(dormant, &woke);
            }
            if !shared.terms.wake_done(dormant, &woke) {
                return;
            }
            crate::daemon::log(&format!(
                "Resumed terminal {} ({})",
                dormant.id, plan.program
            ));
            drop(waking);
            // 输入的字原样交出去；只按了回车的不交（回车只是叫醒它）。不在输入框了的不交：字会落进确认框、
            // 退出后的 shell 里
            let (text, enter) = asleep.take_typed();
            let press = match ready {
                true => Some(true),
                // 停在别的框上：没有要交的就不等人答完
                false if text.is_empty() => return,
                false => free(shared, &woke, &plan.program),
            };
            // 权限比休眠前宽松、换不回去的不替人按回车
            let press = press.map(|press| same_mode(shared, &woke, &plan) && press);
            if text.is_empty() {
                return;
            }
            let hand = |press: bool| {
                let (program, enter) = (Some(plan.program.as_str()), enter && press);
                deliver::deliver(&woke, program, &text, enter, deliver::Via::Typed)
            };
            if !press.is_some_and(hand) {
                crate::daemon::log(&format!(
                    "Program not ready after resuming terminal {}, input withheld",
                    dormant.id
                ));
            }
        }
        Came::Failed(why) => {
            crate::daemon::log(&format!("Failed to resume terminal {}: {why}", dormant.id));
            shared.terms.wake_failed(dormant, Some(&woke), why);
        }
    }
}

/// 恢复好了：比休眠前宽松的（包装脚本里写着跳过确认）换回去，换不回去是假。更严的不管：命令里写着休眠前那种，
/// Antigravity 要过几秒才变成「自动」，这时替它按键反倒停在别的上。恢复以后人自己换过的也不管。
fn same_mode(shared: &Shared, woke: &Session, plan: &Plan) -> bool {
    if woke.unproven().is_none() {
        return true;
    }
    let mut eye = deliver::eye(&shared.native, Some(&plan.program));
    let loose = (shared.native).too_loose(woke, eye.as_mut(), || woke.unproven())
        // 替它换的这一会儿人自己换过了
        && woke.unproven().is_some();
    if loose {
        crate::daemon::log(&format!(
            "Permissions are less restrictive after resuming terminal {} ({}). Input was not submitted",
            woke.id, plan.mode
        ));
    }
    !loose
}

/// 换上去时程序还没就绪（要登录、在问什么、还在干活）：等人答完、它停在输入框上，好把休眠时输入的字交给它。返回按不按
/// 回车：插件认不出这一屏的不按，免得替人选了框里的默认项。人答完又自己打了字的、程序退出了的、要换成新程序了的不交。
fn free(shared: &Shared, woke: &Session, program: &str) -> Option<bool> {
    let sees = Program::by_bin(program).is_some_and(|program| shared.native.sees(program));
    let start = Instant::now();
    let (mut asked, mut keys, mut since) = (true, 0, start);
    // 同新建对话的第一句话
    while start.elapsed() < deliver::ANSWER_WAIT {
        std::thread::sleep(Duration::from_millis(200));
        let running = deliver::runs(woke, &Procs::take(), Some(program));
        if shared.terms.opens_held() || !running {
            return None;
        }
        let asks = deliver::asks(woke);
        // 答的时候按的键，连同让框消失的那一下，不算自己打字
        if asks || std::mem::replace(&mut asked, asks) {
            (keys, since) = (woke.keystrokes(), Instant::now());
        } else if woke.keystrokes() != keys {
            return None;
        } else if deliver::busy(woke) {
            since = Instant::now();
        }
        asked = asks;
        let quiet = (woke.glance().quiet).is_some_and(|quiet| quiet >= FREE_QUIET);
        let steady = since.elapsed();
        match woke.posing() {
            None if sees && steady >= UNSEEN_WAIT => return Some(false),
            None if sees => {}
            _ if steady >= FREE_STEADY || steady >= FREE_QUIET && quiet => return Some(true),
            _ => {}
        }
    }
    None
}

/// 原来在运行环境里的，恢复的命令重新请插件包一次；不在的是 None。
fn box_again(
    shared: &Shared,
    dormant: &Session,
    plan: &Plan,
) -> anyhow::Result<Option<crate::native::runners::Boxed>> {
    let start = dormant.start().unwrap_or_default();
    let Some(picked) = fr_core::runners::chosen(start.runner.as_ref(), None) else {
        return Ok(None);
    };
    let cwd = (plan.cwd.as_deref())
        .filter(|dir| std::path::Path::new(dir).is_dir())
        .unwrap_or(&dormant.cwd);
    let want = crate::native::runners::Want {
        picked,
        command: &plan.command,
        program: Program::by_bin(&plan.program),
        env: (crate::launch_env::lift(&plan.command).into_iter()).collect(),
        cwd,
        tty: true,
        ..Default::default()
    };
    shared.native.wrap(want).map(Some)
}

/// 恢复得怎样了。
enum Came {
    Ready,
    /// 停在要人答的框上、等到最后还在忙、插件认不出这一屏：换上去让人看到，不算就绪
    Busy,
    /// 没接上，原因（程序在屏幕上写的）
    Failed(String),
    /// 正要换成新程序：不等了，新程序接着恢复
    Later,
}

/// 在恢复的终端 `woke` 里输入恢复的命令，等程序就绪（[`deliver::wait_ready`]）。
fn bring_up(shared: &Shared, woke: &Arc<Session>, plan: &Plan) -> Came {
    let held = || shared.terms.opens_held();
    let shell = (shared.terms.names()).shell(&woke.id, woke.created_at());
    let shell = crate::tasks::shell_kind(&shell);
    // 和新开时一样：设了代理、还没就绪时先等（列表里写着在等，能取消），等完再拼命令
    let opened = crate::proxy::current();
    match woke.wait_launch(&plan.program, None, held) {
        crate::proxy::Waited::Ready => {}
        crate::proxy::Waited::Cancelled if held() => return Came::Later,
        crate::proxy::Waited::Cancelled => return Came::Failed(tr("已取消").to_string()),
        crate::proxy::Waited::TimedOut(proxy) => {
            return Came::Failed(crate::proxy::timed_out(&proxy));
        }
    }
    // 和新开时一样带上该带的
    let launch = Launch {
        command: plan.command.clone(),
        prompt: PromptVia::Paste,
        prompt_flag: String::new(),
        exits: false,
    };
    let dir = plan.cwd.as_deref().unwrap_or(&woke.cwd);
    // 等的时候改了代理：shell 里还是开的时候那份，先换成现在的
    let prefix = crate::proxy::env_prefix(opened.as_ref(), shell);
    let line = match woke.wrapped() {
        // 运行环境包好的（刚重新包过）照原样
        Some(wrapped) => match Line::wrapped(&wrapped.outer, shell, &prefix) {
            Ok(line) => line,
            Err(word) => {
                return Came::Failed(tf!(
                    "无法在此主机的 shell 中原样传入参数 {word}。请将命令写成一行。",
                    word
                ));
            }
        },
        None => {
            let way = match plan.linked {
                true => Way::Linked,
                false => Way::Own,
            };
            // 配置目录开终端时设进去了（见 `Registry::wake_begin`）
            let lifted = crate::launch_env::lift(&plan.command);
            prepare(&launch, dir, way, For::Term(&woke.id)).line(shell, true, &lifted, &prefix)
        }
    };
    let begun = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(100));
        let glance = woke.glance();
        if !glance.alive {
            return Came::Failed(failure(woke, plan));
        }
        if held() {
            return Came::Later;
        }
        let prompt = glance.quiet.is_some_and(|quiet| quiet >= PROMPT_QUIET)
            && glance.column.is_some_and(|column| column > 0);
        if prompt || begun.elapsed() >= PROMPT_WAIT {
            break;
        }
    }
    woke.input(line.keys());
    // 停在要人答的框上（要登录、问信不信任目录、恢复前问要不要压缩）的不等到最后，停在输入框上的也不等满。画面由插件认的
    // 问它；程序自己说在等人的马上算
    let mut eye = deliver::eye(&shared.native, Some(&plan.program));
    // 插件认没认出来；没有插件认、只能连着对话认的（OpenCode）是 None
    let known = Cell::new(None);
    let look = || {
        let seen = eye.as_mut().and_then(|eye| eye.look(woke));
        known.set(seen.map(|(posing, _)| posing.is_some()));
        let (posing, steady) = match seen {
            Some((posing, steady)) => (posing, steady >= deliver::STEADY),
            None => {
                let quiet = (woke.glance().quiet).is_some_and(|quiet| quiet >= deliver::STEADY);
                (None, quiet)
            }
        };
        let told = woke.hook_state() == Some(HookState::Asking);
        if held() || told || steady && deliver::asks(woke) {
            return Look::Stop;
        }
        match steady && posing == Some(false) {
            true => Look::Input,
            false => Look::Wait,
        }
    };
    let begun = Instant::now();
    match deliver::wait_ready(woke, Some(&plan.program), begun, Duration::ZERO, look) {
        deliver::Up::Ready if known.get() == Some(false) => Came::Busy,
        deliver::Up::Ready => Came::Ready,
        deliver::Up::Busy => Came::Busy,
        deliver::Up::Gone => Came::Failed(failure(woke, plan)),
        deliver::Up::Stopped if held() => Came::Later,
        deliver::Up::Stopped => Came::Busy,
    }
}

/// 没接上时程序写的：输入的命令以后、新的提示符以前的头三行（报错的要点在前面，后面多是出错的位置、
/// 调用栈）；什么都没写是「程序已退出」。
fn failure(woke: &Session, plan: &Plan) -> String {
    let screen = woke.tail_text(FAILURE_ROWS);
    let lines: Vec<&str> = (screen.lines().map(str::trim))
        .filter(|line| !line.is_empty())
        .collect();
    let mut said = said_after(&lines, plan);
    // 最后一行是 shell 新的提示符（程序退出了）
    if woke.running(&Procs::take()).is_empty() {
        said.pop();
    }
    said.truncate(3);
    match said.is_empty() {
        true => fr_core::i18n::tr("程序已退出").to_string(),
        false => said.join("\n"),
    }
}

/// 屏幕上输入的命令那一行以后的各行。认 `--resume <会话号>` 这样连着前一个词的（程序报的错里也常带着
/// 会话号），认第一处：PowerShell 报错时把整条命令又写一遍。
fn said_after<'a>(lines: &[&'a str], plan: &Plan) -> Vec<&'a str> {
    let marker = match plan.command.find(&plan.resume) {
        Some(at) => {
            let head = plan.command[..at].trim_end();
            let word = head.rfind(char::is_whitespace).map_or(0, |space| space + 1);
            format!("{} {}", &head[word..], plan.resume)
        }
        None => plan.resume.clone(),
    };
    let after = (lines.iter())
        .position(|line| line.contains(marker.as_str()))
        .map_or(0, |at| at + 1);
    lines[after..].to_vec()
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 别家恢复的命令带上休眠前的权限模式() {
        let started = "agy --mode auto --conversation 5f";
        let now = |mode| start_as(Program::AGY, started, mode);
        assert_eq!(now(None), started, "读不出照原样");
        assert_eq!(now(Some("plan")), "agy --conversation 5f --mode plan");
        assert_eq!(now(Some("supervised")), "agy --conversation 5f");
        let skips = "agy --dangerously-skip-permissions --conversation 5f";
        assert_eq!(
            start_as(Program::AGY, skips, Some("plan")),
            "agy --conversation 5f --mode plan"
        );
    }

    #[test]
    fn 没接上的原因_从输入的命令以后算_报错里又写一遍命令的不算() {
        let id = "3c408035-06e2-4b48-9b34-09137720e921";
        let plan = Plan {
            program: "claude".into(),
            resume: id.into(),
            command: format!("claude --resume {id} --permission-mode auto"),
            mode: "auto".into(),
            cwd: None,
            used: None,
            title: String::new(),
            linked: false,
            reason: fr_core::protocol::SleepReason::Idle,
            freed: None,
            at: 0,
        };
        let typed =
            format!("PS C:\\code> claude --resume {id} --permission-mode auto --settings x.json");
        let echo = format!("+ claude --resume {id} --permission-mode auto");
        let lines = [
            "Windows PowerShell",
            &typed,
            "claude : The term 'claude' is not recognized as the name of a cmdlet.",
            "At line:1 char:1",
            &echo,
            "+ ~~~~~~",
            "+ CategoryInfo          : ObjectNotFound: (claude:String) [], CommandNotFoundException",
            "PS C:\\code>",
        ];
        let said = said_after(&lines, &plan);
        assert_eq!(said[0], lines[2]);
        assert_eq!(said.len(), 6);
        // 程序自己报的错带着会话号、不带 --resume 的不算输入的命令
        let missing = format!("No conversation found with session ID: {id}");
        let lines = [typed.as_str(), &missing, "PS C:\\code>"];
        assert_eq!(
            said_after(&lines, &plan),
            [missing.as_str(), "PS C:\\code>"]
        );
    }

    #[test]
    fn 恢复带上状态行上的权限模式_读不出照原样() {
        let id = "49fe8e84-b38b-4794-9ba4-5e4da514d632";
        let base = format!("claude --resume {id}");
        assert_eq!(
            with_mode(&base, Some("auto")),
            format!("{base} --permission-mode auto")
        );
        // 程序的设置里默认的可能是别的，一样写明
        assert_eq!(
            with_mode(&base, Some("default")),
            format!("{base} --permission-mode default")
        );
        assert_eq!(with_mode(&base, None), base, "读不出照原样");
        // 预设写了别的模式：换成休眠前的
        assert_eq!(
            with_mode(
                &format!("claude --permission-mode plan --resume {id}"),
                Some("acceptEdits")
            ),
            format!("claude --resume {id} --permission-mode acceptEdits")
        );
        assert_eq!(
            with_mode(
                &format!("claude --permission-mode=auto --resume {id}"),
                Some("default")
            ),
            format!("claude --resume {id} --permission-mode default")
        );
        // 启动时跳过确认、休眠前换成了别的：照休眠前的，仍能换回去
        let skip = format!("claude --dangerously-skip-permissions --resume {id}");
        assert_eq!(
            with_mode(&skip, Some("acceptEdits")),
            format!("{base} --allow-dangerously-skip-permissions --permission-mode acceptEdits")
        );
        // 带着它的，规划时改文件、运行命令都不问
        assert_eq!(
            with_mode(&skip, Some("plan")),
            format!("{base} --permission-mode plan")
        );
        assert_eq!(
            with_mode(&skip, Some("bypassPermissions")),
            format!("{base} --dangerously-skip-permissions")
        );
    }

    #[test]
    fn 回答里写着的模式不算_只认输入框下面的状态行() {
        let rule = "─".repeat(40);
        let mut screen = crate::term::screen::Screen::new(Size::new(60, 12));
        // 回答里提到 bypass permissions on，状态行上什么都没写
        let text = format!(
            "● 设置里可以打开 bypass permissions on\r\n\r\n{rule}\r\n❯ \r\n{rule}\r\n  ? for shortcuts\r\n"
        );
        screen.advance(text.as_bytes());
        assert_eq!(screen.claude_mode(), Some("default"));
        // 状态行上写着
        let mut screen = crate::term::screen::Screen::new(Size::new(60, 12));
        let text = format!(
            "● 好的\r\n\r\n{rule}\r\n❯ \r\n{rule}\r\n  ⏸ plan mode on (shift+tab to cycle)\r\n"
        );
        screen.advance(text.as_bytes());
        assert_eq!(screen.claude_mode(), Some("plan"));
    }

    #[test]
    fn 被结束的才按休眠留着() {
        assert!(killed(None));
        assert!(!killed(Some(0)));
        assert!(!killed(Some(1)));
        assert_eq!(killed(Some(0x4001_0004_u32 as i32)), cfg!(windows));
    }
}
