//! 左栏（`docs/design/visual-refresh/`）：这一页的内容（工作区和仓库在窗口的标签行上）。Git 页：本地
//! 修改、所有提交等几个去处固定在上面，下面过滤框、分支、远程、标签、贮藏、子模块单独滚；
//! 文件页见 [`super::files_view`]。
//!
//! 分支、远程分支、标签按名字里的 `/` 排成目录树；远程分支先按远程分，每个远程一个文件夹
//! （刚添加、还没获取到分支的远程也有，是空的）。文件夹和分组都可以收起。
//!
//! 单击分支、标签：在提交图里跳到它指向的提交；双击本地分支：切换过去；
//! 双击远程分支：切到同名本地分支，没有就新建一个跟踪它的。
//! 过滤框里输几个字，只留名字里有这几个字的分支、标签、贮藏，文件夹全部展开。
//!
//! 收起左栏就整个不画（标题栏左上角、Ctrl+Shift+B），见 [`super::layout`]。

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashSet};
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;

use fr_core::i18n::{tr, trc};
use fr_core::refs::Refs;
use fr_core::tf;
use fr_ui::side_row::{self, PAD_LEFT, PAD_RIGHT, ROW_HEIGHT, ROW_LEFT, ROW_RADIUS, ROW_RIGHT};
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Icon, VirtualListScrollHandle, h_flex, v_flex, v_virtual_list,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::layout::Split;
use super::{Mode, Page, RepoView};

/// 分组标题的高度，和它上面空出来的
const HEAD_HEIGHT: f32 = 30.;
const HEAD_GAP: f32 = 10.;
/// 目录树每深一层往右缩进多少：和上一层的名字对齐（箭头 13 加间距 10）。
const INDENT: f32 = 23.;
/// 分组标题的悬停：「+」、清理、收起的箭头这时才出现
const HEAD_GROUP: &str = "side-head";

/// 左栏最前面导航的几行（本地修改……找回提交）有几个：它们固定在上面，不进虚拟列表。
fn nav_len(rows: &[SideRow]) -> usize {
    (rows.iter())
        .take_while(|row| {
            matches!(
                row.item,
                SideItem::Changes
                    | SideItem::History
                    | SideItem::Compare
                    | SideItem::Recover
                    | SideItem::SubRepos
                    | SideItem::Worktrees
                    | SideItem::Requests
            )
        })
        .count()
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum SideSection {
    Branches,
    Remotes,
    Tags,
    Stashes,
    Submodules,
}

impl SideSection {
    pub(super) fn title(self) -> &'static str {
        match self {
            // 分组的标题在英文里是复数（Branches），和按钮上的同一个词（Branch）分开翻
            SideSection::Branches => trc("分组", "分支"),
            SideSection::Remotes => trc("分组", "远程"),
            SideSection::Tags => trc("分组", "标签"),
            SideSection::Stashes => trc("分组", "贮藏"),
            SideSection::Submodules => trc("分组", "子模块"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum SideItem {
    Changes,
    History,
    /// 子仓库总览；仓库目录里面有别的仓库时才有这一行
    SubRepos,
    /// 工作树总览
    Worktrees,
    /// 合并请求；平台看得了的才有
    Requests,
    /// 比较两端
    Compare,
    /// 找回提交
    Recover,
    Header(SideSection),
    /// 没有远程时「远程」下面那一行
    AddRemote,
    /// 目录树里的文件夹；数字是它的键（`前缀/路径`）的哈希
    Folder(u64),
    /// 一个远程（远程分支树的第一层）；下标对着 [`RepoView::side_remotes`]
    RemoteRoot(usize),
    Branch(usize),
    Remote(usize),
    Tag(usize),
    Stash(usize),
    Submodule(usize),
}

impl SideItem {
    /// 单独占一页的那几行的名字。
    fn page(self) -> Option<&'static str> {
        Some(match self {
            SideItem::Changes => tr("本地修改"),
            SideItem::History => tr("所有提交"),
            SideItem::SubRepos => tr("子仓库"),
            SideItem::Worktrees => tr("工作树"),
            SideItem::Compare => tr("比较"),
            SideItem::Recover => tr("找回提交"),
            _ => return None,
        })
    }
}

/// 侧栏里的一行。
#[derive(Clone, Debug, PartialEq)]
struct SideRow {
    item: SideItem,
    /// 缩进几层
    depth: usize,
    /// 显示的字：文件夹和叶子是路径的最后一段
    label: String,
    /// 文件夹、远程的收起键
    key: Option<String>,
    /// 文件夹、分组是不是展开着
    open: bool,
    /// 文件夹、分组里有几项
    count: usize,
    /// 置顶的分支（排在「分支」最上面的那几行）
    pinned: bool,
}

impl SideRow {
    /// 单独占一页的那几行、分组标题：没有缩进、没有收起键。
    fn flat(item: SideItem, count: usize) -> Self {
        Self {
            item,
            depth: 0,
            label: String::new(),
            key: None,
            open: false,
            count,
            pinned: false,
        }
    }

    fn height(&self) -> f32 {
        match self.item {
            SideItem::Header(_) => HEAD_GAP + HEAD_HEIGHT,
            _ => ROW_HEIGHT,
        }
    }
}

/// 目录树里的一行（还没对应到侧栏的具体项）。
#[derive(Clone, Debug, PartialEq)]
enum TreeRow {
    Folder {
        /// 从树根到这个文件夹的完整路径
        path: String,
        name: String,
        depth: usize,
        leaves: usize,
        open: bool,
    },
    Leaf {
        /// 调用的人给的下标（分支在 `refs.branches` 里的位置等）
        index: usize,
        name: String,
        depth: usize,
    },
}

#[derive(Default)]
struct TreeNode<'a> {
    folders: BTreeMap<&'a str, TreeNode<'a>>,
    leaves: Vec<(&'a str, usize)>,
}

impl TreeNode<'_> {
    fn count(&self) -> usize {
        self.leaves.len() + self.folders.values().map(TreeNode::count).sum::<usize>()
    }
}

/// 把带 `/` 的名字排成目录树：同一层里文件夹在前、叶子在后，各自按名字排。
/// `collapsed` 说哪些文件夹（按完整路径）收着，收着的不往下列。
fn tree_rows(names: &[(&str, usize)], collapsed: &dyn Fn(&str) -> bool) -> Vec<TreeRow> {
    let mut root = TreeNode::default();
    for (name, index) in names {
        let mut node = &mut root;
        let mut parts = name.split('/').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_some() {
                node = node.folders.entry(part).or_default();
            } else {
                node.leaves.push((part, *index));
            }
        }
    }
    fn walk(
        node: &TreeNode,
        prefix: &str,
        depth: usize,
        collapsed: &dyn Fn(&str) -> bool,
        out: &mut Vec<TreeRow>,
    ) {
        for (name, child) in &node.folders {
            let path = if prefix.is_empty() {
                name.to_string()
            } else {
                format!("{prefix}/{name}")
            };
            let open = !collapsed(&path);
            out.push(TreeRow::Folder {
                path: path.clone(),
                name: name.to_string(),
                depth,
                leaves: child.count(),
                open,
            });
            if open {
                walk(child, &path, depth + 1, collapsed, out);
            }
        }
        let mut leaves = node.leaves.clone();
        leaves.sort_by_key(|(name, _)| name.to_lowercase());
        for (name, index) in leaves {
            out.push(TreeRow::Leaf {
                index,
                name: name.to_string(),
                depth,
            });
        }
    }
    let mut out = Vec::new();
    walk(&root, "", 0, collapsed, &mut out);
    out
}

fn key_hash(key: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    key.hash(&mut hasher);
    hasher.finish()
}

pub(super) struct Sidebar {
    /// 收起的分组
    collapsed: HashSet<SideSection>,
    /// 收起的文件夹和远程，按键（`前缀/路径`）记
    folded: HashSet<String>,
    filter: Entity<InputState>,
    scroll: VirtualListScrollHandle,
    /// 选中的项
    pub(super) selected: SideItem,
    /// 侧栏的键盘焦点：上下键换选中的项，回车等于双击
    focus: FocusHandle,
    /// 这一帧的行：画侧栏时算一遍，列表画行时接着用（原来行数、画行各算一遍整棵树，
    /// 标签有几千个时每次重画都要建两遍）
    rows: Rc<Vec<SideRow>>,
    /// 多选的分支或标签（Ctrl、Shift 加点击），完整的引用名；只算同一类的，两个以上才算多选
    pub(super) multi: Vec<String>,
    /// Shift 连选从哪一个算起
    multi_anchor: Option<String>,
}

impl Sidebar {
    pub(super) fn new(window: &mut Window, cx: &mut Context<RepoView>) -> (Self, Subscription) {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(tr("过滤分支、标签…")));
        let subscription = cx.subscribe(&filter, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let sidebar = Self {
            // 标签可能有几千个，默认收起
            collapsed: HashSet::from([SideSection::Tags]),
            folded: HashSet::new(),
            filter,
            scroll: VirtualListScrollHandle::new(),
            selected: SideItem::History,
            focus: cx.focus_handle(),
            rows: Rc::default(),
            multi: Vec::new(),
            multi_anchor: None,
        };
        (sidebar, subscription)
    }
}

impl RepoView {
    /// 换了界面语言：过滤框里的提示文字是建的时候定的，要重新设一遍。
    pub(super) fn retranslate_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar.filter.update(cx, |state, cx| {
            state.set_placeholder(tr("过滤分支、标签…"), window, cx)
        });
    }

    /// 侧栏「远程」下面第一层的远程名：配置里的远程，加上远程分支名字里出现的（按名字排）。
    pub(super) fn side_remotes(&self) -> Vec<String> {
        let mut names: Vec<String> = self.remote_names.clone();
        for remote in &self.refs.remotes {
            if let Some((first, _)) = remote.name.split_once('/')
                && !names.iter().any(|n| n == first)
            {
                names.push(first.to_string());
            }
        }
        names.sort();
        names
    }

    fn sidebar_rows(&self, cx: &App) -> Vec<SideRow> {
        let needle = self.sidebar.filter.read(cx).value().trim().to_lowercase();
        let filtering = !needle.is_empty();
        let matches = |name: &str| !filtering || name.to_lowercase().contains(&needle);
        let folded = &self.sidebar.folded;
        let mut rows = vec![
            SideRow::flat(SideItem::Changes, self.change_count()),
            SideRow::flat(SideItem::History, 0),
            SideRow::flat(SideItem::Compare, 0),
        ];
        // 名字照平台的叫法
        if let Some(spot) = self.forge_spot().filter(|spot| spot.page) {
            rows.push(SideRow {
                label: spot.heading.clone(),
                ..SideRow::flat(SideItem::Requests, 0)
            });
        }
        if self.has_subs() {
            rows.push(SideRow::flat(SideItem::SubRepos, self.sub_count()));
        }
        if self.has_worktrees_item() {
            rows.push(SideRow::flat(SideItem::Worktrees, self.live_worktrees()));
        }
        rows.push(SideRow::flat(SideItem::Recover, 0));
        // 一棵目录树 → 侧栏的行。`prefix` 是收起键的前缀，`base` 是这棵树整体缩进几层
        let push_tree = |rows: &mut Vec<SideRow>,
                         names: &[(&str, usize)],
                         prefix: &str,
                         base: usize,
                         leaf: &dyn Fn(usize) -> SideItem| {
            let collapsed = |path: &str| !filtering && folded.contains(&format!("{prefix}/{path}"));
            for row in tree_rows(names, &collapsed) {
                rows.push(match row {
                    TreeRow::Folder {
                        path,
                        name,
                        depth,
                        leaves,
                        open,
                    } => {
                        let key = format!("{prefix}/{path}");
                        SideRow {
                            item: SideItem::Folder(key_hash(&key)),
                            depth: base + depth,
                            label: name,
                            key: Some(key),
                            open,
                            count: leaves,
                            pinned: false,
                        }
                    }
                    TreeRow::Leaf { index, name, depth } => SideRow {
                        item: leaf(index),
                        depth: base + depth,
                        label: name,
                        key: None,
                        open: false,
                        count: 0,
                        pinned: false,
                    },
                });
            }
        };
        let header = |rows: &mut Vec<SideRow>, section: SideSection, count: usize| -> bool {
            let open = filtering || !self.sidebar.collapsed.contains(&section);
            rows.push(SideRow {
                open,
                ..SideRow::flat(SideItem::Header(section), count)
            });
            open
        };

        // 分支
        let branches: Vec<(&str, usize)> = self
            .refs
            .branches
            .iter()
            .enumerate()
            .filter(|(_, b)| matches(&b.name))
            .map(|(i, b)| (b.name.as_ref(), i))
            .collect();
        if header(&mut rows, SideSection::Branches, branches.len()) {
            // 置顶的排在最上面，写全名、不进目录树；剩下的照旧排成树
            let pinned_names = self.pinned_branches(cx);
            let pinned: Vec<(&str, usize)> = pinned_names
                .iter()
                .filter_map(|name| branches.iter().find(|(branch, _)| branch == name).copied())
                .collect();
            let rest: Vec<(&str, usize)> = branches
                .iter()
                .filter(|(name, _)| !pinned.iter().any(|(pinned, _)| pinned == name))
                .copied()
                .collect();
            for (name, index) in &pinned {
                rows.push(SideRow {
                    item: SideItem::Branch(*index),
                    depth: 1,
                    label: name.to_string(),
                    key: None,
                    open: false,
                    count: 0,
                    pinned: true,
                });
            }
            push_tree(&mut rows, &rest, "b", 1, &SideItem::Branch);
        }

        // 远程：第一层是各个远程，下面是它的分支
        let remotes = self.side_remotes();
        let remote_branches: Vec<(&str, usize)> = self
            .refs
            .remotes
            .iter()
            .enumerate()
            .filter(|(_, b)| matches(&b.name))
            .map(|(i, b)| (b.name.as_ref(), i))
            .collect();
        if header(&mut rows, SideSection::Remotes, remote_branches.len()) {
            if remotes.is_empty() && !filtering {
                rows.push(SideRow {
                    depth: 1,
                    ..SideRow::flat(SideItem::AddRemote, 0)
                });
            }
            for (ri, remote) in remotes.iter().enumerate() {
                let under: Vec<(&str, usize)> = remote_branches
                    .iter()
                    .filter_map(|(name, i)| {
                        name.strip_prefix(remote.as_str())
                            .and_then(|rest| rest.strip_prefix('/'))
                            .map(|rest| (rest, *i))
                    })
                    .collect();
                // 过滤时，没有匹配分支的远程不列
                if filtering && under.is_empty() {
                    continue;
                }
                let key = format!("r/{remote}");
                let open = filtering || !folded.contains(&key);
                rows.push(SideRow {
                    item: SideItem::RemoteRoot(ri),
                    depth: 1,
                    label: remote.clone(),
                    key: Some(key.clone()),
                    open,
                    count: under.len(),
                    pinned: false,
                });
                if open {
                    push_tree(&mut rows, &under, &key, 2, &SideItem::Remote);
                }
            }
        }

        // 标签
        let tags: Vec<(&str, usize)> = self
            .refs
            .tags
            .iter()
            .enumerate()
            .filter(|(_, t)| matches(&t.name))
            .map(|(i, t)| (t.name.as_ref(), i))
            .collect();
        if header(&mut rows, SideSection::Tags, tags.len()) {
            push_tree(&mut rows, &tags, "t", 1, &SideItem::Tag);
        }

        // 贮藏、子模块：不分文件夹
        let flat = |rows: &mut Vec<SideRow>,
                    section: SideSection,
                    names: Vec<(String, usize)>,
                    leaf: &dyn Fn(usize) -> SideItem| {
            if header(rows, section, names.len()) {
                rows.extend(names.into_iter().map(|(label, i)| SideRow {
                    item: leaf(i),
                    depth: 1,
                    label,
                    key: None,
                    open: false,
                    count: 0,
                    pinned: false,
                }));
            }
        };
        let stashes = self
            .refs
            .stashes
            .iter()
            .enumerate()
            .map(|(i, s)| (stash_label(&s.message), i))
            .filter(|(label, _)| matches(label))
            .collect();
        if !self.refs.stashes.is_empty() {
            flat(&mut rows, SideSection::Stashes, stashes, &SideItem::Stash);
        }
        // 没有子模块的仓库不显示这一组
        if !self.submodules.is_empty() {
            let submodules: Vec<(String, usize)> = self
                .submodules
                .iter()
                .enumerate()
                .filter(|(_, path)| matches(path))
                .map(|(i, path)| (path.clone(), i))
                .collect();
            flat(
                &mut rows,
                SideSection::Submodules,
                submodules,
                &SideItem::Submodule,
            );
        }
        rows
    }

    /// 置顶的本地分支（按仓库记，和隐藏的分支记在同一处）。
    pub(super) fn pinned_branches(&self, cx: &App) -> Vec<String> {
        self.app
            .read(cx)
            .settings
            .memo(&self.entry)
            .map(|memo| memo.pinned_branches.clone())
            .unwrap_or_default()
    }

    /// 置顶一个分支，或者取消置顶。
    pub(super) fn toggle_pinned(&mut self, name: String, cx: &mut Context<Self>) {
        let entry = self.entry.clone();
        // 顺手把已经不存在的分支从置顶里清掉
        let alive: Vec<String> = self.refs.branches.iter().map(|b| b.name.clone()).collect();
        self.app.update(cx, |app, cx| {
            app.edit_memo(&entry, cx, |memo| {
                let was = memo.pinned_branches.contains(&name);
                memo.pinned_branches
                    .retain(|pinned| *pinned != name && alive.contains(pinned));
                if !was {
                    memo.pinned_branches.push(name);
                }
            })
        });
        cx.notify();
    }

    /// 侧栏里这一行对应的完整引用名（分支、标签才有）：多选按它记。
    fn side_ref(&self, item: SideItem) -> Option<String> {
        match item {
            SideItem::Branch(i) => self
                .refs
                .branches
                .get(i)
                .map(|b| format!("refs/heads/{}", b.name)),
            SideItem::Tag(i) => self
                .refs
                .tags
                .get(i)
                .map(|t| format!("refs/tags/{}", t.name)),
            _ => None,
        }
    }

    /// Ctrl 加点击：把这一行加进多选，或者从多选里去掉。换了类（分支、标签）就重新选。
    fn toggle_side_multi(&mut self, item: SideItem, cx: &mut Context<Self>) {
        let Some(full) = self.side_ref(item) else {
            return;
        };
        let kind = |name: &str| name.starts_with("refs/heads/");
        // 还没多选时，先把现在选中的那一行算进去
        if self.sidebar.multi.is_empty()
            && let Some(current) = self.side_ref(self.sidebar.selected)
            && kind(&current) == kind(&full)
        {
            self.sidebar.multi.push(current);
        }
        if self
            .sidebar
            .multi
            .first()
            .is_some_and(|first| kind(first) != kind(&full))
        {
            self.sidebar.multi.clear();
        }
        match self.sidebar.multi.iter().position(|name| *name == full) {
            Some(at) if self.sidebar.multi.len() > 1 => {
                self.sidebar.multi.remove(at);
            }
            Some(_) => {}
            None => self.sidebar.multi.push(full.clone()),
        }
        self.sidebar.multi_anchor = Some(full);
        self.sidebar.selected = item;
        cx.notify();
    }

    /// Shift 加点击：从上一次点的那一行到这一行，看得见的同一类的都选上。
    fn range_side_multi(&mut self, item: SideItem, cx: &mut Context<Self>) {
        let Some(full) = self.side_ref(item) else {
            return;
        };
        let anchor = self
            .sidebar
            .multi_anchor
            .clone()
            .or_else(|| self.side_ref(self.sidebar.selected))
            .unwrap_or_else(|| full.clone());
        let kind = |name: &str| name.starts_with("refs/heads/");
        let visible: Vec<String> = self
            .sidebar
            .rows
            .iter()
            .filter_map(|row| self.side_ref(row.item))
            .filter(|name| kind(name) == kind(&full))
            .collect();
        let at = |name: &str| visible.iter().position(|seen| seen == name);
        let (Some(from), Some(to)) = (at(&anchor), at(&full)) else {
            return self.toggle_side_multi(item, cx);
        };
        let (from, to) = (from.min(to), from.max(to));
        self.sidebar.multi = visible[from..=to].to_vec();
        self.sidebar.selected = item;
        cx.notify();
    }

    /// 多选着的引用里还在的那些（刷新以后有的可能没了）；不到两个不算多选。
    pub(super) fn side_multi(&self) -> Vec<String> {
        let alive = |full: &String| match full.strip_prefix("refs/heads/") {
            Some(name) => self.refs.branches.iter().any(|b| b.name == name),
            None => full
                .strip_prefix("refs/tags/")
                .is_some_and(|name| self.refs.tags.iter().any(|t| t.name == name)),
        };
        let picked: Vec<String> = self
            .sidebar
            .multi
            .iter()
            .filter(|f| alive(f))
            .cloned()
            .collect();
        match picked.len() {
            0 | 1 => Vec::new(),
            _ => picked,
        }
    }

    /// 记下这个标签页是从哪个工作区打开的（见 `home_hint`）。
    pub fn set_home_hint(
        &mut self,
        home: Option<fr_ui::machines::WorkspaceKey>,
        cx: &mut Context<Self>,
    ) {
        if self.home_hint != home {
            self.home_hint = home;
            cx.notify();
        }
    }

    /// 左栏：这一页的内容；子仓库的页面顶上多一个返回。藏着时不画。
    pub(super) fn render_sidebar(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        // 不是仓库的目录：Git 页没有分支、提交可列
        if self.sidebar_hidden(cx) || (self.plain && self.page == Page::Git) {
            return None;
        }
        let panel = cx.theme().sidebar;
        let width = self.sizes(cx).sidebar;
        let side = v_flex()
            .w(px(width))
            .flex_none()
            .h_full()
            .relative()
            .bg(panel)
            .pt(px(6.))
            // 子仓库的页面：顶上一个整行的「返回 <根仓库>」
            .children(self.render_back(cx));
        let side = match self.page {
            Page::Files => side.child(self.render_files_side(cx)),
            Page::Git => {
                let rows = Rc::new(self.sidebar_rows(cx));
                let nav = nav_len(&rows);
                let sizes: Rc<Vec<Size<Pixels>>> = Rc::new(
                    (rows.iter().skip(nav))
                        .map(|row| size(px(0.), px(row.height())))
                        .collect(),
                );
                self.sidebar.rows = rows;
                let nav_rows = self.render_sidebar_rows(0..nav, cx);
                side.child(
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .track_focus(&self.sidebar.focus)
                        .on_key_down(cx.listener(Self::sidebar_key))
                        .child(v_flex().flex_none().children(nav_rows))
                        .child(
                            div()
                                .flex_none()
                                .pl(px(PAD_LEFT))
                                .pr(px(PAD_RIGHT))
                                .pt(px(12.))
                                .pb(px(2.))
                                .child(ui::filter_field(&self.sidebar.filter, cx)),
                        )
                        .child(
                            div()
                                .relative()
                                .flex_1()
                                .min_h_0()
                                .child(
                                    v_virtual_list(
                                        cx.entity(),
                                        "sidebar",
                                        sizes,
                                        move |this, range: Range<usize>, _window, cx| {
                                            this.render_sidebar_rows(
                                                range.start + nav..range.end + nav,
                                                cx,
                                            )
                                        },
                                    )
                                    .track_scroll(&self.sidebar.scroll)
                                    .size_full(),
                                )
                                .child(side_row::fade(panel)),
                        ),
                )
            }
        };
        // 右边是分隔条：拖它改侧栏的宽度，双击回到默认
        Some(
            side.child(self.split_handle(Split::Sidebar, cx))
                .into_any_element(),
        )
    }

    fn render_sidebar_rows(
        &mut self,
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        // 同一帧里画侧栏时刚算好的（见 [`Sidebar::rows`]）
        let rows = self.sidebar.rows.clone();
        let hidden = self.hidden_refs(cx);
        let gone = self.gone_count();
        let multi = self.side_multi();
        let conflicts = (self.status.as_ref()).is_some_and(|status| {
            (status.entries.iter())
                .any(|entry| entry.unstaged == Some(fr_core::status::Kind::Conflicted))
        });
        let theme = cx.theme();
        let (fg, muted, active, hover, warning, target) = (
            theme.sidebar_foreground,
            theme.muted_foreground,
            theme.sidebar_accent,
            theme.list_hover,
            theme.warning,
            theme.drop_target,
        );
        let dim = ui::tones(cx).dim;
        range
            .filter_map(|ix| {
                let row = rows.get(ix)?.clone();
                let item = row.item;
                let said: SharedString = match item.page() {
                    Some(name) => name.into(),
                    None => row.label.clone().into(),
                };
                let picked = self
                    .side_ref(item)
                    .is_some_and(|full| multi.contains(&full));
                let selected = match multi.is_empty() {
                    true => item == self.sidebar.selected,
                    false => picked,
                };
                let is_header = matches!(item, SideItem::Header(_));
                let height = row.height();
                // 行本身占满宽度（好点），里面一块圆角的底显示选中、悬停
                let inner = h_flex()
                    // 要有 id：悬停样式只有带 id 的元素才会在鼠标进出时重画，不然颜色要等别的事触发重画才变
                    .id("inner")
                    .h(px(ROW_HEIGHT))
                    .flex_1()
                    .min_w_0()
                    .ml(px(PAD_LEFT))
                    .mr(px(PAD_RIGHT))
                    .pl(px(ROW_LEFT + INDENT * row.depth.saturating_sub(1) as f32))
                    .pr(px(ROW_RIGHT))
                    .gap(px(10.))
                    .rounded(px(ROW_RADIUS))
                    .text_size(ui::text_px(13.5))
                    .text_color(fg)
                    .when(selected, |d| d.bg(active).font_weight(FontWeight::MEDIUM))
                    .when(!selected && !is_header, |d| d.hover(|s| s.bg(hover)));
                // 前面的图标：选中的是主色，几个页面带一点主色，别的灰的
                let tint = match (selected, item.page()) {
                    (true, _) => side_row::nav_color(true, cx),
                    (false, Some(_)) => side_row::nav_color(false, cx),
                    (false, None) => muted,
                };
                let glyph =
                    |icon: IconName| Icon::new(icon).size(px(16.)).flex_none().text_color(tint);
                let chevron = |open: bool| {
                    Icon::new(match open {
                        true => IconName::ChevronDown,
                        false => IconName::ChevronRight,
                    })
                    .size(px(13.))
                    .flex_none()
                    .text_color(tint)
                };
                // 在提交列表里藏起来的、单独看的：名字变淡或者行尾标一下
                let full = match item {
                    SideItem::Branch(i) => {
                        (self.refs.branches.get(i)).map(|b| format!("refs/heads/{}", b.name))
                    }
                    SideItem::Remote(i) => {
                        (self.refs.remotes.get(i)).map(|b| format!("refs/remotes/{}", b.name))
                    }
                    SideItem::Tag(i) => {
                        (self.refs.tags.get(i)).map(|t| format!("refs/tags/{}", t.name))
                    }
                    _ => None,
                };
                let is_hidden = full.as_ref().is_some_and(|full| hidden.contains(full));
                let is_only = full.as_ref().is_some_and(|full| self.is_only(full));
                // 名字放不下时停上去看全名；分支、标签在文件夹里的，给带路径的全名
                let full_name = full
                    .as_ref()
                    .map(|full| full.splitn(3, '/').nth(2).unwrap_or(full).to_string());
                let name = |text: String| {
                    let tip = full_name.clone().unwrap_or_else(|| text.clone());
                    ui::clipped_with_tip(("side-name", ix), text, tip)
                        .flex_1()
                        .when(is_hidden, |name| name.text_color(dim))
                };
                // 行尾：一段字，或者几个小图标
                let note = |text: String, color: Hsla| {
                    div()
                        .flex_none()
                        .text_size(ui::text_px(12.))
                        .font_weight(FontWeight::NORMAL)
                        .text_color(color)
                        .child(text)
                };
                let mark =
                    |icon: IconName| Icon::new(icon).size(px(13.)).flex_none().text_color(muted);
                let tail = || h_flex().flex_none().gap(px(5.)).pr(px(2.));
                let marks = move |tail: Div| {
                    tail.when(is_hidden, |tail| tail.child(mark(IconName::EyeOff)))
                        .when(is_only, |tail| tail.child(mark(IconName::ListFilter)))
                };
                let count = |n: usize| note(n.to_string(), muted);
                let inner = match item {
                    SideItem::Changes => inner
                        .child(glyph(IconName::Pencil))
                        .child(name(said.to_string()))
                        .map(|r| match (conflicts, row.count) {
                            (true, _) => r.child(note(tr("冲突").into(), warning)),
                            (false, 0) => r,
                            (false, n) => r.child(count(n)),
                        }),
                    SideItem::History => inner
                        .child(glyph(IconName::GitCommitHorizontal))
                        .child(name(said.to_string())),
                    SideItem::Compare => inner
                        .child(glyph(IconName::ArrowLeftRight))
                        .child(name(said.to_string())),
                    SideItem::Recover => inner
                        .child(glyph(IconName::FileClock))
                        .child(name(said.to_string())),
                    SideItem::SubRepos => inner
                        .child(glyph(IconName::Layers))
                        .child(name(said.to_string()))
                        .child(count(row.count)),
                    // 只有主工作树时不写数字
                    SideItem::Worktrees => inner
                        .child(glyph(IconName::FolderGit))
                        .child(name(said.to_string()))
                        .when(row.count > 0, |r| r.child(count(row.count))),
                    // 去做点什么就能读到的：画成要处理的
                    SideItem::Requests => {
                        let opened = self.forges.book.count();
                        let blocked = self.forges.book.blocked();
                        inner
                            .child(glyph(IconName::GitPullRequest))
                            .child(name(said.to_string()))
                            .map(|r| match (blocked, opened.as_str()) {
                                (true, _) => r.child(
                                    Icon::new(IconName::TriangleAlert)
                                        .size(px(13.))
                                        .flex_none()
                                        .text_color(warning),
                                ),
                                (false, "" | "0") => r,
                                (false, n) => r.child(note(n.to_string(), muted)),
                            })
                    }
                    SideItem::Header(section) => {
                        self.render_side_head(inner, section, row.open, row.count, gone, cx)
                    }
                    SideItem::AddRemote => inner
                        .child(glyph(IconName::Plus))
                        .child(name(tr("添加远程…").into())),
                    SideItem::Folder(_) | SideItem::RemoteRoot(_) => inner
                        .child(chevron(row.open))
                        .child(name(row.label))
                        .when(!row.open, |r| r.child(count(row.count))),
                    SideItem::Branch(i) => {
                        let branch = self.refs.branches.get(i)?;
                        // 已经在别的工作树里检出了：行尾一个标记，提示里写是哪个
                        let held = self.tree_holding(&branch.name).map(|tree| match tree.main {
                            true => tr("已在主工作树中检出").to_string(),
                            false => tf!("已在工作树 {name} 中检出", name = tree.name()),
                        });
                        // 当前分支：字重一点，行尾打勾；上游已删除的淡一档
                        inner
                            .child(
                                name(row.label)
                                    .when(branch.current, |d| d.font_weight(FontWeight::MEDIUM))
                                    .when(branch.gone, |d| d.text_color(dim)),
                            )
                            .child(
                                tail()
                                    .when(row.pinned, |tail| tail.child(mark(IconName::Pin)))
                                    .map(marks)
                                    .when_some(held, |tail, tip| {
                                        tail.child(
                                            div()
                                                .id(("held", ix))
                                                .flex_none()
                                                .child(mark(IconName::FolderGit))
                                                .tooltip(move |window, cx| {
                                                    ui::tip(tip.clone(), window, cx)
                                                }),
                                        )
                                    })
                                    .children(self.side_mark(&branch.name, false, cx))
                                    .when(branch.ahead > 0, |tail| {
                                        tail.child(note(format!("↑{}", branch.ahead), muted))
                                    })
                                    .when(branch.behind > 0, |tail| {
                                        tail.child(note(format!("↓{}", branch.behind), muted))
                                    })
                                    .when(branch.gone, |tail| {
                                        tail.child(
                                            div()
                                                .id(("gone", ix))
                                                .flex_none()
                                                .child(note(tr("已删除").into(), muted))
                                                .tooltip(|window, cx| {
                                                    ui::tip(tr("上游分支已删除"), window, cx)
                                                }),
                                        )
                                    })
                                    .when(branch.current, |tail| tail.child(mark(IconName::Check))),
                            )
                    }
                    SideItem::Remote(i) => {
                        let far = self.refs.remotes.get(i)?;
                        inner
                            .when(!is_hidden, |r| r.text_color(muted))
                            .child(name(row.label))
                            .child(
                                tail()
                                    .children(self.side_mark(&far.name, true, cx))
                                    .map(marks),
                            )
                    }
                    SideItem::Tag(_) => inner
                        .child(glyph(IconName::Tag))
                        .child(name(row.label))
                        .child(marks(tail())),
                    SideItem::Submodule(_) => {
                        inner.child(glyph(IconName::Package)).child(name(row.label))
                    }
                    SideItem::Stash(_) => {
                        inner.child(glyph(IconName::Layers2)).child(name(row.label))
                    }
                };
                // 拖分支：别的本地分支、远程分支可以拖起来，放到当前分支上（这一行、工具栏上
                // 的分支名）选合并还是变基
                let dragged = match item {
                    SideItem::Branch(i) => {
                        self.refs.branches.get(i).filter(|b| !b.current).map(|b| {
                            DraggedRef::new(b.name.clone(), format!("refs/heads/{}", b.name))
                        })
                    }
                    SideItem::Remote(i) => self.refs.remotes.get(i).map(|b| {
                        DraggedRef::new(b.name.clone(), format!("refs/remotes/{}", b.name))
                    }),
                    _ => None,
                };
                let drop_here = matches!(item, SideItem::Branch(i)
                    if self.refs.branches.get(i).is_some_and(|b| b.current));
                let outer = h_flex()
                    .id(ix)
                    .aria_label(said)
                    .test_support()
                    .h(px(height))
                    .w_full()
                    .cursor_pointer()
                    // 分组标题贴着下面自己的那几行，上面空出来
                    .when(is_header, |row| row.group(HEAD_GROUP).items_end())
                    .when_some(dragged, |row, dragged| {
                        row.on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                    })
                    .when(drop_here, |row| {
                        row.drag_over::<DraggedRef>(move |style, _, _, _| style.bg(target))
                            .on_drop(cx.listener(|this, dragged: &DraggedRef, window, cx| {
                                this.drop_ref(dragged.clone(), window, cx)
                            }))
                    })
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        this.sidebar.focus.focus(window, cx);
                        // 分支、标签：Ctrl 加点击多选，Shift 加点击连选
                        let modifiers = event.modifiers();
                        let multi = matches!(item, SideItem::Branch(_) | SideItem::Tag(_));
                        if multi && (modifiers.control || modifiers.platform) {
                            return this.toggle_side_multi(item, cx);
                        }
                        if multi && modifiers.shift {
                            return this.range_side_multi(item, cx);
                        }
                        this.sidebar.multi.clear();
                        this.sidebar.multi_anchor = this.side_ref(item);
                        this.click_sidebar(item, event.click_count(), window, cx)
                    }))
                    // 点右键先选中这一项，菜单里的操作都是对它做的
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _, _, cx| {
                            // 在多选的行上点右键：菜单是对选中的全部做的，多选留着
                            let in_multi = this
                                .side_ref(item)
                                .is_some_and(|full| this.side_multi().contains(&full));
                            if in_multi {
                                return;
                            }
                            if matches!(
                                item,
                                SideItem::Branch(_)
                                    | SideItem::Remote(_)
                                    | SideItem::RemoteRoot(_)
                                    | SideItem::Tag(_)
                                    | SideItem::Stash(_)
                                    | SideItem::Submodule(_)
                            ) {
                                this.sidebar.multi.clear();
                                this.sidebar.selected = item;
                                cx.notify();
                            }
                        }),
                    )
                    .child(inner);
                // 多选着、点的又是其中一行：菜单换成对选中的全部操作
                let menu = match picked && multi.len() > 1 {
                    true => Some(self.side_multi_menu(multi.clone(), cx)),
                    false => self.sidebar_menu(item, cx),
                };
                Some(match menu {
                    Some(menu) => outer.context_menu(menu).into_any_element(),
                    None => outer.into_any_element(),
                })
            })
            .collect()
    }

    /// 分组标题：名字、收起的箭头（收着时才写有几个），悬停时右边出现清理、新建。
    fn render_side_head(
        &self,
        inner: Stateful<Div>,
        section: SideSection,
        open: bool,
        count: usize,
        gone: usize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (fg, muted) = (cx.theme().foreground, cx.theme().muted_foreground);
        let act = |id: &'static str,
                   icon: IconName,
                   tip: SharedString,
                   run: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            side_row::row_button(id, icon, cx)
                .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    // 不让这一下再去收起、展开这一组
                    cx.stop_propagation();
                    run(this, window, cx);
                }))
        };
        let add = match section {
            SideSection::Branches => Some(act(
                "side-new-branch",
                IconName::Plus,
                tr("新建分支…").into(),
                |this, window, cx| this.new_branch_dialog(window, cx),
            )),
            SideSection::Remotes => Some(act(
                "side-add-remote",
                IconName::Plus,
                tr("添加远程…").into(),
                |this, window, cx| this.add_remote_dialog(window, cx),
            )),
            SideSection::Tags => Some(act(
                "side-new-tag",
                IconName::Plus,
                tr("新建标签…").into(),
                |this, window, cx| {
                    if let Some(head) = this.status.as_ref().and_then(|s| s.head.clone()) {
                        this.new_tag_dialog(head, String::new(), window, cx)
                    }
                },
            )),
            SideSection::Stashes | SideSection::Submodules => None,
        };
        let sweep = (section == SideSection::Branches && gone > 0).then(|| {
            act(
                "sweep-gone",
                IconName::BrushCleaning,
                tf!("清理 {n} 个上游已删除的分支…", n = gone).into(),
                |this, window, cx| this.sweep_gone_branches(window, cx),
            )
        });
        let arrow = Icon::new(match open {
            true => IconName::ChevronDown,
            false => IconName::ChevronRight,
        })
        .size(px(12.))
        .flex_none();
        inner
            .h(px(HEAD_HEIGHT))
            .gap(px(4.))
            .text_size(ui::text_px(12.))
            .text_color(muted)
            .group_hover(HEAD_GROUP, |s| s.text_color(fg))
            .child(section.title())
            .when(!open && count > 0, |head| {
                head.child(div().ml(px(2.)).child(count.to_string()))
            })
            .child(
                div()
                    .when(open, |el| {
                        el.invisible().group_hover(HEAD_GROUP, |s| s.visible())
                    })
                    .child(arrow),
            )
            .child(div().flex_1())
            .child(
                h_flex()
                    .invisible()
                    .group_hover(HEAD_GROUP, |s| s.visible())
                    .children(sweep)
                    .children(add),
            )
    }

    /// 一个分支拖到了当前分支上（侧栏里的那一行、工具栏上的分支名）：问合并还是变基，再照右键菜单里
    /// 那两项做（各自还会再确认）。
    pub(super) fn drop_ref(
        &mut self,
        dragged: DraggedRef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.op.is_some() || self.status.as_ref().is_none_or(|s| s.branch.is_none()) {
            return;
        }
        let cur = self.current_label();
        let name = dragged.name.clone();
        let choose = super::dialogs::Choose {
            title: tf!("{name} → {cur}", name = name.as_str(), cur = cur.as_str()).into(),
            description: tr("选择并入方式：").into(),
            options: vec![
                (
                    tf!(
                        "合并 {name} 到 {cur}",
                        name = name.as_str(),
                        cur = cur.as_str()
                    )
                    .into(),
                    tr("保留双方历史；无法快进时生成合并提交。").into(),
                ),
                (
                    tf!(
                        "将 {cur} 变基到 {name}",
                        cur = cur.as_str(),
                        name = name.as_str()
                    )
                    .into(),
                    tr("在其之上重新生成当前分支的新提交，历史保持线性；已推送的须强制推送。")
                        .into(),
                ),
            ],
            selected: 0,
            checks: Vec::new(),
            ok: tr("继续"),
        };
        self.choose(choose, window, cx, move |this, picked, _, window, cx| {
            let (name, full) = (dragged.name.clone(), dragged.full.clone());
            match picked {
                0 => this.merge(name, full, window, cx),
                _ => this.rebase_onto(full, name, window, cx),
            }
        });
    }

    /// 引用刷新后找回原来选中的那一项：分支、远程分支、标签按名字，贮藏按提交。
    /// 侧栏按下标选中，不找回的话，比如弹出一个贮藏后，选中的会变成下一个贮藏，
    /// 那一行的「弹出」「删除」按钮就对着别的贮藏了。找不到就退回到当前视图对应的那一项；
    /// 选中的贮藏没了（弹出、删除了）时，提交详情里显示的它的改动也撤掉。
    pub(super) fn remap_sidebar_selection(&mut self, old: &Refs, cx: &mut Context<Self>) {
        let new = &self.refs;
        let found = match self.sidebar.selected {
            SideItem::Branch(i) => old
                .branches
                .get(i)
                .and_then(|b| new.branches.iter().position(|n| n.name == b.name))
                .map(SideItem::Branch),
            SideItem::Remote(i) => old
                .remotes
                .get(i)
                .and_then(|b| new.remotes.iter().position(|n| n.name == b.name))
                .map(SideItem::Remote),
            SideItem::Tag(i) => old
                .tags
                .get(i)
                .and_then(|t| new.tags.iter().position(|n| n.name == t.name))
                .map(SideItem::Tag),
            SideItem::Stash(i) => old
                .stashes
                .get(i)
                .and_then(|s| new.stashes.iter().position(|n| n.target == s.target))
                .map(SideItem::Stash),
            // 远程的下标对着远程名的列表，远程少了就不选它了
            SideItem::RemoteRoot(i) => {
                (i < self.side_remotes().len()).then_some(SideItem::RemoteRoot(i))
            }
            other => Some(other),
        };
        if found.is_none() && matches!(self.sidebar.selected, SideItem::Stash(_)) {
            self.clear_commit_selection(cx);
        }
        self.sidebar.selected = found.unwrap_or(match self.mode {
            Mode::Changes | Mode::Merge => SideItem::Changes,
            Mode::History | Mode::Blame | Mode::Curate => SideItem::History,
            Mode::Subs => SideItem::SubRepos,
            Mode::Worktrees => SideItem::Worktrees,
            Mode::Requests => SideItem::Requests,
            Mode::Compare => SideItem::Compare,
            Mode::Recover => SideItem::Recover,
        });
    }

    /// 切到提交历史，侧栏选中「所有提交」。
    pub(super) fn sidebar_select_history(&mut self) {
        self.sidebar.selected = SideItem::History;
        self.mode = Mode::History;
    }

    /// 侧栏上的按键：上下键换选中的项（跳过分组标题），回车等于双击，
    /// 左右键收起、展开选中的文件夹。
    fn sidebar_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.sidebar.focus.is_focused(window) {
            return;
        }
        let rows = self.sidebar_rows(cx);
        let at = rows.iter().position(|r| r.item == self.sidebar.selected);
        let down = match event.keystroke.key.as_str() {
            "down" => true,
            "up" => false,
            "enter" => {
                cx.stop_propagation();
                self.click_sidebar(self.sidebar.selected, 2, window, cx);
                return;
            }
            key @ ("left" | "right") => {
                // 只对文件夹、远程有用：左收起、右展开
                if let Some(row) = at.and_then(|at| rows.get(at))
                    && let Some(folder) = &row.key
                    && row.open == (key == "left")
                {
                    cx.stop_propagation();
                    self.toggle_folder(folder.clone());
                    cx.notify();
                }
                return;
            }
            _ => return,
        };
        cx.stop_propagation();
        let Some(mut at) = at else {
            return;
        };
        loop {
            at = if down {
                at + 1
            } else {
                match at.checked_sub(1) {
                    Some(at) => at,
                    None => return,
                }
            };
            match rows.get(at) {
                None => return,
                Some(row) if matches!(row.item, SideItem::Header(_)) => continue,
                Some(row) => {
                    if let Some(at) = at.checked_sub(nav_len(&rows)) {
                        self.sidebar.scroll.scroll_to_item(at, ScrollStrategy::Top);
                    }
                    match row.item {
                        // 文件夹只是选中，不因为路过就收起、展开；「添加远程」不因为路过就弹框
                        SideItem::Folder(_) | SideItem::RemoteRoot(_) | SideItem::AddRemote => {
                            self.sidebar.selected = row.item;
                            cx.notify();
                        }
                        item => self.click_sidebar(item, 1, window, cx),
                    }
                    return;
                }
            }
        }
    }

    fn toggle_folder(&mut self, key: String) {
        if !self.sidebar.folded.remove(&key) {
            self.sidebar.folded.insert(key);
        }
    }

    /// 键盘焦点在侧栏的列表或过滤框里。
    pub(super) fn sidebar_has_focus(&self, window: &Window, cx: &App) -> bool {
        self.sidebar.focus.is_focused(window)
            || self.sidebar.filter.focus_handle(cx).is_focused(window)
    }

    /// 展开这一组，清掉过滤，把它滚到左栏的列表最上面。
    pub(super) fn reveal_section(
        &mut self,
        section: SideSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar.collapsed.remove(&section);
        self.sidebar
            .filter
            .update(cx, |state, cx| state.set_value("", window, cx));
        let above: f32 = (self.sidebar_rows(cx).iter())
            .skip_while(|row| !matches!(row.item, SideItem::Header(_)))
            .take_while(|row| row.item != SideItem::Header(section))
            .map(SideRow::height)
            .sum();
        self.sidebar.scroll.set_offset(point(px(0.), px(-above)));
        cx.notify();
    }

    /// 切到 Git 页的本地修改，并把键盘焦点放到文件列表上（Ctrl+1）。
    pub fn show_changes_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_page(Page::Git, window, cx);
        self.blame = None;
        self.show_changes(cx);
        self.focus_file_list(window, cx);
        cx.notify();
    }

    /// 切到本地修改；还没选文件就选第一个。
    pub(super) fn show_changes(&mut self, cx: &mut Context<Self>) {
        self.sidebar.selected = SideItem::Changes;
        self.mode = Mode::Changes;
        if self.changes_selection_empty() {
            self.select_first_file(cx);
        }
    }

    pub(super) fn click_sidebar(
        &mut self,
        item: SideItem,
        clicks: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match item {
            SideItem::Header(section) => {
                if !self.sidebar.collapsed.remove(&section) {
                    self.sidebar.collapsed.insert(section);
                }
            }
            SideItem::AddRemote => self.add_remote_dialog(window, cx),
            SideItem::Folder(hash) => {
                // 文件夹：点一下收起或展开
                let key = self
                    .sidebar_rows(cx)
                    .into_iter()
                    .find(|row| row.item == SideItem::Folder(hash))
                    .and_then(|row| row.key);
                if let Some(key) = key {
                    self.sidebar.selected = item;
                    self.toggle_folder(key);
                }
            }
            SideItem::RemoteRoot(i) => {
                if let Some(remote) = self.side_remotes().get(i) {
                    self.sidebar.selected = item;
                    self.toggle_folder(format!("r/{remote}"));
                }
            }
            SideItem::Changes => self.show_changes(cx),
            SideItem::SubRepos => self.show_subs(window, cx),
            SideItem::Worktrees => self.show_worktrees(window, cx),
            SideItem::Requests => self.show_requests(None, window, cx),
            SideItem::Compare => self.show_compare(window, cx),
            SideItem::Recover => self.show_recover(window, cx),
            SideItem::History => {
                self.sidebar.selected = item;
                self.mode = Mode::History;
                // 正在看文件历史时，点「所有提交」回到全部提交
                self.close_file_history(window, cx);
            }
            SideItem::Branch(i) => {
                let Some(branch) = self.refs.branches.get(i).cloned() else {
                    return;
                };
                self.sidebar.selected = item;
                self.mode = Mode::History;
                self.leave_file_views(window, cx);
                if clicks >= 2 {
                    self.checkout_branch(&branch.name, window, cx);
                } else {
                    self.reveal_commit(&branch.target, cx);
                }
            }
            SideItem::Remote(i) => {
                let Some(remote) = self.refs.remotes.get(i).cloned() else {
                    return;
                };
                self.sidebar.selected = item;
                self.mode = Mode::History;
                self.leave_file_views(window, cx);
                if clicks >= 2 {
                    self.checkout_remote(&remote.name, window, cx);
                } else {
                    self.reveal_commit(&remote.target, cx);
                }
            }
            SideItem::Tag(i) => {
                let Some(tag) = self.refs.tags.get(i).cloned() else {
                    return;
                };
                self.sidebar.selected = item;
                self.mode = Mode::History;
                self.leave_file_views(window, cx);
                self.reveal_commit(&tag.target, cx);
            }
            SideItem::Submodule(i) => {
                self.sidebar.selected = item;
                // 双击：在新标签页里打开这个子模块
                if clicks >= 2
                    && let Some(path) = self.submodules.get(i).cloned()
                {
                    self.open_submodule(path, window, cx);
                }
            }
            SideItem::Stash(i) => {
                let Some(stash) = self.refs.stashes.get(i).cloned() else {
                    return;
                };
                // 在提交详情的位置显示贮藏里的改动
                self.sidebar.selected = item;
                self.mode = Mode::History;
                self.leave_file_views(window, cx);
                self.show_object(stash.target, cx);
            }
        }
        cx.notify();
    }
}

pub(super) use fr_core::stash::stash_label;

#[cfg(test)]
mod tests {
    use super::{TreeRow, stash_label, tree_rows};

    #[test]
    fn 贮藏说明去掉前缀() {
        assert_eq!(stash_label("On main: 试验"), "试验");
        assert_eq!(stash_label("WIP on feature/x: abc123 说明"), "abc123 说明");
        assert_eq!(stash_label("自定义"), "自定义");
    }

    /// 把树画成缩进的文字，好比对。
    fn draw(names: &[&str], collapsed: &[&str]) -> Vec<String> {
        let names: Vec<(&str, usize)> = names.iter().enumerate().map(|(i, n)| (*n, i)).collect();
        tree_rows(&names, &|path| collapsed.contains(&path))
            .into_iter()
            .map(|row| match row {
                TreeRow::Folder {
                    name,
                    depth,
                    leaves,
                    open,
                    ..
                } => format!(
                    "{}{} {name}/ ({leaves})",
                    "  ".repeat(depth),
                    if open { "v" } else { ">" }
                ),
                TreeRow::Leaf { index, name, depth } => {
                    format!("{}{name} #{index}", "  ".repeat(depth))
                }
            })
            .collect()
    }

    #[test]
    fn 分支按斜杠排成目录树() {
        let names = [
            "main",
            "feature/login",
            "feature/ui/dark",
            "fix/crash",
            "Develop",
            "feature/api",
        ];
        assert_eq!(
            draw(&names, &[]),
            [
                "v feature/ (3)",
                "  v ui/ (1)",
                "    dark #2",
                "  api #5",
                "  login #1",
                "v fix/ (1)",
                "  crash #3",
                // 同一层里文件夹在前、叶子在后；叶子不分大小写按名字排
                "Develop #4",
                "main #0",
            ]
        );
    }

    #[test]
    fn 收起的文件夹不往下列() {
        let names = ["feature/login", "feature/ui/dark", "main"];
        assert_eq!(draw(&names, &["feature"]), ["> feature/ (2)", "main #2"]);
        // 收起的是里面一层：外面一层照常展开
        assert_eq!(
            draw(&names, &["feature/ui"]),
            ["v feature/ (2)", "  > ui/ (1)", "  login #0", "main #2"]
        );
        assert!(draw(&[], &[]).is_empty());
    }
}

/// 侧栏里拖着的分支（拖到当前分支上合并、变基），也是拖动时跟着鼠标的那一小块。
#[derive(Clone)]
pub(super) struct DraggedRef {
    /// 给人看的名字（`feature`、`origin/feature`）
    pub(super) name: String,
    /// 完整的引用名：短名可能和同名的标签撞上
    pub(super) full: String,
}

impl DraggedRef {
    fn new(name: String, full: String) -> Self {
        Self { name, full }
    }
}

impl Render for DraggedRef {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        h_flex()
            .px_2()
            .py_1()
            .gap_1()
            .rounded(px(6.))
            .bg(theme.popover)
            .border_1()
            .border_color(theme.border)
            .shadow_md()
            .text_sm()
            .child(ui::icon(IconName::GitBranch).text_color(theme.link))
            .child(self.name.clone())
    }
}
