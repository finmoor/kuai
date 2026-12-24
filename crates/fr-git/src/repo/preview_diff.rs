//! 看改动时，主机上的插件能预览的文件比两版的预览（`fs.preview.diff`）：表格比格子，别的比转出来的文字。原型
//! `docs/design/native-chat/design-demos/merge-requests.html` 第 ⑥ 屏。比较在主机上做，这里只画。
//!
//! 本来就是文字的有两面，和普通的改动来回切（[`PreviewDiff::on`]），记着各种后缀上次看的哪一面；二进制的只有
//! 预览这一面。本地修改、比较、提交详情三处各有一个，普通的改动、标题栏由那三处画：看普通的改动时这里只画
//! 切换的那一条，比文字的把上一处、搜索、并排放到标题栏上（[`PreviewDiff::tools`]），比表格的有自己的工具栏。
//!
//! 表格见 [`super::diff_grid`]，只有一版的照看文件的画法画（[`Shown`]）。

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, LazyLock, Mutex};

use fr_channel::Channel;
use fr_core::diff_find::MAX_HITS;
use fr_core::i18n::tr;
use fr_core::offers::{self, OpenedBy};
use fr_core::preview::{Format, one_line};
use fr_core::preview_diff::{AROUND, Ask, Band, Change, Compared, SheetDiff, State};
use fr_core::protocol::ApiError;
use fr_core::tf;
use fr_ui::app_state::AppState;
use fr_ui::find_bar::{FindAct, FindLook, find_bar, stepped};
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::base::actions::{
    Cancel, SelectDown, SelectFirst, SelectLast, SelectNextColumn, SelectPageDown, SelectPageUp,
    SelectPrevColumn, SelectUp,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::{Diff, DiffFile, DiffMode, DiffState};
use gpui_kit::component::input::{InputEvent, InputState, SelectAll};
use gpui_kit::component::table::{DataTable, TableState};
use gpui_kit::component::{
    ActiveTheme as _, FocusableExt as _, Selectable as _, Sizable as _, Size, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::RepoView;
use super::diff_grid::{DiffGrid, Found, Half, Line, Spot};
use super::diff_search::{Hit, Where, decorations, hit_position, patch_hits};
use super::diff_tools;
use super::image_diff;
use super::markdown::DocRefs;
use super::preview::Shown;
use super::sheet_grid::{ROW, SheetTab, sheet_tabs};

/// 哪些后缀转出来是表格：切换的两个字照它写。转过一次就知道，没转过的先照常见的。
static GRIDS: LazyLock<Mutex<HashMap<String, bool>>> = LazyLock::new(|| {
    Mutex::new(
        [("csv", true), ("tsv", true)]
            .map(|(k, v)| (k.into(), v))
            .into(),
    )
});

fn is_grid(extension: &str) -> bool {
    let grids = GRIDS.lock().unwrap_or_else(|err| err.into_inner());
    grids.get(extension).copied().unwrap_or(false)
}

/// 两面各叫什么：预览的，文字的。
pub(super) fn names(by: &OpenedBy) -> [&'static str; 2] {
    match is_grid(&by.extension) {
        true => [tr("表格"), tr("文字")],
        false => [tr("预览"), tr("源文件")],
    }
}

/// 先看哪一面：上次切到的；没切过的，Markdown 看源文件，别的看预览。
fn preview_first(by: &OpenedBy, app: &AppState) -> bool {
    let markdown = matches!(by.extension.as_str(), "md" | "markdown" | "mdx");
    let saved = app.settings.diff_sides.get(&by.extension).copied();
    saved.unwrap_or(!markdown)
}

/// 点了直接看预览的对比，不滚到补丁里（提交详情的文件列表用）。
pub(super) fn opens_preview(by: &OpenedBy, binary: bool, app: &AppState) -> bool {
    binary || preview_first(by, app)
}

/// `host` 上的插件能预览的：先认新的路径，再认旧的。图片有自己的对比，不算。
pub(super) fn previewed(host: &str, path: &str, old: Option<&str>) -> Option<OpenedBy> {
    let paths = [Some(path), old].into_iter().flatten();
    let found = paths
        .map(|path| offers::opened_by(host, path))
        .find(|by| by.kind == "preview");
    found.filter(|_| !image_diff::is_image(path))
}

/// 去重、去空，用「 · 」连起来。
fn joined<const N: usize>(parts: [&str; N]) -> String {
    let mut out: Vec<&str> = Vec::new();
    for part in parts {
        if !part.is_empty() && !out.contains(&part) {
            out.push(part);
        }
    }
    out.join(" · ")
}

/// 一张表比出来的，画之前先数好。
struct Made {
    summary: String,
    count: u32,
    /// 上一处、下一处改动停哪几格；整行的停在头一格
    spots: Vec<Spot>,
    bands: Vec<Band>,
}

impl Made {
    fn of(sheet: &SheetDiff) -> Self {
        let spots = sheet.spots().into_iter();
        Self {
            summary: sheet.summary(),
            count: sheet.count(),
            spots: spots.map(|(row, col)| (row, col.unwrap_or(0))).collect(),
            bands: sheet.bands(AROUND),
        }
    }
}

/// 比出来的文字：照普通的改动画。
struct Text {
    patch: SharedString,
    diff: Entity<DiffState>,
    added: usize,
    removed: usize,
}

/// 比出来的，画的样子。
enum Body {
    /// 没有差别：是不是表格
    Same(bool),
    Sheets(Vec<Made>),
    /// 只有一版能看；`None` 是还没画过（要窗口才建得了）
    Only(Option<Entity<Shown>>),
    Text(Text),
    /// 两版都转不了、没读到的原因
    Trouble(SharedString),
}

/// 滚到哪：换了一张表、并排和合并互换的，这一帧还不知道有多宽，下一帧再滚一次。
#[derive(Clone, Copy)]
struct Jump {
    /// `None` 是从头看起
    to: Option<Spot>,
    again: bool,
}

/// 往哪走一格。
#[derive(Clone, Copy)]
enum Go {
    By(isize, isize),
    Page(isize),
    Home,
    End,
}

#[derive(Default)]
struct Find {
    input: Option<Entity<InputState>>,
    typed: Option<Subscription>,
    open: bool,
    case: bool,
    pos: Option<usize>,
    /// 表格里找到的格子，照先后
    cells: Vec<Spot>,
    /// 文字里找到的
    hits: Vec<Hit>,
    task: Option<Task<()>>,
}

pub(super) struct PreviewDiff {
    app: Entity<AppState>,
    channel: Channel,
    repo: WeakEntity<RepoView>,
    refs: DocRefs,
    at: Where,
    ask: Ask,
    by: OpenedBy,
    /// 不管上次看的哪一面，先看预览
    chosen: Option<bool>,
    /// 普通的改动读来了没有，是不是二进制的：没读来、二进制的没有切换
    file: Option<bool>,
    /// 并排放得下
    fits: bool,
    /// 比出来的
    compared: Option<Arc<Compared>>,
    body: Option<Body>,
    /// 内容变了，切过来时重新比
    stale: bool,
    task: Option<Task<()>>,

    /// 显示着哪一张表，照名字记：重新比了还是它。没选过的先看头一张有改动的
    sheet: Option<String>,
    tables: Option<[Entity<TableState<DiffGrid>>; 2]>,
    /// 表格是照哪一份、第几张、怎么摆建的
    built: Option<(usize, usize, bool)>,
    lines: Rc<Vec<Line>>,
    /// 点开了哪几段：第几张表、从第几行起
    unfolded: HashSet<(String, usize)>,
    picked: Option<Spot>,
    jump: Option<Jump>,
    tabs: ScrollHandle,

    find: Find,
    focus: FocusHandle,
    seen: diff_tools::Drawn,
}

impl PreviewDiff {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        app: Entity<AppState>,
        channel: Channel,
        repo: WeakEntity<RepoView>,
        refs: DocRefs,
        at: Where,
        ask: Ask,
        by: OpenedBy,
        as_preview: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            app,
            channel,
            repo,
            refs,
            at,
            ask,
            by,
            chosen: as_preview.then_some(true),
            file: None,
            fits: true,
            compared: None,
            body: None,
            stale: true,
            task: None,
            sheet: None,
            tables: None,
            built: None,
            lines: Rc::default(),
            unfolded: HashSet::new(),
            picked: None,
            jump: None,
            tabs: ScrollHandle::new(),
            find: Find::default(),
            focus: cx.focus_handle(),
            seen: Rc::default(),
        };
        view.compare(cx);
        view
    }

    /// 焦点在不在这一块里照它认（查找条、表格都在里面）。
    pub(super) fn outer_focus(&self) -> FocusHandle {
        self.focus.clone()
    }

    pub(super) fn path(&self) -> &str {
        &self.ask.path
    }

    /// 转它的插件换了（装了、停了、换了打开方式）：由新的重新转。
    pub(super) fn turned_by(&mut self, by: OpenedBy, cx: &mut Context<Self>) {
        if self.by.key != by.key {
            self.by = by;
            self.retry(cx);
        }
    }

    /// 看的是预览的对比（不是普通的改动）。
    pub(super) fn on(&self, cx: &App) -> bool {
        let first = || preview_first(&self.by, self.app.read(cx));
        self.file == Some(true) || self.chosen.unwrap_or_else(first)
    }

    /// 两面都能看：有切换。
    fn both(&self) -> bool {
        self.file == Some(false)
    }

    /// 画之前告诉它：普通的改动读来了没有、是不是二进制的，并排放不放得下。
    pub(super) fn place(&mut self, file: Option<bool>, fits: bool, cx: &mut Context<Self>) {
        self.fits = fits;
        if self.file != file {
            self.file = file;
            self.compare(cx);
        }
    }

    /// 内容可能换了：重新比，比好之前旧的先留着，不闪。
    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        self.stale = true;
        self.compare(cx);
    }

    /// 主机重新连上，换了连接：没读到的、正读着的重读，插件画的照新的再画。
    pub(super) fn set_channel(&mut self, channel: Channel, cx: &mut Context<Self>) {
        self.channel = channel;
        if let Some(Body::Only(shown)) = &mut self.body {
            *shown = None;
        }
        if self.task.is_some() || matches!(self.body, Some(Body::Trouble(_))) {
            self.reload(cx);
        }
        cx.notify();
    }

    /// 比的是文字：增加、删除了几行。
    pub(super) fn counts(&self) -> Option<(usize, usize)> {
        match &self.body {
            Some(Body::Text(text)) => Some((text.added, text.removed)),
            _ => None,
        }
    }

    fn compare(&mut self, cx: &mut Context<Self>) {
        if !self.stale || !self.on(cx) {
            return;
        }
        self.stale = false;
        let asked = self.channel.fs_preview_diff(&self.ask);
        self.task = Some(cx.spawn(async move |this, cx| {
            let asked = asked.await;
            // 补丁要解析、改动要数一遍，大的要好一会儿：放到后台
            let made = match asked {
                Ok(compared) => Ok(cx
                    .background_spawn(async move {
                        let sheets = compared.sheets.iter().map(Made::of).collect::<Vec<_>>();
                        let text = (!compared.patch.is_empty()).then(|| parse(&compared));
                        (Arc::new(compared), sheets, text)
                    })
                    .await),
                Err(err) => Err(ApiError::from_anyhow(&err).message),
            };
            this.update(cx, |this, cx| {
                this.task = None;
                match made {
                    Ok((compared, sheets, text)) => this.show(compared, sheets, text, cx),
                    Err(err) => {
                        this.compared = None;
                        let text = tf!("读取改动失败：{err}", err);
                        this.body = Some(Body::Trouble(text.into()));
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// 比好了，换上。
    fn show(
        &mut self,
        compared: Arc<Compared>,
        sheets: Vec<Made>,
        text: Option<(String, Result<Vec<DiffFile>, SharedString>)>,
        cx: &mut Context<Self>,
    ) {
        let (old, new) = (&compared.old, &compared.new);
        let format = match new.state {
            State::Shown => new.format,
            _ => old.format,
        };
        if old.state == State::Shown || new.state == State::Shown {
            let mut grids = GRIDS.lock().unwrap_or_else(|err| err.into_inner());
            grids.insert(self.by.extension.clone(), format == Format::Sheets);
        }
        let was = self.body.take();
        self.body = Some(if compared.same {
            Body::Same(format == Format::Sheets)
        } else if !sheets.is_empty() {
            Body::Sheets(sheets)
        } else if compared.only.is_some() {
            // 画过的留着，画的时候换内容
            Body::Only(match was {
                Some(Body::Only(shown)) => shown,
                _ => None,
            })
        } else {
            match text {
                Some((patch, Ok(files))) => {
                    let added = files.iter().map(|file| file.additions()).sum();
                    let removed = files.iter().map(|file| file.deletions()).sum();
                    let diff = match was {
                        Some(Body::Text(text)) => {
                            text.diff.update(cx, |state, cx| state.set_files(files, cx));
                            text.diff
                        }
                        _ => cx.new(|cx| DiffState::new(files, cx)),
                    };
                    Body::Text(Text {
                        patch: patch.into(),
                        diff,
                        added,
                        removed,
                    })
                }
                Some((_, Err(why))) => Body::Trouble(why),
                None => {
                    let reason = joined([&old.why, &new.why]);
                    Body::Trouble(tf!("无法预览此文件：{reason}", reason).into())
                }
            }
        });
        self.compared = Some(compared);
        self.built = None;
        self.search(false, cx);
    }

    /// 换一面看，记下来。
    fn turn(&mut self, on: bool, cx: &mut Context<Self>) {
        self.chosen = Some(on);
        let extension = self.by.extension.clone();
        self.app.update(cx, |app, cx| {
            app.update_settings(cx, |settings| {
                settings.diff_sides.insert(extension, on);
            })
        });
        // 切走再切回来的重新比：普通的改动这会儿可能变了
        self.stale |= on;
        self.compare(cx);
        let at = self.at;
        let repo = self.repo.clone();
        cx.defer(move |cx| {
            repo.update(cx, |repo, cx| repo.preview_turned(at, cx)).ok();
        });
        cx.notify();
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        (self.compared, self.body) = (None, None);
        self.reload(cx);
    }

    // ---------- 表格 ----------

    fn sheets(&self) -> &[SheetDiff] {
        self.compared.as_deref().map_or(&[], |one| &one.sheets)
    }

    fn made(&self) -> &[Made] {
        match &self.body {
            Some(Body::Sheets(made)) => made,
            _ => &[],
        }
    }

    /// 显示着第几张表。
    fn sheet_at(&self) -> usize {
        let sheets = self.sheets();
        let named = (self.sheet.as_ref())
            .and_then(|name| sheets.iter().position(|sheet| sheet.name == *name));
        let touched = || {
            let mut both = sheets.iter().zip(self.made());
            both.position(|(sheet, made)| {
                made.count > 0 || !sheet.was.is_empty() || sheet.is_whole()
            })
        };
        named.or_else(touched).unwrap_or(0)
    }

    fn now(&self) -> Option<(&SheetDiff, &Made)> {
        let at = self.sheet_at();
        Some((self.sheets().get(at)?, self.made().get(at)?))
    }

    fn wants_split(&self, cx: &App) -> bool {
        self.app.read(cx).settings.diff_split
    }

    fn only_changes(&self, cx: &App) -> bool {
        self.app.read(cx).settings.diff_only
    }

    /// 选中的一格；重新比了以后没有了的不算。
    fn spot(&self) -> Option<Spot> {
        let (sheet, _) = self.now()?;
        (self.picked).filter(|(row, col)| *row < sheet.rows.len() && *col < sheet.cols.len())
    }

    /// 数据里的一行画在第几行。
    fn line_of(&self, row: usize) -> usize {
        let after = self.lines.partition_point(|line| line.first() <= row);
        after.saturating_sub(1)
    }

    /// 选中一格，滚到看得见。
    pub(super) fn pick(&mut self, spot: Option<Spot>, cx: &mut Context<Self>) {
        self.picked = spot;
        if let Some(spot) = spot {
            self.reveal(spot, ScrollStrategy::Nearest, cx);
        }
        cx.notify();
    }

    fn reveal(&self, (row, col): Spot, strategy: ScrollStrategy, cx: &mut Context<Self>) {
        let Some([table, _]) = &self.tables else {
            return;
        };
        let line = self.line_of(row);
        // 并排的两张共用一份滚动，滚一张就行
        table.update(cx, |table, cx| {
            let (head, numbers) = (table.delegate().head(), table.delegate().numbers());
            if line >= head {
                (table.vertical_scroll_handle).scroll_to_item(line - head, strategy);
            }
            table.scroll_to_col(numbers + col, cx);
        });
    }

    /// 跳到一格：在折起来的一段里的先展开；没给的从头看起。
    fn reach(&mut self, to: Option<Spot>, cx: &mut Context<Self>) {
        if let Some((row, _)) = to
            && let Some((sheet, made)) = self.now()
            && let Some(band) =
                (made.bands.iter()).find(|band| band.fold && (band.from..band.to).contains(&row))
        {
            let key = (sheet.name.clone(), band.from);
            self.unfolded.insert(key);
        }
        self.picked = to;
        self.jump = Some(Jump { to, again: true });
        cx.notify();
    }

    /// 点开折起来的一段。
    pub(super) fn unfold(&mut self, from: usize, cx: &mut Context<Self>) {
        if let Some((sheet, _)) = self.now() {
            self.unfolded.insert((sheet.name.clone(), from));
            cx.notify();
        }
    }

    fn pick_sheet(&mut self, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sheet) = self.sheets().get(to) else {
            return;
        };
        self.sheet = Some(sheet.name.clone());
        self.reach(None, cx);
        self.search(false, cx);
        self.focus_handle(cx).focus(window, cx);
    }

    /// 一张表停几处：整张新增、删除的算一处，不选哪一格。
    fn stops(&self, at: usize) -> Vec<Option<Spot>> {
        match (self.sheets().get(at), self.made().get(at)) {
            (Some(sheet), _) if sheet.is_whole() => vec![None],
            (_, Some(made)) => made.spots.iter().copied().map(Some).collect(),
            _ => Vec::new(),
        }
    }

    /// 上一处、下一处改动：走完这一张接着下一张有改动的，转圈。
    fn go(&mut self, by: isize, cx: &mut Context<Self>) {
        let (at, here) = (self.sheet_at(), self.stops(self.sheet_at()));
        let whole = self.sheets().get(at).is_some_and(SheetDiff::is_whole);
        let count = here.len() as isize;
        let next = match self.spot() {
            _ if whole => by,
            None if by > 0 => 0,
            None => count - 1,
            Some(spot) => match here.binary_search(&Some(spot)) {
                Ok(now) => now as isize + by,
                Err(after) if by > 0 => after as isize,
                Err(after) => after as isize - 1,
            },
        };
        if (0..count).contains(&next) {
            return self.reach(here[next as usize], cx);
        }
        let sheets = self.sheets().len() as isize;
        for step in 1..=sheets {
            let to = (at as isize + by * step).rem_euclid(sheets) as usize;
            let there = self.stops(to);
            let stop = match by > 0 {
                true => there.first(),
                false => there.last(),
            };
            let Some(stop) = stop.copied() else {
                continue;
            };
            self.sheet = Some(self.sheets()[to].name.clone());
            self.reach(stop, cx);
            if to != at {
                self.search(false, cx);
            }
            return;
        }
    }

    /// 按键走一格：没选中的先选头一格。
    fn walk(&mut self, go: Go, cx: &mut Context<Self>) {
        let cols = self.now().map_or(0, |(sheet, _)| sheet.cols.len());
        if self.lines.is_empty() || cols == 0 {
            return;
        }
        let Some((row, col)) = self.spot() else {
            return self.pick(Some((self.lines[0].first(), 0)), cx);
        };
        let page = self.tables.as_ref().map_or(1., |[table, _]| {
            let handle = &table.read(cx).vertical_scroll_handle;
            let height = handle.0.borrow().base_handle.bounds().size.height;
            f32::from(height) / ROW - 1.
        });
        let (line, last) = (self.line_of(row), self.lines.len() - 1);
        let (line, col) = match go {
            Go::By(down, right) => (
                line.saturating_add_signed(down),
                col.saturating_add_signed(right),
            ),
            Go::Page(by) => {
                let page = (page as isize).max(1);
                (line.saturating_add_signed(by * page), col)
            }
            Go::Home => (line, 0),
            Go::End => (line, cols - 1),
        };
        let row = self.lines[line.min(last)].first();
        self.pick(Some((row, col.min(cols - 1))), cx);
    }

    /// 换好了表、怎么摆、折叠，画之前把两张表换成最新的。
    fn sync(&mut self, split: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(compared) = self.compared.clone() else {
            return;
        };
        let at = self.sheet_at();
        let view = cx.entity().downgrade();
        let grid = |half: Half| DiffGrid::new(view.clone(), half, compared.clone(), at);
        let halves = match split {
            true => [Half::Old, Half::New],
            false => [Half::Both, Half::New],
        };
        let tables = match self.tables.clone() {
            Some(tables) => tables,
            None => {
                let tables = halves.map(|half| {
                    let grid = grid(half);
                    cx.new(|cx| {
                        TableState::new(grid, window, cx)
                            .cell_selectable(false)
                            .row_selectable(false)
                            .col_selectable(false)
                            .col_movable(false)
                            .sortable(false)
                    })
                });
                // 两张一起滚
                let (down, across) = {
                    let left = tables[0].read(cx);
                    let down = left.vertical_scroll_handle.clone();
                    (down, left.horizontal_scroll_handle.clone())
                };
                tables[1].update(cx, |right, _| {
                    right.vertical_scroll_handle = down;
                    right.horizontal_scroll_handle = across;
                });
                self.tables = Some(tables.clone());
                tables
            }
        };
        let now = (Arc::as_ptr(&compared) as usize, at, split);
        let fresh = self.built != Some(now);
        if fresh {
            for (table, half) in tables.iter().zip(halves) {
                table.update(cx, |table, _| *table.delegate_mut() = grid(half));
            }
            // 换成并排、换回来，选中的那格还在眼前
            let turned = matches!(self.built, Some((data, sheet, was)) if (data, sheet) == (now.0, now.1) && was != split);
            if turned && let Some(spot) = self.spot() {
                self.jump = Some(Jump {
                    to: Some(spot),
                    again: true,
                });
            }
            self.built = Some(now);
        }
        self.lay_lines(cx);
        let found = Rc::new(Found {
            hits: self.find.cells.iter().copied().collect(),
            now: self
                .find
                .pos
                .and_then(|pos| self.find.cells.get(pos))
                .copied(),
        });
        for table in &tables {
            let focused = table.focus_handle(cx).is_focused(window);
            let (lines, picked, found) = (self.lines.clone(), self.spot(), found.clone());
            table.update(cx, |table, cx| {
                let grid = table.delegate_mut();
                (grid.lines, grid.picked, grid.found) = (lines, picked, found);
                grid.focused = focused;
                if grid.measure(window, cx) || fresh {
                    table.refresh(cx);
                }
            });
        }
        if let Some(jump) = self.jump.take() {
            match jump.to {
                Some(spot) => self.reveal(spot, ScrollStrategy::Center, cx),
                None => tables[0].update(cx, |table, cx| {
                    table.scroll_to_row(0, cx);
                    table.scroll_to_col(table.delegate().numbers(), cx);
                }),
            }
            if jump.again {
                self.jump = Some(Jump {
                    again: false,
                    ..jump
                });
                window.request_animation_frame();
            }
        }
    }

    /// 画哪几行：仅看改动时没有改动的段折成一行。
    fn lay_lines(&mut self, cx: &App) {
        let only = self.only_changes(cx);
        let Some((sheet, made)) = self.now() else {
            return;
        };
        let lines: Vec<Line> = match only && !sheet.is_whole() {
            false => (0..sheet.rows.len()).map(Line::Row).collect(),
            true => (made.bands.iter())
                .flat_map(|band| {
                    let key = (sheet.name.clone(), band.from);
                    match band.fold && !self.unfolded.contains(&key) {
                        true => vec![Line::Fold(band.from, band.to)],
                        false => (band.from..band.to).map(Line::Row).collect(),
                    }
                })
                .collect(),
        };
        if *self.lines != lines {
            self.lines = Rc::new(lines);
        }
    }

    /// 全部，还是仅改动。
    fn choose_only(&mut self, only: bool, cx: &mut Context<Self>) {
        self.app.update(cx, |app, cx| {
            app.update_settings(cx, |settings| settings.diff_only = only)
        });
        if let Some(spot) = self.spot() {
            self.jump = Some(Jump {
                to: Some(spot),
                again: true,
            });
        }
        cx.notify();
    }

    fn copy(&self, half: usize, cx: &mut Context<Self>) {
        let (Some(spot), Some(tables)) = (self.spot(), &self.tables) else {
            return;
        };
        if matches!(self.lines.get(self.line_of(spot.0)), Some(Line::Fold(..))) {
            return;
        }
        let text = tables[half].read(cx).delegate().text(spot).to_string();
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    // ---------- 查找 ----------

    /// Ctrl+F：打开查找条，不能找的不管。
    pub(super) fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.body {
            Some(Body::Only(Some(shown))) => {
                return shown.clone().update(cx, |shown, cx| shown.find(window, cx));
            }
            Some(Body::Sheets(_) | Body::Text(_)) => {}
            _ => return,
        }
        self.find.open = true;
        let input = match &self.find.input {
            Some(input) => input.clone(),
            None => {
                let placeholder = tr("在改动中搜索…");
                let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
                let typed = cx.subscribe(&input, |this, _, event: &InputEvent, cx| match event {
                    InputEvent::Change => this.search(true, cx),
                    InputEvent::PressEnter { shift: false, .. } => this.step_find(1, cx),
                    _ => {}
                });
                self.find.typed = Some(typed);
                self.find.input = Some(input.clone());
                input
            }
        };
        let focus = input.focus_handle(cx);
        focus.focus(window, cx);
        focus.dispatch_action(&SelectAll, window, cx);
        self.search(false, cx);
        cx.notify();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find.open = false;
        self.search(false, cx);
        self.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn toggle_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.find.open {
            true => self.close_find(window, cx),
            false => self.find(window, cx),
        }
    }

    fn find_act(&mut self, act: FindAct, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            FindAct::Step(by) => self.step_find(by, cx),
            FindAct::Case => {
                self.find.case = !self.find.case;
                self.search(true, cx);
            }
            FindAct::Close => self.close_find(window, cx),
        }
    }

    /// 照输入框里的字重新找一遍。`jump`：字变了，停到第一处。
    fn search(&mut self, jump: bool, cx: &mut Context<Self>) {
        self.find.task = None;
        let needle = match (&self.find.input, self.find.open) {
            (Some(input), true) => input.read(cx).value().to_string(),
            _ => String::new(),
        };
        let case = self.find.case;
        if let Some(Body::Text(text)) = &self.body
            && !needle.is_empty()
        {
            // 每敲一个字解析一遍补丁，大的要好一会儿
            let patch = text.patch.clone();
            self.find.task = Some(cx.spawn(async move |this, cx| {
                let find = async move { patch_hits(&patch, &needle, case).0 };
                let hits = cx.background_spawn(find).await;
                this.update(cx, |this, cx| {
                    this.find.hits = hits;
                    this.found(this.find.hits.len(), jump, cx);
                })
                .ok();
            }));
            return;
        }
        self.find.hits.clear();
        self.find.cells = match self.now() {
            Some((sheet, _)) if !needle.is_empty() => cells_with(sheet, &needle, case),
            _ => Vec::new(),
        };
        self.found(self.find.cells.len(), jump, cx);
    }

    /// 找好了：停在哪一处跟着调。
    fn found(&mut self, count: usize, jump: bool, cx: &mut Context<Self>) {
        self.find.pos = match (count, self.find.pos) {
            (0, _) => None,
            _ if jump => Some(0),
            (_, pos) => pos.map(|pos| pos.min(count - 1)),
        };
        if jump {
            self.reveal_hit(cx);
        }
        cx.notify();
    }

    fn hit_count(&self) -> usize {
        match &self.body {
            Some(Body::Text(_)) => self.find.hits.len(),
            _ => self.find.cells.len(),
        }
    }

    fn step_find(&mut self, by: isize, cx: &mut Context<Self>) {
        self.find.pos = stepped(self.find.pos, self.hit_count(), by);
        self.reveal_hit(cx);
        cx.notify();
    }

    fn reveal_hit(&mut self, cx: &mut Context<Self>) {
        let Some(pos) = self.find.pos else {
            return;
        };
        if let Some(Body::Text(text)) = &self.body {
            let state = text.diff.clone();
            let file = state
                .read(cx)
                .files()
                .first()
                .map(|file| file.path().clone());
            let hit = self.find.hits.get(pos);
            if let Some(at) = hit.and_then(|hit| hit_position(hit, file.as_ref())) {
                state.update(cx, |state, cx| state.scroll_to_line(at, cx));
            }
        } else if let Some(spot) = self.find.cells.get(pos).copied() {
            self.reach(Some(spot), cx);
        }
    }

    // ---------- 画 ----------

    /// 比的是文字的，放到标题栏上：上一处、下一处改动（本地修改那里没有），搜索，并排。
    pub(super) fn tools(view: &Entity<Self>, cx: &App) -> Vec<AnyElement> {
        let this = view.read(cx);
        let Some(Body::Text(text)) = this.body.as_ref().filter(|_| this.on(cx)) else {
            return Vec::new();
        };
        let step = |id: &'static str, icon: IconName, tip: &'static str, next: bool| {
            let state = text.diff.clone();
            Button::new(id)
                .xsmall()
                .ghost()
                .icon(ui::icon(icon))
                .tooltip(tip)
                .on_click(move |_, _, cx| {
                    state.update(cx, |state, cx| match next {
                        true => state.next_change(cx),
                        false => state.previous_change(cx),
                    })
                })
                .into_any_element()
        };
        let mut tools = Vec::new();
        if this.at != Where::Changes {
            tools.push(step(
                "preview-text-prev",
                IconName::ArrowUp,
                tr("上一处改动"),
                false,
            ));
            tools.push(step(
                "preview-text-next",
                IconName::ArrowDown,
                tr("下一处改动"),
                true,
            ));
        }
        let (find, split) = (view.clone(), view.clone());
        tools.push(
            Button::new("preview-text-find")
                .xsmall()
                .ghost()
                .icon(ui::icon(IconName::Search))
                .selected(this.find.open)
                .tooltip(fr_ui::keymap::with_key(
                    tr("在改动中搜索（Ctrl+F）"),
                    "git.find",
                    cx,
                ))
                .on_click(move |_, window, cx| {
                    find.update(cx, |view, cx| view.toggle_find(window, cx))
                })
                .into_any_element(),
        );
        tools.push(
            Button::new("preview-text-split")
                .xsmall()
                .ghost()
                .icon(ui::icon(IconName::Columns2))
                .selected(this.wants_split(cx))
                .tooltip(tr("并排显示：旧版在左，新版在右"))
                .on_click(move |_, _, cx| split.update(cx, |view, cx| view.toggle_split(cx)))
                .into_any_element(),
        );
        tools
    }

    fn toggle_split(&mut self, cx: &mut Context<Self>) {
        self.repo.update(cx, |repo, cx| repo.toggle_split(cx)).ok();
        cx.notify();
    }

    /// 切换两面的那一对按钮；只有一面的没有。
    fn render_sides(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.both() {
            return None;
        }
        let (on, [preview, source]) = (self.on(cx), names(&self.by));
        let pick = cx.listener(|this, on: &bool, _, cx| this.turn(*on, cx));
        Some(segments(
            [
                ("preview-side", preview, true),
                ("source-side", source, false),
            ],
            on,
            pick,
            cx,
        ))
    }

    /// 标题栏下面那一条。
    fn bar(&self, rule: bool, cx: &mut Context<Self>) -> Div {
        h_flex()
            .flex_none()
            .min_h(px(40.))
            .pt(px(6.))
            .pr(px(8.))
            .pb(px(6.))
            .pl(px(12.))
            .gap(px(8.))
            .text_size(ui::text_px(12.5))
            .when(rule, |bar| bar.border_b_1().border_color(cx.theme().border))
            .children(self.render_sides(cx))
    }

    /// 只有切换的那一条；没有切换的不画。
    fn plain_bar(&self, rule: bool, cx: &mut Context<Self>) -> Option<Div> {
        self.both().then(|| self.bar(rule, cx))
    }

    fn render_trouble(&self, text: SharedString, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .size_full()
            .children(self.plain_bar(true, cx))
            .child(
                h_flex()
                    .py(px(14.))
                    .px(px(16.))
                    .gap(px(10.))
                    .text_size(ui::text_px(13.))
                    .text_color(cx.theme().danger)
                    .child(div().min_w_0().child(text))
                    .child(self.retry_button(cx)),
            )
            .into_any_element()
    }

    fn retry_button(&self, cx: &mut Context<Self>) -> Button {
        ui::note_button(Button::new("preview-diff-retry"), tr("重试"))
            .flex_none()
            .on_click(cx.listener(|this, _, _, cx| this.retry(cx)))
    }

    /// 只有一版能看的：新增、删除的文件，另一版转不了的。
    fn render_only(
        &mut self,
        shown: Entity<Shown>,
        compared: &Compared,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (old, new) = (&compared.old, &compared.new);
        let sheets = (compared.only.as_ref()).is_some_and(|one| one.format == Format::Sheets);
        let failed = old.state == State::Failed || new.state == State::Failed;
        let said: String = if old.state == State::Failed {
            tf!("旧版无法转换：{why}", why = old.why)
        } else if failed {
            tf!("新版无法转换：{why}", why = new.why)
        } else {
            match (new.state == State::Missing, sheets) {
                (true, true) => tr("已删除的表格"),
                (true, false) => tr("已删除的文件"),
                (false, true) => tr("新增的表格"),
                (false, false) => tr("新增的文件"),
            }
            .to_string()
        };
        let (note, findable) = {
            let shown = shown.read(cx);
            (shown.note(), shown.searchable())
        };
        let theme = cx.theme();
        let (danger, muted) = (theme.danger, theme.muted_foreground);
        let find = findable.then(|| {
            tool("preview-diff-find", IconName::Search, false, cx)
                .tooltip({
                    let tip = tr("在改动中搜索（Ctrl+F）");
                    let tip = fr_ui::keymap::with_key(tip, "git.find", cx);
                    move |window, cx| ui::tip(tip.clone(), window, cx)
                })
                .on_click(cx.listener(|this, _, window, cx| this.find(window, cx)))
                .test_support()
        });
        v_flex()
            .size_full()
            .child(
                self.bar(true, cx)
                    .child(
                        ui::clipped("preview-only-said", said.clone())
                            .aria_label(said)
                            .test_support()
                            .flex_shrink(1.)
                            .text_color(if failed { danger } else { muted }),
                    )
                    .children(failed.then(|| self.retry_button(cx)))
                    .child(div().flex_1())
                    .children(said_right(note, cx))
                    .children(find),
            )
            .child(div().flex_1().min_h_0().child(shown))
            .into_any_element()
    }

    fn render_text(&mut self, compared: &Compared, cx: &mut Context<Self>) -> AnyElement {
        let wanted = self.wants_split(cx);
        let split = wanted && self.fits;
        let Some(Body::Text(text)) = &self.body else {
            return div().into_any_element();
        };
        let state = text.diff.clone();
        let mode = match split {
            true => DiffMode::Split,
            false => DiffMode::Unified,
        };
        if state.read(cx).mode() != mode {
            state.update(cx, |state, cx| state.set_mode(mode, cx));
        }
        let marks = match self.find.open {
            true => decorations(&self.find.hits, self.find.pos, &state, cx),
            false => Vec::new(),
        };
        let note = joined([&compared.old.note, &compared.new.note]);
        let strip =
            (wanted && !split).then(|| self.narrow_strip(tr("改动区过窄，暂用上下排列。"), cx));
        let muted = cx.theme().muted_foreground;
        v_flex()
            .size_full()
            .child(
                self.bar(true, cx)
                    .children((!self.both()).then(|| {
                        div()
                            .flex_none()
                            .text_color(muted)
                            .child(tr("转换后的文字"))
                    }))
                    .child(div().flex_1())
                    .children(said_right(note, cx)),
            )
            .children(strip)
            .children(self.render_find(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        Diff::new(&state)
                            .line_number(true)
                            .syntax_highlight(true)
                            .soft_wrap(split)
                            .decorations(marks)
                            .header_visible(false)
                            .size_full(),
                    )
                    .child(diff_tools::width_guard(&state, self.seen.clone()))
                    .child(fr_ui::zoom::wheel_zoom(self.app.clone())),
            )
            .into_any_element()
    }

    fn narrow_strip(&self, text: &'static str, cx: &mut Context<Self>) -> AnyElement {
        let repo = self.repo.clone();
        diff_tools::narrow_strip("preview-narrow-split", text, cx, move |_, _, cx| {
            repo.update(cx, |repo, cx| repo.force_split(cx)).ok();
        })
    }

    fn render_find(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let input = self.find.input.as_ref().filter(|_| self.find.open)?;
        let (hits, pos, case) = (self.hit_count(), self.find.pos, self.find.case);
        let look = FindLook {
            scope: match &self.body {
                Some(Body::Text(_)) => tr("仅搜索此文件"),
                _ if self.sheets().len() > 1 => tr("仅查找此工作表"),
                _ => "",
            },
            ..FindLook::new("preview-diff-find", input, hits, pos, case, cx)
        };
        Some(find_bar(look, Self::find_act, cx))
    }

    fn render_sheets(
        &mut self,
        compared: &Compared,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let wanted = self.wants_split(cx);
        let whole = self.now().is_some_and(|(sheet, _)| sheet.is_whole());
        let split = wanted && self.fits && !whole;
        self.sync(split, window, cx);
        let (Some((sheet, made)), Some(tables)) = (self.now(), self.tables.clone()) else {
            return div().into_any_element();
        };
        let theme = cx.theme();
        let (muted, line_strong) = (theme.muted_foreground, ui::tones(cx).line_strong);
        let state = sheet.state;
        let said = match (made.summary.as_str(), whole) {
            ("", false) => tr("无改动"),
            (said, _) => said,
        };
        let said = joined([said, &compared.old.note, &compared.new.note]);
        let only = self.only_changes(cx);
        let choose = cx.listener(|this, only: &bool, _, cx| this.choose_only(*only, cx));
        let kind: AnyElement = match state {
            Change::Added | Change::Removed => div()
                .flex_none()
                .text_color(muted)
                .child(match state {
                    Change::Added => tr("新增的工作表"),
                    _ => tr("已删除的工作表"),
                })
                .into_any_element(),
            _ => segments(
                [
                    ("diff-rows-all", tr("全部"), false),
                    ("diff-rows-only", tr("仅改动"), true),
                ],
                only,
                choose,
                cx,
            ),
        };
        let tip = |button: Stateful<Div>, tip: SharedString| {
            button.tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
        };
        let find_tip = fr_ui::keymap::with_key(tr("在改动中搜索（Ctrl+F）"), "git.find", cx);
        let tools = h_flex()
            .flex_none()
            .ml_auto()
            .gap(px(4.))
            .child(
                tip(
                    tool("preview-diff-find", IconName::Search, self.find.open, cx),
                    find_tip.into(),
                )
                .on_click(cx.listener(|this, _, window, cx| this.toggle_find(window, cx)))
                .test_support(),
            )
            .child(
                tip(
                    tool("preview-diff-prev", IconName::ArrowUp, false, cx),
                    tr("上一处改动").into(),
                )
                .on_click(cx.listener(|this, _, _, cx| this.go(-1, cx)))
                .test_support(),
            )
            .child(
                tip(
                    tool("preview-diff-next", IconName::ArrowDown, false, cx),
                    tr("下一处改动").into(),
                )
                .on_click(cx.listener(|this, _, _, cx| this.go(1, cx)))
                .test_support(),
            )
            .child(
                tip(
                    tool("preview-diff-split", IconName::Columns2, wanted, cx),
                    tr("并排显示：旧版在左，新版在右").into(),
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_split(cx)))
                .test_support(),
            );
        let strip = (wanted && !self.fits && !whole)
            .then(|| self.narrow_strip(tr("改动区过窄，暂用合并显示。"), cx));
        let grids = match split {
            false => vec![self.render_table(0, &tables[0], cx)],
            true => vec![
                self.render_table(0, &tables[0], cx),
                div()
                    .flex_none()
                    .w(px(1.))
                    .h_full()
                    .bg(line_strong)
                    .into_any_element(),
                self.render_table(1, &tables[1], cx),
            ],
        };
        v_flex()
            .size_full()
            .child(
                // 窄得连按钮都放不下的，按钮换到下一行
                self.bar(true, cx)
                    .flex_wrap()
                    .child(kind)
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .justify_end()
                            .children(said_right(said, cx)),
                    )
                    .child(tools),
            )
            .children(strip)
            .children(self.render_find(cx))
            .child(h_flex().flex_1().min_h_0().w_full().children(grids))
            .children(self.render_values(whole, cx))
            .children(self.render_tabs(cx))
            .into_any_element()
    }

    /// 一张表，和它的按键。
    fn render_table(
        &self,
        half: usize,
        table: &Entity<TableState<DiffGrid>>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let area = div().id(("diff-table", half)).flex_1().min_w_0().h_full();
        let area = walks::<SelectUp>(area, Go::By(-1, 0), cx);
        let area = walks::<SelectDown>(area, Go::By(1, 0), cx);
        let area = walks::<SelectPrevColumn>(area, Go::By(0, -1), cx);
        let area = walks::<SelectNextColumn>(area, Go::By(0, 1), cx);
        let area = walks::<SelectPageUp>(area, Go::Page(-1), cx);
        let area = walks::<SelectPageDown>(area, Go::Page(1), cx);
        let area = walks::<SelectFirst>(area, Go::Home, cx);
        let area = walks::<SelectLast>(area, Go::End, cx);
        area.capture_action(cx.listener(|this, _: &Cancel, _, cx| {
            if this.spot().is_some() {
                this.pick(None, cx);
                cx.stop_propagation();
            }
        }))
        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
            let key = &event.keystroke;
            match key.key.as_str() {
                "c" if key.modifiers.secondary(cx) && !key.modifiers.shift => this.copy(half, cx),
                "enter" => {
                    let line = this.spot().map(|(row, _)| this.line_of(row));
                    match line.and_then(|line| this.lines.get(line)) {
                        Some(Line::Fold(from, _)) => this.unfold(*from, cx),
                        _ => return,
                    }
                }
                _ => return,
            }
            cx.stop_propagation();
        }))
        .child(
            DataTable::new(table)
                .with_size(Size::Size(px(ROW)))
                .header_row_height(px(ROW * table.read(cx).delegate().head_lines()))
                .fixed_cols_border(false)
                .bordered(false)
                // 键盘在哪由选中的那一格表示
                .focus_ring(false)
                .accessibility_label(self.ask.path.clone()),
        )
        .test_support()
        .into_any_element()
    }

    /// 选中的那一格：在哪，旧值、新值的全文。
    fn render_values(&self, whole: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (row_at, col) = self.spot()?;
        if matches!(self.lines.get(self.line_of(row_at)), Some(Line::Fold(..))) {
            return None;
        }
        let (sheet, _) = self.now()?;
        let (row, place) = (sheet.rows.get(row_at)?, sheet.cols.get(col)?);
        let theme = cx.theme();
        let (add, del, muted, border, mono) = (
            theme.success,
            theme.danger,
            theme.muted_foreground,
            theme.border,
            theme.mono_font_family.clone(),
        );
        let (old, new) = row.cells.get(col).map_or(("", ""), |cell| cell.both());
        let kind = match (row.state, place.old, place.new) {
            _ if whole => None,
            (Change::Added, ..) => Some((tr("新增的行"), add)),
            (Change::Removed, ..) => Some((tr("删除的行"), del)),
            (_, None, _) => Some((tr("新增的列"), add)),
            (_, _, None) => Some((tr("删除的列"), del)),
            _ => None,
        };
        let name =
            |at: Option<u32>| at.map(|at| fr_core::preview::column_name(at.max(1) as usize - 1));
        let number = row.at.new.or(row.at.old).map(|number| number.to_string());
        let at = format!(
            "{}{}",
            name(place.new.or(place.old)).unwrap_or_default(),
            number.unwrap_or_default()
        );
        let value = |id: &'static str, text: &str| {
            let said = match text.is_empty() {
                true => tr("空").into(),
                false => one_line(text),
            };
            ui::clipped_with_tip(id, said, text.to_string())
                .aria_label(text.to_string())
                .test_support()
                .flex_shrink(1.)
        };
        let bar = h_flex()
            .id("diff-values")
            .aria_label(at.clone())
            .test_support()
            .flex_none()
            .h(px(32.))
            .px(px(14.))
            .gap(px(10.))
            .border_t_1()
            .border_color(border)
            .text_size(ui::text_px(13.))
            .child(
                div()
                    .flex_none()
                    .min_w(px(26.))
                    .font_family(mono)
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
                    .child(at),
            )
            .children(kind.map(|(text, color)| div().flex_none().text_color(color).child(text)));
        Some(if kind.is_some() || old == new {
            let text = if new.is_empty() { old } else { new };
            bar.when(!text.is_empty(), |bar| bar.child(value("diff-value", text)))
                .into_any_element()
        } else {
            bar.child(
                value("diff-value-old", old)
                    .text_color(del)
                    .when(!old.is_empty(), |text| text.line_through()),
            )
            .child(
                ui::icon(IconName::ArrowRight)
                    .size(px(12.))
                    .flex_none()
                    .text_color(ui::tones(cx).dim),
            )
            .child(
                value("diff-value-new", new)
                    .text_color(add)
                    .font_weight(FontWeight::MEDIUM),
            )
            .into_any_element()
        })
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme();
        let (add, del, warn) = (theme.success, theme.danger, theme.warning);
        let tabs = self.sheets().iter().zip(self.made()).map(|(sheet, made)| {
            let chip = match sheet.state {
                Change::Added => Some((tr("新增").into(), add)),
                Change::Removed => Some((tr("已删除").into(), del)),
                _ if made.count > 0 => Some((made.count.to_string().into(), warn)),
                _ => None,
            };
            SheetTab {
                name: sheet.name.clone().into(),
                tip: joined([&sheet.name, &made.summary]).into(),
                chip,
            }
        });
        sheet_tabs(
            tabs.collect(),
            self.sheet_at(),
            &self.tabs,
            Self::pick_sheet,
            cx,
        )
    }
}

impl Focusable for PreviewDiff {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match (&self.body, &self.tables) {
            (Some(Body::Sheets(_)), Some([table, _])) => table.focus_handle(cx),
            (Some(Body::Only(Some(shown))), _) => shown.focus_handle(cx),
            (Some(Body::Text(text)), _) => text.diff.focus_handle(cx),
            _ => self.focus.clone(),
        }
    }
}

impl Render for PreviewDiff {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.on(cx) {
            return div().children(self.plain_bar(true, cx)).into_any_element();
        }
        let muted = cx.theme().muted_foreground;
        let compared = self.compared.clone();
        let body = match (&mut self.body, compared) {
            (None, _) => v_flex()
                .size_full()
                .children(self.plain_bar(true, cx))
                .child(
                    div()
                        .py(px(14.))
                        .px(px(16.))
                        .text_size(ui::text_px(13.))
                        .text_color(muted)
                        .child(tr("正在读取…")),
                )
                .into_any_element(),
            (Some(Body::Trouble(text)), _) => {
                let text = text.clone();
                self.render_trouble(text, cx)
            }
            (Some(Body::Same(sheets)), _) => {
                let said = match sheets {
                    true => tr("单元格内容无变化"),
                    false => tr("文字内容无变化"),
                };
                v_flex()
                    .size_full()
                    .children(self.plain_bar(false, cx))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(ui::text_px(13.))
                            .text_color(muted)
                            .child(said),
                    )
                    .into_any_element()
            }
            (Some(Body::Sheets(_)), Some(compared)) => self.render_sheets(&compared, window, cx),
            (Some(Body::Text(_)), Some(compared)) => self.render_text(&compared, cx),
            (Some(Body::Only(shown)), Some(compared)) => {
                let now = (Arc::as_ptr(&compared) as usize, 0, false);
                let preview = compared.only.clone().unwrap_or_default();
                let view = match shown {
                    Some(view) if self.built == Some(now) => view.clone(),
                    Some(view) => {
                        view.update(cx, |view, cx| view.set_preview(preview, window, cx));
                        view.clone()
                    }
                    None => {
                        let name = super::files::split(&self.ask.path).1.to_string();
                        let refs = self.refs.clone();
                        let view = cx.new(|cx| Shown::new(name.into(), preview, refs, window, cx));
                        // 网页视图是单独一层，画在外框的下边两个圆角上
                        let round = match self.at {
                            Where::Compare => px(0.),
                            _ => px(11.),
                        };
                        view.update(cx, |view, _| {
                            view.set_corners(Corners {
                                bottom_left: round,
                                bottom_right: round,
                                ..Corners::default()
                            })
                        });
                        *shown = Some(view.clone());
                        view
                    }
                };
                self.built = Some(now);
                self.render_only(view, &compared, cx)
            }
            (Some(_), None) => div().into_any_element(),
        };
        div()
            .id("preview-diff")
            .test_support()
            .size_full()
            .track_focus(&self.focus)
            .child(body)
            .into_any_element()
    }
}

impl RepoView {
    /// 这一处现在该有的：比的还是那两版的留着，`fresh` 的重新比（内容可能换了）；插件不认的没有。
    pub(super) fn preview_for(
        &mut self,
        was: Option<Entity<PreviewDiff>>,
        at: Where,
        ask: Option<Ask>,
        fresh: bool,
        cx: &mut Context<Self>,
    ) -> Option<Entity<PreviewDiff>> {
        let (channel, ask) = (self.channel.clone()?, ask?);
        let old = Some(ask.old_path.as_str()).filter(|old| !old.is_empty());
        let by = previewed(&channel.machine(), &ask.path, old)?;
        if let Some(view) = was.filter(|view| view.read(cx).ask == ask) {
            view.update(cx, |view, cx| {
                view.turned_by(by, cx);
                if fresh {
                    view.reload(cx);
                }
            });
            return Some(view);
        }
        Some(self.new_preview(channel, at, ask, by, false, cx))
    }

    pub(super) fn new_preview(
        &mut self,
        channel: Channel,
        at: Where,
        ask: Ask,
        by: OpenedBy,
        as_preview: bool,
        cx: &mut Context<Self>,
    ) -> Entity<PreviewDiff> {
        let (app, refs) = (self.app.clone(), self.web_refs(cx));
        let repo = cx.entity().downgrade();
        cx.new(|cx| PreviewDiff::new(app, channel, repo, refs, at, ask, by, as_preview, cx))
    }

    /// 换了一面看：标题栏跟着换，上面的搜索条换成在这一份里找。
    fn preview_turned(&mut self, at: Where, cx: &mut Context<Self>) {
        self.update_diff_search(at, false, cx);
        cx.notify();
    }

    /// 主机上的插件可能变了：正在看的改动重新认由谁预览。
    pub(super) fn previews_changed(&mut self, cx: &mut Context<Self>) {
        self.follow_changes_preview(false, cx);
        self.follow_compare_preview(false, cx);
        self.follow_single_preview(cx);
    }
}

/// 补丁解析成改动视图要的：照转出来的格式着色，不照原来的后缀。
fn parse(compared: &Compared) -> (String, Result<Vec<DiffFile>, SharedString>) {
    let name = match compared.new.format {
        Format::Markdown => "text.md",
        _ => "text",
    };
    // 头三行是 `diff --git`、`---`、`+++`
    let body = compared.patch.splitn(4, '\n').nth(3).unwrap_or_default();
    let patch = format!("diff --git a/{name} b/{name}\n--- a/{name}\n+++ b/{name}\n{body}");
    diff_tools::parse_patch(patch.as_bytes())
}

/// 旧值或新值里有这几个字的格子，一行一行往下。
fn cells_with(sheet: &SheetDiff, needle: &str, case: bool) -> Vec<Spot> {
    let fold = |text: &str| match case {
        true => text.to_string(),
        false => text.to_lowercase(),
    };
    let needle = fold(needle);
    let rows = sheet.rows.iter().enumerate();
    rows.flat_map(|(at, row)| {
        let cells = row.cells.iter().enumerate();
        cells.map(move |(col, cell)| ((at, col), cell))
    })
    .filter(|(_, cell)| {
        let (old, new) = cell.both();
        fold(new).contains(&needle) || (old != new && fold(old).contains(&needle))
    })
    .map(|(spot, _)| spot)
    .take(MAX_HITS)
    .collect()
}

/// 按了 `A` 往 `go` 走：组件库的表格自己也接这些键，先拦下来。
fn walks<A: Action>(area: Stateful<Div>, go: Go, cx: &mut Context<PreviewDiff>) -> Stateful<Div> {
    area.capture_action(cx.listener(move |this, _: &A, _, cx| {
        this.walk(go, cx);
        cx.stop_propagation();
    }))
}

/// 工具栏上的图标按钮（原型 `.pd-bar .ib`）。
fn tool(id: &'static str, icon: IconName, on: bool, cx: &App) -> Stateful<Div> {
    ui::icon_button(id, icon, on, (26., 14.), cx)
}

/// 工具栏右边那句：放不下的停上去看全文。
fn said_right(text: String, cx: &App) -> Option<AnyElement> {
    (!text.is_empty()).then(|| {
        ui::clipped("preview-diff-said", text.clone())
            .aria_label(text)
            .test_support()
            .flex_shrink(1.)
            .text_color(cx.theme().muted_foreground)
            .into_any_element()
    })
}

/// 几选一的一排（原型 `.seg`）：标识、字、选了是什么。
fn segments<const N: usize>(
    items: [(&'static str, &'static str, bool); N],
    now: bool,
    pick: impl Fn(&bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let (fg, muted, line, track) = (
        theme.foreground,
        theme.muted_foreground,
        theme.border,
        theme.list_hover,
    );
    let lift = ui::tones(cx).lift;
    let pick = Rc::new(pick);
    h_flex()
        .flex_none()
        .p(px(2.))
        .rounded(px(8.))
        .bg(track)
        .children(items.map(|(id, label, value)| {
            let (on, pick) = (value == now, pick.clone());
            h_flex()
                .id(id)
                .test_support()
                .h(px(24.))
                .px(px(12.))
                .rounded(px(6.))
                .text_size(ui::text_px(13.))
                .text_color(if on { fg } else { muted })
                .when(on, |seg| {
                    let ring = BoxShadow::new(px(0.), px(0.), line).spread_radius(px(1.));
                    seg.bg(lift).shadow(vec![ring])
                })
                .when(!on, |seg| {
                    seg.cursor_pointer()
                        .hover(|s| s.text_color(fg))
                        .on_click(move |_, window, cx| pick(&value, window, cx))
                })
                .child(label)
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{cells_with, joined};
    use fr_core::preview_diff::{Cell, RowDiff, SheetDiff};

    #[test]
    fn 一格旧值新值含就算一处() {
        let cells = |cells: Vec<Cell>| RowDiff {
            cells,
            ..RowDiff::default()
        };
        let same = |text: &str| Cell::Same(text.into());
        let sheet = SheetDiff {
            rows: vec![
                cells(vec![same("Total"), same("9")]),
                cells(vec![same("x"), Cell::Changed("total".into(), "12".into())]),
            ],
            ..SheetDiff::default()
        };
        assert_eq!(cells_with(&sheet, "total", false), [(0, 0), (1, 1)]);
        assert_eq!(cells_with(&sheet, "total", true), [(1, 1)]);
        assert_eq!(cells_with(&sheet, "12", false), [(1, 1)]);
    }

    #[test]
    fn 重复的空的不写() {
        assert_eq!(joined(["甲", "", "乙", "甲"]), "甲 · 乙");
    }
}
