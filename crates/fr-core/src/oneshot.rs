//! 一次性问答：问 AI 程序一句、答一句，不留下会话。这台主机上用哪家程序、哪个模型（`oneshot.*`），和用到
//! 它的：照要提交的改动写提交说明（`repo.message`）。
//!
//! 没成的原因写在错误的 `details.why`（[`Why`]）里，说的话就是错误的 `message`。

use serde::{Deserialize, Serialize};

/// `oneshot.*` 都是这个前缀
pub const PREFIX: &str = "oneshot.";
/// 没有参数，回 [`Setting`]。
pub const GET: &str = "oneshot.get";
/// 参数是 [`Choice`]（`program` 空着：不指定了），回 [`Setting`]。
pub const SET: &str = "oneshot.set";
/// 参数是 [`MessageAsk`]，回 [`Message`]。要等程序答完，能取消。
pub const MESSAGE: &str = "repo.message";

/// 哪家程序（程序表里的编号）、哪个模型（空的是程序自己的默认）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub program: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Setting {
    /// 用户指定的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen: Option<Choice>,
    /// 现在用的：指定的；没指定的是默认预设那家，做不了的往后找。None：没有能用的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub using: Option<Choice>,
    /// 做得了的几家。有哪些模型另问（`chat.caps`）
    #[serde(default)]
    pub programs: Vec<Able>,
}

/// 做得了一次性问答的一家。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Able {
    pub program: String,
    /// 这台主机上装着
    #[serde(default)]
    pub installed: bool,
    /// 起它的命令：有哪些模型照它问（`chat.caps`）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub command: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageAsk {
    /// 仓库里的一个目录
    pub repo: String,
    /// 修改上次提交：连同它的改动一起写
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub amend: bool,
    /// 只这一次用它写，不改设置
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub using: Option<Choice>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub text: String,
    /// 谁写的
    pub using: Choice,
    /// 改动太多，没全给它看（每个文件增删几行是给全的）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
}

/// 为什么没成。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// 没有要提交的改动
    Nothing,
    /// 没有能用的程序：没装，或者做这家的插件没启用
    Program,
    Login,
    /// 额度用完了、问得太勤
    Limit,
    Timeout,
    /// 别的：程序的原话
    #[serde(other)]
    Failed,
}
