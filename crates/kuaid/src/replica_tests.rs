use super::*;
use crate::files::tests::TempDir;
use crate::term::tests::fake_registry;
use crate::workspaces::Workspaces;
use fr_core::store::{Host, Op};

/// 一台主机的常驻进程（状态放在 `dir` 下自己的目录里，机器标识各不相同）。
fn machine(dir: &TempDir, name: &str) -> Arc<Shared> {
    let home = dir.0.join(name);
    std::fs::create_dir_all(&home).unwrap();
    let (terms, _) = fake_registry();
    Shared::with_dirs(
        terms,
        None,
        "1.0.0-abc".into(),
        home.clone(),
        Workspaces::new(home.join("workspaces.json")),
    )
}

/// `from` 发起，和 `to` 交换一次（不经链路，直接调它的 `answer`）。
fn sync(from: &Shared, to: &Shared) {
    exchange_with(from, |ask| answer(to, ask.clone())).unwrap();
}

fn host(id: &str, name: &str, destination: &str) -> Host {
    Host {
        id: id.into(),
        name: name.into(),
        destination: destination.into(),
        password_auth: true,
        ..Default::default()
    }
}

fn names(shared: &Shared) -> Vec<String> {
    let mut names: Vec<String> = (shared.workspaces.get().hosts.into_iter())
        .map(|host| host.name)
        .collect();
    names.sort();
    names
}

fn password(shared: &Shared, id: &str) -> Option<String> {
    let store = shared.workspaces.get();
    crate::sshx::secrets::load(&shared.ssh_secrets(), &store).remove(id)
}

#[test]
fn 两台交换_主机和密码都过去_删了也跟着删() {
    let dir = TempDir::new();
    let (a, b) = (machine(&dir, "a"), machine(&dir, "b"));
    assert_ne!(a.workspaces.machine(), b.workspaces.machine());
    a.workspaces
        .apply(&[Op::PutHost {
            host: host("h1", "web", "deploy@10.0.0.1"),
        }])
        .unwrap();
    let store = a.workspaces.get();
    crate::sshx::secrets::set(&a.ssh_secrets(), &store, "h1", Some("pw")).unwrap();

    sync(&a, &b);
    assert_eq!(names(&b), ["web"]);
    assert_eq!(password(&b, "h1").as_deref(), Some("pw"));
    let (sa, sb) = (a.replica.status(&a), b.replica.status(&b));
    assert_eq!(sa.digest, sb.digest);
    // 各自记下了对方
    touch_me(&a).unwrap();
    touch_me(&b).unwrap();
    sync(&a, &b);
    let members = a.workspaces.get().replica.members;
    assert!(members.contains_key(b.workspaces.machine()));
    assert_eq!(
        members[a.workspaces.machine()].digest,
        members[b.workspaces.machine()].digest
    );

    // b 上改密码、删主机，a 发起的下一次交换照样拿到
    let store = b.workspaces.get();
    crate::sshx::secrets::set(&b.ssh_secrets(), &store, "h1", Some("pw2")).unwrap();
    sync(&a, &b);
    assert_eq!(password(&a, "h1").as_deref(), Some("pw2"));
    b.workspaces
        .apply(&[Op::RemoveHost { id: "h1".into() }])
        .unwrap();
    sync(&a, &b);
    assert!(names(&a).is_empty());
    assert_eq!(password(&a, "h1"), None);
}

#[test]
fn 各台原来各存一份_第一次交换把重复的并起来() {
    let dir = TempDir::new();
    let (a, b) = (machine(&dir, "a"), machine(&dir, "b"));
    // 升级前写下的状态文件：没有时间戳
    let legacy = |shared: &Shared, hosts: Vec<Host>| {
        let store = Store {
            hosts,
            ..Default::default()
        };
        fr_core::store::save(shared.workspaces.path(), &store).unwrap();
    };
    legacy(
        &a,
        vec![
            host("h1", "web", "deploy@10.0.0.1"),
            host("h2", "db", "10.0.0.2"),
        ],
    );
    legacy(
        &b,
        vec![
            host("h7", "web-01", "deploy@10.0.0.1"),
            host("h8", "nas", "10.0.0.8"),
        ],
    );
    let store = b.workspaces.get();
    crate::sshx::secrets::set(&b.ssh_secrets(), &store, "h7", Some("pw")).unwrap();

    sync(&a, &b);
    assert_eq!(names(&a).len(), 3);
    assert_eq!(names(&a), names(&b));
    // 并掉的那台的密码挪到留下的那台
    let kept = (a.workspaces.get().hosts.into_iter())
        .find(|host| host.destination == "deploy@10.0.0.1")
        .unwrap();
    assert_eq!(password(&a, &kept.id).as_deref(), Some("pw"));
    assert_eq!(password(&b, &kept.id).as_deref(), Some("pw"));
}

#[test]
fn 经中间那台转达() {
    let dir = TempDir::new();
    let (a, b, c) = (machine(&dir, "a"), machine(&dir, "b"), machine(&dir, "c"));
    a.workspaces
        .apply(&[Op::PutHost {
            host: host("h1", "web", "10.0.0.1"),
        }])
        .unwrap();
    // a、c 不直接相连：a 推给 b，c 从 b 拉
    sync(&a, &b);
    sync(&c, &b);
    assert_eq!(names(&c), ["web"]);
    assert_eq!(a.replica.status(&a).digest, c.replica.status(&c).digest);
}

#[test]
fn 名单里关了同步的不交换() {
    let mut store = Store::default();
    store.servers = vec![
        Server {
            id: "s1".into(),
            machine: Some("m1".into()),
            ..Default::default()
        },
        Server {
            id: "s2".into(),
            machine: Some("m2".into()),
            ..Default::default()
        },
        Server {
            id: "s3".into(),
            disabled: true,
            ..Default::default()
        },
        Server {
            id: "me".into(),
            machine: Some("m0".into()),
            ..Default::default()
        },
    ];
    let member = |off| Member {
        off,
        ..Default::default()
    };
    store.replica.members.insert("m2".into(), member(true));
    let ids = |store: &Store| -> Vec<String> {
        (peers_of(store, "m0").into_iter())
            .map(|server| server.id.clone())
            .collect()
    };
    assert_eq!(ids(&store), ["s1"]);
    // 本机关了：和谁都不交换
    store.replica.members.insert("m0".into(), member(true));
    assert!(ids(&store).is_empty());
}
