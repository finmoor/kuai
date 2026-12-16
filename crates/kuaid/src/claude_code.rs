//! 认出终端里在跑的 Claude Code 和它的会话号（归档的会话「继续」用，见 `archive.rs`）。
//!
//! `~/.claude/sessions/<进程号>.json` 是 Claude Code 登记的运行中的会话，进程号是终端 shell 的后代
//! （[`crate::term::descends`]）的就是这个终端里的。Claude Code 的目录：环境变量 `CLAUDE_CONFIG_DIR`
//! （Claude Code 自己认的），没有就是主目录下的 `.claude`；终端里的 Claude Code 另设了的（命令行
//! `--settings` 里写的，Linux 上还有它启动时的环境变量）到它的目录里找。

use std::path::{Path, PathBuf};

use fr_core::claude_code::Registered;

/// Claude Code 的目录。
pub(crate) fn claude_dir() -> PathBuf {
    match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(fr_core::dir::home()).join(".claude"),
    }
}

/// 读登记文件 `sessions/<pid>.json`。没有、读不了是 None。
fn read_registered(dir: &Path, pid: u32) -> Option<Registered> {
    let text = std::fs::read_to_string(dir.join("sessions").join(format!("{pid}.json"))).ok()?;
    Registered::parse(&text)
}

/// 找这个终端里在跑的 Claude Code，返回它的目录、进程号和登记：先找默认目录 `default` 里登记了的，
/// 再找开这个终端时设进环境的目录 `lifted`（预设的「配置目录」，见 [`crate::term::Session::lifted_dir`]；
/// Windows 上读不到进程的环境变量，靠它）；没有再看 `shell` 起的各个进程自己设的目录（[`own_dir`]）里
/// 有没有它的登记。
pub(crate) fn find(
    default: &Path,
    lifted: Option<&Path>,
    shell: u32,
) -> Option<(PathBuf, u32, Registered)> {
    let procs = crate::term::Procs::take();
    for dir in std::iter::once(default).chain(lifted) {
        if let Some((pid, registered)) = find_in(dir, &procs, shell) {
            return Some((dir.to_path_buf(), pid, registered));
        }
    }
    crate::term::descendants(&procs, shell)
        .into_iter()
        .filter_map(|pid| {
            let dir = own_dir(pid).filter(|dir| dir != default)?;
            let registered = read_registered(&dir, pid)?;
            Some((dir, pid, registered))
        })
        .max_by_key(|(_, pid, _)| *pid)
}

/// 目录 `dir` 里登记了的进程里，是 `shell` 后代的；有几个时取进程号大的那个（一般是后起的，在
/// Claude Code 里又开了一个的情况几乎没有）。
fn find_in(dir: &Path, procs: &crate::term::Procs, shell: u32) -> Option<(u32, Registered)> {
    std::fs::read_dir(dir.join("sessions"))
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            name.to_str()?.strip_suffix(".json")?.parse().ok()
        })
        .filter(|pid| crate::term::descends(procs, *pid, shell))
        .filter_map(|pid| Some((pid, read_registered(dir, pid)?)))
        .max_by_key(|(pid, _)| *pid)
}

/// 进程 `pid` 自己设的 Claude Code 目录：命令行 `--settings` 里的 `CLAUDE_CONFIG_DIR`，其次（Linux）
/// 它启动时的环境变量。都没有是 None。相对路径按它的工作目录解析，取不到工作目录时不按 kuaid 的
/// 目录猜。
fn own_dir(pid: u32) -> Option<PathBuf> {
    const NAME: &str = "CLAUDE_CONFIG_DIR";
    let cwd = crate::term::process_cwd(pid);
    let dir = fr_core::task::settings_env(&crate::term::process_args(pid), cwd.as_deref())
        .into_iter()
        .rev()
        .find(|(name, _)| name == NAME)
        .map(|(_, value)| value)
        .or_else(|| crate::term::process_env(pid, NAME))
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)?;
    match (dir.is_absolute(), cwd) {
        (true, _) => Some(dir),
        (false, Some(cwd)) => Some(cwd.join(dir)),
        (false, None) => None,
    }
}

/// 目录 `dir` 里存着会话 `session` 的对话记录 `projects/<工作目录>/<会话号>.jsonl`。刚打开、还没发过
/// 消息的会话号已经登记了，记录要等第一条消息才写，这时 `--resume` 接不上。工作目录 `cwd` 里字母数字
/// 以外的字符都换成 `-` 是记录所在的目录名；太长的被截短、加了散列，对不上时各个目录找一遍。
pub(crate) fn has_transcript(dir: &Path, cwd: &str, session: &str) -> bool {
    transcript(dir, cwd, session).is_some()
}

/// 同 [`has_transcript`]，返回记录文件。
fn transcript(dir: &Path, cwd: &str, session: &str) -> Option<PathBuf> {
    let projects = dir.join("projects");
    let file = format!("{session}.jsonl");
    let name: String = (cwd.chars())
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let direct = projects.join(&name).join(&file);
    if !name.is_empty() && direct.is_file() {
        return Some(direct);
    }
    std::fs::read_dir(&projects)
        .ok()?
        .flatten()
        .map(|entry| entry.path().join(&file))
        .find(|path| path.is_file())
}

/// 运行命令 `command` 的 Claude Code 存的会话 `session` 的记录：先找命令换了的配置目录（命令前面、
/// `--settings` 里设的 `CLAUDE_CONFIG_DIR`），再找默认的。
pub(crate) fn transcript_of(command: &str, cwd: &str, session: &str) -> Option<PathBuf> {
    let login = crate::agent::quota::Login::of(fr_core::program::Program::CLAUDE, command);
    let own = match login.home.as_str() {
        "" => None,
        home if home.starts_with('?') => None,
        home => Some(match home.strip_prefix('~') {
            Some(rest) => PathBuf::from(format!("{}{rest}", fr_core::dir::home())),
            None => PathBuf::from(home),
        }),
    };
    own.into_iter()
        .chain(std::iter::once(claude_dir()))
        .find_map(|dir| transcript(&dir, cwd, session))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::TempDir;
    use serde_json::json;
    use std::sync::Mutex;

    fn register(dir: &Path, pid: u32, session: &str) {
        std::fs::create_dir_all(dir.join("sessions")).unwrap();
        let text = json!({"pid": pid, "sessionId": session, "cwd": "/w/repo", "status": "idle", "version": "2.1.332"});
        std::fs::write(
            dir.join("sessions").join(format!("{pid}.json")),
            text.to_string(),
        )
        .unwrap();
    }

    /// 以测试进程当终端找 Claude Code 的测试一个一个跑：别的测试起的带 `--settings` 的子进程也是
    /// 这个进程的后代，同时跑会被认出来。
    static SCAN: Mutex<()> = Mutex::new(());

    fn scan_lock() -> std::sync::MutexGuard<'static, ()> {
        SCAN.lock().unwrap_or_else(|err| err.into_inner())
    }

    fn temp() -> (TempDir, PathBuf) {
        let temp = TempDir::new();
        std::fs::create_dir_all(&temp.0).unwrap();
        let dir = temp.0.clone();
        (temp, dir)
    }

    #[test]
    fn 写了对话记录才算接得上_目录名对不上时各个目录找() {
        let (_temp, dir) = temp();
        let cwd = r"C:\w\my repo";
        assert!(!has_transcript(&dir, cwd, "s1"));
        let project = dir.join("projects").join("C--w-my-repo");
        std::fs::create_dir_all(&project).unwrap();
        assert!(!has_transcript(&dir, cwd, "s1"));
        std::fs::write(project.join("s1.jsonl"), "{}\n").unwrap();
        assert!(has_transcript(&dir, cwd, "s1"));
        // 截短加了散列的目录名
        let long = dir.join("projects").join("C--w-long-1a2b3c");
        std::fs::create_dir_all(&long).unwrap();
        std::fs::write(long.join("s2.jsonl"), "{}\n").unwrap();
        assert!(has_transcript(&dir, r"C:\w\long", "s2"));
        assert!(!has_transcript(&dir, cwd, "s3"));
    }

    #[test]
    fn 别的终端里的不认() {
        let _scan = scan_lock();
        let (_temp, dir) = temp();
        // 进程号 1 不是这个进程的后代
        register(&dir, 1, "s1");
        assert!(find(&dir, None, std::process::id()).is_none());
        register(&dir, std::process::id(), "s2");
        let (found, _, registered) = find(&dir, None, std::process::id()).unwrap();
        assert_eq!((found, registered.session.as_str()), (dir, "s2"));
    }

    /// 起一个命令行里带 `--settings`（Linux 上再设环境变量）的子进程，等它的命令行读得出来。
    #[cfg(any(windows, target_os = "linux"))]
    fn spawn_with_settings(settings: &str, env_dir: &Path) -> std::process::Child {
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};
        // Windows：cmd 运行完 rem 留着等输入；Linux：sh 等着读一行，后面的参数是 $0、$1……
        #[cfg(windows)]
        let mut cmd = {
            let mut cmd = Command::new("cmd.exe");
            cmd.args(["/d", "/q", "/k", "rem", "--settings", settings]);
            cmd
        };
        #[cfg(unix)]
        let mut cmd = {
            let mut cmd = Command::new("sh");
            cmd.args(["-c", "read line", "sh", "--settings", settings]);
            cmd
        };
        let child = cmd
            .env("CLAUDE_CONFIG_DIR", env_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !crate::term::process_args(child.id()).contains(&settings.to_string())
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        child
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn 终端里的_claude_code_用_settings_换了目录也认得() {
        let _scan = scan_lock();
        let (_temp, root) = temp();
        let (default, own) = (root.join("default"), root.join("own"));
        std::fs::create_dir_all(&default).unwrap();
        let settings = json!({"env": {"CLAUDE_CONFIG_DIR": own}}).to_string();
        let mut child = spawn_with_settings(&settings, &root.join("env"));
        let pid = child.id();
        assert_eq!(own_dir(pid).as_deref(), Some(own.as_path()));
        register(&own, pid, "s1");
        let found = find(&default, None, std::process::id());
        // 默认目录里登记了的先认
        register(&default, std::process::id(), "s0");
        let default_first = find(&default, None, std::process::id());
        // 没有 --settings 时（Linux）认启动时的环境变量
        let mut plain = spawn_with_settings("{}", &root.join("env"));
        let env_dir = own_dir(plain.id());
        let _ = (child.kill(), plain.kill());
        let _ = (child.wait(), plain.wait());
        let (dir, found_pid, registered) = found.unwrap();
        assert_eq!(
            (dir, found_pid, registered.session.as_str()),
            (own.clone(), pid, "s1")
        );
        assert_eq!(default_first.unwrap().0, default);
        #[cfg(target_os = "linux")]
        assert_eq!(env_dir, Some(root.join("env")));
        #[cfg(windows)]
        assert_eq!(env_dir, None);
    }
}
