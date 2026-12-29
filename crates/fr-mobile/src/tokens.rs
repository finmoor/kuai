//! 输入框里打 `/`、`$`、`@` 弹的候选（怎么认、怎么排在 [`fr_front::tokens`]）：命令、技能马上有；文件问主机，
//! 插件的问主机上的插件，打字停一会儿再问，字变了取消上一次。

use std::sync::{Arc, Mutex};
use std::time::Duration;

use fr_channel::Connection;
use fr_core::agent::{Command, FilesAsk};
use fr_core::plugins::MentionAsk;
use fr_core::protocol::CAP_MAIL;
use fr_front::chat::CommandView;
use fr_front::tokens::{self, MENTIONS_EACH, MOST, Token, TokenKind, TokenSection};
use tokio::task::JoinHandle;

use crate::app::{Core, Inner};
use crate::ssh::runtime;

/// 打字停下这么久再去找
const DELAY: Duration = Duration::from_millis(90);

/// 弹着的候选。没找着的（只有文件会弹空的）`sections` 是空的。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TokenMenu {
    pub kind: TokenKind,
    /// 换掉从第几个字起、到光标为止的
    pub start: u32,
    pub sections: Vec<TokenSection>,
    /// 还在找
    pub searching: bool,
}

#[uniffi::export(with_foreign)]
pub trait TokenListener: Send + Sync {
    /// 没有的收起
    fn changed(&self, menu: Option<TokenMenu>);
}

pub(crate) fn own_command(command: CommandView) -> Command {
    Command {
        name: command.name,
        detail: command.detail,
        hint: command.hint,
        skill: command.skill,
    }
}

/// 现在的样子（不碰网络）。
#[derive(Default)]
struct Now {
    token: Option<Token>,
    /// 新建会话页选的目录
    dir: String,
    /// 收起时的那个词：没变就不再弹
    closed: Option<Token>,
    sections: Vec<TokenSection>,
    /// 问到了的：照哪几个字问的
    files: Option<(String, Vec<String>)>,
    mentioned: Option<(String, Vec<TokenSection>)>,
    /// 主机给不给 `@` 候选：列会话的，或者有给候选的插件
    plugged: bool,
}

impl Now {
    /// 正在打 `@` 后面的 `query`，插件的还没问到。
    fn waits(&self, query: &str) -> bool {
        self.plugged
            && !query.is_empty()
            && !matches!(&self.mentioned, Some((asked, _)) if asked == query)
    }

    /// 问到了一样：照现在有的重排。文件还没到的留着上一次的，免得插件的先到、文件再插到前面。
    fn arrange(&mut self) {
        let Some(token) = self
            .token
            .as_ref()
            .filter(|token| token.kind == TokenKind::File)
        else {
            return;
        };
        if let Some((_, paths)) = self
            .files
            .as_ref()
            .filter(|(asked, _)| *asked == token.query)
        {
            let mentioned = match &self.mentioned {
                Some((asked, sections)) if asked.is_empty() == token.query.is_empty() => {
                    sections.as_slice()
                }
                _ => &[],
            };
            self.sections = tokens::files(paths, mentioned);
        }
    }

    fn menu(&self) -> Option<TokenMenu> {
        let token = self.token.as_ref()?;
        if self.closed.as_ref() == Some(token) {
            return None;
        }
        let file = token.kind == TokenKind::File;
        if self.sections.is_empty() && !file {
            return None;
        }
        let found = matches!(&self.files, Some((asked, _)) if *asked == token.query);
        Some(TokenMenu {
            kind: token.kind,
            start: token.start,
            sections: self.sections.clone(),
            searching: file && (!found || self.waits(&token.query)),
        })
    }
}

struct Shared {
    listener: Arc<dyn TokenListener>,
    now: Mutex<Now>,
    shown: Mutex<Option<TokenMenu>>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
}

impl Shared {
    fn publish(&self) {
        let mut shown = self.shown.lock().unwrap();
        let menu = self.now.lock().unwrap().menu();
        if *shown != menu {
            *shown = menu.clone();
            self.listener.changed(menu);
        }
    }

    /// 字变了，或者放下了：正在问的不要了。
    fn stop(&self) {
        for task in self.tasks.lock().unwrap().drain(..) {
            task.abort();
        }
    }

    /// `@` 后面是 `query`：找文件、问主机（会话、插件给的）。
    fn search(
        self: &Arc<Self>,
        conn: Arc<Connection>,
        session: String,
        cwd: String,
        query: String,
    ) {
        let plugged =
            conn.can(CAP_MAIL) || !fr_core::offers::of(&conn.hello.machine, "mention").is_empty();
        self.now.lock().unwrap().plugged = plugged;
        let mut tasks = self.tasks.lock().unwrap();
        let (shared, asked, at) = (Arc::downgrade(self), query.clone(), cwd.clone());
        let files = conn.clone();
        tasks.push(runtime().spawn(async move {
            let mut paths = Vec::new();
            if !at.is_empty() {
                tokio::time::sleep(DELAY).await;
                let ask = FilesAsk {
                    cwd: at,
                    query: asked.clone(),
                    limit: MOST,
                };
                match files.agent_files(&ask).await {
                    Ok(found) => paths = found.paths,
                    Err(err) => log::warn!("Input file search failed: {err:#}"),
                }
            }
            if let Some(shared) = shared.upgrade() {
                {
                    let mut now = shared.now.lock().unwrap();
                    now.files = Some((asked, paths));
                    now.arrange();
                }
                shared.publish();
            }
        }));
        if !plugged {
            return;
        }
        let shared = Arc::downgrade(self);
        tasks.push(runtime().spawn(async move {
            // 只打了 `@` 时不等：列会话，叫插件先起来
            if !query.is_empty() {
                tokio::time::sleep(DELAY).await;
            }
            let ask = MentionAsk {
                query: query.clone(),
                cwd,
                session,
                limit: MENTIONS_EACH,
            };
            let found = conn.plugin_mention(&ask).await.unwrap_or_else(|err| {
                log::warn!("Input plugin query failed: {err:#}");
                Default::default()
            });
            if let Some(shared) = shared.upgrade() {
                {
                    let mut now = shared.now.lock().unwrap();
                    let sections = tokens::mentions(&conn.hello.machine, found);
                    now.mentioned = Some((query, sections));
                    now.arrange();
                }
                shared.publish();
            }
        }));
    }
}

/// 一个输入框的候选。界面关掉时放下（Kotlin 里 `close()`）。
#[derive(uniffi::Object)]
pub struct Tokens {
    inner: Arc<Inner>,
    host: String,
    session: String,
    shared: Arc<Shared>,
}

impl Drop for Tokens {
    fn drop(&mut self) {
        self.shared.stop();
    }
}

#[uniffi::export]
impl Core {
    /// `session`：在哪个会话里打；新建会话页没有，也就没有插件的命令。
    pub fn open_tokens(
        &self,
        host: String,
        session: String,
        listener: Arc<dyn TokenListener>,
    ) -> Arc<Tokens> {
        Arc::new(Tokens {
            inner: self.inner.clone(),
            host,
            session,
            shared: Arc::new(Shared {
                listener,
                now: Mutex::default(),
                shown: Mutex::default(),
                tasks: Mutex::default(),
            }),
        })
    }
}

#[uniffi::export]
impl Tokens {
    /// 光标前面的字变成了 `before`（选着一段的是空的）。`dir`：新建会话页选的目录，没选的不弹文件，在会话里的照
    /// 会话的；`own`：程序自己的命令、技能；`asking`：等着回答确认、提问，打的字是给它的，不列插件的命令。
    pub fn typed(&self, before: String, dir: String, own: Vec<CommandView>, asking: bool) {
        let homeless = self.session.is_empty() && dir.is_empty();
        let token =
            tokens::token(&before).filter(|token| token.kind != TokenKind::File || !homeless);
        {
            let mut now = self.shared.now.lock().unwrap();
            // 换了目录：找着的都不算了
            if now.dir != dir {
                *now = Now {
                    dir: dir.clone(),
                    ..Now::default()
                };
            }
            if token.is_none() {
                *now = Now {
                    dir: dir.clone(),
                    ..Now::default()
                };
            } else if let Some(token) = (token.as_ref()).filter(|one| one.kind != TokenKind::File) {
                let own: Vec<Command> = own.into_iter().map(own_command).collect();
                let plugins = !self.session.is_empty() && !asking;
                let machine = (self.inner)
                    .read_board(&self.host, |board| board.machine().to_string())
                    .unwrap_or_default();
                now.sections = tokens::commands(&machine, token, &own, plugins);
            } else if now.token == token {
                // 还是那个词（程序的命令变了）：找着的接着找
                return;
            } else if now
                .token
                .as_ref()
                .is_some_and(|last| last.kind != TokenKind::File)
            {
                now.sections.clear();
            }
            now.token = token.clone();
        }
        self.shared.stop();
        if let Some(token) = token.filter(|token| token.kind == TokenKind::File)
            && let Some(conn) = self.inner.conn_of(&self.host)
        {
            let cwd = match self.session.is_empty() {
                true => dir,
                false => self.inner.session_dirs(&self.host, &self.session).1,
            };
            (self.shared).search(conn, self.session.clone(), cwd, token.query);
        }
        self.shared.publish();
    }

    /// 收起：那个词没变就不再弹。
    pub fn dismiss(&self) {
        {
            let mut now = self.shared.now.lock().unwrap();
            now.closed = now.token.clone();
        }
        self.shared.publish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(before: &str) -> Now {
        Now {
            token: tokens::token(before),
            ..Now::default()
        }
    }

    fn mentioned(query: &str) -> Option<(String, Vec<TokenSection>)> {
        let section = TokenSection {
            title: "提交".into(),
            plugin: "commits".into(),
            items: vec![Default::default()],
            ..TokenSection::default()
        };
        Some((query.into(), vec![section]))
    }

    #[test]
    fn 文件先到_插件的接在后面() {
        let mut now = at("看 @a");
        now.plugged = true;
        // 插件的先到：等着文件
        now.mentioned = mentioned("a");
        now.arrange();
        let menu = now.menu().unwrap();
        assert_eq!(
            (menu.start, menu.sections.len(), menu.searching),
            (2, 0, true)
        );
        now.files = Some(("a".into(), vec!["a.rs".into()]));
        now.arrange();
        let menu = now.menu().unwrap();
        assert_eq!((menu.sections.len(), menu.searching), (2, false));

        // 字变了：留着上一次的，写着还在找
        now.token = tokens::token("看 @ab");
        now.arrange();
        let menu = now.menu().unwrap();
        assert_eq!((menu.sections.len(), menu.searching), (2, true));
        now.files = Some(("ab".into(), Vec::new()));
        now.mentioned = Some(("ab".into(), Vec::new()));
        now.arrange();
        let menu = now.menu().unwrap();
        assert_eq!((menu.sections.len(), menu.searching), (0, false));
    }

    #[test]
    fn 收起以后那个词没变就不再弹() {
        let mut now = at("@a");
        now.closed = now.token.clone();
        assert_eq!(now.menu(), None);
        now.token = tokens::token("@ab");
        assert!(now.menu().is_some());
        // 命令没有对得上的不弹
        assert_eq!(at("/没有").menu(), None);
    }
}
