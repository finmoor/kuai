//! 本地修改里的批注（`docs/design/six-features/` 第 1 条；存取、整理成一句话见 [`fr_ui::notes`]）。
//!
//! 悬停一行，行号那里出一个小按钮，点了在这一行下面写批注（这一行在选中的几行里时写给这几行）；写好
//! 的画在它最后一行下面，文件列表里标出几条，顶栏的「批注 N」列出全部、填进会话。
//!
//! 上下排的改动是 uniform_list，每行一样高：批注按行高切成几行插在代码行之间（[`Slot`]），字先按卡片
//! 宽度折好（[`wrap`]）；正在写的框占 [`EDITOR_ROWS`] 行，整个画在其中看得见的头一行里，往下伸到后面
//! 空着的几行。并排看时插不进去，只在顶栏的清单里。

use std::collections::HashMap;
use std::rc::Rc;

use fr_core::i18n::tr;
use fr_core::patch::LineKind;
use fr_core::tf;
use fr_term::term_board::{BoardHandle, Row as TermRow, TermId};
use fr_ui::notes::{self, Note};
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::super::stage_diff::{Row, StageDiff};
use super::super::{RepoEvent, RepoView, file_tree};
use super::{Area, Colors, colors, kind_color};

/// 正在写的框占几行
const EDITOR_ROWS: usize = 6;
/// 一条批注最多画几行字，多了最后一行末尾省略（全文点编辑看）
const CARD_LINES: usize = 8;
/// 卡片的宽度跟着改动区，在这两个数之间；还没量到改动区多宽时用 [`CARD_DEFAULT`]
const CARD_MAX: f32 = 640.;
const CARD_MIN: f32 = 240.;
const CARD_DEFAULT: f32 = 560.;
/// 卡片左右的内边距
const CARD_PAD: f32 = 12.;
/// 行号两格加符号一格：卡片从代码开头那里画起
const GUTTER: f32 = 48. + 48. + 16.;
/// 卡片和上下的代码之间空出来的
const CARD_GAP: f32 = 4.;

/// 列表里的一行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Slot {
    /// 改动里的一行（[`StageDiff::rows`] 的下标）
    Row(usize),
    /// 一条批注（[`NoteLayout::notes`] 的下标）的第几行：0 是标题，后面是字
    Note(usize, usize),
    /// 正在写的框的第几行
    Edit(usize),
}

/// 一份改动连同批注怎么排。
pub(super) struct NoteLayout {
    pub(super) slots: Vec<Slot>,
    /// 改动里的第几行排在 `slots` 的第几个
    pub(super) at: Vec<usize>,
    /// 画出来的批注（这个文件里、找得到它那一行的）和折好的字
    pub(super) notes: Vec<(Note, Vec<SharedString>)>,
    /// 改动里的哪几行在批注里：行号那一格画一道竖线
    pub(super) covered: Vec<bool>,
    /// 卡片多宽
    pub(super) card: f32,
}

/// 正在写的批注。
pub(super) struct NoteEdit {
    path: String,
    line: u32,
    end: u32,
    removed: bool,
    /// 改的是已有的哪一条；新写的是 None
    id: Option<u64>,
    input: Entity<TextareaState>,
    _events: Subscription,
}

/// 改动里的一行在批注里怎么认：新文件的行号；删除的行是修改前的行号，带 `true`。块标题、头部是 None。
pub(super) fn line_key(diff: &StageDiff, ix: usize) -> Option<(u32, bool)> {
    let Row::Line(h, l) = *diff.rows.get(ix)? else {
        return None;
    };
    let line = diff.file.hunks.get(h)?.lines.get(l)?;
    match line.kind {
        LineKind::Removed => Some((line.old_no?, true)),
        LineKind::Added | LineKind::Context => Some((line.new_no?, false)),
    }
}

/// 改动里第 `ix` 行的内容（去掉行尾空白）；块标题、头部是 None。
fn line_text(diff: &StageDiff, ix: usize) -> Option<String> {
    let Row::Line(h, l) = *diff.rows.get(ix)? else {
        return None;
    };
    let line = diff.file.hunks.get(h)?.lines.get(l)?;
    Some(
        String::from_utf8_lossy(&line.content)
            .trim_end()
            .to_string(),
    )
}

/// 批注写下时那一行的内容和现在对不上了（前面插了、删了行）：在这份改动里找内容一样的那一行，只有
/// 一处就挪过去（整段一起挪），找不到或者不止一处就当找不到它那一行（不画，免得挂到别的代码上）。
fn relocate(note: &mut Note, keys: &[Option<(u32, bool)>], texts: &[Option<String>]) {
    let Some(anchor) = note.anchor.as_deref() else {
        return;
    };
    let anchor = anchor.trim_end();
    let here = (keys.iter().zip(texts))
        .find(|(key, _)| **key == Some((note.end, note.removed)))
        .and_then(|(_, text)| text.as_deref());
    if here == Some(anchor) {
        return;
    }
    let mut same = (keys.iter().zip(texts))
        .filter(|(key, text)| {
            key.is_some_and(|(_, removed)| removed == note.removed)
                && text.as_deref() == Some(anchor)
        })
        .filter_map(|(key, _)| key.map(|(line, _)| line));
    match (same.next(), same.next()) {
        (Some(end), None) => {
            let span = note.end - note.line;
            note.end = end;
            note.line = end.saturating_sub(span);
        }
        // 没有这样的行，或者不止一处：放到一个找不到的行上
        _ => note.end = u32::MAX,
    }
}

/// 这份改动能不能写、画批注：上下排着看（并排时插不进去）；已暂存的那一份只在文件没有未暂存的改动
/// 时算（不然行号和工作区对不上）。
pub(super) fn notes_here(diff: &StageDiff, split: bool) -> bool {
    !split && (diff.area == Area::Unstaged || diff.entry.unstaged.is_none())
}

/// 改动里的第 `row` 行在列表里排第几（中间插着批注）。
pub(super) fn shown_row(layout: Option<&NoteLayout>, row: usize) -> usize {
    layout
        .and_then(|layout| layout.at.get(row).copied())
        .unwrap_or(row)
}

/// 卡片多宽：改动区（`list`，还没量到是 0）减去行号，限在 [`CARD_MIN`]～[`CARD_MAX`]。
fn card_width(list: f32) -> f32 {
    match list > 0. {
        true => (list - GUTTER - 24.).clamp(CARD_MIN, CARD_MAX),
        false => CARD_DEFAULT,
    }
}

/// 把批注的字按宽度 `width` 折成一行行（字号 `size`）。宽度是估的，宁大勿小：汉字、全角算一个字号宽，
/// 别的算 0.62 个；英文尽量在空格处折。空行不要。最多 [`CARD_LINES`] 行，多了最后一行末尾加「…」。
pub(super) fn wrap(text: &str, width: f32, size: f32) -> Vec<SharedString> {
    let char_width = |ch: char| match ch as u32 {
        0x2E80.. => size,
        _ => size * 0.62,
    };
    let mut out: Vec<String> = Vec::new();
    for para in text
        .lines()
        .map(str::trim_end)
        .filter(|p| !p.trim().is_empty())
    {
        let mut line = String::new();
        let mut used = 0.;
        // 这一行里最后一个空格后面从哪开始：英文在这里折
        let mut space: Option<usize> = None;
        for ch in para.chars() {
            let w = char_width(ch);
            if used + w > width && !line.is_empty() {
                let rest = match space {
                    Some(at) if at < line.len() => line.split_off(at),
                    _ => String::new(),
                };
                out.push(line.trim_end().to_string());
                used = rest.chars().map(char_width).sum();
                line = rest;
                space = None;
            }
            line.push(ch);
            used += w;
            if ch == ' ' {
                space = Some(line.len());
            }
        }
        out.push(line);
    }
    if out.len() > CARD_LINES {
        out.truncate(CARD_LINES);
        if let Some(last) = out.last_mut() {
            last.push('…');
        }
    }
    out.into_iter().map(SharedString::from).collect()
}

/// 排：每条批注插在它最后一行下面（找不到那一行的不画）；正在写的框插在它那一行下面，改的是已有的
/// 那条时顶替它。`keys` 是改动每一行的 [`line_key`]，`edit` 是正在写的（最后一行、删除的行、改的哪条）。
pub(super) fn layout(
    keys: &[Option<(u32, bool)>],
    notes: Vec<(Note, Vec<SharedString>)>,
    edit: Option<(u32, bool, Option<u64>)>,
    card: f32,
) -> NoteLayout {
    let find = |end: u32, removed: bool| keys.iter().position(|key| *key == Some((end, removed)));
    let covered = keys
        .iter()
        .map(|key| {
            key.is_some_and(|(line, removed)| {
                (notes.iter()).any(|(note, _)| note.covers(line, removed))
            })
        })
        .collect();
    let editing = edit.and_then(|(_, _, id)| id);
    let mut placed: Vec<(usize, (Note, Vec<SharedString>))> = (notes.into_iter())
        .filter(|(note, _)| Some(note.id) != editing)
        .filter_map(|(note, lines)| Some((find(note.end, note.removed)?, (note, lines))))
        .collect();
    placed.sort_by_key(|(ix, (note, _))| (*ix, note.line, note.id));
    let editor = edit.and_then(|(end, removed, _)| find(end, removed));
    let (rows, notes): (Vec<usize>, Vec<(Note, Vec<SharedString>)>) = placed.into_iter().unzip();
    let mut slots = Vec::with_capacity(keys.len() + EDITOR_ROWS);
    let mut at = Vec::with_capacity(keys.len());
    let mut next = 0;
    for ix in 0..keys.len() {
        at.push(slots.len());
        slots.push(Slot::Row(ix));
        while rows.get(next) == Some(&ix) {
            slots.extend((0..=notes[next].1.len()).map(|part| Slot::Note(next, part)));
            next += 1;
        }
        if editor == Some(ix) {
            slots.extend((0..EDITOR_ROWS).map(Slot::Edit));
        }
    }
    NoteLayout {
        slots,
        at,
        notes,
        covered,
        card,
    }
}

/// 「第 16 行」「第 8–11 行」。
fn lines_label(line: u32, end: u32) -> String {
    Note {
        id: 0,
        path: String::new(),
        line,
        end,
        removed: false,
        text: String::new(),
        anchor: None,
    }
    .lines()
}

/// 行首的小图标按钮（批注卡片标题里的编辑、删除）：18 见方，放得进最矮的一行。
fn icon_button(
    id: impl Into<ElementId>,
    icon: IconName,
    tip: &'static str,
    c: Colors,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .size(px(18.))
        .rounded(px(4.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_color(c.muted)
        .hover(|s| s.bg(c.hover))
        .child(Icon::new(icon).size(px(12.)))
        .tooltip(move |window, cx| ui::tip(tr(tip), window, cx))
}

/// 文件列表里有几条批注（图标加数字）。
pub(super) fn note_badge(n: usize, c: Colors) -> Div {
    h_flex()
        .flex_none()
        .gap(px(3.))
        .text_xs()
        .text_color(c.muted)
        .child(Icon::new(IconName::MessageSquareText).size(px(12.)))
        .child(n.to_string())
}

impl RepoView {
    /// 排这一帧的改动和批注（上下排时，见 [`NoteLayout`]）；这个文件没有批注、也没在写时是 None（一行就是
    /// 一行）。顺带：正在写的不是这个文件的就收起；从清单里点的那条批注滚过去。
    pub(super) fn note_layout(
        &mut self,
        split: bool,
        cx: &mut Context<Self>,
    ) -> Option<Rc<NoteLayout>> {
        let diff = self.changes.diff.as_ref()?;
        let path = diff.entry.path.clone();
        if self
            .changes
            .note_edit
            .as_ref()
            .is_some_and(|edit| edit.path != path)
        {
            self.changes.note_edit = None;
        }
        if !notes_here(diff, split) {
            return None;
        }
        let all: Vec<Note> = (notes::of(&self.entry, cx).into_iter())
            .filter(|note| note.path == path)
            .collect();
        let edit = (self.changes.note_edit.as_ref()).map(|edit| (edit.end, edit.removed, edit.id));
        if all.is_empty() && edit.is_none() {
            self.changes.note_reveal = None;
            return None;
        }
        let size = fr_ui::zoom::code_size(cx);
        let list = f32::from(diff.scroll.0.borrow().base_handle.bounds().size.width);
        let card = card_width(list);
        let keys: Vec<_> = (0..diff.rows.len()).map(|ix| line_key(diff, ix)).collect();
        let texts: Vec<_> = (0..diff.rows.len()).map(|ix| line_text(diff, ix)).collect();
        let notes = (all.into_iter())
            .map(|mut note| {
                relocate(&mut note, &keys, &texts);
                let lines = wrap(&note.text, card - CARD_PAD * 2., size);
                (note, lines)
            })
            .collect();
        let layout = layout(&keys, notes, edit, card);
        if let Some((at, id)) = self.changes.note_reveal.take() {
            match at == path {
                true => {
                    let n = layout.notes.iter().position(|(note, _)| note.id == id);
                    let slot =
                        n.and_then(|n| layout.slots.iter().position(|s| *s == Slot::Note(n, 0)));
                    if let Some(slot) = slot {
                        diff.scroll.scroll_to_item(slot, ScrollStrategy::Center);
                    }
                }
                // 还没换到那个文件：下一帧再滚
                false => self.changes.note_reveal = Some((at, id)),
            }
        }
        Some(Rc::new(layout))
    }

    /// 改动里的第 `row` 行在列表里排第几（搜索滚过去时用，见 [`shown_row`]）。
    pub(in crate::repo) fn changes_shown_row(&self, row: usize) -> usize {
        shown_row(self.changes.note_layout.as_deref(), row)
    }

    /// 各文件有几条批注（文件列表里标）。
    pub(super) fn note_counts(&self, cx: &mut App) -> HashMap<String, usize> {
        let mut counts = HashMap::new();
        for note in notes::of(&self.entry, cx) {
            *counts.entry(note.path).or_insert(0) += 1;
        }
        counts
    }

    /// 改动的第 `ix` 行行号那一格里的东西：在批注里的画一道竖线，能写批注的悬停时出「添加批注」。
    pub(super) fn note_gutter(
        &self,
        cell: Div,
        ix: usize,
        covered: bool,
        writable: bool,
        row_height: f32,
        cx: &Context<Self>,
    ) -> Div {
        let primary = cx.theme().primary;
        let primary_fg = cx.theme().primary_foreground;
        cell.relative()
            .when(covered, |cell| {
                cell.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .h_full()
                        .w(px(2.))
                        .bg(primary),
                )
            })
            .when(writable, |cell| {
                cell.child(
                    div()
                        .id(("note-line", ix))
                        .test_support()
                        .absolute()
                        .top(px(((row_height - 16.) / 2.).max(0.)))
                        .left(px(4.))
                        .size(px(16.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .bg(primary)
                        .text_color(primary_fg)
                        .cursor_pointer()
                        .invisible()
                        .group_hover("diff-line", |s| s.visible())
                        .child(Icon::new(IconName::MessageSquarePlus).size(px(11.)))
                        .tooltip(|window, cx| ui::tip(tr("添加批注"), window, cx))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.start_note(ix, window, cx);
                            }),
                        ),
                )
            })
    }

    /// 列表里批注的一行（`part` 0 是标题：第几行、编辑、删除；后面是折好的字）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn note_slice(
        &self,
        layout: &NoteLayout,
        n: usize,
        part: usize,
        row_height: f32,
        size: f32,
        c: Colors,
        cx: &Context<Self>,
    ) -> AnyElement {
        let row = div().h(px(row_height)).w_full();
        let Some((note, lines)) = layout.notes.get(n) else {
            return row.into_any_element();
        };
        let last = part == lines.len();
        let slice = h_flex()
            .w(px(layout.card))
            .h_full()
            .px(px(CARD_PAD))
            .gap(px(4.))
            .bg(ui::tones(cx).card)
            .border_l_1()
            .border_r_1()
            .border_color(c.border)
            .when(part == 0, |d| d.border_t_1().rounded_t(px(8.)))
            .when(last, |d| d.border_b_1().rounded_b(px(8.)));
        let slice = match part {
            0 => {
                let id = note.id;
                slice
                    .text_size(px(size - 1.))
                    .text_color(c.muted)
                    .child(div().flex_1().min_w_0().truncate().child(note.lines()))
                    .child(
                        icon_button(("note-edit", n), IconName::Pencil, "编辑", c)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.edit_note(id, window, cx)
                            }))
                            .test_support(),
                    )
                    .child(
                        icon_button(("note-delete", n), IconName::Trash, "删除", c)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                notes::remove(&this.entry, &[id], cx)
                            }))
                            .test_support(),
                    )
            }
            part => slice.text_size(px(size)).child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .children(lines.get(part - 1).cloned()),
            ),
        };
        row.pl(px(GUTTER))
            .when(part == 0, |d| d.pt(px(CARD_GAP)))
            .when(last, |d| d.pb(px(CARD_GAP)))
            .child(slice)
            .into_any_element()
    }

    /// 列表里正在写的框的第 `part` 行：框整个画在看得见的头一行（`first`）里，往下伸到后面几行。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn note_editor(
        &self,
        part: usize,
        first: bool,
        layout: &NoteLayout,
        row_height: f32,
        size: f32,
        c: Colors,
        cx: &Context<Self>,
    ) -> AnyElement {
        let row = div().h(px(row_height)).w_full().relative();
        let Some(edit) = self
            .changes
            .note_edit
            .as_ref()
            .filter(|_| part == 0 || first)
        else {
            return row.into_any_element();
        };
        let height = EDITOR_ROWS as f32 * row_height - CARD_GAP * 2.;
        // 框里：上下内边距 16、标题一行、按钮 28、两处间隔 12，剩下的给输入框
        let text_height = (height - 16. - (size - 1.) * 1.5 - 28. - 12.).max(row_height);
        let empty = edit.input.read(cx).value().trim().is_empty();
        let save = match edit.id {
            Some(_) => tr("保存"),
            None => tr("添加批注"),
        };
        let editor = v_flex()
            .absolute()
            .top(px(CARD_GAP - part as f32 * row_height))
            .left(px(GUTTER))
            .w(px(layout.card))
            .h(px(height))
            .px(px(CARD_PAD))
            .py(px(8.))
            .gap(px(6.))
            .rounded(px(8.))
            .border_1()
            .border_color(cx.theme().primary)
            .bg(ui::tones(cx).card)
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.cancel_note(window, cx);
                }
            }))
            .child(
                div()
                    .text_size(px(size - 1.))
                    .text_color(c.muted)
                    .child(lines_label(edit.line, edit.end)),
            )
            .child(
                Textarea::new(&edit.input)
                    .appearance(false)
                    .bordered(false)
                    .p_0()
                    .text_size(px(size))
                    .aria_label(tr("批注"))
                    .h(px(text_height)),
            )
            .child(
                h_flex()
                    .gap(px(6.))
                    .justify_end()
                    .child(
                        Button::new("note-cancel")
                            .ghost()
                            .small()
                            .label(tr("取消"))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.cancel_note(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("note-save")
                            .primary()
                            .small()
                            .label(save)
                            .tooltip("Ctrl+Enter")
                            .disabled(empty)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.save_note(window, cx)),
                            ),
                    ),
            );
        row.child(editor).into_any_element()
    }

    /// 在改动的第 `ix` 行写批注：这一行在选中的几行里时写给这几行（有新增的行按新行号，只选了删除的
    /// 行按修改前的行号）。正写着一条、里面有字时不换，光标回到它那里。
    fn start_note(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(edit) = &self.changes.note_edit
            && !edit.input.read(cx).value().trim().is_empty()
        {
            edit.input.update(cx, |input, cx| input.focus(window, cx));
            return;
        }
        let Some(diff) = &self.changes.diff else {
            return;
        };
        let Some(key) = line_key(diff, ix) else {
            return;
        };
        let picked: Vec<(u32, bool)> = match diff.selected.get(ix).copied().unwrap_or(false) {
            true => (0..diff.rows.len())
                .filter(|&row| diff.selected[row])
                .filter_map(|row| line_key(diff, row))
                .collect(),
            false => vec![key],
        };
        let added: Vec<u32> = (picked.iter())
            .filter(|(_, removed)| !removed)
            .map(|(line, _)| *line)
            .collect();
        let (lines, removed) = match added.is_empty() {
            false => (added, false),
            true => (picked.iter().map(|(line, _)| *line).collect(), true),
        };
        let (Some(&line), Some(&end)) = (lines.iter().min(), lines.iter().max()) else {
            return;
        };
        let path = diff.entry.path.clone();
        log::info!("批注：在 {path} 第 {line}–{end} 行写");
        self.open_editor(path, line, end, removed, None, String::new(), window, cx);
    }

    /// 改已有的一条批注。
    fn edit_note(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(note) = notes::of(&self.entry, cx)
            .into_iter()
            .find(|note| note.id == id)
        else {
            return;
        };
        self.open_editor(
            note.path,
            note.line,
            note.end,
            note.removed,
            Some(id),
            note.text,
            window,
            cx,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn open_editor(
        &mut self,
        path: String,
        line: u32,
        end: u32,
        removed: bool,
        id: Option<u64>,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| TextareaState::new(window, cx).placeholder(tr("输入批注")));
        input.update(cx, |input, cx| {
            // 改已有的：光标放在最后
            let end = text.len();
            if !text.is_empty() {
                input.set_value(text, window, cx);
                input.set_selected_range(end..end, cx);
            }
            input.focus(window, cx);
        });
        let events = cx.subscribe_in(
            &input,
            window,
            |this, input, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter {
                    secondary: true, ..
                } => {
                    input.update(cx, |input, cx| super::undo_enter_newline(input, window, cx));
                    this.save_note(window, cx);
                }
                InputEvent::Change => cx.notify(),
                _ => {}
            },
        );
        self.changes.note_edit = Some(NoteEdit {
            path,
            line,
            end,
            removed,
            id,
            input,
            _events: events,
        });
        cx.notify();
    }

    /// 存下正在写的：新写的加上，改的换掉字（改成空的删掉）。
    fn save_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.changes.note_edit.take() else {
            return;
        };
        let text = edit.input.read(cx).value().trim().to_string();
        match edit.id {
            Some(id) => notes::update(&self.entry, id, text, cx),
            None if text.is_empty() => {}
            None => {
                let anchor = (self.changes.diff.as_ref()).and_then(|diff| {
                    let ix = (0..diff.rows.len())
                        .find(|&ix| line_key(diff, ix) == Some((edit.end, edit.removed)))?;
                    line_text(diff, ix)
                });
                let note = Note {
                    id: 0,
                    path: edit.path,
                    line: edit.line,
                    end: edit.end,
                    removed: edit.removed,
                    text,
                    anchor,
                };
                notes::add(&self.entry, note, cx);
            }
        }
        self.changes.diff_focus.focus(window, cx);
        cx.notify();
    }

    fn cancel_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.changes.note_edit = None;
        self.changes.diff_focus.focus(window, cx);
        cx.notify();
    }

    /// 正在写批注：光标在框里（这时按键是在打字，不是暂存、丢弃选中的行）。
    pub(super) fn writing_note(&self, window: &Window, cx: &App) -> bool {
        (self.changes.note_edit.as_ref())
            .is_some_and(|edit| edit.input.focus_handle(cx).is_focused(window))
    }

    /// 从清单里点了一条：到本地修改里它那个文件，滚到它那里。
    fn reveal_note(&mut self, note: &Note, window: &mut Window, cx: &mut Context<Self>) {
        self.show_changes_view(window, cx);
        self.select_change(&note.path, cx);
        self.changes.note_reveal = Some((note.path.clone(), note.id));
        cx.notify();
    }

    /// 顶栏的「批注 N」（这个仓库有批注时）：点开清单，选会话填进去。
    pub(in crate::repo) fn render_notes_chip(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let count = notes::of(&self.entry, cx).len();
        if count == 0 {
            return None;
        }
        let view = cx.entity();
        Some(
            Popover::new("repo-notes")
                .anchor(Anchor::TopRight)
                .trigger(NotesChip { count, open: false })
                .content(move |_, window, cx| {
                    let popover = cx.entity();
                    notes_tray(&view, &popover, window, cx)
                })
                .into_any_element(),
        )
    }

    /// 清单里选着的会话：选过、还在的那个；不然是最近干过活的对话会话，没有对话会话时是最近的终端。
    fn note_target(&self, sessions: &[TermRow]) -> Option<TermId> {
        let kept = (self.changes.note_target.as_ref())
            .filter(|id| sessions.iter().any(|row| row.id == **id));
        kept.cloned().or_else(|| {
            (sessions.iter())
                .find(|row| row.agent.is_some())
                .or(sessions.first())
                .map(|row| row.id.clone())
        })
    }

    /// 全部批注整理成一句话交给会话 `target`（主窗口填进去，见 [`RepoEvent::Fill`]）。
    fn fill_notes(&mut self, target: TermId, cx: &mut Context<Self>) {
        let all = notes::of(&self.entry, cx);
        if all.is_empty() {
            return;
        }
        let text = notes::message(&all);
        let ids = all.iter().map(|note| note.id).collect();
        cx.emit(RepoEvent::Fill {
            entry: self.entry.clone(),
            id: target,
            text,
            notes: ids,
        });
    }
}

/// 顶栏上的「批注 N」：主色描边的小圆角块（原型 `.chip`）。
#[derive(IntoElement)]
struct NotesChip {
    count: usize,
    open: bool,
}

impl Selectable for NotesChip {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl RenderOnce for NotesChip {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let primary = cx.theme().primary;
        h_flex()
            .id("repo-notes-chip")
            .test_support()
            .flex_none()
            .h(px(26.))
            .px(px(10.))
            .gap(px(6.))
            .rounded(px(13.))
            .border_1()
            .border_color(primary)
            .text_color(primary)
            .bg(primary.opacity(if self.open { 0.2 } else { 0.12 }))
            .hover(|s| s.bg(primary.opacity(0.2)))
            .cursor_pointer()
            .whitespace_nowrap()
            .text_size(ui::text_px(13.))
            .child(Icon::new(IconName::MessageSquareText).size(px(14.)))
            .child(tf!("批注 {n}", n = self.count))
    }
}

/// 「批注 N」点开的清单（原型 `.tray`）：全部批注（点了到那一行，悬停可删），下面选发给哪个会话、填入。
fn notes_tray(
    view: &Entity<RepoView>,
    popover: &Entity<PopoverState>,
    _window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let entry = view.read(cx).entry.clone();
    let all = notes::of(&entry, cx);
    let sessions = (cx.try_global::<BoardHandle>())
        .map(|board| board.0.read(cx).sessions_of(&entry))
        .unwrap_or_default();
    let this = view.read(cx);
    let target = this.note_target(&sessions);
    let c = colors(cx);
    let theme = cx.theme();
    let (border, active) = (theme.border, theme.list_active);
    // 文件在本地修改里是什么状态（行首的小方块）
    let kind = |path: &str| {
        let entries = this
            .status
            .as_ref()
            .map(|status| status.entries.as_slice())
            .unwrap_or_default();
        let entry = entries.iter().find(|entry| entry.path == path)?;
        entry.unstaged.or(entry.staged)
    };
    let items: Vec<AnyElement> = (all.iter().enumerate())
        .map(|(i, note)| {
            let badge = match kind(&note.path) {
                Some(kind) => file_tree::kind_badge(kind.letter(), kind_color(kind, c)),
                None => div().flex_none().size(px(16.)),
            };
            let (id, picked) = (note.id, note.clone());
            let (view, remove_view, popover) = (view.clone(), view.clone(), popover.clone());
            h_flex()
                .id(("notes-item", i))
                .test_support()
                .group("notes-item")
                .items_start()
                .gap(px(8.))
                .px(px(12.))
                .py(px(7.))
                .border_b_1()
                .border_color(border)
                .cursor_pointer()
                .hover(|s| s.bg(c.hover))
                .child(badge.mt(px(1.)))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(
                            div()
                                .font_family(fr_ui::fonts::mono())
                                .text_xs()
                                .text_color(c.muted)
                                .truncate()
                                .child(note.place()),
                        )
                        .child(div().text_sm().child(note.text.clone())),
                )
                .child(
                    icon_button(("notes-item-delete", i), IconName::Trash, "删除", c)
                        .invisible()
                        .group_hover("notes-item", |s| s.visible())
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            let entry = remove_view.read(cx).entry.clone();
                            notes::remove(&entry, &[id], cx);
                        })
                        .test_support(),
                )
                .on_click(move |_, window, cx| {
                    popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                    view.update(cx, |this, cx| this.reveal_note(&picked, window, cx));
                })
                .into_any_element()
        })
        .collect();
    let targets: Vec<AnyElement> = (sessions.iter().enumerate())
        .map(|(i, row)| {
            let on = target.as_ref() == Some(&row.id);
            let kind = match row.agent {
                Some(_) => tr("对话"),
                None => tr("终端"),
            };
            let (id, view) = (row.id.clone(), view.clone());
            h_flex()
                .id(("notes-target", i))
                .test_support()
                .h(px(28.))
                .px(px(6.))
                .gap(px(8.))
                .rounded(px(6.))
                .cursor_pointer()
                .when(on, |d| d.bg(active))
                .when(!on, |d| d.hover(|s| s.bg(c.hover)))
                .child(fr_term::term_look::agent_icon(row, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .child(row.label.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(c.muted)
                        .child(format!("{kind} · {}", fr_term::term_look::ago(row))),
                )
                .on_click(move |_, _, cx| {
                    view.update(cx, |this, cx| {
                        this.changes.note_target = Some(id.clone());
                        cx.notify();
                    });
                })
                .into_any_element()
        })
        .collect();
    let none = targets.is_empty().then(|| {
        div()
            .px(px(6.))
            .py(px(4.))
            .text_sm()
            .text_color(c.muted)
            .child(tr("没有可填入的会话"))
    });
    let message = notes::message(&all);
    let (fill_view, fill_popover) = (view.clone(), popover.clone());
    let copy_popover = popover.clone();
    v_flex()
        .w(px(380.))
        .child(
            h_flex()
                .gap(px(8.))
                .px(px(12.))
                .pb(px(10.))
                .border_b_1()
                .border_color(border)
                .font_weight(FontWeight::SEMIBOLD)
                .child(Icon::new(IconName::MessageSquareText).size(px(15.)))
                .child(tf!("批注 {n}", n = all.len())),
        )
        .child(
            v_flex()
                .id("notes-list")
                .max_h(px(320.))
                .overflow_y_scroll()
                .children(items),
        )
        .child(
            v_flex()
                .px(px(6.))
                .pt(px(8.))
                .gap(px(2.))
                .child(
                    div()
                        .px(px(6.))
                        .text_xs()
                        .text_color(c.muted)
                        .child(tr("发给")),
                )
                .children(targets)
                .children(none),
        )
        .child(
            h_flex()
                .gap(px(8.))
                .px(px(12.))
                .pt(px(10.))
                .child(
                    Button::new("notes-copy")
                        .ghost()
                        .small()
                        .label(tr("复制"))
                        .on_click(move |_, window, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(message.clone()));
                            copy_popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                        }),
                )
                .child(div().flex_1())
                .child(
                    Button::new("notes-fill")
                        .primary()
                        .small()
                        .icon(ui::icon(IconName::SendHorizontal))
                        .label(tr("填入会话"))
                        .disabled(target.is_none())
                        .on_click(move |_, window, cx| {
                            let Some(target) = target.clone() else {
                                return;
                            };
                            fill_popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                            fill_view.update(cx, |this, cx| this.fill_notes(target, cx));
                        }),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use fr_ui::notes::Note;

    use super::{CARD_LINES, Slot, layout, relocate, shown_row, wrap};
    use gpui_kit::SharedString;

    fn note(id: u64, line: u32, end: u32, removed: bool) -> (Note, Vec<SharedString>) {
        let note = Note {
            id,
            path: "a.rs".into(),
            line,
            end,
            removed,
            text: "x".into(),
            anchor: None,
        };
        (note, vec!["x".into()])
    }

    #[test]
    fn 批注插在最后一行下面_写的框跟在后面_改的那条让出位置() {
        // 改动：块标题、第 1 行、删掉的旧第 2 行、新第 2 行、第 3 行
        let keys = [
            None,
            Some((1, false)),
            Some((2, true)),
            Some((2, false)),
            Some((3, false)),
        ];
        let notes = vec![
            note(7, 1, 2, false),
            note(8, 2, 2, true),
            note(9, 30, 30, false),
        ];
        let layout = layout(&keys, notes, Some((3, false, None)), 400.);
        use Slot::*;
        assert_eq!(
            layout.slots,
            [
                Row(0),
                Row(1),
                Row(2),
                Note(0, 0),
                Note(0, 1),
                Row(3),
                Note(1, 0),
                Note(1, 1),
                Row(4),
                Edit(0),
                Edit(1),
                Edit(2),
                Edit(3),
                Edit(4),
                Edit(5),
            ]
        );
        // 找不到那一行的不画；删除的行那条排在删除的行下面
        assert_eq!(
            layout.notes.iter().map(|(n, _)| n.id).collect::<Vec<_>>(),
            [8, 7]
        );
        assert_eq!(layout.at, [0, 1, 2, 5, 8]);
        assert_eq!(shown_row(Some(&layout), 4), 8);
        assert_eq!(shown_row(None, 4), 4);
        assert_eq!(layout.covered, [false, true, true, true, false]);

        // 改第 7 条：框顶替它
        let notes = vec![note(7, 1, 2, false)];
        let layout = super::layout(&keys, notes, Some((2, false, Some(7))), 400.);
        assert!(layout.notes.is_empty());
        assert_eq!(layout.slots[4..6], [Edit(0), Edit(1)]);
    }

    #[test]
    fn 按宽度折行_英文在空格处折_太多的省略() {
        // 字号 10：汉字 10 宽，别的 6.2
        assert_eq!(wrap("一二三四五六", 30., 10.), ["一二三", "四五六"]);
        assert_eq!(wrap("aaa bbbbbb", 50., 10.), ["aaa", "bbbbbb"]);
        assert_eq!(wrap("aaa bbb ccc", 50., 10.), ["aaa bbb", "ccc"]);
        assert_eq!(
            wrap("第一行\n\n  \n第二行", 100., 10.),
            ["第一行", "第二行"]
        );
        let long = "字".repeat(100);
        let lines = wrap(&long, 30., 10.);
        assert_eq!(lines.len(), CARD_LINES);
        assert!(lines.last().unwrap().ends_with('…'));
    }

    #[test]
    fn 前面插了行以后批注按内容找回它那一行() {
        let keys = [None, Some((1, false)), Some((2, false)), Some((3, false))];
        let texts = [
            None,
            Some("let a = 1;".to_string()),
            Some("let port = 8080;".to_string()),
            Some("let b = 2;".to_string()),
        ];
        let (mut note, _) = note(1, 1, 1, false);
        note.anchor = Some("let port = 8080;".into());
        // 写的时候在第 1 行，前面插了一行以后到了第 2 行
        relocate(&mut note, &keys, &texts);
        assert_eq!((note.line, note.end), (2, 2));
        // 对得上的不动
        relocate(&mut note, &keys, &texts);
        assert_eq!((note.line, note.end), (2, 2));
        // 那一行没了：不画
        let (mut gone, _) = note_with(1, 3, "删掉的那行");
        relocate(&mut gone, &keys, &texts);
        assert_eq!(gone.end, u32::MAX);
        // 一样的内容不止一处：认不准，不画
        let dup = [None, Some("x".to_string()), Some("x".to_string()), None];
        let (mut twice, _) = note_with(1, 3, "x");
        relocate(&mut twice, &keys, &dup);
        assert_eq!(twice.end, u32::MAX);
    }

    fn note_with(id: u64, line: u32, anchor: &str) -> (Note, Vec<SharedString>) {
        let (mut note, lines) = note(id, line, line, false);
        note.anchor = Some(anchor.into());
        (note, lines)
    }
}
