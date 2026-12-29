//! 终端里的链接：按住 Ctrl，鼠标底下的网址、文件路径画上下划线、鼠标变成手形，单击打开（和
//! Windows 终端、VS Code 的终端一样）。程序要了鼠标的（opencode、Codex）也是按住 Ctrl 单击。
//!
//! 不按 Ctrl 看不出哪里能点：鼠标在网址、路径上停 [`REST`]，画一条灰的虚线，下面提示「Ctrl+单击…
//! · 右键更多」。右键点在网址、路径上弹它的菜单（在文件页中打开、在浏览器中打开、用默认程序打开、
//! 复制路径……，见 [`fill_menu`]），别处右键照旧。
//!
//! - 网址（http、https）：在默认浏览器里打开。程序用 OSC 8 写的超链接也认。
//! - 仓库里的文件、目录：到这个仓库的文件页打开（带行号的跳到那一行），服务器上的仓库也一样，见
//!   [`TerminalEvent::OpenFile`]。相对路径按那一段输出当时所在的目录算：往上找最近一行写着目录的
//!   提示符（见 [`prompt_dir_above`]），`cd` 过也对得上；找不到（提示符里没写目录）时从终端开在的
//!   目录、仓库根算。
//! - 仓库外的文件、目录（`/tmp/build.log` 这类日志、别的仓库里的）：也到文件页打开，由主窗口找它所在
//!   的仓库，不在仓库里的按普通目录打开。菜单里还能用默认程序打开（主机上的取一份副本，改了不回写）、
//!   在资源管理器里打开（本机的）。
//! - 插件加的（工单号、`#12`，见 `fr_core::link_rule`）：写了网址的照网址，没写的交给插件打开；提示里写是哪个
//!   插件的。文件、网址的菜单最下面是插件的命令。
//! - 主机上的终端打印的本地地址（`http://localhost:3000`）：问过以后经 SSH 转发到本机再打开（见
//!   `port_forward`）。
//!
//! 认字的规则在 `fr_core::term_link`，折成几行的怎么接在 `fr_core::term_wrap`。路径要真的在（问一下仓库
//! 通道或者本机的文件系统）才算链接，问过的记一会儿：鼠标挪来挪去不用每次都问。

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::RangeInclusive;
use std::rc::Rc;
use std::time::{Duration, Instant};

use alacritty_terminal::grid::Dimensions as _;
use alacritty_terminal::index::{Column as GridColumn, Line as GridLine, Point as GridPoint};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::Flags;
use fr_channel::Channel;
use fr_core::i18n::tr;
use fr_core::link_rule::Rules;
use fr_core::term_link::{self, Place, Target};
use fr_core::term_text;
use fr_core::term_wrap::{self, Cell, Found, Line, Piece, Screen};
use fr_ui::link_open::{
    self, Kind, LinkAction, Open, middle_cut, network_path, opening, remote_split,
};
use fr_ui::open_with;
use fr_ui::plugin_links::{self, LinkAt, PluginLinks};
use fr_ui::settings::RepoEntry;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{Proxy, TerminalEvent, TerminalView};

/// 问过的路径在不在，记这么久
const CHECKED_FOR: Duration = Duration::from_secs(5);
/// 没按 Ctrl 时鼠标在网址、路径上停这么久，画虚线、出提示。扫过去不出（停下来才问主机路径在不在）
pub(super) const REST: Duration = Duration::from_millis(500);
/// 菜单顶上那一行的路径最多显示这么多个字，长的把中间省掉
const SHOWN_MAX: usize = 60;
/// 找提示符时往上最多看这么多行
const PROMPT_SCAN: i32 = 5000;

/// 认链接里的路径用的：终端开在哪个仓库、哪个目录，怎么去问文件在不在。
#[derive(Clone)]
pub struct LinkBase {
    /// 仓库根目录（终端里的程序看到的写法：本机是 `C:\…`，服务器上是那边的路径）
    pub root: String,
    /// 终端开在仓库里的哪个子目录（相对仓库根，`/` 分隔；空的是仓库根）
    pub sub: String,
    /// 仓库在这台电脑上：仓库外的文件也能打开
    pub local: bool,
    /// 仓库所在的主机（本机是 None）：在浏览器中打开时按它记网页服务的口令、换连接
    pub server: Option<String>,
    /// 现在的仓库通道（连接断了、换了时跟着换；没有就问不了）
    pub channel: ChannelNow,
}

/// 现拿仓库通道（见 [`LinkBase::channel`]）。
pub(crate) type ChannelNow = Rc<dyn Fn(&App) -> Option<Channel>>;

/// 鼠标底下的链接：占哪几截（见 [`Piece`]），单击时打开什么。
#[derive(Clone, PartialEq)]
pub(super) struct Hover {
    pieces: Vec<Piece>,
    /// 没按 Ctrl、停够了显示的：画虚线、出提示，单击不打开
    pub(crate) soft: bool,
    open: Open,
    /// 插件加的：哪个插件，提示里写；别的是空的
    plugin: SharedString,
}

/// 鼠标那里可能的一个链接（见 [`candidates`]）：占哪几截、指向哪；路径的话还有提示符里的目录（见
/// [`prompt_dir_above`]）。
#[derive(Clone)]
struct Candidate {
    pieces: Vec<Piece>,
    target: Target,
    dir: Option<String>,
}

/// 右键点在网址、路径上：菜单列它的几项（见 [`fill_menu`]）。
pub(super) struct LinkMenu {
    pieces: Vec<Piece>,
    /// 菜单顶上那一行：认出来的写法（路径带着行号）
    shown: String,
    state: MenuState,
    /// 排在后面的写法：正在问的这个问到不在时接着看（见 [`TerminalView::menu_answered`]）
    rest: Vec<Candidate>,
}

#[derive(Clone)]
enum MenuState {
    Ready(Open),
    /// 还在问主机这个路径在不在：问的是哪个（见 [`ask_key`]）、行列
    Asking(String, Option<(u32, u32)>),
    /// 问过了，没有这个路径
    Missing,
}

/// 链接菜单里点了哪一项。
#[derive(Clone)]
enum MenuAction {
    Link(LinkAction),
    Copy,
    Paste,
}

/// 问过的一个路径。
struct Checked {
    /// 在哪、是不是目录；不在的是 `None`
    found: Option<(Place, bool)>,
    at: Instant,
}

/// 按住 Ctrl 单击时那里的路径还在问：问到了就打开它（服务器上的仓库、慢的线路上会碰到）。
struct Pending {
    /// 问的是哪个（见 [`ask_key`]）
    key: String,
    at: Option<(u32, u32)>,
    window: AnyWindowHandle,
    /// 对话视图里点的（见 [`TerminalView::open_link`]）：不在时说一声这个路径，不看鼠标底下的
    missing: Option<String>,
    /// 单击处排在它后面的写法：它问到不在时接着看这些（单击时记下的，不看鼠标后来挪到哪）
    rest: Vec<Candidate>,
}

/// 链接这一块的状态（[`TerminalView`] 里的 `links`）。
#[derive(Default)]
pub(super) struct LinkUi {
    /// 终端开在哪个仓库：认路径用；没有就只认网址
    base: Option<LinkBase>,
    /// 远程页的终端，是哪台主机（设备键）的：程序打印的本地地址（localhost:3000）在 SSH 主机上，本机打开
    /// 连不到它；插件的命令也管不到那边
    ssh: Option<String>,
    /// 插件加的链接照哪些规则认：看鼠标底下、开菜单以前换成现在的
    plugins: PluginLinks,
    rules: Rules,
    /// 鼠标底下的链接：按着 Ctrl 的画下划线，单击打开；没按 Ctrl、停够了的画虚线、出提示
    pub(crate) hover: Option<Hover>,
    /// 鼠标最后在终端里的哪里（离开了是 None）、那时按着 Ctrl 没有：按下、松开 Ctrl 时重新看
    pub(crate) mouse_at: Option<Point<Pixels>>,
    ctrl: bool,
    /// 问过的路径在不在（按 [`ask_key`]：同一个写法在不同的目录下是不同的文件）
    checked: HashMap<String, Checked>,
    /// 正在问的
    asking: HashSet<String>,
    /// 鼠标底下的路径正在问（还不知道算不算链接）：问的是哪个、行列
    waiting: Option<(String, Option<(u32, u32)>)>,
    pending: Option<Pending>,
    /// 鼠标停在哪一格、停够 [`REST`] 了没有；计时的任务
    rest_at: Option<GridPoint>,
    rested: bool,
    rest_task: Option<Task<()>>,
    /// 右键点在了网址、路径上（菜单开着时也在）
    pub(crate) menu: Option<LinkMenu>,
    /// 开着的链接菜单：路径问到了以后重画它
    menu_view: Option<(WeakEntity<PopupMenu>, AnyWindowHandle)>,
    /// 提示：文字、做好的提示框（文字变了才重做）
    tip: Option<(SharedString, AnyView)>,
}

impl LinkUi {
    /// 画实线、画虚线的各是哪几截：按着 Ctrl 指着的、右键菜单说的画实线，没按 Ctrl 停着的画虚线。
    pub(super) fn lines(&self) -> (&[Piece], &[Piece]) {
        let menu = self.menu.as_ref().map_or(&[][..], |menu| &menu.pieces);
        match &self.hover {
            Some(hover) if hover.soft => (menu, &hover.pieces),
            Some(hover) => (&hover.pieces, &[]),
            None => (menu, &[]),
        }
    }

    /// 鼠标变成手形：按着 Ctrl 指着链接。
    pub(super) fn pointer(&self) -> bool {
        self.hover.as_ref().is_some_and(|hover| !hover.soft)
    }
}

/// 鼠标最后在哪个终端里。
struct Pointed(WeakEntity<TerminalView>);

impl Global for Pointed {}

/// 按下、松开 Ctrl：鼠标底下的终端重新看一下链接。GPUI 只把它发给从窗口最外层到焦点那条路上的元素，焦点
/// 在左栏、输入框里时终端收不到，所以由窗口最外层转来。
pub fn modifiers_changed(event: &ModifiersChangedEvent, cx: &mut App) {
    let pointed = (cx.try_global::<Pointed>()).and_then(|pointed| pointed.0.upgrade());
    if let Some(view) = pointed {
        view.update(cx, |this, cx| {
            this.ctrl_changed(event.modifiers.control, cx)
        });
    }
}

/// 终端的画面，连同往回翻的记录，给 [`term_wrap`] 认链接用。
struct Rows<'a>(&'a Term<Proxy>);

impl Screen for Rows<'_> {
    fn cols(&self) -> usize {
        self.0.grid().columns()
    }

    fn rows(&self) -> RangeInclusive<i32> {
        let grid = self.0.grid();
        -(grid.history_size() as i32)..=grid.screen_lines() as i32 - 1
    }

    fn line(&self, row: i32) -> Cow<'_, Line> {
        let line = &self.0.grid()[GridLine(row)];
        let spacer = Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER;
        let cells = (0..self.cols()).map(|col| (col, &line[GridColumn(col)]));
        Cow::Owned(Line {
            wraps: line[GridColumn(self.cols() - 1)]
                .flags
                .contains(Flags::WRAPLINE),
            cells: cells
                .filter(|(_, cell)| !cell.flags.intersects(spacer))
                .map(|(col, cell)| Cell {
                    ch: cell.c,
                    row,
                    col,
                    wide: cell.flags.contains(Flags::WIDE_CHAR),
                })
                .collect(),
        })
    }
}

/// 问一个路径时记的名字：提示符里的目录（没有是空的）和路径的写法。
fn ask_key(dir: Option<&str>, raw: &str) -> String {
    format!("{}\n{raw}", dir.unwrap_or(""))
}

/// 几个写法 `all` 里排在问的是 `key` 的那个后面的；没有它是空的。
fn after_key(mut all: Vec<Candidate>, key: &str) -> Vec<Candidate> {
    let at = all.iter().position(|candidate| match &candidate.target {
        Target::Path { path, .. } => ask_key(candidate.dir.as_deref(), path) == key,
        Target::Url(_) | Target::Rule { .. } => false,
    });
    match at {
        Some(at) => all.split_off(at + 1),
        None => Vec::new(),
    }
}

/// `point` 那一行和它上面，最近一行写着目录的 shell 提示符里的目录（见 [`term_text::prompt_dir`]）：
/// 那一段输出当时所在的目录。往上最多看 [`PROMPT_SCAN`] 行；行首不像提示符的不读整行。
fn prompt_dir_above(term: &Term<Proxy>, point: GridPoint) -> Option<String> {
    let grid = term.grid();
    let (cols, top) = (grid.columns(), -(grid.history_size() as i32));
    let wraps = |line: i32| {
        grid[GridLine(line)][GridColumn(cols - 1)]
            .flags
            .contains(Flags::WRAPLINE)
    };
    // 折开的一行从哪一行起
    let start_of = |mut line: i32| {
        while line > top && wraps(line - 1) {
            line -= 1;
        }
        line
    };
    let lowest = point.line.0 - PROMPT_SCAN;
    let mut line = start_of(point.line.0);
    loop {
        let row = &grid[GridLine(line)];
        let head: String = (0..cols.min(80))
            .map(|col| row[GridColumn(col)].c)
            .collect();
        let head = head.trim_start();
        if fr_core::shell::may_prompt(head) {
            let cells = term_wrap::line_at(&Rows(term), line);
            let text: String = cells.iter().map(|cell| cell.ch).collect();
            if let Some(dir) = term_text::prompt_dir(&text) {
                return Some(dir);
            }
        }
        if line <= top || line <= lowest {
            return None;
        }
        line = start_of(line - 1);
    }
}

/// 网格上 `point` 那里可能的链接，按先后，路径问过不在再看下一个（见 [`TerminalView::link_under`]）。
/// 程序用 OSC 8 写的超链接排最前；它指的路径不在（相对的目录不对）、协议不认时，再按屏幕上的字认（见
/// [`term_wrap::links_at`]）。`rules` 是插件加的。
fn candidates(term: &Term<Proxy>, point: GridPoint, rules: &Rules) -> Vec<Found> {
    let mut found: Vec<Found> = hyperlink_at(term, point).into_iter().collect();
    for link in term_wrap::links_at(&Rows(term), point.line.0, point.column.0, rules) {
        let same = |other: &Found| other.pieces == link.pieces && other.target == link.target;
        if !found.iter().any(same) {
            found.push(link);
        }
    }
    found
}

/// 程序用 OSC 8 写的超链接：同一个链接的格子连成的一段。认哪些见 [`term_link::hyperlink_target`]。
fn hyperlink_at(term: &Term<Proxy>, point: GridPoint) -> Option<Found> {
    let cells = term_wrap::line_at(&Rows(term), point.line.0);
    let at = term_wrap::index_of(&cells, point.line.0, point.column.0)?;
    let link_of = |cell: &Cell| {
        term.grid()[GridPoint::new(GridLine(cell.row), GridColumn(cell.col))].hyperlink()
    };
    let link = link_of(&cells[at])?;
    let target = term_link::hyperlink_target(link.uri())?;
    let same = |cell: &Cell| link_of(cell).is_some_and(|other| other == link);
    let start = (0..=at).rev().take_while(|&i| same(&cells[i])).last()?;
    let end = (at..cells.len()).take_while(|&i| same(&cells[i])).last()?;
    Some(Found {
        pieces: term_wrap::pieces(&cells[start..=end]),
        target,
        likely: true,
    })
}

impl TerminalView {
    /// 远程页的终端，`home` 是配置在哪台主机（设备键）上（见 [`LinkUi::ssh`]）。
    pub fn set_ssh_links(&mut self, home: String) {
        self.links.ssh = Some(home);
    }

    /// 在哪个会话里（插件打开链接、插件的命令对着它）。不是会话的（任务的一次运行）给仓库的目录。
    fn link_place(&self) -> LinkAt {
        if let Some(home) = &self.links.ssh {
            return LinkAt {
                machine: home.clone(),
                session: self.term_id().unwrap_or_default(),
                ..LinkAt::default()
            };
        }
        let base = self.links.base.as_ref();
        match self.board_id() {
            Some(id) => LinkAt {
                machine: id.machine,
                session: id.term,
                ..LinkAt::default()
            },
            None => LinkAt {
                machine: base.and_then(|b| b.server.clone()).unwrap_or_default(),
                cwd: base.map(|base| base.root.clone()).unwrap_or_default(),
                ..LinkAt::default()
            },
        }
    }

    /// 插件加的链接换成现在的规则。
    fn refresh_rules(&mut self, cx: &mut Context<Self>) {
        let at = self.link_place();
        // 里面跑的是哪家程序：只在那几家里认的规则看它
        let program = (self.board_id())
            .and_then(|id| {
                let board = &cx.try_global::<crate::term_board::BoardHandle>()?.0;
                Some(board.read(cx).program_of(&id))
            })
            .unwrap_or_default();
        self.links.rules = self.links.plugins.rules(&at, program, cx);
    }

    /// 告诉终端它开在哪个仓库（认链接里的路径用，见 [`LinkBase`]）。
    pub fn set_link_base(&mut self, base: LinkBase) {
        self.links.base = Some(base);
        self.links.checked.clear();
    }

    /// 鼠标挪到 `position`、按着 Ctrl（`ctrl`）没有：重新看底下的链接。按着 Ctrl 的马上看；没按的
    /// 停够 [`REST`] 才看（见 [`Self::rest_at`]）。正在选字、按着报给程序的鼠标键、右键菜单开着时
    /// 没有链接。
    pub(super) fn hover_link(
        &mut self,
        position: Point<Pixels>,
        ctrl: bool,
        cx: &mut Context<Self>,
    ) {
        let this = cx.weak_entity();
        if (cx.try_global::<Pointed>()).is_none_or(|pointed| pointed.0 != this) {
            cx.set_global(Pointed(this));
        }
        self.links.mouse_at = Some(position);
        self.links.ctrl = ctrl;
        self.links.waiting = None;
        self.rest_at(position, cx);
        let usable = !self.selecting && self.mouse_held.is_none() && self.links.menu.is_none();
        // 挪进来就换：要问仓库网页的，停够了、按 Ctrl 时多半已经问到
        self.refresh_rules(cx);
        let found = match (ctrl || self.links.rested) && usable {
            true => self.link_under(position, cx).map(|hover| Hover {
                soft: !ctrl,
                ..hover
            }),
            false => None,
        };
        if found != self.links.hover {
            self.links.hover = found;
            cx.notify();
        }
    }

    /// 鼠标在 `position`：换了一格、又不在提示着的链接上，就重新计时，停够 [`REST`] 再看底下的链接。
    fn rest_at(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some((cell, _)) = self.grid_point(position) else {
            return;
        };
        if self.links.rest_at == Some(cell) {
            return;
        }
        self.links.rest_at = Some(cell);
        let on_hint = self.links.hover.as_ref().is_some_and(|hover| {
            let mut pieces = hover.pieces.iter();
            hover.soft && pieces.any(|piece| piece.has(cell.line.0, cell.column.0))
        });
        if on_hint {
            return;
        }
        self.links.rested = false;
        self.links.rest_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REST).await;
            this.update(cx, |this, cx| {
                this.links.rested = true;
                if let Some(position) = this.links.mouse_at {
                    let ctrl = this.links.ctrl;
                    this.hover_link(position, ctrl, cx);
                }
            })
            .ok();
        }));
    }

    /// 打字、按下鼠标：停着的提示收起来（鼠标再挪动、停够了再出）。
    pub(super) fn hide_link_tip(&mut self, cx: &mut Context<Self>) {
        self.links.rested = false;
        self.links.rest_task = None;
        if self.links.hover.as_ref().is_some_and(|hover| hover.soft) {
            self.links.hover = None;
            cx.notify();
        }
    }

    /// 鼠标离开了终端：不再有链接。
    pub(super) fn leave_link(&mut self, cx: &mut Context<Self>) {
        self.links.mouse_at = None;
        self.links.waiting = None;
        self.links.rest_at = None;
        self.links.rested = false;
        self.links.rest_task = None;
        if self.links.hover.take().is_some() {
            cx.notify();
        }
    }

    /// 按下、松开 Ctrl（见 [`modifiers_changed`]）：鼠标还在终端里的话重新看一下。
    fn ctrl_changed(&mut self, ctrl: bool, cx: &mut Context<Self>) {
        if let Some(position) = self.links.mouse_at
            && ctrl != self.links.ctrl
        {
            self.hover_link(position, ctrl, cx);
        }
    }

    /// 网格上 `position` 那里可能的链接，按先后（见 [`candidates`]），路径的话还有提示符里的目录。
    fn targets_at(&self, position: Point<Pixels>) -> Vec<Candidate> {
        let Some((point, _)) = self.grid_point(position) else {
            return Vec::new();
        };
        let Some(session) = self.session.as_ref() else {
            return Vec::new();
        };
        let term = session.term.lock();
        // 往上找提示符要看很多行：几个写法从同一行起的只找一次
        let mut dirs: HashMap<i32, Option<String>> = HashMap::new();
        candidates(&term, point, &self.links.rules)
            .into_iter()
            .map(|Found { pieces, target, .. }| {
                let start = GridPoint::new(GridLine(pieces[0].row), GridColumn(0));
                let dir = match target {
                    Target::Path { .. } => dirs
                        .entry(start.line.0)
                        .or_insert_with(|| prompt_dir_above(&term, start))
                        .clone(),
                    Target::Url(_) | Target::Rule { .. } => None,
                };
                Candidate {
                    pieces,
                    target,
                    dir,
                }
            })
            .collect()
    }

    /// 鼠标底下的链接：几个写法按先后看，路径问过不在的看下一个；有正在问的就先等它（问到了重新看）。
    fn link_under(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) -> Option<Hover> {
        for Candidate {
            pieces,
            target,
            dir,
        } in self.targets_at(position)
        {
            let mut plugin = SharedString::default();
            let open = match target {
                Target::Url(url) => Open::Url(url),
                Target::Rule { link, text, url } => {
                    plugin = fr_core::offers::by(&link).to_string().into();
                    rule_open(link, text, url)
                }
                Target::Path { path, line, col } => {
                    let at = line.map(|line| (line, col.unwrap_or(1)));
                    let key = ask_key(dir.as_deref(), &path);
                    match self.links.checked.get(&key) {
                        _ if self.links.asking.contains(&key) => {
                            self.links.waiting = Some((key, at));
                            return None;
                        }
                        Some(checked) if checked.at.elapsed() < CHECKED_FOR => {
                            match checked.found.clone() {
                                Some(found) => opening(found, at),
                                None => continue,
                            }
                        }
                        _ => {
                            let passive = !self.links.ctrl;
                            if self.check_path(path, dir, key.clone(), passive, cx) {
                                self.links.waiting = Some((key, at));
                                return None;
                            }
                            continue;
                        }
                    }
                }
            };
            return Some(Hover {
                pieces,
                soft: false,
                open,
                plugin,
            });
        }
        None
    }

    /// 路径 `raw` 可能指的几处，挨个问；还有问的时候用的通道。`dir` 是提示符里写的目录（见
    /// [`prompt_dir_above`]）。不知道开在哪个仓库、没有可问的写法时没有。
    ///
    /// 几种写法（git 改动里的 `a/`、`b/` 去掉）挨个按这些目录试：提示符里的目录；它在仓库里或者没有时，
    /// 再试终端开在的目录、仓库根。提示符里的目录在仓库外时只按它算：说的是那里的文件，仓库里同名的
    /// 不是它。
    fn places(
        &self,
        raw: &str,
        dir: Option<&str>,
        cx: &App,
    ) -> Option<(LinkBase, Option<Channel>, Vec<Place>)> {
        let base = self.links.base.clone()?;
        let channel = (base.channel)(cx);
        // 服务器上的 `~`：那台的主目录
        let home = match &channel {
            Some(Channel::Remote(conn)) => Some(conn.hello.home.clone()),
            _ => None,
        };
        let here = dir.and_then(|dir| {
            term_link::resolve_at(&base.root, dir, home.as_deref(), ".").map(|place| (dir, place))
        });
        let mut tries: Vec<Place> = Vec::new();
        let mut add = |place: Option<Place>| {
            if let Some(place) = place
                && !tries.contains(&place)
            {
                tries.push(place);
            }
        };
        for path in term_link::alternatives(raw) {
            if let Some((dir, _)) = &here {
                add(term_link::resolve_at(
                    &base.root,
                    dir,
                    home.as_deref(),
                    path,
                ));
            }
            if matches!(here, Some((_, Place::Outside(_)))) {
                continue;
            }
            let subs = match base.sub.is_empty() {
                true => vec![""],
                false => vec![base.sub.as_str(), ""],
            };
            for sub in subs {
                add(term_link::resolve(&base.root, sub, path));
            }
        }
        (!tries.is_empty()).then_some((base, channel, tries))
    }

    /// 记下问到的结果（`key` 见 [`ask_key`]）。
    fn remember(&mut self, raw: &str, dir: Option<&str>, key: &str, found: &Option<(Place, bool)>) {
        log::info!(
            "Terminal path {raw} (prompt directory {}): {}",
            dir.unwrap_or("none"),
            match found {
                Some((Place::Repo(path), _)) => format!("{path} in repository"),
                Some((Place::Outside(path), _)) => format!("{path} outside repository"),
                None => "not found".to_string(),
            }
        );
        self.links.checked.insert(
            key.to_string(),
            Checked {
                found: found.clone(),
                at: Instant::now(),
            },
        );
    }

    /// 问一下路径 `raw` 在不在，问到了重新看鼠标底下；单击时还在问的，问到了打开它；右键菜单等着的，
    /// 问到了重画菜单。`dir` 是提示符里的目录，`key` 是记结果用的名字。问不了时返回 false。
    ///
    /// `passive`：鼠标停着看的（没按 Ctrl）。这时不碰网络路径（`\\主机\共享`）：Windows 上看它在不在
    /// 会去连那台主机，可能把登录凭据发过去，终端里的输出又是谁都能写的。按着 Ctrl、右键菜单时才问。
    fn check_path(
        &mut self,
        raw: String,
        dir: Option<String>,
        key: String,
        passive: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((base, channel, mut tries)) = self.places(&raw, dir.as_deref(), cx) else {
            return false;
        };
        let before = tries.len();
        if passive {
            tries.retain(|place| !matches!(place, Place::Outside(path) if network_path(path)));
        }
        // 跳过了的没问：没问到不记成「不在」，按着 Ctrl 再看时照样去问
        let skipped = tries.len() != before;
        if tries.is_empty() {
            return false;
        }
        self.links.asking.insert(key.clone());
        cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            let mut found = None;
            for place in tries {
                let dir =
                    link_open::is_dir(channel.as_ref(), &base.root, base.local, &place, &executor)
                        .await;
                if let Some(dir) = dir {
                    found = Some((place, dir));
                    break;
                }
            }
            let (clicked, menu, missing) = this
                .update(cx, |this, cx| {
                    if found.is_some() || !skipped {
                        this.remember(&raw, dir.as_deref(), &key, &found);
                    }
                    this.links.asking.remove(&key);
                    if let Some(position) = this.links.mouse_at {
                        let ctrl = this.links.ctrl;
                        this.hover_link(position, ctrl, cx);
                    }
                    let menu = this.menu_answered(&key, &found, cx);
                    let mut missing = None;
                    let clicked = match this.links.pending.take_if(|pending| pending.key == key) {
                        Some(pending) => match found.clone() {
                            Some(found) => Some((opening(found, pending.at), pending.window)),
                            None if pending.missing.is_some() => {
                                missing = pending.missing.map(|path| (path, pending.window));
                                None
                            }
                            None => this.pending_next(pending, cx),
                        },
                        None => None,
                    };
                    (clicked, menu, missing)
                })
                .unwrap_or_default();
            if let Some((open, window)) = clicked {
                cx.update_window(window, |_, window, cx| {
                    this.update(cx, |this, cx| this.open_target(open, window, cx))
                })
                .ok();
            }
            if let Some((path, window)) = missing {
                cx.update_window(window, |_, window, cx| {
                    fr_ui::shell::report(Err(fr_core::tf!("未找到文件：{path}", path)), window, cx)
                })
                .ok();
            }
            if let Some((menu, window)) = menu {
                let view = this.clone();
                cx.update_window(window, |_, window, cx| {
                    menu.update(cx, |menu, cx| {
                        menu.rebuild(window, cx, |menu, window, cx| {
                            fill_menu(&view, menu, window, cx)
                        })
                    })
                })
                .ok();
            }
        })
        .detach();
        true
    }

    /// 按住 Ctrl 单击时等着的写法问到不在：接着看单击处排在它后面的写法（[`Pending::rest`]，不看
    /// 鼠标后来挪到的地方）。认出来的开它，还要问的接着等它，都不在的作罢。
    fn pending_next(
        &mut self,
        pending: Pending,
        cx: &mut Context<Self>,
    ) -> Option<(Open, AnyWindowHandle)> {
        let Pending {
            window, mut rest, ..
        } = pending;
        while !rest.is_empty() {
            let Candidate { target, dir, .. } = rest.remove(0);
            let (path, at) = match target {
                Target::Url(url) => return Some((Open::Url(url), window)),
                Target::Rule { link, text, url } => {
                    return Some((rule_open(link, text, url), window));
                }
                Target::Path { path, line, col } => {
                    (path, line.map(|line| (line, col.unwrap_or(1))))
                }
            };
            let key = ask_key(dir.as_deref(), &path);
            let known = (self.links.checked.get(&key))
                .filter(|checked| checked.at.elapsed() < CHECKED_FOR)
                .map(|checked| checked.found.clone());
            match known {
                _ if self.links.asking.contains(&key) => {}
                Some(Some(found)) => return Some((opening(found, at), window)),
                Some(None) => continue,
                None if self.check_path(path, dir, key.clone(), false, cx) => {}
                None => continue,
            }
            self.links.pending = Some(Pending {
                key,
                at,
                window,
                missing: None,
                rest,
            });
            return None;
        }
        None
    }

    /// 单击处 `position` 排在等着的 `key` 后面的写法（见 [`Pending::rest`]）。
    fn rest_after(&self, position: Point<Pixels>, key: &str) -> Vec<Candidate> {
        after_key(self.targets_at(position), key)
    }

    /// 本机的仓库：当场看路径 `raw` 在不在（右键菜单要马上列出来），结果记下。看不了（不是本机的
    /// 仓库、没有可问的写法）时是 None。
    fn check_now(&mut self, raw: &str, dir: Option<&str>, key: &str, cx: &App) -> Option<()> {
        let (base, _, tries) = self.places(raw, dir, cx)?;
        if !base.local {
            return None;
        }
        let found = tries.into_iter().find_map(|place| {
            let dir = match &place {
                Place::Repo(path) => fr_core::files::stat(&base.root, path)
                    .ok()
                    .filter(|stat| stat.exists)
                    .map(|stat| stat.dir),
                Place::Outside(path) => std::fs::metadata(path).ok().map(|meta| meta.is_dir()),
            };
            Some((place, dir?))
        });
        self.remember(raw, dir, key, &found);
        Some(())
    }

    /// 问到了 `key`：右键菜单正等着它的话换成问到的，返回要重画的菜单。
    fn menu_answered(
        &mut self,
        key: &str,
        found: &Option<(Place, bool)>,
        cx: &mut Context<Self>,
    ) -> Option<(Entity<PopupMenu>, AnyWindowHandle)> {
        let menu = self.links.menu.as_mut()?;
        let MenuState::Asking(asked, at) = &menu.state else {
            return None;
        };
        if asked != key {
            return None;
        }
        let at = *at;
        match found {
            Some(found) => menu.state = MenuState::Ready(opening(found.clone(), at)),
            // 不在：后面还有写法的接着看（程序换行接起来的不在，退回只看这一行的）
            None => {
                let rest = std::mem::take(&mut menu.rest);
                match self.menu_for(rest, cx) {
                    Some(next) => self.links.menu = Some(next),
                    None => {
                        if let Some(menu) = self.links.menu.as_mut() {
                            menu.state = MenuState::Missing;
                        }
                    }
                }
            }
        }
        cx.notify();
        let (view, window) = self.links.menu_view.clone()?;
        Some((view.upgrade()?, window))
    }

    /// 鼠标在终端里按下：按着 Ctrl 单击的是链接就打开，返回 true（不再选字、不报给程序）。
    pub(super) fn click_link(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // 又按了一下：前面那一下还在等的不开了；停着的提示收起来
        self.links.pending = None;
        self.hide_link_tip(cx);
        if !event.modifiers.control || event.click_count > 1 {
            return false;
        }
        self.hover_link(event.position, true, cx);
        if let Some(hover) = self.links.hover.clone() {
            self.open_target(hover.open, window, cx);
            return true;
        }
        // 那里的路径还在问：这一下先接住，问到了再开（见 `check_path`）
        let Some((key, at)) = self.links.waiting.clone() else {
            return false;
        };
        log::info!(
            "Ctrl-click: waiting for path lookup before opening {}",
            key.replace('\n', " ")
        );
        let rest = self.rest_after(event.position, &key);
        self.links.pending = Some(Pending {
            key,
            at,
            window: window.window_handle(),
            missing: None,
            rest,
        });
        true
    }

    /// 打开终端里的网址。主机上的终端打印的本地地址（localhost:3000 这类）在本机打开连的是本机，
    /// 交给端口转发（见 `port_forward`）：问过以后把主机上的端口转到本机再打开。
    fn open_url(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        let host = self
            .links
            .base
            .as_ref()
            .filter(|base| !base.local)
            .and_then(|base| base.server.clone());
        let loopback = fr_core::term_link::loopback(&url).is_some();
        match host {
            Some(host) if loopback => {
                fr_ui::hooks::with_app(cx, move |app, window, cx| {
                    fr_ui::port_forward::open(app, host, url, window, cx);
                });
            }
            None if loopback && self.links.ssh.is_some() => {
                cx.write_to_clipboard(ClipboardItem::new_string(url));
                let text = tr("已复制 SSH 主机上的地址。请在「端口转发」中添加转发后打开。");
                fr_ui::shell::report(Err(text.into()), window, cx);
            }
            _ => fr_ui::shell::report(fr_ui::shell::open_link(&url), window, cx),
        }
    }

    fn open_target(&mut self, open: Open, window: &mut Window, cx: &mut Context<Self>) {
        log::info!("Ctrl-clicked terminal link");
        self.menu_action(MenuAction::Link(open.action()), window, cx);
    }

    /// 终端开在这台电脑上（仓库外的路径是本机的）。
    fn links_local(&self) -> bool {
        self.links.base.as_ref().is_none_or(|base| base.local)
    }

    /// 主机上仓库外的路径：文件取一份副本用默认程序打开；目录（只有网络路径走到这里）打不开，复制路径
    /// 并说一声。
    fn open_remote_outside(
        &mut self,
        path: String,
        dir: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let channel = self.links.base.as_ref().and_then(|base| (base.channel)(cx));
        match (dir, channel, remote_split(&path)) {
            (false, Some(channel), Some((root, rel))) => {
                open_with::open_copy(channel, &root, &rel, window, cx)
            }
            (false, None, _) => {
                let text = tr("主机未连接，无法读取此文件。");
                fr_ui::shell::report(Err(text.into()), window, cx);
            }
            _ => {
                cx.write_to_clipboard(ClipboardItem::new_string(path));
                let text = tr("无法打开主机上的网络路径，已复制路径。");
                fr_ui::shell::report(Err(text.into()), window, cx);
            }
        }
    }

    /// 右键点在 `position`：那里是认得出的网址、路径就记下来，返回 true，外面那一层的右键菜单列它的
    /// 几项（见 [`fill_menu`]）。路径还没问过的：本机的当场看，主机上的先列「正在查找…」，问到了重画
    /// 菜单。问过了、不在的路径不算。
    pub(super) fn menu_at(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        self.links.menu = None;
        self.links.menu_view = None;
        self.hide_link_tip(cx);
        self.refresh_rules(cx);
        let mut rest = self.targets_at(position);
        rest.reverse();
        let Some(menu) = self.menu_for(rest, cx) else {
            return false;
        };
        log::info!(
            "Right-clicked terminal link: {}",
            middle_cut(&menu.shown, SHOWN_MAX)
        );
        self.links.menu = Some(menu);
        cx.notify();
        true
    }

    /// 链接菜单说哪个：`rest`（倒着放，最后一个先看）里第一个认得出的。路径没问过的本机的当场看，
    /// 主机上的去问、菜单先列「正在查找…」；问过了、不在的看下一个。都不算链接时是 None。
    fn menu_for(&mut self, mut rest: Vec<Candidate>, cx: &mut Context<Self>) -> Option<LinkMenu> {
        while let Some(Candidate {
            pieces,
            target,
            dir,
        }) = rest.pop()
        {
            let (shown, state) = match target {
                Target::Url(url) => (url.clone(), MenuState::Ready(Open::Url(url))),
                Target::Rule { link, text, url } => (
                    url.clone().unwrap_or_else(|| text.clone()),
                    MenuState::Ready(rule_open(link, text, url)),
                ),
                Target::Path { path, line, col } => {
                    let at = line.map(|line| (line, col.unwrap_or(1)));
                    let shown = match line {
                        Some(line) => format!("{path}:{line}"),
                        None => path.clone(),
                    };
                    let key = ask_key(dir.as_deref(), &path);
                    let fresh = self
                        .links
                        .checked
                        .get(&key)
                        .is_some_and(|checked| checked.at.elapsed() < CHECKED_FOR);
                    if !fresh
                        && !self.links.asking.contains(&key)
                        && self.check_now(&path, dir.as_deref(), &key, cx).is_none()
                        && !self.check_path(path.clone(), dir.clone(), key.clone(), false, cx)
                    {
                        continue;
                    }
                    let state = match self.links.checked.get(&key) {
                        _ if self.links.asking.contains(&key) => MenuState::Asking(key, at),
                        Some(Checked {
                            found: Some(found), ..
                        }) => MenuState::Ready(opening(found.clone(), at)),
                        _ => continue,
                    };
                    (shown, state)
                }
            };
            return Some(LinkMenu {
                pieces,
                shown,
                state,
                rest,
            });
        }
        None
    }

    /// 链接菜单里点了一项。
    fn menu_action(&mut self, action: MenuAction, window: &mut Window, cx: &mut Context<Self>) {
        let base = self.links.base.clone();
        let action = match action {
            MenuAction::Link(action) => action,
            MenuAction::Copy => return self.copy(cx),
            MenuAction::Paste => return self.paste(cx),
        };
        match action {
            LinkAction::Files { path, at, dir } => {
                cx.emit(TerminalEvent::OpenFile { path, at, dir })
            }
            LinkAction::Browser(path) => {
                if let Some(base) = &base {
                    let entry = RepoEntry {
                        server: base.server.clone(),
                        path: base.root.clone(),
                    };
                    let channel = (base.channel)(cx);
                    open_with::open_in_browser(&entry, channel, &path, window, cx);
                }
            }
            LinkAction::Default(path) => match &base {
                Some(base) if base.local => {
                    let full = open_with::full_path(&base.root, false, &path);
                    fr_ui::shell::open_file(&full, window, cx);
                }
                Some(base) => match (base.channel)(cx) {
                    Some(channel) => open_with::open_copy(channel, &base.root, &path, window, cx),
                    None => {
                        let text = tr("主机未连接，无法读取此文件。");
                        fr_ui::shell::report(Err(text.into()), window, cx);
                    }
                },
                None => {}
            },
            LinkAction::Url(url) => self.open_url(url, window, cx),
            LinkAction::Rule { link, text } => {
                plugin_links::open(&link, &text, &self.link_place(), window, cx)
            }
            LinkAction::OutsideFile(path) if !self.links_local() => {
                self.open_remote_outside(path, false, window, cx)
            }
            LinkAction::OutsideFile(path) => fr_ui::shell::open_file(&path, window, cx),
            LinkAction::OutsideDir(path) => {
                fr_ui::shell::report(fr_ui::shell::open_folder(&path), window, cx)
            }
            LinkAction::Reveal(path) => {
                fr_ui::shell::report(fr_ui::shell::reveal_in_explorer(&path), window, cx)
            }
            LinkAction::CopyText(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
        }
    }

    /// 停着的链接下面那个提示：「Ctrl+单击在文件页中打开 · 右键更多」，放在鼠标那一行下面。
    pub(super) fn link_tip(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let hover = self.links.hover.as_ref().filter(|hover| hover.soft)?;
        let mouse = self.links.mouse_at?;
        let what = match &hover.open {
            Open::Url(_) => tr("Ctrl+单击在浏览器中打开"),
            Open::Rule { .. } => tr("Ctrl+单击打开"),
            // 网络路径照系统的打开
            Open::Outside { path, dir, .. } if network_path(path) => match dir {
                true if cfg!(windows) => tr("Ctrl+单击在资源管理器中打开"),
                true => tr("Ctrl+单击在文件管理器中打开"),
                false => tr("Ctrl+单击用默认程序打开"),
            },
            Open::Repo { dir, .. } | Open::Outside { dir, .. } => match dir {
                true => tr("Ctrl+单击在文件页中显示"),
                false => tr("Ctrl+单击在文件页中打开"),
            },
        };
        // 程序要了鼠标（opencode）：右键归程序，按着 Shift 才是 Kuai 的
        let more = match self.mouse_mode(false) {
            Some(_) => tr("Shift+右键更多"),
            None => tr("右键更多"),
        };
        let text: SharedString = match hover.plugin.is_empty() {
            true => format!("{what} · {more}").into(),
            false => format!("{} · {what} · {more}", hover.plugin).into(),
        };
        let tip = match &self.links.tip {
            Some((shown, tip)) if *shown == text => tip.clone(),
            _ => {
                let tip = Tooltip::new(text.clone()).build(window, cx);
                let tip = fr_ui::floating::tracked(tip, cx);
                self.links.tip = Some((text, tip.clone()));
                tip
            }
        };
        let geometry = self.geometry.get();
        let cell = geometry.cell.height.max(px(1.));
        let row = ((mouse.y - geometry.origin.y) / cell).floor();
        // 界面库的提示框四周带 12px 的外边距（`m_3`），框本身要落在这一行下面 2px、鼠标左边 10px
        const MARGIN: Pixels = px(12.);
        let below = geometry.origin.y + cell * (row + 1.) + px(2.) - MARGIN;
        Some(
            deferred(
                anchored()
                    .position(point(mouse.x - px(10.) - MARGIN, below))
                    .snap_to_window_with_margin(px(8.))
                    .child(tip),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }
}

/// 插件加的链接单击时打开什么：写了网址的照网址，没写的交给插件。
fn rule_open(link: String, text: String, url: Option<String>) -> Open {
    match url {
        Some(url) => Open::Url(url),
        None => Open::Rule { link, text },
    }
}

/// 外面那一层的右键菜单打开时：记下这个菜单（路径问到了重画它），关了的时候忘掉右键点的链接；
/// 再按 [`fill_menu`] 列出各项。
pub(super) fn open_menu(
    view: &WeakEntity<TerminalView>,
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let opened = (cx.entity().downgrade(), window.window_handle());
    let closing = view.clone();
    cx.subscribe_self(move |_, _: &DismissEvent, cx| {
        closing
            .update(cx, |this, cx| {
                this.links.menu = None;
                this.links.menu_view = None;
                cx.notify();
            })
            .ok();
    })
    .detach();
    view.update(cx, |this, _| this.links.menu_view = Some(opened))
        .ok();
    fill_menu(view, menu, window, cx)
}

/// 终端的右键菜单：右键点在网址、路径上时，顶上一行是认出来的写法，下面是它能做的事（目录：在文件页
/// 中显示、在资源管理器中显示、复制路径；文件：在文件页中打开、在浏览器中打开（网页、SVG）、用默认程序
/// 打开、复制路径；网址：在浏览器中打开、复制链接）；最后都有复制、粘贴。别处（设置里选了菜单时）只有
/// 复制、粘贴。
pub(super) fn fill_menu(
    view: &WeakEntity<TerminalView>,
    menu: PopupMenu,
    _: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(this) = view.upgrade() else {
        return menu;
    };
    let (link, base, at, has_selection, alive) = {
        let this = this.read(cx);
        (
            this.links
                .menu
                .as_ref()
                .map(|menu| (menu.shown.clone(), menu.state.clone())),
            this.links.base.clone(),
            // SSH 会话里的不在这台主机上：不列插件的命令
            (this.links.ssh.is_none()).then(|| this.link_place()),
            this.selected_text().is_some(),
            this.is_alive(),
        )
    };
    let muted = cx.theme().muted_foreground;
    let act = |label: &'static str, action: MenuAction| {
        let view = view.clone();
        PopupMenuItem::new(label).on_click(move |_, window, cx| {
            view.update(cx, |this, cx| this.menu_action(action.clone(), window, cx))
                .ok();
        })
    };
    // 第一项（和按住 Ctrl 单击一样）：右边写着「Ctrl+单击」；交给插件的写哪个插件
    let first = |label: &'static str, action: MenuAction, trail: SharedString| {
        let view = view.clone();
        PopupMenuItem::element(move |_, _| {
            h_flex().w_full().gap(px(24.)).child(label).child(
                div()
                    .ml_auto()
                    .text_xs()
                    .text_color(muted)
                    .child(trail.clone()),
            )
        })
        .on_click(move |_, window, cx| {
            view.update(cx, |this, cx| this.menu_action(action.clone(), window, cx))
                .ok();
        })
    };
    let mut menu = menu;
    if let Some((shown, state)) = link {
        menu = menu.label(middle_cut(&shown, SHOWN_MAX)).separator();
        menu = match state {
            MenuState::Asking(..) => menu.item(PopupMenuItem::new(tr("正在查找…")).disabled(true)),
            MenuState::Missing => menu.item(PopupMenuItem::new(tr("未找到路径")).disabled(true)),
            MenuState::Ready(open) => {
                let base = base.as_ref().map(|base| (base.root.as_str(), base.local));
                let menu = link_open::items(menu, open.clone(), base, &|label, action, kind| {
                    let action = MenuAction::Link(action);
                    match kind {
                        Kind::First => first(label, action, tr("Ctrl+单击").into()),
                        Kind::Plugin(plugin) => first(label, action, plugin),
                        Kind::Plain => act(label, action),
                    }
                });
                match at {
                    Some(at) => link_open::plugin_items(menu, &open, base, &at, cx),
                    None => menu,
                }
            }
        };
        menu = menu.separator();
    }
    menu.item(act(tr("复制"), MenuAction::Copy).disabled(!has_selection))
        .item(act(tr("粘贴"), MenuAction::Paste).disabled(!alive))
}

/// 界面测试用。
#[cfg(feature = "test-support")]
impl TerminalView {
    /// 画面上最后一处 `text` 在窗口里的位置：第一个字的格子正中。
    pub fn place_of(&self, text: &str) -> Option<Point<Pixels>> {
        let term = self.session.as_ref()?.term.lock();
        let rows = Rows(&term);
        let (row, col) = (0..=*rows.rows().end()).rev().find_map(|row| {
            let line = rows.line(row);
            let line_text: String = line.cells.iter().map(|cell| cell.ch).collect();
            let at = line_text[..line_text.find(text)?].chars().count();
            Some((row, line.cells[at].col))
        })?;
        let geometry = self.geometry.get();
        Some(point(
            geometry.origin.x + geometry.cell.width * (col as f32 + 0.5),
            geometry.origin.y + geometry.cell.height * (row as f32 + 0.5),
        ))
    }

    /// 停着的链接的提示。
    pub fn link_said(&self) -> Option<SharedString> {
        self.links.tip.as_ref().map(|(text, _)| text.clone())
    }

    /// 鼠标底下的链接画的是哪种线：按着 Ctrl 的实线（鼠标是手形）是 true，停着的虚线是 false。
    pub fn link_solid(&self) -> Option<bool> {
        self.links.hover.as_ref().map(|hover| !hover.soft)
    }
}

#[cfg(test)]
mod tests {
    use super::Rules;
    use super::{Candidate, GridColumn, GridLine, GridPoint, Piece, Target, Term};
    use super::{after_key, ask_key, prompt_dir_above};
    use crate::terminal::{Grid, Proxy};
    use alacritty_terminal::grid::Dimensions as _;
    use alacritty_terminal::vte::ansi::Processor;

    fn term(cols: usize, rows: usize, output: &[u8]) -> Term<Proxy> {
        let (proxy, _rx) = Proxy::new();
        let mut term = Term::new(Default::default(), &Grid { cols, rows }, proxy);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, output);
        term
    }

    fn at(line: i32, col: usize) -> GridPoint {
        GridPoint::new(GridLine(line), GridColumn(col))
    }

    #[test]
    fn ctrl_单击等着的写法不在时只接着看单击处后面的写法() {
        let candidate = |raw: &str| Candidate {
            pieces: vec![Piece {
                row: 0,
                start: 0,
                end: 5,
            }],
            target: path(raw),
            dir: None,
        };
        let all = vec![
            candidate("a/b.rs:3"),
            candidate("b.rs:3"),
            candidate("b.rs"),
        ];
        let rest = after_key(all.clone(), &ask_key(None, "b.rs:3"));
        assert_eq!(rest.len(), 1);
        assert!(matches!(&rest[0].target, Target::Path { path, .. } if path == "b.rs"));
        assert!(
            after_key(all, &ask_key(None, "别处的")).is_empty(),
            "不是这里的不接着看"
        );
    }

    /// 那里可能的链接，按先后：从哪一格到哪一格、指向哪
    fn candidates(term: &Term<Proxy>, point: GridPoint) -> Vec<(GridPoint, GridPoint, Target)> {
        let found = super::candidates(term, point, &Rules::none()).into_iter();
        found
            .map(|link| {
                let (first, last) = (link.pieces[0], link.pieces[link.pieces.len() - 1]);
                let (start, end) = (at(first.row, first.start), at(last.row, last.end));
                (start, end, link.target)
            })
            .collect()
    }

    /// 排在最前面的那个写法
    fn find(term: &Term<Proxy>, point: GridPoint) -> Option<(GridPoint, GridPoint, Target)> {
        candidates(term, point).into_iter().next()
    }

    fn path(path: &str) -> Target {
        Target::Path {
            path: path.into(),
            line: None,
            col: None,
        }
    }

    #[test]
    fn 程序自己换行的长路径接起来() {
        // Claude Code 的回复：路径写到行尾就断开，下一行按段落缩进两格接着写（中间是 `\r\n`，没有
        // 终端的折行标记）。30 列：两行都正好写满
        let first = r"  open C:\work\kuai\docs\desig";
        assert_eq!(first.len(), 30);
        let output = format!("{first}\r\n  n\\terminal-launcher.html. ok");
        let t = term(30, 4, output.as_bytes());
        let joined = r"C:\work\kuai\docs\design\terminal-launcher.html";
        // 鼠标在前一截、后一截都一样；句末的点不算
        for point in [at(0, 10), at(0, 29), at(1, 2), at(1, 20)] {
            let found = candidates(&t, point);
            assert_eq!(found[0], (at(0, 7), at(1, 25), path(joined)), "{point:?}");
        }
        // 接起来的问过不在时退回只看这一行的
        assert_eq!(
            candidates(&t, at(0, 10))[1],
            (at(0, 7), at(0, 29), path(r"C:\work\kuai\docs\desig"))
        );
        // 后面的字、缩进上没有
        assert!(find(&t, at(1, 28)).is_none());
        assert!(find(&t, at(1, 0)).is_none());

        // 接三行：中间一行整行都是路径
        let long = term(
            20,
            5,
            b"  see src/aaaaaaaaaa\r\n  bbbbbbbbbbbbbbbbbb\r\n  cc.rs:12 ok",
        );
        for point in [at(0, 8), at(1, 9), at(2, 3)] {
            let (start, end, target) = find(&long, point).expect("link");
            assert_eq!((start, end), (at(0, 6), at(2, 9)), "{point:?}");
            assert_eq!(
                target,
                Target::Path {
                    path: "src/aaaaaaaaaabbbbbbbbbbbbbbbbbbcc.rs".into(),
                    line: Some(12),
                    col: None,
                }
            );
        }
    }

    #[test]
    fn 没写满的行不接_写满的退回只看这一行() {
        // 行尾留着空：下一行的字不是接着写的
        let short = term(30, 3, b"  see src/main.rs\r\n  for details");
        assert_eq!(
            candidates(&short, at(0, 8)),
            vec![(at(0, 6), at(0, 16), path("src/main.rs"))]
        );
        // 正好写满、下一个词换到了下一行：先试接起来的，查不到再用这一行的
        let first = "  see this file: src/main.rs";
        let full = term(
            first.len(),
            3,
            format!("{first}\r\n  for details").as_bytes(),
        );
        let found = candidates(&full, at(0, 20));
        assert_eq!(found.len(), 2);
        assert_eq!(found[1], (at(0, 17), at(0, 27), path("src/main.rs")));
    }

    #[test]
    fn 程序换行的网址_一行放不下的才接() {
        let first = "  see https://example.com/docs/ver";
        let wrapped = term(
            first.len(),
            3,
            format!("{first}\r\n  sion/guide.html for more").as_bytes(),
        );
        let (start, end, target) = find(&wrapped, at(1, 4)).expect("link");
        assert_eq!((start, end), (at(0, 6), at(1, 16)));
        assert_eq!(
            target,
            Target::Url("https://example.com/docs/version/guide.html".into())
        );
        // 接起来一行放得下：是另一个词换到了下一行
        let first = "  see https://example.com/docs";
        let plain = term(first.len(), 3, format!("{first}\r\n  for more").as_bytes());
        assert_eq!(
            candidates(&plain, at(0, 10)),
            vec![(
                at(0, 6),
                at(0, 29),
                Target::Url("https://example.com/docs".into())
            )]
        );
    }

    #[test]
    fn 宽度改过以后_按原来的宽度折的路径照样接() {
        // 手机看着时 30 列写的：路径写到第 30 列断开。之后改回 60 列，这几行到不了现在的右边
        let first = r"  C:\work\kuai\docs\design\ssh";
        assert_eq!(first.len(), 30);
        let output =
            format!("● Opened all pages and checked\r\n\r\n{first}\r\n  -sync\\v2.html\r\n");
        let mut t = term(30, 6, output.as_bytes());
        t.resize(Grid { cols: 60, rows: 6 });
        let joined = r"C:\work\kuai\docs\design\ssh-sync\v2.html";
        for point in [at(2, 5), at(2, 29), at(3, 2), at(3, 10)] {
            let found = candidates(&t, point);
            assert_eq!(found[0], (at(2, 2), at(3, 14), path(joined)), "{point:?}");
        }
        // 接起来的问过不在时退回只看这一行的
        assert_eq!(
            candidates(&t, at(2, 5))[1],
            (at(2, 2), at(2, 29), path(r"C:\work\kuai\docs\design\ssh"))
        );

        // 上面有更宽的行：没写到当时的头，不接
        let wide = format!("{}\r\n{first}\r\n  -sync\\v2.html", "x".repeat(50));
        let t = term(60, 4, wide.as_bytes());
        assert_eq!(
            candidates(&t, at(1, 5)),
            vec![(at(1, 2), at(1, 29), path(r"C:\work\kuai\docs\design\ssh"))]
        );

        // 网址不问在不在：只认写到终端最右边的
        let first = "  see https://example.com/docs/ver";
        let output = format!("{}\r\n{first}\r\n  sion/guide.html", "y".repeat(34));
        let mut t = term(first.len(), 4, output.as_bytes());
        t.resize(Grid { cols: 60, rows: 4 });
        assert_eq!(
            candidates(&t, at(1, 10)),
            vec![(
                at(1, 6),
                at(1, 33),
                Target::Url("https://example.com/docs/ver".into())
            )]
        );
    }

    #[test]
    fn 表格格子里折成几行的路径_每一截上都认整条() {
        let rows = [
            "├────────────────────────┼──────────────┤",
            "│ (C:/work/kuai/资料/des │ 见 README.md │",
            "│ ign/table-links/dir-10 │              │",
            "│ .html)                 │ notes.md     │",
            "└────────────────────────┴──────────────┘",
        ];
        let joined = path("C:/work/kuai/资料/design/table-links/dir-10.html");
        let mut t = term(44, 6, rows.join("\r\n").as_bytes());
        let none = Rules::none();
        let first = |t: &Term<Proxy>, point| super::candidates(t, point, &none).into_iter().next();
        let piece = |row, start, end| Piece { row, start, end };
        let pieces = [piece(1, 3, 23), piece(2, 2, 23), piece(3, 2, 6)];
        for point in [at(1, 3), at(1, 17), at(2, 2), at(2, 23), at(3, 4)] {
            let link = first(&t, point).expect("link");
            assert_eq!(link.target, joined, "{point:?}");
            assert_eq!(link.pieces, pieces, "{point:?}");
        }
        // 接起来的问过不在时退回只看这一行的
        assert_eq!(
            candidates(&t, at(2, 5))[1],
            (at(2, 2), at(2, 23), path("ign/table-links/dir-10"))
        );
        // 右括号、竖线、旁边的列
        for point in [at(3, 7), at(2, 0), at(2, 25), at(2, 30)] {
            assert!(first(&t, point).is_none(), "{point:?}");
        }
        for (point, target) in [(at(1, 32), "README.md"), (at(3, 28), "notes.md")] {
            assert_eq!(first(&t, point).map(|link| link.target), Some(path(target)));
        }

        // 窗口改窄，表格的一行折成了几行：照样认整条，占的格子一样多
        t.resize(Grid { cols: 20, rows: 6 });
        let top = t.grid().topmost_line().0;
        let cells = (top..6).flat_map(|row| (0..20).map(move |col| at(row, col)));
        let on: Vec<GridPoint> = cells
            .filter(|point| first(&t, *point).is_some_and(|link| link.target == joined))
            .collect();
        let mut lines: Vec<i32> = on.iter().map(|point| point.line.0).collect();
        lines.dedup();
        assert_eq!((lines.len(), on.len()), (5, 21 + 22 + 5));
    }

    #[test]
    fn 折到下一行的路径整个认() {
        // 20 列：`see crates/fr-core/s` | `rc/lib.rs:12 ok`
        let term = term(20, 5, b"see crates/fr-core/src/lib.rs:12 ok");
        let (start, end, target) = find(&term, at(1, 3)).expect("link");
        assert_eq!((start, end), (at(0, 4), at(1, 11)));
        assert_eq!(
            target,
            Target::Path {
                path: "crates/fr-core/src/lib.rs".into(),
                line: Some(12),
                col: None,
            }
        );
        // 空白上没有
        assert!(find(&term, at(0, 3)).is_none());
    }

    #[test]
    fn 往上找提示符里的目录() {
        // 3 行高：前三行进了历史
        let ps = term(
            40,
            3,
            b"PS C:\\repo> ls\r\nmain.rs\r\nPS C:\\repo> cd src\\deep\r\n\
              PS C:\\repo\\src\\deep> cat util.rs\r\nutil.rs:2 fn x\r\nok",
        );
        let dir = |line, col| prompt_dir_above(&ps, at(line, col));
        assert_eq!(dir(1, 0).as_deref(), Some("C:\\repo\\src\\deep"));
        // 提示符那一行自己
        assert_eq!(dir(0, 25).as_deref(), Some("C:\\repo\\src\\deep"));
        // `cd` 之前的输出按当时的目录
        assert_eq!(dir(-2, 0).as_deref(), Some("C:\\repo"));

        // 折成两行的提示符
        let wrapped = term(20, 4, b"PS C:\\a\\bbbbbbbbbbbbbbbbbb> x\r\nf.rs");
        assert_eq!(
            prompt_dir_above(&wrapped, at(2, 0)).as_deref(),
            Some("C:\\a\\bbbbbbbbbbbbbbbbbb")
        );

        // bash
        let bash = term(
            40,
            4,
            b"root@dev:/data/repo# cd src\r\nroot@dev:/data/repo/src# cat a\r\nx.rs",
        );
        assert_eq!(
            prompt_dir_above(&bash, at(2, 0)).as_deref(),
            Some("/data/repo/src")
        );

        // 上面没有提示符
        let plain = term(20, 3, b"a\r\nb@c d\r\ne");
        assert_eq!(prompt_dir_above(&plain, at(2, 0)), None);
    }

    #[test]
    fn 括号里的绝对路径被程序折成几行() {
        let term = term(
            60,
            6,
            b"see label (/C:/repo/crates/fr-app/src/\r\n  terminal/\r\n  links.rs:826:5) after",
        );
        for point in [at(0, 11), at(1, 3), at(2, 10)] {
            let (start, end, target) = find(&term, point).expect("link");
            assert_eq!((start, end), (at(0, 11), at(2, 15)));
            assert_eq!(
                target,
                Target::Path {
                    path: "/C:/repo/crates/fr-app/src/terminal/links.rs".into(),
                    line: Some(826),
                    col: Some(5),
                }
            );
        }
        assert!(find(&term, at(1, 1)).is_none());
    }

    #[test]
    fn 路径里成对的括号连着认_不在再按括号断开的() {
        let term = term(60, 4, r"PDF: C:\d\教程（新版）.pdf ok".as_bytes());
        // 中文占两格：「程」在第 12 格，最后的 f 在第 25 格
        for point in [at(0, 8), at(0, 17)] {
            let found = candidates(&term, point);
            assert_eq!(
                found[0],
                (at(0, 5), at(0, 25), path(r"C:\d\教程（新版）.pdf")),
                "{point:?}"
            );
        }
        assert_eq!(
            candidates(&term, at(0, 8))[1],
            (at(0, 5), at(0, 12), path(r"C:\d\教程"))
        );
    }

    #[test]
    fn 分开输出的路径各自识别() {
        let term = term(60, 6, b"see (/C:/repo/src/)\r\n  links.rs:826) after");
        let (start, end, target) = find(&term, at(1, 5)).expect("link");
        assert_eq!((start, end), (at(1, 2), at(1, 13)));
        assert_eq!(
            target,
            Target::Path {
                path: "links.rs".into(),
                line: Some(826),
                col: None,
            }
        );
    }

    #[test]
    fn opencode_的顶格续行和满宽排版都能接成路径() {
        let head = "Probe file (/C:/repo/opencode-";
        let tail = "mini/src/probe.rs:2:3)";
        let indented = format!("     {tail}");
        let output = [
            format!("{head}\r\n{tail}"),
            format!("{head:60}{indented:60}other output"),
        ];
        for output in output {
            let term = term(60, 6, output.as_bytes());
            for point in [at(0, 16), at(1, 10)] {
                let (start, end, target) = find(&term, point).expect("link");
                assert_eq!((start, end.line.0), (at(0, 12), 1));
                assert_eq!(
                    target,
                    Target::Path {
                        path: "/C:/repo/opencode-mini/src/probe.rs".into(),
                        line: Some(2),
                        col: Some(3),
                    }
                );
            }
        }
    }

    #[test]
    fn 程序写的超链接() {
        let term = term(
            30,
            3,
            b"x \x1b]8;;https://example.com/a\x1b\\link\x1b]8;;\x1b\\ y",
        );
        let (start, end, target) = find(&term, at(0, 3)).expect("link");
        assert_eq!((start, end), (at(0, 2), at(0, 5)));
        assert_eq!(target, Target::Url("https://example.com/a".into()));
    }

    #[test]
    fn claude_code_的_markdown_链接_相对路径在前_屏幕上的字在后() {
        // 链接写的路径和屏幕上的字不一样：先认链接的，不在时再按字认
        let term = term(
            60,
            3,
            b"- \x1b]8;;plugins/wms/actions/x.ts#L7\x07actions/x.ts\x1b]8;;\x07: ok",
        );
        let all = candidates(&term, at(0, 4));
        assert_eq!(
            all.iter().map(|(_, _, t)| t.clone()).collect::<Vec<_>>(),
            vec![
                Target::Path {
                    path: "plugins/wms/actions/x.ts".into(),
                    line: Some(7),
                    col: None,
                },
                path("actions/x.ts"),
            ]
        );
        assert_eq!((all[0].0, all[0].1), (at(0, 2), at(0, 13)));
        // 不认的协议：只按字认
        let term = self::term(40, 3, b"\x1b]8;;mailto:a@b.c\x07see docs/a.md\x1b]8;;\x07");
        assert_eq!(find(&term, at(0, 6)).map(|l| l.2), Some(path("docs/a.md")));
    }
}
