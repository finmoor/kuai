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
use crate::serve::cancelled;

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

    /// 答完了，它会自己退出：在后台等它收拾好（临时文件、数据库），等不到再结束它。
    pub fn leave(self) {
        std::thread::spawn(move || {
            let deadline = Instant::now() + LEAVE;
            while let Some(left) = deadline.checked_duration_since(Instant::now()) {
                if let Err(RecvTimeoutError::Disconnected) = self.incoming.recv_timeout(left) {
                    break;
                }
            }
        });
    }

    /// 程序报错的最后几行（没回答时给人看）；没有是空的。
    pub fn complaint(&self) -> String {
        // 程序刚退出时报错可能还没读完
        std::thread::sleep(Duration::from_millis(200));
        let runner = runner();
        let bytes = self
            .stderr
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let text = (runner.text)(&bytes);
        let mut tail: Vec<&str> = text
            .lines()
            .filter(|line| !line.trim().is_empty() && !(runner.noise)(line))
            .rev()
            .take(3)
            .collect();
        tail.reverse();
        tail.join("\n")
    }
}

impl Drop for Lines {
    fn drop(&mut self) {
        self.killer.kill();
    }
}
