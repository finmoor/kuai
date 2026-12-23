//! 切换主机的那张表：手机登录的电脑，和经它连接的主机。各台怎么接入、插件自动列出的怎么分段，都由
//! [`fr_front::servers`] 照电脑上的名单算。自动列出的点了才连（[`Core::open_host`]）：连它可能要先把容器开起来。

use fr_core::plugins::method;
use fr_core::store::{Server, Store};
use fr_front::remote::{RemoteLack, RemoteRow};
use fr_front::servers::{self, ServerItem, ServerWay};
use serde_json::json;

use crate::app::{Core, CoreError, HUB, HostStatus, Inner};
use crate::ssh::runtime;

/// 插件自动列出的一段。
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct HostSource {
    /// `插件/来源`，同 [`ServerWay::source_id`]
    pub id: String,
    pub name: String,
    /// 名字下面写的一句：正在列、没列成、一台也没有
    pub note: String,
}

/// 经电脑连接的一台是怎么来的，主机页写的。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Origin {
    pub way: ServerWay,
    /// 不经 SSH 的：接入方式、填了的各格
    pub rows: Vec<RemoteRow>,
}

/// 经电脑连接的主机：自己加的在前，自动列出的在后。去掉电脑自己那条（`me` 是它的机器标识）。
pub(crate) fn named(store: &Store, me: &str) -> Vec<Server> {
    let hub = |server: &Server| !me.is_empty() && server.machine.as_deref() == Some(me);
    let all = store.every_server();
    all.filter(|server| !hub(server)).cloned().collect()
}

/// 是插件自动列出的。
pub(crate) fn listed(store: &Store, id: &str) -> bool {
    store.found_by(id).is_some()
}

/// 刚进名单的一台：停用了的不连，自动列出的等人点，别的马上连（`online`：电脑连着）。
pub(crate) fn first(server: &Server, listed: bool, online: bool) -> HostStatus {
    match (server.disabled, listed, online) {
        (true, ..) => HostStatus::Disabled,
        (_, true, _) => HostStatus::Idle,
        (_, _, true) => HostStatus::Connecting,
        (_, _, false) => HostStatus::Unavailable,
    }
}

/// 表里的各台和自动列出的各段，照先后。`machine` 是电脑的机器标识。
pub(crate) fn table(store: &Store, machine: &str) -> (Vec<ServerItem>, Vec<HostSource>) {
    let mut items = Vec::new();
    let mut sources = Vec::new();
    for group in servers::menu(store, machine) {
        items.extend(group.servers);
        if !group.id.is_empty() {
            sources.push(HostSource {
                id: group.id,
                name: group.name,
                note: group.note,
            });
        }
    }
    (items, sources)
}

pub(crate) fn origin(store: &Store, machine: &str, id: &str) -> Origin {
    Origin {
        way: servers::server_way(store, machine, id).unwrap_or_default(),
        rows: servers::server_rows(store, machine, id),
    }
}

#[uniffi::export]
impl Core {
    /// 看这一台：自动列出的还没连，现在连。别的已经自己连着。`ask`：是人刚点的，可以问人、可以把没开着的
    /// 开起来；不是的（App 重开，接着看上次那台）没开着就算了。
    pub fn open_host(&self, host: String, ask: bool) {
        self.inner.open_listed(&host, ask);
    }

    /// 这台缺插件时写的一句，和怎么办（装在电脑上）；不缺的是 None。
    pub fn host_lack(&self, host: String) -> Result<Option<RemoteLack>, CoreError> {
        let way = self.inner.origin(&host).way;
        if way.missing.is_empty() {
            return Ok(None);
        }
        let conn = self.live(HUB)?;
        let plugins = runtime().block_on(conn.plugins(method::LIST, json!({})))?;
        Ok(Some(servers::lack(&plugins, &way.missing, &way.id)))
    }
}

impl Inner {
    pub(crate) fn origin(&self, host: &str) -> Origin {
        self.read_board(HUB, |board| origin(board.store(), board.machine(), host))
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::program::{Hosted, hosted};
    use fr_core::store::{Found, Reach};

    fn container(id: &str) -> Server {
        Server {
            id: id.into(),
            name: id.into(),
            reach: Some(Reach {
                plugin: "docker-reach".into(),
                id: "docker".into(),
                values: serde_json::from_value(json!({ "container": id })).unwrap(),
            }),
            ..Server::default()
        }
    }

    fn store() -> Store {
        let ssh = |id: &str, machine: &str| Server {
            id: id.into(),
            name: id.into(),
            destination: "dev@10.0.0.5".into(),
            machine: Some(machine.into()),
            ..Server::default()
        };
        Store {
            servers: vec![ssh("me", "m1"), ssh("nas", "m2"), container("web")],
            found: vec![Found {
                id: "docker-reach/containers".into(),
                name: "Docker 容器".into(),
                servers: vec![container("docker-reach.containers.db")],
                off: vec!["docker-reach.containers.db".into()],
                ..Found::default()
            }],
            ..Store::default()
        }
    }

    #[test]
    fn 名单里去掉电脑自己_自动列出的在后面() {
        let ids = |me: &str| -> Vec<String> {
            let all = named(&store(), me).into_iter();
            all.map(|one| one.id).collect()
        };
        assert_eq!(ids("m1"), ["nas", "web", "docker-reach.containers.db"]);
        // 还不知道电脑是哪一台时都留着
        assert_eq!(ids("").len(), 4);
    }

    #[test]
    fn 自动列出的等人点_别的马上连() {
        let one = Server::default();
        assert_eq!(first(&one, true, true), HostStatus::Idle);
        assert_eq!(first(&one, true, false), HostStatus::Idle);
        assert_eq!(first(&one, false, true), HostStatus::Connecting);
        assert_eq!(first(&one, false, false), HostStatus::Unavailable);
        let off = Server {
            disabled: true,
            ..Server::default()
        };
        assert_eq!(first(&off, true, true), HostStatus::Disabled);
    }

    #[test]
    fn 表里分段_带上接入方式和没开着的() {
        let offer = r#"{"plugin":"docker-reach","id":"docker","name":"Docker 容器","icon":"<svg/>","kind":"reach",
            "fields":[{"id":"container","label":"容器"}]}"#;
        let offers = vec![serde_json::from_str(offer).unwrap()];
        hosted(
            "hosts-table",
            &Hosted {
                offers,
                ..Hosted::default()
            },
        );
        let (items, sources) = table(&store(), "hosts-table");
        assert_eq!(items.len(), 4);
        assert_eq!(items[2].way.icon, "<svg/>");
        let last = &items[3];
        assert!(last.off);
        assert_eq!(last.way.source_id, sources[0].id);
        assert_eq!(sources[0].name, "Docker 容器");
        // 没装插件的机器上：写缺哪个
        assert_eq!(
            origin(&store(), "hosts-none", "web").way.missing,
            "docker-reach"
        );
        let from = origin(&store(), "hosts-table", "web");
        let rows: Vec<&str> = from.rows.iter().map(|row| row.value.as_str()).collect();
        assert_eq!(rows, ["Docker 容器", "web"]);
    }
}
