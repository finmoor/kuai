//! 核对运行 kuaid 的这个账号的密码（网页登录用）。交给系统核对，kuaid 不存、不比对散列。
//!
//! - Linux：在伪终端里运行 `su -c true <账号>`，把密码交给它问的那一句。走的是系统的 PAM，和 ssh、
//!   登录用同一套（kuaid 只能链纯 Rust 的库，链不了 libpam）。以 root 运行时 su 不问密码，所以先
//!   降成 nobody 再运行。
//! - Windows：`LogonUserW`（网络登录），和 sshd 核对密码走的是同一处。
//!
//! 账号没设密码、被锁着的，怎么输都不对：这种主机用登录码（见 [`super::auth`]）。

use anyhow::Result;

/// 密码对不对。核对不了（没有 su、系统不让核对）是 Err。
pub fn verify(password: &str) -> Result<bool> {
    // 空密码不送去核对：有的系统把「空密码的账号」当登录成功
    if password.is_empty() || password.contains(['\n', '\r', '\0']) {
        return Ok(false);
    }
    imp::verify(password)
}

#[cfg(unix)]
mod imp {
    use std::ffi::CStr;
    use std::fs::OpenOptions;
    use std::io::{Read as _, Write as _};
    use std::os::fd::AsRawFd as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    use std::os::unix::process::CommandExt as _;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use anyhow::{Context as _, Result, bail};
    use fr_core::i18n::tr;

    /// su 问密码最多等这么久
    const PROMPT_WAIT: Duration = Duration::from_secs(5);
    /// 交了密码以后最多等这么久（输错时 PAM 会故意拖两三秒）
    const VERDICT_WAIT: Duration = Duration::from_secs(20);

    pub fn verify(password: &str) -> Result<bool> {
        let user = crate::pair::user_name();
        if user.is_empty() {
            bail!(tr("无法确定当前账号"));
        }
        let master = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
            .open("/dev/ptmx")
            .context(tr("伪终端不可用"))?;
        let fd = master.as_raw_fd();
        let mut name = [0 as libc::c_char; 128];
        // SAFETY: fd 是刚打开的伪终端主端；name 的长度如实给了
        let ready = unsafe {
            libc::grantpt(fd) == 0
                && libc::unlockpt(fd) == 0
                && libc::ptsname_r(fd, name.as_mut_ptr(), name.len()) == 0
        };
        if !ready {
            return Err(std::io::Error::last_os_error()).context(tr("伪终端不可用"));
        }
        // SAFETY: ptsname_r 成功后 name 里是以 0 结尾的字符串
        let slave_path = unsafe { CStr::from_ptr(name.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        let slave = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOCTTY)
            .open(&slave_path)
            .context(tr("伪终端不可用"))?;

        // root 运行 su 不问密码：降成 nobody 再运行，由它问 root 的密码
        // SAFETY: 只读当前进程的有效用户
        let drop_to = (unsafe { libc::geteuid() } == 0).then(nobody);
        let mut cmd = Command::new("su");
        cmd.args(["-c", "true", &user])
            // 提示和报错都用英文，不随系统语言变（只用来认有没有问）
            .env("LC_ALL", "C")
            .current_dir("/")
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave));
        // SAFETY: 闭包在 fork 之后、exec 之前的子进程里跑，只做系统调用
        unsafe {
            cmd.pre_exec(move || {
                // 自己一个会话，伪终端当控制终端：su 从控制终端读密码
                if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if let Some((uid, gid)) = drop_to
                    && (libc::setgroups(0, std::ptr::null()) != 0
                        || libc::setgid(gid) != 0
                        || libc::setuid(uid) != 0)
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cmd.spawn().context(tr("无法运行 su"))?;
        let mut master = master;
        let started = Instant::now();
        let mut asked: Option<Instant> = None;
        let mut seen = Vec::new();
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            let mut chunk = [0u8; 256];
            match master.read(&mut chunk) {
                Ok(got) => seen.extend_from_slice(&chunk[..got]),
                // 还没有输出，或者 su 已经关了它那一头
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
            // 问了（「Password:」）就交密码，只交一次
            if asked.is_none() && seen.contains(&b':') {
                master.write_all(format!("{password}\n").as_bytes())?;
                asked = Some(Instant::now());
            }
            let late = match asked {
                Some(at) => at.elapsed() > VERDICT_WAIT,
                None => started.elapsed() > PROMPT_WAIT,
            };
            if late {
                let _ = child.kill();
                let _ = child.wait();
                bail!(tr("核对密码超时"));
            }
        };
        // 没问密码就放行的（系统配置成免密码）不算核对过
        if asked.is_none() {
            let said = String::from_utf8_lossy(&seen);
            bail!(
                "{}{}",
                tr("系统未核对密码"),
                match said.trim() {
                    "" => String::new(),
                    said => format!("：{said}"),
                }
            );
        }
        Ok(status.success())
    }

    /// nobody 的用户和组（没有这个账号用 65534）。
    fn nobody() -> (libc::uid_t, libc::gid_t) {
        // SAFETY: getpwnam 返回的指针在下一次调用前有效，这里马上读出来
        unsafe {
            let pw = libc::getpwnam(c"nobody".as_ptr());
            match pw.is_null() {
                true => (65534, 65534),
                false => ((*pw).pw_uid, (*pw).pw_gid),
            }
        }
    }
}

#[cfg(windows)]
mod imp {
    use anyhow::{Context as _, Result};
    use fr_core::i18n::tr;
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE};
    use windows_sys::Win32::Security::{
        LOGON32_LOGON_NETWORK, LOGON32_PROVIDER_DEFAULT, LogonUserW,
    };

    /// 账号或密码不对
    const ERROR_LOGON_FAILURE: u32 = 1326;
    /// 账号有限制（空密码不许网络登录、限了登录时间等）
    const ERROR_ACCOUNT_RESTRICTION: u32 = 1327;
    /// 密码过期了、下次登录要改：密码是对的
    const ERROR_PASSWORD_EXPIRED: u32 = 1330;
    const ERROR_PASSWORD_MUST_CHANGE: u32 = 1907;

    pub fn verify(password: &str) -> Result<bool> {
        let account = crate::pipe::account_name().context(tr("无法确定当前账号"))?;
        let (domain, user) = match account.split_once('\\') {
            Some((domain, user)) => (domain.to_string(), user.to_string()),
            None => (".".to_string(), account),
        };
        let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let (user, domain, mut secret) = (wide(&user), wide(&domain), wide(password));
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: 三个字符串都以 0 结尾；token 成功时由这里关
        let ok = unsafe {
            LogonUserW(
                user.as_ptr(),
                domain.as_ptr(),
                secret.as_ptr(),
                LOGON32_LOGON_NETWORK,
                LOGON32_PROVIDER_DEFAULT,
                &mut token,
            )
        };
        // SAFETY: 紧跟着失败的调用读它的错误码
        let err = unsafe { GetLastError() };
        secret.fill(0);
        if ok != 0 {
            // SAFETY: LogonUserW 成功给的句柄
            unsafe { CloseHandle(token) };
            return Ok(true);
        }
        match err {
            ERROR_PASSWORD_EXPIRED | ERROR_PASSWORD_MUST_CHANGE => Ok(true),
            ERROR_LOGON_FAILURE | ERROR_ACCOUNT_RESTRICTION => Ok(false),
            err => Err(std::io::Error::from_raw_os_error(err as i32)).context(tr("无法核对密码")),
        }
    }
}
