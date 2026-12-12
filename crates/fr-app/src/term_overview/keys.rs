//! 会话页的按键（输入时抢先看的和左栏上的）和改名。

use super::*;

impl TermOverview {
    /// 正往终端里输入时，抢在终端前面看一眼按键：Ctrl+Shift+↑、↓ 沿着侧栏换到上一个、下一个
    /// 终端，接着输入，能跨仓库。收起的工作区、收起的仓库里的跳过（正显示着的那个仓库除外）。
    /// 并排时 Ctrl+Alt+方向键（输入时、在侧栏上都行）、Ctrl+Shift+↑↓（输入时）在几格之间换。
    pub(super) fn on_key_first(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mods = &event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        // 拖着终端排顺序时按 Esc：不排了（不交给终端里的程序）
        if key == "escape" && self.dragging.is_some() && cx.has_active_drag() {
            cx.stop_active_drag(window);
            self.dragging = None;
            self.aim = None;
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if let Some(split) = &self.split {
            let cells = mods.control && mods.alt && !mods.shift && !mods.platform;
            let hop = mods.control && mods.shift && !mods.alt && !mods.platform;
            let typing = self.typing(window, cx);
            if cells || (hop && typing && matches!(key, "up" | "down")) {
                let key = match key {
                    "down" => "right",
                    "up" => "left",
                    other => other,
                };
                if let Some(next) = term_split::step(key, split.focus, split.cells.len()) {
                    cx.stop_propagation();
                    match typing {
                        true => self.focus_cell(next, window, cx),
                        false => self.set_cell(next, cx),
                    }
                }
            }
            return;
        }
        let hop = mods.control && mods.shift && !mods.alt && !mods.platform;
        let down = match key {
            "down" => true,
            "up" => false,
            _ => return,
        };
        if !hop || !self.typing(window, cx) {
            return;
        }
        cx.stop_propagation();
        let side = self.side(&self.hub(cx), cx);
        // 收起的那一层只列着正在看的那条（`listed`），别的跳过
        let order: Vec<TermSlot> = side
            .repos()
            .flat_map(|repo| &repo.listed)
            .map(Row::slot)
            .collect();
        let at = self
            .shown
            .as_ref()
            .and_then(|slot| order.iter().position(|other| other == slot));
        let next = match (at, down) {
            (Some(at), true) => at + 1,
            (Some(at), false) => match at.checked_sub(1) {
                Some(next) => next,
                None => return,
            },
            (None, _) => 0,
        };
        if let Some(slot) = order.get(next) {
            self.select_term(slot.clone(), window, cx);
            self.type_in(window, cx);
        }
    }

    /// 侧栏上的键：↑↓ 选一行（并排时在几格之间换），Enter、→ 进到终端里输入，Ctrl+Enter 打开仓库
    /// （改了「打开所在仓库」的键以后也认），空格勾上、去掉并排查看。
    pub(super) fn on_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 焦点在右边的终端里时，它没要的键也不拿来换行、前往
        if !self.focus.is_focused(window) {
            return;
        }
        let mods = &event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        if let Some(split) = &self.split {
            match key {
                "down" | "up" => {
                    let step = if key == "down" { "right" } else { "left" };
                    if let Some(next) = term_split::step(step, split.focus, split.cells.len()) {
                        self.set_cell(next, cx);
                    }
                }
                "right" | "enter" if !mods.control => self.type_in(window, cx),
                "enter" => self.go(cx),
                "space" => {
                    let at = split.focus;
                    self.remove_cell(at, window, cx);
                }
                _ => return,
            }
            cx.stop_propagation();
            return;
        }
        let side = self.side(&self.hub(cx), cx);
        let picks = Self::picks(&side, &self.archive_folds);
        let on = self.highlight(&side);
        let at = on
            .as_ref()
            .and_then(|on| picks.iter().position(|pick| pick == on));
        let step = |next: usize| picks.get(next).cloned();
        // 「已归档 N」那一行：Enter、空格展开收起，→ 展开，← 收起；归档那一行上 Enter、→ 不进终端
        match (&on, key) {
            (Some(Pick::Fold(fold)), "enter" | "space") => {
                self.toggle_fold(&fold.clone(), cx);
                cx.stop_propagation();
                return;
            }
            (Some(Pick::Fold(fold)), "right" | "left") => {
                let open = self.archive_folds.contains(fold);
                if open != (key == "right") {
                    self.toggle_fold(&fold.clone(), cx);
                }
                cx.stop_propagation();
                return;
            }
            (Some(Pick::Archived(..)), "enter" | "right" | "space") => {
                cx.stop_propagation();
                return;
            }
            _ => {}
        }
        match key {
            "down" => {
                let next = at.map_or(0, |at| (at + 1).min(picks.len().saturating_sub(1)));
                if let Some(pick) = step(next) {
                    self.pick(pick, &side, window, cx);
                }
            }
            "up" => {
                if let Some(pick) = step(at.map_or(0, |at| at.saturating_sub(1))) {
                    self.pick(pick, &side, window, cx);
                }
            }
            "right" => self.type_in(window, cx),
            "enter" if mods.control => self.go(cx),
            "enter" => self.type_in(window, cx),
            "space" => match on {
                Some(Pick::Term(slot) | Pick::Pinned(slot)) => self.toggle_pick(&slot, window, cx),
                _ => return,
            },
            _ => return,
        }
        cx.stop_propagation();
    }

    /// F6、Shift+F6：焦点在侧栏和终端（并排时是焦点格）之间换。
    pub(super) fn switch_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.typing(window, cx) {
            self.focus.focus(window, cx);
        } else {
            self.type_in(window, cx);
        }
        cx.notify();
    }

    /// F2：给侧栏上选着的终端（并排时是焦点格里的）改名。
    pub(super) fn rename_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.renaming.is_some() {
            return;
        }
        let slot = match &self.split {
            Some(split) => split.cells.get(split.focus).map(|cell| cell.slot.clone()),
            None => self.shown.clone(),
        };
        if let Some(slot) = slot {
            self.start_rename(&slot, window, cx);
        }
    }

    // ---------- 改名 ----------

    /// 开始给一个终端改名：侧栏里它那一行的名字换成输入框（收着的仓库、工作区展开，筛掉了的换回
    /// 「全部」）。
    pub(crate) fn start_rename(
        &mut self,
        slot: &TermSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.find(slot, cx) else {
            return;
        };
        self.unfold(&slot.entry, cx);
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("留空使用默认名称")));
        input.update(cx, |state, cx| {
            state.set_value(row.label.to_string(), window, cx);
            state.select_all(window, cx);
        });
        let events =
            cx.subscribe_in(
                &input,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.finish_rename(true, true, window, cx),
                    InputEvent::Blur => this.finish_rename(true, false, window, cx),
                    _ => {}
                },
            );
        input.update(cx, |state, cx| state.focus(window, cx));
        self.renaming = Some(Renaming {
            slot: slot.clone(),
            id: row.id,
            input,
            _events: events,
        });
        cx.notify();
    }

    /// 改完了：`keep` 是确认（Enter、点别处），不然是取消（Esc）；`refocus` 时焦点回到侧栏上（点别处
    /// 确认的不抢焦点）。和默认的名字一样（没改）不算起了名字：程序自己设的标题还会变。
    pub(super) fn finish_rename(
        &mut self,
        keep: bool,
        refocus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(renaming) = self.renaming.take() else {
            return;
        };
        if keep {
            let name = renaming.input.read(cx).value().to_string();
            let row = self.board.read(cx).row(&renaming.id);
            let unchanged = row
                .as_ref()
                .is_some_and(|row| !row.named && row.label.as_ref() == name.trim());
            if !unchanged {
                self.board.update(cx, |board, cx| {
                    board.rename(&renaming.id, &name, window, cx)
                });
            }
        }
        if refocus {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn cancel_rename(&mut self, cx: &mut Context<Self>) {
        if self.renaming.take().is_some() {
            cx.notify();
        }
    }

    /// 侧栏一行里的改名输入框（正在改这个终端的名字时）。
    pub(super) fn rename_box(&self, slot: &TermSlot, cx: &mut Context<Self>) -> Option<AnyElement> {
        let renaming = self.renaming.as_ref().filter(|r| r.slot == *slot)?;
        Some(
            div()
                .id("hub-rename")
                .flex_1()
                .min_w_0()
                .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.finish_rename(false, true, window, cx);
                    }
                }))
                // 点输入框不当作点了这一行
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(Input::new(&renaming.input).small())
                .into_any_element(),
        )
    }
}
