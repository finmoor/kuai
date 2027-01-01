//! 通知渠道在几台主机之间保持一致（[`crate::replica`]）：一个去处是一条，编号各台一样。
//!
//! 启用没启用也是各台一样：开着的才写，头一次合并时一台开着就算开着。提供渠道的插件没装着的，看不到清单，
//! 分不出哪几样是密码：同步过的照账上的报，没同步过的先不给别处。密码丢了的，由别的主机补回来。

use fr_core::ledger::{self, Fields, Item, Ledger, Secret};

use super::super::safe::Chest;
use super::*;
use crate::replica::homes::{self, Held, Home, Swap};

type Hidden = BTreeMap<String, Secret>;

/// 新加的去处的编号：随机的，各台各加各的不会撞。
pub(super) fn new_id(list: &[Destination]) -> String {
    loop {
        let id = format!("to-{}", &fr_core::askpass::random_token()[..8]);
        if !list.iter().any(|one| one.id == id) {
            return id;
        }
    }
}

/// 以前的编号（`n1`、`n2`…，各台各从 1 起）换成的：照机器标识算，换到一半断了再来也是它。
fn renamed(machine: &str, old: &str) -> Option<String> {
    use sha2::{Digest as _, Sha256};
    old.strip_prefix('n')?.parse::<u64>().ok()?;
    let hash = Sha256::digest(format!("{machine}\n{old}"));
    let tail: String = (hash.iter().take(4))
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Some(format!("to-{tail}"))
}

/// 以前的编号都换掉。有一个换不了的报错：两台的 `n1` 不是一条，不能照它同步。
pub(super) fn renumber(state: &mut State, plugins: &Plugins, machine: &str) -> Result<(), String> {
    let old: Vec<(String, String, String)> = (state.file.get().destinations.iter())
        .filter_map(|one| {
            Some((
                one.id.clone(),
                renamed(machine, &one.id)?,
                one.plugin.clone(),
            ))
        })
        .collect();
    if old.is_empty() {
        return Ok(());
    }
    // 正在发的那份发完了照原来的编号销账
    if (old.iter()).any(|(id, ..)| state.busy.contains(&To::Channel(id.clone()))) {
        return Err("正在发送通知".to_string());
    }
    for (id, new, plugin) in &old {
        plugins.rename_hidden(plugin, &safe_id(id), &safe_id(new))?;
    }
    let new = |id: &mut String| {
        if let Some((_, new, _)) = old.iter().find(|(old, ..)| old == id) {
            *id = new.clone();
        }
    };
    (state.file)
        .change(|kept| {
            kept.destinations
                .iter_mut()
                .for_each(|one| new(&mut one.id));
            kept.unsent.iter_mut().for_each(|one| new(&mut one.to));
            for (id, new, _) in &old {
                if let Some(filled) = kept.filled.remove(id) {
                    kept.filled.insert(new.clone(), filled);
                }
            }
        })
        .map_err(|err| format!("{err:#}"))
}

fn fields_of(one: &Destination) -> Fields {
    let mut kinds = one.kinds.clone();
    kinds.sort();
    kinds.dedup();
    let mut fields = Fields::from([
        ("plugin".to_string(), one.plugin.as_str().into()),
        ("channel".to_string(), one.channel.as_str().into()),
        ("name".to_string(), one.name.as_str().into()),
        ("kinds".to_string(), kinds.into()),
        ("lang".to_string(), one.lang.as_str().into()),
    ]);
    if one.enabled {
        fields.insert(ledger::ON.into(), true.into());
    }
    homes::give(&mut fields, &one.values);
    fields
}

/// 照 `fields` 写成一个去处；`order` 是各类通知在表里的先后。
fn of_fields(id: &str, fields: &Fields, order: &[String]) -> Destination {
    let text = |name: &str| -> String {
        let text = fields.get(name).and_then(Value::as_str);
        text.unwrap_or_default().to_string()
    };
    let kinds = fields.get("kinds").and_then(Value::as_array);
    let mut kinds: Vec<String> = (kinds.into_iter().flatten())
        .filter_map(|kind| Some(kind.as_str()?.to_string()))
        .collect();
    let place = |kind: &String| order.iter().position(|one| one == kind);
    kinds.sort_by_key(|kind| place(kind).unwrap_or(usize::MAX));
    Destination {
        id: id.to_string(),
        plugin: text("plugin"),
        channel: text("channel"),
        name: text("name"),
        kinds,
        lang: text("lang"),
        enabled: fields.get(ledger::ON).and_then(Value::as_bool) == Some(true),
        values: homes::values(fields),
        ..Destination::default()
    }
}

/// 一个去处连同它的密码，和密码是不是丢了；`filled` 是存的时候填了哪几格，`used` 是上次记的账里在用的。说不准
/// 哪几样是密码的是 None。
fn whole_of(
    plugins: &Plugins,
    chest: &Chest,
    (one, filled): (&Destination, Option<&BTreeSet<String>>),
    used: Option<&Fields>,
) -> Option<(Fields, Hidden, bool)> {
    let declared = plugins.channel_fields(&one.plugin, &one.channel).is_some();
    if !declared && used.is_none() {
        return None;
    }
    let mut fields = fields_of(one);
    let hidden = plugins.hidden(chest, &one.plugin, &safe_id(&one.id));
    let sure = declared && chest.whole;
    let hidden = hidden.unwrap_or_default();
    homes::hide(&mut fields, &hidden);
    if !sure {
        homes::unseen(&mut fields, used);
    }
    let lost = sure && homes::short(filled, &hidden, used);
    Some((fields, hidden, lost))
}

impl Notices {
    /// 现在配着的。`others`：丢了的有别的主机可补。
    pub fn read(
        &self,
        plugins: &Plugins,
        machine: &str,
        ledger: &Ledger,
        others: bool,
    ) -> Result<Home, String> {
        let mut state = self.state();
        (state.file.ready()).map_err(|err| format!("{err:#}"))?;
        renumber(&mut state, plugins, machine)?;
        move_secrets(&mut state, plugins);
        let kept = state.file.get();
        let (list, filled) = (kept.destinations.clone(), kept.filled.clone());
        let mut home = Home::default();
        if list.is_empty() {
            return Ok(home);
        }
        let chest = plugins.chest();
        for one in &list {
            let key = ledger::key(ledger::CHANNEL, &one.id);
            let one = (one, filled.get(&one.id));
            match whole_of(plugins, &chest, one, ledger.used(&key)) {
                Some((fields, hidden, lost)) => {
                    home.keep(hidden.into_values());
                    if lost && others {
                        home.aside.lost.insert(key.clone());
                    }
                    home.items.push(Item {
                        key,
                        fields,
                        since: None,
                    });
                }
                None => drop(home.aside.blind.insert(key)),
            }
        }
        Ok(home)
    }

    /// 照账上的换一个。
    pub fn put(&self, plugins: &Plugins, swap: &Swap) -> Result<Option<Fields>, Held> {
        let step = swap.step;
        let id = ledger::id_of(&step.key);
        let order: Vec<String> = (plugins.notice_kinds().into_iter())
            .map(|kind| kind.id)
            .collect();
        let mut state = self.state();
        state.file.ready()?;
        let list = state.file.get().destinations.clone();
        let chest = plugins.chest();
        let now = list.iter().find(|one| one.id == id);
        let from = (now.and_then(|one| whole_of(plugins, &chest, (one, None), step.from.as_ref())))
            .map(|(fields, ..)| fields);
        if now.is_some() != from.is_some() || from != step.from {
            return Err(Held::Moved);
        }
        let Some(to) = &step.to else {
            let done = take_out(&mut state, id, step.into.as_deref());
            drop(state);
            if done? && let Some(gone) = now {
                plugins.forget(&gone.plugin, &safe_id(id));
                self.note(id, None);
                self.0.wake.notify_all();
            }
            return Ok(None);
        };
        let wanted = of_fields(id, to, &order);
        plugins.rehide(
            &wanted.plugin,
            &safe_id(id),
            (step.from.as_ref().filter(|_| same_plugin(now, &wanted)), to),
            swap.secrets,
            || {
                (state.file).change(|kept| {
                    kept.filled.insert(id.to_string(), homes::cells(to));
                    match kept.destinations.iter_mut().find(|one| one.id == id) {
                        Some(one) => *one = wanted.clone(),
                        None => kept.destinations.push(wanted.clone()),
                    }
                })
            },
        )?;
        if let Some(now) = now.filter(|now| now.plugin != wanted.plugin) {
            plugins.forget(&now.plugin, &safe_id(id));
        }
        drop(state);
        self.note(id, None);
        self.0.wake.notify_all();
        let back = whole_of(plugins, &plugins.chest(), (&wanted, None), Some(to));
        Ok(back.map(|(fields, ..)| fields))
    }
}

fn same_plugin(now: Option<&Destination>, wanted: &Destination) -> bool {
    now.is_some_and(|now| now.plugin == wanted.plugin)
}

/// 去掉一个。并进了 `into` 的，还没发出去的改由它发。返回有没有去掉。
fn take_out(state: &mut State, id: &str, into: Option<&str>) -> Result<bool, Held> {
    let list = &state.file.get().destinations;
    if !list.iter().any(|one| one.id == id) {
        return Ok(false);
    }
    let into = into.filter(|into| list.iter().any(|one| one.id == *into));
    // 正在发的那份发完了照原来的编号销账
    if into.is_some() && state.busy.contains(&To::Channel(id.to_string())) {
        return Err(Held::Busy);
    }
    state.file.change(|kept| {
        kept.destinations.retain(|one| one.id != id);
        kept.filled.remove(id);
        let Some(into) = into else {
            kept.unsent.retain(|one| one.to != id);
            return;
        };
        // 留下的也排着同一件的，不发两遍
        let queued: HashSet<u64> = (kept.unsent.iter())
            .filter(|one| one.to == into)
            .map(|one| one.job.notice.seq)
            .collect();
        (kept.unsent).retain(|one| one.to != id || !queued.contains(&one.job.notice.seq));
        (kept.unsent.iter_mut().filter(|one| one.to == id))
            .for_each(|one| one.to = into.to_string());
    })?;
    Ok(true)
}
