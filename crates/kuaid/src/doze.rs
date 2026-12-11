//! 终端休眠：什么时候让跑着 AI 程序的终端休眠、怎么恢复（终端那一层见 `crate::term::sleep`）。
//!
//! - 闲置：「常驻进程」设置里开着休眠时每分钟看一次（[`sleep_idle`]）。终端里跑着接得上的 AI 程序
//!   （Claude Code、Codex、OpenCode、Antigravity CLI，认出了会话号），程序闲着（没在干活、没在等人
//!   确认、输入区没有没发的字、下面没有在跑的命令，见 [`crate::term::commands_running`]），设置的时长
//!   内没干过活、没人按过回车、没人接着看，就结束程序、留下画面：程序自己起的常驻进程（dev server
//!   这些）跟着结束。标了「不自动休眠」的、定时任务的、SSH 会话不休眠。
//! - 电脑重启、常驻进程停了：里面跑着 AI 程序的终端照样留着，按休眠（[`on_end`]、[`on_stop`]、
//!   [`recovered`]）。
//! - 恢复：往休眠的终端里输入就开始（[`wake`]）：照原来的 shell 另开一个终端，输入恢复的命令（照开它的
//!   预设，带上会话号；Claude Code 带上原来的权限模式），程序就绪后换上去，再交出输入的字。

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fr_core::protocol::{HookState, SleepReason};
use fr_core::task::{Launch, PromptVia};

use crate::archive::{Recovered, agent_of};
use crate::conn::Shared;
use crate::term::{Plan, Procs, Session, Size, Sleep, Snapshot};

/// 接得上的 AI 程序（恢复的命令见 [`fr_core::preset::resume_command`]）
const PROGRAMS: [&str; 4] = ["claude", "codex", "opencode", "agy"];
/// 没接上时看整个屏幕（恢复时新开的 shell，屏幕上只有输入的命令和程序写的）
const FAILURE_ROWS: usize = 100;
/// 等 shell 的提示符最多多久，到了照样输入（同 `crate::tasks`）
const PROMPT_WAIT: Duration = Duration::from_secs(8);
/// 屏幕这么久没变、光标不在行首，算提示符出来了
const PROMPT_QUIET: Duration = Duration::from_millis(300);
/// 输入恢复的命令以后这么久程序还没起来，算没接上
const START_WAIT: Duration = Duration::from_secs(20);
/// 程序起来以后至少等这么久再看就绪。Codex 0.175 起来后屏幕早就不动了，还要再忙两秒左右，这时交的字
/// 会丢 `?`、按回车发不出去
const READY_MIN: Duration = Duration::from_secs(5);
/// 屏幕这么久没变、程序没在干活，算就绪
const READY_QUIET: Duration = Duration::from_secs(3);
/// 最多等程序就绪这么久：到了程序还在跑，也算接上了
const READY_WAIT: Duration = Duration::from_secs(90);
/// 交了字、按了回车，过这么久字还在输入框里（程序还在忙，回车没发出去），再按一次回车
const SENT_CHECK: Duration = Duration::from_secs(3);
/// 粘贴以后等这么久再按回车（同 `crate::term` 的 `term.send`）
const PASTE_SETTLE: Duration = Duration::from_millis(300);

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
        crate::daemon::log(&format!("读回 {restored} 个休眠的终端"));
    }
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
                "终端 {} 闲置 {minutes} 分钟，已休眠 {size}",
                session.id
            ));
            slept += 1;
        }
    }
    slept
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
    {
        return None;
    }
    // 开着的（有客户端接着）不休眠
    if session.watched() {
        return None;
    }
    let glance = session.glance();
    let long = |ago: Option<Duration>| ago.is_none_or(|ago| ago >= after);
    if !glance.alive
        || !glance.work.is_some_and(|ago| ago >= after)
        || !long(glance.entered)
        || !long(glance.viewed)
    {
        return None;
    }
    let (program, resume) = resumable(shared, session)?;
    let (running, status) = shared.archive.agent_state(session);
    // Claude Code 登记着在忙、在等人确认的不动
    if !running || status.is_some_and(|status| status != "idle") {
        return None;
    }
    if matches!(
        session.hook_state(),
        Some(HookState::Working | HookState::Asking)
    ) || session.shows_busy()
        || session.has_draft()
    {
        return None;
    }
    let procs = procs.get_or_insert_with(Procs::take);
    let shell = session.shell_pid()?;
    // 下面还有在跑的命令不动：休眠会连它一起结束。只看命令，程序自己起的常驻进程不算
    if !runs(session, procs, &program)
        || crate::term::commands_running(procs, shell)
        || hosts_service(procs, shell)
    {
        return None;
    }
    let freed = crate::term::tree_memory(procs, shell);
    let id = (session.id.as_str(), session.created_at());
    plan_for(
        shared,
        id,
        (&program, &resume, shared.archive.agent_dir(session)),
        session.claude_mode(),
        SleepReason::Idle,
        freed,
    )
}

/// 终端里认出的 AI 程序和它的会话号：接得上的才有（见 [`PROGRAMS`]）。
fn resumable(shared: &Shared, session: &Session) -> Option<(String, String)> {
    let (program, resume) = shared.archive.resume_of(session)?;
    let resume = resume.filter(|id| fr_core::claude_code::valid_session(id))?;
    PROGRAMS
        .contains(&program.as_str())
        .then_some((program, resume))
}

/// `program` 正在 `session` 里跑。
fn runs(session: &Session, procs: &Procs, program: &str) -> bool {
    (session.running(procs).iter()).any(|name| agent_of(name) == Some(program))
}

/// 终端里跑着 OpenCode 的后台服务（`opencode serve --service`）：第一个用到它的 OpenCode 拉起、挂在那个
/// 终端下面，别的 OpenCode 共用。休眠结束整个终端，会连它一起结束。
fn hosts_service(procs: &Procs, shell: u32) -> bool {
    (crate::term::descendants(procs, shell).into_iter())
        .any(|pid| is_service(&crate::term::process_args(pid)))
}

/// 命令行 `args` 是 OpenCode 的后台服务。
fn is_service(args: &[String]) -> bool {
    let program = args
        .first()
        .map(|exe| exe.rsplit(['\\', '/']).next().unwrap_or(exe));
    program.is_some_and(|name| agent_of(name) == Some("opencode"))
        && args.iter().skip(1).any(|arg| arg == "serve")
}

/// 终端的程序结束时（[`crate::archive::Archive::ended`]，`code` 是退出码）：终端是被结束的（电脑重启、
/// 注销，见 [`killed`]）、上一轮看的时候里面接得上的 AI 程序还在跑，按休眠留着。返回留着了没有。
pub fn on_end(shared: &Shared, session: &Session, code: Option<i32>) -> bool {
    if !killed(code) || session.asleep().is_some() || session.ssh.is_some() {
        return false;
    }
    let Some((program, resume)) = resumable(shared, session) else {
        return false;
    };
    if !shared.archive.agent_state(session).0 {
        return false;
    }
    let id = (session.id.as_str(), session.created_at());
    let Some(plan) = plan_for(
        shared,
        id,
        (&program, &resume, shared.archive.agent_dir(session)),
        session.claude_mode(),
        SleepReason::Restart,
        None,
    ) else {
        return false;
    };
    let kept = (shared.terms)
        .put_to_sleep(session, plan, Sleep::Gone)
        .is_some();
    if kept {
        crate::daemon::log(&format!("终端 {} 被结束，按休眠留着", session.id));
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
    let Some((program, resume)) = resumable(shared, session) else {
        return false;
    };
    if !runs(session, &Procs::take(), &program) {
        return false;
    }
    let id = (session.id.as_str(), session.created_at());
    let Some(plan) = plan_for(
        shared,
        id,
        (&program, &resume, shared.archive.agent_dir(session)),
        session.claude_mode(),
        SleepReason::Restart,
        None,
    ) else {
        return false;
    };
    match shared.terms.save_asleep(session, &plan) {
        Ok(()) => true,
        Err(err) => {
            crate::daemon::log(&format!(
                "无法把终端 {} 存成休眠的，改为归档：{err:#}",
                session.id
            ));
            false
        }
    }
}

/// 常驻进程意外退出前在跑、里面跑着 AI 程序的终端（[`crate::archive::Archive::recover`]）：按休眠放回
/// 登记表。返回放回去了没有（没放的照旧归档）。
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
        dump,
        changed,
    } = recovered;
    if !PROGRAMS.contains(&program.as_str()) || !fr_core::claude_code::valid_session(&resume) {
        return false;
    }
    let size = match (cols, rows) {
        (0, _) | (_, 0) => Size::new(120, 36),
        _ => Size::new(cols, rows),
    };
    let Some(plan) = plan_for(
        shared,
        (&term, created),
        (&program, &resume, dir),
        crate::term::dump_claude_mode(&dump, size),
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
        work: changed,
    };
    shared.terms.put_asleep(snapshot, plan).is_some()
}

/// 恢复要用的：命令照开它的预设（程序对得上的；对不上的照这个程序的预设，自己加的优先），去掉原来的
/// 「继续」参数，带上会话号；Claude Code 再带上休眠前状态行上的权限模式 `mode`（见 [`with_mode`]）。
/// `id`：会话编号和开出来的时刻；`agent`：程序、会话号、程序实际的工作目录（查不到是 None）。
fn plan_for(
    shared: &Shared,
    id: (&str, u64),
    agent: (&str, &str, Option<String>),
    mode: Option<&str>,
    reason: SleepReason,
    freed: Option<u64>,
) -> Option<Plan> {
    let (program, resume, cwd) = agent;
    let started = (shared.terms.names().start(id.0, id.1))
        .map(|start| start.command)
        .filter(|command| fr_core::preset::program_of(command) == program);
    let base = match started {
        Some(command) => command,
        None => {
            let presets = fr_core::preset::resolved(&shared.workspaces.get());
            fr_core::session_name::program_start(&[program.to_string()], &presets)
                .map_or_else(|| program.to_string(), |start| start.command)
        }
    };
    let base = without_resume(program, &base);
    let mut command = fr_core::preset::resume_command(program, &base, resume)?;
    if program == "claude" {
        command = with_mode(&command, mode);
    }
    Some(Plan {
        program: program.to_string(),
        resume: resume.to_string(),
        command,
        cwd,
        reason,
        freed,
        at: unix_now(),
    })
}

/// 去掉命令里原来的「继续」参数（`claude -c`、`codex resume --last`、`--session <会话号>` 这些）：恢复时
/// 换成指名会话号的。别的参数、写法原样留着。
fn without_resume(program: &str, command: &str) -> String {
    let words = fr_core::task::word_spans(command);
    let Some(word) = fr_core::task::program_word(command) else {
        return command.to_string();
    };
    let Some(at) = (words.iter()).position(|(start, end, _)| command[*start..*end] == *word) else {
        return command.to_string();
    };
    // 不带值的、带一个值的（值写在后面一个词里，或者用等号连着）
    let (flags, valued): (&[&str], &[&str]) = match program {
        "claude" => (&["-c", "--continue", "--fork-session"], &["--session-id"]),
        "opencode" => (&["-c", "--continue", "--fork"], &["-s", "--session"]),
        "agy" => (&["-c", "--continue"], &["--conversation"]),
        _ => (&[], &[]),
    };
    let mut drop = vec![false; words.len()];
    let mut i = at + 1;
    // Codex 的子命令：`codex resume [会话号 | --last]`、`codex fork …`
    if program == "codex"
        && let Some((_, _, sub)) = words.get(i)
        && (sub == "resume" || sub == "fork")
    {
        drop[i] = true;
        i += 1;
        while let Some((_, _, word)) = words.get(i) {
            if word == "--last" || word == "--all" {
                drop[i] = true;
            } else if !word.starts_with('-') && fr_core::claude_code::valid_session(word) {
                drop[i] = true;
                break;
            } else if !word.starts_with('-') {
                break;
            }
            i += 1;
        }
    }
    while let Some((_, _, word)) = words.get(i) {
        let name = word.split_once('=').map_or(word.as_str(), |(name, _)| name);
        if flags.contains(&word.as_str()) {
            drop[i] = true;
        } else if program == "claude" && (name == "-r" || name == "--resume") {
            // 会话号可以不写
            drop[i] = true;
            if !word.contains('=')
                && let Some((_, _, next)) = words.get(i + 1)
                && !next.starts_with('-')
                && fr_core::claude_code::valid_session(next)
            {
                drop[i + 1] = true;
                i += 1;
            }
        } else if valued.contains(&name) {
            drop[i] = true;
            if !word.contains('=') && words.get(i + 1).is_some() {
                drop[i + 1] = true;
                i += 1;
            }
        }
        i += 1;
    }
    // 去掉一个词连同它前面的空白
    let mut out = String::new();
    let mut from = 0;
    for (index, (start, end, _)) in words.iter().enumerate() {
        if drop[index] {
            let before = index.checked_sub(1).map_or(*start, |prev| words[prev].1);
            out.push_str(&command[from..before]);
            from = *end;
        }
    }
    out.push_str(&command[from..]);
    out
}

/// Claude Code 恢复的命令 `command` 带上休眠前的权限模式 `mode`：只认输入框下面状态行上写的（见
/// [`fr_core::term_text::claude_mode`]，回答、工具输出里的字不算）。读不出（`None`，确认框、菜单开着）
/// 照命令原样；命令里写了别的 `--permission-mode` 的换成读出的；写了 `--dangerously-skip-permissions`
/// 的是预设点名的，照留。
fn with_mode(command: &str, mode: Option<&str>) -> String {
    let Some(mode) = mode else {
        return command.to_string();
    };
    if (command.split_whitespace()).any(|word| word == "--dangerously-skip-permissions") {
        return command.to_string();
    }
    let words = fr_core::task::word_spans(command);
    let mut drop = vec![false; words.len()];
    let mut i = 0;
    while let Some((_, _, word)) = words.get(i) {
        if word.starts_with("--permission-mode=") {
            drop[i] = true;
        } else if word == "--permission-mode" {
            drop[i] = true;
            if words.get(i + 1).is_some() {
                drop[i + 1] = true;
                i += 1;
            }
        }
        i += 1;
    }
    let had = drop.iter().any(|dropped| *dropped);
    let mut out = String::new();
    let mut from = 0;
    for (index, (start, end, _)) in words.iter().enumerate() {
        if drop[index] {
            let before = index.checked_sub(1).map_or(*start, |prev| words[prev].1);
            out.push_str(&command[from..before]);
            from = *end;
        }
    }
    out.push_str(&command[from..]);
    if mode == "default" && !had {
        return out;
    }
    format!("{out} --permission-mode {mode}")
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
    let plan = asleep.plan.clone();
    let mut env = Vec::new();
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
    // 恢复完以前留着：升级交接等它
    let (woke, _waking) = match shared.terms.wake_begin(dormant, env) {
        Ok(begun) => begun,
        Err(err) => {
            let why = format!("{err:#}");
            crate::daemon::log(&format!("无法恢复终端 {}：{why}", dormant.id));
            shared.terms.wake_failed(dormant, None, why);
            return;
        }
    };
    match bring_up(shared, &woke, &plan) {
        Ok(ready) => {
            if !shared.terms.wake_done(dormant, &woke) {
                return;
            }
            crate::daemon::log(&format!("已恢复终端 {}（{}）", dormant.id, plan.program));
            // 输入的字原样交出去；只按了回车的不交（回车只是叫醒它）。程序没就绪（等到最后还在忙、在等人
            // 确认）、交之前又不在输入框了的不交：字会落进确认框、退出后的 shell 里
            let (text, enter) = asleep.take_typed();
            if text.is_empty() {
                return;
            }
            if !ready || !takes_input(&woke, &plan.program) {
                crate::daemon::log(&format!(
                    "终端 {} 恢复后程序未就绪，输入的字没有交出",
                    dormant.id
                ));
                return;
            }
            woke.send(&text, true, false);
            if enter {
                // 粘贴以后、按回车以前再看一眼
                std::thread::sleep(PASTE_SETTLE);
                if takes_input(&woke, &plan.program) {
                    woke.typed(b"\r".to_vec());
                    confirm_sent(&woke, &plan.program);
                }
            }
        }
        Err(why) => {
            crate::daemon::log(&format!("终端 {} 没能恢复：{why}", dormant.id));
            shared.terms.wake_failed(dormant, Some(&woke), why);
        }
    }
}

/// 程序 `program` 在会话 `session` 里跑着、等着输入：没在干活、没在等人确认（钩子报的、屏幕上的提示）。
fn takes_input(session: &Session, program: &str) -> bool {
    session.is_alive()
        && runs(session, &Procs::take(), program)
        && !matches!(
            session.hook_state(),
            Some(HookState::Working | HookState::Asking)
        )
        && !session.shows_busy()
}

/// 在恢复的终端 `woke` 里输入恢复的命令，等程序就绪。返回就绪了没有：等到 [`READY_WAIT`] 程序还在忙、
/// 在等人确认的照样换上去（让人看到），但不算就绪。没接上返回原因（程序在屏幕上写的）。
fn bring_up(shared: &Shared, woke: &Arc<Session>, plan: &Plan) -> Result<bool, String> {
    let shell = (shared.terms.names()).shell(&woke.id, woke.created_at());
    let shell = crate::tasks::shell_kind(&shell);
    // 和新开时一样：设了代理、还没就绪时先等（列表里写着在等，能取消），等完再拼命令
    let opened = crate::proxy::current();
    match woke.wait_launch(&plan.program, None) {
        crate::proxy::Waited::Ready => {}
        crate::proxy::Waited::Cancelled => return Err(fr_core::i18n::tr("已取消").to_string()),
        crate::proxy::Waited::TimedOut(proxy) => return Err(crate::proxy::timed_out(&proxy)),
    }
    // 和新开时一样带上代理、状态钩子
    let launch = Launch {
        command: plan.command.clone(),
        prompt: PromptVia::Paste,
        prompt_flag: String::new(),
        exits: false,
    };
    let dir = plan.cwd.as_deref().unwrap_or(&woke.cwd);
    let launch = crate::hooks::adjust(&crate::proxy::adjust(&launch), dir);
    // 等的时候改了代理：shell 里还是开的时候那份，先换成现在的
    let line = crate::proxy::env_prefix(opened.as_ref(), shell) + &launch.typed_line(shell);
    let begun = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(100));
        let glance = woke.glance();
        if !glance.alive {
            return Err(failure(woke, plan));
        }
        let prompt = glance.quiet.is_some_and(|quiet| quiet >= PROMPT_QUIET)
            && glance.column.is_some_and(|column| column > 0);
        if prompt || begun.elapsed() >= PROMPT_WAIT {
            break;
        }
    }
    woke.input(format!("{line}\r").into_bytes());
    let typed = Instant::now();
    let mut started: Option<Instant> = None;
    loop {
        std::thread::sleep(Duration::from_millis(200));
        let glance = woke.glance();
        if !glance.alive {
            return Err(failure(woke, plan));
        }
        let running = runs(woke, &Procs::take(), &plan.program);
        match (running, started) {
            (true, None) => started = Some(Instant::now()),
            // 起来了又退出了（会话号接不上、没登录）
            (false, Some(_)) => return Err(failure(woke, plan)),
            (false, None) if typed.elapsed() >= START_WAIT => return Err(failure(woke, plan)),
            _ => {}
        }
        let Some(at) = started else {
            continue;
        };
        let busy = matches!(
            woke.hook_state(),
            Some(HookState::Working | HookState::Asking)
        ) || woke.shows_busy();
        let quiet = glance.quiet.is_some_and(|quiet| quiet >= READY_QUIET);
        if at.elapsed() >= READY_MIN && quiet && !busy {
            return Ok(true);
        }
        if typed.elapsed() >= READY_WAIT {
            return Ok(false);
        }
    }
}

/// 交了字、按了回车以后（见 [`SENT_CHECK`]）：字还留在输入框里、这期间没人再打字，程序 `program` 还在
/// 等着输入（不是退出后露出的 shell、不是确认框），再按一次回车。
fn confirm_sent(woke: &Session, program: &str) {
    let keys = woke.keystrokes();
    let begun = Instant::now();
    while begun.elapsed() < SENT_CHECK {
        std::thread::sleep(Duration::from_millis(250));
        if !woke.has_draft() || woke.keystrokes() != keys {
            return;
        }
    }
    if takes_input(woke, program) {
        woke.typed(b"\r".to_vec());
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
    fn 没接上的原因_从输入的命令以后算_报错里又写一遍命令的不算() {
        let id = "3c408035-06e2-4b48-9b34-09137720e921";
        let plan = Plan {
            program: "claude".into(),
            resume: id.into(),
            command: format!("claude --resume {id} --permission-mode auto"),
            cwd: None,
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
    fn 去掉原来的继续参数_别的原样留着() {
        let id = "49fe8e84-b38b-4794-9ba4-5e4da514d632";
        let cases = [
            ("claude", "claude -c", "claude"),
            (
                "claude",
                &format!("claude --model opus --resume {id}") as &str,
                "claude --model opus",
            ),
            (
                "claude",
                "claude --resume --model opus",
                "claude --model opus",
            ),
            (
                "claude",
                r#"claude --settings '{"env":{"A":"B"}}' --continue --effort max"#,
                r#"claude --settings '{"env":{"A":"B"}}' --effort max"#,
            ),
            (
                "claude",
                "CLAUDE_CONFIG_DIR=~/x claude -r",
                "CLAUDE_CONFIG_DIR=~/x claude",
            ),
            (
                "codex",
                "codex resume --last --no-alt-screen",
                "codex --no-alt-screen",
            ),
            (
                "codex",
                &format!("codex resume {id} --no-alt-screen"),
                "codex --no-alt-screen",
            ),
            ("codex", "codex --no-alt-screen", "codex --no-alt-screen"),
            ("opencode", "opencode -c", "opencode"),
            (
                "opencode",
                "opencode --session ses_abc --model x",
                "opencode --model x",
            ),
            ("agy", "agy --conversation=abc -c", "agy"),
        ];
        for (program, command, want) in cases {
            assert_eq!(without_resume(program, command), want, "{command}");
        }
    }

    #[test]
    fn 恢复带上状态行上的权限模式_读不出照原样_预设点名跳过的照留() {
        let id = "49fe8e84-b38b-4794-9ba4-5e4da514d632";
        let base = format!("claude --resume {id}");
        assert_eq!(
            with_mode(&base, Some("auto")),
            format!("{base} --permission-mode auto")
        );
        assert_eq!(with_mode(&base, Some("default")), base, "默认的不加");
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
        let skip = format!("claude --dangerously-skip-permissions --resume {id}");
        assert_eq!(with_mode(&skip, Some("plan")), skip);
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

    #[test]
    fn 认出_opencode_的后台服务() {
        let args = |line: &str| line.split(' ').map(str::to_string).collect::<Vec<_>>();
        assert!(is_service(&args(
            r"C:\nvm\node_modules\@opencode\cli\bin\opencode.exe serve --service"
        )));
        assert!(is_service(&args("/usr/bin/opencode serve --port 4096")));
        assert!(!is_service(&args(r"C:\bin\opencode.exe C:\w\repo")));
        assert!(!is_service(&args("codex serve")));
        assert!(!is_service(&[]));
    }
}
