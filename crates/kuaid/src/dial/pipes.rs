//! 链路底下的那一段：三根管子，和它本身（结束、等它退出用）。本机起的 ssh 是一种；经另一台主机
//! 转接的是另一种（见 [`super::link`]）。

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context as _, Result, anyhow};
use fr_core::exec::Tree;
use fr_core::i18n::tr;
use fr_core::ssh;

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

/// 起本机的进程（ssh），接上它的标准输入输出。
pub fn spawn(mut cmd: Command) -> Result<Pipes> {
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    ssh::no_window(&mut cmd);
    let (tree, pipes) = Tree::spawn(&mut cmd).map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound => anyhow!("{}", ssh::missing()),
        _ => anyhow::Error::new(err).context(tr("无法启动 ssh")),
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

#[cfg(test)]
mod tests {
    use super::*;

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
