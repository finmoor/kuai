//! Windows 的本机通道：命名管道 `\\.\pipe\kuaid-<哈希>`。
//!
//! - 只给本人：安全描述符里只有自己的 SID（所有者也是它），拒绝网络上的连接。管道名谁都能建：
//!   客户端连上以后核对所有者是自己，别的账号抢先建了同名管道，请求（里面有密码）也不会发给它；
//!   常驻进程建好第一个实例也核对一遍，名字被占了就不听。
//! - 读写用重叠 I/O：同步句柄上的读写由系统排成一队，一个线程卡在读上，别的线程就写不出去。
//!   每个 [`Pipe`]（`try_clone` 出来的也是）用自己的事件，一个线程读、一个线程写互不耽误。
//! - 管道没有半关：`shutdown` 让这一头卡着的读写马上返回、之后读到的都是结尾；对方要等这一头的
//!   句柄都关了才知道。

use std::cell::Cell;
use std::io::{self, Read, Write};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::time::{Duration, Instant};

use fr_core::tf;
use windows_sys::Win32::Foundation::{
    BOOL, CloseHandle, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_OPERATION_ABORTED,
    ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED, GENERIC_READ, GENERIC_WRITE,
    GetLastError, HANDLE, INVALID_HANDLE_VALUE, LocalFree, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_KERNEL_OBJECT,
};
use windows_sys::Win32::Security::{
    EqualSid, GetTokenInformation, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile,
    SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, WaitNamedPipeW,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, INFINITE, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};

/// 每个方向的缓冲（终端一下子输出很多时不用来回等）
const BUFFER: u32 = 64 * 1024;

/// 常驻进程的管道名：账号的 SID 和 `~/.kuai` 的位置一起算哈希（隔离的测试目录各用各的）。
pub fn name(root: &Path) -> io::Result<String> {
    let sid = Sid::current()?.text()?;
    let root = root.to_string_lossy().replace('\\', "/").to_lowercase();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in format!("{sid}|{root}").bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    Ok(format!(r"\\.\pipe\kuaid-{hash:016x}"))
}

/// 连上名为 `name` 的管道。没有这个管道（常驻进程没在跑）是 `NotFound`；实例都占着就等，最多等
/// `wait`。管道不是本人建的是 `PermissionDenied`。
pub fn connect(name: &str, wait: Duration) -> io::Result<Pipe> {
    let wide = wide(name);
    let sid = Sid::current()?;
    let deadline = Instant::now() + wait;
    loop {
        // 只许那头认出我们是谁，不许它拿我们的身份办事
        let flags = FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION;
        // SAFETY: 名字以 0 结尾；拿到的句柄交给 Pipe
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                null(),
                OPEN_EXISTING,
                flags,
                null_mut(),
            )
        };
        if handle != INVALID_HANDLE_VALUE {
            let pipe = Pipe::new(Handle(handle))?;
            if !owned_by(handle, &sid) {
                let message = tf!("{name} 并非由本账号创建", name = name);
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, message));
            }
            return Ok(pipe);
        }
        let err = io::Error::last_os_error();
        let left = deadline.saturating_duration_since(Instant::now());
        if err.raw_os_error() != Some(ERROR_PIPE_BUSY as i32) || left.is_zero() {
            return Err(err);
        }
        // SAFETY: 名字以 0 结尾
        unsafe { WaitNamedPipeW(wide.as_ptr(), millis(left).min(1000)) };
    }
}

/// 常驻进程这一头。始终留一个实例等着：连上一个先建好下一个再交出去，中间没有空档（那时来的
/// 客户端会以为常驻进程没在跑）。
pub struct Listener {
    name: Vec<u16>,
    security: Security,
    /// 等着下一个客户端的实例
    next: Option<Handle>,
}

impl Listener {
    /// 建好第一个实例。名字被别的账号占了（建出来的实例归它的管道）报 `AddrInUse`。
    pub fn bind(name: &str) -> io::Result<Listener> {
        let sid = Sid::current()?;
        let mut listener = Listener {
            name: wide(name),
            security: Security::own(&sid)?,
            next: None,
        };
        let first = listener.instance()?;
        if !owned_by(first.0, &sid) {
            let message = tf!("{name} 已被其他账号占用", name = name);
            return Err(io::Error::new(io::ErrorKind::AddrInUse, message));
        }
        listener.next = Some(first);
        Ok(listener)
    }

    fn instance(&self) -> io::Result<Handle> {
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.security.0,
            bInheritHandle: 0,
        };
        // SAFETY: 名字以 0 结尾；安全描述符活得比这次调用长
        let handle = unsafe {
            CreateNamedPipeW(
                self.name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                BUFFER,
                BUFFER,
                0,
                &attributes,
            )
        };
        match handle == INVALID_HANDLE_VALUE {
            true => Err(io::Error::last_os_error()),
            false => Ok(Handle(handle)),
        }
    }

    /// 等下一个客户端连上来。
    pub fn accept(&mut self) -> io::Result<Pipe> {
        loop {
            let waiting = match self.next.take() {
                Some(handle) => handle,
                None => self.instance()?,
            };
            let connected = wait_client(&waiting)?;
            // 建不出来就等下一次 accept 再建
            self.next = self.instance().ok();
            if connected {
                return Pipe::new(waiting);
            }
        }
    }
}

/// 等客户端连上这个实例。客户端连上又走了（没等到就关了）是 false。
fn wait_client(handle: &Handle) -> io::Result<bool> {
    let event = event()?;
    // SAFETY: OVERLAPPED 全零是合法初值
    let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
    ov.hEvent = event.0;
    // SAFETY: 句柄是重叠方式建的；ov 活到下面等完
    if unsafe { ConnectNamedPipe(handle.0, &mut ov) } != 0 {
        return Ok(true);
    }
    // SAFETY: 只取错误码
    match unsafe { GetLastError() } {
        ERROR_PIPE_CONNECTED => return Ok(true),
        ERROR_NO_DATA => return Ok(false),
        ERROR_IO_PENDING => {}
        err => return Err(io::Error::from_raw_os_error(err as i32)),
    }
    let mut done = 0u32;
    // SAFETY: 等上面发起的那一次结束
    if unsafe { GetOverlappedResult(handle.0, &ov, &mut done, 1) } != 0 {
        return Ok(true);
    }
    let err = io::Error::last_os_error();
    match ended(&err) {
        true => Ok(false),
        false => Err(err),
    }
}

/// 一条管道连接。
pub struct Pipe {
    shared: Arc<Shared>,
    /// 这一份自己用的事件：重叠读写完成时置位
    event: Handle,
    read_timeout: Cell<Option<Duration>>,
}

struct Shared {
    handle: Handle,
    /// `shutdown` 以后置位
    closed: Handle,
}

impl Pipe {
    fn new(handle: Handle) -> io::Result<Pipe> {
        Ok(Pipe {
            shared: Arc::new(Shared {
                handle,
                closed: event()?,
            }),
            event: event()?,
            read_timeout: Cell::new(None),
        })
    }

    /// 同一条连接再拿一份，给另一个线程用。
    pub fn try_clone(&self) -> io::Result<Pipe> {
        Ok(Pipe {
            shared: self.shared.clone(),
            event: event()?,
            read_timeout: Cell::new(self.read_timeout.get()),
        })
    }

    /// 读最多等多久（只管这一份）；None 是一直等。
    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.read_timeout.set(timeout);
        Ok(())
    }

    /// 两个方向一起停（管道没有半关，`how` 只为和套接字一样的写法）。
    pub fn shutdown(&self, _how: std::net::Shutdown) -> io::Result<()> {
        // SAFETY: 有效的事件
        unsafe { SetEvent(self.shared.closed.0) };
        Ok(())
    }

    fn is_closed(&self) -> bool {
        // SAFETY: 有效的事件，不等
        unsafe { WaitForSingleObject(self.shared.closed.0, 0) == WAIT_OBJECT_0 }
    }

    /// 常驻进程这一头：对方是不是以管理员身份（提权）运行的。要先从它那里读到过东西。
    ///
    /// 客户端只许我们认出它是谁（`SECURITY_IDENTIFICATION`），够查它的令牌；比我们权限高的进程，
    /// 系统也只给到认出这一级。
    pub fn client_elevated(&self) -> bool {
        use windows_sys::Win32::Security::{RevertToSelf, TOKEN_ELEVATION, TokenElevation};
        use windows_sys::Win32::System::Pipes::ImpersonateNamedPipeClient;
        use windows_sys::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};
        // SAFETY: 句柄是这条连接的；认完马上恢复自己的身份
        if unsafe { ImpersonateNamedPipeClient(self.shared.handle.0) } == 0 {
            return false;
        }
        let mut token: HANDLE = null_mut();
        // SAFETY: 以我们自己的身份打开这个线程上对方的令牌（认出这一级的令牌只能这样开）
        let opened = unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token) };
        // SAFETY: 不带参数；失败的话这个线程还顶着对方的身份，不能再用
        if unsafe { RevertToSelf() } == 0 {
            std::process::abort();
        }
        if opened == 0 {
            return false;
        }
        let token = Handle(token);
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut len = 0u32;
        // SAFETY: 缓冲区就是这个结构体
        let ok = unsafe {
            GetTokenInformation(
                token.0,
                TokenElevation,
                (&raw mut elevation).cast(),
                size_of::<TOKEN_ELEVATION>() as u32,
                &mut len,
            )
        };
        ok != 0 && elevation.TokenIsElevated != 0
    }

    /// 常驻进程这一头：对方在不在桌面会话里（会话号不是 0）。经 sshd 来的、服务在会话 0，没有桌面，
    /// 弹不出 UAC。
    pub fn client_interactive(&self) -> bool {
        use windows_sys::Win32::System::Pipes::GetNamedPipeClientSessionId;
        let mut session = 0u32;
        // SAFETY: 句柄是这条连接的
        let ok = unsafe { GetNamedPipeClientSessionId(self.shared.handle.0, &mut session) };
        ok != 0 && session != 0
    }

    /// 常驻进程这一头：对方是哪个进程。
    pub fn client_pid(&self) -> Option<u32> {
        use windows_sys::Win32::System::Pipes::GetNamedPipeClientProcessId;
        let mut pid = 0u32;
        // SAFETY: 句柄是这条连接的
        let ok = unsafe { GetNamedPipeClientProcessId(self.shared.handle.0, &mut pid) };
        (ok != 0 && pid != 0).then_some(pid)
    }

    /// 发起一次重叠读写、等它结束：`timeout` 到了或者 `shutdown` 了就取消。取消的也等它真的结束
    /// 才返回（OVERLAPPED 和缓冲区要活到那时）。返回传了多少字节。
    fn io(
        &self,
        timeout: Option<Duration>,
        start: impl FnOnce(HANDLE, *mut OVERLAPPED) -> BOOL,
    ) -> io::Result<u32> {
        let handle = self.shared.handle.0;
        // SAFETY: OVERLAPPED 全零是合法初值
        let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
        ov.hEvent = self.event.0;
        if start(handle, &mut ov) == 0 {
            // SAFETY: 只取错误码
            let err = unsafe { GetLastError() };
            if err != ERROR_IO_PENDING {
                return Err(io::Error::from_raw_os_error(err as i32));
            }
        }
        let events = [self.event.0, self.shared.closed.0];
        let wait = timeout.map_or(INFINITE, millis);
        // SAFETY: 两个都是有效的事件
        let woke = unsafe { WaitForMultipleObjects(2, events.as_ptr(), 0, wait) };
        if woke != WAIT_OBJECT_0 {
            // SAFETY: 只取消这一次
            unsafe { CancelIoEx(handle, &ov) };
        }
        let mut done = 0u32;
        // SAFETY: 等这一次真的结束（取消了的也是）
        if unsafe { GetOverlappedResult(handle, &ov, &mut done, 1) } != 0 {
            return Ok(done);
        }
        // SAFETY: 只取错误码
        let err = unsafe { GetLastError() };
        Err(match (err, woke) {
            (ERROR_OPERATION_ABORTED, WAIT_TIMEOUT) => io::ErrorKind::TimedOut.into(),
            (ERROR_OPERATION_ABORTED, _) => io::ErrorKind::BrokenPipe.into(),
            _ => io::Error::from_raw_os_error(err as i32),
        })
    }
}

impl std::fmt::Debug for Pipe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pipe")
            .field("handle", &self.shared.handle.0)
            .finish()
    }
}

impl Read for Pipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.is_closed() {
            return Ok(0);
        }
        let (ptr, len) = (buf.as_mut_ptr(), buf.len().min(u32::MAX as usize) as u32);
        // SAFETY: ptr、len 是 buf 的；io 等这次读结束才返回
        let read = self.io(self.read_timeout.get(), |handle, ov| unsafe {
            ReadFile(handle, ptr, len, null_mut(), ov)
        });
        match read {
            Ok(n) => Ok(n as usize),
            // 对方关了、这一头 shutdown 了：都是读到了结尾
            Err(err) if ended(&err) => Ok(0),
            Err(err) => Err(err),
        }
    }
}

impl Write for Pipe {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.is_closed() {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let (ptr, len) = (buf.as_ptr(), buf.len().min(u32::MAX as usize) as u32);
        // SAFETY: ptr、len 是 buf 的；io 等这次写结束才返回
        let written = self.io(None, |handle, ov| unsafe {
            WriteFile(handle, ptr, len, null_mut(), ov)
        });
        written.map(|n| n as usize)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// 连接到头了：对方关了、没连着，或者这一头 shutdown 了。
fn ended(err: &io::Error) -> bool {
    let code = err.raw_os_error().map(|code| code as u32);
    matches!(
        code,
        Some(ERROR_BROKEN_PIPE | ERROR_PIPE_NOT_CONNECTED | ERROR_NO_DATA)
    ) || (code.is_none() && err.kind() == io::ErrorKind::BrokenPipe)
}

/// 要关的句柄。
struct Handle(HANDLE);

// SAFETY: 句柄只是个编号，哪个线程用都行
unsafe impl Send for Handle {}
// SAFETY: 同上；并发的读写各用各的 OVERLAPPED
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: 句柄是这里拿着的，只关这一次
        unsafe { CloseHandle(self.0) };
    }
}

/// 手动复位的事件：重叠读写开始时系统把它清掉，结束时置位。
fn event() -> io::Result<Handle> {
    // SAFETY: 都是空指针或常数
    let handle = unsafe { CreateEventW(null(), 1, 0, null()) };
    match handle.is_null() {
        true => Err(io::Error::last_os_error()),
        false => Ok(Handle(handle)),
    }
}

/// 当前账号的 SID，写成 `S-1-5-21-…`（计划任务以它为用户，见 `win_task`）。
pub fn user_sid() -> io::Result<String> {
    Sid::current()?.text()
}

/// 文件只给本人和 SYSTEM：不再沿用文件夹的权限（Windows 的 ssh 不用别人也能读的私钥）。
pub fn own_only(path: &std::path::Path) -> io::Result<()> {
    use windows_sys::Win32::Security::Authorization::{SE_FILE_OBJECT, SetNamedSecurityInfoW};
    use windows_sys::Win32::Security::{
        ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl,
        PROTECTED_DACL_SECURITY_INFORMATION,
    };
    let sid = Sid::current()?.text()?;
    let sddl = wide(&format!("D:P(A;;FA;;;{sid})(A;;FA;;;SY)"));
    let mut sd: PSECURITY_DESCRIPTOR = null_mut();
    // SAFETY: 字符串以 0 结尾；拿到的内存下面还回去
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let (mut present, mut defaulted, mut dacl): (BOOL, BOOL, *mut ACL) = (0, 0, null_mut());
    // SAFETY: sd 是上面建的；dacl 指在它里面，用完才还
    let found = unsafe { GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted) };
    let path = wide(&path.to_string_lossy());
    let err = match found {
        0 => io::Error::last_os_error().raw_os_error().unwrap_or(1) as u32,
        // SAFETY: 路径以 0 结尾，dacl 有效
        _ => unsafe {
            SetNamedSecurityInfoW(
                path.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                dacl,
                null(),
            )
        },
    };
    // SAFETY: ConvertStringSecurityDescriptorToSecurityDescriptorW 分配的
    unsafe { LocalFree(sd) };
    match err {
        0 => Ok(()),
        err => Err(io::Error::from_raw_os_error(err as i32)),
    }
}

/// 当前账号写成 `计算机\用户名`（域账户是 `域\用户名`）：存密码的任务以它登录（见 `logon`）。
pub fn account_name() -> io::Result<String> {
    use windows_sys::Win32::Security::{LookupAccountSidW, SID_NAME_USE};
    let sid = Sid::current()?;
    let (mut name, mut domain) = (vec![0u16; 256], vec![0u16; 256]);
    loop {
        let (mut name_len, mut domain_len) = (name.len() as u32, domain.len() as u32);
        let mut kind: SID_NAME_USE = 0;
        // SAFETY: 两个缓冲区和它们的长度如实给了
        let ok = unsafe {
            LookupAccountSidW(
                null(),
                sid.psid(),
                name.as_mut_ptr(),
                &mut name_len,
                domain.as_mut_ptr(),
                &mut domain_len,
                &mut kind,
            )
        };
        if ok != 0 {
            let text = |buf: &[u16], len: u32| String::from_utf16_lossy(&buf[..len as usize]);
            let (name, domain) = (text(&name, name_len), text(&domain, domain_len));
            return Ok(match domain.is_empty() {
                true => name,
                false => format!(r"{domain}\{name}"),
            });
        }
        let err = io::Error::last_os_error();
        // 122：缓冲区不够大，长度已改成要的
        if err.raw_os_error() != Some(122) || name.len() > 4096 {
            return Err(err);
        }
        name.resize(name_len.max(name.len() as u32 * 2) as usize, 0);
        domain.resize(domain_len.max(domain.len() as u32 * 2) as usize, 0);
    }
}

/// 进程 `pid` 是本人的。打不开的（别的账号的、系统的）不是。
pub fn mine(pid: u32) -> bool {
    // SAFETY: 句柄交给 Handle 关；两个 SID 都有效
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return false;
        }
        let process = Handle(process);
        let (theirs, own) = (Sid::of(process.0), Sid::current());
        theirs.is_ok_and(|theirs| own.is_ok_and(|own| EqualSid(theirs.psid(), own.psid()) != 0))
    }
}

/// 一个账号的 SID。
struct Sid {
    /// `GetTokenInformation(TokenUser)` 写的那块内存（`TOKEN_USER` 后面跟着 SID 本身），按指针对齐
    buf: Vec<usize>,
}

impl Sid {
    fn current() -> io::Result<Sid> {
        // SAFETY: 自己的伪句柄，不用关
        Self::of(unsafe { GetCurrentProcess() })
    }

    /// 进程的账号的。
    fn of(process: HANDLE) -> io::Result<Sid> {
        let mut token: HANDLE = null_mut();
        // SAFETY: 传进去的都是有效的指针；拿到的句柄交给 Handle 关
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = Handle(token);
        let mut len = 0u32;
        // SAFETY: 先问要多大（这一次照例失败）
        unsafe { GetTokenInformation(token.0, TokenUser, null_mut(), 0, &mut len) };
        let mut buf = vec![0usize; (len as usize).div_ceil(size_of::<usize>()).max(1)];
        let size = (buf.len() * size_of::<usize>()) as u32;
        // SAFETY: buf 有 size 字节
        let ok = unsafe {
            GetTokenInformation(token.0, TokenUser, buf.as_mut_ptr().cast(), size, &mut len)
        };
        match ok == 0 {
            true => Err(io::Error::last_os_error()),
            false => Ok(Sid { buf }),
        }
    }

    fn psid(&self) -> PSID {
        // SAFETY: buf 里是 GetTokenInformation 写的 TOKEN_USER
        unsafe { (*self.buf.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }

    /// 写成 `S-1-5-21-…`。
    fn text(&self) -> io::Result<String> {
        let mut text: *mut u16 = null_mut();
        // SAFETY: psid 指向有效的 SID；拿到的字符串下面 LocalFree
        if unsafe { ConvertSidToStringSidW(self.psid(), &mut text) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: text 是以 0 结尾的宽字符串，读完还回去
        unsafe {
            let len = (0..).take_while(|&i| *text.add(i) != 0).count();
            let result = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
            LocalFree(text.cast());
            Ok(result)
        }
    }
}

/// 只给本人的安全描述符：所有者是本人，只有本人能连、能建实例。
struct Security(PSECURITY_DESCRIPTOR);

// SAFETY: 建好以后只读
unsafe impl Send for Security {}
// SAFETY: 同上
unsafe impl Sync for Security {}

impl Security {
    fn own(sid: &Sid) -> io::Result<Security> {
        let sid = sid.text()?;
        let sddl = wide(&format!("O:{sid}D:P(A;;GA;;;{sid})"));
        let mut sd: PSECURITY_DESCRIPTOR = null_mut();
        // SAFETY: 字符串以 0 结尾；拿到的内存由 Drop 还回去
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                null_mut(),
            )
        };
        match ok == 0 {
            true => Err(io::Error::last_os_error()),
            false => Ok(Security(sd)),
        }
    }
}

impl Drop for Security {
    fn drop(&mut self) {
        // SAFETY: 是 ConvertStringSecurityDescriptorToSecurityDescriptorW 分配的
        unsafe { LocalFree(self.0) };
    }
}

/// 管道的所有者是不是 `sid`。
fn owned_by(handle: HANDLE, sid: &Sid) -> bool {
    let mut owner: PSID = null_mut();
    let mut sd: PSECURITY_DESCRIPTOR = null_mut();
    // SAFETY: 句柄有效；拿到的安全描述符下面还回去，owner 指在它里面
    let err = unsafe {
        GetSecurityInfo(
            handle,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut sd,
        )
    };
    if err != 0 {
        return false;
    }
    // SAFETY: owner 在 sd 里，sd 还没还
    let same = !owner.is_null() && unsafe { EqualSid(owner, sid.psid()) } != 0;
    // SAFETY: GetSecurityInfo 分配的
    unsafe { LocalFree(sd) };
    same
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// 等多久，毫秒（至少 1：0 是不等；INFINITE 留给一直等）。
fn millis(wait: Duration) -> u32 {
    wait.as_millis().clamp(1, u128::from(INFINITE - 1)) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique(tag: &str) -> String {
        format!(r"\\.\pipe\kuaid-test-{tag}-{}", std::process::id())
    }

    #[test]
    fn 名字跟着目录_大小写和斜杠不算() {
        let a = name(Path::new(r"C:\Users\a\.kuai")).unwrap();
        assert_eq!(a, name(Path::new("c:/users/A/.kuai")).unwrap());
        assert_ne!(a, name(Path::new(r"C:\Users\b\.kuai")).unwrap());
        assert!(a.starts_with(r"\\.\pipe\kuaid-"), "{a}");
    }

    #[test]
    fn 一读一写同时进行_关掉以后读到结尾() {
        let name = unique("duplex");
        let mut listener = Listener::bind(&name).unwrap();
        let server = std::thread::spawn(move || {
            let mut pipe = listener.accept().unwrap();
            let mut writer = pipe.try_clone().unwrap();
            // 读的线程一直卡在读上，写照样出得去
            let echo = std::thread::spawn(move || {
                for n in 0..100u32 {
                    writer.write_all(&n.to_le_bytes()).unwrap();
                    std::thread::sleep(Duration::from_millis(1));
                }
            });
            let mut got = Vec::new();
            pipe.read_to_end(&mut got).unwrap();
            echo.join().unwrap();
            got
        });
        let mut client = connect(&name, Duration::from_secs(5)).unwrap();
        let mut reader = client.try_clone().unwrap();
        let mut seen = vec![0u8; 400];
        // 客户端也是：读和写同时
        let read = std::thread::spawn(move || {
            reader.read_exact(&mut seen).unwrap();
            seen
        });
        client.write_all(b"hello").unwrap();
        let seen = read.join().unwrap();
        assert_eq!(&seen[396..], &99u32.to_le_bytes());
        drop(client);
        assert_eq!(
            server.join().unwrap(),
            b"hello",
            "客户端关了，服务端读到结尾"
        );
    }

    #[test]
    fn 读超时_关掉时卡着的读马上回来() {
        let name = unique("timeout");
        let mut listener = Listener::bind(&name).unwrap();
        let server = std::thread::spawn(move || listener.accept().unwrap());
        let client = connect(&name, Duration::from_secs(5)).unwrap();
        let _server = server.join().unwrap();
        let mut reader = client.try_clone().unwrap();
        reader
            .set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        let err = reader.read(&mut [0u8; 8]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        reader.set_read_timeout(None).unwrap();
        let blocked = std::thread::spawn(move || reader.read(&mut [0u8; 8]).unwrap());
        std::thread::sleep(Duration::from_millis(100));
        client.shutdown(std::net::Shutdown::Both).unwrap();
        assert_eq!(blocked.join().unwrap(), 0);
    }

    #[test]
    fn 没有这个管道是_not_found_连着一个时第二个也连得上() {
        let err = connect(&unique("missing"), Duration::from_millis(100)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        // accept 交出连上的那个之前先建好了下一个
        let name = unique("second");
        let mut listener = Listener::bind(&name).unwrap();
        let first = std::thread::spawn({
            let name = name.clone();
            move || connect(&name, Duration::from_secs(5)).unwrap()
        });
        let _a = listener.accept().unwrap();
        let _first = first.join().unwrap();
        let second = std::thread::spawn({
            let name = name.clone();
            move || connect(&name, Duration::from_secs(5)).is_ok()
        });
        let _b = listener.accept().unwrap();
        assert!(second.join().unwrap());
    }
}
