//! `programs.status`（见 [`fr_core::programs`]）：像在终端里那样运行各家的 `--version` 和登录状态
//! 命令，到 npm 上查最新的版本。几家一起问，读到的存 [`KEPT`]。

use crate::sync::LockExt as _;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use fr_core::program::{Program, Status as Check};
use fr_core::programs::{Login, Programs, State, listed, version_in};

/// 读到的存多久
const KEPT: Duration = Duration::from_secs(60);
/// 一条命令最多等多久
const WAIT: Duration = Duration::from_secs(20);
/// `npm view` 最多等多久（要上网）
const NPM_WAIT: Duration = Duration::from_secs(30);
/// 丢掉输出的文件
const NULL: &str = match cfg!(windows) {
    true => "NUL",
    false => "/dev/null",
};

/// `args` 前面加上不写日志的参数（程序表的 `no_log`）：agy 每运行一次留一个日志、从不清理。查版本、
/// 登录状态、额度、模型都用它。
pub(crate) fn quiet_args(program: Program, args: &str) -> String {
    match program.setup.no_log {
        Some(flag) => format!("{flag} {NULL} {args}"),
        None => args.to_string(),
    }
}

static KEPT_STATUS: Mutex<Option<(Instant, Programs)>> = Mutex::new(None);

/// 列出的几家（[`listed`]）的情况；`refresh` 时不用存着的。
pub fn status(refresh: bool) -> Programs {
    if !refresh
        && let Some((at, kept)) = KEPT_STATUS.locked().as_ref()
        && at.elapsed() < KEPT
    {
        return kept.clone();
    }
    let probes: Vec<_> = listed()
        .map(|program| std::thread::spawn(move || probe(program)))
        .collect();
    let node = std::thread::spawn(|| {
        (run("node", "--version", WAIT))
            .map(|out| version_in(&out.text))
            .unwrap_or_default()
    });
    let items = (probes.into_iter())
        .filter_map(|probe| probe.join().ok())
        .collect();
    let programs = Programs {
        node: node.join().unwrap_or_default(),
        items,
    };
    *KEPT_STATUS.locked() = Some((Instant::now(), programs.clone()));
    programs
}

fn probe(program: Program) -> State {
    let version = (run(program.bin(), &quiet_args(program, "--version"), WAIT))
        .filter(|out| out.code == Some(0))
        .map(|out| version_in(&out.text))
        .unwrap_or_default();
    if version.is_empty() {
        return State {
            program,
            ..State::default()
        };
    }
    let latest = std::thread::spawn(move || {
        let package = program.setup.npm?;
        let out = run("npm", &format!("view {package} version"), NPM_WAIT)?;
        (out.code == Some(0)).then(|| version_in(&out.text))
    });
    let login = login_of(program);
    State {
        program,
        version,
        latest: latest.join().ok().flatten().unwrap_or_default(),
        login,
    }
}

/// 问登录了没有（程序表的 [`Check`]）：Claude Code `auth status`、Codex `login status`、OpenCode
/// `auth list`、Antigravity CLI 问一次额度（没有单独的命令）。
fn login_of(program: Program) -> Login {
    let Some(check) = program.setup.status else {
        return Login::Unknown;
    };
    let args = match check {
        Check::Claude => "auth status --json",
        Check::Codex => "login status",
        // 不经常驻的服务（没开着的话会替用户拉起一个），用自己的
        Check::OpenCode => "auth list --standalone",
        Check::Agy => "usage --json",
    };
    let Some(out) = run(program.bin(), &quiet_args(program, args), WAIT) else {
        return Login::Unknown;
    };
    match check {
        Check::Claude => claude_login(&out.text),
        Check::Codex => codex_login(&out.text),
        Check::OpenCode if out.code == Some(0) => opencode_login(&out.text),
        Check::OpenCode => Login::Unknown,
        Check::Agy => agy_login(out.code, &out.text),
    }
}

/// 运行完的：退出码和输出（标准输出接着标准错误的最后一点）。
struct Ran {
    code: Option<i32>,
    text: String,
}

fn run(program: &str, args: &str, wait: Duration) -> Option<Ran> {
    let out = crate::launch_env::run(program, args, wait).ok()?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.stderr.trim().is_empty() {
        text.push('\n');
        text.push_str(&out.stderr);
    }
    Some(Ran {
        code: out.code,
        text,
    })
}

/// `claude auth status --json` 的 `loggedIn`。
fn claude_login(text: &str) -> Login {
    let start = text.find('{').unwrap_or(0);
    let json: Option<serde_json::Value> = serde_json::from_str(text[start..].trim()).ok();
    match json.as_ref().and_then(|json| json["loggedIn"].as_bool()) {
        Some(true) => Login::Yes,
        Some(false) => Login::No,
        None => Login::Unknown,
    }
}

/// `codex login status`：「Logged in using …」「Not logged in」。
fn codex_login(text: &str) -> Login {
    let lower = text.to_lowercase();
    match (lower.contains("not logged in"), lower.contains("logged in")) {
        (true, _) => Login::No,
        (false, true) => Login::Yes,
        _ => Login::Unknown,
    }
}

/// `opencode auth list`：每个存着的凭据一行，行尾写 `stored`。
fn opencode_login(text: &str) -> Login {
    let stored = (text.lines()).any(|line| line.trim_end().ends_with("stored"));
    match stored {
        true => Login::Yes,
        false => Login::No,
    }
}

/// 问额度成功就是登录了；失败时说到登录的算没登录，别的（网络）不知道。
fn agy_login(code: Option<i32>, text: &str) -> Login {
    if code == Some(0) {
        return Login::Yes;
    }
    let lower = text.to_lowercase();
    match [
        "login",
        "log in",
        "sign in",
        "signin",
        "not authenticated",
        "unauthenticated",
    ]
    .iter()
    .any(|word| lower.contains(word))
    {
        true => Login::No,
        false => Login::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 认登录状态() {
        assert_eq!(
            claude_login(r#"{"loggedIn": true, "authMethod": "claude.ai"}"#),
            Login::Yes
        );
        assert_eq!(claude_login("note\n{\"loggedIn\": false}"), Login::No);
        assert_eq!(claude_login("error: unknown command"), Login::Unknown);
        assert_eq!(codex_login("Logged in using ChatGPT\n"), Login::Yes);
        assert_eq!(codex_login("Not logged in\n"), Login::No);
        assert_eq!(codex_login(""), Login::Unknown);
        let listed = "OpenAI            OpenAI                      stored\n";
        assert_eq!(opencode_login(listed), Login::Yes);
        assert_eq!(opencode_login("\n"), Login::No);
        assert_eq!(agy_login(Some(0), "{}"), Login::Yes);
        assert_eq!(agy_login(Some(1), "Please sign in first"), Login::No);
        assert_eq!(agy_login(Some(1), "dial tcp: i/o timeout"), Login::Unknown);
    }
}
