//! 发生的事和通知渠道：会话等着人回答、一轮做完、定时任务跑完或没跑成时，kuaid 记一件「发生的事」
//! （[`Notice`]），交给订阅了的插件，也经通知渠道（插件做的：Webhook、Telegram……）发到外面。
//!
//! 发到哪由用户在主机上配（[`Destination`]）：哪个渠道、填的地址和令牌、要哪几类。没人连着时也发。

use serde::{Deserialize, Serialize};

use crate::form::{Field, Values};
use crate::i18n::tr;

pub mod method {
    /// 有哪些渠道、配了哪些去处（回 [`super::Board`]）
    pub const LIST: &str = "notify.list";
    /// 加一个、改一个去处（[`super::Destination`]；`id` 空着是新加）。回新的 [`super::Board`]
    pub const SET: &str = "notify.set";
    /// 删一个（`id`）。回新的 [`super::Board`]
    pub const REMOVE: &str = "notify.remove";
    /// 往一个去处发一条测试的（`id`）；发不出去报错
    pub const TEST: &str = "notify.test";
}

/// kuaid 自己看得出的几类事。插件另可声明自己的（清单的 `[[notice]]`），合成一张表见 [`KindDef`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// 会话在等人回答（确认、提问）
    Ask,
    /// 会话的一轮做完了
    Done,
    /// 定时任务的一次运行做完了
    TaskDone,
    /// 定时任务运行不了（工作树建不了、终端开不了）；照设定跳过的不算
    TaskFailed,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Ask, Kind::Done, Kind::TaskDone, Kind::TaskFailed];

    pub fn id(self) -> &'static str {
        match self {
            Kind::Ask => "ask",
            Kind::Done => "done",
            Kind::TaskDone => "task_done",
            Kind::TaskFailed => "task_failed",
        }
    }

    pub fn by_id(id: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|kind| kind.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Ask => tr("等待确认或回答"),
            Kind::Done => tr("会话有新回复"),
            Kind::TaskDone => tr("定时任务完成"),
            Kind::TaskFailed => tr("定时任务未能运行"),
        }
    }

    /// 新加的去处默认要不要：只要人处理的两类，做完了的不要。
    pub fn by_default(self) -> bool {
        matches!(self, Kind::Ask | Kind::TaskFailed)
    }
}

/// 一种通知类型：内置的（[`Kind`]），或插件声明的。各端照着列出来给人勾。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KindDef {
    /// 内置的是 [`Kind::id`]，插件的是 `插件名/编号`
    pub id: String,
    pub name: String,
    /// 哪个插件的；内置的是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub plugin: String,
    /// 新加的去处默认勾上
    #[serde(default)]
    pub default: bool,
}

/// 内置的几类。
pub fn builtin_kinds() -> Vec<KindDef> {
    (Kind::ALL.into_iter())
        .map(|kind| KindDef {
            id: kind.id().to_string(),
            name: kind.label().to_string(),
            plugin: String::new(),
            default: kind.by_default(),
        })
        .collect()
}

/// 一件发生的事。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    /// 这台主机上从 1 起的编号，不重复
    pub seq: u64,
    /// [`KindDef::id`]
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    /// 什么时候（1970 年以来的毫秒数）
    pub at: u64,
    /// 哪台主机（电脑名）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskRef>,
    /// 给人看的两行：经通知渠道发的照那个去处的语言写；给订阅的插件的是中文
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRef {
    /// 会话的编号（`t12`）
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// 程序的编号（`claude`）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub program: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cwd: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRef {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// 哪一次运行
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub run: String,
}

/// 一个通知渠道（插件清单里的 `[[notify]]`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    pub plugin: String,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub fields: Vec<Field>,
}

/// 一个去处：用哪个渠道、填了什么、要哪几类。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Destination {
    /// 这台主机上唯一；新加时空着，kuaid 起
    #[serde(default)]
    pub id: String,
    pub plugin: String,
    pub channel: String,
    /// 起的名字；空着写渠道的名字
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// 要哪几类（[`KindDef::id`]）。提供它的插件停用着的也留着
    #[serde(default)]
    pub kinds: Vec<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// 发出去的字用哪种语言（`zh`、`en`）：新加时照加它的那一端
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub lang: String,
    /// 填的值。读出来时不带密码类的，`set` 里是已经填了的那几个；存的时候密码类的空着就是不改
    #[serde(default)]
    pub values: Values,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub set: Vec<String>,
    /// 最近一次没发出去的原因；发出去了是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
}

fn yes() -> bool {
    true
}

impl Destination {
    pub fn wants(&self, kind: &str) -> bool {
        self.enabled && self.kinds.iter().any(|one| one == kind)
    }
}

/// `notify.list` 回的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Board {
    #[serde(default)]
    pub channels: Vec<Channel>,
    /// 现在有哪几种通知类型：内置的在前
    #[serde(default)]
    pub kinds: Vec<KindDef>,
    #[serde(default)]
    pub destinations: Vec<Destination>,
}

impl Board {
    pub fn channel(&self, plugin: &str, id: &str) -> Option<&Channel> {
        (self.channels.iter()).find(|one| one.plugin == plugin && one.id == id)
    }

    /// 新加的去处默认要的几类。
    pub fn default_kinds(&self) -> Vec<String> {
        (self.kinds.iter().filter(|one| one.default))
            .map(|one| one.id.clone())
            .collect()
    }

    /// 一种通知类型的名字；提供它的插件不在的写编号。
    pub fn kind_name<'a>(&'a self, id: &'a str) -> &'a str {
        (self.kinds.iter().find(|one| one.id == id)).map_or(id, |one| one.name.as_str())
    }

    /// 一个去处写出来的名字：起的名字，没起写渠道的名字。
    pub fn name_of(&self, destination: &Destination) -> String {
        match destination.name.trim() {
            "" => (self.channel(&destination.plugin, &destination.channel))
                .map_or(destination.channel.clone(), |channel| channel.name.clone()),
            name => name.to_string(),
        }
    }
}
