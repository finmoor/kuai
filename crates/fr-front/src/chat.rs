//! 一个对话会话排成一行行（[`ChatRow`]）：kuaid 推来的事件并进 [`fr_core::agent::State`]，照电脑版、
//! 手机同一套规则（[`fr_core::agent_view`]）排。照 `fr-mobile/src/chat.rs` 改写的：去掉了连接和线程
//! （网页的连接在 TypeScript 里），回答、计划给 Markdown 原文（由浏览器排）。两边重复的这部分以后
//! 收成一个共用的包。
//!
//! 进行中那一行（「正在处理 · 12 秒」「等待确认 · …」）和要回答的事（确认、提问、计划）放在
//! [`ChatInfo`] 里，干活时界面每秒重取一次。

use std::time::Duration;

use fr_core::agent::{
    self, Ask, AskKind, Body, ChoiceKind, EditOp, Hunk, Item, Status, TIER_STANDARD, TodoState,
    ToolClass,
};
use fr_core::agent_view::{self as view, Block, Ctx, End, Glyph, Line, Live, PickShape, Step};
use fr_core::i18n::tr;
use fr_core::program::Program;
use fr_core::tf;
use web_time::Instant;

use crate::board::now_ms;
use crate::links::{LinkAsk, Linker, Links};
use crate::mods::{ModTree, PaneTab};

/// 命令、工具的输出最多给最后这么多行（同电脑版 `MAX_LINES`）
const OUTPUT_LINES: usize = 80;
/// 一个文件的对比最多给这么多行，段头不算（同电脑版 `MAX_LINES`）
const DIFF_LINES: usize = 80;
/// 刚发的话多久还没出现在会话里就不再淡显（同电脑版 `PENDING_MAX`）
const PENDING: Duration = Duration::from_secs(5);
/// 「显示更早的对话」一次读这么多条（同电脑版）
pub const HISTORY_PAGE: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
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
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StepView {
    /// 一步：一行，点开看 `detail`（没有的不能点）
    Line {
        key: String,
        line: LineView,
        detail: Option<StepDetail>,
    },
    /// 折起来的过程里连着的几次工具调用，合成一行，点开是各步
    Run {
        key: String,
        line: LineView,
        steps: Vec<StepView>,
    },
    /// 过程中间说的话、思考
    Say { key: String, md: String },
    /// 过程里的提示、出错
    Note {
        key: String,
        text: String,
        warn: bool,
        error: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StepDetail {
    /// 命令（一行里没写全的才给）、输出的最后几行、用时；`cut`：输出前面没给的行数（`output` 开头那行
    /// 「…」代替它们）；`images`：结果里的图，`chat.image` 用 `id` 取
    Output {
        command: String,
        output: String,
        note: String,
        cut: u32,
        images: Vec<ImageRef>,
    },
    /// 计划的内容
    Markdown {
        md: String,
    },
    /// 子任务：做的各步（每步一行）、前面没给的步数怎么说（都给了是空的）、最后答的；`sub`：它自己那个对话的编号
    /// （`chat.watch`、`chat.history` 带着看整段），看不了的是空的
    Agent {
        lines: Vec<LineView>,
        note: String,
        md: String,
        sub: String,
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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct FileView {
    pub path: String,
    pub icon: StepIcon,
    pub added: u32,
    pub removed: u32,
    pub lines: Vec<DiffLine>,
    /// 没给的行数
    pub more: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct DiffLine {
    pub kind: DiffKind,
    pub text: String,
    /// 行号：删掉的行是旧文件的，别的是新文件的；不知道是 0
    pub no: u32,
    /// 旧、新文件里的行号（同电脑版对比的两列）：加的没有旧的、删的没有新的，不知道是 0
    #[serde(default)]
    pub old: u32,
    #[serde(default)]
    pub new: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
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
pub fn hunk_line(old: (u32, u32), new: (u32, u32), section: &str, first: bool) -> Option<DiffLine> {
    if old.0 == 0 && new.0 == 0 {
        return (!first).then(|| DiffLine {
            kind: DiffKind::Gap,
            text: String::new(),
            no: 0,
            old: 0,
            new: 0,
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
        old: 0,
        new: 0,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct TodoView {
    pub text: String,
    pub state: TodoMark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum TodoMark {
    Pending,
    Active,
    Done,
    /// 不用做了
    Skipped,
    /// 没做成
    Failed,
}

pub fn todo_views(todos: &[agent::Todo]) -> Vec<TodoView> {
    let view = |todo: &agent::Todo| TodoView {
        text: todo.text.clone(),
        state: match todo.state {
            TodoState::Done => TodoMark::Done,
            TodoState::Active => TodoMark::Active,
            TodoState::Skipped => TodoMark::Skipped,
            TodoState::Failed => TodoMark::Failed,
            TodoState::Pending | TodoState::Other => TodoMark::Pending,
        },
    };
    todos.iter().map(view).collect()
}

/// 对话里附的一张图。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ImageRef {
    pub id: String,
    pub name: String,
}

/// 发来的一个文件，列成卡片。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SentView {
    pub name: String,
    /// `HTML · 12 KB`
    pub note: String,
    /// 点了打开它：同回复里的链接
    pub link: String,
}

/// 对话里的一行。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChatRow {
    User {
        key: String,
        text: String,
        /// 附的图：`chat.image` 用 `id` 取
        images: Vec<ImageRef>,
        /// 没交给程序（程序退出、启动失败、被拒收）：下面标「未送达」
        undelivered: bool,
        /// 几点说的（1970 年以来的毫秒），悬停、长按时写；不知道的是 0
        at: u64,
    },
    /// 别的会话发来的（[`fr_core::mail`]），画成卡片
    Mail {
        key: String,
        /// 发来的会话的会话号；点了打开它
        number: String,
        /// 那个会话叫什么
        name: String,
        /// 右上角写的：主机、是不是回复
        tail: String,
        /// 是送回来的回复（或没答成的原因），不是发来的
        reply: bool,
        /// 没送达、没答成
        failed: bool,
        md: String,
    },
    /// 结束了的一轮的过程折成的一行：「用时 1 分 12 秒」、一共几步，点开是 `steps`
    Fold {
        key: String,
        /// 先展开着，点了才收起（[`fr_core::agent_view::Turn::fresh`]）；这时的 `key` 和以后折起来时的不同
        fresh: bool,
        label: String,
        failed: bool,
        count: u32,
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
    /// 上面那一行过程里的图，排在一行里左右滑；点开在 `images` 里换着看
    Shots {
        key: String,
        images: Vec<ImageRef>,
    },
    Answer {
        key: String,
        md: String,
    },
    Plan {
        key: String,
        md: String,
    },
    /// 发来的文件：一句说明，图直接摆出来，别的列成卡片
    Sent {
        key: String,
        md: String,
        images: Vec<ImageRef>,
        files: Vec<SentView>,
    },
    /// 写了一条项目记忆：点了看那一条
    Noted {
        key: String,
        name: String,
        about: String,
        /// 在哪个项目里（编号）；空的照会话启动时的目录找
        project: String,
    },
    /// 一轮的最下面：几点做完的，右边是复制
    End {
        key: String,
        /// 「14:32 完成」「昨天 21:09 停止」（[`view::end_label`]）；不知道几点的是空的
        label: String,
        /// 做完的时刻（1970 年以来的毫秒），悬停写全用；不知道的是 0
        at: u64,
        /// 复制的内容；没有回答的是空的，不画复制
        text: String,
        /// 最后那条回复的编号：旁边的插件命令对着它
        item: String,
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
    /// 出错：`title` 是原因（空的是没归类，照原话 `text` 显示），原话写在下面一行
    Error {
        key: String,
        text: String,
        title: String,
    },
    /// 用量到上限：`head` 是哪一项（「已达到 5 小时用量上限」）；`resets` 是什么时候重置（1970 年以来的
    /// 秒数），不知道是 None；`go_on` 是「重置后继续」开没开着，不停在这一条上的没有开关
    Limit {
        key: String,
        head: String,
        resets: Option<u64>,
        go_on: Option<bool>,
    },
    /// 排着队的话。`first`：新建对话的第一句，照发出去的画（最下面写着在启动、没起来）；`push`：带着
    /// 「立即发送」（排着几句的，最后一句带，一起交）
    Queued {
        key: String,
        text: String,
        images: Vec<ImageRef>,
        first: bool,
        push: bool,
    },
    /// 刚发出去、还没到的话
    Pending {
        key: String,
        text: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum ChatStatus {
    Starting,
    Idle,
    Running,
    Waiting,
    Stopped,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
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
    /// 程序没起来、第一句话没交成：红色
    Fail,
}

/// 最下面进行中的那一行。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Activity {
    pub kind: ActivityKind,
    pub text: String,
    /// 下面的小字：程序最后写的几行，没交成的原因
    pub note: String,
    /// 后面带「停止」
    pub stop: bool,
    /// 再来一次（`chat.restart`）的按钮写什么：没起来的「重新启动」，第一句话没交成的「重新发送」；空的没有
    pub again: String,
    /// 带「切换到终端」：没起来的；在运行环境里启动的（多半在下载镜像，进度在终端里）
    pub terminal: bool,
}

impl Activity {
    fn new(kind: ActivityKind, text: String) -> Activity {
        Activity {
            kind,
            text,
            note: String::new(),
            stop: false,
            again: String::new(),
            terminal: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ChatInfo {
    pub status: ChatStatus,
    /// 程序的名字（Claude、Codex……）
    pub agent: String,
    /// 程序在程序表里的编号（「更换提供方」到「AI 程序」页找它）
    pub program: String,
    /// 程序的界面认不出了，要到终端操作：对话页顶上写一条
    pub unseen: bool,
    /// 「画面和操作」组还有别的插件能做：给「更换提供方」
    pub swap: bool,
    /// 输入框上方按钮写的：模型名、思考深度（空的是默认）、速度（标准是空的）、模式（能切的不到两种
    /// 是 None）
    pub model: String,
    pub effort: String,
    pub tier: String,
    pub mode: Option<ModeView>,
    pub error: String,
    /// 在干活、在等人：发送是排队或插话，按钮是停止
    pub busy: bool,
    /// 干活时说的话插进这一轮（不是排队到本轮结束后）
    pub steer: bool,
    pub activity: Option<Activity>,
    /// 程序列的步骤，这一轮做到哪了，写在输入框上面
    pub steps: Option<StepsView>,
    /// 派出去、还在跑的子会话，列在输入框上面
    pub subs: Vec<SubRow>,
    /// 发给别的会话、在等回复的，和 `subs` 列在一起
    pub awaits: Vec<AwaitRow>,
    /// 旁问的卡片，没开着的是 None
    pub aside: Option<AsideBox>,
    /// 要回答的事，最前面的是现在要答的
    pub asks: Vec<AskView>,
    /// 前面还有更早的对话；`loading_older`：正在读
    pub older: bool,
    pub loading_older: bool,
    /// 上下文用了多少、一共多少（token）；程序没报是 0
    pub context_used: u64,
    pub context_max: u64,
    /// `/` 菜单列的命令和技能
    pub commands: Vec<CommandView>,
    /// 各项用量（输入框上方 75% 起的提示）
    pub limits: Vec<LimitView>,
    /// 程序的 mod 画的横条，输入框上方；没有的 `roots` 是空的
    pub band: ModTree,
    /// 它们开着的面板，右侧栏里一个一个标签
    pub panes: Vec<PaneTab>,
    /// 点上下文百分比有明细看（`chat.context`）
    pub parts: bool,
    /// 能发话：开着的会话，程序让发的子任务
    pub say: bool,
    /// 能停下正在干的
    pub stop: bool,
    /// 程序不让给这个子任务发话的，写原因；没有的是空的
    pub mute: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct CommandView {
    pub name: String,
    pub detail: String,
    pub hint: String,
    /// 是技能（`$` 列），不是命令（`/` 列）
    pub skill: bool,
}

/// 「/」菜单列的：程序说的，加上 Kuai 自己接着的「恢复会话」（[`crate::past::command`]）。
pub fn commands(chat: &agent::State) -> Vec<agent::Command> {
    let mut all = chat.caps.commands.clone();
    if let Some((name, detail)) = crate::past::menu(chat.info.agent)
        && !all.iter().any(|one| !one.skill && one.name == name)
    {
        all.push(agent::Command {
            name: name.to_string(),
            detail: detail.to_string(),
            ..agent::Command::default()
        });
    }
    let words = (chat.info.asides.iter()).flat_map(|asides| &asides.words);
    for name in words.filter_map(|word| word.strip_prefix('/')) {
        if !all.iter().any(|one| !one.skill && one.name == name) {
            all.push(agent::Command {
                name: name.to_string(),
                detail: tr("顺带提问，不打断当前工作").to_string(),
                ..agent::Command::default()
            });
        }
    }
    all
}

pub fn command_view(command: &agent::Command) -> CommandView {
    CommandView {
        name: command.name.clone(),
        detail: command.detail.clone(),
        hint: command.hint.clone(),
        skill: command.skill,
    }
}

/// 一项用量（同电脑版输入框上方的额度提示）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct LimitView {
    pub name: String,
    /// 「5 小时」「本周」「本周（Opus）」
    pub label: String,
    pub used: u8,
    /// 什么时候重置（1970 年以来的秒数）
    pub resets: Option<u64>,
}

/// 额度时段怎么说（同电脑版 `limit_label`）：「5h」→「5 小时」，「7d」→「本周」。
pub fn limit_label(name: &str) -> String {
    match name {
        "5h" => tr("5 小时").to_string(),
        "7d" => tr("本周").to_string(),
        "1d" => tr("今天").to_string(),
        other => match other.strip_prefix("7d_") {
            Some(model) => tf!("本周（{model}）", model),
            None => other.to_string(),
        },
    }
}

/// 一种权限模式。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ModeView {
    /// `supervised`、`edits`、`plan`、`auto`、`full`
    pub id: String,
    pub name: String,
    /// 一句说明（照各家自己的说法）
    pub about: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct TierView {
    pub id: String,
    pub name: String,
}

/// 速度一节的一行（同电脑版 `picker::tier_rows`）：这个程序所有模型的速度档合在一起，换模型时这一节
/// 高度不变；这个模型没有的那档 `usable` 是假的、灰着。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct TierRow {
    pub id: String,
    pub name: String,
    /// 悬停时的说明（这个模型没有的写「当前模型不支持此速度。」）
    pub detail: String,
    pub usable: bool,
}

/// 换模型、思考深度、速度、模式时列的（[`ChatHandle::settings`]）。
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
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
    /// 速度一节的各行（[`TierRow`]）；程序的模型都没有速度档时是空的
    pub tier_rows: Vec<TierRow>,
    /// 程序的图标（程序表的 `logo`，没有的是 `bot`）：模型按钮、模型列表前面画
    pub logo: String,
    /// 图标的颜色（[`crate::board::icon_color`]）
    pub logo_color: String,
}

/// 换一样（[`ChatHandle::set`]）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChatChange {
    Model { id: String },
    Effort { level: String },
    Tier { id: String },
    Mode { id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct AskView {
    pub id: String,
    pub kind: AskViewKind,
    /// 人自己打开的面板：不是程序在等，不用等待的颜色和说法
    pub own: bool,
    /// 程序没停下来等：能先收起来，能只答几题，停下、换模型、发话照常。值是各题的编号，别的是空的
    pub later: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(tag = "kind", rename_all = "snake_case")]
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
        /// 选项在卡片里列出来、点一下就答的（[`view::pick_shape`]）：这时 `allow`、`others` 是空的，
        /// `deny` 是取消
        options: Vec<ChoiceView>,
        /// `options` 是从低到高的几档：排成一行，不是一行一项
        row: bool,
        /// 要照画面按键的：给「切换到终端」，`deny` 是关闭它（没有就不给）
        terminal: bool,
        /// 终端里那一块画面，和能按的键
        screen: Option<ScreenView>,
    },
    Plan {
        md: String,
        allow: Option<ChoiceView>,
        deny: Option<ChoiceView>,
        others: Vec<ChoiceView>,
    },
    Question {
        title: String,
        questions: Vec<QuestionView>,
    },
}

/// 照着按键的一块终端画面（[`agent::Glimpse`]）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ScreenView {
    pub tree: ModTree,
    /// 复制的字
    pub text: String,
    pub keys: Vec<KeyView>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct KeyView {
    pub key: String,
    pub label: String,
}

impl ScreenView {
    pub fn of(shown: &agent::Glimpse) -> ScreenView {
        let line = |row: &Vec<fr_core::mods::Span>| -> String {
            row.iter().map(|span| span.text.as_str()).collect()
        };
        ScreenView {
            tree: ModTree::screen(shown),
            text: shown.rows.iter().map(line).collect::<Vec<_>>().join("\n"),
            keys: (shown.keys.iter())
                .map(|key| KeyView {
                    key: key.clone(),
                    label: view::key_label(key),
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ChoiceView {
    pub id: String,
    pub label: String,
    /// 写在选项下面的说明（只有列出来的有）
    pub detail: String,
    /// 现在用着的是这一项
    pub current: bool,
    /// 选了以后不再询问（本次会话或以后）的：手机上先确认一次，确认框这样写；不用确认的是 None
    pub lasting: Option<LastingView>,
}

/// 「不再询问」的确认框。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct QuestionView {
    pub header: String,
    pub text: String,
    pub options: Vec<OptionView>,
    pub multi: bool,
    /// 能自己写
    pub other: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct OptionView {
    pub label: String,
    pub detail: String,
}

/// 附的一张图。
#[derive(Debug, Clone, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ImageInput {
    pub mime: String,
    pub data: Vec<u8>,
    pub name: String,
}

/// 一个能选的模型。
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ModelView {
    /// 交给程序的名字
    pub id: String,
    pub name: String,
    pub detail: String,
    /// 能选的思考深度，第一项空的是默认；空着是不能选
    pub efforts: Vec<String>,
    /// 程序默认用它
    pub default: bool,
}

pub fn model_view(model: &agent::Model) -> ModelView {
    ModelView {
        id: model.id.clone(),
        name: model.label().to_string(),
        detail: model.detail.clone(),
        efforts: agent::effort_levels(model),
        default: model.default,
    }
}

/// 刚发出去、还没出现在会话里的一句。
#[derive(Debug, Clone, PartialEq)]
pub struct Pending {
    pub text: String,
    /// 主机收下的时刻；附件还在传、还没收下的是空的
    pub taken: Option<Instant>,
}

impl Pending {
    pub fn new(text: String) -> Pending {
        Pending { text, taken: None }
    }
}

/// 一个打开着的对话会话的状态。
pub struct ChatState {
    pub chat: agent::State,
    /// 会话列表里的工作目录（会话自己报的为空时用）
    pub cwd: String,
    /// 主机的钟比这边快多少毫秒
    pub skew: i64,
    /// 刚发出去、还没出现在会话里的话
    pub pending: Option<Pending>,
    /// 正在读更早的对话
    pub older: bool,
    /// 看的是归档
    pub archived: bool,
    /// 看的是派出去的子会话：边做边更新，能不能发话、停下看 [`agent::Info::side`]
    pub side: bool,
    /// 在哪种运行环境里（[`crate::runner::RunnerMark::name`]）；在主机上的是空的
    pub inside: String,
    /// 回复里的路径
    pub links: Links,
}

impl ChatState {
    pub fn new(cwd: &str) -> ChatState {
        ChatState {
            chat: agent::State::default(),
            cwd: cwd.to_string(),
            skew: 0,
            pending: None,
            older: false,
            archived: false,
            side: false,
            inside: String::new(),
            links: Links::default(),
        }
    }

    /// 刚发的话已经在会话里了（或者排上了队）、主机收下以后等太久了：不再单独显示。程序还在启动的不算等：
    /// 起来了才轮到它。
    pub fn settle_pending(&mut self) {
        let starting = self.chat.info.status == Status::Starting;
        let Some(Pending { text, taken }) = &mut self.pending else {
            return;
        };
        if starting && taken.is_some() {
            *taken = Some(Instant::now());
        }
        if self.chat.has_said(text) || taken.is_some_and(|at| at.elapsed() >= PENDING) {
            self.pending = None;
        }
    }

    /// 排好的行；回复里没问过的路径记下，由 [`Links::asks`] 交给界面去问。
    pub fn rows(&mut self) -> Vec<ChatRow> {
        let busy = live(self);
        let work = self.chat.info.work.clone();
        let turns = (self.chat.items.iter())
            .filter(|item| matches!(item.body, Body::Turn { .. }))
            .count();
        self.links.settle(turns, &work);
        self.links.rule(self.chat.info.agent.id);
        // 正在写的那一条：路径可能才写了一半，先不问
        let writing = busy
            .then(|| self.chat.items.last().map(|item| item.id.as_str()))
            .flatten();
        let linker = Linker::new(&self.links, writing);
        let rows = rows_with(self, &linker);
        let want = linker.want.into_inner();
        self.links.want(want);
        rows
    }

    /// 记下的路径交给界面去问（见 [`Links::asks`]）。
    pub fn link_asks(&mut self) -> Vec<LinkAsk> {
        let (cwd, work) = (cwd_of(self).to_string(), self.chat.info.work.clone());
        self.links.asks(&cwd, &work)
    }

    /// 点的时候没问过（问过不在）的路径：现在问。
    pub fn link_ask_now(&mut self, path: &str) -> Option<LinkAsk> {
        let (cwd, work) = (cwd_of(self).to_string(), self.chat.info.work.clone());
        self.links.ask_now(path, &cwd, &work)
    }

    /// 编号是 `item` 的那条消息、回复、计划的原文；别的（工具、思考）是 None。
    pub fn said(&self, item: &str) -> Option<&str> {
        let item = self.chat.items.iter().rev().find(|one| one.id == item)?;
        match &item.body {
            Body::User { text, .. }
            | Body::Assistant { text }
            | Body::Plan { text }
            | Body::Sent { text, .. } => Some(text),
            _ => None,
        }
    }

    pub fn info(&self) -> ChatInfo {
        info_of(self)
    }

    /// 会话里能换的：模型、思考深度、速度、模式。
    pub fn settings(&self) -> ChatSettings {
        settings_of(&self.chat)
    }
}

/// 会话现在的工作目录（路径写成相对它的）。
pub fn cwd_of(state: &ChatState) -> &str {
    match state.chat.info.cwd.is_empty() {
        true => &state.cwd,
        false => &state.chat.info.cwd,
    }
}

/// 程序在干活、在等人回答。
fn live(state: &ChatState) -> bool {
    !state.archived && working(&state.chat)
}

fn working(chat: &agent::State) -> bool {
    chat.info.status.busy()
}

/// 里面能做什么：开着的会话都能，归档的都不能，子任务看程序让不让。
fn can(state: &ChatState) -> agent::SideCan {
    match (state.archived, state.side) {
        (true, _) => agent::SideCan::default(),
        (false, true) => state.chat.info.side.clone().unwrap_or_default(),
        (false, false) => agent::SideCan {
            say: true,
            stop: true,
            why: String::new(),
        },
    }
}

/// 程序在等人回答的那一件。人自己打开的面板也在 `asks` 里，那时状态不是在等。
pub fn waited(chat: &agent::State) -> Option<&Ask> {
    (chat.asks.first()).filter(|_| chat.info.status == Status::Waiting)
}

/// 连着的几次工具调用合成的一行的键。
fn run_key(items: &[Item], steps: &[Step], run: &[usize]) -> String {
    format!("{}~run", items[steps[run[0]].first()].id)
}

fn mail_row(key: &str, mail: fr_core::mail::Shown) -> ChatRow {
    use fr_core::mail::Kind;
    ChatRow::Mail {
        key: key.to_string(),
        tail: mail.tail(),
        reply: matches!(mail.kind, Kind::Reply | Kind::Failed),
        failed: mail.kind == Kind::Failed,
        number: mail.number,
        name: mail.name,
        md: mail.text,
    }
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
            rows.push(match fr_core::mail::read(text) {
                Some(mail) => mail_row(&items[head].id, mail),
                None => ChatRow::User {
                    key: items[head].id.clone(),
                    text: text.clone(),
                    images: images.iter().map(image_ref).collect(),
                    undelivered: items[head].status == agent::ItemStatus::Failed,
                    at: items[head].at,
                },
            });
        }
        if turn.spread() {
            // 连着的几次工具调用合成一行（还在进行的只露最新的一步），点开列出这一段
            let lives = view::live(items, &turn.steps);
            let last = (lives.len().checked_sub(1)).filter(|_| turn.end == End::Running);
            for (index, live) in lives.into_iter().enumerate() {
                match live {
                    // 在等确认的那一步不另列一行：最下面「等待确认 · …」说了
                    Live::One(at) if ctx.waiting_in(turn.steps[at].items()).is_some() => {}
                    Live::One(at) if sent(items, &turn.steps[at]) => {
                        rows.extend(plain_row(state, turn.steps[at].first(), linker));
                    }
                    Live::One(at) => {
                        let step = step_view(&ctx, linker, &turn.steps[at]);
                        let key = step_key(items, &turn.steps[at]);
                        let shots = shots_row(items, &key, [&turn.steps[at]]);
                        rows.push(ChatRow::Step { key, step });
                        rows.extend(shots);
                    }
                    Live::Run(run) => {
                        let line = ctx.run_line(&turn.steps, &run, Some(index) == last);
                        let key = run_key(items, &turn.steps, &run);
                        let shots = shots_row(items, &key, run.iter().map(|&at| &turn.steps[at]));
                        rows.push(ChatRow::Run {
                            key,
                            line: line.into(),
                            steps: run
                                .iter()
                                .map(|&at| step_view(&ctx, linker, &turn.steps[at]))
                                .collect(),
                        });
                        rows.extend(shots);
                    }
                }
            }
            rows.extend(changes_row(&ctx, &key, &turn));
            rows.extend(end_row(&key, &turn, String::new(), String::new()));
            continue;
        }
        // 结束了：过程折成一行，计划和回答照常显示
        let has_steps = !turn.steps.is_empty();
        let has_body = !turn.kept.is_empty() || !turn.answer.is_empty();
        let fold = has_steps
            || (has_body && matches!(turn.end, End::Done(_)))
            || matches!(turn.end, End::Stopped(_) | End::Failed(_));
        if fold {
            let label = view::fold_label(turn.end);
            let shots = shots_row(items, &format!("{key}~fold"), &turn.steps);
            let key = match turn.fresh {
                true => format!("{key}~shut"),
                false => format!("{key}~fold"),
            };
            rows.push(ChatRow::Fold {
                key,
                fresh: turn.fresh,
                label,
                failed: matches!(turn.end, End::Failed(_)),
                count: turn.steps.len() as u32,
                steps: (view::unfolded(items, &turn.steps).into_iter())
                    .map(|line| match line {
                        Live::One(at) => step_view(&ctx, linker, &turn.steps[at]),
                        Live::Run(run) => StepView::Run {
                            key: run_key(items, &turn.steps, &run),
                            line: ctx.run_line(&turn.steps, &run, false).into(),
                            steps: (run.iter())
                                .map(|&at| step_view(&ctx, linker, &turn.steps[at]))
                                .collect(),
                        },
                    })
                    .collect(),
            });
            rows.extend(shots);
        }
        rows.extend((turn.kept.iter()).filter_map(|&at| plain_row(state, at, linker)));
        let (mut answers, mut last) = (Vec::new(), None);
        for &at in turn.answer.iter() {
            match &items[at].body {
                Body::Assistant { text } => {
                    answers.push(text.trim().to_string());
                    last = Some(items[at].id.clone());
                    rows.push(ChatRow::Answer {
                        key: items[at].id.clone(),
                        md: linker.md(&items[at].id, text),
                    });
                }
                _ => rows.extend(plain_row(state, at, linker)),
            }
        }
        rows.extend(changes_row(&ctx, &key, &turn));
        rows.extend(end_row(
            &key,
            &turn,
            answers.join("\n\n"),
            last.unwrap_or_default(),
        ));
    }
    if state.archived {
        return rows;
    }
    let last = chat.info.queued.last().map(|queued| &queued.id);
    for queued in &chat.info.queued {
        if let Some(mail) = fr_core::mail::read(&queued.text) {
            rows.push(mail_row(&queued.id, mail));
            continue;
        }
        rows.push(ChatRow::Queued {
            key: queued.id.clone(),
            text: queued.shown(),
            images: queued.shots.iter().map(image_ref).collect(),
            first: queued.is_first(),
            push: chat.info.push && last == Some(&queued.id),
        });
    }
    if let Some(Pending { text, .. }) = &state.pending {
        rows.push(ChatRow::Pending {
            key: "~pending".into(),
            text: text.clone(),
        });
    }
    rows
}

/// 一轮的最下面一行；没结束、又没有回答的没有。
fn end_row(key: &str, turn: &view::Turn, text: String, item: String) -> Option<ChatRow> {
    let label = view::end_label(turn, (crate::board::now_ms() / 1000) as i64);
    (!label.is_empty() || !item.is_empty()).then(|| ChatRow::End {
        key: format!("{key}~end"),
        label,
        at: turn.at,
        text,
        item,
    })
}

/// 一轮改了的文件。
fn changes_row(ctx: &view::Ctx, key: &str, turn: &view::Turn) -> Option<ChatRow> {
    if !view::has_changes(ctx.items, &turn.edits) {
        return None;
    }
    let files = (view::changes(ctx.items, &turn.edits).into_iter())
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
    Some(ChatRow::Changes {
        key: format!("{key}~changes"),
        files,
    })
}

/// 自己成一行的一条：提示、出错（先写原因）、回答、计划、发来的文件。
fn plain_row(state: &ChatState, at: usize, linker: &Linker) -> Option<ChatRow> {
    let items = &state.chat.items;
    let item = &items[at];
    let info = &state.chat.info;
    match &item.body {
        Body::Notice { warn, .. } => Some(ChatRow::Notice {
            key: item.id.clone(),
            text: item.body.said().to_string(),
            warn: *warn,
        }),
        Body::Error {
            fail: agent::Fail::Limit,
            limit,
            resets,
            ..
        } => {
            let rest = info.rest.as_ref().filter(|rest| rest.item == item.id);
            Some(ChatRow::Limit {
                key: item.id.clone(),
                head: view::limit_reached(limit).to_string(),
                resets: resets.or(rest.and_then(|rest| rest.at)),
                go_on: rest.map(|rest| rest.on),
            })
        }
        Body::Error { .. } => {
            let text = item.body.said();
            let title =
                view::error_title(&item.body, info.agent, info.agent.label()).unwrap_or_default();
            // 写了原因的，原话只留状态码和说明
            let text = match title.is_empty() {
                true => text.to_string(),
                false => view::error_detail(text),
            };
            Some(ChatRow::Error {
                key: item.id.clone(),
                text,
                title,
            })
        }
        Body::Assistant { text } => Some(ChatRow::Answer {
            key: item.id.clone(),
            md: linker.md(&item.id, text),
        }),
        Body::Plan { text } => Some(ChatRow::Plan {
            key: item.id.clone(),
            md: linker.md(&item.id, text),
        }),
        Body::Noted {
            name,
            about,
            project,
        } => Some(ChatRow::Noted {
            key: item.id.clone(),
            name: name.clone(),
            about: about.clone(),
            project: project.clone(),
        }),
        Body::Sent { text, files } => Some(ChatRow::Sent {
            key: item.id.clone(),
            md: linker.md(&item.id, text),
            images: view::sent_images(files).iter().map(image_ref).collect(),
            files: (view::sent_cards(files).into_iter())
                .map(|card| SentView {
                    name: card.name,
                    note: card.note,
                    link: card.link,
                })
                .collect(),
        }),
        _ => None,
    }
}

/// 发来的文件、写了的记忆：进行中的一轮里也整个摆出来，不写成一步。
fn sent(items: &[Item], step: &Step) -> bool {
    matches!(
        items[step.first()].body,
        Body::Sent { .. } | Body::Noted { .. }
    )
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
/// `key` 那一行过程里有图的，跟着摆一行。
fn shots_row<'a>(
    items: &[Item],
    key: &str,
    steps: impl IntoIterator<Item = &'a Step>,
) -> Option<ChatRow> {
    let images: Vec<ImageRef> = (view::step_shots(items, steps).iter())
        .map(image_ref)
        .collect();
    (!images.is_empty()).then(|| ChatRow::Shots {
        key: format!("{key}~shots"),
        images,
    })
}

fn image_ref(image: &agent::Image) -> ImageRef {
    ImageRef {
        id: image.id.clone(),
        name: image.name.clone(),
    }
}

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
            [one] => line(tool_detail(&items[*one], false)),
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
                Body::Reasoning { .. } if view::titled(item) => line(None),
                Body::Reasoning { text, folded: true } => line(Some(StepDetail::Markdown {
                    md: linker.md(&item.id, text),
                })),
                Body::Assistant { text } | Body::Reasoning { text, .. } => StepView::Say {
                    key,
                    md: linker.md(&item.id, text),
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
                Body::Notice { warn, .. } => StepView::Note {
                    key,
                    text: item.body.said().to_string(),
                    warn: *warn,
                    error: false,
                },
                Body::Error { .. } => StepView::Note {
                    key,
                    text: item.body.said().to_string(),
                    warn: false,
                    error: true,
                },
                Body::Todo { todos } => line((!todos.is_empty()).then(|| StepDetail::Todos {
                    todos: todo_views(todos),
                })),
                Body::Tool {
                    class: ToolClass::Agent,
                    output,
                    sub,
                    ..
                } => {
                    let (lines, note) = match sub {
                        Some(sub) => (
                            (view::sub_lines(sub, ctx.cwd).into_iter())
                                .map(LineView::from)
                                .collect(),
                            view::sub_note(sub),
                        ),
                        None => (Vec::new(), String::new()),
                    };
                    let md = match output.trim().is_empty() {
                        true => String::new(),
                        false => linker.md(&format!("{}~report", item.id), output),
                    };
                    let sub = sub.as_ref().map_or(String::new(), |sub| sub.id.clone());
                    let some = !lines.is_empty() || !md.is_empty() || !sub.is_empty();
                    line(some.then_some(StepDetail::Agent {
                        lines,
                        note,
                        md,
                        sub,
                    }))
                }
                _ => line(tool_detail(item, true)),
            }
        }
    }
}

/// 命令、工具点开看的：命令（那一行写的是说明、只写了头一行的）、参数（`args`，读取、搜索的不给）、输出的最后
/// 几行、用时、结果里的图。
fn tool_detail(item: &Item, args: bool) -> Option<StepDetail> {
    let images: Vec<ImageRef> = view::shots(item).iter().map(image_ref).collect();
    let (command, output) = match &item.body {
        Body::Command {
            command,
            detail,
            output,
            ..
        } => {
            let command = match command.lines().count() > 1 || !detail.trim().is_empty() {
                true => command.clone(),
                false => String::new(),
            };
            (command, output.as_str())
        }
        Body::Tool { input, output, .. } => {
            let input = match args {
                true => pretty_json(input),
                false => String::new(),
            };
            (input, output.as_str())
        }
        _ => return None,
    };
    let (output, cut) = tail(output, OUTPUT_LINES);
    if command.is_empty() && output.trim().is_empty() && images.is_empty() {
        return None;
    }
    Some(StepDetail::Output {
        command,
        output,
        note: view::took_note(item),
        cut: cut as u32,
        images,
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

/// 最后 `max` 行（前面省掉的写一行「…」）和省掉了几行。
fn tail(text: &str, max: usize) -> (String, usize) {
    let text = text.trim_end();
    let lines: Vec<&str> = text.lines().collect();
    match lines.len() > max {
        true => (
            format!("…\n{}", lines[lines.len() - max..].join("\n")),
            lines.len() - max,
        ),
        false => (text.to_string(), 0),
    }
}

fn file_view(path: &str, op: EditOp, hunks: &[Hunk], added: u32, removed: u32) -> FileView {
    file_diff(path, op, hunks, (added, removed), DIFF_LINES)
}

/// 一个文件的改动，最多给 `limit` 行。
pub(crate) fn file_diff(
    path: &str,
    op: EditOp,
    hunks: &[Hunk],
    (added, removed): (u32, u32),
    limit: usize,
) -> FileView {
    let (icon, _) = view::edit_verb(op);
    let mut lines = Vec::new();
    // 内容行（段头、间隔不算）：一共几行、给了几行
    let (mut total, mut shown) = (0usize, 0usize);
    for hunk in hunks {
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
        // 不知道从第几行起的（0）不编行号
        let known = hunk.old_start > 0 || hunk.new_start > 0;
        let (mut old_no, mut new_no) = (hunk.old_start as u32, hunk.new_start as u32);
        // 段头同电脑版：「@@ -旧 +新 @@」，整份新写的（旧文件从第 0 行起）不要
        let head = (hunk.old_start > 0).then(|| DiffLine {
            kind: DiffKind::Hunk,
            text: format!("@@ -{} +{} @@", hunk.old_start, hunk.new_start),
            no: 0,
            old: 0,
            new: 0,
        });
        for line in head
            .into_iter()
            .chain(parsed.into_iter().map(|(kind, text)| {
                let (old, new) = match kind {
                    DiffKind::Remove => {
                        old_no += 1;
                        (old_no - 1, 0)
                    }
                    DiffKind::Add => {
                        new_no += 1;
                        (0, new_no - 1)
                    }
                    _ => {
                        old_no += 1;
                        new_no += 1;
                        (old_no - 1, new_no - 1)
                    }
                };
                let no = if kind == DiffKind::Remove { old } else { new };
                DiffLine {
                    kind,
                    text: text.to_string(),
                    no: if known { no } else { 0 },
                    old: if known { old } else { 0 },
                    new: if known { new } else { 0 },
                }
            }))
        {
            let content = !matches!(line.kind, DiffKind::Hunk | DiffKind::Gap);
            total += usize::from(content);
            if shown < limit {
                shown += usize::from(content);
                lines.push(line);
            }
        }
    }
    FileView {
        path: path.to_string(),
        icon: icon.into(),
        added,
        removed,
        more: total.saturating_sub(shown) as u32,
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
        // 还不知道是哪种（手动运行的 Codex 说第一句话以前）：写这一格叫什么，照样能点开选
        true if info.mode.is_empty() => Some(ModeView {
            name: tr("权限模式").to_string(),
            ..ModeView::default()
        }),
        true => Some(mode_of(chat, &info.mode)),
        false => None,
    };
    let can = can(state);
    ChatInfo {
        say: can.say,
        stop: can.stop,
        mute: can.why,
        status: match info.status {
            Status::Starting => ChatStatus::Starting,
            Status::Idle => ChatStatus::Idle,
            Status::Running => ChatStatus::Running,
            Status::Waiting => ChatStatus::Waiting,
            Status::Stopped | Status::Other => ChatStatus::Stopped,
            Status::Failed | Status::Unsent => ChatStatus::Failed,
        },
        agent: info.agent.label().to_string(),
        program: info.agent.id.to_string(),
        unseen: !state.archived && info.unseen,
        swap: info.swap,
        model: model_name,
        effort,
        tier,
        mode,
        error: info.error.clone(),
        busy: live(state) && info.status != Status::Starting,
        steer: chat.caps.steer,
        activity: activity(state, &ctx),
        steps: steps_of(&state.chat).filter(|_| !state.archived),
        subs: sub_rows(&state.chat, host_now(state)),
        awaits: await_rows(&state.chat, host_now(state)),
        aside: aside_box(&state.chat),
        asks: match state.archived {
            true => Vec::new(),
            false => (chat.asks.iter())
                .map(|ask| AskView {
                    own: info.status != Status::Waiting && !ask.later,
                    ..ask_view(&ctx, info.agent.label(), ask)
                })
                .collect(),
        },
        older: chat.first > 0,
        loading_older: state.older,
        context_used: info.context.as_ref().map_or(0, |context| context.used),
        context_max: info.context.as_ref().map_or(0, |context| context.max),
        commands: commands(chat).iter().map(command_view).collect(),
        limits: (info.limits.iter())
            .map(|limit| LimitView {
                name: limit.name.clone(),
                label: match limit.label.is_empty() {
                    true => limit_label(&limit.name),
                    false => limit.label.clone(),
                },
                used: limit.used,
                resets: limit.resets,
            })
            .collect(),
        band: ModTree::of(&info.band),
        panes: PaneTab::all(&info.panes),
        parts: info.parts,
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

/// 程序能切的模式（认得的那几种，按固定的先后）。
fn modes(chat: &agent::State) -> Vec<ModeView> {
    (view::MODES.iter())
        .filter(|mode| chat.caps.modes.iter().any(|m| m.id == mode.id))
        .map(|mode| mode_of(chat, mode.id))
        .collect()
}

/// 会话里的一种模式，说明照这个会话的。
fn mode_of(chat: &agent::State, id: &str) -> ModeView {
    ModeView {
        about: tr(view::mode_note(&chat.caps, chat.info.agent, id)).to_string(),
        ..mode_view(chat.info.agent, id)
    }
}

pub fn mode_view(agent: Program, id: &str) -> ModeView {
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
            true => chat.info.mode.clone(),
            false => String::new(),
        },
        modes: match many {
            true => modes,
            false => Vec::new(),
        },
        tier_rows: tier_rows(&chat.caps.models, model, true),
        logo: chat.info.agent.spec().logo.unwrap_or("bot").to_string(),
        logo_color: crate::board::icon_color(chat.info.agent.spec().logo.unwrap_or("bot"), None),
    }
}

/// 速度一节的各行（同电脑版 `picker::tier_rows`）：标准在前，各模型的速度档合在一起，这个模型没有的灰着。
/// `live`：在对话里换（[`view::tier_detail`]）。
pub fn tier_rows(
    models: &[agent::Model],
    model: Option<&agent::Model>,
    live: bool,
) -> Vec<TierRow> {
    let mut all: Vec<&agent::Tier> = Vec::new();
    for tier in models.iter().flat_map(|model| &model.tiers) {
        if !all.iter().any(|seen| seen.id == tier.id) {
            all.push(tier);
        }
    }
    if all.is_empty() {
        return Vec::new();
    }
    let own = |id: &str| model.and_then(|model| model.tiers.iter().find(|tier| tier.id == id));
    let row = |tier: &agent::Tier, usable: bool| TierRow {
        id: tier.id.clone(),
        name: view::tier_label(&tier.id, &tier.name),
        detail: match usable {
            true => view::tier_detail(tier, live),
            false => tr("当前模型不支持此速度。").to_string(),
        },
        usable,
    };
    let standard = agent::Tier {
        id: agent::TIER_STANDARD.to_string(),
        ..Default::default()
    };
    std::iter::once(row(&standard, true))
        .chain(all.into_iter().map(|tier| match own(&tier.id) {
            Some(mine) => row(mine, true),
            None => row(tier, false),
        }))
        .collect()
}

/// 程序 `name` 还没起来时写的。`inside`：在哪种运行环境里，空的是在主机上。
pub fn starting_text(name: &str, inside: &str) -> String {
    match inside.is_empty() {
        true => tf!("正在启动 {name}…", name),
        false => tf!("正在「{inside}」中启动 {name}…", inside, name),
    }
}

/// 最下面进行中的那一行（电脑版对话页最下面同一句）。
fn activity(state: &ChatState, ctx: &Ctx) -> Option<Activity> {
    if state.archived {
        return None;
    }
    let mut now = activity_of(&state.chat, host_now(state), &state.inside, ctx)?;
    now.stop &= can(state).stop;
    Some(now)
}

/// 主机上现在的时刻（Unix 毫秒）。
fn host_now(state: &ChatState) -> u64 {
    (now_ms() as i64 + state.skew).max(0) as u64
}

/// 输入框上面写着的步骤：一行，点开是整份清单。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct StepsView {
    /// `4/11`
    pub count: String,
    /// 正在做的一步；没有在做的写「待办」
    pub now: String,
    /// 「1 项已跳过，1 项失败」；都没有是空的
    pub note: String,
    pub todos: Vec<TodoView>,
}

/// 程序列的步骤，这一轮做到哪了：干活时才有，都做完了就收走。干活时插了话的还是同一轮。
pub fn steps_of(chat: &agent::State) -> Option<StepsView> {
    if !working(chat) {
        return None;
    }
    let this = (chat.items.iter().rev()).take_while(|item| !matches!(item.body, Body::Turn { .. }));
    let todos = this.into_iter().find_map(|item| match &item.body {
        Body::Todo { todos } => Some(todos),
        _ => None,
    })?;
    let now = view::progress(todos);
    now.going.then(|| StepsView {
        count: now.count,
        now: match now.now.is_empty() {
            true => tr("步骤").to_string(),
            false => now.now,
        },
        note: now.note,
        todos: todo_views(todos),
    })
}

/// 输入框上面列着的一个还在跑的子会话。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SubRow {
    pub id: String,
    /// 起的名字；没起的写派它做什么
    pub name: String,
    /// 派它做什么；已经写在名字里的是空的
    pub title: String,
    /// 做了几步、多久了：`23 步 · 1 分 42 秒`
    pub note: String,
}

/// 派出去、还在跑的子会话。`host_now`：主机现在的时刻（Unix 毫秒）。
pub fn sub_rows(chat: &agent::State, host_now: u64) -> Vec<SubRow> {
    let row = |sub: &agent::SubTalk| {
        let time = fr_core::task_text::duration(host_now.saturating_sub(sub.at) / 1000);
        let (name, title) = match sub.name.is_empty() {
            false => (sub.name.clone(), sub.title.clone()),
            true if sub.title.is_empty() => (tr("子任务").to_string(), String::new()),
            true => (sub.title.clone(), String::new()),
        };
        SubRow {
            id: sub.id.clone(),
            name,
            title,
            note: match sub.steps {
                0 => time,
                n => format!("{} · {time}", tf!("{n} 步", n = n.to_string())),
            },
        }
    };
    chat.info.subs.iter().map(row).collect()
}

/// 在等的一条回复：发给了谁、等了多久。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct AwaitRow {
    pub id: String,
    /// 会话号；点了打开它
    pub number: String,
    pub name: String,
    /// `正在回复 · 18 秒`、`等待 DEV2 连接`
    pub note: String,
    /// 还没送到
    pub queued: bool,
}

/// 发给别的会话、在等回复的。`host_now`：主机现在的时刻（Unix 毫秒）。
pub fn await_rows(chat: &agent::State, host_now: u64) -> Vec<AwaitRow> {
    let row = |one: &fr_core::mail::Await| {
        let time = fr_core::task_text::duration((host_now / 1000).saturating_sub(one.since));
        AwaitRow {
            id: one.id.clone(),
            number: one.number.clone(),
            name: one.name.clone(),
            note: match one.queued {
                true if one.host.is_empty() => tr("等待主机连接").to_string(),
                true => tf!("等待 {host} 连接", host = one.host),
                false => tf!("等待回复 · {time}", time = time),
            },
            queued: one.queued,
        }
    };
    chat.info.awaits.iter().map(row).collect()
}

/// 输入框上方旁问（`/btw`）的卡片。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct AsideBox {
    /// 写在问题前面的，也是「追问」往输入框里填的：`/btw`
    pub word: String,
    /// 先问的在前，至少一条
    pub rows: Vec<AsideRow>,
    /// 最新的一条能「交给子任务」
    pub fork: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct AsideRow {
    pub id: String,
    pub ask: String,
    pub md: String,
    pub error: String,
    pub busy: bool,
}

pub fn aside_box(chat: &agent::State) -> Option<AsideBox> {
    let asides = (chat.info.asides.as_ref()).filter(|one| one.open && !one.list.is_empty())?;
    let row = |one: &agent::Aside| AsideRow {
        id: one.id.clone(),
        ask: one.ask.clone(),
        md: one.answer.clone(),
        error: one.error.clone(),
        busy: one.busy(),
    };
    Some(AsideBox {
        word: asides.words.first().cloned().unwrap_or_default(),
        rows: asides.list.iter().map(row).collect(),
        fork: asides.fork,
    })
}

/// 输入框里的字是旁问的话，问的是什么：不当成一句话发，走 `chat.aside`。
pub fn aside_of(chat: &agent::State, text: &str) -> Option<String> {
    let asides = chat.info.asides.as_ref()?;
    agent::aside_of(text, &asides.words).map(str::to_string)
}

/// 同 [`activity`]，给自己排行的电脑版用（归档的它不画）。`host_now`：主机现在的时刻（Unix 毫秒）；
/// `inside`：在哪种运行环境里，空的是在主机上。
pub fn activity_of(
    chat: &agent::State,
    host_now: u64,
    inside: &str,
    ctx: &Ctx,
) -> Option<Activity> {
    if let Some(wait) = &chat.info.wait {
        let waited = host_now.saturating_sub(wait.since) / 1000;
        let text = tf!(
            "等待代理就绪 · {proxy} · {time}",
            proxy = wait.proxy,
            time = fr_core::task_text::duration(waited)
        );
        return Some(Activity::new(ActivityKind::Proxy, text));
    }
    let info = &chat.info;
    if let Some(stuck) = info.status.stuck() {
        let (text, again) = match info.status {
            Status::Failed => (
                tf!("{program} 启动失败", program = info.agent.label()),
                tr("重新启动"),
            ),
            _ => (stuck.to_string(), tr("重新发送")),
        };
        return Some(Activity {
            note: info.error.clone(),
            again: again.to_string(),
            terminal: true,
            ..Activity::new(ActivityKind::Fail, text)
        });
    }
    if !working(chat) {
        return None;
    }
    if let Some(ask) = waited(chat) {
        let (kind, text) = match &ask.kind {
            AskKind::Question { .. } => (ActivityKind::Answer, tr("等待回答").to_string()),
            AskKind::Plan { .. } => (ActivityKind::Plan, tr("等待确认计划").to_string()),
            _ => (
                ActivityKind::Waiting,
                match ctx.ask_doing(ask) {
                    Some(what) => tf!("等待确认 · {what}", what),
                    None => tr("等待确认").to_string(),
                },
            ),
        };
        return Some(Activity::new(kind, text));
    }
    let starting = info.status == Status::Starting;
    let text = match &info.compacting {
        Some(at) => tf!(
            "正在压缩对话 · {time}",
            time = fr_core::task_text::duration(host_now.saturating_sub(*at) / 1000)
        ),
        _ if starting => starting_text(info.agent.label(), inside),
        _ => {
            let secs = info
                .turn
                .map_or(0, |start| host_now.saturating_sub(start) / 1000);
            let time = fr_core::task_text::duration(secs);
            let text = tf!("正在处理 · {time}", time);
            match info.doing.is_empty() {
                true => text,
                false => format!("{text} · {}", info.doing),
            }
        }
    };
    Some(Activity {
        stop: !starting,
        terminal: starting && !inside.is_empty(),
        ..Activity::new(ActivityKind::Busy, text)
    })
}

/// 让人选一样的卡片里的一个选项：写它自己的说法。
fn pick_view(choice: &agent::Choice, terminal: bool) -> ChoiceView {
    ChoiceView {
        id: choice.id.clone(),
        label: view::pick_label(choice, terminal),
        detail: choice.detail.clone(),
        current: choice.current,
        lasting: lasting(choice.kind, "", false),
    }
}

/// 让人选一样的卡片（[`AskViewKind::Approve`] 的 `custom`）：第一个选项是主按钮，取消的那个是次按钮，
/// 其余的列在下面；都写选项自己的说法（空着的按类别写）。
fn custom_split(
    choices: &[agent::Choice],
) -> (Option<ChoiceView>, Option<ChoiceView>, Vec<ChoiceView>) {
    let shown = |choice: &agent::Choice| pick_view(choice, false);
    let Some((first, rest)) = choices.split_first() else {
        return (None, None, Vec::new());
    };
    let deny =
        (rest.iter()).find(|choice| matches!(choice.kind, ChoiceKind::Deny | ChoiceKind::Cancel));
    let others = (rest.iter())
        .filter(|choice| Some(&choice.id) != deny.map(|deny| &deny.id))
        .map(shown)
        .collect();
    (Some(shown(first)), deny.map(shown), others)
}

pub fn ask_view(ctx: &Ctx, agent: &str, ask: &Ask) -> AskView {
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
            detail: String::new(),
            current: false,
            lasting: lasting(choice.kind, &choice.label, plan),
        };
        let others = choices
            .iter()
            .filter(|choice| {
                Some(&choice.id) != allow.map(|c| &c.id) && Some(&choice.id) != deny.map(|c| &c.id)
            })
            .map(view)
            .collect();
        let allow = allow.map(|choice| ChoiceView {
            label: view::main_label(choice),
            ..view(choice)
        });
        (allow, deny.map(view), others)
    };
    let kind = match &ask.kind {
        AskKind::Approve {
            detail,
            choices,
            custom,
            terminal,
            code,
            ..
        } => {
            // 列出来的、只能去终端的：按钮只有取消、关闭
            let listed = view::pick_shape(&ask.kind) != PickShape::Buttons;
            let (allow, deny, others) = match custom {
                true if listed || *terminal => {
                    // 有画面的按 Esc 就是关；键盘被占着的那张能收起来
                    let own = |choice: &&agent::Choice| {
                        view::dismisses(choice)
                            && (ask.screen.is_none() || choice.id == agent::HIDE)
                    };
                    let deny = choices.iter().find(own);
                    (None, deny.map(|one| pick_view(one, *terminal)), Vec::new())
                }
                true => custom_split(choices),
                false => split(choices, false),
            };
            let options = (choices.iter())
                .filter(|choice| listed && !view::dismisses(choice))
                .map(|choice| pick_view(choice, false))
                .collect();
            let bare = *terminal && ask.screen.is_none();
            let detail = view::terminal_note(ctx.told(ask, detail), bare);
            let (what, files, shell) = match ctx.wanted(ask) {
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
                wanted => match wanted.and_then(view::wanted_text) {
                    Some((text, shell)) => (text.to_string(), Vec::new(), shell),
                    None => (String::new(), Vec::new(), false),
                },
            };
            // 从屏幕上读到的全文：放进等宽、能滚的框
            let (what, detail) = match *code && what.is_empty() && files.is_empty() {
                true => (detail, String::new()),
                false => (what, detail),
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
                options,
                row: view::pick_shape(&ask.kind) == PickShape::Row,
                terminal: *terminal,
                screen: ask.screen.as_deref().map(ScreenView::of),
            }
        }
        AskKind::Plan { text, choices } => {
            let (allow, deny, others) = split(choices, true);
            AskViewKind::Plan {
                md: text.to_string(),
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
        AskKind::Unknown => AskViewKind::Question {
            title: tr("需要确认").to_string(),
            questions: Vec::new(),
        },
    };
    AskView {
        own: false,
        later: ask.later_ids().map(str::to_string).collect(),
        id: ask.id.clone(),
        kind,
    }
}

#[cfg(test)]
mod tests {
    use super::{ActivityKind, ChatRow, ChatState, DiffKind, file_view, info_of, settings_of};
    use fr_core::agent::{self, Body, EditOp, Hunk, Item, TIER_STANDARD, ToolClass, TurnEnd};
    use fr_core::agent_view as view;
    use fr_core::i18n::tr;

    fn item(id: &str, body: Body) -> Item {
        Item {
            id: id.into(),
            body,
            ..Default::default()
        }
    }

    fn state(items: Vec<Item>) -> ChatState {
        let mut state = ChatState::new("/w");
        state.chat.items = items;
        state
    }

    fn rows_of(state: &mut ChatState) -> Vec<ChatRow> {
        state.rows()
    }

    #[test]
    fn 别的会话发来的是卡片_排着队的也是() {
        let letter = |kind| {
            let from = fr_core::mail::Party {
                number: "dev2-t001".into(),
                name: "退款页".into(),
                host: "DEV2".into(),
                ..Default::default()
            };
            let letter = fr_core::mail::Letter {
                id: "m1".into(),
                kind,
                from,
                text: "字段**定了**".into(),
                ..Default::default()
            };
            letter.wrapped()
        };
        let user = |text: String| agent::Item {
            id: "u1".into(),
            turn: 1,
            body: Body::User {
                text,
                images: Vec::new(),
            },
            ..Default::default()
        };
        let mut chat = state(vec![user(letter(fr_core::mail::Kind::Reply))]);
        chat.chat.info.queued.push(agent::Queued {
            id: "q1".into(),
            text: letter(fr_core::mail::Kind::Ask),
            ..Default::default()
        });
        let rows = rows_of(&mut chat);
        let cards: Vec<_> = (rows.iter())
            .filter_map(|row| match row {
                ChatRow::Mail {
                    number, reply, md, ..
                } => Some((number.as_str(), *reply, md.as_str())),
                _ => None,
            })
            .collect();
        let card = |reply| ("dev2-t001", reply, "字段**定了**");
        assert_eq!(cards, [card(true), card(false)]);
        assert!(
            !rows
                .iter()
                .any(|row| matches!(row, ChatRow::User { .. } | ChatRow::Queued { .. }))
        );
    }

    #[test]
    fn 正在启动_没起来_最下面写什么() {
        let mut chat = state(Vec::new());
        chat.chat.info.agent = fr_core::program::Program::CLAUDE;
        chat.chat.info.status = agent::Status::Starting;
        // 第一句话照发出去的画，附的图也在
        let first = agent::Queued::first("补充测试", vec![agent::Image::fresh(0)]);
        chat.chat.info.queued.push(first);
        let rows = rows_of(&mut chat);
        let [
            ChatRow::Queued {
                text,
                images,
                first: true,
                ..
            },
        ] = &rows[..]
        else {
            panic!("{rows:?}")
        };
        assert_eq!(
            (text.as_str(), images[0].id.as_str()),
            ("补充测试", "new:0")
        );
        // 没什么能停的；接着发的话一直画着
        assert!(!info_of(&chat).busy);
        let long_ago = web_time::Instant::now().checked_sub(super::PENDING * 2);
        let second = |taken| {
            Some(super::Pending {
                text: "第二句".into(),
                taken,
            })
        };
        chat.pending = second(long_ago);
        chat.settle_pending();
        assert!(matches!(chat.rows()[..], [_, ChatRow::Pending { .. }]));
        // 起来了：收下很久还没出现的不画了，附件还在传的照画
        chat.chat.info.status = agent::Status::Idle;
        for (taken, left) in [(None, true), (long_ago, false)] {
            chat.pending = second(taken);
            chat.settle_pending();
            assert_eq!(chat.pending.is_some(), left);
        }
        chat.chat.info.status = agent::Status::Starting;
        let line = |chat: &ChatState| info_of(chat).activity.unwrap();
        let plain = line(&chat);
        assert_eq!((plain.kind, plain.terminal), (ActivityKind::Busy, false));
        // 在容器里：可能在下载镜像，能去终端看
        chat.inside = "Docker 容器".into();
        let inside = line(&chat);
        assert!(inside.terminal && !inside.stop, "{inside:?}");
        assert!(inside.text.contains("Docker 容器"), "{inside:?}");

        // 在干活：程序写着在跑什么的跟在后面
        chat.inside.clear();
        chat.chat.info.status = agent::Status::Running;
        assert_eq!(line(&chat).text, "正在处理 · 0 秒");
        chat.chat.info.doing = "npm test".into();
        let working = line(&chat);
        assert_eq!(working.text, "正在处理 · 0 秒 · npm test");
        assert!(working.stop);
        chat.chat.info.doing.clear();

        chat.chat.info.status = agent::Status::Failed;
        chat.chat.info.error = "没有这个镜像".into();
        let fell = line(&chat);
        assert_eq!(
            (fell.kind, fell.note.as_str()),
            (ActivityKind::Fail, "没有这个镜像")
        );
        assert!(fell.terminal && !fell.stop, "{fell:?}");
        assert_eq!(fell.again, tr("重新启动"));
        assert_eq!(rows_of(&mut chat).len(), 1);
        // 没在干活：发送按钮不是停止
        assert!(!info_of(&chat).busy);
        chat.archived = true;
        assert!(info_of(&chat).activity.is_none());
    }

    #[test]
    fn 子任务里能不能发话_停下_照程序说的() {
        let mut chat = state(Vec::new());
        chat.chat.info.status = agent::Status::Running;
        let can = |chat: &ChatState| {
            let info = info_of(chat);
            let line = info.activity.is_some_and(|now| now.stop);
            assert_eq!(line, info.stop);
            (info.say, info.stop, info.mute)
        };
        assert_eq!(can(&chat), (true, true, String::new()));
        // 做完了的、旧 kuaid 没说的：只看
        chat.side = true;
        assert_eq!(can(&chat), (false, false, String::new()));
        for (say, stop, why) in [(true, true, ""), (true, false, ""), (false, false, "原因")] {
            let why = why.to_string();
            chat.chat.info.side = Some(agent::SideCan {
                say,
                stop,
                why: why.clone(),
            });
            assert_eq!(can(&chat), (say, stop, why));
        }
        chat.archived = true;
        assert_eq!(can(&chat), (false, false, String::new()));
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
        // 会话没报是哪种模式：不当成程序默认的
        assert_eq!(info.mode.map(|mode| mode.id), Some(String::new()));
        assert_eq!(settings_of(&chat.chat).mode, "");
        chat.chat.info.mode = "auto".into();
        let mode = info_of(&chat).mode.unwrap();
        assert_eq!((mode.id.as_str(), mode.name.as_str()), ("auto", "自动"));
        let settings = settings_of(&chat.chat);
        assert_eq!(settings.model, "sol");
        assert_eq!(settings.efforts, ["", "low", "high"]);
        let tiers: Vec<_> = settings.tiers.iter().map(|tier| tier.id.as_str()).collect();
        assert_eq!(tiers, [TIER_STANDARD, "priority"]);
        assert_eq!((settings.modes.len(), settings.mode.as_str()), (4, "auto"));

        // 能换到「完全访问」、规划时不拦的会话：「规划」的说明写明
        let about = |chat: &ChatState| {
            let modes = settings_of(&chat.chat).modes;
            let plan = modes.into_iter().find(|mode| mode.id == "plan").unwrap();
            plan.about
        };
        chat.chat.caps.modes[0].id = "plan".into();
        chat.chat.info.mode = "plan".into();
        let usual = tr(view::mode_about(chat.chat.info.agent, "plan"));
        assert_eq!(about(&chat), usual);
        chat.chat.caps.loose = true;
        assert_eq!(about(&chat), tr(view::LOOSE_PLAN));
        assert_eq!(info_of(&chat).mode.unwrap().about, tr(view::LOOSE_PLAN));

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
        let choice = |id: &str, kind, label: &str| Choice::new(id, kind, label);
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
    fn 让人选一样的_选项多的列出来_几档排成一行_只能去终端的只有关闭() {
        use super::AskViewKind;
        use fr_core::agent::{AskKind, Choice, ChoiceKind};
        use fr_core::agent_view::Ctx;

        let ctx = Ctx {
            items: &[],
            cwd: "/w",
            asked: "",
        };
        let menu = |labels: &[&str], row: bool, terminal: bool| {
            let mut choices: Vec<Choice> = (labels.iter())
                .map(|label| Choice::new(*label, ChoiceKind::Other, *label))
                .collect();
            choices.push(Choice::new("cancel", ChoiceKind::Cancel, ""));
            agent::Ask {
                id: "q1".into(),
                item: String::new(),
                what: None,
                later: false,
                screen: None,
                kind: AskKind::Approve {
                    title: "Select model".into(),
                    detail: String::new(),
                    choices,
                    custom: true,
                    terminal,
                    code: false,
                    row,
                },
            }
        };
        // (按钮, 取消, 列出来的, 一行)
        let shape = |ask: &agent::Ask| match super::ask_view(&ctx, "Claude Code", ask).kind {
            AskViewKind::Approve {
                allow,
                deny,
                others,
                options,
                row,
                ..
            } => (
                allow.iter().chain(&others).count(),
                deny.map(|one| one.label).unwrap_or_default(),
                options.len(),
                row,
            ),
            other => panic!("{other:?}"),
        };
        let few = menu(&["a", "b", "c"], false, false);
        assert_eq!(shape(&few), (3, "取消".into(), 0, false));
        let many = menu(&["a", "b", "c", "d"], false, false);
        assert_eq!(shape(&many), (0, "取消".into(), 4, false));
        let levels = menu(&["low", "high"], true, false);
        assert_eq!(shape(&levels), (0, "取消".into(), 2, true));
        assert_eq!(shape(&menu(&[], false, true)), (0, "关闭".into(), 0, false));
        // 不多，可是带着说明
        let mut told = few;
        if let AskKind::Approve { choices, .. } = &mut told.kind {
            choices[1].detail = "说明".into();
            choices[1].current = true;
        }
        assert_eq!(shape(&told), (0, "取消".into(), 3, false));
        let AskViewKind::Approve { options, .. } = super::ask_view(&ctx, "Claude Code", &told).kind
        else {
            panic!()
        };
        assert_eq!(
            (options[1].detail.as_str(), options[1].current),
            ("说明", true)
        );
    }

    #[test]
    fn 要批准的事_提问里带着的命令_改动_参数照样画() {
        use super::AskViewKind;
        use fr_core::agent::{AskKind, FileEdit, Hunk, ToolClass};
        use fr_core::agent_view::Ctx;

        let ctx = Ctx {
            items: &[],
            cwd: "/w",
            asked: "",
        };
        let shown = |what: Body, detail: &str| {
            let ask = agent::Ask {
                id: "q1".into(),
                item: String::new(),
                what: Some(Box::new(what)),
                later: false,
                screen: None,
                kind: AskKind::Approve {
                    title: String::new(),
                    detail: detail.into(),
                    choices: Vec::new(),
                    custom: false,
                    terminal: false,
                    code: false,
                    row: false,
                },
            };
            match super::ask_view(&ctx, "Codex", &ask).kind {
                AskViewKind::Approve {
                    what,
                    files,
                    detail,
                    shell,
                    ..
                } => (what, files, detail, shell),
                other => panic!("{other:?}"),
            }
        };
        let command = Body::Command {
            command: "npm publish\n  --tag next".into(),
            cwd: String::new(),
            detail: String::new(),
            output: String::new(),
            exit: None,
            background: false,
        };
        let (what, files, detail, shell) = shown(command, "要发布吗");
        assert_eq!(what, "npm publish\n  --tag next");
        assert_eq!((files.len(), detail.as_str(), shell), (0, "要发布吗", true));

        let hunk = Hunk {
            old_start: 0,
            new_start: 0,
            lines: vec!["-1".into(), "+2".into()],
        };
        let edit = Body::Edit {
            files: vec![FileEdit::new("/w/src/a.rs", EditOp::Update, vec![hunk])],
            output: String::new(),
        };
        let (what, files, ..) = shown(edit, "");
        assert_eq!((what.as_str(), files.len()), ("", 1));
        assert_eq!((files[0].added, files[0].removed), (1, 1));

        let tool = Body::Tool {
            class: ToolClass::Mcp,
            name: "mcp__db__drop".into(),
            target: "db · drop".into(),
            detail: String::new(),
            input: "table: users".into(),
            output: String::new(),
            images: Vec::new(),
            sub: None,
        };
        let (what, files, _, shell) = shown(tool, "");
        assert_eq!(
            (what.as_str(), files.len(), shell),
            ("table: users", 0, false)
        );
    }

    #[test]
    fn 过程里的图摆在折起来的那一行下面_多的只摆最后几张() {
        let read = |id: &str, shots: &[&str]| {
            let images = (shots.iter())
                .map(|id| agent::Image {
                    id: id.to_string(),
                    mime: "image/png".into(),
                    name: String::new(),
                })
                .collect();
            item(
                id,
                Body::Tool {
                    class: ToolClass::Read,
                    name: "Read".into(),
                    target: "/w/a.png".into(),
                    detail: String::new(),
                    input: String::new(),
                    output: String::new(),
                    images,
                    sub: None,
                },
            )
        };
        let said = |id: &str| {
            item(
                id,
                Body::Assistant {
                    text: "看看".into(),
                },
            )
        };
        let shots = |items: Vec<Item>| -> Vec<(String, usize)> {
            (rows_of(&mut state(items)).into_iter())
                .filter_map(|row| match row {
                    ChatRow::Shots { key, images } => Some((key, images.len())),
                    _ => None,
                })
                .collect()
        };
        let asked = item(
            "u1",
            Body::User {
                text: "看看".into(),
                images: Vec::new(),
            },
        );
        let ended = item(
            "k1",
            Body::Turn {
                ms: 2500,
                outcome: TurnEnd::Done,
            },
        );
        let done = vec![
            asked.clone(),
            read("r1", &["a", "b", "c"]),
            said("t1"),
            read("r2", &["d", "e"]),
            said("t2"),
            ended.clone(),
        ];
        assert_eq!(shots(done), [("u1~fold~shots".to_string(), 5)]);
        let none = vec![asked, read("r1", &[]), said("t1"), ended];
        assert!(shots(none).is_empty());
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
                    images: Vec::new(),
                    sub: None,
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
        let rows = rows_of(&mut state(items));
        let kinds: Vec<&str> = rows
            .iter()
            .map(|row| match row {
                ChatRow::User { .. } => "user",
                ChatRow::Fold { .. } => "fold",
                ChatRow::Answer { .. } => "answer",
                ChatRow::End { .. } => "end",
                _ => "other",
            })
            .collect();
        assert_eq!(kinds, ["user", "fold", "answer", "end"]);
        let ChatRow::Fold {
            key,
            fresh,
            label,
            steps,
            ..
        } = &rows[1]
        else {
            panic!()
        };
        assert_eq!(
            (label.as_str(), key.as_str(), *fresh),
            ("用时 2.5 秒", "u1~shut", true)
        );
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
    fn 输入框上面的步骤_照这一轮最后那份清单_做完了_停下了就收走() {
        use super::{TodoMark, steps_of};
        use fr_core::agent::{Status, Todo, TodoState};
        let list = |id: &str, states: &[TodoState]| {
            let one = |(nth, state): (usize, &TodoState)| Todo {
                text: format!("第 {} 步", nth + 1),
                state: *state,
            };
            let todos = states.iter().enumerate().map(one).collect();
            item(id, Body::Todo { todos })
        };
        let user = |id: &str| {
            item(
                id,
                Body::User {
                    text: "做".into(),
                    images: Vec::new(),
                },
            )
        };
        let end = item(
            "k1",
            Body::Turn {
                ms: 9,
                outcome: TurnEnd::Done,
            },
        );
        let of = |items: &[Item], status: Status| {
            let mut state = state(items.to_vec());
            state.chat.info.status = status;
            steps_of(&state.chat)
        };
        let (done, active, pending) = (TodoState::Done, TodoState::Active, TodoState::Pending);
        let first = list("a", &[active, pending]);
        let mut items = vec![user("u1"), first, list("b", &[done, active])];
        let now = of(&items, Status::Running).unwrap();
        assert_eq!((&*now.count, &*now.now), ("1/2", "第 2 步"));
        assert_eq!(now.todos[1].state, TodoMark::Active);
        assert!(of(&items, Status::Waiting).is_some(), "等确认时也在");
        assert_eq!(of(&items, Status::Idle), None);
        // 干活时插了话，还是这一轮的
        items.push(user("u2"));
        assert!(of(&items, Status::Running).is_some());
        items.push(list("c", &[done, pending]));
        assert_eq!(of(&items, Status::Running).unwrap().now, "步骤");
        // 都做完了；上一轮留下的不算
        items.push(list("d", &[done, done]));
        assert_eq!(of(&items, Status::Running), None);
        let next = [user("u1"), list("a", &[active]), end, user("u3")];
        assert_eq!(of(&next, Status::Running), None);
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
                    images: Vec::new(),
                    sub: None,
                },
            ),
        ];
        let mut chat = state(items);
        chat.chat.info.status = Status::Running;
        chat.chat.info.queued.push(Queued {
            id: "q1".into(),
            text: "再看看".into(),
            ..Default::default()
        });
        chat.chat.asks.push(Ask {
            id: "k1".into(),
            item: String::new(),
            what: None,
            later: false,
            screen: None,
            kind: AskKind::Question {
                questions: Vec::new(),
            },
        });
        let queued =
            |rows: &[ChatRow]| rows.iter().any(|row| matches!(row, ChatRow::Queued { .. }));
        assert!(queued(&rows_of(&mut chat)));
        assert!(!info_of(&chat).asks.is_empty());
        chat.archived = true;
        assert!(!queued(&rows_of(&mut chat)));
        let info = info_of(&chat);
        assert!(info.asks.is_empty());
        assert!(!info.busy);
        assert!(info.activity.is_none());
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
        let got: Vec<(DiffKind, &str, u32, u32)> = view
            .lines
            .iter()
            .map(|line| (line.kind, line.text.as_str(), line.old, line.new))
            .collect();
        // 同电脑版：段头只写起始行，不知道起始行的段不要段头、不编号
        assert_eq!(
            got,
            [
                (DiffKind::Hunk, "@@ -88 +88 @@", 0, 0),
                (DiffKind::Context, "a", 88, 88),
                (DiffKind::Remove, "b", 89, 0),
                (DiffKind::Add, "c", 0, 89),
                (DiffKind::Add, "d", 0, 90),
                (DiffKind::Context, "e", 90, 91),
                (DiffKind::Remove, "x", 0, 0),
            ]
        );
        assert_eq!(view.more, 0);
    }
}
