//! 托管平台在几台主机之间保持一致（[`crate::replica`]）：一个主机名是一条。做它的插件没装着的，不知道令牌
//! 归谁：同步过的照账上的报，没同步过的先不给别处。

use fr_core::ledger::{self, Fields, Item, Ledger, Secret};

use super::super::safe::Chest;
use super::*;
use crate::replica::homes::{self, Held, Home, Swap};

type Hidden = BTreeMap<String, Secret>;

/// 一个主机名连同它的令牌；`used` 是上次记的账里在用的。
fn whole_of(
    plugins: &Plugins,
    chest: &Chest,
    (host, one): (&str, &Config),
    used: Option<&Fields>,
) -> Option<(Fields, Hidden)> {
    let mut fields = Fields::from([("forge".to_string(), one.forge.as_str().into())]);
    homes::give(&mut fields, &one.values);
    let plugin = plugin_of(&one.forge);
    if plugin.is_empty() {
        return Some((fields, Hidden::new()));
    }
    let hidden = plugins.hidden(chest, plugin, &safe_id(host));
    if hidden.is_none() && used.is_none() {
        return None;
    }
    let sure = hidden.is_some() && chest.whole;
    let hidden = hidden.unwrap_or_default();
    homes::hide(&mut fields, &hidden);
    if !sure {
        homes::unseen(&mut fields, used);
    }
    Some((fields, hidden))
}

impl Plugins {
    /// 现在指定着的。
    pub fn read_forges(&self, ledger: &Ledger) -> Result<Home, String> {
        let _editing = self.forges.editing.locked();
        let all = {
            let mut configs = self.forges.configs.locked();
            configs.ready().map_err(|err| format!("{err:#}"))?;
            configs.get().clone()
        };
        let mut home = Home::default();
        if all.is_empty() {
            return Ok(home);
        }
        let chest = self.chest();
        for (host, one) in &all {
            let key = ledger::key(ledger::FORGE, host);
            match whole_of(self, &chest, (host, one), ledger.used(&key)) {
                Some((fields, hidden)) => {
                    home.keep(hidden.into_values());
                    home.items.push(Item {
                        key,
                        fields,
                        since: None,
                    });
                }
                None => drop(home.apart.insert(key)),
            }
        }
        Ok(home)
    }

    /// 照账上的换一个。
    pub fn put_forge(&self, swap: &Swap) -> Result<Option<Fields>, Held> {
        let step = swap.step;
        let host = ledger::id_of(&step.key);
        let editing = self.forges.editing.locked();
        self.forges.configs.locked().ready()?;
        let now = self.forges.config(host);
        let from = (now.as_ref())
            .and_then(|one| whole_of(self, &self.chest(), (host, one), step.from.as_ref()))
            .map(|(fields, _)| fields);
        if now.is_some() != from.is_some() || from != step.from {
            return Err(Held::Moved);
        }
        let old = now.as_ref().map_or("", |one| plugin_of(&one.forge));
        let mut plugin = "";
        match &step.to {
            Some(to) => {
                let forge = to.get("forge").and_then(Value::as_str);
                let wanted = Config {
                    forge: forge.unwrap_or_default().to_string(),
                    values: homes::values(to),
                };
                plugin = plugin_of(forge.unwrap_or_default());
                let save = || {
                    (self.forges.configs.locked())
                        .change(|all| drop(all.insert(host.to_string(), wanted)))
                };
                match plugin {
                    "" => save()?,
                    _ => self.rehide(
                        plugin,
                        &safe_id(host),
                        (step.from.as_ref().filter(|_| old == plugin), to),
                        swap.secrets,
                        save,
                    )?,
                }
            }
            None => (self.forges.configs.locked()).change(|all| drop(all.remove(host)))?,
        }
        let back = (self.forges.config(host))
            .and_then(|one| whole_of(self, &self.chest(), (host, &one), step.to.as_ref()));
        if !old.is_empty() && old != plugin {
            self.forget(old, &safe_id(host));
        }
        drop(editing);
        self.forges.forget(host);
        self.announce();
        Ok(back.map(|(fields, _)| fields))
    }
}
