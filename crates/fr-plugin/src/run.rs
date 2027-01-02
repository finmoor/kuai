//! 起自己那家程序、和它一行一条 JSON 地说几句（问能选什么、问额度这类问完就结束的事）。
//!
//! 编进 kuaid 的实现照 kuaid 开终端那样起（登录 shell 的环境、预设命令前面设的变量）：kuaid 当插件
//! 进程时把自己的做法交进来（[`set_runner`]）。没交的（第三方插件、测试）直接起 `ctx.bin`。

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use fr_core::exec::{Killer, Pipes, Tree};
use serde_json::Value;

use crate::proto::Ctx;
use crate::rpc::RpcError;
use crate::serve::{Reply, cancelled};

/// 起程序：照 `ctx` 里的预设命令，后面接 `args`，标准输入输出都是管道。
pub struct Launch<'a> {
    pub ctx: &'a Ctx,
    pub args: &'a [String],
    /// 以它们开头的环境变量不传给程序
    pub drop_env: &'a [&'a str],
    /// 另外设上的
    pub env: &'a [(String, String)],
}

/// 宿主的做法。
#[derive(Clone, Copy)]
pub struct Runner {
    pub spawn: fn(&Launch) -> Result<(Arc<Tree>, Pipes), String>,
    /// 程序报错的字节 → 文字（中文 Windows 上不是 UTF-8）
    pub text: fn(&[u8]) -> String,
    /// 和程序无关的报错行（shell 自己打的），不给人看
    pub noise: fn(&str) -> bool,
}

static RUNNER: OnceLock<Runner> = OnceLock::new();

/// 宿主交进来它的做法（进程里只认第一次）。
pub fn set_runner(runner: Runner) {
    let _ = RUNNER.set(runner);
}

fn runner() -> Runner {
    RUNNER.get().copied().unwrap_or(Runner {
        spawn: plain,
        text: |bytes| String::from_utf8_lossy(bytes).into_owned(),
        noise: |_| false,
    })
}

/// 起程序（宿主的做法；传不过去的参数、起不来报原因）。
pub fn spawn(launch: &Launch) -> Result<(Arc<Tree>, Pipes), String> {
    (runner().spawn)(launch)
}

/// 没有宿主的做法时：照名字直接起。
fn plain(launch: &Launch) -> Result<(Arc<Tree>, Pipes), String> {
    let ctx = launch.ctx;
    let mut cmd = Command::new(&ctx.program);
    cmd.args(launch.args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (name, _) in std::env::vars() {
        if launch.drop_env.iter().any(|drop| name.starts_with(drop)) {
            cmd.env_remove(name);
        }
    }
    cmd.envs(ctx.env.iter()).envs(launch.env.iter().cloned());
    let cwd = match ctx.cwd.is_empty() {
        true => &ctx.home,
        false => &ctx.cwd,
    };
    if !cwd.is_empty() {
        cmd.current_dir(cwd);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        // CREATE_NO_WINDOW
        cmd.creation_flags(0x0800_0000);
    }
    Tree::spawn(&mut cmd).map_err(|err| err.to_string())
}

/// 跑完了的程序。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Output {
    /// 被结束的没有
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// 两路输出各最多留这么多字节
const OUTPUT_KEPT: usize = 64 << 20;
/// 它自己退了、留在后台的还占着输出：再等这么久
const DRAIN: Duration = Duration::from_secs(1);

/// 等起来的程序跑完：标准输入关掉，两路输出都读完。到 `limit` 没跑完、kuaid 不等了（[`cancelled`]）的，连它起
/// 的一起结束，报原因。
pub fn output((tree, pipes): (Arc<Tree>, Pipes), limit: Duration) -> Reply<Output> {
    drop(pipes.stdin);
    // 一路输出读完了发 None，程序退了发它的退出码
    let (tx, rx) = mpsc::channel::<Option<Option<i32>>>();
    let read = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        let (tx, kept) = (tx.clone(), Arc::new(Mutex::new(Vec::new())));
        let into = kept.clone();
        std::thread::spawn(move || {
            let mut chunk = [0u8; 16 << 10];
            let mut pipe = pipe;
            while let Some(pipe) = &mut pipe
                && let Ok(read @ 1..) = pipe.read(&mut chunk)
            {
                let mut into = into.lock().unwrap_or_else(|e| e.into_inner());
                let room = OUTPUT_KEPT.saturating_sub(into.len());
                into.extend_from_slice(&chunk[..read.min(room)]);
            }
            let _ = tx.send(None);
        });
        kept
    };
    let stdout = read(pipes.stdout.map(|pipe| Box::new(pipe) as _));
    let stderr = read(pipes.stderr.map(|pipe| Box::new(pipe) as _));
    let killer = tree.killer();
    std::thread::spawn(move || {
        let _ = tx.send(Some(tree.wait().ok().and_then(|status| status.code())));
    });
    let mut until = Instant::now() + limit;
    let (mut left, mut ended) = (3, None);
    while left > 0 {
        let wait = until.saturating_duration_since(Instant::now());
        match rx.recv_timeout(wait.min(LOOK)) {
            Ok(done) => {
                left -= 1;
                if done.is_some() {
                    ended = done;
                    until = until.min(Instant::now() + DRAIN);
                }
            }
            Err(_) if cancelled() => {
                killer.kill();
                return Err(RpcError::cancelled());
            }
            Err(_) if Instant::now() < until => {}
            Err(_) if ended.is_some() => break,
            Err(_) => {
                killer.kill();
                return Err(RpcError::timeout());
            }
        }
    }
    let text = |kept: Arc<Mutex<Vec<u8>>>| {
        (runner().text)(&kept.lock().unwrap_or_else(|e| e.into_inner()))
    };
    Ok(Output {
        code: ended.flatten(),
        stdout: text(stdout),
        stderr: text(stderr),
    })
}

/// 和起来的程序一行一条 JSON 地说话。丢掉时结束程序。
pub struct Lines {
    /// 写完了、关掉的是 None
    stdin: Option<ChildStdin>,
    incoming: mpsc::Receiver<Value>,
    stderr: Arc<Mutex<Vec<u8>>>,
    killer: Killer,
}

/// 答完了等它自己退出，最多这么久
const LEAVE: Duration = Duration::from_secs(10);
/// 等的时候隔这么久看一眼 kuaid 还等不等
const LOOK: Duration = Duration::from_millis(200);
/// 报错最多留这么多字节
const STDERR_KEPT: usize = 16 << 10;

impl Lines {
    pub fn start(launch: &Launch) -> Result<Lines, String> {
        let (tree, pipes) = spawn(launch)?;
        Lines::of(tree, pipes)
    }

    fn of(tree: Arc<Tree>, pipes: Pipes) -> Result<Lines, String> {
        let killer = tree.killer();
        let missing = |what: &str| format!("no {what}");
        let stdin = pipes.stdin.ok_or_else(|| missing("stdin"))?;
        let stdout = pipes.stdout.ok_or_else(|| missing("stdout"))?;
        let mut errors = pipes.stderr.ok_or_else(|| missing("stderr"))?;
        let (tx, incoming) = mpsc::channel();
        std::thread::spawn(move || {
            // 按字节读：程序也会往标准输出写不是 UTF-8 的警告，那样的行不是 JSON，略过
            let mut reader = BufReader::new(stdout);
            let mut bytes = Vec::new();
            loop {
                bytes.clear();
                match reader.read_until(b'\n', &mut bytes) {
                    Ok(0) | Err(_) => return,
                    Ok(_) => {}
                }
                if let Ok(value) = serde_json::from_slice::<Value>(&bytes)
                    && tx.send(value).is_err()
                {
                    return;
                }
            }
        });
        let stderr = Arc::new(Mutex::new(Vec::new()));
        let kept = stderr.clone();
        std::thread::spawn(move || {
            let mut chunk = [0u8; 4096];
            while let Ok(read) = errors.read(&mut chunk) {
                if read == 0 {
                    return;
                }
                let mut kept = kept.lock().unwrap_or_else(|e| e.into_inner());
                kept.extend_from_slice(&chunk[..read]);
                let extra = kept.len().saturating_sub(STDERR_KEPT);
                kept.drain(..extra);
            }
        });
        std::thread::spawn(move || {
            let _ = tree.wait();
        });
        Ok(Lines {
            stdin: Some(stdin),
            incoming,
            stderr,
            killer,
        })
    }

    pub fn write(&mut self, value: &Value) -> Result<(), String> {
        let stdin = self.stdin.as_mut().ok_or("no stdin")?;
        writeln!(stdin, "{value}")
            .and_then(|()| stdin.flush())
            .map_err(|err| err.to_string())
    }

    /// 要说的一次写完，关掉标准输入。另起线程写：它一时不读也不卡在这里。
    pub fn finish(&mut self, text: String) {
        if let Some(mut stdin) = self.stdin.take() {
            // 写不进去的是它先退出了：原因在它说的话里
            std::thread::spawn(move || stdin.write_all(text.as_bytes()));
        }
    }

    /// 等到 `pick` 认的那一行；到 `deadline` 没等到、程序退出了、kuaid 不等了（[`cancelled`]）是 None。
    pub fn wait(&self, deadline: Instant, mut pick: impl FnMut(&Value) -> bool) -> Option<Value> {
        while !cancelled() {
            let left = deadline.checked_duration_since(Instant::now())?;
            match self.incoming.recv_timeout(left.min(LOOK)) {
                Ok(value) if pick(&value) => return Some(value),
                Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        }
        None
    }

    /// 同 [`Self::wait`]，不定时限：又来了一行就接着等，连着 `still` 这么久一行都没有才不等。
    pub fn follow(&self, still: Duration, mut pick: impl FnMut(&Value) -> bool) -> Option<Value> {
        let mut heard = Instant::now();
        while !cancelled() {
            let left = still.checked_sub(heard.elapsed())?;
            match self.incoming.recv_timeout(left.min(LOOK)) {
                Ok(value) if pick(&value) => return Some(value),
                Ok(_) => heard = Instant::now(),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        }
        None
    }

    /// 答完了，它会自己退出：在后台等它收拾好（临时文件、数据库），等不到再结束它。
    pub fn leave(self) {
        self.leave_then(|| {});
    }

    /// 同上，它退出以后再做 `then`。
    pub fn leave_then(self, then: impl FnOnce() + Send + 'static) {
        std::thread::spawn(move || {
            let deadline = Instant::now() + LEAVE;
            while let Some(left) = deadline.checked_duration_since(Instant::now()) {
                if let Err(RecvTimeoutError::Disconnected) = self.incoming.recv_timeout(left) {
                    break;
                }
            }
            drop(self);
            then();
        });
    }

    /// 没等到回答时报什么：程序退出了的报它自己说的（没说是空的），还在跑的是超时。还在跑的说过什么多半是不相干
    /// 的警告，不能当成原因。
    pub fn silent(&self) -> RpcError {
        let gone = matches!(
            self.incoming.recv_timeout(LOOK),
            Err(RecvTimeoutError::Disconnected)
        );
        match gone {
            true => RpcError::other(self.complaint()),
            false => RpcError::new(RpcError::TIMEOUT, ""),
        }
    }

    /// 程序报错的最后几行（没回答时给人看）；没有是空的。
    pub fn complaint(&self) -> String {
        let all = self.errors();
        let from = all.rmatch_indices('\n').nth(2).map_or(0, |(at, _)| at + 1);
        all[from..].to_string()
    }

    /// 程序报的错，整段，去掉空行；没有是空的。
    pub fn errors(&self) -> String {
        // 程序刚退出时报错可能还没读完
        std::thread::sleep(Duration::from_millis(200));
        let runner = runner();
        let bytes = self
            .stderr
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let text = (runner.text)(&bytes);
        (text.lines())
            .filter(|line| !line.trim().is_empty() && !(runner.noise)(line))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

impl Drop for Lines {
    fn drop(&mut self) {
        self.killer.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(line: &str) -> (Arc<Tree>, Pipes) {
        let (shell, flag) = match cfg!(windows) {
            true => ("cmd", "/c"),
            false => ("sh", "-c"),
        };
        let mut cmd = Command::new(shell);
        cmd.args([flag, line])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        Tree::spawn(&mut cmd).unwrap()
    }

    #[test]
    fn 没答的_还在跑的是超时_退出了的报它说的() {
        let silent = |line: &str| {
            let (tree, pipes) = shell(line);
            let lines = Lines::of(tree, pipes).unwrap();
            let none = lines.wait(Instant::now() + Duration::from_secs(2), |_| true);
            assert!(none.is_none());
            lines.silent()
        };
        let wait = match cfg!(windows) {
            true => "ping -n 30 127.0.0.1 >nul",
            false => "sleep 30",
        };
        let late = silent(&format!("echo not trusted 1>&2&& {wait}"));
        assert!(
            late.is(RpcError::TIMEOUT) && late.said().is_empty(),
            "{late:?}"
        );
        let gone = silent("echo no login 1>&2&& exit 1");
        assert_eq!(gone.said().trim(), "no login");
    }

    #[test]
    fn 跑完的两路输出和退出码_到时没跑完的结束() {
        let done = output(shell("echo one&& echo two 1>&2&& exit 3"), LEAVE).unwrap();
        assert_eq!(done.code, Some(3));
        assert_eq!((done.stdout.trim(), done.stderr.trim()), ("one", "two"));
        let slow = match cfg!(windows) {
            true => "ping -n 30 127.0.0.1",
            false => "sleep 30",
        };
        let since = Instant::now();
        let late = output(shell(slow), Duration::from_millis(300)).unwrap_err();
        assert!(late.is(RpcError::TIMEOUT));
        assert!(since.elapsed() < Duration::from_secs(10));
    }
}
