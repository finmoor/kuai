//! 「搜索对话」页和外部对话（不是在 Kuai 里开的）。搜到哪、画什么在 [`fr_front::talks`]，「继续对话」在
//! [`fr_front::resume`]；这里管问主机：一页页往下搜，离开那一页就停，回来接着。

use std::sync::{Arc, Mutex};

use fr_core::i18n::tr;
use fr_core::program::Program;
use fr_core::protocol::CAP_SEARCH;
use fr_front::resume;
use fr_front::talks::{Outside, PAGE, TalkAsk, TalkFinder, TalkOpen, TalkPage, opened};
use tokio::task::JoinHandle;

use crate::app::{Core, CoreError, Inner};
use crate::chat::{self, ChatHandle, ChatListener};
use crate::manage::failed;
use crate::offers::DIR;
use crate::ssh::runtime;
use crate::term::TermPhase;

#[uniffi::export(with_foreign)]
pub trait TalksListener: Send + Sync {
    /// 又搜到了、没搜成：重新取 [`TalkSearch::page`]
    fn changed(&self);
}

/// 一台主机的「搜索对话」。界面一直拿着：看完一个对话回来还是原样。
#[derive(uniffi::Object)]
pub struct TalkSearch {
    search: Arc<Search>,
}

struct Search {
    inner: Arc<Inner>,
    host: String,
    listener: Arc<dyn TalksListener>,
    state: Mutex<Searching>,
}

struct Searching {
    finder: TalkFinder,
    /// 要够几个对话
    want: usize,
    /// 看着这一页：离开了不接着搜
    shown: bool,
    asking: Option<JoinHandle<()>>,
    /// 第几次问：停掉的那次后来才到的不要
    round: u64,
}

impl Searching {
    /// 正问着的不要了（丢掉时向主机发取消）。
    fn halt(&mut self) {
        self.round += 1;
        if let Some(asking) = self.asking.take() {
            asking.abort();
        }
    }
}

impl Search {
    /// 接着搜，直到够 [`Searching::want`] 个对话、搜完，或者离开了这一页。
    fn pump(self: &Arc<Self>) {
        let mut state = self.state.lock().unwrap();
        if state.asking.is_some() || !state.shown {
            return;
        }
        let Some(conn) = self.inner.conn_of(&self.host) else {
            return;
        };
        let want = state.want;
        let Some(TalkAsk { turn, ask }) = state.finder.next(want) else {
            return;
        };
        let (weak, round) = (Arc::downgrade(self), state.round);
        state.asking = Some(runtime().spawn(async move {
            let found = conn.session_search(&ask).await;
            let Some(search) = weak.upgrade() else {
                return;
            };
            {
                let mut state = search.state.lock().unwrap();
                if state.round != round {
                    return;
                }
                state.asking = None;
                match found {
                    Ok(found) => state.finder.came(turn, found),
                    // 断了的不算没搜成：连上以后接着
                    Err(_) if !conn.is_alive() => state.finder.pause(),
                    Err(err) => {
                        log::warn!("搜索对话：{err:#}");
                        state.finder.broke(turn, &format!("{err:#}"));
                    }
                }
            }
            search.listener.changed();
            search.pump();
        }));
    }
}

#[uniffi::export]
impl TalkSearch {
    /// 搜 `query`，只搜程序 `program`（空的是全部）。和搜着的一样就接着；换了的是 true。
    pub fn find(&self, query: String, program: String) -> bool {
        let changed = {
            let mut state = self.search.state.lock().unwrap();
            let changed = state.finder.set(&query, &program);
            if changed {
                state.halt();
                state.want = PAGE;
            }
            changed
        };
        self.search.pump();
        changed
    }

    pub fn query(&self) -> String {
        self.search.state.lock().unwrap().finder.query().to_string()
    }

    pub fn program(&self) -> String {
        let state = self.search.state.lock().unwrap();
        state.finder.program().to_string()
    }

    /// 画什么。会话、归档变了（开了、关了、归档了）也要重新取。
    pub fn page(&self) -> TalkPage {
        let state = self.search.state.lock().unwrap();
        (self.search.inner)
            .read_board(&self.search.host, |board| state.finder.page(board))
            .unwrap_or_default()
    }

    /// 快到底了：手上有 `have` 个对话，再要一些。
    pub fn more(&self, have: u32) {
        self.search.state.lock().unwrap().want = have as usize + PAGE;
        self.search.pump();
    }

    /// 「重试」。
    pub fn again(&self) {
        self.search.state.lock().unwrap().finder.again();
        self.search.pump();
    }

    /// 看着这一页了（切回前台、重新连上也调）：接着搜。
    pub fn show(&self) {
        self.search.state.lock().unwrap().shown = true;
        self.search.pump();
    }

    /// 离开了这一页：不等了，回来接着。
    pub fn hide(&self) {
        let mut state = self.search.state.lock().unwrap();
        state.shown = false;
        state.finder.pause();
        state.halt();
    }

    /// 卡片 `key` 那个外部对话，打开、继续时用。
    pub fn outside(&self, key: String) -> Option<OutsideTalk> {
        let page = self.page();
        let card = page.cards.into_iter().find(|card| card.key == key)?;
        let state = self.search.state.lock().unwrap();
        let talk = state.finder.outside(&key)?;
        Some(OutsideTalk {
            can_continue: talk.start.is_some(),
            title: talk.title.clone(),
            updated: talk.updated,
            talk: serde_json::to_string(&talk).ok()?,
            cwd: talk.cwd,
            agent: talk.program,
            program: card.program,
            dir: card.dir,
        })
    }
}

/// 一个外部对话那一页上画的。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct OutsideTalk {
    /// 指这个对话（[`Outside`]），界面原样存着、带回来
    pub talk: String,
    pub title: String,
    /// 哪家的程序、它的名字
    pub agent: String,
    pub program: String,
    /// 开在的目录：写给人看的（主目录是 `~`）、路径
    pub dir: String,
    pub cwd: String,
    /// 最近一次写（1970 年以来的秒数）
    pub updated: u64,
    /// 能接着它开一个会话
    pub can_continue: bool,
}

#[uniffi::export]
impl Core {
    /// 这台主机搜得了对话。
    pub fn can_search(&self, host: String) -> bool {
        (self.inner.conn_of(&host)).is_some_and(|conn| conn.can(CAP_SEARCH))
    }

    pub fn talk_search(&self, host: String, listener: Arc<dyn TalksListener>) -> Arc<TalkSearch> {
        let state = Searching {
            finder: TalkFinder::default(),
            want: PAGE,
            shown: false,
            asking: None,
            round: 0,
        };
        Arc::new(TalkSearch {
            search: Arc::new(Search {
                inner: self.inner.clone(),
                host,
                listener,
                state: Mutex::new(state),
            }),
        })
    }

    /// 外部对话 `talk` 现在在哪：已经接着它开了会话、归档了的去看那个。
    pub fn talk_open(&self, host: String, talk: String) -> TalkOpen {
        let find = |talk: Outside| {
            (self.inner).read_board(&host, |board| {
                opened(board, &talk.program, &talk.conversation)
            })
        };
        outside_of(&talk)
            .and_then(find)
            .unwrap_or(TalkOpen::Outside)
    }

    /// 打开一个外部对话（只看）：读到了推给 `listener`，读不到时推「连接中断」写原因。
    pub fn open_outside_chat(
        &self,
        host: String,
        talk: String,
        listener: Arc<dyn ChatListener>,
    ) -> Arc<ChatHandle> {
        let lost = |reason: String| listener.phase_changed(TermPhase::Lost { reason });
        let found = outside_of(&talk).and_then(|talk| Some((Program::by_id(&talk.program)?, talk)));
        let cwd = found.as_ref().map_or("", |(_, talk)| talk.cwd.as_str());
        let shared = chat::Shared::archived(&format!("{DIR}{cwd}"), cwd, listener.clone());
        shared.set_root(cwd);
        self.inner.keep_still(&host, &shared);
        match (found, self.live(&host)) {
            (Some((agent, talk)), Ok(conn)) => shared.read(agent, conn, Some(talk.reference)),
            (None, _) => lost(tr("无法读取该程序的对话").to_string()),
            (_, Err(err)) => lost(err.to_string()),
        }
        Arc::new(ChatHandle { shared })
    }

    /// 继续一个外部对话：在它的目录里新开一个会话，返回会话的编号。
    pub fn continue_outside(&self, host: String, talk: String) -> Result<String, CoreError> {
        let conn = self.live(&host)?;
        let machine = &conn.hello.machine;
        let open = outside_of(&talk)
            .and_then(|talk| {
                let taken = self.taken(&host, &conn);
                resume::outside(machine, &talk, &taken, crate::term::last_view())
            })
            .ok_or_else(|| failed(tr("此对话无法继续")))?;
        Ok(runtime().block_on(crate::start::open_term(&conn, &open))?)
    }
}

fn outside_of(talk: &str) -> Option<Outside> {
    serde_json::from_str(talk).ok()
}
