//! 终端里 AI 程序的状态钩子（`term.hook`）：kuaid 替用户输入预设的命令时加上（[`adjust`]），程序开始
//! 干活、等确认、做完时运行 `kuai hook <程序>`（[`crate::cli::hook`]）报给常驻进程，终端的状态就不用看
//! 屏幕猜（[`Hooked`]，见 `term::Session::hook`）。
//!
//! - Claude Code：`--settings <文件>` 带上 hooks，不改用户的配置文件；命令里原有的 `--settings` 合进
//!   同一个文件。报开始、等确认、做完。被 Esc、Ctrl+C 打断时它不报，按键推断（[`typed`]）；
//!   被后台任务叫醒、自己接着干时不报开始，看屏幕推断（[`screen`]）。再用 `--plugin-dir` 带上 Kuai 的
//!   小 mod（[`crate::mods`]）。会话开在一个项目里的（[`crate::folders`]）：开子代理时也运行钩子，把说明给它；自动
//!   档只信会话的仓库和它的远端，项目里别的仓库写进 `autoMode.environment`。
//! - Codex：`-c notify=[…]`，只报做完，开始照旧看屏幕。起标题的那个回合做完也报一次，不一定是主对话的：连着
//!   对话的以对话为准（见 `term::State::work`）。用户自己配了 `notify` 的串在后面：`kuai hook` 照原样运行它
//!   （[`user_notify`]）。
//! - OpenCode（插件要放进它的配置目录）看屏幕；Antigravity CLI 自己往终端报
//!   （[`fr_core::term_status`]）。
//!
//! 只有经预设、定时任务开的才有：手敲的命令 kuaid 改不了。

use std::path::{Path, PathBuf};
use std::time::Duration;

use fr_core::moment::Moment;
use fr_core::program::{Hooks, Program};
use fr_core::protocol::{HookEvent, HookState};
use fr_core::task::Launch;
use serde_json::{Value, json};

use crate::folders::Bound;

/// Claude Code 在输入框闲了这么久报一次 `idle_prompt`
const CLAUDE_IDLE: Duration = Duration::from_secs(60);

/// 一个终端里钩子报的状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Hooked {
    pub state: HookState,
    /// 最近一次停下（做完、开始等确认）的时候；还没干过活是 None
    pub stopped: Option<Moment>,
    /// 程序会报开始干活（Claude Code）。只报做完的（Codex）回车以后改回看屏幕
    pub starts: bool,
    /// 这家干活时屏幕底部的字（程序表的 `busy`），见 [`screen`]
    pub busy: &'static [&'static str],
    /// 上一次看屏幕时 `busy` 在不在
    pub busy_shown: bool,
}

impl Hooked {
    /// 最近一次干活的时候：在干的是现在。
    pub fn work(&self, now: Moment) -> Option<Moment> {
        match self.state {
            HookState::Working => Some(now),
            _ => self.stopped,
        }
    }
}

/// 进程名是 `program` 的程序的钩子（程序表的 [`Hooks`]）。
pub(crate) fn hooks_of(program: &str) -> Option<Hooks> {
    Program::by_bin(program).and_then(|program| program.term.hooks)
}

/// 程序会不会报开始干活。
fn reports_start(program: &str) -> bool {
    hooks_of(program) == Some(Hooks::Claude)
}

/// 钩子报来一件事以后的状态。
pub(crate) fn next(
    prev: Option<Hooked>,
    program: &str,
    event: HookEvent,
    now: Moment,
) -> Option<Hooked> {
    let base = Hooked {
        starts: reports_start(program),
        busy: Program::by_bin(program).map_or(&[], |program| program.term.busy),
        ..prev.unwrap_or(Hooked {
            state: HookState::Ready,
            stopped: None,
            starts: false,
            busy: &[],
            busy_shown: false,
        })
    };
    let state = match event {
        // `/clear` 也报一次：接着原来的
        HookEvent::Ready => return Some(base),
        HookEvent::Work => HookState::Working,
        HookEvent::Ask => HookState::Asking,
        HookEvent::Stop => HookState::Done,
        // 还当在干活的：被打断时没报做完，从闲下来时算
        HookEvent::Idle if base.state == HookState::Working => {
            return Some(Hooked {
                state: HookState::Done,
                stopped: Some(now - CLAUDE_IDLE),
                ..base
            });
        }
        HookEvent::Idle => return Some(base),
    };
    let stopped = match state {
        HookState::Asking | HookState::Done => Some(now),
        _ => base.stopped,
    };
    Some(Hooked {
        state,
        stopped,
        ..base
    })
}

/// 屏幕变了以后的状态：`shown` 是这家干活时的字（[`Hooked::busy`]，压缩对话时的不算）在不在。闲着时
/// 冒出来是它自己接着干了：Claude Code 被后台任务做完叫醒时只在干完报做完，不报开始。不改的话一直当它
/// 在上次做完时闲下，定时任务干到一半被当成闲置结束（12-16）。等确认时确认框盖着这些字，又冒出来是答过了：
/// 在官方 app 里答的，终端里没有人按键（12-26）。
pub(crate) fn screen(prev: Hooked, shown: bool) -> Hooked {
    let woke = shown && !prev.busy_shown && !matches!(prev.state, HookState::Working);
    Hooked {
        state: if woke { HookState::Working } else { prev.state },
        busy_shown: shown,
        ..prev
    }
}

/// 客户端敲进来的键以后的状态：干活、等确认时按 Esc、Ctrl+C 是打断（Claude Code 不报做完），等确认时
/// 按别的键是答了（接着干，答「不」的闲 60 秒后由 `idle_prompt` 改回来）；只报做完的程序回车后改回
/// 看屏幕。
pub(crate) fn typed(prev: Option<Hooked>, bytes: &[u8], now: Moment) -> Option<Hooked> {
    let hooked = prev?;
    let interrupt = matches!(bytes, b"\x1b" | b"\x03" | b"\x1b[27u");
    match hooked.state {
        HookState::Working | HookState::Asking if interrupt => Some(Hooked {
            state: HookState::Done,
            stopped: Some(now),
            ..hooked
        }),
        HookState::Asking if !bytes.is_empty() && !bytes.starts_with(b"\x1b") => Some(Hooked {
            state: HookState::Working,
            ..hooked
        }),
        HookState::Done | HookState::Ready if !hooked.starts && fr_core::keys::enters(bytes) => {
            None
        }
        _ => prev,
    }
}

/// 钩子收到的内容是哪件事：Claude Code 的从标准输入读（`hook_event_name`），Codex 的是最后一个参数
/// （`type`）。不认得的是 None。
pub fn event_of(program: &str, payload: &Value) -> Option<HookEvent> {
    let text = |key: &str| payload.get(key).and_then(Value::as_str).unwrap_or_default();
    match hooks_of(program)? {
        Hooks::Claude => match text("hook_event_name") {
            "SessionStart" => Some(HookEvent::Ready),
            "UserPromptSubmit" => Some(HookEvent::Work),
            "Stop" | "StopFailure" => Some(HookEvent::Stop),
            // AskUserQuestion（只挂了它）；要权限的见 `Notification`
            "PreToolUse" => Some(HookEvent::Ask),
            "Notification" => match text("notification_type") {
                "permission_prompt" | "elicitation_dialog" => Some(HookEvent::Ask),
                "idle_prompt" => Some(HookEvent::Idle),
                "" => {
                    let message = text("message").to_lowercase();
                    match (
                        message.contains("permission"),
                        message.contains("waiting for your input"),
                    ) {
                        (true, _) => Some(HookEvent::Ask),
                        (false, true) => Some(HookEvent::Idle),
                        _ => None,
                    }
                }
                _ => None,
            },
            _ => None,
        },
        Hooks::Codex => match text("type") {
            "agent-turn-complete" => Some(HookEvent::Stop),
            kind if kind.contains("approval") => Some(HookEvent::Ask),
            _ => None,
        },
    }
}

/// 预设的命令加上钩子（见模块说明）。`cwd`：终端的目录（命令里 `--settings` 写的相对路径按它找）；`project`：它在哪个
/// 项目里。
pub fn adjust(launch: &Launch, cwd: &str, project: Option<&Bound>) -> Launch {
    let entry = crate::entry::path();
    let files = crate::dirs::kuai_root().join("hooks");
    let found = Found {
        entry: &entry,
        files: &files,
        plugin: &|| crate::mods::install(&files),
        cwd: Path::new(cwd),
        codex_notify: codex_notify_set,
        memory: &|| crate::memory::here()?.for_claude(cwd),
        project,
        trusted: &|dir| {
            let program = Program::of_command(&launch.command);
            let known = |program| crate::trust::check(program, &launch.command, Path::new(dir));
            program.is_some_and(|program| matches!(known(program), Ok(Some(true))))
        },
    };
    let mut launch = launch.clone();
    if let Some(command) = with_hooks(&launch.command, &found) {
        launch.command = command;
    }
    launch
}

/// [`with_hooks`] 要的：入口在哪、合好的设置文件放哪、终端的目录、用户的 Codex 配的 `notify`。
struct Found<'a> {
    entry: &'a Path,
    files: &'a Path,
    /// 小 mod 放好了在哪（[`crate::mods::install`]），放不了的不带
    plugin: &'a dyn Fn() -> Option<PathBuf>,
    cwd: &'a Path,
    /// 参数是命令前面设的环境变量
    /// 预设命令运行时用户的 Codex 配的 `notify`（[`codex_notify_set`]）
    codex_notify: fn(&str) -> Notify,
    /// 这个项目的记忆给 Claude Code 用的目录；没开的不改它自己的
    memory: &'a dyn Fn() -> Option<PathBuf>,
    /// 会话开在哪个项目里
    project: Option<&'a Bound>,
    /// 程序信任过这个目录（[`crate::trust`]）
    trusted: &'a dyn Fn(&str) -> bool,
}

/// 用户的 Codex 配的 `notify`。
#[derive(Debug, PartialEq)]
enum Notify {
    None,
    Command(Vec<String>),
    /// 有，读不懂：不加，免得顶掉
    Unknown,
}

/// 加上钩子的命令；不是这两家、不是打开会话的子命令、加不了的是 None。
fn with_hooks(command: &str, found: &Found) -> Option<String> {
    let words = fr_core::task::word_spans(command);
    let program = words.iter().position(|(start, end, _)| {
        fr_core::task::program_word(command).is_some_and(|word| command[*start..*end] == *word)
    })?;
    let after = words.get(program + 1).map(|(_, _, word)| word.as_str());
    let insert = words[program].1;
    match Program::of_command(command)?.term.hooks? {
        Hooks::Claude => {
            // 子命令（`update`、`mcp`）、写在命令里的第一条消息
            if after.is_some_and(|word| !word.starts_with('-')) {
                return None;
            }
            claude(command, &words, insert, found)
        }
        Hooks::Codex => {
            if after.is_some_and(|word| !word.starts_with('-') && word != "resume") {
                return None;
            }
            if command.contains("notify=") {
                return None;
            }
            let mut words = vec![forward(found.entry), "hook".into(), "codex".into()];
            match (found.codex_notify)(command) {
                Notify::None => {}
                Notify::Command(theirs) => {
                    words.push("--".into());
                    words.extend(theirs);
                }
                Notify::Unknown => return None,
            }
            // 双引号在各家 shell 里都认，里面用 TOML 的单引号字符串：PowerShell 5.1 不转义参数里的双引号
            if words
                .iter()
                .any(|word| word.contains(['\'', '"', '$', '%', '`', '!']) || word.contains("\\\\"))
            {
                return None;
            }
            let list: Vec<String> = words.iter().map(|word| format!("'{word}'")).collect();
            let arg = format!(" -c \"notify=[{}]\"", list.join(","));
            Some(format!("{}{arg}{}", &command[..insert], &command[insert..]))
        }
    }
}

/// Claude Code：原有的 `--settings`（JSON 或文件）合上钩子写进一个文件，换成 `--settings <文件>`；
/// 原有的读不出、解析不了时不加（不能把用户的设置弄丢）。
fn claude(
    command: &str,
    words: &[(usize, usize, String)],
    insert: usize,
    found: &Found,
) -> Option<String> {
    // 写了几次 Claude Code 取最后一次
    let given = words
        .iter()
        .enumerate()
        .rev()
        .find_map(
            |(index, (start, end, word))| match word.strip_prefix("--settings")? {
                "" => Some((*start, words.get(index + 1)?.1, words[index + 1].2.clone())),
                rest => Some((*start, *end, rest.strip_prefix('=')?.to_string())),
            },
        );
    let mut settings = match &given {
        None => json!({}),
        Some((_, _, value)) => {
            let value = value.trim();
            let text = match value.starts_with('{') {
                true => value.to_string(),
                false => std::fs::read_to_string(found.cwd.join(value)).ok()?,
            };
            serde_json::from_str::<Value>(&text)
                .ok()
                .filter(Value::is_object)?
        }
    };
    let hook = hook_command(found.entry, "claude");
    add_claude_hooks(&mut settings, &hook, found.project.is_some())?;
    if let Some(project) = found.project {
        open_to(&mut settings, &project.dirs);
    }
    if let Some(dir) = (found.memory)() {
        settings["autoMemoryDirectory"] = json!(forward(&dir));
    }
    let path = write_settings(found.files, &settings)?;
    let word = |path: &Path| fr_core::task::shell_word(&forward(path));
    let mut arg = format!("--settings {}", word(&path));
    if let Some(plugin) = (found.plugin)() {
        arg.push_str(&format!(" --plugin-dir {}", word(&plugin)));
    }
    // 设置里给的能读写，不带那里的技能；参数给的都带，可没信任过的目录每次开都要问一遍
    let dirs = found.project.map_or(&[][..], |project| &project.dirs);
    for dir in dirs.iter().filter(|dir| (found.trusted)(dir)) {
        // 写成一个词：它能带好几个值，分开写会把后面的提示词也吞掉
        let dir = fr_core::task::shell_word(&format!("--add-dir={dir}"));
        arg.push_str(&format!(" {dir}"));
    }
    Some(match given {
        Some((start, end, _)) => format!("{}{arg}{}", &command[..start], &command[end..]),
        None => format!("{} {arg}{}", &command[..insert], &command[insert..]),
    })
}

/// 项目里别的目录和会话的目录一样能改；自动档下，那里的仓库和会话的仓库一样可信。用户在命令里给的照留，他自己设置
/// 文件里的由 Claude Code 合在一起。
fn open_to(settings: &mut Value, dirs: &[String]) {
    if dirs.is_empty() {
        return;
    }
    if !settings["permissions"].is_object() {
        settings["permissions"] = json!({});
    }
    let list = &mut settings["permissions"]["additionalDirectories"];
    if !list.is_array() {
        *list = json!([]);
    }
    if let Some(list) = list.as_array_mut() {
        list.extend(dirs.iter().map(|dir| json!(dir)));
    }
    if !settings["autoMode"].is_object() {
        settings["autoMode"] = json!({});
    }
    let list = &mut settings["autoMode"]["environment"];
    if !list.is_array() {
        *list = json!(["$defaults"]);
    }
    let entry = format!(
        "Trusted repo: this session works on one project that spans several folders. These folders, \
         the Git repositories in them and the remotes those repositories are configured with are \
         part of it, like the repository the session started in: {}",
        dirs.join(", ")
    );
    if let Some(list) = list.as_array_mut() {
        list.push(json!(entry));
    }
}

/// 设置里的 `hooks` 每件事后面加上我们的（用户的照留）。`hooks` 不是对象的是 None。`project`：会话开在一个项目里。
fn add_claude_hooks(settings: &mut Value, command: &str, project: bool) -> Option<()> {
    let hooks = settings
        .as_object_mut()?
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()?;
    let ours = |matcher: Option<&str>| {
        let mut group =
            json!({ "hooks": [{ "type": "command", "command": command, "timeout": 10 }] });
        if let Some(matcher) = matcher {
            group["matcher"] = json!(matcher);
        }
        group
    };
    // 出错结束的一轮报 `StopFailure`，不报 `Stop`
    let events: [(&str, Option<&str>); 6] = [
        ("SessionStart", None),
        ("UserPromptSubmit", None),
        ("PreToolUse", Some("AskUserQuestion")),
        ("Notification", None),
        ("Stop", None),
        ("StopFailure", None),
    ];
    let more = project.then_some(("SubagentStart", None));
    for (event, matcher) in events.into_iter().chain(more) {
        let list = hooks.entry(event).or_insert_with(|| json!([]));
        if !list.is_array() {
            *list = json!([]);
        }
        list.as_array_mut()?.push(ours(matcher));
    }
    Some(())
}

/// 钩子运行的命令：Claude Code 交给 shell（Windows 上是 Git Bash），路径用正斜杠，有空格的加引号。
fn hook_command(entry: &Path, program: &str) -> String {
    format!(
        "{} hook {program}",
        fr_core::task::shell_word(&forward(entry))
    )
}

/// 合好的设置写进 `dir`，按内容起名（一样的设置用同一个文件）。
fn write_settings(dir: &Path, settings: &Value) -> Option<PathBuf> {
    let text = serde_json::to_string_pretty(settings).ok()?;
    let path = dir.join(format!("claude-{:016x}.json", fnv(text.as_bytes())));
    if std::fs::read_to_string(&path).is_ok_and(|old| old == text) {
        return Some(path);
    }
    std::fs::create_dir_all(dir).ok()?;
    // 临时文件每次一个：几个终端同时开、同时恢复时各写各的，不会把别人的内容改名到自己的名字上
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let temp = dir.join(format!(".{}-{n}.tmp", std::process::id()));
    let written = std::fs::write(&temp, &text).and_then(|()| std::fs::rename(&temp, &path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
        // 别人刚写了同样的内容（同名就是同样的设置）
        return std::fs::read_to_string(&path)
            .is_ok_and(|old| old == text)
            .then_some(path);
    }
    Some(path)
}

pub fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
    })
}

fn forward(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// 用户的 Codex 配的 `notify`：预设命令 `command` 运行时的 `CODEX_HOME`（和模型、信任同一套：登录
/// shell 里设的、命令前面写的，见 [`crate::launch_env::Env`]）下 `config.toml` 的顶层。环境读不到、
/// 目录认不出时说不准，回 [`Notify::Unknown`]：不接管用户的 `notify`。
fn codex_notify_set(command: &str) -> Notify {
    let env = crate::launch_env::Env::for_command(command);
    if env.check().is_err() {
        return Notify::Unknown;
    }
    let home = match env.dir("CODEX_HOME") {
        Ok(dir) => dir.unwrap_or_else(|| env.home().join(".codex")),
        Err(_) => return Notify::Unknown,
    };
    let text = std::fs::read_to_string(home.join("config.toml")).unwrap_or_default();
    top_level_notify(&text)
}

/// TOML 顶层的 `notify`（字符串的数组）。
fn top_level_notify(text: &str) -> Notify {
    let Ok(doc) = text.parse::<toml_edit::DocumentMut>() else {
        // 解析不了：Codex 自己也读不了，有没有 notify 照字面看
        return match text
            .lines()
            .any(|line| line.trim_start().starts_with("notify"))
        {
            true => Notify::Unknown,
            false => Notify::None,
        };
    };
    let Some(item) = doc.get("notify") else {
        return Notify::None;
    };
    let words: Option<Vec<String>> = (item.as_array()).and_then(|list| {
        list.iter()
            .map(|value| value.as_str().map(str::to_string))
            .collect()
    });
    match words {
        Some(words) if !words.is_empty() => Notify::Command(words),
        Some(_) => Notify::None,
        None => Notify::Unknown,
    }
}

/// `kuai hook codex -- <用户的 notify…> <内容>`：照 Codex 的样子运行用户原来的 `notify`（参数后面加上
/// 内容），不等它。没有 `--` 的是 None。
pub fn user_notify(args: &[&str]) -> Option<std::process::Command> {
    let at = args.iter().position(|arg| *arg == "--")?;
    let (program, rest) = args[at + 1..].split_first()?;
    let mut command = std::process::Command::new(program);
    command
        .args(rest)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    Some(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kuaid-hooks-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn found<'a>(entry: &'a Path, files: &'a Path, cwd: &'a Path) -> Found<'a> {
        Found {
            entry,
            files,
            plugin: &|| None,
            cwd,
            codex_notify: |_| Notify::None,
            memory: &|| None,
            project: None,
            trusted: &|_| false,
        }
    }

    #[test]
    fn 同时合几份不同的设置_各自的文件内容是自己的() {
        let dir = scratch("concurrent");
        let threads: Vec<_> = (0..8)
            .map(|n| {
                let dir = dir.clone();
                std::thread::spawn(move || {
                    let settings = json!({ "env": { "N": n.to_string() } });
                    let path = write_settings(&dir, &settings).unwrap();
                    let read: Value =
                        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
                    assert_eq!(read, settings);
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        let left: Vec<_> = (std::fs::read_dir(&dir).unwrap().flatten())
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(left.is_empty(), "不留临时文件");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn claude_加上设置文件_原有的合进去() {
        let dir = scratch("claude");
        let (entry, files) = (
            Path::new("C:/Users/a/.kuai/bin/kuai.exe"),
            dir.join("hooks"),
        );
        let found = found(entry, &files, &dir);
        let read = |command: &str| -> Value {
            let path = command
                .split("--settings ")
                .nth(1)
                .unwrap()
                .split(' ')
                .next()
                .unwrap();
            serde_json::from_str(&std::fs::read_to_string(path.trim_matches('"')).unwrap()).unwrap()
        };

        let command = with_hooks("claude --model opus", &found).unwrap();
        assert!(command.starts_with("claude --settings "), "{command}");
        assert!(command.ends_with(" --model opus"), "{command}");
        let settings = read(&command);
        assert_eq!(
            settings["hooks"]["Stop"][0]["hooks"][0]["command"],
            "C:/Users/a/.kuai/bin/kuai.exe hook claude"
        );
        assert_eq!(
            settings["hooks"]["PreToolUse"][0]["matcher"],
            "AskUserQuestion"
        );

        // 原有的 JSON：环境变量、用户的钩子照留，换成文件
        let given = r#"claude --settings '{"env":{"CLAUDE_CONFIG_DIR":"~/x"},"hooks":{"Stop":[{"hooks":[{"type":"command","command":"mine"}]}]}}' -c"#;
        let command = with_hooks(given, &found).unwrap();
        assert!(
            command.ends_with(" -c") && !command.contains("CLAUDE_CONFIG_DIR"),
            "{command}"
        );
        let settings = read(&command);
        assert_eq!(settings["env"]["CLAUDE_CONFIG_DIR"], "~/x");
        assert_eq!(settings["hooks"]["Stop"][0]["hooks"][0]["command"], "mine");
        assert_eq!(settings["hooks"]["Stop"].as_array().unwrap().len(), 2);

        // 文件（相对终端的目录）、等号写法
        std::fs::write(dir.join("s.json"), r#"{"model":"haiku"}"#).unwrap();
        let settings = read(&with_hooks("claude --settings=s.json", &found).unwrap());
        assert_eq!(settings["model"], "haiku");

        // 读不出、解析不了的不加；子命令、写在命令里的消息不加
        assert_eq!(with_hooks("claude --settings missing.json", &found), None);
        assert_eq!(with_hooks("claude --settings '{bad'", &found), None);
        assert_eq!(with_hooks("claude update", &found), None);
        assert_eq!(with_hooks("claude 'fix it'", &found), None);
        assert_eq!(with_hooks("agy", &found), None);

        // 环境变量在前面；同样的设置用同一个文件
        let a = with_hooks("CLAUDE_CONFIG_DIR=~/x claude", &found).unwrap();
        assert!(
            a.starts_with("CLAUDE_CONFIG_DIR=~/x claude --settings "),
            "{a}"
        );
        assert_eq!(std::fs::read_dir(&files).unwrap().count(), 3);

        // 带上小 mod
        let plugin = || Some(PathBuf::from("C:/Users/a b/.kuai/hooks/claude-mod"));
        let with = Found {
            plugin: &plugin,
            ..found
        };
        let command = with_hooks("claude --model opus", &with).unwrap();
        assert!(
            command
                .ends_with(r#" --plugin-dir "C:/Users/a b/.kuai/hooks/claude-mod" --model opus"#),
            "{command}"
        );
        // 会话开在一个项目里：子代理也要说明，别的目录能改、可信；命令里给的照留
        let project = Bound {
            dirs: vec!["D:/src/mochi".into(), "D:/old/my app".into()],
            ..Bound::default()
        };
        let with = Found {
            project: Some(&project),
            ..found
        };
        let command = with_hooks("claude -c", &with).unwrap();
        assert!(!command.contains("--add-dir"), "没信任过的用参数给会问");
        let known = Found {
            trusted: &|dir| dir.ends_with("my app"),
            ..with
        };
        let command = with_hooks("claude -c", &known).unwrap();
        assert!(
            command.ends_with(r#" "--add-dir=D:/old/my app" -c"#),
            "{command}"
        );
        let read = |command: &str| -> Value {
            let at = command.find("--settings ").unwrap() + "--settings ".len();
            let path = fr_core::task::words(&command[at..]).remove(0);
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
        };
        let plain = read(&with_hooks("claude", &found).unwrap());
        assert!(plain["autoMode"].is_null() && plain["hooks"]["SubagentStart"].is_null());
        assert!(plain["permissions"].is_null());
        let made = read(&with_hooks("claude", &with).unwrap());
        let more = json!(["D:/src/mochi", "D:/old/my app"]);
        assert_eq!(made["permissions"]["additionalDirectories"], more);
        assert!(made["hooks"]["SubagentStart"][0]["hooks"][0]["command"].is_string());
        let trusted = made["autoMode"]["environment"].as_array().unwrap();
        assert_eq!((trusted.len(), &trusted[0]), (2, &json!("$defaults")));
        assert!((trusted[1].as_str().unwrap()).ends_with(": D:/src/mochi, D:/old/my app"));
        let own = r#"claude --settings '{"autoMode":{"environment":["Organization: Example"]}}'"#;
        let made = read(&with_hooks(own, &with).unwrap());
        let trusted = made["autoMode"]["environment"].as_array().unwrap();
        assert_eq!(
            (trusted.len(), &trusted[0]),
            (2, &json!("Organization: Example"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn codex_加上_notify_用户自己配的串在后面() {
        let dir = scratch("codex");
        let entry = Path::new("/home/a/.kuai/bin/kuai");
        let files = dir.join("hooks");
        let mut found = found(entry, &files, &dir);
        assert_eq!(
            with_hooks("codex -m gpt", &found).as_deref(),
            Some("codex -c \"notify=['/home/a/.kuai/bin/kuai','hook','codex']\" -m gpt")
        );
        assert!(
            with_hooks("codex resume 019a", &found)
                .unwrap()
                .ends_with(" resume 019a")
        );
        assert_eq!(with_hooks("codex login", &found), None);
        assert_eq!(with_hooks("codex -c 'notify=[\"x\"]'", &found), None);
        // 用户自己配的串在后面
        found.codex_notify = |_| {
            Notify::Command(vec![
                r"C:\Program Files\x\n.exe".into(),
                "turn-ended".into(),
            ])
        };
        assert_eq!(
            with_hooks("codex", &found).as_deref(),
            Some(
                r#"codex -c "notify=['/home/a/.kuai/bin/kuai','hook','codex','--','C:\Program Files\x\n.exe','turn-ended']""#
            )
        );
        found.codex_notify = |_| Notify::Unknown;
        assert_eq!(with_hooks("codex", &found), None);

        let notify = |text: &str| top_level_notify(text);
        assert_eq!(
            notify("model = \"x\"\nnotify = [\"a\", \"b\"]\n[tui]\n"),
            Notify::Command(vec!["a".into(), "b".into()])
        );
        assert_eq!(
            notify("[tui]\nnotify = [\"agent-turn-complete\"]\n"),
            Notify::None
        );
        assert_eq!(notify("notify = \"x\"\n"), Notify::Unknown);
        assert_eq!(notify(""), Notify::None);

        let run = user_notify(&["codex", "--", "n.exe", "turn-ended", "{}"]).unwrap();
        assert_eq!(run.get_program(), "n.exe");
        assert_eq!(run.get_args().collect::<Vec<_>>(), ["turn-ended", "{}"]);
        assert!(user_notify(&["codex", "{}"]).is_none());
    }

    #[test]
    fn 认钩子报的事() {
        let claude = |json: Value| event_of("claude", &json);
        assert_eq!(
            claude(json!({"hook_event_name": "UserPromptSubmit"})),
            Some(HookEvent::Work)
        );
        assert_eq!(
            claude(json!({"hook_event_name": "Stop"})),
            Some(HookEvent::Stop)
        );
        assert_eq!(
            claude(json!({"hook_event_name": "SessionStart"})),
            Some(HookEvent::Ready)
        );
        assert_eq!(
            claude(
                json!({"hook_event_name": "Notification", "notification_type": "permission_prompt"})
            ),
            Some(HookEvent::Ask)
        );
        assert_eq!(
            claude(json!({"hook_event_name": "Notification", "notification_type": "idle_prompt"})),
            Some(HookEvent::Idle)
        );
        assert_eq!(
            claude(
                json!({"hook_event_name": "Notification", "message": "Claude needs your permission to use Bash"})
            ),
            Some(HookEvent::Ask)
        );
        assert_eq!(
            claude(json!({"hook_event_name": "Notification", "notification_type": "auth_success"})),
            None
        );
        assert_eq!(
            event_of("codex", &json!({"type": "agent-turn-complete"})),
            Some(HookEvent::Stop)
        );
        assert_eq!(event_of("codex", &json!({"type": "other"})), None);
    }

    #[test]
    fn 状态_钩子和按键() {
        use HookState::*;
        let t0 = Moment::now();
        let at = |secs: u64| t0 + Duration::from_secs(secs);
        let state = |hooked: Option<Hooked>| hooked.map(|h| h.state);

        let ready = next(None, "claude", HookEvent::Ready, at(0));
        assert_eq!(
            ready.map(|h| (h.state, h.stopped, h.starts)),
            Some((Ready, None, true))
        );
        let working = next(ready, "claude", HookEvent::Work, at(1));
        assert_eq!(working.unwrap().work(at(30)), Some(at(30)), "在干的是现在");
        let done = next(working, "claude", HookEvent::Stop, at(40));
        assert_eq!(done.unwrap().work(at(99)), Some(at(40)));
        // `/clear` 不改
        assert_eq!(next(done, "claude", HookEvent::Ready, at(50)), done);

        // Esc 打断、Ctrl+C；等确认时答了接着干
        assert_eq!(state(typed(working, b"\x1b", at(5))), Some(Done));
        assert_eq!(state(typed(working, b"\x03", at(5))), Some(Done));
        assert_eq!(state(typed(working, b"\x1b[A", at(5))), Some(Working));
        let asking = next(working, "claude", HookEvent::Ask, at(6));
        assert_eq!(asking.unwrap().stopped, Some(at(6)));
        assert_eq!(state(typed(asking, b"1", at(7))), Some(Working));
        assert_eq!(state(typed(asking, b"\x1b", at(7))), Some(Done));
        // 还当在干的，闲了 60 秒改成做完，从闲下来时算
        let idle = next(working, "claude", HookEvent::Idle, at(100));
        assert_eq!(
            idle.map(|h| (h.state, h.stopped)),
            Some((Done, Some(at(40))))
        );
        assert_eq!(next(asking, "claude", HookEvent::Idle, at(100)), asking);

        // Codex 只报做完：回车以后改回看屏幕
        let codex = next(None, "codex", HookEvent::Stop, at(10));
        assert_eq!(codex.map(|h| (h.state, h.starts)), Some((Done, false)));
        assert_eq!(typed(codex, b"\r", at(11)), None);
        assert_eq!(typed(done, b"\r", at(41)), done);
    }
}
