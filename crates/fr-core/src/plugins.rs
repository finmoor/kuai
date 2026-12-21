//! 插件：此主机上装着哪些、各家 AI 程序的各组由谁做（`plugin.*`，见 kuaid 的 `native/installed.rs`）。
//!
//! 一家程序的 agent 实现分四个组（会话、画面和操作、额度、路径和网址），一个组只由一个插件做。随 Kuai
//! 提供的不用确认；另装的装上是「未确认」，启用时确认（它的代码以用户的身份在主机上运行），目录里的
//! 文件变了要重新确认。

use serde::{Deserialize, Serialize};

use crate::i18n::tr;

/// 方法名。改动的几个回的都是改完以后的 [`Plugins`]。
pub mod method {
    pub const LIST: &str = "plugin.list";
    pub const ADD: &str = "plugin.add";
    pub const UPDATE: &str = "plugin.update";
    pub const REMOVE: &str = "plugin.remove";
    pub const ENABLE: &str = "plugin.enable";
    pub const DISABLE: &str = "plugin.disable";
    pub const PICK: &str = "plugin.pick";
}

/// `plugin.list` 的回答，各个改动的请求（`plugin.add` 等）回的也是它。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plugins {
    #[serde(default)]
    pub plugins: Vec<Plugin>,
    /// 有插件在做的各家程序
    #[serde(default)]
    pub programs: Vec<ProgramImpl>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plugin {
    pub name: String,
    #[serde(default)]
    pub version: String,
    /// 随 Kuai 提供
    #[serde(default)]
    pub builtin: bool,
    #[serde(default)]
    pub state: State,
    /// 不能用的原因（[`State::Broken`]）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// 从哪装的：目录或 git 地址
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    /// 装在主机上的哪个目录
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dir: String,
    /// 目录现在的内容摘要：启用时带回来，确认的就是看到的这一份
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub digest: String,
    /// 做哪家程序（程序表里的编号）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub program: String,
    /// 做哪几个组（`session`、`screen`、`quota`、`links`）
    #[serde(default)]
    pub groups: Vec<String>,
    /// 怎么运行（清单里写的）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub run: Vec<String>,
    /// 运行它要先装什么（清单里写的）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub needs: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// 能用：随 Kuai 提供的，或确认过、启用着
    #[default]
    Enabled,
    /// 确认过，停用着
    Disabled,
    /// 装上还没确认
    Unconfirmed,
    /// 确认以后文件变了，要重新确认
    Changed,
    /// 清单读不了、目录里有指到外面的链接
    Broken,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            State::Enabled => tr("已启用"),
            State::Disabled => tr("已停用"),
            State::Unconfirmed => tr("未确认"),
            State::Changed => tr("文件已更改，需重新确认"),
            State::Broken => tr("无法使用"),
        }
    }
}

/// 一家程序由谁做。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramImpl {
    /// 程序表里的编号
    pub program: String,
    /// 整家指定的插件；空的是自动
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pick: String,
    #[serde(default)]
    pub groups: Vec<GroupImpl>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupImpl {
    /// `session`、`screen`、`quota`、`links`
    pub group: String,
    /// 现在由哪个插件做；空的是没有
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub by: String,
    /// 这一组单独指定的插件；空的是跟着整家的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pick: String,
    /// 能做这一组的插件（能用的），内置的在前
    #[serde(default)]
    pub candidates: Vec<String>,
}

/// 组的名字。
pub fn group_label(id: &str) -> String {
    match id {
        "session" => tr("会话").to_string(),
        "screen" => tr("画面和操作").to_string(),
        "quota" => tr("额度").to_string(),
        "links" => tr("路径和网址").to_string(),
        other => other.to_string(),
    }
}

/// `plugin.add`、`plugin.update`
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Source {
    /// 主机上的目录，或 git 地址
    #[serde(default)]
    pub source: String,
    /// 更新哪一个（`plugin.update`）
    #[serde(default)]
    pub name: String,
}

/// `plugin.enable`、`plugin.disable`、`plugin.remove`
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Named {
    pub name: String,
    /// 启用时：确认的是哪一份（[`Plugin::digest`]）。对不上的不启用
    #[serde(default)]
    pub digest: String,
}

/// `plugin.pick`：指定一家程序（或其中一个组）由谁做。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Pick {
    pub program: String,
    /// 空的是整家
    #[serde(default)]
    pub group: String,
    /// 空的是自动（组上是跟着整家的）
    #[serde(default)]
    pub plugin: String,
}

/// 启用前给人看的：这个插件启用以后能做什么。
pub fn confirm_lines(plugin: &Plugin, program: &str) -> Vec<String> {
    let mut lines = vec![
        crate::tf!(
            "启用后，插件「{name}」的代码以您的身份在此主机上运行：",
            name = plugin.name.as_str()
        ),
        crate::tf!(
            "· 可读取 {program} 的登录信息和您的文件，可访问网络。",
            program = program
        ),
        tr("· 可向会话输入内容，包括批准命令。").to_string(),
        tr("· 自动选择和定时任务可能在无人值守时使用它。").to_string(),
        crate::tf!(
            "· 可修改 {program} 的配置，停用后改动可能保留。",
            program = program
        ),
        tr("· 文件更改后需重新确认；它依赖的解释器和外部程序不在检查范围内。").to_string(),
    ];
    if !plugin.run.is_empty() {
        lines.push(crate::tf!(
            "运行：{run}",
            run = plugin.run.join(" ").as_str()
        ));
    }
    if !plugin.source.is_empty() {
        lines.push(crate::tf!(
            "来源：{source}",
            source = plugin.source.as_str()
        ));
    }
    lines
}
