//! 并排查看：勾选、开始和退出并排、格子的增删和焦点、画并排的几格。

use super::*;

impl TermOverview {
    // ---------- 并排查看 ----------

    /// 这个终端勾上了要并排查看，或者正在并排里。
    pub(super) fn picked(&self, slot: &TermSlot) -> bool {
        match &self.split {
            Some(split) => split.cells.iter().any(|cell| cell.slot == *slot),
            None => self.picks.contains(slot),
        }
    }

    /// 勾上、去掉一个要并排查看的终端（侧栏行前的勾、空格、右键菜单）。并排着时是加一格、移出一格。
    pub(crate) fn toggle_pick(
        &mut self,
        slot: &TermSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.find(slot, cx).is_some_and(|row| row.agent.is_some()) {
            return;
        }
        if let Some(split) = &mut self.split {
            match split.cells.iter().position(|cell| cell.slot == *slot) {
                Some(at) => {
                    self.remove_cell(at, window, cx);
                    return;
                }
                None if split.cells.len() >= term_split::MAX_CELLS => {
                    Self::too_many(window, cx);
                    return;
                }
                None => {
                    split.cells.push(Cell {
                        slot: slot.clone(),
                        peek: None,
                    });
                    split.zoom = None;
                }
            }
            self.sync(window, cx);
            cx.notify();
            return;
        }
        match self.picks.iter().position(|other| other == slot) {
            Some(at) => {
                self.picks.remove(at);
            }
            None if self.picks.len() >= term_split::MAX_CELLS => {
                Self::too_many(window, cx);
                return;
            }
            None => self.picks.push(slot.clone()),
        }
        cx.notify();
    }

    pub(super) fn too_many(window: &mut Window, cx: &mut App) {
        let text = tf!(
            "最多并排查看 {n} 个终端",
            n = term_split::MAX_CELLS.to_string()
        );
        window.push_notification(Notification::info(text), cx);
    }

    /// 右键菜单里并排查看的那一项怎么写（见 [`split_item`]）。
    pub(super) fn split_entry(&self, slot: &TermSlot, cx: &App) -> SplitEntry {
        if self.find(slot, cx).is_some_and(|row| row.agent.is_some()) {
            return SplitEntry::Nothing;
        }
        if self.split.is_some() {
            return match self.picked(slot) {
                true => SplitEntry::Remove,
                false => SplitEntry::Add,
            };
        }
        let hub = self.hub(cx);
        let base = self
            .shown
            .as_ref()
            .filter(|shown| *shown != slot)
            .and_then(|shown| row_in(&hub, shown))
            .filter(|row| row.agent.is_none());
        match base {
            Some(row) => SplitEntry::With {
                base: row.slot(),
                name: term_split::menu_name(&fr_term::term_look::term_name(row, cx)),
            },
            None if self.split_choices(&hub, Some(slot), cx).is_empty() => SplitEntry::Nothing,
            None => SplitEntry::Choose,
        }
    }

    /// 能拿来并排的终端，按仓库分组，现在看着的那个仓库排在前面；仓库里和左栏一个顺序（见
    /// [`ordered`]）。`base`：要和它并排的那个（不列它），没有时是显示着的那个。并排着时列的是还没在
    /// 并排里的。
    pub(super) fn split_choices(
        &self,
        hub: &[RepoGroup],
        base: Option<&TermSlot>,
        cx: &App,
    ) -> Vec<Repo> {
        let taken: Vec<&TermSlot> = match &self.split {
            Some(split) => split.cells.iter().map(|cell| &cell.slot).collect(),
            None => base.or(self.shown.as_ref()).into_iter().collect(),
        };
        let pins = &self.app.read(cx).settings.term_hub;
        // 一个仓库在几个工作区里时列了几遍：只要第一遍
        let mut seen: Vec<TermSlot> = Vec::new();
        let mut groups: Vec<Repo> = Vec::new();
        for (entry, rows) in hub.iter().flat_map(|group| &group.repos) {
            let (pinned, own) = ordered(rows, &pins.pinned_terms, &pins.order);
            let rows: Vec<Row> = pinned
                .into_iter()
                .chain(own)
                .filter(|row| {
                    let slot = row.slot();
                    row.agent.is_none() && !taken.contains(&&slot) && !seen.contains(&slot)
                })
                .collect();
            seen.extend(rows.iter().map(Row::slot));
            if !rows.is_empty() {
                groups.push((entry.clone(), rows));
            }
        }
        if let Some(here) = &self.repo {
            groups.sort_by_key(|(entry, _)| entry != here);
        }
        groups
    }

    /// 还有没有能拿来并排的终端：没在并排里的（没并排时是显示着的那个以外的）。工具栏的「并排」、
    /// 并排时的「添加」点不点得了看它。
    pub(super) fn has_split_choice(&self, hub: &[RepoGroup]) -> bool {
        let is = |row: &Row, slot: &TermSlot| row.number == slot.number && row.entry == slot.entry;
        rows_in(hub)
            .filter(|row| row.agent.is_none())
            .any(|row| match &self.split {
                Some(split) => !split.cells.iter().any(|cell| is(row, &cell.slot)),
                None => !self.shown.as_ref().is_some_and(|shown| is(row, shown)),
            })
    }

    /// 把 `slot` 和 `base` 并排查看（`base` 没有时是显示着的那个）：右键「与「…」并排」、工具栏的
    /// 「并排」里挑的。并排着时是加一格（用不到 `base`）。新加的那一格拿到输入焦点。
    pub(super) fn split_pair(
        &mut self,
        base: Option<&TermSlot>,
        slot: &TermSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(split) = &mut self.split {
            let at = match split.cells.iter().position(|cell| cell.slot == *slot) {
                Some(at) => at,
                None if split.cells.len() >= term_split::MAX_CELLS => {
                    Self::too_many(window, cx);
                    return;
                }
                None => {
                    split.cells.push(Cell {
                        slot: slot.clone(),
                        peek: None,
                    });
                    split.cells.len() - 1
                }
            };
            split.zoom = None;
            split.focus = at;
            self.repo = Some(slot.entry.clone());
            self.sync(window, cx);
            self.type_in(window, cx);
            cx.notify();
            return;
        }
        let base = base
            .or(self.shown.as_ref())
            .filter(|base| *base != slot)
            .cloned();
        match base {
            Some(base) => {
                self.picks = vec![base, slot.clone()];
                self.start_split_at(1, window, cx);
            }
            // 没有能和它并排的：照常显示它
            None => {
                self.select_term(slot.clone(), window, cx);
                self.type_in(window, cx);
            }
        }
    }

    /// 并排查看勾上的那几个（2～4 个），焦点进第一格。
    pub(super) fn start_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        log::info!("点了并排查看：已选 {} 个", self.picks.len());
        self.start_split_at(0, window, cx);
    }

    /// 并排查看勾上的那几个，焦点进第 `focus` 格。
    pub(super) fn start_split_at(
        &mut self,
        focus: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.picks.len() < term_split::MIN_CELLS {
            return;
        }
        let picks = std::mem::take(&mut self.picks);
        let focus = focus.min(picks.len() - 1);
        self.cancel_rename(cx);
        // 单个看着的画面放掉（忙着的停着，见 `set_peek`）
        self.set_peek(None, cx);
        self.repo = picks.get(focus).map(|slot| slot.entry.clone());
        self.split = Some(Split {
            cells: picks
                .into_iter()
                .map(|slot| Cell { slot, peek: None })
                .collect(),
            focus,
            zoom: None,
        });
        self.sync(window, cx);
        self.type_in(window, cx);
        cx.notify();
    }

    /// 换下来的画面还在忙（正在往里传文件）就停着，忙完再放。
    pub(super) fn park(&mut self, peek: Option<Peek>, cx: &mut Context<Self>) {
        if let Some(peek) = peek
            && peek.view.read(cx).busy()
        {
            self.parked.push(peek);
            self.watch_parked(cx);
        }
    }

    /// 退出并排：回到单个，显示焦点格里的那个（接着用它的画面），焦点进去。
    pub(super) fn exit_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(split) = self.split.take() else {
            return;
        };
        let mut keep = None;
        let mut focused = None;
        for (at, cell) in split.cells.into_iter().enumerate() {
            if at == split.focus {
                focused = Some(cell.slot);
                keep = cell.peek;
            } else {
                self.park(cell.peek, cx);
            }
        }
        if let Some(slot) = focused {
            self.repo = Some(slot.entry.clone());
            self.cursor = Cursor::Term;
            self.shown = Some(slot);
        }
        self.peek = keep;
        self.sync(window, cx);
        self.type_in(window, cx);
        cx.notify();
    }

    /// 不再并排（新开终端、别处要看别的终端）：几格的画面放掉，勾上的也不要了。
    pub(super) fn leave_split(&mut self, cx: &mut Context<Self>) {
        self.picks.clear();
        let Some(split) = self.split.take() else {
            return;
        };
        for cell in split.cells {
            self.park(cell.peek, cx);
        }
        cx.notify();
    }

    /// 把一格移出并排；只剩一格时回到单个。
    pub(super) fn remove_cell(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(split) = &mut self.split else {
            return;
        };
        if at >= split.cells.len() {
            return;
        }
        let cell = split.cells.remove(at);
        split.zoom = None;
        if split.focus > at || split.focus >= split.cells.len() {
            split.focus = split.focus.saturating_sub(1);
        }
        let few = split.cells.len() < term_split::MIN_CELLS;
        self.park(cell.peek, cx);
        if few {
            self.exit_split(window, cx);
            return;
        }
        self.sync(window, cx);
        cx.notify();
    }

    /// 焦点格换成第 `at` 格（侧栏上 ↑↓），焦点不动。
    pub(super) fn set_cell(&mut self, at: usize, cx: &mut Context<Self>) {
        if let Some(split) = &mut self.split
            && at < split.cells.len()
        {
            split.focus_on(at);
            self.repo = Some(split.cells[at].slot.entry.clone());
            cx.notify();
        }
    }

    /// 焦点格换成第 `at` 格，焦点进去（点格子、Ctrl+Alt+方向键）。
    pub(super) fn focus_cell(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.set_cell(at, cx);
        self.type_in(window, cx);
    }

    /// 放大第 `at` 格；已经放大着的还原。
    pub(super) fn zoom_cell(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(split) = &mut self.split {
            split.zoom = match split.zoom {
                Some(zoomed) if zoomed == at => None,
                _ => Some(at),
            };
        }
        self.focus_cell(at, window, cx);
    }

    /// 让并排的几格跟上：终端没了的移出（剩一格时回到单个），没接上的接上，换了连接、被别处重启的
    /// 重新接。和单个的一样是「只看」，往里输入时大小改成格子放得下的。
    pub(super) fn sync_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hub = self.hub(cx);
        let typing = self.typing(window, cx);
        let Some(split) = self.split.as_mut() else {
            return;
        };
        let before = split.cells.len();
        split
            .cells
            .retain(|cell| row_in(&hub, &cell.slot).is_some());
        if split.cells.len() != before {
            split.zoom = None;
            split.focus = split.focus.min(split.cells.len().saturating_sub(1));
        }
        if split.cells.len() < term_split::MIN_CELLS {
            self.exit_split(window, cx);
            return;
        }
        let mut stale: Vec<(usize, Row, std::sync::Arc<fr_channel::Connection>)> = Vec::new();
        let board = self.board.read(cx);
        for (at, cell) in split.cells.iter_mut().enumerate() {
            let Some(row) = row_in(&hub, &cell.slot) else {
                continue;
            };
            let Some(conn) = board.conn(&row.id.machine) else {
                cell.peek = None;
                continue;
            };
            let current = cell.peek.as_ref().is_some_and(|peek| {
                peek.id.as_ref() == Some(&row.id)
                    && peek
                        .view
                        .read(cx)
                        .conn()
                        .is_none_or(|old| std::sync::Arc::ptr_eq(&old, &conn))
            });
            if !current {
                stale.push((at, row.clone(), conn));
            }
        }
        for (at, row, conn) in stale {
            let view =
                cx.new(|cx| TerminalView::watch(&conn, &row.id, row.cols, row.rows, window, cx));
            let events = self.link_view(&view, &row.entry, cx);
            let old = self
                .split
                .as_mut()
                .and_then(|split| split.cells.get_mut(at))
                .and_then(|cell| {
                    let peek = Peek {
                        slot: cell.slot.clone(),
                        id: Some(row.id.clone()),
                        view,
                        owned: false,
                        _events: events,
                    };
                    cell.peek.replace(peek)
                });
            self.park(old, cx);
        }
        if typing {
            self.type_in(window, cx);
        }
    }

    /// 并排时的右边：上面一条（并排查看、几个、怎么输入、退出并排），中间是格子，底下一条提示。
    pub(super) fn render_split(
        &self,
        hub: &[RepoGroup],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(split) = &self.split else {
            return div().into_any_element();
        };
        let theme = cx.theme();
        let (bg, muted, chip_bg, primary) = (
            theme.background,
            theme.muted_foreground,
            theme.secondary,
            theme.primary,
        );
        let typing = self.typing(window, cx);
        let (full, more) = (
            split.cells.len() >= term_split::MAX_CELLS,
            self.has_split_choice(hub),
        );
        let this = cx.entity().downgrade();
        let handler =
            |run: fn(&mut TermOverview, usize, &mut Window, &mut Context<TermOverview>),
             at: usize|
             -> Handler {
                let this = this.clone();
                Rc::new(move |window, cx| {
                    this.update(cx, |view, cx| run(view, at, window, cx)).ok();
                })
            };
        let indices: Vec<usize> = match split.zoom {
            Some(at) if at < split.cells.len() => vec![at],
            _ => (0..split.cells.len()).collect(),
        };
        let app = self.app.read(cx);
        let cells: Vec<AnyElement> = indices
            .iter()
            .map(|&at| {
                let cell = &split.cells[at];
                let row = row_in(hub, &cell.slot);
                let head = match row {
                    Some(row) => term_split::Head {
                        name: fr_term::term_look::term_name(row, cx),
                        place: Self::cell_place(app, row),
                        state: fr_term::term_look::state_text(row),
                        state_color: fr_term::term_look::state_color(row, cx),
                        dot: Self::dot_color(row, cx),
                        focused: at == split.focus,
                        zoomed: split.zoom == Some(at),
                    },
                    None => term_split::Head {
                        name: tr("终端").into(),
                        place: SharedString::default(),
                        state: SharedString::default(),
                        state_color: muted,
                        dot: muted,
                        focused: at == split.focus,
                        zoomed: split.zoom == Some(at),
                    },
                };
                let body = match (&cell.peek, row) {
                    (Some(peek), _) => div()
                        .size_full()
                        .child(peek.view.clone())
                        .into_any_element(),
                    (None, Some(row)) if !row.online => term_split::placeholder(
                        tf!(
                            "{host} 未连接，终端仍在主机上运行。",
                            host = app.machine_name(&row.id.machine)
                        )
                        .into(),
                        cx,
                    ),
                    _ => term_split::placeholder(tr("正在连接…").into(), cx),
                };
                term_split::cell(
                    ("hub-cell", at),
                    head,
                    body,
                    handler(Self::focus_cell, at),
                    handler(Self::zoom_cell, at),
                    handler(Self::remove_cell, at),
                    cx,
                )
                .into_any_element()
            })
            .collect();
        let target = split
            .cells
            .get(split.focus)
            .and_then(|cell| row_in(hub, &cell.slot))
            .map(|row| fr_term::term_look::term_name(row, cx));
        // 最小的那格大概多大：右边的宽高按格数分（放大着的是整块）
        let viewport = window.viewport_size();
        let side = self.side_width(f32::from(viewport.width), cx);
        let (w, h) = (
            f32::from(viewport.width) - side - 12.,
            f32::from(viewport.height) - HEAD_HEIGHT - 26. - 12. - 40.,
        );
        let size = match (indices.len(), split.cells.len()) {
            (1, _) | (_, 0..=1) => (w, h),
            (_, 2) => (w / 2., h),
            _ => (w / 2., h / 2.),
        };
        let focus_key = fr_ui::keymap::label("hub.focus", cx).unwrap_or_else(|| "F6".into());
        let hint: SharedString = match typing {
            true => tf!("输入中 · {key} 回到侧栏", key = focus_key).into(),
            false => tf!("按 {key} 或点击格子输入", key = focus_key).into(),
        };
        // 和会话的顶栏一样（第五版 `.mh`）：不画底下的线
        let bar = h_flex()
            .h(px(HEAD_HEIGHT))
            .flex_none()
            .pl(px(20.))
            .pr(px(12.))
            .gap(px(8.))
            .child(ui::icon(IconName::Columns2).text_color(muted))
            .child(
                div()
                    .flex_none()
                    .text_size(ui::text_px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("并排查看")),
            )
            .child(
                div()
                    .flex_none()
                    .h(px(18.))
                    .px(px(7.))
                    .rounded_full()
                    .bg(chip_bg)
                    .text_size(px(11.))
                    .line_height(px(18.))
                    .text_color(muted)
                    .child(tf!("{n} 个", n = split.cells.len().to_string())),
            )
            .child(div().flex_1().min_w(px(4.)))
            .child(
                ui::clipped("hub-split-hint", hint)
                    .flex_shrink(100.)
                    .mr(px(6.))
                    .text_xs()
                    .text_color(if typing { primary } else { muted }),
            )
            .child(
                term_split::add_button("hub-split-add", full, more)
                    .dropdown_menu(split_menu(this.clone(), None)),
            )
            .child(
                Button::new("hub-split-exit")
                    .small()
                    .flex_none()
                    .icon(ui::icon(IconName::Square))
                    .label(tr("退出并排"))
                    .tooltip(tr("仅显示焦点终端"))
                    .on_click(cx.listener(|this, _, window, cx| this.exit_split(window, cx))),
            );
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(bg)
            .child(bar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .p(px(6.))
                    .flex()
                    .child(term_split::grid(cells).size_full()),
            )
            .child(term_split::foot(target, Some(size), cx))
            .into_any_element()
    }

    /// 格头上写的位置：仓库，主机上的带主机名。
    pub(super) fn cell_place(app: &AppState, row: &Row) -> SharedString {
        let repo = app.repo_name(&row.entry);
        match row.entry.server.is_some() {
            true => format!("{repo} · {}", Self::place(app, &row.entry)).into(),
            false => repo,
        }
    }
}
