//! 手机上打开的一个对话会话：订阅 kuaid 推来的事件，照电脑版同一套规则（[`fr_core::agent_view`]）排成一行行
//! （[`ChatRow`]）交给界面。只推变了的尾部（[`ChatListener::rows_changed`]）：逐字输出时只有最后几行在变。
//!
//! 进行中那一行（「正在处理 · 12 秒」「等待确认 · …」）和要回答的事（确认、提问、计划）放在
//! [`ChatInfo`] 里，干活时每秒重算一次。
//!
//! 会话里换模型、思考深度、速度、模式（[`ChatHandle::set`]），撤回排着的话，读更早的对话，照电脑版
//! 对话页（`fr-chat`）。

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use fr_channel::Connection;
use fr_core::agent::{
    self, Answer, Ask, AskKind, Body, ChoiceKind, EditOp, Event, HistoryAsk, Hunk, Item, NewImage,
    Set, Status, TIER_STANDARD, TodoState,
};
use fr_core::agent_view::{self as view, Block, Ctx, End, Glyph, Line, Live, Step};
use fr_core::i18n::tr;
use fr_core::program::Program;
use fr_core::protocol::{CAP_CHAT_RECOVER, CAP_CHAT_UNQUEUE};
use fr_core::term_link::Target;
use fr_core::tf;
use futures::StreamExt as _;

use crate::app::CoreError;
use crate::board::now_ms;
use crate::md::{self, MdBlock};
use crate::ssh::runtime;
use crate::start::{ModelView, model_view};
use crate::term::TermPhase;

/// 画面变了以后最多攒这么久再交给界面
const FRAME: Duration = Duration::from_millis(50);
/// 命令、工具的输出最多给最后这么多行
const OUTPUT_LINES: usize = 60;
/// 一个文件的对比最多给这么多行
const DIFF_LINES: usize = 150;
/// 刚发的话多久还没出现在会话里就不再淡显
const PENDING: Duration = Duration::from_secs(30);
/// 「显示更早的对话」一次读这么多条（同电脑版）
pub(crate) const HISTORY_PAGE: usize = 300;
/// 一条回复里最多问这么多个路径（同电脑版）
const LINKS_PER_ITEM: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum StepIcon {
    FileText,
    Search,
    FolderSearch,
    Globe,
    Wrench,
    FilePlus,
    FileMinus,
    ArrowRightLeft,
    Pencil,
    Terminal,
    ListTodo,
    Brain,
    Bot,
    Plug,
    ShieldAlert,
    Circle,
}

impl From<Glyph> for StepIcon {
    fn from(glyph: Glyph) -> StepIcon {
        match glyph {
            Glyph::FileText => StepIcon::FileText,
            Glyph::Search => StepIcon::Search,
            Glyph::FolderSearch => StepIcon::FolderSearch,
            Glyph::Globe => StepIcon::Globe,
            Glyph::Wrench => StepIcon::Wrench,
            Glyph::FilePlus => StepIcon::FilePlus,
            Glyph::FileMinus => StepIcon::FileMinus,
            Glyph::ArrowRightLeft => StepIcon::ArrowRightLeft,
            Glyph::Pencil => StepIcon::Pencil,
            Glyph::Terminal => StepIcon::Terminal,
            Glyph::ListTodo => StepIcon::ListTodo,
            Glyph::Brain => StepIcon::Brain,
            Glyph::Bot => StepIcon::Bot,
            Glyph::Plug => StepIcon::Plug,
            Glyph::ShieldAlert => StepIcon::ShieldAlert,
            Glyph::Circle => StepIcon::Circle,
        }
    }
}

/// 过程里一步的一行（见 [`fr_core::agent_view::Line`]）。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LineView {
    pub icon: StepIcon,
    pub busy: bool,
    pub waiting: bool,
    pub verb: String,
    pub target: String,
    pub mono: bool,
    pub path: bool,
    pub added: u32,
    pub removed: u32,
    pub note: String,
    pub chip: Option<String>,
}

impl From<Line> for LineView {
    fn from(line: Line) -> LineView {
        LineView {
            icon: line.icon.into(),
            busy: line.busy,
            waiting: line.waiting,
            verb: line.verb,
            target: line.target,
            mono: line.mono,
            path: line.path,
            added: line.added,
            removed: line.removed,
            note: line.note,
            chip: line.chip,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum StepView {
    /// 一步：一行，点开看 `detail`（没有的不能点）
    Line {
        key: String,
        line: LineView,
        detail: Option<StepDetail>,
    },
    /// 过程中间说的话
    Say { key: String, md: Vec<MdBlock> },
    /// 过程里的提示、出错
    Note {
        key: String,
        text: String,
        warn: bool,
        error: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum StepDetail {
    /// 命令（多行的才给）、输出的最后几行、说明
    Output {
        command: String,
        output: String,
        note: String,
    },
    /// 思考的内容
    Text {
        text: String,
    },
    Markdown {
        md: Vec<MdBlock>,
    },
    Diff {
        files: Vec<FileView>,
    },
    /// 连着的几次读取、搜索：每次一行
    Lines {
        lines: Vec<LineView>,
    },
    Todos {
        todos: Vec<TodoView>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FileView {
    pub path: String,
    pub icon: StepIcon,
    pub added: u32,
    pub removed: u32,
    pub lines: Vec<DiffLine>,
    /// 没给的行数
    pub more: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DiffLine {
    pub kind: DiffKind,
    pub text: String,
    /// 行号：删掉的行是旧文件的，别的是新文件的；不知道是 0
    pub no: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DiffKind {
    Add,
    Remove,
    Context,
    /// 一段的开头，`text` 是 `@@ -88,6 +88,9 @@` 这样的
    Hunk,
    /// 两段之间（不知道从第几行起时代替 `Hunk`）
    Gap,
}

/// 一段的开头：知道从第几行起是 `@@` 段头，不知道的在两段之间放一行间隔，第一段前面不放。
pub(crate) fn hunk_line(
    old: (u32, u32),
    new: (u32, u32),
    section: &str,
    first: bool,
) -> Option<DiffLine> {
    if old.0 == 0 && new.0 == 0 {
        return (!first).then(|| DiffLine {
            kind: DiffKind::Gap,
            text: String::new(),
            no: 0,
        });
    }
    let mut text = format!("@@ -{},{} +{},{} @@", old.0, old.1, new.0, new.1);
    if !section.is_empty() {
        text.push(' ');
        text.push_str(section);
    }
    Some(DiffLine {
        kind: DiffKind::Hunk,
        text,
        no: 0,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TodoView {
    pub text: String,
    pub state: TodoMark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TodoMark {
    Pending,
    Active,
    Done,
}

/// 对话里的一行。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ChatRow {
    User {
        key: String,
        text: String,
        images: u32,
    },
    /// 结束了的一轮的过程折成的一行：「用时 1 分 12 秒」，点开是 `steps`
    Fold {
        key: String,
        label: String,
        failed: bool,
        steps: Vec<StepView>,
    },
    /// 进行中的一轮里的一步
    Step {
        key: String,
        step: StepView,
    },
    /// 进行中的一轮里连着的几次工具调用：一行，点开是 `steps`
    Run {
        key: String,
        line: LineView,
        steps: Vec<StepView>,
    },
    Answer {
        key: String,
        md: Vec<MdBlock>,
    },
    Plan {
        key: String,
        md: Vec<MdBlock>,
    },
    /// 回答下面的复制
    Copy {
        key: String,
        text: String,
    },
    /// 这一轮改了的文件
    Changes {
        key: String,
        files: Vec<FileView>,
    },
    Notice {
        key: String,
        text: String,
        warn: bool,
    },
    /// 出错：`title` 是原因（空的是没归类，照原话 `text` 显示），原话写在下面一行；能处理的给按钮：
    /// `retry` 重新发送这一轮的话，`compact` 压缩对话
    Error {
        key: String,
        text: String,
        title: String,
        retry: bool,
        compact: bool,
    },
    /// 用量到上限：`head` 是哪一项（「已达到 5 小时用量上限」）；`resume` 是什么时候自动继续（后面
    /// 「取消」），没有的写 `resets` 什么时候重置，都没有的写重置时间未知（1970 年以来的秒数）
    Limit {
        key: String,
        head: String,
        resets: Option<u64>,
        resume: Option<u64>,
    },
    /// 排着队的话；`withdraw`：还没交给程序，能撤回
    Queued {
        key: String,
        text: String,
        withdraw: bool,
    },
    /// 刚发出去、还没到的话
    Pending {
        key: String,
        text: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ChatStatus {
    Starting,
    Idle,
    Running,
    Waiting,
    Stopped,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ActivityKind {
    /// 在干活、在启动：转圈
    Busy,
    /// 等确认：提醒的颜色
    Waiting,
    /// 等回答（提问、问要不要压缩对话）：提醒的颜色、对话的图标
    Answer,
    /// 等确认计划：提醒的颜色、清单的图标
    Plan,
    /// 等代理就绪
    Proxy,
    /// 出了问题、要人处理（未响应、停止未生效）：提醒的颜色、警告的图标
    Alert,
}

/// 最下面进行中的那一行。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Activity {
    pub kind: ActivityKind,
    pub text: String,
    /// 后面带「停止」
    pub stop: bool,
    /// 后面带「强制结束」
    pub kill: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChatInfo {
    pub status: ChatStatus,
    /// 程序的名字（Claude、Codex……）
    pub agent: String,
    /// 输入框上方按钮写的：模型名、思考深度（空的是默认）、速度（标准是空的）、模式（能切的不到两种
    /// 是 None）
    pub model: String,
    pub effort: String,
    pub tier: String,
    pub mode: Option<ModeView>,
    pub error: String,
    /// 休眠了：发送即恢复
    pub slept: bool,
    /// 在干活、在等人：发送是排队或插话，按钮是停止
    pub busy: bool,
    /// 干活时说的话插进这一轮（不是排队到本轮结束后）
    pub steer: bool,
    pub activity: Option<Activity>,
    /// 用量到上限停下的：什么时候自动继续（1970 年以来的秒数）
    pub resume_at: Option<u64>,
    /// 要回答的事，最前面的是现在要答的
    pub asks: Vec<AskView>,
    /// 前面还有更早的对话；`loading_older`：正在读
    pub older: bool,
    pub loading_older: bool,
}

/// 一种权限模式。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ModeView {
    /// `supervised`、`edits`、`plan`、`auto`、`full`
    pub id: String,
    pub name: String,
    /// 一句说明（照各家自己的说法）
    pub about: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TierView {
    pub id: String,
    pub name: String,
}

/// 换模型、思考深度、速度、模式时列的（[`ChatHandle::settings`]）。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ChatSettings {
    pub models: Vec<ModelView>,
    /// 现在的模型（`models` 里的编号）；不在列表里是空的
    pub model: String,
    /// 现在的模型能选的思考深度，第一项空的是默认；空着是不能选
    pub efforts: Vec<String>,
    pub effort: String,
    /// 现在的模型能选的速度，第一个是标准；空着是不能选
    pub tiers: Vec<TierView>,
    pub tier: String,
    /// 能切的模式（不到两种是空的）
    pub modes: Vec<ModeView>,
    pub mode: String,
}

/// 换一样（[`ChatHandle::set`]）。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ChatChange {
    Model { id: String },
    Effort { level: String },
    Tier { id: String },
    Mode { id: String },
}

/// 撤回的一句（放回输入框）。
#[derive(Debug, Clone, uniffi::Record)]
pub struct Unqueued {
    pub text: String,
    pub images: Vec<ImageInput>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AskView {
    pub id: String,
    pub kind: AskViewKind,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum AskViewKind {
    /// 批准一次工具调用：`what` 是命令、地址这些，改文件的给对比
    Approve {
        title: String,
        what: String,
        files: Vec<FileView>,
        detail: String,
        allow: Option<ChoiceView>,
        deny: Option<ChoiceView>,
        others: Vec<ChoiceView>,
        /// 让人选一样的（ACP 程序的登录方式、打开链接）：`title` 照原样写，`allow` 是第一个选项，选项
        /// 都写自己的说法；输入框照常发消息，不当拒绝的原因
        custom: bool,
        /// `what` 是要运行的命令（不是文件、网址）
        shell: bool,
    },
    Plan {
        md: Vec<MdBlock>,
        allow: Option<ChoiceView>,
        deny: Option<ChoiceView>,
        others: Vec<ChoiceView>,
    },
    Question {
        title: String,
        questions: Vec<QuestionView>,
    },
    /// 恢复闲置的长对话前问要不要先压缩：`detail` 是闲置了多久、上下文多大
    Compact {
        title: String,
        detail: String,
        compact: ChoiceView,
        keep: ChoiceView,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChoiceView {
    pub id: String,
    pub label: String,
    /// 选了以后不再询问（本次会话或以后）的：手机上先确认一次，确认框这样写；不用确认的是 None
    pub lasting: Option<LastingView>,
}

/// 「不再询问」的确认框。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LastingView {
    pub title: String,
    pub body: String,
    /// 确认的按钮
    pub action: String,
}

/// 选了以后不再询问的选项（本次会话、以后）：确认框怎么写。`label` 是程序给的适用范围。
fn lasting(kind: ChoiceKind, label: &str, plan: bool) -> Option<LastingView> {
    let scope = label.trim();
    let (title, body) = match (kind, plan) {
        (ChoiceKind::Session, true) => (
            tr("自动接受修改？"),
            tr("批准计划，此后的修改将自动接受。").to_string(),
        ),
        (ChoiceKind::Session, false) => (
            tr("本次会话不再询问？"),
            match scope {
                "" => tr("本次会话中同类操作将直接批准。").to_string(),
                scope => tf!("本次会话中将直接批准：{scope}", scope),
            },
        ),
        (ChoiceKind::Always, _) => (
            tr("以后不再询问？"),
            match scope {
                "" => tr("以后同类操作将直接批准。").to_string(),
                scope => tf!("以后将直接批准：{scope}", scope),
            },
        ),
        _ => return None,
    };
    Some(LastingView {
        title: title.to_string(),
        body,
        action: tr("批准").to_string(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QuestionView {
    pub header: String,
    pub text: String,
    pub options: Vec<OptionView>,
    pub multi: bool,
    /// 能自己写
    pub other: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OptionView {
    pub label: String,
    pub detail: String,
}

/// 附的一张图。
#[derive(Debug, Clone, uniffi::Record)]
pub struct ImageInput {
    pub mime: String,
    pub data: Vec<u8>,
    pub name: String,
}

#[uniffi::export(with_foreign)]
pub trait ChatListener: Send + Sync {
    /// 从第 `from` 行起换成 `rows`（前面的不变）
    fn rows_changed(&self, from: u32, rows: Vec<ChatRow>);
    fn info_changed(&self, info: ChatInfo);
    fn phase_changed(&self, phase: TermPhase);
    /// 发送、回答没成功：一句话
    fn failed(&self, message: String);
}

/// 一个打开着的对话会话（界面拿着 [`ChatHandle`]，关掉时 `close()` 放下；核心记着弱引用：重连时找得到它）。
pub(crate) struct Shared {
    pub(crate) id: String,
    listener: Arc<dyn ChatListener>,
    state: Mutex<ChatState>,
    /// 算好、交给界面在这把锁里一起做：两次推送交到的先后和算的先后一致（行是按上次的接着改的）
    out: Mutex<()>,
}

struct ChatState {
    chat: agent::State,
    /// 会话列表里的工作目录（会话自己报的为空时用）
    cwd: String,
    conn: Option<Arc<Connection>>,
    pump: Option<tokio::task::JoinHandle<()>>,
    /// 每秒重算进行中那一行
    ticker: Option<tokio::task::JoinHandle<()>>,
    attached: u64,
    loaded: bool,
    /// 在后台：有连接、先不接，回到前台（[`Shared::resume`]）再接
    paused: bool,
    /// 主机的钟比这边快多少毫秒
    skew: i64,
    pending: Option<(String, Instant)>,
    phase: TermPhase,
    scheduled: bool,
    rows: Vec<ChatRow>,
    info: Option<ChatInfo>,
    /// 正在读更早的对话
    older: bool,
    /// 看的是归档（[`Shared::archived`]）
    archived: bool,
    /// 看的是休眠的终端里那个程序存的对话（[`Shared::fill_page`]）：更早的经这条连接再取
    transcript: Option<Arc<Connection>>,
    /// 回复里的路径（见 [`Links`]）
    links: Links,
}

/// 回复里的路径：问过主机确实在的才改写成链接（`kuai:` 地址，见 [`fr_core::md_link`]），点了由界面
/// 调 [`crate::app::Core::resolve_link`]。同电脑版对话页：正在写的那一条先不问；一轮结束时把问过不在
/// 的忘掉（这一轮可能新建了）。
#[derive(Default)]
struct Links {
    /// 会话的仓库根（临时会话的目录）；不知道是空的，用工作目录
    root: String,
    /// 问过的路径（回复里的写法）：在不在
    checked: HashMap<String, bool>,
    asking: HashSet<String>,
    /// 上次排行时结束了几轮
    turns: usize,
}

/// 排行时改写回复里的链接，顺手记下没问过的路径。
struct Linker<'a> {
    checked: &'a HashMap<String, bool>,
    /// 正在写的那一条（不问）
    writing: Option<&'a str>,
    want: RefCell<Vec<String>>,
}

impl<'a> Linker<'a> {
    fn new(state: &'a ChatState) -> Linker<'a> {
        let writing = (live(state) && !state.archived)
            .then(|| state.chat.items.last().map(|item| item.id.as_str()))
            .flatten();
        Linker {
            checked: &state.links.checked,
            writing,
            want: RefCell::new(Vec::new()),
        }
    }

    /// 回复 `text`（条目 `key` 的）排成块：确实在的路径、行内代码里的网址变成链接。
    fn md(&self, key: &str, text: &str) -> Vec<MdBlock> {
        let spots = fr_core::md_link::scan(text);
        if self.writing != Some(key) {
            let mut want = self.want.borrow_mut();
            let mut asked = 0;
            for spot in &spots {
                if let Target::Path { path, .. } = &spot.target
                    && asked < LINKS_PER_ITEM
                    && !self.checked.contains_key(path)
                {
                    asked += 1;
                    want.push(path.clone());
                }
            }
        }
        let text = fr_core::md_link::rewrite(text, &spots, |spot| match &spot.target {
            Target::Url(_) => true,
            Target::Path { path, .. } => self.checked.get(path) == Some(&true),
        });
        md::parse(&text)
    }
}

impl Shared {
    /// 只看的归档：kuaid 推一份存下的整的就结束；不在干活，没有排着的话、要回答的事。
    pub(crate) fn archived(id: &str, cwd: &str, listener: Arc<dyn ChatListener>) -> Arc<Shared> {
        let shared = Shared::new(id, cwd, listener);
        shared.state.lock().unwrap().archived = true;
        shared
    }

    /// 放上只看的一段对话（不连主机）：定时任务一次运行的对话（`task.turn` 读出来的）。读不出的推
    /// 「连接中断」写原因。
    pub(crate) fn fill(self: &Arc<Self>, agent: Option<Program>, items: Result<Vec<Item>, String>) {
        let items = match items {
            Ok(items) => items,
            Err(reason) => return self.set_phase(TermPhase::Lost { reason }),
        };
        let cwd = self.state.lock().unwrap().cwd.clone();
        let mut info = agent::Info {
            status: Status::Idle,
            cwd,
            ..Default::default()
        };
        if let Some(agent) = agent {
            info.agent = agent;
        }
        let snapshot = agent::Snapshot {
            info,
            items,
            ..Default::default()
        };
        self.apply(vec![Event::Snapshot(Box::new(snapshot))]);
    }

    /// 放上休眠的终端里那个程序存的对话的最后一页（`term.transcript`）；更早的往回翻时经 `conn` 再取
    /// （[`ChatHandle::load_older`]）。读不出的推「连接中断」写原因。
    pub(crate) fn fill_page(
        self: &Arc<Self>,
        agent: Program,
        conn: Arc<Connection>,
        page: Result<agent::History, String>,
    ) {
        let page = match page {
            Ok(page) => page,
            Err(reason) => return self.set_phase(TermPhase::Lost { reason }),
        };
        let cwd = {
            let mut state = self.state.lock().unwrap();
            state.transcript = Some(conn);
            state.cwd.clone()
        };
        let snapshot = agent::Snapshot {
            info: agent::Info {
                agent,
                status: Status::Idle,
                cwd,
                ..Default::default()
            },
            items: page.items,
            first: page.first,
            ..Default::default()
        };
        self.apply(vec![Event::Snapshot(Box::new(snapshot))]);
    }

    pub(crate) fn new(id: &str, cwd: &str, listener: Arc<dyn ChatListener>) -> Arc<Shared> {
        Arc::new(Shared {
            id: id.to_string(),
            listener,
            state: Mutex::new(ChatState {
                chat: agent::State::default(),
                cwd: cwd.to_string(),
                conn: None,
                pump: None,
                ticker: None,
                attached: 0,
                loaded: false,
                paused: false,
                skew: 0,
                pending: None,
                phase: TermPhase::Connecting,
                scheduled: false,
                rows: Vec::new(),
                info: None,
                older: false,
                archived: false,
                transcript: None,
                links: Links::default(),
            }),
            out: Mutex::new(()),
        })
    }

    /// 会话的仓库根（临时会话的目录）：回复里的相对路径从这里、从程序的工作目录算。
    pub(crate) fn set_root(&self, root: &str) {
        self.state.lock().unwrap().links.root = root.to_string();
    }

    /// 问主机回复里的这些路径在不在（`want` 已记进 `asking`）；问到了重排。没连着就先不问。
    fn ask_links(self: &Arc<Self>, state: &ChatState, want: Vec<String>) {
        let conn = match (&state.conn, &state.transcript) {
            (Some(conn), _) | (None, Some(conn)) => conn.clone(),
            (None, None) => {
                // 没连着：等连上了排行时再问
                return;
            }
        };
        let cwd = match state.chat.info.work.is_empty() {
            true => cwd_of(state).to_string(),
            false => state.chat.info.work.clone(),
        };
        let root = match state.links.root.is_empty() {
            true => cwd.clone(),
            false => state.links.root.clone(),
        };
        let weak = Arc::downgrade(self);
        runtime().spawn(async move {
            let found = futures::future::join_all(want.into_iter().map(|path| {
                let (conn, root, cwd) = (&conn, &root, &cwd);
                async move {
                    let found = crate::files::locate(conn, root, cwd, &path).await.is_some();
                    (path, found)
                }
            }))
            .await;
            let Some(shared) = weak.upgrade() else {
                return;
            };
            {
                let mut state = shared.state.lock().unwrap();
                for (path, found) in found {
                    state.links.asking.remove(&path);
                    state.links.checked.insert(path, found);
                }
            }
            shared.schedule();
        });
    }

    /// 程序现在的工作目录：切了工作树的是那个（[`fr_core::agent::Info::work`]），没报的用会话列表里的。
    pub(crate) fn cwd_now(&self) -> String {
        let state = self.state.lock().unwrap();
        match state.chat.info.work.is_empty() {
            true => cwd_of(&state).to_string(),
            false => state.chat.info.work.clone(),
        }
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

    /// 接上（打开时、重连以后）：kuaid 先给整份，给到了是「已连接」。在后台先不接（不白收输出），回到
    /// 前台再接。
    pub(crate) fn attach(self: &Arc<Self>, conn: Arc<Connection>) {
        let stream = {
            let mut state = self.state.lock().unwrap();
            if let Some(pump) = state.pump.take() {
                pump.abort();
            }
            state.conn = Some(conn.clone());
            state.attached += 1;
            state.loaded = false;
            state.paused = !crate::term::foreground();
            match state.paused {
                true => None,
                false => Some((conn.agent_watch(&self.id), state.attached)),
            }
        };
        self.set_phase(TermPhase::Connecting);
        let Some((stream, round)) = stream else {
            return;
        };
        let pump = runtime().spawn(pump(Arc::downgrade(self), conn, stream, round));
        let mut state = self.state.lock().unwrap();
        if state.attached == round {
            state.pump = Some(pump);
        }
    }

    /// 切到后台：不再收（留着现在的样子），回到前台（[`Self::resume`]）再接。
    pub(crate) fn pause(&self) {
        let mut state = self.state.lock().unwrap();
        if let Some(pump) = state.pump.take() {
            pump.abort();
            state.attached += 1;
            state.paused = true;
        }
        if let Some(ticker) = state.ticker.take() {
            ticker.abort();
        }
    }

    /// 回到前台：在后台停下的接上。
    pub(crate) fn resume(self: &Arc<Self>) {
        let conn = {
            let mut state = self.state.lock().unwrap();
            match std::mem::take(&mut state.paused) {
                true => state.conn.clone(),
                false => None,
            }
        };
        if let Some(conn) = conn {
            self.attach(conn);
        }
    }

    /// 主机断开了：留着现在的样子，等重连后再接。
    pub(crate) fn detach(&self) {
        {
            let mut state = self.state.lock().unwrap();
            if let Some(pump) = state.pump.take() {
                pump.abort();
            }
            state.conn = None;
            state.paused = false;
            state.attached += 1;
        }
        self.set_phase(TermPhase::Connecting);
    }

    fn current(&self, round: u64) -> bool {
        self.state.lock().unwrap().attached == round
    }

    fn apply(self: &Arc<Self>, events: Vec<Event>) {
        let first = {
            let mut state = self.state.lock().unwrap();
            let first = !state.loaded;
            for event in events {
                if let Event::Snapshot(snapshot) = &event {
                    if snapshot.now > 0 {
                        state.skew = snapshot.now as i64 - now_ms() as i64;
                    }
                    state.loaded = true;
                }
                state.chat.apply(event);
            }
            first && state.loaded
        };
        if first {
            self.set_phase(TermPhase::Live);
        }
        self.schedule();
    }

    /// 变了：攒 [`FRAME`] 再交给界面。
    fn schedule(self: &Arc<Self>) {
        {
            let mut state = self.state.lock().unwrap();
            if state.scheduled {
                return;
            }
            state.scheduled = true;
        }
        let weak = Arc::downgrade(self);
        runtime().spawn(async move {
            tokio::time::sleep(FRAME).await;
            if let Some(shared) = weak.upgrade() {
                shared.push();
            }
        });
    }

    fn push(self: &Arc<Self>) {
        let out = self.out.lock().unwrap();
        let (from, rows, info, busy) = {
            let mut state = self.state.lock().unwrap();
            state.scheduled = false;
            if !state.loaded {
                return;
            }
            // 刚发的话已经在会话里了（或者排上了队）、等太久了：不再单独显示
            if let Some((text, at)) = &state.pending {
                let text = text.trim();
                let arrived = state.chat.items.iter().rev().take(8).any(
                    |item| matches!(&item.body, Body::User { text: said, .. } if said.trim() == text),
                ) || state.chat.info.queued.iter().any(|q| q.text.trim() == text);
                if arrived || at.elapsed() >= PENDING {
                    state.pending = None;
                }
            }
            // 又结束了一轮：问过不在的忘掉，下次排到时再问。按结束了几轮算：一轮很快的，两次排行之间
            // 就结束了，看不到它在干活
            let turns = (state.chat.items.iter())
                .filter(|item| matches!(item.body, Body::Turn { .. }))
                .count();
            if turns != state.links.turns {
                state.links.checked.retain(|_, found| *found);
                state.links.turns = turns;
            }
            let linker = Linker::new(&state);
            let rows = rows_with(&state, &linker);
            let want = linker.want.into_inner();
            let want: Vec<String> = want
                .into_iter()
                .filter(|path| state.links.asking.insert(path.clone()))
                .collect();
            if !want.is_empty() {
                self.ask_links(&state, want);
            }
            let info = info_of(&state);
            let from = state
                .rows
                .iter()
                .zip(&rows)
                .position(|(old, new)| old != new)
                .unwrap_or(state.rows.len().min(rows.len()));
            let changed_rows = from < rows.len() || rows.len() != state.rows.len();
            let tail = rows[from..].to_vec();
            state.rows = rows;
            let info_changed = state.info.as_ref() != Some(&info);
            state.info = Some(info.clone());
            let busy = info.busy;
            (
                changed_rows.then_some(from),
                tail,
                info_changed.then_some(info),
                busy,
            )
        };
        if let Some(from) = from {
            self.listener.rows_changed(from as u32, rows);
        }
        if let Some(info) = info {
            self.listener.info_changed(info);
        }
        drop(out);
        self.tick(busy);
    }

    /// 干活时每秒重算一次（「正在处理 · 12 秒」）；闲下来就停。
    fn tick(self: &Arc<Self>, busy: bool) {
        let mut state = self.state.lock().unwrap();
        match (busy, state.ticker.is_some()) {
            (true, false) => {
                let weak = Arc::downgrade(self);
                state.ticker = Some(runtime().spawn(async move {
                    loop {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        let Some(shared) = weak.upgrade() else {
                            return;
                        };
                        shared.schedule();
                    }
                }));
            }
            (false, true) => {
                if let Some(ticker) = state.ticker.take() {
                    ticker.abort();
                }
            }
            _ => {}
        }
    }

    fn conn(&self) -> Option<Arc<Connection>> {
        self.state.lock().unwrap().conn.clone()
    }

    /// 发出一个请求，没成功时告诉界面。
    fn call<F>(self: &Arc<Self>, call: F)
    where
        F: std::future::Future<Output = anyhow::Result<()>> + std::marker::Send + 'static,
    {
        let weak = Arc::downgrade(self);
        runtime().spawn(async move {
            if let Err(err) = call.await {
                log::warn!("对话：{err:#}");
                if let Some(shared) = weak.upgrade() {
                    shared.listener.failed(format!("{err:#}"));
                }
            }
        });
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        let state = self.state.get_mut().unwrap();
        for task in [state.pump.take(), state.ticker.take()]
            .into_iter()
            .flatten()
        {
            task.abort();
        }
    }
}

/// 收事件。断了、会话结束了、换了一轮接法就停。
async fn pump(
    weak: Weak<Shared>,
    conn: Arc<Connection>,
    mut stream: fr_channel::AgentStream,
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
            Ok(events) => shared.apply(events),
            Err(err) => {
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
    // 流正常结束：会话结束了（归档的推完整份就结束，不算）
    if let Some(shared) = weak.upgrade()
        && shared.current(round)
        && !shared.state.lock().unwrap().archived
    {
        shared.set_phase(TermPhase::exited());
    }
}

#[derive(uniffi::Object)]
pub struct ChatHandle {
    pub(crate) shared: Arc<Shared>,
}

#[uniffi::export]
impl ChatHandle {
    /// 说一句话（干活时说的排队或插进这一轮；休眠了的先恢复）。
    pub fn send(&self, text: String, images: Vec<ImageInput>) {
        let Some(conn) = self.shared.conn() else {
            return;
        };
        let images = images
            .into_iter()
            .map(|image| NewImage {
                mime: image.mime,
                data: fr_core::b64::encode(&image.data),
                name: image.name,
            })
            .collect();
        // 手机上没有对话的设置：照主机记着的
        let send = agent::Send {
            id: self.shared.id.clone(),
            text: text.clone(),
            images,
            ..Default::default()
        };
        self.shared.state.lock().unwrap().pending = Some((text, Instant::now()));
        self.shared.schedule();
        self.shared.call(conn.agent_send(&send));
    }

    /// 回答确认：选了 `choice`；`message` 是拒绝时附的话。
    pub fn answer(&self, ask: String, choice: String, message: String) {
        let Some(conn) = self.shared.conn() else {
            return;
        };
        let answer = Answer {
            id: self.shared.id.clone(),
            ask,
            choice,
            message,
            answers: Vec::new(),
        };
        self.shared.call(conn.agent_answer(&answer));
    }

    /// 回答提问：每个问题选的（或自己写的）；全空是跳过。
    pub fn answer_questions(&self, ask: String, answers: Vec<Vec<String>>) {
        let Some(conn) = self.shared.conn() else {
            return;
        };
        let answer = Answer {
            id: self.shared.id.clone(),
            ask,
            choice: String::new(),
            message: String::new(),
            answers,
        };
        self.shared.call(conn.agent_answer(&answer));
    }

    /// 停下这一轮。
    pub fn stop(&self) {
        if let Some(conn) = self.shared.conn() {
            self.shared.call(conn.agent_stop(&self.shared.id));
        }
    }

    /// 强制结束程序（未响应、停止未生效时）：这一轮按停下收尾，下一条消息接着这个对话。
    pub fn kill(&self) {
        if let Some(conn) = self.shared.conn() {
            self.shared.call(conn.agent_kill(&self.shared.id));
        }
    }

    /// 压缩对话（上下文满了时的按钮）。
    pub fn compact(&self) {
        if let Some(conn) = self.shared.conn() {
            self.shared.call(conn.agent_compact(&self.shared.id));
        }
    }

    /// 把出错的那一轮说的话再发一遍（`item` 是出错的那一条的 `key`）。
    pub fn retry(&self, item: String) {
        if let Some(conn) = self.shared.conn() {
            self.shared.call(conn.agent_retry(&self.shared.id, &item));
        }
    }

    /// 取消到点自动继续。
    pub fn cancel_resume(&self) {
        if let Some(conn) = self.shared.conn() {
            let set = Set {
                id: self.shared.id.clone(),
                cancel_resume: true,
                ..Set::default()
            };
            self.shared.call(conn.agent_set(&set));
        }
    }

    /// 换模型、思考深度、速度、模式时列的。
    pub fn settings(&self) -> ChatSettings {
        settings_of(&self.shared.state.lock().unwrap().chat)
    }

    /// 换一样（干活时下一次请求起生效）。会话报回来以后输入框上方跟着变。
    pub fn set(&self, change: ChatChange) {
        let Some(conn) = self.shared.conn() else {
            return;
        };
        let mut set = Set {
            id: self.shared.id.clone(),
            ..Set::default()
        };
        match change {
            ChatChange::Model { id } => set.model = Some(id),
            ChatChange::Effort { level } => set.effort = Some(level),
            ChatChange::Tier { id } => set.tier = Some(id),
            ChatChange::Mode { id } => set.mode = Some(id),
        }
        log::info!(
            "对话：换 {:?} {:?} {:?} {:?}",
            set.model,
            set.effort,
            set.tier,
            set.mode
        );
        let call = conn.agent_set(&set);
        self.shared.call(async move {
            call.await
                .map_err(|err| anyhow::anyhow!(tf!("更换失败：{err}", err = format!("{err:#}"))))
        });
    }

    /// 撤回还排着的一句，返回它（放回输入框）。要等主机回话，在 IO 线程上调。
    pub fn unqueue(&self, queued: String) -> Result<Unqueued, CoreError> {
        let conn = self.shared.conn().ok_or_else(|| CoreError::Failed {
            reason: tr("主机未连接").to_string(),
        })?;
        let (text, images) = runtime().block_on(conn.chat_unqueue(&self.shared.id, &queued))?;
        let images = images
            .into_iter()
            .filter_map(|image| {
                Some(ImageInput {
                    data: fr_core::b64::decode(&image.data)?,
                    mime: image.mime,
                    name: image.name,
                })
            })
            .collect();
        Ok(Unqueued { text, images })
    }

    /// 读更早的一段对话，接在前面（[`ChatInfo::older`] 时才有）。没读到告诉界面。
    pub fn load_older(&self) {
        let shared = &self.shared;
        let (conn, before, transcript) = {
            let mut state = shared.state.lock().unwrap();
            let transcript = state.transcript.is_some();
            let Some(conn) = state.transcript.clone().or_else(|| state.conn.clone()) else {
                return;
            };
            if state.older || state.chat.first == 0 {
                return;
            }
            state.older = true;
            (conn, state.chat.first, transcript)
        };
        shared.schedule();
        let ask = HistoryAsk {
            id: shared.id.clone(),
            before,
            limit: HISTORY_PAGE,
        };
        let call = match transcript {
            true => conn.term_transcript(&ask),
            false => conn.agent_history(&ask),
        };
        let weak = Arc::downgrade(shared);
        runtime().spawn(async move {
            let result = call.await;
            let Some(shared) = weak.upgrade() else {
                return;
            };
            let failed = {
                let mut state = shared.state.lock().unwrap();
                state.older = false;
                match result {
                    // 这期间整份重推过（重连）：对不上就不接
                    Ok(history) if state.chat.first == before => {
                        let mut items = history.items;
                        items.append(&mut state.chat.items);
                        state.chat.items = items;
                        state.chat.first = history.first;
                        None
                    }
                    Ok(_) => None,
                    Err(err) => Some(tf!("无法读取更早的对话：{err}", err = format!("{err:#}"))),
                }
            };
            if let Some(message) = failed {
                log::warn!("对话：{message}");
                shared.listener.failed(message);
            }
            shared.schedule();
        });
    }
}

// ---------- 排成一行行 ----------

/// 会话现在的工作目录（路径写成相对它的）。
fn cwd_of(state: &ChatState) -> &str {
    match state.chat.info.cwd.is_empty() {
        true => &state.cwd,
        false => &state.chat.info.cwd,
    }
}

/// 程序在干活、在等人回答。
fn live(state: &ChatState) -> bool {
    let chat = &state.chat;
    !state.archived
        && (chat.info.status.busy() || chat.info.status == Status::Waiting || !chat.asks.is_empty())
}

#[cfg(test)]
fn rows_of(state: &ChatState) -> Vec<ChatRow> {
    rows_with(state, &Linker::new(state))
}

fn rows_with(state: &ChatState, linker: &Linker) -> Vec<ChatRow> {
    let chat = &state.chat;
    let items = &chat.items;
    let ctx = Ctx {
        items,
        cwd: cwd_of(state),
        asked: chat.asks.first().map_or("", |ask| ask.item.as_str()),
    };
    let mut rows = Vec::new();
    for block in view::blocks(items, live(state)) {
        let turn = match block {
            Block::Plain(at) => {
                rows.extend(plain_row(state, at, linker));
                continue;
            }
            Block::Turn(turn) => turn,
        };
        let key = turn
            .first()
            .map_or(String::new(), |at| items[at].id.clone());
        if let Some(head) = turn.head
            && let Body::User { text, images } = &items[head].body
        {
            rows.push(ChatRow::User {
                key: items[head].id.clone(),
                text: text.clone(),
                images: images.len() as u32,
            });
        }
        if turn.end == End::Running {
            // 连着的几次工具调用只露最新的一步，点开列出这一段
            let lives = view::live(items, &turn.steps);
            let last = lives.len().checked_sub(1);
            for (index, live) in lives.into_iter().enumerate() {
                match live {
                    // 在等确认的那一步不另列一行：最下面「等待确认 · …」说了
                    Live::One(at) if ctx.waiting_in(turn.steps[at].items()).is_some() => {}
                    Live::One(at) => {
                        let step = step_view(&ctx, linker, &turn.steps[at]);
                        rows.push(ChatRow::Step {
                            key: step_key(items, &turn.steps[at]),
                            step,
                        });
                    }
                    Live::Run(run) => {
                        let line = ctx.run_line(&turn.steps, &run, Some(index) == last);
                        let first = &items[turn.steps[run[0]].first()].id;
                        rows.push(ChatRow::Run {
                            key: format!("{first}~run"),
                            line: line.into(),
                            steps: run
                                .iter()
                                .map(|&at| step_view(&ctx, linker, &turn.steps[at]))
                                .collect(),
                        });
                    }
                }
            }
            continue;
        }
        // 结束了：过程折成一行，计划和回答照常显示
        let has_steps = !turn.steps.is_empty();
        let has_body = !turn.plans.is_empty() || !turn.answer.is_empty();
        let fold = has_steps
            || (has_body && matches!(turn.end, End::Done(_)))
            || matches!(turn.end, End::Stopped(_) | End::Failed(_));
        if fold {
            let label = view::fold_label(turn.end, turn.tools(items));
            let tools = turn.tools(items);
            let label = match (matches!(turn.end, End::Done(_)), tools) {
                (true, n) if n > 0 => tf!("{label} · {n} 步", label, n = n.to_string()),
                _ => label,
            };
            rows.push(ChatRow::Fold {
                key: format!("{key}~fold"),
                label,
                failed: matches!(turn.end, End::Failed(_)),
                steps: turn
                    .steps
                    .iter()
                    .map(|step| step_view(&ctx, linker, step))
                    .collect(),
            });
        }
        for &at in turn.plans.iter() {
            if let Body::Plan { text } = &items[at].body {
                rows.push(ChatRow::Plan {
                    key: items[at].id.clone(),
                    md: linker.md(&items[at].id, text),
                });
            }
        }
        let mut answers = Vec::new();
        for &at in turn.answer.iter() {
            match &items[at].body {
                Body::Assistant { text } => {
                    answers.push(text.trim().to_string());
                    rows.push(ChatRow::Answer {
                        key: items[at].id.clone(),
                        md: linker.md(&items[at].id, text),
                    });
                }
                _ => rows.extend(plain_row(state, at, linker)),
            }
        }
        if !answers.is_empty() {
            rows.push(ChatRow::Copy {
                key: format!("{key}~copy"),
                text: answers.join("\n\n"),
            });
        }
        if view::has_changes(items, &turn.steps) {
            let files = view::changes(items, &turn.steps)
                .into_iter()
                .map(|change| {
                    file_view(
                        &view::short_path(&change.path, ctx.cwd),
                        change.op,
                        &change.hunks,
                        change.added,
                        change.removed,
                    )
                })
                .collect();
            rows.push(ChatRow::Changes {
                key: format!("{key}~changes"),
                files,
            });
        }
    }
    if state.archived {
        return rows;
    }
    let unqueue = (state.conn.as_ref()).is_some_and(|conn| conn.can(CAP_CHAT_UNQUEUE));
    for queued in &chat.info.queued {
        let text = match queued.images {
            0 => queued.text.clone(),
            n => tf!(
                "{text}（{n} 张图片）",
                text = queued.text.as_str(),
                n = n.to_string()
            ),
        };
        rows.push(ChatRow::Queued {
            key: queued.id.clone(),
            text,
            withdraw: unqueue && !queued.sent,
        });
    }
    if let Some((text, _)) = &state.pending {
        rows.push(ChatRow::Pending {
            key: "~pending".into(),
            text: text.clone(),
        });
    }
    rows
}

/// 最近一次用量到上限的那一条（之后没再说过话）：它写着什么时候自动继续，单独的那一行不再列。
fn resume_item(items: &[Item]) -> Option<usize> {
    let limit = |item: &Item| {
        matches!(
            item.body,
            Body::Error {
                fail: agent::Fail::Limit,
                ..
            }
        )
    };
    let at = items.iter().rposition(limit)?;
    let said_since = (items[at + 1..].iter()).any(|item| matches!(item.body, Body::User { .. }));
    (!said_since).then_some(at)
}

/// 一轮外的提示、出错，一轮最后的出错。出错先写原因，能处理的给按钮（最后一轮的、闲着时）。
fn plain_row(state: &ChatState, at: usize, linker: &Linker) -> Option<ChatRow> {
    let items = &state.chat.items;
    let item = &items[at];
    let info = &state.chat.info;
    match &item.body {
        Body::Notice { text, warn } => Some(ChatRow::Notice {
            key: item.id.clone(),
            text: text.clone(),
            warn: *warn,
        }),
        Body::Error {
            fail: agent::Fail::Limit,
            limit,
            resets,
            ..
        } => Some(ChatRow::Limit {
            key: item.id.clone(),
            head: view::limit_reached(limit).to_string(),
            resets: *resets,
            resume: info
                .resume
                .filter(|_| !state.archived && resume_item(items) == Some(at)),
        }),
        Body::Error { text, .. } => {
            let said_since =
                (items[at + 1..].iter()).any(|item| matches!(item.body, Body::User { .. }));
            let can = !state.archived
                && !said_since
                && !live(state)
                && (state.conn.as_ref()).is_some_and(|conn| conn.can(CAP_CHAT_RECOVER));
            let remedy = can.then(|| view::remedy(&item.body, info.agent)).flatten();
            let title = view::error_title(&item.body, info.agent, info.label()).unwrap_or_default();
            // 写了原因的，原话只留状态码和说明
            let text = match title.is_empty() {
                true => text.clone(),
                false => view::error_detail(text),
            };
            Some(ChatRow::Error {
                key: item.id.clone(),
                text,
                title,
                retry: remedy == Some(view::Remedy::Retry),
                compact: remedy == Some(view::Remedy::Compact),
            })
        }
        Body::Assistant { text } => Some(ChatRow::Answer {
            key: item.id.clone(),
            md: linker.md(&item.id, text),
        }),
        _ => None,
    }
}

fn step_key(items: &[Item], step: &Step) -> String {
    let id = &items[step.first()].id;
    match step {
        Step::One(_) => id.clone(),
        Step::Reads(_) => format!("{id}~reads"),
        Step::Edits(_) => format!("{id}~edits"),
    }
}

/// 过程里的一步：一行和点开看的。
fn step_view(ctx: &Ctx, linker: &Linker, step: &Step) -> StepView {
    let items = ctx.items;
    let key = step_key(items, step);
    let line = |detail: Option<StepDetail>| StepView::Line {
        key: key.clone(),
        line: ctx.step_line(step).into(),
        detail,
    };
    match step {
        Step::Reads(list) => match list.as_slice() {
            [one] => line(tool_detail(&items[*one])),
            list => line(Some(StepDetail::Lines {
                lines: list
                    .iter()
                    .map(|&at| ctx.reads_line(&[at]).into())
                    .collect(),
            })),
        },
        Step::Edits(list) => {
            let mut files = Vec::new();
            for &at in list {
                if let Body::Edit { files: edits, .. } = &items[at].body {
                    files.extend(edits.iter().map(|file| {
                        file_view(
                            &view::short_path(&file.path, ctx.cwd),
                            file.op,
                            &file.hunks,
                            file.added,
                            file.removed,
                        )
                    }));
                }
            }
            let detail = (!files.iter().all(|file| file.lines.is_empty()))
                .then_some(StepDetail::Diff { files });
            line(detail)
        }
        Step::One(at) => {
            let item = &items[*at];
            match &item.body {
                Body::Assistant { text } => StepView::Say {
                    md: linker.md(&item.id, text),
                    key,
                },
                Body::Plan { text } => StepView::Line {
                    key: key.clone(),
                    line: Line {
                        mono: false,
                        ..Line::new(Glyph::ListTodo, tr("计划"), "")
                    }
                    .into(),
                    detail: Some(StepDetail::Markdown {
                        md: linker.md(&item.id, text),
                    }),
                },
                Body::Notice { text, warn } => StepView::Note {
                    key,
                    text: text.clone(),
                    warn: *warn,
                    error: false,
                },
                Body::Error { text, .. } => StepView::Note {
                    key,
                    text: text.clone(),
                    warn: false,
                    error: true,
                },
                Body::Reasoning { text } => {
                    line((!text.trim().is_empty()).then(|| StepDetail::Text {
                        text: text.trim().to_string(),
                    }))
                }
                Body::Todo { todos } => line((!todos.is_empty()).then(|| {
                    StepDetail::Todos {
                        todos: todos
                            .iter()
                            .map(|todo| TodoView {
                                text: todo.text.clone(),
                                state: match todo.state {
                                    TodoState::Done => TodoMark::Done,
                                    TodoState::Active => TodoMark::Active,
                                    _ => TodoMark::Pending,
                                },
                            })
                            .collect(),
                    }
                })),
                _ => line(tool_detail(item)),
            }
        }
    }
}

/// 命令、工具点开看的：命令（多行的）、参数、输出的最后几行。
fn tool_detail(item: &Item) -> Option<StepDetail> {
    let (command, output, note) = match &item.body {
        Body::Command {
            command,
            detail,
            output,
            ..
        } => {
            let command = match command.lines().count() > 1 {
                true => command.clone(),
                false => String::new(),
            };
            (command, output.as_str(), detail.clone())
        }
        Body::Tool { input, output, .. } => (pretty_json(input), output.as_str(), String::new()),
        _ => return None,
    };
    let output = tail(output, OUTPUT_LINES);
    if command.is_empty() && output.trim().is_empty() && note.is_empty() {
        return None;
    }
    Some(StepDetail::Output {
        command,
        output,
        note,
    })
}

/// 参数 JSON 排成好看的；不是 JSON 的原样。
fn pretty_json(input: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(input) {
        Ok(serde_json::Value::Object(map)) if map.is_empty() => String::new(),
        Ok(value) => serde_json::to_string_pretty(&value).unwrap_or_else(|_| input.to_string()),
        Err(_) => input.trim().to_string(),
    }
}

/// 最后 `max` 行（前面省掉的写一行「…」）。
fn tail(text: &str, max: usize) -> String {
    let text = text.trim_end();
    let lines: Vec<&str> = text.lines().collect();
    match lines.len() > max {
        true => format!("…\n{}", lines[lines.len() - max..].join("\n")),
        false => text.to_string(),
    }
}

fn file_view(path: &str, op: EditOp, hunks: &[Hunk], added: u32, removed: u32) -> FileView {
    let (icon, _) = view::edit_verb(op);
    let mut lines = Vec::new();
    let mut total = 0usize;
    for (index, hunk) in hunks.iter().enumerate() {
        let parsed: Vec<(DiffKind, &str)> = hunk
            .lines
            .iter()
            .map(|line| match line.split_at_checked(1) {
                Some(("+", rest)) => (DiffKind::Add, rest),
                Some(("-", rest)) => (DiffKind::Remove, rest),
                Some((_, rest)) => (DiffKind::Context, rest),
                None => (DiffKind::Context, ""),
            })
            .collect();
        let count = |skip: DiffKind| parsed.iter().filter(|(kind, _)| *kind != skip).count() as u32;
        // 不知道从第几行起的（0）不编行号
        let known = hunk.old_start > 0 || hunk.new_start > 0;
        let (mut old_no, mut new_no) = (hunk.old_start as u32, hunk.new_start as u32);
        let head = hunk_line(
            (hunk.old_start as u32, count(DiffKind::Add)),
            (hunk.new_start as u32, count(DiffKind::Remove)),
            "",
            index == 0,
        );
        for line in head
            .into_iter()
            .chain(parsed.into_iter().map(|(kind, text)| {
                let no = match kind {
                    DiffKind::Remove => {
                        old_no += 1;
                        old_no - 1
                    }
                    DiffKind::Add => {
                        new_no += 1;
                        new_no - 1
                    }
                    _ => {
                        old_no += 1;
                        new_no += 1;
                        new_no - 1
                    }
                };
                DiffLine {
                    kind,
                    text: text.to_string(),
                    no: if known { no } else { 0 },
                }
            }))
        {
            total += 1;
            if lines.len() < DIFF_LINES {
                lines.push(line);
            }
        }
    }
    FileView {
        path: path.to_string(),
        icon: icon.into(),
        added,
        removed,
        more: total.saturating_sub(lines.len()) as u32,
        lines,
    }
}

// ---------- 状态和要回答的 ----------

fn info_of(state: &ChatState) -> ChatInfo {
    let chat = &state.chat;
    let info = &chat.info;
    let ctx = Ctx {
        items: &chat.items,
        cwd: cwd_of(state),
        asked: chat.asks.first().map_or("", |ask| ask.item.as_str()),
    };
    let model = current_model(chat);
    let model_name = match model {
        Some(model) => model.label().to_string(),
        None if !info.model.is_empty() => view::model_label(&info.model),
        None => tr("默认模型").to_string(),
    };
    // 模型不能选思考深度时不写（同电脑版）
    let effort = match model.is_some_and(|model| !model.efforts.is_empty()) {
        true => info.effort.clone(),
        false => String::new(),
    };
    let tier = match (model, current_tier(chat)) {
        (Some(model), Some(id)) if id != TIER_STANDARD => {
            let name = (model.tiers.iter())
                .find(|tier| tier.id == id)
                .map_or("", |tier| tier.name.as_str());
            view::tier_label(&id, name)
        }
        _ => String::new(),
    };
    let mode = match modes(chat).len() > 1 {
        true => Some(mode_view(info.agent, &current_mode(chat))),
        false => None,
    };
    ChatInfo {
        status: match info.status {
            Status::Starting => ChatStatus::Starting,
            Status::Idle => ChatStatus::Idle,
            Status::Running => ChatStatus::Running,
            Status::Waiting => ChatStatus::Waiting,
            Status::Stopped | Status::Other => ChatStatus::Stopped,
            Status::Failed => ChatStatus::Failed,
        },
        agent: info.label().to_string(),
        model: model_name,
        effort,
        tier,
        mode,
        error: info.error.clone(),
        slept: info.slept,
        busy: live(state),
        steer: chat.caps.steer,
        activity: activity(state, &ctx),
        resume_at: info
            .resume
            .filter(|_| !state.archived && !live(state) && resume_item(&chat.items).is_none()),
        asks: match state.archived {
            true => Vec::new(),
            false => (chat.asks.iter())
                .map(|ask| ask_view(&ctx, info.label(), ask))
                .collect(),
        },
        older: chat.first > 0,
        loading_older: state.older,
    }
}

// ---------- 模型、思考深度、速度、模式（同电脑版输入框下方那一排） ----------

/// 现在的模型（能力里列着的）：选过的，没选过是程序默认的。
fn current_model(chat: &agent::State) -> Option<&agent::Model> {
    match chat.info.model.is_empty() {
        false => chat.caps.model(&chat.info.model),
        true => chat.caps.models.iter().find(|model| model.default),
    }
}

/// 现在的速度档（模型有速度档时）：会话报的；没报按程序设置里的算。
fn current_tier(chat: &agent::State) -> Option<String> {
    let model = current_model(chat).filter(|model| !model.tiers.is_empty())?;
    let tier = &chat.info.tier;
    let fallback = match tier.is_empty() {
        true => chat.caps.tier.as_str(),
        false => "",
    };
    Some(view::tier_in(model, tier, fallback))
}

/// 现在的模式：选过的，没选过是程序默认的。
fn current_mode(chat: &agent::State) -> String {
    if !chat.info.mode.is_empty() {
        return chat.info.mode.clone();
    }
    (chat.caps.modes.iter())
        .find(|mode| mode.default)
        .map_or("supervised", |mode| mode.id.as_str())
        .to_string()
}

/// 程序能切的模式（认得的那几种，按固定的先后）。
fn modes(chat: &agent::State) -> Vec<ModeView> {
    (view::MODES.iter())
        .filter(|mode| chat.caps.modes.iter().any(|m| m.id == mode.id))
        .map(|mode| mode_view(chat.info.agent, mode.id))
        .collect()
}

pub(crate) fn mode_view(agent: Program, id: &str) -> ModeView {
    ModeView {
        id: id.to_string(),
        name: view::mode_text(id).map_or(id.to_string(), |mode| tr(mode.name).to_string()),
        about: tr(view::mode_about(agent, id)).to_string(),
    }
}

fn settings_of(chat: &agent::State) -> ChatSettings {
    let model = current_model(chat);
    let modes = modes(chat);
    let many = modes.len() > 1;
    ChatSettings {
        models: chat.caps.models.iter().map(model_view).collect(),
        model: model.map_or(String::new(), |model| model.id.clone()),
        efforts: model.map(agent::effort_levels).unwrap_or_default(),
        effort: chat.info.effort.clone(),
        tiers: (model.map(view::tier_choices).unwrap_or_default().iter())
            .map(|tier| TierView {
                id: tier.id.clone(),
                name: view::tier_label(&tier.id, &tier.name),
            })
            .collect(),
        tier: current_tier(chat).unwrap_or_default(),
        mode: match many {
            true => current_mode(chat),
            false => String::new(),
        },
        modes: match many {
            true => modes,
            false => Vec::new(),
        },
    }
}

/// 最下面进行中的那一行（电脑版对话页最下面同一句）。
fn activity(state: &ChatState, ctx: &Ctx) -> Option<Activity> {
    if state.archived {
        return None;
    }
    let chat = &state.chat;
    let host_now = (now_ms() as i64 + state.skew).max(0) as u64;
    if let Some(wait) = &chat.info.wait {
        let waited = host_now.saturating_sub(wait.since) / 1000;
        return Some(Activity {
            kind: ActivityKind::Proxy,
            text: tf!(
                "等待代理就绪 · {proxy} · {time}",
                proxy = wait.proxy,
                time = fr_core::task_text::duration(waited)
            ),
            stop: false,
            kill: false,
        });
    }
    if !live(state) {
        return None;
    }
    let info = &chat.info;
    let can_kill = (state.conn.as_ref()).is_some_and(|conn| conn.can(CAP_CHAT_RECOVER));
    // 点了停止十秒还没停下、好一会儿没有任何输出：可以强制结束
    if info.stuck {
        return Some(Activity {
            kind: ActivityKind::Alert,
            text: tr("停止未生效").to_string(),
            stop: false,
            kill: can_kill,
        });
    }
    if info.stopping.is_some() {
        return Some(Activity {
            kind: ActivityKind::Busy,
            text: tr("正在停止…").to_string(),
            stop: false,
            kill: false,
        });
    }
    if let Some(ask) = chat.asks.first() {
        let (kind, text) = match &ask.kind {
            AskKind::Question { .. } | AskKind::Compact { .. } => {
                (ActivityKind::Answer, tr("等待回答").to_string())
            }
            AskKind::Plan { .. } => (ActivityKind::Plan, tr("等待确认计划").to_string()),
            _ => (
                ActivityKind::Waiting,
                match ctx.ask_doing(ask) {
                    Some(what) => tf!("等待确认 · {what}", what),
                    None => tr("等待确认").to_string(),
                },
            ),
        };
        return Some(Activity {
            kind,
            text,
            stop: false,
            kill: false,
        });
    }
    if let Some(since) = info.silent {
        return Some(Activity {
            kind: ActivityKind::Alert,
            text: view::silent_line(since, host_now),
            stop: true,
            kill: can_kill,
        });
    }
    let starting = info.status == Status::Starting;
    let text = match (&info.compacting, &info.retry) {
        (Some(at), _) => tf!(
            "正在压缩对话 · {n} 秒",
            n = (host_now.saturating_sub(*at) / 1000).to_string()
        ),
        (None, Some(retry)) => view::retry_line(retry, host_now),
        _ if starting => tf!("正在启动 {name}…", name = info.label()),
        _ => {
            let secs = info
                .turn
                .map_or(0, |start| host_now.saturating_sub(start) / 1000);
            tf!("正在处理 · {n} 秒", n = secs.to_string())
        }
    };
    Some(Activity {
        kind: ActivityKind::Busy,
        text,
        stop: !starting,
        kill: false,
    })
}

/// 让人选一样的卡片（[`AskViewKind::Approve`] 的 `custom`）：第一个选项是主按钮，取消的那个是次按钮，
/// 其余的列在下面；都写选项自己的说法（空着的按类别写）。
fn custom_split(
    choices: &[agent::Choice],
) -> (Option<ChoiceView>, Option<ChoiceView>, Vec<ChoiceView>) {
    let shown = |choice: &agent::Choice| ChoiceView {
        id: choice.id.clone(),
        label: match choice.label.trim() {
            "" => view::choice_label(choice.kind, "", false),
            label => label.to_string(),
        },
        lasting: lasting(choice.kind, "", false),
    };
    let Some((first, rest)) = choices.split_first() else {
        return (None, None, Vec::new());
    };
    let deny = rest.iter().find(|choice| choice.kind == ChoiceKind::Deny);
    let others = (rest.iter())
        .filter(|choice| Some(&choice.id) != deny.map(|deny| &deny.id))
        .map(shown)
        .collect();
    (Some(shown(first)), deny.map(shown), others)
}

pub(crate) fn ask_view(ctx: &Ctx, agent: &str, ask: &Ask) -> AskView {
    let split = |choices: &[agent::Choice], plan: bool| {
        let allow = choices
            .iter()
            .find(|choice| choice.kind == ChoiceKind::Allow)
            .or_else(|| choices.first());
        let deny = choices
            .iter()
            .find(|choice| choice.kind == ChoiceKind::Deny);
        let view = |choice: &agent::Choice| ChoiceView {
            id: choice.id.clone(),
            label: view::choice_label(choice.kind, &choice.label, plan),
            lasting: lasting(choice.kind, &choice.label, plan),
        };
        let others = choices
            .iter()
            .filter(|choice| {
                Some(&choice.id) != allow.map(|c| &c.id) && Some(&choice.id) != deny.map(|c| &c.id)
            })
            .map(view)
            .collect();
        (allow.map(view), deny.map(view), others)
    };
    let kind = match &ask.kind {
        AskKind::Approve {
            detail,
            choices,
            custom,
            ..
        } => {
            let (allow, deny, others) = match custom {
                true => custom_split(choices),
                false => split(choices, false),
            };
            let detail = match ctx.repeats(ask, detail) {
                true => String::new(),
                false => detail.clone(),
            };
            let (what, files, shell) = match ctx.item(&ask.item).map(|item| &item.body) {
                Some(body) if let Some(command) = view::command_of(body) => {
                    (command.to_string(), Vec::new(), true)
                }
                Some(Body::Edit { files, .. }) => (
                    String::new(),
                    files
                        .iter()
                        .map(|file| {
                            file_view(
                                &view::short_path(&file.path, ctx.cwd),
                                file.op,
                                &file.hunks,
                                file.added,
                                file.removed,
                            )
                        })
                        .collect(),
                    false,
                ),
                Some(Body::Tool { target, .. }) => (target.clone(), Vec::new(), false),
                _ => (String::new(), Vec::new(), false),
            };
            AskViewKind::Approve {
                title: ctx.ask_title(ask),
                what,
                files,
                detail,
                allow,
                deny,
                others,
                custom: *custom,
                shell,
            }
        }
        AskKind::Plan { text, choices } => {
            let (allow, deny, others) = split(choices, true);
            AskViewKind::Plan {
                md: md::parse(text),
                allow,
                deny,
                others,
            }
        }
        AskKind::Question { questions } => AskViewKind::Question {
            title: tf!("{name} 的提问", name = agent),
            questions: questions
                .iter()
                .map(|question| QuestionView {
                    header: question.header.clone(),
                    text: question.text.clone(),
                    options: question
                        .options
                        .iter()
                        .map(|option| OptionView {
                            label: option.label.clone(),
                            detail: option.detail.clone(),
                        })
                        .collect(),
                    multi: question.multi,
                    other: question.other,
                })
                .collect(),
        },
        AskKind::Compact { idle, tokens } => AskViewKind::Compact {
            title: ctx.ask_title(ask),
            detail: view::compact_ask_detail(*idle, *tokens),
            compact: ChoiceView {
                id: agent::COMPACT.to_string(),
                label: tr("压缩后继续").to_string(),
                lasting: None,
            },
            keep: ChoiceView {
                id: agent::KEEP.to_string(),
                label: tr("保留全部").to_string(),
                lasting: None,
            },
        },
        AskKind::Unknown => AskViewKind::Question {
            title: tr("需要确认").to_string(),
            questions: Vec::new(),
        },
    };
    AskView {
        id: ask.id.clone(),
        kind,
    }
}

#[cfg(test)]
mod tests {
    use super::{ChatRow, ChatState, DiffKind, file_view, info_of, rows_of, settings_of};
    use fr_core::agent::{self, Body, EditOp, Hunk, Item, TIER_STANDARD, ToolClass, TurnEnd};

    fn item(id: &str, body: Body) -> Item {
        Item {
            id: id.into(),
            body,
            ..Default::default()
        }
    }

    fn state(items: Vec<Item>) -> ChatState {
        ChatState {
            chat: agent::State {
                items,
                ..agent::State::default()
            },
            cwd: "/w".into(),
            conn: None,
            pump: None,
            ticker: None,
            attached: 0,
            loaded: true,
            paused: false,
            skew: 0,
            pending: None,
            phase: crate::term::TermPhase::Live,
            scheduled: false,
            rows: Vec::new(),
            info: None,
            older: false,
            archived: false,
            transcript: None,
            links: super::Links::default(),
        }
    }

    #[test]
    fn 输入框上方的模型_思考深度_速度_模式() {
        let mut chat = state(Vec::new());
        chat.chat.info.agent = fr_core::program::Program::CODEX;
        chat.chat.caps = agent::Caps {
            models: vec![
                agent::Model {
                    id: "sol".into(),
                    name: "Sol".into(),
                    efforts: vec!["low".into(), "high".into()],
                    tiers: vec![agent::Tier {
                        id: "priority".into(),
                        name: "Fast".into(),
                        ..Default::default()
                    }],
                    default: true,
                    ..Default::default()
                },
                agent::Model {
                    id: "astra".into(),
                    ..Default::default()
                },
            ],
            modes: ["supervised", "edits", "auto", "full"]
                .map(|id| agent::Mode {
                    id: id.into(),
                    default: id == "auto",
                })
                .to_vec(),
            tier: "priority".into(),
            ..Default::default()
        };
        chat.chat.info.effort = "high".into();
        let info = info_of(&chat);
        assert_eq!(info.model, "Sol", "没选过模型是程序默认的");
        assert_eq!(info.effort, "high");
        assert_eq!(info.tier, "快速", "会话没报速度：按程序设置里的");
        assert_eq!(info.mode.map(|mode| mode.id), Some("auto".to_string()));
        let settings = settings_of(&chat.chat);
        assert_eq!(settings.model, "sol");
        assert_eq!(settings.efforts, ["", "low", "high"]);
        let tiers: Vec<_> = settings.tiers.iter().map(|tier| tier.id.as_str()).collect();
        assert_eq!(tiers, [TIER_STANDARD, "priority"]);
        assert_eq!((settings.modes.len(), settings.mode.as_str()), (4, "auto"));

        // 换成不能选思考深度、没有速度的模型
        chat.chat.info.model = "astra".into();
        let info = info_of(&chat);
        assert_eq!(info.model, "astra");
        assert_eq!((info.effort.as_str(), info.tier.as_str()), ("", ""));
        // 只有一种模式：不列
        chat.chat.caps.modes.truncate(1);
        assert!(info_of(&chat).mode.is_none());
        assert!(settings_of(&chat.chat).modes.is_empty());
    }

    #[test]
    fn 让人选一样的卡片_第一个是主按钮_按钮写选项的说法() {
        use fr_core::agent::{Choice, ChoiceKind};
        let choice = |id: &str, kind, label: &str| Choice {
            id: id.into(),
            kind,
            label: label.into(),
        };
        let (allow, deny, others) = super::custom_split(&[
            choice("term", ChoiceKind::Other, "在终端中登录：Terminal"),
            choice("kuai-login-done", ChoiceKind::Allow, "已登录"),
            choice("kuai-login-no", ChoiceKind::Deny, "取消"),
        ]);
        assert_eq!(
            allow.map(|c| c.label).as_deref(),
            Some("在终端中登录：Terminal")
        );
        assert_eq!(deny.map(|c| c.label).as_deref(), Some("取消"));
        let others: Vec<String> = others.into_iter().map(|c| c.label).collect();
        assert_eq!(others, ["已登录"]);
    }

    #[test]
    fn 结束了的一轮_问话_折叠_回答_复制() {
        let items = vec![
            item(
                "u1",
                Body::User {
                    text: "看看".into(),
                    images: Vec::new(),
                },
            ),
            item(
                "r1",
                Body::Tool {
                    class: ToolClass::Read,
                    name: "Read".into(),
                    target: "/w/src/a.rs".into(),
                    detail: String::new(),
                    input: String::new(),
                    output: "fn a() {}".into(),
                },
            ),
            item(
                "t1",
                Body::Assistant {
                    text: "**好了**".into(),
                },
            ),
            item(
                "k1",
                Body::Turn {
                    ms: 2500,
                    outcome: TurnEnd::Done,
                },
            ),
        ];
        let rows = rows_of(&state(items));
        let kinds: Vec<&str> = rows
            .iter()
            .map(|row| match row {
                ChatRow::User { .. } => "user",
                ChatRow::Fold { .. } => "fold",
                ChatRow::Answer { .. } => "answer",
                ChatRow::Copy { .. } => "copy",
                _ => "other",
            })
            .collect();
        assert_eq!(kinds, ["user", "fold", "answer", "copy"]);
        let ChatRow::Fold { label, steps, .. } = &rows[1] else {
            panic!()
        };
        assert_eq!(label, "用时 2.5 秒 · 1 步");
        let super::StepView::Line { line, detail, .. } = &steps[0] else {
            panic!()
        };
        assert_eq!(
            (line.verb.as_str(), line.target.as_str()),
            ("读取", "src/a.rs")
        );
        assert!(detail.is_some());
    }

    #[test]
    fn 归档的对话_不在干活_没有排着的话和要回答的事() {
        use fr_core::agent::{Ask, AskKind, Queued, Status};
        let items = vec![
            item(
                "u1",
                Body::User {
                    text: "跑测试".into(),
                    images: Vec::new(),
                },
            ),
            item(
                "r1",
                Body::Tool {
                    class: ToolClass::Read,
                    name: "Read".into(),
                    target: "/w/a.rs".into(),
                    detail: String::new(),
                    input: String::new(),
                    output: String::new(),
                },
            ),
        ];
        let mut chat = state(items);
        chat.chat.info.status = Status::Running;
        chat.chat.info.resume = Some(1);
        chat.chat.info.queued.push(Queued {
            id: "q1".into(),
            text: "再看看".into(),
            images: 0,
            sent: false,
        });
        chat.chat.asks.push(Ask {
            id: "k1".into(),
            item: String::new(),
            kind: AskKind::Question {
                questions: Vec::new(),
            },
        });
        let queued =
            |rows: &[ChatRow]| rows.iter().any(|row| matches!(row, ChatRow::Queued { .. }));
        assert!(queued(&rows_of(&chat)));
        assert!(!info_of(&chat).asks.is_empty());
        chat.archived = true;
        assert!(!queued(&rows_of(&chat)));
        let info = info_of(&chat);
        assert!(info.asks.is_empty());
        assert!(!info.busy);
        assert!(info.activity.is_none());
        assert!(info.resume_at.is_none());
    }

    #[test]
    fn 改动带行号和段头_不知道起始行的不编号() {
        let lines = |hunk: &[&str]| hunk.iter().map(|line| line.to_string()).collect();
        let hunks = [
            Hunk {
                old_start: 88,
                new_start: 88,
                lines: lines(&[" a", "-b", "+c", "+d", " e"]),
            },
            Hunk {
                old_start: 0,
                new_start: 0,
                lines: lines(&["-x"]),
            },
        ];
        let view = file_view("/w/a.py", EditOp::Update, &hunks, 2, 2);
        let got: Vec<(DiffKind, &str, u32)> = view
            .lines
            .iter()
            .map(|line| (line.kind, line.text.as_str(), line.no))
            .collect();
        assert_eq!(
            got,
            [
                (DiffKind::Hunk, "@@ -88,3 +88,4 @@", 0),
                (DiffKind::Context, "a", 88),
                (DiffKind::Remove, "b", 89),
                (DiffKind::Add, "c", 89),
                (DiffKind::Add, "d", 90),
                (DiffKind::Context, "e", 91),
                (DiffKind::Gap, "", 0),
                (DiffKind::Remove, "x", 0),
            ]
        );
        assert_eq!(view.more, 0);
    }

    /// 回复里的路径：问过确实在的变成链接，不在的、没问过的照原样；没问过的记下要问。
    #[test]
    fn 回复里在的路径变成链接() {
        let mut chat = state(vec![
            item(
                "u",
                Body::User {
                    text: "出原型".into(),
                    images: Vec::new(),
                },
            ),
            item(
                "a",
                Body::Assistant {
                    text: "原型：`docs/a.html`，旧的 `docs/old.html`，说明 docs/spec.md。".into(),
                },
            ),
            item(
                "t",
                Body::Turn {
                    ms: 1000,
                    outcome: TurnEnd::default(),
                },
            ),
        ]);
        chat.links.checked.insert("docs/a.html".into(), true);
        chat.links.checked.insert("docs/old.html".into(), false);
        let linker = super::Linker::new(&chat);
        let rows = super::rows_with(&chat, &linker);
        let links: Vec<String> = rows
            .iter()
            .filter_map(|row| match row {
                ChatRow::Answer { md, .. } => Some(md),
                _ => None,
            })
            .flatten()
            .flat_map(|block| block.spans.iter())
            .filter(|span| !span.link.is_empty())
            .map(|span| format!("{}={}", span.text, span.link))
            .collect();
        assert_eq!(
            links,
            vec!["docs/a.html=kuai:p:0:0:docs/a.html".to_string()]
        );
        assert_eq!(linker.want.into_inner(), vec!["docs/spec.md".to_string()]);
    }
}
