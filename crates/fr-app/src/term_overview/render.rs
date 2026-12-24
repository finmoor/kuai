//! 画会话页：左栏、顶栏、右边的画面，以及主机没连上时的「连接」。

use super::*;

impl TermOverview {
    /// 窗口的主机还没连上：说一声，给一个「连接」。
    pub(super) fn render_connect(&self, cx: &mut Context<Self>) -> AnyElement {
        let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
        let app = self.app.read(cx);
        let id = self.host.clone();
        let status = app.status(&id);
        let connecting = matches!(status, fr_ui::app_state::ConnStatus::Connecting);
        // 刚才连过、没连上：把原因写出来，不然点了「连接」像没反应
        let failed = match status {
            fr_ui::app_state::ConnStatus::Failed(err) => Some(err),
            _ => None,
        };
        let label = tf!("连接 {name}", name = app.machine_name(&id));
        let app = self.app.clone();
        v_flex()
            .px(px(14.))
            .py(px(24.))
            .gap(px(12.))
            .items_center()
            .text_size(fr_ui::ui::text_px(12.))
            .text_color(muted)
            .child(tr("主机未连接"))
            .children(failed.map(|err| {
                v_flex()
                    .w_full()
                    .gap(px(2.))
                    .text_color(danger)
                    .child(tr("连接失败"))
                    .child(div().w_full().text_size(fr_ui::ui::text_px(11.)).child(err))
            }))
            .child(
                Button::new("hub-connect")
                    .outline()
                    .small()
                    .icon(ui::icon(IconName::Plug))
                    .label(label)
                    .loading(connecting)
                    .disabled(connecting)
                    .on_click(move |_, _, cx| {
                        app.update(cx, |app, cx| drop(app.connect(&id, cx)));
                    }),
            )
            .into_any_element()
    }

    /// 一个仓库那一层：头，下面它的会话（收起时只剩正在看的那条）。
    pub(super) fn push_repo(
        &self,
        repo: &SideRepo,
        on: &Option<Pick>,
        index: &mut usize,
        items: &mut Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) {
        let lit = on.as_ref() == Some(&Pick::Repo(repo.entry.clone()));
        items.push(self.render_repo(*index, repo, lit, cx));
        *index += 1;
        for row in &repo.listed {
            let lit = on.as_ref() == Some(&Pick::Term(row.slot()));
            items.push(self.render_term(*index, row, lit, cx));
            *index += 1;
        }
    }

    /// 「临时会话」那一层：不绑仓库的会话合在一起。
    pub(super) fn push_temp(
        &self,
        side: &Side,
        on: &Option<Pick>,
        index: &mut usize,
        items: &mut Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) {
        if side.temp.is_empty() {
            return;
        }
        items.push(self.render_temp_head(*index, side, cx));
        *index += 1;
        for row in side.temp.iter().flat_map(|repo| &repo.listed) {
            let lit = on.as_ref() == Some(&Pick::Term(row.slot()));
            items.push(self.render_term(*index, row, lit, cx));
            *index += 1;
        }
    }

    /// 左栏多宽：拖过的照拖的（和仓库页的侧栏是同一个宽度），没拖过是 [`SIDE_DEFAULT`]；右边至少
    /// 留 560。
    pub(super) fn side_width(&self, viewport: f32, cx: &App) -> f32 {
        let max = (viewport - 560.).min(480.);
        let layout = &self.app.read(cx).settings.layout;
        layout
            .sidebar
            .unwrap_or(SIDE_DEFAULT)
            .clamp(160., max.max(160.))
    }

    /// 左边一栏（第五版 `.side`）：顶上「新建会话」「定时任务」「已归档」（有归档、或者归档页开着时），
    /// 下面一个滚动的列表：已固定、各个仓库、临时会话。
    pub(super) fn render_side(
        &self,
        width: f32,
        side: &Side,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (panel, border, muted, accent) = (
            theme.sidebar,
            theme.sidebar_border,
            theme.muted_foreground,
            theme.primary,
        );
        // 重开 Kuai、重连以后离开期间有新输出的：顶上一条，可以全部标为已看
        let away = self.board.read(cx).away_count(&self.host);
        let away = (away > 0).then(|| {
            h_flex()
                .flex_none()
                .mx(px(8.))
                .mt(px(4.))
                .px(px(10.))
                .py(px(6.))
                .gap(px(6.))
                .rounded(px(ROW_RADIUS))
                .bg(accent.opacity(0.12))
                .text_size(ui::text_px(12.))
                .child(Icon::new(IconName::Bell).size(px(13.)).text_color(accent))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(tf!("离开期间 {n} 个终端有新输出", n = away.to_string())),
                )
                .child(
                    div()
                        .id("hub-clear-away")
                        .flex_none()
                        .text_color(accent)
                        .cursor_pointer()
                        .hover(|s| s.underline())
                        .child(tr("全部标为已看"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            let host = this.host.clone();
                            this.board
                                .update(cx, |board, cx| board.clear_away(&host, cx));
                        })),
                )
        });
        // 勾了要并排查看的：底下一条「已选 n 个」「并排查看」「取消」
        let picking =
            (!self.picks.is_empty() && self.split.is_none()).then(|| {
                let n = self.picks.len();
                h_flex()
                    .flex_none()
                    .px(px(12.))
                    .py(px(8.))
                    .gap(px(6.))
                    .border_t_1()
                    .border_color(border)
                    .text_size(ui::text_px(12.))
                    .child(div().flex_1().min_w_0().truncate().child(
                        match n < term_split::MIN_CELLS {
                            true => tf!(
                                "再选 {more} 个",
                                more = (term_split::MIN_CELLS - n).to_string()
                            ),
                            false => tf!("已选 {n} 个", n = n.to_string()),
                        },
                    ))
                    .child(
                        Button::new("hub-split-go")
                            .small()
                            .primary()
                            .label(tr("并排查看"))
                            .tooltip(tr("勾选 2～4 个终端"))
                            .disabled(n < term_split::MIN_CELLS)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.start_split(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("hub-split-cancel")
                            .small()
                            .label(tr("取消"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.picks.clear();
                                cx.notify();
                            })),
                    )
            });
        // 右边显示着定时任务、新建会话页、归档、搜索页时不高亮会话
        let here = self.aside.is_none() && self.composer.is_none();
        let archives_on = here && self.archives_shown();
        let search_on = here && self.search_shown();
        let on = (self.highlight(side)).filter(|_| here && !archives_on && !search_on);
        let search_row = self.can_search(cx).then(|| {
            side_row::nav_row(
                "overview-search",
                IconName::Search,
                tr("搜索对话"),
                search_on,
                cx,
            )
            .test_support()
            .on_click(cx.listener(|this, _, window, cx| this.show_search(None, window, cx)))
        });
        // 「已归档」：有归档才有这一行；归档页开着时删光了也留着，不然这一页没有入口了
        let archived = self.archive_count(cx);
        let archives_row = (archived > 0 || self.archives_shown()).then(|| {
            side_row::nav_row(
                "overview-archives",
                IconName::Archive,
                tr("已归档"),
                archives_on,
                cx,
            )
            .test_support()
            .child(
                div()
                    .flex_none()
                    .text_size(ui::text_px(12.))
                    .text_color(match archives_on {
                        true => cx.theme().foreground,
                        false => muted,
                    })
                    .child(archived.to_string()),
            )
            .on_click(cx.listener(|this, _, window, cx| this.show_archives(None, window, cx)))
        });
        let mut items: Vec<AnyElement> = Vec::new();
        let mut index = 0;
        let has_pinned = !side.pinned_terms.is_empty() || !side.pinned_repos.is_empty();
        let below = !side.repos.is_empty() || !side.temp.is_empty();
        if has_pinned {
            items.push(Self::group_head(IconName::Pin, tr("已固定"), cx));
            for row in &side.pinned_terms {
                let lit = on.as_ref() == Some(&Pick::Pinned(row.slot()));
                items.push(self.render_pinned_term(index, row, lit, cx));
                index += 1;
            }
            for repo in &side.pinned_repos {
                self.push_repo(repo, &on, &mut index, &mut items, cx);
            }
            if below {
                items.push(
                    div()
                        .flex_none()
                        .h(px(1.))
                        .mx(px(10.))
                        .my(px(8.))
                        .bg(border)
                        .into_any_element(),
                );
            }
        }
        for repo in &side.repos {
            self.push_repo(repo, &on, &mut index, &mut items, cx);
        }
        self.push_temp(side, &on, &mut index, &mut items, cx);
        let empty = !has_pinned && !below && !side.offline;
        let connect = side.offline.then(|| self.render_connect(cx));
        let new_on = self.composer.is_some() && self.aside.is_none();
        v_flex()
            .w(px(width))
            .flex_none()
            .relative()
            .h_full()
            .bg(panel)
            .border_r_1()
            .border_color(border)
            .child(
                v_flex()
                    .flex_none()
                    .px(px(8.))
                    .pt(px(8.))
                    .pb(px(2.))
                    .child(
                        side_row::nav_row(
                            "overview-new",
                            IconName::SquarePen,
                            tr("新建会话"),
                            new_on,
                            cx,
                        )
                        .tooltip(|window, cx| {
                            let tip = fr_ui::keymap::with_key(
                                tr("新建会话…（Ctrl+Shift+N）"),
                                "new.pick",
                                cx,
                            );
                            ui::tip(tip, window, cx)
                        })
                        .on_click(
                            cx.listener(|this, _, window, cx| this.pick_new_terminal(window, cx)),
                        ),
                    )
                    .children(search_row)
                    .child(
                        side_row::nav_row(
                            "overview-tasks",
                            IconName::Clock,
                            tr("定时任务"),
                            self.aside.is_some(),
                            cx,
                        )
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(Go::Tasks))),
                    )
                    .children(archives_row),
            )
            .children(away)
            .child(
                div().relative().flex_1().min_h_0().child(
                    v_flex()
                        .id("overview-rows")
                        .size_full()
                        .px(px(8.))
                        .pt(px(2.))
                        .pb(px(10.))
                        .overflow_y_scroll()
                        // 拖着会话排顺序时：露出来的范围（见 `aim_at`）
                        .on_drag_move(cx.listener(|this, event: &DragMoveEvent<DragTerm>, _, _| {
                            this.tree_clip = Some(event.bounds)
                        }))
                        .children(items)
                        .children(connect)
                        .when(empty, |list| {
                            list.child(
                                div()
                                    .px(px(10.))
                                    .py(px(24.))
                                    .text_size(ui::text_px(13.))
                                    .text_color(muted)
                                    .text_center()
                                    .child(tr("暂无会话")),
                            )
                        }),
                ),
            )
            .child(self.hosts.clone())
            .child(self.quota.clone())
            .children(picking)
            .child(fr_ui::side_split::handle("hub-side-split", &self.app))
            .into_any_element()
    }

    /// 右边的顶栏（第五版 `.mh`）：「仓库 / 会话名」，右边对话和终端切换、详情面板、「⋯」。没有
    /// 显示着的会话、也没选中仓库时不画。
    pub(super) fn render_head(
        &self,
        hub: &[RepoGroup],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let shown = self
            .shown
            .as_ref()
            .and_then(|slot| row_in(hub, slot))
            .cloned();
        let entry = shown
            .as_ref()
            .map(|row| row.entry.clone())
            .or_else(|| self.repo.clone())?;
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        let dim = ui::tones(cx).dim;
        let temp = fr_core::protocol::is_session_dir(&entry.path);
        let (repo, place): (SharedString, String) = {
            let app = self.app.read(cx);
            let place = match entry.server.is_some() {
                true => tf!(
                    "{path}（{place}）",
                    path = &entry.path,
                    place = Self::place(app, &entry)
                ),
                false => entry.path.clone(),
            };
            match temp {
                true => (tr("临时会话").into(), place),
                false => (app.repo_name(&entry), place),
            }
        };
        let chip = match temp {
            true => ui::temp_chip(17., cx),
            false => ui::repo_chip(&repo, 17., cx),
        };
        let title = shown
            .as_ref()
            .map(|row| fr_term::term_look::term_name(row, cx));
        let crumb = h_flex()
            .flex_1()
            .min_w_0()
            .gap(px(8.))
            .text_size(ui::text_px(14.))
            .child(chip)
            .child(
                ui::clipped_with_tip("hub-head-repo", repo, place)
                    .flex_none()
                    .max_w(px(240.))
                    .text_color(muted),
            )
            .children(title.map(|title| {
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(8.))
                    .child(div().flex_none().text_color(dim).child("/"))
                    .child(
                        ui::clipped_with_tip("hub-head-title", title.clone(), title)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(fg),
                    )
            }));
        let place = (shown.as_ref())
            .and_then(|row| self.runner_mark(row, cx))
            .map(|mark| runner::tag("hub-in", &mark, window, cx));
        let handoff = shown.as_ref().and_then(|row| self.handoff_button(row, cx));
        let talk = shown.as_ref().and_then(|row| self.talk_button(row, cx));
        let details = ui::head_button(
            "hub-details",
            IconName::PanelRight,
            self.details_shown(cx),
            cx,
        )
        .tooltip(|window, cx| ui::tip(tr("详情面板"), window, cx))
        .on_click(cx.listener(|this, _, _, cx| this.toggle_details(cx)));
        let view = cx.entity().downgrade();
        let more = match &shown {
            Some(row) => {
                let pinned = self.pinned_term(&row.slot(), cx);
                fr_ui::ui::more_tools("hub-more", term_menu(view, row.slot(), pinned))
                    .into_any_element()
            }
            None => {
                let pinned = self.pinned_repo(&entry, cx);
                fr_ui::ui::more_tools("hub-more", repo_menu(view, entry.clone(), pinned))
                    .into_any_element()
            }
        };
        Some(
            h_flex()
                .h(px(HEAD_HEIGHT))
                .flex_none()
                .pl(px(20.))
                .pr(px(12.))
                .gap(px(6.))
                .child(crumb)
                .children(place)
                .children(handoff)
                .children(talk)
                .child(details)
                .child(more)
                .into_any_element(),
        )
    }

    /// 右边：顶栏，下面是显示着的会话（对话，或者框起来的终端画面），详情面板排在右边或者浮在上面；
    /// 选中的仓库没有会话时是空的样子。
    pub(super) fn render_main(
        &self,
        hub: &[RepoGroup],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.split.is_some() {
            return self.render_split(hub, window, cx);
        }
        let theme = cx.theme();
        let (bg, border, muted, primary) = (
            theme.background,
            theme.border,
            theme.muted_foreground,
            theme.primary,
        );
        let typing = self.typing(window, cx);
        let centered = || {
            v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .items_center()
                .justify_center()
                .gap_3()
        };
        let chat = self
            .chat
            .as_ref()
            .filter(|chat| self.shown.as_ref() == Some(&chat.slot))
            .map(|chat| chat.view.clone());
        let body = match (&self.peek, &self.shown, &self.repo) {
            // 对话会话、显示成对话的终端：对话页占满（不框起来）
            (_, Some(_), _) if chat.is_some() => div()
                .relative()
                .flex_1()
                .min_w_0()
                .h_full()
                .children(chat)
                .into_any_element(),
            // 终端的画面放在一个圆角框里（第五版 `.tview`）。正往里输入时框是主色的：F6 回到左栏。
            // 休眠的上面一条横幅，和归档的在同一个位置；读得出对话的把对话盖在画面上（`sync_covers`）
            (Some(peek), _, _) => v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .children(fr_term::terminal::sleep_banner(&peek.view, cx))
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .mx(px(12.))
                        .mb(px(12.))
                        .p(px(4.))
                        .rounded(px(12.))
                        .border_1()
                        .border_color(if typing { primary.opacity(0.5) } else { border })
                        .bg(bg)
                        .overflow_hidden()
                        // 点进终端里焦点就换了（终端自己接的）：这一页和主窗口跟着重画，框的颜色、
                        // 「看没看过」才跟得上
                        .on_any_mouse_down(cx.listener(|_, _, _, cx| cx.notify()))
                        .child(peek.view.clone()),
                )
                .into_any_element(),
            // 主机断开了：终端还在那台上跑，这边接不上
            (None, Some(slot), _) if row_in(hub, slot).is_some_and(|row| !row.online) => {
                let machine = machine_of(&slot.entry).to_string();
                let host = self.app.read(cx).machine_name(&machine);
                centered()
                    .px(px(24.))
                    .text_color(muted)
                    .child(Icon::new(IconName::Unplug).size(px(28.)))
                    .child(
                        div()
                            .text_size(ui::text_px(14.))
                            .child(tf!("{host} 未连接，终端状态未知。", host)),
                    )
                    .child(
                        div()
                            .text_size(ui::text_px(13.))
                            .child(tr("终端仍在主机上运行。")),
                    )
                    .child(
                        Button::new("hub-reconnect-main")
                            .small()
                            .primary()
                            .icon(ui::icon(IconName::Plug))
                            .label(tr("重新连接"))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.reconnect(&machine, cx)),
                            ),
                    )
                    .into_any_element()
            }
            // 重启：原来那个正在结束
            (None, Some(_), _) => centered()
                .text_color(muted)
                .child(div().text_size(ui::text_px(14.)).child(tr("正在启动终端…")))
                .into_any_element(),
            // 仓库里没有会话：「新建会话」，仓库先填它（对话还是终端在新建会话页选）
            (None, None, Some(entry)) => {
                let entry = entry.clone();
                centered()
                    .text_color(muted)
                    .child(Icon::new(IconName::SquareTerminal).size(px(28.)))
                    .child(
                        div()
                            .text_size(ui::text_px(14.))
                            .child(tr("此仓库暂无会话")),
                    )
                    .child(
                        Button::new("overview-new-repo")
                            .primary()
                            .icon(ui::icon(IconName::Plus))
                            .label(tr("新建会话"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.compose(Some(entry.clone()), window, cx)
                            })),
                    )
                    .into_any_element()
            }
            // 这台主机上一个会话都没有（或者没选中）：「新建会话」
            (None, None, None) => centered()
                .text_color(muted)
                .child(Icon::new(IconName::SquareTerminal).size(px(28.)))
                .child(
                    Button::new("overview-new-empty")
                        .primary()
                        .icon(ui::icon(IconName::Plus))
                        .label(tr("新建会话"))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.pick_new_terminal(window, cx)),
                        ),
                )
                .into_any_element(),
        };
        let header = self.render_head(hub, window, cx);
        let card = self
            .details_entry(hub, cx)
            .filter(|_| self.details_shown(cx))
            .map(|entry| {
                let work = self.details_work(hub);
                self.render_details(hub, &entry, work.as_ref(), cx)
            });
        let float = !self.details_inline;
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(bg)
            .children(header)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .child(body)
                    // 高过这一块的在里面滚
                    .children(card.map(|card| {
                        match float {
                            // 窗口窄：浮在对话上
                            true => v_flex()
                                .absolute()
                                .top(px(2.))
                                .right(px(12.))
                                .bottom(px(12.))
                                .child(card)
                                .into_any_element(),
                            false => v_flex()
                                .flex_none()
                                .h_full()
                                .pt(px(2.))
                                .pb(px(12.))
                                .pr(px(12.))
                                .child(card)
                                .into_any_element(),
                        }
                    })),
            )
            .into_any_element()
    }
}

impl Render for TermOverview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = f32::from(window.viewport_size().width);
        // 收起时左栏整个不画（标题栏左上角的按钮、Ctrl+Shift+B 再展开）
        let collapsed = self.app.read(cx).settings.layout.sidebar_collapsed;
        let width = match collapsed {
            true => 0.,
            false => self.side_width(viewport, cx),
        };
        self.quota
            .update(cx, |quota, cx| quota.set_width(width, cx));
        self.slim = width < ROW_SLIM;
        let hub = self.hub(cx);
        self.sync_archive(window, cx);
        self.sync_covers(window, cx);
        self.find_opened(window, cx);
        // 额度收起时写看着的会话用的那个订阅
        if let Some(row) = (self.shown.as_ref()).and_then(|slot| row_in(&hub, slot)) {
            use fr_core::{program::Program, session_state::Kind};
            let program = match (row.slept.as_ref(), row.kind) {
                (Some(slept), _) => Program::by_bin(&slept.program),
                (None, Kind::Agent(program)) => Some(program),
                _ => None,
            };
            let machine = self.quota.read(cx).machine(cx);
            let (talk, start) = (row.talk.as_ref(), row.start.as_ref());
            let using = fr_core::quota::Using::of(&machine, talk, program, start);
            self.quota.update(cx, |quota, cx| quota.follow(using, cx));
        }
        let side = self.side(&hub, cx);
        // 详情面板排得下就排在旁边；开着的话读它要的分支、改动
        self.details_inline = viewport - width >= details::INLINE_MIN;
        self.archive_wide = viewport - width >= archive::WIDE_MIN;
        self.sync_panels(&hub, window, cx);
        if self.details_shown(cx)
            && let Some(entry) = self.details_entry(&hub, cx)
            && self.is_git_repo(&entry, cx)
        {
            let entry = self.details_work(&hub).unwrap_or(entry);
            self.want_details(&entry, cx);
        }
        // 新建会话页下面写所选仓库的分支：一样读
        if let Some(entry) = (self.composer.as_ref())
            .and_then(|composer| composer.read(cx).repo().cloned())
            .filter(|entry| self.is_git_repo(entry, cx))
        {
            self.want_details(&entry, cx);
        }
        // 拖动排序结束了（放下了，或者放在了别处）：不再画淡、不再画位置线
        if !cx.has_active_drag() && (self.dragging.is_some() || self.aim.is_some()) {
            self.dragging = None;
            self.aim = None;
        }
        let sidebar = (!collapsed).then(|| self.render_side(width, &side, cx));
        h_flex()
            .id("term-overview")
            .size_full()
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::on_key_first))
            .on_key_down(cx.listener(Self::on_key))
            .on_action(
                cx.listener(|this, _: &fr_ui::FocusSwitch, window, cx| {
                    this.switch_focus(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &fr_ui::FocusSwitchBack, window, cx| {
                this.switch_focus(window, cx)
            }))
            .on_action(cx.listener(|this, _: &fr_ui::RenameTerminal, window, cx| {
                this.rename_current(window, cx)
            }))
            .on_action(cx.listener(|this, _: &fr_ui::OpenTerminalRepo, _, cx| this.go(cx)))
            // 拖侧栏的分隔条：鼠标拖到画面上面也由这里按位置算宽度
            .on_drag_move(cx.listener(
                |this, event: &DragMoveEvent<fr_ui::side_split::DragSide>, window, cx| {
                    fr_ui::side_split::drag(&this.app, event, window, cx);
                    cx.notify();
                },
            ))
            // 拖着终端排顺序：记下拖的是哪个（它的标签、那一行画淡）
            .on_drag_move(cx.listener(|this, event: &DragMoveEvent<DragTerm>, _, cx| {
                let slot = event.drag(cx).slot();
                if this.dragging.as_ref() != Some(&slot) {
                    this.dragging = Some(slot);
                    cx.notify();
                }
            }))
            .children(sidebar)
            .child(match (&self.aside, &self.composer) {
                (Some(aside), _) => div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(aside.clone())
                    .into_any_element(),
                (None, Some(composer)) => div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(composer.clone())
                    .into_any_element(),
                // 归档：看着一条时是它存下的画面，不然是归档页；搜索页、外部对话见 [`search`]
                (None, None) => match self
                    .render_search(window, cx)
                    .or_else(|| self.render_archive(window, cx))
                    .or_else(|| self.render_archive_page(cx))
                {
                    Some(archived) => archived,
                    None => self.render_main(&hub, window, cx),
                },
            })
    }
}
