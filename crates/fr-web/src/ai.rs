//! 「管理此主机 → AI 程序」（同电脑版 `fr-app/src/programs_page.rs`）：主机上各家 AI 程序装了哪个版本、
//! 能不能更新、登录了没有；预设用的别的配置目录列在下面。安装、更新、登录都是在临时目录开一个终端
//! 运行程序表里的命令。

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::program::Program;
use fr_core::programs::{Home, Login, Programs, install_for};
use fr_core::protocol::SessionStart;
use fr_core::tf;
use serde::Serialize;

use crate::board::Board;
use crate::presets::{IconView, icon_view};
use crate::start::{Call, term_call};

/// 「登录」那一格：`kind` 是 `yes`（后面是账号、订阅）、`no`、空的（不知道，不写）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LoginView {
    pub kind: &'static str,
    pub who: String,
}

fn login_view(login: Login, account: &str, plan: &str) -> LoginView {
    match login {
        Login::Unknown => LoginView {
            kind: "",
            who: String::new(),
        },
        Login::No => LoginView {
            kind: "no",
            who: String::new(),
        },
        Login::Yes => LoginView {
            kind: "yes",
            who: [account, plan]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" · "),
        },
    }
}

/// 一个按钮：做什么（终端的名字）、运行的命令。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Action {
    pub name: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HomeRow {
    pub dir: String,
    /// 用它的预设（「、」连着）
    pub presets: String,
    pub exists: bool,
    pub login: LoginView,
    pub sign_in: Option<Action>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProgramRow {
    pub id: String,
    pub name: String,
    pub icon: IconView,
    /// 装的版本；没装是空的
    pub version: String,
    /// 有新版本时是新版本
    pub latest: Option<String>,
    pub login: LoginView,
    pub install: Option<Action>,
    pub update: Option<Action>,
    pub sign_in: Option<Action>,
    pub homes: Vec<HomeRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProgramsView {
    /// `node 22.x`；没有 node 是空的
    pub node: String,
    pub rows: Vec<ProgramRow>,
}

/// `program`：这家在这台主机上的定义（[`Program::on`]）。
fn home_row(program: Program, home: &Home) -> HomeRow {
    let name = program.name;
    let sign_in = (home.login != Login::Yes)
        .then_some(())
        .and(program.setup.login)
        .zip(program.config_env)
        .map(|(login, var)| Action {
            name: tf!("登录 {program}", program = name),
            command: format!("{} {login}", fr_core::task::env_word(var, &home.dir)),
        });
    HomeRow {
        dir: home.dir.clone(),
        presets: home.presets.join(tr("、")),
        exists: home.exists,
        login: match home.exists {
            true => login_view(home.login, &home.account, &home.plan),
            false => LoginView {
                kind: "",
                who: String::new(),
            },
        },
        sign_in,
    }
}

/// 主机 `host` 上 `programs.status` 问来的算成表格。`windows`：它是 Windows（安装命令不一样）。
pub fn programs_view(status: &Programs, host: &str, windows: bool) -> ProgramsView {
    let rows = (status.items.iter())
        .map(|state| {
            let program = state.program.on(host).unwrap_or(state.program);
            let spec = program.spec();
            let installed = !state.version.is_empty();
            let install = (!installed)
                .then(|| install_for(host, program.bin(), windows, status.proxied))
                .flatten()
                .map(|(command, _)| Action {
                    name: tf!("安装 {program}", program = spec.name),
                    command,
                });
            let update = (state.outdated())
                .then_some(spec.setup.update)
                .flatten()
                .map(|command| Action {
                    name: tf!("更新 {program}", program = spec.name),
                    command: command.to_string(),
                });
            let sign_in = (installed && state.login == Login::No)
                .then_some(spec.setup.login)
                .flatten()
                .map(|command| Action {
                    name: tf!("登录 {program}", program = spec.name),
                    command: command.to_string(),
                });
            ProgramRow {
                id: spec.id.to_string(),
                name: spec.name.to_string(),
                icon: icon_view(spec.logo.unwrap_or_default(), None),
                version: state.version.clone(),
                latest: state.outdated().then(|| state.latest.clone()),
                login: match installed {
                    true => login_view(state.login, &state.account, &state.plan),
                    false => login_view(Login::Unknown, "", ""),
                },
                install,
                update,
                sign_in,
                homes: state
                    .homes
                    .iter()
                    .map(|home| home_row(program, home))
                    .collect(),
            }
        })
        .collect();
    ProgramsView {
        node: match status.node.is_empty() {
            true => String::new(),
            false => format!("node {}", status.node),
        },
        rows,
    }
}

impl Board {
    /// 在 `dir`（临时目录）开终端运行 `program` 的安装、更新、登录命令要调的 `term.open`：会话用
    /// `name` 和程序的图标。
    pub fn program_run(
        &self,
        dir: &str,
        program: &str,
        name: &str,
        command: &str,
        listed: Vec<String>,
        (cols, rows): (u16, u16),
    ) -> Result<Call> {
        let icon = fr_core::program::Program::by_id(program)
            .and_then(|program| program.spec().logo)
            .unwrap_or_default();
        let start = SessionStart {
            name: name.to_string(),
            command: command.to_string(),
            icon: icon.to_string(),
            hue: None,
            chat: false,
            term: true,
            runner: None,
        };
        Ok(term_call(self, dir, Some(start), listed, cols, rows))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::program::Program;
    use fr_core::programs::State;

    #[test]
    fn 没装的给安装_旧的给更新_没登录的给登录() {
        let state = |version: &str, latest: &str, login| State {
            program: Program::CLAUDE,
            version: version.into(),
            latest: latest.into(),
            login,
            ..State::default()
        };
        let status = Programs {
            node: "22.1.0".into(),
            items: vec![
                state("", "", Login::Unknown),
                state("1.0.0", "1.2.0", Login::No),
                state("1.2.0", "1.2.0", Login::Yes),
            ],
            proxied: false,
        };
        let view = programs_view(&status, "", false);
        assert_eq!(view.node, "node 22.1.0");
        let [missing, old, fine] = view.rows.as_slice() else {
            panic!()
        };
        assert!(missing.install.is_some() && missing.login.kind.is_empty());
        assert_eq!(old.latest.as_deref(), Some("1.2.0"));
        assert!(old.update.is_some() && old.sign_in.is_some());
        assert!(fine.update.is_none() && fine.sign_in.is_none() && fine.latest.is_none());
        assert_eq!(fine.login.kind, "yes");
    }
}
