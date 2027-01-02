//! 终端会话：开在 kuaid 里的 shell，客户端断开、退出以后里面的程序接着跑。
//!
//! 一个会话 = 一个伪终端里的登录 shell + 记着屏幕的仿真器（[`screen`]）+ 现在接着的客户端。
//! 程序的输出喂给仿真器，同时转给接着的每个客户端；客户端接上来时先收到还原屏幕的那一段。
//! 伪终端那一层：Linux 上在 [`pty`]；Windows 上终端开在托管进程里（[`host`]），常驻进程这边是
//! [`hosted`]。这里不碰系统调用，测试里换成假的。

#[cfg(windows)]
pub mod card;
#[cfg(windows)]
pub mod conpty;
pub(crate) mod holds;
#[cfg(windows)]
pub mod host;
#[cfg(windows)]
pub mod hosted;
#[cfg(target_os = "linux")]
pub mod keep;
pub(crate) mod programs;
#[cfg(unix)]
pub mod pty;
pub mod screen;
#[cfg(windows)]
pub mod shared;
mod shells;
mod sleep;
mod starts;
mod tall;
mod tree;

#[cfg(windows)]
pub use shells::lacking_shell;
pub use shells::{choose_shell, default_shell, installed_shells};

use crate::sync::{CondvarExt as _, LockExt as _};
use fr_core::i18n::tr;
use fr_core::protocol::ApiError;
use fr_core::session_name::titled;
use fr_core::tf;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result};
use fr_core::events::Topic;
use fr_core::moment::Moment;
use fr_core::protocol::{
    HookState, Response, SessionStart, TermExit, TermInfo, TermMark, TermMarks, TermOpen,
    TermOpened,
};
use fr_core::term_status::{self, Records, Report};
use serde::Serialize;
use serde_json::json;

use crate::events::{Events, Item, Now};
use crate::native::runners::Wrapped;
use crate::out::Outbox;
pub use programs::{
    Commands, Load, Procs, descendants, descends, find_program, is_program, is_service,
    left_running, opened_by, process_args, process_cwd, process_env, process_started, process_var,
    started_as, tree_memory,
};
#[cfg(windows)]
pub use programs::{process_image, started_after};
pub use screen::Size;
use screen::{Said, Screen};
use tree::Tree;

pub(crate) use sleep::READ_ONLY_MODES;
pub use sleep::{Pending, Plan, Sleep, Snapshot, dump_claude_mode};
pub use starts::{Started, Starts, Writing};
pub(crate) use tall::{Stretch, Unstretched};

/// 程序结束了、一直没有客户端来看的会话，留这么久就忘掉
const KEEP_ENDED: Duration = Duration::from_secs(24 * 3600);
/// 还原屏幕的那一段按这么大一块块发
const DUMP_CHUNK: usize = 64 * 1024;
/// 括号粘贴以后等这么久再按回车（`term.send`）：程序（Claude Code）把粘贴的字处理完才认这一下回车
const PASTE_SETTLE: Duration = Duration::from_millis(300);
/// 看末尾这么多个字上没上屏幕
const PASTE_TAIL: usize = 6;
/// 括号粘贴以后，最多等这么久看字上没上屏幕：电脑忙时程序收得慢
const PASTE_SEEN: Duration = Duration::from_secs(1);
/// 一个键一个键读字的程序，收一个字最多算这么久（闲的电脑上一毫秒多），一共不超过这么久。见 [`Session::intake`]
const KEY_READ: Duration = Duration::from_millis(5);
const INTAKE_MAX: Duration = Duration::from_secs(60);
/// 有人订阅会话列表（`sessions`）时，隔这么久看一次有没有变化
const WATCH_EVERY: Duration = Duration::from_secs(1);
/// 最近这么久以内有过输出的算「正在输出」
const BUSY: Duration = Duration::from_secs(3);
/// 有终端正在输出时，每看这么多次推一次列表（客户端靠它知道还在输出）
const BUSY_BEAT: u64 = 3;
/// 一直在输出时，隔这么久才核对一次屏幕上的字变没变（见 [`Activity`]）
const CHECK_EVERY: Duration = Duration::from_millis(250);
/// 改了大小以后这么久以内屏幕上的字变了不算有输出：程序按新的大小整个重画（Claude Code 会），换一台
/// 电脑往里输入、拖窗口时都会改大小
const RESIZE_GRACE: Duration = Duration::from_secs(2);
/// 屏幕上的字连续变了这么久，才算程序在干活（AI 助手干活时转圈、计时每秒都在变，见 [`Activity::work`]）
const SUSTAINED: Duration = Duration::from_secs(3);
/// 看着时改的大小（见 [`Held`]）：那一头不看了这么久才改回去。它重接（输出跟不上、换连接）时先断开
/// 再接上，不等一会儿的话程序要来回重画两次
const HOLD_GRACE: Duration = Duration::from_secs(3);
/// 两次变化隔了这么久，后一次算新的一阵
const BURST_GAP: Duration = Duration::from_secs(10);
/// Claude Code 压缩对话时转圈写的话（2.1.332）。闲着快到提示缓存过期时它自己压缩，转好一阵
const COMPACTING: &str = "Compacting conversation";
/// AI 助手干活时写着、闲着时不写的提示（程序表的 `busy`：Claude Code、Codex 的「esc to interrupt」，
/// OpenCode 的「esc interrupt」，Antigravity 的「esc to cancel」）。冒出来就算干活，不用等连续变了
/// [`SUSTAINED`]：AI 自己接着干、两三秒就干完的也认得出（真的 Claude Code 后台命令跑完接着干，一阵只有
/// 一两秒）。压缩对话时 Claude Code 的底栏也写着，靠 [`COMPACTING`] 排除。别的程序的对话框里也常写
/// 「Esc to cancel」，AI 程序里冒出这样的框多半是在等人确认，算上了正好提醒；别的程序不看干活（见
/// [`Activity::work`]）
pub(crate) fn interrupt_hints() -> Vec<&'static str> {
    fr_core::program::busy_hints()
}
/// 在最后一行有字的往上这么多行里找 [`COMPACTING`]、[`interrupt_hints`]：转圈、Codex 的状态行在输入框
/// 和底栏上面
const SPINNER_ROWS: usize = 12;

/// 屏幕上的字什么时候变过：终端列表里的「多久没有输出了」（客户端据此算运行中、已停下）。
///
/// 程序写来的字节不都算：Claude Code 在焦点进出时擦掉、画回它自己画的光标（只改反色），改了大小
/// 以后整个重画，屏幕上的字没变。这些也算的话，闲着的 Claude Code 一切走就成了「运行中」，十秒后
/// 又成了「已停下」来提醒（闲置很久的终端图标还会亮，点开后过一会又亮）。所以看屏幕上
/// 的字（连同往回翻的记录有多少行）的摘要变没变，一直在输出时隔 [`CHECK_EVERY`] 核对一次，停下后
/// 由 [`Session::tick`] 补上最后一次。
///
/// 字变了也不都是干了活，另记在 [`Self::work`]。
///
/// 不准的情况：往回翻的记录满了以后一直打一样的行（`yes`），屏幕上的字不变，会被当成停了。
struct Activity {
    /// 屏幕上的字最近一次变了是什么时候（那块输出来的时候）。升级换程序后还没变过时是空的
    last_change: Option<Moment>,
    /// 最近一次「干活」的变化（终端列表里的「多久没干活了」，客户端拿它算 AI 终端的运行中、静默、
    /// 待查看）。一阵变化（前后两次隔不到 [`BURST_GAP`]）连续了 [`SUSTAINED`] 以上，或者这一阵里冒出了
    /// [`interrupt_hints`] 里的一句，或者这一阵前后有人按过回车，这一阵里的变化才算。闲着的 Claude Code 自己会
    /// 改屏幕：检查更新时底栏闪一秒「Checking for updates…」，闲久了底栏加「new task? /clear to save …」，
    /// 闲了半个钟头左右加一段「※ recap: …」，都是一下子，不算；快到提示缓存过期时自己压缩对话，转好
    /// 一阵，靠转圈的字（[`COMPACTING`]）认出来，也不算。原来这些都算，看过的终端过一阵又成了「待查看」，
    /// 时间也从那一下重新算
    work: Option<Moment>,
    /// 眼下这一阵变化
    burst: Option<Burst>,
    /// 上一次核对时最后几行里有没有 [`interrupt_hints`] 里的话：算的是冒出来的那一下。一直在的不算，
    /// 对话里正好写着这几个字时，闲着时的一下子变化不会因此算成干活
    hint: bool,
    /// 上一次核对时的摘要、核对的时候
    digest: u64,
    checked: Option<Moment>,
    /// 还没核对过的最近一块输出是什么时候来的
    pending: Option<Moment>,
    /// 最近一次改大小的时候
    resized: Option<Moment>,
}

/// 一阵变化（见 [`Activity::work`]）。
#[derive(Clone, Copy)]
struct Burst {
    start: Moment,
    /// 算干活了：这一阵之后的变化都记进 `work`
    counted: bool,
    /// 还没算上干活时屏幕上转着压缩对话的圈：这一阵不算（有人按过回车的除外）
    compacting: bool,
}

impl Activity {
    fn new(screen: &Screen) -> Activity {
        Activity {
            last_change: None,
            work: None,
            burst: None,
            hint: screen.shows_near_end(SPINNER_ROWS, &interrupt_hints()),
            digest: screen.digest(),
            checked: None,
            pending: None,
            resized: None,
        }
    }

    /// 来了一块输出（已经交给了仿真器）：离上一次核对够久了就核对。`entered` 是最后一次往里按回车
    /// 的时候（客户端发来的、定时任务自己敲的都算，见 `State::asked`）。核对了、屏幕上的字变了返回 true。
    fn output(&mut self, screen: &Screen, now: Moment, entered: Option<Moment>) -> bool {
        self.pending = Some(now);
        self.checked.is_none_or(|at| now.since(at) >= CHECK_EVERY)
            && self.check(screen, now, entered)
    }

    /// 有没核对过的输出就核对：屏幕上的字变了，又不是刚改过大小，记下那块输出来的时候。字变了返回 true。
    fn check(&mut self, screen: &Screen, now: Moment, entered: Option<Moment>) -> bool {
        let Some(at) = self.pending.take() else {
            return false;
        };
        let digest = screen.digest();
        let differs = digest != self.digest;
        if differs {
            // 改大小以后的重画也跟着记下有没有，免得过后被当成冒出来
            let hint = screen.shows_near_end(SPINNER_ROWS, &interrupt_hints());
            let appeared = hint && !self.hint;
            self.hint = hint;
            let resizing = self
                .resized
                .is_some_and(|resized| at.since(resized) < RESIZE_GRACE);
            if !resizing {
                self.changed(screen, at, entered, appeared);
            }
        }
        self.digest = digest;
        self.checked = Some(now);
        differs
    }

    /// 屏幕上的字在 `at` 变了：记下，再看这一阵算不算干活（见 [`Self::work`]）。`appeared`：这一下
    /// 冒出了 [`interrupt_hints`] 里的一句。
    fn changed(&mut self, screen: &Screen, at: Moment, entered: Option<Moment>, appeared: bool) {
        let fresh = self
            .last_change
            .is_none_or(|last| at.since(last) >= BURST_GAP);
        self.last_change = Some(at);
        let burst = match self.burst.as_mut() {
            Some(burst) if !fresh => burst,
            _ => self.burst.insert(Burst {
                start: at,
                counted: false,
                compacting: false,
            }),
        };
        // 回车按在这一阵开始前不久、或者这一阵里：是问了它的（人问的，或者定时任务敲的命令），马上算
        let typed = entered.is_some_and(|enter| enter + BURST_GAP >= burst.start);
        if !burst.counted && !typed && screen.shows_near_end(SPINNER_ROWS, &[COMPACTING]) {
            burst.compacting = true;
        }
        let sustained = at.since(burst.start) >= SUSTAINED;
        if typed || (!burst.compacting && (appeared || sustained)) {
            burst.counted = true;
        }
        if burst.counted {
            self.work = Some(at);
        }
    }

    /// 改了大小（仿真器已经按新的大小折好了行）：折行带来的变化不算。
    fn resized(&mut self, screen: &Screen, now: Moment) {
        self.digest = screen.digest();
        self.hint = screen.shows_near_end(SPINNER_ROWS, &interrupt_hints());
        self.resized = Some(now);
    }
}

/// 认画面用的一屏（[`Session::seen`]）。
pub(crate) struct Seen {
    pub shot: screen::Shot,
    /// 程序照现在的大小画好了（见 [`State::drawn`]）
    pub drawn: bool,
    /// 什么时候的，程序在那以前最近一次输出（没输出过的是 None）
    pub at: Moment,
    pub heard: Option<Moment>,
}

/// 伪终端那一层。
pub trait Backend: Send + Sync {
    /// 会话建好、第一个客户端接上以后调用一次：开始把程序的输出交给 [`Session::output`]，
    /// 程序结束时调用 [`Session::finish`]。
    fn start(&self, session: Arc<Session>);
    /// 写给程序（用户敲的字）。不等。
    fn write(&self, bytes: Vec<u8>);
    fn resize(&self, size: Size);
    /// 结束里面的程序。
    fn kill(&self);
    /// 除了 shell 还有哪些程序在跑（见 [`programs`]）。`procs` 是这一轮共用的进程表。
    fn programs(&self, procs: &programs::Procs) -> Vec<String> {
        let _ = procs;
        Vec::new()
    }
    /// 升级换程序时带过去的两个数。Linux：伪终端的文件描述符和 shell 的进程号；
    /// Windows：托管进程听的端口和 shell 的进程号。
    fn handle(&self) -> Option<(i32, i32)> {
        None
    }
    /// 升级换程序前：不再收程序的输出，返回时已经收到的都交给了 [`Session::output`]。返回
    /// false：没确认停下（发不过去、等不到回话），不能交接。Linux 上用不着（整个进程一把锁，
    /// 见 `pty::freeze`）。
    fn pause(&self) -> bool {
        true
    }
    /// 升级没换成：接着收。
    fn resume(&self) {}
}

/// 开一个新会话要的东西。
pub struct Spawn {
    /// 会话的编号；不是会话的（[`Registry::open_view`]）是空的
    pub term: String,
    pub cwd: String,
    pub size: Size,
    /// 除了继承来的，shell 再多带的环境变量
    pub env: Vec<(String, String)>,
    /// 客户端点名要开的 shell（程序和参数，本机终端设置里选的）；空着由伪终端那一层自己定
    pub shell: Vec<String>,
    /// 不开 shell，直接起这个程序（SSH 会话的 ssh 和它的参数）；空着就是开 shell
    pub program: Vec<String>,
    /// 客户端起的名字和会话开的时刻：常驻进程意外退出后，新的常驻进程照它们把会话登记回去
    /// （Linux 上见 `keep`，Windows 上见 `card`）
    #[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
    pub key: String,
    #[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
    pub created: u64,
}

pub type Spawner = Box<dyn Fn(&Spawn) -> Result<Box<dyn Backend>> + Send + Sync>;

/// 要接上终端的是谁：哪条连接、挂在它的哪个请求号上。
#[derive(Debug, Clone, Copy)]
pub struct Caller {
    pub conn: u64,
    pub request: u64,
}

/// 客户端接着会话做什么。用户在哪一头敲的字都照样经 `term.input` 写进来。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stay {
    /// 正经接着：会话照它的大小，程序问终端的话由它回答
    Whole,
    /// 开了会话、等它起来就走（[`TermOpen::quiet`]）：不改大小、不回答，会话结束了它看得到
    Brief,
    /// 只看（`term.attach` 带 `watch`）：不改大小、不回答，不算「有人接着」，它看到了结束也不算
    Watch,
}

impl Stay {
    fn opening(quiet: bool) -> Stay {
        if quiet { Stay::Brief } else { Stay::Whole }
    }
}

/// 接着某个会话的一个客户端：会话的输出发到 `out`，挂在它的 `request` 号上。
struct Client {
    conn: u64,
    request: u64,
    out: Outbox,
    stay: Stay,
    /// 收得太慢，队列里积满了，程序的输出停发给它了（不能让程序等它）。积着的发得差不多了，先把它的
    /// 终端重置、发一份现在的屏幕，再接着发（见 [`catch_up`]）
    lagging: bool,
}

pub struct Session {
    pub id: String,
    /// 客户端起的名字（仓库路径）
    pub key: String,
    pub cwd: String,
    /// 见 [`TermInfo::tree`]
    tree: Tree,
    /// 什么时候开的（1970 年以来的秒数，升级换程序后还对）
    created: u64,
    backend: Box<dyn Backend>,
    state: Mutex<State>,
    /// `term.send`、`term.keys` 一个个来：一段字和它后面隔一会儿才按的回车中间不插进别的
    sending: Mutex<()>,
    registry: Weak<Inner>,
    /// 结束时不归档：`session.close` 结束的、已经归档过的（见 [`Registry::close`]、[`Session::discard`]）
    discard: AtomicBool,
    /// 是一条 SSH 连接：连到哪一步了、为什么断的
    pub ssh: Option<Arc<crate::sshx::Link>>,
    /// 新开时要替用户输入的命令在等代理就绪（见 [`Session::wait_launch`]）
    launch: Launch,
    /// 休眠了（见 [`sleep`]）：没有进程，画面是休眠前的，往里输入时接回原来的会话
    asleep: Option<Arc<sleep::Asleep>>,
}

/// 新开时替人输入命令、第一句话的情况。
#[derive(Default)]
struct Launch {
    /// 在等：界面上写「等待代理就绪」
    wait: Mutex<Option<fr_core::proxy::Wait>>,
    /// 点了取消（`session.cancel_launch`）
    cancelled: AtomicBool,
    /// 客户端敲进来的键（不含终端的应答，见 [`is_keystroke`]）：等的时候有人敲了键就不再替他输入，
    /// 免得命令敲进他打了一半的那一行
    keys: std::sync::atomic::AtomicU64,
    /// 见 [`Session::back_tabs`]
    back_tabs: std::sync::atomic::AtomicU64,
    /// 见 [`Session::said`]
    said: std::sync::atomic::AtomicU64,
    /// 见 [`Session::posing`]
    posing: Mutex<Option<bool>>,
    /// 见 [`Session::unproven`]
    mode: Mutex<Option<String>>,
}

/// 是人敲的：可显示的字、回车、退格、Ctrl 加字母、粘贴。终端的应答（光标位置、颜色、焦点的报告都以
/// ESC 开头）和方向键不算。
fn is_keystroke(bytes: &[u8]) -> bool {
    if bytes.starts_with(b"\x1b[200~") {
        return true;
    }
    !bytes.starts_with(b"\x1b") && !bytes.is_empty()
}

/// 终端自己的应答、焦点的报告，不是人敲的。
fn is_report(bytes: &[u8]) -> bool {
    let csi = bytes.strip_prefix(b"\x1b[");
    matches!(csi, Some(b"I" | b"O"))
        || [&b"\x1b]"[..], b"\x1bP", b"\x1b[?", b"\x1b[>"]
            .iter()
            .any(|head| bytes.starts_with(head))
        || csi.is_some_and(|rest| {
            rest.first().is_some_and(u8::is_ascii_digit)
                && matches!(rest.last(), Some(b'R' | b'c' | b'n' | b't' | b'y'))
        })
}

/// 客户端发来的是往输入框里添字：粘贴，或者带可见字符的按键（控制键、方向键、退格不算）。
fn drafts(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x1b[200~")
        || (!bytes.starts_with(b"\x1b") && bytes.iter().any(|&b| b >= 0x20 && b != 0x7f))
}

struct State {
    screen: Screen,
    /// 程序结束了：里面是退出码
    exit: Option<Option<i32>>,
    ended: Option<Moment>,
    /// 屏幕上的字什么时候变过
    activity: Activity,
    /// 客户端最后一次发来回车的时候（见 [`Session::typed`]）
    entered: Option<Moment>,
    /// 客户端在回车以后又敲过字：全屏程序屏幕上认不出输入区，这时当有草稿（见 [`Session::has_draft`]）
    drafting: bool,
    /// 最后一次往里按回车的时候：客户端发来的，也算定时任务自己敲的命令、粘的提示词。这之后的输出
    /// 算干活（见 [`Activity::work`]）
    asked: Option<Moment>,
    /// 最近一次按 Ctrl+C
    broke: Option<Moment>,
    clients: Vec<Client>,
    /// 发出去的消息，从早到晚，最多 [`fr_core::protocol::TERM_MARKS`] 条（见 [`Session::input`]）
    marks: Vec<TermMark>,
    /// 最近一次有客户端接着（只看的也算）的时候：定时任务看有没有人看过、多久没人看了（见
    /// [`Glance::viewed`]）
    viewed: Option<Moment>,
    /// 最近一次看到里面的 AI 程序有动静的时候（见 [`Session::stir`]）
    stirred: Option<Moment>,
    /// 里面的 AI 程序的钩子报的（见 `crate::hooks`）：有就不看屏幕猜干没干活。回到 shell 时去掉
    hook: Option<crate::hooks::Hooked>,
    /// 连着的对话报的（[`Session::turn`]）：没有钩子的程序照它，也不看屏幕猜
    turn: Option<Turn>,
    /// 程序自己往终端报的：没有钩子、没连着对话的照它
    told: Option<Told>,
    /// 现在的大小只在某个客户端看着时有效（见 [`Session::resize`]）
    held: Option<Held>,
    /// 临时改高了（见 [`tall`]）
    tall: Option<tall::Tall>,
    /// 下一次临时改高取单数行还是双数行
    odd: bool,
    /// 最近一次变大小（见 [`State::drawn`]）
    sized: Option<tall::Sized>,
    /// 程序最近一次输出
    heard: Option<Moment>,
    /// 从开出来起一共收了多少字节的输出（见 [`Frozen::fed`]）
    fed: u64,
    /// 到第几个字节为止是补发的（见 [`Frozen::again`]）
    again: u64,
    /// 最近一次有客户端敲键、改大小的时候（终端自己的应答不算）
    touched: Option<Moment>,
    /// 程序问了光标在哪、等客户端答：那时在第几行、第几列。之后又有输出的不算（见 [`Session::placed`]）
    asking: Option<(usize, usize)>,
}

/// 连着的对话（`crate::native`）报的：在干活，或者那时停下了。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Turn {
    Working,
    Stopped(Moment),
}

/// 程序自己往终端报的状态（OSC 7501，见 [`fr_core::term_status`]）。
#[derive(Clone, Debug)]
struct Told {
    records: Records,
    /// 照里面哪一条（见 [`Records::mine`]）；说不准的是 None，当没报
    mine: Option<term_status::Record>,
    state: HookState,
    /// 最近一次停下（做完、开始等人）的时候；还没干过活是 None
    stopped: Option<Moment>,
    /// 从什么时候起报的
    from: Moment,
}

impl Told {
    /// 报的变成 `records`、窗口标题是 `title` 以后；什么都没有了是 None。
    fn next(
        prev: Option<&Told>,
        records: Records,
        title: Option<&str>,
        now: Moment,
    ) -> Option<Told> {
        if records.is_empty() {
            return None;
        }
        let (was, stopped) = prev.map_or((HookState::Ready, None), |one| (one.state, one.stopped));
        let from = prev.map_or(now, |one| one.from);
        let Some(mine) = records.mine(title) else {
            return Some(Told {
                records,
                mine: None,
                state: was,
                stopped,
                from,
            });
        };
        let state = match mine.state {
            term_status::State::Working => HookState::Working,
            term_status::State::Blocked => HookState::Asking,
            term_status::State::Done | term_status::State::Error => HookState::Done,
            // 被打断的、答了「不」的报闲着
            term_status::State::Idle if was == HookState::Ready => HookState::Ready,
            term_status::State::Idle => HookState::Done,
        };
        // 同一件事再报一次、做完的看过了改报闲着，不算又停下一次
        let same = was == state
            && (mine.state == term_status::State::Idle
                || prev.and_then(|one| one.mine.as_ref()) == Some(&mine));
        let stopped = match state {
            HookState::Asking | HookState::Done if !same => Some(now),
            _ => stopped,
        };
        Some(Told {
            records,
            mine: Some(mine),
            state,
            stopped,
            from,
        })
    }

    /// 最近一次干活的时候：在干的是现在。
    fn work(&self, now: Moment) -> Option<Moment> {
        match self.state {
            HookState::Working => Some(now),
            _ => self.stopped,
        }
    }
}

/// 只在一个客户端看着时有效的大小：手机打开电脑上的终端，改成手机的大小；手机不看了（切走、切到
/// 后台、断开），改回原来的。不然手机看一眼以后，程序一直按手机的宽度输出，电脑上往回翻全是窄的
/// （Claude Code 这类程序自己折行，宽度改回来也重画不了已经滚上去的）。
struct Held {
    /// 哪条连接改的
    conn: u64,
    /// 改之前的大小
    base: Size,
    /// 这条连接什么时候不看了（没有接着的了）；还看着是 None
    left: Option<Moment>,
}

impl State {
    /// 输入区里有没发出去的字（见 [`Screen::draft`]）。认不出输入区的全屏程序：回车以后又敲过字的算有。
    fn draft(&self) -> bool {
        (self.screen.draft()).unwrap_or(self.screen.full_screen() && self.drafting)
    }

    /// 看着时改的大小，那一头不看了 [`HOLD_GRACE`]：改回原来的，返回要改成的大小。
    fn release(&mut self, now: Moment) -> Option<Size> {
        let held = self.held.as_ref().filter(|_| self.tall.is_none())?;
        if !held.left.is_some_and(|at| now.since(at) >= HOLD_GRACE) {
            return None;
        }
        let base = self.held.take()?.base;
        (self.exit.is_none() && self.screen.size() != base).then(|| {
            self.set_size(base, None, now);
            base
        })
    }

    /// 屏幕上的字变了：钩子报的状态对一下屏幕（[`crate::hooks::screen`]）。
    fn screen_changed(&mut self) {
        if let Some(hook) = self.hook {
            let shown = self.busy_shown(hook.busy);
            self.hook = Some(crate::hooks::screen(hook, shown));
        }
    }

    /// 屏幕底部写着这家干活时的字（`busy`），又不是在压缩对话。
    fn busy_shown(&self, busy: &[&str]) -> bool {
        self.screen.shows_near_end(SPINNER_ROWS, busy)
            && !self.screen.shows_near_end(SPINNER_ROWS, &[COMPACTING])
    }

    /// 最近一次干活的时候：连着的对话说在干的就是现在（和界面上的先后一样，见
    /// `fr_core::session_state::reported`），别的有钩子按钩子，没有的按对话，再没有按程序往终端报的，都没有看
    /// 屏幕（[`Activity::work`]）。
    ///
    /// 钩子报的「做完」不一定是主对话的：Codex 开头另起一个回合起标题，几秒做完也报一次，主对话还要干很久。
    /// 只信钩子的话，闲置的时长一到，定时任务就被当成闲置结束了。
    fn work(&self, now: Moment) -> Option<Moment> {
        match (self.hook, self.turn) {
            (_, Some(Turn::Working)) => Some(now),
            (Some(hook), _) => hook.work(now),
            (None, Some(Turn::Stopped(at))) => Some(at),
            (None, None) => match self.told() {
                Some(told) => told.work(now),
                None => self.activity.work,
            },
        }
    }

    /// 最近一次有动静的时候：[`Session::stir`] 记的，连着的对话停下的（有钩子时 [`Self::work`] 不看它：没报
    /// 做完就停了的，钩子记着的还是早先那次）。取近的那个。
    fn stirred(&self, now: Moment) -> Option<Moment> {
        let turn = self.turn.map(|turn| match turn {
            Turn::Working => now,
            Turn::Stopped(at) => at,
        });
        [self.stirred, turn]
            .into_iter()
            .flatten()
            .min_by_key(|at| now.since(*at))
    }

    /// 程序自己往终端报的，用得上的（没有钩子、没连着对话）。
    fn told(&self) -> Option<&Told> {
        let free = self.hook.is_none() && self.turn.is_none();
        (self.told.as_ref()).filter(|told| free && told.mine.is_some())
    }

    /// 程序自己报的状态：钩子报的，没有钩子、没连着对话的照往终端报的。
    fn hooked(&self) -> Option<HookState> {
        let hook = self.hook.map(|hook| hook.state);
        hook.or(self.told().map(|told| told.state))
    }

    /// 往终端报的状态改成 `records`；窗口标题变了也重算一遍。
    fn tell(&mut self, records: Records) {
        let now = Moment::now();
        let mut next = Told::next(self.told.as_ref(), records, self.screen.title(), now);
        // 说不准是哪条的那阵子（会话还没起名）问了它，已经答完了：照屏幕上看到的
        if let (Some(prev), Some(next)) = (&self.told, &mut next)
            && prev.mine.is_none()
            && next.mine.is_some()
            && next.state == HookState::Ready
            && let Some(asked) = self.asked.filter(|asked| *asked >= prev.from)
            && let Some(work) = self.activity.work.filter(|work| *work >= asked)
        {
            (next.state, next.stopped) = (HookState::Done, Some(work));
        }
        if let (Some(told), None) = (&self.told, &next) {
            self.activity.work = told.work(now);
        }
        self.told = next;
    }

    /// 输出里说的（[`Screen::take_said`]）：返回要不要答认不认 OSC 7501。Windows 上不答：ConPTY 自己抢先
    /// 答了后面那句 `CSI c`，也不把 OSC 交给程序，改用环境变量告诉（[`fr_core::program::tells`]）。
    fn hear(&mut self, said: Vec<Said>) -> bool {
        let mut asked = false;
        for one in said {
            let mut records = self.told.as_ref().map(|told| told.records.clone());
            match (one, &mut records) {
                (Said::Status(Report::Ask), _) => {
                    asked = cfg!(not(windows));
                    continue;
                }
                (Said::Status(Report::Set(record)), _) => {
                    records.get_or_insert_default().set(record);
                }
                (Said::Status(Report::Clear(id)), Some(records)) => records.clear(&id),
                (Said::Prompt, Some(records)) => records.left(),
                (Said::Reset, Some(records)) => records.clear(""),
                (_, None) => continue,
            }
            self.tell(records.unwrap_or_default());
        }
        asked
    }

    /// 里面的 AI 程序退出了，回到 shell：钩子、对话报的作废，最近一次干活的时候留着；往终端报的只留做完的。
    fn left(&mut self) {
        self.hook = None;
        match self.turn.take() {
            Some(Turn::Working) => self.activity.work = Some(Moment::now()),
            Some(Turn::Stopped(at)) => self.activity.work = Some(at),
            None => {}
        }
        if let Some(told) = &self.told {
            let mut records = told.records.clone();
            records.left();
            if records != told.records {
                self.tell(records);
            }
        }
    }

    /// 有没有能回答程序的客户端接着。
    fn attended(&self) -> bool {
        (self.clients.iter()).any(|client| client.stay == Stay::Whole)
    }

    /// 接着几个客户端（只看的不算）。
    fn attached(&self) -> usize {
        let clients = self.clients.iter();
        clients.filter(|client| client.stay != Stay::Watch).count()
    }
}

impl Session {
    /// 要替人往里写几下（见 [`Starts::writing`]）。
    pub fn writing(&self) -> Option<Writing> {
        Some(self.registry.upgrade()?.starts.writing())
    }

    /// 程序的一块输出。
    pub fn output(&self, bytes: &[u8]) {
        let mut guard = self.state.locked();
        let state = &mut *guard;
        let title = (state.told.is_some()).then(|| state.screen.title().map(str::to_string));
        let reply = state.screen.advance(bytes);
        let now = Moment::now();
        state.heard = Some(now);
        // 补发的：里面程序问终端的话，上一个常驻进程答过了
        let again = state.fed < state.again;
        state.fed += bytes.len() as u64;
        if title.is_some_and(|title| title.as_deref() != state.screen.title())
            && let Some(told) = &state.told
        {
            state.tell(told.records.clone());
        }
        // SSH 会话里的不认：那边的程序什么时候退出的看不到，等人的会一直挂着
        let said = state.screen.take_said();
        let asked = self.ssh.is_none() && !said.is_empty() && state.hear(said) && !again;
        if let Some(sized) = state.sized.as_mut() {
            sized.output(&state.screen, state.activity.digest, !reply.is_empty(), now);
        }
        let changed = (state.activity).output(&state.screen, now, state.asked);
        // 临时高着的画面不作数，改回去重画了再对
        if changed && state.tall.is_none() {
            state.screen_changed();
        }
        // 「记录输出」开着的 SSH 会话：写进文件；写不进去就停了，下面告诉接着的客户端
        let cols = usize::from(state.screen.size().cols);
        let unrecorded = (self.ssh.as_ref()).is_some_and(|link| link.output(bytes, cols));
        // 没人接着（只看的不算）、接着的眼下收不到输出：程序问终端的话由我们回答，不然它会一直等
        let answer = !reply.is_empty() && !again && (state.tall.is_some() || !state.attended());
        state.asking = state.screen.take_asked().filter(|_| !answer);
        // 连接已经断了的不再发（断开的连接随后会整个摘掉）
        state.clients.retain(|client| !client.out.is_closed());
        let tall = state.tall.is_some();
        for client in state.clients.iter_mut().filter(|client| !client.lagging) {
            if tall {
                client.lagging = true;
                continue;
            }
            let header = Response {
                id: client.request,
                chunk: true,
                bytes: bytes.len() as u64,
                ..Default::default()
            };
            client.lagging = !client.out.try_send(&header, bytes);
        }
        catch_up(state);
        // 一直有输出时等不到 `tick`：看着时改的大小在这里也改回去
        let restore = state.release(Moment::now());
        drop(guard);
        if let Some(size) = restore {
            self.backend.resize(size);
        }
        // 客户端的终端不答这一句，一律由这里答；要在别的应答前面：程序拿后面那句的应答当「不认」
        if asked {
            self.backend.write(fr_core::term_status::ANSWER.to_vec());
        }
        if answer {
            self.backend.write(reply);
        }
        if unrecorded {
            self.ssh_changed();
        }
    }

    /// 开、关「记录输出」（SSH 会话才有，见 [`crate::sshx::record`]）；`name` 是主机名。告诉接着的
    /// 客户端，返回新的状态。
    pub fn record(&self, on: bool, name: &str) -> Result<fr_core::protocol::SshBrief> {
        let link = self.ssh.as_ref().context(tr("不是 SSH 会话"))?;
        let set = {
            // 拿着屏幕的锁开：光标所在的那一行和接下来的输出之间不能漏
            let state = self.state.locked();
            let cols = usize::from(state.screen.size().cols);
            link.set_record(on, name, cols, state.screen.cursor_line())
        };
        // 停下时最后一行没写成也是停了：先告诉接着的客户端，再报错
        self.ssh_changed();
        set?;
        Ok(link.brief())
    }

    /// 隔一会儿调用一次（没有输出的时候也要）。
    pub fn tick(&self) {
        let mut guard = self.state.locked();
        let state = &mut *guard;
        state.screen.flush_sync();
        let changed = (state.activity).check(&state.screen, Moment::now(), state.asked);
        if changed && state.tall.is_none() {
            state.screen_changed();
        }
        state.clients.retain(|client| !client.out.is_closed());
        catch_up(state);
        let restore = state.release(Moment::now());
        drop(guard);
        if let Some(size) = restore {
            self.backend.resize(size);
        }
    }

    /// 程序结束了。接着的客户端收到退出码；有人看到了就不用再留着这个会话。
    pub fn finish(&self, code: Option<i32>) {
        let seen = {
            let mut state = self.state.locked();
            if state.exit.is_some() {
                return;
            }
            self.lower(&mut state);
            state.exit = Some(code);
            state.ended = Some(Moment::now());
            // 只看的客户端看到了不算：正经接上来的人还没见过最后的画面和退出码
            state.attached() > 0
        };
        // 先归档，再告诉客户端：AI 程序跟着没了、改成休眠的（见 `crate::doze`），接着的客户端搬到休眠的
        // 会话上，不收退出码。归档了的不用再留着等人看（画面在归档里）
        let archived = !self.discard.load(Ordering::Acquire)
            && self
                .registry
                .upgrade()
                .is_some_and(|inner| inner.ended(self, code));
        let mut state = self.state.locked();
        // SSH 会话：定下是怎么断的（读它的日志，很小），先告诉接着的客户端
        let reason = self.ssh.as_ref().and_then(|link| link.finish(code));
        let brief = self.ssh.as_ref().map(|link| link.brief());
        // 停发了输出的客户端先补上最后的画面
        let dump = state
            .clients
            .iter()
            .any(|client| client.lagging)
            .then(|| state.screen.redump());
        for client in state.clients.drain(..) {
            if let (true, Some(dump)) = (client.lagging, &dump) {
                push_dump(&client.out, client.request, dump);
            }
            if let Some(brief) = &brief {
                client.out.push(&ssh_message(client.request, brief), &[]);
            }
            client
                .out
                .push(&exit_message(client.request, code, reason.clone()), &[]);
        }
        drop(state);
        if seen || archived {
            self.forget();
        }
    }

    /// 结束时不归档（已经归档过，或者要删掉）。
    pub fn discard(&self) {
        self.discard.store(true, Ordering::Release);
    }

    pub fn discarded(&self) -> bool {
        self.discard.load(Ordering::Acquire)
    }

    /// 用户刚关闭、归档了它：AI 程序留在后台的命令也结束，不等做完。休眠的也一样，休眠时没动它们。只有 Linux
    /// 上另外做（[`programs::left`]），Windows 上结束终端时已经一起结束了。
    pub fn end_left(self: Arc<Self>) {
        #[cfg(target_os = "linux")]
        if self.ssh.is_none() {
            let mark = programs::left::mark(&self.id, self.created);
            programs::left::end_after(mark, move || match &self.asleep {
                Some(asleep) => asleep.next().is_some_and(|next| next.is_alive()),
                None => self.is_alive(),
            });
        }
    }

    /// 屏幕上的字最后一次变的时候（没变过是 None）。
    pub fn changed_at(&self) -> Option<Moment> {
        self.state.locked().activity.last_change
    }

    /// 程序设的标题；没设过是空的。
    pub fn title(&self) -> String {
        let state = self.state.locked();
        state.screen.title().unwrap_or_default().to_string()
    }

    /// 程序的退出码；还在跑、不知道的是 None。
    pub fn exit_code(&self) -> Option<i32> {
        self.state.locked().exit.flatten()
    }

    /// 归档要的：现在的画面和样子。
    pub fn archive_view(&self) -> ArchiveView {
        let mut state = self.state.locked();
        self.lower(&mut state);
        let size = state.screen.size();
        ArchiveView {
            title: state.screen.title().unwrap_or_default().to_string(),
            last: state.screen.last_text(),
            reply: state.screen.reply_text(),
            full_screen: state.screen.full_screen(),
            cols: size.cols,
            rows: size.rows,
            // 归档、在跑记录还原出来是只读的：程序要的鼠标、焦点不再交给它
            dump: [state.screen.dump(), READ_ONLY_MODES.to_vec()].concat(),
            exit: state.exit,
            entered: !state.marks.is_empty() || state.asked.is_some(),
            fed: state.fed,
        }
    }

    /// 从登记表里拿掉自己。
    fn forget(&self) {
        if let Some(registry) = self.registry.upgrade() {
            let mut sessions = registry.sessions.locked();
            // 同一个编号下已经不是自己了就不动
            if sessions
                .get(&self.id)
                .is_some_and(|other| std::ptr::eq(Arc::as_ptr(other), self))
            {
                sessions.remove(&self.id);
            }
        }
    }

    /// 接上一个客户端：先告诉它会话的编号，再把现在的屏幕还原给它（新开的会话是空的，不用），
    /// 之后的输出都发给它。程序已经结束的话，它收到最后的画面和退出码，这个会话就此忘掉。
    ///
    /// 不是正经接着的不改会话的大小（`size` 不用）；只看的，程序已经结束时也不忘掉这个会话。
    fn attach(&self, caller: Caller, out: &Outbox, size: Size, created: bool, stay: Stay) {
        let Caller { conn, request, .. } = caller;
        let mut state = self.state.locked();
        // 先改大小再拍屏幕：还原的是改过大小的样子。正经接上来的按它的大小，看着时改的不再改回
        self.lower(&mut state);
        let whole = stay == Stay::Whole;
        if whole {
            state.held = None;
        }
        if whole && state.exit.is_none() && state.screen.size() != size {
            let now = Moment::now();
            state.touched = Some(now);
            // 程序还没照新的大小画：裁剩下的那一屏不拿去认提问
            state.set_size(size, None, now);
            self.backend.resize(size);
        }
        // 看着时改了大小的那一头接回来了（重接）：接着算它看着
        if let Some(held) = state.held.as_mut().filter(|held| held.conn == conn) {
            held.left = None;
        }
        let parts = match created {
            true => Vec::new(),
            false => state.screen.restore(),
        };
        let opened = TermOpened {
            term: self.id.clone(),
            created,
            restore: parts.iter().map(|part| part.len() as u64).collect(),
        };
        let header = Response {
            id: request,
            chunk: true,
            result: Some(json!(opened)),
            ..Default::default()
        };
        out.push(&header, &[]);
        if !state.marks.is_empty() {
            out.push(&marks_message(request, &state.marks), &[]);
        }
        if let Some(link) = &self.ssh {
            out.push(&ssh_message(request, &link.brief()), &[]);
        }
        for part in &parts {
            push_dump(out, request, part);
        }
        match state.exit {
            Some(code) => {
                let reason = self.ssh.as_ref().and_then(|link| link.brief().reason);
                out.push(&exit_message(request, code, reason), &[]);
                drop(state);
                if stay != Stay::Watch {
                    self.forget();
                }
            }
            None => {
                // 同一个请求号重复接（不该有）时不发两份
                state
                    .clients
                    .retain(|client| !(client.conn == conn && client.request == request));
                state.clients.push(Client {
                    conn,
                    request,
                    out: out.clone(),
                    stay,
                    lagging: false,
                });
                state.viewed = Some(Moment::now());
            }
        }
    }

    /// SSH 会话连到哪一步变了：告诉接着的客户端。
    pub fn ssh_changed(&self) {
        let Some(link) = &self.ssh else {
            return;
        };
        let brief = link.brief();
        let mut state = self.state.locked();
        state.clients.retain(|client| !client.out.is_closed());
        for client in &state.clients {
            client.out.push(&ssh_message(client.request, &brief), &[]);
        }
    }

    /// 断开一个客户端（`request` 为空时是这条连接上所有的）。程序接着跑。看着时改了大小的那一头
    /// 都断开了：过一会儿改回原来的大小（见 [`Held`]）。
    fn detach(&self, conn: u64, request: Option<u64>) {
        let mut state = self.state.locked();
        let before = state.clients.len();
        state
            .clients
            .retain(|client| client.conn != conn || request.is_some_and(|r| r != client.request));
        if state.clients.len() < before {
            state.viewed = Some(Moment::now());
        }
        let watching = state.clients.iter().any(|client| client.conn == conn);
        if let Some(held) = state.held.as_mut().filter(|held| held.conn == conn)
            && !watching
        {
            held.left.get_or_insert_with(Moment::now);
        }
    }

    /// 「继续」（`term.wake`）：休眠的开始恢复，不带输入（见 `sleep`）。不是休眠的、正在恢复的不管。
    pub fn wake_up(&self) {
        if let Some(asleep) = &self.asleep
            && asleep.begin()
            && let Some(inner) = self.registry.upgrade()
        {
            inner.wake(self);
        }
    }

    /// 客户端敲进来的。只是一个回车（不是粘贴里带的、不是 Alt+回车）时，先从屏幕上的输入区读出这条
    /// 消息记下来，推给接着的客户端（终端左边的刻度），再写给程序：写过去以后程序就把输入区清掉了。
    pub fn input(&self, bytes: Vec<u8>) {
        // 休眠的：记下输入的字，第一下开始恢复（见 `sleep`）
        if let Some(asleep) = &self.asleep {
            if asleep.type_in(&bytes)
                && let Some(inner) = self.registry.upgrade()
            {
                inner.wake(self);
            }
            return;
        }
        let bytes = self.readable(bytes);
        let mut state = self.state.locked();
        if state.exit.is_some() {
            return;
        }
        if fr_core::keys::enters(&bytes) {
            state.asked = Some(Moment::now());
        }
        if fr_core::keys::breaks(&bytes) {
            state.broke = Some(Moment::now());
        }
        if let Some(tall) = &mut state.tall {
            tall.typed();
        }
        state.hook = crate::hooks::typed(state.hook, &bytes, Moment::now());
        if bytes == b"\r"
            && let Some((text, continued)) = state.screen.entered()
        {
            let at = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64);
            fr_core::term_text::record(&mut state.marks, text, continued, at);
            state.clients.retain(|client| !client.out.is_closed());
            for client in &state.clients {
                client
                    .out
                    .push(&marks_message(client.request, &state.marks), &[]);
            }
        }
        drop(state);
        self.backend.write(bytes);
    }

    /// 收不到粘贴标记的程序（见 [`fr_core::program::Term::newline`]）：几行的粘贴改成一行行敲给它。
    fn readable(&self, bytes: Vec<u8>) -> Vec<u8> {
        // 开在运行环境里的是那边的程序，标记收得到
        if !cfg!(windows) || !fr_core::keys::pastes_lines(&bytes) || self.wrapped().is_some() {
            return bytes;
        }
        let newline = (self.agent().and_then(|program| program.term.newline))
            .and_then(|key| fr_core::keys::bytes(key, false).ok());
        match newline {
            Some(newline) => fr_core::keys::type_pastes(&bytes, &newline),
            None => bytes,
        }
    }

    /// 客户端发来的（`term.input`）：同 [`Self::input`]，带回车的另外记下时间。定时任务靠它分辨程序
    /// 停下以后屏幕又变了，是程序自己接着在干，还是有人接着在用（见 [`Glance::entered`]）；程序问终端
    /// 的话由客户端回答、焦点和鼠标的报告，都不带回车。
    ///
    /// kuaid 替人按的也走这里；客户端敲的先走 [`Self::fingers`]。
    pub fn typed(&self, bytes: Vec<u8>) {
        {
            let mut state = self.state.locked();
            if fr_core::keys::enters(&bytes) {
                state.entered = Some(Moment::now());
                state.drafting = false;
            } else if bytes == b"\x03" {
                // Ctrl+C 清空输入框
                state.drafting = false;
            } else if drafts(&bytes) {
                state.drafting = true;
            }
        }
        if is_keystroke(&bytes) {
            self.launch.keys.fetch_add(1, Ordering::SeqCst);
        }
        if bytes.ends_with(b"\x1b[Z") {
            self.launch.back_tabs.fetch_add(1, Ordering::SeqCst);
        }
        self.input(bytes);
    }

    /// 客户端发来 `bytes`：是人在操作（敲键、滚动，不是终端自己的应答）就记下时间，这一阵不临时改高。
    pub fn fingers(&self, bytes: &[u8]) {
        if !is_report(bytes) {
            self.state.locked().touched = Some(Moment::now());
        }
        self.turned(bytes);
    }

    /// 人按了 Shift+Tab，自己换了权限模式：启动时选的不用再看。
    pub fn turned(&self, bytes: &[u8]) {
        if bytes.starts_with(b"\x1b[Z") {
            self.prove("");
        }
    }

    /// 客户端 `conn` 发来 `bytes`：是答程序问的光标位置（`CSI 6n`）的话，把这里的画面挪到和它答的一样，
    /// 别的客户端重新画。
    ///
    /// 答的是几，程序就当光标在第几行，接下来照它写行号：随带的 ConPTY 改大小以后，头一次要画时会问。浏览器里
    /// 的终端折行、往下拉记录的办法和这里的不一样，答的行数就可能不一样；不挪的话接着画的都落在别的行上。
    pub fn placed(&self, conn: u64, bytes: &[u8]) {
        let Some((row, col)) = screen::cursor_report(bytes) else {
            return;
        };
        let mut guard = self.state.locked();
        let state = &mut *guard;
        let Some(at) = state.asking.take() else {
            return;
        };
        if at.0 == row || at.1 != col || !state.screen.place(row) {
            return;
        }
        state.activity.digest = state.screen.digest();
        for client in state.clients.iter_mut().filter(|one| one.conn != conn) {
            client.lagging = true;
        }
        catch_up(state);
    }

    /// 新开时要替用户输入的命令先等代理就绪（见 [`crate::proxy::wait_ready`]），等的时候列表里带上
    /// [`TermInfo::wait`]。`run`：就绪后运行什么；`limit`：最多等多久。点了取消、等的时候有人在这个
    /// 终端里敲了键、会话结束了、`stop` 说不等了，都算取消。
    pub fn wait_launch(
        &self,
        run: &str,
        limit: Option<Duration>,
        stop: impl Fn() -> bool,
    ) -> crate::proxy::Waited {
        let keys = self.launch.keys.load(Ordering::SeqCst);
        self.launch.cancelled.store(false, Ordering::SeqCst);
        crate::proxy::wait_ready(
            run,
            limit,
            || {
                self.launch.cancelled.load(Ordering::SeqCst)
                    || self.launch.keys.load(Ordering::SeqCst) != keys
                    || !self.is_alive()
                    || stop()
            },
            |wait| *self.launch.wait.locked() = wait,
        )
    }

    /// 要替用户输入的命令在等代理（见 [`Self::wait_launch`]）；没在等的是 None。休眠的看正在恢复的那个。
    pub fn awaiting(&self) -> Option<fr_core::proxy::Wait> {
        match self.waking() {
            Some(next) => next.awaiting(),
            None => self.launch.wait.locked().clone(),
        }
    }

    /// 启动时选的、休眠以前的权限模式，还没看过生效了没有的：头一次替人发话以前看（`native::talk::Talk::prove`）。
    pub fn unproven(&self) -> Option<String> {
        self.launch.mode.locked().clone()
    }

    /// 记下要看的权限模式；空着是不用看、看过了。
    pub fn prove(&self, mode: &str) {
        *self.launch.mode.locked() = Some(mode.to_string()).filter(|mode| !mode.is_empty());
    }

    /// 休眠的正在恢复，另起的那个会话（还没放进登记表）。
    fn waking(&self) -> Option<Arc<Session>> {
        self.asleep.as_ref()?.next()
    }

    /// `session.cancel_launch`：在等代理的不再等，命令不输入。没在等的返回假。
    pub fn cancel_launch(&self) -> bool {
        if let Some(next) = self.waking() {
            return next.cancel_launch();
        }
        let waiting = self.awaiting().is_some();
        if waiting {
            self.launch.cancelled.store(true, Ordering::SeqCst);
        }
        waiting
    }

    /// `term.capture`：一块画面上的字（见 [`Screen::capture`]）。
    pub fn capture(&self, ask: &fr_core::protocol::TermCapture) -> String {
        let mut state = self.state.locked();
        (state.screen).capture(ask.area, ask.tail, ask.ansi, ask.join_wrapped)
    }

    /// `term.send`：像用户粘贴一样送一段字进去（见 [`fr_core::keys::paste`]），`enter` 再按一下
    /// 回车。包了括号粘贴的，字上了屏幕、再过 [`PASTE_SETTLE`] 才按；在调用的线程里等。
    pub fn send(&self, text: &str, paste: bool, enter: bool) {
        let _turn = self.sending.locked();
        // 休眠的收着，恢复好了再交：几行的不能当成按了回车
        let asleep = self.asleep.is_some();
        let bracketed = paste && (asleep || self.state.locked().screen.bracketed_paste());
        if !enter || !bracketed || text.is_empty() {
            if !text.is_empty() {
                self.typed(fr_core::keys::paste(text, bracketed));
            }
            if enter {
                self.typed(b"\r".to_vec());
            }
            return;
        }
        let text = &*self.guarded(text);
        let before = self.sighted(text);
        self.typed(fr_core::keys::paste(text, true));
        if !asleep {
            self.settle(text, before);
        }
        self.typed(b"\r".to_vec());
    }

    /// 马上要按回车的 `text`：给 AI 程序的两头补上空格（见 [`fr_core::keys::guarded`]）。别的程序（问密码的）可能连空格
    /// 一起收，照原样。
    pub(crate) fn guarded<'a>(&self, text: &'a str) -> std::borrow::Cow<'a, str> {
        let guarded = fr_core::keys::guarded(text, self.by_key());
        match guarded != text && self.agent().is_some() {
            true => guarded,
            false => text.into(),
        }
    }

    /// 终端里跑的 AI 程序收不到粘贴标记，一个键一个键读字（见 [`fr_core::program::Term::newline`]）。
    fn by_key(&self) -> bool {
        // 开在运行环境里的是那边的程序，标记收得到
        cfg!(windows)
            && self.wrapped().is_none()
            && (self.agent()).is_some_and(|program| program.term.newline.is_some())
    }

    /// 屏幕上有几处像是 `text`：写着它末尾的几个字（不算空白），或折成了摘要（各家都写着 `[Pasted …`）。
    pub(crate) fn sighted(&self, text: &str) -> usize {
        let solid =
            |text: &str| -> Vec<char> { (text.chars().filter(|c| !c.is_whitespace())).collect() };
        let screen = self.tail_text(usize::MAX);
        let folded = screen.to_ascii_lowercase().matches("[paste").count();
        let (text, screen) = (solid(text), solid(&screen));
        let tail = &text[text.len().saturating_sub(PASTE_TAIL)..];
        folded
            + (screen
                .windows(tail.len().max(1))
                .filter(|part| *part == tail))
            .count()
    }

    /// 刚贴进去的 `text` 等程序收完：屏幕上多出来一处（原来有 `before` 处，见 [`Self::sighted`]），再过
    /// [`PASTE_SETTLE`]。看不到的最多等 [`PASTE_SEEN`]，收得慢的加上 [`Self::intake`]。
    pub(crate) fn settle(&self, text: &str, before: usize) {
        let until = Instant::now() + PASTE_SEEN + self.intake(text);
        while Instant::now() < until && self.sighted(text) <= before {
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(PASTE_SETTLE);
    }

    /// 接着写另一段以前隔 [`PASTE_SETTLE`]：一个键一个键读的，挨着的两段会当成一次粘贴。
    pub(crate) fn part(&self) {
        if self.by_key() {
            std::thread::sleep(PASTE_SETTLE);
        }
    }

    /// 贴进去的 `text`，程序最多要读多久。一个键一个键读的（[`Self::by_key`]），几千字要几秒，这期间屏幕上可能什么都
    /// 没有；别的一下就读完，算零。
    pub(crate) fn intake(&self, text: &str) -> Duration {
        match self.by_key() {
            true => (KEY_READ * text.chars().count() as u32).min(INTAKE_MAX),
            false => Duration::ZERO,
        }
    }

    /// 终端里跑着哪家 AI 程序。
    fn agent(&self) -> Option<fr_core::program::Program> {
        let running = self.running(&programs::Procs::take());
        fr_core::program::Program::of_names(running.iter().map(String::as_str))
    }

    /// 往输入框里插一段字，不按回车（见 [`fr_core::keys::insertable`]）。
    pub fn insert(&self, text: &str) {
        let bracketed = self.asleep.is_some() || self.state.locked().screen.bracketed_paste();
        let text = fr_core::keys::insertable(text, bracketed);
        if !text.is_empty() {
            self.typed(fr_core::keys::paste(&text, bracketed));
        }
    }

    /// `term.keys`：依次按这些键（见 [`fr_core::keys::bytes`]）。有不认识的键名就报错，一个也不按。
    pub fn keys(&self, names: &[String]) -> Result<()> {
        let app_cursor = self.state.locked().screen.app_cursor();
        let presses = (names.iter())
            .map(|name| fr_core::keys::bytes(name, app_cursor))
            .collect::<Result<Vec<_>>>()
            .map_err(|err| {
                ApiError::new(fr_core::protocol::ErrorCode::BadRequest, format!("{err:#}"))
            })?;
        let _turn = self.sending.locked();
        for bytes in presses {
            self.typed(bytes);
        }
        Ok(())
    }

    /// `term.resize`。`hold` 是只在这条连接看着时有效（手机打开电脑上的终端，见 [`Held`]）：记下改之前
    /// 的大小，它不看了改回去。不带的（电脑上往里输入、拖窗口）改了就是它的，不再改回。
    pub fn resize(&self, size: Size, hold: Option<u64>) {
        let mut guard = self.state.locked();
        let state = &mut *guard;
        if state.exit.is_some() {
            return;
        }
        self.lower(state);
        let now = Moment::now();
        state.held = hold.map(|conn| Held {
            conn,
            // 别的手机正看着时又一台来改：改回的还是最早那个
            base: (state.held.as_ref()).map_or(state.screen.size(), |held| held.base),
            // 手机先改大小再接上：改了却一直没接上的也要改回去
            left: (!state.clients.iter().any(|client| client.conn == conn)).then_some(now),
        });
        if state.screen.size() != size {
            state.touched = Some(now);
            state.set_size(size, None, now);
            self.backend.resize(size);
        }
    }

    /// 什么时候开的（1970 年以来的秒数，升级换程序后还对）：定时任务认会话用。
    pub fn created_at(&self) -> u64 {
        self.created
    }

    /// 起的名字（见 `crate::names`）；没起是空的。归档时没给名字用它。
    pub fn given_name(&self) -> String {
        match self.registry.upgrade() {
            Some(inner) => inner.names.name(&self.id, self.created),
            None => String::new(),
        }
    }

    /// 为它新建的工作树（见 `crate::names`）：归档时带上，「继续」时目录删了照分支建回来。
    pub fn made(&self) -> Option<fr_core::worktree::Made> {
        let inner = self.registry.upgrade()?;
        inner.names.made(&self.id, self.created)
    }

    /// 开它的预设（见 `crate::names`）：归档时带上，「继续」照它。
    pub fn start(&self) -> Option<fr_core::protocol::SessionStart> {
        let inner = self.registry.upgrade()?;
        inner.names.start(&self.id, self.created)
    }

    /// 放进运行环境里运行的：包好的命令（见 `crate::native::runners`）。
    pub(crate) fn wrapped(&self) -> Option<Wrapped> {
        let inner = self.registry.upgrade()?;
        inner.names.wrapped(&self.id, self.created)
    }

    /// 要在里面运行的是包好的 `wrapped`，插件给的那一句是 `label`：开好终端、输入命令之前记下。
    pub(crate) fn wrap(&self, wrapped: Wrapped, label: &str) {
        crate::mcp::attach(&wrapped.carried, &self.id);
        if let Some(inner) = self.registry.upgrade() {
            (inner.names).wrap(&self.id, self.created, wrapped, label);
        }
    }

    /// 包好的命令正在跑：是哪个进程。里面的程序从外面看不见，照它的参数认。
    pub(crate) fn inside(&self, procs: &programs::Procs) -> Option<(u32, Wrapped)> {
        let wrapped = self.wrapped()?;
        let shell = self.shell_pid()?;
        std::iter::once(shell)
            .chain(programs::descendants(procs, shell))
            .find(|pid| wrapped.is(&programs::process_args(*pid)))
            .map(|pid| (pid, wrapped))
    }

    /// 定时任务用：程序还在不在、光标在第几列（备用屏是 None）、屏幕上的字多久没变了（没变过是
    /// None）、多久没干活了、客户端多久以前按过回车、多久没人看了。
    pub fn glance(&self) -> Glance {
        let mut state = self.state.locked();
        let now = Moment::now();
        // 连接断了的客户端还没摘掉（下一块输出、下一次 tick 才摘）：不算
        if state.clients.iter().any(|client| !client.out.is_closed()) {
            state.viewed = Some(now);
        }
        Glance {
            alive: state.exit.is_none(),
            column: state.screen.cursor_column(),
            quiet: state.activity.last_change.map(|at| at.elapsed()),
            work: state.work(now).map(|at| now.since(at)),
            stirred: state.stirred(now).map(|at| now.since(at)),
            entered: state.entered.map(|at| at.elapsed()),
            viewed: state.viewed.map(|at| now.since(at)),
        }
    }

    /// 里面的 AI 程序这会儿没闲着（`crate::doze::engaged`），记下现在。闲置结束、休眠从它停了算起
    /// （[`Glance::still`]）。
    ///
    /// 在等后台命令的，命令跑完它自己接着干；跑完到它动起来的那一下，钩子、屏幕都还看不出它要干活。只看
    /// 「答完多久了」和「这会儿有没有命令」的话，命令跑得比闲置的时长久，跑完的那一下就被当成闲置结束了。
    pub(crate) fn stir(&self) {
        self.state.locked().stirred = Some(Moment::now());
    }

    /// 客户端、kuaid 最近一次往里按回车的时刻（毫秒）；没按过、换程序以前按的是 None。
    pub fn entered_at(&self) -> Option<u64> {
        self.state.locked().entered.map(Moment::unix_ms)
    }

    /// 程序结束多久了；还没结束是 None。
    pub fn over(&self) -> Option<Duration> {
        self.state.locked().ended.map(|at| at.elapsed())
    }

    /// 程序是用户按 Ctrl+C 停下的：按过以后没多久就结束了。
    pub fn interrupted(&self) -> bool {
        /// 收尾最多算这么久
        const WINDING: Duration = Duration::from_secs(10);
        let state = self.state.locked();
        let (Some(broke), Some(ended)) = (state.broke, state.ended) else {
            return false;
        };
        broke.elapsed().saturating_sub(ended.elapsed()) <= WINDING
    }

    /// 定时任务的运行记录里写的「最后一行」，`replies`：运行的是不是 AI 助手，
    /// `direct`：是不是直接运行的命令（见 [`Screen::summary_text`]）。
    pub fn summary(&self, replies: bool, direct: bool) -> String {
        self.state.locked().screen.summary_text(replies, direct)
    }

    /// 现在的画面（往回翻的记录加屏幕），在这么大的空白终端里照着输出一遍就是这个样子。
    pub fn snapshot(&self) -> (Vec<u8>, Size) {
        let mut state = self.state.locked();
        self.lower(&mut state);
        let size = state.screen.size();
        (state.screen.dump(), size)
    }

    /// 会话列表里的一项。`seen`：最近一次有人看它的时刻；「多久以前」都从 `now` 算。
    fn info(&self, procs: &programs::Procs, now: Moment, seen: Option<Moment>) -> TermInfo {
        // 先问在跑的程序，再拿锁：问的时候要读进程表，别让输出等着。休眠的报休眠前的程序（图标照它）
        let programs = match &self.asleep {
            Some(asleep) => vec![asleep.plan.program.clone()],
            None => self.running(procs),
        };
        let tree = self.tree.get(&self.cwd);
        let mut state = self.state.locked();
        if programs.is_empty() {
            state.left();
        }
        let size = state.size();
        let ago = |at: Moment| now.since(at).as_millis() as u64;
        let work = state.work(now);
        // 客户端拿两个「多久以前」比先后：改过系统时间的，光照它们算会反过来，这里按两个时刻的先后摆正
        let seen_ms = seen.map(|at| match work {
            Some(work) if at < work => ago(at).max(ago(work) + 1),
            Some(work) => ago(at).min(ago(work)),
            None => ago(at),
        });
        TermInfo {
            term: self.id.clone(),
            kind: match self.ssh {
                Some(_) => fr_core::protocol::SessionKind::Ssh,
                None => fr_core::protocol::SessionKind::Terminal,
            },
            key: self.key.clone(),
            cwd: self.cwd.clone(),
            tree,
            title: state.screen.title().map(str::to_string),
            cols: size.cols,
            rows: size.rows,
            alive: state.exit.is_none(),
            attached: state.attached(),
            age: now_secs().saturating_sub(self.created),
            idle_ms: state.activity.last_change.map(ago),
            work_ms: work.map(ago),
            idle_at: state.activity.last_change.map(Moment::unix_ms),
            work_at: work.map(Moment::unix_ms),
            seen_ms,
            hook: state.hooked(),
            told: state.told().and_then(|told| told.mine.clone()),
            last: state.screen.last_text(),
            // 有程序在跑才找（Windows 上 npm 装的 AI 程序进程名是 node，这里认不出是不是 AI，客户端认）
            reply: match programs.is_empty() {
                true => String::new(),
                false => state.screen.reply_text(),
            },
            programs: Some(programs),
            ssh: self.ssh.as_ref().map(|link| link.brief()),
            wait: self.awaiting(),
            slept: self
                .asleep
                .as_ref()
                .map(|asleep| fr_core::protocol::TermSlept {
                    full_screen: state.screen.full_screen(),
                    ..asleep.slept()
                }),
            // 起的名字、列表里写的名字、不自动休眠由登记表填（见 `crate::names`）
            ..TermInfo::default()
        }
    }

    pub(crate) fn is_alive(&self) -> bool {
        self.state.locked().exit.is_none()
    }

    /// 最近一次「干活」的时候（见 [`Activity::work`]）；还没干过活是 None。
    pub(crate) fn last_work(&self) -> Option<Moment> {
        self.state.locked().work(Moment::now())
    }

    /// 程序的钩子报来的（`term.hook`，见 `crate::hooks`）。
    pub fn hook(&self, program: &str, event: fr_core::protocol::HookEvent) {
        // 休眠的：钩子是正在恢复的那个会话里的程序报的（编号一样），转给它
        if let Some(asleep) = &self.asleep {
            if let Some(next) = asleep.next() {
                next.hook(program, event);
            }
            return;
        }
        let mut state = self.state.locked();
        if state.exit.is_none() {
            let mut next = crate::hooks::next(state.hook, program, event, Moment::now());
            // 升级换程序以后头一次报的就是闲着：之前什么时候停下的照带过来的（见 [`Registry::adopt`]）
            if state.hook.is_none()
                && event == fr_core::protocol::HookEvent::Idle
                && let Some(next) = &mut next
            {
                next.stopped = state.work(Moment::now());
            }
            // 报做完时干活的字可能还没擦掉：记下现在的，擦掉以后再冒出来才算接着干
            state.hook = next.map(|hook| crate::hooks::Hooked {
                busy_shown: state.busy_shown(hook.busy),
                ..hook
            });
        }
    }

    /// 钩子、对话报的作废：里面的程序退出了（见 [`Registry::sweep`]）。
    fn unhook_if_idle(&self, procs: &programs::Procs) {
        let told = {
            let state = self.state.locked();
            state.hook.is_some() || state.turn.is_some() || state.told.is_some()
        };
        if told && self.running(procs).is_empty() {
            self.state.locked().left();
        }
    }

    /// 连着的对话报的：开始干活，或者刚停下。照它算最近一次干活的时候（见 [`State::work`]）：答得快的，屏幕上
    /// 来不及认；停下以后屏幕再重画也不算。
    pub fn turn(&self, working: bool) {
        self.state.locked().turn = Some(match working {
            true => Turn::Working,
            false => Turn::Stopped(Moment::now()),
        });
    }

    /// 连着的对话开始等人回答新的一件事：又停了一次。没赶上看它干活就问的、答完一件马上又问的，不记的话各端把
    /// 上一次停下的时刻当成这件事的。还没记过停下的（刚认出来、刚升级完）照屏幕上的，不动。
    pub fn asks(&self) {
        if let Some(Turn::Stopped(at)) = &mut self.state.locked().turn {
            *at = Moment::now();
        }
    }

    /// 连着的对话闲着，没赶上看它干活（刚认出来、刚升级完）：最近一次干活照现在记着的定住。`asked`：
    /// 在这个终端里问过它，没记着的就是刚才。
    pub fn rested(&self, asked: bool) {
        let mut state = self.state.locked();
        if state.turn.is_none() {
            state.turn = (state.activity.work)
                .or(asked.then(Moment::now))
                .map(Turn::Stopped);
        }
    }

    /// 开这个终端时设进环境的配置目录（照开它的预设，见 `crate::launch_env::lift`）。读不到程序的环境
    /// 变量时，找它把会话记在哪要靠它。
    pub fn lifted(&self) -> Vec<(String, String)> {
        (self.registry.upgrade())
            .and_then(|inner| inner.names.start(&self.id, self.created))
            .map(|start| crate::launch_env::lift(&start.command))
            .unwrap_or_default()
    }

    /// 设进环境的变量 `name` 指的目录。
    pub fn lifted_dir(&self, name: &str) -> Option<std::path::PathBuf> {
        (self.lifted().into_iter())
            .find(|(var, _)| var == name)
            .map(|(_, dir)| dir.into())
    }

    /// shell 的进程号：程序已经结束、查不到时是 None。对话视图靠它认出终端里的 Claude Code（`chat.rs`）。
    pub fn shell_pid(&self) -> Option<u32> {
        if !self.is_alive() {
            return None;
        }
        let (_, pid) = self.backend.handle()?;
        u32::try_from(pid).ok().filter(|pid| *pid > 0)
    }

    /// shell 里运行的程序下面有命令在跑（后台任务，见 [`programs::commands_running`]），照拍好的进程表。程序
    /// 已经结束的是 false；运行环境里面的看不见，算没有。
    pub(crate) fn commands_in(&self, procs: &programs::Procs) -> bool {
        self.inside(procs).is_none()
            && (self.shell_pid()).is_some_and(|shell| programs::commands_running(procs, shell))
    }

    /// 程序起的、跑了 `age` 以上的命令在做什么（见 [`programs::commands_doing`]）；运行环境里面的看不见，算
    /// 没有。
    pub(crate) fn commands_doing(&self, procs: &Procs, age: Duration) -> Commands {
        match self.shell_pid().filter(|_| self.inside(procs).is_none()) {
            Some(shell) => programs::commands_doing(procs, shell, age),
            None => Commands::None,
        }
    }

    /// 有客户端接着（只看的也算；连接断了、还没摘掉的不算）。
    pub(crate) fn watched(&self) -> bool {
        let state = self.state.locked();
        state.clients.iter().any(|client| !client.out.is_closed())
    }

    /// 休眠了（见 [`sleep`]）。
    pub(crate) fn asleep(&self) -> Option<&sleep::Asleep> {
        self.asleep.as_deref()
    }

    /// 客户端发来过几次按键（见 [`Session::typed`]）：看这之后有没有人接着打字。
    pub(crate) fn keystrokes(&self) -> u64 {
        self.launch.keys.load(Ordering::SeqCst)
    }

    /// 多少列宽；临时改宽的照原来的。
    pub(crate) fn cols(&self) -> u16 {
        self.state.locked().size().cols
    }

    /// 按过几次 Shift+Tab：几家程序都用它换权限模式。
    pub(crate) fn back_tabs(&self) -> u64 {
        self.launch.back_tabs.load(Ordering::SeqCst)
    }

    /// 连着的对话里，用户最近一句话是什么时候说的（1970 年以来的毫秒数）；还没有是 0。替人交的话发没发
    /// 出去照它（见 `crate::deliver`）：答得快的，屏幕上来不及看到程序在干活。
    pub(crate) fn said(&self) -> u64 {
        self.launch.said.load(Ordering::SeqCst)
    }

    /// 连着的对话报的：记录里最近一句是 `at` 说的。
    pub(crate) fn heard(&self, at: u64) {
        self.launch.said.fetch_max(at, Ordering::SeqCst);
    }

    /// 连着的对话照画面认的：程序停在提问、菜单、登录这类上（信任目录也是），这时写进去的字、回车是在替人选。
    /// 认不出、没连着对话是 None。
    pub(crate) fn posing(&self) -> Option<bool> {
        *self.launch.posing.locked()
    }

    /// 连着的对话报的（见 [`Session::posing`]）。
    pub(crate) fn poses(&self, posing: Option<bool>) {
        *self.launch.posing.locked() = posing;
    }

    /// 钩子报的状态，没有钩子的照程序往终端报的；都没报过是 None。
    pub(crate) fn hook_state(&self) -> Option<fr_core::protocol::HookState> {
        self.state.locked().hooked()
    }

    /// 程序往终端报的，见 [`State::told`]。
    pub(crate) fn told(&self) -> Option<term_status::Record> {
        let state = self.state.locked();
        state.told().and_then(|told| told.mine.clone())
    }

    /// 程序往终端报着在做什么，连着对话的也给；没报、说不准是哪一条的是 None。
    pub(crate) fn reports(&self) -> Option<HookState> {
        let state = self.state.locked();
        let told = state.told.as_ref().filter(|told| told.mine.is_some());
        told.map(|told| told.state)
    }

    /// 最后几行里有 AI 程序干活时、弹出确认框时写的提示（见 [`interrupt_hints`]）。
    pub(crate) fn shows_busy(&self) -> bool {
        let state = self.state.locked();
        state
            .screen
            .shows_near_end(SPINNER_ROWS, &interrupt_hints())
    }

    /// 最底下 `rows` 行里写着 `texts` 里的哪一句。
    pub(crate) fn shows(&self, rows: usize, texts: &[&str]) -> bool {
        self.state.locked().screen.shows_near_end(rows, texts)
    }

    /// 输入区里有字（打了没发出去的，见 [`State::draft`]）。
    pub(crate) fn has_draft(&self) -> bool {
        self.state.locked().draft()
    }

    /// 输入区里写着的字；认不出输入区是 None。
    pub(crate) fn drafted(&self) -> Option<String> {
        self.state.locked().screen.drafted()
    }

    /// Claude Code 状态行上写的权限模式（见 [`Screen::claude_mode`]）；读不出是 None。
    pub(crate) fn claude_mode(&self) -> Option<&'static str> {
        self.state.locked().screen.claude_mode()
    }

    /// 屏幕最后几行（看程序的状态行用），折了行的连成一行。
    pub(crate) fn tail_text(&self, rows: usize) -> String {
        let mut state = self.state.locked();
        state.screen.capture(
            fr_core::protocol::CaptureArea::Screen,
            Some(rows),
            false,
            true,
        )
    }

    /// 认画面用的一屏（见 `crate::native`）。程序结束了、休眠的没有。
    pub(crate) fn shot(&self) -> Option<screen::Shot> {
        self.seen().map(|seen| seen.shot)
    }

    /// 屏幕上的几行，带着样子（见 [`screen::Screen::glimpse`]）。
    pub(crate) fn glimpse(&self, from: usize, to: usize) -> Vec<Vec<fr_core::mods::Span>> {
        self.state.locked().screen.glimpse(from, to)
    }

    /// [`Self::shot`]，和它信不信得过。
    pub(crate) fn seen(&self) -> Option<Seen> {
        if self.asleep.is_some() {
            return None;
        }
        let mut state = self.state.locked();
        if state.exit.is_some() {
            return None;
        }
        state.screen.flush_sync();
        Some(Seen {
            at: Moment::now(),
            heard: state.heard,
            shot: state.screen.shot()?,
            drawn: state.drawn(),
        })
    }

    /// 屏幕上面滚出去的最后 `count` 行（见 [`screen::Screen::above`]）。
    pub(crate) fn above(&self, count: usize) -> Vec<fr_core::term_text::Row> {
        self.state.locked().screen.above(count)
    }

    /// shell 里有程序在跑（见 [`Self::running`]）。
    pub(crate) fn busy(&self) -> bool {
        !self.running(&programs::Procs::take()).is_empty()
    }

    /// 除了 shell 还有哪些程序在跑；程序已经结束的是空的。Windows 上只看得到 shell 起的子进程，
    /// PowerShell 自己执行的命令（`Start-Sleep`、不出声的 `Copy-Item`）不起子进程：敲过命令、光标停在
    /// 空行的行首（新的提示符还没出来）时算有程序在跑、不知道名字（一个空串），结束前照样先问。
    pub(crate) fn running(&self, procs: &programs::Procs) -> Vec<String> {
        if !self.is_alive() || self.asleep.is_some() {
            return Vec::new();
        }
        if let Some((_, wrapped)) = self.inside(procs) {
            return vec![wrapped.program];
        }
        let mut names = self.backend.programs(procs);
        if cfg!(windows) && names.is_empty() {
            let state = self.state.locked();
            if !state.marks.is_empty() && state.screen.at_blank_line() {
                names.push(String::new());
            }
        }
        names
    }
}

/// [`Session::archive_view`] 看到的。
pub struct ArchiveView {
    pub title: String,
    pub last: String,
    /// AI 程序最后一条回复的头一行（见 [`Screen::reply_text`]）
    pub reply: String,
    /// 在备用屏上（全屏程序）
    pub full_screen: bool,
    pub cols: u16,
    pub rows: u16,
    /// 还原画面用的输出
    pub dump: Vec<u8>,
    /// 程序结束了：退出码
    pub exit: Option<Option<i32>>,
    /// 往里按过回车（客户端敲的、替用户输入的都算）
    pub entered: bool,
    /// 画到第几个字节的输出（见 [`Frozen::fed`]）
    pub fed: u64,
}

/// [`Session::glance`] 看到的。
pub struct Glance {
    pub alive: bool,
    pub column: Option<usize>,
    pub quiet: Option<Duration>,
    /// 多久没干活了（见 [`Activity::work`]；没干过是 None）
    pub work: Option<Duration>,
    /// 多久没动静了（见 [`Session::stir`]；没有过是 None）
    pub stirred: Option<Duration>,
    /// 客户端多久以前在这个终端里按过回车（见 [`Session::typed`]；没按过是 None）
    pub entered: Option<Duration>,
    /// 多久没有客户端接着了（只看的也算；正接着是 0，从没接过是 None）
    pub viewed: Option<Duration>,
}

impl Glance {
    /// 闲了多久：没干活、也没动静。两样里近的那个，都没有是 None。
    pub fn still(&self) -> Option<Duration> {
        match (self.work, self.stirred) {
            (Some(work), Some(stirred)) => Some(work.min(stirred)),
            (work, stirred) => work.or(stirred),
        }
    }
}

/// 终端里多带的 kuaid 环境：固定入口的目录（见 `entry`）放在 PATH 最前面，终端里打 `kuaid` 就是
/// 常驻进程这一版；常驻进程用的是隔离的主目录（`FR_KUAID_HOME`，测试实例）时也带上，终端里运行的
/// `kuaid` 连的才是它，`--current`（`KUAI_TERM`）才对得上。这台主机设了代理的，代理的变量也带上
/// （见 `crate::proxy`）：终端、对话会话的程序和读额度、模型列表起的程序的环境都从这里过。
pub fn add_kuai_env(env: &mut Vec<(String, String)>) {
    crate::proxy::add_env(env);
    if let Some(home) = std::env::var("FR_KUAID_HOME")
        .ok()
        .filter(|home| !home.is_empty())
    {
        env.push(("FR_KUAID_HOME".to_string(), home));
    }
    let bin = crate::entry::dir().to_string_lossy().into_owned();
    let (sep, is_path) = match cfg!(windows) {
        // Windows 的环境变量名不分大小写（`Path` 和 `PATH` 是同一个）
        true => (
            ';',
            (|key: &str| key.eq_ignore_ascii_case("PATH")) as fn(&str) -> bool,
        ),
        false => (':', (|key: &str| key == "PATH") as fn(&str) -> bool),
    };
    // 有重名的，后面的算数
    match env.iter_mut().rev().find(|(key, _)| is_path(key)) {
        Some((_, value)) if value.split(sep).next() == Some(bin.as_str()) => {}
        Some((_, value)) if value.is_empty() => *value = bin,
        Some((_, value)) => *value = format!("{bin}{sep}{value}"),
        None => env.push(("PATH".to_string(), bin)),
    }
}

/// 会话的名字记成什么：Windows 上同一个目录有几种写法，统一成一种（见
/// [`fr_core::dir::windows_key`]），本机的 Kuai 和别的电脑上的 Kuai 接上的才是同一个。SSH 会话的不是目录，
/// 后面是主机的编号：自动列出的分大小写，照原样。
pub fn session_key(key: &str) -> String {
    match cfg!(windows) && !key.starts_with(fr_core::protocol::SSH_KEY) {
        true => fr_core::dir::windows_key(key),
        false => key.to_string(),
    }
}

/// 停发了输出的客户端（见 [`Client::lagging`]），队列里积着的发得差不多了：先发一份现在的屏幕（把它的
/// 终端重置了再画，见 [`Screen::redump`]），之后照常发输出。
fn catch_up(state: &mut State) {
    if state.tall.is_some() {
        return;
    }
    let ready: Vec<usize> = (0..state.clients.len())
        .filter(|&at| {
            let out = &state.clients[at].out;
            state.clients[at].lagging && out.queued() <= out.resume_at()
        })
        .collect();
    if ready.is_empty() {
        return;
    }
    let dump = state.screen.redump();
    for at in ready {
        let client = &mut state.clients[at];
        push_dump(&client.out, client.request, &dump);
        client.lagging = false;
    }
}

/// 把还原屏幕的那一段按 [`DUMP_CHUNK`] 一块块放进 `out`，挂在 `request` 号上。
pub(crate) fn push_dump(out: &Outbox, request: u64, dump: &[u8]) {
    for part in dump.chunks(DUMP_CHUNK) {
        let header = Response {
            id: request,
            chunk: true,
            bytes: part.len() as u64,
            ..Default::default()
        };
        out.push(&header, part);
    }
}

/// 终端流里的一条：会话现在记着的全部消息。
fn marks_message(request: u64, marks: &[TermMark]) -> Response {
    Response {
        id: request,
        chunk: true,
        result: Some(json!(TermMarks {
            marks: marks.to_vec()
        })),
        ..Default::default()
    }
}

pub(crate) fn exit_message(request: u64, code: Option<i32>, reason: Option<String>) -> Response {
    Response {
        id: request,
        result: Some(json!(TermExit { exit: code, reason })),
        ..Default::default()
    }
}

/// 终端流里的一条：SSH 会话连到哪一步了。
fn ssh_message(request: u64, brief: &fr_core::protocol::SshBrief) -> Response {
    Response {
        id: request,
        chunk: true,
        result: Some(json!({ "ssh": brief })),
        ..Default::default()
    }
}

/// 终端要开在的目录在不在：不在时系统报的错看不懂（Windows 说程序起不来）。没有权限这些照系统报的。
fn check_dir(dir: &str) -> Result<()> {
    match std::fs::metadata(dir) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound && !dir.is_empty() => {
            anyhow::bail!(tr("目录不存在"))
        }
        _ => Ok(()),
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// 升级换程序时带过去的一个会话。
pub struct Frozen {
    pub id: String,
    pub key: String,
    pub cwd: String,
    pub created: u64,
    pub size: Size,
    /// [`Backend::handle`] 给的那两个数；程序已经结束的没有
    pub handle: Option<(i32, i32)>,
    /// 程序已经结束、还没人看过：退出码
    pub exit: Option<Option<i32>>,
    /// 还原屏幕用的那一段
    pub dump: Vec<u8>,
    /// 发出去的消息
    pub marks: Vec<TermMark>,
    /// 屏幕上的字最近一次变的时刻（没变过是 None）。接过来以后接着算：不然程序刚停下就换了程序的，
    /// 要等屏幕再变一次才知道它停在什么时候，定时任务的用时会记到那时候
    pub changed: Option<Moment>,
    /// 最近一次干活的时刻（见 `Activity::work`；没干过是 None）。接过来以后接着算，不然换了程序以后看过的
    /// 又成了待查看
    pub work: Option<Moment>,
    /// 程序往终端报的（OSC 7501）：它不会再报一遍
    pub told: Records,
    /// 最近一次有客户端接着的时刻（见 [`Glance::viewed`]）。接过来以后接着算，不然定时任务闲置结束时把
    /// 换程序前看过的记成没看过
    pub viewed: Option<Moment>,
    /// 最近一次有动静的时刻（见 [`Session::stir`]）。接过来以后接着算，不然后台命令刚跑完就换了程序的，
    /// 闲置又从更早的「答完」算起
    pub stirred: Option<Moment>,
    /// 连着的对话那时的样子（[`fr_core::agent::Brief`]）：新程序要过几秒才认回来，这期间照它报（见
    /// `Native::recall`）。读不出来就当没有，不连累别的
    pub talk: Option<serde_json::Value>,
    /// 正替人起程序：起到哪一步了，第一句话还没交给它的也在里面
    pub start: Option<Started>,
    /// 是一条 SSH 连接：连到哪一步了
    pub ssh: Option<crate::sshx::Kept>,
    /// 还没看过生效了没有的权限模式（[`Session::unproven`]）；没有是空的
    pub mode: String,
    /// 手机正看着、改了大小的：改之前的大小（见 [`Held`]）。手机重连、离开以后才改得回去
    pub held: Option<Size>,
    /// `dump` 画到第几个字节的输出：常驻进程意外退出后，Windows 的托管进程从这里起补发（见 `host`）
    pub fed: u64,
    /// 接过来以后先收到的这么多个字节是补发的
    pub again: u64,
}

/// 更早的程序（2.24 及以前）交过来的：[`Frozen`] 里那三个时刻写的是多久以前（毫秒）。
#[derive(Default, serde::Deserialize)]
pub struct FrozenAgo {
    #[serde(default)]
    quiet_ms: Option<u64>,
    #[serde(default)]
    work_ms: Option<u64>,
    /// 写了 `work_ms`（没有就是没干过）；再早的没有这一项，不知道干没干过
    #[serde(default)]
    work_known: bool,
    #[serde(default)]
    viewed_ms: Option<u64>,
}

impl FrozenAgo {
    fn at(ms: Option<u64>) -> Option<Moment> {
        ms.map(|ms| Moment::now() - Duration::from_millis(ms))
    }

    pub fn changed(&self) -> Option<Moment> {
        Self::at(self.quiet_ms)
    }

    /// 不知道干没干过的，当最后一次变化就是。
    pub fn work(&self) -> Option<Moment> {
        Self::at(match self.work_known {
            true => self.work_ms,
            false => self.work_ms.or(self.quiet_ms),
        })
    }

    pub fn viewed(&self) -> Option<Moment> {
        Self::at(self.viewed_ms)
    }
}

/// 所有的终端会话。
#[derive(Clone)]
pub struct Registry(Arc<Inner>);

struct Inner {
    sessions: Mutex<BTreeMap<String, Arc<Session>>>,
    /// 插件页面里的终端（[`Registry::open_view`]）：不是会话，除了接上、输入、改大小，谁也看不到它们
    views: Mutex<BTreeMap<String, Arc<Session>>>,
    /// 正在开的会话（见 [`Registry::open`]）；开完了叫醒 `opened` 上等着的
    opening: Mutex<Opening>,
    opened: Condvar,
    next: AtomicU64,
    spawner: Spawner,
    /// 盯着列表的线程（见 [`watch_loop`]）
    watch: Mutex<Watch>,
    /// 程序结束时调用（归档），返回归档了没有
    on_end: Mutex<Option<EndHook>>,
    /// 各终端连着的对话（见 `crate::native`）
    talks: Mutex<Option<TalksFn>>,
    /// 上一个程序交过来的终端那时连着的对话（[`Frozen::talk`]）
    recalled: Mutex<Vec<(String, serde_json::Value)>>,
    /// 上一个程序交过来的休眠会话，读回来时接着办（见 [`Registry::set_pending`]）
    pending: Mutex<Vec<Pending>>,
    /// 正替人起的程序
    starts: Starts,
    /// 会话起的名字、开它的预设（见 `crate::names`）
    names: crate::names::Names,
    /// 起名字用到的会话以外的（预设、定时任务、主机时间）；没有是空的
    context: Mutex<Option<ContextFn>>,
    /// 休眠的会话存在哪（见 [`sleep`]）；空着只在内存里
    sleep_dir: Mutex<Option<std::path::PathBuf>>,
    /// 往休眠的会话里输入时调用（起恢复的线程）
    on_wake: Mutex<Option<sleep::WakeHook>>,
    /// 下一个编号记在哪（见 [`Registry::set_id_file`]）；空着只在内存里
    id_file: Mutex<Option<std::path::PathBuf>>,
}

/// 起名字用到的会话以外的（见 [`crate::names::Context`]）。
pub type ContextFn = Box<dyn Fn() -> crate::names::Context + Send + Sync>;

/// 一个终端连着的对话的一点（[`Registry::set_talks`]）；没连着是 None。
pub type TalksFn = Box<dyn Fn(&str) -> Option<fr_core::agent::Brief> + Send + Sync>;

/// 程序结束时调用：会话和退出码，返回归档了没有。
pub type EndHook = Box<dyn Fn(&Session, Option<i32>) -> bool + Send + Sync>;

impl Inner {
    fn ended(&self, session: &Session, code: Option<i32>) -> bool {
        self.on_end
            .locked()
            .as_ref()
            .is_some_and(|hook| hook(session, code))
    }

    /// 开始恢复休眠的会话 `dormant`（见 [`Session::input`]）：交给 `on_wake`。
    fn wake(&self, dormant: &Session) {
        let found = (self.sessions.locked().get(&dormant.id))
            .filter(|other| std::ptr::eq(Arc::as_ptr(other), dormant))
            .cloned();
        match (found, self.on_wake.locked().as_ref()) {
            (Some(dormant), Some(hook)) => hook(dormant),
            // 没人管恢复（单元测试）、已经不在登记表里：不再算在恢复
            (found, _) => {
                if let Some(asleep) = found.as_ref().and_then(|found| found.asleep.as_ref()) {
                    asleep.wake_cancelled();
                }
            }
        }
    }
}

/// 正在开的会话，和升级时的「先别开了」。
#[derive(Default)]
struct Opening {
    /// 正在开的会话的名字
    keys: HashSet<String>,
    /// 正在开的有几个（没名字的也算）
    in_flight: usize,
    /// 升级要交接了，不再开新的（见 [`Registry::hold_opens`]）
    held: bool,
}

/// 开完（成没成都算）时把它从「正在开」里拿掉，叫醒等着的。
struct OpenGuard<'a> {
    inner: &'a Inner,
    key: String,
}

impl Drop for OpenGuard<'_> {
    fn drop(&mut self) {
        let mut opening = self.inner.opening.locked();
        opening.keys.remove(&self.key);
        opening.in_flight -= 1;
        drop(opening);
        self.inner.opened.notify_all();
    }
}

/// 盯着列表的线程。看列表、推出去都持着它的锁：订阅时的快照和之后的改动按先后来。
#[derive(Default)]
struct Watch {
    /// 在跑。没人订阅了它自己退出
    running: bool,
    /// 看了几次（见 [`BUSY_BEAT`]）
    beat: u64,
}

/// 列表里一个终端「变没变」看的那几样（`idle_ms` 这类相对时间不看，客户端自己往上加）。正在输出的
/// 多带一个隔几秒变一次的数，所以每隔几秒推一次：客户端靠它知道还在输出。
#[derive(Serialize)]
struct Brief {
    title: Option<String>,
    size: (u16, u16),
    alive: bool,
    attached: usize,
    last: String,
    reply: String,
    known: bool,
    busy: Option<u64>,
    programs: Option<Vec<String>>,
    ssh: Option<fr_core::protocol::SshBrief>,
    name: String,
    label: String,
    start: Option<SessionStart>,
    wait: Option<fr_core::proxy::Wait>,
    hook: Option<fr_core::protocol::HookState>,
    told: Option<term_status::Record>,
    slept: Option<fr_core::protocol::TermSlept>,
    no_sleep: bool,
    seen: bool,
    /// 终端里的 AI 程序连着的对话：认出来了、状态变了都要推
    talk: Option<fr_core::agent::Brief>,
}

fn brief(info: &TermInfo, beat: u64) -> Brief {
    Brief {
        hook: info.hook,
        told: info.told.clone(),
        name: info.name.clone(),
        label: info.label.clone(),
        start: info.start.clone(),
        title: info.title.clone(),
        size: (info.cols, info.rows),
        alive: info.alive,
        attached: info.attached,
        last: info.last.clone(),
        reply: info.reply.clone(),
        known: info.idle_ms.is_some(),
        busy: info
            .idle_ms
            .filter(|idle| *idle < BUSY.as_millis() as u64)
            .map(|_| beat / BUSY_BEAT),
        programs: info.programs.clone(),
        ssh: info.ssh.clone(),
        wait: info.wait.clone(),
        slept: info.slept.clone(),
        no_sleep: info.no_sleep,
        seen: info.seen(),
        talk: info.talk.clone(),
    }
}

/// 订阅 `glance` 的对象变没变看的：只看状态（见 [`fr_core::events::Topic::Glance`]），在不在干活照客户端
/// 算「运行中」的界线（[`fr_core::session_state::QUIET`]）。
#[derive(Serialize)]
struct StateMark<'a> {
    alive: bool,
    name: &'a str,
    label: &'a str,
    programs: Option<&'a [String]>,
    talk: Option<&'a fr_core::agent::Brief>,
    hook: Option<fr_core::protocol::HookState>,
    /// 等人做什么；在干活时写的字一直在变，不看
    told: Option<&'a term_status::Record>,
    slept: Option<&'a fr_core::protocol::TermSlept>,
    no_sleep: bool,
    seen: bool,
    working: bool,
}

fn state_mark(info: &TermInfo) -> StateMark<'_> {
    StateMark {
        alive: info.alive,
        name: &info.name,
        label: &info.label,
        programs: info.programs.as_deref(),
        talk: info.talk.as_ref(),
        hook: info.hook,
        told: (info.told.as_ref()).filter(|told| told.state != term_status::State::Working),
        slept: info.slept.as_ref(),
        no_sleep: info.no_sleep,
        seen: info.seen(),
        working: (info.work_ms)
            .is_some_and(|ms| ms < fr_core::session_state::QUIET.as_millis() as u64),
    }
}

/// 订阅 `glance` 推的对象：内容同 `sessions` 的，只在状态变了时推。
fn glance_items(list: &[TermInfo]) -> Vec<Item> {
    (list.iter())
        .map(|info| Item {
            kind: "session",
            id: info.term.clone(),
            data: serde_json::to_value(info).unwrap_or_default(),
            mark: serde_json::to_string(&state_mark(info)).ok(),
        })
        .chain(crate::native::hosted_item())
        .collect()
}

/// 订阅 `sessions` 推的对象。
fn session_items(list: &[TermInfo], beat: u64) -> Vec<Item> {
    (list.iter())
        .map(|info| Item {
            kind: "session",
            id: info.term.clone(),
            data: serde_json::to_value(info).unwrap_or_default(),
            mark: serde_json::to_string(&brief(info, beat)).ok(),
        })
        // 顺带推：主机上另有的 AI 程序、哪些程序能开成对话（插件变了它跟着变）
        .chain(crate::native::hosted_item())
        .collect()
}

/// 盯着列表的线程：有人订阅时隔一会儿看一次，推给订阅的（变了的才推，见 `events`）。列表要扫一遍
/// 进程，没人订阅就退出。
fn watch_loop(inner: Weak<Inner>, events: Arc<Events>) {
    loop {
        std::thread::sleep(WATCH_EVERY);
        let Some(inner) = inner.upgrade() else {
            return;
        };
        let registry = Registry(inner);
        let mut watch = registry.0.watch.locked();
        let (full, glanced) = (events.wanted(Topic::Sessions), events.wanted(Topic::Glance));
        // 常驻进程在停：会话一个个关掉，推过去客户端会当成都结束了、不再停在原来那个上。只让它们看到断开
        if (!full && !glanced) || registry.0.names.frozen() {
            watch.running = false;
            return;
        }
        watch.beat += 1;
        let all = registry.sessions();
        if full {
            events.publish(Topic::Sessions, Now::Items(session_items(&all, watch.beat)));
        }
        if glanced {
            events.publish(Topic::Glance, Now::Items(glance_items(&all)));
        }
    }
}

impl Registry {
    pub fn new(spawner: Spawner) -> Registry {
        Registry(Arc::new(Inner {
            sessions: Mutex::default(),
            views: Mutex::default(),
            opening: Mutex::default(),
            opened: Condvar::new(),
            next: AtomicU64::new(1),
            spawner,
            watch: Mutex::default(),
            on_end: Mutex::default(),
            talks: Mutex::default(),
            recalled: Mutex::default(),
            pending: Mutex::default(),
            starts: Starts::default(),
            names: crate::names::Names::default(),
            context: Mutex::default(),
            sleep_dir: Mutex::default(),
            on_wake: Mutex::default(),
            id_file: Mutex::default(),
        }))
    }

    /// 下一个编号记在 `path`（常驻进程启动时设）：重启以后接着往下编，不再分出以前用过的编号。客户端、
    /// 定时任务的运行记录按编号记着的（看没看过、「打开会话」）不会认到重启后新开的会话上。
    pub fn set_id_file(&self, path: std::path::PathBuf) {
        let kept = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| text.trim().parse::<u64>().ok());
        if let Some(next) = kept {
            self.set_next(next);
        }
        *self.0.id_file.locked() = Some(path);
    }

    /// 记下下一个编号（开了新会话以后）。写不进去只记日志：重启以后编号可能重用。
    fn save_next(&self) {
        let file = self.0.id_file.locked();
        let Some(path) = file.as_ref() else {
            return;
        };
        let next = self.0.next.load(Ordering::Relaxed);
        let temp = path.with_extension("tmp");
        let written =
            std::fs::write(&temp, next.to_string()).and_then(|()| std::fs::rename(&temp, path));
        if let Err(err) = written {
            crate::daemon::log(&format!("Could not persist terminal ID: {err}"));
        }
    }

    /// 会话起的名字、开它的预设记在哪（见 `crate::names`）。
    pub fn names(&self) -> &crate::names::Names {
        &self.0.names
    }

    /// 起名字用到的会话以外的从 `context` 拿。
    pub fn set_context(&self, context: ContextFn) {
        *self.0.context.locked() = Some(context);
    }

    /// 会话列表：填上起的名字、开它的预设，算好列表里写的名字（`label`）。
    pub fn sessions(&self) -> Vec<TermInfo> {
        let all = self.all();
        let mut list = self.listed(&all);
        let context = match self.0.context.locked().as_ref() {
            Some(context) => context(),
            None => crate::names::Context::default(),
        };
        let created: Vec<u64> = all.iter().map(|session| session.created).collect();
        if let Some(talks) = self.0.talks.locked().as_ref() {
            for info in &mut list {
                info.talk = talks(&info.term);
            }
        }
        // 起名字照窗口标题：里面没有会话名的照对话的
        for (info, session) in list.iter_mut().zip(&all) {
            let talk = info.talk.as_ref().map(|talk| talk.title.as_str());
            let asleep = session.asleep().map(|asleep| asleep.plan.title.as_str());
            let title = info.title.as_deref().unwrap_or_default();
            let title = titled(title, talk.or(asleep).unwrap_or_default());
            info.title = (!title.is_empty()).then(|| title.to_string());
        }
        (self.0.names).apply(&mut list, &created, &context, now_secs());
        list
    }

    /// 终端里的 AI 程序连着的对话（见 `crate::native`）：列表里带上它的一点。
    pub fn set_talks(&self, talks: TalksFn) {
        *self.0.talks.locked() = Some(talks);
    }

    /// 上一个程序交过来的终端那时连着的对话（[`Frozen::talk`]），取走。
    pub fn take_recalled(&self) -> Vec<(String, serde_json::Value)> {
        std::mem::take(&mut *self.0.recalled.locked())
    }

    /// 正替人起的程序各起到哪一步了；停手、接着写也在这里。
    pub fn starts(&self) -> &Starts {
        &self.0.starts
    }

    /// `session.set`：改会话起的名字（空的是改回默认的）、开它的预设（None 是去掉）、不自动休眠，
    /// 没给的不变。
    pub fn set(
        &self,
        id: &str,
        name: Option<&str>,
        start: Option<Option<SessionStart>>,
        no_sleep: Option<bool>,
    ) -> Result<()> {
        let session = (self.get(id)).ok_or_else(|| ApiError::not_found(tr("会话已结束")))?;
        (self.0.names).set(id, session.created, name, start, no_sleep)?;
        Ok(())
    }

    /// `session.seen`：这几个会话有人看过了，没有的跳过。
    pub fn saw(&self, ids: &[String]) {
        let seen: Vec<(&str, u64)> = (ids.iter())
            .filter_map(|id| Some((id.as_str(), self.get(id)?.created)))
            .collect();
        if !seen.is_empty() {
            self.0.names.saw(&seen);
        }
    }

    /// 程序结束时调用 `hook`（归档）。
    pub fn on_end(&self, hook: EndHook) {
        *self.0.on_end.locked() = Some(hook);
    }

    /// 开不了终端的登记表（测试用）。
    #[cfg(test)]
    pub fn unsupported() -> Registry {
        Registry::new(Box::new(|_| anyhow::bail!("当前系统上的 kuaid 不支持终端")))
    }

    /// 同 [`Self::open_made`]，不带工作树。
    #[cfg(test)]
    pub fn open(
        &self,
        params: &TermOpen,
        env: Vec<(String, String)>,
        caller: Caller,
        out: &Outbox,
    ) -> Result<Option<Arc<Session>>> {
        self.open_made(params, None, None, env, caller, out)
    }

    /// `term.open`：有同名的会话就接上，没有就开一个。`made`：为它新建的工作树（`term.open` 带 `worktree`，见 `crate::worktree`），
    /// 记下来报在列表里（[`TermInfo::made`]）；`before`：会话的编号定了、还没进列表时调用。
    pub fn open_made(
        &self,
        params: &TermOpen,
        made: Option<fr_core::worktree::Made>,
        before: Option<Before>,
        env: Vec<(String, String)>,
        caller: Caller,
        out: &Outbox,
    ) -> Result<Option<Arc<Session>>> {
        let size = Size::new(params.cols, params.rows);
        let key = session_key(&params.key);
        // 两个客户端同时开同一个名字只开出一个：同名的正在开就等它开完再看。起伪终端不拿着
        // 登记表的锁（Windows 上要等托管进程起来，最长 15 秒），期间列表、接上、结束别的终端照常
        let mut opening = self.0.opening.locked();
        let _opening = loop {
            // 升级正在交接：现在开的不会被交接过去，开了也会丢
            if opening.held {
                anyhow::bail!(tr("kuaid 正在更新。请稍后重试。"));
            }
            let existing = self
                .0
                .sessions
                .locked()
                .values()
                .find(|session| !key.is_empty() && session.key == key)
                .cloned();
            if let Some(session) = existing {
                drop(opening);
                session.attach(caller, out, size, false, Stay::opening(params.quiet));
                self.follow(&session, caller);
                return Ok(None);
            }
            if key.is_empty() || opening.keys.insert(key.clone()) {
                opening.in_flight += 1;
                drop(opening);
                break OpenGuard {
                    inner: &self.0,
                    key: key.clone(),
                };
            }
            opening = self.0.opened.wait_locked(opening);
        };
        let session = self.create(New {
            env,
            shell: params.shell.clone(),
            name: params.name.clone(),
            start: params.start.clone(),
            made,
            before,
            ..New::base(key, params.cwd.clone(), size)
        })?;
        // 先接上再开始读输出：第一个字也不会漏
        session.attach(caller, out, size, true, Stay::opening(params.quiet));
        session.backend.start(session.clone());
        Ok(Some(session))
    }

    /// `ssh.open`：有同名的会话就接上（返回 None），没有就用 `plan` 给的起一个：里面跑的是 ssh，
    /// 不是 shell。`plan` 只在要新开时才调用（它要登记密码的标记、定日志文件）。
    pub fn open_ssh(
        &self,
        open: &fr_core::protocol::SshOpen,
        size: Size,
        caller: Caller,
        out: &Outbox,
        plan: impl FnOnce() -> Result<crate::sshx::Plan>,
    ) -> Result<Option<Arc<Session>>> {
        let key = session_key(&open.key);
        let mut opening = self.0.opening.locked();
        let _opening = loop {
            if opening.held {
                anyhow::bail!(tr("kuaid 正在更新。请稍后重试。"));
            }
            let existing = self
                .0
                .sessions
                .locked()
                .values()
                .find(|session| !key.is_empty() && session.key == key)
                .cloned();
            if let Some(session) = existing {
                drop(opening);
                session.attach(caller, out, size, false, Stay::opening(open.quiet));
                self.follow(&session, caller);
                return Ok(None);
            }
            if key.is_empty() || opening.keys.insert(key.clone()) {
                opening.in_flight += 1;
                drop(opening);
                break OpenGuard {
                    inner: &self.0,
                    key: key.clone(),
                };
            }
            opening = self.0.opened.wait_locked(opening);
        };
        let plan = plan()?;
        let link = plan.link.clone();
        let created = self.create(New {
            env: plan.env,
            program: plan.program,
            ssh: Some(plan.link),
            ..New::base(key, plan.cwd.unwrap_or_else(crate::dirs::home), size)
        });
        let session = match created {
            Ok(session) => session,
            Err(err) => {
                // 没起来：登记的标记、日志不留
                link.finish(None);
                return Err(err);
            }
        };
        // 画面留着等人看是怎么断的，不进归档
        session.discard();
        session.attach(caller, out, size, true, Stay::opening(open.quiet));
        session.backend.start(session.clone());
        Ok(Some(session))
    }

    /// 起伪终端、登记一个新会话，还没开始读输出。
    fn create(&self, new: New) -> Result<Arc<Session>> {
        let New {
            key,
            cwd,
            size,
            env,
            shell,
            program,
            ssh,
            name,
            start,
            made,
            before,
        } = new;
        // 预设的配置目录设进终端的环境（见 `crate::launch_env::lift`）
        let mut env = env;
        if let Some(start) = &start {
            env.extend(crate::launch_env::lift(&start.command));
        }
        let id = self.take_id();
        let spawn = Spawn {
            term: id.clone(),
            cwd,
            size,
            env,
            shell: shell.clone(),
            program,
            key,
            created: now_secs(),
        };
        let session = self.spawn(id.clone(), spawn, ssh)?;
        // 先记下名字再放进列表：不然列表里先出现默认的名字，下一次才换
        self.0
            .names
            .opened(&id, session.created, &name, start, made, &shell);
        if let Some(before) = before {
            before(&id);
        }
        self.0.sessions.locked().insert(id, session.clone());
        Ok(session)
    }

    /// 插件页面里的终端：运行 `program`，编号照会话的编，可它不是会话：不进列表，不归档、不休眠、不起名，
    /// 不算有终端在跑，升级时不交接。丢掉返回的值就结束它。
    pub fn open_view(
        &self,
        program: Vec<String>,
        env: Vec<(String, String)>,
        cwd: String,
        size: Size,
    ) -> Result<ViewTerm> {
        {
            let mut opening = self.0.opening.locked();
            if opening.held {
                anyhow::bail!(tr("kuaid 正在更新。请稍后重试。"));
            }
            opening.in_flight += 1;
        }
        let _opening = OpenGuard {
            inner: &self.0,
            key: String::new(),
        };
        let spawn = Spawn {
            // 不告诉它在哪个终端里：编号对不上会话
            term: String::new(),
            cwd,
            size,
            env,
            shell: Vec::new(),
            program,
            key: String::new(),
            created: now_secs(),
        };
        let id = self.take_id();
        let session = self.spawn(id.clone(), spawn, None)?;
        session.discard();
        self.0.views.locked().insert(id, session.clone());
        session.backend.start(session.clone());
        Ok(ViewTerm(session))
    }

    /// 起伪终端，还没登记。
    fn spawn(
        &self,
        id: String,
        spawn: Spawn,
        ssh: Option<Arc<crate::sshx::Link>>,
    ) -> Result<Arc<Session>> {
        let backend = (self.0.spawner)(&spawn)
            .with_context(|| tf!("无法在 {dir} 中打开终端", dir = spawn.cwd.as_str()))?;
        let screen = Screen::new(spawn.size);
        let tree = match &ssh {
            Some(_) => Tree::none(),
            None => Tree::at(&spawn.cwd),
        };
        Ok(Arc::new(Session {
            id,
            key: spawn.key,
            cwd: spawn.cwd,
            tree,
            created: spawn.created,
            backend,
            sending: Mutex::default(),
            state: Mutex::new(State {
                activity: Activity::new(&screen),
                screen,
                exit: None,
                ended: None,
                entered: None,
                drafting: false,
                asked: None,
                broke: None,
                clients: Vec::new(),
                marks: Vec::new(),
                viewed: None,
                stirred: None,
                hook: None,
                turn: None,
                told: None,
                held: None,
                tall: None,
                odd: false,
                sized: None,
                heard: None,
                fed: 0,
                again: 0,
                touched: None,
                asking: None,
            }),
            registry: Arc::downgrade(&self.0),
            discard: AtomicBool::new(false),
            ssh,
            launch: Launch::default(),
            asleep: None,
        }))
    }

    /// 定时任务开的会话：没有客户端接着，叫 `key`（已经有这个名字的会话就报错）。
    pub fn open_detached(
        &self,
        key: &str,
        cwd: &str,
        size: Size,
        env: Vec<(String, String)>,
        shell: Vec<String>,
        start: Option<SessionStart>,
    ) -> Result<Arc<Session>> {
        self.open_detached_made(key, cwd, size, env, shell, start, None, None)
    }

    /// 同 [`Self::open_detached`]；`made`：为它新建的工作树（见 [`Self::open_made`]）；`before`：会话的编号
    /// 定了、还没进列表时调用。
    #[allow(clippy::too_many_arguments)]
    pub fn open_detached_made(
        &self,
        key: &str,
        cwd: &str,
        size: Size,
        env: Vec<(String, String)>,
        shell: Vec<String>,
        start: Option<SessionStart>,
        made: Option<fr_core::worktree::Made>,
        before: Option<Before>,
    ) -> Result<Arc<Session>> {
        self.open_free(New {
            env,
            shell,
            start,
            made,
            before,
            ..New::base(session_key(key), cwd.to_string(), size)
        })
    }

    /// 同 [`Self::open_detached`]，不开 shell，直接运行 `program`：它退出了会话就结束，退出码见
    /// [`Session::exit_code`]。
    pub fn open_program(
        &self,
        key: &str,
        cwd: &str,
        size: Size,
        env: Vec<(String, String)>,
        program: Vec<String>,
        start: Option<SessionStart>,
    ) -> Result<Arc<Session>> {
        self.open_free(New {
            env,
            program,
            start,
            ..New::base(session_key(key), cwd.to_string(), size)
        })
    }

    /// 总是新开一个。`new.key` 被同时新建的别人抢走了的，换这个目录没用过的序号。
    fn open_free(&self, mut new: New) -> Result<Arc<Session>> {
        {
            let mut opening = self.0.opening.locked();
            if opening.held {
                anyhow::bail!(tr("kuaid 正在更新。请稍后重试。"));
            }
            let mut keys: Vec<String> = (self.0.sessions.locked().values())
                .map(|session| session.key.clone())
                .collect();
            keys.extend(opening.keys.iter().cloned());
            if keys.contains(&new.key) {
                let dir = fr_core::session_name::split_key(&new.key).0;
                new.key = crate::tasks::free_key(&keys, dir, 2);
            }
            opening.keys.insert(new.key.clone());
            opening.in_flight += 1;
        }
        let _opening = OpenGuard {
            inner: &self.0,
            key: new.key.clone(),
        };
        let session = self.create(new)?;
        session.backend.start(session.clone());
        Ok(session)
    }

    /// 已经有的会话的名字（定时任务挑没用过的序号）。
    pub fn keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self
            .all()
            .iter()
            .map(|session| session.key.clone())
            .collect();
        keys.extend(self.0.opening.locked().keys.iter().cloned());
        keys
    }

    /// `term.attach`：接上指定的会话。`watch` 是只看（见 [`Session::attach`]）。
    pub fn attach(
        &self,
        term: &str,
        size: Size,
        watch: bool,
        caller: Caller,
        out: &Outbox,
    ) -> Result<()> {
        let session = self
            .find(term)
            .ok_or_else(|| ApiError::not_found(tr("未找到终端会话（可能已结束）")))?;
        let stay = if watch { Stay::Watch } else { Stay::Whole };
        session.attach(caller, out, size, false, stay);
        self.follow(&session, caller);
        Ok(())
    }

    /// 订阅 `sessions`、`glance`：推快照，没在盯着就开始盯（见 [`watch_loop`]）。
    pub fn join(
        &self,
        events: &Arc<Events>,
        (conn, id): (u64, u64),
        out: &Outbox,
        topic: Topic,
        since: Option<u64>,
    ) {
        let mut watch = self.0.watch.locked();
        let all = self.sessions();
        let now = match topic {
            Topic::Glance => Now::Items(glance_items(&all)),
            _ => Now::Items(session_items(&all, watch.beat)),
        };
        events.join(conn, id, out, topic, now, since);
        if !watch.running {
            watch.running = true;
            let (inner, events) = (Arc::downgrade(&self.0), events.clone());
            std::thread::spawn(move || watch_loop(inner, events));
        }
    }

    pub fn get(&self, term: &str) -> Option<Arc<Session>> {
        self.0.sessions.locked().get(term).cloned()
    }

    /// 会话，或者插件页面里的终端：客户端接上、输入、改大小用。
    pub fn find(&self, term: &str) -> Option<Arc<Session>> {
        (self.get(term)).or_else(|| self.0.views.locked().get(term).cloned())
    }

    pub(crate) fn all(&self) -> Vec<Arc<Session>> {
        self.0.sessions.locked().values().cloned().collect()
    }

    /// 各会话的编号和它的 shell 的进程号；程序已经结束的没有。
    pub fn shells(&self) -> Vec<(String, u32)> {
        let all = self.all().into_iter();
        all.filter_map(|session| Some((session.id.clone(), session.shell_pid()?)))
            .collect()
    }

    /// 会话列表，还没填名字的（见 [`Self::sessions`]）。
    #[cfg(test)]
    pub fn list(&self) -> Vec<TermInfo> {
        self.listed(&self.all())
    }

    fn listed(&self, all: &[Arc<Session>]) -> Vec<TermInfo> {
        let procs = programs::Procs::take();
        let keys: Vec<(&str, u64)> = (all.iter())
            .map(|session| (session.id.as_str(), session.created))
            .collect();
        let seen = self.0.names.seen(&keys);
        let now = Moment::now();
        (all.iter().zip(seen))
            .map(|(session, seen)| session.info(&procs, now, seen))
            .collect()
    }

    /// 现在有几个会话（含程序已经结束、还没人看过的）。
    pub fn count(&self) -> usize {
        self.0.sessions.locked().len()
    }

    /// 各个 SSH 会话的日志文件（见 [`crate::sshx::sweep`]）。
    pub fn ssh_logs(&self) -> Vec<std::path::PathBuf> {
        self.all()
            .iter()
            .filter_map(|session| Some(session.ssh.as_ref()?.log().to_path_buf()))
            .collect()
    }

    /// `term.programs`：会话里除了 shell 还有哪些程序在跑。程序已经结束、没有这个会话时是空的。
    pub fn programs(&self, term: &str) -> Vec<String> {
        match self.get(term) {
            Some(session) => session.running(&programs::Procs::take()),
            None => Vec::new(),
        }
    }

    /// 这几台远程页的主机删了：连着它们的 SSH 会话都结束（按会话实际连的主机认，不看名字）。
    /// 返回结束了几个。
    pub fn close_ssh_hosts(&self, hosts: &[String]) -> usize {
        let linked = |session: &Arc<Session>| {
            (session.ssh.as_ref()).is_some_and(|link| hosts.iter().any(|host| host == link.host()))
        };
        let ids: Vec<String> = (self.all().iter())
            .filter(|session| linked(session))
            .map(|session| session.id.clone())
            .collect();
        ids.iter().filter(|id| self.close(id)).count()
    }

    /// `session.close`：结束里面的程序，忘掉这个会话。还接着的客户端会收到退出码。
    pub fn close(&self, term: &str) -> bool {
        let Some(session) = self.0.sessions.locked().remove(term) else {
            return false;
        };
        session.discard();
        session.backend.kill();
        // 休眠的：存着的删掉，正在恢复的也结束
        if let Some(asleep) = &session.asleep {
            self.forget_asleep(term);
            if let Some(next) = asleep.next() {
                next.discard();
                next.backend.kill();
            }
        }
        true
    }

    /// 结束所有会话，等里面的程序退出，最多等 `wait`（比强杀前的宽限长一点，不理挂断的也等到
    /// 被强杀）。等的是拿出来的这些会话：原来叫停的地方先清空表、再按表里还剩几个活着的等，
    /// 表已经空了，根本没等；Linux 上过一会儿强杀靠读线程，进程先退了就没杀成。
    ///
    /// 之后不再开新的；正在开的、正在恢复的（还没进登记表）一起结束，不然常驻进程退出以后它们还在跑。
    /// 恢复到一半的，盘上的记录还在，下次启动仍是休眠的。
    pub fn close_all(&self, wait: Duration) {
        self.0.opening.locked().held = true;
        let deadline = Instant::now() + wait;
        let (mut asleep, mut ending) = (Vec::new(), Vec::<Arc<Session>>::new());
        loop {
            let mut sessions = std::mem::take(&mut *self.0.sessions.locked());
            sessions.append(&mut self.0.views.locked());
            let (dormant, live): (Vec<_>, Vec<_>) =
                (sessions.into_values()).partition(|session| session.asleep.is_some());
            asleep.extend(dormant);
            let waking = (asleep.iter())
                .filter_map(|session| session.asleep.as_ref()?.next())
                .filter(|next| !ending.iter().any(|known| Arc::ptr_eq(known, next)));
            let found: Vec<_> = live.into_iter().chain(waking).collect();
            found.iter().for_each(|session| session.backend.kill());
            ending.extend(found);
            let left = ending.iter().any(|session| session.is_alive())
                || self.0.opening.locked().in_flight > 0;
            if !left || Instant::now() >= deadline {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// 升级换程序前：插件页面里的终端跟着页面走，不交接。
    pub fn close_views(&self) {
        for session in std::mem::take(&mut *self.0.views.locked()).into_values() {
            session.backend.kill();
        }
    }

    /// 一个客户端不看了（`request` 为空：它整个断开了）。
    pub fn detach(&self, conn: u64, request: Option<u64>) {
        let views: Vec<_> = self.0.views.locked().values().cloned().collect();
        for session in self.all().into_iter().chain(views) {
            session.detach(conn, request);
        }
    }

    /// 没有钩子、没连着对话，程序自己往终端报着状态的（见 [`State::told`]）。
    pub fn told(&self) -> Vec<(String, term_status::Record)> {
        (self.all().into_iter())
            .filter(|session| session.is_alive())
            .filter_map(|session| Some((session.id.clone(), session.told()?)))
            .collect()
    }

    /// 程序结束很久、一直没人来看的会话，忘掉。隔一会儿调用一次。
    pub fn sweep(&self) {
        self.0.sessions.locked().retain(|_, session| {
            let state = session.state.locked();
            state.ended.is_none_or(|at| at.elapsed() < KEEP_ENDED)
        });
        // 有钩子报着的才扫进程：程序退出以后没人订阅列表时也要去掉（干活的时刻给定时任务、不睡眠看）
        let hooked: Vec<_> = (self.all().into_iter())
            .filter(|session| {
                let state = session.state.locked();
                state.hook.is_some() || state.told.is_some()
            })
            .collect();
        if !hooked.is_empty() {
            let procs = programs::Procs::take();
            for session in hooked {
                session.unhook_if_idle(&procs);
            }
        }
    }

    /// 升级换程序前：让每个还在跑的会话停止收输出（见 [`Backend::pause`]）。
    #[cfg_attr(not(windows), allow(dead_code))]
    /// 有一个没确认停下就把停了的都恢复，返回 false：原来不管确认没确认都接着交接，已经从
    /// 伪终端读出来、还没进旧进程屏幕的输出可能就丢了。
    pub fn pause_all(&self) -> bool {
        let mut paused: Vec<Arc<Session>> = Vec::new();
        for session in self.all() {
            if !session.is_alive() {
                continue;
            }
            if !session.backend.pause() {
                session.backend.resume();
                for session in &paused {
                    session.backend.resume();
                }
                return false;
            }
            paused.push(session);
        }
        true
    }

    /// 升级没换成：接着收。
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn resume_all(&self) {
        for session in self.all() {
            if session.is_alive() {
                session.backend.resume();
            }
        }
    }

    /// 升级交接前：不再开新的终端，等正在开的、正在恢复的完了再返回，最多等 `limit`；没等到的是 false。
    /// 之后开的会被拒绝，不会有开好了却没交接过去的（原来升级只挡住再升级，冻结之后照样开得出新终端，
    /// 客户端收到「开好了」，换了程序以后它就没了）。
    pub fn hold_opens(&self, limit: Duration) -> bool {
        let since = Instant::now();
        let mut opening = self.0.opening.locked();
        opening.held = true;
        while opening.in_flight > 0 {
            let left = limit.saturating_sub(since.elapsed());
            if left.is_zero() {
                return false;
            }
            (opening, _) = self.0.opened.wait_timeout_locked(opening, left);
        }
        true
    }

    /// 升级没成：又可以开终端、替人写了。
    pub fn release_opens(&self) {
        self.0.starts.go();
        self.0.opening.locked().held = false;
        self.0.opened.notify_all();
        self.wake_again();
    }

    /// 现在不许开终端：正要换成新程序。
    pub fn opens_held(&self) -> bool {
        self.0.opening.locked().held
    }

    /// 不许开的时候等到又许开。换成了新程序的等不到，跟着进程一起没了。
    pub fn wait_opens(&self) {
        let mut opening = self.0.opening.locked();
        while opening.held {
            opening = self.0.opened.wait_locked(opening);
        }
    }

    /// 升级换程序前：把每个会话拍下来。调用前要先让伪终端那一层停止读输出。
    pub fn freeze(&self) -> (u64, Vec<Frozen>) {
        // 休眠的存在盘上，新程序自己读（见 [`Self::restore_asleep`]）；当初没存下的现在存
        for session in self.all() {
            if let Err(err) = self.keep_asleep(&session) {
                crate::daemon::log(&format!(
                    "Could not save suspended terminal {}: {err:#}",
                    session.id
                ));
            }
        }
        // 连着的对话：新程序要过几秒才认回来
        let talks: HashMap<String, fr_core::agent::Brief> = match self.0.talks.locked().as_ref() {
            Some(talks) => (self.all().iter())
                .filter_map(|session| Some((session.id.clone(), talks(&session.id)?)))
                .collect(),
            None => HashMap::new(),
        };
        let now = Moment::now();
        let frozen = self
            .all()
            .iter()
            .filter(|session| session.asleep.is_none())
            .map(|session| {
                let mut state = session.state.locked();
                session.lower(&mut state);
                let talk = talks.get(&session.id).filter(|_| state.exit.is_none());
                Frozen {
                    id: session.id.clone(),
                    key: session.key.clone(),
                    cwd: session.cwd.clone(),
                    created: session.created,
                    size: state.screen.size(),
                    handle: match state.exit {
                        None => session.backend.handle(),
                        Some(_) => None,
                    },
                    exit: state.exit,
                    dump: state.screen.dump(),
                    marks: state.marks.clone(),
                    changed: state.activity.last_change,
                    // 刚打开、还没问过的 AI 程序启动时屏幕也在变：带过去当没干过活
                    work: (state.work(now)).filter(|_| !talk.is_some_and(|talk| talk.blank)),
                    told: (state.told.as_ref())
                        .map(|told| told.records.clone())
                        .unwrap_or_default(),
                    viewed: match state.clients.is_empty() {
                        true => state.viewed,
                        false => Some(now),
                    },
                    stirred: state.stirred(now),
                    talk: talk.and_then(|talk| serde_json::to_value(talk).ok()),
                    start: (self.0.starts.get(&session.id))
                        .filter(|_| state.exit.is_none())
                        .map(|step| Started {
                            keys: session.keystrokes(),
                            step,
                        }),
                    ssh: session.ssh.as_ref().map(|link| link.kept()),
                    mode: session.unproven().unwrap_or_default(),
                    held: state.held.as_ref().map(|held| held.base),
                    fed: state.fed,
                    again: 0,
                }
            })
            .collect();
        (self.0.next.load(Ordering::Relaxed), frozen)
    }

    /// 升级换程序后：把带过来的会话接着管起来。`backend` 是用带过来的文件描述符重建的那一层，
    /// 程序已经结束的会话给 [`Ended`]。
    pub fn adopt(&self, frozen: Frozen, backend: Box<dyn Backend>) {
        let mut screen = Screen::new(frozen.size);
        screen.advance(&frozen.dump);
        // 「记录输出」开着的 SSH 会话接着记：正写到一半的那一行从屏幕上取
        let (cols, line) = (usize::from(frozen.size.cols), screen.cursor_line());
        let alive = frozen.exit.is_none();
        let mut activity = Activity::new(&screen);
        activity.last_change = frozen.changed;
        activity.work = frozen.work;
        let before = Told {
            records: Records::default(),
            mine: None,
            state: match frozen.work {
                Some(_) => HookState::Done,
                None => HookState::Ready,
            },
            stopped: frozen.work,
            from: Moment::now(),
        };
        let told = Told::next(Some(&before), frozen.told, screen.title(), Moment::now());
        let told = told.map(|told| Told {
            stopped: frozen.work,
            ..told
        });
        let tree = match &frozen.ssh {
            Some(_) => Tree::none(),
            None => Tree::find(&frozen.cwd),
        };
        let session = Arc::new(Session {
            id: frozen.id.clone(),
            key: frozen.key,
            cwd: frozen.cwd,
            tree,
            created: frozen.created,
            backend,
            sending: Mutex::default(),
            state: Mutex::new(State {
                activity,
                screen,
                exit: frozen.exit,
                ended: frozen.exit.map(|_| Moment::now()),
                entered: None,
                drafting: false,
                asked: None,
                broke: None,
                clients: Vec::new(),
                marks: frozen.marks,
                viewed: frozen.viewed,
                stirred: frozen.stirred,
                // 钩子报的不带过来：下一次报来以前看屏幕（干活的时刻带过来了）
                hook: None,
                turn: None,
                told,
                // 那条连接跟着上一个程序断了：没人接着看就改回去
                held: frozen.held.map(|base| Held {
                    conn: 0,
                    base,
                    left: Some(Moment::now()),
                }),
                tall: None,
                odd: false,
                sized: None,
                heard: None,
                fed: frozen.fed,
                again: frozen.fed + frozen.again,
                touched: None,
                asking: None,
            }),
            registry: Arc::downgrade(&self.0),
            // SSH 会话不归档
            discard: AtomicBool::new(frozen.ssh.is_some()),
            ssh: (frozen.ssh).map(|kept| crate::sshx::Link::adopt(kept, cols, line)),
            launch: Launch {
                keys: AtomicU64::new(frozen.start.as_ref().map_or(0, |start| start.keys)),
                mode: Mutex::new(Some(frozen.mode).filter(|mode| !mode.is_empty())),
                ..Launch::default()
            },
            asleep: None,
        });
        match (frozen.start, frozen.talk) {
            // 还没起好的由接着起的那边报
            (Some(start), _) => self.0.starts.keep(&frozen.id, start.step),
            (None, Some(talk)) => (self.0.recalled.locked()).push((frozen.id.clone(), talk)),
            (None, None) => {}
        }
        self.0.sessions.locked().insert(frozen.id, session.clone());
        if alive {
            session.backend.start(session.clone());
        }
    }

    /// 取一个新的会话编号。
    pub fn take_id(&self) -> String {
        let id = format!("t{}", self.0.next.fetch_add(1, Ordering::Relaxed));
        self.save_next();
        id
    }

    /// 升级换程序后接着编号。
    pub fn set_next(&self, next: u64) {
        self.0.next.fetch_max(next, Ordering::Relaxed);
    }
}

/// 插件页面里的终端；丢掉就结束里面的程序。
pub struct ViewTerm(Arc<Session>);

impl ViewTerm {
    pub fn id(&self) -> &str {
        &self.0.id
    }
}

impl Drop for ViewTerm {
    fn drop(&mut self) {
        if let Some(inner) = self.0.registry.upgrade() {
            inner.views.locked().remove(&self.0.id);
        }
        self.0.backend.kill();
    }
}

/// 新会话的编号定了、还没进列表时要做的事（见 [`Registry::open_detached_made`]）。
pub type Before = Box<dyn FnOnce(&str) + Send>;

/// 开一个新会话要的（见 [`Registry::create`]）。
struct New {
    key: String,
    cwd: String,
    size: Size,
    env: Vec<(String, String)>,
    shell: Vec<String>,
    program: Vec<String>,
    ssh: Option<Arc<crate::sshx::Link>>,
    /// 开它时给的名字、预设，为它新建的工作树（见 `crate::names`）
    name: String,
    start: Option<SessionStart>,
    made: Option<fr_core::worktree::Made>,
    before: Option<Before>,
}

impl New {
    fn base(key: String, cwd: String, size: Size) -> New {
        New {
            key,
            cwd,
            size,
            env: Vec::new(),
            shell: Vec::new(),
            program: Vec::new(),
            ssh: None,
            name: String::new(),
            start: None,
            made: None,
            before: None,
        }
    }
}

/// 程序已经结束的会话用的那一层：什么都不做。
pub struct Ended;

impl Backend for Ended {
    fn start(&self, _: Arc<Session>) {}
    fn write(&self, _: Vec<u8>) {}
    fn resize(&self, _: Size) {}
    fn kill(&self) {}
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use fr_core::protocol;
    use std::io::{BufReader, PipeReader};

    #[test]
    fn 会话的名字_目录统一写法_主机的编号照原样() {
        assert_eq!(session_key("ssh/net.list.nWeb"), "ssh/net.list.nWeb");
        let dir = match cfg!(windows) {
            true => "c:/work/app",
            false => "C:\\Work\\App",
        };
        assert_eq!(session_key("C:\\Work\\App"), dir);
    }

    /// 假的伪终端：记下写给它的东西，输出和结束由测试自己喂。
    #[derive(Default)]
    pub(crate) struct Fake {
        pub written: Mutex<Vec<u8>>,
        pub size: Mutex<Option<Size>>,
        pub killed: Mutex<bool>,
        pub session: Mutex<Option<Arc<Session>>>,
        /// 假装在跑的程序
        pub programs: Mutex<Vec<String>>,
    }

    impl Backend for Arc<Fake> {
        fn start(&self, session: Arc<Session>) {
            *self.session.locked() = Some(session);
        }

        fn write(&self, bytes: Vec<u8>) {
            self.written.locked().extend_from_slice(&bytes);
        }

        fn resize(&self, size: Size) {
            *self.size.locked() = Some(size);
        }

        fn kill(&self) {
            *self.killed.locked() = true;
        }

        fn programs(&self, _: &programs::Procs) -> Vec<String> {
            self.programs.locked().clone()
        }

        fn handle(&self) -> Option<(i32, i32)> {
            Some((7, 4242))
        }
    }

    /// 开出来的假终端都记在返回的列表里。
    pub(crate) fn fake_registry() -> (Registry, Arc<Mutex<Vec<Arc<Fake>>>>) {
        let fakes: Arc<Mutex<Vec<Arc<Fake>>>> = Arc::default();
        let made = fakes.clone();
        let registry = Registry::new(Box::new(move |_| {
            let fake = Arc::new(Fake::default());
            made.locked().push(fake.clone());
            Ok(Box::new(fake) as Box<dyn Backend>)
        }));
        (registry, fakes)
    }

    /// 一个客户端的收件箱：读发给它的消息。
    pub(crate) struct Inbox(BufReader<PipeReader>);

    pub(crate) fn mailbox() -> (Outbox, Inbox) {
        let (reader, writer) = std::io::pipe().unwrap();
        (Outbox::new(writer), Inbox(BufReader::new(reader)))
    }

    impl Inbox {
        pub(crate) fn next(&mut self) -> (Response, Vec<u8>) {
            protocol::read_message::<_, Response>(&mut self.0)
                .unwrap()
                .expect("连接关了")
        }

        /// 流的第一条：会话的编号、是不是新开的。
        pub(crate) fn opened(&mut self) -> TermOpened {
            let (response, _) = self.next();
            assert!(response.chunk);
            serde_json::from_value(response.result.unwrap()).unwrap()
        }
    }

    /// 现在这一版的客户端。
    fn caller(conn: u64, request: u64) -> Caller {
        Caller { conn, request }
    }

    fn open(registry: &Registry, key: &str, conn: u64, request: u64, out: &Outbox) {
        let params = TermOpen {
            key: key.into(),
            cwd: "/repo".into(),
            cols: 20,
            rows: 4,
            ..TermOpen::default()
        };
        registry
            .open(&params, Vec::new(), caller(conn, request), out)
            .unwrap();
    }

    /// 把收到的输出在一个空白的终端里画出来，取第一行的字。
    fn first_line(bytes: &[u8]) -> String {
        let mut screen = Screen::new(Size::new(20, 4));
        screen.advance(bytes);
        screen.line_text(0)
    }

    #[test]
    fn 里面在跑的程序_结束以后和没有的会话都是空的() {
        let (registry, fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        open(&registry, "/repo", 1, 10, &out);
        let term = inbox.opened().term;
        let fake = fakes.locked()[0].clone();
        assert!(registry.programs(&term).is_empty(), "shell 闲着");
        *fake.programs.locked() = vec!["claude".into()];
        assert_eq!(registry.programs(&term), ["claude"]);
        // 程序结束了：会话还在（等人来看），但没有在跑的了
        registry.detach(1, None);
        let session = fake.session.locked().clone().unwrap();
        session.finish(Some(0));
        assert_eq!(registry.list().len(), 1);
        assert!(registry.programs(&term).is_empty());
        assert!(registry.programs("no-such-term").is_empty());
    }

    #[test]
    fn 没有子进程_敲过命令还没出提示符_windows_上算在跑() {
        let (registry, _fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        open(&registry, "/repo", 1, 10, &out);
        let term = inbox.opened().term;
        let session = registry.get(&term).unwrap();
        // 刚开、提示符还没出来：没敲过命令，不算
        assert!(registry.programs(&term).is_empty());
        session.output(br"PS C:\> Start-Sleep 15");
        session.input(b"\r".to_vec());
        session.output(b"\r\n");
        // PowerShell 自己执行的命令不起子进程，只有 Windows 上这样看
        let busy: &[&str] = match cfg!(windows) {
            true => &[""],
            false => &[],
        };
        assert_eq!(registry.programs(&term), busy);
        assert_eq!(registry.list()[0].programs.as_deref().unwrap(), busy);
        session.output(br"PS C:\> ");
        assert!(registry.programs(&term).is_empty(), "提示符出来了");
    }

    #[test]
    fn 输出转给接着的客户端_断开以后程序接着跑_再接上能还原() {
        let (registry, fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        open(&registry, "/repo", 1, 10, &out);
        let opened = inbox.opened();
        assert!(opened.created);
        let fake = fakes.locked()[0].clone();
        let session = fake.session.locked().clone().expect("没有开始读输出");

        session.output(b"hello");
        let (response, payload) = inbox.next();
        assert_eq!((response.id, response.chunk), (10, true));
        assert_eq!(payload, b"hello");

        // 断开（客户端退出了）：程序没被杀，之后的输出记在屏幕里
        registry.detach(1, None);
        session.output(b" world");
        assert!(!*fake.killed.locked());
        assert_eq!(registry.list()[0].attached, 0);

        // 另一条连接用同一个名字再开：接上的是原来那个，先收到还原出来的屏幕
        let (out2, mut inbox2) = mailbox();
        open(&registry, "/repo", 2, 5, &out2);
        let again = inbox2.opened();
        assert_eq!((again.term, again.created), (opened.term.clone(), false));
        assert_eq!(fakes.locked().len(), 1, "不应该再开一个");
        let (_, dump) = inbox2.next();
        assert_eq!(first_line(&dump), "hello world");
        session.output(b"!");
        assert_eq!(inbox2.next().1, b"!");

        // 敲的字、改的大小交给伪终端
        registry.get(&opened.term).unwrap().input(b"ls\r".to_vec());
        assert_eq!(*fake.written.locked(), b"ls\r");
        registry
            .get(&opened.term)
            .unwrap()
            .resize(Size::new(30, 8), None);
        assert_eq!(*fake.size.locked(), Some(Size::new(30, 8)));
    }

    /// 那一头不看了已经过了 [`HOLD_GRACE`]（还看着的不动）。
    fn left_long_ago(session: &Session) {
        if let Some(held) = session.state.locked().held.as_mut() {
            held.left = held.left.map(|_| Moment::now() - HOLD_GRACE);
        }
    }

    #[test]
    fn 手机看着时改的大小_不看了改回原来的() {
        let (registry, fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        open(&registry, "/repo", 1, 10, &out);
        let term = inbox.opened().term;
        let fake = fakes.locked()[0].clone();
        let session = registry.get(&term).unwrap();
        let size = || *fake.size.locked();
        let (desk, phone) = (Size::new(30, 8), Size::new(12, 6));
        session.resize(desk, None);
        // 手机（连接 2）先改大小再只看地接上
        let mut inboxes = Vec::new();
        let mut watch = |conn: u64, request: u64| {
            let (out, inbox) = mailbox();
            registry
                .attach(&term, Size::new(0, 0), true, caller(conn, request), &out)
                .unwrap();
            inboxes.push(inbox);
        };
        session.resize(phone, Some(2));
        watch(2, 7);
        assert_eq!(size(), Some(phone));
        left_long_ago(&session);
        session.tick();
        assert_eq!(size(), Some(phone), "还看着");

        // 切走：过一会儿才改回去，一直有输出时也改
        registry.detach(2, Some(7));
        session.tick();
        assert_eq!(size(), Some(phone), "刚断开（可能是重接）");
        left_long_ago(&session);
        session.output(b"x");
        assert_eq!(size(), Some(desk));
        assert_eq!(registry.list()[0].cols, 30);

        // 断开后马上接回来（重接）：不改回
        session.resize(phone, Some(2));
        watch(2, 8);
        registry.detach(2, Some(8));
        watch(2, 9);
        left_long_ago(&session);
        session.tick();
        assert_eq!(size(), Some(phone));

        // 电脑上往里输入改了大小：归电脑，手机走了也不改
        session.resize(Size::new(40, 10), None);
        registry.detach(2, None);
        left_long_ago(&session);
        session.tick();
        assert_eq!(size(), Some(Size::new(40, 10)));

        // 两台手机先后看：都走了才改回最早的
        session.resize(phone, Some(3));
        watch(3, 1);
        session.resize(Size::new(10, 5), Some(4));
        watch(4, 1);
        registry.detach(3, None);
        left_long_ago(&session);
        session.tick();
        assert_eq!(size(), Some(Size::new(10, 5)));
        registry.detach(4, None);
        left_long_ago(&session);
        session.tick();
        assert_eq!(size(), Some(Size::new(40, 10)));

        // 改了大小却没接上：也改回去
        session.resize(phone, Some(5));
        left_long_ago(&session);
        session.tick();
        assert_eq!(size(), Some(Size::new(40, 10)));

        // 正经接上来的（电脑）按它的大小，手机走了不改
        session.resize(phone, Some(6));
        watch(6, 1);
        let (out7, _inbox7) = mailbox();
        registry
            .attach(&term, desk, false, caller(7, 1), &out7)
            .unwrap();
        assert_eq!(size(), Some(desk));
        registry.detach(6, None);
        left_long_ago(&session);
        session.tick();
        assert_eq!(size(), Some(desk));
    }

    #[test]
    fn 发出去的_字上了屏幕才按回车_给_ai_程序的末尾是补全记号的补空格() {
        let (registry, fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        open(&registry, "/repo", 1, 10, &out);
        let term = inbox.opened().term;
        let fake = fakes.locked()[0].clone();
        let session = registry.get(&term).unwrap();
        session.output(b"\x1b[?2004h");
        let written = || String::from_utf8(fake.written.locked().clone()).unwrap();
        // 不是 AI 程序（可能在问密码）：给什么是什么
        session.send("p@ss", true, true);
        assert_eq!(written(), "\x1b[200~p@ss\x1b[201~\r");
        fake.written.locked().clear();

        *fake.programs.locked() = vec!["claude".into()];
        let from = Instant::now();
        std::thread::scope(|scope| {
            let sending = scope.spawn(|| session.send("看 @a.txt", true, true));
            while written().is_empty() {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(written(), "\x1b[200~看 @a.txt \x1b[201~", "回车还没按");
            session.output("> 看 @a.txt".as_bytes());
            sending.join().unwrap();
        });
        assert!(from.elapsed() < PASTE_SEEN, "看到字就不用等满");
        assert_eq!(written(), "\x1b[200~看 @a.txt \x1b[201~\r");
        // 不按回车的不补
        fake.written.locked().clear();
        session.send("看 @a.txt", true, false);
        assert_eq!(written(), "\x1b[200~看 @a.txt\x1b[201~");
    }

    #[test]
    fn 粘贴几行_收不到标记的程序那里换成一行行敲_粘贴的换行不算按回车() {
        let (registry, fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        open(&registry, "/repo", 1, 10, &out);
        let term = inbox.opened().term;
        let fake = fakes.locked()[0].clone();
        let session = registry.get(&term).unwrap();
        session.output(b"\x1b[?2004h");
        let sent = |program: &str, text: &str| {
            *fake.programs.locked() = vec![program.into()];
            session.insert(text);
            String::from_utf8(std::mem::take(&mut *fake.written.locked())).unwrap()
        };
        let marked = "\x1b[200~好\r的\r嗯\x1b[201~";
        assert_eq!(sent("claude", "好\n的\n嗯"), marked);
        let typed = match cfg!(windows) {
            true => "好\x1b\r的\x1b\r嗯",
            false => marked,
        };
        assert_eq!(sent("codex", "好\n的\n嗯"), typed);
        // 只有一行的不用换
        assert_eq!(sent("codex", "一行"), "\x1b[200~一行\x1b[201~");
        let asked = || session.state.locked().asked;
        assert!(asked().is_none(), "粘贴的换行不算");
        session.typed(b"\r".to_vec());
        assert!(asked().is_some());
    }

    #[test]
    fn 回车时记下输入区里的消息_推给接着的_再接上时先收到() {
        let marks_of = |response: Response| -> Vec<String> {
            let marks: TermMarks = serde_json::from_value(response.result.unwrap()).unwrap();
            marks.marks.into_iter().map(|mark| mark.text).collect()
        };
        let (registry, fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        open(&registry, "/repo", 1, 10, &out);
        let term = inbox.opened().term;
        let fake = fakes.locked()[0].clone();
        let session = registry.get(&term).unwrap();
        session.output(br"PS C:\> git status");
        inbox.next();
        // 只是一个回车：记下，推给客户端，再写给程序
        session.input(b"\r".to_vec());
        let (response, _) = inbox.next();
        assert_eq!((response.id, response.chunk), (10, true));
        assert_eq!(marks_of(response), ["git status"]);
        assert_eq!(*fake.written.locked(), b"\r");
        // 粘贴里带的回车、空着的提示符按回车：不记
        session.output(b"\r\nPS C:\\> ");
        inbox.next();
        session.input(b"ls\r".to_vec());
        session.input(b"\r".to_vec());
        // 全屏程序里按回车：不记
        session.output(b"\x1b[?1049hPS C:\\> vim");
        inbox.next();
        session.input(b"\r".to_vec());
        session.output(b"\x1b[?1049l");
        inbox.next();
        assert_eq!(*fake.written.locked(), b"\rls\r\r\r");
        // 再接上：会话的编号后面紧跟着记着的消息
        registry.detach(1, None);
        let (out2, mut inbox2) = mailbox();
        open(&registry, "/repo", 2, 5, &out2);
        inbox2.opened();
        assert_eq!(marks_of(inbox2.next().0), ["git status"]);
        // 最多留 TERM_MARKS 条，丢掉最早的
        for n in 0..protocol::TERM_MARKS {
            session.output(format!("\r\nPS C:\\> echo {n}").as_bytes());
            session.input(b"\r".to_vec());
        }
        let kept = session.state.locked().marks.clone();
        assert_eq!(kept.len(), protocol::TERM_MARKS);
        assert_eq!(kept[0].text, "echo 0");
        assert!(kept.windows(2).all(|pair| pair[0].at <= pair[1].at));
    }

    /// 后接上的客户端：还原分两段，编号后面紧跟着记着的消息刻度；之后新记的每个客户端都收到。
    #[test]
    fn 后接上的客户端_分段还原_收到消息刻度() {
        let marks_of = |response: Response| -> Vec<String> {
            let marks: TermMarks = serde_json::from_value(response.result.unwrap()).unwrap();
            marks.marks.into_iter().map(|mark| mark.text).collect()
        };
        let (registry, _) = fake_registry();
        let (out, mut inbox) = mailbox();
        open(&registry, "/repo", 1, 10, &out);
        let term = inbox.opened().term;
        let session = registry.get(&term).unwrap();
        // 往回翻的记录里有字：接上时分两段
        for n in 0..8 {
            session.output(format!("line {n}\r\n").as_bytes());
            inbox.next();
        }
        session.output(br"PS C:\> git status");
        inbox.next();
        session.input(b"\r".to_vec());
        assert_eq!(marks_of(inbox.next().0), ["git status"]);

        let (second_out, mut second) = mailbox();
        registry
            .attach(&term, Size::new(20, 4), false, caller(3, 6), &second_out)
            .unwrap();
        assert_eq!(second.opened().restore.len(), 2);
        assert_eq!(marks_of(second.next().0), ["git status"]);
        second.next();
        let (_, full) = second.next();
        let dump = session.state.locked().screen.dump();
        assert!(full.ends_with(&dump), "第二段是整份");

        // 再记一条：两个客户端都收到
        session.output(b"\r\nPS C:\\> ls");
        inbox.next();
        second.next();
        session.input(b"\r".to_vec());
        assert_eq!(marks_of(inbox.next().0), ["git status", "ls"]);
        assert_eq!(marks_of(second.next().0), ["git status", "ls"]);
    }

    #[test]
    fn 接上时大小不一样就先改大小() {
        let (registry, fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        open(&registry, "/repo", 1, 1, &out);
        let term = inbox.opened().term;
        registry.detach(1, None);
        let (out2, mut inbox2) = mailbox();
        registry
            .attach(&term, Size::new(50, 10), false, caller(2, 1), &out2)
            .unwrap();
        inbox2.opened();
        let fake = fakes.locked()[0].clone();
        assert_eq!(*fake.size.locked(), Some(Size::new(50, 10)));
        assert_eq!((registry.list()[0].cols, registry.list()[0].rows), (50, 10));
    }

    #[test]
    fn 程序结束_有人看着就忘掉_没人看着先留着() {
        let (registry, fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        open(&registry, "a", 1, 1, &out);
        inbox.opened();
        let session = fakes.locked()[0].session.locked().clone().unwrap();
        session.finish(Some(3));
        let (response, _) = inbox.next();
        assert!(!response.chunk);
        let exit: TermExit = serde_json::from_value(response.result.unwrap()).unwrap();
        assert_eq!(exit.exit, Some(3));
        assert_eq!(registry.count(), 0);

        // 没人接着的时候结束：留着，下一个来看的人收到最后的画面和退出码，然后才忘掉
        open(&registry, "b", 1, 2, &out);
        inbox.opened();
        let session = fakes.locked()[1].session.locked().clone().unwrap();
        registry.detach(1, Some(2));
        session.output(b"bye");
        session.finish(None);
        assert_eq!(registry.count(), 1);
        assert!(!registry.list()[0].alive);
        open(&registry, "b", 1, 3, &out);
        assert!(!inbox.opened().created);
        assert_eq!(first_line(&inbox.next().1), "bye");
        let (response, _) = inbox.next();
        let exit: TermExit = serde_json::from_value(response.result.unwrap()).unwrap();
        assert_eq!(exit.exit, None);
        assert_eq!(registry.count(), 0);
        // 同一个名字再开，是新的
        open(&registry, "b", 1, 4, &out);
        assert!(inbox.opened().created);
    }

    #[test]
    fn 没人接着时替终端回答程序的提问() {
        let (registry, fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        open(&registry, "/repo", 1, 1, &out);
        inbox.opened();
        let fake = fakes.locked()[0].clone();
        let session = fake.session.locked().clone().unwrap();
        // 有客户端接着：由客户端的终端回答，这里不回
        session.output(b"\x1b[6n");
        assert!(fake.written.locked().is_empty());
        registry.detach(1, None);
        session.output(b"\x1b[6n");
        assert_eq!(*fake.written.locked(), b"\x1b[1;1R");
    }

    #[test]
    fn 结束会话() {
        let (registry, fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        open(&registry, "/repo", 1, 1, &out);
        let term = inbox.opened().term;
        assert!(registry.close(&term));
        assert!(*fakes.locked()[0].killed.locked());
        assert_eq!(registry.count(), 0);
        assert!(!registry.close(&term));
        // 程序真的退出时，还接着的客户端收到退出码
        let session = fakes.locked()[0].session.locked().clone().unwrap();
        session.finish(None);
        assert!(!inbox.next().0.chunk);
    }

    #[test]
    fn 程序一直刷屏时客户端一直收得到_停发了也会接着发() {
        let (registry, fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        open(&registry, "/repo", 1, 1, &out);
        let session = fakes.locked()[0].session.locked().clone().unwrap();
        // 客户端一直在收，记下每一刻收到了多少
        let received = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counting = received.clone();
        std::thread::spawn(move || {
            inbox.opened();
            loop {
                let (_, payload) = inbox.next();
                counting.fetch_add(payload.len(), std::sync::atomic::Ordering::Relaxed);
            }
        });
        // 程序刷 3 秒屏，比管道收得快
        let block = b"flood line flood line flood line\r\n".repeat(2000);
        let started = Instant::now();
        let mut halfway = 0;
        while started.elapsed() < Duration::from_secs(3) {
            session.output(&block);
            session.tick();
            if halfway == 0 && started.elapsed() > Duration::from_millis(1500) {
                halfway = received.load(std::sync::atomic::Ordering::Relaxed);
            }
        }
        let late = received.load(std::sync::atomic::Ordering::Relaxed) - halfway;
        assert!(
            late > 1 << 20,
            "后一半时间只收到 {late} 字节，停发以后没接着发"
        );
    }

    #[test]
    fn 客户端收得太慢就停发_积着的收完以后从现在的屏幕接着() {
        let (registry, fakes) = fake_registry();
        // 这个客户端的管道先没人读
        let (out, mut inbox) = mailbox();
        open(&registry, "/repo", 1, 1, &out);
        let session = fakes.locked()[0].session.locked().clone().unwrap();
        let block = vec![b'x'; 1 << 20];
        for _ in 0..64 {
            session.output(&block);
        }
        // 程序没被卡住（上面的循环跑完了），那个客户端还接着，只是停发了
        assert_eq!(registry.list()[0].attached, 1);
        assert!(out.queued() < 16 << 20, "停发以后还在往里放");
        session.output(b"\x1b[2J\x1b[Hfirst\r\nsecond");
        // 客户端开始收：先是积着的，然后是重置加现在的屏幕，之后的输出照常
        let (done, result) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            inbox.opened();
            let (mut screen, mut skipped) = (Screen::new(Size::new(20, 4)), 0);
            loop {
                let (response, payload) = inbox.next();
                assert!(response.chunk && response.error.is_none());
                // 停发前积着的那些不用画：后面先重置
                if payload.iter().all(|&byte| byte == b'x') {
                    skipped += payload.len();
                    continue;
                }
                screen.advance(&payload);
                if payload.ends_with(b"!") {
                    let _ = done.send((screen.line_text(0), screen.line_text(1), skipped));
                    return;
                }
            }
        });
        let started = Instant::now();
        while out.queued() > out.resume_at() {
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "积着的一直发不出去"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        session.tick();
        session.output(b"!");
        let (first, second, skipped) = result
            .recv_timeout(Duration::from_secs(60))
            .expect("没收到重置以后的输出");
        assert_eq!((first.as_str(), second.as_str()), ("first", "second!"));
        // 停发以后的没发：收到的只有停发前积着的那些
        assert!(skipped < 16 << 20, "{skipped}");
        assert_eq!(registry.list()[0].attached, 1);
    }

    #[test]
    fn 停发了的客户端在程序结束时先补上最后的画面() {
        let (registry, fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        open(&registry, "/repo", 1, 1, &out);
        let session = fakes.locked()[0].session.locked().clone().unwrap();
        let block = vec![b'x'; 1 << 20];
        for _ in 0..64 {
            session.output(&block);
        }
        session.output(b"\x1b[2J\x1b[Hbye");
        session.finish(Some(0));
        inbox.opened();
        let mut screen = Screen::new(Size::new(20, 4));
        loop {
            let (response, payload) = inbox.next();
            if !response.chunk {
                let exit: TermExit = serde_json::from_value(response.result.unwrap()).unwrap();
                assert_eq!(exit.exit, Some(0));
                break;
            }
            if !payload.iter().all(|&byte| byte == b'x') {
                screen.advance(&payload);
            }
        }
        assert_eq!(screen.line_text(0), "bye");
    }

    #[test]
    fn 升级时拍下来再接着管() {
        let (registry, fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        open(&registry, "/repo", 1, 1, &out);
        let term = inbox.opened().term;
        let session = fakes.locked()[0].session.locked().clone().unwrap();
        session.output(b"\x1b[32mbefore upgrade\x1b[m");
        // 正替人起程序，人敲过一下
        registry.starts().keep(&term, serde_json::json!("第一步"));
        session.typed(b"x".to_vec());
        let keys = session.keystrokes();
        session.prove("plan");
        let (next, mut frozen) = registry.freeze();
        assert_eq!(frozen.len(), 1);
        assert_eq!(frozen[0].handle, Some((7, 4242)));
        assert!(frozen[0].changed.is_some(), "屏幕变过：带上什么时候变的");
        assert_eq!(frozen[0].work, None, "没人按回车的一下子不算干活");
        frozen[0].changed = Some(Moment::now() - Duration::from_secs(35));

        // 新程序里：按拍下来的重建
        let (fresh, _) = fake_registry();
        fresh.set_next(next);
        let fake = Arc::new(Fake::default());
        fresh.adopt(frozen.remove(0), Box::new(fake.clone()));
        assert!(fake.session.locked().is_some(), "没有接着读输出");
        assert_eq!(fresh.starts().get(&term), Some("第一步".into()));
        assert_eq!((keys, fresh.get(&term).unwrap().keystrokes()), (1, 1));
        let unproven = fresh.get(&term).unwrap().unproven();
        assert_eq!(unproven.as_deref(), Some("plan"), "还要看生效了没有");
        // 屏幕多久没变接着算（定时任务的用时靠它）
        let quiet = fresh.get(&term).unwrap().glance().quiet.unwrap();
        assert!((35..45).contains(&quiet.as_secs()), "{quiet:?}");
        // 没干过的接过来还是没干过，不退回最后一次变化
        assert_eq!(fresh.list()[0].work_ms, None);
        let (out2, mut inbox2) = mailbox();
        open(&fresh, "/repo", 9, 1, &out2);
        let again = inbox2.opened();
        assert_eq!((again.term, again.created), (term, false));
        assert_eq!(first_line(&inbox2.next().1), "before upgrade");
        // 新开的会话编号接着往下排，不和带过来的重
        open(&fresh, "/other", 9, 2, &out2);
        assert_eq!(inbox2.opened().term, format!("t{next}"));
    }

    #[test]
    fn 升级以后_做完就看过的还是看过_没看过的还是没看过() {
        use fr_core::protocol::HookEvent;
        let dir = std::env::temp_dir().join(format!("kuaid-seen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let names = dir.join("names.json");
        let moment = || std::thread::sleep(Duration::from_millis(30));
        let (registry, fakes) = fake_registry();
        registry.names().load(names.clone());
        let (out, mut inbox) = mailbox();
        let mut ids = Vec::new();
        for (index, repo) in ["/seen", "/unseen"].into_iter().enumerate() {
            open(&registry, repo, 1, index as u64 + 1, &out);
            ids.push(inbox.opened().term);
            *fakes.locked()[index].programs.locked() = vec!["claude".to_string()];
            let session = fakes.locked()[index].session.locked().clone().unwrap();
            session.hook("claude", HookEvent::Work);
            session.hook("claude", HookEvent::Stop);
        }
        moment();
        registry.saw(&ids[..1]);
        let seen = |registry: &Registry| -> Vec<bool> {
            let list = registry.sessions();
            assert!(list.iter().all(|info| info.work_ms.is_some()), "都干过活");
            list.iter().map(TermInfo::seen).collect()
        };
        assert_eq!(seen(&registry), [true, false]);
        // 第三个刚打开 Codex、还没问过：不带干活的时刻
        open(&registry, "/fresh", 1, 3, &out);
        let fresh_id = inbox.opened().term;
        let asked = fakes.locked()[2].session.locked().clone().unwrap();
        asked.typed(b"codex\r".to_vec());
        asked.output(b"OpenAI Codex");
        assert!(asked.last_work().is_some());
        registry.set_talks(Box::new(move |term| {
            Some(fr_core::agent::Brief {
                blank: term == fresh_id,
                ..Default::default()
            })
        }));

        let (_, mut frozen) = registry.freeze();
        let talk = frozen[0].talk.clone();
        let blank = frozen.pop().unwrap();
        assert_eq!(blank.work, None);
        assert_eq!(blank.talk.unwrap()["blank"], true, "连着的对话带过去");
        moment();
        moment();
        let (fresh, _) = fake_registry();
        fresh.names().load(names);
        for mut one in frozen {
            let fake = Arc::new(Fake::default());
            *fake.programs.locked() = vec!["claude".to_string()];
            // 经交接文件：写出去、读回来
            one.work = one.work.map(|at| Moment::from_unix_ms(at.unix_ms()));
            fresh.adopt(one, Box::new(fake));
        }
        let recalled = fresh.take_recalled();
        assert_eq!(recalled.len(), 2);
        assert_eq!(recalled[0], (ids[0].clone(), talk.unwrap()));
        assert!(fresh.take_recalled().is_empty(), "取走了");
        assert_eq!(seen(&fresh), [true, false]);
        // Claude Code 做完一分钟后报一次闲着：不当成没干过活
        for id in &ids {
            fresh.get(id).unwrap().hook("claude", HookEvent::Idle);
        }
        assert_eq!(seen(&fresh), [true, false]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 升级交接时不开新终端_没成接着开() {
        let (registry, _) = fake_registry();
        let (out, mut inbox) = mailbox();
        assert!(registry.hold_opens(Duration::ZERO));
        let params = TermOpen {
            key: "/repo".into(),
            cwd: "/repo".into(),
            cols: 20,
            rows: 4,
            ..TermOpen::default()
        };
        let refused = registry.open(&params, Vec::new(), caller(1, 1), &out);
        assert!(refused.is_err());
        assert!(registry.list().is_empty());
        registry.release_opens();
        open(&registry, "/repo", 1, 2, &out);
        assert!(inbox.opened().created);
    }

    #[test]
    fn 只看的客户端不改大小_不算接着的() {
        let (registry, fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        open(&registry, "/repo", 1, 1, &out);
        let term = inbox.opened().term;
        let fake = fakes.locked()[0].clone();
        let session = fake.session.locked().clone().unwrap();
        session.output(b"hello");
        inbox.next();

        // 只看：大小给得不一样也不改，先收到现在的屏幕，之后的输出照收
        let (watch_out, mut watcher) = mailbox();
        registry
            .attach(&term, Size::new(50, 10), true, caller(2, 7), &watch_out)
            .unwrap();
        assert!(!watcher.opened().created);
        assert_eq!(*fake.size.locked(), None);
        assert_eq!((registry.list()[0].cols, registry.list()[0].rows), (20, 4));
        assert_eq!(first_line(&watcher.next().1), "hello");
        session.output(b"!");
        assert_eq!(watcher.next().1, b"!");
        assert_eq!(registry.list()[0].attached, 1, "只看的不算接着的");

        // 正经接着的那个走了，只剩只看的：程序问终端的话还是由 kuaid 回答
        registry.detach(1, None);
        assert_eq!(registry.list()[0].attached, 0);
        session.output(b"\x1b[6n");
        assert_eq!(*fake.written.locked(), b"\x1b[1;7R");

        // 程序结束：只看的收到退出码，会话还留着等正经接上来的人
        session.finish(Some(0));
        watcher.next();
        let (response, _) = watcher.next();
        assert!(!response.chunk);
        assert_eq!(registry.count(), 1);
        // 结束以后再来只看：收到最后的画面和退出码，会话仍然留着
        let (late_out, mut late) = mailbox();
        registry
            .attach(&term, Size::new(20, 4), true, caller(3, 1), &late_out)
            .unwrap();
        late.opened();
        assert_eq!(first_line(&late.next().1), "hello!");
        assert!(!late.next().0.chunk);
        assert_eq!(registry.count(), 1);
    }

    /// 命令行、网页、手机开完就放下流：控制台一起来问的那句没人答的话，程序头一次问的会被它吞掉。
    #[test]
    fn 开了就走的不等它回答() {
        let (registry, fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        for (n, quiet) in [(0, false), (1, true)] {
            let params = TermOpen {
                key: format!("/repo{n}"),
                cols: 20,
                rows: 4,
                quiet,
                ..TermOpen::default()
            };
            let (caller, env) = (caller(1, n), Vec::new());
            registry.open(&params, env, caller, &out).unwrap();
            assert!(inbox.opened().created);
            let fake = fakes.locked().last().unwrap().clone();
            let session = fake.session.locked().clone().unwrap();
            session.output(b"\x1b[c");
            assert_eq!(!fake.written.locked().is_empty(), quiet);
            inbox.next();
            // 还等着的时候程序结束了，它看得到：不留着，同名的再开是新的
            session.finish(Some(1));
            assert!(registry.list().is_empty(), "{quiet}");
            registry
                .open(&params, Vec::new(), self::caller(1, 9), &out)
                .unwrap();
            inbox.next();
            assert!(inbox.opened().created, "{quiet}");
            assert!(registry.close(&registry.list()[0].term));
        }
    }

    #[test]
    fn 客户端答的光标行号和这里不一样_画面挪到一致_别的客户端重画() {
        let (registry, fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        open(&registry, "/repo", 1, 1, &out);
        let term = inbox.opened().term;
        let fake = fakes.locked()[0].clone();
        let session = fake.session.locked().clone().unwrap();
        session.output(b"ab\r\n$ ");
        let (watch_out, mut watcher) = mailbox();
        registry
            .attach(&term, Size::new(20, 4), true, caller(2, 7), &watch_out)
            .unwrap();
        watcher.opened();
        watcher.next();
        let ask = || session.output(b"\x1b[6n");
        let line = |at: usize| session.state.locked().screen.line_text(at);

        // 有正经接着的，由它答；答的一样，不动
        ask();
        assert!(fake.written.locked().is_empty());
        session.placed(1, b"\x1b[2;3R");
        assert_eq!(watcher.next().1, b"\x1b[6n");
        // 没在问、问过以后又有输出的不管
        session.placed(1, b"\x1b[3;3R");
        ask();
        session.output(b"\x1b[0m");
        session.placed(1, b"\x1b[3;3R");
        assert_eq!((line(0), line(1)), ("ab".into(), "$".into()));
        watcher.next();
        watcher.next();

        // 答的低一行：这里的跟着低一行，只看的那个重新画，之后照行号画的落在一起
        ask();
        session.placed(1, b"\x1b[3;3R");
        session.output(b"\x1b[3;3Hx");
        assert_eq!((line(1), line(2)), ("ab".into(), "$ x".into()));
        assert_eq!(watcher.next().1, b"\x1b[6n");
        let mut seen = Screen::new(Size::new(20, 4));
        seen.advance(&watcher.next().1);
        seen.advance(&watcher.next().1);
        assert_eq!(
            (seen.line_text(1), seen.line_text(2)),
            ("ab".into(), "$ x".into())
        );
    }

    #[test]
    fn 同时新建的几个_挑中同一个名字的换个序号() {
        let (registry, _) = fake_registry();
        let size = Size::new(20, 4);
        let open = || {
            registry
                .open_detached("/repo", "/repo", size, Vec::new(), Vec::new(), None)
                .unwrap()
        };
        let mut keys: Vec<String> = std::thread::scope(|scope| {
            let all: Vec<_> = (0..4).map(|_| scope.spawn(|| open().key.clone())).collect();
            all.into_iter().map(|one| one.join().unwrap()).collect()
        });
        keys.sort();
        let want = |nth| session_key(&fr_core::task::term_key("/repo", nth));
        assert_eq!(keys, [want(1), want(2), want(3), want(4)]);
    }

    #[test]
    fn 多久没人看了_只看的也算_走开以后接着算() {
        let (registry, _) = fake_registry();
        let size = Size::new(20, 4);
        let session = registry
            .open_detached("/task", "/task", size, Vec::new(), Vec::new(), None)
            .unwrap();
        assert_eq!(session.glance().viewed, None, "没人接过");
        let (out, mut watcher) = mailbox();
        registry
            .attach(&session.id, size, true, caller(2, 7), &out)
            .unwrap();
        watcher.opened();
        let now = session.glance().viewed.expect("正接着");
        assert!(now < Duration::from_secs(1), "{now:?}");
        registry.detach(2, None);
        std::thread::sleep(Duration::from_millis(50));
        let ago = session.glance().viewed.expect("走开以后还记得");
        assert!(ago >= Duration::from_millis(50), "从走开时算起：{ago:?}");
    }

    /// 订阅的流里的一条：整份列表。
    /// 订阅 `sessions` 推来的下一条，照做以后的列表。
    fn listed(inbox: &mut Inbox, items: &mut fr_core::events::Items) -> Vec<TermInfo> {
        let (response, _) = inbox.next();
        assert!(response.chunk);
        let event = serde_json::from_value(response.result.unwrap()).unwrap();
        items.apply(event).unwrap();
        items.list("session").unwrap()
    }

    #[test]
    fn 屏幕上的字没变的输出不算_改大小后的重画不算() {
        let t0 = Moment::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let mut screen = Screen::new(Size::new(40, 5));
        let mut activity = Activity::new(&screen);
        // 提示符出来了：算
        screen.advance(b"PS C:\\> ");
        activity.output(&screen, ms(0), None);
        assert_eq!(activity.last_change, Some(ms(0)));
        // Claude Code 2.1.330 焦点出去时写的（在测试终端里抓的）：擦掉自己画的反色光标
        screen.advance(b"\x1b[7m \x1b[27m\x08\x1b[K\x1b[8C");
        activity.output(&screen, ms(1000), None);
        assert_eq!(activity.last_change, Some(ms(0)));
        // 一直在输出：隔一会儿才核对，没核对的那块由 tick 补上，记的是它来的时候
        screen.advance(b"a");
        activity.output(&screen, ms(1100), None);
        assert_eq!(activity.last_change, Some(ms(0)));
        activity.check(&screen, ms(1600), None);
        assert_eq!(activity.last_change, Some(ms(1100)));
        // 改了大小以后程序整个重画：不算
        screen.resize(Size::new(30, 5));
        activity.resized(&screen, ms(5000));
        screen.advance(b"\r\x1b[Kredrawn");
        activity.output(&screen, ms(5500), None);
        assert_eq!(activity.last_change, Some(ms(1100)));
        // 过了那一会儿再变：算
        screen.advance(b"!");
        activity.output(&screen, ms(8000), None);
        assert_eq!(activity.last_change, Some(ms(8000)));
    }

    #[test]
    fn 终端列表带多久没干活_按过回车之后的输出算() {
        let (registry, fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        open(&registry, "/repo", 1, 1, &out);
        inbox.opened();
        let session = fakes.locked()[0].session.locked().clone().unwrap();
        // 程序自己冒出来一行：屏幕变了，没干活
        session.output(b"update available");
        let list = registry.list();
        assert!(list[0].idle_ms.is_some());
        assert_eq!(list[0].work_ms, None);
        // 客户端发来回车，程序答了：算
        session.typed(b"hi\r".to_vec());
        session.output(b"\r\nhello");
        session.tick();
        assert!(registry.list()[0].work_ms.is_some_and(|ms| ms < 5_000));
    }

    #[test]
    fn 连着对话的_没有钩子也不看屏幕_停下以后重画不算() {
        let (registry, fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        open(&registry, "/repo", 1, 1, &out);
        inbox.opened();
        let fake = fakes.locked()[0].clone();
        let session = fake.session.locked().clone().unwrap();
        *fake.programs.locked() = vec!["pi".to_string()];
        let work = || registry.list()[0].work_ms;
        session.rested(false);
        assert_eq!(work(), None, "还没干过");
        // 答得快，屏幕上来不及认：照样算
        session.turn(true);
        assert_eq!(work(), Some(0), "在干的是现在");
        session.turn(false);
        let stopped = session.last_work().unwrap();
        // 停下以后敲字、重画，时刻不往后挪
        session.typed(b"/model\r".to_vec());
        session.output(b"\r\n* Hashing (2s) esc to interrupt");
        session.tick();
        session.rested(true);
        assert_eq!(session.last_work(), Some(stopped));
        // 回到 shell：时刻留着，接着看屏幕
        fake.programs.locked().clear();
        assert!(work().is_some());
        assert_eq!(session.last_work(), Some(stopped));
        // 时刻只到毫秒：错开，免得后面两个一样
        std::thread::sleep(Duration::from_millis(5));
        session.typed(b"claude\r".to_vec());
        session.output(b"\x1b[2J\x1b[H> ");
        session.tick();
        let typed = session.last_work().unwrap();
        assert_ne!(typed, stopped);
        // 没赶上看它干活的：照屏幕上认出来的定住
        session.rested(true);
        session.output(b"\r\n* Hashing (2s) esc to interrupt");
        session.tick();
        assert_eq!(session.last_work(), Some(typed));
    }

    #[test]
    fn 钩子报的状态_不看屏幕_回到_shell_作废() {
        use fr_core::protocol::{HookEvent, HookState};
        let (registry, fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        open(&registry, "/repo", 1, 1, &out);
        inbox.opened();
        let fake = fakes.locked()[0].clone();
        let session = fake.session.locked().clone().unwrap();
        *fake.programs.locked() = vec!["claude".to_string()];
        session.hook("claude", HookEvent::Work);
        let list = registry.list();
        assert_eq!(list[0].hook, Some(HookState::Working));
        assert_eq!(list[0].work_ms, Some(0), "在干的是现在");
        // 做完以后屏幕再怎么变也不算干活
        session.hook("claude", HookEvent::Stop);
        session.typed(b"x".to_vec());
        session.output(b"\r\nrecap: ...");
        session.tick();
        let list = registry.list();
        assert_eq!(list[0].hook, Some(HookState::Done));
        assert!(
            session
                .last_work()
                .is_some_and(|at| at.elapsed() < Duration::from_secs(5))
        );
        // 干活时按 Esc：打断，Claude Code 不报做完
        session.hook("claude", HookEvent::Work);
        session.typed(b"\x1b".to_vec());
        assert_eq!(registry.list()[0].hook, Some(HookState::Done));
        // 回到 shell：作废，接着看屏幕
        fake.programs.locked().clear();
        assert_eq!(registry.list()[0].hook, None);
        session.hook("claude", HookEvent::Work);
        registry.sweep();
        assert_eq!(session.state.locked().hook, None);
    }

    #[test]
    fn 钩子报了做完_对话还在干的算在干活() {
        use fr_core::protocol::HookEvent;
        let (registry, fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        open(&registry, "/repo", 1, 1, &out);
        inbox.opened();
        let session = fakes.locked()[0].session.locked().clone().unwrap();
        let old = |ago: Option<Duration>| ago.map(|ago| ago.as_millis() >= 50);
        let look = || {
            let glance = session.glance();
            (old(glance.work), old(glance.still()))
        };
        // Codex 起标题的回合先做完了，主对话接着干
        session.turn(true);
        session.hook("codex", HookEvent::Stop);
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(look(), (Some(false), Some(false)));
        // 停下了、没再报做完（到了用量上限这类）：钩子记着的还是早先那次，闲置从对话停下时算
        session.turn(false);
        assert_eq!(look(), (Some(true), Some(false)));
        // 后台命令还在跑：从最后一次看到算起
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(look().1, Some(true));
        session.stir();
        assert_eq!(look().1, Some(false));
    }

    #[test]
    fn 程序往终端报的状态_没有钩子没连着对话的照它() {
        use fr_core::protocol::HookEvent;
        use fr_core::term_status::{ANSWER, Kind};
        let (registry, fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        open(&registry, "/repo", 1, 1, &out);
        inbox.opened();
        let fake = fakes.locked()[0].clone();
        let session = fake.session.locked().clone().unwrap();
        *fake.programs.locked() = vec!["agy".to_string()];
        let info = || registry.list().remove(0);
        // 问认不认：有客户端接着也由这里答（客户端的终端不答这一句）
        session.output(b"\x1b]7501;?\x1b\\\x1b[c");
        let answer: &[u8] = if cfg!(windows) { b"" } else { ANSWER };
        assert_eq!(*fake.written.locked(), answer);
        assert_eq!(info().hook, None);

        // 刚打开的闲着；干活；等人确认，写着在等什么
        session.output(b"\x1b]7501;state=idle\x07");
        assert_eq!(
            (info().hook, info().work_ms),
            (Some(HookState::Ready), None)
        );
        session.output(b"\x1b]7501;state=working:msg=SGk=\x07");
        assert_eq!(
            (info().hook, info().work_ms),
            (Some(HookState::Working), Some(0))
        );
        session.output(b"\x1b]7501;state=blocked:kind=permission:msg=bnBtIHRlc3Q=\x07");
        let asks = info();
        assert_eq!(asks.hook, Some(HookState::Asking));
        let told = asks.told.unwrap();
        assert_eq!(
            (told.kind, told.msg.as_str()),
            (Some(Kind::Permission), "npm test")
        );
        assert_eq!(registry.told(), [(session.id.clone(), told)]);
        let asked = session.last_work().unwrap();
        // 同一件事再报一次不算又停下；答了接着干，做完了；看过了改报闲着，还是那时停下的
        session.output(b"\x1b]7501;state=blocked:kind=permission:msg=bnBtIHRlc3Q=\x07");
        assert_eq!(session.last_work(), Some(asked));
        session.output(b"\x1b]7501;state=working\x07\x1b]7501;state=done\x07");
        let done = session.last_work().unwrap();
        session.output(b"\x1b]7501;state=idle\x07");
        assert_eq!(
            (info().hook, session.last_work()),
            (Some(HookState::Done), Some(done))
        );

        // 有钩子的、连着对话的不看它
        session.output(b"\x1b]7501;state=blocked\x07");
        session.hook("claude", HookEvent::Work);
        assert_eq!((info().hook, info().told), (Some(HookState::Working), None));
        session.state.locked().hook = None;
        session.turn(true);
        assert_eq!((info().hook, info().told), (None, None));
        session.state.locked().turn = None;
        assert_eq!(info().hook, Some(HookState::Asking));

        // 升级换程序带过去：程序不会再报一遍
        let (_, mut frozen) = registry.freeze();
        let (fresh, _) = fake_registry();
        fresh.adopt(frozen.remove(0), Box::new(fake.clone()));
        assert_eq!(fresh.list()[0].hook, Some(HookState::Asking));
        assert!(fresh.list()[0].told.is_some());

        // 程序退出：等人的作废，做完的留到清掉、终端重来
        fake.programs.locked().clear();
        assert_eq!((info().hook, info().told), (None, None));
        session.output(b"\x1b]7501;state=done:id=a\x07");
        assert_eq!(info().hook, Some(HookState::Done));
        session.output(b"\x1b]7501;state=working:id=b\x07\x1b]133;A\x07");
        assert_eq!(session.hook_state(), Some(HookState::Done), "又到提示符了");
        session.output(b"\x1bc");
        assert_eq!(session.hook_state(), None);
    }

    /// OpenCode 把所有会话标签的状态报给每个终端：别的会话在等批准，这个终端不算在等。
    #[test]
    fn 往终端报的是别的会话_不算这个终端的() {
        let (registry, fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        open(&registry, "/repo", 1, 1, &out);
        inbox.opened();
        let fake = fakes.locked()[0].clone();
        let session = fake.session.locked().clone().unwrap();
        *fake.programs.locked() = vec!["opencode".to_string()];
        let state = || {
            let info = registry.list().remove(0);
            (info.hook, info.told.map(|told| told.title))
        };
        let say =
            |body: &str| session.output(format!("\x1b]7501;{body}:app=opencode\x07").as_bytes());
        let title = |text: &str| session.output(format!("\x1b]2;{text}\x07").as_bytes());
        // 首页，别处有一个在等批准：看屏幕
        title("OpenCode");
        say("state=blocked:kind=permission");
        say("state=blocked:kind=permission:id=ses_a:title=5pen55qE");
        assert_eq!(state(), (None, None));
        // 没说过话就换到别的标签；回到首页说了话，还没起名就答完了
        title("OC | 新的");
        assert_eq!(state(), (Some(HookState::Ready), Some(String::new())));
        title("OpenCode");
        session.typed(b"\r".to_vec());
        session.output(b"\x1b[Hhi\r\nhello");
        session.tick();
        title("OC | 新的");
        assert_eq!(state().0, Some(HookState::Done));
        // 它自己在干活、等批准、答完、做完
        say("state=working:id=ses_b:title=5paw55qE");
        assert_eq!(state(), (Some(HookState::Working), Some("新的".into())));
        say("state=blocked:kind=question:id=ses_b:title=5paw55qE");
        assert_eq!(state().0, Some(HookState::Asking));
        say("state=clear:id=ses_b");
        assert_eq!(state().0, Some(HookState::Done));
        assert!(session.last_work().is_some());
        // 换到旧的那个标签
        title("OC | 旧的");
        assert_eq!(state(), (Some(HookState::Asking), Some("旧的".into())));
        let (_, mut frozen) = registry.freeze();
        let (fresh, _) = fake_registry();
        fresh.adopt(frozen.remove(0), Box::new(fake.clone()));
        assert_eq!(fresh.list()[0].hook, Some(HookState::Asking));
    }

    #[test]
    fn 钩子报了做完_屏幕上冒出干活的字_算接着干() {
        use fr_core::protocol::{HookEvent, HookState};
        let (registry, fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        // 宽到放得下一整行转圈的字（只看一行里的，折行不连）
        let params = TermOpen {
            key: "/repo".into(),
            cwd: "/repo".into(),
            cols: 60,
            rows: 6,
            ..TermOpen::default()
        };
        registry
            .open(&params, Vec::new(), caller(1, 1), &out)
            .unwrap();
        inbox.opened();
        let fake = fakes.locked()[0].clone();
        let session = fake.session.locked().clone().unwrap();
        *fake.programs.locked() = vec!["claude".to_string()];
        let hook = || registry.list()[0].hook;
        session.hook("claude", HookEvent::Work);
        session.output(b"* Working (3s) esc to interrupt");
        session.tick();
        // 报做完时字还没擦掉：不算接着干
        session.hook("claude", HookEvent::Stop);
        session.output(b"\r\n* Done (12s) esc to interrupt");
        session.tick();
        assert_eq!(hook(), Some(HookState::Done));
        session.output(b"\x1b[2J\x1b[H> ");
        session.tick();
        assert_eq!(hook(), Some(HookState::Done));
        // 自己压缩对话：不算
        session.output(b"\r\n* Compacting conversation esc to interrupt");
        session.tick();
        assert_eq!(hook(), Some(HookState::Done));
        session.output(b"\x1b[2J\x1b[H> ");
        session.tick();
        // 后台任务做完叫醒了它（不报开始）：干活的字冒出来就算在干
        session.output(b"\r\n* Hashing (2s) esc to interrupt");
        session.tick();
        assert_eq!(hook(), Some(HookState::Working));
        assert_eq!(registry.list()[0].work_ms, Some(0));
        // 等确认：确认框换掉了那一行；没人按键（在别处答的），又干起来了
        session.hook("claude", HookEvent::Ask);
        session.output(b"\x1b[2J\x1b[HDo you want to proceed?");
        session.tick();
        assert_eq!(hook(), Some(HookState::Asking));
        session.output(b"\x1b[2J\x1b[H* Hashing (9s) esc to interrupt");
        session.tick();
        assert_eq!(hook(), Some(HookState::Working));
        session.hook("claude", HookEvent::Stop);
        assert_eq!(hook(), Some(HookState::Done));
    }

    #[test]
    fn 干活才记_一下子的变化和自己压缩对话不算() {
        let t0 = Moment::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        // 屏幕比内容高：对话短的时候 Claude Code 画在屏幕上半截，下面是空的（只看屏幕最底下几行时，
        // 认不出压缩对话的转圈，在测试实例里录到过）
        let mut screen = Screen::new(Size::new(60, 30));
        let mut activity = Activity::new(&screen);
        // 闲着的 Claude Code 2.1.332 检查更新：底栏闪一秒「Checking for updates…」又擦掉（在真的
        // 会话里录到的）。字变了两次，连起来不到一阵，不算干活
        screen.advance(b"\x1b[8;30HChecking for updates\xe2\x80\xa6");
        activity.output(&screen, ms(0), None);
        screen.advance(b"\x1b[8;30H\x1b[K");
        activity.output(&screen, ms(1000), None);
        assert_eq!(activity.last_change, Some(ms(1000)));
        assert_eq!(activity.work, None);
        // 自己接着干活（后台任务做完了接着写）：转圈的计时每秒在变，连着三秒才算，之后每次都记
        for n in 0..5u64 {
            screen.advance(format!("\x1b[6;1H* Working ({n}s)").as_bytes());
            activity.output(&screen, ms(20_000 + n * 1000), None);
            let counted = n >= 3;
            assert_eq!(activity.work.is_some(), counted, "第 {n} 秒");
        }
        assert_eq!(activity.work, Some(ms(24_000)));
        // 停了一阵以后又是一下子（闲久了底栏加的提示）：不算
        screen.advance(b"\x1b[8;20Hnew task? /clear to save 148.9k tokens");
        activity.output(&screen, ms(60_000), None);
        assert_eq!(activity.last_change, Some(ms(60_000)));
        assert_eq!(activity.work, Some(ms(24_000)));
        // 闲着快到缓存过期时自己压缩对话：转好一阵，转圈写着 Compacting conversation，也不算
        for n in 0..10u64 {
            let spinner = format!("\x1b[6;1H* Compacting conversation\u{2026} ({n}s)");
            screen.advance(spinner.as_bytes());
            activity.output(&screen, ms(120_000 + n * 1000), None);
        }
        screen.advance(
            b"\x1b[6;1H\x1b[K\x1b[5;1HCompacted while idle, before the prompt cache expired",
        );
        activity.output(&screen, ms(130_000), None);
        assert_eq!(activity.last_change, Some(ms(130_000)));
        assert_eq!(activity.work, Some(ms(24_000)));
        // 有人按了回车（客户端发来的）：一下子就答完的也算
        screen.advance(b"\x1b[7;1H> hi\x1b[6;1HHello!");
        activity.output(&screen, ms(200_500), Some(ms(200_000)));
        assert_eq!(activity.work, Some(ms(200_500)));
        // 有人敲 /compact：是人要的压缩，算
        for n in 0..2u64 {
            let spinner = format!("\x1b[6;1H* Compacting conversation\u{2026} ({n}s)");
            screen.advance(spinner.as_bytes());
            activity.output(&screen, ms(300_000 + n * 1000), Some(ms(299_000)));
        }
        assert_eq!(activity.work, Some(ms(301_000)));
    }

    #[test]
    fn 冒出_esc_to_interrupt_马上算干活_压缩时和一直在的不算() {
        let t0 = Moment::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        // Claude Code 2.1.332 的输入框和底栏（对话短，画在屏幕上半截）；干活时底栏多了 esc to interrupt
        let idle = "\x1b[10;3H\u{23f5}\u{23f5} auto mode on (shift+tab to cycle)\x1b[K";
        let busy =
            "\x1b[10;3H\u{23f5}\u{23f5} auto mode on (shift+tab to cycle) \u{b7} esc to interrupt";
        let mut screen = Screen::new(Size::new(70, 30));
        screen.advance(format!("\x1b[8;1H\u{276f} {idle}").as_bytes());
        let mut activity = Activity::new(&screen);
        // 后台命令跑完，它自己接着干了两秒（在测试实例里录到的）：底栏一冒出 esc to interrupt 就算
        screen.advance(format!("\x1b[6;1H\u{2722} Choreographing\u{2026}{busy}").as_bytes());
        activity.output(&screen, ms(0), None);
        assert_eq!(activity.work, Some(ms(0)));
        screen.advance(format!("\x1b[6;1H\u{273b} Cooked for 2s\x1b[K{idle}").as_bytes());
        activity.output(&screen, ms(2000), None);
        assert_eq!(activity.work, Some(ms(2000)));
        // 闲着快到缓存过期时自己压缩：转圈和底栏的 esc to interrupt 一起冒出来，转好一阵，不算
        for n in 0..6u64 {
            let frame =
                format!("\x1b[6;1H\u{273b} Compacting conversation\u{2026} ({n}s)\x1b[K{busy}");
            screen.advance(frame.as_bytes());
            activity.output(&screen, ms(60_000 + n * 1000), None);
        }
        screen.advance(format!("\x1b[6;1HConversation compacted\x1b[K{idle}").as_bytes());
        activity.output(&screen, ms(66_000), None);
        assert_eq!(activity.last_change, Some(ms(66_000)));
        assert_eq!(activity.work, Some(ms(2000)));
        // 对话里正好写着这几个字（有人问了才答的，算）；之后闲着时底栏闪一下检查更新：这几个字一直
        // 在屏幕上，不是冒出来的，不算
        screen.advance(b"\x1b[5;1HPress esc to interrupt a reply.\x1b[K");
        activity.output(&screen, ms(120_000), Some(ms(119_000)));
        assert_eq!(activity.work, Some(ms(120_000)));
        screen.advance("\x1b[10;50HChecking for updates\u{2026}".as_bytes());
        activity.output(&screen, ms(200_000), None);
        assert_eq!(activity.last_change, Some(ms(200_000)));
        assert_eq!(activity.work, Some(ms(120_000)));

        // Codex 0.172：状态行在输入框上面，底下还有两行；大小写不论
        let mut screen = Screen::new(Size::new(80, 24));
        screen.advance(
            "\x1b[18;1H\u{203a} Ask Codex to do anything\x1b[20;3Hmodel \u{b7} ~/repo\x1b[21;3H? for shortcuts"
                .as_bytes(),
        );
        let mut activity = Activity::new(&screen);
        screen.advance("\x1b[16;1H\u{2022} Working (0s \u{2022} Esc to interrupt)".as_bytes());
        activity.output(&screen, ms(0), None);
        assert_eq!(activity.work, Some(ms(0)));
    }

    #[test]
    fn opencode_和_agy_的干活提示冒出来也算() {
        let t0 = Moment::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        // OpenCode 2.3.2：底栏闲着时写目录和用量，干活时前面换成进度方块和 esc interrupt（真画面里录到的）
        let mut screen = Screen::new(Size::new(100, 30));
        screen.advance(
            "\x1b[26;5H\u{2503}  Build \u{b7} GPT-6.2 Astra Fast OpenAI \u{b7} max\x1b[29;3H~/repo:master  33.7K (5%)  ctrl+p commands"
                .as_bytes(),
        );
        let mut activity = Activity::new(&screen);
        screen.advance(
            "\x1b[29;3H\u{2b1d}\u{2b1d}\u{2b1d}\u{2b1d}\u{25a0}\u{25a0} esc interrupt  24.9K (4%)  ctrl+p commands\x1b[K"
                .as_bytes(),
        );
        activity.output(&screen, ms(0), None);
        assert_eq!(activity.work, Some(ms(0)));

        // Antigravity（agy 1.5.18）：底栏左边闲着时是 ? for shortcuts，干活时换成 esc to cancel，
        // 输入框上面转着「Generating...」
        let mut screen = Screen::new(Size::new(100, 30));
        screen.advance(
            "\x1b[25;1H> \x1b[27;1H? for shortcuts\x1b[27;60Haccept-edits \u{b7} Gemini 3.8 Flash \u{b7} high"
                .as_bytes(),
        );
        let mut activity = Activity::new(&screen);
        screen.advance("\x1b[23;1H\u{287f} Generating...\x1b[27;1Hesc to cancel  ".as_bytes());
        activity.output(&screen, ms(0), None);
        assert_eq!(activity.work, Some(ms(0)));
        // 干完回到 ? for shortcuts，过一阵屏幕上一下子的变化（没有提示冒出来）照旧不算
        screen.advance("\x1b[23;1H\x1b[K\x1b[27;1H? for shortcuts".as_bytes());
        activity.output(&screen, ms(1000), None);
        assert_eq!(activity.work, Some(ms(1000)));
        screen.advance("\x1b[20;1HTip: Press ? to see keyboard shortcuts.".as_bytes());
        activity.output(&screen, ms(60_000), None);
        assert_eq!(activity.last_change, Some(ms(60_000)));
        assert_eq!(activity.work, Some(ms(1000)));
    }

    #[test]
    fn 订阅会话列表_有变化就推() {
        let (registry, fakes) = fake_registry();
        let events = Arc::new(Events::default());
        let (watch_out, mut watcher) = mailbox();
        let mut items = fr_core::events::Items::default();
        let mut listed = || listed(&mut watcher, &mut items);
        registry.join(&events, (5, 1), &watch_out, Topic::Sessions, None);
        assert!(listed().is_empty(), "订阅时先推快照");

        let (out, mut inbox) = mailbox();
        open(&registry, "/repo", 1, 1, &out);
        let term = inbox.opened().term;
        let list = listed();
        assert_eq!(list.len(), 1);
        assert_eq!(
            (list[0].term.as_str(), list[0].idle_ms),
            (term.as_str(), None)
        );
        assert_eq!(list[0].programs, Some(Vec::new()), "shell 闲着");

        // 有了输出：推来最后一行和「多久以前」
        let session = fakes.locked()[0].session.locked().clone().unwrap();
        session.output(b"building 62%");
        let list = listed();
        assert_eq!(list[0].last, "building 62%");
        assert!(list[0].idle_ms.is_some_and(|idle| idle <= 2000));

        // 一直没有新输出：「正在输出」的那几秒里隔一会儿推一次，过了以后推一次「停了」的
        loop {
            let list = listed();
            if list[0]
                .idle_ms
                .is_some_and(|idle| idle >= BUSY.as_millis() as u64)
            {
                break;
            }
        }

        // 屏幕不动，里面起了程序：也推
        *fakes.locked()[0].programs.locked() = vec!["claude".into()];
        let list = listed();
        assert_eq!(list[0].programs, Some(vec!["claude".to_string()]));
        assert_eq!(list[0].seen_ms, None, "还没人看过");

        // 有人看过了：别的客户端也收到
        registry.saw(&[term.clone(), "t99".to_string()]);
        assert!(listed()[0].seen());

        // 结束这个终端：推来空的列表
        registry.close(&term);
        assert!(listed().is_empty());

        // 不订阅了：盯着的线程自己退出
        events.leave(5, Some(1));
        std::thread::sleep(WATCH_EVERY * 3);
        assert!(!registry.0.watch.locked().running);
    }

    #[test]
    fn 常驻进程在停时_关掉的会话不推() {
        let (registry, _fakes) = fake_registry();
        let events = Arc::new(Events::default());
        let (watch_out, mut watcher) = mailbox();
        let mut items = fr_core::events::Items::default();
        registry.join(&events, (5, 1), &watch_out, Topic::Sessions, None);
        assert!(listed(&mut watcher, &mut items).is_empty());
        let (out, mut inbox) = mailbox();
        open(&registry, "/repo", 1, 1, &out);
        let term = inbox.opened().term;
        assert_eq!(listed(&mut watcher, &mut items)[0].term, term);

        registry.names().freeze();
        registry.close(&term);
        std::thread::sleep(WATCH_EVERY * 3);
        assert!(!registry.0.watch.locked().running);
        // 收到的下一条就是这条，中间没有推过空的列表
        watch_out.push(&ssh_message(77, &Default::default()), &[]);
        assert_eq!(watcher.next().0.id, 77);
    }

    #[test]
    fn 后台用的列表只在状态变了时推() {
        let (registry, fakes) = fake_registry();
        let events = Arc::new(Events::default());
        let (watch_out, mut watcher) = mailbox();
        let mut items = fr_core::events::Items::default();
        let mut listed = || listed(&mut watcher, &mut items);
        registry.join(&events, (5, 1), &watch_out, Topic::Glance, None);
        assert!(listed().is_empty(), "订阅时先推快照");

        let (out, mut inbox) = mailbox();
        open(&registry, "/repo", 1, 1, &out);
        let term = inbox.opened().term;
        assert_eq!(listed()[0].term, term, "开了会话：推");

        // 有了输出（最后一行、「还在输出」）不推；里面起了程序才推，带上这时的整份
        let session = fakes.locked()[0].session.locked().clone().unwrap();
        session.output(b"building 62%");
        std::thread::sleep(WATCH_EVERY * 4);
        *fakes.locked()[0].programs.locked() = vec!["claude".into()];
        let list = listed();
        assert_eq!(list[0].programs, Some(vec!["claude".to_string()]));
        assert_eq!(list[0].last, "building 62%");

        registry.close(&term);
        assert!(listed().is_empty());
        events.leave(5, Some(1));
        std::thread::sleep(WATCH_EVERY * 3);
        assert!(!registry.0.watch.locked().running);
    }
}
