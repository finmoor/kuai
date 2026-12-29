//! 「管理此主机 → 常驻进程」（同电脑版 `fr-tasks/src/tasks/daemon.rs`、`fr-ui/src/proxy.rs`）：运行了多久、几个
//! 终端和定时任务、主机时间；开机时启动；Windows 密码（只看，设置要在主机上提权）；AI 工作时阻止睡眠；
//! 休眠闲置的 AI 会话；代理。网页就跑在这个常驻进程上，所以没有「重启」。

use fr_core::i18n::tr;
use fr_core::protocol::{DaemonStatus, LogonState};
use fr_core::proxy::Proxy;
use fr_core::store::{Op, QUOTA_CHOICES, every_text, sleep_text};
use fr_core::tf;
use serde::Serialize;

use crate::board::Board;

/// 休眠的时长能选的（分钟）。
const SLEEP_CHOICES: [u32; 7] = [15, 30, 60, 120, 240, 360, 720];

/// 一行状态：`tone` 是 `ok`、`warn`、`mut`（颜色）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Line {
    pub text: String,
    pub tone: &'static str,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DaemonView {
    /// 「已运行 3 小时 · 4 个终端 · 2 个启用的定时任务 · 14:05（UTC+8）」；还没问到是空的
    pub facts: String,
    /// 常驻进程经 SSH 拉起、终端进不了目录联接（Windows）
    pub guarded: bool,
    pub autostart_title: String,
    pub autostart_text: String,
    pub autostart_on: bool,
    /// 主机能改开机时启动
    pub autostart_usable: bool,
    pub autostart_error: String,
    /// 没开、有启用的定时任务时的提醒
    pub autostart_warn: Option<String>,
    /// Windows 密码的状态（主机报了才有）：`未设置`、`已保存`、`已失效`；失效时带提醒
    pub logon: Option<Line>,
    pub logon_warn: Option<String>,
    /// 阻止睡眠：主机认得才有；开着、在挡的时候带一行状态
    pub awake: Option<bool>,
    pub awake_state: Option<Line>,
    /// 在通知区显示图标：Windows 主机、常驻进程在桌面上才有
    pub tray: Option<bool>,
    /// 休眠：主机认得才有
    pub sleep: Option<bool>,
    pub sleep_after: u32,
    pub sleep_text: String,
    pub sleep_choices: Vec<(u32, String)>,
    /// 代理：主机认得才有
    pub proxy: Option<ProxyView>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProxyView {
    /// 存着的（规范的写法）
    pub saved: String,
    pub opencode_standalone: bool,
    /// 存着的代理现在的情况（问到的是改之前的不算）
    pub state: Option<Line>,
    pub waiting: usize,
}

impl Board {
    /// `status`：`daemon.status` 问来的（还没问到是 None）；`host`：主机的名字；`windows`：主机是 Windows；
    /// `caps`：握手报的能力。
    pub fn daemon_view(
        &self,
        status: Option<&DaemonStatus>,
        host: &str,
        windows: bool,
        caps: &[String],
    ) -> DaemonView {
        let store = self.store();
        let can = |cap: &str| caps.iter().any(|have| have == cap);
        let facts = status
            .map(|status| {
                let now = status.clock.host_now();
                [
                    tf!(
                        "已运行 {time}",
                        time = fr_core::task_text::uptime(status.uptime)
                    ),
                    tf!("{n} 个终端", n = status.info.terms),
                    tf!("{n} 个启用的定时任务", n = status.tasks),
                    tf!(
                        "{now}（{zone}）",
                        zone = status.clock.offset_text(),
                        now = format!("{:02}:{:02}", now.hour, now.minute)
                    ),
                ]
                .join(" · ")
            })
            .unwrap_or_default();
        let logon = status.and_then(|status| status.logon.as_ref());
        // Windows 主机存了密码、任务带着开机触发器：开机就启动，不用等人登录
        let boot = logon.is_some_and(|logon| logon.state == LogonState::Saved && logon.boot);
        let (title, text) = match (windows, boot) {
            (true, true) => (tr("开机时启动"), tr("恢复定时任务，无需登录。")),
            (true, false) => (tr("登录时启动"), tr("恢复定时任务。")),
            (false, _) => (tr("开机时启动"), tr("恢复定时任务，无需 root 权限。")),
        };
        let autostart_on = status.is_some_and(|status| status.autostart == Some(true));
        let autostart_error = status.map_or(String::new(), |s| s.autostart_error.clone());
        let tasks = status.map_or(0, |status| status.tasks);
        let awake_on = !store.awake_off;
        DaemonView {
            facts,
            guarded: status
                .is_some_and(|status| status.info.guarded && status.info.session == Some(0)),
            autostart_title: title.to_string(),
            autostart_text: text.to_string(),
            autostart_on,
            autostart_usable: status.is_some_and(|status| status.autostart.is_some()),
            autostart_warn: (!autostart_on && tasks > 0 && autostart_error.is_empty()).then(|| {
                tf!(
                    "{host} 重启后，{n} 个定时任务须等待 Kuai 重连。",
                    host = host,
                    n = tasks
                )
            }),
            autostart_error,
            logon: logon.map(|logon| match logon.state {
                LogonState::None => Line {
                    text: tr("未设置").to_string(),
                    tone: "mut",
                },
                LogonState::Saved => Line {
                    text: tr("已保存").to_string(),
                    tone: "ok",
                },
                LogonState::Invalid => Line {
                    text: tr("已失效").to_string(),
                    tone: "warn",
                },
            }),
            logon_warn: logon
                .filter(|logon| logon.state == LogonState::Invalid)
                .map(|_| tr("无人登录时无法读取凭据管理器。请重新设置密码。").to_string()),
            awake: can(fr_core::protocol::CAP_AWAKE).then_some(awake_on),
            awake_state: (status.and_then(|status| status.awake.as_ref()))
                .filter(|now| now.on && awake_on)
                .and_then(|now| match (now.error.is_empty(), now.held, now.working) {
                    (false, ..) => Some(Line {
                        text: tf!("无法阻止睡眠：{err}", err = now.why()),
                        tone: "warn",
                    }),
                    (true, true, 0) => Some(Line {
                        text: tr("稍后允许睡眠").to_string(),
                        tone: "mut",
                    }),
                    (true, true, n) => Some(Line {
                        text: tf!("已阻止睡眠 · {n} 个会话正在工作", n),
                        tone: "ok",
                    }),
                    (true, false, _) => None,
                }),
            tray: (can(fr_core::protocol::CAP_TRAY)
                && status.is_some_and(|status| status.info.session.unwrap_or(0) != 0))
            .then_some(!store.tray_off),
            sleep: can(fr_core::protocol::CAP_SLEEP).then_some(!store.sleep_off),
            sleep_after: store.sleep_minutes(),
            sleep_text: tf!("闲置 {span}", span = sleep_text(store.sleep_minutes())),
            sleep_choices: (SLEEP_CHOICES.into_iter())
                .map(|minutes| (minutes, tf!("闲置 {span}", span = sleep_text(minutes))))
                .collect(),
            proxy: can(fr_core::protocol::CAP_PROXY).then(|| {
                let saved = store.proxy.clone();
                // 问到的还是改之前的代理：不算
                let now = (status.and_then(|status| status.proxy.as_ref())).filter(|state| {
                    !saved.is_empty()
                        && (state.url == saved || state.url == fr_core::proxy::shown(&saved))
                });
                ProxyView {
                    state: match (saved.is_empty(), now) {
                        (true, _) => Some(Line {
                            text: tr("未使用代理").to_string(),
                            tone: "mut",
                        }),
                        (false, Some(now)) if now.ready => Some(Line {
                            text: tr("已就绪").to_string(),
                            tone: "ok",
                        }),
                        (false, Some(_)) => Some(Line {
                            text: tr("无法连接").to_string(),
                            tone: "warn",
                        }),
                        (false, None) => None,
                    },
                    waiting: now.map_or(0, |now| now.waiting),
                    saved,
                    opencode_standalone: store.opencode_standalone,
                }
            }),
        }
    }

    pub fn set_awake(&self, on: bool) -> Vec<Op> {
        vec![Op::SetAwake { on }]
    }

    pub fn set_tray(&self, on: bool) -> Vec<Op> {
        vec![Op::SetTray { on }]
    }

    /// 休眠开关和时长；`after` 是 0 时只切开关、时长照旧。
    pub fn set_sleep(&self, on: bool, after: u32) -> Vec<Op> {
        vec![Op::SetSleep { on, after }]
    }

    /// 查询额度：开关、间隔和能选的（「AI 程序」页那一行）。
    pub fn quota_setting(&self) -> QuotaSetting {
        let store = self.store();
        QuotaSetting {
            on: !store.quota_off,
            every: store.quota_minutes(),
            text: every_text(store.quota_minutes()),
            go_on: !store.go_on_off,
            choices: (QUOTA_CHOICES.into_iter())
                .map(|minutes| (minutes, every_text(minutes)))
                .collect(),
        }
    }

    /// 额度的开关和间隔；`every` 是 0 时只切开关。
    pub fn set_quota(&self, on: bool, every: u32) -> Vec<Op> {
        vec![Op::SetQuota { on, every }]
    }

    pub fn set_go_on(&self, on: bool) -> Vec<Op> {
        vec![Op::SetGoOn { on }]
    }

    pub fn set_opencode_standalone(&self, on: bool) -> Vec<Op> {
        vec![Op::SetOpencodeStandalone { on }]
    }
}

/// 见 [`Board::quota_setting`]。
#[derive(Debug, Serialize)]
pub struct QuotaSetting {
    pub on: bool,
    pub every: u32,
    pub text: String,
    /// 额度重置后自动继续
    pub go_on: bool,
    pub choices: Vec<(u32, String)>,
}

/// 代理地址填的：存的样子（补上 `http://`、去掉末尾的 `/`）；空的是不用代理。写法不对报错。
pub fn proxy_typed(text: &str) -> Result<String, String> {
    let text = text.trim();
    match text.is_empty() {
        true => Ok(String::new()),
        false => Proxy::parse(text)
            .map(|proxy| proxy.url)
            .map_err(|_| tr("代理地址须为 http://主机:端口").to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::store::Store;

    #[test]
    fn 代理_写法和状态() {
        assert_eq!(
            proxy_typed(" 127.0.0.1:7890/ ").unwrap(),
            "http://127.0.0.1:7890"
        );
        assert_eq!(proxy_typed("").unwrap(), "");
        assert!(proxy_typed("not a proxy").is_err());
        let mut board = Board::default();
        board.set_store(Store::default());
        let caps = vec!["proxy".to_string()];
        let view = board.daemon_view(None, "h", false, &caps);
        assert_eq!(view.proxy.unwrap().state.unwrap().text, "未使用代理");
        assert_eq!(view.awake, None, "主机不认得的不列");
    }
}
