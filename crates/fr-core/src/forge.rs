//! 托管平台读得到、做得了的：合并请求、检查、创建合并请求。由插件做（清单 `[[forge]]` 的 `features`），这里是
//! 各端和 kuaid 之间的样子，合并请求、检查两样插件也照它写。网页的地址见 [`crate::hosting`]。
//!
//! 哪个主机名是哪种平台、接口的地址，存在主机上（[`Site`]）；令牌进密钥库，不给各端。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::form::{Field, Values};
use crate::i18n::{tr, trc};

/// 都以它开头。
pub const PREFIX: &str = "plugin.forge.";

pub mod method {
    /// 用到了哪些托管平台、能选哪几种（[`super::ListAsk`]），回 [`super::Board`]
    pub const LIST: &str = "plugin.forge.list";
    /// 指定一个主机名是哪种平台、填它要的（[`super::SetAsk`]），回新的 [`super::Board`]
    pub const SET: &str = "plugin.forge.set";
    /// 不要指定过的了（参数 `{ "host" }`），令牌一起删。回新的 [`super::Board`]
    pub const DELETE: &str = "plugin.forge.delete";
    /// 试一次登录成不成（[`super::SetAsk`]：只写 `host` 是试存着的，别的是正填着的），回
    /// [`super::Tested`]
    pub const TEST: &str = "plugin.forge.test";
    /// 一个仓库的合并请求（[`super::RequestsAsk`]），回 [`super::Requests`]
    pub const REQUESTS: &str = "plugin.forge.requests";
    /// 几个提交的检查（[`super::ChecksAsk`]），回 [`super::Commits`]
    pub const CHECKS: &str = "plugin.forge.checks";
    /// 创建之前先看一眼（[`super::DraftAsk`]）：没填的照仓库补齐，还没推送的也给。回 [`super::Draft`]
    pub const DRAFT: &str = "plugin.forge.draft";
    /// 创建一个合并请求（[`super::CreateAsk`]），回 [`super::Created`]
    pub const CREATE: &str = "plugin.forge.create";
    /// 一个合并请求改了什么（[`super::RangeAsk`]）：由 git 算，不问平台。回 [`super::Range`]
    pub const RANGE: &str = "plugin.forge.range";
}

/// 一次最多问几个提交的检查。
pub const COMMITS: usize = 50;
/// 一页最多几个合并请求。
pub const LIMIT: usize = 100;

/// 合并请求现在怎样。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    #[default]
    Open,
    Merged,
    Closed,
}

impl State {
    pub const ALL: [State; 3] = [State::Open, State::Merged, State::Closed];

    pub fn id(self) -> &'static str {
        match self {
            State::Open => "open",
            State::Merged => "merged",
            State::Closed => "closed",
        }
    }
}

/// 评审到哪了。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Review {
    /// 不用评审、平台没说
    #[default]
    #[serde(rename = "")]
    None,
    Approved,
    /// 要求修改
    Changes,
    /// 等人评审
    Waiting,
}

impl Review {
    pub fn label(self) -> &'static str {
        match self {
            Review::None => "",
            Review::Approved => tr("已批准"),
            Review::Changes => tr("要求修改"),
            Review::Waiting => tr("等待评审"),
        }
    }
}

/// 检查的结果。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    /// 整个提交没有检查
    #[default]
    None,
    Pass,
    Fail,
    /// 在排队、在运行
    Running,
    /// 没运行：跳过了、条件不满足、等人手动运行
    Skipped,
}

impl Outcome {
    pub fn label(self) -> &'static str {
        match self {
            Outcome::None => "",
            Outcome::Pass => tr("通过"),
            Outcome::Fail => tr("失败"),
            Outcome::Running => tr("进行中"),
            Outcome::Skipped => tr("未运行"),
        }
    }
}

/// 一个合并请求（GitHub 叫拉取请求）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    /// 照原样显示，带着 `!`、`#`
    pub id: String,
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub state: State,
    #[serde(default)]
    pub draft: bool,
    /// 从哪个分支；别的仓库来的写成平台的写法（`用户:分支`）
    #[serde(default)]
    pub source: String,
    /// 合并到哪个分支
    #[serde(default)]
    pub target: String,
    /// 来源分支最新的提交（完整的 40 位）：查它的检查用
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub head: String,
    #[serde(default)]
    pub author: String,
    /// 毫秒
    #[serde(default)]
    pub updated: u64,
    /// `head` 的检查合起来怎样；平台没说是 `none`
    #[serde(default)]
    pub checks: Outcome,
    #[serde(default)]
    pub review: Review,
}

impl Request {
    /// 现在怎样，写成一个词。
    pub fn label(&self) -> &'static str {
        match self.state {
            State::Open if self.draft => tr("草稿"),
            State::Open => trc("合并请求", "打开"),
            State::Merged => tr("已合并"),
            State::Closed => trc("合并请求", "已关闭"),
        }
    }
}

/// 一项检查。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub name: String,
    #[serde(default)]
    pub state: Outcome,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// 用了多久，毫秒；还没完的、不知道的是 0
    #[serde(default)]
    pub ms: u64,
}

/// 一个提交的检查。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checks {
    /// 合起来怎样
    #[serde(default)]
    pub state: Outcome,
    #[serde(default)]
    pub items: Vec<Check>,
}

// ---------- 各端 ----------

/// 读不成、做不成的是哪一种：各端照它写怎么办（去指定平台、去填令牌、多久以后重试）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Why {
    /// 别的错：连不上、仓库不存在、平台报的
    #[default]
    Failed,
    /// 仓库没有远程，或远程不是托管平台的地址
    Nowhere,
    /// 还没指定这个主机名是哪种平台
    Unset,
    /// 这种平台只能打开网页
    Plain,
    /// 指定的那个插件没装、没启用
    Plugin,
    /// 没有令牌，主机上也没登录
    Token,
    /// 填了令牌，平台不认：过期、作废、权限不够
    Expired,
    /// 限流了
    Limited,
}

/// 读不成、做不成的原因。报错时在 `details` 里也是它。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trouble {
    pub why: Why,
    /// 给人看的一句
    pub message: String,
    /// 什么时候再试（毫秒），限流时才有；0 是不知道
    #[serde(default, skip_serializing_if = "is_zero")]
    pub retry: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// 一个仓库的远程在哪种平台上。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    /// 哪个远程
    pub remote: String,
    /// 主机名，带端口
    pub host: String,
    /// 仓库首页
    pub web: String,
    /// 哪种平台（[`crate::hosting::Forge::key`]）；还没指定的是空的
    pub forge: String,
    pub name: String,
    /// 「合并请求」在它那里的叫法
    pub request: String,
    /// 做得了哪几件（[`crate::hosting::FEATURES`]）
    #[serde(default)]
    pub features: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RequestsAsk {
    pub repo: String,
    /// 哪个远程；空的是当前分支上游所在的，没有上游是 `origin`
    pub remote: String,
    /// 只要从这个分支来的（远程上的名字）；空的是全部
    pub branch: String,
    /// 只要这一种；不写是全部，新的在前
    pub state: Option<State>,
    /// 一页几个；0 是 20 个
    pub limit: usize,
    /// 上次给的 `next`；空的是第一页
    pub page: String,
    /// 现在就去读，不用一分钟以内读过的
    pub refresh: bool,
}

/// 读到的合并请求。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Requests {
    pub place: Place,
    /// 没读成的（[`Requests::trouble`]）是上次读到的
    pub requests: Vec<Request>,
    /// 下一页从哪开始；空的是没有了
    #[serde(default)]
    pub next: String,
    /// 什么时候读到的，毫秒；从来没读到过是 0
    #[serde(default)]
    pub read: u64,
    /// 答的时候主机上几点，毫秒：两边的钟可能差几分钟
    #[serde(default)]
    pub now: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trouble: Option<Trouble>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChecksAsk {
    pub repo: String,
    pub remote: String,
    /// 完整的提交号，最多 [`COMMITS`] 个
    pub commits: Vec<String>,
    pub refresh: bool,
}

/// 几个提交的检查。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Commits {
    pub place: Place,
    /// 提交 → 它的检查。没读成的没有，读到过的是上次的
    pub checks: BTreeMap<String, Checks>,
    /// 答的时候主机上几点，毫秒
    #[serde(default)]
    pub now: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trouble: Option<Trouble>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DraftAsk {
    pub repo: String,
    pub remote: String,
    /// 本地分支；空的是当前分支
    pub source: String,
    /// 合并到远程的哪个分支；空的是默认分支
    pub target: String,
}

/// 创建合并请求的框里先填着的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    pub place: Place,
    /// 来源分支；不在任何分支上的是空的
    pub source: String,
    /// 它在远程上叫什么；还没推送过的是将要推成的名字
    pub pushed_as: String,
    /// 能选的来源分支：本地的，当前的在前
    pub sources: Vec<String>,
    /// 合并到哪个分支；定不下来的是空的
    pub target: String,
    /// 能选的目标分支：远程上的，默认的在前
    pub targets: Vec<String>,
    pub title: String,
    pub body: String,
    /// 比目标分支多几个提交，改了几个文件、增删几行：连还没推送的一起算
    pub commits: u64,
    pub files: u64,
    pub added: u64,
    pub removed: u64,
    /// 其中还没推送的提交
    pub unpushed: u64,
    /// 还没推送过这个分支
    pub fresh: bool,
    /// 还不能创建的原因
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RangeAsk {
    pub repo: String,
    pub remote: String,
    /// 合并到哪个分支（[`Request::target`]）
    pub target: String,
    /// 来源分支最新的提交（[`Request::head`]）
    pub head: String,
    pub state: State,
}

/// 从哪个提交比到 [`RangeAsk::head`]。来源或目标还没获取到本地的报 `not_found`。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Range {
    pub base: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CreateAsk {
    pub repo: String,
    pub remote: String,
    /// 本地分支；空的是当前分支。要已经推送
    pub source: String,
    /// 合并到远程的哪个分支；空的是默认分支
    pub target: String,
    /// 空的：只有一个提交的用它的说明，不止一个的用分支名
    pub title: String,
    pub body: String,
    pub draft: bool,
}

/// 创建好了。已经有打开着的，报错的 `details` 里另有 `request`，是那一个。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Created {
    pub place: Place,
    pub request: Request,
    /// 本地还有几个提交没推送：不在这个合并请求里
    #[serde(default)]
    pub unpushed: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ListAsk {
    /// 先把能登录的都试一次；不写的只给上次试的结果
    pub check: bool,
}

/// 指定一个主机名是哪种平台。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SetAsk {
    /// 主机名，带端口
    pub host: String,
    /// 哪种平台（[`Kind::key`]）；空的照现在的
    pub forge: String,
    /// 填的，全部写上；密码类的不写是照存着的，写空的是清掉
    pub values: Values,
}

/// 登录成功了。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tested {
    /// 登录的是谁
    pub message: String,
}

/// 「托管平台」页要的。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Board {
    /// 能选的几种
    pub kinds: Vec<Kind>,
    /// 指定过的，和各仓库的远程里用到的
    pub sites: Vec<Site>,
    /// 答的时候主机上几点，毫秒（同 [`Requests::now`]）
    #[serde(default)]
    pub now: u64,
}

/// 主机的时刻 `at` 换成本机的钟：那时主机上是 `host`，本机是 `now`。主机没说现在几点（0）的照原样。
pub fn here(at: u64, host: u64, now: u64) -> u64 {
    match (at, host) {
        (0, _) | (_, 0) => at,
        _ => (at + now).saturating_sub(host),
    }
}

impl Board {
    /// 限流到什么时候，换成本机的钟：现在是 `now`。
    pub fn here(mut self, now: u64) -> Board {
        for trouble in self
            .sites
            .iter_mut()
            .filter_map(|site| site.trouble.as_mut())
        {
            trouble.retry = here(trouble.retry, self.now, now);
        }
        self.now = now;
        self
    }

    pub fn kind(&self, key: &str) -> Option<&Kind> {
        self.kinds.iter().find(|kind| kind.key == key)
    }

    pub fn site(&self, host: &str) -> Option<&Site> {
        self.sites.iter().find(|site| site.host == host)
    }
}

/// 能选的一种平台。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Kind {
    pub key: String,
    pub name: String,
    /// 哪个插件带来的；自带的是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub plugin: String,
    pub request: String,
    #[serde(default)]
    pub features: Vec<String>,
    /// 要填的：令牌、接口的地址
    #[serde(default)]
    pub fields: Vec<Field>,
}

/// 一个主机名。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Site {
    pub host: String,
    /// 哪种平台；还没指定的是空的
    pub forge: String,
    /// 平台的名字
    #[serde(default)]
    pub name: String,
    /// 指定过、填过，能删；不是的是公开的站点自己认的，或仓库里用到的
    #[serde(default)]
    pub saved: bool,
    /// 填着的，密码类的不在里面
    #[serde(default, skip_serializing_if = "Values::is_empty")]
    pub values: Values,
    /// 已经填了的密码类
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub set: Vec<String>,
    /// 这台主机上用到它的仓库
    #[serde(default)]
    pub repos: Vec<String>,
    /// 登录的是谁；上次试成了才有
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
    /// 上次用它时出的错，和一直用不了的原因
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trouble: Option<Trouble>,
    /// 上次用它是什么时候，毫秒；还没用过是 0
    #[serde(default, skip_serializing_if = "is_zero")]
    pub checked: u64,
}
