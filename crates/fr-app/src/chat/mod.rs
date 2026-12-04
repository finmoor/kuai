//! Claude Code 的对话视图（试验功能：设置 → 终端 → 试验功能，设计见 `docs/design/chat-view/`）。
//!
//! 会话页、仓库终端页里跑着 Claude Code 的终端，顶栏右侧「对话 / 终端」切过来就是这里（两页共用的
//! 见 [`host`]）。Claude Code 照常在终端里跑（交互界面、用户自己的订阅），这里读它写在主机上的会话记录
//! 画成对话，输入照旧送进终端：
//!
//! - 记录由 kuaid 读、精简后推过来（协议 20 的 `chat_watch`，格式见 [`fr_core::chat`]），排成一行行、
//!   按「轮」分见 [`model`]，画见 [`render`]。图片按位置另取（`chat_image`）。
//! - 确认框、正在处理的秒数、输入框在不在，从终端画面上认（[`fr_core::term_text`]）。
//! - 发消息：文字按括号粘贴，隔一下再单独发回车；附的图走终端现有的「传到主机、贴路径」
//!   （[`TerminalView::send`]），等 Claude Code 把路径认成 `[Image #N]` 再贴字。确认框的按钮发数字键；
//!   弹着确认框时在输入框里发的话就是拒绝并说明：先发 Esc（拒绝并打断），再把它当一条消息发。干活时
//!   的停止按钮发 Esc。
//!
//! 终端的画面（[`TerminalView`]）一直在：看对话时只是不画它，它照样收输出，切回去马上是最新的。

mod host;
mod model;
mod render;

pub use host::{ChatSlot, available, set_showing_chat, showing_chat, toggle};

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use fr_channel::Connection;
use fr_core::chat::{ChatImage, ChatPush};
use fr_core::i18n::tr;
use fr_core::term_text::{self, Prompt, Spinner};
use fr_core::tf;
use futures::StreamExt as _;
use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::*;

use crate::term_board::TermId;
use crate::terminal::{Attachment, Pasted, TerminalView};

/// 终端有新输出时，屏幕最多隔这么久读一次
const SCREEN_EVERY: Duration = Duration::from_millis(120);
/// 发了图以后等 Claude Code 认出来（输入框里多了「[Image #」）最多等这么久
const IMAGE_WAIT: Duration = Duration::from_secs(4);
/// 贴完字隔这么久再按回车：和粘贴挨得太近，Claude Code 会把回车当成粘贴的一部分
const ENTER_DELAY: Duration = Duration::from_millis(80);
/// 拒绝并说明：按了 Esc 以后等确认框消失最多等这么久，再发说明
const REJECT_WAIT: Duration = Duration::from_secs(3);
/// 刚发出去的消息最多淡显这么久（排着队的、没发成的）
const PENDING_MAX: Duration = Duration::from_secs(180);
/// 点过确认框的选项以后，这么久内同一个框不再接受点击（双击）
const ANSWER_GUARD: Duration = Duration::from_millis(1500);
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
/// 换权限模式时每按一下 Shift+Tab 等这么久再看状态行
const MODE_STEP: Duration = Duration::from_millis(350);

/// 试验功能的提示关掉了：这次运行里不再显示
static HINT_CLOSED: AtomicBool = AtomicBool::new(false);

/// 对话视图要外面（会话页、仓库终端页）做的事。
pub enum ChatEvent {
    /// 点了「切换到终端」
    ShowTerminal,
}

/// 从终端画面上认出来的。
#[derive(Debug, Default, Clone, PartialEq)]
struct Screen {
    prompt: Option<Prompt>,
    spinner: Option<Spinner>,
    /// 输入框里的字；没有输入框是 None
    input: Option<String>,
    /// 输入框里打的字（不含淡色的占位提示）
    typed: String,
    /// 屏幕上一个字也没有（刚接上，还原屏幕的输出还没到）：这时看不出有没有输入框
    blank: bool,
    /// 状态行上的权限模式（[`term_text::claude_mode`]）；看不到输入框时是 None
    mode: Option<&'static str>,
    /// 开头那几行写的模型、状态行上的思考深度（[`term_text::claude_model`]、`claude_effort`）
    model: Option<String>,
    effort: Option<&'static str>,
}

impl Screen {
    /// 输入框里有几张图（Claude Code 把贴进去的图片路径换成 `[Image #N]`）。
    fn image_marks(&self) -> usize {
        self.input
            .as_deref()
            .map_or(0, |text| text.matches("[Image #").count())
    }
}

/// 确认框的指纹（问话、选项、框里的字）：按钮带着画它时的指纹，点的时候和屏幕上现在的核对。
pub(crate) fn prompt_id(prompt: &Prompt) -> u64 {
    let mut hasher = DefaultHasher::new();
    prompt.question.hash(&mut hasher);
    for option in &prompt.options {
        (option.key, &option.label).hash(&mut hasher);
    }
    prompt.head.hash(&mut hasher);
    prompt.body.hash(&mut hasher);
    hasher.finish()
}

/// 放回输入框：原来的字在前，输入框里现在有字就接在后面。
fn join_text(text: String, now: &str) -> String {
    if now.trim().is_empty() {
        text
    } else {
        format!("{text}\n{now}")
    }
}

/// 要和下一条消息一起发的图片、文件。
#[derive(Clone)]
struct Draft {
    attachment: Attachment,
    name: SharedString,
    /// 图片的预览；不是图片是 None
    preview: Option<ImageSource>,
}

/// 输入框下面附着的图片、文件。
#[derive(Default)]
struct Drafts(Vec<Draft>);

/// 一个终端的对话视图里还没发出去的：输入框（连同里面的字、光标）和附上的图片、文件。
#[derive(Clone)]
struct Composer {
    input: Entity<TextareaState>,
    drafts: Entity<Drafts>,
    /// 发送途中视图被丢掉，没发出去的文字：新的对话视图建好时放回输入框
    restore: Option<String>,
}

/// 正在发的这一条（发送途中视图被丢掉或中止时放回输入框）。
struct InFlight {
    text: String,
    drafts: Vec<Draft>,
}

/// 各终端的 [`Composer`]。对话视图只给显示着的那个终端建，切到别的终端、别的页，或者切回终端画面时
/// 就丢掉，回来再建：没发出去的字和图放在这里，重建的对话视图接着用同一份。空着的在对话视图丢掉时
/// 去掉（[`ChatView::park_composer`]）。
#[derive(Default)]
struct Composers(HashMap<TermId, Composer>);

impl Global for Composers {}

/// 在对话视图里选过的思考深度（按终端记）：Claude Code 不在屏幕、记录里写出来，只能记自己发过的
/// `/effort`。
#[derive(Default)]
struct Efforts(HashMap<TermId, String>);

impl Global for Efforts {}

/// 输入框的占位字是哪一句。
#[derive(Clone, Copy, PartialEq)]
enum Hint {
    Message,
    /// 弹着确认框：写原因再发送就是拒绝
    Reject,
}

/// 发出去了、记录里还没出现的消息。
struct Pending {
    text: String,
    images: Vec<ImageSource>,
    at: Instant,
    /// 发的时候 Claude Code 正忙着：排在它的队里，这一轮完了才发
    queued: bool,
}

/// 取回来的一张图。
enum Picture {
    Loading,
    Ready {
        image: Arc<Image>,
        width: u32,
        height: u32,
    },
    Failed,
}

/// 列表里的一行：记录里的（[`model::Item`]）摆在一轮的哪里，或者按一轮、状态、屏幕现算的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ListRow {
    /// 最上面：版本、模型、模式、目录，试验功能的提示
    Head,
    /// 打开时只读了最近一段：「显示更早的对话」
    Older,
    /// `shown()` 里的一行
    Item {
        at: usize,
        role: Role,
    },
    /// 结束了的一轮折起来的过程：用时、几步（`turns` 里第几轮）
    Fold(usize),
    /// 进行中的一轮里连着的几次工具调用（`runs` 里第几段）：只露最新的一步
    Run(usize),
    /// 回答下面的复制
    Copy(usize),
    /// 这一轮改了的文件
    Changes(usize),
    /// 刚发出去的消息
    Pending,
    /// 正在处理
    Working,
    Banner(Banner),
}

/// 记录里的一行在一轮里的位置：决定上面空多少、缩不缩进。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Role {
    /// 带起一轮的：用户的消息、命令、后台任务的通知
    Head,
    /// 不属于哪一轮的：压缩、回顾
    Plain,
    /// 进行中的一轮的过程
    Step,
    /// 点开的过程（折起来的一轮、连着的几步）：缩进，左边一道竖线
    Inner,
    /// 最后的回答、计划
    Answer,
}

/// 列表该有的一行行，和画它们要用的（[`ChatView::sync_list`] 存下）。
struct Layout {
    rows: Vec<ListRow>,
    turns: Vec<model::Turn>,
    runs: Vec<Vec<usize>>,
    active_run: Option<usize>,
    waiting: Option<model::Call>,
}

/// 现算的行（折叠行、复制、改动、连着的几步）的 key：它那一轮（那一段）第一行的 key 加上后缀。点开、
/// 收起也按它记。
fn derived_key(items: &[model::Item], first: Option<usize>, tail: &str) -> String {
    let first = first.map_or("", |at| items[at].key.as_str());
    format!("{first}~{tail}")
}

/// 对话里显示不了、要说一声的情况。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Banner {
    /// 打开时已有的记录还没读完
    Loading,
    /// 终端里没有在跑的 Claude Code（没起、退出了、停在信任目录的询问上）
    NoSession,
    /// 新会话，还没有记录
    Empty,
    /// 终端里有要在终端里操作的界面（`/model` 这类菜单、认不出的确认框）
    Menu,
    /// 读不了了：终端关了、连接断了
    Ended,
    /// 归档里没有对话记录
    Missing,
}

pub struct ChatView {
    /// 哪个终端（没发出去的字和图按它存，见 [`Composers`]）
    id: TermId,
    /// 看的是归档（`id.term` 是 `archive:` 开头的）：只能看，没有输入框、确认框
    archived: bool,
    terminal: Entity<TerminalView>,
    conn: Arc<Connection>,
    /// 收到的条目和排好的一行行（`shown()`）
    chat: model::Chat,
    /// 列表现在的一行行，和每行的 key、sig（按它算 `splice`）
    rows: Vec<ListRow>,
    shown: Vec<(String, u64)>,
    list: ListState,
    /// 现在的一轮轮、进行中那一轮里连着的几段（`rows` 里的 `Fold`、`Run` 这些指着它们）
    turns: Vec<model::Turn>,
    runs: Vec<Vec<usize>>,
    /// 进行中那一轮最后一段：只露最新的一步；之前的几段写做了什么
    active_run: Option<usize>,
    /// 正在等确认的那次工具调用（确认框显示着时）：过程里它那一行写「等待确认」
    confirm_call: Option<model::Call>,
    /// 输入框和附上的图片、文件：这个终端的对话视图重建时接着用（见 [`Composers`]）
    input: Entity<TextareaState>,
    drafts: Entity<Drafts>,
    /// 输入框现在的占位字是哪一句；还没设过是 None
    placeholder: Option<Hint>,
    /// 正在按 Shift+Tab 换权限模式
    mode_task: Option<Task<()>>,
    /// 终端面板开着时焦点在这一页上（按键转给终端）：面板关了还给输入框
    panel_focus: bool,
    /// 模型弹层里展开着模式那一块
    modes_open: bool,
    /// 刚点了复制的那一轮（复制按钮的 key），和到时把它换回去的
    copied: Option<String>,
    copy_task: Option<Task<()>>,
    pictures: HashMap<(u64, u32), Picture>,
    /// 每张图最近一次要画的序号（淘汰最久没看的）和下一个序号
    picture_used: HashMap<(u64, u32), u64>,
    picture_tick: u64,
    /// 换了会话加一：之前起的取图结果不要了
    generation: u64,
    /// 点开、收起过的行（按 key），和默认的相反
    toggled: HashSet<String>,
    screen: Screen,
    pending: Option<Pending>,
    /// 到时清掉淡显的消息（闲着时没有别的计时）
    pending_task: Option<Task<()>>,
    sending: Option<Task<()>>,
    in_flight: Option<InFlight>,
    /// 刚点过的确认框指纹和时间：短时间内同一个框不再接受点击（双击）
    answered: Option<(u64, Instant)>,
    /// 输入框上面的一句话：发不了的原因、上传失败
    notice: Option<SharedString>,
    /// 正看着的大图
    zoom: Option<Arc<Image>>,
    /// 读不了对话了
    ended: Option<SharedString>,
    /// 从什么时候开始忙的（屏幕上认不出秒数时用）
    busy_since: Option<Instant>,
    screen_task: Option<Task<()>>,
    /// 忙着时每秒重画一次（秒数）
    tick: Option<Task<()>>,
    /// 上一帧按什么字号、字体排的（[`crate::fonts::chat_scale`] 的位、界面字号、字体）：变了要重新
    /// 量每一行多高
    font_mark: (u32, Pixels, Option<SharedString>),
    /// 整个对话视图的焦点：看焦点在不在对话视图里、接住选着文字时打的字。点在不拿焦点的地方时
    /// 根节点按下鼠标就把焦点给输入框（见 render）；别的途径落到这里也马上转给输入框
    focus: FocusHandle,
    _watch: Task<()>,
    /// 点了「显示更早的对话」、整份重读时，原来最上面那一行的 key：读完滚到它
    older_anchor: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ChatEvent> for ChatView {}

impl Focusable for ChatView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl ChatView {
    /// 对话视图接着终端 `id`（经 `conn`）；`terminal` 是会话页里它的画面，往里输入、读屏幕都经它。
    /// 这个终端之前的对话视图里没发出去的字和图接着用。
    pub fn new(
        terminal: Entity<TerminalView>,
        conn: Arc<Connection>,
        id: &TermId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let saved = cx
            .try_global::<Composers>()
            .and_then(|composers| composers.0.get(id).cloned());
        let Composer {
            input,
            drafts,
            restore,
        } = match saved {
            Some(composer) => composer,
            None => {
                let composer = Composer {
                    input: cx.new(|cx| {
                        TextareaState::new(window, cx)
                            .placeholder(tr("输入消息，/ 查看命令"))
                            .submit_on_enter(true)
                            .auto_grow(2, 10)
                    }),
                    drafts: cx.new(|_| Drafts::default()),
                    restore: None,
                };
                cx.default_global::<Composers>()
                    .0
                    .insert(id.clone(), composer.clone());
                composer
            }
        };
        if let Some(text) = restore {
            let text = join_text(text, &input.read(cx).value());
            input.update(cx, |input, cx| input.set_value(text, window, cx));
            if let Some(composer) = cx.default_global::<Composers>().0.get_mut(id) {
                composer.restore = None;
            }
        }
        cx.on_release(|this, cx| this.park_composer(cx)).detach();
        let focus = cx.focus_handle();
        let subscriptions = vec![
            cx.on_focus(&focus, window, |this, window, cx| {
                this.focus_input(window, cx)
            }),
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                match event {
                    InputEvent::PressEnter { shift: false, .. } => this.submit(window, cx),
                    // 发送按钮跟着有没有字变
                    InputEvent::Change => cx.notify(),
                    _ => {}
                }
            }),
            // 终端有新输出：看一眼屏幕（确认框、转圈的那一行、输入框）
            cx.observe(&terminal, |this, _, cx| this.screen_changed(cx)),
        ];
        let archived = id.term.starts_with(fr_core::protocol::ARCHIVE_TERM);
        let watch = Self::subscribe(&conn, &id.term, archived, true, cx);
        let list = ListState::new(0, ListAlignment::Top, px(800.));
        list.set_follow_mode(FollowMode::Tail);
        let mut view = Self {
            id: id.clone(),
            archived,
            terminal,
            conn,
            chat: model::Chat::default(),
            rows: Vec::new(),
            shown: Vec::new(),
            list,
            turns: Vec::new(),
            runs: Vec::new(),
            active_run: None,
            confirm_call: None,
            input,
            drafts,
            placeholder: None,
            mode_task: None,
            panel_focus: false,
            modes_open: false,
            copied: None,
            copy_task: None,
            pictures: HashMap::new(),
            picture_used: HashMap::new(),
            picture_tick: 0,
            generation: 0,
            toggled: HashSet::new(),
            screen: Screen::default(),
            pending: None,
            pending_task: None,
            sending: None,
            in_flight: None,
            answered: None,
            notice: None,
            zoom: None,
            ended: None,
            busy_since: None,
            screen_task: None,
            tick: None,
            font_mark: (0, px(0.), None),
            focus,
            _watch: watch,
            older_anchor: None,
            _subscriptions: subscriptions,
        };
        view.read_screen(cx);
        view.sync_list();
        view
    }

    // ---------- 收记录 ----------

    /// 订阅终端 `term` 的对话记录。`tail`：打开时已有的只要最后一段（很长的会话整份有十几 MB）。
    fn subscribe(
        conn: &Connection,
        term: &str,
        archived: bool,
        tail: bool,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let mut stream = conn.chat_watch(term, tail);
        cx.spawn(async move |this, cx| {
            while let Some(item) = stream.next().await {
                let alive = this.update(cx, |this, cx| match item {
                    Ok(push) => this.on_push(push, cx),
                    Err(err) => {
                        let err = format!("{err:#}");
                        log::info!("对话视图：读不了对话：{err}");
                        this.ended = Some(tf!("无法读取对话：{err}", err).into());
                        this.sync_list();
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
            this.update(cx, |this, cx| {
                // 归档读完了就结束，不是读不了
                if this.ended.is_none() && !archived {
                    this.ended = Some(tr("终端已关闭或主机连接已断开。").into());
                }
                this.sync_list();
                cx.notify();
            })
            .ok();
        })
    }

    /// 「显示更早的对话」：不带 `tail` 再订阅一次，整份重读；读完滚到原来最上面那一行。
    fn load_all(&mut self, cx: &mut Context<Self>) {
        self.older_anchor = self
            .rows
            .iter()
            .find(|row| matches!(row, ListRow::Item { .. } | ListRow::Fold(_)))
            .map(|row| self.row_key(*row).0);
        self._watch = Self::subscribe(&self.conn, &self.id.term, self.archived, false, cx);
        cx.notify();
    }

    fn on_push(&mut self, push: ChatPush, cx: &mut Context<Self>) {
        let before = self.chat.session.as_ref().map(|s| s.id.clone());
        let applied = self.chat.apply(push);
        if applied.reset {
            // 换了会话（/clear）：旧会话里发出去的消息不再挂在新会话底下
            let after = self.chat.session.as_ref().map(|s| s.id.as_str());
            if before.is_some() && before.as_deref() != after {
                self.pending = None;
                self.pending_task = None;
            }
            self.pictures.clear();
            self.picture_used.clear();
            self.generation += 1;
            self.toggled.clear();
            self.shown.clear();
            self.list.reset(0);
        }
        if applied.user {
            self.pending = None;
        }
        // 打开时已有的记录读完以前不排（那时只显示「正在读取」）：很长的记录分几十块推来，每块都排
        // 一遍太慢。换了会话时排好的跟着清掉了
        if (applied.entries || applied.loaded) && self.chat.loaded {
            self.chat.relayout();
        }
        if applied.status {
            self.status_changed(cx);
        }
        self.sync_list();
        if applied.loaded
            && let Some(anchor) = self.older_anchor.take()
            && let Some(at) = self.shown.iter().position(|(key, _)| *key == anchor)
        {
            // 刚换进来的行还没量过高度，`scroll_to_reveal_item` 算不出位置：直接让它当最上面一行
            self.list.scroll_to(ListOffset {
                item_ix: at,
                offset_in_item: px(0.),
            });
        }
        cx.notify();
    }

    fn status_changed(&mut self, cx: &mut Context<Self>) {
        let busy = self.chat.status == "busy";
        match (busy, self.busy_since.is_some()) {
            (true, false) => {
                self.busy_since = Some(Instant::now());
                self.tick = Some(cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor().timer(Duration::from_secs(1)).await;
                        let alive = this.update(cx, |this, cx| {
                            this.read_screen(cx);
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
                self.busy_since = None;
                self.tick = None;
            }
            _ => {}
        }
        // 状态变了，屏幕多半也变了
        self.read_screen(cx);
    }

    /// 发出去很久还没出现在记录里的消息不再淡显（没发成，或者用户在终端里删掉了）。
    fn drop_stale_pending(&mut self) {
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.at.elapsed() >= PENDING_MAX)
        {
            self.pending = None;
            self.sync_list();
        }
    }

    // ---------- 读屏幕 ----------

    fn screen_changed(&mut self, cx: &mut Context<Self>) {
        if self.screen_task.is_some() {
            return;
        }
        self.screen_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SCREEN_EVERY).await;
            this.update(cx, |this, cx| {
                this.screen_task = None;
                this.read_screen(cx);
            })
            .ok();
        }));
    }

    fn read_screen(&mut self, cx: &mut Context<Self>) {
        let rows = self.terminal.read(cx).screen_rows();
        let screen = Screen {
            prompt: term_text::claude_prompt(&rows),
            spinner: term_text::claude_spinner(&rows),
            input: term_text::claude_input_text(&rows),
            typed: term_text::claude_input_typed(&rows).unwrap_or_default(),
            blank: rows.iter().all(|row| row.text.trim().is_empty()),
            mode: term_text::claude_mode(&rows),
            model: term_text::claude_model(&rows),
            effort: term_text::claude_effort(&rows),
        };
        if screen != self.screen {
            // 列表只看确认框、输入框在不在、屏幕空不空；转圈的秒数、token 数、输入框里的字变了只要重画，
            // 不重排整段历史
            let relayout = screen.prompt != self.screen.prompt
                || screen.input.is_some() != self.screen.input.is_some()
                || screen.blank != self.screen.blank;
            self.screen = screen;
            if relayout {
                self.sync_list();
            }
            cx.notify();
        }
    }

    // ---------- 列表 ----------

    /// 终端里弹着确认框、认得出来：确认固定在输入框上方，输入框里发的话就是拒绝并说明。
    fn confirm_visible(&self) -> bool {
        !self.archived
            && self.ended.is_none()
            && self.chat.loaded
            && self.chat.session.is_some()
            && self.chat.status == "waiting"
            && self.screen.prompt.is_some()
    }

    /// 列表里该有哪几行（按「轮」摆，见 [`model::blocks`]）。
    fn layout(&self) -> Layout {
        let banner = self.banner();
        let waiting = (banner.is_none() && self.confirm_visible())
            .then(|| self.chat.waiting_call())
            .flatten()
            // 记录里推断的调用要和屏幕上的确认框对得上才按它画，否则照屏幕画
            .filter(|call| {
                self.screen
                    .prompt
                    .as_ref()
                    .is_some_and(|prompt| model::call_matches(call, prompt))
            });
        let live = matches!(self.chat.status.as_str(), "busy" | "waiting");
        let items = self.chat.shown();
        let mut out = Layout {
            rows: vec![ListRow::Head],
            turns: Vec::new(),
            runs: Vec::new(),
            active_run: None,
            waiting,
        };
        if self.chat.loaded && self.chat.older > 0 && self.older_anchor.is_none() {
            out.rows.push(ListRow::Older);
        }
        let blocks = match self.chat.loaded {
            true => model::blocks(items, live),
            false => Vec::new(),
        };
        for block in blocks {
            let turn = match block {
                model::Block::Plain(at) => {
                    out.rows.push(ListRow::Item {
                        at,
                        role: Role::Plain,
                    });
                    continue;
                }
                model::Block::Turn(turn) => turn,
            };
            let t = out.turns.len();
            if let Some(head) = turn.head {
                out.rows.push(ListRow::Item {
                    at: head,
                    role: Role::Head,
                });
            }
            if turn.end == model::End::Running {
                // 连着的几次工具调用只露最新的一步，点开才列出这一段
                let steps = model::live_steps(items, &turn.steps);
                let last = steps.len().checked_sub(1);
                for (index, step) in steps.into_iter().enumerate() {
                    match step {
                        model::Live::One(at) => out.rows.push(ListRow::Item {
                            at,
                            role: Role::Step,
                        }),
                        model::Live::Run(run) => {
                            let r = out.runs.len();
                            if Some(index) == last {
                                out.active_run = Some(r);
                            }
                            out.rows.push(ListRow::Run(r));
                            let key = derived_key(items, run.first().copied(), "run");
                            if self.is_open(&key, false) {
                                out.rows.extend(run.iter().map(|&at| ListRow::Item {
                                    at,
                                    role: Role::Inner,
                                }));
                            }
                            out.runs.push(run);
                        }
                    }
                }
            } else {
                // 结束了：过程折成一行，计划和回答照常显示
                let (plans, folded): (Vec<usize>, Vec<usize>) =
                    turn.steps.iter().partition(|&&at| items[at].row.is_plan());
                let body = !plans.is_empty() || !turn.answer.is_empty();
                let fold = !folded.is_empty()
                    || (body && matches!(turn.end, model::End::Done(Some(_))))
                    || matches!(turn.end, model::End::Interrupted | model::End::Rejected);
                if fold {
                    out.rows.push(ListRow::Fold(t));
                }
                let key = derived_key(items, turn.first(), "fold");
                if !folded.is_empty() && self.is_open(&key, false) {
                    out.rows.extend(folded.iter().map(|&at| ListRow::Item {
                        at,
                        role: Role::Inner,
                    }));
                }
                out.rows
                    .extend(plans.iter().chain(&turn.answer).map(|&at| ListRow::Item {
                        at,
                        role: Role::Answer,
                    }));
                if turn
                    .answer
                    .iter()
                    .any(|&at| matches!(items[at].row, model::Row::Text { .. }))
                {
                    out.rows.push(ListRow::Copy(t));
                }
                if model::has_changes(items, &turn.steps) {
                    out.rows.push(ListRow::Changes(t));
                }
            }
            out.turns.push(turn);
        }
        if self.pending.is_some() {
            out.rows.push(ListRow::Pending);
        }
        // 终端面板照搬在输入框上方（见 `render_panel`），不在列表里
        if let Some(banner) = banner.filter(|banner| *banner != Banner::Menu) {
            out.rows.push(ListRow::Banner(banner));
        } else if self.chat.status == "busy" && banner.is_none() {
            out.rows.push(ListRow::Working);
        }
        out
    }

    /// 要说一声的情况（见 [`Banner`]）。
    fn banner(&self) -> Option<Banner> {
        if self.ended.is_some() {
            return Some(Banner::Ended);
        }
        if !self.chat.loaded {
            return Some(Banner::Loading);
        }
        let Some(session) = &self.chat.session else {
            return Some(match self.archived {
                true => Banner::Missing,
                false => Banner::NoSession,
            });
        };
        if self.archived {
            return self.chat.shown().is_empty().then_some(Banner::Empty);
        }
        let status = self.chat.status.as_str();
        let answering = status == "waiting" && self.screen.prompt.is_some();
        if self.screen.input.is_none() && !self.screen.blank && status != "busy" && !answering {
            return Some(Banner::Menu);
        }
        if !session.found && self.chat.shown().is_empty() && self.pending.is_none() {
            return Some(Banner::Empty);
        }
        None
    }

    /// 一行的 key 和 sig：key 一样、sig 也一样的行不用重新量高度（每一帧照样重画，字、图标变了不用
    /// 管它；高度会变的才算进 sig）。
    fn row_key(&self, row: ListRow) -> (String, u64) {
        let hash = |value: &dyn Fn(&mut DefaultHasher)| {
            let mut hasher = DefaultHasher::new();
            value(&mut hasher);
            hasher.finish()
        };
        let items = self.chat.shown();
        let sigs = |rows: &[usize], h: &mut DefaultHasher| {
            for &at in rows {
                items[at].sig.hash(h);
            }
        };
        match row {
            // 只画试验功能的提示：模型、模式不算进来，换了模型这一行不变，列表不整段重换、不跳回顶上
            ListRow::Head => (
                "~head".into(),
                hash(&|h| HINT_CLOSED.load(Ordering::Relaxed).hash(h)),
            ),
            ListRow::Older => ("~older".into(), u64::from(self.chat.older)),
            // 同一行换了位置（一轮结束时最后那段话从过程变成回答）：上面空的不一样，要重新量
            ListRow::Item { at, role } => {
                let item = &items[at];
                (item.key.clone(), hash(&|h| (item.sig, role).hash(h)))
            }
            ListRow::Fold(t) => {
                let turn = &self.turns[t];
                let key = derived_key(items, turn.first(), "fold");
                let sig = hash(&|h| {
                    (turn.end, model::step_count(items, &turn.steps)).hash(h);
                    self.is_open(&key, false).hash(h);
                });
                (key, sig)
            }
            ListRow::Run(r) => {
                let run = &self.runs[r];
                let sig = hash(&|h| {
                    sigs(run, h);
                    (self.active_run == Some(r)).hash(h);
                });
                (derived_key(items, run.first().copied(), "run"), sig)
            }
            ListRow::Copy(t) => {
                let turn = &self.turns[t];
                let sig = hash(&|h| sigs(&turn.answer, h));
                (derived_key(items, turn.first(), "copy"), sig)
            }
            ListRow::Changes(t) => {
                let turn = &self.turns[t];
                let sig = hash(&|h| sigs(&turn.steps, h));
                (derived_key(items, turn.first(), "chg"), sig)
            }
            ListRow::Pending => {
                let pending = self.pending.as_ref();
                let sig = hash(&|h| pending.map(|p| (&p.text, p.images.len(), p.queued)).hash(h));
                ("~pending".into(), sig)
            }
            ListRow::Working => ("~working".into(), 0),
            ListRow::Banner(banner) => ("~banner".into(), hash(&|h| banner.hash(h))),
        }
    }

    /// 让列表跟上：只换变了的那一段（新的几乎都加在最后；点开、收起一轮时在中间）。
    fn sync_list(&mut self) {
        let layout = self.layout();
        self.rows = layout.rows;
        self.turns = layout.turns;
        self.runs = layout.runs;
        self.active_run = layout.active_run;
        self.confirm_call = layout.waiting;
        let keys: Vec<(String, u64)> = self.rows.iter().map(|row| self.row_key(*row)).collect();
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
        // 一行里面点开的：那一行高了，重新量
        let owner = self.shown.iter().position(|(shown, _)| {
            key == shown
                || key
                    .strip_prefix(shown.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
        });
        if let Some(at) = owner {
            self.list.remeasure_items(at..at + 1);
        }
        cx.notify();
    }

    /// 复制一轮的回答（`key` 是它复制按钮的 key）。
    fn copy_answer(&mut self, key: &str, cx: &mut Context<Self>) {
        let items = self.chat.shown();
        let Some(turn) = self
            .turns
            .iter()
            .find(|turn| derived_key(items, turn.first(), "copy") == key)
        else {
            return;
        };
        let text = turn
            .answer
            .iter()
            .filter_map(|&at| match &items[at].row {
                model::Row::Text { text } => Some(text.trim()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        if text.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied = Some(key.to_string());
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

    // ---------- 图片 ----------

    /// 记录里的一张图：取回来了给图和大小；还在取、取不到是 None（第一次问到时开始取）。
    fn picture(
        &mut self,
        image: &ChatImage,
        cx: &mut Context<Self>,
    ) -> Option<(Arc<Image>, u32, u32)> {
        let key = (image.at, image.index);
        self.picture_tick += 1;
        self.picture_used.insert(key, self.picture_tick);
        match self.pictures.get(&key) {
            Some(Picture::Ready {
                image,
                width,
                height,
            }) => return Some((image.clone(), *width, *height)),
            Some(_) => return None,
            None => {}
        }
        let session = self.chat.session.as_ref()?.id.clone();
        let fetching = self
            .pictures
            .values()
            .filter(|picture| matches!(picture, Picture::Loading))
            .count();
        // 取的图太多时先不取，有一张取完会重画，那时再来
        if fetching >= PICTURE_FETCHING {
            return None;
        }
        self.pictures.insert(key, Picture::Loading);
        let fetch = self.conn.chat_image(&session, image.at, image.index);
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let decoded = match fetch.await {
                Ok((media, bytes)) => {
                    cx.background_executor()
                        .spawn(async move { decode(&media, bytes) })
                        .await
                }
                Err(err) => {
                    log::info!("对话视图：取不到图片：{err:#}");
                    None
                }
            };
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                let picture = match decoded {
                    Some((image, width, height)) => Picture::Ready {
                        image,
                        width,
                        height,
                    },
                    None => Picture::Failed,
                };
                this.pictures.insert(key, picture);
                this.evict_pictures(key);
                cx.notify();
            })
            .ok();
        })
        .detach();
        None
    }

    /// 留着的图超过张数或像素上限，就丢最久没画的（`keep` 是刚取回来的，不丢）。
    fn evict_pictures(&mut self, keep: (u64, u32)) {
        let size = |picture: &Picture| match picture {
            Picture::Ready { width, height, .. } => Some(u64::from(*width) * u64::from(*height)),
            _ => None,
        };
        loop {
            let ready: Vec<((u64, u32), u64)> = self
                .pictures
                .iter()
                .filter_map(|(key, picture)| Some((*key, size(picture)?)))
                .collect();
            let pixels: u64 = ready.iter().map(|(_, pixels)| pixels).sum();
            if ready.len() <= PICTURE_KEEP && pixels <= PICTURE_PIXELS {
                return;
            }
            let oldest = ready
                .iter()
                .filter(|(key, _)| *key != keep)
                .min_by_key(|(key, _)| self.picture_used.get(key).copied().unwrap_or(0));
            let Some(&(key, _)) = oldest else {
                return;
            };
            self.pictures.remove(&key);
            self.picture_used.remove(&key);
        }
    }

    fn show_image(&mut self, image: Arc<Image>, cx: &mut Context<Self>) {
        self.zoom = Some(image);
        cx.notify();
    }

    // ---------- 输入 ----------

    /// 焦点在不在对话视图里（输入框、选着的文字……）。
    pub fn contains_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    /// 弹着确认框（Claude Code 在等人批准）：会话页左栏这一行写「等待确认」。
    pub fn asking(&self) -> bool {
        !self.archived && self.chat.status == "waiting" && self.screen.prompt.is_some()
    }

    // ---------- 模型、思考深度、模式、终端面板 ----------

    /// 终端里开着要在终端里操作的面板（`/usage`、`/model` 这类）：面板照搬在输入框上方，按键都发给它。
    fn panel_open(&self) -> bool {
        self.banner() == Some(Banner::Menu)
    }

    /// 现在的权限模式：状态行上认出来的，认不出时照会话记录。
    fn current_mode(&self) -> &str {
        self.screen.mode.unwrap_or(self.chat.mode.as_str())
    }

    /// 现在的思考深度：屏幕上写的，看不到就是在这里选过的；都没有是 None。
    fn effort(&self, cx: &App) -> Option<String> {
        let picked = || cx.try_global::<Efforts>()?.0.get(&self.id).cloned();
        self.screen.effort.map(String::from).or_else(picked)
    }

    /// 现在的模型：会话记录里的（`claude-opus-5-5` 写成「Opus 5.5」），还没有记录时看开头那几行。
    fn model_name(&self) -> Option<String> {
        match self.chat.model.is_empty() {
            false => Some(model::model_label(&self.chat.model)),
            true => self.screen.model.clone(),
        }
    }

    /// 能换模型、思考深度、模式：Claude Code 闲着、输入框在、没在发别的。
    fn can_switch(&self, cx: &App) -> bool {
        self.blocked(cx).is_none()
            && self.chat.status != "busy"
            && !self.confirm_visible()
            && self.screen.input.is_some()
            && self.mode_task.is_none()
    }

    /// 发一条斜杠命令（换模型、思考深度）：和发消息一样每一步核对终端的状态。
    fn send_command(&mut self, command: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_switch(cx) {
            return;
        }
        log::info!("对话视图：发命令 {command}");
        self.notice = None;
        self.send_message(command, Vec::new(), None, window, cx);
        cx.notify();
    }

    /// 选了模型（别名）；空的是「其他…」：发 `/model`，Claude Code 开出它的选择面板。
    fn pick_model(&mut self, alias: &str, window: &mut Window, cx: &mut Context<Self>) {
        let command = match alias.is_empty() {
            true => "/model".to_string(),
            false => format!("/model {alias}"),
        };
        self.send_command(command, window, cx);
    }

    /// 选了思考深度（`auto` 是默认）。
    fn pick_effort(&mut self, level: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_switch(cx) {
            return;
        }
        cx.default_global::<Efforts>()
            .0
            .insert(self.id.clone(), level.to_string());
        self.send_command(format!("/effort {level}"), window, cx);
    }

    /// 换权限模式：Claude Code 只能按 Shift+Tab 轮着换，按一下看一眼状态行，到了为止（最多按一圈）。
    fn pick_mode(&mut self, target: &'static str, cx: &mut Context<Self>) {
        if !self.can_switch(cx) || self.current_mode() == target {
            return;
        }
        log::info!("对话视图：权限模式换成 {target}");
        self.mode_task = Some(cx.spawn(async move |this, cx| {
            for _ in 0..6 {
                let done = this.update(cx, |this, cx| {
                    this.read_screen(cx);
                    // 输入框不在了（弹了确认框、开了面板）：不再按
                    if this.screen.mode.is_none() || this.current_mode() == target {
                        return true;
                    }
                    this.press(b"\x1b[Z", cx);
                    false
                });
                if !matches!(done, Ok(false)) {
                    break;
                }
                cx.background_executor().timer(MODE_STEP).await;
            }
            this.update(cx, |this, cx| {
                this.mode_task = None;
                this.read_screen(cx);
                if this.current_mode() != target {
                    this.notice =
                        Some(tr("无法切换到所选模式，请在终端中按 Shift+Tab 切换。").into());
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// 确认框的「批准」：第一个选项。
    fn approve(&mut self, cx: &mut Context<Self>) {
        if let Some(prompt) = &self.screen.prompt {
            let id = prompt_id(prompt);
            if let Some(first) = prompt.options.first() {
                self.choose(first.key, Some(id), cx);
            }
        }
    }

    /// 确认框的「拒绝」：最后一个以 No 开头的选项（「No, and tell Claude what to do differently」）。
    fn decline_key(prompt: &Prompt) -> Option<u32> {
        prompt
            .options
            .iter()
            .rev()
            .find(|option| {
                let lower = option.label.trim().to_lowercase();
                lower == "no" || lower.starts_with("no,") || lower.starts_with("no ")
            })
            .map(|option| option.key)
    }

    fn decline(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = &self.screen.prompt else {
            return;
        };
        let id = prompt_id(prompt);
        if let Some(key) = Self::decline_key(prompt) {
            self.choose(key, Some(id), cx);
        }
    }

    /// 终端面板开着：按键转给终端（快捷键、看大图时的 Esc 除外）。焦点从输入框挪到这一页上，面板
    /// 关了再还回去。
    fn panel_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.panel_open() || self.zoom.is_some() {
            return;
        }
        let keystroke = event.keystroke.clone();
        let sent = self
            .terminal
            .update(cx, |terminal, cx| terminal.forward_key(&keystroke, cx));
        if sent {
            cx.stop_propagation();
            window.prevent_default();
            self.screen_changed(cx);
        }
    }

    /// 关掉终端面板（面板右上角的 ×）：按 Esc。
    fn close_panel(&mut self, cx: &mut Context<Self>) {
        log::info!("对话视图：关闭终端面板");
        self.press(b"\x1b", cx);
    }

    /// 光标回到输入框。
    fn focus_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    /// 焦点在别处（选着消息里的文字）时打字：转到输入框接着打，这个字也不丢。
    fn type_elsewhere(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mods = &event.keystroke.modifiers;
        if mods.control || mods.alt || mods.platform || mods.function {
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
        cx.stop_propagation();
        self.input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.insert(text, window, cx);
        });
        cx.notify();
    }

    /// 发不了的原因；能发是 None。
    fn blocked(&self, cx: &App) -> Option<SharedString> {
        if self.ended.is_some() || self.chat.session.is_none() {
            return Some(tr("终端中未运行 Claude Code。").into());
        }
        if !self.terminal.read(cx).is_alive() {
            return Some(tr("终端未运行，无法发送。").into());
        }
        if self.sending.is_some() {
            return Some(tr("正在发送上一条消息。").into());
        }
        // 弹着确认框时屏幕上没有输入框，照样能发：发出去就是拒绝并说明
        if self.confirm_visible() {
            return None;
        }
        if self.screen.input.is_none() && !self.screen.blank {
            return Some(tr("终端等待操作，请切换到终端。").into());
        }
        // 终端输入框里留着字（用户在终端里打了半句、上次没发出去的）：发了就拼在一起
        if !self.screen.typed.is_empty() {
            return Some(tr("终端输入框里有未发送的内容，请先在终端处理。").into());
        }
        None
    }

    /// 弹着确认框时输入框里只打了一个选项的数字（终端里的习惯）：发送就是选它，不是拒绝。
    fn typed_option(&self, cx: &App) -> Option<u32> {
        if !self.confirm_visible() || !self.drafts.read(cx).0.is_empty() {
            return None;
        }
        let text = self.input.read(cx).value();
        let text = text.trim();
        let prompt = self.screen.prompt.as_ref()?;
        prompt
            .options
            .iter()
            .find(|option| option.key.to_string() == text)
            .map(|option| option.key)
    }

    /// 输入框里有字或者附了东西。
    fn has_draft(&self, cx: &App) -> bool {
        !self.drafts.read(cx).0.is_empty() || !self.input.read(cx).value().trim().is_empty()
    }

    /// 对话视图丢掉时：没发出去的留着给这个终端下次的对话视图，空着的去掉（见 [`Composers`]）。新的
    /// 对话视图可能已经建好、拿着同一份了：去掉的只是表里的这一项，它照样用；它丢掉时有东西就再放回来。
    /// 发送途中被丢掉的（切走、切回终端画面）放回去，不然文字和附件就丢了；终端已经没了的不留，
    /// 编号会被新终端重用，草稿不能带过去。
    fn park_composer(&mut self, cx: &mut App) {
        let flight = self.in_flight.take();
        let restore = flight.as_ref().map(|flight| flight.text.clone());
        if let Some(flight) = flight {
            self.drafts.update(cx, |drafts, _| {
                drafts.0.splice(0..0, flight.drafts);
            });
        }
        let gone = !self.terminal.read(cx).is_running();
        let keep = !gone && (restore.is_some() || self.has_draft(cx));
        let composers = &mut cx.default_global::<Composers>().0;
        if keep {
            composers.insert(
                self.id.clone(),
                Composer {
                    input: self.input.clone(),
                    drafts: self.drafts.clone(),
                    restore,
                },
            );
        } else {
            composers.remove(&self.id);
        }
    }

    /// 按了 Enter、点了发送。弹着确认框时是拒绝并说明。
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_draft(cx) {
            return;
        }
        if let Some(why) = self.blocked(cx) {
            self.notice = Some(why);
            cx.notify();
            return;
        }
        if let Some(key) = self.typed_option(cx) {
            let id = self.screen.prompt.as_ref().map(prompt_id);
            self.input
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.notice = None;
            self.choose(key, id, cx);
            return;
        }
        // 拒绝并说明：记下用户看到的确认框，发 Esc 前核对还是它
        let reject = self
            .confirm_visible()
            .then(|| self.screen.prompt.as_ref().map(prompt_id))
            .flatten();
        let text = self.input.read(cx).value().trim().to_string();
        let drafts = self
            .drafts
            .update(cx, |drafts, _| std::mem::take(&mut drafts.0));
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.notice = None;
        self.in_flight = Some(InFlight {
            text: text.clone(),
            drafts: drafts.clone(),
        });
        // 斜杠命令不淡显：执行完才写进记录（`/model` 这类还会先在终端里出菜单，见横幅）
        let command = text.starts_with('/') && drafts.is_empty();
        self.pending = (!command).then(|| Pending {
            text: text.clone(),
            images: drafts.iter().filter_map(|d| d.preview.clone()).collect(),
            at: Instant::now(),
            queued: self.chat.status == "busy",
        });
        // 闲着时没有别的计时：单独起一个到时清掉
        self.pending_task = self.pending.is_some().then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(PENDING_MAX).await;
                this.update(cx, |this, cx| {
                    this.drop_stale_pending();
                    cx.notify();
                })
                .ok();
            })
        });
        self.send_message(text, drafts, reject, window, cx);
        self.sync_list();
        cx.notify();
    }

    /// 发送途中每一步前核对：还是同一个会话、终端活着、没有确认框、Claude Code 的输入框在。
    /// 对不上返回原因（文字和附件不能再往终端送：弹着确认框时回车会批准它，退回 shell 时会执行）。
    fn check_send(&mut self, generation: u64, cx: &mut Context<Self>) -> Result<(), SharedString> {
        self.read_screen(cx);
        if self.ended.is_some() || self.generation != generation || self.chat.session.is_none() {
            return Err(tr("对话已变化，消息未发送。").into());
        }
        if !self.terminal.read(cx).is_alive() {
            return Err(tr("终端未运行，消息未发送。").into());
        }
        if self.screen.prompt.is_some() {
            return Err(tr("终端弹出了确认框，消息未发送，请先处理。").into());
        }
        if self.screen.input.is_none() {
            return Err(tr("终端输入框不在，消息未发送。").into());
        }
        Ok(())
    }

    /// 中止发送：文字和附件放回输入框，提示原因。
    fn abort_send(&mut self, why: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        log::info!("对话视图：中止发送：{why}");
        if let Some(flight) = self.in_flight.take() {
            let text = join_text(flight.text, &self.input.read(cx).value());
            self.input
                .update(cx, |input, cx| input.set_value(text, window, cx));
            self.drafts.update(cx, |drafts, _| {
                drafts.0.splice(0..0, flight.drafts);
            });
        }
        self.pending = None;
        self.pending_task = None;
        self.sending = None;
        self.notice = Some(why);
        self.sync_list();
        cx.notify();
    }

    /// 把一条消息送进终端：`reject` 是先按 Esc 拒绝正在等的确认（拒绝并说明），值是用户看到的那个确认框的
    /// 指纹。附的东西先发（见 [`TerminalView::send`]），等 Claude Code 认出图再贴字，最后单独发回车；
    /// 每一步前核对终端还是预期的状态（[`Self::check_send`]），对不上就中止。
    fn send_message(
        &mut self,
        text: String,
        drafts: Vec<Draft>,
        reject: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let images = drafts
            .iter()
            .filter(|draft| draft.preview.is_some())
            .count();
        let attachments: Vec<Attachment> = drafts.into_iter().map(|d| d.attachment).collect();
        let generation = self.generation;
        log::info!(
            "对话视图：发消息（{} 个字，{} 个附件{}）",
            text.chars().count(),
            attachments.len(),
            if reject.is_some() { "，先拒绝" } else { "" }
        );
        // 核对通过继续，否则中止并结束这个任务
        macro_rules! gate {
            ($this:expr, $cx:expr) => {
                match $this.update_in($cx, |this, window, cx| {
                    match this.check_send(generation, cx) {
                        Ok(()) => true,
                        Err(why) => {
                            this.abort_send(why, window, cx);
                            false
                        }
                    }
                }) {
                    Ok(true) => {}
                    _ => return,
                }
            };
        }
        self.sending = Some(cx.spawn_in(window, async move |this, cx| {
            if let Some(shown) = reject {
                let pressed = this.update_in(cx, |this, window, cx| {
                    this.read_screen(cx);
                    // 用户点发送时看到的确认框已经换了：Esc 会拒绝别的操作，不发
                    if this.screen.prompt.as_ref().map(prompt_id) != Some(shown) {
                        let why = tr("确认框已变化，消息未发送。").into();
                        this.abort_send(why, window, cx);
                        return false;
                    }
                    this.press(b"\x1b", cx);
                    true
                });
                if !matches!(pressed, Ok(true)) {
                    return;
                }
                // 等确认框消失、输入框回来；超时或换成了别的确认框都不再发
                let until = Instant::now() + REJECT_WAIT;
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                    let state = this.update_in(cx, |this, window, cx| {
                        this.read_screen(cx);
                        let back = this.screen.prompt.is_none() && this.screen.input.is_some();
                        let other = this.screen.prompt.as_ref().map(prompt_id) != Some(shown)
                            && this.screen.prompt.is_some();
                        if !back && (other || Instant::now() >= until) {
                            let why = tr("确认框仍在，说明未发送，请在终端处理。").into();
                            this.abort_send(why, window, cx);
                            return None;
                        }
                        Some(back)
                    });
                    match state {
                        Ok(Some(true)) => break,
                        Ok(Some(false)) => {}
                        _ => return,
                    }
                }
            }
            if !attachments.is_empty() {
                gate!(this, cx);
                let before = this.update(cx, |this, cx| {
                    let before = this.screen.image_marks();
                    this.terminal
                        .update(cx, |terminal, cx| terminal.send(attachments, cx));
                    before
                });
                let Ok(before) = before else {
                    return;
                };
                // 等传完、贴完
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                    match this.update(cx, |this, cx| this.terminal.read(cx).is_sending()) {
                        Ok(true) => {}
                        Ok(false) => break,
                        Err(_) => return,
                    }
                }
                // 没传全（被拒、上传失败）：不发文字，附件和文字放回输入框；已传上去的留在终端输入框里，
                // 要用户到终端核对（输入框不空时对话里也发不了，见 `blocked`）
                let failed = this.update_in(cx, |this, window, cx| {
                    let failed = this
                        .terminal
                        .update(cx, |terminal, _| terminal.take_flash());
                    if let Some(flash) = &failed {
                        let why = tf!("{flash}消息未发送，请到终端核对输入框。", flash);
                        this.abort_send(why.into(), window, cx);
                    }
                    failed.is_some()
                });
                if !matches!(failed, Ok(false)) {
                    return;
                }
                if images > 0 {
                    let until = Instant::now() + IMAGE_WAIT;
                    while Instant::now() < until {
                        cx.background_executor()
                            .timer(Duration::from_millis(100))
                            .await;
                        let seen = this.update(cx, |this, cx| {
                            this.read_screen(cx);
                            this.screen.image_marks() >= before + images
                        });
                        match seen {
                            Ok(true) => break,
                            Ok(false) => {}
                            Err(_) => return,
                        }
                    }
                }
            }
            gate!(this, cx);
            if !text.is_empty() {
                let pasted = this.update(cx, |this, cx| {
                    this.terminal
                        .update(cx, |terminal, cx| terminal.paste_text(&text, cx))
                });
                if pasted.is_err() {
                    return;
                }
                cx.background_executor().timer(ENTER_DELAY).await;
                gate!(this, cx);
            }
            this.update(cx, |this, cx| {
                this.press(b"\r", cx);
                this.sending = None;
                this.in_flight = None;
                this.sync_list();
                cx.notify();
            })
            .ok();
        }));
    }

    /// 往终端里按键。
    fn press(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        self.terminal
            .update(cx, |terminal, cx| terminal.press(bytes, cx));
    }

    /// 确认框里点了一个选项：先读屏幕，还是画按钮时的那个确认框（指纹 `id` 一样）才按它的数字键；
    /// 别处已经回答了、换成了下一个确认框，不发键。同一个框短时间内不接受第二次点击。
    fn choose(&mut self, key: u32, id: Option<u64>, cx: &mut Context<Self>) {
        self.read_screen(cx);
        let current = self.screen.prompt.as_ref().map(prompt_id);
        let known = self
            .screen
            .prompt
            .as_ref()
            .is_some_and(|prompt| prompt.options.iter().any(|option| option.key == key));
        let Some(current) =
            current.filter(|&current| id == Some(current) && known && self.confirm_visible())
        else {
            log::info!("对话视图：确认框已变化，没有发第 {key} 项");
            self.notice = Some(tr("确认框已变化，未发送选择，请核对后再选。").into());
            cx.notify();
            return;
        };
        if self
            .answered
            .is_some_and(|(done, at)| done == current && at.elapsed() < ANSWER_GUARD)
        {
            return;
        }
        self.answered = Some((current, Instant::now()));
        log::info!("对话视图：确认框选了第 {key} 项");
        self.notice = None;
        self.press(key.to_string().as_bytes(), cx);
        cx.notify();
    }

    /// 停止（干活时的停止按钮）：按 Esc。
    fn stop(&mut self, cx: &mut Context<Self>) {
        log::info!("对话视图：停止");
        self.press(b"\x1b", cx);
    }

    // ---------- 附件 ----------

    fn add_attachments(&mut self, items: Vec<Attachment>, cx: &mut Context<Self>) {
        let added = items.into_iter().map(|attachment| {
            let (name, preview) = match &attachment {
                Attachment::File(path) => (
                    SharedString::from(attachment.name()),
                    is_image_path(path).then(|| ImageSource::from(path.clone())),
                ),
                Attachment::Image { name, image } => (
                    SharedString::from(name.clone()),
                    Some(ImageSource::from(Arc::new(image.clone()))),
                ),
            };
            Draft {
                attachment,
                name,
                preview,
            }
        });
        self.drafts.update(cx, |drafts, _| drafts.0.extend(added));
        self.notice = None;
        cx.notify();
    }

    fn add_files(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.add_attachments(paths.into_iter().map(Attachment::File).collect(), cx);
    }

    /// 点了回形针（或者会话页工具栏的「发送文件」）：选文件，附到输入框里。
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
        let text = item
            .entries()
            .iter()
            .any(|entry| matches!(entry, ClipboardEntry::String(_)));
        match crate::terminal::from_clipboard(item.clone(), true, chrono::Local::now()) {
            Some(Pasted::Send(files)) => {
                self.add_attachments(files, cx);
                !text
            }
            _ => false,
        }
    }

    fn remove_draft(&mut self, at: usize, cx: &mut Context<Self>) {
        let removed = self.drafts.update(cx, |drafts, _| {
            (at < drafts.0.len()).then(|| drafts.0.remove(at))
        });
        if removed.is_some() {
            cx.notify();
        }
    }

    /// 关掉试验功能的提示。
    fn close_hint(&mut self, cx: &mut Context<Self>) {
        HINT_CLOSED.store(true, Ordering::Relaxed);
        self.sync_list();
        cx.notify();
    }
}

/// 取回来的图：认格式、量大小。
fn decode(media: &str, bytes: Vec<u8>) -> Option<(Arc<Image>, u32, u32)> {
    if bytes.len() > PICTURE_MAX_BYTES {
        return None;
    }
    let format = crate::repo::image_format(media, &bytes)?;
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
    Some((Arc::new(Image::from_bytes(format, bytes)), width, height))
}

/// 按扩展名看是不是图片（附件的预览）。
fn is_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"
            )
        })
}
