//! 「恢复会话」：在对话里输入 `/resume` 弹出的那一页。列什么、画什么在 [`fr_front::past`]，这里管问主机：一页页
//! 往前读，离开那一页就停，回来接着。

use std::sync::{Arc, Mutex};

use fr_core::program::Program;
use fr_front::past::{self, PastCall, PastFinder, PastPage, PastScope};
use tokio::task::JoinHandle;

use crate::app::{Core, Inner};
use crate::board::now_ms;
use crate::ssh::runtime;
use crate::talks::{OutsideTalk, TalksListener, outside_talk};

/// 先要够几个
const FIRST: usize = 30;

/// 一个对话里的「恢复会话」。界面看着那一页时拿着。
#[derive(uniffi::Object)]
pub struct PastSearch {
    search: Arc<Search>,
}

struct Search {
    inner: Arc<Inner>,
    host: String,
    listener: Arc<dyn TalksListener>,
    state: Mutex<Searching>,
}

struct Searching {
    finder: PastFinder,
    want: usize,
    shown: bool,
    /// 正在问的，给没连着、离开了的时候停下
    asking: Option<JoinHandle<()>>,
}

impl Search {
    /// 接着读，直到够 [`Searching::want`] 个、读完，或者离开了这一页。
    fn pump(self: &Arc<Self>) {
        let mut state = self.state.lock().unwrap();
        if !state.shown {
            return;
        }
        let Some(conn) = self.inner.conn_of(&self.host) else {
            return;
        };
        let want = state.want;
        let Some(PastCall { turn, ask }) = state.finder.next(want) else {
            return;
        };
        let weak = Arc::downgrade(self);
        state.asking = Some(runtime().spawn(async move {
            let found = conn.session_past(&ask).await;
            let Some(search) = weak.upgrade() else {
                return;
            };
            {
                let finder = &mut search.state.lock().unwrap().finder;
                match found {
                    Ok(found) => finder.came(turn, found),
                    Err(err) => {
                        log::warn!("Could not resume session: {err:#}");
                        finder.broke(turn, &format!("{err:#}"));
                    }
                }
            }
            search.listener.changed();
            search.pump();
        }));
    }
}

#[uniffi::export]
impl PastSearch {
    /// 要找的字、列哪里的；和现在的一样是 false。
    pub fn set(&self, query: String, scope: PastScope) -> bool {
        let changed = {
            let mut state = self.search.state.lock().unwrap();
            let changed = state.finder.set(&query, scope);
            if changed {
                state.want = FIRST;
            }
            changed
        };
        self.search.pump();
        changed
    }

    pub fn query(&self) -> String {
        self.search.state.lock().unwrap().finder.query().to_string()
    }

    pub fn scope(&self) -> PastScope {
        self.search.state.lock().unwrap().finder.scope()
    }

    /// 画什么。会话、归档变了也要重新取。`zone`：当地比世界时早几分钟。
    pub fn page(&self, zone: i32) -> PastPage {
        let state = self.search.state.lock().unwrap();
        let now = now_ms() / 1000;
        (self.search.inner)
            .read_board(&self.search.host, |board| {
                state.finder.page(board, now, zone * 60)
            })
            .unwrap_or_default()
    }

    /// 快到底了：手上有 `have` 个，再要一些。
    pub fn more(&self, have: u32) {
        self.search.state.lock().unwrap().want = have as usize + FIRST;
        self.search.pump();
    }

    /// 「重试」，重新连上以后也调。
    pub fn again(&self) {
        self.search.state.lock().unwrap().finder.again();
        self.search.pump();
    }

    /// 看着这一页了：开始读。
    pub fn show(&self) {
        self.search.state.lock().unwrap().shown = true;
        self.search.pump();
    }

    /// 离开了：正在读的那一页读完就停。
    pub fn hide(&self) {
        self.search.state.lock().unwrap().shown = false;
    }

    /// `key` 那一个，看它的对话、恢复时用。
    pub fn outside(&self, key: String) -> Option<OutsideTalk> {
        let talk = self.search.state.lock().unwrap().finder.outside(&key)?;
        let dir = self.search.inner.read_board(&self.search.host, |board| {
            fr_core::dir::spell(&talk.cwd, board.home(), board.windows())
        });
        let program = Program::by_id(&talk.program).map_or("", |program| program.name);
        outside_talk(talk, program.to_string(), dir.unwrap_or_default())
    }
}

impl Drop for Searching {
    fn drop(&mut self) {
        if let Some(asking) = self.asking.take() {
            asking.abort();
        }
    }
}

/// 是恢复会话的命令时后面带的字。中文输入法打出来的全角 `／` 一样认。
fn resume_words(program: &str, text: &str) -> Option<String> {
    let text = text.trim_start();
    let half = (text.strip_prefix('／')).map(|rest| format!("/{rest}"));
    past::command(Program::by_id(program)?, half.as_deref().unwrap_or(text))
}

#[uniffi::export]
impl Core {
    /// 在程序 `program` 的对话里要发的 `text` 是恢复会话的命令，由 Kuai 接着：后面带的字。别的、主机接不住的是
    /// None，照常发。
    pub fn resume_words(&self, host: String, program: String, text: String) -> Option<String> {
        let words = resume_words(&program, &text)?;
        self.can_side(host).then_some(words)
    }

    /// 会话 `session` 里打开「恢复会话」，先找 `query`。
    pub fn past_search(
        &self,
        host: String,
        session: String,
        program: String,
        query: String,
        listener: Arc<dyn TalksListener>,
    ) -> Arc<PastSearch> {
        // 启动时的目录：程序照它存对话，AI `cd` 到别处不变
        let (cwd, conversation) = (self.inner)
            .read_board(&host, |board| {
                let info = board.info(&session)?;
                let talk = info.talk.as_ref().map(|talk| talk.session.clone());
                Some((info.cwd.clone(), talk.unwrap_or_default()))
            })
            .flatten()
            .unwrap_or_default();
        let state = Searching {
            finder: PastFinder::new(&session, &program, &cwd, &conversation, &query),
            want: FIRST,
            shown: false,
            asking: None,
        };
        Arc::new(PastSearch {
            search: Arc::new(Search {
                inner: self.inner.clone(),
                host,
                listener,
                state: Mutex::new(state),
            }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Quiet;

    impl TalksListener for Quiet {
        fn changed(&self) {}
    }

    #[test]
    fn 全角的斜杠也认() {
        let words = |text| resume_words("claude", text);
        assert_eq!(words("/resume 限流").as_deref(), Some("限流"));
        assert_eq!(words("／resume").as_deref(), Some(""));
        assert_eq!(words("／model"), None);
        assert_eq!(resume_words("无", "/resume"), None);
    }

    #[test]
    fn 没连着的主机_恢复的命令照常发() {
        let board = Arc::new(crate::app::tests::Seen::default());
        let core = Core::new(String::new(), "zh".into(), board);
        let words = core.resume_words("nas".into(), "claude".into(), "/resume".into());
        assert_eq!(words, None);
    }

    #[test]
    fn 看着才读_带的字先填好() {
        let board = Arc::new(crate::app::tests::Seen::default());
        let core = Core::new(String::new(), "zh".into(), board);
        let page = core.past_search(
            "nas".into(),
            "t1".into(),
            "claude".into(),
            " 限流 ".into(),
            Arc::new(Quiet),
        );
        assert_eq!(page.query(), "限流");
        // 没连着：不去问，还是没读过的样子
        page.show();
        assert!(page.search.state.lock().unwrap().asking.is_none());
        assert!(page.set("限流".into(), PastScope::All));
        assert!(!page.set("限流".into(), PastScope::All));
        assert_eq!(page.scope(), PastScope::All);
        assert_eq!(page.outside("claude/a".into()), None);
    }
}
