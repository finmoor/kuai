use super::*;
use crate::store::{ForwardKind, Op, RepoRef, Workspace};

const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const C: &str = "cccccccccccccccccccccccccccccccc";

fn host(id: &str, name: &str, destination: &str) -> Host {
    Host {
        id: id.into(),
        name: name.into(),
        destination: destination.into(),
        ..Default::default()
    }
}

/// 在 `me` 这台、`wall` 毫秒时执行一串改动（同 `store::update_with`）。
fn local(store: &mut Store, me: &str, wall: u64, ops: &[Op]) {
    let before = store.clone();
    assert!(store.apply(ops, false).unwrap(), "没有改动");
    stamp(&before, store, me, wall);
}

/// `to` 合并 `from` 的那份。
fn pull(to: &mut Store, to_me: &str, from: &mut Store, from_me: &str, wall: u64) -> Outcome {
    let mut theirs = shared(from, from_me, wall);
    merge(to, &mut theirs, to_me, wall)
}

/// 两台互相交换一次（先 a 拉 b，再 b 拉 a）。
fn swap(a: &mut Store, a_me: &str, b: &mut Store, b_me: &str, wall: u64) {
    pull(a, a_me, b, b_me, wall);
    pull(b, b_me, a, a_me, wall);
}

fn dig(store: &mut Store, me: &str) -> String {
    digest(&shared(store, me, 0))
}

fn names(store: &Store) -> Vec<(String, String)> {
    let mut list: Vec<(String, String)> = (store.hosts.iter())
        .map(|host| (host.id.clone(), host.name.clone()))
        .collect();
    list.sort();
    list
}

#[test]
fn 时间戳_序列化成一段文字() {
    let stamp = Stamp {
        at: 1734250000123,
        by: A.into(),
    };
    let text = serde_json::to_string(&stamp).unwrap();
    assert_eq!(text, format!("\"1734250000123.{A}\""));
    assert_eq!(serde_json::from_str::<Stamp>(&text).unwrap(), stamp);
    assert!(serde_json::from_str::<Stamp>("\"abc\"").is_err());
}

#[test]
fn 本机改动_只给变了的字段盖时间戳_删除记墓碑() {
    let mut store = Store::default();
    local(
        &mut store,
        A,
        1000,
        &[Op::PutHost {
            host: host("h1", "web", "web.lan"),
        }],
    );
    let meta = store.replica.meta[&key(HOST, "h1")].clone();
    assert_eq!(meta.base.at, 1000);
    assert!(meta.fields.is_empty());

    let mut renamed = store.hosts[0].clone();
    renamed.name = "web-01".into();
    local(&mut store, A, 2000, &[Op::PutHost { host: renamed }]);
    let meta = &store.replica.meta[&key(HOST, "h1")];
    assert_eq!(meta.of("name").at, 2000);
    assert_eq!(meta.of("destination").at, 1000);

    local(&mut store, A, 3000, &[Op::RemoveHost { id: "h1".into() }]);
    assert!(!store.replica.meta.contains_key(&key(HOST, "h1")));
    let gone = &store.replica.gone[&key(HOST, "h1")];
    assert_eq!((gone.at.at, gone.name.as_str()), (3000, "web-01"));
}

#[test]
fn 钟慢的主机_发的时间戳也大于见过的() {
    let mut a = Store::default();
    let mut b = Store::default();
    local(
        &mut a,
        A,
        5000,
        &[Op::PutHost {
            host: host("h1", "web", "web.lan"),
        }],
    );
    swap(&mut a, A, &mut b, B, 5000);
    // b 的钟慢了 4 秒，改名照样排在 a 建它之后
    let mut renamed = b.hosts[0].clone();
    renamed.name = "web-b".into();
    local(&mut b, B, 1000, &[Op::PutHost { host: renamed }]);
    assert!(b.replica.meta[&key(HOST, "h1")].of("name").at > 5000);
    swap(&mut a, A, &mut b, B, 1000);
    assert_eq!(a.hosts[0].name, "web-b");
}

#[test]
fn 两台改同一台主机的不同字段_两处都留下() {
    let mut a = Store::default();
    let mut b = Store::default();
    local(
        &mut a,
        A,
        1000,
        &[Op::PutHost {
            host: host("h1", "web", "web.lan"),
        }],
    );
    swap(&mut a, A, &mut b, B, 1000);

    let mut on_a = a.hosts[0].clone();
    on_a.name = "web-a".into();
    local(&mut a, A, 2000, &[Op::PutHost { host: on_a }]);
    let mut on_b = b.hosts[0].clone();
    on_b.note = Some("机房".into());
    local(&mut b, B, 2500, &[Op::PutHost { host: on_b }]);

    swap(&mut a, A, &mut b, B, 3000);
    for store in [&a, &b] {
        assert_eq!(store.hosts.len(), 1);
        assert_eq!(store.hosts[0].name, "web-a");
        assert_eq!(store.hosts[0].note.as_deref(), Some("机房"));
    }
    assert_eq!(dig(&mut a, A), dig(&mut b, B));
}

#[test]
fn 同一个字段两台都改_取后改的_先后不影响结果() {
    let base = {
        let mut store = Store::default();
        local(
            &mut store,
            A,
            1000,
            &[Op::PutHost {
                host: host("h1", "web", "web.lan"),
            }],
        );
        store
    };
    let (mut a, mut b, mut c) = (base.clone(), base.clone(), base.clone());
    let edit = |store: &mut Store, me: &str, wall: u64, name: &str| {
        let mut changed = store.hosts[0].clone();
        changed.name = name.into();
        local(store, me, wall, &[Op::PutHost { host: changed }]);
    };
    edit(&mut a, A, 2000, "甲");
    edit(&mut b, B, 3000, "乙");
    edit(&mut c, C, 2500, "丙");

    // 两种转达的先后：a←b←c 与 c←a←b
    let (mut x, mut y) = (a.clone(), c.clone());
    let (mut b1, mut c1) = (b.clone(), c.clone());
    pull(&mut b1, B, &mut c1, C, 4000);
    pull(&mut x, A, &mut b1, B, 4000);
    let (mut a2, mut b2) = (a.clone(), b.clone());
    pull(&mut a2, A, &mut b2, B, 4000);
    pull(&mut y, C, &mut a2, A, 4000);
    assert_eq!(x.hosts[0].name, "乙");
    assert_eq!(y.hosts[0].name, "乙");
    assert_eq!(dig(&mut x, A), dig(&mut y, C));
}

#[test]
fn 删除与修改_取后发生的() {
    let base = {
        let mut store = Store::default();
        local(
            &mut store,
            A,
            1000,
            &[Op::PutHost {
                host: host("h1", "web", "web.lan"),
            }],
        );
        store
    };
    // 先删、后改：留下
    let (mut a, mut b) = (base.clone(), base.clone());
    local(&mut a, A, 2000, &[Op::RemoveHost { id: "h1".into() }]);
    let mut edited = b.hosts[0].clone();
    edited.name = "web-02".into();
    local(&mut b, B, 3000, &[Op::PutHost { host: edited }]);
    swap(&mut a, A, &mut b, B, 4000);
    assert_eq!(names(&a), vec![("h1".into(), "web-02".into())]);
    assert_eq!(names(&b), names(&a));

    // 先改、后删：删掉
    let (mut a, mut b) = (base.clone(), base);
    let mut edited = b.hosts[0].clone();
    edited.name = "web-02".into();
    local(&mut b, B, 2000, &[Op::PutHost { host: edited }]);
    local(&mut a, A, 3000, &[Op::RemoveHost { id: "h1".into() }]);
    swap(&mut a, A, &mut b, B, 4000);
    assert!(a.hosts.is_empty() && b.hosts.is_empty());
    assert_eq!(dig(&mut a, A), dig(&mut b, B));
}

#[test]
fn 各台原来各存一份_地址端口用户名相同的并成一台() {
    // 升级前：各台各有一份，没有时间戳
    let mut a = Store {
        hosts: vec![
            host("h1", "web", "deploy@10.0.0.1"),
            host("h2", "db", "dba@10.0.0.2"),
        ],
        ..Default::default()
    };
    a.recent.insert("h1".into(), 100);
    let mut b = Store {
        hosts: vec![
            host("h9", "web-01", "ssh://deploy@10.0.0.1:22"),
            host("h8", "nas", "admin@192.168.1.20"),
        ],
        forwards: vec![Forward {
            id: "f1".into(),
            name: "web".into(),
            host: "h9".into(),
            kind: ForwardKind::Local,
            port: 8080,
            target: "127.0.0.1:80".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    b.recent.insert("h9".into(), 200);
    // a 的列表早建
    let mut start = a.clone();
    stamp(&start.clone(), &mut start, A, 1000);
    a = start;

    let outcome = pull(&mut a, A, &mut b, B, 5000);
    assert_eq!(
        outcome.folded,
        vec![(HOST.into(), "h9".into(), "h1".into())]
    );
    assert_eq!(a.hosts.len(), 3);
    assert_eq!(a.forwards[0].host, "h1", "转发改指留下的那台");
    assert_eq!(a.recent.get("h1"), Some(&200));
    assert!(!a.recent.contains_key("h9"));

    pull(&mut b, B, &mut a, A, 6000);
    assert_eq!(names(&a), names(&b));
    assert_eq!(dig(&mut a, A), dig(&mut b, B));
    // 并掉的那台再从别处（没同步过的旧副本）传来，并进留下的
    let mut stale = Store {
        hosts: vec![host("h9", "web-old", "deploy@10.0.0.1")],
        ..Default::default()
    };
    stamp(&stale.clone(), &mut stale, B, 500);
    pull(&mut a, A, &mut stale, B, 7000);
    assert_eq!(a.hosts.len(), 3);
    assert!(a.hosts.iter().all(|host| host.id != "h9"));
}

#[test]
fn 同一台建的重复是有意的_不并() {
    let mut a = Store::default();
    local(
        &mut a,
        A,
        1000,
        &[
            Op::PutHost {
                host: host("h1", "web", "deploy@10.0.0.1"),
            },
            Op::PutHost {
                host: host("h2", "web 备用", "deploy@10.0.0.1"),
            },
        ],
    );
    let mut b = Store::default();
    swap(&mut a, A, &mut b, B, 2000);
    assert_eq!(a.hosts.len(), 2);
    assert_eq!(b.hosts.len(), 2);
}

#[test]
fn 用户名沿用分组的_也认得出重复() {
    let group = Group {
        id: "g1".into(),
        name: "生产".into(),
        user: Some("deploy".into()),
        ..Default::default()
    };
    let mut on_a = host("h1", "web", "10.0.0.1");
    on_a.group = Some("g1".into());
    let mut a = Store::default();
    local(
        &mut a,
        A,
        1000,
        &[Op::PutGroup { group }, Op::PutHost { host: on_a }],
    );
    let mut b = Store::default();
    local(
        &mut b,
        B,
        2000,
        &[Op::PutHost {
            host: host("h5", "web", "deploy@10.0.0.1"),
        }],
    );
    pull(&mut a, A, &mut b, B, 3000);
    assert_eq!(a.hosts.len(), 1);
    assert_eq!(a.hosts[0].id, "h1");
}

#[test]
fn 同名分组并成一个_主机跟着改指() {
    let mut a = Store::default();
    let mut b = Store::default();
    let group = |id: &str| Group {
        id: id.into(),
        name: "客户".into(),
        ..Default::default()
    };
    let mut nas = host("h2", "nas", "192.168.1.20");
    nas.group = Some("g9".into());
    local(&mut a, A, 1000, &[Op::PutGroup { group: group("g1") }]);
    local(
        &mut b,
        B,
        2000,
        &[
            Op::PutGroup { group: group("g9") },
            Op::PutHost { host: nas },
        ],
    );
    swap(&mut a, A, &mut b, B, 3000);
    for store in [&a, &b] {
        assert_eq!(store.groups.len(), 1);
        assert_eq!(store.groups[0].id, "g1");
        assert_eq!(store.hosts[0].group.as_deref(), Some("g1"));
    }
}

#[test]
fn 升级前撞了号_后建的改_id() {
    let mut a = Store {
        hosts: vec![host("h100", "web", "10.0.0.1")],
        ..Default::default()
    };
    stamp(&a.clone(), &mut a, A, 1000);
    let mut b = Store {
        hosts: vec![host("h100", "nas", "192.168.1.20")],
        recent: [("h100".to_string(), 50)].into(),
        ..Default::default()
    };
    stamp(&b.clone(), &mut b, B, 2000);

    let outcome = pull(&mut b, B, &mut a, A, 3000);
    let moved = format!("h100~{}", &B[..8]);
    assert_eq!(
        outcome.renamed,
        vec![(key(HOST, "h100"), key(HOST, &moved))]
    );
    assert_eq!(b.recent.get(&moved), Some(&50));
    pull(&mut a, A, &mut b, B, 3000);
    let expected = vec![("h100".into(), "web".into()), (moved, "nas".into())];
    assert_eq!(names(&a), expected);
    assert_eq!(names(&b), expected);
}

#[test]
fn 三台_经中间那台转达() {
    let mut a = Store::default();
    let mut b = Store::default();
    let mut c = Store::default();
    local(
        &mut a,
        A,
        1000,
        &[Op::PutHost {
            host: host("h1", "web", "10.0.0.1"),
        }],
    );
    // a、c 从不直接相连
    swap(&mut a, A, &mut b, B, 1500);
    swap(&mut b, B, &mut c, C, 2000);
    assert_eq!(names(&c), names(&a));
    local(&mut c, C, 3000, &[Op::RemoveHost { id: "h1".into() }]);
    swap(&mut b, B, &mut c, C, 3500);
    swap(&mut a, A, &mut b, B, 4000);
    assert!(a.hosts.is_empty());
    assert_eq!(dig(&mut a, A), dig(&mut c, C));
}

#[test]
fn 转发开没开归各台自己() {
    let mut a = Store::default();
    local(
        &mut a,
        A,
        1000,
        &[Op::PutHost {
            host: host("h1", "web", "10.0.0.1"),
        }],
    );
    let forward = Forward {
        id: "f1".into(),
        name: "web".into(),
        host: "h1".into(),
        port: 8080,
        target: "80".into(),
        on: true,
        ..Default::default()
    };
    local(&mut a, A, 1100, &[Op::PutForward { forward }]);
    let mut b = Store::default();
    swap(&mut a, A, &mut b, B, 2000);
    assert!(a.forwards[0].on);
    assert!(!b.forwards[0].on);
    assert_eq!(dig(&mut a, A), dig(&mut b, B));
}

#[test]
fn 合并_反复做结果不变() {
    let mut a = Store::default();
    local(
        &mut a,
        A,
        1000,
        &[Op::PutHost {
            host: host("h1", "web", "10.0.0.1"),
        }],
    );
    let mut b = Store::default();
    let first = pull(&mut b, B, &mut a, A, 2000);
    assert!(first.changed);
    let again = pull(&mut b, B, &mut a, A, 2000);
    assert!(!again.changed);
}

#[test]
fn 参与的主机_各自的那项取新的_开关取后改的() {
    let mut a = Store::default();
    let mut b = Store::default();
    let touch = |store: &mut Store, me: &str, name: &str, digest: &str, wall: u64| {
        let now = Member {
            name: name.into(),
            key: format!("key-{me}"),
            digests: [("ssh".to_string(), digest.to_string())].into(),
            ..Member::default()
        };
        touch_member(store, me, now, wall)
    };
    let call = |store: &mut Store, me: &str, op: Op, wall: u64| local(store, me, wall, &[op]);
    fn roll(from: &Store, to: &mut Store, me: &str) {
        (to.replica).merge_roll(&from.replica.roll(), me, said_by("", true), 10_000_000);
    }
    assert!(touch(&mut a, A, "atlas", "d1", 1000));
    assert!(!touch(&mut a, A, "atlas", "d1", 1100));
    touch(&mut b, B, "laptop", "d2", 1000);
    roll(&a, &mut b, B);
    roll(&b, &mut a, A);
    assert_eq!(b.replica.members[A].name, "atlas");
    assert_eq!(a.replica.members[B].digests["ssh"], "d2");

    // b 关掉 a 的：只管这一类
    let set = |class, machine: &str, on| Op::SetSync {
        class,
        machine: machine.into(),
        on,
    };
    call(&mut b, B, set(Class::Ssh, A, false), 2000);
    roll(&b, &mut a, A);
    assert!(!a.replica.on(Class::Ssh, A) && a.replica.on(Class::Ssh, B));
    assert!(a.replica.on(Class::Plugins, A));
    // a 自己更新名称不影响开关；别处说的 a 叫什么不算
    touch(&mut a, A, "atlas-2", "d3", 2200);
    roll(&a, &mut b, B);
    assert!(!b.replica.on(Class::Ssh, A));
    assert_eq!(b.replica.members[A].name, "atlas-2");
    b.replica.members.get_mut(A).unwrap().name = "别的".into();
    b.replica.members.get_mut(A).unwrap().at = 9_000_000;
    roll(&b, &mut a, A);
    assert_eq!(a.replica.members[A].name, "atlas-2");
    // 总开关管所有的；开回来，单独关的还关着
    call(&mut a, A, set(Class::Ssh, "", false), 3000);
    roll(&a, &mut b, B);
    assert!(!b.replica.on(Class::Ssh, B));
    // 后拨的算数，不管谁先传到；钟慢的也排在见过的后面
    call(&mut b, B, set(Class::Ssh, "", true), 100);
    roll(&a, &mut b, B);
    roll(&b, &mut a, A);
    for store in [&a, &b] {
        assert!(store.replica.on(Class::Ssh, B) && !store.replica.on(Class::Ssh, A));
    }
}

fn said_by(machine: &str, login: bool) -> Teller<'_> {
    Teller { machine, login }
}

/// 不用了的主机去掉以后，别处的名单里也没有了，关着的还关着；它自己再来就又算参与。
#[test]
fn 去掉的主机_各处都去掉_它再来才回来() {
    const NOW: u64 = 1_800_000_000_000;
    let member = |name: &str, at: u64| Member {
        name: name.into(),
        at,
        ..Member::default()
    };
    let hosts = |replica: &Replica, me: &str| -> Vec<String> {
        (replica.members.iter())
            .filter(|(id, one)| *id != me && !one.is_gone())
            .map(|(_, one)| one.name.clone())
            .collect()
    };
    let merge = |to: &mut Replica, from: &Replica, me: &str, machine: &str| {
        to.merge_roll(&from.roll(), me, said_by(machine, false), NOW)
    };
    let (mut a, mut b) = (Replica::default(), Replica::default());
    a.members.insert(A.into(), member("a", NOW));
    b.members.insert(B.into(), member("b", NOW));
    // 它的钟快
    b.members.insert(C.into(), member("c", NOW + 5000));
    b.members.get_mut(C).unwrap().switches = [("ssh".to_string(), Switch::default())].into();
    (b.members
        .get_mut(C)
        .unwrap()
        .switches
        .get_mut("ssh")
        .unwrap())
    .off = true;
    merge(&mut a, &b, A, B);
    assert_eq!(hosts(&a, A), ["b", "c"]);
    assert!(a.others(A));
    assert!(!a.forget(A, A, NOW) && !a.forget("没有", A, NOW));
    assert!(a.forget(C, A, NOW) && !a.forget(C, A, NOW));
    assert_eq!(hosts(&a, A), ["b"]);
    merge(&mut b, &a, B, A);
    assert_eq!(hosts(&b, B), ["a"]);
    // 没去掉的那份传回来，不会又有了
    merge(&mut a, &b, A, B);
    assert!(!merge(&mut a, &b, A, B));
    assert_eq!(hosts(&a, A), ["b"]);
    assert!(!a.on(Class::Ssh, C));

    // c 自己来了，说的还是老样子：又有了，来回传不再变，关着的照旧关着
    let mut c = Replica::default();
    c.members.insert(C.into(), member("c", NOW + 5000));
    assert!(merge(&mut b, &c, B, C));
    assert!(!merge(&mut b, &c, B, C));
    merge(&mut a, &b, A, B);
    assert_eq!(
        (hosts(&a, A), a.on(Class::Ssh, C)),
        (vec!["b".into(), "c".into()], false)
    );
    // c 收到了去掉它的名单：自己那项排到后面
    a.forget(C, A, NOW + 10);
    let mut store = Store {
        replica: c,
        ..Store::default()
    };
    merge(&mut store.replica, &a, C, A);
    assert!(store.replica.members[C].is_gone());
    assert!(touch_member(&mut store, C, member("c", 0), NOW));
    assert!(!store.replica.members[C].is_gone());
    assert!(!touch_member(&mut store, C, member("c", 0), NOW));
    // 只有自己、去掉了的都不算别的主机
    let mut one = Replica::default();
    one.members.insert(A.into(), member("a", NOW));
    one.members.insert(C.into(), member("c", NOW));
    one.forget(C, A, NOW);
    assert!(!one.others(A));
}

/// 别处转来的说它改了名、换了公钥，时间戳还更新：它自己来说的才作数，来回传也不再变。
#[test]
fn 它自己说的_盖得掉别处转来的() {
    const NOW: u64 = 1_800_000_000_000;
    let roll = |key: &str, at: u64| {
        let member = Member {
            key: key.into(),
            at,
            ..Member::default()
        };
        Roll {
            members: [(C.to_string(), member)].into(),
            ..Roll::default()
        }
    };
    let mut mine = Replica::default();
    // 头一次听说它，是冒充的先到
    mine.merge_roll(&roll("冒充的", NOW + 1000), A, said_by(B, false), NOW);
    assert_eq!(mine.members[C].key, "冒充的");
    assert!(mine.merge_roll(&roll("真的", NOW), A, said_by(C, false), NOW));
    assert_eq!(mine.members[C].key, "真的");
    for (from, key) in [(B, "冒充的"), (C, "真的")] {
        let again = roll(key, if from == B { NOW + 1000 } else { NOW });
        assert!(!mine.merge_roll(&again, A, said_by(from, false), NOW));
    }
    assert_eq!(mine.members[C].key, "真的");
}

/// 本机登录过去的那台说的：关掉的收，重新打开的不收；时间戳晚得离谱的、标识不合规矩的都不收。
#[test]
fn 登录过去的主机_只能关_不能开() {
    const NOW: u64 = 1_800_000_000_000;
    let switch = |off: bool, at: u64| Switch {
        off,
        at: Stamp { at, by: B.into() },
    };
    let said = |machine: &str, off: bool, at: u64| Roll {
        members: [(
            machine.to_string(),
            Member {
                name: "它说的".into(),
                at,
                switches: [("ssh".to_string(), switch(off, at))].into(),
                ..Member::default()
            },
        )]
        .into(),
        classes: [("ssh".to_string(), switch(off, at))].into(),
        ..Roll::default()
    };
    let on = |mine: &Replica| [mine.on(Class::Ssh, C), mine.class_on(Class::Ssh)];
    let mut mine = Replica::default();
    let (there, here) = (said_by(B, false), said_by(B, true));
    assert!(mine.merge_roll(&said(C, true, NOW), A, there, NOW));
    assert_eq!(on(&mine), [false, false]);
    mine.merge_roll(&said(C, false, NOW + 1), A, there, NOW);
    assert_eq!(on(&mine), [false, false]);
    mine.merge_roll(&said(C, false, NOW + 2), A, here, NOW);
    assert_eq!(on(&mine), [true, true]);

    let before = mine.clone();
    for at in [u64::MAX, NOW + AHEAD + 1] {
        mine.merge_roll(&said(C, true, at), A, here, NOW);
        assert_eq!(mine, before);
    }
    mine.merge_roll(&said("../坏的", true, NOW + 3), A, there, NOW);
    assert_eq!(mine.members.len(), 1);
}

/// 时间戳顶到头的一份：不收，之后的改动照常往来。
#[test]
fn 时间戳晚得离谱的不收_钟不会顶到头() {
    const NOW: u64 = 1_800_000_000_000;
    let mut a = Store::default();
    let put = |name: &str| Op::PutHost {
        host: host("h1", name, "root@10.0.0.1"),
    };
    local(&mut a, A, NOW, &[put("web")]);
    for at in [u64::MAX, NOW + AHEAD + 2] {
        let late = || Stamp { at, by: B.into() };
        let gone = Gone {
            at: late(),
            ..Gone::default()
        };
        let merged = Merged {
            to: "h2".into(),
            at: late(),
            ..Merged::default()
        };
        let secret = Secret {
            value: Some("坏的".into()),
            at: late(),
            ..Secret::default()
        };
        let mut theirs = Shared {
            hosts: (["h1", "h2"].map(|id| host(id, "坏的", "root@10.0.0.9"))).into(),
            meta: (["h1", "h2"].map(|id| (key(HOST, id), Meta::new(late())))).into(),
            gone: [(key(HOST, "h3"), gone)].into(),
            merged: [(key(HOST, "h4"), merged)].into(),
            recent: [("h1".to_string(), at)].into(),
            secrets: [(key(HOST, "h1"), secret)].into(),
            ..Shared::default()
        };
        let before = a.clone();
        merge(&mut a, &mut theirs, A, NOW + 1);
        assert_eq!(a, before);
        assert!(theirs.secrets.is_empty());
    }
    local(&mut a, A, NOW + 5, &[put("web2")]);
    let mut b = Store::default();
    pull(&mut b, B, &mut a, A, NOW + 9);
    assert_eq!(names(&b), [("h1".to_string(), "web2".to_string())]);
}

#[test]
fn 以前只有一个开关的_读成远程页那一类的() {
    let old = r#"{"name":"atlas","digest":"d1","at":5,"off":true,"switched":"1700.m1"}"#;
    let member: Member = serde_json::from_str(old).unwrap();
    let switch = Switch {
        off: true,
        at: Stamp {
            at: 1700,
            by: "m1".into(),
        },
    };
    assert_eq!(member.switches, [("ssh".to_string(), switch)].into());
    let again: Member = serde_json::from_str(&serde_json::to_string(&member).unwrap()).unwrap();
    assert_eq!(again, member);
    let plain: Member = serde_json::from_str(r#"{"name":"b"}"#).unwrap();
    assert!(plain.switches.is_empty());
}

#[test]
fn 密码_取后改的_并掉的主机挪到留下的() {
    let secret = |value: Option<&str>, at: u64, by: &str| Secret {
        value: value.map(str::to_string),
        binding: "addr".into(),
        at: Stamp { at, by: by.into() },
    };
    let mut mine: BTreeMap<String, Secret> = [
        ("h:h1".to_string(), secret(Some("old"), 1000, A)),
        ("h:h9".to_string(), secret(Some("nine"), 3000, A)),
    ]
    .into();
    let theirs: BTreeMap<String, Secret> = [
        ("h:h1".to_string(), secret(Some("new"), 2000, B)),
        ("h:h2".to_string(), secret(None, 2000, B)),
    ]
    .into();
    let merged: BTreeMap<String, Merged> = [(
        "h:h9".to_string(),
        Merged {
            to: "h1".into(),
            at: Stamp {
                at: 4000,
                by: A.into(),
            },
            name: String::new(),
        },
    )]
    .into();
    assert!(merge_secrets(&mut mine, &theirs, &merged));
    assert_eq!(mine["h:h1"].value.as_deref(), Some("nine"));
    assert!(!mine.contains_key("h:h9"));
    assert_eq!(mine["h:h2"].value, None, "墓碑也传");
}

#[test]
fn 编号不合规矩的_一条都不收() {
    let stamp = || Stamp {
        at: 5000,
        by: B.into(),
    };
    for bad in [
        "",
        "..",
        "../x",
        "..\\..\\x.bat",
        "/etc/x",
        "C:\\x",
        "k1:x",
        "x;id;",
        "k 1",
        "密钥",
        "-x",
        "~root",
        &"k".repeat(81),
    ] {
        assert!(!id_ok(bad), "{bad}");
        let key_of = |kind: &str| key(kind, bad);
        let mut theirs = Shared {
            hosts: vec![host(bad, "坏的", "root@10.0.0.9")],
            groups: vec![Group {
                id: bad.into(),
                ..Group::default()
            }],
            snippets: vec![Snippet {
                id: bad.into(),
                ..Snippet::default()
            }],
            keys: vec![Key {
                id: bad.into(),
                ..Key::default()
            }],
            gone: [(
                key_of(KEY),
                Gone {
                    at: stamp(),
                    ..Gone::default()
                },
            )]
            .into(),
            merged: [
                (
                    key_of(KEY),
                    Merged {
                        to: "k2".into(),
                        at: stamp(),
                        name: String::new(),
                    },
                ),
                (
                    key(KEY, "k3"),
                    Merged {
                        to: bad.into(),
                        at: stamp(),
                        name: String::new(),
                    },
                ),
            ]
            .into(),
            ..Shared::default()
        };
        theirs.hosts.push(host("h1", "好的", "root@10.0.0.8"));
        let mut store = Store::default();
        merge(&mut store, &mut theirs, A, 6000);
        let ids: Vec<&str> = store.hosts.iter().map(|host| host.id.as_str()).collect();
        assert_eq!(ids, ["h1"], "{bad}");
        assert!(store.groups.is_empty() && store.snippets.is_empty() && store.keys.is_empty());
        assert!(store.replica.gone.is_empty() && store.replica.merged.is_empty());

        let mut mine = BTreeMap::new();
        let secret = Secret {
            value: Some("x".into()),
            binding: "key".into(),
            at: stamp(),
        };
        let theirs = [(key_of(KEY), secret)].into();
        assert!(!merge_secrets(&mut mine, &theirs, &BTreeMap::new()));
    }
    for good in ["h1734998400000a1b2", "k1", "h100~bbbbbbbb", "my-host_2"] {
        assert!(id_ok(good), "{good}");
    }
}

#[test]
fn 摘要_不管列表的先后() {
    let mut a = Store::default();
    local(
        &mut a,
        A,
        1000,
        &[
            Op::PutHost {
                host: host("h1", "a", "10.0.0.1"),
            },
            Op::PutHost {
                host: host("h2", "b", "10.0.0.2"),
            },
        ],
    );
    let mut b = a.clone();
    b.hosts.reverse();
    assert_eq!(dig(&mut a, A), dig(&mut b, A));
}

#[test]
fn 找路的结果各台各记一份_同一条取后试的_主机并掉时跟着挪() {
    use crate::store::{DIRECT, RouteTry};
    let tried = |at: u64, ok: bool| RouteTry {
        at,
        ok,
        took: 100,
        ..Default::default()
    };
    let routed = |host: &str, origin: &str, via: &str, at: u64, ok: bool| Op::RouteTried {
        host: host.into(),
        origin: origin.into(),
        via: via.into(),
        tried: tried(at, ok),
    };
    let (mut a, mut b) = (Store::default(), Store::default());
    let web = host("h1", "web", "deploy@10.0.0.1");
    local(&mut a, A, 1000, &[Op::PutHost { host: web.clone() }]);
    swap(&mut a, A, &mut b, B, 1500);
    // a 发起：直连不通、经 c 通了；b 发起：直连通了
    local(
        &mut a,
        A,
        2000,
        &[
            routed("h1", A, DIRECT, 2000, false),
            routed("h1", A, C, 2001, true),
        ],
    );
    local(&mut b, B, 2100, &[routed("h1", B, DIRECT, 2100, true)]);
    // b 上也记过一次 a 发起的旧结果（之前同步来的）：取后试的
    swap(&mut a, A, &mut b, B, 3000);
    for store in [&a, &b] {
        assert_eq!(store.last_route("h1", A), Some(C));
        assert_eq!(store.last_route("h1", B), Some(DIRECT));
        assert!(!store.route_tries("h1", A).unwrap()[DIRECT].ok);
    }
    assert_eq!(dig(&mut a, A), dig(&mut b, B));
    // 删了主机：结果不留
    local(&mut a, A, 4000, &[Op::RemoveHost { id: "h1".into() }]);
    assert!(a.routes.is_empty());
}

// ---------- 主机名单 ----------

fn server(id: &str, name: &str, destination: &str) -> Server {
    Server {
        id: id.into(),
        name: name.into(),
        destination: destination.into(),
        ..Default::default()
    }
}

/// 在 `me` 这台、`wall` 毫秒时登记自己。
fn enter(store: &mut Store, me: &str, wall: u64) {
    let before = store.clone();
    assert!(enroll(store, me), "已经登记过");
    stamp(&before, store, me, wall);
}

/// `me` 这台连上了 `id`，它是 `machine`。
fn met(store: &mut Store, me: &str, wall: u64, id: &str, machine: &str) {
    let op = Op::SeenServer {
        id: id.into(),
        machine: machine.into(),
        codes: Vec::new(),
    };
    local(store, me, wall, &[op]);
}

fn listed(store: &Store) -> Vec<(&str, &str)> {
    (store.servers.iter())
        .map(|server| (server.name.as_str(), server.destination.as_str()))
        .collect()
}

#[test]
fn 名单_各台登记自己_别处加的并进来_名称地址不丢() {
    let (mut a, mut b) = (Store::default(), Store::default());
    enter(&mut a, A, 1000);
    // a 先加了 b、连上过；b 后来才装上新版、登记自己
    let add = Op::AddServer {
        server: server("s1", "笔记本", "dev@10.0.0.2"),
    };
    local(&mut a, A, 2000, &[add]);
    met(&mut a, A, 2500, "s1", B);
    enter(&mut b, B, 9000);
    swap(&mut a, A, &mut b, B, 10_000);
    swap(&mut a, A, &mut b, B, 10_001);
    assert_eq!(dig(&mut a, A), dig(&mut b, B));
    // 两台都看到两台：a 自己（没起名字、没有地址）和笔记本
    assert_eq!(listed(&a), [("", ""), ("笔记本", "dev@10.0.0.2")]);
    assert_eq!(listed(&a), listed(&b));
    assert_eq!(b.servers[0].machine.as_deref(), Some(A));
    assert_eq!(b.servers[1].machine.as_deref(), Some(B));
    // 登记过的不再登记
    assert!(!enroll(&mut b, B));
}

#[test]
fn 名单_同一台机器的几条_谁加的都并_地址取并集() {
    let (mut a, mut b) = (Store::default(), Store::default());
    let add = |id: &str, name: &str, to: &str| Op::AddServer {
        server: server(id, name, to),
    };
    local(&mut a, A, 1000, &[add("s1", "机房", "dev@10.0.0.9")]);
    met(&mut a, A, 1100, "s1", C);
    local(&mut b, B, 2000, &[add("t1", "", "dev@example.com")]);
    met(&mut b, B, 2100, "t1", C);
    swap(&mut a, A, &mut b, B, 3000);
    swap(&mut a, A, &mut b, B, 3001);
    assert_eq!(dig(&mut a, A), dig(&mut b, B));
    assert_eq!(a.servers.len(), 1);
    let one = a.servers[0].clone();
    assert_eq!(one.id, "s1");
    let mut all = one.also.clone();
    all.push(one.destination.clone());
    all.sort();
    assert_eq!(all, ["dev@10.0.0.9", "dev@example.com"]);
    // 反复交换不再变
    let was = dig(&mut a, A);
    for wall in 4000..4005 {
        swap(&mut a, A, &mut b, B, wall);
    }
    assert_eq!(was, dig(&mut a, A));
    // 去掉多出来的地址：没并过的旧记录再传来，它也不回来
    let mut alone = one;
    alone.also.clear();
    local(&mut a, A, 5000, &[Op::SetServer { server: alone }]);
    let mut late = Store::default();
    local(&mut late, B, 2000, &[add("t1", "", "dev@example.com")]);
    met(&mut late, B, 2100, "t1", C);
    pull(&mut a, A, &mut late, B, 6000);
    assert_eq!(a.servers.len(), 1);
    assert!(a.servers[0].also.is_empty(), "{:?}", a.servers[0]);
}

#[test]
fn 名单_同一台按两个地址加了两次_也并() {
    let mut a = Store::default();
    let add = |id: &str, to: &str| Op::AddServer {
        server: server(id, "", to),
    };
    local(&mut a, A, 1000, &[add("s1", "dev@10.0.0.9")]);
    local(&mut a, A, 1001, &[add("s2", "dev@example.com")]);
    met(&mut a, A, 1100, "s1", C);
    met(&mut a, A, 1200, "s2", C);
    let outcome = merge(&mut a, &mut Shared::default(), A, 1300);
    assert_eq!(
        outcome.folded,
        [(SERVER.into(), "s2".to_string(), "s1".to_string())]
    );
    assert_eq!(a.servers.len(), 1);
}

#[test]
fn 名单_只归本机的几项不发出去_也不被别处的盖掉() {
    let (mut a, mut b) = (Store::default(), Store::default());
    let mut mine = server("s1", "机房", "dev@10.0.0.9");
    mine.identity_file = Some("/home/a/key".into());
    mine.disabled = true;
    local(&mut a, A, 1000, &[Op::AddServer { server: mine }]);
    let sent = shared(&mut a, A, 1000).only(Class::Hosts);
    assert_eq!(sent.servers[0], server("s1", "机房", "dev@10.0.0.9"));
    swap(&mut a, A, &mut b, B, 2000);
    assert!(!b.servers[0].disabled && b.servers[0].identity_file.is_none());
    // b 改名，自己用密码登录：名称传过去，登录方式各归各的
    let mut theirs = b.servers[0].clone();
    (theirs.name, theirs.password_auth) = ("新机房".into(), true);
    local(&mut b, B, 3000, &[Op::SetServer { server: theirs }]);
    swap(&mut a, A, &mut b, B, 4000);
    assert_eq!(a.servers[0].name, "新机房");
    assert!(a.servers[0].disabled && !a.servers[0].password_auth);
    assert!(b.servers[0].password_auth && !b.servers[0].disabled);
    assert_eq!(dig(&mut a, A), dig(&mut b, B));
}

#[test]
fn 名单_连上认出是哪台_不让删掉的回来() {
    let (mut a, mut b) = (Store::default(), Store::default());
    let add = Op::AddServer {
        server: server("s1", "机房", "dev@10.0.0.9"),
    };
    local(&mut a, A, 1000, &[add]);
    swap(&mut a, A, &mut b, B, 1000);
    local(&mut a, A, 2000, &[Op::RemoveServer { id: "s1".into() }]);
    met(&mut b, B, 3000, "s1", C);
    swap(&mut a, A, &mut b, B, 4000);
    swap(&mut a, A, &mut b, B, 4001);
    assert!(a.servers.is_empty() && b.servers.is_empty());
    // 删了以后改了名字的留着
    let add = Op::AddServer {
        server: server("s2", "", "dev@10.0.0.8"),
    };
    local(&mut a, A, 5000, &[add]);
    swap(&mut a, A, &mut b, B, 5000);
    local(&mut a, A, 6000, &[Op::RemoveServer { id: "s2".into() }]);
    let mut named = b.servers[0].clone();
    named.name = "还在用".into();
    local(&mut b, B, 7000, &[Op::SetServer { server: named }]);
    swap(&mut a, A, &mut b, B, 8000);
    assert_eq!(a.servers.len(), 1);
}

#[test]
fn 名单_并掉的主机_工作区的仓库跟着改指_指着自己的是本机() {
    let (mut a, mut b) = (Store::default(), Store::default());
    enter(&mut b, B, 500);
    let add = |id: &str| Op::AddServer {
        server: server(id, "", &format!("dev@{id}")),
    };
    // a 先加了 c 和 b；b 自己也加过 c，工作区里放着 c 的仓库
    local(&mut a, A, 1000, &[add("s1"), add("s2")]);
    met(&mut a, A, 1100, "s1", C);
    met(&mut a, A, 1200, "s2", B);
    local(&mut b, B, 2000, &[add("t1")]);
    met(&mut b, B, 2100, "t1", C);
    let repo = |server: &str| crate::store::RepoRef {
        server: Some(server.into()),
        path: "/srv/web".into(),
    };
    b.workspaces.push(crate::store::Workspace {
        id: "w1".into(),
        repos: vec![repo("t1")],
        ..Default::default()
    });
    swap(&mut a, A, &mut b, B, 3000);
    swap(&mut a, A, &mut b, B, 3001);
    assert_eq!(b.workspaces[0].repos, [repo("s1")]);
    // 从别的主机拷来的工作区指着这台自己
    let me = (b.servers.iter()).find(|one| one.machine.as_deref() == Some(B));
    b.workspaces[0].repos = vec![repo(&me.unwrap().id.clone())];
    pull(&mut b, B, &mut a, A, 4000);
    assert_eq!(b.workspaces[0].repos[0].server, None);
}

#[test]
fn 名单_不经_ssh_的只留在自己那台_别处塞不进来() {
    let (mut a, mut b) = (Store::default(), Store::default());
    let mut inside = server("c1", "容器", "");
    inside.reach = Some(crate::store::Reach {
        plugin: "docker-reach".into(),
        id: "docker".into(),
        ..Default::default()
    });
    let ops = [
        Op::AddServer { server: inside },
        Op::AddServer {
            server: server("s1", "机房", "dev@10.0.0.9"),
        },
    ];
    local(&mut a, A, 1000, &ops);
    swap(&mut a, A, &mut b, B, 2000);
    assert_eq!(listed(&b), [("机房", "dev@10.0.0.9")]);
    assert_eq!(a.servers.len(), 2);
    // 编号、地址不合规矩的不收
    let mut bad = shared(&mut a, A, 3000).only(Class::Hosts);
    bad.servers = vec![
        server("x>y", "", "dev@10.0.0.7"),
        server("x1", "", "-oProxyCommand=calc"),
        server("x2", "", ""),
        Server {
            also: vec!["-oProxyCommand=calc".into()],
            ..server("x3", "", "dev@10.0.0.7")
        },
    ];
    merge(&mut b, &mut bad, B, 3000);
    assert_eq!(listed(&b), [("机房", "dev@10.0.0.9")]);
}

#[test]
fn 名单和远程页分开_一类里混不进另一类() {
    let mut a = Store::default();
    let ops = [
        Op::AddServer {
            server: server("s1", "机房", "dev@10.0.0.9"),
        },
        Op::PutHost {
            host: host("h1", "web", "web.lan"),
        },
        Op::RemoveServer { id: "s1".into() },
        Op::RemoveHost { id: "h1".into() },
    ];
    local(&mut a, A, 1000, &ops[..2]);
    local(&mut a, A, 2000, &ops[2..]);
    let all = shared(&mut a, A, 3000);
    let keys = |class| -> Vec<String> { all.clone().only(class).gone.into_keys().collect() };
    assert_eq!(keys(Class::Hosts), ["m:s1"]);
    assert_eq!(keys(Class::Ssh), ["h:h1"]);
}

#[test]
fn 名单_三台随便改随便传_最后都一样() {
    let ids = [A, B, C];
    // 固定的伪随机：每次跑都一样
    let mut seed = 7u64;
    let mut roll = move |n: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    for round in 0..60 {
        let mut all = [Store::default(), Store::default(), Store::default()];
        let mut wall = 1000;
        for (store, me) in all.iter_mut().zip(ids) {
            enter(store, me, wall);
            wall += 1;
        }
        for step in 0..40 {
            wall += 10;
            let (at, to) = (roll(3), roll(3));
            let me = ids[at];
            let count = all[at].servers.len();
            match roll(6) {
                0 => {
                    let one = server(&format!("n{round}-{step}"), "", &format!("dev@h{step}"));
                    local(&mut all[at], me, wall, &[Op::AddServer { server: one }]);
                }
                1 if count > 0 => {
                    let mut one = all[at].servers[roll(count)].clone();
                    one.name = format!("名{step}");
                    local(&mut all[at], me, wall, &[Op::SetServer { server: one }]);
                }
                2 if count > 0 => {
                    let one = all[at].servers[roll(count)].clone();
                    if one.machine.is_none() {
                        met(&mut all[at], me, wall, &one.id, ids[to]);
                    }
                }
                3 if count > 1 => {
                    let one = all[at].servers[roll(count)].clone();
                    if one.machine.is_none() {
                        local(&mut all[at], me, wall, &[Op::RemoveServer { id: one.id }]);
                    }
                }
                _ if at != to => {
                    let mut from = all[to].clone();
                    pull(&mut all[at], me, &mut from, ids[to], wall);
                    all[to] = from;
                }
                _ => {}
            }
        }
        for _ in 0..4 {
            for (at, to) in [(0, 1), (1, 2), (2, 0), (1, 0), (2, 1), (0, 2)] {
                wall += 1;
                let mut from = all[to].clone();
                pull(&mut all[at], ids[at], &mut from, ids[to], wall);
                all[to] = from;
            }
        }
        // 并给了别的机器的，自己再登记，再传一圈
        for (store, me) in all.iter_mut().zip(ids) {
            wall += 1;
            let before = store.clone();
            if enroll(store, me) {
                stamp(&before, store, me, wall);
            }
        }
        for _ in 0..3 {
            for (at, to) in [(0, 1), (1, 2), (2, 0), (1, 0), (2, 1), (0, 2)] {
                wall += 1;
                let mut from = all[to].clone();
                pull(&mut all[at], ids[at], &mut from, ids[to], wall);
                all[to] = from;
            }
        }
        let digs: Vec<String> = (all.iter_mut().zip(ids))
            .map(|(one, me)| dig(one, me))
            .collect();
        assert!(
            digs[0] == digs[1] && digs[1] == digs[2],
            "第 {round} 轮不一样"
        );
        // 三台自己都在，一台一条
        for me in ids {
            let own = all[0]
                .servers
                .iter()
                .filter(|one| one.machine.as_deref() == Some(me));
            assert_eq!(own.count(), 1, "第 {round} 轮");
        }
    }
}

#[test]
fn 名单_同一个地址在两个网络里是两台机器_不并成一台() {
    // 家里和公司都有 192.168.1.5：a、b 各在一边，都没连过它时先同步到一起
    let (mut a, mut b) = (Store::default(), Store::default());
    let (home, work) = (B.replace('b', "d"), B.replace('b', "e"));
    let add = Op::AddServer {
        server: server("s1", "", "dev@192.168.1.5"),
    };
    local(&mut a, A, 1000, &[add]);
    swap(&mut a, A, &mut b, B, 1000);
    met(&mut a, A, 2000, "s1", &home);
    met(&mut b, B, 3000, "s1", &work);
    // 两台机器自己登记的，各自先传到了一边
    for (to, me, id, wall) in [(&mut a, A, &home, 4000), (&mut b, B, &work, 4001)] {
        let mut own = Store::default();
        enter(&mut own, id, wall);
        pull(to, me, &mut own, id, wall);
    }
    for wall in [5000, 5001, 5002] {
        swap(&mut a, A, &mut b, B, wall);
    }
    assert_eq!(dig(&mut a, A), dig(&mut b, B));
    // 归先认下的那台；公司那台看到名单里没有自己，再登记一条
    assert_eq!(a.servers.len(), 1);
    assert_eq!(a.servers[0].machine.as_deref(), Some(home.as_str()));
    let mut own = Store::default();
    pull(&mut own, &work, &mut a, A, 6000);
    enter(&mut own, &work, 6001);
    for wall in [7000, 7001, 7002] {
        swap(&mut a, A, &mut own, &work, wall);
        swap(&mut a, A, &mut b, B, wall);
    }
    assert_eq!(dig(&mut a, A), dig(&mut b, B));
    let mut ids: Vec<&str> = (a.servers.iter())
        .filter_map(|one| one.machine.as_deref())
        .collect();
    ids.sort();
    assert_eq!(ids, [home.as_str(), work.as_str()]);
    // 认下的不变
    let op = Op::SeenServer {
        id: "s1".into(),
        machine: work.clone(),
        codes: Vec::new(),
    };
    assert!(!a.apply(&[op], false).unwrap());
}

/// 没有登录权的主机删别人的登记不算：只有那台确实移除了才删。还不知道是哪台机器的照删。
#[test]
fn 名单_删主机_移除了的才算() {
    let mut a = Store::default();
    let ops = ["s1", "s2"].map(|id| Op::AddServer {
        server: server(id, id, &format!("dev@{id}")),
    });
    local(&mut a, A, 1000, &ops);
    met(&mut a, A, 1001, "s1", C);
    let mut b = Store::default();
    pull(&mut b, B, &mut a, A, 1002);
    let drop = ["s1", "s2"].map(|id| Op::RemoveServer { id: id.into() });
    local(&mut b, B, 2000, &drop);
    let ids =
        |store: &Store| -> Vec<String> { store.servers.iter().map(|one| one.id.clone()).collect() };
    let take = |a: &mut Store, removed: &[&str]| {
        let mut theirs = shared(&mut b.clone(), B, 3000);
        let removed: BTreeSet<String> = removed.iter().map(|one| one.to_string()).collect();
        keep_listed(a, &mut theirs, &removed);
        merge(a, &mut theirs, A, 3000);
        ids(a)
    };
    assert_eq!(take(&mut a.clone(), &[]), ["s1"]);
    assert!(take(&mut a.clone(), &[C]).is_empty());
    // 移除：登记删掉，别的不动；没有的不算改
    let before = a.clone();
    let out = BTreeMap::from([(C.to_string(), String::new())]);
    assert!(expel(&mut a, &out, A) && !expel(&mut a, &out, A));
    stamp(&before, &mut a, A, 4000);
    assert_eq!(ids(&a), ["s2"]);
    assert!(a.replica.gone.contains_key("m:s1"));
}

#[test]
fn 名单_重装了系统_新的接替旧的() {
    const NEW: &str = "dddddddddddddddddddddddddddddddd";
    let mut a = Store::default();
    let mut old = server("s1", "工作站", "dev@old");
    (old.start_dir, old.manual_connect) = (Some("/srv".into()), true);
    let ops = [
        Op::AddServer { server: old },
        Op::AddServer {
            server: Server {
                jump: Some("s1".into()),
                ..server("s2", "内网", "dev@inner")
            },
        },
    ];
    local(&mut a, A, 1000, &ops);
    met(&mut a, A, 1001, "s1", C);
    a.workspaces.push(Workspace {
        name: "默认".into(),
        repos: vec![RepoRef {
            server: Some("s1".into()),
            path: "/srv/shop".into(),
        }],
        ..Workspace::default()
    });
    let removed = BTreeMap::from([(C.to_string(), NEW.to_string())]);
    // 新的那台的登记还没传过来：不删旧的
    assert!(waits(&a, &removed, C) && !expel(&mut a, &removed, A));
    let add = [Op::AddServer {
        server: server("s3", "", "dev@new"),
    }];
    local(&mut a, A, 2000, &add);
    met(&mut a, A, 2001, "s3", NEW);
    succeed(&mut a, "s1", "s3");
    assert!(expel(&mut a, &removed, A));
    let new = a.server("s3").unwrap();
    assert_eq!(
        (new.name.as_str(), new.destination.as_str()),
        ("工作站", "dev@new")
    );
    assert_eq!(new.start_dir.as_deref(), Some("/srv"));
    assert!(new.manual_connect && a.server("s1").is_none());
    assert_eq!(a.server("s2").unwrap().jump.as_deref(), Some("s3"));
    assert_eq!(a.workspaces[0].repos[0].server.as_deref(), Some("s3"));
    // 就是本机重装了：它的仓库成了本机的
    let mut own = Store::default();
    local(
        &mut own,
        NEW,
        1000,
        &[Op::AddServer {
            server: server("s1", "工作站", "dev@old"),
        }],
    );
    met(&mut own, NEW, 1001, "s1", C);
    enroll(&mut own, NEW);
    own.workspaces = a.workspaces.clone();
    own.workspaces[0].repos[0].server = Some("s1".into());
    assert!(expel(&mut own, &removed, NEW));
    assert_eq!(own.workspaces[0].repos[0].server, None);
}
