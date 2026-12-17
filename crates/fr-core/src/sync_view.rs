//! SSH 主机页顶上的「已同步」和它的弹层要显示的：参与同步的各台、数量、最近的更改（电脑版、网页共用）。
//! 时刻怎么写（「刚刚」「昨天 21:10」）各端自己定。

use serde::Serialize;

use crate::i18n::tr;
use crate::protocol::SyncStatus;
use crate::replica::{FORWARD, GROUP, HOST, KEY, SNIPPET, Stamp};
use crate::store::Store;
use crate::tf;

/// 参与同步的一台。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SyncRow {
    /// 机器标识；名单里有、还没连上过的是空的（开关不能拨）
    pub machine: String,
    pub name: String,
    /// 窗口（网页）连着的那台
    pub me: bool,
    /// 和这台的一样
    pub synced: bool,
    /// 它最后一次更新状态的时刻（Unix 毫秒）；0 是从没同步过
    pub at: u64,
    pub off: bool,
}

/// 参与同步的各台：连着的那台在前，别的按名称。名单里有、还没同步过的也列上。
pub fn rows(store: &Store, status: &SyncStatus) -> Vec<SyncRow> {
    let name_of = |machine: &str, fallback: &str| {
        (store.servers.iter())
            .find(|server| server.machine.as_deref() == Some(machine))
            .map(|server| server.name.clone())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| fallback.to_string())
    };
    let mut rows: Vec<SyncRow> = (store.replica.members.iter())
        .map(|(machine, member)| SyncRow {
            machine: machine.clone(),
            name: name_of(machine, &member.name),
            me: *machine == status.me,
            synced: member.digest == status.digest,
            at: member.at,
            off: member.off,
        })
        .collect();
    for peer in &status.peers {
        let known = !peer.machine.is_empty() && rows.iter().any(|row| row.machine == peer.machine);
        if known {
            continue;
        }
        let name =
            (store.server(&peer.server).map(|server| server.name.clone())).unwrap_or_default();
        rows.push(SyncRow {
            machine: peer.machine.clone(),
            name,
            me: false,
            synced: false,
            at: 0,
            off: false,
        });
    }
    if !rows.iter().any(|row| row.me) {
        rows.push(SyncRow {
            machine: status.me.clone(),
            name: tr("本机").to_string(),
            me: true,
            synced: true,
            at: 0,
            off: false,
        });
    }
    rows.sort_by_key(|row| (!row.me, row.name.to_lowercase()));
    rows
}

/// 顶上按钮的字：「已同步」（有一台开着的和这台一样，或者没有别的开着的）或「未同步」。
/// 只有这台自己（没有别的参与）时不显示，是 None。
pub fn label(rows: &[SyncRow]) -> Option<&'static str> {
    if rows.len() < 2 {
        return None;
    }
    let others = rows.iter().filter(|row| !row.me && !row.off);
    Some(
        match others.clone().any(|row| row.synced) || others.count() == 0 {
            true => tr("已同步"),
            false => tr("未同步"),
        },
    )
}

/// 弹层顶上的数量：几台主机，有的话几条快捷命令、端口转发、几个密码、密钥。
pub fn counts(store: &Store, status: &SyncStatus) -> Vec<String> {
    let mut counts = vec![tf!("{n} 台主机", n = store.hosts.len())];
    if !store.snippets.is_empty() {
        counts.push(tf!("{n} 条快捷命令", n = store.snippets.len()));
    }
    if !store.forwards.is_empty() {
        counts.push(tf!("{n} 条端口转发", n = store.forwards.len()));
    }
    if status.secrets > 0 {
        counts.push(tf!("{n} 个密码", n = status.secrets));
    }
    if !store.keys.is_empty() {
        counts.push(tf!("{n} 个密钥", n = store.keys.len()));
    }
    counts
}

/// 一台下面那行小字；`when` 把毫秒时刻写成字。
pub fn sub(row: &SyncRow, when: impl Fn(u64) -> String) -> String {
    match (row.me, row.off, row.synced, row.at) {
        (true, ..) => tr("本机").to_string(),
        (_, true, ..) => tr("已关闭").to_string(),
        (_, _, true, at) => tf!("已同步 · {time}", time = when(at)),
        (_, _, false, 0) => tr("未连接").to_string(),
        (_, _, false, at) => tf!("未连接 · 上次同步 {time}", time = when(at)),
    }
}

/// 最近的一条更改。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Change {
    /// Unix 毫秒
    pub at: u64,
    pub text: String,
    /// 在哪台改的（机器标识）
    pub by: String,
}

/// 最近的更改（最多四条，新的在前）。相邻的同一台、同一种、一秒内的合成一条。
pub fn changes(store: &Store) -> Vec<Change> {
    let name = |kind: &str, id: &str| -> Option<String> {
        match kind {
            HOST => store.host(id).map(|host| host.name.clone()),
            GROUP => store.group(id).map(|group| group.name.clone()),
            SNIPPET => {
                (store.snippets.iter().find(|item| item.id == id)).map(|item| item.name.clone())
            }
            FORWARD => {
                (store.forwards.iter().find(|item| item.id == id)).map(|item| item.name.clone())
            }
            KEY => store.key(id).map(|key| key.name.clone()),
            _ => None,
        }
    };
    // （时刻、种类：0 添加 1 修改 2 删除 3 合并、名称）
    let mut all: Vec<(Stamp, u8, String)> = Vec::new();
    for (key, meta) in &store.replica.meta {
        let Some((kind, id)) = key.split_once(':') else {
            continue;
        };
        let Some(name) = name(kind, id) else {
            continue;
        };
        let latest = meta.latest().clone();
        let verb = if latest == *meta.born() { 0 } else { 1 };
        all.push((latest, verb, name));
    }
    for gone in store.replica.gone.values() {
        all.push((gone.at.clone(), 2, gone.name.clone()));
    }
    for merged in store.replica.merged.values() {
        all.push((merged.at.clone(), 3, merged.name.clone()));
    }
    all.sort_by(|a, b| b.0.cmp(&a.0));
    let mut out: Vec<(u64, String, String, u8, usize)> = Vec::new();
    for (stamp, verb, name) in all {
        if let Some(last) = out.last_mut()
            && last.2 == stamp.by
            && last.3 == verb
            && last.0.abs_diff(stamp.at) < 1000
        {
            last.4 += 1;
            continue;
        }
        if out.len() == 4 {
            break;
        }
        out.push((stamp.at, name, stamp.by, verb, 1));
    }
    (out.into_iter())
        .map(|(at, name, by, verb, n)| {
            let text = match (verb, n) {
                (0, 1) => tf!("添加 {name}", name),
                (1, 1) => tf!("修改 {name}", name),
                (2, 1) => tf!("删除 {name}", name),
                (3, 1) => tf!("合并 {name}", name),
                (0, n) => tf!("添加 {n} 项", n),
                (1, n) => tf!("修改 {n} 项", n),
                (2, n) => tf!("删除 {n} 项", n),
                (_, n) => tf!("合并重复 {n} 项", n),
            };
            Change { at, text, by }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::SyncPeer;
    use crate::replica::Member;

    fn member(name: &str, digest: &str, off: bool) -> Member {
        Member {
            name: name.into(),
            digest: digest.into(),
            at: 1,
            off,
            ..Default::default()
        }
    }

    #[test]
    fn rows_and_label() {
        let mut store = Store::default();
        let status = SyncStatus {
            me: "m1".into(),
            digest: "d".into(),
            ..Default::default()
        };
        // 只有这台自己：不显示
        assert_eq!(label(&rows(&store, &status)), None);
        let members = &mut store.replica.members;
        members.insert("m1".into(), member("本台", "d", false));
        members.insert("m2".into(), member("b", "x", false));
        members.insert("m3".into(), member("a", "d", true));
        let status = SyncStatus {
            peers: vec![SyncPeer {
                server: "s9".into(),
                ..Default::default()
            }],
            ..status
        };
        let got = rows(&store, &status);
        // 这台在前，别的按名称；名单里还没连上过的也列上（名字取不到是空的）
        let names: Vec<_> = got.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["本台", "", "a", "b"]);
        // 开着的别的（m2、还没连上的）都和这台不一样
        assert_eq!(label(&got), Some(tr("未同步")));
        store.replica.members.get_mut("m2").unwrap().digest = "d".into();
        assert_eq!(label(&rows(&store, &status)), Some(tr("已同步")));
        let sub = |machine: &str| {
            let row = got.iter().find(|row| row.machine == machine).unwrap();
            super::sub(row, |_| "T".into())
        };
        assert_eq!(sub("m1"), tr("本机"));
        assert_eq!(sub("m3"), tr("已关闭"));
        assert_eq!(sub(""), tr("未连接"));
        assert_eq!(sub("m2"), tf!("未连接 · 上次同步 {time}", time = "T"));
    }
}
