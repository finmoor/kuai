//! 慢操作（`operation.get`、`operation.wait`、`operation.cancel`）：发起的方法马上回一个
//! [`Operation`]，进度、结果另取。客户端断开不等于取消，做完的留一会儿，重连后还取得到。

use serde::{Deserialize, Serialize};

/// 一个慢操作。几个仓库一起获取这类，一个仓库一项（[`OpItem`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Operation {
    /// `o<数字>`
    pub id: String,
    /// 发起它的方法，比如 `repo.fetch`
    pub kind: String,
    /// 做完了（各项都不在等、不在跑）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub done: bool,
    /// 取消过
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancelled: bool,
    pub items: Vec<OpItem>,
}

impl Operation {
    /// 有一项没成功（失败、取消）。
    pub fn failed(&self) -> bool {
        (self.items.iter())
            .any(|item| matches!(item.state, ItemState::Failed | ItemState::Cancelled))
    }
}

/// 操作里的一项。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpItem {
    /// 对什么做的：仓库的路径
    pub target: String,
    pub state: ItemState,
    /// git 最近说的进度（一行）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<String>,
    /// 结果的代码，程序认这个：`fetched`、`up_to_date`、`fast_forwarded`、`diverged`、
    /// `no_upstream`、`detached`、`failed`、`cancelled`；写（[`crate::write`]）是 `done`、`failed`、
    /// `changed`（写前核对没对上，什么都没做）、`cancelled`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    /// 给人看的一句话
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// 失败时 git 的原话
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stderr: Option<String>,
    /// 写：跑过的命令，正在跑的在最后
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<OpStep>,
    /// 写失败后仓库停在一半的操作（合并、变基遇到冲突）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_progress: Option<crate::state::InProgress>,
    /// 写完变基停在哪（冲突、清单里的停下修改、拆分）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rebase: Option<crate::rebase::Paused>,
    /// git 的自动贮藏（`--autostash`）没能放回工作区，留在了贮藏列表里
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub kept_autostash: bool,
    /// 各写操作自己的结果
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

/// 写里跑过的一条命令。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpStep {
    /// 给人看的写法
    pub command: String,
    /// 联网的一步：可以取消
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub net: bool,
    /// 跑完了
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub done: bool,
    /// 退出码；被结束的没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<i32>,
    #[serde(default)]
    pub ms: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub stdout: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub stderr: String,
    /// 两路都有输出时，按到达先后合在一起的（钩子先说的话排在它后来报的错前面）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemState {
    #[default]
    Waiting,
    Running,
    Done,
    /// 不用做或者做不了（没有上游、分离的 HEAD、分叉了不能快进）
    Skipped,
    Failed,
    Cancelled,
}

impl ItemState {
    pub fn finished(self) -> bool {
        !matches!(self, ItemState::Waiting | ItemState::Running)
    }
}

/// `operation.get`、`operation.wait`、`operation.cancel` 的参数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpAsk {
    pub id: String,
}

/// `repo.fetch`、`repo.pull` 的参数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteAsk {
    pub repos: Vec<String>,
    /// 获取时删掉远程已经没有的分支
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prune: bool,
}
