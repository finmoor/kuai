//! 本机终端：原始模式（接入终端时按键原样送过去）、不回显的输入（密码）、窗口大小。

use std::io::{BufRead as _, Write as _};

use anyhow::Result;

/// 终端的列数、行数；不在终端里是 None。
pub fn size() -> Option<(u16, u16)> {
    imp::size()
}

/// 问一句、不回显地读一行（密码、口令）。
pub fn secret(prompt: &str) -> Result<String> {
    let mut err = std::io::stderr().lock();
    write!(err, "{prompt}")?;
    err.flush()?;
    drop(err);
    let line = {
        let _quiet = imp::NoEcho::new();
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line)?;
        line
    };
    eprintln!();
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

/// 问一句、读一行（回显）。
pub fn line(prompt: &str) -> Result<String> {
    let mut err = std::io::stderr().lock();
    write!(err, "{prompt}")?;
    err.flush()?;
    drop(err);
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

/// 原始模式：按键不经行编辑、不回显，Ctrl+C 也当成字送过去。丢掉时还原。
pub struct Raw(#[allow(dead_code)] imp::Raw);

pub fn raw() -> Result<Raw> {
    Ok(Raw(imp::Raw::new()?))
}

/// 读按键（原始模式下）：读到的字节放进 `buf`，0 是输入关了。
pub fn read_keys(buf: &mut [u8]) -> std::io::Result<usize> {
    imp::read_keys(buf)
}

#[cfg(unix)]
mod imp {
    use anyhow::{Result, bail};

    pub fn size() -> Option<(u16, u16)> {
        for fd in [1, 2, 0] {
            // SAFETY: winsize 全零是合法初值；ioctl 只往里写
            unsafe {
                let mut ws: libc::winsize = std::mem::zeroed();
                if libc::ioctl(fd, libc::TIOCGWINSZ, &mut ws) == 0 && ws.ws_col > 0 {
                    return Some((ws.ws_col, ws.ws_row));
                }
            }
        }
        None
    }

    fn get(fd: i32) -> Option<libc::termios> {
        // SAFETY: termios 全零是合法初值；tcgetattr 只往里写
        unsafe {
            let mut term: libc::termios = std::mem::zeroed();
            (libc::tcgetattr(fd, &mut term) == 0).then_some(term)
        }
    }

    fn set(fd: i32, term: &libc::termios) {
        // SAFETY: term 是 tcgetattr 读出来再改的
        unsafe {
            libc::tcsetattr(fd, libc::TCSANOW, term);
        }
    }

    pub struct NoEcho(Option<libc::termios>);

    impl NoEcho {
        pub fn new() -> NoEcho {
            let saved = get(0);
            if let Some(mut term) = saved {
                term.c_lflag &= !libc::ECHO;
                term.c_lflag |= libc::ICANON;
                set(0, &term);
            }
            NoEcho(saved)
        }
    }

    impl Drop for NoEcho {
        fn drop(&mut self) {
            if let Some(term) = &self.0 {
                set(0, term);
            }
        }
    }

    pub struct Raw(libc::termios);

    impl Raw {
        pub fn new() -> Result<Raw> {
            let Some(saved) = get(0) else {
                bail!(std::io::Error::last_os_error());
            };
            let mut term = saved;
            // SAFETY: term 是 tcgetattr 读出来的
            unsafe { libc::cfmakeraw(&mut term) };
            set(0, &term);
            Ok(Raw(saved))
        }
    }

    impl Drop for Raw {
        fn drop(&mut self) {
            set(0, &self.0);
        }
    }

    pub fn read_keys(buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            // SAFETY: 读进 buf，长度是它的长度
            let n = unsafe { libc::read(0, buf.as_mut_ptr().cast(), buf.len()) };
            if n >= 0 {
                return Ok(n as usize);
            }
            let err = std::io::Error::last_os_error();
            if err.kind() != std::io::ErrorKind::Interrupted {
                return Err(err);
            }
        }
    }
}

#[cfg(windows)]
mod imp {
    use anyhow::{Result, bail};
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Console::{
        CONSOLE_SCREEN_BUFFER_INFO, DISABLE_NEWLINE_AUTO_RETURN, ENABLE_ECHO_INPUT,
        ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT, ENABLE_VIRTUAL_TERMINAL_INPUT,
        ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleCP, GetConsoleMode, GetConsoleOutputCP,
        GetConsoleScreenBufferInfo, GetStdHandle, ReadConsoleW, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
        STD_OUTPUT_HANDLE, SetConsoleCP, SetConsoleMode, SetConsoleOutputCP,
    };

    fn handle(which: u32) -> HANDLE {
        // SAFETY: 只取句柄
        unsafe { GetStdHandle(which) }
    }

    fn mode(handle: HANDLE) -> Option<u32> {
        let mut mode = 0;
        // SAFETY: mode 是本地变量
        (unsafe { GetConsoleMode(handle, &mut mode) } != 0).then_some(mode)
    }

    fn set(handle: HANDLE, mode: u32) {
        // SAFETY: handle 是控制台句柄
        unsafe {
            SetConsoleMode(handle, mode);
        }
    }

    pub fn size() -> Option<(u16, u16)> {
        for which in [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            // SAFETY: 全零是合法初值；只往里写
            unsafe {
                let mut info: CONSOLE_SCREEN_BUFFER_INFO = std::mem::zeroed();
                if GetConsoleScreenBufferInfo(handle(which), &mut info) != 0 {
                    let window = info.srWindow;
                    let cols = (window.Right - window.Left + 1).max(1) as u16;
                    let rows = (window.Bottom - window.Top + 1).max(1) as u16;
                    return Some((cols, rows));
                }
            }
        }
        None
    }

    pub struct NoEcho(Option<u32>);

    impl NoEcho {
        pub fn new() -> NoEcho {
            let input = handle(STD_INPUT_HANDLE);
            let saved = mode(input);
            if let Some(mode) = saved {
                set(input, (mode & !ENABLE_ECHO_INPUT) | ENABLE_LINE_INPUT);
            }
            NoEcho(saved)
        }
    }

    impl Drop for NoEcho {
        fn drop(&mut self) {
            if let Some(mode) = self.0 {
                set(handle(STD_INPUT_HANDLE), mode);
            }
        }
    }

    pub struct Raw {
        input: u32,
        output: Option<u32>,
        code_pages: (u32, u32),
    }

    impl Raw {
        pub fn new() -> Result<Raw> {
            let Some(input) = mode(handle(STD_INPUT_HANDLE)) else {
                bail!(std::io::Error::last_os_error());
            };
            let output = mode(handle(STD_OUTPUT_HANDLE));
            // SAFETY: 只读设置
            let code_pages = unsafe { (GetConsoleCP(), GetConsoleOutputCP()) };
            let raw = (input & !(ENABLE_ECHO_INPUT | ENABLE_LINE_INPUT | ENABLE_PROCESSED_INPUT))
                | ENABLE_VIRTUAL_TERMINAL_INPUT;
            set(handle(STD_INPUT_HANDLE), raw);
            if let Some(output) = output {
                set(
                    handle(STD_OUTPUT_HANDLE),
                    output | ENABLE_VIRTUAL_TERMINAL_PROCESSING | DISABLE_NEWLINE_AUTO_RETURN,
                );
            }
            // SAFETY: 只改这个控制台的代码页，丢掉时改回
            unsafe {
                SetConsoleCP(65001);
                SetConsoleOutputCP(65001);
            }
            Ok(Raw {
                input,
                output,
                code_pages,
            })
        }
    }

    impl Drop for Raw {
        fn drop(&mut self) {
            set(handle(STD_INPUT_HANDLE), self.input);
            if let Some(output) = self.output {
                set(handle(STD_OUTPUT_HANDLE), output);
            }
            // SAFETY: 改回原来的代码页
            unsafe {
                SetConsoleCP(self.code_pages.0);
                SetConsoleOutputCP(self.code_pages.1);
            }
        }
    }

    /// 用 ReadConsoleW 读：标准库的读法把末尾的 Ctrl+Z 当成输入结束，这里要原样送过去。
    pub fn read_keys(buf: &mut [u8]) -> std::io::Result<usize> {
        let mut wide = [0u16; 512];
        let mut read = 0u32;
        // SAFETY: 读进本地的缓冲区，长度是它的长度
        let ok = unsafe {
            ReadConsoleW(
                handle(STD_INPUT_HANDLE),
                wide.as_mut_ptr().cast(),
                wide.len() as u32,
                &mut read,
                std::ptr::null(),
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let text = String::from_utf16_lossy(&wide[..read as usize]);
        let bytes = text.as_bytes();
        let n = bytes.len().min(buf.len());
        buf[..n].copy_from_slice(&bytes[..n]);
        Ok(n)
    }
}
