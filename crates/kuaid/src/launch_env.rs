//! 定时任务的终端里运行的程序看到的环境：读模型列表（`models`）、找程序把信任记在哪
//! （`trust`）都要照着终端里的来，不然读到的、写进去的和程序实际用的对不上。
//!
//! - Linux：终端开的是登录 shell，`~/.profile`、`~/.bashrc` 里设的（nvm 加的 PATH、
//!   `CLAUDE_CONFIG_DIR` 这些）只有它知道：命令也在同样的 shell（登录、交互）里运行；要的几个变量
//!   让它打印出来，存 10 分钟（读失败的只存 30 秒，且报错，不当成没设）。
//! - Windows：终端的环境是常驻进程自己的加上注册表里现读的（`win::fresh_env`），命令在 `cmd.exe`
//!   里运行。
//!
//! 预设的命令前面写的 `名字=值`（`CLAUDE_CONFIG_DIR=~/.claude-finn claude`）最后盖上去。Claude Code
//! `--settings` 里设的 `CLAUDE_CONFIG_DIR` 不算：读到它时全局配置（`.claude.json`，信任记在里面）的位置
//! 已经定了，只有会话登记、记录跟着换目录（对话视图另外找，见 `chat.rs`）。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use fr_core::i18n::tr;
use fr_core::tf;

/// 从登录 shell 读出来的变量存多久
#[cfg(unix)]
const KEPT: Duration = Duration::from_secs(600);
/// 读失败的结果存多久：不当成功存，也不每次都重试（每次都等满 [`PROBE_WAIT`]）
#[cfg(unix)]
const FAILED_KEPT: Duration = Duration::from_secs(30);
/// 读变量时最多等 shell 多久
#[cfg(unix)]
const PROBE_WAIT: Duration = Duration::from_secs(15);
/// 命令的输出最多收这么多，多的读掉丢弃
const OUTPUT_LIMIT: usize = 4 << 20;
/// 超时发了终止信号以后，这么久还没退出就强制结束
const KILL_GRACE: Duration = Duration::from_secs(2);

/// 一个预设的命令运行时看到的环境变量（只有找配置要的那几个是准的）。
pub struct Env {
    vars: Vec<(String, String)>,
    /// 读不到登录 shell 的环境：里面是原因，这时配置在哪是猜的
    failed: Option<String>,
}

impl Env {
    /// 预设的命令 `command` 运行时的环境。
    pub fn for_command(command: &str) -> Env {
        let (mut vars, failed) = base();
        for (name, value) in fr_core::task::command_env(command) {
            // Windows 上这些变量直接设给程序，不经 shell：开头的 `~`、`$HOME` 在这里展开
            let value = match cfg!(windows) {
                true => expand_home(&value).unwrap_or(value),
                false => value,
            };
            set(&mut vars, name, value);
        }
        Env { vars, failed }
    }

    /// 环境读到了没有；没读到时配置在哪是猜的，不能往里写。
    pub fn check(&self) -> Result<()> {
        match &self.failed {
            Some(err) => bail!(
                "{}",
                tf!("无法确定程序的配置位置：{err}", err = err.as_str())
            ),
            None => Ok(()),
        }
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

    /// 变量里的一个目录：展开开头的 `~` 和 `$HOME`、`${变量}`。没设是 `None`；展开不了（引用了
    /// 不知道的变量、命令替换）或不是绝对路径（程序在仓库里运行，相对路径相对哪里说不准）报错，不猜。
    pub fn dir(&self, name: &str) -> Result<Option<PathBuf>> {
        let Some(value) = self.get(name) else {
            return Ok(None);
        };
        self.path(name, value).map(Some)
    }

    /// 变量 `name` 的值 `value`（环境里的，或 Claude Code `--settings` 里写的）照 [`Self::dir`] 展开。
    pub fn path(&self, name: &str, value: &str) -> Result<PathBuf> {
        let unresolved = || {
            tf!(
                "无法确定 {name} 的位置：{value}",
                name = name,
                value = value
            )
        };
        let expanded = self.expand(value).with_context(unresolved)?;
        let path = PathBuf::from(&expanded);
        if !path.is_absolute() {
            bail!("{}", unresolved());
        }
        Ok(path)
    }

    /// 像 shell 那样展开开头的 `~`、`$变量`、`${变量}`；别的写法（反引号、`$(`）展开不了。
    fn expand(&self, value: &str) -> Result<String> {
        let mut rest = value;
        let mut out = String::new();
        if let Some(after) = rest.strip_prefix('~')
            && (after.is_empty() || after.starts_with(['/', '\\']))
        {
            out.push_str(&self.home().to_string_lossy());
            rest = after;
        }
        while let Some(at) = rest.find(['$', '`']) {
            out.push_str(&rest[..at]);
            let tail = &rest[at..];
            if tail.starts_with('`') || tail.starts_with("$(") {
                bail!("{}", tr("含命令替换"));
            }
            let (name, after) = match tail[1..].strip_prefix('{') {
                Some(braced) => braced.split_once('}').context(tr("花括号未闭合"))?,
                None => {
                    let len = tail[1..]
                        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                        .unwrap_or(tail.len() - 1);
                    (&tail[1..1 + len], &tail[1 + len..])
                }
            };
            if name.is_empty() {
                bail!("{}", tr("变量名不能为空"));
            }
            match name {
                "HOME" => out.push_str(&self.home().to_string_lossy()),
                _ => out.push_str(self.get(name).context(tr("引用未知变量"))?),
            }
            rest = after;
        }
        out.push_str(rest);
        Ok(out)
    }
}

/// 像 shell 那样展开开头的 `~`、`$HOME`、`${HOME}`。还引用别的变量、带命令替换的是 None（kuaid 不知道
/// 它们在终端里是什么，留给 shell）。
pub fn expand_home(value: &str) -> Option<String> {
    let home = fr_core::dir::home();
    let rest = [("~", true), ("$HOME", false), ("${HOME}", false)]
        .into_iter()
        .find_map(|(prefix, tilde)| {
            let rest = value.strip_prefix(prefix)?;
            let boundary = rest.is_empty()
                || rest.starts_with(['/', '\\'])
                || (!tilde && !rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_'));
            boundary.then_some(rest)
        });
    let out = match rest {
        Some(rest) => format!("{home}{rest}"),
        None => value.to_string(),
    };
    if out[rest.map_or(0, |_| home.len())..].contains(['$', '`']) {
        return None;
    }
    Some(match cfg!(windows) {
        true => out.replace('/', "\\"),
        false => out,
    })
}

/// 运行命令 `command` 的终端要多带的环境变量：命令前面给这家程序设的配置目录（程序表的
/// [`fr_core::program::Spec::config_env`]，预设的「配置目录」由 [`fr_core::preset::Preset::run`] 写在
/// 那里）和别的目录（[`fr_core::program::Spec::config_also`]），展开成绝对路径。终端的 shell 带着它启动，输入命令时不再写（[`typed`]）：PowerShell、cmd
/// 不认 `名字=值 命令`，各种 shell 里因此一样；这个终端里再运行这家程序也还是这个配置目录。
///
/// 展开不了（引用了别的变量）、不是绝对路径的不带，照原样输入、留给 shell。
pub fn lift(command: &str) -> Vec<(String, String)> {
    let Some(program) = fr_core::program::Program::of_command(command) else {
        return Vec::new();
    };
    let set = fr_core::task::command_env(command);
    let dir = |var: &str| {
        (set.iter().rev())
            .find(|(name, _)| name == var)
            .and_then(|(_, value)| expand_home(value))
            .filter(|dir| std::path::Path::new(dir).is_absolute())
    };
    (program.config_vars())
        .filter_map(|var| Some((var.to_string(), dir(var)?)))
        .collect()
}

/// 命令 `command` 起的 `program` 会看到的配置目录：命令前面设的（[`lift`]），没写的照终端里的（登录 shell 里设的）。
/// 读不到、展开不了的不带。
pub fn config_dirs(program: fr_core::program::Program, command: &str) -> BTreeMap<String, String> {
    let mut dirs: BTreeMap<String, String> = lift(command).into_iter().collect();
    let mut rest = (program.config_vars())
        .filter(|var| !dirs.contains_key(*var))
        .collect::<Vec<_>>();
    if !rest.is_empty() {
        let env = Env::for_command(command);
        rest.retain(|var| env.get(var).is_some());
        for var in rest {
            if let Ok(Some(dir)) = env.dir(var) {
                dirs.insert(var.to_string(), dir.to_string_lossy().into_owned());
            }
        }
    }
    dirs
}

/// 往终端里输入的一行 `line`：去掉前面指定程序的那一个（[`fr_core::task::PROGRAM_ENV`]，只是给 Kuai
/// 认的）和已经设进终端环境的 `lifted`（[`lift`]）。
pub fn typed(line: &str, lifted: &[(String, String)]) -> String {
    let mut names = vec![fr_core::task::PROGRAM_ENV];
    names.extend(lifted.iter().map(|(name, _)| name.as_str()));
    fr_core::task::without_env(line, &names)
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
fn base() -> (Vec<(String, String)>, Option<String>) {
    (crate::term::hosted::shell_env(&[], ""), None)
}

/// 从登录 shell 读出来的变量（或失败的原因）和读的时刻。
#[cfg(unix)]
type Probed = (Instant, Result<Vec<(String, String)>, String>);

#[cfg(unix)]
static KEPT_VARS: std::sync::Mutex<Option<Probed>> = std::sync::Mutex::new(None);

/// 现在的 `PATH`，只求快：登录 shell 的读过就照那次的，过期了也不等它再读。
pub fn known_path() -> Option<String> {
    #[cfg(unix)]
    {
        let kept = KEPT_VARS.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some((_, probed)) = kept {
            let own = || std::env::var("PATH").ok();
            let found = probed
                .ok()
                .into_iter()
                .flatten()
                .find(|(name, _)| name == "PATH");
            return (found.map(|(_, value)| value))
                .filter(|value| !value.is_empty())
                .or_else(own);
        }
    }
    Env::for_command("").get("PATH").map(str::to_string)
}

/// 同 [`known_path`]，要拿它说「没装」：没读过登录 shell 的去读，读不到的是 None。读过的不管过没过期，别处起程序时会再读。
pub fn sure_path() -> Option<String> {
    #[cfg(debug_assertions)]
    if let Ok(path) = std::env::var("FR_TEST_PATH") {
        return Some(path);
    }
    #[cfg(unix)]
    {
        let kept = KEPT_VARS.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some((_, Ok(vars))) = kept {
            return (vars.into_iter().find(|(name, _)| name == "PATH")).map(|(_, value)| value);
        }
    }
    let (vars, failed) = base();
    let path = vars.into_iter().find(|(name, _)| same_name(name, "PATH"));
    path.filter(|_| failed.is_none()).map(|(_, value)| value)
}

/// 没有命令前面那一段时的环境：常驻进程自己的，盖上登录 shell 里的（存着的；shell 里没设的变量
/// 也盖成空）。读不到登录 shell 时第二项是原因。
#[cfg(unix)]
fn base() -> (Vec<(String, String)>, Option<String>) {
    let mut vars: Vec<(String, String)> = std::env::vars().collect();
    // 锁只管存取，不在等 shell 的时候持着：那要等十几秒，信任、模型和调度都会被堵住
    let fresh = {
        let kept = KEPT_VARS.lock().unwrap_or_else(|e| e.into_inner());
        // 后来启用的插件带来的程序，它要的变量还没问过
        let whole = |vars: &[(String, String)]| {
            (wanted().iter()).all(|name| vars.iter().any(|(known, _)| known == name))
        };
        kept.as_ref()
            .filter(|(at, result)| match result {
                Ok(vars) => at.elapsed() < KEPT && whole(vars),
                Err(_) => at.elapsed() < FAILED_KEPT,
            })
            .map(|(_, result)| result.clone())
    };
    let probed = match fresh {
        Some(probed) => probed,
        None => {
            let probed = probe().map_err(|err| format!("{err:#}"));
            if let Err(err) = &probed {
                crate::daemon::log(&format!("Could not read login shell environment: {err}"));
            }
            *KEPT_VARS.lock().unwrap_or_else(|e| e.into_inner()) =
                Some((Instant::now(), probed.clone()));
            probed
        }
    };
    match probed {
        Ok(probed) => {
            for (name, value) in probed {
                set(&mut vars, name, value);
            }
            (vars, None)
        }
        Err(err) => (vars, Some(err)),
    }
}

/// 要问登录 shell 的变量：主目录、`PATH`、各家程序找配置目录要看的（程序表的
/// [`fr_core::program::Program::config_vars`]，含插件带来的）。
#[cfg(unix)]
fn wanted() -> Vec<&'static str> {
    let mut all = vec!["HOME", "PATH"];
    let programs = fr_core::program::Program::all_on("");
    for var in programs.into_iter().flat_map(|one| one.config_vars()) {
        if !all.contains(&var) && fr_core::task::is_env_name(var) {
            all.push(var);
        }
    }
    all
}

/// 在登录 shell 里打印 [`wanted`] 这几个变量：先打一个记号（`.bashrc` 里打印别的东西的跳过），
/// 之后每个一段，用 0 隔开。没设的是空串，照样返回：用来盖掉常驻进程继承来的旧值。
#[cfg(unix)]
fn probe() -> Result<Vec<(String, String)>> {
    let mut script = String::from("printf '%s\\0' __KUAI_ENV__");
    let wanted = wanted();
    for name in &wanted {
        script.push_str(&format!(" \"${name}\""));
    }
    let script = (login().1.sh_line(&script)).context(tr("shell 未输出环境变量"))?;
    let out = run_shell(&script, &PathBuf::from(fr_core::dir::home()), PROBE_WAIT)?;
    let text = String::from_utf8_lossy(&out.stdout);
    let rest = text
        .split_once("__KUAI_ENV__\0")
        .map(|(_, rest)| rest)
        .context(tr("shell 未输出环境变量"))?;
    let values: Vec<&str> = rest.split('\0').collect();
    // 最后一段后面还有一个 0 隔出的空串，所以至少比变量多一段
    if values.len() <= wanted.len() {
        bail!(tr("shell 输出的环境变量不完整"));
    }
    Ok(wanted
        .iter()
        .zip(values)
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
/// `名字=值` 设成环境变量（cmd 不认这种写法），环境变量见 [`Env`]。最多等 `wait`（含输出读完），
/// 到了连同子进程结束掉、报错。
pub fn run(command: &str, args: &str, wait: Duration) -> Result<Output> {
    run_in(command, args, &PathBuf::from(fr_core::dir::home()), wait)
}

/// 同 [`run`]，在目录 `dir` 里运行（`opencode session list` 列的是当前目录所在项目的会话）。
pub fn run_in(command: &str, args: &str, dir: &std::path::Path, wait: Duration) -> Result<Output> {
    #[cfg(unix)]
    {
        // 指定程序的标记是 Kuai 自己认程序用的，不设给程序
        let command = fr_core::task::shown_command(command);
        let prefix = fr_core::task::program_prefix(&command).context(tr("命令不能为空"))?;
        run_shell(&format!("{prefix} {args}"), dir, wait)
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        let program = fr_core::task::program_word(command).context(tr("命令不能为空"))?;
        let comspec = std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into());
        let mut cmd = Command::new(comspec);
        // 找不到命令时 `cmd /c` 的退出码是 1，命令的 errorlevel 才是 9009：把它当退出码
        cmd.raw_arg(format!(
            "/d /v:on /s /c \"{program} {args} & exit /b !errorlevel!\""
        ))
        .env_clear()
        .envs(Env::for_command(command).vars)
        .env("NO_COLOR", "1")
        .current_dir(dir)
        // CREATE_NO_WINDOW
        .creation_flags(0x0800_0000);
        finish(cmd, wait)
    }
}

/// 直接运行程序 `exe`（完整路径），参数 `args` 原样一个个传过去、不经 shell：程序路径、参数是从别的进程
/// 的命令行读来的（OpenCode 的服务地址这些），交给 shell 会被当成语法解析。环境同 [`run_in`] 的（登录
/// shell 里的）再加 `env`，在目录 `dir` 里运行，最多等 `wait`。
pub fn run_exe(
    exe: &std::path::Path,
    args: &[String],
    env: &[(String, String)],
    dir: &std::path::Path,
    wait: Duration,
) -> Result<Output> {
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .env_clear()
        .envs(Env::for_command("").vars)
        .envs(env.iter().cloned())
        .env("NO_COLOR", "1")
        .current_dir(dir);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        // CREATE_NO_WINDOW
        cmd.creation_flags(0x0800_0000);
    }
    finish(cmd, wait)
}

/// 定时任务的步骤：像在它的终端里那样在 `dir` 里运行 `script`，带上代理和 `env`。用任务的 shell `shell`，
/// 空的照终端的默认；PowerShell 加 `-NoProfile`。
fn command_in(
    script: &str,
    shell: &[String],
    dir: &std::path::Path,
    env: &[(String, String)],
) -> Command {
    let mut extra = Vec::new();
    crate::proxy::add_env(&mut extra);
    extra.extend(env.iter().cloned());
    #[cfg(unix)]
    {
        let login = match shell.first() {
            Some(program) => (program.clone(), crate::tasks::shell_kind(shell)),
            None => login(),
        };
        let mut cmd = login_command(&login, script);
        cmd.env_clear()
            .envs(crate::term::pty::shell_env(&login.0, &extra))
            .env("NO_COLOR", "1")
            .current_dir(dir);
        cmd
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        let program = match shell.first() {
            Some(program) => program.clone(),
            None => crate::term::default_shell(),
        };
        let mut cmd = Command::new(&program);
        match crate::tasks::shell_kind(shell) {
            // 整条写在一对引号里，里面的引号原样给 cmd
            cmd_shell @ fr_core::task::Shell::Cmd => {
                let script = cmd_shell.script(script);
                cmd.raw_arg(format!("/d /s /c \"{script}\""));
            }
            shell => {
                cmd.args(shell.run_args(script));
            }
        }
        cmd.env_clear()
            .envs(Env::for_command("").vars)
            .envs(extra)
            .env("NO_COLOR", "1")
            .current_dir(dir)
            // CREATE_NO_WINDOW
            .creation_flags(0x0800_0000);
        cmd
    }
}

/// [`follow`] 的命令怎么结束的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Left {
    /// 退出码；被信号结束的没有
    Exit(Option<i32>),
    /// 到时候了，结束了它
    Late,
    /// 叫停的
    Stopped,
}

/// 见 [`command_in`]，最多等 `wait`，两路输出照先后交给 `said`。`stop` 随时会被问到：是 true 就连同它起的
/// 一起结束。
/// 它自己退了、留在后台的程序还占着输出的，不等。
/// 做着的时候常驻进程没了，它也不留着：Windows 上由系统结束；Linux 上进程号记在 `mark` 里，下次启动时
/// 由 [`reap`] 结束。
pub fn follow(
    script: &str,
    shell: &[String],
    dir: &std::path::Path,
    env: &[(String, String)],
    mark: Option<&std::path::Path>,
    wait: Duration,
    stop: impl Fn() -> bool,
    mut said: impl FnMut(&[u8]),
) -> Result<Left> {
    use std::io::Read as _;
    let (mut reader, writer) = std::io::pipe().context(tr("无法获取标准输出"))?;
    let tree = {
        let mut cmd = command_in(script, shell, dir, env);
        cmd.stdin(Stdio::null())
            .stdout(writer.try_clone().context(tr("无法获取标准输出"))?)
            .stderr(writer);
        // 写的那一头跟着 `cmd` 关掉，不然读不到头
        (fr_core::exec::Tree::spawn_tied(&mut cmd))
            .context(tr("无法启动 shell"))?
            .0
    };
    let _mark = mark.map(|path| Mark::put(path, tree.killer().pid()));
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        while let Ok(n @ 1..) = reader.read(&mut chunk) {
            if tx.send(chunk[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let ended = {
        let tree = tree.clone();
        std::thread::spawn(move || tree.wait())
    };
    const BEAT: Duration = Duration::from_millis(100);
    let deadline = Instant::now() + wait;
    // 结束了、叫停了以后再等到什么时候
    let mut until: Option<Instant> = None;
    let mut cut = None;
    let mut forced = false;
    let mut open = true;
    loop {
        match rx.recv_timeout(BEAT) {
            Ok(chunk) => said(&chunk),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                open = false;
                std::thread::sleep(BEAT / 5);
            }
        }
        let now = Instant::now();
        if ended.is_finished() && (!open || until.is_some_and(|until| now >= until)) {
            break;
        }
        match until {
            None if ended.is_finished() => until = Some(now + Duration::from_secs(1)),
            None => {
                cut = match stop() {
                    true => Some(Left::Stopped),
                    false => (now >= deadline).then_some(Left::Late),
                };
                if cut.is_some() {
                    tree.killer().kill();
                    until = Some(now + KILL_GRACE);
                }
            }
            Some(at) if now >= at && forced => break,
            Some(at) if now >= at => {
                tree.killer().force();
                (forced, until) = (true, Some(now + KILL_GRACE));
            }
            Some(_) => {}
        }
    }
    if let Some(cut) = cut {
        return Ok(cut);
    }
    let status = ended.join().ok().transpose();
    let status = status.context(tr("等待命令结束失败"))?;
    Ok(Left::Exit(status.and_then(|status| status.code())))
}

/// [`follow`] 正在跑的命令记在哪，丢掉就删。
struct Mark<'a>(&'a std::path::Path);

impl<'a> Mark<'a> {
    fn put(path: &'a std::path::Path, pid: Option<u32>) -> Mark<'a> {
        #[cfg(target_os = "linux")]
        if let Some(pid) = pid
            && let Some((_, started)) = crate::term::keep::stat(pid as i32)
        {
            let _ = path.parent().map(std::fs::create_dir_all);
            if let Err(err) = std::fs::write(path, format!("{pid} {started}")) {
                crate::daemon::log(&format!("Could not write {}: {err}", path.display()));
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = pid;
        Mark(path)
    }
}

impl Drop for Mark<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0);
    }
}

/// 上一个常驻进程没了、它的命令（[`follow`] 的 `mark`）还在跑：连同它起的一起结束。
#[cfg(target_os = "linux")]
pub fn reap(mark: &std::path::Path) {
    use crate::term::keep::alive;
    let text = std::fs::read_to_string(mark).unwrap_or_default();
    let _ = std::fs::remove_file(mark);
    let mut parts = text.split_whitespace();
    let pid = parts.next().and_then(|pid| pid.parse::<i32>().ok());
    let started = parts.next().and_then(|at| at.parse::<u64>().ok());
    let (Some(pid), Some(started)) = (pid.filter(|pid| *pid > 1), started) else {
        return;
    };
    for (signal, grace) in [(libc::SIGTERM, 20), (libc::SIGKILL, 5)] {
        if !alive(pid, started) {
            return;
        }
        // SAFETY: 只是发信号；启动时刻对得上，还是那个进程，它自己一个进程组
        unsafe { libc::kill(-pid, signal) };
        for _ in 0..grace {
            if !alive(pid, started) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// 终端默认开的那个 shell：程序，和它的写法。
#[cfg(unix)]
fn login() -> (String, fr_core::task::Shell) {
    (crate::term::default_shell(), crate::tasks::shell_kind(&[]))
}

/// 在 `shell` 里运行 `line`，按登录 shell（名字前面加 `-`）起它，读得到用户的配置。
#[cfg(unix)]
fn login_command(shell: &(String, fr_core::task::Shell), line: &str) -> Command {
    use std::os::unix::process::CommandExt as _;
    let name = shell.0.rsplit('/').next().unwrap_or("sh");
    let mut cmd = Command::new(&shell.0);
    cmd.arg0(format!("-{name}")).args(shell.1.run_args(line));
    cmd
}

/// Linux：用终端开的那个 shell 在 `dir` 里运行 `script`。
#[cfg(unix)]
fn run_shell(script: &str, dir: &std::path::Path, wait: Duration) -> Result<Output> {
    let shell = login();
    let mut cmd = login_command(&shell, script);
    cmd.env_clear()
        .envs(crate::term::pty::shell_env(&shell.0, &[]))
        .env("NO_COLOR", "1")
        .current_dir(dir);
    finish(cmd, wait)
}

/// 读一根管道，最多留 [`OUTPUT_LIMIT`]，多的读掉丢弃（免得对方写不进去卡住）；读完把结果送出去。
fn drain(
    mut pipe: impl std::io::Read + Send + 'static,
    tx: mpsc::Sender<(usize, Vec<u8>)>,
    which: usize,
) {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            match pipe.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let room = OUTPUT_LIMIT.saturating_sub(buf.len());
                    buf.extend_from_slice(&chunk[..n.min(room)]);
                }
            }
        }
        let _ = tx.send((which, buf));
    });
}

/// 启动、等它结束、读完输出；整个过程（进程退出加管道读完）共用 `wait`，超过了连同子进程结束掉、
/// 报错。子进程留下的后台进程还占着管道时也一样：到点放弃读，不等。
fn finish(mut cmd: Command, wait: Duration) -> Result<Output> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let (tree, pipes) = fr_core::exec::Tree::spawn(&mut cmd).context(tr("无法启动 shell"))?;
    let stdout = pipes.stdout.context(tr("无法获取标准输出"))?;
    let stderr = pipes.stderr.context(tr("无法获取标准错误"))?;
    let (tx, rx) = mpsc::channel();
    drain(stdout, tx.clone(), 0);
    drain(stderr, tx, 1);
    let started = Instant::now();
    let deadline = started + wait;
    // 看门的：到点还没结束就连同子进程结束掉，先好好终止，宽限一会儿还在就强制。结束了（`done`）不再等
    let done = Arc::new(AtomicBool::new(false));
    let timed_out = Arc::new(AtomicBool::new(false));
    {
        let (killer, done, timed_out) = (tree.killer(), done.clone(), timed_out.clone());
        std::thread::spawn(move || {
            while Instant::now() < deadline {
                if done.load(Ordering::SeqCst) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            timed_out.store(true, Ordering::SeqCst);
            killer.kill();
            let force = Instant::now() + KILL_GRACE;
            while Instant::now() < force {
                if done.load(Ordering::SeqCst) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            killer.force();
        });
    }
    let status = tree.wait().context(tr("等待命令结束失败"));
    let mut got: [Option<Vec<u8>>; 2] = [None, None];
    let mut complete = true;
    if status.is_ok() {
        for _ in 0..2 {
            let left = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok((which, buf)) => got[which] = Some(buf),
                Err(_) => {
                    complete = false;
                    break;
                }
            }
        }
    }
    if !complete {
        // 后台进程还占着管道：强制结束，读管道的线程随管道关闭自己退出
        tree.killer().force();
    }
    done.store(true, Ordering::SeqCst);
    let status = status?;
    if !complete || timed_out.load(Ordering::SeqCst) {
        bail!(
            "{}",
            tf!("命令超时（{n} 秒）", n = wait.as_secs().to_string())
        );
    }
    let stdout = got[0].take().unwrap_or_default();
    let stderr = text_of(&got[1].take().unwrap_or_default());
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

/// 程序输出的文字：不是 UTF-8 的，Windows 上按 OEM 代码页解（cmd.exe 的报错，中文系统是 GBK）。
pub(crate) fn text_of(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => oem_text(bytes).unwrap_or_else(|| String::from_utf8_lossy(bytes).into_owned()),
    }
}

#[cfg(windows)]
fn oem_text(bytes: &[u8]) -> Option<String> {
    code_page_text(bytes, windows_sys::Win32::Globalization::CP_OEMCP)
}

/// 按 Windows 代码页 `page` 解（`CP_OEMCP` 是系统的 OEM 代码页，中文系统是 936，即 GBK）。
#[cfg(windows)]
pub(crate) fn code_page_text(bytes: &[u8], page: u32) -> Option<String> {
    use windows_sys::Win32::Globalization::MultiByteToWideChar;
    let len = i32::try_from(bytes.len()).ok().filter(|len| *len > 0)?;
    // SAFETY: 先问要多少个 u16，再写进这么长的缓冲区
    let need =
        unsafe { MultiByteToWideChar(page, 0, bytes.as_ptr(), len, std::ptr::null_mut(), 0) };
    let mut wide = vec![0u16; usize::try_from(need).ok().filter(|n| *n > 0)?];
    // SAFETY: 同上，缓冲区有 `need` 个
    let got = unsafe { MultiByteToWideChar(page, 0, bytes.as_ptr(), len, wide.as_mut_ptr(), need) };
    wide.truncate(usize::try_from(got).ok().filter(|n| *n > 0)?);
    Some(String::from_utf16_lossy(&wide))
}

#[cfg(not(windows))]
fn oem_text(_bytes: &[u8]) -> Option<String> {
    None
}

/// 像 [`run`] 那样在 `cwd` 里启动预设的命令 `command` 里的那个程序，后面跟 `args`，标准输入输出
/// 都是管道，不等它结束（对话会话驱动程序用）。`drop_env` 开头的环境变量不传给它（Claude Code
/// 在别的 Claude Code 里起的会带着 `CLAUDECODE` 这些），`add_env` 另外设上。
pub fn spawn(
    command: &str,
    args: &[String],
    cwd: &std::path::Path,
    drop_env: &[&str],
    add_env: &[(&str, String)],
) -> Result<(Arc<fr_core::exec::Tree>, fr_core::exec::Pipes)> {
    let keep = |key: &str| !drop_env.iter().any(|prefix| key.starts_with(prefix));
    #[cfg(unix)]
    let mut cmd = {
        // 指定程序的标记是 Kuai 自己认程序用的，不设给程序
        let command = fr_core::task::shown_command(command);
        let prefix = fr_core::task::program_prefix(&command).context(tr("命令不能为空"))?;
        let shell = login();
        let mut script = prefix.to_string();
        for arg in args {
            script.push(' ');
            let quoted = shell.1.def().quote.word(arg);
            script.push_str(&quoted.unwrap_or_else(|| fr_core::git::sh_quote(arg)));
        }
        let mut cmd = login_command(&shell, &script);
        cmd.env_clear().envs(
            crate::term::pty::shell_env(&shell.0, &[])
                .into_iter()
                .filter(|(key, _)| keep(key)),
        );
        cmd
    };
    #[cfg(windows)]
    let mut cmd = {
        use std::os::windows::process::CommandExt as _;
        let program = fr_core::task::program_word(command).context(tr("命令不能为空"))?;
        let mut line = program.to_string();
        for arg in args {
            line.push(' ');
            line.push_str(&cmd_quote(arg)?);
        }
        let comspec = std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into());
        let mut cmd = Command::new(comspec);
        cmd.raw_arg(format!("/d /s /c \"{line}\""))
            .env_clear()
            .envs(
                Env::for_command(command)
                    .vars
                    .into_iter()
                    .filter(|(key, _)| keep(key)),
            )
            // CREATE_NO_WINDOW
            .creation_flags(0x0800_0000);
        cmd
    };
    cmd.current_dir(cwd)
        .env("NO_COLOR", "1")
        .envs(add_env.iter().map(|(key, value)| (*key, value)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    fr_core::exec::Tree::spawn(&mut cmd).context(tr("无法启动程序"))
}

/// cmd.exe 里的一个参数：只有字母数字和 `-_.:/=[]@,+~` 的原样（`~`：8.3 短路径里有），带空格、括号、
/// 单引号的加双引号；带双引号、`%`、`!`、`^`、`&` 这些的拒绝（cmd 里没有可靠的写法，这里的参数都是
/// 选项、模型名、会话号、路径，用不到）。
#[cfg(windows)]
fn cmd_quote(arg: &str) -> Result<String> {
    let plain = |c: char| c.is_alphanumeric() || "-_.:/=[]@,+~\\".contains(c);
    if !arg.is_empty() && arg.chars().all(plain) {
        return Ok(arg.to_string());
    }
    if arg.chars().all(|c| plain(c) || " ()'".contains(c)) {
        return Ok(format!("\"{arg}\""));
    }
    bail!("{}", tf!("参数含不支持的字符：{arg}", arg = arg))
}

/// 交互的 shell 没有终端时打的几句，和命令无关，报错时不说。
pub fn noise(line: &str) -> bool {
    line.contains("cannot set terminal process group")
        || line.contains("no job control in this shell")
        || line.contains("can't access tty")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(vars: &[(&str, &str)]) -> Env {
        Env {
            vars: vars
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            failed: None,
        }
    }

    fn home() -> &'static str {
        if cfg!(windows) {
            r"C:\Users\u"
        } else {
            "/home/u"
        }
    }

    fn home_var() -> &'static str {
        if cfg!(windows) { "USERPROFILE" } else { "HOME" }
    }

    /// Windows 上经 cmd 运行：找不到命令是 9009（`models.rs` 靠它报「未找到」），别的退出码照传。
    #[cfg(windows)]
    #[test]
    fn 经_cmd_运行的退出码() {
        let wait = Duration::from_secs(20);
        let missing = run("kuai-no-such-program", "models", wait).unwrap();
        assert_eq!(missing.code, Some(9009));
        assert!(missing.stdout.is_empty());
        let exited = run("cmd", "/d /c exit 2", wait).unwrap();
        assert_eq!(exited.code, Some(2));
        let echoed = run("cmd", "/d /c echo 中文", wait).unwrap();
        assert_eq!(echoed.code, Some(0));
        assert!(!echoed.stdout.is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn 上次没跑完的命令_连它起的一起结束_号给了别人的不动() {
        use crate::term::keep::{alive, stat};
        let dir = crate::files::tests::TempDir::new();
        let mark = dir.0.join("0.pid");
        let start = || {
            let mut cmd = Command::new("sh");
            cmd.args(["-c", "trap '' TERM; sleep 60 & echo $!; wait"]);
            cmd.stdin(Stdio::null()).stdout(Stdio::piped());
            fr_core::exec::Tree::spawn(&mut cmd).unwrap()
        };
        let (tree, pipes) = start();
        let mut line = String::new();
        use std::io::BufRead as _;
        std::io::BufReader::new(pipes.stdout.unwrap())
            .read_line(&mut line)
            .unwrap();
        let inner: i32 = line.trim().parse().unwrap();
        let pid = tree.killer().pid().unwrap();
        let (_, started) = stat(pid as i32).unwrap();
        // 启动时刻对不上：不是它
        std::fs::create_dir_all(&dir.0).unwrap();
        std::fs::write(&mark, format!("{pid} {}", started + 1)).unwrap();
        reap(&mark);
        assert!(alive(pid as i32, started) && !mark.exists());
        std::fs::write(&mark, format!("{pid} {started}")).unwrap();
        reap(&mark);
        assert!(!alive(pid as i32, started));
        assert!(!alive(inner, 0));
        let _ = tree.wait();
        // 做完的不留记号
        let wait = Duration::from_secs(20);
        let seen = std::cell::Cell::new(false);
        let said = |_: &[u8]| seen.set(mark.exists());
        let line = "echo a; sleep 0.3";
        let left = follow(line, &[], &dir.0, &[], Some(&mark), wait, || false, said).unwrap();
        assert_eq!(left, Left::Exit(Some(0)));
        assert!(seen.get() && !mark.exists());
    }

    /// PowerShell 自己把程序的退出码都变成 1。
    #[cfg(windows)]
    #[test]
    fn 经_powershell_运行的退出码() {
        let shell = ["powershell.exe".to_string()];
        let code = |script: &str| {
            let wait = Duration::from_secs(60);
            let dir = std::env::temp_dir();
            let left = follow(script, &shell, &dir, &[], None, wait, || false, |_| {}).unwrap();
            match left {
                Left::Exit(code) => code,
                left => panic!("{script}：{left:?}"),
            }
        };
        assert_eq!(code("cmd /c exit 3 # 注释"), Some(3));
        assert_eq!(code("cmd /c exit 3\nWrite-Output ok"), Some(0));
        assert_eq!(code("Get-Item C:/kuai-no-such"), Some(1));
        assert_eq!(code("exit 5"), Some(5));
    }

    #[test]
    fn 输出不是_utf8_的按代码页解() {
        assert_eq!(text_of("找不到 agy".as_bytes()), "找不到 agy");
        // GBK 的「不是」
        let gbk = [0xB2, 0xBB, 0xCA, 0xC7];
        assert!(!text_of(&gbk).is_empty());
        #[cfg(windows)]
        // SAFETY: 只读系统设置
        if unsafe { windows_sys::Win32::Globalization::GetOEMCP() } == 936 {
            assert_eq!(text_of(&gbk), "不是");
        }
    }

    #[test]
    fn 配置目录_展开家目录和变量_相对路径和不认识的写法不猜() {
        let env = env(&[
            (home_var(), home()),
            ("CLAUDE_CONFIG_DIR", "~/.cc"),
            ("A", "$HOME/a"),
            ("B", "${HOME}/b"),
            ("C", "$NOPE/c"),
            ("D", "rel/dir"),
            ("E", "$(pwd)/e"),
        ]);
        let under = |rest: &str| PathBuf::from(home()).join(rest);
        assert_eq!(env.dir("CLAUDE_CONFIG_DIR").unwrap(), Some(under(".cc")));
        assert_eq!(env.dir("A").unwrap(), Some(under("a")));
        assert_eq!(env.dir("B").unwrap(), Some(under("b")));
        assert_eq!(env.dir("NOT_SET").unwrap(), None);
        for bad in ["C", "D", "E"] {
            assert!(env.dir(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn 配置目录设进终端的环境_输入的那一行不再写() {
        let home = fr_core::dir::home();
        let under = |rest: &str| match cfg!(windows) {
            true => format!("{home}{}", rest.replace('/', "\\")),
            false => format!("{home}{rest}"),
        };
        assert_eq!(expand_home("~").unwrap(), home);
        assert_eq!(
            expand_home("~/.claude-work").unwrap(),
            under("/.claude-work")
        );
        assert_eq!(expand_home("$HOME/my codex").unwrap(), under("/my codex"));
        assert_eq!(expand_home("${HOME}/x").unwrap(), under("/x"));
        assert_eq!(
            &under("/opt/x")[home.len()..],
            expand_home("/opt/x").unwrap()
        );
        for kept in ["~user/x", "$HOMEX/x", "$OTHER/x", "~/$(pwd)", "`pwd`/x"] {
            assert!(
                lift(&format!("CLAUDE_CONFIG_DIR={kept} claude")).is_empty(),
                "{kept}"
            );
        }
        // 预设的「配置目录」：设进环境，输入的只有命令
        let run = "KUAI_PROGRAM=claude CLAUDE_CONFIG_DIR=~/.claude-work claude-work --model opus";
        let lifted = lift(run);
        assert_eq!(
            lifted,
            [("CLAUDE_CONFIG_DIR".to_string(), under("/.claude-work"))]
        );
        assert_eq!(typed(run, &lifted), "claude-work --model opus");
        assert_eq!(
            lift(r#"CODEX_HOME="$HOME/my codex" codex"#),
            [("CODEX_HOME".to_string(), under("/my codex"))]
        );
        // 插件带来的程序：配置目录、清单里另写的几个目录都设
        let pi = serde_json::json!({ "extra": [{
            "id": "lift/pi", "name": "pi", "bins": ["lift-pi"],
            "config": { "env": "PI_DIR", "dir": ".pi", "also": ["PI_SESSIONS"] },
        }]});
        fr_core::program::hosted("lift-test", &serde_json::from_value(pi).unwrap());
        let run = "PI_SESSIONS=~/talks FOO=1 PI_DIR=~/.pi-b lift-pi --session-dir '~/my talks'";
        let lifted = lift(run);
        assert_eq!(
            lifted,
            [
                ("PI_DIR".to_string(), under("/.pi-b")),
                ("PI_SESSIONS".to_string(), under("/talks")),
            ]
        );
        assert_eq!(
            typed(run, &lifted),
            "FOO=1 lift-pi --session-dir '~/my talks'"
        );
        assert_eq!(
            fr_core::task::argv(run),
            ["lift-pi", "--session-dir", "~/my talks"]
        );
        assert_eq!(fr_core::task::argv("env A=1 pi -c"), ["pi", "-c"]);
        fr_core::program::hosted("lift-test", &Default::default());
        // 别的变量、别的程序的不动；指定程序的那一个总去掉
        assert!(lift("CLAUDE_CONFIG_DIR=~/x npm run dev").is_empty());
        assert!(lift("FOO=1 claude").is_empty());
        assert_eq!(typed("KUAI_PROGRAM=none FOO=1 claude", &[]), "FOO=1 claude");
        // 展开不了、相对路径：不设，留在输入的那一行里
        for kept in [
            "CLAUDE_CONFIG_DIR=$OTHER/x claude",
            "CLAUDE_CONFIG_DIR=rel/dir claude",
        ] {
            assert!(lift(kept).is_empty(), "{kept}");
            assert_eq!(typed(kept, &lift(kept)), kept);
        }
    }

    /// OpenCode 没有自己的变量，照 `XDG_*` 四个找目录：命令前面写了哪几个就设哪几个，插件也照着找。
    #[test]
    fn 配置目录_opencode_照_xdg_四个() {
        let home = fr_core::dir::home();
        let at = |rest: &str| match cfg!(windows) {
            true => format!("{home}{}", rest.replace('/', "\\")),
            false => format!("{home}{rest}"),
        };
        let four = ["CONFIG", "DATA", "STATE", "CACHE"].map(|one| {
            let name = format!("XDG_{one}_HOME");
            (name, format!("/oc b/{}", one.to_lowercase()))
        });
        let set = four
            .clone()
            .map(|(name, dir)| format!("{name}=\"$HOME{dir}\""));
        let run = format!("{} opencode --agent build", set.join(" "));
        let lifted = lift(&run);
        let mut seen = lifted.clone();
        seen.sort();
        let mut want = four.map(|(name, dir)| (name, at(&dir)));
        want.sort();
        assert_eq!(seen, want);
        assert_eq!(typed(&run, &lifted), "opencode --agent build");
        let opencode = fr_core::program::Program::by_id("opencode").unwrap();
        let dirs = config_dirs(opencode, &run);
        for (name, dir) in &want {
            assert_eq!(dirs.get(name), Some(dir));
        }
        // 只写一个的只设那一个；别家的程序不认这几个
        assert_eq!(
            lift("XDG_DATA_HOME=~/b opencode"),
            [("XDG_DATA_HOME".to_string(), at("/b"))]
        );
        assert!(lift("XDG_DATA_HOME=~/b claude").is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn 问登录_shell_的变量_各家找目录的都在() {
        let all = wanted();
        for var in [
            "HOME",
            "PATH",
            "CLAUDE_CONFIG_DIR",
            "CODEX_HOME",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "XDG_CACHE_HOME",
        ] {
            assert_eq!(all.iter().filter(|one| **one == var).count(), 1, "{var}");
        }
    }

    #[test]
    fn 读失败不当成没设() {
        let mut env = env(&[]);
        assert!(env.check().is_ok());
        env.failed = Some("超时".into());
        assert!(env.check().is_err());
    }

    #[cfg(windows)]
    #[test]
    fn 参数怎么写进_cmd() {
        for same in ["--model", r"C:\Users\LONGNA~1\a.json", "a=b,[c]"] {
            assert_eq!(cmd_quote(same).unwrap(), same);
        }
        for quoted in ["", "a b", r"C:\Users\it's (x)\a.json"] {
            assert_eq!(cmd_quote(quoted).unwrap(), format!("\"{quoted}\""));
        }
        for bad in ["a\"b", "%PATH%", "a&b", "a|b", "a^b", "!x!", "a>b", "a\nb"] {
            assert!(cmd_quote(bad).is_err(), "{bad}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn 后台进程占着管道_到点也返回() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 30 & echo hi"]);
        let started = Instant::now();
        let result = finish(cmd, Duration::from_secs(2));
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(result.is_err());
    }
}
