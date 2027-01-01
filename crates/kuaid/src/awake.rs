//! AI 干活时不让这台电脑睡眠（「常驻进程」里的开关，`Store::awake_off` 关掉）。
//!
//! 每 10 秒看一次：终端里的 AI 程序（归档认得的那几个）最近一分钟干过活、钩子报着等人确认，或者自己停下了、派出去的
//! 子任务和放到后台的命令还在做事（渲染、编译；开发服务器不算，见 [`crate::native::Native::pursuing`]），就挡住睡眠
//! （等你的也挡：睡了就没法在手机上批）；都停了再过两分钟放开，干一阵停一阵的不来回切。只挡睡眠，屏幕照常关闭。
//! Windows 用 `SetThreadExecutionState`（只对调用的线程算数，放在自己的线程里）；Linux 起
//! `systemd-inhibit --what=sleep … cat`，放开时关掉它的标准输入。挡不了（没有 systemd）的，原因报给
//! 界面，下次又有会话干活时再试。

use crate::sync::LockExt as _;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use fr_core::i18n::tr;

use crate::conn::Shared;
use crate::term::Procs;

/// 看的间隔、终端里的 AI 程序多久以内干过活算在干活、都停了再等多久放开
struct Timing {
    tick: Duration,
    recent: Duration,
    linger: Duration,
}

/// 测试用：设了 `FR_KUAID_AWAKE_FAST` 时间隔 0.3 秒、算干活 3 秒、放开前等 2 秒。
fn timing() -> &'static Timing {
    static TIMING: std::sync::OnceLock<Timing> = std::sync::OnceLock::new();
    TIMING.get_or_init(|| match std::env::var_os("FR_KUAID_AWAKE_FAST") {
        Some(_) => Timing {
            tick: Duration::from_millis(300),
            recent: Duration::from_secs(3),
            linger: Duration::from_secs(2),
        },
        None => Timing {
            tick: Duration::from_secs(10),
            recent: Duration::from_secs(60),
            linger: Duration::from_secs(120),
        },
    })
}

#[derive(Default)]
pub struct Awake {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// 上一次看的时候在干活的会话有几个
    working: usize,
    /// 最近一次有会话在干活的时候
    last_working: Option<Instant>,
    hold: Option<Hold>,
    /// 上一次挡不了的原因；放开以后（没有会话在干活、关了开关）清掉，下次再试
    error: String,
}

/// 该不该挡：开着，有会话在干活或者刚干完不到 `linger`。
fn wanted(on: bool, last_working: Option<Instant>, now: Instant, linger: Duration) -> bool {
    on && last_working.is_some_and(|at| now.saturating_duration_since(at) < linger)
}

impl Awake {
    /// 起看的线程（常驻进程启动时）。
    pub fn start(shared: &Arc<Shared>) {
        let weak = Arc::downgrade(shared);
        let _ = std::thread::Builder::new()
            .name("kuaid-awake".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(timing().tick);
                    let Some(shared) = weak.upgrade() else {
                        return;
                    };
                    shared.awake.tick(&shared);
                }
            });
    }

    /// 开关改了：马上看一次，不等下一轮。
    pub fn nudge(shared: &Arc<Shared>) {
        let shared = shared.clone();
        let _ = std::thread::Builder::new()
            .name("kuaid-awake-now".into())
            .spawn(move || shared.awake.tick(&shared));
    }

    fn tick(&self, shared: &Shared) {
        let on = !shared.workspaces.get().awake_off;
        // 关着不数（数要列进程）
        let working = if on { working(shared) } else { 0 };
        let now = Instant::now();
        let mut state = self.state.locked();
        state.working = working;
        if working > 0 {
            state.last_working = Some(now);
        }
        let want = wanted(on, state.last_working, now, timing().linger);
        // 挡着的没了（Linux 上 systemd-inhibit 中途退出）：不再报挡着，还要挡的下面重新挡
        if state.hold.as_mut().is_some_and(|hold| !hold.alive()) {
            crate::daemon::log("Sleep inhibitor exited");
            state.hold = None;
        }
        match (want, state.hold.is_some()) {
            (true, false) if state.error.is_empty() => match Hold::take() {
                Ok(hold) => {
                    crate::daemon::log(&format!(
                        "Preventing sleep while {working} sessions are active"
                    ));
                    state.hold = Some(hold);
                }
                Err(err) => {
                    crate::daemon::log(&format!("Could not prevent sleep: {err:#}"));
                    state.error = format!("{err:#}");
                }
            },
            (false, true) => {
                crate::daemon::log("Released sleep inhibitor");
                state.hold = None;
            }
            (false, false) => state.error.clear(),
            _ => {}
        }
    }

    /// `daemon.status` 里的这一项。
    pub fn status(&self, on: bool) -> fr_core::protocol::Awake {
        let state = self.state.locked();
        fr_core::protocol::Awake {
            on,
            working: if on { state.working } else { 0 },
            held: state.hold.is_some(),
            error: state.error.clone(),
        }
    }
}

/// 在干活的会话有几个：最近一分钟干过活、钩子报着等人确认、后台的活还没完的 AI 终端。
pub(crate) fn working(shared: &Shared) -> usize {
    let procs = Procs::take();
    (shared.terms.all().iter())
        .filter(|session| session.is_alive())
        .filter(|session| {
            session.hook_state() == Some(fr_core::protocol::HookState::Asking)
                || (session.last_work()).is_some_and(|at| at.elapsed() < timing().recent)
                || shared.native.pursuing(&session.id)
        })
        .filter(|session| {
            (session.running(&procs).iter()).any(|name| crate::archive::agent_of(name).is_some())
        })
        .count()
}

/// 挡着睡眠；丢掉就放开。
#[cfg(windows)]
struct Hold {
    /// 丢掉它，挡着的线程就放开、退出
    _stop: std::sync::mpsc::Sender<()>,
}

#[cfg(windows)]
impl Hold {
    fn take() -> Result<Hold> {
        use windows_sys::Win32::System::Power::{
            ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
        };
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        let (done, started) = std::sync::mpsc::channel::<bool>();
        std::thread::Builder::new()
            .name("kuaid-awake-hold".into())
            .spawn(move || {
                // SAFETY: 只改这个线程的执行状态；线程退出前改回去
                let held = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
                let _ = done.send(held != 0);
                if held == 0 {
                    return;
                }
                // 发送的一方丢掉时返回
                let _ = stopped.recv();
                // SAFETY: 同上
                unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
            })?;
        match started.recv() {
            Ok(true) => Ok(Hold { _stop: stop }),
            _ => anyhow::bail!("{}", tr("系统拒绝阻止睡眠")),
        }
    }

    /// 还挡着：挡着的线程是自己的，一直在。
    fn alive(&mut self) -> bool {
        true
    }
}

#[cfg(unix)]
struct Hold {
    child: std::process::Child,
}

#[cfg(unix)]
impl Hold {
    fn take() -> Result<Hold> {
        use std::io::Read as _;
        use std::process::{Command, Stdio};
        let why = tr("AI 会话正在工作");
        let spawned = Command::new("systemd-inhibit")
            .args(["--what=sleep", "--who=Kuai", "--mode=block"])
            .arg(format!("--why={why}"))
            .arg("cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match spawned {
            Ok(child) => child,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                anyhow::bail!("{}", tr("未找到 systemd-inhibit"))
            }
            Err(err) => return Err(err.into()),
        };
        // 不让挡（没有 logind、没有权限）的马上就退出
        std::thread::sleep(Duration::from_millis(300));
        if child.try_wait()?.is_some() {
            let mut reason = String::new();
            if let Some(mut stderr) = child.stderr.take() {
                let _ = stderr.read_to_string(&mut reason);
            }
            let reason = reason.trim();
            match (reason.is_empty(), reason.contains("Access denied")) {
                (true, _) => anyhow::bail!("{}", tr("systemd-inhibit 已退出")),
                // logind 的默认策略：经 SSH 登录、开机时拉起的普通用户不能挡睡眠（本机登录的、root 可以）
                (false, true) => {
                    anyhow::bail!("{}", tr("无权限：仅本机登录的用户和 root 可阻止睡眠"))
                }
                (false, false) => anyhow::bail!("{reason}"),
            }
        }
        Ok(Hold { child })
    }

    /// 还挡着：systemd-inhibit 还在（中途被结束、logind 重启时它会退出）。
    fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

#[cfg(unix)]
impl Drop for Hold {
    fn drop(&mut self) {
        // 关掉标准输入，cat 读到结尾就退出，systemd-inhibit 跟着放开
        drop(self.child.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 开着时干活就挡_停了两分钟才放开() {
        let (now, linger) = (Instant::now(), Duration::from_secs(120));
        assert!(!wanted(true, None, now, linger));
        assert!(wanted(true, Some(now), now, linger));
        assert!(wanted(
            true,
            Some(now - Duration::from_secs(119)),
            now,
            linger
        ));
        assert!(!wanted(
            true,
            Some(now - Duration::from_secs(121)),
            now,
            linger
        ));
        assert!(!wanted(false, Some(now), now, linger));
    }

    #[cfg(unix)]
    #[test]
    fn 挡着的进程退出了就不算挡着() {
        let child = std::process::Command::new("sh")
            .args(["-c", "exit 0"])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut hold = Hold { child };
        let deadline = Instant::now() + Duration::from_secs(5);
        while hold.alive() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!hold.alive());
    }

    #[test]
    fn 挡着睡眠_丢掉就放开() {
        // Linux 的测试机上可能没有 logind：挡不了时报出原因，不算失败
        match Hold::take() {
            Ok(hold) => drop(hold),
            Err(err) => assert!(!format!("{err:#}").is_empty()),
        }
    }
}
