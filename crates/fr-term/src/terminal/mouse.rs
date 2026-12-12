//! 鼠标：选字、点链接、报给要鼠标的程序、滚轮。

use super::*;

impl TerminalView {
    /// 窗口里的一个位置在屏幕上的第几列、第几行（从 0 起，不管往回翻了多少），报给程序用。
    pub(super) fn screen_cell(&self, position: Point<Pixels>) -> Option<(usize, usize)> {
        let geometry = self.geometry.get();
        let grid = geometry.grid?;
        let at = |offset: Pixels, size: Pixels, count: usize| {
            let cell = (f32::from(offset) / f32::from(size.max(px(1.)))).max(0.) as usize;
            cell.min(count.saturating_sub(1))
        };
        Some((
            at(
                position.x - geometry.origin.x,
                geometry.cell.width,
                grid.cols,
            ),
            at(
                position.y - geometry.origin.y,
                geometry.cell.height,
                grid.rows,
            ),
        ))
    }

    /// 窗口里的一个位置在第几行第几列，偏在这一格的左半边还是右半边。
    pub(super) fn grid_point(&self, position: Point<Pixels>) -> Option<(GridPoint, GridSide)> {
        let geometry = self.geometry.get();
        let grid = geometry.grid?;
        let session = self.session.as_ref()?;
        let x = (f32::from(position.x - geometry.origin.x) / f32::from(geometry.cell.width))
            .clamp(0., grid.cols as f32 - 0.01);
        let y = (f32::from(position.y - geometry.origin.y) / f32::from(geometry.cell.height))
            .clamp(0., grid.rows as f32 - 0.01);
        let side = if x.fract() < 0.5 {
            GridSide::Left
        } else {
            GridSide::Right
        };
        let offset = session.term.lock().grid().display_offset();
        // 固定住的输入区里是现在的屏幕，不按往回翻的行数挪
        let line = self.scroll.fixed.get().line(y as usize, grid.rows, offset);
        let point = GridPoint::new(GridLine(line), GridColumn(x as usize));
        Some((point, side))
    }

    /// 鼠标交不交给程序：程序要了鼠标（opencode、全屏的 Claude Code、开了鼠标的 vim、htop）、没按
    /// Shift、没往回翻时交给它，给的是它要的那几样模式。按着 Shift 是 Kuai 自己选字（和 Windows
    /// 终端一样）。原来只把滚轮报给程序，点击、拖动都留给自己选字，opencode 的按钮点不了。
    pub(super) fn mouse_mode(&self, shift: bool) -> Option<TermMode> {
        // 程序不在了（归档、任务回放、结束了、连接断了）：画面上留着的鼠标模式不算，Kuai 自己选字、滚动
        if !self.is_alive() {
            return None;
        }
        let session = self.session.as_ref()?;
        let term = session.term.lock();
        let mode = *term.mode();
        (!shift && mode.intersects(TermMode::MOUSE_MODE) && term.grid().display_offset() == 0)
            .then_some(mode)
    }

    /// 报一下鼠标（`button` 见 [`keys::mouse_report`]，Alt、Ctrl 在这里加上）。
    pub(super) fn report_mouse(
        &mut self,
        mode: TermMode,
        button: u8,
        release: bool,
        position: Point<Pixels>,
        modifiers: Modifiers,
    ) {
        let Some((col, row)) = self.screen_cell(position) else {
            return;
        };
        let extra = if modifiers.alt { 8 } else { 0 } + if modifiers.control { 16 } else { 0 };
        self.mouse_cell = Some((col, row));
        let (sgr, utf8) = (
            mode.contains(TermMode::SGR_MOUSE),
            mode.contains(TermMode::UTF8_MOUSE),
        );
        if let Some(bytes) = keys::mouse_report(button + extra, release, col, row, sgr, utf8) {
            self.write(bytes);
        }
    }

    /// 按下鼠标键：程序要了鼠标就报给它，不再自己选字、粘贴、弹菜单（返回 true）。按着的时候
    /// 挪动、松开由 `paint` 里挂在整个窗口上的监听接着报，挪出终端、在外面松开也报得到。
    pub(super) fn press_mouse(
        &mut self,
        button: u8,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(mode) = self.mouse_mode(event.modifiers.shift) else {
            return false;
        };
        self.click_focus(window, cx);
        self.report_mouse(mode, button, false, event.position, event.modifiers);
        self.mouse_held = Some(button);
        // 又点了：程序里原来选的字多半没了；左键拖开就是重新选
        self.program_selected = None;
        self.program_drag = (button == 0).then_some(false);
        // 右键：设置里选了菜单时，外面那一层的菜单不弹
        if button == 2 {
            cx.stop_propagation();
        }
        cx.notify();
        true
    }

    /// 按着报过的键挪动：要了拖动、全部移动的程序，挪到另一格时报。
    pub(super) fn held_mouse_moved(&mut self, event: &MouseMoveEvent) {
        let Some(button) = self.mouse_held else {
            return;
        };
        let mode = self.mode();
        if !mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) {
            return;
        }
        if self.screen_cell(event.position) != self.mouse_cell {
            self.report_mouse(mode, button + 32, false, event.position, event.modifiers);
            if let Some(moved) = &mut self.program_drag {
                *moved = true;
            }
        }
    }

    /// 松开报过的键。程序这时已经不要鼠标了就不报（不然成了打进去的字）。
    pub(super) fn release_mouse(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        let Some(button) = self.mouse_held.take() else {
            return;
        };
        // 在程序里拖选完了：记下这时剪贴板里的字。程序松开时自己复制了的（tmux、opencode 设成选中
        // 即复制），之后剪贴板会变，Ctrl+Shift+C 就不再转给它（见 `copy_in_program`）
        if self.program_drag.take() == Some(true) {
            self.program_selected = Some(cx.read_from_clipboard().and_then(|item| item.text()));
        }
        let mode = self.mode();
        if mode.intersects(TermMode::MOUSE_MODE) {
            self.report_mouse(mode, button, true, event.position, event.modifiers);
        }
        cx.notify();
    }

    pub(super) fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 按住 Ctrl 单击链接：打开它，不选字、不报给程序（见 [`links`]）
        if self.click_link(event, window, cx) {
            cx.stop_propagation();
            return;
        }
        if self.press_mouse(0, event, window, cx) {
            return;
        }
        self.click_focus(window, cx);
        let Some((point, side)) = self.grid_point(event.position) else {
            return;
        };
        // 单击开始拖选，双击选一个词，三击选一行
        let kind = match event.click_count {
            0 | 1 => SelectionType::Simple,
            2 => SelectionType::Semantic,
            _ => SelectionType::Lines,
        };
        if let Some(session) = &self.session {
            session.term.lock().selection = Some(Selection::new(kind, point, side));
        }
        self.selecting = true;
        cx.notify();
    }

    pub(super) fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 按着 Ctrl：鼠标底下的链接画上下划线
        self.hover_link(event.position, event.modifiers.control, cx);
        // 什么都没按地挪：要了全部移动的程序（opencode 用它做悬停）挪到另一格时报。按着报过的键时
        // 由窗口上的监听报，这里不重复
        if self.mouse_held.is_none()
            && !self.selecting
            && let Some(mode) = self.mouse_mode(event.modifiers.shift)
            && mode.contains(TermMode::MOUSE_MOTION)
            && self.screen_cell(event.position) != self.mouse_cell
        {
            self.report_mouse(mode, 35, false, event.position, event.modifiers);
        }
        if !self.selecting {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            self.selecting = false;
            return;
        }
        let Some((point, side)) = self.grid_point(event.position) else {
            return;
        };
        if let Some(session) = &self.session
            && let Some(selection) = session.term.lock().selection.as_mut()
        {
            selection.update(point, side);
        }
        cx.notify();
    }

    /// 松开右键、中键：按下时报给了程序的，松开也报。
    pub(super) fn on_other_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.release_mouse(event, cx);
    }

    pub(super) fn on_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 按下时报给了程序的：松开也报。窗口上那个监听要等按下以后画一次才挂上，按下、松开挨得很近
        // （触摸板轻点、模拟的点击）时松开先到，原来就丢了，Kuai 当键一直按着，之后一挪就报成拖动
        self.release_mouse(event, cx);
        let was_selecting = std::mem::take(&mut self.selecting);
        // 只点了一下没拖：不算选了东西
        if let Some(session) = &self.session {
            let mut term = session.term.lock();
            if term.selection.as_ref().is_some_and(Selection::is_empty) {
                term.selection = None;
            }
        }
        // 设置里开了「选中即复制」：松开鼠标时选着字就复制
        if was_selecting && prefs::get(cx).copy_on_select && self.selected_text().is_some() {
            self.copy(cx);
        }
        cx.notify();
    }

    /// 中键：程序要了鼠标就报给它，不然不做什么。
    pub(super) fn on_middle_click(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.press_mouse(1, event, window, cx);
    }

    /// 右键：程序要了鼠标就报给它（按着 Shift 的除外）。点在网址、路径上弹它的菜单（见
    /// [`links::fill_menu`]）；别处选着字就复制，没选就粘贴（和 Windows 终端一样），设置里选了菜单时
    /// 弹复制、粘贴的菜单。菜单挂在外面那一层，这里不让它弹时拦下。
    pub(super) fn on_right_click(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.press_mouse(2, event, window, cx) {
            return;
        }
        self.click_focus(window, cx);
        if self.menu_at(event.position, cx)
            || prefs::get(cx).right_click == fr_ui::settings::RightClick::Menu
        {
            return;
        }
        cx.stop_propagation();
        if self.selected_text().is_some() {
            self.copy(cx);
        } else if self.is_alive() {
            self.paste(cx);
        }
    }

    pub(super) fn on_scroll(
        &mut self,
        event: &ScrollEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = &self.session else {
            return;
        };
        cx.stop_propagation();
        let cell = self.geometry.get().cell.height.max(px(1.));
        let mods = event.modifiers;
        let delta = event.delta.pixel_delta(cell);
        // Windows 把 Shift+滚轮当成横着滚
        let dy = if mods.shift && delta.y == px(0.) {
            delta.x
        } else {
            delta.y
        };
        let moved = f32::from(dy) / f32::from(cell) + self.scroll_rest;
        let mode = *session.term.lock().mode();
        let target = keys::wheel_target(mode, mods.shift);
        // 报给程序的滚一格报一次（和 Windows 终端一样，程序自己定一格翻多少），别的按行数。
        // 触摸板一次只给零点几行，攒够了再算
        let unit = match target {
            WheelTarget::Report => win::wheel_lines(),
            WheelTarget::Arrows | WheelTarget::Scrollback => 1.,
        };
        let steps = (moved / unit).trunc() as i32;
        self.scroll_rest = moved - steps as f32 * unit;
        if steps == 0 {
            return;
        }
        let up = steps > 0;
        let count = steps.unsigned_abs() as usize;
        match target {
            WheelTarget::Report => {
                let Some((col, row)) = self.screen_cell(event.position) else {
                    return;
                };
                let extra = if mods.alt { 8 } else { 0 } + if mods.control { 16 } else { 0 };
                let (sgr, utf8) = (
                    mode.contains(TermMode::SGR_MOUSE),
                    mode.contains(TermMode::UTF8_MOUSE),
                );
                if let Some(report) = keys::wheel_report(up, col, row, extra, sgr, utf8) {
                    self.write(report.repeat(count));
                }
            }
            WheelTarget::Arrows => {
                let key: &[u8] = match (up, mode.contains(TermMode::APP_CURSOR)) {
                    (true, false) => b"\x1b[A",
                    (true, true) => b"\x1bOA",
                    (false, false) => b"\x1b[B",
                    (false, true) => b"\x1bOB",
                };
                self.write(key.repeat(count));
            }
            WheelTarget::Scrollback => {
                session.term.lock().scroll_display(Scroll::Delta(steps));
                cx.notify();
            }
        }
    }
}
