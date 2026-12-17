//! 画终端：每帧把格子拍下来，背景一块块填，字按样式连成一段段画，再画光标和装饰。

use super::*;

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (background, muted, bar) = (theme.background, theme.muted_foreground, theme.secondary);
        let (for_prepaint, for_paint) = (cx.entity(), cx.entity());
        let view = cx.entity().downgrade();
        let overlays = self.scroll_overlays(cx);

        // 鼠标在网址、路径上停着：下面一个提示
        let tip = self.link_tip(window, cx);
        // 「程序没装」的提示条在终端上面，不盖住终端里的字（要看 shell 的报错）
        let missing = (self.missing.clone()).map(|missing| self.render_missing(missing, cx));
        // 要运行的命令在等代理：每秒重画；输入以后再看程序装了没有，从就绪那一刻算起
        let wait = self.proxy_wait(cx);
        match (&wait, self.wait_tick.is_some()) {
            (Some(_), false) => {
                self.wait_tick = Some(cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor().timer(Duration::from_secs(1)).await;
                        if this.update(cx, |_, cx| cx.notify()).is_err() {
                            break;
                        }
                    }
                }));
            }
            (None, true) => self.wait_tick = None,
            _ => {}
        }
        if wait.is_some()
            && let Some(check) = &mut self.run_check
        {
            check.2 = Instant::now() + MISSING_CHECK;
        }
        // 等代理时提示条压在最上面：画面往下挪出它的高度，提示符露在提示条下面（原型
        // `docs/design/proxy/`）。只挪不改大小，终端的行列数不变；挪出去的最下面几行等完再显示
        let shift = px(if wait.is_some() { WAIT_BAR } else { 0. });
        // 休眠着、归档的：外面交进来的对话盖在存下的画面上（见 `set_cover`），滚轮、点按都归它
        let cover = (self.cover.clone())
            .filter(|_| self.archived || self.asleep(cx))
            .map(|view| {
                div()
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(background)
                    .cursor_default()
                    .child(view)
            });
        let wait = wait.map(|wait| self.render_wait(&wait, cx));
        let panel = div()
            .id("terminal")
            .relative()
            .w_full()
            .flex_1()
            .min_h_0()
            .pl(px(scroll::GUTTER))
            .pr(px(PADDING))
            .pt(px(scroll::TOP))
            .when(wait.is_some(), |panel| panel.overflow_hidden())
            .bg(background)
            // 按住 Ctrl 指着链接时是手形（见 [`links`]）
            .when(self.links.pointer(), |panel| panel.cursor_pointer())
            .when(!self.links.pointer(), |panel| panel.cursor_text())
            // 打字时鼠标没离开：界面库默认打过字就当鼠标不在上面（离开了），鼠标没动、接着按 Ctrl
            // 就认不出底下的链接
            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !*hovered {
                    this.leave_link(cx);
                }
            }))
            .track_focus(&self.focus)
            .key_context(KEY_CONTEXT)
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_click))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_middle_click))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::on_other_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_other_mouse_up))
            .on_scroll(cx.listener(Self::on_scroll))
            // 从资源管理器拖文件进来：拖到上面时底色变一下（不能加边框，会挤得行列数变）
            .drag_over::<ExternalPaths>(|style, _, _, cx| {
                style.bg(cx.theme().primary.opacity(0.12))
            })
            .on_drop(cx.listener(Self::on_drop))
            .child(
                canvas(
                    move |bounds, window, cx| prepaint(&for_prepaint, bounds, window, cx),
                    move |bounds, frame, window, cx| paint(&for_paint, bounds, frame, window, cx),
                )
                .size_full()
                .top(shift),
            )
            .children(overlays)
            .children(wait)
            .children(cover)
            .when_some(self.notice(), |this, notice| {
                this.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .px(px(PADDING))
                        .py_1()
                        .bg(bar)
                        .text_xs()
                        .text_color(muted)
                        .child(notice),
                )
            });
        // 休眠的：上面一条横幅（画面照常显示存下的）
        let asleep = self.render_asleep(cx);
        // 右键菜单：点在网址、路径上，或者设置里选了菜单时才弹（不弹的在 `on_right_click` 里拦下）
        v_flex()
            .size_full()
            .children(missing)
            .children(asleep)
            .child(
                panel.context_menu(move |menu, window, cx| {
                    links::open_menu(&view, menu, window, cx)
                }),
            )
            .children(tip)
            .into_any_element()
    }
}

/// 一段样式相同、挨在一起的字。
pub(super) struct Run {
    pub(super) row: usize,
    pub(super) col: usize,
    /// 下一个字该在第几列；不是就得另起一段
    pub(super) next: usize,
    pub(super) text: String,
    /// 两格宽的字（中文等）
    pub(super) wide: bool,
    /// 带组合符号的字：单独画，不强制每个字形一格
    pub(super) single: bool,
    /// 只有这一个字、后面不再接别的字（见 [`stands_alone`]）
    pub(super) lone: bool,
    pub(super) style: Style,
}

/// 这个字要不要单独成一段。
///
/// 一段字交给界面库排，每个字形摆到「第几个字形 × 格宽」的位置上；它把排出来比前一个字形靠后不到
/// 半格的字形当成组合符号，叠在前一个上面、不占位置。等宽字体里没有的字由别的字体补，那些字体里
/// 有比半格还窄的字形：两格宽的「」【】在一些字体里只有半个字宽，后面的字就叠了上去，整段再往左
/// 缩两格（1.15 以前「看改动」的前两个字叠在一起）。所以只有宽度靠得住的字连成段：一格宽的只连
/// ASCII（等宽字体自己的），两格宽的只连文字（汉字、假名、谚文、全角字母，各种字体里都是一个字宽）；
/// 标点、符号、表情和其余的字一个一段，摆在它自己的格子上。
pub(super) fn stands_alone(c: char, wide: bool) -> bool {
    match wide {
        true => !c.is_alphabetic(),
        false => !c.is_ascii(),
    }
}

/// 两格宽的前括号、前引号：字形只有半个字宽时靠右摆，贴着后面的字。
pub(super) fn opens(c: char) -> bool {
    matches!(
        c,
        '「' | '『'
            | '（'
            | '［'
            | '｛'
            | '〈'
            | '《'
            | '【'
            | '〔'
            | '〖'
            | '〘'
            | '〚'
            | '｟'
            | '〝'
    )
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Style {
    pub(super) color: Hsla,
    pub(super) bold: bool,
    pub(super) italic: bool,
    pub(super) underline: bool,
    pub(super) strike: bool,
}

/// 光标该怎么画。
pub(super) struct CursorDraw {
    pub(super) row: usize,
    pub(super) col: usize,
    pub(super) wide: bool,
    pub(super) shape: CursorShape,
    /// 光标下面的字：实心块光标要用背景色把它重画一遍
    pub(super) ch: char,
}

/// 一帧要画的东西：从格子上拍下来的，画的时候不再碰仿真器。
pub(super) struct Frame {
    pub(super) origin: Point<Pixels>,
    pub(super) cell: Size<Pixels>,
    /// 背景和默认不一样的格子：第几行、从第几列起、几列、什么颜色
    pub(super) rects: Vec<(usize, usize, usize, Hsla)>,
    /// 自己画的字（方块、制表线，见 [`glyphs`]）：第几行、第几列、哪个字、什么颜色
    pub(super) shapes: Vec<(usize, usize, char, Hsla)>,
    pub(super) runs: Vec<Run>,
    /// 画虚线的格子（没按 Ctrl、鼠标停着的链接）：第几行、从第几列起、几列
    pub(super) dashes: Vec<(usize, usize, usize)>,
    pub(super) cursor: Option<CursorDraw>,
    pub(super) foreground: Hsla,
    pub(super) background: Hsla,
    pub(super) focused: bool,
    pub(super) marked: Option<String>,
    /// 组的字画在哪一格（第几行、第几列），候选框也跟着它；和光标分开：恢复中光标不画、组字照画
    pub(super) marked_at: Option<(usize, usize)>,
    /// 画字用的字体（不带粗体、斜体）和字号
    pub(super) font: Font,
    pub(super) font_size: Pixels,
    /// 往回翻着时固定住的输入区从第几行起（上边画一条线和一点阴影）
    pub(super) fixed_top: Option<usize>,
    /// 刚跳到的那条消息在第几行：亮一下
    pub(super) flash: Option<usize>,
    /// 那条线、亮的那一下用的颜色
    pub(super) accents: (Hsla, Hsla),
}

pub(super) fn prepaint(
    view: &Entity<TerminalView>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Frame> {
    let prefs = prefs::get(cx);
    let base_font = prefs::base_font(&prefs);
    let font_id = window.text_system().resolve_font(&base_font);
    let advance = |size: Pixels| {
        window
            .text_system()
            .advance(font_id, size, 'm')
            .map(|advance| advance.width)
            .unwrap_or(size * 0.55)
    };
    // 按设置里的字号，一格多大；这块面板放得下几行几列
    let full = size(advance(px(prefs.font_size)), px(prefs.cell_height()));
    let roomy = Grid {
        cols: ((bounds.size.width / full.width).floor() as usize).max(2),
        rows: ((bounds.size.height / full.height).floor() as usize).max(1),
    };
    // 「只看」接着的终端，这边正往里输入：大小交给这一边（见 `wants_size`、`claim`）。面板小得放不下
    // 几个字时（正在收起、窗口极小）不改
    let room = bounds.size.width >= full.width * 4. && bounds.size.height >= full.height;
    if room && view.update(cx, |this, _| this.wants_size(roomy, window)) {
        view.update(cx, |this, cx| this.claim(roomy, cx));
    }
    let watch = view.read(cx).watch;
    let (grid, cell, font_size) = match watch {
        // 行列数是那个终端定的：放不下就按比例把字缩小
        Some(grid) => {
            let (cols, rows) = (grid.cols as f32, grid.rows as f32);
            let fit = (bounds.size.width / (full.width * cols))
                .min(bounds.size.height / (full.height * rows))
                .min(1.);
            let font_size = px((prefs.font_size * fit).max(MIN_WATCH_FONT));
            let scale = font_size / px(prefs.font_size);
            let cell = size(advance(font_size), px(prefs.cell_height() * scale));
            (grid, cell, font_size)
        }
        None => (roomy, full, px(prefs.font_size)),
    };
    // 面板小得放不下几个字（正在收起、窗口极小）：不启动、不改大小
    if bounds.size.width < cell.width * 4. || bounds.size.height < cell.height {
        return None;
    }
    if watch.is_none() {
        view.update(cx, |this, cx| this.fit(grid, cell, cx));
    }

    let theme = cx.theme();
    let palette = Palette::new(theme.foreground, theme.background, theme.is_dark());
    let (selection, accents) = (theme.selection, (theme.border, theme.primary.opacity(0.22)));
    let this = view.read(cx);
    let session = this.session.as_ref()?;
    let focused = this.focus.is_focused(window);
    let (rects, shapes, runs, cursor, dashes, fixed, flash) = {
        let term = session.term.lock();
        this.blinking.set(focused && term.cursor_style().blinking);
        // 往回翻着时最下面的输入区固定住（见 [`scroll`]）
        let fixed = scroll::fixed_area(&term);
        let offset = term.grid().display_offset();
        if this.scroll.fixed.replace(fixed).len != fixed.len {
            // 只在 FR_LOG=1 时打出来：断开远程桌面、看不到画面时靠它核对
            log::info!(
                "终端输入区固定 {} 行（屏幕第 {} 行起，往回翻 {offset} 行）",
                fixed.len,
                fixed.top
            );
        }
        let rows = term.grid().screen_lines();
        let split = fixed.split(rows);
        let flash = scroll::flash_row(this.scroll.flash, offset, split);
        // 按住 Ctrl 指着的链接、右键菜单说的那一段画实线；没按 Ctrl 停着的画虚线（见 [`links`]）
        let (link, dashed) = this.links.lines();
        let (rects, shapes, runs, cursor, dashes) =
            snapshot(&term, &palette, selection, fixed, link, dashed);
        let fixed_top = (fixed.len > 0).then_some(split);
        (rects, shapes, runs, cursor, dashes, fixed_top, flash)
    };
    let (draw_cursor, anchor) = cursor_use(this.is_alive(), this.slept(cx).map(|s| s.waking));
    let marked_at = cursor
        .as_ref()
        .filter(|_| anchor)
        .map(|cursor| (cursor.row, cursor.col));
    let mut frame = Frame {
        origin: bounds.origin,
        cell,
        rects,
        shapes,
        runs,
        dashes,
        cursor: cursor.filter(|_| draw_cursor),
        foreground: palette.foreground,
        background: palette.background,
        focused,
        marked: this.marked.clone(),
        marked_at,
        font: base_font,
        font_size,
        fixed_top: fixed,
        flash,
        accents,
    };
    let cursor_bounds = marked_at.map(|(row, col)| frame.cell_bounds(row, col, 1));
    // 闪到「灭」的那半拍不画光标；它的位置照记（输入法的候选框跟着它）
    if this.blink_hidden && focused && this.marked.is_none() {
        frame.cursor = None;
    }
    let moved = this.geometry.get().cursor != cursor_bounds;
    let before = this.geometry.get();
    if before.origin != bounds.origin || before.cell != cell || before.grid != Some(grid) {
        log::info!(
            "终端画面：左上角 ({:.1}, {:.1})，每格 {:.2}×{:.2}，{} 列 {} 行",
            f32::from(bounds.origin.x),
            f32::from(bounds.origin.y),
            f32::from(cell.width),
            f32::from(cell.height),
            grid.cols,
            grid.rows
        );
    }
    this.geometry.set(Geometry {
        origin: bounds.origin,
        cell,
        grid: Some(grid),
        cursor: cursor_bounds,
    });
    // 正在组字时光标挪了地方（程序还在输出、刚翻回最底下）：让候选框跟过去。
    // 界面库只在开始组字时问一次位置
    if moved && this.marked.is_some() {
        window.invalidate_character_coordinates();
    }
    Some(frame)
}

/// 光标画不画、给不给输入法当位置（组的字画在那里、候选框跟着它）。`slept` 是休眠着时在不在恢复。
/// 进程结束了、够不着了都不要；休眠的画面是存下的，光标不画；恢复中敲的字会送出，位置照给。
pub(super) fn cursor_use(alive: bool, slept: Option<bool>) -> (bool, bool) {
    match slept {
        _ if !alive => (false, false),
        None => (true, true),
        Some(waking) => (false, waking),
    }
}

pub(super) type Snapshot = (
    Vec<(usize, usize, usize, Hsla)>,
    Vec<(usize, usize, char, Hsla)>,
    Vec<Run>,
    Option<CursorDraw>,
    Vec<(usize, usize, usize)>,
);

/// 把现在看得见的格子拍成要画的背景块、自己画的字、文字段和光标。往回翻着、输入区固定在最下面时
/// （见 [`scroll::Fixed`]），那几行画的是现在的屏幕，不是往回翻到的内容。`link`：按住 Ctrl 指着
/// 的链接从哪一格到哪一格，画下划线；`dashed`：没按 Ctrl、鼠标停着的链接，画虚线（见 [`links`]）。
pub(super) fn snapshot(
    term: &Term<Proxy>,
    palette: &Palette,
    selection_color: Hsla,
    fixed: scroll::Fixed,
    link: Option<(GridPoint, GridPoint)>,
    dashed: Option<(GridPoint, GridPoint)>,
) -> Snapshot {
    let content = term.renderable_content();
    let offset = content.display_offset as i32;
    let grid = term.grid();
    let (rows, cols) = (grid.screen_lines(), grid.columns());
    let split = fixed.split(rows) as i32;
    let viewport = content
        .display_iter
        .filter(move |indexed| indexed.point.line.0 + offset < split)
        .map(move |indexed| (indexed.point.line.0 + offset, indexed.point, indexed.cell));
    let live = (split..rows as i32).flat_map(move |row| {
        let line = fixed.top as i32 + row - split;
        (0..cols).map(move |col| {
            let point = GridPoint::new(GridLine(line), GridColumn(col));
            (row, point, &grid[point])
        })
    });
    let overrides = content.colors;
    let selection = content.selection;
    let cursor_at = content.cursor.point;
    let cursor_shape = content.cursor.shape;
    let mut rects: Vec<(usize, usize, usize, Hsla)> = Vec::new();
    let mut shapes: Vec<(usize, usize, char, Hsla)> = Vec::new();
    let mut runs: Vec<Run> = Vec::new();
    let mut current: Option<Run> = None;
    let mut cursor = None;
    let mut dashes: Vec<(usize, usize, usize)> = Vec::new();
    let flush = |current: &mut Option<Run>, runs: &mut Vec<Run>| {
        if let Some(mut run) = current.take() {
            let kept = run.text.trim_end_matches(' ').len();
            run.text.truncate(kept);
            if !run.text.is_empty() {
                runs.push(run);
            }
        }
    };
    for (row, point, cell) in viewport.chain(live) {
        if row < 0 {
            continue;
        }
        let (row, col) = (row as usize, point.column.0);
        let flags = cell.flags;
        // 两格宽的字后面那一格是占位的，不画
        if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            continue;
        }
        let wide = flags.contains(Flags::WIDE_CHAR);
        let width = if wide { 2 } else { 1 };
        let mut fg = palette.resolve(cell.fg, overrides);
        let mut bg = palette.resolve(cell.bg, overrides);
        let mut default_bg = cell.bg == Color::Named(NamedColor::Background);
        if flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
            default_bg = false;
        }
        if flags.contains(Flags::DIM) {
            fg = colors::dim(fg);
        }
        if selection.is_some_and(|range| range.contains(point)) {
            bg = selection_color;
            default_bg = false;
        }
        if !default_bg {
            match rects.last_mut() {
                Some((r, c, n, color)) if *r == row && *c + *n == col && *color == bg => {
                    *n += width;
                }
                _ => rects.push((row, col, width, bg)),
            }
        }
        // 程序把光标藏起来时（Claude Code 自己画一个）也记下它在哪：输入法的候选框、正在组的字
        // 都跟着真光标；画的时候形状是 Hidden，什么都不画
        if point == cursor_at {
            cursor = Some(CursorDraw {
                row,
                col,
                wide,
                shape: cursor_shape,
                ch: cell.c,
            });
        }
        // 程序把路径折成几行时，行尾的留白和下一行的缩进不画线；OSC 8 链接的文字可以有空格。
        let in_link = |span: Option<links::Span>| {
            span.is_some_and(|(start, end)| start <= point && point <= end)
                && (!cell.c.is_whitespace() || cell.hyperlink().is_some())
        };
        let underline = flags.intersects(Flags::ALL_UNDERLINES) || in_link(link);
        if in_link(dashed) {
            match dashes.last_mut() {
                Some((r, c, n)) if *r == row && *c + *n == col => *n += width,
                _ => dashes.push((row, col, width)),
            }
        }
        let strike = flags.contains(Flags::STRIKEOUT);
        let hidden = flags.contains(Flags::HIDDEN);
        // 方块、制表线不交给字体：按格子画，一格接一格没有缝。在文字段里它算一个空格
        let drawn = !hidden && glyphs::is_drawn(cell.c);
        if drawn {
            shapes.push((row, col, cell.c, fg));
        }
        let blank = drawn || hidden || cell.c == ' ' || cell.c == '\t';
        if blank {
            // 空格接在前一段后面（省得一个词一段），划线不一样时才断开；开头的空格不用画
            match &mut current {
                Some(run)
                    if run.row == row
                        && run.next == col
                        && !run.wide
                        && !run.single
                        && !run.lone
                        && run.style.underline == underline
                        && run.style.strike == strike =>
                {
                    run.text.push(' ');
                    run.next += 1;
                }
                _ => flush(&mut current, &mut runs),
            }
            continue;
        }
        let style = Style {
            color: fg,
            bold: flags.contains(Flags::BOLD),
            italic: flags.contains(Flags::ITALIC),
            underline,
            strike,
        };
        let marks = cell.zerowidth().filter(|marks| !marks.is_empty());
        let lone = stands_alone(cell.c, wide);
        let joins = !lone
            && current.as_ref().is_some_and(|run| {
                run.row == row
                    && run.next == col
                    && run.wide == wide
                    && !run.single
                    && !run.lone
                    && run.style == style
            });
        if joins && marks.is_none() {
            let run = current.as_mut().unwrap();
            run.text.push(cell.c);
            run.next += width;
        } else {
            flush(&mut current, &mut runs);
            let mut text = String::from(cell.c);
            text.extend(marks.into_iter().flatten());
            current = Some(Run {
                row,
                col,
                next: col + width,
                text,
                wide,
                single: marks.is_some(),
                lone,
                style,
            });
        }
    }
    flush(&mut current, &mut runs);
    (rects, shapes, runs, cursor, dashes)
}

impl Frame {
    pub(super) fn cell_bounds(&self, row: usize, col: usize, cols: usize) -> Bounds<Pixels> {
        Bounds::new(
            point(
                self.origin.x + self.cell.width * col as f32,
                self.origin.y + self.cell.height * row as f32,
            ),
            size(self.cell.width * cols as f32, self.cell.height),
        )
    }
}

/// 单独成段的字在它的格子里往右挪多少：`width` 是字形排出来的宽度。
///
/// - 一格宽、字形比格子窄的（别的字体补的间隔号、细的符号）居中。
/// - 两格宽的前括号，字形只有半个字宽时靠右：汉字从格子左边起占一个字宽，它的右边和那里对齐，
///   和整个字宽的前括号（笔画在右半边）看起来一样。
/// - 其余的从格子左边起，和连成段的字一样。
pub(super) fn lone_shift(
    run: &Run,
    width: Pixels,
    cell_width: Pixels,
    font_size: Pixels,
) -> Pixels {
    let first = run.text.chars().next().unwrap_or(' ');
    match run.wide {
        false if width < cell_width => (cell_width - width) / 2.,
        true if opens(first) && width < font_size * 0.75 => font_size - width,
        _ => px(0.),
    }
}

pub(super) fn text_run(len: usize, style: Style, base: &Font) -> TextRun {
    let mut font = base.clone();
    if style.bold {
        font = font.bold();
    }
    if style.italic {
        font = font.italic();
    }
    TextRun {
        len,
        font,
        color: style.color,
        background_color: None,
        // 下划线、删除线不交给排版画（那样画不出来），按格子自己画，见 [`paint_decorations`]
        underline: None,
        strikethrough: None,
    }
}

/// 下划线（程序写的、按住 Ctrl 指着的链接、输入法正在组的字）、删除线：在 `cells` 这几格里按格子画。
///
/// 不用排版带的下划线：终端里的字是一段段强制每字一格排的，那样带的下划线、删除线画不出来
/// （`\e[4m`、`\e[9m` 的字、指着的链接原来都没有线）。
pub(super) fn paint_decorations(cells: Bounds<Pixels>, style: Style, window: &mut Window) {
    let line = |y: Pixels| Bounds::new(point(cells.origin.x, y), size(cells.size.width, px(1.)));
    if style.underline {
        window.paint_quad(fill(line(cells.bottom() - px(2.)), style.color));
    }
    if style.strike {
        window.paint_quad(fill(
            line(cells.origin.y + cells.size.height / 2.),
            style.color,
        ));
    }
}

pub(super) fn paint(
    view: &Entity<TerminalView>,
    bounds: Bounds<Pixels>,
    frame: Option<Frame>,
    window: &mut Window,
    cx: &mut App,
) {
    let focus = view.read(cx).focus.clone();
    // 不管里面有没有东西，焦点在这里时打的字都归它
    window.handle_input(&focus, ElementInputHandler::new(bounds, view.clone()), cx);
    // 鼠标在终端里时按下、松开 Ctrl：重新看鼠标底下是不是链接（焦点不在终端里也看）
    if view.read(cx).links.mouse_at.is_some() {
        let watching = view.clone();
        window.on_modifiers_changed(move |event: &ModifiersChangedEvent, _, cx| {
            watching.update(cx, |this, cx| {
                this.ctrl_changed(event.modifiers.control, cx)
            });
        });
    }
    // 按着报给了程序的鼠标键：挪出终端、在外面松开也接着报（见 `TerminalView::press_mouse`）
    if view.read(cx).mouse_held.is_some() {
        let moving = view.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble {
                moving.update(cx, |this, _| this.held_mouse_moved(event));
            }
        });
        let ending = view.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble {
                ending.update(cx, |this, cx| this.release_mouse(event, cx));
            }
        });
    }
    // 拖着滚动条的滑块：鼠标挪出终端也接着跟（见 [`scroll`]）
    if view.read(cx).scroll.drag.is_some() {
        let moving = view.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble && event.pressed_button == Some(MouseButton::Left) {
                moving.update(cx, |this, cx| this.drag_bar(event.position.y, cx));
            }
        });
        let ending = view.clone();
        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble {
                ending.update(cx, |this, cx| {
                    this.scroll.drag = None;
                    if let Some(session) = &this.session {
                        let offset = session.term.lock().grid().display_offset();
                        log::info!("拖完滚动条：往回翻 {offset} 行");
                    }
                    cx.notify();
                });
            }
        });
    }
    if let Some(frame) = frame {
        paint_frame(&frame, bounds, window, cx);
    }
}

/// 把一帧画出来：背景块、自己画的字、文字、光标、输入法正在组的字。设置页的预览也用它。
pub(super) fn paint_frame(
    frame: &Frame,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let font_size = frame.font_size;
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        for &(row, col, cols, color) in &frame.rects {
            window.paint_quad(fill(frame.cell_bounds(row, col, cols), color));
        }
        let width = bounds.size.width;
        if let Some(row) = frame.flash {
            let line = frame.cell_bounds(row, 0, 1);
            window.paint_quad(fill(
                Bounds::new(line.origin, size(width, line.size.height)),
                frame.accents.1,
            ));
        }
        for &(row, col, ch, color) in &frame.shapes {
            glyphs::paint(ch, frame.cell_bounds(row, col, 1), color, window);
        }
        for run in &frame.runs {
            let force = match (run.single || run.lone, run.wide) {
                (true, _) => None,
                (false, true) => Some(frame.cell.width * 2.),
                (false, false) => Some(frame.cell.width),
            };
            let text: SharedString = run.text.clone().into();
            let line = window.text_system().shape_line(
                text,
                font_size,
                &[text_run(run.text.len(), run.style, &frame.font)],
                force,
            );
            let mut origin = frame.cell_bounds(run.row, run.col, 1).origin;
            if run.lone {
                origin.x += lone_shift(run, line.width, frame.cell.width, font_size);
            }
            let _ = line.paint(origin, frame.cell.height, TextAlign::Left, None, window, cx);
            let cells = frame.cell_bounds(run.row, run.col, run.next - run.col);
            paint_decorations(cells, run.style, window);
        }
        // 鼠标停着的链接：字下面一条灰的虚线
        let dash = frame.foreground.opacity(0.55);
        for &(row, col, cols) in &frame.dashes {
            let cells = frame.cell_bounds(row, col, cols);
            let y = cells.bottom() - px(2.);
            let mut x = cells.origin.x;
            while x < cells.right() {
                let len = px(3.).min(cells.right() - x);
                window.paint_quad(fill(Bounds::new(point(x, y), size(len, px(1.))), dash));
                x += px(5.);
            }
        }
        if let Some(cursor) = &frame.cursor {
            let cols = if cursor.wide { 2 } else { 1 };
            let area = frame.cell_bounds(cursor.row, cursor.col, cols);
            let color = frame.foreground;
            // 藏起来的光标，焦点不在这里时也不画成空心块
            let shape = match cursor.shape {
                CursorShape::Hidden => CursorShape::Hidden,
                shape if frame.focused => shape,
                _ => CursorShape::HollowBlock,
            };
            match shape {
                CursorShape::Block => {
                    window.paint_quad(fill(area, color));
                    if glyphs::is_drawn(cursor.ch) {
                        glyphs::paint(cursor.ch, area, frame.background, window);
                    } else if cursor.ch != ' ' {
                        let text: SharedString = cursor.ch.to_string().into();
                        let style = Style {
                            color: frame.background,
                            bold: false,
                            italic: false,
                            underline: false,
                            strike: false,
                        };
                        let line = window.text_system().shape_line(
                            text.clone(),
                            font_size,
                            &[text_run(text.len(), style, &frame.font)],
                            None,
                        );
                        let _ = line.paint(
                            area.origin,
                            frame.cell.height,
                            TextAlign::Left,
                            None,
                            window,
                            cx,
                        );
                    }
                }
                CursorShape::Beam => {
                    let beam = Bounds::new(area.origin, size(px(2.), area.size.height));
                    window.paint_quad(fill(beam, color));
                }
                CursorShape::Underline => {
                    let line = Bounds::new(
                        point(area.origin.x, area.origin.y + area.size.height - px(2.)),
                        size(area.size.width, px(2.)),
                    );
                    window.paint_quad(fill(line, color));
                }
                CursorShape::HollowBlock => {
                    window.paint_quad(outline(area, color, BorderStyle::Solid));
                }
                CursorShape::Hidden => {}
            }
        }
        // 输入法正在组的字：画在光标那里，带下划线
        if let (Some(marked), Some((row, col))) = (&frame.marked, frame.marked_at) {
            let text: SharedString = marked.clone().into();
            let style = Style {
                color: frame.foreground,
                bold: false,
                italic: false,
                underline: true,
                strike: false,
            };
            let line = window.text_system().shape_line(
                text.clone(),
                font_size,
                &[text_run(text.len(), style, &frame.font)],
                None,
            );
            let mut origin = frame.cell_bounds(row, col, 1).origin;
            // 光标靠近右边、放不下时往左挪，不让正在组的字被裁掉
            let right = bounds.origin.x + bounds.size.width;
            if origin.x + line.width > right {
                origin.x = (right - line.width).max(bounds.origin.x);
            }
            let cover = Bounds::new(origin, size(line.width, frame.cell.height));
            window.paint_quad(fill(cover, frame.background));
            let _ = line.paint(origin, frame.cell.height, TextAlign::Left, None, window, cx);
            paint_decorations(cover, style, window);
        }
        // 固定住的输入区上边：一条线，上面一点阴影，表示上面的内容在它后面滚
        if let Some(top) = frame.fixed_top {
            let y = frame.cell_bounds(top, 0, 1).origin.y;
            let x = bounds.origin.x;
            for (step, alpha) in [(3., 0.05), (2., 0.08), (1., 0.12)] {
                let shade = Bounds::new(point(x, y - px(step)), size(width, px(1.)));
                window.paint_quad(fill(shade, gpui_kit::black().opacity(alpha)));
            }
            window.paint_quad(fill(
                Bounds::new(point(x, y), size(width, px(1.))),
                frame.accents.0,
            ));
        }
    });
}
