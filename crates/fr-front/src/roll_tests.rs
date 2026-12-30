use super::*;
use fr_core::replica::SshState;

const ME: &str = "me";

fn server(id: &str, machine: &str, destination: &str) -> Server {
    Server {
        id: id.into(),
        name: id.into(),
        destination: destination.into(),
        machine: Some(machine.to_string()).filter(|machine| !machine.is_empty()),
        ..Server::default()
    }
}

/// 本机、一台能连接其他主机的笔记本、一台不能的服务器。
fn three() -> (Store, Status) {
    let mut store = Store {
        servers: vec![
            server("laptop", "m1", "dev@10.0.0.2"),
            server("server", "m2", "root@203.0.113.7"),
        ],
        own: Some(server("own", ME, "")),
        called: "台式机".into(),
        ..Store::default()
    };
    let member = |name: &str, addrs: &[&str]| Member {
        name: name.into(),
        user: "dev".into(),
        ssh: SshState {
            on: true,
            port: 22,
            keys: vec!["ssh-ed25519 AAAA".into()],
        },
        addrs: addrs.iter().map(|one| one.to_string()).collect(),
        ..Member::default()
    };
    let members = &mut store.replica.members;
    members.insert(ME.into(), member("台式机", &["10.0.0.1", "100.64.0.1"]));
    members.insert("m1".into(), member("笔记本", &["10.0.0.2", "100.64.0.2"]));
    let status = Status {
        me: ME.into(),
        passes: [
            (ME.to_string(), PassState::Login),
            ("m1".to_string(), PassState::Login),
            ("m2".to_string(), PassState::None),
        ]
        .into(),
        ..Status::default()
    };
    (store, status)
}

#[test]
fn 名单_能连的看得到请求_不能的只看得到自己() {
    let (store, mut status) = three();
    status.asks = vec!["m2".into()];
    let view = roll(&store, &status);
    assert!(view.listed && view.can && !view.asked);
    assert_eq!((view.others, view.able.clone()), (2, vec!["laptop".into()]));
    assert_eq!(view.asks[0].text, "server 请求连接其他主机");
    assert_eq!(view.ask, "向 laptop 发送请求");
    assert!(view.waiting.is_empty());
    status.waiting = vec!["m2".into()];
    assert!(roll(&store, &status).waiting.contains("管理员"));
    assert_eq!(view.own.addresses, ["10.0.0.1:22", "100.64.0.1:22"]);
    // 轮到自己不行：答复不了别人的
    status.passes.insert(ME.into(), PassState::None);
    status.asks.push(ME.into());
    let view = roll(&store, &status);
    assert!(!view.can && view.asked && view.asks.is_empty());
    assert!(row(&store, &status, "laptop").unwrap().fixed);
    // 自己没开 SSH：请求送不出去
    let mut shut = store.clone();
    shut.replica.members.get_mut(ME).unwrap().ssh.on = false;
    let view = roll(&shut, &status);
    assert!(!view.own.ssh && view.ask.contains("SSH"), "{}", view.ask);
    // 只有自己
    let alone = roll(&Store::default(), &Status::default());
    assert!(!alone.listed && alone.can && alone.own.ssh);
}

#[test]
fn 一台的开关_没连上过的看愿望_自报的地址不重复列() {
    let (mut store, mut status) = three();
    let laptop = row(&store, &status, "laptop").unwrap();
    assert!(laptop.on && laptop.shown && !laptop.fixed);
    assert_eq!(laptop.addresses, ["100.64.0.2"]);
    assert!(!row(&store, &status, "server").unwrap().on);
    store.servers.push(server("new", "", "dev@10.0.0.9"));
    assert!(!row(&store, &status, "new").unwrap().on);
    status.wishes = vec!["new".into()];
    assert!(row(&store, &status, "new").unwrap().on);
    assert_eq!(row(&store, &status, "none"), None);
}

#[test]
fn 本机的公网地址_填了改了清了_自报的不算() {
    let (mut store, status) = three();
    let save = |store: &mut Store, name: &str, typed: &str| {
        let ops = save_own(store, &status, name, typed).unwrap();
        for op in &ops {
            match op {
                Op::SetLabel { label } => store.called = label.clone(),
                Op::SetServer { server } => store.own = Some(server.clone()),
                _ => unreachable!(),
            }
        }
        ops.len()
    };
    // 别人加它时填的是它自己的地址
    store.own.as_mut().unwrap().destination = "dev@10.0.0.1".into();
    assert_eq!(roll(&store, &status).own.public, "");
    assert_eq!(save(&mut store, "台式机", ""), 0);
    assert_eq!(save(&mut store, "书房", "example.com:2222"), 2);
    let own = store.own.clone().unwrap();
    assert_eq!(address(&own.destination).with_port(), "example.com:2222");
    assert_eq!(Target::parse(&own.destination).user, "dev");
    assert_eq!(
        (own.also, own.name.as_str()),
        (vec!["dev@10.0.0.1".into()], "书房")
    );
    assert_eq!(roll(&store, &status).own.public, "example.com:2222");
    assert_eq!(save(&mut store, "书房", "example.com:2222"), 0);
    assert_eq!(save(&mut store, "书房", ""), 1);
    let own = store.own.clone().unwrap();
    assert_eq!(
        (own.destination.as_str(), own.also.len()),
        ("dev@10.0.0.1", 0)
    );
    for bad in ["-oProxyCommand=x", "a b", "user@"] {
        assert!(save_own(&store, &status, "书房", bad).is_err(), "{bad}");
    }
}

#[test]
fn 确认框_请求的按机器标识叫名字_离线的多一句() {
    let (store, status) = three();
    assert_eq!(
        act(&store, &status, "on", "m2", true).title,
        "允许 server 连接其他主机？"
    );
    let away = act(&store, &status, "remove", "laptop", false);
    assert!(away.danger && away.warn.contains("离线"));
    assert!(
        act(&store, &status, "remove", "laptop", true)
            .warn
            .is_empty()
    );
    assert!(act(&store, &status, "leave", "", true).danger);
}
