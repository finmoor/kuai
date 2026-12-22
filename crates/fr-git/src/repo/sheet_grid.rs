//! 表格（Excel 文件的预览，见 [`super::preview`]）：组件库的表格（只画看得见的格子）加上行号、列名。
//!
//! 列宽照这一列最宽的一格量，超过 [`COL_MAX`] 的截断、停上去看全文；头一行加粗，数靠右。点一格选中，
//! 方向键移动，Ctrl+C、右键「复制」复制它。查找时有字的格子垫一层底色，停着的那格深一些。

use std::collections::HashSet;
use std::sync::Arc;

use fr_core::i18n::tr;
use fr_core::preview::{self, Preview, Sheet};
use fr_ui::ui;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::h_flex;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::table::{Column, TableDelegate, TableState};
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
        };
        grid.columns = grid.sheet().map(Sheet::columns).unwrap_or_default();
        grid
    }

    fn sheet(&self) -> Option<&Sheet> {
        self.preview.sheets.get(self.sheet)
    }

    /// 第 `row` 行第 `col` 列（表格的列，0 是行号）的字。
    pub(super) fn text(&self, row: usize, col: usize) -> &str {
        (self.sheet())
            .and_then(|sheet| sheet.rows.get(row)?.get(col.checked_sub(1)?))
            .map_or("", String::as_str)
    }

    /// 查找的结果：有字的格子（行、列，不算行号那一列）和停着的那一格。
    pub(super) fn set_hits(&mut self, hits: &[(usize, usize)], current: Option<(usize, usize)>) {
        self.hits = hits.iter().copied().collect();
        self.current = current;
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
            let run = TextRun {
                len: text.len(),
                // 头一行是粗的：都照粗的量，差不了几个像素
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
                .shape_line(SharedString::from(text.to_string()), size, &[run], None)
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
        self.sheet()
            .map_or(0, |sheet| sheet.rows.len().saturating_sub(1))
    }

    /// 表尾那一行「后面 n 行未显示」在第几行；给全了没有。
    fn tail(&self) -> Option<usize> {
        let sheet = self.sheet()?;
        (sheet.more > 0).then_some(sheet.rows.len())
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
        let rows = self.sheet().map_or(0, |sheet| sheet.rows.len());
        rows + usize::from(self.tail().is_some())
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
        let name = col.checked_sub(1).map(|at| self.columns[at].name.clone());
        h_flex()
            .size_full()
            .justify_center()
            .text_size(ui::text_px(FONT))
            .text_color(theme.muted_foreground)
            .children(name)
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
        let Some(at) = col.checked_sub(1) else {
            return cell
                .justify_end()
                .bg(theme.sidebar)
                .text_size(ui::text_px(11.5))
                .text_color(theme.muted_foreground)
                .font_family(theme.mono_font_family.clone())
                .child((row + 1).to_string())
                .into_any_element();
        };
        let mark = theme
            .warning
            .opacity(match self.current == Some((row, at)) {
                true => 0.45,
                false => 0.2,
            });
        let hit = self.hits.contains(&(row, at));
        let text = self.text(row, col).to_string();
        let number = preview::is_number(&text);
        let empty = text.is_empty();
        let table = cx.entity().downgrade();
        cell.id(("sheet-td", row * preview_cols(self) + at))
            .when(hit, |cell| cell.bg(mark))
            .when(row == 0, |cell| cell.font_weight(FontWeight::SEMIBOLD))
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
                let table = table.clone();
                menu.item(PopupMenuItem::new(tr("复制")).disabled(empty).on_click(
                    move |_, _, cx| {
                        table.update(cx, |table, cx| copy_cell(table, cx)).ok();
                    },
                ))
            })
            .into_any_element()
    }

    fn cell_label(&self, row: usize, col: usize, _: &App) -> Option<SharedString> {
        match col {
            0 => Some((row + 1).to_string().into()),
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
        div()
            .px(px(14.))
            .py(px(10.))
            .text_size(ui::text_px(12.))
            .text_color(cx.theme().muted_foreground)
            .child(tr("此工作表为空"))
    }
}

fn preview_cols(grid: &Grid) -> usize {
    grid.columns.len().max(1)
}

/// 把选中的那一格放进剪贴板；没选、格子是空的不动。
pub(super) fn copy_cell(table: &mut TableState<Grid>, cx: &mut Context<TableState<Grid>>) {
    let Some((row, col)) = table.selected_cell() else {
        return;
    };
    let text = table.delegate().text(row, col).to_string();
    if !text.is_empty() {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }
}
