//! Windows 的伪终端（ConPTY）：开一个伪控制台，在里面启动 shell。只在终端托管进程（[`super::host`]）里用。
//!
//! shell 放进一个作业对象：托管进程退出（或者明说结束）时，里面的程序连同它们起的子进程一起结束。
//! 脱离了作业的（Git Bash 起的都是）在明说结束时另外找出来，一起结束（[`escaped`]，留下哪几种写在那里）。
//! 别的会话正用着的后台服务留下（[`super::shared`]）。
//!
//! 伪控制台优先用 kuaid 旁边的新版 ConPTY（`conpty.dll` 加 `OpenConsole.exe`，Windows 终端用的那套，
//! 随 Kuai 带来，见 `vendor/conpty`），没有或开不了才用系统自带的。系统自带的把程序要鼠标的请求
//! （`ESC[?1000h` 等）吞掉，终端就不知道程序要了鼠标，Claude Code 这类程序收不到滚轮；新版照转。

use fr_core::i18n::tr;
use fr_core::tf;
use std::ffi::OsStr;
use std::fs::File;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::FromRawHandle as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use anyhow::{Context as _, Result, bail};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Console::{
    COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole,
};
use windows_sys::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList,
    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES,
    STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};
use windows_sys::core::HRESULT;
use windows_sys::s;

use super::programs::MARK;
use super::programs::escaped::{self, Escaped};
use super::{Size, shared};
use crate::sync::LockExt as _;

/// 一套伪控制台的函数：系统自带的，或者随带的 `conpty.dll` 里的（签名一样，见它的 `conpty.h`）。
#[derive(Clone, Copy)]
struct Api {
    create: unsafe extern "system" fn(COORD, HANDLE, HANDLE, u32, *mut HPCON) -> HRESULT,
    resize: unsafe extern "system" fn(HPCON, COORD) -> HRESULT,
    close: unsafe extern "system" fn(HPCON),
}

fn system_api() -> Api {
    Api {
        create: CreatePseudoConsole,
        resize: ResizePseudoConsole,
        close: ClosePseudoConsole,
    }
}

/// 随带的那套：kuaid 所在目录里的 `conpty.dll`，旁边要有 `OpenConsole.exe`（`conpty.dll` 从自己旁边
/// 启动它）。只加载一次；不在或者加载不了是 `None`。
fn bundled_api() -> Option<Api> {
    static BUNDLED: OnceLock<Option<Api>> = OnceLock::new();
    *BUNDLED.get_or_init(|| {
        let dir = crate::exe().ok()?.parent()?.to_path_buf();
        if !dir.join("OpenConsole.exe").is_file() {
            return None;
        }
        let path: Vec<u16> = dir
            .join("conpty.dll")
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect();
        // SAFETY: 按完整路径加载，不到别的目录里找同名的；取出的三个函数和系统的同名函数签名一样
        unsafe {
            let module = LoadLibraryExW(
                path.as_ptr(),
                std::ptr::null_mut(),
                LOAD_WITH_ALTERED_SEARCH_PATH,
            );
            if module.is_null() {
                return None;
            }
            let create = GetProcAddress(module, s!("ConptyCreatePseudoConsole"))?;
            let resize = GetProcAddress(module, s!("ConptyResizePseudoConsole"))?;
            let close = GetProcAddress(module, s!("ConptyClosePseudoConsole"))?;
            Some(Api {
                create: std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    unsafe extern "system" fn(COORD, HANDLE, HANDLE, u32, *mut HPCON) -> HRESULT,
                >(create),
                resize: std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    unsafe extern "system" fn(HPCON, COORD) -> HRESULT,
                >(resize),
                close: std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    unsafe extern "system" fn(HPCON),
                >(close),
            })
        }
    })
}

/// 开终端用的是不是随带的新版 ConPTY（常驻进程启动时记进日志）。
pub fn uses_bundled() -> bool {
    bundled_api().is_some()
}

/// 一个伪控制台和里面的 shell。
pub struct Console {
    api: Api,
    hpc: HPCON,
    process: HANDLE,
    job: HANDLE,
    pub pid: u32,
    closed: AtomicBool,
    escaped: Mutex<Escaped>,
}

// SAFETY: 里面都是内核句柄，哪个线程用都一样；关伪控制台只做一次（`closed`）
unsafe impl Send for Console {}
unsafe impl Sync for Console {}

impl Console {
    /// 开伪控制台，在里面启动 `program`（第一项是程序，其余是参数）。
    /// 返回它、读程序输出的那一头、写程序输入的那一头。
    pub fn spawn(
        program: &[String],
        cwd: &str,
        env: &[(String, String)],
        size: Size,
    ) -> Result<(Console, File, File)> {
        if program.is_empty() {
            bail!(tr("未找到可用的 shell"));
        }
        let (in_read, in_write) = pipe()?;
        let (out_read, out_write) = pipe()?;
        let mut hpc: HPCON = 0;
        // 随带的开不了（比如 OpenConsole.exe 被拦了）就用系统自带的，管道还是这两根
        let mut api = bundled_api().unwrap_or_else(system_api);
        // SAFETY: 两个句柄是刚开的管道；hpc 是合法的输出位置
        let mut created = unsafe { (api.create)(coord(size), in_read, out_write, 0, &mut hpc) };
        if created < 0 && bundled_api().is_some() {
            api = system_api();
            // SAFETY: 同上
            created = unsafe { (api.create)(coord(size), in_read, out_write, 0, &mut hpc) };
        }
        // 伪控制台自己留了一份，这两头我们用不着了
        // SAFETY: 刚开的句柄，只关这一次
        unsafe {
            CloseHandle(in_read);
            CloseHandle(out_write);
        }
        // SAFETY: 这两头归返回的 File 管
        let (output, input) = unsafe {
            (
                File::from_raw_handle(out_read),
                File::from_raw_handle(in_write),
            )
        };
        if created < 0 {
            bail!(tf!(
                "无法创建伪控制台（{code}）",
                code = format!("0x{created:08x}")
            ));
        }
        let mark = escaped::new_mark();
        let mut env = env.to_vec();
        // 在 Kuai 的终端里起的开发版，环境里带着外面那个终端的
        env.retain(|(name, _)| !name.eq_ignore_ascii_case(MARK));
        env.push((MARK.into(), mark.clone()));
        let started = start_process(hpc, program, cwd, &env);
        let (process, pid) = match started {
            Ok(started) => started,
            Err(err) => {
                // SAFETY: hpc 是刚用这套函数创建的
                unsafe { (api.close)(hpc) };
                return Err(err);
            }
        };
        Ok((
            Console {
                api,
                hpc,
                process: process.process,
                job: process.job,
                pid,
                closed: AtomicBool::new(false),
                escaped: Mutex::new(Escaped::new(pid, mark)),
            },
            output,
            input,
        ))
    }

    pub fn resize(&self, size: Size) {
        if !self.closed.load(Ordering::Acquire) {
            // SAFETY: hpc 还没关，是这套函数创建的
            unsafe { (self.api.resize)(self.hpc, coord(size)) };
        }
    }

    /// 关掉伪控制台：里面的程序收到「窗口关了」，输出的那一头读到头。可能要等里面的程序退出，
    /// 所以放在自己的线程里调用。只做一次。
    pub fn close(&self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            // 关了以后，靠连着哪个控制台认的就认不出了
            self.escaped.locked().look(&[]);
            // SAFETY: 只关这一次，用创建它的那套函数
            unsafe { (self.api.close)(self.hpc) };
        }
    }

    /// 等 shell 退出，最多等 `ms` 毫秒（`None` 一直等）。返回退出码；没等到是 `None`。
    pub fn wait(&self, ms: Option<u32>) -> Option<i32> {
        // SAFETY: process 是我们启动的进程的句柄，一直留着
        unsafe {
            if WaitForSingleObject(self.process, ms.unwrap_or(INFINITE)) != WAIT_OBJECT_0 {
                return None;
            }
            let mut code = 0u32;
            GetExitCodeProcess(self.process, &mut code);
            Some(code as i32)
        }
    }

    /// 强行结束 shell 和它起的所有程序，除了要留下的几种（见 [`escaped`]、[`shared`]）。
    pub fn terminate(&self) {
        if !self.job.is_null() {
            shared::end_terminal(self.job, &mut self.escaped.locked());
        }
        // SAFETY: 句柄一直留着
        unsafe { TerminateProcess(self.process, 1) };
    }
}

struct Started {
    process: HANDLE,
    job: HANDLE,
}

fn start_process(
    hpc: HPCON,
    program: &[String],
    cwd: &str,
    env: &[(String, String)],
) -> Result<(Started, u32)> {
    // 属性表：只有一项，告诉新进程用哪个伪控制台
    let mut size = 0usize;
    // SAFETY: 头一次调用只问要多大
    unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size) };
    let mut attrs = vec![0u8; size];
    let list = attrs.as_mut_ptr().cast();
    // SAFETY: attrs 有 size 那么大；hpc 在调用期间有效
    let ready = unsafe {
        InitializeProcThreadAttributeList(list, 1, 0, &mut size) != 0
            && UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                hpc as *const _,
                size_of::<HPCON>(),
                std::ptr::null_mut(),
                std::ptr::null(),
            ) != 0
    };
    if !ready {
        return Err(std::io::Error::last_os_error()).context(tr("无法准备进程属性"));
    }
    // SAFETY: 全零是这个结构体的合法初值
    let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    // 设了这个标记、三个句柄留空：新进程不沿用我们的标准输入输出，只用伪控制台
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.lpAttributeList = list;

    let mut command_line = wide(&command_line(program));
    let directory = wide(&cwd.replace('/', "\\"));
    let environment = env_block(env);
    // SAFETY: 全零是合法初值
    let mut info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: 各个指针指向的缓冲区在调用期间都有效，命令行可写、以 0 结尾
    let created = unsafe {
        CreateProcessW(
            std::ptr::null(),
            command_line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED,
            environment.as_ptr().cast(),
            directory.as_ptr(),
            &startup.StartupInfo,
            &mut info,
        )
    };
    let error = std::io::Error::last_os_error();
    // SAFETY: list 是上面初始化过的
    unsafe { DeleteProcThreadAttributeList(list) };
    if created == 0 {
        return Err(error).with_context(|| tf!("无法启动 {program}", program = program[0]));
    }
    // 先放进作业再让它跑：它起的子进程都在作业里
    // SAFETY: 句柄都是刚拿到的；作业开不了也照常用，只是结束时带不走孙进程
    let job = unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if !job.is_null() {
            shared::limit(job, shared::TOGETHER);
            AssignProcessToJobObject(job, info.hProcess);
        }
        ResumeThread(info.hThread);
        CloseHandle(info.hThread);
        job
    };
    Ok((
        Started {
            process: info.hProcess,
            job,
        },
        info.dwProcessId,
    ))
}

fn pipe() -> Result<(HANDLE, HANDLE)> {
    let (mut read, mut write): (HANDLE, HANDLE) = (std::ptr::null_mut(), std::ptr::null_mut());
    // SAFETY: 两个输出位置都合法
    if unsafe { CreatePipe(&mut read, &mut write, std::ptr::null(), 0) } == 0 {
        return Err(std::io::Error::last_os_error()).context(tr("无法创建管道"));
    }
    Ok((read, write))
}

fn coord(size: Size) -> COORD {
    COORD {
        X: size.cols.clamp(1, i16::MAX as u16) as i16,
        Y: size.rows.clamp(1, i16::MAX as u16) as i16,
    }
}

fn wide(text: &str) -> Vec<u16> {
    OsStr::new(text).encode_wide().chain([0]).collect()
}

/// 环境变量块：`名=值` 一个接一个，各以 0 结尾，最后再一个 0。按名字排好（不分大小写），
/// 同名的留后面给的那个。
fn env_block(env: &[(String, String)]) -> Vec<u16> {
    let mut vars: Vec<(String, &str, &str)> = Vec::new();
    for (key, value) in env {
        if key.is_empty() || key.contains('\0') || value.contains('\0') {
            continue;
        }
        let upper = key.to_uppercase();
        vars.retain(|(existing, _, _)| *existing != upper);
        vars.push((upper, key, value));
    }
    vars.sort_by(|a, b| a.0.cmp(&b.0));
    let mut block = Vec::new();
    for (_, key, value) in vars {
        block.extend(OsStr::new(&format!("{key}={value}")).encode_wide());
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

/// 把程序和参数拼成一条命令行，按 C 运行库拆命令行的规则加引号。cmd 不照那套规则拆：`/c` 后面的一条
/// 命令写在一对引号里，里面的原样给它。
pub fn command_line(program: &[String]) -> String {
    use fr_core::task::Shell;
    let cmd = (program.first()).is_some_and(|one| Shell::of_program("", one) == Some(Shell::Cmd));
    let line = |at: usize| {
        cmd && at > 0 && at + 1 == program.len() && program[at - 1].eq_ignore_ascii_case("/c")
    };
    (program.iter().enumerate())
        .map(|(at, arg)| match line(at) {
            true => format!("\"{arg}\""),
            false => quote_arg(arg),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn quote_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_string();
    }
    let mut quoted = String::from('"');
    let mut backslashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                // 引号前面的反斜杠要成对，引号自己再加一个
                quoted.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                backslashes = 0;
            }
            _ => {
                quoted.extend(std::iter::repeat_n('\\', backslashes));
                backslashes = 0;
            }
        }
        if c != '\\' {
            quoted.push(c);
        }
    }
    // 结尾的反斜杠后面紧跟着收尾的引号，也要成对
    quoted.extend(std::iter::repeat_n('\\', backslashes * 2));
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 命令行按规则加引号() {
        let line = |args: &[&str]| {
            command_line(&args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>())
        };
        assert_eq!(line(&["pwsh.exe", "-NoLogo"]), "pwsh.exe -NoLogo");
        assert_eq!(
            line(&[r"C:\Program Files\PowerShell\7\pwsh.exe", "-NoLogo"]),
            r#""C:\Program Files\PowerShell\7\pwsh.exe" -NoLogo"#
        );
        assert_eq!(line(&["a", ""]), r#"a """#);
        assert_eq!(line(&[r#"say "hi""#]), r#""say \"hi\"""#);
        // 结尾的反斜杠不能把收尾的引号吃掉
        assert_eq!(line(&[r"C:\a b\"]), r#""C:\a b\\""#);
        assert_eq!(line(&[r#"a\\"b c"#]), r#""a\\\\\"b c""#);
        // cmd 的 /c 后面那条命令整条加一层引号，里面的原样：它只去掉最外面这一层
        assert_eq!(
            line(&[r"C:\Windows\System32\cmd.exe", "/c", r#""a b" "c" > d"#]),
            r#"C:\Windows\System32\cmd.exe /c ""a b" "c" > d""#
        );
        assert_eq!(line(&["sh.exe", "/c", "a"]), "sh.exe /c a");
    }

    #[test]
    fn 环境变量块排好序_同名的留后一个() {
        let env = [
            ("b".to_string(), "2".to_string()),
            ("A".to_string(), "1".to_string()),
            ("B".to_string(), "3".to_string()),
        ];
        let block = String::from_utf16(&env_block(&env)).unwrap();
        assert_eq!(block, "A=1\0B=3\0\0");
    }
}
