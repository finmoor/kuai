//! 会话页（标题栏上的「会话」，Ctrl+Shift+A）：这台主机上各个仓库的会话合在一起管。
//!
//! 仓库标签页里的终端页是它只看一个仓库的样子：两边是同一批终端（都在各台电脑的 kuaid 里，数据
//! 在 [`TermBoard`]）。样子照 `docs/design/chat-view/` 第五版（照 T3 Code）。
//!
//! 左栏：顶上「新建会话」「定时任务」「已归档」（有归档时，[`archive`]：右边换成归档页），下面
//! 「已固定」，再下面一个仓库一层：色块和名字，右边箭头收起展开；收起时写收起了几个，有要处理的加
//! 一个点，正在看的那条仍列着；悬停出「+」（在这个仓库新建会话）。会话一行：程序的图标、名字，右边
//! 状态或多久以前。只列有会话的仓库：只剩归档的不占位置，归档都在归档页里。临时会话单独一层。行都能
//! 拖着排顺序（[`DragTerm`]）：拖进「已固定」、拖过固定的分隔就是固定 / 取消固定；没固定的排出来的
//! 先后记在本机（`TermHub::order`）。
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
use std::time::{Duration, Instant};

use fr_channel::{Channel, Connection};
use fr_chat::chat::{ChatEvent, ChatView};
use fr_chat::cover::Cover;
use fr_core::i18n::{tr, trc};
use fr_core::tf;
use fr_front::runner::RunnerMark;
use fr_term::term_board::{
    GroupKey, RepoGroup, Row, Shown, TermBoard, TermId, TermState, free_number,
};
use fr_term::term_split::{self, Handler};
use fr_term::terminal::{self, FRAME, LinkBase, TerminalEvent, TerminalView};
use fr_ui::app_state::AppState;
use fr_ui::kinds::Lacks;
use fr_ui::machines::{LOCAL, WorkspaceKey, machine_of, split_relay};
use fr_ui::menu_at::MenuAt;
use fr_ui::settings::{RepoEntry, TermSlot};
use fr_ui::side_row::{self, FOLDER_HEIGHT, PAD_LEFT, PAD_RIGHT, ROW_LEFT, ROW_RADIUS, ROW_RIGHT};
use fr_ui::ui;
use fr_ui::{presets, runner};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::{Notification, NotificationType};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::workspace::{PickDir, Picked, QuickOpen, show_picker};

mod about;
pub(crate) mod archive;
mod chat;
mod cover;
mod create;
mod details;
mod drag;
mod export;
mod keys;
mod lifecycle;
mod menus;
mod past;
pub(crate) mod quota;
mod render;
mod rows;
mod search;
mod side;
mod split;
#[cfg(test)]
mod tests;
mod worktree;
use drag::{Aim, DragTerm, Spot};
use menus::{SplitEntry, repo_menu, split_menu, term_menu};

/// 顶栏的高度（第五版 `.mh`）；并排查看、归档的顶上那一条一样高
const HEAD_HEIGHT: f32 = 48.;
/// 复制了会话号，勾打多久
const COPIED_FOR: Duration = Duration::from_millis(1500);
/// 会话行下面多一行最后一行字时的高度
const TALL_ROW: f32 = 50.;
/// 固定的终端不在列表里了，等这么久还不在才取消固定：重启时列表里会空一下
const UNPIN_AFTER: Duration = Duration::from_secs(3);

/// 要离开会话页去的地方。
#[derive(Clone)]
pub enum Go {
    /// 打开这个仓库的标签页，显示 Git 页
    Repo(RepoEntry),
    /// 同上，停在本地修改里的这个文件
    Change(RepoEntry, String),
    /// 在文件页打开文件、目录（终端里按住 Ctrl 单击的、对话里点的，见 [`TerminalEvent::OpenFile`]）：
    /// `entry` 是会话所在的仓库、目录，`path` 相对它；在它外面的是绝对路径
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
    /// 到任务页看任务 `task` 的一次运行，会话 `term`（结束了的是 [`fr_core::protocol::RUN_TERM`] 加运行的
    /// 编号）显示成对话，在里面找什么、停在哪一条（从搜索结果打开的）
    Run {
        task: String,
        run: String,
        term: TermId,
        find: (String, String),
    },
    /// 前往一个会话，窗口已经换到别的主机的先换回去
    Session(TermId),
    /// 前往电脑 `from` 上写着的会话号指的会话
    Number { from: String, number: String },
    /// 前往这台主机的新建会话页
    Compose(String),
    /// 到「管理此主机 → AI 程序」改程序 `program` 的「画面和操作」由谁提供
    Provider { program: String },
    /// 到「管理此主机 → AI 程序」改额度的查询
    Quota,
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
    Repo(RepoEntry),
    Term(TermSlot),
}

/// 侧栏里上一次选的是哪种行：选的是仓库时右边显示的也是它的某个终端，只看右边分不出该高亮哪一行。
#[derive(Clone, Copy, PartialEq)]
enum Cursor {
    Repo,
    Term,
}

type Repo = (RepoEntry, Vec<Row>);

/// 左栏里的一个仓库（目录）。
struct SideRepo {
    entry: RepoEntry,
    /// 下面列出来的：收起时只剩正在看的那条
    listed: Vec<Row>,
    /// 收起来没列的
    hidden: Vec<Row>,
    collapsed: bool,
    pinned: bool,
}

/// 左栏里要画的东西。
struct Side {
    /// 等着处理的（[`Row::needs`]），不分仓库
    waiting: Vec<Row>,
    /// 固定的会话
    pinned: Vec<Row>,
    /// 一个仓库一层，固定的仓库在前
    repos: Vec<SideRepo>,
    /// 临时会话（不绑仓库）：合在「临时会话」一层里
    temp: Vec<SideRepo>,
    temp_collapsed: bool,
}

impl Side {
    /// 从上到下列着的会话。
    fn rows(&self) -> impl Iterator<Item = &Row> {
        let folders = self.repos.iter().chain(&self.temp);
        (self.waiting.iter().chain(&self.pinned)).chain(folders.flat_map(|repo| &repo.listed))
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
    /// 刚点了「继续对话」：新开的会话连上对话以前，右边接着显示归档里的那份
    raising: Option<archive::Raising>,
    /// 新开的、要显示成对话的会话，什么时候开的（见 [`Self::veiled`]）
    veil: Option<(TermSlot, Instant)>,
    /// 正在开的对话：主机还没回话，先摆出对话页（见 [`Self::begun`]）
    begun: Option<chat::Begun>,
    /// 新建会话页选的是「终端」的：不照设置显示成对话
    as_term: Vec<TermSlot>,
    /// 刚新建、重启的会话要输入的预设命令和起的名字（重启时留着原来的）：开出来时用一次
    fresh: Vec<(TermSlot, Option<presets::Start>, String)>,
    /// 右边显示着新建会话页（左边的「新建」）
    composer: Option<Entity<crate::session_new::NewSession>>,
    _composer: Option<Subscription>,
    /// 写了一半去看别的，留着的新建会话页，按主机：再点「新建」接着写
    written: std::collections::HashMap<String, Entity<crate::session_new::NewSession>>,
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
    /// 这个窗口看过的各台主机离开时显示着的会话（见 [`Self::set_host`]）
    left: std::collections::HashMap<String, TermSlot>,
    /// 刚换回一台主机：它上次显示着的会话。列表里有了就选它（见 [`Self::sync`]），不是选第一个
    back_to: Option<TermSlot>,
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
    /// 右边够宽、归档页的一行里排得下「最后一句话」那一列（每次画的时候按宽度定）
    archive_wide: bool,
    /// 行尾的「⋯」点开的菜单，和它是哪一行的
    menu: MenuAt,
    menu_of: Option<Pick>,
    /// 详情面板里的改动行数（[`details`]）
    diffstat: details::DiffStats,
    /// 详情面板里会话的程序给的：指令、记忆、MCP 服务，mod 的面板
    about: about::About,
    /// 详情面板里插件的面板
    panels: Entity<crate::plugin_panels::PluginPanels>,
    /// 会话、归档用的运行环境，插件还在不在
    lacks: Entity<Lacks>,
    /// 正在改名的终端
    renaming: Option<Renaming>,
    /// 侧栏里勾上、要并排查看的终端（还没点「并排查看」时）
    picks: Vec<TermSlot>,
    /// 刚复制的会话号：顶栏上打一会儿勾
    copied_number: Option<String>,
    _copied_task: Option<Task<()>>,
    /// 正并排查看着
    split: Option<Split>,
    /// 右边显示着的对话会话的对话页（见 [`fr_chat::chat`]）：显示的是对话会话时才建
    chat: Option<AgentChat>,
    /// 刚开、刚选中的对话会话：对话页建好以后光标进它的输入框
    chat_focus: bool,
    /// 连着对话的终端各自选的展示（这次打开窗口期间记着）：true 是看对话。没选过的照设置
    talk_show: std::collections::HashMap<TermId, bool>,
    /// 右边正当终端看着的会话，从什么时候起：后来认出它连着对话也不自己换过去（[`Self::stays`]）
    plain: Option<(TermId, Instant)>,
    /// 右边最近显示成对话的会话：断线、常驻进程重启时一时认不出，认出来了照旧换回去
    talked: Option<TermId>,
    /// 显示着的终端（右边的、并排的）休眠了、读得出里面那个 AI 程序的对话：盖在画面上的对话（见
    /// [`Cover`]）
    covers: Vec<Cover>,
    /// 正拖着排顺序的终端：左栏里它那一行画淡
    dragging: Option<TermSlot>,
    /// 拖着时鼠标对着的终端
    aim: Option<Aim>,
    /// 右边显示着的归档（[`archive`]）：右边不画会话
    archive: Option<archive::ArchivePeek>,
    /// 右边是归档页（左栏的「已归档」）：没在看某一条归档时画它，看完一条回到它
    archive_page: Option<archive::Browse>,
    /// 拖着时左栏列表露出来的范围（见 [`Self::aim_at`]）
    tree_clip: Option<Bounds<Pixels>>,
    /// 搜索对话（[`search`]）：搜过的留着，换主机才清掉
    search: Option<search::Search>,
    /// 右边是搜索页，或者从它点开的一个外部对话
    searching: bool,
    /// 右边显示着的外部对话
    outside: Option<search::OutsidePeek>,
    /// 右边显示着的是从搜索结果打开的：后退回到搜索页
    from_search: bool,
    /// 从搜索结果打开的对话还没建好：建好以后在里面接着找
    find_next: Option<search::FindNext>,
    /// 左栏底部的额度
    quota: Entity<quota::QuotaPanel>,
    focus: FocusHandle,
    _observe: [Subscription; 2],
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

/// 照开终端时的预设认回是哪个预设和模型、思考深度（见 [`fr_core::preset::started_with`]）。
fn started_with(
    all: &[fr_core::preset::Preset],
    start: &presets::Start,
) -> Option<(String, String, String)> {
    fr_core::preset::started_with(all, &start.name, &start.command)
}

/// 一个仓库的终端分成两段：固定的（按固定的先后）、没固定的（拖动排过的按 `order` 的先后，没排过的
/// 跟在后面、按列表里的顺序）。左栏是这个顺序。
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
            this.tidy_drafts(cx);
            this.follow_outside(window, cx);
            this.search_turned(cx);
            cx.notify();
        });
        let quota =
            cx.new(|cx| quota::QuotaPanel::new(app.clone(), board.clone(), host.clone(), cx));
        cx.subscribe(&quota, |_, _, go: &Go, cx| cx.emit(go.clone()))
            .detach();
        let panels = cx.new(|_| crate::plugin_panels::PluginPanels::new(&app));
        let lacks = cx.new(|_| Lacks::new(app.clone()));
        let mended = cx.observe(&lacks, |_, _, cx| cx.notify());
        Self {
            app,
            board,
            host,
            aside: None,
            start_dirs: Vec::new(),
            first_runs: Vec::new(),
            new_trees: Vec::new(),
            continued: Vec::new(),
            raising: None,
            veil: None,
            begun: None,
            as_term: Vec::new(),
            fresh: Vec::new(),
            composer: None,
            _composer: None,
            written: Default::default(),
            repo: None,
            shown: None,
            cursor: Cursor::Term,
            peek: None,
            parked: Vec::new(),
            parked_task: None,
            opening: None,
            left: Default::default(),
            back_to: None,
            ending: Vec::new(),
            visible: false,
            unpin: None,
            details_float: false,
            details_inline: true,
            archive_wide: true,
            menu: MenuAt::default(),
            menu_of: None,
            diffstat: details::DiffStats::default(),
            about: about::About::default(),
            panels,
            lacks,
            renaming: None,
            picks: Vec::new(),
            copied_number: None,
            _copied_task: None,
            split: None,
            chat: None,
            covers: Vec::new(),
            chat_focus: false,
            talk_show: Default::default(),
            plain: None,
            talked: None,
            dragging: None,
            aim: None,
            archive: None,
            archive_page: None,
            search: None,
            searching: false,
            outside: None,
            from_search: false,
            find_next: None,
            tree_clip: None,
            quota,
            focus: cx.focus_handle(),
            _observe: [observe, mended],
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

    /// 窗口换到另一台主机：列那台的会话，原来显示的画面放掉。记下原来那台显示着哪个会话，换回来时
    /// 接着显示它（它还在的话）。
    pub fn set_host(&mut self, host: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.host == host {
            return;
        }
        let old = std::mem::replace(&mut self.host, host.clone());
        match self.focused_slot().cloned() {
            Some(slot) => self.left.insert(old, slot),
            None => self.left.remove(&old),
        };
        self.back_to = self.left.get(&host).cloned();
        self.quota.update(cx, |quota, cx| quota.set_host(host, cx));
        self.repo = None;
        self.shown = None;
        self.opening = None;
        self.picks.clear();
        self.split = None;
        self.close_archive(cx);
        self.search = None;
        // 新建会话页是按旧主机建的：换了主机就收起，不然提交仍开到上一台
        self.close_composer(cx);
        self.sync(window, cx);
        cx.notify();
    }

    /// 会话已经没了的，没发的草稿不再存着。
    fn tidy_drafts(&self, cx: &mut Context<Self>) {
        let board = self.board.read(cx);
        let Some(infos) = board.infos(&self.host) else {
            return;
        };
        let terms: Vec<String> = infos.map(|info| info.term.clone()).collect();
        fr_chat::chat::kept::tidy(&self.host, terms.iter().map(String::as_str), cx);
    }

    /// 右边换成别的页面（定时任务），None 是换回会话。左边一栏不变。
    pub fn set_aside(&mut self, aside: Option<AnyView>, cx: &mut Context<Self>) {
        match aside.is_some() {
            // 从搜索结果到任务的一次运行：后退回来还是搜索页
            true if self.searching && self.from_search => {}
            true => self.close_archive(cx),
            false if self.searching => self.from_search = false,
            false => {}
        }
        self.aside = aside;
        cx.notify();
    }

    /// 右边显示着的会话所在的仓库、目录（没有显示着的就是选中的那个）。
    pub fn current_entry(&self) -> Option<RepoEntry> {
        let shown = self.focused_slot().map(|slot| slot.entry.clone());
        shown.or_else(|| self.repo.clone())
    }

    /// 同 [`Self::current_entry`]，不绑仓库的会话、开在不是仓库的目录里的会话没有仓库：标题栏的「Git」
    /// 「文件」打开它。
    pub fn current_repo(&self, cx: &App) -> Option<RepoEntry> {
        self.current_entry()
            .filter(|entry| self.is_git_repo(entry, cx))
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

    /// 这是新建会话页的「其他目录…」选的目录（不是仓库）：Git、文件按普通目录打开它。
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
        let rows = self.board.read(cx).terms_of(&slot.entry)?;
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
        // 右边是搜索页：接着搜，光标进搜索框
        if self.searching {
            self.search_turned(cx);
            if self.outside.is_none() {
                self.focus_search(window, cx);
            }
            return cx.notify();
        }
        // 右边是归档页：光标进它的搜索框（从定时任务点「已归档」过来时，这一页是刚显示出来的）。看着
        // 一条归档时留在这一页上（`type_in` 不进背后的会话）
        match self.archive.is_none() && self.archive_page.is_some() {
            true => self.focus_archive_search(window, cx),
            false => self.type_in(window, cx),
        }
        cx.notify();
    }

    /// 这一页不显示了：不用再接着那个终端。刚开的、预设的命令还没输入的先留着，输入了再放：
    /// 放掉的话 kuaid 里已经开好的 shell 等不到这条命令（等提示符的计时在画面上）。
    pub fn hidden(&mut self, cx: &mut Context<Self>) {
        self.visible = false;
        self.pause_search();
        self.panels.update(cx, |panels, _| panels.close());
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
        if self.composer.is_some()
            || self.archive.is_some()
            || self.archive_page.is_some()
            || self.searching
            || self.aside.is_some()
        {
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

    /// 选着的仓库里没有会话了（最后一个归档了、结束了）：换到别的仓库的会话，待查看的优先；一个会话都
    /// 没有就什么都不选。没有会话的仓库不占着左栏，右边也不停在它的空页上。
    fn show_elsewhere(&mut self, hub: &[RepoGroup]) {
        let seen = self.seen(hub);
        let next = seen.iter().find(|row| row.wants_look()).or(seen.first());
        self.repo = next.map(|row| row.entry.clone());
        self.shown = next.map(Row::slot);
        self.cursor = Cursor::Term;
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
        // 显示着的终端没了（归档了、结束了）：换成这个仓库里别的，没有别的就换到别的仓库的
        let gone = |slot: &TermSlot| row_in(&hub, slot).is_none();
        if self.shown.as_ref().is_some_and(gone) && self.shown != self.opening {
            self.shown = self.first_in_repo(&hub, cx);
            if self.shown.is_none() {
                self.show_elsewhere(&hub);
            }
        }
        // 刚打开时列表还没读到、什么都没选：读到了就和打开这一页时一样先选一个（待查看的优先）。刚换回
        // 这台主机的先选上次显示着的那个；它已经不在了才照旧选
        if self.shown.is_none() && self.repo.is_none() && self.opening.is_none() {
            let seen = self.seen(&hub);
            let back = (self.back_to.as_ref())
                .and_then(|slot| seen.iter().find(|row| row.slot() == *slot));
            let first = back
                .or_else(|| seen.iter().find(|row| row.wants_look()))
                .or(seen.first());
            if let Some(row) = first {
                self.repo = Some(row.entry.clone());
                self.cursor = Cursor::Term;
                self.shown = Some(row.slot());
                self.back_to = None;
            }
        } else {
            // 已经选了别的（点了一个、新开了一个）：不再往回跳
            self.back_to = None;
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
                let focus = !self.writing(cx);
                self.open_view(slot, focus, window, cx);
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
        if let Some(at) = self.as_term.iter().position(|own| *own == slot) {
            self.as_term.remove(at);
            self.talk_show.insert(row.id.clone(), false);
        }
        // 终端里的 AI 程序连着对话、选的是看对话：对话页接着这个终端，终端的画面留着不画
        match self.shows_talk(row, cx) {
            true => {
                let row = row.clone();
                self.ensure_chat(&row, conn.clone(), window, cx);
            }
            false => {
                self.chat = None;
                self.mark_plain(row);
            }
        }
        let same = self.peek.as_ref().is_some_and(|peek| peek.slot == slot);
        let current = self.peek.as_ref().is_some_and(|peek| {
            let view = peek.view.read(cx);
            peek.slot == slot
                && peek.id.as_ref() == Some(&row.id)
                // 自己开的管着它的大小，不用跟
                && (peek.owned || view.fits(row.cols, row.rows))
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

    /// 照会话列表再对一遍（见 [`Workspace::resync_sessions`]）。
    #[cfg(test)]
    pub(crate) fn resync(&mut self, window: &mut Window, cx: &mut Context<Self>) -> u16 {
        self.sync(window, cx);
        let id = self.peek.as_ref().and_then(|peek| peek.id.clone());
        let board = self.board.read(cx);
        id.and_then(|id| board.row(&id)).map_or(0, |row| row.cols)
    }

    /// 右边显示着的终端（界面测试用）。
    #[cfg(test)]
    pub(crate) fn shown_term(&self) -> Option<Entity<TerminalView>> {
        Some(self.peek.as_ref()?.view.clone())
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
            "Sessions: selected terminal in {}, index {}{}",
            slot.entry.path,
            slot.number,
            if self.split.is_some() {
                " (side by side)"
            } else {
                ""
            }
        );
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

    /// 点了侧栏里的一个会话：显示它、焦点进去，马上算看过。程序自动选中的要等选到别的、离开这一页才算
    /// （见 [`fr_term::term_board`] 的说明）。
    fn click_term(&mut self, slot: TermSlot, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        self.select_term(slot.clone(), window, cx);
        self.type_in(window, cx);
        if let Some(row) = self.find(&slot, cx) {
            self.board
                .update(cx, |board, cx| board.mark_seen(&row.id, cx));
        }
    }

    fn pick(&mut self, pick: Pick, window: &mut Window, cx: &mut Context<Self>) {
        match pick {
            Pick::Term(slot) => self.select_term(slot, window, cx),
            Pick::Repo(entry) => self.select_repo(entry, window, cx),
        }
    }

    /// 这个仓库在侧栏里列在哪个工作区下面（「打开工作区」在几个工作区里时它排第一）；在「未加入
    /// 工作区」里、不在侧栏里是 None。
    pub fn listed_under(&self, entry: &RepoEntry, cx: &App) -> Option<WorkspaceKey> {
        listed_in(&self.hub(cx), entry)
    }

    /// 焦点放到右边的终端里，开始输入（后退回到这一页时，离开前就在输入的也放回去）。
    pub fn type_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 右边换成了归档、搜索页：背后的会话没画出来，光标不进去（不然键盘没人接）
        if self.archive.is_some() || self.archive_page.is_some() || self.searching {
            return;
        }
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
        cx.emit(self.go_to(entry, cx));
    }

    /// 打开会话所在的仓库、目录：不是仓库的没有 Git 可看，到文件页。
    fn go_to(&self, entry: RepoEntry, cx: &App) -> Go {
        match self.is_git_repo(&entry, cx) {
            true => Go::Repo(entry),
            false => Go::File {
                entry,
                path: String::new(),
                at: None,
                dir: true,
            },
        }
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
                    .terms_of(&slot.entry)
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
}
