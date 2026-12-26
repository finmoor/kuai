//! 两版表格的对比（见 [`super::preview_diff`]）：和文件预览的表格（[`super::sheet_grid`]）同一套格子，画法照
//! 原型 `merge-requests.html` 第 ⑥ 屏。
//!
//! 合在一起画时有旧、新两列行号，改了的一格写「旧值 新值」；并排时左旧右新各一张，对面没有的行、列画斜纹，
//! 两张共用一份滚动。没有改动的一段折成一行。选中哪一格、查找到哪些由 [`PreviewDiff`] 记着，这里只画、把
//! 点了什么交回去：折叠的一行、两张表选同一格，组件库的表格自己管不了。

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use fr_core::i18n::tr;
use fr_core::preview;
use fr_core::preview_diff::{Change, Compared, DiffColumn, RowDiff, SheetDiff};
use fr_core::tf;
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::table::{Column, TableDelegate, TableState};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::preview_diff::PreviewDiff;
use super::sheet_grid::{COL_MAX, COL_MIN, FONT, PAD, ROW, text_width, wide};

/// 旧值、新值写在一格里时中间空多少。
const GAP: f32 = 7.;

/// 画哪一版。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Half {
    /// 合在一起
    Both,
    Old,
    New,
}

/// 画的一行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Line {
    /// 数据里的第几行
    Row(usize),
    /// 没有改动、折起来的一段：从第几行到第几行（不含）
    Fold(usize, usize),
}

impl Line {
    /// 这一行头一个数据行。
    pub(super) fn first(self) -> usize {
        match self {
            Line::Row(row) | Line::Fold(row, _) => row,
        }
    }
}

/// 一格：数据里的第几行、第几列。
pub(super) type Spot = (usize, usize);

/// 查找到的格子，停着的那一格。
#[derive(Default)]
pub(super) struct Found {
    pub(super) hits: HashSet<Spot>,
    pub(super) now: Option<Spot>,
}

pub(super) struct DiffGrid {
    view: WeakEntity<PreviewDiff>,
    pub(super) half: Half,
    compared: Arc<Compared>,
    sheet: usize,
    columns: Vec<DiffColumn>,
    note: String,
    /// 下面几样画之前换成最新的（[`PreviewDiff`]）
    pub(super) lines: Rc<Vec<Line>>,
    pub(super) picked: Option<Spot>,
    pub(super) found: Rc<Found>,
    /// 键盘焦点在这张表里
    pub(super) focused: bool,
    /// 各列的宽，头一两个是行号
    widths: Vec<Pixels>,
    measured: (Pixels, SharedString),
}

impl DiffGrid {
    pub(super) fn new(
        view: WeakEntity<PreviewDiff>,
        half: Half,
        compared: Arc<Compared>,
        sheet: usize,
    ) -> Self {
        let mut grid = Self {
            view,
            half,
            compared,
            sheet,
            columns: Vec::new(),
            note: String::new(),
            lines: Rc::default(),
            picked: None,
            found: Rc::default(),
            focused: false,
            widths: Vec::new(),
            measured: Default::default(),
        };
        if let Some(sheet) = grid.sheet() {
            (grid.columns, grid.note) = (sheet.columns(), sheet.note());
        }
        grid
    }

    fn sheet(&self) -> Option<&SheetDiff> {
        self.compared.sheets.get(self.sheet)
    }

    fn whole(&self) -> bool {
        self.sheet().is_some_and(SheetDiff::is_whole)
    }

    /// 行号有几列：合在一起画的旧、新各一列。
    pub(super) fn numbers(&self) -> usize {
        match self.half == Half::Both && !self.whole() {
            true => 2,
            false => 1,
        }
    }

    /// 列名占了头上几行（0 或 1）：固定在列号下面，不跟着滚。
    pub(super) fn head(&self) -> usize {
        let head = self.sheet().is_some_and(|sheet| sheet.head);
        usize::from(head && !self.lines.is_empty())
    }

    pub(super) fn head_lines(&self) -> f32 {
        1. + self.head() as f32
    }

    /// 表尾「后面 n 行未比较」在第几行；都比了没有。
    fn tail(&self) -> Option<usize> {
        let any = !self.note.is_empty() && !self.lines.is_empty();
        any.then(|| self.lines.len() - self.head())
    }

    /// 照现在的字体、字号量各列的宽；没变时不重量。返回量没量。
    pub(super) fn measure(&mut self, window: &Window, cx: &App) -> bool {
        let now = (window.rem_size(), cx.theme().font_family.clone());
        if self.measured == now && !self.widths.is_empty() {
            return false;
        }
        let fit = |text: &str| wide(text, window, cx) + px(PAD * 2. + 2.);
        let most = |side: fn(&RowDiff) -> Option<u32>| {
            let rows = self.sheet().map_or(&[][..], |sheet| &sheet.rows);
            rows.iter().filter_map(side).max().unwrap_or(0)
        };
        let (old, new) = (most(|row| row.at.old), most(|row| row.at.new));
        let mut widths = match self.numbers() {
            2 => [old, new]
                .map(|one| fit(&one.to_string()).max(px(40.)))
                .to_vec(),
            _ => vec![fit(&old.max(new).to_string()).max(px(46.))],
        };
        widths.extend(self.columns.iter().map(|column| {
            let name = match self.half {
                Half::Both => column.name(),
                Half::Old => &column.old,
                Half::New => &column.new,
            };
            let mut width = fit(name).max(fit(&column.widest));
            let (was, now) = &column.pair;
            if self.half == Half::Both && !was.is_empty() {
                width = width.max(fit(was) + wide(now, window, cx) + px(GAP));
            }
            width.clamp(px(COL_MIN), px(COL_MAX))
        }));
        self.widths = widths;
        self.measured = now;
        true
    }

    /// 表格第 `row` 行（不算列名）画的是哪一行。
    fn line(&self, row: usize) -> Option<Line> {
        self.lines.get(row + self.head()).copied()
    }

    /// 这一格在这张表里的字（复制用）。
    pub(super) fn text(&self, (row, col): Spot) -> &str {
        let cell = (self.sheet())
            .and_then(|sheet| sheet.rows.get(row)?.cells.get(col))
            .map_or(("", ""), |cell| cell.both());
        match (self.half, cell) {
            (Half::Old, (old, _)) => old,
            (Half::New, (_, new)) | (Half::Both, (_, new)) if !new.is_empty() => new,
            (Half::New, _) => "",
            (Half::Both, (old, _)) => old,
        }
    }

    /// 行号，和它的颜色。
    fn number(&self, row: &RowDiff, at: usize, cx: &App) -> (Option<u32>, Option<Hsla>) {
        let (old, new) = (row.at.old, row.at.new);
        let number = match self.half {
            Half::Both if self.whole() => old.or(new),
            Half::Both if at == 0 => old,
            Half::Both => new,
            Half::Old => old,
            Half::New => new,
        };
        let color = match row.state {
            Change::Added if !self.whole() => Some(ui::tones(cx).add_fg),
            Change::Removed if !self.whole() => Some(ui::tones(cx).del_fg),
            _ => None,
        };
        (number, color)
    }

    /// 对面有、这一版没有的行。
    fn ghost(&self, row: &RowDiff) -> bool {
        match self.half {
            Half::Both => false,
            Half::Old => row.at.old.is_none(),
            Half::New => row.at.new.is_none(),
        }
    }

    /// 对面有、这一版没有的列。
    fn blank_column(&self, col: usize) -> bool {
        self.columns.get(col).is_some_and(|column| match self.half {
            Half::Both => false,
            Half::Old => column.old.is_empty(),
            Half::New => column.new.is_empty(),
        })
    }

    /// 行号那一格，`col` 是第几列行号。
    fn number_cell(&self, line: usize, col: usize, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let row = match self.lines.get(line) {
            Some(Line::Row(row)) => *row,
            _ => return div().into_any_element(),
        };
        let row_diff = self.sheet().and_then(|sheet| sheet.rows.get(row));
        let (number, color) = row_diff.map_or((None, None), |row| self.number(row, col, cx));
        let view = self.view.clone();
        frame(theme.border)
            .id(("diff-row-number", line * 2 + col))
            .justify_end()
            .bg(theme.sidebar)
            .text_size(ui::text_px(11.5))
            .text_color(color.unwrap_or(theme.muted_foreground))
            .font_family(theme.mono_font_family.clone())
            .children(number.map(|number| number.to_string()))
            .on_click(move |_, _, cx| {
                view.update(cx, |view, cx| view.pick(Some((row, 0)), cx))
                    .ok();
            })
            .into_any_element()
    }

    /// 数据里的一格。`line` 是画着的第几行（列名那一行是 0）。
    fn cell(&self, line: usize, col: usize, window: &Window, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let Some(Line::Row(at)) = self.lines.get(line).copied() else {
            return div().into_any_element();
        };
        let Some(row) = self.sheet().and_then(|sheet| sheet.rows.get(at)) else {
            return div().into_any_element();
        };
        let spot = (at, col);
        let tones = ui::tones(cx);
        let (add, del, warn) = (tones.add_fg, tones.del_fg, theme.warning);
        let ghost = self.ghost(row);
        let (old, new) = row.cells.get(col).map_or(("", ""), |cell| cell.both());
        let changed = !ghost && old != new;
        let whole_row = match row.state {
            _ if ghost || self.whole() => None,
            Change::Added => Some(add),
            Change::Removed => Some(del),
            _ => None,
        };
        let text = match ghost {
            true => "",
            false => self.text(spot),
        };
        // 底色：查找到的盖住改动的
        let mark = match self.found.now == Some(spot) {
            _ if ghost => None,
            true => Some(warn.opacity(0.48)),
            false if self.found.hits.contains(&spot) => Some(warn.opacity(0.24)),
            false => None,
        };
        let tint = match (self.half, changed) {
            (_, false) => whole_row.map(|color| color.opacity(0.14)),
            _ if text.is_empty() => None,
            (Half::Old, _) => Some(del.opacity(0.14)),
            (Half::New, _) => Some(add.opacity(0.14)),
            (Half::Both, _) if new.is_empty() => Some(del.opacity(0.14)),
            (Half::Both, _) if old.is_empty() => Some(add.opacity(0.14)),
            (Half::Both, _) => Some(warn.opacity(0.13)),
        };
        let blank = mark.is_none() && tint.is_none() && (ghost || self.blank_column(col));
        let merged = changed && self.half == Half::Both;
        let number = match merged {
            true => {
                let either = |a: &str, b: &str| match a.is_empty() {
                    true => preview::is_number(b),
                    false => preview::is_number(a),
                };
                either(old, new) && either(new, old)
            }
            false => preview::is_number(text),
        };
        let part = |id: &'static str, value: &str, was: bool| {
            let said = preview::one_line(value);
            let weight = match was {
                true => FontWeight::NORMAL,
                false => FontWeight::MEDIUM,
            };
            // 两样放不下时短的给足，剩下的给长的
            let room = text_width(said.to_string(), weight, window, cx).ceil() + px(1.);
            div()
                .id(id)
                .flex_1()
                .min_w_0()
                .max_w(room)
                .truncate()
                .text_color(if was { del } else { add })
                .font_weight(weight)
                .when(was, |part| part.line_through())
                .child(said)
        };
        let content: Option<AnyElement> = if merged {
            let empty = |value: &str| match value.is_empty() {
                true => tr("空").to_string(),
                false => preview::one_line(value).to_string(),
            };
            let tip: SharedString = format!("{} → {}", empty(old), empty(new)).into();
            Some(
                h_flex()
                    .id("diff-cell-parts")
                    .size_full()
                    .min_w_0()
                    .gap(px(GAP))
                    .when(number, |parts| parts.justify_end())
                    .when(!old.is_empty(), |parts| parts.child(part("was", old, true)))
                    .when(!new.is_empty(), |parts| {
                        parts.child(part("now", new, false))
                    })
                    .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                    .into_any_element(),
            )
        } else {
            (!text.is_empty()).then(|| {
                ui::clipped_with_tip("sheet-text", preview::one_line(text), text.to_string())
                    .flex_1()
                    .when(number, |text| text.text_right())
                    .when(!number, |text| text.text_left())
                    // 删掉的整行划掉
                    .when(whole_row == Some(del), |text| text.line_through())
                    .into_any_element()
            })
        };
        let (view, menu_view) = (self.view.clone(), self.view.clone());
        let copies = match changed {
            true => vec![
                (tr("复制新值"), new.to_string()),
                (tr("复制旧值"), old.to_string()),
            ],
            false => vec![(tr("复制"), text.to_string())],
        };
        let accent = theme.primary;
        let picked = self.picked == Some(spot);
        let focused = self.focused;
        // 右键留在格子里：组件库的行收到会给整行画框
        div()
            .size_full()
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(
                frame(theme.border)
                    .id(("diff-cell", line * self.columns.len().max(1) + col))
                    .relative()
                    .when(blank, |cell| {
                        cell.bg(pattern_slash(theme.list_hover, 1., 6.))
                    })
                    .when_some(mark.or(tint), |cell, color| cell.bg(color))
                    .children(content)
                    .when(picked, |cell| {
                        cell.child(div().absolute().inset_0().border_color(accent).map(|edge| {
                            match focused {
                                true => edge.border_2(),
                                false => edge.border_1(),
                            }
                        }))
                    })
                    .on_click(move |_, _, cx| {
                        view.update(cx, |view, cx| view.pick(Some(spot), cx)).ok();
                    })
                    .context_menu(move |menu, _, cx| {
                        (menu_view.update(cx, |view, cx| view.pick(Some(spot), cx))).ok();
                        copy_menu(menu, &copies)
                    }),
            )
            .into_any_element()
    }

    /// 表格第 `col` 列：行号的第几列，或数据的第几列。
    fn data_column(&self, col: usize) -> Result<usize, usize> {
        col.checked_sub(self.numbers()).ok_or(col)
    }
}

/// 一格的框：左右留白，右边一条线。
fn frame(border: Hsla) -> Div {
    h_flex()
        .size_full()
        .px(px(PAD))
        .border_r_1()
        .border_color(border)
}

fn copy_menu(menu: PopupMenu, copies: &[(&'static str, String)]) -> PopupMenu {
    copies.iter().fold(menu, |menu, (label, text)| {
        let text = text.clone();
        menu.item(
            PopupMenuItem::new(*label)
                .disabled(text.is_empty())
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                }),
        )
    })
}

impl TableDelegate for DiffGrid {
    fn columns_count(&self, _: &App) -> usize {
        match self.columns.is_empty() {
            true => 0,
            false => self.columns.len() + self.numbers(),
        }
    }

    fn rows_count(&self, _: &App) -> usize {
        self.lines.len() - self.head() + usize::from(self.tail().is_some())
    }

    fn column(&self, col: usize, _: &App) -> Column {
        let name = match self.data_column(col) {
            Ok(at) => self.columns[at].name().to_string(),
            Err(_) => String::new(),
        };
        let column = Column::new(SharedString::from(col.to_string()), name)
            .width(self.widths.get(col).copied().unwrap_or(px(100.)))
            .text_center()
            .p_0()
            .movable(false);
        match col < self.numbers() {
            true => column.fixed_left().resizable(false).selectable(false),
            false => column,
        }
    }

    fn render_header(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        div().id("diff-grid-head").bg(cx.theme().sidebar)
    }

    fn render_th(
        &mut self,
        col: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted, hover) = (theme.border, theme.muted_foreground, theme.list_hover);
        let at = self.data_column(col);
        let name = at.ok().map(|at| {
            let column = &self.columns[at];
            match self.half {
                Half::Both => column.name().to_string(),
                Half::Old => column.old.clone(),
                Half::New => column.new.clone(),
            }
        });
        let blank = name.as_ref().is_some_and(String::is_empty);
        let letter = h_flex()
            .h(px(ROW))
            .flex_none()
            .justify_center()
            .when(blank, |cell| cell.bg(pattern_slash(hover, 1., 6.)))
            .text_color(muted)
            .children(name);
        let names = (self.head() > 0).then(|| {
            div()
                .h(px(ROW))
                .flex_none()
                .border_t_1()
                .border_color(border)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.foreground)
                .child(match at {
                    Ok(at) => div()
                        .id(("diff-name-cell", at))
                        .test_support()
                        .size_full()
                        .child(self.cell(0, at, window, cx))
                        .into_any_element(),
                    Err(at) => self.number_cell(0, at, cx),
                })
        });
        // 盖过组件给排序图标留的那一块，同看文件的表格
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
        let theme = cx.theme();
        let (muted, fg, hover, accent) = (
            theme.muted_foreground,
            theme.foreground,
            theme.list_hover,
            theme.primary,
        );
        let line = div().id(("diff-row", row));
        let wide = h_flex()
            .absolute()
            .inset_0()
            .px(px(14.))
            .gap(px(8.))
            .text_size(ui::text_px(12.))
            .text_color(muted);
        if self.tail() == Some(row) {
            return line.relative().child(wide.child(self.note.clone()));
        }
        let Some(Line::Fold(from, to)) = self.line(row) else {
            return line;
        };
        let picked = self.picked.is_some_and(|(at, _)| (from..to).contains(&at));
        let view = self.view.clone();
        line.relative().child(
            wide.id(("diff-fold", from))
                .test_support()
                .bg(hover)
                .cursor_pointer()
                .hover(|s| s.text_color(fg))
                .when(picked, |fold| {
                    fold.text_color(fg).border_1().border_color(accent)
                })
                .child(ui::icon(IconName::UnfoldVertical).size(px(12.)).flex_none())
                .child(tf!("{n} 行未改动", n = to - from))
                .on_click(move |_, _, cx| {
                    view.update(cx, |view, cx| view.unfold(from, cx)).ok();
                }),
        )
    }

    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let line = row + self.head();
        let cell = match self.data_column(col) {
            Ok(at) => self.cell(line, at, window, cx),
            Err(at) => self.number_cell(line, at, cx),
        };
        div().size_full().text_size(ui::text_px(FONT)).child(cell)
    }

    fn cell_label(&self, row: usize, col: usize, cx: &App) -> Option<SharedString> {
        let Line::Row(at) = self.line(row)? else {
            return None;
        };
        let data = self.sheet()?.rows.get(at)?;
        match self.data_column(col) {
            Err(col) => {
                let number = self.number(data, col, cx).0?;
                Some(number.to_string().into())
            }
            Ok(_) if self.ghost(data) => None,
            Ok(col) => match data.cells.get(col)?.both() {
                (old, new) if old != new && self.half == Half::Both => {
                    Some(format!("{old} → {new}").into())
                }
                _ => Some(self.text((at, col)).to_string().into()),
            },
        }
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let said = match self.note.is_empty() {
            true => tr("此工作表为空").to_string(),
            false => self.note.clone(),
        };
        div()
            .px(px(14.))
            .py(px(10.))
            .text_size(ui::text_px(12.))
            .text_color(cx.theme().muted_foreground)
            // 只有列名的不说空
            .children((self.head() == 0).then_some(said))
    }
}
