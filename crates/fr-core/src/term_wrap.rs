//! 终端里折成几行的路径、网址：接起来认，连同它在每一行占哪几列（画线、看鼠标在不在上面都按它）。
//!
//! 各端只说屏幕上每一行有哪些字（[`Screen`]），怎么接、接错了退回哪个都在这里，电脑版、网页、手机是
//! 同一份规则（[`links_at`]）。一段字是不是网址、像不像路径在 [`crate::term_link`]。

use std::borrow::Cow;
use std::collections::VecDeque;
use std::ops::{Range, RangeInclusive};

use crate::link_rule::Rules;
use crate::term_link::{self, Link, SCHEMES, Target};
use crate::{term_text, textfile};

/// 终端自己折下去的一行，往上、往下最多各接这么多行（一大段没换行的输出只看前后几屏）
const SOFT_ROWS: i32 = 50;
/// 程序主动折行时，只在这一行附近找括号里的路径
const PATH_WRAP_ROWS: i32 = 8;
/// 程序自己换行（见 [`hard_wrapped`]）：一行最后一个字离右边不超过这么多格，才算写到了头
const EDGE_SLACK: usize = 2;
/// 程序自己换行的一段最多接这么多行
const HARD_WRAP_ROWS: usize = 8;
/// 程序自己换行、宽度又改过（见 [`hard_wrapped`]）：往上看这么多行，定当时写到哪一列算到了头
const WIDTH_SCAN: i32 = 8;
/// 格子里的一段（见 [`boxed`]）最多接这么多行：窄的列里一条路径能折十几行
const CELL_ROWS: usize = 40;
/// 格子里的字和竖线之间最多留这么多格空白
const CELL_PAD: usize = 4;

/// 屏幕上的一个字：在第几行、第几列（从 0 起，宽字是前半格）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub row: i32,
    pub col: usize,
    /// 宽字，占两列
    pub wide: bool,
}

/// 屏幕上的一行。
#[derive(Debug, Clone, Default)]
pub struct Line {
    /// 这一行的字，空格也算；宽字的后半格不算
    pub cells: Vec<Cell>,
    /// 行尾有终端的折行标记：写满了，接着写到下一行
    pub wraps: bool,
}

/// 终端的画面，连同往回翻的记录。
pub trait Screen {
    /// 几列宽
    fn cols(&self) -> usize;
    /// 最上面、最下面一行的行号
    fn rows(&self) -> RangeInclusive<i32>;
    fn line(&self, row: i32) -> Cow<'_, Line>;
}

/// 链接在一行里的一截：从第几列到第几列（含；宽字算前半格）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece {
    pub row: i32,
    pub start: usize,
    pub end: usize,
}

impl Piece {
    pub fn has(&self, row: i32, col: usize) -> bool {
        self.row == row && (self.start..=self.end).contains(&col)
    }
}

/// 一处可能的链接。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// 每行一截，从上到下
    pub pieces: Vec<Piece>,
    pub target: Target,
    /// 不问在不在也能用：只看这一行的；接起来的，看着是从中间断开的一个，不是两个词
    pub likely: bool,
}

impl Found {
    fn new(cells: &[Cell], target: Target, likely: bool) -> Found {
        Found {
            pieces: pieces(cells),
            target,
            likely,
        }
    }
}

/// 连着的几个字在每一行占哪几列。
pub fn pieces(cells: &[Cell]) -> Vec<Piece> {
    cells
        .chunk_by(|a, b| a.row == b.row)
        .map(|line| Piece {
            row: line[0].row,
            start: line[0].col,
            end: line[line.len() - 1].col,
        })
        .collect()
}

/// 屏幕上第 `row` 行第 `col` 列那里可能的链接，按先后：路径问过不在的看下一个。
///
/// 1. 表格的格子、左右都有竖线的框里折成几行的（[`boxed`]）
/// 2. 括号里折开的路径（[`wrapped_path_at`]）；有它就没有后面的
/// 3. 程序自己换行的（[`hard_wrapped`]）
/// 4. 只看这一行的，终端自己折下去的几行连着；路径里有成对的括号时，先连着括号认，再按括号断开
///
/// 插件加的（`rules`）在 1、4 里认，排在哪见 [`Target::rank`]；程序自己换行断开的不接。
pub fn links_at(screen: &impl Screen, row: i32, col: usize, rules: &Rules) -> Vec<Found> {
    if !screen.rows().contains(&row) {
        return Vec::new();
    }
    let whole = table_row(screen, row, true);
    let Some(at) = index_of(&whole.cells, row, col) else {
        return Vec::new();
    };
    let here = whole.cells[at];
    if here.ch.is_whitespace() {
        return Vec::new();
    }
    let mut found: Vec<Found> = Vec::new();
    let mut add = |link: Found| {
        let same = |other: &Found| other.pieces == link.pieces && other.target == link.target;
        if !found.iter().any(same) {
            found.push(link);
        }
    };
    // 先按屏幕上的行找格子的上下行；窗口改窄以后表格的一行折成了几行，再照没折开的样子找
    boxed(screen, &table_row(screen, row, false), here, rules)
        .into_iter()
        .for_each(&mut add);
    if whole.rows.start() != whole.rows.end() {
        boxed(screen, &whole, here, rules)
            .into_iter()
            .for_each(&mut add);
    }
    if let Some(link) = wrapped_path_at(screen, here) {
        add(link);
        return found;
    }
    if let Some(link) =
        hard_wrapped(screen, here, true).or_else(|| hard_wrapped(screen, here, false))
    {
        add(link);
    }
    for (link, likely) in links_in(&whole.cells, at, rules) {
        add(Found::new(&whole.cells[link.span], link.target, likely));
    }
    found
}

/// 不能先问在不在时（网页画线、手机长按）用 `found` 里的哪个。
pub fn best(found: &[Found]) -> Option<&Found> {
    found.iter().find(|link| link.likely)
}

/// `cells` 里第 `at` 个字那里的链接，和不问在不在能不能用。路径里成对的括号（`教程（新版）.pdf`）连着的
/// 一段先问，不在再按在括号处断开的；说明文字常紧跟在路径后面（`a.md（新版）`），不能先问时用断开的。
fn links_in(cells: &[Cell], at: usize, rules: &Rules) -> Vec<(Link, bool)> {
    let text = string(cells);
    let strict = term_link::link_at(&text, at);
    let bracketed = term_link::bracketed_path_at(&text, at)
        .filter(|link| (strict.as_ref()).is_none_or(|strict| strict.span != link.span));
    let bracketed = bracketed.map(|link| (link, false));
    let mut found: Vec<(Link, bool)> = bracketed.into_iter().collect();
    found.extend(strict.map(|link| (link, true)));
    if let Some(link) = rule_at(&text, at, rules) {
        let sure = found
            .iter()
            .rposition(|(one, _)| one.target.rank() < link.target.rank());
        found.insert(sure.map_or(0, |last| last + 1), (link, true));
    }
    found
}

/// `text` 里第 `at` 个字那里插件加的。
fn rule_at(text: &str, at: usize, rules: &Rules) -> Option<Link> {
    if rules.is_empty() {
        return None;
    }
    let (byte, _) = text.char_indices().nth(at)?;
    let hits = rules.scan(text);
    let (range, target) = hits.iter().find(|(range, _)| range.contains(&byte))?;
    let start = text[..range.start].chars().count();
    Some(Link {
        span: start..start + text[range.clone()].chars().count(),
        target: target.clone(),
    })
}

/// 第 `row` 行的字，连同终端自己折开的前后几行。
pub fn line_at(screen: &impl Screen, row: i32) -> Vec<Cell> {
    table_row(screen, row, true).cells
}

/// 第 `row` 行第 `col` 列是 `cells` 里的第几个；宽字的后半格算前半格那个字。
pub fn index_of(cells: &[Cell], row: i32, col: usize) -> Option<usize> {
    let at = |col| {
        cells
            .iter()
            .position(|cell| cell.row == row && cell.col == col)
    };
    at(col).or_else(|| at(col.checked_sub(1)?))
}

fn string(cells: &[Cell]) -> String {
    cells.iter().map(|cell| cell.ch).collect()
}

fn blank(cell: &Cell) -> bool {
    cell.ch.is_whitespace()
}

/// 一行的字。写满折行时行尾给宽字留的空位不算（见 [`term_text::padded`]）。
fn line_of(screen: &impl Screen, row: i32) -> Cow<'_, Line> {
    let mut line = screen.line(row);
    let padded = line.wraps
        && line
            .cells
            .last()
            .is_some_and(|last| last.col + 1 == screen.cols() && term_text::padded(last.ch, true))
        && screen.rows().contains(&(row + 1))
        && screen
            .line(row + 1)
            .cells
            .first()
            .is_some_and(|next| next.wide);
    if padded {
        line.to_mut().cells.pop();
    }
    line
}

/// 表格的一行（也是一般的一行）：占屏幕的哪几行、有哪些字、各在第几列。
struct TableRow {
    rows: RangeInclusive<i32>,
    cells: Vec<Cell>,
    /// 各个字在第几列；终端把这一行折成了几行的，照没折开的样子算
    cols: Vec<usize>,
}

/// `whole`：终端把这一行折成了几行的，接起来算一行；不然只是屏幕上的第 `row` 行。
fn table_row(screen: &impl Screen, row: i32, whole: bool) -> TableRow {
    let bounds = screen.rows();
    let (mut first, mut last) = (row, row);
    if whole {
        while first > *bounds.start() && row - first < SOFT_ROWS && screen.line(first - 1).wraps {
            first -= 1;
        }
        while last < *bounds.end() && last - row < SOFT_ROWS && screen.line(last).wraps {
            last += 1;
        }
    }
    let (mut cells, mut cols, mut base) = (Vec::new(), Vec::new(), 0);
    for row in first..=last {
        let line = line_of(screen, row);
        cells.extend_from_slice(&line.cells);
        cols.extend(line.cells.iter().map(|cell| base + cell.col));
        base += line.cells.last().map_or(0, right);
    }
    TableRow {
        rows: first..=last,
        cells,
        cols,
    }
}

/// 这个字右边是第几列。
fn right(cell: &Cell) -> usize {
    cell.col + 1 + usize::from(cell.wide)
}

/// 列表项的开头：单独一个 `-`、`*`、`+`、`•`，后面空着。它不是接着上一行写的。
fn bullet(cells: &[Cell]) -> bool {
    matches!(cells[0].ch, '-' | '*' | '+' | '•') && cells.get(1).is_none_or(blank)
}

/// 格子、框左右的竖线。ASCII 的 `|` 不算。
fn bar(cell: &Cell) -> bool {
    matches!(cell.ch, '│' | '┃' | '║')
}

/// 格子在一行里的那些字，去掉两头的空白。
struct Part {
    cells: Vec<Cell>,
    /// 左右各空几格
    left: usize,
    right: usize,
}

impl TableRow {
    /// 左右两根竖线在第 `bars` 列的那一格。这一行同样两列不是竖线、中间还有别的竖线、格子空着时没有。
    fn part(&self, bars: (usize, usize)) -> Option<Part> {
        let find = |col: usize| {
            let at = self.cols.binary_search(&col).ok()?;
            bar(&self.cells[at]).then_some(at)
        };
        let inner = find(bars.0)? + 1..find(bars.1)?;
        let cells = self.cells.get(inner.clone())?;
        if cells.iter().any(bar) {
            return None;
        }
        let first = cells.iter().position(|cell| !blank(cell))?;
        let end = cells.iter().rposition(|cell| !blank(cell))? + 1;
        Some(Part {
            cells: cells[first..end].to_vec(),
            left: self.cols[inner.start + first] - bars.0 - 1,
            right: bars.1 - self.cols[inner.start + end],
        })
    }
}

impl Part {
    /// 最后一段字（到空白为止）
    fn tail(&self) -> String {
        let start = self.cells.iter().rposition(blank).map_or(0, |at| at + 1);
        string(&self.cells[start..])
    }

    /// 开头一段字
    fn head(&self) -> String {
        let end = self.cells.iter().position(blank);
        string(&self.cells[..end.unwrap_or(self.cells.len())])
    }

    /// 写满了、`next` 是接着它写的：右边空的不比左边的留白多，下一行开头是宽字时放不下、多空一格。
    fn runs_into(&self, next: &Part) -> bool {
        self.right <= self.left.min(CELL_PAD) + usize::from(next.cells[0].wide)
            && !bullet(&next.cells)
            && !apart(&self.tail(), &next.head())
    }
}

/// 链接里可能有的字。空白、全角标点没有：接到有它的一行就到头了。
fn linkable(cell: &Cell) -> bool {
    cell.ch.is_ascii_graphic() || term_link::path_char(cell.ch) || matches!(cell.ch, '（' | '）')
}

/// 格子里 `here` 那一行连同上下接着写的几行，和 `here` 在其中的第几行。`here` 往左、往右最近的竖线定出
/// 是哪一格；上下行同样两列也是竖线的才是同一格（表格各行之间的横线、框的边把它断开），写满了的才接下一行
/// （[`Part::runs_into`]）。
fn cell_rows(screen: &impl Screen, line: &TableRow, here: Cell) -> Option<(Vec<Part>, usize)> {
    let at = line.cells.iter().position(|cell| *cell == here)?;
    let left = line.cells[..at].iter().rposition(bar)?;
    let right = at + line.cells[at..].iter().position(bar)?;
    let bars = (line.cols[left], line.cols[right]);
    let whole = line.rows.start() != line.rows.end();
    let bounds = screen.rows();
    let mut parts = VecDeque::from([line.part(bars)?]);
    let at = parts[0].cells.iter().position(|cell| *cell == here)?;
    let (before, after) = parts[0].cells.split_at(at);
    let mut up = before.iter().all(linkable);
    let mut down = after.iter().all(linkable);
    let (mut first, mut last) = (*line.rows.start(), *line.rows.end());
    while up && parts.len() < CELL_ROWS && first > *bounds.start() {
        let above = table_row(screen, first - 1, whole);
        let part = above.part(bars).filter(|part| part.runs_into(&parts[0]));
        let Some(part) = part else { break };
        up = part.cells.iter().all(linkable);
        parts.push_front(part);
        first = *above.rows.start();
    }
    let at = parts.len() - 1;
    while down && parts.len() < CELL_ROWS && last < *bounds.end() {
        let below = table_row(screen, last + 1, whole);
        let part = (below.part(bars)).filter(|part| parts[parts.len() - 1].runs_into(part));
        let Some(part) = part else { break };
        down = part.cells.iter().all(linkable);
        parts.push_back(part);
        last = *below.rows.end();
    }
    Some((parts.into(), at))
}

/// 格子里的几行接成一段字。
struct Joined {
    cells: Vec<Cell>,
    seams: Vec<Seam>,
}

/// 两行之间的接口。
#[derive(Clone, Copy)]
struct Seam {
    /// 在第几个字
    at: usize,
    /// 那里一行放得下几列
    room: usize,
    /// 前后像是各写各的（见 [`twins`]）
    twins: bool,
}

impl Joined {
    fn new(parts: &[Part]) -> Joined {
        let mut cells = parts[0].cells.clone();
        let mut seams = Vec::new();
        for pair in parts.windows(2) {
            let (above, below) = (&pair[0], &pair[1]);
            seams.push(Seam {
                at: cells.len(),
                room: (above.left + width(&above.cells)).saturating_sub(below.left),
                twins: twins(&above.tail(), &below.head()),
            });
            cells.extend_from_slice(&below.cells);
        }
        Joined { cells, seams }
    }

    /// `span` 跨过的接口。
    fn crossed(&self, span: &Range<usize>) -> impl Iterator<Item = Seam> + '_ {
        let span = span.start + 1..span.end;
        let seams = self.seams.iter().copied();
        seams.filter(move |seam| span.contains(&seam.at))
    }

    /// `here` 那里跨行的链接。网址、插件加的不问在不在，一行放得下的不要（见 [`hard_wrapped`]）。
    fn links(&self, here: Cell, rules: &Rules) -> Vec<Found> {
        let Some(at) = self.cells.iter().position(|cell| *cell == here) else {
            return Vec::new();
        };
        let crossing = |(link, likely): (Link, bool)| {
            let room = self.crossed(&link.span).map(|seam| seam.room).max()?;
            let long = run_width(&self.cells, &link.span) > room;
            let path = matches!(link.target, Target::Path { .. });
            let twins = self.crossed(&link.span).any(|seam| seam.twins);
            let likely = likely && long && !(path && twins);
            (long || path).then(|| Found::new(&self.cells[link.span], link.target, likely))
        };
        links_in(&self.cells, at, rules)
            .into_iter()
            .filter_map(crossing)
            .collect()
    }
}

/// 表格的格子、左右都有竖线的框里折成几行的：Claude Code 的表格把格子里放不下的长路径断成几行，每一行的
/// 头尾都是竖线，旁边还有别的列。接起来（[`cell_rows`]）再认，没有跨行的不要。
///
/// 接错了的路径查不到：头一行、末一行是单个词的，可能是旁边的词正好写满，去掉再问；还不在，退回只看
/// 这一行的。
fn boxed(screen: &impl Screen, line: &TableRow, here: Cell, rules: &Rules) -> Vec<Found> {
    let Some((parts, at)) = cell_rows(screen, line, here) else {
        return Vec::new();
    };
    let all = parts.len();
    let word = |run: String| run.chars().all(char::is_alphanumeric);
    let tries = [
        (true, 0..all),
        (word(parts[all - 1].head()), 0..all - 1),
        (word(parts[0].tail()), 1..all),
    ];
    let mut found = Vec::new();
    for (worth, rows) in tries {
        if worth && rows.len() > 1 && rows.contains(&at) {
            let whole = rows.len() == all;
            let links = Joined::new(&parts[rows]).links(here, rules).into_iter();
            found.extend(links.map(|link| Found {
                likely: link.likely && whole,
                ..link
            }));
        }
    }
    found
}

/// 占几列。
fn width(cells: &[Cell]) -> usize {
    cells.iter().map(|cell| 1 + usize::from(cell.wide)).sum()
}

/// `span` 连同前后紧挨着的字（到空白为止）一共占几列。
fn run_width(cells: &[Cell], span: &Range<usize>) -> usize {
    let before = cells[..span.start].iter().rev();
    let start = span.start - before.take_while(|cell| !blank(cell)).count();
    let after = cells[span.end..].iter();
    let end = span.end + after.take_while(|cell| !blank(cell)).count();
    width(&cells[start..end])
}

/// 上一行末尾的 `before`、下一行开头的 `after` 看着是两个，不是从中间断开的一个：
///
/// - `after` 自己就是开头：网址、带盘符的路径、`~/`
/// - `before` 写到文件名的末尾了：扩展名认得，接上 `after` 反而不认得
fn apart(before: &str, after: &str) -> bool {
    let drive = match after.as_bytes() {
        [letter, b':', b'\\', ..] => letter.is_ascii_alphabetic(),
        // `s://` 是网址从 `https` 中间断开的
        [letter, b':', b'/', rest @ ..] => letter.is_ascii_alphabetic() && !rest.starts_with(b"/"),
        _ => false,
    };
    let home = after.starts_with("~/") || after.starts_with("~\\");
    if drive || home || SCHEMES.iter().any(|scheme| after.starts_with(scheme)) {
        return true;
    }
    let ends = ['/', '\\', ':', '#', '?'];
    let name = before.rsplit(ends).next().unwrap_or_default();
    // 收尾的括号、标点不是文件名里的：`(docs/a.htm` 后面接着 `l)`
    let more = after
        .split(|c| ends.contains(&c) || !term_link::path_char(c))
        .next()
        .unwrap_or_default()
        .trim_end_matches('.');
    // `a.log` 接 `.1`、`-old` 这样的照样接
    more.starts_with(char::is_alphanumeric)
        && file_name(name)
        && !file_name(&format!("{name}{more}"))
}

/// 是带扩展名的文件名，扩展名认得。单个字母的、有大写的不算：`Foo.C` 后面多半接着 `ore`。
fn file_name(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    let plain = [
        "txt", "log", "csv", "tsv", "lock", "bak", "jsonl", "mdc", "csproj", "cshtml",
    ];
    !stem.is_empty()
        && ext.len() > 1
        && (ext.bytes()).all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && (plain.contains(&ext)
            || textfile::classify(name) != textfile::Class::Text
            || textfile::language(name).0 != "text")
}

/// 上一行末尾的 `before`、下一行开头的 `after` 都从同一个目录写起（`crates/fr-core`、`crates/fr-term`）：
/// 多半各是一个。窄的列里一条路径也可能断成这样，所以照样接起来问，只是不能先问时不用。
fn twins(before: &str, after: &str) -> bool {
    let slash = ['/', '\\'];
    let top = |text: &str| {
        let (top, _) = text.trim_start_matches(slash).split_once(slash)?;
        (top.len() > 1).then(|| top.to_string())
    };
    top(before).is_some_and(|dir| top(after) == Some(dir))
}

/// 括号里的一段路径，到右括号或行尾为止；折行之间的空白是程序排版留的。
fn path_part(cells: &[Cell], start: usize) -> Option<(Range<usize>, bool)> {
    let end = start
        + cells[start..]
            .iter()
            .take_while(|cell| cell.ch != ')' && !blank(cell))
            .count();
    let closed = cells.get(end).is_some_and(|cell| cell.ch == ')');
    (end > start && (closed || cells[end..].iter().all(blank))).then_some((start..end, closed))
}

fn wrapped_path_start(cells: &[Cell]) -> Option<Range<usize>> {
    let open = cells
        .windows(2)
        .rposition(|pair| pair[0].ch == '(' && pair[1].ch == '/')?;
    let (part, closed) = path_part(cells, open + 1)?;
    (!closed).then_some(part)
}

fn wrapped_path_continuation(cells: &[Cell]) -> Option<(Range<usize>, bool)> {
    let start = cells.iter().position(|cell| !blank(cell))?;
    path_part(cells, start)
}

/// Codex 和 OpenCode 会把 `标签 (/C:/…/文件:行)` 里的路径拆到后几行。
/// 按网格行找闭合的路径。OpenCode mini 的续行可能顶格，默认界面填满的行也可能带折行标记。
fn wrapped_path_at(screen: &impl Screen, here: Cell) -> Option<Found> {
    let line = line_of(screen, here.row);
    let at = line.cells.iter().position(|cell| *cell == here)?;
    if !wrapped_path_start(&line.cells).is_some_and(|part| part.contains(&at))
        && !wrapped_path_continuation(&line.cells).is_some_and(|(part, _)| part.contains(&at))
    {
        return None;
    }

    let bounds = screen.rows();
    let first = (here.row - PATH_WRAP_ROWS).max(*bounds.start());
    let last = (here.row + PATH_WRAP_ROWS).min(*bounds.end());
    let mut candidate: Option<Vec<Cell>> = None;
    for row in first..=last {
        let line = line_of(screen, row);
        if let Some(mut path) = candidate.take()
            && let Some((part, closed)) = wrapped_path_continuation(&line.cells)
        {
            path.extend_from_slice(&line.cells[part]);
            if !closed {
                candidate = Some(path);
                continue;
            }
            if path.contains(&here)
                && let Some(link) = term_link::link_at(&string(&path), 0)
                && link.span == (0..path.len())
                && matches!(link.target, Target::Path { .. })
            {
                return Some(Found::new(&path, link.target, true));
            }
        }
        if let Some(part) = wrapped_path_start(&line.cells) {
            let start = line.cells[part.start];
            if (start.row, start.col) <= (here.row, here.col) {
                candidate = Some(line.cells[part].to_vec());
            }
        }
    }
    None
}

/// 程序自己换行接着写的一段：Claude Code 这类自己排版的程序把放不下的长路径、长网址直接断到下一行，
/// 下一行还按段落缩进，行尾没有终端的折行标记，[`line_at`] 接不起来。一行最后一段字写到了最右边
/// （离右边不超过 [`EDGE_SLACK`] 格）、下一行去掉开头的空白紧接着又是一段字，就当成同一段接起来，
/// 最多接 [`HARD_WRAP_ROWS`] 行。`here` 那里的链接没有跨行时是 None。
///
/// 终端改过宽度（手机看过、拖过窗口）以后，之前按原来的宽度折的行到不了现在的右边：路径的话，写到了
/// 上面 [`WIDTH_SCAN`] 行里最靠右的地方也算写到了头。
///
/// 也会接错：一行字正好写满、后面的词换到了下一行。路径要问过在不在才算，接错的查不到，退回只看这一行
/// 的（见 [`links_at`]）。
///
/// `url`：找的是网址，头尾按网址里能有的字取。网址不问在不在，只认写到终端最右边的；接起来一行放得下的不接
/// （程序会整个换到下一行，不会从中间断开），两边像是两个的（[`apart`]）不接。后一截是普通的词照样接：网址
/// 正好写满的机会只有列宽分之一，断在字母中间的多得多，不接就打开半截的网址。
fn hard_wrapped(screen: &impl Screen, here: Cell, url: bool) -> Option<Found> {
    let cols = screen.cols();
    let bounds = screen.rows();
    let inside = |cell: &&Cell| match url {
        true => term_link::url_char(cell.ch),
        false => term_link::path_char(cell.ch),
    };
    let split = |above: &[Cell], below: &[Cell]| url && apart(&string(above), &string(below));
    // 这一行最后一段字，写到了头才算：写到了最右边；或者写到了上面几行里最靠右的地方（只认路径，
    // 第二项为真）
    let tail = |row: i32, cells: &[Cell]| {
        let end = cells.iter().rposition(|cell| !blank(cell))? + 1;
        let right = cells[end - 1].col + 1;
        let narrow = right + EDGE_SLACK < cols;
        if narrow && url {
            return None;
        }
        if narrow {
            let widest = ((row - WIDTH_SCAN).max(*bounds.start())..row)
                .map(|above| line_right(screen, above))
                .max()
                .unwrap_or(0);
            if widest == 0 || right + EDGE_SLACK < widest {
                return None;
            }
        }
        let start = end - cells[..end].iter().rev().take_while(inside).count();
        (start < end).then_some((start..end, narrow))
    };
    // 这一行开头的一段字（去掉缩进）
    let head = |cells: &[Cell]| {
        let start = cells.iter().position(|cell| !blank(cell))?;
        let len = cells[start..].iter().take_while(inside).count();
        (len > 0 && !bullet(&cells[start..])).then_some(start..start + len)
    };

    let line = line_of(screen, here.row);
    let at = line.cells.iter().position(|cell| *cell == here)?;
    if !inside(&&here) {
        return None;
    }
    let start = at - line.cells[..at].iter().rev().take_while(inside).count();
    let end = at + line.cells[at..].iter().take_while(inside).count();
    let mut text: Vec<Cell> = line.cells[start..end].to_vec();
    // 接了几行；有没有按上面几行定的头接的（只认路径）
    let (mut joins, mut narrow) = (0, false);
    // 往上接：`here` 那一段在行首（前面只有缩进），上一行最后一段写到了头。终端自己折的行由
    // `line_at` 接，这里不管
    let (mut row, mut at_head) = (
        here.row,
        line.cells[..start].iter().all(blank) && !bullet(&line.cells[start..]),
    );
    while at_head && row > *bounds.start() && joins < HARD_WRAP_ROWS {
        let above = line_of(screen, row - 1);
        if above.wraps {
            break;
        }
        let Some((piece, short)) = tail(row - 1, &above.cells) else {
            break;
        };
        if split(&above.cells[piece.clone()], &text) {
            break;
        }
        narrow |= short;
        at_head = above.cells[..piece.start].iter().all(blank);
        text.splice(0..0, above.cells[piece].iter().copied());
        row -= 1;
        joins += 1;
    }
    // 往下接：`here` 那一段写到了头，下一行开头接着一段
    let (mut row, mut wraps) = (here.row, line.wraps);
    let mut edge = tail(row, &line.cells).filter(|(piece, _)| piece.end == end);
    while let Some((_, short)) = edge
        && row < *bounds.end()
        && joins < HARD_WRAP_ROWS
        && !wraps
    {
        let below = line_of(screen, row + 1);
        let Some(piece) = head(&below.cells) else {
            break;
        };
        if split(&text, &below.cells[piece.clone()]) {
            break;
        }
        narrow |= short;
        text.extend_from_slice(&below.cells[piece.clone()]);
        // 下一行整行就是这一段、又写到了头：再往下接
        edge = tail(row + 1, &below.cells).filter(|(whole, _)| *whole == piece);
        wraps = below.wraps;
        row += 1;
        joins += 1;
    }
    if joins == 0 {
        return None;
    }
    let at = text.iter().position(|cell| *cell == here)?;
    let link = term_link::link_at(&string(&text), at)?;
    let cells = &text[link.span];
    // 认出来的没跨行（行尾的标点去掉以后只剩这一行的）：和只看这一行的一样
    if cells[0].row == cells[cells.len() - 1].row || url != matches!(link.target, Target::Url(_)) {
        return None;
    }
    let lines: Vec<&[Cell]> = cells.chunk_by(|a, b| a.row == b.row).collect();
    let long = too_long(screen, &lines);
    let two = lines.windows(2).any(|pair| {
        let (above, below) = (string(pair[0]), string(pair[1]));
        apart(&above, &below) || twins(&above, &below)
    });
    let likely = long && (url || (!narrow && !two));
    (long || !url).then(|| Found::new(cells, link.target, likely))
}

/// 折成几行的一段（每行一截）连同前后紧挨着的字，一行放不下。
fn too_long(screen: &impl Screen, lines: &[&[Cell]]) -> bool {
    let (first, last) = (lines[0], lines[lines.len() - 1]);
    let mut around = line_of(screen, first[0].row).cells.clone();
    around.retain(|cell| cell.col < first[0].col);
    let start = around.len();
    around.extend(lines.iter().copied().flatten());
    let end = around.len();
    let last = last[last.len() - 1];
    let after = line_of(screen, last.row);
    around.extend(after.cells.iter().filter(|cell| cell.col > last.col));
    let room = (lines.windows(2))
        .map(|pair| right(&pair[0][pair[0].len() - 1]).saturating_sub(pair[1][0].col));
    run_width(&around, &(start..end)) > room.max().unwrap_or(0)
}

/// 一行最后一个不是空白的字到第几列为止（列号从 0 数，加 1；空行是 0）。
fn line_right(screen: &impl Screen, row: i32) -> usize {
    let line = line_of(screen, row);
    let last = line.cells.iter().rfind(|cell| !blank(cell));
    last.map_or(0, |cell| cell.col + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 没有插件加的链接时。
    fn links_at(screen: &impl Screen, row: i32, col: usize) -> Vec<Found> {
        super::links_at(screen, row, col, Rules::none())
    }

    /// 一屏字。
    struct Page {
        cols: usize,
        lines: Vec<Line>,
    }

    impl Screen for Page {
        fn cols(&self) -> usize {
            self.cols
        }

        fn rows(&self) -> RangeInclusive<i32> {
            0..=self.lines.len() as i32 - 1
        }

        fn line(&self, row: i32) -> Cow<'_, Line> {
            Cow::Borrowed(&self.lines[row as usize])
        }
    }

    fn wide(ch: char) -> bool {
        ch >= '\u{2e80}'
    }

    fn width(text: &str) -> usize {
        text.chars().map(|ch| 1 + usize::from(wide(ch))).sum()
    }

    /// 几行字印在 `cols` 列宽的终端里：写不下的终端自己折。
    fn printed<T: AsRef<str>>(cols: usize, rows: &[T]) -> Page {
        let mut lines: Vec<Line> = Vec::new();
        for text in rows {
            let mut line = Line::default();
            let mut col = 0;
            for ch in text.as_ref().chars() {
                let size = 1 + usize::from(wide(ch));
                if col + size > cols {
                    line.wraps = true;
                    // 放不下宽字：行尾空一格
                    line.cells.extend((col..cols).map(|col| Cell {
                        ch: ' ',
                        row: lines.len() as i32,
                        col,
                        wide: false,
                    }));
                    lines.push(std::mem::take(&mut line));
                    col = 0;
                }
                line.cells.push(Cell {
                    ch,
                    row: lines.len() as i32,
                    col,
                    wide: wide(ch),
                });
                col += size;
            }
            line.cells.extend((col..cols).map(|col| Cell {
                ch: ' ',
                row: lines.len() as i32,
                col,
                wide: false,
            }));
            lines.push(line);
        }
        Page { cols, lines }
    }

    /// 几行字，右边还空着很多。
    fn page<T: AsRef<str>>(rows: &[T]) -> Page {
        printed(120, rows)
    }

    /// 只有一列的表格：格子里的字正好写在 `cols` 列里，写不下的从中间断开（Claude Code 的折法）。
    fn column(cols: usize, text: &str) -> Vec<String> {
        let mut rows = vec![String::new()];
        for ch in text.chars() {
            if width(rows.last().unwrap()) + width(&ch.to_string()) > cols {
                rows.push(String::new());
            }
            rows.last_mut().unwrap().push(ch);
        }
        let line = "─".repeat(cols + 2);
        let mut all = vec![format!("┌{line}┬────┐")];
        for row in rows {
            all.push(format!("│ {row}{} │ ok │", " ".repeat(cols - width(&row))));
        }
        all.push(format!("└{line}┴────┘"));
        all
    }

    fn path(path: &str) -> Target {
        Target::Path {
            path: path.into(),
            line: None,
            col: None,
        }
    }

    fn path_line(path: &str, line: u32) -> Target {
        Target::Path {
            path: path.into(),
            line: Some(line),
            col: None,
        }
    }

    fn url(url: &str) -> Target {
        Target::Url(url.into())
    }

    /// 第 `row` 行上的 `text` 占哪几列。
    fn piece(page: &Page, row: i32, text: &str) -> Piece {
        let cells = &page.lines[row as usize].cells;
        let len = text.chars().count();
        let at = cells
            .windows(len)
            .position(|part| string(part) == text)
            .unwrap_or_else(|| panic!("第 {row} 行没有 {text}：{}", string(cells)));
        Piece {
            row,
            start: cells[at].col,
            end: cells[at + len - 1].col,
        }
    }

    /// 这一屏上排在最前面的链接就是这些：在它们每一个字上认的都是整条，别的字上没有。
    fn check(page: &Page, links: &[(Target, &[(i32, &str)])]) {
        let links: Vec<(&Target, Vec<Piece>)> = links
            .iter()
            .map(|(target, parts)| {
                let parts = parts.iter().map(|(row, text)| piece(page, *row, text));
                (target, parts.collect())
            })
            .collect();
        for cell in page.lines.iter().flat_map(|line| &line.cells) {
            let want = links
                .iter()
                .find(|(_, pieces)| pieces.iter().any(|piece| piece.has(cell.row, cell.col)));
            let found = links_at(page, cell.row, cell.col);
            assert_eq!(
                found.first().map(|link| (&link.target, &link.pieces)),
                want.map(|(target, pieces)| (*target, pieces)),
                "第 {} 行第 {} 列「{}」",
                cell.row,
                cell.col,
                cell.ch
            );
        }
    }

    #[test]
    fn 格子里折成几行的路径_每一截上都认整条_旁边的列不算() {
        let page = page(&[
            "  ┌────────────────────────┬──────────────┐",
            "  │          版本          │     说明     │",
            "  ├────────────────────────┼──────────────┤",
            "  │ 1 画布                 │              │",
            "  │ (C:/work/kuai/docs/des │ 见 README.md │",
            "  │ ign/table-links/protot │ 里的 notes   │",
            "  │ ype/dir-1.html)        │              │",
            "  ├────────────────────────┼──────────────┤",
            "  │ (C:/work/kuai/docs/des │              │",
            "  │ ign/table-links/protot │ 节点多了会挤 │",
            "  │ ype/dir-2.html)        │              │",
            "  └────────────────────────┴──────────────┘",
        ]);
        check(
            &page,
            &[
                (
                    path("C:/work/kuai/docs/design/table-links/prototype/dir-1.html"),
                    &[
                        (4, "C:/work/kuai/docs/des"),
                        (5, "ign/table-links/protot"),
                        (6, "ype/dir-1.html"),
                    ],
                ),
                (path("README.md"), &[(4, "README.md")]),
                (
                    path("C:/work/kuai/docs/design/table-links/prototype/dir-2.html"),
                    &[
                        (8, "C:/work/kuai/docs/des"),
                        (9, "ign/table-links/protot"),
                        (10, "ype/dir-2.html"),
                    ],
                ),
            ],
        );
        // 问到不在时退回只看这一行的
        let found = links_at(&page, 5, 8);
        assert_eq!(found.len(), 2);
        assert!(found[0].likely);
        assert_eq!(found[1].target, path("ign/table-links/protot"));
        assert_eq!(found[1].pieces, [piece(&page, 5, "ign/table-links/protot")]);
    }

    #[test]
    fn 从哪里断开都接得起来() {
        // 列宽从 6 到放得下为止，断开的地方各不一样，窄的折十几行；中文占两格，右边会空出一格
        for (text, target) in [
            (
                "/home/me/kuai/docs/design/table-links/shots/dir-10.html",
                path("/home/me/kuai/docs/design/table-links/shots/dir-10.html"),
            ),
            (
                r"C:\work\kuai\docs\design\table-links\dir-1.html",
                path(r"C:\work\kuai\docs\design\table-links\dir-1.html"),
            ),
            (
                "crates/fr-term/src/terminal/links.rs:128",
                path_line("crates/fr-term/src/terminal/links.rs", 128),
            ),
            (
                "D:/资料/交付中枢/使用说明/v2.24.0/目录.md",
                path("D:/资料/交付中枢/使用说明/v2.24.0/目录.md"),
            ),
        ] {
            for cols in 6..width(text) {
                let rows = column(cols, text);
                let page = page(&rows);
                let first = links_at(&page, 1, 2).remove(0);
                assert_eq!(first.target, target, "{cols} 列宽");
                assert_eq!(first.pieces.len(), rows.len() - 2, "{cols} 列宽");
                assert!(first.likely, "{cols} 列宽");
                for row in 1..rows.len() as i32 - 1 {
                    assert_eq!(links_at(&page, row, 2)[0], first, "{cols} 列宽第 {row} 行");
                    // 竖线、旁边的列
                    assert_eq!(links_at(&page, row, 0), []);
                    assert_eq!(links_at(&page, row, cols + 6), []);
                }
            }
        }
        // 写在括号里、后面紧跟着标点的；`.htm`、`.cs`、`.js` 自己也是扩展名，断在那里照样接
        for text in [
            "docs/table/dir-1.html",
            "src/theme/main.css",
            "web/package.json",
        ] {
            for (before, after) in [("(", ")"), ("(", ")里的"), ("`", "`"), ("", ","), ("", ".")]
            {
                let whole = format!("{before}{text}{after}");
                for cols in 6..width(&whole) {
                    let page = page(&column(cols, &whole));
                    // 右括号后面还有字的，连着括号的一段排在前面，先问它
                    let mut found = links_at(&page, 1, 3).into_iter();
                    let whole_path = found.any(|link| link.target == path(text));
                    assert!(whole_path, "{whole} {cols} 列宽");
                }
            }
        }
        assert!(column(6, "/home/me/kuai/docs/design/table-links/shots/dir-10.html").len() > 11);

        // 路径里成对的括号连着认；不能先问时按括号断开
        let text = "D:/资料/使用说明（新版）/v2.24.0/目录.md";
        for cols in 26..width(text) {
            let page = page(&column(cols, text));
            let found = links_at(&page, 1, 2);
            assert_eq!(found[0].target, path(text), "{cols} 列宽");
            assert_eq!(best(&found).unwrap().target, path("D:/资料/使用说明"));
        }
    }

    #[test]
    fn 隔着横线的_竖线对不上的不是同一格() {
        check(
            &page(&[
                "│ docs/design/table-lin │",
                "├───────────────────────┤",
                "│ ks/dir-1.html         │",
                "├───────────────────────┤",
                "│ docs/design/table-lin │",
                "│ ks/dir-2.html │  说明 │",
            ]),
            &[
                (
                    path("docs/design/table-lin"),
                    &[(0, "docs/design/table-lin")],
                ),
                (path("ks/dir-1.html"), &[(2, "ks/dir-1.html")]),
                (
                    path("docs/design/table-lin"),
                    &[(4, "docs/design/table-lin")],
                ),
                (path("ks/dir-2.html"), &[(5, "ks/dir-2.html")]),
            ],
        );
    }

    #[test]
    fn 路径前面有别的字_在中间和最后一列() {
        let page = page(&[
            "┌──────┬──────────────────────┬──────────────────────┐",
            "│ 入口 │ docs/design/table-li │ 见 web/src/component │",
            "│      │ nks/index.html       │ s/Term.tsx:40 里的   │",
            "│      │                      │ 说明                 │",
            "└──────┴──────────────────────┴──────────────────────┘",
        ]);
        check(
            &page,
            &[
                (
                    path("docs/design/table-links/index.html"),
                    &[(1, "docs/design/table-li"), (2, "nks/index.html")],
                ),
                (
                    path_line("web/src/components/Term.tsx", 40),
                    &[(1, "web/src/component"), (2, "s/Term.tsx:40")],
                ),
            ],
        );
    }

    #[test]
    fn 没写满的不接_写满了的可能是两个词() {
        let short = page(&[
            "┌──────────────────────┐",
            "│ docs/design          │",
            "│ notes/a.md           │",
            "└──────────────────────┘",
        ]);
        for (row, target) in [(1, "docs/design"), (2, "notes/a.md")] {
            let found = links_at(&short, row, 3);
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].target, path(target));
        }

        // 正好写满、下一个词换到了下一行：先试接起来的，查不到再用这一行的；不能问时直接用这一行的
        let full = page(&[
            "╭───────────────────────╮",
            "│ see docs/design/notes │",
            "│ for details           │",
            "╰───────────────────────╯",
        ]);
        let found = links_at(&full, 1, 8);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].target, path("docs/design/notesfor"));
        assert_eq!(found[1].target, path("docs/design/notes"));
        assert_eq!(best(&found), Some(&found[1]));

        // 路径接了好几行，前面、后面的词正好写满：去掉它再问
        let target = path("docs/design/table-links/dir-1/prototype/v2");
        for (wrong, rows, row) in [
            (
                "indocs/design/table-links/dir-1/prototype/v2",
                [
                    "│ see the file below in │",
                    "│ docs/design/table-lin │",
                    "│ ks/dir-1/prototype/v2 │",
                ],
                1,
            ),
            (
                "docs/design/table-links/dir-1/prototype/v2and",
                [
                    "│ docs/design/table-lin │",
                    "│ ks/dir-1/prototype/v2 │",
                    "│ and                   │",
                ],
                0,
            ),
        ] {
            let page = page(&rows);
            for row in [row, row + 1] {
                let found = links_at(&page, row, 5);
                assert_eq!(found[0].target, path(wrong));
                assert_eq!(found[1].target, target);
                assert_eq!(found[1].pieces.len(), 2);
            }
        }

        // 各行之间没有横线的表格：文件名写完了、下一行自己是开头的，不接
        check(
            &page(&[
                "│ see docs/design/a.md │ 1 │",
                "│ for details          │ 2 │",
                "│ C:/work/kuai/logs/ab │ 3 │",
                "│ C:/work/kuai/logs/c  │ 4 │",
                "│ src/terminal/link.rs │ 5 │",
                "│ src/a.rs             │ 6 │",
            ]),
            &[
                (path("docs/design/a.md"), &[(0, "docs/design/a.md")]),
                (path("C:/work/kuai/logs/ab"), &[(2, "C:/work/kuai/logs/ab")]),
                (path("C:/work/kuai/logs/c"), &[(3, "C:/work/kuai/logs/c")]),
                (path("src/terminal/link.rs"), &[(4, "src/terminal/link.rs")]),
                (path("src/a.rs"), &[(5, "src/a.rs")]),
            ],
        );
    }

    #[test]
    fn 格子里折行的网址_一行放不下的才接() {
        check(
            &page(&[
                "│ see https://example.com/docs/ver │",
                "│ sion/guide.html?tab=a for more   │",
                "├──────────────────────────────────┤",
                // 接上的一截是普通的词也接：网址正好写满的机会只有列宽分之一，多半是从中间断开的
                "│ see https://example.com/docs/two │",
                "│ words here                       │",
                "├──────────────────────────────────┤",
                // 文件名写完了：后面是另一个词
                "│ see https://example.com/doc/a.md │",
                "│ for more                         │",
                "├──────────────────────────────────┤",
                // 各是一条
                "│ https://example.com/docs/a/b/c/d │",
                "│ https://example.com/docs/e       │",
                "├──────────────────────────────────┤",
                // 一行放得下：是另一个词换到了下一行
                "│ 说明在这里打开 https://a.com/kk/ │",
                "│ docs/index.html                  │",
            ]),
            &[
                (
                    url("https://example.com/docs/version/guide.html?tab=a"),
                    &[
                        (0, "https://example.com/docs/ver"),
                        (1, "sion/guide.html?tab=a"),
                    ],
                ),
                (
                    url("https://example.com/docs/twowords"),
                    &[(3, "https://example.com/docs/two"), (4, "words")],
                ),
                (
                    url("https://example.com/doc/a.md"),
                    &[(6, "https://example.com/doc/a.md")],
                ),
                (
                    url("https://example.com/docs/a/b/c/d"),
                    &[(9, "https://example.com/docs/a/b/c/d")],
                ),
                (
                    url("https://example.com/docs/e"),
                    &[(10, "https://example.com/docs/e")],
                ),
                (url("https://a.com/kk/"), &[(12, "https://a.com/kk/")]),
                (path("docs/index.html"), &[(13, "docs/index.html")]),
            ],
        );
    }

    /// 不在格子里的，同一条规则。
    #[test]
    fn 程序换行的网址_一行放不下的才接() {
        let printed = |rows: &[&str]| printed(width(rows[0]), rows);
        // 带 `?`、`,`、括号的，三行
        check(
            &printed(&[
                "  see https://example.com/find?q=a,",
                "  b&page=(2)&sort=[name,size]&view=",
                "  list#top. ok",
            ]),
            &[(
                url("https://example.com/find?q=a,b&page=(2)&sort=[name,size]&view=list#top"),
                &[
                    (0, "https://example.com/find?q=a,"),
                    (1, "b&page=(2)&sort=[name,size]&view="),
                    (2, "list#top"),
                ],
            )],
        );
        // 断在字母中间，后一截没有标点
        check(
            &printed(&["  https://example.com/docs/informat", "  ion for more"]),
            &[(
                url("https://example.com/docs/information"),
                &[(0, "https://example.com/docs/informat"), (1, "ion")],
            )],
        );
        // 右括号正好在行尾：网址写完了
        check(
            &printed(&[
                "  (https://example.com/docs/informa",
                "  tion/of/the/whole/thing/a/b/c/de)",
                "  words",
            ]),
            &[(
                url("https://example.com/docs/information/of/the/whole/thing/a/b/c/de"),
                &[
                    (0, "https://example.com/docs/informa"),
                    (1, "tion/of/the/whole/thing/a/b/c/de"),
                ],
            )],
        );
        for (rows, links) in [
            // 一行放得下：是另一个词换到了下一行
            (
                ["  see https://example.com/a/", "  b/c"],
                [
                    (url("https://example.com/a/"), "https://example.com/a/"),
                    (path("b/c"), "b/c"),
                ],
            ),
            // 各是一条
            (
                ["  https://example.com/docs/a", "  https://example.com/b"],
                [
                    (
                        url("https://example.com/docs/a"),
                        "https://example.com/docs/a",
                    ),
                    (url("https://example.com/b"), "https://example.com/b"),
                ],
            ),
            // 文件名写完了：后面是另一个词
            (
                ["  https://example.com/index.html", "  src/a.rs"],
                [
                    (
                        url("https://example.com/index.html"),
                        "https://example.com/index.html",
                    ),
                    (path("src/a.rs"), "src/a.rs"),
                ],
            ),
        ] {
            let [(first, above), (second, below)] = links;
            check(
                &printed(&rows),
                &[(first, &[(0, above)]), (second, &[(1, below)])],
            );
        }
    }

    #[test]
    fn 下一行是列表项的不接() {
        for mark in ["-", "*", "+", "•"] {
            let rows = [
                "  see docs/design".to_string(),
                format!("  {mark} notes/a.md"),
            ];
            check(
                &printed(17, &rows),
                &[
                    (path("docs/design"), &[(0, "docs/design")]),
                    (path("notes/a.md"), &[(1, "notes/a.md")]),
                ],
            );
            let rows = [
                "│ see docs/design/notes │".to_string(),
                format!("│ {mark} src/a.rs            │"),
            ];
            check(
                &page(&rows),
                &[
                    (path("docs/design/notes"), &[(0, "docs/design/notes")]),
                    (path("src/a.rs"), &[(1, "src/a.rs")]),
                ],
            );
        }
        // 后面紧跟着字的照样接
        let page = printed(17, &["  see docs/design", "  -notes/a.md"]);
        check(
            &page,
            &[(
                path("docs/design-notes/a.md"),
                &[(0, "docs/design"), (1, "-notes/a.md")],
            )],
        );
    }

    #[test]
    fn 左右有竖线的框() {
        let rows = [
            "╭──────────────────────────────────╮",
            "│ Edit file                        │",
            "│                                  │",
            "│   /home/me/kuai/docs/design/ta   │",
            "│   ble-links/dir-1.html           │",
            "│                                  │",
            "│ Do you want to make this edit?   │",
            "╰──────────────────────────────────╯",
        ];
        let target = path("/home/me/kuai/docs/design/table-links/dir-1.html");
        for bar in ["│", "┃", "║"] {
            let rows: Vec<String> = rows.iter().map(|row| row.replace('│', bar)).collect();
            check(
                &page(&rows),
                &[(
                    target.clone(),
                    &[
                        (3, "/home/me/kuai/docs/design/ta"),
                        (4, "ble-links/dir-1.html"),
                    ],
                )],
            );
        }
        // ASCII 的不算
        let rows: Vec<String> = rows.iter().map(|row| row.replace('│', "|")).collect();
        let found = links_at(&page(&rows), 3, 6);
        assert_eq!(found[0].target, path("/home/me/kuai/docs/design/ta"));
    }

    #[test]
    fn 窗口改窄以后终端把表格折开的照样接() {
        let rows = [
            "  ┌────────────────────────┬──────────────┐",
            "  │          版本          │     说明     │",
            "  ├────────────────────────┼──────────────┤",
            "  │ 1 画布                 │              │",
            "  │ (C:/work/kuai/docs/des │ 见 README.md │",
            "  │ ign/table-links/protot │ 里的 notes   │",
            "  │ ype/dir-1.html)        │              │",
            "  └────────────────────────┴──────────────┘",
        ];
        let target = "C:/work/kuai/docs/design/table-links/prototype/dir-1.html";
        // 20 列：表格的一行折成三行
        check(
            &printed(20, &rows),
            &[
                (
                    path(target),
                    &[
                        (12, "C:/work/kuai/do"),
                        (13, "cs/des"),
                        (15, "ign/table-links/"),
                        (16, "protot"),
                        (18, "ype/dir-1.html"),
                    ],
                ),
                (path("README.md"), &[(13, "README.m"), (14, "d")]),
            ],
        );
        for cols in 8..60 {
            let page = printed(cols, &rows);
            let cells = page.lines.iter().flat_map(|line| &line.cells);
            let covered: Vec<Cell> = cells
                .filter(|cell| {
                    let found = links_at(&page, cell.row, cell.col);
                    found
                        .first()
                        .is_some_and(|link| link.target == path(target))
                })
                .copied()
                .collect();
            assert_eq!(string(&covered), target, "{cols} 列");
        }
    }

    #[test]
    fn 不能先问时_程序换行的看着是断开的才用接起来的() {
        let pick = |page: &Page, row, col| {
            let found = links_at(page, row, col);
            (best(&found).unwrap().target.clone(), found[0].likely)
        };
        // 一行放不下的长路径
        let long = printed(
            30,
            &[
                "  open C:/work/kuai/docs/desig",
                "  n/terminal-launcher.html. ok",
            ],
        );
        let joined = path("C:/work/kuai/docs/design/terminal-launcher.html");
        assert_eq!(pick(&long, 0, 10), (joined.clone(), true));
        assert_eq!(pick(&long, 1, 10), (joined, true));
        // 正好写满、下一个词换到了下一行：接起来的一行放得下，不会是断开的
        let two = printed(28, &["  see this file: docs/design", "  notes"]);
        assert_eq!(pick(&two, 0, 20), (path("docs/design"), false));
        let two = printed(28, &["  see https://example.com/a/", "  b/c"]);
        assert_eq!(pick(&two, 0, 20), (url("https://example.com/a/"), true));
        // 一行一个文件
        let list = printed(13, &["  src/aaaa.rs", "  src/bbbb.rs", "  src/cccc.rs"]);
        assert_eq!(pick(&list, 1, 5), (path("src/bbbb.rs"), false));
        // 照上面几行最靠右的地方算写满的
        let narrow = printed(
            60,
            &[
                "● Opened all pages and checked",
                "  C:/work/kuai/docs/design/ssh",
                "  -sync/v2.html",
            ],
        );
        assert_eq!(
            pick(&narrow, 1, 5),
            (path("C:/work/kuai/docs/design/ssh"), false)
        );
    }

    #[test]
    fn 两行各是一个的不接() {
        for (before, after) in [
            ("C:/work/a", "C:/work/b"),
            ("C:/work/a", r"D:\b"),
            ("docs/a", "~/b"),
            ("https://example.com/a", "https://example.com/b"),
            ("src/a.rs", "src/b.rs"),
            ("src/a.rs", "里的函数"),
            ("(docs/a.md", "for"),
            ("src/a.rs", "for)"),
        ] {
            assert!(apart(before, after), "{before} {after}");
        }
        for (before, after) in [
            ("C:/work/a", "bc/d"),
            ("http", "s://example.com"),
            ("docs/a.ht", "ml"),
            ("(docs/a.htm", "l)"),
            ("(docs/a.htm", "l)里，"),
            ("src/a.js", "on."),
            ("src/a.js", "on"),
            ("src/a.rs", ":12"),
            ("src/a.rs:1", "2"),
            ("https://example.com/a.html", "?tab=b"),
            ("logs/a.log", ".1"),
            ("src/Kuai.C", "ore/a.cs"),
            ("src/Kuai.Ex", "tensions/a.cs"),
            ("src/Kuai.cs", "proj"),
            ("docs/", "a.md"),
        ] {
            assert!(!apart(before, after), "{before} {after}");
        }
        // 从同一个目录写起的照样接起来问
        assert!(twins("crates/fr-core", "crates/fr-term"));
        assert!(twins("/home/me/a", "/home/me/b"));
        assert!(!twins("crates/fr-core", "docs/a"));
        assert!(!twins("s/dir", "s/a"));
    }

    #[test]
    fn 插件加的_折开的接好以后认_和路径撞上时照先后排() {
        use crate::link_rule::tests::rules;
        let rules = rules();
        let at = |page: &Page, row: i32, col: usize| -> Vec<(String, Vec<Piece>)> {
            (super::links_at(page, row, col, &rules).into_iter())
                .map(|found| {
                    let text = match found.target {
                        Target::Rule { text, .. } => format!("规则 {text}"),
                        Target::Path { path, .. } => path,
                        Target::Url(url) => url,
                    };
                    (text, found.pieces)
                })
                .collect()
        };
        let first = |page: &Page, row, col| at(page, row, col).remove(0);
        // 终端自己折开的
        let soft = printed(12, &["see CORE-1234 now"]);
        let whole = ("规则 CORE-1234".to_string(), {
            vec![piece(&soft, 0, "CORE-123"), piece(&soft, 1, "4")]
        });
        assert_eq!(first(&soft, 0, 5), whole);
        assert_eq!(first(&soft, 1, 0), whole);
        assert_eq!(at(&soft, 0, 1), []);
        // 格子里折开的
        let cell = page(&column(7, "WAREHOUSE-1234"));
        let whole = ("规则 WAREHOUSE-1234".to_string(), {
            vec![piece(&cell, 1, "WAREHOU"), piece(&cell, 2, "SE-1234")]
        });
        assert_eq!(first(&cell, 1, 3), whole);
        assert_eq!(first(&cell, 2, 3), whole);
        // 正好写满一行、后面另有一个词
        let two = page(&column(7, "CORE-12done"));
        assert_eq!(first(&two, 1, 3).0, "规则 CORE-12");
        // 程序自己换行断开的不接
        let hard = printed(10, &["see CORE-1", "234 now"]);
        assert_eq!(first(&hard, 0, 5).0, "规则 CORE-1");
        assert_eq!(at(&hard, 1, 0), []);
        // 网址、带扩展名和行号的路径在前，别的路径在后；都留着
        let line = page(&["src/CORE-7.rs feature/CORE-8 a/CORE-9:3 https://x.dev/CORE-10"]);
        let names = |col| -> Vec<String> {
            let found = at(&line, 0, col).into_iter();
            found.map(|(text, _)| text).collect()
        };
        assert_eq!(names(5), ["src/CORE-7.rs", "规则 CORE-7"]);
        assert_eq!(names(24), ["规则 CORE-8", "feature/CORE-8"]);
        assert_eq!(names(16), ["feature/CORE-8"]);
        assert_eq!(names(32), ["a/CORE-9", "规则 CORE-9"]);
        assert_eq!(names(57), ["https://x.dev/CORE-10", "规则 CORE-10"]);
    }
}
