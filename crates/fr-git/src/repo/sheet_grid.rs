//! 表格（Excel、CSV 的预览，见 [`super::preview`]）：照文件里的样子画（[`fr_core::preview::Look`]：底色、字色、
//! 对齐、合并、列宽行高、冻结和隐藏），没有样子的（CSV）是普通的表。网页的 `SheetView.tsx` 同一套画法。
//!
//! 组件库的表格一行一样高、不能合并，这里自己画：每一帧照滚到哪算出看得见的行列，分成四块（滚动的，冻结的行、
//! 列和两者交叉的一角）各自裁掉伸出去的，合并的格子跨过冻结线时两块里各画一次。底色、格线、字直接画在画布上，
//! 有字的格子另放一个看不见的元素（读屏、悬停看全文、测试找它，编号照 Excel 的写法：`cell-B2`）。
//!
//! - 列宽：文件里写了的照它，没写的照这一列最宽的一格量，最多 [`COL_MAX`]。放不下的长文字往右边的空格子里伸，
//!   伸不过去的截断。
//! - 选择：拖动、Shift 加点击选一块（碰到合并的整块算进来），点行号、列号选整行、整列，Ctrl+A 全选。选中几格
//!   数字时状态条上写求和（[`Grid::tally`]），Ctrl+C、右键「复制」是制表符分隔的。
//! - 行列照文件里的数，从 0 起；算法在 [`super::sheet_math`]。

use std::cell::Cell;
use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use fr_core::i18n::tr;
use fr_core::preview::{self, Align, CellStyle, Look, Preview, Sheet, Valign};
use fr_ui::ui;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarHandle};
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::sheet_math::{self, At, Block, Edges, Owners};

/// 工作表的一个标签。
pub(super) struct SheetTab {
    pub(super) name: SharedString,
    /// 停上去写的全文
    pub(super) tip: SharedString,
    /// 名字后面的小牌（看改动时改了几处），和它的颜色
    pub(super) chip: Option<(SharedString, Hsla)>,
    /// 文件里藏着的：淡一档
    pub(super) hidden: bool,
}

/// 工作表的标签（原型 `.sheets`）：放不下时横着滚。只有一张、没有名字的（CSV）不画。
pub(super) fn sheet_tabs<V: 'static>(
    tabs: Vec<SheetTab>,
    at: usize,
    scroll: &ScrollHandle,
    pick: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) + Clone + 'static,
    cx: &mut Context<V>,
) -> Option<AnyElement> {
    if tabs.iter().all(|tab| tab.name.is_empty()) && tabs.len() < 2 {
        return None;
    }
    let theme = cx.theme();
    let (fg, muted, active, act, hover) = (
        theme.foreground,
        theme.muted_foreground,
        theme.list_active,
        theme.link,
        theme.list_hover,
    );
    let dim = ui::tones(cx).dim;
    let tabs = tabs.into_iter().enumerate().map(|(ix, tab)| {
        let (on, pick) = (ix == at, pick.clone());
        h_flex()
            .id(("sheet-tab", ix))
            .test_support()
            .flex_none()
            .h(px(26.))
            .max_w(px(240.))
            .px(px(12.))
            .rounded(px(8.))
            .text_color(match (on, tab.hidden) {
                (true, _) => act,
                (false, true) => dim,
                (false, false) => muted,
            })
            .when(tab.hidden, |tab| tab.italic())
            .when(on, |tab| tab.bg(active).font_weight(FontWeight::MEDIUM))
            .when(!on, |tab| {
                tab.cursor_pointer()
                    .hover(|s| s.bg(hover).text_color(fg))
                    .on_click(cx.listener(move |this, _, window, cx| pick(this, ix, window, cx)))
            })
            .child(match tab.tip == tab.name {
                true => ui::clipped("sheet-name", tab.name).into_any_element(),
                // 提示里不止名字：总能看
                false => div()
                    .id("sheet-name")
                    .min_w_0()
                    .truncate()
                    .child(ui::one_line(tab.name))
                    .tooltip(move |window, cx| ui::tip(tab.tip.clone(), window, cx))
                    .into_any_element(),
            })
            .children(tab.chip.map(|(text, color)| {
                div()
                    .flex_none()
                    .ml(px(7.))
                    .text_size(ui::text_px(12.))
                    .text_color(color)
                    .child(text)
            }))
    });
    Some(
        h_flex()
            .id("sheet-tabs")
            .flex_none()
            .h(px(38.))
            .px(px(10.))
            .gap(px(2.))
            .text_size(ui::text_px(13.))
            .overflow_x_scroll()
            .track_scroll(scroll)
            .children(tabs)
            .into_any_element(),
    )
}

/// 一行的高度（原型 `.grid td`）
pub(super) const ROW: f32 = 26.;
/// 列宽的上下限；格子左右各留这么多
pub(super) const COL_MAX: f32 = 320.;
pub(super) const COL_MIN: f32 = 48.;
pub(super) const PAD: f32 = 10.;
pub(super) const FONT: f32 = 12.5;
/// 缩进一级往里让这么多
const INDENT: f32 = 9.;
/// 长文字最多往右伸过这么多个空格子
const REACH: usize = 30;
/// 拖到框外时，隔这么久滚一次，一次最多这么远
const DRAG_TICK: Duration = Duration::from_millis(30);
const DRAG_STEP: f32 = 48.;

/// 格子里最宽的字放得下要多宽，量列宽用。
pub(super) fn wide(text: &str, window: &Window, cx: &App) -> Pixels {
    // 数字有宽有窄：都照 0 量，最宽的那格换成别的日期也放得下
    let text = text.replace(|ch: char| ch.is_ascii_digit(), "0");
    // 列名是粗的：都照粗的量，差不了几个像素
    text_width(text, FontWeight::SEMIBOLD, window, cx)
}

/// 格子里的一行字有多宽。
pub(super) fn text_width(text: String, weight: FontWeight, window: &Window, cx: &App) -> Pixels {
    let run = TextRun {
        len: text.len(),
        font: Font {
            weight,
            ..font(cx.theme().font_family.clone())
        },
        color: black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let size = ui::text_px(FONT).to_pixels(window.rem_size());
    (window.text_system())
        .shape_line(SharedString::from(text), size, &[run], None)
        .width
}

/// 选中的一块：从哪格拖到哪格。
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pick {
    from: At,
    to: At,
}

/// 指着的是格子，还是行号、列号（选整行、整列）、左上角（全选）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Zone {
    Cell,
    Row,
    Col,
    All,
}

struct Drag {
    zone: Zone,
    /// 鼠标上次在哪
    at: Point<Pixels>,
    /// 停在框外：一直滚着
    rolling: Option<Task<()>>,
}

/// 滚到哪了（往右、往下为正），给滚动条用。
#[derive(Clone, Default)]
struct Scroll(Rc<Cell<Rolled>>);

#[derive(Clone, Copy, Default)]
struct Rolled {
    at: Point<Pixels>,
    view: Bounds<Pixels>,
    content: Size<Pixels>,
}

impl Scroll {
    fn get(&self) -> Rolled {
        self.0.get()
    }

    /// 滚到 `at`，两头停住。
    fn go(&self, at: Point<Pixels>) {
        let now = self.get();
        let most = |content: Pixels, view: Pixels| (content - view).max(Pixels::ZERO);
        let most = point(
            most(now.content.width, now.view.size.width),
            most(now.content.height, now.view.size.height),
        );
        self.0.set(Rolled {
            at: point(
                at.x.clamp(Pixels::ZERO, most.x),
                at.y.clamp(Pixels::ZERO, most.y),
            ),
            ..now
        });
    }

    /// 框、内容多大：变小了的往回滚。
    fn fit(&self, view: Bounds<Pixels>, content: Size<Pixels>) {
        let now = self.get();
        self.0.set(Rolled {
            view,
            content,
            ..now
        });
        self.go(now.at);
    }
}

impl ScrollbarHandle for Scroll {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.get().view
    }

    fn offset(&self) -> Point<Pixels> {
        let at = self.get().at;
        point(-at.x, -at.y)
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        self.go(point(-offset.x, -offset.y));
    }

    fn content_size(&self) -> Size<Pixels> {
        self.get().content
    }
}

/// 一种样式画成什么颜色。
#[derive(Clone, Copy)]
struct Dress {
    fill: Option<Hsla>,
    ink: Hsla,
}

/// 一张工作表。
pub(super) struct Grid {
    preview: Arc<Preview>,
    /// 显示着第几张表
    sheet: usize,
    /// 画几行、几列
    size: At,
    columns: Vec<preview::Column>,
    owners: Owners,
    rows: Edges,
    cols: Edges,
    /// 行号那一列多宽、列号那一行多高
    lead: f64,
    head: f64,
    /// 照多大的字量的：界面缩放、换了字体以后重量
    measured: (Pixels, SharedString),
    /// 各种样式的颜色，照哪种底色、字色算的
    dresses: Vec<Dress>,
    dressed: Option<(Hsla, Hsla)>,
    hits: HashSet<At>,
    now: Option<At>,
    pick: Option<Pick>,
    drag: Option<Drag>,
    /// 选中的几格数字的求和
    tally: String,
    scroll: Scroll,
    focus: FocusHandle,
}

impl Grid {
    pub(super) fn new(preview: Arc<Preview>, sheet: usize, cx: &mut Context<Self>) -> Self {
        let mut grid = Self {
            preview,
            sheet: 0,
            size: (0, 0),
            columns: Vec::new(),
            owners: Owners::default(),
            rows: Edges::default(),
            cols: Edges::default(),
            lead: 0.,
            head: 0.,
            measured: Default::default(),
            dresses: Vec::new(),
            dressed: None,
            hits: HashSet::new(),
            now: None,
            pick: None,
            drag: None,
            tally: String::new(),
            scroll: Scroll::default(),
            focus: cx.focus_handle(),
        };
        grid.load(sheet);
        grid
    }

    fn load(&mut self, sheet: usize) {
        self.sheet = sheet;
        let (size, columns, owners) = match self.sheet() {
            Some(sheet) => {
                let size = sheet.size();
                let merges = sheet.look.as_ref().map_or(&[][..], |look| &look.merges);
                (size, sheet.columns(), Owners::new(size, merges))
            }
            None => Default::default(),
        };
        (self.size, self.columns, self.owners) = (size, columns, owners);
        self.measured = Default::default();
        self.dressed = None;
        self.hits.clear();
        self.now = None;
        (self.pick, self.drag) = (None, None);
        self.tally.clear();
    }

    /// 换一张工作表：从头看起。
    pub(super) fn show_sheet(&mut self, sheet: usize, cx: &mut Context<Self>) {
        self.load(sheet);
        self.scroll.go(Point::default());
        cx.notify();
    }

    /// 重新转了一遍的：停在原处，选中的还在就留着。
    pub(super) fn set_preview(&mut self, preview: Arc<Preview>, at: usize, cx: &mut Context<Self>) {
        let (pick, same) = (self.pick, at == self.sheet);
        self.preview = preview;
        self.load(at);
        match same {
            true => {
                let inside = |(row, col): At| row < self.size.0 && col < self.size.1;
                self.set_pick(pick.filter(|pick| inside(pick.from) && inside(pick.to)), cx);
            }
            false => self.scroll.go(Point::default()),
        }
        cx.notify();
    }

    fn sheet(&self) -> Option<&Sheet> {
        self.preview.sheets.get(self.sheet)
    }

    fn look(&self) -> Option<&Look> {
        self.sheet()?.look.as_deref()
    }

    /// 头一行是列名、文件里没有样子的（CSV）：列名画粗，固定着。
    fn named(&self) -> bool {
        (self.sheet()).is_some_and(|sheet| sheet.head && !sheet.rows.is_empty())
    }

    /// 显示的字。
    fn text(&self, (row, col): At) -> &str {
        self.sheet().map_or("", |sheet| sheet.text(row, col))
    }

    fn style(&self, (row, col): At) -> Option<&CellStyle> {
        self.sheet()?.style(row, col)
    }

    /// 格子里是数：靠右画，长了也不往旁边伸。
    fn is_number(&self, at: At) -> bool {
        match self.look() {
            Some(_) => self.style(at).is_some_and(|style| style.number),
            None => preview::is_number(self.text(at)),
        }
    }

    /// 表尾「后面 n 行未显示」那一行的字。
    fn tail(&self) -> String {
        self.sheet().map(Sheet::tail).unwrap_or_default()
    }

    // ---------- 尺寸、颜色 ----------

    /// 照现在的字体、字号量各行各列；没变时不重量。
    fn measure(&mut self, window: &Window, cx: &App) {
        let rem = window.rem_size();
        let now = (rem, cx.theme().font_family.clone());
        if self.measured == now {
            return;
        }
        let k = f64::from(f32::from(ui::text_px(1.).to_pixels(rem)));
        // 右边的格线占一个像素，再留一个，免得刚好放得下的也截断
        let fit =
            |text: &str| f64::from(f32::from(wide(text, window, cx))) + f64::from(PAD) * 2. + 2.;
        let given = |sizes: &[u16], at: usize| match sizes.get(at).copied() {
            None | Some(0) => None,
            Some(size) => Some((f64::from(size) * k).round()),
        };
        let look = self.look();
        let hidden = |list: Option<&Vec<u32>>| -> HashSet<usize> {
            list.into_iter().flatten().map(|at| *at as usize).collect()
        };
        let (no_rows, no_cols) = (
            hidden(look.map(|look| &look.hidden_rows)),
            hidden(look.map(|look| &look.hidden_cols)),
        );
        let row = (f64::from(ROW) * k).round();
        let rows = Edges::new((0..self.size.0).map(|at| {
            match no_rows.contains(&at) {
                true => 0.,
                false => look
                    .and_then(|look| given(&look.heights, at))
                    .unwrap_or(row),
            }
        }));
        let cols = Edges::new((0..self.size.1).map(|at| {
            match no_cols.contains(&at) {
                true => 0.,
                false => look
                    .and_then(|look| given(&look.widths, at))
                    .unwrap_or_else(|| {
                        let column = &self.columns[at];
                        let wide = fit(&column.widest).max(fit(&column.name));
                        wide.clamp(f64::from(COL_MIN), f64::from(COL_MAX)).ceil()
                    }),
            }
        }));
        self.lead = fit(&self.size.0.to_string()).max(46.).ceil();
        (self.head, self.rows, self.cols, self.measured) = (row, rows, cols, now);
    }

    /// 换了主题：文件里的颜色照新的底色重算。
    fn dress(&mut self, cx: &App) {
        let theme = cx.theme();
        let now = (theme.background, theme.foreground);
        if self.dressed == Some(now) {
            return;
        }
        let (back, front) = (hex(now.0), hex(now.1));
        let color = |text: &str| Rgba::try_from(text).ok().map(Hsla::from);
        let dresses = (self.look().into_iter())
            .flat_map(|look| &look.styles)
            .map(|style| {
                let fill = color(&style.fill);
                let ink = match (fill, style.color.is_empty()) {
                    (Some(_), true) => Some(black()),
                    (Some(_), false) => color(&style.color),
                    (None, true) => None,
                    (None, false) => color(&preview::readable(&style.color, &back, &front)),
                };
                Dress {
                    fill,
                    ink: ink.unwrap_or(now.1),
                }
            })
            .collect();
        (self.dresses, self.dressed) = (dresses, Some(now));
    }

    fn dress_of(&self, (row, col): At) -> Option<Dress> {
        let at = *self.look()?.cells.get(row)?.get(col)?;
        self.dresses.get(usize::from(at).checked_sub(1)?).copied()
    }

    /// 固定住前几行、前几列。占掉大半个框的不固定，不然没地方看别的。
    fn frozen(&self, view: Size<Pixels>) -> At {
        let look = self.look();
        let (rows, cols) = (
            look.map_or(0, |look| look.freeze_rows as usize),
            look.map_or(0, |look| look.freeze_cols as usize),
        );
        let rows = if rows == 0 {
            usize::from(self.named())
        } else {
            rows
        };
        let fixed = |edges: &Edges, want: usize, room: f64| {
            let count = want.min(edges.count());
            match edges.start(count) <= room * 0.6 {
                true => count,
                false => 0,
            }
        };
        (
            fixed(&self.rows, rows, size_of(view.height) - self.head),
            fixed(&self.cols, cols, size_of(view.width) - self.lead),
        )
    }

    fn content(&self) -> Size<Pixels> {
        let tail = if self.tail().is_empty() {
            0.
        } else {
            self.head
        };
        size(
            pixels(self.lead + self.cols.total()),
            pixels(self.head + self.rows.total() + tail),
        )
    }

    // ---------- 选择 ----------

    pub(super) fn block(&self) -> Option<Block> {
        let pick = self.pick?;
        let merges = self.look().map_or(&[][..], |look| &look.merges);
        Some(Block::between(pick.from, pick.to, merges))
    }

    /// 选中的只是一格（或合并的一整块）。
    fn single(&self, block: Block) -> bool {
        self.owners.whole((block.top, block.left)) == block
    }

    fn set_pick(&mut self, pick: Option<Pick>, cx: &mut Context<Self>) {
        if self.pick != pick {
            self.pick = pick;
            self.tally = self.sum();
            cx.notify();
        }
    }

    /// 选中的数字加起来：「求和 …… · 平均 …… · 计数 ……」，不到两个数的是空的。
    fn sum(&self) -> String {
        let Some((block, sheet)) = self.block().zip(self.sheet()) else {
            return String::new();
        };
        if self.single(block) {
            return String::new();
        }
        let styled = sheet.look.is_some();
        let cells = (block.top..=block.bottom)
            .filter(|row| !self.rows.hidden(*row))
            .flat_map(|row| (block.left..=block.right).map(move |col| (row, col)))
            .filter(|(_, col)| !self.cols.hidden(*col))
            .filter(|(row, col)| !styled || sheet.style(*row, *col).is_some_and(|it| it.number));
        preview::tally(cells.filter_map(|(row, col)| {
            let value = sheet.rows.get(row)?.get(col)?;
            Some(value.as_str())
        }))
    }

    /// 状态条上写的求和。
    pub(super) fn tally(&self) -> &str {
        &self.tally
    }

    /// 选中的字；没选、空的是 None。
    fn copied(&self) -> Option<String> {
        let block = self.block()?;
        let text = match self.single(block) {
            true => self.text((block.top, block.left)).to_string(),
            false => {
                let cols: Vec<usize> = (block.left..=block.right)
                    .filter(|col| !self.cols.hidden(*col))
                    .collect();
                let rows = (block.top..=block.bottom).filter(|row| !self.rows.hidden(*row));
                sheet_math::copied(rows, &cols, |at| self.text(at))
            }
        };
        (!text.trim_matches(['\t', '\n']).is_empty()).then_some(text)
    }

    fn copy(&self, cx: &mut Context<Self>) {
        if let Some(text) = self.copied() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn last(&self) -> At {
        (self.size.0.saturating_sub(1), self.size.1.saturating_sub(1))
    }

    /// 在 `zone` 上点了 `at`：选中一格、一整行、一整列、整张。
    fn picked(&self, zone: Zone, at: At) -> Pick {
        let last = self.last();
        let (from, to) = match zone {
            Zone::Cell => (at, at),
            Zone::Row => ((at.0, 0), (at.0, last.1)),
            Zone::Col => ((0, at.1), (last.0, at.1)),
            Zone::All => ((0, 0), last),
        };
        Pick { from, to }
    }

    /// 选中一格，滚到看得见（查找停到它）。
    pub(super) fn pick(&mut self, at: At, cx: &mut Context<Self>) {
        self.set_pick(Some(Pick { from: at, to: at }), cx);
        self.reveal(at, true, cx);
    }

    /// 查找的结果：有字的格子和停着的那一格。
    pub(super) fn set_hits(&mut self, hits: &[At], now: Option<At>, cx: &mut Context<Self>) {
        self.hits = hits.iter().copied().collect();
        self.now = now;
        cx.notify();
    }

    /// 滚到看得见 `at`；`center`：看不见的放到中间。
    fn reveal(&mut self, at: At, center: bool, cx: &mut Context<Self>) {
        let rolled = self.scroll.get();
        let (view, whole) = (rolled.view.size, self.owners.whole(at));
        let frozen = self.frozen(view);
        let along = |edges: &Edges, (from, to): At, frozen: usize, room: f64, now: f64| {
            if from < frozen {
                return now;
            }
            let fixed = edges.start(frozen);
            let (start, end) = (edges.start(from) - fixed, edges.start(to + 1) - fixed);
            let room = room - fixed;
            match () {
                _ if start >= now && end <= now + room => now,
                _ if center => start - (room - (end - start)) / 2.,
                _ if start < now || end - start > room => start,
                _ => end - room,
            }
        };
        let to = point(
            pixels(along(
                &self.cols,
                (whole.left, whole.right),
                frozen.1,
                size_of(view.width) - self.lead,
                size_of(rolled.at.x),
            )),
            pixels(along(
                &self.rows,
                (whole.top, whole.bottom),
                frozen.0,
                size_of(view.height) - self.head,
                size_of(rolled.at.y),
            )),
        );
        self.scroll.go(to);
        cx.notify();
    }

    /// 窗口里的一点底下是哪一格；在内容外面的是 None。
    fn under(&self, at: Point<Pixels>) -> Option<(Zone, At)> {
        let rolled = self.scroll.get();
        let frozen = self.frozen(rolled.view.size);
        let (x, y) = (
            size_of(at.x - rolled.view.origin.x) - self.lead,
            size_of(at.y - rolled.view.origin.y) - self.head,
        );
        let along = |edges: &Edges, pos: f64, frozen: usize, gone: f64| match pos {
            pos if pos < edges.start(frozen) => pos.max(0.),
            pos => pos + gone,
        };
        let (right, down) = (
            along(&self.cols, x, frozen.1, size_of(rolled.at.x)),
            along(&self.rows, y, frozen.0, size_of(rolled.at.y)),
        );
        if self.size.0 == 0 || right > self.cols.total() || down > self.rows.total() {
            return None;
        }
        let zone = match (x < 0., y < 0.) {
            (true, true) => Zone::All,
            (true, false) => Zone::Row,
            (false, true) => Zone::Col,
            (false, false) => Zone::Cell,
        };
        Some((zone, (self.rows.at(down), self.cols.at(right))))
    }

    fn press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        let Some((zone, at)) = self.under(event.position) else {
            return;
        };
        let pick = match self.pick {
            Some(pick) if event.modifiers.shift && zone == Zone::Cell => Pick { to: at, ..pick },
            _ => self.picked(zone, at),
        };
        self.set_pick(Some(pick), cx);
        if zone != Zone::All {
            self.drag = Some(Drag {
                zone,
                at: event.position,
                rolling: None,
            });
        }
    }

    /// 按着拖到了 `at`：选到那一格；出了框的往那边滚，停着不动也接着滚。
    fn dragged(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(zone) = self.drag.as_ref().map(|drag| drag.zone) else {
            return;
        };
        let rolled = self.scroll.get();
        let (left, top) = (
            rolled.view.left() + pixels(self.lead),
            rolled.view.top() + pixels(self.head),
        );
        let (right, bottom) = (
            rolled
                .view
                .right()
                .min(rolled.view.left() + rolled.content.width),
            rolled
                .view
                .bottom()
                .min(rolled.view.top() + rolled.content.height),
        );
        let out = |at: Pixels, from: Pixels, to: Pixels| {
            let step = px(DRAG_STEP);
            (at - from).min(px(0.)).max(-step) + (at - to).max(px(0.)).min(step)
        };
        let by = point(
            if zone == Zone::Row {
                px(0.)
            } else {
                out(at.x, left, right)
            },
            if zone == Zone::Col {
                px(0.)
            } else {
                out(at.y, top, bottom)
            },
        );
        self.scroll.go(rolled.at + by);
        // 框外的照最近的那一格算
        let inside = point(
            at.x.min(right - px(1.)).max(left),
            at.y.min(bottom - px(1.)).max(top),
        );
        if let Some((_, to)) = self.under(inside)
            && let Some(pick) = self.pick
        {
            let last = self.last();
            let to = match zone {
                Zone::Row => (to.0, last.1),
                Zone::Col => (last.0, to.1),
                Zone::Cell | Zone::All => to,
            };
            self.set_pick(Some(Pick { to, ..pick }), cx);
        }
        let outside = by != Point::default();
        if outside {
            cx.notify();
        }
        let Some(drag) = &mut self.drag else { return };
        drag.at = at;
        match outside {
            true if drag.rolling.is_none() => {
                drag.rolling = Some(cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor().timer(DRAG_TICK).await;
                        let rolled = this.update(cx, |this, cx| {
                            let at = this.drag.as_ref().map(|drag| drag.at);
                            if let Some(at) = at {
                                this.dragged(at, cx);
                            }
                        });
                        if rolled.is_err() {
                            return;
                        }
                    }
                }));
            }
            true => {}
            false => drag.rolling = None,
        }
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if self.size.0 == 0 || self.size.1 == 0 {
            return;
        }
        if key.modifiers.secondary(cx) {
            match key.key.as_str() {
                "c" if !key.modifiers.shift && !key.modifiers.alt => self.copy(cx),
                "a" if !key.modifiers.shift && !key.modifiers.alt => {
                    self.set_pick(Some(self.picked(Zone::All, (0, 0))), cx)
                }
                _ => return,
            }
            return cx.stop_propagation();
        }
        if key.modifiers.alt || key.modifiers.platform || key.modifiers.control {
            return;
        }
        let view = self.scroll.get().view.size;
        let room = size_of(view.height) - self.head - self.rows.start(self.frozen(view).0);
        let page = ((room / self.head.max(1.)) as isize - 1).max(1);
        let (rows, cols) = (self.size.0 as isize, self.size.1 as isize);
        let by = match key.key.as_str() {
            "up" => (-1, 0),
            "down" => (1, 0),
            "left" => (0, -1),
            "right" => (0, 1),
            "pageup" => (-page, 0),
            "pagedown" => (page, 0),
            "home" => (0, -cols),
            "end" => (0, cols),
            "escape" if self.pick.is_some() => {
                self.set_pick(None, cx);
                return cx.stop_propagation();
            }
            _ => return,
        };
        debug_assert!(by.0.abs() <= rows.max(page) && by.1.abs() <= cols);
        // 选中一块时从那一头接着走；合并的格子从它的边上出去。没选过的先选头一格
        let to = match self.pick {
            None => (self.rows.at(0.), self.cols.at(0.)),
            Some(pick) => {
                let from = match key.modifiers.shift {
                    true => Block::between(pick.to, pick.to, &[]),
                    false => self.owners.whole(pick.to),
                };
                let leave =
                    |by: isize, before: usize, after: usize| if by > 0 { after } else { before };
                (
                    self.rows.step(leave(by.0, from.top, from.bottom), by.0),
                    self.cols.step(leave(by.1, from.left, from.right), by.1),
                )
            }
        };
        let from = match self.pick {
            Some(pick) if key.modifiers.shift => pick.from,
            _ => to,
        };
        self.set_pick(Some(Pick { from, to }), cx);
        self.reveal(to, false, cx);
        cx.stop_propagation();
    }

    /// 右键按下：点在选中的一块里就管那一块，不在的先选中它。
    fn aim(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some((zone, at)) = self.under(at) else {
            return;
        };
        let inside = zone == Zone::Cell && self.block().is_some_and(|block| block.contains(at));
        if !inside {
            self.set_pick(Some(self.picked(zone, at)), cx);
        }
    }
}

fn hex(color: Hsla) -> String {
    let color = Rgba::from(color);
    let [r, g, b] =
        [color.r, color.g, color.b].map(|part| (part.clamp(0., 1.) * 255.).round() as u8);
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn pixels(size: f64) -> Pixels {
    px(size as f32)
}

fn size_of(size: Pixels) -> f64 {
    f64::from(f32::from(size))
}

// ---------- 画 ----------

/// 画一块：裁在哪、第 0 行第 0 列的左上角在窗口的哪、画哪些行列。
struct Pane {
    id: &'static str,
    clip: Bounds<Pixels>,
    origin: (f64, f64),
    rows: Range<usize>,
    cols: Range<usize>,
    /// 固定着前几列
    frozen: usize,
}

/// 一样画在画布上的东西，照先后画。
enum Ink {
    Fill(Bounds<Pixels>, Hsla),
    /// 往里画的一圈
    Ring(Bounds<Pixels>, Hsla),
    Line(Box<ShapedLine>, Point<Pixels>, Pixels),
    /// 折成几行的：框（照它的宽靠边）、一行多高
    Lines(Vec<WrappedLine>, Bounds<Pixels>, Pixels, TextAlign),
}

/// 裁在一块里的几样。
struct Layer {
    clip: Bounds<Pixels>,
    inks: Vec<Ink>,
}

/// 有字的一格：给无障碍、悬停提示、测试用，画不经它。
struct Tagged {
    at: At,
    bounds: Bounds<Pixels>,
    /// 字没显示全
    cut: bool,
}

/// 一格的字排好了：画什么，占到右边第几列（不含），显示全了没有。
struct Label {
    ink: Ink,
    until: usize,
    cut: bool,
}

impl Grid {
    /// 照现在的框分成几块，都排好。
    fn draw(&self, view: Bounds<Pixels>, window: &mut Window, cx: &mut App) -> (Vec<Layer>, Div) {
        let rolled = self.scroll.get();
        let frozen = self.frozen(view.size);
        let (gone_x, gone_y) = (size_of(rolled.at.x), size_of(rolled.at.y));
        let (left, top) = (size_of(view.left()), size_of(view.top()));
        let (wide, high) = (self.cols.start(frozen.1), self.rows.start(frozen.0));
        // 固定的行列外面，滚动的那一块从哪开始、多大
        let (x, y) = (left + self.lead + wide, top + self.head + high);
        let across = (self.cols.total() - wide - gone_x).min(size_of(view.right()) - x);
        let down = (self.rows.total() - high - gone_y).min(size_of(view.bottom()) - y);
        let rect = |x: f64, y: f64, w: f64, h: f64| {
            Bounds::new(
                point(pixels(x), pixels(y)),
                size(pixels(w.max(0.)), pixels(h.max(0.))),
            )
        };
        let fixed = (left + self.lead, top + self.head);
        let moving = (fixed.0 - gone_x, fixed.1 - gone_y);
        let rows = self.rows.span(high + gone_y, high + gone_y + down);
        let cols = self.cols.span(wide + gone_x, wide + gone_x + across);
        let rows = rows.start.max(frozen.0)..rows.end;
        let cols = cols.start.max(frozen.1)..cols.end;
        let panes = [
            Pane {
                id: "sheet-body",
                clip: rect(x, y, across, down),
                origin: moving,
                rows: rows.clone(),
                cols: cols.clone(),
                frozen: frozen.1,
            },
            Pane {
                id: "sheet-top",
                clip: rect(x, fixed.1, across, high),
                origin: (moving.0, fixed.1),
                rows: 0..frozen.0,
                cols: cols.clone(),
                frozen: frozen.1,
            },
            Pane {
                id: "sheet-left",
                clip: rect(fixed.0, y, wide, down),
                origin: (fixed.0, moving.1),
                rows: rows.clone(),
                cols: 0..frozen.1,
                frozen: frozen.1,
            },
            Pane {
                id: "sheet-corner",
                clip: rect(fixed.0, fixed.1, wide, high),
                origin: fixed,
                rows: 0..frozen.0,
                cols: 0..frozen.1,
                frozen: frozen.1,
            },
        ];
        let block = self.block();
        let mut layers = Vec::new();
        let mut tags = div().size_full().relative();
        for pane in panes {
            if pane.clip.size.width <= px(0.) || pane.clip.size.height <= px(0.) {
                continue;
            }
            let (layer, tagged) = self.draw_pane(&pane, block, window, cx);
            layers.push(layer);
            tags = tags.child(self.tag_pane(&pane, view, block, tagged));
        }
        // 行号、列号
        let theme = cx.theme();
        let look = HeadLook {
            ground: theme.sidebar,
            line: theme.border,
            ink: theme.muted_foreground,
            on: theme.list_active,
            on_ink: theme.link,
        };
        let names = [
            (rect(x, top, across, self.head), moving.0, cols),
            (rect(fixed.0, top, wide, self.head), fixed.0, 0..frozen.1),
        ];
        for (clip, origin, cols) in names {
            let on = |at| block.is_some_and(|it| (it.left..=it.right).contains(&at));
            let cells = cols.filter(|at| !self.cols.hidden(*at)).map(|at| {
                let cell = rect(
                    origin + self.cols.start(at),
                    top,
                    self.cols.size(at),
                    self.head,
                );
                (cell, self.columns[at].name.clone(), on(at))
            });
            layers.push(self.draw_heads(clip, cells, &look, true, window, cx));
        }
        let numbers = [
            (rect(left, y, self.lead, down), moving.1, rows),
            (rect(left, fixed.1, self.lead, high), fixed.1, 0..frozen.0),
        ];
        for (clip, origin, rows) in numbers {
            let on = |at| block.is_some_and(|it| (it.top..=it.bottom).contains(&at));
            let cells = rows.filter(|at| !self.rows.hidden(*at)).map(|at| {
                let cell = rect(
                    left,
                    origin + self.rows.start(at),
                    self.lead,
                    self.rows.size(at),
                );
                (cell, (at + 1).to_string(), on(at))
            });
            layers.push(self.draw_heads(clip, cells, &look, false, window, cx));
        }
        let corner = rect(left, top, self.lead, self.head);
        let blank = std::iter::once((corner, String::new(), false));
        layers.push(self.draw_heads(corner, blank, &look, true, window, cx));

        // 固定的行列和滚动的之间那条线重一档；表尾写后面还有多少
        let strong = ui::tones(cx).line_strong;
        let mut inks = Vec::new();
        if frozen.0 > 0 && self.look().is_some() {
            let line = rect(left, y - 1., self.lead + wide + across.max(0.), 1.);
            inks.push(Ink::Fill(line, strong));
        }
        if frozen.1 > 0 {
            let line = rect(x - 1., top, 1., self.head + high + down.max(0.));
            inks.push(Ink::Fill(line, strong));
        }
        layers.push(Layer { clip: view, inks });
        let tail = self.tail();
        if !tail.is_empty() {
            let at = moving.1 + self.rows.total();
            let size = ui::text_px(12.).to_pixels(window.rem_size());
            let line = shape(tail, size, look.ink, FontWeight::NORMAL, None, window, cx);
            let ink = Ink::Line(
                Box::new(line),
                point(pixels(left + 14.), pixels(at)),
                pixels(self.head),
            );
            let clip = rect(
                left,
                y,
                size_of(view.size.width),
                size_of(view.bottom()) - y,
            );
            layers.push(Layer {
                clip,
                inks: vec![ink],
            });
        }
        (layers, tags)
    }

    /// 一块里看得见的格子：先底色，再格线、合并的、查找和选中的底，最上面是字。
    fn draw_pane(
        &self,
        pane: &Pane,
        block: Option<Block>,
        window: &mut Window,
        cx: &mut App,
    ) -> (Layer, Vec<Tagged>) {
        let theme = cx.theme();
        let (ground, border, shade) = (theme.background, theme.border, theme.sidebar);
        let (tint, accent) = (theme.list_active, theme.primary);
        let (weak, strong) = (ui::found(false, cx), ui::found(true, cx));
        let (rows, cols) = (pane.rows.clone(), pane.cols.clone());
        let area = |block: Block| {
            let (x, y) = (self.cols.start(block.left), self.rows.start(block.top));
            Bounds::new(
                point(pixels(pane.origin.0 + x), pixels(pane.origin.1 + y)),
                size(
                    pixels(self.cols.start(block.right + 1) - x),
                    pixels(self.rows.start(block.bottom + 1) - y),
                ),
            )
        };
        let cell = |(row, col): At| Block {
            top: row,
            left: col,
            bottom: row,
            right: col,
        };
        let visible = |row: usize, col: usize| !self.rows.hidden(row) && !self.cols.hidden(col);
        let seen = Block {
            top: rows.start,
            left: cols.start,
            bottom: rows.end.max(1) - 1,
            right: cols.end.max(1) - 1,
        };
        let merged: Vec<Block> = (self.owners.blocks().iter().copied())
            .filter(|one| !rows.is_empty() && !cols.is_empty() && one.crosses(&seen))
            .collect();

        let (mut fills, mut labels, mut tagged) = (Vec::new(), Vec::new(), Vec::new());
        let least = if cols.start < pane.frozen {
            0
        } else {
            pane.frozen
        };
        // 长文字伸过去的格线擦掉
        let mut wiped = Vec::new();
        for row in rows.clone() {
            // 左边看不见的长文字可能伸进来
            let blank = |col: usize| self.is_blank((row, col));
            let from = match cols.is_empty() || !blank(cols.start) {
                true => cols.start,
                false => (cols.start.saturating_sub(REACH).max(least)..cols.start)
                    .rev()
                    .find(|col| !blank(*col))
                    .filter(|col| self.owners.of((row, *col)).is_none())
                    .unwrap_or(cols.start),
            };
            for col in from..cols.end {
                let at = (row, col);
                if !visible(row, col) || self.owners.of(at).is_some() {
                    continue;
                }
                let bounds = area(cell(at));
                let fill = match self.look() {
                    None if row == 0 && self.named() => Some(shade),
                    _ => self.dress_of(at).and_then(|dress| dress.fill),
                };
                fills.extend(fill.map(|fill| Ink::Fill(bounds, fill)));
                let Some(label) = self.label(at, bounds, pane, window, cx) else {
                    continue;
                };
                for over in col + 1..label.until {
                    let x = area(cell((row, over))).left() - px(1.);
                    let line = Bounds::new(
                        point(x, bounds.top()),
                        size(px(1.), bounds.size.height - px(1.)),
                    );
                    wiped.push(Ink::Fill(line, ground));
                }
                tagged.push(Tagged {
                    at,
                    bounds,
                    cut: label.cut,
                });
                labels.push(label.ink);
            }
        }
        let mut inks = fills;
        let whole = |from: Pixels, to: Pixels| (to - from).max(px(0.));
        for row in rows.clone().filter(|row| !self.rows.hidden(*row)) {
            let y = area(cell((row, 0))).bottom() - px(1.);
            let line = Bounds::new(
                point(pane.clip.left(), y),
                size(whole(pane.clip.left(), pane.clip.right()), px(1.)),
            );
            inks.push(Ink::Fill(line, border));
        }
        for col in cols.clone().filter(|col| !self.cols.hidden(*col)) {
            let x = area(cell((0, col))).right() - px(1.);
            let line = Bounds::new(
                point(x, pane.clip.top()),
                size(px(1.), whole(pane.clip.top(), pane.clip.bottom())),
            );
            inks.push(Ink::Fill(line, border));
        }
        inks.extend(wiped);
        for one in &merged {
            let (at, bounds) = ((one.top, one.left), area(*one));
            if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
                continue;
            }
            // 盖住里面的格线，右边、下边的留着
            let inner = Bounds::new(
                bounds.origin,
                size(bounds.size.width - px(1.), bounds.size.height - px(1.)),
            );
            inks.push(Ink::Fill(inner, ground));
            let fill = self.dress_of(at).and_then(|dress| dress.fill);
            inks.extend(fill.map(|fill| Ink::Fill(bounds, fill)));
            if let Some(label) = self.label(at, bounds, pane, window, cx) {
                tagged.push(Tagged {
                    at,
                    bounds,
                    cut: label.cut,
                });
                labels.push(label.ink);
            }
        }
        if !self.hits.is_empty() || self.now.is_some() {
            for one in &tagged {
                let now = self.now == Some(one.at);
                if now || self.hits.contains(&one.at) {
                    inks.push(Ink::Fill(one.bounds, if now { strong } else { weak }));
                }
            }
        }
        let anchor = self.pick.map(|pick| self.owners.whole(pick.from));
        if let Some((block, anchor)) = block.zip(anchor) {
            // 起头的那一格只描边，别的垫一层底
            let (all, first) = (area(block), area(anchor));
            inks.extend(around(all, first).map(|part| Ink::Fill(part, tint)));
        }
        inks.extend(labels);
        inks.extend(anchor.map(|anchor| {
            let bounds = area(anchor);
            // 盖住左边、上边那条格线
            let bounds =
                Bounds::from_corners(bounds.origin - point(px(1.), px(1.)), bounds.bottom_right());
            Ink::Ring(bounds, accent)
        }));
        let clip = pane.clip;
        (Layer { clip, inks }, tagged)
    }

    /// 这一格没有字，也没有合并：旁边的长文字能伸过来。
    fn is_blank(&self, at: At) -> bool {
        self.text(at).is_empty() && self.owners.of(at).is_none()
    }

    /// 排一格的字。
    fn label(
        &self,
        at: At,
        bounds: Bounds<Pixels>,
        pane: &Pane,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Label> {
        let (row, col) = at;
        let text = self.text(at);
        if text.is_empty() {
            return None;
        }
        let style = self.style(at);
        let head = row == 0 && self.named();
        let align = match style {
            Some(style) => style.align.unwrap_or(Align::Left),
            None if self.look().is_none() && !head && preview::is_number(text) => Align::Right,
            None => Align::Left,
        };
        let percent = style.map_or(100, |style| if style.size == 0 { 100 } else { style.size });
        let size = ui::text_px(FONT * f32::from(percent) / 100.).to_pixels(window.rem_size());
        let ink = self
            .dress_of(at)
            .map_or(cx.theme().foreground, |dress| dress.ink);
        let weight = match head || style.is_some_and(|style| style.bold) {
            true => FontWeight::SEMIBOLD,
            false => FontWeight::NORMAL,
        };
        let indent = px(INDENT * style.map_or(0., |style| f32::from(style.indent)));
        let (before, after) = match align {
            Align::Right => (px(PAD), px(PAD) + indent),
            _ => (px(PAD) + indent, px(PAD)),
        };
        // 右边的格线占一个像素
        let room = (bounds.size.width - before - after - px(1.)).max(px(1.));
        let left = bounds.left() + before;
        let high = (size * 1.4).round();
        let top = |tall: Pixels| {
            let space = bounds.size.height - px(1.) - tall;
            let valign = style.and_then(|style| style.valign);
            let gap = match (self.look().is_some(), valign) {
                (false, _) | (_, Some(Valign::Middle)) => space / 2.,
                (true, Some(Valign::Top)) => px(3.).min(space),
                (true, None) => space - px(3.).min(space / 2.),
            };
            // 高出格子的从头看起
            bounds.top() + gap.max(px(0.)).round()
        };
        if style.is_some_and(|style| style.wrap) {
            let run = run_of(text.len(), ink, weight, style, cx);
            let text = SharedString::from(text.replace("\r\n", "\n"));
            let run = TextRun {
                len: text.len(),
                ..run
            };
            let lines = (window.text_system())
                .shape_text(text, size, &[run], Some(room), None)
                .ok()?;
            let tall = (lines.iter()).fold(px(0.), |tall, line| tall + line.size(high).height);
            let align = match align {
                Align::Left => TextAlign::Left,
                Align::Center => TextAlign::Center,
                Align::Right => TextAlign::Right,
            };
            let frame = Bounds::new(point(left, top(tall)), gpui_kit::size(room, tall));
            return Some(Label {
                ink: Ink::Lines(lines.into_vec(), frame, high, align),
                until: col + 1,
                cut: tall > bounds.size.height,
            });
        }
        let line = preview::one_line(text);
        let shaped = shape(line.clone(), size, ink, weight, style, window, cx);
        // 放不下的往右边的空格子里伸；数、靠右和居中的不伸
        let (mut space, mut until) = (room, col + 1);
        if align == Align::Left && !self.is_number(at) && self.owners.of(at).is_none() {
            // 不从固定的列伸到滚动的列上
            let edge = if col < pane.frozen {
                pane.frozen
            } else {
                self.size.1
            };
            while shaped.width > space
                && until < edge.min(col + 1 + REACH)
                && self.is_blank((row, until))
            {
                space += pixels(self.cols.size(until));
                until += 1;
            }
        }
        let cut = shaped.width > space;
        let shaped = match cut {
            false => shaped,
            true => {
                let run = run_of(line.len(), ink, weight, style, cx);
                let mut wrapper = cx.text_system().line_wrapper(run.font.clone(), size);
                let runs = [run];
                let (line, runs) =
                    wrapper.truncate_line(line.into(), space, "…", &runs, TruncateFrom::End);
                window.text_system().shape_line(line, size, &runs, None)
            }
        };
        let x = match align {
            Align::Left => left,
            Align::Center => left + ((room - shaped.width) / 2.).max(px(0.)),
            Align::Right => left + (room - shaped.width).max(px(0.)),
        };
        Some(Label {
            ink: Ink::Line(Box::new(shaped), point(x, top(high)), high),
            until,
            cut,
        })
    }

    /// 行号、列号的一段；`across` 是列号。
    fn draw_heads(
        &self,
        clip: Bounds<Pixels>,
        cells: impl Iterator<Item = (Bounds<Pixels>, String, bool)>,
        look: &HeadLook,
        across: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Layer {
        let size = ui::text_px(if across { FONT } else { 11.5 }).to_pixels(window.rem_size());
        let mono = (!across).then(|| cx.theme().mono_font_family.clone());
        let mut inks = Vec::new();
        for (cell, text, on) in cells {
            inks.push(Ink::Fill(cell, look.ground));
            if on {
                inks.push(Ink::Fill(cell, look.on));
            }
            let (right, bottom) = (cell.right() - px(1.), cell.bottom() - px(1.));
            let tall = Bounds::new(
                point(right, cell.top()),
                gpui_kit::size(px(1.), cell.size.height),
            );
            let flat = Bounds::new(
                point(cell.left(), bottom),
                gpui_kit::size(cell.size.width, px(1.)),
            );
            inks.extend([Ink::Fill(tall, look.line), Ink::Fill(flat, look.line)]);
            if text.is_empty() {
                continue;
            }
            let ink = if on { look.on_ink } else { look.ink };
            let mut run = run_of(text.len(), ink, FontWeight::NORMAL, None, cx);
            if let Some(mono) = &mono {
                run.font.family = mono.clone();
            }
            let line = window
                .text_system()
                .shape_line(text.into(), size, &[run], None);
            let x = match across {
                true => cell.left() + (cell.size.width - line.width) / 2.,
                false => cell.right() - px(PAD) - line.width,
            };
            inks.push(Ink::Line(
                Box::new(line),
                point(x, cell.top()),
                cell.size.height,
            ));
        }
        Layer { clip, inks }
    }

    /// 有字的格子各放一个看不见的元素：读屏念得到，没显示全的停上去看全文。
    fn tag_pane(
        &self,
        pane: &Pane,
        view: Bounds<Pixels>,
        block: Option<Block>,
        tagged: Vec<Tagged>,
    ) -> Div {
        let clip = pane.clip;
        let cells = tagged.into_iter().map(|one| {
            let (row, col) = one.at;
            let text = SharedString::from(self.text(one.at).to_string());
            let on = block.is_some_and(|block| block.contains(one.at));
            div()
                .id(format!("cell-{}{}", self.columns[col].name, row + 1))
                .test_support()
                .role(Role::GridCell)
                .aria_label(text.clone())
                .aria_selected(on)
                .absolute()
                .left(one.bounds.left() - clip.left())
                .top(one.bounds.top() - clip.top())
                .w(one.bounds.size.width)
                .h(one.bounds.size.height)
                .when(one.cut, |cell| {
                    cell.tooltip(move |window, cx| ui::full_text_tip(text.clone(), window, cx))
                })
        });
        div().child(
            div()
                .id(pane.id)
                .absolute()
                .left(clip.left() - view.left())
                .top(clip.top() - view.top())
                .w(clip.size.width)
                .h(clip.size.height)
                .overflow_hidden()
                .children(cells),
        )
    }
}

/// 行号、列号的颜色。
struct HeadLook {
    ground: Hsla,
    line: Hsla,
    ink: Hsla,
    on: Hsla,
    on_ink: Hsla,
}

fn run_of(
    len: usize,
    color: Hsla,
    weight: FontWeight,
    style: Option<&CellStyle>,
    cx: &App,
) -> TextRun {
    let has = |get: fn(&CellStyle) -> bool| style.is_some_and(get);
    TextRun {
        len,
        font: Font {
            weight,
            style: match has(|style| style.italic) {
                true => FontStyle::Italic,
                false => FontStyle::Normal,
            },
            ..font(cx.theme().font_family.clone())
        },
        color,
        background_color: None,
        underline: has(|style| style.underline).then_some(UnderlineStyle {
            thickness: px(1.),
            color: Some(color),
            wavy: false,
        }),
        strikethrough: has(|style| style.strike).then_some(StrikethroughStyle {
            thickness: px(1.),
            color: Some(color),
        }),
    }
}

fn shape(
    text: String,
    size: Pixels,
    color: Hsla,
    weight: FontWeight,
    style: Option<&CellStyle>,
    window: &Window,
    cx: &App,
) -> ShapedLine {
    let run = run_of(text.len(), color, weight, style, cx);
    window
        .text_system()
        .shape_line(text.into(), size, &[run], None)
}

/// `all` 里去掉 `hole` 剩下的几块。
fn around(all: Bounds<Pixels>, hole: Bounds<Pixels>) -> impl Iterator<Item = Bounds<Pixels>> {
    let parts = [
        (all.left(), all.top(), all.right(), hole.top()),
        (all.left(), hole.bottom(), all.right(), all.bottom()),
        (all.left(), hole.top(), hole.left(), hole.bottom()),
        (hole.right(), hole.top(), all.right(), hole.bottom()),
    ];
    (parts.into_iter())
        .filter(|(left, top, right, bottom)| right > left && bottom > top)
        .map(|(left, top, right, bottom)| {
            Bounds::from_corners(point(left, top), point(right, bottom))
        })
}

fn paint(layers: Vec<Layer>, window: &mut Window, cx: &mut App) {
    let said = |result: anyhow::Result<()>| {
        if let Err(err) = result {
            log::warn!("Could not draw sheet text: {err:#}");
        }
    };
    for Layer { clip, inks } in layers {
        window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
            for ink in inks {
                match ink {
                    Ink::Fill(bounds, color) => window.paint_quad(fill(bounds, color)),
                    Ink::Ring(bounds, color) => window.paint_quad(outline_of(bounds, color)),
                    Ink::Line(line, at, high) => {
                        said(line.paint(at, high, TextAlign::Left, None, window, cx))
                    }
                    Ink::Lines(lines, frame, high, align) => {
                        let mut at = frame.origin;
                        for line in lines {
                            said(line.paint(at, high, align, Some(frame), window, cx));
                            at.y += line.size(high).height;
                        }
                    }
                }
            }
        });
    }
}

fn outline_of(bounds: Bounds<Pixels>, color: Hsla) -> PaintQuad {
    quad(
        bounds,
        px(0.),
        transparent_black(),
        px(2.),
        color,
        BorderStyle::Solid,
    )
}

impl Focusable for Grid {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Grid {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.measure(window, cx);
        self.dress(cx);
        let name = (self.sheet()).map_or(SharedString::default(), |it| it.name.clone().into());
        let grid = div()
            .id("sheet-grid")
            .test_support()
            .role(Role::Grid)
            .aria_label(name)
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .overflow_hidden()
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::press))
            .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                if event.button == MouseButton::Right
                    && this.scroll.get().view.contains(&event.position)
                {
                    this.aim(event.position, cx);
                }
            }));
        if self.size.0 == 0 || self.size.1 == 0 {
            let note = div()
                .px(px(14.))
                .py(px(10.))
                .text_size(ui::text_px(12.))
                .text_color(cx.theme().muted_foreground)
                .child(tr("此工作表为空"));
            return grid.child(note).into_any_element();
        }
        let (laying, moving, letting) = (cx.entity(), cx.entity(), cx.entity());
        let body = canvas(
            move |view, window, cx| {
                let (layers, tags) = laying.update(cx, |this, cx| {
                    this.scroll.fit(view, this.content());
                    this.draw(view, window, cx)
                });
                let mut tags = tags.into_any_element();
                tags.prepaint_as_root(view.origin, view.size.into(), window, cx);
                (layers, tags)
            },
            move |_, (layers, mut tags), window, cx| {
                paint(layers, window, cx);
                tags.paint(window, cx);
                // 拖出了框也要跟着，挂在窗口上
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture || moving.read(cx).drag.is_none() {
                        return;
                    }
                    moving.update(cx, |this, cx| match event.pressed_button {
                        Some(MouseButton::Left) => this.dragged(event.position, cx),
                        // 在窗口外面松开的
                        _ => this.drag = None,
                    });
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && letting.read(cx).drag.is_some() {
                        letting.update(cx, |this, _| this.drag = None);
                    }
                });
            },
        );
        let (rolling, asked) = (cx.weak_entity(), cx.entity());
        grid.child(body.size_full())
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(Scrollbar::new(&self.scroll)),
            )
            .on_scroll(move |event: &ScrollEvent, window, cx| {
                let by = event.delta.pixel_delta(window.line_height());
                rolling
                    .update(cx, |this, cx| {
                        let before = this.scroll.get().at;
                        this.scroll.go(before - by);
                        if this.scroll.get().at != before {
                            cx.notify();
                        }
                    })
                    .ok();
                cx.stop_propagation();
            })
            .context_menu(move |menu, _, cx| {
                let (empty, grid) = (asked.read(cx).copied().is_none(), asked.clone());
                menu.item(
                    PopupMenuItem::new(tr("复制"))
                        .disabled(empty)
                        .on_click(move |_, _, cx| grid.update(cx, |this, cx| this.copy(cx))),
                )
            })
            .into_any_element()
    }
}
