//! 主机上有插件能转的文件：问 `fs.preview`，照结果画。原型
//! `docs/design/native-chat/design-demos/file-preview.html`。
//!
//! 不能直接显示的（Word、Excel、PowerPoint……）打开时就问。它还是「不在这里显示的文件」
//! （[`super::files::OpaqueDoc`]），只是多了一份能看的（[`Shown`]，看改动时只有一版的也用它）：用默认程序
//! 打开、下载、改完传回去和卡片上的是同一套。转不了的照旧画卡片，写明原因。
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
use fr_core::diff_find::{MAX_HITS, occurrences};
use fr_core::i18n::tr;
use fr_core::preview::{Format, Preview, Refusal};
use fr_ui::find_bar::{FindAct, FindLook, find_bar, stepped};
use fr_ui::ui;
use fr_webview::WebView;
use gpui_kit::base::actions::{
    SelectDown, SelectNextColumn, SelectPageDown, SelectPageUp, SelectPrevColumn, SelectUp,
};
use gpui_kit::component::input::{Editor, EditorState, InputEvent, InputState, SelectAll};
use gpui_kit::component::table::{DataTable, TableEvent, TableState};
use gpui_kit::component::text::{RangeHighlight, RenderedText, TextView, TextViewState};
use gpui_kit::component::{FocusableExt as _, Sizable as _, Size, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::RepoView;
use super::files::{OpenFile, open_editor_search};
use super::markdown::DocRefs;
use super::sheet_grid::{Grid, ROW, SheetTab, copy_cell, pick, sheet_tabs, step};

/// 问来的结果。
pub(super) type Asked = Result<Preview, Refusal>;

/// 一个文件转出来能看的样子。
pub(super) struct Shown {
    /// 文件名
    name: SharedString,
    preview: Arc<Preview>,
    refs: DocRefs,
    view: View,
    find: Find,
    /// 网页视图是单独一层，圆角自己裁
    corners: Corners<Pixels>,
    /// `view` 换了跟着换
    _watched: Option<Subscription>,
    _typed: Subscription,
}

/// 能当文字打开的文件，插件转出来的那一面。
#[derive(Default)]
pub(super) struct Side {
    pub(super) shown: Option<Entity<Shown>>,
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
                log::info!("Could not preview {path}: {err:#}");
                Some(Err(why))
            }
        },
    }
}

impl Shown {
    pub(super) fn new(
        name: SharedString,
        preview: Preview,
        refs: DocRefs,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("查找…")));
        let typed = cx.subscribe(&input, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Change => this.search(true, cx),
            InputEvent::PressEnter { shift: false, .. } => this.step_find(1, cx),
            _ => {}
        });
        let preview = Arc::new(preview);
        let (view, watched) = Self::view_of(&preview, None, window, cx);
        Self {
            name,
            preview,
            refs,
            view,
            find: Find {
                input,
                open: false,
                case: false,
                hits: Hits::Ranges(Vec::new()),
                pos: None,
                searched: None,
            },
            corners: Corners::default(),
            _watched: watched,
            _typed: typed,
        }
    }

    /// 重新转了一遍：显示着哪张工作表、查找的字照旧。
    pub(super) fn set_preview(
        &mut self,
        preview: Preview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.preview = Arc::new(preview);
        let (view, watched) = Self::view_of(&self.preview, Some(&self.view), window, cx);
        (self.view, self._watched) = (view, watched);
        self.find.searched = None;
        self.search(false, cx);
        cx.notify();
    }

    pub(super) fn set_corners(&mut self, corners: Corners<Pixels>) {
        self.corners = corners;
    }

    /// 几行、几页，哪些没给全。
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

    /// 转好了的画成能看的。`old`：重新转之前的那份。
    fn view_of(
        preview: &Arc<Preview>,
        old: Option<&View>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (View, Option<Subscription>) {
        match preview.format {
            Format::Html if fr_webview::available(cx) => {
                let html = preview.text.clone();
                // 重新转了一遍的换内容就行，停在原来看到的地方
                let web = match old {
                    Some(View::Web(web)) => {
                        web.update(cx, |web, cx| web.set_html(html, cx));
                        web.clone()
                    }
                    _ => cx.new(|cx| WebView::html(html, window, cx)),
                };
                (View::Web(web), None)
            }
            Format::Markdown | Format::Html => {
                let html = preview.format == Format::Html;
                let state = cx.new(|cx| match html {
                    true => TextViewState::html(&preview.text, cx),
                    false => TextViewState::markdown(&preview.text, cx),
                });
                // 字在后台排：排好了、重新排过，查找跟着重来
                let watched = cx.observe(&state, |this, _, cx| this.text_changed(cx));
                (View::Doc(state), Some(watched))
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
                (View::Text(editor), None)
            }
            Format::Sheets => {
                let was = match old {
                    Some(View::Sheets { at, .. }) => *at,
                    _ => 0,
                };
                let at = if was < preview.sheets.len() { was } else { 0 };
                let mut grid = Grid::new(preview.clone(), at);
                grid.measure(window, cx);
                let table = cx.new(|cx| {
                    TableState::new(grid, window, cx)
                        .cell_selectable(true)
                        .row_header(false)
                        .row_selectable(false)
                        .col_selectable(false)
                        .col_movable(false)
                        .sortable(false)
                        .loop_selection(false)
                });
                let watched = cx.subscribe(&table, |_, table, event, cx| {
                    // 行号那一列、表尾那一行不算格子：选到就挪到旁边的格子上
                    if let TableEvent::SelectCell(row, col) = *event {
                        table.update(cx, |table, _| table.delegate_mut().leave_names());
                        let last = table.read(cx).delegate().last_row();
                        let to = (row.min(last), col.max(1));
                        if to != (row, col) {
                            table.update(cx, |table, cx| table.set_selected_cell(to.0, to.1, cx));
                        }
                    }
                });
                let view = View::Sheets {
                    table,
                    at,
                    scroll: ScrollHandle::new(),
                };
                (view, Some(watched))
            }
        }
    }

    /// 换一张工作表：从头看起，焦点给表格，查找照新的这张重来。
    fn pick_sheet(&mut self, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        let View::Sheets { table, at, .. } = &mut self.view else {
            return;
        };
        *at = to;
        let mut grid = Grid::new(self.preview.clone(), to);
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
        self.search(false, cx);
        cx.notify();
    }

    // ---------- 查找 ----------

    /// 有没有自己的查找条（工具栏上放不放按钮）。
    pub(super) fn searchable(&self) -> bool {
        matches!(self.view, View::Doc(_) | View::Sheets { .. })
    }

    /// Ctrl+F：打开查找条；纯文字用编辑器的，网页用它自己的。
    pub(super) fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.view {
            View::Text(editor) => return open_editor_search(&editor.clone(), window, cx),
            View::Web(web) => {
                web.read(cx).find();
                return;
            }
            View::Doc(_) | View::Sheets { .. } => {}
        }
        self.find.open = true;
        let input = self.find.input.clone();
        input.update(cx, |input, cx| input.focus(window, cx));
        input
            .focus_handle(cx)
            .dispatch_action(&SelectAll, window, cx);
        self.search(false, cx);
        cx.notify();
    }

    fn find_act(&mut self, act: FindAct, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            FindAct::Step(by) => self.step_find(by, cx),
            FindAct::Case => {
                self.find.case = !self.find.case;
                self.search(true, cx);
            }
            FindAct::Close => {
                self.find.open = false;
                self.search(false, cx);
                self.focus_handle(cx).focus(window, cx);
            }
        }
    }

    /// 照输入框里的字找一遍，标出来。`jump`：字变了，停到第一处。
    fn search(&mut self, jump: bool, cx: &mut Context<Self>) {
        let needle = match self.find.open {
            true => self.find.input.read(cx).value(),
            false => SharedString::default(),
        };
        let case = self.find.case;
        let hits = match &self.view {
            View::Sheets { at, .. } => {
                let sheet = self.preview.sheets.get(*at);
                Hits::Cells(
                    sheet
                        .map(|sheet| sheet.find(&needle, case))
                        .unwrap_or_default(),
                )
            }
            View::Doc(state) => {
                let text = state.read(cx).rendered_text();
                let ranges = occurrences(text.as_str(), &needle, case, MAX_HITS);
                self.find.searched = Some(text);
                Hits::Ranges(ranges)
            }
            View::Text(_) | View::Web(_) => return,
        };
        let count = hits.len();
        self.find.hits = hits;
        self.find.pos = match (count, self.find.pos) {
            (0, _) => None,
            (_, Some(pos)) if !jump => Some(pos.min(count - 1)),
            _ if jump => Some(0),
            _ => None,
        };
        self.mark(jump, cx);
        cx.notify();
    }

    fn step_find(&mut self, by: isize, cx: &mut Context<Self>) {
        let count = self.find.hits.len();
        if count == 0 {
            return;
        }
        self.find.pos = stepped(self.find.pos, count, by);
        self.mark(true, cx);
        cx.notify();
    }

    /// 标出匹配的地方；`reveal`：停着的那一处滚到看得见。
    fn mark(&mut self, reveal: bool, cx: &mut Context<Self>) {
        let (weak, strong) = (ui::found(false, cx), ui::found(true, cx));
        let pos = self.find.pos;
        match (&self.view, &self.find.hits) {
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
                        let now = current.as_ref() == Some(range);
                        RangeHighlight::new(range.clone(), if now { strong } else { weak })
                    });
                    if let Err(err) = state.set_range_highlights(marks, cx) {
                        log::warn!("Could not highlight preview matches: {err:?}");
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
    fn text_changed(&mut self, cx: &mut Context<Self>) {
        let View::Doc(state) = &self.view else {
            return;
        };
        if self.find.open && self.find.searched.as_ref() != Some(&state.read(cx).rendered_text()) {
            self.search(false, cx);
        }
    }

    // ---------- 画 ----------

    fn render_find(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.find.open {
            return None;
        }
        let find = &self.find;
        let look = FindLook {
            scope: match &self.view {
                View::Sheets { .. } if self.preview.sheets.len() > 1 => tr("仅查找此工作表"),
                _ => "",
            },
            ..FindLook::new(
                "preview-find",
                &find.input,
                find.hits.len(),
                find.pos,
                find.case,
                cx,
            )
        };
        Some(find_bar(look, Self::find_act, cx))
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let View::Sheets { at, scroll, .. } = &self.view else {
            return None;
        };
        let tabs = self.preview.sheets.iter().map(|sheet| SheetTab {
            name: sheet.name.clone().into(),
            tip: sheet.name.clone().into(),
            chip: None,
        });
        sheet_tabs(tabs.collect(), *at, scroll, Self::pick_sheet, cx)
    }
}

impl Focusable for Shown {
    /// 焦点放到内容上：表格的方向键、Ctrl+C 要它。
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.view {
            View::Sheets { table, .. } => table.focus_handle(cx),
            View::Text(editor) => editor.focus_handle(cx),
            View::Doc(state) => state.read(cx).focus_handle().clone(),
            View::Web(web) => web.focus_handle(cx),
        }
    }
}

impl Render for Shown {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.view {
            View::Doc(state) => {
                let (link, image) = (self.refs.link.clone(), self.refs.image.clone());
                TextView::new(state)
                    .selectable(true)
                    .scrollable(true)
                    .size_full()
                    .px(px(36.))
                    .py(px(20.))
                    .on_link_click(move |url, event, window, cx| link(url, event, window, cx))
                    .image_source(move |uri| image(uri))
                    .into_any_element()
            }
            View::Web(web) => {
                let corners = self.corners;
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
                        // 键盘在哪由选中的那一格表示
                        .focus_ring(false)
                        .accessibility_label(self.name.clone()),
                )
                .into_any_element()
            }
        };
        v_flex()
            .size_full()
            .children(self.render_find(cx))
            .child(div().flex_1().min_h_0().child(body))
            .children(self.render_tabs(cx))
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
                log::info!("Preview failed: {err:#}");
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

    /// 转好了的画成能看的。`old`：重新载入前的那份，换内容就行。
    pub(super) fn preview_shown(
        &mut self,
        id: u64,
        preview: Preview,
        old: Option<Entity<Shown>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Shown> {
        if let Some(old) = old {
            self.files.md_images.clear();
            old.update(cx, |shown, cx| shown.set_preview(preview, window, cx));
            return old;
        }
        let path = (self.files.tab_mut(id)).map_or_else(String::new, |tab| tab.path.clone());
        let (dir, name) = super::files::split(&path);
        let refs = self.doc_refs(dir.to_string(), cx);
        cx.new(|cx| Shown::new(name.to_string().into(), preview, refs, window, cx))
    }

    /// Ctrl+F：显示着的是预览时打开它的查找条。不是预览的返回假。
    pub(super) fn find_in_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(shown) = self.files.active_tab().and_then(OpenFile::shown).cloned() else {
            return false;
        };
        shown.update(cx, |shown, cx| shown.find(window, cx));
        true
    }
}
