use super::*;
use fr_core::store::{Group, Host, Server};

fn server(id: &str, machine: &str, name: &str) -> Server {
    Server {
        id: id.into(),
        name: name.into(),
        destination: format!("{name}.lan"),
        machine: Some(machine.into()),
        ..Server::default()
    }
}

fn store() -> Store {
    Store {
        servers: vec![
            server("s1", "m-atlas", "atlas"),
            server("s2", "m-devops", "devops"),
            server("s3", "m-me", "me"),
            Server {
                disabled: true,
                ..server("s4", "m-off", "off")
            },
        ],
        groups: vec![Group {
            id: "g".into(),
            name: "乙公司".into(),
            route: Some("m-atlas".into()),
            ..Group::default()
        }],
        hosts: vec![
            Host {
                id: "h1".into(),
                destination: "10.0.0.1".into(),
                ..Host::default()
            },
            Host {
                id: "h2".into(),
                destination: "10.0.0.2".into(),
                group: Some("g".into()),
                ..Host::default()
            },
        ],
        ..Store::default()
    }
}

fn names(steps: &[Planned]) -> Vec<(String, u64)> {
    (steps.iter())
        .map(|step| {
            let name = step
                .via
                .as_ref()
                .map_or("直连".to_string(), |peer| peer.name.clone());
            (name, step.wait)
        })
        .collect()
}

#[test]
fn 自动的先直连_再经连着的_上次连通的排前面_不经自己和停用的() {
    let mut store = store();
    let none = |_: &str| false;
    let steps = plan(&store, "h1", "m-me", &none).unwrap();
    assert_eq!(
        names(&steps),
        [
            ("直连".into(), 3000),
            ("atlas".into(), 5000),
            ("devops".into(), 5000)
        ]
    );
    // 上次经 devops 连通：排在 atlas 前面；连着的又排在没连着的前面
    let ok = RouteTry {
        at: 1,
        ok: true,
        ..RouteTry::default()
    };
    let tried = Op::RouteTried {
        host: "h1".into(),
        origin: "m-me".into(),
        via: "m-devops".into(),
        tried: ok,
    };
    store.apply(&[tried], false).unwrap();
    let steps = plan(&store, "h1", "m-me", &none).unwrap();
    assert_eq!(steps[1].via.as_ref().unwrap().name, "devops");
    let atlas_up = |server: &str| server == "s1";
    let steps = plan(&store, "h1", "m-me", &atlas_up).unwrap();
    assert_eq!(steps[1].via.as_ref().unwrap().name, "atlas");
    assert_eq!(steps[2].via.as_ref().unwrap().name, "devops");
}

#[test]
fn 固定的只试那一条_分组固定的沿用_固定经自己就是直连() {
    let store = store();
    let none = |_: &str| false;
    // 分组固定经 atlas
    assert_eq!(
        names(&plan(&store, "h2", "m-me", &none).unwrap()),
        [("atlas".into(), 10_000)]
    );
    // 在 atlas 上发起：就是直连
    assert_eq!(
        names(&plan(&store, "h2", "m-atlas", &none).unwrap()),
        [("直连".into(), 10_000)]
    );
    // 主机自己固定直连
    let mut pinned = store.clone();
    pinned.hosts[1].route = Some(DIRECT.into());
    assert_eq!(
        names(&plan(&pinned, "h2", "m-me", &none).unwrap()),
        [("直连".into(), 10_000)]
    );
    // 固定经的那台不在名单里：报错
    let why = |store: &Store| {
        let err = plan(store, "h2", "m-me", &none).unwrap_err();
        format!("{err:#}")
    };
    pinned.hosts[1].route = Some("m-gone".into());
    assert_eq!(why(&pinned), tr("固定的路径经过的主机不在名单里"));
    // 在名单里、眼下用不了的：说是哪台、为什么
    pinned.hosts[1].route = Some("m-atlas".into());
    let atlas = |change: fn(&mut Server)| {
        let mut store = pinned.clone();
        (store.servers.iter_mut())
            .filter(|server| server.machine.as_deref() == Some("m-atlas"))
            .for_each(change);
        why(&store)
    };
    let off = atlas(|server| server.disabled = true);
    assert_eq!(
        off,
        tf!("固定的路径经过的主机「{name}」已停用", name = "atlas")
    );
    let away = atlas(|server| server.manual_connect = true);
    assert_eq!(
        away,
        tf!("固定的路径经过的主机「{name}」未连接", name = "atlas")
    );
}

/// 听着的一个端口：连上来的先写一句（同 sshd），`said` 是空的只收不说。
fn listening(said: &'static [u8]) -> std::net::SocketAddr {
    use std::io::Write as _;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let mut open = Vec::new();
        for mut stream in listener.incoming().flatten() {
            let _ = stream.write_all(said);
            open.push(stream);
        }
    });
    addr
}

/// 连上了却不说话的不算通（代理软件的虚拟网卡替到不了的地址答应了）：接着试下一个；只有它时说明白。
#[test]
fn 连上了不开口的不算通() {
    let (mute, good) = (listening(b""), listening(b"SSH-2.0-x\r\n"));
    let start = Instant::now();
    let stream = first_of(vec![mute, good], Duration::from_secs(5), true).unwrap();
    assert_eq!(stream.peer_addr().unwrap(), good);
    assert!(start.elapsed() < Duration::from_secs(3));
    // 它写的那句还在，一个字节没少
    let mut said = [0; 11];
    std::io::Read::read_exact(&mut { stream }, &mut said).unwrap();
    assert_eq!(&said, b"SSH-2.0-x\r\n");
    // 别的服务（端口转发到的）不一定先开口：连上就算
    assert!(first_of(vec![mute], Duration::from_secs(5), false).is_ok());
    let err = first_of(vec![mute], Duration::from_millis(300), true).unwrap_err();
    assert_eq!(
        said_of(&err).as_deref(),
        Some(tr("已连接，但 SSH 服务未响应"))
    );
}

/// 几个地址里头一个不回应：不等它用完时限，后面能通的照样连上。
#[test]
fn 头一个地址不回应的接着试下一个() {
    let good = listening(b"SSH-2.0-x\r\n");
    // 文档专用的地址，没有人回
    let hole: std::net::SocketAddr = "192.0.2.1:22".parse().unwrap();
    let wait = Duration::from_secs(5);
    let start = Instant::now();
    let stream = first_of(vec![hole, hole, good], wait, true).unwrap();
    assert_eq!(stream.peer_addr().unwrap(), good);
    assert!(start.elapsed() < Duration::from_secs(3));
    // 都不回应：到时间说没连上
    let short = Duration::from_millis(400);
    assert!(first_of(vec![hole], short, true).is_err());
    assert!(start.elapsed() < Duration::from_secs(4));
}

#[test]
fn 配置里自带跳板的不找路() {
    assert!(!proxied("hostname 10.0.0.1\nport 22\nproxycommand none\n"));
    assert!(proxied("hostname x\nproxyjump bastion\n"));
    assert!(proxied("proxycommand nc %h %p\n"));
}

#[test]
fn 连不上的说得清楚() {
    // 放掉的端口可能马上被并行的别的测试占去：连上了就换一个再试
    let err = (0..5)
        .find_map(|_| {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            drop(listener);
            // Windows 上连没在听的端口要重试两秒多才说被拒绝
            connect("127.0.0.1", port, 8000).err()
        })
        .expect("五个放掉的端口都有人在听");
    assert!(format!("{err:#}").contains(tr("连接被拒绝")), "{err:#}");
    let port = listening(b"SSH-2.0-x\r\n").port();
    assert!(connect("127.0.0.1", port, 2000).is_ok());
}
