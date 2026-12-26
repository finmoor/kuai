//! 手机上打开的一个终端：接上 kuaid 里的终端（只看的接法），输出喂给仿真器（alacritty_terminal，
//! 和电脑版同一个库），画面整理成一行行带样式的文字交给界面（[`Screen`]）。
//!
//! 宽度照「谁最后操作按谁的」：手机上打开、回到前台、输入、点「改为手机宽度」都算手机操作，终端改成
//! 手机放得下的行列数（接之前先改，kuaid 给的屏幕就是这个大小）。之后电脑上有人操作改回去了，kuaid
//! 推来的会话列表里行列数变了，这里跟着改（[`Shared::follow`]），照电脑的列数显示、界面里横着滑。
//! 在后台不接、不改大小。手机改的大小只在手机看着时有效（`term_hold`）：切走、切到后台、断开后
//! kuaid 改回原来的，程序接着按电脑的宽度输出。
//!
//! 断线重连后按编号重新接上，kuaid 先给一份现在的屏幕；输出处理不过来（`Lagging`）时也这样重接。

use std::borrow::Cow;
use std::ops::RangeInclusive;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, TermMode};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Processor, Rgb};
use anyhow::{Context as _, bail};
use fr_channel::{Connection, Restore, TermItem, UploadItem, UploadSource};
use fr_core::i18n::tr;
use fr_core::link_rule::Rules;
use fr_core::protocol::{CAP_TERM_WAKE, TermInfo, TermSend};
use fr_core::term_link::Target;
use fr_core::{keys, term_colors, term_wrap, tf};
use futures::StreamExt as _;

use crate::app::CoreError;
use crate::offers::RuleLink;
use crate::ssh::runtime;

/// 往回翻最多这么多行（和 kuaid 记的一样多）
const HISTORY: usize = 2000;
/// 画面变了以后最多攒这么久再交给界面
const FRAME: Duration = Duration::from_millis(33);
/// 手机改了大小以后这么久里，会话列表报的别的大小当作改之前发出的，不跟（见 [`Shared::follow`]）
const ASK_GRACE: Duration = Duration::from_secs(3);
/// 手指拖过这么多行，报给程序一格滚轮：Claude Code、OpenCode 一格都翻 3 行，画面正好跟着手指走
const WHEEL_ROWS: i32 = 3;
/// 滚轮隔这么久报一格。Claude Code 隔 75 毫秒以内的算快滚，一格翻十来行，手指划半屏就翻过两屏
/// （2.1.355 上量的）
const WHEEL_EVERY: Duration = Duration::from_millis(100);
/// 快滑时攒着没报的最多这么多格（一屏上下）：手指停了，画面很快也停
const WHEEL_AHEAD: i32 = 10;
/// 发文件时主机正在重连（选文件那一会儿 App 在后台，连接可能断过）：最多等这么久
const SEND_WAIT: Duration = Duration::from_secs(20);

/// 要发给终端里的程序的一个文件：名字和内容。
#[derive(Debug, Clone, uniffi::Record)]
pub struct SendFile {
    pub name: String,
    pub source: SendSource,
}

/// 要发的文件的内容从哪来。
#[derive(Debug, Clone, uniffi::Enum)]
pub enum SendSource {
    /// 已经在内存里的（从相册选的图片，界面转好了格式）
    Bytes { data: Vec<u8> },
    /// 系统给的文件句柄（文件选择器选的，只给句柄不给路径），边读边传。交过来就归核心：发完、
    /// 没发成都由核心关，界面不要再关
    Fd { fd: i32 },
}

impl SendSource {
    /// 变成上传用的来源。句柄在这里就接过来：后面不管传没传，放下时都会关上。
    fn open(self) -> anyhow::Result<UploadSource> {
        match self {
            SendSource::Bytes { data } => Ok(UploadSource::Bytes(data)),
            #[cfg(unix)]
            SendSource::Fd { fd } => {
                use std::os::fd::FromRawFd as _;
                if fd < 0 {
                    bail!(tr("读取文件失败"));
                }
                // SAFETY：界面交过来的是它刚从系统拿到、已经放手的句柄（`detachFd`），只有这里拿着
                Ok(UploadSource::Open(unsafe {
                    std::fs::File::from_raw_fd(fd)
                }))
            }
            #[cfg(not(unix))]
            SendSource::Fd { .. } => bail!(tr("读取文件失败")),
        }
    }
}

/// 发文件的进度（在调 [`TermHandle::send_files`] 的那个线程上调）。
#[uniffi::export(with_foreign)]
pub trait SendListener: Send + Sync {
    /// 第 `index` 个（从 0 起）传了多少字节、一共多少
    fn progress(&self, index: u32, sent: u64, total: u64);
}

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
    /// 照别人（电脑）的宽度显示，比手机宽：界面里写「N 列（电脑）」，给「改为手机宽度」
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
    /// 全屏的 AI 程序存下的只有最后一屏：界面把它存的对话（[`crate::Core::open_term_chat`]）盖在画面上
    pub transcript: bool,
    /// 存下的画面和程序存的对话能切换着看：这个会话选的是看对话时盖上对话
    pub talk_saved: bool,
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
    /// 程序结束了。SSH 终端没连上、连接断了时 `reason` 是 ssh 报的错，`connected` 是断之前连上过
    Exited {
        reason: String,
        connected: bool,
    },
    /// 接不上：主机没连着，或者终端已经没了
    Lost {
        reason: String,
    },
}

impl TermPhase {
    /// 程序结束了，没有要说的原因。
    pub(crate) fn exited() -> Self {
        TermPhase::Exited {
            reason: String::new(),
            connected: false,
        }
    }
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

/// 终端里的颜色：默认的字色、底色和界面的一样（安卓的 `Theme.kt`），16 个基本色跟着深浅各一套（和电脑版同一份，
/// [`term_colors`]），256 色和真彩色按标准算。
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
                fg: 0xFFECEBE7,
                bg: 0xFF171716,
            },
            false => Palette {
                base: &term_colors::LIGHT,
                fg: 0xFF1C1B19,
                bg: 0xFFFBFAF8,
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

/// 终端里长按处认出来的路径或网址，或者插件认的一段字。
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct TermLink {
    /// 路径（照原样，可能是相对的）、网址、那段字
    pub text: String,
    pub url: bool,
    /// 路径后面写的第几行，没写是 0
    pub line: u32,
    /// 插件认的，点了交给插件；别的是 None
    pub rule: Option<RuleLink>,
}

impl TermLink {
    /// `machine` 是哪台主机。
    pub(crate) fn of(target: &Target, machine: &str) -> TermLink {
        match target {
            Target::Url(url) | Target::Rule { url: Some(url), .. } => TermLink {
                text: url.clone(),
                url: true,
                ..TermLink::default()
            },
            Target::Path { path, line, .. } => TermLink {
                text: path.clone(),
                line: line.unwrap_or_default(),
                ..TermLink::default()
            },
            Target::Rule { link, text, .. } => TermLink {
                text: text.clone(),
                rule: Some(RuleLink::new(machine, text.clone(), link.clone())),
                ..TermLink::default()
            },
        }
    }
}

/// 长按处可能的几种认法，按先后：路径在不在要问主机，不在的看下一个（[`crate::app::Core::pick_link`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct TermSpot {
    pub links: Vec<TermLink>,
    /// 不问、问不到时用的那个
    pub best: Option<TermLink>,
}

/// 终端的画面，连同往回翻的记录，给 [`term_wrap`] 认链接用。
struct Rows<'a>(&'a alacritty_terminal::Term<Quiet>);

impl term_wrap::Screen for Rows<'_> {
    fn cols(&self) -> usize {
        self.0.grid().columns()
    }

    fn rows(&self) -> RangeInclusive<i32> {
        let grid = self.0.grid();
        grid.topmost_line().0..=grid.bottommost_line().0
    }

    fn line(&self, row: i32) -> Cow<'_, term_wrap::Line> {
        let line = &self.0.grid()[Line(row)];
        let spacer = Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER;
        let cells = (0..self.cols()).map(|col| (col, &line[Column(col)]));
        Cow::Owned(term_wrap::Line {
            wraps: line[Column(self.cols() - 1)]
                .flags
                .contains(Flags::WRAPLINE),
            cells: cells
                .filter(|(_, cell)| !cell.flags.intersects(spacer))
                .map(|(col, cell)| term_wrap::Cell {
                    ch: cell.c,
                    row,
                    col,
                    wide: cell.flags.contains(Flags::WIDE_CHAR),
                })
                .collect(),
        })
    }
}

/// [`TermHandle::link_at`]：屏幕上 `row` 行（显示着的那一屏）`col` 列上的路径、网址。
/// 插件加的照 `rules`，`machine` 是哪台主机。
fn spot_at(
    term: &alacritty_terminal::Term<Quiet>,
    row: i32,
    col: usize,
    rules: &Rules,
    machine: &str,
) -> TermSpot {
    let line = row - term.grid().display_offset() as i32;
    let found = term_wrap::links_at(&Rows(term), line, col, rules);
    let mut links: Vec<TermLink> = Vec::new();
    for one in &found {
        let link = TermLink::of(&one.target, machine);
        if !links.contains(&link) {
            links.push(link);
        }
    }
    let best = term_wrap::best(&found).map(|one| TermLink::of(&one.target, machine));
    TermSpot { links, best }
}

/// 最近一次量的手机上放得下几列几行（高 16 位列、低 16 位行）：新开的终端照它开
static LAST_VIEW: AtomicU32 = AtomicU32::new(0);

/// App 在前台（[`crate::app::Core::set_foreground`] 设）：在后台不接终端、不改大小
static FOREGROUND: AtomicBool = AtomicBool::new(true);

/// 新开终端用的大小：手机上最近一次量的；还没开过终端时 80×30（打开时再改）。
pub(crate) fn last_view() -> (u16, u16) {
    let packed = LAST_VIEW.load(Ordering::Relaxed);
    match packed {
        0 => (80, 30),
        packed => ((packed >> 16) as u16, (packed & 0xffff) as u16),
    }
}

pub(crate) fn set_foreground(on: bool) {
    FOREGROUND.store(on, Ordering::Relaxed);
}

/// App 在前台。
pub(crate) fn foreground() -> bool {
    FOREGROUND.load(Ordering::Relaxed)
}

/// 一个打开着的终端（界面拿着 [`TermHandle`]，关掉时在 Kotlin 那头 `close()` 放下；核心记着弱引用：重连、列表变了时找得到它）。
pub(crate) struct Shared {
    pub(crate) id: String,
    listener: Arc<dyn TermListener>,
    state: Mutex<State>,
    /// 算好、交给界面在这把锁里一起做：晚算的画面不会被早算的盖掉
    out: Mutex<()>,
    /// 发了几批文件、取消过几次：正在传的那一批看到数变了就停（见 [`Shared::send_files`]）
    sends: AtomicU64,
}

struct State {
    emu: Emu,
    conn: Option<Arc<Connection>>,
    pump: Option<tokio::task::JoinHandle<()>>,
    /// 手机上放得下几行几列（界面量好告诉这里）
    view: Option<Size>,
    /// 最后操作的是手机：终端是手机的大小
    mine: bool,
    /// 有连接、还没接：在后台，或者要照手机的大小接、界面还没量好（见 [`Shared::attach`]）
    waiting: bool,
    /// 手机最近一次要的大小、什么时候要的（见 [`Shared::follow`]）
    asked: Option<(Size, Instant)>,
    dark: bool,
    slept: Option<TermSlept>,
    phase: TermPhase,
    /// 已经排了一次交画面
    pending: bool,
    /// 上次交给界面的
    last: Option<Screen>,
    /// 接上过几次：旧的收输出任务（换了连接以后晚到的）看到不是自己就不再动画面
    attached: u64,
    /// 只看的一屏（[`Shared::still`]）：不接连接，大小不跟手机
    still: bool,
    wheel: Wheel,
    /// 认插件加的链接用：哪台主机，里面是哪家程序（编号，没有是空的），仓库的网页首页
    machine: String,
    program: String,
    web: String,
}

impl State {
    /// 往回翻要报给程序滚轮：它占着整屏（没有可以往回翻的输出）、要了鼠标。程序不在了（结束、休眠、
    /// 连接断了）的不算，画面上留着的模式是原来的。
    fn takes_wheel(&self) -> bool {
        let mode = self.emu.term.mode();
        self.live() && mode.contains(TermMode::ALT_SCREEN) && mode.intersects(TermMode::MOUSE_MODE)
    }

    fn live(&self) -> bool {
        self.phase == TermPhase::Live && self.slept.is_none()
    }
}

/// 占整屏的程序里往回翻：手指拖过的行数攒成一格一格的滚轮，匀着报给它（见 [`Shared::roll`]）。
/// 行数、格数正的都是往上翻。
#[derive(Default)]
struct Wheel {
    /// 还不够一格的行数
    rest: i32,
    /// 还没报的格数
    steps: i32,
    /// 手指按下的是第几行第几列：程序滚那一块
    at: (u32, u32),
    /// 正在报
    rolling: bool,
}

impl Wheel {
    /// 手指又拖过 `lines` 行。换了方向，原来攒着的就不要了。
    fn drag(&mut self, lines: i32, at: (u32, u32)) {
        self.at = at;
        if lines.signum() * self.steps.signum() < 0 {
            self.steps = 0;
        }
        self.rest += lines;
        let steps = self.steps + self.rest / WHEEL_ROWS;
        self.steps = steps.clamp(-WHEEL_AHEAD, WHEEL_AHEAD);
        self.rest %= WHEEL_ROWS;
    }

    /// 取一格，编成写给程序的字节；没有了是 None。
    fn next(&mut self, mode: TermMode) -> Option<Vec<u8>> {
        if self.steps == 0 {
            return None;
        }
        let up = self.steps > 0;
        self.steps -= self.steps.signum();
        let (row, col) = (self.at.0 as usize, self.at.1 as usize);
        let (sgr, utf8) = (
            mode.contains(TermMode::SGR_MOUSE),
            mode.contains(TermMode::UTF8_MOUSE),
        );
        keys::wheel_report(up, col, row, 0, sgr, utf8)
    }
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
                waiting: false,
                asked: None,
                dark: true,
                slept: None,
                phase: TermPhase::Connecting,
                pending: false,
                last: None,
                attached: 0,
                still: false,
                wheel: Wheel::default(),
                machine: String::new(),
                program: String::new(),
                web: String::new(),
            }),
            out: Mutex::new(()),
            sends: AtomicU64::new(0),
        });
        if let Some(info) = info {
            shared.follow(info);
        }
        shared
    }

    /// 只看的一屏：定时任务结束时存下的画面（`bytes`，`cols`×`rows`）。不接连接，输入、改大小都不管。
    pub(crate) fn still(
        id: &str,
        cols: u16,
        rows: u16,
        bytes: &[u8],
        listener: Arc<dyn TermListener>,
    ) -> Arc<Shared> {
        let shared = Shared::new(id, None, listener);
        {
            let mut state = shared.state.lock().unwrap();
            state.still = true;
            state.emu = Emu::new(Size::new(cols, rows));
            state.emu.feed(bytes);
        }
        shared.set_phase(TermPhase::exited());
        shared.schedule();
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
    ///
    /// `take`：打开、重连时手机可以定大小。手机占着大小的先把终端改成手机的大小再接，给的屏幕就是
    /// 这个大小；还不知道手机放得下多少的等界面量好（[`TermHandle::set_view`]）再接。在后台先不接：
    /// 不改电脑上正在用的终端的大小，也不白收输出，回到前台（[`Shared::take`]）再接。
    pub(crate) fn attach(self: &Arc<Self>, conn: Arc<Connection>, take: bool) {
        let stream = {
            let mut state = self.state.lock().unwrap();
            if let Some(pump) = state.pump.take() {
                pump.abort();
            }
            state.conn = Some(conn.clone());
            state.machine = conn.hello.machine.clone();
            state.attached += 1;
            let unknown = state.mine && state.view.is_none();
            state.waiting = take && (!FOREGROUND.load(Ordering::Relaxed) || unknown);
            match state.waiting {
                true => None,
                false => {
                    let mut size = state.emu.size;
                    if let Some(view) = state.view.filter(|_| take && state.mine) {
                        conn.term_hold(&self.id, view.cols, view.rows);
                        state.asked = Some((view, Instant::now()));
                        size = view;
                    }
                    state.emu = Emu::new(size);
                    Some((conn.term_view(&self.id), state.attached))
                }
            }
        };
        self.set_phase(TermPhase::Connecting);
        self.ask_web();
        let Some((stream, round)) = stream else {
            return;
        };
        let weak = Arc::downgrade(self);
        let pump = runtime().spawn(pump(weak, conn, stream, round));
        let mut state = self.state.lock().unwrap();
        if state.attached == round {
            state.pump = Some(pump);
        }
    }

    /// 切到后台：不再收输出（留着最后的画面），回到前台（[`Shared::take`]）再接。
    pub(crate) fn pause(&self) {
        let mut state = self.state.lock().unwrap();
        if state.still || state.waiting || state.conn.is_none() {
            return;
        }
        if let Some(pump) = state.pump.take() {
            pump.abort();
        }
        state.waiting = true;
        state.attached += 1;
    }

    /// 主机断开了：留着最后的画面，等重连后再接。
    pub(crate) fn detach(&self) {
        {
            let mut state = self.state.lock().unwrap();
            if let Some(pump) = state.pump.take() {
                pump.abort();
            }
            state.conn = None;
            state.waiting = false;
            state.attached += 1;
        }
        self.set_phase(TermPhase::Connecting);
    }

    /// 手机上打开的：照手机的大小接（界面量好告诉 [`TermHandle::set_view`] 时接）。
    pub(crate) fn claim(&self) {
        self.state.lock().unwrap().mine = true;
    }

    /// 手机操作了（回到前台、点「改为手机宽度」）：终端改成手机的大小，还没接的现在接。
    pub(crate) fn take(self: &Arc<Self>) {
        let waiting = {
            let mut state = self.state.lock().unwrap();
            if state.still {
                return;
            }
            state.mine = true;
            match state.waiting {
                true => state.conn.clone(),
                false => {
                    state.fit(&self.id);
                    None
                }
            }
        };
        match waiting {
            Some(conn) => self.attach(conn, true),
            None => self.schedule(),
        }
    }

    /// 这一轮接上的还是现在的（不是换下来的旧连接）。
    fn current(&self, round: u64) -> bool {
        self.state.lock().unwrap().attached == round
    }

    /// 会话列表里这一项变了：大小（电脑上有人操作改了）、休眠。手机刚改了大小、kuaid 还没报上来时，
    /// 之前发出的列表里还是原来的大小：报上来以前（最多 [`ASK_GRACE`]）别的大小不跟，不然画面在
    /// 两个宽度之间跳一下。
    pub(crate) fn follow(self: &Arc<Self>, info: &TermInfo) {
        {
            let mut state = self.state.lock().unwrap();
            let size = Size::new(info.cols, info.rows);
            let stale = match state.asked {
                Some((asked, at)) if asked != size && at.elapsed() < ASK_GRACE => true,
                Some(_) => {
                    state.asked = None;
                    false
                }
                None => false,
            };
            if info.cols > 0 && size != state.emu.size && !stale {
                state.emu.resize(size);
                // 手机还没量好（刚打开，列表比界面先到）时不算电脑占着：量好后照手机的大小接
                if state.view.is_some() {
                    state.mine = state.view == Some(size);
                }
            }
            let talk = info.talk.as_ref();
            state.program = talk.map_or(String::new(), |talk| talk.agent.id.to_string());
            state.slept = info.slept.as_ref().map(|slept| TermSlept {
                freed: slept.freed.unwrap_or_default(),
                waking: slept.waking,
                failed: slept.failed.clone(),
                transcript: slept.transcript(false).is_some(),
                talk_saved: slept.switches(),
            });
        }
        self.schedule();
    }

    /// 只看的一屏（[`Self::still`]）里也认插件加的链接：在主机 `conn` 上，里面是哪家程序，在哪个仓库。
    pub(crate) fn link_as(self: &Arc<Self>, conn: Arc<Connection>, program: &str, repo: &str) {
        {
            let mut state = self.state.lock().unwrap();
            state.machine = conn.hello.machine.clone();
            state.program = fr_core::program::Program::by_bin(program)
                .map_or(String::new(), |program| program.id.to_string());
        }
        self.find_web(conn, repo.to_string());
    }

    /// 插件加的链接里用得到仓库的网页首页的，问主机。接上时、插件变了时。
    pub(crate) fn ask_web(self: &Arc<Self>) {
        if let Some(conn) = self.state.lock().unwrap().conn.clone() {
            self.find_web(conn, String::new());
        }
    }

    fn find_web(self: &Arc<Self>, conn: Arc<Connection>, repo: String) {
        let (weak, session) = (Arc::downgrade(self), self.id.clone());
        runtime().spawn(async move {
            let web = crate::offers::link_web(conn, session, repo).await;
            if let Some(shared) = weak.upgrade() {
                shared.state.lock().unwrap().web = web;
            }
        });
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
            let wide =
                !state.still && !state.mine && state.view.is_some_and(|view| view.cols < size.cols);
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

    /// 写进终端。休眠了的 kuaid 会先接回程序。
    fn input(self: &Arc<Self>, bytes: Vec<u8>) {
        if let Some(conn) = self.touch() {
            conn.term_input(&self.id, bytes);
        }
    }

    /// 要往终端里写了：电脑上操作过（或者大小不对）就先改成手机的大小，画面回到最底下。没有连接的是 None。
    fn touch(self: &Arc<Self>) -> Option<Arc<Connection>> {
        let conn = {
            let mut state = self.state.lock().unwrap();
            let conn = state.conn.clone()?;
            state.mine = true;
            state.fit(&self.id);
            state.emu.term.scroll_display(Scroll::Bottom);
            conn
        };
        self.schedule();
        Some(conn)
    }

    /// 把攒着的滚轮报给程序：先报一格，之后隔 [`WHEEL_EVERY`] 一格，报完为止。只是看，不算在手机上
    /// 操作（见 [`Shared::input`]），不改终端的大小。
    fn roll(self: &Arc<Self>) {
        let shared = self.clone();
        runtime().spawn(async move {
            loop {
                let (conn, bytes) = {
                    let mut state = shared.state.lock().unwrap();
                    let mode = *state.emu.term.mode();
                    let next = match state.takes_wheel() {
                        true => state.wheel.next(mode),
                        false => None,
                    };
                    let Some(both) = state.conn.clone().zip(next) else {
                        state.wheel.steps = 0;
                        state.wheel.rolling = false;
                        return;
                    };
                    both
                };
                conn.term_input(&shared.id, bytes);
                tokio::time::sleep(WHEEL_EVERY).await;
            }
        });
    }

    /// 把文件发给终端里的程序：传到会话所在的主机（kuaid 放在 `~/.kuai/drop/` 下），再把主机上的路径
    /// 贴进终端，和电脑上往终端里拖文件一样（`fr-term` 的 `attach.rs`）。传完才返回。中途有一个没传上去
    /// 就停：传上去了的照样贴，返回那一个的错。取消了（[`TermHandle::cancel_send`]）什么都不贴。
    fn send_files(
        self: &Arc<Self>,
        files: Vec<SendFile>,
        listener: &dyn SendListener,
    ) -> anyhow::Result<()> {
        let round = self.sends.fetch_add(1, Ordering::Relaxed) + 1;
        let cancelled = || self.sends.load(Ordering::Relaxed) != round;
        // 先把句柄都接过来：下面哪一步不往下走了，没传的也会关上
        let files: Vec<(String, anyhow::Result<UploadSource>)> = (files.into_iter())
            .map(|file| (file.name, file.source.open()))
            .collect();
        let conn = self.conn_for_send(&cancelled)?;
        let mut paths = Vec::new();
        let mut failed = None;
        for (index, (name, source)) in files.into_iter().enumerate() {
            let source = match source {
                Ok(source) => source,
                Err(err) => {
                    let err = format!("{err:#}");
                    failed = Some(tf!("{name} 上传失败：{err}", name, err));
                    break;
                }
            };
            let mut stream = conn.upload(&name, source);
            let mut path = None;
            // 上传在它自己的线程上做，这里只是等它报进度
            while let Some(item) = futures::executor::block_on(stream.next()) {
                // 取消了：放下这条流，上传的线程发现没人等了就停，让 kuaid 删掉收到的那一半
                if cancelled() {
                    return Ok(());
                }
                match item {
                    Ok(UploadItem::Progress { sent, total }) => {
                        listener.progress(index as u32, sent, total);
                    }
                    Ok(UploadItem::Done(remote)) => path = Some(remote),
                    Err(err) => {
                        let err = format!("{err:#}");
                        failed = Some(tf!("{name} 上传失败：{err}", name, err));
                    }
                }
            }
            match path {
                Some(path) => paths.push(path),
                None => {
                    failed.get_or_insert_with(|| tf!("{name} 上传失败：主机连接中断", name));
                    break;
                }
            }
        }
        if cancelled() {
            return Ok(());
        }
        let pasted = self.paste_paths(&conn, &paths);
        match failed {
            Some(failed) => bail!(failed),
            None => pasted,
        }
    }

    /// 发文件用的连接。主机正在重连就等一会儿（[`SEND_WAIT`]）；终端已经结束、休眠着的不发。
    fn conn_for_send(&self, cancelled: &dyn Fn() -> bool) -> anyhow::Result<Arc<Connection>> {
        let begun = Instant::now();
        loop {
            {
                let state = self.state.lock().unwrap();
                if state.still
                    || matches!(
                        state.phase,
                        TermPhase::Exited { .. } | TermPhase::Lost { .. }
                    )
                {
                    bail!(tr("终端未运行，无法发送。"));
                }
                if state.slept.is_some() {
                    bail!(tr("会话已休眠，恢复后才能发送文件。"));
                }
                if let Some(conn) = state.conn.clone() {
                    return Ok(conn);
                }
            }
            if cancelled() || begun.elapsed() > SEND_WAIT {
                bail!(tr("主机未连接"));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// 把主机上的几个路径贴给程序。名字里有控制字符（换行这些）的不贴：怎么加引号都可能被 shell 当成别的。
    fn paste_paths(self: &Arc<Self>, conn: &Connection, paths: &[String]) -> anyhow::Result<()> {
        let usable: Vec<String> = (paths.iter())
            .filter(|path| !path.chars().any(char::is_control))
            .cloned()
            .collect();
        if usable.is_empty() {
            match paths.is_empty() {
                true => return Ok(()),
                false => bail!(tr("已跳过名称含控制字符的文件。")),
            }
        }
        let bracketed = {
            let state = self.state.lock().unwrap();
            // 传的这一会儿休眠了、结束了：贴不进去，说一声，不悄悄丢掉
            if state.slept.is_some() {
                bail!(tr("会话已休眠，未粘贴文件路径。"));
            }
            if matches!(
                state.phase,
                TermPhase::Exited { .. } | TermPhase::Lost { .. }
            ) {
                bail!(tr("终端未运行，无法发送。"));
            }
            state.conn.as_ref().context(tr("主机未连接"))?;
            state.emu.term.mode().contains(TermMode::BRACKETED_PASTE)
        };
        let windows = conn.hello.os == "windows";
        self.input(fr_core::keys::paste_paths(&usable, bracketed, windows));
        if usable.len() != paths.len() {
            bail!(tr("已跳过名称含控制字符的文件。"));
        }
        Ok(())
    }
}

impl State {
    /// 手机占着大小：仿真器改成手机放得下的大小，接着的话告诉 kuaid（里面的程序按新的大小重画）。
    fn fit(&mut self, id: &str) {
        let Some(view) = self.view.filter(|view| self.mine && *view != self.emu.size) else {
            return;
        };
        self.emu.resize(view);
        if let Some(conn) = &self.conn {
            conn.term_hold(id, view.cols, view.rows);
            self.asked = Some((view, Instant::now()));
        }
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
    // SSH 终端结束前 kuaid 发的最后一次简报：怎么断的
    let mut ssh_end = (String::new(), false);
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
            Ok(TermItem::Ssh(brief)) => {
                ssh_end = (brief.reason.unwrap_or_default(), brief.connected);
            }
            Ok(TermItem::Output(bytes)) => {
                shared.state.lock().unwrap().emu.feed(&bytes);
                shared.schedule();
            }
            Ok(TermItem::Exited(_)) => {
                let (reason, connected) = ssh_end;
                shared.set_phase(TermPhase::Exited { reason, connected });
                return;
            }
            // 处理不过来，流断了：按编号重新接（kuaid 先给现在的屏幕）
            Ok(TermItem::Lagging) => {
                shared.attach(conn, false);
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
    /// 手机上放得下几行几列（界面量好、转屏、键盘弹出时告诉这里）。等着量好再接的现在接。
    pub fn set_view(&self, cols: u16, rows: u16) {
        LAST_VIEW.store((u32::from(cols) << 16) | u32::from(rows), Ordering::Relaxed);
        let waiting = {
            let mut state = self.shared.state.lock().unwrap();
            state.view = Some(Size::new(cols, rows));
            match state.waiting {
                true => state.conn.clone(),
                // 手机正在用：跟着屏幕改大小
                false => {
                    state.fit(&self.shared.id);
                    None
                }
            }
        };
        match waiting {
            Some(conn) => self.shared.attach(conn, true),
            None => self.shared.schedule(),
        }
    }

    /// 「改为手机宽度」：电脑上操作过、照电脑的宽度显示着的改成手机的大小。
    pub fn fit(&self) {
        self.shared.take();
    }

    pub fn set_dark(&self, dark: bool) {
        {
            let mut state = self.shared.state.lock().unwrap();
            state.dark = dark;
            state.last = None;
        }
        self.shared.schedule();
    }

    /// 输入框里的一行：写进去再回车。由 kuaid 来做，它等程序收完字再按回车：和字一起到的，Codex 当成换行。
    pub fn send_line(&self, text: String) {
        let Some(conn) = self.shared.touch() else {
            return;
        };
        let term = self.shared.id.clone();
        let sent = conn.term_send(&TermSend {
            term: term.clone(),
            text,
            paste: true,
            enter: true,
        });
        runtime().spawn(async move {
            if let Err(err) = sent.await {
                log::warn!("{term}：没发出去：{err:#}");
            }
        });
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

    /// 把文件发给终端里的程序（见 [`Shared::send_files`]）：传完、贴好路径才返回，界面在后台线程上调。
    pub fn send_files(
        &self,
        files: Vec<SendFile>,
        listener: Arc<dyn SendListener>,
    ) -> Result<(), CoreError> {
        Ok(self.shared.send_files(files, listener.as_ref())?)
    }

    /// 不发了（点了取消、离开了这个终端）：正在传的停下，传上去了的也不贴。
    pub fn cancel_send(&self) {
        self.shared.sends.fetch_add(1, Ordering::Relaxed);
    }

    /// 屏幕上第 `row` 行、第 `col` 列（显示着的那一屏，从 0 起）是不是在一个路径或网址上（长按弹菜单用）：
    /// 折成几行的接起来再认，规则同电脑版终端（[`term_wrap::links_at`]）。不是是 None。
    pub fn link_at(&self, row: u32, col: u32) -> Option<TermSpot> {
        let state = self.shared.state.lock().unwrap();
        let rules = Rules::of(&state.machine, &state.program, &state.web);
        let term = &state.emu.term;
        let spot = spot_at(term, row as i32, col as usize, &rules, &state.machine);
        (!spot.links.is_empty()).then_some(spot)
    }

    /// 往回翻 `lines` 行（正的往上，负的往下）。占整屏的程序没有可以往回翻的输出，和电脑版终端的滚轮
    /// 一样交给它自己翻：要了鼠标的（全屏的 Claude Code、OpenCode）报滚轮，别的（less）当上下键。
    /// 手指按在显示着的那一屏的第 `row` 行、第 `col` 列（从 0 起）。
    pub fn scroll(&self, lines: i32, row: u32, col: u32) {
        let mut state = self.shared.state.lock().unwrap();
        if state.takes_wheel() {
            state.wheel.drag(lines, (row, col));
            if state.wheel.steps != 0 && !state.wheel.rolling {
                state.wheel.rolling = true;
                drop(state);
                self.shared.roll();
            }
            return;
        }
        let mode = *state.emu.term.mode();
        if state.live() && mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            let key = if lines > 0 { "Up" } else { "Down" };
            let conn = state.conn.clone();
            drop(state);
            if let (Some(conn), Ok(key)) =
                (conn, keys::bytes(key, mode.contains(TermMode::APP_CURSOR)))
            {
                conn.term_input(&self.shared.id, key.repeat(lines.unsigned_abs() as usize));
            }
            return;
        }
        state.emu.term.scroll_display(Scroll::Delta(lines));
        drop(state);
        self.shared.schedule();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use fr_core::link_rule::Rules;
    use fr_core::offers::{Offer, What};
    use fr_core::protocol::TermInfo;

    use super::{
        Emu, Palette, Screen, Scroll, Shared, Size, TermLink, TermListener, TermMode, TermPhase,
        WHEEL_AHEAD, Wheel, snapshot, spot_at,
    };

    struct Blind;

    impl TermListener for Blind {
        fn screen_changed(&self, _: Screen) {}
        fn phase_changed(&self, _: TermPhase) {}
    }

    fn listed(cols: u16, rows: u16) -> TermInfo {
        TermInfo {
            cols,
            rows,
            ..TermInfo::default()
        }
    }

    /// 电脑上操作过的终端（200×50），手机刚改成自己的大小（`asked` 是多久以前要的）。
    fn taken(ago: Duration) -> (Arc<Shared>, Size) {
        let shared = Shared::new("t1", Some(&listed(200, 50)), Arc::new(Blind));
        let phone = Size::new(45, 40);
        {
            let mut state = shared.state.lock().unwrap();
            state.view = Some(phone);
            state.mine = true;
            state.emu.resize(phone);
            state.asked = Some((phone, Instant::now().checked_sub(ago).unwrap()));
        }
        (shared, phone)
    }

    fn size(shared: &Shared) -> (Size, bool) {
        let state = shared.state.lock().unwrap();
        (state.emu.size, state.mine)
    }

    #[test]
    fn 手机改大小前发出的列表不跟() {
        let (shared, phone) = taken(Duration::ZERO);
        shared.follow(&listed(200, 50));
        assert_eq!(size(&shared), (phone, true));
        // kuaid 报上来手机的大小以后，电脑再改回去就跟着变宽
        shared.follow(&listed(45, 40));
        shared.follow(&listed(200, 50));
        assert_eq!(size(&shared), (Size::new(200, 50), false));
    }

    #[test]
    fn 量好之前报来的大小不算电脑占着() {
        // 刚新建的终端（远程页连主机）：界面打开时列表里还没有它，手机认领了、还没量好
        let shared = Shared::new("t1", None, Arc::new(Blind));
        shared.claim();
        shared.follow(&listed(80, 30));
        assert_eq!(size(&shared), (Size::new(80, 30), true));
    }

    #[test]
    fn 迟迟没报上来就照列表() {
        let (shared, _) = taken(Duration::from_secs(4));
        shared.follow(&listed(200, 50));
        assert_eq!(size(&shared), (Size::new(200, 50), false));
    }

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

    /// 长按处的路径、网址：自动折到下一行的接回来认；中文字占两格。
    #[test]
    fn 占整屏的程序里拖动攒成滚轮() {
        let sgr = TermMode::ALT_SCREEN | TermMode::MOUSE_DRAG | TermMode::SGR_MOUSE;
        let mut wheel = Wheel::default();
        let next = |wheel: &mut Wheel| wheel.next(sgr).map(|out| String::from_utf8(out).unwrap());
        // 3 行一格，不够的攒着；报的是手指按下的那一格
        wheel.drag(2, (4, 9));
        assert_eq!(next(&mut wheel), None);
        wheel.drag(2, (4, 9));
        assert_eq!(next(&mut wheel).as_deref(), Some("\x1b[<64;10;5M"));
        assert_eq!(next(&mut wheel), None);
        // 往回拖：攒着没报的不要了
        wheel.drag(9, (4, 9));
        wheel.drag(-4, (4, 9));
        assert_eq!(wheel.steps, -1);
        assert_eq!(next(&mut wheel).as_deref(), Some("\x1b[<65;10;5M"));
        assert_eq!(next(&mut wheel), None);
        // 甩得再快也只多翻一屏上下
        for _ in 0..20 {
            wheel.drag(9, (4, 9));
        }
        assert_eq!(wheel.steps, WHEEL_AHEAD);
    }

    #[test]
    fn 只有占着整屏又要了鼠标的程序收滚轮() {
        let shared = Shared::new("t1", None, Arc::new(Blind));
        let takes = |bytes: &[u8]| {
            let mut state = shared.state.lock().unwrap();
            state.emu.feed(bytes);
            state.takes_wheel()
        };
        // 还没接上的，画面上的模式不算
        assert!(!takes(b"\x1b[?1049h\x1b[?1002h\x1b[?1006h"));
        shared.state.lock().unwrap().phase = TermPhase::Live;
        assert!(takes(b""));
        // less：没要鼠标
        assert!(!takes(b"\x1b[?1002l"));
        // 在主屏上的（fzf）有可以往回翻的输出
        assert!(!takes(b"\x1b[?1049l\x1b[?1002h"));
    }

    #[test]
    fn 长按处的路径和网址() {
        let mut emu = Emu::new(Size::new(20, 6));
        emu.feed("看 docs/design/android/a.html 和\r\nhttp://localhost:5173/x\r\n".as_bytes());
        let at = |row, col| spot_at(&emu.term, row, col, Rules::none(), "").best;
        // 第一行：「看」占两格，路径从第 3 列起，折到第二行
        let path = TermLink {
            text: "docs/design/android/a.html".into(),
            ..TermLink::default()
        };
        assert_eq!(at(0, 5), Some(path.clone()));
        assert_eq!(at(1, 2), Some(path));
        assert_eq!(at(0, 0), None);
        let url = at(2, 3).unwrap();
        assert_eq!(url.text, "http://localhost:5173/x");
        assert!(url.url);
        assert_eq!(at(3, 1).map(|link| link.text), Some(url.text));
        assert_eq!(at(4, 0), None);
    }

    #[test]
    fn 长按处_插件认的() {
        let rule = |id: &str, pattern: &str, url: &str| Offer {
            plugin: "tickets".into(),
            id: id.into(),
            what: What::Link {
                pattern: pattern.into(),
                url: url.into(),
                programs: Vec::new(),
            },
            ..Offer::default()
        };
        let offers = [
            rule("issue", "#([0-9]+)", "{web}/issues/{1}"),
            rule("ticket", "AB-[0-9]+", ""),
        ];
        let mut emu = Emu::new(Size::new(40, 4));
        emu.feed("#12 AB-7 a.rs:9".as_bytes());
        let rules = Rules::new(&offers, "", "https://git.example/a/b");
        let spot = |col| spot_at(&emu.term, 0, col, &rules, "");
        let at = |col| spot(col).best.unwrap();
        // 写了网址的当网址，没写的交给插件
        assert_eq!(at(1).text, "https://git.example/a/b/issues/12");
        assert!(at(1).url);
        let ticket = at(5);
        assert_eq!((ticket.text.as_str(), ticket.url), ("AB-7", false));
        assert_eq!(ticket.rule.unwrap().link, "tickets/ticket");
        assert_eq!((at(10).text.as_str(), at(10).line), ("a.rs", 9));
        assert_eq!(spot(5).links.len(), 1);
        // 叠在路径里的：两种都给，路径不在时才轮到它
        let mut emu = Emu::new(Size::new(40, 4));
        emu.feed("看 src/AB-7.rs".as_bytes());
        let spot = spot_at(&emu.term, 0, 8, &rules, "");
        let texts: Vec<&str> = spot.links.iter().map(|link| link.text.as_str()).collect();
        assert_eq!(texts, ["src/AB-7.rs", "AB-7"]);
        assert_eq!(spot.best.as_ref(), spot.links.first());
    }

    /// 表格的格子里折成几行的路径，长按哪一截都是整条；终端改窄以后表格的一行折成了几行也一样。
    #[test]
    fn 长按处_表格里折成几行的路径() {
        let mut emu = Emu::new(Size::new(44, 6));
        let rows = [
            "├────────────────────────┼──────────────┤",
            "│ (C:/work/kuai/docs/des │ 见 README.md │",
            "│ ign/table-links/protot │              │",
            "│ ype/dir-1.html)        │              │",
            "└────────────────────────┴──────────────┘",
        ];
        emu.feed(rows.join("\r\n").as_bytes());
        let text = |emu: &Emu, row, col| {
            let spot = spot_at(&emu.term, row, col, Rules::none(), "");
            spot.best.map(|link| link.text)
        };
        let path = "C:/work/kuai/docs/design/table-links/prototype/dir-1.html";
        for (row, col) in [(1, 3), (2, 2), (2, 23), (3, 15)] {
            assert_eq!(text(&emu, row, col).as_deref(), Some(path), "{row} {col}");
        }
        assert_eq!(text(&emu, 1, 30).as_deref(), Some("README.md"));
        // 括号、竖线、旁边的空格子
        for (row, col) in [(3, 16), (2, 0), (2, 25), (2, 30)] {
            assert_eq!(text(&emu, row, col), None, "{row} {col}");
        }

        // 20 列：表格的一行折成三行，往回翻着看
        emu.term.resize(Size::new(20, 6));
        emu.term.scroll_display(Scroll::Top);
        let shown: Vec<(i32, usize)> = (0..6)
            .flat_map(|row| (0..20).map(move |col| (row, col)))
            .filter(|(row, col)| text(&emu, *row, *col).as_deref() == Some(path))
            .collect();
        assert_eq!(shown.first(), Some(&(3, 3)));
        assert_eq!(shown.last(), Some(&(4, 3)));
    }
}
