//! 把字交给终端里刚起来的 AI 程序：新建终端写的第一句话、定时任务的提示词（`crate::tasks`），休眠
//! 恢复后输入的字（`crate::doze`）。
//!
//! 程序画出界面以前收到的字，Claude Code 只放进输入框，跟着的回车不算数：等它起来、闲下来再交
//! （[`wait_ready`]）；交了按回车，字还留在输入框里（启动慢，交的时候还没画出界面）再补按（[`deliver`]）。
//! 发没发出去看屏幕，连着对话的（`crate::native`）还看记录：答得快的，屏幕上来不及看到它在干活。

use std::time::{Duration, Instant};

use fr_core::protocol::HookState;

use crate::archive::agent_of;
use crate::term::{Procs, Session};

/// 输入启动命令以后这么久程序还没起来，算没起来
const START_WAIT: Duration = Duration::from_secs(20);
/// 程序起来以后至少等这么久再看就绪。Codex 0.175 起来后屏幕早就不动了，还要再忙两秒左右，这时交的字
/// 会丢 `?`、按回车发不出去
const READY_MIN: Duration = Duration::from_secs(5);
/// 屏幕这么久没变、程序没在干活，算就绪
const READY_QUIET: Duration = Duration::from_secs(3);
/// 最多等就绪这么久
const READY_WAIT: Duration = Duration::from_secs(90);
/// 粘贴以后等这么久再按回车（同 `crate::term` 的 `term.send`）
const PASTE_SETTLE: Duration = Duration::from_millis(300);
/// 按了回车以后看这么久：字还留在输入框里就补按。启动慢的程序交的时候还没画出界面，过一会儿字才
/// 出现在输入框里
const SENT_CHECK: Duration = Duration::from_secs(15);
/// 字在输入框里、屏幕静了这么久才补按（程序还在画）
const DRAFT_QUIET: Duration = Duration::from_secs(1);
/// 最多补按几次
const RETRIES: usize = 2;

/// [`wait_ready`] 等到的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Up {
    Ready,
    /// 等到最后程序还在干活、在等人确认
    Busy,
    /// 程序没起来，或起来又退出了
    Gone,
}

/// 字怎么写进终端。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Via {
    /// 当成客户端敲的（[`Session::typed`]）：休眠时人敲的字
    Typed,
    /// 替人输入的（[`Session::input`]）：第一句话、提示词，不算有人在用
    Input,
}

/// 输入了启动程序的命令以后（`typed` 那一刻）等它能收字：`program`（程序表里的命令名，见 [`runs`]）
/// 起来满 [`READY_MIN`]、屏幕静了 [`READY_QUIET`]、没在干活和等人确认。
pub(crate) fn wait_ready(session: &Session, program: Option<&str>, typed: Instant) -> Up {
    let mut started: Option<Instant> = None;
    loop {
        std::thread::sleep(Duration::from_millis(200));
        let glance = session.glance();
        if !glance.alive {
            return Up::Gone;
        }
        let running = runs(session, &Procs::take(), program);
        match (running, started) {
            (true, None) => started = Some(Instant::now()),
            // 起来了又退出了（会话号接不上、没登录）
            (false, Some(_)) => return Up::Gone,
            (false, None) if typed.elapsed() >= START_WAIT => return Up::Gone,
            _ => {}
        }
        let Some(at) = started else {
            continue;
        };
        let quiet = glance.quiet.is_some_and(|quiet| quiet >= READY_QUIET);
        if at.elapsed() >= READY_MIN && quiet && !busy(session) {
            return Up::Ready;
        }
        if typed.elapsed() >= READY_WAIT {
            return Up::Busy;
        }
    }
}

/// 把 `text` 粘进程序的输入框，`enter` 的再按回车；回车以后字还留在输入框里（程序还没就绪，回车不算
/// 数）补按，最多 [`RETRIES`] 次。交以前、按回车以前程序不在收字（退出了、在等人确认）的不交、不按，
/// 返回假：字会落进确认框、退出后的 shell 里。
pub(crate) fn deliver(
    session: &Session,
    program: Option<&str>,
    text: &str,
    enter: bool,
    via: Via,
) -> bool {
    if !takes_input(session, program) {
        return false;
    }
    let write = |bytes: Vec<u8>| match via {
        Via::Typed => session.typed(bytes),
        Via::Input => session.input(bytes),
    };
    match via {
        // 照程序开没开括号粘贴（同 `term.send`）
        Via::Typed => session.send(text, true, false),
        // 一律括号粘贴：多行的提示词不会被当成几次回车
        Via::Input => write(fr_core::keys::paste(text, true)),
    }
    if !enter {
        return true;
    }
    std::thread::sleep(PASTE_SETTLE);
    if !takes_input(session, program) {
        return false;
    }
    let at = fr_core::store::now_ms();
    write(b"\r".to_vec());
    confirm(session, program, at, || write(b"\r".to_vec()));
    true
}

/// `at` 按了回车以后看 [`SENT_CHECK`]：干起活来、记录里有了这句就是发出去了；字还留在输入框里、屏幕静了
/// [`DRAFT_QUIET`]、程序闲着，再按回车（`press`）。有人接着打字就不管了。
fn confirm(session: &Session, program: Option<&str>, at: u64, press: impl Fn()) {
    let mut keys = session.keystrokes();
    let mut pressed = Instant::now();
    let mut retries = 0;
    while pressed.elapsed() < SENT_CHECK {
        std::thread::sleep(Duration::from_millis(250));
        let glance = session.glance();
        let sent = busy(session) || session.said() >= at;
        if !glance.alive || session.keystrokes() != keys || sent {
            return;
        }
        let settled = glance.quiet.is_some_and(|quiet| quiet >= DRAFT_QUIET);
        if settled && session.has_draft() && takes_input(session, program) {
            if retries == RETRIES {
                return;
            }
            press();
            retries += 1;
            keys = session.keystrokes();
            pressed = Instant::now();
        }
    }
}

/// 程序在干活、在等人确认（钩子报的、屏幕上的提示）。
fn busy(session: &Session) -> bool {
    matches!(
        session.hook_state(),
        Some(HookState::Working | HookState::Asking)
    ) || session.shows_busy()
}

/// 程序 `program` 在 `session` 里跑着、等着输入。
pub(crate) fn takes_input(session: &Session, program: Option<&str>) -> bool {
    session.is_alive() && runs(session, &Procs::take(), program) && !busy(session)
}

/// `program`（程序表里的命令名）正在 `session` 里跑：认出是它，或在跑的认不出是哪家 AI 程序（自己写的
/// 包装脚本、函数，闲着的 `.cmd` 包装报的是 cmd）；认出是别家的不算。None 是有程序在跑就算。
pub(crate) fn runs(session: &Session, procs: &Procs, program: Option<&str>) -> bool {
    let running = session.running(procs);
    match program {
        Some(program) => {
            (running.iter()).any(|name| agent_of(name).is_none_or(|agent| agent.bin() == program))
        }
        None => !running.is_empty(),
    }
}
