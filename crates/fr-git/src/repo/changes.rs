//! 本地修改：未暂存和已暂存的文件、选中文件的改动（按块、按行操作）、提交说明。
//!
//! 和 Fork 一样：单击文件看改动，双击暂存或取消暂存；改动里按块、按行暂存、取消暂存或丢弃；
//! 提交说明框里 Ctrl+Enter 提交。
//!
//! 文件列表可以多选（Ctrl、Shift 加点击）和用键盘操作：上下键换文件，空格或回车暂存、取消暂存，
//! Delete 丢弃，Ctrl+A 全选这一栏，Ctrl+Enter 提交。
//!
//! 文件列表上面一行：过滤框（只留路径里有这几个字的文件）、树形和平铺的切换（见
//! [`super::file_tree`]，和提交详情、比较共用一个设置）、筛选按钮（隐藏未跟踪的文件）。
//! 选择、上下键、Shift 连选都按列表里显示的顺序走；过滤掉的、藏起来的文件不参与。

use fr_core::i18n::tr;
use fr_core::tf;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use fr_core::patch::{self, LineKind};
use fr_core::preview_diff::Ask;
use fr_core::repo::{DiffAsk, End as RepoEnd};
use fr_core::status::{Entry, Kind, Status};
use fr_core::write::{self, Write, WriteAsk};
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::diff::{DiffEvent, DiffFile, DiffLineRange, DiffMode, DiffState};
use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::diff_search::Where;
use super::diff_tools;
use super::file_tree::{self, Row as ListRow};
use super::image_diff::{self, Blob, ImageDiff, Source};
use super::layout::Split;
use super::preview_diff::PreviewDiff;
use super::stage_diff::{Row, StageDiff};
use super::{Mode, RepoView};

#[path = "changes_single.rs"]
mod single;

#[path = "changes_notes.rs"]
mod notes_view;
use notes_view::Slot;

const FILE_ROW_HEIGHT: f32 = 30.;
/// diff 里每一行（包括块标题）的高度：跟着代码字号（见 [`fr_ui::zoom`]）。uniform_list 按量出来的
/// 一行给所有行排版，行高必须一样；块标题里的按钮高 20，再矮就放不下了
fn diff_row_height(size: f32) -> f32 {
    (size * 1.6).round().max(20.)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Area {
    Unstaged,
    Staged,
}

pub(super) struct Changes {
    unstaged: Vec<Entry>,
    staged: Vec<Entry>,
    /// 选中的文件；同一个文件可能同时在两栏
    selected: Option<(Area, String)>,
    /// 选中文件在它那一栏的位置；文件从这一栏消失后选同一位置的下一个
    selected_ix: usize,
    /// 多选时选中的全部文件（都在 `selected` 那一栏，也包括它）；只选了一个时是空的
    multi: BTreeSet<String>,
    /// 别的页指名要看的文件，状态还没读回来：读到了就选它
    wanted: Option<String>,
    /// Shift 连选的起点
    anchor: usize,
    /// 文件列表的键盘焦点
    focus: FocusHandle,
    /// 右边改动内容的键盘焦点：上下键在改动行之间走，空格暂存选中的行
    diff_focus: FocusHandle,
    unstaged_scroll: UniformListScrollHandle,
    staged_scroll: UniformListScrollHandle,
    /// 过滤框：只留路径里有这几个字的文件，两栏一起
    filter: Entity<InputState>,
    /// 树形里收起的目录：哪一栏加目录的完整路径（`u:src/repo`、`s:docs`）
    folded: HashSet<String>,
    diff: Option<StageDiff>,
    /// 并排着看时用组件库的改动视图，这是它的状态；内容和 `diff` 是同一份补丁
    split: Entity<DiffState>,
    /// 上一次画的时候是不是真的并排着（设置开着、改动区也够宽），见 `note_split_on`
    split_on: bool,
    /// 并排视图里选中的行
    split_selection: Option<DiffLineRange>,
    /// 刚在选行那一条上按下了鼠标：接下来组件库清选中的行那一下不算数
    hold_selection: bool,
    /// 显示整个文件，不只是改动附近的几行
    whole_file: bool,
    /// 忽略空白时改动上面写的那句话（少显示了多少行）
    ws_note: Option<SharedString>,
    /// 选中的是图片时的图片对比
    pub(super) image: Option<Entity<ImageDiff>>,
    /// 选中的文件主机上的插件能预览时，两版预览的对比
    pub(super) preview: Option<Entity<PreviewDiff>>,
    /// 显示的改动可能已经过时（刚做完操作、正在重读），这时不能按块、按行操作
    diff_stale: bool,
    /// 做完写操作就加一：之前发出去的读改动请求回来时不算数，不能把过时标记清掉（不然拿操作前的
    /// 那份改动生成补丁），等操作以后重读的那一份
    diff_gen: u64,
    diff_task: Option<Task<()>>,
    /// 并排视图在后台解析的那一份（见 `sync_split_diff`）
    split_task: Option<Task<()>>,
    message: Entity<TextareaState>,
    amend: bool,
    /// 勾选「修改上次提交」时自动填进去的说明；取消勾选时如果没改过就清空
    amend_message: Option<String>,
    amend_task: Option<Task<()>>,
    /// 勾选「修改上次提交」时，上次提交在哪些远程分支上（已推送）；没推送、还没读到是空的
    amend_pushed: Vec<String>,
    amend_pushed_task: Option<Task<()>>,
    /// 提交时用的作者（`git var GIT_AUTHOR_IDENT` 读到的名称和邮箱）。外层 None 是还没读，
    /// 里层 None 是没设置（提交会失败）
    pub(super) author: Option<Option<(String, String)>>,
    author_task: Option<Task<()>>,
    /// 窗口窄、提交框收成一行时点了展开
    pub(super) commit_expanded: bool,
    /// 文件列表上面的过滤框开着
    filter_open: bool,
    /// 提交说明框现在用的提示文字（按框的宽度换长短，见 `sync_commit_placeholder`）
    placeholder: SharedString,
    /// 单列表（见 `changes_single.rs`）：全部改动按路径排好
    single: Vec<Entry>,
    single_scroll: UniformListScrollHandle,
    /// 单列表 Shift 连选的起点
    single_anchor_path: Option<String>,
    /// 选中的文件在单列表里排第几：它没了（丢弃、提交了）选同一位置的下一个
    single_pos: usize,
    /// 部分暂存的文件：路径 →（已暂存的行数，未暂存的行数），单列表写「2/5」
    numstat: HashMap<String, (u32, u32)>,
    numstat_task: Option<Task<()>>,
    /// 批注（见 `changes_notes.rs`）：这一帧改动连同批注怎么排、正在写的、要滚到的（文件、哪条）、
    /// 清单里选的会话
    note_layout: Option<Rc<notes_view::NoteLayout>>,
    note_edit: Option<notes_view::NoteEdit>,
    note_reveal: Option<(String, u64)>,
    note_target: Option<fr_term::term_board::TermId>,
}

impl Changes {
    pub(super) fn new(
        window: &mut Window,
        cx: &mut Context<RepoView>,
    ) -> (Self, Vec<Subscription>) {
        let message = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 10)
                .placeholder(tr("提交说明（首行为标题）"))
        });
        let subscription = cx.subscribe_in(
            &message,
            window,
            |this: &mut RepoView, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter {
                    secondary: true, ..
                } = event
                {
                    // 钩子拦下、说明留着时末尾还多一个空行，框收成一行时看着像是空的
                    this.changes
                        .message
                        .update(cx, |m, cx| undo_enter_newline(m, window, cx));
                    this.commit(window, cx);
                }
            },
        );
        // 并排视图里在行号上拖动选行：把选中的范围记到 `diff` 上，暂存、丢弃都认它
        let split = cx.new(|cx| DiffState::new(Vec::new(), cx).with_mode(DiffMode::Split));
        let split_events = cx.subscribe(
            &split,
            |this: &mut RepoView, state, event: &DiffEvent, cx| {
                let range = match event {
                    DiffEvent::SelectionStarted(range) | DiffEvent::SelectionEnded(range) => {
                        Some(range.clone())
                    }
                    DiffEvent::SelectionChanged(range) => range.clone(),
                    _ => return,
                };
                // 在窗口里任何地方按下鼠标，组件库都会把选中的行清掉。按的是选行那一条上的按钮时
                // 不能清：按钮是跟着选中的行出来的，清了它就没了，等不到松手。把高亮放回去，照旧。
                if range.is_none() && std::mem::take(&mut this.changes.hold_selection) {
                    let keep = this.changes.split_selection.clone();
                    state.update(cx, |state, cx| state.set_selected_lines(keep, cx));
                    return;
                }
                this.changes.hold_selection = false;
                this.changes.split_selection = range.clone();
                if let Some(diff) = &mut this.changes.diff {
                    diff.select_lines(range.as_ref());
                    cx.notify();
                }
            },
        );
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(tr("过滤文件…")));
        let filter_events =
            cx.subscribe(&filter, |this: &mut RepoView, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    for area in [Area::Unstaged, Area::Staged] {
                        let scroll = this.changes.scroll(area);
                        scroll.scroll_to_item(0, ScrollStrategy::Top);
                    }
                    let single = &this.changes.single_scroll;
                    single.scroll_to_item(0, ScrollStrategy::Top);
                    this.keep_selection_visible(cx);
                    cx.notify();
                }
            });
        let changes = Self {
            unstaged: Vec::new(),
            staged: Vec::new(),
            selected: None,
            selected_ix: 0,
            multi: BTreeSet::new(),
            wanted: None,
            anchor: 0,
            focus: cx.focus_handle(),
            diff_focus: cx.focus_handle(),
            unstaged_scroll: UniformListScrollHandle::new(),
            staged_scroll: UniformListScrollHandle::new(),
            filter,
            folded: HashSet::new(),
            diff: None,
            split,
            split_on: false,
            split_selection: None,
            hold_selection: false,
            whole_file: false,
            ws_note: None,
            image: None,
            preview: None,
            diff_stale: false,
            diff_gen: 0,
            diff_task: None,
            split_task: None,
            message,
            amend: false,
            amend_message: None,
            amend_task: None,
            amend_pushed: Vec::new(),
            amend_pushed_task: None,
            author: None,
            author_task: None,
            commit_expanded: false,
            filter_open: false,
            placeholder: SharedString::default(),
            single: Vec::new(),
            single_scroll: UniformListScrollHandle::new(),
            single_anchor_path: None,
            single_pos: 0,
            numstat: HashMap::new(),
            numstat_task: None,
            note_layout: None,
            note_edit: None,
            note_reveal: None,
            note_target: None,
        };
        (changes, vec![subscription, split_events, filter_events])
    }

    fn list(&self, area: Area) -> &Vec<Entry> {
        match area {
            Area::Unstaged => &self.unstaged,
            Area::Staged => &self.staged,
        }
    }

    /// 刚做完写操作：显示的改动先当作过时，等刷新完、重读了改动再允许按块、按行操作。刷新失败时
    /// 也不解除（原来解除了，按钮又能点，生成补丁用的是操作前的行号），按 F5 重新读过才行。
    pub(super) fn mark_stale(&mut self) {
        self.diff_gen += 1;
        if self.diff.is_some() {
            self.diff_stale = true;
        }
    }

    /// 勾着「修改上次提交」。
    pub(super) fn amending(&self) -> bool {
        self.amend
    }

    /// 提交说明框里现在的内容（去掉首尾空白）。
    pub(super) fn message_text(&self, cx: &App) -> String {
        self.message.read(cx).value().trim().to_string()
    }

    pub(super) fn clear_message(&mut self, window: &mut Window, cx: &mut Context<RepoView>) {
        self.message.update(cx, |m, cx| m.set_value("", window, cx));
        self.amend = false;
        self.amend_message = None;
        self.amend_pushed.clear();
    }

    fn scroll(&self, area: Area) -> &UniformListScrollHandle {
        match area {
            Area::Unstaged => &self.unstaged_scroll,
            Area::Staged => &self.staged_scroll,
        }
    }

    /// 现在选中的文件：多选时是全部，否则是那一个。
    fn selected_entries(&self) -> Option<(Area, Vec<Entry>)> {
        let (area, path) = self.selected.as_ref()?;
        let entries: Vec<Entry> = self
            .list(*area)
            .iter()
            .filter(|e| {
                if self.multi.is_empty() {
                    e.path == *path
                } else {
                    self.multi.contains(&e.path)
                }
            })
            .cloned()
            .collect();
        (!entries.is_empty()).then_some((*area, entries))
    }

    /// 这一栏里多选了几个文件；没有多选时是 0。
    fn multi_count(&self, area: Area) -> usize {
        match &self.selected {
            Some((a, _)) if *a == area => self.multi.len(),
            _ => 0,
        }
    }
}

/// 确认框里列文件：最多列 8 个，多的写「等 N 个」。
fn name_list(entries: &[Entry]) -> String {
    let mut names: Vec<&str> = entries.iter().take(8).map(|e| e.path.as_str()).collect();
    let more = entries.len().saturating_sub(names.len());
    let tail = tf!("等 {entries} 个文件", entries = entries.len());
    if more > 0 {
        names.push(&tail);
    }
    names.join("\n")
}

/// 这个界面用到的颜色，每帧取一次。
#[derive(Clone, Copy)]
struct Colors {
    border: Hsla,
    muted: Hsla,
    /// 最弱的字：行号
    dim: Hsla,
    selected: Hsla,
    hover: Hsla,
    added: Hsla,
    removed: Hsla,
    picked: Hsla,
    /// 行内差异：一行里具体改了的那几个词的底色
    added_mark: Hsla,
    removed_mark: Hsla,
    warning: Hsla,
    danger: Hsla,
}

fn colors(cx: &App) -> Colors {
    let (t, tones) = (cx.theme(), ui::tones(cx));
    Colors {
        border: t.border,
        muted: t.muted_foreground,
        dim: tones.dim,
        selected: t.list_active,
        hover: t.list_hover,
        added: tones.add,
        removed: tones.del,
        picked: t.primary.opacity(0.26),
        added_mark: tones.add_mark,
        removed_mark: tones.del_mark,
        warning: t.warning,
        danger: t.danger,
    }
}

/// 收起的目录在 [`Changes::folded`] 里的键。
/// 选中的文件要是图片：旧的、新的两张各从哪取。不是图片（或者有冲突、是子模块）时没有。
fn image_sources(area: Area, entry: &Entry) -> Option<(Option<Source>, Option<Source>)> {
    if entry.submodule || !image_diff::is_image(&entry.path) {
        return None;
    }
    let path = entry.path.as_str();
    let at = |blob: Blob, path: &str| Some(Source::new(blob, path));
    Some(match area {
        // 工作区相对暂存区
        Area::Unstaged => match entry.unstaged? {
            Kind::Conflicted => return None,
            Kind::Untracked | Kind::Added => (None, at(Blob::Worktree, path)),
            Kind::Deleted => (at(Blob::Index, path), None),
            _ => (at(Blob::Index, path), at(Blob::Worktree, path)),
        },
        // 暂存区相对 HEAD；改了名的旧图在原来的路径上
        Area::Staged => {
            let orig = entry.orig_path.as_deref().unwrap_or(path);
            match entry.staged? {
                Kind::Added => (None, at(Blob::Index, path)),
                Kind::Deleted => (at(Blob::Rev("HEAD".into()), path), None),
                _ => (at(Blob::Rev("HEAD".into()), orig), at(Blob::Index, path)),
            }
        }
    })
}

/// 这个文件的改动是哪两版比的；没跟踪的整个文件当新增。
fn diff_ends(area: Area, entry: &Entry) -> (Option<RepoEnd>, RepoEnd) {
    match area {
        Area::Unstaged if entry.unstaged == Some(Kind::Untracked) => {
            (Some(RepoEnd::Empty), RepoEnd::Worktree)
        }
        Area::Unstaged => (None, RepoEnd::Worktree),
        Area::Staged => (None, RepoEnd::Index),
    }
}

fn fold_key(area: Area, path: &str) -> String {
    match area {
        Area::Unstaged => format!("u:{path}"),
        Area::Staged => format!("s:{path}"),
    }
}

impl RepoView {
    /// 本地修改里是不是不列未跟踪的文件（所有标签页共用的设置）。
    fn hide_untracked(&self, cx: &App) -> bool {
        self.app.read(cx).settings.hide_untracked
    }

    /// 藏起来了几个未跟踪的文件。
    fn hidden_untracked(&self, cx: &App) -> usize {
        match self.hide_untracked(cx) {
            true => {
                let untracked = |e: &&Entry| e.unstaged == Some(Kind::Untracked);
                self.changes.unstaged.iter().filter(untracked).count()
            }
            false => 0,
        }
    }

    /// 这一栏里列出来的文件（下标对着这一栏的清单）：过滤框里的字、隐藏未跟踪都算进去了。
    fn shown_entries(&self, area: Area, cx: &App) -> Vec<usize> {
        let needle = self.changes.filter.read(cx).value().trim().to_lowercase();
        let hide = area == Area::Unstaged && self.hide_untracked(cx);
        let list = self.changes.list(area).iter().enumerate();
        list.filter(|(_, e)| !(hide && e.unstaged == Some(Kind::Untracked)))
            .filter(|(_, e)| file_tree::matches(&e.path, &needle))
            .map(|(ix, _)| ix)
            .collect()
    }

    /// 这一栏现在显示的行：树形时有目录行，收起的目录不往下列。
    fn changes_rows(&self, area: Area, cx: &App) -> Vec<ListRow> {
        let list = self.changes.list(area);
        let shown = self.shown_entries(area, cx);
        let files: Vec<(&str, usize)> = shown
            .iter()
            .map(|ix| (list[*ix].path.as_str(), *ix))
            .collect();
        let tree = self.app.read(cx).settings.file_tree;
        // 过滤时目录全部展开
        let filtering = !self.changes.filter.read(cx).value().trim().is_empty();
        let folded = &self.changes.folded;
        file_tree::rows(&files, tree, &|path| {
            !filtering && folded.contains(&fold_key(area, path))
        })
    }

    /// 这一栏里看得见的文件，按显示的顺序（下标对着这一栏的清单）。
    fn file_order(&self, area: Area, cx: &App) -> Vec<usize> {
        let rows = self.changes_rows(area, cx).into_iter();
        rows.filter_map(|row| match row {
            ListRow::File { index, .. } => Some(index),
            ListRow::Dir { .. } => None,
        })
        .collect()
    }

    /// 这个文件显示在这一栏的第几行；过滤掉了、在收起的目录里就没有。
    fn row_of(&self, area: Area, ix: usize, cx: &App) -> Option<usize> {
        let rows = self.changes_rows(area, cx);
        rows.iter()
            .position(|row| matches!(row, ListRow::File { index, .. } if *index == ix))
    }

    fn scroll_to_file(&self, area: Area, ix: usize, cx: &App) {
        if let Some(row) = self.row_of(area, ix, cx) {
            self.changes
                .scroll(area)
                .scroll_to_item(row, ScrollStrategy::Nearest);
        }
    }

    pub(super) fn apply_status(&mut self, status: Status, cx: &mut Context<Self>) {
        self.changes.unstaged = status.unstaged().cloned().collect();
        self.changes.staged = status.staged().cloned().collect();
        // 留着的合并编辑：文件已经不再有冲突（别处解决了、中止了合并）就用不上了
        self.prune_merge_drafts(&status);
        self.status = Some(status);
        self.sync_single(cx);
        self.sync_file_selection(cx);
        if let Some(path) = self.changes.wanted.take() {
            self.select_change(&path, cx);
        }
    }

    /// 状态变了以后：选中的文件还在就重读它的改动；不在了就选同一位置的下一个文件。
    fn sync_file_selection(&mut self, cx: &mut Context<Self>) {
        // 单列表：多选里去掉不在了的；选中的文件整个暂存了、取消暂存了就跟着换到它现在那一份
        if self.single_list_on(cx) {
            let single = &self.changes.single;
            let still: BTreeSet<String> = single
                .iter()
                .filter(|e| self.changes.multi.contains(&e.path))
                .map(|e| e.path.clone())
                .collect();
            self.changes.multi = if still.len() > 1 {
                still
            } else {
                BTreeSet::new()
            };
            if self.keep_single_selection(cx) {
                return;
            }
        } else if let Some((area, _)) = &self.changes.selected {
            let area = *area;
            let still: BTreeSet<String> = self
                .changes
                .list(area)
                .iter()
                .filter(|e| self.changes.multi.contains(&e.path))
                .map(|e| e.path.clone())
                .collect();
            self.changes.multi = if still.len() > 1 {
                still
            } else {
                BTreeSet::new()
            };
        }
        let Some((area, path)) = self.changes.selected.clone() else {
            if self.mode == Mode::Changes {
                self.select_first_file(cx);
            } else {
                self.changes.diff = None;
                self.changes.diff_stale = false;
            }
            return;
        };
        if self.changes.list(area).iter().any(|e| e.path == path) {
            self.load_file_diff(cx);
            return;
        }
        // 同一位置的下一个：只在列出来的文件里挑
        let shown = self.shown_entries(area, cx);
        let at = self.changes.selected_ix;
        let next = shown.iter().copied().find(|ix| *ix >= at);
        if let Some(ix) = next.or(shown.last().copied()) {
            let next = self.changes.list(area)[ix].path.clone();
            self.changes.selected = Some((area, next));
            self.changes.selected_ix = ix;
            self.load_file_diff(cx);
            return;
        }
        let other = match area {
            Area::Unstaged => Area::Staged,
            Area::Staged => Area::Unstaged,
        };
        match self.changes.list(other).iter().position(|e| e.path == path) {
            Some(ix) => {
                self.changes.selected = Some((other, path));
                self.changes.selected_ix = ix;
                self.load_file_diff(cx);
            }
            None => {
                self.changes.selected = None;
                self.changes.diff = None;
                self.changes.diff_stale = false;
            }
        }
    }

    pub(super) fn changes_selection_empty(&self) -> bool {
        self.changes.selected.is_none()
    }

    pub(super) fn focus_file_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.changes.focus.focus(window, cx);
    }

    pub(super) fn changes_selected_entries(&self) -> Option<(Area, Vec<Entry>)> {
        self.changes.selected_entries()
    }

    /// 切到本地修改时还没选文件：选显示出来的第一个。
    pub(super) fn select_first_file(&mut self, cx: &mut Context<Self>) {
        if self.single_list_on(cx)
            && let Some(ix) = self.single_order(cx).first().copied()
        {
            self.select_single(ix, cx);
            return;
        }
        let first = [Area::Unstaged, Area::Staged].into_iter().find_map(|area| {
            let ix = self.file_order(area, cx).first().copied()?;
            Some((area, self.changes.list(area)[ix].path.clone(), ix))
        });
        match first {
            Some((area, path, ix)) => self.select_file(area, path, ix, cx),
            None => {
                self.changes.selected = None;
                self.changes.diff = None;
                self.changes.diff_stale = false;
            }
        }
    }

    /// 从别的页过来看这个文件的改动：显示「本地修改」，选中它。
    pub fn show_change_of(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.show_changes_view(window, cx);
        match self.status.is_some() {
            true => self.select_change(path, cx),
            false => self.changes.wanted = Some(path.to_string()),
        }
    }

    /// 选中本地修改里的这个文件：先找未暂存的，再找已暂存的。
    pub(super) fn select_change(&mut self, path: &str, cx: &mut Context<Self>) {
        let at = |area: Area| {
            let list = self.changes.list(area);
            Some((area, list.iter().position(|entry| entry.path == path)?))
        };
        if let Some((area, ix)) = at(Area::Unstaged).or_else(|| at(Area::Staged)) {
            self.scroll_to_file(area, ix, cx);
            self.select_file(area, path.to_string(), ix, cx);
        }
    }

    /// 过滤、收起目录、全选以后：选中的只留看得见的，批量暂存、丢弃不碰看不见的文件。多选里只剩
    /// 一个就改成单选它；选中的那个看不见了换到看得见的（多选里的优先，没有就选第一个看得见的）。
    pub(super) fn keep_selection_visible(&mut self, cx: &mut Context<Self>) {
        let single = self.single_list_on(cx);
        let Some((area, path)) = self.changes.selected.clone() else {
            return;
        };
        // 看得见的文件：（路径，在哪一份清单里的下标）
        let visible: Vec<(String, usize)> = match single {
            true => (self.single_order(cx).into_iter())
                .map(|ix| (self.changes.single[ix].path.clone(), ix))
                .collect(),
            false => {
                let list = self.changes.list(area);
                (self.file_order(area, cx).into_iter())
                    .map(|ix| (list[ix].path.clone(), ix))
                    .collect()
            }
        };
        let had_multi = !self.changes.multi.is_empty();
        let kept: BTreeSet<String> = (visible.iter())
            .filter(|(p, _)| self.changes.multi.contains(p))
            .map(|(p, _)| p.clone())
            .collect();
        self.changes.multi = if kept.len() > 1 {
            kept.clone()
        } else {
            BTreeSet::new()
        };
        // 选中的那个该是谁：多选过的在剩下的里面挑，没有多选过的就是它自己
        let primary_shown = visible.iter().any(|(p, _)| *p == path);
        let fine = match had_multi {
            false => primary_shown,
            true => kept.contains(&path) || (kept.is_empty() && primary_shown),
        };
        if fine {
            return;
        }
        let next = (visible.iter())
            .find(|(p, _)| kept.contains(p))
            .or_else(|| visible.first())
            .cloned();
        match (next, single) {
            (Some((_, ix)), true) => self.select_single(ix, cx),
            (Some((p, ix)), false) => self.select_file(area, p, ix, cx),
            (None, _) => {
                // 一个都看不见：不选，免得按键作用到藏起来的文件
                self.changes.selected = None;
                self.changes.diff = None;
            }
        }
    }

    fn select_file(&mut self, area: Area, path: String, ix: usize, cx: &mut Context<Self>) {
        let same = self.changes.selected.as_ref() == Some(&(area, path.clone()));
        self.changes.selected = Some((area, path));
        self.changes.selected_ix = ix;
        if !same {
            self.changes.diff = None;
        }
        if !same || self.changes.diff.is_none() {
            self.load_file_diff(cx);
        }
        cx.notify();
    }

    /// 点了一个文件：普通点击只选它；Ctrl 加点击把它加进多选或从多选里去掉；Shift 加点击连选一段。
    fn click_file(
        &mut self,
        area: Area,
        path: String,
        ix: usize,
        modifiers: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.changes.focus.focus(window, cx);
        let same_area = matches!(&self.changes.selected, Some((a, _)) if *a == area);
        if modifiers.shift && same_area {
            self.changes.multi = self.paths_between(area, self.changes.anchor, ix, cx);
            self.select_file(area, path, ix, cx);
        } else if (modifiers.control || modifiers.platform) && same_area {
            if self.changes.multi.is_empty()
                && let Some((_, current)) = &self.changes.selected
            {
                self.changes.multi.insert(current.clone());
            }
            if self.changes.multi.contains(&path) && self.changes.multi.len() > 1 {
                self.changes.multi.remove(&path);
                // 去掉的正好是右边显示的那个：换成多选里的第一个
                if matches!(&self.changes.selected, Some((_, p)) if *p == path) {
                    let next = self
                        .changes
                        .multi
                        .iter()
                        .next()
                        .cloned()
                        .unwrap_or_default();
                    let at = self
                        .changes
                        .list(area)
                        .iter()
                        .position(|e| e.path == next)
                        .unwrap_or(0);
                    self.select_file(area, next, at, cx);
                }
            } else {
                self.changes.multi.insert(path.clone());
                self.select_file(area, path, ix, cx);
            }
            self.changes.anchor = ix;
        } else {
            self.changes.multi.clear();
            self.changes.anchor = ix;
            self.select_file(area, path, ix, cx);
        }
        if self.changes.multi.len() <= 1 {
            self.changes.multi.clear();
        }
        cx.notify();
    }

    /// 显示的顺序里从 `from` 到 `to`（两头都算）的文件；有一头没显示出来就只有 `to`。
    fn paths_between(&self, area: Area, from: usize, to: usize, cx: &App) -> BTreeSet<String> {
        let order = self.file_order(area, cx);
        let at = |ix: usize| order.iter().position(|shown| *shown == ix);
        let list = self.changes.list(area);
        let picked: Vec<usize> = match (at(from), at(to)) {
            (Some(a), Some(b)) => order[a.min(b)..=a.max(b)].to_vec(),
            _ => vec![to],
        };
        let paths = picked.into_iter().filter_map(|ix| list.get(ix));
        paths.map(|e| e.path.clone()).collect()
    }

    /// 文件列表上的按键。
    fn changes_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.changes.focus.is_focused(window) {
            return;
        }
        let (key, m) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        let single = self.single_list_on(cx);
        match key {
            "up" if single => self.move_single(false, m.shift, cx),
            "down" if single => self.move_single(true, m.shift, cx),
            "space" | "enter" if single && !(m.control || m.platform) => {
                self.toggle_single_picked(window, cx)
            }
            "delete" if single => self.discard_single_picked(window, cx),
            "z" if (m.control || m.platform) && !m.shift => self.undo_discard(window, cx),
            "a" if single && (m.control || m.platform) => self.select_all_single(cx),
            "up" => self.move_file_selection(false, m.shift, cx),
            "down" => self.move_file_selection(true, m.shift, cx),
            "enter" if m.control || m.platform => self.commit(window, cx),
            "space" | "enter" => self.toggle_selected_files(window, cx),
            "delete" => self.discard_selected_files(window, cx),
            // 右键：到右边的改动里按行操作
            "right" => {
                self.changes.diff_focus.focus(window, cx);
                self.step_diff_row(true, false, cx);
            }
            "a" if m.control || m.platform => {
                if let Some((area, _)) = &self.changes.selected {
                    // 全选这一栏里看得见的（过滤掉的、藏起来的、收起的目录里的不算）
                    let list = self.changes.list(*area);
                    let shown = self.file_order(*area, cx);
                    let all: BTreeSet<String> =
                        shown.iter().map(|ix| list[*ix].path.clone()).collect();
                    self.changes.multi = if all.len() > 1 { all } else { BTreeSet::new() };
                    self.keep_selection_visible(cx);
                    cx.notify();
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// 右边改动内容上的按键：上下键在改动行之间走（Shift 连选），空格、回车暂存或取消暂存选中的行，
    /// Delete 丢弃选中的行（会先问），左键回到文件列表。
    fn diff_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.changes.diff_focus.contains_focused(window, cx) {
            return;
        }
        // 看着预览的对比：没有能按行操作的
        if self.changes_viewed(cx).is_some() {
            return;
        }
        // 搜索条、正在写的批注也在这一块里：在它们的输入框里打空格、按回车、Delete 是在输入，不是暂存、
        // 丢弃选中的行
        if self.diff_search.at(Where::Changes).is_focused(window, cx)
            || self.writing_note(window, cx)
        {
            return;
        }
        let (key, m) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        match key {
            // 并排视图也能用上下键选行：焦点在改动的正文里时那是组件库自己的滚动、连选，
            // 到不了这里
            "up" => {
                self.step_diff_row(false, m.shift, cx);
            }
            "down" => {
                self.step_diff_row(true, m.shift, cx);
            }
            "enter" if m.control || m.platform => self.commit(window, cx),
            "z" if (m.control || m.platform) && !m.shift => self.undo_discard(window, cx),
            "space" | "enter" => self.apply_selection(None, window, cx),
            "delete" => {
                if self
                    .changes
                    .diff
                    .as_ref()
                    .is_some_and(|d| d.area == Area::Unstaged && d.selected_count() > 0)
                {
                    self.discard_selection(None, window, cx);
                }
            }
            "left" => self.changes.focus.focus(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// 焦点在并排视图的正文里按上下键（快捷键见 `main.rs` 的 `DiffLineUp` 等）：有能选的改动行就选行，
    /// 没有（已暂存那一份以外不能按行操作的、走到头了）交回组件库滚动。
    fn split_step(&mut self, down: bool, extend: bool, cx: &mut Context<Self>) {
        let editable = self
            .changes
            .diff
            .as_ref()
            .is_some_and(|diff| diff.editable());
        let plain = editable && self.changes_viewed(cx).is_none();
        if !(self.split_on(cx) && plain && self.step_diff_row(down, extend, cx)) {
            cx.propagate();
        }
    }

    /// 上下键在改动行之间走（Shift 连选）。并排看时把选中的行画到并排视图上，并滚到那一行。
    /// 走动了返回 true。
    fn step_diff_row(&mut self, down: bool, extend: bool, cx: &mut Context<Self>) -> bool {
        let split = self.split_on(cx);
        let Some(diff) = &mut self.changes.diff else {
            return false;
        };
        let Some(row) = diff.step(down, extend) else {
            return false;
        };
        let shown = notes_view::shown_row(self.changes.note_layout.as_deref(), row);
        diff.scroll.scroll_to_item(shown, ScrollStrategy::Nearest);
        if split && diff.editable() {
            let range = diff.split_range();
            let position = diff.split_position(row);
            self.changes.split_selection = range.clone();
            self.changes.split.update(cx, |state, cx| {
                state.set_selected_lines(range, cx);
                if let Some(position) = position {
                    state.scroll_to_line(position, cx);
                }
            });
        }
        cx.notify();
        true
    }

    /// 上下键换文件：到一栏的头尾就跨到另一栏。`extend`（按着 Shift）时在这一栏里连选。
    fn move_file_selection(&mut self, down: bool, extend: bool, cx: &mut Context<Self>) {
        let Some((area, _)) = self.changes.selected.clone() else {
            self.select_first_file(cx);
            return;
        };
        // 按显示的顺序走；选中的文件没显示出来（过滤掉了、目录收起了）就从这一栏的头上开始
        let order = self.file_order(area, cx);
        let at = order.iter().position(|ix| *ix == self.changes.selected_ix);
        let step = match (at, down) {
            (Some(at), true) => order.get(at + 1).copied(),
            (Some(at), false) => at.checked_sub(1).map(|at| order[at]),
            (None, _) => order.first().copied(),
        };
        let other = match area {
            Area::Unstaged => Area::Staged,
            Area::Staged => Area::Unstaged,
        };
        let target = match step {
            Some(ix) => Some((area, ix)),
            None if extend => None,
            // 到头了：往下从未暂存跨到已暂存的第一个，往上从已暂存跨到未暂存的最后一个
            None if down == (area == Area::Unstaged) => {
                let order = self.file_order(other, cx);
                let ix = match down {
                    true => order.first().copied(),
                    false => order.last().copied(),
                };
                ix.map(|ix| (other, ix))
            }
            None => None,
        };
        let Some((area, ix)) = target else {
            return;
        };
        let path = self.changes.list(area)[ix].path.clone();
        if extend {
            self.changes.multi = self.paths_between(area, self.changes.anchor, ix, cx);
            if self.changes.multi.len() <= 1 {
                self.changes.multi.clear();
            }
        } else {
            self.changes.multi.clear();
            self.changes.anchor = ix;
        }
        self.scroll_to_file(area, ix, cx);
        self.select_file(area, path, ix, cx);
    }

    /// 空格、回车：暂存或取消暂存选中的文件。
    fn toggle_selected_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((area, entries)) = self.changes.selected_entries() else {
            return;
        };
        match area {
            Area::Unstaged => self.stage_files(entries, window, cx),
            Area::Staged => self.unstage_files(entries, window, cx),
        }
    }

    fn discard_selected_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((Area::Unstaged, entries)) = self.changes.selected_entries() {
            self.discard_files(entries, window, cx);
        }
    }

    /// 暂存几个文件。有冲突的不在里面：暂存它等于标记为已解决，要一个一个来。
    pub(super) fn stage_files(
        &mut self,
        entries: Vec<Entry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let [entry] = entries.as_slice() {
            self.stage_file(entry, window, cx);
            return;
        }
        let (conflicted, rest): (Vec<Entry>, Vec<Entry>) = entries
            .into_iter()
            .partition(|e| e.unstaged == Some(Kind::Conflicted));
        let skipped = conflicted.len();
        let note = move |window: &mut Window, cx: &mut App| {
            if skipped > 0 {
                let text = tf!("{skipped} 个冲突文件未暂存，请先解决冲突。", skipped);
                window.push_notification(Notification::warning(text), cx);
            }
        };
        if rest.is_empty() {
            note(window, cx);
            return;
        }
        let paths = rest.iter().map(|e| e.path.clone()).collect();
        let stage = Write::Stage(write::Stage {
            paths: Some(paths),
            tracked_only: false,
        });
        let ask = WriteAsk::new(&self.entry.path, stage);
        self.run_write(tr("暂存"), ask, window, cx, move |_, _, window, cx| {
            note(window, cx)
        });
    }

    pub(super) fn unstage_files(
        &mut self,
        entries: Vec<Entry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let [entry] = entries.as_slice() {
            self.unstage_file(entry, window, cx);
            return;
        }
        // 改名的文件：原路径也要恢复
        let paths = entries
            .iter()
            .flat_map(|e| std::iter::once(e.path.clone()).chain(e.orig_path.clone()))
            .collect();
        self.unstage_paths(Some(paths), window, cx);
    }

    /// 取消暂存这几个路径；None 是全部。
    fn unstage_paths(
        &mut self,
        paths: Option<Vec<String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ask = WriteAsk::new(&self.entry.path, Write::Unstage(write::Unstage { paths }));
        self.run_write(tr("取消暂存"), ask, window, cx, |_, _, _, _| {});
    }

    /// 暂存这几个路径（含删除）；None 是全部，`tracked_only` 时只要已跟踪的。
    fn stage_paths(
        &mut self,
        label: &'static str,
        paths: Option<Vec<String>>,
        tracked_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stage = Write::Stage(write::Stage {
            paths,
            tracked_only,
        });
        let ask = WriteAsk::new(&self.entry.path, stage);
        self.run_write(label, ask, window, cx, |_, _, _, _| {});
    }

    /// 丢弃几个文件在工作区里的改动（未跟踪的是删除）。有冲突的丢弃不了，跳过。
    pub(super) fn discard_files(
        &mut self,
        entries: Vec<Entry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entries: Vec<Entry> = entries
            .into_iter()
            .filter(|e| e.unstaged != Some(Kind::Conflicted))
            .collect();
        if let [entry] = entries.as_slice() {
            self.discard_file(entry, window, cx);
            return;
        }
        if entries.is_empty() {
            return;
        }
        let (untracked, tracked): (Vec<Entry>, Vec<Entry>) = entries
            .iter()
            .cloned()
            .partition(|e| e.unstaged == Some(Kind::Untracked));
        let description = tf!(
            "将丢弃 {entries} 个文件的未暂存改动，并删除其中 {untracked} 个未跟踪文件。可在通知中撤销。\n\n{entries2}",
            entries = entries.len(),
            untracked = untracked.len(),
            entries2 = name_list(&entries)
        );
        let tracked: Vec<String> = tracked.into_iter().map(|e| e.path).collect();
        let untracked: Vec<String> = untracked.into_iter().map(|e| e.path).collect();
        let text = tf!("已丢弃 {count} 个文件的改动", count = entries.len());
        let title = tf!("丢弃 {entries} 个文件的改动？", entries = entries.len());
        self.discard_paths(title, description, tracked, untracked, text, window, cx);
    }

    /// 问过以后丢弃（kuaid 先存一份，能撤销）。确认框开着时这些文件又被写了（agent 还在改），不能
    /// 连没看过的一起丢掉：kuaid 动手前核对内容和确认框打开时一样。
    #[allow(clippy::too_many_arguments)]
    fn discard_paths(
        &mut self,
        title: String,
        description: String,
        tracked: Vec<String>,
        untracked: Vec<String>,
        done: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(guard) = self.guard_content(tracked.clone(), untracked.clone(), cx) else {
            return;
        };
        self.confirm_discard(title, description, window, cx, move |this, window, cx| {
            let discard = Write::Discard(write::Discard {
                tracked: tracked.clone(),
                untracked: untracked.clone(),
            });
            let done = done.clone();
            this.with_content(
                guard.clone(),
                window,
                cx,
                move |this, expect, window, cx| {
                    let ask = WriteAsk::new(&this.entry.path, discard).expect(expect);
                    this.write_with_undo(tr("丢弃"), ask, done, None, window, cx);
                },
            );
        });
    }

    pub(super) fn load_file_diff(&mut self, cx: &mut Context<Self>) {
        let Some((area, path)) = self.changes.selected.clone() else {
            return;
        };
        let Some(entry) = self
            .changes
            .list(area)
            .iter()
            .find(|e| e.path == path)
            .cloned()
        else {
            return;
        };
        let Some(channel) = self.channel.clone() else {
            return;
        };
        // 图片：另外建一个图片对比（同一个文件重读时只刷新，不重建）
        match image_sources(area, &entry) {
            None => self.changes.image = None,
            Some((old, new)) => match &self.changes.image {
                Some(view) if view.read(cx).shows(&old, &new) => {
                    view.update(cx, |view, cx| view.reload(cx))
                }
                _ => {
                    let (app, repo) = (self.app.clone(), self.entry.path.clone());
                    let channel = channel.clone();
                    self.changes.image =
                        Some(cx.new(|cx| ImageDiff::new(app, channel, repo, old, new, cx)));
                }
            },
        }
        self.follow_changes_preview(true, cx);
        // 已暂存的改名把原路径也带上，才看得到改名前后
        let (from, to) = diff_ends(area, &entry);
        let mut paths = vec![path.clone()];
        if area == Area::Staged {
            paths.extend(entry.orig_path.clone());
        }
        let ask = DiffAsk {
            repo: self.entry.path.clone(),
            from,
            to,
            merge_base: false,
            paths,
            context: self.changes.whole_file.then_some(patch::WHOLE_FILE),
            ignore_ws: false,
            max_bytes: Some(diff_tools::PATCH_MAX),
            disk: false,
        };
        let ws = self.ignore_ws;
        // 同一个文件重读（比如暂存了几行）时沿用滚动位置
        let scroll = self
            .changes
            .diff
            .as_ref()
            .filter(|d| d.area == area && d.entry.path == path)
            .map(|d| d.scroll.clone())
            .unwrap_or_default();
        self.changes.diff_stale = true;
        let generation = self.changes.diff_gen;
        self.changes.diff_task = Some(cx.spawn(async move |this, cx| {
            let result = diff_tools::read_patch(&channel, &ask, ws).await;
            // 解析、逐行解码在后台做（大的补丁要好一会儿）；内容没变的不用解析
            let unchanged = this.update(cx, |this, _| match (&result, &this.changes.diff) {
                (Ok(read), Some(old)) => old.same_source(area, &entry.path, &read.patch),
                _ => false,
            });
            let parsed = match &result {
                Ok(read) if read.omitted.is_empty() && matches!(unchanged, Ok(false)) => {
                    let patch = read.patch.clone();
                    Some(
                        cx.background_spawn(async move { StageDiff::parse(&patch) })
                            .await,
                    )
                }
                _ => None,
            };
            this.update(cx, |this, cx| {
                // 选中的文件已经换了：这个结果作废
                if this.changes.selected.as_ref() != Some(&(area, entry.path.clone())) {
                    return;
                }
                // 发出去以后又做过写操作：读到的可能是操作前的，照样显示，但还算过时
                this.changes.diff_stale = this.changes.diff_gen != generation;
                this.changes.ws_note = match &result {
                    Ok(read) => {
                        (read.plain.as_deref()).map(|plain| diff_tools::ws_note(plain, &read.patch))
                    }
                    Err(_) => None,
                };
                // 内容没变（比如别的文件触发的刷新）：沿用原来的，正在选的行不清掉
                if let (Ok(read), Some(old)) = (&result, &mut this.changes.diff)
                    && old.same_source(area, &entry.path, &read.patch)
                {
                    old.entry = entry;
                    cx.notify();
                    return;
                }
                // 下面换了一份改动：搜索条开着的话按新的再找一遍（放在最后）
                let research = cx.entity().downgrade();
                cx.defer(move |cx| {
                    research
                        .update(cx, |this, cx| {
                            this.update_diff_search(Where::Changes, false, cx)
                        })
                        .ok();
                });
                this.changes.diff = Some(match (result, parsed) {
                    // 太大没给内容：不能当成没有改动
                    (Ok(read), _) if !read.omitted.is_empty() => {
                        StageDiff::failed(area, entry, diff_tools::too_large(), scroll)
                    }
                    (Ok(read), Some(parsed)) => StageDiff::from_parsed(area, entry, parsed, scroll)
                        .with_basis(ask.clone(), read.rev.clone()),
                    (Ok(read), None) => StageDiff::new(area, entry, &read.patch, scroll)
                        .with_basis(ask.clone(), read.rev.clone()),
                    (Err(err), _) => {
                        StageDiff::failed(area, entry, format!("{err:#}").into(), scroll)
                    }
                });
                this.sync_split_diff(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    /// 选中的文件该不该有预览的对比：有冲突的、子模块没有。`fresh`：内容可能变了，重新比。
    pub(super) fn follow_changes_preview(&mut self, fresh: bool, cx: &mut Context<Self>) {
        let entry = self.changes.selected.as_ref().and_then(|(area, path)| {
            let mut list = self.changes.list(*area).iter();
            Some((*area, list.find(|entry| entry.path == *path)?))
        });
        let ask = entry
            .filter(|(area, entry)| {
                let conflicted = entry.unstaged == Some(Kind::Conflicted);
                !entry.submodule && !(conflicted && *area == Area::Unstaged)
            })
            .map(|(area, entry)| {
                let (from, to) = diff_ends(area, entry);
                let old = entry.orig_path.clone().filter(|_| area == Area::Staged);
                Ask {
                    repo: self.entry.path.clone(),
                    path: entry.path.clone(),
                    old_path: old.unwrap_or_default(),
                    from,
                    to,
                    merge_base: false,
                }
            });
        let was = self.changes.preview.take();
        let had = was.is_some();
        self.changes.preview = self.preview_for(was, Where::Changes, ask, fresh, cx);
        if had != self.changes.preview.is_some() {
            cx.notify();
        }
    }

    /// 右边那个文件的预览的对比（读着下一个文件时，右边还是上一个的）。
    fn shown_preview(&self, cx: &App) -> Option<&Entity<PreviewDiff>> {
        let (view, diff) = (self.changes.preview.as_ref()?, self.changes.diff.as_ref()?);
        (view.read(cx).path() == diff.entry.path).then_some(view)
    }

    /// 右边显示着的预览的对比；看着普通的改动时没有。
    pub(super) fn changes_viewed(&self, cx: &App) -> Option<&Entity<PreviewDiff>> {
        self.shown_preview(cx).filter(|view| view.read(cx).on(cx))
    }

    /// 右边是不是显示着一个文件的改动。
    pub(super) fn changes_showing_diff(&self) -> bool {
        self.changes.diff.is_some()
    }

    pub(super) fn changes_diff(&self) -> Option<&StageDiff> {
        self.changes.diff.as_ref()
    }

    /// 现在是不是用组件库的并排视图在显示。
    pub(super) fn changes_split_showing(&self, cx: &App) -> bool {
        self.split_on(cx)
            && self
                .changes
                .diff
                .as_ref()
                .is_some_and(|diff| diff.editable())
    }

    pub(super) fn changes_split_state(&self) -> Entity<DiffState> {
        self.changes.split.clone()
    }

    pub(super) fn focus_changes_diff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let viewed = self.changes_viewed(cx).map(|view| view.focus_handle(cx));
        let focus = viewed.unwrap_or_else(|| self.changes.diff_focus.clone());
        focus.focus(window, cx);
    }

    /// 改动是不是设成了并排着看（所有标签页共用的设置）。
    fn split_mode(&self, cx: &App) -> bool {
        self.app.read(cx).settings.diff_split
    }

    /// 本地修改里右边的改动区多宽。
    fn changes_diff_width(&self, cx: &App) -> f32 {
        let sizes = self.sizes(cx);
        let vw = f32::from(self.viewport.width);
        match self.stacked_changes() {
            true => vw - sizes.sidebar,
            false => vw - sizes.sidebar - sizes.changes_list,
        }
    }

    /// 本地修改现在真的并排着：设置开着，改动区也够宽（不够宽时暂以上下排显示，见
    /// [`Self::split_fits`]）。
    fn split_on(&self, cx: &App) -> bool {
        self.split_mode(cx) && self.split_fits(self.changes_diff_width(cx))
    }

    /// 窗口宽窄变了，并排和上下排互换：两种看法各记各的选中行，换的时候清掉（同点「并排」按钮）。
    /// 画之前调。
    fn note_split_on(&mut self, cx: &mut Context<Self>) {
        let on = self.split_on(cx);
        if std::mem::replace(&mut self.changes.split_on, on) == on {
            return;
        }
        if let Some(diff) = &mut self.changes.diff {
            diff.select_lines(None);
        }
        self.changes
            .split
            .update(cx, |state, cx| state.set_selected_lines(None, cx));
        self.changes.split_selection = None;
        self.changes.hold_selection = false;
    }

    /// 并排视图显示的内容跟上 `diff`：同一份补丁交给组件库再解析一遍（在后台，大的补丁要好一会儿）。
    /// 不能按行操作的（二进制、有冲突的）不走并排视图。
    fn sync_split_diff(&mut self, cx: &mut Context<Self>) {
        let source = match &self.changes.diff {
            Some(diff) if diff.editable() && self.split_mode(cx) => Some(diff.source().to_vec()),
            _ => None,
        };
        let Some(source) = source else {
            self.changes.split_task = None;
            self.set_split_files(Vec::new(), cx);
            return;
        };
        self.changes.split_task = Some(cx.spawn(async move |this, cx| {
            let parse = {
                let source = source.clone();
                async move {
                    let text = fr_ui::text::decode(&source);
                    DiffFile::parse(&fr_ui::text::expand_patch_tabs(&text)).unwrap_or_default()
                }
            };
            let files = cx.background_spawn(parse).await;
            this.update(cx, |this, cx| {
                // 解析期间换了一份改动：作废，等新的那份
                if (this.changes.diff.as_ref()).is_some_and(|diff| diff.source() == source) {
                    this.set_split_files(files, cx);
                }
            })
            .ok();
        }));
    }

    fn set_split_files(&mut self, files: Vec<DiffFile>, cx: &mut Context<Self>) {
        let whole = self.changes.whole_file;
        self.changes.split.update(cx, |state, cx| {
            // 整个文件：补丁里带的上下文全都显示；否则只留改动附近三行，别的折起来
            state.set_context_lines(if whole { None } else { Some(3) }, cx);
            state.set_files(files, cx);
            state.set_selected_lines(None, cx);
        });
        self.changes.split_selection = None;
        self.changes.hold_selection = false;
        cx.notify();
    }

    /// 切换「显示整个文件」，重读选中文件的改动。
    fn toggle_whole_file(&mut self, cx: &mut Context<Self>) {
        self.changes.whole_file = !self.changes.whole_file;
        self.load_file_diff(cx);
        cx.notify();
    }

    /// 切换并排和上下排（所有标签页共用的设置；提交详情里的改动视图在重画时跟上）。
    /// 在本地修改页打开并排、改动区不够宽时侧栏会自动藏起（见 `layout::auto_hide`），不另提示。
    pub(super) fn toggle_split(&mut self, cx: &mut Context<Self>) {
        self.app.update(cx, |app, cx| {
            app.update_settings(cx, |s| s.diff_split = !s.diff_split)
        });
        // 「仍然并排」只管到下一次点这个按钮
        self.split_forced = false;
        if let Some(diff) = &mut self.changes.diff {
            diff.select_lines(None);
        }
        self.sync_split_diff(cx);
        cx.notify();
    }

    /// 双击文件：暂存或取消暂存。
    fn toggle_file(&mut self, area: Area, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self
            .changes
            .list(area)
            .iter()
            .find(|e| e.path == path)
            .cloned()
        else {
            return;
        };
        match area {
            Area::Unstaged => self.stage_file(&entry, window, cx),
            Area::Staged => self.unstage_file(&entry, window, cx),
        }
    }

    pub(super) fn stage_file(
        &mut self,
        entry: &Entry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 有冲突的文件暂存就是「标记为已解决」：先看文件里还有没有冲突标记，有的话先问（点错了按钮，
        // 带着标记的文件就悄悄进了暂存区，提交以后标记留在仓库里）
        if entry.unstaged == Some(Kind::Conflicted)
            && let Some(channel) = self.channel.clone()
        {
            let (path, repo) = (entry.path.clone(), self.entry.path.clone());
            cx.spawn_in(window, async move |this, cx| {
                let read = super::ext_compare::read_worktree(&channel, &repo, &path).await;
                let marked = read
                    .ok()
                    .map(|bytes| super::merge::has_marker(&String::from_utf8_lossy(&bytes)))
                    // 读不到（另一边删掉了这个文件）：照原来的直接标记
                    .unwrap_or(false);
                this.update_in(cx, |this, window, cx| match marked {
                    false => this.mark_resolved(path, window, cx),
                    true => this.confirm_markers(path, window, cx),
                })
                .ok();
            })
            .detach();
            return;
        }
        let paths = vec![entry.path.clone()];
        self.stage_paths(tr("暂存"), Some(paths), false, window, cx);
    }

    fn mark_resolved(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.stage_paths(tr("标记为已解决"), Some(vec![path]), false, window, cx);
    }

    /// 要标记为已解决的文件里还有冲突标记：说清楚，主按钮是「解决冲突…」，真要标记的点红色的那个。
    fn confirm_markers(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        fr_ui::ui::cancel_pending_tip(window, cx);
        let text = tf!(
            "{path} 标记为已解决后，冲突标记（<<<<<<<、=======、>>>>>>>）将随提交进入仓库。",
            path = path.as_str()
        );
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (resolve_view, mark_view) = (view.clone(), view.clone());
            let (resolve_path, mark_path) = (path.clone(), path.clone());
            // 回车等于不破坏数据的主按钮「解决冲突…」（和别的确认框一个规矩）
            let (enter_view, enter_path) = (view.clone(), path.clone());
            alert
                .title(tr("文件中仍有冲突标记"))
                .description(text.clone())
                .on_ok(move |_, window, cx| {
                    window.close_dialog(cx);
                    enter_view
                        .update(cx, |this, cx| {
                            this.open_merge_editor(enter_path.clone(), window, cx)
                        })
                        .ok();
                    false
                })
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel")
                                .secondary()
                                .label(tr("取消"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("mark-anyway")
                                .label(tr("仍然标记为已解决"))
                                .with_variant(ButtonVariant::Danger)
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    mark_view
                                        .update(cx, |this, cx| {
                                            this.mark_resolved(mark_path.clone(), window, cx)
                                        })
                                        .ok();
                                }),
                        )
                        .child(
                            Button::new("open-merge")
                                .label(tr("解决冲突…"))
                                .primary()
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    resolve_view
                                        .update(cx, |this, cx| {
                                            this.open_merge_editor(resolve_path.clone(), window, cx)
                                        })
                                        .ok();
                                }),
                        ),
                )
        });
    }

    pub(super) fn unstage_file(
        &mut self,
        entry: &Entry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 改名的文件：原路径也要恢复
        let mut paths = vec![entry.path.clone()];
        paths.extend(entry.orig_path.clone());
        self.unstage_paths(Some(paths), window, cx);
    }

    pub(super) fn discard_file(
        &mut self,
        entry: &Entry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let untracked = entry.unstaged == Some(Kind::Untracked);
        let description = if untracked {
            tf!(
                "未跟踪文件 {path} 将被删除。可在通知中撤销。",
                path = entry.path
            )
        } else {
            tf!(
                "将丢弃 {path} 的未暂存改动。可在通知中撤销。",
                path = entry.path
            )
        };
        let paths = vec![entry.path.clone()];
        let (tracked, untracked) = match untracked {
            true => (Vec::new(), paths),
            false => (paths, Vec::new()),
        };
        let text = tf!("已丢弃 {file} 的改动", file = entry.path.as_str());
        let title = tr("丢弃改动？").to_string();
        self.discard_paths(title, description, tracked, untracked, text, window, cx);
    }

    fn stage_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 有冲突的文件不跟着暂存：暂存它等于说「已经解决了」，带着冲突标记提交进去就坏了
        let conflicts = self
            .changes
            .unstaged
            .iter()
            .any(|e| e.unstaged == Some(Kind::Conflicted));
        // 藏起来的未跟踪文件也不跟着暂存：看不见的东西不该被加进去。按设置定，不按列出来的数：列表
        // 最多两万条，藏着的可能都在后面（冲突的 kuaid 全部暂存时自己排除）
        let hide = self.hide_untracked(cx);
        if conflicts {
            // 冲突的在这里就挑出去：交给 stage_files 的要是只剩一个，它会直接 git add，冲突的那个
            // 也就被标成已解决了（只有一个文件冲突时就是这样）
            let (conflicted, mut entries): (Vec<Entry>, Vec<Entry>) = self
                .changes
                .unstaged
                .iter()
                .cloned()
                .partition(|e| e.unstaged == Some(Kind::Conflicted));
            entries.retain(|e| !(hide && e.unstaged == Some(Kind::Untracked)));
            let text = tf!(
                "{skipped} 个冲突文件未暂存，请先解决冲突。",
                skipped = conflicted.len()
            );
            window.push_notification(Notification::warning(text), cx);
            if !entries.is_empty() {
                self.stage_files(entries, window, cx);
            }
            return;
        }
        // 藏起来的未跟踪文件不跟着暂存：只要已跟踪的
        self.stage_paths(tr("暂存"), None, hide, window, cx);
    }

    fn unstage_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.unstage_paths(None, window, cx);
    }

    /// 过滤框里有字时，标题栏那个按钮只作用于列出来的文件：看不见的不该被一起暂存、取消暂存。
    fn apply_shown(&mut self, area: Area, window: &mut Window, cx: &mut Context<Self>) {
        let list = self.changes.list(area);
        let mut entries: Vec<Entry> = self
            .shown_entries(area, cx)
            .into_iter()
            .map(|ix| list[ix].clone())
            .collect();
        match area {
            Area::Unstaged => {
                // 同 `stage_all`：冲突的先挑出去，只剩一个时 stage_files 会直接 git add 把它标成已解决
                let before = entries.len();
                entries.retain(|e| e.unstaged != Some(Kind::Conflicted));
                let skipped = before - entries.len();
                if skipped > 0 {
                    let text = tf!("{skipped} 个冲突文件未暂存，请先解决冲突。", skipped);
                    window.push_notification(Notification::warning(text), cx);
                }
                if !entries.is_empty() {
                    self.stage_files(entries, window, cx);
                }
            }
            Area::Staged => self.unstage_files(entries, window, cx),
        }
    }

    /// 暂存（未暂存一栏）或取消暂存（已暂存一栏）选中的行；给了 `hunk` 就是整块。
    fn apply_selection(
        &mut self,
        hunk: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 忽略空白时显示的补丁和文件对不上，不能拿去暂存
        if self.changes.diff_stale || self.ignore_ws {
            return;
        }
        // 只能整个文件操作的（二进制、冲突、类型改了）不生成补丁
        let Some(diff) = self.changes.diff.as_ref().filter(|diff| diff.editable()) else {
            return;
        };
        let reverse = diff.area == Area::Staged;
        // 选中的只有上下文行：没有要做的
        if diff.patch(reverse, hunk).is_none() {
            return;
        }
        let (label, action) = match reverse {
            true => (tr("取消暂存"), write::ApplyAction::Unstage),
            false => (tr("暂存"), write::ApplyAction::Stage),
        };
        let Some(apply) = diff.apply(action, hunk) else {
            return;
        };
        let ask = WriteAsk::new(&self.entry.path, Write::Apply(apply));
        self.run_write(label, ask, window, cx, |_, _, _, _| {});
    }

    /// 改动行上的小按钮：只选中这一行，暂存（已暂存一栏是取消暂存）。
    fn apply_one_line(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(diff) = &mut self.changes.diff {
            diff.press(row, false, false, 1);
            diff.dragging = false;
        }
        self.apply_selection(None, window, cx);
    }

    /// 丢弃工作区里选中的行；给了 `hunk` 就是整块。先确认。
    fn discard_selection(
        &mut self,
        hunk: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.changes.diff_stale || self.ignore_ws {
            return;
        }
        let Some(diff) = self.changes.diff.as_ref().filter(|diff| diff.editable()) else {
            return;
        };
        if diff.area != Area::Unstaged {
            return;
        }
        if diff.patch(true, hunk).is_none() {
            return;
        }
        let Some(apply) = diff.apply(write::ApplyAction::Discard, hunk) else {
            return;
        };
        let count = match hunk {
            Some(h) => diff.hunk_changed_count(h),
            None => diff.selected_count(),
        };
        let description = tf!(
            "将从工作区丢弃 {path} 的 {count} 行改动。可在通知中撤销。",
            path = diff.entry.path,
            count
        );
        // 补丁是按现在这份改动生成的：确认框开着的这一会儿改动变了（刷新、在外面改了文件），不能
        // 拿它去丢弃，行号对不上可能丢到别的地方
        let (area, path, source) = (diff.area, diff.entry.path.clone(), diff.source.clone());
        self.confirm_discard(
            tr("丢弃改动？"),
            description,
            window,
            cx,
            move |this, window, cx| {
                let same = !this.changes.diff_stale
                    && this
                        .changes
                        .diff
                        .as_ref()
                        .is_some_and(|diff| diff.same_source(area, &path, &source));
                if !same {
                    let text = tr("改动已变化，请重新选择要丢弃的行。");
                    window.push_notification(Notification::warning(text), cx);
                    return;
                }
                let text = tf!(
                    "已丢弃 {path} 中的 {count} 行改动",
                    path = path.as_str(),
                    count
                );
                // 改动在这之后又变了的，kuaid 按 `rev` 认出来，不做
                let ask = WriteAsk::new(&this.entry.path, Write::Apply(apply.clone()));
                this.write_with_undo(tr("丢弃"), ask, text, None, window, cx);
            },
        );
    }

    fn press_diff_row(
        &mut self,
        row: usize,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.changes.diff_focus.focus(window, cx);
        let Some(diff) = &mut self.changes.diff else {
            return;
        };
        diff.press(
            row,
            event.modifiers.shift,
            event.modifiers.control,
            event.click_count,
        );
        cx.notify();
    }

    fn drag_diff_row(&mut self, row: usize, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(diff) = &mut self.changes.diff else {
            return;
        };
        if !diff.dragging {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            diff.dragging = false;
            return;
        }
        if diff.drag_to(row) {
            cx.notify();
        }
    }

    fn end_diff_drag(&mut self) {
        if let Some(diff) = &mut self.changes.diff {
            diff.dragging = false;
        }
    }

    /// 勾选「修改上次提交」：说明是空的就填上上次提交的说明。
    fn set_amend(&mut self, checked: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.changes.amend = checked;
        self.changes.amend_pushed.clear();
        self.changes.amend_pushed_task = None;
        // 上次提交已经推送过的，提交框下面提醒：修改后要强制推送
        if checked && let Some(channel) = self.channel.clone() {
            let request = channel.repo_branches_containing(&self.entry.path, "HEAD", true);
            self.changes.amend_pushed_task = Some(cx.spawn(async move |this, cx| {
                let Ok(remotes) = request.await else {
                    return;
                };
                this.update(cx, |this, cx| {
                    if this.changes.amend {
                        this.changes.amend_pushed = remotes;
                        cx.notify();
                    }
                })
                .ok();
            }));
        }
        let current = self.changes.message.read(cx).value().to_string();
        if checked {
            if current.trim().is_empty()
                && let Some(channel) = self.channel.clone()
            {
                let request = channel.repo_commits(&fr_core::repo::CommitAsk {
                    repo: self.entry.path.clone(),
                    ids: vec!["HEAD".into()],
                    ..Default::default()
                });
                self.changes.amend_task = Some(cx.spawn_in(window, async move |this, cx| {
                    let Some(head) = request.await.ok().and_then(|list| list.into_iter().next())
                    else {
                        return;
                    };
                    let text = head.message.trim_end().to_string();
                    this.update_in(cx, |this, window, cx| {
                        let empty = this.changes.message.read(cx).value().trim().is_empty();
                        if this.changes.amend && empty {
                            this.changes
                                .message
                                .update(cx, |m, cx| m.set_value(text.clone(), window, cx));
                            this.changes.amend_message = Some(text);
                        }
                    })
                    .ok();
                }));
            }
        } else if self.changes.amend_message.as_deref() == Some(current.as_str()) {
            self.changes
                .message
                .update(cx, |m, cx| m.set_value("", window, cx));
            self.changes.amend_message = None;
        }
        cx.notify();
    }

    pub(super) fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_then(false, false, window, cx);
    }

    /// 提交；`push` 为真时提交成功后接着推送，`no_verify` 为真时这一次不运行 pre-commit、
    /// commit-msg 钩子。
    pub(super) fn commit_then(
        &mut self,
        push: bool,
        no_verify: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.op.is_some() || self.writer.busy() {
            return;
        }
        // 提交期间用户可能接着打字：记下交出去的原文，成功后内容没变才清空
        let sent = self.changes.message.read(cx).value().to_string();
        let message = sent.trim().to_string();
        if message.is_empty() {
            window.push_notification(Notification::warning(tr("请先填写提交说明")), cx);
            return;
        }
        let amend = self.changes.amend;
        if !amend && self.changes.staged.is_empty() {
            window.push_notification(Notification::warning(tr("没有已暂存的改动")), cx);
            return;
        }
        // 提交的是主机上暂存区里那一份：在别处又暂存、取消暂存了（agent 在终端里 git add），
        // 和这里列着、审过的不一样，kuaid 不提交（写前核对）。提交说明照旧留着
        let Some(staged) = self
            .status
            .as_ref()
            .map(|status| write::staged_digest(status.head.as_deref(), status.entries.iter()))
        else {
            return;
        };
        let Some(channel) = self.channel.clone() else {
            return;
        };
        let repo = self.entry.path.clone();
        // 修改上次提交：它已经推送过的，先确认（按钮和 Ctrl+Enter 都走这里）。提交框下面的提醒
        // 要等异步读到才出来，点得快的时候看不到
        let pushed = amend.then(|| channel.repo_branches_containing(&repo, "HEAD", true));
        cx.spawn_in(window, async move |this, cx| {
            let remotes = match pushed {
                Some(request) => request.await.unwrap_or_default(),
                None => Vec::new(),
            };
            this.update_in(cx, |this, window, cx| match () {
                _ if !remotes.is_empty() => {
                    let head = this
                        .status
                        .as_ref()
                        .and_then(|status| status.head.clone())
                        .unwrap_or_default();
                    let description = tf!(
                        "上次提交 {head} 已推送到 {remotes}。修改后需要强制推送；其他人如已基于它继续提交，将与修改后的提交分叉。",
                        head = &head[..head.len().min(8)],
                        remotes = remotes.join(tr("、"))
                    );
                    let (sent, message, staged) = (sent.clone(), message.clone(), staged.clone());
                    this.confirm_plain(
                        tr("修改已推送的提交？"),
                        description,
                        tr("修改提交"),
                        window,
                        cx,
                        move |this, window, cx| {
                            let commit = super::hooks::Commit {
                                push,
                                amend,
                                no_verify,
                                sent: sent.clone(),
                                message: message.clone(),
                                staged: staged.clone(),
                            };
                            this.commit_now(commit, window, cx)
                        },
                    );
                }
                _ => {
                    let commit = super::hooks::Commit {
                        push,
                        amend,
                        no_verify,
                        sent,
                        message,
                        staged,
                    };
                    this.commit_now(commit, window, cx)
                }
            })
            .ok();
        })
        .detach();
    }

    /// 真的提交。钩子可能跑很久，输出边做边显示在底部的「输出」里（工具栏的进度点开看）。
    pub(super) fn commit_now(
        &mut self,
        commit: super::hooks::Commit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let super::hooks::Commit {
            push,
            amend,
            no_verify,
            sent,
            message,
            staged,
        } = commit.clone();
        let label = if amend {
            tr("修改提交")
        } else {
            tr("提交")
        };
        let used = message.clone();
        let write = Write::Commit(write::Commit {
            message,
            amend,
            no_verify,
        });
        let expect = write::Expect {
            staged: Some(staged),
            ..Default::default()
        };
        let ask = WriteAsk::new(&self.entry.path, write).expect(expect);
        // 修改上次提交做完能撤销：回到修改前的那个提交，补进去的改动留在暂存区
        let point = amend
            .then(|| self.undo_point())
            .flatten()
            .map(|point| point.soft());
        self.run_write_with(
            label,
            ask,
            window,
            cx,
            Box::new(move |this, result, window, cx| {
                let data = match result {
                    Ok(data) => data,
                    // 没设置作者（名称、邮箱）时直接弹出设置框；git 的报错会随主机的语言翻译，
                    // 不按文字认，再问一次 git 当前的作者。再看是不是钩子没通过
                    Err(detail) => {
                        return this.after_commit_failure(label, detail, commit, window, cx);
                    }
                };
                if point.is_some() {
                    let text = tr("已修改上次提交");
                    this.notify_written(text, point, data.as_ref(), window, cx);
                }
                // 记下这条说明，下次可以从「最近用过的」里再拿
                let entry = this.entry.clone();
                this.app.update(cx, |app, cx| {
                    app.edit_memo(&entry, cx, |memo| memo.remember_message(&used))
                });
                this.writer.stop();
                let unchanged = this.changes.message.read(cx).value().as_ref() == sent.as_str();
                if unchanged {
                    this.changes.clear_message(window, cx);
                } else {
                    // 说明在提交期间又改过：留着，只把「修改上次提交」取消掉
                    this.changes.amend = false;
                    this.changes.amend_message = None;
                    this.changes.amend_pushed.clear();
                }
                // 到这里提交这个操作已经结束了，可以接着做下一个
                if push {
                    this.push(window, cx);
                }
            }),
        );
    }

    /// 提交失败：先看是不是没设置作者，是就弹出设置框（提交说明还在，设好再提交）；再看是不是钩子
    /// 没通过（见 [`super::hooks`]）；都不是照常报错，带「查看输出」。
    fn after_commit_failure(
        &mut self,
        label: &'static str,
        detail: String,
        commit: super::hooks::Commit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(channel) = self.channel.clone() else {
            return super::ops::failure(window, cx, label, detail);
        };
        let request = channel.repo_ident(&self.entry.path);
        // 已经跳过钩子了还失败，就不是钩子的事
        let hooks = match commit.no_verify {
            true => Task::ready(Vec::new()),
            false => self.commit_hooks(cx),
        };
        cx.spawn_in(window, async move |this, cx| {
            let missing = matches!(request.await, Ok(None));
            let hooks = hooks.await;
            this.update_in(cx, |this, window, cx| {
                if missing {
                    this.changes.author = Some(None);
                    let note = tr("提交失败：未设置作者。请填写名称和邮箱；提交说明已保留。");
                    this.author_dialog(Some(note), window, cx);
                } else if !hooks.is_empty() && !commit_failed_without_hook(&detail) {
                    this.hook_failed(hooks, commit, window, cx);
                } else {
                    this.failure(label, detail, window, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 读提交用的作者（kuaid 的 `repo.ident`：和提交时是同一套规则）。连接出错时不改，等下次再读。
    pub(super) fn load_author(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.channel.clone() else {
            return;
        };
        let request = channel.repo_ident(&self.entry.path);
        self.changes.author_task = Some(cx.spawn(async move |this, cx| {
            let Ok(author) = request.await else {
                return;
            };
            let author = author.map(|ident| (ident.name, ident.email));
            this.update(cx, |this, cx| {
                this.changes.author = Some(author);
                cx.notify();
            })
            .ok();
        }));
    }

    /// 合并停下来（有冲突）时，把 git 准备好的合并说明（`MERGE_MSG`，去掉 `#` 开头的注释行）填进
    /// 提交说明框，框里已经有字就不动。「提交合并」用的是框里的说明（见 `continue_in_progress`），
    /// 这样看得见、能改；原来框是空的，一点就用默认说明提交了。
    pub(super) fn prefill_merge_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.changes.message_text(cx).is_empty() {
            return;
        }
        let Some(channel) = self.channel.clone() else {
            return;
        };
        let repo = self.entry.path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let message = channel.repo_op_message(&repo).await.ok()??;
            this.update_in(cx, |this, window, cx| {
                if !message.is_empty() && this.changes.message_text(cx).is_empty() {
                    let message = message.clone();
                    this.changes
                        .message
                        .update(cx, |input, cx| input.set_value(message, window, cx));
                }
            })
            .ok()
        })
        .detach();
    }

    /// 设置提交作者：默认只写这个仓库的配置，勾选后写主机上的全局配置。`note` 是对话框下面那行说明。
    pub(super) fn author_dialog(
        &mut self,
        note: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (name, email) = self.changes.author.clone().flatten().unwrap_or_default();
        // 这台主机上还没设过作者（全局的也没有，`git var` 认不出来）：默认写全局配置，换个仓库不用
        // 再设一次；已经有作者、来改的，默认还是只改这个仓库
        let unset = matches!(self.changes.author, Some(None));
        let ask = super::dialogs::Ask {
            title: tr("设置提交作者").into(),
            placeholder: tr("名称").into(),
            value: name,
            second: Some(tr("邮箱").into()),
            second_value: email,
            hint: note
                .unwrap_or(tr("勾选后写入主机全局配置，否则仅用于此仓库。"))
                .into(),
            ok: tr("保存"),
            checks: vec![(tr("用于该主机上的所有仓库").into(), unset)],
            validate: Some(Box::new(|_, answer| {
                answer
                    .second
                    .is_empty()
                    .then(|| tr("请填写邮箱").to_string())
            })),
            ..Default::default()
        };
        self.ask(ask, window, cx, |this, answer, window, cx| {
            let ident = write::IdentSet {
                name: answer.text,
                email: answer.second,
                global: answer.checks.first().copied().unwrap_or(false),
            };
            let ask = WriteAsk::new(&this.entry.path, Write::IdentSet(ident));
            this.run_write(
                tr("设置提交作者"),
                ask,
                window,
                cx,
                |this, _, _, cx| this.load_author(cx),
            );
        });
    }

    /// 最近用过的提交说明（新的在前）。
    fn recent_messages(&self, cx: &App) -> Vec<String> {
        self.app
            .read(cx)
            .settings
            .memo(&self.entry)
            .map(|memo| memo.recent_messages.clone())
            .unwrap_or_default()
    }

    /// 把一条用过的说明放进说明框。
    fn use_message(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.changes
            .message
            .update(cx, |m, cx| m.set_value(text, window, cx));
        self.changes.amend_message = None;
        cx.notify();
    }

    /// 提交说明的草稿，关标签页时由工作区取走，再打开这个仓库时放回来。
    pub fn draft(&self, cx: &App) -> String {
        self.changes.message.read(cx).value().to_string()
    }

    pub fn set_draft(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.changes
            .message
            .update(cx, |m, cx| m.set_value(text, window, cx));
    }

    /// 换了界面语言：提交说明框里的提示文字要重新设一遍。
    pub(super) fn retranslate_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.changes.placeholder = SharedString::default();
        self.sync_commit_placeholder(window, cx);
        self.changes.filter.update(cx, |state, cx| {
            state.set_placeholder(tr("过滤文件…"), window, cx)
        });
    }

    /// 提交说明框的提示文字按框的宽度换长短：输入框里的提示不折行，窄窗口里放不下会从字的中间截断。
    pub(super) fn sync_commit_placeholder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sizes = self.sizes(cx);
        let width = match self.stacked_changes() {
            true => f32::from(self.content_viewport().width) - sizes.sidebar,
            false => sizes.changes_list,
        };
        let compact = self.compact_commit() && !self.changes.commit_expanded;
        // 能放字的宽度：提交框两边的留白、输入框的内边距；收成一行时还有提交、展开两个按钮
        let room = width - if compact { 180. } else { 44. };
        let long = tr("提交说明（首行为标题）");
        let short = tr("提交说明");
        let text: SharedString = match placeholder_width(long) <= room {
            true => long,
            false => short,
        }
        .into();
        if self.changes.placeholder == text {
            return;
        }
        self.changes.placeholder = text.clone();
        self.changes
            .message
            .update(cx, |state, cx| state.set_placeholder(text, window, cx));
    }

    pub(super) fn render_changes(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = colors(cx);
        let list_width = self.sizes(cx).changes_list;
        // 一个改动都没有：左边说一声，右边不画
        let clean = self.changes.unstaged.is_empty() && self.changes.staged.is_empty();
        let list = v_flex()
            .relative()
            .when(!clean, |list| list.child(self.render_list_bar(cx)))
            .children(match clean {
                true => vec![self.render_clean(cx)],
                false => self.render_lists(c, cx),
            })
            .child(self.render_commit_box(c, window, cx));
        let page = div()
            .size_full()
            .track_focus(&self.changes.focus)
            .on_key_down(cx.listener(Self::changes_key))
            // 把补丁文件拖到这里：打开应用补丁的对话框
            .drag_over::<ExternalPaths>(|style, _, _, _| style)
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.drop_patch(paths, window, cx)
            }));
        // 窗口很窄：文件列表在上（约占一半高），改动在下
        if self.stacked_changes() {
            return page
                .flex()
                .flex_col()
                .child(match clean {
                    true => list.flex_1().min_h_0(),
                    false => list.h(relative(0.46)).flex_none(),
                })
                .when(!clean, |page| {
                    page.child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .px(px(super::SHEET_GAP))
                            .pb(px(super::SHEET_GAP))
                            .child(self.render_stage_diff(c, cx)),
                    )
                })
                .into_any_element();
        }
        page.flex()
            .child(
                list.w(px(list_width))
                    .flex_none()
                    .h_full()
                    // 右边是分隔条：文件名太长看不全时把列表拉宽
                    .child(self.split_handle(Split::ChangesList, cx)),
            )
            .when(!clean, |page| {
                page.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .pr(px(super::SHEET_GAP))
                        .pb(px(super::SHEET_GAP))
                        .child(self.render_stage_diff(c, cx)),
                )
            })
            .into_any_element()
    }

    /// 没有改动：说一声，有贮藏的给「弹出最近的贮藏」。
    fn render_clean(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let unborn = self.status.as_ref().is_some_and(|s| s.head.is_none());
        let latest = self
            .refs
            .stashes
            .first()
            .map(|stash| stash.selector.clone());
        v_flex()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .text_size(ui::text_px(13.5))
            .text_color(muted)
            .child(ui::empty_mark(Icon::new(IconName::Check).size(px(26.)), cx))
            // 新仓库也落在这里（还没有提交）
            .child(match unborn {
                true => tr("暂无提交"),
                false => tr("工作区无改动"),
            })
            .when_some(latest, |body, latest| {
                body.child(
                    ui::note_button(
                        Button::new("clean-stash-pop").secondary(),
                        tr("弹出最近的贮藏"),
                    )
                    .disabled(self.op.is_some())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.stash_pop(latest.clone(), window, cx)
                    })),
                )
            })
            .into_any_element()
    }

    /// 文件列表：分栏是未暂存、已暂存两个（下面空出来的给提交框让地方），单列表是一个。
    fn render_lists(&mut self, c: Colors, cx: &mut Context<Self>) -> Vec<AnyElement> {
        match self.single_list_on(cx) {
            true => vec![self.render_single_section(c, cx)],
            false => vec![
                self.render_file_section(Area::Unstaged, c, cx),
                self.render_file_section(Area::Staged, c, cx),
                div().flex_1().into_any_element(),
            ],
        }
    }

    /// 文件列表上面一行：单列表最前面是全选方框，「更改 N」，过滤，「⋯」（列表或目录树、已暂存单独列出、
    /// 隐藏未跟踪的文件，全部暂存、丢弃、贮藏，补丁）。过滤开着时框占「更改 N」的位置。
    fn render_list_bar(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let single = self.single_list_on(cx);
        let open = self.changes.filter_open;
        let (total, staged) = match single {
            true => self.single_counts(cx),
            false => (
                self.shown_entries(Area::Unstaged, cx).len()
                    + self.shown_entries(Area::Staged, cx).len(),
                0,
            ),
        };
        let count: SharedString = match staged {
            0 => total.to_string().into(),
            n => tf!("{n}/{total} 已暂存", n, total).into(),
        };
        let picked = match single {
            true => self.changes.multi.len(),
            false => 0,
        };
        let head = match open {
            true => div()
                .flex_1()
                .min_w_0()
                .child(ui::filter_field(&self.changes.filter, cx).h(px(28.)))
                .into_any_element(),
            false => h_flex()
                .flex_1()
                .min_w_0()
                .gap(px(9.))
                .child(
                    div()
                        .flex_none()
                        .font_weight(FontWeight::MEDIUM)
                        .child(tr("更改")),
                )
                .child(
                    ui::clipped("changes-count", count)
                        .flex_shrink(1.)
                        .text_size(ui::text_px(12.))
                        .text_color(muted),
                )
                .into_any_element(),
        };
        h_flex()
            .flex_none()
            .h(px(40.))
            .pl(px(18.))
            .pr(px(10.))
            .gap(px(9.))
            .text_size(ui::text_px(13.))
            .children(single.then(|| self.render_single_all(cx)))
            .child(head)
            .when(picked > 1, |bar| {
                bar.child(
                    ui::note_button(Button::new("single-picked-discard").ghost(), tr("丢弃…"))
                        .disabled(self.op.is_some())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.discard_single_picked(window, cx)
                        })),
                )
            })
            .child(
                h_flex()
                    .flex_none()
                    .child(
                        ui::head_button("changes-filter", IconName::ListFilter, open, cx)
                            .tooltip(|window, cx| ui::tip(tr("过滤文件"), window, cx))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_file_filter(window, cx)
                            })),
                    )
                    .child(super::more_tools("changes-view", self.list_menu(cx))),
            )
            .into_any_element()
    }

    /// 打开、收起过滤框；收起时清掉里面的字。
    fn toggle_file_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.changes.filter_open = !self.changes.filter_open;
        let filter = self.changes.filter.clone();
        match self.changes.filter_open {
            true => filter.update(cx, |filter, cx| filter.focus(window, cx)),
            false => {
                filter.update(cx, |filter, cx| filter.set_value("", window, cx));
                self.changes.focus.focus(window, cx);
            }
        }
        cx.notify();
    }

    /// 文件列表的「⋯」。
    fn list_menu(&self, cx: &mut Context<Self>) -> super::menus::MenuFn {
        let tree = self.app.read(cx).settings.file_tree;
        let hide = self.hide_untracked(cx);
        let single = self.single_list_on(cx);
        let idle = self.op.is_none();
        let has_unstaged = !self.changes.unstaged.is_empty();
        let view = cx.entity().downgrade();
        let patch = Rc::new(self.patch_menu(cx));
        Box::new(move |menu, window, cx| {
            type Run = fn(&mut RepoView, &mut Window, &mut Context<RepoView>);
            let item = |label: &'static str, run: Run| {
                let view = view.clone();
                PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    view.update(cx, |this, cx| run(this, window, cx)).ok();
                })
            };
            let patch = patch.clone();
            menu.item(
                item(tr("目录树"), |this, _, cx| {
                    let on = !this.app.read(cx).settings.file_tree;
                    this.app
                        .update(cx, |app, cx| app.update_settings(cx, |s| s.file_tree = on));
                    cx.notify();
                })
                .checked(tree),
            )
            .item(
                item(tr("已暂存单独列出"), |this, _, cx| {
                    let single = this.single_list_on(cx);
                    this.set_single_list(!single, cx)
                })
                .checked(!single),
            )
            .item(
                item(tr("隐藏未跟踪的文件"), |this, _, cx| {
                    let hide = this.hide_untracked(cx);
                    this.app.update(cx, |app, cx| {
                        app.update_settings(cx, |s| s.hide_untracked = !hide)
                    });
                    this.hide_untracked_changed(cx)
                })
                .checked(hide),
            )
            .separator()
            .item(
                item(tr("全部暂存"), |this, window, cx| {
                    this.stage_all(window, cx)
                })
                .disabled(!idle || !has_unstaged),
            )
            .item(
                item(tr("全部丢弃…"), |this, window, cx| {
                    this.discard_shown(window, cx)
                })
                .disabled(!idle || !has_unstaged),
            )
            .item(
                item(tr("贮藏…"), |this, window, cx| {
                    this.stash_dialog(window, cx)
                })
                .disabled(!idle),
            )
            .separator()
            .submenu(tr("补丁"), window, cx, move |menu, window, cx| {
                patch(menu, window, cx)
            })
        })
    }

    /// 丢弃列出来的全部未暂存的改动（冲突的不动），先问。
    fn discard_shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entries: Vec<Entry> = (self.shown_entries(Area::Unstaged, cx).into_iter())
            .filter_map(|ix| self.changes.unstaged.get(ix).cloned())
            .filter(|entry| entry.unstaged != Some(Kind::Conflicted))
            .collect();
        if !entries.is_empty() {
            self.discard_files(entries, window, cx);
        }
    }

    /// 切换了「隐藏未跟踪的文件」：选中的文件要是被藏起来了，换一个。
    fn hide_untracked_changed(&mut self, cx: &mut Context<Self>) {
        self.changes.multi.clear();
        let gone = match &self.changes.selected {
            Some((area, _)) => !self
                .shown_entries(*area, cx)
                .contains(&self.changes.selected_ix),
            None => true,
        };
        if gone && self.hide_untracked(cx) {
            self.changes.selected = None;
            self.changes.diff = None;
            self.select_first_file(cx);
        }
        cx.notify();
    }

    fn render_file_section(&mut self, area: Area, c: Colors, cx: &mut Context<Self>) -> AnyElement {
        let total = self.changes.list(area).len();
        let count = self.shown_entries(area, cx).len();
        let hidden = match area {
            Area::Unstaged => self.hidden_untracked(cx),
            Area::Staged => 0,
        };
        let rows = Rc::new(self.changes_rows(area, cx));
        let picked = self.changes.multi_count(area);
        let busy = self.op.is_some();
        // 过滤框里有字：按钮只作用于列出来的文件，名字写明是几个
        let filtering = !self.changes.filter.read(cx).value().trim().is_empty();
        let (title, action, empty, id): (_, SharedString, _, _) = match area {
            Area::Unstaged => (
                tr("未暂存"),
                match filtering {
                    true => tf!("暂存匹配的 {count} 项", count).into(),
                    false => tr("全部暂存").into(),
                },
                tr("工作区无改动"),
                "unstaged",
            ),
            Area::Staged => (
                tr("已暂存"),
                match filtering {
                    true => tf!("取消暂存匹配的 {count} 项", count).into(),
                    false => tr("全部取消暂存").into(),
                },
                tr("暂无已暂存的改动"),
                "staged",
            ),
        };
        let scroll = match area {
            Area::Unstaged => self.changes.unstaged_scroll.clone(),
            Area::Staged => self.changes.staged_scroll.clone(),
        };
        let listed = rows.len();
        let body = if count == 0 {
            // 有文件、只是都没列出来：过滤掉了，或者全是藏起来的未跟踪文件（下面另有一行说明）
            let text = match (total, total == hidden) {
                (0, _) => empty,
                (_, true) => "",
                (_, false) => tr("没有匹配的文件"),
            };
            div()
                .px(px(18.))
                .py(px(6.))
                .text_size(ui::text_px(13.))
                .text_color(c.muted)
                .child(text)
                .into_any_element()
        } else {
            let rows = rows.clone();
            uniform_list(
                id,
                rows.len(),
                cx.processor(move |this, range: Range<usize>, _window, cx| {
                    this.render_file_rows(area, &rows, range, c, cx)
                }),
            )
            .track_scroll(&scroll)
            .size_full()
            .into_any_element()
        };
        // 藏起来了未跟踪的文件：列表下面说一声，旁边可以直接显示回来
        let hidden_note = (hidden > 0).then(|| {
            h_flex()
                .flex_none()
                .h(px(26.))
                .px(px(18.))
                .gap_2()
                .text_size(ui::text_px(12.))
                .text_color(c.muted)
                .child(
                    ui::clipped(
                        "hidden-untracked",
                        tf!("已隐藏 {n} 个未跟踪的文件", n = hidden),
                    )
                    .flex_shrink(1.),
                )
                .child(
                    ui::link_text("show-untracked", tr("显示"), cx).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.app.update(cx, |app, cx| {
                                app.update_settings(cx, |s| s.hide_untracked = false)
                            });
                            this.hide_untracked_changed(cx);
                        },
                    )),
                )
        });
        let (rows_height, rows_min) = match count {
            0 => (None, 0.),
            _ => (
                Some(listed as f32 * FILE_ROW_HEIGHT),
                listed.min(3) as f32 * FILE_ROW_HEIGHT,
            ),
        };
        let top = if area == Area::Staged { 10. } else { 0. };
        let note = if hidden > 0 { 26. } else { 0. };
        let body = match rows_height {
            Some(height) => div()
                .h(px(height))
                .min_h(px(rows_min))
                .flex_shrink(1.)
                .child(body),
            None => div().flex_none().child(body),
        };
        v_flex()
            .flex_shrink(1.)
            .min_h(px(top + 30. + rows_min + note))
            .pt(px(top))
            // 标题、个数，右边是对整组的操作
            .child(
                h_flex()
                    .h(px(30.))
                    .flex_none()
                    .pl(px(18.))
                    .pr(px(10.))
                    .gap(px(6.))
                    .text_size(ui::text_px(12.))
                    .text_color(c.muted)
                    .child(title)
                    .child(count.to_string())
                    .child(div().flex_1())
                    .when(picked > 1, |bar| {
                        let label = match area {
                            Area::Unstaged => tf!("暂存选中的 {picked} 项", picked),
                            Area::Staged => tf!("取消暂存选中的 {picked} 项", picked),
                        };
                        bar.child(
                            Button::new(SharedString::from(format!("{id}-picked")))
                                .secondary()
                                .xsmall()
                                .label(label)
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_selected_files(window, cx)
                                })),
                        )
                        .when(area == Area::Unstaged, |bar| {
                            bar.child(
                                Button::new("unstaged-picked-discard")
                                    .xsmall()
                                    .ghost()
                                    .label(tr("丢弃…"))
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.discard_selected_files(window, cx)
                                    })),
                            )
                        })
                    })
                    .when(picked <= 1, |bar| {
                        bar.child(
                            Button::new(SharedString::from(format!("{id}-all")))
                                .xsmall()
                                .ghost()
                                .label(action)
                                .disabled(busy || count == 0)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    match (area, filtering) {
                                        (_, true) => this.apply_shown(area, window, cx),
                                        (Area::Unstaged, false) => this.stage_all(window, cx),
                                        (Area::Staged, false) => this.unstage_all(window, cx),
                                    }
                                })),
                        )
                    }),
            )
            .child(body)
            .children(hidden_note)
            .into_any_element()
    }

    fn render_file_rows(
        &mut self,
        area: Area,
        rows: &[ListRow],
        range: Range<usize>,
        c: Colors,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let counts = self.note_counts(cx);
        let list = self.changes.list(area);
        let selected = self.changes.selected.clone();
        let multi = self.changes.multi_count(area) > 1;
        let tree = self.app.read(cx).settings.file_tree;
        let idle = self.op.is_none();
        range
            .filter_map(|row_ix| {
                let (ix, depth) = match rows.get(row_ix)? {
                    ListRow::File { index, depth } => (*index, *depth),
                    ListRow::Dir {
                        path,
                        label,
                        depth,
                        files,
                        open,
                    } => {
                        let key = fold_key(area, path);
                        let cells = file_tree::dir_cells(
                            ("change-dir-name", row_ix),
                            label,
                            path,
                            *files,
                            *open,
                            cx,
                        );
                        let row = file_row(("change-dir", row_ix), *depth, Tint::Plain, c)
                            .children(cells)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.changes.focus.focus(window, cx);
                                if !this.changes.folded.remove(&key) {
                                    this.changes.folded.insert(key.clone());
                                }
                                this.keep_selection_visible(cx);
                                cx.notify();
                            }));
                        return Some(row_slot(row));
                    }
                };
                let entry = list.get(ix)?;
                let kind = match area {
                    Area::Unstaged => entry.unstaged,
                    Area::Staged => entry.staged,
                }?;
                let is_primary = selected
                    .as_ref()
                    .is_some_and(|(a, p)| *a == area && *p == entry.path);
                let in_multi = multi && self.changes.multi.contains(&entry.path);
                // 右边显示的是哪个文件：多选时它的底色深一档
                let tint = match (is_primary, in_multi) {
                    (true, _) => Tint::Current,
                    (false, true) => Tint::Picked,
                    (false, false) => Tint::Plain,
                };
                let conflict = kind == Kind::Conflicted;
                let toggle = entry.clone();
                let check_tip = match (area, conflict) {
                    (Area::Staged, _) => tr("取消暂存此文件"),
                    (Area::Unstaged, true) => tr("标记为已解决"),
                    (Area::Unstaged, false) => tr("暂存此文件"),
                };
                let path = entry.path.clone();
                let menu = if in_multi {
                    self.multi_file_menu(area, cx)
                } else {
                    self.file_menu(area, entry, cx)
                };
                let menu_path = entry.path.clone();
                Some(row_slot(
                    file_row(("change-file", row_ix), depth, tint, c)
                        .test_support()
                        // 点右键先选中这个文件；点在多选的文件上就保持多选
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, _, window, cx| {
                                if !in_multi {
                                    this.click_file(
                                        area,
                                        menu_path.clone(),
                                        ix,
                                        Modifiers::default(),
                                        window,
                                        cx,
                                    );
                                }
                            }),
                        )
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            if event.click_count() >= 2 {
                                this.toggle_file(area, &path, window, cx);
                            } else {
                                this.click_file(
                                    area,
                                    path.clone(),
                                    ix,
                                    event.modifiers(),
                                    window,
                                    cx,
                                );
                            }
                        }))
                        .child(
                            ui::check_box(
                                ("change-check", row_ix),
                                Some(area == Area::Staged),
                                idle,
                                cx,
                            )
                            .tooltip(move |window, cx| ui::tip(check_tip, window, cx))
                            .when(idle, |el| {
                                el.on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    // 点在多选里的文件上：一起做；否则只管这一个
                                    match (in_multi, area) {
                                        (true, _) => this.toggle_selected_files(window, cx),
                                        (_, Area::Unstaged) => this.stage_file(&toggle, window, cx),
                                        (_, Area::Staged) => this.unstage_file(&toggle, window, cx),
                                    }
                                }))
                            }),
                        )
                        .child(file_tree::file_name(
                            ("change-name", row_ix),
                            &entry.path,
                            renamed(entry),
                            tree,
                            cx,
                        ))
                        .children(
                            (counts.get(&entry.path))
                                .filter(|_| area == Area::Unstaged || entry.unstaged.is_none())
                                .map(|n| notes_view::note_badge(*n, c)),
                        )
                        .child(file_tree::kind_mark(kind.letter(), conflict, cx))
                        .context_menu(menu),
                ))
            })
            .collect()
    }

    fn render_commit_box(
        &mut self,
        c: Colors,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let busy = self.op.is_some();
        let amend = self.changes.amend;
        let staged = self.changes.staged.len();
        let committing = self
            .op
            .as_deref()
            .is_some_and(|op| op == tr("提交") || op == tr("修改提交"));
        let view = cx.entity().downgrade();
        // 不在任何分支上（分离的 HEAD）：变基、挑拣这些进行中的操作也会这样，那时不提醒
        let detached = self.in_progress.is_none()
            && self
                .status
                .as_ref()
                .is_some_and(|status| status.branch.is_none() && status.head.is_some());
        let label: SharedString = match (amend, staged) {
            (true, _) => tr("修改提交").into(),
            (false, 0) => tr("提交").into(),
            (false, n) => tf!("提交（{n}）", n).into(),
        };
        let recent = self.recent_messages(cx);
        let recent_view = view.clone();
        self.sync_writer(cx);
        let look = self.writing_look(amend || staged > 0, cx);
        let writing = look.busy;
        let can_commit = !busy && !writing && (amend || staged > 0);
        let detached_note = detached.then(|| {
            let head = self
                .status
                .as_ref()
                .and_then(|status| status.head.as_deref())
                .unwrap_or_default();
            let text = tf!(
                "分离的 HEAD（{head}）。在此提交后切换分支，新提交将不属于任何分支。",
                head = &head[..head.len().min(8)]
            );
            let button = Button::new("detached-new-branch")
                .secondary()
                .xsmall()
                .label(tr("新建分支…"))
                .on_click(cx.listener(|this, _, window, cx| this.new_branch_dialog(window, cx)));
            let action = h_flex().gap_2().child(button).child(
                div()
                    .text_xs()
                    .text_color(c.muted)
                    .child(tr("提交到新分支")),
            );
            super::impact::note(text.into(), Some(action.into_any_element()), cx)
        });
        let pushed_note = (amend && !self.changes.amend_pushed.is_empty()).then(|| {
            let head = self
                .status
                .as_ref()
                .and_then(|status| status.head.as_deref())
                .unwrap_or_default();
            let text = tf!(
                "上次提交 {head} 已推送到 {remotes}。修改后需要强制推送；其他人如已基于它继续提交，将与修改后的提交分叉。",
                head = &head[..head.len().min(8)],
                remotes = self.changes.amend_pushed.join(tr("、"))
            );
            super::impact::note(text.into(), None, cx)
        });
        // 提交框下面一行：列表截断了说一声，没设作者的给「设置…」；正在写说明时是写到哪了
        let hint: Option<SharedString> = self.files_truncated.then(|| {
            tf!(
                "改动的文件超过 {n} 个，只列出了前 {n} 个",
                n = fr_core::repo::MAX_FILES
            )
            .into()
        });
        let title_len = self
            .changes
            .message
            .read(cx)
            .value()
            .lines()
            .next()
            .map_or(0, |line| line.trim_end().chars().count());
        // Git 的习惯：首行不超过 50 个字符，最多 72 个
        let title_color = match title_len {
            0..=50 => c.muted,
            51..=72 => c.warning,
            _ => c.danger,
        };
        let length = (title_len > 0).then(|| {
            div()
                .id("title-length")
                .flex_none()
                .mr(px(8.))
                .text_size(ui::text_px(11.5))
                .text_color(title_color)
                .child(format!("{title_len}/50"))
                .tooltip(|window, cx| {
                    ui::tip(tr("首行建议不超过 50 字符，最多 72 字符"), window, cx)
                })
        });
        let nameless = matches!(self.changes.author, Some(None));
        let line = look.line.clone();
        let status_line = (line.is_some() || hint.is_some() || nameless).then(|| {
            h_flex()
                .h(px(18.))
                .px(px(6.))
                .gap_2()
                .text_size(ui::text_px(12.))
                .map(|row| match (&line, hint) {
                    (Some(line), _) => row.child(self.render_writing(line, cx)),
                    (None, Some(hint)) => row
                        .text_color(c.muted)
                        .child(ui::clipped("commit-hint", hint).flex_1()),
                    (None, None) => row
                        .child(
                            div()
                                .flex_none()
                                .text_color(c.danger)
                                .child(tr("未设置提交作者")),
                        )
                        .child(ui::link_text("commit-author", tr("设置…"), cx).on_click(
                            cx.listener(|this, _, window, cx| this.author_dialog(None, window, cx)),
                        )),
                })
        });
        // 提交用的作者：没读过就读一次；点了可以改
        if self.changes.author.is_none() && self.changes.author_task.is_none() {
            self.load_author(cx);
        }
        // 窗口窄、矮：收成一行（说明、提交按钮、展开），点 ⌄ 展开完整的提交框
        if self.compact_commit() && !self.changes.commit_expanded {
            return v_flex()
                .flex_none()
                .px(px(12.))
                .pt(px(8.))
                .pb(px(12.))
                .gap(px(6.))
                .children(detached_note)
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            div().flex_1().min_w_0().child(
                                ui::textarea(&self.changes.message, cx)
                                    .aria_label(tr("提交说明"))
                                    .readonly(writing)
                                    .h(px(32.)),
                            ),
                        )
                        .child(
                            Button::new("commit-compact")
                                .primary()
                                .small()
                                .label(label)
                                .loading(committing)
                                .disabled(!can_commit)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.commit(window, cx)),
                                ),
                        )
                        .child(
                            Button::new("commit-expand")
                                .ghost()
                                .small()
                                .icon(fr_ui::ui::icon(IconName::ChevronUp))
                                .tooltip(tr("展开提交框"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.changes.commit_expanded = true;
                                    cx.notify();
                                })),
                        ),
                )
                .children(status_line)
                .children(pushed_note)
                .into_any_element();
        }
        // 窄的时候展开了：右上角可以收回一行
        let collapse = self.compact_commit().then(|| {
            Button::new("commit-collapse")
                .xsmall()
                .ghost()
                .icon(fr_ui::ui::icon_small(IconName::ChevronDown))
                .tooltip(tr("收起提交框"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.changes.commit_expanded = false;
                    cx.notify();
                }))
        });
        // 正在修改上次提交：框里最上面一行写着，点 × 取消
        let amending = amend.then(|| {
            h_flex()
                .h(px(26.))
                .gap(px(6.))
                .text_size(ui::text_px(12.5))
                .text_color(c.muted)
                .child(Icon::new(IconName::Pencil).size(px(13.)).flex_none())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(tr("修改上次提交")),
                )
                .child(
                    ui::icon_button("amend-off", IconName::X, false, (22., 13.), cx)
                        .tooltip(|window, cx| ui::tip(tr("取消"), window, cx))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.set_amend(false, window, cx)),
                        ),
                )
        });
        let writer = self.render_writer(&look, window, cx);
        let held = busy || writing;
        let recent_button = div()
            .id("recent-messages-tip")
            .flex_none()
            .tooltip(|window, cx| ui::tip(tr("最近使用"), window, cx))
            .child(
                Button::new("recent-messages")
                    .ghost()
                    .small()
                    .size(px(28.))
                    .p_0()
                    .rounded(px(7.))
                    .disabled(writing)
                    .icon(Icon::new(IconName::Clock).size(px(15.)).text_color(c.muted))
                    .dropdown_menu_with_anchor(Anchor::BottomLeft, move |mut menu, _, _| {
                        if recent.is_empty() {
                            return menu
                                .item(PopupMenuItem::new(tr("暂无最近的说明")).disabled(true));
                        }
                        for message in &recent {
                            let (view, text) = (recent_view.clone(), message.clone());
                            menu =
                                menu.item(PopupMenuItem::new(message_preview(message)).on_click(
                                    move |_, window, cx| {
                                        view.update(cx, |this, cx| {
                                            this.use_message(text.clone(), window, cx)
                                        })
                                        .ok();
                                    },
                                ));
                        }
                        menu
                    }),
            );
        // 左半边是「提交」，右半边的小箭头里是别的提交方式
        let commit_button = ui::split_primary(
            "commit-more",
            ui::page_button(Button::new("commit").secondary(), label)
                .tooltip("Ctrl+Enter")
                .on_click(cx.listener(|this, _, window, cx| this.commit(window, cx)))
                // 点不动时写着原因；Ctrl+Enter 也会提示
                .map(|button| match committing {
                    true => button.loading(true),
                    false => button,
                }),
            !can_commit,
            move |menu, _, _| {
                type Run = fn(&mut RepoView, &mut Window, &mut Context<RepoView>);
                let item = |label: &'static str, run: Run| {
                    let view = view.clone();
                    PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        view.update(cx, |this, cx| run(this, window, cx)).ok();
                    })
                };
                menu.item(
                    item(
                        match amend {
                            true => tr("修改上次提交并推送"),
                            false => tr("提交并推送"),
                        },
                        |this, window, cx| this.commit_then(true, false, window, cx),
                    )
                    .disabled(!can_commit),
                )
                .separator()
                .item(
                    item(tr("修改上次提交"), |this, window, cx| {
                        let amend = this.changes.amend;
                        this.set_amend(!amend, window, cx)
                    })
                    .checked(amend)
                    .disabled(held),
                )
                // 把已暂存的改动补进更早的提交，不新增提交
                .item(
                    item(tr("并入之前的提交…"), |this, window, cx| {
                        this.fixup_dialog(None, window, cx)
                    })
                    .disabled(held || amend || staged == 0),
                )
                .separator()
                .item(
                    item(
                        match amend {
                            true => tr("修改上次提交，跳过钩子（--no-verify）"),
                            false => tr("提交，跳过钩子（--no-verify）"),
                        },
                        |this, window, cx| this.commit_then(false, true, window, cx),
                    )
                    .disabled(!can_commit),
                )
            },
        );
        v_flex()
            .flex_none()
            .px(px(12.))
            .pt(px(8.))
            .pb(px(12.))
            .gap(px(6.))
            .children(detached_note)
            .child(
                v_flex()
                    .relative()
                    .rounded(px(14.))
                    // 边画在里面，见最后的 `FieldLine`
                    .p(px(1.))
                    .bg(ui::tones(cx).card)
                    .children(
                        amending.map(|row| div().pt(px(6.)).pl(px(14.)).pr(px(8.)).child(row)),
                    )
                    .child(
                        h_flex()
                            .items_start()
                            .pt(px(11.))
                            .pl(px(14.))
                            .pr(px(10.))
                            .pb(px(4.))
                            .child(
                                Textarea::new(&self.changes.message)
                                    .aria_label(tr("提交说明"))
                                    .appearance(false)
                                    .bordered(false)
                                    .readonly(writing)
                                    .p_0()
                                    .text_size(ui::text_px(13.5)),
                            )
                            .children(collapse),
                    )
                    .child(
                        h_flex()
                            .pt(px(4.))
                            .px(px(8.))
                            .pb(px(8.))
                            .gap(px(1.))
                            .children(writer)
                            .child(recent_button)
                            .child(div().flex_1())
                            .children(length)
                            .child(commit_button),
                    )
                    .child(ui::FieldLine::new(
                        self.changes.message.focus_handle(cx),
                        14.,
                    )),
            )
            .children(status_line)
            .children(pushed_note)
            .into_any_element()
    }

    fn render_stage_diff(&mut self, c: Colors, cx: &mut Context<Self>) -> AnyElement {
        // 语法高亮的颜色跟着主题走：第一次显示、换了深浅色主题时（重新）算一遍
        let dark = cx.theme().is_dark();
        if let Some(diff) = &mut self.changes.diff
            && diff.highlighted_dark != Some(dark)
        {
            diff.highlight(&cx.theme().highlight_theme, dark);
        }
        if self.changes.diff.is_none() {
            let text = match self.changes.selected.is_some() {
                true => tr("正在读取改动…"),
                false => tr("选择文件以查看改动"),
            };
            return super::sheet(cx)
                .items_center()
                .justify_center()
                .text_size(ui::text_px(13.))
                .text_color(c.muted)
                .child(text)
                .into_any_element();
        }
        self.note_split_on(cx);
        let idle = self.op.is_none();
        let ws = self.ignore_ws;
        let line_ops = idle && !self.changes.diff_stale && !ws;
        let split_on = self.split_on(cx);
        // 插件能预览的：看的是预览的对比，还是普通的改动（上面多一条切换）
        let preview = self.shown_preview(cx).cloned();
        if let (Some(view), Some(diff)) = (&preview, &self.changes.diff) {
            let file = diff.error.is_none().then(|| diff.file.is_binary());
            let fits = self.split_fits(self.changes_diff_width(cx));
            view.update(cx, |view, cx| view.place(file, fits, cx));
        }
        let viewing = preview.as_ref().is_some_and(|view| view.read(cx).on(cx));
        // 并排开着，改动区却不够宽：暂以上下排显示，上面说一句
        let narrow_strip = (self.split_mode(cx)
            && !viewing
            && !split_on
            && self
                .changes
                .diff
                .as_ref()
                .is_some_and(|diff| diff.editable()))
        .then(|| self.narrow_split_strip("changes-narrow-split", cx));
        let ws_strip = self
            .changes
            .ws_note
            .clone()
            .filter(|_| ws && !viewing)
            .map(|note| diff_tools::info_strip("changes-ws-note", note, cx));
        let _single = self.single_list_on(cx);
        let area_switch = self.single_area_switch(cx);
        let ws_toggle = self.ws_toggle("diff-ignore-ws", cx);
        let ws_toggle_alone = self.ws_toggle("diff-ignore-ws-alone", cx);
        let search_toggle = self.search_toggle(Where::Changes, cx);
        let search_bar = match viewing {
            true => None,
            false => self.render_diff_search(Where::Changes, cx),
        };
        let search_marks = self.search_decorations(Where::Changes, cx);
        let note_layout = self.note_layout(split_on, cx);
        self.changes.note_layout = note_layout.clone();
        let Some(diff) = &self.changes.diff else {
            return div().into_any_element();
        };
        let area = diff.area;
        // 预览的那一面不能按行暂存
        let editable = diff.editable() && !viewing;
        let count = if editable { diff.selected_count() } else { 0 };
        let title = match &diff.entry.orig_path {
            Some(orig) => format!("{orig} → {}", diff.entry.path),
            None => diff.entry.path.clone(),
        };
        let entry = diff.entry.clone();
        let rows = diff.rows.len();
        // 列表里一行行：中间插着批注（见 `changes_notes.rs`）
        let shown = note_layout
            .as_ref()
            .map_or(rows, |layout| layout.slots.len());
        let widest = (diff.widest).map(|row| notes_view::shown_row(note_layout.as_deref(), row));
        let scroll = diff.scroll.clone();
        let notice = diff.notice.clone();
        let error = diff.error.clone();
        let split = split_on && editable;
        let split_state = self.changes.split.clone();
        // 图片不显示「二进制文件有差异」那一行，显示两张图
        let image = self.changes.image.clone().filter(|_| !diff.editable());
        let notice = notice.filter(|_| image.is_none() && !viewing);
        // 只有空白不同的文件，忽略空白以后什么都不剩：说清楚是因为忽略了空白，并留着那个开关
        let ws_empty =
            ws && !viewing && !diff.editable() && image.is_none() && rows == 0 && error.is_none();
        let notice = match notice {
            Some(text) if ws_empty && text == tr("没有内容改动") => {
                Some(tr("忽略空白后无差异").into())
            }
            other => other,
        };
        // 怎么看改动的两个开关，放在选行那一行的右边。预览比的是文字时有它自己的，比表格时在下面的工具栏里
        let tools = match &preview {
            Some(view) if viewing => PreviewDiff::tools(view, cx),
            _ => Vec::new(),
        };
        let viewed_toggles =
            (!tools.is_empty()).then(|| h_flex().flex_none().gap_1().children(tools));
        let toggles = h_flex()
            .flex_none()
            .child(search_toggle)
            .child(diff_tools::tool(
                "diff-split",
                IconName::Columns2,
                self.split_mode(cx),
                tr("并排显示：旧版在左，新版在右"),
                cx,
                cx.listener(|this, _, _, cx| this.toggle_split(cx)),
            ))
            .child(ws_toggle)
            .child(diff_tools::tool(
                "diff-whole-file",
                IconName::UnfoldVertical,
                self.changes.whole_file,
                tr("显示整个文件"),
                cx,
                cx.listener(|this, _, _, cx| this.toggle_whole_file(cx)),
            ));

        let line_strong = ui::tones(cx).line_strong;
        let (added, removed) = diff.counts();
        let mut bar = h_flex()
            .h(px(44.))
            .flex_none()
            .pl(px(18.))
            .pr(px(10.))
            .gap(px(9.))
            .text_size(ui::text_px(13.5))
            .child(
                file_tree::file_name("stage-diff-title", &entry.path, title, false, cx)
                    .flex_initial(),
            )
            .child(ui::plus_minus(added, removed, cx))
            .children(area_switch)
            .child(div().flex_1());
        // 选中了行：标题栏里对整个文件的操作换成对选中行的
        let picked = (count > 0).then(|| {
            let said = div()
                .flex_none()
                .text_size(ui::text_px(12.))
                .text_color(c.muted)
                .child(tf!("已选中 {count} 行", count));
            match area {
                Area::Unstaged => h_flex()
                    .flex_none()
                    .gap_2()
                    .child(said)
                    .child(
                        ui::note_button(Button::new("stage-lines").secondary(), tr("暂存所选行"))
                            .when(ws, |b| b.tooltip(diff_tools::ws_blocked()))
                            .disabled(!line_ops)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.apply_selection(None, window, cx)
                            })),
                    )
                    .child(
                        ui::note_button(Button::new("discard-lines").ghost(), tr("丢弃所选行…"))
                            .when(ws, |b| b.tooltip(diff_tools::ws_blocked()))
                            .disabled(!line_ops)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.discard_selection(None, window, cx)
                            })),
                    ),
                Area::Staged => h_flex().flex_none().gap_2().child(said).child(
                    ui::note_button(
                        Button::new("unstage-lines").secondary(),
                        tr("取消暂存所选行"),
                    )
                    .when(ws, |b| b.tooltip(diff_tools::ws_blocked()))
                    .disabled(!line_ops)
                    .on_click(
                        cx.listener(|this, _, window, cx| this.apply_selection(None, window, cx)),
                    ),
                ),
            }
        });
        // 并排时在标题栏上按下也不清掉选中的行（同原来选行那一行）
        if split {
            bar = bar.on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.changes.hold_selection = this.changes.split_selection.is_some();
                }),
            );
        }
        let conflicted = area == Area::Unstaged && entry.unstaged == Some(Kind::Conflicted);
        let toggles = match (viewing, editable, ws_empty) {
            (true, ..) => viewed_toggles.map(IntoElement::into_any_element),
            (_, true, _) => Some(toggles.into_any_element()),
            (_, _, true) => Some(ws_toggle_alone),
            _ => None,
        };
        // 对这个文件：丢弃、到文件页打开
        let discard = (area == Area::Unstaged && !conflicted && idle).then(|| {
            let entry = entry.clone();
            diff_tools::tool(
                "discard-file",
                IconName::Undo2,
                false,
                tr("丢弃文件…"),
                cx,
                cx.listener(move |this, _, window, cx| this.discard_file(&entry, window, cx)),
            )
        });
        let gone = entry.unstaged == Some(Kind::Deleted) || entry.staged == Some(Kind::Deleted);
        let open = (!gone && !entry.submodule).then(|| {
            let path = entry.path.clone();
            diff_tools::tool(
                "stage-diff-open",
                IconName::Files,
                false,
                tr("在文件页中打开"),
                cx,
                cx.listener(move |this, _, window, cx| this.show_file(path.clone(), window, cx)),
            )
        });
        let whole = match (area, conflicted) {
            (_, true) => {
                let (merge, done) = (entry.path.clone(), entry.clone());
                let solve = ui::note_button(Button::new("merge-editor").primary(), tr("解决冲突…"))
                    .disabled(!idle)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_merge_editor(merge.clone(), window, cx)
                    }));
                let done =
                    ui::note_button(Button::new("stage-file").secondary(), tr("标记为已解决"))
                        .disabled(!idle)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.stage_file(&done, window, cx)
                        }));
                vec![solve, done]
            }
            (Area::Unstaged, false) => {
                let file = entry.clone();
                vec![
                    ui::note_button(Button::new("stage-file").secondary(), tr("暂存文件"))
                        .disabled(!idle)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.stage_file(&file, window, cx)
                        })),
                ]
            }
            (Area::Staged, false) => {
                let file = entry.clone();
                vec![
                    ui::note_button(Button::new("unstage-file").secondary(), tr("取消暂存文件"))
                        .disabled(!idle)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.unstage_file(&file, window, cx)
                        })),
                ]
            }
        };
        let split_line = toggles.is_some() && (discard.is_some() || open.is_some());
        let bar = bar
            .children(toggles)
            .when(split_line, |bar| {
                bar.child(div().flex_none().w(px(1.)).h(px(16.)).bg(line_strong))
            })
            .when(discard.is_some() || open.is_some(), |bar| {
                bar.child(h_flex().flex_none().children(discard).children(open))
            })
            .map(|bar| match picked {
                Some(picked) => bar.child(picked),
                None => bar.children(whole),
            });
        let (viewed, sides) = match viewing {
            true => (preview, None),
            false => (None, preview),
        };
        let body = match error {
            _ if viewed.is_some() => div().size_full().children(viewed).into_any_element(),
            Some(err) => div()
                .px(px(18.))
                .py(px(12.))
                .text_size(ui::text_px(13.))
                .text_color(c.danger)
                .child(err)
                .into_any_element(),
            None if image.is_some() => div().size_full().children(image).into_any_element(),
            // 并排：组件库的改动视图，文件名那一条我们自己已经有了。两侧各占一半，长行在本侧折行
            // （不折的话两侧各按最长一行的宽度排，行一长画面里只剩左边那一侧）
            None if split => diff_tools::plain_diff(&split_state)
                .soft_wrap(true)
                .decorations(search_marks)
                .header_visible(false)
                .into_any_element(),
            None => uniform_list(
                "stage-diff",
                shown,
                cx.processor(move |this, range: Range<usize>, _window, cx| {
                    this.render_diff_rows(range, c, cx)
                }),
            )
            .track_scroll(&scroll)
            .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
            .with_width_from_item(widest)
            .size_full()
            .into_any_element(),
        };
        let frame =
            super::sheet(cx)
                .track_focus(&self.changes.diff_focus)
                .on_key_down(cx.listener(Self::diff_key))
                .on_action(cx.listener(|this, _: &fr_ui::DiffLineUp, _, cx| {
                    this.split_step(false, false, cx)
                }))
                .on_action(cx.listener(|this, _: &fr_ui::DiffLineDown, _, cx| {
                    this.split_step(true, false, cx)
                }))
                .on_action(cx.listener(|this, _: &fr_ui::DiffExtendUp, _, cx| {
                    this.split_step(false, true, cx)
                }))
                .on_action(cx.listener(|this, _: &fr_ui::DiffExtendDown, _, cx| {
                    this.split_step(true, true, cx)
                }))
                .child(bar)
                .children(sides)
                .children(search_bar)
                .children(narrow_strip)
                .children(ws_strip)
                .when_some(notice, |d, notice| {
                    d.child(
                        div()
                            .px(px(18.))
                            .pb(px(6.))
                            .flex_none()
                            .text_size(ui::text_px(12.))
                            .text_color(c.muted)
                            .child(notice),
                    )
                })
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .child(body)
                        .children(
                            split.then(|| self.width_guard(super::diff_tools::DiffAt::Changes)),
                        )
                        .child(fr_ui::zoom::wheel_zoom(self.app.clone())),
                )
                .child(fr_ui::lay::corners(cx));
        frame.into_any_element()
    }

    fn render_diff_rows(
        &mut self,
        range: Range<usize>,
        c: Colors,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let ws = self.ignore_ws;
        let line_ops = self.op.is_none() && !self.changes.diff_stale && !ws;
        let Some(diff) = &self.changes.diff else {
            return Vec::new();
        };
        let editable = diff.editable();
        let area = diff.area;
        // 搜索到的字的底色，现在停着的那一处深一些
        let (found_bg, current_bg) = (ui::found(false, cx), ui::tones(cx).wait_dot);
        let search = self.diff_search.at(Where::Changes);
        let size = fr_ui::zoom::code_size(cx);
        let row_height = diff_row_height(size);
        let layout = self.changes.note_layout.clone();
        let writable = notes_view::notes_here(diff, false);
        // 往右滚了多少、看得见多宽（还没排过时不知道）
        let (slid, seen) = {
            let state = diff.scroll.0.borrow();
            let seen = f32::from(state.base_handle.bounds().size.width);
            let slid = -f32::from(state.base_handle.offset().x);
            (slid.max(0.), (seen > 0.).then_some(seen))
        };
        let (tones, press) = (ui::tones(cx), cx.theme().secondary_hover);
        let first = range.start;
        range
            .filter_map(|shown| {
                let ix = match layout
                    .as_deref()
                    .map(|layout| layout.slots.get(shown).copied())
                {
                    None => shown,
                    Some(Some(Slot::Row(ix))) => ix,
                    Some(Some(Slot::Note(n, part))) => {
                        let layout = layout.as_deref()?;
                        return Some(self.note_slice(layout, n, part, row_height, size, c, cx));
                    }
                    Some(Some(Slot::Edit(part))) => {
                        let layout = layout.as_deref()?;
                        let first = shown == first;
                        return Some(
                            self.note_editor(part, first, layout, row_height, size, c, cx),
                        );
                    }
                    Some(None) => return None,
                };
                let text = diff.texts.get(ix)?.clone();
                Some(match diff.rows[ix] {
                    Row::Meta => h_flex()
                        .id(ix)
                        .h(px(row_height))
                        .w_full()
                        .px(px(16.))
                        .font_family(fr_ui::fonts::mono())
                        .text_size(px(size - 1.))
                        .text_color(c.muted)
                        .child(text)
                        .into_any_element(),
                    Row::Hunk(h) => {
                        // 标题在左、按钮靠右，悬停才出现；左右滚着看长行时都跟着，不滚出去
                        let actions = editable.then(|| {
                            let button = |id: &'static str, label: &'static str| {
                                Button::new((id, h))
                                    .secondary()
                                    .h(px(20.))
                                    .px(px(8.))
                                    .rounded(px(6.))
                                    .accessibility_label(label)
                                    .child(div().text_size(ui::text_px(12.)).child(label))
                                    .when(ws, |b| b.tooltip(diff_tools::ws_blocked()))
                                    .disabled(!line_ops)
                            };
                            let row = h_flex()
                                .flex_none()
                                .gap(px(4.))
                                .invisible()
                                .group_hover("diff-hunk", |s| s.visible());
                            match area {
                                Area::Unstaged => row
                                    .child(
                                        button("discard-hunk", tr("丢弃此块…")).ghost().on_click(
                                            cx.listener(move |this, _, window, cx| {
                                                this.discard_selection(Some(h), window, cx)
                                            }),
                                        ),
                                    )
                                    .child(
                                        button("stage-hunk", tr("暂存此块")).secondary().on_click(
                                            cx.listener(move |this, _, window, cx| {
                                                this.apply_selection(Some(h), window, cx)
                                            }),
                                        ),
                                    ),
                                Area::Staged => row.child(
                                    button("unstage-hunk", tr("取消暂存此块"))
                                        .secondary()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.apply_selection(Some(h), window, cx)
                                        })),
                                ),
                            }
                        });
                        div()
                            .id(ix)
                            .group("diff-hunk")
                            .relative()
                            .h(px(row_height))
                            .w_full()
                            .child(
                                h_flex()
                                    .absolute()
                                    .left(px(slid))
                                    .top_0()
                                    .h_full()
                                    .when_some(seen, |row, seen| row.w(px(seen)))
                                    .pl(px(16.))
                                    .pr(px(12.))
                                    .gap(px(12.))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .font_family(fr_ui::fonts::mono())
                                            .text_size(px(size - 1.))
                                            .text_color(c.muted)
                                            .child(text),
                                    )
                                    .children(actions),
                            )
                            .into_any_element()
                    }
                    Row::Line(h, l) => {
                        let line = &diff.file.hunks[h].lines[l];
                        let (sign, bg, mark, ink) = match line.kind {
                            LineKind::Added => ("+", Some(c.added), c.added_mark, tones.add_fg),
                            LineKind::Removed => {
                                ("−", Some(c.removed), c.removed_mark, tones.del_fg)
                            }
                            LineKind::Context => ("", None, c.added_mark, c.muted),
                        };
                        // 语法高亮，加上这一行里具体改了的那几个词的底色
                        let marks: &[Range<usize>] =
                            diff.inline.get(ix).map_or(&[], |marks| marks.as_slice());
                        let syntax: &[(Range<usize>, HighlightStyle)] =
                            diff.highlights.get(ix).map_or(&[], |h| h.as_slice());
                        let mut styles = super::inline_diff::merge(syntax, marks, mark);
                        let (found, current) = search.marks(ix);
                        if !found.is_empty() {
                            styles = super::inline_diff::merge(&styles, &found, found_bg);
                        }
                        if let Some(current) = current {
                            styles = super::inline_diff::merge(&styles, &[current], current_bg);
                            super::inline_diff::ink(&mut styles, current_bg, fr_ui::ui::FOUND_INK);
                        }
                        let bg = if diff.selected[ix] {
                            Some(c.picked)
                        } else {
                            bg
                        };
                        // 改了的行：鼠标停上去，符号那一格换成一个小按钮，点一下只暂存（已暂存一栏是取消
                        // 暂存）这一行，不用先选再按空格
                        let one_line = editable && line_ops && line.kind != LineKind::Context;
                        let covered = (layout.as_deref())
                            .is_some_and(|layout| layout.covered.get(ix).copied().unwrap_or(false));
                        let (glyph, tip) = match area {
                            Area::Unstaged => (IconName::Plus, tr("暂存此行")),
                            Area::Staged => (IconName::Minus, tr("取消暂存此行")),
                        };
                        let sign_cell = div()
                            .w(px(18.))
                            .flex_none()
                            .relative()
                            .text_center()
                            .text_color(ink)
                            .child(
                                div()
                                    .when(one_line, |d| {
                                        d.group_hover("diff-line", |s| s.invisible())
                                    })
                                    .child(sign),
                            )
                            .when(one_line, |cell| {
                                cell.child(
                                    div()
                                        .id(("stage-line", ix))
                                        .absolute()
                                        .top(px(((row_height - 16.) / 2.).max(0.) - 1.))
                                        .left(px(1.))
                                        .size(px(16.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded(px(5.))
                                        .bg(press)
                                        .text_color(c.muted)
                                        .cursor_pointer()
                                        .invisible()
                                        .group_hover("diff-line", |s| s.visible())
                                        .child(ui::icon_small(glyph))
                                        .tooltip(move |window, cx| ui::tip(tip, window, cx))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.apply_one_line(ix, window, cx);
                                            }),
                                        ),
                                )
                            });
                        h_flex()
                            .id(ix)
                            .group("diff-line")
                            .h(px(row_height))
                            .w_full()
                            .font_family(fr_ui::fonts::mono())
                            .text_size(px(size))
                            .when_some(bg, |d, bg| d.bg(bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                    this.press_diff_row(ix, event, window, cx)
                                }),
                            )
                            .on_mouse_move(cx.listener(
                                move |this, event: &MouseMoveEvent, _, cx| {
                                    this.drag_diff_row(ix, event, cx)
                                },
                            ))
                            .on_mouse_up(
                                MouseButton::Left,
                                cx.listener(|this, _: &MouseUpEvent, _, _| this.end_diff_drag()),
                            )
                            .child(self.note_gutter(
                                line_number(line.old_no, c),
                                ix,
                                covered,
                                writable,
                                row_height,
                                cx,
                            ))
                            .child(line_number(line.new_no, c))
                            .child(sign_cell)
                            .child(div().flex_none().whitespace_nowrap().child(
                                if styles.is_empty() {
                                    text.into_any_element()
                                } else {
                                    StyledText::new(text)
                                        .with_highlights(styles)
                                        .into_any_element()
                                },
                            ))
                            .into_any_element()
                    }
                })
            })
            .collect()
    }
}

/// 提交失败的输出是 git 自己的报错（锁文件、签名、没有可提交的内容这些），不是钩子没通过：
/// 装了钩子也不能归到钩子头上、引导用户跳过钩子。认不出的仍当钩子，真实原因在「查看输出」里。
fn commit_failed_without_hook(detail: &str) -> bool {
    const OWN: [&str; 12] = [
        "index.lock",
        "nothing to commit",
        "nothing added to commit",
        "no changes added to commit",
        "empty commit message",
        "gpg failed to sign",
        "failed to write commit object",
        "cannot lock ref",
        "Unable to create",
        "cannot do a partial commit",
        "unmerged files",
        "could not read",
    ];
    OWN.iter().any(|needle| detail.contains(needle))
}

/// 菜单里显示的一条提交说明：只要第一行，太长截断；后面还有内容的加省略号。
fn message_preview(message: &str) -> String {
    const MAX: usize = 46;
    let first = message.lines().next().unwrap_or("").trim();
    let mut shown: String = first.chars().take(MAX).collect();
    if first.chars().count() > MAX || message.trim().lines().count() > 1 {
        shown.push('…');
    }
    shown
}

/// 组件对 Ctrl+Enter 也照 Enter 办：先在光标处插一个换行，再发 `PressEnter { secondary: true }`。按它
/// 提交、保存的先把这个换行拿掉，不然光标在一行中间时这一行被拆成两行。
pub(super) fn undo_enter_newline(
    m: &mut TextareaState,
    window: &mut Window,
    cx: &mut Context<TextareaState>,
) {
    let (at, text) = (m.cursor(), m.value().to_string());
    let newline =
        at > 0 && text.is_char_boundary(at) && text.as_bytes().get(at - 1) == Some(&b'\n');
    if newline {
        let fixed = format!("{}{}", &text[..at - 1], &text[at..]);
        m.set_value(fixed, window, cx);
    }
}

/// 文件列表里一行的底色。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tint {
    Plain,
    /// 多选里的
    Picked,
    /// 右边正显示着的
    Current,
}

/// 文件列表里的一行：圆角的底、缩进。外面包一层 [`row_slot`]。
fn file_row(id: impl Into<ElementId>, depth: usize, tint: Tint, c: Colors) -> Stateful<Div> {
    h_flex()
        .id(id)
        .size_full()
        .pl(px(10. + depth as f32 * file_tree::INDENT))
        .pr(px(8.))
        .gap(px(10.))
        .rounded(px(8.))
        .text_size(ui::text_px(13.5))
        .cursor_pointer()
        .map(|row| match tint {
            Tint::Plain => row.hover(|s| s.bg(c.hover)),
            Tint::Picked => row.bg(c.selected.opacity(0.55)),
            Tint::Current => row.bg(c.selected).font_weight(FontWeight::MEDIUM),
        })
}

/// 列表里的一格：两边让开 8。
fn row_slot(row: impl IntoElement) -> AnyElement {
    div()
        .h(px(FILE_ROW_HEIGHT))
        .w_full()
        .px(px(8.))
        .child(row)
        .into_any_element()
}

/// 悬停看的完整路径；改了名的写旧的和新的。
fn renamed(entry: &Entry) -> String {
    match &entry.orig_path {
        Some(orig) => format!("{orig} → {}", entry.path),
        None => entry.path.clone(),
    }
}

fn line_number(n: Option<u32>, c: Colors) -> Div {
    h_flex()
        .w(px(42.))
        .flex_none()
        .justify_end()
        .pr(px(9.))
        .text_size(fr_ui::ui::text_px(11.5))
        .text_color(c.dim)
        .child(n.map(|n| n.to_string()).unwrap_or_default())
}

/// 提示文字大约多宽（14 像素的字，按界面字体量过）：汉字、全角标点 14，其余平均不到一半，
/// 算 6.5 留点余量。
fn placeholder_width(text: &str) -> f32 {
    text.chars()
        .map(|ch| match ch as u32 {
            0x2E80.. => 14.,
            _ => 6.5,
        })
        .sum()
}

#[cfg(test)]
mod commit_failure_tests {
    use super::commit_failed_without_hook;

    #[test]
    fn 区分git自己的报错和钩子() {
        assert!(commit_failed_without_hook(
            "fatal: Unable to create '/r/.git/index.lock': File exists."
        ));
        assert!(commit_failed_without_hook(
            "On branch main
nothing to commit, working tree clean"
        ));
        assert!(commit_failed_without_hook(
            "error: gpg failed to sign the data"
        ));
        // 钩子自己的输出
        assert!(!commit_failed_without_hook("lint-staged: 2 errors found"));
        assert!(!commit_failed_without_hook(""));
    }
}
