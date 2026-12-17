use std::collections::BTreeMap;

use super::{
    Batch, Candidate, GroupProps, ImportForward, ImportKey, add_groups, group_at, parse_electerm,
    plan, same_target, settle, target_of,
};
use crate::store::{Forward, ForwardKind, Group, Host, Key, Op, Snippet, Store};

fn path(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| name.to_string()).collect()
}

#[test]
fn 同一台按地址_端口_用户名认() {
    assert!(same_target("root@Example.com", "ssh://root@example.com:22"));
    assert!(same_target(
        "ssh://ops@198.51.100.5:2222",
        "ops@198.51.100.5:2222"
    ));
    assert!(!same_target("root@198.51.100.5", "ops@198.51.100.5"));
    assert!(!same_target(
        "root@198.51.100.5",
        "ssh://root@198.51.100.5:2222"
    ));
    assert_eq!(
        target_of(" 198.51.100.5 ", "ops", Some(2222)).as_deref(),
        Some("ssh://ops@198.51.100.5:2222")
    );
    assert_eq!(
        target_of("[2001:db8::1]", "", Some(22)).as_deref(),
        Some("2001:db8::1")
    );
    assert_eq!(target_of("a b", "", None), None);
    assert_eq!(target_of("", "root", None), None);
}

#[test]
fn 读_electerm_的书签() {
    let text = r#"{
      "bookmarkGroups": [
        {"id": "default", "title": "default", "bookmarkIds": ["b1"]},
        {"id": "g1", "title": "生产", "bookmarkIds": ["b2", "b3", "b5"]}
      ],
      "bookmarks": [
        {"id": "b1", "title": "web", "host": "203.0.113.7", "port": 22, "username": "deploy",
         "authType": "password", "password": " p w ", "description": "前端", "type": "ssh"},
        {"id": "b2", "host": "198.51.100.5", "port": "2222", "username": "ops",
         "authType": "privateKey", "privateKey": "-----BEGIN-----", "passphrase": "kp",
         "password": "unused", "startDirectory": "/srv",
         "connectionHoppings": [{"host": "203.0.113.7", "port": 22, "username": "deploy"}]},
        {"id": "b3", "title": "串口", "type": "serial", "path": "COM3"},
        {"id": "b4", "title": "没写地址", "host": " "},
        {"id": "b5", "title": "两级", "host": "192.0.2.9",
         "connectionHoppings": [{"host": "a"}, {"host": "b"}]}
      ]
    }"#;
    let batch = parse_electerm(text).unwrap();
    let items = &batch.items;
    assert_eq!((items.len(), batch.skipped), (3, 2));
    let web = &items[0];
    assert_eq!(
        (web.name.as_str(), web.destination.as_str()),
        ("web", "deploy@203.0.113.7")
    );
    assert!(web.password_auth && web.on && web.has_password);
    assert_eq!(web.password.as_deref(), Some(" p w "));
    assert_eq!(
        (web.groups.is_empty(), web.note.as_deref()),
        (true, Some("前端"))
    );
    // 没起名字的用地址；带端口的写成 ssh://；私钥登录的带私钥和口令；一级跳转记下跳的那台
    let db = &items[1];
    assert_eq!(db.name, "198.51.100.5");
    assert_eq!(db.destination, "ssh://ops@198.51.100.5:2222");
    assert!(!db.password_auth);
    assert_eq!(db.password.as_deref(), Some("kp"));
    let key = db.key.as_ref().unwrap();
    assert_eq!(
        (key.name.as_str(), key.private.as_deref()),
        ("198.51.100.5", Some("-----BEGIN-----\n"))
    );
    assert_eq!(db.groups, ["生产"]);
    assert_eq!(db.start_dir.as_deref(), Some("/srv"));
    assert_eq!(db.jump.as_deref(), Some("deploy@203.0.113.7"));
    // 多级跳转不认：记着跳板没了
    assert_eq!(
        (items[2].name.as_str(), items[2].jump.as_deref()),
        ("两级", None)
    );
    assert!(!items[2].password_auth && items[2].jump_lost && !db.jump_lost);
    // 只有书签的数组
    let list = parse_electerm(r#"[{"host": "a.example.com", "password": "x"}]"#).unwrap();
    assert!(list.items[0].password_auth && list.items[0].password.is_some());
    // 不是书签文件
    assert!(parse_electerm("{}").is_none());
    assert!(parse_electerm(r#"{"host": "a.example.com", "language": "en"}"#).is_none());
    assert!(parse_electerm(r#"[1, {"host": "a.example.com"}]"#).is_none());
    assert!(parse_electerm(r#"{"bookmarks": [{"name": "x"}]}"#).is_none());
    assert!(parse_electerm("not json").is_none());
    assert!(parse_electerm("").is_none());
}

#[test]
fn electerm_的多级分类_从顶层起各级的名称() {
    let text = r#"{
      "bookmarkGroups": [
        {"id": "default", "title": "default", "bookmarkIds": ["b1"], "bookmarkGroupIds": ["g9"]},
        {"id": "g1", "title": "客户", "bookmarkIds": [], "bookmarkGroupIds": ["g2"], "level": 1},
        {"id": "g2", "title": "甲公司", "bookmarkIds": ["b2"], "bookmarkGroupIds": ["g3"], "level": 2},
        {"id": "g3", "title": "生产", "bookmarkIds": ["b3"]},
        {"id": "g9", "title": "默认下面的", "bookmarkIds": ["b4"]},
        {"id": "g7", "title": "甲", "bookmarkIds": ["b5"], "bookmarkGroupIds": ["g8"]},
        {"id": "g8", "title": "乙", "bookmarkGroupIds": ["g7"]}
      ],
      "bookmarks": [
        {"id": "b1", "host": "192.0.2.1"}, {"id": "b2", "host": "192.0.2.2"},
        {"id": "b3", "host": "192.0.2.3"}, {"id": "b4", "host": "192.0.2.4"},
        {"id": "b5", "host": "192.0.2.5"}, {"id": "b6", "host": "192.0.2.6"}
      ]
    }"#;
    let batch = parse_electerm(text).unwrap();
    let groups: Vec<Vec<&str>> = (batch.items.iter())
        .map(|item| item.groups.iter().map(String::as_str).collect())
        .collect();
    // 默认的分类、没有分类的是未分组；默认分类下面的子分类算顶层
    assert_eq!(groups[0], Vec::<&str>::new());
    assert_eq!(groups[1], ["客户", "甲公司"]);
    assert_eq!(groups[2], ["客户", "甲公司", "生产"]);
    assert_eq!(groups[3], ["默认下面的"]);
    // 绕成圈的到重复处为止
    assert_eq!(groups[4], ["乙", "甲"]);
    assert_eq!(groups[5], Vec::<&str>::new());
}

#[test]
fn 已有的_跳板没了的认得出来_默认不勾() {
    let item = |name: &str, jump: Option<&str>| Candidate {
        name: name.into(),
        destination: format!("root@{name}"),
        jump: jump.map(str::to_string),
        key: Some(ImportKey {
            fingerprint: format!("SHA256:{name}"),
            ..ImportKey::default()
        }),
        on: true,
        ..Candidate::default()
    };
    let mut store = Store::default();
    store.hosts.push(Host {
        id: "h1".into(),
        destination: "ssh://root@bastion:22".into(),
        ..Host::default()
    });
    store.keys.push(Key {
        id: "k1".into(),
        fingerprint: "SHA256:c".into(),
        ..Key::default()
    });
    // 跳板在主机表里、在这一批里的照常；都不在的跳板没了
    let mut items = vec![
        item("a", Some("root@bastion")),
        item("b", Some("root@c")),
        item("c", None),
        item("d", Some("gone")),
        item("bastion", None),
    ];
    settle(&mut items, &store);
    let lost: Vec<bool> = items.iter().map(|item| item.jump_lost).collect();
    assert_eq!(lost, [false, false, false, true, false]);
    let on: Vec<bool> = items.iter().map(|item| item.on).collect();
    assert_eq!(on, [true, true, true, false, false]);
    assert_eq!(items[4].existing.as_deref(), Some("h1"));
    let known: Vec<bool> = (items.iter())
        .map(|item| item.key.as_ref().unwrap().known)
        .collect();
    assert_eq!(known, [false, false, true, false, false]);
}

#[test]
fn 导入的分组按路径逐级对_没有的新建() {
    let group = |id: &str, name: &str, parent: Option<&str>| Group {
        id: id.into(),
        name: name.into(),
        parent: parent.map(Into::into),
        ..Group::default()
    };
    let mut groups = vec![
        group("c", "客户", None),
        group("a", "甲公司", Some("c")),
        // 同名的顶层分组不算「客户 / 甲公司 / 生产」里的那一级
        group("p", "生产", None),
    ];
    let paths = [
        path(&["客户", "甲公司", "生产"]),
        path(&["客户", "乙公司"]),
        path(&[]),
        path(&["客户", "甲公司", "生产"]),
        path(&["实验室"]),
    ];
    let ids = (1..).map(|n| format!("n{n}"));
    let added = add_groups(&mut groups, &paths, ids);
    let shown: Vec<(&str, &str, Option<&str>)> = (added.iter())
        .map(|group| {
            (
                group.id.as_str(),
                group.name.as_str(),
                group.parent.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            ("n1", "生产", Some("a")),
            ("n2", "乙公司", Some("c")),
            ("n3", "实验室", None)
        ]
    );
    let at = |names: &[&str]| group_at(&groups, &path(names)).map(|group| group.id.clone());
    assert_eq!(at(&["客户", "甲公司", "生产"]).as_deref(), Some("n1"));
    assert_eq!(at(&["生产"]).as_deref(), Some("p"));
    assert_eq!(at(&[]), None);
    assert_eq!(at(&["客户", "丙公司"]), None);
}

#[test]
fn 导入的改动_分组_跳板机_密码() {
    let text = r#"{
      "bookmarkGroups": [{"id": "g1", "title": "生产", "bookmarkIds": ["b1", "b2"]}],
      "bookmarks": [
        {"id": "b1", "title": "跳板", "host": "198.51.100.1", "password": "pw"},
        {"id": "b2", "title": "数据库", "host": "198.51.100.2",
         "connectionHoppings": [{"host": "198.51.100.1"}]},
        {"id": "b3", "title": "已有的", "host": "198.51.100.3"}
      ]
    }"#;
    let mut batch = parse_electerm(text).unwrap();
    let mut store = Store::default();
    store.hosts.push(Host {
        id: "h1".into(),
        destination: "198.51.100.3".into(),
        ..Host::default()
    });
    settle(&mut batch.items, &store);
    assert!(batch.items[2].existing.is_some() && !batch.items[2].on);
    batch.items.retain(|item| item.on);
    let plan = plan(&store, &batch, &BTreeMap::new(), |_| false);
    let mut group = None;
    let mut hosts = Vec::new();
    for op in &plan.ops {
        match op {
            Op::PutGroup { group: made } => group = Some(made.clone()),
            Op::PutHost { host } => hosts.push(host.clone()),
            other => panic!("{other:?}"),
        }
    }
    let group = group.unwrap();
    assert_eq!(group.name, "生产");
    assert_eq!(hosts.len(), 2);
    assert!(
        hosts
            .iter()
            .all(|host| host.group.as_deref() == Some(group.id.as_str()))
    );
    // 跳板机对到这一批里的那台；密码另存
    assert_eq!(hosts[1].jump.as_deref(), Some(hosts[0].id.as_str()));
    assert_eq!(plan.secrets.len(), 1);
    assert_eq!(
        (plan.secrets[0].0.id.as_str(), plan.secrets[0].1.as_str()),
        (hosts[0].id.as_str(), "pw")
    );
    assert_eq!((plan.added, plan.updated, plan.groups), (2, 0, 1));
}

#[test]
fn 勾上已有的即更新_来源没写的项留着() {
    let mut store = Store::default();
    store.groups.push(Group {
        id: "g1".into(),
        name: "旧".into(),
        ..Group::default()
    });
    store.hosts.push(Host {
        id: "h1".into(),
        name: "旧名".into(),
        destination: "ops@198.51.100.7".into(),
        group: Some("g1".into()),
        note: Some("留着".into()),
        run: Some("c1".into()),
        ..Host::default()
    });
    store.forwards.push(Forward {
        id: "f1".into(),
        host: "h1".into(),
        port: 8080,
        target: "127.0.0.1:80".into(),
        ..Forward::default()
    });
    let mut item = Candidate {
        name: "web".into(),
        destination: "ssh://ops@198.51.100.7:22".into(),
        password_auth: true,
        password: Some("pw".into()),
        key: Some(ImportKey {
            fingerprint: "SHA256:x".into(),
            ..ImportKey::default()
        }),
        forwards: vec![
            // 同样的已有，不再加；写得不对的不要
            ImportForward {
                kind: ForwardKind::Local,
                port: 8080,
                target: "127.0.0.1:80".into(),
            },
            ImportForward {
                kind: ForwardKind::Local,
                port: 5432,
                target: "5432".into(),
            },
            ImportForward {
                kind: ForwardKind::Local,
                port: 1,
                target: "bad target".into(),
            },
            ImportForward {
                kind: ForwardKind::Dynamic,
                port: 1080,
                target: String::new(),
            },
        ],
        ..Candidate::default()
    };
    settle(std::slice::from_mut(&mut item), &store);
    assert_eq!(item.existing.as_deref(), Some("h1"));
    let keys = BTreeMap::from([("SHA256:x".to_string(), "k9".to_string())]);
    let batch = Batch {
        items: vec![item],
        ..Batch::default()
    };
    let plan = plan(&store, &batch, &keys, |_| false);
    let mut hosts = Vec::new();
    let mut forwards = Vec::new();
    for op in &plan.ops {
        match op {
            Op::PutHost { host } => hosts.push(host.clone()),
            Op::PutForward { forward } => forwards.push(forward.clone()),
            other => panic!("{other:?}"),
        }
    }
    let host = &hosts[0];
    assert_eq!((host.id.as_str(), host.name.as_str()), ("h1", "web"));
    assert_eq!(host.destination, "ops@198.51.100.7");
    assert!(host.password_auth);
    assert_eq!(
        (
            host.key.as_deref(),
            host.group.as_deref(),
            host.note.as_deref(),
            host.run.as_deref()
        ),
        (Some("k9"), Some("g1"), Some("留着"), Some("c1"))
    );
    let shown: Vec<(u16, &str, &str)> = (forwards.iter())
        .map(|forward| (forward.port, forward.target.as_str(), forward.host.as_str()))
        .collect();
    assert_eq!(shown, [(5432, "127.0.0.1:5432", "h1"), (1080, "", "h1")]);
    assert_eq!(forwards[0].name, "web 5432");
    assert_eq!((plan.added, plan.updated, plan.forwards), (0, 1, 2));
    // 主机在转发前面
    assert!(matches!(plan.ops[0], Op::PutHost { .. }));
}

#[test]
fn kuai_文件里的分组设置_快捷命令一并带上() {
    let mut store = Store::default();
    store.snippets.push(Snippet {
        id: "c1".into(),
        name: "状态".into(),
        command: "uptime".into(),
    });
    let item = |name: &str, groups: &[&str]| Candidate {
        name: name.into(),
        destination: format!("root@{name}.example.com"),
        groups: path(groups),
        ..Candidate::default()
    };
    let mut web = item("web", &["客户", "甲"]);
    web.run = Some(Snippet {
        id: "old".into(),
        name: "状态".into(),
        command: "uptime".into(),
    });
    web.route = Some("direct".into());
    let batch = Batch {
        items: vec![item("gw", &[]), web],
        groups: vec![GroupProps {
            path: path(&["客户", "甲"]),
            color: Some("#ff0000".into()),
            user: Some("ops".into()),
            key: Some(ImportKey {
                fingerprint: "SHA256:g".into(),
                ..ImportKey::default()
            }),
            jump: Some("root@gw.example.com".into()),
            route: Some("auto".into()),
        }],
        snippets: vec![Snippet {
            id: "old2".into(),
            name: "日志".into(),
            command: "journalctl -f".into(),
        }],
        ..Batch::default()
    };
    let keys = BTreeMap::from([("SHA256:g".to_string(), "k1".to_string())]);
    let plan = plan(&store, &batch, &keys, |_| false);
    let mut groups = Vec::new();
    let mut hosts = Vec::new();
    let mut snippets = Vec::new();
    for op in &plan.ops {
        match op {
            Op::PutGroup { group } => groups.push(group.clone()),
            Op::PutHost { host } => hosts.push(host.clone()),
            Op::PutSnippet { snippet } => snippets.push(snippet.clone()),
            other => panic!("{other:?}"),
        }
    }
    // 只有新建的那一级带上设置；跳板机对到这一批里的
    assert_eq!(groups.len(), 2);
    assert_eq!(
        (groups[0].name.as_str(), groups[0].color.as_deref()),
        ("客户", None)
    );
    let jia = &groups[1];
    assert_eq!(
        (
            jia.color.as_deref(),
            jia.user.as_deref(),
            jia.key.as_deref(),
            jia.route.as_deref()
        ),
        (Some("#ff0000"), Some("ops"), Some("k1"), Some("auto"))
    );
    assert_eq!(jia.jump.as_deref(), Some(hosts[0].id.as_str()));
    // 名称、内容一样的快捷命令用已有的
    assert_eq!(snippets.len(), 1);
    assert_eq!(snippets[0].name, "日志");
    assert_eq!(
        (hosts[1].run.as_deref(), hosts[1].route.as_deref()),
        (Some("c1"), Some("direct"))
    );
    assert_eq!(plan.snippets, 1);
}

#[test]
fn 网页读的_密码私钥留在读的那台_应用时取回() {
    let key = |private: Option<&str>| ImportKey {
        name: "id".into(),
        fingerprint: "SHA256:k".into(),
        public: "ssh-ed25519 AAAA".into(),
        private: private.map(str::to_string),
        ..ImportKey::default()
    };
    let batch = Batch {
        items: vec![
            Candidate {
                name: "a".into(),
                destination: "root@198.51.100.1".into(),
                has_password: true,
                password: Some("pa".into()),
                ..Candidate::default()
            },
            Candidate {
                name: "b".into(),
                destination: "root@198.51.100.2".into(),
                has_password: true,
                password: Some("pb".into()),
                key: Some(key(Some("PRIVATE"))),
                ..Candidate::default()
            },
        ],
        groups: vec![GroupProps {
            path: path(&["g"]),
            key: Some(key(Some("PRIVATE"))),
            ..GroupProps::default()
        }],
        ..Batch::default()
    };
    let out = batch.held("h1");
    // 给出去的不带密码、私钥，记着各台的位置
    assert_eq!(out.hold.as_deref(), Some("h1"));
    assert!(out.items.iter().all(|item| item.password.is_none()));
    assert!(out.items[1].key.as_ref().unwrap().private.is_none());
    assert_eq!(out.items[1].held, Some(1));
    // 只勾了 b、不要密码（界面去掉 has_password）：私钥取回，密码不取
    let mut picked = Batch {
        items: vec![Candidate {
            has_password: false,
            ..out.items[1].clone()
        }],
        groups: out.groups.clone(),
        hold: out.hold.clone(),
        ..Batch::default()
    };
    picked.restore(&batch);
    assert_eq!(picked.items[0].password, None);
    let private = |key: &Option<ImportKey>| key.as_ref().unwrap().private.clone();
    assert_eq!(private(&picked.items[0].key).as_deref(), Some("PRIVATE"));
    assert_eq!(private(&picked.groups[0].key).as_deref(), Some("PRIVATE"));
    assert_eq!((picked.hold, picked.items[0].held), (None, None));
    // 要密码的取回自己那台的
    let mut again = Batch {
        items: vec![out.items[0].clone()],
        hold: out.hold.clone(),
        ..Batch::default()
    };
    again.restore(&batch);
    assert_eq!(again.items[0].password.as_deref(), Some("pa"));
}
