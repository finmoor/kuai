//! 几台主机之间的同步在线上怎么说（`sync.*`）：两台怎么交换，给各端看什么。
//!
//! 分几类（[`Class`]），各自开关。「远程」页的数据怎么合并见 [`crate::replica`]，别的见 [`crate::ledger`]；
//! 界面上怎么写见 [`crate::sync_view`]。

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::ledger::{Class, Fields, HIDDEN, Part};
use crate::replica::{Replica, Roll, Shared, Stamp};

/// 各类的摘要，键是 [`Class::id`]。
pub type Digests = BTreeMap<String, String>;

/// `sync.exchange`：两台互相给的，去回一样。
///
/// 发起的先给摘要；对方回它的摘要，连同和发来的不一样的几类的整份。发起的合并完还和对方不一样，再把这几类的
/// 整份发过去一次。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Exchange {
    /// 说话的这台（机器标识）
    pub from: String,
    /// 它这次运行的号（[`crate::protocol::DaemonInfo::run`]）：分得出克隆出来的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub run: String,
    /// 它的钟（Unix 毫秒）
    #[serde(default)]
    pub now: u64,
    /// 它签名用的公钥
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub roll: Roll,
    /// 两台都开着的几类
    #[serde(default)]
    pub digests: Digests,
    /// 主机名单
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hosts: Option<Shared>,
    /// 「远程」页的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<Shared>,
    /// 别的几类的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<Part>,
    /// 账上有、手上没有的密码（[`crate::ledger::Secret::digest`]）
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub need: BTreeSet<String>,
}

/// `sync.status` 的结果。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Status {
    /// 这台（机器标识）和它的设备码
    pub me: String,
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub digests: Digests,
    /// 各类存着几个密码、令牌，键同上
    #[serde(default)]
    pub secrets: BTreeMap<String, usize>,
    /// 名单里各台最近一次同步的情况
    #[serde(default)]
    pub peers: Vec<Peer>,
    /// 各种有几条，键是种类（[`crate::ledger::PLUGIN`] 这些）；「远程」页的在名单里数
    #[serde(default)]
    pub counts: BTreeMap<String, usize>,
    #[serde(default)]
    pub items: Vec<Item>,
    /// 各类最近的更改，键是 [`Class::id`]；「远程」页的从名单里看
    #[serde(default)]
    pub changes: BTreeMap<String, Vec<Change>>,
    /// 它们改的直接用：和这台直接连过的
    #[serde(default)]
    pub logins: BTreeSet<String>,
    /// 核对过设备码的
    #[serde(default)]
    pub trusted: BTreeSet<String>,
    /// 各台能不能登录其他主机（机器标识），照这台听的；没有的是没人说过
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub passes: BTreeMap<String, crate::pass::PassState>,
    /// 请求登录其他主机、还没人答复的几台（机器标识）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asks: Vec<String>,
    /// 在别处被移除了，名单已经清掉
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub out: bool,
    /// 要允许登录其他主机，等连上的几台（名单里的编号）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wishes: Vec<String>,
    /// 公钥等着以管理员身份写进、删掉的几台（机器标识）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waiting: Vec<String>,
    /// 和另一台主机的标识相同、暂停了同步的（机器标识，可以是这台自己）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub twins: Vec<String>,
    /// 这台这次运行的号，换标识（`host.renew`）时带上
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub run: String,
}

impl Status {
    /// `machine` 可连接其他主机。本机是没人说过不行就行：替它作证的都不在了，它自己听不到
    pub fn able(&self, machine: &str) -> bool {
        match self.passes.get(machine) {
            Some(state) => *state == crate::pass::PassState::Login,
            None => machine == self.me,
        }
    }
}

impl Status {
    /// `machine` 的更改直接采用。
    pub fn trusts(&self, machine: &str) -> bool {
        self.logins.contains(machine) || self.trusted.contains(machine)
    }
}

/// 名单里的一台同步得怎么样。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Peer {
    /// 名单里的 id
    pub server: String,
    /// 它的机器标识（连上过才知道）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub machine: String,
    /// 最近一次交换成功的时刻（Unix 毫秒）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok_at: Option<u64>,
    /// 最近一次失败的原因（成功以后清掉）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 失败是因为它的 Kuai 版本不一样
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub old: bool,
}

/// 和各台不一样的一条。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub key: String,
    pub name: String,
    pub state: State,
    /// 最后是谁、什么时候改的；[`Pick::seen`] 带着它
    #[serde(default)]
    pub at: Stamp,
    /// 这台在用的；这台没有的是 None。密码类的只写有没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<Fields>,
    /// 各台的；删了的是 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agreed: Option<Fields>,
    /// 还没换上的原因；空着是正在做
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
    /// 说是 [`Self::at`] 那台改的，没法核实：这台没和它直接连过、没核对过设备码，或者签名不对
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unsure: bool,
}

/// 怎么个不一样。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// 别处改的，还没核对过那台的设备码
    #[default]
    Pending,
    /// 要换上，还没换好（插件在下载、下载不成）
    Working,
    /// 这台不参与，用自己的
    Alone,
}

/// 一处更改。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    /// Unix 毫秒
    pub at: u64,
    /// 在哪台改的（机器标识）
    pub by: String,
    pub did: Did,
    /// 改的是哪一条（[`crate::ledger::key`]），叫什么
    pub key: String,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Did {
    Add,
    Edit,
    Remove,
    Merge,
}

/// 对一条说怎么办：`sync.adopt`、`sync.restore`、`sync.leave`、`sync.join` 的参数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pick {
    pub key: String,
    /// 看到的是哪次改动（[`Item::at`]）：后来又变了的不算
    #[serde(default)]
    pub seen: Stamp,
    /// `sync.join`：各台换成这台的
    #[serde(default)]
    pub mine: bool,
}

/// `sync.trust`：`machine` 的更改以后直接采用，或者不再直接采用。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trust {
    pub machine: String,
    pub on: bool,
    /// 用户看到的设备码。写了就核对；没直接连过的主机一定要写
    #[serde(default)]
    pub code: String,
}

/// `sync.forget`：不用了的主机，从同步里去掉（[`crate::replica::Replica::forget`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Forget {
    pub machine: String,
}

/// `sync.vouch`：用户在这台电脑的 Kuai 里、在 `by` 的窗口上把 `key` 改成了 `now`（None 是删了）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Vouch {
    pub by: String,
    pub key: String,
    #[serde(default)]
    pub now: Option<Fields>,
}

/// 公钥的设备码：给人核对的，四个一组。
pub fn code(key: &str) -> String {
    if key.is_empty() {
        return String::new();
    }
    let hash = Sha256::digest(key.as_bytes());
    let text: String = (hash.iter().take(8))
        .map(|byte| format!("{byte:02X}"))
        .collect();
    let groups: Vec<&str> = (0..4).map(|at| &text[at * 4..at * 4 + 4]).collect();
    groups.join("-")
}

/// 给各端看的字段：密码类的只写有没有。
pub fn shown(fields: &Fields) -> Fields {
    (fields.iter())
        .map(|(name, value)| match name.starts_with(HIDDEN) {
            true => (name.clone(), true.into()),
            false => (name.clone(), value.clone()),
        })
        .collect()
}

/// `a`、`b` 两台都开着的几类。
pub fn both(replica: &Replica, a: &str, b: &str) -> BTreeSet<Class> {
    (Class::ALL.into_iter())
        .filter(|class| replica.on(*class, a) && replica.on(*class, b))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 设备码_四组() {
        assert_eq!(code(""), "");
        let one = code("AAAA");
        assert_eq!(one.len(), 19);
        assert!(one.split('-').all(|part| part.len() == 4));
        assert_ne!(one, code("AAAB"));
    }

    #[test]
    fn 密码类的不给摘要() {
        let fields = Fields::from([
            ("set.url".to_string(), "http://a".into()),
            ("hid.token".to_string(), "0a1b".into()),
        ]);
        let shown = serde_json::to_string(&shown(&fields)).unwrap();
        assert_eq!(shown, r#"{"hid.token":true,"set.url":"http://a"}"#);
    }
}
