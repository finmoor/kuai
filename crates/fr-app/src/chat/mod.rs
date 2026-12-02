//! Claude Code 的对话视图（试验功能：设置 → 终端 → 试验功能，设计见 `docs/design/chat-view/`）。
//!
//! 会话页、仓库终端页里跑着 Claude Code 的终端，标签栏右侧「终端 / 对话」切过来就是这里（两页共用的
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
/// 点了复制以后图标换成对勾这么久
const COPIED_FOR: Duration = Duration::from_millis(1500);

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
    /// 屏幕上一个字也没有（刚接上，还原屏幕的输出还没到）：这时看不出有没有输入框
    blank: bool,
}

impl Screen {
    /// 输入框里有几张图（Claude Code 把贴进去的图片路径换成 `[Image #N]`）。
    fn image_marks(&self) -> usize {
        self.input
            .as_deref()
            .map_or(0, |text| text.matches("[Image #").count())
    }
}

/// 要和下一条消息一起发的图片、文件。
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
}

/// 各终端的 [`Composer`]。对话视图只给显示着的那个终端建，切到别的终端、别的页，或者切回终端画面时
/// 就丢掉，回来再建：没发出去的字和图放在这里，重建的对话视图接着用同一份。空着的在对话视图丢掉时
/// 去掉（[`ChatView::park_composer`]）。
#[derive(Default)]
struct Composers(HashMap<TermId, Composer>);

impl Global for Composers {}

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
}

pub struct ChatView {
    /// 哪个终端（没发出去的字和图按它存，见 [`Composers`]）
    id: TermId,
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
    /// 输入框现在的占位字是不是「发送即拒绝」那一句（弹着确认框时换）；还没设过是 None
    placeholder_reject: Option<bool>,
    /// 刚点了复制的那一轮（复制按钮的 key），和到时把它换回去的
    copied: Option<String>,
    copy_task: Option<Task<()>>,
    pictures: HashMap<(u64, u32), Picture>,
    /// 换了会话加一：之前起的取图结果不要了
    generation: u64,
    /// 点开、收起过的行（按 key），和默认的相反
    toggled: HashSet<String>,
    screen: Screen,
    pending: Option<Pending>,
    sending: Option<Task<()>>,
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
    /// 整个对话视图的焦点：看焦点在不在对话视图里、接住选着文字时打的字。点在不拿焦点的地方时
    /// 根节点按下鼠标就把焦点给输入框（见 render）；别的途径落到这里也马上转给输入框
    focus: FocusHandle,
    _watch: Task<()>,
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
        let Composer { input, drafts } = match saved {
            Some(composer) => composer,
            None => {
                let composer = Composer {
                    input: cx.new(|cx| {
                        TextareaState::new(window, cx)
                            .placeholder(tr("输入消息，Enter 发送，Shift+Enter 换行"))
                            .submit_on_enter(true)
                            .auto_grow(1, 8)
                    }),
                    drafts: cx.new(|_| Drafts::default()),
                };
                cx.default_global::<Composers>()
                    .0
                    .insert(id.clone(), composer.clone());
                composer
            }
        };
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
        let mut stream = conn.chat_watch(&id.term);
        let watch = cx.spawn(async move |this, cx| {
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
                if this.ended.is_none() {
                    this.ended = Some(tr("终端已关闭或主机连接已断开。").into());
                }
                this.sync_list();
                cx.notify();
            })
            .ok();
        });
        let list = ListState::new(0, ListAlignment::Top, px(800.));
        list.set_follow_mode(FollowMode::Tail);
        let mut view = Self {
            id: id.clone(),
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
            placeholder_reject: None,
            copied: None,
            copy_task: None,
            pictures: HashMap::new(),
            generation: 0,
            toggled: HashSet::new(),
            screen: Screen::default(),
            pending: None,
            sending: None,
            notice: None,
            zoom: None,
            ended: None,
            busy_since: None,
            screen_task: None,
            tick: None,
            focus,
            _watch: watch,
            _subscriptions: subscriptions,
        };
        view.read_screen(cx);
        view.sync_list();
        view
    }

    // ---------- 收记录 ----------

    fn on_push(&mut self, push: ChatPush, cx: &mut Context<Self>) {
        let applied = self.chat.apply(push);
        if applied.reset {
            self.pictures.clear();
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
            .is_some_and(|pending| pending.at.elapsed() > PENDING_MAX)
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
            blank: rows.iter().all(|row| row.text.trim().is_empty()),
        };
        if screen != self.screen {
            self.screen = screen;
            self.sync_list();
            cx.notify();
        }
    }

    // ---------- 列表 ----------

    /// 终端里弹着确认框、认得出来：确认固定在输入框上方，输入框里发的话就是拒绝并说明。
    fn confirm_visible(&self) -> bool {
        self.ended.is_none()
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
            .flatten();
        let live = matches!(self.chat.status.as_str(), "busy" | "waiting");
        let items = self.chat.shown();
        let mut out = Layout {
            rows: vec![ListRow::Head],
            turns: Vec::new(),
            runs: Vec::new(),
            active_run: None,
            waiting,
        };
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
        if let Some(banner) = banner {
            out.rows.push(ListRow::Banner(banner));
        } else if self.chat.status == "busy" {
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
            return Some(Banner::NoSession);
        };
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
            ListRow::Head => {
                let session = self.chat.session.as_ref();
                let sig = hash(&|h| {
                    session.map(|s| (&s.version, &s.cwd)).hash(h);
                    (&self.chat.model, &self.chat.mode).hash(h);
                    HINT_CLOSED.load(Ordering::Relaxed).hash(h);
                });
                ("~head".into(), sig)
            }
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
                cx.notify();
            })
            .ok();
        })
        .detach();
        None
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
    fn blocked(&self) -> Option<SharedString> {
        if self.ended.is_some() || self.chat.session.is_none() {
            return Some(tr("终端中未运行 Claude Code。").into());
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
    fn park_composer(&mut self, cx: &mut App) {
        let keep = self.has_draft(cx);
        let composers = &mut cx.default_global::<Composers>().0;
        if keep {
            composers.insert(
                self.id.clone(),
                Composer {
                    input: self.input.clone(),
                    drafts: self.drafts.clone(),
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
        if let Some(why) = self.blocked() {
            self.notice = Some(why);
            cx.notify();
            return;
        }
        if let Some(key) = self.typed_option(cx) {
            self.input
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.notice = None;
            self.choose(key, cx);
            return;
        }
        let reject = self.confirm_visible();
        let text = self.input.read(cx).value().trim().to_string();
        let drafts = self
            .drafts
            .update(cx, |drafts, _| std::mem::take(&mut drafts.0));
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.notice = None;
        // 斜杠命令不淡显：执行完才写进记录（`/model` 这类还会先在终端里出菜单，见横幅）
        let command = text.starts_with('/') && drafts.is_empty();
        self.pending = (!command).then(|| Pending {
            text: text.clone(),
            images: drafts.iter().filter_map(|d| d.preview.clone()).collect(),
            at: Instant::now(),
            queued: self.chat.status == "busy",
        });
        self.send_message(text, drafts, reject, cx);
        self.sync_list();
        cx.notify();
    }

    /// 把一条消息送进终端：`reject` 是先按 Esc 拒绝正在等的确认（拒绝并说明）。附的东西先发（见
    /// [`TerminalView::send`]），等 Claude Code 认出图再贴字，最后单独发回车。
    fn send_message(
        &mut self,
        text: String,
        drafts: Vec<Draft>,
        reject: bool,
        cx: &mut Context<Self>,
    ) {
        let images = drafts
            .iter()
            .filter(|draft| draft.preview.is_some())
            .count();
        let attachments: Vec<Attachment> = drafts.into_iter().map(|d| d.attachment).collect();
        log::info!(
            "对话视图：发消息（{} 个字，{} 个附件{}）",
            text.chars().count(),
            attachments.len(),
            if reject { "，先拒绝" } else { "" }
        );
        self.sending = Some(cx.spawn(async move |this, cx| {
            if reject {
                if this.update(cx, |this, cx| this.press(b"\x1b", cx)).is_err() {
                    return;
                }
                // 等确认框消失、输入框回来
                let until = Instant::now() + REJECT_WAIT;
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                    let back = this.update(cx, |this, cx| {
                        this.read_screen(cx);
                        this.screen.prompt.is_none() && this.screen.input.is_some()
                    });
                    match back {
                        Ok(true) => break,
                        Ok(false) if Instant::now() < until => {}
                        Ok(false) => break,
                        Err(_) => return,
                    }
                }
            }
            if !attachments.is_empty() {
                let before = this.update(cx, |this, cx| {
                    this.read_screen(cx);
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
                // 传失败的说一声，传上去了的照样发
                this.update(cx, |this, cx| {
                    let failed = this
                        .terminal
                        .update(cx, |terminal, _| terminal.take_flash());
                    if failed.is_some() {
                        this.notice = failed;
                        cx.notify();
                    }
                })
                .ok();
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
            if !text.is_empty() {
                let pasted = this.update(cx, |this, cx| {
                    this.terminal
                        .update(cx, |terminal, cx| terminal.paste_text(&text, cx))
                });
                if pasted.is_err() {
                    return;
                }
                cx.background_executor().timer(ENTER_DELAY).await;
            }
            this.update(cx, |this, cx| {
                this.press(b"\r", cx);
                this.sending = None;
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

    /// 确认框里点了一个选项：按它的数字键。
    fn choose(&mut self, key: u32, cx: &mut Context<Self>) {
        log::info!("对话视图：确认框选了第 {key} 项");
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
    let format = crate::repo::image_format(media, &bytes)?;
    let (width, height) = image::ImageReader::new(std::io::Cursor::new(&bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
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
