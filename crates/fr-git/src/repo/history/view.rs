//! 提交历史的画法：左边提交图和列表，右边一块圆角的面是选中的提交（说明、能做的、改动）；右边不够宽时
//! 上下排（见 `layout::log_stacks`）。找回提交共用：列表换成那边的，右边照用。

use fr_ui::graph_paint::Trunk;
use gpui_kit::component::Disableable as _;

use super::*;
use crate::repo::recover::when;
use crate::repo::sidebar::SideItem;
use crate::repo::{Mode, SHEET_GAP, sheet};

/// 一行多高：提交、找回提交的记录都是
pub(in crate::repo) const ROW_HEIGHT: f32 = 34.;
/// 一行里各格之间
const GAP: f32 = 10.;
const AUTHOR_WIDTH: f32 = 72.;
const TIME_WIDTH: f32 = 92.;
const SHA_WIDTH: f32 = 62.;
/// 行两边让开 8，里面左边 4、右边 12
const ROW_PAD: f32 = 32.;
/// 提交改的文件超过这么多个，文件清单上面才有过滤框
const FILTER_FROM: usize = 8;
/// 引用小牌里的字最宽这么宽，再长用省略号
const BADGE_TEXT_MAX: f32 = 170.;
/// 小牌的左右内边距；标签前面的图标
const BADGE_PAD: f32 = 14.;
const BADGE_ICON: f32 = 15.;
/// 小牌之间
const BADGE_GAP: f32 = 4.;
/// 「+N」那个占的宽度
const BADGE_MORE: f32 = 30.;

/// 列表这么宽时，一行里写哪几样。
#[derive(Clone, Copy, Debug, PartialEq)]
struct Columns {
    /// 提交图画几条泳道
    lanes: u16,
    author: bool,
    sha: bool,
    /// 说明那一格多宽
    subject: f32,
}

impl Columns {
    /// `alone`：旁边没有详情，写得下哈希。
    fn new(width: f32, max_lanes: u16, alone: bool) -> Columns {
        let narrow = width < 480.;
        let inner = width - ROW_PAD;
        let share = if narrow { 0.25 } else { 0.36 };
        let lanes = graph_paint::lanes_in(max_lanes, inner * share);
        let (author, sha) = (!narrow, alone && width >= 700.);
        let mut subject =
            inner - f32::from(graph_paint::column_width(lanes)) - GAP * 2. - TIME_WIDTH;
        if author {
            subject -= AUTHOR_WIDTH + GAP;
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

/// 提交说明分成标题（到第一个空行，几行并成一行）和正文。
fn split_message(message: &str) -> (String, String) {
    let message = message.trim();
    let mut lines = message.lines();
    let title: Vec<&str> = (lines.by_ref())
        .map(str::trim)
        .take_while(|line| !line.is_empty())
        .collect();
    let body: Vec<&str> = lines.collect();
    (
        title.join(" "),
        body.join("\n").trim_matches('\n').to_string(),
    )
}

impl RepoView {
    pub(in crate::repo) fn render_history(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let sizes = self.sizes(cx);
        let main = f32::from(self.viewport.width) - sizes.sidebar;
        let stacked = self.stacked_log(cx);
        let alone = stacked || self.history.collapsed;
        self.history.list_width = if alone { main } else { sizes.log_list };
        self.history.list_alone = alone;
        let recover = self.mode == Mode::Recover;
        let (bar, list) = match recover {
            true => (
                self.render_recover_bar(stacked, cx),
                self.render_recover_list(cx),
            ),
            false => (
                self.render_log_bar(main, stacked, cx),
                self.render_log_list(cx),
            ),
        };
        let pane = (!self.history.collapsed).then(|| self.render_commit_pane(stacked, cx));
        let list = div().size_full().overflow_hidden().child(list);
        // 找回提交收起了详情：选中的那条说明和按钮放在列表下面
        let banner = (recover && self.history.collapsed)
            .then(|| self.render_recover_banner(cx))
            .flatten();
        let banner = banner.map(|banner| {
            div()
                .flex_none()
                .px(px(SHEET_GAP))
                .pb(px(SHEET_GAP))
                .child(sheet(cx).h_auto().pb(px(16.)).child(banner))
        });
        let body = match (pane, stacked) {
            (None, _) => v_flex()
                .flex_1()
                .min_h_0()
                .child(div().flex_1().min_h_0().child(list))
                .children(banner)
                .into_any_element(),
            (Some(pane), false) => h_flex()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .child(
                    div()
                        .relative()
                        .flex_none()
                        .w(px(sizes.log_list))
                        .h_full()
                        .child(list)
                        .child(self.split_handle(Split::LogList, cx)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .pr(px(SHEET_GAP))
                        .pb(px(SHEET_GAP))
                        .child(pane),
                )
                .into_any_element(),
            (Some(pane), true) => v_flex()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .flex_1()
                        .min_h(px(crate::repo::layout::COMMIT_LIST_MIN))
                        .child(list),
                )
                .child(
                    div()
                        .relative()
                        .flex_none()
                        .h(px(sizes.details_height + SHEET_GAP))
                        .px(px(SHEET_GAP))
                        .pb(px(SHEET_GAP))
                        .child(pane)
                        .child(self.split_handle(Split::DetailsHeight, cx)),
                )
                .into_any_element(),
        };
        v_flex()
            .size_full()
            .child(bar)
            .child(body)
            .into_any_element()
    }

    // ---- 列表上面那一行 ----

    /// 收起、展开详情。
    pub(in crate::repo) fn pane_toggle(
        &self,
        id: &'static str,
        stacked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let shown = !self.history.collapsed;
        let (icon, tip) = match (stacked, shown) {
            (false, true) => (IconName::PanelRightClose, tr("收起详情")),
            (false, false) => (IconName::PanelRightOpen, tr("展开详情")),
            (true, true) => (IconName::PanelBottomClose, tr("收起详情")),
            (true, false) => (IconName::PanelBottomOpen, tr("展开详情")),
        };
        diff_tools::tool(
            id,
            icon,
            false,
            tip,
            cx,
            cx.listener(|this, _, _, cx| this.toggle_history_details(cx)),
        )
    }

    fn render_log_bar(&mut self, main: f32, stacked: bool, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let path = self.history.file.clone();
        let search = div()
            .w(px(220.))
            .flex_shrink(1.)
            .min_w(px(130.))
            .child(ui::search_field(&self.history.search, cx));
        let hits = self.render_hits(look, cx);
        let toggle = self.pane_toggle("toggle-details", stacked, cx);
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
                .children(hits)
                .child(toggle),
            None => bar
                .child(search)
                .child(self.render_search_by(main < 620., cx))
                .children(hits)
                .child(div().flex_1())
                .child(self.render_scope_button(cx))
                .child(toggle),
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
    fn selected_is_mine(&mut self) -> bool {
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
    fn remote_check(&self) -> impl Fn(&str) -> bool + use<'_> {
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
        let columns = Columns::new(
            self.history.list_width,
            data.graph.max_lanes,
            self.history.list_alone,
        );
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
                    true => tones.stick_dark,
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
                    .when(columns.author, |row| {
                        row.child(
                            div().w(px(AUTHOR_WIDTH)).flex_none().child(
                                ui::clipped(
                                    ("author", ix),
                                    SharedString::from(commit.author.to_string()),
                                )
                                .text_size(ui::text_px(12.5))
                                .text_color(look.muted),
                            ),
                        )
                    })
                    .child(time_cell(("commit-time", ix), time, now, look))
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
                    });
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
    fn stash_at(&self, id: &str) -> Option<usize> {
        (self.refs.stashes.iter()).position(|stash| *stash.target == *id)
    }

    // ---- 右边：选中的提交 ----

    fn render_commit_pane(&mut self, stacked: bool, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let recover = self.mode == Mode::Recover;
        if !recover && let Some(panel) = self.render_multi_commits(cx) {
            return sheet(cx).child(panel).into_any_element();
        }
        // 矮的时候说明只留两行，操作在「⋯」里
        let compact = stacked || f32::from(self.content_viewport().height) < 620.;
        let banner = recover.then(|| self.render_recover_banner(cx)).flatten();
        let below = banner.is_some();
        let head = self.render_commit_head(compact, below, look, cx);
        let empty = head.is_none();
        sheet(cx)
            .children(banner)
            .children(head)
            .child(match empty {
                true if recover && self.recover_gone() => div().flex_1().into_any_element(),
                true => div()
                    .flex_1()
                    .min_h_0()
                    .child(note(self.history.diff_info.clone(), look.muted))
                    .into_any_element(),
                false => self.render_commit_body(look, cx),
            })
            .child(fr_ui::lay::corners(cx))
            .into_any_element()
    }

    /// 说明、谁、什么时候、哪个提交，和能对它做的。没读好的没有。
    fn render_commit_head(
        &mut self,
        compact: bool,
        below: bool,
        look: Look,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let d = self.history.details.as_ref()?;
        let (title, body) = split_message(&d.message);
        let at = LinkAt {
            machine: fr_ui::machines::machine_of(&self.entry).to_string(),
            cwd: self.entry.path.clone(),
            ..LinkAt::default()
        };
        (self.history.title).update(cx, |said, cx| said.set(&d.id, &title, at.clone(), cx));
        // 地方小时只露两行：空行不占
        let (key, body) = match compact {
            true => (format!("{}-tight", d.id), tight(&body)),
            false => (d.id.clone(), body),
        };
        (self.history.said).update(cx, |said, cx| said.set(&key, &body, at, cx));
        let actions = match self.mode == Mode::Recover {
            // 找回提交：能做的写在上面那一段底下
            true => (Vec::new(), None),
            false => self.commit_actions(cx),
        };
        let (buttons, more) = actions;
        let buttons = if compact { Vec::new() } else { buttons };
        let (above, more_below) = match compact {
            true => (more, None),
            false => (None, more),
        };
        let meta = self.render_commit_meta(look, cx);
        let acts = !buttons.is_empty() || more_below.is_some();
        Some(
            v_flex()
                .flex_none()
                .px(px(22.))
                .pt(px(if below { 12. } else { 16. }))
                .gap(px(6.))
                .child(
                    h_flex()
                        .items_start()
                        .gap(px(8.))
                        .child(
                            div()
                                .id("commit-title")
                                .flex_1()
                                .min_w_0()
                                .max_h(px(72.))
                                .overflow_y_scroll()
                                .text_size(ui::text_px(16.))
                                .line_height(px(24.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(self.history.title.clone()),
                        )
                        .children(above),
                )
                .when(!body.is_empty(), |head| {
                    head.child(
                        div()
                            .id("commit-said")
                            .max_h(px(if compact { 42. } else { 126. }))
                            .overflow_y_scroll()
                            .text_size(ui::text_px(13.5))
                            .line_height(px(21.))
                            .text_color(look.muted)
                            .child(self.history.said.clone()),
                    )
                })
                .children(meta)
                .when(acts, |head| {
                    head.child(
                        h_flex()
                            .pt(px(6.))
                            .flex_wrap()
                            .gap(px(6.))
                            .children(buttons)
                            .children(more_below),
                    )
                })
                .into_any_element(),
        )
    }

    /// 谁、什么时候、哪个提交，它的父提交、引用。
    fn render_commit_meta(&self, look: Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.history.details.as_ref()?;
        let who = |id: &'static str, text: String, email: &str| {
            let email = email.to_string();
            div()
                .id(id)
                .flex_none()
                .child(text)
                .tooltip(move |window, cx| ui::tip(email.clone(), window, cx))
        };
        let committer = (d.committer != d.author || d.committer_time != d.author_time).then(|| {
            who(
                "detail-committer",
                tf!(
                    "提交者 {name} · {time}",
                    name = d.committer,
                    time = format_time(d.committer_time)
                ),
                &d.committer_email,
            )
        });
        let copied = self.history.copied.as_deref() == Some(d.id.as_str());
        let id = d.id.clone();
        let code = |el: Stateful<Div>| {
            el.flex_none()
                .font_family(fr_ui::fonts::mono())
                .text_size(ui::text_px(12.))
                .cursor_pointer()
                .hover(|s| s.text_color(look.fg))
        };
        let sha = code(div().id("detail-sha"))
            .child(match copied {
                true => tr("已复制").to_string(),
                false => short_id(&d.id).to_string(),
            })
            .tooltip(|window, cx| ui::tip(tr("复制哈希"), window, cx))
            .on_click(cx.listener(move |this, _, _, cx| this.copy_sha(id.clone(), cx)));
        let parents = d.parents.iter().enumerate();
        let parents: Vec<_> = parents
            .map(|(at, parent)| {
                let subject = (self.history.position(parent))
                    .and_then(|ix| self.history.commit_at(ix))
                    .map(|commit| commit.subject.to_string());
                let tip = match subject {
                    Some(subject) => tf!("父提交：{subject}", subject),
                    None => tr("父提交").to_string(),
                };
                let to = parent.clone();
                code(div().id(("detail-parent", at)))
                    .child(format!("↑ {}", short_id(parent)))
                    .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| this.reveal_commit(&to, cx)))
            })
            .collect();
        let refs = (self.history.selected_commit())
            .filter(|commit| *commit.id == *d.id)
            .map(|commit| commit.refs.clone())
            .unwrap_or_default();
        let is_remote = self.remote_check();
        let badges = ref_badges(
            &refs,
            &is_remote,
            &[],
            360.,
            usize::MAX,
            look,
            &mut |label, badge| self.wire_badge(label, badge, cx),
        );
        Some(
            h_flex()
                .flex_wrap()
                .gap_x(px(14.))
                .gap_y(px(4.))
                .text_size(ui::text_px(12.5))
                .text_color(look.muted)
                .child(who("detail-author", d.author.clone(), &d.author_email))
                .child(div().flex_none().child(format_time(d.author_time)))
                .children(committer)
                .child(sha)
                .children(parents)
                .when(!badges.is_empty(), |meta| {
                    meta.child(h_flex().flex_wrap().gap(px(BADGE_GAP)).children(badges))
                })
                .into_any_element(),
        )
    }

    /// 复制哈希，那里写一下「已复制」。
    fn copy_sha(&mut self, id: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(id.clone()));
        self.history.copied = Some(id.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1600))
                .await;
            this.update(cx, |this, cx| {
                if this.history.copied.as_ref() == Some(&id) {
                    this.history.copied = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// 说明下面能对这个提交做的，和「⋯」。
    fn commit_actions(&mut self, cx: &mut Context<Self>) -> (Vec<AnyElement>, Option<AnyElement>) {
        let Some(d) = &self.history.details else {
            return (Vec::new(), None);
        };
        let (id, merge) = (d.id.clone(), d.parents.len() > 1);
        let subject = split_message(&d.message).0;
        let busy = self.op.is_some();
        let button = |id: &'static str, label: String| {
            ui::note_button(Button::new(id).secondary(), label).disabled(busy)
        };
        let more = |menu: crate::repo::menus::MenuFn| {
            Button::new("commit-more")
                .small()
                .ghost()
                .icon(ui::icon(IconName::Ellipsis))
                .accessibility_label(tr("更多"))
                .dropdown_menu(menu)
                .into_any_element()
        };
        if let Some(at) = self.stash_at(&id) {
            let pick = {
                let stash = &self.refs.stashes[at];
                (stash.target.clone(), stash.selector.clone())
            };
            let (apply, pop) = (pick.clone(), pick);
            let menu = self.sidebar_menu(SideItem::Stash(at), cx);
            let buttons = vec![
                button("stash-apply", tr("应用").into())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(stash) = this.stash_pick(&apply, window, cx) {
                            this.stash_apply(stash.selector, window, cx)
                        }
                    }))
                    .into_any_element(),
                button("stash-pop", tr("弹出").into())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(stash) = this.stash_pick(&pop, window, cx) {
                            this.stash_pop(stash.selector, window, cx)
                        }
                    }))
                    .into_any_element(),
            ];
            return (buttons, menu.map(more));
        }
        let mine = self.selected_is_mine();
        let row = (self.history.selected)
            .filter(|ix| self.history.commit_at(*ix).is_some_and(|c| *c.id == *id));
        let menu = match row {
            Some(ix) => self.commit_menu(ix, cx),
            None => Some(self.object_menu(id.clone(), subject.clone(), cx)),
        };
        let start = (id.clone(), subject);
        let branch = button("commit-branch", tr("新建分支…").into())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.new_branch_at(Some(start.clone()), String::new(), true, window, cx)
            }))
            .into_any_element();
        let buttons = match mine {
            true => vec![
                branch,
                button("commit-revert", tr("还原").into())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.revert_commit(id.clone(), merge, window, cx)
                    }))
                    .into_any_element(),
            ],
            false => vec![
                button(
                    "commit-pick",
                    tf!("挑拣到 {cur}", cur = self.current_label()),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.cherry_pick(id.clone(), merge, window, cx)
                }))
                .into_any_element(),
                branch,
            ],
        };
        (buttons, menu.map(more))
    }

    /// 说明下面：改动，或者这个提交时的全部文件。
    fn render_commit_body(&mut self, look: Look, cx: &mut Context<Self>) -> AnyElement {
        if self.history.all_files {
            return self.render_all_files(look, cx);
        }
        if !self.history.read_ok || self.history.files.is_empty() {
            let text: SharedString = match self.history.read_ok {
                true => tr("没有内容改动").into(),
                false => self.history.diff_info.clone(),
            };
            return v_flex()
                .flex_1()
                .min_h_0()
                .child(self.commit_tabs(Vec::new(), cx))
                .child(div().flex_1().min_h_0().child(note(text, look.muted)))
                .into_any_element();
        }
        let width = self.commit_pane_width(cx);
        // 并排还是上下排跟着设置走：别的标签页里改了，这里重画时跟上。改动区不够宽时暂以上下排显示
        let split_wanted = self.app.read(cx).settings.diff_split;
        let fits = self.split_fits(width);
        let split = split_wanted && fits;
        // 单看着一个文件：看的是预览的对比，还是普通的改动（上面多一条切换）
        let single = self.history.single.as_ref();
        let single = single.map(|single| (single.preview.clone(), single.file.binary, single.gone));
        if let Some((view, binary, _)) = &single {
            view.update(cx, |view, cx| view.place(Some(*binary), fits, cx));
        }
        let viewed = self.history_viewed(cx).cloned();
        let gone = single.as_ref().is_some_and(|(_, _, gone)| *gone);
        let alone = single.is_some();
        let sides = single.map(|(view, ..)| view).filter(|_| viewed.is_none());
        let image = self.history.image.as_ref().map(|(_, view)| view.clone());
        let mode = if split {
            DiffMode::Split
        } else {
            DiffMode::Unified
        };
        let diff_state = self.history_diff_state();
        if diff_state.read(cx).mode() != mode {
            diff_state.update(cx, |state, cx| state.set_mode(mode, cx));
        }
        let plain = viewed.is_none() && image.is_none();
        let narrow_strip = (split_wanted && !split && plain)
            .then(|| self.narrow_split_strip("details-narrow-split", cx));
        let ws_note = match &self.history.single {
            Some(single) => &single.ws_note,
            None => &self.history.ws_note,
        };
        let ws_strip = ws_note
            .clone()
            .filter(|_| self.ignore_ws && plain)
            .map(|note| diff_tools::info_strip("history-ws-note", note, cx));
        let read_strip = (!self.history.read_note.is_empty() && !alone).then(|| {
            diff_tools::info_strip("history-read-note", self.history.read_note.clone(), cx)
        });
        let search_bar = plain
            .then(|| self.render_diff_search(Where::History, cx))
            .flatten();
        let tools = match (&viewed, &image) {
            (Some(view), _) => PreviewDiff::tools(view, cx),
            (None, Some(_)) => Vec::new(),
            (None, None) => self.commit_diff_tools(&diff_state, split_wanted, cx),
        };
        let bar = match alone || image.is_some() {
            true => self.render_single_title(look, tools, cx),
            false => self.commit_tabs(tools, cx),
        };
        let list = self
            .history
            .list_files
            .then(|| self.render_file_list(look, cx));
        // 去掉文件标题左边的折叠按钮、两边的内边距和滚动条的位置
        let header = self.commit_file_header((width - 60.).max(160.), cx);
        let body = match (viewed, image) {
            (Some(view), _) => div().size_full().child(view).into_any_element(),
            (None, Some(view)) => div().size_full().child(view).into_any_element(),
            (None, None) if gone => note(tr("忽略空白后无差异"), look.muted),
            (None, None) => div()
                .size_full()
                .relative()
                .child(
                    diff_tools::plain_diff(&diff_state)
                        // 并排时两侧各占一半、长行折行
                        .soft_wrap(split)
                        .decorations(self.search_decorations(Where::History, cx))
                        .header_visible(!alone)
                        .render_header(header),
                )
                .child(self.width_guard(diff_tools::DiffAt::History))
                // 按住 Ctrl 滚滚轮调代码字号
                .child(fr_ui::zoom::wheel_zoom(self.app.clone()))
                .into_any_element(),
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .child(bar)
            .children(list)
            .children(sides)
            .children(search_bar)
            .children(read_strip)
            .children(narrow_strip)
            .children(ws_strip)
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    /// 「改动 N｜全部文件」，加减多少行，右边是看改动的工具。放不下时工具换到下一行。
    fn commit_tabs(&self, tools: Vec<AnyElement>, cx: &mut Context<Self>) -> AnyElement {
        let all = self.history.all_files;
        let files = self.history.files.len();
        let (added, removed) = (self.history.files.iter()).fold((0, 0), |(a, r), file| {
            (a + file.additions, r + file.deletions)
        });
        let label = match files {
            0 => tr("改动").to_string(),
            n => tf!("改动 {n}", n),
        };
        pane_bar()
            .child(
                ui::segs(cx)
                    .child(
                        ui::seg("details-files-changed", label, !all, cx).when(all, |seg| {
                            seg.on_click(
                                cx.listener(|this, _, _, cx| this.set_all_files(false, cx)),
                            )
                        }),
                    )
                    .child(ui::seg("details-files-all", tr("全部文件"), all, cx).when(
                        !all,
                        |seg| {
                            seg.on_click(cx.listener(|this, _, _, cx| this.set_all_files(true, cx)))
                        },
                    )),
            )
            .when(!all, |bar| bar.child(ui::plus_minus(added, removed, cx)))
            .child(div().flex_1())
            .child(h_flex().flex_none().children(tools))
            .into_any_element()
    }

    fn commit_diff_tools(
        &self,
        diff_state: &Entity<DiffState>,
        split: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let (prev, next) = (diff_state.clone(), diff_state.clone());
        let list = (self.history.files.len() > 1).then(|| {
            diff_tools::tool(
                "details-files-list",
                IconName::ListTree,
                self.history.list_files,
                tr("文件清单"),
                cx,
                cx.listener(|this, _, _, cx| {
                    this.history.list_files = !this.history.list_files;
                    cx.notify();
                }),
            )
        });
        let mut tools: Vec<AnyElement> = list.into_iter().collect();
        tools.extend([
            diff_tools::tool(
                "diff-prev-change",
                IconName::ArrowUp,
                false,
                tr("上一处改动"),
                cx,
                move |_, _, cx| prev.update(cx, |state, cx| state.previous_change(cx)),
            ),
            diff_tools::tool(
                "diff-next-change",
                IconName::ArrowDown,
                false,
                tr("下一处改动"),
                cx,
                move |_, _, cx| next.update(cx, |state, cx| state.next_change(cx)),
            ),
            self.search_toggle(Where::History, cx),
            self.ws_toggle("history-ignore-ws", cx),
            diff_tools::tool(
                "history-whole-file",
                IconName::UnfoldVertical,
                self.history.whole_file,
                tr("显示整个文件"),
                cx,
                cx.listener(|this, _, _, cx| this.toggle_commit_whole_file(cx)),
            ),
            diff_tools::tool(
                "history-split",
                IconName::Columns2,
                split,
                tr("并排显示：旧版在左，新版在右"),
                cx,
                cx.listener(|this, _, _, cx| this.toggle_split(cx)),
            ),
        ]);
        tools
    }

    /// 改了哪些文件：点一下滚到它的改动，右键看它的历史、逐行追溯。树形还是平铺和本地修改、比较共用一个
    /// 设置；文件多的时候上面有过滤框。
    fn render_file_list(&self, look: Look, cx: &mut Context<Self>) -> AnyElement {
        let tree = self.app.read(cx).settings.file_tree;
        let filterable = self.history.files.len() > FILTER_FROM;
        let needle = match filterable {
            true => self.file_needle(cx),
            false => String::new(),
        };
        let shown: Vec<(&str, usize)> = (self.history.files.iter().enumerate())
            .filter(|(_, file)| file_tree::matches(&file.path, &needle))
            .map(|(ix, file)| (file.path.as_ref(), ix))
            .collect();
        let folded = &self.history.folded;
        let rows = file_tree::rows(&shown, tree, &|path| {
            needle.is_empty() && folded.contains(path)
        });
        let none = rows.is_empty();
        let files: Vec<AnyElement> = (rows.iter().enumerate())
            .filter_map(|(row_ix, row)| self.changed_file_row(row_ix, row, tree, look, cx))
            .collect();
        let (app, view) = (self.app.clone(), cx.entity().downgrade());
        v_flex()
            .flex_none()
            .pb(px(6.))
            .child(
                h_flex()
                    .px(px(14.))
                    .pb(px(4.))
                    .gap(px(6.))
                    .child(div().flex_1().when(filterable, |cell| {
                        cell.child(ui::filter_field(&self.history.file_filter, cx))
                    }))
                    .child(file_tree::mode_toggle(
                        "details-list-mode",
                        tree,
                        cx,
                        move |tree, _, cx| {
                            app.update(cx, |app, cx| {
                                app.update_settings(cx, |s| s.file_tree = tree)
                            });
                            view.update(cx, |_, cx| cx.notify()).ok();
                        },
                    )),
            )
            .child(
                v_flex()
                    .id("details-files")
                    .max_h(px(224.))
                    .overflow_y_scroll()
                    .px(px(8.))
                    .children(files)
                    .when(none, |list| {
                        list.child(
                            div()
                                .px(px(14.))
                                .py(px(4.))
                                .text_size(ui::text_px(12.5))
                                .text_color(look.muted)
                                .child(tr("没有匹配的文件")),
                        )
                    }),
            )
            .into_any_element()
    }

    fn file_needle(&self, cx: &App) -> String {
        let filter = self.history.file_filter.read(cx).value();
        filter.trim().to_lowercase()
    }

    fn changed_file_row(
        &self,
        row_ix: usize,
        row: &ListRow,
        tree: bool,
        look: Look,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (ix, depth) = match row {
            ListRow::File { index, depth } => (*index, *depth),
            ListRow::Dir {
                path,
                label,
                depth,
                files,
                open,
            } => {
                let key = path.clone();
                let cells = file_tree::dir_cells(
                    ("changed-dir-name", row_ix),
                    label,
                    path,
                    *files,
                    *open,
                    cx,
                );
                let row = small_row(("changed-dir", row_ix), *depth, false, look)
                    .children(cells)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.history.folded.remove(&key) {
                            this.history.folded.insert(key.clone());
                        }
                        cx.notify();
                    }));
                return Some(row.into_any_element());
            }
        };
        let file = self.history.files.get(ix)?;
        let image = self.history.image.as_ref().map(|(path, _)| path);
        let single = self.history.single.as_ref().map(|single| &single.file.path);
        let opened = image.or(single) == Some(&file.path);
        let menu = self.commit_file_menu(ix, cx);
        Some(
            small_row(("changed-file", row_ix), depth, opened, look)
                .aria_label(file.path.clone())
                .test_support()
                .on_click(cx.listener(move |this, _, _, cx| this.open_changed_file(ix, cx)))
                .when(tree, |row| {
                    row.child(div().flex_none().w(px(file_tree::FILE_LEAD)))
                })
                .child(file_tree::file_name(
                    ("changed-file-name", row_ix),
                    &file.path,
                    file.full_name(),
                    tree,
                    cx,
                ))
                .child(ui::plus_minus(file.additions, file.deletions, cx))
                .child(file_tree::kind_mark(file.letter, false, cx))
                .context_menu(menu)
                .into_any_element(),
        )
    }

    /// 这个提交时的全部文件：过滤框和清单；点开一个以后换成它那时的内容。
    fn render_all_files(&mut self, look: Look, cx: &mut Context<Self>) -> AnyElement {
        let tabs = self.commit_tabs(Vec::new(), cx);
        let body = match self.render_tree_preview(cx) {
            Some(preview) => preview,
            None => {
                let needle = self.file_needle(cx);
                let rows = self.render_commit_tree_rows(&needle, look, cx);
                v_flex()
                    .size_full()
                    .child(
                        div()
                            .flex_none()
                            .pl(px(20.))
                            .pr(px(14.))
                            .pb(px(6.))
                            .child(ui::filter_field(&self.history.file_filter, cx)),
                    )
                    .child(
                        v_flex()
                            .id("details-tree")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px(px(8.))
                            .pb(px(10.))
                            .children(rows),
                    )
                    .into_any_element()
            }
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .child(tabs)
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    /// 单看一个文件时的标题：返回、文件名、目录、增删几行、改动的种类，右边是工具。
    fn render_single_title(
        &self,
        look: Look,
        tools: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let path = match (&self.history.single, &self.history.image) {
            (Some(single), _) => &single.file.path,
            (None, Some((path, _))) => path,
            (None, None) => return div().into_any_element(),
        };
        let image = self.history.single.is_none();
        let at = (self.history.files.iter()).position(|file| file.path == *path);
        let Some(file) = at.map(|at| self.history.files[at].clone()).or_else(|| {
            let single = self.history.single.as_ref()?;
            Some(single.file.clone())
        }) else {
            return div().into_any_element();
        };
        // 比预览时写它的；比表格的、二进制的不写
        let counts = match &self.history.single {
            Some(single) if single.preview.read(cx).on(cx) => single.preview.read(cx).counts(),
            _ => (!file.binary).then_some((file.additions, file.deletions)),
        };
        let row = h_flex()
            .id("commit-file-title")
            .test_support()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .gap(px(8.))
            .child(
                file_tree::file_name("commit-file-name", &file.path, file.full_name(), false, cx)
                    .flex_initial()
                    .min_w(px(40.))
                    .text_size(ui::text_px(13.5))
                    .text_color(look.fg),
            )
            .children(counts.map(|(plus, minus)| ui::plus_minus(plus, minus, cx)))
            .child(file_tree::kind_mark(file.letter, false, cx));
        let row = match at {
            Some(ix) => row
                .context_menu(self.commit_file_menu(ix, cx))
                .into_any_element(),
            None => row.into_any_element(),
        };
        let back = diff_tools::tool(
            if image {
                "commit-image-back"
            } else {
                "commit-file-back"
            },
            IconName::ArrowLeft,
            false,
            tr("返回全部改动"),
            cx,
            cx.listener(|this, _, _, cx| {
                this.history.image = None;
                this.close_single(cx)
            }),
        );
        pane_bar()
            .child(
                h_flex()
                    .flex_1()
                    .min_w(px(200.))
                    .gap(px(6.))
                    .child(back)
                    .child(row),
            )
            .child(h_flex().flex_none().children(tools))
            .into_any_element()
    }

    /// 全部改动里每个文件头上那一行：右边是预览、图片（有的话）和「⋯」。
    fn commit_file_header(
        &self,
        width: f32,
        cx: &mut Context<Self>,
    ) -> impl Fn(&DiffFile, &mut Window, &mut App) -> AnyElement + 'static + use<> {
        let host = self.channel.as_ref().map(|channel| channel.machine());
        let view = cx.entity().downgrade();
        move |file, _, cx| {
            let path = file.path().clone();
            let old = file.original_path().filter(|old| **old != path);
            let image = image_diff::is_image(&path);
            let by = (host.as_deref())
                .filter(|_| !image)
                .and_then(|host| previewed(host, &path, old.map(|old| old.as_ref())));
            let label = match image {
                true => Some(tr("图片")),
                false => by.map(|by| preview_diff::names(&by)[0]),
            };
            let (opens, menus) = (view.clone(), view.clone());
            let (to_open, to_menu) = (path.clone(), path.clone());
            let open = label.map(|label| {
                let id = ElementId::Name(format!("commit-preview:{path}").into());
                ui::note_button(Button::new(id).ghost().flex_none(), label).on_click(
                    move |_, _, cx| {
                        cx.stop_propagation();
                        opens
                            .update(cx, |this, cx| {
                                let mut files = this.history.files.iter();
                                let Some(at) = files.position(|file| file.path == to_open) else {
                                    return;
                                };
                                match image {
                                    true => this.open_changed_file(at, cx),
                                    false => this.open_single(at, true, cx),
                                }
                            })
                            .ok();
                    },
                )
            });
            let more = Button::new(ElementId::Name(format!("commit-file-more:{path}").into()))
                .xsmall()
                .ghost()
                .flex_none()
                .icon(ui::icon(IconName::Ellipsis))
                .accessibility_label(tr("更多"))
                .dropdown_menu(move |menu, window, cx| {
                    let items = menus.update(cx, |this, cx| {
                        let mut files = this.history.files.iter();
                        let at = files.position(|file| file.path == to_menu)?;
                        Some(this.commit_file_menu(at, cx))
                    });
                    match items.ok().flatten() {
                        Some(items) => items(menu, window, cx),
                        None => menu,
                    }
                });
            diff_file_header(file, px(width), cx)
                .children(open)
                .child(more)
                .into_any_element()
        }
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
    look: Look,
) -> Stateful<Div> {
    div()
        .id(id)
        .w(px(TIME_WIDTH))
        .flex_none()
        .text_right()
        .whitespace_nowrap()
        .text_size(ui::text_px(12.5))
        .text_color(look.muted)
        .child(when(at, now))
        .tooltip(move |window, cx| ui::tip(format_time(at), window, cx))
}

fn short_id(id: &str) -> &str {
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

/// 去掉空行。
fn tight(text: &str) -> String {
    let lines: Vec<&str> = (text.lines())
        .filter(|line| !line.trim().is_empty())
        .collect();
    lines.join("\n")
}

fn ref_badges(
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
    use super::{Columns, badge_budget, badge_width, badges_that_fit, split_message};
    use crate::repo::history::{RefKind, RefLabel};

    #[test]
    fn 列表窄时少写几格() {
        let wide = Columns::new(1100., 3, true);
        assert!(wide.author && wide.sha && wide.lanes == 3);
        // 旁边有详情：哈希在那边
        let beside = Columns::new(636., 3, false);
        assert!(beside.author && !beside.sha);
        assert!(beside.subject > 300., "{beside:?}");
        // 最窄的一栏：不写作者，提交图让出地方
        let narrow = Columns::new(320., 12, false);
        assert!(!narrow.author && narrow.lanes < 6);
        assert!(narrow.subject > 90., "{narrow:?}");
    }

    #[test]
    fn 说明分成标题和正文() {
        let split = |text: &str| split_message(text);
        assert_eq!(split("改了一处\n"), ("改了一处".into(), String::new()));
        assert_eq!(
            split("标题\n接着的一行\n\n正文一\n\n  缩进\n"),
            ("标题 接着的一行".into(), "正文一\n\n  缩进".into())
        );
        assert_eq!(split(""), (String::new(), String::new()));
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
