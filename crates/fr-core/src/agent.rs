//! 对话：终端里的 AI 程序（Claude Code、Codex、OpenCode）连着的那个对话。kuaid 认会话、读程序自己存的
//! 记录、认画面，换成同一套条目（[`Item`]）和要人回答的事（[`Ask`]），客户端照着画对话页；用户在
//! 对话页说的话、点的回答由 kuaid 敲进终端。各家怎么认、怎么读在各自的 agent 实现里（`plugins/`）。
//!
//! 对话跟着终端：编号就是终端的编号，列在会话列表里（[`crate::protocol::TermInfo::talk`]）。
//!
//! 状态的改法（[`State::apply`]）kuaid 和客户端共用：kuaid 按它记着每个对话，订阅的客户端收到同样的
//! [`Event`]，照样改自己那份。

use serde::{Deserialize, Serialize};

use crate::program::Program;

/// 订阅时先发的整份里最多带最后这么多条，更早的用 `chat.history` 取。
pub const SNAPSHOT_ITEMS: usize = 300;

/// 一次发的图片最多这么大（解开以后的字节数）。
pub const IMAGE_MAX: usize = 10 << 20;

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
    /// 程序没在运行
    Stopped,
    /// 从「新建对话」开的，程序没起来（没装、参数不对、镜像没有）：它最后写的几行在 [`Info::error`]，第一句话
    /// 还在 [`Info::queued`] 里，`chat.restart` 再来一次
    Failed,
    /// 从「新建对话」开的，程序起来了，第一句话没能交给它：原因在 [`Info::error`]，那句话还在 [`Info::queued`] 里，
    /// `chat.restart` 再交一次
    Unsent,
    /// 更新的 kuaid 加的
    #[serde(other)]
    Other,
}

impl Status {
    /// 从「新建对话」开的没能开始、要人处理的：写什么。别的是 None。
    pub fn stuck(self) -> Option<&'static str> {
        match self {
            Status::Failed => Some(crate::i18n::tr("启动失败")),
            Status::Unsent => Some(crate::i18n::tr("首条消息未发送")),
            _ => None,
        }
    }

    /// 能不能接着说话（干活时说的排队或插话）。
    pub fn busy(self) -> bool {
        matches!(self, Status::Starting | Status::Running | Status::Waiting)
    }
}

/// 会话列表里带的一点（[`crate::protocol::TermInfo::talk`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Brief {
    pub agent: Program,
    pub status: Status,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    /// 程序那边的会话号（归档、接着对话用）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub session: String,
    /// 对话的名字：程序起的，没有的是头一句话。窗口标题里没有的照它写
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// 实际在改的工作树的目录：同一个仓库的另一个工作树（程序自己开的、用户叫它去的）。就在 `cwd`
    /// 那个工作树里时空着
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub work: String,
    /// 程序用的配置目录（同 [`crate::quota::Account::homes`] 的写法，默认的是空串）：认它用的是哪个订阅
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<String>,
    /// 刚打开（接着以前的对话开的也算）、还没问过它：停在输入框上不算做完了一轮，没有回复可看
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub blank: bool,
    /// 派出去的子会话还有在跑的（[`Info::subs`]）：自己停下了，活还没完
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub subs: bool,
    /// 放到后台的命令还有在跑的：同上。只等人来连的（开发服务器）不算
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub jobs: bool,
    /// 等着回答的第一件事
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<AskBrief>,
    /// 这一次运行各组由哪个插件做（详情面板的「提供方」）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub by: Vec<By>,
    /// 没起来的（[`Status::Failed`]）：程序最后写的几行；第一句话没交成的（[`Status::Unsent`]）：原因
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
    /// 停在用量上限上：什么时候重置（1970 年以来的秒数）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capped: Option<u64>,
}

impl Brief {
    /// 停下了、要人处理的写什么：没能开始的（[`Status::stuck`]），额度用完的（重置以后不算）。`now` 是
    /// 1970 年以来的秒数。
    pub fn trouble(&self, now: u64) -> Option<&'static str> {
        let capped = self.capped.is_some_and(|resets| now < resets);
        (self.status.stuck()).or_else(|| capped.then(|| crate::i18n::tr("额度用完")))
    }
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
        if let Some(what) = &mut ask.what {
            Self::trim(what);
        }
        let item = (items.iter().rev())
            .find(|item| !ask.item.is_empty() && item.id == ask.item)
            .map(|item| {
                let mut item = item.clone();
                Self::trim(&mut item.body);
                item
            });
        AskBrief { ask, item }
    }

    /// 去掉输出、改动的内容，参数截短。
    fn trim(body: &mut Body) {
        match body {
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
    }
}

/// 超过 `max` 个字的截掉，末尾加「…」。
fn cut(text: &mut String, max: usize) {
    if let Some((at, _)) = text.char_indices().nth(max) {
        text.truncate(at);
        text.push('…');
    }
}

/// 会话常变的那些（变了整份重发，所以不放大的东西）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Info {
    pub agent: Program,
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
    /// 账号的用量（5 小时、每周这些）：kuaid 照它读到的订阅额度填
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub limits: Vec<Limit>,
    /// 上下文用了多少
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<Context>,
    /// 干活时发的、还没交给程序的话
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queued: Vec<Queued>,
    /// 派出去、还在跑的子会话，先派的在前
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subs: Vec<SubTalk>,
    /// 这是派出去的子会话自己的对话（`chat.watch` 带着 `sub`）：里面能做什么。主对话、做完了的没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<SideCan>,
    /// 排着的能马上交给程序（`chat.push`），不等手上的干完
    #[serde(default, skip_serializing_if = "is_false")]
    pub push: bool,
    /// 正在进行的这一轮从什么时候开始（1970 年以来的毫秒数）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<u64>,
    /// 正在运行的命令、调用的工具，一行：做完了才写进记录的程序才有
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub doing: String,
    /// 实际在改的工作树的目录：同一个仓库的另一个工作树（程序自己开的、用户叫它去的）。就在 `cwd`
    /// 那个工作树里时空着
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub work: String,
    /// 在等代理就绪，就绪后才启动程序；发的话排在 `queued` 里（见 [`crate::proxy`]）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait: Option<crate::proxy::Wait>,
    /// 正在压缩对话：开始的时刻（1970 年以来的毫秒数）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compacting: Option<u64>,
    /// 这一次运行各组由哪个插件做（会话、画面和操作）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub by: Vec<By>,
    /// 程序在运行，它的界面有一阵认不出了：对话里操作不了，要到终端操作
    #[serde(default, skip_serializing_if = "is_false")]
    pub unseen: bool,
    /// 「画面和操作」组还有别的插件能做：认不出界面时给「更换提供方」
    #[serde(default, skip_serializing_if = "is_false")]
    pub swap: bool,
    /// 程序的 mod 在输入框上方画的横条，几个 mod 画了就有几条（见 [`crate::mods`]）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub band: Vec<crate::mods::Node>,
    /// 它们开着的面板；画面用 [`crate::mods::PANE`] 读
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub panes: Vec<crate::mods::Pane>,
    /// 有上下文的明细，用 [`crate::mods::CONTEXT`] 读
    #[serde(default, skip_serializing_if = "is_false")]
    pub parts: bool,
    /// 停在用量上限上：重置后替不替人继续
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rest: Option<Rest>,
    /// 发给别的会话、在等回复的消息
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub awaits: Vec<crate::mail::Await>,
    /// 旁问（`/btw`）；程序没有的是 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asides: Option<Asides>,
}

/// 旁问：不打断主对话问的一句。不进对话记录，也不算在等人；kuaid 记着最近几条，它重启就没了。用
/// [`crate::protocol::method::CHAT_ASIDE`] 问、收起、打开。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asides {
    /// 从对话里发的话以这几个词开头就是旁问（`/btw`）
    pub words: Vec<String>,
    /// 卡片开着
    #[serde(default, skip_serializing_if = "is_false")]
    pub open: bool,
    /// 再问一句时，程序看得到前几条的问和答
    #[serde(default, skip_serializing_if = "is_false")]
    pub again: bool,
    /// 最新的一条能交给子任务接着做
    #[serde(default, skip_serializing_if = "is_false")]
    pub fork: bool,
    /// 先问的在前
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub list: Vec<Aside>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Aside {
    pub id: String,
    pub ask: String,
    /// Markdown。只画在屏幕上的程序，是照画面还原的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub answer: String,
    /// 没答成的原因。它和 `answer` 都空着是还在答
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
}

impl Aside {
    pub fn busy(&self) -> bool {
        self.answer.is_empty() && self.error.is_empty()
    }
}

/// `text` 是旁问的话，问的是什么（只有那个词的是空的）。
pub fn aside_of<'a>(text: &'a str, words: &[String]) -> Option<&'a str> {
    let text = text.trim();
    (words.iter()).find_map(|word| {
        // 中文输入法打出来的全角 `／` 一样认
        let full = || (text.strip_prefix('／')?).strip_prefix(word.strip_prefix('/')?);
        let rest = text.strip_prefix(word.as_str()).or_else(full)?;
        (rest.is_empty() || rest.starts_with(char::is_whitespace)).then(|| rest.trim())
    })
}

/// `chat.aside` 的参数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AsideAsk {
    pub id: String,
    pub act: AsideAct,
    /// 问什么
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AsideAct {
    #[default]
    Ask,
    /// 重新打开收起了的
    Open,
    Close,
    /// 最新的一条交给子任务
    Fork,
}

/// 见 [`Info::rest`]。开关用 [`crate::protocol::method::CHAT_GO_ON`] 改。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rest {
    /// 停在哪一条上（[`Item::id`]）
    pub item: String,
    pub on: bool,
    /// 什么时候重置（1970 年以来的秒数）；还不知道是 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
}

/// 在对话里操作没做成、怪「画面和操作」组的提供方（认不出界面、按了没反应），又有别的插件能做时，错误的
/// `details` 带着它：各端给「更换提供方」。
pub fn swappable(err: &anyhow::Error) -> bool {
    use crate::protocol::ApiError;
    (err.chain()
        .find_map(|cause| cause.downcast_ref::<ApiError>()))
    .is_some_and(|api| api.details["swap"] == true)
}

/// 话没交出去，键盘被终端里的一个框占着：那个框作为提问（[`Ask::screen`]）给人，处理完再发。
pub fn held(err: &anyhow::Error) -> bool {
    use crate::protocol::ApiError;
    (err.chain()
        .find_map(|cause| cause.downcast_ref::<ApiError>()))
    .is_some_and(|api| api.details["held"] == true)
}

/// 一个组这一次由谁做。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct By {
    /// `session`、`screen`
    pub group: String,
    /// 插件的名字、版本
    pub plugin: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub version: String,
    /// 随 Kuai 提供
    #[serde(default, skip_serializing_if = "is_false")]
    pub builtin: bool,
}

impl By {
    /// 给人看的两样：组的名字，提供方（「内置」，或插件的名字）。
    pub fn shown(&self) -> (String, String) {
        let who = match self.builtin {
            true => crate::i18n::tr("内置").to_string(),
            false => self.plugin.clone(),
        };
        (crate::plugins::group_label(&self.group), who)
    }
}

impl Info {
    /// 会话列表里带的一点；等着回答的（[`Brief::ask`]，在 [`State::asks`] 里）、后台的命令、配置目录由调用的填。
    pub fn brief(&self) -> Brief {
        Brief {
            agent: self.agent,
            status: self.status,
            model: self.model.clone(),
            session: self.session.clone(),
            title: self.title.clone(),
            work: self.work.clone(),
            home: None,
            blank: false,
            subs: !self.subs.is_empty(),
            jobs: false,
            ask: None,
            by: self.by.clone(),
            error: match self.status.stuck() {
                Some(_) => self.error.clone(),
                None => String::new(),
            },
            capped: None,
        }
    }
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
    /// 附了几张图
    #[serde(default, skip_serializing_if = "is_zero")]
    pub images: usize,
    /// 这几张图，取得到的才有（新建对话的第一句）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shots: Vec<Image>,
}

impl Queued {
    /// 新建对话的第一句话，程序起来就交。
    pub fn first(text: &str, shots: Vec<Image>) -> Queued {
        Queued {
            id: "first".into(),
            text: text.to_string(),
            images: shots.len(),
            shots,
        }
    }

    /// 气泡里写的字：图画不出来的写上有几张。
    pub fn shown(&self) -> String {
        match self.images {
            n if n > self.shots.len() => crate::tf!(
                "{text}（{n} 张图片）",
                text = self.text.as_str(),
                n = n.to_string()
            ),
            _ => self.text.clone(),
        }
    }

    pub fn is_first(&self) -> bool {
        self.id == "first"
    }
}

/// 派出去的一个子会话。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubTalk {
    pub id: String,
    /// 给它起的名字；没起的是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// 派它做什么
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// 什么时候派的（Unix 毫秒）。做完了又给它派活的，是最近那次
    #[serde(default)]
    pub at: u64,
    /// 那以后做了几步
    #[serde(default)]
    pub steps: u32,
}

/// 在子会话自己的对话里能做什么。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SideCan {
    /// 能给它发话（[`Send::sub`]）
    #[serde(default, skip_serializing_if = "is_false")]
    pub say: bool,
    /// 能停下它（[`Stop::sub`]）
    #[serde(default, skip_serializing_if = "is_false")]
    pub stop: bool,
    /// 程序不让给它发话的，写原因
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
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
    /// 这个会话能换到「完全访问」，程序因此在「规划」里也不拦：「规划」的说明写明
    /// （[`crate::agent_view::LOOSE_PLAN`]）
    #[serde(default, skip_serializing_if = "is_false")]
    pub loose: bool,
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

/// 话后面接上附件在主机上的路径（一行一个）：图片以外的文件先传到主机，路径随消息发。
pub fn with_paths(text: &str, paths: &[String]) -> String {
    if paths.is_empty() {
        return text.to_string();
    }
    let list = paths.join("\n");
    match text.trim().is_empty() {
        true => list,
        false => format!("{}\n\n{list}", text.trim_end()),
    }
}

/// 开会话时没选模式（[`Open::mode`] 空着）用的：主机标成默认的那种（[`Caps::settle_mode`]）。空的是程序没有
/// 模式，或者照预设的命令、说不出是哪种。
pub fn open_mode(modes: &[Mode]) -> &str {
    (modes.iter().find(|mode| mode.default)).map_or("", |mode| mode.id.as_str())
}

impl Caps {
    /// 开会话没选模式时用哪种，标成默认的那个：命令 `command` 自己写着确认方式的照它；没写的用程序表里这家
    /// 先用的（[`crate::program::Chat::modes`]），再没有照程序报的，程序也没说的是第一个。
    pub fn settle_mode(&mut self, program: Program, command: &str) {
        let has = |id: &str| self.modes.iter().any(|mode| mode.id == id);
        let first = match crate::task::own_confirm(program, command) {
            Some(own) => own.and_then(|own| program.mode_of(own)).map(str::to_string),
            None => {
                let listed = program.chat.as_ref().map_or(&[][..], |chat| chat.modes);
                let said = self.modes.iter().find(|mode| mode.default);
                (listed
                    .iter()
                    .copied()
                    .find(|id| has(id))
                    .map(str::to_string))
                .or_else(|| Some(said.or(self.modes.first())?.id.clone()))
            }
        };
        for mode in &mut self.modes {
            mode.default = first.as_ref() == Some(&mode.id);
        }
    }
}

/// 没选权限模式的新对话。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Unpicked {
    /// 启动时给程序写明的；空的是不写，照预设的命令、程序自己的设置
    pub mode: String,
    /// 起来以前界面上写的；空的是说不出是哪种
    pub shown: String,
}

/// 用命令 `command` 开、没选权限模式的新对话用哪种。`modes`：主机问过的（[`Caps::settle_mode`] 标过），没问过
/// 是空的，照程序表。
pub fn unpicked(program: Program, command: &str, modes: &[Mode], root: bool) -> Unpicked {
    let known = open_mode(modes);
    if let Some(own) = crate::task::own_confirm(program, command) {
        let own = own.and_then(|own| program.mode_of(own)).unwrap_or(known);
        return Unpicked {
            mode: String::new(),
            shown: own.to_string(),
        };
    }
    let listed = program.chat.as_ref().map_or(&[][..], |chat| chat.modes);
    let barred = root && program.args().is_some_and(|args| args.no_root_skip);
    let mode = match (listed.is_empty(), known) {
        (true, _) => "",
        (false, "") => (listed.iter().copied())
            .find(|id| !(barred && *id == "full"))
            .unwrap_or(""),
        (false, known) => known,
    };
    Unpicked {
        mode: mode.to_string(),
        shown: match known {
            "" => mode.to_string(),
            known => known.to_string(),
        },
    }
}

/// 权限模式 `now` 比选的 `want` 宽松：`want` 里要问人、不让做的，它不问就做。有一个不认识的不算。
pub fn looser(now: &str, want: &str) -> bool {
    let rank = |mode: &str| {
        ["plan", "supervised", "edits", "auto", "full"]
            .iter()
            .position(|one| *one == mode)
    };
    rank(now)
        .zip(rank(want))
        .is_some_and(|(now, want)| now > want)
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

/// 子任务里做的事。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sub {
    /// 它自己的那个对话（子会话）的编号：带着它看整段（[`HistoryAsk::sub`]）。看不了的是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// 一共调了几次工具
    #[serde(default)]
    pub total: u32,
    /// 最近的若干步：只带画一行要的（做什么、对谁、状态），不带参数、对比和输出
    #[serde(default)]
    pub steps: Vec<Item>,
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
        /// 写给模型自己看的（Antigravity CLI 只给英文的摘要）：只写一行「思考」，点开才看得到
        #[serde(default, skip_serializing_if = "is_false")]
        folded: bool,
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
        /// 结果里的图（读了一张图片、截的屏）
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<Image>,
        /// 子任务里做的事（`class` 是 [`ToolClass::Agent`] 的）
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sub: Option<Sub>,
    },
    /// 待办清单（Claude 的 TodoWrite、Codex 的计划步骤）
    Todo { todos: Vec<Todo> },
    /// 提出的计划（Markdown）
    Plan { text: String },
    /// 发给人的文件（Claude Code 的 SendUserFile）：带一句说明（Markdown）
    Sent {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
        files: Vec<SentFile>,
    },
    /// 写了一条项目记忆（kuaid 从工具调用换来的）：名称、说明
    Noted {
        name: String,
        about: String,
        /// 写进了哪个项目（编号）；说不出的是空的，照会话启动时的目录找
        #[serde(default, skip_serializing_if = "String::is_empty")]
        project: String,
    },
    /// 提示：换了模型、压缩了对话
    Notice {
        text: String,
        /// 英文写法，见 [`Body::said`]
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text_en: String,
        #[serde(default, skip_serializing_if = "is_false")]
        warn: bool,
    },
    /// 出错
    Error {
        /// 程序的原话；程序没说的，是 agent 实现写的一句
        text: String,
        /// 英文写法，见 [`Body::said`]
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text_en: String,
        /// 归了类的原因；认不出的、旧的 kuaid 记的是 [`Fail::Other`]（照原话显示）
        #[serde(default, skip_serializing_if = "Fail::is_other")]
        fail: Fail,
        /// 程序重试了几次才放弃
        #[serde(default, skip_serializing_if = "is_zero32")]
        retries: u32,
        /// 到了哪一项用量上限（[`Fail::Limit`]）：`5h`、`7d` 这样的编号，不知道是空的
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
        Body::notice("", false)
    }
}

impl Body {
    /// 一句提示，照程序的原话。
    pub fn notice(text: impl Into<String>, warn: bool) -> Body {
        Body::Notice {
            text: text.into(),
            text_en: String::new(),
            warn,
        }
    }

    /// Kuai 自己写的一句提示：`say` 照界面语言写，两种语言各写一遍，由各端照自己的取。
    pub fn note(say: impl Fn() -> String, warn: bool) -> Body {
        use crate::i18n::{Lang, scoped};
        let written = |lang| {
            let _lang = scoped(Some(lang));
            say()
        };
        Body::Notice {
            text: written(Lang::Zh),
            text_en: written(Lang::En),
            warn,
        }
    }

    /// 提示、出错写着什么，照界面语言：agent 实现自己写的一句带着英文写法，程序的原话没有，哪种语言都照它。
    /// 别的是空的。
    pub fn said(&self) -> &str {
        let (Body::Notice { text, text_en, .. } | Body::Error { text, text_en, .. }) = self else {
            return "";
        };
        match crate::i18n::lang() {
            language if !language.is_chinese() && !text_en.is_empty() => text_en,
            _ => text,
        }
    }

    /// 没归类的出错（照原话显示）。
    pub fn error(text: impl Into<String>) -> Body {
        Body::failure(text, Fail::Other)
    }

    /// 归了类的出错。
    pub fn failure(text: impl Into<String>, fail: Fail) -> Body {
        Body::Error {
            text: text.into(),
            text_en: String::new(),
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

impl Image {
    /// 新建对话附的第 `nth` 张图，主机还没给编号：界面拿手上的画，不去取。
    pub fn fresh(nth: usize) -> Image {
        Image {
            id: format!("new:{nth}"),
            ..Image::default()
        }
    }
}

/// 发给人的一个文件。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentFile {
    /// 主机上的绝对路径
    pub path: String,
    /// 多少字节；不知道是 0
    #[serde(default, skip_serializing_if = "is_zero64")]
    pub size: u64,
    /// 直接摆出来的图；没有的列成卡片
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<Image>,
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
    /// 不用做了
    Skipped,
    /// 没做成
    Failed,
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
    /// 要批准的事，记录里没有那一条的（命令、改动、工具的参数）：各端照它写
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what: Option<Box<Body>>,
    /// 程序没停下来等：一边接着干一边问的，什么时候答都行，只答几题也行。发话、停下照常。在 [`State::asks`] 里排在
    /// 要马上答的后面
    #[serde(default, skip_serializing_if = "is_false")]
    pub later: bool,
    /// 对话里答不了的（[`AskKind::Approve`] 的 `terminal`）：终端里它那一块画面，人看着按键
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<Box<Glimpse>>,
    #[serde(flatten)]
    pub kind: AskKind,
}

/// 键盘被一个没认出来的框占着时那张卡片上的「关闭」（[`Choice::id`]）：只收起卡片，不按键
pub const HIDE: &str = "hide";

/// 终端里的一块画面，和能按的键。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Glimpse {
    /// 宽几格
    pub columns: u16,
    pub rows: Vec<Vec<crate::mods::Span>>,
    /// 键名（[`crate::keys::parse`]），照这个先后摆
    pub keys: Vec<String>,
    /// 整个界面一直没认出来才给的：程序在不在等人说不准（[`Ask::unsure`]）
    #[serde(default, skip_serializing_if = "is_false")]
    pub guess: bool,
}

impl Ask {
    /// 只是给人看一眼的：不算程序在等人，不提醒、不挡着别的。
    pub fn unsure(&self) -> bool {
        self.screen.as_ref().is_some_and(|screen| screen.guess)
    }

    /// 没停下来等的（[`Ask::later`]）有哪几题：各端照题目的编号记着收起来的是哪几题。
    pub fn later_ids(&self) -> impl Iterator<Item = &str> {
        let questions = match &self.kind {
            AskKind::Question { questions } if self.later => questions.as_slice(),
            _ => &[],
        };
        questions.iter().map(|one| one.id.as_str())
    }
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
        /// 不是批准工具调用，是让人选一样：`title` 是整句，照原样写；按钮写选项自己的说法，第一个是
        /// 主按钮
        #[serde(default, skip_serializing_if = "is_false")]
        custom: bool,
        /// 程序开着的菜单、对话框，对话里答不了：各端照 [`Ask::screen`] 画出来给人按键，`title` 空着的写
        /// 「终端正在等待操作」（这些话由各端照自己的语言写，kuaid 不写）
        #[serde(default, skip_serializing_if = "is_false")]
        terminal: bool,
        /// `detail` 是要做的事的全文（命令、对比、新文件的内容）：等宽、放在能滚的框里
        #[serde(default, skip_serializing_if = "is_false")]
        code: bool,
        /// 选项是从低到高的几档（思考深度）：排成一行
        #[serde(default, skip_serializing_if = "is_false")]
        row: bool,
    },
    /// 提问
    Question { questions: Vec<Question> },
    /// 批准计划（Claude 的 ExitPlanMode）
    Plan { text: String, choices: Vec<Choice> },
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
    /// 程序写在这一项后面的说明
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// 现在用着的是这一项
    #[serde(default, skip_serializing_if = "is_false")]
    pub current: bool,
}

impl Choice {
    pub fn new(id: impl Into<String>, kind: ChoiceKind, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind,
            label: label.into(),
            detail: String::new(),
            current: false,
        }
    }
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
    /// 不选、关掉（程序的菜单、对话框）
    Cancel,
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

impl Snapshot {
    /// 刚开的对话，主机的那份还没到：在启动 `agent`，写的第一句话、附的 `shots` 张图（[`Image::fresh`]）
    /// 已经在上面。
    pub fn opening(agent: Program, text: &str, shots: usize) -> Snapshot {
        let first = (shots > 0 || !text.trim().is_empty())
            .then(|| Queued::first(text, (0..shots).map(Image::fresh).collect()));
        Snapshot {
            info: Info {
                agent,
                status: Status::Starting,
                queued: first.into_iter().collect(),
                ..Info::default()
            },
            ..Snapshot::default()
        }
    }
}

/// 答了几题写成的一句话：题目一行，回答一行，几题隔开。题目前面不写 `>`：Codex 有时在后面每一行都补一个。
pub fn answered(all: &[(String, String)]) -> String {
    let one = |(question, answer): &(String, String)| format!("{question}\n{answer}");
    all.iter().map(one).collect::<Vec<_>>().join("\n\n")
}

/// 两句话的字一样，空白不算。
pub fn same_words(a: &str, b: &str) -> bool {
    let chars = |text| str::split_whitespace(text).flat_map(str::chars);
    chars(a).eq(chars(b))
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
    /// 刚发出去的 `text` 是不是已经在会话里、排上了队。空白不算：程序收下时会改行尾的空格、制表符。
    pub fn has_said(&self, text: &str) -> bool {
        let said = |own: &str| same_words(own, text);
        (self.items.iter().rev().take(8))
            .any(|item| matches!(&item.body, Body::User { text, .. } if said(text)))
            || (self.info.queued.iter()).any(|queued| said(&queued.text))
    }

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
                    | Body::Reasoning { text: old, .. }
                    | Body::Command { output: old, .. }
                    | Body::Tool { output: old, .. } => old.push_str(&text),
                    _ => return Changed::Nothing,
                }
                Changed::Item(at)
            }
            Event::Ask(ask) => {
                match self.asks.iter_mut().find(|old| old.id == ask.id) {
                    Some(old) => *old = *ask,
                    None => {
                        let after = (self.asks.iter())
                            .position(|one| one.later && !ask.later)
                            .unwrap_or(self.asks.len());
                        self.asks.insert(after, *ask);
                    }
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
            now: web_time::SystemTime::now()
                .duration_since(web_time::UNIX_EPOCH)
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
    pub agent: Program,
    /// 预设的命令：用其中的程序、前面设的环境变量（`CLAUDE_CONFIG_DIR=… claude`），Claude 还用
    /// `--settings` 里的 `env`；别的参数不用。空着用 [`Program::bin`]
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub command: String,
    /// 开哪个 shell（同 [`crate::protocol::TermOpen::shell`]）：开终端跑原生程序的那一种才用，空着由
    /// kuaid 定
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shell: Vec<String>,
    /// 会话列表里的名字（和终端的键一样算）
    pub key: String,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub effort: String,
    /// 空着：新对话用 [`unpicked`] 说的那种，接着旧对话的照程序自己的设置
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mode: String,
    /// 速度档；空着是程序的默认
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tier: String,
    /// 接着程序那边的这个会话
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub resume: String,
    /// 转交：从这个会话接着做，第一句话带上它的对话记录在哪
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub from: String,
    /// 第一句话（可以空：先开着）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<NewImage>,
    /// 新开一个工作树、开在里面（`cwd` 是仓库，见 [`crate::protocol::TermOpen::worktree`]）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<crate::worktree::NewWorktree>,
    /// 在运行环境里运行（[`crate::protocol::CAP_RUNNERS`]）。没给的照命令对得上的预设，接着以前的会话照它原来的；
    /// 编号是空的就是不用
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner: Option<crate::runners::Picked>,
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
    /// 发给派出去的这个子会话（[`SubTalk::id`]）；空的是主对话
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sub: String,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<NewImage>,
}

/// `chat.cancel` 的参数：停下正在进行的这一轮。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stop {
    pub id: String,
    /// 停下派出去的这个子会话；空的是主对话
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sub: String,
}

/// `chat.send` 的回答。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sent {
    /// 交之前对话里最后一句用户的话的 [`Item::id`]，还没说过话是空的。这句话在记录里出现时才有编号，
    /// 要认出它就在这一条后面找原文一样的：前面可能说过一模一样的话
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub after: String,
    /// 是旁问，没进对话：[`Aside::id`]
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub aside: String,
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
    /// 照着画面（[`Ask::screen`]）按的键、输入的字：给了的不是选选项
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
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
}

/// `chat.go_on` 的参数：这个会话额度重置后替不替人继续。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoOn {
    pub id: String,
    pub on: bool,
}

/// `chat.history` 的参数：第 `before` 条之前的最多 `limit` 条。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryAsk {
    pub id: String,
    /// 看它派出去的哪个子会话的；空着是它自己的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sub: String,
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
    pub agent: Program,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub command: String,
    /// 不用存着的，重新读
    #[serde(default, skip_serializing_if = "is_false")]
    pub refresh: bool,
    /// 上次回的是旧的（[`CapsReply::stale`]）：等重问的问完
    #[serde(default, skip_serializing_if = "is_false")]
    pub wait: bool,
}

/// `chat.caps` 的回答。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapsReply {
    #[serde(flatten)]
    pub caps: Caps,
    /// 存了一阵的，正在重问：先照这个列，再带 `wait` 问一次换成新的
    #[serde(default, skip_serializing_if = "is_false")]
    pub stale: bool,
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

fn is_zero64(n: &u64) -> bool {
    *n == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 权限模式谁更宽松() {
        assert!(looser("full", "plan") && looser("full", "auto") && looser("supervised", "plan"));
        assert!(!looser("plan", "supervised") && !looser("edits", "edits"));
        assert!(
            !looser("full", "") && !looser("yolo", "plan"),
            "不认识的不算"
        );
    }

    #[test]
    fn 自己写的提示两种语言各一句_原话不分语言() {
        use crate::i18n::{Lang, scoped, tr};
        let own = Body::note(|| tr("对话已压缩").into(), false);
        let theirs = Body::notice("rate limited", true);
        let wrote = Body::Error {
            text: "登录已过期".into(),
            text_en: "Signed out".into(),
            fail: Fail::Auth,
            retries: 0,
            limit: String::new(),
            resets: None,
        };
        for (lang, note, error) in [
            (Lang::Zh, "对话已压缩", "登录已过期"),
            (Lang::En, "Conversation compacted", "Signed out"),
        ] {
            let _lang = scoped(Some(lang));
            assert_eq!((own.said(), wrote.said()), (note, error));
            assert_eq!(theirs.said(), "rate limited");
        }
        assert_eq!(
            Body::User {
                text: "看看".into(),
                images: vec![]
            }
            .said(),
            ""
        );
    }

    #[test]
    fn 文件路径接在话后面() {
        assert_eq!(with_paths("看看", &[]), "看看");
        assert_eq!(with_paths("看看 ", &["/a.log".into()]), "看看\n\n/a.log");
        assert_eq!(with_paths("", &["/a".into(), "/b".into()]), "/a\n/b");
    }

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
    fn 刚发出的话在不在会话里_空白不算() {
        let mut state = State::default();
        let said = "先看 main：\n1. 改动 \n2. 文案";
        assert!(!state.has_said(said));
        let body = Body::User {
            text: "先看 main： 1. 改动\n2. 文案".into(),
            images: Vec::new(),
        };
        state.items.push(item("u1", body));
        assert!(state.has_said(said));
        assert!(!state.has_said("先看 main"));
        state.info.queued.push(Queued {
            text: "接着做\n".into(),
            ..Queued::default()
        });
        assert!(state.has_said("接着做"));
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
            what: None,
            later: false,
            screen: None,
            kind: AskKind::Approve {
                title: "运行命令".into(),
                detail: String::new(),
                choices: vec![Choice::new("allow", ChoiceKind::Allow, "")],
                custom: false,
                terminal: false,
                code: false,
                row: false,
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
                images: Vec::new(),
                sub: None,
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
            text_en: String::new(),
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
    fn 列表里带的提问_去掉输出和改动_长计划截断() {
        let approve = |item: &str| Ask {
            id: "q1".into(),
            item: item.into(),
            what: None,
            later: false,
            screen: None,
            kind: AskKind::Approve {
                title: String::new(),
                detail: String::new(),
                choices: Vec::new(),
                custom: false,
                terminal: false,
                code: false,
                row: false,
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

        // 记录里没有的：提问带着的那一份也去掉改动
        let mut own = approve("");
        own.what = Some(Box::new(items[1].body.clone()));
        let brief = AskBrief::of(&own, &items);
        assert!(brief.item.is_none());
        let Some(Body::Edit { files, .. }) = brief.ask.what.as_deref() else {
            panic!("{brief:?}");
        };
        assert!(files[0].hunks.is_empty());
        let plan = Ask {
            id: "p1".into(),
            item: String::new(),
            what: None,
            later: false,
            screen: None,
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
        let settled = |program: Program, command: &str, ids: &[&str], default: &str| {
            let mut caps = Caps {
                modes: (ids.iter())
                    .map(|id| Mode {
                        id: id.to_string(),
                        default: *id == default,
                    })
                    .collect(),
                ..Caps::default()
            };
            caps.settle_mode(program, command);
            assert!(caps.modes.iter().filter(|mode| mode.default).count() <= 1);
            caps.modes
        };
        // 写明的、界面上写的
        let opened = |program: Program, command: &str, modes: &[Mode], root: bool| {
            let found = unpicked(program, command, modes, root);
            (found.mode, found.shown)
        };
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        let (claude, codex) = (Program::CLAUDE, Program::CODEX);
        let all = ["supervised", "edits", "auto", "full", "plan"];

        let modes = settled(claude, "claude", &all, "supervised");
        assert_eq!(open_mode(&modes), "full");
        assert_eq!(
            opened(claude, "claude", &modes, false),
            pair("full", "full")
        );
        // root 上没有「完全访问」：问没问过都用「自动」
        let root = settled(
            claude,
            "claude",
            &["supervised", "edits", "auto", "plan"],
            "",
        );
        assert_eq!(open_mode(&root), "auto");
        assert_eq!(opened(claude, "claude", &root, true), pair("auto", "auto"));
        assert_eq!(opened(claude, "claude", &[], true), pair("auto", "auto"));
        assert_eq!(opened(claude, "claude", &[], false), pair("full", "full"));

        // 预设的命令自己写着的照它，不另写；说不出是哪种的哪个都不标
        let plan = "CLAUDE_CONFIG_DIR=~/b claude --permission-mode plan";
        let modes = settled(claude, plan, &all, "supervised");
        assert_eq!(open_mode(&modes), "plan");
        assert_eq!(opened(claude, plan, &modes, false), pair("", "plan"));
        assert_eq!(opened(claude, plan, &[], false), pair("", "plan"));
        let other = "claude --permission-mode dontAsk";
        let modes = settled(claude, other, &all, "supervised");
        assert_eq!(open_mode(&modes), "");
        assert_eq!(opened(claude, other, &modes, false), pair("", ""));

        let modes = settled(
            codex,
            "codex",
            &["supervised", "edits", "auto", "full"],
            "auto",
        );
        assert_eq!(opened(codex, "codex", &modes, false), pair("auto", "auto"));
        // 程序表里没说先用哪种的：不写明，照程序报的显示
        let opencode = Program::OPENCODE;
        let modes = settled(opencode, "opencode", &["edits", "plan"], "edits");
        assert_eq!(
            opened(opencode, "opencode", &modes, false),
            pair("", "edits")
        );
        let modes = settled(Program::AGY, "agy", &["supervised", "plan"], "plan");
        assert_eq!(open_mode(&modes), "plan");
        let modes = settled(Program::AGY, "agy", &["supervised", "plan"], "");
        assert_eq!(open_mode(&modes), "supervised", "程序没说的是第一个");
        assert_eq!(opened(Program::AGY, "agy", &[], false), pair("", ""));
    }
}
