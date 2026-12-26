//! 盖在终端存下的画面上的只读对话（程序自己存的，`term.transcript`）：休眠、归档不改变会话的展示，选的
//! 是看对话就盖上；全屏的 AI 程序历史在它自己手里，存下的只有最后一屏，也盖上（见
//! [`fr_core::protocol::TermSlept::transcript`]、[`fr_core::protocol::Archived::transcript`]）。读到了才
//! 盖上，读不出照旧显示画面。会话页、定时任务的运行页用它。

use std::sync::Arc;

use fr_channel::Connection;
use fr_core::program::Program;
use fr_term::term_board::TermId;
use fr_term::terminal::TerminalView;
use fr_ui::settings::RepoEntry;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::chat::{ChatEvent, ChatView};

pub struct Cover {
    /// 读的是哪个终端（归档的是 `archive:<编号>`）、什么时候休眠的（恢复过又休眠了重新读；归档的是 0）
    key: (TermId, u64),
    /// 盖在哪个终端的画面上
    owner: Entity<TerminalView>,
    /// 画面四周留的边：往外多盖出这些
    bleed: Edges<Pixels>,
    view: Entity<ChatView>,
    _events: [Subscription; 2],
}

impl Cover {
    /// 读终端 `key` 里程序 `agent` 的对话（仓库是 `entry`），读到了盖在 `owner` 上，四边往外多盖
    /// `bleed`。`heard`：在对话里点了文件这些。
    #[allow(clippy::too_many_arguments)]
    pub fn new<T: 'static>(
        conn: Arc<Connection>,
        key: (TermId, u64),
        agent: Program,
        entry: RepoEntry,
        owner: Entity<TerminalView>,
        bleed: Edges<Pixels>,
        heard: impl Fn(&ChatEvent, &mut Context<T>) + 'static,
        window: &mut Window,
        cx: &mut Context<T>,
    ) -> Cover {
        let id = key.0.clone();
        let view = cx.new(|cx| ChatView::transcript(conn, id, entry, agent, window, cx));
        let events = cx.subscribe(&view, move |_, _, event: &ChatEvent, cx| heard(event, cx));
        // 读到了就盖上去；之后对话页自己滚、自己画，不用跟着
        let target = owner.clone();
        let mut shown = false;
        let loaded = cx.observe(&view, move |_, view, cx| {
            if !shown && view.read(cx).transcript_ready() {
                shown = true;
                let cover = (AnyView::from(view), bleed);
                target.update(cx, |owner, cx| owner.set_cover(Some(cover), cx));
            }
        });
        Cover {
            key,
            owner,
            bleed,
            view,
            _events: [events, loaded],
        }
    }

    /// 盖的是不是终端 `key`、盖在 `owner` 上。
    pub fn covers(&self, key: &(TermId, u64), owner: &Entity<TerminalView>) -> bool {
        self.key == *key && self.over(owner)
    }

    /// 哪个终端的对话。
    pub fn id(&self) -> &TermId {
        &self.key.0
    }

    /// 往外多盖出的边。
    pub fn bleed(&self) -> Edges<Pixels> {
        self.bleed
    }

    pub fn view(&self) -> &Entity<ChatView> {
        &self.view
    }

    /// 盖的是不是 `owner`。
    pub fn over(&self, owner: &Entity<TerminalView>) -> bool {
        self.owner.entity_id() == owner.entity_id()
    }

    /// 对话里放大着的图收起来；没有放大着的是 false。
    pub fn close_zoom(&self, cx: &mut App) -> bool {
        self.view.update(cx, |view, cx| view.close_zoom(cx))
    }

    /// 揭掉：画面露出来。
    pub fn lift(self, cx: &mut App) {
        self.owner.update(cx, |owner, cx| owner.set_cover(None, cx));
    }
}
