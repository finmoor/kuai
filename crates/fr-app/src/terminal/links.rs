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
//! - 仓库外的本机文件、目录：用系统给它设的默认程序打开、在资源管理器里打开。主机上仓库外的文件
//!   （`/tmp/build.log` 这类日志）：取一份副本用默认程序打开（只读，改了不回写）；目录只能复制路径。
//! - 主机上的终端打印的本地地址（`http://localhost:3000`）：问过以后经 SSH 转发到本机再打开（见
//!   `port_forward`）。
//!
//! 认字的规则在 `fr_core::term_link`。路径要真的在（问一下仓库通道或者本机的文件系统）才算链接，
//! 问过的记一会儿：鼠标挪来挪去不用每次都问。

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use alacritty_terminal::grid::Dimensions as _;
use alacritty_terminal::index::{Column as GridColumn, Line as GridLine, Point as GridPoint};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::Flags;
use fr_channel::Channel;
use fr_core::i18n::tr;
use fr_core::term_link::{self, Place, Target};
use fr_core::term_text;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{Proxy, TerminalEvent, TerminalView};
use crate::open_with;
use crate::settings::RepoEntry;

/// 问过的路径在不在，记这么久
const CHECKED_FOR: Duration = Duration::from_secs(5);
/// 没按 Ctrl 时鼠标在网址、路径上停这么久，画虚线、出提示。扫过去不出（停下来才问主机路径在不在）
pub(super) const REST: Duration = Duration::from_millis(500);
/// 菜单顶上那一行的路径最多显示这么多个字，长的把中间省掉
const SHOWN_MAX: usize = 60;
/// 找提示符时往上最多看这么多行
const PROMPT_SCAN: i32 = 5000;
/// 程序主动折行时，只在鼠标所在行附近找括号里的路径。
const PATH_WRAP_ROWS: i32 = 8;
/// 程序自己换行（见 [`hard_wrapped`]）：一行最后一个字离右边不超过这么多格，才算写到了头
const EDGE_SLACK: usize = 2;
/// 程序自己换行的一段最多接这么多行
const HARD_WRAP_ROWS: usize = 8;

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

/// 主机上的绝对路径拆成仓库通道要的（根、相对根的路径）：`/tmp/a.log` → (`/`, `tmp/a.log`)，
/// Windows 主机的 `C:\logs\a.log` → (`C:/`, `logs/a.log`)。不是绝对路径的没有。
fn remote_split(path: &str) -> Option<(String, String)> {
    let path = path.replace('\\', "/");
    if let Some(rest) = path.strip_prefix('/') {
        return Some(("/".to_string(), rest.to_string()));
    }
    let bytes = path.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/' {
        return Some((path[..3].to_string(), path[3..].to_string()));
    }
    None
}

/// 现拿仓库通道（见 [`LinkBase::channel`]）。
pub type ChannelNow = Rc<dyn Fn(&App) -> Option<Channel>>;

/// 鼠标底下的链接：从哪一格到哪一格（含），单击时打开什么。
#[derive(Clone, PartialEq)]
pub(super) struct Hover {
    pub start: GridPoint,
    pub end: GridPoint,
    /// 没按 Ctrl、停够了显示的：画虚线、出提示，单击不打开
    pub soft: bool,
    open: Open,
}

/// 网格上的一段：从哪一格到哪一格（含）。
pub(super) type Span = (GridPoint, GridPoint);

/// 鼠标那里可能的一个链接（见 [`candidates`]）：从哪一格到哪一格（含）、指向哪；路径的话还有提示符里
/// 的目录（见 [`prompt_dir_above`]）。
#[derive(Clone)]
struct Candidate {
    start: GridPoint,
    end: GridPoint,
    target: Target,
    dir: Option<String>,
}

/// 右键点在网址、路径上：菜单列它的几项（见 [`fill_menu`]）。
pub(super) struct LinkMenu {
    pub start: GridPoint,
    pub end: GridPoint,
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
    /// 在文件页中打开、显示仓库里的路径
    Files {
        path: String,
        at: Option<(u32, u32)>,
        dir: bool,
    },
    /// 仓库里的网页在浏览器中打开
    Browser(String),
    /// 仓库里的文件用默认程序打开
    Default(String),
    Url(String),
    /// 仓库外的本机文件用默认程序打开、目录在资源管理器里打开
    OutsideFile(String),
    OutsideDir(String),
    /// 在资源管理器中显示（本机的完整路径）
    Reveal(String),
    CopyText(String),
    Copy,
    Paste,
}

#[derive(Clone, PartialEq)]
enum Open {
    Url(String),
    /// 仓库里的文件、目录（相对仓库根）
    Repo {
        path: String,
        at: Option<(u32, u32)>,
        dir: bool,
    },
    /// 仓库外的本机文件、目录（绝对路径）
    Outside {
        path: String,
        dir: bool,
    },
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
}

/// 链接这一块的状态（[`TerminalView`] 里的 `links`）。
#[derive(Default)]
pub(super) struct LinkUi {
    /// 终端开在哪个仓库：认路径用；没有就只认网址
    base: Option<LinkBase>,
    /// 鼠标底下的链接：按着 Ctrl 的画下划线，单击打开；没按 Ctrl、停够了的画虚线、出提示
    pub hover: Option<Hover>,
    /// 鼠标最后在终端里的哪里（离开了是 None）、那时按着 Ctrl 没有：按下、松开 Ctrl 时重新看
    pub mouse_at: Option<Point<Pixels>>,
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
    pub menu: Option<LinkMenu>,
    /// 开着的链接菜单：路径问到了以后重画它
    menu_view: Option<(WeakEntity<PopupMenu>, AnyWindowHandle)>,
    /// 提示：文字、做好的提示框（文字变了才重做）
    tip: Option<(SharedString, AnyView)>,
}

impl LinkUi {
    /// 画实线、画虚线的各是哪一段：按着 Ctrl 指着的、右键菜单说的画实线，没按 Ctrl 停着的画虚线。
    pub(super) fn lines(&self) -> (Option<Span>, Option<Span>) {
        let menu = self.menu.as_ref().map(|menu| (menu.start, menu.end));
        match &self.hover {
            Some(hover) if hover.soft => (menu, Some((hover.start, hover.end))),
            Some(hover) => (Some((hover.start, hover.end)), None),
            None => (menu, None),
        }
    }

    /// 鼠标变成手形：按着 Ctrl 指着链接。
    pub(super) fn pointer(&self) -> bool {
        self.hover.as_ref().is_some_and(|hover| !hover.soft)
    }
}

/// 终端一行里的字和对应的格子，略过宽字的后半格和换行时留在行尾的占位格。
fn line_cells(term: &Term<Proxy>, line: i32) -> impl Iterator<Item = (char, GridPoint)> + '_ {
    let grid = term.grid();
    let cols = grid.columns();
    let row = &grid[GridLine(line)];
    let last = &row[GridColumn(cols - 1)];
    let padded = last.flags.contains(Flags::WRAPLINE)
        && line + 1 < grid.screen_lines() as i32
        && term_text::padded(
            last.c,
            grid[GridLine(line + 1)][GridColumn(0)]
                .flags
                .contains(Flags::WIDE_CHAR),
        );
    (0..cols).filter_map(move |col| {
        let cell = &row[GridColumn(col)];
        if cell
            .flags
            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            || (padded && col == cols - 1)
        {
            return None;
        }
        Some((cell.c, GridPoint::new(GridLine(line), GridColumn(col))))
    })
}

/// 网格上 `point` 所在的那一行，连同写满折下去的前后几行。
fn line_at(term: &Term<Proxy>, point: GridPoint) -> (Vec<char>, Vec<GridPoint>) {
    let grid = term.grid();
    let (cols, top) = (grid.columns(), -(grid.history_size() as i32));
    let bottom = grid.screen_lines() as i32 - 1;
    let wraps = |line: i32| {
        grid[GridLine(line)][GridColumn(cols - 1)]
            .flags
            .contains(Flags::WRAPLINE)
    };
    // 很长的一段（一大段没换行的输出）只看鼠标前后几屏
    let (mut first, mut last) = (point.line.0, point.line.0);
    while first > top && wraps(first - 1) && point.line.0 - first < 50 {
        first -= 1;
    }
    while last < bottom && wraps(last) && last - point.line.0 < 50 {
        last += 1;
    }
    (first..=last)
        .flat_map(|line| line_cells(term, line))
        .unzip()
}

/// 问一个路径时记的名字：提示符里的目录（没有是空的）和路径的写法。
fn ask_key(dir: Option<&str>, raw: &str) -> String {
    format!("{}\n{raw}", dir.unwrap_or(""))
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
        if head.starts_with("PS ") || head.contains('@') {
            let (chars, _) = line_at(term, GridPoint::new(GridLine(line), GridColumn(0)));
            let text: String = chars.into_iter().collect();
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

/// 括号里的一段路径，到右括号或行尾为止；折行之间的空白是程序排版留的。
fn path_part(chars: &[char], start: usize) -> Option<(Range<usize>, bool)> {
    let end = start
        + chars[start..]
            .iter()
            .take_while(|&&ch| ch != ')' && !ch.is_whitespace())
            .count();
    let closed = chars.get(end) == Some(&')');
    (end > start && (closed || chars[end..].iter().all(|ch| ch.is_whitespace())))
        .then_some((start..end, closed))
}

fn wrapped_path_start(chars: &[char]) -> Option<Range<usize>> {
    let open = chars.windows(2).rposition(|pair| pair == ['(', '/'])?;
    let (part, closed) = path_part(chars, open + 1)?;
    (!closed).then_some(part)
}

fn wrapped_path_continuation(chars: &[char]) -> Option<(Range<usize>, bool)> {
    let start = chars.iter().position(|ch| !ch.is_whitespace())?;
    path_part(chars, start)
}

/// Codex 和 OpenCode 会把 `标签 (/C:/…/文件:行)` 里的路径拆到后几行。
/// 按网格行找闭合的路径。OpenCode mini 的续行可能顶格，默认界面填满的行也可能带折行标记。
fn wrapped_path_at(term: &Term<Proxy>, point: GridPoint) -> Option<(GridPoint, GridPoint, Target)> {
    let (chars, cells): (Vec<_>, Vec<_>) = line_cells(term, point.line.0).unzip();
    let at = cells.iter().position(|&cell| cell == point)?;
    if !wrapped_path_start(&chars).is_some_and(|part| part.contains(&at))
        && !wrapped_path_continuation(&chars).is_some_and(|(part, _)| part.contains(&at))
    {
        return None;
    }

    let grid = term.grid();
    let first = (point.line.0 - PATH_WRAP_ROWS).max(-(grid.history_size() as i32));
    let last = (point.line.0 + PATH_WRAP_ROWS).min(grid.screen_lines() as i32 - 1);
    let mut candidate: Option<(GridPoint, String)> = None;
    for row in first..=last {
        let (chars, cells): (Vec<_>, Vec<_>) = line_cells(term, row).unzip();
        if let Some((start, mut path)) = candidate.take()
            && let Some((part, closed)) = wrapped_path_continuation(&chars)
        {
            let end = cells[part.end - 1];
            path.extend(&chars[part]);
            if !closed {
                candidate = Some((start, path));
                continue;
            }
            if start <= point
                && point <= end
                && let Some(link) = term_link::link_at(&path, 0)
                && link.span == (0..path.chars().count())
                && matches!(link.target, Target::Path { .. })
            {
                return Some((start, end, link.target));
            }
        }
        if let Some(part) = wrapped_path_start(&chars) {
            let start = cells[part.start];
            if start <= point {
                candidate = Some((start, chars[part].iter().collect()));
            }
        }
    }
    None
}

/// 网址里常见、普通的词里少见的字：程序换行接上的一截像不像网址的一部分（见 [`hard_wrapped`]）。
fn urlish(c: char) -> bool {
    matches!(
        c,
        '/' | '.' | '?' | '=' | '&' | '#' | '%' | '-' | '_' | '~' | '+' | ':'
    )
}

/// 程序自己换行接着写的一段：Claude Code 这类自己排版的程序把放不下的长路径、长网址直接断到下一行，
/// 下一行还按段落缩进，行尾没有终端的折行标记，[`line_at`] 接不起来。一行最后一段字写到了最右边
/// （离右边不超过 [`EDGE_SLACK`] 格）、下一行去掉开头的空白紧接着又是一段字，就当成同一段接起来，
/// 最多接 [`HARD_WRAP_ROWS`] 行。鼠标那里的链接没有跨行时是 None。
///
/// 也会接错：一行字正好写满、路径后面的词换到了下一行。路径要问过在不在才算，接错的查不到，退回只看
/// 这一行的（见 [`candidates`]）；网址不问，所以每处接口都要像网址里的（前一截以 `/`、`.` 这些结尾，
/// 或者后一截里有）才接。
fn hard_wrapped(term: &Term<Proxy>, point: GridPoint) -> Option<(GridPoint, GridPoint, Target)> {
    let grid = term.grid();
    let cols = grid.columns();
    let (top, bottom) = (
        -(grid.history_size() as i32),
        grid.screen_lines() as i32 - 1,
    );
    // 终端自己折的行由 `line_at` 接，这里不管
    let soft = |line: i32| {
        grid[GridLine(line)][GridColumn(cols - 1)]
            .flags
            .contains(Flags::WRAPLINE)
    };
    let row = |line: i32| -> (Vec<char>, Vec<GridPoint>) { line_cells(term, line).unzip() };
    let is_path = |c: &char| term_link::path_char(*c);
    // 这一行最后一段字，写到了最右边才算
    let tail = |chars: &[char], cells: &[GridPoint]| {
        let end = chars.iter().rposition(|c| !c.is_whitespace())? + 1;
        if cells[end - 1].column.0 + 1 + EDGE_SLACK < cols {
            return None;
        }
        let start = end - chars[..end].iter().rev().take_while(|c| is_path(c)).count();
        (start < end).then_some(start..end)
    };
    // 这一行开头的一段字（去掉缩进）
    let head = |chars: &[char]| {
        let start = chars.iter().position(|c| !c.is_whitespace())?;
        let len = chars[start..].iter().take_while(|c| is_path(c)).count();
        (len > 0).then_some(start..start + len)
    };
    let url_join = |before: &[char], after: &[char]| {
        before.last().is_some_and(|&c| urlish(c)) || after.iter().any(|&c| urlish(c))
    };

    let (chars, cells) = row(point.line.0);
    let at = cells.iter().position(|cell| *cell == point)?;
    if !is_path(&chars[at]) {
        return None;
    }
    let start = at - chars[..at].iter().rev().take_while(|c| is_path(c)).count();
    let end = at + chars[at..].iter().take_while(|c| is_path(c)).count();
    let mut text: Vec<char> = chars[start..end].to_vec();
    let mut places: Vec<GridPoint> = cells[start..end].to_vec();
    // 鼠标那一格在接起来的字里是第几个
    let mut index = at - start;
    let (mut joins, mut url_ok) = (0, true);
    // 往上接：鼠标那一段在行首（前面只有缩进），上一行最后一段写到了最右边
    let (mut line, mut at_head) = (
        point.line.0,
        chars[..start].iter().all(|c| c.is_whitespace()),
    );
    while at_head && line > top && joins < HARD_WRAP_ROWS && !soft(line - 1) {
        let (above, above_cells) = row(line - 1);
        let Some(piece) = tail(&above, &above_cells) else {
            break;
        };
        url_ok &= url_join(&above[piece.clone()], &text);
        index += piece.len();
        text.splice(0..0, above[piece.clone()].iter().copied());
        places.splice(0..0, above_cells[piece.clone()].iter().copied());
        at_head = above[..piece.start].iter().all(|c| c.is_whitespace());
        line -= 1;
        joins += 1;
    }
    // 往下接：鼠标那一段写到了最右边，下一行开头接着一段
    let mut line = point.line.0;
    let mut at_edge = tail(&chars, &cells).is_some_and(|piece| piece.end == end);
    while at_edge && line < bottom && joins < HARD_WRAP_ROWS && !soft(line) {
        let (below, below_cells) = row(line + 1);
        let Some(piece) = head(&below) else {
            break;
        };
        url_ok &= url_join(&text, &below[piece.clone()]);
        text.extend_from_slice(&below[piece.clone()]);
        places.extend_from_slice(&below_cells[piece.clone()]);
        // 下一行整行就是这一段、又写到了头：再往下接
        at_edge = tail(&below, &below_cells).is_some_and(|whole| whole == piece);
        line += 1;
        joins += 1;
    }
    if joins == 0 {
        return None;
    }
    let joined: String = text.iter().collect();
    let link = term_link::link_at(&joined, index)?;
    let (first, last) = (places[link.span.start], places[link.span.end - 1]);
    // 认出来的没跨行（行尾的标点去掉以后只剩这一行的）：和只看这一行的一样
    if first.line == last.line || (matches!(link.target, Target::Url(_)) && !url_ok) {
        return None;
    }
    Some((first, last, link.target))
}

/// 网格上 `point` 那里可能的链接，按先后：从哪一格到哪一格、指向哪。程序用 OSC 8 写的超链接、Codex
/// 和 OpenCode 括号里折开的路径各只有一个；程序自己换行接起来的（见 [`hard_wrapped`]）排在只看这一行
/// 的前面，路径问过不在再看下一个（见 [`TerminalView::link_under`]）。
fn candidates(term: &Term<Proxy>, point: GridPoint) -> Vec<(GridPoint, GridPoint, Target)> {
    let (chars, cells) = line_at(term, point);
    // 宽字的后半格：算前半格那个字
    let Some(at) = cells.iter().position(|cell| *cell == point).or_else(|| {
        let left = GridPoint::new(point.line, GridColumn(point.column.0.checked_sub(1)?));
        cells.iter().position(|cell| *cell == left)
    }) else {
        return Vec::new();
    };
    // 程序写的超链接排最前；它指的路径不在（相对的目录不对）、协议不认时，再按屏幕上的字认
    let mut found: Vec<(GridPoint, GridPoint, Target)> =
        hyperlink_at(term, &cells, at).into_iter().collect();
    if let Some(link) = wrapped_path_at(term, cells[at]) {
        if !found.contains(&link) {
            found.push(link);
        }
        return found;
    }
    if let Some(link) = hard_wrapped(term, cells[at])
        && !found.contains(&link)
    {
        found.push(link);
    }
    let text: String = chars.iter().collect();
    if let Some(link) = term_link::link_at(&text, at) {
        let single = (
            cells[link.span.start],
            cells[link.span.end - 1],
            link.target,
        );
        if !found.contains(&single) {
            found.push(single);
        }
    }
    found
}

/// 程序用 OSC 8 写的超链接：同一个链接的格子连成的一段。认哪些见 [`term_link::hyperlink_target`]。
fn hyperlink_at(
    term: &Term<Proxy>,
    cells: &[GridPoint],
    at: usize,
) -> Option<(GridPoint, GridPoint, Target)> {
    let grid = term.grid();
    let link = grid[cells[at]].hyperlink()?;
    let target = term_link::hyperlink_target(link.uri())?;
    let same = |cell: &GridPoint| grid[*cell].hyperlink().is_some_and(|other| other == link);
    let start = (0..=at).rev().take_while(|&i| same(&cells[i])).last()?;
    let end = (at..cells.len()).take_while(|&i| same(&cells[i])).last()?;
    Some((cells[start], cells[end], target))
}

/// 网络路径（`\\主机\共享\…`、`//主机/共享/…`）：看它在不在要连那台主机。
fn network_path(path: &str) -> bool {
    path.starts_with(r"\\") || path.starts_with("//")
}

impl TerminalView {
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
        self.links.mouse_at = Some(position);
        self.links.ctrl = ctrl;
        self.links.waiting = None;
        self.rest_at(position, cx);
        let usable = !self.selecting && self.mouse_held.is_none() && self.links.menu.is_none();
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
        let on_hint = self
            .links
            .hover
            .as_ref()
            .is_some_and(|hover| hover.soft && hover.start <= cell && cell <= hover.end);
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

    /// 按下、松开 Ctrl：鼠标还在终端里的话重新看一下。
    pub(super) fn ctrl_changed(&mut self, ctrl: bool, cx: &mut Context<Self>) {
        if let Some(position) = self.links.mouse_at
            && ctrl != self.links.ctrl
        {
            self.hover_link(position, ctrl, cx);
        }
    }

    /// 网格上 `position` 那里可能的链接，按先后（见 [`candidates`]）：从哪一格到哪一格、指向哪，路径的
    /// 话还有提示符里的目录。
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
        candidates(&term, point)
            .into_iter()
            .map(|(start, end, target)| {
                let dir = match target {
                    Target::Path { .. } => dirs
                        .entry(start.line.0)
                        .or_insert_with(|| prompt_dir_above(&term, start))
                        .clone(),
                    Target::Url(_) => None,
                };
                Candidate {
                    start,
                    end,
                    target,
                    dir,
                }
            })
            .collect()
    }

    /// 鼠标底下的链接：几个写法按先后看，路径问过不在的看下一个；有正在问的就先等它（问到了重新看）。
    fn link_under(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) -> Option<Hover> {
        for Candidate {
            start,
            end,
            target,
            dir,
        } in self.targets_at(position)
        {
            let open = match target {
                Target::Url(url) => Open::Url(url),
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
                start,
                end,
                soft: false,
                open,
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
            "终端里的路径 {raw}（提示符里的目录 {}）：{}",
            dir.unwrap_or("没有"),
            match found {
                Some((Place::Repo(path), _)) => format!("仓库里的 {path}"),
                Some((Place::Outside(path), _)) => format!("仓库外的 {path}"),
                None => "不在".to_string(),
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
            let mut found = None;
            for place in tries {
                let dir = match &place {
                    Place::Repo(path) => match &channel {
                        Some(channel) => channel
                            .fs_stat(&base.root, path)
                            .await
                            .ok()
                            .filter(|stat| stat.exists)
                            .map(|stat| stat.dir),
                        None => None,
                    },
                    Place::Outside(path) if base.local => {
                        let path = path.clone();
                        cx.background_executor()
                            .spawn(async move { std::fs::metadata(&path).ok().map(|m| m.is_dir()) })
                            .await
                    }
                    // 主机上仓库外的：从文件系统的根问起（仓库通道的路径都相对一个根）
                    Place::Outside(path) => match (&channel, remote_split(path)) {
                        (Some(channel), Some((root, rel))) => channel
                            .fs_stat(&root, &rel)
                            .await
                            .ok()
                            .filter(|stat| stat.exists)
                            .map(|stat| stat.dir),
                        _ => None,
                    },
                };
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
                            None => this.pending_next(pending),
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
                    crate::shell::report(Err(fr_core::tf!("找不到文件：{path}", path)), window, cx)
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

    /// 按住 Ctrl 单击时等着的写法问到不在：鼠标底下已经认出了别的写法（问到的时候重新看过）就开它，
    /// 别的写法还在问就接着等它。
    fn pending_next(&mut self, pending: Pending) -> Option<(Open, AnyWindowHandle)> {
        if let Some(hover) = &self.links.hover {
            return Some((hover.open.clone(), pending.window));
        }
        let (key, at) = self.links.waiting.clone()?;
        if key != pending.key {
            self.links.pending = Some(Pending {
                key,
                at,
                window: pending.window,
                missing: None,
            });
        }
        None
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
            "按住 Ctrl 单击时路径 {} 还在问：问到了再开",
            key.replace('\n', " ")
        );
        self.links.pending = Some(Pending {
            key,
            at,
            window: window.window_handle(),
            missing: None,
        });
        true
    }

    /// 对话视图里点了 Markdown 链接 `uri`：网址在浏览器里打开；路径和按住 Ctrl 单击终端里的一样，从
    /// 终端开在的目录、仓库根找，在就打开，不在说一声。
    pub fn open_link(&mut self, uri: &str, window: &mut Window, cx: &mut Context<Self>) {
        let uri = uri.trim();
        match term_link::hyperlink_target(uri) {
            Some(Target::Url(url)) => self.open_url(url, window, cx),
            Some(Target::Path { path, line, col }) => {
                let at = line.map(|line| (line, col.unwrap_or(1)));
                let key = ask_key(None, &path);
                let cached = self
                    .links
                    .checked
                    .get(&key)
                    .filter(|checked| checked.at.elapsed() < CHECKED_FOR)
                    .map(|checked| checked.found.clone());
                match cached {
                    Some(Some(found)) => self.open_target(opening(found, at), window, cx),
                    Some(None) => {
                        let text = fr_core::tf!("找不到文件：{path}", path);
                        crate::shell::report(Err(text), window, cx);
                    }
                    None => {
                        self.links.pending = Some(Pending {
                            key: key.clone(),
                            at,
                            window: window.window_handle(),
                            missing: Some(path.clone()),
                        });
                        if !self.links.asking.contains(&key)
                            && !self.check_path(path.clone(), None, key, false, cx)
                        {
                            self.links.pending = None;
                            let text = fr_core::tf!("找不到文件：{path}", path);
                            crate::shell::report(Err(text), window, cx);
                        }
                    }
                }
            }
            None => crate::shell::report(crate::shell::open_link(uri), window, cx),
        }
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
        match host {
            Some(host) if crate::port_forward::loopback(&url).is_some() => {
                crate::with_main_workspace(cx, move |workspace, window, cx| {
                    let app = workspace.app_entity();
                    crate::port_forward::open(app, host, url, window, cx);
                });
            }
            _ => crate::shell::report(crate::shell::open_link(&url), window, cx),
        }
    }

    fn open_target(&mut self, open: Open, window: &mut Window, cx: &mut Context<Self>) {
        log::info!("按住 Ctrl 单击了终端里的链接");
        match open {
            Open::Url(url) => self.open_url(url, window, cx),
            Open::Repo { path, at, dir } => cx.emit(TerminalEvent::OpenFile { path, at, dir }),
            Open::Outside { path, dir } if !self.links_local() => {
                self.open_remote_outside(path, dir, window, cx)
            }
            Open::Outside { path, dir: true } => {
                crate::shell::report(crate::shell::open_folder(&path), window, cx)
            }
            Open::Outside { path, dir: false } => crate::shell::open_file(&path, window, cx),
        }
    }

    /// 终端开在这台电脑上（仓库外的路径是本机的）。
    fn links_local(&self) -> bool {
        self.links.base.as_ref().is_none_or(|base| base.local)
    }

    /// 主机上仓库外的路径：文件取一份副本用默认程序打开；目录打不开，复制路径并说一声。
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
                crate::shell::report(Err(text.into()), window, cx);
            }
            _ => {
                cx.write_to_clipboard(ClipboardItem::new_string(path));
                let text = tr("主机上仓库外的目录无法在此打开，已复制路径。");
                crate::shell::report(Err(text.into()), window, cx);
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
        let mut rest = self.targets_at(position);
        rest.reverse();
        let Some(menu) = self.menu_for(rest, cx) else {
            return false;
        };
        log::info!(
            "右键点在终端里的链接上：{}",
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
            start,
            end,
            target,
            dir,
        }) = rest.pop()
        {
            let (shown, state) = match target {
                Target::Url(url) => (url.clone(), MenuState::Ready(Open::Url(url))),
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
                start,
                end,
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
        match action {
            MenuAction::Files { path, at, dir } => {
                cx.emit(TerminalEvent::OpenFile { path, at, dir })
            }
            MenuAction::Browser(path) => {
                if let Some(base) = &base {
                    let entry = RepoEntry {
                        server: base.server.clone(),
                        path: base.root.clone(),
                    };
                    let channel = (base.channel)(cx);
                    open_with::open_in_browser(&entry, channel, &path, window, cx);
                }
            }
            MenuAction::Default(path) => match &base {
                Some(base) if base.local => {
                    let full = open_with::full_path(&base.root, false, &path);
                    crate::shell::open_file(&full, window, cx);
                }
                Some(base) => match (base.channel)(cx) {
                    Some(channel) => open_with::open_copy(channel, &base.root, &path, window, cx),
                    None => {
                        let text = tr("主机未连接，无法读取此文件。");
                        crate::shell::report(Err(text.into()), window, cx);
                    }
                },
                None => {}
            },
            MenuAction::Url(url) => self.open_url(url, window, cx),
            MenuAction::OutsideFile(path) if !self.links_local() => {
                self.open_remote_outside(path, false, window, cx)
            }
            MenuAction::OutsideFile(path) => crate::shell::open_file(&path, window, cx),
            MenuAction::OutsideDir(path) => {
                crate::shell::report(crate::shell::open_folder(&path), window, cx)
            }
            MenuAction::Reveal(path) => {
                crate::shell::report(crate::shell::reveal_in_explorer(&path), window, cx)
            }
            MenuAction::CopyText(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            MenuAction::Copy => self.copy(cx),
            MenuAction::Paste => self.paste(cx),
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
            Open::Repo { dir: true, .. } => tr("Ctrl+单击在文件页中显示"),
            Open::Repo { dir: false, .. } => tr("Ctrl+单击在文件页中打开"),
            Open::Outside { dir: true, .. } if !self.links_local() => tr("Ctrl+单击复制路径"),
            Open::Outside { dir: false, .. } if !self.links_local() => {
                tr("Ctrl+单击用默认程序打开副本")
            }
            Open::Outside { dir: true, .. } if cfg!(windows) => tr("Ctrl+单击在资源管理器中打开"),
            Open::Outside { dir: true, .. } => tr("Ctrl+单击在文件管理器中打开"),
            Open::Outside { dir: false, .. } => tr("Ctrl+单击用默认程序打开"),
        };
        // 程序要了鼠标（opencode）：右键归程序，按着 Shift 才是 Kuai 的
        let more = match self.mouse_mode(false) {
            Some(_) => tr("Shift+右键更多"),
            None => tr("右键更多"),
        };
        let text: SharedString = format!("{what} · {more}").into();
        let tip = match &self.links.tip {
            Some((shown, tip)) if *shown == text => tip.clone(),
            _ => {
                let tip = Tooltip::new(text.clone()).build(window, cx);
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
    let (link, base, has_selection, alive) = {
        let this = this.read(cx);
        (
            this.links
                .menu
                .as_ref()
                .map(|menu| (menu.shown.clone(), menu.state.clone())),
            this.links.base.clone(),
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
    // 第一项（和按住 Ctrl 单击一样）：右边写着「Ctrl+单击」
    let first = |label: &'static str, action: MenuAction| {
        let view = view.clone();
        PopupMenuItem::element(move |_, _| {
            h_flex().w_full().gap(px(24.)).child(label).child(
                div()
                    .ml_auto()
                    .text_xs()
                    .text_color(muted)
                    .child(tr("Ctrl+单击")),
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
        let local = base.as_ref().is_some_and(|base| base.local);
        let full = |path: &str| match &base {
            Some(base) => open_with::full_path(&base.root, !base.local, path),
            None => path.to_string(),
        };
        menu = match state {
            MenuState::Asking(..) => menu.item(PopupMenuItem::new(tr("正在查找…")).disabled(true)),
            MenuState::Missing => menu.item(PopupMenuItem::new(tr("未找到路径")).disabled(true)),
            MenuState::Ready(Open::Url(url)) => menu
                .item(first(tr("在浏览器中打开"), MenuAction::Url(url.clone())))
                .item(act(tr("复制链接"), MenuAction::CopyText(url))),
            MenuState::Ready(Open::Repo {
                path,
                at,
                dir: true,
            }) => {
                let shown = MenuAction::Files {
                    path: path.clone(),
                    at,
                    dir: true,
                };
                let mut menu = menu.item(first(tr("在文件页中显示"), shown));
                if local {
                    let reveal = MenuAction::Reveal(full(&path));
                    menu = menu.item(act(crate::shell::reveal_label(), reveal));
                }
                menu.separator()
                    .item(act(tr("复制路径"), MenuAction::CopyText(full(&path))))
                    .item(act(tr("复制相对路径"), MenuAction::CopyText(path)))
            }
            MenuState::Ready(Open::Repo {
                path,
                at,
                dir: false,
            }) => {
                let opened = MenuAction::Files {
                    path: path.clone(),
                    at,
                    dir: false,
                };
                let mut menu = menu.item(first(tr("在文件页中打开"), opened));
                if open_with::is_web(&path) {
                    let browser = MenuAction::Browser(path.clone());
                    menu = menu.item(act(tr("在浏览器中打开"), browser));
                }
                menu.item(act(tr("用默认程序打开"), MenuAction::Default(path.clone())))
                    .separator()
                    .item(act(tr("复制路径"), MenuAction::CopyText(full(&path))))
                    .item(act(tr("复制相对路径"), MenuAction::CopyText(path)))
            }
            // 主机上仓库外的：目录只能复制路径，文件用默认程序打开一份副本
            MenuState::Ready(Open::Outside { path, dir: true })
                if base.as_ref().is_some_and(|base| !base.local) =>
            {
                menu.item(act(tr("复制路径"), MenuAction::CopyText(path)))
            }
            MenuState::Ready(Open::Outside { path, dir: false })
                if base.as_ref().is_some_and(|base| !base.local) =>
            {
                menu.item(first(
                    tr("用默认程序打开副本"),
                    MenuAction::OutsideFile(path.clone()),
                ))
                .separator()
                .item(act(tr("复制路径"), MenuAction::CopyText(path)))
            }
            MenuState::Ready(Open::Outside { path, dir: true }) => menu
                .item(first(
                    crate::shell::open_folder_label(),
                    MenuAction::OutsideDir(path.clone()),
                ))
                .separator()
                .item(act(tr("复制路径"), MenuAction::CopyText(path))),
            MenuState::Ready(Open::Outside { path, dir: false }) => menu
                .item(first(
                    tr("用默认程序打开"),
                    MenuAction::OutsideFile(path.clone()),
                ))
                .item(act(
                    crate::shell::reveal_label(),
                    MenuAction::Reveal(path.clone()),
                ))
                .separator()
                .item(act(tr("复制路径"), MenuAction::CopyText(path))),
        };
        menu = menu.separator();
    }
    menu.item(act(tr("复制"), MenuAction::Copy).disabled(!has_selection))
        .item(act(tr("粘贴"), MenuAction::Paste).disabled(!alive))
}

/// 太长的写法把中间换成「…」，留下开头和结尾（文件名在结尾）。
fn middle_cut(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    let head = max / 3;
    let tail = max - head - 1;
    let start: String = text.chars().take(head).collect();
    let end: String = text.chars().skip(count - tail).collect();
    format!("{start}…{end}")
}

// 问到的路径（在哪、是不是目录）、要跳到的行列：单击时打开什么。
fn opening((place, dir): (Place, bool), at: Option<(u32, u32)>) -> Open {
    match place {
        Place::Repo(path) => Open::Repo { path, at, dir },
        Place::Outside(path) => Open::Outside { path, dir },
    }
}

#[cfg(test)]
mod tests {
    use super::{GridColumn, GridLine, GridPoint, Target, Term, candidates, prompt_dir_above};
    use crate::terminal::{Grid, Proxy};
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
    fn 程序换行的网址_接上的一截像网址才接() {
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
        // 下一行是普通的词：网址不问在不在，不接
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

#[cfg(test)]
mod remote_split_tests {
    use super::remote_split;

    #[test]
    fn 主机上的绝对路径拆成根和相对路径() {
        assert_eq!(
            remote_split("/tmp/build.log"),
            Some(("/".into(), "tmp/build.log".into()))
        );
        assert_eq!(
            remote_split(r"C:\logs\a.log"),
            Some(("C:/".into(), "logs/a.log".into()))
        );
        assert_eq!(remote_split("src/main.rs"), None);
    }
}
