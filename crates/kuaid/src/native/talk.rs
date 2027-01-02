//! 一个终端里跑着的 AI 程序连着的对话：认会话、读屏、读记录，合成状态，推给订阅的客户端。
//!
//! 一次运行一个 [`Talk`]，各有一个线程：隔 [`TICK`] 看一眼屏幕（变了才问插件认画面），隔几秒认一次
//! 会话，连着对话时追读记录。问插件都不拿着锁。往终端里写的动作在 [`act`]。

mod act;
pub(super) mod glimpse;
mod jobs;
mod queue;
mod side;
pub use act::{NotReady, blamed};

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, UNIX_EPOCH};

use fr_core::agent::{
    Ask, AskKind, Body, Brief, Choice, ChoiceKind, Context, Event, FileEdit, Glimpse, History,
    Info, Item, ItemStatus, Question, QuestionOption, SNAPSHOT_ITEMS, State, Status, ToolClass,
};
use fr_core::i18n::tr;
use fr_core::moment::Moment;
use fr_core::program::Program;
use fr_core::protocol::{ApiError, HookState, Response};
use fr_plugin::manifest::Group;
use fr_plugin::proto::{
    AskChoice, AskView, At, BindSet, Ctx, Cursor, Draft, Line, LocateAsk, LocateState, Located,
    Modes, Presence, ReadMode, RecInfo, Records, RecordsAsk, RecordsState, Screen, ScreenKind,
    SessionClose, SessionOpen, Tri, User, View, ViewAsk,
};
use fr_plugin::rpc::RpcError;
use fr_plugin::version::Version;
use serde_json::{Value, json};

pub use jobs::LOOK;

use super::host::{TITLE, plain};
use super::plugins::Plugins;
use super::runners::Wrapped;
use super::running::{Running, both};
use crate::out::Outbox;
use crate::resume::{Spot, Spotted};
use crate::sync::LockExt as _;
use crate::term::screen::Shot;
use crate::term::{Seen, Session, Stretch, Unstretched};

/// 多久看一次屏幕（认画面最多一秒 4 次）
pub const TICK: Duration = Duration::from_millis(250);
/// 提问冒出来、换了、没了，输出停了这么久才信：程序重画一遍会分几截到，画到一半时新的旧的拼在一起，像另一个
/// 提问。一直在输出的（转圈、计时）隔 [`GLANCE`] 再看，又画过还认成一样的也信；最多等 [`UNSTEADY`]。认不出的框
/// （[`vague`]）要停这么久才信：画到一半的也是这样，几截认成的还都一样
const STEADY: Duration = Duration::from_millis(200);
const GLANCE: Duration = Duration::from_millis(80);
const UNSTEADY: Duration = Duration::from_secs(1);
/// 答完了、后台还有事的，送回复最多等这么久
const BEHIND: Duration = Duration::from_secs(10 * 60);
/// 多久认一次会话；还没认出来的（刚起来、还没说第一句话）隔 [`LOCATE_UNBOUND`]
const LOCATE_EVERY: Duration = Duration::from_secs(3);
const LOCATE_UNBOUND: Duration = Duration::from_secs(1);
/// 追读记录：干活时、刚停下的一阵子隔这么久；闲着时隔 [`RECORDS_IDLE`]
const RECORDS_BUSY: Duration = Duration::from_secs(1);
const RECORDS_IDLE: Duration = Duration::from_secs(3);
/// 插件盯着记录文件（变了会说）时隔这么久问一次：只为了万一没收到通知
const WATCHED_BUSY: Duration = Duration::from_secs(3);
const WATCHED_IDLE: Duration = Duration::from_secs(30);
/// 停下以后还照干活时的间隔追读多久（等最后一轮写完整）
const SETTLE: Duration = Duration::from_secs(30);
/// 画面上不在干活了持续这么久才算停下（两次工具调用之间有空档）
const QUIET: Duration = Duration::from_secs(2);
/// 第一句话交给程序以后，记录里还没有它，这么久以内照样算在干活
const HANDED: Duration = Duration::from_secs(10);
/// 认不出界面这么久才告诉人（一闪而过的不算）；还没认出过的（程序在启动）多等一阵
const UNSEEN: Duration = Duration::from_secs(5);
const UNSEEN_START: Duration = Duration::from_secs(20);
/// 在运行环境里的：起来以前可能在下载镜像
const UNSEEN_INSIDE: Duration = Duration::from_secs(600);
/// 记录里更早的还没给时，整份里「第一条是第几条」从这个数起（往前翻一页减一页，见 [`Core::pages`]）
const FAR: usize = 1_000_000_000;
/// 自动回答还没说答不答得了的提问，最多这么久不给会话列表看
const HUSH: Duration = Duration::from_secs(10);

pub(super) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

/// 没有插件读这个对话。
fn unread() -> &'static str {
    tr("无法读取该程序的对话")
}

/// 程序启动好了的界面。
fn landed(view: &View) -> bool {
    !matches!(view.screen, ScreenKind::Unknown | ScreenKind::Starting)
}

/// 不用再看别处：读全了，或者全文在程序存的文件里（计划）。
fn enough(view: &View) -> bool {
    let mut view = view.clone();
    act::planned(&mut view);
    readable(&view)
}

/// 屏幕上的提问读全了、能在对话里答。
fn readable(view: &View) -> bool {
    view.screen == ScreenKind::Ask
        && view.ask.state == Presence::Present
        && view.ask.complete
        && view.ask.kind != "dialog"
}

/// 正在问的那个提问的全文（从框顶到最后一行）。
#[derive(Default)]
struct Whole(Vec<Line>);

impl Whole {
    fn of(screen: &Screen, view: &View) -> Whole {
        // 框以上的行都写在 `noise` 里，是从头起的一段
        let top = match (screen.over.is_empty(), view.noise.first()) {
            (true, Some([0, to])) => usize::from(*to) + 1,
            _ => 0,
        };
        let lines = screen.over.iter().chain(screen.lines.iter().skip(top));
        Whole(lines.filter(|line| !counts(&line.text)).cloned().collect())
    }

    /// 屏幕上现在是 `lines`、顶上滚出去了一截：它正好是全文的结尾时，给前面缺的那几行。只比字，改了宽度
    /// 折行的地方不一样也对得上。
    fn over(&self, lines: &[Line]) -> Option<Vec<Line>> {
        let count = |text: &str| text.chars().filter(|c| c.is_alphanumeric()).count();
        let bare = |lines: &[Line]| -> String {
            (lines.iter())
                .filter(|line| !counts(&line.text))
                .flat_map(|line| line.text.chars())
                .filter(|c| c.is_alphanumeric())
                .collect()
        };
        let (whole, seen) = (bare(&self.0), bare(lines));
        let before = whole
            .strip_suffix(seen.as_str())
            .filter(|_| !seen.is_empty())?;
        let mut left = before.chars().count();
        let mut out = Vec::new();
        for line in &self.0 {
            let own = count(&line.text);
            if own > left {
                // 折行的地方不一样：这一行只有前半截滚出去了
                if left > 0 {
                    let mut taken = 0;
                    let head = (line.text.chars()).take_while(|c| {
                        taken += usize::from(c.is_alphanumeric());
                        taken <= left
                    });
                    out.push(Line {
                        text: head.collect(),
                        ..line.clone()
                    });
                }
                break;
            }
            left -= own;
            out.push(line.clone());
        }
        // 屏幕上正好从隔开的线画起的：那条线不重复给
        let last = out.iter().rposition(|line| count(&line.text) > 0);
        let tail = last.map_or(0, |at| at + 1);
        let top = (lines.iter()).take_while(|line| count(&line.text) == 0);
        if let Some(mark) = top
            .filter_map(|line| line.text.trim().chars().next())
            .next()
            && let Some(at) =
                (out[tail..].iter()).position(|line| line.text.trim().starts_with(mark))
        {
            out.truncate(tail + at);
        }
        Some(out)
    }

    /// 屏幕矮，只画了它的几行（顶上滚出去了，选项也收起来几个）：看得见的字按先后都在全文里。`noise` 那几行
    /// 不是提问里的。
    fn shows(&self, lines: &[Line], noise: &[[u16; 2]]) -> bool {
        let bare = |line: &Line| -> String {
            (line.text.chars())
                .filter(|c| c.is_alphanumeric())
                .collect()
        };
        let whole: String = self.0.iter().map(bare).collect();
        let mut rest = whole.as_str();
        let mut any = false;
        let aside = |row: usize| {
            (noise.iter()).any(|[from, to]| (*from as usize..=*to as usize).contains(&row))
        };
        for (_, line) in (lines.iter().enumerate()).filter(|(row, _)| !aside(*row)) {
            let line = bare(line);
            let Some(at) = rest.find(&line) else {
                return false;
            };
            rest = &rest[at + line.len()..];
            any |= !line.is_empty();
        }
        any
    }
}

/// 上一次看全的提问：本来就画得全的，和临时把终端改高看到的（见 [`Session::stretch`]）。屏幕矮了、窄了，
/// 画不全的时候照它。
struct Full {
    whole: Whole,
    view: View,
    /// 那时的画面有多高
    rows: u16,
    /// 那时客户端敲过几次键：又敲过的可能已经答了，再出来的是另一个，剩两三行时看着都一样
    keys: u64,
}

impl Full {
    fn of(session: &Session, screen: &Screen, view: &View) -> Full {
        Full {
            whole: Whole::of(screen, view),
            view: view.clone(),
            rows: screen.rows,
            keys: session.keystrokes(),
        }
    }

    /// 屏幕上只画了一部分（`view`）的换成看到的整个，留着没画全的记号（[`partial`]）。
    fn lend(&self, view: &mut View) {
        // 选项都在屏幕上，只差计划的正文：照样能答
        if !partial(view) && self.view.ask.kind == view.ask.kind {
            view.ask.body = self.view.ask.body.clone();
            view.ask.complete = true;
            return;
        }
        let small = std::mem::replace(view, self.view.clone());
        (view.noise, view.above, view.folded) = (small.noise, small.above, small.folded);
    }
}

/// 屏幕上没画全：里面的提问是从 [`Full`] 借来的，要把终端改高了才能答（见 [`Talk::unfold`]）。
fn partial(view: &View) -> bool {
    view.above > 0 || view.folded
}

/// 有个框，认不出是什么（只能到终端操作的）。
fn vague(view: &View) -> bool {
    view.ask.state == Presence::Present && view.ask.kind == "dialog"
}

/// 要停多久没有输出，照屏幕认出来的提问才信。
fn rest(view: &View) -> Duration {
    if vague(view) { UNSTEADY } else { STEADY }
}

/// 计划比框高，在框里面自己滚：屏幕上只有几行。
fn scrolls(view: &View) -> bool {
    view.ask.kind == "plan" && !view.ask.complete
}

/// 信不过的一眼（见 [`STEADY`]）：认成了哪个提问（没有提问是空的），程序那以前最近一次输出。
struct Doubt {
    mark: String,
    heard: Option<Moment>,
}

/// 去看整个提问（[`Talk::whole_ask`]）看成了没有。
#[derive(PartialEq)]
enum Peeked {
    /// 新看到的
    New,
    /// 照看过的，或看不成
    No,
    /// 眼下不能看，过一会儿再看
    Later,
}

/// 改高以后最多等程序画这么久
const PEEK: Duration = Duration::from_secs(4);
/// 画完了（这么久没有输出）还有滚出去的：还不够高
const SHORT: Duration = Duration::from_millis(400);
/// 除了滚出去的几行，再多留几行：屏幕矮的时候收起来的选项、省掉的空行
const ROOM: u16 = 16;
const PEEK_POLL: Duration = Duration::from_millis(40);
/// 至少改到这么高，最高到这么高
const TALL: u16 = 48;
const TALLEST: u16 = OVER_ROWS + TALL;
/// 同一屏改高看了这么多次还没看全，不再看
const PEEKS: u32 = 3;
/// 过这么久再看：没看全的；有人正在终端里操作的
const PEEK_AGAIN: Duration = Duration::from_secs(10);
const PEEK_LATER: Duration = Duration::from_millis(300);

/// `now` 行高的屏幕上滚出去了 `above` 行：改到多高画得全。
fn tall_enough(above: u16, now: u16) -> u16 {
    (now.saturating_add(above).saturating_add(ROOM)).clamp(TALL, TALLEST)
}

/// 刚在终端里敲过键、在对话里说过话，这么久以内冒出来的菜单、对话框是人自己打开的
const OWN: Duration = Duration::from_secs(3);

/// 程序写的「上面还有几行」（`↑ 44 more lines`）：改了大小数就变，不算提问里的字。
fn counts(text: &str) -> bool {
    let text = text.trim();
    text.starts_with('↑') && text.contains(|c: char| c.is_ascii_digit())
}

/// 提问滚出屏幕的行数最多补这么多（再长的请人到终端看）
const OVER_ROWS: u16 = 3000;

struct Watcher {
    conn: u64,
    request: u64,
    out: Outbox,
}

/// 屏幕的每一行最后一次变是在第几版。
#[derive(Default)]
struct Tracker {
    rev: u64,
    lines: Vec<Line>,
    shot: Option<Shot>,
    /// 窗口的大小最后一次变是在第几版
    sized: u64,
}

impl Tracker {
    /// 记下新的一屏；有变化（字、光标、主备用屏、模式、大小，`colors` 时还有行首的颜色）返回 true。
    fn update(&mut self, shot: Shot, colors: bool) -> bool {
        let rev = self.rev + 1;
        let mut changed = false;
        if self.lines.len() != shot.rows.len() {
            self.lines = vec![Line::default(); shot.rows.len()];
            changed = true;
        }
        for (at, (line, row)) in self.lines.iter_mut().zip(&shot.rows).enumerate() {
            let style = (shot.styles.get(at)).filter(|_| colors);
            let style = style.map_or("", String::as_str);
            let same = line.text == row.text && line.wraps == row.wraps && line.faint == row.faint;
            let fills = shot.fills.get(at).cloned().unwrap_or_default();
            let same = same && line.style == style && line.fills == fills;
            if !same || line.at == 0 {
                *line = Line {
                    text: row.text.clone(),
                    wraps: row.wraps,
                    faint: row.faint,
                    style: style.to_string(),
                    fills,
                    at: rev,
                };
                changed = true;
            }
        }
        let state = |shot: &Shot| {
            (
                shot.cursor,
                shot.shown,
                shot.alt,
                shot.paste,
                shot.mouse,
                shot.app_cursor,
                shot.size,
            )
        };
        changed |= self.shot.as_ref().map(state) != Some(state(&shot));
        if self.shot.as_ref().is_some_and(|was| was.size != shot.size) {
            self.sized = rev;
        }
        self.shot = Some(shot);
        if changed {
            self.rev = rev;
        }
        changed
    }

    /// 从第 `rev` 版到现在变过没有，`noise` 那几行（[`View::noise`]）不算。大小变过的，那几行说的是别的了。
    fn moved(&self, rev: u64, noise: &[[u16; 2]]) -> bool {
        let aside = |row: usize| {
            (noise.iter()).any(|[from, to]| (*from as usize..=*to as usize).contains(&row))
        };
        self.sized > rev
            || (self.lines.iter().enumerate()).any(|(row, line)| line.at > rev && !aside(row))
    }

    fn screen(&self) -> Option<Screen> {
        let shot = self.shot.as_ref()?;
        Some(Screen {
            rev: self.rev,
            cols: shot.size.cols,
            rows: shot.size.rows,
            alt: shot.alt,
            title: shot.title.clone(),
            cursor: Cursor {
                row: shot.cursor.0,
                col: shot.cursor.1,
                shown: shot.shown,
            },
            modes: Modes {
                paste: shot.paste,
                mouse: shot.mouse,
                app_cursor: shot.app_cursor,
            },
            lines: self.lines.clone(),
            over: Vec::new(),
            kept: false,
        })
    }
}

/// 不认对话，只看一个终端停在什么上：画面由插件认，它依据的那几行变了才再问。不算数的那几行（[`View::noise`]：
/// 框以上的内容、转圈、计时）怎么变都不管：开场的动画会一直画下去。
pub(crate) struct Eye {
    plugin: Arc<Running>,
    tracker: Tracker,
    /// 认成的，依据的是第几屏，从什么时候起没变过
    view: Option<(View, u64, Instant)>,
    /// 上次没问出来的是第几屏：变了再问
    missed: u64,
}

impl Eye {
    pub(super) fn new(plugin: Arc<Running>) -> Eye {
        Eye {
            plugin,
            tracker: Tracker::default(),
            view: None,
            missed: 0,
        }
    }

    /// 看一眼：停在什么上（[`posing`]，记到 [`Session::posing`]），这个样子多久了。问不出来是 None。
    pub fn look(&mut self, session: &Session) -> Option<(Option<bool>, Duration)> {
        self.tracker.update(session.shot()?, self.plugin.colors);
        // 没认出来的，哪一行变了都再问
        let stands = |(view, rev, _): &(View, u64, Instant)| {
            let noise = posing(view.screen).map_or(&[][..], |_| &view.noise);
            !self.tracker.moved(*rev, noise)
        };
        if !self.view.as_ref().is_some_and(stands) {
            let rev = self.tracker.rev;
            if rev == self.missed {
                return None;
            }
            let ask = ViewAsk {
                at: At {
                    session: session.id.clone(),
                    ..At::default()
                },
                screen: self.tracker.screen()?,
            };
            self.view = None;
            self.missed = rev;
            let view: View = self.plugin.call("view", &ask).ok()?;
            self.missed = 0;
            self.view = Some((view, rev, Instant::now()));
        }
        let (view, _, since) = self.view.as_ref()?;
        let posing = posing(view.screen);
        session.poses(posing);
        Some((posing, since.elapsed()))
    }

    /// 状态行上写着哪种权限模式；问不出来、不停在输入框上的是 None。
    pub fn mode(&mut self, session: &Session) -> Option<String> {
        let (posing, _) = self.look(session)?;
        let (view, ..) = self.view.as_ref().filter(|_| posing == Some(false))?;
        view.status.mode.clone()
    }

    /// 输入框里写着什么、附着几张图；问不出来、不停在输入框上的是 None。
    pub fn draft(&mut self, session: &Session) -> Option<Draft> {
        let (posing, _) = self.look(session)?;
        let (view, ..) = self.view.as_ref().filter(|_| posing == Some(false))?;
        Some(view.draft.clone())
    }
}

/// 停在提问、菜单、登录这类上（[`Session::posing`]）；认不出是 None。
pub(super) fn posing(screen: ScreenKind) -> Option<bool> {
    match screen {
        ScreenKind::Ask | ScreenKind::Terminal => Some(true),
        ScreenKind::Input => Some(false),
        ScreenKind::Unknown | ScreenKind::Starting => None,
    }
}

/// 没连着对话的终端（还没有插件做这家程序）现在的一屏：录样本、临时看一眼用。
pub fn plain_screen(shot: Shot, colors: bool) -> Option<Screen> {
    let mut tracker = Tracker::default();
    tracker.update(shot, colors);
    tracker.screen()
}

/// 答完的那一轮（[`Talk::turned`]）。
#[derive(Debug, Clone, Default)]
pub struct Turned {
    /// 最后一条回复
    pub reply: String,
    /// 停在出错上：[`Body::Error`]
    pub error: Option<fr_core::agent::Body>,
}

/// 别的会话发来的一条答完没有（[`Talk::answered`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answered {
    /// 对话里没有这一条
    Missing,
    Working,
    /// 这一轮最后一段回复；没答成的是原因
    Done(Result<String, String>),
}

/// 别的会话发来的 `id` 那条在 `items` 里答完没有，这一轮什么时候结束的（毫秒）。中途人又插了话的，算同一轮；
/// 结束以后程序自己接着说的（后台命令跑完了），取最后说的。
fn answer_in(items: &[Item], id: &str) -> (Answered, u64) {
    let ours = |item: &Item| match &item.body {
        Body::User { text, .. } => fr_core::mail::read(text).is_some_and(|mail| mail.id == id),
        _ => false,
    };
    let Some(at) = items.iter().rposition(ours) else {
        return (Answered::Missing, 0);
    };
    let (mut reply, mut ended) = (None, None);
    for item in &items[at + 1..] {
        match &item.body {
            Body::User { .. } if ended.is_some() => break,
            Body::Assistant { text } if !text.trim().is_empty() => {
                (reply, ended) = (Some(text.clone()), None);
            }
            Body::Turn { outcome, .. } => ended = Some((*outcome, item.end.unwrap_or(item.at))),
            _ => {}
        }
    }
    let Some((outcome, at)) = ended else {
        return (Answered::Working, 0);
    };
    let answer = match (outcome, reply) {
        (fr_core::agent::TurnEnd::Stopped, _) => Err(tr("用户已停止").to_string()),
        (_, Some(reply)) => Ok(reply),
        (_, None) => Err(tr("对方出错，没有回复").to_string()),
    };
    (Answered::Done(answer), at)
}

/// 程序在等人回答的一件事（[`Talk::pending`]）。
#[derive(Debug, Clone)]
pub struct Pending {
    pub ask: Ask,
    pub what: Wanted,
    /// 一句话写它问的什么
    pub title: String,
}

/// 停在用量上限上（[`Talk::limited`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limited {
    /// 记录里的哪一条
    pub item: String,
    /// 到了哪一项，不知道是空的
    pub which: String,
    /// 什么时候重置（记录里写了的）
    pub resets: Option<u64>,
    /// 什么时候停下的（1970 年以来的秒数）
    pub at: u64,
}

impl Limited {
    /// 记录里没写什么时候重置的，当是 5 小时那一档。
    fn until(&self) -> u64 {
        self.resets.unwrap_or(self.at + 5 * 3600)
    }
}

/// 等人批准的是什么，读得准的才有。
#[derive(Debug, Clone, PartialEq)]
pub enum Wanted {
    Command {
        line: String,
        /// 在哪个目录里运行；空的是会话的目录
        cwd: String,
    },
    Edit(Vec<FileEdit>),
    Web(String),
    Question,
    /// 别的，或者读不准
    Unclear,
}

/// 「新建对话」启动时选的（空的是没选）。
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Picks {
    pub model: String,
    pub effort: String,
    pub mode: String,
}

/// 「新建对话」写的第一句话。
struct Held {
    text: String,
    at: HeldAt,
}

enum HeldAt {
    /// kuaid 拿着，等程序停在输入框上再交
    Waiting,
    /// 交出去了
    Sent,
    /// 没交成：原因；那时最后一句用户的话（[`Talk::last_said`]），变了就是人又说了、或者其实交到了
    Stuck { why: String, said: String },
}

/// 人自己打开的菜单、对话框（见 [`OWN`]）。
#[derive(Clone)]
struct Own {
    ask: String,
    /// 什么时候冒出来的（毫秒）
    at: u64,
    /// 插件说只有人自己打得开（[`fr_plugin::proto::AskView::opened`]）：不用再看是不是刚交过一句话
    sure: bool,
}

struct Core {
    /// 两个组各是第几次接手
    serve: BTreeMap<Group, u64>,
    opened: BTreeMap<Group, bool>,
    /// 各组上一次是哪个插件在做（`名字@版本`；没人做是空的）
    by: BTreeMap<Group, String>,
    bind: u64,
    /// 认领的会话号
    conversation: Option<String>,
    /// 认会话时插件给的：记录在哪（原样带回给它）
    records: serde_json::Value,
    bound: LocateState,
    sure: bool,
    version: Option<String>,
    /// 程序自己登记的状态（`idle`、`busy`、`waiting`）
    registered: String,
    /// 能换到「完全访问」、在「规划」里不拦（[`Located::loose`]）
    loose: bool,
    /// 这个版本没人做、分不清是哪个对话：对话页写的原因
    trouble: String,
    /// 现在没有插件读这个对话的原因（起不来、这个版本没人做）
    down: String,

    // 记录
    r#gen: Option<String>,
    tail: String,
    /// 各条手上的修订号
    revs: HashMap<String, u64>,
    /// 「第一条是第几条」↔ 往前翻的游标：游标是插件自己定的，客户端翻历史带的是数
    pages: Vec<(usize, String)>,
    open_turn: bool,
    info: RecInfo,
    records_at: Option<Instant>,
    /// 插件盯着这份记录（[`Records::watched`]）
    watched: bool,
    /// 钩子报的状态（经预设、定时任务开的才有）、是什么时候变成这样的
    hook: Option<(HookState, Instant)>,

    // 画面
    tracker: Tracker,
    view: Option<View>,
    /// `view` 是对着第几版的屏幕判断的
    view_rev: u64,
    /// 这个判断是什么时候问来的
    view_at: Option<Instant>,
    /// 状态行上最近一次写着的权限模式；还没看到过是空的
    mode: String,
    /// 看到它的时候窗口多宽、按过几次 Shift+Tab
    mode_seen: (u16, u64),
    /// 状态行上最近一次写着的速度档（编号）；还没看到过是空的
    tier: String,
    /// 问画面连着几次没问出来（插件慢、报错），和到什么时候再问（[`Core::missed`]）
    misses: u32,
    ask_again: Option<Instant>,
    /// 测试用：接下来这么多次问画面都当没等到
    #[cfg(test)]
    deaf: u32,
    /// 认出过这家程序的界面
    recognized: bool,
    /// 程序启动好了，对话也认过、记录也读过一遍了（见 [`Talk::step`]）。这之前都报正在启动：先报闲着，
    /// 各端会闪一下空的对话
    up: bool,
    /// 到这时还认不出界面的，不再当成正在启动。程序早就在跑的（常驻进程重启过）已经过了
    patience: Instant,
    /// 从什么时候起认不出界面（或插件一直报错）；认得出是 None
    unseen: Option<Instant>,
    busy_at: Option<Instant>,
    working_since: Option<u64>,
    /// `working_since` 算的是记录里的第几轮；这一轮还没写进记录的是 None
    working_turn: Option<u32>,
    /// 程序最近在哪个目录里干活（改的文件、命令的工作目录）
    last_dir: PathBuf,
    /// 实际在改的工作树（[`Info::work`]）
    work: String,
    /// 提问的记号 → 发给它的编号
    ask_mark: String,
    ask_id: String,
    /// 屏幕上的提问没画全，马上去看全：先不给人看半截（[`Peeked::Later`]）
    half: bool,
    asks: u64,
    /// 对话里答不了的那一块画面（[`glimpse`]）
    glimpse: Option<Box<Glimpse>>,
    /// 键盘被没认出来的框占着，和占过几次
    stray: Option<glimpse::Stray>,
    strays: u64,
    /// 新来的提问先不给会话列表看：定时任务的自动回答要先看答不答得了（[`Talk::guard`]）
    guarded: bool,
    /// 停在用量上限上，重置后替不替人继续（[`Info::rest`]）
    rest: Option<fr_core::agent::Rest>,
    /// 在等别的会话回复的（[`Talk::awaits`]）
    awaits: Vec<fr_core::mail::Await>,
    /// 放到后台的命令（[`jobs`]）
    jobs: jobs::Jobs,
    /// 旁问
    asides: act::Kept,
    /// 先不给看的那一个，和从什么时候起
    hushed: Option<(String, Instant)>,
    /// 人自己打开的菜单、对话框（[`OWN`]），和它是什么时候冒出来的（毫秒）：对话里照样能选，会话列表不当成
    /// 等人
    own: Option<Own>,
    /// 问了没停下来等的几题里，答了、跳过了的（记录要过一会儿才写，跳过的不写）
    settled: HashSet<String>,
    listed: act::Listed,
    /// 人最近一次在对话里说话
    spoke: Option<Instant>,
    full: Option<Full>,
    /// 改高也没看全的那一屏（屏幕上的字），看了几次
    blind: (String, u32),
    title: String,
    /// 在对话里换成的模型、思考深度
    picked_model: Option<Picked>,
    picked_effort: Option<Picked>,
    /// 换好了、屏幕上还写着的旧的思考深度（干活时换的，下一次请求才用上）：它变了才又照屏幕上的
    stale_effort: Option<String>,
    /// 在对话里换成的权限模式（状态行上不写模式的程序）
    picked_mode: Option<Picked>,
    /// 上面三样里有启动时选的、还没和记录对过：头一次读到记录时，把「换的时候记录里写的」记成那时的
    /// （恢复的对话，记录里是上一轮的）
    picked_at_launch: bool,
    /// 换过几次权限模式：等着换上去时又选了别的，照后选的
    mode_asks: u64,
    /// kuaid 正在替人换选项（开着程序的面板）
    driving: bool,
    /// 替人换选项时程序再问了一句，还没答：换的哪个选项、换成什么
    pending: Option<(String, String)>,
    /// 「新建对话」写的第一句话：对话页当成排着的话显示，记录里有了才去掉
    held: Option<Held>,
    /// 那句话是什么时候交出去的
    handed: Option<Instant>,
    /// 干活时说的，还排着队
    queue: queue::Queue,
    /// 干过活（问过它）：没干过、记录里也没有终端开了以后的是刚打开的（[`Brief::blank`]）
    worked: bool,
    /// 告诉过会话在干活了（[`Session::turn`]）
    told: bool,
    /// 最近一次看到它在干活的时候（Unix 毫秒）
    busy_until: u64,
    /// 两次读记录之间问完、答完了一轮，没赶上看它干活
    missed: bool,
    /// 照画面、钩子、记录合成的状态。给外面的在 `state` 里：第一句话还拿着时，停在输入框上不算闲着
    stage: Status,

    locate_at: Option<Instant>,
    locate_now: bool,
    /// 最近一次在干活的时候（之后一阵子照干活时的间隔追读记录）
    active_at: Option<Instant>,

    state: State,
    watchers: Vec<Watcher>,
    /// 看着哪些子会话（[`side`]）
    sides: Vec<Watcher>,
    side_pages: side::Pages,
    /// 各个子会话：排着的话、对话里最后一句用户的话的编号
    side_said: HashMap<String, (queue::Queue, String)>,
}

pub struct Talk {
    pub term: String,
    session: Weak<Session>,
    /// 终端开在哪
    cwd: String,
    /// 终端什么时候开的（1970 年以来的毫秒数）
    opened: u64,
    /// 程序用的哪个登录（额度按它查）
    pub login: crate::quota::Login,
    /// 开它的预设命令
    pub command: String,
    pub program: Program,
    pub pid: u32,
    /// 程序什么时候启动的（1970 年以来的毫秒数，查不到是 0）
    started: u64,
    argv: Vec<String>,
    /// 在运行环境里：`pid` 是包好的那条命令
    wrapped: Option<Wrapped>,
    run: u64,
    plugins: Arc<Plugins>,
    stop: AtomicBool,
    /// 一次只做一个往终端里写的动作
    acting: Mutex<()>,
    /// 测试用：再过这么多次写键，正要写的时候做这件事（[`Talk::disturb`]）
    #[cfg(test)]
    disturbing: Mutex<Option<(usize, Disturbance)>>,
    /// 一次只有一处在看画面：临时改高的时候，别处看到的不是平常的样子
    looking: Mutex<()>,
    /// 问过这家程序能选什么了
    caps_asked: AtomicBool,
    /// kuaid 自己认的会话号（[`Talk::spot`]）
    spotted: Mutex<Spotted>,
    /// 程序的 mod 画的横条、面板，上下文的明细
    drawn: Mutex<crate::mods::Drawn>,
    core: Mutex<Core>,
}

#[cfg(test)]
type Disturbance = Box<dyn FnOnce() + Send>;

/// 在对话里换成的一个选项（模型、思考深度、权限模式）。
struct Picked {
    value: String,
    /// 换的时候记录里写的：记录里的变了就照记录
    was: Option<String>,
    /// 干活时换的：是第几轮。这一轮里的记录可能到结束才写，写着换以前的
    turn: Option<u32>,
}

impl Picked {
    fn at_launch(value: String) -> Self {
        Picked {
            value,
            was: None,
            turn: None,
        }
    }

    /// 记录里现在写着 `now`（到第 `turn` 轮）：还照选的写吗。`same` 说记录里的和选的是不是同一个。
    fn holds(
        &mut self,
        now: &Option<String>,
        turn: u32,
        same: impl Fn(&str, &str) -> bool,
    ) -> bool {
        if self.was == *now {
            return true;
        }
        let late = self.turn.is_some_and(|at| turn <= at)
            && !(now.as_deref()).is_some_and(|now| same(now, &self.value));
        if late {
            self.was = now.clone();
        }
        late
    }
}

/// 速度档 `id` 的名字，小写。
fn tier_name(caps: &fr_core::agent::Caps, id: &str) -> String {
    let named = caps.models.iter().flat_map(|model| &model.tiers);
    let named = named.filter(|tier| tier.id == id && !tier.name.is_empty());
    named
        .map(|tier| tier.name.as_str())
        .next()
        .unwrap_or(id)
        .to_lowercase()
}

/// 状态行上写的速度档 `shown`（编号、名字都行）的编号。
fn tier_id(caps: &fr_core::agent::Caps, shown: &str) -> String {
    (caps.models.iter().flat_map(|model| &model.tiers))
        .find(|tier| tier.id == shown || tier.name.eq_ignore_ascii_case(shown))
        .map_or(shown, |tier| tier.id.as_str())
        .to_string()
}

/// 记录里写的模型（`claude-fable-5-2`）是清单里的哪一个（`claude-fable-5-2[1m]`、`sonnet`）：对话页照
/// 清单里的编号认现在的模型、列它的思考深度。对不上的照原样。
pub(super) fn listed_model(caps: &fr_core::agent::Caps, model: &str) -> String {
    if model.is_empty() || caps.model(model).is_some() {
        return model.to_string();
    }
    let lower = model.to_lowercase();
    let parts: Vec<&str> = lower.split(|c: char| !c.is_ascii_alphanumeric()).collect();
    // 清单里的编号多一个方括号里的后缀，或者是记录里那个名字中的一段
    let longer = (caps.models.iter()).find(|one| {
        (one.id.to_lowercase().strip_prefix(&lower)).is_some_and(|rest| rest.starts_with('['))
    });
    let alias = || (caps.models.iter()).find(|one| parts.contains(&one.id.to_lowercase().as_str()));
    longer
        .or_else(alias)
        .map_or(model.to_string(), |one| one.id.clone())
}

pub(super) fn events_chunk(request: u64, events: &[Event]) -> Response {
    Response {
        id: request,
        chunk: true,
        result: Some(json!({ "events": events })),
        ..Default::default()
    }
}

impl Core {
    /// 问画面没问出来：过 1、2、4……秒（最多 10）再问。没等到的，插件多半还在做，接着问会占满它的道，它的
    /// 别的会话都认不出了。
    fn missed(&mut self) {
        let wait = Duration::from_secs(1 << self.misses.min(4)).min(Duration::from_secs(10));
        self.misses += 1;
        self.ask_again = Some(Instant::now() + wait);
        self.unseen.get_or_insert_with(Instant::now);
    }

    /// 会话列表里有没有它（见 [`Talk::brief`]）。
    fn shown(&self) -> bool {
        match self.bound {
            LocateState::Bound => self.conversation.is_some(),
            LocateState::Pending => self.recognized,
            _ => false,
        }
    }

    /// 照着改、推给订阅的。
    fn emit(&mut self, events: Vec<Event>) {
        if events.is_empty() {
            return;
        }
        self.watchers.retain(|watcher| !watcher.out.is_closed());
        for watcher in &self.watchers {
            watcher
                .out
                .push(&events_chunk(watcher.request, &events), &[]);
        }
        for event in events {
            self.state.apply(event);
        }
    }

    /// 手上的提问没了。
    fn dismiss(&mut self) {
        self.pending = None;
        if self.ask_id.is_empty() {
            return;
        }
        let id = std::mem::take(&mut self.ask_id);
        self.ask_mark.clear();
        self.emit(vec![Event::Answered { id }]);
    }

    /// 屏幕上还是那个提问：原来说不准要批准的是什么，记录里有了、插件找到原文了，就换掉它。
    fn reask(&mut self, view: &View) {
        if self.ask_id.is_empty() || self.ask_mark != view.ask.mark {
            return;
        }
        let Some(old) = self.state.asks.iter().find(|ask| ask.id == self.ask_id) else {
            return;
        };
        if !matches!(old.kind, AskKind::Approve { custom: false, .. }) || !old.item.is_empty() {
            return;
        }
        let new = card(&self.ask_id, view, &self.state.items);
        if (!new.item.is_empty() || new.what.is_some()) && new != *old {
            self.emit(vec![Event::Ask(Box::new(new))]);
        }
    }

    /// 屏幕上问的还是那一次调用，只是写法变了（窗口窄了、矮了，程序把标题、选项写得短一些）：提问还是原来的
    /// 那个，照现在的写。
    fn reworded(&mut self, view: &View) -> bool {
        let Some(old) = self.state.asks.iter().find(|ask| ask.id == self.ask_id) else {
            return false;
        };
        let new = card(&self.ask_id, view, &self.state.items);
        let approve = |ask: &Ask| matches!(ask.kind, AskKind::Approve { custom: false, .. });
        if new.item.is_empty() || new.item != old.item || !approve(&new) || !approve(old) {
            return false;
        }
        self.ask_mark = view.ask.mark.clone();
        if new != *old {
            self.emit(vec![Event::Ask(Box::new(new))]);
        }
        true
    }

    /// 程序停在提问、菜单、登录这类上，替人写的字会落进去（[`Session::posing`]）；认不出是 None。
    fn posing(&self) -> Option<bool> {
        posing(self.view.as_ref()?.screen)
    }

    /// 照 `view`，手上的提问要换掉、没了、冒出来一个：换成哪个（没了是空的）。
    fn turned<'a>(&self, view: &'a View) -> Option<&'a str> {
        // 这时不动提问，见 [`Talk::asking`]
        if self.driving || self.half {
            return None;
        }
        let ask = &view.ask;
        match ask.state {
            Presence::Present if ask.mark.is_empty() => None,
            Presence::Present => (self.ask_mark != ask.mark).then_some(ask.mark.as_str()),
            Presence::None | Presence::Unsupported => (!self.ask_id.is_empty()).then_some(""),
            Presence::Unknown => None,
        }
    }

    /// 整份重发（换了对话、记录换了代）。
    fn resend(&mut self) {
        let snapshot = self.state.snapshot();
        self.watchers.retain(|watcher| !watcher.out.is_closed());
        for watcher in &self.watchers {
            let events = [Event::Snapshot(Box::new(snapshot.clone()))];
            watcher
                .out
                .push(&events_chunk(watcher.request, &events), &[]);
        }
    }

    /// 能不能换到「完全访问」。能选什么先来了的，再发一次。
    fn loosen(&mut self, loose: bool) {
        if std::mem::replace(&mut self.loose, loose) == loose || self.state.caps.modes.is_empty() {
            return;
        }
        let mut caps = self.state.caps.clone();
        caps.loose = loose;
        self.emit(vec![Event::Caps(Box::new(caps))]);
    }

    /// 丢掉手上的记录（换了对话、换了代、插件重启）：下一次重新 `open`。
    fn drop_records(&mut self) {
        self.r#gen = None;
        self.tail.clear();
        self.revs.clear();
        self.pages.clear();
        self.open_turn = false;
        self.info = RecInfo::default();
        self.records_at = None;
        self.watched = false;
        self.state.items.clear();
        self.state.first = 0;
    }
}

impl Talk {
    pub(super) fn new(
        session: &Arc<Session>,
        found: super::Found,
        run: u64,
        plugins: Arc<Plugins>,
    ) -> Arc<Talk> {
        let super::Found {
            program,
            pid,
            argv,
            wrapped,
        } = found;
        let info = Info {
            agent: program,
            status: Status::Starting,
            cwd: session.cwd.clone(),
            ..Info::default()
        };
        let command =
            (session.start()).map_or_else(|| program.bin().to_string(), |start| start.command);
        let started = crate::term::process_started(pid);
        let running = started.map_or(0, |started| now_ms().saturating_sub(started));
        // 在运行环境里的写不到这边
        let drawn = wrapped.is_none();
        let patience = match wrapped {
            Some(_) => UNSEEN_INSIDE,
            None => UNSEEN_START,
        };
        Arc::new(Talk {
            term: session.id.clone(),
            session: Arc::downgrade(session),
            cwd: session.cwd.clone(),
            opened: session.created_at() * 1000,
            login: match wrapped {
                Some(_) => crate::quota::Login::of(program, &command),
                None => crate::quota::Login::running(program, pid, &argv, &command),
            },
            command,
            program,
            pid,
            started: started.unwrap_or(0),
            argv,
            wrapped,
            run,
            plugins,
            stop: AtomicBool::new(false),
            caps_asked: AtomicBool::new(false),
            spotted: Mutex::default(),
            drawn: Mutex::new(match drawn {
                true => crate::mods::Drawn::of(&session.id, program.id, started.unwrap_or(0)),
                false => crate::mods::Drawn::default(),
            }),
            acting: Mutex::new(()),
            #[cfg(test)]
            disturbing: Mutex::new(None),
            looking: Mutex::new(()),
            core: Mutex::new(Core {
                serve: BTreeMap::from([(Group::Session, 1), (Group::Screen, 1)]),
                opened: BTreeMap::new(),
                by: BTreeMap::new(),
                bind: 1,
                conversation: None,
                records: serde_json::Value::Null,
                bound: LocateState::Pending,
                sure: false,
                version: None,
                registered: String::new(),
                loose: false,
                trouble: String::new(),
                down: String::new(),
                r#gen: None,
                tail: String::new(),
                revs: HashMap::new(),
                pages: Vec::new(),
                open_turn: false,
                info: RecInfo::default(),
                records_at: None,
                watched: false,
                hook: None,
                tracker: Tracker::default(),
                view: None,
                view_rev: 0,
                view_at: None,
                mode: String::new(),
                mode_seen: (0, 0),
                tier: String::new(),
                misses: 0,
                ask_again: None,
                #[cfg(test)]
                deaf: 0,
                recognized: false,
                up: false,
                patience: Instant::now() + patience.saturating_sub(Duration::from_millis(running)),
                unseen: None,
                busy_at: None,
                working_since: None,
                working_turn: None,
                last_dir: PathBuf::new(),
                work: String::new(),
                ask_mark: String::new(),
                ask_id: String::new(),
                half: false,
                asks: 0,
                glimpse: None,
                stray: None,
                strays: 0,
                guarded: false,
                rest: None,
                awaits: Vec::new(),
                jobs: jobs::Jobs::default(),
                asides: act::Kept::default(),
                hushed: None,
                own: None,
                settled: HashSet::new(),
                listed: act::Listed::default(),
                spoke: None,
                full: None,
                blind: (String::new(), 0),
                title: String::new(),
                picked_model: None,
                picked_effort: None,
                stale_effort: None,
                picked_mode: None,
                mode_asks: 0,
                picked_at_launch: false,
                driving: false,
                pending: None,
                held: None,
                handed: None,
                queue: queue::Queue::default(),
                worked: false,
                told: false,
                busy_until: 0,
                missed: false,
                stage: Status::Starting,
                locate_at: None,
                locate_now: true,
                active_at: None,
                state: State {
                    info,
                    ..State::default()
                },
                watchers: Vec::new(),
                sides: Vec::new(),
                side_pages: Default::default(),
                side_said: HashMap::new(),
            }),
        })
    }

    fn core(&self) -> std::sync::MutexGuard<'_, Core> {
        self.core.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn at(&self, core: &Core, group: Group) -> At {
        At {
            session: self.term.clone(),
            run: self.run,
            bind: core.bind,
            serve: core.serve.get(&group).copied().unwrap_or(1),
        }
    }

    /// 做这一组的那个插件（没起的起来）。这个版本没人做是 `Err(None)`。`now`：刚才没起来的也马上再试
    /// （用户要的）；这个线程自己隔一会就来一次，先歇着。
    fn plugin(&self, group: Group, now: bool) -> Result<Arc<Running>, Option<RpcError>> {
        let version = (self.core().version.as_deref()).and_then(Version::parse);
        let name = (self.plugins.pick(self.program.id, group, version.as_ref()))
            .ok_or(None)?
            .name
            .clone();
        let plugin = match now {
            true => self.plugins.get(&name),
            false => self.plugins.steady(&name),
        };
        plugin.map_err(|err| {
            // 自动选的起不来：还有别的候选就换下一家，下一步用它
            (self.plugins).failed(self.program.id, group, &name, version.as_ref());
            Some(err)
        })
    }

    /// 读这个对话的那个插件，用户要看的时候用。
    fn reader(&self) -> Result<Arc<Running>, RpcError> {
        (self.plugin(Group::Session, true))
            .map_err(|err| err.unwrap_or_else(|| both(|| unread().to_string())))
    }

    /// 这次运行用着的插件（心跳时算谁有人用）。
    pub fn plugins_used(&self) -> Vec<String> {
        let version = (self.core().version.as_deref()).and_then(Version::parse);
        [Group::Session, Group::Screen]
            .iter()
            .filter_map(|group| self.plugins.pick(self.program.id, *group, version.as_ref()))
            .map(|manifest| manifest.name.clone())
            .collect()
    }

    /// 这次运行所在的会话；结束、归档、休眠了的没有。
    pub(super) fn session(&self) -> Option<Arc<Session>> {
        (self.session.upgrade()).filter(|session| !session.discarded())
    }

    /// 这次运行还在。不在了的留在表里，等盯终端的线程看到。
    pub fn live(&self) -> bool {
        self.session().is_some()
    }

    /// 线程：一直做到这次运行结束。
    pub fn run(self: Arc<Talk>) {
        while !self.stop.load(Ordering::SeqCst) {
            let Some(session) = self.session() else {
                break;
            };
            self.step(&session);
            drop(session);
            std::thread::sleep(TICK);
        }
        self.finish();
    }

    pub fn end(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    pub(super) fn step(&self, session: &Session) {
        // 常驻进程要退出、换成新程序，插件都停了：不算没人做
        if self.plugins.closing() {
            return;
        }
        let by_session = self.plugin(Group::Session, false);
        let by_screen = self.plugin(Group::Screen, false).ok();
        self.core().down = match &by_session {
            Ok(_) => String::new(),
            Err(err) => (err.as_ref()).map_or(unread().to_string(), RpcError::said),
        };
        let by_session = by_session.ok();
        for (group, plugin) in [(Group::Session, &by_session), (Group::Screen, &by_screen)] {
            // 同一个插件重起过（心跳断了、开发模式改了文件）也算换了：新的进程不认得这个会话
            let by = (plugin.as_ref()).map_or(String::new(), |plugin| {
                format!("{}#{}", plugin.label, plugin.instance)
            });
            self.handed(group, &by);
            if let Some(plugin) = plugin {
                self.open(session, group, plugin);
            }
        }
        if let Some(plugin) = &by_screen {
            self.look(session, plugin);
        }
        if let Some(plugin) = &by_session {
            self.locate(plugin);
            self.read(plugin);
        }
        // 钩子报的状态：变了记下是什么时候变的
        let hook = session.hook_state();
        {
            let mut core = self.core();
            // 没人认画面的、一直认不出的，认出对话就算
            core.up |= core.view.as_ref().is_some_and(landed)
                || core.conversation.is_some()
                    && (by_screen.is_none() || Instant::now() >= core.patience);
            if core.hook.map(|(state, _)| state) != hook {
                core.hook = hook.map(|state| (state, Instant::now()));
            }
            // 换了插件、插件没了的，手上的判断也没了
            session.poses(core.posing());
        }
        self.vouch(session);
        self.drawn.locked().look();
        self.sync();
    }

    /// 它这次运行用的配置（列它以前的对话用）。
    pub fn config(&self) -> Option<Ctx> {
        let session = self.session.upgrade()?;
        Some(self.ctx(&session, &self.core(), Group::Session))
    }

    /// `chat.context`：上下文用在了哪些地方；程序说不出的是错误。
    pub fn usage(&self) -> anyhow::Result<fr_core::mods::Usage> {
        let usage = self.drawn.locked().usage().cloned();
        let usage = usage.ok_or_else(|| ApiError::not_found(tr("没有上下文的明细")))?;
        Ok(crate::mods::short(&usage, &self.core().state.info.cwd))
    }

    /// 它的程序从哪起的，和小 mod 说的（[`crate::about`]）。
    pub fn seat(&self) -> Option<(crate::about::Seat, crate::about::Told)> {
        let ctx = self.config().filter(|_| self.wrapped.is_none())?;
        Some((
            crate::about::Seat::of(&ctx),
            self.drawn.locked().told().clone(),
        ))
    }

    /// `chat.pane`：一个面板现在的画面。
    pub fn pane(&self, key: &str) -> anyhow::Result<fr_core::mods::PaneView> {
        (self.drawn.locked().pane(key)).ok_or_else(|| ApiError::not_found(tr("面板已关闭")))
    }

    /// 这一组换了一家做（改了选择、原来那家停用了），或那一家的进程换了一个：照插件没了那样换一次
    /// 接手。画面和操作组是对着会话组认出的对话做的，会话组换了它跟着换。
    fn handed(&self, group: Group, label: &str) {
        let was = self.core().by.insert(group, label.to_string());
        if was.as_ref().is_none_or(|was| was == label) {
            return;
        }
        self.lost(group);
        if group == Group::Session {
            self.lost(Group::Screen);
        }
        // 换了一家认画面的（不是同一个插件重起）：重新算认不认得出
        let name = |label: &str| label.split('#').next().unwrap_or_default().to_string();
        if group == Group::Screen && was.is_some_and(|was| name(&was) != name(label)) {
            self.core().unseen = None;
        }
    }

    /// `session.open`：这一组还没开过（刚开始、插件重启过）就开。
    fn open(&self, session: &Session, group: Group, plugin: &Arc<Running>) {
        let ask = {
            let core = self.core();
            if core.opened.get(&group).copied().unwrap_or(false) {
                return;
            }
            SessionOpen {
                at: self.at(&core, group),
                group,
                ctx: self.ctx(session, &core, group),
                pid: self.wrapped.is_none().then_some(self.pid),
                started: self.started,
                argv: self.argv.clone(),
                title: core.title.clone(),
                conversation: (self.wrapped.as_ref()).and_then(|one| one.conversation.clone()),
                runner: self.wrapped.as_ref().map(Wrapped::inside),
            }
        };
        // 没做的不用再告诉它
        let opened = (plugin.call::<serde_json::Value>("session.open", &ask))
            .map_or_else(|err| err.missing(), |_| true);
        self.core().opened.insert(group, opened);
    }

    fn ctx(&self, session: &Session, core: &Core, group: Group) -> Ctx {
        // 只有会话组拿得到环境变量（配置目录）：开这个终端时设的，程序自己的环境里不一样的照它（手动运行
        // 的包装脚本换了目录）
        let env = match (group, &self.wrapped) {
            // 运行环境里的看不到：照包的时候给的
            (Group::Session, Some(wrapped)) => wrapped.env.clone(),
            (Group::Session, None) => {
                let mut env: BTreeMap<String, String> = session.lifted().into_iter().collect();
                for var in self.program.config_vars() {
                    match crate::term::process_var(self.pid, var) {
                        Some(Some(dir)) => drop(env.insert(var.to_string(), dir)),
                        Some(None) => drop(env.remove(var)),
                        None => {}
                    }
                }
                env
            }
            _ => BTreeMap::new(),
        };
        Ctx {
            os: fr_plugin::manifest::Os::here().id().into(),
            home: fr_core::dir::home(),
            cwd: session.cwd.clone(),
            program: self.program.id.into(),
            argv: self.argv.clone(),
            command: String::new(),
            env,
            version: core.version.clone(),
            user: User { root: is_root() },
        }
    }

    /// 插件没了（重启过）：这一组换一次接手，重新开、重新认、重新读。
    fn lost(&self, group: Group) {
        let mut core = self.core();
        *core.serve.entry(group).or_insert(1) += 1;
        core.opened.insert(group, false);
        if group == Group::Session {
            core.r#gen = None;
            core.locate_now = true;
        }
        core.view = None;
        (core.misses, core.ask_again) = (0, None);
    }

    fn failed(&self, group: Group, plugin: &Running, err: &RpcError) {
        if !plugin.alive() || err.is(RpcError::CLOSED) || err.is(RpcError::STALE) {
            self.lost(group);
        }
    }

    // ---------- 认会话 ----------

    /// kuaid 自己看到的（见 [`LocateAsk::conversation`]、[`LocateAsk::open`]）。运行环境里的进程看不见，认不了。
    fn spot(&self) -> Spot {
        let Some(session) = self.session.upgrade().filter(|_| self.wrapped.is_none()) else {
            return Spot::default();
        };
        let since = UNIX_EPOCH + Duration::from_millis(self.opened);
        let process = (self.pid, &self.argv[..]);
        (self.spotted.locked()).look(&session, self.program, process, since)
    }

    fn locate(&self, plugin: &Arc<Running>) {
        let mut ask = {
            let mut core = self.core();
            let every = match core.bound {
                LocateState::Pending => LOCATE_UNBOUND,
                _ => LOCATE_EVERY,
            };
            let due = core.locate_now || core.locate_at.is_none_or(|at| at.elapsed() >= every);
            if !due || !core.opened.get(&Group::Session).copied().unwrap_or(false) {
                return;
            }
            core.locate_now = false;
            core.locate_at = Some(Instant::now());
            LocateAsk {
                at: self.at(&core, Group::Session),
                title: core.title.clone(),
                ..LocateAsk::default()
            }
        };
        let spot = self.spot();
        ask.conversation = spot.conversation;
        (ask.open, ask.elsewhere) = (spot.opened.here, spot.opened.elsewhere);
        ask.entered = (self.session.upgrade()).and_then(|session| session.entered_at());
        let found: Located = match plugin.call("locate", &ask) {
            Ok(found) => found,
            Err(err) => return self.failed(Group::Session, plugin, &err),
        };
        let mut core = self.core();
        // 问的时候的代次已经旧了：丢掉
        if ask.at != self.at(&core, Group::Session) {
            return;
        }
        if found.version.is_some() && found.version != core.version {
            core.version = found.version.clone();
        }
        // 认领过、这一次没认出来的（程序正在重写登记文件）：照上一次的
        if found.state != LocateState::Pending || core.conversation.is_none() {
            core.registered = found.status.clone();
            core.sure = found.sure;
        }
        core.loosen(found.loose);
        match (found.state, found.conversation) {
            (LocateState::Bound, Some(conversation)) => {
                core.trouble.clear();
                core.records = found.records;
                let claimed = core.conversation.clone();
                if claimed.as_deref() != Some(conversation.as_str()) {
                    // 第一次认出来是认领，代次不变；认领过以后认出别的就是换了对话
                    if claimed.is_some() {
                        core.bind += 1;
                    }
                    core.conversation = Some(conversation.clone());
                    core.drop_records();
                    if claimed.is_some() {
                        core.asides.clear();
                        core.state.asks.clear();
                        // 屏幕上正有提问的（新对话的确认框先出来了）：照当时的屏幕重新出卡片
                        core.ask_id.clear();
                        core.ask_mark.clear();
                        core.view_rev = 0;
                        core.resend();
                    }
                    let bind = BindSet {
                        at: self.at(&core, Group::Session),
                        conversation,
                    };
                    plugin.notify("bind.set", &bind);
                }
                core.bound = LocateState::Bound;
            }
            (LocateState::Ambiguous, _) => {
                core.bound = LocateState::Ambiguous;
                core.trouble = tr("无法确定此终端连接的对话，请切换到终端").into();
            }
            (LocateState::Gone, _) => core.bound = LocateState::Gone,
            // 认领过的不会回到「还认不出」
            _ if core.conversation.is_none() => core.bound = LocateState::Pending,
            _ => {}
        }
    }

    // ---------- 记录 ----------

    fn read(&self, plugin: &Arc<Running>) {
        let dirty = plugin.take_dirty(&self.term);
        // 这一代没了（记录刚建出来、换了一支）：马上重新打开，不等下一轮
        if self.read_once(plugin, dirty) {
            self.read_once(plugin, true);
        }
    }

    /// 读一次记录。返回 true：手上那一代没了，要重新打开。
    fn read_once(&self, plugin: &Arc<Running>, dirty: bool) -> bool {
        let ask = {
            let mut core = self.core();
            if core.bound != LocateState::Bound || core.conversation.is_none() {
                return false;
            }
            let active = core.active_at.is_some_and(|at| at.elapsed() < SETTLE);
            let every = match (active || core.open_turn, core.watched) {
                (true, false) => RECORDS_BUSY,
                (false, false) => RECORDS_IDLE,
                (true, true) => WATCHED_BUSY,
                (false, true) => WATCHED_IDLE,
            };
            if !dirty && core.records_at.is_some_and(|at| at.elapsed() < every) {
                return false;
            }
            core.records_at = Some(Instant::now());
            RecordsAsk {
                at: Some(self.at(&core, Group::Session)),
                reference: None,
                sub: String::new(),
                mode: match core.r#gen {
                    Some(_) => ReadMode::Tail,
                    None => ReadMode::Open,
                },
                r#gen: core.r#gen.clone(),
                tail: core.r#gen.as_ref().map(|_| core.tail.clone()),
                head: None,
                limit: SNAPSHOT_ITEMS,
            }
        };
        let records: Records = match plugin.call("records.read", &ask) {
            Ok(records) => records,
            Err(err) => {
                self.failed(Group::Session, plugin, &err);
                return false;
            }
        };
        let mut core = self.core();
        if ask.at.as_ref() != Some(&self.at(&core, Group::Session)) || ask.r#gen != core.r#gen {
            return false;
        }
        match records.state {
            RecordsState::Ok => {}
            // 暂时读不了：留着手上的，过一会儿再读
            RecordsState::Busy => return false,
            RecordsState::Cursor => {
                core.r#gen = None;
                return true;
            }
            RecordsState::Gone => {
                core.bound = LocateState::Gone;
                return false;
            }
        }
        let opening = ask.mode == ReadMode::Open;
        // 这一代没了：丢掉手上的，重新 open
        if !opening && core.r#gen.as_deref() != Some(records.r#gen.as_str()) {
            core.drop_records();
            return true;
        }
        if opening {
            let asks = std::mem::take(&mut core.state.asks);
            core.drop_records();
            core.records_at = Some(Instant::now());
            core.state.asks = asks;
            core.r#gen = Some(records.r#gen.clone());
            if records.more_before {
                core.state.first = FAR;
                core.pages.push((FAR, records.head.clone()));
            }
        }
        core.tail = records.tail;
        core.open_turn = records.open_turn;
        // 用户最后说的那句比最近一次看到它干活还晚，这一轮又已经完了：没赶上看
        let said =
            (records.items.iter().rev()).find(|rec| matches!(rec.item.body, Body::User { .. }));
        if let (Some(rec), Some(session)) = (said, self.session.upgrade()) {
            session.heard(rec.item.at);
        }
        if let Some(rec) = said.filter(|_| !opening && !core.open_turn && !core.told) {
            core.missed |= rec.item.at > core.busy_until;
        }
        core.watched = records.watched;
        if let Some(info) = records.info {
            // 旧的不盖新的
            if info.turn >= core.info.turn {
                core.info = info;
            }
        }
        if opening && std::mem::take(&mut core.picked_at_launch) {
            let (model, effort, mode) = (
                core.info.model.clone(),
                core.info.effort.clone(),
                core.info.mode.clone(),
            );
            if let Some(picked) = core.picked_model.as_mut() {
                picked.was = model;
            }
            if let Some(picked) = core.picked_effort.as_mut() {
                picked.was = effort;
            }
            if let Some(picked) = core.picked_mode.as_mut() {
                picked.was = mode;
            }
        }
        // 程序换了地方干活（改的文件、命令的工作目录）：放开锁以后认它在哪个工作树
        let moved = (records.items.iter().rev())
            .find_map(|rec| item_dir(&rec.item, &self.cwd))
            .filter(|dir| *dir != core.last_dir);
        if let Some(dir) = &moved {
            core.last_dir = dir.clone();
        }
        let mut events = Vec::new();
        for mut rec in records.items {
            super::images::shown(&mut rec.item);
            let id = rec.item.id.clone();
            if core.revs.get(&id).is_some_and(|rev| *rev >= rec.rev) {
                continue;
            }
            core.revs.insert(id, rec.rev);
            events.push(Event::Item(Box::new(rec.item)));
        }
        if opening {
            // 第一次读到的不一条条推：照着改完整份重发
            for event in events {
                core.state.apply(event);
            }
            core.resend();
        } else {
            core.emit(events);
        }
        // 屏幕上问的那一条刚写进记录
        if let Some(view) = core.view.clone() {
            core.reask(&view);
        }
        // 那个工作树删掉了：退回终端开在的目录
        if moved.is_none() && !core.work.is_empty() && !Path::new(&core.work).is_dir() {
            core.work.clear();
            core.last_dir = PathBuf::new();
        }
        drop(core);
        if let Some(dir) = moved {
            self.follow(&dir);
        }
        false
    }

    /// 程序在 `dir` 里干活：是这个仓库的另一个工作树就记进 [`Info::work`]，回到终端开在的那个就清掉。
    /// 别的仓库、不是仓库的不管。
    fn follow(&self, dir: &Path) {
        let Some((top, common)) = worktree_of(dir) else {
            return;
        };
        let Some((home, home_common)) = worktree_of(Path::new(&self.cwd)) else {
            return;
        };
        if !same_path(&common, &home_common) {
            return;
        }
        let work = match same_path(&top, &home) {
            true => String::new(),
            false => crate::dirs::shown(&top),
        };
        let mut core = self.core();
        // 查的时候又换了地方：以后来的为准
        if core.last_dir == dir {
            core.work = work;
        }
    }

    /// `chat.image`：记录里用户发的一张图（编号是 agent 实现编的）。
    pub fn image(&self, id: &str) -> Result<fr_plugin::proto::ImageData, RpcError> {
        let ask = fr_plugin::proto::ImageAsk {
            at: Some(self.at(&self.core(), Group::Session)),
            reference: None,
            sub: String::new(),
            id: id.to_string(),
        };
        self.reader()?.call("records.image", &ask)
    }

    /// `chat.history`：更早的一页。
    pub fn history(&self, before: usize, limit: usize) -> Result<History, RpcError> {
        let limit = limit.clamp(1, 500);
        let (ask, known) = {
            let core = self.core();
            let first = core.state.first;
            // 0 是最后一页
            let before = match before {
                0 => first + core.state.items.len(),
                before => before,
            };
            // 手上有的那一段里的
            if before > first {
                let end = (before - first).min(core.state.items.len());
                let start = end.saturating_sub(limit);
                return Ok(History {
                    items: core.state.items[start..end].to_vec(),
                    first: first + start,
                });
            }
            let Some((_, head)) = core.pages.iter().find(|(number, _)| *number == before) else {
                return Ok(History {
                    items: Vec::new(),
                    first: before,
                });
            };
            let ask = RecordsAsk {
                at: Some(self.at(&core, Group::Session)),
                reference: None,
                sub: String::new(),
                mode: ReadMode::Before,
                r#gen: core.r#gen.clone(),
                tail: None,
                head: Some(head.clone()),
                limit,
            };
            (ask, core.r#gen.clone())
        };
        let records: Records = self.reader()?.call("records.read", &ask)?;
        let mut core = self.core();
        if core.r#gen != known || Some(records.r#gen.as_str()) != known.as_deref() {
            return Err(RpcError::stale("对话已经变了，请重新打开")
                .en("The conversation has changed. Open it again"));
        }
        if records.state != RecordsState::Ok {
            return Err(
                RpcError::other("读不到更早的对话").en("Earlier messages could not be read")
            );
        }
        let mut items: Vec<Item> = records.items.into_iter().map(|rec| rec.item).collect();
        items.iter_mut().for_each(super::images::shown);
        let first = match records.more_before {
            true => before.saturating_sub(items.len().max(1)),
            false => 0,
        };
        if records.more_before && !core.pages.iter().any(|(number, _)| *number == first) {
            core.pages.push((first, records.head));
        }
        Ok(History { items, first })
    }

    // ---------- 画面 ----------

    fn view(&self, plugin: &Running, ask: &ViewAsk) -> Result<View, RpcError> {
        #[cfg(test)]
        {
            let mut core = self.core();
            if core.deaf > 0 {
                core.deaf -= 1;
                return Err(RpcError::timeout());
            }
        }
        plugin.call("view", ask)
    }

    fn look(&self, session: &Session, plugin: &Arc<Running>) {
        let _looking = self.looking.lock().unwrap_or_else(|e| e.into_inner());
        let (start, mut last) = (Instant::now(), None);
        loop {
            let late = start.elapsed() >= UNSTEADY;
            match self.glance(session, plugin, last.as_ref(), late) {
                Some(doubt) => last = Some(doubt),
                None => return,
            }
            std::thread::sleep(GLANCE);
        }
    }

    /// 看一眼屏幕，变了就问插件认成什么，记下来。提问要换了、又信不过的（见 [`STEADY`]）不记，返回这一眼认成的，
    /// 隔一会儿带着它（`last`）再看；`late`：等得够久了，信不过也记。
    fn glance(
        &self,
        session: &Session,
        plugin: &Arc<Running>,
        last: Option<&Doubt>,
        late: bool,
    ) -> Option<Doubt> {
        let Seen {
            shot,
            drawn,
            at,
            heard,
        } = session.seen()?;
        let mut ask = {
            let mut core = self.core();
            if core.title != shot.title {
                // 标题变了：马上认一次会话（有的程序换对话时改标题）
                core.title = shot.title.clone();
                core.locate_now = true;
            }
            core.tracker.update(shot, plugin.colors);
            // 刚变过大小：画到一半的不问，免得一个提问认成两个
            if !drawn {
                return None;
            }
            // 判断不是从屏幕上来的（问程序的服务）：屏幕没变也隔一阵再问
            let expired = (core.view.as_ref()).is_some_and(|view| view.ttl_ms > 0)
                && core.view_at.is_none_or(|at| {
                    let ttl = core.view.as_ref().map_or(0, |view| view.ttl_ms);
                    at.elapsed() >= Duration::from_millis(ttl)
                });
            // 手上的就是对着这一屏的。上次没问出来、问来的作废了的不是
            let fresh = core.view.is_some() && core.view_rev == core.tracker.rev && !expired;
            if fresh || core.ask_again.is_some_and(|at| Instant::now() < at) {
                return None;
            }
            if !core.opened.get(&Group::Screen).copied().unwrap_or(false) {
                return None;
            }
            ViewAsk {
                at: self.at(&core, Group::Screen),
                screen: core.tracker.screen()?,
            }
        };
        let mut view: View = match self.view(plugin, &ask) {
            Ok(view) => view,
            Err(err) => {
                self.core().missed();
                self.failed(Group::Screen, plugin, &err);
                return None;
            }
        };
        let (mut own, mut peeked) = (true, Peeked::No);
        // 提问比屏幕高：把滚出去的那几行补上再问一次。选项收起来了的，补上那几行也不全
        let above = view.above.min(OVER_ROWS);
        if (1..=OVER_ROWS).contains(&view.above) && !view.folded {
            ask.screen.over = (session.above(view.above.into()).into_iter())
                .map(|row| Line {
                    text: row.text,
                    wraps: row.wraps,
                    faint: row.faint,
                    ..Line::default()
                })
                .collect();
            if !ask.screen.over.is_empty()
                && let Ok(whole) = plugin.call("view", &ask)
            {
                view = whole;
            }
            // 改过大小的，滚出去的几行重画乱了：用它刚出来时记下的
            let known = |ask: &mut ViewAsk| -> Option<View> {
                ask.screen.over = (self.core().full.as_ref()?.whole).over(&ask.screen.lines)?;
                ask.screen.kept = true;
                (plugin.call("view", &*ask).ok()).filter(readable)
            };
            if !readable(&view) {
                if let Some(whole) = known(&mut ask) {
                    view = whole;
                } else if !enough(&view) {
                    // 哪里都补不上：改高看一眼，这回补得上了
                    view.above = above;
                    peeked = self.whole_ask(session, plugin, &ask, &mut view);
                    if peeked == Peeked::New
                        && let Some(whole) = known(&mut ask)
                    {
                        view = whole;
                    }
                }
            }
        } else if (view.folded || scrolls(&view)) && !enough(&view) {
            // 补全的不是这一屏上的，不记
            own = false;
            peeked = self.whole_ask(session, plugin, &ask, &mut view);
        }
        let whole = own && readable(&view) && !partial(&view);
        let full = whole.then(|| Full::of(session, &ask.screen, &view));
        // 插件自己答的：它不认得这里拼的选项
        let mine = !self.by_plugin("act.answer");
        self.stray(&mut view, &ask.screen.lines);
        // 没读全的计划也说成要到终端操作的框：在它之前认
        if mine {
            glimpse::sort(&mut view, &ask.screen);
        }
        act::planned(&mut view);
        if mine {
            act::offer(&mut view);
        }
        let shown = glimpse::shown(session, &view, &ask.screen.lines);
        let hands = session.handled(OWN);
        let mut core = self.core();
        (core.misses, core.ask_again) = (0, None);
        if ask.at != self.at(&core, Group::Screen) {
            return None;
        }
        // 回来时屏幕又变了（在可以随便变的那几行之外）：这个判断已经作废，等下一轮拿新的一屏问
        if core.tracker.moved(ask.screen.rev, &view.noise) {
            return None;
        }
        core.half = peeked == Peeked::Later;
        let steady = late || heard.is_none_or(|heard| at.since(heard) >= rest(&view));
        if !steady && let Some(mark) = core.turned(&view) {
            // 上回看过以后又画过，还是它
            let again = |last: &Doubt| last.mark == mark && last.heard != heard && !vague(&view);
            if !last.is_some_and(again) {
                let mark = mark.to_string();
                return Some(Doubt { mark, heard });
            }
        }
        // 自己在操作时提问换了也不管，走到这里的不一定信得过
        let sure = steady || !core.driving;
        if sure && (full.is_some() || view.screen == ScreenKind::Input) {
            core.full = full;
        }
        if view.rebind {
            core.locate_now = true;
        }
        // 头一次停下来：程序写好记录才画界面，前面认的、读的可能是写了一半的，马上再来一遍。对话还没认出来的
        // （先问信任目录），换了界面也马上认
        let moved = core.view.as_ref().map(|view| view.screen) != Some(view.screen);
        if landed(&view) && (!core.up || moved && core.conversation.is_none()) {
            core.locate_now = true;
            core.records_at = None;
        }
        match view.screen {
            ScreenKind::Unknown => drop(core.unseen.get_or_insert_with(Instant::now)),
            _ => {
                core.recognized = true;
                core.unseen = None;
            }
        }
        // 人在终端里看着一个子任务：在不在工作、什么模式说的都是它
        let away = view.away();
        // 画面不变就不重新认：原来一直在干活、现在换成别的，也算到这一刻为止
        let busy = |view: &View| view.busy == Tri::Yes && !view.away();
        if busy(&view) || core.view.as_ref().is_some_and(busy) {
            core.busy_at = Some(Instant::now());
        }
        core.glimpse = shown;
        self.asking(&mut core, &view, hands);
        if let Some(mode) = &view.status.mode
            && view.screen == ScreenKind::Input
            && !away
        {
            let cols = match core.mode == *mode {
                true => core.mode_seen.0.min(ask.screen.cols),
                false => ask.screen.cols,
            };
            core.mode_seen = (cols, session.back_tabs());
            core.mode.clone_from(mode);
        }
        core.view = Some(view);
        core.view_at = Some(Instant::now());
        core.view_rev = ask.screen.rev;
        session.poses(core.posing());
        None
    }

    /// 屏幕上只画了一部分的提问：是看过的那个就借它的（`view`），不然把终端临时改高看一眼，看全了的记下来
    /// 再借。
    fn whole_ask(
        &self,
        session: &Session,
        plugin: &Arc<Running>,
        ask: &ViewAsk,
        view: &mut View,
    ) -> Peeked {
        // 屏幕不再变也再来看
        let again = |view: &mut View, wait: Duration| view.ttl_ms = wait.as_millis() as u64;
        {
            let mut core = self.core();
            let keys = session.keystrokes();
            let known = core.full.as_ref().filter(|full| {
                // 看过了，只能到终端操作的：人在里面按来按去也不用再看
                let shut = full.view.ask.kind == "dialog" && full.view.panel.is_none();
                (shut && full.view.ask.title == view.ask.title)
                    // 选项面板挪了指针还是它
                    || (full.keys == keys || view.panel.is_some())
                        && (full.whole).shows(&ask.screen.lines, &view.noise)
            });
            if let Some(full) = known {
                full.lend(view);
                return Peeked::No;
            }
            // 主屏上的程序多半不能为了看改高：它重画会弄乱往回翻的记录
            if !ask.screen.alt && !view.stretch {
                return Peeked::No;
            }
            // kuaid 自己在操作：操作完了再看
            if core.driving {
                again(view, PEEK_LATER);
                return Peeked::Later;
            }
            let text = (ask.screen.lines.iter()).map(|line| line.text.trim());
            let text = text.collect::<Vec<_>>().join("\n");
            if core.blind.0 != text {
                core.blind = (text, 0);
            }
            if core.blind.1 >= PEEKS {
                return Peeked::No;
            }
        }
        let rows = tall_enough(view.above, ask.screen.rows);
        match self.peek(session, plugin, &ask.at, rows, None) {
            Err(Unstretched::Never) => Peeked::No,
            Err(Unstretched::Busy) => {
                again(view, PEEK_LATER);
                Peeked::Later
            }
            Ok(None) => {
                self.core().blind.1 += 1;
                again(view, PEEK_AGAIN);
                Peeked::No
            }
            Ok(Some((screen, whole, _tall))) => {
                let full = Full::of(session, &screen, &whole);
                full.lend(view);
                self.core().full = Some(full);
                Peeked::New
            }
        }
    }

    /// 把终端临时改高到 `rows` 行，等程序把整个提问画出来（还不够高的再高一些）：那时的画面、判断，放掉就改回去的
    /// 那一段。程序没画全、插件认不出的是 `None`。`wanted`：有人要答，答的是哪个。
    fn peek<'a>(
        &self,
        session: &'a Session,
        plugin: &Arc<Running>,
        at: &At,
        rows: u16,
        wanted: Option<&str>,
    ) -> Result<Option<(Screen, View, Stretch<'a>)>, Unstretched> {
        let tall = session.stretch(rows, wanted.is_some())?;
        let until = Instant::now() + PEEK;
        // 认成的整个提问；画面又变过以前认成的是哪个；看过了还不够高的：要改到多高
        let (mut found, mut before, mut taller) = (None::<(Screen, View)>, String::new(), 0);
        let (mut last, mut judged) = (Vec::new(), false);
        let mut why = "程序没有重画";
        while Instant::now() < until && tall.holds() {
            std::thread::sleep(PEEK_POLL);
            // 程序还没照新的大小画
            let Some(quiet) = tall.quiet() else {
                continue;
            };
            let colors = plugin.colors;
            let shot = session.shot();
            let Some(screen) = shot.and_then(|shot| plain_screen(shot, colors)) else {
                return Ok(None);
            };
            // 连着两次一样才问
            let now = screen.rows;
            if last != screen.lines {
                if let Some((_, view)) = found.take() {
                    before = view.ask.mark;
                }
                (last, judged, taller) = (screen.lines, false, 0);
                why = "画面一直在变";
                continue;
            }
            if !judged {
                judged = true;
                let ask = ViewAsk {
                    at: at.clone(),
                    screen,
                };
                let Ok(view) = self.view(plugin, &ask) else {
                    return Ok(None);
                };
                why = "认不出整个提问";
                let whole = !partial(&view) && (!scrolls(&view) || enough(&view));
                taller = match view.above {
                    0 if whole => 0,
                    // 在框里面滚的，不知道还差几行
                    0 => now.saturating_mul(4).min(TALLEST),
                    above => tall_enough(above, now),
                };
                if whole && view.ask.state == Presence::Present {
                    found = Some((ask.screen, view));
                }
            }
            // 画到一半也会停一下：见 [`STEADY`]
            let sure = |view: &View| {
                let mark = view.ask.mark.as_str();
                quiet >= rest(view) || wanted == Some(mark) || mark == before && !vague(view)
            };
            if let Some((screen, view)) = found.take_if(|(_, view)| sure(view))
                && tall.holds()
            {
                return Ok(Some((screen, view, tall)));
            }
            if taller > now && quiet >= SHORT {
                tall.grow(taller);
            }
        }
        let why = if tall.holds() {
            why
        } else {
            "终端大小又变了"
        };
        crate::daemon::log(&format!(
            "{}: question exceeds screen height and is only partially visible: {why}",
            self.term
        ));
        Ok(None)
    }

    /// 屏幕上的提问 → 上层的一件要回答的事。`hands`：人刚在终端里敲过键。
    fn asking(&self, core: &mut Core, view: &View, hands: bool) {
        // kuaid 自己在换选项：它开的面板、挪的指针不是给人看的
        if core.driving || core.half {
            return;
        }
        let ask = &view.ask;
        match ask.state {
            Presence::Present if !ask.mark.is_empty() => {
                if core.ask_mark == ask.mark {
                    core.repaint();
                    return core.reask(view);
                }
                if core.reworded(view) {
                    return;
                }
                core.pending = None;
                let mut events = Vec::new();
                if !core.ask_id.is_empty() {
                    events.push(Event::Answered {
                        id: core.ask_id.clone(),
                    });
                }
                // 自己打开的换了样子、换成了下一层，还是自己打开的
                let before = (core.own.take()).filter(|own| own.ask == core.ask_id);
                core.asks += 1;
                core.ask_id = format!("q{}", core.asks);
                core.hushed = (core.guarded).then(|| (core.ask_id.clone(), Instant::now()));
                core.ask_mark = ask.mark.clone();
                let menu = matches!(ask.kind.as_str(), "menu" | "dialog");
                let spoke = core.spoke.is_some_and(|at| at.elapsed() < OWN);
                // 盖着的一屏底下有框在等（[`View::leave`]）：那个框是程序弹的
                let fresh = (ask.opened || hands || spoke).then(|| Own {
                    ask: String::new(),
                    at: now_ms(),
                    sure: ask.opened,
                });
                // 第一句话还在等、又没有键能关掉的：是程序拦着（没登录），人按过键也不算人打开的
                let barred = ask.choices.is_empty()
                    && (core.held.as_ref()).is_some_and(|held| matches!(held.at, HeldAt::Waiting));
                core.own = (fresh.or(before))
                    .filter(|_| menu && !barred && view.leave.is_empty())
                    .map(|own| Own {
                        ask: core.ask_id.clone(),
                        ..own
                    });
                // 拿着 `core` 说：会话列表里先有这件事、后有时刻的话，时刻不再推
                if !self.opened_by_hand(core, &core.ask_id)
                    && let Some(session) = self.session.upgrade()
                {
                    session.asks();
                }
                let mut ask = card(&core.ask_id, view, &core.state.items);
                ask.screen = core.glimpse.clone().filter(|_| vague(view));
                events.push(Event::Ask(Box::new(ask)));
                core.emit(events);
            }
            Presence::Unknown if core.blank() => core.repaint(),
            // 看不清：留着
            Presence::Unknown | Presence::Present => {}
            Presence::None | Presence::Unsupported => core.dismiss(),
        }
    }

    // ---------- 合成 ----------

    /// 三个来源合成会话现在的样子，变了就推。
    fn sync(&self) {
        let (band, panes, usage) = {
            let drawn = self.drawn.locked();
            (drawn.band(), drawn.panes(), drawn.usage().cloned())
        };
        let version = (self.core().version.as_deref()).and_then(Version::parse);
        let (doing, swap) =
            (self.plugins).standby(self.program.id, Group::Screen, version.as_ref());
        let mut core = self.core();
        core.relist();
        // 拿着的第一句话交出去了、记录里有了用户的话：不用再垫着。画面还没转起来的那一下照算在干活
        let last = last_said(&core.state.items);
        let over = match core.held.as_ref().map(|held| &held.at) {
            Some(HeldAt::Sent) => !last.is_empty(),
            Some(HeldAt::Stuck { said, .. }) => said != last,
            Some(HeldAt::Waiting) | None => false,
        };
        if over {
            core.held = None;
            if core.open_turn {
                core.busy_at = Some(Instant::now());
            }
        }
        // 启动时画面空着的那一阵不算
        let patience = match core.recognized {
            true => UNSEEN,
            false if self.wrapped.is_some() => UNSEEN_INSIDE,
            false => UNSEEN_START,
        };
        // 指定的那个做不了、又有别的能做：同样操作不了
        let unseen =
            (!doing && swap) || core.unseen.is_some_and(|since| since.elapsed() >= patience);
        if unseen && (core.view.as_ref()).is_some_and(|view| view.screen == ScreenKind::Unknown) {
            core.unseen_card();
        }
        let mut view = core.view.clone();
        // 屏幕上是子任务的：主对话在不在工作看不出，照记录
        let away = view.as_ref().is_some_and(View::away);
        if let Some(view) = view.as_mut().filter(|_| away) {
            (view.busy, view.progress) = (Tri::Unknown, None);
        }
        let hook = core.hook;
        let hooked = |want: HookState| hook.is_some_and(|(state, _)| state == want);
        // 没人认画面的：等确认照钩子报的。程序自己登记的改得慢，画面上已经是输入框的不算
        let typing = (view.as_ref()).is_some_and(|view| view.screen == ScreenKind::Input);
        // 人自己打开的面板不算在等人
        let own = !core.ask_id.is_empty() && self.opened_by_hand(&core, &core.ask_id);
        // 旁问开着时它也登记成在等人
        let aside = core.asides.typed() || (view.as_ref()).is_some_and(|view| view.aside.is_some());
        let asking = !own
            && (!core.ask_id.is_empty()
                || (core.registered == "waiting" && !typing && !aside)
                || (view.is_none() && hooked(HookState::Asking)));
        // 钩子报了开始：画面上还没转起来的那一下、画面看不清时就算在干活；画面明说没在干的照画面
        // （打断、答了「不」，钩子要过一阵才改回来）
        let started = hook.is_some_and(|(state, at)| {
            state == HookState::Working
                && (view.as_ref().is_none_or(|view| view.busy != Tri::No) || at.elapsed() < QUIET)
        });
        // 盖着只给人看的一屏、看不出在不在干活：照记录里这一轮写完没有
        let hidden = away
            || (view.as_ref())
                .is_some_and(|view| view.busy == Tri::Unknown && !view.leave.is_empty());
        // 旁问也会报开始、转圈：主对话没有开着的一轮就不是它在干活
        let own = !core.asides.typed() || core.open_turn;
        let started = started && own;
        let spins = view.as_ref().is_some_and(|view| view.busy == Tri::Yes);
        let busy_now = spins && own
            || ((core.half || hidden) && core.open_turn)
            || (view.is_none() && core.registered == "busy")
            || started;
        // 画面上刚不转圈的那一下不算停（两次工具调用之间有空档）；记录里这一轮已经写完整了的不用等，
        // 钩子报了做完、等确认的也不用等。程序还没起来的不算：第一句话写在启动命令里的，那时才交出去
        let stopped = hooked(HookState::Done) || hooked(HookState::Asking);
        let recently = core.up && !stopped && core.busy_at.is_some_and(|at| at.elapsed() < QUIET);
        // 第一句话刚交出去：记录里还没有这一轮，画面也还没转起来
        let handed = core.handed.map(|at| at.elapsed());
        let unfinished =
            core.open_turn || core.r#gen.is_none() || handed.is_some_and(|gone| gone < QUIET);
        let working = busy_now || (recently && !asking && unfinished);
        let status = if asking {
            Status::Waiting
        } else if working {
            Status::Running
        } else if !core.up
            || (view.as_ref()).is_some_and(|view| view.screen == ScreenKind::Starting)
        {
            // 后一种：界面出来了、程序还没准备好（写着正在启动）
            Status::Starting
        } else {
            Status::Idle
        };
        core.stage = status;
        // 写在启动命令里的第一句话：程序起来、问的答完以后才轮到它
        if matches!(status, Status::Starting | Status::Waiting)
            && (core.held.as_ref()).is_some_and(|held| matches!(held.at, HeldAt::Sent))
        {
            core.handed = Some(Instant::now());
        }
        // 第一句话还没交：程序停在输入框上也还是在启动，不是做完了一轮（各端会当成有新回复来提醒）。
        // 交了、记录里还没有的算在干活
        let status = match (status, core.held.as_ref().map(|held| &held.at)) {
            (Status::Idle, Some(HeldAt::Waiting)) => Status::Starting,
            (Status::Idle, Some(HeldAt::Sent)) if handed.is_some_and(|gone| gone < HANDED) => {
                Status::Running
            }
            (Status::Idle | Status::Starting, Some(HeldAt::Stuck { .. })) => Status::Unsent,
            _ => status,
        };
        // 交了很久、程序也闲着，记录里还是没有：斜杠命令这些不进记录，不再排着
        if status == Status::Idle {
            core.held = None;
        }
        if matches!(status, Status::Running | Status::Waiting) {
            core.active_at = Some(Instant::now());
        }
        if status == Status::Running {
            core.worked = true;
            // 转圈的那一行写着干了多久的照它：和终端里看到的一样。压缩对话的只写压缩了多久，不算
            let written = (view.as_ref())
                .and_then(|view| view.progress.as_ref())
                .filter(|progress| progress.why != "compact")
                .and_then(|progress| progress.secs);
            let seen = core.view_at.map_or(0, |at| at.elapsed().as_millis() as u64);
            let since = core.working_since;
            let last = core.state.items.last().map(|item| item.turn);
            let turn = last.filter(|_| core.open_turn);
            let another = another(core.working_turn, turn);
            core.working_turn = turn.or(core.working_turn);
            core.working_since = Some(match written {
                Some(secs) => began(since, secs, now_ms().saturating_sub(seen)),
                None => since.filter(|_| !another).unwrap_or_else(now_ms),
            });
        } else if status != Status::Waiting {
            (core.working_since, core.working_turn) = (None, None);
        }
        let compacting = (view.as_ref())
            .and_then(|view| view.progress.as_ref())
            .is_some_and(|progress| progress.why == "compact");
        // 会话照它记最近一次干活的时候。闲着时自己压缩对话的不算，干到一半压缩的接着算。拿着 `core` 告诉它：
        // 几处同时合成时，先后不会颠倒
        let busy = status == Status::Running && (core.told || !compacting);
        let missed = std::mem::take(&mut core.missed);
        if let Some(session) = self.session.upgrade() {
            if busy != core.told || (missed && !busy) {
                session.turn(busy);
            } else if status == Status::Idle && core.r#gen.is_some() && !core.open_turn {
                session.rested(self.asked(&core));
            }
        }
        if busy || core.told {
            core.busy_until = now_ms();
        }
        core.told = busy;
        let shown = view.as_ref().map(|view| &view.status);
        // 在对话里换过模型：记录里写的模型变了（新的一轮答过了）以后照记录
        {
            let Core {
                info,
                state,
                picked_model,
                picked_effort,
                picked_mode,
                ..
            } = &mut *core;
            let models = |now: &str, want: &str| {
                listed_model(&state.caps, now) == listed_model(&state.caps, want)
            };
            let same = |now: &str, want: &str| now == want;
            picked_model.take_if(|picked| !picked.holds(&info.model, info.turn, models));
            picked_effort.take_if(|picked| !picked.holds(&info.effort, info.turn, same));
            picked_mode.take_if(|picked| !picked.holds(&info.mode, info.turn, same));
        }
        let value = |picked: &Option<Picked>| picked.as_ref().map(|picked| picked.value.clone());
        let (picked_model, picked_mode) = (value(&core.picked_model), value(&core.picked_mode));
        let on_screen = shown.and_then(|status| status.effort.clone());
        if let Some(tier) = shown.and_then(|status| status.tier.as_deref()) {
            core.tier = tier_id(&core.state.caps, tier);
        }
        if core.picked_effort.is_none() || (on_screen.is_some() && on_screen != core.stale_effort) {
            core.stale_effort = None;
        }
        let on_screen = on_screen.filter(|_| core.stale_effort.is_none());
        let picked_effort = value(&core.picked_effort);
        let mut queued: Vec<_> = (core.held.iter())
            .map(|held| super::images::held(&held.text))
            .collect();
        {
            let busy = matches!(status, Status::Running | Status::Waiting);
            let Core {
                queue, state, info, ..
            } = &mut *core;
            let (items, listed) = (&state.items, info.queued.as_deref());
            queued.extend(queue.now(busy, items, listed, self.started, Instant::now()));
        }
        // 附在后面给 AI 的说明不显示，和发完以后的一样
        for one in &mut queued {
            one.text.truncate(fr_core::mail::unhinted(&one.text).len());
        }
        let push = status == Status::Running
            && queued.iter().any(|one| !one.is_first())
            && self.can_push(&core, view.as_ref());
        let rests = self.rests();
        // 状态行上没写权限模式：被别的盖着、窗口比上次看到时窄的，没人按过换它的键，就还是上次看到的。说不准的空着，
        // 不拿启动时选的顶上
        let covered = (view.as_ref()).is_none_or(|view| view.screen != ScreenKind::Input);
        let same = self.session.upgrade().is_some_and(|session| {
            (covered || session.cols() < core.mode_seen.0)
                && session.back_tabs() == core.mode_seen.1
        });
        let mode = match core.mode.is_empty() {
            true => picked_mode,
            false => same.then(|| core.mode.clone()),
        };
        let info = Info {
            agent: self.program,
            status,
            error: match core.held.as_ref().map(|held| &held.at) {
                Some(HeldAt::Stuck { why, .. }) if status == Status::Unsent => why.clone(),
                _ if core.down.is_empty() => core.trouble.clone(),
                _ => core.down.clone(),
            },
            title: core.info.title.clone().unwrap_or_default(),
            cwd: (core.info.cwd.clone()).unwrap_or_else(|| core.state.info.cwd.clone()),
            model: listed_model(
                &core.state.caps,
                // 记录里还没有的（没答过话）照状态行上写的
                &(picked_model.or_else(|| core.info.model.clone()))
                    .or_else(|| shown.and_then(|status| status.model.clone()))
                    .unwrap_or_default(),
            ),
            effort: on_screen
                .or(picked_effort)
                .or_else(|| core.info.effort.clone())
                .unwrap_or_default(),
            // 状态行上写的是现在的；看不到状态行时用记录里的
            mode: (shown.and_then(|status| status.mode.clone()))
                .or(mode)
                .or_else(|| core.info.mode.clone())
                .unwrap_or_default(),
            tier: core.tier.clone(),
            session: core.conversation.clone().unwrap_or_default(),
            version: core.version.clone().unwrap_or_default(),
            context: crate::mods::context(
                core.info.context.map(|context| Context {
                    used: context.used,
                    max: context.max,
                }),
                usage.as_ref(),
            ),
            turn: core.working_since,
            doing: (view.as_ref())
                .filter(|_| status == Status::Running)
                .and_then(|view| view.progress.as_ref())
                .map_or(String::new(), |progress| {
                    plain(&progress.what, TITLE, false)
                }),
            work: core.work.clone(),
            limits: crate::quota::limits(&self.login),
            queued,
            subs: (core.info.subs.iter().flatten())
                .filter(|sub| sub.last >= self.started && !rests)
                .map(|sub| sub.talk.clone())
                .collect(),
            push,
            compacting: match compacting {
                true => core.state.info.compacting.or(Some(now_ms())),
                false => None,
            },
            by: (core.by.iter())
                .filter(|(_, label)| !label.is_empty())
                .map(|(group, label)| {
                    // `名字@版本#第几个进程`
                    let label = label.split('#').next().unwrap_or_default();
                    let (plugin, version) = label.split_once('@').unwrap_or((label, ""));
                    fr_core::agent::By {
                        group: group.id().to_string(),
                        plugin: plugin.to_string(),
                        version: version.to_string(),
                        builtin: self.plugins.is_builtin(plugin),
                    }
                })
                .collect(),
            unseen,
            swap,
            band,
            panes,
            parts: usage.is_some(),
            rest: core.rest.clone(),
            awaits: core.awaits.clone(),
            asides: self.asides(&core),
            ..Info::default()
        };
        if info != core.state.info {
            core.emit(vec![Event::Info(Box::new(info))]);
        }
    }

    // ---------- 上层 ----------

    /// `chat.watch`：先推整份，之后推改动。
    pub fn watch(&self, conn: u64, request: u64, out: &Outbox) {
        let mut core = self.core();
        let snapshot = core.state.snapshot();
        out.push(
            &events_chunk(request, &[Event::Snapshot(Box::new(snapshot))]),
            &[],
        );
        core.watchers.push(Watcher {
            conn,
            request,
            out: out.clone(),
        });
    }

    /// 「新建对话」启动时选的：记录里还没有（有的程序说了第一句话才建记录）时照它显示。
    pub fn launched(&self, picks: Picks) {
        let filled = |text: String| Some(text).filter(|text| !text.is_empty());
        {
            let mut core = self.core();
            core.picked_model = filled(picks.model).map(Picked::at_launch);
            core.picked_effort = filled(picks.effort).map(Picked::at_launch);
            core.picked_mode = filled(picks.mode).map(Picked::at_launch);
            core.picked_at_launch = true;
        }
        self.sync();
    }

    /// kuaid 替人拿着「新建对话」写的第一句话：对话页当成排着的话显示。
    pub fn hold(&self, text: String) {
        let at = HeldAt::Waiting;
        self.core().held = Some(Held { text, at });
        self.sync();
    }

    /// 拿着的那句话交给程序了：等记录里出现再去掉。
    pub fn held_sent(&self) {
        {
            let mut core = self.core();
            let Some(held) = core.held.as_mut() else {
                return;
            };
            held.at = HeldAt::Sent;
            core.handed = Some(Instant::now());
            core.busy_at = core.handed;
        }
        self.sync();
    }

    /// 拿着的那句话没交成（`why`）：留着，等人看。
    pub fn held_stuck(&self, why: String) {
        {
            let mut core = self.core();
            let said = last_said(&core.state.items).to_string();
            let Some(held) = core.held.as_mut() else {
                return;
            };
            held.at = HeldAt::Stuck { why, said };
        }
        self.sync();
    }

    /// 那句话还没交成，人也没有接着说别的。
    pub fn stuck(&self) -> bool {
        (self.core().held.as_ref()).is_some_and(|held| matches!(held.at, HeldAt::Stuck { .. }))
    }

    /// 还没问过这家程序能选什么：返回 true 的那一次去问。
    pub fn wants_caps(&self) -> bool {
        !self.caps_asked.swap(true, Ordering::SeqCst)
    }

    /// 终端里跑的是测试用的假程序。
    #[cfg(debug_assertions)]
    pub fn fake(&self) -> bool {
        self.argv.iter().any(|arg| arg == "fake-claude")
    }

    /// 问这家程序能选什么时带的（见 [`super::probe_ctx`]）：照起它的命令、它自己用着的目录，换了账号、配置的
    /// 问到的才对。运行环境里的命令在这台主机上跑不了，照程序自己的名字问。
    pub fn probed(&self) -> Ctx {
        let known = (self.session.upgrade()).filter(|_| self.wrapped.is_none());
        let Some(session) = known else {
            return super::probe_ctx(self.program, "");
        };
        let Ctx { env, .. } = self.ctx(&session, &self.core(), Group::Session);
        Ctx {
            env,
            ..super::probe_ctx(self.program, &self.command)
        }
    }

    /// 能选的模型、思考深度、权限模式、速度档。速度档在对话里换不了的不列。
    pub fn set_caps(&self, mut caps: fr_core::agent::Caps) {
        {
            let mut core = self.core();
            if !self.turns_tier(&core) {
                caps.tier.clear();
                for model in &mut caps.models {
                    model.tiers.clear();
                }
            }
            caps.loose = core.loose;
            core.emit(vec![Event::Caps(Box::new(caps))]);
        }
        // 记录里写的模型照新来的清单再对一遍
        self.sync();
    }

    /// 对话里最后一句用户的话的编号；还没有是空的。
    pub fn last_said(&self) -> String {
        last_said(&self.core().state.items).to_string()
    }

    /// 定时任务有自动回答的：新来的提问先不给会话列表看，等它说答不了（[`Self::show`]）。
    pub fn guard(&self, on: bool) {
        let mut core = self.core();
        core.guarded = on;
        if !on {
            core.hushed = None;
        }
    }

    /// 别的会话发来的 `id` 那条（[`fr_core::mail::read`]）答完没有。
    pub fn answered(&self, id: &str) -> Answered {
        let (found, ended) = answer_in(&self.core().state.items, id);
        match found {
            // 后台还有命令、子任务：等它接着说完。太久的不等：开着的开发服务器一直在跑
            Answered::Done(_) => {
                let ago = fr_core::store::now_ms().saturating_sub(ended);
                match ago < BEHIND.as_millis() as u64 && self.behind() {
                    true => Answered::Working,
                    false => found,
                }
            }
            // 有的程序不写一轮在哪结束：停下来了就算
            Answered::Working => {
                let last = self.said().pop();
                let ours = last.and_then(|said| fr_core::mail::read(&said));
                match self
                    .turned()
                    .filter(|_| ours.is_some_and(|mail| mail.id == id))
                {
                    Some(turned) if turned.error.is_none() => Answered::Done(Ok(turned.reply)),
                    Some(_) => Answered::Done(Err(tr("对方出错，没有回复").to_string())),
                    None => found,
                }
            }
            Answered::Missing => found,
        }
    }

    /// 「用户的话」，旧的在前。
    pub fn said(&self) -> Vec<String> {
        (self.core().state.items.iter())
            .filter_map(|item| match &item.body {
                Body::User { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    /// 发给别的会话、在等回复的，由 `crate::mail` 定。
    pub fn awaits(&self, awaits: Vec<fr_core::mail::Await>) {
        {
            let mut core = self.core();
            if core.awaits == awaits {
                return;
            }
            core.awaits = awaits;
        }
        self.sync();
    }

    /// 重置后替不替人继续，由 `crate::go_on` 定；不在上限上了是 None。
    pub fn rest(&self, rest: Option<fr_core::agent::Rest>) {
        {
            let mut core = self.core();
            if core.rest == rest {
                return;
            }
            core.rest = rest;
        }
        self.sync();
    }

    /// 这个提问要人来答。
    pub fn show(&self, ask: &str) {
        self.core().hushed.take_if(|(id, _)| id == ask);
    }

    /// 程序在等人回答的事。一直认不出界面时给的那张卡片不算：说不准它在不在等人。
    pub fn pending(&self) -> Option<Pending> {
        let core = self.core();
        let ask = core
            .state
            .asks
            .iter()
            .find(|ask| !ask.later && !ask.unsure());
        let ask = ask?.clone();
        let items = &core.state.items;
        let ctx = fr_core::agent_view::Ctx {
            items,
            cwd: &core.state.info.cwd,
            asked: &ask.item,
        };
        let what = match &ask.kind {
            AskKind::Question { .. } => Wanted::Question,
            _ => ctx.wanted(&ask).map_or(Wanted::Unclear, wanted),
        };
        // 照屏幕拼的，和原文可能有出入；问的不是做不做那一条（项目外的目录让不让去）
        let guess = ask.item.is_empty()
            && ask.id == core.ask_id
            && core.view.as_ref().is_some_and(|view| view.ask.guess);
        let what = match guess || fr_core::agent_view::aside(&ask).is_some() {
            true => Wanted::Unclear,
            false => what,
        };
        let title = (ctx.ask_doing(&ask)).unwrap_or_else(|| ctx.ask_title(&ask));
        Some(Pending { ask, what, title })
    }

    /// 是不是停在用量上限上（接着说过话的不算）；还没读到记录的是 None。
    pub fn limited(&self) -> Option<Option<Limited>> {
        Self::capped(&self.core())
    }

    fn capped(core: &Core) -> Option<Option<Limited>> {
        use fr_core::agent::Fail;
        if core.bound != LocateState::Bound || core.r#gen.is_none() {
            return None;
        }
        let last = (core.state.items.iter().rev())
            .find(|item| !matches!(item.body, Body::Turn { .. } | Body::Notice { .. }));
        Some(last.and_then(|item| match &item.body {
            Body::Error {
                fail: Fail::Limit,
                limit,
                resets,
                ..
            } if core.stage != Status::Running => Some(Limited {
                item: item.id.clone(),
                which: limit.clone(),
                resets: *resets,
                at: item.end.unwrap_or(item.at) / 1000,
            }),
            _ => None,
        }))
    }

    /// 最后问的那一句答完了：它最后说的、出的错。还没问过、还在干、在等人回答、被打断的是 None。
    pub fn turned(&self) -> Option<Turned> {
        let core = self.core();
        let resting = core.bound == LocateState::Bound
            && core.r#gen.is_some()
            && core.stage == Status::Idle
            && (core.state.asks.iter()).all(|ask| ask.later || ask.unsure())
            && !core.open_turn;
        if !resting {
            return None;
        }
        let items = &core.state.items;
        let asked = (items.iter()).rposition(|item| matches!(item.body, Body::User { .. }))?;
        let mut turned = None;
        for item in &items[asked + 1..] {
            match &item.body {
                Body::Assistant { text } if !text.trim().is_empty() => {
                    turned = Some(Turned {
                        reply: text.clone(),
                        error: None,
                    });
                }
                Body::Error { .. } => {
                    turned.get_or_insert_default().error = Some(item.body.clone());
                }
                Body::Turn { outcome, .. } => match outcome {
                    fr_core::agent::TurnEnd::Stopped => return None,
                    fr_core::agent::TurnEnd::Failed => {
                        let turned = turned.get_or_insert_default();
                        turned.error.get_or_insert_with(|| Body::error(""));
                    }
                    _ => drop(turned.get_or_insert_default()),
                },
                _ => {}
            }
        }
        turned
    }

    pub fn unwatch(&self, conn: u64, request: Option<u64>) {
        let mut core = self.core();
        let other = |watcher: &Watcher| {
            !(watcher.conn == conn && request.is_none_or(|id| id == watcher.request))
        };
        core.watchers.retain(other);
        core.sides.retain(other);
    }

    /// 会话列表里带的一点。分不清是哪个对话的没有（只能看终端）。还认不出是哪个对话、界面已经认得的
    /// 有：对话还没有内容，能发第一句（有的程序说了第一句话才建记录）。
    pub fn brief(&self) -> Option<Brief> {
        let core = self.core();
        if !core.shown() {
            return None;
        }
        let mut brief = core.state.info.brief();
        brief.home = Some(self.login.home.clone());
        brief.blank = !core.worked && !self.asked(&core);
        brief.jobs = self.jobs_on(&core);
        // 查到了什么时候重置的照查到的
        let known = core.rest.as_ref().and_then(|rest| rest.at);
        brief.capped = (Self::capped(&core).flatten()).map(|hit| known.unwrap_or(hit.until()));
        let hushed = (core.hushed.as_ref())
            .filter(|(_, since)| since.elapsed() < HUSH)
            .map(|(id, _)| id.as_str());
        match core.state.asks.first() {
            Some(ask) if Some(ask.id.as_str()) == hushed => brief.status = Status::Running,
            Some(ask) if self.opened_by_hand(&core, &ask.id) => {}
            // 上次运行时问的，接着以前的对话开的：不提醒
            Some(ask) if ask.later && !core.asked_since(self.started) => {}
            ask => {
                // 没停下来等的，也要人来看
                if ask.is_some_and(|ask| ask.later)
                    && matches!(brief.status, Status::Running | Status::Idle)
                {
                    brief.status = Status::Waiting;
                }
                brief.ask = ask.map(|ask| fr_core::agent::AskBrief::of(ask, &core.state.items));
            }
        }
        Some(brief)
    }

    /// 提问 `ask` 是人自己打开的菜单。刚交过一句话的不算：是程序接着问的（用量上限、退出规划模式）。
    fn opened_by_hand(&self, core: &Core, ask: &str) -> bool {
        let Some(Own { at, sure, .. }) = core.own.as_ref().filter(|own| own.ask == ask) else {
            return false;
        };
        // 记录里写的时刻和敲键的差一点
        let near = OWN.as_millis() as u64 + 1000;
        let said = self.session.upgrade().map_or(0, |session| session.said());
        *sure || said + near < *at || said > *at
    }

    /// 在这个终端里问过它：记录的最后一条比终端还早的是接着以前的对话开的，没问过。没写时间的当问过。
    fn asked(&self, core: &Core) -> bool {
        (core.state.items.last())
            .is_some_and(|item| item.at == 0 || item.end.unwrap_or(item.at) >= self.opened)
    }

    /// 认出了是哪个对话，记录也读过一遍，状态也定下来了：整份推出去不是空的。
    pub fn settled(&self) -> bool {
        let core = self.core();
        core.bound == LocateState::Bound && core.r#gen.is_some() && core.stage != Status::Starting
    }

    /// 程序现在的状态，不管第一句话交了没有（[`Core::stage`]）；列表里还没有的（见 [`Self::brief`]）没有。
    pub fn stage(&self) -> Option<Status> {
        let core = self.core();
        core.shown().then_some(core.stage)
    }

    /// 答完了也还没完：派出去的子任务、放到后台的命令还在跑，或者有一步一直没有结果（OpenCode 转到后台的
    /// 命令）。照记录看，这个程序启动以前的不算。停着等人答的那一步不算。
    pub fn behind(&self) -> bool {
        let core = self.core();
        let since = |at: u64| at >= self.started;
        let waiting = core.stage == Status::Waiting;
        core.bound == LocateState::Bound
            && ((core.info.subs.iter().flatten()).any(|sub| since(sub.last)) && !self.rests()
                || (core.info.background.iter().flatten()).any(|job| since(job.at))
                || !waiting
                    && (core.state.items.iter())
                        .any(|item| item.status == ItemStatus::Running && since(item.at)))
    }

    /// 状态行上写着的权限模式；被提问、菜单盖着看不到的，照上一次看到的。都没看到过是 None。
    pub fn mode(&self) -> Option<String> {
        let mode = self.core().mode.clone();
        (!mode.is_empty()).then_some(mode)
    }

    /// 程序起来了：停在输入框上、在干活。启动时问的（信任目录、登录）答完才算。
    pub fn begun(&self) -> bool {
        matches!(self.stage(), Some(Status::Idle | Status::Running))
    }

    /// 没起来就退出了：订阅不结束，交出来。
    pub fn leave(&self) -> Vec<(u64, u64, Outbox)> {
        (self.core().watchers.drain(..))
            .map(|watcher| (watcher.conn, watcher.request, watcher.out))
            .collect()
    }

    /// 这个对话的引用（接续时指回它）。还没认出是哪个对话的没有。
    pub fn reference(&self) -> Option<fr_plugin::proto::Ref> {
        use fr_plugin::proto::Ref;
        let session = self.session.upgrade()?;
        let core = self.core();
        if core.bound != LocateState::Bound {
            return None;
        }
        Some(Ref {
            program: self.program.id.to_string(),
            conversation: core.conversation.clone()?,
            origin: fr_plugin::proto::Origin {
                cwd: session.cwd.clone(),
                ..Default::default()
            },
            records: core.records.clone(),
        })
    }

    /// 能接着聊的：哪个程序（命令名）的哪个会话。认准了（只有这个终端在用这份记录）、记录里已经有
    /// 内容的才有（刚打开、还没说过话的接不上）。
    pub fn resumable(&self) -> Option<(&'static str, String)> {
        let core = self.core();
        let ready = core.bound == LocateState::Bound && core.sure && !core.revs.is_empty();
        let conversation = core.conversation.clone().filter(|_| ready)?;
        Some((self.program.bin(), conversation))
    }

    /// 「画面和操作」组还有没有别的插件能做。
    pub fn can_swap(&self) -> bool {
        self.core().state.info.swap
    }

    /// 排查用：现在认成了什么（`kuai session talk`）。
    pub fn inspect(&self) -> serde_json::Value {
        let core = self.core();
        let view = core.view.as_ref();
        json!({
            "term": self.term,
            "program": self.program.id,
            "pid": self.pid,
            "run": self.run,
            "bind": core.bind,
            "bound": core.bound,
            "conversation": core.conversation,
            "sure": core.sure,
            "version": core.version,
            "registered": core.registered,
            "jobs": self.jobs_on(&core),
            "trouble": core.trouble,
            "down": core.down,
            "gen": core.r#gen,
            "items": core.state.items.len(),
            "more_before": core.state.first > 0,
            "open_turn": core.open_turn,
            "worked": core.worked,
            "told": core.told,
            "held": core.held.as_ref().map(|held| match &held.at {
                HeldAt::Waiting => "waiting",
                HeldAt::Sent => "sent",
                HeldAt::Stuck { .. } => "stuck",
            }),
            "watched": core.watched,
            "hook": core.hook.map(|(state, _)| state),
            "reports": self.session.upgrade().and_then(|session| session.reports()),
            "by": core.state.info.by,
            "status": core.state.info.status,
            "asks": core.state.asks.len(),
            "watchers": core.watchers.len(),
            "screen": {
                "rev": core.tracker.rev,
                "kind": view.map(|view| view.screen),
                "busy": view.map(|view| view.busy),
                "draft": view.map(|view| view.draft.state),
                "ask": view.map(|view| view.ask.state),
                "noise": view.map(|view| view.noise.clone()),
                "hint": view.map(|view| view.hint.clone()),
            },
        })
    }

    /// 录样本用：现在的一屏，和插件对着这一屏答的（手上那份补全过、加过选项，核对样本时对不上）。
    pub fn sample(&self) -> Option<(Screen, Option<View>)> {
        let ask = {
            let core = self.core();
            ViewAsk {
                at: self.at(&core, Group::Screen),
                screen: core.tracker.screen()?,
            }
        };
        let plugin = self.plugin(Group::Screen, true).ok();
        let view = plugin.and_then(|plugin| self.view(&plugin, &ask).ok());
        Some((ask.screen, view))
    }

    /// 测试用：接下来 `times` 次问画面都当没等到。
    #[cfg(test)]
    pub(super) fn deafen(&self, times: u32) {
        self.core().deaf = times;
    }

    /// 接下来第 `after` 次（从 0 数）正要写键的时候做 `what`：装作看清了到写下去的那一会儿里屏幕换了。
    #[cfg(test)]
    pub(super) fn disturb_after(&self, after: usize, what: impl FnOnce() + Send + 'static) {
        *self.disturbing.lock().unwrap() = Some((after, Box::new(what)));
    }

    /// 还没做的那件事不做了；做过了的是假。
    #[cfg(test)]
    pub(super) fn undisturbed(&self) -> bool {
        self.disturbing.lock().unwrap().take().is_some()
    }

    #[cfg(test)]
    fn disturb(&self) {
        let due = {
            let mut disturbing = self.disturbing.lock().unwrap();
            match &mut *disturbing {
                Some((0, _)) => disturbing.take(),
                Some((after, _)) => {
                    *after -= 1;
                    None
                }
                None => None,
            }
        };
        if let Some((_, what)) = due {
            what();
        }
    }

    /// 测试用：没问出来画面的不用再歇了，返回本来还要歇多久。
    #[cfg(test)]
    pub(super) fn rested(&self) -> Option<Duration> {
        let again = self.core().ask_again.take();
        again.map(|at| at.saturating_duration_since(Instant::now()))
    }

    /// 测试用：认不出界面已经很久了（不等 [`UNSEEN_START`]）。
    #[cfg(test)]
    pub fn age_unseen(&self) {
        let mut core = self.core();
        core.unseen = core.unseen.and_then(|at| at.checked_sub(UNSEEN_START));
        core.patience = Instant::now();
    }

    /// 测试用：不等各种间隔，下一步就认会话、读记录；画面上刚才的「在干活」不算数。
    #[cfg(test)]
    pub(super) fn rush(&self) {
        let mut core = self.core();
        core.locate_at = None;
        core.records_at = None;
        core.busy_at = None;
    }

    #[cfg(test)]
    pub(super) fn state(&self) -> State {
        self.core().state.clone()
    }

    /// 这次运行结束了：告诉插件，订阅的收到最后的状态、流结束。
    pub(super) fn finish(&self) {
        if let Some(session) = self.session() {
            session.poses(None);
        }
        let mut core = self.core();
        for group in [Group::Session, Group::Screen] {
            if !core.opened.get(&group).copied().unwrap_or(false) {
                continue;
            }
            let version = core.version.as_deref().and_then(Version::parse);
            let name = (self.plugins.pick(self.program.id, group, version.as_ref()))
                .map(|manifest| manifest.name.clone());
            if let Some(plugin) = name.and_then(|name| self.plugins.up(&name)) {
                let close = SessionClose {
                    at: self.at(&core, group),
                    group,
                };
                plugin.notify("session.close", &close);
            }
        }
        let mut info = core.state.info.clone();
        info.status = Status::Stopped;
        info.turn = None;
        info.band.clear();
        info.panes.clear();
        info.parts = false;
        let mut events = vec![Event::Info(Box::new(info))];
        if !core.ask_id.is_empty() {
            events.push(Event::Answered {
                id: std::mem::take(&mut core.ask_id),
            });
        }
        core.emit(events);
        for watcher in core.watchers.drain(..) {
            let done = Response {
                id: watcher.request,
                result: Some(json!({})),
                ..Default::default()
            };
            watcher.out.push(&done, &[]);
        }
    }
}

/// 提问的一项。
fn choice_of<'a>(ask: &'a Ask, id: &str) -> Option<&'a Choice> {
    let (AskKind::Approve { choices, .. } | AskKind::Plan { choices, .. }) = &ask.kind else {
        return None;
    };
    choices.iter().find(|choice| choice.id == id)
}

/// 屏幕上的提问 → 给客户端的一件要回答的事。
fn card(id: &str, view: &View, items: &[Item]) -> Ask {
    let ask = &view.ask;
    // 要到终端操作的菜单、对话框：对话里说有这么个东西，请人到终端。这里不写话（这一条发给各端，各端的语言
    // 不一样），标上 `terminal` 由各端写
    let terminal = ask.kind == "dialog";
    // 程序的菜单：让人选一样，按钮写选项自己的说法
    let menu = terminal || ask.kind == "menu";
    // 自己写的、多选的「交」不是给人点的选项（`text`、`submit`）
    let listed = |choice: &&AskChoice| choice.kind != "text" && (menu || choice.kind != "submit");
    let choices: Vec<Choice> = (ask.choices.iter())
        .filter(listed)
        .map(|choice| Choice {
            id: choice.id.clone(),
            kind: match choice.kind.as_str() {
                "allow" => ChoiceKind::Allow,
                "session" => ChoiceKind::Session,
                "always" => ChoiceKind::Always,
                "deny" => ChoiceKind::Deny,
                "cancel" => ChoiceKind::Cancel,
                "abort" => ChoiceKind::Abort,
                _ => ChoiceKind::Other,
            },
            // 「不再询问」的，各端把它当放开的范围写
            label: match choice.scope.is_empty() {
                true => choice.label.clone(),
                false => choice.scope.clone(),
            },
            detail: choice.hint.clone(),
            current: choice.current,
        })
        .collect();
    let (item, what) = subject(ask, items);
    // 说不准是哪一条的：说明里放屏幕上的全文，文件名、做什么的那几行接在标题后面
    let whole = item.is_empty() && what.is_none() && !ask.body.is_empty();
    let said = match terminal {
        true => "",
        false => ask.detail.as_str(),
    };
    let title = match whole && !said.is_empty() {
        true => {
            let more: Vec<&str> = said.lines().collect();
            format!("{} · {}", ask.title, more.join(" · "))
        }
        false => ask.title.clone(),
    };
    let mut detail = match whole {
        true => ask.body.join("\n"),
        false => said.to_string(),
    };
    // 批准工具调用的是按钮，没有地方写选项的说明：接在下面，一项一行
    for choice in (ask.choices.iter()).filter(|one| !menu && !one.hint.is_empty()) {
        if !detail.is_empty() {
            detail.push('\n');
        }
        detail.push_str(&format!("{}：{}", choice.label, choice.hint));
    }
    // 几档思考深度排成一行；写着说明的、还有下一层的是列表
    let row = view.panel.as_ref().is_some_and(|panel| {
        menu && panel.id == "effort"
            && !(panel.options.iter()).any(|one| one.more || !one.hint.is_empty())
    });
    let has = |kind: &str| ask.choices.iter().any(|one| one.kind == kind);
    let kind = match ask.kind.as_str() {
        "question" => AskKind::Question {
            questions: vec![Question {
                id: "q".into(),
                header: ask.detail.clone(),
                text: ask.title.clone(),
                options: (ask.choices.iter())
                    .filter(|one| one.kind == "other" && !one.write)
                    .map(|one| QuestionOption {
                        label: one.label.clone(),
                        detail: one.hint.clone(),
                    })
                    .collect(),
                multi: has("submit"),
                other: has("text") || ask.choices.iter().any(|one| one.write),
            }],
        },
        "plan" => AskKind::Plan {
            text: ask.body.join("\n"),
            choices,
        },
        _ => AskKind::Approve {
            title,
            detail,
            // 读全了的才给选项
            choices: match ask.complete {
                true => choices,
                false => Vec::new(),
            },
            custom: menu,
            terminal,
            code: whole,
            row,
        },
    };
    Ask {
        id: id.to_string(),
        item,
        what: what.map(Box::new),
        later: false,
        screen: None,
        kind,
    }
}

/// 屏幕上的提问 `view` 要批准的是什么：记录里的哪一条（它的编号），内容和屏幕上的对得上才算；记录里还没有的
/// （一条回复里调用几次的，问第一次时还没写进去；有的程序做完才写），照屏幕上的全文、插件找来的改动写一条。
/// 都说不准的两个都空着。
pub(super) fn subject(view: &AskView, items: &[Item]) -> (String, Option<Body>) {
    let unclear = (String::new(), None);
    if view.kind != "approve" || !view.complete {
        return unclear;
    }
    if !view.item.is_empty() {
        return (view.item.clone(), None);
    }
    // 折行、缩进不算
    let flat = |text: &str| -> String { text.chars().filter(|c| !c.is_whitespace()).collect() };
    let body = view.body.join("\n");
    let shown = match body.is_empty() {
        true => flat(&view.detail),
        false => flat(&body),
    };
    // 这一轮里还没做完的，照先后：程序一个个问，先问前面的
    let from = (items.iter()).rposition(|item| matches!(item.body, Body::User { .. }));
    let calls = || (items[from.map_or(0, |at| at + 1)..].iter()).filter(|item| item.running());
    let found = |item: Option<&Item>| item.map(|item| (item.id.clone(), None));
    // 只有一条才算
    fn only<'a>(all: &mut dyn Iterator<Item = &'a Item>) -> Option<&'a Item> {
        all.next().filter(|_| all.next().is_none())
    }
    // 屏幕上省略了的不算全文
    let full = !body.is_empty() && !body.contains('…');
    match view.about.as_str() {
        "command" => {
            let lines = |item: &Item| match &item.body {
                Body::Command {
                    command, detail, ..
                } => {
                    let line = flat(command);
                    Some([format!("{line}{}", flat(detail)), line])
                }
                _ => None,
            };
            let same = |item: &&Item| lines(item).is_some_and(|all| all.contains(&shown));
            // 屏幕上省略了一截的：两头对得上，而且只有这一条
            let ends = shown.split_once('…').zip(shown.rsplit_once('…'));
            let ends = ends.map(|((head, _), (_, tail))| (head, tail));
            let partly = |item: &&Item| {
                let (Some((head, tail)), Some(all)) = (ends, lines(item)) else {
                    return false;
                };
                (all.iter()).any(|line| {
                    !head.is_empty()
                        && line.len() >= head.len() + tail.len()
                        && line.starts_with(head)
                        && line.ends_with(tail)
                })
            };
            let own = || Body::Command {
                command: body.clone(),
                cwd: view.cwd.clone(),
                detail: String::new(),
                output: String::new(),
                exit: None,
                background: false,
            };
            found(calls().find(same))
                .or_else(|| found(only(&mut calls().filter(partly))))
                .or_else(|| full.then(|| (String::new(), Some(own()))))
                .unwrap_or(unclear)
        }
        // 屏幕上只写着文件，写法是从会话的目录算起的
        "edit" if view.files.is_empty() => {
            let named = view.detail.lines().next().unwrap_or_default().trim();
            let named = flat(named).replace('\\', "/");
            let named = named.strip_prefix("./").unwrap_or(&named);
            let here = |file: &FileEdit| {
                let path = flat(&file.path).replace('\\', "/");
                !named.is_empty() && (path == named || path.ends_with(&format!("/{named}")))
            };
            let edits: Vec<(&Item, &[FileEdit])> = calls()
                .filter_map(|item| match &item.body {
                    Body::Edit { files, .. } if files.iter().any(here) => {
                        Some((item, files.as_slice()))
                    }
                    _ => None,
                })
                .collect();
            // 同一个文件连着改几次的：改的那几行都画在屏幕上的才是
            let drawn = |files: &[FileEdit]| {
                (files.iter().flat_map(|file| &file.hunks))
                    .flat_map(|hunk| &hunk.lines)
                    .filter(|line| line.starts_with(['+', '-']))
                    .all(|line| shown.contains(&flat(&line[1..])))
            };
            match edits.as_slice() {
                [(item, _)] => found(Some(item)).unwrap_or(unclear),
                all => found(
                    (all.iter())
                        .find(|(_, files)| drawn(files))
                        .map(|one| one.0),
                )
                .unwrap_or(unclear),
            }
        }
        "edit" => {
            let edit = Body::Edit {
                files: view.files.clone(),
                output: String::new(),
            };
            (String::new(), Some(edit))
        }
        "web" => {
            let has = |item: &Item, pick: fn(&Body) -> Option<&String>| {
                (pick(&item.body)).is_some_and(|text| {
                    let text = flat(text);
                    !text.is_empty() && shown.contains(&text)
                })
            };
            let target = |item: &&Item| {
                has(item, |body| match body {
                    Body::Tool {
                        class: ToolClass::Fetch,
                        target,
                        ..
                    } => Some(target),
                    _ => None,
                })
            };
            // 屏幕上没写网址的（CodeBuddy Code），照写着的别的认
            let detail = |item: &&Item| {
                has(item, |body| match body {
                    Body::Tool {
                        class: ToolClass::Fetch,
                        detail,
                        ..
                    } => Some(detail),
                    _ => None,
                })
            };
            found(calls().find(target))
                .or_else(|| found(only(&mut calls().filter(detail))))
                .unwrap_or(unclear)
        }
        // 屏幕上的参数一行一个，记录里的是 JSON：只比字，不管先后
        "tool" => {
            let bare = |text: &str| -> Vec<char> {
                let mut all: Vec<char> = text.chars().filter(|c| c.is_alphanumeric()).collect();
                all.sort_unstable();
                all
            };
            let args = bare(&body);
            let given = |input: &str| {
                let mut text = String::new();
                match serde_json::from_str(input) {
                    Ok(value) => plain_json(&value, &mut text),
                    Err(_) => text.push_str(input),
                }
                bare(&text)
            };
            let same = |item: &&Item| match &item.body {
                Body::Tool {
                    class: ToolClass::Mcp,
                    name,
                    input,
                    ..
                } => {
                    let server = name.trim_start_matches("mcp__").split("__").next();
                    let server = server.unwrap_or_default().replace(['_', '-'], " ");
                    let title = view.title.replace(['_', '-'], " ").to_lowercase();
                    title.contains(&server.to_lowercase()) && given(input) == args
                }
                // 程序自己的工具：屏幕上只写一句说明，照名字认
                Body::Tool { name, .. } => *name == view.title,
                _ => false,
            };
            let own = || Body::Tool {
                class: match view.title.starts_with("mcp__") {
                    true => ToolClass::Mcp,
                    false => ToolClass::Other,
                },
                name: view.title.clone(),
                target: String::new(),
                detail: String::new(),
                input: body.clone(),
                output: String::new(),
                images: Vec::new(),
                sub: None,
            };
            found(calls().find(same)).unwrap_or_else(|| (String::new(), Some(own())))
        }
        _ => unclear,
    }
}

/// 一段 JSON 里的名字和值，不带引号、转义。
fn plain_json(value: &Value, out: &mut String) {
    match value {
        Value::String(text) => out.push_str(text),
        Value::Array(all) => all.iter().for_each(|one| plain_json(one, out)),
        Value::Object(all) => {
            for (name, one) in all {
                out.push_str(name);
                plain_json(one, out);
            }
        }
        other => out.push_str(&other.to_string()),
    }
}

/// 自动回答照着认的：要批准的是命令、改文件、访问网址里的哪一种。
fn wanted(body: &Body) -> Wanted {
    match body {
        Body::Command { command, cwd, .. } => Wanted::Command {
            line: command.clone(),
            cwd: cwd.clone(),
        },
        Body::Edit { files, .. } if !files.is_empty() => Wanted::Edit(files.clone()),
        Body::Tool {
            class: ToolClass::Fetch,
            target,
            ..
        } => Wanted::Web(target.clone()),
        _ => Wanted::Unclear,
    }
}

/// 见 [`Talk::last_said`]。
fn last_said(items: &[Item]) -> &str {
    (items.iter().rev())
        .find(|item| matches!(item.body, Body::User { .. }))
        .map_or("", |item| item.id.as_str())
}

/// 这一轮什么时候开始的（毫秒）：`seen` 那时看到程序写着干了 `secs` 秒。和原来算的 `since` 差得不多的照旧，
/// 界面上一秒一秒跳的不来回变；干久了的程序不写秒，多让一分钟。
fn began(since: Option<u64>, secs: u64, seen: u64) -> u64 {
    let start = seen.saturating_sub(secs.saturating_mul(1000));
    let slack = match secs {
        0..3600 => 3_000,
        _ => 63_000,
    };
    since
        .filter(|since| since.abs_diff(start) <= slack)
        .unwrap_or(start)
}

/// 中间没停又开了一轮（排着的话、后台命令叫醒的），用时从头算。`counted`：正在算的是第几轮；`open`：记录里没说完的
/// 是第几轮。头一回在记录里看到的就是正在算的那一轮。
fn another(counted: Option<u32>, open: Option<u32>) -> bool {
    counted.is_some() && open > counted
}

/// 这一条是在哪个目录里干的：改的文件所在的目录、命令的工作目录。
fn item_dir(item: &Item, cwd: &str) -> Option<PathBuf> {
    match &item.body {
        Body::Edit { files, .. } => {
            let path = PathBuf::from(&files.last()?.path);
            let path = match path.is_absolute() {
                true => path,
                false => Path::new(cwd).join(path),
            };
            path.parent().map(Path::to_path_buf)
        }
        Body::Command { cwd: dir, .. } if !dir.is_empty() => Some(PathBuf::from(dir)),
        _ => None,
    }
}

/// 目录在哪个工作树里：工作树的根、仓库各工作树共用的 `.git` 目录。不在仓库里、目录不在是 None。
pub(super) fn worktree_of(dir: &Path) -> Option<(String, String)> {
    let args = [
        "rev-parse",
        "--path-format=absolute",
        "--show-toplevel",
        "--git-common-dir",
    ];
    let out = fr_core::git::run(dir, &args).ok()?;
    let text = String::from_utf8_lossy(&out);
    let mut lines = text.lines().map(str::trim);
    Some((lines.next()?.to_string(), lines.next()?.to_string()))
}

/// 两个路径是不是同一个（Windows 上不分大小写、斜杠）。
fn same_path(a: &str, b: &str) -> bool {
    let norm = |path: &str| {
        let path = path.replace('\\', "/");
        let path = path.trim_end_matches('/').to_string();
        match cfg!(windows) {
            true => path.to_lowercase(),
            false => path,
        }
    };
    norm(a) == norm(b)
}

pub(super) fn is_root() -> bool {
    #[cfg(unix)]
    {
        // SAFETY: 只读当前进程的用户号
        unsafe { libc::geteuid() == 0 }
    }
    #[cfg(not(unix))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::screen;

    #[test]
    fn 别的会话问的答完没有_取最后一段() {
        use fr_core::agent::TurnEnd;
        use fr_core::mail::{Kind, Letter};
        let letter = Letter {
            id: "ask1".into(),
            kind: Kind::Ask,
            text: "字段定了没有".into(),
            ..Letter::default()
        };
        let item = |body: Body| Item {
            body,
            ..Item::default()
        };
        let user = |text: &str| {
            item(Body::User {
                text: text.into(),
                images: Vec::new(),
            })
        };
        let said = |text: &str| item(Body::Assistant { text: text.into() });
        let turn = |outcome: TurnEnd| Item {
            end: Some(7),
            ..item(Body::Turn { ms: 5, outcome })
        };
        let asked = user(&letter.wrapped());
        let read = |items: &[Item]| match answer_in(items, "ask1").0 {
            Answered::Missing => "没有这条".to_string(),
            Answered::Working => "在答".to_string(),
            Answered::Done(Ok(text)) => format!("答：{text}"),
            Answered::Done(Err(why)) => format!("没答成：{why}"),
        };
        assert_eq!(read(&[user("别的话"), said("好")]), "没有这条");
        assert_eq!(read(&[asked.clone(), said("我看看")]), "在答");
        let done = turn(TurnEnd::Done);
        let whole = [asked.clone(), said("我看看"), said("定了"), done.clone()];
        assert_eq!(read(&whole), "答：定了");
        // 答完以后人问的、程序答的，不是这一条的
        let more = [
            &whole[..],
            &[user("顺便改下"), said("改好了"), done.clone()],
        ]
        .concat();
        assert_eq!(read(&more), "答：定了");
        // 后台命令跑完自己接着说的，取后来的；还没说完就再等等
        let going = [&whole[..], &[said("测试也过了")]].concat();
        assert_eq!(read(&going), "在答");
        assert_eq!(read(&[&going[..], &[done]].concat()), "答：测试也过了");
        let stopped = [asked.clone(), said("我看看"), turn(TurnEnd::Stopped)];
        assert_eq!(read(&stopped), "没答成：用户已停止");
        let failed = [asked, turn(TurnEnd::Failed)];
        assert_eq!(read(&failed), "没答成：对方出错，没有回复");
    }

    #[test]
    fn 速度档_状态行上写名字的_对到编号() {
        let tier = |id: &str, name: &str| fr_core::agent::Tier {
            id: id.into(),
            name: name.into(),
            ..Default::default()
        };
        let caps = fr_core::agent::Caps {
            models: vec![fr_core::agent::Model {
                tiers: vec![tier("priority", "Fast"), tier("ultrafast", "Ultrafast")],
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(super::tier_id(&caps, "fast"), "priority");
        assert_eq!(super::tier_id(&caps, "priority"), "priority");
        assert_eq!(super::tier_id(&caps, "default"), "default");
        assert_eq!(super::tier_name(&caps, "priority"), "fast");
        assert_eq!(super::tier_name(&caps, "flex"), "flex");
    }

    #[test]
    fn 只变了行首的颜色_清单里要颜色的才算画面变了() {
        let draw = |at: usize| {
            let mut own = screen::Screen::new(screen::Size::new(20, 4));
            let color = |row| if row == at { "\x1b[32m" } else { "\x1b[0m" };
            own.advance(format!("{}one\r\n{}two", color(0), color(1)).as_bytes());
            own.shot().unwrap()
        };
        let look = |colors: bool| {
            let mut tracker = Tracker::default();
            assert!(tracker.update(draw(0), colors));
            let same = tracker.update(draw(0), colors);
            let moved = tracker.update(draw(1), colors);
            let screen = tracker.screen().unwrap();
            let styles = screen.lines.iter().take(2).map(|line| line.style.clone());
            (same, moved, styles.collect::<Vec<_>>())
        };
        assert_eq!(look(true), (false, true, vec!["".into(), "32".into()]));
        assert_eq!(look(false), (false, false, vec!["".into(), "".into()]));
    }

    #[test]
    fn 开始干活的时刻照程序写的用时核对_差一点的不动() {
        let seen = 1_000_000_000;
        // 头一次看到：往前推
        assert_eq!(began(None, 40, seen), seen - 40_000);
        // 一秒一秒跳的照旧
        let since = seen - 41_500;
        assert_eq!(began(Some(since), 40, seen), since);
        // 差得多的（中途接着上一轮算、常驻进程换过程序）照程序的
        assert_eq!(began(Some(seen - 5_000), 40, seen), seen - 40_000);
        // 一小时以上只写到分钟
        let (hours, since) = (3_600 + 120, seen - 3_600_000 - 170_000);
        assert_eq!(began(Some(since), hours, seen), since);
        assert_eq!(
            began(Some(seen - 12_033_000), 28 * 3600 + 120, seen),
            seen - (28 * 3600 + 120) * 1000
        );
        // 写的比开机还久也不溢出
        assert_eq!(began(None, u64::MAX, seen), 0);
    }

    #[test]
    fn 中间没停又开了一轮的_用时从头算() {
        // 刚看到它在干活，这一轮才写进记录
        assert!(!another(None, Some(4)));
        assert!(!another(Some(4), Some(4)));
        // 说完了、下一轮还没写进来
        assert!(!another(Some(4), None));
        assert!(another(Some(4), Some(5)));
    }
}
