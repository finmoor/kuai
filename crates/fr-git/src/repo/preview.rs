//! 主机上有插件能转的文件：问 `fs.preview`，照结果画。原型
//! `docs/design/native-chat/design-demos/file-preview.html`。
//!
//! 不能直接显示的（Word、Excel、PowerPoint……）打开时就问。它还是「不在这里显示的文件」
//! （[`super::files::OpaqueDoc`]），只是多了一份能看的（[`Shown`]）：用默认程序打开、下载、改完传回去和
//! 卡片上的是同一套。转不了的照旧画卡片，写明原因。
//!
//! 能当文字打开的（`.csv`、`.ipynb`）有两面，切到预览那一面才转（[`Side`]、[`RepoView::turn_side`]）。转的是
//! 主机上存着的那份：存了、文件变了、换了插件都重转，转的时候留着旧的。
//!
//! - Markdown 和 Markdown 预览同一套排版；表格见 [`super::sheet_grid`]，工作表在底部切换；纯文字放进
//!   只读的编辑器；网页用网页视图显示（不跑脚本、不联网），这台电脑显示不了网页的只排版。
//! - Ctrl+F 打开查找条（同「在改动中搜索」）：表格找的是显示着的那一张，网页用它自己的。

use std::ops::Range;
use std::sync::Arc;

use fr_channel::Channel;
use fr_core::diff_find::{MAX_HITS, count_text, occurrences};
use fr_core::i18n::tr;
use fr_core::preview::{Format, Preview, Refusal};
use fr_ui::ui;
use fr_webview::WebView;
use gpui_kit::assets::IconName;
use gpui_kit::base::actions::{
    SelectDown, SelectNextColumn, SelectPageDown, SelectPageUp, SelectPrevColumn, SelectUp,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Editor, EditorState, Escape, Input, InputEvent, InputState};
use gpui_kit::component::table::{DataTable, TableEvent, TableState};
use gpui_kit::component::text::{RangeHighlight, RenderedText, TextView, TextViewState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, Size, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::RepoView;
use super::files::{OpenFile, open_editor_search};
use super::sheet_grid::{Grid, ROW, copy_cell, pick, step};

/// 问来的结果。
pub(super) type Asked = Result<Preview, Refusal>;

/// 一个文件转出来能看的样子。
pub(super) struct Shown {
    preview: Arc<Preview>,
    view: View,
    find: Find,
    _subscriptions: Vec<Subscription>,
}

/// 能当文字打开的文件，插件转出来的那一面。
#[derive(Default)]
pub(super) struct Side {
    pub(super) shown: Option<Shown>,
    /// 照哪一版、由谁转的：没变的不重转
    of: Option<Version>,
    /// 转不了的原因
    pub(super) why: Option<SharedString>,
    /// 正在转
    task: Option<Task<()>>,
}

/// 文件的修改时间、大小，谁转的。
type Version = (u64, u64, String);

fn version(tab: &OpenFile) -> Version {
    (tab.stat.mtime, tab.stat.size, tab.by.key.clone())
}

enum View {
    /// Markdown；显示不了网页时，网页也这样排
    Doc(Entity<TextViewState>),
    Web(Entity<WebView>),
    Text(Entity<EditorState>),
    Sheets {
        table: Entity<TableState<Grid>>,
        at: usize,
        scroll: ScrollHandle,
    },
}

/// 查找条。
struct Find {
    input: Entity<InputState>,
    open: bool,
    /// 区分大小写
    case: bool,
    hits: Hits,
    pos: Option<usize>,
    /// 找的是哪一次排出来的字：重新排过（文件变了）再找一遍
    searched: Option<RenderedText>,
}

enum Hits {
    /// 表格：行、列
    Cells(Vec<(usize, usize)>),
    /// 排好的文字里的字节范围
    Ranges(Vec<Range<usize>>),
}

impl Hits {
    fn len(&self) -> usize {
        match self {
            Hits::Cells(cells) => cells.len(),
            Hits::Ranges(ranges) => ranges.len(),
        }
    }
}

/// 主机上有插件能转就去转。没有是 None。
pub(super) async fn ask(channel: &Channel, repo: &str, path: &str) -> Option<Asked> {
    if !channel.previewable(path).await {
        return None;
    }
    let asked = channel.fs_preview(repo, path, false).await;
    match asked {
        Ok(preview) => Some(Ok(preview)),
        Err(err) => match Refusal::of(&err) {
            Refusal::None => None,
            why => {
                log::info!("预览 {path} 没成：{err:#}");
                Some(Err(why))
            }
        },
    }
}

impl Shown {
    pub(super) fn note(&self) -> String {
        let mut parts = Vec::new();
        if let View::Sheets { at, .. } = &self.view
            && let Some(sheet) = self.preview.sheets.get(*at)
        {
            parts.push(sheet.note());
        }
        parts.push(self.preview.note());
        parts.retain(|part| !part.is_empty());
        parts.join(" · ")
    }
}

/// 按了往 `(行, 列)` 走的键：组件库的表格要先点过一格才认方向键，也走不到列名那一行，这些在这里做。
fn arrows<A: Action>(
    area: Stateful<Div>,
    table: &Entity<TableState<Grid>>,
    by: (isize, isize),
) -> Stateful<Div> {
    let table = table.clone();
    area.capture_action(move |_: &A, _, cx| {
        table.update(cx, |table, cx| {
            if step(table, by, cx) {
                cx.stop_propagation();
            }
        })
    })
}

impl RepoView {
    /// 切到了插件预览那一面的：请插件转。文件没变、还是那个插件的不重转；没切过去的不转。
    pub(super) fn turn_side(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(channel), repo) = (self.channel.clone(), self.entry.path.clone()) else {
            return;
        };
        let Some(tab) = self.files.tab_mut(id).filter(|tab| tab.via_plugin()) else {
            return;
        };
        let now = version(tab);
        let same = tab.side.shown.is_some() && tab.side.of.as_ref() == Some(&now);
        if same || tab.side.task.is_some() {
            return;
        }
        let asked = channel.fs_preview(&repo, &tab.path, false);
        tab.side.why = None;
        tab.side.task = Some(cx.spawn_in(window, async move |this, cx| {
            let asked = asked.await.map_err(|err| {
                log::info!("预览没成：{err:#}");
                Refusal::of(&err)
            });
            this.update_in(cx, |this, window, cx| {
                this.side_turned(id, now, asked, window, cx)
            })
            .ok();
        }));
        cx.notify();
    }

    fn side_turned(
        &mut self,
        id: u64,
        of: Version,
        asked: Asked,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.files.tab_mut(id) else {
            return;
        };
        tab.side.task = None;
        let old = tab.side.shown.take();
        tab.side.of = Some(of.clone());
        match asked {
            Ok(preview) => {
                let first = old.is_none();
                let shown = self.preview_shown(id, preview, old, window, cx);
                if let Some(tab) = self.files.tab_mut(id) {
                    tab.side.shown = Some(shown);
                }
                if first && self.may_focus(id, window, cx) {
                    self.focus_files(window, cx);
                }
            }
            Err(why) => {
                tab.side.why = Some(match why {
                    Refusal::None => tr("无法预览此文件").into(),
                    Refusal::Why(why) | Refusal::Failed(why) => why.into(),
                })
            }
        }
        cx.notify();
        // 转的时候文件又变了、换了插件
        if self.files.tab_mut(id).is_some_and(|tab| version(tab) != of) {
            self.turn_side(id, window, cx);
        }
    }

    /// 转好了的画成能看的。`old`：重新载入前的那份，显示着哪张工作表、查找的字照旧。
    pub(super) fn preview_shown(
        &mut self,
        id: u64,
        preview: Preview,
        old: Option<Shown>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Shown {
        let preview = Arc::new(preview);
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("查找…")));
        let mut find = Find {
            input: input.clone(),
            open: false,
            case: false,
            hits: Hits::Ranges(Vec::new()),
            pos: None,
            searched: None,
        };
        let mut was = 0;
        if let Some(old) = &old {
            let typed = old.find.input.read(cx).value();
            input.update(cx, |input, cx| input.set_value(typed, window, cx));
            (find.open, find.case) = (old.find.open, old.find.case);
            if let View::Sheets { at, .. } = &old.view {
                was = *at;
            }
        }
        let mut subscriptions =
            vec![
                cx.subscribe_in(&input, window, move |this, _, event: &InputEvent, _, cx| {
                    match event {
                        InputEvent::Change => this.search_preview(id, true, cx),
                        InputEvent::PressEnter { .. } => this.step_preview_find(id, 1, cx),
                        _ => {}
                    }
                }),
            ];
        let view = match preview.format {
            Format::Html if fr_webview::available(cx) => {
                let html = preview.text.clone();
                // 重新转了一遍的换内容就行，停在原来看到的地方
                let old = old.and_then(|old| match old.view {
                    View::Web(web) => Some(web),
                    _ => None,
                });
                View::Web(match old {
                    Some(web) => {
                        web.update(cx, |web, cx| web.set_html(html, cx));
                        web
                    }
                    None => cx.new(|cx| WebView::html(html, window, cx)),
                })
            }
            Format::Markdown | Format::Html => {
                let html = preview.format == Format::Html;
                let state = cx.new(|cx| match html {
                    true => TextViewState::html(&preview.text, cx),
                    false => TextViewState::markdown(&preview.text, cx),
                });
                // 图片同 Markdown 预览：仓库里的经仓库通道读
                self.files.md_images.clear();
                self.start_md_images(cx);
                // 字在后台排：排好了、重新排过，查找跟着重来
                subscriptions
                    .push(cx.observe(&state, move |this, _, cx| this.preview_text_changed(id, cx)));
                View::Doc(state)
            }
            Format::Text => {
                let editor = cx.new(|cx| {
                    EditorState::new(window, cx)
                        .language("text")
                        .line_number(true)
                        .searchable(true)
                        .soft_wrap(true)
                });
                let text = preview.text.clone();
                editor.update(cx, |state, cx| state.set_value(text, window, cx));
                View::Text(editor)
            }
            Format::Sheets => {
                let at = if was < preview.sheets.len() { was } else { 0 };
                let table = self.sheet_table(&preview, at, window, cx);
                subscriptions.push(cx.subscribe(&table, |_, table, event, cx| {
                    // 行号那一列、表尾那一行不算格子：选到就挪到旁边的格子上
                    if let TableEvent::SelectCell(row, col) = *event {
                        table.update(cx, |table, _| table.delegate_mut().leave_names());
                        let last = table.read(cx).delegate().last_row();
                        let to = (row.min(last), col.max(1));
                        if to != (row, col) {
                            table.update(cx, |table, cx| table.set_selected_cell(to.0, to.1, cx));
                        }
                    }
                }));
                View::Sheets {
                    table,
                    at,
                    scroll: ScrollHandle::new(),
                }
            }
        };
        Shown {
            preview,
            view,
            find,
            _subscriptions: subscriptions,
        }
    }

    fn sheet_table(
        &self,
        preview: &Arc<Preview>,
        at: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TableState<Grid>> {
        let mut grid = Grid::new(preview.clone(), at);
        grid.measure(window, cx);
        cx.new(|cx| {
            TableState::new(grid, window, cx)
                .cell_selectable(true)
                .row_header(false)
                .row_selectable(false)
                .col_selectable(false)
                .col_movable(false)
                .sortable(false)
                .loop_selection(false)
        })
    }

    fn shown_mut(&mut self, id: u64) -> Option<&mut Shown> {
        self.files.tab_mut(id)?.shown_mut()
    }

    /// 焦点放到内容上：表格的方向键、Ctrl+C 要它。
    pub(super) fn focus_preview(&self, tab: &OpenFile, window: &mut Window, cx: &mut App) {
        match tab.shown().map(|shown| &shown.view) {
            Some(View::Sheets { table, .. }) => table.focus_handle(cx).focus(window, cx),
            Some(View::Text(editor)) => editor.focus_handle(cx).focus(window, cx),
            Some(View::Doc(state)) => {
                let focus = state.read(cx).focus_handle().clone();
                focus.focus(window, cx)
            }
            Some(View::Web(web)) => web.focus_handle(cx).focus(window, cx),
            None => {}
        }
    }

    /// 换一张工作表：从头看起，焦点给表格，查找照新的这张重来。
    fn pick_sheet(&mut self, id: u64, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = self.shown_mut(id) else {
            return;
        };
        let View::Sheets { table, at, .. } = &mut shown.view else {
            return;
        };
        *at = to;
        let mut grid = Grid::new(shown.preview.clone(), to);
        grid.measure(window, cx);
        table.update(cx, |table, cx| {
            *table.delegate_mut() = grid;
            table.clear_selection(cx);
            table.refresh(cx);
            table.scroll_to_row(0, cx);
            table.scroll_to_col(1, cx);
        });
        // 接着能用方向键、Ctrl+F
        let table = table.clone();
        table.focus_handle(cx).focus(window, cx);
        self.search_preview(id, false, cx);
        cx.notify();
    }

    // ---------- 查找 ----------

    /// Ctrl+F：显示着的是预览时打开它的查找条。不是预览的返回假。
    pub(super) fn find_in_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.files.active_tab().map(|tab| tab.id) else {
            return false;
        };
        let Some(shown) = self.shown_mut(id) else {
            return false;
        };
        if let View::Text(editor) = &shown.view {
            open_editor_search(&editor.clone(), window, cx);
            return true;
        }
        if let View::Web(web) = &shown.view {
            web.read(cx).find();
            return true;
        }
        shown.find.open = true;
        let input = shown.find.input.clone();
        input.update(cx, |input, cx| input.focus(window, cx));
        input
            .focus_handle(cx)
            .dispatch_action(&gpui_kit::component::input::SelectAll, window, cx);
        self.search_preview(id, false, cx);
        true
    }

    fn close_preview_find(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = self.shown_mut(id) else {
            return;
        };
        shown.find.open = false;
        self.search_preview(id, false, cx);
        if let Some(at) = self.files.tab_index(id) {
            self.focus_preview(&self.files.tabs[at], window, cx);
        }
    }

    /// 照输入框里的字找一遍，标出来。`jump`：字变了，停到第一处。
    fn search_preview(&mut self, id: u64, jump: bool, cx: &mut Context<Self>) {
        let Some(shown) = self.shown_mut(id) else {
            return;
        };
        let (open, case) = (shown.find.open, shown.find.case);
        let needle = match open {
            true => shown.find.input.read(cx).value(),
            false => SharedString::default(),
        };
        let hits = match &shown.view {
            View::Sheets { at, .. } => {
                let sheet = shown.preview.sheets.get(*at);
                Hits::Cells(
                    sheet
                        .map(|sheet| sheet.find(&needle, case))
                        .unwrap_or_default(),
                )
            }
            View::Doc(state) => {
                let text = state.read(cx).rendered_text();
                let ranges = occurrences(text.as_str(), &needle, case, MAX_HITS);
                shown.find.searched = Some(text);
                Hits::Ranges(ranges)
            }
            View::Text(_) | View::Web(_) => return,
        };
        let count = hits.len();
        shown.find.hits = hits;
        shown.find.pos = match (count, shown.find.pos) {
            (0, _) => None,
            (_, Some(pos)) if !jump => Some(pos.min(count - 1)),
            _ if jump => Some(0),
            _ => None,
        };
        self.mark_preview(id, jump, cx);
        cx.notify();
    }

    fn step_preview_find(&mut self, id: u64, step: isize, cx: &mut Context<Self>) {
        let Some(shown) = self.shown_mut(id) else {
            return;
        };
        let count = shown.find.hits.len() as isize;
        if count == 0 {
            return;
        }
        shown.find.pos = Some(match shown.find.pos {
            Some(pos) => (pos as isize + step).rem_euclid(count) as usize,
            None if step < 0 => (count - 1) as usize,
            None => 0,
        });
        self.mark_preview(id, true, cx);
        cx.notify();
    }

    /// 标出匹配的地方；`reveal`：停着的那一处滚到看得见。
    fn mark_preview(&mut self, id: u64, reveal: bool, cx: &mut Context<Self>) {
        let warning = cx.theme().warning;
        let Some(shown) = self.shown_mut(id) else {
            return;
        };
        let pos = shown.find.pos;
        match (&shown.view, &shown.find.hits) {
            (View::Sheets { table, .. }, Hits::Cells(cells)) => {
                let current = pos.and_then(|pos| cells.get(pos)).copied();
                table.update(cx, |table, cx| {
                    table.delegate_mut().set_hits(cells, current);
                    if let Some(at) = current.filter(|_| reveal) {
                        pick(table, at, cx);
                    }
                    cx.notify();
                });
            }
            (View::Doc(state), Hits::Ranges(ranges)) => {
                let current = pos.and_then(|pos| ranges.get(pos)).cloned();
                state.update(cx, |state, cx| {
                    if ranges.is_empty() {
                        return state.clear_range_highlights(cx);
                    }
                    let marks = ranges.iter().map(|range| {
                        let strong = current.as_ref() == Some(range);
                        let strength = if strong { 0.45 } else { 0.2 };
                        RangeHighlight::new(range.clone(), warning.opacity(strength))
                    });
                    if let Err(err) = state.set_range_highlights(marks, cx) {
                        log::warn!("预览里标不出匹配的字：{err:?}");
                    }
                    if let Some(range) = current.clone().filter(|_| reveal) {
                        let _ = state.reveal_range(range, cx);
                    }
                });
            }
            _ => {}
        }
    }

    /// 排好的字变了（头一次排好、重新排过）：查找条开着的重新找。
    fn preview_text_changed(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(shown) = self.shown_mut(id) else {
            return;
        };
        let View::Doc(state) = &shown.view else {
            return;
        };
        if shown.find.open && shown.find.searched.as_ref() != Some(&state.read(cx).rendered_text())
        {
            self.search_preview(id, false, cx);
        }
    }

    // ---------- 画 ----------

    pub(super) fn render_preview(
        &self,
        tab: &OpenFile,
        shown: &Shown,
        corners: Corners<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = tab.id;
        let body = match &shown.view {
            View::Doc(state) => self.render_doc(tab, state, cx),
            View::Web(web) => {
                web.update(cx, |web, _| web.set_corners(corners));
                web.clone().into_any_element()
            }
            View::Text(editor) => Editor::new(editor)
                .bordered(false)
                .readonly(true)
                .size_full()
                .into_any_element(),
            View::Sheets { table, .. } => {
                // 界面缩放、字体换了：列宽跟着变
                table.update(cx, |table, cx| {
                    if table.delegate_mut().measure(window, cx) {
                        table.refresh(cx);
                    }
                });
                let copied = table.clone();
                let area = div().id("sheet-area").size_full();
                let area = arrows::<SelectUp>(area, table, (-1, 0));
                let area = arrows::<SelectDown>(area, table, (1, 0));
                let area = arrows::<SelectPrevColumn>(area, table, (0, -1));
                let area = arrows::<SelectNextColumn>(area, table, (0, 1));
                let area = arrows::<SelectPageUp>(area, table, (-1, 0));
                let area = arrows::<SelectPageDown>(area, table, (1, 0));
                area.on_key_down(move |event: &KeyDownEvent, _, cx| {
                    let key = &event.keystroke;
                    if key.key == "c" && key.modifiers.secondary(cx) && !key.modifiers.shift {
                        copied.update(cx, copy_cell);
                        cx.stop_propagation();
                    }
                })
                .child(
                    DataTable::new(table)
                        .with_size(Size::Size(px(ROW)))
                        .header_row_height(px(ROW * table.read(cx).delegate().head_lines()))
                        .bordered(false)
                        .accessibility_label(tab.name().to_string()),
                )
                .into_any_element()
            }
        };
        v_flex()
            .size_full()
            .children(self.render_preview_find(id, shown, cx))
            .child(div().flex_1().min_h_0().child(body))
            .children(self.render_sheet_tabs(id, shown, cx))
            .into_any_element()
    }

    fn render_doc(
        &self,
        tab: &OpenFile,
        state: &Entity<TextViewState>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let dir = super::files::split(&tab.path).0.to_string();
        TextView::new(state)
            .selectable(true)
            .scrollable(true)
            .size_full()
            .px(px(36.))
            .py(px(20.))
            .on_link_click(self.md_link_handler(dir.clone(), cx))
            .image_source(self.md_image_source(dir))
            .into_any_element()
    }

    /// 工作表的标签（原型 `.sheets`）：放不下时横着滚。
    fn render_sheet_tabs(
        &self,
        id: u64,
        shown: &Shown,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let View::Sheets { at, scroll, .. } = &shown.view else {
            return None;
        };
        // 单张没有名字的表（CSV）不画
        if let [one] = shown.preview.sheets.as_slice()
            && one.name.is_empty()
        {
            return None;
        }
        let theme = cx.theme();
        let (border, side, bg, fg, muted, accent) = (
            theme.border,
            theme.sidebar,
            theme.background,
            theme.foreground,
            theme.muted_foreground,
            theme.primary,
        );
        let tabs = (shown.preview.sheets.iter().enumerate()).map(|(ix, sheet)| {
            let on = ix == *at;
            h_flex()
                .id(("sheet-tab", ix))
                .test_support()
                .test_support()
                .flex_none()
                .h_full()
                .max_w(px(240.))
                .px(px(14.))
                .border_t_2()
                .border_color(if on { accent } else { transparent_black() })
                .text_color(if on { fg } else { muted })
                .when(on, |tab| tab.bg(bg))
                .when(!on, |tab| {
                    tab.cursor_pointer().hover(|s| s.text_color(fg)).on_click(
                        cx.listener(move |this, _, window, cx| this.pick_sheet(id, ix, window, cx)),
                    )
                })
                .child(ui::clipped("sheet-name", sheet.name.clone()))
        });
        Some(
            h_flex()
                .id("sheet-tabs")
                .flex_none()
                .h(px(32.))
                .pl(px(8.))
                .border_t_1()
                .border_color(border)
                .bg(side)
                .text_size(ui::text_px(13.))
                .overflow_x_scroll()
                .track_scroll(scroll)
                .children(tabs)
                .into_any_element(),
        )
    }

    /// 查找条，同「在改动中搜索」。
    fn render_preview_find(
        &self,
        id: u64,
        shown: &Shown,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let find = &shown.find;
        if !find.open {
            return None;
        }
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let typed = !find.input.read(cx).value().is_empty();
        let count = count_text(find.hits.len(), find.pos, typed);
        let any = find.hits.len() > 0;
        let scope = match &shown.view {
            View::Sheets { .. } if shown.preview.sheets.len() > 1 => tr("仅查找此工作表"),
            _ => "",
        };
        Some(
            h_flex()
                .h(px(34.))
                .flex_none()
                .pl(px(10.))
                .pr(px(8.))
                .gap(px(4.))
                .border_b_1()
                .border_color(border)
                // Esc 关掉，Shift+Enter 上一处：在输入框收到之前先拦下来
                .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    let key = &event.keystroke;
                    match key.key.as_str() {
                        "escape" => this.close_preview_find(id, window, cx),
                        "enter" if key.modifiers.shift => this.step_preview_find(id, -1, cx),
                        _ => return,
                    }
                    cx.stop_propagation();
                }))
                .on_action(cx.listener(move |this, _: &Escape, window, cx| {
                    this.close_preview_find(id, window, cx)
                }))
                .child(
                    div().w(px(260.)).flex_shrink(1.).min_w(px(120.)).child(
                        Input::new(&find.input)
                            .small()
                            .cleanable(true)
                            .aria_label(tr("查找"))
                            .prefix(ui::icon(IconName::Search).text_color(muted)),
                    ),
                )
                .child(
                    div()
                        .flex_none()
                        .min_w(px(52.))
                        .px(px(6.))
                        .text_xs()
                        .text_color(muted)
                        .child(count),
                )
                .child(
                    Button::new("preview-find-prev")
                        .xsmall()
                        .ghost()
                        .icon(ui::icon(IconName::ChevronUp))
                        .tooltip(tr("上一处（Shift+Enter）"))
                        .disabled(!any)
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.step_preview_find(id, -1, cx)),
                        ),
                )
                .child(
                    Button::new("preview-find-next")
                        .xsmall()
                        .ghost()
                        .icon(ui::icon(IconName::ChevronDown))
                        .tooltip(tr("下一处（Enter）"))
                        .disabled(!any)
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.step_preview_find(id, 1, cx)),
                        ),
                )
                .child(
                    Button::new("preview-find-case")
                        .xsmall()
                        .ghost()
                        .icon(ui::icon(IconName::CaseSensitive))
                        .selected(find.case)
                        .tooltip(tr("区分大小写"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(shown) = this.shown_mut(id) {
                                shown.find.case = !shown.find.case;
                            }
                            this.search_preview(id, true, cx);
                        })),
                )
                .child(
                    ui::clipped("preview-find-scope", scope)
                        .flex_1()
                        .px(px(6.))
                        .text_xs()
                        .text_color(muted)
                        .text_right(),
                )
                .child(
                    Button::new("preview-find-close")
                        .xsmall()
                        .ghost()
                        .icon(ui::icon(IconName::X))
                        .tooltip(tr("关闭（Esc）"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.close_preview_find(id, window, cx)
                        })),
                )
                .into_any_element(),
        )
    }
}
