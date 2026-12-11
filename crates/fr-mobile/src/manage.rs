//! 会话的「⋯」（不自动休眠、归档、结束并删除）、归档（继续、删除）、主机页（停用、移除）。和电脑版
//! 右键菜单、归档页做的是同样的请求。

use std::path::Path;

use fr_core::i18n::tr;
use fr_core::protocol::{SessionStart, TermLaunch, TermOpen};
use fr_core::task;

use crate::app::{Core, CoreError};
use crate::hosts::Config;
use crate::ssh::runtime;

fn failed(reason: &str) -> CoreError {
    CoreError::Failed {
        reason: reason.to_string(),
    }
}

/// 会话的「⋯」里有什么。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SessionActions {
    /// 跑着 AI 程序（有「不自动休眠」）
    pub ai: bool,
    pub no_sleep: bool,
}

/// 主机页。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct HostDetail {
    pub name: String,
    pub address: String,
    pub user: String,
    /// 主机密钥的指纹（SHA256）
    pub host_key: String,
    /// 跳板机的名称或地址；没设是空的
    pub jump: String,
    pub enabled: bool,
    /// 连着时主机上 kuaid 的版本
    pub kuaid: String,
}

#[uniffi::export]
impl Core {
    pub fn session_actions(&self, host: String, session: String) -> SessionActions {
        let sleeps = self
            .inner
            .conn_of(&host)
            .is_some_and(|conn| conn.can(fr_core::protocol::CAP_TERM_SLEEP));
        self.inner
            .read_board(&host, |board| {
                board.info(&session).map(|info| SessionActions {
                    // 和电脑版一样：对话会话、跑着 AI 程序的终端、休眠了的
                    ai: sleeps
                        && (info.agent.is_some()
                            || info.slept.is_some()
                            || matches!(
                                fr_core::session_state::kind_of_info(info),
                                fr_core::session_state::Kind::Agent(_)
                            )),
                    no_sleep: info.no_sleep,
                })
            })
            .flatten()
            .unwrap_or(SessionActions {
                ai: false,
                no_sleep: false,
            })
    }

    /// 不自动休眠（`on`）或者恢复默认。
    pub fn set_no_sleep(&self, host: String, session: String, on: bool) -> Result<(), CoreError> {
        let conn = self.live(&host)?;
        Ok(runtime().block_on(conn.session_no_sleep(&session, on))?)
    }

    /// 归档：存下最后的画面再结束，之后在「已归档」里能看、能继续。
    pub fn archive_session(&self, host: String, session: String) -> Result<(), CoreError> {
        let conn = self.live(&host)?;
        let name = self
            .inner
            .read_board(&host, |board| {
                board.info(&session).map(|info| info.name.clone())
            })
            .flatten()
            .unwrap_or_default();
        runtime().block_on(conn.term_archive(&session, &name))?;
        Ok(())
    }

    /// 结束并删除，不留归档。
    pub fn end_session(&self, host: String, session: String) -> Result<(), CoreError> {
        let conn = self.live(&host)?;
        Ok(runtime().block_on(conn.term_close(&session))?)
    }

    pub fn delete_archive(&self, host: String, archive: String) -> Result<(), CoreError> {
        let conn = self.live(&host)?;
        Ok(runtime().block_on(conn.archive_delete(&archive))?)
    }

    /// 这条归档能不能「继续」（对话会话、记着 AI 程序会话号的终端）。
    pub fn can_continue(&self, host: String, archive: String) -> bool {
        self.inner
            .read_board(&host, |board| {
                board.archive(&archive).is_some_and(|info| {
                    info.agent.is_some()
                        || info.resume.as_deref().is_some_and(|id| {
                            fr_core::preset::resume_command(&info.program, &info.program, id)
                                .is_some()
                        })
                })
            })
            .unwrap_or(false)
    }

    /// 继续：在原目录新开一个会话接着原来的对话，返回新会话的编号。归档由 kuaid 在接上后删掉。
    pub fn continue_archive(&self, host: String, archive: String) -> Result<String, CoreError> {
        let conn = self.live(&host)?;
        let (info, presets, keys) = self
            .inner
            .read_board(&host, |board| {
                let presets = fr_core::preset::resolved(board.store());
                (board.archive(&archive).cloned(), presets, board.keys())
            })
            .ok_or_else(|| failed(tr("主机未连接")))?;
        let info = info.ok_or_else(|| failed(tr("归档已不存在")))?;
        let dir = match fr_core::session_name::split_key(&info.key).0 {
            "" => info.cwd.clone(),
            dir => dir.to_string(),
        };
        let mut taken = runtime()
            .block_on(conn.term_list())
            .map(|list| list.into_iter().map(|info| info.key).collect::<Vec<_>>())
            .unwrap_or_default();
        taken.extend(keys);
        let number = crate::start::next_number(&taken, &dir);
        let key = task::term_key(&dir, number);
        if let Some(agent) = info.agent {
            let open = fr_core::agent::Open {
                agent,
                key,
                cwd: info.cwd.clone(),
                archive: info.id.clone(),
                ..Default::default()
            };
            let opened = runtime().block_on(conn.agent_open(&open))?;
            return Ok(opened.id);
        }
        let id = info
            .resume
            .as_deref()
            .filter(|id| fr_core::claude_code::valid_session(id))
            .ok_or_else(|| failed(tr("此归档无法继续")))?;
        let start =
            fr_core::session_name::program_start(std::slice::from_ref(&info.program), &presets)
                .ok_or_else(|| failed(tr("此归档无法继续")))?;
        let command = fr_core::preset::resume_command(&info.program, &start.command, id)
            .ok_or_else(|| failed(tr("此归档无法继续")))?;
        let (cols, rows) = crate::term::last_view();
        let open = TermOpen {
            key,
            cwd: info.cwd.clone(),
            cols,
            rows,
            launch: Some(TermLaunch {
                launch: task::Launch {
                    command: command.clone(),
                    prompt: task::PromptVia::Paste,
                    prompt_flag: String::new(),
                    exits: false,
                },
                prompt: String::new(),
                repo_vars: false,
            }),
            start: Some(SessionStart { command, ..start }),
            archive: Some(info.id.clone()),
            ..Default::default()
        };
        let id = runtime().block_on(crate::start::open_term(&conn, &open))?;
        self.inner.started.lock().unwrap().insert(id.clone());
        Ok(id)
    }

    pub fn host_detail(&self, host: String) -> Option<HostDetail> {
        let config = Config::load(&self.inner.dir).ok()?;
        let found = config.hosts.iter().find(|h| h.id == host)?;
        let host_key = crate::ssh::parse_public_key(&found.hop.host_key)
            .map(|key| key.fingerprint(Default::default()).to_string())
            .unwrap_or_default();
        let jump = config
            .jump
            .as_ref()
            .map(|jump| jump.address.clone())
            .unwrap_or_default();
        let kuaid = self
            .inner
            .conn_of(&host)
            .map(|conn| conn.hello.build.clone())
            .unwrap_or_default();
        Some(HostDetail {
            name: found.name.clone(),
            address: match found.hop.port {
                22 => found.hop.address.clone(),
                port => format!("{}:{port}", found.hop.address),
            },
            user: found.hop.user.clone(),
            host_key,
            jump,
            enabled: found.enabled,
            kuaid,
        })
    }

    /// 停用（不连）或启用这台。
    pub fn set_host_enabled(&self, host: String, on: bool) -> Result<(), CoreError> {
        self.edit_hosts(&host, |config| {
            if let Some(found) = config.hosts.iter_mut().find(|h| h.id == host) {
                found.enabled = on;
            }
        })
    }

    /// 从手机上移除这台（主机上的会话不受影响）。
    pub fn remove_host(&self, host: String) -> Result<(), CoreError> {
        self.edit_hosts(&host, |config| config.hosts.retain(|h| h.id != host))
    }

    /// 此手机的名称（添加主机时填的）。
    pub fn phone_name(&self) -> String {
        std::fs::read_to_string(self.inner.dir.join(NAME_FILE))
            .map(|name| name.trim().to_string())
            .unwrap_or_default()
    }
}

/// 此手机的名称存在这里
pub(crate) const NAME_FILE: &str = "phone-name.txt";

pub(crate) fn save_name(dir: &Path, name: &str) {
    let _ = std::fs::write(dir.join(NAME_FILE), name);
}

impl Core {
    /// 连着的这台。
    fn live(&self, host: &str) -> Result<std::sync::Arc<fr_channel::Connection>, CoreError> {
        self.inner
            .conn_of(host)
            .ok_or_else(|| failed(tr("主机未连接")))
    }

    /// 改这一台、存盘、只重连它。
    fn edit_hosts(&self, host: &str, edit: impl FnOnce(&mut Config)) -> Result<(), CoreError> {
        let mut config = Config::load(&self.inner.dir)?;
        edit(&mut config);
        config.save(&self.inner.dir)?;
        self.restart(Some(host))
    }
}
