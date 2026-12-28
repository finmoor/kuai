//! TCP 连接读、写分给两个线程时各拿一份。

use std::io::{Read, Result, Write};
use std::net::TcpStream;
use std::ops::Deref;
use std::sync::Arc;

/// 几处共用的一条连接：`clone` 出来的都是同一个句柄，最后一份丢掉时才关。
///
/// 不用 [`TcpStream::try_clone`]：Windows 上克隆出来的那个句柄能让子进程继承，开着它的时候起的子进程（插件、AI
/// 程序）各拿着一份，这边关了，对方也收不到断开——浏览器以为空闲的连接还能用，从它发的下一个请求就一直等着。克隆完再
/// 改成不能继承也不行：别的线程正好在这中间起子进程，照样带走。
#[derive(Clone, Debug)]
pub struct Socket(Arc<TcpStream>);

impl From<TcpStream> for Socket {
    fn from(stream: TcpStream) -> Socket {
        Socket(Arc::new(stream))
    }
}

impl Deref for Socket {
    type Target = TcpStream;

    fn deref(&self) -> &TcpStream {
        &self.0
    }
}

impl Read for Socket {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        (&*self.0).read(buf)
    }
}

impl Write for Socket {
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        (&*self.0).write(buf)
    }

    fn flush(&mut self) -> Result<()> {
        (&*self.0).flush()
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::net::TcpListener;
    use std::os::windows::process::CommandExt as _;
    use std::process::{Command, Stdio};
    use std::time::Duration;

    use super::*;

    /// 开着一条连接（分成两份）的时候起一个子进程，这边两份都关了，对方收不收得到断开。
    fn hears_end<T>(split: fn(TcpStream) -> (T, T)) -> bool {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let halves = split(listener.accept().unwrap().0);
        // 等着读标准输入，不会自己退出
        let mut child = Command::new("findstr")
            .arg("x")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .creation_flags(0x0800_0000)
            .spawn()
            .unwrap();
        drop(halves);
        near.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let read = near.read(&mut [0; 8]);
        assert!(child.try_wait().unwrap().is_none(), "子进程先退出了");
        child.kill().unwrap();
        child.wait().unwrap();
        matches!(read, Ok(0))
    }

    #[test]
    fn 分成两份的连接_起了子进程也断得开() {
        assert!(hears_end(|stream| {
            let one = Socket::from(stream);
            (one.clone(), one)
        }));
        // 标准库克隆的收不到。哪天收得到了，就不用自己来了
        assert!(!hears_end(|stream| (stream.try_clone().unwrap(), stream)));
    }
}
