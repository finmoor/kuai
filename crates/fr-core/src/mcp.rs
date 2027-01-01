//! MCP 服务的清单（能力 `mcp`）：各家 AI 程序共用一份，由 Kuai 启动的会话带上。设计见私有文档库
//! `design/agent-common/`。
//!
//! 清单在每台主机的 kuaid 里（`~/.kuai/mcp.json`），各台之间同步（[`crate::ledger`]）。这里是数据和不联网
//! 的规则：带给谁（[`Server::applies`]）、要不要经 `kuai mcp run`（[`Server::guarded`]）、粘贴的内容怎么认
//! （[`read`]）。
//!
//! **密钥**不在这里：[`Var`] 只记「是密钥」，值在主机的凭据库，认着给谁用（[`Server::target`]）——地址、命令
//! 改了，原来的值不再用。

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::i18n::tr;
use crate::tf;

pub mod method {
    /// 清单、各家自己配的、程序、项目（回 [`super::Board`]）
    pub const LIST: &str = "mcp.list";
    /// 加一个、改一个（[`super::Save`]；`id` 空着是新加）。回新的 [`super::Board`]
    pub const SAVE: &str = "mcp.save";
    /// 一家程序带不带（[`super::Switch`]）。回新的 [`super::Board`]
    pub const SWITCH: &str = "mcp.switch";
    /// 使用范围（[`super::Range`]）。回新的 [`super::Board`]
    pub const RANGE: &str = "mcp.range";
    /// 允许 AI 加的（[`super::Allow`]）。回新的 [`super::Board`]
    pub const ALLOW: &str = "mcp.allow";
    /// 删一个（`id`）。回新的 [`super::Board`]
    pub const REMOVE: &str = "mcp.remove";
    /// 连一次看通不通（[`super::Check`]），等连完。回新的 [`super::Board`]
    pub const CHECK: &str = "mcp.check";
    /// 各程序自己配的由 Kuai 接着管（[`super::Adopt`]）。回 [`super::Adopted`]
    pub const ADOPT: &str = "mcp.adopt";
    /// 从各程序自己的配置里去掉，先备份（[`super::Adopt`]，`stay` 不看）。回 [`super::Adopted`]
    pub const DROP: &str = "mcp.drop";
    /// 移走以后又出现在原来的配置里（[`Row::back`](super::Row)）：怎么办（[`super::Mend`]）。回新的 [`super::Board`]
    pub const MEND: &str = "mcp.mend";
    /// 同意、不再同意往一家程序的配置文件里写（[`super::Agree`]）。回新的 [`super::Board`]
    pub const AGREE: &str = "mcp.agree";
    /// 目录里有新版的换成新版（[`super::Renew`]）。回新的 [`super::Board`]
    pub const RENEW: &str = "mcp.renew";
    /// 开始登录一个（[`super::Login`] → [`super::Logging`]）：浏览器由发起的那一端打开
    pub const LOGIN: &str = "mcp.login";
    /// 浏览器跳回来了（[`super::LoginEnd`]）。回新的 [`super::Board`]
    pub const LOGIN_DONE: &str = "mcp.login.finish";
    /// 退出登录（`id`）。回新的 [`super::Board`]
    pub const LOGOUT: &str = "mcp.logout";
    /// 网页和这台 kuaid 在同一台电脑上：替它在本机收回调（[`super::Callback`]）
    pub const CALLBACK: &str = "mcp.callback";
    /// 等回调来（`wait`），回 `{url}`；等不到的 `url` 空着
    pub const CALLBACK_WAIT: &str = "mcp.callback.wait";
    /// 不登录了（`wait`）：停下，让出端口
    pub const CALLBACK_STOP: &str = "mcp.callback.stop";
    /// `kuai mcp run` 要启动一个：凭条换来命令和变量（[`super::Open`] → [`super::Opened`]）
    pub const OPEN: &str = "mcp.open";
    /// `kuai mcp run` 交来一条消息，kuaid 代发（[`super::Send`]），回答一条条推
    pub const SEND: &str = "mcp.send";
}

/// 一个 MCP 服务。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Server {
    /// 不变，改名不改它。新加的空着，由 kuaid 照名称起
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub kind: Kind,
    /// 环境变量（命令型）、请求头（网址型）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vars: Vec<Var>,
    /// 用户自己在服务那边登记的客户端（登录用）；没有的由 Kuai 自动注册
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<Client>,
    /// 不带给它的程序（程序表里的编号）：以后装的程序默认带
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub off: BTreeSet<String>,
    /// 使用范围：None 是所有项目（连同不在仓库里的会话），不然是这几个项目（[`crate::project`] 的键）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only: Option<Vec<String>>,
    /// 从哪个目录添加的：查有没有新版用。自己写的是 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<Origin>,
}

/// 目录里的哪一个、哪一版。
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Origin {
    /// 目录的地址（来源的名单里的那个）
    pub base: String,
    /// 目录里的全名
    pub id: String,
    pub version: String,
}

/// 目录里有新版（[`crate::mcp_market::renewed`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fresh {
    pub version: String,
    /// 换成新版以后的整条命令
    pub at: String,
    /// 新版多出来的、要填的变量
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more: Vec<Var>,
}

/// 换的是看到的那一版：目录里又变了的不算。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Renew {
    pub id: String,
    /// [`Fresh::version`]
    pub version: String,
}

/// 登记的客户端。密钥和别的密钥存在一起，名字是 [`CLIENT_SECRET`]。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Client {
    pub id: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub secret: bool,
}

/// 客户端密钥的名字：变量名里不会有 `@`。
pub const CLIENT_SECRET: &str = "@client";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Cmd {
        command: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        args: Vec<String>,
    },
    Url {
        url: String,
        /// 旧的 SSE 传输：只有几家认，也不能由 Kuai 代发
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        sse: bool,
    },
}

impl Default for Kind {
    fn default() -> Kind {
        Kind::Url {
            url: String::new(),
            sse: false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Var {
    pub name: String,
    /// 密钥的空着
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value: String,
    /// 密钥前面固定的一段（请求头的 `Bearer `）：人只填后面的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prefix: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub secret: bool,
}

/// 新加、改。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Save {
    pub server: Server,
    /// 填了的密钥，按变量名；没填的照存着的
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub secrets: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Switch {
    pub id: String,
    pub program: String,
    pub on: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Range {
    pub id: String,
    #[serde(default)]
    pub only: Option<Vec<String>>,
}

/// 允许的是看到的那一版：之后又变了的不算。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Allow {
    pub id: String,
    /// [`Row::digest`]
    pub digest: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    /// 空着是全部
    #[serde(default)]
    pub ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Agree {
    pub program: String,
    pub on: bool,
}

/// 管理页要的全部。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Board {
    #[serde(default)]
    pub servers: Vec<Row>,
    /// 各家程序自己配的，照常生效，不归 Kuai 管
    #[serde(default)]
    pub own: Vec<Own>,
    #[serde(default)]
    pub programs: Vec<Seat>,
    #[serde(default)]
    pub projects: Vec<Project>,
}

/// 清单里的一行。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub server: Server,
    /// 内容的摘要（[`Server::digest`]），允许时带回来
    #[serde(default)]
    pub digest: String,
    /// AI 在会话里加的，还没人允许：哪里都不带，也不检查
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<Asked>,
    /// 由这个插件提供：只能开关
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub plugin: String,
    /// 这台主机上没有值的密钥
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
    /// 自己也配了同名服务的程序：用它自己的
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shadowed: Vec<String>,
    /// 由 Kuai 登录着；没登录过的是 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed: Option<Signed>,
    /// 上次检查的结果
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<Checked>,
    /// 留在原处：每次开会话时从那份配置里读，不能编辑，不同步
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stay: Option<Stay>,
    /// 移走以后又出现在原来的配置里：哪个文件（给人看的写法）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub back: String,
    /// 目录里有新版
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fresh: Option<Fresh>,
}

/// 在哪家程序的哪份配置里。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stay {
    pub program: String,
    /// 那份配置里叫什么
    pub name: String,
    /// 哪个文件（给人看的写法）
    pub path: String,
    /// 那份配置里已经没有它了
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gone: bool,
    /// 在那份配置里停用着
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Signed {
    In,
    /// 续不了了，要重新登录
    Expired,
}

/// `mcp.login`：`redirect` 是发起的那一端收回调的地址（[`crate::callback`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Login {
    pub id: String,
    pub redirect: String,
}

/// 开始了：打开 `url`，收到回调交回来（[`LoginEnd`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Logging {
    #[serde(default)]
    pub login: String,
    #[serde(default)]
    pub url: String,
    /// 要去哪个网站登录
    pub host: String,
    /// 它只认事先登记的客户端：要用户去那边登记一个，填进 [`Server::client`]
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_client: bool,
    /// 登记的回调地址是 [`crate::oauth::PORT`] 的，发起的那一端没占到：收不到，只能粘贴
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paste: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginEnd {
    pub login: String,
    /// 回调的整个网址
    pub url: String,
}

/// 正在本机收回调。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Callback {
    pub redirect: String,
    /// 等的时候带回来
    pub wait: String,
}

/// 谁在哪个会话里加的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asked {
    /// 程序表里的编号；认不出的空着
    #[serde(default)]
    pub program: String,
    /// 会话的名称
    #[serde(default)]
    pub session: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checked {
    /// Unix 秒
    pub at: u64,
    pub end: End,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum End {
    /// 通了：有这些工具
    Ok {
        tools: Vec<String>,
    },
    /// 要登录
    Login,
    /// 主机上没有这个命令
    NoCommand {
        command: String,
    },
    /// 只有旧的 SSE 传输
    Sse,
    Failed {
        why: String,
    },
}

/// 一家程序自己配的一个。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Own {
    pub program: String,
    pub name: String,
    /// 哪个文件（给人看的写法）
    #[serde(default)]
    pub path: String,
    pub kind: Kind,
    /// 密钥的值不在这里
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vars: Vec<Var>,
    /// 停用着
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
    /// 在仓库里的（`.mcp.json`）：不接管
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shared: bool,
    /// 接管时认的是这一条
    #[serde(default)]
    pub digest: String,
    /// 已由 Kuai 管理，留在这里：在 Kuai 的服务里有，不另列
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub kept: bool,
}

/// 清单能带给的一家程序。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seat {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub state: SeatState,
    /// 只认自己的配置文件：写进去以前要人同意，这是哪个文件
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub writes: String,
    /// 同意了
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agreed: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeatState {
    #[default]
    Ready,
    /// 这台主机上没装
    Absent,
    /// 做它的插件不会带
    Unsupported,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    /// 项目的编号（[`crate::project`]）
    pub key: String,
    pub name: String,
    /// 在这台主机上的主仓库；别处来的是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dir: String,
    /// 和它共用着的别的编号：选了哪个都算选了它
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<String>,
}

impl Project {
    pub fn is(&self, key: &str) -> bool {
        self.key == key || self.also.iter().any(|one| one == key)
    }
}

impl From<crate::project::Project> for Project {
    fn from(one: crate::project::Project) -> Project {
        Project {
            also: one.all.into_iter().filter(|id| *id != one.id).collect(),
            key: one.id,
            name: one.name,
            dir: one.dir,
        }
    }
}

/// 从各家的配置导入哪几条（[`Own`] 里的）。
/// `mcp.adopt`、`mcp.drop`：哪几个。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Adopt {
    pub items: Vec<Pick>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pick {
    pub program: String,
    pub name: String,
    pub path: String,
    pub digest: String,
    /// 留在原处；不写的照 [`advise`]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stay: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Adopted {
    pub board: Board,
    pub done: Vec<Took>,
}

/// 一条接管得怎么样。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Took {
    pub pick: Pick,
    /// 没接管、原配置没删成的原因
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    /// 进了清单；`mcp.drop` 的是去掉了
    #[serde(default)]
    pub added: bool,
    /// 原配置备份在哪
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub backup: String,
}

/// `mcp.mend`：`stay` 改为留在原处，不然再从原来的配置里去掉一次。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mend {
    pub id: String,
    pub stay: bool,
}

/// 接管时建议留在原处的原因；没有的建议移到 Kuai。只看内容，不看名字。
pub fn advise(kind: &Kind) -> Option<&'static str> {
    match kind {
        Kind::Url { url, .. } => {
            let host = origin(url)?;
            let host = host
                .split_once("://")
                .map_or(host.as_str(), |(_, host)| host);
            let host = match host.strip_prefix('[') {
                Some(rest) => rest.split(']').next()?,
                None => host.split(':').next()?,
            };
            let here = host == "localhost" || host == "::1" || host.starts_with("127.");
            here.then(|| tr("地址在此主机上，可能由本机软件维护"))
        }
        Kind::Cmd { command, .. } => {
            let path = command.replace('\\', "/").to_lowercase();
            // 应用自己的安装目录：升级会变
            let inside = ["/windowsapps/", "/program files/", "/program files (x86)/"]
                .iter()
                .any(|dir| path.contains(dir));
            let under = ["/applications/", "/opt/", "/snap/"]
                .iter()
                .any(|dir| path.starts_with(dir));
            (inside || under).then(|| tr("程序在应用的安装目录中，升级后路径可能变化"))
        }
    }
}

/// `mcp.open`：凭条（`ticket` 是它的内容）要启动服务 `id`。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Open {
    pub ticket: String,
    pub id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Opened {
    /// 给人看的名称
    pub name: String,
    pub kind: Kind,
    /// 命令型的环境变量，密钥也在里面。网址型的空着：由 kuaid 代发
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// `env` 加上主机设的代理。命令型的才有
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub proxied: BTreeMap<String, String>,
    /// 在哪个目录里运行：插件自带的是插件的目录，别的空着，照程序的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dir: String,
    /// 用的是登录的哪个令牌：只在 kuaid 里用
    #[serde(skip)]
    pub token: Option<String>,
}

/// `mcp.send`：一条消息，kuaid 加上请求头发出去。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Send {
    pub ticket: String,
    pub id: String,
    /// 服务器给的 `Mcp-Session-Id`
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub session: String,
    /// 协商好的协议版本
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub version: String,
    /// 原样的一条 JSON-RPC；空着是结束会话（DELETE）
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub message: Value,
}

/// `mcp.send` 推回来的一块。最后一块带 `status`。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Sent {
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub message: Value,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub session: String,
    /// HTTP 状态码
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
}

impl Server {
    /// 命令或网址，给人看的一行。
    pub fn at(&self) -> String {
        match &self.kind {
            Kind::Cmd { command, args } => (std::iter::once(command).chain(args))
                .map(|word| shown_word(word))
                .collect::<Vec<_>>()
                .join(" "),
            Kind::Url { url, .. } => url.clone(),
        }
    }

    pub fn is_cmd(&self) -> bool {
        matches!(self.kind, Kind::Cmd { .. })
    }

    /// 带不带给项目 `project`（不在项目里的是 None）里的程序 `program`。
    pub fn applies(&self, program: &str, project: Option<&[String]>) -> bool {
        !self.off.contains(program)
            && match &self.only {
                None => true,
                Some(only) => project.is_some_and(|keys| only.iter().any(|key| keys.contains(key))),
            }
    }

    /// 要经 `kuai mcp run`：有密钥，或者写了 `${变量}`（各家展不展开不一样）。别的原样给程序。
    pub fn guarded(&self) -> bool {
        let refers = |text: &str| !refs(text).is_empty();
        self.vars.iter().any(|var| var.secret || refers(&var.value))
            || match &self.kind {
                Kind::Cmd { command, args } => {
                    refers(command) || args.iter().any(|arg| refers(arg))
                }
                Kind::Url { url, .. } => refers(url),
            }
    }

    /// 密钥认的地方：网址型的是协议、主机、端口，命令型的是整条命令。
    pub fn target(&self) -> String {
        match &self.kind {
            Kind::Cmd { command, args } => {
                let mut words = vec![command.as_str()];
                words.extend(args.iter().map(String::as_str));
                format!("cmd:{}", words.join("\u{1f}"))
            }
            Kind::Url { url, .. } => format!("url:{}", origin(url).unwrap_or_default()),
        }
    }

    /// 内容的摘要：运行什么、连哪里、带给谁，一处变了就不一样。
    pub fn digest(&self) -> String {
        digest_of(&serde_json::to_string(self).unwrap_or_default())
    }

    /// 要存密钥的几个名字，客户端密钥也在里面。
    pub fn secrets(&self) -> impl Iterator<Item = &str> {
        let client = self.client.iter().filter(|client| client.secret);
        (self.vars.iter().filter(|var| var.secret))
            .map(|var| var.name.as_str())
            .chain(client.map(|_| CLIENT_SECRET))
    }

    /// 存以前核对：写得不对的说哪里。
    pub fn wrong(&self) -> Option<String> {
        if self.name.trim().is_empty() {
            return Some(tr("请填写名称").into());
        }
        if self.only.as_ref().is_some_and(Vec::is_empty) {
            return Some(tr("请至少选择一个项目").into());
        }
        match &self.kind {
            Kind::Cmd { command, args } => {
                if command.trim().is_empty() {
                    return Some(tr("请填写命令").into());
                }
                if (args.iter().chain([command])).any(|word| word.contains(['\0', '\n', '\r'])) {
                    return Some(tr("命令中不能有换行").into());
                }
            }
            Kind::Url { url, .. } => {
                if origin(url).is_none() {
                    return Some(tr("请填写以 http:// 或 https:// 开头的网址").into());
                }
            }
        }
        let mut seen = BTreeSet::new();
        for var in &self.vars {
            let fits = match self.is_cmd() {
                true => !var.name.contains(['=', '\0', ' ', '\n', '\r']),
                false => {
                    (var.name.bytes()).all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                }
            };
            if var.name.is_empty() || !fits {
                return Some(tf!("变量名称无效：{name}", name = var.name));
            }
            if [&var.value, &var.prefix]
                .iter()
                .any(|text| text.contains(['\0', '\n', '\r']))
            {
                return Some(tf!("{name} 的值中不能有换行", name = var.name));
            }
            // 请求头不分大小写
            let key = match self.is_cmd() {
                true => var.name.clone(),
                false => var.name.to_ascii_lowercase(),
            };
            if !seen.insert(key) {
                return Some(tf!("变量名称重复：{name}", name = var.name));
            }
        }
        None
    }
}

/// 给人看的一个词：有空格、引号的加引号，[`words`] 会当成转义的反斜杠（`\\srv\x`、`C:\dir\`）也加。
fn shown_word(word: &str) -> String {
    let slashed = word.contains("\\\\") || word.ends_with('\\');
    match word.is_empty() || slashed || word.contains([' ', '\t', '"', '\'']) {
        true => format!("\"{}\"", word.replace('\\', "\\\\").replace('"', "\\\"")),
        false => word.to_string(),
    }
}

/// 网址的协议、主机、端口（小写，默认端口不写）；不是 http(s) 的是 None。
pub fn origin(url: &str) -> Option<String> {
    let url = url.trim();
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let default = match scheme.as_str() {
        "http" => ":80",
        "https" => ":443",
        _ => return None,
    };
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    let host = host.to_ascii_lowercase();
    let host = host.strip_suffix(default).unwrap_or(&host);
    let named = !host.is_empty() && !host.starts_with(':');
    (named && !host.contains(char::is_whitespace)).then(|| format!("{scheme}://{host}"))
}

/// 文字里写的 `${名称}`、`${名称:-默认}`。
pub fn refs(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("${") {
        rest = &rest[at + 2..];
        let Some(end) = rest.find('}') else { break };
        let name = rest[..end].split(":-").next().unwrap_or_default();
        if is_name(name) {
            found.push(name);
        }
        rest = &rest[end + 1..];
    }
    found
}

fn is_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && (name.bytes()).all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// 把 `${名称}` 换成 `get` 给的；没有、也没写默认的是 Err(名称)。
pub fn expand(text: &str, get: impl Fn(&str) -> Option<String>) -> Result<String, String> {
    let mut made = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("${") {
        let after = &rest[at + 2..];
        let Some(end) = after.find('}') else { break };
        let (name, default) = match after[..end].split_once(":-") {
            Some((name, default)) => (name, Some(default)),
            None => (&after[..end], None),
        };
        made.push_str(&rest[..at]);
        match is_name(name) {
            true => {
                let value = get(name).or_else(|| default.map(str::to_string));
                made.push_str(&value.ok_or_else(|| name.to_string())?);
            }
            false => made.push_str(&rest[at..at + 2 + end + 1]),
        }
        rest = &after[end + 1..];
    }
    made.push_str(rest);
    Ok(made)
}

/// 照名称起的编号、给程序看的名字：`[a-z0-9_-]`。全是别的字的（中文名）照 `fallback`。
pub fn slug(name: &str, fallback: &str) -> String {
    let mut made = String::new();
    for c in name.trim().chars() {
        match c {
            c if c.is_ascii_alphanumeric() => made.push(c.to_ascii_lowercase()),
            '_' => made.push('_'),
            _ if !made.is_empty() && !made.ends_with('-') => made.push('-'),
            _ => {}
        }
    }
    let made: String = made.trim_matches(['-', '_']).chars().take(48).collect();
    match made.is_empty() {
        true => fallback.to_string(),
        false => made,
    }
}

/// 两个名字在各家程序里算不算同一个：`-`、`_` 不分，大小写不分。
pub fn same_name(a: &str, b: &str) -> bool {
    let plain = |name: &str| name.replace('-', "_").to_ascii_lowercase();
    plain(a) == plain(b)
}

/// 给程序看的名字，不管重名。插件带来的照它在插件里的编号：名称跟着界面语言变。
pub fn wire_name(server: &Server) -> String {
    match server.id.split_once('/') {
        Some((_, id)) => slug(id, "server"),
        None => slug(&server.name, &slug(&server.id, "server")),
    }
}

/// 给程序看的名字，按 `servers` 的顺序：重名的后面加数字。
pub fn wire_names<'a>(servers: impl IntoIterator<Item = &'a Server>) -> Vec<String> {
    let mut made: Vec<String> = Vec::new();
    for server in servers {
        let base = wire_name(server);
        let mut name = base.clone();
        let mut n = 2;
        while made.iter().any(|old| same_name(old, &name)) {
            name = format!("{base}-{n}");
            n += 1;
        }
        made.push(name);
    }
    made
}

pub fn digest_of(text: &str) -> String {
    use sha2::{Digest as _, Sha256};
    let sum = Sha256::digest(text.as_bytes());
    sum[..12].iter().map(|byte| format!("{byte:02x}")).collect()
}

/// 变量名像是放密钥的。
pub fn looks_secret(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    [
        "KEY",
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "AUTHORIZATION",
        "CREDENTIAL",
        "COOKIE",
    ]
    .iter()
    .any(|part| name.contains(part))
}

// ---------- 粘贴 ----------

/// 输入框里的。
#[derive(Debug, Clone, PartialEq)]
pub enum Pasted {
    /// 搜索词，空着的也是
    Query(String),
    Servers(Vec<Entry>),
    /// 看得出是配置，读不了
    Bad(String),
}

/// 粘贴里认出来的一条。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub server: Server,
    /// 粘贴里写着的密钥
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub secrets: BTreeMap<String, String>,
    /// 没用上的字段
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ignored: Vec<String>,
}

/// 能当命令开头的词：别的当搜索词。
const RUNS: [&str; 19] = [
    "npx", "npm", "pnpm", "pnpx", "yarn", "bunx", "bun", "node", "deno", "uvx", "uv", "pipx",
    "python", "python3", "docker", "podman", "go", "cargo", "java",
];

/// 粘贴的网址（前面可以写名称）、命令、`claude mcp add …`、各家的 JSON 配置认成几条。
pub fn read(text: &str) -> Pasted {
    let text = text.trim();
    if text.starts_with(['{', '"']) {
        return read_json(text);
    }
    if origin(text).is_some() && !text.contains(char::is_whitespace) {
        return Pasted::Servers(vec![url_entry(text)]);
    }
    let words = match words(text) {
        Some(words) if !words.is_empty() => words,
        _ => return Pasted::Query(text.to_string()),
    };
    if let [_, second, third, rest @ ..] = &words[..]
        && second == "mcp"
        && matches!(third.as_str(), "add" | "add-json")
    {
        return read_add(rest, third == "add-json");
    }
    if let [name, url] = &words[..]
        && origin(url).is_some()
        && !name.contains(['=', '/', '\\'])
        && !RUNS.contains(&name.as_str())
    {
        let mut entry = url_entry(url);
        entry.server.name = name.clone();
        return Pasted::Servers(vec![entry]);
    }
    // 前面写的 `变量=值` 不看
    let set = |word: &&String| word.split_once('=').is_some_and(|(name, _)| is_name(name));
    let run = &words[words.iter().take_while(set).count()..];
    let Some(head) = run.first() else {
        return Pasted::Query(text.to_string());
    };
    let first = head.rsplit(['/', '\\']).next().unwrap_or_default();
    let bare = first.strip_suffix(".exe").unwrap_or(first);
    let known = RUNS.contains(&bare) && run.len() > 1;
    match known || (looks_like_path(head) && head.len() > 2 && !head.ends_with('/')) {
        true => Pasted::Servers(vec![command_entry(&words, &[])]),
        false => Pasted::Query(text.to_string()),
    }
}

/// `./x`、`/x`、`~/x`、`C:\x`；`owner/repo` 不是。
fn looks_like_path(word: &str) -> bool {
    word.starts_with(['/', '~', '.', '\\']) || word.as_bytes().get(1) == Some(&b':')
}

fn url_entry(url: &str) -> Entry {
    let sse = url
        .split(['?', '#'])
        .next()
        .unwrap_or(url)
        .ends_with("/sse");
    Entry {
        server: Server {
            name: url_name(url),
            kind: Kind::Url {
                url: url.to_string(),
                sse,
            },
            ..Server::default()
        },
        ..Entry::default()
    }
}

/// 照网址起的名称：主机名里最像名字的一段。
fn url_name(url: &str) -> String {
    let host = origin(url).unwrap_or_default();
    let host = host.split("://").nth(1).unwrap_or_default();
    let host = host.split(':').next().unwrap_or_default();
    if host.bytes().all(|b| b.is_ascii_digit() || b == b'.') || host == "localhost" {
        return "local".to_string();
    }
    let parts: Vec<&str> = host.split('.').collect();
    let named = &parts[..parts.len().saturating_sub(1)];
    let plain = |part: &&&str| !["mcp", "www", "api", "app", "docs", "com", "co"].contains(*part);
    let picked = named.iter().rev().find(plain).or(parts.first());
    picked.map_or("server", |part| *part).to_string()
}

/// 命令 `words`，前面写的 `变量=值` 是环境变量。
fn command_entry(words: &[String], env: &[(String, String)]) -> Entry {
    let mut env = env.to_vec();
    let mut words = words;
    while let [first, rest @ ..] = words
        && let Some((name, value)) = first.split_once('=')
        && is_name(name)
        && !rest.is_empty()
    {
        env.push((name.to_string(), value.to_string()));
        words = rest;
    }
    let (command, args) = words
        .split_first()
        .map_or((String::new(), &[][..]), |(a, b)| (a.clone(), b));
    let mut entry = Entry {
        server: Server {
            name: command_name(&command, args),
            kind: Kind::Cmd {
                command,
                args: args.to_vec(),
            },
            ..Server::default()
        },
        ..Entry::default()
    };
    entry.put(env);
    entry
}

/// 照命令起的名称：包名去掉范围、版本和 `mcp`、`server` 这些词。
fn command_name(command: &str, args: &[String]) -> String {
    let runner = command.rsplit(['/', '\\']).next().unwrap_or(command);
    let runner = runner.split('.').next().unwrap_or(runner);
    let skip = ["run", "exec", "dlx", "x", "tool", "start", "server"];
    let mut takes = false;
    let picked = match RUNS.contains(&runner) {
        false => runner,
        true => (args.iter())
            .find(|arg| {
                // 带值的选项（`-e`、`--name x`）后面那个不是
                let value = std::mem::take(&mut takes);
                if arg.starts_with('-') {
                    let long = [
                        "-e", "-v", "-p", "--name", "--env", "--from", "--with", "--volume",
                    ];
                    takes = long.contains(&arg.as_str());
                    return false;
                }
                !value && !skip.contains(&arg.as_str())
            })
            .map_or(runner, |arg| arg.as_str()),
    };
    let last = picked
        .trim_end_matches('/')
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(picked);
    let last = match last.find(['@', ':']) {
        Some(at) if at > 0 => &last[..at],
        _ => last,
    };
    let last = [".js", ".cjs", ".mjs", ".py", ".ts"]
        .into_iter()
        .find_map(|end| last.strip_suffix(end))
        .unwrap_or(last);
    let words: Vec<&str> = (last.split(['-', '_']))
        .filter(|word| !["mcp", "server", ""].contains(word))
        .collect();
    match words.is_empty() {
        // `@playwright/mcp`：名字在范围里
        true => (picked
            .strip_prefix('@')
            .and_then(|rest| rest.split('/').next()))
        .unwrap_or("server")
        .to_string(),
        false => words.join("-"),
    }
}

/// `claude mcp add`、`codex mcp add`、`gemini mcp add` 后面的。
fn read_add(words: &[String], json: bool) -> Pasted {
    let mut env = Vec::new();
    let mut headers = Vec::new();
    let mut plain: Vec<String> = Vec::new();
    let (mut url, mut transport) = (String::new(), String::new());
    let mut rest = words.iter();
    while let Some(word) = rest.next() {
        let (flag, given) = match word.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => (flag, Some(value.to_string())),
            _ => (word.as_str(), None),
        };
        let mut value = || {
            given
                .clone()
                .or_else(|| rest.next().cloned())
                .unwrap_or_default()
        };
        match flag {
            "--" => {
                plain.extend(rest.cloned());
                break;
            }
            "-e" | "--env" => {
                let pair = value();
                match pair.split_once('=') {
                    Some((name, value)) => env.push((name.to_string(), value.to_string())),
                    None => return Pasted::Bad(tf!("环境变量格式错误：{text}", text = pair)),
                }
            }
            "-H" | "--header" => {
                let pair = value();
                match pair.split_once(':') {
                    Some((name, value)) => {
                        headers.push((name.trim().to_string(), value.trim().to_string()));
                    }
                    None => return Pasted::Bad(tf!("请求头格式错误：{text}", text = pair)),
                }
            }
            "--bearer-token-env-var" => {
                headers.push(("Authorization".into(), format!("Bearer ${{{}}}", value())));
            }
            "--url" => url = value(),
            "-t" | "--transport" => transport = value(),
            "-s" | "--scope" => drop(value()),
            // 名字后面的命令自己的参数
            _ if plain.len() >= 2 => plain.push(word.clone()),
            flag if flag.starts_with('-') => {}
            _ => plain.push(word.clone()),
        }
    }
    let Some((name, rest)) = plain.split_first() else {
        return Pasted::Bad(tr("命令不完整").into());
    };
    if json {
        let Some(Ok(value)) = rest.first().map(|text| serde_json::from_str::<Value>(text)) else {
            return Pasted::Bad(tr("JSON 格式有误").into());
        };
        return match json_entry(name, &value) {
            Some(entry) => Pasted::Servers(vec![entry]),
            None => Pasted::Bad(tf!("「{name}」中没有命令或网址", name = name)),
        };
    }
    if url.is_empty()
        && let Some(first) = rest.first().filter(|word| origin(word).is_some())
    {
        url = first.clone();
    }
    let mut entry = match (url.is_empty(), rest.is_empty()) {
        (false, _) => {
            let mut entry = url_entry(&url);
            if let Kind::Url { sse, .. } = &mut entry.server.kind
                && !transport.is_empty()
            {
                *sse = transport == "sse";
            }
            entry.put(headers);
            entry
        }
        (true, false) => command_entry(rest, &env),
        (true, true) => return Pasted::Bad(tr("命令不完整").into()),
    };
    entry.server.name = name.clone();
    Pasted::Servers(vec![entry])
}

fn read_json(text: &str) -> Pasted {
    // 从文档里复制的常常只有里面那一段：`"名字": {…}`
    let whole = |text: &str| serde_json::from_str::<Value>(text);
    let value = whole(text).or_else(|err| {
        let inner = text.trim_end_matches(',');
        whole(&format!("{{{inner}}}")).map_err(|_| err)
    });
    let value = match value {
        Ok(Value::Object(map)) => map,
        Ok(_) => return Pasted::Bad(tr("JSON 格式有误").into()),
        Err(err) => {
            return Pasted::Bad(tf!("JSON 格式有误：第 {line} 行", line = err.line()));
        }
    };
    let value = Value::Object(value);
    // 一条的内容：没有名字
    if let Some(entry) = json_entry("", &value) {
        return Pasted::Servers(vec![entry]);
    }
    let inner = [
        "mcpServers",
        "servers",
        "mcp_servers",
        "context_servers",
        "mcp",
    ]
    .iter()
    .find_map(|key| value.get(*key).filter(|one| one.is_object()));
    let inner = inner.unwrap_or(&value);
    let inner = inner
        .get("servers")
        .filter(|one| one.is_object())
        .unwrap_or(inner);
    let mut list = Vec::new();
    for (name, one) in inner.as_object().into_iter().flatten() {
        match json_entry(name, one) {
            Some(entry) => list.push(entry),
            None => return Pasted::Bad(tf!("「{name}」中没有命令或网址", name = name)),
        }
    }
    match list.is_empty() {
        true => Pasted::Bad(tr("JSON 中没有 MCP 服务").into()),
        false => Pasted::Servers(list),
    }
}

/// 各家写法的一条：`command` 是一个词或整个数组，网址叫 `url`、`httpUrl`、`serverUrl`，变量叫 `env`、
/// `environment`，请求头叫 `headers`、`http_headers`。没有命令也没有网址的是 None。
pub fn json_entry(name: &str, value: &Value) -> Option<Entry> {
    let map = value.as_object()?;
    let text = |key: &str| {
        map.get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let strings = |value: Option<&Value>| -> Vec<String> {
        let list = value.and_then(Value::as_array).into_iter().flatten();
        list.filter_map(|one| match one {
            Value::String(text) => Some(text.clone()),
            Value::Number(number) => Some(number.to_string()),
            _ => None,
        })
        .collect()
    };
    let pairs = |keys: &[&str]| -> Vec<(String, String)> {
        let maps = keys.iter().filter_map(|key| map.get(*key)?.as_object());
        maps.flatten()
            .map(|(name, value)| {
                let value = match value {
                    Value::String(text) => text.clone(),
                    Value::Null => String::new(),
                    other => other.to_string(),
                };
                (name.clone(), value)
            })
            .collect()
    };
    let mut words = match map.get("command") {
        Some(Value::String(command)) => vec![command.clone()],
        list => strings(list),
    };
    words.extend(strings(map.get("args")));
    let url = (["url", "httpUrl", "serverUrl"].iter())
        .map(|key| text(key))
        .find(|url| !url.is_empty());
    let mut entry = match (words.first().is_some_and(|word| !word.is_empty()), url) {
        (true, _) => {
            let mut entry = command_entry(&words, &[]);
            entry.put(pairs(&["env", "environment"]));
            entry
        }
        (false, Some(url)) => {
            let mut entry = url_entry(&url);
            let given = [text("type"), text("transport")]
                .into_iter()
                .find(|kind| !kind.is_empty());
            if let (Kind::Url { sse, .. }, Some(given)) = (&mut entry.server.kind, given) {
                *sse = given == "sse";
            }
            entry.put(pairs(&["headers", "http_headers"]));
            let var = text("bearer_token_env_var");
            if !var.is_empty() {
                entry.put(vec![("Authorization".into(), format!("Bearer ${{{var}}}"))]);
            }
            entry
        }
        (false, None) => return None,
    };
    if !name.is_empty() {
        entry.server.name = name.to_string();
    }
    const KNOWN: [&str; 16] = [
        "command",
        "args",
        "url",
        "httpUrl",
        "serverUrl",
        "type",
        "transport",
        "env",
        "environment",
        "headers",
        "http_headers",
        "bearer_token_env_var",
        "enabled",
        "disabled",
        "description",
        "$schema",
    ];
    entry.ignored = (map.keys())
        .filter(|key| !KNOWN.contains(&key.as_str()))
        .cloned()
        .collect();
    Some(entry)
}

impl Entry {
    /// 加上变量：名字像密钥、写着值的分出去。
    pub fn put(&mut self, vars: Vec<(String, String)>) {
        for (name, value) in vars {
            // 占位的（`<token>`、`YOUR_KEY`）算没填
            let blank = value.is_empty() || holds_place(&value);
            let secret = looks_secret(&name) && refs(&value).is_empty();
            // `Authorization: Bearer …`：固定的那段分出来
            let scheme = ["Bearer ", "Basic ", "token "];
            let prefix = (scheme.iter().find(|scheme| value.starts_with(**scheme)))
                .filter(|_| secret && !self.server.is_cmd())
                .map_or("", |scheme| *scheme)
                .to_string();
            if secret && !blank {
                (self.secrets).insert(name.clone(), value[prefix.len()..].to_string());
            }
            self.server.vars.push(Var {
                name,
                value: match secret || blank {
                    true => String::new(),
                    false => value,
                },
                prefix,
                secret,
            });
        }
    }

    /// 还要人填的变量。
    pub fn blanks(&self) -> Vec<&str> {
        (self.server.vars.iter())
            .filter(|var| var.value.is_empty() && !self.secrets.contains_key(&var.name))
            .map(|var| var.name.as_str())
            .collect()
    }
}

/// 文档里让人换掉的写法：`<your-token>`、`YOUR_API_KEY`、`xxx`、`...`。
fn holds_place(value: &str) -> bool {
    let value = value.trim().trim_start_matches("Bearer ").trim();
    let upper = value.to_ascii_uppercase();
    (value.starts_with('<') && value.ends_with('>'))
        || upper.starts_with("YOUR_")
        || upper.starts_with("YOUR-")
        || upper.starts_with("YOUR ")
        || (value.len() >= 3 && value.bytes().all(|b| b"xX.*".contains(&b)))
}

/// 照 shell 的写法拆成词：单双引号、反斜杠（只在引号、空格前面，Windows 的路径照原样）。引号没收尾的是 None。
/// 编辑时把 [`Server::at`] 写出来的一行拆回去也用它。
pub fn words(text: &str) -> Option<Vec<String>> {
    let mut made: Vec<String> = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    // 文档里换行接着写的
    let text = text.replace("\\\r\n", " ").replace("\\\n", " ");
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '"' | '\'') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (None, c) if c.is_whitespace() => made.extend(word.take()),
            (Some('"') | None, '\\') if chars.peek().is_some_and(|n| "\"' \\".contains(*n)) => {
                word.get_or_insert_default().extend(chars.next());
            }
            (_, c) => word.get_or_insert_default().push(c),
        }
    }
    made.extend(word);
    quote.is_none().then_some(made)
}

#[cfg(test)]
#[path = "mcp_tests.rs"]
mod tests;
