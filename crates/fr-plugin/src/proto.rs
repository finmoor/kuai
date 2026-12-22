//! 消息里的数据。时刻一律是 1970 年以来的毫秒数；不认得的字段忽略。每个方法的收发、例子见
//! `plugins/docs/`，里面的 JSON 由测试照这里的类型核对。

use std::collections::BTreeMap;

use fr_core::agent::{Body, Item, TurnEnd};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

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
    #[serde(default)]
    pub screen: ScreenWants,
}

/// 两条道各能同时处理几个请求。kuaid 不多发，多的在它那边排队。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lanes {
    pub watch: u32,
    pub act: u32,
}

impl Default for Lanes {
    fn default() -> Lanes {
        Lanes { watch: 4, act: 2 }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenWants {
    /// 认画面要不要每格的样式
    #[serde(default)]
    pub styles: bool,
}

// ---------- 身份和上下文 ----------

/// 会话级的请求都带着：四样有一样和 kuaid 现在的不一样，就是旧的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct At {
    /// 终端的编号（`t12`）
    pub session: String,
    /// 这个终端里这家程序的第几次运行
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
    /// 程序文件在哪（认得出的话）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bin: String,
    /// 预设里写的程序和附加参数，原样
    #[serde(default)]
    pub argv: Vec<String>,
    /// 预设的命令整条，原样（前面设的变量也在）；空的是程序自己的名字
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub command: String,
    /// 只给会话组
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// `installed`、`running`
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub version_by: String,
    /// 运行配置的编号：会话组的 `config.resolve` 出，kuaid 只带回给会话组
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<String>,
    #[serde(default)]
    pub user: User,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    #[serde(default)]
    pub root: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
}

// ---------- 会话开始、结束、绑定 ----------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionOpen {
    pub at: At,
    /// 这次是为哪个组开的
    pub group: Group,
    #[serde(default)]
    pub ctx: Ctx,
    /// 这家程序自己的那个进程（不是 shell，不是包装脚本）
    pub pid: u32,
    /// 它什么时候起的；查不到是 0
    #[serde(default)]
    pub started: u64,
    #[serde(default)]
    pub argv: Vec<String>,
    #[serde(default)]
    pub size: Size,
    #[serde(default)]
    pub title: String,
    /// Kuai 启动、恢复时指定的会话号
    #[serde(default)]
    pub conversation: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BindSet {
    pub at: At,
    pub claimed: bool,
    #[serde(default)]
    pub conversation: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub by: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionClose {
    pub at: At,
    pub group: Group,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionTitle {
    pub at: At,
    pub title: String,
}

// ---------- 认会话 ----------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LocateAsk {
    pub at: At,
    /// 只看最便宜的线索，1 秒内回，只答 [`Located::quick`]
    #[serde(default, skip_serializing_if = "is_false")]
    pub quick: bool,
    #[serde(default)]
    pub title: String,
    /// 分不清时用户指的那个会话号
    #[serde(default)]
    pub prefer: Option<String>,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Quick {
    Same,
    Changed,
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
    /// `launch`、`program`、`match`、`user`
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub by: String,
    /// 有没有把握只有这个终端在用这份记录、没认反。没把握的只读
    #[serde(default)]
    pub sure: bool,
    /// 程序自己写着的版本（顺带报）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// 程序自己登记的状态（有的话）：`idle`、`busy`、`waiting`
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub status: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<Candidate>,
    /// `quick` 问的回答
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick: Option<Quick>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    pub conversation: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub updated: u64,
}

// ---------- 对话引用 ----------

/// 没有活进程时指回一个对话。`program`、`conversation`、`origin` 不随插件变；`records`、`config` 是
/// `made_by` 那一家自己定的。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Ref {
    pub program: String,
    pub conversation: String,
    #[serde(default)]
    pub origin: Origin,
    #[serde(default)]
    pub made_by: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub records: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<String>,
}

/// 这个对话当初用的哪套配置。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub config_dir: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub account: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub preset: String,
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

/// `caps`：这家程序能选什么（模型、思考深度、权限模式、命令）。回的是上层的 [`fr_core::agent::Caps`]。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CapsQuery {
    pub ctx: Ctx,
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
    /// 开没开额外用量（知道的话）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_usage: Option<bool>,
    /// 还能重置几次（知道的话）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_left: Option<u32>,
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
    pub config: String,
    #[serde(default)]
    pub origin: Origin,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub account: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subscription: String,
}

// ---------- 启动计划 ----------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LaunchAsk {
    pub ctx: Ctx,
    /// `chat`（对话会话）、`task`（定时任务的一次运行）
    #[serde(default)]
    pub purpose: String,
    /// 模型、思考深度、模式、别的选项
    #[serde(default)]
    pub options: BTreeMap<String, Value>,
    #[serde(default)]
    pub prompt: Option<String>,
    /// 新建时要指定的会话号（程序支持的话）
    #[serde(default)]
    pub conversation: Option<String>,
    /// 恢复时：恢复哪个对话
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub reference: Option<Ref>,
    /// 要挂的钩子（kuaid 给的那条命令）
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub hook: Value,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<String>,
    /// 做完以后留不留在界面里
    #[serde(default)]
    pub stays: bool,
    /// 从启动到能收字最多等多久
    #[serde(default)]
    pub ready_ms: u64,
    /// 钩子挂上了哪几种事件
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hooked: Vec<String>,
    /// 给的选项里哪些这次用不上、为什么
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<Refused>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WithPrompt {
    pub argv: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EnvPlan {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub set: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unset: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Refused {
    pub option: String,
    pub why: String,
}

// ---------- 列出对话 ----------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionsAsk {
    pub ctx: Ctx,
    #[serde(default)]
    pub limit: usize,
    #[serde(default)]
    pub after: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Sessions {
    #[serde(default)]
    pub sessions: Vec<SessionEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    /// 索引还没建完（不能当成没有）
    #[serde(default, skip_serializing_if = "is_false")]
    pub indexing: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionEntry {
    #[serde(rename = "ref")]
    pub reference: Ref,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub updated: u64,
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
}

/// 请求是谁发起的。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct By {
    /// 写给人看的字用哪种语言：`zh-CN`、`en`
    pub lang: String,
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

/// 通知 `host.log`（插件发给 kuaid）：写一行日志。写到标准错误输出也一样。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostLog {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub level: String,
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
    /// 从某处起是不认得的格式
    Unknown,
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
    /// 这些编号的条目没了（只有往后追时带）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remove: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub info: Option<RecInfo>,
    #[serde(default)]
    pub tail: String,
    #[serde(default)]
    pub head: String,
    #[serde(default)]
    pub more_before: bool,
    #[serde(default)]
    pub more_after: bool,
    /// 读到了第几轮
    #[serde(default)]
    pub through: u32,
    /// 最后那一轮还没写完整
    #[serde(default)]
    pub open_turn: bool,
    /// 插件盯着这份记录，变了会发 `records.dirty`：kuaid 不用勤着来问
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub watched: bool,
    /// `unknown` 时：从哪一条起不认得
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub from: String,
}

/// 记录里的一条：上层的 [`Item`] 加修订号、程序给的调用编号；一轮结束的那条另带怎么停的。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RecItem {
    /// 这一条自己第几次改，只增
    pub rev: u64,
    /// 程序给这次调用的编号
    pub call: Option<String>,
    pub item: Item,
    /// 一轮结束的那条：怎么停的
    pub stop: Option<TurnStop>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TurnStop {
    pub stop: Stop,
    /// 额度用完的：什么时候重置
    pub resets: Option<u64>,
    /// 出错的：程序的原话
    pub text: String,
    /// 程序给这一轮的编号
    pub turn_id: Option<String>,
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
            call: None,
            item,
            stop: None,
        }
    }

    /// 一轮结束的那一条。
    pub fn turn(turn: u32, at: u64, ms: u64, stop: TurnStop) -> RecItem {
        RecItem {
            rev: 1,
            call: None,
            item: Item {
                id: format!("t{turn}"),
                turn,
                at,
                end: Some(at),
                status: Default::default(),
                body: Body::Turn {
                    ms,
                    outcome: stop.stop.outcome(),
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
            if let Some(call) = &self.call {
                map.insert("call".into(), call.as_str().into());
            }
            if let Some(stop) = &self.stop {
                map.insert("stop".into(), stop.stop.id().into());
                if let Some(resets) = stop.resets {
                    map.insert("resets".into(), resets.into());
                }
                if !stop.text.is_empty() {
                    map.insert("text".into(), stop.text.as_str().into());
                }
                if let Some(id) = &stop.turn_id {
                    map.insert("turn_id".into(), id.as_str().into());
                }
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
        let call = (map.remove("call")).and_then(|v| v.as_str().map(str::to_string));
        let mut stop = None;
        if map.get("kind").and_then(Value::as_str) == Some("turn") {
            let how: Stop = (map.remove("stop"))
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            stop = Some(TurnStop {
                stop: how,
                resets: map.remove("resets").and_then(|v| v.as_u64()),
                text: (map.remove("text"))
                    .and_then(|v| v.as_str().map(str::to_string))
                    .unwrap_or_default(),
                turn_id: (map.remove("turn_id")).and_then(|v| v.as_str().map(str::to_string)),
            });
            // 别的语言写的插件不用带上层的这两个字段
            map.entry("ms").or_insert(0.into());
            if !map.contains_key("outcome") {
                let outcome = serde_json::to_value(how.outcome()).unwrap_or_default();
                map.insert("outcome".into(), outcome);
            }
        }
        let item: Item = serde_json::from_value(value).map_err(serde::de::Error::custom)?;
        Ok(RecItem {
            rev,
            call,
            item,
            stop,
        })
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
    /// 自定义选项现在的值
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub options: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<ContextUse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dirs: Vec<String>,
    /// 程序版本（记录里写着的）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extras: Vec<Extra>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextUse {
    pub used: u64,
    /// 不知道是 0
    #[serde(default)]
    pub max: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Extra {
    pub label: String,
    pub value: String,
}

// ---------- 一屏字 ----------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Screen {
    /// 屏幕上任何一格的字或样式、光标、主备用屏、终端模式、大小变了就加一
    pub rev: u64,
    /// 每有字节写进这个终端加一
    #[serde(default)]
    pub seq: u64,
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
    /// 这一行最后一次变是在第几版
    #[serde(default)]
    pub at: u64,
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

/// `ask`、`status` 各带的：有、确定没有、这一屏认不出、这个版本认不了。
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
    /// 屏幕没变也过这么久（毫秒）再来问一次：判断不是从屏幕上来的（问程序的服务）。0 是屏幕变了才问
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub ttl_ms: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extras: Vec<Extra>,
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
    /// `folded` 时摘要上写的字数、行数
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chars: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<u64>,
    /// 框里附着几张图（程序把贴进去的图片路径换成的记号；记号不算进 `text`）
    #[serde(default, skip_serializing_if = "is_zero")]
    pub images: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
    /// `work`、`compact`、`retry`
    #[serde(default)]
    pub why: String,
    #[serde(default, rename = "try", skip_serializing_if = "Value::is_null")]
    pub retry: Value,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Status {
    #[serde(default)]
    pub state: Presence,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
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
    /// 要做的事的全文另存在这台主机的哪个文件（计划），照屏幕上写的（`~/…`，窗口窄时开头省略成 `…`）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file: String,
    /// 要做的事和每个选项会放开的范围都读全了
    #[serde(default)]
    pub complete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<AskChoice>,
    /// 拒绝时附的话：`after`（拒绝后另发一句）、`no`（不能附）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// 没有 `key` 的选项怎么选
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nav: Option<Nav>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub questions: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub fields: Value,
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
    /// 这一项放开到什么范围
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub scope: String,
    /// 程序写在这一项后面的说明
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hint: String,
    /// 现在用着的是这一项（程序打了勾、写了 `(current)`；`label` 里去掉这个记号）
    #[serde(default, skip_serializing_if = "is_false")]
    pub current: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn 条目_带修订号_一轮结束带怎么停的() {
        // 别的语言写的插件给的一轮结束：没有上层的 ms、outcome
        let turn: RecItem = serde_json::from_value(json!({
            "id": "t3", "kind": "turn", "turn": 3, "turn_id": "x9",
            "stop": "limit", "resets": 1766120000000u64, "text": "额度用完了"
        }))
        .unwrap();
        let stop = turn.stop.clone().unwrap();
        assert_eq!((stop.stop, stop.resets), (Stop::Limit, Some(1766120000000)));
        assert_eq!(
            (stop.text.as_str(), stop.turn_id.as_deref()),
            ("额度用完了", Some("x9"))
        );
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
            "id": "a1", "rev": 2, "call": "c7", "turn": 1, "kind": "assistant", "text": "好的"
        }))
        .unwrap();
        assert_eq!((said.rev, said.call.as_deref()), (2, Some("c7")));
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
        assert_eq!(view.status.state, Presence::Unknown);
        assert_eq!(view.ask.choices[0].key, "1");
    }
}
