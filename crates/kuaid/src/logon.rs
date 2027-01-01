//! 保存 Windows 密码：主机无人登录时（重启后没人登录、远端 Kuai 经 ssh 拉起常驻进程），常驻进程经
//! 任务计划程序以完整登录运行，读得到凭据管理器（Antigravity CLI 的登录等要 DPAPI，不存密码的临时
//! 任务读不到，见 `win_task`）。密码交给任务计划程序保存（[`task`]），kuaid 不存。主机页「常驻进程」→
//! 「Windows 密码」、`kuai daemon password` 设置。
//!
//! - 转接程序拉起常驻进程时先运行这个任务（[`start`]）；起不来（Windows 密码改了）记一笔，状态显示
//!   「已失效」，改用不存密码的临时任务或自己起。
//! - 开机触发器：「开机时启动」开着时主机开机就拉起常驻进程，不用等人登录。只有提权的进程注册得了：
//!   常驻进程提权就自己办；没提权（本机 Kuai 起的）时交给经 ssh 来的转接程序（管理员的 ssh 会话是
//!   提权的，一连上就来等活，[`broker`]），本机的 Kuai、命令行以管理员身份运行
//!   `kuai --logon-task <编号>`（弹 UAC，[`helper`]）。都没有时注册不带开机触发器的。
//! - Kuai 连接 Windows 主机时用的是保存着的 SSH 密码的，连上后自动设置一遍（[`LogonAsk::auto`]，见
//!   `dial`）；在主机页清除过的不设，手动设置一次恢复。

mod jobs;
mod task;

use std::time::Duration;

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::protocol::{
    ApiError, Elevate, ErrorCode, Logon, LogonAsk, LogonDone, LogonJob, LogonState, LogonTake,
    LogonWait, method as m,
};
use fr_core::tf;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::pair::{KeysDone, KeysEdit};

/// 发请求的那一头。
pub struct Requester<'a> {
    /// 经转接程序来的（它的连接，或者它上面开的虚拟连接）：经 ssh 来的，或者本机 Kuai 起的
    pub bridged: bool,
    /// 直接连上来的进程（经转接的是转接程序）在桌面会话里：本机的 Kuai、命令行，弹得出 UAC。经
    /// sshd 来的在会话 0
    pub interactive: bool,
    /// 它是不是提权的进程（直接连上来的才认，见 `Pipe::client_elevated`）
    pub elevated: &'a dyn Fn() -> bool,
}

impl Requester<'_> {
    /// 能交给请求方以管理员身份办（[`Outcome::Elevate`]）：它在这台电脑的桌面上（弹 UAC），或者是
    /// 直接连上来的提权进程（不用弹，例如管理员在 ssh 里用命令行）。经 ssh 转来的不行：照办的会是
    /// 那头的电脑。
    fn can_elevate(&self) -> bool {
        self.interactive || (!self.bridged && (self.elevated)())
    }
}

/// `daemon.logon` 办成什么样了。
pub enum Outcome {
    Done,
    /// 要以管理员身份办：客户端照着运行，再等结果
    Elevate(Elevate),
}

/// 记在 `~/.kuai/logon.json` 里的：转接程序、常驻进程都读写。
#[derive(Serialize, Deserialize)]
struct Memo {
    /// 连接时自动设置（清除后为 false）
    #[serde(default = "yes")]
    auto: bool,
    /// 转接程序上次经任务拉起常驻进程失败的时刻（Unix 秒）：Windows 密码改了。重新设置、再起来了清掉
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failed: Option<u64>,
}

fn yes() -> bool {
    true
}

impl Default for Memo {
    fn default() -> Self {
        Memo {
            auto: true,
            failed: None,
        }
    }
}

impl Memo {
    fn path() -> std::path::PathBuf {
        crate::dirs::kuai_root().join("logon.json")
    }

    fn load() -> Memo {
        std::fs::read(Self::path())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// 存盘；写不了记日志并返回错误。
    fn save(&self) -> Result<()> {
        let path = Self::path();
        let text = serde_json::to_vec_pretty(self).unwrap_or_default();
        std::fs::write(&path, text).map_err(|err| {
            let text = tf!(
                "无法写入 {path}：{reason}",
                path = path.display(),
                reason = err
            );
            crate::daemon::log(&format!("Could not write {}: {err}", path.display()));
            anyhow::anyhow!(text)
        })
    }

    /// 存上了：失败的记录清掉；`manual` 是手动设置的，恢复连接时自动设置。
    fn saved(manual: bool) {
        let mut memo = Memo::load();
        memo.auto |= manual;
        memo.failed = None;
        let _ = memo.save();
    }
}

/// 卸载时：删掉存着 Windows 密码的任务（没有不算错）。
pub fn remove() -> Result<()> {
    task::delete()
}

/// `daemon.status` 里的 `logon`。连不上任务计划程序的没有。
pub fn status() -> Option<Logon> {
    let found = match task::find() {
        Ok(found) => found,
        Err(err) => {
            crate::daemon::log(&format!(
                "Could not read the scheduled task containing the Windows password: {err:#}"
            ));
            return None;
        }
    };
    let memo = Memo::load();
    let state = match (&found, memo.failed) {
        (None, _) => LogonState::None,
        (Some(_), Some(_)) => LogonState::Invalid,
        (Some(_), None) => LogonState::Saved,
    };
    Some(Logon {
        state,
        account: crate::pipe::account_name().unwrap_or_default(),
        boot: found.is_some_and(|found| found.boot),
        auto: memo.auto,
    })
}

static JOBS: std::sync::LazyLock<jobs::Jobs<String>> = std::sync::LazyLock::new(Default::default);
/// 清除过几次密码：保存在途时清除了的（注册前后这个数变了），注册上的撤回，不算保存成功
static CLEARED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 保存开始以后清除过密码：刚注册上的撤回，报错。
fn cleared_since(seen: u64) -> Result<()> {
    if CLEARED.load(std::sync::atomic::Ordering::SeqCst) != seen {
        let _ = task::delete();
        anyhow::bail!(tr("密码已清除"));
    }
    Ok(())
}

/// 经 ssh 来的请求，等转接程序来领活最多等这么久（它和客户端几乎同时连上）
const BROKER_WAIT: Duration = Duration::from_secs(3);
/// 交给转接程序的活，这么久没办完算失败
const BROKER_TTL: Duration = Duration::from_secs(60);
/// 弹 UAC 的活：等人点
const UAC_TTL: Duration = Duration::from_secs(300);

/// `daemon.logon`：保存、清除。
pub fn set(ask: &LogonAsk, from: &Requester, stopped: &dyn Fn() -> bool) -> Result<Outcome> {
    if ask.clear {
        // 先作废在途的保存：没领的删掉，领走的、正在注册的办完撤回
        CLEARED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        JOBS.revoke_all();
        task::delete()?;
        let mut memo = Memo::load();
        memo.auto = false;
        memo.failed = None;
        // 记不住「不自动保存」的话下次连上又会注册：报错，不说清除成功
        memo.save()?;
        crate::daemon::log("Removed Windows password");
        return Ok(Outcome::Done);
    }
    let seen = CLEARED.load(std::sync::atomic::Ordering::SeqCst);
    let password = (ask.password.as_deref())
        .filter(|password| !password.is_empty())
        .ok_or_else(|| ApiError::new(ErrorCode::BadRequest, tr("请输入密码")))?;
    if ask.auto && !Memo::load().auto {
        return Ok(Outcome::Done);
    }
    // 本机的转接程序要等活的话连上时就来了；经 ssh 来的和客户端几乎同时连上，等一会儿
    let broker_wait = match from.interactive {
        true => Duration::ZERO,
        false => BROKER_WAIT,
    };
    let how = if crate::win::elevated() {
        task::register(password, true)?;
        cleared_since(seen)?;
        "with boot trigger"
    } else if from.bridged && JOBS.broker(broker_wait) {
        let token = JOBS.submit(password.to_string(), true, BROKER_TTL);
        JOBS.wait(&token, stopped).map_err(anyhow::Error::msg)?;
        cleared_since(seen)?;
        "registered by broker with boot trigger"
    } else if !ask.auto && from.can_elevate() {
        let token = JOBS.submit(password.to_string(), false, UAC_TTL);
        // UAC 那头可能一直没人来领、交活的客户端也走了：到期清掉，不把密码留在内存里
        let _ = std::thread::Builder::new()
            .name("kuaid-logon-sweep".into())
            .spawn(|| {
                std::thread::sleep(UAC_TTL + Duration::from_secs(1));
                JOBS.sweep();
            });
        return Ok(Outcome::Elevate(elevate(token)?));
    } else {
        // 没有提权的进程能办：注册不带开机触发器的。自动设置时不把带着开机触发器的换掉
        if ask.auto && task::find()?.is_some_and(|found| found.boot) {
            return Ok(Outcome::Done);
        }
        task::register(password, false)?;
        cleared_since(seen)?;
        "daemon not elevated, no boot trigger"
    };
    Memo::saved(!ask.auto);
    let by = if ask.auto {
        "Automatically saved"
    } else {
        "Saved"
    };
    crate::daemon::log(&format!("{by} Windows password ({how})"));
    Ok(Outcome::Done)
}

/// `kuai --logon-task <编号>`：以管理员身份运行，领那一件活办了。
pub const HELPER_FLAG: &str = "--logon-task";

/// 以管理员身份运行什么来领 `token` 这件活：常驻进程自己这个程序。
fn elevate(token: String) -> Result<Elevate> {
    elevate_with(HELPER_FLAG, token)
}

/// 同 [`elevate`]，领活的参数是 `flag`。
fn elevate_with(flag: &str, token: String) -> Result<Elevate> {
    use anyhow::Context as _;
    let exe = crate::exe().context(tr("无法确定 kuaid 路径"))?;
    let exe = exe.to_string_lossy();
    let mut args = Vec::new();
    if crate::dirs::isolated() {
        args.push("--home".to_string());
        args.push(crate::dirs::home_dir().to_string_lossy().into_owned());
    }
    args.push(flag.to_string());
    args.push(token.clone());
    Ok(Elevate {
        token,
        program: exe.strip_prefix(r"\\?\").unwrap_or(&exe).to_string(),
        args,
    })
}

/// 领活、报结果的只能是直接连上来的提权进程：密码不交给别的程序。
fn trusted(from: &Requester) -> Result<()> {
    if from.bridged || !(from.elevated)() {
        anyhow::bail!(ApiError::new(
            ErrorCode::Denied,
            tr("仅限以管理员身份运行的程序")
        ));
    }
    Ok(())
}

/// `daemon.logon.take`：提权的进程领活。
pub fn take(ask: &LogonTake, from: &Requester, stopped: &dyn Fn() -> bool) -> Result<Value> {
    trusted(from)?;
    match JOBS.take(ask.token.as_deref(), stopped) {
        Some((token, password)) => Ok(serde_json::to_value(LogonJob { token, password })?),
        None => Err(ApiError::not_found(tr("操作已失效。请重试。"))),
    }
}

/// `daemon.logon.done`：领了活的报结果。
pub fn done(ask: &LogonDone, from: &Requester) -> Result<()> {
    trusted(from)?;
    // 领走以后清除了密码：注册上的撤回
    if JOBS.finish(&ask.token, ask.error.clone().map_or(Ok(()), Err)) && ask.error.is_none() {
        task::delete()?;
    }
    Ok(())
}

/// `daemon.logon.wait`：等弹 UAC 办的那件活（`cancel` 是不办了）。
pub fn wait(ask: &LogonWait, stopped: &dyn Fn() -> bool) -> Result<()> {
    if ask.cancel {
        JOBS.cancel(&ask.token);
        return Ok(());
    }
    JOBS.wait(&ask.token, stopped).map_err(anyhow::Error::msg)?;
    Memo::saved(true);
    crate::daemon::log(
        "Saved Windows password (task registered as administrator with boot trigger)",
    );
    Ok(())
}

/// 转接程序拉起常驻进程时等任务的动作运行最多等这么久（平时零点几秒；登录失败时它根本不运行）
const START_WAIT: Duration = Duration::from_secs(3);

/// 转接程序拉起常驻进程：有存着密码的任务就运行它。起来了是 `Some(true)`；没起来（Windows 密码改了）
/// 记下来，是 `Some(false)`；没有这个任务、出错是 None。`note` 往常驻进程的日志里记一行（运行了任务
/// 就记，不论成败）。
pub fn start(note: &dyn Fn(&str)) -> Option<bool> {
    match task::run("now", START_WAIT) {
        Ok(None) => None,
        Ok(Some(started)) => {
            let mut memo = Memo::load();
            let failed = (!started).then(|| {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |since| since.as_secs())
            });
            if memo.failed.is_some() != failed.is_some() {
                memo.failed = failed;
                let _ = memo.save();
            }
            note(if started {
                "Starting daemon via the task with the saved Windows password"
            } else {
                "Task with saved Windows password failed to run. Login failed, the password may have changed"
            });
            Some(started)
        }
        Err(err) => {
            note(&format!(
                "Could not run the task with the saved Windows password: {err:#}"
            ));
            None
        }
    }
}

/// 转接程序：自己是提权的（管理员经 ssh 登录）就替常驻进程办要提权的活，直到退出。先把「等活」发出去
/// 再返回：之后才开始搬客户端的字节，客户端一连上就可能交活。
pub fn broker(paths: &crate::daemon::Paths) {
    if !crate::win::elevated() {
        return;
    }
    keys_broker_loop(paths);
    let Ok(mut wire) = Wire::open(paths) else {
        return;
    };
    if wire
        .send(m::DAEMON_LOGON_TAKE, &LogonTake::default())
        .is_err()
    {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("kuaid-logon-broker".into())
        .spawn(move || {
            // 不认这个方法的旧常驻进程回错误：不等了
            while let Ok(job) = wire.reply::<LogonJob>() {
                let registered = task::register(&job.password, true);
                let done = LogonDone {
                    token: job.token,
                    error: registered.err().map(|err| format!("{err:#}")),
                };
                let next = (wire.call::<Value>(m::DAEMON_LOGON_DONE, &done))
                    .and_then(|_| wire.send(m::DAEMON_LOGON_TAKE, &LogonTake::default()));
                if next.is_err() {
                    return;
                }
            }
        });
}

/// `kuai --logon-task <编号>`：本机的 Kuai、命令行以管理员身份运行的。领那一件活，注册，报结果。
pub fn helper(token: &str) -> Result<()> {
    let paths = crate::daemon::Paths::new()?;
    let mut wire = Wire::open(&paths)?;
    let take = LogonTake {
        token: Some(token.to_string()),
    };
    let job: LogonJob = wire.call(m::DAEMON_LOGON_TAKE, &take)?;
    let registered = task::register(&job.password, true);
    let done = LogonDone {
        token: job.token,
        error: registered.as_ref().err().map(|err| format!("{err:#}")),
    };
    wire.call::<Value>(m::DAEMON_LOGON_DONE, &done)?;
    registered
}

/// 命令行在本机常驻进程没提权时：自己是提权的就自己办，不然以管理员身份运行 `elevate`（弹 UAC）。
/// 返回 false 是在 UAC 里取消了。之后用 `daemon.logon.wait` 等结果。
pub fn run_elevated(elevate: &Elevate) -> Result<bool> {
    if crate::win::elevated() {
        // 出错的结果也报给常驻进程了，由 `daemon.logon.wait` 回
        let _ = helper(&elevate.token);
        return Ok(true);
    }
    shell_runas(&elevate.program, &elevate.args)
}

/// 以管理员身份运行 `program args`（弹 UAC），等它结束。点了取消是 false。
fn shell_runas(program: &str, args: &[String]) -> Result<bool> {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_CANCELLED};
    use windows_sys::Win32::System::Threading::{INFINITE, WaitForSingleObject};
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
    };
    let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain([0]).collect() };
    let (verb, file) = (wide("runas"), wide(program));
    let params = wide(&crate::term::conpty::command_line(args));
    // SAFETY: 全零是合法初值
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = params.as_ptr();
    // SW_HIDE：它不用窗口
    info.nShow = 0;
    // SAFETY: 各个字符串以 0 结尾，调用期间活着
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(ERROR_CANCELLED as i32) {
            return Ok(false);
        }
        return Err(err.into());
    }
    if !info.hProcess.is_null() {
        // SAFETY: 拿到的进程句柄，等完关掉
        unsafe {
            WaitForSingleObject(info.hProcess, INFINITE);
            CloseHandle(info.hProcess);
        }
    }
    Ok(true)
}

// ---------- 代写 administrators_authorized_keys（添加手机，见 `pair`） ----------

/// 改公钥的活：交活的是没提权的常驻进程，办的是提权的转接程序、`kuai --keys-task`。
static KEYS: std::sync::LazyLock<jobs::Jobs<KeysEdit, KeysDone>> =
    std::sync::LazyLock::new(Default::default);

/// `kuai --keys-task <编号>`：本机的 Kuai 以管理员身份运行，领那一件改公钥的活办了。
pub const KEYS_FLAG: &str = "--keys-task";

/// 一件改公钥的活（`daemon.keys.take` 的回答）。
#[derive(Serialize, Deserialize)]
struct KeysJob {
    token: String,
    edit: KeysEdit,
}

/// 办完报结果（`daemon.keys.done` 的参数）。
#[derive(Serialize, Deserialize)]
pub struct KeysReport {
    token: String,
    #[serde(default)]
    done: KeysDone,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// 有没有提权的转接程序在等改公钥的活（和客户端几乎同时连上，等一会儿）。
pub fn keys_broker() -> bool {
    KEYS.broker(BROKER_WAIT)
}

/// 同 [`keys_broker`]，不等：现在就有的才算。
#[cfg(windows)]
pub fn keys_broker_here() -> bool {
    KEYS.broker(Duration::ZERO)
}

/// 交给提权的转接程序办，等它办完。
pub fn keys_by_broker(edit: KeysEdit, stopped: &dyn Fn() -> bool) -> Result<KeysDone> {
    let token = KEYS.submit(edit, true, BROKER_TTL);
    KEYS.wait(&token, stopped).map_err(anyhow::Error::msg)
}

/// 交给本机的 Kuai 以管理员身份运行的 `kuai --keys-task` 办（弹 UAC）：返回要它运行的。
pub fn keys_by_uac(edit: KeysEdit) -> Result<Elevate> {
    let token = KEYS.submit(edit, false, UAC_TTL);
    elevate_with(KEYS_FLAG, token)
}

/// `pair.wait`：等 [`keys_by_uac`] 那件办完；`cancel` 是在 UAC 里取消了。
pub fn keys_wait(token: &str, cancel: bool, stopped: &dyn Fn() -> bool) -> Result<KeysDone> {
    if cancel {
        KEYS.cancel(token);
        return Ok(KeysDone::default());
    }
    KEYS.wait(token, stopped).map_err(anyhow::Error::msg)
}

/// `daemon.keys.take`：提权的进程领改公钥的活。
pub fn keys_take(ask: &LogonTake, from: &Requester, stopped: &dyn Fn() -> bool) -> Result<Value> {
    trusted(from)?;
    match KEYS.take(ask.token.as_deref(), stopped) {
        Some((token, edit)) => Ok(serde_json::to_value(KeysJob { token, edit })?),
        None => Err(ApiError::not_found(tr("操作已失效。请重试。"))),
    }
}

/// `daemon.keys.done`：领了改公钥的活的报结果。
pub fn keys_done(report: KeysReport, from: &Requester) -> Result<()> {
    trusted(from)?;
    let result = match report.error {
        Some(error) => Err(error),
        None => Ok(report.done),
    };
    KEYS.finish(&report.token, result);
    Ok(())
}

/// 办一件改公钥的活，报结果。
fn do_keys_job(wire: &mut Wire, job: KeysJob) -> Result<()> {
    let done = crate::pair::apply(&job.edit);
    let report = KeysReport {
        token: job.token,
        error: done.as_ref().err().map(|err| format!("{err:#}")),
        done: done.unwrap_or_default(),
    };
    wire.call::<Value>(m::DAEMON_KEYS_DONE, &report)?;
    Ok(())
}

/// `kuai --keys-task <编号>`：领那一件改公钥的活办了。
pub fn keys_helper(token: &str) -> Result<()> {
    let paths = crate::daemon::Paths::new()?;
    let mut wire = Wire::open(&paths)?;
    let take = LogonTake {
        token: Some(token.to_string()),
    };
    let job: KeysJob = wire.call(m::DAEMON_KEYS_TAKE, &take)?;
    do_keys_job(&mut wire, job)
}

/// 转接程序替常驻进程办改公钥的活，直到退出（见 [`broker`]）。不认这个方法的旧常驻进程回错误：不等了。
fn keys_broker_loop(paths: &crate::daemon::Paths) {
    let Ok(mut wire) = Wire::open(paths) else {
        return;
    };
    if wire
        .send(m::DAEMON_KEYS_TAKE, &LogonTake::default())
        .is_err()
    {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("kuaid-keys-broker".into())
        .spawn(move || {
            while let Ok(job) = wire.reply::<KeysJob>() {
                let next = do_keys_job(&mut wire, job)
                    .and_then(|()| wire.send(m::DAEMON_KEYS_TAKE, &LogonTake::default()));
                if next.is_err() {
                    return;
                }
            }
        });
}

/// 和常驻进程一问一答的专用连接（转接程序领活、提权的辅助进程用）。
struct Wire {
    writer: crate::daemon::Stream,
    reader: std::io::BufReader<crate::daemon::Stream>,
    next: u64,
}

impl Wire {
    fn open(paths: &crate::daemon::Paths) -> Result<Wire> {
        let stream = crate::daemon::dial(paths)?;
        // 等活可能等很久
        stream.set_read_timeout(None)?;
        let reader = stream.try_clone()?;
        Ok(Wire {
            writer: stream,
            reader: std::io::BufReader::new(reader),
            next: 0,
        })
    }

    fn send(&mut self, method: &str, params: &impl Serialize) -> Result<()> {
        self.next += 1;
        let request = fr_core::protocol::Request {
            id: self.next,
            method: method.into(),
            params: serde_json::to_value(params)?,
            bytes: 0,
        };
        fr_core::protocol::write_message(&mut self.writer, &request, &[])?;
        Ok(())
    }

    fn reply<T: serde::de::DeserializeOwned>(&mut self) -> Result<T> {
        use anyhow::Context as _;
        let read =
            fr_core::protocol::read_message::<_, fr_core::protocol::Response>(&mut self.reader)?;
        let (response, _) = read.context(tr("常驻进程连接已断开"))?;
        if let Some(err) = response.error {
            return Err(err.into());
        }
        Ok(serde_json::from_value(
            response.result.unwrap_or(Value::Null),
        )?)
    }

    fn call<T: serde::de::DeserializeOwned>(
        &mut self,
        method: &str,
        params: &impl Serialize,
    ) -> Result<T> {
        self.send(method, params)?;
        self.reply()
    }
}

/// `kuai --task-start [参数]`：存着密码的任务的动作。`now-<随机串>` 是转接程序要它拉起常驻进程，
/// `check-<随机串>` 是注册完核对，都先在 `~/.kuai/run` 里留下 `task-<随机串>`（运行的一方等它，见
/// `task::run_task`）；别的（开机触发器触发时没有参数，`$(Arg0)` 原样传进来）在「开机时启动」开着时
/// 才拉起。常驻进程已经在跑的不动。
pub fn task_start(arg: Option<&str>) -> Result<()> {
    let paths = crate::daemon::Paths::new()?;
    paths.create()?;
    let _ = std::env::set_current_dir(crate::dirs::home_dir());
    let (kind, nonce) = arg.and_then(|arg| arg.split_once('-')).unwrap_or_default();
    let ours = matches!(kind, "now" | "check")
        && !nonce.is_empty()
        && nonce.chars().all(|c| c.is_ascii_hexdigit());
    if ours {
        let _ = std::fs::write(paths.run.join(format!("task-{nonce}")), b"");
    }
    match (ours, kind) {
        (true, "check") => return Ok(()),
        (true, _) => {}
        _ if !crate::autostart::enabled().unwrap_or(false) => return Ok(()),
        _ => {}
    }
    if crate::daemon::dial(&paths).is_ok() {
        return Ok(());
    }
    crate::daemon::spawn(&["--daemon"])
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 记录读不出来按默认_自动设置开着() {
        let memo: Memo = serde_json::from_str("{}").unwrap();
        assert!(memo.auto && memo.failed.is_none());
        let memo: Memo = serde_json::from_str(r#"{"auto":false,"failed":5}"#).unwrap();
        assert!(!memo.auto);
        assert_eq!(memo.failed, Some(5));
        assert!(Memo::default().auto);
    }

    #[test]
    fn 交给请求方提权办_只给这台电脑上的() {
        let (yes, no) = (|| true, || false);
        let asks = |bridged, interactive, elevated: &dyn Fn() -> bool| {
            Requester {
                bridged,
                interactive,
                elevated,
            }
            .can_elevate()
        };
        // 本机 Kuai（经它起的转接程序）、桌面上的命令行：弹 UAC
        assert!(asks(true, true, &no));
        assert!(asks(false, true, &no));
        // 管理员在 ssh 里用命令行：自己就是提权的，不用弹
        assert!(asks(false, false, &yes));
        // 经 ssh 转来的（照办的会是那头的电脑）、ssh 里没提权的命令行：不行
        assert!(!asks(true, false, &yes));
        assert!(!asks(false, false, &no));
    }
}
