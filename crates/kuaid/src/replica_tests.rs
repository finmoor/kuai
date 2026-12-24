use super::*;
use crate::files::tests::TempDir;
use crate::term::tests::fake_registry;
use crate::workspaces::Workspaces;
use fr_core::store::{Host, Op};

#[path = "replica/config_tests.rs"]
mod config_tests;
#[path = "replica/plugins_tests.rs"]
mod plugins_tests;
#[path = "replica/values_tests.rs"]
mod values_tests;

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
    assert_eq!(sa.digests, sb.digests);
    assert_eq!(sa.secrets["ssh"], 1);
    // 各自记下了对方
    touch_me(&a).unwrap();
    touch_me(&b).unwrap();
    sync(&a, &b);
    let members = a.workspaces.get().replica.members;
    assert!(members.contains_key(b.workspaces.machine()));
    assert_eq!(
        members[a.workspaces.machine()].digests,
        members[b.workspaces.machine()].digests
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
fn 插件连的主机和密码也过去_没装插件也行_一样的并起来() {
    use fr_core::store::Connect;
    let dir = TempDir::new();
    let (a, b) = (machine(&dir, "a"), machine(&dir, "b"));
    let plugged = |id: &str, name: &str, address: &str| Host {
        id: id.into(),
        name: name.into(),
        connect: Some(Connect {
            plugin: "telnet".into(),
            id: "telnet".into(),
            values: serde_json::from_value(serde_json::json!({ "host": address })).unwrap(),
            address: address.into(),
        }),
        ..Default::default()
    };
    let add = |shared: &Shared, host: Host| {
        let id = host.id.clone();
        shared.workspaces.apply(&[Op::PutHost { host }]).unwrap();
        let store = shared.workspaces.get();
        let secret = Some(r#"{"password":"pw"}"#);
        crate::sshx::secrets::set(&shared.ssh_secrets(), &store, &id, secret).unwrap();
    };
    add(&a, plugged("h1", "交换机", "10.0.0.5"));
    add(&b, plugged("h2", "另一个名字", "10.0.0.5"));
    add(&b, plugged("h3", "路由器", "10.0.0.6"));
    sync(&a, &b);
    assert_eq!(names(&a), names(&b));
    assert_eq!(names(&a).len(), 2);
    for shared in [&a, &b] {
        assert_eq!(
            password(shared, "h3").as_deref(),
            Some(r#"{"password":"pw"}"#)
        );
        let hosts = shared.workspaces.get().hosts;
        assert!(hosts.iter().all(|host| host.connect.is_some()));
    }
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
    assert_eq!(a.replica.status(&a).digests, c.replica.status(&c).digests);
}

#[test]
fn 名单里哪几台要去连() {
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
    let ids = |store: &Store| -> Vec<String> {
        (peers_of(store, "m0").into_iter())
            .filter(|server| shares(store, "m0", server))
            .map(|server| server.id.clone())
            .collect()
    };
    let set = |store: &mut Store, class, machine: &str, on| {
        let machine = machine.to_string();
        let op = Op::SetSync { class, machine, on };
        store.apply(&[op], false).unwrap();
    };
    assert_eq!(ids(&store), ["s1", "s2"]);
    // 对方有一类开着就要连，全关了才不连
    set(&mut store, Class::Ssh, "m2", false);
    assert_eq!(ids(&store), ["s1", "s2"]);
    for class in Class::ALL {
        set(&mut store, class, "m2", false);
    }
    assert_eq!(ids(&store), ["s1"]);
    // 两台开着的不是同一类
    set(&mut store, Class::Ssh, "m2", true);
    set(&mut store, Class::Ssh, "m0", false);
    assert_eq!(ids(&store), ["s1"]);
    // 这台都关了：和谁都不交换
    for class in Class::ALL {
        set(&mut store, class, "m0", false);
    }
    assert!(ids(&store).is_empty());
}

#[test]
fn 关了远程页的同步_哪边都不再收() {
    let dir = TempDir::new();
    let (a, b) = (machine(&dir, "a"), machine(&dir, "b"));
    let add = |shared: &Shared, id: &str| {
        let host = host(id, id, &format!("10.0.0.{}", &id[1..]));
        shared.workspaces.apply(&[Op::PutHost { host }]).unwrap();
    };
    let set = |shared: &Shared, on| {
        let machine = b.workspaces.machine().to_string();
        let class = Class::Ssh;
        let op = Op::SetSync { class, machine, on };
        shared.workspaces.apply(&[op]).unwrap();
    };
    set(&a, false);
    add(&a, "h1");
    add(&b, "h2");
    // 开关自己先传过去，两边的主机都不动
    sync(&a, &b);
    let me = b.workspaces.machine();
    assert!(!b.workspaces.get().replica.on(Class::Ssh, me));
    assert_eq!(
        (names(&a), names(&b)),
        (vec!["h1".into()], vec!["h2".into()])
    );
    assert!(!b.replica.status(&b).digests.contains_key("ssh"));
    // 在关着的那台上重新打开，也传得过来
    set(&b, true);
    sync(&a, &b);
    assert_eq!((names(&a).len(), names(&b).len()), (2, 2));
}

#[test]
fn 版本不一样的写明原因() {
    let server = Server::default();
    let mut state = State::default();
    state.tried(&server, Err(Outdated.into()), Instant::now());
    let peer = &state.peers[&server.id];
    assert!(peer.old && peer.error.is_some());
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
    assert_eq!(a.replica.status(&a).secrets["ssh"], 0);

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

#[test]
fn 登录被拒绝的不一直试() {
    use fr_core::protocol::{ApiError, ErrorCode, FailedAt};
    let server = |id: &str| Server {
        id: id.into(),
        ..Default::default()
    };
    let mut peers = [server("a"), server("b")];
    let ids = |due: Vec<Server>| -> Vec<String> { due.into_iter().map(|at| at.id).collect() };
    let failed = |denied: bool| {
        let mut err = ApiError::new(ErrorCode::Internal, "连不上");
        err.details = serde_json::to_value(DialFailure {
            at: FailedAt::Login,
            ssh: String::new(),
            reason: "连不上".into(),
            denied,
            unfetched: false,
        })
        .unwrap();
        Err(err.into())
    };
    let now = Instant::now();
    let later = |minutes: u64| now + Duration::from_secs(minutes * 60);
    let mut state = State {
        dirty: Some(now),
        ..Default::default()
    };
    assert_eq!(ids(state.due(&peers, &[], later(1))), ["a", "b"]);
    state.tried(&peers[0], failed(true), later(1));
    state.tried(&peers[1], failed(false), later(1));
    // 到了时刻、本机又改了：都只试连不上的那台
    assert_eq!(ids(state.due(&peers, &[], later(2))), ["b"]);
    state.dirty = Some(later(3));
    assert_eq!(ids(state.due(&peers, &[], later(4))), ["b"]);
    // 人连上了就接着同步；一直没人连的隔 6 小时试一次
    assert_eq!(ids(state.due(&peers, &["a".into()], later(5))), ["a", "b"]);
    state.tried(&peers[1], Ok(()), later(5));
    assert_eq!(ids(state.due(&peers, &[], later(300))), [""; 0]);
    assert_eq!(ids(state.due(&peers, &[], later(362))), ["a"]);
    // 改了这台主机的设置
    state.tried(&peers[0], failed(true), later(362));
    peers[0].destination = "ops@a".into();
    assert_eq!(ids(state.due(&peers, &[], later(363))), ["a"]);
}
