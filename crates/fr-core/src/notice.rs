//! 发生的事和通知渠道：会话等着人回答、一轮做完、定时任务跑完或没跑成时，kuaid 记一件「发生的事」
//! （[`Notice`]），交给订阅了的插件，也经通知渠道（插件做的：Webhook、Telegram……）发到外面。
//!
//! 发到哪由用户在主机上配（[`Destination`]）：哪个渠道、填的地址和令牌、要哪几类。没人连着时也发。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::form::{self, Cell, Field, Values};
use crate::i18n::tr;
use crate::session_state::Doing;
use crate::tf;

pub mod method {
    /// 有哪些渠道、配了哪些去处（回 [`super::Board`]）
    pub const LIST: &str = "notify.list";
    /// 加一个、改一个去处（[`super::Destination`]；`id` 空着是新加）。回新的 [`super::Board`]
    pub const SET: &str = "notify.set";
    /// 删一个（`id`）。回新的 [`super::Board`]
    pub const REMOVE: &str = "notify.remove";
    /// 往一个去处发一条测试的：存着的给 `id`，还没存的给 `destination`（改着的带 `id`，密码类的空着照存着的）。
    /// 发不出去报错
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

/// 会话的状态变了（[`Notice::state`]）：只给订阅的插件，不经通知渠道发，不在 [`Kind`] 里。
pub const SESSION: &str = "session";
/// 会话里起了 AI 程序（[`Notice::more`]：`project`、`mcp` 带了哪几个服务）：同样只给插件。
pub const START: &str = "session.start";
/// 项目记忆改了（`project`、`dir`、`note`、`did`），不带说明和正文：要 `[grant] memory`。
pub const MEMORY: &str = "memory";
/// 一个 MCP 服务要登录、要重新登录（`mcp`、`name`）。
pub const LOGIN: &str = "mcp_login";

/// 只给订阅的插件的几类。
pub const TOLD: [&str; 4] = [SESSION, START, MEMORY, LOGIN];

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
    /// [`KindDef::id`]，或 [`SESSION`]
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
    /// [`SESSION`]：会话变成了哪样
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<Doing>,
    /// [`SESSION`]：插件刚起来，把现有的给它一遍，不是刚变的
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub first: bool,
    /// 各类自己的几样
    #[serde(flatten)]
    pub more: serde_json::Map<String, serde_json::Value>,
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
    /// 随 Kuai 提供的插件带来的
    #[serde(default)]
    pub builtin: bool,
    #[serde(default)]
    pub fields: Vec<Field>,
}

/// 一个去处：用哪个渠道、填了什么、要哪几类。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Destination {
    /// 同步的各台一样；新加时空着，kuaid 起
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

/// 「通知」页的一行（[`Board::view`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Row {
    pub id: String,
    pub name: String,
    /// 哪个渠道：「Webhook · 飞书」，另装的插件带来的后面写插件名
    pub channel: String,
    /// 要哪几类（「、」连着）
    pub kinds: String,
    pub state: String,
    /// 状态的颜色：`ok`、`warn`、`bad`；空的不上色
    pub tone: &'static str,
    /// 没发出去、不能用的原因
    pub note: String,
    pub enabled: bool,
    /// 提供它的插件在：能测试、编辑、停用。不在的只能删除
    pub usable: bool,
}

/// 添加、编辑的对话框（[`Board::draft`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Draft {
    /// 改的是哪个；新加的是空的
    pub id: String,
    pub name: String,
    /// 选着的那种渠道（[`ChannelDraft::key`]）
    pub channel: String,
    pub channels: Vec<ChannelDraft>,
    pub kinds: Vec<KindDraft>,
}

/// 能选的一种渠道，和选了它要填的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ChannelDraft {
    /// `插件名/编号`
    pub key: String,
    pub name: String,
    /// 另装的：哪个插件的
    pub plugin: String,
    /// 名称空着时框里的字
    pub unnamed: String,
    pub cells: Vec<Cell>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct KindDraft {
    pub id: String,
    pub name: String,
    pub plugin: String,
    pub on: bool,
}

/// 对话框里填好的（[`Board::build`] 收）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Filled {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    /// [`ChannelDraft::key`]
    pub channel: String,
    /// 各格的编号 → 写着的
    #[serde(default)]
    pub typed: BTreeMap<String, String>,
    /// 勾着的类型
    #[serde(default)]
    pub kinds: Vec<String>,
}

impl Channel {
    fn key(&self) -> String {
        format!("{}/{}", self.plugin, self.id)
    }
}

impl Board {
    fn find(&self, id: &str) -> Option<&Destination> {
        (self.destinations.iter()).find(|one| !id.is_empty() && one.id == id)
    }

    /// 哪个渠道的一句：「Webhook · 飞书」。选择类的不是默认值时写出来。
    fn channel_text(&self, destination: &Destination) -> String {
        let Some(channel) = self.channel(&destination.plugin, &destination.channel) else {
            return format!("{} · {}", destination.channel, destination.plugin);
        };
        let mut parts = vec![channel.name.clone()];
        for field in &channel.fields {
            let value = destination.values.get(&field.id);
            if field.kind == form::Kind::Choice
                && value.is_some()
                && value != field.default.as_ref()
            {
                parts.push(form::value_text(field, value));
            }
        }
        if !channel.builtin {
            parts.push(channel.plugin.clone());
        }
        parts.join(" · ")
    }

    /// 「通知」页的各行。
    pub fn view(&self) -> Vec<Row> {
        (self.destinations.iter())
            .map(|one| {
                let usable = self.channel(&one.plugin, &one.channel).is_some();
                let (state, tone) = match (usable, one.enabled, one.error.is_empty()) {
                    (false, _, _) => (tr("无法使用"), "warn"),
                    (true, false, _) => (tr("已停用"), ""),
                    (true, true, false) => (tr("发送失败"), "bad"),
                    (true, true, true) => (tr("已启用"), "ok"),
                };
                let kinds: Vec<&str> = one.kinds.iter().map(|id| self.kind_name(id)).collect();
                Row {
                    id: one.id.clone(),
                    name: self.name_of(one),
                    channel: self.channel_text(one),
                    kinds: match kinds.is_empty() {
                        true => tr("无").to_string(),
                        false => kinds.join(tr("、")),
                    },
                    state: state.to_string(),
                    tone,
                    note: match usable && !one.enabled {
                        true => String::new(),
                        false => one.error.clone(),
                    },
                    enabled: one.enabled,
                    usable,
                }
            })
            .collect()
    }

    /// 添加（`id` 空着）、编辑一个的对话框。
    pub fn draft(&self, id: &str) -> Draft {
        let old = self.find(id);
        let channels: Vec<ChannelDraft> = (self.channels.iter())
            .map(|channel| {
                let kept =
                    old.filter(|one| one.plugin == channel.plugin && one.channel == channel.id);
                let (values, set) = match kept {
                    Some(one) => (one.values.clone(), one.set.clone()),
                    None => Default::default(),
                };
                ChannelDraft {
                    key: channel.key(),
                    name: channel.name.clone(),
                    plugin: match channel.builtin {
                        true => String::new(),
                        false => channel.plugin.clone(),
                    },
                    unnamed: tf!("留空使用 {value}", value = channel.name.as_str()),
                    cells: form::cells(&channel.fields, &values, &set),
                }
            })
            .collect();
        let channel = match old {
            Some(one) => format!("{}/{}", one.plugin, one.channel),
            None => (channels.first()).map_or(String::new(), |one| one.key.clone()),
        };
        Draft {
            id: old.map_or(String::new(), |one| one.id.clone()),
            name: old.map_or(String::new(), |one| one.name.clone()),
            channel,
            channels,
            kinds: (self.kinds.iter())
                .map(|kind| KindDraft {
                    id: kind.id.clone(),
                    name: kind.name.clone(),
                    plugin: kind.plugin.clone(),
                    on: old.map_or(kind.default, |one| one.kinds.contains(&kind.id)),
                })
                .collect(),
        }
    }

    /// 对话框里填好的收成一个去处，交给 `notify.set`、`notify.test`。原来勾着、插件停用后没列出来的
    /// 类型留着。
    pub fn build(&self, filled: &Filled) -> Result<Destination, String> {
        let channel = (self.channels.iter())
            .find(|one| one.key() == filled.channel)
            .ok_or_else(|| tr("请选择种类").to_string())?;
        let old = self.find(&filled.id);
        let same = old.filter(|one| one.plugin == channel.plugin && one.channel == channel.id);
        let set = same.map_or(&[][..], |one| one.set.as_slice());
        let values = form::submit(&channel.fields, &filled.typed, set)?;
        let hidden = (old.iter().flat_map(|one| &one.kinds))
            .filter(|id| !self.kinds.iter().any(|kind| kind.id == **id));
        let kinds: Vec<String> = filled.kinds.iter().chain(hidden).cloned().collect();
        if kinds.is_empty() {
            return Err(tr("请至少选择一种通知类型").to_string());
        }
        Ok(Destination {
            id: filled.id.clone(),
            plugin: channel.plugin.clone(),
            channel: channel.id.clone(),
            name: filled.name.trim().to_string(),
            kinds,
            enabled: old.is_none_or(|one| one.enabled),
            lang: old.map_or(String::new(), |one| one.lang.clone()),
            values,
            ..Destination::default()
        })
    }

    /// 停用、启用一个：别的照旧（密码类的空着交，kuaid 照存着的）。
    pub fn toggled(&self, id: &str) -> Option<Destination> {
        let one = self.find(id)?;
        Some(Destination {
            enabled: !one.enabled,
            ..one.clone()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn board() -> Board {
        let field = |id: &str, kind: form::Kind| Field {
            id: id.into(),
            kind,
            ..Field::default()
        };
        let hook = Channel {
            plugin: "notify-official".into(),
            id: "webhook".into(),
            name: "Webhook".into(),
            builtin: true,
            fields: vec![
                Field {
                    required: true,
                    ..field("url", form::Kind::Text)
                },
                Field {
                    options: vec!["json".into(), "feishu".into()],
                    option_names: vec!["JSON".into(), "飞书".into()],
                    default: Some(json!("json")),
                    ..field("format", form::Kind::Choice)
                },
                Field {
                    required: true,
                    ..field("auth", form::Kind::Secret)
                },
            ],
        };
        let file = Channel {
            plugin: "example".into(),
            id: "file".into(),
            name: "写入文件".into(),
            builtin: false,
            fields: Vec::new(),
        };
        let kept = Destination {
            id: "n1".into(),
            plugin: "notify-official".into(),
            channel: "webhook".into(),
            kinds: vec!["ask".into(), "gone/low".into()],
            enabled: true,
            lang: "zh".into(),
            values: [
                ("url".to_string(), json!("http://a")),
                ("format".to_string(), json!("feishu")),
            ]
            .into(),
            set: vec!["auth".into()],
            error: "HTTP 403".into(),
            ..Destination::default()
        };
        let lost = Destination {
            id: "n2".into(),
            plugin: "gone".into(),
            channel: "sms".into(),
            enabled: true,
            error: "未安装".into(),
            ..Destination::default()
        };
        Board {
            channels: vec![hook, file],
            kinds: builtin_kinds(),
            destinations: vec![kept, lost],
        }
    }

    #[test]
    fn 列表的各行() {
        let rows = board().view();
        assert_eq!(rows[0].name, "Webhook");
        assert_eq!(rows[0].channel, "Webhook · 飞书");
        assert_eq!(rows[0].kinds, "等待确认或回答、gone/low");
        assert_eq!((rows[0].tone, rows[0].note.as_str()), ("bad", "HTTP 403"));
        assert!(rows[0].usable && !rows[1].usable);
        assert_eq!((rows[1].tone, rows[1].kinds.as_str()), ("warn", "无"));
        // 停用的不写上次没发出去的原因
        let mut board = board();
        board.destinations[0] = board.toggled("n1").unwrap();
        assert_eq!(board.view()[0].note, "");
        assert_eq!(board.view()[0].state, "已停用");
    }

    #[test]
    fn 对话框填好的收成去处() {
        let board = board();
        // 新加的：默认勾要人处理的两类
        let new = board.draft("");
        let on: Vec<&str> = (new.kinds.iter().filter(|one| one.on))
            .map(|one| one.id.as_str())
            .collect();
        assert_eq!(on, ["ask", "task_failed"]);
        assert_eq!(new.channel, "notify-official/webhook");
        assert_eq!(new.channels[1].plugin, "example");

        let edit = board.draft("n1");
        assert_eq!(edit.channels[0].cells[0].text, "http://a");
        assert_eq!(edit.channels[0].cells[2].placeholder, "已填，留空则不修改");
        let mut filled = Filled {
            id: "n1".into(),
            channel: edit.channel.clone(),
            typed: [("url".to_string(), "http://b".to_string())].into(),
            kinds: vec!["done".into()],
            ..Filled::default()
        };
        let built = board.build(&filled).unwrap();
        // 没列出来的类型留着；密码没改就不带
        assert_eq!(built.kinds, ["done", "gone/low"]);
        assert!(!built.values.contains_key("auth"));
        assert_eq!(built.lang, "zh");
        // 新加的要填密码、要勾一类
        filled.id.clear();
        assert!(board.build(&filled).is_err());
        filled.typed.insert("auth".into(), "k".into());
        assert!(board.build(&filled).is_ok());
        filled.kinds.clear();
        assert!(board.build(&filled).is_err());
    }
}
