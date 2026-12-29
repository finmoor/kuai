//! 大纲：文件页右边的一栏，列出正看着的 Markdown、Word 里的标题（[`fr_core::outline`]），点了跳过去，滚动时
//! 跟着高亮。PDF 的在它自己那一页里（`web/pdf`）。网页的 `Outline.tsx` 同一套规矩。
//!
//! - 内容有三种（[`Face`]）：排好的文字、源文件、嵌着的网页。各自说得出滚到哪了（[`Outline::look`]）、滚得
//!   过去（[`RepoView::jump_outline`]）；换了一面，标题照旧，只是换一种算法。
//! - 排好的文字一段是列表里的一项，标题落在第几项要照它自己的解析器算（[`place`]，在后台，和它排版用的是同
//!   一个）；套在引用、列表里的照字数估在那一项的哪里。
//! - 点了的那一个先高亮着，滚动了再照位置来：末尾的几个到不了顶上，照位置会跳回前面的。
//! - 开没开着记在设置里。放不下的（窗口窄）盖在内容上面，每次从收着开始。

use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fr_core::i18n::tr;
use fr_core::outline::{self, Heading};
use fr_ui::open_with::is_markdown;
use fr_ui::ui;
use fr_webview::{WebView, WebViewEvent};
use gpui_kit::assets::IconName;
use gpui_kit::base::text::editor_host::parse_markdown;
use gpui_kit::component::input::{EditorState, Position, RopeExt as _};
use gpui_kit::component::text::TextViewState;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::RepoView;
use super::files::OpenFile;

/// 一栏多宽（原型 `.ol`）
const WIDTH: Pixels = px(236.);
/// 正文至少留这么宽，不然大纲盖在它上面
const ROOM: Pixels = px(440.);
const ROW: Pixels = px(28.);
/// 标题离顶上这么近就算看到了（网页里的同一个数，见 `fr-webview` 的 `script.rs`）
const REACH: Pixels = px(72.);
/// 点了以后，这么久以内的滚动算是跳过去的
const SETTLE: Duration = Duration::from_millis(400);
/// 源文件里跳过去以后，最多这么多帧把那一行挪到顶上（末尾的到不了）
const ALIGN: u8 = 4;
/// 更大的文字在后台认标题，免得打字卡
const LARGE: usize = 256 * 1024;

/// 正看着的内容是哪一种。
#[derive(Clone)]
pub(super) enum Face {
    /// 排好的文字
    Page(Entity<TextViewState>),
    Source(Entity<EditorState>),
    Web(Entity<WebView>),
}

/// 哪一份内容、第几版：没变的不重认。
pub(super) type Edition = (u64, u64);

/// 标题从哪来。
pub(super) enum Heads {
    /// 从 Markdown 里认
    Text(SharedString),
    /// 转的时候给了
    Given(Vec<Heading>),
}

/// 标题在排好的文字的哪里：第几项，在那一项里往下多少（0～1）。
#[derive(Clone, Copy, Debug, PartialEq)]
struct Spot {
    item: usize,
    part: f32,
}

/// 点了、还高亮着的那一个。
struct Held {
    row: usize,
    until: Instant,
    /// 跳过去以后滚到哪；变了就不管它了
    at: Option<f32>,
}

/// 一个打开的文件的大纲。
#[derive(Default)]
pub(super) struct Outline {
    of: Option<Edition>,
    rows: Rc<[Heading]>,
    /// 最高的一级：它不缩进
    least: u8,
    /// 排好的文字有几项、各标题在哪（[`place`]）
    spots: (usize, Vec<Spot>),
    /// 看到第几个
    at: Option<usize>,
    held: Option<Held>,
    /// 源文件里点了的那一行还要挪到顶上，再试这么多帧
    aligning: Option<u8>,
    scroll: UniformListScrollHandle,
    reading: Option<Task<()>>,
    placing: Option<Task<()>>,
    /// 正听着哪个网页，它说滚到哪了
    web: Option<(EntityId, Subscription)>,
    told: Option<(Option<usize>, f32)>,
}

/// 各标题落在排好的文字的第几项。解析和排版同一个解析器，慢，在后台做。
fn place(text: &str, rows: &[Heading]) -> (usize, Vec<Spot>) {
    let (front, body) = outline::split_front(text);
    let blocks = parse_markdown(body, Arc::default()).unwrap_or_default();
    // 没写位置的（空的 HTML）挨着前一项
    let mut end = 0;
    let spans: Vec<Range<usize>> = (blocks.iter())
        .map(|block| {
            let span = block.span().map_or(end..end, |span| span.start..span.end);
            end = span.end;
            span
        })
        .collect();
    let mut starts = vec![0];
    starts.extend(text.match_indices('\n').map(|(at, _)| at + 1));
    let spots = rows.iter().map(|row| {
        let line = (row.line as usize).saturating_sub(1);
        let at = starts.get(line).copied().unwrap_or(0);
        let at = at.saturating_sub(front.len());
        let item = spans
            .partition_point(|span| span.start <= at)
            .saturating_sub(1);
        let part = spans.get(item).map_or(0., |span| {
            (at.saturating_sub(span.start)) as f32 / span.len().max(1) as f32
        });
        Spot {
            item,
            part: part.clamp(0., 1.),
        }
    });
    (blocks.len(), spots.collect())
}

impl Outline {
    pub(super) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    fn set_rows(&mut self, rows: Vec<Heading>) {
        self.least = rows.iter().map(|row| row.level).min().unwrap_or(1);
        self.rows = rows.into();
        self.spots = Default::default();
        (self.at, self.held) = (None, None);
        self.placing = None;
    }

    /// 滚到哪了（一个数，变了就是滚动过），看到第几个标题。还没排好的是 None。
    fn look(&self, face: &Face, cx: &App) -> Option<(f32, Option<usize>)> {
        match face {
            Face::Web(_) => self.told.map(|(at, top)| (top, at)),
            Face::Page(state) => {
                let list = state.read(cx).list_state();
                let (items, spots) = &self.spots;
                if *items == 0 || list.item_count() != *items {
                    return None;
                }
                let (top, view) = (list.logical_scroll_top(), list.viewport_bounds());
                let reached = |spot: &Spot| {
                    spot.item < top.item_ix
                        || list.bounds_for_item(spot.item).is_some_and(|item| {
                            item.top() + item.size.height * spot.part - view.top() <= REACH
                        })
                };
                let at = spots.iter().take_while(|spot| reached(spot)).count();
                let mark = -list.scroll_px_offset_for_scrollbar().y;
                Some((f32::from(mark), at.checked_sub(1)))
            }
            Face::Source(editor) => {
                let state = editor.read(cx);
                let (seen, view) = (state.visible_row_range()?, state.input_bounds());
                let text = state.text();
                let reached = |row: &Heading| {
                    let line = (row.line as usize).saturating_sub(1);
                    line < seen.start
                        || seen.contains(&line) && {
                            let at = text.line_start_offset(line);
                            let place = state.range_to_bounds(&(at..at));
                            place.is_some_and(|place| place.top() - view.top() <= REACH)
                        }
                };
                let at = self.rows.iter().take_while(|row| reached(row)).count();
                Some((f32::from(state.scroll_offset().y), at.checked_sub(1)))
            }
        }
    }

    /// 源文件里跳过去只滚到看得见，排好了才知道离顶上多远：再挪过去。
    fn align(&mut self, face: &Face, window: &mut Window, cx: &mut App) {
        let Some(tries) = self.aligning else { return };
        let Face::Source(editor) = face else {
            self.aligning = None;
            return;
        };
        let done = editor.update(cx, |state, cx| {
            let at = state.cursor();
            let Some(place) = state.range_to_bounds(&(at..at)) else {
                return false;
            };
            let down = place.top() - state.input_bounds().top();
            if down.abs() < px(1.) {
                return true;
            }
            let now = state.scroll_offset();
            state.set_scroll_offset(point(now.x, now.y - down), cx);
            false
        });
        self.aligning = tries.checked_sub(1).filter(|_| !done);
        window.request_animation_frame();
    }

    /// 照滚到哪更新高亮的那一个，让它在这一栏里看得见。
    fn follow(&mut self, face: &Face, cx: &App) {
        let Some((now, seen)) = self.look(face, cx) else {
            return;
        };
        self.held = self.held.take().and_then(|mut held| {
            if Instant::now() < held.until || held.at.is_none() {
                held.at = Some(now);
            }
            (held.at == Some(now)).then_some(held)
        });
        let at = self.held.as_ref().map_or(seen, |held| Some(held.row));
        if self.at != at {
            self.at = at;
            if let Some(at) = at {
                self.scroll.scroll_to_item(at, ScrollStrategy::Nearest);
            }
        }
    }
}

/// 这个文件正看着的内容，和它的标题是照哪一版认的。没有大纲的是 None。
fn face_of(tab: &OpenFile, cx: &App) -> Option<(Edition, Face)> {
    if let Some(shown) = tab.shown() {
        let of = shown.entity_id().as_u64();
        let shown = shown.read(cx);
        return Some(((of, shown.edition()), shown.face()?));
    }
    let doc = tab.text().filter(|_| is_markdown(&tab.path))?;
    let face = match (tab.previewing(), tab.via_plugin()) {
        (_, true) => return None,
        (true, _) => Face::Page(tab.page.as_ref()?.state.clone()),
        (false, _) => Face::Source(doc.editor.clone()),
    };
    Some(((0, tab.edition), face))
}

fn heads_of(tab: &OpenFile, cx: &App) -> Heads {
    match (tab.shown(), tab.text()) {
        (Some(shown), _) => shown.read(cx).heads(),
        (None, Some(doc)) => Heads::Text(doc.editor.read(cx).value()),
        (None, None) => Heads::Given(Vec::new()),
    }
}

impl RepoView {
    /// 画之前：正看着的文件换了、变了的重认标题，照滚到哪更新高亮的那一个。
    pub(super) fn sync_outline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.files.active_tab() else {
            return;
        };
        let (id, found) = (tab.id, face_of(tab, cx));
        let stale = tab.outline.of != found.as_ref().map(|(of, _)| *of);
        let heads = (stale && found.is_some()).then(|| heads_of(tab, cx));
        let reading = match &heads {
            Some(Heads::Text(text)) if text.len() > LARGE => {
                let text = text.clone();
                let rows = cx.background_spawn(async move { outline::of(&text) });
                Some(cx.spawn(async move |this, cx| {
                    let rows = rows.await;
                    let _ = this.update(cx, |this, cx| {
                        if let Some(tab) = this.files.tab_mut(id) {
                            tab.outline.set_rows(rows);
                            cx.notify();
                        }
                    });
                }))
            }
            _ => None,
        };
        let listen = |web: &Entity<WebView>, window: &mut Window, cx: &mut Context<Self>| {
            cx.subscribe_in(web, window, move |this, _, event, _, cx| {
                if let WebViewEvent::Reached { at, top } = *event
                    && let Some(tab) = this.files.tab_mut(id)
                {
                    tab.outline.told = Some((at, top));
                    cx.notify();
                }
            })
        };
        let mut placing = None;
        {
            let Some(outline) = self.files.tab_mut(id).map(|tab| &mut tab.outline) else {
                return;
            };
            let Some((of, face)) = found else {
                if outline.of.take().is_some() {
                    outline.set_rows(Vec::new());
                }
                return;
            };
            outline.of = Some(of);
            match heads {
                Some(Heads::Text(text)) if reading.is_none() => {
                    outline.set_rows(outline::of(&text));
                }
                Some(Heads::Given(rows)) => outline.set_rows(rows),
                _ => {}
            }
            if reading.is_some() {
                outline.reading = reading;
            }
            if outline.is_empty() {
                return;
            }
            match &face {
                Face::Page(_) if outline.spots.0 == 0 && outline.placing.is_none() => {
                    placing = Some(outline.rows.clone());
                }
                Face::Web(web) => {
                    let ids: Rc<[SharedString]> = (outline.rows.iter())
                        .map(|row| row.id.clone().into())
                        .collect();
                    web.update(cx, |web, cx| web.follow(ids, cx));
                    if outline.web.as_ref().map(|(id, _)| *id) != Some(web.entity_id()) {
                        outline.told = None;
                        outline.web = Some((web.entity_id(), listen(web, window, cx)));
                    }
                }
                _ => {}
            }
            outline.align(&face, window, cx);
            outline.follow(&face, cx);
        }
        // 标题在第几项：排好的文字才要
        if let Some(rows) = placing
            && let Some(Heads::Text(text)) = self.files.active_tab().map(|tab| heads_of(tab, cx))
        {
            let rows: Vec<Heading> = rows.to_vec();
            let spots = cx.background_spawn(async move { place(&text, &rows) });
            let task = cx.spawn(async move |this, cx| {
                let spots = spots.await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(tab) = this.files.tab_mut(id) {
                        tab.outline.spots = spots;
                        cx.notify();
                    }
                });
            });
            if let Some(tab) = self.files.tab_mut(id) {
                tab.outline.placing = Some(task);
            }
        }
    }

    /// 右边放不放得下这一栏。
    fn outline_fits(&self) -> bool {
        let page = self.files.page_width.get();
        page == Pixels::ZERO || page >= WIDTH + ROOM
    }

    /// 大纲开着（有标题才显示）。
    pub(super) fn outline_open(&self, cx: &App) -> bool {
        match self.outline_fits() {
            true => self.app.read(cx).settings.outline,
            false => self.files.outline_over,
        }
    }

    pub(super) fn toggle_outline(&mut self, cx: &mut Context<Self>) {
        let open = !self.outline_open(cx);
        match self.outline_fits() {
            true => (self.app).update(cx, |app, cx| {
                app.update_settings(cx, |settings| settings.outline = open)
            }),
            false => self.files.outline_over = open,
        }
        cx.notify();
    }

    /// 点了第 `at` 个标题：内容滚过去。
    fn jump_outline(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.files.outline_over = false;
        let Some(tab) = self.files.active_tab() else {
            return;
        };
        let (id, found) = (tab.id, face_of(tab, cx));
        let Some((row, (_, face))) = tab.outline.rows.get(at).cloned().zip(found) else {
            return;
        };
        let mut aligning = None;
        match face {
            Face::Web(web) => web.update(cx, |web, _| web.scroll_to(row.id)),
            Face::Page(state) => {
                let (items, spots) = &tab.outline.spots;
                let spot = spots.get(at).copied();
                let items = *items;
                state.update(cx, |state, cx| {
                    let list = state.list_state();
                    let Some(spot) = spot.filter(|_| list.item_count() == items) else {
                        return;
                    };
                    let offset = |offset_in_item| ListOffset {
                        item_ix: spot.item,
                        offset_in_item,
                    };
                    list.scroll_to(offset(px(0.)));
                    let tall = list.bounds_for_item(spot.item).map(|item| item.size.height);
                    if let Some(tall) = tall.filter(|_| spot.part > 0.) {
                        list.scroll_to(offset(tall * spot.part));
                    }
                    cx.notify();
                });
            }
            Face::Source(editor) => {
                let line = row.line.saturating_sub(1);
                editor.update(cx, |state, cx| {
                    state.set_cursor_position(Position::new(line, 0), window, cx);
                    state.focus(window, cx);
                });
                aligning = Some(ALIGN);
            }
        }
        if let Some(tab) = self.files.tab_mut(id) {
            tab.outline.held = Some(Held {
                row: at,
                until: Instant::now() + SETTLE,
                at: None,
            });
            tab.outline.at = Some(at);
            tab.outline.aligning = aligning;
        }
        cx.notify();
    }

    /// 大纲这一栏；没开、没有标题的是 None。
    pub(super) fn render_outline(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let outline = &self.files.active_tab()?.outline;
        if outline.is_empty() || !self.outline_open(cx) {
            return None;
        }
        let theme = cx.theme();
        let (line, muted) = (theme.border, theme.muted_foreground);
        let over = !self.outline_fits();
        let head = h_flex()
            .flex_none()
            .h(px(40.))
            .pl(px(16.))
            .pr(px(8.))
            .child(
                div()
                    .flex_1()
                    .text_size(ui::text_px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(muted)
                    .child(tr("大纲")),
            )
            .child(
                ui::icon_button("outline-close", IconName::X, false, (26., 14.), cx)
                    .test_support()
                    .tooltip(|window, cx| ui::tip(tr("关闭"), window, cx))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_outline(cx))),
            );
        let rows = uniform_list(
            "outline-rows",
            outline.rows.len(),
            cx.processor(|this, range: Range<usize>, _, cx| this.render_outline_rows(range, cx)),
        )
        .track_scroll(&outline.scroll)
        .size_full();
        let pane = v_flex()
            .id("outline")
            .test_support()
            .flex_none()
            .w(WIDTH)
            .h_full()
            .border_l_1()
            .border_color(line)
            .bg(ui::tones(cx).sheet)
            .child(head)
            .child(div().flex_1().min_h_0().px(px(8.)).pb(px(10.)).child(rows))
            .when(over, |pane| {
                pane.absolute()
                    .top_0()
                    .right_0()
                    .shadow_lg()
                    .occlude()
                    .child(fr_ui::floating::mark(px(0.)))
            });
        Some(pane.into_any_element())
    }

    fn render_outline_rows(
        &mut self,
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(outline) = self.files.active_tab().map(|tab| &tab.outline) else {
            return Vec::new();
        };
        let theme = cx.theme();
        let (fg, muted, hover, select, act) = (
            theme.foreground,
            theme.muted_foreground,
            theme.list_hover,
            theme.list_active,
            theme.link,
        );
        let rows = range.filter_map(|at| Some((at, outline.rows.get(at)?)));
        rows.map(|(at, row)| {
            let (on, deep) = (
                outline.at == Some(at),
                row.level.saturating_sub(outline.least),
            );
            h_flex()
                .id(("outline-row", at))
                .test_support()
                .aria_label(row.text.clone())
                .aria_selected(on)
                .h(ROW)
                .w_full()
                .pl(px(8. + f32::from(deep) * 14.))
                .pr(px(8.))
                .rounded(px(7.))
                .cursor_pointer()
                .text_size(ui::text_px(13.))
                .text_color(if on { act } else { muted })
                .when(on, |row| row.bg(select).font_weight(FontWeight::MEDIUM))
                .when(!on, |row| row.hover(|s| s.bg(hover).text_color(fg)))
                .child(ui::clipped("outline-text", row.text.clone()).flex_1())
                .on_click(cx.listener(move |this, _, window, cx| this.jump_outline(at, window, cx)))
                .into_any_element()
        })
        .collect()
    }
}

#[cfg(test)]
mod tests {
    // 不整个引进来：界面库里也有一个叫 test 的属性宏，会顶掉标准的 #[test]
    use super::{outline, place};

    fn placed(text: &str) -> (usize, Vec<(usize, f32)>) {
        let rows = outline::of(text);
        let (items, spots) = place(text, &rows);
        let spots = spots.iter().map(|spot| (spot.item, spot.part)).collect();
        (items, spots)
    }

    #[test]
    fn 标题落在排好的第几项() {
        let text = "开头\n\n# 一\n\n- a\n- b\n\n## 二\n文字\n\n```\n# 不是\n```\n\n三\n===\n";
        assert_eq!(placed(text), (7, vec![(1, 0.), (3, 0.), (6, 0.)]));
        // 前面的 front matter 不排
        let front = format!("---\ntitle: x\n---\n{text}");
        assert_eq!(placed(&front), placed(text));
    }

    #[test]
    fn 套在引用里的照字数估() {
        let (items, spots) = placed("> 前面的一段话\n>\n> # 里面的\n\n# 外面的\n");
        assert_eq!(
            (items, spots.len(), spots[0].0, spots[1]),
            (2, 2, 0, (1, 0.))
        );
        assert!(spots[0].1 > 0.3 && spots[0].1 < 0.9, "{spots:?}");
    }

    #[test]
    fn 写成网页的标题也落得准() {
        let (_, spots) = placed("<h1 align=\"center\">名字</h1>\n\n说明\n\n## 用法\n");
        assert_eq!(spots.iter().map(|spot| spot.0).collect::<Vec<_>>(), [0, 2]);
    }
}
