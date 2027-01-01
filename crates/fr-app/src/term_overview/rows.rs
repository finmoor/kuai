//! 左栏里的一行行：悬停提示、会话行、仓库和临时会话那一层的头。

use super::*;

impl TermOverview {
    /// 重新连上一台主机（断开时侧栏分节头、画面上的「重新连接」）。
    pub(super) fn reconnect(&mut self, machine: &str, cx: &mut Context<Self>) {
        let machine = machine.to_string();
        self.app.update(cx, |app, cx| match machine.as_str() {
            LOCAL => drop(app.connect_local(cx)),
            id => drop(app.connect(id, cx)),
        });
        cx.notify();
    }

    /// 鼠标停在一个终端上时的提示：叫什么、哪个仓库的、状态，里面除了 shell 还在跑的程序（图标只分得
    /// 出是哪一类），再说一句这个状态是怎么回事。
    pub(super) fn term_tip(&self, row: &Row, cx: &App) -> String {
        let app = self.app.read(cx);
        let repo = app.repo_name(&row.entry);
        let state = fr_term::term_look::state_text(row);
        // 普通终端行上不写时间：闲着的在这里写多久以前
        let agent = matches!(row.kind, fr_term::term_board::Kind::Agent(_));
        let state = match !agent && row.state == TermState::Idle && row.online && row.alive {
            true => format!("{state} · {}", fr_term::term_look::ago(row)).into(),
            false => state,
        };
        // 括号、逗号要翻译：英文界面里是半角的
        let mut lines = vec![tf!(
            "{name} · {repo} · {state}",
            name = fr_term::term_look::term_name(row, cx),
            repo,
            state
        )];
        // 行上的时间写全；主机的钟不一样的接上主机几点
        lines.extend(
            fr_term::term_look::shown_time(row, cx)
                .and_then(|at| fr_ui::clock::full(&row.id.machine, at, cx)),
        );
        lines.extend(app.session_number(&row.id.machine, &row.id.term));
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
        if !row.online {
            lines.push(app.terms_off(&row.id.machine));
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
        lines.extend(self.runner_mark(row, cx).map(|mark| mark.tip));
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

    // ---------- 左栏 ----------

    /// 行尾的「⋯」：点开和右键同一个菜单。鼠标移到这一行上、菜单开着时才画，盖在右边那一格上。
    fn row_more(
        &self,
        id: (&'static str, usize),
        pick: Pick,
        group: &'static str,
        menu: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.menu_open(&pick);
        let (active, act) = (cx.theme().sidebar_accent, cx.theme().link);
        side_row::row_button(id, IconName::Ellipsis, cx)
            .when(open, |el| el.bg(active).text_color(act))
            .when(!open, |el| {
                el.invisible().group_hover(group, |s| s.visible())
            })
            .test_support()
            .tooltip(|window, cx| ui::tip(tr("更多"), window, cx))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                cx.stop_propagation();
                this.menu_of = Some(pick.clone());
                // 建菜单时要读这一页：等这次点击处理完再建
                let (view, menu, at) = (cx.entity(), menu.clone(), event.position());
                window.defer(cx, move |window, cx| {
                    let menu = PopupMenu::build(window, cx, menu);
                    view.update(cx, |this, cx| {
                        MenuAt::show(this, |this| &mut this.menu, at, menu, window, cx)
                    });
                });
            }))
            .into_any_element()
    }

    /// 这一行的「⋯」菜单开着。
    fn menu_open(&self, pick: &Pick) -> bool {
        self.menu.is_open() && self.menu_of.as_ref() == Some(pick)
    }

    /// 左栏的一行：一样的圆角，选中、悬停的底色。`tall` 是名字下面多一行最后一行字。
    pub(super) fn row_shell(
        id: impl Into<ElementId>,
        on: bool,
        tall: bool,
        cx: &App,
    ) -> Stateful<Div> {
        side_row::row_shell(id, "hub-row", on, cx)
            .when(tall, |el| el.h(px(TALL_ROW)))
            .pl(px(ROW_LEFT))
            .pr(px(ROW_RIGHT))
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

    /// 不能收起的小标题（「待查看」「已固定」）。
    pub(super) fn group_head(label: &'static str, first: bool, cx: &App) -> AnyElement {
        h_flex()
            .flex_none()
            .h(px(FOLDER_HEIGHT))
            .when(!first, |el| el.mt(px(10.)))
            .pl(px(ROW_LEFT))
            .pr(px(ROW_RIGHT))
            .text_size(ui::text_px(12.))
            .text_color(cx.theme().muted_foreground)
            .child(label)
            .into_any_element()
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

    /// 会话的名字：主机没连着、程序结束了、休眠了的淡一档，要人处理、有新回复的加粗；双击改名。正在改名时
    /// 换成输入框。
    pub(super) fn term_label(
        &self,
        id: impl Into<ElementId>,
        row: &Row,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let slot = row.slot();
        if let Some(editor) = self.rename_box(&slot, cx) {
            return editor;
        }
        let faint = !row.alive || !row.online || row.dimmed();
        div()
            .id(id)
            .flex_1()
            .min_w_0()
            .truncate()
            .text_color(match faint {
                true => ui::tones(cx).dim,
                false => cx.theme().foreground,
            })
            .when(row.needs() || row.unread(), |el| {
                el.font_weight(FontWeight::MEDIUM)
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

    /// 设置里开了「显示最后一行」时名字下面那一行（等宽小字）。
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
                .truncate()
                .font_family(app.settings.terminal.font.clone())
                .text_size(px(11.))
                .line_height(px(15.))
                .text_color(ui::tones(cx).dim)
                .child(text),
        )
    }

    /// 会话在哪种运行环境里；在主机上运行的没有。
    pub(super) fn runner_mark(&self, row: &Row, cx: &App) -> Option<RunnerMark> {
        let picked = row.start.as_ref().and_then(|start| start.runner.as_ref());
        runner::mark_on(self.app.read(cx), &row.id.machine, picked)
    }

    /// 一个会话：名字，右边写状态，或时间和程序图标（[`fr_term::term_look::side_cell`]），鼠标移上去图标换成
    /// 「⋯」。点一下显示它、焦点进去，Ctrl+单击和显示着的并排，双击名字改名。`spot` 是能拖着排顺序的那一
    /// 处，「待查看」里的不能拖。
    pub(super) fn render_term(
        &self,
        index: usize,
        row: &Row,
        spot: Option<Spot>,
        on: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let slot = row.slot();
        let pinned = self.pinned_term(&slot, cx);
        let tip = self.term_tip(row, cx);
        let for_click = slot.clone();
        let last = self.last_line(row, cx);
        let menu = term_menu(cx.entity().downgrade(), slot.clone(), pinned);
        let pick = Pick::Term(slot.clone());
        let open = self.menu_open(&pick);
        let more = self.row_more(("hub-more", index), pick, "hub-row", menu.clone(), cx);
        let outer = Self::row_shell(
            ("hub-term", index),
            on || self.picked(&slot),
            last.is_some(),
            cx,
        );
        let outer = match spot {
            Some(spot) => self.drag_row(outer, spot, row, pinned, cx),
            None => outer.relative(),
        };
        let cell = fr_term::term_look::side_cell(row, "hub-row", open, cx);
        outer
            .test_support()
            .gap(px(10.))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                match event.modifiers().secondary(cx) {
                    true => this.split_pair(None, &for_click, window, cx),
                    false => this.click_term(for_click.clone(), window, cx),
                }
            }))
            .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .child(self.term_label(("hub-term-name", index), row, cx)),
                    )
                    .children(last),
            )
            .child(cell)
            .child(
                h_flex()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    // 「⋯」盖在图标那一格正中
                    .right(px(ROW_RIGHT + fr_term::term_look::MARK_WIDTH / 2. - 12.))
                    .child(more),
            )
            .children(spot.and_then(|spot| self.aim_line(spot, &slot, cx)))
            .context_menu(menu)
            .into_any_element()
    }

    /// 一层的头：名字，收起时写收起了几个，里面有新回复的加一个蓝点；箭头悬停时、收起时才画。右边
    /// `actions` 悬停时才画（`open` 是它的菜单开着）。
    pub(super) fn folder_head(
        &self,
        index: usize,
        first: bool,
        folder: Folder,
        actions: Vec<AnyElement>,
        cx: &App,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let (fg, muted, panel, selected) = (
            theme.foreground,
            theme.muted_foreground,
            theme.sidebar,
            theme.sidebar_accent,
        );
        let fresh = folder.hidden.iter().any(Row::unread);
        let count = (folder.collapsed && !folder.hidden.is_empty()).then_some(folder.hidden.len());
        let small = |icon: IconName| Icon::new(icon).size(px(12.)).flex_none();
        h_flex()
            .id(("hub-repo", index))
            .group("hub-folder")
            .relative()
            .flex_none()
            .w_full()
            .h(px(FOLDER_HEIGHT))
            .when(!first, |el| el.mt(px(10.)))
            .pl(px(ROW_LEFT))
            .pr(px(ROW_RIGHT))
            .gap(px(6.))
            .rounded(px(ROW_RADIUS))
            .cursor_pointer()
            .text_size(ui::text_px(12.))
            .text_color(muted)
            .when(folder.on, |el| el.bg(selected).text_color(fg))
            .hover(|s| s.text_color(fg))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(5.))
                    .child(ui::clipped_with_tip(
                        ("hub-repo-name", index),
                        folder.name,
                        folder.tip,
                    ))
                    .children(folder.pinned.then(|| small(IconName::Pin)))
                    .children(count.map(|count| div().flex_none().child(count.to_string())))
                    .children(
                        (folder.collapsed && fresh).then(|| fr_term::term_look::fresh_dot(cx)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .when(!folder.collapsed, |el| {
                                el.invisible().group_hover("hub-folder", |s| s.visible())
                            })
                            .child(small(match folder.collapsed {
                                true => IconName::ChevronRight,
                                false => IconName::ChevronDown,
                            })),
                    ),
            )
            .children(
                folder
                    .offline
                    .then(|| div().flex_none().child(tr("未连接"))),
            )
            .child(
                h_flex()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right(px(1.))
                    .when(!folder.open, |el| {
                        el.invisible().group_hover("hub-folder", |s| s.visible())
                    })
                    .when(!folder.on, |el| el.bg(panel))
                    .children(actions),
            )
    }

    /// 一个仓库（目录）那一层的头。点一下收起、展开，双击打开仓库；「+」在这里新建会话。
    pub(super) fn render_repo(
        &self,
        index: usize,
        first: bool,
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
        let offline = self.board.read(cx).is_offline(machine_of(entry));
        let (for_click, for_go, for_new) = (entry.clone(), entry.clone(), entry.clone());
        let foldable = !repo.listed.is_empty() || !repo.hidden.is_empty();
        let new_tip: SharedString = tf!("在 {repo} 中新建会话", repo = name.clone()).into();
        let plus = side_row::row_button(("hub-new", index), IconName::Plus, cx)
            .test_support()
            .tooltip(move |window, cx| ui::tip(new_tip.clone(), window, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.compose(Some(for_new.clone()), window, cx);
            }))
            .into_any_element();
        let menu = repo_menu(cx.entity().downgrade(), entry.clone(), repo.pinned);
        let pick = Pick::Repo(entry.clone());
        let open = self.menu_open(&pick);
        let more = self.row_more(
            ("hub-repo-more", index),
            pick,
            "hub-folder",
            menu.clone(),
            cx,
        );
        let folder = Folder {
            name,
            tip,
            hidden: repo.hidden.clone(),
            collapsed: repo.collapsed,
            pinned: repo.pinned,
            offline,
            on,
            open,
        };
        self.folder_head(index, first, folder, vec![plus, more], cx)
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
            .context_menu(menu)
            .into_any_element()
    }

    /// 「临时会话」那一层的头；「+」新建一个不绑仓库的会话。
    pub(super) fn render_temp_head(
        &self,
        index: usize,
        first: bool,
        side: &Side,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hidden = side.temp.iter().flat_map(|repo| &repo.hidden);
        let folder = Folder {
            name: tr("临时会话").into(),
            tip: tr("临时会话").to_string(),
            hidden: hidden.cloned().collect(),
            collapsed: side.temp_collapsed,
            pinned: false,
            offline: self.host != LOCAL && self.board.read(cx).is_offline(&self.host),
            on: false,
            open: false,
        };
        let plus = side_row::row_button(("hub-new-temp", index), IconName::Plus, cx)
            .tooltip(|window, cx| ui::tip(tr("新建临时会话"), window, cx))
            .on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                this.compose_temp(window, cx);
            }))
            .into_any_element();
        let view = cx.entity().downgrade();
        let archived = self.archived_temp(cx);
        let head = self
            .folder_head(index, first, folder, vec![plus], cx)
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

/// 一层的头上写的。
pub(super) struct Folder {
    name: SharedString,
    tip: String,
    /// 收起来没列的
    hidden: Vec<Row>,
    collapsed: bool,
    pinned: bool,
    offline: bool,
    /// 选中着
    on: bool,
    /// 「⋯」的菜单开着
    open: bool,
}
