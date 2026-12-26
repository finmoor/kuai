//! 左栏里的一行行：勾、状态点、悬停提示、会话行、仓库行、临时会话那一层。

use super::*;

impl TermOverview {
    /// 侧栏一行前面的勾：勾上要并排查看的（并排着时是在不在并排里）。平时鼠标移到这一行上才出现，
    /// 勾了一个以后都出现。
    pub(super) fn pick_box(
        &self,
        index: usize,
        slot: &TermSlot,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let (primary, muted, bg) = (theme.primary, theme.muted_foreground, theme.background);
        let checked = self.picked(slot);
        let picking = !self.picks.is_empty() || self.split.is_some();
        let slot = slot.clone();
        let tip = match checked {
            true => tr("移出并排查看"),
            false => tr("加入并排查看"),
        };
        div()
            .id(("hub-pick", index))
            .flex_none()
            .size(px(14.))
            .rounded(px(4.))
            .border_1()
            .border_color(if checked { primary } else { muted })
            .bg(if checked { primary } else { bg })
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .when(checked, |el| {
                el.child(
                    Icon::new(IconName::Check)
                        .size(px(10.))
                        .text_color(gpui_kit::white()),
                )
            })
            .when(!checked && !picking, |el| {
                el.invisible().group_hover("hub-row", |s| s.visible())
            })
            .tooltip(move |window, cx| ui::tip(tip, window, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.toggle_pick(&slot, window, cx);
            }))
    }

    /// 重新连上一台主机（断开时侧栏分节头、画面上的「重新连接」）。
    pub(super) fn reconnect(&mut self, machine: &str, cx: &mut Context<Self>) {
        let machine = machine.to_string();
        self.app.update(cx, |app, cx| match machine.as_str() {
            LOCAL => drop(app.connect_local(cx)),
            id => drop(app.connect(id, cx)),
        });
        cx.notify();
    }

    /// 格头前面圆点的颜色：要人处理的警示色（出错的红色），有新回复、运行中主色。
    pub(super) fn dot_color(row: &Row, cx: &App) -> Hsla {
        fr_term::term_look::state_color(row, cx)
    }

    /// 鼠标停在一个终端上时的提示：叫什么、哪个仓库的、状态，里面除了 shell 还在跑的程序（图标只分得
    /// 出是哪一类），再说一句这个状态是怎么回事。
    pub(super) fn term_tip(&self, row: &Row, cx: &App) -> String {
        let app = self.app.read(cx);
        let repo = app.repo_name(&row.entry);
        // 括号、逗号要翻译：英文界面里是半角的
        let mut lines = vec![tf!(
            "{name} · {repo} · {state}",
            name = fr_term::term_look::term_name(row, cx),
            repo,
            state = fr_term::term_look::state_text(row)
        )];
        // 没起来的写原因
        lines.extend(
            row.failed()
                .map(|brief| brief.error.clone())
                .filter(|why| !why.is_empty()),
        );
        // 休眠的终端（恢复中、没接上的也算）程序没在跑：不写在跑的程序、静默的说明，写休眠的那句
        let slept = (row.slept.as_ref()).filter(|_| row.online);
        let programs = row.programs.as_ref().filter(|names| {
            slept.is_none() && row.talk.is_none() && row.alive && row.online && !names.is_empty()
        });
        if let Some(names) = programs {
            // 不知道名字的是空串（PowerShell 自己执行的命令、看不到别的用户的进程）
            let names: Vec<&str> = names
                .iter()
                .map(|name| name.trim())
                .filter(|name| !name.is_empty())
                .collect();
            lines.push(match names.is_empty() {
                true => tr("程序运行中").to_string(),
                false => tf!("正在运行：{names}", names = names.join(tr("、"))),
            });
        }
        let agent = matches!(row.kind, fr_term::term_board::Kind::Agent(_));
        if !row.online {
            lines.push(tf!(
                "{host} 未连接，终端仍在主机上运行。",
                host = app.machine_name(&row.id.machine)
            ));
        } else if row.away {
            lines.push(tr("选中终端即清除标记。").to_string());
        } else if slept.is_some() {
            // 写在下面
        } else if row.alive && agent && matches!(row.state, TermState::Quiet | TermState::Waiting) {
            // AI 程序静默：行上已写明状态
        } else if row.alive && row.state == TermState::Quiet {
            lines.push(tr("普通命令静默时不提醒。").to_string());
        }
        // 休眠的终端：释放了多少、为什么，怎么恢复（画面上方横幅里的「继续」）
        if let Some(slept) = slept {
            lines.push(match (&slept.failed, slept.reason, slept.freed) {
                (Some(why), ..) => tf!(
                    "恢复失败：{why}",
                    why = why.lines().next().unwrap_or_default()
                ),
                (None, fr_core::protocol::SleepReason::Restart, _) => tr("重启时结束").to_string(),
                (None, _, Some(bytes)) => {
                    tf!("已释放 {size}", size = fr_core::files::human_size(bytes))
                }
                (None, ..) => tr("已休眠").to_string(),
            });
        }
        if let Some(mark) = (self.runner_mark(row, cx)).filter(|_| self.slim) {
            lines.push(mark.tip);
        }
        if row.named {
            lines.push(tr("自定义名称").to_string());
        }
        lines.join("\n")
    }

    /// 它在哪台电脑上：经别的电脑连的写成「B，经由 A」。
    pub(crate) fn place(app: &AppState, entry: &RepoEntry) -> SharedString {
        let machine = machine_of(entry);
        match split_relay(machine) {
            Some((via, _)) => tf!(
                "{name} · 经由 {via}",
                name = app.machine_name(machine),
                via = app.machine_name(via)
            )
            .into(),
            None => app.machine_name(machine),
        }
    }

    // ---------- 左栏（第五版：仓库一层、会话在下） ----------

    /// 行尾鼠标移上去才出现的按钮：盖在状态上（状态这时藏起来）。悬停的样式只在画的时候起作用、
    /// 不改排版，所以按钮一直占着位置，只是平时不画。左栏窄时下面是名字：垫上这一行的底色。
    fn row_actions(&self, on: bool, cx: &App) -> Div {
        let theme = cx.theme();
        let under = theme.sidebar.blend(match on {
            true => theme.sidebar_accent,
            false => theme.list_hover,
        });
        h_flex()
            .absolute()
            .top_0()
            .h(px(ROW_HEIGHT))
            .right(px(6.))
            .gap(px(1.))
            .when(self.slim, |el| el.bg(under))
            .invisible()
            .group_hover("hub-row", |s| s.visible())
    }

    /// 左栏的一行（第五版 `.fr`）：一样的圆角，选中、悬停的底色；左边的缩进由各行定。`tall` 是名字
    /// 下面多一行最后一行字。
    pub(super) fn row_shell(
        id: impl Into<ElementId>,
        on: bool,
        tall: bool,
        cx: &App,
    ) -> Stateful<Div> {
        side_row::row_shell(id, "hub-row", on, cx)
            .when(tall, |el| el.h(px(TALL_ROW)))
            .pr(px(10.))
    }

    /// 侧栏里终端的那一行能拖着排顺序（`spot`：仓库下面的、「已固定」里的）：拖的那一行画淡。对着的
    /// 那一行表示放在哪的横线（[`Self::aim_line`]）由各行画在最后，免得被选中的底色盖住。
    pub(super) fn drag_row(
        &self,
        outer: Stateful<Div>,
        spot: Spot,
        row: &Row,
        pinned: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let slot = row.slot();
        let drag = DragTerm::new(row, pinned, cx.entity().downgrade());
        let dragging = self.dragging.as_ref() == Some(&slot);
        let for_drop = slot.clone();
        outer
            .relative()
            .when(dragging, |el| el.opacity(0.4))
            .on_drag(drag, |drag, grab, _, cx| drag.start(grab, cx))
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<DragTerm>, _, cx| {
                    this.aim_at(spot, &slot, event, cx)
                }),
            )
            .on_drop(cx.listener(move |this, drag: &DragTerm, window, cx| {
                this.drop_on(spot, &for_drop, drag, window, cx)
            }))
    }

    /// 列表里的小标题（第五版 `.gh`：「已固定」）。
    pub(super) fn group_head(icon: IconName, label: &'static str, cx: &App) -> AnyElement {
        h_flex()
            .flex_none()
            .h(px(26.))
            .mt(px(8.))
            .px(px(10.))
            .gap(px(8.))
            .text_size(ui::text_px(12.))
            .text_color(ui::tones(cx).dim)
            .child(Icon::new(icon).size(px(12.)).flex_none())
            .child(label)
            .into_any_element()
    }

    /// 行尾的状态（第五版 `.rt`，见 [`fr_term::term_look::row_status`]）：等待确认、等待回答（琥珀）、
    /// 出错（红）、有新回复（主色的点加多久以前，离开期间有更新的也算）、运行中，别的写多久以前；主机没
    /// 连着写「未连接」，程序结束了写「已退出」。
    pub(super) fn status_badge(&self, row: &Row, cx: &App) -> Div {
        fr_term::term_look::row_status(row, self.slim, cx)
    }

    /// 在这个仓库里新建定时任务（仓库行的右键菜单）。
    pub(super) fn new_task_in(
        &mut self,
        entry: &RepoEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let start = fr_tasks::tasks::editor::Start::New {
            machine: Some(machine_of(entry).to_string()),
            repo: Some(entry.path.clone()),
            preset: None,
            model: String::new(),
            effort: String::new(),
            prompt: String::new(),
        };
        self.open_task_editor(start, window, cx);
    }

    /// 「设为定时任务…」：带入这个终端的预设、仓库，第一条消息（显示着、有消息刻度时）当提示词。
    pub(super) fn make_task(
        &mut self,
        slot: &TermSlot,
        term: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let started = (self.find(slot, cx))
            .filter(|row| term.is_none_or(|term| row.id.term == term))
            .and_then(|row| row.start);
        let all = presets::all(fr_ui::machines::machine_of(&slot.entry), cx);
        let (preset, model, effort) = match started.and_then(|start| started_with(&all, &start)) {
            Some((id, model, effort)) => (Some(id), model, effort),
            None => (None, String::new(), String::new()),
        };
        let prompt = self
            .peek
            .iter()
            .chain(self.parked.iter())
            .find(|peek| peek.slot == *slot)
            .and_then(|peek| peek.view.read(cx).first_message())
            .unwrap_or_default();
        let start = fr_tasks::tasks::editor::Start::New {
            machine: Some(machine_of(&slot.entry).to_string()),
            repo: Some(slot.entry.path.clone()),
            preset,
            model,
            effort,
            prompt,
        };
        self.open_task_editor(start, window, cx);
    }

    pub(super) fn open_task_editor(
        &mut self,
        start: fr_tasks::tasks::editor::Start,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.entity().downgrade();
        fr_tasks::tasks::editor::open(
            self.app.clone(),
            start,
            Box::new(move |machine, id, cx| {
                view.update(cx, |_, cx| cx.emit(Go::Task { machine, id }))
                    .ok();
            }),
            window,
            cx,
        );
    }

    /// 会话的名字：主机没连着、程序结束了的淡一档，要人处理、有新回复的加粗；双击改名。正在改名时换成
    /// 输入框。
    pub(super) fn term_label(
        &self,
        id: impl Into<ElementId>,
        row: &Row,
        editable: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let slot = row.slot();
        if editable && let Some(editor) = self.rename_box(&slot, cx) {
            return editor;
        }
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        div()
            .id(id)
            .flex_1()
            .min_w_0()
            .truncate()
            .text_color(match (row.alive && row.online, row.dimmed()) {
                (true, false) => fg,
                (true, true) => fg.opacity(0.5),
                (false, _) => muted,
            })
            .when(row.needs() || row.unread(), |el| {
                el.font_weight(FontWeight::SEMIBOLD)
            })
            .child(fr_term::term_look::term_name(row, cx))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.click_count() >= 2 {
                    cx.stop_propagation();
                    this.start_rename(&slot, window, cx);
                }
            }))
            .into_any_element()
    }

    /// 设置里开了「显示最后一行」时名字下面那一行（等宽小字，和名字对齐）。
    pub(super) fn last_line(&self, row: &Row, cx: &App) -> Option<Div> {
        let app = self.app.read(cx);
        if !app.settings.term_alerts.last_line {
            return None;
        }
        let text: SharedString = match (row.online, row.last.trim().is_empty()) {
            (false, _) => "—".into(),
            (true, true) => SharedString::default(),
            (true, false) => row.last.trim().to_string().into(),
        };
        Some(
            div()
                .w_full()
                .h(px(15.))
                .pl(px(24.))
                .truncate()
                .font_family(app.settings.terminal.font.clone())
                .text_size(px(11.))
                .line_height(px(15.))
                .text_color(ui::tones(cx).dim)
                .child(text),
        )
    }

    /// 一行会话的内容：程序图标、名字，后面 `tail`（状态这些，鼠标移上去藏起来）；有最后一行字的
    /// 放在下面。
    pub(super) fn term_line(
        &self,
        id: impl Into<ElementId>,
        row: &Row,
        editable: bool,
        tail: Div,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let line = h_flex()
            .w_full()
            .gap(px(9.))
            .child(fr_term::term_look::agent_icon(row, cx))
            .child(self.term_label(id, row, editable, cx))
            .child(tail.group_hover("hub-row", |s| s.invisible()));
        match self.last_line(row, cx) {
            Some(second) => v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(line.h(px(20.)))
                .child(second)
                .into_any_element(),
            None => line.flex_1().min_w_0().into_any_element(),
        }
    }

    /// 「已固定」里的一个会话（第五版 `.fr.top`）：顶格，名字后面是它的仓库；鼠标移上去行尾是取消
    /// 固定。
    pub(super) fn render_pinned_term(
        &self,
        index: usize,
        row: &Row,
        on: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let dim = ui::tones(cx).dim;
        let repo: SharedString = match fr_core::protocol::is_session_dir(&row.entry.path) {
            true => tr("临时会话").into(),
            false => self.app.read(cx).repo_name(&row.entry),
        };
        let slot = row.slot();
        let (for_click, for_unpin) = (slot.clone(), slot.clone());
        let tip = self.term_tip(row, cx);
        let unpin = side_row::row_button(("hub-unpin", index), IconName::PinOff, cx)
            .tooltip(|window, cx| ui::tip(tr("取消固定"), window, cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_pin_term(&for_unpin, cx);
            }));
        let tail = h_flex()
            .flex_none()
            .gap(px(9.))
            .when(!self.slim, |tail| {
                tail.child(
                    div()
                        .flex_none()
                        .max_w(px(96.))
                        .truncate()
                        .text_size(ui::text_px(12.))
                        .text_color(dim)
                        .child(repo.clone()),
                )
            })
            .children(self.runner_icon(("hub-pinned-in", index), row, cx))
            .child(self.status_badge(row, cx));
        let tall = self.last_line(row, cx).is_some();
        let outer = Self::row_shell(("hub-pinned-term", index), on, tall, cx).pl(px(10.));
        let outer = self.drag_row(outer, Spot::Pinned, row, true, cx);
        let line = self.term_line(("hub-pinned-name", index), row, true, tail, cx);
        outer
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.click_term(for_click.clone(), true, window, cx);
            }))
            .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
            .child(line)
            .child(self.row_actions(on, cx).child(unpin))
            .children(self.aim_line(Spot::Pinned, &slot, cx))
            .context_menu(term_menu(cx.entity().downgrade(), slot, true))
            .into_any_element()
    }

    /// 会话在哪种运行环境里；在主机上运行的没有。
    pub(super) fn runner_mark(&self, row: &Row, cx: &App) -> Option<RunnerMark> {
        let picked = row.start.as_ref().and_then(|start| start.runner.as_ref());
        runner::mark_on(self.app.read(cx), &row.id.machine, picked)
    }

    /// 左栏里那一行的图标；左栏窄的时候不画，写在提示里。
    fn runner_icon(&self, id: (&'static str, usize), row: &Row, cx: &App) -> Option<AnyElement> {
        if self.slim {
            return None;
        }
        Some(runner::icon(id, &self.runner_mark(row, cx)?, cx))
    }

    /// 仓库下面的一个会话（第五版 `.fr`）：和仓库名对齐缩进，固定着的带图钉；鼠标移上去行尾换成
    /// 固定和结束（AI 会话是归档）。缩进的空里是并排查看的勾。点一下显示它、焦点进去，双击名字改名。
    pub(super) fn render_term(
        &self,
        index: usize,
        row: &Row,
        on: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let dim = ui::tones(cx).dim;
        let slot = row.slot();
        let pinned = self.pinned_term(&slot, cx);
        let (for_click, for_pin, for_end) = (slot.clone(), slot.clone(), slot.clone());
        let tip = self.term_tip(row, cx);
        let (pin_tip, pin_icon) = match pinned {
            true => (tr("取消固定"), IconName::PinOff),
            false => (tr("固定"), IconName::Pin),
        };
        let pin = side_row::row_button(("hub-pin-term", index), pin_icon, cx)
            .tooltip(move |window, cx| ui::tip(pin_tip, window, cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_pin_term(&for_pin, cx);
            }));
        let end_tip = match self.closes_by_archive(row, cx) {
            true => tr("归档"),
            false => tr("结束终端"),
        };
        let end = side_row::row_button(("hub-end-term", index), IconName::X, cx)
            .test_support()
            .tooltip(move |window, cx| ui::tip(end_tip, window, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.close_tab(&for_end, window, cx);
            }));
        let tail = h_flex()
            .flex_none()
            .gap(px(6.))
            .children((pinned && !self.slim).then(|| {
                Icon::new(IconName::Pin)
                    .size(px(12.))
                    .flex_none()
                    .text_color(dim)
            }))
            .children(self.runner_icon(("hub-term-in", index), row, cx))
            .child(self.status_badge(row, cx));
        let tall = self.last_line(row, cx).is_some();
        let outer = Self::row_shell(("hub-term", index), on, tall, cx).pl(px(INDENT));
        let outer = self
            .drag_row(outer, Spot::Row, row, pinned, cx)
            .test_support();
        // 固定着的会话在「已固定」那一行里改名，这里只显示
        let line = self.term_line(("hub-term-name", index), row, !pinned, tail, cx);
        outer
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.click_term(for_click.clone(), false, window, cx);
            }))
            .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
            .child(
                div()
                    .absolute()
                    .left(px(11.))
                    .top(px((ROW_HEIGHT - 14.) / 2.))
                    .child(self.pick_box(index, &slot, cx)),
            )
            .child(line)
            .child(self.row_actions(on, cx).child(pin).child(end))
            .children(self.aim_line(Spot::Row, &slot, cx))
            .context_menu(term_menu(cx.entity().downgrade(), slot, pinned))
            .into_any_element()
    }

    /// 一层的头（第五版 `.fh`）：色块、名字；收起时写收起了几个，里面有要看的加一个点（琥珀要人处理、
    /// 主色有新回复、蓝运行中）；右边箭头。悬停时个数换成「+」（`plus`）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn folder_head(
        &self,
        index: usize,
        chip: Div,
        name: SharedString,
        tip: String,
        hidden: &[Row],
        collapsed: bool,
        offline: bool,
        on: bool,
        plus: Stateful<Div>,
        cx: &App,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let (fg, muted, selected, hover) = (
            theme.foreground,
            theme.muted_foreground,
            theme.sidebar_accent,
            theme.list_hover,
        );
        let dim = ui::tones(cx).dim;
        let running = |row: &Row| row.online && row.alive && row.state == TermState::Running;
        let dot = match () {
            _ if hidden.iter().any(Row::needs) => Some((theme.warning, tr("有会话待查看"))),
            _ if hidden.iter().any(Row::unread) => Some((ui::tones(cx).fresh, tr("有新回复"))),
            _ if hidden.iter().any(running) => Some((theme.muted_foreground, tr("有会话正在运行"))),
            _ => None,
        };
        let count = (collapsed && !hidden.is_empty()).then(|| hidden.len().to_string());
        // 个数和「+」叠在同一格里：悬停时互换，箭头不跟着挪
        let slot = div()
            .relative()
            .flex_none()
            .size(px(22.))
            .children(count.map(|count| {
                h_flex()
                    .absolute()
                    .inset_0()
                    .justify_end()
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
                    .group_hover("hub-folder", |s| s.invisible())
                    .child(count)
            }))
            .child(plus);
        h_flex()
            .id(("hub-repo", index))
            .group("hub-folder")
            .flex_none()
            .w_full()
            .h(px(FOLDER_HEIGHT))
            .mt(px(8.))
            .px(px(10.))
            .gap(px(10.))
            .rounded(px(ROW_RADIUS))
            .cursor_pointer()
            .when(on, |el| el.bg(selected))
            .when(!on, |el| el.hover(|s| s.bg(hover)))
            .child(chip)
            .child(
                ui::clipped_with_tip(("hub-repo-name", index), name, tip)
                    .flex_1()
                    .text_size(ui::text_px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg),
            )
            .children(offline.then(|| {
                div()
                    .flex_none()
                    .text_size(ui::text_px(12.))
                    .text_color(dim)
                    .child(tr("未连接"))
            }))
            .children(dot.map(|(color, tip)| {
                div()
                    .id(("hub-repo-dot", index))
                    .flex_none()
                    .size(px(6.))
                    .rounded_full()
                    .bg(color)
                    .tooltip(move |window, cx| ui::tip(tip, window, cx))
            }))
            .child(slot)
            .child(
                Icon::new(match collapsed {
                    true => IconName::ChevronRight,
                    false => IconName::ChevronDown,
                })
                .size(px(12.))
                .flex_none()
                .text_color(muted),
            )
    }

    /// 层头上悬停才出现的「+」。
    pub(super) fn folder_plus(
        id: impl Into<ElementId>,
        tip: SharedString,
        cx: &App,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let (fg, muted, hover) = (
            theme.foreground,
            theme.muted_foreground,
            theme.secondary_hover,
        );
        div()
            .id(id)
            .absolute()
            .inset_0()
            .rounded(px(6.))
            .flex()
            .items_center()
            .justify_center()
            .text_color(muted)
            .invisible()
            .group_hover("hub-folder", |s| s.visible())
            .hover(|s| s.bg(hover).text_color(fg))
            .child(Icon::new(IconName::Plus).size(px(14.)))
            .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
    }

    /// 一个仓库（目录）那一层的头。点一下收起、展开，双击打开仓库；「+」在这里新建会话。
    pub(super) fn render_repo(
        &self,
        index: usize,
        repo: &SideRepo,
        on: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entry = &repo.entry;
        let app = self.app.read(cx);
        let name = app.repo_name(entry);
        let tip = match entry.server.is_some() {
            true => tf!(
                "{path}（{place}）",
                path = &entry.path,
                place = Self::place(app, entry)
            ),
            false => entry.path.clone(),
        };
        let pinned = self.pinned_repo(entry, cx);
        let offline = self.board.read(cx).is_offline(machine_of(entry));
        let (for_click, for_go, for_new) = (entry.clone(), entry.clone(), entry.clone());
        let foldable = !repo.all.is_empty();
        let plus = Self::folder_plus(
            ("hub-new", index),
            tf!("在 {repo} 中新建会话", repo = name.clone()).into(),
            cx,
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.compose(Some(for_new.clone()), window, cx);
        }));
        let chip = ui::repo_chip(&name, 16., cx);
        self.folder_head(
            index,
            chip,
            name,
            tip,
            &repo.hidden,
            repo.collapsed,
            offline,
            on,
            plus,
            cx,
        )
        .test_support()
        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            this.focus.focus(window, cx);
            let clicks = event.click_count();
            // 双击：第二下把第一下的收起、展开换回去，再打开仓库、目录
            if foldable && clicks <= 2 {
                this.toggle_repo(&for_click, cx);
            }
            if clicks == 2 {
                cx.emit(this.go_to(for_go.clone(), cx));
            }
        }))
        .context_menu(repo_menu(cx.entity().downgrade(), entry.clone(), pinned))
        .into_any_element()
    }

    /// 「临时会话」那一层的头（虚线色块）；「+」新建一个不绑仓库的会话。
    pub(super) fn render_temp_head(
        &self,
        index: usize,
        side: &Side,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hidden: Vec<Row> = side
            .temp
            .iter()
            .flat_map(|repo| repo.hidden.iter().cloned())
            .collect();
        let offline = self.host != LOCAL && self.board.read(cx).is_offline(&self.host);
        let plus = Self::folder_plus(("hub-new-temp", index), tr("新建临时会话").into(), cx)
            .on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                this.compose_temp(window, cx);
            }));
        let view = cx.entity().downgrade();
        let archived = self.archived_temp(cx);
        let head = self
            .folder_head(
                index,
                ui::temp_chip(16., cx),
                tr("临时会话").into(),
                tr("临时会话").to_string(),
                &hidden,
                side.temp_collapsed,
                offline,
                false,
                plus,
                cx,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.focus.focus(window, cx);
                this.toggle_temp(cx);
            }));
        // 临时会话有归档时右键「查看归档」（仓库行的菜单里也有这一项）；没有归档就没有菜单
        match archived {
            0 => head.into_any_element(),
            _ => head
                .context_menu(move |menu, _, _| {
                    menu.item(menus::archives_item(&view, archive::Place::Temp, archived))
                })
                .into_any_element(),
        }
    }

    /// 收起、展开「临时会话」那一层（记在设置里，按主机）。
    pub(super) fn toggle_temp(&mut self, cx: &mut Context<Self>) {
        let host = self.host.clone();
        self.app.update(cx, |app, cx| {
            app.edit_term_hub(cx, |hub| match hub.collapsed_temp.contains(&host) {
                true => hub.collapsed_temp.retain(|other| *other != host),
                false => hub.collapsed_temp.push(host),
            })
        });
        cx.notify();
    }

    /// 新建会话页、不选仓库（「临时会话」那一层的「+」）。
    pub(super) fn compose_temp(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let none = RepoEntry {
            server: None,
            path: String::new(),
        };
        self.compose(Some(none.clone()), window, cx);
        if let Some(composer) = &self.composer {
            composer.update(cx, |page, cx| page.set_repo(none, cx));
        }
    }
}
