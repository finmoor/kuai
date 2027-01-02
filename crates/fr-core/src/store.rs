//! 一台电脑保存的仓库列表和项目（[`Workspace`]）。
//!
//! 每台电脑（本机、各台服务器）的仓库列表、项目由它自己的 kuaid 保存在一个文件里（[`path`]），
//! 连上来的电脑看到的都是这一份：哪一边改了，kuaid 把改完的整份推给所有订阅着的客户端。
//! 改动按动作（[`Op`]）发给 kuaid，由它依次执行，几台电脑同时改也不会互相覆盖。
//! 本机的 kuaid 用不了时，本机的 Kuai 直接读写这个文件（同一套 [`Store::apply`]、[`save`]）。
//!
//! 只放各台电脑都要看到同一份的东西：仓库列表、仓库起的名字、项目（名字和里面有哪些仓库），
//! 和这台电脑上的 Kuai 配置的服务器（不含登录密码，连上来的电脑经这台连接它们）。代理地址里可以带
//! 密码，预设的命令里可能有令牌：文件只有自己能读（见 [`save`]）。开着哪些标签页、
//! 选中哪个、固定的、刚关掉的，各台电脑自己记，不在这里。
//!
//! 还有新建终端的预设（[`Store::presets`]）：命令在这台电脑上运行，所以跟着它走。代理
//! （[`Store::proxy`]）同理：这台电脑上启动的程序经它访问网络。AI 干活时不睡眠
//! （[`Store::awake_off`]）、休眠闲置的对话会话（[`Store::sleep_off`]）也是这台电脑的事；仓库的
//! 工作树设置（[`Store::worktrees`]）同理：工作树建在这台电脑上。
//! 还有远程页的东西：主机（[`Store::hosts`]）、分组、快捷命令。它们由这台电脑发起连接，
//! 连着这台的哪个 Kuai 都能改；密码、口令另存（见 kuaid 的 `sshx::secrets`）。远程页的主机和
//! `servers`（这台电脑的 Kuai 管理的主机）是两张表，互不相干。
//!
//! 同一个目录里还有这台电脑的标识（[`machine_id`]）：别的电脑靠它认出「经由某台配置的服务器其实
//! 就是我」「其实就是我也直接配置了的那台」，同一台电脑在界面上只出现一次。
//!
//! 文件的格式只加字段：新旧版本的 kuaid 都可能读到它。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::i18n::tr;
use crate::ledger::Fields;
use crate::look::Part;
use crate::preset::Preset;
use crate::tf;

/// 文件名。放在用户的配置目录里（和 Kuai 的设置文件同一个目录），不放在 `~/.kuai`：
/// 那里只放程序和运行时的文件，按卸载说明删掉它不会删掉项目。
const FILE: &str = "workspaces.json";
/// 写入前留着的上一份：这一份坏了（写到一半断电）就读它
const BACKUP: &str = "workspaces.json.bak";
/// 这台电脑的标识（[`machine_id`]），和状态文件放在一起
pub const MACHINE_FILE: &str = "machine-id";

/// 一台电脑保存的东西。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Store {
    /// 每改一次加一
    #[serde(default)]
    pub version: u64,
    /// 这台电脑上的仓库（仓库根目录）。别的服务器上的仓库在那台服务器自己的列表里
    #[serde(default)]
    pub repos: Vec<String>,
    /// 仓库起的名字（只改显示），按仓库路径。不在列表里的仓库（子仓库）也可以有
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub names: BTreeMap<String, String>,
    #[serde(default)]
    pub workspaces: Vec<Workspace>,
    /// 这台电脑上的 Kuai 配置的服务器（不含密码）。连上来的电脑经这台连接它们
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub servers: Vec<Server>,
    /// 新建终端的预设，存的写法（见 [`crate::preset::stored`]：内置的只有 id 和「显示」）；没改过是
    /// None。界面上列的用 [`crate::preset::resolved`]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presets: Option<Vec<Preset>>,
    /// 各台共用的先后（预设的 id），别的主机才有的也在里面；空着照 [`Self::presets`] 的
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preset_order: Vec<String>,
    /// 「默认运行」的预设（它的 id）；空着是只开 shell。这台上不列它的，见 [`crate::preset::default_in`]
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub preset_default: String,
    /// 远程页的主机：由这台电脑发起连接，连着这台的 Kuai 都能改
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<Host>,
    /// 插件列出来的主机：kuaid 叠上去的，文件里没有
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub found: Vec<Found>,
    /// 同步的情况（[`crate::sync::Status`]）变过几次：kuaid 叠上去的，文件里没有
    #[serde(default, skip_serializing_if = "is_none_yet")]
    pub sync: u64,
    /// 主机的分组
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<Group>,
    /// 快捷命令
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub snippets: Vec<Snippet>,
    /// 端口转发
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forwards: Vec<Forward>,
    /// 密钥
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<Key>,
    /// 各主机上次连接的时刻（Unix 秒），按主机 id
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub recent: BTreeMap<String, u64>,
    /// 连远程页的主机时各条路径试过的结果，按 [`route_key`]（主机、发起的那台），再按 [`DIRECT`] 或
    /// 经的那台的机器标识。在各台之间同步
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub routes: BTreeMap<String, BTreeMap<String, RouteTry>>,
    /// 这台电脑起的名字：手机、网页、通知和别的主机上看到的。空着用计算机名
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// 名单里这台自己的那条。只在 kuaid 给各端的快照里：名单（[`Store::servers`]）里只留别的主机（[`Store::lay_own`]），
    /// 文件里没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own: Option<Server>,
    /// 这台电脑叫什么（[`Store::name_on`]）：kuaid 叠上去的，文件里没有
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub called: String,
    /// 主机编号，会话号的前一段（见 [`crate::session_no`]）：头一个是现在用的，后面是以前用过的。空着的由 kuaid
    /// 启动时随机挑一个
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub codes: Vec<String>,
    /// 这台电脑的代理（规整过的 `http://主机:端口`，见 [`crate::proxy`]）：Kuai 在这台电脑上启动的
    /// kuaid 和它起的程序经它访问网络。空着不设
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub proxy: String,
    /// AI 干活时不挡这台电脑睡眠（「常驻进程」里的开关关了）。默认挡，见 kuaid 的 `awake`
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub awake_off: bool,
    /// 闲置的对话会话不休眠（「常驻进程」里的开关关了）。默认休眠，见 kuaid 的 `agent::start_sleep`
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sleep_off: bool,
    /// AI 会话闲置多少分钟后休眠；0 是默认的 [`SLEEP_AFTER`]（见 [`Store::sleep_minutes`]）
    #[serde(default, skip_serializing_if = "is_zero")]
    pub sleep_after: u32,
    /// 不查订阅额度（「AI 程序」里的开关关了）：界面上也不显示。默认查，见 kuaid 的 `quota`
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quota_off: bool,
    /// 隔多少分钟查一次订阅额度；0 是默认的 [`QUOTA_EVERY`]（见 [`Store::quota_minutes`]）
    #[serde(default, skip_serializing_if = "is_zero")]
    pub quota_every: u32,
    /// 会话因额度用完停下的，重置后不自动继续（「AI 程序」里的开关关了）。默认继续，见 kuaid 的 `go_on`
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub go_on_off: bool,
    /// 官方插件有新版本时不自动更新（「插件」页里的开关关了）。默认更新，见 kuaid 的 `plugin_auto`
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plugin_auto_off: bool,
    /// 不在通知区显示图标（「常驻进程」里的开关关了）。默认显示，只有 Windows 上有，见 kuaid 的 `tray`
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tray_off: bool,
    /// 这台电脑上 Kuai 的界面设置，按 [`crate::look::Part::id`]：电脑版改了就写过来，在各台之间同步
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub look: BTreeMap<String, crate::ledger::Fields>,
    /// 各仓库的工作树设置，按仓库路径；没设的用默认（见 [`Store::worktree_of`]）
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub worktrees: BTreeMap<String, WorktreeSetup>,
    /// 远程页的数据在各台主机之间同步要记的（见 [`crate::replica`]）
    #[serde(default, skip_serializing_if = "crate::replica::Replica::is_empty")]
    pub replica: crate::replica::Replica,
}

/// 仓库的工作树设置：新建会话开新工作树时用（[`crate::worktree::NewWorktree`]），此仓库的所有会话
/// 共用。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeSetup {
    /// 新工作树放在哪个目录下；空着是仓库旁边的 `<仓库>.worktrees`
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dir: String,
    /// 建好以后在工作树里先运行的命令
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prep: String,
    /// 从仓库拷进新工作树的被忽略的文件，一个模式一项（见 [`crate::worktree::glob_match`]）。没设过的是
    /// [`crate::worktree::ENV_FILES`]，清空了的不拷
    #[serde(default = "env_files")]
    pub copy: Vec<String>,
    /// 会话结束后怎么处理为它新建的工作树
    #[serde(default, skip_serializing_if = "is_ask")]
    pub after: AfterEnd,
}

fn env_files() -> Vec<String> {
    vec![crate::worktree::ENV_FILES.to_string()]
}

impl Default for WorktreeSetup {
    fn default() -> Self {
        WorktreeSetup {
            dir: String::new(),
            prep: String::new(),
            copy: env_files(),
            after: AfterEnd::default(),
        }
    }
}

impl WorktreeSetup {
    /// 去掉首尾的空白、空着的模式。
    fn tidy(&self) -> WorktreeSetup {
        WorktreeSetup {
            dir: self.dir.trim().to_string(),
            prep: self.prep.trim().to_string(),
            copy: (self.copy.iter())
                .map(|pattern| pattern.trim().to_string())
                .filter(|pattern| !pattern.is_empty())
                .collect(),
            after: self.after,
        }
    }
}

/// 会话结束后怎么处理为它新建的工作树。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AfterEnd {
    /// 留着
    Keep,
    /// 问（在界面上结束时；别处结束的留着）
    #[default]
    Ask,
    /// 没有未提交的改动就删掉（分支留着）
    Clean,
}

fn is_ask(after: &AfterEnd) -> bool {
    *after == AfterEnd::Ask
}

/// AI 会话默认闲置多少分钟后休眠（6 小时）
pub const SLEEP_AFTER: u32 = 6 * 60;
/// 闲置时长最多设多少分钟（一天）
pub const SLEEP_AFTER_MAX: u32 = 24 * 60;

/// 默认隔多少分钟查一次订阅额度
pub const QUOTA_EVERY: u32 = 5;
/// 最多隔多少分钟（一天）
pub const QUOTA_EVERY_MAX: u32 = 24 * 60;
/// 界面上列的间隔（分钟）
pub const QUOTA_CHOICES: [u32; 6] = [5, 10, 15, 30, 60, 120];

/// 闲置多久休眠能选的几档，分钟
pub const SLEEP_CHOICES: [u32; 7] = [15, 30, 60, 120, 240, 360, 720];

/// 间隔写成字：「每 5 分钟」。
pub fn every_text(minutes: u32) -> String {
    tf!("每 {span}", span = sleep_text(minutes))
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn is_none_yet(n: &u64) -> bool {
    *n == 0
}

/// 闲置时长写成字：整小时写「N 小时」，别的写「N 分钟」。
pub fn sleep_text(minutes: u32) -> String {
    match minutes >= 60 && minutes.is_multiple_of(60) {
        true => tf!("{n} 小时", n = minutes / 60),
        false => tf!("{n} 分钟", n = minutes),
    }
}

/// 一个项目：一组目录。界面上叫「项目」，存盘和协议里照旧叫 workspace（2027-01 以前界面上叫「工作区」）。
///
/// 选了起始目录（[`Self::start`]）的，会话开在那里，别的目录 AI 都知道、都能改（见 [`crate::folders`]）；没选的只用来
/// 归类。[`crate::project`] 是另一回事：几台主机、几份克隆是不是同一个仓库。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Workspace {
    /// 在这台电脑上唯一，不随改名变
    pub id: String,
    pub name: String,
    /// 里面的目录，按加进来的先后：仓库、仓库里的子目录、不是仓库的目录都行
    #[serde(default)]
    pub repos: Vec<RepoRef>,
    /// 起始目录：`repos` 里这台电脑上的一个；没选是空的。一个目录只能是一个项目的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub start: String,
}

impl Workspace {
    /// 里面这台电脑上的目录 `path`。
    pub fn folder(&self, path: &str, windows: bool) -> Option<&RepoRef> {
        let at = RepoRef::local(path);
        self.repos.iter().find(|repo| repo.same(&at, windows))
    }

    /// 里面这台电脑上的目录，起始目录排在最前，别的照原来的先后。
    pub fn folders(&self, windows: bool) -> Vec<&RepoRef> {
        let mut all: Vec<&RepoRef> = (self.repos.iter())
            .filter(|repo| repo.server.is_none())
            .collect();
        all.sort_by_key(|repo| !same_path(&repo.path, &self.start, windows));
        all
    }
}

/// 项目的名字：去掉首尾空白；空的叫「项目」；和已有的重了加上 2、3……
pub fn unique_name<'a>(name: &str, existing: impl Iterator<Item = &'a str>) -> String {
    let base = match name.trim() {
        "" => tr("项目"),
        name => name,
    };
    let existing: Vec<&str> = existing.collect();
    if !existing.contains(&base) {
        return base.to_string();
    }
    (2..)
        .map(|n| format!("{base} {n}"))
        .find(|candidate| !existing.contains(&candidate.as_str()))
        .unwrap_or_else(|| base.to_string())
}

/// 新项目的 id：`w` 加毫秒数，同一毫秒里重了就往后加。
pub fn new_workspace_id(store: &Store) -> String {
    let millis = web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis());
    (millis..)
        .map(|n| format!("w{n}"))
        .find(|id| !store.workspaces.iter().any(|w| w.id == *id))
        .unwrap_or_default()
}

/// 项目里的一个目录：这台电脑上的（`server` 为空），或者这台电脑配置的一台服务器上的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RepoRef {
    /// [`Store::servers`] 里的 id；这台电脑上的目录为空
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    pub path: String,
    /// 它是什么，一句话：写进给 AI 的说明
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub about: String,
    /// 不是仓库的根（普通目录、仓库里的子目录）：不进仓库列表，Git 页上没有它。kuaid 收下时照盘上的定
    #[serde(default, skip_serializing_if = "is_false")]
    pub plain: bool,
}

/// 这台电脑配置的一台服务器：连接用的那几项，密码、口令不在这里。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Server {
    pub id: String,
    pub name: String,
    /// ssh 的目标：`~/.ssh/config` 里的主机别名、`user@host` 或 `ssh://user@host:port`。自己登记的那条空着
    pub destination: String,
    /// 另外的地址，写法同 [`Self::destination`]：几条认出是同一台，并的时候留下的
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub forward_agent: bool,
    /// 用密码登录，不试密钥
    #[serde(default, skip_serializing_if = "is_false")]
    pub password_auth: bool,
    /// 私钥文件（这台电脑上的路径）；空着用 ssh 默认的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_file: Option<String>,
    /// 跳板机：另一台服务器的 id
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump: Option<String>,
    /// 它是哪台机器：它的 kuaid 握手时报的标识（[`machine_id`]）。有一台主机连上过它就知道（[`Op::SeenServer`]），
    /// 认下了不再变
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    /// 它的主机编号（它的 [`Store::codes`]），跟着 [`Self::machine`] 记下、清掉。指着这台电脑自己的不记
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub codes: Vec<String>,
    /// 初始目录：浏览目录从这里开始；空着从主目录开始
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_dir: Option<String>,
    /// 客户端启动时不自动连它
    #[serde(default, skip_serializing_if = "is_false")]
    pub manual_connect: bool,
    /// 停用：配置留着，不连它
    #[serde(default, skip_serializing_if = "is_false")]
    pub disabled: bool,
    /// 不经 ssh，由插件给出怎么进去；有它时地址可以空着，登录方式、跳板机都不用
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reach: Option<Reach>,
}

impl Server {
    /// 「目标」一栏写的：地址；不经 ssh 的见 [`Reach::shown`]。
    pub fn shown_target(&self) -> String {
        match &self.reach {
            Some(reach) => reach.shown(),
            None => self.destination.clone(),
        }
    }
}

/// 一种接入方式（插件的 `[[reach]]`）和它要填的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reach {
    pub plugin: String,
    /// 清单里的编号
    pub id: String,
    #[serde(default, skip_serializing_if = "crate::form::Values::is_empty")]
    pub values: crate::form::Values,
}

impl Reach {
    /// `插件/编号`
    pub fn kind(&self) -> String {
        format!("{}/{}", self.plugin, self.id)
    }

    /// 填了的几样，写成文字。
    pub fn filled(&self) -> Vec<String> {
        (self.values.values())
            .filter_map(|value| match value {
                serde_json::Value::String(text) => Some(text.trim().to_string()),
                serde_json::Value::Number(number) => Some(number.to_string()),
                _ => None,
            })
            .filter(|text| !text.is_empty())
            .collect()
    }

    /// 写在地址那一栏的：填了的几样，都没填的是 [`Self::kind`]。
    pub fn shown(&self) -> String {
        let values = self.filled();
        match values.is_empty() {
            true => self.kind(),
            false => values.join(" "),
        }
    }
}

/// 远程页的一台主机：只用 SSH 连，密码、口令不在这里。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Host {
    pub id: String,
    pub name: String,
    /// ssh 的目标，写法同 [`Server::destination`]
    pub destination: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub forward_agent: bool,
    /// 用密码登录，不试密钥
    #[serde(default, skip_serializing_if = "is_false")]
    pub password_auth: bool,
    /// 密钥（[`Store::keys`] 里的 id）；空着用分组的，再没有照 ssh 自己的（`~/.ssh`、ssh-agent）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// 升级前填的私钥文件（那台主机上的路径）：常驻进程启动时导入成密钥、改填 `key`，不再写回
    #[serde(default, rename = "identity_file", skip_serializing)]
    pub legacy_key_file: Option<String>,
    /// 跳板机：另一台远程页主机的 id
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump: Option<String>,
    /// 连接路径：[`AUTO`]、[`DIRECT`] 或经的那台的机器标识；空着用分组的，再没有自动找路
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
    /// 分组（[`Group::id`]）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// SSH 终端的初始目录；空着是主目录
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_dir: Option<String>,
    /// 连接后运行的快捷命令（[`Snippet::id`]）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// 不用 SSH，由插件连；有它时 `destination` 空着，密钥、转发代理、连接路径都不用
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connect: Option<Connect>,
    /// 它报的系统名（`Ubuntu 24.04.1 LTS`、`windows`）。kuaid 连上时认的，只由 [`Op::SawSystem`] 写；换了地址
    /// 就不作数
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub system: String,
    /// 手动选的系统标志（`fr_front::os` 的编号），只由 [`Op::MarkHost`] 写；[`NO_MARK`] 是不显示，没选的照
    /// [`Self::system`]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<String>,
}

/// [`Host::mark`]：不显示系统标志。
pub const NO_MARK: &str = "none";

impl Host {
    /// 「地址」一栏写的。
    pub fn shown_target(&self) -> &str {
        match &self.connect {
            Some(connect) => &connect.address,
            None => &self.destination,
        }
    }
}

/// 一种连接方式（插件的 `[[connect]]`）和它要填的。密码类的不在这里（kuaid 的 `sshx::secrets`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connect {
    pub plugin: String,
    /// 清单里的编号
    pub id: String,
    #[serde(default, skip_serializing_if = "crate::form::Values::is_empty")]
    pub values: crate::form::Values,
    /// 给人看的地址：kuaid 存的时候照清单的写法代好，没装这个插件的主机上也显示得出
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub address: String,
}

impl Connect {
    /// `插件/编号`
    pub fn kind(&self) -> String {
        format!("{}/{}", self.plugin, self.id)
    }
}

/// 插件的一个主机来源列出来的一组。叠在名单上：不存盘、不同步，只读。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    /// `插件/来源`
    pub id: String,
    /// 来源的名字
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name_en: String,
    /// 远程页的。编号是 `插件.来源.它自己的`
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<Host>,
    /// 管理的主机（带 [`Server::reach`]）。编号同上
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub servers: Vec<Server>,
    /// 现在不在线的是哪几台（编号）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub off: Vec<String>,
    /// 远程页的各台上次连接的时刻（Unix 秒），按编号
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub recent: BTreeMap<String, u64>,
    /// 上次没列成的原因：列着的还是之前的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
    /// 一次都还没列过
    #[serde(default, skip_serializing_if = "is_false")]
    pub pending: bool,
}

impl Found {
    /// 照现在的语言写的名字。
    pub fn shown(&self) -> &str {
        match !crate::i18n::lang().is_chinese() && !self.name_en.is_empty() {
            true => &self.name_en,
            false => &self.name,
        }
    }

    /// 来源 `source` 的主机 `id` 在名单里的编号。
    pub fn id_of(source: &str, id: &str) -> String {
        format!("{}.{id}", source.replace('/', "."))
    }
}

/// 主机的分组。默认值那几项：组里的主机没填的用它，它自己没填的沿用上级（见 [`GroupTree::value`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    pub id: String,
    pub name: String,
    /// 上级分组；没有是顶层
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// `#rrggbb`；没设的沿用上级
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    /// 密钥（[`Store::keys`] 里的 id）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// 升级前填的私钥文件，见 [`Host::legacy_key_file`]
    #[serde(default, rename = "identity_file", skip_serializing)]
    pub legacy_key_file: Option<String>,
    /// 跳板机：远程页主机的 id
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump: Option<String>,
    /// 固定的连接路径，同 [`Host::route`]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
}

/// 连接路径里的「直连」；别的值是经的那台的机器标识
pub const DIRECT: &str = "direct";
/// 连接路径里的「自动」：分组固定了路径时主机改回自动找路
pub const AUTO: &str = "auto";

/// 一条路径试过一次的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RouteTry {
    /// 什么时候试的（Unix 毫秒）
    pub at: u64,
    pub ok: bool,
    /// 用了多久（毫秒）
    #[serde(default)]
    pub took: u64,
    /// 不通时的原因
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub said: String,
}

/// [`Store::routes`] 的键：从机器 `origin` 发起连主机 `host`。
pub fn route_key(host: &str, origin: &str) -> String {
    format!("{host}@{origin}")
}

/// 远程页的一把密钥。私钥由 kuaid 存（状态文件旁边的 `ssh-keys/<id>`），和这份列表一起在各台主机
/// 之间同步；连接时交给 ssh。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Key {
    pub id: String,
    pub name: String,
    /// 类型（`ED25519`、`RSA 4096`）
    #[serde(default)]
    pub kind: String,
    /// 指纹（`SHA256:…`）
    #[serde(default)]
    pub fingerprint: String,
    /// 公钥那一行
    #[serde(default)]
    pub public: String,
    /// 设了口令
    #[serde(default, skip_serializing_if = "is_false")]
    pub encrypted: bool,
}

/// 分组里逐级沿用的一项。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupField {
    User,
    Key,
    Jump,
    Route,
    Color,
}

impl Group {
    /// 这一项它自己填的（空白不算）。
    pub fn own(&self, field: GroupField) -> Option<&str> {
        let value = match field {
            GroupField::User => &self.user,
            GroupField::Key => &self.key,
            GroupField::Jump => &self.jump,
            GroupField::Route => &self.route,
            GroupField::Color => &self.color,
        };
        value.as_deref().filter(|value| !value.trim().is_empty())
    }
}

/// 分组的层级（[`Group::parent`]）：上下级、完整路径、沿用的默认值。状态文件被手改得绕成了圈也
/// 不会死循环（[`Store::apply`] 会把圈断开）。
#[derive(Debug, Clone, Copy)]
pub struct GroupTree<'a>(pub &'a [Group]);

impl<'a> GroupTree<'a> {
    pub fn get(&self, id: &str) -> Option<&'a Group> {
        self.0.iter().find(|group| group.id == id)
    }

    /// 分组 `id` 和它的各级上级：从它自己起，往上到顶层。
    pub fn chain(&self, id: &str) -> Vec<&'a Group> {
        let mut chain: Vec<&'a Group> = Vec::new();
        let mut next = self.get(id);
        while let Some(group) = next {
            if chain.iter().any(|seen| seen.id == group.id) {
                break;
            }
            chain.push(group);
            next = group.parent.as_deref().and_then(|id| self.get(id));
        }
        chain
    }

    /// 完整路径：从顶层起各级的名称，用 `sep` 连起来（「客户 / 甲公司」）。
    pub fn path(&self, id: &str, sep: &str) -> String {
        let chain = self.chain(id);
        let names: Vec<&str> = chain
            .iter()
            .rev()
            .map(|group| group.name.as_str())
            .collect();
        names.join(sep)
    }

    /// `under` 下面的路径：分组 `id` 在 `under` 以下的各级名称（`under` 是 None 时同 [`Self::path`]）。
    pub fn path_under(&self, id: &str, under: Option<&str>, sep: &str) -> String {
        let mut chain = self.chain(id);
        if let Some(at) = under.and_then(|under| chain.iter().position(|group| group.id == under)) {
            chain.truncate(at);
        }
        let names: Vec<&str> = chain
            .iter()
            .rev()
            .map(|group| group.name.as_str())
            .collect();
        names.join(sep)
    }

    /// `parent` 下一层的分组（None 是顶层），按存的顺序。
    pub fn children(&self, parent: Option<&str>) -> Vec<&'a Group> {
        (self.0.iter())
            .filter(|group| group.parent.as_deref() == parent)
            .collect()
    }

    /// 整棵树按显示的顺序（先上级后下级，同级按存的顺序），带着深度（顶层是 0）。
    pub fn walk(&self) -> Vec<(&'a Group, usize)> {
        let mut out = Vec::new();
        self.walk_from(None, 0, &mut out);
        out
    }

    /// 分组 `id` 下面各级的分组（不含它自己），按显示的顺序。
    pub fn below(&self, id: &str) -> Vec<&'a Group> {
        let mut out = Vec::new();
        self.walk_from(Some(id), 0, &mut out);
        (out.into_iter())
            .map(|(group, _)| group)
            .filter(|group| group.id != id)
            .collect()
    }

    fn walk_from(&self, parent: Option<&str>, depth: usize, out: &mut Vec<(&'a Group, usize)>) {
        for group in self.children(parent) {
            if out.iter().any(|(seen, _)| seen.id == group.id) {
                continue;
            }
            out.push((group, depth));
            self.walk_from(Some(&group.id), depth + 1, out);
        }
    }

    /// 分组 `id` 和它下面各级分组的 id。
    pub fn subtree(&self, id: &str) -> Vec<&'a str> {
        let mut ids: Vec<&'a str> = self
            .get(id)
            .map(|group| group.id.as_str())
            .into_iter()
            .collect();
        ids.extend(self.below(id).into_iter().map(|group| group.id.as_str()));
        ids
    }

    /// 分组 `id` 实际用的一项：它自己没填的沿用最近一级填了的上级。带着填它的那个分组。
    pub fn value(&self, id: &str, field: GroupField) -> Option<(&'a str, &'a Group)> {
        (self.chain(id).into_iter()).find_map(|group| Some((group.own(field)?, group)))
    }
}

/// 一条快捷命令。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snippet {
    pub id: String,
    pub name: String,
    pub command: String,
}

/// 端口转发的种类。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ForwardKind {
    /// 本地：监听这边的端口，转到主机那边的 `target`
    #[default]
    Local,
    /// 远程：监听主机上的端口，转到这边的 `target`
    Remote,
    /// 动态：这边的端口当 SOCKS5 代理，经主机出去
    Dynamic,
}

/// 一条端口转发（经主机 `host`）。「这边」是保存它的这台电脑；`client` 的是打开它的那台电脑。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Forward {
    pub id: String,
    pub name: String,
    /// 经哪台主机（[`Store::hosts`] 里的 id）
    pub host: String,
    #[serde(default)]
    pub kind: ForwardKind,
    /// 监听的端口
    pub port: u16,
    /// 转到哪（`地址:端口`）；动态转发没有
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target: String,
    /// 监听在打开它的那台电脑上（别的主机的窗口里选「这台电脑」的本地、动态转发）：那边的 Kuai 开着
    /// 才转发，这台只管到主机的那一段。不然由这台的 kuaid 照 `on` 一直开着
    #[serde(default, skip_serializing_if = "is_false")]
    pub client: bool,
    /// 开着（`client` 的不记）
    #[serde(default, skip_serializing_if = "is_false")]
    pub on: bool,
}

/// 转发的目标写全：只写端口（`5432`、`:5432`）的是 `127.0.0.1` 上的。写得不对是 None。
pub fn forward_target(text: &str) -> Option<String> {
    let text = text.trim();
    let (host, port) = match text.rsplit_once(':') {
        Some((host, port)) => (host, port),
        None => ("", text),
    };
    let port: u16 = port.parse().ok().filter(|port| *port != 0)?;
    let host = match host {
        "" => "127.0.0.1",
        host if host.contains(char::is_whitespace) => return None,
        host => host,
    };
    Some(format!("{host}:{port}"))
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// 一个修改动作。kuaid 收到一串就依次执行；做不了的（项目已经删了）报错，整串都不算。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    /// 把仓库加进列表（已经有了不动）
    AddRepo {
        path: String,
    },
    /// 从列表里去掉仓库（仓库本身不动），各个项目里的也去掉
    RemoveRepo {
        path: String,
    },
    /// 给仓库起名字；`name` 为空是不要起的名字了
    RenameRepo {
        path: String,
        #[serde(default)]
        name: Option<String>,
    },
    /// 新建项目。`id` 由发起的一方起，和已有的重了就失败
    AddWorkspace {
        id: String,
        name: String,
    },
    RenameWorkspace {
        id: String,
        name: String,
    },
    /// 删项目（里面的仓库还在列表里）
    RemoveWorkspace {
        id: String,
    },
    /// 把目录放进项目（已经在了的只更新 [`RepoRef::plain`]）；这台电脑上的仓库同时加进列表
    AddToWorkspace {
        id: String,
        repo: RepoRef,
    },
    RemoveFromWorkspace {
        id: String,
        repo: RepoRef,
    },
    /// 选项目的起始目录（[`Workspace::start`]）：须是里面这台电脑上的。`path` 为空是不选了
    StartWorkspace {
        id: String,
        #[serde(default)]
        path: Option<String>,
    },
    /// 写项目里的目录是什么（[`RepoRef::about`]），空的是不写了
    AboutInWorkspace {
        id: String,
        repo: RepoRef,
    },
    /// 换掉服务器列表（这台电脑上的 Kuai 改了服务器以后发）。不在了的服务器上的仓库从各个项目里去掉
    SetServers {
        servers: Vec<Server>,
    },
    /// 加一台主机。`id` 由发起的一方起，和已有的重了就失败
    AddServer {
        server: Server,
    },
    /// 按 id 换掉一台主机的设置。[`Server::machine`] 不由它改
    SetServer {
        server: Server,
    },
    /// 删一台主机（主机上的东西不动）：经它跳转的改成直接连，各个项目里它上面的仓库去掉
    RemoveServer {
        id: String,
    },
    /// 记下主机是哪台机器（[`Server::machine`]）。kuaid 连上时自己记；没有这台主机、已经认下是别的机器的不记
    SeenServer {
        id: String,
        machine: String,
        /// 它的主机编号（[`Server::codes`]）；旧版的没有
        #[serde(default)]
        codes: Vec<String>,
    },
    /// 换掉预设列表和「默认运行」。`presets` 为 None 是没改过，用内置的；内置预设的内容照程序表，
    /// 给的不算，漏了的补上（存成 [`crate::preset::stored`]）
    SetPresets {
        #[serde(default)]
        presets: Option<Vec<Preset>>,
        #[serde(default)]
        default: String,
    },
    /// 换掉 [`Store::look`] 的一部分；`fields` 只写和默认不一样的
    SetLook {
        part: crate::look::Part,
        #[serde(default)]
        fields: crate::ledger::Fields,
    },
    /// 加一台远程页的主机，或者按 id 换掉它的设置
    PutHost {
        host: Host,
    },
    /// 删远程页的主机
    RemoveHost {
        id: String,
    },
    /// 加分组，或者按 id 换掉。上级须是已有的、不在它下面的分组
    PutGroup {
        group: Group,
    },
    /// 删分组：它的子分组、主机移到它的上级（顶层的：子分组到顶层，主机变成未分组）
    RemoveGroup {
        id: String,
    },
    /// 加快捷命令，或者按 id 换掉
    PutSnippet {
        snippet: Snippet,
    },
    RemoveSnippet {
        id: String,
    },
    /// 加端口转发，或者按 id 换掉
    PutForward {
        forward: Forward,
    },
    RemoveForward {
        id: String,
    },
    /// 加密钥，或者按 id 换掉（私钥由 kuaid 另存）
    PutKey {
        key: Key,
    },
    /// 删密钥：选了它的主机、分组改成不选
    RemoveKey {
        id: String,
    },
    /// 记下主机上次连接的时刻（Unix 秒）。kuaid 连上时自己记；没有这台主机就不记
    TouchHost {
        id: String,
        at: u64,
    },
    /// 记下主机是什么系统（[`Host::system`]）。kuaid 连上时自己认；没有这台主机就不记
    SawSystem {
        id: String,
        system: String,
    },
    /// 手动选主机的系统标志（[`Host::mark`]）；空的是改回自动
    MarkHost {
        id: String,
        #[serde(default)]
        mark: String,
    },
    /// 记下一条路径试的结果（[`Store::routes`]）：从 `origin` 连 `host`，经 `via`（[`DIRECT`] 或机器
    /// 标识）。kuaid 连接时自己记；没有这台主机就不记
    RouteTried {
        host: String,
        origin: String,
        via: String,
        tried: RouteTry,
    },
    /// 给这台电脑起名字（[`Store::label`]）；空的是不要起的名字了
    SetLabel {
        #[serde(default)]
        label: String,
    },
    /// 换主机编号（[`Store::codes`]），原来的留作别名；空的是随机换一个
    SetCode {
        #[serde(default)]
        code: String,
    },
    /// 设代理（写法见 [`crate::proxy::Proxy::parse`]，存规整过的）；空的是不设
    SetProxy {
        #[serde(default)]
        proxy: String,
    },
    /// AI 干活时挡不挡这台电脑睡眠（[`Store::awake_off`] 的反面）
    SetAwake {
        on: bool,
    },
    /// 休不休眠闲置的对话会话（[`Store::sleep_off`] 的反面）；`after` 是闲置多少分钟后休眠，0 不改
    SetSleep {
        on: bool,
        #[serde(default)]
        after: u32,
    },
    /// 查不查订阅额度（[`Store::quota_off`] 的反面）；`every` 是隔多少分钟查一次，0 不改
    SetQuota {
        on: bool,
        #[serde(default)]
        every: u32,
    },
    /// 额度重置后替不替停下的会话继续（[`Store::go_on_off`] 的反面）
    SetGoOn {
        on: bool,
    },
    /// 自动更新官方插件（[`Store::plugin_auto_off`] 的反面）
    SetPluginAuto {
        on: bool,
    },
    /// 在不在通知区显示图标（[`Store::tray_off`] 的反面）
    SetTray {
        on: bool,
    },
    /// 仓库的工作树设置（[`Store::worktrees`]）；设成默认的就去掉
    SetWorktree {
        path: String,
        setup: WorktreeSetup,
    },
}

/// 名字最多多少个字：手机的标题只有一行
const LABEL_MAX: usize = 60;

/// 名单里的 `server` 自己报的名称。
fn said_name(replica: &crate::replica::Replica, server: &Server) -> Option<String> {
    let member = replica.members.get(server.machine.as_ref()?)?;
    Some(member.name.trim().to_string()).filter(|name| !name.is_empty())
}

fn ids(presets: &[Preset]) -> Vec<String> {
    presets.iter().map(|preset| preset.id.clone()).collect()
}

impl Store {
    /// 这台电脑（机器标识是 `machine`）叫什么：名单里自己那条的名称（在哪台改的都算）；没有的用起的名字，也没有是
    /// `computer`（计算机名）。
    pub fn name_on(&self, machine: Option<&str>, computer: String) -> String {
        let mine = (self.servers.iter())
            .find(|server| server.machine.is_some() && server.machine.as_deref() == machine);
        [mine.map_or("", |server| &server.name), &self.label]
            .into_iter()
            .find(|name| !name.is_empty())
            .map_or(computer, str::to_string)
    }
}

impl Store {
    /// 给各端的样子：自己（`machine`）那条另放（[`Store::own`]），没起名字的用它自己报的。
    pub fn lay_own(&mut self, machine: Option<&str>) {
        let mine =
            |server: &Server| server.machine.is_some() && server.machine.as_deref() == machine;
        if let Some(at) = self.servers.iter().position(mine) {
            self.own = Some(self.servers.remove(at));
        }
        for server in &mut self.servers {
            if server.name.is_empty() {
                server.name = said_name(&self.replica, server).unwrap_or_default();
            }
        }
    }

    /// 各端照 [`Self::lay_own`] 的样子改的，存之前改回来：填上去的名称不当成是起的；给这台电脑（机器标识是 `machine`）
    /// 起名字，名单里自己那条跟着改。
    pub fn unlaid(&self, op: Op, machine: Option<&str>) -> Vec<Op> {
        if let Op::SetLabel { label } = &op {
            let mine =
                |server: &&Server| server.machine.is_some() && server.machine.as_deref() == machine;
            let named = self.servers.iter().find(mine).map(|own| Op::SetServer {
                server: Server {
                    name: label.trim().chars().take(LABEL_MAX).collect(),
                    ..own.clone()
                },
            });
            return std::iter::once(op).chain(named).collect();
        }
        let mut server = match op {
            Op::SetServer { server } => server,
            Op::SetPresets {
                presets: Some(mut presets),
                default,
            } => {
                if let Some(me) = machine {
                    presets.iter_mut().for_each(|preset| preset.settle(me));
                }
                return vec![Op::SetPresets {
                    presets: Some(presets),
                    default,
                }];
            }
            op => return vec![op],
        };
        let kept = self.servers.iter().find(|one| one.id == server.id);
        if let Some(kept) = kept
            && kept.name.is_empty()
            && said_name(&self.replica, kept).as_ref() == Some(&server.name)
        {
            server.name.clear();
        }
        vec![Op::SetServer { server }]
    }

    /// 名单里现在用着编号 `code` 的主机。
    fn code_used(&self, code: &str) -> Option<&Server> {
        (self.servers.iter()).find(|server| server.codes.first().is_some_and(|used| used == code))
    }

    /// 编号是 `code` 的主机在名单里的 id；`Some(None)` 是这台电脑自己。现在用的优先，再看以前用过的。
    pub fn by_code(&self, code: &str) -> Option<Option<&str>> {
        let at = |codes: &[String]| codes.iter().position(|used| used == code);
        let mine = at(&self.codes).map(|at| (at.min(1), None));
        let theirs = (self.servers.iter())
            .filter(|server| !server.disabled)
            .filter_map(|server| Some((at(&server.codes)?.min(1), Some(server.id.as_str()))));
        (mine.into_iter().chain(theirs))
            .min_by_key(|(at, _)| *at)
            .map(|(_, id)| id)
    }
}

impl Op {
    /// Windows 上的写法：这台电脑上的仓库的路径换成反斜杠（别的电脑经 kuaid 发来的是正斜杠，
    /// 见 kuaid 的 `dirs::shown`），存下来和这台电脑上的 Kuai 自己加的是同一种写法。
    /// 别的服务器上的仓库原样不动。
    fn native(&self) -> Op {
        let fix = |path: &str| path.replace('/', "\\");
        let fix_ref = |repo: &RepoRef| match repo.server {
            None => RepoRef {
                path: fix(&repo.path),
                ..repo.clone()
            },
            Some(_) => repo.clone(),
        };
        match self {
            Op::AddRepo { path } => Op::AddRepo { path: fix(path) },
            Op::RemoveRepo { path } => Op::RemoveRepo { path: fix(path) },
            Op::RenameRepo { path, name } => Op::RenameRepo {
                path: fix(path),
                name: name.clone(),
            },
            Op::SetWorktree { path, setup } => Op::SetWorktree {
                path: fix(path),
                setup: setup.clone(),
            },
            Op::AddToWorkspace { id, repo } => Op::AddToWorkspace {
                id: id.clone(),
                repo: fix_ref(repo),
            },
            Op::RemoveFromWorkspace { id, repo } => Op::RemoveFromWorkspace {
                id: id.clone(),
                repo: fix_ref(repo),
            },
            Op::StartWorkspace { id, path } => Op::StartWorkspace {
                id: id.clone(),
                path: path.as_deref().map(fix),
            },
            Op::AboutInWorkspace { id, repo } => Op::AboutInWorkspace {
                id: id.clone(),
                repo: fix_ref(repo),
            },
            other => other.clone(),
        }
    }
}

/// 同一个仓库的几种写法认作一个：Windows 上不分大小写、两种斜杠都认，末尾的斜杠不算。别的系统上
/// 只认 `/`：反斜杠是文件名里合法的字。
pub fn same_path(a: &str, b: &str, windows: bool) -> bool {
    match windows {
        true => {
            let trim = |path: &str| path.trim_end_matches(['/', '\\']).to_string();
            crate::dir::windows_key(&trim(a)) == crate::dir::windows_key(&trim(b))
        }
        false => a.trim_end_matches('/') == b.trim_end_matches('/'),
    }
}

impl Server {
    /// 存之前规整一遍：名字、地址去掉首尾空白，空的选项当没填；缺 id、缺地址报错。
    pub fn checked(&self) -> Result<Server> {
        self.ruled(false)
    }

    /// 同 [`Self::checked`]；`blank`：地址可以空着（各台自己登记的那条，知道是哪台机器）。
    fn ruled(&self, blank: bool) -> Result<Server> {
        let text = |value: &Option<String>| {
            (value.as_deref().map(str::trim))
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        };
        let server = Server {
            id: self.id.trim().to_string(),
            name: self.name.trim().to_string(),
            destination: self.destination.trim().to_string(),
            identity_file: text(&self.identity_file),
            jump: text(&self.jump),
            machine: text(&self.machine),
            start_dir: text(&self.start_dir),
            ..self.clone()
        };
        if server.id.is_empty() {
            bail!(tr("主机 ID 为空"));
        }
        // id 写进 `sa>sb` 这样的路径里
        if server.id.contains(['>', '/', ' ']) {
            bail!(tr("主机 ID 无效"));
        }
        if let Some(reach) = &server.reach {
            if reach.plugin.trim().is_empty() || reach.id.trim().is_empty() {
                bail!(tr("接入方式无效"));
            }
            // 这几样是 ssh 的
            return Ok(Server {
                identity_file: None,
                password_auth: false,
                forward_agent: false,
                jump: None,
                ..server
            });
        }
        if server.destination.is_empty() {
            if !blank {
                bail!(tr("主机地址为空"));
            }
            return Ok(server);
        }
        // 命令行、别的客户端存进来的也照表单的规矩查（主机名里的 shell 元字符见 `plain_host`）
        if !crate::ssh::Target::well_formed(&server.destination) {
            bail!(tr("主机地址格式不正确"));
        }
        if server.jump.as_deref() == Some(server.id.as_str()) {
            bail!(
                "{}",
                tf!("主机 {name} 的跳板机设置有循环", name = server.name)
            );
        }
        Ok(server)
    }

    /// 别的主机给的这条能不能收：和表单同一个规矩，另外的地址也查。
    pub fn sound(&self) -> bool {
        let ok = |address: &String| crate::ssh::Target::well_formed(address);
        self.ruled(self.machine.is_some()).is_ok() && self.also.iter().all(ok)
    }
}

impl RepoRef {
    pub fn local(path: impl Into<String>) -> RepoRef {
        RepoRef {
            path: path.into(),
            ..RepoRef::default()
        }
    }

    fn same(&self, other: &RepoRef, windows: bool) -> bool {
        self.server == other.server
            && match self.server {
                // 这台电脑上的按这台的规矩比；别的服务器上的不知道是什么系统，原样比
                None => same_path(&self.path, &other.path, windows),
                Some(_) => self.path == other.path,
            }
    }
}

impl Store {
    /// 项目名字不能和别的（`except` 以外）重（去掉首尾空白比，和桌面一样）。空的不查。
    fn check_workspace_name(&self, except: Option<&str>, name: &str) -> Result<()> {
        let name = name.trim();
        let taken = (self.workspaces.iter())
            .filter(|w| Some(w.id.as_str()) != except)
            .any(|w| !name.is_empty() && w.name.trim() == name);
        if taken {
            bail!("{}", tf!("已有名为「{name}」的项目", name));
        }
        Ok(())
    }

    /// 依次执行这串动作，返回有没有改动（有就把版本号加一）。做不了的动作报错，
    /// 这时 `self` 不动。`windows`：这台电脑是不是 Windows（路径怎么比）。
    pub fn apply(&mut self, ops: &[Op], windows: bool) -> Result<bool> {
        let mut next = self.clone();
        for op in ops {
            let op = match windows {
                true => op.native(),
                false => op.clone(),
            };
            next.apply_one(&op, windows)?;
        }
        next.prune(windows);
        let changed = next != *self;
        if changed {
            next.version = self.version + 1;
            *self = next;
        }
        Ok(changed)
    }

    fn apply_one(&mut self, op: &Op, windows: bool) -> Result<()> {
        match op {
            Op::AddRepo { path } => self.add_repo(path, windows),
            Op::RemoveRepo { path } => {
                self.repos.retain(|p| !same_path(p, path, windows));
                let gone = RepoRef::local(path.clone());
                for workspace in &mut self.workspaces {
                    workspace.repos.retain(|r| !r.same(&gone, windows));
                }
            }
            Op::RenameRepo { path, name } => {
                let key = self.name_key(path, windows);
                match name
                    .as_deref()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                {
                    Some(name) => {
                        self.names.insert(key, name.to_string());
                    }
                    None => {
                        self.names.remove(&key);
                    }
                }
            }
            Op::AddWorkspace { id, name } => {
                if id.trim().is_empty() {
                    bail!(tr("项目 ID 为空"));
                }
                if self.workspaces.iter().any(|w| w.id == *id) {
                    bail!("{}", tf!("项目 {id} 已存在", id));
                }
                self.check_workspace_name(None, name)?;
                self.workspaces.push(Workspace {
                    id: id.clone(),
                    name: name.trim().to_string(),
                    ..Workspace::default()
                });
            }
            Op::RenameWorkspace { id, name } => {
                self.workspace_mut(id)?;
                self.check_workspace_name(Some(id), name)?;
                self.workspace_mut(id)?.name = name.trim().to_string();
            }
            Op::RemoveWorkspace { id } => {
                self.workspace_mut(id)?;
                self.workspaces.retain(|w| w.id != *id);
            }
            Op::AddToWorkspace { id, repo } => {
                if repo.server.is_none() && !repo.plain {
                    self.add_repo(&repo.path, windows);
                }
                let workspace = self.workspace_mut(id)?;
                match workspace.repos.iter_mut().find(|r| r.same(repo, windows)) {
                    Some(old) => old.plain = repo.plain,
                    None => workspace.repos.push(repo.clone()),
                }
            }
            Op::RemoveFromWorkspace { id, repo } => {
                self.workspace_mut(id)?
                    .repos
                    .retain(|r| !r.same(repo, windows));
            }
            Op::StartWorkspace { id, path } => {
                let path = path.as_deref().unwrap_or_default().trim();
                let other = (self.workspaces.iter()).find(|other| {
                    other.id != *id && !path.is_empty() && same_path(&other.start, path, windows)
                });
                if let Some(other) = other {
                    let (path, name) = (self.shown_name(path, windows), &other.name);
                    bail!("{}", tf!("{path} 已是项目「{name}」的起始目录", path, name));
                }
                let workspace = self.workspace_mut(id)?;
                workspace.start = match path.is_empty() {
                    true => String::new(),
                    false => (workspace.folder(path, windows))
                        .with_context(|| tf!("项目中没有 {path}", path))?
                        .path
                        .clone(),
                };
            }
            Op::AboutInWorkspace { id, repo } => {
                let workspace = self.workspace_mut(id)?;
                let at = workspace.repos.iter_mut().find(|r| r.same(repo, windows));
                let at = at.with_context(|| tf!("项目中没有 {path}", path = repo.path))?;
                // 说明里一个目录写一行
                at.about = repo.about.split_whitespace().collect::<Vec<_>>().join(" ");
            }
            Op::SetServers { servers } => {
                self.servers = servers.clone();
            }
            Op::AddServer { server } => {
                let server = server.checked()?;
                if self.server(&server.id).is_some() {
                    bail!("{}", tf!("主机 {id} 已存在", id = server.id));
                }
                let id = server.id.clone();
                self.servers.push(server);
                self.route(&id)?;
            }
            Op::SetServer { server } => {
                let id = server.id.trim();
                let at = (self.servers.iter()).position(|old| old.id == id);
                // 各端手里那份，自己那条单放着（[`Self::lay_own`]）
                let old = match at {
                    Some(at) => Some(&self.servers[at]),
                    None => self.own.as_ref().filter(|own| own.id == id),
                };
                // 本来就没有地址的（它自己登记的）照样空着，填了的不能清掉
                let blank = old.is_some_and(|old| old.destination.is_empty());
                let mut server = server.ruled(blank)?;
                let old = old.with_context(|| tf!("未找到主机 {id}", id = server.id))?;
                // 经 ssh 的认下了就不变，改了地址还是它（连上发现是别的机器的，见 [`Op::SeenServer`]）；容器这类换了就
                // 是另一个
                let moved = old.reach != server.reach;
                (server.machine, server.codes) = match moved {
                    true => (None, Vec::new()),
                    false => (old.machine.clone(), old.codes.clone()),
                };
                match at {
                    Some(at) => {
                        let id = server.id.clone();
                        self.servers[at] = server;
                        self.route(&id)?;
                    }
                    None => self.own = Some(server),
                }
            }
            Op::RemoveServer { id } => {
                self.servers.retain(|server| server.id != *id);
                for server in &mut self.servers {
                    if server.jump.as_deref() == Some(id) {
                        server.jump = None;
                    }
                }
            }
            Op::SeenServer { id, machine, codes } => {
                if let Some(server) = self.servers.iter_mut().find(|server| server.id == *id) {
                    // 认下的不变：这个地址现在是另一台机器，不是它换了标识
                    let known = server.machine.as_ref().is_some_and(|was| was != machine);
                    if known && server.reach.is_none() {
                        return Ok(());
                    }
                    server.machine = Some(machine.clone()).filter(|machine| !machine.is_empty());
                    // 别的主机给的：不合规矩的不收
                    server.codes = crate::session_no::kept(codes);
                }
            }
            Op::SetPresets { presets, default } => {
                use crate::preset;
                let before = preset::kept(self);
                // 主机自己照自己的插件算；各端先改着自己手里那份时，送来的已经是存的写法
                let list = (presets.clone()).unwrap_or_else(|| preset::builtins(""));
                self.presets = preset::stored("", &list, &before);
                let now = self.presets.clone();
                let now = now.unwrap_or_else(|| preset::builtins(""));
                self.preset_order = preset::order_of(&now, &before, &self.preset_order);
                if self.preset_order == ids(&preset::builtins("")) {
                    self.preset_order.clear();
                }
                self.preset_default = default.clone();
            }
            Op::SetLook { part, fields } => {
                if *part == Part::Power {
                    self.set_power(fields);
                }
                self.look.insert(part.id().to_string(), fields.clone());
            }
            Op::PutHost { host } => {
                if host.id.trim().is_empty() {
                    bail!(tr("主机 ID 为空"));
                }
                let mut host = host.clone();
                // 表单不带这两样：标志另外改，系统是 kuaid 认的，换了地址就不是原来那台了
                if let Some(old) = self.hosts.iter().find(|old| old.id == host.id) {
                    host.mark = old.mark.clone();
                    host.system = match old.destination == host.destination {
                        true => old.system.clone(),
                        false => String::new(),
                    };
                }
                let id = host.id.clone();
                put(&mut self.hosts, host, |h| h.id == id);
            }
            Op::RemoveHost { id } => self.hosts.retain(|host| host.id != *id),
            Op::PutGroup { group } => {
                if group.id.trim().is_empty() {
                    bail!(tr("分组 ID 为空"));
                }
                let mut group = group.clone();
                group.name = group.name.trim().to_string();
                if let Some(parent) = group.parent.as_deref() {
                    let tree = self.group_tree();
                    if tree.get(parent).is_none() {
                        bail!(tr("上级分组不存在"));
                    }
                    if tree.subtree(&group.id).contains(&parent) {
                        bail!(tr("上级分组不能是该分组或其子分组"));
                    }
                }
                let id = group.id.clone();
                put(&mut self.groups, group, |g| g.id == id);
            }
            Op::RemoveGroup { id } => {
                let parent = self.group(id).and_then(|group| group.parent.clone());
                self.groups.retain(|group| group.id != *id);
                for group in &mut self.groups {
                    if group.parent.as_deref() == Some(id) {
                        group.parent = parent.clone();
                    }
                }
                for host in &mut self.hosts {
                    if host.group.as_deref() == Some(id) {
                        host.group = parent.clone();
                    }
                }
            }
            Op::PutSnippet { snippet } => {
                if snippet.id.trim().is_empty() {
                    bail!(tr("快捷命令 ID 为空"));
                }
                put(&mut self.snippets, snippet.clone(), |s| s.id == snippet.id);
            }
            Op::PutForward { forward } => {
                if forward.id.trim().is_empty() {
                    bail!(tr("端口转发 ID 为空"));
                }
                if forward.port == 0 {
                    bail!(tr("端口须为 1～65535 的整数"));
                }
                let mut forward = forward.clone();
                forward.name = forward.name.trim().to_string();
                forward.target = match forward.kind {
                    ForwardKind::Dynamic => String::new(),
                    _ => {
                        forward_target(&forward.target).with_context(|| tr("目标须为 地址:端口"))?
                    }
                };
                // 远程转发监听在主机上，没有「这台电脑」一说；`client` 的开没开那边自己记
                forward.client &= forward.kind != ForwardKind::Remote;
                forward.on &= !forward.client;
                let id = forward.id.clone();
                put(&mut self.forwards, forward, |f| f.id == id);
            }
            Op::RemoveForward { id } => self.forwards.retain(|forward| forward.id != *id),
            Op::RemoveSnippet { id } => {
                self.snippets.retain(|snippet| snippet.id != *id);
                // 选它作「连接后运行」的主机跟着清空
                for host in &mut self.hosts {
                    if host.run.as_deref() == Some(id) {
                        host.run = None;
                    }
                }
            }
            Op::PutKey { key } => {
                if key.id.trim().is_empty() {
                    bail!(tr("密钥 ID 为空"));
                }
                let mut key = key.clone();
                key.name = key.name.trim().to_string();
                let id = key.id.clone();
                put(&mut self.keys, key, |k| k.id == id);
            }
            Op::RemoveKey { id } => {
                self.keys.retain(|key| key.id != *id);
                for host in &mut self.hosts {
                    if host.key.as_deref() == Some(id) {
                        host.key = None;
                    }
                }
                for group in &mut self.groups {
                    if group.key.as_deref() == Some(id) {
                        group.key = None;
                    }
                }
            }
            Op::TouchHost { id, at } => {
                if self.host(id).is_some() {
                    self.recent.insert(id.clone(), *at);
                }
            }
            Op::SawSystem { id, system } => {
                if let Some(host) = self.hosts.iter_mut().find(|host| host.id == *id) {
                    host.system = system.clone();
                }
            }
            Op::MarkHost { id, mark } => {
                if let Some(host) = self.hosts.iter_mut().find(|host| host.id == *id) {
                    host.mark = Some(mark.clone()).filter(|mark| !mark.is_empty());
                }
            }
            Op::RouteTried {
                host,
                origin,
                via,
                tried,
            } => {
                if self.host(host).is_some() && !origin.is_empty() && !via.is_empty() {
                    let tries = self.routes.entry(route_key(host, origin)).or_default();
                    tries.insert(via.clone(), tried.clone());
                }
            }
            Op::SetLabel { label } => {
                self.label = label.trim().chars().take(LABEL_MAX).collect();
                // 各端手里那份，自己那条单放着。清空了的叫什么由 kuaid 算
                if let Some(own) = &mut self.own {
                    own.name = self.label.clone();
                }
                if !self.called.is_empty() && !self.label.is_empty() {
                    self.called = self.label.clone();
                }
            }
            Op::SetCode { code } => {
                let code = match code.trim() {
                    "" => crate::session_no::random(|code| self.code_used(code).is_some()),
                    code => {
                        let code = crate::session_no::checked(code).map_err(anyhow::Error::msg)?;
                        if let Some(server) = self.code_used(&code) {
                            let name = &server.name;
                            bail!("{}", tf!("与主机 {name} 的编号重复", name = name));
                        }
                        code
                    }
                };
                self.codes.retain(|old| *old != code);
                self.codes.insert(0, code);
                self.codes.truncate(crate::session_no::KEPT + 1);
            }
            Op::SetProxy { proxy } => {
                self.proxy = match proxy.trim() {
                    "" => String::new(),
                    text => crate::proxy::Proxy::parse(text)?.url,
                };
            }
            Op::SetAwake { on } => self.awake_off = !*on,
            Op::SetTray { on } => self.tray_off = !*on,
            Op::SetGoOn { on } => {
                self.go_on_off = !*on;
                self.note_power();
            }
            Op::SetPluginAuto { on } => {
                self.plugin_auto_off = !*on;
                self.note_power();
            }
            Op::SetQuota { on, every } => {
                if *every > QUOTA_EVERY_MAX {
                    bail!(
                        "{}",
                        tf!("查询间隔须为 1～{max} 分钟", max = QUOTA_EVERY_MAX)
                    );
                }
                self.quota_off = !*on;
                if *every > 0 {
                    self.quota_every = *every;
                }
                self.note_power();
            }
            Op::SetSleep { on, after } => {
                if *after > SLEEP_AFTER_MAX {
                    bail!(
                        "{}",
                        tf!("闲置时长须为 1～{max} 分钟", max = SLEEP_AFTER_MAX)
                    );
                }
                self.sleep_off = !*on;
                if *after > 0 {
                    self.sleep_after = *after;
                }
                self.note_power();
            }
            Op::SetWorktree { path, setup } => {
                let key = (self.worktrees.keys())
                    .find(|key| same_path(key, path, windows))
                    .cloned()
                    .unwrap_or_else(|| path.clone());
                let setup = setup.tidy();
                match setup == WorktreeSetup::default() {
                    true => drop(self.worktrees.remove(&key)),
                    false => drop(self.worktrees.insert(key, setup)),
                }
            }
        }
        Ok(())
    }

    /// 仓库 `path` 的工作树设置；没设是默认。
    pub fn worktree_of(&self, path: &str, windows: bool) -> WorktreeSetup {
        (self.worktrees.iter())
            .find(|(key, _)| same_path(key, path, windows))
            .map(|(_, setup)| setup.clone())
            .unwrap_or_default()
    }

    /// 常驻进程照着做的几项（额度、休眠、自动更新插件）里和默认不一样的：各台主机共用。
    fn power(&self) -> Fields {
        let on = |off: bool| off.then(|| off.into());
        let minutes = |minutes: u32| (minutes > 0).then(|| minutes.into());
        let all = [
            ("sleep_off", on(self.sleep_off)),
            ("sleep_after", minutes(self.sleep_after)),
            ("quota_off", on(self.quota_off)),
            ("quota_every", minutes(self.quota_every)),
            ("go_on_off", on(self.go_on_off)),
            ("plugin_auto_off", on(self.plugin_auto_off)),
        ];
        (all.into_iter())
            .filter_map(|(name, value)| Some((name.to_string(), value?)))
            .collect()
    }

    fn set_power(&mut self, fields: &Fields) {
        let on = |name: &str| fields.get(name).and_then(Value::as_bool) == Some(true);
        let minutes = |name: &str| {
            let minutes = fields.get(name).and_then(Value::as_u64);
            minutes.map_or(0, |minutes| u32::try_from(minutes).unwrap_or(u32::MAX))
        };
        self.sleep_off = on("sleep_off");
        self.sleep_after = minutes("sleep_after").min(SLEEP_AFTER_MAX);
        self.quota_off = on("quota_off");
        self.quota_every = minutes("quota_every").min(QUOTA_EVERY_MAX);
        self.go_on_off = on("go_on_off");
        self.plugin_auto_off = on("plugin_auto_off");
    }

    /// 这几项改过了，或者升级以前就改过：记进共用的里面。
    pub fn note_power(&mut self) {
        let power = self.power();
        if !power.is_empty() || self.look.contains_key(Part::Power.id()) {
            self.look.insert(Part::Power.id().to_string(), power);
        }
    }

    /// AI 会话闲置多少分钟后休眠（没设是 [`SLEEP_AFTER`]）。
    pub fn sleep_minutes(&self) -> u32 {
        match self.sleep_after {
            0 => SLEEP_AFTER,
            minutes => minutes.min(SLEEP_AFTER_MAX),
        }
    }

    /// 隔多少分钟查一次订阅额度（没设是 [`QUOTA_EVERY`]）。
    pub fn quota_minutes(&self) -> u32 {
        match self.quota_every {
            0 => QUOTA_EVERY,
            minutes => minutes.min(QUOTA_EVERY_MAX),
        }
    }

    /// 设了的代理；没设、写法不对（手改过文件）是 None。
    pub fn proxy(&self) -> Option<crate::proxy::Proxy> {
        match self.proxy.is_empty() {
            true => None,
            false => crate::proxy::Proxy::parse(&self.proxy).ok(),
        }
    }

    fn add_repo(&mut self, path: &str, windows: bool) {
        if !path.trim().is_empty() && !self.repos.iter().any(|p| same_path(p, path, windows)) {
            self.repos.push(path.to_string());
        }
    }

    /// 起的名字记在哪个键下：已经有同一个仓库的另一种写法就用它。
    fn name_key(&self, path: &str, windows: bool) -> String {
        self.names
            .keys()
            .find(|key| same_path(key, path, windows))
            .cloned()
            .unwrap_or_else(|| path.to_string())
    }

    fn workspace_mut(&mut self, id: &str) -> Result<&mut Workspace> {
        self.workspaces
            .iter_mut()
            .find(|w| w.id == id)
            .with_context(|| tf!("项目 {id} 不存在", id))
    }

    /// 仓库起的名字；没起是 None。
    pub fn name_of(&self, path: &str, windows: bool) -> Option<&str> {
        self.names
            .iter()
            .find(|(key, _)| same_path(key, path, windows))
            .map(|(_, name)| name.as_str())
    }

    /// 仓库在列表里写的：起的名字，没起的是目录名。
    pub fn shown_name(&self, path: &str, windows: bool) -> String {
        let last = || {
            let path = path.trim_end_matches(['/', '\\']);
            path.rsplit(['/', '\\']).next().unwrap_or(path)
        };
        (self.name_of(path, windows))
            .unwrap_or_else(last)
            .to_string()
    }

    /// 这台电脑的仓库列表里有没有这个仓库。
    pub fn has_repo(&self, path: &str, windows: bool) -> bool {
        self.listed(path, windows).is_some()
    }

    /// 列表里这个仓库的写法（Windows 上大小写、斜杠不同也认作同一个）；不在列表里是 None。
    pub fn listed(&self, path: &str, windows: bool) -> Option<&str> {
        self.repos
            .iter()
            .find(|p| same_path(p, path, windows))
            .map(String::as_str)
    }

    /// 名单里（含自己那条）是机器 `machine` 的。
    pub fn server_of(&self, machine: &str) -> Option<&Server> {
        let is = |server: &&Server| server.machine.as_deref() == Some(machine);
        (self.servers.iter())
            .find(is)
            .filter(|_| !machine.is_empty())
    }

    /// 管理的主机 `id`；插件列出来的也算。
    pub fn server(&self, id: &str) -> Option<&Server> {
        self.every_server().find(|server| server.id == id)
    }

    /// 管理的主机：自己加的，后面是插件列出来的。
    pub fn every_server(&self) -> impl Iterator<Item = &Server> {
        let found = self.found.iter().flat_map(|one| &one.servers);
        self.servers.iter().chain(found)
    }

    /// 连这台电脑配置的服务器 `id`：它的配置，和要依次经过的跳板机（从直接连的那台起，见
    /// [`Server::jump`]）。没有这台服务器、跳板机不在了或者绕成了圈，报错。
    pub fn route(&self, id: &str) -> Result<(&Server, Vec<&Server>)> {
        let target = self
            .server(id)
            .with_context(|| tf!("未找到主机 {id}", id))?;
        let mut route: Vec<&Server> = Vec::new();
        let mut at = target;
        while let Some(jump) = at.jump.as_deref() {
            let next = self
                .server(jump)
                .with_context(|| tf!("未找到主机 {id}", id = jump))?;
            if next.id == target.id || route.iter().any(|seen| seen.id == next.id) {
                bail!(
                    "{}",
                    tf!("主机 {name} 的跳板机设置有循环", name = target.name)
                );
            }
            if next.reach.is_some() {
                bail!(tf!(
                    "主机 {name} 不经 SSH 连接，不能用作跳板机",
                    name = next.name
                ));
            }
            route.push(next);
            at = next;
        }
        route.reverse();
        if !route.is_empty() {
            for server in route.iter().chain([&target]) {
                plain_route_host(&server.name, &server.destination)?;
            }
        }
        Ok((target, route))
    }

    /// 远程页的主机 `id`；插件列出来的也算。
    pub fn host(&self, id: &str) -> Option<&Host> {
        let mut found = self.found.iter().flat_map(|one| &one.hosts);
        (self.hosts.iter().find(|host| host.id == id)).or_else(|| found.find(|host| host.id == id))
    }

    /// 远程页的各台主机，插件列出来的在后面。
    pub fn every_host(&self) -> impl Iterator<Item = &Host> {
        (self.hosts.iter()).chain(self.found.iter().flat_map(|one| &one.hosts))
    }

    /// 主机 `id` 是哪个来源列出来的；自己加的是 None。
    pub fn found_by(&self, id: &str) -> Option<&Found> {
        (self.found.iter()).find(|one| {
            one.hosts.iter().any(|host| host.id == id)
                || one.servers.iter().any(|server| server.id == id)
        })
    }

    /// 远程页的主机 `id` 上次连接的时刻（Unix 秒）；插件列出来的也算。
    pub fn recent_of(&self, id: &str) -> Option<u64> {
        let listed = || self.found.iter().find_map(|one| one.recent.get(id));
        self.recent.get(id).or_else(listed).copied()
    }

    /// 插件列出来的主机不在存着的名单里：改它、删它、拿它当跳板机、经它转发端口、把它上面的仓库加进
    /// 项目都存不下来。这个动作是其中一样的，回说明。
    pub fn refuses(&self, op: &Op) -> Option<String> {
        let named = |id: &str| {
            let one = self.found_by(id)?;
            let host = (one.hosts.iter()).find(|host| host.id == id);
            let server = (one.servers.iter()).find(|server| server.id == id);
            host.map(|host| host.name.as_str())
                .or_else(|| server.map(|server| server.name.as_str()))
        };
        let fixed = |id: &str| {
            let name = named(id)?;
            Some(tf!(
                "「{name}」由插件列出，不能修改。请另存为自己的主机。",
                name
            ))
        };
        let jump = |id: &Option<String>| {
            let name = named(id.as_deref()?)?;
            Some(tf!(
                "「{name}」由插件列出，不能用作跳板机。请先另存为自己的主机。",
                name
            ))
        };
        match op {
            Op::PutHost { host } => fixed(&host.id).or_else(|| jump(&host.jump)),
            Op::RemoveHost { id } | Op::RemoveServer { id } => fixed(id),
            Op::PutGroup { group } => jump(&group.jump),
            Op::SetServer { server } => fixed(&server.id),
            Op::PutForward { forward } => {
                let name = named(&forward.host)?;
                Some(tf!(
                    "「{name}」由插件列出，不能经它转发端口。请先另存为自己的主机。",
                    name
                ))
            }
            Op::AddToWorkspace { repo, .. } => {
                let name = named(repo.server.as_deref()?)?;
                Some(tf!(
                    "「{name}」由插件列出，不能将其仓库添加到项目。请先另存为自己的主机。",
                    name
                ))
            }
            _ => None,
        }
    }

    pub fn group(&self, id: &str) -> Option<&Group> {
        self.groups.iter().find(|group| group.id == id)
    }

    pub fn group_tree(&self) -> GroupTree<'_> {
        GroupTree(&self.groups)
    }

    /// 远程页的主机 `id` 连接时实际用的设置：没填的用户名、密钥、跳板机、连接路径用它分组的默认值，
    /// 分组没填的逐级沿用上级（跳板机就是它自己时不用）。密钥都没选的照 ssh 自己的。
    pub fn resolved(&self, id: &str) -> Option<Host> {
        self.host(id).cloned().map(|host| self.resolve(host))
    }

    /// 同 [`Self::resolved`]，`host` 不一定存着。
    pub fn resolve(&self, mut host: Host) -> Host {
        // 插件连的只有跳板机这一样，用不用看它支不支持
        if host.connect.is_some() {
            host.route = None;
            host.key = None;
            if let (None, Some(group)) = (&host.jump, &host.group) {
                let jump = self.group_tree().value(group, GroupField::Jump);
                host.jump = jump.map(|(jump, _)| jump.to_string());
            }
            host.jump = host.jump.filter(|jump| *jump != host.id);
            return host;
        }
        let Some(group) = host.group.clone() else {
            host.route = host.route.filter(|route| route != AUTO);
            return host;
        };
        let tree = self.group_tree();
        let value = |field| {
            tree.value(&group, field)
                .map(|(value, _)| value.to_string())
        };
        if let Some(user) = value(GroupField::User) {
            host.destination = crate::ssh::with_user(&host.destination, &user);
        }
        if host.key.is_none() && !host.password_auth {
            host.key = value(GroupField::Key);
        }
        if host.jump.is_none() {
            host.jump = value(GroupField::Jump).filter(|jump| *jump != host.id);
        }
        if host.route.is_none() {
            host.route = value(GroupField::Route);
        }
        host.route = host.route.filter(|route| route != AUTO);
        host
    }

    /// 从机器 `origin` 连主机 `host`：各条路径试过的结果（[`DIRECT`] 或机器标识）。
    pub fn route_tries(&self, host: &str, origin: &str) -> Option<&BTreeMap<String, RouteTry>> {
        self.routes.get(&route_key(host, origin))
    }

    /// 从机器 `origin` 连主机 `host` 上次连通走的路径（[`DIRECT`] 或机器标识）。
    pub fn last_route(&self, host: &str, origin: &str) -> Option<&str> {
        let tries = self.route_tries(host, origin)?;
        (tries.iter())
            .filter(|(_, tried)| tried.ok)
            .max_by_key(|(_, tried)| tried.at)
            .map(|(via, _)| via.as_str())
    }

    /// 从机器 `origin` 连主机 `host` 现在走哪条：固定的路径（[`DIRECT`] 或机器标识，没固定是 None），
    /// 经的那台（机器标识：固定的，没固定的是上次连通的；直连、经 `origin` 自己是 None）。
    pub fn route_now(&self, host: &str, origin: Option<&str>) -> (Option<String>, Option<String>) {
        let pin = self.resolved(host).and_then(|host| host.route);
        let route = match &pin {
            Some(pin) => Some(pin.as_str()),
            None => origin.and_then(|origin| self.last_route(host, origin)),
        };
        let via = route.filter(|route| *route != DIRECT && Some(*route) != origin);
        let via = via.map(str::to_string);
        (pin, via)
    }

    /// 机器标识对应的名称：名单里的主机、同步里记着的；都没有是 None。
    pub fn machine_name(&self, machine: &str) -> Option<String> {
        (self.servers.iter())
            .find(|server| server.machine.as_deref() == Some(machine))
            .map(|server| server.name.clone())
            .or_else(|| (self.replica.members.get(machine)).map(|member| member.name.clone()))
            .filter(|name| !name.is_empty())
    }

    /// 密钥 `id`。
    pub fn key(&self, id: &str) -> Option<&Key> {
        self.keys.iter().find(|key| key.id == id)
    }

    /// 连远程页的主机 `id`：它的设置（见 [`Store::resolved`]），和要依次经过的跳板机（从直接连的
    /// 那台起，见 [`Host::jump`]）。没有这台主机、跳板机不在了或者绕成了圈、它或跳板机不用 SSH，报错。
    pub fn host_route(&self, id: &str) -> Result<(Host, Vec<Host>)> {
        let target = self
            .resolved(id)
            .with_context(|| tf!("未找到主机 {id}", id))?;
        if target.connect.is_some() {
            bail!(tf!(
                "主机 {name} 不使用 SSH 连接，不支持此操作",
                name = target.name
            ));
        }
        let mut route: Vec<Host> = Vec::new();
        let mut jump = target.jump.clone();
        while let Some(id) = jump {
            let next = self
                .resolved(&id)
                .with_context(|| tf!("未找到主机 {id}", id))?;
            if next.id == target.id || route.iter().any(|seen| seen.id == next.id) {
                bail!(
                    "{}",
                    tf!("主机 {name} 的跳板机设置有循环", name = target.name)
                );
            }
            if next.connect.is_some() {
                bail!(tf!(
                    "主机 {name} 不经 SSH 连接，不能用作跳板机",
                    name = next.name
                ));
            }
            jump = next.jump.clone();
            route.push(next);
        }
        route.reverse();
        if !route.is_empty() {
            for host in route.iter().chain([&target]) {
                plain_route_host(&host.name, &host.destination)?;
            }
        }
        Ok((target, route))
    }

    /// 主机 `from` 能不能把文件直接传给 `to`（SFTP 直传）：两台在同一内网（`to` 的跳板机就是 `from`，
    /// 或者两台经同一台跳板机），`to` 用密钥登录。
    pub fn direct_pair(&self, from: &str, to: &str) -> bool {
        let (Some(source), Some(target)) = (self.resolved(from), self.resolved(to)) else {
            return false;
        };
        if from == to || target.password_auth || target.key.is_none() {
            return false;
        }
        // 地址写的是跳板机自己（127.0.0.1、localhost）：只有跳板机连得到
        let host = crate::ssh::Target::parse(&target.destination).host;
        let own = host.eq_ignore_ascii_case("localhost")
            || (host.parse::<std::net::IpAddr>()).is_ok_and(|ip| ip.is_loopback());
        match (&source.jump, &target.jump) {
            (_, Some(jump)) if jump == from => true,
            (Some(a), Some(b)) => a == b && !own,
            _ => false,
        }
    }

    /// 删掉远程页的主机 `id` 以后连接路线会变的其他主机：选它当跳板机的，包括经分组的默认跳板机、
    /// 经别的跳板机间接经过它的（删了以后改为直接连接）。删除前的确认里列出来。
    pub fn rerouted_without(&self, id: &str) -> Vec<&Host> {
        let mut after = self.clone();
        let _ = after.apply(&[Op::RemoveHost { id: id.to_string() }], false);
        let hops = |store: &Store, host: &str| {
            let (_, route) = match store.resolved(host)? {
                // 插件连的：经的那台自己怎么到
                one if one.connect.is_some() => store.host_route(&one.jump?).ok()?,
                _ => store.host_route(host).ok()?,
            };
            Some(route.into_iter().map(|hop| hop.id).collect::<Vec<_>>())
        };
        (self.hosts.iter())
            .filter(|host| host.id != id && hops(self, &host.id) != hops(&after, &host.id))
            .collect()
    }

    /// 理一遍：项目里指向已经不在的服务器的目录去掉，起始目录不在里面了的当没选；远程页的主机不在了，它的端口转发、上次连接
    /// 的时刻不留，选它当跳板机的主机、分组改为直接连接；上级不在了的分组改到顶层，绕成圈的断开；
    /// 起的名字只留还用得着的（列表里的仓库、它们目录下面的子仓库、项目里的）。
    pub(crate) fn prune(&mut self, windows: bool) {
        let servers = &self.servers;
        for workspace in &mut self.workspaces {
            workspace.repos.retain(|r| match &r.server {
                None => true,
                Some(id) => servers.iter().any(|s| s.id == *id),
            });
            if !workspace.start.is_empty() && workspace.folder(&workspace.start, windows).is_none()
            {
                workspace.start.clear();
            }
        }
        let ids: std::collections::BTreeSet<String> =
            self.hosts.iter().map(|host| host.id.clone()).collect();
        self.recent.retain(|id, _| ids.contains(id));
        self.routes.retain(|key, _| {
            let host = key.rsplit_once('@').map_or(key.as_str(), |(host, _)| host);
            ids.contains(host)
        });
        self.forwards.retain(|forward| ids.contains(&forward.host));
        let lost = |jump: &Option<String>| jump.as_ref().is_some_and(|id| !ids.contains(id));
        for group in &mut self.groups {
            if lost(&group.jump) {
                group.jump = None;
            }
        }
        for host in &mut self.hosts {
            if lost(&host.jump) {
                host.jump = None;
            }
        }
        let keys: std::collections::BTreeSet<&str> =
            self.keys.iter().map(|key| key.id.as_str()).collect();
        let no_key = |key: &Option<String>| key.as_deref().is_some_and(|id| !keys.contains(id));
        for host in &mut self.hosts {
            if no_key(&host.key) {
                host.key = None;
            }
        }
        for group in &mut self.groups {
            if no_key(&group.key) {
                group.key = None;
            }
        }
        self.prune_group_parents();
        let repos = &self.repos;
        let workspaces = &self.workspaces;
        let inside = |path: &str| {
            repos.iter().any(|repo| {
                let root = repo.trim_end_matches(['/', '\\']);
                let path = path.replace('\\', "/");
                let root = root.replace('\\', "/");
                let (path, root) = match windows {
                    true => (path.to_lowercase(), root.to_lowercase()),
                    false => (path, root),
                };
                path == root
                    || path
                        .strip_prefix(&root)
                        .is_some_and(|rest| rest.starts_with('/'))
            })
        };
        let in_workspace = |path: &str| {
            workspaces
                .iter()
                .flat_map(|w| &w.repos)
                .any(|r| r.server.is_none() && same_path(&r.path, path, windows))
        };
        self.names
            .retain(|path, name| !name.trim().is_empty() && (inside(path) || in_workspace(path)));
    }

    /// 上级不在了的分组改到顶层；绕成圈的（手改了状态文件）在圈上先存的那个分组处断开。
    fn prune_group_parents(&mut self) {
        let ids: std::collections::BTreeSet<String> =
            self.groups.iter().map(|group| group.id.clone()).collect();
        for group in &mut self.groups {
            if group
                .parent
                .as_ref()
                .is_some_and(|parent| !ids.contains(parent))
            {
                group.parent = None;
            }
        }
        for at in 0..self.groups.len() {
            let start = self.groups[at].id.clone();
            let mut seen = std::collections::BTreeSet::new();
            let mut next = self.groups[at].parent.clone();
            while let Some(id) = next {
                if id == start {
                    self.groups[at].parent = None;
                    break;
                }
                if !seen.insert(id.clone()) {
                    break;
                }
                next = self.group(&id).and_then(|group| group.parent.clone());
            }
        }
    }
}

/// 经跳板机连接时，链上的主机名会进 `ProxyCommand` 交给 shell 执行（见 [`crate::hop`]）：不是
/// [`crate::ssh::Target::plain_host`] 的不连。名单可能是别的客户端、旧版本、导入写进来的，表单的
/// 校验管不到。
fn plain_route_host(name: &str, destination: &str) -> Result<()> {
    if !crate::ssh::Target::plain_host(&crate::ssh::Target::parse(destination).host) {
        bail!("{}", tf!("主机 {name} 的地址格式无效", name));
    }
    Ok(())
}

/// 按 `same` 找到就换掉，没有就加在末尾。
fn put<T>(list: &mut Vec<T>, item: T, same: impl Fn(&T) -> bool) {
    match list.iter_mut().find(|old| same(old)) {
        Some(old) => *old = item,
        None => list.push(item),
    }
}

/// 状态文件放在哪：用户的配置目录（和 Kuai 的设置文件同一个目录）。
/// Windows 是 `%APPDATA%\kuai\`；设了 `FR_KUAID_HOME`（测试时不碰在用的那一套）就放在它下面。
/// Linux 是 `$XDG_CONFIG_HOME/kuai/`，没设就是 `~/.config/kuai/`。
pub fn path() -> PathBuf {
    dir().join(FILE)
}

/// 放状态文件的目录（任务文件也在这里，见 [`crate::tasks::path`]）。
pub fn dir() -> PathBuf {
    let env = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    if let Some(home) = env("FR_KUAID_HOME") {
        return PathBuf::from(home).join("kuai");
    }
    if cfg!(windows) {
        return match env("APPDATA") {
            Some(appdata) => PathBuf::from(appdata).join("kuai"),
            None => PathBuf::from(crate::dir::home())
                .join("AppData")
                .join("Roaming")
                .join("kuai"),
        };
    }
    match env("XDG_CONFIG_HOME") {
        Some(config) => PathBuf::from(config).join("kuai"),
        None => PathBuf::from(crate::dir::home())
            .join(".config")
            .join("kuai"),
    }
}

/// 读状态文件，只读、不动磁盘。没有就是空的；读不了、坏了（写到一半断电）拿上一份顶着，也没有
/// 就是空的。坏的那份由下一次修改（[`update_with`]，持着跨进程的锁）改名留着：这里不持锁，
/// 改名可能挪走别的进程刚换上的好文件。
pub fn load(path: &Path) -> Store {
    match read(path) {
        Ok(Some(store)) => return store,
        Ok(None) => {}
        Err(err) => eprintln!("{:#}", err.error()),
    }
    let backup = path.with_file_name(BACKUP);
    read(&backup).ok().flatten().unwrap_or_default()
}

/// 同 [`load`]，读不了、坏了的报错，不拿上一份顶：少了的会被当成删了的时候用。
pub fn load_strict(path: &Path) -> Result<Store> {
    match read(path) {
        Ok(found) => Ok(found.unwrap_or_default()),
        Err(Unreadable::Io(err) | Unreadable::Broken(err)) => Err(err),
    }
}

/// 改之前读，持着跨进程的锁调。读不了（不是没有，也不是内容坏了）报错、这次不改：拿上一份改了
/// 再存，会把这次没读到的内容永远冲掉。内容坏了：改名留着，从上一份接着改；上一份读不了也报错。
fn load_locked(path: &Path) -> Result<Store> {
    let backup = || match read(&path.with_file_name(BACKUP)) {
        Ok(found) => Ok(found.unwrap_or_default()),
        Err(Unreadable::Broken(err)) => {
            eprintln!("{err:#}");
            Ok(Store::default())
        }
        Err(Unreadable::Io(err)) => Err(err),
    };
    match read(path) {
        Ok(Some(store)) => Ok(store),
        Ok(None) => backup(),
        Err(Unreadable::Io(err)) => Err(err),
        Err(Unreadable::Broken(err)) => {
            eprintln!("{err:#}");
            let kept = path.with_extension("json.broken");
            std::fs::rename(path, &kept)
                .with_context(|| tf!("无法写入 {path}", path = kept.display()))?;
            backup()
        }
    }
}

/// 读文件出的错：读不了（可能是一时的，不能当成坏了处置），还是内容坏了。
enum Unreadable {
    Io(anyhow::Error),
    Broken(anyhow::Error),
}

impl Unreadable {
    fn error(&self) -> &anyhow::Error {
        match self {
            Unreadable::Io(err) | Unreadable::Broken(err) => err,
        }
    }
}

fn read(path: &Path) -> std::result::Result<Option<Store>, Unreadable> {
    // 照字节读：混进了不是 UTF-8 的字节也是内容坏了，不是读不了
    let text = match std::fs::read(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            let err =
                anyhow::Error::new(err).context(tf!("无法读取 {path}", path = path.display()));
            return Err(Unreadable::Io(err));
        }
    };
    serde_json::from_slice(&text).map(Some).map_err(|err| {
        Unreadable::Broken(
            anyhow::Error::new(err).context(tf!("{path} 格式错误", path = path.display())),
        )
    })
}

/// [`update`] 的结果。
pub struct Updated {
    /// 改之前，从文件读出来的
    pub before: Store,
    pub after: Store,
    pub changed: bool,
}

/// 在跨进程的锁里改状态文件：读最新的、执行改动、有变化就存回去。kuaid 和连不上 kuaid 时直接
/// 写文件的 Kuai 都走这里：原来 kuaid 拿第一次读到、一直留在内存里的那份当底子，Kuai 直接写进去的
/// 改动会被它下一次保存盖掉。
pub fn update(path: &Path, ops: &[Op], windows: bool) -> Result<Updated> {
    update_with(path, windows, |_| Ok(ops.to_vec()))
}

/// 同 [`update`]，改动由 `plan` 看着锁里读到的最新那份来定（它和文件之间不会被别处插进一次改动）；
/// `plan` 报错就整串不做（例如修订号对不上）。
pub fn update_with(
    path: &Path,
    windows: bool,
    plan: impl FnOnce(&Store) -> Result<Vec<Op>>,
) -> Result<Updated> {
    let _lock = lock(path)?;
    let before = load_locked(path)?;
    let mut after = before.clone();
    let changed = after.apply(&plan(&before)?, windows)?;
    if changed {
        let me = machine_id(path).unwrap_or_default();
        crate::replica::stamp(&before, &mut after, &me, now_ms());
        save(path, &after)?;
    }
    Ok(Updated {
        before,
        after,
        changed,
    })
}

/// 在跨进程的锁里改状态文件，改法由 `change` 直接动手（合并别的主机传来的一份，见 kuaid 的 `replica`）。
/// 它返回 Err 就不存；`change` 说没改就不存。
pub fn update_raw(path: &Path, change: impl FnOnce(&mut Store) -> Result<bool>) -> Result<Updated> {
    let _lock = lock(path)?;
    let before = load_locked(path)?;
    let mut after = before.clone();
    let changed = change(&mut after)? && after != before;
    if changed {
        after.version = before.version + 1;
        save(path, &after)?;
    }
    Ok(Updated {
        before,
        after,
        changed,
    })
}

/// 现在（Unix 毫秒）。
pub fn now_ms() -> u64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

/// 状态文件旁边的锁文件，拿到独占锁才返回；返回的文件关掉时锁就放了。
fn lock(path: &Path) -> Result<std::fs::File> {
    let dir = path.parent().context(tr("状态文件的路径无效"))?;
    std::fs::create_dir_all(dir).with_context(|| tf!("无法创建 {path}", path = dir.display()))?;
    let lock = path.with_extension("json.lock");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock)
        .with_context(|| tf!("无法写入 {path}", path = lock.display()))?;
    file.lock()
        .with_context(|| tf!("无法写入 {path}", path = lock.display()))?;
    Ok(file)
}

/// 写状态文件：先写临时文件再改名，原来那份留作上一份。
pub fn save(path: &Path, store: &Store) -> Result<()> {
    let dir = path.parent().context(tr("状态文件的路径无效"))?;
    std::fs::create_dir_all(dir).with_context(|| tf!("无法创建 {path}", path = dir.display()))?;
    let text = serde_json::to_string_pretty(store)?;
    replace_private(path, text.as_bytes(), &path.with_file_name(BACKUP))
}

/// 整份换掉 `path`（状态、任务文件）：先写临时文件再改名，原来那份拷成 `backup`。里面可能有代理的
/// 密码、带令牌的预设命令：Linux 上三份都只有自己能读（0600，同存密码的文件）。Windows 上在用户
/// 自己的配置目录里。
pub(crate) fn replace_private(path: &Path, text: &[u8], backup: &Path) -> Result<()> {
    let temp = path.with_extension("json.tmp");
    write_private(&temp, text).with_context(|| tf!("无法写入 {path}", path = temp.display()))?;
    if path.exists() && std::fs::copy(path, backup).is_ok() {
        let _ = private_mode(backup);
    }
    std::fs::rename(&temp, path).with_context(|| tf!("无法写入 {path}", path = path.display()))
}

fn write_private(path: &Path, text: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    // 早先留下的临时文件权限可能宽：建的时候给的权限只对新文件作数
    private_mode(path)?;
    file.write_all(text)?;
    // 落了盘再改名：不然断电以后，改了名的那份可能是空的
    file.sync_all()
}

fn private_mode(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// 这台电脑的标识：32 个十六进制字符，第一次用时随机生成，存在状态文件旁边，之后一直是它。
/// 准确说是「这个用户的这一套状态」：同一台电脑上的别的用户、设了 `FR_KUAID_HOME` 的测试是另一个。
/// kuaid 握手时报出来（[`crate::protocol::Hello::machine`]），连上它的 Kuai 记进自己的服务器配置
/// （[`Server::machine`]），别的电脑据此认出同一台电脑。`store` 是状态文件的路径（平时是 [`path`]）。
pub fn machine_id(store: &Path) -> Result<String> {
    use std::io::Write as _;
    let dir = store.parent().context(tr("状态文件的路径无效"))?;
    let file = dir.join(MACHINE_FILE);
    // 几个进程同时第一次用（Kuai 和 kuaid 一起启动）时只有一个建得成，别的读它写下的；
    // 刚建好、还没写完时读到的是空的或者半截，等一下再读
    for _ in 0..25 {
        match std::fs::read_to_string(&file) {
            Ok(text) if is_machine_id(text.trim()) => return Ok(text.trim().to_string()),
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir_all(dir)
                    .with_context(|| tf!("无法创建 {path}", path = dir.display()))?;
                let id = new_machine_id();
                let created = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&file);
                match created {
                    Ok(mut created) => {
                        created
                            .write_all(id.as_bytes())
                            .with_context(|| tf!("无法写入 {path}", path = file.display()))?;
                        return Ok(id);
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(err) => {
                        return Err(err)
                            .with_context(|| tf!("无法写入 {path}", path = file.display()));
                    }
                }
            }
            Err(err) => {
                return Err(err).with_context(|| tf!("无法读取 {path}", path = file.display()));
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // 一直不对：被改坏了，或者建它的进程没写完就没了
    replace_machine_id(&file)
}

/// 换一个新的标识写进去（先写临时文件再改名），返回写下的。
fn replace_machine_id(file: &Path) -> Result<String> {
    let id = new_machine_id();
    let temp = file.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&temp, &id).with_context(|| tf!("无法写入 {path}", path = temp.display()))?;
    std::fs::rename(&temp, file).with_context(|| tf!("无法写入 {path}", path = file.display()))?;
    Ok(id)
}

/// 一个新的机器标识：128 位随机数。随机数取自标准库给哈希表用的随机种子（向操作系统要的，
/// 每用一次换一个），不为它另外引一个库。
pub fn new_machine_id() -> String {
    use std::hash::{BuildHasher as _, RandomState};
    let seed = (std::process::id(), web_time::SystemTime::now());
    let high = RandomState::new().hash_one(seed);
    let low = RandomState::new().hash_one((seed, high));
    format!("{high:016x}{low:016x}")
}

fn is_machine_id(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 删掉跳板机_经分组默认值和间接经过它的都算改了路线() {
        let host = |id: &str, jump: Option<&str>, group: Option<&str>| Host {
            id: id.into(),
            name: id.into(),
            destination: format!("{id}.example.com"),
            jump: jump.map(str::to_string),
            group: group.map(str::to_string),
            ..Host::default()
        };
        let store = Store {
            hosts: vec![
                host("bastion", None, None),
                host("a", None, Some("g")),
                host("b", Some("a"), None),
                host("c", None, None),
            ],
            groups: vec![Group {
                id: "g".into(),
                name: "g".into(),
                jump: Some("bastion".into()),
                ..Group::default()
            }],
            ..Store::default()
        };
        let names = |hosts: Vec<&Host>| {
            hosts
                .into_iter()
                .map(|host| host.id.clone())
                .collect::<Vec<_>>()
        };
        // a 经分组的默认跳板机，b 经 a 间接经过它；c 不受影响
        assert_eq!(names(store.rerouted_without("bastion")), ["a", "b"]);
        assert_eq!(names(store.rerouted_without("a")), ["b"]);
        assert!(store.rerouted_without("c").is_empty());
    }

    #[test]
    fn 不经_ssh_的主机_不用地址_不能当跳板机() {
        let reach = Reach {
            plugin: "docker-reach".into(),
            id: "docker".into(),
            values: [
                ("container".to_string(), "web".into()),
                ("start".to_string(), true.into()),
                ("user".to_string(), " ".into()),
            ]
            .into(),
        };
        assert_eq!(
            (reach.kind().as_str(), reach.shown().as_str()),
            ("docker-reach/docker", "web")
        );
        let server = |id: &str| Server {
            id: id.into(),
            name: id.into(),
            ..Server::default()
        };
        let mut store = Store::default();
        let mut set = |server: Server| store.apply(&[Op::AddServer { server }], false);
        assert!(set(server("a")).is_err(), "没有地址");
        let inside = Server {
            reach: Some(reach.clone()),
            password_auth: true,
            identity_file: Some("k".into()),
            ..server("a")
        };
        set(inside.clone()).unwrap();
        let nameless = Reach {
            id: " ".into(),
            ..reach.clone()
        };
        let bad = Server {
            reach: Some(nameless),
            ..server("b")
        };
        assert!(set(bad).is_err());
        let through = Server {
            destination: "u@in".into(),
            jump: Some("a".into()),
            ..server("c")
        };
        let err = set(through).unwrap_err().to_string();
        assert!(err.contains("不能用作跳板机"), "{err}");
        // ssh 的那几样不留
        let kept = store.server("a").unwrap();
        assert_eq!((kept.password_auth, &kept.identity_file), (false, &None));

        // 插件列出来的也找得到，不能改、不能删
        store.found = vec![Found {
            id: "docker-reach/containers".into(),
            servers: vec![Server {
                id: "docker-reach.containers.db".into(),
                ..inside
            }],
            ..Found::default()
        }];
        let listed = "docker-reach.containers.db";
        assert!(store.server(listed).is_some());
        assert_eq!(store.every_server().count(), 2);
        assert_eq!(
            store.found_by(listed).unwrap().id,
            "docker-reach/containers"
        );
        let gone = Op::RemoveServer { id: listed.into() };
        assert!(store.refuses(&gone).unwrap().contains("「a」"));
        let own = Op::RemoveServer { id: "a".into() };
        assert_eq!(store.refuses(&own), None);
        // 上面的仓库加不进项目
        let put = |server: Option<&str>| Op::AddToWorkspace {
            id: "w".into(),
            repo: RepoRef {
                server: server.map(str::to_string),
                path: "/srv/a".into(),
                ..RepoRef::default()
            },
        };
        assert!(store.refuses(&put(Some(listed))).is_some());
        assert!(store.refuses(&put(Some("a"))).is_none() && store.refuses(&put(None)).is_none());
    }

    #[test]
    fn 插件列出来的主机_不能当跳板机和转发端口_上次连接照记() {
        let host = |id: &str, jump: Option<&str>| Host {
            id: id.into(),
            name: id.to_uppercase(),
            destination: format!("root@{id}"),
            jump: jump.map(str::to_string),
            ..Host::default()
        };
        let mut store = Store {
            hosts: vec![host("own", None)],
            recent: [("own".to_string(), 5)].into(),
            ..Store::default()
        };
        store.found = vec![Found {
            id: "ts/main".into(),
            hosts: vec![host("ts.main.a", None)],
            recent: [("ts.main.a".to_string(), 7)].into(),
            ..Found::default()
        }];
        let put = |jump: &str| Op::PutHost {
            host: host("new", Some(jump)),
        };
        let said = store.refuses(&put("ts.main.a")).unwrap();
        assert!(
            said.contains("TS.MAIN.A") && said.contains("跳板机"),
            "{said}"
        );
        assert_eq!(store.refuses(&put("own")), None);
        let group = |jump: &str| Op::PutGroup {
            group: Group {
                id: "g".into(),
                name: "g".into(),
                jump: Some(jump.into()),
                ..Group::default()
            },
        };
        assert!(store.refuses(&group("ts.main.a")).is_some());
        assert_eq!(store.refuses(&group("own")), None);
        let forward = |host: &str| Op::PutForward {
            forward: Forward {
                host: host.into(),
                ..Forward::default()
            },
        };
        assert!(store.refuses(&forward("ts.main.a")).is_some());
        assert_eq!(store.refuses(&forward("own")), None);
        assert_eq!(store.recent_of("own"), Some(5));
        assert_eq!(store.recent_of("ts.main.a"), Some(7));
        assert_eq!(store.recent_of("ts.main.b"), None);
    }

    #[test]
    fn 仓库路径_linux_上末尾的反斜杠是名字的一部分() {
        assert!(same_path("/srv/a/", "/srv/a", false));
        assert!(!same_path("/srv/a\\", "/srv/a", false));
        assert!(same_path("C:\\Src\\A\\", "c:/src/a", true));
        let mut store = Store::default();
        let add = |path: &str| Op::AddRepo { path: path.into() };
        store
            .apply(&[add("/srv/a"), add("/srv/a\\")], false)
            .unwrap();
        assert_eq!(store.repos, ["/srv/a", "/srv/a\\"]);
        store
            .apply(
                &[Op::RemoveRepo {
                    path: "/srv/a\\".into(),
                }],
                false,
            )
            .unwrap();
        assert_eq!(store.repos, ["/srv/a"]);
    }

    #[test]
    fn ai_工作时不睡眠_默认开_关了才写进文件() {
        let mut store = Store::default();
        assert!(!store.awake_off);
        let json = |store: &Store| serde_json::to_string(store).unwrap();
        assert!(!json(&store).contains("awake_off"));
        store.apply(&[Op::SetAwake { on: false }], false).unwrap();
        assert!(store.awake_off);
        assert!(json(&store).contains("\"awake_off\":true"));
        store.apply(&[Op::SetAwake { on: true }], false).unwrap();
        assert!(!store.awake_off);
    }

    #[test]
    fn 额度的开关和间隔_没设的是默认() {
        let mut store = Store::default();
        assert!(!store.quota_off);
        assert_eq!(store.quota_minutes(), QUOTA_EVERY);
        let set = |on, every| Op::SetQuota { on, every };
        store.apply(&[set(true, 30)], false).unwrap();
        assert_eq!(store.quota_minutes(), 30);
        // 只切开关的不动间隔
        store.apply(&[set(false, 0)], false).unwrap();
        assert!(store.quota_off);
        assert_eq!(store.quota_minutes(), 30);
        assert!(
            store
                .apply(&[set(true, QUOTA_EVERY_MAX + 1)], false)
                .is_err()
        );
        assert_eq!(every_text(5), "每 5 分钟");
        assert_eq!(every_text(60), "每 1 小时");
    }

    #[test]
    fn 这台电脑叫什么_起的名字_名单里自己那条_计算机名() {
        let mut store = Store::default();
        let name = |store: &Store| store.name_on(Some("m1"), "PC-1".into());
        assert_eq!(name(&store), "PC-1");
        store.servers = vec![Server {
            id: "s1".into(),
            name: "工作站".into(),
            machine: Some("m1".into()),
            ..Server::default()
        }];
        assert_eq!(name(&store), "工作站");
        // 标识还不知道的不乱认
        assert_eq!(store.name_on(None, "PC-1".into()), "PC-1");
        let label = |label: &str| Op::SetLabel {
            label: label.into(),
        };
        // 名单里自己那条跟着改，别处看到的也是它
        let set = |store: &mut Store, text: &str| {
            let ops = store.unlaid(label(text), Some("m1"));
            store.apply(&ops, false).unwrap();
        };
        set(&mut store, "  书房  ");
        assert_eq!(
            (name(&store).as_str(), store.servers[0].name.as_str()),
            ("书房", "书房")
        );
        // 在别处又改了的
        store.servers[0].name = "工作站".into();
        assert_eq!(name(&store), "工作站");
        set(&mut store, &"长".repeat(100));
        assert_eq!(store.label.chars().count(), LABEL_MAX);
        assert_eq!(store.servers[0].name, store.label);
        set(&mut store, " ");
        assert_eq!(name(&store), "PC-1");
        store.servers.clear();
        set(&mut store, "书房");
        assert_eq!(name(&store), "书房");
    }

    #[test]
    fn 各端手里的名单_改自己那条和存的一样() {
        let server = |id: &str, name: &str| Server {
            id: id.into(),
            name: name.into(),
            destination: format!("dev@{id}"),
            machine: Some(id.into()),
            ..Server::default()
        };
        let mut kept = Store {
            servers: vec![server("m1", "工作站"), server("m2", "服务器")],
            ..Store::default()
        };
        let laid = |kept: &Store| {
            let mut store = kept.clone();
            store.called = store.name_on(Some("m1"), "PC-1".into());
            store.lay_own(Some("m1"));
            store
        };
        let mut shown = laid(&kept);
        let mut own = shown.own.clone().unwrap();
        (own.name, own.destination) = ("书房".into(), "dev@example.com:2222".into());
        own.also = vec!["dev@m1".into()];
        let label = "书房".into();
        let ops = [Op::SetLabel { label }, Op::SetServer { server: own }];
        shown.apply(&ops, false).unwrap();
        let stored: Vec<Op> = (ops.iter())
            .flat_map(|op| kept.unlaid(op.clone(), Some("m1")))
            .collect();
        kept.apply(&stored, false).unwrap();
        assert_eq!(kept.servers[0].destination, "dev@example.com:2222");
        let now = laid(&kept);
        assert_eq!(
            (&shown.servers, &shown.own, &shown.called),
            (&now.servers, &now.own, &now.called)
        );
        // 不在名单里的照样不认
        let server = server("m3", "没有的");
        assert!(shown.apply(&[Op::SetServer { server }], false).is_err());
    }

    #[test]
    fn 额度和休眠_改了就记进共用的_别处改的照着换() {
        let mut store = Store::default();
        store.note_power();
        assert!(store.look.is_empty());
        let ops = [
            Op::SetSleep {
                on: true,
                after: 60,
            },
            Op::SetQuota {
                on: false,
                every: 0,
            },
        ];
        store.apply(&ops, false).unwrap();
        let fields = store.look["power"].clone();
        assert_eq!(fields.len(), 2);

        let mut other = Store::default();
        let part = Part::Power;
        other.apply(&[Op::SetLook { part, fields }], false).unwrap();
        assert_eq!((other.sleep_minutes(), other.quota_off), (60, true));
        // 改回默认的也传过去
        let fields = Fields::new();
        other.apply(&[Op::SetLook { part, fields }], false).unwrap();
        assert_eq!(other.sleep_after, 0);
        assert!(!other.quota_off && other.look.contains_key("power"));
    }

    #[test]
    fn 主机编号_改了旧的还认_和名单里的重复不让用_照编号找主机() {
        let mut store = Store::default();
        let set = |code: &str| Op::SetCode { code: code.into() };
        store.apply(&[set("")], false).unwrap();
        let random = store.codes[0].clone();
        assert_eq!(random.len(), 4);
        store.apply(&[set(" Desk ")], false).unwrap();
        assert_eq!(store.codes, ["desk".to_string(), random.clone()]);
        // 换回以前用过的：不重复记
        store.apply(&[set(&random)], false).unwrap();
        assert_eq!(store.codes, [random.clone(), "desk".to_string()]);

        let server = Server {
            id: "s1".into(),
            name: "DEV2".into(),
            destination: "me@dev2".into(),
            ..Server::default()
        };
        let seen = |codes: &[&str]| Op::SeenServer {
            id: "s1".into(),
            machine: "m1".into(),
            codes: codes.iter().map(|code| code.to_string()).collect(),
        };
        let ops = [Op::AddServer { server }, seen(&["dev2", "Not ok", "old"])];
        store.apply(&ops, false).unwrap();
        assert_eq!(store.servers[0].codes, ["dev2", "old"]);
        assert!(store.apply(&[set("dev2")], false).is_err());
        // 别处以前用过的可以用：现在用的优先
        store.apply(&[set("old")], false).unwrap();
        assert_eq!(store.by_code("old"), Some(None));
        assert_eq!(store.by_code("desk"), Some(None));
        assert_eq!(store.by_code("dev2"), Some(Some("s1")));
        assert_eq!(store.by_code("none"), None);
        // 换了地址，还是那台
        let mut moved = store.servers[0].clone();
        moved.destination = "me@other".into();
        store
            .apply(&[Op::SetServer { server: moved }], false)
            .unwrap();
        assert_eq!(store.servers[0].codes, ["dev2", "old"]);
    }

    #[test]
    fn 休眠闲置的对话会话_默认开_6_小时() {
        let mut store = Store::default();
        assert!(!store.sleep_off);
        assert_eq!(store.sleep_minutes(), SLEEP_AFTER);
        let json = |store: &Store| serde_json::to_string(store).unwrap();
        assert!(!json(&store).contains("sleep"));
        let set = |on, after| Op::SetSleep { on, after };
        store.apply(&[set(true, 60)], false).unwrap();
        assert_eq!(store.sleep_minutes(), 60);
        // 只关开关：时长不变
        store.apply(&[set(false, 0)], false).unwrap();
        assert!(store.sleep_off);
        assert_eq!(store.sleep_minutes(), 60);
        assert!(json(&store).contains("\"sleep_off\":true"));
        assert!(
            store
                .apply(&[set(true, SLEEP_AFTER_MAX + 1)], false)
                .is_err()
        );
        // 旧版的状态文件没有这两项
        let old: Store = serde_json::from_str("{}").unwrap();
        assert!(!old.sleep_off);
        assert_eq!(old.sleep_minutes(), SLEEP_AFTER);
        assert_eq!(sleep_text(30), "30 分钟");
        assert_eq!(sleep_text(60), "1 小时");
        assert_eq!(sleep_text(90), "90 分钟");
        assert_eq!(sleep_text(120), "2 小时");
    }

    #[test]
    fn 改状态文件时以文件里最新的为底() {
        let dir = std::env::temp_dir().join(format!("fr-store-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join(FILE);
        let add = |path: &str| Op::AddRepo { path: path.into() };
        let first = update(&path, &[add("/a")], false).unwrap();
        assert!(first.changed);
        assert_eq!(first.after.repos, ["/a"]);
        // 别的进程（连不上 kuaid 的 Kuai）直接改了文件
        let mut other = load(&path);
        other.repos.push("/x".into());
        save(&path, &other).unwrap();
        // 接着改的这一边以文件里的为底，不拿自己记着的旧的盖掉
        let next = update(&path, &[add("/y")], false).unwrap();
        assert_eq!(next.before.repos, ["/a", "/x"], "改之前的是文件里的");
        assert_eq!(next.after.repos, ["/a", "/x", "/y"]);
        assert_eq!(load(&path), next.after);
        // 没有变化：不写
        let same = update(&path, &[add("/a")], false).unwrap();
        assert!(!same.changed);
        assert_eq!(same.after, next.after);
        // 几个线程同时改：一个都不丢
        let threads: Vec<_> = (0..8)
            .map(|n| {
                let path = path.clone();
                std::thread::spawn(move || update(&path, &[add(&format!("/t{n}"))], false).unwrap())
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(load(&path).repos.len(), 3 + 8);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn add_workspace(id: &str, name: &str) -> Op {
        Op::AddWorkspace {
            id: id.into(),
            name: name.into(),
        }
    }

    fn put(id: &str, repo: RepoRef) -> Op {
        Op::AddToWorkspace {
            id: id.into(),
            repo,
        }
    }

    #[test]
    fn 改动依次执行_有改动才加版本号() {
        let mut store = Store::default();
        let ops = [
            add_workspace("w1", " 交付 "),
            put("w1", RepoRef::local("/data/wms")),
            Op::AddRepo {
                path: "/data/web".into(),
            },
        ];
        assert!(store.apply(&ops, false).unwrap());
        assert_eq!(store.version, 1);
        assert_eq!(store.workspaces[0].name, "交付");
        // 放进项目的本机仓库也进了列表
        assert_eq!(store.repos, ["/data/wms", "/data/web"]);
        // 再做一遍：什么都没变，版本号不动
        assert!(!store.apply(&ops[1..], false).unwrap());
        assert_eq!(store.version, 1);
    }

    #[test]
    fn 预设_整份换掉_内置的只存显示和位置() {
        let preset = |id: &str, name: &str, command: &str| Preset {
            id: id.into(),
            name: name.into(),
            command: command.into(),
            resume: String::new(),
            icon: "play".into(),
            hue: None,
            span: Default::default(),
            shown: true,
            lack: None,
            places: Vec::new(),
            menu_only: false,
            background: false,
            program: String::new(),
            home: String::new(),
            runner: None,
        };
        let set = |presets: Option<Vec<Preset>>, default: &str| Op::SetPresets {
            presets,
            default: default.into(),
        };
        let mut store = Store::default();
        // 只改「默认运行」；给的和内置的一样：不存列表
        let all = crate::preset::builtins("");
        assert!(
            store
                .apply(&[set(Some(all.clone()), "claude")], false)
                .unwrap()
        );
        assert_eq!((store.presets.as_ref(), store.version), (None, 1));
        assert_eq!(store.preset_default, "claude");
        // 加一个自己的、关掉一个内置的：内置的只存 id 和「显示」，内容不存
        let mut list = all.clone();
        list[1].shown = false;
        list.push(preset("custom-1", "开发服务器", "npm run dev"));
        store
            .apply(&[set(Some(list.clone()), "claude")], false)
            .unwrap();
        let saved = store.presets.clone().unwrap();
        assert_eq!(saved.len(), all.len() + 1);
        assert!(
            saved[..all.len()]
                .iter()
                .all(|p| p.command.is_empty() && p.name.is_empty())
        );
        assert!(!saved[1].shown && saved[0].shown);
        assert_eq!(saved.last().unwrap().command, "npm run dev");
        assert_eq!(crate::preset::resolved("", &store), list);
        // 只给自己加的那个（内置的漏了）、内置的内容乱写：内置的补上，内容照程序表
        let mut wrong = all[0].clone();
        wrong.command = "rm -rf /".into();
        let custom = preset("custom-1", "开发服务器", "pnpm dev");
        (store.apply(&[set(Some(vec![custom.clone(), wrong]), "")], false)).unwrap();
        let now = crate::preset::resolved("", &store);
        assert_eq!(now.len(), all.len() + 1);
        assert_eq!(now[0], custom);
        assert_eq!(now[1], all[0]);
        assert!(now[2..].iter().all(|p| p.shown), "补上的照常显示");
        // 没列出来的（带来它的插件停用着）不管给的是哪一份都留着
        store.presets.get_or_insert_default().push(Preset {
            command: String::new(),
            ..preset("gone/one", "", "")
        });
        store.apply(&[set(None, "gone/one")], false).unwrap();
        let kept = store.presets.clone().unwrap();
        assert!(kept.iter().any(|preset| preset.id == "gone/one"));
        assert_eq!(crate::preset::resolved("", &store), all);
        store.presets = Some(all.clone());
        // 换回 None 是恢复成内置的
        assert!(store.apply(&[set(None, "")], false).unwrap());
        assert_eq!((store.presets, store.preset_default.as_str()), (None, ""));
        assert_eq!(
            serde_json::from_str::<Op>(r#"{"op":"set_presets"}"#).unwrap(),
            Op::SetPresets {
                presets: None,
                default: String::new(),
            }
        );
    }

    #[test]
    fn 有一个做不了_整串都不算() {
        let mut store = Store::default();
        store.apply(&[add_workspace("w1", "a")], false).unwrap();
        let before = store.clone();
        let ops = [
            Op::AddRepo {
                path: "/data/x".into(),
            },
            put("没有这个", RepoRef::local("/data/x")),
        ];
        assert!(store.apply(&ops, false).is_err());
        assert_eq!(store, before);
        // 项目的 id 重了也不行
        assert!(store.apply(&[add_workspace("w1", "b")], false).is_err());
    }

    #[test]
    fn windows_上同一个仓库的几种写法认作一个() {
        let mut store = Store::default();
        store
            .apply(
                &[
                    add_workspace("w", "a"),
                    put("w", RepoRef::local(r"C:\Users\me\Repo")),
                    put("w", RepoRef::local("c:/users/me/repo/")),
                    Op::RenameRepo {
                        path: "C:/Users/me/Repo".into(),
                        name: Some("仓库".into()),
                    },
                ],
                true,
            )
            .unwrap();
        assert_eq!(store.repos, [r"C:\Users\me\Repo"]);
        assert_eq!(store.workspaces[0].repos.len(), 1);
        assert_eq!(store.name_of(r"C:\users\me\repo", true), Some("仓库"));
        // 别的电脑经 kuaid 加的是正斜杠：存成反斜杠，和这台自己加的一样
        let ops = [put("w", RepoRef::local("D:/work/x"))];
        store.apply(&ops, true).unwrap();
        assert_eq!(store.repos[1], r"D:\work\x");
        assert_eq!(store.workspaces[0].repos[1].path, r"D:\work\x");
        // Linux 上大小写不同就是两个仓库
        let mut linux = Store::default();
        let ops = [
            Op::AddRepo { path: "/a".into() },
            Op::AddRepo { path: "/A".into() },
        ];
        linux.apply(&ops, false).unwrap();
        assert_eq!(linux.repos.len(), 2);
    }

    #[test]
    fn 去掉仓库_各个项目里的也去掉_起的名字也不留() {
        let mut store = Store::default();
        let wms = RepoRef::local("/data/wms");
        store
            .apply(
                &[
                    add_workspace("w1", "a"),
                    add_workspace("w2", "b"),
                    put("w1", wms.clone()),
                    put("w2", wms.clone()),
                    Op::RenameRepo {
                        path: "/data/wms".into(),
                        name: Some("WMS".into()),
                    },
                    // 子仓库起的名字跟着列表里的仓库留着
                    Op::RenameRepo {
                        path: "/data/wms/plugins/a".into(),
                        name: Some("插件 A".into()),
                    },
                ],
                false,
            )
            .unwrap();
        assert_eq!(store.names.len(), 2);
        store
            .apply(
                &[Op::RemoveRepo {
                    path: "/data/wms".into(),
                }],
                false,
            )
            .unwrap();
        assert!(store.repos.is_empty());
        assert!(store.workspaces.iter().all(|w| w.repos.is_empty()));
        assert!(store.names.is_empty());
        // 起的名字清空就是不要了
        store
            .apply(
                &[
                    Op::AddRepo { path: "/r".into() },
                    Op::RenameRepo {
                        path: "/r".into(),
                        name: Some("R".into()),
                    },
                    Op::RenameRepo {
                        path: "/r".into(),
                        name: Some("  ".into()),
                    },
                ],
                false,
            )
            .unwrap();
        assert!(store.names.is_empty());
    }

    #[test]
    fn 服务器不在了_项目里它上面的仓库跟着去掉() {
        let server = |id: &str| Server {
            id: id.into(),
            name: id.into(),
            destination: format!("root@{id}"),
            ..Server::default()
        };
        let on = |id: &str| RepoRef {
            server: Some(id.into()),
            path: "/data/x".into(),
            ..RepoRef::default()
        };
        let mut store = Store::default();
        store
            .apply(
                &[
                    Op::SetServers {
                        servers: vec![server("s91"), server("s15")],
                    },
                    add_workspace("w", "a"),
                    put("w", on("s91")),
                    put("w", on("s15")),
                ],
                false,
            )
            .unwrap();
        // 别的服务器上的仓库不进这台电脑的列表
        assert!(store.repos.is_empty());
        store
            .apply(
                &[Op::SetServers {
                    servers: vec![server("s15")],
                }],
                false,
            )
            .unwrap();
        assert_eq!(store.workspaces[0].repos, [on("s15")]);
    }

    #[test]
    fn 主机_加_改_删_一台一台来() {
        let server = |id: &str, jump: Option<&str>| Server {
            id: id.into(),
            name: format!(" {id} "),
            destination: format!(" root@{id} "),
            jump: jump.map(str::to_string),
            identity_file: Some("  ".into()),
            ..Server::default()
        };
        let add = |server: Server| Op::AddServer { server };
        let mut store = Store::default();
        store
            .apply(
                &[add(server("s49", None)), add(server("s15", Some("s49")))],
                false,
            )
            .unwrap();
        // 存之前规整过
        assert_eq!(store.servers[0].name, "s49");
        assert_eq!(store.servers[0].destination, "root@s49");
        assert_eq!(store.servers[0].identity_file, None);
        // 重了的 id、不在的跳板机、缺地址、id 里有路径用的字符：整串不算
        let before = store.clone();
        assert!(store.apply(&[add(server("s15", None))], false).is_err());
        assert!(
            store
                .apply(&[add(server("s91", Some("没有")))], false)
                .is_err()
        );
        let blank = Server {
            destination: " ".into(),
            ..server("s91", None)
        };
        assert!(store.apply(&[add(blank.clone())], false).is_err());
        // 说了是哪台机器的也要有地址：没有地址的只有各台自己登记的那条
        let machine = Some("m91".to_string());
        let blank = Server { machine, ..blank };
        assert!(store.apply(&[add(blank)], false).is_err());
        assert!(store.apply(&[add(server("a>b", None))], false).is_err());
        assert!(store.apply(&[add(server("", None))], false).is_err());
        assert_eq!(store, before);

        // 是哪台机器由 kuaid 连上时记；改设置时不由客户端说，认下了就不变
        let seen = |id: &str, machine: &str| Op::SeenServer {
            codes: Vec::new(),
            id: id.into(),
            machine: machine.into(),
        };
        store
            .apply(&[seen("s15", "m15"), seen("没有", "m0")], false)
            .unwrap();
        assert_eq!(store.server("s15").unwrap().machine.as_deref(), Some("m15"));
        let renamed = Server {
            name: "十五".into(),
            machine: Some("客户端说的".into()),
            disabled: true,
            manual_connect: true,
            start_dir: Some(" /data ".into()),
            ..server("s15", Some("s49"))
        };
        store
            .apply(&[Op::SetServer { server: renamed }], false)
            .unwrap();
        let got = store.server("s15").unwrap();
        assert_eq!(got.machine.as_deref(), Some("m15"));
        assert_eq!(
            (got.name.as_str(), got.disabled, got.manual_connect),
            ("十五", true, true)
        );
        assert_eq!(got.start_dir.as_deref(), Some("/data"));
        let moved = Server {
            destination: "root@other".into(),
            ..server("s15", Some("s49"))
        };
        store
            .apply(&[Op::SetServer { server: moved }], false)
            .unwrap();
        assert_eq!(store.server("s15").unwrap().machine.as_deref(), Some("m15"));
        assert!(!store.apply(&[seen("s15", "m16")], false).unwrap());
        assert_eq!(store.server("s15").unwrap().machine.as_deref(), Some("m15"));
        // 自己登记的没有地址：改别的设置照样空着；填过的不能清掉
        let own = Server {
            destination: String::new(),
            machine: Some("m92".into()),
            ..server("m92", None)
        };
        store.servers.push(own.clone());
        let set = |server: Server| Op::SetServer { server };
        let off = Server {
            disabled: true,
            ..own
        };
        store.apply(&[set(off.clone())], false).unwrap();
        assert!(store.server("m92").unwrap().disabled);
        store.apply(&[set(server("m92", None))], false).unwrap();
        assert!(store.apply(&[set(off)], false).is_err());
        store.servers.pop();
        // 没有的改不了；绕成圈的不让改
        assert!(
            store
                .apply(
                    &[Op::SetServer {
                        server: server("s91", None)
                    }],
                    false
                )
                .is_err()
        );
        assert!(
            store
                .apply(
                    &[Op::SetServer {
                        server: server("s49", Some("s15"))
                    }],
                    false
                )
                .is_err()
        );
        assert!(
            store
                .apply(
                    &[Op::SetServer {
                        server: server("s49", Some("s49"))
                    }],
                    false
                )
                .is_err()
        );

        // 删跳板机：经它连的改成直接连，项目里它上面的仓库去掉
        let on = |id: &str| RepoRef {
            server: Some(id.into()),
            path: "/data/x".into(),
            ..RepoRef::default()
        };
        store
            .apply(
                &[
                    add_workspace("w", "a"),
                    put("w", on("s49")),
                    put("w", on("s15")),
                ],
                false,
            )
            .unwrap();
        store
            .apply(&[Op::RemoveServer { id: "s49".into() }], false)
            .unwrap();
        assert!(store.server("s49").is_none());
        assert_eq!(store.server("s15").unwrap().jump, None);
        assert_eq!(store.workspaces[0].repos, [on("s15")]);
        // 没有的再删一次：没有改动，版本号不动
        let version = store.version;
        assert!(
            !store
                .apply(&[Op::RemoveServer { id: "s49".into() }], false)
                .unwrap()
        );
        assert_eq!(store.version, version);
    }

    #[test]
    fn 主机新加的几项_默认的不写进文件() {
        let server = Server {
            id: "s1".into(),
            name: "B".into(),
            destination: "root@host-b".into(),
            ..Server::default()
        };
        let text = serde_json::to_string(&server).unwrap();
        assert_eq!(
            text,
            r#"{"id":"s1","name":"B","destination":"root@host-b"}"#
        );
        let full = Server {
            start_dir: Some("/data".into()),
            manual_connect: true,
            disabled: true,
            ..server
        };
        let text = serde_json::to_string(&full).unwrap();
        assert_eq!(serde_json::from_str::<Server>(&text).unwrap(), full);
    }

    #[test]
    fn 跳板机按配置串起来_从直接连的那台起() {
        let server = |id: &str, jump: Option<&str>| Server {
            id: id.into(),
            name: id.into(),
            destination: format!("root@{id}"),
            jump: jump.map(str::to_string),
            ..Server::default()
        };
        let mut store = Store {
            servers: vec![
                server("s91", Some("s15")),
                server("s15", Some("s49")),
                server("s49", None),
            ],
            ..Store::default()
        };
        let (target, route) = store.route("s91").unwrap();
        assert_eq!(target.id, "s91");
        let ids: Vec<&str> = route.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["s49", "s15"]);
        assert!(store.route("s49").unwrap().1.is_empty());
        assert!(store.route("没有").is_err());
        // 绕成圈、跳板机不在了：报错，不死循环
        store.servers[2].jump = Some("s91".into());
        assert!(store.route("s91").is_err());
        store.servers[2].jump = Some("不在了".into());
        assert!(store.route("s91").is_err());
        // 链上的主机名有 shell 元字符：不连（经跳板机时会被 ProxyCommand 当命令执行）；直接连的不进 shell
        store.servers[2].jump = None;
        store.servers[0].destination = "root@s91;calc".into();
        assert!(store.route("s91").is_err());
        store.servers[0].jump = None;
        assert!(store.route("s91").is_ok());
        // 存的时候就不收
        assert!(store.servers[0].checked().is_err());
    }

    #[test]
    fn 写进文件再读回来_坏了读上一份() {
        let dir = std::env::temp_dir().join(format!("fr-store-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join(FILE);
        assert_eq!(load(&path), Store::default(), "没有文件就是空的");
        let mut store = Store::default();
        store
            .apply(
                &[
                    add_workspace("w", "工作"),
                    Op::AddRepo { path: "/a".into() },
                ],
                false,
            )
            .unwrap();
        save(&path, &store).unwrap();
        assert_eq!(load(&path), store);
        let first = store.clone();
        store
            .apply(&[Op::AddRepo { path: "/b".into() }], false)
            .unwrap();
        save(&path, &store).unwrap();
        // 写坏了：只读的拿上一份顶着、不动磁盘；下一次修改（持着锁）把坏的那份改名留着，从上一份接着改
        std::fs::write(&path, "{ 写到一半").unwrap();
        assert_eq!(load(&path), first);
        assert!(!path.with_extension("json.broken").exists());
        let next = update(&path, &[Op::AddRepo { path: "/c".into() }], false).unwrap();
        assert_eq!(next.before, first);
        assert!(path.with_extension("json.broken").exists());
        assert_eq!(load(&path).repos, ["/a", "/c"]);
        // 混进了不是 UTF-8 的字节，也是坏了
        let (last, mut bytes) = (load(&path), std::fs::read(&path).unwrap());
        bytes.splice(20..22, [0xff, 0xfe]);
        std::fs::write(&path, bytes).unwrap();
        update(&path, &[Op::AddRepo { path: "/e".into() }], false).unwrap();
        assert_eq!(load(&path).repos.last().unwrap(), "/e");
        save(&path, &last).unwrap();
        save(&path, &last).unwrap();
        save(&path.with_file_name(BACKUP), &first).unwrap();
        // 读不了（这里拿目录顶着）：修改报错、什么都不写；只读的拿上一份顶着
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(update(&path, &[Op::AddRepo { path: "/d".into() }], false).is_err());
        assert!(path.is_dir());
        assert_eq!(load(&path), first);
        std::fs::remove_dir(&path).unwrap();
        // 旧版本不认得的字段不影响读
        std::fs::write(&path, r#"{"version":3,"repos":["/x"],"以后加的":1}"#).unwrap();
        assert_eq!(load(&path).repos, ["/x"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn 状态文件和备份只有自己能读() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("fr-store-mode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE);
        // 旧版写的、权限宽的那份
        std::fs::write(&path, "{}").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::write(path.with_extension("json.tmp"), "").unwrap();
        save(&path, &Store::default()).unwrap();
        for file in [path.clone(), path.with_file_name(BACKUP)] {
            let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{}", file.display());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn 机器标识_第一次生成_之后一直是它_同时要的拿到同一个() {
        let dir = std::env::temp_dir().join(format!("fr-machine-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = dir.join("kuai").join(FILE);
        // 几个线程同时第一次要：只建一份，拿到的都一样
        let ids: Vec<String> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..8)
                .map(|_| scope.spawn(|| machine_id(&store).unwrap()))
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert!(is_machine_id(&ids[0]), "{}", ids[0]);
        assert!(ids.iter().all(|id| *id == ids[0]), "{ids:?}");
        assert_eq!(machine_id(&store).unwrap(), ids[0]);
        // 另一套状态（别的用户、测试）是另一台
        assert_ne!(machine_id(&dir.join("other").join(FILE)).unwrap(), ids[0]);
        // 被改坏了：等一会儿还是不对就换一个新的，之后一直是新的
        let file = dir.join("kuai").join(MACHINE_FILE);
        std::fs::write(&file, "不是标识").unwrap();
        let fresh = machine_id(&store).unwrap();
        assert!(is_machine_id(&fresh));
        assert_ne!(fresh, ids[0]);
        assert_eq!(machine_id(&store).unwrap(), fresh);
        // 建它的进程没写进去就没了（一直是空的）：同样换一个
        std::fs::write(&file, "").unwrap();
        let refilled = machine_id(&store).unwrap();
        assert!(is_machine_id(&refilled));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), refilled);
        std::fs::remove_dir_all(&dir).unwrap();
        // 每次生成的都不一样
        assert_ne!(new_machine_id(), new_machine_id());
    }

    fn host(id: &str, destination: &str) -> Host {
        Host {
            id: id.into(),
            name: id.into(),
            destination: destination.into(),
            ..Host::default()
        }
    }

    #[test]
    fn 同一跳板机后的两台能直传() {
        let behind = |id: &str, jump: Option<&str>| Host {
            jump: jump.map(str::to_string),
            key: Some("k".into()),
            ..host(id, &format!("ops@{id}"))
        };
        let mut store = Store {
            hosts: vec![
                behind("gw", None),
                behind("a", Some("gw")),
                behind("b", Some("gw")),
                behind("c", Some("a")),
                behind("pub", None),
                Host {
                    jump: Some("gw".into()),
                    key: Some("k".into()),
                    ..host("gw-self", "ops@127.0.0.1")
                },
            ],
            ..Store::default()
        };
        // 地址是跳板机自己的：跳板机后的别的主机连不到，跳板机自己能
        assert!(!store.direct_pair("a", "gw-self") && store.direct_pair("gw-self", "a"));
        assert!(store.direct_pair("gw", "gw-self"));
        // 同一台跳板机后、跳板机传给它后面的
        assert!(store.direct_pair("a", "b") && store.direct_pair("b", "a"));
        assert!(store.direct_pair("gw", "a") && store.direct_pair("a", "c"));
        // 反过来（后面的传给跳板机）、跳板机不同、没有跳板机、同一台：不算
        assert!(!store.direct_pair("a", "gw") && !store.direct_pair("b", "c"));
        assert!(!store.direct_pair("gw", "pub") && !store.direct_pair("a", "a"));
        // 目标用密码登录、没有密钥
        store.hosts[2].password_auth = true;
        assert!(!store.direct_pair("a", "b"));
        store.hosts[2].password_auth = false;
        store.hosts[2].key = None;
        assert!(!store.direct_pair("a", "b"));
    }

    #[test]
    fn ssh_页的主机和管理的主机是两张表_互不相干() {
        let mut store = Store::default();
        let dev = |id: &str| Server {
            id: id.into(),
            name: "dev".into(),
            destination: "dev@dev".into(),
            ..Server::default()
        };
        let touch = |id: &str| Op::TouchHost {
            id: id.into(),
            at: 100,
        };
        let ops = [
            Op::SetServers {
                servers: vec![dev("s1")],
            },
            Op::PutHost {
                host: host("h1", "ops@198.51.100.7"),
            },
            touch("h1"),
            // 没有这台主机、它是管理的主机：不记
            touch("没有"),
            touch("s1"),
        ];
        store.apply(&ops, false).unwrap();
        assert_eq!(store.hosts.len(), 1);
        assert_eq!(store.recent.get("h1"), Some(&100));
        assert_eq!(store.recent.len(), 1);
        // 各查各的表
        assert_eq!(store.host("h1").unwrap().destination, "ops@198.51.100.7");
        assert!(store.server("h1").is_none() && store.route("h1").is_err());
        assert!(store.host("s1").is_none() && store.host_route("s1").is_err());
        // 这台电脑的 Kuai 换它管理的主机列表：远程页的主机还在
        store
            .apply(&[Op::SetServers { servers: vec![] }], false)
            .unwrap();
        assert!(store.servers.is_empty());
        assert_eq!(store.hosts.len(), 1);
        // 按 id 换掉设置
        let mut changed = host("h1", "ops@198.51.100.8");
        changed.note = Some("堡垒机".into());
        store
            .apply(&[Op::PutHost { host: changed }], false)
            .unwrap();
        assert_eq!(store.hosts.len(), 1);
        assert_eq!(store.hosts[0].note.as_deref(), Some("堡垒机"));
        // 两张表里 id 一样也各是各的
        store
            .apply(
                &[Op::SetServers {
                    servers: vec![dev("h1")],
                }],
                false,
            )
            .unwrap();
        assert_eq!(store.server("h1").unwrap().destination, "dev@dev");
        assert_eq!(store.host("h1").unwrap().destination, "ops@198.51.100.8");
        // 删掉以后上次连接的时刻也不留
        store
            .apply(&[Op::RemoveHost { id: "h1".into() }], false)
            .unwrap();
        assert!(store.recent.is_empty());
        assert_eq!(store.servers.len(), 1);
        // 没有远程页的东西时文件里不多出字段
        let text = serde_json::to_string(&Store::default()).unwrap();
        assert!(!text.contains("hosts") && !text.contains("groups") && !text.contains("recent"));
    }

    #[test]
    fn 主机的系统和标志不跟着表单改_换了地址系统不作数() {
        let mut store = Store::default();
        let mut run = |op: Op| {
            store.apply(&[op], false).unwrap();
            let host = store.hosts.first().unwrap();
            (host.system.clone(), host.mark.clone())
        };
        let put = |destination: &str| Op::PutHost {
            host: host("h1", destination),
        };
        let saw = |id: &str, system: &str| Op::SawSystem {
            id: id.into(),
            system: system.into(),
        };
        let mark = |mark: &str| Op::MarkHost {
            id: "h1".into(),
            mark: mark.into(),
        };
        let windows = || Some("windows".to_string());
        run(put("ops@198.51.100.7"));
        // 没有这台主机：不记
        assert_eq!(run(saw("没有", "Debian")), (String::new(), None));
        assert_eq!(run(saw("h1", "Debian 12")), ("Debian 12".into(), None));
        assert_eq!(run(mark("windows")), ("Debian 12".into(), windows()));
        assert_eq!(
            run(put("ops@198.51.100.7")),
            ("Debian 12".into(), windows())
        );
        assert_eq!(run(put("ops@198.51.100.8")), (String::new(), windows()));
        assert_eq!(run(mark("")), (String::new(), None));
    }

    #[test]
    fn 主机没填的用分组的默认值() {
        let mut store = Store::default();
        let group = Group {
            id: "g1".into(),
            name: " 生产 ".into(),
            user: Some("deploy".into()),
            key: Some("k-prod".into()),
            jump: Some("bastion".into()),
            ..Group::default()
        };
        let in_group = |id: &str, destination: &str| {
            let mut host = host(id, destination);
            host.group = Some("g1".into());
            host
        };
        let mut db = in_group("db", "dba@203.0.113.20");
        db.password_auth = true;
        let key = |id: &str| Key {
            id: id.into(),
            name: id.into(),
            ..Key::default()
        };
        let ops = [
            Op::PutKey { key: key("k-prod") },
            Op::PutKey { key: key("k-home") },
            Op::PutGroup { group },
            Op::PutHost {
                host: in_group("bastion", "ssh://198.51.100.7:2222"),
            },
            Op::PutHost {
                host: in_group("web", "203.0.113.10"),
            },
            Op::PutHost { host: db },
        ];
        store.apply(&ops, false).unwrap();
        assert_eq!(store.groups[0].name, "生产");
        let (web, route) = store.host_route("web").unwrap();
        assert_eq!(web.destination, "deploy@203.0.113.10");
        assert_eq!(web.key.as_deref(), Some("k-prod"));
        // 跳板机也在这个分组里：它自己不经自己
        assert_eq!(route.len(), 1);
        assert_eq!(route[0].destination, "ssh://deploy@198.51.100.7:2222");
        assert_eq!(route[0].jump, None);
        // 自己填了用户名、用密码登录的：不套分组的用户名和密钥
        let (db, _) = store.host_route("db").unwrap();
        assert_eq!(db.destination, "dba@203.0.113.20");
        assert_eq!(db.key, None);
        // 不在分组里、没选密钥的：不选（照 ssh 自己的），存着的密钥再多也不套；删了密钥，选它的不再选
        store
            .apply(
                &[Op::PutHost {
                    host: host("solo", "203.0.113.30"),
                }],
                false,
            )
            .unwrap();
        assert_eq!(store.resolved("solo").unwrap().key, None);
        store
            .apply(
                &[Op::RemoveKey {
                    id: "k-prod".into(),
                }],
                false,
            )
            .unwrap();
        assert_eq!(store.groups[0].key, None);
        assert_eq!(store.resolved("web").unwrap().key, None);
        // 存着的还是没填的样子
        assert_eq!(store.host("web").unwrap().destination, "203.0.113.10");
        // 删分组：主机变成未分组，直接连
        store
            .apply(&[Op::RemoveGroup { id: "g1".into() }], false)
            .unwrap();
        assert!(store.hosts.iter().all(|host| host.group.is_none()));
        assert!(store.host_route("web").unwrap().1.is_empty());
    }

    #[test]
    fn 连接路径沿用分组_主机或子分组选自动的不沿用() {
        let mut store = Store::default();
        let group = |id: &str, parent: Option<&str>, route: Option<&str>| Group {
            id: id.into(),
            name: id.into(),
            parent: parent.map(Into::into),
            route: route.map(Into::into),
            ..Group::default()
        };
        let in_group = |id: &str, group: Option<&str>, route: Option<&str>| {
            let mut host = host(id, "203.0.113.10");
            host.group = group.map(Into::into);
            host.route = route.map(Into::into);
            host
        };
        let ops = [
            Op::PutGroup {
                group: group("co", None, Some("m-atlas")),
            },
            Op::PutGroup {
                group: group("lab", Some("co"), Some(AUTO)),
            },
            Op::PutHost {
                host: in_group("a", Some("co"), None),
            },
            Op::PutHost {
                host: in_group("b", Some("co"), Some(AUTO)),
            },
            Op::PutHost {
                host: in_group("c", Some("lab"), None),
            },
            Op::PutHost {
                host: in_group("d", Some("lab"), Some(DIRECT)),
            },
            Op::PutHost {
                host: in_group("e", None, Some(AUTO)),
            },
        ];
        store.apply(&ops, false).unwrap();
        let route = |id: &str| store.resolved(id).unwrap().route;
        assert_eq!(route("a").as_deref(), Some("m-atlas"));
        assert_eq!(route("b"), None);
        assert_eq!(route("c"), None);
        assert_eq!(route("d").as_deref(), Some(DIRECT));
        assert_eq!(route("e"), None);
        // 存着的还是选的样子
        assert_eq!(store.host("b").unwrap().route.as_deref(), Some(AUTO));
    }

    #[test]
    fn 分组多层级_默认值逐级沿用_删除时移到上一级() {
        let mut store = Store::default();
        let group = |id: &str, parent: Option<&str>| Group {
            id: id.into(),
            name: id.to_uppercase(),
            parent: parent.map(Into::into),
            ..Group::default()
        };
        let in_group = |id: &str, group: &str| {
            let mut host = host(id, "203.0.113.10");
            host.group = Some(group.into());
            host
        };
        let mut top = group("co", None);
        top.user = Some("ops".into());
        top.jump = Some("gw".into());
        top.color = Some("#34d399".into());
        let mut mid = group("prod", Some("co"));
        mid.key = Some("k-prod".into());
        // 空白的不算填了
        mid.user = Some(" ".into());
        let ops = [
            Op::PutKey {
                key: Key {
                    id: "k-prod".into(),
                    ..Key::default()
                },
            },
            Op::PutGroup { group: top },
            Op::PutGroup { group: mid },
            Op::PutGroup {
                group: group("db", Some("prod")),
            },
            Op::PutHost {
                host: in_group("gw", "db"),
            },
            Op::PutHost {
                host: in_group("web", "db"),
            },
            Op::PutHost {
                host: in_group("cache", "prod"),
            },
        ];
        store.apply(&ops, false).unwrap();
        let tree = store.group_tree();
        assert_eq!(tree.path("db", " / "), "CO / PROD / DB");
        assert_eq!(tree.path_under("db", Some("co"), " › "), "PROD › DB");
        assert_eq!(tree.path_under("db", Some("db"), " › "), "");
        let walked: Vec<(&str, usize)> = (tree.walk().into_iter())
            .map(|(group, depth)| (group.id.as_str(), depth))
            .collect();
        assert_eq!(walked, [("co", 0), ("prod", 1), ("db", 2)]);
        assert_eq!(tree.subtree("prod"), ["prod", "db"]);
        let (color, from) = tree.value("db", GroupField::Color).unwrap();
        assert_eq!((color, from.id.as_str()), ("#34d399", "co"));
        let (web, route) = store.host_route("web").unwrap();
        assert_eq!(web.destination, "ops@203.0.113.10");
        assert_eq!(web.key.as_deref(), Some("k-prod"));
        assert_eq!(route.len(), 1);
        // 跳板机也在这一支里：它自己不经自己
        assert_eq!(route[0].jump, None);
        // 上级不能是它自己、它下面的，也不能是没有的
        for parent in ["co", "db", "nope"] {
            let mut moved = store.group("co").unwrap().clone();
            moved.parent = Some(parent.into());
            assert!(
                store
                    .apply(&[Op::PutGroup { group: moved }], false)
                    .is_err()
            );
        }
        // 删中间一级：子分组、主机移到它的上级
        let remove = |id: &str| [Op::RemoveGroup { id: id.into() }];
        store.apply(&remove("prod"), false).unwrap();
        assert_eq!(store.group("db").unwrap().parent.as_deref(), Some("co"));
        assert_eq!(store.host("cache").unwrap().group.as_deref(), Some("co"));
        // 删顶层：子分组到顶层，主机变成未分组
        store.apply(&remove("co"), false).unwrap();
        assert_eq!(store.group("db").unwrap().parent, None);
        assert_eq!(store.host("cache").unwrap().group, None);
        assert_eq!(store.host("web").unwrap().group.as_deref(), Some("db"));
    }

    #[test]
    fn 分组的上级不在了改到顶层_绕成圈的断开() {
        let group = |id: &str, parent: &str| Group {
            id: id.into(),
            name: id.into(),
            parent: Some(parent.into()),
            ..Group::default()
        };
        let mut store = Store {
            groups: vec![group("a", "b"), group("b", "a"), group("c", "gone")],
            ..Store::default()
        };
        // 绕成圈时也不死循环
        let tree = store.group_tree();
        assert_eq!(tree.chain("a").len(), 2);
        assert!(tree.walk().is_empty());
        assert_eq!(tree.below("a").len(), 1);
        store.apply(&[], false).unwrap();
        let parents: Vec<Option<&str>> = (store.groups.iter())
            .map(|group| group.parent.as_deref())
            .collect();
        assert_eq!(parents, [None, Some("a"), None]);
    }

    #[test]
    fn 跳板机不在了的主机和分组改为直接连接() {
        let mut store = Store::default();
        let via = |id: &str, jump: &str| {
            let mut host = host(id, "203.0.113.10");
            host.jump = Some(jump.into());
            host
        };
        let ops = [
            Op::SetServers {
                servers: vec![Server {
                    id: "s1".into(),
                    ..Server::default()
                }],
            },
            Op::PutHost {
                host: host("bastion", "198.51.100.7"),
            },
            Op::PutHost {
                host: via("web", "bastion"),
            },
            // 管理的主机不能当远程页主机的跳板机：不认
            Op::PutHost {
                host: via("db", "s1"),
            },
            Op::PutGroup {
                group: Group {
                    id: "g1".into(),
                    jump: Some("bastion".into()),
                    ..Group::default()
                },
            },
        ];
        store.apply(&ops, false).unwrap();
        assert_eq!(store.host_route("web").unwrap().1.len(), 1);
        assert_eq!(store.host("db").unwrap().jump, None);
        // 移除跳板机：经它连的主机、分组改为直接连接
        let removed = [Op::RemoveHost {
            id: "bastion".into(),
        }];
        store.apply(&removed, false).unwrap();
        assert!(store.hosts.iter().all(|host| host.jump.is_none()));
        assert_eq!(store.groups[0].jump, None);
        assert!(store.host_route("web").unwrap().1.is_empty());
    }

    #[test]
    fn 端口转发_目标写全_主机删了跟着删() {
        assert_eq!(forward_target("5432").as_deref(), Some("127.0.0.1:5432"));
        assert_eq!(forward_target(":80").as_deref(), Some("127.0.0.1:80"));
        assert_eq!(
            forward_target(" db.lan:5432 ").as_deref(),
            Some("db.lan:5432")
        );
        assert_eq!(forward_target("[::1]:80").as_deref(), Some("[::1]:80"));
        for bad in ["", "db.lan", "db.lan:0", "a b:80", "db.lan:http"] {
            assert_eq!(forward_target(bad), None, "{bad}");
        }
        let mut store = Store::default();
        let host = Host {
            id: "db".into(),
            name: "db".into(),
            destination: "root@db".into(),
            ..Default::default()
        };
        let forward = |kind, target: &str, client, on| Forward {
            id: "f1".into(),
            name: " 数据库 ".into(),
            host: "db".into(),
            kind,
            port: 15432,
            target: target.into(),
            client,
            on,
        };
        let put = |forward| Op::PutForward { forward };
        let local = forward(ForwardKind::Local, "5432", false, true);
        store
            .apply(&[Op::PutHost { host }, put(local)], false)
            .unwrap();
        assert_eq!(store.forwards[0].name, "数据库");
        assert_eq!(store.forwards[0].target, "127.0.0.1:5432");
        assert!(store.forwards[0].on);
        // 监听在客户端的：开没开不记在这里；远程转发没有这一说；动态转发没有目标
        let client = forward(ForwardKind::Dynamic, "x", true, true);
        store.apply(&[put(client)], false).unwrap();
        let saved = &store.forwards[0];
        assert!(saved.client && !saved.on && saved.target.is_empty());
        let remote = forward(ForwardKind::Remote, ":3000", true, true);
        store.apply(&[put(remote)], false).unwrap();
        assert!(!store.forwards[0].client && store.forwards[0].on);
        // 目标写得不对、端口是 0 的不收
        let bad = forward(ForwardKind::Local, "nowhere", false, false);
        assert!(store.clone().apply(&[put(bad)], false).is_err());
        let mut zero = forward(ForwardKind::Dynamic, "", false, false);
        zero.port = 0;
        assert!(store.clone().apply(&[put(zero)], false).is_err());
        // 主机删了，经它的转发不留
        store
            .apply(&[Op::RemoveHost { id: "db".into() }], false)
            .unwrap();
        assert!(store.forwards.is_empty());
    }

    #[test]
    fn 快捷命令_加_改_删() {
        let mut store = Store::default();
        let snippet = |command: &str| Snippet {
            id: "c1".into(),
            name: "磁盘占用".into(),
            command: command.into(),
        };
        store
            .apply(
                &[Op::PutSnippet {
                    snippet: snippet("df -h"),
                }],
                false,
            )
            .unwrap();
        store
            .apply(
                &[Op::PutSnippet {
                    snippet: snippet("df -h /"),
                }],
                false,
            )
            .unwrap();
        assert_eq!(store.snippets.len(), 1);
        assert_eq!(store.snippets[0].command, "df -h /");
        store
            .apply(&[Op::RemoveSnippet { id: "c1".into() }], false)
            .unwrap();
        assert!(store.snippets.is_empty());
        let empty = Snippet::default();
        assert!(
            store
                .apply(&[Op::PutSnippet { snippet: empty }], false)
                .is_err()
        );
    }

    #[test]
    fn 工作树设置_按路径认_设回默认就删掉() {
        let mut store = Store::default();
        let setup = WorktreeSetup {
            dir: " ~/wt ".into(),
            copy: vec![".env".into(), " ".into()],
            after: AfterEnd::Clean,
            ..WorktreeSetup::default()
        };
        let set = |path: &str, setup: &WorktreeSetup| Op::SetWorktree {
            path: path.into(),
            setup: setup.clone(),
        };
        store.apply(&[set("C:/src/app", &setup)], true).unwrap();
        // 去掉空白和空着的模式；Windows 上不分大小写、斜杠
        let got = store.worktree_of("c:\\src\\app", true);
        assert_eq!(got.dir, "~/wt");
        assert_eq!(got.copy, vec![".env".to_string()]);
        assert_eq!(got.after, AfterEnd::Clean);
        assert_eq!(
            store.worktree_of("C:/src/other", true),
            WorktreeSetup::default()
        );
        // 默认的「询问」不写进文件；`.env*` 没设过的都拷，清空了的不拷，分得清
        let text = serde_json::to_string(&WorktreeSetup::default()).unwrap();
        assert_eq!(text, r#"{"copy":[".env*"]}"#);
        let read = |text: &str| serde_json::from_str::<WorktreeSetup>(text).unwrap().copy;
        assert_eq!(read(r#"{"dir":"~/wt"}"#), [".env*"]);
        assert!(read(r#"{"copy":[]}"#).is_empty());
        let bare = WorktreeSetup {
            copy: Vec::new(),
            ..WorktreeSetup::default()
        };
        store.apply(&[set("C:/src/bare", &bare)], true).unwrap();
        assert!(store.worktree_of("C:/src/bare", true).copy.is_empty());
        (store.apply(&[set("C:/src/bare", &WorktreeSetup::default())], true)).unwrap();
        // 同一个仓库换个写法改：改的是同一项；设回默认就删掉
        store
            .apply(&[set("c:\\src\\app", &WorktreeSetup::default())], true)
            .unwrap();
        assert!(store.worktrees.is_empty());
    }

    #[test]
    fn 服务器是哪台电脑_知道了才写() {
        let mut server = Server {
            id: "s1".into(),
            name: "B".into(),
            destination: "root@host-b".into(),
            ..Server::default()
        };
        assert!(!serde_json::to_string(&server).unwrap().contains("machine"));
        server.machine = Some("0123456789abcdef0123456789abcdef".into());
        let text = serde_json::to_string(&server).unwrap();
        assert_eq!(serde_json::from_str::<Server>(&text).unwrap(), server);
    }
    #[test]
    fn 项目能删光_不能重名() {
        let mut store = Store::default();
        let add = |id: &str, name: &str| Op::AddWorkspace {
            id: id.into(),
            name: name.into(),
        };
        store
            .apply(&[add("a", "前端"), add("b", "后端")], false)
            .unwrap();
        assert!(store.apply(&[add("c", " 前端 ")], false).is_err());
        let rename = Op::RenameWorkspace {
            id: "b".into(),
            name: "前端".into(),
        };
        assert!(store.apply(&[rename], false).is_err());
        let remove = |id: &str| Op::RemoveWorkspace { id: id.into() };
        store.apply(&[remove("a"), remove("b")], false).unwrap();
        assert!(store.workspaces.is_empty());
    }

    #[test]
    fn 项目的起始目录() {
        let mut store = Store::default();
        let start = |id: &str, path: Option<&str>| Op::StartWorkspace {
            id: id.into(),
            path: path.map(str::to_string),
        };
        let plain = |path: &str| RepoRef {
            plain: true,
            ..RepoRef::local(path)
        };
        let made = [
            add_workspace("a", "Mochi"),
            put("a", RepoRef::local("D:/src/server")),
            put("a", RepoRef::local("D:/work/docs")),
            put("a", plain("D:/old/app")),
            start("a", Some("d:/work/docs/")),
            add_workspace("b", "Kite"),
            put("b", RepoRef::local("D:/work/docs")),
        ];
        store.apply(&made, true).unwrap();
        // 存的是里面那个的写法；不是仓库的不进仓库列表
        assert_eq!(store.workspaces[0].start, r"D:\work\docs");
        assert_eq!(store.repos, [r"D:\src\server", r"D:\work\docs"]);
        let order: Vec<_> = (store.workspaces[0].folders(true).iter())
            .map(|one| one.path.as_str())
            .collect();
        assert_eq!(order, [r"D:\work\docs", r"D:\src\server", r"D:\old\app"]);
        // 一个目录只能是一个项目的；不在里面的不行
        let taken = store.apply(&[start("b", Some("D:/work/docs"))], true);
        assert!(taken.unwrap_err().to_string().contains("Mochi"));
        assert!(store.apply(&[start("b", Some("D:/x"))], true).is_err());
        // 说明写成一行；再放一次只改是不是仓库
        let about = Op::AboutInWorkspace {
            id: "a".into(),
            repo: RepoRef {
                about: " 旧系统源码，\n只作参考 ".into(),
                ..RepoRef::local("D:/old/app")
            },
        };
        (store.apply(&[about, put("a", RepoRef::local("D:/old/app"))], true)).unwrap();
        let old = store.workspaces[0].folder("D:/old/app", true).unwrap();
        assert_eq!((&*old.about, old.plain), ("旧系统源码， 只作参考", false));
        assert_eq!(store.repos.len(), 3);
        // 从仓库列表里去掉了，起始目录跟着没了
        let gone = Op::RemoveRepo {
            path: "D:/work/docs".into(),
        };
        store.apply(&[gone], true).unwrap();
        assert!(store.workspaces[0].start.is_empty());
        store
            .apply(&[start("a", Some("D:/src/server"))], true)
            .unwrap();
        store.apply(&[start("a", None)], true).unwrap();
        assert!(store.workspaces[0].start.is_empty());
    }

    #[test]
    fn 项目的名字不重复() {
        let existing = ["默认", "工作", "工作 2"];
        assert_eq!(unique_name(" 新的 ", existing.iter().copied()), "新的");
        assert_eq!(unique_name("工作", existing.iter().copied()), "工作 3");
        assert_eq!(unique_name("  ", existing.iter().copied()), "项目");
    }

    #[test]
    fn 新项目的_id_不和已有的重() {
        let mut store = Store::default();
        let first = new_workspace_id(&store);
        assert!(first.starts_with('w'));
        store
            .apply(
                &[Op::AddWorkspace {
                    id: first.clone(),
                    name: "a".into(),
                }],
                false,
            )
            .unwrap();
        assert_ne!(new_workspace_id(&store), first);
    }
}
