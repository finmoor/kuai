//! 几台主机之间保持一致的配置：插件、预设、通知、托管平台。它们各存在自己的地方，这里是共用的一本账。
//! 设计见私有文档库 `design/sync/`。SSH 的数据直接在名单里合并（[`crate::replica`]），不进这里。
//!
//! 账上（[`Ledger::rows`]）是各台商量好的样子，这台在用的平时和它一样。
//!
//! - **这台改了**（[`Ledger::record`]）：拿在用的和上次的比，变了的盖上时间戳。
//! - **别处改了**（[`Ledger::merge`]）：只并进账里，在用的不动；[`Ledger::steps`] 说要换哪几条、换成什么，
//!   换好一条 [`Ledger::applied`] 一条。
//! - **怎么合并**：每个字段取后改的。拆开就不对的（命令和它的配置目录、地址和令牌）是一组，整组取后改的。
//!   删除和修改也取后发生的。合并和先后、次数无关，几台怎么转达都得到同一份。
//! - **谁改的**：每组带着改它的那台的签名（[`Seal`]）。信得过的主机改的，或者能登录这台的主机传来、它
//!   自己也在用的，直接用。别的照样记账、照样往别处传，这台先不用（[`Ledger::doubts`]），等人采用
//!   （[`Ledger::adopt`]）或恢复（[`Ledger::restore`]）。
//! - **不参与的**（[`Ledger::alone`]）：这台用自己的，别处的改动只记账。
//! - **原来就有的**（[`Ledger::fresh`]）：头一次同步以前各存各的。同一条两台不一样时，一台的上账，另一台
//!   不参与，不互相盖掉。

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use crate::replica::{Meta, Stamp};

/// 一条记录的各个字段。密码类的（名字以 [`HIDDEN`] 开头）记的是 [`Secret::digest`]，值另外传。
pub type Fields = BTreeMap<String, Value>;

/// 填的设置、参数：字段名是它加上格子的名字。
pub const VALUE: &str = "set.";
/// 密码类的格子。
pub const HIDDEN: &str = "hid.";

/// 时间戳最大到这里（毫秒）：再大的是写坏了的，不收，免得把钟顶到头。
const LATEST: u64 = 1 << 48;

/// 同步的几类，各自开关。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    /// 「远程」页的数据，见 [`crate::replica`]
    Ssh,
    Plugins,
    Presets,
    Notify,
    Forges,
}

impl Class {
    pub const ALL: [Class; 5] = [
        Class::Ssh,
        Class::Plugins,
        Class::Presets,
        Class::Notify,
        Class::Forges,
    ];

    /// 命令行、接口里的写法。
    pub fn id(self) -> &'static str {
        match self {
            Class::Ssh => "ssh",
            Class::Plugins => "plugins",
            Class::Presets => "presets",
            Class::Notify => "notify",
            Class::Forges => "forges",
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
/// 自己加的预设。
pub const PRESET: &str = "pre";
/// 默认预设，只有一条。
pub const DEFAULT: &str = "def";
/// 通知渠道。
pub const CHANNEL: &str = "not";
/// 托管平台，编号是主机名。
pub const FORGE: &str = "frg";

/// 插件的那组字段：从哪来、哪一次提交。
pub const CODE: &str = "code";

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
const KINDS: [Kind; 6] = [
    Kind {
        id: SOURCE,
        class: Class::Plugins,
        groups: &[("to", &["url"])],
    },
    Kind {
        id: PLUGIN,
        class: Class::Plugins,
        groups: &[
            (
                CODE,
                &["source", "store", "path", "commit", "tree", "version"],
            ),
            ("values", &["set.*", "hid.*"]),
        ],
    },
    Kind {
        id: PRESET,
        class: Class::Presets,
        groups: &[(
            "run",
            &["command", "resume", "program", "home", "background"],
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
];

impl Kind {
    /// 键 `key` 的种类；不认得的（新版本加的、写坏了的）是 None。
    pub fn of(key: &str) -> Option<&'static Kind> {
        let (id, rest) = key.split_once(':')?;
        (KINDS.iter()).find(|kind| kind.id == id && !rest.is_empty())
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

    fn seal(&mut self, kind: &Kind, key: &str, group: &str, at: &Stamp, hand: &Hand) {
        let text = text_of(key, group, at, &kind.part(group, &self.fields));
        let seal = Seal {
            at: at.clone(),
            sig: (hand.sign)(&text),
        };
        self.seals.insert(group.to_string(), seal);
    }

    /// 时间戳都没写坏。
    fn sound(&self) -> bool {
        self.latest().at < LATEST && !self.meta.base.by.is_empty()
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

/// 删除、并掉在 [`text_of`]、[`Ledger::nods`] 里的「组名」。
const BURIED: &str = "-";
const FOLDED: &str = ">";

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
    /// 还没换上的里，不看签名也信得过的：键 → 哪几组、哪次改动
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    nods: BTreeMap<String, BTreeMap<String, Stamp>>,
    /// 这台不参与的
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub alone: BTreeSet<String>,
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
    /// 给的那台自己没在用的：没采用、不参与
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub doubt: BTreeSet<String>,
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

/// 等人采用的一条。
#[derive(Debug, Clone, PartialEq)]
pub struct Doubt {
    pub key: String,
    /// 谁、什么时候改的
    pub at: Stamp,
    /// 改了哪几组；删了的是空的
    pub groups: Vec<&'static str>,
    /// 这台在用的；这台没有的是 None
    pub used: Option<Fields>,
    /// 那边改成的；None 是删了
    pub offered: Option<Fields>,
}

/// 这台的身份：盖时间戳、签名用。
pub struct Hand<'a> {
    /// 机器标识
    pub me: &'a str,
    /// 现在（Unix 毫秒）
    pub wall: u64,
    pub sign: &'a dyn Fn(&str) -> String,
}

/// 一处改动说是谁改的。
#[derive(Debug, Clone, Copy)]
pub struct Claim<'a> {
    pub key: &'a str,
    /// 机器标识
    pub by: &'a str,
    /// 签的内容
    pub text: &'a str,
    pub sig: &'a str,
}

/// 信不信得过。
pub type Trusts<'a> = &'a dyn Fn(&Claim) -> bool;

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
    for name in names {
        let (a, b) = (mine.meta.of(&name), theirs.meta.of(&name));
        let (old, new) = (mine.fields.get(&name), theirs.fields.get(&name));
        let text = |value: Option<&Value>| value.map(canonical);
        let at = a.max(b).clone();
        if b > a || (b == a && text(new) > text(old)) {
            match new.cloned() {
                Some(value) => mine.fields.insert(name.clone(), value),
                None => mine.fields.remove(&name),
            };
        }
        if at > base {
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

/// 认重复用的特征：不同主机各自加的、特征一样的并成一条。不认重复的种类是 None。
fn identity(kind: &Kind, fields: &Fields) -> Option<String> {
    match kind.id {
        PRESET => {
            let name = fields.get("name").map(canonical).unwrap_or_default();
            Some(name + &canonical_map(kind.part("run", fields).iter()))
        }
        CHANNEL => Some(canonical_map(kind.part("to", fields).iter())),
        _ => None,
    }
}

/// 一条叫什么（删了以后还要写）。
fn name_of(fields: &Fields) -> String {
    ["name", "url", "forge"]
        .iter()
        .find_map(|field| fields.get(*field)?.as_str())
        .unwrap_or_default()
        .to_string()
}

impl Ledger {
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
            self.nods.remove(key);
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
        for group in kind.names() {
            row.seal(kind, key, group, at, hand);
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

    /// 这台 `class` 类在用的是 `now`（照列表的先后）：和上次的不一样就是这台改的，盖上时间戳。返回改没改。
    ///
    /// 头一次记的是原来就有的（[`Self::fresh`]）。读不出来的时候不要调：少了的会当成删了。
    pub fn record(&mut self, class: Class, now: &[(String, Fields)], hand: &Hand) -> bool {
        let now: Vec<&(String, Fields)> = (now.iter())
            .filter(|(key, _)| Kind::of(key).is_some_and(|kind| kind.class == class))
            .collect();
        if self.known.insert(class) {
            // 先后照列表的
            self.clock = hand.wall.max(self.clock + now.len() as u64 + 1);
            let first = self.clock - now.len() as u64;
            for (index, (key, fields)) in now.iter().enumerate() {
                let at = Stamp {
                    at: first + index as u64,
                    by: hand.me.to_string(),
                };
                let kind = Kind::of(key).expect("上面挑过");
                self.add(kind, key, fields.clone(), &at, hand);
                self.fresh.insert(key.clone());
            }
            return true;
        }
        let here: BTreeMap<&String, &Fields> = now.iter().map(|(k, v)| (k, v)).collect();
        let mut keys: Vec<String> = now.iter().map(|(key, _)| key.clone()).collect();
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
            let used = self.used(&key).cloned();
            let now = here.get(&key).copied();
            if used.as_ref() == now {
                continue;
            }
            if self.alone.contains(&key) {
                self.hold(&key, now.cloned());
                continue;
            }
            let at = match &stamp {
                Some(at) => at.clone(),
                None => {
                    let at = self.next(hand);
                    stamp.insert(at).clone()
                }
            };
            let kind = Kind::of(&key).expect("上面挑过");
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
            doubt: these(self.held.keys().chain(&self.alone), classes),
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

    /// `class` 类从头来：存它的文件坏了、没了的时候，少了的不能当成是删的。
    pub fn forget(&mut self, class: Class) {
        let other = |key: &str| Kind::of(key).is_none_or(|kind| kind.class != class);
        self.rows.retain(|key, _| other(key));
        self.gone.retain(|key, _| other(key));
        self.merged.retain(|key, _| other(key));
        self.held.retain(|key, _| other(key));
        self.nods.retain(|key, _| other(key));
        self.alone.retain(|key| other(key));
        self.fresh.retain(|key| other(key));
        self.known.remove(&class);
    }

    /// 把别的主机的一份并进账里，在用的不动。这台的改动要先记上（[`Self::record`]）。`login`：给的那台能
    /// 登录这台，它在用的都信得过。返回账变没变。
    pub fn merge(
        &mut self,
        classes: &BTreeSet<Class>,
        theirs: &Part,
        login: bool,
        hand: &Hand,
    ) -> bool {
        let before = self.clone();
        let theirs = theirs.sound(classes);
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
            match self.gone[&key].seal.at >= *self.rows[&key].latest() {
                true => drop(self.rows.remove(&key)),
                false => drop(self.gone.remove(&key)),
            }
        }
        self.fold(classes, hand);

        for (key, used) in std::mem::take(&mut used) {
            self.hold(&key, used);
        }
        if login {
            self.nod(&theirs);
        }
        let rows = &self.rows;
        self.fresh.retain(|key| rows.contains_key(key));
        *self != before
    }

    /// 能登录这台的主机传来、它自己也在用的：记下是哪几处。
    fn nod(&mut self, theirs: &Part) {
        let mut seen: Vec<(&String, &str, &Seal)> = Vec::new();
        for (key, row) in &theirs.rows {
            seen.extend(
                row.seals
                    .iter()
                    .map(|(group, seal)| (key, group.as_str(), seal)),
            );
        }
        seen.extend((theirs.gone.iter()).map(|(key, grave)| (key, BURIED, &grave.seal)));
        seen.extend((theirs.merged.iter()).map(|(key, fold)| (key, FOLDED, &fold.seal)));
        for (key, group, seal) in seen {
            if !self.held.contains_key(key) {
                continue;
            }
            if !theirs.doubt.contains(key)
                && self.claim(key, group).is_some_and(|(at, _)| at == seal)
            {
                let nods = self.nods.entry(key.clone()).or_default();
                nods.insert(group.to_string(), seal.at.clone());
            }
        }
    }

    /// 用户在 `by` 那台上亲手改的 `key`：等着的里它改的都信得过。
    pub fn vouch(&mut self, key: &str, by: &str) -> bool {
        let mut groups = vec![BURIED, FOLDED];
        groups.extend(Kind::of(key).into_iter().flat_map(Kind::names));
        let mut any = false;
        for group in groups {
            let at = self.claim(key, group).map(|(seal, _)| seal.at.clone());
            if let Some(at) = at.filter(|at| at.by == by && self.held.contains_key(key)) {
                let nods = self.nods.entry(key.to_string()).or_default();
                nods.insert(group.to_string(), at);
                any = true;
            }
        }
        any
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
                // 内容一样，或者是同一条（对方收下以后改了）：照常合并
                (Some(row), Some(other))
                    if row.fields == other.fields || row.meta.born() == other.meta.born() => {}
                (Some(row), Some(other)) => {
                    // 都是原来就有的：先建的上账
                    let lose = a && (!b || other.meta.born() < row.meta.born());
                    if lose {
                        self.rows.insert(key.clone(), other.clone());
                        self.gone.remove(key);
                        self.alone.insert(key.clone());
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
                    && let Some(mark) = identity(kind, &row.fields)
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
            let row = self.rows.remove(&key).expect("刚看过");
            if let (Some(kind), Some(keep)) = (Kind::of(&key), self.rows.get_mut(&to)) {
                merge_plain(kind, keep, &row);
            }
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

    /// `key` 的 `group`（删除、并掉也算）是谁、什么时候改的，签的是什么。
    fn claim(&self, key: &str, group: &str) -> Option<(&Seal, String)> {
        let (seal, part) = match group {
            BURIED => (&self.gone.get(key)?.seal, Fields::new()),
            FOLDED => {
                let fold = self.merged.get(key)?;
                (&fold.seal, folds_to(&fold.to))
            }
            _ => {
                let row = self.rows.get(key)?;
                (
                    row.seals.get(group)?,
                    Kind::of(key)?.part(group, &row.fields),
                )
            }
        };
        Some((seal, text_of(key, group, &seal.at, &part)))
    }

    /// `key` 的 `group` 信得过。
    fn trusted(&self, key: &str, group: &str, trusts: Trusts) -> bool {
        let Some((seal, text)) = self.claim(key, group) else {
            return false;
        };
        let nod = self.nods.get(key).and_then(|nods| nods.get(group));
        nod == Some(&seal.at)
            || trusts(&Claim {
                key,
                by: &seal.at.by,
                text: &text,
                sig: &seal.sig,
            })
    }

    /// 比的时候当作这台在用的：这条没有，但并进它的那条在用，算那条的。
    fn stand(&self, key: &str) -> Option<&Fields> {
        self.used(key).or_else(|| {
            (self.held.iter())
                .filter(|(from, _)| self.folded_into(from).as_deref() == Some(key))
                .find_map(|(_, used)| used.as_ref())
        })
    }

    /// 账上的 `key` 和在用的不一样、又信不过的几组。
    fn untrusted(&self, kind: &Kind, key: &str, trusts: Trusts) -> Vec<&'static str> {
        let Some(row) = self.rows.get(key) else {
            return Vec::new();
        };
        let empty = Fields::new();
        let stand = self.stand(key).unwrap_or(&empty);
        kind.names()
            .filter(|group| kind.part(group, &row.fields) != kind.part(group, stand))
            .filter(|group| !self.trusted(key, group, trusts))
            .collect()
    }

    /// 账上没有了的 `key` 该不该删：该删时是 Some，里面是它并进的那条（没有就是删了）。
    fn leaving(&self, kind: &Kind, key: &str, trusts: Trusts) -> Option<Option<String>> {
        if let Some(to) = self.folded_into(key) {
            let folded = self.trusted(key, FOLDED, trusts);
            match self.rows.get(&to) {
                Some(row) => {
                    // 内容一样的放心换过去，谁并的都行
                    let used = self.used(key).and_then(|used| identity(kind, used));
                    let same = used == identity(kind, &row.fields);
                    if same || (folded && self.untrusted(kind, &to, trusts).is_empty()) {
                        return Some(Some(to));
                    }
                }
                None if folded && self.trusted(&to, BURIED, trusts) => return Some(None),
                None => {}
            }
        }
        self.trusted(key, BURIED, trusts).then_some(None)
    }

    /// 在用的要换哪几条。换好一条调一次 [`Self::applied`]；没换成的下次还在里面。
    pub fn steps(&self, classes: &BTreeSet<Class>, trusts: Trusts) -> Vec<Step> {
        let mut steps = Vec::new();
        for (key, used) in &self.held {
            let Some(kind) = Kind::of(key).filter(|kind| classes.contains(&kind.class)) else {
                continue;
            };
            if self.alone.contains(key) {
                continue;
            }
            let mut into = None;
            let to = match self.rows.get(key) {
                Some(row) => {
                    let held = self.untrusted(kind, key, trusts);
                    match (held.is_empty(), used) {
                        (true, _) => Some(row.fields.clone()),
                        (false, None) => None,
                        (false, Some(used)) => {
                            let mut to = row.fields.clone();
                            for group in held {
                                kind.swap(group, &mut to, used);
                            }
                            Some(to)
                        }
                    }
                }
                None => match self.leaving(kind, key, trusts) {
                    Some(to) => {
                        into = to.map(|to| id_of(&to).to_string());
                        None
                    }
                    None => used.clone(),
                },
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
        // 先加、后删：并掉的那条删的时候，留下的已经在了
        steps.sort_by_key(|step| {
            let kind = KINDS
                .iter()
                .position(|kind| Some(kind) == Kind::of(&step.key));
            (step.to.is_none(), kind)
        });
        steps
    }

    /// `step` 换好了。
    pub fn applied(&mut self, step: &Step) {
        self.hold(&step.key, step.to.clone());
    }

    /// 等人采用的。
    pub fn doubts(&self, trusts: Trusts) -> Vec<Doubt> {
        let mut out = Vec::new();
        for (key, used) in &self.held {
            let Some(kind) = Kind::of(key) else {
                continue;
            };
            if self.alone.contains(key) {
                continue;
            }
            let (at, groups) = match self.rows.get(key) {
                Some(row) => {
                    let groups = self.untrusted(kind, key, trusts);
                    if groups.is_empty() {
                        continue;
                    }
                    // 没签名的（写坏了的）算最后一次改动
                    let last = (groups.iter()).filter_map(|group| row.seals.get(*group));
                    let at = last.map(|seal| &seal.at).max();
                    (at.unwrap_or(row.latest()).clone(), groups)
                }
                None if self.leaving(kind, key, trusts).is_some() => continue,
                None => match (self.gone.get(key), self.merged.get(key)) {
                    (Some(grave), _) => (grave.seal.at.clone(), Vec::new()),
                    // 并得没错，等留下的那条
                    (None, Some(_)) if self.trusted(key, FOLDED, trusts) => continue,
                    (None, Some(fold)) => (fold.seal.at.clone(), Vec::new()),
                    (None, None) => continue,
                },
            };
            out.push(Doubt {
                key: key.clone(),
                at,
                groups,
                used: used.clone(),
                offered: self.rows.get(key).map(|row| row.fields.clone()),
            });
        }
        out
    }

    /// 采用 `key`：换成这台改的，之后 [`Self::steps`] 里就有它。`seen` 是看到的那次改动，后来又变了的
    /// 不算，返回 false。
    pub fn adopt(&mut self, key: &str, seen: &Stamp, hand: &Hand, trusts: Trusts) -> bool {
        let Some((kind, doubt)) = self.find(key, seen, trusts) else {
            return false;
        };
        let at = self.next(hand);
        match self.rows.get_mut(key) {
            Some(row) => {
                for group in doubt.groups {
                    row.seal(kind, key, group, &at, hand);
                }
            }
            None if self.gone.contains_key(key) => {
                let name = doubt.used.as_ref().map(name_of).unwrap_or_default();
                self.bury(key, name, &at, hand);
            }
            None => {
                let nods = self.nods.entry(key.to_string()).or_default();
                nods.insert(FOLDED.to_string(), doubt.at);
            }
        }
        true
    }

    /// 不采用 `key`：各台改回这台在用的，这台没有的删掉。
    pub fn restore(&mut self, key: &str, seen: &Stamp, hand: &Hand, trusts: Trusts) -> bool {
        let Some((kind, doubt)) = self.find(key, seen, trusts) else {
            return false;
        };
        let at = self.next(hand);
        match (self.rows.get_mut(key), doubt.used) {
            (Some(row), Some(used)) => {
                for group in doubt.groups {
                    kind.swap(group, &mut row.fields, &used);
                    row.seal(kind, key, group, &at, hand);
                }
                self.hold(key, Some(used));
            }
            (Some(row), None) => {
                let name = name_of(&row.fields);
                self.bury(key, name, &at, hand);
                self.hold(key, None);
            }
            (None, Some(used)) => {
                self.add(kind, key, used.clone(), &at, hand);
                self.hold(key, Some(used));
            }
            (None, None) => {}
        }
        true
    }

    fn find(&self, key: &str, seen: &Stamp, trusts: Trusts) -> Option<(&'static Kind, Doubt)> {
        let doubt = (self.doubts(trusts).into_iter()).find(|doubt| doubt.key == key)?;
        (doubt.at == *seen).then_some((Kind::of(key)?, doubt))
    }

    /// 这台不参与 `key`。
    pub fn leave(&mut self, key: &str) -> bool {
        Kind::of(key).is_some() && self.alone.insert(key.to_string())
    }

    /// 这台重新参与 `key`。`mine` 为真时各台换成这台的，不然这台换成各台的。
    pub fn join(&mut self, key: &str, mine: bool, hand: &Hand) -> bool {
        if !self.alone.remove(key) {
            return false;
        }
        if let (true, Some(kind), Some(used)) = (mine, Kind::of(key), self.used(key).cloned()) {
            let other = self.rows.get(key).map(|row| row.fields.clone());
            if other.as_ref() != Some(&used) {
                let at = self.next(hand);
                self.edit(kind, key, (other.as_ref(), &used), &at, hand);
                self.hold(key, Some(used));
            }
        }
        true
    }

    /// 账上、在用的里用着的密码（[`Secret::digest`]）：别的不用留。
    pub fn secrets(&self, classes: &BTreeSet<Class>) -> BTreeSet<String> {
        let rows = self.rows.iter().map(|(key, row)| (key, Some(&row.fields)));
        let held = (self.held.iter()).map(|(key, used)| (key, used.as_ref()));
        (rows.chain(held))
            .filter(|(key, _)| within(key, classes))
            .filter_map(|(_, fields)| fields)
            .flat_map(hidden)
            .map(|(_, digest)| digest.to_string())
            .collect()
    }
}

/// `fields` 里密码类的格子：名字、摘要。
pub fn hidden(fields: &Fields) -> impl Iterator<Item = (&str, &str)> {
    (fields.iter()).filter_map(|(name, value)| Some((name.strip_prefix(HIDDEN)?, value.as_str()?)))
}

fn within(key: &str, classes: &BTreeSet<Class>) -> bool {
    Kind::of(key).is_some_and(|kind| classes.contains(&kind.class))
}

impl Part {
    /// 去掉写坏了的、不认得的、不收的类。
    fn sound(&self, classes: &BTreeSet<Class>) -> Part {
        let ok = |key: &str| within(key, classes);
        let mut out = self.clone();
        out.rows.retain(|key, row| ok(key) && row.sound());
        (out.gone).retain(|key, grave| ok(key) && grave.seal.at.at < LATEST);
        (out.merged)
            .retain(|key, fold| ok(key) && fold.seal.at.at < LATEST && id_of(key) != fold.to);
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
