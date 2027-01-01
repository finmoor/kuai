//! 名单里各台同步得怎么样、还没换上的几条，写给人看（三端共用）。时刻怎么写（「刚刚」「昨天 21:10」）各端自己定。

use serde::Serialize;

use crate::i18n::tr;
use crate::lack::{self, Lack};
use crate::ledger::{CHANNEL, Class, DEFAULT, Kind, LOOK, PLUGIN, SOURCE};
use crate::look::Part;
use crate::span::Span;
use crate::store::Store;
use crate::sync::{Item, Status};
use crate::tf;

/// 名单里的一台。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SyncRow {
    /// 名单里的编号；名单里还没有它自己那条的，本机的是空的
    pub server: String,
    /// 机器标识；还没连上过的是空的
    pub machine: String,
    pub name: String,
    /// 窗口（网页）连着的那台
    pub me: bool,
    /// 各类都和这台的一样
    pub synced: bool,
    /// 它最后一次更新状态的时刻（Unix 毫秒）；0 是从没同步过
    pub at: u64,
    /// 它的 Kuai 版本不一样，同步不了
    pub old: bool,
    /// 上次没同步成的原因
    pub why: String,
    /// 可连接其他主机
    pub can: bool,
}

/// 名单里的各台：连着的那台在前，别的按名称。不经 SSH 的（容器这类）不同步，不列。
pub fn rows(store: &Store, status: &Status) -> Vec<SyncRow> {
    let listed = store.servers.iter().filter(|one| one.reach.is_none());
    let mut rows: Vec<SyncRow> = listed
        .map(|server| {
            let machine = server.machine.clone().unwrap_or_default();
            let member = store.replica.members.get(&machine);
            let peer = status.peers.iter().find(|peer| peer.server == server.id);
            let me = machine == status.me;
            SyncRow {
                server: server.id.clone(),
                name: server_name(store, &server.id).unwrap_or_default(),
                me,
                synced: me || member.is_some_and(|member| member.digests == status.digests),
                at: member.map_or(0, |member| member.at),
                old: peer.is_some_and(|peer| peer.old),
                why: peer.and_then(|peer| peer.error.clone()).unwrap_or_default(),
                can: !machine.is_empty() && status.able(&machine),
                machine,
            }
        })
        .collect();
    if !rows.iter().any(|row| row.me) {
        rows.push(SyncRow {
            machine: status.me.clone(),
            name: host_name(store, &status.me, &status.me),
            me: true,
            synced: true,
            can: status.able(&status.me),
            ..SyncRow::default()
        });
    }
    rows.sort_by_key(|row| (!row.me, row.name.to_lowercase()));
    rows
}

/// 一台后面的小字；`when` 把毫秒时刻写成字。
pub fn sub(row: &SyncRow, when: impl Fn(u64) -> String) -> String {
    match (row.synced, row.at) {
        _ if row.me => tr("本机").to_string(),
        _ if row.old => tr("需要更新 Kuai").to_string(),
        (true, at) => tf!("已同步 · {time}", time = when(at)),
        (false, 0) => tr("未连接").to_string(),
        (false, at) => tf!("未连接 · 上次同步 {time}", time = when(at)),
    }
}

/// 名单里给 `machine` 起的名字：连过的记着是哪台。
fn listed<'a>(store: &'a Store, machine: &str) -> Option<&'a str> {
    let mut known = store.servers.iter().filter(|_| !machine.is_empty());
    let name = (known
        .find(|one| one.machine.as_deref() == Some(machine))?
        .name)
        .trim();
    (!name.is_empty()).then_some(name)
}

/// 机器标识 `machine` 是哪台：名单里起的名字，没有的用它自己报的。`me` 是连着的那台。
pub fn host_name(store: &Store, me: &str, machine: &str) -> String {
    let own = (store.replica.members.get(machine)).map(|member| member.name.trim());
    let listed = listed(store, machine);
    match listed.into_iter().chain(own).find(|name| !name.is_empty()) {
        Some(name) => name.to_string(),
        None if machine == me => tr("本机").to_string(),
        None => machine.to_string(),
    }
}

/// 名单里 `id` 那台的名称：没起名字的用它自己报的，再没有写地址。
pub fn server_name(store: &Store, id: &str) -> Option<String> {
    let server = store.servers.iter().find(|server| server.id == id)?;
    let said = (server.machine.as_ref()).and_then(|machine| store.replica.members.get(machine));
    let names = [
        Some(server.name.as_str()),
        said.map(|one| one.name.as_str()),
    ];
    let name = (names.into_iter().flatten()).find(|name| !name.trim().is_empty());
    Some(name.map_or_else(|| server.shown_target(), str::to_string))
}

/// 预设、插件能选用在哪几台：一台一个标签。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Tag {
    pub machine: String,
    pub name: String,
    pub on: bool,
    /// 在那台上用不了：缺什么
    pub lack: Option<Lack>,
}

/// 名单里能选的各台（连过、不经别的程序到的），连着的那台在前，别的按名称；`on` 是单独点上了的：用在所有主机上的都不算。
/// `key` 是这一条在账上的键，照它看各台缺什么；空的不看。
pub fn tags(store: &Store, me: &str, key: &str, span: &Span) -> Vec<Tag> {
    let listed = store.servers.iter().filter(|one| one.reach.is_none());
    let mut machines: Vec<&str> = (listed.filter_map(|one| one.machine.as_deref()))
        .filter(|machine| !machine.is_empty() && *machine != me)
        .collect();
    machines.sort_unstable();
    machines.dedup();
    let picked = span.hosts();
    let mut tags: Vec<Tag> = ([me].into_iter().chain(machines))
        .map(|machine| Tag {
            name: host_name(store, me, machine),
            on: (picked.as_ref()).is_some_and(|hosts| hosts.contains(machine)),
            lack: lack::on(store, machine, key).cloned(),
            machine: machine.to_string(),
        })
        .collect();
    tags.sort_by_key(|tag| (tag.machine != me, tag.name.to_lowercase()));
    tags
}

/// 一行右边写的：用在哪几台。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum Used {
    /// 都有
    All,
    /// 一台都没选
    None,
    /// 选的是所有主机，哪台都用不了
    Nowhere,
    /// 只在这几台：选的是所有主机的，写真能用的；点名的照选的写，用不了的带着缺什么
    Some(Vec<Tag>),
}

pub fn used(tags: &[Tag], span: &Span) -> Used {
    let picked = span.hosts();
    let works: Vec<Tag> = match &picked {
        None => tags
            .iter()
            .filter(|tag| tag.lack.is_none())
            .cloned()
            .collect(),
        Some(_) => tags.iter().filter(|tag| tag.on).cloned().collect(),
    };
    match (picked.is_none(), works.len()) {
        (true, 0) if !tags.is_empty() => Used::Nowhere,
        (true, n) if n == tags.len() => Used::All,
        (false, 0) => Used::None,
        _ => Used::Some(works),
    }
}

/// 缺东西的各台，缺一样的写一行：「study、nas：未登录 ~/.claude-work」。没选的不写。
pub fn lacking(tags: &[Tag], span: &Span) -> Vec<String> {
    let used = |tag: &&Tag| tag.on || span.hosts().is_none();
    let mut lines: Vec<(Vec<&str>, String)> = Vec::new();
    for tag in tags.iter().filter(used) {
        let Some(why) = tag.lack.as_ref().map(Lack::full) else {
            continue;
        };
        match lines.iter_mut().find(|(_, other)| *other == why) {
            Some((names, _)) => names.push(&tag.name),
            None => lines.push((vec![&tag.name], why)),
        }
    }
    (lines.into_iter())
        .map(|(names, why)| tf!("{host}：{why}", host = names.join(tr("、")), why))
        .collect()
}

/// 用在哪几台上，写成字。
pub fn used_on(tags: &[Tag], span: &Span) -> String {
    match used(tags, span) {
        Used::All => tr("所有主机").to_string(),
        Used::None => tr("未启用").to_string(),
        Used::Nowhere => tr("均不可用").to_string(),
        Used::Some(tags) => {
            let names: Vec<&str> = tags.iter().map(|tag| tag.name.as_str()).collect();
            names.join(tr("、"))
        }
    }
}

/// 设置里选的 shell 哪几台没装、照自动的来；都有的是空的。各台报在「终端」那一部分下。
pub fn shell_note(store: &Store, me: &str) -> String {
    let key = crate::ledger::key(LOOK, Part::Terminal.id());
    let lacking: Vec<String> = (tags(store, me, &key, &Span::every()).into_iter())
        .filter(|tag| tag.lack.is_some())
        .map(|tag| tag.name)
        .collect();
    match lacking.is_empty() {
        true => String::new(),
        false => tf!("{hosts} 未安装，使用自动。", hosts = lacking.join(tr("、"))),
    }
}

/// 还没换上的一条，写在它那一类的列表里。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Odd {
    pub key: String,
    pub name: String,
    pub text: String,
    /// 没换成，给「重试」；不然是正在做
    pub failed: bool,
}

/// `class` 类里还没换上的几条。
pub fn odds(status: &Status, class: Class) -> Vec<Odd> {
    (status.items.iter())
        .filter(|item| Kind::of(&item.key).is_some_and(|kind| kind.class == class))
        .map(|item| Odd {
            key: item.key.clone(),
            name: called(status, item),
            text: told(item),
            failed: !item.error.is_empty(),
        })
        .collect()
}

/// 还没换上的一条叫什么。
pub fn called(status: &Status, item: &Item) -> String {
    let known = match item.key.split_once(':') {
        Some((DEFAULT, _)) => Some(tr("默认预设").to_string()),
        Some((LOOK, id)) => Part::find(id).map(|part| part.title().to_string()),
        Some((SOURCE, _)) => Some(crate::library::label(&item.name, false)),
        // 没起名字的
        Some((CHANNEL, _)) => crate::offers::name_of(&status.me, "notify", &item.name),
        _ => None,
    };
    known.unwrap_or_else(|| item.name.clone())
}

/// 它换到哪了，写成一句。
pub fn told(item: &Item) -> String {
    let plugin = item
        .key
        .split_once(':')
        .is_some_and(|(kind, _)| kind == PLUGIN);
    match (&item.used, &item.agreed) {
        _ if !item.error.is_empty() => {
            let err = crate::i18n::restate(&item.error);
            tf!("未能同步：{err}", err = err.as_ref().unwrap_or(&item.error))
        }
        _ if !plugin => tr("正在同步…").to_string(),
        (None, _) => tr("正在安装…").to_string(),
        (_, None) => tr("正在卸载…").to_string(),
        _ => tr("正在更新…").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replica::Member;
    use crate::store::Server;
    use crate::sync::Peer;

    fn member(name: &str, digest: &str) -> Member {
        Member {
            name: name.into(),
            digests: [("plugins".to_string(), digest.to_string())].into(),
            at: 1,
            ..Default::default()
        }
    }

    fn server(id: &str, name: &str, machine: &str) -> Server {
        Server {
            id: id.into(),
            name: name.into(),
            machine: (!machine.is_empty()).then(|| machine.into()),
            ..Default::default()
        }
    }

    #[test]
    fn 名单里各台一行() {
        use crate::pass::PassState::{Login, None as No};
        let mut store = Store {
            servers: vec![
                server("s1", "", "m1"),
                server("s2", "b", "m2"),
                server("s3", "a", "m3"),
                server("s4", "c", "m4"),
                server("s5", "d", ""),
            ],
            ..Default::default()
        };
        for (machine, name, digest) in [
            ("m1", "本台", "x"),
            ("m2", "pc-2", "d"),
            ("m3", "pc-3", "x"),
            ("m4", "pc-4", "x"),
            // 名单里没有的不列
            ("m9", "pc-9", "d"),
        ] {
            (store.replica.members).insert(machine.into(), member(name, digest));
        }
        let status = Status {
            me: "m1".into(),
            digests: [("plugins".to_string(), "d".to_string())].into(),
            peers: vec![Peer {
                server: "s4".into(),
                old: true,
                ..Default::default()
            }],
            passes: [("m2".to_string(), Login), ("m3".to_string(), No)].into(),
            ..Default::default()
        };
        let got: Vec<(String, String, bool)> = (rows(&store, &status).into_iter())
            .map(|row| (row.name.clone(), sub(&row, |_| "T".into()), row.can))
            .collect();
        let want = [
            ("本台", tr("本机").to_string(), true),
            ("a", tf!("未连接 · 上次同步 {time}", time = "T"), false),
            ("b", tf!("已同步 · {time}", time = "T"), true),
            ("c", tr("需要更新 Kuai").to_string(), false),
            ("d", tr("未连接").to_string(), false),
        ];
        assert_eq!(got, want.map(|(name, sub, can)| (name.into(), sub, can)));
    }

    #[test]
    fn 主机的名称照名单里起的() {
        let mut store = Store {
            servers: vec![server("s1", "后台", "m1"), server("s2", " ", "m2")],
            ..Default::default()
        };
        for (machine, name) in [("m1", "pc-1"), ("m2", "pc-2"), ("m3", "pc-3")] {
            (store.replica.members).insert(machine.into(), member(name, "d"));
        }
        let status = Status {
            me: "m0".into(),
            ..Default::default()
        };
        // 没起名字的、不在名单里的用它自己报的，都没有的写标识
        let named = |machine: &str| host_name(&store, &status.me, machine);
        let all = ["m0", "m1", "m2", "m3", "m9"].map(named);
        assert_eq!(all, [tr("本机"), "后台", "pc-2", "pc-3", "m9"]);
    }

    #[test]
    fn 没换上的几条() {
        let item = |key: &str, error: &str| Item {
            key: key.into(),
            name: "x".into(),
            error: error.into(),
            ..Default::default()
        };
        let status = Status {
            items: vec![
                item("plg:x", ""),
                item("plg:y", "断网"),
                item("def:default", ""),
            ],
            ..Default::default()
        };
        let texts = |class| -> Vec<(String, String, bool)> {
            (odds(&status, class).into_iter())
                .map(|odd| (odd.name, odd.text, odd.failed))
                .collect()
        };
        assert_eq!(
            texts(Class::Plugins),
            [
                ("x".into(), tr("正在安装…").into(), false),
                ("x".into(), tf!("未能同步：{err}", err = "断网"), true),
            ]
        );
        let default = (tr("默认预设").into(), tr("正在同步…").into(), false);
        assert_eq!(texts(Class::Presets), [default]);
    }

    #[test]
    fn 选的_shell_没装的几台写明() {
        let _zh = crate::i18n::scoped(Some(crate::i18n::Lang::Zh));
        let mut store = Store {
            servers: vec![server("s2", "b", "m2"), server("s3", "a", "m3")],
            ..Default::default()
        };
        store.replica.members = [("m2", "b"), ("m3", "a")]
            .map(|(machine, name)| (machine.to_string(), member(name, "x")))
            .into();
        assert_eq!(shell_note(&store, "m1"), "");
        for machine in ["m2", "m3"] {
            let lack = Lack::new(crate::lack::Why::Program, "PowerShell 7");
            let member = store.replica.members.get_mut(machine).unwrap();
            member.lacks.insert("ui:terminal".into(), lack);
        }
        assert_eq!(shell_note(&store, "m1"), "a、b 未安装，使用自动。");
    }
}
