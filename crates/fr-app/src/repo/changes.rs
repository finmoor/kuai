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
use fr_core::status::{Entry, Kind, Status};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _, DropdownButton};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::diff::{Diff, DiffEvent, DiffFile, DiffLineRange, DiffMode, DiffState};
use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, WindowExt as _,
    h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::diff_search::Where;
use super::diff_tools;
use super::file_tree::{self, Row as ListRow};
use super::image_diff::{self, Blob, ImageDiff, Source};
use super::layout::Split;
use super::ops::Step;
use super::stage_diff::{Row, StageDiff};
use super::{Mode, RepoView};
use crate::ui;

#[path = "changes_single.rs"]
mod single;

const FILE_ROW_HEIGHT: f32 = 30.;
/// diff 里每一行（包括块标题）的高度：跟着代码字号（见 [`crate::zoom`]）。uniform_list 按量出来的
/// 一行给所有行排版，行高必须一样；块标题里的 xsmall 按钮高 20px，至少 22 才放得下
fn diff_row_height(size: f32) -> f32 {
    (size * 1.7).round().max(22.)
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
    image: Option<Entity<ImageDiff>>,
    /// 显示的改动可能已经过时（刚做完操作、正在重读），这时不能按块、按行操作
    diff_stale: bool,
    /// 做完写操作就加一：之前发出去的读改动请求回来时不算数，不能把过时标记清掉（不然拿操作前的
    /// 那份改动生成补丁），等操作以后重读的那一份
    diff_gen: u64,
    diff_task: Option<Task<()>>,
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
}

impl Changes {
    pub(super) fn new(
        window: &mut Window,
        cx: &mut Context<RepoView>,
    ) -> (Self, Vec<Subscription>) {
        let message =
            cx.new(|cx| TextareaState::new(window, cx).placeholder(tr("提交说明（首行为标题）")));
        let subscription = cx.subscribe_in(
            &message,
            window,
            |this: &mut RepoView, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter {
                    secondary: true, ..
                } = event
                {
                    // 组件对 Ctrl+Enter 也照 Enter 办：先在光标处插一个换行，再发这个事件。把这个换行
                    // 拿掉再提交，不然光标在一行中间时这一行被拆成两行；钩子拦下、说明留着时末尾还多
                    // 一个空行，框收成一行时看着像是空的
                    this.changes.message.update(cx, |m, cx| {
                        let (at, text) = (m.cursor(), m.value().to_string());
                        let newline = at > 0
                            && text.is_char_boundary(at)
                            && text.as_bytes().get(at - 1) == Some(&b'\n');
                        if newline {
                            let fixed = format!("{}{}", &text[..at - 1], &text[at..]);
                            m.set_value(fixed, window, cx);
                        }
                    });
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
                    cx.notify();
                }
            });
        let changes = Self {
            unstaged: Vec::new(),
            staged: Vec::new(),
            selected: None,
            selected_ix: 0,
            multi: BTreeSet::new(),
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
            diff_stale: false,
            diff_gen: 0,
            diff_task: None,
            message,
            amend: false,
            amend_message: None,
            amend_task: None,
            amend_pushed: Vec::new(),
            amend_pushed_task: None,
            author: None,
            author_task: None,
            commit_expanded: false,
            placeholder: SharedString::default(),
            single: Vec::new(),
            single_scroll: UniformListScrollHandle::new(),
            single_anchor_path: None,
            single_pos: 0,
            numstat: HashMap::new(),
            numstat_task: None,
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

/// 一串路径接成 `--pathspec-from-file=- --pathspec-file-nul` 要的标准输入。
fn nul_paths<'a>(paths: impl Iterator<Item = &'a str>) -> Vec<u8> {
    let mut bytes = Vec::new();
    for path in paths {
        bytes.extend_from_slice(path.as_bytes());
        bytes.push(0);
    }
    bytes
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
    selected: Hsla,
    hover: Hsla,
    added: Hsla,
    removed: Hsla,
    picked: Hsla,
    /// 行内差异：一行里具体改了的那几个词的底色
    added_mark: Hsla,
    removed_mark: Hsla,
    hunk: Hsla,
    success: Hsla,
    warning: Hsla,
    danger: Hsla,
    info: Hsla,
}

fn colors(cx: &App) -> Colors {
    let t = cx.theme();
    Colors {
        border: t.border,
        muted: t.muted_foreground,
        selected: t.list_active,
        hover: t.list_hover,
        added: hsla(135. / 360., 0.55, 0.45, 0.16),
        removed: hsla(0., 0.7, 0.55, 0.15),
        picked: hsla(212. / 360., 0.9, 0.55, 0.32),
        added_mark: hsla(135. / 360., 0.6, 0.45, 0.34),
        removed_mark: hsla(0., 0.75, 0.55, 0.32),
        hunk: t.muted,
        success: t.success,
        warning: t.warning,
        danger: t.danger,
        info: t.info,
    }
}

fn kind_color(kind: Kind, c: Colors) -> Hsla {
    match kind {
        Kind::Added | Kind::Untracked => c.success,
        Kind::Modified | Kind::TypeChanged => c.warning,
        Kind::Deleted | Kind::Conflicted => c.danger,
        Kind::Renamed | Kind::Copied => c.info,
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

    /// 选中本地修改里的这个文件（从文件页的「改动」过来）：先找未暂存的，再找已暂存的。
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
                    // 全选这一栏里列出来的（过滤掉的、藏起来的不算）
                    let list = self.changes.list(*area);
                    let shown = self.shown_entries(*area, cx);
                    let all: BTreeSet<String> =
                        shown.iter().map(|ix| list[*ix].path.clone()).collect();
                    self.changes.multi = if all.len() > 1 { all } else { BTreeSet::new() };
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
        // 搜索条也在这一块里：在它的输入框里打空格、按回车、Delete 是在输入，不是暂存、丢弃选中的行
        if self.diff_search.at(Where::Changes).is_focused(window, cx) {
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
        if !(self.split_on(cx) && editable && self.step_diff_row(down, extend, cx)) {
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
        diff.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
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
        let args = vec![
            "add".into(),
            "-A".into(),
            "--pathspec-from-file=-".into(),
            "--pathspec-file-nul".into(),
        ];
        let stdin = nul_paths(rest.iter().map(|e| e.path.as_str()));
        self.run_op(
            tr("暂存"),
            args,
            Some(stdin),
            window,
            cx,
            move |_, _, window, cx| note(window, cx),
        );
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
        let args = vec![
            "reset".into(),
            "-q".into(),
            "--pathspec-from-file=-".into(),
            "--pathspec-file-nul".into(),
        ];
        // 改名的文件：原路径也要恢复
        let paths = entries
            .iter()
            .flat_map(|e| std::iter::once(e.path.as_str()).chain(e.orig_path.as_deref()));
        let stdin = nul_paths(paths);
        self.run_op(
            tr("取消暂存"),
            args,
            Some(stdin),
            window,
            cx,
            |_, _, _, _| {},
        );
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
        // 确认框开着时这些文件又被写了（agent 还在改），不能连没看过的一起丢掉：确认后先核对内容
        let guard = self.guard_content(tracked.clone(), untracked.clone(), cx);
        self.confirm_discard(
            tf!("丢弃 {entries} 个文件的改动？", entries = entries.len()),
            description,
            window,
            cx,
            move |this, window, cx| {
                let (tracked, untracked) = (tracked.clone(), untracked.clone());
                let run = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    let mut steps = Vec::new();
                    if !tracked.is_empty() {
                        steps.push(Step::input(
                            vec![
                                "checkout".into(),
                                "-q".into(),
                                "--pathspec-from-file=-".into(),
                                "--pathspec-file-nul".into(),
                            ],
                            nul_paths(tracked.iter().map(String::as_str)),
                        ));
                    }
                    if !untracked.is_empty() {
                        // -d：未跟踪的目录在状态里是一项，要连目录一起删
                        let mut clean: Vec<String> =
                            ["clean", "-f", "-d", "-q", "--"].map(String::from).to_vec();
                        clean.extend(untracked.iter().cloned());
                        steps.push(Step::local(clean));
                    }
                    let count = tracked.len() + untracked.len();
                    let files: Vec<String> = tracked.iter().chain(&untracked).cloned().collect();
                    let text = tf!("已丢弃 {count} 个文件的改动", count);
                    this.discard_with_undo(files, steps, text, window, cx);
                };
                match guard.clone() {
                    Some(guard) => {
                        this.verify_content_then(guard, discard_changed(), window, cx, run)
                    }
                    None => run(this, window, cx),
                }
            },
        );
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
        let (mut args, ok): (Vec<String>, &'static [i32]) = match area {
            Area::Unstaged if entry.unstaged == Some(Kind::Untracked) => {
                (patch::untracked_args(&path), &[0, 1])
            }
            Area::Unstaged => (patch::unstaged_args(&path), &[0]),
            Area::Staged => (patch::staged_args(&path, entry.orig_path.as_deref()), &[0]),
        };
        if self.changes.whole_file {
            patch::set_context(&mut args, patch::WHOLE_FILE);
        }
        let plain = self.ws_plain(&channel, &mut args);
        // 同一个文件重读（比如暂存了几行）时沿用滚动位置
        let scroll = self
            .changes
            .diff
            .as_ref()
            .filter(|d| d.area == area && d.entry.path == path)
            .map(|d| d.scroll.clone())
            .unwrap_or_default();
        let request = channel.git(&self.entry.path, args);
        self.changes.diff_stale = true;
        let generation = self.changes.diff_gen;
        self.changes.diff_task = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            let plain = diff_tools::plain_out(plain).await;
            this.update(cx, |this, cx| {
                // 选中的文件已经换了：这个结果作废
                if this.changes.selected.as_ref() != Some(&(area, entry.path.clone())) {
                    return;
                }
                // 发出去以后又做过写操作：读到的可能是操作前的，照样显示，但还算过时
                this.changes.diff_stale = this.changes.diff_gen != generation;
                this.changes.ws_note = match (&plain, &result) {
                    (Some(plain), Ok(out)) => Some(diff_tools::ws_note(plain, &out.stdout)),
                    _ => None,
                };
                // 内容没变（比如别的文件触发的刷新）：沿用原来的，正在选的行不清掉
                if let (Ok(out), Some(old)) = (&result, &mut this.changes.diff)
                    && out.code.is_some_and(|c| ok.contains(&c))
                    && old.same_source(area, &entry.path, &out.stdout)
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
                this.changes.diff = Some(match result {
                    Ok(out) if out.code.is_some_and(|c| ok.contains(&c)) => {
                        StageDiff::new(area, entry, &out.stdout, scroll)
                    }
                    Ok(out) => StageDiff::failed(area, entry, out.stderr.into(), scroll),
                    Err(err) => StageDiff::failed(area, entry, format!("{err:#}").into(), scroll),
                });
                this.sync_split_diff(cx);
                cx.notify();
            })
            .ok();
        }));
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
        self.changes.diff_focus.focus(window, cx);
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

    /// 并排视图显示的内容跟上 `diff`：同一份补丁交给组件库再解析一遍。不能按行操作的
    /// （二进制、有冲突的）不走并排视图。
    fn sync_split_diff(&mut self, cx: &mut Context<Self>) {
        let files = match &self.changes.diff {
            Some(diff) if diff.editable() && self.split_mode(cx) => {
                let text = crate::text::decode(diff.source());
                DiffFile::parse(&crate::text::expand_patch_tabs(&text)).unwrap_or_default()
            }
            _ => Vec::new(),
        };
        let whole = self.changes.whole_file;
        self.changes.split.update(cx, |state, cx| {
            // 整个文件：补丁里带的上下文全都显示；否则只留改动附近三行，别的折起来
            state.set_context_lines(if whole { None } else { Some(3) }, cx);
            state.set_files(files, cx);
            state.set_selected_lines(None, cx);
        });
        self.changes.split_selection = None;
        self.changes.hold_selection = false;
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
            let path = entry.path.clone();
            let request = channel.git(&self.entry.path, fr_core::workfile::read_args(&path));
            cx.spawn_in(window, async move |this, cx| {
                let marked = request
                    .await
                    .ok()
                    .filter(|out| out.success())
                    .and_then(|out| {
                        fr_core::workfile::split_read(&out.stdout).map(|(_, bytes)| {
                            super::merge::has_marker(&String::from_utf8_lossy(bytes))
                        })
                    })
                    // 读不到（另一边删掉了这个文件、二进制）：照原来的直接标记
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
        let args = vec!["add".into(), "--".into(), entry.path.clone()];
        self.run_op(tr("暂存"), args, None, window, cx, |_, _, _, _| {});
    }

    fn mark_resolved(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let args = vec!["add".into(), "--".into(), path];
        self.run_op(tr("标记为已解决"), args, None, window, cx, |_, _, _, _| {});
    }

    /// 要标记为已解决的文件里还有冲突标记：说清楚，主按钮是「解决冲突…」，真要标记的点红色的那个。
    fn confirm_markers(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        crate::ui::cancel_pending_tip(window, cx);
        let text = tf!(
            "{path} 标记为已解决后，冲突标记（<<<<<<<、=======、>>>>>>>）将随提交进入仓库。",
            path = path.as_str()
        );
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (resolve_view, mark_view) = (view.clone(), view.clone());
            let (resolve_path, mark_path) = (path.clone(), path.clone());
            alert
                .title(tr("文件中仍有冲突标记"))
                .description(text.clone())
                .on_ok(|_, _, _| false)
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel")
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
        let mut args: Vec<String> =
            vec!["reset".into(), "-q".into(), "--".into(), entry.path.clone()];
        // 改名的文件：原路径也要恢复
        args.extend(entry.orig_path.clone());
        self.run_op(tr("取消暂存"), args, None, window, cx, |_, _, _, _| {});
    }

    pub(super) fn discard_file(
        &mut self,
        entry: &Entry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let untracked = entry.unstaged == Some(Kind::Untracked);
        let base: &[&str] = if untracked {
            // -d：未跟踪的目录在状态里是一项，要连目录一起删
            &["clean", "-f", "-d", "-q", "--"]
        } else {
            &["checkout", "-q", "--"]
        };
        let mut args: Vec<String> = base.iter().map(|s| s.to_string()).collect();
        args.push(entry.path.clone());
        let description = if untracked {
            tf!(
                "未跟踪文件 {path} 将被删除。可在通知中撤销。",
                path = entry.path
            )
        } else {
            tf!(
                "将丢弃 {path} 在工作区的未暂存改动。可在通知中撤销。",
                path = entry.path
            )
        };
        // 同 `discard_files`：确认后先核对这个文件在确认框打开以后有没有又被改过
        let paths = vec![entry.path.clone()];
        let guard = match untracked {
            true => self.guard_content(Vec::new(), paths, cx),
            false => self.guard_content(paths, Vec::new(), cx),
        };
        let file = entry.path.clone();
        self.confirm_discard(
            tr("丢弃改动？"),
            description,
            window,
            cx,
            move |this, window, cx| {
                let (args, file) = (args.clone(), file.clone());
                let run = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    let text = tf!("已丢弃 {file} 的改动", file = file.as_str());
                    let steps = vec![Step::local(args)];
                    this.discard_with_undo(vec![file], steps, text, window, cx);
                };
                match guard.clone() {
                    Some(guard) => {
                        this.verify_content_then(guard, discard_changed(), window, cx, run)
                    }
                    None => run(this, window, cx),
                }
            },
        );
    }

    fn stage_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 有冲突的文件不跟着暂存：暂存它等于说「已经解决了」，带着冲突标记提交进去就坏了
        let conflicts = self
            .changes
            .unstaged
            .iter()
            .any(|e| e.unstaged == Some(Kind::Conflicted));
        // 藏起来的未跟踪文件也不跟着暂存：看不见的东西不该被加进去
        let hide = self.hidden_untracked(cx) > 0;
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
        // `-u`：只暂存已跟踪的文件
        let args = vec!["add".into(), if hide { "-u" } else { "-A" }.into()];
        self.run_op(tr("暂存"), args, None, window, cx, |_, _, _, _| {});
    }

    fn unstage_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let args = vec!["reset".into(), "-q".into()];
        self.run_op(tr("取消暂存"), args, None, window, cx, |_, _, _, _| {});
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
        let Some(bytes) = diff.patch(reverse, hunk) else {
            return;
        };
        let label = if reverse {
            tr("取消暂存")
        } else {
            tr("暂存")
        };
        self.run_op(
            label,
            patch::apply_cached_args(reverse),
            Some(bytes),
            window,
            cx,
            |_, _, _, _| {},
        );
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
        let Some(bytes) = diff.patch(true, hunk) else {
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
                let steps = vec![Step::input(patch::discard_args(), bytes.clone())];
                this.discard_with_undo(vec![path.clone()], steps, text, window, cx);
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
            let args = [
                "branch",
                "-r",
                "--contains",
                "HEAD",
                "--format=%(refname:lstrip=2)",
            ]
            .map(String::from)
            .to_vec();
            let request = channel.git(&self.entry.path, args);
            self.changes.amend_pushed_task = Some(cx.spawn(async move |this, cx| {
                let Ok(out) = request.await.and_then(|out| out.ok()) else {
                    return;
                };
                let remotes = remote_names(&out);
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
                let args = vec!["log".into(), "-1".into(), "--format=%B".into()];
                let request = channel.git(&self.entry.path, args);
                self.changes.amend_task = Some(cx.spawn_in(window, async move |this, cx| {
                    let Ok(out) = request.await.and_then(|out| out.ok()) else {
                        return;
                    };
                    let text = String::from_utf8_lossy(&out).trim_end().to_string();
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
        if self.op.is_some() {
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
        // 和这里列着、审过的不一样，先不提交。提交说明照旧留着
        let Some(shown) = self.status.as_ref().map(staged_snapshot) else {
            return;
        };
        let Some(channel) = self.channel.clone() else {
            return;
        };
        let repo = self.entry.path.clone();
        let mut check = fr_core::status::args();
        check.retain(|arg| arg != "--untracked-files=all");
        check.push("--untracked-files=no".into());
        // 修改上次提交：它已经推送过的，先确认（按钮和 Ctrl+Enter 都走这里）。提交框下面的提醒
        // 要等异步读到才出来，点得快的时候看不到
        let pushed = amend.then(|| {
            let list = [
                "branch",
                "-r",
                "--contains",
                "HEAD",
                "--format=%(refname:lstrip=2)",
            ];
            channel.git(&repo, list.map(String::from).to_vec())
        });
        let status = channel.git(&repo, check);
        cx.spawn_in(window, async move |this, cx| {
            let now = status
                .await
                .ok()
                .filter(|out| out.success())
                .map(|out| staged_snapshot(&fr_core::status::parse(&out.stdout)));
            let remotes = match pushed {
                Some(request) => match request.await.and_then(|out| out.ok()) {
                    Ok(out) => remote_names(&out),
                    Err(_) => Vec::new(),
                },
                None => Vec::new(),
            };
            this.update_in(cx, |this, window, cx| match now {
                // 读不到（连接断了）也照常往下走，失败时 git 会报
                Some(now) if now != shown => {
                    let text = tr("暂存内容有变，未提交。请检查后重试。");
                    window.push_notification(Notification::warning(text), cx);
                    this.refresh(cx);
                }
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
                    let (sent, message) = (sent.clone(), message.clone());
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
        } = commit.clone();
        let mut args: Vec<String> = vec!["commit".into(), "-F".into(), "-".into()];
        if amend {
            args.push("--amend".into());
        }
        if no_verify {
            args.push("--no-verify".into());
        }
        let label = if amend {
            tr("修改提交")
        } else {
            tr("提交")
        };
        let used = message.clone();
        let step = Step::input(args, message.into_bytes()).live();
        // 修改上次提交做完能撤销：回到修改前的那个提交，补进去的改动留在暂存区
        let point = amend
            .then(|| self.undo_point())
            .flatten()
            .map(|point| point.soft());
        self.run_steps(
            label,
            vec![step],
            window,
            cx,
            Box::new(move |this, result, window, cx| {
                if let Err(detail) = result {
                    // 没设置作者（名称、邮箱）时直接弹出设置框；git 的报错会随主机的语言翻译，
                    // 不按文字认，再问一次 git 当前的作者。再看是不是钩子没通过
                    return this.after_commit_failure(label, detail, commit, window, cx);
                }
                if point.is_some() {
                    this.notify_undoable(tr("已修改上次提交"), point, window, cx);
                }
                // 记下这条说明，下次可以从「最近用过的」里再拿
                let entry = this.entry.clone();
                this.app.update(cx, |app, cx| {
                    app.edit_memo(&entry, cx, |memo| memo.remember_message(&used))
                });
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
        let request = channel.git(&self.entry.path, ident_args());
        // 已经跳过钩子了还失败，就不是钩子的事
        let hooks = match commit.no_verify {
            true => Task::ready(Vec::new()),
            false => self.commit_hooks(cx),
        };
        cx.spawn_in(window, async move |this, cx| {
            let missing = matches!(request.await, Ok(out) if !out.success());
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

    /// 读提交用的作者。`git var GIT_AUTHOR_IDENT` 和提交时是同一套规则（仓库、全局配置、环境变量，
    /// 猜不出邮箱时失败），失败就是没设置。连接出错时不改，等下次再读。
    pub(super) fn load_author(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.channel.clone() else {
            return;
        };
        let request = channel.git(&self.entry.path, ident_args());
        self.changes.author_task = Some(cx.spawn(async move |this, cx| {
            let Ok(out) = request.await else {
                return;
            };
            let author = match out.success() {
                true => parse_ident(&String::from_utf8_lossy(&out.stdout)),
                false => None,
            };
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
            let where_ = ["rev-parse", "--git-path", "MERGE_MSG"].map(String::from);
            let path = channel.git(&repo, where_.to_vec()).await.ok()?;
            let path = String::from_utf8_lossy(&path.stdout).trim().to_string();
            if path.is_empty() {
                return None;
            }
            let out = channel
                .git(&repo, fr_core::workfile::read_args(&path))
                .await
                .ok()
                .filter(|out| out.success())?;
            let (_, body) = fr_core::workfile::split_read(&out.stdout)?;
            let message = String::from_utf8_lossy(body)
                .lines()
                .filter(|line| !line.starts_with('#'))
                .collect::<Vec<_>>()
                .join("\n")
                .trim()
                .to_string();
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
            let global = answer.checks.first().copied().unwrap_or(false);
            let set = |key: &str, value: &str| {
                let mut list = vec!["config".to_string()];
                if global {
                    list.push("--global".into());
                }
                list.extend([key.to_string(), value.to_string()]);
                Step::local(list)
            };
            let steps = vec![
                set("user.name", &answer.text),
                set("user.email", &answer.second),
            ];
            this.run_seq(
                tr("设置提交作者"),
                steps,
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

    pub(super) fn render_changes(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let c = colors(cx);
        let list_width = self.sizes(cx).changes_list;
        // 窗口很窄：文件列表在上（约占一半高，不要过滤那一行），改动在下
        if self.stacked_changes() {
            return v_flex()
                .size_full()
                .track_focus(&self.changes.focus)
                .on_key_down(cx.listener(Self::changes_key))
                .drag_over::<ExternalPaths>(|style, _, _, _| style)
                .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                    this.drop_patch(paths, window, cx)
                }))
                .child(
                    v_flex()
                        .h(relative(0.46))
                        .flex_none()
                        .border_b_1()
                        .border_color(c.border)
                        // 窄到上下排时没有过滤那一行：「显示」放在列表上面
                        .child(
                            h_flex()
                                .flex_none()
                                .h(px(34.))
                                .px_2()
                                .justify_end()
                                .child(self.render_view_menu(cx)),
                        )
                        .children(self.render_lists(c, cx))
                        .child(self.render_commit_box(c, cx)),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .child(self.render_stage_diff(c, cx)),
                )
                .into_any_element();
        }
        h_flex()
            .size_full()
            .track_focus(&self.changes.focus)
            .on_key_down(cx.listener(Self::changes_key))
            // 把补丁文件拖到这里：打开应用补丁的对话框
            .drag_over::<ExternalPaths>(|style, _, _, _| style)
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.drop_patch(paths, window, cx)
            }))
            .child(
                v_flex()
                    .w(px(list_width))
                    .flex_none()
                    .h_full()
                    .relative()
                    .child(self.render_list_bar(c, cx))
                    .children(self.render_lists(c, cx))
                    .child(self.render_commit_box(c, cx))
                    // 右边那条线就是分隔条：文件名太长看不全时把列表拉宽
                    .child(self.split_handle(Split::ChangesList, cx)),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.render_stage_diff(c, cx)),
            )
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

    /// 文件列表上面一行（第五版 `.chh`）：过滤框，「显示」（列表或目录树、已暂存单独列出、隐藏未跟踪的
    /// 文件），「⋯」（应用补丁、导出补丁）。
    fn render_list_bar(&mut self, _c: Colors, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .flex_none()
            .h(px(40.))
            .pl(px(12.))
            .pr(px(8.))
            .gap(px(2.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(ui::filter_field(&self.changes.filter, cx)),
            )
            .child(self.render_view_menu(cx))
            .child(super::more_tools("changes-list-more", self.patch_menu(cx)))
            .into_any_element()
    }

    /// 「显示」：列表还是目录树、已暂存的单独列出（分栏）还是和未暂存的列在一起（单列表）、隐藏未跟踪的
    /// 文件。
    pub(super) fn render_view_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let tree = self.app.read(cx).settings.file_tree;
        let hide = self.hide_untracked(cx);
        let single = self.single_list_on(cx);
        let (app, view) = (self.app.clone(), cx.entity().downgrade());
        div()
            .id("changes-view-tip")
            .flex_none()
            .tooltip(|window, cx| ui::tip(tr("显示"), window, cx))
            .child(
                Button::new("changes-view")
                    .ghost()
                    .small()
                    .icon(ui::icon(IconName::Eye))
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                        let set_tree = |on: bool| {
                            let (app, view) = (app.clone(), view.clone());
                            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                                app.update(cx, |app, cx| {
                                    app.update_settings(cx, |s| s.file_tree = on)
                                });
                                view.update(cx, |_, cx| cx.notify()).ok();
                            }
                        };
                        let (single_view, hide_app, hide_view) =
                            (view.clone(), app.clone(), view.clone());
                        menu.item(
                            PopupMenuItem::new(tr("列表"))
                                .checked(!tree)
                                .on_click(set_tree(false)),
                        )
                        .item(
                            PopupMenuItem::new(tr("目录树"))
                                .checked(tree)
                                .on_click(set_tree(true)),
                        )
                        .separator()
                        .item(
                            PopupMenuItem::new(tr("已暂存单独列出"))
                                .checked(!single)
                                .on_click(move |_, _, cx| {
                                    single_view
                                        .update(cx, |this, cx| this.set_single_list(!single, cx))
                                        .ok();
                                }),
                        )
                        .item(
                            PopupMenuItem::new(tr("隐藏未跟踪的文件"))
                                .checked(hide)
                                .on_click(move |_, _, cx| {
                                    hide_app.update(cx, |app, cx| {
                                        app.update_settings(cx, |s| s.hide_untracked = !hide)
                                    });
                                    hide_view
                                        .update(cx, |this, cx| this.hide_untracked_changed(cx))
                                        .ok();
                                }),
                        )
                    }),
            )
            .into_any_element()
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
                .p_3()
                .text_sm()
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
                .px_2()
                .gap_2()
                .text_xs()
                .text_color(c.muted)
                .child(
                    ui::clipped(
                        "hidden-untracked",
                        tf!("已隐藏 {n} 个未跟踪的文件", n = hidden),
                    )
                    .flex_shrink(1.),
                )
                .child(
                    div()
                        .id("show-untracked")
                        .flex_none()
                        .text_color(c.info)
                        .cursor_pointer()
                        .hover(|s| s.underline())
                        .child(tr("显示"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app.update(cx, |app, cx| {
                                app.update_settings(cx, |s| s.hide_untracked = false)
                            });
                            this.hide_untracked_changed(cx);
                        })),
                )
        });
        let dim = ui::tones(cx).dim;
        let (rows_height, rows_min) = match count {
            0 => (None, 0.),
            _ => (
                Some(listed as f32 * FILE_ROW_HEIGHT),
                listed.min(3) as f32 * FILE_ROW_HEIGHT,
            ),
        };
        let top = if area == Area::Staged { 12. } else { 0. };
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
            // 第五版 `.sh2`：标题、个数，右边弱化的操作
            .child(
                h_flex()
                    .h(px(30.))
                    .flex_none()
                    .pl(px(18.))
                    .pr(px(10.))
                    .gap(px(8.))
                    .text_size(ui::text_px(12.5))
                    .text_color(c.muted)
                    .child(title)
                    .child(
                        div()
                            .text_size(ui::text_px(12.))
                            .text_color(dim)
                            .child(count.to_string()),
                    )
                    .child(div().flex_1())
                    .when(picked > 1, |bar| {
                        let label = match area {
                            Area::Unstaged => tf!("暂存选中的 {picked} 项", picked),
                            Area::Staged => tf!("取消暂存选中的 {picked} 项", picked),
                        };
                        bar.child(
                            Button::new(SharedString::from(format!("{id}-picked")))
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
        let list = self.changes.list(area);
        let selected = self.changes.selected.clone();
        let multi = self.changes.multi_count(area) > 1;
        let tree = self.app.read(cx).settings.file_tree;
        range
            .filter_map(|row_ix| {
                let indent = |depth: usize| px(10. + depth as f32 * file_tree::INDENT);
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
                        let row = h_flex()
                            .id(("change-dir", row_ix))
                            .size_full()
                            .pl(indent(*depth))
                            .pr(px(6.))
                            .gap(px(5.))
                            .rounded(px(8.))
                            .text_size(ui::text_px(13.5))
                            .cursor_pointer()
                            .hover(|s| s.bg(c.hover))
                            .children(cells)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.changes.focus.focus(window, cx);
                                if !this.changes.folded.remove(&key) {
                                    this.changes.folded.insert(key.clone());
                                }
                                cx.notify();
                            }));
                        return Some(
                            div()
                                .h(px(FILE_ROW_HEIGHT))
                                .w_full()
                                .px(px(8.))
                                .child(row)
                                .into_any_element(),
                        );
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
                let is_selected = is_primary || in_multi;
                let (dir, name) = match entry.path.rsplit_once('/') {
                    Some((dir, name)) => (dir.to_string(), name.to_string()),
                    None => (String::new(), entry.path.clone()),
                };
                let full: SharedString = match &entry.orig_path {
                    Some(orig) => format!("{orig} → {}", entry.path).into(),
                    None => entry.path.clone().into(),
                };
                // 根目录下、没改名的：提示里的全名就是行里的名字，只在名字被省略时弹
                let bare = dir.is_empty() && entry.orig_path.is_none();
                let path = entry.path.clone();
                let menu = if in_multi {
                    self.multi_file_menu(area, cx)
                } else {
                    self.file_menu(area, entry, cx)
                };
                let menu_path = entry.path.clone();
                Some(
                    h_flex()
                        .id(("change-file", row_ix))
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
                        .size_full()
                        .pl(indent(depth))
                        .pr(px(6.))
                        // 树形里：前面空出箭头那么宽，小方块对着目录的图标、名字对着目录的名字
                        // （目录那一行箭头和图标、图标和名字之间各空 5）
                        .gap(px(if tree { 5. } else { 9. }))
                        .rounded(px(8.))
                        .text_size(ui::text_px(13.5))
                        .cursor_pointer()
                        // 右边显示的是哪个文件：多选时它的底色深一档
                        .when(is_primary, |d| d.bg(c.selected))
                        .when(in_multi && !is_primary, |d| d.bg(c.selected.opacity(0.55)))
                        .when(!is_selected, |d| d.hover(|s| s.bg(c.hover)))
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
                        .when(tree, |row| {
                            row.child(div().flex_none().w(px(file_tree::FILE_LEAD)))
                        })
                        .child(file_tree::kind_badge(kind.letter(), kind_color(kind, c)))
                        // 名字先占地方，放不下时省略中间：开头、结尾和扩展名都看得到。
                        // 目录用剩下的，至少留一点让人知道还有目录
                        .child(match bare {
                            true => ui::clipped(("change-name", row_ix), name)
                                .flex_shrink(1.)
                                .text_ellipsis_middle()
                                .into_any_element(),
                            false => div()
                                .flex_shrink(1.)
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis_middle()
                                .child(ui::one_line(name))
                                .into_any_element(),
                        })
                        // 树形里目录在上面的行里，这里不再写
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(if tree || dir.is_empty() { 0. } else { 36. }))
                                .truncate()
                                .text_xs()
                                .text_color(c.muted)
                                .when(!tree, |cell| cell.child(ui::one_line(dir))),
                        )
                        .when(!bare, |row| {
                            row.tooltip(move |window, cx| ui::tip(full.clone(), window, cx))
                        })
                        .context_menu(menu)
                        .map(|row| div().h(px(FILE_ROW_HEIGHT)).w_full().px(px(8.)).child(row))
                        .into_any_element(),
                )
            })
            .collect()
    }

    /// 提交框底下那一行放得下「修改上次提交」几个字（放不下只留图标）。估的：有没有作者头像、按钮
    /// 上的字多长、语言和界面字号都不一样。
    fn amend_words_fit(&self, label: &str, author: bool, cx: &App) -> bool {
        let sizes = self.sizes(cx);
        let width = match self.stacked_changes() {
            true => f32::from(self.content_viewport().width) - sizes.sidebar,
            false => sizes.changes_list,
        };
        let scale = ui::scale(cx);
        let text_width = |text: &str, size: f32| super::compare::text_width(text, size * scale);
        // 提交框两边的留白、卡片的内边距和边框
        let room = width - 48.;
        // 开关（两边留白、图标、字）、「最近使用」、作者头像、提交按钮（两边留白、字、右边的小箭头）、
        // 几样之间的空隙
        let need = 36.
            + text_width(tr("修改上次提交"), 13.)
            + 24. * scale
            + if author { 24. } else { 0. }
            + 40. * scale
            + text_width(label, 14.)
            + 14.;
        need <= room
    }

    fn render_commit_box(&mut self, c: Colors, cx: &mut Context<Self>) -> AnyElement {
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
        let label: SharedString = if amend {
            tr("修改上次提交").into()
        } else if detached {
            tr("提交到分离的 HEAD").into()
        } else if staged > 0 {
            tf!("提交（{staged} 个文件）", staged).into()
        } else {
            tr("提交").into()
        };
        let recent = self.recent_messages(cx);
        let recent_view = view.clone();
        let push_view = view.clone();
        let can_commit = !busy && (amend || staged > 0);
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
        // 提交按钮下面一行：未暂存的改动不会提交（左），提交说明首行的长度（右）
        let hidden = self.hidden_untracked(cx);
        let unstaged = self.changes.unstaged.len().saturating_sub(hidden);
        // 单列表里没有「全部暂存」：说勾方框
        let single = self.single_list_on(cx);
        let hint: Option<SharedString> = match (amend, staged, unstaged) {
            (_, _, 0) | (false, 0, _) => None,
            (_, _, n) => Some(tf!("{n} 个文件的改动未暂存，不会提交", n).into()),
        };
        let _ = single;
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
        let status_line = (hint.is_some() || title_len > 0).then(|| {
            h_flex()
                .h(px(16.))
                .px(px(4.))
                .gap_2()
                .text_xs()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(c.muted)
                        .children(hint.map(|hint| ui::clipped("commit-hint", hint))),
                )
                .when(title_len > 0, |line| {
                    line.child(
                        div()
                            .id("title-length")
                            .flex_none()
                            .text_color(title_color)
                            .child(tf!("首行 {n}/50", n = title_len))
                            .tooltip(|window, cx| {
                                ui::tip(tr("首行建议不超过 50 字符，最多 72 字符"), window, cx)
                            }),
                    )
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
                .p_2()
                .gap_1()
                .border_t_1()
                .border_color(c.border)
                .children(detached_note)
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Textarea::new(&self.changes.message).h(px(32.))),
                        )
                        .child(
                            Button::new("commit-compact")
                                .primary()
                                .small()
                                .label(match (amend, staged) {
                                    (true, _) => SharedString::from(tr("修改提交")),
                                    (false, 0) => tr("提交").into(),
                                    (false, n) => tf!("提交（{n}）", n).into(),
                                })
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
                                .icon(crate::ui::icon(IconName::ChevronUp))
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
                .icon(crate::ui::icon_small(IconName::ChevronDown))
                .tooltip(tr("收起提交框"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.changes.commit_expanded = false;
                    cx.notify();
                }))
        });
        let tones = ui::tones(cx);
        let (fg, hover) = (cx.theme().foreground, cx.theme().list_hover);
        // 作者：头像，悬停看名字和邮箱，点了改；没设置时是红色的问号
        let author = self.changes.author.clone().map(|author| {
            let (tip, face): (SharedString, Div) = match author {
                Some((name, email)) => (
                    tf!("作者：{name} <{email}>", name = name.clone(), email).into(),
                    ui::avatar(&name, 22., cx),
                ),
                None => (
                    tr("未设置提交作者").into(),
                    div()
                        .flex_none()
                        .size(px(22.))
                        .rounded_full()
                        .bg(c.danger.opacity(0.18))
                        .text_color(c.danger)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("?"),
                ),
            };
            div()
                .id("commit-author")
                .flex_none()
                .cursor_pointer()
                .child(face)
                .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                .on_click(cx.listener(|this, _, window, cx| this.author_dialog(None, window, cx)))
        });
        // 「修改上次提交」（第五版 `.tgl`）：开着时打勾、垫底色；这一行放不下时只留图标
        let amend_words = self.amend_words_fit(&label, author.is_some(), cx);
        let amend_toggle = h_flex()
            .id("amend")
            .flex_none()
            .h(px(28.))
            .pl(px(7.))
            .pr(px(if amend_words { 9. } else { 7. }))
            .gap(px(6.))
            .rounded(px(8.))
            .text_size(ui::text_px(13.))
            .text_color(if amend { fg } else { c.muted })
            .when(amend, |el| el.bg(c.selected))
            .when(busy, |el| el.opacity(0.45))
            .when(!busy, |el| {
                el.cursor_pointer()
                    .hover(|s| s.bg(hover).text_color(fg))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.set_amend(!amend, window, cx)),
                    )
            })
            .child(
                Icon::new(if amend {
                    IconName::Check
                } else {
                    IconName::PencilLine
                })
                .size(px(14.)),
            )
            .when(amend_words, |el| el.child(tr("修改上次提交")))
            .when(!amend_words, |el| {
                el.tooltip(|window, cx| ui::tip(tr("修改上次提交"), window, cx))
            });
        let recent_button = div()
            .id("recent-messages-tip")
            .flex_none()
            .tooltip(|window, cx| ui::tip(tr("最近使用"), window, cx))
            .child(
                Button::new("recent-messages")
                    .ghost()
                    .small()
                    .icon(crate::ui::icon(IconName::Clock))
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
        let _ = view;
        // 左半边是「提交」，右半边的小箭头里有「提交并推送」
        let commit_button = DropdownButton::new("commit-split")
            .primary()
            .small()
            // 和 Fork 一样，没暂存东西时按钮变灰；Ctrl+Enter 仍会提示原因
            .disabled(!can_commit)
            .button(
                Button::new("commit")
                    .label(label)
                    .tooltip("Ctrl+Enter")
                    .loading(committing)
                    .on_click(cx.listener(|this, _, window, cx| this.commit(window, cx))),
            )
            // 按钮在窗口最底下，菜单往上开，不盖住按钮自己
            .dropdown_menu_with_anchor(Anchor::BottomRight, move |menu, _, _| {
                let view = push_view.clone();
                let (fixup_view, skip_view) = (view.clone(), view.clone());
                let menu = menu.item(
                    PopupMenuItem::new(if amend {
                        tr("修改上次提交并推送")
                    } else {
                        tr("提交并推送")
                    })
                    .on_click(move |_, window, cx| {
                        view.update(cx, |this, cx| this.commit_then(true, false, window, cx))
                            .ok();
                    }),
                );
                // 把已暂存的改动补进更早的提交，不新增提交
                let menu = match amend {
                    true => menu,
                    false => menu.item(PopupMenuItem::new(tr("并入之前的提交…")).on_click(
                        move |_, window, cx| {
                            fixup_view
                                .update(cx, |this, cx| this.fixup_dialog(None, window, cx))
                                .ok();
                        },
                    )),
                };
                menu.separator().item(
                    PopupMenuItem::new(if amend {
                        tr("修改上次提交，跳过钩子（--no-verify）")
                    } else {
                        tr("提交，跳过钩子（--no-verify）")
                    })
                    .on_click(move |_, window, cx| {
                        skip_view
                            .update(cx, |this, cx| this.commit_then(false, true, window, cx))
                            .ok();
                    }),
                )
            });
        v_flex()
            .flex_none()
            .px(px(10.))
            .pt(px(8.))
            .pb(px(12.))
            .gap(px(6.))
            .children(detached_note)
            .child(
                v_flex()
                    .pt(px(12.))
                    .pl(px(14.))
                    .pr(px(12.))
                    .pb(px(8.))
                    .gap(px(6.))
                    .rounded(px(16.))
                    .border_1()
                    .border_color(c.border)
                    .bg(tones.card)
                    .child(
                        h_flex()
                            .items_start()
                            .child(
                                Textarea::new(&self.changes.message)
                                    .appearance(false)
                                    .bordered(false)
                                    .p_0()
                                    .h(px(68.))
                                    .text_size(ui::text_px(14.)),
                            )
                            .children(collapse),
                    )
                    .child(
                        h_flex()
                            .gap(px(2.))
                            .child(amend_toggle)
                            .child(recent_button)
                            .child(div().flex_1())
                            .children(author)
                            .child(div().w(px(6.)))
                            .child(commit_button),
                    ),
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
            let unborn = self.status.as_ref().is_some_and(|s| s.head.is_none());
            let text = if self.changes.unstaged.is_empty() && self.changes.staged.is_empty() {
                // 新仓库落在这里（还没有提交）：说下一步
                match unborn {
                    true => tr("暂无提交。新建或修改文件后，暂存并提交。"),
                    false => tr("工作区和暂存区均无改动"),
                }
            } else if self.changes.selected.is_some() {
                tr("正在读取改动…")
            } else {
                tr("选择文件以查看改动")
            };
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(c.muted)
                .child(text)
                .into_any_element();
        }
        self.note_split_on(cx);
        let idle = self.op.is_none();
        let ws = self.ignore_ws;
        let line_ops = idle && !self.changes.diff_stale && !ws;
        let split_on = self.split_on(cx);
        // 并排开着，改动区却不够宽：暂以上下排显示，上面说一句
        let narrow_strip = (self.split_mode(cx)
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
            .filter(|_| ws)
            .map(|note| diff_tools::info_strip("changes-ws-note", note, cx));
        let single = self.single_list_on(cx);
        let area_switch = self.single_area_switch(cx);
        let ws_toggle = self.ws_toggle("diff-ignore-ws", cx);
        let ws_toggle_alone = self.ws_toggle("diff-ignore-ws-alone", cx);
        let search_toggle = self.search_toggle(Where::Changes, cx);
        let search_bar = self.render_diff_search(Where::Changes, cx);
        let search_marks = self.search_decorations(Where::Changes, cx);
        let Some(diff) = &self.changes.diff else {
            return div().into_any_element();
        };
        let area = diff.area;
        let count = if diff.editable() {
            diff.selected_count()
        } else {
            0
        };
        let title = match &diff.entry.orig_path {
            Some(orig) => format!("{orig} → {}", diff.entry.path),
            None => diff.entry.path.clone(),
        };
        let entry = diff.entry.clone();
        let rows = diff.rows.len();
        let widest = diff.widest;
        let scroll = diff.scroll.clone();
        let notice = diff.notice.clone();
        let error = diff.error.clone();
        let split = split_on && diff.editable();
        let split_state = self.changes.split.clone();
        // 图片不显示「二进制文件有差异」那一行，显示两张图
        let image = self.changes.image.clone().filter(|_| !diff.editable());
        let notice = notice.filter(|_| image.is_none());
        // 只有空白不同的文件，忽略空白以后什么都不剩：说清楚是因为忽略了空白，并留着那个开关
        let ws_empty = ws && !diff.editable() && image.is_none() && rows == 0 && error.is_none();
        let notice = match notice {
            Some(text) if ws_empty && text == tr("没有内容改动") => {
                Some(tr("忽略空白后无差异").into())
            }
            other => other,
        };
        // 怎么看改动的两个开关，放在选行那一行的右边
        let toggles = h_flex()
            .flex_none()
            .gap_1()
            .child(search_toggle)
            .child(ws_toggle)
            .child(
                Button::new("diff-whole-file")
                    .xsmall()
                    .ghost()
                    .icon(crate::ui::icon(IconName::UnfoldVertical))
                    .selected(self.changes.whole_file)
                    .tooltip(tr("显示整个文件"))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_whole_file(cx))),
            )
            .child(
                Button::new("diff-split")
                    .xsmall()
                    .ghost()
                    .icon(crate::ui::icon(IconName::Columns2))
                    .selected(self.split_mode(cx))
                    .tooltip(tr("并排显示：旧版在左，新版在右"))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_split(cx))),
            );

        let tones = ui::tones(cx);
        let kind = match area {
            Area::Unstaged => entry.unstaged,
            Area::Staged => entry.staged,
        };
        let (dir, leaf) = match entry.path.rsplit_once('/') {
            Some((dir, leaf)) => (dir.to_string(), leaf.to_string()),
            None => (String::new(), entry.path.clone()),
        };
        let mut bar = h_flex()
            .h(px(44.))
            .flex_none()
            .pl(px(14.))
            .pr(px(8.))
            .gap(px(9.))
            .bg(tones.card)
            .border_b_1()
            .border_color(c.border)
            .children(kind.map(|kind| file_tree::kind_badge(kind.letter(), kind_color(kind, c))))
            .child(
                div()
                    .id("stage-diff-title")
                    .flex_shrink(1.)
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis_middle()
                    .text_size(ui::text_px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(ui::one_line(leaf))
                    .tooltip({
                        let title: SharedString = title.into();
                        move |window, cx| ui::tip(title.clone(), window, cx)
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(ui::text_px(12.5))
                    .text_color(tones.dim)
                    .child(ui::one_line(dir)),
            )
            .children(area_switch);
        // 选中了行：标题栏里对整个文件的操作换成对选中行的
        let picked = (diff.editable() && count > 0).then(|| {
            let said = div()
                .flex_none()
                .text_xs()
                .text_color(c.muted)
                .child(tf!("已选中 {count} 行", count));
            match area {
                Area::Unstaged => h_flex()
                    .flex_none()
                    .gap_2()
                    .child(said)
                    .child(
                        Button::new("stage-lines")
                            .small()
                            .primary()
                            .label(tr("暂存所选行"))
                            .when(ws, |b| b.tooltip(diff_tools::ws_blocked()))
                            .disabled(!line_ops)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.apply_selection(None, window, cx)
                            })),
                    )
                    .child(
                        Button::new("discard-lines")
                            .small()
                            .ghost()
                            .label(tr("丢弃所选行…"))
                            .when(ws, |b| b.tooltip(diff_tools::ws_blocked()))
                            .disabled(!line_ops)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.discard_selection(None, window, cx)
                            })),
                    ),
                Area::Staged => h_flex().flex_none().gap_2().child(said).child(
                    Button::new("unstage-lines")
                        .small()
                        .label(tr("取消暂存所选行"))
                        .when(ws, |b| b.tooltip(diff_tools::ws_blocked()))
                        .disabled(!line_ops)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.apply_selection(None, window, cx)
                        })),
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
        let whole_file = picked.is_none();
        bar = bar.children(picked);
        bar = match area {
            Area::Unstaged => {
                let conflicted = entry.unstaged == Some(Kind::Conflicted);
                let (stage, discard) = (entry.clone(), entry.clone());
                let merge_path = entry.path.clone();
                bar.when(conflicted && whole_file, |bar| {
                    bar.child(
                        Button::new("merge-editor")
                            .small()
                            .primary()
                            .label(tr("解决冲突…"))
                            .disabled(!idle)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_merge_editor(merge_path.clone(), window, cx)
                            })),
                    )
                })
                // 单列表里暂存靠行首的方框，不再放「暂存文件」（有冲突时的「标记为已解决」留着）
                .when(whole_file && (conflicted || !single), |bar| {
                    bar.child(
                        Button::new("stage-file")
                            .small()
                            .label(if conflicted {
                                tr("标记为已解决")
                            } else {
                                tr("暂存文件")
                            })
                            .disabled(!idle)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.stage_file(&stage, window, cx)
                            })),
                    )
                })
                .when(whole_file && !conflicted, |bar| {
                    bar.child(
                        Button::new("discard-file")
                            .small()
                            .ghost()
                            .label(tr("丢弃文件…"))
                            .disabled(!idle)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.discard_file(&discard, window, cx)
                            })),
                    )
                })
            }
            Area::Staged => bar.when(whole_file && !single, |bar| {
                bar.child(
                    Button::new("unstage-file")
                        .small()
                        .label(tr("取消暂存文件"))
                        .disabled(!idle)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.unstage_file(&entry, window, cx)
                        })),
                )
            }),
        };

        let bar = match (diff.editable(), ws_empty) {
            (true, _) => bar
                .child(
                    div()
                        .flex_none()
                        .w(px(1.))
                        .h(px(18.))
                        .mx(px(2.))
                        .bg(tones.line_strong),
                )
                .child(toggles),
            (false, true) => bar.child(ws_toggle_alone),
            (false, false) => bar,
        };
        let body = match error {
            Some(err) => div()
                .p_3()
                .text_sm()
                .text_color(c.danger)
                .child(err)
                .into_any_element(),
            None if image.is_some() => div().size_full().children(image).into_any_element(),
            // 并排：组件库的改动视图，文件名那一条我们自己已经有了。两侧各占一半，长行在本侧折行
            // （不折的话两侧各按最长一行的宽度排，行一长画面里只剩左边那一侧）
            None if split => Diff::new(&split_state)
                .line_number(true)
                .syntax_highlight(true)
                .soft_wrap(true)
                .decorations(search_marks)
                .header_visible(false)
                .size_full()
                .into_any_element(),
            None => uniform_list(
                "stage-diff",
                rows,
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
            v_flex()
                .size_full()
                .rounded(px(12.))
                .border_1()
                .border_color(c.border)
                .bg(cx.theme().background)
                .overflow_hidden()
                .track_focus(&self.changes.diff_focus)
                .on_key_down(cx.listener(Self::diff_key))
                .on_action(cx.listener(|this, _: &crate::DiffLineUp, _, cx| {
                    this.split_step(false, false, cx)
                }))
                .on_action(cx.listener(|this, _: &crate::DiffLineDown, _, cx| {
                    this.split_step(true, false, cx)
                }))
                .on_action(cx.listener(|this, _: &crate::DiffExtendUp, _, cx| {
                    this.split_step(false, true, cx)
                }))
                .on_action(cx.listener(|this, _: &crate::DiffExtendDown, _, cx| {
                    this.split_step(true, true, cx)
                }))
                .child(bar)
                .children(search_bar)
                .children(narrow_strip)
                .children(ws_strip)
                .when_some(notice, |d, notice| {
                    d.child(
                        div()
                            .px_3()
                            .py_1()
                            .flex_none()
                            .text_xs()
                            .text_color(c.muted)
                            .border_b_1()
                            .border_color(c.border)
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
                            split.then(|| self.rewrap_guard(super::diff_tools::SplitAt::Changes)),
                        )
                        .child(crate::zoom::wheel_zoom(self.app.clone())),
                );
        div()
            .size_full()
            .pr(px(12.))
            .pb(px(12.))
            .child(frame)
            .into_any_element()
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
        let warning = cx.theme().warning;
        let (found_bg, current_bg) = (warning.opacity(0.35), warning.opacity(0.8));
        let search = self.diff_search.at(Where::Changes);
        let size = crate::zoom::code_size(cx);
        let row_height = diff_row_height(size);
        range
            .filter_map(|ix| {
                let text = diff.texts.get(ix)?.clone();
                Some(match diff.rows[ix] {
                    Row::Meta => h_flex()
                        .id(ix)
                        .h(px(row_height))
                        .w_full()
                        .px_3()
                        .font_family(crate::fonts::mono())
                        .text_size(px(size - 1.))
                        .text_color(c.muted)
                        .child(text)
                        .into_any_element(),
                    Row::Hunk(h) => {
                        // 按钮在前、标题在后：窗口窄、标题长的时候按钮不会被挤到右边看不见的地方
                        let title = div()
                            .flex_none()
                            .font_family(crate::fonts::mono())
                            .text_size(px(size - 1.))
                            .text_color(c.muted)
                            .child(text);
                        let mut row = h_flex()
                            .id(ix)
                            .h(px(row_height))
                            .w_full()
                            .px_3()
                            .gap_2()
                            .bg(c.hunk)
                            .border_t_1()
                            .border_color(c.border);
                        if editable {
                            row = match area {
                                Area::Unstaged => row
                                    .child(
                                        Button::new(("stage-hunk", h))
                                            .xsmall()
                                            .label(tr("暂存此块"))
                                            .when(ws, |b| b.tooltip(diff_tools::ws_blocked()))
                                            .disabled(!line_ops)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.apply_selection(Some(h), window, cx)
                                            })),
                                    )
                                    .child(
                                        Button::new(("discard-hunk", h))
                                            .xsmall()
                                            .ghost()
                                            .label(tr("丢弃此块…"))
                                            .when(ws, |b| b.tooltip(diff_tools::ws_blocked()))
                                            .disabled(!line_ops)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.discard_selection(Some(h), window, cx)
                                            })),
                                    ),
                                Area::Staged => row.child(
                                    Button::new(("unstage-hunk", h))
                                        .xsmall()
                                        .label(tr("取消暂存此块"))
                                        .when(ws, |b| b.tooltip(diff_tools::ws_blocked()))
                                        .disabled(!line_ops)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.apply_selection(Some(h), window, cx)
                                        })),
                                ),
                            };
                        }
                        row.child(title).into_any_element()
                    }
                    Row::Line(h, l) => {
                        let line = &diff.file.hunks[h].lines[l];
                        let (sign, bg, mark) = match line.kind {
                            LineKind::Added => ("+", Some(c.added), c.added_mark),
                            LineKind::Removed => ("-", Some(c.removed), c.removed_mark),
                            LineKind::Context => ("", None, c.added_mark),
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
                        }
                        let bg = if diff.selected[ix] {
                            Some(c.picked)
                        } else {
                            bg
                        };
                        // 改了的行：鼠标停上去，符号那一格换成一个小按钮，点一下只暂存（已暂存一栏是取消
                        // 暂存）这一行，不用先选再按空格
                        let one_line = editable && line_ops && line.kind != LineKind::Context;
                        let (glyph, tip) = match area {
                            Area::Unstaged => (IconName::Plus, tr("暂存此行")),
                            Area::Staged => (IconName::Minus, tr("取消暂存此行")),
                        };
                        let sign_cell = div()
                            .w(px(16.))
                            .flex_none()
                            .relative()
                            .text_color(c.muted)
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
                                        .left_0()
                                        .size(px(16.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded(px(3.))
                                        .bg(c.hunk)
                                        .border_1()
                                        .border_color(c.border)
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
                            .font_family(crate::fonts::mono())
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
                            .child(line_number(line.old_no, c))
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

/// 问 git 当前提交用的作者。
fn ident_args() -> Vec<String> {
    ["var", "GIT_AUTHOR_IDENT"].map(String::from).to_vec()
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

/// `git var GIT_AUTHOR_IDENT` 的输出（`名称 <邮箱> 时间 时区`）里的名称和邮箱。
fn parse_ident(text: &str) -> Option<(String, String)> {
    let open = text.find('<')?;
    let close = open + text[open..].find('>')?;
    let name = text[..open].trim().to_string();
    let email = text[open + 1..close].trim().to_string();
    (!email.is_empty()).then_some((name, email))
}

/// `git branch -r --contains --format=%(refname:lstrip=2)` 列出的远程分支名；`origin/HEAD` 只是
/// 指向默认分支的别名，不算（用 `refname:short` 时它显示成「origin」，认不出来，所以用 lstrip）。
fn remote_names(out: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(out)
        .lines()
        .map(str::trim)
        .filter(|name| !name.is_empty() && !name.ends_with("/HEAD"))
        .map(str::to_string)
        .collect()
}

/// 暂存区相对 HEAD 的样子：HEAD 指向哪个提交，加上每个已暂存的文件（路径、原路径、改动类型、
/// 暂存区里的模式和对象号）。工作区那一边的变化不算：agent 一直在改别的文件时照样能提交。
type StagedSnapshot = (
    Option<String>,
    Vec<(String, Option<String>, Option<Kind>, Option<String>)>,
);

fn staged_snapshot(status: &Status) -> StagedSnapshot {
    let mut staged: Vec<_> = status
        .entries
        .iter()
        .filter(|e| e.staged.is_some())
        .map(|e| {
            (
                e.path.clone(),
                e.orig_path.clone(),
                e.staged,
                e.index.clone(),
            )
        })
        .collect();
    staged.sort_by(|a, b| a.0.cmp(&b.0));
    (status.head.clone(), staged)
}

/// 丢弃前核对内容时发现文件在确认期间又被改过（见 `RepoView::verify_content_then`）。
fn discard_changed() -> &'static str {
    tr("文件在确认期间有新的改动，未丢弃。请查看最新改动后重试。")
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

fn line_number(n: Option<u32>, c: Colors) -> Div {
    h_flex()
        .w(px(48.))
        .flex_none()
        .justify_end()
        .pr_2()
        .text_size(crate::ui::text_px(12.))
        .text_color(c.muted)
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
