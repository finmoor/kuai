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
    let mut store = Store {
        servers: vec![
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
        ],
        ..Default::default()
    };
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

#[test]
fn 密钥连同私钥过去_重复的并起来_删了各台都删() {
    use crate::sshx::vault;
    let dir = TempDir::new();
    let (a, b) = (machine(&dir, "a"), machine(&dir, "b"));
    crate::sshx::keys::generate(&dir.0, "id_k", "ed25519", "").unwrap();
    let private = std::fs::read_to_string(dir.0.join("id_k")).unwrap();
    let add = |shared: &Shared, name: &str| {
        let store = shared.workspaces.get();
        let (ops, key) =
            vault::add(&shared.ssh_keys(), &store, name, private.as_bytes(), "").unwrap();
        shared.workspaces.apply(&ops).unwrap();
        key
    };
    // 两台各自导入了同一把：交换后按指纹并成先导入的那一把
    let first = add(&a, "work");
    let second = add(&b, "work-copy");
    assert_ne!(first.id, second.id);
    sync(&a, &b);
    for shared in [&a, &b] {
        let keys = shared.workspaces.get().keys;
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].id, first.id);
        assert_eq!(
            vault::read(&shared.ssh_keys(), &first.id).as_deref(),
            Some(private.as_str())
        );
        assert!(vault::read(&shared.ssh_keys(), &second.id).is_none());
    }
    // 私钥不算在密码里
    assert_eq!(a.replica.status(&a).secrets, 0);

    // 只在 a 上的一把：私钥跟着过去
    crate::sshx::keys::generate(&dir.0, "id_other", "ed25519", "").unwrap();
    let other = std::fs::read_to_string(dir.0.join("id_other")).unwrap();
    let (ops, key) = vault::add(
        &a.ssh_keys(),
        &a.workspaces.get(),
        "other",
        other.as_bytes(),
        "",
    )
    .unwrap();
    a.workspaces.apply(&ops).unwrap();
    sync(&a, &b);
    assert_eq!(
        vault::read(&b.ssh_keys(), &key.id).as_deref(),
        Some(other.as_str())
    );

    // b 上删掉：a 的列表和私钥文件跟着删
    b.workspaces
        .apply(&[Op::RemoveKey { id: key.id.clone() }])
        .unwrap();
    vault::remove(&b.ssh_keys(), &key.id);
    sync(&a, &b);
    assert!(a.workspaces.get().key(&key.id).is_none());
    assert!(vault::read(&a.ssh_keys(), &key.id).is_none());
}

/// 关掉的主机，登录过去的那台说它又打开了不算数；能登录这台的说的才算。
#[test]
fn 关掉的同步_登录过去的主机打不开() {
    let dir = TempDir::new();
    let (a, b) = (machine(&dir, "a"), machine(&dir, "b"));
    let off = |shared: &Shared, machine: &str| {
        (shared.workspaces.get().replica.members.get(machine)).is_some_and(|member| member.off)
    };
    let switch = |shared: &Shared, off: bool| {
        let op = Op::SetSyncOff {
            machine: "坏的".into(),
            off,
        };
        shared.workspaces.apply(&[op]).unwrap();
    };
    switch(&a, true);
    sync(&a, &b);
    assert!(off(&b, "坏的"));

    std::thread::sleep(Duration::from_millis(5));
    switch(&b, false);
    sync(&a, &b);
    assert!(off(&a, "坏的") && !off(&b, "坏的"));
    sync(&b, &a);
    assert!(!off(&a, "坏的"));
}

/// 刚加的、改过地址的主机，连上了才知道是哪台：是关了同步的就不交换，换了标识也一样。
#[test]
fn 连上了才知道是哪台的_关了同步的不交换() {
    let dir = TempDir::new();
    let a = machine(&dir, "a");
    let server = |id: &str, destination: &str| Server {
        id: id.into(),
        name: id.into(),
        destination: destination.into(),
        ..Default::default()
    };
    let switch = |machine: &str, off: bool| Op::SetSyncOff {
        machine: machine.into(),
        off,
    };
    let apply = |ops: &[Op]| drop(a.workspaces.apply(ops).unwrap());
    let now = || a.workspaces.get().server("s1").unwrap().clone();
    let add = |id: &str, destination: &str| Op::AddServer {
        server: server(id, destination),
    };
    apply(&[add("s1", "root@10.0.0.1"), add("s2", "root@10.0.0.2")]);
    assert!(is_peer(&a, &server("s2", "root@10.0.0.2"), "m9").unwrap());
    apply(&[switch("m1", true)]);
    assert!(!is_peer(&a, &now(), "m1").unwrap());
    assert_eq!(now().machine.as_deref(), Some("m1"));
    apply(&[Op::SetServer {
        server: server("s1", "root@10.0.0.7"),
    }]);
    // 说自己是另一台没关的；换成没见过的
    assert!(!is_peer(&a, &now(), "m9").unwrap());
    assert!(!is_peer(&a, &now(), "m2").unwrap());
    assert_eq!(now().machine.as_deref(), Some("m2"));
    apply(&[switch("m2", false)]);
    assert!(is_peer(&a, &now(), "m2").unwrap());
}

/// 对方（被人控制的服务器）列几把编号指到别处的密钥：写一个、删一个、读一个，这台的文件都不动。
#[test]
fn 对方给的密钥编号指到别处_不碰外面的文件() {
    use fr_core::replica::{Secret, Stamp};
    use fr_core::store::Key;
    let dir = TempDir::new();
    let (a, b) = (machine(&dir, "a"), machine(&dir, "b"));
    let home = dir.0.join("a");
    for name in ["改.txt", "删.txt", "读.txt"] {
        std::fs::write(home.join(name), "原来的").unwrap();
    }
    std::fs::create_dir_all(a.ssh_keys()).unwrap();
    let sent = std::cell::RefCell::new(Vec::new());
    exchange_with(&a, |ask| {
        if let Some(state) = &ask.state {
            sent.borrow_mut().extend(state.secrets.clone());
        }
        let mut part = mine(&b)?;
        let at = |at: u64| Stamp { at, by: "b".into() };
        for (name, value) in [
            ("新.bat", Some("坏的")),
            ("改.txt", Some("坏的")),
            ("删.txt", None),
        ] {
            for id in [
                format!("../{name}"),
                home.join(name).to_string_lossy().into(),
            ] {
                if value.is_some() {
                    part.keys.push(Key {
                        id: id.clone(),
                        ..Key::default()
                    });
                }
                let secret = Secret {
                    value: value.map(str::to_string),
                    binding: "key".into(),
                    at: at(now_ms() + 1000),
                };
                part.secrets.insert(format!("k:{id}"), secret);
            }
        }
        part.keys.push(Key {
            id: "../读.txt".into(),
            ..Key::default()
        });
        Ok(SyncReply {
            digest: "对方的".into(),
            members: part.members.clone(),
            state: Some(part),
        })
    })
    .unwrap();
    assert!(!home.join("新.bat").exists());
    for name in ["改.txt", "删.txt", "读.txt"] {
        let now = std::fs::read_to_string(home.join(name)).unwrap_or_default();
        assert_eq!(now, "原来的", "{name}");
    }
    assert!(a.workspaces.get().keys.is_empty());
    let sent = sent.into_inner();
    assert!(sent.iter().all(|(_, one)| one.value.is_none()), "{sent:?}");
}
