//! 提交历史的画法：上面提交图和列表，下面一块圆角的面是选中的提交（`pane.rs`）。找回提交共用：列表换成
//! 那边的，下面照用。

use fr_core::zone::Clocks;
use fr_ui::graph_paint::Trunk;

use super::*;
use crate::repo::Mode;
use crate::repo::recover::when;
use crate::repo::sidebar::SideItem;

/// 一行多高：提交、找回提交的记录都是
pub(in crate::repo) const ROW_HEIGHT: f32 = 34.;
/// 一行里各格之间
const GAP: f32 = 10.;
/// 作者那一格；列表宽时名字写得全一些
const AUTHOR_WIDTH: f32 = 72.;
const AUTHOR_WIDE: f32 = 110.;
const TIME_WIDTH: f32 = 92.;
const SHA_WIDTH: f32 = 62.;
/// 行两边让开 8，里面左边 4、右边 12
const ROW_PAD: f32 = 32.;
/// 引用小牌里的字最宽这么宽，再长用省略号
const BADGE_TEXT_MAX: f32 = 170.;
/// 小牌的左右内边距；标签前面的图标
const BADGE_PAD: f32 = 14.;
const BADGE_ICON: f32 = 15.;
/// 小牌之间
pub(super) const BADGE_GAP: f32 = 4.;
/// 「+N」那个占的宽度
const BADGE_MORE: f32 = 30.;

/// 列表这么宽时，一行里写哪几样。
#[derive(Clone, Copy, Debug, PartialEq)]
struct Columns {
    /// 提交图画几条泳道
    lanes: u16,
    /// 作者那一格多宽；窄时不写
    author: Option<f32>,
    sha: bool,
    /// 说明那一格多宽
    subject: f32,
}

impl Columns {
    fn new(width: f32, max_lanes: u16) -> Columns {
        let narrow = width < 480.;
        let inner = width - ROW_PAD;
        let share = if narrow { 0.25 } else { 0.36 };
        let lanes = graph_paint::lanes_in(max_lanes, inner * share);
        let author = match width {
            w if w < 480. => None,
            w if w < 900. => Some(AUTHOR_WIDTH),
            _ => Some(AUTHOR_WIDE),
        };
        let sha = shows_sha(width);
        let mut subject =
            inner - f32::from(graph_paint::column_width(lanes)) - GAP * 2. - TIME_WIDTH;
        if let Some(author) = author {
            subject -= author + GAP;
        }
        if sha {
            subject -= SHA_WIDTH + GAP;
        }
        Columns {
            lanes,
            author,
            sha,
            subject,
        }
    }
}

/// 列表这么宽时，行里写得下哈希。
pub(in crate::repo) fn shows_sha(width: f32) -> bool {
    width >= 700.
}

/// 一行：两边让开 8，里面圆角。`id` 之后的都加在里面那块上。
pub(in crate::repo) fn line(id: impl Into<ElementId>, on: bool, look: Look) -> Stateful<Div> {
    h_flex()
        .id(id)
        .size_full()
        .pl(px(4.))
        .pr(px(12.))
        .gap(px(GAP))
        .rounded(px(10.))
        .text_size(ui::text_px(13.5))
        .cursor_pointer()
        .when(on, |row| {
            row.bg(look.selected).font_weight(FontWeight::MEDIUM)
        })
        .when(!on, |row| row.hover(|s| s.bg(look.hover)))
}

/// 列表里的一格，里面放 [`line`]。
pub(in crate::repo) fn slot(line: impl IntoElement) -> AnyElement {
    div()
        .h(px(ROW_HEIGHT))
        .w_full()
        .px(px(8.))
        .child(line)
        .into_any_element()
}

/// 列表、右边那块面里没有东西可列时写的一句话。
pub(in crate::repo) fn note(text: impl Into<SharedString>, color: Hsla) -> AnyElement {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .px(px(24.))
        .text_size(ui::text_px(13.))
        .text_color(color)
        .child(
            div()
                .max_w_full()
                .text_center()
                .whitespace_normal()
                .child(text.into()),
        )
        .into_any_element()
}

impl RepoView {
    pub(in crate::repo) fn render_history(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let main = f32::from(self.viewport.width) - self.sizes(cx).sidebar;
        self.history.list_width = main;
        let (bar, list) = match self.mode == Mode::Recover {
            true => (self.render_recover_bar(cx), self.render_recover_list(cx)),
            false => (self.render_log_bar(main, cx), self.render_log_list(cx)),
        };
        v_flex()
            .size_full()
            .child(bar)
            .child(self.render_panes(list, cx))
            .into_any_element()
    }

    // ---- 列表上面那一行 ----

    fn render_log_bar(&mut self, main: f32, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let path = self.history.file.clone();
        let search = div()
            .w(px(220.))
            .flex_shrink(1.)
            .min_w(px(130.))
            .child(ui::search_field(&self.history.search, cx));
        let hits = self.render_hits(look, cx);
        let bar = h_flex()
            .h(px(40.))
            .flex_none()
            .pl(px(20.))
            .pr(px(12.))
            .pb(px(4.))
            .gap(px(6.));
        let bar = match path {
            Some(path) => self
                .path_bar(bar, path, None, cx)
                .child(search)
                .children(hits),
            None => bar
                .child(search)
                .child(self.render_search_by(main < 620., cx))
                .children(hits)
                .child(div().flex_1())
                .child(self.render_scope_button(cx)),
        };
        let find_info = self.find_info(cx);
        v_flex()
            .flex_none()
            .child(bar)
            .children(find_info.map(|info| diff_tools::info_strip("find-info", info, cx)))
            .into_any_element()
    }

    /// 文件历史、逐行追溯共用的那一行：返回、哪个文件、两页之间换。`versions` 是逐行追溯换版本的那几个。
    pub(in crate::repo) fn path_bar(
        &self,
        bar: Div,
        path: String,
        versions: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> Div {
        let blame = versions.is_some();
        let muted = cx.theme().muted_foreground;
        let dir = path.ends_with('/');
        let back = diff_tools::tool(
            "close-file-history",
            IconName::ArrowLeft,
            false,
            tr("返回"),
            cx,
            cx.listener(|this, _, window, cx| this.leave_path_views(window, cx)),
        );
        let (tip, shown) = (path.clone(), path.trim_end_matches('/').to_string());
        let bar = bar
            .child(back)
            .when(dir, |bar| {
                bar.child(ui::icon(IconName::Folder).flex_none().text_color(muted))
            })
            .child(
                file_tree::file_name("file-history-path", &shown, tip, false, cx)
                    .flex_1()
                    .text_size(ui::text_px(13.5)),
            );
        if dir {
            return bar;
        }
        let (to_history, to_blame, open) = (path.clone(), path.clone(), path);
        bar.children(versions)
            .child(
                ui::segs(cx)
                    .child(
                        ui::seg("file-history", tr("文件历史"), !blame, cx).when(blame, |seg| {
                            seg.on_click(cx.listener(move |this, _, window, cx| {
                                this.show_file_history(to_history.clone(), window, cx)
                            }))
                        }),
                    )
                    .child(
                        ui::seg("file-blame", tr("逐行追溯"), blame, cx).when(!blame, |seg| {
                            seg.on_click(cx.listener(move |this, _, _, cx| {
                                this.show_blame(to_blame.clone(), cx)
                            }))
                        }),
                    ),
            )
            .child(diff_tools::tool(
                "file-history-open",
                IconName::Files,
                false,
                tr("在文件页中打开"),
                cx,
                cx.listener(move |this, _, window, cx| this.show_file(open.clone(), window, cx)),
            ))
    }

    /// 搜到几项，前后跳。
    fn render_hits(&self, look: Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.history.needle.is_empty() {
            return None;
        }
        // 没取完的等 kuaid 那边找完再报个数：现在有的只是已取到的那些里的（照样标出来）
        let finding = match &self.history.load {
            Load::Loading => true,
            Load::Ready { partial: true, .. } => {
                !(self.history.remote_find.as_ref()).is_some_and(|found| found.rows.is_some())
            }
            _ => false,
        };
        let matches = self.history.matches.len();
        let info: SharedString = match (finding, matches, self.history.match_pos) {
            (true, ..) => tr("正在查找…").into(),
            (_, 0, _) => tr("没有匹配的提交").into(),
            (_, _, Some(pos)) => format!("{} / {matches}", pos + 1).into(),
            _ => tf!("{matches} 项匹配", matches).into(),
        };
        let step = |id: &'static str, icon: IconName, tip: &'static str, by: isize| {
            diff_tools::tool(
                id,
                icon,
                false,
                tip,
                cx,
                cx.listener(move |this, _, _, cx| this.next_match(by, cx)),
            )
        };
        let steps = (matches > 0).then(|| {
            [
                step(
                    "match-prev",
                    IconName::ChevronUp,
                    tr("上一个匹配的提交（Shift+Enter）"),
                    -1,
                ),
                step(
                    "match-next",
                    IconName::ChevronDown,
                    tr("下一个匹配的提交（Enter）"),
                    1,
                ),
            ]
        });
        Some(
            h_flex()
                .min_w_0()
                .flex_shrink(1.)
                .child(
                    ui::clipped("match-info", info)
                        .px(px(4.))
                        .text_size(ui::text_px(12.5))
                        .text_color(look.muted),
                )
                .children(steps.into_iter().flatten())
                .into_any_element(),
        )
    }

    /// 搜索框右边选「搜什么」的按钮；`bare`：地方不够，只画图标。
    fn render_search_by(&self, bare: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity().downgrade();
        let current = self.history.search_by;
        // 不加悬停提示：提示出现在按钮下面，会盖住弹出的菜单
        let button = Button::new("search-by").accessibility_label(current.label());
        let on = current != SearchBy::ALL[0];
        let button = match bare {
            true => ui::chip_button(button, Some(IconName::ListFilter), "", on, cx),
            false => ui::chip_button(button, None, current.label(), on, cx),
        };
        button.flex_none().dropdown_menu(move |mut menu, _, _| {
            for by in SearchBy::ALL {
                let view = view.clone();
                menu = menu.item(
                    PopupMenuItem::new(by.label())
                        .checked(by == current)
                        .on_click(move |_, window, cx| {
                            view.update(cx, |this, cx| this.set_search_by(by, window, cx))
                                .ok();
                        }),
                );
            }
            menu
        })
    }

    /// 看哪些提交：哪些分支的、只走主线、画不画贮藏。
    fn render_scope_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity().downgrade();
        let scope = self.history.scope.clone();
        let hidden = self.hidden_refs(cx);
        let (stashes, first_parent) = self.graph_options(cx);
        let label: String = match &scope {
            Scope::All if !hidden.is_empty() => tf!("已隐藏 {n} 个", n = hidden.len()),
            Scope::All if first_parent => tr("仅主线").into(),
            Scope::All => tr("所有分支").into(),
            Scope::Current => match self.status.as_ref().and_then(|s| s.branch.clone()) {
                Some(branch) => branch,
                None => tr("仅当前 HEAD").into(),
            },
            Scope::Only { name, .. } => name.clone(),
        };
        let filtered = scope != Scope::All || !hidden.is_empty() || first_parent;
        // 不加悬停提示：提示出现在按钮下面，会盖住弹出的菜单
        let button = Button::new("history-scope").accessibility_label(label.clone());
        ui::chip_button(button, Some(IconName::GitBranch), label, filtered, cx)
            .max_w(px(240.))
            .dropdown_menu(move |mut menu, _, _| {
                let pick = |label: SharedString, to: Scope, on: bool| {
                    let view = view.clone();
                    PopupMenuItem::new(label)
                        .checked(on)
                        .on_click(move |_, window, cx| {
                            view.update(cx, |this, cx| this.set_scope(to.clone(), window, cx))
                                .ok();
                        })
                };
                let option = |label: &'static str, on: bool, stash: bool| {
                    let view = view.clone();
                    PopupMenuItem::new(label)
                        .checked(on)
                        .on_click(move |_, _, cx| {
                            view.update(cx, |this, cx| this.toggle_graph_option(stash, cx))
                                .ok();
                        })
                };
                menu = menu
                    .item(pick(tr("所有分支").into(), Scope::All, scope == Scope::All))
                    .item(pick(
                        tr("当前分支及其上游").into(),
                        Scope::Current,
                        scope == Scope::Current,
                    ));
                if let Scope::Only { name, .. } = &scope {
                    menu = menu.item(pick(tf!("仅显示 {name}", name).into(), scope.clone(), true));
                }
                menu = menu
                    .separator()
                    .item(option(tr("仅沿第一父提交（主线）"), first_parent, false))
                    .item(option(tr("显示贮藏"), stashes, true));
                if !hidden.is_empty() {
                    menu = menu
                        .separator()
                        .item(PopupMenuItem::label(tr("已隐藏（点击取消隐藏）")));
                    for full in hidden.iter().take(12) {
                        let (view, full) = (view.clone(), full.clone());
                        menu =
                            menu.item(PopupMenuItem::new(short_ref(&full).to_string()).on_click(
                                move |_, _, cx| {
                                    view.update(cx, |this, cx| {
                                        this.toggle_hidden(full.clone(), cx)
                                    })
                                    .ok();
                                },
                            ));
                    }
                    let view = view.clone();
                    menu = menu.item(PopupMenuItem::new(tr("全部取消隐藏")).on_click(
                        move |_, _, cx| {
                            view.update(cx, |this, cx| this.show_all_hidden(cx)).ok();
                        },
                    ));
                }
                menu
            })
    }

    // ---- 列表 ----

    fn render_log_list(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let trunk = self.trunk();
        let list = match &self.history.load {
            Load::Idle | Load::Loading => note(tr("正在读取提交历史…"), look.muted),
            Load::Empty => note(tr("暂无提交"), look.muted),
            Load::Failed(err) => note(err.clone(), look.danger),
            Load::Ready { data, .. } => uniform_list(
                "commits",
                // 最后多一行写有多少个
                data.commits.len() + 1,
                cx.processor(move |this, range: Range<usize>, _window, cx| {
                    this.render_commit_rows(range, look, &trunk, cx)
                }),
            )
            .track_scroll(&self.history.scroll)
            .size_full()
            .into_any_element(),
        };
        div()
            .size_full()
            .track_focus(&self.history.focus)
            .on_key_down(cx.listener(Self::history_key))
            .child(list)
            .into_any_element()
    }

    /// 当前分支在提交图里的样子：提交图、HEAD 没变就用算好的。
    fn trunk(&mut self) -> Arc<Trunk> {
        let head = (self.status.as_ref())
            .and_then(|status| status.head.clone())
            .unwrap_or_default();
        let Load::Ready { data, .. } = &self.history.load else {
            return Arc::default();
        };
        if let Some((graph, at, trunk)) = &self.history.trunk
            && Arc::ptr_eq(graph, &data.graph)
            && *at == head
        {
            return trunk.clone();
        }
        let row = (data.commits.iter()).position(|commit| *commit.id == *head);
        let trunk = Arc::new(Trunk::new(&data.graph, row.unwrap_or(usize::MAX), |ix| {
            &data.commits[ix].parents
        }));
        self.history.trunk = Some((data.graph.clone(), head, trunk.clone()));
        trunk
    }

    /// 选中的提交在不在当前分支上；不知道的（没在列表里）当不在。
    pub(super) fn selected_is_mine(&mut self) -> bool {
        let trunk = self.trunk();
        (self.history.selected).is_some_and(|row| trunk.is_mine(row))
    }

    /// 列表最后一行：有多少个提交，悬停看读了多久。
    fn log_count(&self) -> Option<(String, String)> {
        let Load::Ready { data, partial } = &self.history.load else {
            return None;
        };
        let n = data.commits.len();
        // 还没取完：没在取的是往下滚了再取
        let mut text = match (*partial, self.history.wanted > n) {
            (true, true) => tf!("前 {n} 个提交 · 正在加载…", n),
            (true, false) => tf!("前 {n} 个提交", n),
            (false, _) => tf!("{n} 个提交", n),
        };
        if self.history.reloading && !partial {
            text.push_str(tr(" · 正在刷新…"));
        }
        let (build, rows) = self.history.last_rows_build;
        let detail = tf!(
            "{stats} · 构建 {rows} 行 {as_micros} µs",
            stats = data.stats,
            rows,
            as_micros = build.as_micros()
        );
        Some((text, detail))
    }

    /// 认一个引用名是不是远程分支：按读到的引用认，不按名字里有没有斜杠猜。
    pub(super) fn remote_check(&self) -> impl Fn(&str) -> bool + use<'_> {
        let remotes: HashSet<&str> = self.refs.remotes.iter().map(|b| b.name.as_str()).collect();
        let names = &self.remote_names;
        move |name: &str| {
            remotes.contains(name)
                || name.split_once('/').is_some_and(|(remote, rest)| {
                    rest == "HEAD" && names.iter().any(|n| n == remote)
                })
        }
    }

    fn render_commit_rows(
        &mut self,
        range: Range<usize>,
        look: Look,
        trunk: &Trunk,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let started = Instant::now();
        let (loaded, partial) = match &self.history.load {
            Load::Ready { data, partial } => (data.commits.len(), *partial),
            _ => return Vec::new(),
        };
        // 滚到快没有了：接着取一页
        self.history.visible_end = range.end.min(loaded);
        if partial && range.end + PAGE_AHEAD >= loaded {
            self.want_history_rows(loaded + PAGE);
        }
        let Load::Ready { data, .. } = &self.history.load else {
            return Vec::new();
        };
        let columns = Columns::new(self.history.list_width, data.graph.max_lanes);
        let marks = self.history.has_marks();
        let subject = columns.subject - if marks { 24. } else { 0. };
        let badge_budget = badge_budget(subject);
        let searching = !self.history.needle.is_empty();
        let is_remote = self.remote_check();
        // 隐藏起来的分支、标签：它指着的提交要是别的引用也够得着，提交还在，但它的名字不显示
        // （只看某个分支时「隐藏」不起作用，名字也照常显示）
        let hidden = if self.history.scope == Scope::All {
            self.hidden_refs(cx)
        } else {
            Vec::new()
        };
        let now = chrono::Utc::now().timestamp();
        let clocks = fr_ui::clock::of(&self.machine(), cx);
        let tones = ui::tones(cx);
        let rows: Vec<AnyElement> = range
            .clone()
            .filter_map(|ix| {
                if ix == loaded {
                    let (text, detail) = self.log_count()?;
                    return Some(
                        h_flex()
                            .h(px(ROW_HEIGHT))
                            .w_full()
                            .justify_center()
                            .text_size(ui::text_px(12.))
                            .text_color(look.dim)
                            .child(div().id("history-status").child(text).tooltip(
                                move |window, cx| {
                                    ui::full_text_tip(detail.clone().into(), window, cx)
                                },
                            ))
                            .into_any_element(),
                    );
                }
                let commit = data.commits.get(ix)?;
                let in_multi = self.history.multi.len() > 1
                    && self.history.multi.iter().any(|id| **id == *commit.id);
                let selected = self.history.selected == Some(ix) || in_multi;
                // 搜索时不匹配的提交变淡，提交图照常画
                let dim = searching && self.history.matches.binary_search(&ix).is_err();
                // 待推送的标 ↑，待拉取的标 ↓
                let way = match marks {
                    true if self.history.unpushed.contains(&commit.id) => {
                        Some((IconName::ArrowUp, tr("待推送：上游分支不含此提交")))
                    }
                    true if self.history.unpulled.contains(&commit.id) => {
                        Some((IconName::ArrowDown, tr("待拉取：当前分支不含此提交")))
                    }
                    _ => None,
                };
                // 画进提交图的贮藏：菜单是贮藏的那一份（应用、弹出、删除……）
                let is_stash = data.stashes.contains(&commit.id);
                let menu = match (in_multi, is_stash) {
                    (_, true) => (self.stash_at(&commit.id))
                        .and_then(|at| self.sidebar_menu(SideItem::Stash(at), cx)),
                    (true, false) => Some(self.multi_commit_menu(cx)),
                    (false, false) => self.commit_menu(ix, cx),
                };
                // 合并请求、检查的小牌：引用的牌子让出它的地方
                let forged = match is_stash {
                    true => None,
                    false => self.forges.book.marks().commits.get(&*commit.id),
                };
                let budget =
                    badge_budget - forged.map_or(0., crate::repo::forges::commit_mark_width);
                let forged = forged.and_then(|_| self.commit_mark(&commit.id, cx));
                // 牌子的底是它那条分支的颜色，不透明：选中的行上也干净
                let lane = match trunk.is_on(ix) {
                    true => tones.trunk,
                    false => graph_paint::lane_color(data.graph.rows[ix].color, &tones.lanes),
                };
                let own = Look {
                    chip: tones.card.blend(lane.opacity(0.15)),
                    ..look
                };
                let badges = ref_badges(
                    &commit.refs,
                    &is_remote,
                    &hidden,
                    budget,
                    ix,
                    own,
                    &mut |label, badge| self.wire_badge(label, badge, cx),
                );
                let time = commit.time;
                let row = line(ix, selected, look)
                    .aria_label(commit.subject.clone())
                    .test_support()
                    .when(dim, |row| row.opacity(0.34))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        this.history.focus.focus(window, cx);
                        // Ctrl 加点击：加进多选或去掉；Shift 加点击：从选中的连到这一个
                        let modifiers = event.modifiers();
                        if modifiers.control || modifiers.platform {
                            this.toggle_multi_commit(ix, cx);
                            return;
                        }
                        if modifiers.shift {
                            this.range_multi_commit(ix, cx);
                            return;
                        }
                        this.select_commit(ix, cx)
                    }))
                    // 点右键先选中这一行，菜单里的操作都是对它做的；点在多选的提交上就保持多选
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _, _, cx| {
                            if in_multi {
                                return;
                            }
                            if this.history.selected != Some(ix) || this.history.multi.len() > 1 {
                                let before =
                                    this.history.selected_commit().map(|c| c.id.to_string());
                                this.select_commit(ix, cx);
                                this.history.marked = before;
                            }
                        }),
                    )
                    .child(
                        graph_paint::Cell::new(&data.graph, trunk, ix, is_stash, columns.lanes)
                            .render(cx),
                    )
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(BADGE_GAP))
                            .overflow_hidden()
                            .children(badges)
                            .children(forged)
                            .when(is_stash, |cell| {
                                cell.child(
                                    chip(look.chip, look.muted)
                                        .child(Icon::new(IconName::Archive).size(px(11.)))
                                        .child(tr("贮藏")),
                                )
                            })
                            .child(
                                ui::clipped(
                                    ("subject", ix),
                                    SharedString::from(commit.subject.to_string()),
                                )
                                .pl(px(4.))
                                .when(is_stash, |d| d.text_color(look.muted)),
                            ),
                    )
                    .children(way.map(|(icon, tip)| {
                        div()
                            .id(("pending", ix))
                            .flex_none()
                            .text_color(look.muted)
                            .child(Icon::new(icon).size(px(14.)))
                            .tooltip(move |window, cx| ui::tip(tip, window, cx))
                    }))
                    .when_some(columns.author, |row, width| {
                        row.child(
                            div().w(px(width)).flex_none().child(
                                ui::clipped(
                                    ("author", ix),
                                    SharedString::from(commit.author.to_string()),
                                )
                                .text_size(ui::text_px(12.5))
                                .text_color(look.muted),
                            ),
                        )
                    })
                    .when(columns.sha, |row| {
                        row.child(
                            div()
                                .w(px(SHA_WIDTH))
                                .flex_none()
                                .text_size(ui::text_px(12.))
                                .font_family(fr_ui::fonts::mono())
                                .text_color(look.dim)
                                .child(SharedString::from(short_id(&commit.id).to_string())),
                        )
                    })
                    .child(time_cell(("commit-time", ix), time, now, &clocks, look));
                Some(slot(match menu {
                    Some(menu) => row.context_menu(menu).into_any_element(),
                    None => row.into_any_element(),
                }))
            })
            .collect();
        drop(is_remote);
        let elapsed = started.elapsed();
        self.history.last_rows_build = (elapsed, range.len());
        if let Some(bench) = &mut self.history.bench {
            bench.row_builds.push(elapsed);
        }
        rows
    }

    /// 这个提交是第几个贮藏。
    pub(super) fn stash_at(&self, id: &str) -> Option<usize> {
        (self.refs.stashes.iter()).position(|stash| *stash.target == *id)
    }
}

/// 右边那块面里的一行工具；放不下时换行。
pub(in crate::repo) fn pane_bar() -> Div {
    h_flex()
        .flex_none()
        .min_h(px(44.))
        .py(px(6.))
        .pl(px(20.))
        .pr(px(10.))
        .flex_wrap()
        .gap_x(px(10.))
        .gap_y(px(4.))
}

/// 文件清单里的一行。
pub(in crate::repo) fn small_row(
    id: impl Into<ElementId>,
    depth: usize,
    on: bool,
    look: Look,
) -> Stateful<Div> {
    h_flex()
        .id(id)
        .flex_none()
        .h(px(28.))
        .pl(px(12. + depth as f32 * file_tree::INDENT))
        .pr(px(10.))
        .gap(px(8.))
        .rounded(px(8.))
        .text_size(ui::text_px(13.))
        .cursor_pointer()
        .when(on, |row| row.bg(look.selected))
        .when(!on, |row| row.hover(|s| s.bg(look.hover)))
}

/// 时间那一格：近的写几点，悬停看全。
pub(in crate::repo) fn time_cell(
    id: impl Into<ElementId>,
    at: i64,
    now: i64,
    clocks: &Clocks,
    look: Look,
) -> Stateful<Div> {
    let full = clocks.beside(format_time(at).to_string(), at);
    div()
        .id(id)
        .w(px(TIME_WIDTH))
        .flex_none()
        .text_right()
        .whitespace_nowrap()
        .text_size(ui::text_px(12.5))
        .text_color(look.muted)
        .child(when(at, now))
        .tooltip(move |window, cx| ui::tip(full.clone(), window, cx))
}

pub(super) fn short_id(id: &str) -> &str {
    &id[..id.len().min(8)]
}

/// 行里的小牌：引用、「贮藏」。
fn chip(bg: Hsla, fg: Hsla) -> Div {
    h_flex()
        .flex_none()
        .h(px(18.))
        .px(px(BADGE_PAD / 2.))
        .gap(px(4.))
        .rounded(px(5.))
        .bg(bg)
        .text_size(ui::text_px(11.5))
        .line_height(px(18.))
        .text_color(fg)
        .whitespace_nowrap()
}

/// 估一个小牌的宽度：大写字母宽一些，汉字一个算 12；加左右内边距和图标。
fn badge_width(label: &RefLabel) -> f32 {
    let text: f32 = (label.name.chars())
        .map(|c| match c {
            c if !c.is_ascii() => 12.,
            c if c.is_ascii_uppercase() => 8.,
            _ => 6.2,
        })
        .sum();
    let icon = if label.kind == RefKind::Tag {
        BADGE_ICON
    } else {
        0.
    };
    text.min(BADGE_TEXT_MAX) + BADGE_PAD + icon
}

/// 「说明」一格里最多拿多宽放小牌：说明至少留 200，窄的时候至少留四成半。
fn badge_budget(subject_width: f32) -> f32 {
    (subject_width - 200.).max(subject_width * 0.55)
}

/// 这么宽里放得下前几个小牌。至少放一个；有放不下的，要先给「+N」留出位置。
fn badges_that_fit(widths: &[f32], budget: f32) -> usize {
    let total: f32 = widths.iter().map(|w| w + BADGE_GAP).sum();
    if total <= budget {
        return widths.len();
    }
    let mut used = BADGE_MORE + BADGE_GAP;
    let mut count = 0;
    for width in widths {
        if count > 0 && used + width + BADGE_GAP > budget {
            break;
        }
        used += width + BADGE_GAP;
        count += 1;
    }
    count
}

pub(super) fn ref_badges(
    refs: &str,
    is_remote: &dyn Fn(&str) -> bool,
    hidden: &[String],
    budget: f32,
    row: usize,
    look: Look,
    wire: &mut dyn FnMut(&RefLabel, Stateful<Div>) -> AnyElement,
) -> Vec<AnyElement> {
    let mut labels = ref_labels(refs, is_remote);
    if !hidden.is_empty() {
        labels.retain(|label| !hidden.contains(&label.full_name()));
    }
    let widths: Vec<f32> = labels.iter().map(badge_width).collect();
    let shown = badges_that_fit(&widths, budget);
    let mut badges: Vec<AnyElement> = (labels[..shown].iter().enumerate())
        .map(|(at, label)| wire(label, badge(row, at, label, look)))
        .collect();
    if shown < labels.len() {
        // 收起来的那些：鼠标停在「+N」上能看到名字
        let hidden: SharedString = labels[shown..]
            .iter()
            .map(|l| l.name.as_str())
            .collect::<Vec<_>>()
            .join(tr("、"))
            .into();
        badges.push(
            chip(look.chip, look.muted)
                .id(("more-refs", row))
                .child(format!("+{}", labels.len() - shown))
                .tooltip(move |window, cx| ui::tip(hidden.clone(), window, cx))
                .into_any_element(),
        );
    }
    badges
}

/// 一个分支、标签的小牌。名字太长会截掉，停上去看全名。`at` 是这一行里的第几个。
fn badge(row: usize, at: usize, label: &RefLabel, look: Look) -> Stateful<Div> {
    let (bg, fg) = match label.kind {
        RefKind::Current => (look.trunk, look.fg),
        // 分离的 HEAD：提醒一下
        RefKind::Head => (look.chip, look.warning),
        _ => (look.chip, look.muted),
    };
    chip(bg, fg)
        .id(SharedString::from(format!("ref-badge-{row}-{at}")))
        .max_w(px(BADGE_TEXT_MAX + BADGE_PAD + BADGE_ICON))
        .when(label.kind == RefKind::Current, |chip| {
            chip.font_weight(FontWeight::MEDIUM)
        })
        .when(label.kind == RefKind::Tag, |chip| {
            chip.child(Icon::new(IconName::Tag).size(px(11.)).flex_none())
        })
        .child(ui::clipped(
            ("badge", at),
            SharedString::from(label.name.clone()),
        ))
}

/// 改动视图里每个文件的标题：文件名、目录、增删行数、新增还是删除。
/// 组件库自带的标题和最长的一行代码一样宽，行一长，右边的行数就在看不见的地方；
/// 这里把宽度限制在看得见的范围里。
pub(in crate::repo) fn diff_file_header(file: &DiffFile, width: Pixels, cx: &App) -> Div {
    let path = file.path().to_string();
    let tip = match (file.original_path(), file.modified_path()) {
        (Some(old), Some(new)) if old != new => format!("{old} → {new}"),
        _ => path.clone(),
    };
    let status = match file.status() {
        DiffFileStatus::Added => tr("新增"),
        DiffFileStatus::Deleted => tr("已删除"),
        DiffFileStatus::Renamed => tr("已重命名"),
        DiffFileStatus::Copied => tr("已复制"),
        DiffFileStatus::Conflicted => tr("有冲突"),
        _ => "",
    };
    let status: SharedString = match (file.status(), file.original_path()) {
        (DiffFileStatus::Renamed, Some(old)) => tf!("由 {old} 重命名", old).into(),
        _ => status.into(),
    };
    let muted = cx.theme().muted_foreground;
    let id = ElementId::Name(format!("diff-file:{tip}").into());
    h_flex()
        .w_full()
        .max_w(width)
        .h(px(26.))
        .gap(px(10.))
        .child(
            file_tree::file_name(id, &path, tip, false, cx)
                .flex_initial()
                .min_w(px(40.))
                .text_size(ui::text_px(13.)),
        )
        .child(ui::plus_minus(file.additions(), file.deletions(), cx))
        .when(!status.is_empty(), |header| {
            header.child(
                div()
                    .flex_none()
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
                    .child(status),
            )
        })
        .child(div().flex_1())
}

#[cfg(test)]
mod tests {
    use super::{Columns, badge_budget, badge_width, badges_that_fit};
    use crate::repo::history::{RefKind, RefLabel};

    #[test]
    fn 列表窄时少写几格() {
        let wide = Columns::new(1100., 3);
        assert!(wide.author == Some(110.) && wide.sha && wide.lanes == 3);
        assert_eq!(Columns::new(820., 3).author, Some(72.));
        let small = Columns::new(636., 3);
        assert!(small.author.is_some() && !small.sha);
        assert!(small.subject > 300., "{small:?}");
        // 最窄的：不写作者，提交图让出地方
        let narrow = Columns::new(320., 12);
        assert!(narrow.author.is_none() && narrow.lanes < 6);
        assert!(narrow.subject > 90., "{narrow:?}");
    }

    #[test]
    fn 小牌放不下时折起后面的() {
        // 都放得下
        assert_eq!(badges_that_fit(&[40., 40.], 100.), 2);
        // 放不下：给「+N」留 34，只够第一个
        assert_eq!(badges_that_fit(&[40., 40., 40.], 100.), 1);
        assert_eq!(badges_that_fit(&[40., 40., 40.], 125.), 2);
        // 再窄也放一个
        assert_eq!(badges_that_fit(&[90., 130.], 50.), 1);
        assert_eq!(badges_that_fit(&[], 50.), 0);
    }

    #[test]
    fn 窄窗口里说明至少留四成半() {
        assert_eq!(badge_budget(600.), 400.);
        assert!((badge_budget(260.) - 143.).abs() < 0.01);
        let label = |name: &str, kind| RefLabel {
            name: name.into(),
            kind,
        };
        // 很长的名字按上限算
        assert_eq!(badge_width(&label(&"x".repeat(100), RefKind::Local)), 184.);
        assert_eq!(badge_width(&label("HEAD", RefKind::Head)), 46.);
        // 标签多一个图标
        assert_eq!(badge_width(&label("A", RefKind::Tag)), 37.);
    }
}
