//! 几台主机之间保持一致的配置：插件、预设、通知、托管平台、界面。它们各存在自己的地方，这里是共用的一本账。
//! 设计见私有文档库 `design/sync/`。SSH 的数据直接在名单里合并（[`crate::replica`]），不进这里。
//!
//! 账上（[`Ledger::rows`]）是各台商量好的样子，这台在用的平时和它一样。
//!
//! - **这台改了**（[`Ledger::record`]）：拿在用的和上次的比，变了的盖上时间戳。
//! - **别处改了**（[`Ledger::merge`]）：只并进账里，在用的不动；[`Ledger::steps`] 说要换哪几条、换成什么，
//!   换好一条 [`Ledger::applied`] 一条。
//! - **怎么合并**：每个字段取后改的。拆开就不对的（命令和它的配置目录、地址和令牌）是一组，整组取后改的。
//!   删除和修改也取后发生的。合并和先后、次数无关，几台怎么转达都得到同一份。
//! - **谁改的**：每组带着改它的那台的签名（[`Seal`]），界面上写是谁改的。名单里的主机都信得过：加成主机就是
//!   完全信任它，它改的、转达的直接用。
//! - **读不出来的**（[`Aside::blind`]）：做它的插件没装着。只记别处的，这台的照上次那样算，读得出来了再对。
//! - **原来就有的**（[`Ledger::fresh`]）：头一次同步以前各存各的。同一条两台各写了各的（[`clash`]），先和别的主机
//!   对过的、先建的作数，另一台换成它的（换以前整份备份过，见 kuaid 的 `replica::config`）。

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use crate::replica::{AHEAD, Meta, Stamp};
use crate::span::{HOSTS, WAS};

/// 一条记录的各个字段。密码类的（名字以 [`HIDDEN`] 开头）记的是 [`Secret::digest`]，值另外传。
pub type Fields = BTreeMap<String, Value>;

/// 填的设置、参数：字段名是它加上格子的名字。
pub const VALUE: &str = "set.";
/// 密码类的格子。
pub const HIDDEN: &str = "hid.";
/// 插件共用数据的格子：名字是插件起的，和这里认得的分开。
pub const OWN: &str = "val.";
/// 通知渠道开着。
pub const ON: &str = "on";

/// 同步的几类：各算各的摘要，不一样的那类才整份交换。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    /// 主机名单（[`crate::store::Store::servers`]），见 [`crate::replica`]
    Hosts,
    /// 「远程」页的数据，见 [`crate::replica`]
    Ssh,
    Plugins,
    Presets,
    Notify,
    Forges,
    /// MCP 服务的清单（[`crate::mcp`]）
    Mcp,
    /// 技能（[`crate::skills`]）
    Skills,
    /// 项目记忆（[`crate::memory`]）
    Memory,
    /// 电脑版的外观、终端、快捷键
    Look,
}

impl Class {
    pub const ALL: [Class; 10] = [
        Class::Hosts,
        Class::Ssh,
        Class::Plugins,
        Class::Presets,
        Class::Notify,
        Class::Forges,
        Class::Mcp,
        Class::Skills,
        Class::Memory,
        Class::Look,
    ];

    /// 命令行、接口里的写法。
    pub fn id(self) -> &'static str {
        match self {
            Class::Hosts => "hosts",
            Class::Ssh => "ssh",
            Class::Plugins => "plugins",
            Class::Presets => "presets",
            Class::Notify => "notify",
            Class::Forges => "forges",
            Class::Mcp => "mcp",
            Class::Skills => "skills",
            Class::Memory => "memory",
            Class::Look => "look",
        }
    }

    pub fn find(id: &str) -> Option<Class> {
        Class::ALL.into_iter().find(|class| class.id() == id)
    }
}

/// 插件源，编号是 [`crate::library::key`]。
pub const SOURCE: &str = "src";
/// 装着的插件，编号是插件名。
pub const PLUGIN: &str = "plg";
/// 插件的共用数据（`host.share.*`），编号是「插件名/它自己起的编号」。
pub const SHARE: &str = "shr";
/// 插件的设置里各台各填各的几格（路径、命令），编号是「插件名/机器标识」。
pub const PLACE: &str = "plc";
/// 自己加的预设。
pub const PRESET: &str = "pre";
/// 默认预设，只有一条。
pub const DEFAULT: &str = "def";
/// 通知渠道。
pub const CHANNEL: &str = "not";
/// 托管平台，编号是主机名。
pub const FORGE: &str = "frg";
/// MCP 服务。
pub const MCP: &str = "mcp";
/// 同意往哪几家程序自己的 MCP 配置里写，只有一条：程序的编号 → true。
pub const MCP_SET: &str = "mcs";
/// 技能，编号是名称。
pub const SKILL: &str = "skl";
/// 项目记忆，编号是「项目的编号-名称」。
pub const MEMORY: &str = "mem";
/// 记忆的开关、使用范围、自动整理，只有一条。
pub const MEMORY_SET: &str = "mst";
/// 用户选的哪些项目共用、分开（[`crate::project`]）：`to-<编号>` 并到哪个，`at-<哪台的哪个目录>` 是哪个编号。
pub const PROJECT: &str = "prj";
/// 界面设置，编号是 [`crate::look::Part::id`]。
pub const LOOK: &str = "ui";

/// 插件的那组字段：从哪来、哪一次提交。
pub const CODE: &str = "code";
/// MCP 服务的名称那一组。
const NAME: &str = "name";

/// 一种记录。
#[derive(Debug, PartialEq, Eq)]
pub struct Kind {
    /// 记录的键是「种类:编号」（[`key`]）
    pub id: &'static str,
    pub class: Class,
    /// 整组算一个改动、带签名的：组名和它的字段（`set.*` 是这样开头的全部）。不在组里的字段各算各的，
    /// 谁改的都直接用
    groups: &'static [(&'static str, &'static [&'static str])],
}

/// 先后是换的先后：装插件先要有插件源。
///
/// 各台的这张表要一样：加了种类、字段，改了分组，`sync.exchange` 的名字跟着换（加上版本号），两边不一样的不
/// 互相同步，等另一台也更新。
const KINDS: [Kind; 15] = [
    Kind {
        id: SOURCE,
        class: Class::Plugins,
        groups: &[
            ("to", &["url", "kind", "header"]),
            ("auto", &["auto"]),
            ("login", &["hid.*"]),
        ],
    },
    Kind {
        id: PLUGIN,
        class: Class::Plugins,
        groups: &[
            (CODE, &["source", "path", "commit", "tree", "version"]),
            ("values", &["set.*", "hid.*"]),
        ],
    },
    Kind {
        id: SHARE,
        class: Class::Plugins,
        groups: &[],
    },
    Kind {
        id: PLACE,
        class: Class::Plugins,
        groups: &[],
    },
    Kind {
        id: PRESET,
        class: Class::Presets,
        groups: &[(
            "run",
            &[
                "command",
                "resume",
                "program",
                "home",
                "background",
                "runner",
            ],
        )],
    },
    Kind {
        id: DEFAULT,
        class: Class::Presets,
        groups: &[],
    },
    Kind {
        id: CHANNEL,
        class: Class::Notify,
        groups: &[("to", &["plugin", "channel", "set.*", "hid.*"])],
    },
    Kind {
        id: FORGE,
        class: Class::Forges,
        groups: &[("to", &["forge", "set.*", "hid.*"])],
    },
    Kind {
        id: MCP,
        class: Class::Mcp,
        // 都要核对：别的主机放宽了带给谁，和换了命令一样。各算各的：一台改名、一台关掉一家，两样都留下
        groups: &[
            ("run", &["run", "vars", "client", "from", "hid.*"]),
            (NAME, &["name"]),
            ("off", &["off"]),
            ("only", &["only"]),
        ],
    },
    Kind {
        id: MCP_SET,
        class: Class::Mcp,
        groups: &[],
    },
    Kind {
        id: SKILL,
        class: Class::Skills,
        // 换了内容要核对；开关各改各的
        groups: &[("run", &["url", "path", "branch", "commit", "tree"])],
    },
    // 在记忆的前面：收记忆时已经知道哪几个是一起的
    Kind {
        id: PROJECT,
        class: Class::Memory,
        groups: &[("id", &["id"])],
    },
    Kind {
        id: MEMORY_SET,
        class: Class::Memory,
        groups: &[],
    },
    Kind {
        id: MEMORY,
        class: Class::Memory,
        // 一条算一个改动；被盖掉的几份（`other.*`）一份一份算
        groups: &[(
            "note",
            &[
                "about", "kind", "text", "at", "by", "quote", "title", "host", "past", "archived",
                "pinned",
            ],
        )],
    },
    Kind {
        id: LOOK,
        class: Class::Look,
        groups: &[],
    },
];

impl Kind {
    /// 键 `key` 的种类；不认得的（新版本加的、写坏了的）是 None。
    pub fn of(key: &str) -> Option<&'static Kind> {
        let (id, rest) = key.split_once(':')?;
        let known = match id {
            DEFAULT => rest == "default",
            MEMORY_SET | MCP_SET => rest == "all",
            LOOK => crate::look::Part::find(rest).is_some(),
            SHARE | PLACE => {
                (rest.split_once('/')).is_some_and(|(a, b)| !a.is_empty() && !b.is_empty())
            }
            _ => !rest.is_empty(),
        };
        KINDS.iter().find(|kind| known && kind.id == id)
    }

    /// 字段 `field` 归哪一组。
    fn group(&self, field: &str) -> Option<&'static str> {
        (self.groups.iter())
            .find(|(_, fields)| {
                fields.iter().any(|one| match one.strip_suffix('*') {
                    Some(start) => field.starts_with(start),
                    None => *one == field,
                })
            })
            .map(|(name, _)| *name)
    }

    fn names(&self) -> impl Iterator<Item = &'static str> {
        self.groups.iter().map(|(name, _)| *name)
    }

    /// `fields` 里归 `group` 的。
    pub fn part(&self, group: &str, fields: &Fields) -> Fields {
        (fields.iter())
            .filter(|(name, _)| self.group(name) == Some(group))
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect()
    }

    /// `fields` 里归 `group` 的整组换成 `with` 里的。
    fn swap(&self, group: &str, fields: &mut Fields, with: &Fields) {
        fields.retain(|name, _| self.group(name) != Some(group));
        fields.extend(self.part(group, with));
    }
}

/// 这台在用的一条。
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub key: String,
    pub fields: Fields,
    /// 什么时候有的（Unix 毫秒）；不知道的是 None
    pub since: Option<u64>,
}

/// 记录的键。
pub fn key(kind: &str, id: &str) -> String {
    format!("{kind}:{id}")
}

/// 键里的编号。
pub fn id_of(key: &str) -> &str {
    key.split_once(':').map_or(key, |(_, id)| id)
}

/// 一组字段最后一次是谁、什么时候改的，和那台的签名。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seal {
    pub at: Stamp,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sig: String,
}

/// 账上的一条。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Row {
    #[serde(default)]
    pub fields: Fields,
    /// 不在组里的字段的时间戳
    pub meta: Meta,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub seals: BTreeMap<String, Seal>,
}

impl Row {
    /// 最后一次改动的时间戳。
    pub fn latest(&self) -> &Stamp {
        (self.seals.values()).fold(self.meta.latest(), |last, seal| last.max(&seal.at))
    }

    /// 同 [`Self::latest`]，升级时补上的（各台原来用没用着）不算改过：别处删了的，不因为这台晚升级又回来。
    fn lived(&self) -> &Stamp {
        let fields = self.meta.fields.iter();
        let last = (fields.filter(|(name, _)| !name.starts_with(WAS)))
            .fold(&self.meta.base, |last, (_, at)| last.max(at));
        (self.seals.values()).fold(last, |last, seal| last.max(&seal.at))
    }

    fn seal(&mut self, kind: &Kind, key: &str, group: &str, at: &Stamp, hand: &Hand) {
        let text = text_of(key, group, at, &kind.part(group, &self.fields));
        let seal = Seal {
            at: at.clone(),
            sig: (hand.sign)(&text),
        };
        self.seals.insert(group.to_string(), seal);
    }

    /// 时间戳都没写坏，没晚过 `limit`。
    fn sound(&self, limit: u64) -> bool {
        self.latest().max(self.meta.born()).at <= limit && !self.meta.base.by.is_empty()
    }
}

/// 删了的一条：什么时候删的、叫什么，删它的那台的签名。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grave {
    #[serde(flatten)]
    pub seal: Seal,
    /// 删的是什么时候加的那条
    #[serde(default)]
    pub born: Stamp,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
}

/// 并掉的一条：并进了哪条（编号）、叫什么，并它的那台的签名。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fold {
    #[serde(flatten)]
    pub seal: Seal,
    pub to: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
}

/// 删除、并掉在 [`text_of`] 里的「组名」。
const BURIED: &str = "-";
const FOLDED: &str = ">";

/// 一类里记账时要单独对待的，每次记账以前给（[`Ledger::aside`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Aside {
    /// 在用的不能给别处用：正在开发的插件这类
    pub apart: BTreeSet<String>,
    /// 现在读不出来：做它的插件没装着
    pub blind: BTreeSet<String>,
    /// 和上次的不一样，但不是用户改的：令牌找不到了，插件连数据一起删过
    pub lost: BTreeSet<String>,
}

/// 一台主机的账。[`rows`](Self::rows)、[`gone`](Self::gone)、[`merged`](Self::merged) 各台一样，别的只归这台。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Ledger {
    #[serde(default)]
    pub rows: BTreeMap<String, Row>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub gone: BTreeMap<String, Grave>,
    /// 各台各自加的一样的两条，并掉的那条的键 → 留下的
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub merged: BTreeMap<String, Fold>,
    /// 发过、见过的最大的时间戳（毫秒）
    #[serde(default)]
    pub clock: u64,
    /// 在用的和账上不一样的几条：在用的是什么（这台没有的是 None）
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    held: BTreeMap<String, Option<Fields>>,
    /// 这台现在参与不了的（[`Aside::apart`]）
    #[serde(skip)]
    apart: BTreeSet<String>,
    /// 现在读不出来的（[`Aside::blind`]）：不算这台改的，也不换
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    blind: BTreeSet<String>,
    /// 上次读不出来、这次读得出来了的
    #[serde(skip)]
    back: BTreeSet<String>,
    /// [`Aside::lost`]
    #[serde(skip)]
    lost: BTreeSet<String>,
    /// 原来就有、还没和别的主机对过的
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    fresh: BTreeSet<String>,
    /// 记过账的几类
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    known: BTreeSet<Class>,
}

/// 传给别的主机的一份。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Part {
    #[serde(default)]
    pub rows: BTreeMap<String, Row>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub gone: BTreeMap<String, Grave>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub merged: BTreeMap<String, Fold>,
    /// 给的那台原来就有、还没和别的主机对过的
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub fresh: BTreeSet<String>,
    /// 密码类的值，键是 [`Secret::digest`]
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub secrets: BTreeMap<String, Secret>,
}

/// 一个密码、令牌。
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Secret {
    pub value: String,
    /// 对哪里作数（连的地址变了就不再交出去）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub binding: String,
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(…)")
    }
}

impl Secret {
    /// 记在账上的：值、对哪里作数都一样才一样，各台算出来一样。
    pub fn digest(&self) -> String {
        hash(&[&self.value, &self.binding])
    }
}

/// 在用的要这样换。
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub key: String,
    /// 现在在用的；没有是 None
    pub from: Option<Fields>,
    /// 换成；None 是删掉
    pub to: Option<Fields>,
    /// 并进了哪一条（编号）：引用它的改指那条
    pub into: Option<String>,
}

/// 这台的身份：盖时间戳、签名用。
pub struct Hand<'a> {
    /// 机器标识
    pub me: &'a str,
    /// 现在（Unix 毫秒）
    pub wall: u64,
    pub sign: &'a dyn Fn(&str) -> String,
}

/// 签的内容：哪条的哪组、谁、什么时候、改成了什么。
fn text_of(key: &str, group: &str, at: &Stamp, part: &Fields) -> String {
    let body = hash(&[&canonical_map(part.iter())]);
    format!("kuai-sync\n{key}\n{group}\n{}.{}\n{body}", at.at, at.by)
}

/// 并掉的签的内容：并进了哪条。
fn folds_to(to: &str) -> Fields {
    Fields::from([("to".to_string(), Value::from(to))])
}

/// 字段按名字排的 JSON：各台写出来一样。
fn canonical(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let sorted: BTreeMap<&String, &Value> = map.iter().collect();
            canonical_map(sorted.into_iter())
        }
        Value::Array(list) => {
            let body: Vec<String> = list.iter().map(canonical).collect();
            format!("[{}]", body.join(","))
        }
        other => other.to_string(),
    }
}

fn canonical_map<'a>(sorted: impl Iterator<Item = (&'a String, &'a Value)>) -> String {
    let body: Vec<String> = sorted
        .map(|(name, value)| format!("{}:{}", Value::from(name.as_str()), canonical(value)))
        .collect();
    format!("{{{}}}", body.join(","))
}

fn hash(parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update((part.len() as u64).to_le_bytes());
        hasher.update(part.as_bytes());
    }
    (hasher.finalize().iter().take(16))
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// 用在哪几台（[`crate::span::Span`]）的几格。内置预设这些在各台是各自新加的一条，没写这一格的不是删了它：照没有
/// 时间戳的算，不照整条的。
fn is_span(name: &str) -> bool {
    name == HOSTS || name.starts_with(WAS)
}

/// 没写的字段是没设过，不是删了（删了的有自己的时间戳）：用在哪几台、记忆的开关、同意写配置的程序、默认预设和先后这些，两台凑起来。
fn is_open(kind: &Kind, name: &str) -> bool {
    [MEMORY_SET, MCP_SET, DEFAULT].contains(&kind.id) || is_span(name)
}

/// 两份不在组里的字段合并：每个取后改的。时间戳一样、内容不一样的（不该有）挑法固定，各台结果一样。
fn merge_plain(kind: &Kind, mine: &mut Row, theirs: &Row) {
    let names: BTreeSet<String> = (mine.fields.keys())
        .chain(theirs.fields.keys())
        .chain(mine.meta.fields.keys())
        .chain(theirs.meta.fields.keys())
        .filter(|name| kind.group(name).is_none())
        .cloned()
        .collect();
    let base = (&mine.meta.base).max(&theirs.meta.base).clone();
    let born = mine.meta.born().min(theirs.meta.born()).clone();
    let mut stamps = BTreeMap::new();
    let none = Stamp::default();
    let of = |row: &Row, name: &str| -> Stamp {
        let silent = !row.fields.contains_key(name) && !row.meta.fields.contains_key(name);
        match silent && is_open(kind, name) {
            true => none.clone(),
            false => row.meta.of(name).clone(),
        }
    };
    for name in names {
        let (a, b) = (of(mine, &name), of(theirs, &name));
        let (old, new) = (mine.fields.get(&name), theirs.fields.get(&name));
        let text = |value: Option<&Value>| value.map(canonical);
        let later = b > a || (b == a && text(new) > text(old));
        let at = a.max(b);
        if later {
            match new.cloned() {
                Some(value) => mine.fields.insert(name.clone(), value),
                None => mine.fields.remove(&name),
            };
        }
        if at > base || (is_open(kind, &name) && at != none) {
            stamps.insert(name, at);
        }
    }
    mine.meta = Meta {
        born: (born != base).then_some(born),
        base,
        fields: stamps,
    };
}

/// 两份同一条合并：组整组取后改的。
fn merge_row(kind: &Kind, mine: &mut Row, theirs: &Row) {
    merge_plain(kind, mine, theirs);
    for (group, seal) in &theirs.seals {
        let later = match mine.seals.get(group) {
            None => true,
            Some(kept) if seal.at == kept.at => {
                let text = |row: &Row| canonical_map(kind.part(group, &row.fields).iter());
                (text(theirs), &seal.sig) > (text(mine), &kept.sig)
            }
            Some(kept) => seal.at > kept.at,
        };
        if later {
            kind.swap(group, &mut mine.fields, &theirs.fields);
            mine.seals.insert(group.clone(), seal.clone());
        }
    }
}

/// 原来就有的同一条，两台是不是各写了各的（取后改的会盖掉一台的）。一台没填的、同一个插件的两个版本不算。
fn clash(kind: &Kind, a: &Fields, b: &Fields) -> bool {
    if kind.id == LOOK {
        return (a.iter()).any(|(name, value)| b.get(name).is_some_and(|other| other != value));
    }
    if [MCP_SET, SHARE, PLACE].contains(&kind.id) {
        return false;
    }
    if kind.id == MEMORY_SET {
        // 使用范围是几个项目的一台、是全部的一台，凑不到一起；别的凑起来
        return a.get("picked") != b.get("picked");
    }
    if kind.id == DEFAULT {
        // 先后不算：只有一台设过默认预设的，留着它
        let set = |fields: &Fields| fields.get("preset").cloned();
        return set(a).is_some() && set(b).is_some() && set(a) != set(b);
    }
    if kind.groups.is_empty() {
        return a != b;
    }
    if kind.id == PRESET && a.get("name") != b.get("name") {
        return true;
    }
    kind.names().any(|group| {
        let (a, b) = (kind.part(group, a), kind.part(group, b));
        if a == b || a.is_empty() || b.is_empty() {
            return false;
        }
        match (kind.id, group) {
            (SOURCE, _) => false,
            (PLUGIN, CODE) => ["source", "path"]
                .iter()
                .any(|one| a.get(*one) != b.get(*one)),
            _ => true,
        }
    })
}

/// 认重复用的特征：不同主机各自加的、特征一样的并成一条。不认重复的种类是 None。
fn identity(kind: &Kind, key: &str, fields: &Fields) -> Option<String> {
    match kind.id {
        // 内置的只认编号：账上没有它们的内容，看着都一样
        PRESET if id_of(key).starts_with(crate::preset::CUSTOM) => {
            let name = fields.get("name").map(canonical).unwrap_or_default();
            Some(name + &canonical_map(kind.part("run", fields).iter()))
        }
        CHANNEL => Some(canonical_map(kind.part("to", fields).iter())),
        _ => None,
    }
}

/// 界面上叫什么：`name` 是账上记的（[`name_of`]）。默认预设没有名字，插件源是它的地址。
pub fn called(key: &str, name: &str) -> String {
    match key.split_once(':') {
        Some((PLUGIN | FORGE | LOOK, id)) => id.to_string(),
        // 它们的编号给人看没有意思，写是哪个插件的
        Some((SHARE | PLACE, id)) => id.split('/').next().unwrap_or_default().to_string(),
        Some((DEFAULT, _)) => String::new(),
        Some((_, id)) if name.is_empty() => id.to_string(),
        _ => name.to_string(),
    }
}

/// 一条叫什么（删了以后还要写）。没起名字的通知渠道是「插件/编号」。
pub fn name_of(fields: &Fields) -> String {
    let text = |name: &str| {
        let text = fields.get(name).and_then(Value::as_str);
        text.filter(|text| !text.trim().is_empty())
    };
    let named = ["name", "url", "forge"].into_iter().find_map(text);
    match (named, text("plugin"), text("channel")) {
        (None, Some(plugin), Some(channel)) => format!("{plugin}/{channel}"),
        (named, ..) => named.unwrap_or_default().to_string(),
    }
}

/// 两台原来各改各的同一个预设 `key`，让出编号的那台把自己那份另起一条：编号后面加上内容的散列。
fn split_of(key: &str, fields: &Fields) -> String {
    format!("{key}-{}", &hash(&[&canonical_map(fields.iter())])[..6])
}

/// [`split_of`] 反过来：预设 `id` 是从哪个编号分出来的。
pub fn split_from(id: &str) -> Option<&str> {
    let (from, tail) = id.rsplit_once('-')?;
    let hashed = tail.len() == 6 && tail.bytes().all(|c| c.is_ascii_hexdigit());
    (hashed && from.contains('-')).then_some(from)
}

impl Ledger {
    /// 升级成共用以前关着同步的几类（`off`）、单独不参与的几条（`alone`）：这台各写各的，忘掉重来，当作头一次记
    /// （[`Self::fresh`]）。
    pub fn reopen(&mut self, off: &BTreeSet<Class>, alone: &BTreeSet<String>) {
        let left = |key: &String| !within(key, off) && !alone.contains(key);
        self.rows.retain(|key, _| left(key));
        self.gone.retain(|key, _| left(key));
        self.held.retain(|key, _| left(key));
        self.merged.retain(|key, _| !within(key, off));
        self.known.retain(|class| !off.contains(class));
        // 刚读得出来的就是原来就有的
        let alone = alone.iter().filter(|key| !within(key, off)).cloned();
        self.blind.extend(alone);
    }

    /// 读进来以后先调：MCP 的名称、带给谁原来和命令是一组，那时的签名对不上现在的分组。这一类忘掉重来，当作头一次记
    /// （[`Self::fresh`]），各台一样的照样并上。
    pub fn regroup(&mut self) {
        let is = |key: &str| Kind::of(key).is_some_and(|kind| kind.id == MCP);
        if !(self.rows.iter()).any(|(key, row)| is(key) && !row.seals.contains_key(NAME)) {
            return;
        }
        self.rows.retain(|key, _| !is(key));
        self.gone.retain(|key, _| !is(key));
        self.held.retain(|key, _| !is(key));
        self.known.remove(&Class::Mcp);
    }

    /// 发下一个时间戳。
    fn next(&mut self, hand: &Hand) -> Stamp {
        self.clock = hand.wall.max(self.clock + 1);
        Stamp {
            at: self.clock,
            by: hand.me.to_string(),
        }
    }

    /// 这台在用的。
    pub fn used(&self, key: &str) -> Option<&Fields> {
        match self.held.get(key) {
            Some(used) => used.as_ref(),
            None => self.rows.get(key).map(|row| &row.fields),
        }
    }

    /// 记下在用的是 `used`：和账上一样的不用另记。
    fn hold(&mut self, key: &str, used: Option<Fields>) {
        if self.rows.get(key).map(|row| &row.fields) == used.as_ref() {
            self.held.remove(key);
        } else {
            self.held.insert(key.to_string(), used);
        }
    }

    /// 这台现在加的一条。
    fn add(&mut self, kind: &Kind, key: &str, fields: Fields, at: &Stamp, hand: &Hand) {
        let mut row = Row {
            fields,
            meta: Meta {
                base: at.clone(),
                ..Meta::default()
            },
            seals: BTreeMap::new(),
        };
        // 界面设置各台本来就都有，没写的是还没改过，不是删了：别处写了的留着别处的
        if kind.id == LOOK {
            let stamps = row.fields.keys().map(|name| (name.clone(), at.clone()));
            row.meta = Meta {
                fields: stamps.collect(),
                born: Some(at.clone()),
                base: Stamp {
                    at: 0,
                    by: at.by.clone(),
                },
            };
        }
        for group in kind.names() {
            // 没填的不算改动：别处填了的留着别处的
            if !kind.part(group, &row.fields).is_empty() {
                row.seal(kind, key, group, at, hand);
            }
        }
        self.rows.insert(key.to_string(), row);
        self.gone.remove(key);
    }

    /// 这台现在删了一条。
    fn bury(&mut self, key: &str, name: String, at: &Stamp, hand: &Hand) {
        let born = match (self.rows.remove(key), self.gone.get(key)) {
            (Some(row), _) => row.meta.born().clone(),
            (None, Some(grave)) => grave.born.clone(),
            (None, None) => Stamp::default(),
        };
        self.fresh.remove(key);
        let seal = Seal {
            at: at.clone(),
            sig: (hand.sign)(&text_of(key, BURIED, at, &Fields::new())),
        };
        self.gone
            .insert(key.to_string(), Grave { seal, born, name });
    }

    /// 账上的 `key` 照这台现在的 `now` 改，只动和 `used` 不一样的。
    fn edit(
        &mut self,
        kind: &Kind,
        key: &str,
        (used, now): (Option<&Fields>, &Fields),
        at: &Stamp,
        hand: &Hand,
    ) {
        let Some(row) = self.rows.get_mut(key) else {
            return self.add(kind, key, now.clone(), at, hand);
        };
        let empty = Fields::new();
        let old = used.unwrap_or(&empty);
        for name in old.keys().chain(now.keys()) {
            if kind.group(name).is_some() || old.get(name) == now.get(name) {
                continue;
            }
            match now.get(name) {
                Some(value) => row.fields.insert(name.clone(), value.clone()),
                None => row.fields.remove(name),
            };
            row.meta.fields.insert(name.clone(), at.clone());
        }
        for group in kind.names() {
            // 这台原来没有、别处加的，这台自己也加了：没填的（设置）留着别处的
            if kind.part(group, old) != kind.part(group, now) {
                kind.swap(group, &mut row.fields, now);
                row.seal(kind, key, group, at, hand);
            }
        }
    }

    /// 记账以前：`class` 类里这次单独对待的是这些。
    pub fn aside(&mut self, class: Class, now: Aside) {
        let other = |key: &String| Kind::of(key).is_some_and(|kind| kind.class != class);
        let back = (self.blind.iter())
            .filter(|key| !other(key) && !now.blind.contains(*key))
            .cloned()
            .collect();
        for (mine, now) in [
            (&mut self.apart, now.apart),
            (&mut self.blind, now.blind),
            (&mut self.back, back),
            (&mut self.lost, now.lost),
        ] {
            mine.retain(other);
            mine.extend(now);
        }
    }

    /// 这台 `class` 类在用的是 `now`（照列表的先后）：和上次的不一样就是这台改的，盖上时间戳。返回改没改。
    ///
    /// 头一次记的是原来就有的（[`Self::fresh`]）。读不出来的时候不要调：少了的会当成删了。
    pub fn record(&mut self, class: Class, now: &[Item], hand: &Hand) -> bool {
        let now: Vec<&Item> = (now.iter())
            .filter(|item| Kind::of(&item.key).is_some_and(|kind| kind.class == class))
            .collect();
        if self.known.insert(class) {
            // 不知道什么时候有的，先后照列表的
            self.clock = hand.wall.max(self.clock + now.len() as u64 + 1);
            let first = self.clock - now.len() as u64;
            for (index, item) in now.iter().enumerate() {
                if self.apart.contains(&item.key) {
                    self.hold(&item.key, Some(item.fields.clone()));
                    continue;
                }
                let listed = first + index as u64;
                let at = Stamp {
                    at: item.since.map_or(listed, |since| since.clamp(1, listed)),
                    by: hand.me.to_string(),
                };
                let kind = Kind::of(&item.key).expect("上面挑过");
                self.add(kind, &item.key, item.fields.clone(), &at, hand);
                self.fresh.insert(item.key.clone());
            }
            return true;
        }
        let here: BTreeMap<&String, &Fields> =
            (now.iter()).map(|item| (&item.key, &item.fields)).collect();
        let mut keys: Vec<String> = now.iter().map(|item| item.key.clone()).collect();
        let rest: BTreeSet<&String> = self.rows.keys().chain(self.held.keys()).collect();
        keys.extend(
            (rest.into_iter())
                .filter(|key| Kind::of(key).is_some_and(|kind| kind.class == class))
                .filter(|key| !here.contains_key(key))
                .cloned(),
        );
        // 一次改动用同一个时间戳
        let mut stamp: Option<Stamp> = None;
        for key in keys {
            if self.blind.contains(&key) {
                continue;
            }
            let kind = Kind::of(&key).expect("上面挑过");
            let used = self.used(&key).cloned();
            let now = here.get(&key).copied();
            if used.as_ref() == now {
                continue;
            }
            // 和账上的一样：换好了，账还没存下就断了电；或者这台自己改成了一样的
            let agreed = self.rows.get(&key).map(|row| &row.fields) == now;
            // 不是这台改的：之后照账上的补回来（[`Self::steps`]）
            if agreed || self.apart.contains(&key) || self.lost.contains(&key) {
                self.hold(&key, now.cloned());
                continue;
            }
            // 早就有的，一直读不出来：不是刚加的，照原来就有的来，不盖掉别处的。界面设置也是原来就有的，电脑版
            // 头一次打开才报来
            let back = self.back.contains(&key);
            if let (None, Some(now), true) = (&used, now, back || kind.id == LOOK) {
                if let Some(row) = self.rows.get(&key) {
                    if back || clash(kind, &row.fields, now) {
                        self.hold(&key, Some(now.clone()));
                        continue;
                    }
                } else {
                    self.fresh.insert(key.clone());
                }
            }
            let at = match &stamp {
                Some(at) => at.clone(),
                None => {
                    let at = self.next(hand);
                    stamp.insert(at).clone()
                }
            };
            match now {
                Some(now) => self.edit(kind, &key, (used.as_ref(), now), &at, hand),
                None => {
                    let name = used.as_ref().map(name_of).unwrap_or_default();
                    self.bury(&key, name, &at, hand);
                }
            }
            self.hold(&key, now.cloned());
        }
        stamp.is_some()
    }

    /// 记账以前：在用的 `now` 和上次的不一样，但不是这台改的，之后照账上的补回来（[`Self::steps`]）。
    ///
    /// 存它们的文件丢了、坏了的，会整种都没有，或者填的值没了几样。`old` 是文件换回了以前的一份：哪条不一样
    /// 都不算这台改的。
    pub fn recover(&mut self, class: Class, now: &[Item], old: bool) {
        let here: BTreeMap<&str, &Fields> = (now.iter())
            .map(|item| (item.key.as_str(), &item.fields))
            .collect();
        let kind_of = |key: &str| Kind::of(key).filter(|kind| kind.class == class);
        let kinds: BTreeSet<&str> = (here.keys())
            .filter_map(|key| Some(kind_of(key)?.id))
            .collect();
        let gone = (self.gone.keys()).chain(self.merged.keys()).filter(|_| old);
        let keys: BTreeSet<String> = (self.rows.keys().chain(self.held.keys()).chain(gone))
            .filter(|key| kind_of(key).is_some() && !self.idle(key))
            .cloned()
            .collect();
        for key in keys {
            let used = self.used(&key).cloned();
            let now = here.get(key.as_str()).map(|now| (*now).clone());
            let lost = match (&used, &now) {
                _ if used == now => false,
                _ if old => true,
                (Some(_), None) => kind_of(&key).is_some_and(|kind| !kinds.contains(kind.id)),
                (Some(used), Some(now)) => lacks(used, now),
                (None, _) => false,
            };
            if lost {
                self.hold(&key, now);
            }
        }
    }

    /// 记账以前：上次换 `keys` 的时候断了，现在在用的不管换到了哪一步，都不算这台改的，之后接着换。
    pub fn retake(&mut self, keys: &BTreeSet<String>, now: &[Item]) {
        for key in keys {
            if !self.idle(key) {
                let now = now.iter().find(|item| item.key == *key);
                self.hold(key, now.map(|item| item.fields.clone()));
            }
        }
    }

    /// `key` 现在不换：参与不了，或者读不出来。
    fn idle(&self, key: &str) -> bool {
        self.apart.contains(key) || self.blind.contains(key)
    }

    /// 要给别的主机的一份（密码类的值另由调用的一方放进去）。
    pub fn part(&self, classes: &BTreeSet<Class>) -> Part {
        fn some<T: Clone>(
            map: &BTreeMap<String, T>,
            classes: &BTreeSet<Class>,
        ) -> BTreeMap<String, T> {
            (map.iter())
                .filter(|(key, _)| within(key, classes))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        }
        fn these<'a>(
            keys: impl Iterator<Item = &'a String>,
            classes: &BTreeSet<Class>,
        ) -> BTreeSet<String> {
            keys.filter(|key| within(key, classes)).cloned().collect()
        }
        Part {
            rows: some(&self.rows, classes),
            gone: some(&self.gone, classes),
            merged: some(&self.merged, classes),
            fresh: these(self.fresh.iter(), classes),
            secrets: BTreeMap::new(),
        }
    }

    /// `class` 类的摘要：两台的账一样，摘要就一样。
    pub fn digest(&self, class: Class) -> String {
        let part = self.part(&BTreeSet::from([class]));
        let whole = serde_json::json!([part.rows, part.gone, part.merged]);
        hash(&[&canonical(&whole)])
    }

    /// 和别的主机的一份一样：都对过了。
    pub fn met(&mut self, class: Class) -> bool {
        let before = self.fresh.len();
        (self.fresh).retain(|key| Kind::of(key).is_none_or(|kind| kind.class != class));
        self.fresh.len() != before
    }

    /// 把别的主机的一份并进账里，在用的不动。这台的改动要先记上（[`Self::record`]）。返回账变没变。
    pub fn merge(&mut self, classes: &BTreeSet<Class>, theirs: &Part, hand: &Hand) -> bool {
        let before = self.clone();
        let theirs = theirs.sound(classes, hand.wall.saturating_add(AHEAD));
        self.clock = self.clock.max(theirs.latest());
        let mut used: BTreeMap<String, Option<Fields>> = (self.rows.keys())
            .chain(self.held.keys())
            .chain(theirs.rows.keys())
            .filter(|key| within(key, classes))
            .map(|key| (key.clone(), self.used(key).cloned()))
            .collect();
        let skip = self.sort_out(classes, &theirs, hand);

        for (key, row) in theirs.rows.iter().filter(|(key, _)| !skip.contains(*key)) {
            let kind = Kind::of(key).expect("上面挑过");
            match self.rows.get_mut(key) {
                Some(mine) => merge_row(kind, mine, row),
                None => {
                    self.rows.insert(key.clone(), row.clone());
                }
            }
        }
        for (key, grave) in theirs.gone.iter().filter(|(key, _)| !skip.contains(*key)) {
            let later = (self.gone.get(key)).is_none_or(|mine| {
                (&grave.seal.at, &grave.seal.sig, &grave.name)
                    > (&mine.seal.at, &mine.seal.sig, &mine.name)
            });
            if later {
                self.gone.insert(key.clone(), grave.clone());
            }
        }
        for (key, fold) in &theirs.merged {
            // 两台各自并了同一条：取先并的
            let order =
                |fold: &Fold| (fold.seal.at.clone(), fold.to.clone(), fold.seal.sig.clone());
            let sooner = (self.merged.get(key)).is_none_or(|mine| order(fold) < order(mine));
            if sooner {
                self.merged.insert(key.clone(), fold.clone());
            }
        }
        let both: Vec<String> = (self.gone.keys())
            .filter(|key| self.rows.contains_key(*key))
            .cloned()
            .collect();
        for key in both {
            match self.gone[&key].seal.at >= *self.rows[&key].lived() {
                true => drop(self.rows.remove(&key)),
                false => drop(self.gone.remove(&key)),
            }
        }
        self.fold(classes, hand);

        for (key, used) in std::mem::take(&mut used) {
            self.hold(&key, used);
        }
        let rows = &self.rows;
        self.fresh.retain(|key| rows.contains_key(key));
        *self != before
    }

    /// 原来就有的，和别的主机同一条不一样的怎么办（见文件头）。返回对方的哪几条不收。
    fn sort_out(
        &mut self,
        classes: &BTreeSet<Class>,
        theirs: &Part,
        hand: &Hand,
    ) -> BTreeSet<String> {
        let mine: BTreeSet<String> = (self.fresh.iter())
            .filter(|key| within(key, classes))
            .cloned()
            .collect();
        // 删的不是这一条，是另一台上同一个编号的
        let another = |grave: Option<&Grave>, row: &Row| {
            grave.is_some_and(|grave| grave.born != *row.meta.born())
        };
        let mut skip = BTreeSet::new();
        for key in mine.union(&theirs.fresh) {
            let (a, b) = (mine.contains(key), theirs.fresh.contains(key));
            match (self.rows.get(key), theirs.rows.get(key)) {
                // 合得起来，或者是同一条（对方收下以后改了）：照常合并
                (Some(row), Some(other))
                    if row.meta.born() == other.meta.born()
                        || Kind::of(key)
                            .is_none_or(|kind| !clash(kind, &row.fields, &other.fields)) => {}
                (Some(row), Some(other)) => {
                    // 都是原来就有的：先建的上账
                    let lose = a && (!b || other.meta.born() < row.meta.born());
                    // 预设两份都留着：让出编号的那份另起一条，只用在它原来那台上
                    if lose && key.starts_with(PRESET) && Kind::of(key).is_some() {
                        let own = split_of(key, &row.fields);
                        self.held.insert(own.clone(), None);
                        self.fresh.insert(own.clone());
                        self.rows.insert(own, row.clone());
                    }
                    if lose {
                        self.rows.insert(key.clone(), other.clone());
                        self.gone.remove(key);
                    } else {
                        skip.insert(key.clone());
                    }
                }
                // 别处删了，这台的一直没对过：留着，重新算这台加的，别处也会再有
                (Some(row), None) if a && another(theirs.gone.get(key), row) => {
                    let (kind, fields) = (Kind::of(key), row.fields.clone());
                    let at = self.next(hand);
                    self.add(kind.expect("上面挑过"), key, fields, &at, hand);
                    skip.insert(key.clone());
                }
                // 反过来：等它重新算
                (None, Some(row)) if b && another(self.gone.get(key), row) => {
                    skip.insert(key.clone());
                    continue;
                }
                _ => continue,
            }
            self.fresh.remove(key);
        }
        skip
    }

    /// 不同主机各自加的、一样的并成一条：先加的留下。
    fn fold(&mut self, classes: &BTreeSet<Class>, hand: &Hand) {
        for kind in KINDS.iter().filter(|kind| classes.contains(&kind.class)) {
            let mut same: BTreeMap<String, Vec<(Stamp, String)>> = BTreeMap::new();
            for (key, row) in &self.rows {
                if Kind::of(key) == Some(kind)
                    && let Some(mark) = identity(kind, key, &row.fields)
                {
                    let born = row.meta.born().clone();
                    same.entry(mark).or_default().push((born, key.clone()));
                }
            }
            for mut list in same.into_values() {
                list.sort();
                let (first, keep) = list[0].clone();
                for (born, key) in &list[1..] {
                    if born.by == first.by || self.merged.contains_key(key) {
                        continue;
                    }
                    let (to, at) = (id_of(&keep).to_string(), self.next(hand));
                    let fold = Fold {
                        seal: Seal {
                            sig: (hand.sign)(&text_of(key, FOLDED, &at, &folds_to(&to))),
                            at,
                        },
                        to,
                        name: name_of(&self.rows[key].fields),
                    };
                    self.merged.insert(key.clone(), fold);
                }
            }
        }
        let folded: Vec<String> = (self.merged.keys())
            .filter(|key| within(key, classes) && self.is_folded(key))
            .cloned()
            .collect();
        for key in folded {
            let Some(to) = self.folded_into(&key) else {
                continue;
            };
            let mut row = self.rows.remove(&key).expect("刚看过");
            if let (Some(kind), Some(keep)) = (Kind::of(&key), self.rows.get_mut(&to)) {
                // 名称这些以留下的为准，并掉的那条后来改过的、各台原来用没用着的才带过去
                row.meta.born = Some(row.meta.born().clone());
                let own = |name: &&String| name.starts_with(WAS) || *name == ON;
                for name in row.fields.keys().filter(own) {
                    let at = row.meta.base.clone();
                    row.meta.fields.entry(name.clone()).or_insert(at);
                }
                row.meta.base = Stamp::default();
                (row.fields).retain(|name, _| row.meta.fields.contains_key(name));
                merge_plain(kind, keep, &row);
            }
        }
    }

    /// 升级成共用以前，这台没有的几条（预设、插件）：别处写了它们自己用没用着，这台也写上没用着，不然成了所有主机都有
    /// （[`crate::span::Span`]）。已经有人选过用在哪几台的不用写。
    pub fn attest(&mut self, hand: &Hand) {
        let own = format!("{WAS}{}", hand.me);
        // 内置预设各台都有，没带来它的插件的不用写
        let ours = |key: &str| {
            key.starts_with(&self::key(PLUGIN, "")) || id_of(key).starts_with(crate::preset::CUSTOM)
        };
        let open = |row: &Row| {
            !row.fields.contains_key(HOSTS)
                && !row.fields.contains_key(&own)
                && row.fields.keys().any(|name| name.starts_with(WAS))
        };
        let keys: Vec<String> = (self.rows.iter())
            .filter(|(key, row)| ours(key) && open(row))
            .map(|(key, _)| key.clone())
            .collect();
        for key in keys {
            let (used, at) = (self.used(&key).cloned(), self.next(hand));
            let row = self.rows.get_mut(&key).expect("刚挑过");
            row.fields.insert(own.clone(), false.into());
            row.meta.fields.insert(own.clone(), at);
            self.hold(&key, used);
        }
    }

    /// 账上有 `key`，没并掉。
    fn stands(&self, key: &str) -> bool {
        self.rows.contains_key(key) && !self.is_folded(key)
    }

    /// 账上的 `key` 并掉了：并了以后又加的不算。
    fn is_folded(&self, key: &str) -> bool {
        match (self.rows.get(key), self.merged.get(key)) {
            (Some(row), Some(fold)) => *row.meta.born() < fold.seal.at,
            _ => false,
        }
    }

    /// `key` 并进了哪条（顺着找到最后留下的；绕圈的不算）。
    fn folded_into(&self, key: &str) -> Option<String> {
        let kind = Kind::of(key)?;
        let mut at = key.to_string();
        for _ in 0..16 {
            match self.merged.get(&at).filter(|_| !self.stands(&at)) {
                Some(next) => at = self::key(kind.id, &next.to),
                None => return (at != key).then_some(at),
            }
        }
        None
    }

    /// 账上没有了的 `key` 该不该删：该删时是 Some，里面是它并进的那条（没有就是删了）。
    fn leaving(&self, key: &str) -> Option<Option<String>> {
        if let Some(to) = self.folded_into(key) {
            return Some(self.rows.contains_key(&to).then_some(to));
        }
        self.gone.contains_key(key).then_some(None)
    }

    /// 在用的要换哪几条。换好一条调一次 [`Self::applied`]；没换成的下次还在里面。
    pub fn steps(&self, classes: &BTreeSet<Class>) -> Vec<Step> {
        let mut steps = Vec::new();
        for (key, used) in &self.held {
            if !within(key, classes) || self.idle(key) {
                continue;
            }
            let mut into = None;
            let to = match (self.rows.get(key), self.leaving(key)) {
                (Some(row), _) => Some(row.fields.clone()),
                (None, Some(to)) => {
                    into = to.map(|to| id_of(&to).to_string());
                    None
                }
                (None, None) => used.clone(),
            };
            if to != *used {
                steps.push(Step {
                    key: key.clone(),
                    from: used.clone(),
                    to,
                    into,
                });
            }
        }
        // 先加、后删：并掉的那条删的时候，留下的已经在了。同一种里加的在改的前面：撞了编号、另起一条的照原来那条认，
        // 那时它还没换成别处的
        steps.sort_by_key(|step| {
            let kind = KINDS
                .iter()
                .position(|kind| Some(kind) == Kind::of(&step.key));
            (step.to.is_none(), kind, step.from.is_some())
        });
        steps
    }

    /// `step` 换好了。
    pub fn applied(&mut self, step: &Step) {
        self.hold(&step.key, step.to.clone());
    }

    /// `key` 并进了哪一条（编号）；没并掉的是 None。
    pub fn folded(&self, key: &str) -> Option<String> {
        self.folded_into(key).map(|to| id_of(&to).to_string())
    }

    /// 在用的里靠插件 `plugin` 做的：它带来的通知渠道、托管平台。
    pub fn leaning(&self, plugin: &str) -> Vec<String> {
        let text = |fields: &Fields, name: &str| {
            let value = fields.get(name).and_then(Value::as_str);
            value.unwrap_or_default().to_string()
        };
        (self.in_use())
            .filter(|(key, fields)| match Kind::of(key).map(|kind| kind.id) {
                Some(CHANNEL) => text(fields, "plugin") == plugin,
                Some(FORGE) => {
                    (text(fields, "forge").split_once('/')).is_some_and(|(name, _)| name == plugin)
                }
                _ => false,
            })
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// 在用的各条。
    pub fn in_use(&self) -> impl Iterator<Item = (&String, &Fields)> {
        let keys: BTreeSet<&String> = self.rows.keys().chain(self.held.keys()).collect();
        (keys.into_iter()).filter_map(|key| Some((key, self.used(key)?)))
    }

    /// 账上用着的密码（[`Secret::digest`]）：给别的主机的、向它们要的只有这些。
    pub fn secrets(&self, classes: &BTreeSet<Class>) -> BTreeSet<String> {
        (self.rows.iter())
            .filter(|(key, _)| within(key, classes))
            .flat_map(|(_, row)| hidden(&row.fields))
            .map(|(_, digest)| digest.to_string())
            .collect()
    }

    /// 账上、在用的里用着的密码：别的不用留。
    pub fn wanted(&self) -> BTreeSet<String> {
        let mut all = self.secrets(&Class::ALL.into());
        let held = self.held.values().flatten().flat_map(hidden);
        all.extend(held.map(|(_, digest)| digest.to_string()));
        all
    }
}

/// `now` 比 `used` 只是少了几样填的值。
fn lacks(used: &Fields, now: &Fields) -> bool {
    let given = |name: &str| name.starts_with(VALUE) || name.starts_with(HIDDEN);
    (now.iter()).all(|(name, value)| used.get(name) == Some(value))
        && (used.keys()).all(|name| now.contains_key(name) || given(name))
}

/// `fields` 里密码类的格子：名字、摘要。
pub fn hidden(fields: &Fields) -> impl Iterator<Item = (&str, &str)> {
    (fields.iter()).filter_map(|(name, value)| Some((name.strip_prefix(HIDDEN)?, value.as_str()?)))
}

fn within(key: &str, classes: &BTreeSet<Class>) -> bool {
    Kind::of(key).is_some_and(|kind| classes.contains(&kind.class))
}

impl Part {
    /// 去掉写坏了的、不认得的、不收的类；时间戳晚过 `limit` 的也不收，不然那一条谁也改不动了，钟还会顶到头。
    fn sound(&self, classes: &BTreeSet<Class>, limit: u64) -> Part {
        let ok = |key: &str| within(key, classes);
        let mut out = self.clone();
        out.rows.retain(|key, row| ok(key) && row.sound(limit));
        (out.gone).retain(|key, grave| ok(key) && grave.seal.at.at.max(grave.born.at) <= limit);
        (out.merged)
            .retain(|key, fold| ok(key) && fold.seal.at.at <= limit && id_of(key) != fold.to);
        out.fresh.retain(|key| ok(key));
        out
    }

    /// 里面最大的时间戳（毫秒）。
    fn latest(&self) -> u64 {
        let rows = self.rows.values().map(|row| row.latest().at);
        let gone = self.gone.values().map(|grave| grave.seal.at.at);
        let merged = self.merged.values().map(|fold| fold.seal.at.at);
        rows.chain(gone).chain(merged).max().unwrap_or(0)
    }
}

#[cfg(test)]
#[path = "ledger_tests.rs"]
mod tests;
