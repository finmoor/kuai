//! 对话页（`docs/design/chat-view/` 第六版，照 T3 Code）。
//!
//! Claude、Codex、OpenCode 由主机上的 kuaid 直接驱动（`chat.*`，条目和事件见
//! [`fr_core::agent`]）。这里订阅一个会话（`chat.watch`：先整份，之后逐条、逐字），排成一行行（按轮
//! 分见 [`model`]，画见 [`render`]），输入框见 [`composer`]：
//!
//! - 发消息：`chat.send`。程序干活时说的话由 kuaid 插进这一轮（Codex、OpenCode）或者排队（Claude）。
//! - 确认、提问由程序发来（[`fr_core::agent::Ask`]），固定在输入框上方，`chat.answer` 回答。
//! - 停止 `chat.cancel`；换模型、思考深度、模式 `chat.set`；没起来的「重新启动」`chat.restart`。
//! - 出了问题（`chat_recover`）：强制结束 `chat.kill`、压缩 `chat.compact`、重新发送出错的那一轮
//!   `chat.retry`；在重试、压缩、未响应、停止未生效写在进行中的那一行。
//!
//! 归档的会话只读：订阅推完整份就结束，没有输入框。

mod aside;
pub mod attach;
mod composer;
mod context;
mod find;
pub use composer::{cards_label, reset_label};
pub mod handoff;
pub mod kept;
mod links;
pub mod menu;
mod model;
pub mod mods;
pub mod opening;
mod pad;
pub mod picker;
mod recent;
mod render;
mod side;
mod steps;
mod strip;

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fr_channel::Connection;
use fr_core::agent::{
    self, Answer, Ask, AskKind, Body, Event, History, HistoryAsk, Image as AgentImage, Info, Set,
    Snapshot, State, Status,
};
use fr_core::i18n::tr;
use fr_core::program::Program;
use fr_core::talk_search::ReadAsk;
use fr_core::tf;
use futures::StreamExt as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::*;
use serde_json::Value;

use attach::{Draft, Drafts};
use fr_front::asked::{self, AskPick};
use fr_front::pick::{AiKept, AiNow};
use fr_term::term_board::TermId;
use fr_ui::ai_pick::{AiEvent, AiPick};
use fr_ui::images::KeptImage;
use fr_ui::settings::RepoEntry;

/// 打开时更早的条目一次取这么多
const HISTORY_PAGE: usize = 300;
/// 取回来的图最多留这么多张、这么多像素，超了丢最久没看的（再看时重新取）
const PICTURE_KEEP: usize = 32;
const PICTURE_PIXELS: u64 = 64_000_000;
/// 同时最多这么多张图在取
const PICTURE_FETCHING: usize = 4;
/// 一张图最大的字节数、像素数，超了不解码
const PICTURE_MAX_BYTES: usize = 32 << 20;
const PICTURE_MAX_PIXELS: u64 = 100_000_000;
/// 点了复制以后图标换成对勾这么久
const COPIED_FOR: Duration = Duration::from_millis(1500);
/// 发出去以后，最多等这么久等它出现在会话里（之后不再淡显）
const PENDING_MAX: Duration = Duration::from_secs(5);
/// 确认出现、收起以后这么久不收点击
const ASK_SETTLE: Duration = Duration::from_millis(500);

/// 对话页要外面（会话页）做的事。
#[derive(Clone)]
pub enum ChatEvent {
    /// 点了回复里的文件、目录：到文件页打开。`path` 相对仓库根；仓库外的是绝对路径
    OpenFile {
        path: String,
        at: Option<(u32, u32)>,
        dir: bool,
    },
    /// 转交给预设 `preset`（编号）：会话页开新会话接手。`picks`：选模型的弹层里选好的模型、思考深度、速度
    HandOff {
        preset: String,
        picks: Option<AiNow>,
    },
    /// 「切换到终端」
    ShowTerminal,
    /// 点了别的会话的会话号（来信的卡片、在等的回复）
    OpenNumber { number: String },
    /// 「更换提供方」：到「AI 程序」页，程序 `program` 的「画面和操作」那一组
    SwapProvider { program: String },
    /// 输入框里打了恢复会话的命令：会话页弹框，`query` 是后面带的字
    Resume { query: String },
}

/// 一个会话还没发出去的：输入框（连同里面的字、光标）和附上的图片、文件。
#[derive(Clone)]
struct Composer {
    input: Entity<TextareaState>,
    drafts: Entity<Drafts>,
}

impl Composer {
    fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            input: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .submit_on_enter(true)
                    .auto_grow(2, 10)
            }),
            drafts: cx.new(|_| Drafts::default()),
        }
    }

    /// 换上一段字，光标放在最后：接着补几句就能发。
    fn set(&self, text: String, window: &mut Window, cx: &mut App) {
        self.input.update(cx, |input, cx| {
            let end = text.len();
            input.set_value(text, window, cx);
            input.set_selected_range(end..end, cx);
        });
    }

    fn put_back(&self, id: &TermId, back: Back, window: &mut Window, cx: &mut App) {
        let now = self.input.read(cx).value().to_string();
        self.set(ahead(&now, &back.text), window, cx);
        self.drafts.update(cx, |drafts, cx| {
            drafts.0.splice(0..0, back.drafts);
            cx.notify();
        });
        if let Some(noted) = back.noted {
            (cx.default_global::<Noted>().0).insert(id.clone(), noted);
        }
        self.keep(id, cx);
    }

    /// 里面现在的存盘（[`kept`]）。
    fn keep(&self, id: &TermId, cx: &mut App) {
        let text = self.input.read(cx).value().to_string();
        let drafts = self.drafts.read(cx).0.clone();
        kept::note(id, &text, &drafts, cx);
    }
}

/// 各会话的 [`Composer`]：对话页只给显示着的会话建，切走就丢掉，回来再建；没发出去的放在这里。
/// 空着的在对话页丢掉时去掉（[`ChatView::park_composer`]）。只看的对话不进这里：它的编号就是会话的
/// 编号，会拿走、去掉那个会话没发的。子任务的另有编号（[`box_of`]）。
#[derive(Default)]
struct Composers(HashMap<TermId, Composer>);

impl Global for Composers {}

/// 没发成时一个窗口都没有、放不回输入框的：下次给这个会话建输入框时放进去（[`composer_of`]）。
#[derive(Default)]
struct Unsent(HashMap<TermId, Back>);

impl Global for Unsent {}

/// 没发成的一句话。
struct Back {
    text: String,
    drafts: Vec<Draft>,
    noted: Option<NotedFill>,
    /// 为什么没发成、换个提供方可能就行
    why: (SharedString, bool),
}

/// 没发成的放在最前面，后来写的接在它后面（同网页 `ahead`）。
fn ahead(now: &str, back: &str) -> String {
    match (back.is_empty(), now.trim().is_empty()) {
        (true, _) => now.to_string(),
        (false, true) => back.to_string(),
        (false, false) => format!("{back}\n{now}"),
    }
}

/// 会话 `id` 的输入框：留着的、存盘的（[`kept`]）接着用。返回上次没发成的原因，还没说过的才有。
fn composer_of(
    id: &TermId,
    window: &mut Window,
    cx: &mut App,
) -> (Composer, Option<(SharedString, bool)>) {
    let unsent = cx.default_global::<Unsent>().0.remove(id);
    let live = cx.default_global::<Composers>().0.get(id).cloned();
    let composer = live.unwrap_or_else(|| {
        let composer = Composer::new(window, cx);
        // 没发成的那一份已经并进了盘上的
        let saved = match unsent {
            Some(_) => None,
            None => kept::saved(id, cx),
        };
        if let Some((text, drafts)) = saved {
            composer.set(text, window, cx);
            composer.drafts.update(cx, |list, _| list.0 = drafts);
        }
        (cx.default_global::<Composers>().0).insert(id.clone(), composer.clone());
        composer
    });
    let why = unsent.map(|back| {
        let why = back.why.clone();
        composer.put_back(id, back, window, cx);
        why
    });
    (composer, why)
}

/// 会话 `id` 的一句话没发成：放回它的输入框。`from` 是发的那个窗口，已经关了就借一个还开着的，一个都
/// 没有就先另放着。
fn put_back(id: &TermId, back: Back, from: AnyWindowHandle, cx: &mut App) {
    let open = cx.windows();
    let window = (open.iter().copied().find(|one| *one == from))
        .or_else(|| cx.active_window())
        .or_else(|| open.first().copied());
    let mut back = Some(back);
    if let Some(window) = window {
        let put = window.update(cx, |_, window, cx| {
            let (composer, _) = composer_of(id, window, cx);
            if let Some(back) = back.take() {
                composer.put_back(id, back, window, cx);
            }
        });
        put.ok();
    }
    let Some(back) = back else {
        return;
    };
    // 没有窗口就没有谁在用它的输入框：里面的一起搬过来
    let live = cx.default_global::<Composers>().0.remove(id);
    let (now, mut drafts) = match &live {
        Some(one) => (
            one.input.read(cx).value().to_string(),
            one.drafts.read(cx).0.clone(),
        ),
        None => kept::saved(id, cx).unwrap_or_default(),
    };
    let text = ahead(&now, &back.text);
    drafts.splice(0..0, back.drafts);
    kept::note(id, &text, &drafts, cx);
    let back = Back {
        text,
        drafts,
        ..back
    };
    cx.default_global::<Unsent>().0.insert(id.clone(), back);
}

/// 正在发的会话（附件准备、上传、等主机收下）。按会话记、不跟着对话页：切到别的会话、对话页重建了，
/// 发送照样做完，没发成的放回这个会话的输入框（[`Composers`] 里留着）。
#[derive(Default)]
struct Sending(std::collections::HashSet<TermId>);

impl Global for Sending {}

/// 会话 `id` 的子任务 `sub` 的输入框按哪个编号存（空着是会话自己的）。
fn box_of(id: &TermId, sub: &str) -> TermId {
    match sub.is_empty() {
        true => id.clone(),
        false => TermId {
            machine: id.machine.clone(),
            term: format!("{}/{sub}", id.term),
        },
    }
}

/// [`box_of`] 给的是哪个会话的。
fn main_of(term: &str) -> &str {
    term.split_once('/').map_or(term, |(main, _)| main)
}

/// 对话页已经不在了：弹提示，写明是哪个会话。
fn tell(id: &TermId, text: String, cx: &mut App) {
    let id = &TermId {
        machine: id.machine.clone(),
        term: main_of(&id.term).to_string(),
    };
    let board = cx.try_global::<fr_term::term_board::BoardHandle>();
    let row = board.and_then(|board| board.0.read(cx).row(id));
    let name = match row {
        Some(row) => fr_term::term_look::term_name(&row, cx),
        None => id.term.clone().into(),
    };
    let text = tf!("{name}：{err}", name, err = text);
    fr_ui::hooks::front_window(cx, move |window, cx| {
        window.push_notification(fr_ui::failure::from_text(&text), cx)
    });
}

/// 填进输入框的批注（[`fill`]）：哪个仓库的哪几条。
type NotedFill = (RepoEntry, Vec<u64>);

/// 各会话输入框里填着的批注：这句话发出去以后删掉它们，输入框清空了就不再算。
#[derive(Default)]
struct Noted(HashMap<TermId, NotedFill>);

impl Global for Noted {}

/// 把批注整理成的话（[`fr_ui::notes::message`]）填进对话会话 `id` 的输入框，已有的字留在前面；记下是
/// `entry` 的哪几条批注，发出去以后删掉。还没给这个会话建对话页也行，建时接着用这个输入框。
pub fn fill(
    id: &TermId,
    text: &str,
    entry: RepoEntry,
    notes: Vec<u64>,
    window: &mut Window,
    cx: &mut App,
) {
    append(id, text, window, cx);
    (cx.default_global::<Noted>().0).insert(id.clone(), (entry, notes));
}

/// 往对话会话 `id` 的输入框里接一段字，已有的字留在前面。对话页没开着也行（同 [`fill`]）。
pub fn append(id: &TermId, text: &str, window: &mut Window, cx: &mut App) {
    let (composer, _) = composer_of(id, window, cx);
    let typed = composer.input.read(cx).value().trim_end().to_string();
    let text = match typed.trim().is_empty() {
        true => text.to_string(),
        false => format!("{typed}\n\n{text}"),
    };
    composer.set(text, window, cx);
    composer.keep(id, cx);
}

/// 发出去了、会话里还没出现的话（淡显）。
struct Pending {
    text: String,
    images: Vec<KeptImage>,
    /// 请求已经回来了：等它出现在会话里，最多等到这个时刻
    until: Option<Instant>,
    /// 请求还没回来就已经出现在会话里了：回来时直接去掉
    seen: bool,
}

/// 取回来的一张图。
enum Picture {
    Loading,
    Ready {
        image: KeptImage,
        width: u32,
        height: u32,
    },
    Failed,
}

/// 一条在一轮里的位置：决定上面空多少、缩不缩进。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Role {
    /// 进行中的一轮的过程
    Step,
    /// 点开的过程（折起来的一轮、连着的几步）：缩进，左边一道竖线
    Inner,
}

/// 列表里的一行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ListRow {
    /// 更早的还没取：「显示更早的对话」
    Older,
    /// 一轮外的提示、出错（条目的位置）
    Plain(usize),
    /// 用户的话（条目的位置）
    User(usize),
    /// 过程里的一行（[`Layout::steps`] 里的位置）
    Step(usize, Role),
    /// 计划、发来的文件、最后的回答（条目的位置）
    Answer(usize),
    /// 结束了的一轮折起来的过程（[`Layout::turns`] 里的位置）
    Fold(usize),
    /// 进行中的一轮里连着的几次工具调用（[`Layout::runs`] 里的位置）：只露最新的一步
    Run(usize),
    /// 上面那一行过程里的图（[`Layout::shots`] 里的位置）
    Shots(usize),
    /// 这一轮改了的文件
    Changes(usize),
    /// 一轮的最下面：几点做完的，右边是复制
    End(usize),
    /// 排着队的话（[`agent::Info::queued`] 里的位置）
    Queued(usize),
    /// 刚发出去的
    Pending,
    /// 正在处理、等确认
    Working,
    Banner(Banner),
}

/// 先画着上次看到的，过了这么久最新的还没到才标「正在同步」：网络快的不闪
const SYNC_AFTER: Duration = Duration::from_millis(300);

/// 要说一声的情况。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Banner {
    /// 整份还没到
    Loading,
    /// 归档里一条都没有
    Empty,
    /// 订阅断了：会话结束了，或者主机连接断开了
    Ended,
}

/// 列表该有的一行行，和画它们要用的（[`ChatView::sync_list`] 存下）。
#[derive(Default)]
struct Layout {
    rows: Vec<ListRow>,
    steps: Vec<model::Step>,
    turns: Vec<model::Turn>,
    /// 进行中那一轮里连着的几段（`steps` 里的位置）
    runs: Vec<Vec<usize>>,
    /// 最后一段：露出最新的一步；之前的几段写做了什么
    active_run: Option<usize>,
    /// 摆在过程下面的图：行的 key、里面的图
    shots: Vec<(String, Vec<AgentImage>)>,
}

impl Layout {
    /// 这几步（`steps` 里的位置）的结果里有图的，跟着 `key` 那一行摆一行。
    fn push_shots(&mut self, items: &[fr_core::agent::Item], key: &str, steps: &[usize]) {
        let images = model::step_shots(items, steps.iter().map(|&at| &self.steps[at]));
        if !images.is_empty() {
            self.rows.push(ListRow::Shots(self.shots.len()));
            self.shots.push((format!("{key}~shots"), images));
        }
    }
}

/// 一轮最后那段回复的编号：有的才能复制。过程一条条画着的那种不算有。
fn said<'a>(items: &'a [fr_core::agent::Item], turn: &model::Turn) -> Option<&'a str> {
    let answer = (!turn.spread()).then(|| turn.answer.iter().rev())?;
    (answer.map(|&at| &items[at]))
        .find(|item| matches!(item.body, Body::Assistant { .. }))
        .map(|item| item.id.as_str())
}

/// 正看着的大图。
#[derive(Clone)]
enum Zoom {
    /// 还没发出去的一张
    One(KeptImage),
    /// 对话里的几张，看着第几张
    Among(Vec<AgentImage>, usize),
}

/// 各家上次选的（新建会话页记着的）。
type KeptPicks = Rc<dyn Fn(&App) -> AiKept>;

pub struct ChatView {
    /// 哪台主机上的哪个会话
    id: TermId,
    /// 没发出去的字和图按它存（见 [`Composers`]、[`box_of`]）
    draft: TermId,
    /// 它开在哪个仓库（目录）：认回复里的路径、写短路径
    entry: RepoEntry,
    conn: Arc<Connection>,
    /// 看的是归档：只读
    archived: bool,
    /// 看的是休眠的终端里这家程序存的对话（[`Self::transcript`]）：只读，不接会话
    transcript: Option<Program>,
    /// 看的是不在 Kuai 里开着、也没归档的对话（[`Self::outside`]）：指哪个对话
    talk: Option<Value>,
    /// 看的是它派出去的哪个子会话；空着是它自己
    sub: String,
    /// 正看着的子会话：整页换成它
    side: Option<side::Side>,
    /// 换过连接：主机重启过的不认「更早的」读到哪了，读不成时重读（[`Self::reread`]）
    renewed: bool,
    state: State,
    /// 整份到了
    loaded: bool,
    /// 先画上次看到的（[`recent`]），从什么时候起
    since: Option<Instant>,
    /// 刚开的对话（[`Self::opened`]）
    fresh: bool,
    /// 订阅断了
    ended: Option<SharedString>,
    /// 主机的时钟比这台快多少毫秒（算这一轮干了多久）
    skew: i64,
    layout: Layout,
    /// 列表现在的一行行的 key 和 sig（按它算 `splice`）
    shown: Vec<(String, u64)>,
    list: ListState,
    /// 点开、收起过的行（按 key），和默认的相反
    toggled: HashSet<String>,
    /// 输入框上面点开的步骤清单
    steps: steps::List,
    input: Entity<TextareaState>,
    drafts: Entity<Drafts>,
    /// 输入框现在的占位字；还没设过是 None
    placeholder: Option<SharedString>,
    /// `/ $ @` 菜单
    menu: menu::TokenMenu,
    /// 插件正在做的命令（输入框里打的）：同一条不连着做两遍
    commanding: HashSet<String>,
    /// 旁问的卡片翻到哪了
    aside: aside::Card,
    /// 上下文的明细（弹层打开时读的），正在读的，点开了哪几项
    usage: Option<fr_front::mods::ContextView>,
    usage_task: Option<Task<()>>,
    usage_open: HashSet<String>,
    pending: Option<Pending>,
    /// 正在回答的那件事：回来以前不再接受点击
    answering: Option<String>,
    /// 现在在等的是哪件事（没有的是空的）、什么时候换成它的（见 [`Self::early`]）
    asked: (String, Option<Instant>),
    /// 照着按键的那块终端画面（提问的编号），和按了还没写进去的键
    pad: Option<(String, Entity<pad::Pad>)>,
    touches: Vec<(Vec<String>, String)>,
    touching: Option<Task<()>>,
    /// 提问里自己写的答案用掉的输入框里的字：回答失败放回去（见 [`Self::answer`]）
    typed_answer: Option<String>,
    /// 提问里选了的（按问题）：选项的字；`Some(None)` 是选了「其他」，用输入框里的字
    picks: HashMap<String, Vec<Vec<Option<String>>>>,
    /// 提问里自己写的：哪件事的第几题
    owns: HashMap<(String, usize), (Entity<TextareaState>, Subscription)>,
    /// 提问的几题滚在一个框里
    asks_scroll: ScrollHandle,
    /// 程序没停下来等的提问（[`Ask::later`]）里收起来的几题，记题目的编号：输入框照常发话，上面留一行点开
    tucked: HashSet<String>,
    /// 这种提问现在有哪几题
    asked_later: HashSet<String>,
    /// 输入框上面的一句话：发不出去、回答失败
    notice: Option<SharedString>,
    /// 上面那句是操作没做成、换个提供方可能就行：多一个「更换提供方」
    notice_swap: bool,
    /// 点了「立即发送」，还没回来
    pushing: bool,
    /// 选模型的弹层
    ai: Entity<AiPick>,
    /// 所在的页能转交：新开的会话各预设上次选的模型
    hands_off: Option<KeptPicks>,
    /// 刚点了复制的那一轮（复制按钮的 key），和到时把它换回去的
    copied: Option<String>,
    copy_task: Option<Task<()>>,
    pictures: HashMap<String, Picture>,
    /// 新建对话附的图，还没进记录（见 [`Self::dress_first`]）
    fresh_shots: Vec<attach::Shot>,
    /// 每一行图滑到了哪，按行的名字
    strips: HashMap<String, strip::Strip>,
    /// 每张图最近一次要画的序号（淘汰最久没看的）和下一个序号
    picture_used: HashMap<String, u64>,
    picture_tick: u64,
    /// 正看着的大图
    zoom: Option<Zoom>,
    /// 在此对话中搜索：打开着的查找条
    find: Option<find::FindBar>,
    /// 回复里的路径、网址链接（见 `links.rs`）
    links: links::Links,
    /// 干活时每秒重画一次（秒数）
    tick: Option<Task<()>>,
    /// 正在取更早的，和取之前最上面那一行的 key（取完滚到它）
    older: Option<Task<()>>,
    older_anchor: Option<String>,
    /// 上一帧按什么字号、字体排的：变了要重新量每一行多高
    font_mark: (u32, Pixels, Option<SharedString>),
    focus: FocusHandle,
    _watch: Task<()>,
    _subscriptions: Vec<Subscription>,
}

/// 对话从哪里读。
enum Source {
    /// 主机上的会话；`archived`：归档的，只读
    Session { archived: bool },
    /// 休眠、归档的终端、定时任务的一次运行里那个程序自己存的：只读
    Term(Program),
    /// 外部对话，和指它的：只读
    Talk(Program, Value),
}

/// 一页对话。
type Page = futures::future::BoxFuture<'static, anyhow::Result<History>>;

/// 读第 `before` 条以前的 `limit` 条（0 是最后一页）：`talk` 指的外部对话；程序自己存的（`saved`）；不然是
/// 接着的会话的。`sub`：它派出去的那个子会话的，空着是它自己的。
fn read_page(
    conn: &Connection,
    (term, sub): (&str, &str),
    talk: Option<&Value>,
    saved: bool,
    before: usize,
    limit: usize,
) -> Page {
    if let Some(talk) = talk {
        return conn.chat_read(&ReadAsk {
            reference: talk.clone(),
            sub: sub.to_string(),
            before,
            limit,
        });
    }
    let ask = HistoryAsk {
        id: term.to_string(),
        sub: sub.to_string(),
        before,
        limit,
    };
    match saved {
        true => conn.term_transcript(&ask),
        false => conn.agent_history(&ask),
    }
}

impl EventEmitter<ChatEvent> for ChatView {}

impl menu::MenuHost for ChatView {
    fn token_menu(&mut self) -> &mut menu::TokenMenu {
        &mut self.menu
    }

    fn menu_input(&self) -> &Entity<TextareaState> {
        &self.input
    }

    /// 子任务的对话里没有：命令都是对主对话的。
    fn menu_commands(&self, _: &App) -> Vec<fr_core::agent::Command> {
        if !self.sub.is_empty() {
            return Vec::new();
        }
        match self.conn.can(fr_core::protocol::CAP_SIDE) {
            true => fr_front::chat::commands(&self.state),
            false => self.state.caps.commands.clone(),
        }
    }

    /// 选的是恢复会话：不用再按回车。
    fn menu_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().to_string();
        self.resume_past(&text, window, cx);
    }

    fn menu_conn(&self, _: &App) -> Option<Arc<Connection>> {
        Some(self.conn.clone())
    }

    /// `@` 找文件的目录：程序切到了别的工作树的找那个工作树，不然是会话开在的目录。
    fn menu_files(&self, _: &App) -> Option<String> {
        let info = &self.state.info;
        let cwd = [&info.work, &info.cwd, &self.entry.path]
            .into_iter()
            .find(|dir| !dir.is_empty())
            .cloned()
            .unwrap_or_default();
        Some(cwd)
    }

    fn menu_session(&self) -> String {
        self.id.term.clone()
    }

    fn menu_plugins(&self) -> bool {
        self.sub.is_empty() && self.current_ask().is_none()
    }

    fn menu_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_input(window, cx);
    }
}

impl Focusable for ChatView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.side {
            Some(side) => side.view.focus_handle(cx),
            None if self.writes(cx) => self.input.focus_handle(cx),
            None => self.focus.clone(),
        }
    }
}

impl ChatView {
    /// 接着主机上的会话 `id`（经 `conn`），它开在 `entry`。`archived`：看的是归档（`id.term` 是会话
    /// 原来的编号）。这个会话之前没发出去的字和图接着用。
    pub fn new(
        conn: Arc<Connection>,
        id: TermId,
        entry: RepoEntry,
        archived: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let source = Source::Session { archived };
        Self::build(conn, id, entry, source, String::new(), window, cx)
    }

    /// 只看的一段对话：休眠、归档的终端、定时任务的一次运行（`id`）里那个 AI 程序（`agent`）自己存的
    /// （`term.transcript`）。全屏的 AI 程序结束后只剩最后一屏、往回翻不了，会话页改成显示这个。不接会话，
    /// 没有输入框。
    pub fn transcript(
        conn: Arc<Connection>,
        id: TermId,
        entry: RepoEntry,
        agent: Program,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let source = Source::Term(agent);
        Self::build(conn, id, entry, source, String::new(), window, cx)
    }

    /// 只看的一个外部对话：不是在 Kuai 中新建的、也没归档，`talk` 指它（`chat.read`）。
    pub fn outside(
        conn: Arc<Connection>,
        id: TermId,
        entry: RepoEntry,
        agent: Program,
        talk: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let source = Source::Talk(agent, talk);
        Self::build(conn, id, entry, source, String::new(), window, cx)
    }

    /// 接着哪个会话。
    pub fn id(&self) -> &TermId {
        &self.id
    }

    /// 程序的 mod 开着的面板。
    pub fn panes(&self) -> Vec<fr_front::mods::PaneTab> {
        fr_front::mods::PaneTab::all(&self.state.info.panes)
    }

    /// 读得到上下文的明细了：Kuai 的 mod 在程序里起来了。
    pub fn has_parts(&self) -> bool {
        self.state.info.parts
    }

    /// 会话启动时的目录，不跟着程序里的 `cd` 变：带哪个项目的记忆、程序把对话存在哪个目录名下都照它。
    fn home(&self, cx: &App) -> String {
        let id = TermId {
            machine: self.id.machine.clone(),
            term: main_of(&self.id.term).to_string(),
        };
        let board = cx.try_global::<fr_term::term_board::BoardHandle>();
        let row = board.and_then(|board| board.0.read(cx).row(&id));
        row.map(|row| row.cwd)
            .filter(|cwd| !cwd.is_empty())
            .unwrap_or_else(|| self.entry.path.clone())
    }

    /// 「恢复会话」照这个会话列：它的程序、目录、现在的对话。
    pub fn past(&self, query: &str, cx: &App) -> fr_front::past::PastFinder {
        let info = &self.state.info;
        let (term, cwd) = (&self.id.term, self.home(cx));
        fr_front::past::PastFinder::new(term, info.agent.id, &cwd, &info.session, query)
    }

    /// 读出来了、有内容（[`Self::transcript`] 建的）：没读到、读不出时外面照旧显示终端存下的画面。
    pub fn transcript_ready(&self) -> bool {
        self.transcript.is_some() && self.ended.is_none() && !self.state.items.is_empty()
    }

    /// 刚开的会话还没有内容可看：没连上、程序还在启动。
    pub fn raising(&self) -> bool {
        !self.loaded || self.state.items.is_empty() && self.state.info.status == Status::Starting
    }

    fn build(
        conn: Arc<Connection>,
        id: TermId,
        entry: RepoEntry,
        source: Source,
        sub: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (archived, transcript, talk) = match source {
            Source::Session { archived } => (archived, None, None),
            Source::Term(agent) => (true, Some(agent), None),
            Source::Talk(agent, talk) => (true, Some(agent), Some(talk)),
        };
        let draft = box_of(&id, &sub);
        let writes = !archived || (!sub.is_empty() && transcript.is_none());
        let (Composer { input, drafts }, why) = match writes {
            true => composer_of(&draft, window, cx),
            false => (Composer::new(window, cx), None),
        };
        let (notice, notice_swap) = match why {
            Some((why, swap)) => (Some(why), swap),
            None => (None, false),
        };
        cx.on_release(|this, cx| {
            this.park_composer(cx);
            if let Some(key) = this.recent_key().filter(|_| this.loaded) {
                recent::put(key, std::mem::take(&mut this.state), cx);
            }
        })
        .detach();
        let focus = cx.focus_handle();
        let ai = cx.new(|cx| AiPick::new("chat-model-pick", window, cx));
        let mut subscriptions = vec![
            cx.observe(&input, |this, _, cx| this.keep_draft(cx)),
            cx.observe(&drafts, |this, _, cx| this.keep_draft(cx)),
            cx.on_focus(&focus, window, |this, window, cx| {
                if let Some(side) = &this.side {
                    let focus = side.view.read(cx).focus.clone();
                    return window.focus(&focus, cx);
                }
                // 只读的没有输入框：焦点留在这一页上，键盘才到得了外面
                if this.writes(cx) {
                    this.focus_input(window, cx)
                }
            }),
            cx.subscribe(&ai, |this, _, event: &AiEvent, cx| this.ai_event(event, cx)),
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                match event {
                    InputEvent::PressEnter { shift: false, .. } => this.submit(window, cx),
                    InputEvent::Change => {
                        // 填进来的批注被删光了：不再算这句话来自批注
                        if this.input.read(cx).value().trim().is_empty() {
                            (cx.default_global::<Noted>().0).remove(&this.draft);
                        }
                        menu::refresh(this, cx);
                        cx.notify();
                    }
                    _ => {}
                }
            }),
        ];
        let board = cx.try_global::<fr_term::term_board::BoardHandle>();
        if let Some(board) = board.map(|board| board.0.clone()).filter(|_| archived) {
            subscriptions.push(cx.observe(&board, |this, board, cx| {
                if let Some(conn) = board.read(cx).conn(&this.id.machine) {
                    this.reconnected(conn, cx);
                }
            }));
        }
        let list = ListState::new(0, ListAlignment::Top, px(800.));
        list.set_follow_mode(FollowMode::Tail);
        let watch = match transcript {
            Some(agent) => {
                let at = (id.term.as_str(), sub.as_str());
                let page = read_page(&conn, at, talk.as_ref(), true, 0, HISTORY_PAGE);
                Self::load_transcript(page, agent, &entry.path, cx)
            }
            None => Self::subscribe(&conn, &id.term, &sub, archived, cx),
        };
        let mut view = Self {
            id,
            draft,
            entry,
            conn,
            archived,
            transcript,
            talk,
            sub,
            side: None,
            renewed: false,
            state: State::default(),
            since: None,
            fresh: false,
            loaded: false,
            ended: None,
            skew: 0,
            layout: Layout::default(),
            shown: Vec::new(),
            list,
            toggled: HashSet::new(),
            steps: steps::List::default(),
            input,
            drafts,
            placeholder: None,
            menu: Default::default(),
            commanding: HashSet::new(),
            aside: aside::Card::default(),
            usage: None,
            usage_task: None,
            usage_open: HashSet::new(),
            pending: None,
            answering: None,
            asked: Default::default(),
            pad: None,
            touches: Vec::new(),
            touching: None,
            typed_answer: None,
            picks: HashMap::new(),
            owns: HashMap::new(),
            asks_scroll: ScrollHandle::new(),
            tucked: HashSet::new(),
            asked_later: HashSet::new(),
            notice,
            notice_swap,
            pushing: false,
            ai,
            hands_off: None,
            copied: None,
            copy_task: None,
            pictures: HashMap::new(),
            fresh_shots: Vec::new(),
            strips: HashMap::new(),
            picture_used: HashMap::new(),
            picture_tick: 0,
            zoom: None,
            find: None,
            links: Default::default(),
            tick: None,
            older: None,
            older_anchor: None,
            font_mark: (0, px(0.), None),
            focus,
            _watch: watch,
            _subscriptions: subscriptions,
        };
        // 上次看到的先画着
        if let Some(state) = view.recent_key().and_then(|key| recent::get(&key, cx)) {
            view.state = state;
            view.since = Some(Instant::now());
            cx.spawn(async move |this, cx| {
                // 等着「读到了」的（盖在终端上的）马上盖
                this.update(cx, |_, cx| cx.notify()).ok();
                cx.background_executor().timer(SYNC_AFTER).await;
                this.update(cx, |_, cx| cx.notify()).ok();
            })
            .detach();
        }
        view.sync_list();
        view
    }

    /// 所在的页能转交这个会话；`kept` 给出新开的会话各预设上次选的模型。
    pub fn hands_off(&mut self, kept: impl Fn(&App) -> AiKept + 'static) {
        self.hands_off = Some(Rc::new(kept));
    }

    /// 刚开的，`text`、`shots` 是写的第一句话、附的图：主机的那份到以前先照它们画，不写「正在读取」。
    pub fn opened(
        &mut self,
        agent: Program,
        text: &str,
        shots: Vec<attach::Shot>,
        cx: &mut Context<Self>,
    ) {
        self.fresh_shots = shots;
        if self.loaded {
            return self.dress_first();
        }
        let first = Snapshot::opening(agent, text, self.fresh_shots.len());
        self.state.apply(Event::Snapshot(Box::new(first)));
        self.dress_first();
        self.fresh = true;
        self.sync_list();
        cx.notify();
    }

    /// 新建对话附的图换了编号（主机收下了、进了记录）：接着画手上的，不重新取，中间不空着。
    fn dress_first(&mut self) {
        if self.fresh_shots.is_empty() {
            return;
        }
        let queued = self.state.info.queued.iter().find(|one| one.is_first());
        let said = (self.state.items.iter()).find_map(|item| match &item.body {
            Body::User { images, .. } => Some(images),
            _ => None,
        });
        let Some(images) = queued.map(|one| &one.shots).or(said) else {
            return;
        };
        if images.len() == self.fresh_shots.len() {
            for (image, shot) in images.iter().zip(&self.fresh_shots) {
                (self.pictures.entry(image.id.clone())).or_insert_with(|| Picture::Ready {
                    image: shot.image.clone(),
                    width: shot.width,
                    height: shot.height,
                });
            }
        }
        // 进了记录，编号不再换
        if queued.is_none() {
            self.fresh_shots.clear();
        }
    }

    /// 对着的程序；还不知道的是 [`Program::OTHER`]。
    pub fn agent(&self) -> Program {
        self.state.info.agent
    }

    /// 内容留在 [`recent`] 里的哪一份；外部对话的不留。
    fn recent_key(&self) -> Option<recent::Key> {
        self.talk.is_none().then(|| recent::Key {
            id: box_of(&self.id, &self.sub),
            archived: self.archived,
            dir: self.entry.path.clone(),
        })
    }

    /// 画着的是上次看到的，主机的那份还没到，等了一会儿了。
    fn syncing(&self) -> bool {
        !self.loaded
            && self.ended.is_none()
            && !self.state.items.is_empty()
            && (self.since).is_some_and(|since| since.elapsed() >= SYNC_AFTER)
    }

    /// 只读的这一段换到新的连接上（那台主机重新连上了）：没读到的重读，读到的留着。
    fn reconnected(&mut self, conn: Arc<Connection>, cx: &mut Context<Self>) {
        if Arc::ptr_eq(&conn, &self.conn) {
            return;
        }
        self.conn = conn;
        self.renewed = true;
        // 断线那一刻没取到的图再取
        (self.pictures).retain(|_, picture| !matches!(picture, Picture::Failed));
        self.renew_links(cx);
        if self.loaded && self.ended.is_none() {
            return self.find_again(cx);
        }
        self.loaded = false;
        self.ended = None;
        self.reread(cx);
        cx.notify();
    }

    /// 换过连接的重读最后一页，返回读不读；手上的留到读来。
    fn reread(&mut self, cx: &mut Context<Self>) -> bool {
        if self.follows() && self.renewed {
            self.renewed = false;
            self._watch = Self::subscribe(&self.conn, &self.id.term, &self.sub, true, cx);
            return true;
        }
        let Some(agent) = self.transcript.filter(|_| self.renewed) else {
            return false;
        };
        self.renewed = false;
        let (at, talk) = (
            (self.id.term.as_str(), self.sub.as_str()),
            self.talk.as_ref(),
        );
        let page = read_page(&self.conn, at, talk, true, 0, HISTORY_PAGE);
        self._watch = Self::load_transcript(page, agent, &self.entry.path, cx);
        true
    }

    /// 输入框里的字，看着子任务时是它的（界面测试核对用）。
    #[cfg(feature = "test-support")]
    pub fn typed(&self, cx: &App) -> String {
        if let Some(side) = &self.side {
            return side.view.read(cx).typed(cx);
        }
        self.input.read(cx).value().to_string()
    }

    /// 正在发送、回答确认：这时丢掉对话页会把正在做的停在半路。
    pub fn busy(&self, cx: &App) -> bool {
        let side = |side: &side::Side| side.view.read(cx).busy(cx);
        self.pending.is_some()
            || self.sending(cx)
            || self.answering.is_some()
            || self.side.as_ref().is_some_and(side)
    }

    /// 焦点在不在对话页里（输入框、选着的文字……）。
    pub fn contains_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx) || self.input.focus_handle(cx).is_focused(window)
    }

    // ---------- 收事件 ----------

    fn subscribe(
        conn: &Connection,
        term: &str,
        sub: &str,
        archived: bool,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let mut stream = conn.agent_watch(term, sub);
        cx.spawn(async move |this, cx| {
            while let Some(events) = stream.next().await {
                let alive = this.update(cx, |this, cx| match events {
                    Ok(events) => this.on_events(events, cx),
                    Err(err) => {
                        let err = format!("{err:#}");
                        log::info!("Chat subscription closed: {err}");
                        this.ended = Some(tf!("无法读取会话：{err}", err).into());
                        this.sync_list();
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
            this.update(cx, |this, cx| {
                // 归档推完整份就结束，不是断了
                if this.ended.is_none() && !archived {
                    this.ended = Some(tr("会话已结束或主机连接已断开。").into());
                }
                this.status_changed(cx);
                this.sync_list();
                cx.notify();
            })
            .ok();
        })
    }

    /// 程序自己存的对话的最后一页（`page`）当成整份放上；更早的往回翻时再取（[`Self::load_older`]）。
    fn load_transcript(page: Page, agent: Program, cwd: &str, cx: &mut Context<Self>) -> Task<()> {
        let cwd = cwd.to_string();
        cx.spawn(async move |this, cx| {
            let page = page.await;
            this.update(cx, |this, cx| {
                match page {
                    Ok(page) => {
                        let snapshot = Snapshot {
                            info: Info {
                                agent,
                                status: Status::Idle,
                                cwd,
                                ..Default::default()
                            },
                            items: page.items,
                            first: page.first,
                            ..Default::default()
                        };
                        this.on_events(vec![Event::Snapshot(Box::new(snapshot))], cx);
                    }
                    Err(err) => {
                        let err = format!("{err:#}");
                        log::info!("Could not load chat saved by the program: {err}");
                        this.loaded = true;
                        this.ended = Some(tf!("无法读取会话：{err}", err).into());
                    }
                }
                this.sync_list();
                this.find_again(cx);
                cx.notify();
            })
            .ok();
        })
    }

    fn on_events(&mut self, events: Vec<Event>, cx: &mut Context<Self>) {
        let work = self.state.info.work.clone();
        for event in events {
            if let Event::Snapshot(snapshot) = &event {
                if snapshot.now > 0 {
                    self.skew = snapshot.now as i64 - now_ms() as i64;
                }
                self.loaded = true;
                self.older_anchor = None;
                self.older = None;
            }
            self.state.apply(event);
        }
        self.dress_first();
        if self.state.info.work != work {
            self.rebase_links(cx);
        }
        // 刚发出去的已经出现在会话里（或者排上了队）：不再淡显
        if let Some(pending) = &self.pending {
            match (self.state.has_said(&pending.text), pending.until.is_some()) {
                (true, true) => self.pending = None,
                (true, false) => {
                    if let Some(pending) = &mut self.pending {
                        pending.seen = true;
                    }
                }
                _ => {}
            }
        }
        // 回答过的事不在了：选了的一起忘掉
        let asks: HashSet<&str> = self.state.asks.iter().map(|ask| ask.id.as_str()).collect();
        self.picks.retain(|id, _| asks.contains(id.as_str()));
        self.owns.retain(|(id, _), _| asks.contains(id.as_str()));
        // 正写着话时来的先收着：回车本来是发这句话的
        let known = |id: &str| self.tucked.contains(id) || self.asked_later.contains(id);
        let later: Vec<String> = (self.state.asks.iter().flat_map(Ask::later_ids))
            .map(str::to_string)
            .collect();
        if !later.iter().all(|id| known(id)) && self.has_draft(cx) {
            self.tucked.extend(later.iter().cloned());
        }
        self.tucked.retain(|id| later.contains(id));
        self.asked_later = later.into_iter().collect();
        let now = self.current_ask().map_or("", |ask| ask.id.as_str());
        if self.asked.0 != now {
            self.asked = (now.to_string(), Some(Instant::now()));
        }
        self.status_changed(cx);
        self.sync_list();
        self.recount_soon(cx);
        cx.notify();
    }

    /// 干活时每秒重画（秒数）；闲下来就停。
    fn status_changed(&mut self, cx: &mut Context<Self>) {
        // 主会话说完了，派出去的还在跑、在等别的会话回复：用时也要走
        let going = !self.state.info.subs.is_empty() || !self.state.info.awaits.is_empty();
        let busy = (self.live() || going) && self.ended.is_none();
        match (busy, self.tick.is_some()) {
            (true, false) => {
                self.tick = Some(cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor().timer(Duration::from_secs(1)).await;
                        let alive = this.update(cx, |this, cx| {
                            this.drop_stale_pending();
                            cx.notify();
                        });
                        if alive.is_err() {
                            break;
                        }
                    }
                }));
            }
            (false, true) => {
                self.tick = None;
                self.forget_missing_links();
            }
            _ => {}
        }
    }

    /// 程序在启动、在干活、在等人回答。
    fn live(&self) -> bool {
        self.state.info.status.busy()
    }

    /// 同 [`Self::live`]，还没起来的不算：没有一轮可停，说的话也不是插进去的。
    fn running(&self) -> bool {
        self.live() && self.state.info.status != Status::Starting
    }

    /// 最下面那一行：在启动、没起来、干活、等回答（三端一样，见 [`fr_front::chat::Activity`]）。
    fn activity(&self, cx: &App) -> Option<fr_front::chat::Activity> {
        if self.archived && !self.follows() {
            return None;
        }
        let inside = self.inside(cx);
        let now = fr_front::chat::activity_of(&self.state, self.host_now(), &inside, &self.ctx());
        now.map(|now| fr_front::chat::Activity {
            stop: now.stop && self.stops(),
            ..now
        })
    }

    /// 会话在哪种运行环境里（名字）；在主机上的是空的。
    fn inside(&self, cx: &App) -> String {
        let board = cx.try_global::<fr_term::term_board::BoardHandle>();
        (board.and_then(|board| board.0.read(cx).start_of(&self.id)))
            .and_then(|start| start.runner.as_ref())
            .and_then(|picked| {
                fr_front::runner::Runners::of(&self.conn.hello.machine).mark(Some(picked))
            })
            .map(|mark| mark.name)
            .unwrap_or_default()
    }

    /// 主机上现在的时刻（Unix 毫秒）。
    fn host_now(&self) -> u64 {
        (now_ms() as i64 + self.skew).max(0) as u64
    }

    fn drop_stale_pending(&mut self) {
        if self
            .pending
            .as_ref()
            .and_then(|pending| pending.until)
            .is_some_and(|until| Instant::now() >= until)
        {
            self.pending = None;
            self.sync_list();
        }
    }

    // ---------- 列表 ----------

    /// 列表里该有哪几行（按轮摆，见 [`model::blocks`]）。
    fn layout(&self) -> Layout {
        let items = &self.state.items;
        let mut out = Layout::default();
        if !self.loaded && items.is_empty() && !self.fresh {
            if self.ended.is_some() {
                out.rows.push(ListRow::Banner(Banner::Ended));
            } else {
                out.rows.push(ListRow::Banner(Banner::Loading));
            }
            return out;
        }
        if self.state.first > 0 {
            out.rows.push(ListRow::Older);
        }
        let open = !self.archived || self.follows();
        let live = self.live() && self.ended.is_none() && open;
        let asked_item = self.current_ask().map(|ask| ask.item.as_str());
        let asked = |step: &model::Step| {
            asked_item.is_some_and(|id| step.items().iter().any(|&at| items[at].id == id))
        };
        for block in model::blocks(items, live) {
            let turn = match block {
                model::Block::Plain(at) => {
                    out.rows.push(ListRow::Plain(at));
                    continue;
                }
                model::Block::Turn(turn) => turn,
            };
            let t = out.turns.len();
            if let Some(head) = turn.head {
                out.rows.push(ListRow::User(head));
            }
            let base = out.steps.len();
            out.steps.extend(turn.steps.iter().cloned());
            if turn.spread() {
                // 连着的几次工具调用合成一行（还在进行的只露最新的一步），点开才列出这一段
                let lives = model::live(items, &turn.steps);
                let last = (lives.len().checked_sub(1)).filter(|_| turn.end == model::End::Running);
                for (index, live) in lives.into_iter().enumerate() {
                    match live {
                        // 在等确认的那一步不另列一行：最下面「等待确认 · …」说了
                        model::Live::One(at) if asked(&out.steps[base + at]) => {}
                        model::Live::One(at) => {
                            out.rows.push(ListRow::Step(base + at, Role::Step));
                            let key = self.step_key(&out.steps[base + at]);
                            out.push_shots(items, &key, &[base + at]);
                        }
                        model::Live::Run(run) => {
                            if Some(index) == last {
                                out.active_run = Some(out.runs.len());
                            }
                            self.push_run(&mut out, run.into_iter().map(|at| base + at));
                            let run = out.runs.last().cloned().unwrap_or_default();
                            out.push_shots(items, &self.run_key(&out.steps, &run), &run);
                        }
                    }
                }
            } else {
                // 结束了：过程折成一行，计划和回答照常显示
                let has_steps = !turn.steps.is_empty();
                let has_body = !turn.kept.is_empty() || !turn.answer.is_empty();
                let fold = has_steps
                    || (has_body && matches!(turn.end, model::End::Done(_)))
                    || matches!(turn.end, model::End::Stopped(_) | model::End::Failed(_));
                if fold {
                    out.rows.push(ListRow::Fold(t));
                }
                let key = self.fold_key(&turn);
                if has_steps && self.is_open(&key, turn.fresh) {
                    for line in model::unfolded(items, &turn.steps) {
                        match line {
                            model::Live::One(at) => {
                                out.rows.push(ListRow::Step(base + at, Role::Inner));
                            }
                            model::Live::Run(run) => {
                                self.push_run(&mut out, run.into_iter().map(|at| base + at));
                            }
                        }
                    }
                }
                let steps: Vec<usize> = (base..base + turn.steps.len()).collect();
                out.push_shots(items, &self.turn_key(&turn, "fold"), &steps);
                out.rows.extend(
                    turn.kept
                        .iter()
                        .chain(&turn.answer)
                        .map(|&at| ListRow::Answer(at)),
                );
            }
            if model::has_changes(items, &turn.edits) {
                out.rows.push(ListRow::Changes(t));
            }
            // 结束了的一轮都有，没有回答的只是没有复制
            if !model::end_label(&turn, 0).is_empty() || said(items, &turn).is_some() {
                out.rows.push(ListRow::End(t));
            }
            out.turns.push(turn);
        }
        if open {
            out.rows
                .extend((0..self.state.info.queued.len()).map(ListRow::Queued));
            if self.pending.is_some() {
                out.rows.push(ListRow::Pending);
            }
        }
        // 只看的读不出来时写原因，读到了一些的不写
        if self.ended.is_some() && (!self.archived || items.is_empty()) {
            out.rows.push(ListRow::Banner(Banner::Ended));
        } else if open && (live || self.state.info.status.stuck().is_some()) {
            out.rows.push(ListRow::Working);
        } else if self.archived && items.is_empty() {
            out.rows.push(ListRow::Banner(Banner::Empty));
        }
        out
    }

    /// 连着的几次工具调用（`run`：[`Layout::steps`] 里的位置）合成的一行，点开了的后面跟着各步。
    fn push_run(&self, out: &mut Layout, run: impl Iterator<Item = usize>) {
        let run: Vec<usize> = run.collect();
        out.rows.push(ListRow::Run(out.runs.len()));
        if self.is_open(&self.run_key(&out.steps, &run), false) {
            (out.rows).extend(run.iter().map(|&at| ListRow::Step(at, Role::Inner)));
        }
        out.runs.push(run);
    }

    /// 现算的行（折叠行、改动、最下面那一行）的 key：它那一轮第一条的编号加上后缀。点开、收起也按它记。
    fn turn_key(&self, turn: &model::Turn, tail: &str) -> String {
        let first = turn
            .first()
            .map_or("", |at| self.state.items[at].id.as_str());
        format!("{first}~{tail}")
    }

    /// 过程折成的那一行的 key。先展开着的（[`model::Turn::fresh`]）另用一个：收起过它，和以后折起来时点没点开无关。
    fn fold_key(&self, turn: &model::Turn) -> String {
        self.turn_key(turn, if turn.fresh { "shut" } else { "fold" })
    }

    fn step_key(&self, step: &model::Step) -> String {
        let id = &self.state.items[step.first()].id;
        match step {
            model::Step::One(_) => id.clone(),
            model::Step::Reads(_) => format!("{id}~reads"),
            model::Step::Edits(_) => format!("{id}~edits"),
        }
    }

    fn run_key(&self, steps: &[model::Step], run: &[usize]) -> String {
        let first = run
            .first()
            .map_or("", |&at| self.state.items[steps[at].first()].id.as_str());
        format!("{first}~run")
    }

    /// 一行的 key 和 sig：key 一样、sig 也一样的行不用重新量高度（高度会变的才算进 sig）。
    fn row_key(&self, row: ListRow) -> (String, u64) {
        let hash = |value: &dyn Fn(&mut DefaultHasher)| {
            let mut hasher = DefaultHasher::new();
            value(&mut hasher);
            hasher.finish()
        };
        let items = &self.state.items;
        let item_sigs = |list: &[usize], h: &mut DefaultHasher| {
            for &at in list {
                model::sig(&items[at]).hash(h);
            }
        };
        let step_sigs = |list: &[usize], h: &mut DefaultHasher| {
            for &at in list {
                item_sigs(self.layout.steps[at].items(), h);
            }
        };
        match row {
            ListRow::Older => (
                "~older".into(),
                hash(&|h| (self.state.first, self.older.is_some()).hash(h)),
            ),
            ListRow::Plain(at) | ListRow::User(at) | ListRow::Answer(at) => {
                let item = &items[at];
                (item.id.clone(), hash(&|h| model::sig(item).hash(h)))
            }
            ListRow::Step(at, role) => {
                let step = &self.layout.steps[at];
                let key = self.step_key(step);
                let open = self.is_open(&key, false);
                let waiting = self.waiting_in(step.items()).is_some();
                let sig = hash(&|h| {
                    item_sigs(step.items(), h);
                    (role, open, waiting).hash(h);
                    // 点开着的改动里每个文件开没开
                    for index in 0..step.items().len() {
                        self.is_open(&format!("{key}/{index}"), false).hash(h);
                    }
                });
                (key, sig)
            }
            ListRow::Fold(t) => {
                let turn = &self.layout.turns[t];
                let key = self.fold_key(turn);
                let sig = hash(&|h| {
                    turn.end.hash(h);
                    self.is_open(&key, turn.fresh).hash(h);
                });
                (key, sig)
            }
            ListRow::Run(r) => {
                let run = &self.layout.runs[r];
                let key = self.run_key(&self.layout.steps, run);
                let sig = hash(&|h| {
                    step_sigs(run, h);
                    (self.layout.active_run == Some(r), self.is_open(&key, false)).hash(h);
                });
                (key, sig)
            }
            ListRow::Shots(at) => {
                let (key, images) = &self.layout.shots[at];
                (key.clone(), images.len() as u64)
            }
            ListRow::End(t) => {
                let turn = &self.layout.turns[t];
                (self.turn_key(turn, "end"), 0)
            }
            ListRow::Changes(t) => {
                let turn = &self.layout.turns[t];
                let key = self.turn_key(turn, "chg");
                let sig = hash(&|h| {
                    item_sigs(&turn.edits, h);
                    self.is_open(&key, false).hash(h);
                    for index in 0..64 {
                        self.is_open(&format!("{key}/{index}"), false).hash(h);
                    }
                });
                (key, sig)
            }
            ListRow::Queued(at) => {
                let queued = &self.state.info.queued[at];
                (
                    format!("~q{}", queued.id),
                    hash(&|h| (queued.text.len(), queued.images, queued.shots.len()).hash(h)),
                )
            }
            ListRow::Pending => {
                let pending = self.pending.as_ref();
                let sig = hash(&|h| pending.map(|p| (p.text.len(), p.images.len())).hash(h));
                ("~pending".into(), sig)
            }
            // 没起来的下面还有几行小字和按钮
            ListRow::Working => {
                let info = &self.state.info;
                let failed = info.status.stuck().is_some() && info.wait.is_none();
                let note = failed.then_some(&info.error);
                let starting = info.status == Status::Starting;
                ("~working".into(), hash(&|h| (note, starting).hash(h)))
            }
            ListRow::Banner(banner) => ("~banner".into(), hash(&|h| banner.hash(h))),
        }
    }

    /// 让列表跟上：只换变了的那一段（新的几乎都加在最后；点开、收起一轮时在中间）。
    fn sync_list(&mut self) {
        self.layout = self.layout();
        let keys: Vec<(String, u64)> = self
            .layout
            .rows
            .iter()
            .map(|row| self.row_key(*row))
            .collect();
        let (old, new) = (self.shown.len(), keys.len());
        let head = self
            .shown
            .iter()
            .zip(&keys)
            .take_while(|(old, new)| old == new)
            .count();
        let tail = self.shown[head..]
            .iter()
            .rev()
            .zip(keys[head..].iter().rev())
            .take_while(|(old, new)| old == new)
            .count();
        if head < old || head < new {
            self.list.splice(head..old - tail, new - head - tail);
        }
        self.shown = keys;
        // 取更早的以前最上面那一行：取回来以后滚到它，不跳回顶上
        if self.older.is_none()
            && let Some(anchor) = self.older_anchor.take()
            && let Some(at) = self.shown.iter().position(|(key, _)| *key == anchor)
        {
            self.list.scroll_to(ListOffset {
                item_ix: at,
                offset_in_item: px(0.),
            });
        }
    }

    /// 这一行点开着没有（`default` 是默认的样子）。
    fn is_open(&self, key: &str, default: bool) -> bool {
        default != self.toggled.contains(key)
    }

    /// 点开、收起：`key` 是一行的 key，或者一行里面的一块（`行的 key/几`，改动里的一个文件）。
    fn toggle(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.toggled.remove(key) {
            self.toggled.insert(key.to_string());
        }
        // 点开不是来了新内容：停在原处，不跟着滚到最下面（滚回最下面以后照旧跟着）
        self.list.pause_following_tail();
        self.sync_list();
        cx.notify();
    }

    /// 「显示更早的对话」、查找时往前读：再取 `limit` 条，接在最前面。
    fn load_older(&mut self, limit: usize, cx: &mut Context<Self>) {
        if self.older.is_some() || self.state.first == 0 {
            return;
        }
        self.older_anchor = self
            .shown
            .iter()
            .find(|(key, _)| key != "~older")
            .map(|(key, _)| key.clone());
        let first = self.state.first;
        let saved = self.transcript.is_some();
        let call = read_page(
            &self.conn,
            (&self.id.term, &self.sub),
            self.talk.as_ref(),
            saved,
            first,
            limit,
        );
        self.older = Some(cx.spawn(async move |this, cx| {
            let result = call.await;
            this.update(cx, |this, cx| {
                this.older = None;
                let read = result.is_ok();
                match result {
                    // 这期间整份重推过（重连）：对不上就不接
                    Ok(history) if this.state.first == first => {
                        let mut items = history.items;
                        items.append(&mut this.state.items);
                        this.state.items = items;
                        this.state.first = history.first;
                    }
                    Ok(_) => this.older_anchor = None,
                    Err(_) if this.reread(cx) => return,
                    Err(err) => {
                        this.older_anchor = None;
                        this.notice =
                            Some(tf!("无法读取更早的对话：{err}", err = format!("{err:#}")).into());
                    }
                }
                this.sync_list();
                this.older_done(read, cx);
                cx.notify();
            })
            .ok();
        }));
        self.sync_list();
        cx.notify();
    }

    /// 复制一轮的回答（`key` 是它复制按钮的 key）。
    fn copy_answer(&mut self, t: usize, cx: &mut Context<Self>) {
        let Some(turn) = self.layout.turns.get(t) else {
            return;
        };
        let text = turn
            .answer
            .iter()
            .filter_map(|&at| match &self.state.items[at].body {
                Body::Assistant { text } => Some(text.trim()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        if text.is_empty() {
            return;
        }
        let key = self.turn_key(turn, "end");
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied = Some(key);
        self.copy_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            this.update(cx, |this, cx| {
                this.copied = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    // ---------- 要回答的事 ----------

    /// 在等确认、等回答的那件事（第一件）。
    fn current_ask(&self) -> Option<&Ask> {
        if (self.archived && !self.follows()) || self.ended.is_some() {
            return None;
        }
        (self.state.asks.first()).filter(|ask| !self.is_tucked(ask))
    }

    /// 收起来了的那件（[`Self::tucked`]）。
    pub(super) fn tucked_ask(&self) -> Option<&Ask> {
        if (self.archived && !self.follows()) || self.ended.is_some() {
            return None;
        }
        (self.state.asks.iter()).find(|ask| self.is_tucked(ask))
    }

    fn is_tucked(&self, ask: &Ask) -> bool {
        ask.later && ask.later_ids().all(|id| self.tucked.contains(id))
    }

    /// 收起程序没停下来等的提问，或者再打开。
    pub(super) fn tuck(&mut self, away: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.tucked = match away {
            true => self.asked_later.clone(),
            false => HashSet::new(),
        };
        let now = self.current_ask().map_or("", |ask| ask.id.as_str());
        self.asked = (now.to_string(), None);
        self.notice = None;
        self.sync_placeholder(window, cx);
        self.focus_input(window, cx);
        cx.notify();
    }

    /// 确认刚出现、刚收起：这时的点击、回车本来是给原来在那里的「发送」「停止」「批准」的，不算。
    fn early(&self) -> bool {
        let wait = match cfg!(feature = "test-support") {
            true => Duration::ZERO,
            false => ASK_SETTLE,
        };
        self.asked.1.is_some_and(|at| at.elapsed() < wait)
    }

    /// 写过程里各步、确认框用的（[`model::Ctx`]）。
    pub(super) fn ctx(&self) -> model::Ctx<'_> {
        model::Ctx {
            items: &self.state.items,
            cwd: self.cwd(),
            asked: self.current_ask().map_or("", |ask| ask.item.as_str()),
        }
    }

    /// 这几条里在等确认的那一条（过程里它那一行写「等待确认」）。
    fn waiting_in(&self, list: &[usize]) -> Option<usize> {
        self.ctx().waiting_in(list)
    }

    /// 回答一件事：选了 `choice`（批准、拒绝……），`message` 是附的话，`answers` 是提问的答案。
    fn answer(
        &mut self,
        ask: &str,
        choice: &str,
        message: String,
        answers: Vec<Vec<String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 输入框里用掉的字：附的话，或提问里自己写的答案（[`Self::submit_answers`] 记下的）
        let typed = (self.typed_answer.take()).unwrap_or_else(|| message.clone());
        if self.answering.as_deref() == Some(ask) || self.early() {
            return;
        }
        log::info!("Chat: answering {ask} with {choice}");
        self.answering = Some(ask.to_string());
        self.notice = None;
        let call = self.conn.agent_answer(&Answer {
            id: self.id.term.clone(),
            ask: ask.to_string(),
            choice: choice.to_string(),
            message,
            answers,
            ..Answer::default()
        });
        // 用掉的字从输入框里拿走：回答失败再放回去
        if !typed.is_empty() {
            self.input
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        let (key, from) = (self.draft.clone(), window.window_handle());
        cx.spawn(async move |this, cx| {
            let result = call.await;
            let why =
                (result.as_ref().err()).map(|err| tf!("回答失败：{err}", err = format!("{err:#}")));
            let told = this.update(cx, |this, cx| {
                this.answering = None;
                if let (Err(err), Some(why)) = (&result, &why) {
                    this.failed(why.clone(), err);
                }
                cx.notify();
            });
            // 自己写的答案放回输入框，对话页换掉了也照样
            let Some(why) = why else { return };
            let swap = (result.as_ref().err()).is_some_and(fr_core::agent::swappable);
            cx.update(|cx| {
                if !typed.is_empty() {
                    let back = Back {
                        text: typed,
                        drafts: Vec::new(),
                        noted: None,
                        why: (why.clone().into(), swap),
                    };
                    put_back(&key, back, from, cx);
                }
                if told.is_err() {
                    tell(&key, why, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// 照着终端画面按键、输入文字：一下一下照先后写。
    fn touch(&mut self, keys: Vec<String>, text: String, cx: &mut Context<Self>) {
        if self.pad.is_none() {
            return;
        }
        self.touches.push((keys, text));
        if self.touching.is_some() {
            return;
        }
        self.touching = Some(cx.spawn(async move |this, cx| {
            loop {
                let next = this.update(cx, |this, _| {
                    let ask = this.pad.as_ref().map(|(ask, _)| ask.clone());
                    let (Some(ask), false) = (ask, this.touches.is_empty()) else {
                        this.touches.clear();
                        this.touching = None;
                        return None;
                    };
                    let (keys, text) = this.touches.remove(0);
                    Some(this.conn.agent_answer(&Answer {
                        id: this.id.term.clone(),
                        ask,
                        keys,
                        text,
                        ..Answer::default()
                    }))
                });
                let Ok(Some(call)) = next else { return };
                if let Err(err) = call.await {
                    this.update(cx, |this, cx| {
                        this.touches.clear();
                        this.failed(tf!("回答失败：{err}", err = format!("{err:#}")), &err);
                        cx.notify();
                    })
                    .ok();
                }
            }
        }));
    }

    /// 操作没做成：输入框上面写一句。
    fn failed(&mut self, text: String, err: &anyhow::Error) {
        self.notice = Some(text.into());
        self.notice_swap = fr_core::agent::swappable(err);
    }

    /// 停下这一轮。
    fn stop(&mut self, cx: &mut Context<Self>) {
        if self.early() {
            return;
        }
        log::info!("Chat: stop");
        let call = self.conn.agent_stop(&agent::Stop {
            id: self.id.term.clone(),
            sub: self.sub.clone(),
        });
        cx.spawn(async move |this, cx| {
            if let Err(err) = call.await {
                this.update(cx, |this, cx| {
                    this.failed(tf!("停止失败：{err}", err = format!("{err:#}")), &err);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// 排着队的话马上交给程序。
    fn push_queued(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.pushing, true) {
            return;
        }
        log::info!("Chat: send now");
        let call = self.conn.agent_push(&self.id.term);
        cx.spawn(async move |this, cx| {
            let done = call.await;
            this.update(cx, |this, cx| {
                this.pushing = false;
                if let Err(err) = done {
                    this.failed(tf!("发送失败：{err}", err = format!("{err:#}")), &err);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// 「重置后继续」：先改上，没改成的变回去。
    fn set_go_on(&mut self, on: bool, cx: &mut Context<Self>) {
        let flip = |this: &mut Self, on: bool| {
            if let Some(rest) = &mut this.state.info.rest {
                rest.on = on;
            }
        };
        log::info!("Chat: continue after quota reset: {on}");
        flip(self, on);
        let call = self.conn.agent_go_on(&self.id.term, on);
        cx.spawn(async move |this, cx| {
            if let Err(err) = call.await {
                this.update(cx, |this, cx| {
                    flip(this, !on);
                    this.failed(tf!("设置失败：{err}", err = format!("{err:#}")), &err);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
        cx.notify();
    }

    /// 换模型、思考深度、模式、速度档（空着的不换）。
    fn set(&mut self, set: Set, cx: &mut Context<Self>) {
        log::info!(
            "Chat: switching to {:?} {:?} {:?} {:?}",
            set.model,
            set.effort,
            set.mode,
            set.tier
        );
        let call = self.conn.agent_set(&Set {
            id: self.id.term.clone(),
            ..set
        });
        cx.spawn(async move |this, cx| {
            if let Err(err) = call.await {
                this.update(cx, |this, cx| {
                    this.failed(tf!("更换失败：{err}", err = format!("{err:#}")), &err);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// 不再等代理：程序不启动，算没起来（第一句话留在对话里，能「重新启动」）。
    fn cancel_wait(&mut self, cx: &mut Context<Self>) {
        log::info!("Chat: stopped waiting for agent");
        let call = self.conn.cancel_launch(&self.id.term);
        self.told(call, |err| tf!("取消失败：{err}", err), cx);
    }

    /// 没起来的再启动一次，第一句话没交成的再交一次。
    fn restart(&mut self, cx: &mut Context<Self>) {
        log::info!("Chat: restart and resend");
        let call = self.conn.agent_restart(&self.id.term);
        self.told(call, |err| err, cx);
    }

    /// 等主机办完，没办成的写在输入框上面。
    fn told(
        &mut self,
        call: impl Future<Output = anyhow::Result<()>> + 'static,
        text: fn(String) -> String,
        cx: &mut Context<Self>,
    ) {
        self.notice = None;
        cx.spawn(async move |this, cx| {
            if let Err(err) = call.await {
                this.update(cx, |this, cx| {
                    this.failed(text(format!("{err:#}")), &err);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
        cx.notify();
    }

    // ---------- 发消息 ----------

    /// 输入框里有字或者附了东西。
    fn has_draft(&self, cx: &App) -> bool {
        !self.drafts.read(cx).0.is_empty() || !self.input.read(cx).value().trim().is_empty()
    }

    /// 按了 Enter、点了发送：弹着确认时是拒绝并说明，弹着提问时是提交答案，别的发出去。
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.writes(cx) {
            return;
        }
        if let Some(ask) = self.current_ask().cloned() {
            if self.early() {
                return;
            }
            match &ask.kind {
                AskKind::Question { .. } if self.answers_typed(&ask) => {
                    return self.submit_answers(&ask, window, cx);
                }
                // 没停下来等的，写的字又不是回答：照常发消息
                AskKind::Question { .. } => {}
                // 让人选一样的（登录、打开链接）：输入框照常发消息
                AskKind::Approve { custom: true, .. } => {}
                AskKind::Approve { choices, .. } | AskKind::Plan { choices, .. } => {
                    let text = self.input.read(cx).value().trim().to_string();
                    if text.is_empty() {
                        return;
                    }
                    let deny = choices
                        .iter()
                        .find(|choice| choice.kind == agent::ChoiceKind::Deny)
                        .map(|choice| choice.id.clone());
                    if let Some(deny) = deny {
                        self.answer(&ask.id, &deny, text, Vec::new(), window, cx);
                    }
                    return;
                }
                AskKind::Unknown => {}
            }
        }
        if !self.has_draft(cx) || !self.says() {
            return;
        }
        let text = self.input.read(cx).value().trim().to_string();
        let commands = self.sub.is_empty();
        if commands
            && (self.ask_aside(&text, window, cx)
                || self.resume_past(&text, window, cx)
                || self.run_command(&text, window, cx))
        {
            return;
        }
        if self.sending(cx) {
            self.notice = Some(tr("请等待上一条消息发送完成").into());
            self.notice_swap = false;
            return cx.notify();
        }
        let drafts = self.drafts.update(cx, |drafts, cx| {
            cx.notify();
            std::mem::take(&mut drafts.0)
        });
        let noted = (cx.default_global::<Noted>().0).remove(&self.draft);
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.menu.hide();
        self.notice = None;
        self.send_message(text, drafts, noted, window, cx);
    }

    /// 输入框里打的是恢复会话的命令（`/resume`）：不发给程序，清掉，请会话页弹框。不是的、带着附件的返回
    /// false。
    fn resume_past(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let query = fr_front::past::command(self.state.info.agent, text)
            .filter(|_| self.conn.can(fr_core::protocol::CAP_SIDE))
            .filter(|_| self.drafts.read(cx).0.is_empty());
        let Some(query) = query else {
            return false;
        };
        (self.input).update(cx, |input, cx| input.set_value("", window, cx));
        self.menu.hide();
        self.notice = None;
        cx.emit(ChatEvent::Resume { query });
        cx.notify();
        true
    }

    /// 输入框里打的是插件的命令：不发给程序，交给插件；做成了清掉这一条，没成的留着。不是的返回 false。
    fn run_command(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let own = &self.state.caps.commands;
        let slashed = fr_core::offers::slashed(&self.conn.hello.machine, text, own);
        let (Some((slash, rest)), Some(app)) = (slashed, fr_ui::hooks::app(cx)) else {
            return false;
        };
        self.menu.hide();
        self.notice = None;
        if !self.commanding.insert(text.to_string()) {
            return true;
        }
        let target = fr_core::plugins::Target {
            kind: "input".to_string(),
            session: self.id.term.clone(),
            text: rest,
            ..Default::default()
        };
        let (this, input, typed) = (cx.weak_entity(), self.input.clone(), text.to_string());
        let then = move |done: bool, window: &mut Window, cx: &mut App| {
            this.update(cx, |this, _| this.commanding.remove(&typed))
                .ok();
            if done && input.read(cx).value().trim() == typed {
                input.update(cx, |input, cx| input.set_value("", window, cx));
            }
        };
        let machine = self.id.machine.clone();
        fr_ui::plugin_commands::run(&app, &machine, slash.offer, target, window, cx, then);
        cx.notify();
        true
    }

    /// 输入框里填着几条批注（[`fill`]）。
    fn noted(&self, cx: &App) -> Option<usize> {
        let noted = cx.try_global::<Noted>()?;
        noted.0.get(&self.draft).map(|(_, ids)| ids.len())
    }

    /// 发一句话（和附的图片、文件）。没发成的放回输入框。来自批注（`noted`）的发成了删掉批注。
    fn send_message(
        &mut self,
        text: String,
        drafts: Vec<Draft>,
        noted: Option<NotedFill>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        log::info!(
            "Chat: sending message ({} characters, {} attachments)",
            text.chars().count(),
            drafts.len()
        );
        self.pending = Some(Pending {
            text: text.clone(),
            images: drafts.iter().filter_map(|d| d.preview.clone()).collect(),
            until: None,
            seen: false,
        });
        let sees = match cx.try_global::<fr_term::term_board::BoardHandle>() {
            Some(board) => board.0.read(cx).sees(&self.id),
            None => attach::Sees::of(self.id.machine.is_empty(), None, ""),
        };
        let (conn, id, sub) = (self.conn.clone(), self.id.term.clone(), self.sub.clone());
        let items = attach::attachments(&drafts);
        let kept = drafts;
        let (key, from) = (self.draft.clone(), window.window_handle());
        (cx.default_global::<Sending>().0).insert(key.clone());
        cx.spawn_in(window, async move |this, cx| {
            let prepared = cx
                .background_spawn(async move { attach::prepare(items, &sees) })
                .await;
            let (mut swap, mut held) = (false, false);
            let sent: Result<(), String> = async {
                let prepared = prepared?;
                let mut paths = prepared.paths;
                if !prepared.uploads.is_empty() {
                    paths.extend(attach::upload(conn.clone(), prepared.uploads).await?);
                }
                let text = attach::with_paths(&text, &paths);
                // 主机收到的是拼上了文件路径的：拿它认会话里出现的那一句
                this.update(cx, |this, _| {
                    if let Some(pending) = &mut this.pending {
                        pending.text = text.clone();
                    }
                })
                .ok();
                let send = agent::Send {
                    id,
                    sub,
                    text,
                    images: prepared.images,
                };
                conn.agent_send(&send).await.map_err(|err| {
                    swap = agent::swappable(&err);
                    held = agent::held(&err);
                    format!("{err:#}")
                })
            }
            .await;
            // 键盘被终端里的框占着：那张卡片已经说明了
            let why = |err: &str| -> SharedString {
                match held {
                    true => tr("消息未发送").into(),
                    false => tf!("发送失败：{err}", err).into(),
                }
            };
            // 会话上记着的先收，不要窗口：发着的时候窗口可能关了
            let app: &mut AsyncApp = cx;
            app.update(|cx| {
                (cx.default_global::<Sending>().0).remove(&key);
                let err = match &sent {
                    Ok(()) => {
                        if let Some((entry, ids)) = noted {
                            fr_ui::notes::remove(&entry, &ids, cx);
                        }
                        return;
                    }
                    Err(err) => err,
                };
                log::info!("Chat: send failed: {err}");
                let back = Back {
                    text,
                    drafts: kept,
                    noted,
                    why: (why(err), swap),
                };
                put_back(&key, back, from, cx);
            });
            let told = this.update(cx, |this, cx| {
                match &sent {
                    Ok(()) => match this.pending.as_mut() {
                        Some(pending) if pending.seen => this.pending = None,
                        Some(pending) => {
                            pending.until = Some(Instant::now() + PENDING_MAX);
                            // 到时候还没出现就不再淡显：不靠干活时的每秒重画（这一轮可能早就完了）
                            cx.spawn(async move |this, cx| {
                                cx.background_executor().timer(PENDING_MAX).await;
                                this.update(cx, |this, cx| {
                                    this.drop_stale_pending();
                                    cx.notify();
                                })
                                .ok();
                            })
                            .detach();
                        }
                        None => {}
                    },
                    Err(err) => {
                        this.pending = None;
                        this.notice = Some(why(err));
                        this.notice_swap = swap;
                    }
                }
                this.sync_list();
                cx.notify();
            });
            if let (Err(_), Err(err)) = (told, &sent) {
                let app: &mut AsyncApp = cx;
                app.update(|cx| tell(&key, tf!("发送失败：{err}", err), cx));
            }
        })
        .detach();
        self.sync_list();
        cx.notify();
    }

    /// 这个会话有话正在发（[`Sending`]）。
    pub(super) fn sending(&self, cx: &App) -> bool {
        cx.try_global::<Sending>()
            .is_some_and(|sending| sending.0.contains(&self.draft))
    }

    /// 输入框里的字是给提问 `ask` 的。程序没停下来等的不是：照常发消息。
    pub(super) fn answers_typed(&self, ask: &Ask) -> bool {
        matches!(ask.kind, AskKind::Question { .. }) && !ask.later
    }

    /// 点了提问卡片里的「提交」。
    pub(super) fn submit_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ask) = self.current_ask().cloned() {
            self.submit_answers(&ask, window, cx);
        }
    }

    /// 提交提问的答案（[`asked::said`]）；还差什么的写出来，差自己写的那一题光标放过去。
    fn submit_answers(&mut self, ask: &Ask, window: &mut Window, cx: &mut Context<Self>) {
        let AskKind::Question { questions } = &ask.kind else {
            return;
        };
        let typed = self.input.read(cx).value().trim().to_string();
        let picks = self.picks.get(&ask.id).cloned().unwrap_or_default();
        let picks: Vec<AskPick> = (questions.iter().enumerate())
            .map(|(q, question)| {
                let picked = picks.get(q).cloned().unwrap_or_default();
                let own = self.owns.get(&(ask.id.clone(), q));
                AskPick {
                    other: picked.contains(&None),
                    open: question.options.is_empty(),
                    labels: picked.into_iter().flatten().collect(),
                    own: own.map_or(String::new(), |(own, _)| own.read(cx).value().to_string()),
                }
            })
            .collect();
        let said = asked::said(&picks, &typed, ask.later);
        if !said.why.is_empty() {
            self.notice = Some(said.why.into());
            if let Some(at) = said.at {
                self.focus_own(&ask.id, at as usize, window, cx);
            }
            return cx.notify();
        }
        if said.used {
            self.typed_answer = Some(typed);
        }
        let ask_id = ask.id.clone();
        self.answer(&ask_id, "", String::new(), said.answers, window, cx);
    }

    /// 第 `q` 题自己写的那个输入框；没有的建好。
    pub(super) fn own_input(
        &mut self,
        ask: &str,
        q: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextareaState> {
        let key = (ask.to_string(), q);
        if let Some((input, _)) = self.owns.get(&key) {
            return input.clone();
        }
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .submit_on_enter(true)
                .auto_grow(1, 6)
                .placeholder(tr("输入答案"))
        });
        let heard =
            cx.subscribe_in(
                &input,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { shift: false, .. } => this.submit_picked(window, cx),
                    InputEvent::Change => {
                        this.notice = None;
                        cx.notify();
                    }
                    _ => {}
                },
            );
        self.owns.insert(key, (input.clone(), heard));
        input
    }

    /// 光标放到第 `q` 题自己写的那里，画出来以后滚到看得见。
    fn focus_own(&mut self, ask: &str, q: usize, window: &mut Window, cx: &mut Context<Self>) {
        let last = match self.current_ask().map(|ask| &ask.kind) {
            Some(AskKind::Question { questions }) => q + 1 == questions.len(),
            _ => false,
        };
        let input = self.own_input(ask, q, window, cx);
        input.update(cx, |input, cx| input.focus(window, cx));
        match last {
            true => self.asks_scroll.scroll_to_bottom(),
            false => self.asks_scroll.scroll_to_item(q),
        }
    }

    /// 跳过提问（不回答，程序按拒绝处理）。
    fn skip_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ask) = self.current_ask().cloned() else {
            return;
        };
        // 没停下来等的，跳过不带话：输入框里的留着
        let message = match ask.later {
            true => String::new(),
            false => self.input.read(cx).value().trim().to_string(),
        };
        self.answer(&ask.id, "", message, Vec::new(), window, cx);
    }

    /// 提问里点了一个选项：单选的换成它，多选的勾上、去掉。`option` 是 None 的是「其他」。
    fn pick_option(
        &mut self,
        question: usize,
        option: Option<String>,
        multi: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ask) = self.current_ask() else {
            return;
        };
        let count = match &ask.kind {
            AskKind::Question { questions } => questions.len(),
            _ => return,
        };
        let id = ask.id.clone();
        let picks = self.picks.entry(id.clone()).or_default();
        picks.resize(count, Vec::new());
        let list = &mut picks[question];
        match (multi, list.iter().position(|pick| *pick == option)) {
            (true, Some(at)) => drop(list.remove(at)),
            (true, None) => list.push(option.clone()),
            (false, _) => *list = vec![option.clone()],
        }
        // 选了「其他」：在它下面写
        let writes = option.is_none() && list.contains(&None);
        self.notice = None;
        if writes {
            self.focus_own(&id, question, window, cx);
        }
        cx.notify();
    }

    // ---------- 输入框 ----------

    fn focus_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    /// 焦点在别处（选着回复里的文字）时打字：转到输入框接着打，这个字也不丢。
    fn type_elsewhere(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mods = &event.keystroke.modifiers;
        if mods.control || mods.alt || mods.platform || mods.function || !self.writes(cx) {
            return;
        }
        let Some(text) = event
            .keystroke
            .key_char
            .clone()
            .filter(|text| !text.is_empty() && !text.chars().any(char::is_control))
        else {
            return;
        };
        if self.input.focus_handle(cx).is_focused(window) || self.zoom.is_some() {
            return;
        }
        // 在查找框里、提问的答案里打的
        let owns = |(own, _): &(Entity<TextareaState>, Subscription)| {
            own.focus_handle(cx).is_focused(window)
        };
        if self.in_find(window, cx) || self.owns.values().any(owns) {
            return;
        }
        cx.stop_propagation();
        self.input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.insert(text, window, cx);
        });
        cx.notify();
    }

    /// 输入框里现在的存盘（[`kept`]）。
    fn keep_draft(&mut self, cx: &mut Context<Self>) {
        if self.keeps() {
            self.composer().keep(&self.draft, cx);
        }
    }

    fn composer(&self) -> Composer {
        Composer {
            input: self.input.clone(),
            drafts: self.drafts.clone(),
        }
    }

    /// 对话页丢掉时：没发出去的留着给这个会话下次的对话页，空着的去掉。只看的不动（见 [`Composers`]）。
    fn park_composer(&mut self, cx: &mut App) {
        if !self.keeps() {
            return;
        }
        // 正在发的也留着：没发成的要放回这个输入框
        let keep = self.has_draft(cx) || self.sending(cx);
        let composer = self.composer();
        let composers = &mut cx.default_global::<Composers>().0;
        match keep {
            true => drop(composers.insert(self.draft.clone(), composer)),
            false => drop(composers.remove(&self.draft)),
        }
    }

    fn add_attachments(
        &mut self,
        items: Vec<fr_term::terminal::Attachment>,
        cx: &mut Context<Self>,
    ) {
        if items.is_empty() || !self.says() {
            return;
        }
        let added = items.into_iter().map(|item| Draft::new(item, cx));
        let added: Vec<Draft> = added.collect();
        self.drafts.update(cx, |drafts, cx| {
            drafts.0.extend(added);
            cx.notify();
        });
        self.notice = None;
        cx.notify();
    }

    fn add_files(&mut self, paths: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        let items = paths
            .into_iter()
            .map(fr_term::terminal::Attachment::File)
            .collect();
        self.add_attachments(items, cx);
    }

    /// 点了回形针：选文件，附到输入框里。
    pub fn pick_files(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            this.update(cx, |this, cx| this.add_files(paths, cx)).ok();
        })
        .detach();
    }

    /// 在输入框里粘贴：剪贴板里有图片、文件就附上（有字的话字照样贴进输入框）。返回粘贴是不是已经
    /// 处理完了（没有字要贴）。
    fn paste(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) -> bool {
        let files = attach::from_clipboard(item);
        if files.is_empty() {
            return false;
        }
        self.add_attachments(files, cx);
        !attach::has_text(item)
    }

    fn remove_draft(&mut self, at: usize, cx: &mut Context<Self>) {
        self.drafts.update(cx, |drafts, cx| {
            if at < drafts.0.len() {
                drafts.0.remove(at);
                cx.notify();
            }
        });
        cx.notify();
    }

    // ---------- 图片 ----------

    /// 会话里的一张图：取回来了给图和大小；还在取、取不到是 None（第一次问到时开始取）。
    fn picture(
        &mut self,
        image: &AgentImage,
        cx: &mut Context<Self>,
    ) -> Option<(KeptImage, u32, u32)> {
        let key = image.id.clone();
        self.picture_tick += 1;
        self.picture_used.insert(key.clone(), self.picture_tick);
        match self.pictures.get(&key) {
            Some(Picture::Ready {
                image,
                width,
                height,
            }) => return Some((image.clone(), *width, *height)),
            Some(_) => return None,
            None => {}
        }
        let fetching = self
            .pictures
            .values()
            .filter(|picture| matches!(picture, Picture::Loading))
            .count();
        // 取的图太多时先不取，有一张取完会重画，那时再来
        if fetching >= PICTURE_FETCHING {
            return None;
        }
        self.pictures.insert(key.clone(), Picture::Loading);
        let fetch =
            (self.conn).agent_image(&self.id.term, &self.sub, &image.id, self.talk.as_ref());
        cx.spawn(async move |this, cx| {
            let decoded = match fetch.await {
                Ok((mime, bytes)) => {
                    cx.background_executor()
                        .spawn(async move { decode(&mime, bytes) })
                        .await
                }
                Err(err) => {
                    log::info!("Chat: could not load image: {err:#}");
                    None
                }
            };
            this.update(cx, |this, cx| {
                let picture = match decoded {
                    Some((image, width, height)) => Picture::Ready {
                        image: KeptImage::new(image, cx),
                        width,
                        height,
                    },
                    None => Picture::Failed,
                };
                this.pictures.insert(key.clone(), picture);
                this.evict_pictures(&key);
                cx.notify();
            })
            .ok();
        })
        .detach();
        None
    }

    /// 留着的图超过张数或像素上限，就丢最久没画的（`keep` 是刚取回来的，不丢）。
    fn evict_pictures(&mut self, keep: &str) {
        let size = |picture: &Picture| match picture {
            Picture::Ready { width, height, .. } => Some(u64::from(*width) * u64::from(*height)),
            _ => None,
        };
        loop {
            let ready: Vec<(String, u64)> = self
                .pictures
                .iter()
                .filter_map(|(key, picture)| Some((key.clone(), size(picture)?)))
                .collect();
            let pixels: u64 = ready.iter().map(|(_, pixels)| pixels).sum();
            if ready.len() <= PICTURE_KEEP && pixels <= PICTURE_PIXELS {
                return;
            }
            let oldest = ready
                .iter()
                .filter(|(key, _)| key != keep)
                .min_by_key(|(key, _)| self.picture_used.get(key).copied().unwrap_or(0));
            let Some((key, _)) = oldest.cloned() else {
                return;
            };
            self.pictures.remove(&key);
            self.picture_used.remove(&key);
        }
    }

    fn show_image(&mut self, image: KeptImage, cx: &mut Context<Self>) {
        self.zoom = Some(Zoom::One(image));
        cx.notify();
    }

    /// 看着大图时换到前一张、后一张；到头了不动。
    fn turn_zoom(&mut self, forward: bool, cx: &mut Context<Self>) {
        if let Some(Zoom::Among(images, at)) = &mut self.zoom {
            *at = match forward {
                true => (*at + 1).min(images.len() - 1),
                false => at.saturating_sub(1),
            };
            cx.notify();
        }
    }

    // ---------- 链接 ----------

    /// 会话开在这台电脑上。
    fn local(&self) -> bool {
        self.id.machine.is_empty()
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

/// 取回来的图：认格式、量大小。
fn decode(mime: &str, bytes: Vec<u8>) -> Option<(Image, u32, u32)> {
    if bytes.len() > PICTURE_MAX_BYTES {
        return None;
    }
    let format = fr_ui::images::image_format(mime, &bytes)?;
    let (width, height) = image::ImageReader::new(std::io::Cursor::new(&bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()?;
    if u64::from(width) * u64::from(height) > PICTURE_MAX_PIXELS {
        return None;
    }
    // 完整解一遍确认是好图（只读尺寸会把坏图当成已就绪）；这里在后台线程，解出来的丢掉
    image::ImageReader::new(std::io::Cursor::new(&bytes))
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    Some((Image::from_bytes(format, bytes), width, height))
}
