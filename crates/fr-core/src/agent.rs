//! 对话会话：kuaid 直接驱动 Claude Code（stream-json）、Codex
//! （app-server）、OpenCode（serve），把三家各自的输出换成同一套条目（[`Item`]）和要人回答的事
//! （[`Ask`]），客户端照着画对话页。
//!
//! 会话开在 kuaid 里，客户端断开、退出后照常运行；kuaid 重启后会话还在，下一句话时接着原来的会话
//! （各家的 resume）。会话和终端列在同一份会话列表里（[`crate::protocol::TermInfo::agent`]），编号以
//! [`ID_PREFIX`] 开头。
//!
//! 状态的改法（[`State::apply`]）kuaid 和客户端共用：kuaid 按它记着每个会话，订阅的客户端收到同样的
//! [`Event`]，照样改自己那份。

use serde::{Deserialize, Serialize};

/// 对话会话的编号的开头（终端是 `t`）。
pub const ID_PREFIX: &str = "a";

/// 转交时从原会话搬过来的条目（[`Item::carried`]）：编号前面加这个，界面淡着画。
pub const CARRIED: &str = "h-";

/// 订阅时先发的整份里最多带最后这么多条，更早的用 `chat.history` 取。
pub const SNAPSHOT_ITEMS: usize = 300;

/// 一次发的图片最多这么大（解开以后的字节数）。
pub const IMAGE_MAX: usize = 10 << 20;

/// 程序这么久（毫秒）没有任何输出算未响应（[`Info::silent`]）。
pub const SILENT_AFTER: u64 = 180_000;

/// 点了停止这么久（毫秒）还没停下算停止未生效（[`Info::stuck`]）。
pub const STOP_GRACE: u64 = 10_000;

/// 恢复闲置的长对话时的回答（[`AskKind::Compact`] 的 [`Answer::choice`]）：先压缩再继续。
pub const COMPACT: &str = "compact";

/// 同 [`COMPACT`]：保留全部，直接继续。
pub const KEEP: &str = "keep";

/// 这个编号是不是对话会话的。
pub fn is_agent_id(id: &str) -> bool {
    id.strip_prefix(ID_PREFIX)
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// 哪家的程序。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Agent {
    #[default]
    Claude,
    Codex,
    #[serde(rename = "opencode")]
    OpenCode,
    /// Antigravity CLI，经 ACP（`agy acp`）
    Agy,
    /// 别的说 ACP 的程序（Qwen Code、Kimi CLI、Copilot CLI 这些）：预设里填的 ACP 命令
    /// （[`crate::preset::Preset::acp`]）原样运行，模型、模式照程序在协议里报的
    Acp,
}

impl Agent {
    pub const ALL: [Agent; 5] = [
        Agent::Claude,
        Agent::Codex,
        Agent::OpenCode,
        Agent::Agy,
        Agent::Acp,
    ];

    /// 程序的命令名（预设里没写命令时用它）。通用的 ACP 程序没有，是空的：命令得写在预设里。
    pub fn program(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
            Agent::OpenCode => "opencode",
            Agent::Agy => "agy",
            Agent::Acp => "",
        }
    }

    /// 协议里的名字（`"agy"`、`"acp"`）。
    pub fn wire(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
            Agent::OpenCode => "opencode",
            Agent::Agy => "agy",
            Agent::Acp => "acp",
        }
    }

    /// 从哪一版的 Kuai 起认得它。更早的客户端读到一条不认识的，整份会话、归档列表都读不了，
    /// kuaid 给它们的不带这几条（[`Self::unknown_to`]）。Antigravity 是 2.4 加的。
    ///
    /// 通用的 ACP 程序没有这样一个版本号（None）：它和「客户端握手时自己报认得哪些」
    /// （[`crate::protocol::HelloAsk::agents`]）是一起加的，认得它的客户端都报；没报的，不管版本号
    /// 是多少都不认得。照版本号划线划不准：这个功能合进去以前 2.12.0 已经发布了，写「2.12 起」的话
    /// 2.12.0 的客户端会被当成认得，一有 ACP 会话整份列表就读不出来。以后新加的程序也照这样，
    /// 不再往这里填版本号。
    pub fn since(self) -> Option<(u32, u32, u32)> {
        match self {
            Agent::Claude | Agent::Codex | Agent::OpenCode => Some((0, 0, 0)),
            Agent::Agy => Some((2, 4, 0)),
            Agent::Acp => None,
        }
    }

    /// 握手报的 `client`（`kuai/2.10.1`）没报认得哪些程序时，它不认识的程序（协议里的名字）：比它
    /// 新的，和压根没有版本界线的（见 [`Self::since`]）。不报版本的（测试、探测工具）当新的。
    pub fn unknown_to(client: &str) -> Vec<&'static str> {
        let Some(version) = crate::tasks::client_version(client) else {
            return Vec::new();
        };
        (Agent::ALL.into_iter())
            .filter(|agent| agent.since().is_none_or(|since| version < since))
            .map(Agent::wire)
            .collect()
    }

    /// 不给这个客户端的程序：报了认得哪些（[`crate::protocol::HelloAsk::agents`]）的照它报的，没报的
    /// 照版本（[`Self::unknown_to`]）。
    pub fn hidden_for(client: &str, agents: &[String]) -> Vec<&'static str> {
        match agents.is_empty() {
            true => Agent::unknown_to(client),
            false => (Agent::ALL.into_iter())
                .map(Agent::wire)
                .filter(|wire| !agents.iter().any(|known| known == wire))
                .collect(),
        }
    }

    /// 界面上的名字（Kuai 驱动的会话不叫「Claude Code」）。通用的 ACP 程序用它自己报的名字
    /// （[`Info::name`]、[`Brief::name`]），没报时才用这个。
    pub fn label(self) -> &'static str {
        match self {
            Agent::Claude => "Claude",
            Agent::Codex => "Codex",
            Agent::OpenCode => "OpenCode",
            Agent::Agy => "Antigravity",
            Agent::Acp => "ACP",
        }
    }

    /// 界面上的名字：通用的 ACP 程序有自己报的名字 `name`（`Qwen Code`）就用它。
    pub fn label_or(self, name: &str) -> &str {
        match (self, name.trim()) {
            (Agent::Acp, name) if !name.is_empty() => name,
            _ => self.label(),
        }
    }

    /// 预设的参数风格对应的程序。
    pub fn of_style(style: crate::task::ArgStyle) -> Option<Agent> {
        use crate::task::ArgStyle;
        match style {
            ArgStyle::Claude => Some(Agent::Claude),
            ArgStyle::Codex => Some(Agent::Codex),
            ArgStyle::OpenCode => Some(Agent::OpenCode),
            ArgStyle::Antigravity => Some(Agent::Agy),
        }
    }

    /// 定时任务、终端用的参数风格；通用的 ACP 程序没有（只开对话会话）。
    pub fn style(self) -> Option<crate::task::ArgStyle> {
        use crate::task::ArgStyle;
        match self {
            Agent::Claude => Some(ArgStyle::Claude),
            Agent::Codex => Some(ArgStyle::Codex),
            Agent::OpenCode => Some(ArgStyle::OpenCode),
            Agent::Agy => Some(ArgStyle::Antigravity),
            Agent::Acp => None,
        }
    }
}

/// 会话现在在干什么。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// 程序正在启动
    #[default]
    Starting,
    /// 等用户说话
    Idle,
    /// 正在干活
    Running,
    /// 等用户确认、回答（[`State::asks`]）
    Waiting,
    /// 程序没在运行（kuaid 重启过、程序退出了）：下一句话时接着原来的会话
    Stopped,
    /// 启动失败、出错退出：原因在 [`Info::error`]
    Failed,
    /// 更新的 kuaid 加的
    #[serde(other)]
    Other,
}

impl Status {
    /// 能不能接着说话（干活时说的排队或插话）。
    pub fn busy(self) -> bool {
        matches!(self, Status::Starting | Status::Running | Status::Waiting)
    }
}

/// 会话列表里带的一点（[`crate::protocol::TermInfo::agent`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Brief {
    pub agent: Agent,
    /// [`Info::name`]
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub status: Status,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    /// 程序那边的会话号（归档、接着对话用）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub session: String,
    /// 实际在改的工作树的目录：同一个仓库的另一个工作树（程序自己开的、用户叫它去的）。就在 `cwd`
    /// 那个工作树里时空着
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub work: String,
    /// [`Info::slept`]
    #[serde(default, skip_serializing_if = "is_false")]
    pub slept: bool,
    /// [`Info::handed`]
    #[serde(default, skip_serializing_if = "is_false")]
    pub handed: bool,
    /// 等着回答的第一件事；没有，或者 2.15 以前的 kuaid，是 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<AskBrief>,
    /// 未响应（[`Info::silent`]）
    #[serde(default, skip_serializing_if = "is_false")]
    pub silent: bool,
    /// 停止未生效（[`Info::stuck`]）
    #[serde(default, skip_serializing_if = "is_false")]
    pub stuck: bool,
}

/// 会话列表里带的等着回答的事（[`Brief::ask`]）：列表、通知里写在问什么，通知上直接允许、拒绝。提问照原样
/// 带上（计划太长的截断），问的是哪一条也带上（去掉输出、改动的内容）：客户端照对话页的写法写标题
/// （[`crate::agent_view::Ctx::ask_title`]），列表随各端的语言。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskBrief {
    pub ask: Ask,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<Item>,
}

impl AskBrief {
    /// 计划最多带这么多字
    const PLAN: usize = 400;
    /// 工具的参数原文最多带这么多字
    const INPUT: usize = 200;

    /// `ask` 和它问的那一条（在 `items` 里找；找不到就不带）。
    pub fn of(ask: &Ask, items: &[Item]) -> AskBrief {
        let mut ask = ask.clone();
        if let AskKind::Plan { text, .. } = &mut ask.kind {
            cut(text, Self::PLAN);
        }
        let item = (items.iter().rev())
            .find(|item| !ask.item.is_empty() && item.id == ask.item)
            .map(|item| {
                let mut item = item.clone();
                match &mut item.body {
                    Body::Command { output, .. } => output.clear(),
                    Body::Edit { files, output } => {
                        output.clear();
                        for file in files {
                            file.hunks.clear();
                        }
                    }
                    Body::Tool { input, output, .. } => {
                        output.clear();
                        cut(input, Self::INPUT);
                    }
                    _ => {}
                }
                item
            });
        AskBrief { ask, item }
    }
}

/// 超过 `max` 个字的截掉，末尾加「…」。
fn cut(text: &mut String, max: usize) {
    if let Some((at, _)) = text.char_indices().nth(max) {
        text.truncate(at);
        text.push('…');
    }
}

impl Brief {
    /// 界面上写的程序名（[`Agent::label_or`]）。
    pub fn label(&self) -> &str {
        self.agent.label_or(&self.name)
    }
}

/// 会话常变的那些（变了整份重发，所以不放大的东西）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Info {
    pub agent: Agent,
    /// 程序自己报的名字（ACP 的 `agentInfo`，`Qwen Code` 这样）：通用的 ACP 程序界面上写它
    /// （[`Agent::label_or`]）。别的几家空着
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub status: Status,
    /// 出错的原因、程序退出时的最后几行
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
    /// 程序起的标题
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default)]
    pub cwd: String,
    /// 现在用的模型、思考深度、权限模式（[`Caps`] 里的编号）；空着是程序的默认
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub effort: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mode: String,
    /// 速度档（[`Tier::id`]，标准是 [`TIER_STANDARD`]）；空着是程序的默认
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tier: String,
    /// 程序那边的会话号
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub session: String,
    /// 程序的版本
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub version: String,
    /// 账号的用量（5 小时、每周这些）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub limits: Vec<Limit>,
    /// 上下文用了多少
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<Context>,
    /// 干活时发的、还没交给程序的话
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queued: Vec<Queued>,
    /// 正在进行的这一轮从什么时候开始（1970 年以来的毫秒数）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<u64>,
    /// 用量到上限停下的：到这个时刻（1970 年以来的秒数）kuaid 自动发一句「继续」。用户先发了话、
    /// 取消了（[`Set::cancel_resume`]）就没有了
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<u64>,
    /// 实际在改的工作树的目录：同一个仓库的另一个工作树（程序自己开的、用户叫它去的）。就在 `cwd`
    /// 那个工作树里时空着
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub work: String,
    /// 在等代理就绪，就绪后才启动程序；发的话排在 `queued` 里（见 [`crate::proxy`]）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait: Option<crate::proxy::Wait>,
    /// 闲置久了、kuaid 结束了程序（休眠，状态是 [`Status::Stopped`]）：下一句话时接着程序那边的会话
    #[serde(default, skip_serializing_if = "is_false")]
    pub slept: bool,
    /// 转交给了别的会话（[`Open::from`]）：程序已结束；再说话就在这里接着
    #[serde(default, skip_serializing_if = "is_false")]
    pub handed: bool,
    /// 程序在重试请求（接口过载、限流、断网）；有了新的输出、这一轮结束就没了
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<Retry>,
    /// 正在压缩对话：开始的时刻（1970 年以来的毫秒数）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compacting: Option<u64>,
    /// 点了停止、这一轮还没停下：点的时刻（毫秒）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopping: Option<u64>,
    /// 点了停止 [`STOP_GRACE`] 还没停下：界面提示停止未生效，可以强制结束（`chat.kill`）
    #[serde(default, skip_serializing_if = "is_false")]
    pub stuck: bool,
    /// 程序 [`SILENT_AFTER`] 没有任何输出（等确认、工具在运行、正在压缩、等重试时不算）：最后一次输出
    /// 的时刻（毫秒）。界面提示未响应，可以强制结束；有了输出就没了
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub silent: Option<u64>,
}

impl Info {
    /// 界面上写的程序名（[`Agent::label_or`]）。
    pub fn label(&self) -> &str {
        self.agent.label_or(&self.name)
    }

    /// 会话列表里带的一点；等着回答的（[`Brief::ask`]）在 [`State::asks`] 里，由调用的填。
    pub fn brief(&self) -> Brief {
        Brief {
            agent: self.agent,
            name: self.name.clone(),
            status: self.status,
            model: self.model.clone(),
            session: self.session.clone(),
            work: self.work.clone(),
            slept: self.slept,
            handed: self.handed,
            ask: None,
            silent: self.silent.is_some(),
            stuck: self.stuck,
        }
    }
}

/// 程序在重试请求（[`Info::retry`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Retry {
    /// 第几次重试（从 1 起）
    pub attempt: u32,
    /// 最多重试几次；不知道是 0
    #[serde(default, skip_serializing_if = "is_zero32")]
    pub max: u32,
    /// 下一次重试的时刻（1970 年以来的毫秒数）；不知道是 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
    /// 为什么重试
    #[serde(default)]
    pub fail: Fail,
}

/// 出错的原因，归了类的：界面先写原因，程序的原话放在下面一行。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fail {
    /// 服务器过载（529、503）
    Overloaded,
    /// 请求过于频繁（429）
    RateLimited,
    /// 服务器出错（别的 5xx）
    Server,
    /// 网络连接中断、连不上
    Network,
    /// 登录已失效（401）
    Auth,
    /// 上下文已满
    ContextFull,
    /// 用量到上限（哪一项、什么时候重置见 [`Body::Error`] 的 `limit`、`resets`）
    Limit,
    /// 压缩对话失败
    Compaction,
    /// 请求被拒绝（内容政策）
    Refused,
    /// 程序执行出错
    Execution,
    /// 认不出的（更新的 kuaid 加的也算）
    #[default]
    #[serde(other)]
    Other,
}

impl Fail {
    pub fn is_other(&self) -> bool {
        *self == Fail::Other
    }

    /// 接口请求失败的一类（过载、限流、服务器出错、断网）：重试过的写几次，能点「重试」。
    pub fn transient(self) -> bool {
        matches!(
            self,
            Fail::Overloaded | Fail::RateLimited | Fail::Server | Fail::Network
        )
    }

    /// 按 HTTP 状态码归类。
    pub fn of_status(status: u64) -> Fail {
        match status {
            529 | 503 => Fail::Overloaded,
            429 => Fail::RateLimited,
            401 | 403 => Fail::Auth,
            500..=599 => Fail::Server,
            _ => Fail::Other,
        }
    }
}

/// 恢复闲置的长对话时怎么办（设置「恢复闲置的长对话时」）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Idle {
    /// 每次询问（[`AskKind::Compact`]）
    #[default]
    Ask,
    /// 压缩后继续
    Compact,
    /// 保留全部
    Keep,
    /// 更新的客户端加的：当保留全部
    #[serde(other)]
    Other,
}

/// 一项用量。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limit {
    /// `5h`、`7d`、`7d_opus` 这样的编号
    pub name: String,
    /// 显示的名字（程序给的；空着客户端按编号写）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// 用了百分之多少
    pub used: u8,
    /// 什么时候重置（1970 年以来的秒数）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets: Option<u64>,
}

/// 上下文：用了多少 token、最多多少。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Context {
    pub used: u64,
    pub max: u64,
}

/// 排着队的一句话。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Queued {
    pub id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub images: usize,
    /// 已经交给程序、在它那边排着（Claude 收下就排在它那里），撤回不了（`chat.unqueue`）
    #[serde(default, skip_serializing_if = "is_false")]
    pub sent: bool,
}

/// 程序能用的模型、模式、命令：不常变，单独发。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Caps {
    #[serde(default)]
    pub models: Vec<Model>,
    #[serde(default)]
    pub modes: Vec<Mode>,
    /// `/` 命令和技能
    #[serde(default)]
    pub commands: Vec<Command>,
    /// 干活时发的话是插进这一轮（Codex、OpenCode），不是等这一轮完了再交给它（Claude）
    #[serde(default)]
    pub steer: bool,
    /// 程序设置里的速度档（[`Tier::id`]）：没选速度时用它；空着是标准
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tier: String,
}

impl Caps {
    pub fn model(&self, id: &str) -> Option<&Model> {
        self.models.iter().find(|model| model.id == id)
    }
}

/// 标准速度的编号（Codex 的 `default`）。
pub const TIER_STANDARD: &str = "default";

/// 一档速度（Codex 的 service tier，如 `priority`、`ultrafast`）。标准速度不列，编号是 [`TIER_STANDARD`]。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tier {
    pub id: String,
    /// 程序给的名字（`Fast`）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// 程序给的一句说明
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

/// 一个模型。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Model {
    /// 交给程序的名字
    pub id: String,
    /// 显示的名字
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// 一句说明
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// 能选的思考深度（`low`、`medium`、`high` 这样的编号），空着是不能选
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub efforts: Vec<String>,
    /// 默认的思考深度
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub effort: String,
    /// 程序默认用它
    #[serde(default, skip_serializing_if = "is_false")]
    pub default: bool,
    /// 能选的速度档（不含标准），空着是不能选
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tiers: Vec<Tier>,
}

/// 模型能选的思考深度，最前面是「默认」（空的：用程序自己的设置，用户在程序里设过的照用）。
pub fn effort_levels(model: &Model) -> Vec<String> {
    let mut levels = model.efforts.clone();
    if !levels.is_empty() && !levels.iter().any(String::is_empty) {
        levels.insert(0, String::new());
    }
    levels
}

/// 开会话时没选模式（[`Open::mode`] 空着）实际用的：Claude 是「完全访问」（root 上没有这一种，是
/// 「自动」），Codex 是「自动」，别的是程序报的默认。`modes` 是程序报的（[`Caps::modes`]）；空的是
/// 程序没有模式。
pub fn open_mode(agent: Agent, modes: &[Mode]) -> &str {
    let has = |id: &str| modes.iter().any(|mode| mode.id == id);
    let preferred = match agent {
        Agent::Claude => ["full", "auto"].into_iter().find(|id| has(id)),
        Agent::Codex => Some("auto").filter(|id| has(id)),
        _ => None,
    };
    preferred
        .or_else(|| {
            modes
                .iter()
                .find(|mode| mode.default)
                .map(|mode| mode.id.as_str())
        })
        .or_else(|| modes.first().map(|mode| mode.id.as_str()))
        .unwrap_or("")
}

impl Model {
    pub fn label(&self) -> &str {
        if self.name.is_empty() {
            &self.id
        } else {
            &self.name
        }
    }
}

/// 权限模式（各家支持的不一样，编号统一）：`supervised`（每次确认）、`edits`（自动接受修改）、
/// `auto`（程序自己判断）、`full`（完全放开）、`plan`（只做计划）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mode {
    pub id: String,
    /// 默认的模式
    #[serde(default, skip_serializing_if = "is_false")]
    pub default: bool,
}

/// 一条 `/` 命令或技能。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Command {
    /// 不带 `/` 的名字
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// 参数的提示
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hint: String,
    /// 是技能（`$` 菜单列它）
    #[serde(default, skip_serializing_if = "is_false")]
    pub skill: bool,
}

/// 对话里的一条。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    /// 会话里唯一：程序给的编号，没有就是 kuaid 编的
    pub id: String,
    /// 第几轮（从 1 起；0 是不属于哪一轮的，比如开头的提示）
    #[serde(default)]
    pub turn: u32,
    /// 开始、结束的时刻（1970 年以来的毫秒数）
    #[serde(default)]
    pub at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<u64>,
    #[serde(default)]
    pub status: ItemStatus,
    #[serde(flatten)]
    pub body: Body,
}

impl Item {
    /// 转交时从原会话搬过来的（编号以 [`CARRIED`] 开头）。
    pub fn carried(&self) -> bool {
        self.id.starts_with(CARRIED)
    }

    /// 用了多久（毫秒）。
    pub fn took(&self) -> Option<u64> {
        Some(self.end?.saturating_sub(self.at))
    }

    pub fn running(&self) -> bool {
        self.status == ItemStatus::Running
    }
}

/// 一条的结果。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemStatus {
    #[default]
    Done,
    Running,
    Failed,
    /// 用户拒绝了
    Declined,
    /// 用户停下了这一轮
    Stopped,
    #[serde(other)]
    Other,
}

/// 一条是什么。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Body {
    /// 用户说的
    User {
        #[serde(default)]
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<Image>,
    },
    /// 回复（Markdown，逐字输出时一段段接上）
    Assistant {
        #[serde(default)]
        text: String,
    },
    /// 思考
    Reasoning {
        #[serde(default)]
        text: String,
    },
    /// 运行命令
    Command {
        command: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        cwd: String,
        /// 一句说明（Claude 的 `description`）
        #[serde(default, skip_serializing_if = "String::is_empty")]
        detail: String,
        #[serde(default)]
        output: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit: Option<i32>,
        /// 放到后台运行的
        #[serde(default, skip_serializing_if = "is_false")]
        background: bool,
    },
    /// 改文件
    Edit {
        files: Vec<FileEdit>,
        /// 出错时程序给的话
        #[serde(default, skip_serializing_if = "String::is_empty")]
        output: String,
    },
    /// 别的工具：读文件、搜索、网页、子任务、MCP
    Tool {
        class: ToolClass,
        /// 程序里的工具名
        name: String,
        /// 主要的参数：路径、搜索的内容、网址、子任务的说明
        #[serde(default)]
        target: String,
        /// 次要的：行数范围、在哪个目录里搜
        #[serde(default, skip_serializing_if = "String::is_empty")]
        detail: String,
        /// 参数原文（JSON），通用的工具展开时显示
        #[serde(default, skip_serializing_if = "String::is_empty")]
        input: String,
        #[serde(default)]
        output: String,
    },
    /// 待办清单（Claude 的 TodoWrite、Codex 的计划步骤）
    Todo { todos: Vec<Todo> },
    /// 提出的计划（Markdown）
    Plan { text: String },
    /// 提示：换了模型、压缩了对话
    Notice {
        text: String,
        #[serde(default, skip_serializing_if = "is_false")]
        warn: bool,
    },
    /// 出错
    Error {
        /// 程序的原话
        text: String,
        /// 归了类的原因；认不出的、旧的 kuaid 记的是 [`Fail::Other`]（照原话显示）
        #[serde(default, skip_serializing_if = "Fail::is_other")]
        fail: Fail,
        /// 程序重试了几次才放弃
        #[serde(default, skip_serializing_if = "is_zero32")]
        retries: u32,
        /// 到了哪一项用量上限（[`Fail::Limit`]）：[`Limit::name`] 的编号，不知道是空的
        #[serde(default, skip_serializing_if = "String::is_empty")]
        limit: String,
        /// 那一项什么时候重置（1970 年以来的秒数）；不知道是 None
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resets: Option<u64>,
    },
    /// 一轮结束
    Turn {
        /// 用了多久（毫秒）
        ms: u64,
        /// 怎么结束的（不叫 `end`：和 [`Item::end`] 摊平在同一层）
        #[serde(default)]
        outcome: TurnEnd,
    },
    /// 更新的 kuaid 加的
    #[serde(other)]
    Unknown,
}

impl Default for Body {
    fn default() -> Self {
        Body::Notice {
            text: String::new(),
            warn: false,
        }
    }
}

impl Body {
    /// 没归类的出错（照原话显示）。
    pub fn error(text: impl Into<String>) -> Body {
        Body::failure(text, Fail::Other)
    }

    /// 归了类的出错。
    pub fn failure(text: impl Into<String>, fail: Fail) -> Body {
        Body::Error {
            text: text.into(),
            fail,
            retries: 0,
            limit: String::new(),
            resets: None,
        }
    }
}

/// 一轮怎么结束的。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TurnEnd {
    #[default]
    Done,
    Stopped,
    Failed,
    #[serde(other)]
    Other,
}

/// 工具的类别：界面按它挑图标、并组时写「读取了 3 个文件」这样的摘要。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolClass {
    Read,
    /// 列目录、按名字找文件
    List,
    /// 搜内容
    Search,
    /// 搜网页
    Web,
    /// 打开网页
    Fetch,
    /// 子任务
    Agent,
    /// MCP 工具
    Mcp,
    #[default]
    #[serde(other)]
    Other,
}

/// 改的一个文件。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEdit {
    pub path: String,
    #[serde(default)]
    pub op: EditOp,
    /// 改名改到哪（[`EditOp::Move`]）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub to: String,
    #[serde(default)]
    pub hunks: Vec<Hunk>,
    #[serde(default)]
    pub added: u32,
    #[serde(default)]
    pub removed: u32,
}

impl FileEdit {
    pub fn new(path: impl Into<String>, op: EditOp, hunks: Vec<Hunk>) -> FileEdit {
        let (added, removed) = counts(&hunks);
        FileEdit {
            path: path.into(),
            op,
            to: String::new(),
            hunks,
            added,
            removed,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EditOp {
    Add,
    #[default]
    Update,
    Delete,
    Move,
    #[serde(other)]
    Other,
}

/// 一段对比：每行开头是 `+`、`-` 或空格。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hunk {
    /// 旧文件、新文件里从第几行起（不知道是 0）
    #[serde(default)]
    pub old_start: u64,
    #[serde(default)]
    pub new_start: u64,
    pub lines: Vec<String>,
}

/// 一张图（存在 kuaid 那边，用 `chat.image` 取）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Image {
    pub id: String,
    /// `image/png` 这样
    pub mime: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
}

/// 待办里的一项。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Todo {
    pub text: String,
    #[serde(default)]
    pub state: TodoState,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TodoState {
    #[default]
    Pending,
    Active,
    Done,
    #[serde(other)]
    Other,
}

/// 要用户回答的一件事。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ask {
    pub id: String,
    /// 问的是哪一条（命令、改文件）；空着是不对应哪条
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub item: String,
    #[serde(flatten)]
    pub kind: AskKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "ask", rename_all = "snake_case")]
pub enum AskKind {
    /// 批准一次工具调用
    Approve {
        /// 「运行命令」「修改 src/main.rs」这样
        title: String,
        /// 程序给的原因
        #[serde(default, skip_serializing_if = "String::is_empty")]
        detail: String,
        choices: Vec<Choice>,
        /// 不是批准工具调用，是让人选一样（ACP 程序的登录方式、打开链接）：`title` 是整句，照原样写；
        /// 按钮写选项自己的说法，第一个是主按钮
        #[serde(default, skip_serializing_if = "is_false")]
        custom: bool,
    },
    /// 提问
    Question { questions: Vec<Question> },
    /// 批准计划（Claude 的 ExitPlanMode）
    Plan { text: String, choices: Vec<Choice> },
    /// 恢复闲置的长对话前问要不要先压缩（Claude Code 自己问；Codex、OpenCode 由 kuaid 问）。回答的
    /// [`Answer::choice`] 是 [`COMPACT`] 或 [`KEEP`]
    Compact {
        /// 闲置了多久（分钟）
        #[serde(default)]
        idle: u64,
        /// 上下文多大（token）；不知道是 0
        #[serde(default)]
        tokens: u64,
    },
    /// 更新的 kuaid 加的
    #[serde(other)]
    Unknown,
}

/// 回答的一个选项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub id: String,
    pub kind: ChoiceKind,
    /// 程序给的说法（「don't ask again for: npm test」）；空着客户端按类别写
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChoiceKind {
    /// 这一次允许
    Allow,
    /// 这个会话里都允许（同样的命令、改文件）
    Session,
    /// 以后都允许（写进程序的设置）
    Always,
    /// 拒绝（可以附一句话）
    Deny,
    /// 拒绝并停下这一轮
    Abort,
    #[serde(other)]
    Other,
}

/// 一个问题。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    pub id: String,
    /// 短标题
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub header: String,
    pub text: String,
    #[serde(default)]
    pub options: Vec<QuestionOption>,
    /// 能选几个
    #[serde(default, skip_serializing_if = "is_false")]
    pub multi: bool,
    /// 能自己写（不在选项里）
    #[serde(default, skip_serializing_if = "is_false")]
    pub other: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionOption {
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

/// 订阅推来的一件事。一块里可以有好几件（`{"events": [...]}`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "ev", rename_all = "snake_case")]
pub enum Event {
    /// 整份（订阅时先发）
    Snapshot(Box<Snapshot>),
    Info(Box<Info>),
    Caps(Box<Caps>),
    /// 新的一条，或者换掉同编号的那条
    Item(Box<Item>),
    /// 逐字输出：接在那一条的文字（回复、思考）或输出（命令、工具）后面
    Append {
        id: String,
        text: String,
    },
    /// 新的要回答的事，或者换掉同编号的
    Ask(Box<Ask>),
    /// 回答了、不用答了
    Answered {
        id: String,
    },
    /// 更新的 kuaid 加的
    #[serde(other)]
    Unknown,
}

/// 整份。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub info: Info,
    #[serde(default)]
    pub caps: Caps,
    /// 最后的那些条（最多 [`SNAPSHOT_ITEMS`]）
    #[serde(default)]
    pub items: Vec<Item>,
    /// `items` 的第一条是整个会话的第几条（从 0 起）：大于 0 就是更早的还没给
    #[serde(default)]
    pub first: usize,
    #[serde(default)]
    pub asks: Vec<Ask>,
    /// 发出这份时主机上的时刻（Unix 毫秒）：客户端拿它对时，算这一轮干了多久
    #[serde(default)]
    pub now: u64,
}

/// 一个会话的状态。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    pub info: Info,
    pub caps: Caps,
    pub items: Vec<Item>,
    /// `items[0]` 是整个会话的第几条
    pub first: usize,
    pub asks: Vec<Ask>,
}

impl State {
    /// 照着一件事改。改了的是哪一条（换了、接了字），整份、信息这些是 `None`。
    pub fn apply(&mut self, event: Event) -> Changed {
        match event {
            Event::Snapshot(snapshot) => {
                let Snapshot {
                    info,
                    caps,
                    items,
                    first,
                    asks,
                    ..
                } = *snapshot;
                *self = State {
                    info,
                    caps,
                    items,
                    first,
                    asks,
                };
                Changed::All
            }
            Event::Info(info) => {
                self.info = *info;
                Changed::Info
            }
            Event::Caps(caps) => {
                self.caps = *caps;
                Changed::Info
            }
            Event::Item(item) => match self.position(&item.id) {
                Some(at) => {
                    self.items[at] = *item;
                    Changed::Item(at)
                }
                None => {
                    self.items.push(*item);
                    Changed::Added
                }
            },
            Event::Append { id, text } => {
                let Some(at) = self.position(&id) else {
                    return Changed::Nothing;
                };
                match &mut self.items[at].body {
                    Body::Assistant { text: old }
                    | Body::Reasoning { text: old }
                    | Body::Command { output: old, .. }
                    | Body::Tool { output: old, .. } => old.push_str(&text),
                    _ => return Changed::Nothing,
                }
                Changed::Item(at)
            }
            Event::Ask(ask) => {
                match self.asks.iter_mut().find(|old| old.id == ask.id) {
                    Some(old) => *old = *ask,
                    None => self.asks.push(*ask),
                }
                Changed::Asks
            }
            Event::Answered { id } => {
                self.asks.retain(|ask| ask.id != id);
                Changed::Asks
            }
            Event::Unknown => Changed::Nothing,
        }
    }

    /// 这个编号的条在 `items` 里的位置；从后往前找（改的多是最近的）。
    pub fn position(&self, id: &str) -> Option<usize> {
        self.items.iter().rposition(|item| item.id == id)
    }

    pub fn item(&self, id: &str) -> Option<&Item> {
        self.position(id).map(|at| &self.items[at])
    }

    /// 订阅时先发的整份：最后 [`SNAPSHOT_ITEMS`] 条。
    pub fn snapshot(&self) -> Snapshot {
        let skip = self.items.len().saturating_sub(SNAPSHOT_ITEMS);
        Snapshot {
            info: self.info.clone(),
            caps: self.caps.clone(),
            items: self.items[skip..].to_vec(),
            first: self.first + skip,
            asks: self.asks.clone(),
            now: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_millis() as u64),
        }
    }
}

/// [`State::apply`] 改了什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Changed {
    Nothing,
    All,
    Info,
    Asks,
    /// 末尾加了一条
    Added,
    /// 这个位置的条变了
    Item(usize),
}

/// `chat.open` 的参数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Open {
    pub agent: Agent,
    /// 预设的命令：用其中的程序、前面设的环境变量（`CLAUDE_CONFIG_DIR=… claude`），Claude 还用
    /// `--settings` 里的 `env`；别的参数不用。空着用 [`Agent::program`]
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub command: String,
    /// 会话列表里的名字（和终端的键一样算）
    pub key: String,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub effort: String,
    /// 空着用 [`open_mode`] 说的那种
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mode: String,
    /// 速度档；空着是程序的默认
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tier: String,
    /// 接着程序那边的这个会话
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub resume: String,
    /// 从这条归档恢复：对话记录接着用
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub archive: String,
    /// 转交：从这个对话会话接着做，带上它的对话；它的程序结束（见 kuaid 的 `agent::handoff`）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub from: String,
    /// 第一句话（可以空：先开着）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<NewImage>,
    /// 用量到上限后不自动继续（用户在设置里关了，见 [`Info::resume`]）
    #[serde(default, skip_serializing_if = "is_false")]
    pub no_resume: bool,
    /// 新开一个工作树、开在里面（`cwd` 是仓库，见 [`crate::protocol::TermOpen::worktree`]）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<crate::worktree::NewWorktree>,
    /// 设置「恢复闲置的长对话时」（[`Send::idle`]）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle: Option<Idle>,
    /// 设置「自动压缩阈值」（[`Send::compact_at`]）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compact_at: Option<u64>,
}

/// `chat.open` 的回答。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Opened {
    pub id: String,
}

/// 发的一张图。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewImage {
    pub mime: String,
    /// base64
    pub data: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
}

/// `chat.send` 的参数：说一句话。干活时说的按程序的做法排队或插进这一轮（[`Caps::steer`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Send {
    pub id: String,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<NewImage>,
    /// 用量到上限后不自动继续（每句话都带着设置里现在的值，会话按最近一句的记）
    #[serde(default, skip_serializing_if = "is_false")]
    pub no_resume: bool,
    /// 设置「恢复闲置的长对话时」：每句话带着现在的值，主机按会话记下（也记成这台主机新会话的默认）。
    /// 没带的（手机）照记着的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle: Option<Idle>,
    /// 设置「自动压缩阈值」（token；0 是跟随程序自己的设置），同 `idle` 带法
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compact_at: Option<u64>,
}

/// `chat.send` 的回答。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sent {
    /// 这句话的编号：排着时是 [`Queued::id`]，交给程序后是对话里那一条的 [`Item::id`]。旧版 kuaid
    /// 不回，是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
}

/// `chat.answer` 的参数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub id: String,
    pub ask: String,
    /// 选的 [`Choice::id`]（批准）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub choice: String,
    /// 拒绝时附的话
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
    /// 每个问题的回答（选的选项的 `label`，或者自己写的），和 [`AskKind::Question`] 的问题一一对应
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answers: Vec<Vec<String>>,
}

/// `chat.set` 的参数：换模型、思考深度、权限模式、速度档（给了的才换）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Set {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
    /// 取消到点自动继续（[`Info::resume`]）
    #[serde(default, skip_serializing_if = "is_false")]
    pub cancel_resume: bool,
}

/// `chat.history` 的参数：第 `before` 条之前的最多 `limit` 条。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryAsk {
    pub id: String,
    pub before: usize,
    pub limit: usize,
}

/// `chat.history` 的回答。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct History {
    pub items: Vec<Item>,
    /// `items[0]` 是第几条
    pub first: usize,
}

/// `chat.caps` 的参数：新建会话页列模型用，会话还没开。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapsAsk {
    pub agent: Agent,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub command: String,
    /// 不用存着的，重新读
    #[serde(default, skip_serializing_if = "is_false")]
    pub refresh: bool,
}

/// `chat.files` 的参数：`@` 菜单找文件。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilesAsk {
    pub cwd: String,
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub limit: usize,
}

/// `chat.files` 的回答：相对 `cwd` 的路径，`/` 分隔，目录以 `/` 结尾。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Files {
    pub paths: Vec<String>,
}

/// 一段段对比加了几行、删了几行。
pub fn counts(hunks: &[Hunk]) -> (u32, u32) {
    hunks
        .iter()
        .flat_map(|hunk| &hunk.lines)
        .fold((0, 0), |(added, removed), line| {
            match line.as_bytes().first() {
                Some(b'+') => (added + 1, removed),
                Some(b'-') => (added, removed + 1),
                _ => (added, removed),
            }
        })
}

/// 新建的文件：整份都是加的。
pub fn whole_file(text: &str) -> Vec<Hunk> {
    if text.is_empty() {
        return Vec::new();
    }
    vec![Hunk {
        old_start: 0,
        new_start: 1,
        lines: text.lines().map(|line| format!("+{line}")).collect(),
    }]
}

/// 把 `old` 换成 `new` 的对比（还没改、等确认时用；改完了用程序给的）。前后相同的行留三行作上下文，
/// 中间不同的整段先删后加。不知道在文件里的行号，都是 0。
pub fn replace_hunk(old: &str, new: &str) -> Hunk {
    const CONTEXT: usize = 3;
    let old: Vec<&str> = old.lines().collect();
    let new: Vec<&str> = new.lines().collect();
    let head = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let tail = old[head..]
        .iter()
        .rev()
        .zip(new[head..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let mut lines = Vec::new();
    for line in &old[head.saturating_sub(CONTEXT)..head] {
        lines.push(format!(" {line}"));
    }
    for line in &old[head..old.len() - tail] {
        lines.push(format!("-{line}"));
    }
    for line in &new[head..new.len() - tail] {
        lines.push(format!("+{line}"));
    }
    for line in old[old.len() - tail..].iter().take(CONTEXT) {
        lines.push(format!(" {line}"));
    }
    Hunk {
        old_start: 0,
        new_start: 0,
        lines,
    }
}

/// 读统一格式的对比（`@@ -1,3 +1,4 @@` 开头的一段段）。第一个 `@@` 前面的文件头（`---`、`+++`、
/// `Index:` 这些）跳过；没有 `@@` 的当成一整段。
pub fn parse_hunks(diff: &str) -> Vec<Hunk> {
    let mut hunks: Vec<Hunk> = Vec::new();
    let headed = diff.lines().any(|line| line.starts_with("@@"));
    for line in diff.lines() {
        if headed && hunks.is_empty() && !line.starts_with("@@") {
            continue;
        }
        if let Some(header) = line.strip_prefix("@@") {
            let (old_start, new_start) = hunk_starts(header);
            hunks.push(Hunk {
                old_start,
                new_start,
                lines: Vec::new(),
            });
            continue;
        }
        if hunks.is_empty()
            && (line.starts_with("--- ")
                || line.starts_with("+++ ")
                || line.starts_with("diff ")
                || line.starts_with("index ")
                || line.starts_with("new file")
                || line.starts_with("deleted file"))
        {
            continue;
        }
        if line.starts_with('\\') {
            // 「\ No newline at end of file」
            continue;
        }
        let hunk = match hunks.last_mut() {
            Some(hunk) => hunk,
            None => {
                hunks.push(Hunk::default());
                hunks.last_mut().unwrap()
            }
        };
        if line.is_empty() {
            hunk.lines.push(" ".into());
        } else if line.starts_with(['+', '-', ' ']) {
            hunk.lines.push(line.to_string());
        } else {
            hunk.lines.push(format!(" {line}"));
        }
    }
    hunks.retain(|hunk| !hunk.lines.is_empty());
    hunks
}

/// 读 `apply_patch` 格式的补丁（`*** Begin Patch` / `*** Add File: a` / `*** Update File: b` /
/// `*** Move to: c` / `*** Delete File: d` / `@@` / `*** End Patch`）。
pub fn parse_apply_patch(text: &str) -> Vec<FileEdit> {
    let mut files: Vec<FileEdit> = Vec::new();
    let mut hunks: Vec<Hunk> = Vec::new();
    let flush = |files: &mut Vec<FileEdit>, hunks: &mut Vec<Hunk>| {
        if let Some(file) = files.last_mut() {
            hunks.retain(|hunk| !hunk.lines.is_empty());
            let to = std::mem::take(&mut file.to);
            let op = file.op;
            *file = FileEdit::new(file.path.clone(), op, std::mem::take(hunks));
            file.to = to;
        }
    };
    for line in text.lines() {
        let start = |rest: &str, op: EditOp, files: &mut Vec<FileEdit>, hunks: &mut Vec<Hunk>| {
            flush(files, hunks);
            files.push(FileEdit::new(rest.trim(), op, Vec::new()));
            hunks.push(Hunk::default());
        };
        if let Some(rest) = line.strip_prefix("*** Add File: ") {
            start(rest, EditOp::Add, &mut files, &mut hunks);
        } else if let Some(rest) = line.strip_prefix("*** Update File: ") {
            start(rest, EditOp::Update, &mut files, &mut hunks);
        } else if let Some(rest) = line.strip_prefix("*** Delete File: ") {
            start(rest, EditOp::Delete, &mut files, &mut hunks);
        } else if let Some(rest) = line.strip_prefix("*** Move to: ") {
            if let Some(file) = files.last_mut() {
                file.op = EditOp::Move;
                file.to = rest.trim().to_string();
            }
        } else if line.starts_with("*** ") {
            continue;
        } else if line.starts_with("@@") {
            hunks.push(Hunk::default());
        } else if !files.is_empty()
            && let Some(hunk) = hunks.last_mut()
            && line.starts_with(['+', '-', ' '])
        {
            hunk.lines.push(line.to_string());
        }
    }
    flush(&mut files, &mut hunks);
    files
}

/// `@@ -12,5 +12,7 @@` 里的两个起始行号。
fn hunk_starts(header: &str) -> (u64, u64) {
    let mut old = 0;
    let mut new = 0;
    for part in header.split_whitespace() {
        let start = |rest: &str| {
            rest.split(',')
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or(0)
        };
        if let Some(rest) = part.strip_prefix('-') {
            old = start(rest);
        } else if let Some(rest) = part.strip_prefix('+') {
            new = start(rest);
        } else if part == "@@" {
            break;
        }
    }
    (old, new)
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

fn is_zero32(n: &u32) -> bool {
    *n == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, body: Body) -> Item {
        Item {
            id: id.into(),
            turn: 1,
            at: 0,
            end: None,
            status: ItemStatus::Running,
            body,
        }
    }

    #[test]
    fn 旧客户端不认识的程序() {
        // 名字和序列化的一样
        for agent in Agent::ALL {
            assert_eq!(serde_json::to_value(agent).unwrap(), agent.wire());
        }
        assert_eq!(Agent::unknown_to("kuai/2.3.9"), ["agy", "acp"]);
        assert_eq!(Agent::unknown_to("kuai/2.4.0"), ["acp"]);
        assert_eq!(Agent::unknown_to("kuai-mobile/2.11.0"), ["acp"]);
        // 通用的 ACP 程序不照版本号：已经发布的 2.12.0 不认得它，版本号再大、没报认得哪些的也
        // 当不认得
        assert_eq!(Agent::unknown_to("kuai/2.12.0"), ["acp"]);
        assert_eq!(Agent::unknown_to("kuai-mobile/2.12.0"), ["acp"]);
        assert_eq!(Agent::unknown_to("kuai/2.12.0-dev"), ["acp"]);
        assert_eq!(Agent::unknown_to("kuai/9.0.0"), ["acp"]);
        assert!(Agent::unknown_to("test").is_empty());
        // 报了认得哪些的照报的：不管版本号是多少
        let known = crate::protocol::known_agents();
        assert!(Agent::hidden_for("kuai/2.11.0", &known).is_empty());
        assert!(Agent::hidden_for("kuai/2.12.0", &known).is_empty());
        assert_eq!(Agent::hidden_for("kuai/2.11.0", &[]), ["acp"]);
        assert_eq!(Agent::hidden_for("kuai/2.12.0", &[]), ["acp"]);
        let old = vec![
            "claude".to_string(),
            "codex".into(),
            "opencode".into(),
            "agy".into(),
        ];
        assert_eq!(Agent::hidden_for("kuai/9.0.0", &old), ["acp"]);
    }

    #[test]
    fn 事件的格式() {
        let event = Event::Append {
            id: "m1".into(),
            text: "hi".into(),
        };
        let json = serde_json::to_string(&event).unwrap();
        assert_eq!(json, r#"{"ev":"append","id":"m1","text":"hi"}"#);
        let event = Event::Item(Box::new(item(
            "c1",
            Body::Command {
                command: "ls".into(),
                cwd: String::new(),
                detail: String::new(),
                output: String::new(),
                exit: None,
                background: false,
            },
        )));
        let json = serde_json::to_string(&event).unwrap();
        assert_eq!(
            json,
            r#"{"ev":"item","id":"c1","turn":1,"at":0,"status":"running","kind":"command","command":"ls","output":""}"#
        );
        assert_eq!(serde_json::from_str::<Event>(&json).unwrap(), event);
        let ask = Event::Ask(Box::new(Ask {
            id: "q".into(),
            item: "c1".into(),
            kind: AskKind::Approve {
                title: "运行命令".into(),
                detail: String::new(),
                choices: vec![Choice {
                    id: "allow".into(),
                    kind: ChoiceKind::Allow,
                    label: String::new(),
                }],
                custom: false,
            },
        }));
        let json = serde_json::to_string(&ask).unwrap();
        assert!(json.contains(r#""ask":"approve""#), "{json}");
        // 批准工具调用的不写 `custom`，和以前一样
        assert!(!json.contains("custom"), "{json}");
        assert_eq!(serde_json::from_str::<Event>(&json).unwrap(), ask);
        let mut custom = ask.clone();
        if let Event::Ask(ask) = &mut custom
            && let AskKind::Approve { custom, .. } = &mut ask.kind
        {
            *custom = true;
        }
        let json = serde_json::to_string(&custom).unwrap();
        assert!(json.contains(r#""custom":true"#), "{json}");
        assert_eq!(serde_json::from_str::<Event>(&json).unwrap(), custom);
    }

    #[test]
    fn 每种条来回不变() {
        // 摊平的内容里不能有和 Item 同名的键（`end` 撞过）
        let bodies = vec![
            Body::Turn {
                ms: 5,
                outcome: TurnEnd::Stopped,
            },
            Body::Edit {
                files: vec![FileEdit::new("a", EditOp::Add, whole_file("x"))],
                output: String::new(),
            },
            Body::Tool {
                class: ToolClass::Read,
                name: "Read".into(),
                target: "a".into(),
                detail: "1-2".into(),
                input: String::new(),
                output: String::new(),
            },
            Body::Todo {
                todos: vec![Todo {
                    text: "t".into(),
                    state: TodoState::Active,
                }],
            },
        ];
        for body in bodies {
            let mut item = item("x", body);
            item.end = Some(9);
            let json = serde_json::to_string(&item).unwrap();
            assert_eq!(serde_json::from_str::<Item>(&json).unwrap(), item, "{json}");
        }
    }

    #[test]
    fn 认不得的新东西不报错() {
        let json = r#"{"ev":"item","id":"x","status":"paused","kind":"tool","class":"telepathy","name":"T"}"#;
        let Event::Item(item) = serde_json::from_str::<Event>(json).unwrap() else {
            panic!()
        };
        assert_eq!(item.status, ItemStatus::Other);
        assert!(matches!(
            item.body,
            Body::Tool {
                class: ToolClass::Other,
                ..
            }
        ));
        let status: Status = serde_json::from_str(r#""dreaming""#).unwrap();
        assert_eq!(status, Status::Other);
    }

    #[test]
    fn 出错的归类_旧的照原话_新的原因认不得也不报错() {
        // 旧的 kuaid 记的只有原话
        let old: Item =
            serde_json::from_str(r#"{"id":"k1","kind":"error","text":"boom"}"#).unwrap();
        assert_eq!(old.body, Body::error("boom"));
        let limit = Body::Error {
            text: "limit".into(),
            fail: Fail::Limit,
            retries: 0,
            limit: "5h".into(),
            resets: Some(1_765_000_000),
        };
        let json = serde_json::to_value(item("x", limit.clone())).unwrap();
        assert_eq!(json["fail"], "limit");
        assert_eq!(json["limit"], "5h");
        assert_eq!(serde_json::from_value::<Item>(json).unwrap().body, limit);
        // 没归类的不带这几个键（旧客户端照样读）
        let plain = serde_json::to_value(item("x", Body::error("x"))).unwrap();
        assert!(plain.get("fail").is_none() && plain.get("retries").is_none());
        let newer: Fail = serde_json::from_str(r#""solar_flare""#).unwrap();
        assert_eq!(newer, Fail::Other);
        let idle: Idle = serde_json::from_str(r#""sometimes""#).unwrap();
        assert_eq!(idle, Idle::Other);
        // 旧客户端读到新的提问：认不得，不报错
        let ask = Ask {
            id: "d1".into(),
            item: String::new(),
            kind: AskKind::Compact {
                idle: 192,
                tokens: 412_000,
            },
        };
        let json = serde_json::to_string(&ask).unwrap();
        assert_eq!(serde_json::from_str::<Ask>(&json).unwrap(), ask);
        assert!(json.contains(r#""ask":"compact""#), "{json}");
        // 手机不带设置：照会话记着的
        let send: Send = serde_json::from_str(r#"{"id":"a1","text":"hi"}"#).unwrap();
        assert_eq!((send.idle, send.compact_at), (None, None));
        let send = Send {
            idle: Some(Idle::Keep),
            compact_at: Some(0),
            ..Default::default()
        };
        let json = serde_json::to_value(&send).unwrap();
        assert_eq!(
            (json["idle"].as_str(), json["compact_at"].as_u64()),
            (Some("keep"), Some(0))
        );
    }

    #[test]
    fn 逐字接上和换掉() {
        let mut state = State::default();
        let added = state.apply(Event::Item(Box::new(item(
            "m1",
            Body::Assistant { text: "你".into() },
        ))));
        assert_eq!(added, Changed::Added);
        assert_eq!(
            state.apply(Event::Append {
                id: "m1".into(),
                text: "好".into()
            }),
            Changed::Item(0)
        );
        assert_eq!(
            state.items[0].body,
            Body::Assistant {
                text: "你好".into()
            }
        );
        // 不认得的编号不动
        assert_eq!(
            state.apply(Event::Append {
                id: "zz".into(),
                text: "x".into()
            }),
            Changed::Nothing
        );
        let mut done = item(
            "m1",
            Body::Assistant {
                text: "你好。".into(),
            },
        );
        done.status = ItemStatus::Done;
        assert_eq!(state.apply(Event::Item(Box::new(done))), Changed::Item(0));
        assert_eq!(state.items.len(), 1);
        assert_eq!(state.items[0].status, ItemStatus::Done);
    }

    #[test]
    fn 整份只带最后一段() {
        let mut state = State::default();
        for n in 0..SNAPSHOT_ITEMS + 5 {
            state.apply(Event::Item(Box::new(item(
                &format!("i{n}"),
                Body::Assistant {
                    text: String::new(),
                },
            ))));
        }
        let snapshot = state.snapshot();
        assert_eq!(snapshot.first, 5);
        assert_eq!(snapshot.items.len(), SNAPSHOT_ITEMS);
        assert_eq!(snapshot.items[0].id, "i5");
        let mut other = State::default();
        other.apply(Event::Snapshot(Box::new(snapshot)));
        assert_eq!(other.first, 5);
        assert_eq!(
            other.items.last().unwrap().id,
            state.items.last().unwrap().id
        );
    }

    #[test]
    fn 读统一格式的对比() {
        let diff = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,3 +1,4 @@\n a\n-b\n+B\n+C\n c\n\\ No newline at end of file\n@@ -10 +11 @@ fn\n-x\n+y\n";
        let hunks = parse_hunks(diff);
        assert_eq!(hunks.len(), 2);
        assert_eq!((hunks[0].old_start, hunks[0].new_start), (1, 1));
        assert_eq!(hunks[0].lines, [" a", "-b", "+B", "+C", " c"]);
        assert_eq!((hunks[1].old_start, hunks[1].new_start), (10, 11));
        assert_eq!(counts(&hunks), (3, 2));
        // @@ 前面的文件头都跳过
        let hunks = parse_hunks("Index: x\n=====\n--- x\n+++ x\n@@ -0,0 +1 @@\n+hi\n");
        assert_eq!(hunks.len(), 1);
        assert_eq!(hunks[0].lines, ["+hi"]);
        // 没有 @@ 的：整段
        let hunks = parse_hunks("+one\n+two\n");
        assert_eq!(hunks.len(), 1);
        assert_eq!(counts(&hunks), (2, 0));
    }

    #[test]
    fn 读_apply_patch_格式() {
        let files = parse_apply_patch(
            "*** Begin Patch\n*** Add File: a.txt\n+hi\n*** Update File: b.rs\n*** Move to: c.rs\n@@ fn x\n-old\n+new\n ctx\n*** Delete File: d\n*** End Patch\n",
        );
        assert_eq!(files.len(), 3);
        assert_eq!(
            (files[0].path.as_str(), files[0].op, files[0].added),
            ("a.txt", EditOp::Add, 1)
        );
        assert_eq!(
            (
                files[1].op,
                files[1].to.as_str(),
                files[1].added,
                files[1].removed
            ),
            (EditOp::Move, "c.rs", 1, 1)
        );
        assert_eq!(files[2].op, EditOp::Delete);
    }

    #[test]
    fn 换掉一段的对比() {
        let hunk = replace_hunk("a\nb\nc\nd\ne\nf\n", "a\nb\nc\nD\ne\nf\n");
        assert_eq!(hunk.lines, [" a", " b", " c", "-d", "+D", " e", " f"]);
        let hunk = replace_hunk("x", "x\ny");
        assert_eq!(hunk.lines, [" x", "+y"]);
        assert_eq!(whole_file("p\nq")[0].lines, ["+p", "+q"]);
    }

    #[test]
    fn 编号() {
        assert!(is_agent_id("a1f"));
        assert!(!is_agent_id("a"));
        assert!(!is_agent_id("t3"));
        assert!(!is_agent_id("a1/../x"));
    }

    #[test]
    fn 列表里带的提问_去掉输出和改动_长计划截断() {
        let approve = |item: &str| Ask {
            id: "q1".into(),
            item: item.into(),
            kind: AskKind::Approve {
                title: String::new(),
                detail: String::new(),
                choices: Vec::new(),
                custom: false,
            },
        };
        let command = Body::Command {
            command: "git push".into(),
            cwd: String::new(),
            detail: String::new(),
            output: "x".repeat(5000),
            exit: None,
            background: false,
        };
        let edit = Body::Edit {
            files: vec![FileEdit::new(
                "src/a.rs",
                EditOp::Update,
                vec![Hunk::default(); 3],
            )],
            output: String::new(),
        };
        let items = [item("c1", command), item("e1", edit)];
        let brief = AskBrief::of(&approve("c1"), &items);
        let Some(Body::Command {
            command, output, ..
        }) = brief.item.map(|item| item.body)
        else {
            panic!("带上问的那条命令");
        };
        assert_eq!((command.as_str(), output.as_str()), ("git push", ""));
        let Some(Body::Edit { files, .. }) =
            AskBrief::of(&approve("e1"), &items).item.map(|i| i.body)
        else {
            panic!("带上改的文件");
        };
        assert_eq!(
            (files[0].path.as_str(), files[0].hunks.len()),
            ("src/a.rs", 0)
        );
        assert!(
            AskBrief::of(&approve(""), &items).item.is_none(),
            "不对应哪条的不带"
        );
        assert!(AskBrief::of(&approve("gone"), &items).item.is_none());

        let plan = Ask {
            id: "p1".into(),
            item: String::new(),
            kind: AskKind::Plan {
                text: "计".repeat(1000),
                choices: Vec::new(),
            },
        };
        let AskKind::Plan { text, .. } = AskBrief::of(&plan, &items).ask.kind else {
            panic!("计划");
        };
        assert_eq!(text.chars().count(), AskBrief::PLAN + 1);
        assert!(text.ends_with('…'));
    }

    #[test]
    fn 没选模式时用的() {
        let modes = |ids: &[&str], default: &str| -> Vec<Mode> {
            (ids.iter())
                .map(|id| Mode {
                    id: id.to_string(),
                    default: *id == default,
                })
                .collect()
        };
        let claude = modes(
            &["supervised", "edits", "auto", "full", "plan"],
            "supervised",
        );
        assert_eq!(open_mode(Agent::Claude, &claude), "full");
        let root = modes(&["supervised", "edits", "auto", "plan"], "supervised");
        assert_eq!(
            open_mode(Agent::Claude, &root),
            "auto",
            "root 上没有完全访问"
        );
        let codex = modes(&["supervised", "edits", "auto", "full"], "auto");
        assert_eq!(open_mode(Agent::Codex, &codex), "auto");
        let opencode = modes(&["edits", "plan"], "edits");
        assert_eq!(open_mode(Agent::OpenCode, &opencode), "edits");
        assert_eq!(
            open_mode(Agent::Agy, &modes(&["supervised", "plan"], "plan")),
            "plan"
        );
        assert_eq!(open_mode(Agent::Agy, &[]), "");
    }
}
