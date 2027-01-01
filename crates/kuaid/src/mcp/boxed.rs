//! 运行环境里的会话怎么用要经 Kuai 的服务（有密钥的、插件带来的、项目记忆）：里面连不上常驻进程，给这次启动单独听一个
//! 套接字 `launch/<编号>/kuai.sock`，和 `kuai` 自己一起随启动的目录只读带进去。经它来的只认这一张凭条、只答 MCP
//! 那几样（[`crate::conn::serve_boxed`]）。
//!
//! 只有 Linux、macOS 上有，`kuai` 还要是静态编译的：里面的系统不一定有它要的库。

use std::path::Path;
use std::sync::Weak;

use crate::conn::Shared;

/// 套接字、`kuai` 在启动的目录里叫什么
pub const SOCK: &str = "kuai.sock";
pub const KUAI: &str = "kuai";

/// 现在跑着的这个带进去能不能用。开发版不看：测试里的「运行环境」就是这台主机。
const PORTABLE: bool = cfg!(any(target_env = "musl", debug_assertions));

/// 把 `kuai` 放进启动的目录 `dir`。
pub fn place(dir: &Path) -> std::io::Result<()> {
    if !PORTABLE || !cfg!(unix) {
        return Err(std::io::ErrorKind::Unsupported.into());
    }
    let (from, to) = (crate::exe()?, dir.join(KUAI));
    let _ = std::fs::remove_file(&to);
    // 不在同一个盘
    std::fs::hard_link(&from, &to).or_else(|_| std::fs::copy(&from, &to).map(drop))
}

/// 听着 `dir` 里的套接字，到这个目录收拾掉为止。
#[cfg(unix)]
pub fn listen(shared: Weak<Shared>, dir: &Path, ticket: String) -> std::io::Result<()> {
    use std::os::fd::AsRawFd as _;
    use std::os::unix::net::UnixListener;

    /// 隔多久看一眼还要不要
    const LOOK: i32 = 5000;

    let sock = dir.join(SOCK);
    // 上一个常驻进程留下的
    let _ = std::fs::remove_file(&sock);
    let listener = UnixListener::bind(&sock)?;
    listener.set_nonblocking(true)?;
    std::thread::Builder::new()
        .name("kuaid-boxed".into())
        .spawn(move || {
            while sock.exists() {
                let mut poll = libc::pollfd {
                    fd: listener.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                // SAFETY: 一个有效的 pollfd
                unsafe { libc::poll(&mut poll, 1, LOOK) };
                let Some(shared) = shared.upgrade() else {
                    return;
                };
                let Ok((stream, _)) = listener.accept() else {
                    continue;
                };
                let _ = stream.set_nonblocking(false);
                let ticket = ticket.clone();
                std::thread::spawn(move || {
                    let (Ok(reader), Ok(closer)) = (stream.try_clone(), stream.try_clone()) else {
                        return;
                    };
                    let hangup = move || drop(closer.shutdown(std::net::Shutdown::Both));
                    crate::conn::serve_boxed(&shared, reader, stream, hangup, ticket);
                });
            }
        })?;
    Ok(())
}

#[cfg(not(unix))]
pub fn listen(_: Weak<Shared>, _: &Path, _: String) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}
