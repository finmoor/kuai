//! 休眠的终端（什么时候休眠、怎么恢复见 `crate::doze`）：里面的 AI 程序结束了，会话和最后的画面留在
//! 登记表里，「继续」或往里输入时接回原来的会话。
//!
//! - 休眠的会话是登记表里一个没有进程的 [`Session`]（伪终端那一层是 [`Ended`]，`asleep` 带着恢复要用的
//!   [`Plan`]）。编号、开出来的时刻照旧，名字、预设（见 `crate::names`）也就照旧；画面从存下的输出还原，
//!   客户端照常接上、收到还原的那一段。存在 `~/.kuai/asleep/<编号>.json`、`.bin`，常驻进程重启后读回来
//!   （[`Registry::restore_asleep`]）。
//! - 「继续」（`term.wake`，[`Asleep::begin`]）不带输入地开始恢复；往里输入的字记下（[`Asleep::type_in`]），
//!   第一下也开始恢复（命令行的 `send`、`keys`）。恢复时另起一个同编号的会话，先不放进登记表
//!   （[`Registry::wake_begin`]），`crate::doze` 在里面输入恢复的命令、等程序就绪；就绪了放进登记表换掉
//!   休眠的那个，接着的客户端搬过去（[`Registry::wake_done`]），再交出记下的字。没接上就结束新会话、
//!   记下原因（[`Registry::wake_failed`]），休眠的留着，再「继续」或按回车重试。

use crate::sync::LockExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, Result};
use fr_core::moment::Moment;
use fr_core::protocol::{HookState, SleepReason, TermMark, TermSlept};
use fr_core::tf;
use serde::{Deserialize, Serialize};

use super::tree::Tree;
use crate::homes::Used;

use super::{
    Activity, Caller, Client, Ended, Inner, Launch, Registry, SPINNER_ROWS, Screen, Session, Size,
    Spawn, State, interrupt_hints, marks_message, push_dump,
};

/// 只读画面（休眠的、归档的）不再把鼠标、焦点交给程序：程序已经不在了，拖选、滚轮、复制都由客户端自己
/// 处理。接在还原的输出后面。
pub(crate) const READ_ONLY_MODES: &[u8] =
    b"\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1004l\x1b[?1005l\x1b[?1006l";

/// 怎么让会话休眠（[`Registry::put_to_sleep`]）。
#[derive(Debug, Clone, Copy)]
pub enum Sleep {
    /// 闲置了这么久（自动休眠）：先存进盘再结束程序，存不下就不休眠；结束前再核对一遍还闲着（这期间
    /// 有人接上来、按了回车、程序又干活了就作罢）
    Idle(Duration),
    /// 程序已经没了（电脑重启、托管进程被结束）：存不下也留在内存里，常驻进程停下、升级交接前再存
    Gone,
    /// 用户叫它马上休眠（右键「休眠」、`kuai session sleep`）：同闲置的先存进盘、存不下不休眠，但不看
    /// 闲了多久、有没有人接着
    Now,
}

/// 恢复要用的（和画面一起存进盘）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    /// AI 程序（`claude` 这样）
    pub program: String,
    /// 程序那边的会话号
    pub resume: String,
    /// 恢复时在 shell 里输入的命令：带上了会话号、权限模式（钩子、代理由 `crate::doze` 输入时再加）
    pub command: String,
    /// 休眠前状态行上的权限模式（编号同 [`fr_core::agent_view::MODES`]）：恢复后没换回来的换回去。读不出是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mode: String,
    /// AI 程序实际的工作目录（在终端里 `cd` 过再开的）：恢复时 shell 开在这里；没有的开在终端的目录
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// AI 程序用着哪几个目录（哪个账号）：归档、「继续」照它（`command` 里已经带上了）；查不到是 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<Used>,
    /// 对话的标题：窗口标题里没有会话名的照它起名（见 [`fr_core::session_name::titled`]）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// 当时连着对话：对话在共用的后台服务里的（OpenCode），恢复时不能让它自己另起一个（见 `crate::proxy::adjust`），
    /// 不然对话页接不回去
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub linked: bool,
    pub reason: SleepReason,
    /// 结束程序时释放的内存（字节）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freed: Option<u64>,
    /// 什么时候休眠的（1970 年以来的秒数）
    pub at: u64,
}

/// 照着建休眠的会话的（[`Registry::put_asleep`]）：常驻进程意外退出前存下的画面（见 `crate::archive`）。
pub struct Snapshot {
    pub id: String,
    pub key: String,
    pub cwd: String,
    pub created: u64,
    pub size: Size,
    pub dump: Vec<u8>,
    pub marks: Vec<TermMark>,
    /// 最近一次干活
    pub work: Option<Moment>,
}

/// 盘上的一个（`<编号>.json`，画面在 `<编号>.bin`）。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Stored {
    id: String,
    key: String,
    cwd: String,
    created: u64,
    cols: u16,
    rows: u16,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    marks: Vec<TermMark>,
    /// 最近一次干活：和「看过」的时刻比先后，存到秒会让做完就看过的又成了没看过
    #[serde(default, skip_serializing_if = "Option::is_none")]
    work_ms: Option<Moment>,
    /// 更早的程序存的（秒）
    #[serde(default, skip_serializing)]
    work: Option<u64>,
    plan: Plan,
}

/// 一个休眠的会话（[`Session::asleep`]）。
pub struct Asleep {
    pub plan: Plan,
    wake: Mutex<Wake>,
}

#[derive(Default)]
struct Wake {
    /// 记下的输入（见 [`Asleep::type_in`]）
    typed: String,
    /// 输入了回车：交出去时按回车。之后再输入的不收
    enter: bool,
    /// 正在恢复（新会话还没开出来时也算）
    busy: bool,
    /// 正在恢复的新会话（还没放进登记表）：钩子报的转给它
    next: Option<Arc<Session>>,
    /// 上一次没接上：为什么
    failed: Option<String>,
    /// 要换成新程序了，恢复到一半作罢（见 [`Registry::wake_later`]）
    later: bool,
}

/// 升级交接时带给新程序的休眠会话：在恢复的接着恢复，上次没接上的留着原因（[`Registry::pending`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    id: String,
    /// 记下的输入
    #[serde(default, skip_serializing_if = "String::is_empty")]
    typed: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    enter: bool,
    /// 上次没接上的原因；没有的是在恢复
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failed: Option<String>,
}

impl Asleep {
    fn new(plan: Plan) -> Asleep {
        Asleep {
            plan,
            wake: Mutex::default(),
        }
    }

    /// 列表里的（[`fr_core::protocol::TermInfo::slept`]）。
    pub fn slept(&self) -> TermSlept {
        let wake = self.wake.locked();
        TermSlept {
            reason: self.plan.reason,
            freed: self.plan.freed,
            at: self.plan.at,
            waking: wake.busy,
            failed: wake.failed.clone(),
            typed: wake.typed.clone(),
            enter: wake.enter,
            program: self.plan.program.clone(),
            // 看画面，`Session::info` 填
            full_screen: false,
        }
    }

    /// 正在恢复的新会话。
    pub fn next(&self) -> Option<Arc<Session>> {
        self.wake.locked().next.clone()
    }

    /// 没开始恢复就作罢（没人管恢复、会话已经不在了）：不再算在恢复。
    pub(crate) fn wake_cancelled(&self) {
        self.wake.locked().busy = false;
    }

    /// 拿走记下的输入：字和要不要按回车。
    pub fn take_typed(&self) -> (String, bool) {
        let mut wake = self.wake.locked();
        (
            std::mem::take(&mut wake.typed),
            std::mem::take(&mut wake.enter),
        )
    }

    /// 往休眠的会话里输入的（见 [`Session::input`]）：可显示的字、粘贴的记下，退格删一个字，Ctrl+C、
    /// Ctrl+U 清空，回车记下（之后再输入的不收）；方向键、Alt 加键、终端的应答这些不管。返回要不要开始
    /// 恢复：输入了字、退格、回车就开始（正在恢复的不用再开始）；上一次没接上的，按回车才重试。
    pub fn type_in(&self, bytes: &[u8]) -> bool {
        let mut guard = self.wake.locked();
        let wake = &mut *guard;
        let (keyed, entered) = edit(&mut wake.typed, &mut wake.enter, bytes);
        let start = match wake.failed {
            Some(_) => entered,
            None => keyed,
        };
        if !start || wake.busy {
            return false;
        }
        wake.busy = true;
        wake.failed = None;
        true
    }

    /// 「继续」（`term.wake`）：不带输入地开始恢复，上一次没接上的也重试。返回要不要开始（正在恢复的
    /// 不用再开始）。
    pub fn begin(&self) -> bool {
        let mut wake = self.wake.locked();
        if wake.busy {
            return false;
        }
        wake.busy = true;
        wake.failed = None;
        true
    }
}

/// 照 `bytes` 改记下的输入 `typed`、`enter`（见 [`Asleep::type_in`]）。返回有没有按到字（含退格、
/// 回车、粘贴）、有没有按回车。
fn edit(typed: &mut String, enter: &mut bool, bytes: &[u8]) -> (bool, bool) {
    const PASTE_START: &[u8] = b"\x1b[200~";
    const PASTE_END: &[u8] = b"\x1b[201~";
    let (mut keyed, mut entered) = (false, false);
    let mut rest = bytes;
    while let Some(&first) = rest.first() {
        if let Some(after) = rest.strip_prefix(PASTE_START) {
            let end = (after.windows(PASTE_END.len())).position(|window| window == PASTE_END);
            let (pasted, tail) = match end {
                Some(at) => (&after[..at], &after[at + PASTE_END.len()..]),
                None => (after, &[][..]),
            };
            if !*enter {
                let pasted = String::from_utf8_lossy(pasted);
                typed.push_str(&pasted.replace("\r\n", "\n").replace('\r', "\n"));
            }
            keyed = true;
            rest = tail;
            continue;
        }
        match first {
            0x1b => rest = skip_escape(rest),
            b'\r' | b'\n' => {
                *enter = true;
                (keyed, entered) = (true, true);
                rest = &rest[1..];
            }
            0x7f | 0x08 => {
                if !*enter {
                    typed.pop();
                }
                keyed = true;
                rest = &rest[1..];
            }
            0x03 | 0x15 => {
                typed.clear();
                *enter = false;
                rest = &rest[1..];
            }
            byte if byte < 0x20 => rest = &rest[1..],
            _ => {
                let end = (rest.iter())
                    .position(|byte| *byte < 0x20 || *byte == 0x7f)
                    .unwrap_or(rest.len());
                if !*enter {
                    typed.push_str(&String::from_utf8_lossy(&rest[..end]));
                }
                keyed = true;
                rest = &rest[end..];
            }
        }
    }
    (keyed, entered)
}

/// 跳过开头的一个转义序列（ESC 开头）：CSI 到结尾字母，OSC 这类到 BEL 或 ESC \，别的是 ESC 加一个字。
fn skip_escape(bytes: &[u8]) -> &[u8] {
    match bytes.get(1) {
        Some(b'[') => {
            let end = (bytes[2..].iter())
                .position(|byte| (0x40..=0x7e).contains(byte))
                .map_or(bytes.len(), |at| at + 3);
            &bytes[end..]
        }
        Some(b']' | b'P' | b'_' | b'^') => {
            let body = &bytes[2..];
            match body.iter().enumerate().find(|(at, byte)| {
                **byte == 0x07 || (**byte == 0x1b && body.get(at + 1) == Some(&b'\\'))
            }) {
                Some((at, 0x07)) => &body[at + 1..],
                Some((at, _)) => &body[at + 2..],
                None => &[],
            }
        }
        Some(_) => &bytes[2..],
        None => &[],
    }
}

/// 恢复时调用的（`crate::doze` 起恢复的线程）。
pub type WakeHook = Box<dyn Fn(Arc<Session>) + Send + Sync>;

/// 正在恢复（[`Registry::wake_begin`]）：升级交接等它完，同正在开的会话（新会话还没进登记表，交接
/// 不过去）。丢掉时算完。
pub struct Waking(Arc<Inner>);

impl Drop for Waking {
    fn drop(&mut self) {
        let mut opening = self.0.opening.locked();
        opening.in_flight -= 1;
        drop(opening);
        self.0.opened.notify_all();
    }
}

impl Registry {
    /// 休眠的会话存在 `dir`（常驻进程启动时设；没设只在内存里，单元测试）。
    pub fn set_sleep_dir(&self, dir: PathBuf) {
        *self.0.sleep_dir.locked() = Some(dir);
    }

    /// 往休眠的会话里输入时调用 `hook`。
    pub fn on_wake(&self, hook: WakeHook) {
        *self.0.on_wake.locked() = Some(hook);
    }

    /// 让会话 `live` 休眠：照它现在的画面换成一个没有进程的会话（编号不变），接着的客户端搬过去，结束
    /// 它里面的程序。`how` 见 [`Sleep`]。没休眠（已经不在登记表里、闲置休眠存不下或又有人用了）是 None。
    pub fn put_to_sleep(&self, live: &Session, plan: Plan, how: Sleep) -> Option<Arc<Session>> {
        // 闲置休眠、马上休眠先存进盘：存不下就不结束程序，不然常驻进程重启以后接不回来
        let mut stored = None;
        if matches!(how, Sleep::Idle(_) | Sleep::Now) {
            let first = {
                let mut state = live.state.locked();
                if let Sleep::Idle(after) = how
                    && !idle_for(&mut state, after)
                {
                    return None;
                }
                snapshot_of(live, &mut state)
            };
            if let Err(err) = self.store_asleep(&first, &plan) {
                crate::daemon::log(&format!(
                    "Could not save terminal {}, skipping suspension: {err:#}",
                    live.id
                ));
                return None;
            }
            stored = Some(first);
        }
        let mut sessions = self.0.sessions.locked();
        let listed =
            (sessions.get(&live.id)).is_some_and(|other| std::ptr::eq(Arc::as_ptr(other), live));
        let taken = listed.then(|| {
            let mut state = live.state.locked();
            // 存盘的工夫里有人接上来、按了回车、程序又干活了：作罢
            if let Sleep::Idle(after) = how
                && !idle_for(&mut state, after)
            {
                return None;
            }
            Some((
                snapshot_of(live, &mut state),
                std::mem::take(&mut state.clients),
            ))
        });
        let Some((snapshot, clients)) = taken.flatten() else {
            drop(sessions);
            if stored.is_some() {
                self.unstore(&live.id);
            }
            return None;
        };
        let dormant = self.dormant(&snapshot, plan);
        // 刻度和原来的一样，不用再发
        move_clients(&mut dormant.state.locked(), clients, false);
        // 换上以前标好：列表里一出现休眠的，就不再连着对话
        live.discard();
        sessions.insert(live.id.clone(), dormant.clone());
        drop(sessions);
        live.backend.kill();
        let plan = &dormant.asleep.as_ref()?.plan;
        match stored {
            // 存盘以后画面又变了：再存一份。存不下的话盘上那份旧一点，照样接得回来
            Some(first) if first.dump == snapshot.dump && first.marks == snapshot.marks => {}
            Some(_) => {
                if let Err(err) = self.store_asleep(&snapshot, plan) {
                    crate::daemon::log(&format!(
                        "Could not update screen for suspended terminal {}: {err:#}",
                        live.id
                    ));
                }
            }
            None => {
                if let Err(err) = self.store_asleep(&snapshot, plan) {
                    crate::daemon::log(&format!(
                        "Could not save suspended terminal {}, keeping it in memory: {err:#}",
                        live.id
                    ));
                }
            }
        }
        Some(dormant)
    }

    /// 存了休眠记录却没休眠成：删掉。同一个编号已经换成休眠的（别处让它休眠了）不删。
    fn unstore(&self, id: &str) {
        let asleep = self.get(id).is_some_and(|other| other.asleep.is_some());
        if !asleep {
            self.forget_asleep(id);
        }
    }

    /// 把会话 `live` 存成休眠的（常驻进程要停了：下次启动读回来），不动登记表。存不下报错（调用的
    /// 改为归档）。
    pub fn save_asleep(&self, live: &Session, plan: &Plan) -> Result<()> {
        let snapshot = snapshot_of(live, &mut live.state.locked());
        self.store_asleep(&snapshot, plan)
    }

    /// 休眠的会话 `dormant` 盘上没有记录（当初存不下，只留在内存里）的，现在存：常驻进程要停了、升级要
    /// 交接了（新程序从盘上读休眠的会话）。
    pub fn keep_asleep(&self, dormant: &Session) -> Result<()> {
        let Some(asleep) = &dormant.asleep else {
            return Ok(());
        };
        let Some(dir) = self.0.sleep_dir.locked().clone() else {
            return Ok(());
        };
        if dir.join(format!("{}.json", dormant.id)).exists() {
            return Ok(());
        }
        let snapshot = snapshot_of(dormant, &mut dormant.state.locked());
        self.store_asleep(&snapshot, &asleep.plan)
    }

    /// 刚接上会话 `attached` 的客户端 `caller`：这期间会话休眠了、恢复了（同一个编号换成了另一个），
    /// 搬到登记表里现在的那个上（换的那一下只搬走了当时接着的客户端）。
    pub(super) fn follow(&self, attached: &Arc<Session>, caller: Caller) {
        let mut at = attached.clone();
        loop {
            let Some(current) = self.get(&at.id) else {
                return;
            };
            if Arc::ptr_eq(&current, &at) {
                return;
            }
            let client = {
                let mut state = at.state.locked();
                let index = (state.clients.iter())
                    .position(|c| c.conn == caller.conn && c.request == caller.request);
                index.map(|index| state.clients.remove(index))
            };
            // 换的那一下已经搬走了
            let Some(client) = client else {
                return;
            };
            move_clients(&mut current.state.locked(), vec![client], true);
            at = current;
        }
    }

    /// 照存下的画面建一个休眠的会话放进登记表（常驻进程意外退出前在跑的，见 `crate::archive`）。编号
    /// 已经有人用了的是 None。
    pub fn put_asleep(&self, snapshot: Snapshot, plan: Plan) -> Option<Arc<Session>> {
        let dormant = self.dormant(&snapshot, plan.clone());
        {
            let mut sessions = self.0.sessions.locked();
            if sessions.contains_key(&snapshot.id) {
                return None;
            }
            sessions.insert(snapshot.id.clone(), dormant.clone());
        }
        self.bump_next(&snapshot.id);
        // 存不下的先留在内存里：意外退出前的在跑记录还在（见 `crate::archive`），下次启动照样补
        if let Err(err) = self.store_asleep(&snapshot, &plan) {
            crate::daemon::log(&format!(
                "Could not save suspended terminal {}, keeping it in memory: {err:#}",
                snapshot.id
            ));
        }
        Some(dormant)
    }

    /// 常驻进程启动时：读回存着的休眠的会话。编号已经被接过来的会话占了的不要（交接过来的就是它）。
    /// 读不了的留着下次再读（编号照样不再分给新会话），坏了的改名留着。返回读回了几个。
    pub fn restore_asleep(&self) -> usize {
        let Some(dir) = self.0.sleep_dir.locked().clone() else {
            return 0;
        };
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return 0;
        };
        let mut restored = 0;
        let mut pending = std::mem::take(&mut *self.0.pending.locked());
        let mut waking = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            if let Some(id) = path.file_stem().and_then(|stem| stem.to_str()) {
                self.bump_next(id);
            }
            let bytes = match std::fs::read(&path) {
                Ok(bytes) => bytes,
                Err(err) => {
                    crate::daemon::log(&format!(
                        "Could not read suspended terminal {}: {err}",
                        path.display()
                    ));
                    continue;
                }
            };
            let stored: Stored = match serde_json::from_slice(&bytes) {
                Ok(stored) => stored,
                Err(err) => {
                    crate::daemon::log(&format!(
                        "Suspended terminal {} has a corrupt record, keeping a renamed copy: {err}",
                        path.display()
                    ));
                    let _ = std::fs::rename(&path, path.with_extension("json.bad"));
                    continue;
                }
            };
            let dump = match std::fs::read(path.with_extension("bin")) {
                Ok(dump) => dump,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
                Err(err) => {
                    crate::daemon::log(&format!(
                        "Could not read screen for suspended terminal {}: {err}",
                        stored.id
                    ));
                    continue;
                }
            };
            let snapshot = Snapshot {
                id: stored.id.clone(),
                key: stored.key,
                cwd: stored.cwd,
                created: stored.created,
                size: Size::new(stored.cols, stored.rows),
                dump,
                marks: stored.marks,
                work: (stored.work_ms)
                    .or((stored.work).map(|secs| Moment::from_unix_ms(secs * 1000))),
            };
            let dormant = self.dormant(&snapshot, stored.plan);
            let mut sessions = self.0.sessions.locked();
            if sessions.contains_key(&stored.id) {
                drop(sessions);
                forget_files(&dir, &stored.id);
                continue;
            }
            sessions.insert(stored.id.clone(), dormant.clone());
            drop(sessions);
            self.bump_next(&stored.id);
            restored += 1;
            let at = pending.iter().position(|one| one.id == stored.id);
            if let (Some(at), Some(asleep)) = (at, &dormant.asleep) {
                let one = pending.swap_remove(at);
                let mut wake = asleep.wake.locked();
                wake.busy = one.failed.is_none();
                (wake.typed, wake.enter, wake.failed) = (one.typed, one.enter, one.failed);
                waking.extend(wake.busy.then(|| dormant.clone()));
            }
        }
        for dormant in waking {
            self.0.wake(&dormant);
        }
        restored
    }

    /// 开始恢复休眠的会话 `dormant`：照它的编号、目录、大小、当初点名要的 shell 另起一个会话，先不放进
    /// 登记表（结束了也不归档）。`env` 是多带的环境变量。恢复完（换上去、没接上）以前留着返回的
    /// [`Waking`]。
    pub fn wake_begin(
        &self,
        dormant: &Arc<Session>,
        env: Vec<(String, String)>,
    ) -> Result<(Arc<Session>, Waking)> {
        let asleep = dormant.asleep.as_ref().context("not asleep")?;
        let waking = {
            let mut opening = self.0.opening.locked();
            // 升级正在交接：现在开的不会被交接过去（[`Self::wake_later`]）
            if opening.held {
                anyhow::bail!(fr_core::i18n::tr("kuaid 正在更新。请稍后重试。"));
            }
            opening.in_flight += 1;
            Waking(self.0.clone())
        };
        let shell = self.0.names.shell(&dormant.id, dormant.created);
        // 和新开时一样带上命令前面写的配置目录
        let mut env = env;
        env.extend(crate::launch_env::lift(&asleep.plan.command));
        let size = dormant.state.locked().screen.size();
        // 程序当初开在哪就在哪恢复（目录没了的开在终端的目录）；会话照旧算终端的目录
        let dir = (asleep.plan.cwd.clone())
            .filter(|dir| Path::new(dir).is_dir())
            .unwrap_or_else(|| dormant.cwd.clone());
        let backend = (self.0.spawner)(&Spawn {
            term: dormant.id.clone(),
            cwd: dir.clone(),
            size,
            env,
            shell,
            program: Vec::new(),
            key: dormant.key.clone(),
            created: dormant.created,
        })
        .with_context(|| tf!("无法在 {dir} 中打开终端", dir = dir))?;
        let screen = Screen::new(size);
        let woke = Arc::new(Session {
            id: dormant.id.clone(),
            key: dormant.key.clone(),
            cwd: dormant.cwd.clone(),
            tree: dormant.tree.clone(),
            created: dormant.created,
            backend,
            sending: Mutex::default(),
            state: Mutex::new(State {
                activity: Activity::new(&screen),
                screen,
                exit: None,
                ended: None,
                entered: None,
                drafting: false,
                asked: None,
                broke: None,
                clients: Vec::new(),
                // 程序恢复时重新画对话，刻度跟着新的画面重记
                marks: Vec::new(),
                viewed: None,
                stirred: None,
                hook: None,
                turn: None,
                told: None,
                held: None,
                tall: None,
                odd: false,
                sized: None,
                heard: None,
                fed: 0,
                again: 0,
                touched: None,
                asking: None,
            }),
            registry: Arc::downgrade(&self.0),
            // 换上去以前结束了不归档
            discard: AtomicBool::new(true),
            ssh: None,
            launch: Launch::default(),
            asleep: None,
        });
        woke.backend.start(woke.clone());
        asleep.wake.locked().next = Some(woke.clone());
        Ok((woke, waking))
    }

    /// 恢复成了：新会话 `woke` 换掉休眠的 `dormant`，接着的客户端搬过去（先重置再还原新的画面）。返回
    /// false：休眠的已经不在登记表里了（被结束了），新会话也结束。
    pub fn wake_done(&self, dormant: &Arc<Session>, woke: &Arc<Session>) -> bool {
        let mut sessions = self.0.sessions.locked();
        let listed = (sessions.get(&dormant.id)).is_some_and(|other| Arc::ptr_eq(other, dormant));
        if let Some(asleep) = &dormant.asleep {
            let mut wake = asleep.wake.locked();
            wake.next = None;
            wake.busy = false;
        }
        if !listed {
            drop(sessions);
            woke.backend.kill();
            return false;
        }
        let clients = std::mem::take(&mut dormant.state.locked().clients);
        {
            // 刻度跟着新的画面重记：接着的客户端的旧刻度清掉
            let mut state = woke.state.locked();
            move_clients(&mut state, clients, true);
            state.viewed = Some(Moment::now());
        }
        woke.discard.store(false, Ordering::Release);
        sessions.insert(dormant.id.clone(), woke.clone());
        drop(sessions);
        self.forget_asleep(&dormant.id);
        true
    }

    /// 恢复好了、程序停在输入框上（换上去以前调）：启动、重画对话时屏幕一直在变，不算干活，最近一次还是
    /// 休眠前那次。不然点了「继续」就切走的，会当成有新回复。
    pub fn wake_quiet(&self, dormant: &Session, woke: &Session) {
        let work = dormant.state.locked().activity.work;
        let mut state = woke.state.locked();
        state.asked = None;
        state.activity.work = work;
        state.activity.burst = None;
        if let Some(hook) = &mut state.hook {
            hook.stopped = hook.stopped.or(work);
        }
    }

    /// 没接上：结束新会话 `woke`（开出来了的话），休眠的 `dormant` 留着、记下为什么（`why`），记下的
    /// 输入也留着。
    pub fn wake_failed(&self, dormant: &Session, woke: Option<&Session>, why: String) {
        if let Some(woke) = woke {
            woke.discard();
            woke.backend.kill();
        }
        if let Some(asleep) = &dormant.asleep {
            let mut wake = asleep.wake.locked();
            wake.next = None;
            wake.busy = false;
            wake.failed = Some(why);
        }
    }

    /// 要换成新程序了，恢复到一半作罢：结束新会话 `woke`，记下的输入留着，由新程序接着恢复（[`Self::pending`]）；
    /// 没换成的由 [`Self::release_opens`] 重新开始。
    pub fn wake_later(&self, dormant: &Session, woke: Option<&Session>) {
        if let Some(woke) = woke {
            woke.discard();
            woke.backend.kill();
        }
        let Some(asleep) = &dormant.asleep else {
            return;
        };
        let opening = self.0.opening.locked();
        {
            let mut wake = asleep.wake.locked();
            (wake.next, wake.later) = (None, opening.held);
        }
        let held = opening.held;
        drop(opening);
        if !held {
            self.0.wake(dormant);
        }
    }

    /// 没换成新程序：恢复到一半作罢的重新开始。
    pub(super) fn wake_again(&self) {
        for session in self.all() {
            let later = (session.asleep.as_ref())
                .is_some_and(|asleep| std::mem::take(&mut asleep.wake.locked().later));
            if later {
                self.0.wake(&session);
            }
        }
    }

    /// 交给新程序的休眠会话（见 [`Pending`]）。没有要带的不列。
    pub fn pending(&self) -> Vec<Pending> {
        let pending = |session: Arc<Session>| {
            let wake = session.asleep.as_ref()?.wake.locked();
            let failed = wake.failed.clone().filter(|_| !wake.busy);
            (wake.busy || failed.is_some()).then(|| Pending {
                id: session.id.clone(),
                typed: wake.typed.clone(),
                enter: wake.enter,
                failed,
            })
        };
        self.all().into_iter().filter_map(pending).collect()
    }

    /// 上一个程序交过来的，读回休眠的会话时（[`Self::restore_asleep`]）接着办。
    pub fn set_pending(&self, pending: Vec<Pending>) {
        *self.0.pending.locked() = pending;
    }

    /// 删掉存着的休眠的会话 `id`（结束了、恢复了）。
    pub(super) fn forget_asleep(&self, id: &str) {
        if let Some(dir) = self.0.sleep_dir.locked().as_ref() {
            forget_files(dir, id);
        }
    }

    /// 建一个休眠的会话（不放进登记表）。
    fn dormant(&self, snapshot: &Snapshot, plan: Plan) -> Arc<Session> {
        let mut screen = Screen::new(snapshot.size);
        screen.advance(&snapshot.dump);
        screen.advance(READ_ONLY_MODES);
        let mut activity = Activity::new(&screen);
        activity.work = snapshot.work;
        activity.last_change = activity.work;
        Arc::new(Session {
            id: snapshot.id.clone(),
            key: snapshot.key.clone(),
            cwd: snapshot.cwd.clone(),
            tree: Tree::find(&snapshot.cwd),
            created: snapshot.created,
            backend: Box::new(Ended),
            sending: Mutex::default(),
            state: Mutex::new(State {
                activity,
                screen,
                exit: None,
                ended: None,
                entered: None,
                drafting: false,
                asked: None,
                broke: None,
                clients: Vec::new(),
                marks: snapshot.marks.clone(),
                viewed: None,
                stirred: None,
                hook: None,
                turn: None,
                told: None,
                held: None,
                tall: None,
                odd: false,
                sized: None,
                heard: None,
                fed: 0,
                again: 0,
                touched: None,
                asking: None,
            }),
            registry: Arc::downgrade(&self.0),
            discard: AtomicBool::new(false),
            ssh: None,
            launch: Launch::default(),
            asleep: Some(Arc::new(Asleep::new(plan))),
        })
    }

    /// 编号 `id`（`t7` 这样）以后的才分给新开的会话。
    fn bump_next(&self, id: &str) {
        if let Some(n) = id.strip_prefix('t').and_then(|n| n.parse::<u64>().ok()) {
            self.set_next(n + 1);
        }
    }

    /// 写进盘（没设目录的只在内存里，算存好了）。写不进去报错：调用的决定还休不休眠。
    fn store_asleep(&self, snapshot: &Snapshot, plan: &Plan) -> Result<()> {
        let Some(dir) = self.0.sleep_dir.locked().clone() else {
            return Ok(());
        };
        let stored = Stored {
            id: snapshot.id.clone(),
            key: snapshot.key.clone(),
            cwd: snapshot.cwd.clone(),
            created: snapshot.created,
            cols: snapshot.size.cols,
            rows: snapshot.size.rows,
            marks: snapshot.marks.clone(),
            work_ms: snapshot.work,
            work: None,
            plan: plan.clone(),
        };
        std::fs::create_dir_all(&dir)
            .map_err(anyhow::Error::from)
            .and_then(|()| write_atomic(&dir.join(format!("{}.bin", snapshot.id)), &snapshot.dump))
            .and_then(|()| {
                let text = serde_json::to_vec_pretty(&stored)?;
                write_atomic(&dir.join(format!("{}.json", snapshot.id)), &text)
            })
    }
}

/// 会话这会儿还闲着（自动休眠结束程序前再核对，条件同 `crate::doze::sleep_idle`）：终端还在，没有客户端
/// 接着，`after` 以内没干过活、没动静（[`Session::stir`]）、没人按过回车、没人看过，输入区没有没发的字，
/// 程序没在忙、没在等人确认。
fn idle_for(state: &mut State, after: Duration) -> bool {
    let now = Moment::now();
    let long = |at: Option<Moment>| at.is_none_or(|at| now.since(at) >= after);
    let hooked = (state.hook)
        .is_some_and(|hook| matches!(hook.state, HookState::Working | HookState::Asking));
    state.exit.is_none()
        && !state.clients.iter().any(|client| !client.out.is_closed())
        && (state.work(now)).is_some_and(|at| now.since(at) >= after)
        && long(state.entered)
        && long(state.viewed)
        && long(state.stirred(now))
        && !state.draft()
        && !hooked
        && !state
            .screen
            .shows_near_end(SPINNER_ROWS, &interrupt_hints())
}

/// 把客户端 `clients` 搬到另一个会话（它的状态 `state`）上：先重置再还原它现在的画面（同 `catch_up`）。
/// `marks`：刻度也换成它的（恢复的会话从空的重记，客户端的旧刻度要清掉）。
fn move_clients(state: &mut State, clients: Vec<Client>, marks: bool) {
    let dump = state.screen.redump();
    for client in clients.into_iter().filter(|client| !client.out.is_closed()) {
        push_dump(&client.out, client.request, &dump);
        if marks {
            (client.out).push(&marks_message(client.request, &state.marks), &[]);
        }
        state.clients.push(Client {
            lagging: false,
            ..client
        });
    }
}

/// 存下的画面 `dump`（`size` 大小）里 Claude Code 状态行上写的权限模式（见 [`Screen::claude_mode`]）。
pub fn dump_claude_mode(dump: &[u8], size: Size) -> Option<&'static str> {
    let mut screen = Screen::new(size);
    screen.advance(dump);
    screen.claude_mode()
}

/// 照会话现在的样子拍下来。
fn snapshot_of(session: &Session, state: &mut State) -> Snapshot {
    session.lower(state);
    Snapshot {
        id: session.id.clone(),
        key: session.key.clone(),
        cwd: session.cwd.clone(),
        created: session.created,
        size: state.screen.size(),
        dump: state.screen.dump(),
        marks: state.marks.clone(),
        work: state.work(Moment::now()),
    }
}

fn forget_files(dir: &Path, id: &str) {
    for ext in ["json", "bin"] {
        let _ = std::fs::remove_file(dir.join(format!("{id}.{ext}")));
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, bytes)?;
    std::fs::rename(&temp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::tests::{fake_registry, mailbox};
    use crate::term::{Stay, now_secs};
    use fr_core::protocol::TermOpen;

    fn plan() -> Plan {
        Plan {
            program: "claude".into(),
            resume: "49fe8e84-b38b-4794-9ba4-5e4da514d632".into(),
            command: "claude --resume 49fe8e84-b38b-4794-9ba4-5e4da514d632".into(),
            mode: String::new(),
            cwd: None,
            used: None,
            title: String::new(),
            linked: false,
            reason: SleepReason::Idle,
            freed: Some(512 << 20),
            at: now_secs(),
        }
    }

    /// 在空白的终端里画出 `bytes`，取第一行的字。
    fn first_line(bytes: &[u8]) -> String {
        let mut screen = Screen::new(Size::new(20, 4));
        screen.advance(bytes);
        screen.line_text(0)
    }

    /// 开出来的假终端们。
    type Fakes = Arc<Mutex<Vec<Arc<crate::term::tests::Fake>>>>;

    /// 开一个 20×4 的终端，客户端 1 接着。返回登记表、假终端们、会话、客户端的收件箱。
    fn opened() -> (Registry, Fakes, Arc<Session>, crate::term::tests::Inbox) {
        let (registry, fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        let params = TermOpen {
            key: "/repo".into(),
            cwd: "/repo".into(),
            cols: 20,
            rows: 4,
            ..TermOpen::default()
        };
        let caller = Caller {
            conn: 1,
            request: 10,
        };
        registry.open(&params, Vec::new(), caller, &out).unwrap();
        inbox.opened();
        let live = fakes.locked()[0].session.locked().clone().unwrap();
        live.output(b"hello");
        inbox.next();
        (registry, fakes, live, inbox)
    }

    #[test]
    fn 休眠留着画面和客户端_打字开始恢复_换上去以后客户端跟过去() {
        let (registry, fakes, live, mut inbox) = opened();
        let dormant = registry.put_to_sleep(&live, plan(), Sleep::Gone).unwrap();
        assert!(*fakes.locked()[0].killed.locked(), "程序结束了");
        assert!(live.discarded(), "结束了不归档");
        let (_, dump) = inbox.next();
        assert_eq!(first_line(&dump), "hello", "客户端照旧看到画面");
        assert!(Arc::ptr_eq(&registry.get(&live.id).unwrap(), &dormant));
        let info = registry.list().remove(0);
        assert!(info.alive && info.slept.is_some());
        assert_eq!(info.programs.as_deref(), Some(&["claude".to_string()][..]));
        assert!(
            registry.put_to_sleep(&live, plan(), Sleep::Gone).is_none(),
            "已经换掉了"
        );

        let woken = Arc::new(Mutex::new(Vec::new()));
        let calls = woken.clone();
        registry.on_wake(Box::new(move |session| {
            calls.locked().push(session.id.clone())
        }));
        dormant.typed(b"\x1b[A".to_vec());
        assert!(woken.locked().is_empty(), "方向键不叫醒");
        dormant.typed(b"hi".to_vec());
        dormant.typed(b"!".to_vec());
        assert_eq!(
            *woken.locked(),
            std::slice::from_ref(&live.id),
            "只叫醒一次"
        );
        assert!(dormant.asleep().unwrap().slept().waking);

        let (woke, _waking) = registry.wake_begin(&dormant, Vec::new()).unwrap();
        assert!(
            Arc::ptr_eq(&registry.get(&live.id).unwrap(), &dormant),
            "就绪前不换"
        );
        let fake = fakes.locked()[1].clone();
        woke.output(b"resumed");
        assert!(registry.wake_done(&dormant, &woke));
        assert!(Arc::ptr_eq(&registry.get(&live.id).unwrap(), &woke));
        assert_eq!(woke.created_at(), live.created_at(), "还是原来那个会话");
        let (_, dump) = inbox.next();
        assert_eq!(first_line(&dump), "resumed");
        let asleep = dormant.asleep().unwrap();
        assert_eq!(asleep.take_typed(), ("hi!".to_string(), false));
        woke.typed(b"x".to_vec());
        assert_eq!(*fake.written.locked(), b"x");
        assert!(!woke.discarded(), "换上去以后结束了照常归档");
    }

    #[test]
    fn 存下的画面在备用屏上才显示对话_主屏上的照旧显示终端() {
        let slept = |bytes: &[u8]| {
            let (registry, _fakes, live, _inbox) = opened();
            live.output(bytes);
            registry.put_to_sleep(&live, plan(), Sleep::Gone).unwrap();
            registry.list().remove(0).slept.unwrap()
        };
        let main = slept(b"\r\n1\r\n2\r\n3\r\n4\r\n5");
        assert!(
            !main.full_screen && main.transcript(false).is_none(),
            "主屏：往回翻的记录都在"
        );
        let full = slept(b"\x1b[?1049h\x1b[?1000hfull");
        assert!(
            full.full_screen && full.transcript(false).is_some(),
            "全屏程序"
        );
    }

    #[test]
    fn 休眠_恢复中_不自动休眠都推给订阅的() {
        let (registry, _fakes, live, _inbox) = opened();
        let mark = |registry: &Registry| {
            super::super::session_items(&registry.sessions(), 0)[0]
                .mark
                .clone()
        };
        let awake = mark(&registry);
        let dormant = registry.put_to_sleep(&live, plan(), Sleep::Gone).unwrap();
        let asleep = mark(&registry);
        assert_ne!(awake, asleep, "休眠了");
        registry.on_wake(Box::new(|_| {}));
        dormant.typed(b"x".to_vec());
        assert_ne!(asleep, mark(&registry), "正在恢复、打的字");
        let before = mark(&registry);
        registry.set(&live.id, None, None, Some(true)).unwrap();
        assert_ne!(before, mark(&registry), "不自动休眠");
    }

    #[test]
    fn 没接上_休眠的留着_记下原因_回车重试_结束了的不换() {
        let (registry, fakes, live, _inbox) = opened();
        // 恢复由测试自己做
        registry.on_wake(Box::new(|_| {}));
        let dormant = registry.put_to_sleep(&live, plan(), Sleep::Gone).unwrap();
        dormant.typed(b"go".to_vec());
        let (woke, _waking) = registry.wake_begin(&dormant, Vec::new()).unwrap();
        registry.wake_failed(&dormant, Some(&woke), "No conversation found".into());
        assert!(*fakes.locked()[1].killed.locked());
        assert!(Arc::ptr_eq(&registry.get(&live.id).unwrap(), &dormant));
        let slept = dormant.asleep().unwrap().slept();
        assert_eq!(slept.failed.as_deref(), Some("No conversation found"));
        assert!(!slept.waking);
        dormant.typed(b"\r".to_vec());
        assert!(dormant.asleep().unwrap().slept().waking, "回车重试");
        // 恢复的时候被结束了：新会话也结束，不换上去
        let (woke, _waking) = registry.wake_begin(&dormant, Vec::new()).unwrap();
        assert!(registry.close(&live.id));
        assert!(!registry.wake_done(&dormant, &woke));
        assert!(*fakes.locked()[2].killed.locked());
        assert!(registry.get(&live.id).is_none());
    }

    #[test]
    fn 常驻进程停下_恢复到一半的一起结束_休眠的不用等() {
        let (registry, fakes, live, _inbox) = opened();
        registry.on_wake(Box::new(|_| {}));
        let dormant = registry.put_to_sleep(&live, plan(), Sleep::Gone).unwrap();
        dormant.wake_up();
        let (woke, waking) = registry.wake_begin(&dormant, Vec::new()).unwrap();
        let stopping = {
            let registry = registry.clone();
            std::thread::spawn(move || registry.close_all(Duration::from_secs(30)))
        };
        let until = |what: &str, check: &dyn Fn() -> bool| {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while !check() {
                assert!(std::time::Instant::now() < deadline, "等不到：{what}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let fake = fakes.locked()[1].clone();
        until("结束恢复到一半的", &|| *fake.killed.locked());
        assert!(!stopping.is_finished(), "等它退出");
        woke.finish(None);
        registry.wake_failed(&dormant, Some(&woke), "程序已退出".into());
        drop(waking);
        until("停好", &|| stopping.is_finished());
        assert!(registry.wake_begin(&dormant, Vec::new()).is_err());

        // 只剩休眠的：没有程序要等
        let (registry, _fakes, live, _inbox) = opened();
        registry.put_to_sleep(&live, plan(), Sleep::Gone).unwrap();
        let begun = std::time::Instant::now();
        registry.close_all(Duration::from_secs(30));
        assert!(begun.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn 做完就看过的_重启以后还是看过() {
        use fr_core::protocol::HookEvent;
        let dir = std::env::temp_dir().join(format!("kuaid-asleep-seen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let restarted = || {
            let (again, _) = fake_registry();
            again.names().load(dir.join("names.json"));
            again.set_sleep_dir(dir.join("asleep"));
            assert_eq!(again.restore_asleep(), 1);
            again.sessions().remove(0)
        };
        let (registry, _fakes, live, _inbox) = opened();
        registry.names().load(dir.join("names.json"));
        registry.set_sleep_dir(dir.join("asleep"));
        live.hook("claude", HookEvent::Work);
        live.hook("claude", HookEvent::Stop);
        std::thread::sleep(Duration::from_millis(30));
        registry.saw(std::slice::from_ref(&live.id));
        registry.put_to_sleep(&live, plan(), Sleep::Gone).unwrap();
        assert!(registry.sessions().remove(0).seen());
        assert!(restarted().seen());
        // 更早的程序存的是秒
        let path = dir.join("asleep").join(format!("{}.json", live.id));
        let mut stored: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let stored_ms = stored.as_object_mut().unwrap().remove("work_ms");
        assert!(stored_ms.is_some_and(|ms| ms.as_u64() > Some(1_700_000_000_000)));
        stored["work"] = (now_secs() - 3600).into();
        std::fs::write(&path, stored.to_string()).unwrap();
        let ago = restarted().work_ms.unwrap() / 1000;
        assert!((3599..3700).contains(&ago), "{ago}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 恢复时重画屏幕不算干活_再问它才算() {
        use fr_core::protocol::HookEvent;
        for hooked in [false, true] {
            let (registry, _fakes, live, _inbox) = opened();
            live.typed(b"\r".to_vec());
            live.output(b"answer");
            live.tick();
            std::thread::sleep(Duration::from_millis(30));
            registry.saw(std::slice::from_ref(&live.id));
            let dormant = registry.put_to_sleep(&live, plan(), Sleep::Gone).unwrap();
            let (woke, _waking) = registry.wake_begin(&dormant, Vec::new()).unwrap();
            woke.input(b"claude --resume x\r".to_vec());
            woke.output(b"welcome back");
            if hooked {
                woke.hook("claude", HookEvent::Ready);
            }
            registry.wake_quiet(&dormant, &woke);
            assert!(registry.wake_done(&dormant, &woke));
            woke.output(b" \r\nready");
            woke.tick();
            let info = registry.sessions().remove(0);
            assert!(info.work_ms.is_some() && info.seen(), "钩子 {hooked}");
            // 再问它：做完了没人看。时刻只到毫秒，和上次看过的隔开
            std::thread::sleep(Duration::from_millis(30));
            woke.typed(b"\r".to_vec());
            if hooked {
                woke.hook("claude", HookEvent::Work);
                woke.hook("claude", HookEvent::Stop);
            }
            woke.output(b"\r\nnew answer");
            woke.tick();
            assert!(!registry.sessions().remove(0).seen(), "钩子 {hooked}");
        }
    }

    #[test]
    fn 存进盘_常驻进程重启后读回来_编号不再分给新会话() {
        let dir = std::env::temp_dir().join(format!("kuaid-asleep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (registry, _fakes, live, _inbox) = opened();
        registry.set_sleep_dir(dir.clone());
        // 里面有现在的时刻：存的、比的是同一份，不然跨秒就不一样
        let plan = plan();
        (registry.put_to_sleep(&live, plan.clone(), Sleep::Gone)).unwrap();
        assert!(dir.join(format!("{}.json", live.id)).exists());

        let (again, _) = fake_registry();
        again.set_sleep_dir(dir.clone());
        assert_eq!(again.restore_asleep(), 1);
        let restored = again.get(&live.id).unwrap();
        assert_eq!(restored.created_at(), live.created_at());
        assert_eq!(restored.asleep().unwrap().plan, plan);
        assert_eq!(restored.tail_text(4).lines().next(), Some("hello"));
        let (out, mut inbox) = mailbox();
        let params = TermOpen {
            key: "/other".into(),
            cwd: "/repo".into(),
            cols: 20,
            rows: 4,
            ..TermOpen::default()
        };
        let caller = Caller {
            conn: 2,
            request: 1,
        };
        again.open(&params, Vec::new(), caller, &out).unwrap();
        assert_ne!(inbox.opened().term, live.id);
        // 结束了：存着的删掉
        assert!(again.close(&live.id));
        assert!(!dir.join(format!("{}.json", live.id)).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 马上休眠_有人接着也休眠_存不下不休眠() {
        let (registry, fakes, live, mut inbox) = opened();
        let base = std::env::temp_dir().join(format!("kuaid-sleep-now-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        // 存不下：不休眠，程序接着跑
        let blocked = base.join("asleep");
        std::fs::write(&blocked, b"").unwrap();
        registry.set_sleep_dir(blocked);
        assert!(registry.put_to_sleep(&live, plan(), Sleep::Now).is_none());
        assert!(!*fakes.locked()[0].killed.locked(), "程序还在");
        // 客户端 1 接着、刚干过活：照样休眠，客户端搬到休眠的那个上
        let dir = base.join("ok");
        registry.set_sleep_dir(dir.clone());
        let dormant = registry.put_to_sleep(&live, plan(), Sleep::Now).unwrap();
        assert!(*fakes.locked()[0].killed.locked(), "程序结束了");
        assert!(dir.join(format!("{}.json", live.id)).exists(), "存进了盘");
        let (_, dump) = inbox.next();
        assert_eq!(first_line(&dump), "hello");
        assert!(Arc::ptr_eq(&registry.get(&live.id).unwrap(), &dormant));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn 闲置休眠_有人接着不休眠_存不下不休眠_存下了才结束程序() {
        let (registry, fakes, live, _inbox) = opened();
        live.output(b"\r\n");
        let hour = Duration::from_secs(3600);
        let idle = |live: &Session| {
            let mut state = live.state.locked();
            state.activity.work = Some(Moment::now() - 2 * hour);
            state.viewed = None;
        };
        idle(&live);
        let idle_sleep = || registry.put_to_sleep(&live, plan(), Sleep::Idle(hour));
        assert!(idle_sleep().is_none(), "有客户端接着");
        registry.detach(1, None);
        idle(&live);
        // 存休眠记录的目录建不出来（同名的是个文件）：不休眠，程序接着跑
        let base = std::env::temp_dir().join(format!("kuaid-sleep-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let blocked = base.join("asleep");
        std::fs::write(&blocked, b"").unwrap();
        registry.set_sleep_dir(blocked);
        assert!(idle_sleep().is_none());
        assert!(!*fakes.locked()[0].killed.locked(), "程序还在");
        assert!(Arc::ptr_eq(&registry.get(&live.id).unwrap(), &live));
        // 刚按过回车：不休眠
        let dir = base.join("ok");
        registry.set_sleep_dir(dir.clone());
        live.state.locked().entered = Some(Moment::now());
        assert!(idle_sleep().is_none());
        assert!(
            !dir.join(format!("{}.json", live.id)).exists(),
            "没休眠成的不留记录"
        );
        live.state.locked().entered = None;
        // 存得下：存好了才结束程序
        let dormant = idle_sleep().unwrap();
        assert!(*fakes.locked()[0].killed.locked());
        assert!(dir.join(format!("{}.json", live.id)).exists());
        assert!(dormant.asleep().is_some());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn 换会话那一下以后才接上的客户端_跟到现在的会话上() {
        let (registry, _fakes, live, _inbox) = opened();
        let dormant = registry.put_to_sleep(&live, plan(), Sleep::Gone).unwrap();
        // 拿到的还是旧的那个，换完以后才接上
        let (out, mut inbox) = mailbox();
        let caller = Caller {
            conn: 2,
            request: 7,
        };
        live.attach(caller, &out, Size::new(20, 4), false, Stay::Whole);
        registry.follow(&live, caller);
        assert!(live.state.locked().clients.is_empty(), "旧的上面不留");
        let moved = (dormant.state.locked().clients.iter())
            .any(|client| client.conn == 2 && client.request == 7);
        assert!(moved);
        inbox.opened();
        // 旧会话还原的画面，搬过去时重发的画面和刻度
        let mut got = Vec::new();
        for _ in 0..3 {
            got.push(inbox.next());
        }
        assert!(got.iter().any(|(_, dump)| first_line(dump) == "hello"));
        // 接着收现在这个会话的输出：恢复以后客户端还在
        registry.on_wake(Box::new(|_| {}));
        dormant.typed(b"x".to_vec());
        let (woke, _waking) = registry.wake_begin(&dormant, Vec::new()).unwrap();
        woke.output(b"resumed");
        assert!(registry.wake_done(&dormant, &woke));
        let (_, dump) = inbox.next();
        assert_eq!(first_line(&dump), "resumed");
    }

    #[test]
    fn 恢复到一半换程序_输入的字交给新程序接着恢复_没换成的重新开始() {
        let dir = std::env::temp_dir().join(format!("kuaid-sleep-later-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (registry, fakes, live, _inbox) = opened();
        registry.set_sleep_dir(dir.clone());
        let dormant = registry.put_to_sleep(&live, plan(), Sleep::Gone).unwrap();
        let woken = Arc::new(Mutex::new(0));
        let hook = |registry: &Registry| {
            let calls = woken.clone();
            registry.on_wake(Box::new(move |_| *calls.locked() += 1));
        };
        hook(&registry);
        dormant.typed(b"hi\r".to_vec());
        assert_eq!(*woken.locked(), 1);
        let (woke, waking) = registry.wake_begin(&dormant, Vec::new()).unwrap();
        assert!(!registry.hold_opens(Duration::ZERO), "还在恢复");
        registry.wake_later(&dormant, Some(&woke));
        drop(waking);
        assert!(registry.hold_opens(Duration::ZERO));
        assert!(*fakes.locked()[1].killed.locked(), "恢复到一半的结束了");
        let pending = registry.pending();
        assert_eq!(*woken.locked(), 1);

        let (fresh, _) = fake_registry();
        fresh.set_sleep_dir(dir.clone());
        hook(&fresh);
        fresh.set_pending(pending);
        assert_eq!(fresh.restore_asleep(), 1);
        assert_eq!(*woken.locked(), 2);
        let slept = fresh.get(&live.id).unwrap().asleep().unwrap().slept();
        assert!(slept.waking && slept.enter);
        assert_eq!(slept.typed, "hi");

        // 没换成：这边重新开始；再没接上的，换过去原因和字也在
        registry.release_opens();
        assert_eq!(*woken.locked(), 3);
        let (woke, _waking) = registry.wake_begin(&dormant, Vec::new()).unwrap();
        registry.wake_failed(&dormant, Some(&woke), "没登录".into());
        fresh.close(&live.id);
        registry.keep_asleep(&dormant).unwrap();
        fresh.set_pending(registry.pending());
        assert_eq!(fresh.restore_asleep(), 1);
        assert_eq!(*woken.locked(), 3);
        let slept = fresh.get(&live.id).unwrap().asleep().unwrap().slept();
        assert!(!slept.waking);
        assert_eq!(
            (slept.failed.as_deref(), &*slept.typed),
            (Some("没登录"), "hi")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 恢复以后客户端的旧刻度清掉() {
        let (registry, _fakes, live, mut inbox) = opened();
        let mark = TermMark {
            text: "修一下".into(),
            at: 1,
        };
        live.state.locked().marks = vec![mark.clone()];
        let dormant = registry.put_to_sleep(&live, plan(), Sleep::Gone).unwrap();
        assert_eq!(dormant.state.locked().marks, [mark], "休眠的照留");
        inbox.next();
        registry.on_wake(Box::new(|_| {}));
        dormant.typed(b"x".to_vec());
        let (woke, _waking) = registry.wake_begin(&dormant, Vec::new()).unwrap();
        assert!(registry.wake_done(&dormant, &woke));
        inbox.next();
        let (marks, _) = inbox.next();
        let marks: fr_core::protocol::TermMarks =
            serde_json::from_value(marks.result.unwrap()).unwrap();
        assert!(marks.marks.is_empty());
    }

    #[test]
    fn 编号记在盘上_重启以后接着往下编() {
        let dir = std::env::temp_dir().join(format!("kuaid-term-next-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("term-next");
        let open = |registry: &Registry, key: &str| {
            let (out, mut inbox) = mailbox();
            let params = TermOpen {
                key: key.into(),
                cwd: "/repo".into(),
                cols: 20,
                rows: 4,
                ..TermOpen::default()
            };
            let caller = Caller {
                conn: 1,
                request: 1,
            };
            registry.open(&params, Vec::new(), caller, &out).unwrap();
            inbox.opened().term
        };
        let (registry, _) = fake_registry();
        registry.set_id_file(file.clone());
        assert_eq!(open(&registry, "/a"), "t1");
        assert_eq!(open(&registry, "/b"), "t2");
        // 常驻进程重启：不再从 t1 编
        let (again, _) = fake_registry();
        again.set_id_file(file);
        assert_eq!(open(&again, "/c"), "t3");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 读回休眠的_画面读不了的留着下次再读_记录坏了的改名留着() {
        let dir = std::env::temp_dir().join(format!("kuaid-asleep-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (registry, _fakes, live, _inbox) = opened();
        registry.set_sleep_dir(dir.clone());
        registry.put_to_sleep(&live, plan(), Sleep::Gone).unwrap();
        // 画面那个文件读不了（这里是个目录）
        let bin = dir.join(format!("{}.bin", live.id));
        std::fs::remove_file(&bin).unwrap();
        std::fs::create_dir(&bin).unwrap();
        std::fs::write(dir.join("t9.json"), b"{broken").unwrap();
        let (again, _) = fake_registry();
        again.set_sleep_dir(dir.clone());
        assert_eq!(again.restore_asleep(), 0);
        assert!(
            dir.join(format!("{}.json", live.id)).exists(),
            "留着下次再读"
        );
        assert!(dir.join("t9.json.bad").exists());
        // 编号照样往后让
        assert!(again.0.next.load(Ordering::Relaxed) >= 10);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn typed(bytes: &[&[u8]]) -> (String, bool, Vec<bool>) {
        let (mut text, mut enter) = (String::new(), false);
        let keyed = bytes
            .iter()
            .map(|bytes| edit(&mut text, &mut enter, bytes).0)
            .collect();
        (text, enter, keyed)
    }

    #[test]
    fn 记下输入的字_退格_粘贴_回车以后不收() {
        let (text, enter, keyed) = typed(&[
            "修一下".as_bytes(),
            b"x\x7f",
            // 终端里粘贴的，换行写成回车
            b"\x1b[200~bug\rfix\x1b[201~",
            b"\r",
            b"later",
        ]);
        assert_eq!(text, "修一下bug\nfix");
        assert!(enter);
        assert_eq!(keyed, [true, true, true, true, true]);
    }

    #[test]
    fn 方向键_终端应答_焦点不算按键_ctrl_c_清空() {
        let (text, enter, keyed) = typed(&[
            b"\x1b[A",
            b"\x1b[I",
            b"\x1b]11;rgb:0000/0000/0000\x07",
            b"\x1b[12;40R",
            b"ab",
            b"\x03",
        ]);
        assert_eq!((text.as_str(), enter), ("", false));
        assert_eq!(keyed, [false, false, false, false, true, false]);
    }

    #[test]
    fn 全屏程序里回车以后又敲过字算有草稿() {
        let (_registry, _fakes, live, _inbox) = opened();
        live.output(b"\x1b[?1049h");
        live.typed(b"\x1b[A".to_vec());
        assert!(!live.has_draft(), "方向键不算");
        live.typed("改一下".as_bytes().to_vec());
        assert!(live.has_draft());
        live.typed(b"\r".to_vec());
        assert!(!live.has_draft(), "发出去了");
        live.typed(b"\x1b[200~x\x1b[201~".to_vec());
        assert!(live.has_draft(), "粘贴");
        live.typed(b"\x03".to_vec());
        assert!(!live.has_draft(), "Ctrl+C 清空");
    }

    #[test]
    fn 打字就开始恢复_恢复中不再开始_没接上的回车才重试() {
        let asleep = Asleep::new(Plan {
            program: "claude".into(),
            resume: "49fe8e84-b38b-4794-9ba4-5e4da514d632".into(),
            command: "claude --resume 49fe8e84-b38b-4794-9ba4-5e4da514d632".into(),
            mode: String::new(),
            cwd: None,
            used: None,
            title: String::new(),
            linked: false,
            reason: SleepReason::Idle,
            freed: None,
            at: now_secs(),
        });
        assert!(!asleep.type_in(b"\x1b[B"), "方向键不开始");
        assert!(asleep.type_in(b"h"));
        assert!(!asleep.type_in(b"i"), "已经在恢复");
        assert!(asleep.slept().waking);
        asleep.wake.locked().busy = false;
        asleep.wake.locked().failed = Some("No conversation found".into());
        assert!(!asleep.type_in(b"!"), "没接上的：打字不重试");
        assert!(asleep.type_in(b"\r"));
        assert_eq!(asleep.slept().failed, None);
        assert_eq!(asleep.take_typed(), ("hi!".to_string(), true));
    }

    #[test]
    fn 继续_不带输入地开始恢复_没接上的也重试() {
        let asleep = Asleep::new(Plan {
            program: "claude".into(),
            resume: "49fe8e84-b38b-4794-9ba4-5e4da514d632".into(),
            command: "claude --resume 49fe8e84-b38b-4794-9ba4-5e4da514d632".into(),
            mode: String::new(),
            cwd: None,
            used: None,
            title: String::new(),
            linked: false,
            reason: SleepReason::Idle,
            freed: None,
            at: now_secs(),
        });
        assert!(asleep.begin());
        assert!(!asleep.begin(), "已经在恢复");
        assert!(asleep.slept().waking);
        asleep.wake.locked().busy = false;
        asleep.wake.locked().failed = Some("No conversation found".into());
        assert!(asleep.begin(), "没接上的：继续即重试");
        assert_eq!(asleep.slept().failed, None);
        assert_eq!(asleep.take_typed(), (String::new(), false), "不带输入");
    }
}
