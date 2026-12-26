//! 会话页里盖在存下的画面上的对话（[`Cover`]）：显示着的终端休眠了、归档了。

use super::*;
use fr_core::program::Program;

impl TermOverview {
    /// 读终端 `key` 里程序 `agent` 的对话，读到了盖在 `owner` 上；点了回复里仓库 `entry` 中的文件，到文件页
    /// 打开。`bleed`：画面四周留的边。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn cover(
        conn: Arc<Connection>,
        key: (TermId, u64),
        agent: Program,
        entry: RepoEntry,
        owner: Entity<TerminalView>,
        bleed: Edges<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Cover {
        let place = entry.clone();
        let heard = move |event: &ChatEvent, cx: &mut Context<Self>| {
            if let ChatEvent::OpenFile { path, at, dir } = event {
                cx.emit(Go::File {
                    entry: place.clone(),
                    path: path.clone(),
                    at: *at,
                    dir: *dir,
                });
            }
        };
        Cover::new(conn, key, agent, entry, owner, bleed, heard, window, cx)
    }

    /// 右边盖着 `cover` 的会话恢复了、选的是看对话：连上之前接着显示它（[`Raising`]）。
    fn raise_woken(&mut self, cover: &Cover, cx: &mut Context<Self>) {
        let Some(peek) = (self.peek.as_ref()).filter(|peek| cover.over(&peek.view)) else {
            return;
        };
        let first = self.board.read(cx).chat_first_of(cover.id());
        if cover.view().read(cx).transcript_ready()
            && peek.view.read(cx).awake(cx)
            && self.wants_talk(cover.id(), first, cx)
        {
            let slot = peek.slot.clone();
            self.raise(Some(slot), cover.view().clone(), cx);
        }
    }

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
                let bleed = match single {
                    true => FRAME,
                    false => Edges::default(),
                };
                Some((
                    (id, at),
                    agent,
                    conn,
                    peek.slot.entry.clone(),
                    peek.view.clone(),
                    bleed,
                ))
            })
            .collect();
        let wanted = |cover: &Cover| {
            (want.iter()).any(|(key, _, _, _, owner, bleed)| {
                cover.covers(key, owner) && cover.bleed() == *bleed
            })
        };
        let (keep, gone): (Vec<_>, Vec<_>) = std::mem::take(&mut self.covers)
            .into_iter()
            .partition(|cover| wanted(cover));
        for cover in gone {
            self.raise_woken(&cover, cx);
            cover.lift(cx);
        }
        self.covers = keep;
        for (key, agent, conn, entry, owner, bleed) in want {
            if !self.covers.iter().any(|cover| cover.covers(&key, &owner)) {
                let cover = Self::cover(conn, key, agent, entry, owner, bleed, window, cx);
                self.covers.push(cover);
            }
        }
    }
}
