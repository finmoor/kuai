//! 要同步的几类各存在哪：读现在在用的，照账上的换一条。
//!
//! 换之前在各家自己的锁里核对现在的和要换掉的一样，不盖掉用户刚改的；换好了回读出来是什么样，免得读写对不上
//! 时当成是这台改的。
//!
//! 密码在账上只记摘要（[`Secret::digest`]），存在各家自己那里。

use std::collections::{BTreeMap, BTreeSet};

use fr_core::form::Values;
use fr_core::ledger::{
    self, Aside, Class, Fields, HIDDEN, Item, Kind, Ledger, Secret, Step, VALUE,
};
use fr_core::look::Part;
use fr_core::preset::{self, Preset};
use fr_core::span::Span;
use fr_core::store::{self, Op, Store};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::conn::Shared;

/// 归这里的几类。
pub const CLASSES: [Class; 8] = [
    Class::Plugins,
    Class::Presets,
    Class::Notify,
    Class::Forges,
    Class::Mcp,
    Class::Skills,
    Class::Memory,
    Class::Look,
];

/// 一类现在在用的。
#[derive(Default)]
pub struct Home {
    pub items: Vec<Item>,
    /// 用到的密码，按 [`Secret::digest`]
    pub secrets: BTreeMap<String, Secret>,
    /// 记账时单独对待的
    pub aside: Aside,
    /// 和别的东西存在一个文件里、坏了会拿以前的一份顶上的
    pub mark: Option<Mark>,
}

impl Home {
    /// 用到的密码记下来。
    pub fn keep(&mut self, secrets: impl Iterator<Item = Secret>) {
        (self.secrets).extend(secrets.map(|secret| (secret.digest(), secret)));
    }
}

/// 填的值写进字段。
pub fn give(fields: &mut Fields, values: &Values) {
    let named = |(name, value): (&String, &Value)| (format!("{VALUE}{name}"), value.clone());
    fields.extend(values.iter().map(named));
}

/// 密码写进字段。
pub fn hide(fields: &mut Fields, hidden: &BTreeMap<String, Secret>) {
    let named = |(name, secret): (&String, &Secret)| {
        (format!("{HIDDEN}{name}"), Value::from(secret.digest()))
    };
    fields.extend(hidden.iter().map(named));
}

/// 密码没读全（凭据管理器打不开、插件没装着）：`used` 里有、`fields` 里没有的照它的，不当成删了。
pub fn unseen(fields: &mut Fields, used: Option<&Fields>) {
    for (name, digest) in used.into_iter().flat_map(ledger::hidden) {
        let name = format!("{HIDDEN}{name}");
        fields.entry(name).or_insert_with(|| digest.into());
    }
}

/// 存的时候填了 `set` 这几格密码（以前存的没记，照 `used`），现在只找得到 `hidden`：少了的是丢了，不是用户清掉的。
pub fn short(
    set: Option<&BTreeSet<String>>,
    hidden: &BTreeMap<String, Secret>,
    used: Option<&Fields>,
) -> bool {
    let gone = |cell: &str| !hidden.contains_key(cell);
    match (set, used) {
        (_, None) => false,
        (Some(set), _) => set.iter().any(|cell| gone(cell)),
        (None, Some(used)) => ledger::hidden(used).any(|(cell, _)| gone(cell)),
    }
}

/// 字段里的密码填了哪几格。
pub fn cells(fields: &Fields) -> BTreeSet<String> {
    (ledger::hidden(fields))
        .map(|(cell, _)| cell.to_string())
        .collect()
}

/// 字段里填的值，密码不在里面。
pub fn values(fields: &Fields) -> Values {
    (fields.iter())
        .filter_map(|(name, value)| Some((name.strip_prefix(VALUE)?.to_string(), value.clone())))
        .collect()
}

/// 字段里的密码，值从 `secrets`（摘要 → 值）里取。
pub fn secrets(fields: &Fields, secrets: &BTreeMap<String, Secret>) -> BTreeMap<String, Secret> {
    (ledger::hidden(fields))
        .filter_map(|(name, digest)| Some((name.to_string(), secrets.get(digest)?.clone())))
        .collect()
}

/// 文件改到第几次、里面这一类的摘要：换回了以前的一份时看得出来。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    pub version: u64,
    pub digest: String,
}

impl Mark {
    /// 比 `now` 新：`now` 是换回去的。
    pub fn is_after(&self, now: &Mark) -> bool {
        let changed = self.version == now.version && self.digest != now.digest;
        !self.digest.is_empty() && (self.version > now.version || changed)
    }
}

/// 要换的一条。
pub struct Swap<'a> {
    pub step: &'a Step,
    /// 换上的里用到的密码，按 [`Secret::digest`]，不会缺
    pub secrets: &'a BTreeMap<String, Secret>,
    /// 键 → 它并进了哪一条（编号）
    pub folded: &'a dyn Fn(&str) -> Option<String>,
}

/// 没换成。
pub enum Held {
    /// 在用的又变了，或者顺带改了别的：重新记账
    Moved,
    /// 换了一半，现在是这样，接着换
    Part(Option<Fields>),
    /// 还在做，做完再叫 [`super::Replicator::changed`]
    Busy,
    Failed(String),
}

impl From<anyhow::Error> for Held {
    fn from(err: anyhow::Error) -> Held {
        Held::Failed(format!("{err:#}"))
    }
}

/// `class` 类现在在用的。读不出来的报错，不能当成没有。`ledger` 是上次记的账：现在读不全的照它报。
pub fn read(shared: &Shared, class: Class, ledger: &Ledger) -> Result<Home, String> {
    let native = &shared.native;
    let machine = shared.workspaces.machine();
    // 丢了的有没有别处可补。不看哪几类开着：关着的时候丢的，再打开时也补得回来
    let others = || shared.workspaces.get().replica.others(machine);
    match class {
        Class::Presets => presets(shared),
        Class::Look => look(shared),
        Class::Notify => (native.notices()).read(native.plugins(), machine, ledger, others()),
        Class::Forges => native.plugins().read_forges(ledger, others()),
        Class::Plugins => {
            let mut home = native.plugins().read_plugins(ledger, machine)?;
            home.items.extend(native.plugins().share.read()?);
            Ok(home)
        }
        Class::Mcp => match crate::mcp::hub() {
            Some(hub) => hub.read_sync(ledger, others()),
            None => Ok(Home::default()),
        },
        Class::Skills => match crate::skills::lib() {
            Some(lib) => lib.read_sync(),
            None => Ok(Home::default()),
        },
        Class::Memory => {
            let mut home = match crate::memory::here() {
                Some(memory) => {
                    let mut home = memory.read_sync()?;
                    home.items.extend(memory.read_set());
                    home
                }
                None => Home::default(),
            };
            if let Some(projects) = crate::projects::here() {
                home.items.extend(projects.read_sync()?);
            }
            Ok(home)
        }
        Class::Hosts | Class::Ssh => Err(String::new()),
    }
}

/// 换一条，回换好以后读出来的样子。
pub fn apply(shared: &Shared, swap: &Swap) -> Result<Option<Fields>, Held> {
    match Kind::of(&swap.step.key).map(|kind| kind.id) {
        Some(ledger::SOURCE) => shared.native.plugins().put_source(swap),
        Some(ledger::PLUGIN) => {
            let done = shared.native.plugins().put_plugin(swap);
            if let Ok(now) | Err(Held::Part(now)) = &done {
                let name = ledger::id_of(&swap.step.key);
                swapped(shared, name, now.is_none());
            }
            done
        }
        Some(ledger::PLACE) => shared.native.plugins().put_place(swap),
        Some(ledger::SHARE) => shared.native.plugins().put_shared(swap),
        Some(ledger::PRESET) => put_preset(shared, swap),
        Some(ledger::DEFAULT) => put_default(shared, swap),
        Some(ledger::CHANNEL) => (shared.native.notices()).put(shared.native.plugins(), swap),
        Some(ledger::FORGE) => shared.native.plugins().put_forge(swap),
        Some(ledger::LOOK) => put_look(shared, swap),
        Some(ledger::MCP) => match crate::mcp::hub() {
            Some(hub) => hub.put_sync(swap),
            None => Err(Held::Failed(String::new())),
        },
        Some(ledger::MCP_SET) => match crate::mcp::hub() {
            Some(hub) => hub.put_agreed(swap),
            None => Err(Held::Failed(String::new())),
        },
        Some(ledger::SKILL) => match crate::skills::lib() {
            Some(lib) => lib.put_sync(swap),
            None => Err(Held::Failed(String::new())),
        },
        Some(ledger::PROJECT) => match crate::projects::here() {
            Some(projects) => projects.put_sync(swap),
            None => Err(Held::Failed(String::new())),
        },
        Some(ledger::MEMORY_SET) => match crate::memory::here() {
            Some(memory) => memory.put_set(swap),
            None => Err(Held::Failed(String::new())),
        },
        Some(ledger::MEMORY) => match crate::memory::here() {
            Some(memory) => memory.put_sync(swap),
            None => Err(Held::Failed(String::new())),
        },
        _ => Err(Held::Failed(String::new())),
    }
}

/// 要换的就是这几条：别的正在取的不用取了。
pub fn wanted(shared: &Shared, steps: &[Step]) {
    let plugins = (steps.iter())
        .filter(|step| step.to.is_some())
        .filter(|step| Kind::of(&step.key).is_some_and(|kind| kind.id == ledger::PLUGIN))
        .map(|step| ledger::id_of(&step.key));
    (shared.native.plugins().fetches).keep(&plugins.collect());
    if let Some(lib) = crate::skills::lib() {
        let trees = (steps.iter())
            .filter(|step| Kind::of(&step.key).is_some_and(|kind| kind.id == ledger::SKILL))
            .filter_map(|step| step.to.as_ref()?.get("tree")?.as_str());
        lib.lack_only(&trees.map(str::to_string).collect());
    }
}

/// 取一个等着取的插件；没有是 false。取好了要叫 [`super::Replicator::changed`]。
pub fn work(shared: &Shared) -> bool {
    shared.native.plugins().fetch_next()
}

/// `key` 没换上的马上再换。
pub fn retry(shared: &Shared, key: &str) {
    if Kind::of(key).is_some_and(|kind| kind.id == ledger::PLUGIN) {
        (shared.native.plugins().fetches).retry(ledger::id_of(key));
    }
}

/// 插件换过了、卸了（`gone`）：和从界面上改的一样收尾。
fn swapped(shared: &Shared, name: &str, gone: bool) {
    shared.native.plugins_changed();
    if gone {
        shared.sources.removed(shared, name, false);
    }
    shared.sources.changed(shared);
}

// ---------- 预设 ----------

const HERE_WINDOWS: bool = cfg!(windows);

fn fields_of(preset: &Preset) -> Fields {
    preset.fields(&fr_core::dir::home(), HERE_WINDOWS)
}

fn default_of(store: &Store) -> Option<Fields> {
    let mut fields = Fields::new();
    if !store.preset_default.is_empty() {
        fields.insert("preset".into(), store.preset_default.as_str().into());
    }
    if !store.preset_order.is_empty() {
        fields.insert("order".into(), store.preset_order.clone().into());
    }
    (!fields.is_empty()).then_some(fields)
}

/// 自己加的预设，内置的、插件带来的用在哪几台，先后和默认预设。
fn presets(shared: &Shared) -> Result<Home, String> {
    let store = store::load_strict(shared.workspaces.path()).map_err(|err| format!("{err:#}"))?;
    let item = |key: String, fields: Fields| Item {
        key,
        fields,
        since: None,
    };
    let mut items: Vec<Item> = (preset::kept(&store).iter())
        .map(|preset| item(ledger::key(ledger::PRESET, &preset.id), fields_of(preset)))
        .filter(|item| !item.fields.is_empty())
        .collect();
    let default = default_of(&store);
    items.extend(default.map(|fields| item(ledger::key(ledger::DEFAULT, "default"), fields)));
    Ok(marked(items, &store))
}

/// 存在状态文件里的一类。
fn marked(items: Vec<Item>, store: &Store) -> Home {
    let whole: Vec<_> = items.iter().map(|item| (&item.key, &item.fields)).collect();
    let whole = serde_json::to_vec(&whole).unwrap_or_default();
    let digest = fr_core::repo::digest([whole.as_slice()]);
    Home {
        items,
        mark: Some(Mark {
            version: store.version,
            digest,
        }),
        ..Home::default()
    }
}

/// 界面设置。都是默认的那部分不记：没在这台上用过电脑版的主机只转达。
fn look(shared: &Shared) -> Result<Home, String> {
    let store = store::load_strict(shared.workspaces.path()).map_err(|err| format!("{err:#}"))?;
    let items = (store.look.iter())
        .filter(|(part, _)| Part::find(part).is_some())
        .map(|(part, fields)| Item {
            key: ledger::key(ledger::LOOK, part),
            fields: fields.clone(),
            since: None,
        })
        .collect();
    Ok(marked(items, &store))
}

fn put_look(shared: &Shared, swap: &Swap) -> Result<Option<Fields>, Held> {
    let step = swap.step;
    let part = ledger::id_of(&step.key);
    change_store(shared, None, |store| {
        if store.look.get(part) != step.from.as_ref() {
            return Err(Held::Moved);
        }
        match (&step.to, Part::find(part)) {
            (Some(to), Some(part)) => {
                let fields = to.clone();
                store.apply(&[Op::SetLook { part, fields }], HERE_WINDOWS)?;
            }
            _ => drop(store.look.remove(part)),
        }
        Ok(store.look.get(part).cloned())
    })
}

/// 在状态文件的锁里改：`change` 回换上的样子，没换成的整次不存。`folded` 是并掉的预设和留下的那个。
fn change_store(
    shared: &Shared,
    folded: Option<(&str, &str)>,
    change: impl FnOnce(&mut Store) -> Result<Option<Fields>, Held>,
) -> Result<Option<Fields>, Held> {
    let before = shared.workspaces.get();
    let (after, done) = shared.workspaces.change(|store| {
        let before = store.clone();
        let done = change(store);
        if matches!(done, Err(Held::Failed(_))) {
            *store = before.clone();
        }
        Ok((*store != before, done))
    })?;
    shared.follow_presets(&before, &after, folded);
    done
}

fn put_preset(shared: &Shared, swap: &Swap) -> Result<Option<Fields>, Held> {
    let step = swap.step;
    let id = ledger::id_of(&step.key);
    // 和别的主机撞了编号、另起一条的：原来用着它的任务跟着改用新的
    let same = |from: &&str| {
        let list = preset::kept(&shared.workspaces.get());
        let was = list
            .iter()
            .find(|preset| preset.id == **from)
            .map(fields_of);
        step.from.is_none() && was.is_some() && was == step.to
    };
    let split = ledger::split_from(id).filter(same);
    let folded = match step.into.as_deref() {
        Some(into) => Some((id, into)),
        None => split.map(|from| (from, id)),
    };
    let me = shared.workspaces.machine();
    let now_of = |list: &[Preset]| {
        let fields = list.iter().find(|preset| preset.id == id).map(fields_of);
        fields.filter(|fields| !fields.is_empty())
    };
    change_store(shared, folded, |store| {
        let mut list = preset::kept(store);
        let at = list.iter().position(|preset| preset.id == id);
        if now_of(&list) != step.from {
            return Err(Held::Moved);
        }
        let mut default = store.preset_default.clone();
        match (&step.to, at) {
            // 内置的、插件带来的：只有用在哪几台。带来它的插件不在这台上的也记着
            (to, at) if !id.starts_with(preset::CUSTOM) => {
                let span = Span::take(&mut to.clone().unwrap_or_default());
                match at {
                    Some(at) => list[at].put_span(span, me),
                    None => {
                        let mut made = Preset::absent(id);
                        made.put_span(span, me);
                        list.push(made);
                    }
                }
            }
            (Some(to), at) => {
                let home = fr_core::dir::home();
                let now = at.map(|at| &list[at]);
                let made = Preset::of_fields(id, to, now, me, (&home, HERE_WINDOWS))
                    .map_err(Held::Failed)?;
                match at {
                    Some(at) => list[at] = made,
                    None => list.push(made),
                }
            }
            (None, Some(at)) => {
                let gone = list.remove(at);
                let into = step.into.as_deref();
                let kept = into.and_then(|into| list.iter().position(|one| one.id == into));
                // 并进了刚加上的那条：它顶替原来的位置
                if let Some(kept) = kept {
                    let kept = list.remove(kept);
                    list.insert(at.min(list.len()), kept);
                }
                if default == gone.id {
                    default = kept.and(into).unwrap_or_default().to_string();
                }
            }
            (None, None) => return Ok(None),
        }
        let op = Op::SetPresets {
            presets: Some(list),
            default,
        };
        store.apply(&[op], HERE_WINDOWS)?;
        Ok(now_of(&preset::kept(store)))
    })
}

fn put_default(shared: &Shared, swap: &Swap) -> Result<Option<Fields>, Held> {
    let step = swap.step;
    change_store(shared, None, |store| {
        if default_of(store) != step.from {
            return Err(Held::Moved);
        }
        let field = |name: &str| step.to.as_ref().and_then(|to| to.get(name));
        let to = field("preset").and_then(|to| to.as_str());
        let to = to.unwrap_or_default();
        let kept = (swap.folded)(&ledger::key(ledger::PRESET, to));
        let to = kept.as_deref().unwrap_or(to);
        // 这台上没有的照样记着，用的是列着的头一个（[`preset::default_in`]）
        store.preset_default = to.to_string();
        store.preset_order = (field("order").and_then(|order| order.as_array()))
            .map(|order| order.iter().filter_map(|id| Some(id.as_str()?.to_string())))
            .map(Iterator::collect)
            .unwrap_or_default();
        // 改指留下的那个，算这台改的：各台跟着改
        match kept {
            Some(_) => Err(Held::Moved),
            None => Ok(default_of(store)),
        }
    })
}
