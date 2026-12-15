//! SSH 页的「导入」：`~/.ssh/config`、electerm 导出的书签读成候选，勾选的一批变成主机表的改动。
//! 桌面端和 kuaid 的 `ssh.import`（命令行、以后的网页）共用。
//!
//! - `~/.ssh/config` 里的主机存的是别名：连接时 ssh 照那份设置连（地址、端口、用户名、私钥、跳板都在
//!   那里），候选里的地址只是给人认的。
//! - electerm 的书签存地址、端口、用户名、登录方式、分类（多级的照样建成各级分组，同一上级下同名的
//!   并进已有的）、备注、初始目录、密码；只有一级跳转、跳的那台也在主机表或这一批里时设成跳板机。
//!   写在书签里的私钥内容、多级跳转不导入；不是 SSH 的书签跳过。

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::protocol::SshConfigHost;
use crate::ssh::Target;
use crate::store::{Group, GroupTree, Host, Op, Store};

/// 书签文件最大这么大
pub const FILE_MAX: u64 = 16 << 20;

/// 读出来的一台。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub name: String,
    /// 交给 ssh 的目标
    pub destination: String,
    /// 给人认的地址（和名字一样就不写）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// 分组：从顶层起各级的名称，空的是未分组
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<String>,
    #[serde(default)]
    pub password_auth: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    /// 跳板机的目标
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_dir: Option<String>,
    /// 主机表里已经有这个地址
    #[serde(default)]
    pub exists: bool,
    /// 默认勾上：托管平台的（`User git`）、已经有的不勾
    #[serde(default)]
    pub on: bool,
    /// 这次导入新加的（导入前主机表里没有）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub imported: bool,
    /// 原来经跳板机连接，导入后跳板没了、会改走直连（多级跳板不保留；跳板机不在主机表、这一批里）：
    /// 默认不勾
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub jump_lost: bool,
}

/// `~/.ssh/config` 里的一台：存别名。
pub fn from_config(host: SshConfigHost) -> Candidate {
    let mut detail = host.host.clone().unwrap_or_else(|| host.alias.clone());
    if let Some(user) = &host.user {
        detail = format!("{user}@{detail}");
    }
    if let Some(port) = host.port {
        detail = format!("{detail}:{port}");
    }
    Candidate {
        // 托管平台的（`User git`）一般不是要登录的主机：默认不勾
        on: host.user.as_deref() != Some("git"),
        detail: match detail == host.alias {
            true => String::new(),
            false => detail,
        },
        name: host.alias.clone(),
        destination: host.alias,
        ..Candidate::default()
    }
}

/// electerm 导出的书签（`bookmarks-*.json`）：`{bookmarkGroups, bookmarks}`，也认只有书签的数组。
/// 返回 SSH 的那些，和跳过了几条别的（串口、远程桌面之类，没写地址的）。不是这种文件是 None。
pub fn parse_electerm(text: &str) -> Option<(Vec<Candidate>, usize)> {
    let list = |value: Option<Value>| match value {
        Some(Value::Array(list)) => list,
        _ => Vec::new(),
    };
    let (bookmarks, groups) = match serde_json::from_str(text).ok()? {
        Value::Array(list) => (list, Vec::new()),
        Value::Object(mut map) if map.contains_key("bookmarks") => (
            list(map.remove("bookmarks")),
            list(map.remove("bookmarkGroups")),
        ),
        _ => return None,
    };
    // 每一条都得像书签（写着地址或类型），不然是别的 JSON 文件
    let bookmarkish = |value: &Value| value["host"].is_string() || value["type"].is_string();
    if !bookmarks.iter().all(bookmarkish) {
        return None;
    }
    let text_of = |value: &Value, key: &str| -> String {
        value[key].as_str().unwrap_or_default().trim().to_string()
    };
    let filled = |text: String| (!text.is_empty()).then_some(text);
    // 地址、用户名、端口：交给 ssh 的目标，和给人认的写法
    let target_of = |value: &Value| -> Option<(String, String)> {
        let (host, user) = (text_of(value, "host"), text_of(value, "username"));
        let port = match &value["port"] {
            Value::Number(port) => port.as_u64().and_then(|port| u16::try_from(port).ok()),
            Value::String(port) => port.trim().parse().ok(),
            _ => None,
        };
        let port = port.filter(|port| ![0, 22].contains(port));
        let target = Target {
            host: host.clone(),
            user: user.clone(),
            port: port.map(|port| port.to_string()).unwrap_or_default(),
        };
        let destination = target.compose();
        if host.is_empty() || !Target::well_formed(&destination) {
            return None;
        }
        let mut detail = match user.is_empty() {
            true => host,
            false => format!("{user}@{host}"),
        };
        if let Some(port) = port {
            detail = format!("{detail}:{port}");
        }
        Some((destination, detail))
    };
    // 书签所在的分类和它的各级上级（子分类记在上级的 bookmarkGroupIds 里），从顶层起的名称；默认的
    // 那个分类在顶层、不算分组；绕成圈的到重复处为止
    let lists = |group: &Value, key: &str, id: &str| {
        !id.is_empty()
            && (group[key].as_array())
                .is_some_and(|ids| ids.iter().any(|item| item.as_str() == Some(id)))
    };
    let groups_of = |id: &str| -> Vec<String> {
        let (mut names, mut seen) = (Vec::new(), Vec::new());
        let mut next = groups.iter().find(|group| lists(group, "bookmarkIds", id));
        while let Some(group) = next {
            let at = group["id"].as_str().unwrap_or_default();
            if at == "default" || seen.contains(&at) {
                break;
            }
            seen.push(at);
            names.extend(filled(text_of(group, "title")));
            next = groups.iter().find(|up| lists(up, "bookmarkGroupIds", at));
        }
        names.reverse();
        names
    };
    let (mut items, mut skipped) = (Vec::new(), 0);
    for bookmark in &bookmarks {
        let ssh = matches!(bookmark["type"].as_str(), None | Some("" | "ssh"));
        let Some((destination, detail)) = target_of(bookmark).filter(|_| ssh) else {
            skipped += 1;
            continue;
        };
        // 密码不去空格
        let password = bookmark["password"].as_str().unwrap_or_default();
        let password_auth = match bookmark["authType"].as_str() {
            Some("password") => true,
            Some(_) => false,
            None => !password.is_empty(),
        };
        // 一级跳板记下跳的那台；多级的不保留，记着跳板没了
        let hops = bookmark["connectionHoppings"].as_array();
        let (jump, jump_lost) = match hops.map(Vec::as_slice) {
            None | Some([]) => (None, false),
            Some([only]) => match target_of(only) {
                Some((destination, _)) => (Some(destination), false),
                None => (None, true),
            },
            Some(_) => (None, true),
        };
        items.push(Candidate {
            name: filled(text_of(bookmark, "title")).unwrap_or_else(|| text_of(bookmark, "host")),
            destination,
            detail,
            groups: groups_of(bookmark["id"].as_str().unwrap_or_default()),
            password_auth,
            password: filled(password.to_string()).filter(|_| password_auth),
            jump,
            note: filled(text_of(bookmark, "description")),
            start_dir: filled(text_of(bookmark, "startDirectory")),
            exists: false,
            imported: false,
            jump_lost,
            on: true,
        });
    }
    Some((items, skipped))
}

/// 主机表里已经有的地址标出来，不勾。
pub fn settle(items: &mut [Candidate], hosts: &[Host]) {
    // 跳板机要在主机表里或者这一批里，不然导入后没有跳板
    let known: Vec<String> = (hosts.iter().map(|host| host.destination.clone()))
        .chain(items.iter().map(|item| item.destination.clone()))
        .collect();
    for item in items {
        item.exists = hosts
            .iter()
            .any(|host| host.destination == item.destination);
        if item.jump.as_ref().is_some_and(|jump| !known.contains(jump)) {
            item.jump_lost = true;
        }
        item.on &= !item.exists && !item.jump_lost;
    }
}

/// 路径（从顶层起各级的名称）对到的分组：逐级在上一级的子分组里按名称找。空路径是 None。
pub fn group_at<'a>(groups: &'a [Group], path: &[String]) -> Option<&'a Group> {
    let tree = GroupTree(groups);
    let mut found: Option<&'a Group> = None;
    for name in path {
        let under = found.map(|group| group.id.as_str());
        found = Some(
            tree.children(under)
                .into_iter()
                .find(|group| &group.name == name)?,
        );
    }
    found
}

/// 各条路径上还没有的分组逐级新建（上级在前，id 依次取 `ids`），加进 `groups`。返回新建的。
pub fn add_groups(
    groups: &mut Vec<Group>,
    paths: &[Vec<String>],
    mut ids: impl Iterator<Item = String>,
) -> Vec<Group> {
    let mut added = Vec::new();
    for path in paths {
        for depth in 1..=path.len() {
            if group_at(groups, &path[..depth]).is_some() {
                continue;
            }
            let Some(id) = ids.next() else {
                return added;
            };
            let group = Group {
                id,
                name: path[depth - 1].clone(),
                parent: group_at(groups, &path[..depth - 1]).map(|group| group.id.clone()),
                ..Group::default()
            };
            groups.push(group.clone());
            added.push(group);
        }
    }
    added
}

/// 一批新的 id：`<前缀><毫秒><4 位随机十六进制>`，毫秒往后数，主机表里、`taken` 里已有的跳过。带随机数：
/// 各台主机同步同一份列表，两台同时新建不能撞号。
pub fn new_ids(
    store: &Store,
    prefix: char,
    count: usize,
    taken: impl Fn(&str) -> bool,
) -> Vec<String> {
    let used = |id: &str| {
        taken(id)
            || store.host(id).is_some()
            || store.group(id).is_some()
            || store.snippets.iter().any(|snippet| snippet.id == id)
            || store.forwards.iter().any(|forward| forward.id == id)
    };
    let mut at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64);
    let mut ids = Vec::with_capacity(count);
    let salt = {
        use std::hash::{BuildHasher as _, RandomState};
        RandomState::new().hash_one((std::process::id(), at)) as u16
    };
    while ids.len() < count {
        let id = format!("{prefix}{at}{salt:04x}");
        if !used(&id) {
            ids.push(id);
        }
        at += 1;
    }
    ids
}

/// 导入的改动：新建的分组、主机，和要另存的密码（主机 id、密码）。
#[derive(Debug, Default)]
pub struct Plan {
    pub ops: Vec<Op>,
    pub secrets: Vec<(Host, String)>,
}

/// 把 `picked` 存进主机表的改动：分组按路径逐级对（没有的新建），跳板机按地址对到主机表里的、这一批
/// 里的。`taken`：主机表以外不能用的 id（桌面端设置里的服务器）。
pub fn plan(store: &Store, picked: &[Candidate], taken: impl Fn(&str) -> bool) -> Plan {
    let mut groups = store.groups.clone();
    let paths: Vec<Vec<String>> = picked.iter().map(|item| item.groups.clone()).collect();
    let group_ids = new_ids(store, 'g', paths.iter().map(Vec::len).sum(), &taken);
    let mut ops: Vec<Op> = (add_groups(&mut groups, &paths, group_ids.into_iter()).into_iter())
        .map(|group| Op::PutGroup { group })
        .collect();
    let ids = new_ids(store, 'h', picked.len(), &taken);
    let jump_of = |target: &str| {
        let known = store.hosts.iter().find(|host| host.destination == target);
        let batch = picked.iter().position(|item| item.destination == target);
        (known.map(|host| host.id.clone())).or_else(|| batch.map(|at| ids[at].clone()))
    };
    let mut secrets = Vec::new();
    for ((item, id), path) in picked.iter().zip(&ids).zip(&paths) {
        let host = Host {
            id: id.clone(),
            name: item.name.clone(),
            destination: item.destination.clone(),
            password_auth: item.password_auth,
            group: group_at(&groups, path).map(|group| group.id.clone()),
            jump: (item.jump.as_deref().and_then(jump_of)).filter(|jump| jump != id),
            note: item.note.clone(),
            start_dir: item.start_dir.clone(),
            ..Host::default()
        };
        if let Some(password) = &item.password {
            secrets.push((host.clone(), password.clone()));
        }
        ops.push(Op::PutHost { host });
    }
    Plan { ops, secrets }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_config_里的主机存别名_地址只给人看() {
        let web = from_config(SshConfigHost {
            alias: "web".into(),
            host: Some("203.0.113.7".into()),
            user: Some("deploy".into()),
            port: Some(2222),
        });
        assert_eq!(
            (web.name.as_str(), web.destination.as_str(), web.on),
            ("web", "web", true)
        );
        assert_eq!(web.detail, "deploy@203.0.113.7:2222");
        // 没写地址的不重复写一遍别名；托管平台的默认不勾
        let bare = from_config(SshConfigHost {
            alias: "db".into(),
            ..SshConfigHost::default()
        });
        assert_eq!(bare.detail, "");
        let forge = from_config(SshConfigHost {
            alias: "git.example.com".into(),
            user: Some("git".into()),
            ..SshConfigHost::default()
        });
        assert!(!forge.on);
        assert_eq!(forge.detail, "git@git.example.com");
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
             "authType": "privateKey", "privateKey": "-----BEGIN-----", "password": "unused",
             "startDirectory": "/srv",
             "connectionHoppings": [{"host": "203.0.113.7", "port": 22, "username": "deploy"}]},
            {"id": "b3", "title": "串口", "type": "serial", "path": "COM3"},
            {"id": "b4", "title": "没写地址", "host": " "},
            {"id": "b5", "title": "两级", "host": "192.0.2.9",
             "connectionHoppings": [{"host": "a"}, {"host": "b"}]}
          ]
        }"#;
        let (items, skipped) = parse_electerm(text).unwrap();
        assert_eq!((items.len(), skipped), (3, 2));
        let web = &items[0];
        assert_eq!(
            (web.name.as_str(), web.destination.as_str()),
            ("web", "deploy@203.0.113.7")
        );
        assert_eq!(web.detail, "deploy@203.0.113.7");
        assert!(web.password_auth && web.on);
        assert_eq!(web.password.as_deref(), Some(" p w "));
        assert_eq!(
            (web.groups.is_empty(), web.note.as_deref()),
            (true, Some("前端"))
        );
        // 没起名字的用地址；带端口的写成 ssh://；私钥登录的不带密码；一级跳转记下跳的那台
        let db = &items[1];
        assert_eq!(db.name, "198.51.100.5");
        assert_eq!(db.destination, "ssh://ops@198.51.100.5:2222");
        assert_eq!(db.detail, "ops@198.51.100.5:2222");
        assert!(!db.password_auth && db.password.is_none());
        assert_eq!(db.groups, ["生产"]);
        assert_eq!(db.start_dir.as_deref(), Some("/srv"));
        assert_eq!(db.jump.as_deref(), Some("deploy@203.0.113.7"));
        // 多级跳转不认：记着跳板没了
        assert_eq!(
            (items[2].name.as_str(), items[2].jump.as_deref()),
            ("两级", None)
        );
        assert!(!items[2].password_auth && items[2].jump_lost && !db.jump_lost);
        // 只有书签的数组、单独一条书签
        let (list, _) = parse_electerm(r#"[{"host": "a.example.com", "password": "x"}]"#).unwrap();
        assert!(list[0].password_auth && list[0].password.is_some());
        // 不是书签文件
        assert!(parse_electerm("{}").is_none());
        assert!(parse_electerm(r#"{"host": "a.example.com", "language": "en"}"#).is_none());
        assert!(parse_electerm(r#"[1, {"host": "a.example.com"}]"#).is_none());
        assert!(parse_electerm(r#"{"bookmarks": [{"name": "x"}]}"#).is_none());
        assert!(parse_electerm("not json").is_none());
        assert!(parse_electerm("").is_none());
    }

    #[test]
    fn 跳板没了的认得出来_默认不勾() {
        let item = |name: &str, jump: Option<&str>| Candidate {
            name: name.into(),
            destination: name.into(),
            jump: jump.map(str::to_string),
            on: true,
            ..Candidate::default()
        };
        let known = Host {
            id: "h1".into(),
            destination: "bastion".into(),
            ..Host::default()
        };
        // 跳板在主机表里、在这一批里的照常；都不在的跳板没了
        let mut items = vec![
            item("a", Some("bastion")),
            item("b", Some("c")),
            item("c", None),
            item("d", Some("gone")),
        ];
        settle(&mut items, &[known]);
        let lost: Vec<bool> = items.iter().map(|item| item.jump_lost).collect();
        assert_eq!(lost, [false, false, false, true]);
        let on: Vec<bool> = items.iter().map(|item| item.on).collect();
        assert_eq!(on, [true, true, true, false]);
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
        let (items, _) = parse_electerm(text).unwrap();
        let groups: Vec<Vec<&str>> = (items.iter())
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
        let path =
            |names: &[&str]| -> Vec<String> { names.iter().map(|name| name.to_string()).collect() };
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
        let (mut items, _) = parse_electerm(text).unwrap();
        let mut store = Store::default();
        store.hosts.push(Host {
            id: "h1".into(),
            destination: "198.51.100.3".into(),
            ..Host::default()
        });
        settle(&mut items, &store.hosts);
        assert!(items[2].exists && !items[2].on);
        let picked: Vec<Candidate> = items.into_iter().filter(|item| item.on).collect();
        let plan = plan(&store, &picked, |_| false);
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
    }
}
