//! 把字交给终端里刚起来的 AI 程序：新建终端写的第一句话、定时任务的提示词（`crate::tasks`），休眠
//! 恢复后输入的字（`crate::doze`）。
//!
//! 程序画出界面以前收到的字，Claude Code 只放进输入框，跟着的回车不算数：等它起来、停在输入框上再交
//! （[`wait_ready`]）；交了按回车，字还留在输入框里（启动慢，交的时候还没画出界面）再补按（[`deliver`]）。画面由插件
//! 认的只看输入框那几行（[`Eye`]）：开场的动画会一直画下去，等不到整个画面静下来。
//! 发没发出去看屏幕，连着对话的（`crate::native`）还看记录：答得快的，屏幕上来不及看到它在干活。
//!
//! 程序没起来的，它最后写了什么见 [`last_words`]。

use std::time::{Duration, Instant};

use fr_core::program::Program;
use fr_core::protocol::HookState;
use fr_core::{keys, term_status, term_text};

use crate::archive::agent_of;
use crate::carry::Line;
use crate::native::{Native, talk::Eye};
use crate::term::{Procs, Session};

/// 输入启动命令以后这么久程序还没起来，算没起来
const START_WAIT: Duration = Duration::from_secs(20);
/// 程序起来以后至少等这么久再看就绪。Codex 0.175 起来后屏幕早就不动了，还要再忙两秒左右，这时交的字
/// 会丢 `?`、按回车发不出去
const READY_MIN: Duration = Duration::from_secs(5);
/// 屏幕这么久没变、程序没在干活，算就绪
const READY_QUIET: Duration = Duration::from_secs(3);
/// 插件认出停在输入框、确认框上，这个样子过了这么久才算：刚起来时输入框会闪一下，接着换成别的（问信任目录）
pub(crate) const STEADY: Duration = Duration::from_secs(1);
/// 最多等就绪这么久；停在确认框上的，从人答完算起
const READY_WAIT: Duration = Duration::from_secs(90);
/// 人自己开的，停在确认框上最多一共等这么久
pub(crate) const ANSWER_WAIT: Duration = Duration::from_secs(600);
/// 屏幕静了这么久，算画完了
const SETTLED: Duration = Duration::from_millis(300);
/// 单独贴的图片路径，最多等程序这么久换成附件；看不出框里写着什么的，过了这么久、屏幕静了就算
const ATTACH_WAIT: Duration = Duration::from_secs(5);
const ATTACH_BLIND: Duration = Duration::from_millis(1500);
/// 按了回车以后看这么久：字还留在输入框里就补按。启动慢的程序交的时候还没画出界面，过一会儿字才
/// 出现在输入框里
const SENT_CHECK: Duration = Duration::from_secs(15);
/// 字在输入框里、这么久没变才补按（程序还在画）
const DRAFT_QUIET: Duration = Duration::from_secs(1);
/// 最多补按几次
const RETRIES: usize = 2;
/// 程序最后写的留几行
const WORDS: usize = 4;
/// 对话框底下的提示：Codex 问信任目录的写着 `enter continue · esc back · ctrl+c quit`。没有插件认画面的靠它；这几句
/// 平时也可能写在输入框底下，不算进程序表的「干活时写的」
const BOX_HINTS: &[&str] = &["enter continue", "esc back"];
/// 在最底下这么多行里找（窄屏幕上折成两行）
const HINT_ROWS: usize = 2;
/// 程序退出了，最多等 shell 这么久画出新的提示符
const PROMPT_WAIT: Duration = Duration::from_secs(2);

/// [`wait_ready`] 等到的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Up {
    Ready,
    /// 等到最后程序还在干活、在等人确认
    Busy,
    /// 程序没起来，或起来又退出了
    Gone,
    /// `stop` 说不等了
    Stopped,
}

/// [`wait_ready`] 每看一次问一下调用的人。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Look {
    Wait,
    /// 插件认出它停在输入框上了：没在干活就算就绪
    Input,
    /// 不等了
    Stop,
}

/// 字怎么写进终端。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Via {
    /// 当成客户端敲的（[`Session::typed`]）：休眠时人敲的字
    Typed,
    /// 替人输入的（[`Session::input`]）：第一句话、提示词，不算有人在用
    Input,
}

/// 看 `program` 停在什么上的（画面由插件认）；没有插件认的是 None。
pub(crate) fn eye(native: &Native, program: Option<&str>) -> Option<Eye> {
    native.eye(Program::by_bin(program?)?)
}

/// 输入了启动程序的命令以后（`typed` 那一刻）等它能收字：`program`（程序表里的命令名，见 [`runs`]）
/// 起来满 [`READY_MIN`]、屏幕静了 [`READY_QUIET`]、没在干活和等人确认；自己往终端报了在等输入的（agy）画完就算，
/// `look` 说停在输入框上了的也不等满。停在确认框上的，等人答最多等 `asking`。
pub(crate) fn wait_ready(
    session: &Session,
    program: Option<&str>,
    typed: Instant,
    asking: Duration,
    mut look: impl FnMut() -> Look,
) -> Up {
    let mut started: Option<Instant> = None;
    // 从什么时候起一直报在等输入；等到什么时候
    let mut told: Option<Instant> = None;
    let mut until = typed + READY_WAIT;
    loop {
        std::thread::sleep(Duration::from_millis(200));
        let glance = session.glance();
        if !glance.alive {
            return Up::Gone;
        }
        let look = look();
        if look == Look::Stop {
            return Up::Stopped;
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
        let quiet = |long: Duration| glance.quiet.is_some_and(|quiet| quiet >= long);
        let idle = (session.told()).is_some_and(|told| told.state == term_status::State::Idle);
        told = idle.then(|| told.unwrap_or_else(Instant::now));
        let up = look == Look::Input
            || told.is_some_and(|since| quiet(SETTLED) || since.elapsed() >= STEADY)
            || at.elapsed() >= READY_MIN && quiet(READY_QUIET);
        if up && !busy(session) {
            return Up::Ready;
        }
        if asks(session) {
            until = until.max((Instant::now() + READY_WAIT).min(typed + asking));
        }
        if Instant::now() >= until {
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
    let text = &*match enter {
        true => session.guarded(text),
        false => text.into(),
    };
    let before = session.sighted(text);
    match via {
        // 照程序开没开括号粘贴（同 `term.send`）
        Via::Typed => session.send(text, true, false),
        // 一律括号粘贴：多行的提示词不会被当成几次回车
        Via::Input => session.input(keys::paste(text, true)),
    }
    if !enter {
        return true;
    }
    session.settle(text, before);
    submit(session, program, via)
}

/// 同 [`deliver`]（替人输入、按回车），后面附着图：程序只把单独贴的一个路径换成附件，贴完话再一张张贴 `images`。
pub(crate) fn deliver_pictured(
    session: &Session,
    program: Option<&str>,
    text: &str,
    images: &[&str],
    eye: &mut Option<Eye>,
) -> bool {
    if !takes_input(session, program) {
        return false;
    }
    let text = session.guarded(text);
    if !text.trim().is_empty() {
        let text = format!("{} ", text.trim_end());
        let before = session.sighted(&text);
        session.input(keys::paste(&text, true));
        session.settle(&text, before);
    }
    let mut taken = true;
    for path in images {
        // 前一张没换成附件的，路径留在框里
        let apart = if taken { "" } else { " " };
        taken = attach(session, &format!("{apart}{path}"), eye);
    }
    submit(session, program, Via::Input)
}

/// 单独贴一张图的路径 `path`，等程序收下：换成附件要先读文件，这时按了回车图就没跟上。返回看没看到它换成了附件。
fn attach(session: &Session, path: &str, eye: &mut Option<Eye>) -> bool {
    // 框里的字、附着几张图
    let mut boxed = || {
        let seen = eye.as_mut().and_then(|eye| eye.draft(session));
        let (text, images) = match seen {
            Some(draft) => (draft.text, draft.images),
            None => (session.drafted()?, 0),
        };
        let (text, marks) = term_text::strip_images(&text);
        Some((text, images + marks))
    };
    let count = |held: &Option<(String, usize)>| held.as_ref().map_or(0, |(_, images)| *images);
    session.part();
    let before = boxed();
    session.input(keys::paste(path, true));
    let from = Instant::now();
    let mut held = (before.clone(), from);
    while from.elapsed() < ATTACH_WAIT {
        std::thread::sleep(Duration::from_millis(50));
        let now = boxed();
        if now != held.0 {
            held = (now, Instant::now());
        }
        let quiet = session.glance().quiet;
        let still = quiet.is_some_and(|quiet| quiet >= SETTLED);
        let settled = match held.0 {
            Some(_) => held.0 != before && held.1.elapsed() >= SETTLED,
            None => still && from.elapsed() >= ATTACH_BLIND,
        };
        if settled {
            break;
        }
    }
    count(&held.0) > count(&before)
}

/// 贴好了：按回车，没算数的补按。程序这时不在收字的不按，返回假。
fn submit(session: &Session, program: Option<&str>, via: Via) -> bool {
    if !takes_input(session, program) {
        return false;
    }
    let press = || match via {
        Via::Typed => session.typed(b"\r".to_vec()),
        Via::Input => session.input(b"\r".to_vec()),
    };
    let at = fr_core::store::now_ms();
    press();
    confirm(session, program, at, press);
    true
}

/// `at` 按了回车以后看 [`SENT_CHECK`]：干起活来、记录里有了这句就是发出去了；字还留在输入框里、[`DRAFT_QUIET`]
/// 没变、程序闲着，再按回车（`press`）。有人接着打字就不管了。
fn confirm(session: &Session, program: Option<&str>, at: u64, press: impl Fn()) {
    let mut keys = session.keystrokes();
    let mut pressed = Instant::now();
    let mut retries = 0;
    // 框里写着什么，从什么时候起是这样
    let mut held = (session.drafted(), Instant::now());
    while pressed.elapsed() < SENT_CHECK {
        std::thread::sleep(Duration::from_millis(250));
        let glance = session.glance();
        let sent = busy(session) || session.said() >= at;
        if !glance.alive || session.keystrokes() != keys || sent {
            return;
        }
        let now = session.drafted();
        if now != held.0 {
            held = (now, Instant::now());
        }
        // 读不出框里写着什么的，看整个屏幕
        let settled = match held.0 {
            Some(_) => held.1.elapsed() >= DRAFT_QUIET,
            None => glance.quiet.is_some_and(|quiet| quiet >= DRAFT_QUIET),
        };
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

/// 输入到终端里的一行命令。
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Typed {
    pub line: Line,
    /// 输入以前屏幕上的字：重新启动时再输入的是同一行，以前的不算
    pub before: String,
}

impl Typed {
    /// 屏幕 `screen` 上命令运行过了，又停在输入以前的提示符上。提示符带时间、退出码的认不出来。
    fn over(&self, screen: &str) -> bool {
        let last = |text: &str| -> String {
            let line = text.lines().rev().find(|line| !line.trim().is_empty());
            line.unwrap_or_default().trim().to_string()
        };
        let line = solid(self.line.text());
        let times = |text: &str| places(&solid(text), &line).len();
        let prompt = last(&self.before);
        !prompt.is_empty() && last(screen) == prompt && times(screen) > times(&self.before)
    }

    /// shell 收下了这一行：屏幕 `screen` 上它后面又写了别的。启动脚本还没跑完的 shell，先打的字只回显在那里，
    /// 或者还看不到。
    fn read(&self, screen: &str) -> bool {
        let (line, screen) = (solid(self.line.text()), solid(screen));
        let found = places(&screen, &line);
        found.len() > places(&solid(&self.before), &line).len()
            && (found.last()).is_some_and(|at| at + line.len() < screen.len())
    }
}

/// 输入的命令 `typed`，shell 收下了。
pub(crate) fn taken(session: &Session, typed: &Typed) -> bool {
    typed.read(&session.tail_text(usize::MAX))
}

/// 输入的命令 `typed` 运行完了：又回到了输入以前的提示符。
pub(crate) fn finished(session: &Session, typed: &Typed) -> bool {
    let quiet = session.glance().quiet;
    quiet.is_some_and(|quiet| quiet >= SETTLED) && typed.over(&session.tail_text(usize::MAX))
}

/// 去掉空白：窄屏幕上命令折成几行，折的地方空白也不一样。
fn solid(text: &str) -> Vec<char> {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// `part` 在 `text` 里的各处。
fn places(text: &[char], part: &[char]) -> Vec<usize> {
    let all = text.windows(part.len().max(1)).enumerate();
    all.filter(|(_, w)| *w == part).map(|(at, _)| at).collect()
}

/// 输入的命令 `typed` 运行过、又退出了：程序最后写的几行，什么都没写是空的。
pub(crate) fn last_words(session: &Session, typed: &Typed) -> String {
    let since = Instant::now();
    loop {
        let glance = session.glance();
        let settled = glance.quiet.is_some_and(|quiet| quiet >= SETTLED)
            && glance.column.is_some_and(|column| column > 0);
        if settled || !glance.alive || since.elapsed() >= PROMPT_WAIT {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    said_after(&session.tail_text(usize::MAX), typed).join("\n")
}

/// 屏幕 `screen` 上命令 `typed` 以后、新的提示符以前写的，留最后 [`WORDS`] 行：下载的进度在前面，原因在
/// 后面。调用栈、标出错位置的那些行不要。
fn said_after<'a>(screen: &'a str, typed: &Typed) -> Vec<&'a str> {
    let lines: Vec<&str> = (screen.lines().map(str::trim))
        .filter(|line| !line.is_empty())
        .collect();
    let (screen, rows): (Vec<char>, Vec<usize>) = (lines.iter().enumerate())
        .flat_map(|(at, line)| solid(line).into_iter().map(move |c| (c, at)))
        .unzip();
    let before = solid(&typed.before);
    // 这次的、最早的在哪
    let find = |part: &[char]| {
        let found = places(&screen, part);
        let this = found.get(places(&before, part).len()).or(found.last());
        Some((*this?, *found.first()?))
    };
    let typed = solid(typed.line.text());
    let whole = find(&typed);
    // 命令的开头滚出屏幕了的，照它的末尾找
    let end = whole.map(|(at, _)| at + typed.len()).or_else(|| {
        let tail = &typed[typed.len().saturating_sub(40)..];
        find(tail).map(|(at, _)| at + tail.len())
    });
    let from = end.map_or(0, |end| rows[end - 1] + 1);
    let mut said = lines[from..].to_vec();
    // 新的提示符；两行的提示符，上面那行和最早那次命令上面那行一样（以后几次的上面是前一次写的）
    said.pop();
    let above = whole.and_then(|(_, first)| lines.get(rows[first].checked_sub(1)?));
    if above.is_some() && said.last() == above {
        said.pop();
    }
    let noise = |line: &&str| {
        line.starts_with("at ")
            || line.starts_with("+ ")
            || line.chars().all(|c| "^~| ".contains(c))
    };
    said.retain(|line| !noise(line));
    let skip = said.len().saturating_sub(WORDS);
    said.split_off(skip)
}

/// 程序在干活、在等人确认（钩子报的、连着的对话认出来的、屏幕上的提示）。
pub(crate) fn busy(session: &Session) -> bool {
    session.hook_state() == Some(HookState::Working) || session.shows_busy() || asks(session)
}

/// 停在要人答的框上：要登录、问信不信任目录、要批准。
pub(crate) fn asks(session: &Session) -> bool {
    session.hook_state() == Some(HookState::Asking)
        || (session.posing()).unwrap_or_else(|| session.shows(HINT_ROWS, BOX_HINTS))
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

#[cfg(test)]
mod tests {
    use super::{Typed, said_after};

    fn typed(line: &str) -> Typed {
        Typed {
            line: line.into(),
            before: String::new(),
        }
    }

    #[test]
    fn 没起来时写的_从命令以后算起_不要新的提示符() {
        let run = "docker run -it --rm --name kuai-1 node:22-bookwrom claude --session-id 5f1c";
        let reason = "docker: Error response from daemon: manifest for node:22-bookwrom not found";
        let screen = format!(
            "Welcome\n\ndev@web:~/app$ docker run -it --rm --name kuai-1\nnode:22-bookwrom claude \
             --session-id 5f1c\nUnable to find image 'node:22-bookwrom' locally\n{reason}\n\n\
             dev@web:~/app$\n\n"
        );
        let local = "Unable to find image 'node:22-bookwrom' locally";
        assert_eq!(said_after(&screen, &typed(run)), [local, reason]);

        // 重新启动，敲的是同一行：前一次的不算
        let again = Typed {
            line: run.into(),
            before: screen.clone(),
        };
        let twice = format!("{} {run}\n{reason}\ndev@web:~/app$", screen.trim_end());
        assert_eq!(said_after(&twice, &again), [reason]);
        assert!(again.over(&twice));
        // 前面的滚出去了，剩这一次的
        let kept = format!("dev@web:~/app$ {run}\n{reason}\ndev@web:~/app$");
        assert_eq!(said_after(&kept, &again), [reason]);

        // 两行的提示符；命令的开头滚出去了、下载写了一屏：留最后几行
        let screen = "~/app on main\n> claude\nclaude: command not found\n~/app on main\n>";
        let claude = typed("claude");
        assert_eq!(said_after(screen, &claude), ["claude: command not found"]);
        let pulling: String = (0..40)
            .map(|n| format!("layer {n}: Pull complete\n"))
            .collect();
        let screen = format!("--session-id 5f1c\n{pulling}{reason}\n$");
        let said = said_after(&screen, &typed(run));
        assert_eq!((said.len(), said[3]), (4, reason));

        // 又回到提示符才算运行完：刚敲、还没回显的不算，在函数里等着的不算
        let first = Typed {
            line: "claude".into(),
            before: "Welcome\n$ ".into(),
        };
        assert!(!first.over("Welcome\n$ "));
        assert!(!first.over("Welcome\n$ claude"));
        assert!(!first.over("Welcome\n$ claude\n正在检查…"));
        assert!(first.over("Welcome\n$ claude\nclaude: command not found\n$ \n\n"));
        assert!(!Typed::default().over("$ "));

        // 调用栈、PowerShell 标的位置不要；什么都没写的是空的
        let screen = "$ claude\nfile:///cli.js:12\n    throw new Error(\"x\")\n    ^\n\nError: x\n    \
                      at main (cli.js:12)\n    at run (cli.js:90)\n\nNode.js v24.21.0\n$";
        let said = said_after(screen, &claude);
        assert_eq!(said[2..], ["Error: x", "Node.js v24.21.0"]);
        assert!(said_after("$ claude\n$", &claude).is_empty());
        assert!(said_after("", &claude).is_empty());
    }
}
