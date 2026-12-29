//! Windows 通知区的图标：常驻进程在运行，Kuai 没开着也看得到、管得了（打开 Kuai、重启、关闭……）。
//!
//! 图标由单独的一个进程画（`kuai --tray`，见 [`ui`]），从固定入口 `~/.kuai/bin/kuai.exe` 起：Windows 按
//! 程序的路径记「要不要显示在任务栏上」，常驻进程自己的路径带着版本号，每次更新用户的选择就丢了。它也出不了
//! 差错拖累常驻进程。
//!
//! 两边在它的标准输入输出上说话，一行一条 JSON：常驻进程把现在的情况给它（[`Say`]，变了才给），它把人点的
//! 交回来（[`Do`]）。常驻进程退出，管子断了，它跟着退出，图标就没了。
//!
//! 只在桌面上有：经 ssh 拉起的在会话 0，没有通知区。测试实例、开发版（`FR_KUAID_HOME`）不挂，免得和平时那个
//! 混在一起；要看它的样子设 `FR_KUAID_TRAY=1`。

mod icon;
mod menu;
mod ui;

use std::io::{BufRead as _, BufReader, Write as _};
use std::os::windows::process::CommandExt as _;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use fr_core::session_state::{Doing, Kind, doing, kind_of_info};
use fr_core::store::Op;
use serde::{Deserialize, Serialize};
use windows_sys::Win32::System::Threading::DETACHED_PROCESS;

use crate::conn::Shared;
use crate::sync::LockExt as _;

pub use ui::run;

/// 起图标进程的参数。
pub const FLAG: &str = "--tray";
/// 隔这么久看一次要不要告诉它
const TICK: Duration = Duration::from_secs(2);
/// 它自己退出了，隔这么久再起（起来不到这么久就又退出的，越隔越久）
const AGAIN: Duration = Duration::from_secs(5);
const AGAIN_MAX: Duration = Duration::from_secs(300);

/// 图标挂着
static SHOWN: AtomicBool = AtomicBool::new(false);
/// 常驻进程要退出了，不再挂（见 [`stop`]）
static STOPPING: AtomicBool = AtomicBool::new(false);
/// 叫陪着图标的线程停下
static QUIT: Mutex<Option<Sender<Do>>> = Mutex::new(None);

/// 图标挂着：常驻进程不因为闲着退出，不然图标自己没了。
pub fn shown() -> bool {
    SHOWN.load(Ordering::Relaxed)
}

/// 去掉图标，等它的进程退出：常驻进程退出前调。不等的话它迟一点才发现管子断了，新起来的那个的图标会和它
/// 的并排一会儿；卸载时它的程序文件也删不掉。
pub fn stop() {
    STOPPING.store(true, Ordering::Relaxed);
    if let Some(quit) = QUIT.locked().take() {
        let _ = quit.send(Do::Quit);
    }
    let until = Instant::now() + Duration::from_secs(2);
    while shown() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// 常驻进程给图标的。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Say {
    State(State),
    /// 在浏览器中打开：由它打开，点菜单的是它，窗口才到得了前面
    Browse(String),
}

/// 图标、菜单上写的。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct State {
    version: String,
    /// 从什么时候运行的（1970 年以来的秒）
    since: u64,
    /// 会话：全部、正在工作的、等人处理的
    sessions: usize,
    working: usize,
    waiting: usize,
    /// 关闭时要结束的（程序还在运行的）
    alive: usize,
    /// 其中的 AI 会话：关闭后转为休眠
    agents: usize,
    /// 启用着的定时任务
    tasks: usize,
    awake: bool,
    sleep: bool,
    /// 开着网页访问
    web: bool,
    log: PathBuf,
}

/// 人在菜单上点的。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Do {
    Awake(bool),
    Sleep(bool),
    Browse,
    Restart,
    Close,
    /// 不是人点的：[`stop`]，或者图标进程自己退出了
    Quit,
}

/// 这台电脑上的 Kuai：它启动时写在 `~/.kuai/run/kuai.json`（见 fr-ui 的 `instance`）。没有就不给「打开 Kuai」。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct App {
    exe: PathBuf,
    /// 界面的语言（`zh-CN`、`en`）
    lang: String,
}

impl App {
    fn read() -> Option<App> {
        let file = crate::dirs::kuai_root().join("run").join("kuai.json");
        let app: App = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
        app.exe.is_file().then_some(app)
    }
}

/// 常驻进程起来以后挂上图标，照设置（[`fr_core::store::Store::tray_off`]）显示、去掉。
pub fn start(shared: &Arc<Shared>) {
    let asked = std::env::var_os("FR_KUAID_TRAY").is_some_and(|on| on == "1");
    if crate::win::session_id() == 0 || (crate::dirs::isolated() && !asked) {
        return;
    }
    let shared = shared.clone();
    let _ = std::thread::Builder::new()
        .name("kuaid-tray".into())
        .spawn(move || {
            let mut wait = AGAIN;
            while !STOPPING.load(Ordering::Relaxed) {
                if shared.workspaces.get().tray_off {
                    std::thread::sleep(TICK);
                    continue;
                }
                let began = Instant::now();
                SHOWN.store(true, Ordering::Relaxed);
                let ran = show(&shared);
                SHOWN.store(false, Ordering::Relaxed);
                if let Err(err) = ran {
                    crate::daemon::log(&format!("System tray icon: {err:#}"));
                }
                if shared.workspaces.get().tray_off || STOPPING.load(Ordering::Relaxed) {
                    continue;
                }
                wait = match began.elapsed() > AGAIN_MAX {
                    true => AGAIN,
                    false => (wait * 2).min(AGAIN_MAX),
                };
                std::thread::sleep(wait);
            }
        });
}

/// 起一个图标进程，陪着它到它退出、设置里关掉。
fn show(shared: &Arc<Shared>) -> Result<()> {
    let entry = crate::entry::path();
    let exe = match entry.is_file() {
        true => entry,
        false => crate::exe()?,
    };
    let mut child = Command::new(&exe)
        .arg(FLAG)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        // 它是控制台程序：不要控制台窗口，也不多起一个 conhost
        .creation_flags(DETACHED_PROCESS)
        .spawn()
        .with_context(|| format!("起不了 {}", exe.display()))?;
    let ran = talk(shared, &mut child);
    // 管子断了它自己退出；万一卡住了也不留
    drop(child.stdin.take());
    let until = Instant::now() + Duration::from_secs(2);
    while matches!(child.try_wait(), Ok(None)) {
        if Instant::now() > until {
            let _ = child.kill();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    ran
}

fn talk(shared: &Arc<Shared>, child: &mut Child) -> Result<()> {
    let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
    let (mut to, from) = (
        stdin.context("没有标准输入")?,
        stdout.context("没有标准输出")?,
    );
    // 人点的，和它退出了
    let (tx, clicks) = channel();
    *QUIT.locked() = Some(tx.clone());
    let _quit = Quit;
    std::thread::Builder::new()
        .name("kuaid-tray-in".into())
        .spawn(move || {
            for line in BufReader::new(from).lines().map_while(Result::ok) {
                if let Ok(what) = serde_json::from_str::<Do>(&line)
                    && tx.send(what).is_err()
                {
                    return;
                }
            }
            // 它退出了
            let _ = tx.send(Do::Quit);
        })?;
    let mut say = |what: &Say| -> std::io::Result<()> {
        let mut line = serde_json::to_vec(what)?;
        line.push(b'\n');
        to.write_all(&line)?;
        to.flush()
    };
    let mut told = None;
    loop {
        if shared.workspaces.get().tray_off {
            return Ok(());
        }
        let now = state(shared);
        if told.as_ref() != Some(&now) {
            if say(&Say::State(now.clone())).is_err() {
                return Ok(());
            }
            told = Some(now);
        }
        let what = match clicks.recv_timeout(TICK) {
            Ok(what) => what,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => Do::Quit,
        };
        if what == Do::Quit {
            return Ok(());
        }
        if let Some(url) = act(shared, &what)
            && say(&Say::Browse(url)).is_err()
        {
            return Ok(());
        }
    }
}

/// 丢掉时忘掉叫停用的那一头。
struct Quit;

impl Drop for Quit {
    fn drop(&mut self) {
        QUIT.locked().take();
    }
}

/// 照人点的办；要它在浏览器中打开的，返回地址。
fn act(shared: &Arc<Shared>, what: &Do) -> Option<String> {
    let apply = |op: Op| {
        if let Err(err) = shared.workspaces.apply(&[op]) {
            crate::daemon::log(&format!("System tray: could not save settings: {err:#}"));
        }
    };
    match what {
        Do::Awake(on) => {
            apply(Op::SetAwake { on: *on });
            crate::awake::Awake::nudge(shared);
        }
        Do::Sleep(on) => apply(Op::SetSleep { on: *on, after: 0 }),
        Do::Browse => match shared.web.code() {
            Ok(code) => return Some(code.url),
            Err(err) => crate::daemon::log(&format!(
                "System tray: could not open web interface: {err:#}"
            )),
        },
        // 退出前要等这个线程把图标去掉：在别的线程上办
        Do::Restart => {
            crate::daemon::log("System tray: restart");
            let shared = shared.clone();
            std::thread::spawn(move || {
                let err = shared.restart();
                crate::daemon::log(&format!("Restart failed: {err:#}"));
            });
        }
        Do::Close => {
            crate::daemon::log("System tray: shutdown");
            let shared = shared.clone();
            std::thread::spawn(move || shared.close());
        }
        Do::Quit => {}
    }
    None
}

fn state(shared: &Shared) -> State {
    let store = shared.workspaces.get();
    let list = shared.terms.sessions();
    let count = |want: Doing| list.iter().filter(|info| doing(info) == want).count();
    let status = shared.info();
    State {
        version: status.version,
        since: shared.since(),
        sessions: list
            .iter()
            .filter(|info| doing(info) != Doing::Closed)
            .count(),
        working: count(Doing::Running),
        waiting: count(Doing::Waiting),
        alive: list.iter().filter(|info| info.alive).count(),
        agents: list
            .iter()
            .filter(|info| info.alive && matches!(kind_of_info(info), Kind::Agent(_)))
            .count(),
        tasks: shared.tasks.counts().0,
        awake: !store.awake_off,
        sleep: !store.sleep_off,
        web: shared.web.enabled(),
        log: crate::dirs::kuai_root().join("run").join("kuaid.log"),
    }
}
