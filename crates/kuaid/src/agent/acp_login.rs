//! ACP 程序要先登录（`session/new` 回 `auth_required`，-32000）时，在 Kuai 里登录：
//!
//! - 程序在 `initialize` 里列的登录方式成一张卡片，桌面端、手机端都能点。驱动还没起来，回答经
//!   [`Sink::ask_while_starting`] 交回启动的线程。
//! - 程序自己办的（`type: agent`，没写的也算）：发 `authenticate`，程序自己去登录（开浏览器、读环境
//!   变量、问它自己的服务），回了就在这条连接上再开会话。最多等 [`LOGIN_WAIT`]。
//! - 要在终端里办的（[`Terminal`]）：照规范不发 `authenticate`。要运行的命令先写在卡片上，人点了才
//!   开一个 Kuai 终端替人输入；命令运行完（终端里的 shell 又闲下来）自己接着往下走，不用回来点。
//!   规范说登录完要重新连接：程序重新启动、重新 `initialize`，再开会话。规范还说退出码是零才算登录
//!   成功：终端是给人用的 shell，拿不到退出码，改成看重新启动的程序还说不说要登录，还说就再出卡片。
//!   开不了终端的，卡片上写要运行的命令。
//! - 「已登录」：人在别处登录过了，程序重新启动再开会话。「取消」：会话开不成，报程序列的登录方式。

use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use fr_core::agent::{Ask, AskKind, Choice, ChoiceKind};
use fr_core::i18n::tr;
use serde_json::{Value, json};

use super::{Io, Sink, StartArgs};

/// 程序自己登录（`authenticate`）最多等多久：可能要人在浏览器里点
pub(super) const LOGIN_WAIT: Duration = Duration::from_secs(10 * 60);

/// 一种登录方式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Method {
    pub id: String,
    pub name: String,
    pub description: String,
    /// 在终端里办的：运行什么
    pub terminal: Option<Terminal>,
}

/// 在终端里登录时运行什么。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Terminal {
    pub run: Run,
    /// 跟在后面的参数
    pub args: Vec<String>,
    /// 多设的环境变量
    pub env: Vec<(String, String)>,
}

/// 终端里运行的是哪条命令。各家的写法不一样，都拿真程序试过：
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Run {
    /// 规范的写法（`type: terminal`）：和 ACP 连接同一条命令，后面跟上登录方式的参数。Kimi Code CLI、
    /// OpenCode 是 `--login`，要跟在 `kimi acp`、`opencode acp` 后面（`kimi --login` 没有这个选项）
    Whole,
    /// Qwen Code 的写法（`_meta.type`、`_meta.args`）：程序本身跟上参数，不带 ACP 命令里的参数
    /// （`qwen --auth-type=openai` 是登录的界面，`qwen --acp --auth-type=openai` 还是等着 ACP 的消息）
    Program,
    /// 登录方式自己给了程序（`_meta.terminal-auth.command`，规范之前的写法，Copilot CLI 这样）
    Given(String),
}

impl Terminal {
    /// 在 `shell` 里输入的那一行；`command` 是会话的 ACP 命令。拼不了的（参数、环境变量在这种 shell
    /// 里没有可靠写法）返回 Err(拼不了的那一个)。
    pub fn line(&self, command: &str, shell: fr_core::task::Shell) -> Result<String, String> {
        let own = || shell.rerun_line(command, &self.env, &self.args);
        match &self.run {
            Run::Whole => {
                let mut args = fr_core::task::program_args(command);
                args.extend(self.args.iter().cloned());
                shell.rerun_line(command, &self.env, &args)
            }
            Run::Program => own(),
            // 给的就是会话的程序（只写了程序名）：用会话的写法（可能带路径、环境变量）
            Run::Given(program)
                if program.trim().is_empty()
                    || program.trim() == fr_core::preset::program_of(command) =>
            {
                own()
            }
            // 给的是路径：原样当一个词，按 shell 的规矩加引号（路径里可能有空格）
            Run::Given(program) => {
                let mut argv = vec![program.trim().to_string()];
                argv.extend(self.args.iter().cloned());
                Ok(shell.env_prefix(&self.env)? + &shell.argv_line(&argv)?)
            }
        }
    }
}

/// 程序在 `initialize` 里列的登录方式。
pub(super) fn methods(init: &Value) -> Vec<Method> {
    (init["authMethods"].as_array().into_iter().flatten())
        .filter_map(|method| {
            let id = method["id"].as_str()?.to_string();
            let name = (method["name"].as_str())
                .filter(|name| !name.trim().is_empty())
                .unwrap_or(&id)
                .to_string();
            let words = |value: &Value| -> Vec<String> {
                (value.as_array().into_iter().flatten())
                    .filter_map(|word| word.as_str().map(str::to_string))
                    .collect()
            };
            let meta = &method["_meta"];
            // 规范的写法优先：Kimi Code CLI 两种都写了，`_meta.terminal-auth` 是给老客户端的
            let terminal = if method["type"] == "terminal" {
                Some(Terminal {
                    run: Run::Whole,
                    args: words(&method["args"]),
                    env: env_of(&method["env"]),
                })
            } else if meta["type"] == "terminal" {
                Some(Terminal {
                    run: Run::Program,
                    args: words(&meta["args"]),
                    env: env_of(&meta["env"]),
                })
            } else if meta["terminal-auth"].is_object() {
                let auth = &meta["terminal-auth"];
                Some(Terminal {
                    run: Run::Given(auth["command"].as_str().unwrap_or_default().to_string()),
                    args: words(&auth["args"]),
                    env: env_of(&auth["env"]),
                })
            } else {
                None
            };
            Some(Method {
                id,
                name,
                description: method["description"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                terminal,
            })
        })
        .collect()
}

/// 登录方式给的环境变量：规范里是「名字: 值」的表；协议里别处（MCP 服务）写成一列 `{name, value}`，
/// 也认。
fn env_of(value: &Value) -> Vec<(String, String)> {
    let text = |value: &Value| value.as_str().map(str::to_string);
    match value {
        Value::Object(map) => (map.iter())
            .filter_map(|(name, value)| Some((name.clone(), text(value)?)))
            .collect(),
        Value::Array(list) => (list.iter())
            .filter_map(|one| Some((text(&one["name"])?, text(&one["value"])?)))
            .collect(),
        _ => Vec::new(),
    }
}

/// 终端里输入的那一行，按主机上开的终端用的 shell 拼。拼不了的是 Err(给人看的原因)。
fn line_of(terminal: &Terminal, start: &StartArgs) -> Result<String, String> {
    let shell = crate::tasks::shell_kind(&[]);
    terminal.line(&start.command, shell).map_err(|word| {
        fr_core::tf!(
            "此登录方式的命令无法在此主机的 shell 中输入（{word}）。",
            word = word
        )
    })
}

/// 登录办成了，接着怎么开会话。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Done {
    /// 程序自己办的（`authenticate` 回了）：就在这条连接上再开会话
    Here,
    /// 在终端里、在别处登录的：程序重新启动、重新握手，再开会话
    Restart,
}

/// 卡片上「已登录」的编号
const DONE: &str = "kuai-login-done";
/// 卡片上「取消」的编号
const NO: &str = "kuai-login-no";

/// 问人怎么登录，照选的办。登录好了（该再开会话了，怎么开见 [`Done`]）是 Ok；人不登录、会话关了
/// 是 Err。
pub(super) fn login(
    sink: &Sink,
    io: &mut Io,
    killer: &fr_core::exec::Killer,
    methods: &[Method],
    start: &StartArgs,
    name: &str,
    again: bool,
) -> Result<Done> {
    let mut note = match again {
        true => tr("程序仍要求登录。").to_string(),
        false => String::new(),
    };
    // 终端里正在运行的登录命令：运行完了自己接着往下走
    let mut running: Option<super::super::LoginTerm> = None;
    loop {
        let ask = Ask {
            // 每张卡片一个新编号：重新连接后再问的不和前面答过的撞
            id: format!("login-{}", sink.local_id()),
            item: String::new(),
            kind: AskKind::Approve {
                title: fr_core::tf!("{name} 需要登录", name = name),
                detail: detail(methods, start, &note),
                choices: choices(methods, running.is_some()),
                custom: true,
            },
        };
        let id = ask.id.clone();
        let answers = sink.ask_while_starting(ask).context(tr("会话已结束"))?;
        let answer = loop {
            match answers.recv_timeout(Duration::from_millis(500)) {
                Ok(answer) => break Some(answer),
                Err(RecvTimeoutError::Timeout) if !sink.closed() => {
                    if running.as_ref().is_some_and(|term| (term.done)()) {
                        // 没人点：卡片收掉
                        sink.answered(&id);
                        break None;
                    }
                }
                Err(_) => {
                    sink.done_asking_while_starting();
                    bail!(tr("会话已结束"));
                }
            }
        };
        sink.done_asking_while_starting();
        let Some(answer) = answer else {
            return Ok(Done::Restart);
        };
        if answer.choice == DONE {
            return Ok(Done::Restart);
        }
        let Some(method) = methods.iter().find(|method| method.id == answer.choice) else {
            bail!("{}\n{}", tr("未登录，无法开始会话。"), io.auth_hint);
        };
        match &method.terminal {
            None => {
                super::notice(
                    sink,
                    fr_core::tf!("正在使用 {method} 登录…", method = method.name.clone()),
                );
                let hold = io.hold.clone();
                let done = super::within_for(killer, LOGIN_WAIT, &hold, || {
                    io.call("authenticate", json!({ "methodId": method.id }))
                });
                match done {
                    Ok(_) => return Ok(Done::Here),
                    Err(err) => {
                        note = fr_core::tf!("登录失败：{err}", err = format!("{err:#}"));
                    }
                }
            }
            Some(terminal) => {
                let line = match line_of(terminal, start) {
                    Ok(line) => line,
                    Err(why) => {
                        note = why;
                        continue;
                    }
                };
                let cwd = start.cwd.to_string_lossy().to_string();
                let term_name = fr_core::tf!("登录 {name}", name = name);
                let opened = super::super::term_opener()
                    .context(tr("无法在此打开终端"))
                    .and_then(|open| open(&cwd, &line, &term_name));
                note = match opened {
                    Ok(term) => {
                        let note = fr_core::tf!(
                            "已在终端「{term}」中运行 {line}。命令结束后将自动开始会话，也可以在登录后点击「已登录」。",
                            term = term.name.clone(),
                            line = line.clone()
                        );
                        running = Some(term);
                        note
                    }
                    Err(err) => fr_core::tf!(
                        "无法打开终端（{err}）。请在主机的终端中运行 {line}，登录后点击「已登录」。",
                        err = format!("{err:#}"),
                        line = line.clone()
                    ),
                };
            }
        }
    }
}

/// 卡片上的说明：每种登录方式一行，在终端里办的写上要运行的命令（点之前就看得到运行什么），后面
/// 是上一步怎么样了。
fn detail(methods: &[Method], start: &StartArgs, note: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    for method in methods {
        lines.push(match method.description.trim() {
            "" => format!("- {}", method.name),
            description => format!("- {}：{description}", method.name),
        });
        if let Some(Ok(line)) = (method.terminal.as_ref()).map(|terminal| line_of(terminal, start))
        {
            lines.push(format!(
                "  {}",
                fr_core::tf!("在终端中运行：{line}", line = line)
            ));
        }
    }
    if !note.is_empty() {
        lines.push(String::new());
        lines.push(note.to_string());
    }
    lines.join("\n")
}

/// 卡片上的按钮，第一个是主按钮：还没开始登录时是第一种登录方式；终端里正在运行登录命令时
/// （`running`）是「已登录」。
fn choices(methods: &[Method], running: bool) -> Vec<Choice> {
    let mut choices: Vec<Choice> = methods
        .iter()
        .map(|method| Choice {
            id: method.id.clone(),
            kind: ChoiceKind::Other,
            label: match method.terminal {
                Some(_) => fr_core::tf!("在终端中登录：{name}", name = method.name.clone()),
                None => method.name.clone(),
            },
        })
        .collect();
    let done = Choice {
        id: DONE.into(),
        kind: ChoiceKind::Allow,
        label: tr("已登录").to_string(),
    };
    match running {
        true => choices.insert(0, done),
        false => choices.push(done),
    }
    choices.push(Choice {
        id: NO.into(),
        kind: ChoiceKind::Deny,
        label: tr("取消").to_string(),
    });
    choices
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::task::Shell;

    /// 四个真程序在 `initialize` 里报的登录方式（Kimi Code CLI 2.9.1、Qwen Code 0.29.10、Copilot CLI
    /// 1.0.125、OpenCode 2.5.1，路径改短了）：各自在终端里运行什么。
    #[test]
    fn 各家真程序的登录方式_终端里运行的命令() {
        let line = |command: &str, auth: Value| -> String {
            let methods = methods(&json!({ "authMethods": [auth] }));
            let terminal = methods[0].terminal.clone().expect("在终端里办的");
            terminal.line(command, Shell::Posix).unwrap()
        };
        // Kimi：规范的写法和老的 `_meta.terminal-auth` 都写了，照规范的。`--login` 是 `kimi acp` 的
        // 选项，`kimi --login` 没有这个选项
        let kimi = json!({
            "id": "login", "type": "terminal", "name": "Login with Kimi account",
            "args": ["--login"], "env": {},
            "_meta": { "terminal-auth": {
                "type": "terminal", "label": "Login with Kimi account",
                "command": "/opt/kimi/bin/kimi", "args": ["login"], "env": {},
            } },
        });
        assert_eq!(line("kimi acp", kimi.clone()), "kimi acp --login");
        // 预设里的写法照带：路径、环境变量
        assert_eq!(
            line("KIMI_HOME=~/k '/opt/my kimi/kimi' acp", kimi),
            "KIMI_HOME=~/k '/opt/my kimi/kimi' acp --login"
        );
        // OpenCode：也是规范的写法
        let opencode = json!({
            "id": "opencode-login", "name": "Login with opencode", "type": "terminal",
            "args": ["--login"],
        });
        assert_eq!(line("opencode acp", opencode), "opencode acp --login");
        // Qwen Code：写在 `_meta` 里，程序本身跟上参数（带上 `--acp` 的话它还是等 ACP 的消息）
        let qwen = json!({
            "id": "openai", "name": "Use OpenAI API key",
            "_meta": { "type": "terminal", "args": ["--auth-type=openai"] },
        });
        assert_eq!(line("qwen --acp", qwen), "qwen --auth-type=openai");
        // Copilot CLI：自己给了程序的路径（里面有空格的要加引号）
        let copilot = |command: &str| {
            json!({
                "id": "copilot-login", "name": "Log in with Copilot CLI",
                "_meta": { "terminal-auth": {
                    "command": command, "args": ["login"], "label": "Copilot Login",
                } },
            })
        };
        assert_eq!(
            line("copilot --acp", copilot("/opt/copilot/copilot")),
            "/opt/copilot/copilot login"
        );
        assert_eq!(
            line("copilot --acp", copilot("/opt/my tools/copilot")),
            "'/opt/my tools/copilot' login"
        );
        // 给的就是会话的程序名：用预设里的写法
        assert_eq!(
            line("GH_HOST=x ~/bin/copilot --acp", copilot("copilot")),
            "GH_HOST=x ~/bin/copilot login"
        );
    }

    #[test]
    fn 登录方式给的环境变量_两种写法都认_拼不了的说出来() {
        let terminal = |auth: Value| {
            methods(&json!({ "authMethods": [auth] }))[0]
                .terminal
                .clone()
                .unwrap()
        };
        let map = terminal(json!({
            "id": "a", "type": "terminal", "args": ["login"], "env": { "MODE": "device code" },
        }));
        assert_eq!(
            map.line("fake acp", Shell::Posix).unwrap(),
            "MODE='device code' fake acp login"
        );
        assert_eq!(
            map.line("fake acp", Shell::PowerShell).unwrap(),
            "$env:MODE='device code'; fake acp login"
        );
        let list = terminal(json!({
            "id": "a", "type": "terminal",
            "env": [{ "name": "MODE", "value": "x" }],
        }));
        assert_eq!(list.env, [("MODE".to_string(), "x".to_string())]);
        // cmd 里没有可靠写法的参数：不拼，说是哪一个
        let odd = terminal(json!({ "id": "a", "type": "terminal", "args": ["100%"] }));
        assert_eq!(odd.line("fake acp", Shell::Cmd), Err("100%".to_string()));
        // 程序自己办的：不是在终端里办的
        let agent = methods(&json!({ "authMethods": [{ "id": "a", "type": "agent" }] }));
        assert_eq!(agent[0].terminal, None);
    }
}
