//! 链路底下的那一段：三根管子，和它本身（结束、等它退出用）。本机起的 ssh 是一种；经另一台主机
//! 转接的是另一种（见 [`super::link`]）。

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context as _, Result, anyhow};
use fr_core::exec::{Killer, Tree};
use fr_core::i18n::tr;
use fr_core::socket::Socket;
use fr_core::ssh;
use fr_core::tf;

pub struct Pipes {
    pub stdin: Box<dyn Write + Send>,
    pub stdout: Box<dyn Read + Send>,
    pub stderr: Box<dyn Read + Send>,
    pub ctl: Arc<dyn Ctl>,
}

/// 管子后面的那个东西。
pub trait Ctl: Send + Sync {
    /// 结束它，连它启动的进程一起（经跳板机的 ssh 下面挂着转接的那几层）。
    fn kill(&self);
    /// 等它结束，返回退出码（被杀掉、转接断了为空）。
    fn wait(&self) -> Option<i32>;
}

/// 只拿来结束它（见 [`super::Abort::hold`]），等它结束的另有人。
impl Ctl for Killer {
    fn kill(&self) {
        Killer::kill(self);
    }

    fn wait(&self) -> Option<i32> {
        None
    }
}

struct Process {
    tree: Arc<Tree>,
    /// 这边结束的：Windows 上被结束的进程退出码是 1，像是主机上的命令自己退出的，不报
    killed: AtomicBool,
}

impl Ctl for Process {
    fn kill(&self) {
        self.killed.store(true, Ordering::Release);
        self.tree.killer().kill();
    }

    fn wait(&self) -> Option<i32> {
        let code = self.tree.wait().ok().and_then(|status| status.code());
        code.filter(|_| !self.killed.load(Ordering::Acquire))
    }
}

/// 起本机的进程（ssh，或者插件给的命令），接上它的标准输入输出。kuaid 没了，它读到标准输入的头，自己退出。
pub fn spawn(cmd: Command) -> Result<Pipes> {
    start(cmd, Tree::spawn)
}

/// 同 [`spawn`]，给不读标准输入的（只做转发的 ssh）：kuaid 没了由系统结束。
pub fn spawn_tied(cmd: Command) -> Result<Pipes> {
    start(cmd, Tree::spawn_tied)
}

type Start = fn(&mut Command) -> std::io::Result<(Arc<Tree>, fr_core::exec::Pipes)>;

fn start(mut cmd: Command, start: Start) -> Result<Pipes> {
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    ssh::no_window(&mut cmd);
    let name = (std::path::Path::new(cmd.get_program()).file_stem())
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    let missing = |err: &std::io::Error| err.kind() == std::io::ErrorKind::NotFound;
    let (tree, pipes) = start(&mut cmd).map_err(|err| match name == "ssh" {
        true if missing(&err) => anyhow!("{}", ssh::missing()),
        true => anyhow::Error::new(err).context(tr("无法启动 ssh")),
        false if missing(&err) => anyhow!("{}", tf!("未找到命令 {name}", name)),
        false => anyhow::Error::new(err).context(tf!("无法启动 {program}", program = name)),
    })?;
    let stdin = pipes.stdin.context(tr("无法获取 ssh 的标准输入"))?;
    let stdout = pipes.stdout.context(tr("无法获取 ssh 的标准输出"))?;
    let stderr = pipes.stderr.context(tr("无法获取 ssh 的标准错误"))?;
    Ok(Pipes {
        stdin: Box::new(stdin),
        stdout: Box::new(stdout),
        stderr: Box::new(stderr),
        ctl: Arc::new(Process {
            tree,
            killed: AtomicBool::new(false),
        }),
    })
}

/// 一条 TCP 连接当作管子（`net.open`）：标准输入写过去，丢掉时只关写的那一半；标准输出是收到的；
/// 没有标准错误。
///
/// 几处共用一个套接字（[`Socket`]），不 `try_clone`：除了子进程会带走，Windows 上刚连上就克隆的那份有时还记着「没连上」，以后关写的
/// 那一半总是失败，那头等不到头。
pub fn tcp(stream: std::net::TcpStream) -> Pipes {
    let _ = stream.set_nodelay(true);
    let stream = Socket::from(stream);
    Pipes {
        stdin: Box::new(TcpIn(stream.clone())),
        stdout: Box::new(stream.clone()),
        stderr: Box::new(std::io::empty()),
        ctl: Arc::new(TcpCtl {
            stream,
            killed: AtomicBool::new(false),
        }),
    }
}

struct TcpIn(Socket);

impl Write for TcpIn {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

impl Drop for TcpIn {
    fn drop(&mut self) {
        let _ = self.0.shutdown(std::net::Shutdown::Write);
    }
}

struct TcpCtl {
    stream: Socket,
    killed: AtomicBool,
}

impl Ctl for TcpCtl {
    fn kill(&self) {
        self.killed.store(true, Ordering::Release);
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }

    /// 调用的一方读到头了才等：那时已经结束。正常关掉的算 0
    fn wait(&self) -> Option<i32> {
        (!self.killed.load(Ordering::Acquire)).then_some(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tcp_不写了那头读得到头() {
        use std::net::TcpStream;
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let wait = std::time::Duration::from_secs(5);
        for round in 0..300 {
            let pipes = tcp(TcpStream::connect_timeout(&address, wait).unwrap());
            let (mut far, _) = listener.accept().unwrap();
            far.set_read_timeout(Some(wait)).unwrap();
            let Pipes {
                mut stdin, stdout, ..
            } = pipes;
            stdin.write_all(b"hi").unwrap();
            drop(stdin);
            let mut got = String::new();
            let read = far.read_to_string(&mut got);
            assert!(read.is_ok() && got == "hi", "第 {round} 次：{read:?} {got}");
            drop(stdout);
        }
    }

    /// 执行 shell 的一句命令。
    fn shell(line: &str) -> Command {
        #[cfg(windows)]
        let cmd = {
            let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
            let mut cmd = Command::new(format!(r"{root}\System32\cmd.exe"));
            cmd.args(["/d", "/c", line]);
            cmd
        };
        #[cfg(not(windows))]
        let cmd = {
            let mut cmd = Command::new("/bin/sh");
            cmd.args(["-c", line]);
            cmd
        };
        cmd
    }

    #[test]
    fn 自己退出的报退出码_这边结束的不报() {
        let exited = spawn(shell("exit 3")).unwrap();
        assert_eq!(exited.ctl.wait(), Some(3));
        // 被结束的不能当作主机上的命令自己退出（Windows 上它的退出码是 1）：不然连接时会当成
        // 「主机跑不了这种写法」，换一种写法再连
        #[cfg(windows)]
        let long = "ping -n 30 127.0.0.1 >nul";
        #[cfg(not(windows))]
        let long = "sleep 30";
        let killed = spawn(shell(long)).unwrap();
        killed.ctl.kill();
        assert_eq!(killed.ctl.wait(), None);
    }
}
