//! 盖在终端存下的画面上的只读对话（程序自己存的，`term.transcript`）：休眠、归档不改变会话的展示，选的
//! 是看对话就盖上；全屏的 AI 程序历史在它自己手里，存下的只有最后一屏，也盖上（见
//! [`fr_core::protocol::TermSlept::transcript`]、[`fr_core::protocol::Archived::transcript`]）。读到了才
//! 盖上，读不出照旧显示画面。

use super::*;
use fr_core::program::Program;

pub(super) struct Cover {
    /// 读的是哪个终端（归档的是 `archive:<编号>`）、什么时候休眠的（恢复过又休眠了重新读；归档的是 0）
    key: (TermId, u64),
    /// 盖在哪个终端的画面上
    owner: Entity<TerminalView>,
    view: Entity<ChatView>,
    _events: [Subscription; 2],
}

impl Cover {
    /// 读终端 `key` 里程序 `agent` 的对话（仓库是 `entry`），读到了盖在 `owner` 上。
    pub(super) fn new(
        conn: Arc<Connection>,
        key: (TermId, u64),
        agent: Program,
        entry: RepoEntry,
        owner: Entity<TerminalView>,
        window: &mut Window,
        cx: &mut Context<TermOverview>,
    ) -> Cover {
        let id = key.0.clone();
        let view = cx.new(|cx| ChatView::transcript(conn, id, entry.clone(), agent, window, cx));
        let opens = cx.subscribe(&view, move |_, _, event: &ChatEvent, cx| {
            if let ChatEvent::OpenFile { path, at, dir } = event {
                cx.emit(Go::File {
                    entry: entry.clone(),
                    path: path.clone(),
                    at: *at,
                    dir: *dir,
                });
            }
        });
        // 读到了就盖上去；之后对话页自己滚、自己画，不用跟着
        let target = owner.clone();
        let mut shown = false;
        let loaded = cx.observe(&view, move |_, view, cx| {
            if !shown && view.read(cx).transcript_ready() {
                shown = true;
                let cover = AnyView::from(view);
                target.update(cx, |owner, cx| owner.set_cover(Some(cover), cx));
            }
        });
        Cover {
            key,
            owner,
            view,
            _events: [opens, loaded],
        }
    }

    /// 盖的是不是终端 `key`、盖在 `owner` 上。
    pub(super) fn covers(&self, key: &(TermId, u64), owner: &Entity<TerminalView>) -> bool {
        self.key == *key && self.owner.entity_id() == owner.entity_id()
    }

    pub(super) fn view(&self) -> &Entity<ChatView> {
        &self.view
    }

    /// 盖的是不是 `owner`。
    pub(super) fn over(&self, owner: &Entity<TerminalView>) -> bool {
        self.owner.entity_id() == owner.entity_id()
    }

    /// 对话里放大着的图收起来；没有放大着的是 false。
    pub(super) fn close_zoom(&self, cx: &mut App) -> bool {
        self.view.update(cx, |view, cx| view.close_zoom(cx))
    }

    /// 揭掉：画面露出来。
    pub(super) fn lift(self, cx: &mut App) {
        self.owner.update(cx, |owner, cx| owner.set_cover(None, cx));
    }
}

impl TermOverview {
    /// 列表里的终端都勾上、并排查看（界面测试用）。
    #[cfg(test)]
    pub(crate) fn split_listed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let slots: Vec<TermSlot> = (self.hub(cx).iter())
            .flat_map(|group| group.repos.iter())
            .flat_map(|(_, rows)| rows.iter().map(Row::slot))
            .collect();
        for slot in &slots {
            self.toggle_pick(slot, window, cx);
        }
        self.start_split(window, cx);
    }

    /// 右边显示的是不是对话页（界面测试核对用）。
    #[cfg(test)]
    pub(crate) fn chat_shown(&self) -> bool {
        (self.chat.as_ref()).is_some_and(|chat| self.shown.as_ref() == Some(&chat.slot))
    }

    /// 右边的对话输入框、新建会话页里的字（界面测试核对用）。
    #[cfg(test)]
    pub(crate) fn typed(&self, cx: &App) -> String {
        if let Some(composer) = &self.composer {
            return composer.read(cx).typed(cx);
        }
        (self.chat.as_ref())
            .map(|chat| chat.view.read(cx).typed(cx))
            .unwrap_or_default()
    }

    /// 显示着的终端（右边的、并排的每一格）盖没盖着对话（界面测试核对用）。
    #[cfg(test)]
    pub(crate) fn shown_covers(&self, cx: &App) -> Vec<bool> {
        (self.peek.iter())
            .chain(
                self.split
                    .iter()
                    .flat_map(|split| (split.cells.iter()).filter_map(|cell| cell.peek.as_ref())),
            )
            .map(|peek| peek.view.read(cx).covered())
            .collect()
    }

    /// 显示着的终端（右边的、并排的每一格）休眠了、要显示程序的对话就盖上（[`Cover`]）；恢复了、换了
    /// 别的终端、切回了终端就揭掉。每帧画之前调。
    pub(super) fn sync_covers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 并排的格子里都是终端：只有全屏的程序（只剩最后一屏）盖对话
        let cells = (self.split.iter())
            .flat_map(|split| (split.cells.iter()).filter_map(|cell| cell.peek.as_ref()))
            .map(|peek| (peek, false));
        let peeks = (self.peek.iter().map(|peek| (peek, true))).chain(cells);
        let want: Vec<_> = peeks
            .filter_map(|(peek, single)| {
                let view = peek.view.read(cx);
                let chat = |id: &TermId| {
                    single && self.wants_talk(id, self.board.read(cx).chat_first_of(id), cx)
                };
                let (id, agent, at) = view.asleep_transcript(chat, cx)?;
                let conn = view.conn()?;
                Some((
                    (id, at),
                    agent,
                    conn,
                    peek.slot.entry.clone(),
                    peek.view.clone(),
                ))
            })
            .collect();
        let wanted =
            |cover: &Cover| (want.iter()).any(|(key, _, _, _, owner)| cover.covers(key, owner));
        let (keep, gone): (Vec<_>, Vec<_>) = std::mem::take(&mut self.covers)
            .into_iter()
            .partition(|cover| wanted(cover));
        for cover in gone {
            cover.lift(cx);
        }
        self.covers = keep;
        for (key, agent, conn, entry, owner) in want {
            if !self.covers.iter().any(|cover| cover.covers(&key, &owner)) {
                let cover = Cover::new(conn, key, agent, entry, owner, window, cx);
                self.covers.push(cover);
            }
        }
    }
}
