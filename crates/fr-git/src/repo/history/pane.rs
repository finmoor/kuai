//! 选中的提交：一块圆角的面，三个标签——「提交」（说明、谁、能做的）、「改动」（左边清单、右边连着的
//! 改动）、「全部文件」。上面的提交列表和它怎么分高见 `layout::Pane`；做成什么样照
//! `docs/design/commit-files/规格.md`。找回提交共用。

use fr_ui::ui::Faces as _;
use gpui_kit::component::Disableable as _;

use super::follow::Heads;
use super::view::{BADGE_GAP, ref_badges, short_id};
use super::*;
use crate::repo::layout::{COMMIT_LIST_MIN, COMMIT_SPLIT_BELOW, DETAILS_MIN, Pane, details_share};
use crate::repo::recover::when;
use crate::repo::sidebar::SideItem;
use crate::repo::{Mode, SHEET_GAP, sheet};

/// 文件超过这么多个，按目录排时目录一开始都收着
const FOLD_FROM: usize = 100;
/// 清单一行多高
const FILE_ROW: f32 = 28.;
/// 收成一条时多高，和旁边那块隔多远
const STRIP: f32 = 40.;
const STRIP_GAP: f32 = 8.;

/// 改动的文件排成的行：文件、过滤、收放、排法变了才重排。
pub(super) struct FileRows {
    needle: String,
    tree: bool,
    rows: Rc<Vec<ListRow>>,
    /// 列着的那些目录的合计
    sums: Rc<HashMap<String, Sum>>,
}

/// 收成一条时写的。
struct Shown {
    title: String,
    author: String,
    time: i64,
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
    /// 列表上面那一行往下的部分：提交列表和选中的提交。
    pub(super) fn render_panes(&mut self, list: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let share = details_share(&self.app.read(cx).settings.layout);
        let list = div().size_full().overflow_hidden().child(list);
        let area = v_flex()
            .id("history-panes")
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .test_support()
            // 拖横条：鼠标到哪都按这一块的地方算
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<DragSplit>, window, cx| {
                    let was = this.history.pane;
                    this.drag_details(event, cx);
                    if was != this.history.pane {
                        this.focus_history_list(window, cx);
                    }
                }),
            );
        match self.history.pane {
            Pane::Half => area
                .child(
                    div()
                        .flex_grow(1. - share)
                        .flex_basis(px(0.))
                        .min_h(px(COMMIT_LIST_MIN))
                        .child(list),
                )
                .child(self.details_bar(cx))
                .child(
                    div()
                        .flex_grow(share)
                        .flex_basis(px(0.))
                        .min_h(px(DETAILS_MIN))
                        // 让开的放里面：外面的内边距会先占掉一截，再按比例分剩下的
                        .child(
                            div()
                                .size_full()
                                .px(px(SHEET_GAP))
                                .pb(px(SHEET_GAP))
                                .child(self.render_commit_pane(cx)),
                        ),
                )
                .into_any_element(),
            Pane::Max => area
                .px(px(SHEET_GAP))
                .pb(px(SHEET_GAP))
                .gap(px(STRIP_GAP))
                .child(self.render_commit_strip(cx))
                .child(div().flex_1().min_h_0().child(self.render_commit_pane(cx)))
                .into_any_element(),
            Pane::Min => {
                // 找回提交：它是怎么来的、能做的还要看得到
                let banner = (self.mode == Mode::Recover)
                    .then(|| self.render_recover_banner(cx))
                    .flatten();
                area.child(div().flex_1().min_h_0().child(list))
                    .child(
                        v_flex()
                            .flex_none()
                            .px(px(SHEET_GAP))
                            .pb(px(SHEET_GAP))
                            .pt(px(STRIP_GAP))
                            .gap(px(STRIP_GAP))
                            .children(
                                banner.map(|banner| sheet(cx).h_auto().pb(px(16.)).child(banner)),
                            )
                            .child(self.render_details_strip(cx)),
                    )
                    .into_any_element()
            }
        }
    }

    // ---- 分高 ----

    /// 换一种分法；回到列表看得到的时候，选中的那行露出来。
    pub(in crate::repo) fn set_details_pane(&mut self, pane: Pane, cx: &mut Context<Self>) {
        if self.history.pane != pane {
            self.history.pane = pane;
            self.reveal_selected_row();
        }
        cx.notify();
    }

    fn reveal_selected_row(&mut self) {
        let (scroll, row) = match self.mode == Mode::Recover {
            true => self.recover_row(),
            false => (&self.history.scroll, self.history.selected),
        };
        if let Some(row) = row {
            scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        }
    }

    /// 键盘焦点放到提交列表上；列表收成一条时放在那一条上，上下键照样换提交。
    fn focus_history_list(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.history_list_focus().focus(window, cx);
    }

    fn history_list_focus(&self) -> FocusHandle {
        match self.mode == Mode::Recover {
            true => self.recover_focus(),
            false => self.history.focus.clone(),
        }
    }

    /// 换到上一个、下一个提交。
    fn step_commit(&mut self, down: bool, cx: &mut Context<Self>) {
        if self.mode == Mode::Recover {
            return self.step_recover(if down { "down" } else { "up" }, cx);
        }
        if let Some(next) = self.next_commit(down) {
            (self.history.scroll).scroll_to_item(next, ScrollStrategy::Nearest);
            self.select_commit(next, cx);
            // 列表没在画：快到已取到的末尾时自己接着取
            self.want_history_rows(next + PAGE);
        }
    }

    fn next_commit(&self, down: bool) -> Option<usize> {
        let at = self.history.selected?;
        match down {
            true => Some(at + 1).filter(|next| *next < self.history.loaded_rows()),
            false => at.checked_sub(1),
        }
    }

    /// 收成一条时写哪个提交。
    fn shown_commit(&self) -> Option<Shown> {
        if self.mode != Mode::Recover
            && let Some(commit) = self.history.selected_commit()
        {
            return Some(Shown {
                title: commit.subject.to_string(),
                author: commit.author.to_string(),
                time: commit.time,
            });
        }
        let details = self.history.details.as_ref()?;
        Some(Shown {
            title: split_message(&details.message).0,
            author: details.author.clone(),
            time: details.author_time,
        })
    }

    /// 一条：整条能点，点了回到上下两半。
    fn strip(&self, id: &'static str, cx: &mut Context<Self>) -> Stateful<Div> {
        let hot = ui::tones(cx).sheet.blend(cx.theme().list_hover);
        h_flex()
            .id(id)
            .h(px(STRIP))
            .flex_none()
            .w_full()
            .pl(px(16.))
            .pr(px(8.))
            .gap(px(10.))
            .rounded(px(12.))
            .sheet_face(cx)
            .text_size(ui::text_px(13.5))
            .cursor_pointer()
            .hover(move |strip| strip.bg(hot))
            .on_click(cx.listener(|this, _, window, cx| {
                this.set_details_pane(Pane::Half, cx);
                this.focus_history_list(window, cx);
            }))
    }

    /// 详情占满时上面那一条：看着的是哪个提交，换上一个、下一个。
    fn render_commit_strip(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let now = chrono::Utc::now().timestamp();
        let small = |text: String| {
            div()
                .flex_none()
                .text_size(ui::text_px(12.5))
                .text_color(look.muted)
                .child(text)
        };
        let step = |id: &'static str, down: bool, cx: &mut Context<Self>| {
            let (icon, tip) = match down {
                false => (IconName::ArrowUp, tr("上一个提交")),
                true => (IconName::ArrowDown, tr("下一个提交")),
            };
            let can = match self.mode == Mode::Recover {
                true => self.can_step_recover(down),
                false => self.next_commit(down).is_some(),
            };
            ui::head_button(id, icon, false, cx)
                .aria_label(tip)
                .test_support()
                .tooltip(move |window, cx| ui::tip(tip, window, cx))
                .when(!can, |button| button.opacity(0.35).cursor_default())
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if can {
                        this.step_commit(down, cx);
                    }
                }))
        };
        let (up, down) = (step("strip-prev", false, cx), step("strip-next", true, cx));
        let shown = self.shown_commit();
        let strip = self
            .strip("commit-strip", cx)
            .track_focus(&self.history_list_focus())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                match this.mode == Mode::Recover {
                    true => this.recover_key(event, window, cx),
                    false => this.history_key(event, window, cx),
                }
            }));
        let strip = match shown {
            Some(shown) => strip
                .child(
                    div()
                        .flex_none()
                        .size(px(9.))
                        .rounded_full()
                        .border_2()
                        .border_color(ui::tones(cx).trunk),
                )
                .child(ui::clipped("commit-strip-title", shown.title).flex_shrink(1.))
                .child(small(shown.author))
                .child(small(when(shown.time, now))),
            None => strip.child(small(self.history.diff_info.to_string())),
        };
        strip
            .child(div().flex_1())
            .child(up)
            .child(down)
            .test_support()
            .into_any_element()
    }

    /// 详情收起时下面那一条：看着的是哪个提交，改了几个文件。
    fn render_details_strip(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let files = self.history.files.len();
        let multi = match self.mode == Mode::Recover {
            true => 0,
            false => self.picked_commits().len(),
        };
        let shown = self.shown_commit().filter(|_| multi < 2);
        let said = match (&shown, files) {
            (None, _) if multi > 1 => tf!("已选 {count} 个提交", count = multi),
            (None, _) | (_, 0) => self.history.diff_info.to_string(),
            (_, n) => tf!("改动 {n} 个文件", n),
        };
        let tip = tr("展开详情");
        self.strip("details-strip", cx)
            .children(
                shown.map(|shown| ui::clipped("details-strip-title", shown.title).flex_shrink(1.)),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(ui::text_px(12.5))
                    .text_color(look.muted)
                    .child(said),
            )
            .child(div().flex_1())
            .child(
                ui::head_button("details-open", IconName::PanelBottomOpen, false, cx)
                    .aria_label(tip)
                    .tooltip(move |window, cx| ui::tip(tip, window, cx))
                    .test_support(),
            )
            .test_support()
            .into_any_element()
    }

    /// 表头最右边的两个按钮：放大、收起。
    fn pane_buttons(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let zoomed = self.history.pane == Pane::Max;
        let (icon, tip) = match zoomed {
            true => (IconName::Minimize2, tr("恢复")),
            false => (IconName::Maximize2, tr("放大")),
        };
        let view = cx.entity().downgrade();
        let to = |pane: Pane| {
            let view = view.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                view.update(cx, |this, cx| {
                    this.set_details_pane(pane, cx);
                    this.focus_history_list(window, cx);
                })
                .ok();
            }
        };
        let zoom = to(if zoomed { Pane::Half } else { Pane::Max });
        let shut = to(Pane::Min);
        vec![
            diff_tools::tool("details-zoom", icon, zoomed, tip, cx, zoom),
            diff_tools::tool(
                "details-shut",
                IconName::PanelBottomClose,
                false,
                tr("收起详情"),
                cx,
                shut,
            ),
        ]
    }

    // ---- 面 ----

    fn render_commit_pane(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let recover = self.mode == Mode::Recover;
        if !recover && let Some(panel) = self.render_multi_commits(cx) {
            return sheet(cx)
                .child(self.commit_bar(false, Vec::new(), cx))
                .child(div().flex_1().min_h_0().child(panel))
                .child(fr_ui::lay::corners(cx))
                .into_any_element();
        }
        let banner = recover.then(|| self.render_recover_banner(cx)).flatten();
        // 选了提交（正在读、没读出来也算）才有标签
        let picked = self.history.reading.is_some();
        let said = |text: SharedString| {
            div()
                .flex_1()
                .min_h_0()
                .child(note(text, look.muted))
                .into_any_element()
        };
        let mut tools = Vec::new();
        let body = match (self.history.details.is_some(), self.history.tab) {
            (false, _) if recover && self.recover_gone() => div().flex_1().into_any_element(),
            (false, _) => said(self.history.diff_info.clone()),
            (true, Tab::Said) => self.render_said(look, cx),
            (true, Tab::All) => self.render_all_files(look, cx),
            (true, Tab::Changed) if !self.history.read_ok => said(self.history.diff_info.clone()),
            (true, Tab::Changed) if self.history.files.is_empty() => {
                said(tr("没有内容改动").into())
            }
            (true, Tab::Changed) => {
                let (body, own) = self.render_changed(look, cx);
                tools = own;
                body
            }
        };
        sheet(cx)
            .children(banner)
            .child(self.commit_bar(picked, tools, cx))
            .child(body)
            .child(fr_ui::lay::corners(cx))
            .into_any_element()
    }

    /// 表头：「提交｜改动 N｜全部文件」，加减多少行，右边是看改动的工具、放大和收起。放不下时工具换到
    /// 下一行。
    fn commit_bar(
        &self,
        picked: bool,
        tools: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tab = self.history.tab;
        let files = self.history.files.len();
        let (added, removed) = (self.history.files.iter()).fold((0, 0), |(a, r), file| {
            (a + file.additions, r + file.deletions)
        });
        let changed = match files {
            0 => tr("改动").to_string(),
            n => tf!("改动 {n}", n),
        };
        let seg = |id: &'static str, label: String, to: Tab, cx: &mut Context<Self>| {
            ui::seg(id, label, tab == to, cx)
                .test_support()
                .when(tab != to, |seg| {
                    seg.on_click(cx.listener(move |this, _, _, cx| this.set_details_tab(to, cx)))
                })
        };
        let tabs = picked.then(|| {
            ui::segs(cx)
                .child(seg("details-said", tr("提交").into(), Tab::Said, cx))
                .child(seg("details-files-changed", changed, Tab::Changed, cx))
                .child(seg(
                    "details-files-all",
                    tr("全部文件").into(),
                    Tab::All,
                    cx,
                ))
        });
        let line = (!tools.is_empty()).then(|| {
            div()
                .flex_none()
                .w(px(1.))
                .h(px(16.))
                .mx(px(5.))
                .bg(cx.theme().border)
        });
        pane_bar()
            .pl(px(12.))
            .children(tabs)
            .when(picked && files > 0, |bar| {
                bar.child(ui::plus_minus(added, removed, cx))
            })
            .child(div().flex_1())
            .child(
                h_flex()
                    .flex_none()
                    .children(tools)
                    .children(line)
                    .children(self.pane_buttons(cx)),
            )
            .into_any_element()
    }

    pub(in crate::repo) fn set_details_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.history.tab = tab;
        if tab == Tab::All {
            self.ensure_commit_tree(cx);
        }
        cx.notify();
    }

    /// 左边一栏、右边占剩下的，中间竖条能拖。
    fn commit_columns(
        &self,
        split: Split,
        left: AnyElement,
        right: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let sizes = self.sizes(cx);
        let width = match split {
            Split::CommitSaid => sizes.commit_said,
            _ => sizes.commit_files,
        };
        h_flex()
            .flex_1()
            .min_h_0()
            .items_stretch()
            .child(
                div()
                    .relative()
                    .flex_none()
                    .w(px(width))
                    .h_full()
                    .child(left)
                    .child(self.split_handle(split, cx)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .border_l_1()
                    .border_color(cx.theme().border)
                    .child(right),
            )
            .into_any_element()
    }

    /// 详情窄得放不下两栏。
    pub(in crate::repo) fn commit_narrow(&self, cx: &App) -> bool {
        self.sizes(cx).commit_pane < COMMIT_SPLIT_BELOW
    }

    // ---- 「提交」 ----

    /// 左边说明、谁、什么时候、能做的；右边改了哪些文件。
    fn render_said(&mut self, look: Look, cx: &mut Context<Self>) -> AnyElement {
        let page = self.render_said_page(look, cx);
        if self.commit_narrow(cx) {
            return div().flex_1().min_h_0().child(page).into_any_element();
        }
        let files = match self.history.files.is_empty() {
            true => note(
                match self.history.read_ok {
                    true => tr("没有内容改动").into(),
                    false => self.history.diff_info.clone(),
                },
                look.muted,
            ),
            false => self.render_file_list(look, cx),
        };
        self.commit_columns(Split::CommitSaid, page, files, cx)
    }

    fn render_said_page(&mut self, look: Look, cx: &mut Context<Self>) -> AnyElement {
        let Some(d) = self.history.details.as_ref() else {
            return div().into_any_element();
        };
        let (title, body) = split_message(&d.message);
        let at = LinkAt {
            machine: fr_ui::machines::machine_of(&self.entry).to_string(),
            cwd: self.entry.path.clone(),
            ..LinkAt::default()
        };
        (self.history.title).update(cx, |said, cx| said.set(&d.id, &title, at.clone(), cx));
        (self.history.said).update(cx, |said, cx| said.set(&d.id, &body, at, cx));
        // 找回提交：能做的写在上面那一段底下
        let (buttons, more) = match self.mode == Mode::Recover {
            true => (Vec::new(), None),
            false => self.commit_actions(cx),
        };
        let acts = !buttons.is_empty() || more.is_some();
        let facts = self.render_commit_facts(look, cx);
        v_flex()
            .id("commit-page")
            .size_full()
            .overflow_y_scroll()
            .px(px(20.))
            .pt(px(4.))
            .pb(px(18.))
            .child(
                div()
                    .flex_none()
                    .text_size(ui::text_px(16.))
                    .line_height(px(24.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.history.title.clone()),
            )
            .when(!body.is_empty(), |page| {
                page.child(
                    div()
                        .flex_none()
                        .pt(px(6.))
                        .text_size(ui::text_px(13.5))
                        .line_height(px(21.))
                        .text_color(look.muted)
                        .child(self.history.said.clone()),
                )
            })
            .children(facts)
            .when(acts, |page| {
                page.child(
                    h_flex()
                        .flex_none()
                        .pt(px(18.))
                        .flex_wrap()
                        .gap(px(6.))
                        .children(buttons)
                        .children(more),
                )
            })
            .into_any_element()
    }

    /// 谁、什么时候、哪个提交，它的父提交、引用：一行一样。
    fn render_commit_facts(&self, look: Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.history.details.as_ref()?;
        let who = |id: &'static str, text: String, email: &str| {
            let email = email.to_string();
            h_flex()
                .child(
                    div()
                        .id(id)
                        .child(text)
                        .tooltip(move |window, cx| ui::tip(email.clone(), window, cx)),
                )
                .into_any_element()
        };
        let copied = self.history.copied.as_deref() == Some(d.id.as_str());
        let id = d.id.clone();
        let code = |el: Stateful<Div>| {
            el.flex_none()
                .font_family(fr_ui::fonts::mono())
                .text_size(ui::text_px(12.5))
                .cursor_pointer()
                .hover(|s| s.text_color(look.act))
        };
        let sha = code(div().id("detail-sha"))
            .child(match copied {
                true => tr("已复制").to_string(),
                false => short_id(&d.id).to_string(),
            })
            .tooltip(|window, cx| ui::tip(tr("复制哈希"), window, cx))
            .on_click(cx.listener(move |this, _, _, cx| this.copy_sha(id.clone(), cx)));
        let parents: Vec<_> = (d.parents.iter().enumerate())
            .map(|(at, parent)| {
                let subject = (self.history.position(parent))
                    .and_then(|ix| self.history.commit_at(ix))
                    .map(|commit| commit.subject.to_string());
                let to = parent.clone();
                code(div().id(("detail-parent", at)))
                    .child(short_id(parent).to_string())
                    .when_some(subject, |id, subject| {
                        id.tooltip(move |window, cx| ui::tip(subject.clone(), window, cx))
                    })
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
        let mut rows = vec![(
            tr("作者"),
            who("detail-author", d.author.clone(), &d.author_email),
        )];
        let clocks = fr_ui::clock::of(&self.machine(), cx);
        if d.committer != d.author || d.committer_time != d.author_time {
            let time = clocks.beside(format_time(d.committer_time).to_string(), d.committer_time);
            let text = format!("{} · {time}", d.committer);
            rows.push((
                tr("提交者"),
                who("detail-committer", text, &d.committer_email),
            ));
        }
        rows.push((
            tr("时间"),
            div()
                .child(clocks.beside(format_time(d.author_time).to_string(), d.author_time))
                .into_any_element(),
        ));
        rows.push((tr("提交"), h_flex().child(sha).into_any_element()));
        if !parents.is_empty() {
            rows.push((
                tr("父提交"),
                h_flex()
                    .flex_wrap()
                    .gap_x(px(14.))
                    .children(parents)
                    .into_any_element(),
            ));
        }
        if !badges.is_empty() {
            rows.push((
                tr("引用"),
                h_flex()
                    .flex_wrap()
                    .gap(px(BADGE_GAP))
                    .children(badges)
                    .into_any_element(),
            ));
        }
        Some(fr_ui::lay::facts(rows, look).into_any_element())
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

    // ---- 「改动」 ----

    /// 左边清单、右边改动；放不下两栏时只画一样。连同表头上的工具一起给。
    fn render_changed(
        &mut self,
        look: Look,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Vec<AnyElement>) {
        let (right, mut tools) = self.render_changed_diff(look, cx);
        if !self.commit_narrow(cx) {
            let list = self.render_file_list(look, cx);
            let body = self.commit_columns(Split::CommitFiles, list, right, cx);
            return (body, tools);
        }
        let listing = self.history.list_files;
        tools.insert(
            0,
            diff_tools::tool(
                "details-files-list",
                IconName::ListTree,
                listing,
                tr("文件清单"),
                cx,
                cx.listener(|this, _, _, cx| {
                    this.history.list_files = !this.history.list_files;
                    cx.notify();
                }),
            ),
        );
        let body = match listing {
            true => self.render_file_list(look, cx),
            false => right,
        };
        let body = div().flex_1().min_h_0().child(body).into_any_element();
        (body, tools)
    }

    /// 右边：全部改动连着往下滚，或者单看的那个文件；上面是搜索条、各种要说明的。
    fn render_changed_diff(
        &mut self,
        look: Look,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Vec<AnyElement>) {
        let width = self.commit_diff_width(cx);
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
        // 选中的是补丁太大、没给内容的文件
        let cut = !alone
            && image.is_none()
            && (self.history.follow.at)
                .and_then(|at| self.history.files.get(at))
                .is_some_and(|file| file.omitted);
        let mode = if split {
            DiffMode::Split
        } else {
            DiffMode::Unified
        };
        let diff_state = self.history_diff_state();
        if diff_state.read(cx).mode() != mode {
            // 组件库换了排法保住的是第一行代码：原来停在文件头上的，滚回文件头
            let head = self.history.follow.at_head();
            diff_state.update(cx, |state, cx| state.set_mode(mode, cx));
            if let Some(file) = head.and_then(|at| self.history.files.get(at)) {
                let path = file.path.clone();
                self.return_to_file(Some(&path), cx);
            }
        }
        let plain = viewed.is_none() && image.is_none() && !cut;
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
            (None, None) => self.commit_diff_tools(split_wanted, cx),
        };
        let title = (alone || image.is_some()).then(|| self.render_single_title(look, cx));
        // 去掉文件标题左边的折叠按钮、两边的内边距和滚动条的位置
        let heads = Heads::default();
        let header = self.commit_file_header((width - 60.).max(160.), &heads, cx);
        let body = match (viewed, image) {
            (Some(view), _) => div().size_full().child(view).into_any_element(),
            (None, Some(view)) => div().size_full().child(view).into_any_element(),
            (None, None) if gone => note(tr("忽略空白后无差异"), look.muted),
            (None, None) if cut => note(diff_tools::too_large(), look.muted),
            (None, None) => {
                let diff = diff_tools::plain_diff(&diff_state)
                    // 并排时两侧各占一半、长行折行
                    .soft_wrap(split)
                    .decorations(self.search_decorations(Where::History, cx))
                    .header_visible(!alone)
                    .render_header(header);
                let diff = match alone {
                    true => div().size_full().relative().child(diff),
                    false => {
                        let diff = diff.on_line_hover(self.follow_hover(cx));
                        self.follow_diff(heads, diff, cx)
                    }
                };
                diff.child(self.width_guard(diff_tools::DiffAt::History))
                    // 按住 Ctrl 滚滚轮调代码字号
                    .child(fr_ui::zoom::wheel_zoom(self.app.clone()))
                    .into_any_element()
            }
        };
        let body = v_flex()
            .size_full()
            .children(title)
            .children(sides)
            .children(search_bar)
            .children(read_strip)
            .children(narrow_strip)
            .children(ws_strip)
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element();
        (body, tools)
    }

    fn commit_diff_tools(&self, split: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        vec![
            diff_tools::tool(
                "diff-prev-change",
                IconName::ArrowUp,
                false,
                tr("上一处改动"),
                cx,
                cx.listener(|this, _, _, cx| this.step_change(false, cx)),
            ),
            diff_tools::tool(
                "diff-next-change",
                IconName::ArrowDown,
                false,
                tr("下一处改动"),
                cx,
                cx.listener(|this, _, _, cx| this.step_change(true, cx)),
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
        ]
    }

    /// 改了哪些文件（「提交」「改动」共用）：上面过滤框和排法，点一下滚到它的改动，右键看它的历史、
    /// 逐行追溯。按目录还是平铺和本地修改、比较共用一个设置。
    fn render_file_list(&mut self, look: Look, cx: &mut Context<Self>) -> AnyElement {
        let tree = self.app.read(cx).settings.file_tree;
        let (app, view) = (self.app.clone(), cx.entity().downgrade());
        let head = h_flex()
            .flex_none()
            .pl(px(12.))
            .pr(px(10.))
            .pb(px(6.))
            .gap(px(6.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(ui::filter_field(&self.history.file_filter, cx)),
            )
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
            ));
        let (rows, sums) = self.file_rows(cx);
        let list = match rows.is_empty() {
            true => div()
                .px(px(20.))
                .py(px(4.))
                .text_size(ui::text_px(12.5))
                .text_color(look.muted)
                .child(tr("没有匹配的文件"))
                .into_any_element(),
            false => uniform_list(
                "details-files",
                rows.len(),
                cx.processor(move |this, range: Range<usize>, _window, cx| {
                    range
                        .filter_map(|ix| {
                            this.changed_file_row(ix, rows.get(ix)?, tree, &sums, look, cx)
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.history.files_scroll)
            .size_full()
            .pb(px(8.))
            .into_any_element(),
        };
        v_flex()
            .size_full()
            .child(head)
            .child(div().flex_1().min_h_0().child(list))
            .into_any_element()
    }

    /// 清单里的行和目录的合计：没变就用排好的。
    fn file_rows(&mut self, cx: &App) -> (Rc<Vec<ListRow>>, Rc<HashMap<String, Sum>>) {
        let tree = self.app.read(cx).settings.file_tree;
        let needle = self.file_needle(cx);
        if let Some(done) = &self.history.file_rows
            && done.needle == needle
            && done.tree == tree
        {
            return (done.rows.clone(), done.sums.clone());
        }
        let files = &self.history.files;
        let shown: Vec<(&str, usize)> = (files.iter().enumerate())
            .filter(|(_, file)| file_tree::matches(&file.path, &needle))
            .map(|(ix, file)| (file.path.as_ref(), ix))
            .collect();
        // 文件多时目录先都收着：`folded` 记的是点过、和一开始不一样的
        let (many, turned) = (files.len() > FOLD_FROM, &self.history.folded);
        let rows = file_tree::rows(&shown, tree, &|path| {
            needle.is_empty() && many != turned.contains(path)
        });
        let sums = match tree {
            true => {
                let all = file_tree::sums(shown.iter().map(|(path, ix)| {
                    let file = &files[*ix];
                    let kind = file.letter.chars().next().unwrap_or('M');
                    (*path, file.additions, file.deletions, kind)
                }));
                let dirs = rows.iter().filter_map(|row| match row {
                    ListRow::Dir { path, .. } => Some((path.clone(), *all.get(path.as_str())?)),
                    ListRow::File { .. } => None,
                });
                dirs.collect()
            }
            false => HashMap::new(),
        };
        let done = FileRows {
            needle,
            tree,
            rows: Rc::new(rows),
            sums: Rc::new(sums),
        };
        let out = (done.rows.clone(), done.sums.clone());
        self.history.file_rows = Some(done);
        out
    }

    /// 选中的那个文件（或收着的、有它在里面的目录）在清单里露出来。
    pub(super) fn reveal_followed(&self) {
        let (Some(at), Some(list)) = (self.history.follow.at, &self.history.file_rows) else {
            return;
        };
        if let Some(row) = (list.rows.iter()).position(|row| self.followed(row, at)) {
            (self.history.files_scroll).scroll_to_item(row, ScrollStrategy::Nearest);
        }
    }

    /// 清单里这一行说的是不是第 `at` 个文件。
    fn followed(&self, row: &ListRow, at: usize) -> bool {
        match row {
            ListRow::File { index, .. } => *index == at,
            ListRow::Dir { open: true, .. } => false,
            ListRow::Dir { path, .. } => {
                (self.history.files.get(at)).is_some_and(|file| file_tree::within(&file.path, path))
            }
        }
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
        sums: &HashMap<String, Sum>,
        look: Look,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // 「提交」里的清单只是用来点的，没有看着哪个
        let on = self.history.tab == Tab::Changed
            && (self.history.follow.at).is_some_and(|at| self.followed(row, at));
        let cell = |row: AnyElement| {
            div()
                .w_full()
                .h(px(FILE_ROW))
                .px(px(6.))
                .child(row)
                .into_any_element()
        };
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
                let sum = sums.get(path).copied().unwrap_or_default();
                let count = match sum.kind {
                    Some('D') => tf!("{n} 个文件，全部删除", n = files),
                    Some('A') => tf!("{n} 个文件，全部新增", n = files),
                    _ => tf!("{n} 个文件", n = files),
                };
                let row = small_row(("changed-dir", row_ix), *depth, on, look)
                    .w_full()
                    .aria_label(path.clone())
                    .aria_selected(on)
                    .test_support()
                    .children(file_tree::dir_name(
                        ("changed-dir-name", row_ix),
                        label,
                        path,
                        *open,
                        0.,
                        cx,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(20.))
                            .truncate()
                            .text_size(ui::text_px(12.))
                            .text_color(look.dim)
                            .child(count),
                    )
                    .child(ui::plus_minus(sum.added, sum.removed, cx))
                    .child(file_tree::kind_mark(
                        sum.kind.map(String::from).unwrap_or_default(),
                        false,
                        cx,
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.history.folded.remove(&key) {
                            this.history.folded.insert(key.clone());
                        }
                        this.history.file_rows = None;
                        cx.notify();
                    }));
                return Some(cell(row.into_any_element()));
            }
        };
        let file = self.history.files.get(ix)?;
        let menu = self.commit_file_menu(ix, cx);
        let row = small_row(("changed-file", row_ix), depth, on, look)
            .w_full()
            .aria_label(file.path.clone())
            .aria_selected(on)
            .test_support()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.history.list_files = false;
                this.open_changed_file(ix, cx)
            }))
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
            .context_menu(menu);
        Some(cell(row.into_any_element()))
    }

    // ---- 「全部文件」 ----

    /// 左边那个提交时的全部文件，右边点开的那个的内容；放不下两栏时点开以后换成内容。
    fn render_all_files(&mut self, look: Look, cx: &mut Context<Self>) -> AnyElement {
        let narrow = self.commit_narrow(cx);
        let preview = self.render_tree_preview(narrow, cx);
        if narrow && let Some(preview) = preview {
            return div().flex_1().min_h_0().child(preview).into_any_element();
        }
        let needle = self.file_needle(cx);
        let rows = self.render_commit_tree(&needle, look, cx);
        let list = v_flex()
            .size_full()
            .child(
                div()
                    .flex_none()
                    .pl(px(12.))
                    .pr(px(10.))
                    .pb(px(6.))
                    .child(ui::filter_field(&self.history.file_filter, cx)),
            )
            .child(div().flex_1().min_h_0().child(rows))
            .into_any_element();
        if narrow {
            return div().flex_1().min_h_0().child(list).into_any_element();
        }
        let preview = preview.unwrap_or_else(|| note(tr("选择文件以查看内容"), look.muted));
        self.commit_columns(Split::CommitFiles, list, preview, cx)
    }

    /// 单看一个文件时的标题：返回、文件名、目录、增删几行、改动的种类。
    fn render_single_title(&self, look: Look, cx: &mut Context<Self>) -> AnyElement {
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
            cx.listener(|this, _, _, cx| this.close_single(cx)),
        );
        h_flex()
            .flex_none()
            .h(px(36.))
            .pl(px(8.))
            .pr(px(14.))
            .gap(px(6.))
            .child(back)
            .child(row)
            .into_any_element()
    }

    /// 全部改动里每个文件头上那一行：右边是预览、图片（有的话）和「⋯」。
    fn commit_file_header(
        &self,
        width: f32,
        heads: &Heads,
        cx: &mut Context<Self>,
    ) -> impl Fn(&DiffFile, &mut Window, &mut App) -> AnyElement + 'static + use<> {
        let host = self.channel.as_ref().map(|channel| channel.machine());
        let view = cx.entity().downgrade();
        let mark = self.follow_mark(heads);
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
                .relative()
                .children(mark(&path))
                .children(open)
                .child(more)
                .into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::split_message;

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
}
