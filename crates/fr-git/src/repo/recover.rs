//! 找回提交（原型见 `docs/design/reliability/` 的方向 A）：侧栏「工作树」下面
//! 一项，右边按时间列出 HEAD 和各本地分支移动过的每一步（reflog）：提交、修改提交、重置、变基、
//! 切换、拉取，和在 Kuai 里删掉的分支。不在任何分支上的标出来；选中一条，上面一条横幅说清它是
//! 怎么来的，「从这里新建分支…」把它留住（不动当前分支），下面是那个提交的详情和改动（和提交历史
//! 共用一块，见 [`super::history`]）。
//!
//! - 数据：`git log -g HEAD --branches`。HEAD 和某个分支上同一时刻、同一提交、同一句话的两条合成
//!   一条：分支那条说明动的是哪个分支、动之前在哪。变基中间的每一步（start、pick）在分支上的不列。
//! - 来自哪：Kuai 自己执行的命令记在活动记录里（[`super::activity`]），时间对得上的算 Kuai，其余算
//!   终端；活动记录开始之前的不知道，空着。
//! - 删掉的分支：git 删分支会连它的 reflog 一起删，所以 Kuai 删分支时把它指向哪记在这个仓库的
//!   `RepoMemo` 里（只留 30 天）。终端里删的分支没有名字，只能在零散的提交或 HEAD 的记录里找。
//! - 零散的提交：`git fsck` 找出没有任何记录指向的提交（丢弃的贮藏、没检出过就删掉的分支）。
//!   大仓库要跑一会，点了才找。
//! - 主机上的仓库照样经通道在主机上跑这些 git 命令，不用新协议。

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use fr_core::i18n::tr;
use fr_core::tf;
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::sidebar::SideItem;
use super::{Mode, RepoView};
use fr_core::recover::{
    MARK, Op, Source, Step, deleted_step, merge, short, shown, source, to_loose_steps,
};

/// 这一步用什么颜色。
fn op_color(op: Op, cx: &App) -> Hsla {
    let theme = cx.theme();
    match op {
        Op::Commit | Op::NewBranch => theme.success,
        Op::Amend | Op::Rebase | Op::CherryPick | Op::Revert | Op::Loose | Op::Stash => {
            theme.warning
        }
        Op::Reset | Op::Deleted => theme.danger,
        Op::Merge | Op::Pull | Op::Fetch => theme.blue,
        Op::Checkout | Op::Rename | Op::Other => theme.muted_foreground,
    }
}

/// 最多读多少条 reflog（git 默认留 90 天，一般远到不了）
const MAX_ENTRIES: usize = 2000;
const ROW_HEIGHT: f32 = 28.;
const TIME_WIDTH: f32 = 92.;
const OP_WIDTH: f32 = 80.;
const FROM_WIDTH: f32 = 52.;
const SHA_WIDTH: f32 = 70.;
/// 读的状态。
enum Load {
    Idle,
    Loading,
    Ready(Vec<Step>),
    Failed(SharedString),
}

/// 列表里的一行。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Line {
    /// `steps` 里的
    Step(usize),
    /// 「零散的提交」那一组的标题
    LooseHeader,
    /// `loose` 里的
    Loose(usize),
}

pub(super) struct Recover {
    load: Load,
    task: Option<Task<()>>,
    /// 零散的提交：点了「查找零散的提交」才读
    loose: Load,
    loose_task: Option<Task<()>>,
    /// 只看不在分支上的
    only_off: bool,
    search: Entity<InputState>,
    /// 搜索的字（小写）
    needle: String,
    /// 现在列出的行
    lines: Vec<Line>,
    selected: Option<Line>,
    /// 选中的是哪一步（提交、时间、操作）：重读以后下标会变，按它找回原来那一步
    picked: Option<(String, i64, Op)>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
}

impl Recover {
    pub(super) fn new(window: &mut Window, cx: &mut Context<RepoView>) -> (Self, Subscription) {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜索说明、哈希、分支…")));
        let subscription = cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.recover.needle = this.recover.search.read(cx).value().trim().to_lowercase();
                this.refilter_recover(cx);
            }
        });
        let recover = Self {
            load: Load::Idle,
            task: None,
            loose: Load::Idle,
            loose_task: None,
            only_off: false,
            search,
            needle: String::new(),
            lines: Vec::new(),
            selected: None,
            picked: None,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
        };
        (recover, subscription)
    }

    fn steps(&self) -> &[Step] {
        match &self.load {
            Load::Ready(steps) => steps,
            _ => &[],
        }
    }

    fn loose_steps(&self) -> &[Step] {
        match &self.loose {
            Load::Ready(steps) => steps,
            _ => &[],
        }
    }

    fn step(&self, line: Line) -> Option<&Step> {
        match line {
            Line::Step(ix) => self.steps().get(ix),
            Line::Loose(ix) => self.loose_steps().get(ix),
            Line::LooseHeader => None,
        }
    }

    fn key(&self, line: Option<Line>) -> Option<(String, i64, Op)> {
        let step = self.step(line?)?;
        Some((step.id.clone(), step.at, step.op))
    }

    fn off_count(&self) -> usize {
        let steps = self.steps().iter().chain(self.loose_steps());
        steps.filter(|step| step.off && !step.gone).count()
    }
}

impl RepoView {
    /// 换了界面语言：搜索框里的提示文字是建的时候定的，要重新设一遍。
    pub(super) fn retranslate_recover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.recover.search.update(cx, |state, cx| {
            state.set_placeholder(tr("搜索说明、哈希、分支…"), window, cx)
        });
    }

    /// 侧栏点了「找回提交」。
    pub(super) fn show_recover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_file_views(window, cx);
        self.sidebar.selected = SideItem::Recover;
        self.mode = Mode::Recover;
        self.recover.focus.focus(window, cx);
        // 下面的详情区刚才可能显示着提交历史里选的提交
        self.show_recover_details(cx);
        self.load_recover(cx);
        cx.notify();
    }

    /// 分支、HEAD 变了（提交、重置、在终端里做了什么）：正看着这一页就重读。
    pub(super) fn recover_refs_changed(&mut self, cx: &mut Context<Self>) {
        if self.mode == Mode::Recover {
            self.load_recover(cx);
        }
    }

    /// 读 reflog、Kuai 删掉的分支，算出哪些不在分支上。旧的列表先留着，读完再换。
    pub(super) fn load_recover(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.channel.clone() else {
            return;
        };
        // 还没有提交的仓库：没有记录
        if self
            .status
            .as_ref()
            .is_some_and(|status| status.head.is_none())
        {
            self.recover.load = Load::Ready(Vec::new());
            self.refilter_recover(cx);
            return;
        }
        if matches!(self.recover.load, Load::Idle | Load::Failed(_)) {
            self.recover.load = Load::Loading;
        }
        let repo = self.entry.path.clone();
        let now = chrono::Utc::now().timestamp();
        let deleted: Vec<Step> = self
            .app
            .read(cx)
            .settings
            .memo(&self.entry)
            .map(|memo| {
                memo.deleted_branches
                    .iter()
                    .filter(|branch| now - branch.at < fr_ui::settings::RepoMemo::KEEP_DELETED)
                    .map(|branch| deleted_step(&branch.name, &branch.id, branch.at))
                    .collect()
            })
            .unwrap_or_default();
        let (since, spans) = self.activity.spans();
        let log = channel.repo_reflog(&repo, MAX_ENTRIES);
        self.recover.task = Some(cx.spawn(async move |this, cx| {
            let entries = match log.await {
                Ok(entries) => entries,
                Err(err) => {
                    let text = err.to_string();
                    this.update(cx, |this, cx| {
                        this.recover.load = Load::Failed(text.into());
                        this.refilter_recover(cx);
                    })
                    .ok();
                    return;
                }
            };
            let mut steps = merge(entries);
            steps.extend(deleted);
            steps.sort_by_key(|step| std::cmp::Reverse(step.at));
            // 删掉的分支指着的提交：读出说明；读不到的已经被清理了
            let deleted_ids: Vec<String> = steps
                .iter()
                .filter(|step| step.op == Op::Deleted)
                .map(|step| step.id.clone())
                .collect();
            let mut missing = HashSet::new();
            let mut subjects = HashMap::new();
            if !deleted_ids.is_empty() {
                let check = channel.repo_commits(&fr_core::repo::CommitAsk {
                    repo: repo.clone(),
                    ids: deleted_ids.clone(),
                    skip_missing: true,
                });
                if let Ok(found) = check.await {
                    subjects = (found.into_iter())
                        .map(|commit| {
                            let subject = commit.message.lines().next().unwrap_or_default();
                            (commit.id, subject.to_string())
                        })
                        .collect();
                    missing = deleted_ids
                        .into_iter()
                        .filter(|id| !subjects.contains_key(id))
                        .collect();
                }
            }
            // 哪些不在任何分支、远程分支、标签上：要找回的那个提交和动之前的位置一起问
            let mut ids: Vec<&str> = Vec::new();
            for step in &steps {
                if !missing.contains(&step.id) {
                    ids.push(&step.id);
                }
                if let Some((old, _)) = &step.old {
                    ids.push(old);
                }
            }
            ids.sort_unstable();
            ids.dedup();
            let ids: Vec<String> = ids.into_iter().map(str::to_string).collect();
            let off: HashSet<String> = match channel.repo_unreachable(&repo, ids).await {
                Ok(off) => off.into_iter().collect(),
                Err(err) => {
                    let text = err.to_string();
                    this.update(cx, |this, cx| {
                        this.recover.load = Load::Failed(text.into());
                        this.refilter_recover(cx);
                    })
                    .ok();
                    return;
                }
            };
            for step in &mut steps {
                step.gone = step.op == Op::Deleted && missing.contains(&step.id);
                if step.op == Op::Deleted
                    && let Some(subject) = subjects.get(&step.id)
                {
                    step.subject = subject.clone();
                }
                step.off = off.contains(step.target());
                step.from = source(step, since, &spans);
            }
            steps.retain(shown);
            this.update(cx, |this, cx| {
                this.recover.load = Load::Ready(steps);
                this.refilter_recover(cx);
            })
            .ok();
        }));
    }

    /// 找零散的提交：`git fsck` 列出没有任何记录指向的提交，再读它们的说明。
    fn find_loose(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.channel.clone() else {
            return;
        };
        let repo = self.entry.path.clone();
        self.recover.loose = Load::Loading;
        let dangling = channel.repo_dangling(&repo);
        self.recover.loose_task = Some(cx.spawn(async move |this, cx| {
            let result = dangling.await.map(to_loose_steps);
            this.update(cx, |this, cx| {
                this.recover.loose = match result {
                    Ok(steps) => Load::Ready(steps),
                    Err(err) => Load::Failed(err.to_string().into()),
                };
                this.refilter_recover(cx);
            })
            .ok();
        }));
        cx.notify();
    }

    /// 按开关、搜索重排列出的行；选中的那条还在就留着，不在了选第一条。
    pub(super) fn refilter_recover(&mut self, cx: &mut Context<Self>) {
        let recover = &mut self.recover;
        let keep = |step: &Step| {
            (!recover.only_off || (step.off && !step.gone)) && step.matches(&recover.needle)
        };
        let mut lines: Vec<Line> = recover
            .steps()
            .iter()
            .enumerate()
            .filter(|(_, step)| keep(step))
            .map(|(ix, _)| Line::Step(ix))
            .collect();
        let loose: Vec<Line> = recover
            .loose_steps()
            .iter()
            .enumerate()
            .filter(|(_, step)| keep(step))
            .map(|(ix, _)| Line::Loose(ix))
            .collect();
        if !loose.is_empty() {
            lines.push(Line::LooseHeader);
            lines.extend(loose);
        }
        recover.lines = lines;
        let had_pick = recover.picked.is_some();
        let again = recover.picked.as_ref().and_then(|(id, at, op)| {
            recover.lines.iter().copied().find(|line| {
                recover
                    .step(*line)
                    .is_some_and(|step| step.id == *id && step.at == *at && step.op == *op)
            })
        });
        let first = recover
            .lines
            .iter()
            .copied()
            .find(|line| *line != Line::LooseHeader);
        let selected = again.or(first);
        // 选中的还是原来那一步（只是下标变了）就不重读下面的详情
        let changed = again.is_none() || !had_pick;
        recover.selected = selected;
        recover.picked = recover.key(selected);
        if changed && self.mode == Mode::Recover {
            self.show_recover_details(cx);
        }
        cx.notify();
    }

    /// 下面的详情区显示选中的那条要找回的提交。
    fn show_recover_details(&mut self, cx: &mut Context<Self>) {
        let target = self
            .recover
            .selected
            .and_then(|line| self.recover.step(line))
            .filter(|step| !step.gone)
            .map(|step| step.target().to_string());
        match target {
            Some(id) => self.show_object(id, cx),
            None => self.clear_commit_selection(cx),
        }
    }

    fn select_recover(&mut self, line: Line, cx: &mut Context<Self>) {
        if line == Line::LooseHeader || self.recover.selected == Some(line) {
            return;
        }
        self.recover.selected = Some(line);
        self.recover.picked = self.recover.key(Some(line));
        self.show_recover_details(cx);
        cx.notify();
    }

    fn recover_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let lines = &self.recover.lines;
        if lines.is_empty() {
            return;
        }
        let at = self
            .recover
            .selected
            .and_then(|line| lines.iter().position(|l| *l == line));
        let last = lines.len() - 1;
        let mut next = match event.keystroke.key.as_str() {
            "down" => at.map_or(0, |at| (at + 1).min(last)),
            "up" => at.map_or(0, |at| at.saturating_sub(1)),
            "home" => 0,
            "end" => last,
            _ => return,
        };
        // 跳过组标题
        if lines[next] == Line::LooseHeader {
            next = match event.keystroke.key.as_str() {
                "up" => next.saturating_sub(1),
                _ => (next + 1).min(last),
            };
        }
        cx.stop_propagation();
        self.recover
            .scroll
            .scroll_to_item(next, ScrollStrategy::Nearest);
        self.select_recover(lines[next], cx);
    }

    /// 在要找回的提交上新建分支：名字默认取原来的分支名或 `<分支>-before-reset` 这样的，
    /// 「创建后切换」默认不勾，当前分支不动。
    fn recover_branch(&mut self, line: Line, window: &mut Window, cx: &mut Context<Self>) {
        let Some(step) = self.recover.step(line) else {
            return;
        };
        let start = (step.target().to_string(), step.target_subject().to_string());
        let name = self.free_branch_name(&step.default_name());
        self.new_branch_at(Some(start), name, false, window, cx);
    }

    /// `base` 没被占用就用它，占用了在后面加 `-2`、`-3`……
    fn free_branch_name(&self, base: &str) -> String {
        let taken = |name: &str| self.refs.branches.iter().any(|b| b.name == name);
        if !taken(base) {
            return base.to_string();
        }
        (2..)
            .map(|n| format!("{base}-{n}"))
            .find(|name| !taken(name))
            .unwrap_or_default()
    }

    /// Kuai 刚删掉了这些分支（名字、删除时指向的提交）：记下来，「找回提交」里能按原名恢复。
    pub(super) fn remember_deleted(
        &mut self,
        branches: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        if branches.is_empty() {
            return;
        }
        let entry = self.entry.clone();
        let now = chrono::Utc::now().timestamp();
        self.app.update(cx, |app, cx| {
            app.edit_memo(&entry, cx, |memo| {
                for (name, id) in &branches {
                    memo.remember_deleted(name, id, now);
                }
            })
        });
    }

    /// 「找回提交」这一页的上半部分（下半部分的详情和改动是提交历史的，见 `render_history`）。
    pub(super) fn render_recover(&mut self, collapsed: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (border, muted, danger) = (theme.border, theme.muted_foreground, theme.danger);
        let off_count = self.recover.off_count();
        let only_off = self.recover.only_off;
        let toolbar = h_flex()
            .h(px(40.))
            .flex_none()
            .px(px(12.))
            .gap_2()
            .border_b_1()
            .border_color(border)
            .child(
                div()
                    .flex_none()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("找回提交")),
            )
            .child(
                ui::clipped(
                    "recover-intro",
                    tr("HEAD 和分支的变动记录（reflog），含终端操作"),
                )
                .flex_1()
                .text_xs()
                .text_color(muted),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(2.))
                    .child(
                        Button::new("recover-all")
                            .xsmall()
                            .ghost()
                            .selected(!only_off)
                            .label(tr("全部"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.recover.only_off = false;
                                this.refilter_recover(cx);
                            })),
                    )
                    .child(
                        Button::new("recover-off")
                            .xsmall()
                            .ghost()
                            .selected(only_off)
                            .label(tf!("不在分支上的 {n}", n = off_count))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.recover.only_off = true;
                                this.refilter_recover(cx);
                            })),
                    ),
            )
            .child(
                div().w(px(240.)).flex_shrink(1.).min_w(px(120.)).child(
                    Input::new(&self.recover.search)
                        .small()
                        .cleanable(true)
                        .prefix(ui::icon(IconName::Search).text_color(muted)),
                ),
            );
        let header = h_flex()
            .h(px(24.))
            .flex_none()
            .px(px(12.))
            .gap_2()
            .border_b_1()
            .border_color(border)
            .text_size(fr_ui::ui::text_px(11.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(muted)
            .child(div().w(px(TIME_WIDTH)).flex_none().child(tr("时间")))
            .child(div().w(px(OP_WIDTH)).flex_none().child(tr("操作")))
            .child(div().flex_1().child(tr("内容")))
            .child(div().w(px(FROM_WIDTH)).flex_none().child(tr("来自")))
            .child(div().w(px(SHA_WIDTH)).flex_none().child(tr("提交")));
        let empty = |text: SharedString, color: Hsla| {
            div()
                .flex_1()
                .p_4()
                .text_sm()
                .text_color(color)
                .child(text)
                .into_any_element()
        };
        let list = match &self.recover.load {
            Load::Idle | Load::Loading => empty(tr("正在读取记录…").into(), muted),
            Load::Failed(err) => empty(err.clone(), danger),
            Load::Ready(_) if self.recover.lines.is_empty() => {
                let text = match self.recover.needle.is_empty() && !only_off {
                    true => tr("暂无记录"),
                    false => tr("没有匹配的记录"),
                };
                empty(text.into(), muted)
            }
            Load::Ready(_) => uniform_list(
                "recover-steps",
                self.recover.lines.len(),
                cx.processor(|this, range: Range<usize>, _window, cx| {
                    this.render_recover_rows(range, cx)
                }),
            )
            .track_scroll(&self.recover.scroll)
            .size_full()
            .into_any_element(),
        };
        let banner = self.render_recover_banner(cx);
        let steps = self.recover.steps().len();
        let status: SharedString = match &self.recover.load {
            Load::Ready(_) => tf!(
                "{n} 条记录 · {off} 条不在分支上",
                n = steps + self.recover.loose_steps().len(),
                off = off_count
            )
            .into(),
            _ => "".into(),
        };
        let loose_button = match &self.recover.loose {
            Load::Idle | Load::Failed(_) => Some(
                Button::new("recover-find-loose")
                    .xsmall()
                    .ghost()
                    .icon(ui::icon(IconName::Search))
                    .label(tr("查找零散的提交"))
                    .tooltip(tr("查找无引用的提交，大型仓库耗时较长"))
                    .on_click(cx.listener(|this, _, _, cx| this.find_loose(cx))),
            ),
            _ => None,
        };
        let loose_note: Option<(SharedString, Hsla)> = match &self.recover.loose {
            Load::Loading => Some((tr("正在查找零散的提交…").into(), muted)),
            Load::Ready(steps) if steps.is_empty() => Some((tr("没有零散的提交").into(), muted)),
            Load::Failed(err) => Some((err.clone(), danger)),
            _ => None,
        };
        let status_bar = h_flex()
            .h(px(26.))
            .flex_none()
            .px_3()
            .gap_2()
            .border_t_1()
            .border_color(border)
            .text_xs()
            .text_color(muted)
            .child(ui::clipped("recover-status", status).flex_1())
            .children(loose_note.map(|(text, color)| {
                ui::clipped("recover-loose-note", text)
                    .flex_shrink(1.)
                    .text_color(color)
            }))
            .children(loose_button)
            .child(
                Button::new("recover-toggle-details")
                    .xsmall()
                    .ghost()
                    .icon(ui::icon(if collapsed {
                        IconName::PanelBottomOpen
                    } else {
                        IconName::PanelBottomClose
                    }))
                    .label(if collapsed {
                        tr("展开详情")
                    } else {
                        tr("收起详情")
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_history_details(cx))),
            );
        v_flex()
            .flex_1()
            .min_h_0()
            .child(toolbar)
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h(px(78.))
                    .overflow_hidden()
                    .track_focus(&self.recover.focus)
                    .on_key_down(cx.listener(Self::recover_key))
                    .child(list),
            )
            .children(banner)
            .child(status_bar)
            .into_any_element()
    }

    fn render_recover_rows(
        &mut self,
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme();
        let (muted, fg, selected_bg, hover, warning, border) = (
            theme.muted_foreground,
            theme.foreground,
            theme.list_active,
            theme.list_hover,
            theme.warning,
            theme.border,
        );
        let now = chrono::Utc::now().timestamp();
        range
            .filter_map(|ix| {
                let line = *self.recover.lines.get(ix)?;
                if line == Line::LooseHeader {
                    return Some(
                        h_flex()
                            .id(("recover-line", ix))
                            .w_full()
                            .h(px(ROW_HEIGHT))
                            .px(px(12.))
                            .gap_2()
                            .border_t_1()
                            .border_color(border)
                            .text_xs()
                            .text_color(muted)
                            .child(
                                div()
                                    .flex_none()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(tr("零散的提交")),
                            )
                            .child(ui::clipped(
                                ("recover-loose-intro", ix),
                                tr("无引用，Git 约两周后将清理"),
                            ))
                            .into_any_element(),
                    );
                }
                let step = self.recover.step(line)?;
                let color = op_color(step.op, cx);
                let (text, bold) = step.content();
                let content = h_flex().flex_1().min_w_0().gap_2().child(
                    div()
                        .min_w_0()
                        .flex_shrink_1()
                        .truncate()
                        .text_color(fg)
                        .child(rich(&text, bold.as_deref())),
                );
                let content = content.when(step.off && !step.gone, |content| {
                    content.child(
                        div()
                            .flex_none()
                            .px(px(6.))
                            .rounded(px(4.))
                            .border_1()
                            .border_dashed()
                            .border_color(warning.opacity(0.8))
                            .text_xs()
                            .text_color(warning)
                            .child(tr("不在任何分支上")),
                    )
                });
                let content = content.when(step.gone, |content| {
                    content.child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(muted)
                            .child(tr("已被清理")),
                    )
                });
                let from = match step.from {
                    Source::Kuai => "Kuai",
                    Source::Terminal => tr("终端"),
                    Source::Unknown => "",
                };
                let is_selected = self.recover.selected == Some(line);
                let menu = (!step.gone).then(|| {
                    self.object_menu(
                        step.target().to_string(),
                        step.target_subject().to_string(),
                        cx,
                    )
                });
                let row = h_flex()
                    .id(("recover-line", ix))
                    .w_full()
                    .h(px(ROW_HEIGHT))
                    .px(px(12.))
                    .gap_2()
                    .text_sm()
                    .when(is_selected, |row| row.bg(selected_bg))
                    .when(!is_selected, |row| row.hover(|style| style.bg(hover)))
                    .on_click(cx.listener(move |this, _, _, cx| this.select_recover(line, cx)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _, _, cx| this.select_recover(line, cx)),
                    )
                    .child(
                        div()
                            .w(px(TIME_WIDTH))
                            .flex_none()
                            .text_xs()
                            .text_color(muted)
                            .child(when(step.at, now)),
                    )
                    .child(
                        div().w(px(OP_WIDTH)).flex_none().child(
                            div()
                                .w(px(OP_WIDTH - 8.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .bg(color.opacity(0.16))
                                .text_xs()
                                .text_center()
                                .text_color(color)
                                .truncate()
                                .child(step.op.label()),
                        ),
                    )
                    .child(content)
                    .child(
                        div()
                            .w(px(FROM_WIDTH))
                            .flex_none()
                            .text_xs()
                            .text_color(muted)
                            .child(from),
                    )
                    .child(
                        div()
                            .w(px(SHA_WIDTH))
                            .flex_none()
                            .text_xs()
                            .font_family(fr_ui::fonts::mono())
                            .text_color(muted)
                            .child(short(&step.id).to_string()),
                    );
                Some(match menu {
                    Some(menu) => row.context_menu(menu).into_any_element(),
                    None => row.into_any_element(),
                })
            })
            .collect()
    }

    /// 选中一条时列表下面的横幅：说清它是怎么来的，和「从这里新建分支…」「⋯」。
    fn render_recover_banner(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let line = self.recover.selected?;
        let step = self.recover.step(line)?.clone();
        let theme = cx.theme();
        let (warning, secondary, fg, muted, border) = (
            theme.warning,
            theme.secondary,
            theme.foreground,
            theme.muted_foreground,
            theme.border,
        );
        let off = step.off && !step.gone;
        let now = chrono::Utc::now().timestamp();
        let label = step.action_label();
        let menu = self.object_menu(
            step.target().to_string(),
            step.target_subject().to_string(),
            cx,
        );
        Some(
            h_flex()
                .flex_none()
                .px(px(12.))
                .py(px(8.))
                .gap_3()
                .border_t_1()
                .border_color(if off { warning.opacity(0.5) } else { border })
                .bg(if off {
                    warning.opacity(0.12)
                } else {
                    secondary
                })
                .child(
                    ui::icon(if off {
                        IconName::TriangleAlert
                    } else {
                        IconName::Info
                    })
                    .flex_none()
                    .text_color(if off { warning } else { muted }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .text_color(fg)
                        .whitespace_normal()
                        .child(step.explain(&when(step.at, now))),
                )
                .when(!step.gone, |banner| {
                    banner
                        .child(
                            Button::new("recover-branch")
                                .small()
                                .with_variant(if off {
                                    ButtonVariant::Primary
                                } else {
                                    ButtonVariant::Default
                                })
                                .icon(ui::icon(IconName::GitBranchPlus))
                                .label(label)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.recover_branch(line, window, cx)
                                })),
                        )
                        .child(
                            Button::new("recover-more")
                                .small()
                                .ghost()
                                .icon(ui::icon(IconName::Ellipsis))
                                .tooltip(tr("更多"))
                                .dropdown_menu(menu),
                        )
                })
                .into_any_element(),
        )
    }
}

/// 时间一栏：今天、昨天写几点，今年写月日，更早的写年月日。
fn when(at: i64, now: i64) -> String {
    use chrono::{Datelike as _, Local, TimeZone as _};
    let (Some(time), Some(today)) = (
        Local.timestamp_opt(at, 0).single(),
        Local.timestamp_opt(now, 0).single(),
    ) else {
        return String::new();
    };
    let hm = time.format("%H:%M").to_string();
    let days = (today.date_naive() - time.date_naive()).num_days();
    match days {
        0 => tf!("今天 {hm}", hm),
        1 => tf!("昨天 {hm}", hm),
        _ if time.year() == today.year() => time.format("%m-%d %H:%M").to_string(),
        _ => time.format("%Y-%m-%d").to_string(),
    }
}

/// 一句话里 [`MARK`] 的地方换成加粗的 `bold`：一段文字，放不下时整句一起截断。
fn rich(text: &str, bold: Option<&str>) -> StyledText {
    let Some(bold) = bold else {
        return StyledText::new(text.to_string());
    };
    let mut joined = String::new();
    let mut runs = Vec::new();
    for (ix, piece) in text.split(MARK).enumerate() {
        if ix > 0 {
            let start = joined.len();
            joined.push_str(bold);
            let style = HighlightStyle {
                font_weight: Some(FontWeight::SEMIBOLD),
                ..Default::default()
            };
            runs.push((start..joined.len(), style));
        }
        joined.push_str(piece);
    }
    StyledText::new(joined).with_highlights(runs)
}
