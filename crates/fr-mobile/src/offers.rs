//! 插件加在各处菜单里的命令、对话和终端里认的链接：列出来，点了交给主机上的插件做，做完回 [`WorkDone`]。

use std::sync::Arc;
use std::time::Duration;

use fr_channel::Connection;
use fr_core::link_rule;
use fr_core::plugins::{LinkAsk, RunAsk, Target, WebAsk, method};
use fr_core::protocol::ARCHIVE_TERM;
use serde_json::json;

use crate::app::{Core, CoreError};
use crate::ssh::runtime;
use crate::tasks::RUN;
use crate::term::{TermLink, TermSpot};
use crate::work::{Job, WorkDone};

/// 长按以后问主机路径在不在，最多等这么久
const PICK_WAIT: Duration = Duration::from_millis(800);

/// 插件带来的一条命令。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PluginCommand {
    pub plugin: String,
    /// 界面上写是哪个插件的；随 Kuai 提供的是空的，不写
    pub by: String,
    pub id: String,
    pub name: String,
    /// SVG；没有是空的
    pub icon: String,
}

impl From<fr_core::offers::Offer> for PluginCommand {
    fn from(offer: fr_core::offers::Offer) -> PluginCommand {
        PluginCommand {
            name: offer.shown().to_string(),
            by: offer.by().to_string(),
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
    /// 同 [`PluginCommand::by`]
    pub by: String,
    /// 这条规则叫什么：提示的标题
    pub name: String,
}

impl RuleLink {
    pub(crate) fn new(machine: &str, shown: String, link: String) -> RuleLink {
        let name = (fr_core::offers::of(machine, "link").iter())
            .find(|offer| offer.key() == link)
            .map_or_else(|| link.clone(), |offer| offer.shown().to_string());
        RuleLink {
            by: fr_core::offers::by(&link).to_string(),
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
            by: command.by,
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

    /// 终端里长按处的几种认法用哪个：路径要主机上真有，都不在、问不到的照不问时的。不止一种时才用问，
    /// 在后台线程上调。
    pub fn pick_link(&self, host: String, session: String, spot: TermSpot) -> Option<TermLink> {
        let Some(conn) = self.inner.conn_of(&host) else {
            return spot.best;
        };
        let (root, cwd) = self.inner.session_dirs(&host, &session);
        let there = async |path: String| {
            let found = crate::files::locate(&conn, &root, &cwd, &path).await;
            found.is_some()
        };
        let picked =
            async { tokio::time::timeout(PICK_WAIT, first_there(&spot.links, there)).await };
        runtime().block_on(picked).ok().flatten().or(spot.best)
    }

    /// 点了插件认的链接：交给插件，等它做完。`session` 是在哪个会话里点的，只看的记录（[`recorded`]）给仓库。
    pub fn open_rule(
        &self,
        host: String,
        session: String,
        rule: RuleLink,
    ) -> Result<Option<WorkDone>, CoreError> {
        let conn = self.live(&host)?;
        let (session, cwd) = match recorded(&session) {
            true => (String::new(), self.inner.session_dirs(&host, &session).0),
            false => (session, String::new()),
        };
        let ask = LinkAsk {
            link: rule.link,
            text: rule.shown,
            session,
            cwd,
        };
        let job = Job {
            name: rule.name,
            by: rule.by,
        };
        let work = conn.plugin_work(method::LINK_OPEN, json!(ask));
        self.inner.work(job, work)
    }
}

/// 外部对话（不是在 Kuai 里开的）：后面跟它的目录
pub(crate) const DIR: &str = "dir:";

/// `session` 不是开着的会话，是只看的记录：归档的（`archive:` 加编号）、定时任务的运行（[`RUN`] 加编号）、
/// 外部对话（[`DIR`] 加目录）。插件的命令不能对着它们。
#[uniffi::export]
pub fn recorded(session: &str) -> bool {
    [ARCHIVE_TERM, RUN, DIR]
        .iter()
        .any(|kind| session.starts_with(kind))
}

/// `links` 里第一个能用的：路径由 `there` 看在不在，网址、插件认的不用看。
async fn first_there(links: &[TermLink], there: impl AsyncFn(String) -> bool) -> Option<TermLink> {
    for link in links {
        if link.url || link.rule.is_some() || there(link.text.clone()).await {
            return Some(link.clone());
        }
    }
    None
}

/// 仓库的网页首页：主机上插件加的链接用得到（`{web}`）才问。`session` 是会话；只看的记录照仓库 `repo`。
pub(crate) async fn link_web(conn: Arc<Connection>, session: String, repo: String) -> String {
    if !link_rule::wants_web(&conn.hello.machine) {
        return String::new();
    }
    let ask = match recorded(&session) {
        true => WebAsk {
            cwd: repo,
            ..WebAsk::default()
        },
        false => WebAsk {
            session,
            ..WebAsk::default()
        },
    };
    conn.plugin_link_web(&ask).await.unwrap_or_else(|err| {
        log::warn!("Could not get repository homepage: {err:#}");
        String::new()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 只看的记录_没有能对着的会话() {
        for place in ["archive:a1", "run:r1", "dir:/work/a"] {
            assert!(recorded(place), "{place}");
        }
        assert!(!recorded("t12"));
        assert!(!recorded(""));
    }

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
    fn 长按处用第一个能用的() {
        let path = |text: &str| TermLink {
            text: text.into(),
            ..TermLink::default()
        };
        let rule = TermLink {
            rule: Some(RuleLink::new("", "AB-7".into(), "tickets/ticket".into())),
            ..path("AB-7")
        };
        let pick = |links: &[TermLink], have: &[&str]| {
            let there = async |path: String| have.contains(&path.as_str());
            let found = futures::executor::block_on(first_there(links, there));
            found.map(|link| link.text)
        };
        let links = [path("docs/a（新版）.md"), path("docs/a"), rule];
        assert_eq!(pick(&links, &["docs/a"]).as_deref(), Some("docs/a"));
        assert_eq!(pick(&links, &[]).as_deref(), Some("AB-7"));
        assert_eq!(pick(&links[..2], &[]), None);
    }

    #[test]
    fn 停用了的插件的链接写编号() {
        let rule = RuleLink::new("没有的主机", "#12".into(), "tickets/issue".into());
        assert_eq!(rule.name, "tickets/issue");
        assert_eq!(rule.by, "tickets");
    }
}
