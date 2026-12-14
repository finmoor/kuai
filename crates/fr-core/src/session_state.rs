//! 会话的状态怎么算（电脑版的会话列表、手机共用）。
//!
//! 状态（[`TermState`]，`docs/design/sessions-status/` 第 1 节，方向 B）看输出和里面跑的程序：
//!
//! - 运行中：[`QUIET`] 以内有过输出。
//! - 空闲：只有 shell（回到了提示符），或者还没输出过。
//! - 静默：有程序在跑、超过 [`QUIET`] 没有输出。普通命令（`pnpm dev`、`cargo test`）一直是静默，
//!   不提醒：长时间不出字是常态。
//! - 待查看：AI 终端（[`Kind::Agent`]）静默超过给这家定的时长，之后还没看过。时长默认 Claude Code、
//!   Codex 3 分钟，别的 2 分钟（[`Agent::default_wait_minutes`]，电脑版设置 → 终端 → 提醒里能改）。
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

use std::time::{Duration, Instant};

use crate::i18n::tr;
use crate::protocol::SessionStart;
use crate::session_name::AGENTS;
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

/// 认作 AI 助手的程序分几档，提醒的时长各设各的。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Agent {
    Claude,
    Codex,
    OpenCode,
    /// 别的（[`AGENTS`] 里的）
    Other,
}

impl Agent {
    /// 对话会话的程序算哪一档。
    pub fn of_chat(agent: crate::agent::Agent) -> Agent {
        match agent {
            crate::agent::Agent::Claude => Agent::Claude,
            crate::agent::Agent::Codex => Agent::Codex,
            crate::agent::Agent::OpenCode => Agent::OpenCode,
            crate::agent::Agent::Agy | crate::agent::Agent::Acp => Agent::Other,
        }
    }

    /// 进程名（或者命令的第一个词）是哪家的；不是 AI 程序是 None。
    pub fn of(program: &str) -> Option<Agent> {
        let name = program.trim().to_lowercase();
        let name = name.strip_suffix(".exe").unwrap_or(&name);
        match name {
            "claude" => Some(Agent::Claude),
            "codex" => Some(Agent::Codex),
            "opencode" => Some(Agent::OpenCode),
            _ if AGENTS.contains(&name) => Some(Agent::Other),
            _ => None,
        }
    }

    /// 静默几分钟算「待查看」的默认值。
    pub fn default_wait_minutes(self) -> u32 {
        match self {
            Agent::Claude | Agent::Codex => 3,
            Agent::OpenCode | Agent::Other => 2,
        }
    }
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
    Agent(Agent),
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
    if let Some(agent) = programs.iter().find_map(|name| Agent::of(name)) {
        return Kind::Agent(agent);
    }
    let launcher = programs.iter().any(|name| {
        let name = name.trim().to_lowercase();
        let name = name.strip_suffix(".exe").unwrap_or(&name);
        name.is_empty() || LAUNCHERS.contains(&name)
    });
    let started = start.and_then(|start| Agent::of(&crate::preset::program_of(&start.command)));
    match (launcher, started) {
        (true, Some(agent)) => Kind::Agent(agent),
        _ => Kind::Command,
    }
}

/// 列表里的一个会话算哪一类：对话会话按它的程序，终端按里面跑的（[`kind_of`]）。
pub fn kind_of_info(info: &crate::protocol::TermInfo) -> Kind {
    match &info.agent {
        Some(brief) => Kind::Agent(Agent::of_chat(brief.agent)),
        None => kind_of(info.programs.as_deref(), info.alive, info.start.as_ref()),
    }
}

/// 按最近一次输出、最近一次看它的时刻和里面跑的程序算状态。`wait`：AI 终端静默多久算待查看。
pub fn state_of(
    last_output: Option<Instant>,
    seen: Option<Instant>,
    kind: Kind,
    wait: Duration,
    now: Instant,
) -> TermState {
    let Some(at) = last_output else {
        return TermState::Idle;
    };
    let quiet = now.saturating_duration_since(at);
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
    work: Option<Instant>,
    seen: Option<Instant>,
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
    work: Option<Instant>,
    seen: Option<Instant>,
) -> TermState {
    use crate::agent::Status;
    match status {
        Status::Starting | Status::Running => TermState::Running,
        Status::Waiting => TermState::Waiting,
        Status::Idle | Status::Stopped | Status::Failed | Status::Other => match work {
            Some(at) if !seen.is_some_and(|seen| seen >= at) => TermState::Waiting,
            _ => TermState::Idle,
        },
    }
}

/// 对话会话的状态（[`agent_state`]）；程序未响应、停止没生效的也算待查看：要人处理（强制结束）。
pub fn chat_state(
    brief: &crate::agent::Brief,
    work: Option<Instant>,
    seen: Option<Instant>,
) -> TermState {
    match brief.silent || brief.stuck {
        true => TermState::Waiting,
        false => agent_state(brief.status, work, seen),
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

/// 休眠了的会话（终端的 `slept`、对话会话的）。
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
    /// 对话会话已转交给终端
    pub handed: bool,
    /// 对话会话出了要人处理的事：停止未生效、未响应（[`trouble`]）
    pub trouble: Option<&'static str>,
}

/// 对话会话要人处理（强制结束）的事：「停止未生效」「未响应」；没有是 None。
pub fn trouble(brief: Option<&crate::agent::Brief>) -> Option<&'static str> {
    match brief {
        Some(brief) if brief.stuck => Some(tr("停止未生效")),
        Some(brief) if brief.silent => Some(tr("未响应")),
        _ => None,
    }
}

/// 状态写成一个词（行尾、标签、提示里）：静默的、待查看的带上多久。等人看的休眠会话照样写待查看。
pub fn words(look: &Look) -> String {
    if !look.online {
        return tr("状态未知").to_string();
    }
    if !look.alive {
        return tr("已退出").to_string();
    }
    if let Some(trouble) = look.trouble {
        return trouble.to_string();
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
        (TermState::Waiting, Some(quiet)) => tf!("待查看 · {span}", span = span(quiet)),
        (TermState::Waiting, None) => tr("待查看").to_string(),
        (TermState::Quiet, Some(quiet)) => tf!("静默 {span}", span = span(quiet)),
        (TermState::Quiet, None) => tr("静默").to_string(),
        (TermState::Idle, _) if look.handed => tr("已转交").to_string(),
        (TermState::Idle, _) => tr("空闲").to_string(),
        (TermState::Unknown, _) => tr("状态未知").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{Agent, Kind, TermState, hook_state, kind_of, state_of};
    use crate::protocol::SessionStart;

    #[test]
    fn 终端的状态_只有_ai_终端静默久了才待查看() {
        let now = Instant::now() + Duration::from_secs(3600);
        let ago = |secs| Some(now - Duration::from_secs(secs));
        let claude = Kind::Agent(Agent::Claude);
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
    fn 钩子报着状态的_ai_终端不等时长() {
        use crate::protocol::HookState::*;
        let now = Instant::now() + Duration::from_secs(3600);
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
        assert_eq!(Agent::of("claude"), Some(Agent::Claude));
        assert_eq!(Agent::of("Codex.exe"), Some(Agent::Codex));
        assert_eq!(Agent::of("gemini"), Some(Agent::Other));
        assert_eq!(Agent::of("cargo"), None);
        assert_eq!(kind_of(Some(&names(&[])), true, None), Kind::Shell);
        assert_eq!(kind_of(None, true, None), Kind::Command, "没报程序");
        assert_eq!(
            kind_of(Some(&names(&["claude"])), false, None),
            Kind::Shell,
            "已结束"
        );
        assert_eq!(
            kind_of(Some(&names(&["opencode"])), true, None),
            Kind::Agent(Agent::OpenCode)
        );
        // Windows 上 npm 装的 Codex 进程名是 node：看从哪个预设开的
        let codex = SessionStart::command("codex --yolo");
        assert_eq!(
            kind_of(Some(&names(&["node"])), true, Some(&codex)),
            Kind::Agent(Agent::Codex)
        );
        assert_eq!(kind_of(Some(&names(&["node"])), true, None), Kind::Command);
        // 命令写的是脚本（定时任务的自定义命令、npm 的 .cmd）：进程名是 cmd，按命令认
        let script = SessionStart::command("C:\\npm\\claude.cmd --model x");
        assert_eq!(
            kind_of(Some(&names(&["cmd"])), true, Some(&script)),
            Kind::Agent(Agent::Claude)
        );
        // 从 Codex 的预设开的终端里后来跑了 cargo：不算
        assert_eq!(
            kind_of(Some(&names(&["cargo"])), true, Some(&codex)),
            Kind::Command
        );
    }
}
