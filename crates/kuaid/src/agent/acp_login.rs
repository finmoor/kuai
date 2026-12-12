//! ACP 程序要先登录（`session/new` 回 `auth_required`，-32000）时，在 Kuai 里登录：
//!
//! - 程序在 `initialize` 里列的登录方式成一张卡片，桌面端、手机端都能点。驱动还没起来，回答经
//!   [`Sink::ask_while_starting`] 交回启动的线程。
//! - 程序自己办的（`type: agent`，没写的也算）：发 `authenticate`，程序自己去登录（开浏览器、读环境
//!   变量、问它自己的服务），回了就再开会话。最多等 [`LOGIN_WAIT`]。
//! - 要在终端里办的（`type: terminal`；Qwen Code 写在 `_meta.type`、`_meta.args`，Copilot CLI 写在
//!   `_meta.terminal-auth`）：开一个 Kuai 终端，替人输入「程序 参数…」，人在终端里登录完回来点「登录
//!   好了」，再开会话。开不了终端的，卡片上写要运行的命令。
//! - 「登录好了」：人在别处登录过了，直接再开会话。拒绝：会话开不成，报程序列的登录方式。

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
    /// 在终端里办：跟在程序后面的参数（Copilot CLI 另给了程序的，见 `program`）
    pub terminal: Option<Vec<String>>,
    /// 终端里运行的程序：Copilot CLI 的 `_meta.terminal-auth.command`；空的用会话的程序
    pub program: String,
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
            let (terminal, program) = if method["type"] == "terminal" {
                (Some(words(&method["args"])), String::new())
            } else if meta["type"] == "terminal" {
                (Some(words(&meta["args"])), String::new())
            } else if meta["terminal-auth"].is_object() {
                let auth = &meta["terminal-auth"];
                let program = auth["command"].as_str().unwrap_or_default().to_string();
                (Some(words(&auth["args"])), program)
            } else {
                (None, String::new())
            };
            Some(Method {
                id,
                name,
                description: method["description"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                terminal,
                program,
            })
        })
        .collect()
}

/// 卡片上「登录好了」的编号
const DONE: &str = "kuai-login-done";
/// 卡片上「不登录」的编号
const NO: &str = "kuai-login-no";

/// 问人怎么登录，照选的办。登录好了（该再开会话了）是 Ok；人不登录、会话关了是 Err。
pub(super) fn login(
    sink: &Sink,
    io: &mut Io,
    killer: &fr_core::exec::Killer,
    methods: &[Method],
    start: &StartArgs,
    name: &str,
    again: bool,
) -> Result<()> {
    let mut note = match again {
        true => tr("程序还是说要先登录。").to_string(),
        false => String::new(),
    };
    let mut round = 0;
    loop {
        round += 1;
        let ask = Ask {
            id: format!("login{round}"),
            item: String::new(),
            kind: AskKind::Approve {
                title: fr_core::tf!("{name} 要先登录", name = name),
                detail: detail(methods, &note),
                choices: choices(methods),
            },
        };
        let answers = sink.ask_while_starting(ask).context(tr("会话已结束"))?;
        let answer = loop {
            match answers.recv_timeout(Duration::from_millis(500)) {
                Ok(answer) => break answer,
                Err(RecvTimeoutError::Timeout) if !sink.closed() => continue,
                Err(_) => {
                    sink.done_asking_while_starting();
                    bail!(tr("会话已结束"));
                }
            }
        };
        sink.done_asking_while_starting();
        if answer.choice == DONE {
            return Ok(());
        }
        let Some(method) = methods.iter().find(|method| method.id == answer.choice) else {
            bail!("{}\n{}", tr("没有登录，程序开不了会话。"), io.auth_hint);
        };
        match &method.terminal {
            None => {
                super::notice(
                    sink,
                    fr_core::tf!("正在用 {method} 登录…", method = method.name.clone()),
                );
                let done = super::within_for(killer, LOGIN_WAIT, || {
                    io.call("authenticate", json!({ "methodId": method.id }))
                });
                match done {
                    Ok(_) => return Ok(()),
                    Err(err) => {
                        note = fr_core::tf!("登录没有成功：{err}", err = format!("{err:#}"));
                    }
                }
            }
            Some(args) => {
                let program = match method.program.trim() {
                    // 跟会话的程序是同一个（写的就是程序名）的，用会话的写法（可能带路径、环境变量）
                    "" => fr_core::task::program_prefix(&start.command).unwrap_or_default(),
                    word if word == fr_core::preset::program_of(&start.command) => {
                        fr_core::task::program_prefix(&start.command).unwrap_or(word)
                    }
                    word => word,
                };
                let line = match args.is_empty() {
                    true => program.to_string(),
                    false => format!("{program} {}", args.join(" ")),
                };
                let cwd = start.cwd.to_string_lossy().to_string();
                let term_name = fr_core::tf!("登录 {name}", name = name);
                let opened = super::super::term_opener()
                    .context(tr("这里开不了终端"))
                    .and_then(|open| open(&cwd, program, args, &term_name));
                note = match opened {
                    Ok(term) => fr_core::tf!(
                        "已在终端「{term}」里运行 {line}。在那里登录完，回来点「登录好了」。",
                        term = term,
                        line = line.clone()
                    ),
                    Err(err) => fr_core::tf!(
                        "没能开终端（{err}）。请在主机的终端里运行 {line}，登录完回来点「登录好了」。",
                        err = format!("{err:#}"),
                        line = line.clone()
                    ),
                };
            }
        }
    }
}

/// 卡片上的说明：每种登录方式一行，后面是上一步怎么样了。
fn detail(methods: &[Method], note: &str) -> String {
    let mut lines: Vec<String> = methods
        .iter()
        .map(|method| match method.description.trim() {
            "" => format!("- {}", method.name),
            description => format!("- {}：{description}", method.name),
        })
        .collect();
    if !note.is_empty() {
        lines.push(String::new());
        lines.push(note.to_string());
    }
    lines.join("\n")
}

fn choices(methods: &[Method]) -> Vec<Choice> {
    let mut choices: Vec<Choice> = methods
        .iter()
        .map(|method| Choice {
            id: method.id.clone(),
            kind: ChoiceKind::Other,
            label: match method.terminal {
                Some(_) => fr_core::tf!("在终端里登录：{name}", name = method.name.clone()),
                None => method.name.clone(),
            },
        })
        .collect();
    choices.push(Choice {
        id: DONE.into(),
        kind: ChoiceKind::Allow,
        label: tr("登录好了").to_string(),
    });
    choices.push(Choice {
        id: NO.into(),
        kind: ChoiceKind::Deny,
        label: tr("不登录").to_string(),
    });
    choices
}
