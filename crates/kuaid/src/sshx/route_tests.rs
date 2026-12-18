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
    pinned.hosts[1].route = Some("m-gone".into());
    assert!(plan(&pinned, "h2", "m-me", &none).is_err());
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
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    assert!(connect("127.0.0.1", port, 2000).is_ok());
}
