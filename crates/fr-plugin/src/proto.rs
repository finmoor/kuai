//! 消息里的数据。时刻一律是 1970 年以来的毫秒数；不认得的字段忽略。每个方法的收发、例子见
//! `plugins/docs/`，里面的 JSON 由测试照这里的类型核对。

use std::collections::BTreeMap;

use fr_core::agent::{Body, Item, TurnEnd};
use fr_core::offers::Client;
pub use fr_core::plugins::{Up, WebPage};
pub use fr_core::protocol::Can;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::cells;
use crate::manifest::Group;

fn is_false(value: &bool) -> bool {
    !*value
}

// ---------- 握手 ----------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Initialize {
    pub protocol: u32,
    /// kuaid 的版本
    #[serde(default)]
    pub kuaid: String,
    #[serde(default)]
    pub os: String,
    /// 插件的设置（清单的 `[[setting]]`）现在填的值。改了以后 kuaid 重起它
    #[serde(default, skip_serializing_if = "fr_core::form::Values::is_empty")]
    pub settings: fr_core::form::Values,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Initialized {
    pub protocol: u32,
    #[serde(default)]
    pub lanes: Lanes,
    /// 接了哪些方法。`kuai plugin check` 照它看清单里写的有没有漏接，不写的不查
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub methods: Option<Vec<String>>,
}

/// 能同时处理几个请求。kuaid 不多发，多的在它那边排队。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lanes {
    /// 平常的：读、看、列
    pub watch: u32,
    /// 做得久的（[`Lanes::ACT`]）：单独一条道，不堵别的请求
    pub act: u32,
}

impl Lanes {
    /// 走 `act` 那条道的方法。
    pub const ACT: [&str; 22] = [
        "caps",
        "carry.apply",
        "carry.own",
        "carry.sync",
        "command.run",
        "connect.open",
        "files.get",
        "files.put",
        "files.remove",
        "forge.create",
        "oneshot",
        "quota",
        "quota.reset",
        "reach.command",
        "runner.done",
        "runner.wrap",
        "secret.get",
        "secret.list",
        "service.sync",
        "sessions.search",
        "step.run",
        "view.action",
    ];
}

impl Default for Lanes {
    fn default() -> Lanes {
        Lanes { watch: 4, act: 4 }
    }
}

// ---------- 身份和上下文 ----------

/// 会话级的请求都带着：四样有一样和 kuaid 现在的不一样，就是旧的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct At {
    /// 终端的编号（`t12`）
    pub session: String,
    /// 这个终端里第几次运行 AI 程序（不分哪家），只增
    pub run: u64,
    /// 这次运行连着的第几个对话
    pub bind: u64,
    /// 这个组现在是第几次接手
    pub serve: u64,
}

/// 程序级的请求带的上下文。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Ctx {
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub home: String,
    #[serde(default)]
    pub cwd: String,
    /// 程序表里的编号
    #[serde(default)]
    pub program: String,
    /// 正在跑的那个进程的命令行；没在跑的是空的
    #[serde(default)]
    pub argv: Vec<String>,
    /// 要起程序问的（`caps`、`quota`）：预设的命令整条，原样（前面设的变量也在）；空的是程序自己的名字
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub command: String,
    /// 命令前面设的变量、预设里的变量。会话的只给会话组
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// 程序的版本：`locate` 报过才有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default)]
    pub user: User,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    #[serde(default)]
    pub root: bool,
}

// ---------- 会话开始、结束、绑定 ----------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionOpen {
    pub at: At,
    /// 这次是为哪个组开的
    pub group: Group,
    #[serde(default)]
    pub ctx: Ctx,
    /// 这家程序自己的那个进程（不是 shell，不是包装脚本）。在运行环境里的看不到，没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// 它什么时候起的；查不到是 0
    #[serde(default)]
    pub started: u64,
    #[serde(default)]
    pub argv: Vec<String>,
    #[serde(default)]
    pub title: String,
    /// 启动时指定的会话号：在运行环境里的照它认。别的不带，照进程和命令行认
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    /// 在运行环境里
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner: Option<Inside>,
}

/// 通知 `bind.set`：这次运行连着的对话定下来了、换了。`at` 是新的。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BindSet {
    pub at: At,
    pub conversation: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionClose {
    pub at: At,
    pub group: Group,
}

// ---------- 认会话 ----------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LocateAsk {
    pub at: At,
    /// 终端现在的标题
    #[serde(default)]
    pub title: String,
    /// kuaid 自己照进程认出来的会话号，有就照它。只有插件认不准的程序带着（`agy`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    /// 这次运行开着的对话，后开的在后：kuaid 照程序占着的锁文件认的，只有写锁的程序（`codex`）有。空的是看不出
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open: Vec<String>,
    /// 别的进程开着的对话，不会是这次运行的
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elsewhere: Vec<String>,
    /// 最近一次在这个终端里按回车（人按的、kuaid 替人发的）的时刻，毫秒。没按过、不知道的没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entered: Option<u64>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LocateState {
    /// 认出来了
    Bound,
    /// 程序起来了，还认不出是哪个对话
    #[default]
    Pending,
    /// 分不清
    Ambiguous,
    /// 原来连着的没了
    Gone,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Located {
    #[serde(default)]
    pub state: LocateState,
    /// 程序自己的会话号
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    /// 记录在哪：这一家自己定的，kuaid 原样存、原样带回
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub records: Value,
    /// 有没有把握只有这个终端在用这份记录、没认反。没把握的只读
    #[serde(default)]
    pub sure: bool,
    /// 程序自己写着的版本（顺带报）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// 程序自己登记的状态（有的话）：`idle`、`busy`、`waiting`
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub status: String,
    /// 这次运行能换到「完全访问」，程序因此在「规划」里也不拦（Claude Code）：模式的说明里写明
    #[serde(default, skip_serializing_if = "is_false")]
    pub loose: bool,
}

// ---------- 对话引用 ----------

/// 没有活进程时指回一个对话。`records` 是插件自己定的（`locate` 回的、`sessions.list` 给的），别的插件看
/// 不懂；没有它时照会话号和 `origin` 找。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Ref {
    pub program: String,
    pub conversation: String,
    #[serde(default)]
    pub origin: Origin,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub records: Value,
}

/// 这个对话当初用的哪套配置。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub config_dir: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cwd: String,
}

/// `carry.apply`：起程序以前，把 Kuai 替会话准备的（MCP 服务、项目的说明）写成这家认的样子。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CarryAsk {
    /// `argv` 是要运行的命令，`env` 是这次真正生效的变量
    pub ctx: Ctx,
    #[serde(default)]
    pub how: CarryHow,
    /// 接着哪个对话；新开的没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    /// 这次启动的目录：文件写在这里，会话结束后由 kuaid 删
    pub dir: String,
    /// 在运行环境里；不在的没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner: Option<Inside>,
    #[serde(default)]
    pub mcp: Vec<CarryServer>,
    /// 会话开在一个项目的起始目录里
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<CarryProject>,
}

/// 会话所在的项目。别的目录由 kuaid 照清单的 `dirs` 带上，这里只管说明。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CarryProject {
    pub name: String,
    /// 会话的目录以外，要让程序能读写的目录
    pub dirs: Vec<String>,
    /// 给 AI 的说明，有好几行
    pub note: String,
    /// 说明已经写在这个文件里
    pub file: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CarryHow {
    /// 新开一个对话，或者只是打开程序
    #[default]
    Start,
    /// 接着以前的对话
    Resume,
    /// 答完就退出的
    Run,
}

/// 一个 MCP 服务。这里没有密钥：要密钥的已经写成经 `kuai mcp run` 的命令。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CarryServer {
    pub name: String,
    #[serde(rename = "type", default)]
    pub kind: CarryKind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub command: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CarryKind {
    #[default]
    Stdio,
    Http,
    /// 旧的 SSE 传输：清单的 `[agent.carry]` 写了 `sse = true` 的才会给
    Sse,
}

/// 命令怎么改、写哪些文件。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CarryPlan {
    /// 接在程序名后面的参数
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub insert: Vec<String>,
    /// `ctx.argv` 里要去掉的是第几个
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drop: Vec<usize>,
    /// 要写的文件：只能在 `dir` 里，或者在程序的配置目录里、名字以 `kuai-` 开头
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<CarryFile>,
    /// 起程序时设的变量
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// 这家按目录登记，不跟着这次启动：kuaid 接着用 `carry.sync` 告诉它
    #[serde(default, skip_serializing_if = "is_false")]
    pub shared: bool,
    /// 带不了的
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<Refused>,
    /// 项目的说明没带上：原因
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<Refused>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CarryFile {
    pub path: String,
    pub text: String,
}

/// `carry.sync`：各个目录现在该有的，整份给。没列的目录、没列的服务，是 Kuai 登记的就去掉，别的不动。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CarrySync {
    /// `env` 是哪一套配置；`cwd`、`argv` 空着
    pub ctx: Ctx,
    #[serde(default)]
    pub places: Vec<CarryPlace>,
    /// Kuai 登记过的全部名字：照它认哪些是自己的
    #[serde(default)]
    pub ours: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CarryPlace {
    pub cwd: String,
    #[serde(default)]
    pub mcp: Vec<CarryServer>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CarrySynced {
    /// 它的后台服务没在运行，什么也没登记：kuaid 过一会儿再说一遍
    #[serde(default, skip_serializing_if = "is_false")]
    pub away: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<Refused>,
}

/// 插件发的 `carry.lost`：它连着的服务重启过，登记的没了，请 kuaid 再说一遍。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CarryLost {
    pub program: String,
}

/// `service.sync`：后台服务由几个窗口共用的程序，各套配置的服务该怎么设。服务不一定由 Kuai 启动，写进它自己的配置，谁启动都
/// 照着来。整份给，说几次都一样。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ServiceSync {
    /// 用着的各套配置：`env` 是哪一套，`cwd`、`argv` 空着。有几套的各用各的端口
    #[serde(default)]
    pub places: Vec<Ctx>,
    /// 要带的代理变量，大小写照写；没设代理的空着。以前写的、不在 `places` 里的那几套的，去掉
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ServiceSynced {
    /// 写过、去掉了的那几套现在在运行的服务。不对的由 kuaid 重新启动：插件起的会跟着插件一起结束，环境也不是原来的
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<SharedService>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SharedService {
    pub pid: u32,
    /// 有会话在干活：kuaid 过一会儿再来
    #[serde(default, skip_serializing_if = "is_false")]
    pub busy: bool,
    /// 和配置里写的不一样，重新启动才生效。环境里的代理对不对由 kuaid 看，不用写
    #[serde(default, skip_serializing_if = "is_false")]
    pub stale: bool,
    /// 重新启动它的参数，交给它自己的程序
    pub restart: Vec<String>,
}

/// `carry.own` 的回答：它自己配了哪些 MCP 服务。`ctx.cwd` 是会话的目录，空着只要用户级的。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CarryOwned {
    #[serde(default)]
    pub mcp: Vec<OwnServer>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OwnServer {
    #[serde(flatten)]
    pub server: CarryServer,
    /// 写在哪个文件里
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    /// 停用着
    #[serde(default, skip_serializing_if = "is_false")]
    pub off: bool,
    /// 在仓库里的，不导入
    #[serde(default, skip_serializing_if = "is_false")]
    pub shared: bool,
}

/// `handoff.path`：把这家的一个对话换成别家读得懂的路径（接续时交给新那家）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HandoffAsk {
    #[serde(rename = "ref")]
    pub reference: Ref,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffPath {
    /// 记录文件的完整路径
    pub path: String,
    /// 一份文件里有好几个对话的：是其中哪一个
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
}

/// `config.resolve`：`ctx` 这样起的程序用的是哪一套配置。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ConfigAsk {
    pub ctx: Ctx,
}

/// `caps`：这家程序能选什么（模型、思考深度、权限模式、命令）。回的是上层的 [`fr_core::agent::Caps`]。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CapsQuery {
    pub ctx: Ctx,
    /// 提前问的，没有人在等：要靠常驻的服务才答得出、它又没在跑的，不起它，回错误
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
}

/// `quota`：查一次 `ctx` 这个登录的订阅额度。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct QuotaQuery {
    pub ctx: Ctx,
}

/// 查到的额度。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotaRead {
    /// 认同一个订阅用的（组织、账号）：几个登录是同一个订阅的合成一项。不发给客户端
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub identity: String,
    /// 订阅的名字（Max、Pro）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub plan: String,
    #[serde(default)]
    pub windows: Vec<fr_core::quota::Window>,
    #[serde(flatten)]
    pub more: fr_core::quota::More,
}

/// `quota.reset`：用掉 `ctx` 这个登录的一张重置卡，回 [`fr_core::quota::Reset`]。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct QuotaResetAsk {
    pub ctx: Ctx,
    /// 这一次的编号（UUID）：没等到回答、再问一次时照原样给，不会用掉两张
    pub id: String,
}

/// `records.image`：取记录里的一张图。`id` 是读记录时插件给那张图编的。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ImageAsk {
    /// 运行中的会话
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<At>,
    /// 或者一个没在跑的对话
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub reference: Option<Ref>,
    /// 同 [`RecordsAsk::sub`]
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sub: String,
    pub id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageData {
    /// `image/png` 这样
    pub mime: String,
    /// base64
    pub data: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ConfigResolved {
    #[serde(default)]
    pub origin: Origin,
    /// 记录在哪的线索（另放在别处的），怎么写插件自己定；放进 [`Ref::records`]
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub records: Value,
}

// ---------- 启动计划 ----------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LaunchAsk {
    pub ctx: Ctx,
    /// 选了的：`model`、`effort`、`mode`、`tier`
    #[serde(default)]
    pub options: BTreeMap<String, Value>,
    /// 新建时要指定的会话号（程序支持的话）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    /// 恢复时：恢复哪个对话
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub reference: Option<Ref>,
    /// 要在运行环境里起：连不上主机上的进程，用到的目录写进 [`Plan::mounts`]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner: Option<Inside>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    /// 不带第一句话的参数表：起来以后由 kuaid 贴
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub argv: Vec<String>,
    /// 第一句话当参数传的参数表，`{prompt}` 是它的位置
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub with_prompt: Option<WithPrompt>,
    #[serde(default)]
    pub env: EnvPlan,
    /// 这次用的会话号（定得下来的话）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    /// 从启动到能收字最多等多久
    #[serde(default)]
    pub ready_ms: u64,
    /// 给的选项里哪些这次用不上、为什么
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<Refused>,
    /// 在运行环境里起时要带进去的：配置目录、记录在哪。没有的先建好；没建的不带
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mounts: Vec<Mount>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WithPrompt {
    pub argv: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EnvPlan {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub set: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Refused {
    pub option: String,
    pub why: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why_en: String,
}

impl Refused {
    /// 照现在的语言。
    pub fn said(&self) -> &str {
        match fr_core::i18n::lang() {
            fr_core::i18n::Lang::Zh | fr_core::i18n::Lang::ZhHant => &self.why,
            _ if self.why_en.is_empty() => &self.why,
            _ => &self.why_en,
        }
    }

    pub fn new(option: &str, why: impl Into<String>, en: impl Into<String>) -> Refused {
        Refused {
            option: option.to_string(),
            why: why.into(),
            why_en: en.into(),
        }
    }
}

// ---------- 列出对话 ----------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionsAsk {
    /// 只要 `ctx.cwd` 这个目录的；它是空的要全部目录的
    pub ctx: Ctx,
    #[serde(default)]
    pub limit: usize,
    /// 上一页回的 `next`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Sessions {
    #[serde(default)]
    pub sessions: Vec<SessionEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionEntry {
    #[serde(rename = "ref")]
    pub reference: Ref,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub updated: u64,
    /// 最近一次说话时在哪个 Git 分支上；程序没记的是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub branch: String,
    /// 程序自己的定时任务起的，不是人开的
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scheduled: bool,
}

/// `sessions.search`：在存着的全部对话里找字，不限目录。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SearchAsk {
    /// 这家程序的几套配置：头一个是默认的，后面是各个预设的。几套可能存在同一处，认真实的路径
    pub ctxs: Vec<Ctx>,
    /// 照字面找，不分大小写；只看用户说的、程序回答的
    pub query: String,
    /// 找够这么多个对话就回
    #[serde(default)]
    pub limit: usize,
    /// 只要在这之前写的（毫秒数，不含）：上一次回的 `until`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<u64>,
    /// 搜了这么久（毫秒）就先回，写上 `until`
    #[serde(default)]
    pub ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Searched {
    /// 有命中的对话，新的在前
    #[serde(default)]
    pub sessions: Vec<Matched>,
    /// 搜到了哪：在这个时刻和之后写的都搜过了。不写是全搜完了
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<u64>,
}

/// `oneshot`：问一句、答一句。不留下会话，不加载 MCP、不带工具、不读说明和钩子。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OneshotAsk {
    /// `cwd` 是一个空目录
    pub ctx: Ctx,
    pub prompt: String,
    /// 空的用程序自己的默认
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    /// 思考深度（`caps` 里的一档）；空的用低的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub effort: String,
    /// 速度档（`caps` 里的）；空的用程序设置里的。没有 `option:tier` 的不会给
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tier: String,
    /// 这一次的编号，报动静（`oneshot.output`）时带上
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Oneshot {
    pub text: String,
}

/// 通知 `oneshot.output`（插件发给 kuaid）：答案新写出来的一段，接在后面；还在想、没写字的给空的。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OneshotSaid {
    pub key: String,
    #[serde(default)]
    pub text: String,
}

/// 一个有命中的对话。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Matched {
    #[serde(rename = "ref")]
    pub reference: Ref,
    #[serde(default)]
    pub title: String,
    /// 最近一次写是什么时候
    #[serde(default)]
    pub updated: u64,
    /// 命中的各条，照对话里的先后；最多要 [`fr_core::talk_search::HITS`] 条
    #[serde(default)]
    pub hits: Vec<fr_core::talk_search::Hit>,
    /// 没列的还有几条
    #[serde(default, skip_serializing_if = "is_zero")]
    pub more: usize,
}

// ---------- 记录 ----------

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReadMode {
    /// 第一次读：最近的一段
    #[default]
    Open,
    /// 往后追：这之后新增和改了的
    Tail,
    /// 往前翻：更早的一段
    Before,
}

/// `notify.send`：把一件事经这个渠道发出去。发不出去报错（kuaid 过一会儿再试）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NotifySend {
    /// 清单里渠道的编号
    pub channel: String,
    /// 这个去处填的值
    #[serde(default)]
    pub values: fr_core::form::Values,
    pub notice: fr_core::notice::Notice,
}

/// `trigger.watch`：开始盯一样东西；该运行时发通知 `trigger.fired`（[`TriggerFired`]）。同一个 `key`
/// 再来一次是换参数。插件重起以后 kuaid 会把在用的重发一遍。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TriggerWatch {
    /// kuaid 起的，这个插件里唯一
    pub key: String,
    /// 清单里触发器的编号
    pub trigger: String,
    #[serde(default)]
    pub params: fr_core::form::Values,
}

/// `trigger.unwatch`：不盯了。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TriggerUnwatch {
    pub key: String,
}

/// 通知 `trigger.fired`（插件发给 kuaid）：这一个该运行了。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TriggerFired {
    pub key: String,
    /// 一句原因，写进运行记录（「src/main.rs 有改动」）
    #[serde(default)]
    pub summary: String,
    /// 最近一次改动是什么时候（1970 年以来的毫秒）：落在这个任务上一次运行期间的，算它自己改的，不再
    /// 运行。不知道的不写
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
}

/// 通知 `trigger.state`（插件发给 kuaid）：盯着的这一个出了问题（远程连不上、目录没了），任务里写着
/// 原因，插件自己接着试；`error` 空着是又好了。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TriggerState {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<crate::rpc::RpcError>,
}

/// `job.plan`：定时任务到点了，运行什么。回 [`JobPlan`]。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct JobAsk {
    /// 清单里的编号
    pub job: String,
    #[serde(default)]
    pub values: fr_core::form::Values,
    /// 在哪个目录里运行：仓库、新建的工作树、任务目录
    pub cwd: String,
    pub task: TaskName,
    #[serde(default)]
    pub by: By,
}

/// 哪个定时任务。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskName {
    pub id: String,
    pub name: String,
}

/// 在主机上的一个终端里直接运行，不经 shell。退出码 0 算成功，最后一行输出是这次运行的结果。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct JobPlan {
    /// 程序和参数。程序没写目录的照用户登录 shell 的 PATH 找
    pub argv: Vec<String>,
    /// 另加的环境变量
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// 换个目录；空的不换
    #[serde(default)]
    pub cwd: String,
}

/// `runner.wrap`：把程序 `argv` 包进运行环境。回 [`RunnerPlan`]；包不成的（镜像没有、没开）报错，写明为什么。里外
/// 同一个用户、路径一样。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RunnerAsk {
    /// 这一次的编号，收拾时（`runner.done`）带上：小写字母、数字、`-`，能当容器的名字
    pub key: String,
    /// 清单里的编号
    pub runner: String,
    #[serde(default)]
    pub values: fr_core::form::Values,
    /// 里面运行的程序和参数。没写目录的照里面的 PATH 找
    pub argv: Vec<String>,
    /// 要带进去的环境变量：配置目录、代理、命令前面写的。起包好的命令时已经设好，只要让它们进得去
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    pub cwd: String,
    #[serde(default)]
    pub mounts: Vec<Mount>,
    /// 接着终端：要能交互
    #[serde(default)]
    pub tty: bool,
    #[serde(default)]
    pub by: By,
}

/// 要带进运行环境的一处：里面也在 `path`。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mount {
    /// 目录或文件，一定在
    pub path: String,
    #[serde(default)]
    pub mode: MountMode,
    /// 是什么：`repo` 仓库，`git` 工作树的主仓库的 Git 目录，`config` 程序的配置，`drop` 发给它的附件，
    /// `handoff` 转交的记录
    #[serde(default)]
    pub kind: String,
}

impl Mount {
    /// 能改的。
    pub fn rw(kind: &str, path: impl Into<String>) -> Mount {
        Mount {
            path: path.into(),
            mode: MountMode::Rw,
            kind: kind.into(),
        }
    }

    /// 只读的。
    pub fn ro(kind: &str, path: impl Into<String>) -> Mount {
        Mount {
            mode: MountMode::Ro,
            ..Mount::rw(kind, path)
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MountMode {
    Rw,
    #[default]
    Ro,
}

/// 包好的：替着原来的在终端里运行。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RunnerPlan {
    /// 程序和参数。程序没写目录的照用户登录 shell 的 PATH 找
    pub argv: Vec<String>,
    /// 另加的环境变量，只给包好的这条命令
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// 给人看的一句：`node:22-bookworm`
    #[serde(default)]
    pub label: String,
}

/// `runner.done`：程序退出了，或者没有起来，收拾掉 `runner.wrap` 留下的。做完再回；报错、没回的过一会儿再叫，
/// kuaid 重启后也补叫，同一个 `key` 可能叫几次。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RunnerDone {
    pub key: String,
    /// 清单里的编号
    #[serde(default)]
    pub runner: String,
}

/// 在运行环境里（`session.open`、`launch` 带着）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Inside {
    pub key: String,
    pub cwd: String,
}

/// `step.run`：做定时任务运行前后的一步。回 [`StepDone`]；做不成的报错，这一步就算失败。常驻进程中途退出的，
/// 重启后再叫一次，要写得能重来。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StepAsk {
    /// 这一次的编号，报输出（`step.output`）时带上
    pub key: String,
    /// 清单里的编号
    pub step: String,
    #[serde(default)]
    pub values: fr_core::form::Values,
    pub when: fr_core::steps::When,
    pub run: StepAt,
    #[serde(default)]
    pub by: By,
}

/// 是哪次运行里的一步，和主体运行得怎么样。没有的是空的。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StepAt {
    /// 这次运行的编号
    pub id: String,
    pub task: TaskName,
    /// 任务的仓库
    #[serde(default)]
    pub repo: String,
    /// 在哪个目录里运行：工作树、仓库、任务目录
    pub cwd: String,
    /// 新建的工作树、它的分支、从哪个提交开出来的
    #[serde(default)]
    pub worktree: String,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub base: String,
    /// 运行它的会话；运行前的还没有
    #[serde(default)]
    pub session: String,
    /// 哪家 AI 程序、它的哪个对话；命令类的没有
    #[serde(default)]
    pub program: String,
    #[serde(default)]
    pub conversation: String,
    /// 命令类的退出码
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<i32>,
    /// AI 最后一条回复的全文；命令类的是最后一行输出
    #[serde(default)]
    pub reply: String,
    /// 怎么运行起来的：`scheduled`、`catchup`、`manual`、`event`
    #[serde(default)]
    pub trigger: String,
    /// 触发器说的原因
    #[serde(default)]
    pub cause: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StepDone {
    /// 一句结果
    #[serde(default)]
    pub message: String,
    /// 有网页可看的（合并请求）
    #[serde(default)]
    pub url: String,
    /// 后面的步骤和运行的程序带上的环境变量，只有运行前的看
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// 改动已经交出去了：没有别的改动就删掉工作树
    #[serde(default)]
    pub clean: bool,
    /// 不用做。运行前的这么说，这次就不运行，记成已跳过；运行后的只是这一步记成已跳过。原因写在 `message`
    #[serde(default)]
    pub skip: bool,
}

/// 通知 `step.output`（插件发给 kuaid）：正在做的这一步的输出，接在后面。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StepSaid {
    pub key: String,
    pub text: String,
}

/// 请求是谁发起的。kuaid 发的时候填（发请求的地方写默认值就行）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct By {
    /// 写给人看的字用哪种语言：`zh-CN`、`en`
    pub lang: String,
    /// 哪一端；没人在场的（定时任务、后台刷新）没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<Client>,
    /// 中途要问人、报进度时带回来（[`HostAsk::ask`]），这个请求做完就作废。没人在场的没有；照有没有动静
    /// 算时限的（`files.get`）一直有，问人就回取消
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ask: String,
}

/// 通知 `cancel`（kuaid 发给插件）：不等这个请求了（超时、用户取消、发起的那一端断开），停手。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Cancel {
    /// 请求的编号
    pub id: u64,
}

/// `field.options`：清单里写了 `source = true` 的字段现在有哪些选项。回
/// [`fr_core::plugins::Options`]。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FieldAsk {
    /// 哪一样东西的字段：`种类/编号`；插件自己的设置是 `setting`
    #[serde(rename = "for")]
    pub of: String,
    pub field: String,
    /// 别的字段现在填着的
    #[serde(default)]
    pub values: fr_core::form::Values,
    /// 已经打的字，照它筛；空的是全部
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub by: By,
}

/// 请求 `host.ask`（插件问 kuaid）：做到一半要人填几样、确认一下。人取消了、没人在场回 `-32007`。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostAsk {
    /// 正在做的那个请求的 [`By::ask`]
    pub ask: String,
    pub title: String,
    /// 纯文字，可以有几行
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<fr_core::form::Field>,
    /// 先填上的，人接着改；密码类的不收
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub values: fr_core::form::Values,
    /// 上次填的哪几格不对（字段的编号 → 原因）：写在那一格下面
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub errors: BTreeMap<String, String>,
    /// 按钮上的字；空的是「确定」
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub confirm: String,
}

/// `host.ask` 的回答。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostAnswer {
    pub values: fr_core::form::Values,
}

/// 通知 `host.progress`（插件发给 kuaid）：正在做的那个请求做到哪了。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostProgress {
    /// 同 [`HostAsk::ask`]
    pub ask: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// 做完了多少、一共多少；不知道一共多少的 `total` 是 0
    #[serde(default)]
    pub done: u64,
    #[serde(default)]
    pub total: u64,
}

/// 请求 `host.keep.get`、`host.keep.set`、`host.keep.delete`（插件问 kuaid）：插件自己存的密钥。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostKeep {
    /// 插件自己起：字母、数字和 `-`、`_`、`.`
    pub id: String,
    /// 存的内容（`host.keep.set`）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value: String,
}

/// `host.keep.get` 的回答；没存过是 null。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostKept {
    pub value: Option<String>,
}

/// 请求 `host.share.set`、`host.share.delete`（插件问 kuaid）：改、删一条各台主机共用的数据。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostShare {
    /// 插件自己起：字母、数字和 `-`、`_`、`.`
    pub id: String,
    /// 要换的几格，写 null 的去掉，没写的不动（`host.share.set`）
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub value: serde_json::Map<String, Value>,
}

/// `host.share.list` 的回答：编号 → 内容。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostShared {
    pub items: BTreeMap<String, serde_json::Map<String, Value>>,
}

/// 通知 `share.changed`：别的主机上改的换上了。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ShareChanged {
    pub ids: Vec<String>,
}

/// `command.run`：用户点了菜单里的这条命令。回 [`fr_core::plugins::Outcome`]。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CommandRun {
    /// 清单里命令的编号
    pub command: String,
    pub target: fr_core::plugins::Target,
    #[serde(default)]
    pub by: By,
}

/// `link.open`：用户点了一处没写 `url` 的链接。回 [`fr_core::plugins::Outcome`]。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LinkOpen {
    /// 清单里链接的编号
    pub link: String,
    /// 认出来的那段字
    pub text: String,
    /// 各个括号里的字，从第 1 个起；没用上的括号是空的
    #[serde(default)]
    pub groups: Vec<String>,
    /// 在哪个会话里点的（编号）；提交说明里的没有
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub session: String,
    /// 会话的目录、仓库的目录；不知道的没有
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cwd: String,
    #[serde(default)]
    pub by: By,
}

/// `mention.list`：输入框里打了 `@` 和 `query`，有哪些能接上。回 [`MentionsListed`]。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MentionList {
    /// 清单里的编号
    pub mention: String,
    /// `@` 后面的字，不会是空的
    pub query: String,
    /// 会话的目录；新建会话时是选的那个目录
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cwd: String,
    /// 会话的编号；还没开起来的没有
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub session: String,
    /// 最多要几条
    pub limit: usize,
    #[serde(default)]
    pub by: By,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MentionsListed {
    pub items: Vec<MentionEntry>,
}

/// 一条候选。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MentionEntry {
    /// 选了它，换掉 `@` 和后面的字的
    pub text: String,
    /// 列表里写的；不写是 `text` 的头一行
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// 右边的小字
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

/// `catalog.search`：目录里有哪些。回 [`CatalogFound`]。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CatalogSearch {
    /// 清单里的编号
    pub catalog: String,
    /// 要哪一样：`skill`、`mcp`
    pub kind: fr_core::source::What,
    /// 空着是从头列
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub query: String,
    /// 接着上一页：上一页给的 `next`
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub next: String,
    /// 最多要几个
    pub limit: usize,
    #[serde(default)]
    pub by: By,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CatalogFound {
    pub items: Vec<CatalogEntry>,
    /// 还有：接着要时带回来
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub next: String,
}

/// 目录里的一个。技能写 `git`、`path`，MCP 服务写 `server`。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CatalogEntry {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub about: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub version: String,
    /// 项目的网页
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub site: String,
    /// 技能所在的仓库，和在它的哪个目录（空着照名称找）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub git: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    /// 一个服务，写法同 `.mcp.json` 里的一条；版本写死
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub server: Value,
    /// 添加时要用户填的变量，在 `server` 里写成 `${名称}`
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vars: Vec<CatalogVar>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogVar {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub about: String,
    /// 填好的默认值；密钥的不给
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub secret: bool,
}

/// `context.open`：一个 AI 会话要开始了，给它加哪一段。回 [`ContextText`]。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ContextOpen {
    /// 清单里的编号
    pub context: String,
    /// 会话的目录
    pub cwd: String,
    /// 项目的名称，和主仓库在哪；不在仓库里的没有
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dir: String,
    /// 哪家程序（程序表里的编号）
    pub program: String,
    /// 怎么开的：`start`、`clear`、`compact`
    pub how: String,
    /// 最多多少 token，超过的不带
    pub limit: usize,
    #[serde(default)]
    pub by: By,
}

/// 空的不加。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextText {
    #[serde(default)]
    pub text: String,
}

/// 请求 `host.mcp.list`（插件问 kuaid）的回答：清单里的 MCP 服务，没有密钥。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostServers {
    pub servers: Vec<HostOwned>,
}

/// 请求 `host.skill.list`（插件问 kuaid）的回答：装着的技能。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostSkills {
    pub skills: Vec<HostOwned>,
}

/// 一个服务、技能：只读，要加就写进清单（`[[mcp]]`、`[[skill]]`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostOwned {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub about: String,
    /// 由哪个插件提供；用户自己加的没有
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub plugin: String,
    /// 不给哪几家程序用
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub off: Vec<String>,
}

/// `secret.list`：来源里有哪些，给他挑一条。不给密码本身。回 [`fr_core::plugins::Secrets`]。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SecretList {
    /// 清单里的编号
    pub secret: String,
    /// 他打的字；空的列全部，照样带着（文档里的样例直接拿它筛）
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub by: By,
}

/// `secret.get`：取一条的密码。回 [`SecretGot`]。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SecretGet {
    /// 清单里的编号
    pub secret: String,
    /// 哪一条：`secret.list` 给的 `name`，也可能是他手填的
    pub name: String,
    #[serde(default)]
    pub by: By,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SecretGot {
    #[serde(deserialize_with = "unquoted")]
    pub value: String,
}

/// 密码写成别的了：报错里不带上它。
fn unquoted<'de, D: Deserializer<'de>>(from: D) -> Result<String, D::Error> {
    match Value::deserialize(from)? {
        Value::String(text) => Ok(text),
        _ => Err(serde::de::Error::custom("expected a string")),
    }
}

/// `forge.requests`：一个仓库的合并请求，新的在前。回 [`RequestsListed`]。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ForgeRequests {
    /// 清单里的编号
    pub forge: String,
    /// 这个主机名填的：令牌、接口的地址
    pub values: fr_core::form::Values,
    pub repo: ForgeRepo,
    /// 只要从这个分支来的；没有是全部
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub branch: String,
    /// 只要这一种；没有是全部
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<fr_core::forge::State>,
    /// 一页几个
    pub limit: usize,
    /// 上次回的 `next`；没有是第一页
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub page: String,
    #[serde(default)]
    pub by: By,
}

/// 托管平台上的一个仓库。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ForgeRepo {
    /// 首页，末尾没有 `/`
    pub web: String,
    /// 所有者和仓库名：`组/仓库`，组可以有几层
    pub path: String,
    /// 远程的地址；写在里面的账号密码已经去掉
    pub url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RequestsListed {
    pub requests: Vec<fr_core::forge::Request>,
    /// 下一页从哪开始，原样带回来；没有了不写
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub next: String,
}

/// `forge.checks`：几个提交的检查。回 [`ChecksListed`]。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ForgeChecks {
    pub forge: String,
    pub values: fr_core::form::Values,
    pub repo: ForgeRepo,
    /// 完整的提交号，最多 [`fr_core::forge::COMMITS`] 个
    pub commits: Vec<String>,
    #[serde(default)]
    pub by: By,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ChecksListed {
    /// 提交 → 它的检查；没写的当没有检查
    pub checks: BTreeMap<String, fr_core::forge::Checks>,
}

/// `forge.test`：照填的登录得了吗。回 [`Tested`]：登录的是谁。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ForgeTest {
    pub forge: String,
    pub values: fr_core::form::Values,
    /// 主机名，带端口
    pub host: String,
    /// 它的首页：`https://git.example.com`
    pub web: String,
    #[serde(default)]
    pub by: By,
}

/// `forge.create`：创建一个合并请求。来源分支已经推送。回 [`fr_core::forge::Request`]；已经有打开着的回
/// `-32014`。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ForgeCreate {
    pub forge: String,
    pub values: fr_core::form::Values,
    pub repo: ForgeRepo,
    pub source: String,
    pub target: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub draft: bool,
    #[serde(default)]
    pub by: By,
}

/// `export.render`：把一段对话写成这种格式的一个文件。回 [`fr_core::export::Exported`]（`name` 空着
/// 由 kuaid 起）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ExportRender {
    /// 清单里格式的编号
    pub format: String,
    pub meta: fr_core::export::Meta,
    pub items: Vec<fr_core::agent::Item>,
    #[serde(default)]
    pub by: By,
}

/// 请求 `host.notice`（插件问 kuaid）：报一件事。发给勾了这一类的通知渠道、订了它的插件。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostNotice {
    /// 清单里 `[[notice]]` 的编号
    pub kind: String,
    /// 一句话：什么事
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// 两行的英文：去处选了英文的发这两行，没写的照上面的发
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title_en: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text_en: String,
}

/// `host.notice` 的回答。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostNoticed {
    /// 有人收：有通知渠道勾了这一类，或者有插件订了它
    pub heard: bool,
}

/// 请求 `host.sessions`（插件问 kuaid）的回答：这台主机上现在的会话。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostSessions {
    pub sessions: Vec<HostSession>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostSession {
    /// 终端的编号（`t12`）
    pub id: String,
    pub name: String,
    pub cwd: String,
    /// 里面连着对话的 AI 程序；没有是空的
    #[serde(default)]
    pub program: String,
    /// 对话的状态；没连着对话是 None
    #[serde(default)]
    pub status: Option<fr_core::agent::Status>,
}

/// 请求 `host.memory.projects`（插件问 kuaid）的回答：开着记忆的项目。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostProjects {
    pub projects: Vec<HostProject>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostProject {
    pub name: String,
    pub dir: String,
    /// 有几条
    pub count: usize,
}

/// 请求 `host.memory.search|read|save|archive`（插件问 kuaid）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HostMemory {
    /// 项目里的一个目录
    pub dir: String,
    /// `search`：空的是全部没归档的
    pub query: String,
    pub name: String,
    /// `save` 的几格
    pub about: String,
    pub kind: String,
    pub text: String,
    pub quote: String,
    /// 改、归档一条时写读到的那个
    pub rev: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostNotes {
    /// 不带正文
    pub notes: Vec<HostNote>,
}

/// 项目记忆里的一条。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HostNote {
    pub name: String,
    pub about: String,
    /// `feedback`、`user`、`project`、`reference`
    pub kind: String,
    /// 谁写的：程序的编号、`you`（用户）、`tidy`（整理），插件写的是插件名
    pub by: String,
    /// Unix 秒
    pub at: u64,
    pub quote: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub archived: bool,
    pub rev: String,
}

/// 通知 `host.log`（插件发给 kuaid）：写一行日志。写到标准错误输出也一样。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostLog {
    pub text: String,
}

/// 通知 `records.dirty`（插件发给 kuaid）：这个会话的记录变了。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RecordsDirty {
    pub at: At,
}

/// `events.push`：订阅的几类里发生了的事，照先后。回了才算收到，没回的下次再发。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EventsPush {
    pub events: Vec<fr_core::notice::Notice>,
}

// ---------- 主机 ----------

/// `hosts.list`：现在有哪些主机。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostsAsk {
    /// 清单里 `[[hosts]]` 的编号
    pub hosts: String,
    /// 它的设置里填的（清单的 `[[hosts.field]]`）
    #[serde(default)]
    pub values: fr_core::form::Values,
    #[serde(default)]
    pub by: By,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostsListed {
    pub hosts: Vec<ListedHost>,
}

/// 列出来的一台。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ListedHost {
    /// 每次列都一样，认得出还是这一台。字母、数字和 `-`、`_`、`.`
    pub id: String,
    /// 没写用地址
    #[serde(default)]
    pub name: String,
    /// 主机名或 IP
    #[serde(default)]
    pub address: String,
    /// 不知道的空着：用来源设置里的默认用户名
    #[serde(default)]
    pub user: String,
    /// 不写是 22
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub state: HostUp,
    /// 不经 ssh 连的：用自己的哪一种接入方式。带它的进主机菜单，地址可以不写
    #[serde(default)]
    pub reach: Option<ListedWay>,
    /// 不用 ssh 的：用自己的哪一种连接方式。照样在远程页，地址可以不写
    #[serde(default)]
    pub connect: Option<ListedWay>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ListedWay {
    /// 清单里 `[[reach]]`、`[[connect]]` 的编号
    pub id: String,
    #[serde(default)]
    pub values: fr_core::form::Values,
}

/// `reach.command`：怎么进去。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ReachAsk {
    /// 清单里 `[[reach]]` 的编号
    pub reach: String,
    /// 添加主机时填的（清单的 `[[reach.field]]`）
    #[serde(default)]
    pub values: fr_core::form::Values,
    /// 没开着的可不可以开起来。只是看一眼它的情况时是 `false`：没开着就报错
    #[serde(default)]
    pub wake: bool,
    #[serde(default)]
    pub by: By,
}

/// 在主机上运行 `prefix`＋`shell`＋一行脚本，标准输入输出当管子用。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ReachCommand {
    /// 程序和参数，后面接着的在里面运行
    pub prefix: Vec<String>,
    /// 里面用什么运行脚本，脚本是它的最后一个参数。不写是 `["sh", "-c"]`
    #[serde(default)]
    pub shell: Vec<String>,
    /// 运行 `prefix` 时另加的环境变量
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// 里面是什么系统，不写就两种都试
    #[serde(default)]
    pub os: Option<ReachOs>,
    /// 里面有会话时，没人用也不断开：断了它会自己关掉的（WSL）
    #[serde(default)]
    pub keep: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReachOs {
    Linux,
    Windows,
}

/// 开没开机。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HostUp {
    #[default]
    On,
    Off,
}

// ---------- 连接方式 ----------

/// `connect.test`：连得上连不上。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ConnectTest {
    /// 清单里 `[[connect]]` 的编号
    pub connect: String,
    /// 主机上填的（清单的 `[[connect.field]]`），连同密码
    #[serde(default)]
    pub values: fr_core::form::Values,
    /// 列表里写的地址：说给人看的、记东西的都用它。经跳板机时 `values` 里的是转发用的本机地址
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub by: By,
}

/// 连得上：说一句连到的是什么。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Tested {
    #[serde(default)]
    pub message: String,
}

/// `connect.open`：打开一条连接。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ConnectOpen {
    /// kuaid 起的，后面几个请求照它说是哪一条
    pub key: String,
    pub connect: String,
    #[serde(default)]
    pub values: fr_core::form::Values,
    /// 同 [`ConnectTest::address`]
    #[serde(default)]
    pub address: String,
    /// 要哪一种视图：`terminal`、`files`、`web`
    pub view: fr_core::connect::View,
    /// 插件重起过，把开着的照原来的 `key` 再打开一次（只有 `web` 的会）
    #[serde(default, skip_serializing_if = "is_false")]
    pub again: bool,
    #[serde(default)]
    pub by: By,
}

/// 照要的视图写一样。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ConnectOpened {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<TerminalPlan>,
    /// 后面的 `files.*` 用这次的 `key`，不发 `files.open`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<FilesOpened>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web: Option<WebPage>,
}

/// kuaid 在伪终端里运行它，它的输入输出就是这个终端。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TerminalPlan {
    /// 程序和参数。保密的不要写在这里，用 `env`
    pub argv: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// 不写是用户的主目录
    #[serde(default)]
    pub cwd: String,
}

/// 通知 `connect.state`（插件发给 kuaid）：打开着的断了、又连上了。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ConnectState {
    pub key: String,
    pub state: Up,
    /// 断开的原因
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
}

/// `connect.close`（通知）：不用了。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ConnectClose {
    pub key: String,
}

// ---------- 页面、面板 ----------

/// `view.open`：打开一个页面或面板。两端同时开着就是两个 `key`，各开各的。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ViewOpen {
    pub key: String,
    /// 清单里 `[[page]]` 的编号；打开的是面板时没有
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub page: String,
    /// 清单里 `[[panel]]` 的编号
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub panel: String,
    /// 面板对着的会话
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<fr_core::plugins::Target>,
    /// 左栏原来选着哪一项：断线重连、插件重新启动以后接着看它。没有的就是头一次打开
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub item: String,
    /// 开着的时候插件重新启动过，照原来的 `key` 再开一次
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub again: bool,
    #[serde(default)]
    pub by: By,
}

/// `view.open` 的回答：几块、一个网页、一个终端，给一样。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ViewContent {
    #[serde(flatten)]
    pub parts: fr_core::view::Changed,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<TerminalPlan>,
}

/// `view.select`：点了左栏一项。回的是变了的几样，多半是 `blocks`。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ViewSelect {
    pub key: String,
    pub item: String,
}

/// `view.action`：点了按钮、提交了表单。回 [`fr_core::plugins::Outcome`]。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ViewAction {
    pub key: String,
    /// 按钮的编号；表单是那一块的编号
    pub action: String,
    /// 表格里的按钮：那一行的编号；别的：左栏选着的那一项
    #[serde(default)]
    pub item: String,
    /// 表单里填的，默认值填好了。密码类没改的不带
    #[serde(default)]
    pub values: fr_core::form::Values,
    #[serde(default)]
    pub by: By,
}

/// `view.close`（通知）：关了，这个 `key` 不再用。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ViewClose {
    pub key: String,
}

/// `view.changed`（插件发的通知）：给了哪样换哪样，各样整份换。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ViewChanged {
    pub key: String,
    #[serde(flatten)]
    pub parts: fr_core::view::Changed,
}

// ---------- 文件系统 ----------

/// `files.open`：打开一个压缩包。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FilesOpen {
    /// kuaid 起的，后面几个请求照它说是哪一个
    pub key: String,
    /// 清单里 `[[files]]` 的编号
    pub files: String,
    /// 压缩包在主机上的完整路径
    pub source: String,
    #[serde(default)]
    pub by: By,
    /// 插件重起过，把开着的再打开一次
    #[serde(default, skip_serializing_if = "is_false")]
    pub again: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FilesOpened {
    /// 从哪个目录看起；空的是 `/`
    #[serde(default)]
    pub root: String,
    /// 能做哪几样；空的是只读
    #[serde(default)]
    pub can: Vec<Can>,
}

/// `files.list`、`files.stat`、`files.mkdir`：哪一处。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FilesAt {
    pub key: String,
    /// `/` 开头
    pub path: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FilesListed {
    #[serde(default)]
    pub entries: Vec<FileEntry>,
}

/// 目录里的一项，也是 `files.stat` 的回答。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FileEntry {
    pub name: String,
    /// 是目录（链接看它指向的）
    #[serde(default)]
    pub dir: bool,
    /// 是符号链接
    #[serde(default)]
    pub link: bool,
    #[serde(default)]
    pub size: u64,
    /// 修改时间
    #[serde(default)]
    pub mtime: u64,
    /// 权限位；不知道是 0
    #[serde(default)]
    pub mode: u32,
}

/// `files.get`：把一个文件边取边写进主机上的 `to`（kuaid 建好的空文件）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FilesGet {
    pub key: String,
    pub path: String,
    pub to: String,
    /// 最多写这么多字节，到了就停，不算出错
    pub limit: u64,
    /// 还没开始写就要很久的（先解一大段）报做到哪了，不算没动静
    #[serde(default)]
    pub by: By,
}

/// `files.put`：把主机上的 `from` 写到 `path`。没写完、出错的不能动原来的文件。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FilesPut {
    pub key: String,
    pub path: String,
    pub from: String,
    /// 已经有了的换掉；不写的有了就回 [`EXISTS`](crate::rpc::RpcError::EXISTS)
    #[serde(default, skip_serializing_if = "is_false")]
    pub replace: bool,
    /// 写好以后设成这个修改时间；0 是不设
    #[serde(default)]
    pub mtime: u64,
    /// 设成这样的权限；0 是不设
    #[serde(default)]
    pub mode: u32,
    /// 报写了多少字节（`host.progress` 的 `done`）
    #[serde(default)]
    pub by: By,
}

/// `files.rename`：改名、移动。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FilesRename {
    pub key: String,
    pub path: String,
    /// 新的完整路径
    pub to: String,
    /// 同 [`FilesPut::replace`]
    #[serde(default, skip_serializing_if = "is_false")]
    pub replace: bool,
}

/// `files.chmod`。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FilesChmod {
    pub key: String,
    pub path: String,
    pub mode: u32,
}

/// `files.remove`：目录连里面的一起。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FilesRemove {
    pub key: String,
    pub path: String,
    /// 做得久的报进度
    #[serde(default)]
    pub by: By,
}

/// 通知 `files.close`：不看了。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FilesClose {
    pub key: String,
}

/// `preview.open`：把一个文件转成能画的（[`fr_core::preview::Preview`]）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PreviewAsk {
    /// 主机上的完整路径
    pub path: String,
    /// 内容最多给这么多字节，超了的截掉并标 `cut`
    #[serde(default)]
    pub limit: usize,
    /// 给人看还是给 AI 程序读
    #[serde(default)]
    pub purpose: fr_core::preview::Purpose,
    /// 客户端另外画得了什么；给 AI 程序读的总是空的
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accept: Vec<fr_core::preview::Accept>,
    /// 网页里的图片另外最多给这么多字节（写成 `data:` 以后）；画不了网页的是 0
    #[serde(default, skip_serializing_if = "is_zero")]
    pub images: usize,
    #[serde(default)]
    pub by: By,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RecordsAsk {
    /// 运行中的会话
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<At>,
    /// 或者一个没在跑的对话
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub reference: Option<Ref>,
    /// 读它派出去的哪个子会话（[`RecSub::id`]、[`fr_core::agent::Sub::id`]）；空着是它自己
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sub: String,
    #[serde(default)]
    pub mode: ReadMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#gen: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    #[serde(default)]
    pub limit: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecordsState {
    #[default]
    Ok,
    /// 暂时读不了（库被锁着、读到半行）
    Busy,
    /// 游标用不了了
    Cursor,
    /// 这份记录没了
    Gone,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Records {
    #[serde(default)]
    pub state: RecordsState,
    /// 这份记录的代次：被重写、回退到别的分支时换
    #[serde(default)]
    pub r#gen: String,
    /// 当前这一支上的条目，按先后
    #[serde(default)]
    pub items: Vec<RecItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub info: Option<RecInfo>,
    #[serde(default)]
    pub tail: String,
    #[serde(default)]
    pub head: String,
    #[serde(default)]
    pub more_before: bool,
    /// 最后那一轮还没写完整
    #[serde(default)]
    pub open_turn: bool,
    /// 插件盯着这份记录，变了会发 `records.dirty`：kuaid 不用勤着来问
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub watched: bool,
}

/// 记录里的一条：上层的 [`Item`] 加修订号；一轮结束的那条另带怎么停的。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RecItem {
    /// 这一条自己第几次改，只增
    pub rev: u64,
    pub item: Item,
    /// 一轮结束的那条：怎么停的
    pub stop: Option<Stop>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stop {
    #[default]
    Done,
    Interrupted,
    /// 额度用完
    Limit,
    /// 没登录
    Auth,
    Error,
}

impl Stop {
    pub fn outcome(self) -> TurnEnd {
        match self {
            Stop::Done => TurnEnd::Done,
            Stop::Interrupted => TurnEnd::Stopped,
            Stop::Limit | Stop::Auth | Stop::Error => TurnEnd::Failed,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Stop::Done => "done",
            Stop::Interrupted => "interrupted",
            Stop::Limit => "limit",
            Stop::Auth => "auth",
            Stop::Error => "error",
        }
    }
}

impl RecItem {
    pub fn new(item: Item) -> RecItem {
        RecItem {
            rev: 1,
            item,
            stop: None,
        }
    }

    /// 一轮结束的那一条。
    pub fn turn(turn: u32, at: u64, ms: u64, stop: Stop) -> RecItem {
        RecItem {
            rev: 1,
            item: Item {
                id: format!("t{turn}"),
                turn,
                at,
                end: Some(at),
                status: Default::default(),
                body: Body::Turn {
                    ms,
                    outcome: stop.outcome(),
                },
            },
            stop: Some(stop),
        }
    }
}

impl Serialize for RecItem {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut value = serde_json::to_value(&self.item).map_err(serde::ser::Error::custom)?;
        if let Some(map) = value.as_object_mut() {
            map.insert("rev".into(), self.rev.into());
            if let Some(stop) = self.stop {
                map.insert("stop".into(), stop.id().into());
            }
        }
        value.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for RecItem {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<RecItem, D::Error> {
        let mut value = Value::deserialize(deserializer)?;
        let map =
            (value.as_object_mut()).ok_or_else(|| serde::de::Error::custom("条目不是一个对象"))?;
        let rev = map.remove("rev").and_then(|v| v.as_u64()).unwrap_or(1);
        let mut stop = None;
        if map.get("kind").and_then(Value::as_str) == Some("turn") {
            // 没写的是做完了；不认得的说法不记，也照做完了算
            stop = match map.remove("stop") {
                Some(how) => cells::read(&how).ok(),
                None => Some(Stop::Done),
            };
            // 别的语言写的插件不用带上层的这两个字段
            map.entry("ms").or_insert(0.into());
            if !map.contains_key("outcome") {
                let outcome = serde_json::to_value(stop.unwrap_or_default().outcome());
                map.insert("outcome".into(), outcome.unwrap_or_default());
            }
        }
        let item: Item = cells::read(&value).map_err(serde::de::Error::custom)?;
        Ok(RecItem { rev, item, stop })
    }
}

/// 会话信息。`open` 时给全，之后有变化才带；带着是哪一轮之后的值，旧的不盖新的。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RecInfo {
    /// 这些值是第几轮之后的
    #[serde(default)]
    pub turn: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// 统一的五个模式之一
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<ContextUse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// 排着队、还没交给模型的话，先排的在前。记录里看得出来的才写，没有在排的写空的；不写是看不出来
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued: Option<Vec<RecQueued>>,
    /// 派出去、还在跑的子会话，先派的在前。看得出来的才写，没有在跑的写空的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subs: Option<Vec<RecSub>>,
    /// 放到后台、还没跑完的命令，先起的在前。看得出来的才写，没有在跑的写空的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<Vec<RecBackground>>,
    /// 程序问了、没停下来等，还没答的几题，先问的在前。看得出来的才写，没有的写空的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub later: Option<Vec<RecLater>>,
}

/// 程序问了、没停下来等的一题（[`fr_core::agent::Ask::later`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecLater {
    #[serde(flatten)]
    pub question: fr_core::agent::Question,
    /// 什么时候问的（Unix 毫秒）
    pub at: u64,
}

/// 派出去、还在跑的一个子会话。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecSub {
    #[serde(flatten)]
    pub talk: fr_core::agent::SubTalk,
    /// 它最近一次动是什么时候（Unix 毫秒）。程序启动以后没动过的不算：上次没做完就退出了
    pub last: u64,
}

/// 放到后台、还没跑完的一条命令。跑完了程序自己接着干：这期间不算闲着。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecBackground {
    pub id: String,
    /// 什么时候起的（Unix 毫秒）。程序启动以前起的不算：上次没跑完就退出了
    pub at: u64,
}

/// 排着队的一句话。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecQueued {
    pub id: String,
    /// 什么时候排上的（Unix 毫秒）。程序启动以前排的不算：上次没说完就退出了
    pub at: u64,
    /// 空的（也没有图）是记录里只写着排上了一句，没写是什么：kuaid 照经对话交出去的补上，补不上的不显示
    pub text: String,
    /// 附了几张图
    #[serde(default, skip_serializing_if = "is_zero")]
    pub images: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextUse {
    pub used: u64,
    /// 不知道是 0
    #[serde(default)]
    pub max: u64,
}

// ---------- 一屏字 ----------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Screen {
    /// 屏幕上任何一格的字或样式、光标、主备用屏、终端模式、大小变了就加一
    pub rev: u64,
    pub cols: u16,
    pub rows: u16,
    /// 在备用屏里
    #[serde(default)]
    pub alt: bool,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub cursor: Cursor,
    #[serde(default)]
    pub modes: Modes,
    pub lines: Vec<Line>,
    /// 屏幕上面滚出去的几行，紧接着 `lines`。只在上一次回答的 [`View::above`] 要了才带
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub over: Vec<Line>,
    /// `over` 不是滚动缓冲里的，是 kuaid 在这个提问刚出来时记下的（改过大小，滚出去的几行重画乱了）：和屏幕上
    /// 看得见的核对过接得上，行数不用再对
    #[serde(default, skip_serializing_if = "is_false")]
    pub kept: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor {
    pub row: u16,
    /// 按格算（宽字占两格）
    pub col: u16,
    #[serde(default)]
    pub shown: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Modes {
    #[serde(default)]
    pub paste: bool,
    #[serde(default)]
    pub mouse: bool,
    #[serde(default)]
    pub app_cursor: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    /// 行尾的空白去掉；写满了折到下一行的不去。不换行的空格换成普通空格
    pub text: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub wraps: bool,
    /// 行尾这么多个字是淡色的（占位提示、灰字建议）
    #[serde(default, skip_serializing_if = "is_zero")]
    pub faint: usize,
    /// 头一个看得见的字是什么样子：转义序列（SGR）里的参数（`1;38;2;40;184;148`），没有特别样子的是空的。清单里写了
    /// `colors = true` 才带
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub style: String,
    /// 铺着底色的几段，从左到右，满 [`FILL_CELLS`] 格的才写（输入框、提问的底面）。行尾的空白也算
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fills: Vec<Fill>,
    /// 这一行最后一次变是在第几版
    #[serde(default)]
    pub at: u64,
}

/// 见 [`Line::fills`]
pub const FILL_CELLS: u16 = 20;

/// 一行里连着的一段，底色一样。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fill {
    /// 从第几格到第几格（不含）
    pub from: u16,
    pub to: u16,
    /// 转义序列（SGR）里的参数：`48;2;42;42;42`
    pub color: String,
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

fn is_zero_u16(value: &u16) -> bool {
    *value == 0
}

fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

// ---------- 认画面 ----------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViewAsk {
    pub at: At,
    pub screen: Screen,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScreenKind {
    /// 启动中
    Starting,
    /// 输入框
    Input,
    /// 提问
    Ask,
    /// 要到终端操作（登录、信任目录、菜单、设置页）
    Terminal,
    /// 认不出
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tri {
    Yes,
    No,
    #[default]
    Unknown,
}

/// 有没有提问：有、确定没有、这一屏认不出、这个版本认不了。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Presence {
    Present,
    None,
    #[default]
    Unknown,
    Unsupported,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct View {
    /// 可以随便变的行（转圈、计时），每段是 `[从, 到]`（含两头）。除了这几行，屏幕上任何变化都让
    /// 这次判断作废
    #[serde(default)]
    pub noise: Vec<[u16; 2]>,
    #[serde(default)]
    pub screen: ScreenKind,
    #[serde(default)]
    pub busy: Tri,
    /// 在工作的只剩派出去的子任务，程序自己停在输入框上：按打断的键停不了它们
    #[serde(default, skip_serializing_if = "is_false")]
    pub only_subtasks: bool,
    /// 现在发话程序收不收
    #[serde(default)]
    pub can_send: bool,
    #[serde(default)]
    pub draft: Draft,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<Progress>,
    #[serde(default)]
    pub ask: AskView,
    #[serde(default)]
    pub status: Status,
    /// 提问比屏幕高，顶上滚出去了这么多行：kuaid 把它们放进 [`Screen::over`] 马上再问一次。行号还是照
    /// 屏幕上的算
    #[serde(default, skip_serializing_if = "is_zero_u16")]
    pub above: u16,
    /// 屏幕矮，要人答的没画全：收起了几项（写着 `+3 more options`）、框在里面自己滚、底下几行没画出来。往回
    /// 翻的记录里也没有，kuaid 把终端临时改高再问一次。`ask` 里只说有这么个东西（`dialog`），看得见的几项不能
    /// 当成全部
    #[serde(default, skip_serializing_if = "is_false")]
    pub folded: bool,
    /// 主屏上的程序也可以为了看全临时改高：它改了大小会整个重画，往回翻的记录也重写。不写的只改备用屏上的，别的
    /// 重画会在往回翻的记录里留下重复的几段
    #[serde(default, skip_serializing_if = "is_false")]
    pub stretch: bool,
    /// 画面像是换了对话
    #[serde(default, skip_serializing_if = "is_false")]
    pub rebind: bool,
    /// 屏幕上开着的选项面板（换模型、思考深度）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panel: Option<Panel>,
    /// 这个面板上还能调的别的选项（选模型的面板里左右键调思考深度）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub panels: Vec<Panel>,
    /// `terminal` 时写原因
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hint: String,
    /// 只给人看的一屏（完整的对话记录）盖着输入框：按这个键关掉。要发话、打断、换选项时 kuaid 先按它
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub leave: String,
    /// 旁问（`/btw`）的答案盖在屏幕上：`leave` 写关掉它的键
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aside: Option<AsideView>,
    /// 有话排着队，屏幕上写着按什么键马上交出去（`ctrl+x ctrl+s`，几个键的用空格隔开）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub push: String,
    /// 输入框底下列着主对话和派出去的子任务，选一个就看它的、直接跟它说话。清单里写了 `subs = true` 的默认做法照它挪
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mates: Option<Mates>,
    /// 问了、没停下来等的几题（[`RecInfo::later`]）：屏幕上写着还剩几题。`act.answer` 的默认做法照它一题题打开、答
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub later: Option<Later>,
    /// 屏幕没变也过这么久（毫秒）再来问一次：判断不是从屏幕上来的（问程序的服务）。0 是屏幕变了才问
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub ttl_ms: u64,
}

/// 屏幕上开着的旁问。答案给一样：原文（`text`），或者画在哪几行（`rows`，kuaid 照样子还原成 Markdown）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AsideView {
    /// 问的是什么；屏幕上看不出的不写
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ask: String,
    /// 还在答
    #[serde(default, skip_serializing_if = "is_false")]
    pub busy: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// 从第几行到第几行（含两头）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<[u16; 2]>,
    /// 这几行左边有几格不是答案（缩进、竖线）
    #[serde(default, skip_serializing_if = "is_zero_u16")]
    pub left: u16,
    /// 没露全、要滚动才看得到剩下的：kuaid 把终端临时改高再看
    #[serde(default, skip_serializing_if = "is_false")]
    pub folded: bool,
    /// 收着的，先按这个键展开
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub expand: String,
}

impl View {
    /// [`View::leave`] 依次按哪几个键。
    pub fn leaves(&self) -> Vec<String> {
        self.leave.split_whitespace().map(str::to_string).collect()
    }

    /// 屏幕上正看着的是派出去的一个子任务，不是主对话：框里的字、在不在工作都是它的。
    pub fn away(&self) -> bool {
        self.visiting().is_some()
    }

    /// 正看着哪个子任务：名字、派它做什么。看着主对话的是 None。
    pub fn visiting(&self) -> Option<(&str, &str)> {
        (self.mates.iter().flat_map(|mates| &mates.rows))
            .find(|mate| mate.shown && !mate.main)
            .map(|mate| (mate.name.as_str(), mate.title.as_str()))
    }
}

/// 问了、没停下来等的几题在屏幕上的样子。开着一题时（`page`）打的字是给它的：`screen` 写 `terminal`，[`View::leave`]
/// 写退回去的键，一次退一题，退到输入框为止。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Later {
    /// 还剩几题
    pub left: usize,
    /// 停在输入框上时按它打开，开着一题时按它看下一题；没有下一题的不写
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub next: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<LaterPage>,
}

/// 开着的一题。选项不用都读出来（窗口矮时要滚）：照记录里的，看指着第几项。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaterPage {
    /// 题目，折行接回去
    pub title: String,
    /// 指着第几项，从 0 数，自己写的那一项排在选项后面；只能自己写的不写
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<usize>,
    /// 指着自己写的那一项时，里面的字（写法同 [`View::draft`]）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typed: Option<Draft>,
    /// 挪、交
    pub nav: Nav,
    /// 按它跳过这一题
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub skip: String,
}

/// 主对话和派出去的子任务的列表：按 `nav` 的键挪（头一下进到列表里），按 `confirm` 看指着的那个。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mates {
    pub rows: Vec<Mate>,
    #[serde(default)]
    pub nav: Nav,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mate {
    /// 起的名字；没起的是它的种类
    pub name: String,
    /// 派它做什么；太长时末尾是 `…`
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// 是主对话
    #[serde(default, skip_serializing_if = "is_false")]
    pub main: bool,
    /// 正看着它
    #[serde(default, skip_serializing_if = "is_false")]
    pub shown: bool,
    /// 指着它
    #[serde(default, skip_serializing_if = "is_false")]
    pub pointed: bool,
}

/// 选项面板：一排值、指着其中一个，按 `prev`、`next` 挪。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Panel {
    /// 换的是哪个选项：`model`、`effort`
    pub id: String,
    pub options: Vec<PanelOption>,
    pub prev: String,
    pub next: String,
    /// 让指着的这一项生效（只管这一个会话）按的键。指着不同的项可以不一样
    pub apply: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelOption {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// 指着这一项
    #[serde(default, skip_serializing_if = "is_false")]
    pub pointed: bool,
    /// 不是一个值：确认它是进下一层，里面是同一个选项更多的值
    #[serde(default, skip_serializing_if = "is_false")]
    pub more: bool,
    /// 现在用着的是这一项（程序在这一行打了勾）
    #[serde(default, skip_serializing_if = "is_false")]
    pub current: bool,
    /// 程序写在这一项后面的说明
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hint: String,
}

/// 选项没有自己的键时怎么选：挪到那一项再按确认。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Nav {
    pub prev: String,
    pub next: String,
    pub confirm: String,
    /// 多选的提问：勾上、去掉指着的那一项
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub toggle: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DraftState {
    /// 确认是空的
    Empty,
    /// 有字、读全了
    Text,
    /// 程序把贴进去的折成了一行摘要
    Folded,
    /// 有字、读不全
    Partial,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    #[serde(default)]
    pub state: DraftState,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// `folded` 时摘要上写的行数
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<u64>,
    /// `folded` 时摘要上写的字数，框里另外还有字的加上
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chars: Option<u64>,
    /// 框里附着几张图（程序把贴进去的图片路径换成的记号；记号不算进 `text`）
    #[serde(default, skip_serializing_if = "is_zero")]
    pub images: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    /// 干了多少秒
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secs: Option<u64>,
    /// 在做什么：`work`、`compact`（压缩上下文）
    #[serde(default)]
    pub why: String,
    /// 正在运行的命令、调用的工具，一行；看不出的是空的。做完了记录里才有的程序才要给
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub what: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Status {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// 速度档：编号或名字（不分大小写），标准是 `default`。看不出是哪一档的不给
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AskView {
    #[serde(default)]
    pub state: Presence,
    /// 按内容算的记号。没读全的提问不出
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mark: String,
    /// `approve`、`question`、`plan`、`form`、`trust`、`menu`（程序的菜单：一列选项选一个）、
    /// `dialog`（别的样子的菜单、对话框：要操作得到终端，选项里至多一个关掉它的）。
    ///
    /// `question`：`title` 是问的话、`detail` 是短标题；`plan`：`body` 是屏幕上的计划。这两种的选项里可以有
    /// `text`、`submit`（见 [`AskChoice::kind`]），要带 `nav`
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// 要做的事的全文（命令、对比、新文件的内容）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub body: Vec<String>,
    /// 要做的事的全文另存在这台主机的哪个文件（计划）：完整路径或 `~/` 开头的。屏幕上省略了一截的由插件找到，
    /// 找不到的照屏幕上写的给，kuaid 不去读
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file: String,
    /// 只有人自己用命令、按键才打得开的（`/usage`、`/model`）：不算在等人，不提醒
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub opened: bool,
    /// 要做的事和每个选项会放开的范围都读全了
    #[serde(default)]
    pub complete: bool,
    /// 问的是记录里的哪一条（它的 `id`）：各端照那一条写命令、画改动。不写的由 kuaid 照 `about` 和内容去认
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub item: String,
    /// 要批准的是什么：`command`（`body` 是命令）、`edit`（`detail` 第一行是文件，或者给 `files`）、`web`、`tool`
    /// （MCP 工具：`title` 写着服务和工具的名字，`body` 是参数，一行一个）。定时任务的自动回答照它认，没写的等人
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub about: String,
    /// 要改的文件和改动，各端画成对比。记录里做完才写、屏幕上又画不全的才给
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<fr_core::agent::FileEdit>,
    /// 命令在哪个目录里运行：就在会话的目录里的不写
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cwd: String,
    /// `body` 是照屏幕拼的，和原文可能有出入，或者不知道命令在哪个目录里运行。记录里也没有这一条的，定时任务
    /// 不替人答
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub guess: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<AskChoice>,
    /// 没有 `key` 的选项怎么选
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nav: Option<Nav>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskChoice {
    /// 这一项是什么意思，和排第几无关
    pub id: String,
    /// `allow`、`session`、`always`、`deny`、`abort`、`cancel`（关掉菜单）、`other`；提问、计划里还有
    /// `text`（指着它能自己写，`label` 是已经写的，没写是空的）、`submit`（多选选完了交；菜单里的是把前面
    /// 几题一起交，kuaid 替人按）
    pub kind: String,
    #[serde(default)]
    pub label: String,
    /// 按哪个键选它
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub selected: bool,
    /// 多选的提问里勾上了
    #[serde(default, skip_serializing_if = "is_false")]
    pub checked: bool,
    /// 以后不再问的（`session`、`always`）：放开到什么范围（`npm test`）。没写照 `label`
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub scope: String,
    /// 程序写在这一项后面的说明
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hint: String,
    /// 现在用着的是这一项（程序打了勾、写了 `(current)`；`label` 里去掉这个记号）
    #[serde(default, skip_serializing_if = "is_false")]
    pub current: bool,
    /// 提问里选了它要另开一屏自己写（那一屏上有 `text`）：各端不列它，在题下直接写
    #[serde(default, skip_serializing_if = "is_false")]
    pub write: bool,
}

// ---------- 插件自己做的动作 ----------

/// `act.send`：把这句话交给程序。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ActSend {
    pub at: At,
    /// 只附了图的是空的
    pub text: String,
    /// 附的图片：已经存在主机上，这里是各张的完整路径
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
    /// 发给派出去的这个子会话（[`RecInfo::subs`] 里的编号）；空的是主对话。清单里写了 `subs = true` 才会有
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sub: String,
}

/// `act.interrupt`：停下正在干的这一轮。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ActInterrupt {
    pub at: At,
    /// 停下派出去的这个子会话；空的是主对话。清单里写了 `subs = true` 才会有
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sub: String,
}

/// `act.push`：排着队的话马上交给模型，不等手上的干完。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ActPush {
    pub at: At,
}

/// `act.answer`：回答程序现在问的那一句。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ActAnswer {
    pub at: At,
    /// 哪一句：[`AskView::mark`]
    pub mark: String,
    /// 选的哪一项：[`AskChoice::id`]；提问的看 `answers`
    #[serde(default)]
    pub choice: String,
    /// 提问（`question`）的回答：选的各项的 `label`、自己写的
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answers: Vec<Vec<String>>,
}

/// `act.aside`：旁问，不打断手上的，也不进对话记录。答完了再回。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ActAside {
    pub at: At,
    pub text: String,
    /// 前几条的问和答，先问的在前
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub before: Vec<AsideSaid>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AsideSaid {
    pub ask: String,
    pub answer: String,
}

/// `act.aside` 的回答。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asided {
    /// Markdown
    pub text: String,
}

/// `option.set`：运行中换模型、思考深度、权限模式。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OptionSet {
    pub at: At,
    /// `model`、`effort`、`mode`
    pub id: String,
    /// `caps` 里报的编号
    pub value: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn 条目_带修订号_一轮结束带怎么停的() {
        // 别的语言写的插件给的一轮结束：没有上层的 ms、outcome
        let turn: RecItem = serde_json::from_value(json!({
            "id": "t3", "kind": "turn", "turn": 3, "stop": "limit"
        }))
        .unwrap();
        assert_eq!(turn.stop, Some(Stop::Limit));
        assert!(matches!(
            turn.item.body,
            Body::Turn {
                ms: 0,
                outcome: TurnEnd::Failed
            }
        ));
        // 写出去再读回来一样
        let back: RecItem = serde_json::from_value(serde_json::to_value(&turn).unwrap()).unwrap();
        assert_eq!(back, turn);

        // 普通条目的 text 不会被当成怎么停的拿走
        let said: RecItem = serde_json::from_value(json!({
            "id": "a1", "rev": 2, "turn": 1, "kind": "assistant", "text": "好的"
        }))
        .unwrap();
        assert_eq!(said.rev, 2);
        assert!(matches!(&said.item.body, Body::Assistant { text } if text == "好的"));
        assert!(said.stop.is_none());
        let value = serde_json::to_value(&said).unwrap();
        assert_eq!(value["rev"], 2);
        assert_eq!(value["text"], "好的");
    }

    #[test]
    fn 认画面的回答_没给的字段是认不出() {
        let view: View = serde_json::from_value(json!({
            "noise": [[46, 46]], "screen": "ask", "busy": "no",
            "ask": {"state": "present", "mark": "9f2c", "kind": "approve", "complete": true,
                    "choices": [{"id": "allow", "kind": "allow", "label": "Yes", "key": "1"}]}
        }))
        .unwrap();
        assert_eq!(view.screen, ScreenKind::Ask);
        assert_eq!(view.draft.state, DraftState::Unknown);
        assert_eq!(view.ask.choices[0].key, "1");
    }
}
