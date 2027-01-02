//! 内置终端：仓库页底下的一块，在仓库目录里开一个 shell。
//!
//! 终端仿真交给 `alacritty_terminal`：解析转义序列、维护字符格子。程序在哪跑：
//!
//! - 开在常驻的 kuaid 里（[`Session::attach`]）：服务器上的仓库是服务器的 kuaid，输出经仓库通道
//!   那条 ssh 连接送过来；本机仓库是这台电脑自己的 kuaid（1.11 起）。我们只管把输出喂给仿真器。
//!   关掉标签页、退出、断线都只是断开，里面的程序接着跑；再打开时接上原来的，kuaid 把屏幕还原出来。
//! - 本机的 kuaid 用不了时的退路（[`Session::spawn`]）：这个库在 Windows 上用 ConPTY 开伪终端，
//!   它的后台线程读程序的输出。程序活在 Kuai 进程里：关掉标签页时视图交给仓库页留着
//!   （见 `repo/terminals.rs`），退出 Kuai 才结束。
//!
//! 这里做三件事：
//!
//! - 画：每帧把格子拍下来（[`paint::snapshot`]），背景一块块填，字按样式连成一段段画。等宽靠
//!   「每个字形固定前进一格」（中文等宽字符是两格），不靠字体自己的宽度，回退字体也对得齐。
//! - 输入：功能键和 Ctrl、Alt 组合在 `keys` 里编码；普通的字和输入法上屏的字由系统经
//!   [`EntityInputHandler`] 送进来。
//! - 生命周期：面板第一次画出来、知道能放几行几列时才启动进程；进程结束后画面留着，
//!   按回车重新启动；这个视图丢弃时，开在 Kuai 进程里的跟着结束，开在 kuaid 里的只是断开。
//!
//! 一个仓库可以开几个终端（仓库页的面板上一个标签一个），各是各的视图。每个终端
//! 在 kuaid 里有自己的会话，名字见 [`session_key`]。
//!
//! 往终端里发图片、文件（粘贴、拖进来、点按钮选）见 [`attach`]：发过去的是文件的路径。
//!
//! 字体、字号、行高、光标、往回翻多少行、选中即复制、右键做什么都可以在设置里改（见 [`prefs`]），
//! 所有终端共用，改了马上生效。
//!
//! 滚动条、往回翻时固定住的输入区、左边的消息刻度见 [`scroll`]。

mod asleep;
mod attach;
mod colors;
mod glyphs;
mod input;
mod keys;
mod launch;
mod links;
mod missing;
mod mouse;
mod paint;
mod prefs;
mod preview;
mod run;
mod scroll;
mod session;
use missing::{MissingTool, Place, missing_tool, not_found_line};
use paint::{CursorDraw, Frame, Run, Style, paint_frame, stands_alone};
use session::{Feed, Geometry, Grid, Link, Proxy, Session, window_size};

pub use asleep::{FRAME, banner as sleep_banner, rising_banner, waking_banner};
pub use attach::{Attachment, Pasted, from_clipboard, placeholder_text};
pub use attach::{Sees, image_bytes, local_paths, uploads};
pub use launch::terminal_launch;
pub use links::{LinkBase, modifiers_changed};
pub use prefs::{font_choices, set_prefs, set_prefs_writer};
pub use preview::preview;

use std::any::Any;
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{
    Column as GridColumn, Line as GridLine, Point as GridPoint, Side as GridSide,
};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::tty::{self, Options, Shell};
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Processor};
use fr_channel::{Connection, Restore, TermItem, TermMark, TermStream, UploadItem};
use fr_core::i18n::tr;
use fr_core::protocol::{SshBrief, TermOpen};
use fr_core::tf;
use futures::channel::mpsc;
use futures::future::LocalBoxFuture;
use futures::{FutureExt as _, StreamExt as _};
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use colors::Palette;
use fr_ui::presets::Start;
use fr_ui::win;
use keys::WheelTarget;

/// 字和面板边缘之间留的空
const PADDING: f32 = 8.;
/// 等代理的提示条（[`TerminalView::render_wait`]）一行时的高度：上下各 4、按钮 20、底边 1
const WAIT_BAR: f32 = 29.;
/// 按终端自己的行列数画（见 [`TerminalView::watch`]）时字最小缩到这么大，再小看不清；还放不下就只
/// 显示左上角那一块
const MIN_WATCH_FONT: f32 = 8.;

/// 新终端等提示符：输出停了这么久再看光标（见 [`TerminalView::run_output`]）
const RUN_QUIET: Duration = Duration::from_millis(300);
/// 新终端等提示符最多等这么久，看不出来也照样输入预设的命令
const RUN_GIVE_UP: Duration = Duration::from_secs(8);

/// 把大小要过来以后，列表报的还是原来的大小时最多等这么久
const CLAIM_WAIT: Duration = Duration::from_secs(5);
/// 输入预设的命令以后看这么久有没有「找不到命令」：Windows PowerShell 5.1 第一次找不到命令时
/// 要先扫一遍模块，十几秒才报
const MISSING_CHECK: Duration = Duration::from_secs(30);

/// 服务器上终端会话的名字里，仓库路径和序号之间的分隔符（路径里不会有的一个控制字符）
const KEY_SEPARATOR: char = '\u{1f}';

/// 请 kuaid 结束一个终端的请求（已经发出去了，等的是它的回答）。
pub type Closing = futures::future::BoxFuture<'static, anyhow::Result<()>>;

/// 仓库的第 `number` 个终端在 kuaid 里的会话名字。第 1 个就是仓库路径（1.5 只有一个终端时
/// 用的就是它，升上来以后接得上），之后的在后面加分隔符和序号。
pub fn session_key(repo: &str, number: u32) -> String {
    match number {
        0 | 1 => repo.to_string(),
        n => format!("{repo}{KEY_SEPARATOR}{n}"),
    }
}

/// 反过来：这个会话是不是这个仓库的终端，是第几个。
///
/// Windows 上的 kuaid 把名字统一成正斜杠、小写（同一个目录有几种写法，见
/// [`fr_core::dir::windows_key`]），所以带盘符的路径按那种写法比。名字那一边也先统一：1.39.0 的
/// 对话会话是原样存的，别的电脑建的和这台的写法不一样。
pub fn session_number(repo: &str, key: &str) -> Option<u32> {
    let windows = repo.as_bytes().get(1) == Some(&b':');
    let (repo, key) = match windows {
        true => (
            Cow::Owned(fr_core::dir::windows_key(repo)),
            Cow::Owned(fr_core::dir::windows_key(key)),
        ),
        false => (Cow::Borrowed(repo), Cow::Borrowed(key)),
    };
    let rest = key.strip_prefix(repo.as_ref())?;
    if rest.is_empty() {
        return Some(1);
    }
    let number: u32 = rest.strip_prefix(KEY_SEPARATOR)?.parse().ok()?;
    (number >= 2).then_some(number)
}

/// 不知道是哪个仓库的终端时，把会话的名字拆成路径和序号（会话页列别处的终端用）。
pub fn split_session_key(key: &str) -> (&str, u32) {
    match key.rsplit_once(KEY_SEPARATOR) {
        Some((path, number)) => match number.parse() {
            Ok(number) if number >= 2 => (path, number),
            _ => (key, 1),
        },
        None => (key, 1),
    }
}

/// 开在 Kuai 进程里的本机程序：这台电脑上的 kuaid 用不了时才用。
pub struct LocalLaunch {
    pub(crate) program: String,
    pub(crate) args: Vec<String>,
    /// 启动时所在的目录；空着用本程序的
    pub(crate) cwd: Option<PathBuf>,
    /// 额外的环境变量
    pub(crate) env: Vec<(String, String)>,
    /// 进程活着的时候要一直留着的东西
    pub(crate) keep: Option<Box<dyn Any>>,
}

/// 终端里要跑什么：开在 kuaid 里的终端，服务器上的或者这台电脑上的。
pub struct Launch {
    /// 等这台服务器（或者这台电脑上的 kuaid）的连接
    pub connect: LocalBoxFuture<'static, Result<Arc<Connection>, SharedString>>,
    /// 终端会话的名字：kuaid 里有同名的就接上，不另开。见 [`session_key`]
    pub key: String,
    /// 在哪个目录里开 shell
    pub cwd: String,
    /// 开哪个 shell（程序和参数）；空着由 kuaid 定。只有 Windows 上的 kuaid 认
    pub shell: Vec<String>,
    /// 这是这台电脑上的终端：kuaid 用不了（找不到、被安全软件拦下）时改为开在 Kuai 进程里
    pub fallback: Option<LocalLaunch>,
    /// 新开的会话里由 kuaid 输入的命令和第一句话（新建会话页写了第一句话的）。这边不再
    /// 自己输入预设的命令
    pub first: Option<fr_core::protocol::TermLaunch>,
    /// 新开的会话开在新建的工作树里（新建会话页选的，kuaid 建好）
    pub worktree: Option<fr_core::worktree::NewWorktree>,
    /// 继续归档的会话：原来为它新建的工作树（删了由 kuaid 照分支建回来）
    pub made: Option<fr_core::worktree::Made>,
    /// 继续归档的会话：归档的编号（kuaid 接上了再删）
    pub archive: Option<String>,
    /// 远程页的终端：不开 shell，由 `connect` 那台电脑的 kuaid 起 ssh 连它保存的主机
    pub ssh: Option<SshLaunch>,
}

/// 远程页的终端要连哪台。
#[derive(Clone)]
pub struct SshLaunch {
    /// 主机的 id（保存在发起连接的那台电脑上）
    pub host: String,
    /// 这边存着的密码、口令（按主机 id，目标和跳板机）；那台电脑自己存着的不用带
    pub secrets: std::collections::BTreeMap<String, String>,
    /// 登录后先进这个目录（没给用主机设置的初始目录）
    pub dir: Option<String>,
}

/// 写进程序的是用户敲的字、粘贴的东西（休眠着时要提示点「继续」），不是鼠标、焦点这些转义序列。
fn typed(bytes: &[u8]) -> bool {
    match bytes.first() {
        Some(0x1b) => bytes.starts_with(b"\x1b[200~"),
        Some(_) => true,
        None => false,
    }
}

fn quoted(program: &str) -> String {
    if program.contains([' ', '\t']) && !program.starts_with('"') {
        format!("\"{program}\"")
    } else {
        program.to_string()
    }
}

/// 启动终端时调用，算出要跑什么；失败时返回给用户看的原因。每次（重新）启动都算一遍。
type Launcher = Box<dyn Fn(&mut App) -> Result<Launch, String>>;

/// 正在把文件发给终端里的程序（服务器上的终端要先把文件传上去）。
struct Sending {
    /// 正在传的那个文件
    name: SharedString,
    /// 第几个、一共几个
    index: usize,
    count: usize,
    /// 服务器已经收到多少、一共多少（字节）
    sent: u64,
    total: u64,
    /// 丢弃就是不传了
    _task: Task<()>,
}

/// 用户往终端里敲的（[`TerminalView::on_typed`] 收到的）。「同时输入」时别的终端按自己的模式再编一遍
/// （[`TerminalView::mirror`]）：括号粘贴、方向键的应用模式各个终端可能不一样，不照搬这边编好的字节。
#[derive(Clone, Debug)]
pub enum Typed {
    /// 粘贴的文字（没包括号粘贴的标记）
    Paste(String),
    /// 按的键（不是普通打字的那些，见 `keys::encode`）
    Key(gpui_kit::Keystroke),
    /// 别的（输入法上屏的字、Ctrl+C、贴的文件路径）：原样写
    Bytes(Vec<u8>),
}

/// 用户敲的另外交给它一份（见 [`TerminalView::on_typed`]）。
pub type TypedHook = Rc<dyn Fn(&Typed, &mut App)>;

/// 从外面拖进来的文件交给它（见 [`TerminalView::on_dropped`]）。
pub type DropHook = Rc<dyn Fn(Vec<PathBuf>, &mut Window, &mut App)>;

pub struct TerminalView {
    /// 按终端自己的行列数画的（见 [`Self::watch`]）没有：它不会自己开、重新开
    launcher: Option<Launcher>,
    /// 接的是别处开着的终端，不改它的大小：它是几行几列就按几行几列画
    watch: Option<Grid>,
    /// 归档存下的画面（[`Self::archived`]）：只能看，底下不说「程序已结束」
    archived: bool,
    session: Option<Session>,
    /// 正在等服务器的连接
    connecting: Option<Task<()>>,
    /// 最近一次画的时候面板能放几行几列（连接好的那一刻按它开）
    fitted: Option<(Grid, Size<Pixels>)>,
    /// 启动不了的原因
    error: Option<SharedString>,
    /// 进程结束了（里面是退出码），画面留着
    exited: Option<Option<i32>>,
    /// 和服务器的连接断了，画面留着；终端里的程序还在服务器上跑
    lost: bool,
    /// 启动时连不上那台电脑（`error` 里写着）：它连上以后自己再开（[`Self::host_back`]）
    unreachable: bool,
    /// 这是 kuaid 里留着的终端（上次没结束），还没接上：也算有东西在跑
    restored: bool,
    /// 第一次接上时按这个编号接（列表里看到的那个会话，见 [`Self::attach_to`]），不按名字开
    attach: Option<String>,
    /// 这是这台电脑上的终端（开在本机的 kuaid 里，或者退回到 Kuai 进程里）：提示里不说「服务器」
    local: bool,
    /// 在本机的 kuaid 里开过（或者本来就是留在那里的）：之后 kuaid 连不上时不能改开在 Kuai 进程里，
    /// 那是另一个新的 shell，原来的还在 kuaid 里跑着
    hosted: bool,
    /// 正在往里发文件
    sending: Option<Sending>,
    /// 要提示一下的话（发不了的原因之类）；再敲键盘就消失
    flash: Option<SharedString>,
    focus: FocusHandle,
    geometry: Rc<Cell<Geometry>>,
    /// 输入法正在组的字，还没上屏
    marked: Option<String>,
    /// 正按着左键拖选
    selecting: bool,
    /// 报给了程序、还按着的鼠标键（左 0、中 1、右 2）：拖动、松开接着报给它（见 [`Self::press_mouse`]）
    mouse_held: Option<u8>,
    /// 上一次报给程序的鼠标在第几列、第几行：在同一格里挪不重复报
    mouse_cell: Option<(usize, usize)>,
    /// 在要了鼠标的程序里按着左键：拖到别的格了没有（拖了就是在程序里选字，见 `program_selected`）
    program_drag: Option<bool>,
    /// 刚在要了鼠标的程序里拖选过，之后没按键、没点：松开时剪贴板里的字（见 `copy_in_program`）
    program_selected: Option<Option<String>>,
    /// 滚轮滚了不到一行的零头
    scroll_rest: f32,
    /// 程序自己设的标题（OSC 0、2）
    title: Option<SharedString>,
    /// 光标该不该闪（设置里开了，或者终端里的程序要它闪；焦点得在这里）：每帧画的时候记下来
    blinking: Rc<Cell<bool>>,
    /// 光标正闪到「灭」的那半拍
    blink_hidden: bool,
    /// 上一次敲键盘的时刻：正打着字的时候光标不闪
    typed_at: Instant,
    /// 焦点在这里（`focus_changed` 里记下：收到输出时没有窗口可问）
    focused: bool,
    /// 焦点进来以后告诉过程序了（`CSI I`，见 [`Self::tell_focus`]）
    focus_told: bool,
    /// 「只看」接着的终端，这边要把大小要过来（见 [`Self::wants_size`]）：往里打了字、点了画面、
    /// 焦点由人放进来、这边的面板改了大小。下一帧看过就放下
    size_wanted: bool,
    /// 下一次焦点进来不算要大小：会话页跟着别处改的大小换上新建的画面时（见 [`Self::follow_size`]）
    follow: bool,
    /// 刚把大小要过来：原来多大、什么时候要的（见 [`Self::fits`]）
    claimed: Cell<Option<(Grid, Instant)>>,
    /// 上一帧这块面板按设置里的字号放得下几行几列
    roomy: Option<Grid>,
    /// 发出去的消息，从早到晚（kuaid 推来的；开在 Kuai 进程里的终端自己记，见 [`scroll`]）
    marks: Vec<TermMark>,
    /// 滚动条、固定的输入区、消息刻度的状态
    scroll: scroll::ScrollUi,
    /// 按住 Ctrl 指着的链接、认路径要的东西（见 [`links`]）
    links: links::LinkUi,
    /// 新开的 shell 里要替用户输入的命令（新建终端时选的预设，见 `presets.rs`）；接上的会话是它开的预设
    run: Option<Start>,
    /// 下一次新开的会话叫什么（重启时留着原来起的名字），开出来时交给 kuaid
    run_name: String,
    /// 正经接着的（会话页、仓库页）：开在哪台电脑（`TermId.machine` 的写法，找它在不在等代理，见
    /// [`Self::proxy_wait`]）
    machine: Option<String>,
    /// 「只看」接着的：它在终端列表里是哪个（找它在不在等代理，见 [`Self::proxy_wait`]）
    listed: Option<crate::term_board::TermId>,
    /// 下一次开出来的是新的会话就输入 `run`：刚建好、重启以后。接上的是已有的会话（重开 Kuai、
    /// 别处开着的）就不输入；断线重连后 kuaid 里那个会话没了、开了个新的也不输入（`npm run deploy`
    /// 这种命令不能自己再跑一遍）
    run_armed: bool,
    /// `run` 交给主机上的 kuaid 输入了（带着第一句话）：这边不输入，只看程序装了没有
    run_remote: bool,
    /// 会话是新开的，`run` 还没输入：等 shell 的提示符出来（见 [`Self::run_output`]）
    run_due: bool,
    /// 有新输出以后等它停下来，再看提示符出来没有
    run_quiet: Option<Task<()>>,
    /// 一直看不出提示符（没有输出、光标停在行首）：到时间照样输入
    run_give_up: Option<Task<()>>,
    /// 刚替用户输入了预设的命令：接下来几秒的输出里看有没有「找不到命令」（见 [`Self::check_missing`]）。
    /// 命令的第一个词、预设的名字、看到什么时候为止
    run_check: Option<(String, String, Instant)>,
    /// 预设的程序在主机上找不到：终端上面一条提示，带安装命令（见 [`missing_tool`]）
    missing: Option<MissingTool>,
    /// 要运行的命令在等代理就绪时每秒重画（等了多久）
    wait_tick: Option<Task<()>>,
    /// 休眠的终端没接上：展开着程序报的（见 [`asleep`]）
    asleep_output: bool,
    /// 休眠着、运行环境的插件不在了：横幅上写缺什么（见 [`asleep`]）
    lacks: Option<(Entity<fr_ui::kinds::Lacks>, Subscription)>,
    /// 休眠的横幅由外面那一层画在画面上方（会话页，见 [`Self::banner_outside`]），这里不画
    banner_outside: bool,
    /// 休眠着、没在恢复：敲的字不送出（点「继续」才恢复，见 [`asleep`]）。每帧画的时候更新
    dormant: Cell<bool>,
    /// 休眠着时敲了字：下一帧提示点「继续」
    blocked: Cell<bool>,
    /// 休眠着时盖在存下的画面上的东西，四边往外多盖多少（见 [`Self::set_cover`]）
    cover: Option<(AnyView, Edges<Pixels>)>,
    /// 远程页的终端：连接中、连不上、断开由外面那一层画（见 [`Self::ssh_state`]），这里不写提示；
    /// 连不上、断开后按 Enter 是重新连接
    ssh: bool,
    /// SSH 会话连到哪一步了（kuaid 推来的最新一份）
    ssh_brief: Option<SshBrief>,
    /// 插件页面里的（[`Self::embed`]）
    embedded: bool,
    /// 用户敲的字另外交给它一份（远程页的「同时输入」）
    typed_hook: Option<TypedHook>,
    /// 从外面拖进来的文件交给它，不贴路径（远程页：传到终端所在的目录）
    drop_hook: Option<DropHook>,
    _blink: Task<()>,
    _subscriptions: Vec<Subscription>,
}

/// 远程页的终端的状态（[`TerminalView::ssh_state`]）。
#[derive(Clone, Debug, PartialEq)]
pub enum SshState {
    /// 还在连：登录上几台了、一共几台（跳板机和目标主机）
    Connecting {
        stage: u32,
        hops: u32,
    },
    Ready,
    /// 没连上：ssh 报的原因，或者够不着发起连接的那台电脑
    Failed(SharedString),
    /// 连上以后断了：ssh 报的原因，没有是空的
    Lost(SharedString),
    /// 远程的 shell 结束了：退出码
    Ended(Option<i32>),
    /// 和发起连接的那台电脑断开了，ssh 还在那台上连着
    Offline,
}

/// 终端要外面那一层做的事。
pub enum TerminalEvent {
    /// 按住 Ctrl 单击了文件、目录：到文件页打开它。`path` 相对仓库根、`/` 分隔，仓库外的是绝对路径；
    /// `at` 是行号、列号（从 1 起）
    OpenFile {
        path: String,
        at: Option<(u32, u32)>,
        dir: bool,
    },
}

impl EventEmitter<TerminalEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TerminalView {
    /// 发出去的第一条消息（消息刻度里最早的那条）；还没发过是 None。「设为定时任务…」拿它当提示词。
    pub fn first_message(&self) -> Option<String> {
        self.marks
            .first()
            .map(|mark| mark.text.trim().to_string())
            .filter(|text| !text.is_empty())
    }

    pub fn new(
        launcher: impl Fn(&mut App) -> Result<Launch, String> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(Some(Box::new(launcher)), window, cx)
    }

    /// 接上 `conn` 那台电脑上编号是 `term` 的终端，它现在是 `cols` 列 `rows` 行（会话页右边的
    /// 画面）。和 [`Self::new`] 的区别：
    ///
    /// - 用「只看」的接法，不改那个终端的大小：按它自己的行列数画，地方不够就把字缩小。它改了大小
    ///   要重新建一个（见 [`Self::size`]）。只看一眼不改大小，是因为一改里面的程序就要重画（Claude
    ///   Code 会把整段对话重画一遍）。焦点进来、开始往里输入以后例外：大小改成这边画面放得下的（见
    ///   [`Self::claim`]），不然窗口变大以后四周一直空着。
    /// - 键盘、输入法、粘贴、鼠标、发文件和平常一样，都写得进去。
    /// - 仿真器要回答程序的话（问光标位置、颜色、终端大小）不发：那些由正经接着它的那一头或者
    ///   kuaid 回答，这里再答就重了。
    /// - 程序结束、连接断了只说一声，不能在这里重新开、重新接。
    pub fn watch(
        conn: &Arc<Connection>,
        id: &crate::term_board::TermId,
        cols: u16,
        rows: u16,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let grid = Grid {
            cols: usize::from(cols).max(2),
            rows: usize::from(rows).max(1),
        };
        let mut this = Self::build(None, window, cx);
        this.watch = Some(grid);
        this.local = conn.local;
        // 每格多大画的时候才知道，这里只有回答程序「终端多大」时用得上，而那个不回答
        let cell = size(px(0.), px(0.));
        this.session = Some(Session::view(conn.clone(), &id.term, grid, cell, cx));
        this.listed = Some(id.clone());
        this
    }

    /// 归档存下的画面（`archive.view`）：按存下时的 `cols` 列 `rows` 行画，能往回翻、选字复制，
    /// 不能输入。
    pub fn archived(
        conn: &Arc<Connection>,
        id: &str,
        cols: u16,
        rows: u16,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let term = format!("{}{id}", fr_core::protocol::ARCHIVE_TERM);
        let stream = conn.archive_view(id);
        Self::saved(conn, stream, term, cols, rows, window, cx)
    }

    /// 一段存下的画面（定时任务一次运行结束时的 `task.screen`）：和 [`Self::archived`] 一样按存下时的
    /// `cols` 列 `rows` 行画、只能看。`key` 是给这个画面起的编号（不是 kuaid 里的会话）。
    pub fn replay(
        conn: &Arc<Connection>,
        key: String,
        dump: Vec<u8>,
        cols: u16,
        rows: u16,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (tx, stream) = TermStream::channel();
        let items = [
            TermItem::Opened {
                term: key.clone(),
                created: false,
                restore: vec![dump.len() as u64],
            },
            TermItem::Output(dump),
            TermItem::Exited(None),
        ];
        for item in items {
            let _ = tx.unbounded_send(Ok(item));
        }
        Self::saved(conn, stream, key, cols, rows, window, cx)
    }

    /// 只能看的存下的画面：按 `cols` 列 `rows` 行把 `stream` 里的输出画出来。
    fn saved(
        conn: &Arc<Connection>,
        stream: TermStream,
        term: String,
        cols: u16,
        rows: u16,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let grid = Grid {
            cols: usize::from(cols).max(2),
            rows: usize::from(rows).max(1),
        };
        let mut this = Self::build(None, window, cx);
        this.watch = Some(grid);
        this.archived = true;
        this.local = conn.local;
        let cell = size(px(0.), px(0.));
        this.session = Some(Session::remote(
            conn.clone(),
            stream,
            Some(term),
            grid,
            cell,
            cx,
        ));
        this
    }

    /// [`Self::watch`] 建的这个画面和终端列表报的大小（`cols` 列 `rows` 行）对得上，不用重建。刚把
    /// 大小要过来（见 [`Self::claim`]）时列表报的可能还是原来的：照旧用着。不然画面拆了重建两遍，开着
    /// 的右键菜单、选着的字都没了。
    pub fn fits(&self, cols: u16, rows: u16) -> bool {
        let told = Grid {
            cols: usize::from(cols).max(2),
            rows: usize::from(rows).max(1),
        };
        if self.watch == Some(told) {
            self.claimed.set(None);
            return true;
        }
        (self.claimed.get()).is_some_and(|(old, at)| old == told && at.elapsed() < CLAIM_WAIT)
    }

    /// 「只看」接着的终端要不要把大小要过来：焦点在这里（正往里输入）、里面的程序还在、这块面板按
    /// 设置里的字号放得下的行列数 `roomy` 和它现在的不一样，而且是这边有了动静（[`Self::size_wanted`]，
    /// 或者窗口在前台时这块面板改了大小）。每帧画之前问一次。
    ///
    /// 只看焦点在不在不行：两台电脑的会话页焦点都停在同一个终端里时（一台的窗口在后面没人用也算），
    /// 一边要过去，另一边的会话页跟着换上新建的画面，焦点在就又要回来，画面一直在两个大小之间跳。
    fn wants_size(&mut self, roomy: Grid, window: &Window) -> bool {
        let resized = self.roomy.replace(roomy).is_some_and(|old| old != roomy);
        let wanted =
            std::mem::take(&mut self.size_wanted) || (resized && window.is_window_active());
        wanted
            && self.watch.is_some_and(|grid| grid != roomy)
            && self.is_alive()
            && self.focus.is_focused(window)
    }

    /// 会话页跟着别处改的大小换上了这个新建的画面，焦点随后挪进来：这一下不算这边要大小，往里打字、
    /// 点画面时再要（见 [`Self::wants_size`]）。
    pub fn follow_size(&mut self) {
        self.follow = true;
    }

    /// 把「只看」接着的终端改成 `grid` 这么大：这里的仿真器跟着改，再告诉 kuaid，里面的程序按新的
    /// 大小重画。之后还是只看的接法（不回答程序的话），只是大小由这边定了：终端列表报上来的大小和
    /// 它一样，会话页不会再重建这个画面。别处的画面（仓库的终端页、别的电脑上的 Kuai）焦点进去时再
    /// 把大小要回去（见 [`Self::focus_changed`]），谁在输入就按谁的大小。
    fn claim(&mut self, grid: Grid, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        // 只在 FR_LOG=1 时打出来：数一数改了几次，看有没有来回改
        log::info!(
            "Requested terminal size {}x{} (previously {}x{})",
            grid.cols,
            grid.rows,
            session.grid.cols,
            session.grid.rows
        );
        let cell = session.cell;
        session.resize(grid, cell);
        self.claimed
            .set(self.watch.map(|old| (old, Instant::now())));
        self.watch = Some(grid);
        cx.notify();
    }

    fn build(launcher: Option<Launcher>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let subscriptions = vec![
            cx.on_focus(&focus, window, |this, window, cx| {
                // 设置里开着：中文输入法切到英文模式，敲命令不会先变成拼音候选（「给i他log」）。
                // 等一下再切：GPUI 画下一帧时才把输入法上下文关联到窗口上（有地方接收文字时才关联），
                // 焦点刚进来就切的话还没有上下文，切了不算数（实测）
                if prefs::get(cx).ime_english
                    && let Some(hwnd) = fr_ui::win::hwnd(window)
                {
                    cx.spawn(async move |_, cx| {
                        cx.background_executor().timer(IME_SWITCH_DELAY).await;
                        fr_ui::win::ime_english(hwnd);
                    })
                    .detach();
                }
                this.focus_changed(true, cx)
            }),
            cx.on_blur(&focus, window, |this, _, cx| this.focus_changed(false, cx)),
            // 终端的设置变了：往回翻的行数、光标的样子交给仿真器，字体、字号重画时就用上了
            cx.observe_global::<prefs::Prefs>(|this, cx| this.prefs_changed(cx)),
        ];
        // 光标闪烁的节拍。不该闪的时候只是空转，不重画
        let blink = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK_INTERVAL).await;
                if this.update(cx, |this, cx| this.blink_tick(cx)).is_err() {
                    break;
                }
            }
        });
        Self {
            launcher,
            watch: None,
            archived: false,
            session: None,
            connecting: None,
            fitted: None,
            error: None,
            exited: None,
            lost: false,
            unreachable: false,
            restored: false,
            attach: None,
            local: false,
            hosted: false,
            sending: None,
            flash: None,
            focus,
            geometry: Rc::default(),
            marked: None,
            selecting: false,
            mouse_held: None,
            mouse_cell: None,
            program_drag: None,
            program_selected: None,
            scroll_rest: 0.,
            title: None,
            blinking: Rc::default(),
            blink_hidden: false,
            typed_at: Instant::now(),
            focused: false,
            focus_told: false,
            size_wanted: false,
            claimed: Cell::default(),
            follow: false,
            roomy: None,
            marks: Vec::new(),
            scroll: scroll::ScrollUi::default(),
            links: links::LinkUi::default(),
            run: None,
            run_armed: false,
            run_remote: false,
            run_due: false,
            run_check: None,
            missing: None,
            run_name: String::new(),
            wait_tick: None,
            asleep_output: false,
            lacks: None,
            banner_outside: false,
            dormant: Cell::new(false),
            blocked: Cell::new(false),
            cover: None,
            machine: None,
            listed: None,
            run_quiet: None,
            run_give_up: None,
            ssh: false,
            ssh_brief: None,
            embedded: false,
            typed_hook: None,
            drop_hook: None,
            _blink: blink,
            _subscriptions: subscriptions,
        }
    }

    fn prefs_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = &self.session {
            session
                .term
                .lock()
                .set_options(prefs::config(&prefs::get(cx)));
        }
        cx.notify();
    }

    /// 每半拍来一次：该闪就把光标亮灭换一下。
    fn blink_tick(&mut self, cx: &mut Context<Self>) {
        let blink = self.blinking.get() && self.typed_at.elapsed() >= BLINK_INTERVAL;
        let hidden = blink && !self.blink_hidden;
        if hidden != self.blink_hidden {
            self.blink_hidden = hidden;
            cx.notify();
        }
    }

    /// 调字号：`step` 是加几号，0 是回到默认。存进设置，所有终端一起变。
    fn zoom(&mut self, step: f32, cx: &mut Context<Self>) {
        use fr_ui::settings::TerminalSettings;
        let mut prefs = prefs::get(cx);
        let size = if step == 0. {
            TerminalSettings::DEFAULT_SIZE
        } else {
            (prefs.font_size + step).clamp(TerminalSettings::MIN_SIZE, TerminalSettings::MAX_SIZE)
        };
        self.flash = Some(tf!("字号 {size}", size = size as u32).into());
        if size != prefs.font_size {
            prefs.font_size = size;
            prefs::write(prefs, cx);
        }
        cx.notify();
    }

    /// 所在的那台电脑（重新）连上了：断开时停下（程序还在 kuaid 里跑）、启动时连不上的，自己接上、
    /// 开起来，和按 Enter 一样（看不见的等画出来时再开）。只看的不管，它的画面由会话页换。
    pub fn host_back(&mut self, cx: &mut Context<Self>) {
        let stopped = (self.lost && self.exited.is_none()) || self.unreachable;
        if stopped && self.connecting.is_none() && self.watch.is_none() && self.launcher.is_some() {
            self.reopen(cx);
        }
    }

    /// SSH 会话最新的状态（连上的时刻、记录输出的文件在里面）。
    pub fn ssh_brief(&self) -> Option<&SshBrief> {
        self.ssh_brief.as_ref()
    }

    /// 用户往这个终端里敲的字（按键、粘贴、输入法）另外交给 `hook` 一份。
    pub fn on_typed(&mut self, hook: TypedHook) {
        self.typed_hook = Some(hook);
    }

    /// 从外面拖进来的文件交给 `hook`，不照平常的发给程序。
    pub fn on_dropped(&mut self, hook: DropHook) {
        self.drop_hook = Some(hook);
    }

    /// 别的终端里敲的照样写进这个终端（「同时输入」），按这个终端自己的模式编（见 [`Typed`]），不再
    /// 交给 [`Self::on_typed`] 的那一头。
    pub fn mirror(&mut self, typed: &Typed, cx: &mut Context<Self>) {
        let Some(bytes) = keys::encode_typed(typed, self.mode()) else {
            return;
        };
        if let Some(session) = &self.session {
            let mut term = session.term.lock();
            term.scroll_display(Scroll::Bottom);
            term.selection = None;
        }
        self.write(bytes);
        cx.notify();
    }

    /// 远程页的终端现在什么样（见 [`SshState`]）。
    pub fn ssh_state(&self) -> SshState {
        let brief = self.ssh_brief.as_ref();
        let connected = brief.is_some_and(|brief| brief.connected);
        let reason = || -> SharedString {
            brief
                .and_then(|brief| brief.reason.clone())
                .unwrap_or_default()
                .into()
        };
        if let Some(error) = &self.error {
            return SshState::Failed(error.clone());
        }
        match self.exited {
            Some(_) if !connected => SshState::Failed(reason()),
            // ssh 自己出的错（退出码 255、被杀掉）才算断线，别的退出码是远程的 shell 的
            Some(code) if brief.is_some_and(|b| b.reason.is_some()) || code.is_none() => {
                SshState::Lost(reason())
            }
            Some(Some(255)) => SshState::Lost(reason()),
            Some(code) => SshState::Ended(code),
            None if self.lost => SshState::Offline,
            None if connected => SshState::Ready,
            None => SshState::Connecting {
                stage: brief.map_or(0, |brief| brief.stage),
                hops: brief.map_or(1, |brief| brief.hops),
            },
        }
    }

    /// 不等画出来就开（「全部连接」开的，留在主机页看不见）：按 80×24 开，画出来时改成面板的大小。
    pub fn start_hidden(&mut self, cx: &mut Context<Self>) {
        if self.session.is_none() && self.error.is_none() && self.connecting.is_none() {
            self.start(Grid { cols: 80, rows: 24 }, size(px(0.), px(0.)), cx);
        }
    }

    /// 远程页的终端：重新连接（连不上、断开以后）。那台电脑上同名的会话还在就是接上它。
    pub fn reconnect(&mut self, cx: &mut Context<Self>) {
        if self.launcher.is_some() {
            self.reopen(cx);
        }
    }

    /// 里面的进程还在跑，而且连着（敲的字它收得到）。
    pub fn is_alive(&self) -> bool {
        self.session.is_some() && self.exited.is_none() && !self.lost
    }

    /// 有东西在跑：本机的进程，或者服务器上的终端（连接断了它也在跑；上次留下、
    /// 这次还没接上的也算）。
    pub fn is_running(&self) -> bool {
        match &self.session {
            Some(_) => self.exited.is_none(),
            None => self.restored && self.error.is_none() && self.exited.is_none(),
        }
    }

    /// 这是 kuaid 里留着的终端，里面的程序还在跑：没接上之前 [`Self::is_running`] 也为真。
    pub fn mark_restored(&mut self) {
        self.restored = true;
        self.hosted = true;
    }

    /// 第一次接上时按 kuaid 给的编号接（`term.attach`），不按名字开。接回列表里看到的终端用：
    /// 它刚在别处结束、列表还没跟上的那一会儿，按名字开就是新开一个 shell；按编号接，不在了就
    /// 接不上（显示已断开），列表跟上以后那一行自己去掉。之后断开重连、重启还是按名字。
    pub fn attach_to(&mut self, term: String) {
        self.attach = Some(term);
    }

    /// 放在插件的页面里：结束了不能在这里重新开，「已结束」由那一页写。
    pub fn embed(&mut self) {
        self.embedded = true;
    }

    /// 里面的程序结束了。
    pub fn has_ended(&self) -> bool {
        self.exited.is_some()
    }

    /// 里面的程序开在 Kuai 进程里：关掉标签页要另外保管，退出 Kuai 它就结束。
    pub fn in_process(&self) -> bool {
        self.session.as_ref().is_some_and(Session::in_process)
    }

    /// 程序设的标题原样（远程页从里面认当前目录）。
    pub fn title(&self) -> Option<SharedString> {
        self.title.clone()
    }

    /// 终端叫什么：程序自己设的标题；从预设开的、标题还是 shell 的，叫预设的名字（见
    /// [`fr_ui::presets::display_name`]）。
    pub fn label(&self) -> Option<SharedString> {
        fr_ui::presets::display_name(self.title.as_deref(), self.run.as_ref())
    }

    /// 开出来的 shell 里替用户输入这条命令、回车（新建终端时选的预设），会话叫 `name`（空的是默认的）。
    /// 接上的是已有的会话就不输入。要在第一次画出来（开始连接）之前调用。
    pub fn run_on_start(&mut self, start: Option<Start>, name: String) {
        self.run_armed = start.is_some();
        self.run = start;
        self.run_name = name;
    }

    /// 开在哪台电脑（`TermId.machine` 的写法）：新开的、接上已有的都要，在等代理时显示提示条。
    pub fn set_machine(&mut self, machine: String) {
        self.machine = Some(machine);
    }

    /// 接上的已有会话是从哪个预设开的（kuaid 记着的）：还不在列表里时叫它的名字，重启时再输入一遍。
    pub fn set_start(&mut self, start: Option<Start>) {
        self.run = start;
    }

    /// 交给 kuaid 输入的 `run`（新开、重启时；接上已有的会话不输入）。命令里还留着仓库变量的（不是
    /// 从 Git 页开的）由 kuaid 照仓库换。
    fn run_launch(&self) -> Option<fr_core::protocol::TermLaunch> {
        let start = self.run.as_ref().filter(|_| self.run_armed)?;
        Some(fr_core::protocol::TermLaunch {
            launch: fr_core::task::Launch {
                command: start.command.clone(),
                prompt: fr_core::task::PromptVia::Paste,
                prompt_flag: String::new(),
                exits: false,
            },
            prompt: String::new(),
            repo_vars: fr_ui::presets::repo_vars_in(&start.command),
        })
    }

    /// 要运行的命令在等主机的代理就绪（主窗口的终端列表里报的）。「只看」接着的按列表里的编号找，
    /// 正经接着的按电脑（[`Self::set_machine`]）和 kuaid 给的编号找。
    fn proxy_wait(&self, cx: &App) -> Option<fr_core::proxy::Wait> {
        let id = self.board_id()?;
        let board = &cx.try_global::<crate::term_board::BoardHandle>()?.0;
        board.read(cx).wait_of(&id).cloned()
    }

    /// 开在的主机设了代理。
    fn proxied(&self, cx: &App) -> bool {
        let board = cx.try_global::<crate::term_board::BoardHandle>();
        (board.zip(self.machine.as_deref()))
            .is_some_and(|(board, machine)| board.0.read(cx).proxied(machine, cx))
    }

    /// 在会话列表里认它用的编号（主机和终端编号）。
    fn board_id(&self) -> Option<crate::term_board::TermId> {
        match (&self.listed, &self.machine) {
            (Some(id), _) => Some(id.clone()),
            (None, Some(machine)) => Some(crate::term_board::TermId {
                machine: machine.clone(),
                term: self.term_id()?,
            }),
            (None, None) => None,
        }
    }

    /// 不再等代理：命令不输入，这个终端只是 shell，不再叫预设的名字（kuaid 也不再记开它的预设）。
    fn cancel_wait(&mut self, cx: &mut Context<Self>) {
        let (Some(conn), Some(term)) = (self.conn(), self.term_id()) else {
            return;
        };
        log::info!("Terminal: stopped waiting for agent");
        let call = conn.cancel_launch(&term);
        cx.spawn(async move |this, cx| {
            let result = call.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(_) => {
                        this.run = None;
                        this.run_check = None;
                    }
                    Err(err) => {
                        let text = tf!("取消失败：{err}", err = format!("{err:#}"));
                        this.flash = Some(text.into());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 已经开始开了（在连、开好了），预设的命令还没输入：这时放掉画面，kuaid 里开好的 shell 就等不到它。
    pub fn run_pending(&self) -> bool {
        self.run_due || (self.run_armed && (self.connecting.is_some() || self.session.is_some()))
    }

    /// 放掉这个画面会丢东西：预设的命令还没输入，或者正在往里传文件（传输归画面管，画面没了传输就停了）。
    pub fn busy(&self) -> bool {
        self.run_pending() || self.sending.is_some()
    }

    /// kuaid 给这个终端的编号：开在 Kuai 进程里的、还没接上的是 None。
    pub fn term_id(&self) -> Option<String> {
        match &self.session.as_ref()?.link {
            Link::Remote { term, .. } => term.borrow().clone(),
            Link::Local { .. } => None,
        }
    }

    /// 还没接上、等着按编号接的那个会话（见 [`Self::attach_to`]）。
    pub fn pending(&self) -> Option<String> {
        self.attach.clone()
    }

    /// 接着的那台电脑的 kuaid 的连接：开在 Kuai 进程里的、还没接上的是 None。
    pub fn conn(&self) -> Option<Arc<Connection>> {
        match &self.session.as_ref()?.link {
            Link::Remote { conn, .. } => Some(conn.clone()),
            Link::Local { .. } => None,
        }
    }

    /// 别处把这个终端重启了（同一个名字，kuaid 里换了一个会话 `term`）：丢掉手上这个已经结束的，
    /// 下一帧按编号接上新的。按名字开的话，新的那个要是也已经没了，就成了自己新开一个 shell。
    pub fn reattach(&mut self, term: String, cx: &mut Context<Self>) {
        if self.launcher.is_some() {
            self.attach = Some(term);
            self.reopen(cx);
        }
    }

    /// 结束里面的进程，重新开一个（下一帧知道大小了再启动），新开的叫 `name`（原来起的名字，空的是
    /// 默认的）。kuaid 里的会话要等它关掉了再开，不然按名字开接上的还是它；`closing` 是调用的另外
    /// 去关的（还没接上的终端 [`Self::kill`] 关不了，见仓库终端页的 `close_unattached`）。关不掉就
    /// 不开，说一声，按 Enter 再试。
    pub fn restart(&mut self, closing: Option<Closing>, name: String, cx: &mut Context<Self>) {
        let closing = self.kill().or(closing);
        self.reopen(cx);
        self.run_name = name;
        // 从预设开的：新开的 shell 里再输入一遍
        self.run_armed = self.run.is_some();
        let Some(closing) = closing else {
            return;
        };
        self.connecting = Some(cx.spawn(async move |this, cx| {
            let closed = closing.await;
            this.update(cx, |this, cx| {
                this.connecting = None;
                if let Err(err) = closed {
                    let err = format!("{err:#}");
                    this.error = Some(tf!("终端重启失败：{err}", err).into());
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// 结束里面的进程。开在 Kuai 进程里的丢掉会话就结束了；开在 kuaid 里的要告诉它，不然接着跑：
    /// 返回这个请求，结果由调用的去等（失败时界面上要说一声）。还没接上的不再按编号接。
    pub fn kill(&mut self) -> Option<Closing> {
        let closing = match &self.session {
            Some(Session {
                link: Link::Remote { conn, term, .. },
                ..
            }) => term.borrow().as_deref().map(|term| conn.term_close(term)),
            _ => None,
        };
        self.session = None;
        self.attach = None;
        self.restored = false;
        self.hosted = false;
        self.sending = None;
        closing
    }

    /// 同 [`Self::kill`]，先请 kuaid 存下（`session.archive`，`name` 是起过的名字）。kuaid
    /// 不支持归档、开在 Kuai 进程里的照 [`Self::kill`]。
    pub fn kill_archived(&mut self, name: &str) -> Option<Closing> {
        let archive = match &self.session {
            Some(Session {
                link: Link::Remote { conn, term, .. },
                ..
            }) => term
                .borrow()
                .as_deref()
                .map(|term| conn.term_archive(term, name)),
            _ => None,
        };
        let Some(archive) = archive else {
            return self.kill();
        };
        self.kill();
        Some(futures::FutureExt::boxed(async move {
            archive.await.map(|_| ())
        }))
    }

    /// 丢掉现在的会话，下一帧重新开：开在 Kuai 进程里的是新的进程；kuaid 里有同名的会话就接上它
    /// （连接断了以后重新接上用的就是这个）。
    fn reopen(&mut self, cx: &mut Context<Self>) {
        self.session = None;
        self.connecting = None;
        self.error = None;
        self.exited = None;
        self.lost = false;
        self.unreachable = false;
        self.title = None;
        self.marked = None;
        self.sending = None;
        self.flash = None;
        cx.notify();
    }

    /// 进程没在跑（或者够不着）时，盖在画面底下的一句话。
    fn notice(&self) -> Option<SharedString> {
        if self.archived {
            return self.flash.clone();
        }
        // 远程页的终端：连接中、连不上、断开由外面那一层画
        if self.ssh {
            return match &self.sending {
                Some(sending) => Some(sending.notice()),
                None => self.flash.clone(),
            };
        }
        if self.embedded && (self.lost || self.exited.is_some()) {
            return self.flash.clone();
        }
        // 只看的不能在这里重新开、重新接，只说一声
        if self.watch.is_some() && (self.lost || self.exited.is_some()) {
            return Some(match self.exited {
                Some(Some(code)) => tf!("退出码 {code}", code = code.to_string()).into(),
                Some(None) => tr("程序已结束").into(),
                None => tr("连接已断开").into(),
            });
        }
        if let Some(error) = &self.error {
            return Some(tf!("{error} 按 Enter 重试。", error).into());
        }
        if self.connecting.is_some() {
            return Some(match self.local {
                true => tr("正在启动终端…").into(),
                false => tr("正在连接主机…").into(),
            });
        }
        if self.lost && self.exited.is_none() {
            return Some(match self.local {
                true => tr("kuaid 连接已断开，程序仍在运行。按 Enter 重新连接。").into(),
                false => tr("主机连接已断开，程序仍在运行。按 Enter 重新连接。").into(),
            });
        }
        match self.exited {
            Some(Some(0) | None) => return Some(tr("程序已结束。按 Enter 重启。").into()),
            Some(Some(code)) => {
                return Some(tf!("退出码 {code}。按 Enter 重启。", code).into());
            }
            None => {}
        }
        // 本机的终端不用传，一闪就过，不说
        if let Some(sending) = &self.sending
            && self.session.as_ref().is_some_and(Session::is_remote)
        {
            return Some(sending.notice());
        }
        self.flash.clone()
    }
}

/// 终端获得焦点后过多久再把输入法切到英文（见 `TerminalView::build` 里的 `on_focus`）
const IME_SWITCH_DELAY: Duration = Duration::from_millis(150);

/// 光标闪烁：亮、灭各这么久
const BLINK_INTERVAL: Duration = Duration::from_millis(530);

/// 终端面板的按键上下文（定义在键位表那边，它也要用）。
pub use fr_ui::keymap::TERMINAL_CONTEXT as KEY_CONTEXT;

#[cfg(test)]
mod tests {
    // 不能 `use super::*`：那样 `#[test]` 会变成界面库里同名的那个宏
    use super::paint::snapshot;
    use super::{
        CursorShape, Feed, Grid, Palette, Processor, Proxy, Term, TermEvent, session_key,
        session_number, typed,
    };
    use std::sync::atomic::Ordering;

    #[test]
    fn 恢复中光标不画_组字和候选框照样有位置_休眠着都没有() {
        assert_eq!(super::paint::cursor_use(true, None), (true, true));
        assert_eq!(super::paint::cursor_use(true, Some(true)), (false, true));
        assert_eq!(super::paint::cursor_use(true, Some(false)), (false, false));
        assert_eq!(super::paint::cursor_use(false, None), (false, false));
    }

    #[test]
    fn 休眠时敲字和粘贴要提示_鼠标焦点的转义不算() {
        assert!(typed(b"a"));
        assert!(typed(b"\r"));
        assert!(typed(b"\x1b[200~/tmp/a.png\x1b[201~"), "括号粘贴");
        assert!(!typed(b"\x1b[I"), "焦点");
        assert!(!typed(b"\x1b[<0;3;4M"), "鼠标");
        assert!(!typed(b""));
    }

    #[test]
    fn 有新内容的唤醒排着的只有一个() {
        let (proxy, mut rx) = Proxy::new();
        for _ in 0..100 {
            assert!(proxy.send(Feed::Term(TermEvent::Wakeup)));
        }
        // 别的事照送
        assert!(proxy.send(Feed::Term(TermEvent::ResetTitle)));
        let mut queued = Vec::new();
        while let Ok(feed) = rx.try_recv() {
            queued.push(feed);
        }
        assert_eq!(queued.len(), 2);
        assert!(matches!(queued[0], Feed::Term(TermEvent::Wakeup)));
        // 界面处理了（放下「排着」）以后再来新内容，再送一个
        proxy.woken.store(false, Ordering::Release);
        assert!(proxy.send(Feed::Term(TermEvent::Wakeup)));
        assert!(proxy.send(Feed::Term(TermEvent::Wakeup)));
        assert!(matches!(rx.try_recv(), Ok(Feed::Term(TermEvent::Wakeup))));
        assert!(rx.try_recv().is_err());
        // 界面那头没了：送不出去
        drop(rx);
        assert!(!proxy.send(Feed::Term(TermEvent::Wakeup)));
        assert!(!proxy.send(Feed::Exited(None)));
    }

    /// 喂一段程序的输出，看光标记在哪、什么形状。
    #[test]
    fn 往回翻的记录里只有空行时不出滚动条() {
        use super::scroll::history_has_text;
        use alacritty_terminal::grid::Dimensions as _;
        let (proxy, _rx) = Proxy::new();
        let grid = Grid { cols: 20, rows: 5 };
        let mut term = Term::new(Default::default(), &grid, proxy);
        let mut parser: Processor = Processor::new();
        assert!(!history_has_text(&term));
        // 光标在最下面一行换两次行：空着的两行滚进了记录
        parser.advance(&mut term, b"\x1b[5;1H\r\n\r\n");
        assert_eq!(term.grid().history_size(), 2);
        assert!(!history_has_text(&term), "只有空行");
        // 最上面一行写了字再滚上去
        parser.advance(&mut term, b"\x1b[1;1Hhello\x1b[5;1H\r\n");
        assert_eq!(term.grid().history_size(), 3);
        assert!(history_has_text(&term));
        // 记录比一屏还长：不一行行看，当有
        parser.advance(&mut term, "\r\n".repeat(20).as_bytes());
        assert!(history_has_text(&term));
    }

    #[test]
    fn 输入区里的字变了不算新输出() {
        use super::scroll::outside_digest;
        use alacritty_terminal::grid::Dimensions as _;
        let (proxy, _rx) = Proxy::new();
        let grid = Grid { cols: 30, rows: 6 };
        let mut term = Term::new(Default::default(), &grid, proxy);
        let mut parser: Processor = Processor::new();
        for n in 1..=10 {
            parser.advance(&mut term, format!("l{n}\r\n").as_bytes());
        }
        parser.advance(&mut term, b"PS C:\\> ");
        let before = outside_digest(&term);
        // 往回翻着打字：程序回显的字在输入区里
        parser.advance(&mut term, b"git sta");
        assert_eq!(outside_digest(&term), before);
        // 打的字长得折到下一行，屏幕往上滚了一行：从输入区往上数还是那几行
        parser.advance(&mut term, "x".repeat(20).as_bytes());
        assert_eq!(term.grid().history_size(), 6);
        assert_eq!(outside_digest(&term), before);
        // 程序真的输出了
        parser.advance(&mut term, b"\r\nclean\r\nPS C:\\> ");
        assert_ne!(outside_digest(&term), before);
    }

    fn cursor_after(output: &[u8]) -> Option<(usize, usize, CursorShape)> {
        let (proxy, _rx) = Proxy::new();
        let grid = Grid { cols: 40, rows: 10 };
        let mut term = Term::new(Default::default(), &grid, proxy);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, output);
        let white = gpui_kit::rgb(0xeeeeee).into();
        let black = gpui_kit::rgb(0x111111).into();
        let palette = Palette::new(white, black, true);
        let (_, _, _, cursor, _) = snapshot(
            &term,
            &palette,
            white,
            super::scroll::Fixed::default(),
            &[],
            &[],
        );
        cursor.map(|cursor| (cursor.row, cursor.col, cursor.shape))
    }

    #[test]
    fn 藏起来的光标也记位置() {
        // Claude Code 把光标藏起来、自己画一个，真光标停在输入的地方。位置要照记：
        // 输入法的候选框、正在组的字都跟着它（以前藏起来就不记，候选框落在别处、拼音不显示）
        let hidden = cursor_after(b"\x1b[?25l\x1b[5;10H");
        assert!(matches!(hidden, Some((4, 9, CursorShape::Hidden))));
        // 再显示出来，位置不变、形状回来
        let shown = cursor_after(b"\x1b[?25l\x1b[5;10H\x1b[?25h");
        assert!(matches!(shown, Some((4, 9, shape)) if shape != CursorShape::Hidden));
        // 备用屏上也一样（Claude Code 用的是备用屏）
        let alt = cursor_after(b"\x1b[?1049h\x1b[?25l\x1b[3;7H");
        assert!(matches!(alt, Some((2, 6, CursorShape::Hidden))));
    }

    /// 喂一段输出，看拍下来的文字段：第几列起、什么字。
    fn runs_of(output: &str) -> Vec<(usize, String)> {
        let (proxy, _rx) = Proxy::new();
        let grid = Grid { cols: 40, rows: 10 };
        let mut term = Term::new(Default::default(), &grid, proxy);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, output.as_bytes());
        let white = gpui_kit::rgb(0xeeeeee).into();
        let black = gpui_kit::rgb(0x111111).into();
        let palette = Palette::new(white, black, true);
        let (_, _, runs, _, _) = snapshot(
            &term,
            &palette,
            white,
            super::scroll::Fixed::default(),
            &[],
            &[],
        );
        runs.into_iter().map(|run| (run.col, run.text)).collect()
    }

    #[test]
    fn 链接折成几截_只在每一截下面画线() {
        use fr_core::term_wrap::Piece;
        let (proxy, _rx) = Proxy::new();
        let grid = Grid { cols: 40, rows: 10 };
        let mut term = Term::new(Default::default(), &grid, proxy);
        let mut parser: Processor = Processor::new();
        parser.advance(
            &mut term,
            "│ docs/design/table-li │ abc │\r\n│ nks/index.html       │ def │".as_bytes(),
        );
        let white = gpui_kit::rgb(0xeeeeee).into();
        let black = gpui_kit::rgb(0x111111).into();
        let palette = Palette::new(white, black, true);
        let fixed = super::scroll::Fixed::default();
        let pieces = [(0, 2, 21), (1, 2, 15)].map(|(row, start, end)| Piece { row, start, end });
        let (.., dashes) = snapshot(&term, &palette, white, fixed, &[], &pieces);
        assert_eq!(dashes, [(0, 2, 20), (1, 2, 14)]);
        let (_, _, runs, _, dashes) = snapshot(&term, &palette, white, fixed, &pieces, &[]);
        assert!(dashes.is_empty());
        let lined: Vec<(usize, usize, &str)> = (runs.iter())
            .filter(|run| run.style.underline)
            .map(|run| (run.row, run.col, run.text.as_str()))
            .collect();
        assert_eq!(
            lined,
            [(0, 2, "docs/design/table-li"), (1, 2, "nks/index.html")]
        );
    }

    #[test]
    fn 标点和符号单独成段() {
        // 两格宽的：汉字连成段，「」，各占自己的格子（有的字体里它们只有半个字宽，连在一段里
        // 后面的字会叠上去）
        let runs = runs_of("写「已停下」，好");
        let expected = [
            (0, "写"),
            (2, "「"),
            (4, "已停下"),
            (10, "」"),
            (12, "，"),
            (14, "好"),
        ];
        let expected: Vec<(usize, String)> = expected
            .iter()
            .map(|(col, text)| (*col, text.to_string()))
            .collect();
        assert_eq!(runs, expected);
        // 一格宽的：ASCII 连成段（中间的空格也在里面），别的字一个一段，后面的空格、字母不接上去
        let runs = runs_of("ab cd→ef é");
        let expected = [(0, "ab cd"), (5, "→"), (6, "ef"), (9, "é")];
        let expected: Vec<(usize, String)> = expected
            .iter()
            .map(|(col, text)| (*col, text.to_string()))
            .collect();
        assert_eq!(runs, expected);
    }

    #[test]
    fn 服务器上终端的名字_第一个就是仓库路径() {
        let repo = "/data/workspaces/kuai";
        // 第一个和 1.5 用的名字一样，升上来以后接得上原来的
        assert_eq!(session_key(repo, 1), repo);
        assert_eq!(session_key(repo, 3), "/data/workspaces/kuai\u{1f}3");
        for number in [1, 2, 3, 10, 120] {
            assert_eq!(
                session_number(repo, &session_key(repo, number)),
                Some(number)
            );
        }
    }

    #[test]
    fn 会话的名字拆成路径和序号() {
        use super::split_session_key;
        assert_eq!(split_session_key("/data/kuai"), ("/data/kuai", 1));
        assert_eq!(
            split_session_key(&session_key("/data/kuai", 3)),
            ("/data/kuai", 3)
        );
        assert_eq!(split_session_key(""), ("", 1));
    }

    #[test]
    fn 别的仓库的终端不认() {
        let repo = "/data/workspaces/kuai";
        // 路径只是开头一样的另一个仓库
        assert_eq!(session_number(repo, "/data/workspaces/kuai2"), None);
        assert_eq!(session_number(repo, "/data/workspaces/kuai/sub"), None);
        assert_eq!(session_number(repo, "/data/workspaces/kuai2\u{1f}2"), None);
        assert_eq!(session_number(repo, "/data/workspaces"), None);
        // 不是序号、或者不该出现的序号
        assert_eq!(session_number(repo, "/data/workspaces/kuai\u{1f}"), None);
        assert_eq!(session_number(repo, "/data/workspaces/kuai\u{1f}x"), None);
        assert_eq!(session_number(repo, "/data/workspaces/kuai\u{1f}1"), None);
        assert_eq!(session_number(repo, "/data/workspaces/kuai\u{1f}0"), None);
        // 不是仓库页开的（名字是空的）
        assert_eq!(session_number(repo, ""), None);
        // Windows 上的仓库：kuaid 记的名字是正斜杠、小写的
        let repo = r"C:\Users\me\Repo";
        assert_eq!(session_number(repo, "c:/users/me/repo"), Some(1));
        assert_eq!(session_number(repo, "c:/users/me/repo\u{1f}3"), Some(3));
        assert_eq!(
            session_number("C:/Users/me/Repo", "c:/users/me/repo"),
            Some(1)
        );
        assert_eq!(session_number(repo, "c:/users/me/repo2"), None);
        // 名字没统一过的（1.39.0 的对话会话）：别的电脑建的写成正斜杠，这台建的写成反斜杠
        assert_eq!(session_number(repo, "C:/Users/me/Repo\u{1f}4"), Some(4));
        assert_eq!(
            session_number("C:/Users/me/Repo", "C:\\Users\\me\\Repo\u{1f}5"),
            Some(5)
        );
        // Linux 上分大小写
        assert_eq!(session_number("/Data/Repo", "/data/repo"), None);
    }
}
