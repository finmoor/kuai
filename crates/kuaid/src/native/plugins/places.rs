//! 各台各填各的设置（清单里 `local = true` 的：路径、会运行的命令）。在哪台上都看得到、改得了各台的，离线的那台
//! 上线后补上：账上一台一条（[`ledger::PLACE`]）。
//!
//! 这台自己的和别的设置存在一起，别的主机的另存在 `plugin-places.json`。表单上一台一格，编号是 `格子@机器标识`，
//! 这台的没有 `@`。密码类的不在内：只存在填它的那台上，在那台上填。
//!
//! 别的主机先装了新版、替这台填了新版才有的格子：也存在 `plugin-places.json`（记在这台名下），这台装上新版再换进
//! 自己的设置。直接存进去的话，旧版不认得它是各台各填的，会当成各台共用的发出去。

use fr_core::form::{Field, Kind, Values};
use fr_core::ledger::{self, Fields, Item, Ledger};

use super::*;
use crate::replica::homes::{self, Held, Home, Swap};

const FILE: &str = "plugin-places.json";

/// 名单里各台的机器标识、名称，这台在前。
pub type Roster = Box<dyn Fn() -> Vec<(String, String)> + Send + Sync>;

#[derive(Default)]
pub struct Places {
    /// 插件 → 机器标识 → 填的
    kept: Mutex<Stored<BTreeMap<String, BTreeMap<String, Values>>>>,
    roster: OnceLock<Roster>,
}

impl Places {
    pub fn load(&self, root: &Path) {
        *self.kept.locked() = Stored::open(root.join(FILE));
    }

    pub fn set_roster(&self, roster: Roster) {
        let _ = self.roster.set(roster);
    }

    fn of(&self, plugin: &str) -> BTreeMap<String, Values> {
        let mut kept = self.kept.locked();
        kept.get().get(plugin).cloned().unwrap_or_default()
    }

    /// 插件 `plugin` 连数据一起删了。有没有东西可删。
    pub fn clear(&self, plugin: &str) -> bool {
        let mut kept = self.kept.locked();
        let had = kept.get().contains_key(plugin);
        kept.apply(|all| drop(all.remove(plugin)));
        had
    }
}

/// 各台各填的那几格。
pub(super) fn is_own(field: &Field) -> bool {
    field.local && field.kind != Kind::Secret
}

fn own_of(known: &Known, values: &Values) -> Values {
    let own = known.manifest.settings.iter().filter(|field| is_own(field));
    own.filter_map(|field| Some((field.id.clone(), values.get(&field.id)?.clone())))
        .collect()
}

fn fields_of(values: &Values) -> Option<Fields> {
    let mut fields = Fields::new();
    homes::give(&mut fields, values);
    (!fields.is_empty()).then_some(fields)
}

/// 换一台的；空的去掉。
fn put(all: &mut BTreeMap<String, BTreeMap<String, Values>>, name: &str, at: &str, to: Values) {
    let hosts = all.entry(name.to_string()).or_default();
    match to.is_empty() {
        true => drop(hosts.remove(at)),
        false => drop(hosts.insert(at.to_string(), to)),
    }
    if hosts.is_empty() {
        all.remove(name);
    }
}

impl Plugins {
    /// 这台填的。
    fn own_values(&self, known: &Known) -> Values {
        let kept = self
            .settings
            .locked()
            .get()
            .get(&known.manifest.name)
            .cloned();
        own_of(known, &kept.unwrap_or_default())
    }

    /// 这台填的，和先存着的。
    fn mine(&self, known: &Known) -> Values {
        let waiting = self.places.of(&known.manifest.name).remove(self.store.me());
        let mut all = waiting.unwrap_or_default();
        all.extend(self.own_values(known));
        all
    }

    /// 先存着的里，装上新版以后认得的：换进这台的设置。
    fn take_waiting(&self) {
        let me = self.store.me();
        let due: Vec<(String, Values, Values)> = (self.known().iter())
            .filter_map(|known| {
                let name = &known.manifest.name;
                let mut rest = self.places.of(name).remove(me)?;
                let own = own_of(known, &rest);
                rest.retain(|cell, _| !own.contains_key(cell));
                (!own.is_empty()).then(|| (name.clone(), own, rest))
            })
            .collect();
        for (name, own, rest) in due {
            (self.settings.locked()).apply(|all| {
                let now = all.entry(name.clone()).or_default();
                for (cell, value) in own {
                    now.entry(cell).or_insert(value);
                }
            });
            (self.places.kept.locked()).apply(|all| put(all, &name, me, rest));
            self.halt(&name);
            self.retry(&name);
        }
    }

    /// 给各端看的设置里，各台各填的几格一台一格。用不上它的主机不列；只有这台的照原样。
    pub(super) fn per_host(&self, known: &Known, shown: &mut api::Plugin) {
        if !shown.settings.iter().any(is_own) {
            return;
        }
        let name = &known.manifest.name;
        let (me, span) = (self.store.me(), self.store.span(name));
        let mut hosts = self.places.roster.get().map_or_else(Vec::new, |ask| ask());
        hosts.retain(|(machine, _)| machine == me || span.on(machine));
        if hosts.len() < 2 {
            return;
        }
        let places = self.places.of(name);
        let last = hosts.len() - 1;
        let mut fields = Vec::new();
        for field in std::mem::take(&mut shown.settings) {
            if !is_own(&field) {
                fields.push(field);
                continue;
            }
            for (at, (machine, host)) in hosts.iter().enumerate() {
                let mut one = field.clone();
                one.host = host.clone();
                if machine != me {
                    // 可选的由那台上的插件给，这台问不到；没填的那台只是用不了，不拦着存
                    (one.source, one.required) = (false, false);
                    one.id = format!("{}@{machine}", field.id);
                    if let Some(value) = places.get(machine).and_then(|kept| kept.get(&field.id)) {
                        shown.values.insert(one.id.clone(), value.clone());
                    }
                }
                // 说明写在最后一格下面，不每台重复
                if at < last {
                    (one.hint, one.hint_en) = (String::new(), String::new());
                }
                fields.push(one);
            }
        }
        shown.settings = fields;
    }

    /// 填的里面归别的主机的：机器标识 → 格子 → 值，空的是清掉。
    pub(super) fn of_others(
        fields: &[Field],
        filled: &Values,
    ) -> Result<BTreeMap<String, Values>, String> {
        let mut others: BTreeMap<String, Values> = BTreeMap::new();
        for (id, value) in filled {
            let Some((cell, machine)) = id.split_once('@') else {
                continue;
            };
            let Some(field) = fields.iter().find(|one| one.id == cell && is_own(one)) else {
                continue;
            };
            let field = Field {
                required: false,
                ..field.clone()
            };
            let one = Values::from([(cell.to_string(), value.clone())]);
            form::check(&[field], &one)?;
            others.entry(machine.to_string()).or_default().extend(one);
        }
        Ok(others)
    }

    /// 存下别的主机的几格。
    pub(super) fn put_others(
        &self,
        name: &str,
        others: BTreeMap<String, Values>,
    ) -> anyhow::Result<()> {
        if others.is_empty() {
            return Ok(());
        }
        (self.places.kept.locked()).change(|all| {
            for (machine, given) in others {
                let kept = all.get(name).and_then(|hosts| hosts.get(&machine));
                let mut now = kept.cloned().unwrap_or_default();
                now.extend(given);
                now.retain(|_, value| !form::blank(Some(value)));
                put(all, name, &machine, now);
            }
        })
    }

    /// 移除了几台（机器标识 → 接替它的那台）：填的跟着换。
    pub(super) fn hand_places_on(&self, removed: &BTreeMap<String, String>) {
        (self.places.kept.locked()).apply(|all| {
            for name in all.keys().cloned().collect::<Vec<_>>() {
                for (machine, heir) in removed {
                    let was = all.get_mut(&name).and_then(|hosts| hosts.remove(machine));
                    let Some(was) = was.filter(|_| !heir.is_empty()) else {
                        continue;
                    };
                    let hosts = all.entry(name.clone()).or_default();
                    let now = hosts.entry(heir.clone()).or_default();
                    for (cell, value) in was {
                        now.entry(cell).or_insert(value);
                    }
                }
            }
            all.retain(|_, hosts| !hosts.is_empty());
        });
        // 接替的是这台：认得的换进自己的设置
        self.take_waiting();
    }

    /// 各台填的，给同步记账用。
    pub(super) fn read_places(&self, ledger: &Ledger, home: &mut Home) -> Result<(), String> {
        self.take_waiting();
        let me = self.store.me();
        let item = |name: &str, machine: &str, values: &Values| {
            Some(Item {
                key: ledger::key(ledger::PLACE, &format!("{name}/{machine}")),
                fields: fields_of(values)?,
                since: None,
            })
        };
        let known = self.known();
        (home.items).extend(
            known
                .iter()
                .filter_map(|known| item(&known.manifest.name, me, &self.mine(known))),
        );
        let mut kept = self.places.kept.locked();
        kept.ready().map_err(|err| format!("{err:#}"))?;
        for (name, hosts) in kept.get() {
            let others = hosts.iter().filter(|(machine, _)| *machine != me);
            (home.items).extend(others.filter_map(|(machine, values)| item(name, machine, values)));
        }
        // 没装着的不知道哪几格归这台，等装上了再对
        for key in ledger.rows.keys() {
            let place = ledger::Kind::of(key).is_some_and(|kind| kind.id == ledger::PLACE);
            let (name, machine) = ledger::id_of(key).split_once('/').unwrap_or_default();
            if place && machine == me && !known.iter().any(|one| one.manifest.name == name) {
                home.aside.blind.insert(key.clone());
            }
        }
        Ok(())
    }

    /// 照账上的换一台的。
    pub fn put_place(&self, swap: &Swap) -> Result<Option<Fields>, Held> {
        let step = swap.step;
        let (name, machine) = (ledger::id_of(&step.key).split_once('/')).unwrap_or_default();
        let to = step.to.as_ref().map(homes::values).unwrap_or_default();
        if machine != self.store.me() {
            let mut kept = self.places.kept.locked();
            kept.ready()?;
            let now = kept.get().get(name).and_then(|hosts| hosts.get(machine));
            if now.and_then(fields_of) != step.from {
                return Err(Held::Moved);
            }
            kept.change(|all| put(all, name, machine, to))?;
            return Ok(step.to.clone());
        }
        let _changing = self.changing.locked();
        let known = self.find(name).ok_or(Held::Moved)?;
        if fields_of(&self.mine(&known)) != step.from {
            return Err(Held::Moved);
        }
        let fields = &known.manifest.settings;
        let own = |cell: &str| fields.iter().any(|one| is_own(one) && one.id == cell);
        let (to, rest): (Values, Values) = to.into_iter().partition(|(cell, _)| own(cell));
        (self.settings.locked()).change(|all| {
            let now = all.entry(name.to_string()).or_default();
            now.retain(|cell, _| !own(cell));
            now.extend(to);
        })?;
        (self.places.kept.locked()).change(|all| put(all, name, machine, rest))?;
        self.halt(name);
        self.retry(name);
        self.announce();
        Ok(fields_of(&self.mine(&known)))
    }
}
