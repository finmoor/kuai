//! 插件的共用数据（`host.share.*`）：一个插件一组记录，一条是它自己起的编号加几格，几台主机共用一份，和插件一起
//! 同步（[`crate::replica`]）。同一条两台改了不同的格子，两样都留下；同一格取后改的。
//!
//! 明着存在 `share.json`，密码不放这里（那是 `host.keep.*`）。没装着这个插件的主机也留着，转给别的主机。

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use fr_core::ledger::{self, Fields, Item, OWN};
use fr_plugin::proto::{HostShare, HostShared};
use fr_plugin::rpc::{self, RpcError};
use serde_json::{Map, Value, json};

use crate::private::Stored;
use crate::replica::homes::{Held, Swap};
use crate::sync::LockExt as _;

const FILE: &str = "share.json";
/// 一条、一个插件的全部最多多少字节，最多几条：每次同步传整份。
const ONE: usize = 256 << 10;
const WHOLE: usize = 4 << 20;
const COUNT: usize = 1000;

type Record = Map<String, Value>;
type Records = BTreeMap<String, Record>;

#[derive(Default)]
pub struct Share {
    /// 插件 → 编号 → 记录
    kept: Mutex<Stored<BTreeMap<String, Records>>>,
    /// 插件改了：叫同步的记账
    changed: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

fn sized(value: &impl serde::Serialize) -> usize {
    serde_json::to_vec(value).map_or(usize::MAX, |text| text.len())
}

fn fields_of(record: &Record) -> Fields {
    (record.iter())
        .map(|(name, value)| (format!("{OWN}{name}"), value.clone()))
        .collect()
}

fn record_of(fields: &Fields) -> Record {
    (fields.iter())
        .filter_map(|(name, value)| Some((name.strip_prefix(OWN)?.to_string(), value.clone())))
        .collect()
}

/// 给的几格换上，写 null 的去掉，没给的不动。
fn patch(record: &mut Record, with: Record) {
    for (name, value) in with {
        match value {
            Value::Null => drop(record.remove(&name)),
            value => drop(record.insert(name, value)),
        }
    }
}

impl Share {
    pub fn load(&self, root: &Path) {
        *self.kept.locked() = Stored::open(root.join(FILE));
    }

    pub fn on_change(&self, tell: Box<dyn Fn() + Send + Sync>) {
        let _ = self.changed.set(tell);
    }

    fn changed(&self) {
        if let Some(tell) = self.changed.get() {
            tell();
        }
    }

    /// 答 `plugin` 问的。
    pub fn answer(&self, plugin: &str, method: &str, params: Value) -> Result<Value, RpcError> {
        let failed = |err: anyhow::Error| RpcError::other(format!("{err:#}"));
        if method == "host.share.list" {
            let mut kept = self.kept.locked();
            kept.ready().map_err(failed)?;
            let items = kept.get().get(plugin).cloned().unwrap_or_default();
            return rpc::result(HostShared { items });
        }
        let ask: HostShare = rpc::params(params)?;
        super::host::named(&ask.id)?;
        let mut kept = self.kept.locked();
        kept.ready().map_err(failed)?;
        let empty = Records::new();
        let all = kept.get().get(plugin).unwrap_or(&empty);
        let was = all.get(&ask.id);
        let now = match method {
            "host.share.set" => {
                let mut record = was.cloned().unwrap_or_default();
                patch(&mut record, ask.value);
                record
            }
            "host.share.delete" => Record::new(),
            _ => return Err(RpcError::no_method(method)),
        };
        // 一格都没有的就是没有这一条
        if was.cloned().unwrap_or_default() == now {
            return Ok(json!({}));
        }
        let more = sized(&now);
        if more > ONE {
            return Err(
                RpcError::new(RpcError::TOO_BIG, "内容过长，一条最多 256 KB")
                    .en("Too long, 256 KB at most for one record"),
            );
        }
        let others = sized(all) - was.map_or(0, sized);
        let full = (was.is_none() && all.len() >= COUNT) || others + more > WHOLE;
        if full && !now.is_empty() {
            return Err(
                RpcError::new(RpcError::TOO_BIG, "共用的数据已满：最多 1000 条、4 MB")
                    .en("Shared data is full: 1000 records, 4 MB at most"),
            );
        }
        let save = |all: &mut BTreeMap<String, Records>| put(all, plugin, &ask.id, now);
        kept.change(save).map_err(failed)?;
        drop(kept);
        self.changed();
        Ok(json!({}))
    }

    /// 插件 `plugin` 连数据一起删了。有没有东西可删。
    pub fn clear(&self, plugin: &str) -> anyhow::Result<bool> {
        let mut kept = self.kept.locked();
        kept.ready()?;
        if !kept.get().contains_key(plugin) {
            return Ok(false);
        }
        kept.change(|all| drop(all.remove(plugin)))?;
        drop(kept);
        self.changed();
        Ok(true)
    }

    /// 现在的，给同步记账用。
    pub fn read(&self) -> Result<Vec<Item>, String> {
        let mut kept = self.kept.locked();
        kept.ready().map_err(|err| format!("{err:#}"))?;
        let item = |plugin: &str, id: &str, record: &Record| Item {
            key: ledger::key(ledger::SHARE, &format!("{plugin}/{id}")),
            fields: fields_of(record),
            since: None,
        };
        Ok((kept.get().iter())
            .flat_map(|(plugin, all)| (all.iter()).map(move |(id, one)| item(plugin, id, one)))
            .collect())
    }

    /// 照账上的换一条。
    pub fn put(&self, swap: &Swap) -> Result<Option<Fields>, Held> {
        let step = swap.step;
        let (plugin, id) = (ledger::id_of(&step.key).split_once('/')).unwrap_or_default();
        let mut kept = self.kept.locked();
        kept.ready()?;
        let now = kept.get().get(plugin).and_then(|all| all.get(id));
        if now.map(fields_of) != step.from {
            return Err(Held::Moved);
        }
        let record = step.to.as_ref().map(record_of).unwrap_or_default();
        let back = (!record.is_empty()).then(|| fields_of(&record));
        kept.change(|all| put(all, plugin, id, record))?;
        Ok(back)
    }
}

/// 换一条；空的去掉。
fn put(all: &mut BTreeMap<String, Records>, plugin: &str, id: &str, record: Record) {
    let own = all.entry(plugin.to_string()).or_default();
    match record.is_empty() {
        true => drop(own.remove(id)),
        false => drop(own.insert(id.to_string(), record)),
    }
    if own.is_empty() {
        all.remove(plugin);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::ledger::Step;

    fn set(share: &Share, id: &str, value: Value) -> Result<Value, RpcError> {
        share.answer("a", "host.share.set", json!({ "id": id, "value": value }))
    }

    fn all(share: &Share, plugin: &str) -> Value {
        share.answer(plugin, "host.share.list", json!({})).unwrap()["items"].take()
    }

    #[test]
    fn 只换给的几格_各插件各一份_太大的不收() {
        let share = Share::default();
        let told = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = told.clone();
        share.on_change(Box::new(move || {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }));
        set(&share, "x", json!({ "name": "审查", "used": 1 })).unwrap();
        set(&share, "x", json!({ "used": 2, "name": null, "text": "b" })).unwrap();
        assert_eq!(all(&share, "a"), json!({ "x": { "used": 2, "text": "b" } }));
        assert_eq!(all(&share, "b"), json!({}));
        // 没变的不记
        set(&share, "x", json!({ "used": 2 })).unwrap();
        set(&share, "y", json!({})).unwrap();
        assert_eq!(told.load(std::sync::atomic::Ordering::SeqCst), 2);

        let long = "x".repeat(ONE);
        let big = set(&share, "y", json!({ "text": long })).unwrap_err();
        assert_eq!(big.code, RpcError::TOO_BIG);
        let named = set(&share, "a/b", json!({ "n": 1 })).unwrap_err();
        assert_eq!(named.code, RpcError::INVALID_PARAMS);
        for at in 1..COUNT {
            set(&share, &format!("n{at}"), json!({ "n": at })).unwrap();
        }
        assert!(set(&share, "more", json!({ "n": 1 })).is_err());
        set(&share, "x", json!({ "used": 3 })).unwrap();

        share
            .answer("a", "host.share.delete", json!({ "id": "x" }))
            .unwrap();
        share
            .answer("a", "host.share.delete", json!({ "id": "x" }))
            .unwrap();
        set(&share, "more", json!({ "n": 1 })).unwrap();
        assert!(share.clear("a").unwrap() && !share.clear("a").unwrap());
        assert_eq!(all(&share, "a"), json!({}));
    }

    #[test]
    fn 满了的_已有的还能改() {
        let share = Share::default();
        let text = |c: &str| json!({ "text": c.repeat(ONE - 100) });
        let count = WHOLE / ONE;
        for at in 0..count {
            set(&share, &format!("n{at}"), text("a")).unwrap();
        }
        assert!(set(&share, "more", text("a")).is_err());
        set(&share, "n0", text("b")).unwrap();
    }

    #[test]
    fn 照账上的换_刚改过的不盖掉() {
        let share = Share::default();
        set(&share, "x", json!({ "text": "a" })).unwrap();
        let item = share.read().unwrap().remove(0);
        assert_eq!(item.key, "shr:a/x");
        let swap = |from: Option<Fields>, to: Option<Fields>| {
            let step = Step {
                key: item.key.clone(),
                from,
                to,
                into: None,
            };
            share.put(&Swap {
                step: &step,
                secrets: &BTreeMap::new(),
                folded: &|_| None,
            })
        };
        let to = Fields::from([("val.text".to_string(), json!("b"))]);
        assert!(matches!(swap(None, Some(to.clone())), Err(Held::Moved)));
        let done = swap(Some(item.fields.clone()), Some(to.clone()));
        assert!(matches!(done, Ok(Some(now)) if now == to));
        assert_eq!(all(&share, "a"), json!({ "x": { "text": "b" } }));
        assert!(matches!(swap(Some(to), None), Ok(None)));
        assert_eq!(all(&share, "a"), json!({}));
    }
}
