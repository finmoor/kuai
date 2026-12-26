//! 暂存用的 diff 视图的数据：每行显示什么、选中了哪些行、按选择生成部分补丁。
//!
//! 选行和 Fork 一样：单击选一行，Shift 加单击选一段，Ctrl 加单击增减一行，按住拖动选一段，
//! 双击选中整块。只有增加、删除的行能选，上下文行不能选。

use fr_core::i18n::tr;
use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

use fr_core::patch::{self, FileDiff, LineKind};
use fr_core::repo::DiffAsk;
use fr_core::status::Entry;
use fr_core::write;
use gpui_kit::component::Rope;
use gpui_kit::component::diff::{DiffLinePosition, DiffLineRange, DiffSide};
use gpui_kit::component::highlighter::{HighlightTheme, SyntaxHighlighter};
use gpui_kit::{HighlightStyle, SharedString, UniformListScrollHandle};

use super::changes::Area;
use super::inline_diff::{self, Marks};

/// 一行最多显示这么多字符，超长的行（比如压缩过的 js）后面截掉；生成补丁时用的是原样字节，不受影响
const MAX_CHARS: usize = 4000;

/// 代码行加起来超过这么多字节就不做语法高亮（高亮在界面线程上算）
const MAX_HIGHLIGHT_BYTES: usize = 400_000;

/// 最多给这么多对行算行内差异（也在界面线程上算）
const MAX_INLINE_PAIRS: usize = 2000;

/// 一行里的语法高亮：字节范围和样式
pub(super) type LineHighlights = Vec<(Range<usize>, HighlightStyle)>;

/// 头部里值得显示的行
const SHOWN_HEADERS: [&[u8]; 10] = [
    b"old mode",
    b"new mode",
    b"new file mode",
    b"deleted file mode",
    b"rename from",
    b"rename to",
    b"copy from",
    b"copy to",
    b"similarity index",
    b"Binary files",
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Row {
    /// 头部信息（改名、权限、二进制）
    Meta,
    Hunk(usize),
    /// 块下标、行下标
    Line(usize, usize),
}

/// 搜索用的一个改动行：视图里第几行、是不是删掉的那一边、那一边的行号、显示的字。
pub(super) struct SearchLine {
    pub(super) row: usize,
    pub(super) old: bool,
    pub(super) line: u32,
    pub(super) text: SharedString,
}

/// 解析好的一份改动（[`StageDiff::parse`]，大的在后台线程上做），配上界面的东西成 [`StageDiff`]。
pub(super) struct Parsed {
    file: FileDiff,
    typechange: bool,
    rows: Vec<Row>,
    texts: Vec<SharedString>,
    inline: Vec<Marks>,
    widest: Option<usize>,
    notice: Option<SharedString>,
    source: Vec<u8>,
    lines: Arc<Vec<SearchLine>>,
}

pub(super) struct StageDiff {
    pub(super) area: Area,
    pub(super) entry: Entry,
    pub(super) file: FileDiff,
    /// diff 里不止一个文件：文件类型改了（git 写成删掉一个、新建一个）。几段的块都接在
    /// `file.hunks` 里显示，只能对整个文件操作
    typechange: bool,
    pub(super) rows: Vec<Row>,
    /// 每行显示的文字
    pub(super) texts: Vec<SharedString>,
    /// 每行的语法高亮；没有高亮时是空的
    pub(super) highlights: Vec<LineHighlights>,
    /// 高亮是按深色还是浅色主题算的；还没算过时为空
    pub(super) highlighted_dark: Option<bool>,
    /// 每行里相对配对的那一行改了的部分（行内差异）；没有时是空的
    pub(super) inline: Vec<Marks>,
    pub(super) selected: Vec<bool>,
    anchor: Option<usize>,
    /// 键盘上下键现在停在哪一行
    cursor: Option<usize>,
    pub(super) dragging: bool,
    last_drag: Option<usize>,
    /// 最长的一行，列表按它定宽度，长行可以横向滚动
    pub(super) widest: Option<usize>,
    pub(super) scroll: UniformListScrollHandle,
    /// 不能按块、按行操作的原因
    pub(super) notice: Option<SharedString>,
    pub(super) error: Option<SharedString>,
    /// git 给的原始 diff，重读时拿来比较有没有变
    pub(super) source: Vec<u8>,
    /// 搜索用的改动行：交给后台去找，不用在界面线程上扫
    pub(super) lines: Arc<Vec<SearchLine>>,
    /// 这份改动是怎么读的、kuaid 回的 `rev`：按块、按行操作时交回去，kuaid 核对还是这一份
    basis: Option<(DiffAsk, String)>,
}

impl StageDiff {
    /// 记下这份改动是怎么读的（见 `basis` 字段）。
    pub(super) fn with_basis(self, ask: DiffAsk, rev: String) -> Self {
        Self {
            basis: Some((ask, rev)),
            ..self
        }
    }

    /// 按块（给了 `hunk`）或选中的行做 `action` 的写请求；不知道怎么读的（读失败的）没有。
    pub(super) fn apply(
        &self,
        action: write::ApplyAction,
        hunk: Option<usize>,
    ) -> Option<write::Apply> {
        let (ask, rev) = self.basis.clone()?;
        let lines = match hunk {
            Some(_) => Vec::new(),
            None => (self.rows.iter().zip(&self.selected))
                .filter_map(|(row, selected)| match (row, selected) {
                    (Row::Line(h, l), true) => Some((*h, *l)),
                    _ => None,
                })
                .collect(),
        };
        Some(write::Apply {
            action,
            from: ask.from,
            to: ask.to,
            paths: ask.paths,
            context: ask.context,
            rev,
            hunk,
            lines,
        })
    }

    pub(super) fn new(
        area: Area,
        entry: Entry,
        out: &[u8],
        scroll: UniformListScrollHandle,
    ) -> Self {
        Self::from_parsed(area, entry, Self::parse(out), scroll)
    }

    /// 解析、逐行解码、算行内差异：不碰界面，大的补丁放到后台线程上做。
    pub(super) fn parse(out: &[u8]) -> Parsed {
        let mut parts = patch::parse(out).into_iter();
        let mut file = parts.next().unwrap_or_default();
        // 文件类型改了：git 写成先删掉一个、再新建一个。后面几段的块接到第一段后面，
        // 每段先写自己的头部（「deleted file mode」「new file mode」）
        let mut sections = vec![(file.header.clone(), 0..file.hunks.len())];
        for part in parts {
            let start = file.hunks.len();
            file.hunks.extend(part.hunks);
            sections.push((part.header, start..file.hunks.len()));
        }
        let typechange = sections.len() > 1;
        let mut rows = Vec::new();
        let mut texts = Vec::new();
        if file.is_combined() {
            // 冲突时的组合 diff 不能按行操作，原样显示
            for line in out.split(|&b| b == b'\n').take(20_000) {
                rows.push(Row::Meta);
                texts.push(display(line));
            }
        } else {
            for (header, hunks) in sections {
                for line in &header {
                    if SHOWN_HEADERS.iter().any(|p| line.starts_with(p)) {
                        rows.push(Row::Meta);
                        texts.push(display(line));
                    }
                }
                for hi in hunks {
                    let hunk = &file.hunks[hi];
                    rows.push(Row::Hunk(hi));
                    texts.push(hunk.title().into());
                    for (li, line) in hunk.lines.iter().enumerate() {
                        rows.push(Row::Line(hi, li));
                        texts.push(display(&line.content));
                    }
                }
            }
        }
        let notice: Option<SharedString> = if file.is_combined() {
            Some(tr("存在冲突。若已在外部解决，请点击「标记为已解决」。").into())
        } else if typechange {
            Some(tr("文件类型已更改，仅支持整文件操作").into())
        } else if file.is_binary() {
            Some(tr("二进制文件，仅支持整个文件操作").into())
        } else if file.hunks.is_empty() {
            Some(if out.is_empty() {
                tr("没有内容改动").into()
            } else {
                tr("无文本改动，仅支持整文件操作").into()
            })
        } else {
            None
        };
        let widest = texts
            .iter()
            .enumerate()
            .max_by_key(|(_, t)| t.len())
            .map(|(i, _)| i);
        let inline = if file.is_combined() {
            Vec::new()
        } else {
            inline_marks(&file, &rows, &texts)
        };
        let lines = (rows.iter().enumerate())
            .filter_map(|(row, kind)| {
                let Row::Line(hunk, line) = *kind else {
                    return None;
                };
                let line = file.hunks.get(hunk)?.lines.get(line)?;
                let old = line.kind == LineKind::Removed;
                Some(SearchLine {
                    row,
                    old,
                    line: if old { line.old_no } else { line.new_no }.unwrap_or(0),
                    text: texts.get(row)?.clone(),
                })
            })
            .collect();
        Parsed {
            file,
            typechange,
            rows,
            texts,
            inline,
            widest,
            notice,
            source: out.to_vec(),
            lines: Arc::new(lines),
        }
    }

    /// 解析好的配上界面的东西。
    pub(super) fn from_parsed(
        area: Area,
        entry: Entry,
        parsed: Parsed,
        scroll: UniformListScrollHandle,
    ) -> Self {
        let Parsed {
            file,
            typechange,
            rows,
            texts,
            inline,
            widest,
            notice,
            source,
            lines,
        } = parsed;
        Self {
            area,
            entry,
            file,
            typechange,
            selected: vec![false; rows.len()],
            rows,
            texts,
            highlights: Vec::new(),
            highlighted_dark: None,
            inline,
            anchor: None,
            cursor: None,
            dragging: false,
            last_drag: None,
            widest,
            scroll,
            notice,
            error: None,
            source,
            lines,
            basis: None,
        }
    }

    /// git 给的原始 diff（并排着看时交给组件库再解析一遍）。
    pub(super) fn source(&self) -> &[u8] {
        &self.source
    }

    /// 并排着看时，组件库那边选中了一段行：把这段里的改动行标成选中，后面暂存、丢弃用的还是这份标记。
    /// 同一边的范围只算那一边的行（左边是删除的行，右边是增加的行）；从一边拖到另一边的，
    /// 按改动在补丁里的先后算中间的全部改动行。
    pub(super) fn select_lines(&mut self, range: Option<&DiffLineRange>) {
        self.clear();
        self.anchor = None;
        self.cursor = None;
        let Some(range) = range else {
            return;
        };
        let number = |row: &Row, side: DiffSide| match row {
            Row::Line(h, l) => {
                let line = &self.file.hunks[*h].lines[*l];
                match side {
                    DiffSide::Original => line.old_no,
                    DiffSide::Modified => line.new_no,
                }
            }
            _ => None,
        };
        if range.side() == range.end_side() {
            let side = range.side();
            let (lo, hi) = (
                range.start().min(range.end()) as u32,
                range.start().max(range.end()) as u32,
            );
            let wanted = match side {
                DiffSide::Original => LineKind::Removed,
                DiffSide::Modified => LineKind::Added,
            };
            for ix in 0..self.rows.len() {
                let Row::Line(h, l) = self.rows[ix] else {
                    continue;
                };
                let hit = number(&self.rows[ix], side).is_some_and(|n| (lo..=hi).contains(&n));
                if hit && self.file.hunks[h].lines[l].kind == wanted {
                    self.selected[ix] = true;
                }
            }
            return;
        }
        let find = |side: DiffSide, line: usize| {
            self.rows
                .iter()
                .position(|row| number(row, side) == Some(line as u32))
        };
        if let (Some(a), Some(b)) = (
            find(range.side(), range.start()),
            find(range.end_side(), range.end()),
        ) {
            self.select_range(a, b);
        }
    }

    /// 这个 diff 是不是就是 `out` 解析出来的。
    pub(super) fn same_source(&self, area: Area, path: &str, out: &[u8]) -> bool {
        self.error.is_none() && self.area == area && self.entry.path == path && self.source == out
    }

    pub(super) fn failed(
        area: Area,
        entry: Entry,
        error: SharedString,
        scroll: UniformListScrollHandle,
    ) -> Self {
        Self {
            area,
            entry,
            file: FileDiff::default(),
            typechange: false,
            rows: Vec::new(),
            texts: Vec::new(),
            highlights: Vec::new(),
            highlighted_dark: None,
            inline: Vec::new(),
            selected: Vec::new(),
            anchor: None,
            cursor: None,
            dragging: false,
            last_drag: None,
            widest: None,
            scroll,
            notice: None,
            error: Some(error),
            source: Vec::new(),
            lines: Arc::default(),
            basis: None,
        }
    }

    /// 给代码行加语法高亮。按文件扩展名认语言，不认识的不高亮。
    ///
    /// 把所有代码行（新旧两边混在一起）接成一段文字交给高亮器，再按行拆开。
    /// diff 只是文件的片段，语法树不完整，但 tree-sitter 能容错，关键字、字符串、注释都认得出来。
    pub(super) fn highlight(&mut self, theme: &HighlightTheme, dark: bool) {
        self.highlighted_dark = Some(dark);
        let Some(language) = language_for(&self.entry.path) else {
            return;
        };
        if !self.editable() {
            return;
        }
        let mut text = String::new();
        let mut spans: Vec<(usize, Range<usize>)> = Vec::new();
        for (ix, row) in self.rows.iter().enumerate() {
            if let Row::Line(..) = row {
                let start = text.len();
                text.push_str(&self.texts[ix]);
                spans.push((ix, start..text.len()));
                text.push('\n');
            }
        }
        if text.len() > MAX_HIGHLIGHT_BYTES {
            return;
        }
        let mut highlighter = SyntaxHighlighter::new(language);
        highlighter.update(None, &Rope::from_str(&text), None);
        let styles = highlighter.styles(&(0..text.len()), theme);

        let mut highlights = vec![LineHighlights::new(); self.rows.len()];
        let mut first = 0;
        for (row, span) in spans {
            while first < styles.len() && styles[first].0.end <= span.start {
                first += 1;
            }
            let line = &self.texts[row];
            let mut covered = 0;
            for (range, style) in styles[first..]
                .iter()
                .take_while(|(range, _)| range.start < span.end)
            {
                let start = range.start.max(span.start) - span.start;
                let end = range.end.min(span.end) - span.start;
                // 范围要一个接一个、落在字符边界上，不然画文字时会出错
                if start >= covered
                    && start < end
                    && line.is_char_boundary(start)
                    && line.is_char_boundary(end)
                {
                    highlights[row].push((start..end, *style));
                    covered = end;
                }
            }
        }
        self.highlights = highlights;
    }

    /// 能不能按块、按行操作。
    pub(super) fn editable(&self) -> bool {
        !self.file.hunks.is_empty()
            && !self.file.is_binary()
            && !self.file.is_combined()
            && !self.typechange
    }

    /// 这一行在并排视图里在哪一边、第几行：删掉的在左边（旧），加上的、没变的在右边（新）。
    fn side_line(&self, row: usize) -> Option<(DiffSide, usize)> {
        let Row::Line(h, l) = self.rows.get(row)? else {
            return None;
        };
        let line = &self.file.hunks[*h].lines[*l];
        match line.kind {
            LineKind::Removed => Some((DiffSide::Original, line.old_no? as usize)),
            _ => Some((DiffSide::Modified, line.new_no? as usize)),
        }
    }

    /// 选中的行在并排视图里的范围（在并排视图里用键盘选行时，把选中的画出来）：从第一行到最后
    /// 一行，各在自己那一边；没选中是 None。
    pub(super) fn split_range(&self) -> Option<DiffLineRange> {
        let first = (0..self.rows.len()).find(|ix| self.selected[*ix])?;
        let last = (0..self.rows.len()).rev().find(|ix| self.selected[*ix])?;
        let (side, start) = self.side_line(first)?;
        let (end_side, end) = self.side_line(last)?;
        let path = self.entry.path.clone();
        Some(DiffLineRange::new(path, side, start, end).with_end_side(end_side))
    }

    /// 并排视图滚到这一行用的位置。
    pub(super) fn split_position(&self, row: usize) -> Option<DiffLinePosition> {
        let (side, line) = self.side_line(row)?;
        Some(DiffLinePosition::new(self.entry.path.clone(), side, line))
    }

    fn selectable(&self, row: usize) -> bool {
        match self.rows.get(row) {
            Some(Row::Line(h, l)) => self.file.hunks[*h].lines[*l].kind != LineKind::Context,
            _ => false,
        }
    }

    /// 鼠标按下：单击选一行，Shift 选一段，Ctrl 增减一行，双击选整块。
    pub(super) fn press(&mut self, row: usize, shift: bool, ctrl: bool, clicks: usize) {
        if !self.editable() || row >= self.rows.len() {
            return;
        }
        if clicks >= 2 {
            if let Row::Line(h, _) | Row::Hunk(h) = self.rows[row] {
                self.select_hunk(h);
            }
            self.dragging = false;
            return;
        }
        match self.anchor {
            Some(anchor) if shift => {
                if !ctrl {
                    self.clear();
                }
                self.select_range(anchor, row);
            }
            _ if ctrl => {
                if self.selectable(row) {
                    self.selected[row] = !self.selected[row];
                }
                self.anchor = Some(row);
            }
            _ => {
                self.clear();
                if self.selectable(row) {
                    self.selected[row] = true;
                }
                self.anchor = Some(row);
            }
        }
        self.dragging = true;
        self.last_drag = Some(row);
        self.cursor = Some(row);
    }

    /// 键盘上下键：挪到上一个、下一个改动行并选中它；`extend`（按着 Shift）时从起点连选到这里。
    /// 返回挪到的行，用来滚动；已经到头返回 None。
    pub(super) fn step(&mut self, down: bool, extend: bool) -> Option<usize> {
        if !self.editable() {
            return None;
        }
        let rows = self.rows.len();
        let next = match (self.cursor.or(self.anchor), down) {
            (None, true) => (0..rows).find(|row| self.selectable(*row)),
            (None, false) => (0..rows).rev().find(|row| self.selectable(*row)),
            (Some(at), true) => (at + 1..rows).find(|row| self.selectable(*row)),
            (Some(at), false) => (0..at.min(rows)).rev().find(|row| self.selectable(*row)),
        }?;
        self.clear();
        match self.anchor {
            Some(anchor) if extend => self.select_range(anchor, next),
            _ => {
                self.selected[next] = true;
                self.anchor = Some(next);
            }
        }
        self.cursor = Some(next);
        Some(next)
    }

    /// 按住拖到某一行：选中从起点到这一行。选择变了返回 true。
    pub(super) fn drag_to(&mut self, row: usize) -> bool {
        if self.last_drag == Some(row) || row >= self.rows.len() {
            return false;
        }
        self.last_drag = Some(row);
        let Some(anchor) = self.anchor else {
            return false;
        };
        self.clear();
        self.select_range(anchor, row);
        true
    }

    fn select_range(&mut self, a: usize, b: usize) {
        for row in a.min(b)..=a.max(b) {
            if self.selectable(row) {
                self.selected[row] = true;
            }
        }
    }

    fn select_hunk(&mut self, hunk: usize) {
        self.clear();
        for row in 0..self.rows.len() {
            if matches!(self.rows[row], Row::Line(h, _) if h == hunk) && self.selectable(row) {
                self.selected[row] = true;
            }
        }
    }

    fn clear(&mut self) {
        self.selected.fill(false);
    }

    /// 加了几行、删了几行。
    pub(super) fn counts(&self) -> (usize, usize) {
        let lines = self.file.hunks.iter().flat_map(|hunk| &hunk.lines);
        lines.fold((0, 0), |(added, removed), line| match line.kind {
            LineKind::Added => (added + 1, removed),
            LineKind::Removed => (added, removed + 1),
            LineKind::Context => (added, removed),
        })
    }

    pub(super) fn selected_count(&self) -> usize {
        self.selected.iter().filter(|s| **s).count()
    }

    pub(super) fn hunk_changed_count(&self, hunk: usize) -> usize {
        self.file.hunks.get(hunk).map_or(0, |h| {
            h.lines
                .iter()
                .filter(|l| l.kind != LineKind::Context)
                .count()
        })
    }

    /// 按选择生成补丁：给了 `hunk` 就是整块，否则是选中的行。没选中改动时返回 None。
    pub(super) fn patch(&self, reverse: bool, hunk: Option<usize>) -> Option<Vec<u8>> {
        match hunk {
            Some(h) => self.file.partial(reverse, |hi, _| hi == h),
            None => {
                let picked: HashSet<(usize, usize)> = self
                    .rows
                    .iter()
                    .zip(&self.selected)
                    .filter_map(|(row, selected)| match (row, selected) {
                        (Row::Line(h, l), true) => Some((*h, *l)),
                        _ => None,
                    })
                    .collect();
                self.file.partial(reverse, |h, l| picked.contains(&(h, l)))
            }
        }
    }
}

/// 给每一行算行内差异。一块里连着的删除行后面紧跟着增加行，就按顺序一一配对来比。
fn inline_marks(file: &FileDiff, rows: &[Row], texts: &[SharedString]) -> Vec<Marks> {
    let mut marks = vec![Marks::new(); rows.len()];
    // 块标题在第几行：块里第 l 行就在它后面第 l + 1 行
    let mut starts = vec![0usize; file.hunks.len()];
    for (ix, row) in rows.iter().enumerate() {
        if let Row::Hunk(h) = row {
            starts[*h] = ix;
        }
    }
    let mut budget = MAX_INLINE_PAIRS;
    for (h, hunk) in file.hunks.iter().enumerate() {
        let lines = &hunk.lines;
        let mut at = 0;
        while at < lines.len() {
            if lines[at].kind != LineKind::Removed {
                at += 1;
                continue;
            }
            let removed = lines[at..]
                .iter()
                .take_while(|line| line.kind == LineKind::Removed)
                .count();
            let added = lines[at + removed..]
                .iter()
                .take_while(|line| line.kind == LineKind::Added)
                .count();
            for k in 0..removed.min(added) {
                if budget == 0 {
                    return marks;
                }
                budget -= 1;
                let (old_row, new_row) = (starts[h] + 1 + at + k, starts[h] + 1 + at + removed + k);
                let (old, new) = inline_diff::pair(&texts[old_row], &texts[new_row]);
                marks[old_row] = old;
                marks[new_row] = new;
            }
            at += removed + added;
        }
    }
    marks
}

/// 按文件扩展名（或文件名）认语言，返回高亮器认识的名字。
fn language_for(path: &str) -> Option<&'static str> {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    let by_name = match name.as_str() {
        "makefile" | "gnumakefile" => Some("make"),
        "cmakelists.txt" => Some("cmake"),
        "dockerfile" | ".bashrc" | ".zshrc" | ".profile" => Some("bash"),
        "cargo.lock" => Some("toml"),
        _ => None,
    };
    if by_name.is_some() {
        return by_name;
    }
    let (_, extension) = name.rsplit_once('.')?;
    Some(match extension {
        "rs" => "rust",
        "py" | "pyi" => "python",
        "js" | "mjs" | "cjs" | "jsx" => "javascript",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "tsx",
        "go" => "go",
        "c" | "h" => "c",
        "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" => "cpp",
        "cs" => "csharp",
        "java" => "java",
        "kt" | "kts" => "kotlin",
        "rb" => "ruby",
        "php" => "php",
        "swift" => "swift",
        "scala" => "scala",
        "lua" => "lua",
        "zig" => "zig",
        "ex" | "exs" => "elixir",
        "sh" | "bash" | "zsh" => "bash",
        "sql" => "sql",
        "json" | "jsonc" => "json",
        "yaml" | "yml" => "yaml",
        "toml" => "toml",
        "md" | "mdx" | "markdown" => "markdown",
        "html" | "htm" | "vue" => "html",
        "css" | "scss" => "css",
        "svelte" => "svelte",
        "proto" => "proto",
        "graphql" | "gql" => "graphql",
        "cmake" => "cmake",
        "mk" => "make",
        _ => return None,
    })
}

/// 显示用的文字：不是 UTF-8 的字节显示成替换字符，Tab 换成 4 个空格，去掉行尾的 `\r`。
fn display(bytes: &[u8]) -> SharedString {
    let text = fr_ui::text::decode(bytes);
    let text = text.strip_suffix('\r').unwrap_or(&text);
    // Tab 照设置里的宽度对齐到整数倍
    let width = fr_ui::text::tab_width();
    let mut out = String::with_capacity(text.len());
    let mut column = 0;
    for (i, ch) in text.chars().enumerate() {
        if i >= MAX_CHARS {
            out.push('…');
            break;
        }
        if ch == '\t' {
            let pad = width - column % width;
            out.extend(std::iter::repeat_n(' ', pad));
            column += pad;
        } else {
            out.push(ch);
            column += 1;
        }
    }
    out.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "diff --git a/a.txt b/a.txt
--- a/a.txt
+++ b/a.txt
@@ -1,3 +1,3 @@
 1
-2
+two
 3
@@ -10,2 +10,3 @@
 10
+x
 11
";

    fn view() -> StageDiff {
        let entry = Entry {
            path: "a.txt".into(),
            orig_path: None,
            staged: None,
            unstaged: Some(fr_core::status::Kind::Modified),
            submodule: false,
            index: None,
        };
        StageDiff::new(
            Area::Unstaged,
            entry,
            DIFF.as_bytes(),
            UniformListScrollHandle::new(),
        )
    }

    #[test]
    fn 文件类型改了两段都显示() {
        // 暂存区里是符号链接、磁盘上是普通文件：git 写成删掉链接、新建文件两段
        let out = "diff --git a/link b/link
deleted file mode 120000
index 1111111..0000000
--- a/link
+++ /dev/null
@@ -1 +0,0 @@
-target.txt
\\ No newline at end of file
diff --git a/link b/link
new file mode 100644
index 0000000..2222222
--- /dev/null
+++ b/link
@@ -0,0 +1,2 @@
+现在是普通文件
+第二行
";
        let entry = Entry {
            path: "link".into(),
            orig_path: None,
            staged: None,
            unstaged: Some(fr_core::status::Kind::TypeChanged),
            submodule: false,
            index: None,
        };
        let v = StageDiff::new(
            Area::Unstaged,
            entry,
            out.as_bytes(),
            UniformListScrollHandle::new(),
        );
        let texts: Vec<&str> = v.texts.iter().map(|t| &**t).collect();
        assert_eq!(
            texts,
            [
                "deleted file mode 120000",
                v.file.hunks[0].title().as_str(),
                "target.txt",
                "new file mode 100644",
                v.file.hunks[1].title().as_str(),
                "现在是普通文件",
                "第二行",
            ]
        );
        assert_eq!(v.rows[4], Row::Hunk(1));
        assert_eq!(v.rows[6], Row::Line(1, 1));
        assert!(!v.editable());
        assert!(v.notice.is_some());
    }

    #[test]
    fn 行的排列和可选的行() {
        let v = view();
        // 块标题 + 4 行，块标题 + 3 行
        assert_eq!(v.rows.len(), 9);
        assert_eq!(v.rows[0], Row::Hunk(0));
        assert_eq!(&*v.texts[2], "2");
        assert!(!v.selectable(1));
        assert!(v.selectable(2) && v.selectable(3));
        assert!(v.editable());
    }

    #[test]
    fn 单击shift和ctrl选行() {
        let mut v = view();
        v.press(2, false, false, 1);
        assert_eq!(v.selected_count(), 1);
        // Shift 选到第二块的 +x：中间的上下文行和块标题不算
        v.press(7, true, false, 1);
        assert_eq!(v.selected_count(), 3);
        // Ctrl 去掉 +two
        v.press(3, false, true, 1);
        assert_eq!(v.selected_count(), 2);
        let patch = String::from_utf8(v.patch(false, None).unwrap()).unwrap();
        // 暂存时没选中的 +two 去掉（暂存区里本来没有它），不是变成上下文
        assert!(patch.contains(" 1\n-2\n 3\n"), "{patch}");
        assert!(patch.contains("+x\n"));
    }

    #[test]
    fn 上下键在改动行之间走() {
        let mut diff = view();
        let first = diff.step(true, false).unwrap();
        assert!(diff.selectable(first));
        assert_eq!(diff.selected_count(), 1);
        let second = diff.step(true, false).unwrap();
        assert!(second > first && diff.selected[second] && !diff.selected[first]);
        // 按着 Shift 往回走：从起点连选
        let back = diff.step(false, true).unwrap();
        assert_eq!(back, first);
        assert_eq!(diff.selected_count(), 2);
        // 到头了不动
        assert_eq!(diff.step(false, false), None);
    }

    #[test]
    fn 配对的行有行内差异() {
        let v = view();
        // 第 2 行是 -2，第 3 行是 +two：差得太多，不标
        assert!(v.inline[2].is_empty() && v.inline[3].is_empty());
        let diff = "diff --git a/a.rs b/a.rs
--- a/a.rs
+++ b/a.rs
@@ -1,4 +1,4 @@
 fn main() {
-    let count = items.len();
-    print(count);
+    let total = items.len();
+    print(total);
 }
";
        let entry = Entry {
            path: "a.rs".into(),
            orig_path: None,
            staged: None,
            unstaged: Some(fr_core::status::Kind::Modified),
            submodule: false,
            index: None,
        };
        let v = StageDiff::new(
            Area::Unstaged,
            entry,
            diff.as_bytes(),
            UniformListScrollHandle::new(),
        );
        // 行：块标题、上下文、两行删除、两行增加、上下文
        let marked = |row: usize| -> Vec<&str> {
            v.inline[row]
                .iter()
                .map(|range| &v.texts[row][range.clone()])
                .collect()
        };
        assert_eq!(marked(2), ["count"]);
        assert_eq!(marked(3), ["count"]);
        assert_eq!(marked(4), ["total"]);
        assert_eq!(marked(5), ["total"]);
        assert!(v.inline[1].is_empty() && v.inline[6].is_empty());
    }

    #[test]
    fn 并排时按行号选中改动行() {
        let mut v = view();
        // 左边（旧的）第 1 到 3 行：只有删除的那一行（-2）算
        v.select_lines(Some(&DiffLineRange::new("a.txt", DiffSide::Original, 1, 3)));
        assert_eq!(v.selected_count(), 1);
        assert!(v.selected[2]);
        // 右边（新的）第 11 到 2 行，倒着拖也行：+two 和 +x
        v.select_lines(Some(&DiffLineRange::new(
            "a.txt",
            DiffSide::Modified,
            11,
            2,
        )));
        assert_eq!(v.selected_count(), 2);
        assert!(v.selected[3] && v.selected[7]);
        // 从左边第 2 行拖到右边第 2 行：-2 和 +two
        let across =
            DiffLineRange::new("a.txt", DiffSide::Original, 2, 2).with_end_side(DiffSide::Modified);
        v.select_lines(Some(&across));
        assert_eq!(v.selected_count(), 2);
        assert!(v.selected[2] && v.selected[3]);
        v.select_lines(None);
        assert_eq!(v.selected_count(), 0);
    }

    #[test]
    fn 拖动和双击() {
        let mut v = view();
        v.press(2, false, false, 1);
        assert!(v.drag_to(3));
        assert!(!v.drag_to(3));
        assert_eq!(v.selected_count(), 2);
        v.press(7, false, false, 2);
        assert_eq!(v.selected_count(), 1);
        assert!(!v.dragging);
    }
}
