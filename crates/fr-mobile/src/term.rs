//! 手机上打开的一个终端：接上 kuaid 里的终端（只看的接法，不改它的大小），输出喂给仿真器
//! （alacritty_terminal，和电脑版同一个库），画面整理成一行行带样式的文字交给界面（[`Screen`]）。
//!
//! 宽度照「谁最后操作按谁的」：打开时照主机上现在的行列数（电脑最后操作过的就是电脑的列数，界面里
//! 横着滑）；手机一输入，先把终端改成手机放得下的行列数再写进去。之后电脑上有人操作改回去了，kuaid
//! 推来的会话列表里行列数变了，这里跟着改（[`Term::follow`]）。
//!
//! 断线重连后按编号重新接上，kuaid 先给一份现在的屏幕；输出处理不过来（`Lagging`）时也这样重接。

use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, TermMode};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Processor, Rgb};
use fr_channel::{Connection, Restore, TermItem};
use fr_core::protocol::{CAP_TERM_WAKE, TermInfo};
use fr_core::term_colors;
use futures::StreamExt as _;

use crate::ssh::runtime;

/// 往回翻最多这么多行（和 kuaid 记的一样多）
const HISTORY: usize = 2000;
/// 画面变了以后最多攒这么久再交给界面
const FRAME: Duration = Duration::from_millis(33);

/// 交给界面的一屏。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Screen {
    /// 终端现在的列数、行数（主机上的）
    pub cols: u16,
    pub rows: u16,
    /// 屏幕上的行，从上到下
    pub lines: Vec<TermLine>,
    /// 光标在第几行第几列；不显示（往回翻着、程序藏了）时行是 -1
    pub cursor_row: i32,
    pub cursor_col: i32,
    /// 往回翻着
    pub scrolled: bool,
    /// 照别人（电脑）的宽度显示，比手机宽：界面里写「N 列（电脑）· 输入后改为手机宽度」
    pub wide: bool,
    /// 休眠了的终端
    pub slept: Option<TermSlept>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TermSlept {
    /// 释放的内存（字节）；量不出来是 0
    pub freed: u64,
    pub waking: bool,
    /// 上次恢复没接上：程序最后的几行输出
    pub failed: Option<String>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TermLine {
    pub runs: Vec<TermRun>,
}

/// 一段样式相同的字。宽字符（中文）单独一段，占两格。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TermRun {
    /// 从第几列起、占几格
    pub col: u16,
    pub cells: u16,
    pub text: String,
    /// ARGB；0 是默认的前景、背景
    pub fg: u32,
    pub bg: u32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub wide: bool,
}

#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum TermPhase {
    /// 正在接上（打开时、断线重连时）
    Connecting,
    Live,
    /// 程序结束了
    Exited,
    /// 接不上：主机没连着，或者终端已经没了
    Lost {
        reason: String,
    },
}

/// 按键栏上的键。
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TermKey {
    Escape,
    Tab,
    BackTab,
    CtrlC,
    Up,
    Down,
    Left,
    Right,
    Enter,
}

#[uniffi::export(with_foreign)]
pub trait TermListener: Send + Sync {
    fn screen_changed(&self, screen: Screen);
    fn phase_changed(&self, phase: TermPhase);
}

/// 只看的接法：仿真器要回给程序的话（问光标位置、颜色）不回，kuaid 也不指望这一头回。
#[derive(Clone, Copy)]
struct Quiet;

impl EventListener for Quiet {
    fn send_event(&self, _: Event) {}
}

/// 几行几列。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Size {
    cols: u16,
    rows: u16,
}

impl Size {
    /// 至少两列一行：仿真器不接受更小的。
    fn new(cols: u16, rows: u16) -> Size {
        Size {
            cols: cols.clamp(2, 1000),
            rows: rows.clamp(1, 500),
        }
    }
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows as usize
    }

    fn screen_lines(&self) -> usize {
        self.rows as usize
    }

    fn columns(&self) -> usize {
        self.cols as usize
    }
}

/// 仿真器和解析器。
struct Emu {
    term: alacritty_terminal::Term<Quiet>,
    parser: Processor,
    restore: Restore,
    size: Size,
}

impl Emu {
    fn new(size: Size) -> Emu {
        let config = Config {
            scrolling_history: HISTORY,
            ..Config::default()
        };
        Emu {
            term: alacritty_terminal::Term::new(config, &size, Quiet),
            parser: Processor::new(),
            restore: Restore::default(),
            size,
        }
    }

    fn feed(&mut self, bytes: &[u8]) {
        self.flush_sync();
        let (term, parser) = (&mut self.term, &mut self.parser);
        self.restore.take(bytes, |part| parser.advance(term, part));
    }

    /// 程序开了「同步刷新」又迟迟不结束：到时间就画出来。
    fn flush_sync(&mut self) {
        let due = self
            .parser
            .sync_timeout()
            .sync_timeout()
            .is_some_and(|deadline| deadline <= std::time::Instant::now());
        if due {
            self.parser.stop_sync(&mut self.term);
        }
    }

    fn resize(&mut self, size: Size) {
        if size != self.size {
            self.size = size;
            self.term.resize(size);
        }
    }
}

/// 终端里的颜色：16 个基本色跟着深浅各一套（和电脑版同一份，[`term_colors`]），256 色和真彩色按标准算。
struct Palette {
    base: &'static [u32; 16],
    fg: u32,
    bg: u32,
}

impl Palette {
    fn new(dark: bool) -> Palette {
        match dark {
            true => Palette {
                base: &term_colors::DARK,
                fg: 0xFFD7DAE0,
                bg: 0xFF121315,
            },
            false => Palette {
                base: &term_colors::LIGHT,
                fg: 0xFF383A42,
                bg: 0xFFFAFBFC,
            },
        }
    }

    /// 换成 ARGB；默认的背景是 None。`overrides` 是程序自己改过的颜色（OSC 4、10、11）。
    fn resolve(
        &self,
        color: Color,
        overrides: &alacritty_terminal::term::color::Colors,
    ) -> Option<u32> {
        let argb = |rgb: Rgb| {
            0xFF00_0000 | u32::from(rgb.r) << 16 | u32::from(rgb.g) << 8 | u32::from(rgb.b)
        };
        match color {
            Color::Spec(rgb) => Some(argb(rgb)),
            Color::Indexed(index) => Some(match overrides[index as usize] {
                Some(rgb) => argb(rgb),
                None => 0xFF00_0000 | term_colors::indexed(self.base, index),
            }),
            Color::Named(name) => {
                if let Some(rgb) = overrides[name] {
                    return Some(argb(rgb));
                }
                use NamedColor::*;
                match name {
                    Background => None,
                    Foreground | BrightForeground | Cursor => Some(self.fg),
                    DimForeground => Some(dim(self.fg)),
                    DimBlack | DimRed | DimGreen | DimYellow | DimBlue | DimMagenta | DimCyan
                    | DimWhite => Some(dim(
                        0xFF00_0000 | self.base[name as usize - DimBlack as usize]
                    )),
                    other => Some(0xFF00_0000 | self.base[(other as usize).min(15)]),
                }
            }
        }
    }
}

/// 暗一档（SGR 2）：淡掉三分之一。
fn dim(argb: u32) -> u32 {
    (argb & 0x00FF_FFFF) | 0xA8 << 24
}

/// 一格的样子（相同的连成一段）。
#[derive(Clone, Copy, PartialEq, Eq)]
struct Style {
    fg: u32,
    bg: u32,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
}

/// 连在一起、样子相同的几格。
#[derive(Clone)]
struct Run {
    col: usize,
    cells: usize,
    style: Style,
    text: String,
    wide: bool,
}

/// 把仿真器现在显示的一屏读出来。
fn snapshot(emu: &Emu, palette: &Palette) -> (Vec<TermLine>, i32, i32, bool) {
    let content = emu.term.renderable_content();
    let offset = content.display_offset as i32;
    let rows = emu.size.rows as usize;
    let mut lines: Vec<Vec<Run>> = vec![Vec::new(); rows];
    for indexed in content.display_iter {
        let cell = indexed.cell;
        if cell
            .flags
            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
        {
            continue;
        }
        let row = (indexed.point.line.0 + offset) as usize;
        if row >= rows {
            continue;
        }
        let col = indexed.point.column.0;
        let mut fg = palette
            .resolve(cell.fg, content.colors)
            .unwrap_or(palette.fg);
        let mut bg = palette.resolve(cell.bg, content.colors);
        if cell.flags.contains(Flags::INVERSE) {
            let old = fg;
            fg = bg.unwrap_or(palette.bg);
            bg = Some(old);
        }
        if cell.flags.contains(Flags::DIM) {
            fg = dim(fg);
        }
        let wide = cell.flags.contains(Flags::WIDE_CHAR);
        let mut text = String::new();
        if cell.flags.contains(Flags::HIDDEN) {
            text.push(' ');
        } else {
            text.push(cell.c);
            if let Some(extra) = cell.zerowidth() {
                text.extend(extra);
            }
        }
        let style = Style {
            fg,
            bg: bg.unwrap_or(0),
            bold: cell.flags.contains(Flags::BOLD),
            italic: cell.flags.contains(Flags::ITALIC),
            underline: cell.flags.intersects(Flags::ALL_UNDERLINES),
            strike: cell.flags.contains(Flags::STRIKEOUT),
        };
        let line = &mut lines[row];
        match line.last_mut() {
            Some(last)
                if !wide && !last.wide && last.style == style && last.col + last.cells == col =>
            {
                last.text.push_str(&text);
                last.cells += 1;
            }
            _ => line.push(Run {
                col,
                cells: if wide { 2 } else { 1 },
                style,
                text,
                wide,
            }),
        }
    }
    let lines = lines
        .into_iter()
        .map(|runs| TermLine {
            runs: runs
                .into_iter()
                // 默认底色的段末尾的空格不用画，只剩空格的整段不要
                .filter_map(|mut run| {
                    let style = run.style;
                    if style.bg == 0 && !style.underline && !style.strike {
                        let kept = run.text.trim_end_matches(' ').len();
                        run.cells -= run.text.len() - kept;
                        run.text.truncate(kept);
                        if run.text.is_empty() {
                            return None;
                        }
                    }
                    Some(run)
                })
                .map(|run| TermRun {
                    col: run.col as u16,
                    cells: run.cells as u16,
                    text: run.text,
                    fg: run.style.fg,
                    bg: run.style.bg,
                    bold: run.style.bold,
                    italic: run.style.italic,
                    underline: run.style.underline,
                    strike: run.style.strike,
                    wide: run.wide,
                })
                .collect(),
        })
        .collect();
    let cursor = content.cursor;
    let shown = cursor.shape != alacritty_terminal::vte::ansi::CursorShape::Hidden && offset == 0;
    let (row, col) = match shown {
        true => (cursor.point.line.0, cursor.point.column.0 as i32),
        false => (-1, 0),
    };
    (lines, row, col, offset > 0)
}

/// 最近一次量的手机上放得下几列几行（高 16 位列、低 16 位行）：新开的终端照它开
static LAST_VIEW: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// 新开终端用的大小：手机上最近一次量的；还没开过终端时 80×30（手机输入时再改）。
pub(crate) fn last_view() -> (u16, u16) {
    let packed = LAST_VIEW.load(std::sync::atomic::Ordering::Relaxed);
    match packed {
        0 => (80, 30),
        packed => ((packed >> 16) as u16, (packed & 0xffff) as u16),
    }
}

/// 一个打开着的终端（界面拿着 [`TermHandle`]，关掉时在 Kotlin 那头 `close()` 放下；核心记着弱引用：重连、列表变了时找得到它）。
pub(crate) struct Shared {
    pub(crate) id: String,
    listener: Arc<dyn TermListener>,
    state: Mutex<State>,
    /// 算好、交给界面在这把锁里一起做：晚算的画面不会被早算的盖掉
    out: Mutex<()>,
}

struct State {
    emu: Emu,
    conn: Option<Arc<Connection>>,
    pump: Option<tokio::task::JoinHandle<()>>,
    /// 手机上放得下几行几列（界面量好告诉这里）
    view: Option<Size>,
    /// 最后操作的是手机：终端是手机的大小
    mine: bool,
    dark: bool,
    slept: Option<TermSlept>,
    phase: TermPhase,
    /// 已经排了一次交画面
    pending: bool,
    /// 上次交给界面的
    last: Option<Screen>,
    /// 接上过几次：旧的收输出任务（换了连接以后晚到的）看到不是自己就不再动画面
    attached: u64,
}

impl Shared {
    /// `info`：会话列表里的这一项（大小、休眠）；不知道是 None。
    pub(crate) fn new(
        id: &str,
        info: Option<&TermInfo>,
        listener: Arc<dyn TermListener>,
    ) -> Arc<Shared> {
        let size = info.map_or(Size::new(80, 24), |info| Size::new(info.cols, info.rows));
        let shared = Arc::new(Shared {
            id: id.to_string(),
            listener,
            state: Mutex::new(State {
                emu: Emu::new(size),
                conn: None,
                pump: None,
                view: None,
                mine: false,
                dark: true,
                slept: None,
                phase: TermPhase::Connecting,
                pending: false,
                last: None,
                attached: 0,
            }),
            out: Mutex::new(()),
        });
        if let Some(info) = info {
            shared.follow(info);
        }
        shared
    }

    fn set_phase(&self, phase: TermPhase) {
        let _out = self.out.lock().unwrap();
        {
            let mut state = self.state.lock().unwrap();
            if state.phase == phase {
                return;
            }
            state.phase = phase.clone();
        }
        self.listener.phase_changed(phase);
    }

    /// 接上（打开时、重连以后、输出跟不上以后）：换一个新的仿真器，kuaid 先给现在的屏幕。
    pub(crate) fn attach(self: &Arc<Self>, conn: Arc<Connection>) {
        let stream = {
            let mut state = self.state.lock().unwrap();
            if let Some(pump) = state.pump.take() {
                pump.abort();
            }
            state.emu = Emu::new(state.emu.size);
            state.conn = Some(conn.clone());
            state.attached += 1;
            (conn.term_view(&self.id), state.attached)
        };
        let (stream, round) = stream;
        self.set_phase(TermPhase::Connecting);
        let weak = Arc::downgrade(self);
        let pump = runtime().spawn(pump(weak, conn, stream, round));
        let mut state = self.state.lock().unwrap();
        if state.attached == round {
            state.pump = Some(pump);
        }
    }

    /// 主机断开了：留着最后的画面，等重连后再接。
    pub(crate) fn detach(&self) {
        {
            let mut state = self.state.lock().unwrap();
            if let Some(pump) = state.pump.take() {
                pump.abort();
            }
            state.conn = None;
            state.attached += 1;
        }
        self.set_phase(TermPhase::Connecting);
    }

    /// 手机开的终端：一开始就照手机的大小（界面量好告诉 [`TermHandle::set_view`] 时改）。
    pub(crate) fn claim(&self) {
        self.state.lock().unwrap().mine = true;
    }

    /// 这一轮接上的还是现在的（不是换下来的旧连接）。
    fn current(&self, round: u64) -> bool {
        self.state.lock().unwrap().attached == round
    }

    /// 会话列表里这一项变了：大小（电脑上有人操作改了）、休眠。
    pub(crate) fn follow(self: &Arc<Self>, info: &TermInfo) {
        {
            let mut state = self.state.lock().unwrap();
            let size = Size::new(info.cols, info.rows);
            if info.cols > 0 && size != state.emu.size {
                state.emu.resize(size);
                state.mine = state.view == Some(size);
            }
            state.slept = info.slept.as_ref().map(|slept| TermSlept {
                freed: slept.freed.unwrap_or_default(),
                waking: slept.waking,
                failed: slept.failed.clone(),
            });
        }
        self.schedule();
    }

    /// 画面变了：攒 [`FRAME`] 再交给界面。
    fn schedule(self: &Arc<Self>) {
        {
            let mut state = self.state.lock().unwrap();
            if state.pending {
                return;
            }
            state.pending = true;
        }
        let weak = Arc::downgrade(self);
        runtime().spawn(async move {
            tokio::time::sleep(FRAME).await;
            if let Some(shared) = weak.upgrade() {
                shared.push();
            }
        });
    }

    fn push(&self) {
        let _out = self.out.lock().unwrap();
        let screen = {
            let mut state = self.state.lock().unwrap();
            state.pending = false;
            state.emu.flush_sync();
            let palette = Palette::new(state.dark);
            let (lines, cursor_row, cursor_col, scrolled) = snapshot(&state.emu, &palette);
            let size = state.emu.size;
            let wide = !state.mine && state.view.is_some_and(|view| view.cols < size.cols);
            let screen = Screen {
                cols: size.cols,
                rows: size.rows,
                lines,
                cursor_row,
                cursor_col,
                scrolled,
                wide,
                slept: state.slept.clone(),
            };
            if state.last.as_ref() == Some(&screen) {
                return;
            }
            state.last = Some(screen.clone());
            screen
        };
        self.listener.screen_changed(screen);
    }

    /// 写进终端：手机还没操作过（或者大小不对）就先改成手机的大小。休眠了的 kuaid 会先接回程序。
    fn input(self: &Arc<Self>, bytes: Vec<u8>) {
        let (conn, resize) = {
            let mut state = self.state.lock().unwrap();
            let Some(conn) = state.conn.clone() else {
                return;
            };
            let mut resize = None;
            if let Some(view) = state.view
                && (!state.mine || state.emu.size != view)
            {
                state.mine = true;
                state.emu.resize(view);
                resize = Some(view);
            }
            state.emu.term.scroll_display(Scroll::Bottom);
            (conn, resize)
        };
        if let Some(size) = resize {
            conn.term_resize(&self.id, size.cols, size.rows);
        }
        conn.term_input(&self.id, bytes);
        self.schedule();
    }
}

/// 界面放下了这个终端（Kotlin 那头 `close()`）：不再收它的输出。
impl Drop for Shared {
    fn drop(&mut self) {
        if let Some(pump) = self.state.get_mut().unwrap().pump.take() {
            pump.abort();
        }
    }
}

/// 收终端的输出，喂给仿真器。断了、程序结束了、换了一轮接法（`round`）就停。
async fn pump(
    weak: Weak<Shared>,
    conn: Arc<Connection>,
    mut stream: fr_channel::TermStream,
    round: u64,
) {
    while let Some(item) = stream.next().await {
        let Some(shared) = weak.upgrade() else {
            return;
        };
        if !shared.current(round) {
            return;
        }
        match item {
            Ok(TermItem::Opened { restore, .. }) => {
                shared.state.lock().unwrap().emu.restore.start(restore);
                shared.set_phase(TermPhase::Live);
            }
            Ok(TermItem::Output(bytes)) => {
                shared.state.lock().unwrap().emu.feed(&bytes);
                shared.schedule();
            }
            Ok(TermItem::Exited(_)) => {
                shared.set_phase(TermPhase::Exited);
                return;
            }
            // 处理不过来，流断了：按编号重新接（kuaid 先给现在的屏幕）
            Ok(TermItem::Lagging) => {
                shared.attach(conn);
                return;
            }
            Ok(_) => {}
            Err(err) => {
                // 连接断了等核心重连后再接；连接好好的是终端没了
                let phase = match conn.is_alive() {
                    true => TermPhase::Lost {
                        reason: format!("{err:#}"),
                    },
                    false => TermPhase::Connecting,
                };
                shared.set_phase(phase);
                return;
            }
        }
    }
}

#[derive(uniffi::Object)]
pub struct TermHandle {
    pub(crate) shared: Arc<Shared>,
}

#[uniffi::export]
impl TermHandle {
    /// 手机上放得下几行几列（界面量好、转屏、键盘弹出时告诉这里）。
    pub fn set_view(&self, cols: u16, rows: u16) {
        LAST_VIEW.store(
            (u32::from(cols) << 16) | u32::from(rows),
            std::sync::atomic::Ordering::Relaxed,
        );
        {
            let mut state = self.shared.state.lock().unwrap();
            let view = Size::new(cols, rows);
            state.view = Some(view);
            // 手机正在用：跟着屏幕改大小
            if state.mine && state.emu.size != view {
                state.emu.resize(view);
                if let Some(conn) = state.conn.clone() {
                    conn.term_resize(&self.shared.id, view.cols, view.rows);
                }
            }
        }
        self.shared.schedule();
    }

    pub fn set_dark(&self, dark: bool) {
        {
            let mut state = self.shared.state.lock().unwrap();
            state.dark = dark;
            state.last = None;
        }
        self.shared.schedule();
    }

    /// 输入框里的一行：写进去再回车。
    pub fn send_line(&self, text: String) {
        let mut bytes = text.into_bytes();
        bytes.push(b'\r');
        self.shared.input(bytes);
    }

    /// 按键栏的键。休眠着时这一下只是恢复，不送给程序：kuaid 只把字、回车当作恢复后要交给程序的输入，
    /// Esc、方向键这些不认。
    pub fn send_key(&self, key: TermKey) {
        let (app, asleep) = {
            let state = self.shared.state.lock().unwrap();
            let asleep = state.slept.as_ref().is_some_and(|slept| !slept.waking);
            (state.emu.term.mode().contains(TermMode::APP_CURSOR), asleep)
        };
        if asleep {
            self.wake();
            return;
        }
        let arrow = |c: char| match app {
            true => format!("\x1bO{c}"),
            false => format!("\x1b[{c}"),
        };
        let bytes = match key {
            TermKey::Escape => "\x1b".to_string(),
            TermKey::Tab => "\t".to_string(),
            TermKey::BackTab => "\x1b[Z".to_string(),
            TermKey::CtrlC => "\x03".to_string(),
            TermKey::Up => arrow('A'),
            TermKey::Down => arrow('B'),
            TermKey::Right => arrow('C'),
            TermKey::Left => arrow('D'),
            TermKey::Enter => "\r".to_string(),
        };
        self.shared.input(bytes.into_bytes());
    }

    /// 恢复休眠的终端（「重试」、休眠时按键）。
    pub fn wake(&self) {
        let (conn, failed) = {
            let state = self.shared.state.lock().unwrap();
            let failed = state
                .slept
                .as_ref()
                .is_some_and(|slept| slept.failed.is_some());
            (state.conn.clone(), failed)
        };
        if let Some(conn) = conn {
            // 没有 `term.wake` 的旧版 kuaid 照它的规矩输入：空的粘贴开始恢复，没接上的按回车重试
            if !conn.can(CAP_TERM_WAKE) {
                let keys: &[u8] = match failed {
                    true => b"\r",
                    false => b"\x1b[200~\x1b[201~",
                };
                conn.term_input(&self.shared.id, keys.to_vec());
                return;
            }
            let (call, id) = (conn.term_wake(&self.shared.id), self.shared.id.clone());
            runtime().spawn(async move {
                if let Err(err) = call.await {
                    log::warn!("{id}：恢复失败：{err:#}");
                }
            });
        }
    }

    /// 往回翻 `lines` 行（正的往上，负的往下）。
    pub fn scroll(&self, lines: i32) {
        self.shared
            .state
            .lock()
            .unwrap()
            .emu
            .term
            .scroll_display(Scroll::Delta(lines));
        self.shared.schedule();
    }
}

#[cfg(test)]
mod tests {
    use super::{Emu, Palette, Size, snapshot};

    #[test]
    fn 画面按样子分段() {
        let mut emu = Emu::new(Size::new(20, 3));
        emu.feed("ab\x1b[31mcd\x1b[0m中e  \x1b[7mx\x1b[0m\r\n".as_bytes());
        let palette = Palette::new(true);
        let (lines, row, col, scrolled) = snapshot(&emu, &palette);
        let runs: Vec<_> = lines[0]
            .runs
            .iter()
            .map(|run| (run.col, run.cells, run.text.as_str(), run.wide))
            .collect();
        assert_eq!(
            runs,
            [
                (0, 2, "ab", false),
                (2, 2, "cd", false),
                (4, 2, "中", true),
                // 段末尾默认底色的空格去掉
                (6, 1, "e", false),
                (9, 1, "x", false),
            ]
        );
        assert_eq!(lines[0].runs[1].fg, 0xFFE06C75);
        // 反色：前景是底色，底色是原来的前景
        assert_eq!(lines[0].runs[4].fg, palette.bg);
        assert_eq!(lines[0].runs[4].bg, palette.fg);
        assert!(lines[1].runs.is_empty());
        assert_eq!((row, col, scrolled), (1, 0, false));
    }
}
