//! 远程页的数据和主机名单在各台主机之间同步。设计见私有文档库 `design/ssh-sync/`、`design/host-list/`。
//!
//! 每台主机存一份完整的：[`Store`] 里的主机、分组、快捷命令、端口转发和上次连接，在哪台改都传给其他
//! 几台。主机名单（[`Store::servers`]）是另一类，各自开关，合并的规矩一样。
//!
//! - **按字段合并**：每条记录记着各字段最后一次改动的时间戳（[`Meta`]），两份相遇时每个字段取时间戳
//!   大的那边。
//! - **删除**：记墓碑（[`Gone`]）。记录最后一次改动晚于墓碑才留着，即删除与修改取后发生的。
//! - **结果唯一**：合并和先后、次数无关，几台主机怎么转达都得到同一份。
//! - **时间戳**：（毫秒，机器标识）。本机发出的不小于见过的最大值加一（[`Replica::clock`]），钟慢的
//!   主机改的也排在它见过的改动后面。
//! - **去重**：不同主机建的、地址端口用户名相同的主机并成一台（各台原来各存一份，头一次同步时把重复的
//!   并起来）。先建的那条留下，另一条记进 [`Replica::merged`]，字段照样按时间戳合并，指向它的引用都
//!   改指留下的那条。同一台主机上建的重复项是有意的，不并。
//! - **主机名单**：每台把自己也登记进去（[`enroll`]）。认重复只看机器标识，不看地址、名称，谁建的都并；它自己登记的
//!   那条让给别人添加的：正开着的窗口记着的编号不变。地址取并集（[`Server::also`]）。一条是哪台机器，先认下的算数，
//!   以后不变：同一个地址在两个网络里可以是两台机器。各认各的合到一起时归先认下的，另一台自己再登记一条。不经 ssh
//!   的（[`Server::reach`]）只在它所在的主机上有用，不同步。
//!
//! 密码、口令、私钥不在 [`Store`] 里（它会推给所有前端），由 kuaid 另存，同步时放进 [`Shared::secrets`]，
//! 同样按时间戳合并（[`merge_secrets`]）。

use std::collections::{BTreeMap, BTreeSet};

use serde::de::{self, DeserializeOwned};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};

use crate::ledger::Class;
use crate::pass::Passes;
use crate::store::{Forward, Group, Host, Key, Op, RouteTry, Server, Snippet, Store};

/// 种类：记录的键是「种类:id」（[`key`]）。
pub const HOST: &str = "h";
pub const GROUP: &str = "g";
pub const SNIPPET: &str = "s";
pub const FORWARD: &str = "f";
pub const KEY: &str = "k";
/// 主机名单里的一台
pub const SERVER: &str = "m";

/// 同步的几种记录，按合并的先后（密钥在前：分组、主机引用它；分组在主机前：认重复的主机要用分组的
/// 默认用户名；主机在转发前）。
const KINDS: [&str; 6] = [KEY, GROUP, HOST, SNIPPET, FORWARD, SERVER];

/// 一类里有哪几种；[`crate::ledger`] 管的几类没有。
pub(crate) fn kinds_of(class: Class) -> &'static [&'static str] {
    match class {
        Class::Hosts => &[SERVER],
        Class::Ssh => &[KEY, GROUP, HOST, SNIPPET, FORWARD],
        _ => &[],
    }
}

/// 每种记录里只归本机的字段：不同步、不盖时间戳、不算进摘要。转发开没开、怎么登录一台主机、停没停用它是各台
/// 自己的事。
fn local_fields(kind: &str) -> &'static [&'static str] {
    match kind {
        FORWARD => &["on"],
        SERVER => &[
            "password_auth",
            "identity_file",
            "manual_connect",
            "disabled",
        ],
        _ => &[],
    }
}

/// 不算改动的字段：连上了才知道的，不让删掉的记录又活过来。
fn quiet_fields(kind: &str) -> &'static [&'static str] {
    match kind {
        SERVER => &["machine", "codes"],
        _ => &[],
    }
}

/// 记录的键。
pub fn key(kind: &str, id: &str) -> String {
    format!("{kind}:{id}")
}

/// 一次改动的时间戳：先比毫秒，再比机器标识（同一毫秒两台都改了也分得出先后，各台比出来一样）。
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Stamp {
    /// Unix 毫秒
    pub at: u64,
    /// 哪台主机（[`crate::store::machine_id`]）
    pub by: String,
}

impl Serialize for Stamp {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&format!("{}.{}", self.at, self.by))
    }
}

impl<'de> Deserialize<'de> for Stamp {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        let (at, by) = text
            .split_once('.')
            .ok_or_else(|| de::Error::custom("stamp"))?;
        let at = at.parse().map_err(|_| de::Error::custom("stamp"))?;
        Ok(Stamp {
            at,
            by: by.to_string(),
        })
    }
}

/// 一条记录各字段最后一次改动的时间戳：`fields` 里没有的字段是 `base`。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meta {
    pub base: Stamp,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, Stamp>,
    /// 建它的时间戳，和 `base` 不一样时才记（并进了别处建的重复项以后 `base` 会变）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub born: Option<Stamp>,
}

impl Meta {
    fn new(base: Stamp) -> Meta {
        Meta {
            base,
            fields: BTreeMap::new(),
            born: None,
        }
    }

    /// 建它的时间戳：先后照它排，`by` 是建它的主机。
    pub fn born(&self) -> &Stamp {
        self.born.as_ref().unwrap_or(&self.base)
    }

    /// 字段 `field` 最后一次改动的时间戳。
    pub fn of(&self, field: &str) -> &Stamp {
        self.fields.get(field).unwrap_or(&self.base)
    }

    /// 这条记录最后一次改动的时间戳。
    pub fn latest(&self) -> &Stamp {
        (self.fields.values()).fold(&self.base, |latest, stamp| latest.max(stamp))
    }

    /// 同 [`Self::latest`]，不算改动的字段（[`quiet_fields`]）不算。
    pub(crate) fn touched(&self, kind: &str) -> &Stamp {
        (self.fields.iter())
            .filter(|(name, _)| !quiet_fields(kind).contains(&name.as_str()))
            .fold(&self.base, |latest, (_, stamp)| latest.max(stamp))
    }
}

/// 墓碑：什么时候删的，删的叫什么（「最近的更改」里写）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gone {
    pub at: Stamp,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
}

/// 一条重复的记录并进了哪条（[`Replica::merged`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Merged {
    /// 留下的那条的 id
    pub to: String,
    pub at: Stamp,
    /// 并掉的那条叫什么
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
}

/// 参与同步的一台主机。`name`、`key`、`digests`、`at` 只由它自己写；`switches`、`gone` 谁都能改，各取后改的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "KeptMember")]
pub struct Member {
    pub name: String,
    /// 它签名用的公钥
    #[serde(skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// 它手上各类的摘要（键是 [`Class::id`]，关着的没有）：和本机的一样就是已同步
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub digests: BTreeMap<String, String>,
    /// 它登录别的主机用的公钥（见 [`crate::pass`]）
    #[serde(skip_serializing_if = "String::is_empty")]
    pub login: String,
    /// 登录它用的账户
    #[serde(skip_serializing_if = "String::is_empty")]
    pub user: String,
    /// 它的 SSH 服务
    #[serde(skip_serializing_if = "SshState::is_unknown")]
    pub ssh: SshState,
    /// 它的网卡地址，好的在前。不签名：换成别的地址，过不了主机公钥那关
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub addrs: Vec<String>,
    /// 它给自己报的登录公钥、主机公钥签的名（[`Member::text`]）
    #[serde(skip_serializing_if = "String::is_empty")]
    pub sig: String,
    /// 它放行了哪几台凭钥匙登录（机器标识）
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub lets: Vec<String>,
    /// 它上面的项目：别的主机据此认出哪些是同一个
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<crate::project::Spot>,
    /// 它最后一次更新上面这些的时刻（Unix 毫秒）
    pub at: u64,
    /// 各类在它上面开没开（键同上，没有的是开着）
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub switches: BTreeMap<String, Switch>,
    /// 什么时候从同步里去掉的（[`Replica::forget`]）。开关留着：去掉一台不能把它关着的打开
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gone: Option<Stamp>,
}

/// 一台主机的 SSH 服务。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SshState {
    pub on: bool,
    pub port: u16,
    /// 主机公钥（类型和内容）
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<String>,
}

impl SshState {
    /// 没报过。
    pub fn is_unknown(&self) -> bool {
        *self == SshState::default()
    }
}

impl Member {
    /// 机器 `machine` 签的是这一段：它的几把公钥、登录账户。别处转来时换不了。
    pub fn text(&self, machine: &str) -> String {
        let Member {
            key, login, user, ..
        } = self;
        let keys = self.ssh.keys.join("\n");
        format!("kuai-host\n{machine}\n{key}\n{login}\n{user}\n{keys}")
    }

    /// 去掉了，之后它自己没再来过。
    pub fn is_gone(&self) -> bool {
        self.gone.as_ref().is_some_and(|gone| gone.at >= self.at)
    }
}

/// 文件里的 [`Member`]：2.24 以前只有「远程」页的数据，一个开关。
#[derive(Default, Deserialize)]
#[serde(default)]
struct KeptMember {
    name: String,
    key: String,
    digests: BTreeMap<String, String>,
    login: String,
    user: String,
    ssh: SshState,
    addrs: Vec<String>,
    sig: String,
    lets: Vec<String>,
    projects: Vec<crate::project::Spot>,
    at: u64,
    switches: BTreeMap<String, Switch>,
    gone: Option<Stamp>,
    off: bool,
    switched: Option<Stamp>,
}

impl From<KeptMember> for Member {
    fn from(kept: KeptMember) -> Member {
        let mut switches = kept.switches;
        if kept.off || kept.switched.is_some() {
            let old = Switch {
                off: kept.off,
                at: kept.switched.unwrap_or_default(),
            };
            switches.entry(Class::Ssh.id().into()).or_insert(old);
        }
        Member {
            name: kept.name,
            key: kept.key,
            digests: kept.digests,
            login: kept.login,
            user: kept.user,
            ssh: kept.ssh,
            addrs: kept.addrs,
            sig: kept.sig,
            lets: kept.lets,
            projects: kept.projects,
            at: kept.at,
            switches,
            gone: kept.gone,
        }
    }
}

/// 一类的开关，和最后一次拨它的时间戳。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Switch {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
    pub at: Stamp,
}

/// 参与的主机和各类的总开关：不管哪一类开没开都交换。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Roll {
    #[serde(default)]
    pub members: BTreeMap<String, Member>,
    #[serde(default)]
    pub classes: BTreeMap<String, Switch>,
    /// 登录权。合并要验签名，不在 [`Replica::merge_roll`] 里做（见 [`Passes::merge`]）
    #[serde(default, skip_serializing_if = "Passes::is_empty")]
    pub passes: Passes,
}

/// 给名单的是哪台。
#[derive(Debug, Clone, Copy)]
pub struct Teller<'a> {
    /// 机器标识
    pub machine: &'a str,
    /// 它能登录本机：说重新打开了哪个也算数
    pub login: bool,
}

/// 几个开关各取后拨的，时间戳晚过 `limit` 的不收。`starts`：没拨过的开着没有。`login`：说的那台能登录本机；不能的
/// 说重新打开了不算数。
fn merge_switches(
    mine: &mut BTreeMap<String, Switch>,
    theirs: &BTreeMap<String, Switch>,
    (login, limit): (bool, u64),
) {
    for (class, switch) in theirs {
        let kept = mine.get(class);
        let newer = kept.is_none_or(|kept| switch.at > kept.at);
        let on = kept.is_none_or(|kept| !kept.off);
        if newer && switch.at.at <= limit && (login || switch.off || on) {
            mine.insert(class.clone(), switch.clone());
        }
    }
}

/// 拨过的开关盖上时间戳。
fn stamp_switches(
    before: Option<&BTreeMap<String, Switch>>,
    after: &mut BTreeMap<String, Switch>,
    now: &Stamp,
) {
    for (class, switch) in after {
        let was = before.and_then(|all| all.get(class));
        if was.map_or(switch.at == Stamp::default(), |was| was.off != switch.off) {
            switch.at = now.clone();
        }
    }
}

/// [`Store`] 里同步要记的：各条记录的时间戳、墓碑、并掉的重复项、参与的主机。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Replica {
    /// 按 [`key`]
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub meta: BTreeMap<String, Meta>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub gone: BTreeMap<String, Gone>,
    /// 并掉的那条的 [`key`] → 留下的那条
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub merged: BTreeMap<String, Merged>,
    /// 按机器标识
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub members: BTreeMap<String, Member>,
    /// 各类的总开关（键是 [`Class::id`]，没有的是开着）
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub classes: BTreeMap<String, Switch>,
    /// 各台的登录权
    #[serde(default, skip_serializing_if = "Passes::is_empty")]
    pub passes: Passes,
    /// 本机发过、见过的最大的时间戳（毫秒）。只归本机，不同步
    #[serde(default, skip_serializing_if = "is_zero")]
    pub clock: u64,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

impl Replica {
    pub fn is_empty(&self) -> bool {
        *self == Replica::default()
    }

    /// 名单里编号 `id` 的那条并进了哪条（认出是同一台主机）；没并的是它自己。
    pub fn kept_as<'a>(&'a self, id: &'a str) -> &'a str {
        settle(&self.merged, SERVER, id)
    }

    /// `class` 类的总开关。
    pub fn class_on(&self, class: Class) -> bool {
        (self.classes.get(class.id())).is_none_or(|switch| !switch.off)
    }

    /// `class` 类在 `machine` 上开着：总开关开着，单独这台的没关。
    pub fn on(&self, class: Class, machine: &str) -> bool {
        let member = self.members.get(machine);
        let switch = member.and_then(|member| member.switches.get(class.id()));
        self.class_on(class) && switch.is_none_or(|switch| !switch.off)
    }

    /// 除了本机 `me`，还有别的主机参与（不管哪几类开着）。
    pub fn others(&self, me: &str) -> bool {
        (self.members.iter()).any(|(machine, member)| machine != me && !member.is_gone())
    }

    /// 从同步里去掉 `machine`：不用了的主机。它自己再来同步就又算参与。返回有没有去掉。
    pub fn forget(&mut self, machine: &str, me: &str, wall: u64) -> bool {
        let next = wall.max(self.clock + 1);
        let member = self.members.get_mut(machine);
        let Some(member) = member.filter(|one| machine != me && !one.is_gone()) else {
            return false;
        };
        self.clock = next.max(member.at);
        member.gone = Some(Stamp {
            at: self.clock,
            by: me.to_string(),
        });
        true
    }

    /// 单独在 `machine` 上关掉的几类（[`Class::id`]）。
    pub fn offs(&self, machine: &str) -> Vec<String> {
        let switches = self.members.get(machine).map(|member| &member.switches);
        (switches.into_iter().flatten())
            .filter(|(_, switch)| switch.off)
            .map(|(class, _)| class.clone())
            .collect()
    }

    pub fn roll(&self) -> Roll {
        Roll {
            members: self.members.clone(),
            classes: self.classes.clone(),
            passes: self.passes.clone(),
        }
    }

    /// 本机 `me` 给 `to` 的一份：没有一类两台都开着的，只说这两台。
    pub fn roll_for(&self, me: &str, to: &str) -> Roll {
        let mut roll = self.roll();
        if !(Class::ALL.into_iter()).any(|class| self.on(class, me) && self.on(class, to)) {
            (roll.members).retain(|machine, _| machine == me || machine == to);
        }
        roll
    }

    /// 名单里要告诉别处的变没变，凭它比：各台的摘要、时刻每次交换都在变，不算。
    pub fn gist(&self) -> Roll {
        let mut roll = self.roll();
        for member in roll.members.values_mut() {
            (member.digests, member.at) = (BTreeMap::new(), 0);
        }
        roll
    }

    /// 并进 `from` 给的名单和开关。`me` 是本机：它的名称、摘要只由本机写。本机登录过去的那些说重新打开了哪个不算数，
    /// 用户关掉的只能在能登录本机的主机上打开。返回变没变。
    pub fn merge_roll(&mut self, theirs: &Roll, me: &str, from: Teller, wall: u64) -> bool {
        let limit = wall.saturating_add(AHEAD);
        let before = self.roll();
        for (machine, member) in theirs.members.iter().filter(|(id, _)| id_ok(id)) {
            let mine = self.members.entry(machine.clone()).or_default();
            // 取新的；它自己来说的就是现在的，别处转来过更新的也照它
            let said = |one: &Member| Member {
                at: 0,
                switches: BTreeMap::new(),
                gone: None,
                ..one.clone()
            };
            let own = machine == from.machine && said(member) != said(mine);
            // 签名公钥认下了，别处说它换了不算，要它自己来说
            let same = mine.key.is_empty() || mine.key == member.key || machine == from.machine;
            if (member.at > mine.at || own)
                && same
                && (1..=limit).contains(&member.at)
                && machine != me
            {
                *mine = Member {
                    at: member.at.max(mine.at + 1),
                    switches: std::mem::take(&mut mine.switches),
                    gone: mine.gone.take(),
                    ..member.clone()
                };
            }
            if (member.gone.as_ref()).is_some_and(|gone| gone.at <= limit) {
                mine.gone = member.gone.clone().max(mine.gone.take());
            }
            merge_switches(&mut mine.switches, &member.switches, (from.login, limit));
        }
        // 去掉了的又来了：还在用
        if let Some(mine) = self.members.get_mut(from.machine)
            && let Some(gone) = &mine.gone
        {
            mine.at = mine.at.max(gone.at + 1);
        }
        merge_switches(&mut self.classes, &theirs.classes, (from.login, limit));
        let members = theirs.members.values();
        let switches = (members.clone().map(|member| &member.switches)).chain([&theirs.classes]);
        let seen = (switches.flat_map(|switches| switches.values()))
            .map(|switch| switch.at.at)
            .chain(members.filter_map(|member| Some(member.gone.as_ref()?.at)))
            .filter(|at| *at <= limit)
            .max();
        self.clock = self.clock.max(seen.unwrap_or(0));
        self.roll() != before
    }
}

/// 一个密码、口令或私钥：`value` 是 None 的是删了（墓碑）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Secret {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// 对哪种登录作数（见 kuaid 的 `sshx::secrets::binding_of`）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub binding: String,
    pub at: Stamp,
}

/// 两台主机交换的一份：同步的记录和它们的时间戳。一类一份（[`Shared::only`]），别的类的几样空着。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shared {
    /// 主机名单
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub servers: Vec<Server>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<Host>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<Group>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub snippets: Vec<Snippet>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forwards: Vec<Forward>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<Key>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub recent: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub routes: BTreeMap<String, BTreeMap<String, RouteTry>>,
    #[serde(default)]
    pub meta: BTreeMap<String, Meta>,
    #[serde(default)]
    pub gone: BTreeMap<String, Gone>,
    #[serde(default)]
    pub merged: BTreeMap<String, Merged>,
    /// 按 kuaid 定的键（主机的密码是 `h:<id>`）
    #[serde(default)]
    pub secrets: BTreeMap<String, Secret>,
}

/// 编号收不收：字母或数字开头，只有字母、数字、`-`、`_`、`~`（撞了号改的，见 [`split_clashes`]），最多 80 个
/// 字。密钥的编号就是它的文件名，主机的写进 ssh 的 `ProxyCommand`，别的主机给的不能照单全收。
pub fn id_ok(id: &str) -> bool {
    let plain = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'~');
    id.len() <= 80 && id.starts_with(|c: char| c.is_ascii_alphanumeric()) && id.bytes().all(plain)
}

/// 键（`<种类>:<编号>`）里的编号收不收。
fn key_ok(key: &str) -> bool {
    key.split_once(':').is_some_and(|(_, id)| id_ok(id))
}

/// 时间戳最多比现在晚这么多（毫秒，一年）。再晚的不收：它把钟顶到头，之后谁也改不动它。
pub const AHEAD: u64 = 365 * 24 * 60 * 60 * 1000;

impl Shared {
    /// 只留 `class` 这一类的：发出去的、收下的都过一遍，关着的那类混不进来。
    pub fn only(mut self, class: Class) -> Shared {
        let kinds = kinds_of(class);
        let ours =
            |key: &String| (key.split_once(':')).is_some_and(|(kind, _)| kinds.contains(&kind));
        match class {
            Class::Ssh => self.servers.clear(),
            _ => {
                let servers = std::mem::take(&mut self.servers);
                self = Shared {
                    servers,
                    meta: self.meta,
                    gone: self.gone,
                    merged: self.merged,
                    ..Shared::default()
                };
            }
        }
        // 只归本机的字段不发给别人
        for server in &mut self.servers {
            *server = Server {
                password_auth: false,
                identity_file: None,
                manual_connect: false,
                disabled: false,
                ..std::mem::take(server)
            };
        }
        self.meta.retain(|key, _| ours(key));
        self.gone.retain(|key, _| ours(key));
        self.merged.retain(|key, _| ours(key));
        self.secrets.retain(|key, _| ours(key));
        self
    }

    /// 编号不合规矩的、时间戳晚过 `limit` 的都去掉。
    fn retain_sound(&mut self, limit: u64) {
        let late: BTreeSet<String> = (self.meta.iter())
            .filter(|(_, meta)| meta.latest().at > limit)
            .map(|(key, _)| key.clone())
            .collect();
        self.meta.retain(|key, _| !late.contains(key));
        let ok = |kind: &str, id: &str| id_ok(id) && !late.contains(&key(kind, id));
        self.servers
            .retain(|one| ok(SERVER, &one.id) && one.reach.is_none() && one.sound());
        self.hosts.retain(|one| ok(HOST, &one.id));
        self.groups.retain(|one| ok(GROUP, &one.id));
        self.snippets.retain(|one| ok(SNIPPET, &one.id));
        self.forwards.retain(|one| ok(FORWARD, &one.id));
        self.keys.retain(|one| ok(KEY, &one.id));
        self.gone
            .retain(|key, gone| key_ok(key) && gone.at.at <= limit);
        self.merged
            .retain(|key, merged| key_ok(key) && id_ok(&merged.to) && merged.at.at <= limit);
        self.secrets
            .retain(|key, secret| key_ok(key) && secret.at.at <= limit);
        self.recent.retain(|_, at| *at <= limit);
        for tries in self.routes.values_mut() {
            tries.retain(|_, tried| tried.at <= limit);
        }
    }
}

/// 发时间戳的钟：不小于见过的最大值加一。
struct Clock<'a> {
    last: u64,
    wall: u64,
    by: &'a str,
}

impl Clock<'_> {
    fn next(&mut self) -> Stamp {
        self.last = self.wall.max(self.last + 1);
        Stamp {
            at: self.last,
            by: self.by.to_string(),
        }
    }
}

/// 一种记录的一张表：id → 记录（JSON 对象），带着原来的先后。
fn table(store: &Store, kind: &str) -> Vec<(String, Map<String, Value>)> {
    match kind {
        SERVER => rows_of(&synced(&store.servers)),
        HOST => rows_of(&store.hosts),
        GROUP => rows_of(&store.groups),
        SNIPPET => rows_of(&store.snippets),
        FORWARD => rows_of(&store.forwards),
        KEY => rows_of(&store.keys),
        _ => Vec::new(),
    }
}

/// 名单里同步的：不经 ssh 的不算。
fn synced(servers: &[Server]) -> Vec<Server> {
    (servers.iter())
        .filter(|server| server.reach.is_none())
        .cloned()
        .collect()
}

/// 把一张表写回 `store`。读不回来的（不该有）丢掉。
fn put_table(store: &mut Store, kind: &str, rows: Vec<Map<String, Value>>) {
    fn items<T: DeserializeOwned>(rows: Vec<Map<String, Value>>) -> Vec<T> {
        (rows.into_iter())
            .filter_map(|row| serde_json::from_value(Value::Object(row)).ok())
            .collect()
    }
    match kind {
        SERVER => {
            store.servers.retain(|server| server.reach.is_some());
            store.servers.splice(0..0, items(rows));
        }
        HOST => store.hosts = items(rows),
        GROUP => store.groups = items(rows),
        SNIPPET => store.snippets = items(rows),
        FORWARD => store.forwards = items(rows),
        KEY => store.keys = items(rows),
        _ => {}
    }
}

fn name_of(row: &Map<String, Value>) -> String {
    (row.get("name").and_then(Value::as_str))
        .unwrap_or_default()
        .to_string()
}

/// 两条记录有哪些字段不同（不算 id 和只归本机的）。
fn changed_fields(kind: &str, old: &Map<String, Value>, new: &Map<String, Value>) -> Vec<String> {
    let names: BTreeSet<&String> = old.keys().chain(new.keys()).collect();
    (names.into_iter())
        .filter(|name| *name != "id" && !local_fields(kind).contains(&name.as_str()))
        .filter(|name| old.get(*name) != new.get(*name))
        .cloned()
        .collect()
}

/// 本机的一串改动做完以后：`before` 是改之前的，`after` 是改完的。变了的字段盖上新的时间戳，删掉的
/// 记墓碑，开关同步的记下先后。没有时间戳的记录（升级上来的）补上，先后照列表里的顺序。`me` 是本机的
/// 标识，`wall` 是现在（Unix 毫秒）。
pub fn stamp(before: &Store, after: &mut Store, me: &str, wall: u64) {
    let start = after.replica.clock.max(before.replica.clock);
    let mut clock = Clock {
        last: start,
        wall,
        by: me,
    };
    let now = clock.next();
    // 这次盖没盖时间戳：没盖就不推进钟（交换时补时间戳，什么都没补不该算改动）
    let issued = |after: &Store| after.replica != before.replica;
    for kind in KINDS {
        let old: BTreeMap<String, Map<String, Value>> = table(before, kind).into_iter().collect();
        let new = table(after, kind);
        let count = new.len() as u64;
        let ids: BTreeSet<&String> = new.iter().map(|(id, _)| id).collect();
        for (index, (id, row)) in new.iter().enumerate() {
            let key = key(kind, id);
            match (after.replica.meta.get_mut(&key), old.get(id)) {
                (Some(meta), Some(prev)) => {
                    for field in changed_fields(kind, prev, row) {
                        meta.fields.insert(field, now.clone());
                    }
                }
                // 升级上来、还没有时间戳的：照列表的先后补上，都早于这次改动
                (None, Some(prev)) => {
                    let base = Stamp {
                        at: now.at.saturating_sub(count - index as u64),
                        by: me.to_string(),
                    };
                    let mut meta = Meta::new(base);
                    for field in changed_fields(kind, prev, row) {
                        meta.fields.insert(field, now.clone());
                    }
                    after.replica.meta.insert(key, meta);
                }
                (_, None) => {
                    let meta = match kind == SERVER && is_own(id, me) {
                        true => enrolled(row, now.clone()),
                        false => Meta::new(now.clone()),
                    };
                    after.replica.meta.insert(key, meta);
                }
            }
        }
        for (id, row) in &old {
            if !ids.contains(id) {
                let key = key(kind, id);
                after.replica.meta.remove(&key);
                let gone = Gone {
                    at: now.clone(),
                    name: name_of(row),
                };
                after.replica.gone.insert(key, gone);
            }
        }
    }
    // 记录没了、时间戳还在的（手改了状态文件）清掉
    let live: BTreeSet<String> = (KINDS.iter())
        .flat_map(|kind| table(after, kind).into_iter().map(|(id, _)| key(kind, &id)))
        .collect();
    after.replica.meta.retain(|key, _| live.contains(key));
    for (machine, member) in &mut after.replica.members {
        let was = (before.replica.members.get(machine)).map(|member| &member.switches);
        stamp_switches(was, &mut member.switches, &now);
    }
    stamp_switches(
        Some(&before.replica.classes),
        &mut after.replica.classes,
        &now,
    );
    after.replica.clock = match issued(after) {
        true => clock.last,
        false => start,
    };
}

/// 本机自己登记的那条（编号就是机器标识）的时间戳：没填的几项（名称、地址）算从来没改过，和别的主机添加它时填的
/// 并到一起时盖不掉人家填的。
fn enrolled(row: &Map<String, Value>, now: Stamp) -> Meta {
    let mut meta = Meta::new(now);
    for field in [
        "name",
        "destination",
        "also",
        "jump",
        "start_dir",
        "forward_agent",
    ] {
        let blank = match row.get(field) {
            None => true,
            Some(Value::String(text)) => text.is_empty(),
            Some(_) => false,
        };
        if blank {
            meta.fields.insert(field.into(), Stamp::default());
        }
    }
    meta
}

/// `id` 是机器 `machine` 自己登记的那条（[`enroll`]）。
fn is_own(id: &str, machine: &str) -> bool {
    (id.strip_prefix(machine)).is_some_and(|rest| rest.is_empty() || rest.starts_with('~'))
}

/// 名单只留自己 `me`，和别的主机有关的都清掉，不留墓碑：不是删了它们，是这台退出了。自己那条换一个编号（`wall` 是现在，
/// Unix 毫秒）：原来的在别处已经删了、可能还并进过哪条，再加入时用回它，别处照旧当成删了的。
pub fn alone(store: &mut Store, me: &str, wall: u64) {
    let mine = |server: &Server| server.machine.as_deref() == Some(me);
    let ops: Vec<Op> = (store
        .servers
        .iter()
        .filter(|server| !mine(server) && server.reach.is_none()))
    .map(|server| Op::RemoveServer {
        id: server.id.clone(),
    })
    .collect();
    let _ = store.apply(&ops, cfg!(windows));
    for server in store.servers.iter_mut().filter(|server| mine(server)) {
        server.id = format!("{me}~{wall}");
    }
    store.replica.meta.retain(|key, _| !key.starts_with("m:"));
    store.replica.gone.retain(|key, _| !key.starts_with("m:"));
    store.replica.merged.retain(|key, _| !key.starts_with("m:"));
    store.replica.members.retain(|machine, _| machine == me);
    store.replica.passes = Passes::default();
}

/// 从名单里移除了的几台（机器标识 → 接替它的那台，没有的是空的）：它们的登记删掉，指着它们的改指接替的。接替的还没登记
/// 的（[`waits`]）先留着。返回变没变（墓碑、时间戳由之后的 [`stamp`] 记）。
pub fn expel(store: &mut Store, removed: &BTreeMap<String, String>, me: &str) -> bool {
    let mut ops = Vec::new();
    for (machine, heir) in removed {
        if waits(store, removed, machine) {
            continue;
        }
        let Some(old) = store.server_of(machine).cloned() else {
            continue;
        };
        if let Some(new) = store.server_of(heir).map(|new| new.id.clone()) {
            hand_over(store, &old, &new, me);
        }
        ops.push(Op::RemoveServer { id: old.id });
    }
    !ops.is_empty() && store.apply(&ops, cfg!(windows)).unwrap_or(false)
}

/// 移除了的 `machine` 有主机接替，那台的登记还没传过来：先不删，不然指着它的不知道改指谁。
pub fn waits(store: &Store, removed: &BTreeMap<String, String>, machine: &str) -> bool {
    let heir = removed.get(machine).filter(|heir| !heir.is_empty());
    heir.is_some_and(|heir| !removed.contains_key(heir) && store.server_of(heir).is_none())
}

/// 指着登记 `old` 的都改指 `new`（编号）；只归本机的几项，`new` 没设过的用它的。
fn hand_over(store: &mut Store, old: &Server, new: &str, me: &str) {
    let own = (store.server(new)).is_some_and(|one| one.machine.as_deref() == Some(me));
    for repos in store.workspaces.iter_mut().map(|one| &mut one.repos) {
        for repo in repos.iter_mut() {
            if repo.server.as_deref() == Some(&old.id) {
                repo.server = (!own).then(|| new.to_string());
            }
        }
        let mut had = BTreeSet::new();
        repos.retain(|repo| had.insert((repo.server.clone(), repo.path.clone())));
    }
    for server in &mut store.servers {
        if server.jump.as_deref() == Some(&old.id) {
            server.jump = (server.id != new).then(|| new.to_string());
        }
        if server.id == new {
            server.manual_connect |= old.manual_connect;
        }
    }
}

/// 主机 `old` 重装了系统，换成了 `new`（都是编号）：名称和设置用原来的。
pub fn succeed(store: &mut Store, old: &str, new: &str) {
    let Some(old) = store.server(old).cloned() else {
        return;
    };
    let called = old.machine.as_ref().and_then(|one| {
        let member = store.replica.members.get(one)?;
        Some(member.name.clone())
    });
    let Some(new) = store.servers.iter_mut().find(|one| one.id == new) else {
        return;
    };
    new.name = match old.name.is_empty() {
        true => called.unwrap_or_default(),
        false => old.name,
    };
    new.forward_agent |= old.forward_agent;
    if old.start_dir.is_some() {
        new.start_dir = old.start_dir;
    }
    if old.jump.as_deref() != Some(&new.id) && old.jump.is_some() {
        new.jump = old.jump;
    }
}

/// 别处给的名单里，删主机的只有两种作数：那台已经移除了（`removed`），或者还不知道它是哪台机器。没有登录权的主机改不了
/// 别人在不在名单里。
pub fn keep_listed(store: &Store, theirs: &mut Shared, removed: &BTreeSet<String>) {
    theirs.gone.retain(|gone, _| {
        let id = gone
            .strip_prefix(SERVER)
            .and_then(|rest| rest.strip_prefix(':'));
        let listed = id.and_then(|id| store.servers.iter().find(|server| server.id == id));
        let machine = listed.and_then(|server| server.machine.as_ref());
        machine.is_none_or(|machine| removed.contains(machine))
    });
    // 两台机器的登记并不到一起
    theirs.merged.retain(|from, merged| {
        let machine = |id: Option<&str>| {
            let listed = store
                .servers
                .iter()
                .find(|server| Some(server.id.as_str()) == id);
            listed.and_then(|server| server.machine.clone())
        };
        let id = from
            .strip_prefix(SERVER)
            .and_then(|rest| rest.strip_prefix(':'));
        id.is_none()
            || machine(id)
                .zip(machine(Some(&merged.to)))
                .is_none_or(|(a, b)| a == b)
    });
}

/// 名单里没有本机 `me` 就登记上。返回变没变（时间戳由之后的 [`stamp`] 盖）。编号是机器标识；登记过、后来并给了别的
/// 机器的那条的，后面加个数。
pub fn enroll(store: &mut Store, me: &str) -> bool {
    let listed = |server: &Server| server.machine.as_deref() == Some(me);
    if me.is_empty() || !id_ok(me) || store.servers.iter().any(listed) {
        return false;
    }
    let used = |id: &String| {
        let key = key(SERVER, id);
        store.replica.merged.contains_key(&key) || store.replica.gone.contains_key(&key)
    };
    let mut ids = [me.to_string()]
        .into_iter()
        .chain((2..).map(|n| format!("{me}~{n}")));
    let id = ids.find(|id| !used(id)).unwrap_or_default();
    store.servers.push(Server {
        id,
        machine: Some(me.to_string()),
        ..Server::default()
    });
    true
}

/// 本机这份要交换的，各类都在（密码另由 kuaid 放进去）。没有时间戳的记录先补上。
pub fn shared(store: &mut Store, me: &str, wall: u64) -> Shared {
    let before = store.clone();
    stamp(&before, store, me, wall);
    part(store)
}

/// 同 [`shared`]，不补时间戳，只读出来（算摘要用）。
pub fn part(store: &Store) -> Shared {
    Shared {
        gone: store.replica.gone.clone(),
        merged: store.replica.merged.clone(),
        ..parts(store)
    }
}

/// 一份的摘要（十六进制）：两份同步的内容一样，摘要就一样。不含只归本机的字段；密码只算它
/// 的摘要。记录按 id 排，列表里的先后不算。
pub fn digest(shared: &Shared) -> String {
    fn sorted<T: Serialize>(kind: &str, list: &[T]) -> Vec<Value> {
        let mut rows: Vec<(String, Value)> = (list.iter())
            .filter_map(|item| match serde_json::to_value(item).ok()? {
                Value::Object(mut map) => {
                    for field in local_fields(kind) {
                        map.remove(*field);
                    }
                    let id = map.get("id")?.as_str()?.to_string();
                    Some((id, Value::Object(map)))
                }
                _ => None,
            })
            .collect();
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        rows.into_iter().map(|(_, row)| row).collect()
    }
    let secrets: BTreeMap<&String, (String, &str, &Stamp)> = (shared.secrets.iter())
        .map(|(key, secret)| {
            let value = (secret.value.as_deref())
                .map(|value| hex(&Sha256::digest(value.as_bytes())))
                .unwrap_or_default();
            (key, (value, secret.binding.as_str(), &secret.at))
        })
        .collect();
    let whole = serde_json::json!({
        "servers": sorted(SERVER, &shared.servers),
        "hosts": sorted(HOST, &shared.hosts),
        "groups": sorted(GROUP, &shared.groups),
        "snippets": sorted(SNIPPET, &shared.snippets),
        "forwards": sorted(FORWARD, &shared.forwards),
        "keys": sorted(KEY, &shared.keys),
        "recent": shared.recent,
        "routes": shared.routes,
        "meta": shared.meta,
        "gone": shared.gone,
        "merged": shared.merged,
        "secrets": secrets,
    });
    hex(&Sha256::digest(whole.to_string().as_bytes()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// 一条记录（JSON）带着它的时间戳。
type Row = (Map<String, Value>, Meta);

/// 两边的同一条记录按字段合并：每个字段取时间戳大的那边（一样大的取本机的）。只归本机的字段用本机的。
fn merge_row(kind: &str, mine: Row, theirs: Row) -> Row {
    let (mut row, meta) = mine;
    let (other, other_meta) = theirs;
    let names: BTreeSet<String> = (row.keys())
        .chain(other.keys())
        .chain(meta.fields.keys())
        .chain(other_meta.fields.keys())
        .filter(|name| *name != "id" && !local_fields(kind).contains(&name.as_str()))
        .cloned()
        .collect();
    let base = meta.base.clone().max(other_meta.base.clone());
    let born = meta.born().clone().min(other_meta.born().clone());
    let mut fields = BTreeMap::new();
    for name in names {
        let (mine_at, theirs_at) = (meta.of(&name), other_meta.of(&name));
        // 是哪台机器：先认下的算数
        if kind == SERVER && name == "machine" {
            let (kept, at) = match (row.get(&name), other.get(&name)) {
                (Some(mine), Some(theirs))
                    if (theirs_at, theirs.as_str()) < (mine_at, mine.as_str()) =>
                {
                    (Some(theirs.clone()), theirs_at)
                }
                (None, Some(theirs)) => (Some(theirs.clone()), theirs_at),
                (Some(mine), _) => (Some(mine.clone()), mine_at),
                (None, None) => (None, mine_at.max(theirs_at)),
            };
            let at = at.clone();
            if let Some(kept) = kept {
                row.insert(name.clone(), kept);
            }
            if at != base {
                fields.insert(name, at);
            }
            continue;
        }
        if theirs_at > mine_at {
            match other.get(&name) {
                Some(value) => row.insert(name.clone(), value.clone()),
                None => row.remove(&name),
            };
        }
        let at = mine_at.max(theirs_at).clone();
        // 比 `base` 早的也记：自己登记的那条有没填的几项（[`enrolled`]）
        if at != base {
            fields.insert(name, at);
        }
    }
    let born = (born != base).then_some(born);
    (row, Meta { base, fields, born })
}

/// 合并的经过：本机这份变没变，这次并掉了几条重复的。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    pub changed: bool,
    /// 这次新并掉的重复项（种类、并掉的 id、留下的 id）
    pub folded: Vec<(String, String, String)>,
    /// 本机的记录撞了号、改了 id 的（旧键、新键）：kuaid 照着改密码的键
    pub renamed: Vec<(String, String)>,
}

/// 升级前各台各自建的、恰好同一个 id 的两条（建它们的主机不同）：后建的那条改 id，加上建它的主机标识
/// 的前 8 位，指向它的引用跟着改。各台照同一个规矩改，结果一样。本机改了的记在返回值里。
fn split_clashes(store: &mut Store, theirs: &mut Shared) -> Vec<(String, String)> {
    let mut mine = parts(store);
    let mut renamed = Vec::new();
    for kind in KINDS {
        let ids: Vec<String> = (rows_of_kind(&mine, kind).into_iter())
            .map(|(id, _)| id)
            .filter(|id| {
                rows_of_kind(theirs, kind)
                    .iter()
                    .any(|(other, _)| other == id)
            })
            .collect();
        for id in ids {
            let key = key(kind, &id);
            let (Some(a), Some(b)) = (mine.meta.get(&key), theirs.meta.get(&key)) else {
                continue;
            };
            if a.born().by == b.born().by {
                continue;
            }
            let mine_later = a.born() > b.born();
            let later = if mine_later { a.born() } else { b.born() };
            let short: String = (later.by.chars())
                .filter(char::is_ascii_alphanumeric)
                .take(8)
                .collect();
            let to = format!("{id}~{short}");
            if mine_later {
                rename(&mut mine, kind, &id, &to);
                renamed.push((key, self::key(kind, &to)));
            } else {
                rename(theirs, kind, &id, &to);
            }
        }
    }
    if !renamed.is_empty() {
        store.servers.retain(|server| server.reach.is_some());
        store.servers.splice(0..0, mine.servers);
        store.hosts = mine.hosts;
        store.groups = mine.groups;
        store.snippets = mine.snippets;
        store.forwards = mine.forwards;
        store.keys = mine.keys;
        store.recent = mine.recent;
        store.routes = mine.routes;
        store.replica.meta = mine.meta;
    }
    renamed
}

/// 本机同步的那几项（改 id 用）。
fn parts(store: &Store) -> Shared {
    Shared {
        servers: synced(&store.servers),
        hosts: store.hosts.clone(),
        groups: store.groups.clone(),
        snippets: store.snippets.clone(),
        forwards: store.forwards.clone(),
        keys: store.keys.clone(),
        recent: store.recent.clone(),
        routes: store.routes.clone(),
        meta: store.replica.meta.clone(),
        ..Default::default()
    }
}

fn rows_of_kind(parts: &Shared, kind: &str) -> Vec<(String, Map<String, Value>)> {
    match kind {
        SERVER => rows_of(&parts.servers),
        HOST => rows_of(&parts.hosts),
        GROUP => rows_of(&parts.groups),
        SNIPPET => rows_of(&parts.snippets),
        FORWARD => rows_of(&parts.forwards),
        KEY => rows_of(&parts.keys),
        _ => Vec::new(),
    }
}

/// 一份里把 `kind` 的 `from` 改成 `to`：记录、时间戳、引用、上次连接、密码的键。
fn rename(parts: &mut Shared, kind: &str, from: &str, to: &str) {
    let swap = |slot: &mut Option<String>| {
        if slot.as_deref() == Some(from) {
            *slot = Some(to.to_string());
        }
    };
    match kind {
        SERVER => {
            for server in &mut parts.servers {
                if server.id == from {
                    server.id = to.to_string();
                }
                swap(&mut server.jump);
            }
        }
        HOST => {
            for host in &mut parts.hosts {
                if host.id == from {
                    host.id = to.to_string();
                }
                swap(&mut host.jump);
            }
            for group in &mut parts.groups {
                swap(&mut group.jump);
            }
            for forward in &mut parts.forwards {
                if forward.host == from {
                    forward.host = to.to_string();
                }
            }
            if let Some(at) = parts.recent.remove(from) {
                parts.recent.insert(to.to_string(), at);
            }
            move_routes(&mut parts.routes, |host| {
                (host == from).then(|| to.to_string())
            });
        }
        GROUP => {
            for group in &mut parts.groups {
                if group.id == from {
                    group.id = to.to_string();
                }
                swap(&mut group.parent);
            }
            for host in &mut parts.hosts {
                swap(&mut host.group);
            }
        }
        SNIPPET => {
            for snippet in &mut parts.snippets {
                if snippet.id == from {
                    snippet.id = to.to_string();
                }
            }
            for host in &mut parts.hosts {
                swap(&mut host.run);
            }
        }
        FORWARD => {
            for forward in &mut parts.forwards {
                if forward.id == from {
                    forward.id = to.to_string();
                }
            }
        }
        KEY => {
            for item in &mut parts.keys {
                if item.id == from {
                    item.id = to.to_string();
                }
            }
            for host in &mut parts.hosts {
                swap(&mut host.key);
            }
            for group in &mut parts.groups {
                swap(&mut group.key);
            }
        }
        _ => {}
    }
    if let Some(meta) = parts.meta.remove(&key(kind, from)) {
        parts.meta.insert(key(kind, to), meta);
    }
    if let Some(secret) = parts.secrets.remove(&key(kind, from)) {
        parts.secrets.insert(key(kind, to), secret);
    }
}

/// 把 `theirs` 合并进本机的 `store`（只动同步的那几项）。`me` 是本机的标识，`wall` 是现在（Unix 毫秒）。
/// `theirs` 里撞了号的记录先改了 id（连同它的密码的键），之后拿它合并密码（[`merge_secrets`]），本机的
/// 密码照 [`Outcome::renamed`] 改键。
pub fn merge(store: &mut Store, theirs: &mut Shared, me: &str, wall: u64) -> Outcome {
    theirs.retain_sound(wall.saturating_add(AHEAD));
    let start = store.clone();
    stamp(&start, store, me, wall);
    let before = store.clone();
    let renamed = split_clashes(store, theirs);
    let theirs = &*theirs;
    let mut clock = Clock {
        last: store.replica.clock.max(latest_seen(theirs)),
        wall,
        by: me,
    };
    let replica = &mut store.replica;
    for (key, gone) in &theirs.gone {
        let newer = replica.gone.get(key).is_none_or(|mine| gone.at > mine.at);
        if newer {
            replica.gone.insert(key.clone(), gone.clone());
        }
    }
    for (key, merged) in &theirs.merged {
        let keep = match replica.merged.get(key) {
            None => true,
            // 两台各自并了同一条：取先并的（一样就比留下的 id），各台结果一样
            Some(mine) => (&merged.at, &merged.to) < (&mine.at, &mine.to),
        };
        if keep {
            replica.merged.insert(key.clone(), merged.clone());
        }
    }
    for (id, at) in &theirs.recent {
        let mine = store.recent.entry(id.clone()).or_default();
        *mine = (*mine).max(*at);
    }
    for (key, tries) in &theirs.routes {
        merge_tries(store.routes.entry(key.clone()).or_default(), tries);
    }

    let mut tables: BTreeMap<&str, BTreeMap<String, Row>> = BTreeMap::new();
    for kind in KINDS {
        let mut rows: BTreeMap<String, Row> = BTreeMap::new();
        for (id, row) in table(store, kind) {
            let meta = (store.replica.meta.get(&key(kind, &id)))
                .cloned()
                .unwrap_or_default();
            rows.insert(id, (row, meta));
        }
        for (id, row) in rows_of_kind(theirs, kind) {
            let meta = theirs
                .meta
                .get(&key(kind, &id))
                .cloned()
                .unwrap_or_default();
            let merged = match rows.remove(&id) {
                Some(mine) => merge_row(kind, mine, (row, meta)),
                None => {
                    // 新来的：只归本机的字段用默认的
                    let mut row = row;
                    for field in local_fields(kind) {
                        row.remove(*field);
                    }
                    (row, meta)
                }
            };
            rows.insert(id, merged);
        }
        tables.insert(kind, rows);
    }

    let mut folded = Vec::new();
    fold_merged(
        &mut tables,
        &store.replica.merged,
        (&mut store.recent, &mut store.routes),
    );
    for kind in KINDS {
        let found = duplicates(kind, &tables);
        for (from, to) in found {
            if kind == SERVER
                && let Some(rows) = tables.get_mut(kind)
            {
                join_addresses(rows, &from, &to, &mut clock);
            }
            let name = (tables.get(kind).and_then(|rows| rows.get(&from)))
                .map(|(row, _)| name_of(row))
                .unwrap_or_default();
            let entry = Merged {
                to: to.clone(),
                at: clock.next(),
                name,
            };
            store.replica.merged.insert(key(kind, &from), entry);
            folded.push((kind.to_string(), from, to));
        }
        fold_merged(
            &mut tables,
            &store.replica.merged,
            (&mut store.recent, &mut store.routes),
        );
    }

    for kind in KINDS {
        let rows = tables.remove(kind).unwrap_or_default();
        let mut live: Vec<(Stamp, String, Row)> = Vec::new();
        for (id, (row, meta)) in rows {
            let key = key(kind, &id);
            let dead =
                (store.replica.gone.get(&key)).is_some_and(|gone| gone.at >= *meta.touched(kind));
            if dead {
                store.replica.meta.remove(&key);
                continue;
            }
            live.push((meta.born().clone(), id, (row, meta)));
        }
        // 各台的先后一样：按建的先后
        live.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        let mut out = Vec::new();
        for (_, id, (row, meta)) in live {
            store.replica.meta.insert(key(kind, &id), meta);
            out.push(row);
        }
        put_table(store, kind, out);
    }
    follow(store, &renamed, me);
    store.prune(cfg!(windows));
    // 合并带进来的、被收掉的（转发的主机没了等）不留时间戳
    let live: BTreeSet<String> = (KINDS.iter())
        .flat_map(|kind| table(store, kind).into_iter().map(|(id, _)| key(kind, &id)))
        .collect();
    store.replica.meta.retain(|key, _| live.contains(key));
    store.replica.clock = clock.last;
    let changed = shared_part(store) != shared_part(&before);
    Outcome {
        changed,
        folded,
        renamed,
    }
}

/// 工作区里引用的主机改了 id（`renamed`）、并掉了：跟着改指。指着本机自己的是本机的仓库。
fn follow(store: &mut Store, renamed: &[(String, String)], me: &str) {
    let merged = &store.replica.merged;
    let mine = (store.servers.iter())
        .find(|server| server.machine.as_deref() == Some(me))
        .map(|server| server.id.clone());
    for repo in store.workspaces.iter_mut().flat_map(|one| &mut one.repos) {
        let Some(id) = &repo.server else {
            continue;
        };
        let moved = (renamed.iter())
            .find(|(from, _)| *from == key(SERVER, id))
            .and_then(|(_, to)| to.split_once(':'));
        let id = moved.map_or(id.as_str(), |(_, to)| to);
        let to = settle(merged, SERVER, id).to_string();
        repo.server = Some(to).filter(|to| mine.as_ref() != Some(to));
    }
}

/// `from` 要并进 `to`：两条的地址都留着，头一个以外的放进 [`Server::also`]。只在头一次并的时候算，之后按时间戳
/// 合并：删掉的地址不会又冒出来。
fn join_addresses(rows: &mut BTreeMap<String, Row>, from: &str, to: &str, clock: &mut Clock) {
    let addresses = |(row, _): &Row| -> Vec<String> {
        let first = row.get("destination").and_then(Value::as_str);
        let also = row.get("also").and_then(Value::as_array);
        (first.into_iter())
            .chain(also.into_iter().flatten().filter_map(Value::as_str))
            .filter(|address| !address.is_empty())
            .map(str::to_string)
            .collect()
    };
    let (Some(keep), Some(gone)) = (rows.get(to), rows.get(from)) else {
        return;
    };
    // 并完用谁的地址：后改的那条的（见 merge_row）
    let field = "destination";
    let newer = gone.1.of(field) > keep.1.of(field);
    let (first, second) = if newer { (gone, keep) } else { (keep, gone) };
    let mut all: Vec<String> = Vec::new();
    for address in addresses(first).into_iter().chain(addresses(second)) {
        if !all.contains(&address) {
            all.push(address);
        }
    }
    let main = first.0.get(field).and_then(Value::as_str);
    let also: Vec<Value> = (all.into_iter())
        .filter(|address| Some(address.as_str()) != main)
        .map(Value::String)
        .collect();
    let had = |(row, _): &Row| {
        (row.get("also").and_then(Value::as_array))
            .cloned()
            .unwrap_or_default()
    };
    // 并完本来就是这几个：不动，重复并不会一直涨
    let later = if gone.1.of("also") > keep.1.of("also") {
        gone
    } else {
        keep
    };
    if had(later) == also {
        return;
    }
    let at = clock.next();
    if let Some((row, meta)) = rows.get_mut(to) {
        row.insert("also".into(), Value::Array(also));
        meta.fields.insert("also".into(), at);
    }
}

/// 同步的那几项（判断合并有没有改动用）。
fn shared_part(store: &Store) -> Value {
    serde_json::json!({
        "servers": store.servers, "workspaces": store.workspaces,
        "hosts": store.hosts, "groups": store.groups, "snippets": store.snippets,
        "forwards": store.forwards, "keys": store.keys, "recent": store.recent, "routes": store.routes, "meta": store.replica.meta,
        "gone": store.replica.gone, "merged": store.replica.merged,
    })
}

fn rows_of<T: Serialize>(list: &[T]) -> Vec<(String, Map<String, Value>)> {
    (list.iter())
        .filter_map(|item| match serde_json::to_value(item).ok()? {
            Value::Object(map) => {
                let id = map.get("id")?.as_str()?.to_string();
                Some((id, map))
            }
            _ => None,
        })
        .collect()
}

/// `theirs` 里最大的时间戳（毫秒）：本机之后发的都要比它大。
fn latest_seen(theirs: &Shared) -> u64 {
    let metas = (theirs.meta.values()).map(|meta| meta.latest().at);
    let gones = theirs.gone.values().map(|gone| gone.at.at);
    let merged = theirs.merged.values().map(|merged| merged.at.at);
    let secrets = theirs.secrets.values().map(|secret| secret.at.at);
    (metas.chain(gones).chain(merged).chain(secrets))
        .max()
        .unwrap_or(0)
}

/// 顺着 `merged` 找到最后留下的那条（并的链不会绕圈：留下的总是先建的；万一绕了也停）。
fn settle<'a>(merged: &'a BTreeMap<String, Merged>, kind: &str, id: &'a str) -> &'a str {
    let mut at = id;
    for _ in 0..16 {
        match merged.get(&key(kind, at)) {
            Some(next) if next.to != at => at = &next.to,
            _ => break,
        }
    }
    at
}

/// 并掉的记录：字段按时间戳并进留下的那条，自己去掉；引用它的改指留下的那条。
fn fold_merged(
    tables: &mut BTreeMap<&str, BTreeMap<String, Row>>,
    merged: &BTreeMap<String, Merged>,
    (recent, routes): (&mut BTreeMap<String, u64>, &mut Routes),
) {
    for kind in KINDS {
        let Some(rows) = tables.get_mut(kind) else {
            continue;
        };
        let gone: Vec<String> = (rows.keys())
            .filter(|id| settle(merged, kind, id) != id.as_str())
            .cloned()
            .collect();
        for from in gone {
            let to = settle(merged, kind, &from).to_string();
            let Some((mut row, meta)) = rows.remove(&from) else {
                continue;
            };
            row.insert("id".into(), Value::String(to.clone()));
            let folded = match rows.remove(&to) {
                Some(mut keep) => {
                    // 只归本机的：留下的那条没设过的，用并掉的那条的
                    if kind == SERVER {
                        for field in local_fields(kind) {
                            if let Some(value) = row.get(*field)
                                && !keep.0.contains_key(*field)
                            {
                                keep.0.insert((*field).into(), value.clone());
                            }
                        }
                    }
                    let born = keep.1.born().clone();
                    let (row, mut meta) = merge_row(kind, keep, (row, meta));
                    // 先后照留下的那条：它自己登记得再早，也排在添加它的时候
                    if kind == SERVER {
                        meta.born = (born != meta.base).then_some(born);
                    }
                    (row, meta)
                }
                // 留下的那条这里还没有（另一台并的、它还没传过来）：先用并掉的这条顶上
                None => (row, meta),
            };
            rows.insert(to, folded);
        }
    }
    // 引用：主机的跳板机、分组、连接后运行；分组的上级、跳板机；转发经的主机
    let fix = |row: &mut Map<String, Value>, field: &str, kind: &str| {
        if let Some(Value::String(id)) = row.get(field) {
            let to = settle(merged, kind, id);
            if to != id {
                row.insert(field.into(), Value::String(to.to_string()));
            }
        }
    };
    for (kind, rows) in tables.iter_mut() {
        for (row, _) in rows.values_mut() {
            match *kind {
                SERVER => fix(row, "jump", SERVER),
                HOST => {
                    fix(row, "jump", HOST);
                    fix(row, "group", GROUP);
                    fix(row, "run", SNIPPET);
                    fix(row, "key", KEY);
                }
                GROUP => {
                    fix(row, "parent", GROUP);
                    fix(row, "jump", HOST);
                    fix(row, "key", KEY);
                }
                FORWARD => fix(row, "host", HOST),
                _ => {}
            }
        }
    }
    let moved: Vec<(String, String)> = (recent.keys())
        .map(|id| (id.clone(), settle(merged, HOST, id).to_string()))
        .filter(|(from, to)| from != to)
        .collect();
    for (from, to) in moved {
        if let Some(at) = recent.remove(&from) {
            let mine = recent.entry(to).or_default();
            *mine = (*mine).max(at);
        }
    }
    move_routes(routes, |host| {
        let to = settle(merged, HOST, host);
        (to != host).then(|| to.to_string())
    });
}

/// 各条路径试过的结果（[`Store::routes`]）
type Routes = BTreeMap<String, BTreeMap<String, RouteTry>>;

/// 两份试过的结果并起来：每条路径取后试的那次。
fn merge_tries(mine: &mut BTreeMap<String, RouteTry>, theirs: &BTreeMap<String, RouteTry>) {
    for (via, tried) in theirs {
        let newer = mine.get(via).is_none_or(|kept| tried > kept);
        if newer {
            mine.insert(via.clone(), tried.clone());
        }
    }
}

/// 主机改了 id、并掉了：它试过的结果挪到 `to` 给的新 id 下（同一台发起的并起来）。
fn move_routes(routes: &mut Routes, to: impl Fn(&str) -> Option<String>) {
    let moved: Vec<(String, String)> = (routes.keys())
        .filter_map(|key| {
            let (host, origin) = key.rsplit_once('@')?;
            Some((key.clone(), crate::store::route_key(&to(host)?, origin)))
        })
        .collect();
    for (from, to) in moved {
        if let Some(tries) = routes.remove(&from) {
            merge_tries(routes.entry(to).or_default(), &tries);
        }
    }
}

/// 这一种里该并的重复项（并掉的 id、留下的 id）：认的特征一样、建它们的主机不同。一组里先建的留下，
/// 和它不是同一台主机建的都并进它；同一台建的重复是有意的，不并。名单里的主机看的是机器标识，谁建的都并。
fn duplicates(kind: &str, tables: &BTreeMap<&str, BTreeMap<String, Row>>) -> Vec<(String, String)> {
    let Some(rows) = tables.get(kind) else {
        return Vec::new();
    };
    let groups = tables.get(GROUP);
    let mut by_trait: BTreeMap<String, Vec<(&Stamp, &String)>> = BTreeMap::new();
    for (id, (row, meta)) in rows {
        if let Some(mark) = identity(kind, row, groups) {
            by_trait.entry(mark).or_default().push((meta.born(), id));
        }
    }
    let mut out = Vec::new();
    for (mark, mut same) in by_trait {
        if same.len() < 2 {
            continue;
        }
        same.sort();
        // 它自己登记的那条排最后：让给别人添加的
        if kind == SERVER {
            same.sort_by_key(|(born, id)| (is_own(id, &mark), *born, *id));
        }
        let (first, keep) = same[0];
        for (base, id) in &same[1..] {
            if base.by != first.by || kind == SERVER {
                out.push(((*id).clone(), keep.clone()));
            }
        }
    }
    out
}

/// 认重复用的特征；认不出的（地址空着）是 None。
fn identity(
    kind: &str,
    row: &Map<String, Value>,
    groups: Option<&BTreeMap<String, Row>>,
) -> Option<String> {
    let text = |field: &str| {
        (row.get(field).and_then(Value::as_str))
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    match kind {
        SERVER => {
            let machine = text("machine");
            (!machine.is_empty()).then_some(machine)
        }
        HOST => {
            // 插件连的：同一种连接方式、填的一样
            if let Some(connect) = row.get("connect").filter(|one| one.is_object()) {
                let part = |name: &str| connect.get(name).cloned().unwrap_or_default();
                let parts = ["plugin", "id", "values"].map(|name| part(name).to_string());
                return Some(format!("connect\n{}", parts.join("\n")));
            }
            let target = crate::ssh::Target::parse(&text("destination"));
            if target.host.is_empty() {
                return None;
            }
            let mut user = target.user.clone();
            // 没写用户名的用分组（逐级向上）的默认值
            let mut group = row.get("group").and_then(Value::as_str).map(str::to_string);
            let mut hops = 0;
            while user.is_empty()
                && let Some(id) = group.take()
                && hops < 16
            {
                hops += 1;
                let Some((parent, _)) = groups.and_then(|groups| groups.get(&id)) else {
                    break;
                };
                user = (parent.get("user").and_then(Value::as_str))
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                group = parent
                    .get("parent")
                    .and_then(Value::as_str)
                    .map(str::to_string);
            }
            let port = match target.port.as_str() {
                "" => "22",
                port => port,
            };
            Some(format!("{}\n{port}\n{user}", target.host.to_lowercase()))
        }
        GROUP => {
            let name = text("name");
            (!name.is_empty()).then(|| format!("{}\n{name}", text("parent")))
        }
        SNIPPET => {
            let command = text("command");
            (!command.is_empty()).then(|| format!("{}\n{command}", text("name")))
        }
        KEY => {
            let print = text("fingerprint");
            (!print.is_empty()).then_some(print)
        }
        FORWARD => {
            let kind = row.get("kind").and_then(Value::as_str).unwrap_or("local");
            let client = row.get("client").and_then(Value::as_bool).unwrap_or(false);
            let port = row.get("port").and_then(Value::as_u64).unwrap_or(0);
            Some(format!(
                "{}\n{kind}\n{port}\n{}\n{client}",
                text("host"),
                text("target")
            ))
        }
        _ => None,
    }
}

/// 把 `theirs` 的密码合并进 `mine`：每个键取时间戳大的；并掉的主机的改到留下的那台。返回变没变。
pub fn merge_secrets(
    mine: &mut BTreeMap<String, Secret>,
    theirs: &BTreeMap<String, Secret>,
    merged: &BTreeMap<String, Merged>,
) -> bool {
    let before = mine.clone();
    for (key, secret) in theirs.iter().filter(|(key, _)| key_ok(key)) {
        let newer = mine.get(key).is_none_or(|kept| secret.at > kept.at);
        if newer {
            mine.insert(key.clone(), secret.clone());
        }
    }
    let moved: Vec<(String, String)> = (mine.keys())
        .filter_map(|key| {
            let (kind, id) = key.split_once(':')?;
            let to = settle(merged, kind, id);
            (to != id).then(|| (key.clone(), self::key(kind, to)))
        })
        .collect();
    for (from, to) in moved {
        let Some(secret) = mine.remove(&from) else {
            continue;
        };
        let newer = mine.get(&to).is_none_or(|kept| secret.at > kept.at);
        if newer && secret.value.is_some() {
            mine.insert(to, secret);
        }
    }
    *mine != before
}

/// 更新本机在 `members` 里的那一项（名称、公钥、摘要）；有变化、别处当它不用了的，才改时刻。返回变没变。
pub fn touch_member(store: &mut Store, me: &str, now: Member, wall: u64) -> bool {
    let member = store.replica.members.entry(me.to_string()).or_default();
    let next = Member {
        at: member.at,
        switches: member.switches.clone(),
        gone: member.gone.clone(),
        ..now
    };
    if next == *member && member.at != 0 && !member.is_gone() {
        return false;
    }
    let gone = member.gone.as_ref().map_or(0, |gone| gone.at);
    *member = Member {
        at: wall.max(member.at.max(gone) + 1),
        ..next
    };
    true
}

#[cfg(test)]
#[path = "replica_tests.rs"]
mod tests;
