//! 远程页主机卡片上最下面那一行写的：经哪台、上次什么时候连的（同电脑版 `route::by`）。

use std::collections::BTreeMap;

use fr_core::store::{Host, Store};
use fr_core::{task_text, tf};
use fr_front::remote;
use serde::Serialize;

/// 一台主机的。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Note {
    /// 经哪台：连通过的那台电脑、跳板机；直接连的是空的
    pub by: String,
    /// 从头写全的，固定了的写明
    pub tip: String,
    /// 上次什么时候连的；没连过是空的
    pub ago: String,
}

/// 各台主机的，自动列出的也算；`machine` 是发起连接的这台的机器标识，`me` 是它的名称，`now` 是现在（Unix 秒）。
pub fn notes(store: &Store, machine: &str, me: &str, now: u64) -> BTreeMap<String, Note> {
    (store.every_host())
        .map(|host| {
            let (by, tip) = match host.connect {
                Some(_) => Default::default(),
                None => by(store, machine, me, host),
            };
            let ago = store.recent_of(&host.id);
            let ago = ago.map_or_else(String::new, |at| task_text::ago(at, now));
            (host.id.clone(), Note { by, tip, ago })
        })
        .collect()
}

fn by(store: &Store, machine: &str, me: &str, host: &Host) -> (String, String) {
    let (pin, via) = store.route_now(&host.id, Some(machine).filter(|id| !id.is_empty()));
    let via = via.map(|id| store.machine_name(&id).unwrap_or(id));
    let jumps = remote::jumps(store, machine, host);
    let mid: Vec<String> = (via.into_iter())
        .chain(jumps.into_iter().map(|jump| jump.name))
        .collect();
    if mid.is_empty() {
        return Default::default();
    }
    let path = [&[me.to_string()], mid.as_slice(), &[host.name.clone()]].concat();
    let path = path.join(" → ");
    let tip = match pin {
        Some(_) => tf!("经由 {path} · 已固定", path),
        None => tf!("经由 {path}", path),
    };
    (tf!("经 {m}", m = mid.join(" › ")), tip)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 经跳板机的写经哪台_直接连的只有上次什么时候() {
        let host = |id: &str, jump: Option<&str>| Host {
            id: id.into(),
            name: id.to_uppercase(),
            destination: format!("dev@{id}.example.com"),
            jump: jump.map(Into::into),
            ..Host::default()
        };
        let store = Store {
            hosts: vec![host("gate", None), host("db", Some("gate"))],
            recent: [("gate".to_string(), 1_000)].into(),
            ..Store::default()
        };
        let notes = notes(&store, "", "atlas", 1_000 + 120);
        assert_eq!(notes["db"].by, "经 GATE");
        assert_eq!(notes["db"].tip, "经由 atlas → GATE → DB");
        assert_eq!(notes["db"].ago, "");
        assert_eq!(
            (notes["gate"].by.as_str(), notes["gate"].tip.as_str()),
            ("", "")
        );
        assert_eq!(notes["gate"].ago, task_text::ago(1_000, 1_120));
    }
}
