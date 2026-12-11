//! 会话页（标题栏上的「会话」，Ctrl+Shift+A）：这台主机上各个仓库的会话合在一起管。
//!
//! 仓库标签页里的终端页是它只看一个仓库的样子：两边是同一批终端（都在各台电脑的 kuaid 里，数据
//! 在 [`TermBoard`]）。样子照 `docs/design/chat-view/` 第五版（照 T3 Code）。
//!
//! 左栏：顶上「新建会话」「定时任务」，下面「已固定」，再下面一个仓库一层：色块和名字，右边箭头
//! 收起展开；收起时写收起了几个，有要处理的加一个点，正在看的那条仍列着；悬停出「+」（在这个仓库
//! 新建会话）。会话一行：程序的图标、名字，右边状态或多久以前；每个仓库最后一行「已归档 N」
//! （[`archive`]）。临时会话单独一层。行都能拖着排顺序（[`DragTerm`]）：拖进「已固定」、拖过固定的
//! 分隔就是固定 / 取消固定；没固定的排出来的先后记在本机（`TermHub::order`）。
//!
//! 右边：顶栏「仓库 / 会话名」，右边「转交」（对话会话，见 [`fr_chat::chat::handoff`]）、详情面板
//! （[`details`]）、「⋯」（重命名、并排查看、发送文件、重启、打开工作区、归档、结束）；下面是对话或终端
//! 画面。里面还在输出的终端，结束、重启前先问一句。
//!
//! 固定（只记在这台电脑上）：
//!
//! - 终端：「已固定」里一行，在它自己的仓库里也列着、带图钉。它结束了就不再固定；重启不算结束
//!   （按「哪个仓库的第几个」认，见 [`TermSlot`]）。
//! - 仓库：整层排在「已固定」里，原来的位置不再列它。
//!
//! 画面有两种接法。平常是「只看」（[`TerminalView::watch`]）：只看一眼不改终端的大小，敲的字照样
//! 写得进去；人把焦点放进画面（开始输入）、往里打字、点画面以后，大小改成这一页放得下的
//! （`TerminalView::claim`）。别处（另一台电脑的 Kuai）改了大小时跟着它，这边再打字才要回来。
//! 这一页自己开的（新建、重启）是正经接着的（[`TerminalView::new`]），大小跟着这一页的画面；选到
//! 别的终端再回来，就换成只看。
//!
//! 焦点（`docs/design/sessions-status/` 第 7 节）：打开这一页、点左栏里的会话、新开一个会话时进到
//! 终端里，之后的键都归里面的程序，只留 F6（Shift+F6）回到左栏、Ctrl+Shift+↑、↓ 沿着左栏换会话。
//! 左栏上 ↑↓ 选一行，Enter、→ 进到终端里输入，Ctrl+Enter 打开它的仓库（显示 Git 页），F2 改名，
//! 空格勾上并排查看。输入时画面的框是主色。
//!
//! 状态（运行中、静默、待查看、空闲、已退出、状态未知）见 [`TermBoard`]；主机断开时它的终端留在左栏里
//! 灰掉，仓库行写「未连接」；主机没连着又没有会话可列时，左栏里是「连接」。会话可以改名（右键
//! 「重命名…」、双击名字、F2），同一个仓库里重名的自动加序号。左栏里勾上 2～4 个可以并排查看
//! （[`fr_term::term_split`]）；右键一个会话「与「…」并排」、「⋯」里的「并排查看」是直接和显示着的那个
//! 并排，并排着时用「添加」、右键「加入并排」再加。
//!
//! 定时任务开出来的终端不列在这一页（也不在仓库的终端页），在任务页里看、接着输入；在那里「转为普通
//! 会话」以后才列在这里（[`TermBoard`] 只给这两页列普通的终端）。
//!
//! 左栏右边有分隔条，拖它改的就是仓库页侧栏的那个宽度（见 [`fr_ui::side_split`]）。

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use fr_channel::{Channel, Connection};
use fr_chat::chat::{ChatEvent, ChatView};
use fr_core::i18n::tr;
use fr_core::tf;
use fr_term::term_board::{
    GroupKey, Program, RepoGroup, Row, Shown, TermBoard, TermId, TermState, free_number,
};
use fr_term::term_split::{self, Handler};
use fr_term::terminal::{self, LinkBase, TerminalEvent, TerminalView};
use fr_ui::app_state::AppState;
use fr_ui::machines::{LOCAL, WorkspaceKey, machine_of, split_relay};
use fr_ui::presets;
use fr_ui::settings::{RepoEntry, TermSlot};
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::workspace::{PickDir, Picked, QuickOpen, show_picker};

pub(crate) mod archive;
mod details;
pub(crate) mod quota;
mod worktree;

/// 顶栏的高度（第五版 `.mh`）；并排查看、归档的顶上那一条一样高
const HEAD_HEIGHT: f32 = 48.;
/// 左栏里会话那一行的高度
const ROW_HEIGHT: f32 = 34.;
/// 会话行下面多一行最后一行字时的高度
const TALL_ROW: f32 = 50.;
/// 仓库那一行的高度
const FOLDER_HEIGHT: f32 = 32.;
/// 会话行的缩进：程序图标和仓库名对齐（左边 10、色块 16、间隔 10）
const INDENT: f32 = 36.;
/// 左栏里行的圆角
const ROW_RADIUS: f32 = 9.;
/// 左栏不拖时的宽度
const SIDE_DEFAULT: f32 = 272.;
/// 固定的终端不在列表里了，等这么久还不在才取消固定：重启时列表里会空一下
const UNPIN_AFTER: Duration = Duration::from_secs(3);

/// 要离开会话页去的地方。
pub enum Go {
    /// 打开这个仓库的标签页，显示 Git 页
    Repo(RepoEntry),
    /// 打开这个仓库的标签页，在文件页打开里面的文件、目录（终端里按住 Ctrl 单击的，见
    /// [`TerminalEvent::OpenFile`]）
    File {
        entry: RepoEntry,
        path: String,
        at: Option<(u32, u32)>,
        dir: bool,
    },
    /// 到任务页看这个定时任务（「设为定时任务…」「新建定时任务…」存好以后）
    Task { machine: String, id: String },
    /// 左边一栏的「定时任务」：右边换成任务卡片
    Tasks,
    /// 右边显示着定时任务时，在左边一栏选了会话、新建了会话：右边换回会话
    Sessions,
}

/// 右边的画面。
/// 新开的终端开在哪个工作树里，开画面时交给 kuaid。
#[derive(Clone)]
pub(crate) enum Tree {
    /// 新建（新建会话页选的）
    New(fr_core::worktree::NewWorktree),
    /// 继续归档的会话：原来为它新建的（删了照分支建回来）
    Again(fr_core::worktree::Made),
}

struct Peek {
    slot: TermSlot,
    /// 接着的是 kuaid 里的哪个终端；自己开的、还没出现在列表里时不知道
    id: Option<TermId>,
    view: Entity<TerminalView>,
    /// 这一页自己开的：正经接着，大小跟着这里的画面。不是就是只看
    owned: bool,
    /// 终端里按住 Ctrl 单击了仓库里的文件
    _events: Subscription,
}

/// 右边显示着的对话会话（Claude、Codex、OpenCode 由主机直接驱动的，见 [`fr_chat::chat`]）。
struct AgentChat {
    slot: TermSlot,
    id: TermId,
    view: Entity<ChatView>,
    /// 点了回复里仓库中的文件
    _events: Subscription,
}

/// 正在改名的终端：侧栏那一行（标签）的名字换成输入框，Enter、点别处确认，Esc 取消，留空回到默认的。
struct Renaming {
    slot: TermSlot,
    id: TermId,
    input: Entity<InputState>,
    _events: Subscription,
}

/// 并排查看的一格。
struct Cell {
    slot: TermSlot,
    peek: Option<Peek>,
}

/// 并排查看（[`fr_term::term_split`]）：哪几个、输入进哪一格、放大着哪一格。
struct Split {
    cells: Vec<Cell>,
    focus: usize,
    zoom: Option<usize>,
}

impl Split {
    /// 焦点换到第 `at` 格。放大着别的格时改放大这一格：输入只进看得见的格子。
    fn focus_on(&mut self, at: usize) {
        self.focus = at;
        if self.zoom.is_some_and(|zoomed| zoomed != at) {
            self.zoom = Some(at);
        }
    }
}

/// 侧栏里能选中的一行。
#[derive(Clone, PartialEq)]
enum Pick {
    /// 「已固定」里的终端
    Pinned(TermSlot),
    Repo(RepoEntry),
    /// 仓库下面的终端
    Term(TermSlot),
    /// 「已归档 N」那一行
    Fold(archive::Fold),
    /// 展开的「已归档」下面的一条：主机、归档的编号
    Archived(String, String),
}

/// 侧栏里上一次选的是哪种行。固定的终端在侧栏里有两行（「已固定」里一行、仓库下面一行），仓库
/// 选中时右边显示的也是它的某个终端：只看右边显示着谁，分不出该高亮哪一行。
#[derive(Clone, Copy, PartialEq)]
enum Cursor {
    Pinned,
    Repo,
    Term,
    /// 「已归档 N」那一行（[`TermOverview::fold_on`]）
    Fold,
    /// 一条归档（右边显示着的那条）
    Archived,
}

type Repo = (RepoEntry, Vec<Row>);

/// 拖着终端排顺序时，放下会落在哪一处。
#[derive(Clone, Copy, PartialEq, Debug)]
enum Spot {
    /// 左栏里仓库下面的会话
    Row,
    /// 左栏「已固定」里的会话
    Pinned,
}

/// 拖着终端排顺序时鼠标正对着的终端：放下会排到它前面还是后面，固定与否会不会跟着变。
#[derive(Clone, PartialEq)]
struct Aim {
    spot: Spot,
    target: TermSlot,
    after: bool,
    /// 放下会改顺序（落回原处、拖到别的仓库的不算）：画位置线
    moves: bool,
    /// 放下以后固定（Some(true)）、取消固定（Some(false)）：跟着鼠标的那一块上写一句
    pin: Option<bool>,
    /// 目标在窗口里的范围：鼠标在同一个目标的同一边挪动时不用重算
    bounds: Bounds<Pixels>,
}

/// 拖着终端排顺序时跟着鼠标的那一块。
#[derive(Clone)]
struct DragTerm {
    row: Row,
    pinned: bool,
    /// 这一页：放下会固定、取消固定时，这一块上写一句（见 [`Aim::pin`]）
    view: WeakEntity<TermOverview>,
    /// 按下时鼠标在标签（那一行）里的位置：这一块画在鼠标的下面，不挡着标签和位置线
    grab: Point<Pixels>,
}

impl DragTerm {
    fn new(row: &Row, pinned: bool, view: WeakEntity<TermOverview>) -> Self {
        Self {
            row: row.clone(),
            pinned,
            view,
            grab: Point::default(),
        }
    }

    fn slot(&self) -> TermSlot {
        self.row.slot()
    }

    /// 给 `on_drag` 的：记下按在哪，建出跟着鼠标的那一块。
    fn start(&self, grab: Point<Pixels>, cx: &mut App) -> Entity<Self> {
        let mut drag = self.clone();
        drag.grab = grab;
        cx.new(|_| drag)
    }
}

impl Render for DragTerm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 放下以后固定与否会变：写在这一块上（原型里写在位置线旁边，会被这一块挡住）
        let pin = self.view.upgrade().and_then(|view| {
            let aim = view.read(cx).aim.as_ref()?;
            aim.pin.filter(|_| aim.moves)
        });
        let theme = cx.theme();
        let card = h_flex()
            .h(px(30.))
            .max_w(px(320.))
            .pl(px(10.))
            .pr(px(if pin.is_some() { 4. } else { 10. }))
            .gap(px(7.))
            .rounded(px(ui::RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .shadow_md()
            .text_size(fr_ui::ui::text_px(13.))
            .text_color(theme.foreground)
            .when(self.pinned, |el| {
                el.child(
                    Icon::new(IconName::Pin)
                        .size(px(11.))
                        .flex_none()
                        .text_color(theme.muted_foreground),
                )
            })
            .child(fr_term::term_look::agent_icon(&self.row, cx))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(fr_term::term_look::term_name(&self.row, cx)),
            )
            .children(pin.map(|pin| {
                h_flex()
                    .flex_none()
                    .h(px(22.))
                    .px(px(7.))
                    .gap(px(4.))
                    .rounded(px(ui::RADIUS - 2.))
                    .bg(theme.primary)
                    .text_color(theme.primary_foreground)
                    .text_size(fr_ui::ui::text_px(12.))
                    .child(Icon::new(IconName::Pin).size(px(11.)))
                    .child(match pin {
                        true => tr("放下后固定"),
                        false => tr("放下后取消固定"),
                    })
            }));
        // 这一块的左上角在「鼠标减去按下的位置」：挪到鼠标左下方一点
        div()
            .pl((self.grab.x - px(12.)).max(px(0.)))
            .pt(self.grab.y + px(20.))
            .child(card)
    }
}

/// 左栏里的一个仓库（目录）。
struct SideRepo {
    entry: RepoEntry,
    /// 它的全部会话，固定的在前
    all: Vec<Row>,
    /// 下面列出来的：收起时只剩正在看的那条
    listed: Vec<Row>,
    /// 收起来没列的
    hidden: Vec<Row>,
    collapsed: bool,
    /// 它的归档（最近结束的在前）
    archived: Vec<archive::SideArchive>,
}

/// 左栏里要画的东西。
struct Side {
    pinned_terms: Vec<Row>,
    pinned_repos: Vec<SideRepo>,
    /// 一个仓库一层（固定了的仓库不在这里）
    repos: Vec<SideRepo>,
    /// 临时会话（不绑仓库）：合在「临时会话」一层里
    temp: Vec<SideRepo>,
    temp_collapsed: bool,
    /// 临时会话的归档：合在一起，列在临时会话下面
    temp_archived: Vec<archive::SideArchive>,
    /// 窗口的主机这次还没连上
    offline: bool,
}

impl Side {
    /// 从上到下的仓库（含临时会话的目录）。
    fn repos(&self) -> impl Iterator<Item = &SideRepo> {
        self.pinned_repos
            .iter()
            .chain(&self.repos)
            .chain(&self.temp)
    }
}

pub struct TermOverview {
    app: Entity<AppState>,
    board: Entity<TermBoard>,
    /// 这一页只列这台主机上的会话（主机的键，本机是空串）：一个窗口只属于一台主机
    host: String,
    /// 右边不显示会话、换成这个页面（定时任务）：左边一栏照旧
    aside: Option<AnyView>,
    /// 刚新建、还没开出来的会话要开在仓库里的哪个目录
    start_dirs: Vec<(TermSlot, String)>,
    /// 新建会话页写了第一句话的：开出来时交给 kuaid 输入（只在新开的那一次用）
    first_runs: Vec<(TermSlot, fr_core::protocol::TermLaunch)>,
    /// 新开的终端开在哪个工作树里（新建会话页、继续归档的会话）：开画面时交给 kuaid
    new_trees: Vec<(TermSlot, Tree)>,
    /// 归档的「继续」开的终端：归档的编号（只在新开的那一次交给 kuaid，接上了它删归档）
    continued: Vec<(TermSlot, String)>,
    /// 刚新建、重启的会话要输入的预设命令和起的名字（重启时留着原来的）：开出来时用一次
    fresh: Vec<(TermSlot, Option<presets::Start>, String)>,
    /// 右边显示着新建会话页（左边的「新建」）
    composer: Option<Entity<crate::session_new::NewSession>>,
    _composer: Option<Subscription>,
    /// 左栏里选中的仓库：新会话开在它里面
    repo: Option<RepoEntry>,
    /// 右边显示的终端
    shown: Option<TermSlot>,
    /// 侧栏里上一次选的是哪种行：高亮落在哪一行靠它定
    cursor: Cursor,
    peek: Option<Peek>,
    /// 换了终端、离开这一页时还在忙的画面（正在往里传文件、预设的命令还没输入）：先留着，忙完再放；
    /// 切回那个终端时接着用它，看得到传到哪了（见 [`Self::set_peek`]）
    parked: Vec<Peek>,
    parked_task: Option<Task<()>>,
    /// 这一页正在开（新建、重启）的终端：等它出现在列表里
    opening: Option<TermSlot>,
    /// 这一页说了要结束的终端：列表里还有它的那一小会儿当它不在了
    ending: Vec<TermId>,
    /// 这一页显示着
    visible: bool,
    /// 等着确认固定的终端是不是真的没了
    unpin: Option<Task<()>>,
    /// 窗口窄时详情面板浮在对话上：点了顶栏的按钮才显示（宽的窗口按设置里的）
    details_float: bool,
    /// 窗口宽、详情面板排在对话旁边（每次画的时候按宽度定）
    details_inline: bool,
    /// 详情面板里的改动行数（[`details`]）
    diffstat: details::DiffStats,
    /// 正在改名的终端
    renaming: Option<Renaming>,
    /// 侧栏里勾上、要并排查看的终端（还没点「并排查看」时）
    picks: Vec<TermSlot>,
    /// 正并排查看着
    split: Option<Split>,
    /// 右边显示着的对话会话的对话页（见 [`fr_chat::chat`]）：显示的是对话会话时才建
    chat: Option<AgentChat>,
    /// 刚开、刚选中的对话会话：对话页建好以后光标进它的输入框
    chat_focus: bool,
    /// 正拖着排顺序的终端：左栏里它那一行画淡
    dragging: Option<TermSlot>,
    /// 拖着时鼠标对着的终端
    aim: Option<Aim>,
    /// 右边显示着的归档（[`archive`]）：右边不画会话
    archive: Option<archive::ArchivePeek>,
    /// 侧栏里展开着的「已归档」
    archive_folds: HashSet<archive::Fold>,
    /// 方向键、点击选中的「已归档 N」那一行
    fold_on: Option<archive::Fold>,
    /// 拖着时左栏列表露出来的范围（见 [`Self::aim_at`]）
    tree_clip: Option<Bounds<Pixels>>,
    /// 左栏底部的「额度」
    quota: Entity<quota::QuotaPanel>,
    focus: FocusHandle,
    _observe: Subscription,
}

impl EventEmitter<Go> for TermOverview {}

impl Focusable for TermOverview {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn rows_in(hub: &[RepoGroup]) -> impl Iterator<Item = &Row> {
    hub.iter()
        .flat_map(|group| &group.repos)
        .flat_map(|(_, rows)| rows)
}

fn repo_in<'a>(hub: &'a [RepoGroup], entry: &RepoEntry) -> Option<&'a Repo> {
    hub.iter()
        .flat_map(|group| &group.repos)
        .find(|(other, _)| other == entry)
}

fn row_in<'a>(hub: &'a [RepoGroup], slot: &TermSlot) -> Option<&'a Row> {
    let (_, rows) = repo_in(hub, &slot.entry)?;
    rows.iter().find(|row| row.number == slot.number)
}

/// 仓库在不在 `machine` 那台电脑上。经别的电脑连的算那台电脑的：经 A 连的 B 上的仓库是 A 的。
fn on_machine(machine: &str, entry: &RepoEntry) -> bool {
    let of = machine_of(entry);
    split_relay(of).map_or(of, |(via, _)| via) == machine
}

/// 仓库在侧栏里列在哪个工作区下面（不在工作区里是 None）。
fn listed_in(hub: &[RepoGroup], entry: &RepoEntry) -> Option<WorkspaceKey> {
    hub.iter().find_map(|group| match &group.key {
        GroupKey::Workspace(key)
            if group
                .repos
                .iter()
                .any(|(listed, _)| listed.same_repo(entry)) =>
        {
            Some(key.clone())
        }
        _ => None,
    })
}

/// 一个仓库的终端分成两段：固定的（按固定的先后）、没固定的（拖动排过的按 `order` 的先后，没排过的
/// 跟在后面、按列表里的顺序）。左栏是这个顺序。
/// 会话开的时候用的预设和加的模型、思考深度（「设为定时任务」带过去）：命令是预设原样的、或预设加上
/// 模型和思考深度拼的（[`fr_core::task::model_in`]）都认，同名的预设先看；预设的命令后来改过的按名字
/// 认，模型空着。都认不出是 None。
fn started_with(
    all: &[fr_core::preset::Preset],
    start: &presets::Start,
) -> Option<(String, String, String)> {
    let named = |preset: &&fr_core::preset::Preset| preset.name == start.name;
    let first = all.iter().filter(named);
    let rest = all.iter().filter(|preset| !named(preset));
    first
        .chain(rest)
        .find_map(|preset| {
            let (model, effort) = fr_core::task::model_in(&preset.command, &start.command)?;
            Some((preset.id.clone(), model, effort))
        })
        .or_else(|| {
            (all.iter().find(named))
                .filter(|_| !start.name.is_empty())
                .map(|preset| (preset.id.clone(), String::new(), String::new()))
        })
}

fn ordered(rows: &[Row], pins: &[TermSlot], order: &[TermSlot]) -> (Vec<Row>, Vec<Row>) {
    let slots: Vec<TermSlot> = rows.iter().map(Row::slot).collect();
    let at = |slot: &TermSlot| slots.iter().position(|other| other == slot);
    let pinned = pins.iter().filter_map(at).map(|at| rows[at].clone());
    let mut own: Vec<(usize, usize)> = slots
        .iter()
        .enumerate()
        .filter(|(_, slot)| !pins.contains(slot))
        .map(|(at, slot)| {
            let rank = order.iter().position(|other| other == slot);
            (rank.unwrap_or(usize::MAX), at)
        })
        .collect();
    own.sort();
    let own = own.into_iter().map(|(_, at)| rows[at].clone());
    (pinned.collect(), own.collect())
}

/// 拖动排序：把 `dragged` 放到 `target` 的前面（`after` 是后面）。`into_pinned`：落进固定的那一组
/// （目标是固定的），放下以后固定；不然落进目标所在仓库没固定的那一组（`own` 是那一组现在的先后），
/// 固定着的取消固定。返回新的固定的先后、排序（[`TermHub`] 的 `pinned_terms`、`order`）；拖到别的
/// 仓库没固定的那一组里、落回原处的是 None。
///
/// [`TermHub`]: fr_ui::settings::TermHub
fn rearrange(
    pins: &[TermSlot],
    order: &[TermSlot],
    own: &[TermSlot],
    dragged: &TermSlot,
    target: &TermSlot,
    into_pinned: bool,
    after: bool,
) -> Option<(Vec<TermSlot>, Vec<TermSlot>)> {
    if dragged == target {
        return None;
    }
    let without = |list: &[TermSlot]| -> Vec<TermSlot> {
        list.iter()
            .filter(|slot| *slot != dragged)
            .cloned()
            .collect()
    };
    let mut new_pins = without(pins);
    if into_pinned {
        let at = new_pins.iter().position(|slot| slot == target)? + usize::from(after);
        new_pins.insert(at, dragged.clone());
        return (new_pins != pins).then(|| (new_pins, order.to_vec()));
    }
    if dragged.entry != target.entry {
        return None;
    }
    let mut list = without(own);
    let at = list.iter().position(|slot| slot == target)? + usize::from(after);
    list.insert(at, dragged.clone());
    if new_pins == pins && list == own {
        return None;
    }
    // 这个仓库的整段换成新的先后，别的仓库的不动
    let mut new_order: Vec<TermSlot> = order
        .iter()
        .filter(|slot| slot.entry != target.entry)
        .cloned()
        .collect();
    new_order.extend(list);
    Some((new_pins, new_order))
}

/// 终端的右键菜单（标签上、侧栏里终端的那一行上）。
fn term_menu(
    view: WeakEntity<TermOverview>,
    slot: TermSlot,
    pinned: bool,
    repo: SharedString,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    move |menu, window, cx| {
        let at = |view: &WeakEntity<TermOverview>| (view.clone(), slot.clone());
        let (go, pin, new, attach, restart, end) = (
            at(&view),
            at(&view),
            at(&view),
            at(&view),
            at(&view),
            at(&view),
        );
        let rename = at(&view);
        let archive = at(&view);
        // AI 会话（对话会话、跑着 AI 程序的终端、休眠的）、主机认得：「不自动休眠」，勾着的是标了
        let no_sleep = view.upgrade().and_then(|view| {
            let view = view.read(cx);
            let row = view.find(&slot, cx)?;
            let ai = row.agent.is_some() || row.slept.is_some() || row.program() == Program::Agent;
            let conn = view.board.read(cx).conn(&row.id.machine)?;
            (ai && row.online && conn.can(fr_core::protocol::CAP_TERM_SLEEP))
                .then(|| (row.id.clone(), row.no_sleep))
        });
        let no_sleep_item = no_sleep.map(|(id, on)| {
            let view = view.clone();
            PopupMenuItem::new(tr("不自动休眠"))
                .checked(on)
                .on_click(move |_, window, cx| {
                    view.update(cx, |this, cx| {
                        let board = this.board.clone();
                        board.update(cx, |board, cx| board.set_no_sleep(&id, !on, window, cx));
                    })
                    .ok();
                })
        });
        // 主机的 kuaid 能归档：「归档」，原来的「结束」叫「结束并删除」
        let archives = view.upgrade().is_some_and(|view| {
            let view = view.read(cx);
            view.find(&slot, cx)
                .is_some_and(|row| view.can_archive(&row, cx))
        });
        let split = view
            .upgrade()
            .map(|view| view.read(cx).split_entry(&slot, cx))
            .unwrap_or(SplitEntry::Nothing);
        // 对话会话：没有终端可重启，也不能设成定时任务
        let chat = view.upgrade().is_some_and(|view| {
            view.read(cx)
                .find(&slot, cx)
                .is_some_and(|row| row.agent.is_some())
        });
        let rename_label = fr_ui::keymap::with_key(tr("重命名…（F2）"), "hub.rename", cx);
        // 「设为定时任务…」：带入预设、仓库和第一条消息。定时任务开出来的终端不在这一页（在任务页）
        let task_item = {
            let term = view
                .upgrade()
                .and_then(|view| view.read(cx).find(&slot, cx))
                .map(|row| row.id.term);
            let (view, slot) = (view.clone(), slot.clone());
            PopupMenuItem::new(tr("设为定时任务…")).on_click(move |_, window, cx| {
                view.update(cx, |this, cx| {
                    this.make_task(&slot, term.as_deref(), window, cx)
                })
                .ok();
            })
        };
        // 不绑仓库的会话、不是仓库的目录没有 Git 可开
        let is_repo = view
            .upgrade()
            .is_none_or(|view| view.read(cx).is_git_repo(&slot.entry, cx));
        let menu = match is_repo {
            true => menu.item(
                PopupMenuItem::new(tr("打开仓库")).on_click(move |_, _, cx| {
                    go.0.update(cx, |_, cx| cx.emit(Go::Repo(go.1.entry.clone())))
                        .ok();
                }),
            ),
            false => menu,
        };
        let menu = menu.item(
            PopupMenuItem::new(rename_label).on_click(move |_, window, cx| {
                rename
                    .0
                    .update(cx, |this, cx| this.start_rename(&rename.1, window, cx))
                    .ok();
            }),
        );
        let menu = split_item(menu, split, &view, &slot, window, cx);
        workspace_items(menu, &view, &slot.entry, false, window, cx)
            .item(
                PopupMenuItem::new(if pinned {
                    tr("取消固定")
                } else {
                    tr("固定")
                })
                .on_click(move |_, _, cx| {
                    pin.0
                        .update(cx, |this, cx| this.toggle_pin_term(&pin.1, cx))
                        .ok();
                }),
            )
            .when_some(no_sleep_item, |menu, item| menu.item(item))
            .separator()
            .submenu(
                tf!("在 {repo} 中新建终端", repo = repo.clone()),
                window,
                cx,
                presets::menu_builder(
                    fr_ui::machines::machine_of(&new.1.entry).to_string(),
                    repo.clone(),
                    on_start_in(&new.0, new.1.entry.clone()),
                ),
            )
            .when(!chat, |menu| menu.item(task_item))
            .item(
                PopupMenuItem::new(tr("发送图片或文件…")).on_click(move |_, window, cx| {
                    attach
                        .0
                        .update(cx, |this, cx| this.attach(&attach.1, window, cx))
                        .ok();
                }),
            )
            .when(!chat, |menu| {
                menu.item(
                    PopupMenuItem::new(tr("重启")).on_click(move |_, window, cx| {
                        restart
                            .0
                            .update(cx, |this, cx| this.restart(&restart.1, window, cx))
                            .ok();
                    }),
                )
            })
            .separator()
            .when(archives, |menu| {
                menu.item(
                    PopupMenuItem::new(tr("归档")).on_click(move |_, window, cx| {
                        archive
                            .0
                            .update(cx, |this, cx| this.archive_term(&archive.1, window, cx))
                            .ok();
                    }),
                )
            })
            .item(
                PopupMenuItem::new(match (archives, chat) {
                    (true, _) => tr("结束并删除"),
                    // 和行尾 × 的提示同一个叫法
                    (false, true) => tr("结束对话"),
                    (false, false) => tr("结束终端"),
                })
                .on_click(move |_, window, cx| {
                    end.0
                        .update(cx, |this, cx| this.end(&end.1, window, cx))
                        .ok();
                }),
            )
    }
}

/// 菜单里选了要运行的程序：在这个仓库里新建终端。
/// 终端的右键菜单里并排查看的那一项。
enum SplitEntry {
    /// 并排着，它在里面：「移出并排」
    Remove,
    /// 并排着，它不在里面：「加入并排」
    Add,
    /// 没并排，右键的不是显示着的那个：「与「显示着的」并排」
    With { base: TermSlot, name: SharedString },
    /// 没并排，右键的就是显示着的那个（或者没有显示着的）：「并排查看 ▸」里挑一个
    Choose,
    /// 没有别的终端
    Nothing,
}

/// 右键菜单里并排查看的那一项（见 [`SplitEntry`]）。
fn split_item(
    menu: PopupMenu,
    entry: SplitEntry,
    view: &WeakEntity<TermOverview>,
    slot: &TermSlot,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let (view, slot) = (view.clone(), slot.clone());
    match entry {
        SplitEntry::Remove => menu.item(PopupMenuItem::new(tr("移出并排")).on_click(
            move |_, window, cx| {
                view.update(cx, |this, cx| this.toggle_pick(&slot, window, cx))
                    .ok();
            },
        )),
        SplitEntry::Add => menu.item(PopupMenuItem::new(tr("加入并排")).on_click(
            move |_, window, cx| {
                view.update(cx, |this, cx| this.split_pair(None, &slot, window, cx))
                    .ok();
            },
        )),
        SplitEntry::With { base, name } => menu.item(
            PopupMenuItem::new(tf!("与「{name}」并排", name = name)).on_click(
                move |_, window, cx| {
                    view.update(cx, |this, cx| {
                        this.split_pair(Some(&base), &slot, window, cx)
                    })
                    .ok();
                },
            ),
        ),
        SplitEntry::Choose => {
            menu.submenu(tr("并排查看"), window, cx, split_menu(view, Some(slot)))
        }
        SplitEntry::Nothing => menu,
    }
}

/// 挑一个终端来并排的菜单（工具栏的「并排」、并排时的「添加」、右键的「并排查看 ▸」）：按仓库分组，
/// 行尾写状态。`base`：要和它并排的那个；没有时是显示着的那个。
fn split_menu(
    view: WeakEntity<TermOverview>,
    base: Option<TermSlot>,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    type Choice = (TermSlot, SharedString, SharedString, Hsla);
    move |mut menu, _, cx| {
        let Some(this) = view.upgrade() else {
            return menu;
        };
        // 要写的先都算出来：菜单项里拿不到这一页
        let groups: Vec<(SharedString, Vec<Choice>)> = {
            let this = this.read(cx);
            let hub = this.hub(cx);
            let app = this.app.read(cx);
            this.split_choices(&hub, base.as_ref(), cx)
                .iter()
                .map(|(_, rows)| {
                    let place = rows
                        .first()
                        .map(|row| TermOverview::cell_place(app, row))
                        .unwrap_or_default();
                    let rows = rows
                        .iter()
                        .map(|row| {
                            (
                                row.slot(),
                                fr_term::term_look::term_name(row, cx),
                                fr_term::term_look::state_text(row),
                                fr_term::term_look::state_color(row, cx),
                            )
                        })
                        .collect();
                    (place, rows)
                })
                .collect()
        };
        if groups.is_empty() {
            return menu.item(PopupMenuItem::new(tr("没有其他终端")).disabled(true));
        }
        menu = menu.min_w(px(240.)).max_w(px(400.));
        if groups.iter().map(|(_, rows)| rows.len() + 1).sum::<usize>() > 14 {
            menu = menu.max_h(px(440.)).scrollable(true);
        }
        for (at, (place, rows)) in groups.into_iter().enumerate() {
            if at > 0 {
                menu = menu.separator();
            }
            menu = menu.label(place);
            for (slot, name, state, color) in rows {
                let (view, base) = (view.clone(), base.clone());
                menu = menu.item(term_split::choice(name, state, color).on_click(
                    move |_, window, cx| {
                        view.update(cx, |this, cx| {
                            this.split_pair(base.as_ref(), &slot, window, cx)
                        })
                        .ok();
                    },
                ));
            }
        }
        menu
    }
}

fn on_start_in(view: &WeakEntity<TermOverview>, entry: RepoEntry) -> presets::OnStart {
    let view = view.clone();
    Rc::new(move |start, window, cx| {
        view.update(cx, |this, cx| {
            this.new_terminal_with(entry.clone(), start, window, cx)
        })
        .ok();
    })
}

/// 仓库那一行的右键菜单。
fn repo_menu(
    view: WeakEntity<TermOverview>,
    entry: RepoEntry,
    pinned: bool,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    move |menu, window, cx| {
        let at = |view: &WeakEntity<TermOverview>| (view.clone(), entry.clone());
        let (pin, new, go) = (at(&view), at(&view), at(&view));
        let schedule = at(&view);
        let place = view
            .upgrade()
            .map(|view| view.read(cx).app.read(cx).repo_name(&entry))
            .unwrap_or_default();
        let menu = menu
            .item(
                PopupMenuItem::new(if pinned {
                    tr("取消固定")
                } else {
                    tr("固定")
                })
                .on_click(move |_, _, cx| {
                    pin.0
                        .update(cx, |this, cx| this.toggle_pin_repo(&pin.1, cx))
                        .ok();
                }),
            )
            .separator()
            .submenu(
                tr("新建终端"),
                window,
                cx,
                presets::menu_builder(
                    fr_ui::machines::machine_of(&new.1).to_string(),
                    place,
                    on_start_in(&new.0, new.1.clone()),
                ),
            )
            .item(
                PopupMenuItem::new(tr("新建定时任务…")).on_click(move |_, window, cx| {
                    schedule
                        .0
                        .update(cx, |this, cx| this.new_task_in(&schedule.1, window, cx))
                        .ok();
                }),
            );
        let menu = match view
            .upgrade()
            .is_none_or(|view| view.read(cx).is_git_repo(&entry, cx))
        {
            true => menu.item(
                PopupMenuItem::new(tr("打开仓库")).on_click(move |_, _, cx| {
                    go.0.update(cx, |_, cx| cx.emit(Go::Repo(go.1.clone())))
                        .ok();
                }),
            ),
            false => menu,
        };
        workspace_items(menu, &view, &entry, true, window, cx)
    }
}

/// 右键菜单里的「打开工作区」（在几个工作区里是子菜单）；`more` 时后面跟「添加到其他工作区 ▸」，
/// 一个都不在时是「添加到工作区 ▸」（见 `ws_links`）。放进去以后挪到那个工作区那一节、选中它。
fn workspace_items(
    menu: PopupMenu,
    view: &WeakEntity<TermOverview>,
    entry: &RepoEntry,
    more: bool,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(this) = view.upgrade() else {
        return menu;
    };
    let app = this.read(cx).app.clone();
    let first = this.read(cx).listed_under(entry, cx);
    let add = add_here(view);
    fr_ui::ws_links::context_items(menu, &app, entry, first.as_ref(), more, &add, window, cx)
}

/// 在这一页放进工作区：挪到那一节、选中它（[`TermOverview::add_to_workspace`]）。
fn add_here(view: &WeakEntity<TermOverview>) -> fr_ui::ws_links::AddTo {
    let view = view.clone();
    Rc::new(move |key, entry, window, cx| {
        view.update(cx, |this, cx| this.add_to_workspace(key, entry, window, cx))
            .ok();
    })
}

impl TermOverview {
    pub fn new(
        app: Entity<AppState>,
        board: Entity<TermBoard>,
        host: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let observe = cx.observe_in(&board, window, |this, _, window, cx| {
            this.sync(window, cx);
            cx.notify();
        });
        let quota =
            cx.new(|cx| quota::QuotaPanel::new(app.clone(), board.clone(), host.clone(), cx));
        Self {
            app,
            board,
            host,
            aside: None,
            start_dirs: Vec::new(),
            first_runs: Vec::new(),
            new_trees: Vec::new(),
            continued: Vec::new(),
            fresh: Vec::new(),
            composer: None,
            _composer: None,
            repo: None,
            shown: None,
            cursor: Cursor::Term,
            peek: None,
            parked: Vec::new(),
            parked_task: None,
            opening: None,
            ending: Vec::new(),
            visible: false,
            unpin: None,
            details_float: false,
            details_inline: true,
            diffstat: details::DiffStats::default(),
            renaming: None,
            picks: Vec::new(),
            split: None,
            chat: None,
            chat_focus: false,
            dragging: None,
            aim: None,
            archive: None,
            archive_folds: HashSet::new(),
            fold_on: None,
            tree_clip: None,
            quota,
            focus: cx.focus_handle(),
            _observe: observe,
        }
    }

    /// 这台主机上有会话的仓库和各自的终端，不分工作区，排成一组（没有会话的仓库不列；刚选中、
    /// 正在里面新开终端的仓库先列着，终端出现以前也找得到它）。这一页说了要结束的不算。
    /// 经这台主机连的别的主机上的也算这台的。
    fn hub(&self, cx: &App) -> Vec<RepoGroup> {
        let groups = self.board.read(cx).repos(cx);
        let keep = |entry: &RepoEntry| {
            self.repo.as_ref() == Some(entry)
                || self
                    .opening
                    .as_ref()
                    .is_some_and(|slot| slot.entry == *entry)
        };
        let mut repos: Vec<Repo> = Vec::new();
        for (entry, mut rows) in groups.into_iter().flat_map(|group| group.repos) {
            if !on_machine(&self.host, &entry) {
                continue;
            }
            rows.retain(|row| !self.ending.contains(&row.id));
            if (rows.is_empty() && !keep(&entry)) || repos.iter().any(|(other, _)| *other == entry)
            {
                continue;
            }
            repos.push((entry, rows));
        }
        // 不绑仓库的会话排在最下面（单独一节）
        repos.sort_by_key(|(entry, _)| fr_core::protocol::is_session_dir(&entry.path));
        match repos.is_empty() {
            true => Vec::new(),
            false => vec![RepoGroup {
                key: GroupKey::Unbound(self.host.clone()),
                repos,
            }],
        }
    }

    /// 窗口换到另一台主机：列那台的会话，原来显示的画面放掉。
    pub fn set_host(&mut self, host: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.host == host {
            return;
        }
        self.host = host.clone();
        self.quota.update(cx, |quota, cx| quota.set_host(host, cx));
        self.repo = None;
        self.shown = None;
        self.opening = None;
        self.picks.clear();
        self.split = None;
        self.archive = None;
        // 新建会话页是按旧主机建的：换了主机就关掉，不然提交仍开到上一台
        self.close_composer(cx);
        self.sync(window, cx);
        cx.notify();
    }

    /// 右边换成别的页面（定时任务），None 是换回会话。左边一栏不变。
    pub fn set_aside(&mut self, aside: Option<AnyView>, cx: &mut Context<Self>) {
        if aside.is_some() {
            self.archive = None;
        }
        self.aside = aside;
        cx.notify();
    }

    /// 右边显示着的会话所在的仓库（没有显示着的就是选中的仓库）：标题栏的「Git」「文件」打开它。
    pub fn current_repo(&self, cx: &App) -> Option<RepoEntry> {
        let shown = self.focused_slot().map(|slot| slot.entry.clone());
        shown
            .or_else(|| self.repo.clone())
            // 不绑仓库的会话、开在不是仓库的目录里的会话没有仓库
            .filter(|entry| !fr_core::protocol::is_session_dir(&entry.path))
            .filter(|entry| !self.plain_dir(entry, cx))
    }

    /// 正在看的会话：并排时是焦点那一格（换格只改格子，不改 `shown`），否则是 `shown`。
    fn focused_slot(&self) -> Option<&TermSlot> {
        match &self.split {
            Some(split) => split.cells.get(split.focus).map(|cell| &cell.slot),
            None => self.shown.as_ref(),
        }
    }

    /// 这个条目是仓库：不绑仓库的会话、不是仓库的目录没有 Git 可看。
    pub(crate) fn is_git_repo(&self, entry: &RepoEntry, cx: &App) -> bool {
        !fr_core::protocol::is_session_dir(&entry.path) && !self.plain_dir(entry, cx)
    }

    /// 这是新建会话页的「其他目录…」选的目录（不是仓库）：Git、文件不看它，列表里画文件夹。
    fn plain_dir(&self, entry: &RepoEntry, cx: &App) -> bool {
        self.app
            .read(cx)
            .settings
            .host_views
            .get(&self.host)
            .is_some_and(|view| view.form.dirs.contains(&entry.path))
    }

    fn find(&self, slot: &TermSlot, cx: &App) -> Option<Row> {
        row_in(&self.hub(cx), slot).cloned()
    }

    /// 右边显示的是哪个终端（它算看着的）。主窗口每次画都要：只看那个仓库的终端，不把全部工作区
    /// 分一遍组。
    pub fn shown_id(&self, cx: &App) -> Option<TermId> {
        let slot = self.shown.as_ref()?;
        let rows = self.board.read(cx).listed_of(&slot.entry)?;
        let row = rows.into_iter().find(|row| row.number == slot.number)?;
        (!self.ending.contains(&row.id)).then_some(row.id)
    }

    fn pinned_term(&self, slot: &TermSlot, cx: &App) -> bool {
        let hub = &self.app.read(cx).settings.term_hub;
        hub.pinned_terms.contains(slot)
    }

    fn pinned_repo(&self, entry: &RepoEntry, cx: &App) -> bool {
        let hub = &self.app.read(cx).settings.term_hub;
        hub.pinned_repos.contains(entry)
    }

    fn collapsed_repo(&self, entry: &RepoEntry, cx: &App) -> bool {
        let hub = &self.app.read(cx).settings.term_hub;
        hub.collapsed_repos.contains(entry)
    }

    /// 侧栏里看得到的终端（一个窗口只属于一台主机，[`Self::hub`] 已经只列那台的）。
    fn seen(&self, hub: &[RepoGroup]) -> Vec<Row> {
        rows_in(hub).cloned().collect()
    }

    /// 左栏里要画的：最上面固定的会话、固定的仓库，下面一个仓库一层，最后是临时会话。收起的一层
    /// 只列正在看的那条。
    fn side(&self, hub: &[RepoGroup], cx: &App) -> Side {
        let app = self.app.read(cx);
        let pins = &app.settings.term_hub;
        let looking = self.focused_slot().cloned();
        let temp_collapsed = pins.collapsed_temp.contains(&self.host);
        let archives = self.side_archives(cx);
        let archived_in = |entry: &RepoEntry| -> Vec<archive::SideArchive> {
            archives
                .iter()
                .filter(|item| item.entry.same_repo(entry))
                .cloned()
                .collect()
        };
        let repo = |(entry, rows): &Repo| {
            let (pinned, own) = ordered(rows, &pins.pinned_terms, &pins.order);
            let all: Vec<Row> = pinned.into_iter().chain(own).collect();
            let temp = fr_core::protocol::is_session_dir(&entry.path);
            let collapsed = match temp {
                true => temp_collapsed,
                false => pins.collapsed_repos.contains(entry),
            };
            let (listed, hidden) = match collapsed {
                true => {
                    (all.iter().cloned()).partition(|row| looking.as_ref() == Some(&row.slot()))
                }
                false => (all.clone(), Vec::new()),
            };
            SideRepo {
                entry: entry.clone(),
                all,
                listed,
                hidden,
                collapsed,
                archived: if temp { Vec::new() } else { archived_in(entry) },
            }
        };
        let pinned_terms: Vec<Row> = pins
            .pinned_terms
            .iter()
            .filter_map(|slot| row_in(hub, slot))
            .cloned()
            .collect();
        let pinned_repos: Vec<SideRepo> = pins
            .pinned_repos
            .iter()
            .filter_map(|entry| repo_in(hub, entry))
            .map(repo)
            .collect();
        let (mut repos, mut temp) = (Vec::new(), Vec::new());
        for item in hub.iter().flat_map(|group| &group.repos) {
            if pins.pinned_repos.contains(&item.0) {
                continue;
            }
            match fr_core::protocol::is_session_dir(&item.0.path) {
                true => temp.push(repo(item)),
                false => repos.push(repo(item)),
            }
        }
        // 只剩归档、没有会话的仓库（目录）也列出来，排在有会话的后面
        let (temp_archived, kept): (Vec<_>, Vec<_>) = archives
            .iter()
            .cloned()
            .partition(|item| fr_core::protocol::is_session_dir(&item.entry.path));
        for item in &kept {
            let listed =
                (pinned_repos.iter().chain(&repos)).any(|repo| repo.entry.same_repo(&item.entry));
            if !listed {
                repos.push(repo(&(item.entry.clone(), Vec::new())));
            }
        }
        temp.retain(|repo| !repo.all.is_empty());
        // 窗口的主机没连着：没有会话可列时（断开后还留着列表的照常列）左栏里给「连接」
        let offline = self.host != LOCAL && {
            let board = self.board.read(cx);
            let empty = repos.is_empty() && temp.is_empty() && pinned_terms.is_empty();
            !board.watching(&self.host) && (!board.is_offline(&self.host) || empty)
        };
        Side {
            pinned_terms,
            pinned_repos,
            repos,
            temp,
            temp_collapsed,
            temp_archived,
            offline,
        }
    }

    /// 左栏里从上到下能选的行（「临时会话」那一层不能选，直接是它的会话）：和画的一样，仓库没收起
    /// 时最后是「已归档 N」，展开着的再是各条归档；临时会话的归档在全部临时会话后面。
    fn picks(side: &Side, folds: &HashSet<archive::Fold>) -> Vec<Pick> {
        let pinned = side.pinned_terms.iter();
        let mut picks: Vec<Pick> = pinned.map(|row| Pick::Pinned(row.slot())).collect();
        let archives = |picks: &mut Vec<Pick>,
                        fold: archive::Fold,
                        list: &[archive::SideArchive]| {
            if list.is_empty() {
                return;
            }
            let open = folds.contains(&fold);
            picks.push(Pick::Fold(fold));
            if open {
                let items = list.iter();
                picks.extend(
                    items.map(|item| Pick::Archived(item.machine.clone(), item.info.id.clone())),
                );
            }
        };
        for repo in side.pinned_repos.iter().chain(&side.repos) {
            if !fr_core::protocol::is_session_dir(&repo.entry.path) {
                picks.push(Pick::Repo(repo.entry.clone()));
            }
            picks.extend(repo.listed.iter().map(|row| Pick::Term(row.slot())));
            if !repo.collapsed {
                archives(
                    &mut picks,
                    archive::Fold::Repo(repo.entry.clone()),
                    &repo.archived,
                );
            }
        }
        for repo in &side.temp {
            picks.extend(repo.listed.iter().map(|row| Pick::Term(row.slot())));
        }
        if !side.temp_collapsed {
            archives(&mut picks, archive::Fold::Temp, &side.temp_archived);
        }
        picks
    }

    /// 左栏里高亮哪一行：上一次选的是会话，就是显示着的那个会话的那一行（「已固定」里的，或者
    /// 仓库下面的）；那一行没列着，或者选的是仓库，就是选中的仓库。
    fn highlight(&self, side: &Side) -> Option<Pick> {
        let picks = Self::picks(side, &self.archive_folds);
        let listed = |pick: Pick| picks.contains(&pick).then_some(pick);
        if let Some(split) = &self.split {
            let slot = split.cells.get(split.focus).map(|cell| cell.slot.clone())?;
            return listed(Pick::Term(slot.clone())).or(listed(Pick::Pinned(slot)));
        }
        let term = || self.shown.clone().map(Pick::Term).and_then(listed);
        let on = match self.cursor {
            Cursor::Repo => None,
            Cursor::Pinned => {
                let pinned = self.shown.clone().map(Pick::Pinned);
                pinned.and_then(listed).or_else(term)
            }
            Cursor::Term => term(),
            Cursor::Fold => (self.fold_on.clone())
                .map(Pick::Fold)
                .and_then(listed)
                .or_else(term),
            Cursor::Archived => (self.archive.as_ref())
                .map(|peek| Pick::Archived(peek.machine().to_string(), peek.id().to_string()))
                .and_then(listed)
                .or_else(term),
        };
        on.or(self.repo.clone().map(Pick::Repo))
    }

    /// 这一页显示出来了：先选中一个要看的（待查看的优先），焦点放进终端（没有终端时在侧栏上）。
    pub fn shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.visible = true;
        let hub = self.hub(cx);
        let still = self
            .shown
            .as_ref()
            .is_some_and(|slot| row_in(&hub, slot).is_some());
        if !still && self.opening.is_none() {
            // 侧栏里看得到的优先（选了只看一台服务器时，别的服务器上的不在侧栏里）
            let seen = self.seen(&hub);
            let stopped = |row: &&Row| row.wants_look();
            let first = seen.iter().find(stopped).or(seen.first());
            let first = first.or(rows_in(&hub).next());
            self.shown = first.map(Row::slot);
            if let Some(row) = first {
                self.repo = Some(row.entry.clone());
                self.cursor = Cursor::Term;
            }
        }
        // 选中的仓库不在了（从工作区里移走了，或者那台服务器断开了）：换成第一个
        let listed = |entry: &RepoEntry| repo_in(&hub, entry).is_some();
        if !self.repo.as_ref().is_some_and(listed) {
            let first = hub.iter().flat_map(|group| &group.repos).next();
            self.repo = first.map(|(entry, _)| entry.clone());
        }
        self.sync(window, cx);
        self.focus.focus(window, cx);
        self.type_in(window, cx);
        cx.notify();
    }

    /// 这一页不显示了：不用再接着那个终端。刚开的、预设的命令还没输入的先留着，输入了再放：
    /// 放掉的话 kuaid 里已经开好的 shell 等不到这条命令（等提示符的计时在画面上）。
    pub fn hidden(&mut self, cx: &mut Context<Self>) {
        self.visible = false;
        self.cancel_rename(cx);
        // 对话页不显示了就不再接着：主机把接着的算作有人在看，这个会话就一直不自动休眠。没发的字和图
        // 存在全局里（见 `ChatView::new`），回来时重新接。正在发送、回答的留着，免得停在半路
        if self
            .chat
            .as_ref()
            .is_some_and(|chat| !chat.view.read(cx).busy(cx))
        {
            self.chat = None;
        }
        // 并排着的几格：不用再接着，回来时重新接（正在往里传文件的停着，传完再放）
        let cells: Vec<Peek> = self
            .split
            .as_mut()
            .map(|split| {
                split
                    .cells
                    .iter_mut()
                    .filter_map(|cell| cell.peek.take())
                    .collect()
            })
            .unwrap_or_default();
        for peek in cells {
            if peek.view.read(cx).busy() {
                self.parked.push(peek);
                self.watch_parked(cx);
            }
        }
        let starting = self
            .peek
            .as_ref()
            .is_some_and(|peek| peek.owned && peek.view.read(cx).run_pending());
        // 正在往里传文件的（不是自己开的也算）：停到 `parked` 里，传完再放
        if !starting
            && self
                .peek
                .as_ref()
                .is_some_and(|peek| peek.view.read(cx).busy())
        {
            self.set_peek(None, cx);
            return;
        }
        if starting {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(200))
                        .await;
                    let done = this.update(cx, |this, cx| {
                        // 又回到这一页了：接着用它
                        if this.visible {
                            return true;
                        }
                        let pending = this
                            .peek
                            .as_ref()
                            .is_some_and(|peek| peek.view.read(cx).run_pending());
                        if !pending {
                            this.peek = None;
                            cx.notify();
                        }
                        !pending
                    });
                    if done.unwrap_or(true) {
                        break;
                    }
                }
            })
            .detach();
        } else {
            self.peek = None;
        }
        cx.notify();
    }

    /// 焦点在右边的终端里：敲的字都归它。
    pub fn typing(&self, window: &Window, cx: &App) -> bool {
        let focused = |peek: &Peek| peek.view.focus_handle(cx).is_focused(window);
        match &self.split {
            Some(split) => split
                .cells
                .iter()
                .any(|cell| cell.peek.as_ref().is_some_and(focused)),
            None => {
                self.peek.as_ref().is_some_and(focused)
                    || self
                        .chat
                        .as_ref()
                        .is_some_and(|chat| chat.view.read(cx).contains_focus(window, cx))
            }
        }
    }

    /// 告诉 [`TermBoard`] 正显示着哪个（几个）终端：并排时是那几格，不然是选中的（正往里输入的另算）。
    pub fn shown_for_board(&self, window: &Window, cx: &App) -> Option<Shown> {
        // 右边换成了新建会话页、归档、定时任务：背后选着的会话不算看着，提醒照常
        if self.composer.is_some() || self.archive.is_some() || self.aside.is_some() {
            return None;
        }
        if let Some(split) = &self.split {
            let board = self.board.read(cx);
            let ids: Vec<TermId> = split
                .cells
                .iter()
                .filter_map(|cell| {
                    let rows = board.terms_of(&cell.slot.entry)?;
                    let row = rows
                        .into_iter()
                        .find(|row| row.number == cell.slot.number)?;
                    Some(row.id)
                })
                .collect();
            return Some(Shown::Split(ids));
        }
        let shown = match self.typing(window, cx) {
            true => Shown::Typing,
            false => Shown::Term,
        };
        self.shown_id(cx).map(shown)
    }

    /// 让右边的画面跟上：显示的终端换了一个、改了大小、别处把它重启了就重新接；它没了就换成这个
    /// 仓库里别的。终端列表有变化、选了别的、开了新的以后都来一遍。
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 说了要结束的，列表里没有了就不用再记
        if !self.ending.is_empty() {
            let listed: Vec<TermId> = {
                let groups = self.board.read(cx).repos(cx);
                rows_in(&groups).map(|row| row.id.clone()).collect()
            };
            self.ending.retain(|id| listed.contains(id));
        }
        self.check_pins(cx);
        if !self.visible {
            return;
        }
        if self.split.is_some() {
            self.sync_split(window, cx);
            return;
        }
        let typing = self.typing(window, cx);
        let hub = self.hub(cx);
        // 正在开的出现在列表里了
        if let Some(slot) = &self.opening
            && let Some(row) = row_in(&hub, slot)
        {
            if let Some(peek) = &mut self.peek
                && peek.owned
                && peek.slot == *slot
            {
                peek.id = Some(row.id.clone());
            }
            self.opening = None;
        }
        // 显示着的终端没了（在别处结束了）：换成这个仓库里别的
        let gone = |slot: &TermSlot| row_in(&hub, slot).is_none();
        if self.shown.as_ref().is_some_and(gone) && self.shown != self.opening {
            self.shown = self.first_in_repo(&hub, cx);
        }
        // 刚打开时列表还没读到、什么都没选：读到了就和打开这一页时一样先选一个（待查看的优先）
        if self.shown.is_none() && self.repo.is_none() && self.opening.is_none() {
            let seen = self.seen(&hub);
            let first = seen.iter().find(|row| row.wants_look()).or(seen.first());
            if let Some(row) = first {
                self.repo = Some(row.entry.clone());
                self.cursor = Cursor::Term;
                self.shown = Some(row.slot());
            }
        }
        let Some(slot) = self.shown.clone() else {
            self.peek = None;
            self.chat = None;
            // 正往里输入的那个终端没了：焦点回到侧栏上，不然键盘没人接
            if typing {
                self.focus.focus(window, cx);
            }
            return;
        };
        let Some(row) = row_in(&hub, &slot) else {
            // 刚开的对话会话，列表里还没有：对话页已经建好（见 `show_agent`），等它出现
            if self.chat.as_ref().is_some_and(|chat| chat.slot == slot) {
                self.set_peek(None, cx);
                return;
            }
            self.chat = None;
            // 正在开、列表里还没有：自己开的那个画面留着（没有就建），它负责去开
            let mine = |peek: &Peek| peek.owned && peek.slot == slot;
            if !self.peek.as_ref().is_some_and(mine) {
                self.open_view(slot, window, cx);
            }
            return;
        };
        let Some(conn) = self.board.read(cx).conn(&row.id.machine) else {
            self.peek = None;
            self.chat = None;
            if typing {
                self.focus.focus(window, cx);
            }
            return;
        };
        // 对话会话：没有终端画面，右边是对话页
        if row.agent.is_some() {
            let row = row.clone();
            self.set_peek(None, cx);
            self.ensure_chat(&row, conn, window, cx);
            return;
        }
        self.chat = None;
        let size = Some((row.cols.max(2), row.rows.max(1)));
        let same = self.peek.as_ref().is_some_and(|peek| peek.slot == slot);
        let current = self.peek.as_ref().is_some_and(|peek| {
            let view = peek.view.read(cx);
            peek.slot == slot
                && peek.id.as_ref() == Some(&row.id)
                // 自己开的管着它的大小，不用跟
                && (peek.owned || view.size() == size)
                // 那台电脑换了连接（改了地址）：两边终端编号、大小一样也得重新接，不然输入还发给旧的
                // 那台。自己开的还没接上时没有连接，不算
                && view.conn().is_none_or(|old| std::sync::Arc::ptr_eq(&old, &conn))
        });
        if current {
            return;
        }
        // 刚才切走时还在传文件、停着的就是这个终端：接着用它（传输、进度都在它身上）
        if let Some(at) = self
            .parked
            .iter()
            .position(|peek| peek.slot == slot && peek.id.as_ref() == Some(&row.id))
        {
            let peek = self.parked.remove(at);
            self.set_peek(Some(peek), cx);
            return;
        }
        let view = cx.new(|cx| {
            let mut view = TerminalView::watch(&conn, &row.id, row.cols, row.rows, window, cx);
            // 休眠的横幅画在框外面，和归档的一样（见 `render_main`）
            view.banner_outside();
            view
        });
        let events = self.link_view(&view, &row.entry, cx);
        // 正往里输入时它改了大小、被别处重启了：换上新建的那个，焦点跟过去。大小是别处改的，跟着它，
        // 这边打字、点画面时再要回来（不然两台电脑焦点都停在这个终端里时一直来回改，见
        // `TerminalView::wants_size`）
        if typing {
            match same {
                true => {
                    view.update(cx, |view, _| view.follow_size());
                    view.focus_handle(cx).focus(window, cx);
                }
                false => self.focus.focus(window, cx),
            }
        }
        let peek = Peek {
            slot,
            id: Some(row.id.clone()),
            view,
            owned: false,
            _events: events,
        };
        self.set_peek(Some(peek), cx);
    }

    /// 右边显示着的终端接上的 kuaid 终端编号，还没接上是 None（界面测试核对用）。
    #[cfg(test)]
    pub(crate) fn shown_term_id(&self, cx: &App) -> Option<String> {
        self.peek.as_ref()?.view.read(cx).term_id()
    }

    /// 换上显示的画面。换下来的还在忙（正在往里传文件、预设的命令还没输入）就先停着，忙完再放：
    /// 原来一换终端、离开这一页，传了一半的文件就停了。
    /// 开在 Kuai 进程里、程序还在跑的终端（本机的 kuaid 用不了时退回到这样开；退出 Kuai 时将结束）。
    pub(crate) fn local_running(&self, cx: &App) -> usize {
        (self.peek.iter().chain(&self.parked))
            .filter(|peek| {
                let view = peek.view.read(cx);
                view.in_process() && view.is_running()
            })
            .count()
    }

    fn set_peek(&mut self, peek: Option<Peek>, cx: &mut Context<Self>) {
        if let Some(old) = self.peek.take() {
            let reused = peek
                .as_ref()
                .is_some_and(|new| new.view.entity_id() == old.view.entity_id());
            if !reused && old.view.read(cx).busy() {
                self.parked.push(old);
                self.watch_parked(cx);
            }
        }
        self.peek = peek;
    }

    /// 隔一会儿看一眼停着的画面，忙完的放掉；都放完了就不看了。
    fn watch_parked(&mut self, cx: &mut Context<Self>) {
        if self.parked_task.is_some() {
            return;
        }
        self.parked_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(300))
                    .await;
                let left = this.update(cx, |this, cx| {
                    this.parked.retain(|peek| peek.view.read(cx).busy());
                    if this.parked.is_empty() {
                        this.parked_task = None;
                    }
                    this.parked.len()
                });
                if left.unwrap_or(0) == 0 {
                    break;
                }
            }
        }));
    }

    /// 告诉画面它开在哪个仓库（认终端里的路径用），按住 Ctrl 单击了仓库里的文件时离开这一页去
    /// 打开它（见 [`Go::File`]）。
    fn link_view(
        &self,
        view: &Entity<TerminalView>,
        entry: &RepoEntry,
        cx: &mut Context<Self>,
    ) -> Subscription {
        let local = entry.server.is_none();
        let (board, machine) = (self.board.downgrade(), machine_of(entry).to_string());
        let base = LinkBase {
            root: entry.path.clone(),
            sub: String::new(),
            local,
            server: entry.server.clone(),
            // 本机的直接看；服务器上的问那台的 kuaid（每次现拿连接：会断、会换）
            channel: Rc::new(move |cx: &App| match local {
                true => Some(Channel::Local),
                false => board
                    .upgrade()?
                    .read(cx)
                    .conn(&machine)
                    .map(Channel::Remote),
            }),
        };
        view.update(cx, |view, _| view.set_link_base(base));
        let entry = entry.clone();
        cx.subscribe(view, move |_, _, event: &TerminalEvent, cx| match event {
            TerminalEvent::OpenFile { path, at, dir } => cx.emit(Go::File {
                entry: entry.clone(),
                path: path.clone(),
                at: *at,
                dir: *dir,
            }),
        })
    }

    /// 选中的仓库里先显示哪个会话：左栏里它下面的第一个。
    fn first_in_repo(&self, hub: &[RepoGroup], cx: &App) -> Option<TermSlot> {
        let (_, rows) = repo_in(hub, self.repo.as_ref()?)?;
        let pins = &self.app.read(cx).settings.term_hub;
        let (pinned, own) = ordered(rows, &pins.pinned_terms, &pins.order);
        pinned.first().or(own.first()).map(Row::slot)
    }

    /// 在侧栏里选中一个仓库：右边换成它的终端。
    fn select_repo(&mut self, entry: RepoEntry, window: &mut Window, cx: &mut Context<Self>) {
        let hub = self.hub(cx);
        // 已经显示着这个仓库里的终端：不动
        let keep = self
            .shown
            .as_ref()
            .is_some_and(|slot| slot.entry == entry && row_in(&hub, slot).is_some());
        self.repo = Some(entry);
        self.cursor = Cursor::Repo;
        if !keep {
            self.opening = None;
            self.shown = self.first_in_repo(&hub, cx);
        }
        self.sync(window, cx);
        self.leave_aside(cx);
        cx.notify();
    }

    /// 别处要看一个仓库的终端（工作区页上点了终端个数）：侧栏选中它，右边显示它的终端。
    pub fn reveal_repo(&mut self, entry: &RepoEntry, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_split(cx);
        self.select_repo(entry.clone(), window, cx);
        self.focus.focus(window, cx);
        self.type_in(window, cx);
    }

    /// 别处要在这一页看一个终端（提醒里点「前往」、点了系统通知）：右边显示它，焦点进去（并排着的、
    /// 它在并排里就换到那一格）。
    pub fn reveal_term(&mut self, slot: &TermSlot, window: &mut Window, cx: &mut Context<Self>) {
        let in_split = self
            .split
            .as_ref()
            .is_some_and(|split| split.cells.iter().any(|cell| cell.slot == *slot));
        if !in_split {
            self.leave_split(cx);
        }
        self.select_term(slot.clone(), window, cx);
        self.focus.focus(window, cx);
        self.type_in(window, cx);
    }

    /// 显示一个终端（点标签、点侧栏里仓库下面它那一行）。并排着时：它在并排里就把焦点换过去，不在就
    /// 换掉焦点格里的那个。
    fn select_term(&mut self, slot: TermSlot, window: &mut Window, cx: &mut Context<Self>) {
        log::info!(
            "会话页选中终端：{} 的第 {} 个{}",
            slot.entry.path,
            slot.number,
            if self.split.is_some() {
                "（并排中）"
            } else {
                ""
            }
        );
        // 对话会话不能并排：选了它就退出并排
        if self.split.is_some() && self.find(&slot, cx).is_some_and(|row| row.agent.is_some()) {
            self.leave_split(cx);
        }
        if let Some(split) = &mut self.split {
            match split.cells.iter().position(|cell| cell.slot == slot) {
                Some(at) => split.focus_on(at),
                None => {
                    let at = split.focus.min(split.cells.len().saturating_sub(1));
                    if let Some(cell) = split.cells.get_mut(at) {
                        cell.slot = slot.clone();
                        cell.peek = None;
                    }
                    split.focus_on(at);
                }
            }
            self.repo = Some(slot.entry.clone());
            self.sync(window, cx);
            cx.notify();
            return;
        }
        if self.opening.as_ref() != Some(&slot) {
            self.opening = None;
        }
        self.repo = Some(slot.entry.clone());
        self.cursor = Cursor::Term;
        self.shown = Some(slot);
        self.sync(window, cx);
        self.leave_aside(cx);
        cx.notify();
    }

    /// 右边显示着定时任务时在左边选了会话、仓库，新开了会话：请主窗口把右边换回会话。
    fn leave_aside(&mut self, cx: &mut Context<Self>) {
        self.close_composer(cx);
        self.close_archive(cx);
        if self.aside.is_some() {
            cx.emit(Go::Sessions);
        }
    }

    /// 显示一个固定的终端（点「已固定」里它那一行）：高亮留在那一行上。
    fn select_pinned(&mut self, slot: TermSlot, window: &mut Window, cx: &mut Context<Self>) {
        self.select_term(slot, window, cx);
        self.cursor = Cursor::Pinned;
    }

    /// 点了侧栏里的一个会话（`pinned`：「已固定」里那一行）：显示它、焦点进去，马上算看过。程序自动
    /// 选中的要等选到别的、离开这一页才算（见 [`fr_term::term_board`] 的说明）。
    fn click_term(
        &mut self,
        slot: TermSlot,
        pinned: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus.focus(window, cx);
        match pinned {
            true => self.select_pinned(slot.clone(), window, cx),
            false => self.select_term(slot.clone(), window, cx),
        }
        self.type_in(window, cx);
        if let Some(row) = self.find(&slot, cx) {
            self.board
                .update(cx, |board, cx| board.mark_seen(&row.id, cx));
        }
    }

    fn pick(&mut self, pick: Pick, side: &Side, window: &mut Window, cx: &mut Context<Self>) {
        match pick {
            Pick::Pinned(slot) => self.select_pinned(slot, window, cx),
            Pick::Term(slot) => self.select_term(slot, window, cx),
            Pick::Repo(entry) => self.select_repo(entry, window, cx),
            Pick::Fold(fold) => {
                self.fold_on = Some(fold);
                self.cursor = Cursor::Fold;
                cx.notify();
            }
            Pick::Archived(machine, id) => {
                let item = (side.repos().flat_map(|repo| &repo.archived))
                    .chain(&side.temp_archived)
                    .find(|item| item.machine == machine && item.info.id == id)
                    .cloned();
                if let Some(item) = item {
                    self.open_archive(&item, window, cx);
                    self.cursor = Cursor::Archived;
                }
            }
        }
    }

    /// 这个仓库在侧栏里列在哪个工作区下面（「打开工作区」在几个工作区里时它排第一）；在「未加入
    /// 工作区」里、不在侧栏里是 None。
    pub fn listed_under(&self, entry: &RepoEntry, cx: &App) -> Option<WorkspaceKey> {
        listed_in(&self.hub(cx), entry)
    }

    /// 焦点放到右边的终端里，开始输入（后退回到这一页时，离开前就在输入的也放回去）。
    pub fn type_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 对话会话：光标进对话页的输入框
        if self.split.is_none()
            && let Some(chat) = &self.chat
        {
            chat.view.focus_handle(cx).focus(window, cx);
            cx.notify();
            return;
        }
        let peek = match &self.split {
            Some(split) => split
                .cells
                .get(split.focus)
                .and_then(|cell| cell.peek.as_ref()),
            None => self.peek.as_ref(),
        };
        if let Some(peek) = peek {
            peek.view.focus_handle(cx).focus(window, cx);
            cx.notify();
        }
    }

    /// 打开显示着的终端所在的仓库；没有显示着的就打开选中的仓库（工具栏的「打开仓库」、Enter）。
    /// 1.17 是把终端开成标签页，2026-11-20 去掉了终端标签页。
    fn go(&mut self, cx: &mut Context<Self>) {
        let entry = match (self.focused_slot(), &self.repo) {
            (Some(slot), _) => slot.entry.clone(),
            (None, Some(entry)) => entry.clone(),
            (None, None) => return,
        };
        if !self.is_git_repo(&entry, cx) {
            return;
        }
        cx.emit(Go::Repo(entry));
    }

    /// 会话所在的那一层收着的话展开（仓库，或者「临时会话」）。
    fn unfold(&mut self, entry: &RepoEntry, cx: &mut Context<Self>) {
        if fr_core::protocol::is_session_dir(&entry.path) {
            let hub = &self.app.read(cx).settings.term_hub;
            if hub.collapsed_temp.contains(&self.host) {
                self.toggle_temp(cx);
            }
        } else if self.collapsed_repo(entry, cx) {
            self.toggle_repo(entry, cx);
        }
    }

    /// 把仓库放进工作区（右键菜单的「添加到工作区」）：它挪到那个工作区那一节里，那一节收着就
    /// 展开，选中它（右边换成它的终端；原来只改了选中的，右边还显示着别的仓库的终端）。
    fn add_to_workspace(
        &mut self,
        key: WorkspaceKey,
        entry: RepoEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let added = self
            .app
            .update(cx, |app, cx| app.add_to_workspace(&key, &entry, cx));
        if added {
            self.select_repo(entry, window, cx);
        }
        cx.notify();
    }

    /// 收起、展开一个仓库下面的终端。
    fn toggle_repo(&mut self, entry: &RepoEntry, cx: &mut Context<Self>) {
        self.app.update(cx, |app, cx| {
            app.edit_term_hub(cx, |hub| match hub.collapsed_repos.contains(entry) {
                true => hub.collapsed_repos.retain(|other| other != entry),
                false => hub.collapsed_repos.push(entry.clone()),
            })
        });
        cx.notify();
    }

    fn toggle_pin_term(&mut self, slot: &TermSlot, cx: &mut Context<Self>) {
        self.app.update(cx, |app, cx| {
            app.edit_term_hub(cx, |hub| match hub.pinned_terms.contains(slot) {
                true => hub.pinned_terms.retain(|other| other != slot),
                false => hub.pinned_terms.push(slot.clone()),
            })
        });
        cx.notify();
    }

    fn toggle_pin_repo(&mut self, entry: &RepoEntry, cx: &mut Context<Self>) {
        self.app.update(cx, |app, cx| {
            app.edit_term_hub(cx, |hub| match hub.pinned_repos.contains(entry) {
                true => hub.pinned_repos.retain(|other| other != entry),
                false => hub.pinned_repos.push(entry.clone()),
            })
        });
        cx.notify();
    }

    /// 固定的、拖动排过的终端里，哪些已经不在了：那台电脑的终端列表读到了，里面却没有它。没连着的
    /// 电脑上的不算（连上以后回来）。
    fn missing_pins(&self, cx: &App) -> Vec<TermSlot> {
        let board = self.board.read(cx);
        let hub = &self.app.read(cx).settings.term_hub;
        hub.pinned_terms
            .iter()
            .chain(&hub.order)
            .filter(|slot| self.opening.as_ref() != Some(*slot))
            .filter(|slot| {
                board
                    .listed_of(&slot.entry)
                    .is_some_and(|rows| rows.iter().all(|row| row.number != slot.number))
            })
            .cloned()
            .collect()
    }

    /// 固定的终端结束了就不再固定，拖动排过的也不再记它的位置。重启时列表里会空一下，所以等一会儿
    /// 再看一遍。
    fn check_pins(&mut self, cx: &mut Context<Self>) {
        if self.unpin.is_some() || self.missing_pins(cx).is_empty() {
            return;
        }
        self.unpin = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(UNPIN_AFTER).await;
            this.update(cx, |this, cx| {
                this.unpin = None;
                let gone = this.missing_pins(cx);
                if gone.is_empty() {
                    return;
                }
                this.app.update(cx, |app, cx| {
                    app.edit_term_hub(cx, |hub| {
                        hub.pinned_terms.retain(|slot| !gone.contains(slot));
                        hub.order.retain(|slot| !gone.contains(slot));
                    })
                });
                cx.notify();
            })
            .ok();
        }));
    }

    /// 结束一个终端时不再记它排在哪；返回它原来在 `TermHub::order` 里的位置（没排过是 None）。
    fn forget_rank(&mut self, slot: &TermSlot, cx: &mut Context<Self>) -> Option<usize> {
        let hub = &self.app.read(cx).settings.term_hub;
        let at = hub.order.iter().position(|other| other == slot)?;
        self.app.update(cx, |app, cx| {
            app.edit_term_hub(cx, |hub| {
                hub.order.remove(at);
            })
        });
        Some(at)
    }

    /// 拖着 `dragged` 放到 `target`（`spot` 那一处）的前面或后面会排成什么样（见 [`rearrange`]）。
    /// 别的仓库的终端只能在「已固定」里排。
    fn plan_drop(
        &self,
        dragged: &TermSlot,
        spot: Spot,
        target: &TermSlot,
        after: bool,
        cx: &App,
    ) -> Option<(Vec<TermSlot>, Vec<TermSlot>)> {
        if spot != Spot::Pinned && dragged.entry != target.entry {
            return None;
        }
        let hub = &self.app.read(cx).settings.term_hub;
        let into_pinned = spot == Spot::Pinned || hub.pinned_terms.contains(target);
        let own: Vec<TermSlot> = match into_pinned {
            true => Vec::new(),
            false => {
                let rows: Vec<Row> = self
                    .board
                    .read(cx)
                    .listed_of(&target.entry)?
                    .into_iter()
                    .filter(|row| !self.ending.contains(&row.id))
                    .collect();
                let (_, own) = ordered(&rows, &hub.pinned_terms, &hub.order);
                own.iter().map(Row::slot).collect()
            }
        };
        rearrange(
            &hub.pinned_terms,
            &hub.order,
            &own,
            dragged,
            target,
            into_pinned,
            after,
        )
    }

    /// 拖着终端经过 `target`（`spot` 那一处）：鼠标在它上面就记下放下会排到它前面还是后面，画位置线；
    /// 移开了就不记。滚动区里滚出去的行位置还在，鼠标得在露出来的范围里才算。
    fn aim_at(
        &mut self,
        spot: Spot,
        target: &TermSlot,
        event: &DragMoveEvent<DragTerm>,
        cx: &mut Context<Self>,
    ) {
        let at = event.event.position;
        let clip = self.tree_clip;
        let here = |aim: &Aim| aim.spot == spot && aim.target == *target;
        if !event.bounds.contains(&at) || clip.is_some_and(|clip| !clip.contains(&at)) {
            if self.aim.as_ref().is_some_and(here) {
                self.aim = None;
                cx.notify();
            }
            return;
        }
        let middle = event.bounds.center();
        let after = at.y > middle.y;
        let same = |aim: &Aim| here(aim) && aim.after == after && aim.bounds == event.bounds;
        if self.aim.as_ref().is_some_and(same) {
            return;
        }
        let dragged = event.drag(cx).slot();
        let plan = self.plan_drop(&dragged, spot, target, after, cx);
        let was = self.pinned_term(&dragged, cx);
        let pin = plan
            .as_ref()
            .map(|(pins, _)| pins.contains(&dragged))
            .filter(|now| *now != was);
        self.aim = Some(Aim {
            spot,
            target: target.clone(),
            after,
            moves: plan.is_some(),
            pin,
            bounds: event.bounds,
        });
        cx.notify();
    }

    /// 拖着的终端在 `target` 上放下：按刚才记下的前后排进去（见 [`rearrange`]）。
    ///
    /// 放下时取消排着队的悬停提示：拖的时候鼠标停过的那个标签（行）排了提示，半秒后在放下的
    /// 地方弹出来；标签按位置编号，排过以后那个位置换了一个终端，提示上写的却是原来那个的名字。
    fn drop_on(
        &mut self,
        spot: Spot,
        target: &TermSlot,
        drag: &DragTerm,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        ui::cancel_pending_tip(window, cx);
        let after = self
            .aim
            .take()
            .filter(|aim| aim.spot == spot && aim.target == *target)
            .is_some_and(|aim| aim.after);
        self.dragging = None;
        let dragged = drag.slot();
        if let Some((pins, order)) = self.plan_drop(&dragged, spot, target, after, cx) {
            log::info!(
                "会话页拖动排序：{} 的第 {} 个放到第 {} 个{}",
                dragged.entry.path,
                dragged.number,
                target.number,
                if after { "后面" } else { "前面" }
            );
            self.app.update(cx, |app, cx| {
                app.edit_term_hub(cx, |hub| {
                    hub.pinned_terms = pins;
                    hub.order = order;
                })
            });
        }
        cx.notify();
    }

    /// 拖动排序的位置线：`after` 为真画在后面（标签的右边、行的下边）。
    fn aim_line(&self, spot: Spot, slot: &TermSlot, cx: &App) -> Option<Div> {
        let aim = self
            .aim
            .as_ref()
            .filter(|aim| aim.moves && aim.spot == spot && aim.target == *slot)?;
        let line = div().absolute().bg(cx.theme().primary).rounded_full();
        let line = line.left(px(10.)).right(px(10.)).h(px(2.));
        Some(match aim.after {
            true => line.bottom(px(-1.)),
            false => line.top(px(-1.)),
        })
    }

    /// 在一个仓库里新开一个终端，显示它，焦点进去；新开的 shell 里输入 `start`（None 是只开 shell）。
    /// 序号用这个仓库里最小的空号：先问一遍那台电脑的 kuaid 现在有哪几个（它可能刚被拉起来，列表
    /// 还没推过来）。
    pub fn new_terminal_with(
        &mut self,
        entry: RepoEntry,
        start: Option<presets::Start>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_terminal_in(entry, String::new(), start, window, cx);
    }

    /// 同 [`Self::new_terminal_with`]，开在仓库里的 `dir` 目录（相对仓库根，空的是仓库根；文件页的
    /// 「终端」、目录树的「在此新建终端」）。
    pub fn new_terminal_in(
        &mut self,
        entry: RepoEntry,
        dir: String,
        start: Option<presets::Start>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_terminal_first(entry, dir, start, None, None, None, window, cx);
    }

    /// 在主机的临时目录里新开一个终端运行 `start`（「AI 程序」的安装、更新、登录）。
    pub fn new_bare_with(
        &mut self,
        start: presets::Start,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_bare_first(self.host.clone(), Some(start), None, window, cx);
    }

    /// 提交新建会话以后窗口换到了别的主机（终端在这一页打开时才启动）：不开在这一页，写好的话和附件
    /// 放回新建会话页。窗口还是 `host` 的回 false。
    fn host_moved(
        &mut self,
        host: &str,
        prompt: Option<String>,
        drafts: Vec<fr_chat::chat::attach::Draft>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.host == host {
            return false;
        }
        let text = tr("已切换主机，会话未启动");
        window.push_notification(Notification::warning(text).autohide(false), cx);
        let prompt = prompt.unwrap_or_default();
        if !prompt.is_empty() || !drafts.is_empty() {
            self.restore_composer(None, prompt, drafts, window, cx);
        }
        true
    }

    /// 新建会话页开的终端：开在仓库的目录、新工作树或已有的工作树里。
    fn new_terminal_at(
        &mut self,
        entry: RepoEntry,
        place: crate::session_new::Place,
        start: Option<presets::Start>,
        first: Option<fr_core::protocol::TermLaunch>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::session_new::Place;
        let (dir, tree) = match place {
            Place::Here => (String::new(), None),
            Place::New(tree) => (String::new(), Some(Tree::New(tree))),
            Place::Tree(path) => (path, None),
        };
        self.new_terminal_first(entry, dir, start, first, tree, None, window, cx);
    }

    /// 同 [`Self::new_terminal_in`]，`first` 是新建会话页写的第一句话（由 kuaid 输入），`tree`：开在
    /// 哪个工作树里，`continued`：继续的归档（kuaid 接上了删它）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new_terminal_first(
        &mut self,
        entry: RepoEntry,
        dir: String,
        start: Option<presets::Start>,
        first: Option<fr_core::protocol::TermLaunch>,
        tree: Option<Tree>,
        continued: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let vars = (start.as_ref()).is_some_and(|start| presets::repo_vars_in(&start.command));
        let connecting = self.app.update(cx, |app, cx| match &entry.server {
            Some(server) if !app.knows_server(server) => None,
            Some(server) => Some(app.connect(server, cx)),
            None => Some(app.connect_local(cx)),
        });
        let Some(connecting) = connecting else {
            let text = tf!("终端启动失败：{err}", err = tr("未找到主机设置"));
            window.push_notification(Notification::error(text).autohide(false), cx);
            if let Some(first) = first {
                self.restore_composer(Some(entry), first.prompt, Vec::new(), window, cx);
            }
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let listed = match connecting.await {
                Ok(conn) => {
                    // 仓库变量由 kuaid 照仓库换；旧版的不换，按原样交给 shell
                    let raw = vars && !conn.can(fr_core::protocol::CAP_REPO_VARS);
                    let terms = conn.term_list().await.map_err(|err| format!("{err:#}"));
                    terms.map(|terms| (terms, raw))
                }
                Err(err) => Err(err.to_string()),
            };
            this.update_in(cx, |this, window, cx| match listed {
                Ok(_) if this.host != machine_of(&entry) => {
                    let prompt = first.map(|first| first.prompt);
                    this.host_moved(machine_of(&entry), prompt, Vec::new(), window, cx);
                }
                Ok((terms, raw)) => {
                    if raw {
                        let text = tr(
                            "主机上的 kuaid 版本较旧，预设中的 $branch、$sha 等变量按原样运行。",
                        );
                        window.push_notification(Notification::warning(text), cx);
                    }
                    let mut used: Vec<u32> = terms
                        .iter()
                        .filter_map(|term| terminal::session_number(&entry.path, &term.key))
                        .collect();
                    // 连着点了两次：前一个刚开、kuaid 里还没有它，问到的列表里也就没有。同名的
                    // term_open 只是接上，两次开的会是同一个终端
                    let opening = this.opening.iter().filter(|slot| slot.entry == entry);
                    used.extend(opening.map(|slot| slot.number));
                    if let Some((_, rows)) = repo_in(&this.hub(cx), &entry) {
                        used.extend(rows.iter().map(|row| row.number));
                    }
                    let slot = TermSlot {
                        entry,
                        number: free_number(&used),
                    };
                    this.fresh.push((slot.clone(), start, String::new()));
                    if !dir.is_empty() {
                        this.start_dirs.push((slot.clone(), dir));
                    }
                    if let Some(first) = first {
                        this.first_runs.push((slot.clone(), first));
                    }
                    if let Some(tree) = tree {
                        this.new_trees.push((slot.clone(), tree));
                    }
                    if let Some(archive) = continued {
                        this.continued.push((slot.clone(), archive));
                    }
                    this.open(slot, window, cx);
                }
                Err(err) => {
                    let text = tf!("终端启动失败：{err}", err);
                    window.push_notification(Notification::error(text).autohide(false), cx);
                    if let Some(first) = first {
                        this.restore_composer(Some(entry), first.prompt, Vec::new(), window, cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// 启动失败：新建会话页带着写好的第一句话、附件重开，不让它们丢掉。等的这一会儿又开了新建会话页、
    /// 写了新的：不换它选的仓库，原来写的接在后面（[`crate::session_new::NewSession::put_back`]）。
    fn restore_composer(
        &mut self,
        repo: Option<RepoEntry>,
        prompt: String,
        drafts: Vec<fr_chat::chat::attach::Draft>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let writing = (self.composer.as_ref()).is_some_and(|page| !page.read(cx).is_blank(cx));
        self.compose(repo.filter(|_| !writing), window, cx);
        if let Some(composer) = &self.composer {
            composer.update(cx, |page, cx| page.put_back(prompt, drafts, window, cx));
        }
    }

    /// 新建会话页开终端时附了图片、文件：换成路径（本机的直接给，剪贴板里的图片存成临时文件；服务器上
    /// 的先传上去），接在第一句话后面，再开终端。
    fn new_terminal_files(
        &mut self,
        begin: crate::session_new::Begin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host = match &begin.repo {
            Some(entry) => machine_of(entry).to_string(),
            None => self.host.clone(),
        };
        let local = host == fr_ui::machines::LOCAL;
        let connecting = match local {
            true => None,
            false => self.app.update(cx, |app, cx| {
                app.knows_server(&host).then(|| app.connect(&host, cx))
            }),
        };
        if !local && connecting.is_none() {
            let text = tf!("终端启动失败：{err}", err = tr("未找到主机设置"));
            window.push_notification(Notification::error(text).autohide(false), cx);
            let prompt = begin.first.map(|first| first.prompt).unwrap_or_default();
            return self.restore_composer(begin.repo, prompt, begin.drafts, window, cx);
        }
        let items: Vec<fr_term::terminal::Attachment> = begin
            .drafts
            .iter()
            .map(|draft| draft.attachment.clone())
            .collect();
        cx.spawn_in(window, async move |this, cx| {
            let paths: Result<Vec<String>, String> = async {
                let Some(connecting) = connecting else {
                    return cx
                        .background_spawn(async move { fr_term::terminal::local_paths(items) })
                        .await;
                };
                let conn = connecting.await.map_err(|err| err.to_string())?;
                let (uploads, folder) = cx
                    .background_spawn(async move { fr_term::terminal::uploads(items) })
                    .await?;
                if let Some(name) = folder {
                    return Err(tf!("不能发送文件夹：{name}", name));
                }
                fr_chat::chat::attach::upload(conn, uploads).await
            }
            .await;
            this.update_in(cx, |this, window, cx| match paths {
                Ok(_) if this.host != host => {
                    let prompt = begin.first.map(|first| first.prompt);
                    this.host_moved(&host, prompt, begin.drafts, window, cx);
                }
                Ok(paths) => {
                    let first = begin.first.map(|mut first| {
                        first.prompt = fr_chat::chat::attach::with_paths(&first.prompt, &paths);
                        first
                    });
                    match begin.repo {
                        Some(entry) => {
                            this.new_terminal_at(entry, begin.place, begin.start, first, window, cx)
                        }
                        // 开在提交时的主机上（附件也是按它准备的），不是窗口现在的主机
                        None => this.new_bare_first(host, begin.start, first, window, cx),
                    }
                }
                Err(err) => {
                    let text = tf!("终端启动失败：{err}", err);
                    window.push_notification(Notification::error(text).autohide(false), cx);
                    let prompt = begin.first.map(|first| first.prompt).unwrap_or_default();
                    this.restore_composer(begin.repo, prompt, begin.drafts, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// 新建一个不绑仓库的会话（新建会话页的「不选仓库」）：请主机 `host`（提交时窗口的主机）建一个
    /// 临时目录（要运行的程序会问信任的由主机替它信任），会话开在里面。`first` 是写的第一句话（由
    /// kuaid 输入）。
    fn new_bare_first(
        &mut self,
        host: String,
        start: Option<presets::Start>,
        first: Option<fr_core::protocol::TermLaunch>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let connecting = self.app.update(cx, |app, cx| match host.as_str() {
            fr_ui::machines::LOCAL => Some(app.connect_local(cx)),
            host if app.knows_server(host) => Some(app.connect(host, cx)),
            _ => None,
        });
        let Some(connecting) = connecting else {
            let text = tf!("终端启动失败：{err}", err = tr("未找到主机设置"));
            window.push_notification(Notification::error(text).autohide(false), cx);
            if let Some(first) = first {
                self.restore_composer(None, first.prompt, Vec::new(), window, cx);
            }
            return;
        };
        let ask = fr_core::tasks::SessionDirAsk {
            command: start
                .as_ref()
                .map(|start| start.command.clone())
                .unwrap_or_default(),
        };
        cx.spawn_in(window, async move |this, cx| {
            let made = match connecting.await {
                Ok(conn) => conn
                    .session_dir(&ask)
                    .await
                    .map_err(|err| format!("{err:#}")),
                Err(err) => Err(err.to_string()),
            };
            this.update_in(cx, |this, window, cx| match made {
                Ok(_) if this.host != host => {
                    let prompt = first.map(|first| first.prompt);
                    this.host_moved(&host, prompt, Vec::new(), window, cx);
                }
                Ok(dir) => {
                    // 目录照主机报的写（Windows 上也是正斜杠），终端列表里按同样的写法归到它
                    // （见 `term_board::owner`）
                    let entry = RepoEntry {
                        server: (host != fr_ui::machines::LOCAL).then(|| host.clone()),
                        path: fr_core::dir::forward_slashes(&dir.path),
                    };
                    let slot = TermSlot { entry, number: 1 };
                    this.fresh.push((slot.clone(), start, String::new()));
                    if let Some(first) = first {
                        this.first_runs.push((slot.clone(), first));
                    }
                    this.open(slot, window, cx);
                }
                Err(err) => {
                    let text = tf!("终端启动失败：{err}", err);
                    window.push_notification(Notification::error(text).autohide(false), cx);
                    if let Some(first) = first {
                        this.restore_composer(None, first.prompt, Vec::new(), window, cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// 「新建」（侧栏顶上的、Ctrl+Shift+N）：右边换成新建会话页，仓库先填选中的那个。
    pub fn pick_new_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let repo = self.current_repo(cx);
        self.compose(repo, window, cx);
    }

    /// 右边换成新建会话页；`repo` 是先填上的仓库（没有就是上次选的）。已经开着就只换仓库。
    pub fn compose(
        &mut self,
        repo: Option<RepoEntry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::session_new::{NewSession, NewSessionEvent};
        // 右边显示着定时任务、归档：换回会话这一边。已经开着的新建会话页留着，写了的不清掉
        self.close_archive(cx);
        if self.aside.is_some() {
            cx.emit(Go::Sessions);
        }
        if let Some(composer) = &self.composer {
            if let Some(entry) = repo {
                composer.update(cx, |page, cx| page.set_repo(entry, cx));
            }
            composer.focus_handle(cx).focus(window, cx);
            return;
        }
        let (app, host) = (self.app.clone(), self.host.clone());
        let overview = cx.entity().downgrade();
        let composer = cx.new(|cx| {
            let mut page = NewSession::new(app, host, repo, window, cx);
            // 下面写仓库现在的分支：会话页读过的（详情面板）
            page.set_branch_of(std::rc::Rc::new(move |entry: &RepoEntry, cx: &App| {
                overview.upgrade()?.read(cx).branch_name(entry)
            }));
            page
        });
        self._composer = Some(cx.subscribe_in(
            &composer,
            window,
            |this, _, event: &NewSessionEvent, window, cx| match event {
                NewSessionEvent::Begin(begin) => {
                    this.close_composer(cx);
                    let begin = crate::session_new::Begin::clone(begin);
                    if let Some(chat) = begin.chat {
                        let (repo, drafts, place) = (begin.repo, begin.drafts, begin.place);
                        return this.new_agent(repo, chat, drafts, place, window, cx);
                    }
                    if !begin.drafts.is_empty() && begin.first.is_some() {
                        return this.new_terminal_files(begin, window, cx);
                    }
                    match begin.repo {
                        Some(entry) => this.new_terminal_at(
                            entry,
                            begin.place,
                            begin.start,
                            begin.first,
                            window,
                            cx,
                        ),
                        None => {
                            let host = this.host.clone();
                            this.new_bare_first(host, begin.start, begin.first, window, cx)
                        }
                    }
                }
                NewSessionEvent::PickRepo => this.pick_composer_repo(window, cx),
                NewSessionEvent::Cancel => {
                    this.close_composer(cx);
                    this.focus.focus(window, cx);
                }
            },
        ));
        composer.focus_handle(cx).focus(window, cx);
        self.composer = Some(composer);
        cx.notify();
    }

    fn close_composer(&mut self, cx: &mut Context<Self>) {
        if self.composer.take().is_some() {
            self._composer = None;
            cx.notify();
        }
    }

    /// 新建会话页上点了仓库：弹选仓库的框（可按工作区筛，第一行「不选仓库」）。
    fn pick_composer_repo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (app, host) = (self.app.clone(), self.host.clone());
        let picker = cx.new(|cx| QuickOpen::new(app, host, window, cx));
        cx.subscribe_in(&picker, window, |this, _, event: &Picked, window, cx| {
            window.close_dialog(cx);
            if let Some(composer) = &this.composer {
                composer.update(cx, |page, cx| page.set_repo(event.0.clone(), cx));
                composer.focus_handle(cx).focus(window, cx);
            }
        })
        .detach();
        cx.subscribe_in(&picker, window, |this, _, _: &PickDir, window, cx| {
            window.close_dialog(cx);
            this.pick_composer_dir(window, cx);
        })
        .detach();
        show_picker(picker, tr("选择仓库").into(), window, cx);
    }

    /// 选仓库的框里点了「其他目录…」：选这台主机上的一个目录（不必是仓库），会话开在里面。本机用
    /// 系统的选文件夹框，远程主机用目录浏览框。
    fn pick_composer_dir(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let host = self.host.clone();
        if host == fr_ui::machines::LOCAL {
            let picked = cx.prompt_for_paths(PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some(tr("选择").into()),
            });
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(paths))) = picked.await else {
                    return;
                };
                let Some(dir) = paths.into_iter().next() else {
                    return;
                };
                let dir = dir.to_string_lossy().into_owned();
                this.update_in(cx, |this, window, cx| {
                    this.set_composer_dir(None, dir, window, cx)
                })
                .ok();
            })
            .detach();
            return;
        }
        use fr_ui::browser::{BrowserEvent, RemoteBrowser};
        let title = tf!(
            "选择 {name} 上的目录",
            name = self.app.read(cx).machine_name(&host)
        );
        let app = self.app.clone();
        let server = host.clone();
        let browser =
            cx.new(|cx| RemoteBrowser::new_dir_picker(app, server, String::new(), window, cx));
        cx.subscribe_in(
            &browser,
            window,
            move |this, _, event: &BrowserEvent, window, cx| {
                if let BrowserEvent::Dir(dir) = event {
                    window.close_dialog(cx);
                    this.set_composer_dir(Some(host.clone()), dir.clone(), window, cx);
                }
            },
        )
        .detach();
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(title.clone())
                .w(px(680.))
                // 回车是「前往」输入的路径，不是关掉对话框
                .on_ok(|_, _, _| false)
                .child(browser.clone())
        });
    }

    /// 新建会话页的「仓库」换成一个目录。路径一律写成正斜杠、去掉末尾的斜杠：终端列表里按同样的
    /// 写法归到它（见 `term_board::owner`）。
    fn set_composer_dir(
        &mut self,
        server: Option<String>,
        dir: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Linux 路径里的反斜杠是名字里的字符，只换 Windows 路径的
        let mut path = fr_core::dir::forward_slashes(&dir);
        while path.len() > 1 && path.ends_with('/') && !path.ends_with(":/") {
            path.pop();
        }
        if let Some(composer) = &self.composer {
            composer.update(cx, |page, cx| page.set_repo(RepoEntry { server, path }, cx));
            composer.focus_handle(cx).focus(window, cx);
        }
    }

    /// [`Self::new_terminal_here`] 开在哪个仓库里（选中的仓库，没选是 None）：快捷键按它所在的主机
    /// 取预设。
    pub fn target_repo(&self) -> Option<RepoEntry> {
        self.repo.clone()
    }

    /// 在选中的仓库里新开一个终端，输入 `start`（Ctrl+Shift+`、给预设设的快捷键）。
    pub fn new_terminal_here(
        &mut self,
        start: Option<presets::Start>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.repo.clone() {
            Some(entry) => self.new_terminal_with(entry, start, window, cx),
            // 主机上还没有会话、没选仓库：打开新建会话页，带上所选的程序
            None => {
                self.compose(None, window, cx);
                if let Some(composer) = &self.composer {
                    composer.update(cx, |page, cx| page.pick_start(start.as_ref(), cx));
                }
            }
        }
    }

    /// 开（或者重新开）这个位置上的终端，显示它，焦点进去。
    fn open(&mut self, slot: TermSlot, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_split(cx);
        // 它那一层收着的话展开：新开的会话要在左栏里看得见
        self.unfold(&slot.entry, cx);
        self.repo = Some(slot.entry.clone());
        self.cursor = Cursor::Term;
        self.shown = Some(slot.clone());
        self.opening = Some(slot.clone());
        if self.visible {
            self.open_view(slot, window, cx);
        }
        self.leave_aside(cx);
        cx.notify();
    }

    /// 建一个正经接着的画面：kuaid 里没有这个名字的终端就开一个。
    fn open_view(&mut self, slot: TermSlot, window: &mut Window, cx: &mut Context<Self>) {
        let (entry, app, number) = (slot.entry.clone(), self.app.clone(), slot.number);
        // 新建、重启的：新开出来的 shell 里替用户输入预设的命令，起的名字带过去。接上已有的会话的
        // 照 kuaid 记着的预设（重启时再输入）
        let fresh = match self.fresh.iter().position(|(at, ..)| *at == slot) {
            Some(at) => Some(self.fresh.remove(at)),
            None => None,
        };
        let listed = match &fresh {
            Some(_) => None,
            None => self.find(&slot, cx).and_then(|row| row.start),
        };
        // 要开在仓库里的哪个目录（只在新开时有）
        let dir = match self.start_dirs.iter().position(|(at, _)| *at == slot) {
            Some(at) => self.start_dirs.remove(at).1,
            None => String::new(),
        };
        // 第一句话只在新开的那一次交给 kuaid（重连、重启时不再带）
        let first = match self.first_runs.iter().position(|(at, _)| *at == slot) {
            Some(at) => Some(self.first_runs.remove(at).1),
            None => None,
        };
        let first = std::cell::Cell::new(first);
        // 新建的工作树同样只在新开的那一次交给 kuaid
        let tree = match self.new_trees.iter().position(|(at, _)| *at == slot) {
            Some(at) => Some(self.new_trees.remove(at).1),
            None => None,
        };
        let tree = std::cell::Cell::new(tree);
        let archive = match self.continued.iter().position(|(at, _)| *at == slot) {
            Some(at) => Some(self.continued.remove(at).1),
            None => None,
        };
        let archive = std::cell::Cell::new(archive);
        let machine = fr_ui::machines::machine_of(&slot.entry).to_string();
        let view = cx.new(|cx| {
            let mut view = TerminalView::new(
                move |cx| {
                    let mut launch =
                        fr_term::terminal::terminal_launch(&entry, &app, number, &dir, cx)?;
                    // 退回到开在 Kuai 进程里的终端跟着画面走，这一页换一个终端它就结束了：不退
                    launch.fallback = None;
                    launch.first = first.take();
                    launch.archive = archive.take();
                    match tree.take() {
                        Some(Tree::New(new)) => launch.worktree = Some(new),
                        Some(Tree::Again(made)) => launch.made = Some(made),
                        None => {}
                    }
                    Ok(launch)
                },
                window,
                cx,
            );
            view.set_machine(machine);
            view.banner_outside();
            match fresh {
                Some((_, start, name)) => view.run_on_start(start, name),
                None => view.set_start(listed),
            }
            view
        });
        view.focus_handle(cx).focus(window, cx);
        let events = self.link_view(&view, &slot.entry, cx);
        let peek = Peek {
            slot,
            id: None,
            view,
            owned: true,
            _events: events,
        };
        self.set_peek(Some(peek), cx);
    }

    /// 结束、重启前先问一句：里面还在输出、或者除了 shell 还有程序在跑的（见 [`fr_term::term_end`]）。
    fn ask_first(
        &mut self,
        slot: &TermSlot,
        restart: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.find(slot, cx) else {
            return;
        };
        // 问的就是这个会话：问的这一会儿这个位置上换成了别的，不能做到别的身上
        let id = row.id.clone();
        let ending = fr_term::term_end::Ending {
            conn: self.board.read(cx).conn(&row.id.machine),
            repo: self.app.read(cx).repo_name(&row.entry),
            name: fr_term::term_look::term_name(&row, cx),
            row: Some(row),
            term: None,
            exited: false,
            restart,
        };
        let slot = slot.clone();
        fr_term::term_end::ask_first(
            self,
            ending,
            window,
            cx,
            move |this, window, cx| match restart {
                true => this.restart_now(&slot, &id, window, cx),
                false => this.end_now(&slot, &id, window, cx),
            },
        );
    }

    /// 结束一个终端。里面还在输出的先问。
    fn end(&mut self, slot: &TermSlot, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_first(slot, false, window, cx);
    }

    /// 结束一个终端里的程序，重新开一个，并显示它。里面还在输出的先问。
    fn restart(&mut self, slot: &TermSlot, window: &mut Window, cx: &mut Context<Self>) {
        // 对话会话没有终端可重启
        if self.find(slot, cx).is_some_and(|row| row.agent.is_some()) {
            return;
        }
        self.ask_first(slot, true, window, cx);
    }

    /// 请 kuaid 结束这个终端。列表里还有它的那一小会儿当它不在了。没连着那台电脑是 None。
    fn close(
        &mut self,
        row: &Row,
        archive: bool,
        cx: &mut Context<Self>,
    ) -> Option<terminal::Closing> {
        let conn = self.board.read(cx).conn(&row.id.machine)?;
        let name = if row.named { row.label.as_ref() } else { "" };
        let closing = match (archive, row.agent.is_some()) {
            // 对话会话：kuaid 留下它的记录，恢复时接着用
            (true, true) => {
                let call = conn.agent_close(&row.id.term, name);
                futures::FutureExt::boxed(async move { call.await.map(|_| ()) })
            }
            // 起过的名字一起存下；没起过的由 kuaid 记程序的标题
            (true, false) => {
                let call = conn.term_archive(&row.id.term, name);
                futures::FutureExt::boxed(async move { call.await.map(|_| ()) })
            }
            (false, _) => conn.term_close(&row.id.term),
        };
        self.ending.push(row.id.clone());
        Some(closing)
    }

    /// 确认以后这个位置上已经换成了别的终端（原来那个结束了，别处又开了一个）：不做，说一声。
    /// 返回换没换。
    fn changed(row: Option<&Row>, id: &TermId, window: &mut Window, cx: &mut App) -> bool {
        let changed = row.is_some_and(|row| row.id != *id);
        if changed {
            let text = tr("终端已变化，操作已取消。");
            window.push_notification(Notification::warning(text), cx);
        }
        changed
    }

    /// 结束、重启失败了：说一声。
    fn failed(restart: bool, err: &str, window: &mut Window, cx: &mut App) {
        let text = match restart {
            true => tf!("终端重启失败：{err}", err),
            false => tf!("结束终端失败：{err}", err),
        };
        window.push_notification(Notification::error(text).autohide(false), cx);
    }

    fn end_now(
        &mut self,
        slot: &TermSlot,
        id: &TermId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish_term(slot, id, false, window, cx);
    }

    /// 结束一个终端（`archive` 时先请 kuaid 存下，见 [`archive`]），显示的是它就换到旁边那个。
    fn finish_term(
        &mut self,
        slot: &TermSlot,
        id: &TermId,
        archive: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let hub = self.hub(cx);
        // 问的这一会儿它自己没了：不用再结束
        let Some(row) = row_in(&hub, slot).cloned() else {
            return;
        };
        if Self::changed(Some(&row), id, window, cx) {
            return;
        }
        // 显示的是它：换到同一个仓库里旁边那个（按左栏的顺序）
        let next = (self.shown.as_ref() == Some(slot)).then(|| {
            let (_, rows) = repo_in(&hub, &slot.entry)?;
            let pins = &self.app.read(cx).settings.term_hub;
            let (pinned, own) = ordered(rows, &pins.pinned_terms, &pins.order);
            let rows: Vec<Row> = pinned.into_iter().chain(own).collect();
            let at = rows.iter().position(|other| other.number == slot.number)?;
            let beside = rows
                .get(at + 1)
                .or(at.checked_sub(1).and_then(|at| rows.get(at)));
            beside.map(Row::slot)
        });
        let Some(closing) = self.close(&row, archive, cx) else {
            return Self::failed(false, tr("未连接"), window, cx);
        };
        if let Some(next) = next {
            self.shown = next;
        }
        if self.opening.as_ref() == Some(slot) {
            self.opening = None;
        }
        if self.peek.as_ref().is_some_and(|peek| peek.slot == *slot) {
            self.peek = None;
            self.focus.focus(window, cx);
        }
        if self.chat.as_ref().is_some_and(|chat| chat.slot == *slot) {
            self.chat = None;
            self.focus.focus(window, cx);
        }
        // 固定着的：不用等列表推过来再取消
        let pinned = self.pinned_term(slot, cx);
        if pinned {
            self.toggle_pin_term(slot, cx);
        }
        // 拖动排过它的位置：也马上去掉。下一个新开的终端会用回这个编号（见 `free_number`），不该
        // 排到它这里
        let ranked = self.forget_rank(slot, cx);
        // 没结束掉（连接断了）：不再藏着它，固定、位置也还回去，说一声。原来只记日志，终端在主机上
        // 接着跑，这一页却一直不列它
        // 为它新建的工作树：结束、归档以后看要不要问删不删（删了的「继续」时照分支建回来）
        let made = row.made.clone();
        let (id, slot) = (row.id, slot.clone());
        cx.spawn_in(window, async move |this, cx| {
            let err = match closing.await {
                Ok(()) => {
                    if let Some(made) = made {
                        this.update_in(cx, |this, window, cx| {
                            this.after_session(&id.machine, &id.term, made, window, cx)
                        })
                        .ok();
                    }
                    return;
                }
                Err(err) => err,
            };
            this.update_in(cx, |this, window, cx| {
                this.ending.retain(|other| *other != id);
                if pinned && !this.pinned_term(&slot, cx) {
                    this.toggle_pin_term(&slot, cx);
                }
                if let Some(at) = ranked {
                    this.app.update(cx, |app, cx| {
                        app.edit_term_hub(cx, |hub| {
                            if !hub.order.contains(&slot) {
                                hub.order.insert(at.min(hub.order.len()), slot.clone());
                            }
                        })
                    });
                }
                match archive {
                    true => {
                        let text = tf!("归档失败：{err}", err = format!("{err:#}"));
                        window.push_notification(Notification::error(text).autohide(false), cx);
                    }
                    false => Self::failed(false, &format!("{err:#}"), window, cx),
                }
                this.sync(window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        self.sync(window, cx);
        cx.notify();
    }

    fn restart_now(
        &mut self,
        slot: &TermSlot,
        id: &TermId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let row = self.find(slot, cx);
        if Self::changed(row.as_ref(), id, window, cx) {
            return;
        }
        // 从预设开的：重启以后新开的再输入一遍；起的名字跟到新开的上
        let fresh = row.as_ref().map(|row| {
            let name = match row.named {
                true => row.label.to_string(),
                false => String::new(),
            };
            (slot.clone(), row.start.clone(), name)
        });
        // 重开在原来的目录：为它新建的工作树接着用（删了的由 kuaid 照分支建回来），别的照 kuaid
        // 报的启动目录（仓库外已有的工作树给完整路径），不退回仓库根
        let place = row.as_ref().map(|row| match row.made.clone() {
            Some(made) => (made.path.clone(), Some(Tree::Again(made))),
            None => (archive::launch_dir(&slot.entry.path, &row.cwd), None),
        });
        // 问的这一会儿它自己没了（结束以后被清掉了）：不用关，直接在这个位置上开一个新的
        let closing = match &row {
            Some(row) => match self.close(row, false, cx) {
                Some(closing) => Some(closing),
                None => return Self::failed(true, tr("未连接"), window, cx),
            },
            None => None,
        };
        // 先不显示画面：原来那个正在结束，等它结束了再开，不然接上的还是它
        self.repo = Some(slot.entry.clone());
        self.shown = Some(slot.clone());
        self.opening = Some(slot.clone());
        self.peek = None;
        self.focus.focus(window, cx);
        let slot = slot.clone();
        let Some(closing) = closing else {
            self.reopen(slot, fresh, place, window, cx);
            return;
        };
        let id = id.clone();
        cx.spawn_in(window, async move |this, cx| {
            let closed = closing.await;
            this.update_in(cx, |this, window, cx| {
                // 等的这一会儿换到了别的会话上：重启照样做完（原来的已经结束了），开出来以后切回它
                let waiting = this.opening.as_ref() == Some(&slot);
                match closed {
                    Ok(()) if this.host != machine_of(&slot.entry) => {
                        this.host_moved(machine_of(&slot.entry), None, Vec::new(), window, cx);
                    }
                    Ok(()) => this.reopen(slot, fresh, place, window, cx),
                    // 没结束掉：它还在，不开新的（按名字开接上的还是它），说一声
                    Err(err) => {
                        this.ending.retain(|other| *other != id);
                        if waiting {
                            this.opening = None;
                        }
                        Self::failed(true, &format!("{err:#}"), window, cx);
                        this.sync(window, cx);
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// 重启：原来的结束以后，在同一个位置上开新的（`fresh`：再输入一遍的预设和名字，`place`：开在
    /// 哪个目录、哪个工作树），并显示它。
    fn reopen(
        &mut self,
        slot: TermSlot,
        fresh: Option<(TermSlot, Option<presets::Start>, String)>,
        place: Option<(String, Option<Tree>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.fresh.extend(fresh);
        if let Some((dir, tree)) = place {
            if !dir.is_empty() {
                self.start_dirs.push((slot.clone(), dir));
            }
            if let Some(tree) = tree {
                self.new_trees.push((slot.clone(), tree));
            }
        }
        self.open(slot, window, cx);
    }

    /// 给一个终端选图片、文件发进去，并显示它。
    fn attach(&mut self, slot: &TermSlot, window: &mut Window, cx: &mut Context<Self>) {
        self.select_term(slot.clone(), window, cx);
        // 并排着：发给右键点的那一格，不是单个画面
        if let Some(split) = &self.split {
            let cell = split.cells.iter().find(|cell| cell.slot == *slot);
            if let Some(peek) = cell.and_then(|cell| cell.peek.as_ref()) {
                peek.view.update(cx, |view, cx| view.pick_files(cx));
            }
            return;
        }
        // 对话会话：附到对话页的输入框里，和消息一起发
        if let Some(chat) = self.chat.as_ref().filter(|chat| chat.slot == *slot) {
            chat.view.update(cx, |chat, cx| chat.pick_files(cx));
            return;
        }
        if let Some(peek) = self.peek.as_ref().filter(|peek| peek.slot == *slot) {
            peek.view.update(cx, |view, cx| view.pick_files(cx));
        }
    }

    /// 正往终端里输入时，抢在终端前面看一眼按键：Ctrl+Shift+↑、↓ 沿着侧栏换到上一个、下一个
    /// 终端，接着输入，能跨仓库。收起的工作区、收起的仓库里的跳过（正显示着的那个仓库除外）。
    /// 并排时 Ctrl+Alt+方向键（输入时、在侧栏上都行）、Ctrl+Shift+↑↓（输入时）在几格之间换。
    fn on_key_first(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let mods = &event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        // 拖着终端排顺序时按 Esc：不排了（不交给终端里的程序）
        if key == "escape" && self.dragging.is_some() && cx.has_active_drag() {
            cx.stop_active_drag(window);
            self.dragging = None;
            self.aim = None;
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if let Some(split) = &self.split {
            let cells = mods.control && mods.alt && !mods.shift && !mods.platform;
            let hop = mods.control && mods.shift && !mods.alt && !mods.platform;
            let typing = self.typing(window, cx);
            if cells || (hop && typing && matches!(key, "up" | "down")) {
                let key = match key {
                    "down" => "right",
                    "up" => "left",
                    other => other,
                };
                if let Some(next) = term_split::step(key, split.focus, split.cells.len()) {
                    cx.stop_propagation();
                    match typing {
                        true => self.focus_cell(next, window, cx),
                        false => self.set_cell(next, cx),
                    }
                }
            }
            return;
        }
        let hop = mods.control && mods.shift && !mods.alt && !mods.platform;
        let down = match key {
            "down" => true,
            "up" => false,
            _ => return,
        };
        if !hop || !self.typing(window, cx) {
            return;
        }
        cx.stop_propagation();
        let side = self.side(&self.hub(cx), cx);
        // 收起的那一层只列着正在看的那条（`listed`），别的跳过
        let order: Vec<TermSlot> = side
            .repos()
            .flat_map(|repo| &repo.listed)
            .map(Row::slot)
            .collect();
        let at = self
            .shown
            .as_ref()
            .and_then(|slot| order.iter().position(|other| other == slot));
        let next = match (at, down) {
            (Some(at), true) => at + 1,
            (Some(at), false) => match at.checked_sub(1) {
                Some(next) => next,
                None => return,
            },
            (None, _) => 0,
        };
        if let Some(slot) = order.get(next) {
            self.select_term(slot.clone(), window, cx);
            self.type_in(window, cx);
        }
    }

    /// 侧栏上的键：↑↓ 选一行（并排时在几格之间换），Enter、→ 进到终端里输入，Ctrl+Enter 打开仓库
    /// （改了「打开所在仓库」的键以后也认），空格勾上、去掉并排查看。
    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // 焦点在右边的终端里时，它没要的键也不拿来换行、前往
        if !self.focus.is_focused(window) {
            return;
        }
        let mods = &event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        if let Some(split) = &self.split {
            match key {
                "down" | "up" => {
                    let step = if key == "down" { "right" } else { "left" };
                    if let Some(next) = term_split::step(step, split.focus, split.cells.len()) {
                        self.set_cell(next, cx);
                    }
                }
                "right" | "enter" if !mods.control => self.type_in(window, cx),
                "enter" => self.go(cx),
                "space" => {
                    let at = split.focus;
                    self.remove_cell(at, window, cx);
                }
                _ => return,
            }
            cx.stop_propagation();
            return;
        }
        let side = self.side(&self.hub(cx), cx);
        let picks = Self::picks(&side, &self.archive_folds);
        let on = self.highlight(&side);
        let at = on
            .as_ref()
            .and_then(|on| picks.iter().position(|pick| pick == on));
        let step = |next: usize| picks.get(next).cloned();
        // 「已归档 N」那一行：Enter、空格展开收起，→ 展开，← 收起；归档那一行上 Enter、→ 不进终端
        match (&on, key) {
            (Some(Pick::Fold(fold)), "enter" | "space") => {
                self.toggle_fold(&fold.clone(), cx);
                cx.stop_propagation();
                return;
            }
            (Some(Pick::Fold(fold)), "right" | "left") => {
                let open = self.archive_folds.contains(fold);
                if open != (key == "right") {
                    self.toggle_fold(&fold.clone(), cx);
                }
                cx.stop_propagation();
                return;
            }
            (Some(Pick::Archived(..)), "enter" | "right" | "space") => {
                cx.stop_propagation();
                return;
            }
            _ => {}
        }
        match key {
            "down" => {
                let next = at.map_or(0, |at| (at + 1).min(picks.len().saturating_sub(1)));
                if let Some(pick) = step(next) {
                    self.pick(pick, &side, window, cx);
                }
            }
            "up" => {
                if let Some(pick) = step(at.map_or(0, |at| at.saturating_sub(1))) {
                    self.pick(pick, &side, window, cx);
                }
            }
            "right" => self.type_in(window, cx),
            "enter" if mods.control => self.go(cx),
            "enter" => self.type_in(window, cx),
            "space" => match on {
                Some(Pick::Term(slot) | Pick::Pinned(slot)) => self.toggle_pick(&slot, window, cx),
                _ => return,
            },
            _ => return,
        }
        cx.stop_propagation();
    }

    /// F6、Shift+F6：焦点在侧栏和终端（并排时是焦点格）之间换。
    fn switch_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.typing(window, cx) {
            self.focus.focus(window, cx);
        } else {
            self.type_in(window, cx);
        }
        cx.notify();
    }

    /// F2：给侧栏上选着的终端（并排时是焦点格里的）改名。
    fn rename_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.renaming.is_some() {
            return;
        }
        let slot = match &self.split {
            Some(split) => split.cells.get(split.focus).map(|cell| cell.slot.clone()),
            None => self.shown.clone(),
        };
        if let Some(slot) = slot {
            self.start_rename(&slot, window, cx);
        }
    }

    // ---------- 改名 ----------

    /// 开始给一个终端改名：侧栏里它那一行的名字换成输入框（收着的仓库、工作区展开，筛掉了的换回
    /// 「全部」）。
    pub(crate) fn start_rename(
        &mut self,
        slot: &TermSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.find(slot, cx) else {
            return;
        };
        self.unfold(&slot.entry, cx);
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("留空使用默认名称")));
        input.update(cx, |state, cx| {
            state.set_value(row.label.to_string(), window, cx);
            state.select_all(window, cx);
        });
        let events =
            cx.subscribe_in(
                &input,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.finish_rename(true, true, window, cx),
                    InputEvent::Blur => this.finish_rename(true, false, window, cx),
                    _ => {}
                },
            );
        input.update(cx, |state, cx| state.focus(window, cx));
        self.renaming = Some(Renaming {
            slot: slot.clone(),
            id: row.id,
            input,
            _events: events,
        });
        cx.notify();
    }

    /// 改完了：`keep` 是确认（Enter、点别处），不然是取消（Esc）；`refocus` 时焦点回到侧栏上（点别处
    /// 确认的不抢焦点）。和默认的名字一样（没改）不算起了名字：程序自己设的标题还会变。
    fn finish_rename(
        &mut self,
        keep: bool,
        refocus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(renaming) = self.renaming.take() else {
            return;
        };
        if keep {
            let name = renaming.input.read(cx).value().to_string();
            let row = self.board.read(cx).row(&renaming.id);
            let unchanged = row
                .as_ref()
                .is_some_and(|row| !row.named && row.label.as_ref() == name.trim());
            if !unchanged {
                self.board.update(cx, |board, cx| {
                    board.rename(&renaming.id, &name, window, cx)
                });
            }
        }
        if refocus {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    fn cancel_rename(&mut self, cx: &mut Context<Self>) {
        if self.renaming.take().is_some() {
            cx.notify();
        }
    }

    /// 侧栏一行里的改名输入框（正在改这个终端的名字时）。
    fn rename_box(&self, slot: &TermSlot, cx: &mut Context<Self>) -> Option<AnyElement> {
        let renaming = self.renaming.as_ref().filter(|r| r.slot == *slot)?;
        Some(
            div()
                .id("hub-rename")
                .flex_1()
                .min_w_0()
                .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.finish_rename(false, true, window, cx);
                    }
                }))
                // 点输入框不当作点了这一行
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(Input::new(&renaming.input).small())
                .into_any_element(),
        )
    }

    // ---------- 对话会话（见 `chat/`） ----------

    /// 右边要显示对话会话 `row`：对话页已经接着它就留着，不然建一个。
    fn ensure_chat(
        &mut self,
        row: &Row,
        conn: Arc<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(chat) = &mut self.chat
            && chat.id == row.id
        {
            chat.slot = row.slot();
            if std::mem::take(&mut self.chat_focus) {
                chat.view.focus_handle(cx).focus(window, cx);
            }
            return;
        }
        let focus = std::mem::take(&mut self.chat_focus);
        self.make_chat(
            row.slot(),
            row.id.clone(),
            row.entry.clone(),
            conn,
            focus,
            window,
            cx,
        );
    }

    /// 建对话页（`focus`：建好以后光标进它的输入框）。点了回复里仓库中的文件：到文件页打开。
    #[allow(clippy::too_many_arguments)]
    fn make_chat(
        &mut self,
        slot: TermSlot,
        id: TermId,
        entry: RepoEntry,
        conn: Arc<Connection>,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.new(|cx| ChatView::new(conn, id.clone(), entry.clone(), false, window, cx));
        let from = id.clone();
        let events = cx.subscribe_in(
            &view,
            window,
            move |this, _, event: &ChatEvent, window, cx| match event {
                ChatEvent::OpenFile { path, at, dir } => cx.emit(Go::File {
                    entry: entry.clone(),
                    path: path.clone(),
                    at: *at,
                    dir: *dir,
                }),
                ChatEvent::HandOff { preset } => {
                    this.hand_off(from.clone(), entry.clone(), preset.clone(), window, cx)
                }
            },
        );
        if focus {
            view.focus_handle(cx).focus(window, cx);
        }
        self.chat = Some(AgentChat {
            slot,
            id,
            view,
            _events: events,
        });
    }

    /// 转交（[`fr_chat::chat::handoff`]）：在 `entry` 里用预设 `preset` 开新的对话会话，带上 `from` 的
    /// 对话（kuaid 结束 `from` 的程序）。开好了显示新会话。
    fn hand_off(
        &mut self,
        from: TermId,
        entry: RepoEntry,
        preset: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(conn) = self.board.read(cx).conn(&from.machine) else {
            let host = self.app.read(cx).machine_name(&from.machine);
            let text = tf!("{host} 未连接。", host);
            window.push_notification(Notification::warning(text), cx);
            return;
        };
        let Some(preset) = presets::all(&from.machine, cx)
            .into_iter()
            .find(|p| p.id == preset)
        else {
            return;
        };
        let Some(agent) = fr_core::task::ArgStyle::detect(&preset.command)
            .and_then(fr_core::agent::Agent::of_style)
        else {
            return;
        };
        // 模型、思考深度、速度档照新建会话页给这个预设记下的
        let form = self.app.read(cx).host_view(&self.host).form;
        let (model, effort) = form
            .chat_models
            .get(&preset.id)
            .cloned()
            .unwrap_or_default();
        let tier = form.chat_tiers.get(&preset.id).cloned().unwrap_or_default();
        log::info!("会话页：转交 {} 给预设 {}", from.term, preset.id);
        let machine = from.machine.clone();
        cx.spawn_in(window, async move |this, cx| {
            let opened: Result<(u32, String), String> = async {
                let number = archive::free_slot(&this, &conn, &entry, cx).await?;
                let open = fr_core::agent::Open {
                    agent,
                    command: fr_chat::chat::picker::chat_command(&preset.command),
                    key: terminal::session_key(&entry.path, number),
                    cwd: entry.path.clone(),
                    model,
                    effort,
                    tier,
                    from: from.term.clone(),
                    no_resume: !fr_chat::chat::auto_resume(),
                    ..Default::default()
                };
                let opened = conn
                    .agent_open(&open)
                    .await
                    .map_err(|err| format!("{err:#}"))?;
                Ok((number, opened.id))
            }
            .await;
            this.update_in(cx, |this, window, cx| match opened {
                Ok((number, term)) => {
                    let slot = TermSlot { entry, number };
                    let id = TermId { machine, term };
                    this.show_agent(slot, id, conn, window, cx);
                }
                Err(err) => {
                    let text = tf!("转交失败：{err}", err);
                    window.push_notification(Notification::error(text).autohide(false), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// 顶栏的「转交」：显示着的是对话会话、主机认得转交时才有。
    fn handoff_button(&self, row: &Row, cx: &mut Context<Self>) -> Option<AnyElement> {
        row.agent.as_ref()?;
        let conn = self.board.read(cx).conn(&row.id.machine)?;
        if !conn.can(fr_core::protocol::CAP_HANDOFF) || !row.online {
            return None;
        }
        let choices = fr_chat::chat::handoff::choices(&row.id.machine, cx);
        let view = cx.entity().downgrade();
        let (from, entry) = (row.id.clone(), row.entry.clone());
        let pick: fr_chat::chat::handoff::Pick = Rc::new(move |preset, window, cx| {
            let (from, entry) = (from.clone(), entry.clone());
            view.update(cx, |this, cx| {
                this.hand_off(from, entry, preset, window, cx)
            })
            .ok();
        });
        Some(
            Button::new("hub-handoff")
                .ghost()
                .small()
                .icon(ui::icon(IconName::ArrowLeftRight))
                .label(tr("转交"))
                .dropdown_caret(true)
                .dropdown_menu(move |menu, _, cx| {
                    fr_chat::chat::handoff::menu(menu, &choices, pick.clone(), cx)
                })
                .into_any_element(),
        )
    }

    /// 新开的对话会话（`chat.open` 回来了）：显示它，光标进输入框。
    fn show_agent(
        &mut self,
        slot: TermSlot,
        id: TermId,
        conn: Arc<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.leave_split(cx);
        self.unfold(&slot.entry, cx);
        self.repo = Some(slot.entry.clone());
        self.cursor = Cursor::Term;
        self.shown = Some(slot.clone());
        self.opening = Some(slot.clone());
        self.set_peek(None, cx);
        let entry = slot.entry.clone();
        self.make_chat(slot, id, entry, conn, true, window, cx);
        self.leave_aside(cx);
        cx.notify();
    }

    /// 新建会话页选了对话：在仓库里（不选仓库的开在主机的临时目录里）开一个对话会话，写的第一句话
    /// 和附的图片、文件一起交给程序。
    fn new_agent(
        &mut self,
        repo: Option<RepoEntry>,
        begin: crate::session_new::ChatBegin,
        drafts: Vec<fr_chat::chat::attach::Draft>,
        place: crate::session_new::Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host = match &repo {
            Some(entry) => machine_of(entry).to_string(),
            None => self.host.clone(),
        };
        let connecting = self.app.update(cx, |app, cx| match host.as_str() {
            fr_ui::machines::LOCAL => Some(app.connect_local(cx)),
            host if app.knows_server(host) => Some(app.connect(host, cx)),
            _ => None,
        });
        let Some(connecting) = connecting else {
            let err = tr("未找到主机设置").to_string();
            return self.agent_failed(repo, begin.text, drafts, err, window, cx);
        };
        cx.spawn_in(window, async move |this, cx| {
            let opened: Result<(TermSlot, TermId, Arc<Connection>), String> = async {
                let conn = connecting.await.map_err(|err| err.to_string())?;
                // 不选仓库：请主机建一个临时目录（目录照主机报的写，见 `new_bare_first`）
                let entry = match repo.clone() {
                    Some(entry) => entry,
                    None => {
                        let ask = fr_core::tasks::SessionDirAsk {
                            command: begin.command.clone(),
                        };
                        let dir = conn
                            .session_dir(&ask)
                            .await
                            .map_err(|err| format!("{err:#}"))?;
                        RepoEntry {
                            server: (host != fr_ui::machines::LOCAL).then(|| host.clone()),
                            path: fr_core::dir::forward_slashes(&dir.path),
                        }
                    }
                };
                let number = archive::free_slot(&this, &conn, &entry, cx).await?;
                // 图片转好格式；别的文件给路径，主机上的先传上去
                let local = entry.server.is_none();
                let items = fr_chat::chat::attach::attachments(&drafts);
                let prepared = cx
                    .background_spawn(async move { fr_chat::chat::attach::prepare(items, local) })
                    .await?;
                let mut paths = prepared.paths;
                if !prepared.uploads.is_empty() {
                    let uploaded = fr_chat::chat::attach::upload(conn.clone(), prepared.uploads);
                    paths.extend(uploaded.await?);
                }
                use crate::session_new::Place;
                let (cwd, worktree) = match place {
                    Place::Here => (entry.path.clone(), None),
                    Place::New(tree) => (entry.path.clone(), Some(tree)),
                    Place::Tree(path) => (path, None),
                };
                let open = fr_core::agent::Open {
                    agent: begin.agent,
                    command: begin.command.clone(),
                    key: terminal::session_key(&entry.path, number),
                    cwd,
                    worktree,
                    model: begin.model.clone(),
                    effort: begin.effort.clone(),
                    tier: begin.tier.clone(),
                    text: fr_chat::chat::attach::with_paths(&begin.text, &paths),
                    images: prepared.images,
                    no_resume: !fr_chat::chat::auto_resume(),
                    ..Default::default()
                };
                let opened = conn
                    .agent_open(&open)
                    .await
                    .map_err(|err| format!("{err:#}"))?;
                let id = TermId {
                    machine: machine_of(&entry).to_string(),
                    term: opened.id,
                };
                Ok((TermSlot { entry, number }, id, conn))
            }
            .await;
            this.update_in(cx, |this, window, cx| match opened {
                // 窗口已换到别的主机：会话开在原主机上，留在那台的会话列表里，不在这一页显示
                Ok((_, id, _)) if this.host != id.machine => {
                    log::info!("会话页：开了对话会话 {}，窗口已换主机", id.term);
                }
                Ok((slot, id, conn)) => {
                    log::info!("会话页：开了对话会话 {}", id.term);
                    this.show_agent(slot, id, conn, window, cx);
                }
                Err(err) => this.agent_failed(repo, begin.text, drafts, err, window, cx),
            })
            .ok();
        })
        .detach();
    }

    /// 对话会话没开成：说一声，新建会话页带着写好的话和附件重开。
    fn agent_failed(
        &mut self,
        repo: Option<RepoEntry>,
        text: String,
        drafts: Vec<fr_chat::chat::attach::Draft>,
        err: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        log::info!("会话页：对话会话没开成：{err}");
        let note = tf!("会话启动失败：{err}", err);
        window.push_notification(Notification::error(note).autohide(false), cx);
        self.restore_composer(repo, text, drafts, window, cx);
    }

    // ---------- 并排查看 ----------

    /// 这个终端勾上了要并排查看，或者正在并排里。
    fn picked(&self, slot: &TermSlot) -> bool {
        match &self.split {
            Some(split) => split.cells.iter().any(|cell| cell.slot == *slot),
            None => self.picks.contains(slot),
        }
    }

    /// 勾上、去掉一个要并排查看的终端（侧栏行前的勾、空格、右键菜单）。并排着时是加一格、移出一格。
    pub(crate) fn toggle_pick(
        &mut self,
        slot: &TermSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.find(slot, cx).is_some_and(|row| row.agent.is_some()) {
            return;
        }
        if let Some(split) = &mut self.split {
            match split.cells.iter().position(|cell| cell.slot == *slot) {
                Some(at) => {
                    self.remove_cell(at, window, cx);
                    return;
                }
                None if split.cells.len() >= term_split::MAX_CELLS => {
                    Self::too_many(window, cx);
                    return;
                }
                None => {
                    split.cells.push(Cell {
                        slot: slot.clone(),
                        peek: None,
                    });
                    split.zoom = None;
                }
            }
            self.sync(window, cx);
            cx.notify();
            return;
        }
        match self.picks.iter().position(|other| other == slot) {
            Some(at) => {
                self.picks.remove(at);
            }
            None if self.picks.len() >= term_split::MAX_CELLS => {
                Self::too_many(window, cx);
                return;
            }
            None => self.picks.push(slot.clone()),
        }
        cx.notify();
    }

    fn too_many(window: &mut Window, cx: &mut App) {
        let text = tf!(
            "最多并排查看 {n} 个终端",
            n = term_split::MAX_CELLS.to_string()
        );
        window.push_notification(Notification::info(text), cx);
    }

    /// 右键菜单里并排查看的那一项怎么写（见 [`split_item`]）。
    fn split_entry(&self, slot: &TermSlot, cx: &App) -> SplitEntry {
        if self.find(slot, cx).is_some_and(|row| row.agent.is_some()) {
            return SplitEntry::Nothing;
        }
        if self.split.is_some() {
            return match self.picked(slot) {
                true => SplitEntry::Remove,
                false => SplitEntry::Add,
            };
        }
        let hub = self.hub(cx);
        let base = self
            .shown
            .as_ref()
            .filter(|shown| *shown != slot)
            .and_then(|shown| row_in(&hub, shown))
            .filter(|row| row.agent.is_none());
        match base {
            Some(row) => SplitEntry::With {
                base: row.slot(),
                name: term_split::menu_name(&fr_term::term_look::term_name(row, cx)),
            },
            None if self.split_choices(&hub, Some(slot), cx).is_empty() => SplitEntry::Nothing,
            None => SplitEntry::Choose,
        }
    }

    /// 能拿来并排的终端，按仓库分组，现在看着的那个仓库排在前面；仓库里和左栏一个顺序（见
    /// [`ordered`]）。`base`：要和它并排的那个（不列它），没有时是显示着的那个。并排着时列的是还没在
    /// 并排里的。
    fn split_choices(&self, hub: &[RepoGroup], base: Option<&TermSlot>, cx: &App) -> Vec<Repo> {
        let taken: Vec<&TermSlot> = match &self.split {
            Some(split) => split.cells.iter().map(|cell| &cell.slot).collect(),
            None => base.or(self.shown.as_ref()).into_iter().collect(),
        };
        let pins = &self.app.read(cx).settings.term_hub;
        // 一个仓库在几个工作区里时列了几遍：只要第一遍
        let mut seen: Vec<TermSlot> = Vec::new();
        let mut groups: Vec<Repo> = Vec::new();
        for (entry, rows) in hub.iter().flat_map(|group| &group.repos) {
            let (pinned, own) = ordered(rows, &pins.pinned_terms, &pins.order);
            let rows: Vec<Row> = pinned
                .into_iter()
                .chain(own)
                .filter(|row| {
                    let slot = row.slot();
                    row.agent.is_none() && !taken.contains(&&slot) && !seen.contains(&slot)
                })
                .collect();
            seen.extend(rows.iter().map(Row::slot));
            if !rows.is_empty() {
                groups.push((entry.clone(), rows));
            }
        }
        if let Some(here) = &self.repo {
            groups.sort_by_key(|(entry, _)| entry != here);
        }
        groups
    }

    /// 还有没有能拿来并排的终端：没在并排里的（没并排时是显示着的那个以外的）。工具栏的「并排」、
    /// 并排时的「添加」点不点得了看它。
    fn has_split_choice(&self, hub: &[RepoGroup]) -> bool {
        let is = |row: &Row, slot: &TermSlot| row.number == slot.number && row.entry == slot.entry;
        rows_in(hub)
            .filter(|row| row.agent.is_none())
            .any(|row| match &self.split {
                Some(split) => !split.cells.iter().any(|cell| is(row, &cell.slot)),
                None => !self.shown.as_ref().is_some_and(|shown| is(row, shown)),
            })
    }

    /// 把 `slot` 和 `base` 并排查看（`base` 没有时是显示着的那个）：右键「与「…」并排」、工具栏的
    /// 「并排」里挑的。并排着时是加一格（用不到 `base`）。新加的那一格拿到输入焦点。
    fn split_pair(
        &mut self,
        base: Option<&TermSlot>,
        slot: &TermSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(split) = &mut self.split {
            let at = match split.cells.iter().position(|cell| cell.slot == *slot) {
                Some(at) => at,
                None if split.cells.len() >= term_split::MAX_CELLS => {
                    Self::too_many(window, cx);
                    return;
                }
                None => {
                    split.cells.push(Cell {
                        slot: slot.clone(),
                        peek: None,
                    });
                    split.cells.len() - 1
                }
            };
            split.zoom = None;
            split.focus = at;
            self.repo = Some(slot.entry.clone());
            self.sync(window, cx);
            self.type_in(window, cx);
            cx.notify();
            return;
        }
        let base = base
            .or(self.shown.as_ref())
            .filter(|base| *base != slot)
            .cloned();
        match base {
            Some(base) => {
                self.picks = vec![base, slot.clone()];
                self.start_split_at(1, window, cx);
            }
            // 没有能和它并排的：照常显示它
            None => {
                self.select_term(slot.clone(), window, cx);
                self.type_in(window, cx);
            }
        }
    }

    /// 并排查看勾上的那几个（2～4 个），焦点进第一格。
    fn start_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        log::info!("点了并排查看：已选 {} 个", self.picks.len());
        self.start_split_at(0, window, cx);
    }

    /// 并排查看勾上的那几个，焦点进第 `focus` 格。
    fn start_split_at(&mut self, focus: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.picks.len() < term_split::MIN_CELLS {
            return;
        }
        let picks = std::mem::take(&mut self.picks);
        let focus = focus.min(picks.len() - 1);
        self.cancel_rename(cx);
        // 单个看着的画面放掉（忙着的停着，见 `set_peek`）
        self.set_peek(None, cx);
        self.repo = picks.get(focus).map(|slot| slot.entry.clone());
        self.split = Some(Split {
            cells: picks
                .into_iter()
                .map(|slot| Cell { slot, peek: None })
                .collect(),
            focus,
            zoom: None,
        });
        self.sync(window, cx);
        self.type_in(window, cx);
        cx.notify();
    }

    /// 换下来的画面还在忙（正在往里传文件）就停着，忙完再放。
    fn park(&mut self, peek: Option<Peek>, cx: &mut Context<Self>) {
        if let Some(peek) = peek
            && peek.view.read(cx).busy()
        {
            self.parked.push(peek);
            self.watch_parked(cx);
        }
    }

    /// 退出并排：回到单个，显示焦点格里的那个（接着用它的画面），焦点进去。
    fn exit_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(split) = self.split.take() else {
            return;
        };
        let mut keep = None;
        let mut focused = None;
        for (at, cell) in split.cells.into_iter().enumerate() {
            if at == split.focus {
                focused = Some(cell.slot);
                keep = cell.peek;
            } else {
                self.park(cell.peek, cx);
            }
        }
        if let Some(slot) = focused {
            self.repo = Some(slot.entry.clone());
            self.cursor = Cursor::Term;
            self.shown = Some(slot);
        }
        self.peek = keep;
        self.sync(window, cx);
        self.type_in(window, cx);
        cx.notify();
    }

    /// 不再并排（新开终端、别处要看别的终端）：几格的画面放掉，勾上的也不要了。
    fn leave_split(&mut self, cx: &mut Context<Self>) {
        self.picks.clear();
        let Some(split) = self.split.take() else {
            return;
        };
        for cell in split.cells {
            self.park(cell.peek, cx);
        }
        cx.notify();
    }

    /// 把一格移出并排；只剩一格时回到单个。
    fn remove_cell(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(split) = &mut self.split else {
            return;
        };
        if at >= split.cells.len() {
            return;
        }
        let cell = split.cells.remove(at);
        split.zoom = None;
        if split.focus > at || split.focus >= split.cells.len() {
            split.focus = split.focus.saturating_sub(1);
        }
        let few = split.cells.len() < term_split::MIN_CELLS;
        self.park(cell.peek, cx);
        if few {
            self.exit_split(window, cx);
            return;
        }
        self.sync(window, cx);
        cx.notify();
    }

    /// 焦点格换成第 `at` 格（侧栏上 ↑↓），焦点不动。
    fn set_cell(&mut self, at: usize, cx: &mut Context<Self>) {
        if let Some(split) = &mut self.split
            && at < split.cells.len()
        {
            split.focus_on(at);
            self.repo = Some(split.cells[at].slot.entry.clone());
            cx.notify();
        }
    }

    /// 焦点格换成第 `at` 格，焦点进去（点格子、Ctrl+Alt+方向键）。
    fn focus_cell(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.set_cell(at, cx);
        self.type_in(window, cx);
    }

    /// 放大第 `at` 格；已经放大着的还原。
    fn zoom_cell(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(split) = &mut self.split {
            split.zoom = match split.zoom {
                Some(zoomed) if zoomed == at => None,
                _ => Some(at),
            };
        }
        self.focus_cell(at, window, cx);
    }

    /// 让并排的几格跟上：终端没了的移出（剩一格时回到单个），没接上的接上，换了连接、被别处重启的
    /// 重新接。和单个的一样是「只看」，往里输入时大小改成格子放得下的。
    fn sync_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hub = self.hub(cx);
        let typing = self.typing(window, cx);
        let Some(split) = self.split.as_mut() else {
            return;
        };
        let before = split.cells.len();
        split
            .cells
            .retain(|cell| row_in(&hub, &cell.slot).is_some());
        if split.cells.len() != before {
            split.zoom = None;
            split.focus = split.focus.min(split.cells.len().saturating_sub(1));
        }
        if split.cells.len() < term_split::MIN_CELLS {
            self.exit_split(window, cx);
            return;
        }
        let mut stale: Vec<(usize, Row, std::sync::Arc<fr_channel::Connection>)> = Vec::new();
        let board = self.board.read(cx);
        for (at, cell) in split.cells.iter_mut().enumerate() {
            let Some(row) = row_in(&hub, &cell.slot) else {
                continue;
            };
            let Some(conn) = board.conn(&row.id.machine) else {
                cell.peek = None;
                continue;
            };
            let current = cell.peek.as_ref().is_some_and(|peek| {
                peek.id.as_ref() == Some(&row.id)
                    && peek
                        .view
                        .read(cx)
                        .conn()
                        .is_none_or(|old| std::sync::Arc::ptr_eq(&old, &conn))
            });
            if !current {
                stale.push((at, row.clone(), conn));
            }
        }
        for (at, row, conn) in stale {
            let view =
                cx.new(|cx| TerminalView::watch(&conn, &row.id, row.cols, row.rows, window, cx));
            let events = self.link_view(&view, &row.entry, cx);
            let old = self
                .split
                .as_mut()
                .and_then(|split| split.cells.get_mut(at))
                .and_then(|cell| {
                    let peek = Peek {
                        slot: cell.slot.clone(),
                        id: Some(row.id.clone()),
                        view,
                        owned: false,
                        _events: events,
                    };
                    cell.peek.replace(peek)
                });
            self.park(old, cx);
        }
        if typing {
            self.type_in(window, cx);
        }
    }

    /// 并排时的右边：上面一条（并排查看、几个、怎么输入、退出并排），中间是格子，底下一条提示。
    fn render_split(
        &self,
        hub: &[RepoGroup],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(split) = &self.split else {
            return div().into_any_element();
        };
        let theme = cx.theme();
        let (bg, muted, chip_bg, primary) = (
            theme.background,
            theme.muted_foreground,
            theme.secondary,
            theme.primary,
        );
        let typing = self.typing(window, cx);
        let (full, more) = (
            split.cells.len() >= term_split::MAX_CELLS,
            self.has_split_choice(hub),
        );
        let this = cx.entity().downgrade();
        let handler =
            |run: fn(&mut TermOverview, usize, &mut Window, &mut Context<TermOverview>),
             at: usize|
             -> Handler {
                let this = this.clone();
                Rc::new(move |window, cx| {
                    this.update(cx, |view, cx| run(view, at, window, cx)).ok();
                })
            };
        let indices: Vec<usize> = match split.zoom {
            Some(at) if at < split.cells.len() => vec![at],
            _ => (0..split.cells.len()).collect(),
        };
        let app = self.app.read(cx);
        let cells: Vec<AnyElement> = indices
            .iter()
            .map(|&at| {
                let cell = &split.cells[at];
                let row = row_in(hub, &cell.slot);
                let head = match row {
                    Some(row) => term_split::Head {
                        name: fr_term::term_look::term_name(row, cx),
                        place: Self::cell_place(app, row),
                        state: fr_term::term_look::state_text(row),
                        state_color: fr_term::term_look::state_color(row, cx),
                        dot: Self::dot_color(row, cx),
                        focused: at == split.focus,
                        zoomed: split.zoom == Some(at),
                    },
                    None => term_split::Head {
                        name: tr("终端").into(),
                        place: SharedString::default(),
                        state: SharedString::default(),
                        state_color: muted,
                        dot: muted,
                        focused: at == split.focus,
                        zoomed: split.zoom == Some(at),
                    },
                };
                let body = match (&cell.peek, row) {
                    (Some(peek), _) => div()
                        .size_full()
                        .child(peek.view.clone())
                        .into_any_element(),
                    (None, Some(row)) if !row.online => term_split::placeholder(
                        tf!(
                            "{host} 未连接，终端状态未知。终端仍在主机上运行。",
                            host = app.machine_name(&row.id.machine)
                        )
                        .into(),
                        cx,
                    ),
                    _ => term_split::placeholder(tr("正在连接…").into(), cx),
                };
                term_split::cell(
                    ("hub-cell", at),
                    head,
                    body,
                    handler(Self::focus_cell, at),
                    handler(Self::zoom_cell, at),
                    handler(Self::remove_cell, at),
                    cx,
                )
                .into_any_element()
            })
            .collect();
        let target = split
            .cells
            .get(split.focus)
            .and_then(|cell| row_in(hub, &cell.slot))
            .map(|row| fr_term::term_look::term_name(row, cx));
        // 最小的那格大概多大：右边的宽高按格数分（放大着的是整块）
        let viewport = window.viewport_size();
        let side = self.side_width(f32::from(viewport.width), cx);
        let (w, h) = (
            f32::from(viewport.width) - side - 12.,
            f32::from(viewport.height) - HEAD_HEIGHT - 26. - 12. - 40.,
        );
        let size = match (indices.len(), split.cells.len()) {
            (1, _) | (_, 0..=1) => (w, h),
            (_, 2) => (w / 2., h),
            _ => (w / 2., h / 2.),
        };
        let focus_key = fr_ui::keymap::label("hub.focus", cx).unwrap_or_else(|| "F6".into());
        let hint: SharedString = match typing {
            true => tf!("输入中 · {key} 回到侧栏", key = focus_key).into(),
            false => tf!("按 {key} 或点击格子输入", key = focus_key).into(),
        };
        // 和会话的顶栏一样（第五版 `.mh`）：不画底下的线
        let bar = h_flex()
            .h(px(HEAD_HEIGHT))
            .flex_none()
            .pl(px(20.))
            .pr(px(12.))
            .gap(px(8.))
            .child(ui::icon(IconName::Columns2).text_color(muted))
            .child(
                div()
                    .flex_none()
                    .text_size(ui::text_px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("并排查看")),
            )
            .child(
                div()
                    .flex_none()
                    .h(px(18.))
                    .px(px(7.))
                    .rounded_full()
                    .bg(chip_bg)
                    .text_size(px(11.))
                    .line_height(px(18.))
                    .text_color(muted)
                    .child(tf!("{n} 个", n = split.cells.len().to_string())),
            )
            .child(div().flex_1().min_w(px(4.)))
            .child(
                ui::clipped("hub-split-hint", hint)
                    .flex_shrink(100.)
                    .mr(px(6.))
                    .text_xs()
                    .text_color(if typing { primary } else { muted }),
            )
            .child(
                term_split::add_button("hub-split-add", full, more)
                    .dropdown_menu(split_menu(this.clone(), None)),
            )
            .child(
                Button::new("hub-split-exit")
                    .small()
                    .flex_none()
                    .icon(ui::icon(IconName::Square))
                    .label(tr("退出并排"))
                    .tooltip(tr("仅显示焦点终端"))
                    .on_click(cx.listener(|this, _, window, cx| this.exit_split(window, cx))),
            );
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(bg)
            .child(bar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .p(px(6.))
                    .flex()
                    .child(term_split::grid(cells).size_full()),
            )
            .child(term_split::foot(target, Some(size), cx))
            .into_any_element()
    }

    /// 格头上写的位置：仓库，主机上的带主机名。
    fn cell_place(app: &AppState, row: &Row) -> SharedString {
        let repo = app.repo_name(&row.entry);
        match row.entry.server.is_some() {
            true => format!("{repo} · {}", Self::place(app, &row.entry)).into(),
            false => repo,
        }
    }

    /// 侧栏一行前面的勾：勾上要并排查看的（并排着时是在不在并排里）。平时鼠标移到这一行上才出现，
    /// 勾了一个以后都出现。
    fn pick_box(&self, index: usize, slot: &TermSlot, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let (primary, muted, bg) = (theme.primary, theme.muted_foreground, theme.background);
        let checked = self.picked(slot);
        let picking = !self.picks.is_empty() || self.split.is_some();
        let slot = slot.clone();
        let tip = match checked {
            true => tr("移出并排查看"),
            false => tr("加入并排查看（勾选 2～4 个）"),
        };
        div()
            .id(("hub-pick", index))
            .flex_none()
            .size(px(14.))
            .rounded(px(4.))
            .border_1()
            .border_color(if checked { primary } else { muted })
            .bg(if checked { primary } else { bg })
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .when(checked, |el| {
                el.child(
                    Icon::new(IconName::Check)
                        .size(px(10.))
                        .text_color(gpui_kit::white()),
                )
            })
            .when(!checked && !picking, |el| {
                el.invisible().group_hover("hub-row", |s| s.visible())
            })
            .tooltip(move |window, cx| ui::tip(tip, window, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.toggle_pick(&slot, window, cx);
            }))
    }

    /// 重新连上一台主机（断开时侧栏分节头、画面上的「重新连接」）。
    fn reconnect(&mut self, machine: &str, cx: &mut Context<Self>) {
        let machine = machine.to_string();
        self.app.update(cx, |app, cx| match machine.as_str() {
            LOCAL => drop(app.connect_local(cx)),
            id => drop(app.connect(id, cx)),
        });
        cx.notify();
    }

    /// 格头前面圆点的颜色。
    fn dot_color(row: &Row, cx: &App) -> Hsla {
        let theme = cx.theme();
        match (row.wants_look(), row.online && row.alive, row.state) {
            (true, _, _) => theme.warning,
            (false, true, TermState::Running) => theme.primary,
            _ => theme.muted_foreground,
        }
    }

    /// 鼠标停在一个终端上时的提示：叫什么、哪个仓库的、状态，里面除了 shell 还在跑的程序（图标只分得
    /// 出是哪一类），再说一句这个状态是怎么回事。
    fn term_tip(&self, row: &Row, cx: &App) -> String {
        let app = self.app.read(cx);
        let repo = app.repo_name(&row.entry);
        // 括号、逗号要翻译：英文界面里是半角的
        let mut lines = vec![tf!(
            "{name}（{repo}，{state}）",
            name = fr_term::term_look::term_name(row, cx),
            repo,
            state = fr_term::term_look::state_text(row)
        )];
        // 休眠的终端（恢复中、没接上的也算）程序没在跑：不写在跑的程序、静默的说明，写休眠的那句
        let slept = (row.slept.as_ref()).filter(|_| row.online && row.agent.is_none());
        let programs = row.programs.as_ref().filter(|names| {
            slept.is_none() && row.agent.is_none() && row.alive && row.online && !names.is_empty()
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
        let agent = matches!(row.kind, fr_term::term_board::Kind::Agent(_));
        if !row.online {
            lines.push(tf!(
                "{host} 未连接，终端仍在主机上运行。",
                host = app.machine_name(&row.id.machine)
            ));
        } else if row.away {
            lines.push(tr("选中终端即清除标记。").to_string());
        } else if slept.is_some() {
            // 写在下面
        } else if row.alive && agent && matches!(row.state, TermState::Quiet | TermState::Waiting) {
            lines.push(tr("无新输出，可能在等待确认或仍在执行。").to_string());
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
                (None, fr_core::protocol::SleepReason::Restart, _) => {
                    tr("重启时结束，点击「继续」恢复。").to_string()
                }
                (None, _, Some(bytes)) => tf!(
                    "已释放 {size}，点击「继续」恢复。",
                    size = fr_core::files::human_size(bytes)
                ),
                (None, ..) => tr("点击「继续」恢复。").to_string(),
            });
        }
        if row.named {
            lines.push(tr("自定义名称；右键「重命名…」并留空可恢复默认").to_string());
        }
        lines.join("\n")
    }

    /// 它在哪台电脑上：经别的电脑连的写成「B，经由 A」。
    pub(crate) fn place(app: &AppState, entry: &RepoEntry) -> SharedString {
        let machine = machine_of(entry);
        match split_relay(machine) {
            Some((via, _)) => tf!(
                "{name}，经由 {via}",
                name = app.machine_name(machine),
                via = app.machine_name(via)
            )
            .into(),
            None => app.machine_name(machine),
        }
    }

    // ---------- 左栏（第五版：仓库一层、会话在下） ----------

    /// 行尾鼠标移上去才出现的按钮：盖在状态上（状态这时藏起来）。悬停的样式只在画的时候起作用、
    /// 不改排版，所以按钮一直占着位置，只是平时不画。
    fn row_actions() -> Div {
        h_flex()
            .absolute()
            .top_0()
            .h(px(ROW_HEIGHT))
            .right(px(6.))
            .gap(px(1.))
            .invisible()
            .group_hover("hub-row", |s| s.visible())
    }

    /// 行尾鼠标移上去才出现的小按钮。
    fn row_button(id: impl Into<ElementId>, icon: IconName, cx: &App) -> Stateful<Div> {
        let theme = cx.theme();
        let (fg, muted, hover) = (
            theme.foreground,
            theme.muted_foreground,
            theme.secondary_hover,
        );
        div()
            .id(id)
            .flex_none()
            .size(px(24.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .justify_center()
            .text_color(muted)
            .hover(|s| s.bg(hover).text_color(fg))
            .child(Icon::new(icon).size(px(14.)))
    }

    /// 左栏的一行（第五版 `.fr`）：一样的圆角，选中、悬停的底色；左边的缩进由各行定。`tall` 是名字
    /// 下面多一行最后一行字。
    fn row_shell(id: impl Into<ElementId>, on: bool, tall: bool, cx: &App) -> Stateful<Div> {
        let theme = cx.theme();
        let (selected, hover) = (theme.sidebar_accent, theme.list_hover);
        h_flex()
            .id(id)
            .group("hub-row")
            .relative()
            .flex_none()
            .w_full()
            .h(px(if tall { TALL_ROW } else { ROW_HEIGHT }))
            .pr(px(10.))
            .rounded(px(ROW_RADIUS))
            .cursor_pointer()
            .text_size(ui::text_px(14.))
            .when(on, |el| el.bg(selected))
            .when(!on, |el| el.hover(|s| s.bg(hover)))
    }

    /// 侧栏里终端的那一行能拖着排顺序（`spot`：仓库下面的、「已固定」里的）：拖的那一行画淡。对着的
    /// 那一行表示放在哪的横线（[`Self::aim_line`]）由各行画在最后，免得被选中的底色盖住。
    fn drag_row(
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

    /// 左栏顶上的一行（第五版 `.srow`：「新建会话」「定时任务」）；`on` 是右边正显示着它。
    fn nav_row(
        id: &'static str,
        icon: IconName,
        label: &'static str,
        on: bool,
        cx: &App,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let (fg, muted, selected, hover) = (
            theme.foreground,
            theme.muted_foreground,
            theme.sidebar_accent,
            theme.list_hover,
        );
        h_flex()
            .id(id)
            .flex_none()
            .h(px(ROW_HEIGHT))
            .px(px(10.))
            .gap(px(10.))
            .rounded(px(ROW_RADIUS))
            .cursor_pointer()
            .text_size(ui::text_px(14.))
            .text_color(fg)
            .when(on, |row| row.bg(selected))
            .when(!on, |row| row.hover(|s| s.bg(hover)))
            .child(Icon::new(icon).size(px(16.)).flex_none().text_color(muted))
            .child(div().flex_1().min_w_0().truncate().child(label))
    }

    /// 列表里的小标题（第五版 `.gh`：「已固定」）。
    fn group_head(icon: IconName, label: &'static str, cx: &App) -> AnyElement {
        h_flex()
            .flex_none()
            .h(px(26.))
            .mt(px(8.))
            .px(px(10.))
            .gap(px(8.))
            .text_size(ui::text_px(12.))
            .text_color(ui::tones(cx).dim)
            .child(Icon::new(icon).size(px(12.)).flex_none())
            .child(label)
            .into_any_element()
    }

    /// 行尾的状态（第五版 `.rt`）：等待确认（琥珀）、待查看（绿，离开期间有更新的也算）、运行中，
    /// 别的写多久以前；主机没连着写「未连接」，程序结束了写「已退出」。
    fn status_badge(&self, row: &Row, cx: &App) -> Div {
        if row.online && row.alive && self.asking(row, cx) {
            let theme = cx.theme();
            return h_flex()
                .flex_none()
                .gap(px(5.))
                .text_size(ui::text_px(12.))
                .text_color(theme.warning)
                .child(Icon::new(IconName::ShieldAlert).size(px(13.)).flex_none())
                .child(tr("等待确认"));
        }
        fr_term::term_look::row_status(row, cx)
    }

    /// 对话会话在等人确认、回答（kuaid 随列表报的）。终端会话看不出来，只知道停下了（待查看）。
    fn asking(&self, row: &Row, _: &App) -> bool {
        row.asking
    }

    /// 在这个仓库里新建定时任务（仓库行的右键菜单）。
    fn new_task_in(&mut self, entry: &RepoEntry, window: &mut Window, cx: &mut Context<Self>) {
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
    fn make_task(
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

    fn open_task_editor(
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

    /// 会话的名字：主机没连着、程序结束了的淡一档；双击改名。正在改名时换成输入框。
    fn term_label(
        &self,
        id: impl Into<ElementId>,
        row: &Row,
        editable: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let slot = row.slot();
        if editable && let Some(editor) = self.rename_box(&slot, cx) {
            return editor;
        }
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        div()
            .id(id)
            .flex_1()
            .min_w_0()
            .truncate()
            .text_color(match (row.alive && row.online, row.dimmed()) {
                (true, false) => fg,
                (true, true) => fg.opacity(0.5),
                (false, _) => muted,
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

    /// 设置里开了「显示最后一行」时名字下面那一行（等宽小字，和名字对齐）。
    fn last_line(&self, row: &Row, cx: &App) -> Option<Div> {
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
                .pl(px(24.))
                .truncate()
                .font_family(app.settings.terminal.font.clone())
                .text_size(px(11.))
                .line_height(px(15.))
                .text_color(ui::tones(cx).dim)
                .child(text),
        )
    }

    /// 一行会话的内容：程序图标、名字，后面 `tail`（状态这些，鼠标移上去藏起来）；有最后一行字的
    /// 放在下面。
    fn term_line(
        &self,
        id: impl Into<ElementId>,
        row: &Row,
        editable: bool,
        tail: Div,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let line = h_flex()
            .w_full()
            .gap(px(9.))
            .child(fr_term::term_look::agent_icon(row, cx))
            .child(self.term_label(id, row, editable, cx))
            .child(tail.group_hover("hub-row", |s| s.invisible()));
        match self.last_line(row, cx) {
            Some(second) => v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(line.h(px(20.)))
                .child(second)
                .into_any_element(),
            None => line.flex_1().min_w_0().into_any_element(),
        }
    }

    /// 「已固定」里的一个会话（第五版 `.fr.top`）：顶格，名字后面是它的仓库；鼠标移上去行尾是取消
    /// 固定。
    fn render_pinned_term(
        &self,
        index: usize,
        row: &Row,
        on: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let dim = ui::tones(cx).dim;
        let repo: SharedString = match fr_core::protocol::is_session_dir(&row.entry.path) {
            true => tr("临时会话").into(),
            false => self.app.read(cx).repo_name(&row.entry),
        };
        let slot = row.slot();
        let (for_click, for_unpin) = (slot.clone(), slot.clone());
        let tip = self.term_tip(row, cx);
        let unpin = Self::row_button(("hub-unpin", index), IconName::PinOff, cx)
            .tooltip(|window, cx| ui::tip(tr("取消固定"), window, cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_pin_term(&for_unpin, cx);
            }));
        let tail = h_flex()
            .flex_none()
            .gap(px(9.))
            .child(
                div()
                    .flex_none()
                    .max_w(px(96.))
                    .truncate()
                    .text_size(ui::text_px(12.))
                    .text_color(dim)
                    .child(repo.clone()),
            )
            .child(self.status_badge(row, cx));
        let tall = self.last_line(row, cx).is_some();
        let outer = Self::row_shell(("hub-pinned-term", index), on, tall, cx).pl(px(10.));
        let outer = self.drag_row(outer, Spot::Pinned, row, true, cx);
        let line = self.term_line(("hub-pinned-name", index), row, true, tail, cx);
        outer
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.click_term(for_click.clone(), true, window, cx);
            }))
            .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
            .child(line)
            .child(Self::row_actions().child(unpin))
            .children(self.aim_line(Spot::Pinned, &slot, cx))
            .context_menu(term_menu(cx.entity().downgrade(), slot, true, repo))
            .into_any_element()
    }

    /// 仓库下面的一个会话（第五版 `.fr`）：和仓库名对齐缩进，固定着的带图钉；鼠标移上去行尾换成
    /// 固定和结束（AI 会话是归档）。缩进的空里是并排查看的勾。点一下显示它、焦点进去，双击名字改名。
    fn render_term(&self, index: usize, row: &Row, on: bool, cx: &mut Context<Self>) -> AnyElement {
        let dim = ui::tones(cx).dim;
        let slot = row.slot();
        let pinned = self.pinned_term(&slot, cx);
        let (for_click, for_pin, for_end) = (slot.clone(), slot.clone(), slot.clone());
        let tip = self.term_tip(row, cx);
        let (pin_tip, pin_icon) = match pinned {
            true => (tr("取消固定"), IconName::PinOff),
            false => (tr("固定"), IconName::Pin),
        };
        let pin = Self::row_button(("hub-pin-term", index), pin_icon, cx)
            .tooltip(move |window, cx| ui::tip(pin_tip, window, cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_pin_term(&for_pin, cx);
            }));
        let end_tip = match self.closes_by_archive(row, cx) {
            true => tr("归档"),
            false => tr("结束终端"),
        };
        let end = Self::row_button(("hub-end-term", index), IconName::X, cx)
            .test_support()
            .tooltip(move |window, cx| ui::tip(end_tip, window, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.close_tab(&for_end, window, cx);
            }));
        let tail = h_flex()
            .flex_none()
            .gap(px(6.))
            .children(pinned.then(|| {
                Icon::new(IconName::Pin)
                    .size(px(12.))
                    .flex_none()
                    .text_color(dim)
            }))
            .child(self.status_badge(row, cx));
        let tall = self.last_line(row, cx).is_some();
        let outer = Self::row_shell(("hub-term", index), on, tall, cx).pl(px(INDENT));
        let outer = self
            .drag_row(outer, Spot::Row, row, pinned, cx)
            .test_support();
        // 固定着的会话在「已固定」那一行里改名，这里只显示
        let line = self.term_line(("hub-term-name", index), row, !pinned, tail, cx);
        let repo = self.app.read(cx).repo_name(&row.entry);
        outer
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.click_term(for_click.clone(), false, window, cx);
            }))
            .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
            // 对话会话不能并排：没有勾选框
            .when(row.agent.is_none(), |el| {
                el.child(
                    div()
                        .absolute()
                        .left(px(11.))
                        .top(px((ROW_HEIGHT - 14.) / 2.))
                        .child(self.pick_box(index, &slot, cx)),
                )
            })
            .child(line)
            .child(Self::row_actions().child(pin).child(end))
            .children(self.aim_line(Spot::Row, &slot, cx))
            .context_menu(term_menu(cx.entity().downgrade(), slot, pinned, repo))
            .into_any_element()
    }

    /// 一层的头（第五版 `.fh`）：色块、名字；收起时写收起了几个，里面有要处理的加一个点（绿待查看、
    /// 蓝运行中）；右边箭头。悬停时个数换成「+」（`plus`）。
    #[allow(clippy::too_many_arguments)]
    fn folder_head(
        &self,
        index: usize,
        chip: Div,
        name: SharedString,
        tip: String,
        hidden: &[Row],
        collapsed: bool,
        offline: bool,
        on: bool,
        plus: Stateful<Div>,
        cx: &App,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let (fg, muted, selected, hover) = (
            theme.foreground,
            theme.muted_foreground,
            theme.sidebar_accent,
            theme.list_hover,
        );
        let dim = ui::tones(cx).dim;
        let running = |row: &Row| row.online && row.alive && row.state == TermState::Running;
        let dot = match () {
            _ if hidden.iter().any(Row::wants_look) => Some((theme.success, tr("有会话待查看"))),
            _ if hidden.iter().any(running) => Some((theme.info, tr("有会话正在运行"))),
            _ => None,
        };
        let count = (collapsed && !hidden.is_empty()).then(|| hidden.len().to_string());
        // 个数和「+」叠在同一格里：悬停时互换，箭头不跟着挪
        let slot = div()
            .relative()
            .flex_none()
            .size(px(22.))
            .children(count.map(|count| {
                h_flex()
                    .absolute()
                    .inset_0()
                    .justify_end()
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
                    .group_hover("hub-folder", |s| s.invisible())
                    .child(count)
            }))
            .child(plus);
        h_flex()
            .id(("hub-repo", index))
            .group("hub-folder")
            .flex_none()
            .w_full()
            .h(px(FOLDER_HEIGHT))
            .mt(px(8.))
            .px(px(10.))
            .gap(px(10.))
            .rounded(px(ROW_RADIUS))
            .cursor_pointer()
            .when(on, |el| el.bg(selected))
            .when(!on, |el| el.hover(|s| s.bg(hover)))
            .child(chip)
            .child(
                ui::clipped_with_tip(("hub-repo-name", index), name, tip)
                    .flex_1()
                    .text_size(ui::text_px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg),
            )
            .children(offline.then(|| {
                div()
                    .flex_none()
                    .text_size(ui::text_px(12.))
                    .text_color(dim)
                    .child(tr("未连接"))
            }))
            .children(dot.map(|(color, tip)| {
                div()
                    .id(("hub-repo-dot", index))
                    .flex_none()
                    .size(px(6.))
                    .rounded_full()
                    .bg(color)
                    .tooltip(move |window, cx| ui::tip(tip, window, cx))
            }))
            .child(slot)
            .child(
                Icon::new(match collapsed {
                    true => IconName::ChevronRight,
                    false => IconName::ChevronDown,
                })
                .size(px(12.))
                .flex_none()
                .text_color(muted),
            )
    }

    /// 层头上悬停才出现的「+」。
    fn folder_plus(id: impl Into<ElementId>, tip: SharedString, cx: &App) -> Stateful<Div> {
        let theme = cx.theme();
        let (fg, muted, hover) = (
            theme.foreground,
            theme.muted_foreground,
            theme.secondary_hover,
        );
        div()
            .id(id)
            .absolute()
            .inset_0()
            .rounded(px(6.))
            .flex()
            .items_center()
            .justify_center()
            .text_color(muted)
            .invisible()
            .group_hover("hub-folder", |s| s.visible())
            .hover(|s| s.bg(hover).text_color(fg))
            .child(Icon::new(IconName::Plus).size(px(14.)))
            .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
    }

    /// 一个仓库（目录）那一层的头。点一下收起、展开，双击打开仓库；「+」在这里新建会话。
    fn render_repo(
        &self,
        index: usize,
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
        let pinned = self.pinned_repo(entry, cx);
        let offline = self.board.read(cx).is_offline(machine_of(entry));
        let (for_click, for_go, for_new) = (entry.clone(), entry.clone(), entry.clone());
        let foldable = !repo.all.is_empty() || !repo.archived.is_empty();
        let plus = Self::folder_plus(
            ("hub-new", index),
            tf!("在 {repo} 中新建会话", repo = name.clone()).into(),
            cx,
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.compose(Some(for_new.clone()), window, cx);
        }));
        let chip = ui::repo_chip(&name, 16., cx);
        self.folder_head(
            index,
            chip,
            name,
            tip,
            &repo.hidden,
            repo.collapsed,
            offline,
            on,
            plus,
            cx,
        )
        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            this.focus.focus(window, cx);
            let clicks = event.click_count();
            // 双击：第二下把第一下的收起、展开换回去，再打开仓库
            if foldable && clicks <= 2 {
                this.toggle_repo(&for_click, cx);
            }
            if clicks == 2 && this.is_git_repo(&for_go, cx) {
                cx.emit(Go::Repo(for_go.clone()));
            }
        }))
        .context_menu(repo_menu(cx.entity().downgrade(), entry.clone(), pinned))
        .into_any_element()
    }

    /// 「临时会话」那一层的头（虚线色块）；「+」新建一个不绑仓库的会话。
    fn render_temp_head(&self, index: usize, side: &Side, cx: &mut Context<Self>) -> AnyElement {
        let hidden: Vec<Row> = side
            .temp
            .iter()
            .flat_map(|repo| repo.hidden.iter().cloned())
            .collect();
        let offline = self.host != LOCAL && self.board.read(cx).is_offline(&self.host);
        let plus = Self::folder_plus(("hub-new-temp", index), tr("新建临时会话").into(), cx)
            .on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                this.compose_temp(window, cx);
            }));
        self.folder_head(
            index,
            ui::temp_chip(16., cx),
            tr("临时会话").into(),
            tr("临时会话").to_string(),
            &hidden,
            side.temp_collapsed,
            offline,
            false,
            plus,
            cx,
        )
        .on_click(cx.listener(|this, _, window, cx| {
            this.focus.focus(window, cx);
            this.toggle_temp(cx);
        }))
        .into_any_element()
    }

    /// 收起、展开「临时会话」那一层（记在设置里，按主机）。
    fn toggle_temp(&mut self, cx: &mut Context<Self>) {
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
    fn compose_temp(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let none = RepoEntry {
            server: None,
            path: String::new(),
        };
        self.compose(Some(none.clone()), window, cx);
        if let Some(composer) = &self.composer {
            composer.update(cx, |page, cx| page.set_repo(none, cx));
        }
    }

    /// 窗口的主机还没连上：说一声，给一个「连接」。
    fn render_connect(&self, cx: &mut Context<Self>) -> AnyElement {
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
            .child(tr("主机未连接，连接后显示终端。"))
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

    /// 一个仓库那一层：头，下面它的会话（收起时只剩正在看的那条），最后「已归档 N」。
    fn push_repo(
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
        if !repo.collapsed {
            let fold = archive::Fold::Repo(repo.entry.clone());
            self.push_archives(fold, &repo.archived, index, items, cx);
        }
    }

    /// 「临时会话」那一层：不绑仓库的会话合在一起，最后是它们的归档。
    fn push_temp(
        &self,
        side: &Side,
        on: &Option<Pick>,
        index: &mut usize,
        items: &mut Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) {
        if side.temp.is_empty() && side.temp_archived.is_empty() {
            return;
        }
        items.push(self.render_temp_head(*index, side, cx));
        *index += 1;
        for row in side.temp.iter().flat_map(|repo| &repo.listed) {
            let lit = on.as_ref() == Some(&Pick::Term(row.slot()));
            items.push(self.render_term(*index, row, lit, cx));
            *index += 1;
        }
        if !side.temp_collapsed {
            let list = &side.temp_archived;
            self.push_archives(archive::Fold::Temp, list, index, items, cx);
        }
    }

    /// 左栏多宽：拖过的照拖的（和仓库页的侧栏是同一个宽度），没拖过是 [`SIDE_DEFAULT`]；右边至少
    /// 留 560。
    fn side_width(&self, viewport: f32, cx: &App) -> f32 {
        let max = (viewport - 560.).min(480.);
        let layout = &self.app.read(cx).settings.layout;
        layout
            .sidebar
            .unwrap_or(SIDE_DEFAULT)
            .clamp(160., max.max(160.))
    }

    /// 左边一栏（第五版 `.side`）：顶上「新建会话」「定时任务」，下面一个滚动的列表：已固定、各个
    /// 仓库、临时会话。
    fn render_side(&self, width: f32, side: &Side, cx: &mut Context<Self>) -> AnyElement {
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
                            .tooltip(tr("勾选 2～4 个终端并排查看"))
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
        // 右边显示着定时任务、新建会话页、归档时不高亮会话
        let on = self
            .highlight(side)
            .filter(|_| self.aside.is_none() && self.composer.is_none() && self.archive.is_none());
        let mut items: Vec<AnyElement> = Vec::new();
        let mut index = 0;
        let has_pinned = !side.pinned_terms.is_empty() || !side.pinned_repos.is_empty();
        let below =
            !side.repos.is_empty() || !side.temp.is_empty() || !side.temp_archived.is_empty();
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
                        Self::nav_row(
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
                    .child(
                        Self::nav_row(
                            "overview-tasks",
                            IconName::Clock,
                            tr("定时任务"),
                            self.aside.is_some(),
                            cx,
                        )
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(Go::Tasks))),
                    ),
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
            .child(self.quota.clone())
            .children(picking)
            .child(fr_ui::side_split::handle("hub-side-split", &self.app))
            .into_any_element()
    }

    /// 右边的顶栏（第五版 `.mh`）：「仓库 / 会话名」，右边对话和终端切换、详情面板、「⋯」。没有
    /// 显示着的会话、也没选中仓库时不画。
    fn render_head(&self, hub: &[RepoGroup], cx: &mut Context<Self>) -> Option<AnyElement> {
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
        let handoff = shown.as_ref().and_then(|row| self.handoff_button(row, cx));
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
                let repo = self.app.read(cx).repo_name(&row.entry);
                fr_ui::ui::more_tools("hub-more", term_menu(view, row.slot(), pinned, repo))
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
                .children(handoff)
                .child(details)
                .child(more)
                .into_any_element(),
        )
    }

    /// 右边：顶栏，下面是显示着的会话（对话，或者框起来的终端画面），详情面板排在右边或者浮在上面；
    /// 选中的仓库没有会话时是空的样子。
    fn render_main(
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
            // 对话会话：对话页占满（不框起来）
            (None, Some(_), _) if chat.is_some() => div()
                .relative()
                .flex_1()
                .min_w_0()
                .h_full()
                .children(chat)
                .into_any_element(),
            // 终端的画面放在一个圆角框里（第五版 `.tview`）。正往里输入时框是主色的：F6 回到左栏。
            // 休眠的上面一条横幅，和归档的在同一个位置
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
            // 这台主机上一个会话都没有（或者没选中）：说明，和「新建会话」
            (None, None, None) => centered()
                .text_color(muted)
                .child(Icon::new(IconName::SquareTerminal).size(px(28.)))
                .child(
                    div()
                        .text_size(ui::text_px(14.))
                        .child(tr("选择左侧的会话，或新建一个。")),
                )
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
        let header = self.render_head(hub, cx);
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
                    .children(card.map(|card| {
                        match float {
                            // 窗口窄：浮在对话上
                            true => div()
                                .absolute()
                                .top(px(2.))
                                .right(px(12.))
                                .child(card)
                                .into_any_element(),
                            false => v_flex()
                                .flex_none()
                                .mt(px(2.))
                                .mr(px(12.))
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
        let hub = self.hub(cx);
        self.sync_archive(window, cx);
        let side = self.side(&hub, cx);
        // 详情面板排得下就排在旁边；开着的话读它要的分支、改动
        self.details_inline = viewport - width >= details::INLINE_MIN;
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
                (None, None) => match self.render_archive(cx) {
                    Some(archived) => archived,
                    None => self.render_main(&hub, window, cx),
                },
            })
    }
}

#[cfg(test)]
mod tests {
    // 不整个引进来：界面库里也有一个叫 test 的属性宏，会顶掉标准的 #[test]
    use super::{RepoEntry, Row, TermId, TermSlot};
    use super::{on_machine, ordered, rearrange, started_with};

    #[test]
    fn 设为定时任务_认出开会话的预设和加的模型() {
        let preset = |id: &str, name: &str, command: &str| fr_core::preset::Preset {
            id: id.into(),
            name: name.into(),
            command: command.into(),
            resume: String::new(),
            icon: String::new(),
            hue: None,
            shown: true,
            places: Vec::new(),
            background: false,
        };
        let all = [
            preset("a", "Claude Code", "claude"),
            preset("b", "Claude 设置", "claude --settings x.json"),
        ];
        let start = |name: &str, command: &str| super::presets::Start {
            name: name.into(),
            command: command.into(),
            ..Default::default()
        };
        let got = |name: &str, command: &str| started_with(&all, &start(name, command));
        assert_eq!(
            got(
                "Claude 设置",
                "claude --settings x.json --model opus --effort high"
            ),
            Some(("b".into(), "opus".into(), "high".into()))
        );
        assert_eq!(
            got("Claude Code", "claude"),
            Some(("a".into(), String::new(), String::new()))
        );
        assert_eq!(
            got("Claude Code", "claude --verbose"),
            Some(("a".into(), String::new(), String::new())),
            "预设的命令改过：按名字认"
        );
        assert_eq!(got("别的", "vim"), None);
    }

    fn row(number: u32) -> Row {
        let id = TermId {
            machine: String::new(),
            term: number.to_string(),
        };
        let entry = RepoEntry {
            server: None,
            path: "/repo".into(),
        };
        fr_term::term_board::testing::plain_row(id, entry, number)
    }

    #[test]
    fn 方向键也走得到_已归档_那一行和展开的归档() {
        use super::archive::{Fold, SideArchive};
        use super::{Pick, Side, SideRepo, TermOverview};
        let entry = RepoEntry {
            server: None,
            path: "/repo".into(),
        };
        let archived = |id: &str| SideArchive {
            machine: String::new(),
            entry: entry.clone(),
            info: fr_core::protocol::Archived {
                id: id.into(),
                ..Default::default()
            },
        };
        let side = Side {
            pinned_terms: Vec::new(),
            pinned_repos: Vec::new(),
            repos: vec![SideRepo {
                entry: entry.clone(),
                all: vec![row(1)],
                listed: vec![row(1)],
                hidden: Vec::new(),
                collapsed: false,
                archived: vec![archived("a1"), archived("a2")],
            }],
            temp: Vec::new(),
            temp_collapsed: false,
            temp_archived: Vec::new(),
            offline: false,
        };
        let fold = Fold::Repo(entry.clone());
        let mut folds = std::collections::HashSet::new();
        let shut = TermOverview::picks(&side, &folds);
        assert!(shut.ends_with(&[Pick::Term(row(1).slot()), Pick::Fold(fold.clone())]));
        folds.insert(fold.clone());
        let open = TermOverview::picks(&side, &folds);
        let tail = [
            Pick::Fold(fold),
            Pick::Archived(String::new(), "a1".into()),
            Pick::Archived(String::new(), "a2".into()),
        ];
        assert!(open.ends_with(&tail));
    }

    #[test]
    fn 仓库里的终端_固定的在前_别的仓库的固定不算() {
        let rows = [row(1), row(2), row(3)];
        let numbers = |rows: Vec<Row>| rows.iter().map(|row| row.number).collect::<Vec<_>>();
        let other = TermSlot {
            entry: RepoEntry {
                server: None,
                path: "/other".into(),
            },
            number: 1,
        };
        // 按固定的先后排，不是按序号；别的仓库里固定着的「终端 1」不影响这个仓库
        let pins = [rows[2].slot(), other, rows[1].slot()];
        let (pinned, own) = ordered(&rows, &pins, &[]);
        assert_eq!(numbers(pinned), [3, 2]);
        assert_eq!(numbers(own), [1]);
        // 固定的终端不在了（列表里没有它）：不出现
        let (pinned, own) = ordered(&rows[..1], &pins, &[]);
        assert!(pinned.is_empty());
        assert_eq!(numbers(own), [1]);
    }

    #[test]
    fn 拖动排过的按排的先后_新开的跟在后面() {
        let rows = [row(1), row(2), row(3), row(4)];
        let numbers = |rows: Vec<Row>| rows.iter().map(|row| row.number).collect::<Vec<_>>();
        // 排过 3、1；4 是后来新开的，没排过；2 固定着，排序里有它也不管
        let order = [rows[2].slot(), rows[1].slot(), rows[0].slot()];
        let (pinned, own) = ordered(&rows, &[rows[1].slot()], &order);
        assert_eq!(numbers(pinned), [2]);
        assert_eq!(numbers(own), [3, 1, 4]);
    }

    #[test]
    fn 拖动排序_同组里换位置_拖过分隔线就固定或取消固定() {
        let slot = |number: u32| row(number).slot();
        let (s1, s2, s3, s4) = (slot(1), slot(2), slot(3), slot(4));
        let pins = vec![s1.clone()];
        let own = vec![s2.clone(), s3.clone(), s4.clone()];
        // 4 放到 2 前面：这个仓库没固定的整段写进排序
        let (new_pins, order) = rearrange(&pins, &[], &own, &s4, &s2, false, false).unwrap();
        assert_eq!(new_pins, pins);
        assert_eq!(order, [s4.clone(), s2.clone(), s3.clone()]);
        // 放回原处、放在自己身上：不算
        assert!(rearrange(&pins, &[], &own, &s2, &s3, false, false).is_none());
        assert!(rearrange(&pins, &[], &own, &s3, &s3, false, true).is_none());
        // 3 放到固定的 1 后面：固定，排在 1 后面
        let (new_pins, order) = rearrange(&pins, &[], &own, &s3, &s1, true, true).unwrap();
        assert_eq!(new_pins, [s1.clone(), s3.clone()]);
        assert!(order.is_empty());
        // 固定的 1 放到 3 后面：取消固定，排在 3 后面
        let (new_pins, order) = rearrange(&pins, &[], &own, &s1, &s3, false, true).unwrap();
        assert!(new_pins.is_empty());
        assert_eq!(order, [s2.clone(), s3.clone(), s1.clone(), s4.clone()]);
    }

    #[test]
    fn 拖动排序_别的仓库的只在固定的里排_别的仓库排过的不动() {
        let slot = |number: u32| row(number).slot();
        let (s1, s2, s3, s4) = (slot(1), slot(2), slot(3), slot(4));
        let other = TermSlot {
            entry: RepoEntry {
                server: None,
                path: "/other".into(),
            },
            number: 1,
        };
        let own = vec![s2.clone(), s3.clone(), s4.clone()];
        assert!(rearrange(&[], &[], &own, &other, &s2, false, false).is_none());
        let pins = vec![s1.clone(), other.clone()];
        let (new_pins, _) = rearrange(&pins, &[], &own, &other, &s1, true, false).unwrap();
        assert_eq!(new_pins, [other.clone(), s1.clone()]);
        // 排序里已有别的仓库的、这个仓库的 3：只换这个仓库的那一段
        let order = vec![other.clone(), s3.clone()];
        let own = vec![s3.clone(), s2.clone(), s4.clone()];
        let (_, order) = rearrange(&[], &order, &own, &s4, &s2, false, false).unwrap();
        assert_eq!(order, [other, s3, s4, s2]);
    }
    #[test]
    fn 不在工作区里的仓库_按它自己在哪台电脑算() {
        let entry = |server: Option<&str>| RepoEntry {
            server: server.map(str::to_string),
            path: "/repo".into(),
        };
        assert!(on_machine("", &entry(None)));
        assert!(!on_machine("", &entry(Some("s1"))));
        assert!(on_machine("s1", &entry(Some("s1"))));
        // 经 s1 连的 s2 上的仓库：算 s1 的，不算本机配置的 s2 的
        assert!(on_machine("s1", &entry(Some("s1>s2"))));
        assert!(!on_machine("s2", &entry(Some("s1>s2"))));
    }

    #[test]
    fn 并排放大着别的格时换焦点_改放大这一格() {
        let cell = |number: u32| super::Cell {
            slot: TermSlot {
                entry: RepoEntry {
                    server: None,
                    path: "C:/repo".into(),
                },
                number,
            },
            peek: None,
        };
        let mut split = super::Split {
            cells: vec![cell(1), cell(2), cell(3)],
            focus: 0,
            zoom: Some(0),
        };
        split.focus_on(2);
        assert_eq!(
            (split.focus, split.zoom),
            (2, Some(2)),
            "输入只进看得见的格子"
        );
        split.zoom = None;
        split.focus_on(1);
        assert_eq!((split.focus, split.zoom), (1, None), "没放大的照旧");
    }
}
