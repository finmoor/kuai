//! 插件加在各处菜单里的命令、对话和终端里认的链接：列出来，点了交给主机上的插件做，做完回 [`WorkDone`]。

use std::sync::Arc;

use fr_channel::Connection;
use fr_core::link_rule;
use fr_core::plugins::{LinkAsk, RunAsk, Target, WebAsk, method};
use serde_json::json;

use crate::app::{Core, CoreError};
use crate::term::TermLink;
use crate::work::{Job, WorkDone};

/// 插件带来的一条命令。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PluginCommand {
    pub plugin: String,
    pub id: String,
    pub name: String,
    /// SVG；没有是空的
    pub icon: String,
}

impl From<fr_core::offers::Offer> for PluginCommand {
    fn from(offer: fr_core::offers::Offer) -> PluginCommand {
        PluginCommand {
            name: offer.shown().to_string(),
            plugin: offer.plugin,
            id: offer.id,
            icon: offer.icon,
        }
    }
}

/// 命令对着什么：认得出是哪一个就够了，别的由主机补齐。
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum CommandOn {
    Session {
        session: String,
    },
    /// 主机上的完整路径；会话里点的带着会话、第几行（不知道是 0）
    File {
        path: String,
        line: u32,
        session: String,
    },
    Repo {
        path: String,
    },
    /// 对话里的一条消息、回复
    Message {
        session: String,
        item: String,
    },
    Link {
        session: String,
        url: String,
    },
    /// 输入框里打的：命令后面的字
    Input {
        session: String,
        text: String,
    },
}

/// 命令放在哪一处。
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CommandPlace {
    Session,
    File,
    Repo,
    Message,
    Link,
}

impl CommandPlace {
    fn id(self) -> &'static str {
        match self {
            CommandPlace::Session => "session",
            CommandPlace::File => "file",
            CommandPlace::Repo => "repo",
            CommandPlace::Message => "message",
            CommandPlace::Link => "link",
        }
    }
}

impl From<CommandOn> for Target {
    fn from(on: CommandOn) -> Target {
        let at = |kind: &str| Target {
            kind: kind.to_string(),
            ..Target::default()
        };
        match on {
            CommandOn::Session { session } => Target {
                session,
                ..at("session")
            },
            CommandOn::File {
                path,
                line,
                session,
            } => Target {
                path,
                line,
                session,
                ..at("file")
            },
            CommandOn::Repo { path } => Target { path, ..at("repo") },
            CommandOn::Message { session, item } => Target {
                session,
                item,
                ..at("message")
            },
            CommandOn::Link { session, url } => Target {
                session,
                url,
                ..at("link")
            },
            CommandOn::Input { session, text } => Target {
                session,
                text,
                ..at("input")
            },
        }
    }
}

/// 插件认出来的一个链接，点了交给插件（没写网址的）。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RuleLink {
    /// 认出来的那段字
    pub shown: String,
    /// `插件/编号`
    pub link: String,
    pub plugin: String,
    /// 这条规则叫什么：提示的标题
    pub name: String,
}

impl RuleLink {
    pub(crate) fn new(machine: &str, shown: String, link: String) -> RuleLink {
        let name = (fr_core::offers::of(machine, "link").iter())
            .find(|offer| offer.key() == link)
            .map_or_else(|| link.clone(), |offer| offer.shown().to_string());
        RuleLink {
            plugin: link.split('/').next().unwrap_or_default().to_string(),
            shown,
            link,
            name,
        }
    }
}

/// 要发的一句是插件的命令：哪一条，后面的字。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TypedCommand {
    pub command: PluginCommand,
    pub text: String,
}

#[uniffi::export]
impl Core {
    /// 主机上的插件放在 `place` 这一处的命令；断着的照上次连着时的。
    pub fn commands_at(&self, host: String, place: CommandPlace) -> Vec<PluginCommand> {
        (self.inner)
            .read_board(&host, |board| {
                fr_core::offers::commands(board.machine(), place.id())
            })
            .unwrap_or_default()
            .into_iter()
            .map(PluginCommand::from)
            .collect()
    }

    /// 对着 `on` 运行一条，等它做完：在后台线程上调。取消了的是空的。
    pub fn run_command(
        &self,
        host: String,
        command: PluginCommand,
        on: CommandOn,
    ) -> Result<Option<WorkDone>, CoreError> {
        let conn = self.live(&host)?;
        let ask = RunAsk {
            plugin: command.plugin.clone(),
            command: command.id,
            target: on.into(),
        };
        let job = Job {
            name: command.name,
            plugin: command.plugin,
        };
        let work = conn.plugin_work(method::RUN, json!(ask));
        self.inner.work(job, work)
    }

    /// 对话里要发的 `text` 是不是插件的命令；不是的照常发给程序。`own` 是程序自己的命令，撞名的归它。
    pub fn typed_command(
        &self,
        host: String,
        text: String,
        own: Vec<fr_front::chat::CommandView>,
    ) -> Option<TypedCommand> {
        let own: Vec<_> = own.into_iter().map(crate::tokens::own_command).collect();
        let (slash, text) = (self.inner)
            .read_board(&host, |board| {
                fr_core::offers::slashed(board.machine(), &text, &own)
            })
            .flatten()?;
        Some(TypedCommand {
            command: slash.offer.into(),
            text,
        })
    }

    /// 对话里长按的链接（地址同 [`Core::resolve_link`] 的）是什么；认不出的当网址。
    pub fn held_link(&self, host: String, url: String) -> TermLink {
        let Some((_, target)) = fr_core::md_link::clicked(&url) else {
            return TermLink {
                text: url,
                url: true,
                ..TermLink::default()
            };
        };
        let machine = self
            .inner
            .read_board(&host, |board| board.machine().to_string());
        TermLink::of(&target, &machine.unwrap_or_default())
    }

    /// 点了插件认的链接：交给插件，等它做完。`session` 是在哪个会话里点的。
    pub fn open_rule(
        &self,
        host: String,
        session: String,
        rule: RuleLink,
    ) -> Result<Option<WorkDone>, CoreError> {
        let conn = self.live(&host)?;
        let ask = LinkAsk {
            link: rule.link,
            text: rule.shown,
            session,
            ..LinkAsk::default()
        };
        let job = Job {
            name: rule.name,
            plugin: rule.plugin,
        };
        let work = conn.plugin_work(method::LINK_OPEN, json!(ask));
        self.inner.work(job, work)
    }
}

/// 仓库的网页首页：主机上插件加的链接用得到（`{web}`）才问。`session` 是会话（归档的不是会话，照 `cwd`）。
pub(crate) async fn link_web(conn: Arc<Connection>, session: String, cwd: String) -> String {
    if !link_rule::wants_web(&conn.hello.machine) {
        return String::new();
    }
    let ask = match session.starts_with(fr_core::protocol::ARCHIVE_TERM) {
        true => WebAsk {
            cwd,
            ..WebAsk::default()
        },
        false => WebAsk {
            session,
            ..WebAsk::default()
        },
    };
    conn.plugin_link_web(&ask).await.unwrap_or_else(|err| {
        log::warn!("没问到仓库的网页首页：{err:#}");
        String::new()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 命令对着的各写各的() {
        let file = Target::from(CommandOn::File {
            path: "/work/a.rs".into(),
            line: 12,
            session: "t1".into(),
        });
        assert_eq!(
            json!(file),
            json!({ "kind": "file", "path": "/work/a.rs", "line": 12, "session": "t1" })
        );
        let input = Target::from(CommandOn::Input {
            session: "t1".into(),
            text: "买菜".into(),
        });
        assert_eq!(
            json!(input),
            json!({ "kind": "input", "session": "t1", "text": "买菜" })
        );
        let places = [
            CommandPlace::Session,
            CommandPlace::File,
            CommandPlace::Repo,
            CommandPlace::Message,
            CommandPlace::Link,
        ];
        assert!((places.iter()).all(|place| fr_core::offers::WHERES.contains(&place.id())));
    }

    #[test]
    fn 停用了的插件的链接写编号() {
        let rule = RuleLink::new("没有的主机", "#12".into(), "tickets/issue".into());
        assert_eq!(rule.name, "tickets/issue");
        assert_eq!(rule.plugin, "tickets");
    }
}
