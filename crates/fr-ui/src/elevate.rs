//! 以管理员身份运行一个程序（弹 UAC），等它结束。本机的常驻进程没提权，要管理员才办得了的交给它：
//! 保存 Windows 密码时注册开机触发器、添加手机时写 `administrators_authorized_keys`（见 kuaid 的
//! `logon`）。由 Kuai 来弹，UAC 才出现在最前面。

/// 运行 `program args`，等它结束；在 UAC 里点了取消是 false。在后台线程上调用：UAC 等人点。
pub fn run(program: &str, args: &[String]) -> anyhow::Result<bool> {
    imp::run(program, args)
}

/// `conn` 那台要以管理员身份写公钥（它是本机，常驻进程没提权）：弹 UAC 照办，等它办完。在 UAC 里取消了是错误。
pub async fn run_for(
    conn: &fr_channel::Connection,
    elevate: fr_core::protocol::Elevate,
) -> anyhow::Result<()> {
    let token = elevate.token.clone();
    let (tx, rx) = futures::channel::oneshot::channel();
    // UAC 等人点：在自己的线程上
    let spawned = std::thread::Builder::new()
        .name("kuai-uac".into())
        .spawn(move || {
            let _ = tx.send(run(&elevate.program, &elevate.args));
        });
    let ran = match spawned {
        Ok(_) => rx.await.unwrap_or(Ok(false)),
        Err(err) => Err(err.into()),
    };
    match ran {
        Ok(true) => conn.pair_wait(&token, false).await,
        other => {
            let _ = conn.pair_wait(&token, true).await;
            other?;
            anyhow::bail!("{}", fr_core::i18n::tr("已取消"))
        }
    }
}

#[cfg(windows)]
mod imp {
    use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED};
    use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};
    use windows::Win32::UI::Shell::{
        SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    use windows::core::{HSTRING, PCWSTR};

    pub(crate) fn run(program: &str, args: &[String]) -> anyhow::Result<bool> {
        let line: Vec<String> = args
            .iter()
            .map(|arg| crate::redirect_guard::quote(arg))
            .collect();
        let (verb, file, params) = (
            HSTRING::from("runas"),
            HSTRING::from(program),
            HSTRING::from(line.join(" ")),
        );
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
            lpVerb: PCWSTR(verb.as_ptr()),
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: PCWSTR(params.as_ptr()),
            // 它不用窗口
            nShow: SW_HIDE.0,
            ..Default::default()
        };
        // SAFETY: 各个字符串以 0 结尾，调用期间活着
        if let Err(err) = unsafe { ShellExecuteExW(&mut info) } {
            if err.code() == ERROR_CANCELLED.to_hresult() {
                return Ok(false);
            }
            return Err(err.into());
        }
        if !info.hProcess.is_invalid() {
            // SAFETY: 拿到的进程句柄，等完关掉
            unsafe {
                WaitForSingleObject(info.hProcess, INFINITE);
                let _ = CloseHandle(info.hProcess);
            }
        }
        Ok(true)
    }
}

#[cfg(not(windows))]
mod imp {
    pub(crate) fn run(_program: &str, _args: &[String]) -> anyhow::Result<bool> {
        anyhow::bail!("{}", fr_core::i18n::tr("仅 Windows 主机可用"))
    }
}
