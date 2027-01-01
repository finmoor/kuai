use std::collections::BTreeMap;

use super::*;
use crate::files::tests::TempDir;
use crate::term::tests::fake_registry;
use crate::workspaces::Workspaces;
use fr_core::store::{Host, Op};

#[path = "replica/config_tests.rs"]
mod config_tests;
#[path = "replica/let_in_tests.rs"]
mod let_in_tests;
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

/// `from` 发起，和名单里的 `to` 交换一次（不经链路，直接调它的 `answer`）。
fn sync(from: &Shared, to: &Shared) {
    let machine = to.workspaces.machine();
    let server = listed(from, machine);
    exchange_with(from, &server, machine, |ask| answer(to, ask.clone())).unwrap();
}

/// 机器标识是 `machine` 的在 `shared` 的主机名单里的编号，没有就加上。
fn listed(shared: &Shared, machine: &str) -> String {
    let store = shared.workspaces.get();
    let mut servers = store.servers.into_iter();
    if let Some(one) = servers.find(|one| one.machine.as_deref() == Some(machine)) {
        return one.id;
    }
    let id = format!("s-{machine}");
    let server = Server {
        id: id.clone(),
        name: id.clone(),
        destination: format!("root@{machine}"),
        ..Default::default()
    };
    let seen = Op::SeenServer {
        id: id.clone(),
        machine: machine.into(),
        codes: Vec::new(),
    };
    (shared.workspaces.apply(&[Op::AddServer { server }, seen])).unwrap();
    id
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

/// 改了编号以后，开着的链路上记的还是接通那时的：听它交换时说的，不然两种写法来回改，一直在同步。
#[test]
fn 改了主机编号_交换时说现在的_名单就定下来() {
    let dir = TempDir::new();
    let (a, b) = (machine(&dir, "a"), machine(&dir, "b"));
    let codes = |shared: &Shared, of: &Shared| {
        let of = of.workspaces.machine();
        let servers = shared.workspaces.get().servers;
        let found = servers
            .into_iter()
            .find(|one| one.machine.as_deref() == Some(of));
        found.map(|one| one.codes).unwrap_or_default()
    };
    sync(&a, &b);
    let first = b.workspaces.codes();
    assert_eq!(codes(&a, &b), first);

    let code = "desk".to_string();
    b.workspaces.apply(&[Op::SetCode { code }]).unwrap();
    sync(&a, &b);
    assert_eq!(codes(&a, &b), ["desk", &first[0]]);
    // 对方来交换的也记
    let code = "den".to_string();
    a.workspaces.apply(&[Op::SetCode { code }]).unwrap();
    listed(&b, a.workspaces.machine());
    sync(&a, &b);
    assert_eq!(codes(&b, &a)[0], "den");

    sync(&a, &b);
    let digests = |shared: &Shared| digests_of(shared);
    let was = (digests(&a), digests(&b));
    for _ in 0..3 {
        sync(&a, &b);
        sync(&b, &a);
    }
    assert!(was == (digests(&a), digests(&b)));
    assert_eq!(was.0, was.1);
}

/// 命令行、网页删主机：密码由常驻进程整理掉，不留墓碑。对方还没收到删除，给来的密码不能又存回来。
#[test]
fn 发起的那台删了主机_密码不从别处回来() {
    let dir = TempDir::new();
    let (a, b) = (machine(&dir, "a"), machine(&dir, "b"));
    let put = |shared: &Shared, id: &str, destination: &str| {
        let host = host(id, id, destination);
        shared.workspaces.apply(&[Op::PutHost { host }]).unwrap();
    };
    let tidy = |shared: &Shared, id: &str| {
        let (path, store) = (shared.ssh_secrets(), shared.workspaces.get());
        crate::sshx::secrets::prune(&path, &store, &[id.to_string()])
    };
    let kept = |shared: &Shared| {
        let path = shared.ssh_secrets();
        let files = [path.clone(), path.with_file_name("ssh-secrets-meta.json")];
        files.map(|file| std::fs::read_to_string(file).unwrap_or_default())
    };
    for (id, destination) in [("h1", "deploy@10.0.0.1"), ("h2", "deploy@10.0.0.2")] {
        put(&a, id, destination);
        let store = a.workspaces.get();
        crate::sshx::secrets::set(&a.ssh_secrets(), &store, id, Some("pw")).unwrap();
    }
    sync(&a, &b);
    assert_eq!(password(&b, "h1").as_deref(), Some("pw"));

    a.workspaces
        .apply(&[Op::RemoveHost { id: "h1".into() }])
        .unwrap();
    assert_eq!(tidy(&a, "h1"), ["h1"]);
    // 改了地址的：原来的密码不再作数，也不回来
    put(&a, "h2", "deploy@10.0.0.9");
    assert_eq!(tidy(&a, "h2"), ["h2"]);
    sync(&a, &b);
    for shared in [&a, &b] {
        assert_eq!(names(shared), ["h2"]);
        for id in ["h1", "h2"] {
            assert!(!kept(shared).iter().any(|text| text.contains(id)), "{id}");
        }
    }
    assert_eq!(a.replica.status(&a).digests, b.replica.status(&b).digests);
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
    // c 自己也进了名单：a 下次从 b 那里知道
    sync(&a, &b);
    assert_eq!(a.replica.status(&a).digests, c.replica.status(&c).digests);
}

#[test]
fn 名单里哪几台要去连() {
    let store = Store {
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
    let ids: Vec<&str> = (peers_of(&store, "m0").into_iter())
        .map(|server| server.id.as_str())
        .collect();
    assert_eq!(ids, ["s1", "s2"]);
}

#[test]
fn 版本不一样的写明原因() {
    let server = Server::default();
    let mut state = State::default();
    state.tried(&server, Err(Outdated.into()), false, Instant::now());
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
    assert_eq!(ids(state.due(&peers, &[], |_| false, later(1))), ["a", "b"]);
    state.tried(&peers[0], failed(true), false, later(1));
    state.tried(&peers[1], failed(false), false, later(1));
    // 到了时刻、本机又改了：都只试连不上的那台
    assert_eq!(ids(state.due(&peers, &[], |_| false, later(2))), ["b"]);
    state.dirty = Some(later(3));
    assert_eq!(ids(state.due(&peers, &[], |_| false, later(4))), ["b"]);
    // 人连上了就接着同步；一直没人连的隔 6 小时试一次
    assert_eq!(
        ids(state.due(&peers, &["a".into()], |_| false, later(5))),
        ["a", "b"]
    );
    state.tried(&peers[1], Ok(()), false, later(5));
    assert_eq!(ids(state.due(&peers, &[], |_| false, later(300))), [""; 0]);
    assert_eq!(ids(state.due(&peers, &[], |_| false, later(362))), ["a"]);
    // 改了这台主机的设置
    state.tried(&peers[0], failed(true), false, later(362));
    peers[0].destination = "ops@a".into();
    assert_eq!(ids(state.due(&peers, &[], |_| false, later(363))), ["a"]);

    // 还没放行这台的：先等 15 秒，问过放行了的再去；被拒绝了接着试，不等 6 小时；放行了马上去
    let mut state = State::default();
    let soon = |secs: u64| now + Duration::from_secs(secs);
    state.dirty = Some(now);
    state.hold(&peers[0], now);
    assert_eq!(ids(state.due(&peers, &[], |_| false, soon(5))), ["b"]);
    state.tried(&peers[1], Ok(()), false, soon(5));
    assert_eq!(ids(state.due(&peers, &[], |_| false, soon(14))), [""; 0]);
    assert_eq!(ids(state.due(&peers, &[], |_| false, soon(15))), ["a"]);
    assert_eq!(ids(state.ask_first(&peers, &[])), ["b"]);
    state.tried(&peers[0], failed(true), true, soon(15));
    state.hold(&peers[0], soon(16));
    assert_eq!(ids(state.due(&peers, &[], |_| false, soon(74))), [""; 0]);
    assert_eq!(ids(state.due(&peers, &[], |_| false, soon(75))), ["a"]);

    // 连着的先来，不等连不上的那台超时
    let mut state = State::default();
    state.dirty = Some(now);
    let up = ["b".to_string()];
    assert_eq!(ids(state.due(&peers, &up, |_| false, soon(5))), ["b", "a"]);
    // 正在另外连的不算，这期间的改动照样先给连着的；连上了再轮到它
    state.peers.get_mut("a").unwrap().dialing = true;
    state.tried(&peers[1], Ok(()), false, soon(6));
    state.dirty = Some(soon(7));
    assert_eq!(ids(state.due(&peers, &up, |_| false, soon(10))), ["b"]);
    let peer = state.peers.get_mut("a").unwrap();
    (peer.dialing, peer.reached, peer.retry) = (false, true, Some(soon(11)));
    assert_eq!(ids(state.due(&peers, &[], |_| false, soon(11))), ["a"]);
    state.tried(&peers[0], Ok(()), false, soon(11));
    assert!(!state.peers["a"].reached);
}

/// `from` 说的，还没带内容。
fn said_by(from: &Shared) -> Exchange {
    Exchange {
        from: from.workspaces.machine().to_string(),
        roll: from.workspaces.get().replica.roll(),
        ..Exchange::default()
    }
}

/// 刚加的主机，连上了才知道是哪台。认下了不变：改了地址还是它，说自己是别的主机的不认。
#[test]
fn 连上了才知道是哪台的_认下了不变() {
    let dir = TempDir::new();
    let a = machine(&dir, "a");
    let server = |id: &str, destination: &str| Server {
        id: id.into(),
        name: id.into(),
        destination: destination.into(),
        ..Default::default()
    };
    let apply = |ops: &[Op]| drop(a.workspaces.apply(ops).unwrap());
    let now = || a.workspaces.get().server("s1").unwrap().clone();
    let add = |id: &str, destination: &str| Op::AddServer {
        server: server(id, destination),
    };
    apply(&[add("s1", "root@10.0.0.1"), add("s2", "root@10.0.0.2")]);
    seen(&a, &server("s2", "root@10.0.0.2"), "m9", &[]).unwrap();
    seen(&a, &now(), "m1", &[]).unwrap();
    apply(&[Op::SetServer {
        server: server("s1", "root@10.0.0.7"),
    }]);
    assert_eq!(now().machine.as_deref(), Some("m1"));
    // 说自己是名单里的另一台；换成没见过的
    assert!(seen(&a, &now(), "m9", &[]).is_err());
    assert_eq!(now().machine.as_deref(), Some("m1"));
    assert!(seen(&a, &now(), "m2", &[]).is_err());
    assert_eq!(now().machine.as_deref(), Some("m1"));
}

/// 名单里的主机：（是哪台，名称，地址），按标识排。
fn hosts_of(shared: &Shared) -> Vec<(String, String, String)> {
    let mut all: Vec<_> = (shared.workspaces.kept().servers.into_iter())
        .map(|one| (one.machine.unwrap_or_default(), one.name, one.destination))
        .collect();
    all.sort();
    all
}

/// 新机器只连一台，就看得到全部主机；自己也在里面，各台都看得到。登录方式、停用不传。
#[test]
fn 主机名单_新机器连一台就都有了_各台都看得到它() {
    let dir = TempDir::new();
    let [a, b, c] = ["a", "b", "c"].map(|name| machine(&dir, name));
    for one in [&a, &b, &c] {
        enroll(one);
    }
    // a 平时用着，加过 b
    sync(&a, &b);
    let kept = listed(&a, b.workspaces.machine());
    let mut mine = a.workspaces.get().server(&kept).unwrap().clone();
    (mine.name, mine.disabled, mine.password_auth) = ("机房".into(), true, true);
    (a.workspaces.apply(&[Op::SetServer { server: mine }])).unwrap();
    // c 是新机器，只连 a
    sync(&c, &a);
    sync(&c, &a);
    let all = hosts_of(&c);
    assert_eq!(all.len(), 3);
    assert_eq!(all, hosts_of(&a));
    let there = c.workspaces.get();
    let there = there.server(&kept).unwrap();
    assert_eq!(there.name, "机房");
    assert!(!there.disabled && !there.password_auth);
    let here = a.workspaces.get();
    let here = here.server(&kept).unwrap();
    assert!(
        here.disabled && here.password_auth,
        "编号没变，本机的设置还在"
    );
    // b 从 a 那里看到 c
    sync(&a, &b);
    assert_eq!(hosts_of(&b), all);
    // 一样了：再交换不改
    let rev = a.workspaces.get().version;
    sync(&a, &c);
    assert_eq!(hosts_of(&a), all);
    assert!(a.workspaces.get().version <= rev + 1);
}

/// 回答的不是连着的那台、说自己就是这台的、钟差得太多的，都不收。
#[test]
fn 回答的不是那台的不收() {
    let dir = TempDir::new();
    let (a, b) = (machine(&dir, "a"), machine(&dir, "b"));
    let other = exchange_with(&a, "s1", "m4", |_| Ok(said_by(&b)));
    assert!(other.is_err());
    // 登录这台来的：没报标识、说自己就是这台的
    for from in ["", a.workspaces.machine()] {
        let ask = Exchange {
            from: from.into(),
            ..said_by(&b)
        };
        assert!(answer(&a, ask).is_err());
    }
    // 钟差得太多
    let ask = Exchange {
        now: 1,
        ..said_by(&b)
    };
    assert!(answer(&a, ask).is_err());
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
    exchange_with(&a, "s1", b.workspaces.machine(), |ask| {
        if let Some(state) = &ask.ssh {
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
        Ok(Exchange {
            digests: [("ssh".to_string(), "对方的".to_string())].into(),
            ssh: Some(part),
            ..said_by(&b)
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

/// 三端看到的名单里没有自己：另放一格。没起名字的写它自己报的名称，改别的设置不把它当成起的名字。
/// 两台各自加过编号一样的主机：后加的改编号，存着的密码跟着它走。
#[test]
fn 主机名单_编号撞了的改编号_密码跟着() {
    let dir = TempDir::new();
    let (a, b) = (machine(&dir, "a"), machine(&dir, "b"));
    let server = |to: &str| Server {
        id: "s1".into(),
        name: to.into(),
        destination: format!("root@{to}"),
        ..Default::default()
    };
    for (shared, to) in [(&a, "one.test"), (&b, "two.test")] {
        let server = server(to);
        (shared.workspaces)
            .apply(&[Op::AddServer {
                server: server.clone(),
            }])
            .unwrap();
        shared.secrets.set(&server, to).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    sync(&a, &b);
    sync(&a, &b);
    for (shared, to) in [(&a, "one.test"), (&b, "two.test")] {
        let store = shared.workspaces.get();
        let servers = &store.servers;
        let one = servers.iter().find(|one| one.name == to).unwrap();
        assert_eq!(shared.secrets.get(one).as_deref(), Some(to), "{}", one.id);
    }
}

#[test]
fn 主机名单_给各端的样子_自己另放_没起名的写它报的() {
    let dir = TempDir::new();
    let [a, b] = ["a", "b"].map(|name| machine(&dir, name));
    let label = "笔记本".to_string();
    b.workspaces.apply(&[Op::SetLabel { label }]).unwrap();
    for one in [&a, &b] {
        enroll(one);
    }
    // b 去连 a：a 没有添加过 b，名单里照样有它
    sync(&b, &a);
    let shown = a.workspaces.get();
    let own = shown.own.as_ref().unwrap();
    assert_eq!(own.machine.as_deref(), Some(a.workspaces.machine()));
    let one = shown.servers[0].clone();
    assert_eq!((shown.servers.len(), one.name.as_str()), (1, "笔记本"));
    // 停用它：名称还是空着，b 改了名跟着变
    let off = Server {
        disabled: true,
        ..one
    };
    a.workspaces
        .apply(&[Op::SetServer { server: off }])
        .unwrap();
    let raw = a.workspaces.kept();
    let raw = raw.server(&shown.servers[0].id).unwrap().clone();
    assert!(raw.disabled && raw.name.is_empty());
    let label = "新笔记本".to_string();
    b.workspaces.apply(&[Op::SetLabel { label }]).unwrap();
    sync(&b, &a);
    assert_eq!(a.workspaces.get().servers[0].name, "新笔记本");
    // 真改了名的算
    let named = Server {
        name: "备用".into(),
        ..a.workspaces.get().servers[0].clone()
    };
    a.workspaces
        .apply(&[Op::SetServer { server: named }])
        .unwrap();
    sync(&a, &b);
    assert_eq!(b.workspaces.kept().own, None);
    // 名单只有一份：别处改的也是它的名字
    assert_eq!(b.workspaces.get().called, "备用");
    assert_eq!(b.workspaces.get().own.unwrap().name, "备用");
}

#[test]
fn 正在连的时候点立即同步_没连上马上再连一次() {
    let replica = Replicator::default();
    let dialing = |on: bool| {
        let peer = Peer {
            dialing: on,
            retry: Some(Instant::now()),
            ..Peer::default()
        };
        (replica.state.locked().peers).insert("dev".into(), peer);
    };
    dialing(true);
    assert!(!replica.state.locked().dialed("dev"), "没点过");
    dialing(true);
    replica.poke();
    assert!(replica.state.locked().dialed("dev"));
    assert!(!replica.state.locked().dialed("dev"), "只再连一次");
    dialing(false);
    replica.poke();
    assert!(!replica.state.locked().dialed("dev"), "没在连的照常排");
}
