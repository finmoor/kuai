//! 画会话页：左栏、顶栏、右边的画面。

use super::*;
use fr_ui::ui::Faces as _;

impl TermOverview {
    /// 左边一栏：顶上「定时任务」「已归档」（有归档、或者归档页开着时），中间一个滚动的列表（待查看、已固定、
    /// 各个仓库、临时会话），底下额度、「搜索对话」、新建会话。
    pub(super) fn render_side(
        &self,
        width: f32,
        side: &Side,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (panel, muted) = (theme.sidebar, theme.muted_foreground);
        // 重开 Kuai、重连以后离开期间有新输出的：顶上一条，可以全部标为已看
        let away = self.board.read(cx).away_count(&self.host);
        let away = (away > 0).then(|| {
            h_flex()
                .flex_none()
                .ml(px(PAD_LEFT))
                .mr(px(PAD_RIGHT))
                .mt(px(4.))
                .px(px(ROW_LEFT))
                .py(px(6.))
                .gap(px(6.))
                .rounded(px(ROW_RADIUS))
                .card_face(cx)
                .text_size(ui::text_px(12.))
                .child(
                    Icon::new(IconName::Bell)
                        .size(px(13.))
                        .text_color(ui::tones(cx).fresh),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(tf!("离开期间 {n} 个终端有新输出", n = away.to_string())),
                )
                .child(
                    ui::link_text("hub-clear-away", tr("全部标为已看"), cx).on_click(cx.listener(
                        |this, _, _, cx| {
                            let host = this.host.clone();
                            this.board
                                .update(cx, |board, cx| board.clear_away(&host, cx));
                        },
                    )),
                )
        });
        // 右边显示着定时任务、新建会话页、归档、搜索页时不高亮会话
        let here = self.aside.is_none() && self.composer.is_none();
        let archives_on = here && self.archives_shown();
        let on = (self.highlight(side)).filter(|_| here && !archives_on && !self.search_shown());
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
            .child(side_row::nav_note(archived.to_string(), muted))
            .on_click(cx.listener(|this, _, window, cx| this.show_archives(None, window, cx)))
        });
        let failed = {
            let (app, board) = (self.app.read(cx), self.board.read(cx));
            fr_tasks::tasks::page::failures(app, board, &self.host)
        };
        let failed = (failed > 0).then(|| {
            let text = tf!("{n} 个失败", n = failed.to_string());
            side_row::nav_note(text, cx.theme().danger)
        });
        let mut rows = Rows::default();
        let lit = |slot: &TermSlot| on.as_ref() == Some(&Pick::Term(slot.clone()));
        if !side.waiting.is_empty() {
            rows.head(Self::group_head(tr("待查看"), rows.first(), cx));
            for row in &side.waiting {
                let term = self.render_term(rows.index, row, None, lit(&row.slot()), cx);
                rows.push(term);
            }
        }
        if !side.pinned.is_empty() {
            rows.head(Self::group_head(tr("已固定"), rows.first(), cx));
            for row in &side.pinned {
                let spot = Some(Spot::Pinned);
                let term = self.render_term(rows.index, row, spot, lit(&row.slot()), cx);
                rows.push(term);
            }
        }
        for repo in &side.repos {
            let picked = on.as_ref() == Some(&Pick::Repo(repo.entry.clone()));
            let head = self.render_repo(rows.index, rows.first(), repo, picked, cx);
            rows.push(head);
            for row in &repo.listed {
                let spot = Some(Spot::Row);
                let term = self.render_term(rows.index, row, spot, lit(&row.slot()), cx);
                rows.push(term);
            }
        }
        if !side.temp.is_empty() {
            let head = self.render_temp_head(rows.index, rows.first(), side, cx);
            rows.push(head);
            for row in side.temp.iter().flat_map(|repo| &repo.listed) {
                let spot = Some(Spot::Row);
                let term = self.render_term(rows.index, row, spot, lit(&row.slot()), cx);
                rows.push(term);
            }
        }
        let empty = rows.items.is_empty().then(|| {
            div()
                .px(px(ROW_LEFT))
                .py(px(24.))
                .text_size(ui::text_px(13.))
                .text_color(muted)
                .text_center()
                .child(tr("暂无会话"))
        });
        v_flex()
            .w(px(width))
            .flex_none()
            .relative()
            .h_full()
            .bg(panel)
            .child(
                v_flex()
                    .flex_none()
                    .pl(px(PAD_LEFT))
                    .pr(px(PAD_RIGHT))
                    .pt(px(6.))
                    .pb(px(2.))
                    .child(
                        side_row::nav_row(
                            "overview-tasks",
                            IconName::Clock,
                            tr("定时任务"),
                            self.aside.is_some(),
                            cx,
                        )
                        .children(failed)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(Go::Tasks))),
                    )
                    .children(archives_row),
            )
            .children(away)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        v_flex()
                            .id("overview-rows")
                            .size_full()
                            .pl(px(PAD_LEFT))
                            .pr(px(PAD_RIGHT))
                            .pt(px(4.))
                            .pb(px(22.))
                            .overflow_y_scroll()
                            // 拖着会话排顺序时：露出来的范围（见 `aim_at`）
                            .on_drag_move(cx.listener(
                                |this, event: &DragMoveEvent<DragTerm>, _, _| {
                                    this.tree_clip = Some(event.bounds)
                                },
                            ))
                            .children(rows.items)
                            .children(empty),
                    )
                    .child(side_row::fade(panel)),
            )
            .child(self.render_foot(width, cx))
            .children(self.render_picks(cx))
            .child(fr_ui::side_split::handle("hub-side-split", &self.app))
            .into_any_element()
    }

    /// 左栏底下：额度的双圈、「搜索对话」、新建会话。左栏很窄时搜索只剩图标。
    fn render_foot(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let slim = width < 210.;
        let theme = cx.theme();
        let (fg, muted, selected, act, accent, on_accent, accent_hover) = (
            theme.foreground,
            theme.muted_foreground,
            theme.sidebar_accent,
            theme.link,
            theme.primary,
            theme.primary_foreground,
            theme.primary_hover,
        );
        let card_hover = ui::tones(cx).card_hover;
        let searching = self.aside.is_none() && self.composer.is_none() && self.search_shown();
        let search = h_flex()
            .id("overview-search")
            .test_support()
            .flex_1()
            .min_w_0()
            .h(px(32.))
            .px(px(12.))
            .gap(px(8.))
            .rounded_full()
            .cursor_pointer()
            .text_size(ui::text_px(13.))
            .field_face(cx)
            .map(|search| match searching {
                true => search.bg(selected).text_color(act),
                false => (search.text_color(muted)).hover(|s| s.bg(card_hover).text_color(fg)),
            })
            .child(Icon::new(IconName::Search).size(px(15.)).flex_none())
            .map(|search| match slim {
                true => search
                    .justify_center()
                    .tooltip(|window, cx| ui::tip(tr("搜索对话"), window, cx)),
                false => search.child(div().flex_1().min_w_0().truncate().child(tr("搜索对话"))),
            })
            .on_click(cx.listener(|this, _, window, cx| this.show_search(None, window, cx)));
        let new = div()
            .id("overview-new")
            .test_support()
            .flex_none()
            .size(px(32.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .bg(accent)
            .text_color(on_accent)
            .hover(|s| s.bg(accent_hover))
            .child(Icon::new(IconName::Plus).size(px(16.)))
            .tooltip(|window, cx| {
                let tip = fr_ui::keymap::with_key(tr("新建会话…（Ctrl+Shift+N）"), "new.pick", cx);
                ui::tip(tip, window, cx)
            })
            .on_click(cx.listener(|this, _, window, cx| this.pick_new_terminal(window, cx)));
        h_flex()
            .flex_none()
            .px(px(12.))
            .pt(px(4.))
            .pb(px(12.))
            .gap(px(8.))
            .child(self.quota.clone())
            .map(|foot| match self.can_search(cx) {
                true => foot.child(search),
                false => foot.child(div().flex_1()),
            })
            .child(new)
    }

    /// 按空格勾了要并排查看的：底下一条「已选 n 个」「并排查看」「取消」。
    fn render_picks(&self, cx: &mut Context<Self>) -> Option<Div> {
        let n = self.picks.len();
        if n == 0 || self.split.is_some() {
            return None;
        }
        let said = match n < term_split::MIN_CELLS {
            true => tf!(
                "再选 {more} 个",
                more = (term_split::MIN_CELLS - n).to_string()
            ),
            false => tf!("已选 {n} 个", n = n.to_string()),
        };
        Some(
            h_flex()
                .flex_none()
                .px(px(12.))
                .pb(px(10.))
                .gap(px(6.))
                .text_size(ui::text_px(12.))
                .child(div().flex_1().min_w_0().truncate().child(said))
                .child(
                    Button::new("hub-split-go")
                        .small()
                        .primary()
                        .label(tr("并排查看"))
                        .tooltip(tr("勾选 2～4 个终端"))
                        .disabled(n < term_split::MIN_CELLS)
                        .on_click(cx.listener(|this, _, window, cx| this.start_split(window, cx))),
                )
                .child(
                    Button::new("hub-split-cancel")
                        .secondary()
                        .small()
                        .label(tr("取消"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.picks.clear();
                            cx.notify();
                        })),
                ),
        )
    }

    /// 顶栏上的会话号：点了复制，后面打一会儿勾。
    fn number_mark(&self, id: &TermId, cx: &mut Context<Self>) -> Option<AnyElement> {
        let number = self.app.read(cx).session_number(&id.machine, &id.term)?;
        let copied = self.copied_number.as_ref() == Some(&number);
        let fg = cx.theme().foreground;
        let text = number.clone();
        Some(
            h_flex()
                .id("hub-head-number")
                .test_support()
                .aria_label(number.clone())
                .flex_none()
                .gap(px(4.))
                .cursor_pointer()
                .hover(|s| s.text_color(fg))
                .tooltip(|window, cx| ui::tip(tr("复制会话号"), window, cx))
                .on_click(cx.listener(move |this, _, _, cx| this.copy_number(text.clone(), cx)))
                .child(number)
                .when(copied, |el| {
                    el.child(Icon::new(IconName::Check).size(px(12.)))
                })
                .into_any_element(),
        )
    }

    fn copy_number(&mut self, number: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(number.clone()));
        self.copied_number = Some(number);
        self._copied_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            this.update(cx, |this, cx| {
                this.copied_number = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// 右边的顶栏：会话的名字，后面小字是仓库、分支、会话号；右边对话和终端切换、搜索、详情面板、「⋯」。没有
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
        let muted = cx.theme().muted_foreground;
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
        let git = self.is_git_repo(&entry, cx);
        // 会话实际在改的工作树的分支；没读过的不写
        let work = self.details_work(hub).unwrap_or_else(|| entry.clone());
        let branch = (self.branch_name(&work)).filter(|_| git).map(|branch| {
            let entry = work.clone();
            ui::link_text("hub-head-branch", branch, cx)
                .flex_shrink(1.)
                .min_w_0()
                .max_w(px(220.))
                .truncate()
                .tooltip(|window, cx| ui::tip(tr("在 Git 页查看"), window, cx))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(Go::Repo(entry.clone()))))
        });
        let named = |id: &'static str, text: SharedString, tip: String| {
            ui::clipped_with_tip(id, text, tip)
                .text_size(ui::text_px(15.))
                .font_weight(FontWeight::SEMIBOLD)
        };
        let early = (self.chat.as_ref())
            .filter(|_| shown.is_none() && self.shown.is_some())
            .map(|chat| chat.view.read(cx).agent().label());
        let title = match &shown {
            Some(row) => {
                let name = fr_term::term_look::term_name(row, cx);
                let slot = row.slot();
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_baseline()
                    .gap(px(10.))
                    .child(
                        named("hub-head-title", name.clone(), name.to_string())
                            .flex_shrink(1.)
                            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                                if event.click_count() == 2 {
                                    this.start_rename(&slot, window, cx);
                                }
                            })),
                    )
                    .child(
                        h_flex()
                            .flex_shrink(4.)
                            .min_w_0()
                            .gap(px(8.))
                            .text_size(ui::text_px(12.5))
                            .text_color(muted)
                            .child(
                                ui::clipped_with_tip("hub-head-repo", repo, place)
                                    .flex_shrink(1.)
                                    .max_w(px(240.)),
                            )
                            .children(branch)
                            .children(self.number_mark(&row.id, cx)),
                    )
            }
            // 刚开的对话，列表里还没有它：同先摆出的那一页（[`Self::render_begun`]）
            None if early.is_some() => h_flex()
                .flex_1()
                .min_w_0()
                .items_baseline()
                .gap(px(10.))
                .child(
                    div()
                        .text_size(ui::text_px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .children(early),
                )
                .child(
                    div()
                        .text_size(ui::text_px(12.5))
                        .text_color(muted)
                        .child(repo),
                ),
            None => h_flex()
                .flex_1()
                .min_w_0()
                .items_baseline()
                .gap(px(10.))
                .child(named("hub-head-repo", repo, place).flex_shrink(1.))
                .child(
                    h_flex()
                        .min_w_0()
                        .text_size(ui::text_px(12.5))
                        .children(branch),
                ),
        };
        let place = (shown.as_ref())
            .and_then(|row| self.runner_mark(row, cx))
            .map(|mark| runner::tag("hub-in", &mark, window, cx));
        let handoff = shown.as_ref().and_then(|row| self.handoff_button(row, cx));
        let talk = shown.as_ref().and_then(|row| self.talk_button(row, cx));
        let find = shown
            .as_ref()
            .is_some_and(|row| self.findable(&row.id, cx))
            .then(|| {
                ui::head_button("hub-find", IconName::Search, false, cx)
                    .test_support()
                    .tooltip(|window, cx| {
                        let text = tr("在此对话中搜索（Ctrl+F）");
                        ui::tip(fr_ui::keymap::with_key(text, "git.find", cx), window, cx)
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.find_in_talk(window, cx)))
            });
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
                .pl(px(24.))
                .pr(px(14.))
                .gap(px(6.))
                .child(title)
                .children(place)
                .children(handoff)
                .children(talk)
                .children(find)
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
        if let Some(begun) = self.begun() {
            return self.render_begun(begun, cx);
        }
        if self.split.is_some() {
            return self.render_split(hub, cx);
        }
        let theme = cx.theme();
        let (bg, muted) = (theme.background, theme.muted_foreground);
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
        // 从归档继续、从休眠恢复的会话还没连上、还没读到内容：盖着原来那份，不露出刚开的 shell、空白的对话
        let raising = (self.raising())
            .filter(|_| (chat.as_ref()).is_none_or(|chat| chat.read(cx).raising()))
            .map(|raising| raising.view.clone());
        let row = (self.shown.as_ref()).and_then(|slot| row_in(hub, slot));
        let veiled = raising.is_none() && chat.is_none() && self.veiled(row);
        let body = match (&self.peek, &self.shown, &self.repo) {
            _ if raising.is_some() || veiled => v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .pl(FRAME.left)
                        .pr(FRAME.right)
                        .pb(FRAME.bottom)
                        .overflow_hidden()
                        // 新开的终端照样画在底下：它负责去开
                        .children(self.peek.as_ref().map(|peek| peek.view.clone()))
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .occlude()
                                .bg(bg)
                                .children(raising),
                        ),
                )
                .child(match veiled {
                    true => fr_term::terminal::rising_banner(tr("正在启动…"), cx),
                    false => fr_term::terminal::waking_banner(cx),
                })
                .into_any_element(),
            // 对话会话、显示成对话的终端：对话页占满（不框起来）
            (_, Some(_), _) if chat.is_some() => div()
                .relative()
                .flex_1()
                .min_w_0()
                .h_full()
                .children(chat)
                .into_any_element(),
            // 休眠的下面一条横幅，在输入框的位置；读得出对话的把对话盖在画面上（`sync_covers`）
            (Some(peek), _, _) => v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .pl(FRAME.left)
                        .pr(FRAME.right)
                        .pb(FRAME.bottom)
                        .overflow_hidden()
                        // 点进终端里焦点就换了（终端自己接的）：这一页和主窗口跟着重画，「看没看过」
                        // 才跟得上
                        .on_any_mouse_down(cx.listener(|_, _, _, cx| cx.notify()))
                        .child(peek.view.clone()),
                )
                .children(fr_term::terminal::sleep_banner(&peek.view, cx))
                .into_any_element(),
            // 主机断开了：终端还在那台上跑，这边接不上。常驻进程被关闭了的，「启动」在标题栏下面那一条里
            (None, Some(slot), _) if row_in(hub, slot).is_some_and(|row| !row.online) => {
                let machine = machine_of(&slot.entry).to_string();
                let app = self.app.read(cx);
                let closed = app.closed_for(&machine).is_some();
                let text = app.terms_off(&machine);
                centered()
                    .px(px(24.))
                    .text_color(muted)
                    .child(ui::empty_mark(
                        Icon::new(IconName::Unplug).size(px(28.)),
                        cx,
                    ))
                    .child(div().text_size(ui::text_px(14.)).child(text))
                    .children((!closed).then(|| {
                        Button::new("hub-reconnect-main")
                            .small()
                            .primary()
                            .icon(ui::icon(IconName::Plug))
                            .label(tr("重新连接"))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.reconnect(&machine, cx)),
                            )
                    }))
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
                    .child(ui::empty_mark(
                        Icon::new(IconName::SquareTerminal).size(px(28.)),
                        cx,
                    ))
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
                .child(ui::empty_mark(
                    Icon::new(IconName::SquareTerminal).size(px(28.)),
                    cx,
                ))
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
                                .right(px(10.))
                                .bottom(px(10.))
                                .child(card)
                                .into_any_element(),
                            false => v_flex()
                                .flex_none()
                                .h_full()
                                .pb(px(10.))
                                .pr(px(10.))
                                .child(card)
                                .into_any_element(),
                        }
                    })),
            )
            .into_any_element()
    }
}

/// 左栏里从上到下排着的行。
#[derive(Default)]
struct Rows {
    items: Vec<AnyElement>,
    /// 下一行是第几行（小标题不算）：行里各处的编号
    index: usize,
}

impl Rows {
    fn first(&self) -> bool {
        self.items.is_empty()
    }

    fn head(&mut self, head: AnyElement) {
        self.items.push(head);
    }

    fn push(&mut self, row: AnyElement) {
        self.items.push(row);
        self.index += 1;
    }
}

impl Render for TermOverview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = f32::from(window.viewport_size().width);
        // 收起时左栏整个不画（标题栏左上角的按钮、Ctrl+Shift+B 再展开）
        let collapsed = self.app.read(cx).settings.layout.sidebar_collapsed;
        let width = match collapsed {
            true => 0.,
            false => fr_ui::side_split::sidebar_open(&self.app.read(cx).settings.layout, viewport),
        };
        let hub = self.hub(cx);
        self.sync_archive(window, cx);
        self.sync_covers(window, cx);
        self.find_opened(window, cx);
        // 额度跟着看着的会话用的那个订阅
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
        self.sync_about(&hub, cx);
        if self.details_shown(cx)
            && let Some(entry) = self.details_entry(&hub, cx)
            && self.is_git_repo(&entry, cx)
        {
            let entry = self.details_work(&hub).unwrap_or(entry);
            self.want_details(&entry, cx);
        }
        // 新建会话页摆着的仓库写分支、改动：一样读
        let cards = (self.composer.as_ref()).map(|composer| composer.read(cx).repos(cx));
        for entry in cards.into_iter().flatten() {
            if self.is_git_repo(&entry, cx) {
                self.want_details(&entry, cx);
            }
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
            .children(self.menu.render())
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
                    .or_else(|| self.render_archive_page(window, cx))
                {
                    Some(archived) => archived,
                    None => self.render_main(&hub, window, cx),
                },
            })
    }
}
