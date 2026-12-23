//! 会话的「⋯」（不自动休眠、归档、结束并删除）、归档（继续、删除）、主机页（电脑可以移除；经它连接的
//! 主机在电脑版中管理）。和电脑版右键菜单、归档页做的是同样的请求。

use std::path::Path;
use std::sync::Arc;

use fr_channel::TermItem;
use fr_core::i18n::tr;
use fr_core::protocol::{ARCHIVE_TERM, CAP_HANDOFF, SessionStart, TermLaunch, TermOpen};
use fr_core::task;
use fr_front::remote::RemoteRow;
use futures::StreamExt as _;

use crate::app::{Core, CoreError, HUB};
use crate::hosts::{Config, HopConfig};
use crate::ssh::runtime;
use crate::term::{Shared, TermHandle, TermListener};

fn failed(reason: &str) -> CoreError {
    CoreError::Failed {
        reason: reason.to_string(),
    }
}

/// 会话的「⋯」里有什么。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SessionActions {
    /// 「不自动休眠」：列的话勾没勾着（见 [`fr_core::session_state::SleepItems`]）
    pub no_sleep: Option<bool>,
    /// 「休眠」
    pub sleep: bool,
    /// 「继续」（休眠了的终端）
    pub wake: bool,
    /// 会话所在的仓库或目录（「查看改动」看它）；临时会话是空的
    pub dir: String,
    /// 「导出对话」（[`fr_core::export::exportable`]）
    pub exports: bool,
    /// 「转交」：连着对话（和显示成终端还是对话无关），主机认得转交
    pub handoff: bool,
}

/// 主机页。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct HostDetail {
    pub name: String,
    pub address: String,
    pub user: String,
    /// 主机密钥的指纹（SHA256）；经电脑连接的主机由电脑核对，是空的
    pub host_key: String,
    /// 跳板机的地址；没设、经电脑连接的主机是空的
    pub jump: String,
    /// 是手机登录的那台电脑
    pub hub: bool,
    /// 经电脑连接的主机：电脑的名称；电脑自己是空的
    pub via: String,
    /// 连着时主机上 kuaid 的版本
    pub kuaid: String,
    /// 连着时这次连上用了多久（「用时 1.2 秒」）；不知道是空的
    pub took: String,
    /// 不经 SSH 的（插件的接入方式）：接入方式、填了的各格，代替地址和用户名
    pub rows: Vec<RemoteRow>,
}

#[uniffi::export]
impl Core {
    pub fn session_actions(&self, host: String, session: String) -> SessionActions {
        let conn = self.inner.conn_of(&host);
        let can = |cap: &str| conn.as_ref().is_some_and(|conn| conn.can(cap));
        self.inner
            .read_board(&host, |board| {
                board.info(&session).map(|info| {
                    let sleep = fr_core::session_state::sleep_items(info, can);
                    SessionActions {
                        no_sleep: sleep.no_sleep,
                        sleep: sleep.sleep,
                        wake: sleep.wake,
                        dir: match fr_core::session_name::split_key(&info.key).0 {
                            path if fr_core::protocol::is_session_dir(path) => String::new(),
                            path => path.to_string(),
                        },
                        exports: fr_core::export::exportable(
                            info.talk.is_some(),
                            info.slept.as_ref(),
                        ),
                        handoff: can(CAP_HANDOFF)
                            && (info.talk.is_some()
                                || info.slept.as_ref().is_some_and(|slept| slept.switches())),
                    }
                })
            })
            .flatten()
            .unwrap_or(SessionActions {
                no_sleep: None,
                sleep: false,
                wake: false,
                dir: String::new(),
                exports: false,
                handoff: false,
            })
    }

    /// 不自动休眠（`on`）或者恢复默认。
    pub fn set_no_sleep(&self, host: String, session: String, on: bool) -> Result<(), CoreError> {
        let conn = self.live(&host)?;
        Ok(runtime().block_on(conn.session_no_sleep(&session, on))?)
    }

    /// 恢复休眠的终端（不带输入）。
    pub fn wake_session(&self, host: String, session: String) -> Result<(), CoreError> {
        let conn = self.live(&host)?;
        Ok(runtime().block_on(conn.term_wake(&session))?)
    }

    /// 马上休眠：结束程序、留下会话，再输入即恢复。休眠不了时错误里是原因。
    pub fn sleep_session(&self, host: String, session: String) -> Result<(), CoreError> {
        let conn = self.live(&host)?;
        Ok(runtime().block_on(conn.session_sleep(&session))?)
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

    /// 打开一条归档存下的画面（只看，能往回翻）。
    pub fn open_archive_screen(
        &self,
        host: String,
        archive: String,
        listener: Arc<dyn TermListener>,
    ) -> Result<Arc<TermHandle>, CoreError> {
        let conn = self.live(&host)?;
        let info = self
            .inner
            .read_board(&host, |board| board.archive(&archive).cloned())
            .flatten()
            .ok_or_else(|| failed(tr("归档已不存在")))?;
        let mut stream = conn.archive_view(&archive);
        let bytes = runtime().block_on(async {
            let mut bytes = Vec::new();
            while let Some(item) = stream.next().await {
                match item? {
                    TermItem::Output(chunk) => bytes.extend_from_slice(&chunk),
                    TermItem::Exited(_) | TermItem::Lagging => break,
                    _ => {}
                }
            }
            anyhow::Ok(bytes)
        })?;
        // 0 是没记大小的旧归档：那时的终端多半是这么大
        let (cols, rows) = match (info.cols, info.rows) {
            (0, _) | (_, 0) => (120, 36),
            size => size,
        };
        let id = format!("{ARCHIVE_TERM}{archive}");
        let shared = Shared::still(&id, cols, rows, &bytes, listener);
        shared.link_as(conn, &info.program, &crate::app::root_of(&info.key));
        Ok(Arc::new(TermHandle { shared }))
    }

    /// 这条归档能不能「继续」（记着 AI 程序会话号的）。
    pub fn can_continue(&self, host: String, archive: String) -> bool {
        self.inner
            .read_board(&host, |board| {
                board.archive(&archive).is_some_and(|info| {
                    info.resume.as_deref().is_some_and(|id| {
                        fr_core::preset::resume_command(&info.program, &info.program, id).is_some()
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
        let id = info
            .resume
            .as_deref()
            .filter(|id| fr_core::claude_code::valid_session(id))
            .ok_or_else(|| failed(tr("此归档无法继续")))?;
        let start = (info.resume_start(&presets)).ok_or_else(|| failed(tr("此归档无法继续")))?;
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
        Ok(runtime().block_on(crate::start::open_term(&conn, &open))?)
    }

    pub fn host_detail(&self, host: String) -> Option<HostDetail> {
        let kuaid = self
            .inner
            .conn_of(&host)
            .map(|conn| conn.hello.version.clone())
            .unwrap_or_default();
        let took = (self.inner.took_ms(&host))
            .map(|ms| {
                fr_core::tf!(
                    "用时 {time}",
                    time = fr_core::agent_view::duration_label(ms)
                )
            })
            .unwrap_or_default();
        let rows = self.inner.origin(&host).rows;
        self.inner.with_hosts(|config, servers| {
            let hub = config.hub.as_ref()?;
            if host == HUB {
                let host_key = crate::ssh::parse_public_key(&hub.hop.host_key)
                    .map(|key| key.fingerprint(Default::default()).to_string())
                    .unwrap_or_default();
                return Some(HostDetail {
                    name: hub.name.clone(),
                    address: hub.hop.shown(),
                    user: hub.hop.user.clone(),
                    host_key,
                    jump: (config.jump.as_ref()).map_or_else(String::new, HopConfig::shown),
                    hub: true,
                    via: String::new(),
                    kuaid,
                    took,
                    rows,
                });
            }
            let server = servers.iter().find(|server| server.id == host)?;
            // 电脑上 ssh 的目标：`~/.ssh/config` 里的别名照原样显示
            let target = fr_core::ssh::Target::parse(&server.destination);
            let address = match target.port.as_str() {
                "" | "22" => target.host,
                port => format!("{}:{port}", target.host),
            };
            Some(HostDetail {
                name: server.name.clone(),
                address,
                user: target.user,
                host_key: String::new(),
                jump: String::new(),
                hub: false,
                via: hub.name.clone(),
                kuaid,
                took,
                rows,
            })
        })
    }

    /// 从手机上移除电脑和经它连接的主机（主机上的会话不受影响）。之后要重新扫码添加。
    pub fn remove_host(&self, host: String) -> Result<(), CoreError> {
        if host != HUB {
            return Err(failed(tr("请在电脑版中管理此主机")));
        }
        let mut config = Config::load(&self.inner.dir)?;
        config.hub = None;
        config.jump = None;
        config.save(&self.inner.dir)?;
        self.restart()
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
    pub(crate) fn live(
        &self,
        host: &str,
    ) -> Result<std::sync::Arc<fr_channel::Connection>, CoreError> {
        self.inner
            .conn_of(host)
            .ok_or_else(|| failed(tr("主机未连接")))
    }
}
