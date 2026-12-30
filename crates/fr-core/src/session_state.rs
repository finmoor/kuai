//! 会话的状态怎么算（电脑版的会话列表、手机共用）。
//!
//! 状态（[`TermState`]，`docs/design/sessions-status/` 第 1 节，方向 B）看输出和里面跑的程序：
//!
//! - 运行中：[`QUIET`] 以内有过输出。
//! - 空闲：只有 shell（回到了提示符），或者还没输出过。
//! - 静默：有程序在跑、超过 [`QUIET`] 没有输出。普通命令（`pnpm dev`、`cargo test`）一直是静默，
//!   不提醒：长时间不出字是常态。
//! - 待查看：AI 终端（[`Kind::Agent`]）静默超过给这家定的时长，之后还没看过。时长默认照程序表
//!   （[`Program::wait_minutes`]），电脑版设置 → 终端 → 提醒里能改。
//!
//! AI 终端的「输出」只算干活（kuaid 的 `work_ms`）：屏幕上的字连续变了几秒以上，冒出了
//! 「esc to interrupt」，或者有人按过回车之后的变化。闲着的 Claude Code 自己会改屏幕（检查更新、
//! 闲久了的提示、自己压缩对话），这些不算。
//!
//! 程序的钩子报着状态的 AI 终端（kuaid 的 `hook`）不猜：在干的是运行中，等确认、做完以后没看过的马上
//! 算待查看，不等时长（[`hook_state`]），和对话会话一样（[`agent_state`]）。
//!
//! 不准的情况：AI 程序想得久、跑不出字的命令时也会变成静默、待查看；kuaid 认不出 node 运行的是什么
//! 时，要靠「从哪个预设开的」认出是哪家（[`kind_of`]）。

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::agent::Status;
use crate::i18n::tr;
use crate::moment::Moment;
use crate::program::Program;
use crate::protocol::{HookState, SessionStart, TermInfo};
use crate::tf;

/// 这么久没有新输出就不算在运行了
pub const QUIET: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TermState {
    /// [`QUIET`] 以内有过输出
    Running,
    /// 有程序在跑、超过 [`QUIET`] 没有输出：普通命令，没到时长、或者已经看过的 AI 终端
    Quiet,
    /// AI 终端静默超过所设时长，之后还没看过
    Waiting,
    /// 只有 shell（回到了提示符），或者还没输出过
    Idle,
    /// 所在主机没连着：终端还在那台上跑，不知道现在怎么样
    Unknown,
}

/// 静默 `minutes` 分钟算「待查看」：换成时长，至少 1 分钟。
pub fn wait_after(minutes: u32) -> Duration {
    Duration::from_secs(u64::from(minutes.max(1)) * 60)
}

/// 提醒上算哪一类：只有 AI 终端静默久了才提醒。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// 只有 shell（回到了提示符），或者程序已经结束
    Shell,
    /// 别的命令，不提醒；不知道在跑什么也算这一类
    Command,
    Agent(Program),
}

/// 进程名是这些的认不出是什么程序（kuaid 认不出 node 运行的是哪个 npm 命令时报 node，脚本叫 python）：
/// 要看这个终端是从哪个预设开的。
const LAUNCHERS: &[&str] = &[
    "node", "bun", "deno", "python", "python3", "py", "cmd", "sh", "bash", "npx", "pnpm",
];

/// 终端里跑的是哪一类：先看进程名，认不出（node 这类）再看这个终端是从哪个预设开的。
pub fn kind_of(programs: Option<&[String]>, alive: bool, start: Option<&SessionStart>) -> Kind {
    if !alive {
        return Kind::Shell;
    }
    let Some(programs) = programs else {
        return Kind::Command;
    };
    if programs.is_empty() {
        return Kind::Shell;
    }
    if let Some(program) = Program::of_names(programs.iter().map(String::as_str)) {
        return Kind::Agent(program);
    }
    let launcher = programs.iter().any(|name| {
        let name = name.trim().to_lowercase();
        let name = name.strip_suffix(".exe").unwrap_or(&name);
        name.is_empty() || LAUNCHERS.contains(&name)
    });
    let started = start.and_then(|start| Program::of_command(&start.command));
    match (launcher, started) {
        (true, Some(agent)) => Kind::Agent(agent),
        _ => Kind::Command,
    }
}

/// 会话菜单里休眠那一组列哪几项（电脑版右键、网页和手机的「⋯」共用）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SleepItems {
    /// 「不自动休眠」：AI 会话（跑着 AI 程序的终端、休眠了的），主机会休眠（`term_sleep`）；
    /// 里面是勾没勾着
    pub no_sleep: Option<bool>,
    /// 「休眠」：醒着的 AI 会话，主机能马上休眠（`sleep_now`）
    pub sleep: bool,
    /// 「继续」：休眠了的终端，主机能不带输入地恢复（`term_wake`）
    pub wake: bool,
}

/// 会话 `info` 的菜单里休眠那一组（见 [`SleepItems`]）。`can`：主机有这个能力。
pub fn sleep_items(info: &crate::protocol::TermInfo, can: impl Fn(&str) -> bool) -> SleepItems {
    use crate::protocol::{CAP_SLEEP_NOW, CAP_TERM_SLEEP, CAP_TERM_WAKE};
    let asleep_term = info.slept.is_some();
    let kind = kind_of(info.programs.as_deref(), info.alive, info.start.as_ref());
    let ai = asleep_term || matches!(kind, Kind::Agent(_));
    SleepItems {
        no_sleep: (ai && can(CAP_TERM_SLEEP)).then_some(info.no_sleep),
        sleep: ai && info.alive && !asleep_term && can(CAP_SLEEP_NOW),
        wake: asleep_term && can(CAP_TERM_WAKE),
    }
}

/// 列表里的一个会话算哪一类：连着对话的（程序正在启动、没起来的也是）照对话，别的按里面跑的（[`kind_of`]）。
pub fn kind_of_info(info: &crate::protocol::TermInfo) -> Kind {
    match info.talk.as_ref().filter(|_| info.alive) {
        Some(talk) => Kind::Agent(talk.agent),
        None => kind_of(info.programs.as_deref(), info.alive, info.start.as_ref()),
    }
}

/// 按最近一次输出、最近一次看它的时刻和里面跑的程序算状态。`wait`：AI 终端静默多久算待查看。
pub fn state_of(
    last_output: Option<Moment>,
    seen: Option<Moment>,
    kind: Kind,
    wait: Duration,
    now: Moment,
) -> TermState {
    let Some(at) = last_output else {
        return TermState::Idle;
    };
    let quiet = now.since(at);
    if quiet < QUIET {
        return TermState::Running;
    }
    match kind {
        Kind::Shell => TermState::Idle,
        Kind::Command => TermState::Quiet,
        Kind::Agent(_) if quiet >= wait && !seen.is_some_and(|seen| seen >= at) => {
            TermState::Waiting
        }
        Kind::Agent(_) => TermState::Quiet,
    }
}

/// 钩子报着状态的 AI 终端（[`crate::protocol::TermInfo::hook`]）：在干的是运行中；等确认、做完以后
/// 没看过的算待查看，不等时长；看过的是静默，还没干过活的是空闲。`work`：最近一次停下的时刻。
pub fn hook_state(
    hook: crate::protocol::HookState,
    work: Option<Moment>,
    seen: Option<Moment>,
) -> TermState {
    use crate::protocol::HookState;
    let unseen = work.is_some_and(|at| !seen.is_some_and(|seen| seen >= at));
    match hook {
        HookState::Working => TermState::Running,
        _ if unseen => TermState::Waiting,
        HookState::Ready if work.is_none() => TermState::Idle,
        _ => TermState::Quiet,
    }
}

/// 对话会话的状态（kuaid 随列表报的）：一轮做完（闲着、停了、出错）以后没看过的算待查看。
pub fn agent_state(
    status: crate::agent::Status,
    work: Option<Moment>,
    seen: Option<Moment>,
) -> TermState {
    use crate::agent::Status;
    match status {
        Status::Starting | Status::Running => TermState::Running,
        Status::Waiting => TermState::Waiting,
        Status::Idle | Status::Stopped | Status::Failed | Status::Unsent | Status::Other => {
            match work {
                Some(at) if !seen.is_some_and(|seen| seen >= at) => TermState::Waiting,
                _ => TermState::Idle,
            }
        }
    }
}

/// 连着对话的终端的状态（[`agent_state`]）。刚打开、还没问过的不算待查看：程序起来时屏幕也在变，`work`
/// 是那时的。停下了、派出去的子会话和放到后台的命令还在跑的算运行中：活没完，等它们做完
/// 再提醒。
pub fn chat_state(
    brief: &crate::agent::Brief,
    work: Option<Moment>,
    seen: Option<Moment>,
) -> TermState {
    match brief.status {
        Status::Idle if brief.subs || brief.jobs => TermState::Running,
        Status::Idle if brief.blank => TermState::Idle,
        status => agent_state(status, work, seen),
    }
}

/// AI 程序自己报的状态：连着对话的照对话，没连着的照钩子。都没有的是 None，要看屏幕。
pub fn reported(talk: Option<&crate::agent::Brief>, hook: Option<HookState>) -> Option<HookState> {
    let Some(brief) = talk else {
        return hook;
    };
    Some(match brief.status {
        Status::Starting | Status::Running => HookState::Working,
        Status::Waiting => HookState::Asking,
        Status::Idle if brief.blank => HookState::Ready,
        Status::Idle | Status::Stopped | Status::Failed | Status::Unsent | Status::Other => {
            HookState::Done
        }
    })
}

/// 定时任务的运行名下接着聊的会话（[`crate::tasks::Run::own_chat`]）怎么样：连着对话的照对话，开成终端的
/// 照程序自己报的。
pub fn chat_status(talk: Option<&crate::agent::Brief>, hook: Option<HookState>) -> Option<Status> {
    if let Some(brief) = talk {
        return Some(brief.status);
    }
    Some(match hook? {
        HookState::Asking => Status::Waiting,
        HookState::Working => Status::Running,
        HookState::Ready | HookState::Done => Status::Idle,
    })
}

/// 会话在做什么，和有没有人看过无关：交给订阅的插件（[`crate::notice::SESSION`]）。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Doing {
    /// AI 程序在干活
    Running,
    /// AI 程序等人确认、回答
    Waiting,
    /// 别的：刚打开、做完了、没有 AI 程序的终端
    Idle,
    Asleep,
    /// 程序退出了，会话没了
    Closed,
}

/// 会话 `info` 在做什么：连着对话的照对话的状态，没连着的照钩子报的，都没有的看屏幕（同
/// [`state_of`]）。
pub fn doing(info: &TermInfo) -> Doing {
    if !info.alive {
        return Doing::Closed;
    }
    if info.slept.is_some() {
        return Doing::Asleep;
    }
    match (info.talk.as_ref().map(|talk| talk.status), info.hook) {
        (Some(Status::Running), _) | (None, Some(HookState::Working)) => Doing::Running,
        (Some(Status::Waiting), _) | (None, Some(HookState::Asking)) => Doing::Waiting,
        (Some(_), _) | (None, Some(_)) => Doing::Idle,
        (None, None) => {
            let now = Moment::now();
            let work = info.work_ms.map(|ms| now - Duration::from_millis(ms));
            let kind = kind_of_info(info);
            let running = state_of(work, None, kind, QUIET, now) == TermState::Running;
            match running && matches!(kind, Kind::Agent(_)) {
                true => Doing::Running,
                false => Doing::Idle,
            }
        }
    }
}

/// 会话里的 AI 程序（休眠前的也算）；没有是空的。
pub fn program_in(info: &TermInfo) -> String {
    match (&info.talk, &info.slept, kind_of_info(info)) {
        (Some(talk), ..) => talk.agent.id.to_string(),
        (_, Some(slept), _) if !slept.program.is_empty() => slept.program.clone(),
        (_, _, Kind::Agent(program)) => program.id.to_string(),
        _ => String::new(),
    }
}

/// 一段时长粗略地说：40 秒、3 分钟、2 小时、1 天。
pub fn span(duration: Duration) -> String {
    let secs = duration.as_secs();
    match secs {
        0..60 => tf!("{n} 秒", n = secs.max(1).to_string()),
        60..3600 => tf!("{n} 分钟", n = (secs / 60).to_string()),
        3600..86400 => tf!("{n} 小时", n = (secs / 3600).to_string()),
        _ => tf!("{n} 天", n = (secs / 86400).to_string()),
    }
}

/// 休眠了的会话。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Slept {
    /// 正在恢复
    pub waking: bool,
    /// 上一次恢复没接上
    pub failed: bool,
}

/// 状态写成一个词要看的（[`words`]）。
#[derive(Clone, Copy, Debug)]
pub struct Look {
    /// 所在主机连着
    pub online: bool,
    /// 里面的程序还在跑
    pub alive: bool,
    pub slept: Option<Slept>,
    /// 等人看一眼：待查看，或离开期间有更新
    pub wants_look: bool,
    pub state: TermState,
    /// 静默、待查看了多久
    pub quiet_for: Option<Duration>,
}

/// 状态写成一个词（行尾、标签、提示里）：静默的、有新回复的带上多久。等人看的休眠会话照样写有新回复。
/// 等确认、等回答的由调用方先写（这里只看得到状态）。
pub fn words(look: &Look) -> String {
    if !look.online {
        return tr("状态未知").to_string();
    }
    if !look.alive {
        return tr("已退出").to_string();
    }
    if let Some(slept) = look.slept.filter(|_| !look.wants_look) {
        return match (slept.waking, slept.failed) {
            (true, _) => tr("正在恢复").to_string(),
            (false, true) => tr("恢复失败").to_string(),
            (false, false) => tr("已休眠").to_string(),
        };
    }
    match (look.state, look.quiet_for) {
        (TermState::Running, _) => tr("运行中").to_string(),
        (TermState::Waiting, Some(quiet)) => tf!("有新回复 · {span}前", span = span(quiet)),
        (TermState::Waiting, None) => tr("有新回复").to_string(),
        (TermState::Quiet, Some(quiet)) => tf!("静默 {span}", span = span(quiet)),
        (TermState::Quiet, None) => tr("静默").to_string(),
        (TermState::Idle, _) => tr("空闲").to_string(),
        (TermState::Unknown, _) => tr("状态未知").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{
        Kind, Program, TermState, chat_state, chat_status, hook_state, kind_of, reported, state_of,
    };
    use crate::moment::Moment;
    use crate::protocol::SessionStart;

    #[test]
    fn 程序报的状态_先看对话再看钩子() {
        use crate::agent::{Brief, Status};
        use crate::protocol::HookState;
        let talk = |status, blank| Brief {
            status,
            blank,
            ..Brief::default()
        };
        let hook = Some(HookState::Working);
        assert_eq!(reported(None, None), None);
        assert_eq!(reported(None, hook), hook);
        for (status, blank, wanted) in [
            (Status::Running, false, HookState::Working),
            (Status::Waiting, false, HookState::Asking),
            (Status::Idle, true, HookState::Ready),
            (Status::Idle, false, HookState::Done),
            (Status::Failed, false, HookState::Done),
        ] {
            assert_eq!(reported(Some(&talk(status, blank)), hook), Some(wanted));
        }
    }

    #[test]
    fn 接着聊的会话_连着对话的照对话_别的照程序自己报的() {
        use crate::agent::{Brief, Status};
        use crate::protocol::HookState;
        let talk = Brief {
            status: Status::Waiting,
            ..Brief::default()
        };
        assert_eq!(
            chat_status(Some(&talk), Some(HookState::Done)),
            Some(Status::Waiting)
        );
        for (hook, wanted) in [
            (HookState::Ready, Status::Idle),
            (HookState::Working, Status::Running),
            (HookState::Asking, Status::Waiting),
            (HookState::Done, Status::Idle),
        ] {
            assert_eq!(chat_status(None, Some(hook)), Some(wanted));
        }
        // 什么都不报的说不出
        assert_eq!(chat_status(None, None), None);
    }

    #[test]
    fn 终端的状态_只有_ai_终端静默久了才待查看() {
        let now = Moment::now();
        let ago = |secs| Some(now - Duration::from_secs(secs));
        let claude = Kind::Agent(Program::CLAUDE);
        let wait = Duration::from_secs(180);
        let state = |last, seen, kind| state_of(last, seen, kind, wait, now);
        // 还没输出过：空闲
        assert_eq!(state(None, None, claude), TermState::Idle);
        // 10 秒以内有过输出：运行中，看没看过、跑的是什么都一样
        assert_eq!(state(ago(3), None, claude), TermState::Running);
        assert_eq!(state(ago(3), ago(1), Kind::Shell), TermState::Running);
        // 回到提示符的 shell：空闲；普通命令：一直是静默，不提醒
        assert_eq!(state(ago(600), None, Kind::Shell), TermState::Idle);
        assert_eq!(state(ago(3600), None, Kind::Command), TermState::Quiet);
        // AI 终端：没到时长是静默，到了、没看过是待查看
        assert_eq!(state(ago(40), None, claude), TermState::Quiet);
        assert_eq!(state(ago(180), None, claude), TermState::Waiting);
        // 停下以前看过不算（之后又有过输出）
        assert_eq!(state(ago(300), ago(400), claude), TermState::Waiting);
        // 停下以后看过：静默
        assert_eq!(state(ago(300), ago(200), claude), TermState::Quiet);
        assert_eq!(state(ago(300), ago(300), claude), TermState::Quiet);
    }

    #[test]
    fn 连着对话的_做完没看过才待查看_刚打开还没问过的不算() {
        use crate::agent::{Brief, Status};
        let now = Moment::now();
        let ago = |secs| Some(now - Duration::from_secs(secs));
        let state = |status, blank, seen| {
            let brief = Brief {
                status,
                blank,
                ..Brief::default()
            };
            chat_state(&brief, ago(10), seen)
        };
        assert_eq!(state(Status::Running, false, None), TermState::Running);
        assert_eq!(state(Status::Idle, false, None), TermState::Waiting);
        assert_eq!(state(Status::Idle, false, ago(20)), TermState::Waiting);
        assert_eq!(state(Status::Idle, false, ago(5)), TermState::Idle);
        assert_eq!(state(Status::Idle, true, None), TermState::Idle);
        // 一打开就问信任目录的照样要人处理
        assert_eq!(state(Status::Waiting, true, None), TermState::Waiting);
        // 答完了、子会话还在跑：运行中，看没看过都一样；等确认、出错的照样要人处理
        let subs = |status, seen| {
            let brief = Brief {
                status,
                subs: true,
                ..Brief::default()
            };
            chat_state(&brief, ago(10), seen)
        };
        assert_eq!(subs(Status::Idle, None), TermState::Running);
        assert_eq!(subs(Status::Idle, ago(5)), TermState::Running);
        assert_eq!(subs(Status::Waiting, None), TermState::Waiting);
        assert_eq!(subs(Status::Failed, None), TermState::Waiting);
        // 放到后台的命令还在跑：一样
        let jobs = Brief {
            status: Status::Idle,
            jobs: true,
            ..Brief::default()
        };
        assert_eq!(chat_state(&jobs, ago(10), None), TermState::Running);
    }

    #[test]
    fn 在做什么_照对话_钩子_屏幕的先后_没有_ai_的只有闲着() {
        use super::{Doing, Status, doing, program_in};
        use crate::protocol::{HookState, TermInfo, TermSlept};
        let term = |program: &str, work: u64| TermInfo {
            alive: true,
            programs: Some(vec![program.to_string()]),
            work_ms: Some(work),
            ..Default::default()
        };
        let talk = |status| crate::agent::Brief {
            agent: Program::CODEX,
            status,
            ..Default::default()
        };
        let shell = term("pwsh.exe", 1);
        assert_eq!(
            (doing(&shell), program_in(&shell).as_str()),
            (Doing::Idle, "")
        );
        // 看屏幕猜的
        let guessed = term("claude.exe", 1);
        assert_eq!(doing(&guessed), Doing::Running);
        assert_eq!(program_in(&guessed), "claude");
        assert_eq!(doing(&term("claude.exe", 60_000)), Doing::Idle);
        let hooked = |hook| TermInfo {
            hook: Some(hook),
            ..guessed.clone()
        };
        assert_eq!(doing(&hooked(HookState::Asking)), Doing::Waiting);
        assert_eq!(doing(&hooked(HookState::Done)), Doing::Idle);
        let talking = |status| TermInfo {
            talk: Some(talk(status)),
            ..hooked(HookState::Working)
        };
        assert_eq!(doing(&talking(Status::Waiting)), Doing::Waiting);
        // 启动不是干活
        assert_eq!(doing(&talking(Status::Starting)), Doing::Idle);
        assert_eq!(program_in(&talking(Status::Idle)), "codex");
        let slept = TermInfo {
            slept: Some(TermSlept {
                program: "opencode".to_string(),
                ..Default::default()
            }),
            ..shell
        };
        assert_eq!(doing(&slept), Doing::Asleep);
        assert_eq!(program_in(&slept), "opencode");
        let gone = TermInfo {
            alive: false,
            ..slept
        };
        assert_eq!(doing(&gone), Doing::Closed);
    }

    #[test]
    fn 休眠那一组列哪几项() {
        use super::{SleepItems, sleep_items};
        use crate::protocol::{CAP_SLEEP_NOW, CAP_TERM_SLEEP, CAP_TERM_WAKE, TermInfo, TermSlept};
        let all = |_: &str| true;
        let shell = TermInfo {
            alive: true,
            programs: Some(vec!["pwsh.exe".into()]),
            ..Default::default()
        };
        assert_eq!(
            sleep_items(&shell, all),
            SleepItems::default(),
            "普通终端没有这一组"
        );
        let claude = TermInfo {
            programs: Some(vec!["claude.exe".into()]),
            no_sleep: true,
            ..shell.clone()
        };
        let awake = SleepItems {
            no_sleep: Some(true),
            sleep: true,
            wake: false,
        };
        assert_eq!(sleep_items(&claude, all), awake);
        let asleep = TermInfo {
            slept: Some(TermSlept::default()),
            ..claude.clone()
        };
        let woken = SleepItems {
            no_sleep: Some(true),
            sleep: false,
            wake: true,
        };
        assert_eq!(sleep_items(&asleep, all), woken);
        // 旧主机：没有马上休眠、不带输入恢复
        let old = |cap: &str| cap == CAP_TERM_SLEEP;
        assert_eq!(
            sleep_items(&claude, old),
            SleepItems {
                no_sleep: Some(true),
                ..Default::default()
            }
        );
        assert!(!sleep_items(&asleep, |cap| cap != CAP_TERM_WAKE).wake);
        assert!(!sleep_items(&claude, |cap| cap != CAP_SLEEP_NOW).sleep);
    }

    #[test]
    fn 钩子报着状态的_ai_终端不等时长() {
        use crate::protocol::HookState::*;
        let now = Moment::now();
        let ago = |secs| Some(now - Duration::from_secs(secs));
        // 想得久、没出字也是运行中
        assert_eq!(hook_state(Working, ago(600), None), TermState::Running);
        // 做完、等确认：没看过的马上待查看，看过的静默
        assert_eq!(hook_state(Done, ago(2), None), TermState::Waiting);
        assert_eq!(hook_state(Done, ago(2), ago(1)), TermState::Quiet);
        assert_eq!(hook_state(Asking, ago(2), ago(30)), TermState::Waiting);
        assert_eq!(hook_state(Asking, ago(30), ago(2)), TermState::Quiet);
        // 刚启动、还没干过活
        assert_eq!(hook_state(Ready, None, None), TermState::Idle);
    }

    #[test]
    fn 认出是哪家_ai_程序() {
        let names = |list: &[&str]| -> Vec<String> { list.iter().map(|s| s.to_string()).collect() };
        assert_eq!(
            kind_of(Some(&names(&["Codex.exe"])), true, None),
            Kind::Agent(Program::CODEX)
        );
        assert!(matches!(
            kind_of(Some(&names(&["gemini"])), true, None),
            Kind::Agent(program) if program.id == "gemini"
        ));
        assert_eq!(kind_of(Some(&names(&["cargo"])), true, None), Kind::Command);
        assert_eq!(kind_of(Some(&names(&[])), true, None), Kind::Shell);
        assert_eq!(kind_of(None, true, None), Kind::Command, "没报程序");
        assert_eq!(
            kind_of(Some(&names(&["claude"])), false, None),
            Kind::Shell,
            "已结束"
        );
        assert_eq!(
            kind_of(Some(&names(&["opencode"])), true, None),
            Kind::Agent(Program::OPENCODE)
        );
        // Windows 上 npm 装的 Codex 进程名是 node：看从哪个预设开的
        let codex = SessionStart::command("codex --yolo");
        assert_eq!(
            kind_of(Some(&names(&["node"])), true, Some(&codex)),
            Kind::Agent(Program::CODEX)
        );
        assert_eq!(kind_of(Some(&names(&["node"])), true, None), Kind::Command);
        // 命令写的是脚本（定时任务的自定义命令、npm 的 .cmd）：进程名是 cmd，按命令认
        let script = SessionStart::command("C:\\npm\\claude.cmd --model x");
        assert_eq!(
            kind_of(Some(&names(&["cmd"])), true, Some(&script)),
            Kind::Agent(Program::CLAUDE)
        );
        // 从 Codex 的预设开的终端里后来跑了 cargo：不算
        assert_eq!(
            kind_of(Some(&names(&["cargo"])), true, Some(&codex)),
            Kind::Command
        );
    }
}
