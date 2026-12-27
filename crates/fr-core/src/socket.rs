//! TCP 连接读、写分给两个线程时各拿一份。

use std::net::TcpStream;

/// 同 [`TcpStream::try_clone`]，但不让以后起的子进程继承。
///
/// 标准库在 Windows 上克隆出来的是能继承的：开着它的时候起的子进程（插件、AI 程序）各拿着一份，这边关了，对方也收
/// 不到断开。浏览器以为空闲的连接还能用，从它发的下一个请求就一直等着。
pub fn twin(stream: &TcpStream) -> std::io::Result<TcpStream> {
    let twin = stream.try_clone()?;
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawSocket as _;
        use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
        // SAFETY: 连接在我们手里，句柄有效
        let done =
            unsafe { SetHandleInformation(twin.as_raw_socket() as _, HANDLE_FLAG_INHERIT, 0) };
        if done == 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(twin)
}

#[cfg(all(test, windows))]
mod tests {
    use std::io::Read as _;
    use std::net::TcpListener;
    use std::os::windows::process::CommandExt as _;
    use std::process::{Command, Stdio};
    use std::time::Duration;

    use super::*;

    /// 开着一条连接（分成两份）的时候起一个子进程，这边两份都关了，对方收不收得到断开。
    fn hears_end(split: fn(&TcpStream) -> std::io::Result<TcpStream>) -> bool {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let far = listener.accept().unwrap().0;
        let other = split(&far).unwrap();
        // 等着读标准输入，不会自己退出
        let mut child = Command::new("findstr")
            .arg("x")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .creation_flags(0x0800_0000)
            .spawn()
            .unwrap();
        drop((far, other));
        near.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let read = near.read(&mut [0; 8]);
        assert!(child.try_wait().unwrap().is_none(), "子进程先退出了");
        child.kill().unwrap();
        child.wait().unwrap();
        matches!(read, Ok(0))
    }

    #[test]
    fn 分成两份的连接_起了子进程也断得开() {
        assert!(hears_end(twin));
        // 标准库的收不到。哪天收得到了，就不用自己来了
        assert!(!hears_end(TcpStream::try_clone));
    }
}
