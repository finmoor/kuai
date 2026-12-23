//! 表格（Excel 文件的预览，见 [`super::preview`]）：组件库的表格（只画看得见的格子）加上行号、列名。
//!
//! 列宽照这一列最宽的一格量，超过 [`COL_MAX`] 的截断、停上去看全文；数靠右。头一行是列名的
//! （[`Sheet::head`]）画在列号下面，不跟着滚。点一格选中，方向键移动，Ctrl+C、右键「复制」复制它。查找时
//! 有字的格子垫一层底色，停着的那格深一些。
//!
//! 行分两种数法：[`TableState`] 数的是列名下面的，[`Sheet::rows`]、查找数的是文件里的，列名是第 0 行。

use std::collections::HashSet;
use std::sync::Arc;

use fr_core::i18n::tr;
use fr_core::preview::{self, Preview, Sheet};
use fr_ui::ui;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::table::{Column, TableDelegate, TableState};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 一行的高度（原型 `.grid td`）
pub(super) const ROW: f32 = 26.;
/// 列宽的上下限；格子左右各留这么多
const COL_MAX: f32 = 320.;
const COL_MIN: f32 = 48.;
const PAD: f32 = 10.;
const FONT: f32 = 12.5;

pub(super) struct Grid {
    preview: Arc<Preview>,
    /// 显示着第几张表
    sheet: usize,
    columns: Vec<preview::Column>,
    /// 各列的宽，第一个是行号那一列
    widths: Vec<Pixels>,
    /// 照多大的字量的：界面缩放、换了字体以后重量
    measured: (Pixels, SharedString),
    hits: HashSet<(usize, usize)>,
    current: Option<(usize, usize)>,
    /// 选中的是列名那一行的第几列：组件库的表格只管下面的格子
    named: Option<usize>,
}

impl Grid {
    pub(super) fn new(preview: Arc<Preview>, sheet: usize) -> Grid {
        let mut grid = Grid {
            preview,
            sheet,
            columns: Vec::new(),
            widths: Vec::new(),
            measured: Default::default(),
            hits: HashSet::new(),
            current: None,
            named: None,
        };
        grid.columns = grid.sheet().map(Sheet::columns).unwrap_or_default();
        grid
    }

    fn sheet(&self) -> Option<&Sheet> {
        self.preview.sheets.get(self.sheet)
    }

    /// 列名占了文件里的几行（0 或 1）。
    fn head(&self) -> usize {
        self.sheet()
            .map_or(0, |sheet| usize::from(sheet.head && !sheet.rows.is_empty()))
    }

    /// 表头几行高：列号，和列名。
    pub(super) fn head_lines(&self) -> f32 {
        1. + self.head() as f32
    }

    /// 文件里第 `row` 行、第 `at` 列的字。
    fn cell(&self, row: usize, at: usize) -> &str {
        (self.sheet())
            .and_then(|sheet| sheet.rows.get(row)?.get(at))
            .map_or("", String::as_str)
    }

    /// 表格第 `row` 行、第 `col` 列（0 是行号）的字。
    fn text(&self, row: usize, col: usize) -> &str {
        match col.checked_sub(1) {
            Some(at) => self.cell(row + self.head(), at),
            None => "",
        }
    }

    /// 查找的结果：有字的格子（行、列，不算行号那一列）和停着的那一格。
    pub(super) fn set_hits(&mut self, hits: &[(usize, usize)], current: Option<(usize, usize)>) {
        self.hits = hits.iter().copied().collect();
        self.current = current;
    }

    /// 选到了下面的格子：列名那一行的不选了。
    pub(super) fn leave_names(&mut self) {
        self.named = None;
    }

    /// 文件里第 `row` 行、第 `at` 列查找到的底色。
    fn mark(&self, row: usize, at: usize, cx: &App) -> Option<Hsla> {
        let depth = match self.current == Some((row, at)) {
            true => 0.45,
            false if self.hits.contains(&(row, at)) => 0.2,
            false => return None,
        };
        Some(cx.theme().warning.opacity(depth))
    }

    /// 照现在的字体、字号量各列的宽；没变时不重量。返回量没量。
    pub(super) fn measure(&mut self, window: &Window, cx: &App) -> bool {
        let family = cx.theme().font_family.clone();
        let now = (window.rem_size(), family.clone());
        if self.measured == now && self.widths.len() == self.columns.len() + 1 {
            return false;
        }
        let size = ui::text_px(FONT).to_pixels(window.rem_size());
        let width = |text: &str| {
            // 数字有宽有窄：都照 0 量，最宽的那格换成别的日期也放得下
            let text = text.replace(|ch: char| ch.is_ascii_digit(), "0");
            let run = TextRun {
                len: text.len(),
                // 列名是粗的：都照粗的量，差不了几个像素
                font: Font {
                    weight: FontWeight::SEMIBOLD,
                    ..font(family.clone())
                },
                color: black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            (window.text_system())
                .shape_line(SharedString::from(text), size, &[run], None)
                .width
        };
        // 右边的格线占一个像素，再留一个，免得刚好放得下的也截断
        let fit = |text: &str| width(text) + px(PAD * 2. + 2.);
        let last = self.sheet().map_or(0, |sheet| sheet.rows.len()).to_string();
        let mut widths = vec![fit(&last).max(px(46.))];
        widths.extend(self.columns.iter().map(|column| {
            fit(&column.widest)
                .max(fit(&column.name))
                .clamp(px(COL_MIN), px(COL_MAX))
        }));
        self.widths = widths;
        self.measured = now;
        true
    }

    /// 有格子的最后一行（表尾那一行不算）。
    pub(super) fn last_row(&self) -> usize {
        self.body().saturating_sub(1)
    }

    /// 列名下面有几行。
    fn body(&self) -> usize {
        self.sheet()
            .map_or(0, |sheet| sheet.rows.len() - self.head())
    }

    /// 表尾那一行「后面 n 行未显示」在第几行；给全了没有。
    fn tail(&self) -> Option<usize> {
        (self.sheet()?.more > 0).then(|| self.body())
    }
}

impl TableDelegate for Grid {
    fn columns_count(&self, _: &App) -> usize {
        match self.columns.is_empty() {
            true => 0,
            false => self.columns.len() + 1,
        }
    }

    fn rows_count(&self, _: &App) -> usize {
        self.body() + usize::from(self.tail().is_some())
    }

    fn column(&self, col: usize, _: &App) -> Column {
        let name = match col.checked_sub(1) {
            Some(at) => self.columns[at].name.clone(),
            None => String::new(),
        };
        let column = Column::new(SharedString::from(col.to_string()), name)
            .width(self.widths.get(col).copied().unwrap_or(px(100.)))
            .text_center()
            .p_0()
            .movable(false);
        match col {
            0 => column.fixed_left().resizable(false).selectable(false),
            _ => column,
        }
    }

    fn render_header(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        div().id("sheet-head").bg(cx.theme().sidebar)
    }

    fn render_th(
        &mut self,
        col: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted, accent) = (theme.border, theme.muted_foreground, theme.primary);
        let at = col.checked_sub(1);
        let letter = h_flex()
            .h(px(ROW))
            .flex_none()
            .justify_center()
            .text_color(muted)
            .children(at.map(|at| self.columns[at].name.clone()));
        let names = (self.head() > 0).then(|| {
            let cell = h_flex()
                .h(px(ROW))
                .flex_none()
                .px(px(PAD))
                .border_t_1()
                .border_r_1()
                .border_color(border);
            let Some(at) = at else {
                return number_cell(cell, 1, cx).into_any_element();
            };
            let text = self.cell(0, at).to_string();
            let empty = text.is_empty();
            let table = cx.entity().downgrade();
            cell.id(("sheet-name-cell", at))
                .test_support()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.foreground)
                .children(
                    self.mark(0, at, cx)
                        .map(|mark| div().absolute().inset_0().bg(mark)),
                )
                .relative()
                .when(self.named == Some(at), |cell| {
                    cell.child(div().absolute().inset_0().border_1().border_color(accent))
                })
                .when(!empty, |cell| {
                    let line = preview::one_line(&text);
                    cell.child(
                        ui::clipped_with_tip("sheet-text", line, text)
                            .flex_1()
                            .text_left(),
                    )
                })
                .on_click(cx.listener(move |table, _, _, cx| pick_name(table, at, cx)))
                .context_menu(move |menu, _, cx| {
                    table.update(cx, |table, cx| pick_name(table, at, cx)).ok();
                    copy_menu(menu, table.clone(), empty)
                })
                .into_any_element()
        });
        // 组件给排序的图标在右边留了一块：盖过去，和下面的格子一样宽
        v_flex()
            .absolute()
            .inset_0()
            .text_size(ui::text_px(FONT))
            .child(letter)
            .children(names)
    }

    fn render_tr(
        &mut self,
        row: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        let line = div().id(("sheet-row", row));
        if self.tail() != Some(row) {
            return line;
        }
        let text = self.sheet().map(Sheet::tail).unwrap_or_default();
        line.relative().child(
            h_flex()
                .absolute()
                .inset_0()
                .px(px(14.))
                .text_size(ui::text_px(12.))
                .text_color(cx.theme().muted_foreground)
                .child(text),
        )
    }

    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        if self.tail() == Some(row) {
            return div().into_any_element();
        }
        let theme = cx.theme();
        let cell = h_flex()
            .size_full()
            .px(px(PAD))
            .border_r_1()
            .border_color(theme.border)
            .text_size(ui::text_px(FONT));
        let line = row + self.head();
        let Some(at) = col.checked_sub(1) else {
            return number_cell(cell, line + 1, cx).into_any_element();
        };
        let mark = self.mark(line, at, cx);
        let text = self.text(row, col).to_string();
        let number = preview::is_number(&text);
        let empty = text.is_empty();
        let table = cx.entity().downgrade();
        cell.id(("sheet-td", row * preview_cols(self) + at))
            .when_some(mark, |cell, mark| cell.bg(mark))
            .when(!empty, |cell| {
                // 换行画成空格（提示里是原文）
                let line = preview::one_line(&text);
                cell.child(
                    ui::clipped_with_tip("sheet-text", line, text)
                        .flex_1()
                        .when(number, |text| text.text_right())
                        .when(!number, |text| text.text_left()),
                )
            })
            // 菜单要放在格子里面：组件库的格子自己接了右键，外面的收不到
            .context_menu(move |menu, _, cx| {
                table
                    .update(cx, |table, cx| table.set_selected_cell(row, col, cx))
                    .ok();
                copy_menu(menu, table.clone(), empty)
            })
            .into_any_element()
    }

    fn cell_label(&self, row: usize, col: usize, _: &App) -> Option<SharedString> {
        match col {
            0 => Some((row + self.head() + 1).to_string().into()),
            _ => Some(self.text(row, col).to_string().into()),
        }
    }

    fn cell_text(&self, row: usize, col: usize, _: &App) -> String {
        self.text(row, col).to_string()
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        // 只有列名的不说空
        let empty = (self.head() == 0).then(|| tr("此工作表为空"));
        div()
            .px(px(14.))
            .py(px(10.))
            .text_size(ui::text_px(12.))
            .text_color(cx.theme().muted_foreground)
            .children(empty)
    }
}

/// 行号那一格。
fn number_cell(cell: Div, number: usize, cx: &App) -> Div {
    let theme = cx.theme();
    cell.justify_end()
        .bg(theme.sidebar)
        .text_size(ui::text_px(11.5))
        .text_color(theme.muted_foreground)
        .font_family(theme.mono_font_family.clone())
        .child(number.to_string())
}

fn copy_menu(menu: PopupMenu, table: WeakEntity<TableState<Grid>>, empty: bool) -> PopupMenu {
    menu.item(
        PopupMenuItem::new(tr("复制"))
            .disabled(empty)
            .on_click(move |_, _, cx| {
                table.update(cx, |table, cx| copy_cell(table, cx)).ok();
            }),
    )
}

/// 选中列名那一行的第 `at` 列。
fn pick_name(table: &mut TableState<Grid>, at: usize, cx: &mut Context<TableState<Grid>>) {
    table.clear_selection(cx);
    table.delegate_mut().named = Some(at);
    cx.notify();
}

/// 选中文件里第 `row` 行、第 `at` 列，滚到看得见。
pub(super) fn pick(
    table: &mut TableState<Grid>,
    (row, at): (usize, usize),
    cx: &mut Context<TableState<Grid>>,
) {
    match row.checked_sub(table.delegate().head()) {
        Some(row) => table.set_selected_cell(row, at + 1, cx),
        None => {
            pick_name(table, at, cx);
            table.scroll_to_col(at + 1, cx);
        }
    }
}

/// 按了往 `(行, 列)` 走的键：没选中的选头一格，在列名那一行的、要走到那一行去的在这里走，别的不管
/// （假）。
pub(super) fn step(
    table: &mut TableState<Grid>,
    (down, right): (isize, isize),
    cx: &mut Context<TableState<Grid>>,
) -> bool {
    let grid = table.delegate();
    let (cols, named) = (grid.columns.len(), grid.named);
    let selected = table.selected_cell();
    let to = match (named, selected) {
        _ if cols == 0 => return false,
        (None, None) => (0, 0),
        (Some(at), _) => {
            let at = at.saturating_add_signed(right).min(cols - 1);
            (usize::from(down > 0 && grid.body() > 0), at)
        }
        (None, Some((0, col))) if down < 0 && grid.head() > 0 => (0, col.saturating_sub(1)),
        _ => return false,
    };
    pick(table, to, cx);
    true
}

fn preview_cols(grid: &Grid) -> usize {
    grid.columns.len().max(1)
}

/// 把选中的那一格放进剪贴板；没选、格子是空的不动。
pub(super) fn copy_cell(table: &mut TableState<Grid>, cx: &mut Context<TableState<Grid>>) {
    let grid = table.delegate();
    let text = match (grid.named, table.selected_cell()) {
        (Some(at), _) => grid.cell(0, at).to_string(),
        (None, Some((row, col))) => grid.text(row, col).to_string(),
        (None, None) => return,
    };
    if !text.is_empty() {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }
}
