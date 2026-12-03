//! 定时任务的终端里运行的程序看到的环境（协议 21 起）：读模型列表（`models`）、找程序把信任记在哪
//! （`trust`）都要照着终端里的来，不然读到的、写进去的和程序实际用的对不上。
//!
//! - Linux：终端开的是登录 shell，`~/.profile`、`~/.bashrc` 里设的（nvm 加的 PATH、
//!   `CLAUDE_CONFIG_DIR` 这些）只有它知道：命令也在同样的 shell（登录、交互）里运行；要的几个变量
//!   让它打印出来，存 10 分钟。
//! - Windows：终端的环境是常驻进程自己的加上注册表里现读的（`win::fresh_env`），命令在 `cmd.exe`
//!   里运行。
//!
//! 预设的命令前面写的 `名字=值`（`CLAUDE_CONFIG_DIR=~/.claude-finn claude`）盖上去，Claude Code 的
//! `--settings` 里设的（`fr_core::task::settings_env`）最后盖上去。

use std::io::Read as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
#[cfg(unix)]
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use fr_core::i18n::tr;
use fr_core::tf;

/// 从登录 shell 读出来的变量存多久
#[cfg(unix)]
const KEPT: Duration = Duration::from_secs(600);
/// 读变量时最多等 shell 多久
#[cfg(unix)]
const PROBE_WAIT: Duration = Duration::from_secs(15);
/// 程序找配置目录要看的变量
#[cfg(unix)]
const WANTED: [&str; 4] = ["HOME", "CLAUDE_CONFIG_DIR", "CODEX_HOME", "PATH"];

/// 一个预设的命令运行时看到的环境变量（只有找配置要的那几个是准的）。
pub struct Env {
    vars: Vec<(String, String)>,
}

impl Env {
    /// 预设的命令 `command` 运行时的环境。
    pub fn for_command(command: &str) -> Env {
        let mut vars = base();
        for (name, value) in fr_core::task::command_env(command) {
            set(&mut vars, name, value);
        }
        if fr_core::task::ArgStyle::detect(command) == Some(fr_core::task::ArgStyle::Claude) {
            let args = fr_core::task::command_args(command);
            for (name, value) in fr_core::task::settings_env(&args) {
                set(&mut vars, name, value);
            }
        }
        Env { vars }
    }

    /// 变量的值；空的算没有。Windows 上名字不分大小写。
    pub fn get(&self, name: &str) -> Option<&str> {
        self.vars
            .iter()
            .rev()
            .find(|(key, _)| same_name(key, name))
            .map(|(_, value)| value.as_str())
            .filter(|value| !value.is_empty())
    }

    /// 主目录：程序按它找自己的配置。
    pub fn home(&self) -> PathBuf {
        let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        self.get(name)
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(fr_core::dir::home()))
    }

    /// 变量里的一个目录，开头的 `~` 换成主目录。没设是 None。
    pub fn dir(&self, name: &str) -> Option<PathBuf> {
        let value = self.get(name)?;
        let path = match value.strip_prefix('~') {
            Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
                self.home().join(rest.trim_start_matches(['/', '\\']))
            }
            _ => PathBuf::from(value),
        };
        Some(path)
    }
}

fn same_name(a: &str, b: &str) -> bool {
    match cfg!(windows) {
        true => a.eq_ignore_ascii_case(b),
        false => a == b,
    }
}

fn set(vars: &mut Vec<(String, String)>, name: String, value: String) {
    vars.retain(|(key, _)| !same_name(key, &name));
    vars.push((name, value));
}

/// 没有命令前面那一段时的环境。
#[cfg(windows)]
fn base() -> Vec<(String, String)> {
    crate::term::hosted::shell_env(&[], "")
}

/// 从登录 shell 读出来的变量和读的时刻。
#[cfg(unix)]
type Probed = (Instant, Vec<(String, String)>);

/// 没有命令前面那一段时的环境：常驻进程自己的，盖上登录 shell 里的（存着的）。
#[cfg(unix)]
fn base() -> Vec<(String, String)> {
    static KEPT_VARS: Mutex<Option<Probed>> = Mutex::new(None);
    let mut vars: Vec<(String, String)> = std::env::vars().collect();
    let mut kept = KEPT_VARS.lock().unwrap_or_else(|e| e.into_inner());
    let fresh = kept
        .as_ref()
        .filter(|(at, _)| at.elapsed() < KEPT)
        .map(|(_, vars)| vars.clone());
    let probed = match fresh {
        Some(probed) => probed,
        None => {
            let probed = probe().unwrap_or_else(|err| {
                crate::daemon::log(&format!("读不到登录 shell 的环境变量：{err:#}"));
                Vec::new()
            });
            *kept = Some((Instant::now(), probed.clone()));
            probed
        }
    };
    for (name, value) in probed {
        set(&mut vars, name, value);
    }
    vars
}

/// 在登录 shell 里打印 [`WANTED`] 这几个变量：先打一个记号（`.bashrc` 里打印别的东西的跳过），
/// 之后每个一段，用 0 隔开。
#[cfg(unix)]
fn probe() -> Result<Vec<(String, String)>> {
    let mut script = String::from("printf '%s\\0' __KUAI_ENV__");
    for name in WANTED {
        script.push_str(&format!(" \"${name}\""));
    }
    let out = run_shell(&script, PROBE_WAIT)?;
    let text = String::from_utf8_lossy(&out.stdout);
    let rest = text
        .split_once("__KUAI_ENV__\0")
        .map(|(_, rest)| rest)
        .context(tr("shell 没有打印出环境变量"))?;
    let values: Vec<&str> = rest.split('\0').collect();
    Ok(WANTED
        .iter()
        .zip(values)
        .filter(|(_, value)| !value.is_empty())
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect())
}

/// 运行完的命令。
pub struct Output {
    /// 退出码；被杀掉的是 None
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    /// 标准错误的最后一点（报错时说原因）
    pub stderr: String,
}

/// 像在定时任务的终端里那样运行预设的命令 `command` 里的那个程序，后面跟 `args`（`models`）：
/// Linux 上在登录、交互的 shell 里，前面的 `名字=值` 留在命令里给 shell；Windows 上在 `cmd.exe` 里，
/// `名字=值` 设成环境变量（cmd 不认这种写法），环境变量见 [`Env`]。最多等 `wait`，到了连同子进程
/// 结束掉、报错。
pub fn run(command: &str, args: &str, wait: Duration) -> Result<Output> {
    #[cfg(unix)]
    {
        let prefix = fr_core::task::program_prefix(command).context(tr("命令为空"))?;
        run_shell(&format!("{prefix} {args}"), wait)
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        let program = fr_core::task::program_word(command).context(tr("命令为空"))?;
        let comspec = std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into());
        let mut cmd = Command::new(comspec);
        cmd.raw_arg(format!("/d /s /c \"{program} {args}\""))
            .env_clear()
            .envs(Env::for_command(command).vars)
            .env("NO_COLOR", "1")
            .current_dir(fr_core::dir::home())
            // CREATE_NO_WINDOW
            .creation_flags(0x0800_0000);
        finish(cmd, wait)
    }
}

/// Linux：用终端开的那个 shell，按登录 shell（名字前面加 `-`）、交互（`-i`）运行 `script`。
#[cfg(unix)]
fn run_shell(script: &str, wait: Duration) -> Result<Output> {
    use std::os::unix::process::CommandExt as _;
    let shell = crate::term::pty::login_shell();
    let name = shell.rsplit('/').next().unwrap_or("sh").to_string();
    let mut cmd = Command::new(&shell);
    cmd.arg0(format!("-{name}"))
        .args(["-i", "-c", script])
        .env_clear()
        .envs(crate::term::pty::shell_env(&shell, &[]))
        .env("NO_COLOR", "1")
        .current_dir(fr_core::dir::home());
    finish(cmd, wait)
}

/// 启动、读完输出、等它结束；超过 `wait` 连同子进程结束掉、报错。
fn finish(mut cmd: Command, wait: Duration) -> Result<Output> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let (tree, pipes) = fr_core::exec::Tree::spawn(&mut cmd).context(tr("无法启动 shell"))?;
    let mut stdout = pipes.stdout.context(tr("无法获取标准输出"))?;
    let mut stderr = pipes.stderr.context(tr("无法获取标准错误"))?;
    let out_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let err_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf);
        buf
    });
    // 看门的：到点还没结束就连同子进程结束掉。结束了（`done`）就不再等
    let done = Arc::new(AtomicBool::new(false));
    let timed_out = Arc::new(AtomicBool::new(false));
    let watchdog = {
        let (killer, done, timed_out) = (tree.killer(), done.clone(), timed_out.clone());
        let started = Instant::now();
        std::thread::spawn(move || {
            while started.elapsed() < wait {
                if done.load(Ordering::SeqCst) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            timed_out.store(true, Ordering::SeqCst);
            killer.kill();
        })
    };
    let status = tree.wait().context(tr("等待命令结束失败"));
    done.store(true, Ordering::SeqCst);
    let status = status?;
    let stdout = out_reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();
    let _ = watchdog.join();
    if timed_out.load(Ordering::SeqCst) {
        bail!(
            "{}",
            tf!("命令超时（{n} 秒）", n = wait.as_secs().to_string())
        );
    }
    let stderr = String::from_utf8_lossy(&stderr);
    let tail: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !noise(line))
        .collect();
    let start = tail.len().saturating_sub(3);
    Ok(Output {
        code: status.code(),
        stdout,
        stderr: tail[start..].join("\n"),
    })
}

/// 交互的 shell 没有终端时打的几句，和命令无关，报错时不说。
fn noise(line: &str) -> bool {
    line.contains("cannot set terminal process group")
        || line.contains("no job control in this shell")
        || line.contains("can't access tty")
}
