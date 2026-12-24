//! 搜索对话（同网页 `TalkSearch.tsx`）：在这台主机的全部对话里找，归档了的、不是在 Kuai 里开的都在内。搜到的
//! 一个对话一张卡片，点一处就打开它、停在那里。一页页往下搜、画什么由 [`fr_front::talks`] 定；这里管问主机、
//! 键盘和滚动。
//!
//! 看完一个回来还是原样：[`Search`] 离开了也留着，换主机才放。离开了就不接着搜，回来再接。

use std::cell::Cell;
use std::sync::Weak;

use fr_core::program::Program;
use fr_front::board::{Board, GroupKind};
use fr_front::resume;
use fr_front::talks::{
    Outside, PAGE, SHOWN, TalkCard, TalkFinder, TalkHit, TalkOpen, TalkPage, TalkProgram, opened,
};
use gpui_kit::component::spinner::Spinner;

use super::archive::full_when;
use super::*;

/// 停下打字多久开始搜
const PAUSE: Duration = Duration::from_millis(250);
/// 离列表底下不到这么远就再要一些
const AHEAD: f32 = 400.;
/// 选着的那一处离列表上下边至少这么远
const FOLLOW_GAP: f32 = 8.;
/// 卡片的圆角、头的高度，同归档页
const CARD_ROUND: f32 = 10.;
const CARD_HEAD: f32 = 40.;

/// 搜着的这一份。
pub(super) struct Search {
    finder: TalkFinder,
    /// 照 `finder` 画的
    page: TalkPage,
    input: Entity<InputState>,
    typing: Option<Task<()>>,
    asking: Option<Task<()>>,
    /// 上次问的是哪条连接：重连了接着搜
    conn: Option<Weak<Connection>>,
    /// 要够几个对话
    want: usize,
    /// 全部列出来的卡片
    unfolded: HashSet<String>,
    /// 选着的那一处：哪张卡片的第几处；没动过的是头一处
    cursor: Option<(String, usize)>,
    /// 方向键刚换了一处：画的时候滚进视野
    follow: Rc<Cell<bool>>,
    scroll: ScrollHandle,
    _typed: Subscription,
}

impl Search {
    /// 卡片 `card` 列出来的几处。
    fn listed<'a>(&self, card: &'a TalkCard) -> &'a [TalkHit] {
        match self.unfolded.contains(&card.key) {
            true => &card.hits,
            false => &card.hits[..card.hits.len().min(SHOWN)],
        }
    }

    /// 从上到下能选的：第几张卡片的第几处。
    fn picks(&self) -> Vec<(usize, usize)> {
        (self.page.cards.iter().enumerate())
            .flat_map(|(at, card)| (0..self.listed(card).len()).map(move |nth| (at, nth)))
            .collect()
    }

    /// 选着的是 `picks` 里的第几个。
    fn at(&self, picks: &[(usize, usize)]) -> usize {
        let on = self.cursor.as_ref().and_then(|(key, nth)| {
            (picks.iter()).position(|&(at, one)| self.page.cards[at].key == *key && one == *nth)
        });
        on.unwrap_or(0)
    }

    /// 停下：正问着的不要了。
    fn halt(&mut self) {
        self.finder.pause();
        self.asking = None;
        self.typing = None;
    }
}

/// 从搜索结果打开的对话，建好以后在里面接着找什么。
pub(super) struct FindNext {
    term: TermId,
    query: String,
    item: String,
}

/// 右边显示着的外部对话：不是在 Kuai 里开的，只看，能接着它开一个会话。
pub(super) struct OutsidePeek {
    talk: Outside,
    /// 开在哪个目录
    entry: RepoEntry,
    icon: String,
    program: String,
    dir: String,
    view: Entity<ChatView>,
    _events: Subscription,
}

impl TermOverview {
    /// 这台主机能搜索对话。
    pub(super) fn can_search(&self, cx: &App) -> bool {
        let conn = self.app.read(cx).live_conn(&self.host);
        self.searching || conn.is_some_and(|conn| conn.can(fr_core::protocol::CAP_SEARCH))
    }

    /// 右边是搜索页，或者从它点开的一个外部对话。
    pub(super) fn search_shown(&self) -> bool {
        self.searching
    }

    /// 左栏的「搜索对话」、从搜到的后退：右边换成搜索页，上次搜的还在。`query` 是「快速打开」带来的。
    pub(crate) fn show_search(
        &mut self,
        query: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_composer(cx);
        self.close_archive(cx);
        if self.aside.is_some() {
            cx.emit(Go::Sessions);
        }
        self.outside = None;
        self.from_search = false;
        self.find_next = None;
        self.searching = true;
        if self.search.is_none() {
            log::info!("会话页：打开搜索对话");
            self.search = Some(Self::new_search(window, cx));
        }
        if let (Some(query), Some(search)) = (query, &self.search) {
            let input = search.input.clone();
            input.update(cx, |input, cx| {
                input.set_value(query.to_string(), window, cx)
            });
            self.search_now(cx);
        }
        self.focus_search(window, cx);
        self.search_turned(cx);
        cx.notify();
    }

    fn new_search(window: &mut Window, cx: &mut Context<Self>) -> Search {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜索对话内容")));
        let typed =
            cx.subscribe_in(
                &input,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => this.search_typed(cx),
                    InputEvent::PressEnter { .. } => this.search_enter(window, cx),
                    _ => {}
                },
            );
        Search {
            finder: TalkFinder::default(),
            page: TalkPage::default(),
            input,
            typing: None,
            asking: None,
            conn: None,
            want: PAGE,
            unfolded: HashSet::new(),
            cursor: None,
            follow: Rc::default(),
            scroll: ScrollHandle::new(),
            _typed: typed,
        }
    }

    /// 光标进搜索框，里面的字选上。
    pub(super) fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(search) = &self.search {
            search.input.update(cx, |input, cx| {
                input.focus(window, cx);
                input.select_all(window, cx);
            });
        }
    }

    /// 右边不再是搜索页。搜的留着，不接着搜。
    pub(super) fn leave_search(&mut self, cx: &mut Context<Self>) {
        self.from_search = false;
        self.find_next = None;
        self.outside = None;
        if std::mem::take(&mut self.searching) {
            self.pause_search();
            cx.notify();
        }
    }

    /// 不看搜索页了：正问着的不要了，回来接着。
    pub(super) fn pause_search(&mut self) {
        if let Some(search) = &mut self.search {
            search.halt();
        }
    }

    // ---------- 搜 ----------

    /// 改了字：停一会儿再搜；清空了的马上。
    fn search_typed(&mut self, cx: &mut Context<Self>) {
        let wait = cx.background_executor().timer(PAUSE);
        let Some(search) = &mut self.search else {
            return;
        };
        if search.input.read(cx).value().trim().is_empty() {
            return self.search_now(cx);
        }
        search.typing = Some(cx.spawn(async move |this, cx| {
            wait.await;
            this.update(cx, |this, cx| this.search_now(cx)).ok();
        }));
    }

    /// 照框里的字搜。
    fn search_now(&mut self, cx: &mut Context<Self>) {
        let program = match &self.search {
            Some(search) => search.finder.program().to_string(),
            None => return,
        };
        self.search_for(&program, cx);
    }

    /// 照框里的字搜，只搜程序 `program`（空的是全部）。和搜着的一样就接着。
    fn search_for(&mut self, program: &str, cx: &mut Context<Self>) {
        let Some(search) = &mut self.search else {
            return;
        };
        search.typing = None;
        let query = search.input.read(cx).value().to_string();
        if search.finder.set(&query, program) {
            search.asking = None;
            search.want = PAGE;
            search.unfolded.clear();
            search.cursor = None;
            search.scroll.set_offset(Point::default());
        }
        self.search_turned(cx);
    }

    /// 「重试」。
    fn search_again(&mut self, cx: &mut Context<Self>) {
        if let Some(search) = &mut self.search {
            search.finder.again();
            search.asking = None;
        }
        self.search_turned(cx);
    }

    /// 搜到的、会话、连接变了：接着搜，重新算画什么。
    pub(super) fn search_turned(&mut self, cx: &mut Context<Self>) {
        if !self.searching {
            return;
        }
        self.search_on(cx);
        let board = self.front_board(cx);
        if let Some(search) = &mut self.search {
            search.page = search.finder.page(&board);
        }
        cx.notify();
    }

    /// 接着搜，直到够 `want` 个对话、搜完，或者离开了这一页。
    fn search_on(&mut self, cx: &mut Context<Self>) {
        if self.outside.is_some() || !self.visible {
            return;
        }
        let conn = self.app.read(cx).live_conn(&self.host);
        let (Some(conn), Some(search)) = (conn, &mut self.search) else {
            return;
        };
        if search.asking.is_some() {
            return;
        }
        let same = |old: &Weak<Connection>| std::ptr::eq(old.as_ptr(), Arc::as_ptr(&conn));
        if !search.conn.as_ref().is_some_and(same) {
            // 重连了：有没搜成的从头再搜，没有的接着搜
            if search.conn.is_some() && !search.page.failed.is_empty() {
                search.finder.again();
            }
            search.conn = Some(Arc::downgrade(&conn));
        }
        let Some(next) = search.finder.next(search.want) else {
            return;
        };
        let call = conn.session_search(&next.ask);
        search.asking = Some(cx.spawn(async move |this, cx| {
            let found = call.await;
            this.update(cx, |this, cx| {
                if let Some(search) = &mut this.search {
                    search.asking = None;
                    match found {
                        Ok(found) => search.finder.came(next.turn, found),
                        // 断了的不算没搜成：连上以后接着
                        Err(_) if !conn.is_alive() => search.finder.pause(),
                        Err(err) => search.finder.broke(next.turn, &format!("{err:#}")),
                    }
                }
                this.search_turned(cx);
            })
            .ok();
        }));
    }

    /// 列表不满、快到底了：再要一些。
    fn search_more(&mut self, cx: &mut Context<Self>) {
        if let Some(search) = &mut self.search
            && search.page.more
        {
            search.want = search.page.cards.len() + PAGE;
            self.search_turned(cx);
        }
    }

    /// 这台主机的会话、归档，照三端共用的样子。
    fn front_board(&self, cx: &App) -> Board {
        let app = self.app.read(cx);
        let side = fr_ui::runner::on_host(app, &self.host);
        let mut board = Board::new(side.windows);
        board.set_machine(app.ssh_machine(&self.host).unwrap_or_default());
        board.set_home(side.home);
        if let Some(machine) = app.machine(&self.host) {
            board.set_store(machine.store.clone());
        }
        let terms = self.board.read(cx);
        if let Some(list) = terms.infos(&self.host) {
            board.set_sessions(list.cloned().collect());
        }
        let archives = (terms.archive_list()).filter(|(machine, ..)| *machine == self.host);
        board.set_archives(archives.map(|(_, _, info)| info.clone()).collect());
        if let Some(book) = app.task_book(&self.host) {
            board.set_tasks(&book.file);
        }
        board
    }

    // ---------- 键盘 ----------

    /// 搜索页上抢先看的键：↑↓ 选一处，Esc 先清掉字、再回到会话。
    fn on_search_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let mods = &event.keystroke.modifiers;
        if mods.control || mods.alt || mods.platform {
            return;
        }
        match event.keystroke.key.as_str() {
            "down" => self.step_search(true, cx),
            "up" => self.step_search(false, cx),
            "escape" => self.search_escape(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// 搜索页上、光标不在搜索框里时的键，同 [`TermOverview::archive_page_key`]。
    pub(super) fn search_page_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.searching || self.outside.is_some() {
            return false;
        }
        match key {
            "down" => self.step_search(true, cx),
            "up" => self.step_search(false, cx),
            "enter" => self.search_enter(window, cx),
            _ => return false,
        }
        true
    }

    fn search_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = (self.search.as_ref()).map(|search| search.input.clone());
        match input.filter(|input| !input.read(cx).value().is_empty()) {
            Some(input) => {
                input.update(cx, |input, cx| input.set_value("", window, cx));
                self.search_now(cx);
            }
            None => drop(self.back_step(window, cx)),
        }
    }

    /// 选上一处、下一处。没动过的亮着头一处，↓ 到第二处。
    fn step_search(&mut self, down: bool, cx: &mut Context<Self>) {
        let Some(search) = &mut self.search else {
            return;
        };
        let picks = search.picks();
        let at = search.at(&picks);
        let next = match down {
            true => (at + 1).min(picks.len().saturating_sub(1)),
            false => at.saturating_sub(1),
        };
        let next = picks.get(next);
        search.cursor = next.map(|&(at, nth)| (search.page.cards[at].key.clone(), nth));
        search.follow.set(true);
        cx.notify();
    }

    /// Enter：刚输入、还没搜的先搜；不然打开选着的那一处。
    fn search_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(search) = &self.search else { return };
        if search.typing.is_some() {
            return self.search_now(cx);
        }
        let picks = search.picks();
        if let Some(&(at, nth)) = picks.get(search.at(&picks)) {
            self.open_hit(at, nth, window, cx);
        }
    }

    // ---------- 打开 ----------

    /// 打开第 `at` 张卡片的对话，停在它的第 `nth` 处。
    fn open_hit(&mut self, at: usize, nth: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(search) = &mut self.search else {
            return;
        };
        let Some(card) = search.page.cards.get(at).cloned() else {
            return;
        };
        let item = (card.hits.get(nth)).map_or(String::new(), |hit| hit.item.clone());
        // 回来时还选着这一处
        if nth < search.listed(&card).len() {
            search.cursor = Some((card.key.clone(), nth));
        }
        let query = search.finder.query().to_string();
        match card.open {
            TalkOpen::Outside => self.open_outside(&card, &query, &item, window, cx),
            open => self.open_spot(open, &query, &item, window, cx),
        }
    }

    /// 打开开着的会话、归档、任务的运行里的对话，显示成对话，在里面接着找 `query`、停在 `item` 那一条。
    fn open_spot(
        &mut self,
        open: TalkOpen,
        query: &str,
        item: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let term = match &open {
            TalkOpen::Session { id } => id.clone(),
            TalkOpen::Archive { id } => format!("{}{id}", fr_core::protocol::ARCHIVE_TERM),
            TalkOpen::Run { id, .. } => format!("{}{id}", fr_core::protocol::RUN_TERM),
            TalkOpen::Outside => return,
        };
        let term = TermId {
            machine: self.host.clone(),
            term,
        };
        match open {
            TalkOpen::Session { .. } => {
                let Some(row) = self.board.read(cx).row(&term) else {
                    return;
                };
                // 任务的会话不列在这一页，在任务页的那次运行里看
                if let Some(mark) = &row.task {
                    self.outside = None;
                    self.from_search = true;
                    return cx.emit(Go::Run {
                        task: mark.task.clone(),
                        run: mark.run.clone(),
                        term,
                        find: (query.to_string(), item.to_string()),
                    });
                }
                self.talk_show.insert(term.clone(), true);
                self.leave_split(cx);
                self.unfold(&row.entry, cx);
                self.click_term(row.slot(), false, window, cx);
            }
            TalkOpen::Run { task, id } => {
                self.outside = None;
                self.from_search = true;
                return cx.emit(Go::Run {
                    task,
                    run: id,
                    term,
                    find: (query.to_string(), item.to_string()),
                });
            }
            TalkOpen::Archive { id } => {
                let list = self.side_archives(cx);
                let is =
                    |one: &&archive::SideArchive| one.machine == self.host && one.info.id == id;
                let Some(found) = list.iter().find(is) else {
                    return;
                };
                self.talk_show.insert(term.clone(), true);
                self.show_archives(None, window, cx);
                self.open_archive(found, window, cx);
            }
            TalkOpen::Outside => return,
        }
        self.from_search = true;
        self.find_next = Some(FindNext {
            term,
            query: query.to_string(),
            item: item.to_string(),
        });
        cx.notify();
    }

    /// 打开卡片 `card` 那个外部对话。
    fn open_outside(
        &mut self,
        card: &TalkCard,
        query: &str,
        item: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let talk = (self.search.as_ref()).and_then(|search| search.finder.outside(&card.key));
        let conn = self.app.read(cx).live_conn(&self.host);
        let Some(talk) = talk else { return };
        let Some(conn) = conn else {
            let host = self.app.read(cx).machine_name(&self.host);
            let text = tf!("{host} 未连接。", host);
            window.push_notification(Notification::warning(text), cx);
            return;
        };
        log::info!("会话页：查看外部对话 {}", card.key);
        let entry = self.board.read(cx).place_of(&self.host, &talk.cwd, cx);
        let id = TermId {
            machine: self.host.clone(),
            term: format!("talk:{}", card.key),
        };
        let agent = Program::by_id(&talk.program).unwrap_or(Program::OTHER);
        let (place, reference) = (entry.clone(), talk.reference.clone());
        let view = cx.new(|cx| ChatView::outside(conn, id, place, agent, reference, window, cx));
        let from = entry.clone();
        let events = cx.subscribe(&view, move |_, _, event: &ChatEvent, cx| {
            if let ChatEvent::OpenFile { path, at, dir } = event {
                cx.emit(Go::File {
                    entry: from.clone(),
                    path: path.clone(),
                    at: *at,
                    dir: *dir,
                });
            }
        });
        self.pause_search();
        self.focus.focus(window, cx);
        view.update(cx, |view, cx| view.find_at(query, item, window, cx));
        self.outside = Some(OutsidePeek {
            talk,
            entry,
            icon: card.icon.clone(),
            program: card.program.clone(),
            dir: card.dir.clone(),
            view,
            _events: events,
        });
        cx.notify();
    }

    /// 看着的外部对话已经接着开了会话、归档了：看那个。
    pub(super) fn follow_outside(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(peek) = &self.outside else { return };
        let open = opened(
            &self.front_board(cx),
            &peek.talk.program,
            &peek.talk.conversation,
        );
        if open != TalkOpen::Outside {
            let (query, item) = peek.view.read(cx).finding().unwrap_or_default();
            self.open_spot(open, &query, &item, window, cx);
        }
    }

    /// 「继续对话」：在它的目录里新开一个会话接着它。
    fn continue_outside(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(peek) = &self.outside else { return };
        let entry = peek.entry.clone();
        let host = presets::machine_id(machine_of(&entry), cx);
        let Some(start) =
            resume::outside(&host, &peek.talk, &[], (80, 24)).and_then(|open| open.start)
        else {
            return;
        };
        log::info!("会话页：继续外部对话");
        self.outside = None;
        self.new_terminal_first(
            entry,
            String::new(),
            Some(start),
            None,
            None,
            None,
            window,
            cx,
        );
        cx.notify();
    }

    /// 外部对话里放大着的图收起来；没有放大着的是 false。
    pub(super) fn close_outside_zoom(&mut self, cx: &mut Context<Self>) -> bool {
        let peek = self.outside.as_ref();
        peek.is_some_and(|peek| peek.view.update(cx, |view, cx| view.close_zoom(cx)))
    }

    /// 后退一步（标题栏的 ←；归档、外部对话、搜索页上的 Esc）：从搜索结果打开的回到搜索页，在搜索页的回到会话，
    /// 归档的见 [`TermOverview::back_from_archive`]。没有这一步是 false。
    pub(crate) fn back_step(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.outside.is_some() || self.from_search {
            self.show_search(None, window, cx);
            return true;
        }
        if self.searching {
            self.leave_search(cx);
            self.focus.focus(window, cx);
            return true;
        }
        self.back_from_archive(window, cx)
    }

    /// 后退会回到哪（标题栏后退按钮的提示）。
    pub(crate) fn back_label(&self) -> Option<SharedString> {
        if self.outside.is_some() || self.from_search {
            return Some(tr("搜索对话").into());
        }
        if self.searching {
            return Some(trc("页面", "会话").into());
        }
        self.archive_back_label()
    }

    // ---------- 在此对话中搜索 ----------

    /// 显示着的对话里，查找条写的「第几处 / 共几处」、停在哪一条（界面测试核对用）。
    #[cfg(test)]
    pub(crate) fn found(&self, cx: &App) -> Option<(String, String)> {
        let look = self.talk_view()?.read(cx).found()?;
        Some((look.count, look.item))
    }

    /// 右边显示着的对话：外部的、归档的、会话的，盖在存下的画面上的也算；并排时是焦点那一格的。
    fn talk_view(&self) -> Option<Entity<ChatView>> {
        if self.aside.is_some() || self.composer.is_some() {
            return None;
        }
        if self.searching {
            return self.outside.as_ref().map(|peek| peek.view.clone());
        }
        if self.archives_shown() || self.archive.is_some() {
            let peek = self.archive.as_ref()?;
            return peek.cover.as_ref().map(|cover| cover.view().clone());
        }
        let peek = match &self.split {
            Some(split) => (split.cells.get(split.focus)).and_then(|cell| cell.peek.as_ref()),
            None => {
                let shown =
                    (self.chat.as_ref()).filter(|chat| self.shown.as_ref() == Some(&chat.slot));
                if let Some(chat) = shown {
                    return Some(chat.view.clone());
                }
                self.peek.as_ref()
            }
        }?;
        let cover = self.covers.iter().find(|cover| cover.over(&peek.view))?;
        Some(cover.view().clone())
    }

    /// 会话 `id` 的对话显示着、能在里面找。
    pub(super) fn findable(&self, id: &TermId, cx: &App) -> bool {
        self.talk_view().is_some_and(|view| {
            let view = view.read(cx);
            view.id() == id && view.findable()
        })
    }

    /// Ctrl+F、菜单里的「在此对话中搜索…」：显示着的对话打开查找条。
    pub(crate) fn find_in_talk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.talk_view() {
            view.update(cx, |view, cx| view.open_find(window, cx));
        }
    }

    /// 从搜索结果打开的对话建好了：在里面接着找。每帧画之前调。
    pub(super) fn find_opened(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(next) = &self.find_next else { return };
        let Some(view) = (self.talk_view()).filter(|view| *view.read(cx).id() == next.term) else {
            return;
        };
        let (query, item) = (next.query.clone(), next.item.clone());
        self.find_next = None;
        // 画的时候不换焦点
        cx.defer_in(window, move |_, window, cx| {
            view.update(cx, |view, cx| view.find_at(&query, &item, window, cx))
        });
    }

    // ---------- 画 ----------

    /// 右边是搜索页时画的：看着一个外部对话的是它。
    pub(super) fn render_search(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.searching {
            return None;
        }
        if let Some(peek) = &self.outside {
            return Some(self.render_outside(peek, cx));
        }
        let search = self.search.as_ref()?;
        let theme = cx.theme();
        let (bg, muted, fg) = (theme.background, theme.muted_foreground, theme.foreground);
        let host = self.app.read(cx).machine_name(&self.host);
        let header = v_flex()
            .flex_none()
            .px(px(28.))
            .pt(px(22.))
            .pb(px(12.))
            .gap(px(2.))
            .child(
                div()
                    .text_size(ui::text_px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fg)
                    .child(tr("搜索对话")),
            )
            .child(
                ui::clipped(
                    "search-host",
                    tf!("{host} 上的全部对话，包括已归档的", host),
                )
                .text_size(ui::text_px(12.))
                .text_color(muted),
            );
        let page = &search.page;
        let bar = v_flex()
            .flex_none()
            .px(px(22.))
            .pb(px(12.))
            .gap(px(10.))
            .child(
                Input::new(&search.input)
                    .aria_label(tr("搜索对话内容"))
                    .h(px(36.))
                    .cleanable(true)
                    .prefix(ui::icon(IconName::Search).text_color(muted)),
            )
            .when(!page.programs.is_empty(), |bar| {
                let chips = (page.programs.iter().enumerate())
                    .map(|(at, one)| Self::render_program(at, one, cx));
                bar.child(h_flex().flex_wrap().gap(px(4.)).children(chips))
            });
        let failed = (page.failed.iter().enumerate()).map(|(at, line)| {
            let warn = cx.theme().warning;
            h_flex()
                .flex_none()
                .mx(px(22.))
                .mb(px(12.))
                .gap(px(6.))
                .text_size(ui::text_px(13.))
                .text_color(warn)
                .child(Icon::new(IconName::TriangleAlert).size(px(14.)).flex_none())
                .child(
                    ui::clipped(("search-bad", at), line.clone())
                        .test_support()
                        .aria_label(line.clone()),
                )
                .when(at == 0, |row| {
                    row.child(
                        Button::new("search-again")
                            .small()
                            .label(tr("重试"))
                            .on_click(cx.listener(|this, _, _, cx| this.search_again(cx))),
                    )
                })
        });
        let failed: Vec<_> = failed.collect();
        let picks = search.picks();
        let at = search.at(&picks);
        let mut first = 0;
        let mut cards: Vec<AnyElement> = Vec::new();
        for (ix, card) in page.cards.iter().enumerate() {
            let count = search.listed(card).len();
            let on = (first..first + count).contains(&at).then(|| at - first);
            cards.push(self.render_card(search, ix, card, first, on, window, cx));
            first += count;
        }
        let end = (!page.end.is_empty()).then(|| {
            let row = h_flex()
                .id("search-end")
                .test_support()
                .aria_label(page.end.clone())
                .flex_none()
                .justify_center()
                .gap(px(8.))
                .text_color(muted);
            match cards.is_empty() && !page.busy {
                true => row.py(px(48.)).text_size(ui::text_px(13.)),
                false => row.pt(px(10.)).pb(px(4.)).text_size(ui::text_px(12.5)),
            }
            .when(page.busy, |row| {
                row.child(Spinner::new().xsmall().color(muted))
            })
            .child(page.end.clone())
        });
        // 画到列表末尾时看离视野底下多远：近了再要一些
        let more = page.more.then(|| {
            let (view, scroll) = (cx.entity().downgrade(), search.scroll.clone());
            canvas(
                move |bounds, window, cx| {
                    if bounds.top() - scroll.bounds().bottom() < px(AHEAD) {
                        window.defer(cx, move |_, cx| {
                            view.update(cx, |this, cx| this.search_more(cx)).ok();
                        });
                    }
                },
                |_, _, _, _| {},
            )
            .flex_none()
            .h(px(0.))
        });
        Some(
            v_flex()
                .id("search-page")
                .flex_1()
                .min_w_0()
                .h_full()
                .bg(bg)
                .capture_key_down(cx.listener(Self::on_search_key))
                .child(header)
                .child(bar)
                .children(failed)
                .child(
                    v_flex()
                        .id("search-cards")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&search.scroll)
                        .px(px(22.))
                        .pb(px(24.))
                        .gap(px(12.))
                        .children(cards)
                        .children(end)
                        .children(more)
                        .test_support(),
                )
                .into_any_element(),
        )
    }

    /// 只搜哪一家的小块（同「快速打开」的范围）。
    fn render_program(at: usize, one: &TalkProgram, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (border, primary, hover, active) = (
            theme.border,
            theme.primary,
            theme.list_hover,
            theme.list_active,
        );
        let (on, blocked) = (one.on, SharedString::from(one.blocked.clone()));
        let usable = blocked.is_empty();
        let id = one.id.clone();
        let icon = (!one.id.is_empty()).then(|| Self::program_mark(&one.icon, 13., cx));
        h_flex()
            .id(("search-program", at))
            .test_support()
            .aria_label(one.name.clone())
            .aria_selected(on)
            .h(px(26.))
            .px_2()
            .gap_1()
            .rounded(px(ui::RADIUS))
            .border_1()
            .border_color(if on { primary } else { border })
            .text_size(ui::text_px(12.))
            .when(on, |chip| chip.bg(active))
            .when(!usable, |chip| {
                chip.opacity(0.45)
                    .tooltip(move |window, cx| ui::tip(blocked.clone(), window, cx))
            })
            .when(usable, |chip| {
                chip.cursor_pointer()
                    .when(!on, |chip| chip.hover(|s| s.bg(hover)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.search_for(&id, cx);
                        this.focus_search(window, cx);
                    }))
            })
            .children(icon)
            .child(one.name.clone())
            .into_any_element()
    }

    /// 程序的图标。
    fn program_mark(icon: &str, size: f32, cx: &App) -> Icon {
        let color = presets::color(icon, None, cx);
        presets::icon(icon)
            .size(px(size))
            .flex_none()
            .text_color(color)
    }

    /// 搜到的一个对话：头是程序图标、名字、运行环境、「已归档」这些、哪个仓库、什么时候；下面一处一行。
    /// `first` 是它的头一处在全部里排第几，`on` 是选着的第几处。
    #[allow(clippy::too_many_arguments)]
    fn render_card(
        &self,
        search: &Search,
        at: usize,
        card: &TalkCard,
        first: usize,
        on: Option<usize>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (border, hover, active, muted, fg, accent) = (
            theme.border,
            theme.list_hover,
            theme.list_active,
            theme.muted_foreground,
            theme.foreground,
            theme.primary,
        );
        let hits = search.listed(card);
        let more = card.hits.len() - hits.len() + card.more as usize;
        let open = search.unfolded.contains(&card.key) || card.hits.len() <= SHOWN;
        let scratch = matches!(card.kind, GroupKind::Scratch);
        let place = match scratch {
            true => tr("临时会话").to_string(),
            false => card.place.clone(),
        };
        let chip = match scratch {
            true => ui::temp_chip(15., cx),
            false => ui::repo_chip(&place, 15., cx),
        };
        let dir = match scratch {
            true => place.clone(),
            false => card.dir.clone(),
        };
        let full = full_when(card.updated);
        let tag = (!card.tag.is_empty()).then(|| {
            let tip = SharedString::from(card.tag_tip.clone());
            div()
                .id(("search-tag", at))
                .test_support()
                .aria_label(card.tag.clone())
                .flex_none()
                .px(px(4.))
                .border_1()
                .border_color(border)
                .rounded(px(3.))
                .text_size(ui::text_px(12.))
                .text_color(muted)
                .whitespace_nowrap()
                .child(card.tag.clone())
                .when(!tip.is_empty(), |tag| {
                    tag.tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                })
        });
        let head = h_flex()
            .id(("search-card", at))
            .test_support()
            .flex_none()
            .h(px(CARD_HEAD))
            .px(px(14.))
            .gap(px(9.))
            .cursor_pointer()
            .rounded_t(px(CARD_ROUND - 1.))
            .hover(|s| s.bg(hover))
            .on_click(cx.listener(move |this, _, window, cx| this.open_hit(at, 0, window, cx)))
            .child(Self::program_mark(&card.icon, 15., cx))
            .child(
                ui::clipped(("search-title", at), card.title.clone())
                    .test_support()
                    .aria_label(card.title.clone())
                    .flex_1()
                    .text_size(ui::text_px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg),
            )
            .children(
                (card.runner.as_ref())
                    .map(|mark| fr_ui::runner::tag(("search-in", at), mark, window, cx)),
            )
            .children(tag)
            .child(
                h_flex()
                    .min_w_0()
                    .max_w(px(200.))
                    .gap(px(6.))
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
                    .child(chip)
                    .child(ui::clipped_with_tip(("search-place", at), place, dir)),
            )
            .child(
                div()
                    .id(("search-when", at))
                    .flex_none()
                    .min_w(px(74.))
                    .text_right()
                    .whitespace_nowrap()
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
                    .tooltip(move |window, cx| ui::tip(full.clone(), window, cx))
                    .child(archive::short_when(card.updated)),
            );
        let last = hits.len();
        let rows = (hits.iter().enumerate()).map(|(nth, hit)| {
            let on = on == Some(nth);
            let follow = (search.follow.clone(), search.scroll.clone());
            div()
                .id(("search-hit", first + nth))
                .test_support()
                .aria_selected(on)
                .relative()
                .flex_none()
                .pl(px(38.))
                .pr(px(14.))
                .py(px(7.))
                .border_t_1()
                .border_color(border)
                .cursor_pointer()
                .text_size(ui::text_px(13.))
                .line_height(relative(1.55))
                .text_color(if on { fg } else { muted })
                .when(more == 0 && nth + 1 == last, |row| {
                    row.rounded_b(px(CARD_ROUND - 1.))
                })
                .when(on, |row| row.bg(active).child(follow_mark(follow)))
                .when(!on, |row| row.hover(|s| s.bg(hover)))
                .on_click(
                    cx.listener(move |this, _, window, cx| this.open_hit(at, nth, window, cx)),
                )
                .child(div().line_clamp(2).child(hit_text(hit, cx)))
        });
        let rows: Vec<_> = rows.collect();
        let key = card.key.clone();
        let end = card.hits.len().saturating_sub(1);
        let more = (more > 0).then(|| {
            div()
                .id(("search-more", at))
                .test_support()
                .flex_none()
                .pl(px(38.))
                .pr(px(14.))
                .pt(px(6.))
                .pb(px(7.))
                .border_t_1()
                .border_color(border)
                .rounded_b(px(CARD_ROUND - 1.))
                .cursor_pointer()
                .hover(|s| s.bg(hover))
                .text_size(ui::text_px(12.))
                .text_color(accent)
                .child(tf!("另有 {n} 处", n = more))
                .on_click(cx.listener(move |this, _, window, cx| match open {
                    // 列出来的都列了：到对话里接着找
                    true => this.open_hit(at, end, window, cx),
                    false => {
                        if let Some(search) = &mut this.search {
                            search.unfolded.insert(key.clone());
                        }
                        cx.notify();
                    }
                }))
        });
        v_flex()
            .flex_none()
            .rounded(px(CARD_ROUND))
            .border_1()
            .border_color(border)
            .bg(ui::tones(cx).card)
            .overflow_hidden()
            .child(head)
            .children(rows)
            .children(more)
            .into_any_element()
    }

    /// 右边显示着一个外部对话时画的：顶栏「搜索对话 / 标题」（点「搜索对话」回去），横幅，对话。
    fn render_outside(&self, peek: &OutsidePeek, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (bg, muted, fg, hover) = (
            theme.background,
            theme.muted_foreground,
            theme.foreground,
            theme.list_hover,
        );
        let header = h_flex()
            .h(px(HEAD_HEIGHT))
            .flex_none()
            .pl(px(20.))
            .pr(px(12.))
            .gap(px(8.))
            .text_size(ui::text_px(14.))
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(2.))
                    .child(
                        div()
                            .id("outside-back")
                            .test_support()
                            .flex_none()
                            .ml(px(-6.))
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(6.))
                            .text_color(muted)
                            .cursor_pointer()
                            .hover(|s| s.bg(hover).text_color(fg))
                            .child(tr("搜索对话"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.show_search(None, window, cx)
                            })),
                    )
                    .child(div().flex_none().text_color(ui::tones(cx).dim).child("/")),
            )
            .child(Self::program_mark(&peek.icon, 15., cx))
            .child(
                ui::clipped("outside-title", peek.talk.title.clone())
                    .test_support()
                    .aria_label(peek.talk.title.clone())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg),
            );
        let detail = format!(
            "· {} · {} · {}",
            peek.program,
            peek.dir,
            full_when(peek.talk.updated)
        );
        let icon = Icon::new(IconName::MessageSquare).size(px(14.));
        let resume = peek.talk.start.is_some();
        let banner = ui::banner("outside-detail", icon, tr("外部对话"), detail, cx).child(
            Button::new("outside-continue")
                .small()
                .primary()
                .label(tr("继续对话"))
                .disabled(!resume)
                .tooltip(match resume {
                    true => tr("在原目录新建会话并继续对话"),
                    false => tr("此对话无法继续"),
                })
                .on_click(cx.listener(|this, _, window, cx| this.continue_outside(window, cx))),
        );
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(bg)
            .child(header)
            .child(banner)
            .child(div().flex_1().min_h_0().child(peek.view.clone()))
            .into_any_element()
    }
}

/// 命中的一处，匹配的字标着色。
fn hit_text(hit: &TalkHit, cx: &App) -> StyledText {
    let mark = HighlightStyle {
        background_color: Some(cx.theme().warning.opacity(0.3)),
        ..Default::default()
    };
    let (mut text, mut marks) = (String::new(), Vec::new());
    for part in &hit.parts {
        let from = text.len();
        text.push_str(&part.text);
        if part.hit {
            marks.push((from..text.len(), mark));
        }
    }
    StyledText::new(text).with_highlights(marks)
}

/// 选着的那一行里放的：刚用方向键换过来的，滚进视野。
fn follow_mark((follow, scroll): (Rc<Cell<bool>>, ScrollHandle)) -> impl IntoElement {
    canvas(
        move |bounds, window, _| {
            if !follow.take() {
                return;
            }
            let (view, gap) = (scroll.bounds(), px(FOLLOW_GAP));
            let mut offset = scroll.offset();
            if bounds.top() < view.top() + gap {
                offset.y += view.top() + gap - bounds.top();
            } else if bounds.bottom() > view.bottom() - gap {
                offset.y -= bounds.bottom() - (view.bottom() - gap);
            } else {
                return;
            }
            offset.y = offset.y.min(px(0.));
            scroll.set_offset(offset);
            window.request_animation_frame();
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}
