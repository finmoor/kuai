//! 存着 Windows 密码的任务（任务计划程序的 COM 接口，密码不经命令行、不落文件）。
//!
//! 以当前账户、存密码（Password 登录）、普通权限运行固定入口 `~/.kuai/bin/kuai.exe --task-start
//! $(Arg0)`（升级换版本不用改任务：改任务要再给一次密码）。`Run` 带的参数替换 `$(Arg0)`：转接程序
//! 拉起常驻进程时是 `now-<随机串>`，注册完核对时是 `check-<随机串>`，动作一开始在 `~/.kuai/run` 里
//! 留下 `task-<随机串>`，运行的一方等它（[`run_task`]）；开机触发器触发时没有参数，原样传进来。
//!
//! 在 Windows 沙盒里实测（从没登录过的管理员账户，经任务运行）：
//! - 起的进程在会话 0、提权、带批处理登录的组，DPAPI 能用（凭据管理器读得出）。
//! - 密码不对注册时就报 0x8007052E；注册时核对密码，任务里存的是系统加密的一份。
//! - 改过密码以后，`Run` 照样接受，任务起不来，「上次运行结果」不变（日志默认不记）；「上次运行
//!   时间」只精确到秒，一秒内运行两次也不变，都靠不住。改任务的任何一项（触发器也是）都要再给
//!   密码，不给报 0x8007052E。
//! - 开机触发器只有管理员（提权的令牌）注册得了，不然拒绝访问；不带触发器的没提权也能注册。
//!   普通用户默认没有「作为批处理作业登录」的权限，注册得了、运行不了。
//!
//! 起的常驻进程一律普通权限：管道只按账户认人，没提权的程序也连得上，常驻进程提权就等于把管理员权限
//! 交给了它们。要提权的活（注册开机触发器）交给提权的转接程序办（见 `super::jobs`）。
//!
//! 任务名带账户的 SID：同一台电脑的几个账户各用各的。旧版本的任务名不分账户（[`legacy`]），只认、
//! 只删运行主体是自己的。

use std::mem::ManuallyDrop;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use fr_core::i18n::tr;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::TaskScheduler::{
    IRegisteredTask, ITaskFolder, ITaskService, TASK_CREATE_OR_UPDATE, TASK_LOGON_PASSWORD,
    TaskScheduler,
};
use windows::Win32::System::Variant::{VARIANT, VT_BSTR, VariantClear};
use windows::core::BSTR;

/// 注册完运行一次核对，最多等它起来这么久（平时几十毫秒）
const VERIFY_WAIT: Duration = Duration::from_secs(10);

/// 任务名：带账户的 SID。测试实例另起一个（按主目录算），不碰平时那个。
pub fn name() -> Result<String> {
    let sid = crate::pipe::user_sid()?;
    Ok(match crate::dirs::isolated() {
        false => format!("Kuai kuaid logon {sid}"),
        true => format!("Kuai kuaid logon {sid} {:08x}", home_hash()),
    })
}

/// 旧版本的任务名（不分账户）。
fn legacy() -> String {
    match crate::dirs::isolated() {
        false => "Kuai kuaid logon".to_string(),
        true => format!("Kuai kuaid logon {:08x}", home_hash()),
    }
}

fn home_hash() -> u32 {
    let home = crate::dirs::home_dir().to_string_lossy().to_lowercase();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in home.bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash as u32
}

/// 任务 XML 里的运行主体是不是 `account`（`域\名`）或 `sid`：任务计划程序存哪种写法都有。
fn owned_by(xml: &str, account: &str, sid: &str) -> bool {
    let Some(user) =
        (xml.split_once("<UserId>")).and_then(|(_, rest)| rest.split_once("</UserId>"))
    else {
        return false;
    };
    let user = user.0.trim().replace("&amp;", "&");
    let bare = |name: &str| name.rsplit('\\').next().unwrap_or(name).to_lowercase();
    user.eq_ignore_ascii_case(sid)
        || user.eq_ignore_ascii_case(account)
        || (!user.contains('\\') && bare(&user) == bare(account))
}

/// 有这个任务时它的情况。
pub struct Found {
    /// 带着开机触发器
    pub boot: bool,
}

/// 找这个任务；没有是 None。
pub fn find() -> Result<Option<Found>> {
    let session = Session::open()?;
    Ok(session.get()?.map(|task| Found {
        // SAFETY: 有效的接口
        boot: unsafe { task.Xml() }.is_ok_and(|xml| xml.to_string().contains("<BootTrigger")),
    }))
}

/// 用 `password` 注册（已有的换掉）：`boot` 带开机触发器（要提权）。密码对不对注册时系统就核对了；
/// 注册完运行一次，核对这个账户能以这种方式登录，不能的删掉、报错。原来就有这个任务的不删：账户早就
/// 核对过，这次没跑起来是一时的（例如正在关机）。删了的话下次开机就没有能读凭据的方式拉起常驻进程。
pub fn register(password: &str, boot: bool) -> Result<()> {
    let session = Session::open()?;
    let account = crate::pipe::account_name()?;
    let sid = crate::pipe::user_sid()?;
    let home = crate::dirs::home_dir().to_string_lossy().into_owned();
    let mut line: Vec<String> = Vec::new();
    if crate::dirs::isolated() {
        line.push("--home".into());
        line.push(home.clone());
    }
    line.push("--task-start".into());
    // 任务计划程序替换成 `Run` 带的参数
    line.push("$(Arg0)".into());
    let entry = crate::entry::path().to_string_lossy().into_owned();
    let arguments = crate::term::conpty::command_line(&line);
    // 本人能改、能删：没提权的常驻进程也管得了提权注册的这个（改要再给密码）
    let sddl = format!("D:(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;{sid})");
    let xml = task_xml(&account, &entry, &arguments, &home, boot);
    let existed = session.get()?.is_some();
    // SAFETY: 参数都是有效的 BSTR、VARIANT，调用期间活着
    let registered = unsafe {
        session.folder.RegisterTask(
            &BSTR::from(name()?),
            &BSTR::from(xml),
            TASK_CREATE_OR_UPDATE.0,
            &Var::text(&account).0,
            &Var::text(password).0,
            TASK_LOGON_PASSWORD,
            &Var::text(&sddl).0,
        )
    };
    let task = registered.map_err(|err| anyhow!(describe(&err)))?;
    // 运行不了（报错）和没起来一样看
    let ran = run_task(&task, "check", VERIFY_WAIT);
    if !existed && !matches!(ran, Ok(true)) {
        let _ = session.delete();
        ran?;
        bail!("{}", tr("此账户缺少「作为批处理作业登录」权限"));
    }
    // 旧版本注册的（不分账户、最高权限）：换成了新的，删掉
    let _ = session.delete_legacy();
    Ok(())
}

/// 删掉这个任务（没有不算错）。
pub fn delete() -> Result<()> {
    Session::open()?.delete()
}

/// 运行这个任务（`kind` 见 [`run_task`]），`wait` 以内起来了是 `Some(true)`，没起来（登录失败：
/// 密码改了）是 `Some(false)`。没有这个任务是 None。
pub fn run(kind: &str, wait: Duration) -> Result<Option<bool>> {
    let session = Session::open()?;
    match session.get()? {
        Some(task) => run_task(&task, kind, wait).map(Some),
        None => Ok(None),
    }
}

/// 运行 `task`（参数 `<kind>-<随机串>`），等它的动作在 `~/.kuai/run` 里留下 `task-<随机串>`
/// （[`super::task_start`]）：登录失败时动作根本不运行。
fn run_task(task: &IRegisteredTask, kind: &str, wait: Duration) -> Result<bool> {
    let nonce = fr_core::askpass::random_token();
    let marker = crate::daemon::Paths::new()?
        .run
        .join(format!("task-{nonce}"));
    let arg = format!("{kind}-{nonce}");
    // SAFETY: 参数是有效的 VARIANT，调用期间活着
    unsafe { task.Run(&Var::text(&arg).0) }.map_err(|err| anyhow!(describe(&err)))?;
    let deadline = Instant::now() + wait;
    loop {
        if marker.exists() {
            let _ = std::fs::remove_file(&marker);
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
const E_ACCESSDENIED: u32 = 0x8007_0005;

/// 任务计划程序的错误写成一句话。
fn describe(err: &windows::core::Error) -> String {
    match err.code().0 as u32 {
        0x8007_052E => tr("密码不正确").to_string(),
        0x8007_052F => tr("此账户不允许以这种方式登录，例如密码为空").to_string(),
        0x8007_0532 | 0x8007_0773 => tr("密码已过期").to_string(),
        0x8007_0569 => tr("此账户缺少「作为批处理作业登录」权限").to_string(),
        E_ACCESSDENIED => tr("拒绝访问").to_string(),
        code => format!("{} (0x{code:08X})", err.message().trim()),
    }
}

/// 任务的 XML。`high`：最高权限运行（管理员是提权的令牌）。设置照拉起常驻进程的临时任务
/// （`win_task`）：不限运行时长，用电池时照样运行，优先级正常。
fn task_xml(account: &str, command: &str, arguments: &str, dir: &str, boot: bool) -> String {
    let (account, command, arguments, dir) = (
        crate::win_task::escape(account),
        crate::win_task::escape(command),
        crate::win_task::escape(arguments),
        crate::win_task::escape(dir),
    );
    let triggers = match boot {
        true => {
            "\n  <Triggers>\n    <BootTrigger>\n      <Enabled>true</Enabled>\n    </BootTrigger>\n  </Triggers>"
        }
        false => "",
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Kuai kuaid</Description>
  </RegistrationInfo>{triggers}
  <Principals>
    <Principal id="Author">
      <UserId>{account}</UserId>
      <LogonType>Password</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>Parallel</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <StartWhenAvailable>false</StartWhenAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>true</Hidden>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{command}</Command>
      <Arguments>{arguments}</Arguments>
      <WorkingDirectory>{dir}</WorkingDirectory>
    </Exec>
  </Actions>
</Task>
"#
    )
}

/// 连着任务计划程序的根目录。先放接口再收 COM（字段按声明的先后丢弃）。
struct Session {
    folder: ITaskFolder,
    _com: Com,
}

impl Session {
    fn open() -> Result<Session> {
        let com = Com::init();
        // SAFETY: COM 已在这个线程上初始化
        let service: ITaskService =
            unsafe { CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER) }
                .map_err(|err| anyhow!("{}: {}", tr("无法连接任务计划程序"), describe(&err)))?;
        let empty = Var::empty();
        // SAFETY: 四个空的 VARIANT：连本机、以自己的身份
        unsafe { service.Connect(&empty.0, &empty.0, &empty.0, &empty.0) }
            .map_err(|err| anyhow!("{}: {}", tr("无法连接任务计划程序"), describe(&err)))?;
        // SAFETY: 有效的 BSTR
        let folder = unsafe { service.GetFolder(&BSTR::from("\\")) }
            .map_err(|err| anyhow!(describe(&err)))?;
        Ok(Session { folder, _com: com })
    }

    /// 这个任务；没有是 None。还没换成新名字的，用旧版本注册的那个（运行主体是自己的）。
    fn get(&self) -> Result<Option<IRegisteredTask>> {
        match self.task(&name()?)? {
            Some(task) => Ok(Some(task)),
            None => self.legacy(),
        }
    }

    /// 名为 `name` 的任务；没有是 None。
    fn task(&self, name: &str) -> Result<Option<IRegisteredTask>> {
        // SAFETY: 有效的 BSTR
        match unsafe { self.folder.GetTask(&BSTR::from(name)) } {
            Ok(task) => Ok(Some(task)),
            Err(err) if missing(&err) => Ok(None),
            Err(err) => Err(anyhow!(describe(&err))),
        }
    }

    /// 旧版本注册的任务，运行主体是自己的才算（别的账户的不碰）。
    fn legacy(&self) -> Result<Option<IRegisteredTask>> {
        let Some(task) = self.task(&legacy())? else {
            return Ok(None);
        };
        let account = crate::pipe::account_name()?;
        let sid = crate::pipe::user_sid()?;
        // SAFETY: 有效的接口
        let xml = unsafe { task.Xml() }.map_err(|err| anyhow!(describe(&err)))?;
        Ok(owned_by(&xml.to_string(), &account, &sid).then_some(task))
    }

    fn delete(&self) -> Result<()> {
        self.remove(&name()?)?;
        self.delete_legacy()
    }

    /// 删掉旧版本注册的任务（运行主体是自己的才删）。
    fn delete_legacy(&self) -> Result<()> {
        match self.legacy()? {
            Some(_) => self.remove(&legacy()),
            None => Ok(()),
        }
    }

    fn remove(&self, name: &str) -> Result<()> {
        // SAFETY: 有效的 BSTR
        match unsafe { self.folder.DeleteTask(&BSTR::from(name), 0) } {
            Err(err) if !missing(&err) => Err(anyhow!(describe(&err))),
            _ => Ok(()),
        }
    }
}

/// 没有这个任务（文件、路径不存在）。
fn missing(err: &windows::core::Error) -> bool {
    matches!(err.code().0 as u32, 0x8007_0002 | 0x8007_0003)
}

/// 这个线程上的 COM：初始化成了的，用完收掉（已经以别的方式初始化过的不收）。
struct Com(bool);

impl Com {
    fn init() -> Com {
        // SAFETY: 没有参数要活多久
        Com(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: 和上面成功的那次初始化配对
            unsafe { CoUninitialize() };
        }
    }
}

/// 传给 COM 的 VARIANT，丢弃时还回去。
struct Var(VARIANT);

impl Var {
    fn empty() -> Var {
        Var(VARIANT::default())
    }

    fn text(text: &str) -> Var {
        let mut var = VARIANT::default();
        // SAFETY: 填成 BSTR 这一种，类型和值对得上；丢弃时由 VariantClear 还回去
        unsafe {
            let inner = &mut *var.Anonymous.Anonymous;
            inner.vt = VT_BSTR;
            inner.Anonymous.bstrVal = ManuallyDrop::new(BSTR::from(text));
        }
        Var(var)
    }
}

impl Drop for Var {
    fn drop(&mut self) {
        // SAFETY: 是上面填的（或者空的）
        unsafe {
            let _ = VariantClear(&mut self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 任务的_xml_存密码_普通权限_开机触发器可选_转义() {
        let xml = task_xml(
            r"PC\A&B",
            r"C:\Users\A&B\.kuai\bin\kuai.exe",
            "--task-start $(Arg0)",
            r"C:\Users\A&B",
            true,
        );
        assert!(xml.contains(r"<UserId>PC\A&amp;B</UserId>"));
        assert!(xml.contains("<LogonType>Password</LogonType>"));
        assert!(xml.contains("<RunLevel>LeastPrivilege</RunLevel>"));
        assert!(xml.contains("<BootTrigger>"));
        assert!(xml.contains("<Arguments>--task-start $(Arg0)</Arguments>"));
        assert!(xml.contains(r"<Command>C:\Users\A&amp;B\.kuai\bin\kuai.exe</Command>"));
        let plain = task_xml("PC\\a", "k.exe", "--task-start $(Arg0)", "C:\\", false);
        assert!(!plain.contains("<Triggers>"));
    }

    #[test]
    fn 旧任务只认运行主体是自己的() {
        let xml = |user: &str| format!("<Principal><UserId>{user}</UserId></Principal>");
        let sid = "S-1-5-21-1-2-3-1001";
        assert!(owned_by(&xml(r"PC\Ann"), r"PC\ann", sid));
        assert!(owned_by(&xml(sid), r"PC\ann", sid));
        assert!(owned_by(&xml("Ann"), r"PC\ann", sid));
        assert!(!owned_by(&xml(r"PC\Bob"), r"PC\ann", sid));
        assert!(!owned_by(&xml("S-1-5-21-1-2-3-1002"), r"PC\ann", sid));
        assert!(!owned_by("<Task/>", r"PC\ann", sid));
    }
}
