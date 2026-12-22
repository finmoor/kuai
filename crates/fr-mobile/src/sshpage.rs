//! SSH 页：当前主机（发起连接的那台）上存的主机、分组、快捷命令，和它上面已打开的 SSH 终端（电脑上
//! 开的也在）。手机只连接、添加主机；编辑、删除、文件、端口转发在电脑版中做（原型第二版定的）。

use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

use fr_channel::TermItem;
use fr_core::i18n::tr;
use fr_core::protocol::{Leg, SSH_KEY, SessionKind, TermInfo};
use fr_core::ssh::Target;
use fr_core::store::{DIRECT, GroupField, GroupTree, Host, Op, Store};
use futures::StreamExt as _;

use crate::app::{Core, CoreError};
use crate::board::Board;
use crate::ssh::runtime;

/// 同一台主机的第二个起的终端：会话名在主机 id 后面加它和序号（和电脑版的终端同一种写法）
const KEY_SEPARATOR: char = '\u{1f}';
/// 等 kuaid 开出会话最多这么久
const OPEN_WAIT: Duration = Duration::from_secs(30);
/// 登录完以前留着开会话的那条流（kuaid 替 ssh 问的话跟着它），最多这么久
const LOGIN_WAIT: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SshPage {
    /// 已打开的终端
    pub open: Vec<SshTermRow>,
    /// 按分组排的主机，没分组的在最后
    pub groups: Vec<SshGroupView>,
    /// 全部分组（添加主机时选），名字是完整路径
    pub group_options: Vec<GroupOption>,
    pub snippets: Vec<SnippetView>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SshTermRow {
    /// 会话的编号
    pub id: String,
    /// SSH 页主机的 id
    pub host: String,
    /// 主机的名字
    pub name: String,
    /// 起过名字的写名字，不然「终端 2」
    pub label: String,
    /// 屏幕上最后一行
    pub preview: String,
    pub state: SshState,
    /// 连接失败的原因
    pub reason: String,
    /// 连着时经过的几台（经的电脑、跳板机，「 › 」隔开）；直连的是空的
    pub path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SshState {
    Connecting,
    Connected,
    Failed,
    /// ssh 结束了
    Lost,
    /// 当前主机没连着
    Unknown,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SshGroupView {
    /// 没分组的是空的
    pub id: String,
    pub name: String,
    /// `#rrggbb`；没设的是空的
    pub color: String,
    pub hosts: Vec<SshHostRow>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SshHostRow {
    pub id: String,
    pub name: String,
    /// `用户@地址`，端口不是 22 的带上
    pub address: String,
    /// 有连着的终端
    pub connected: bool,
    /// 路径标记：经的那台的名称，固定直连的写「直连」；自动直连的是空的
    pub route: String,
    /// 路径是固定的
    pub pinned: bool,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct GroupOption {
    pub id: String,
    pub name: String,
    /// 分组（或上级）设的用户名，主机没写用户时沿用
    pub user: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SnippetView {
    pub id: String,
    pub name: String,
    pub command: String,
}

/// 主机详情（只看）。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SshHostDetail {
    pub id: String,
    pub name: String,
    /// 地址，端口不是 22 的带上
    pub address: String,
    pub user: String,
    /// 跳板机的名字；没有是空的
    pub jump: String,
    /// 分组的完整路径；没分组是空的
    pub group: String,
    pub note: String,
    pub connected: bool,
}

/// 添加主机填的。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SshHostForm {
    pub name: String,
    pub address: String,
    /// 空着是 22
    pub port: String,
    pub user: String,
    /// 用密码登录；不然用当前主机上 ssh 默认的密钥
    pub password_auth: bool,
    pub password: String,
    /// 分组的 id；不分组是空的
    pub group: String,
}

/// 会话是 SSH 页哪台主机的：`ssh/<主机>`，同一台的第二个起后面加分隔符和序号。返回（主机，序号）。
fn parse_key(key: &str) -> Option<(&str, u32)> {
    let rest = key.strip_prefix(SSH_KEY)?;
    match rest.split_once(KEY_SEPARATOR) {
        Some((host, n)) => Some((host, n.parse().ok()?)),
        None => Some((rest, 1)),
    }
}

/// 主机 `number` 号终端的会话名。
fn key_of(host: &str, number: u32) -> String {
    match number {
        0 | 1 => format!("{SSH_KEY}{host}"),
        n => format!("{SSH_KEY}{host}{KEY_SEPARATOR}{n}"),
    }
}

fn state_of(info: &TermInfo, online: bool) -> (SshState, String) {
    if !online {
        return (SshState::Unknown, String::new());
    }
    let brief = info.ssh.as_ref();
    match (info.alive, brief) {
        (_, Some(brief)) if brief.reason.is_some() => {
            (SshState::Failed, brief.reason.clone().unwrap_or_default())
        }
        (false, _) => (SshState::Lost, String::new()),
        (true, Some(brief)) if brief.connected => (SshState::Connected, String::new()),
        (true, _) => (SshState::Connecting, String::new()),
    }
}

/// 主机的用户、地址、端口：没写用户的沿用分组的。
fn target_of(host: &Host, tree: GroupTree) -> Target {
    let mut target = Target::parse(host.shown_target());
    if target.user.is_empty()
        && host.connect.is_none()
        && let Some((user, _)) =
            (host.group.as_deref()).and_then(|g| tree.value(g, GroupField::User))
    {
        target.user = user.to_string();
    }
    target
}

/// 主机行上的路径标记（同电脑版的卡片）：经别的电脑的写它的名称，固定直连的写「直连」。
fn route_tag(store: &Store, id: &str, me: &str) -> (String, bool) {
    let me = Some(me).filter(|me| !me.is_empty());
    let (pin, via) = store.route_now(id, me);
    let text = match (&via, &pin) {
        (Some(via), _) => store.machine_name(via).unwrap_or_else(|| via.clone()),
        (None, Some(pin)) if pin == DIRECT || Some(pin.as_str()) == me => tr("直连").to_string(),
        (None, Some(pin)) => store.machine_name(pin).unwrap_or_else(|| pin.clone()),
        (None, None) => String::new(),
    };
    (text, pin.is_some())
}

/// 连着的终端经过的几台：这次经的电脑、跳板机。
fn path_of(store: &Store, info: &TermInfo, host: &str) -> String {
    let via = (info.ssh.iter().flat_map(|brief| &brief.route))
        .find(|path| path.tcp == Leg::Ok && !path.via.is_empty())
        .map(|path| path.name.clone());
    let jumps = (store.host_route(host).ok())
        .map(|(_, jumps)| jumps.into_iter().map(|jump| jump.name).collect::<Vec<_>>())
        .unwrap_or_default();
    via.into_iter().chain(jumps).collect::<Vec<_>>().join(" › ")
}

fn address_of(target: &Target) -> String {
    match target.port.as_str() {
        "" | "22" => target.host.clone(),
        port => format!("{}:{port}", target.host),
    }
}

fn shown_address(target: &Target) -> String {
    match target.user.is_empty() {
        true => address_of(target),
        false => format!("{}@{}", target.user, address_of(target)),
    }
}

/// SSH 页的样子（`online`：当前主机连着）。
pub(crate) fn page(board: &Board, online: bool) -> SshPage {
    let store = board.store();
    let tree = GroupTree(&store.groups);
    let name_of = |id: &str| {
        store
            .host(id)
            .map_or_else(|| id.to_string(), |host| host.name.clone())
    };
    let mut open: Vec<SshTermRow> = board
        .infos()
        .filter(|info| info.kind == SessionKind::Ssh)
        .filter_map(|info| {
            let (host, number) = match parse_key(&info.key) {
                Some((host, number)) => (host.to_string(), number),
                None => (info.ssh.as_ref()?.host.clone(), 1),
            };
            let (state, reason) = state_of(info, online);
            let path = match state {
                SshState::Connected => path_of(store, info, &host),
                _ => String::new(),
            };
            Some(SshTermRow {
                id: info.term.clone(),
                name: name_of(&host),
                label: match info.name.trim() {
                    "" => fr_core::tf!("终端 {n}", n = number.to_string()),
                    name => name.to_string(),
                },
                host,
                preview: info.last.clone(),
                state,
                reason,
                path,
            })
        })
        .collect();
    open.sort_by(|a, b| (&a.name, &a.label).cmp(&(&b.name, &b.label)));
    let connected: HashSet<&str> = open
        .iter()
        .filter(|row| row.state == SshState::Connected)
        .map(|row| row.host.as_str())
        .collect();
    let row = |host: &Host| {
        let target = target_of(host, tree);
        let (route, pinned) = route_tag(store, &host.id, board.machine());
        SshHostRow {
            id: host.id.clone(),
            name: host.name.clone(),
            address: shown_address(&target),
            connected: connected.contains(host.id.as_str()),
            route,
            pinned,
        }
    };
    let mut groups: Vec<SshGroupView> = tree
        .walk()
        .into_iter()
        .filter_map(|(group, _)| {
            let hosts: Vec<SshHostRow> = (store.hosts.iter())
                .filter(|host| host.group.as_deref() == Some(group.id.as_str()))
                .map(row)
                .collect();
            (!hosts.is_empty()).then(|| SshGroupView {
                id: group.id.clone(),
                name: tree.path(&group.id, " / "),
                color: (tree.value(&group.id, GroupField::Color))
                    .map(|(color, _)| color.to_string())
                    .unwrap_or_default(),
                hosts,
            })
        })
        .collect();
    let loose: Vec<SshHostRow> = (store.hosts.iter())
        .filter(|host| (host.group.as_deref()).is_none_or(|g| tree.get(g).is_none()))
        .map(row)
        .collect();
    if !loose.is_empty() {
        groups.push(SshGroupView {
            id: String::new(),
            name: match groups.is_empty() {
                true => String::new(),
                false => tr("未分组").to_string(),
            },
            color: String::new(),
            hosts: loose,
        });
    }
    SshPage {
        open,
        groups,
        group_options: (tree.walk().into_iter())
            .map(|(group, _)| GroupOption {
                id: group.id.clone(),
                name: tree.path(&group.id, " / "),
                user: (tree.value(&group.id, GroupField::User))
                    .map(|(user, _)| user.to_string())
                    .unwrap_or_default(),
            })
            .collect(),
        snippets: (store.snippets.iter())
            .map(|snippet| SnippetView {
                id: snippet.id.clone(),
                name: snippet.name.clone(),
                command: snippet.command.clone(),
            })
            .collect(),
    }
}

fn detail(store: &Store, board: &Board, id: &str, online: bool) -> Option<SshHostDetail> {
    let host = store.host(id)?;
    let tree = GroupTree(&store.groups);
    let target = target_of(host, tree);
    let jump = host
        .jump
        .clone()
        .or_else(|| {
            (host.group.as_deref())
                .and_then(|g| tree.value(g, GroupField::Jump))
                .map(|(jump, _)| jump.to_string())
        })
        .map(|jump| {
            store
                .host(&jump)
                .map_or(jump.clone(), |host| host.name.clone())
        })
        .unwrap_or_default();
    let connected = board.infos().any(|info| {
        info.kind == SessionKind::Ssh
            && parse_key(&info.key).is_some_and(|(host, _)| host == id)
            && state_of(info, online).0 == SshState::Connected
    });
    Some(SshHostDetail {
        id: host.id.clone(),
        name: host.name.clone(),
        address: address_of(&target),
        user: target.user,
        jump,
        group: (host.group.as_deref())
            .filter(|g| tree.get(g).is_some())
            .map(|g| tree.path(g, " / "))
            .unwrap_or_default(),
        note: host.note.clone().unwrap_or_default(),
        connected,
    })
}

#[uniffi::export]
impl Core {
    pub fn ssh_host_detail(&self, host: String, id: String) -> Option<SshHostDetail> {
        let online = self.inner.conn_of(&host).is_some();
        self.inner
            .read_board(&host, |board| detail(board.store(), board, &id, online))
            .flatten()
    }

    /// 连接 SSH 页的主机 `id`：有连着、正在连的终端就是它，不然由当前主机开一个新的。
    /// 返回会话的编号，照普通终端打开（[`Core::open_term`]）。
    pub fn open_ssh(&self, host: String, id: String) -> Result<String, CoreError> {
        let conn = self.live(&host)?;
        let (existing, key) = self.ssh_slot(&host, &id)?;
        if let Some(term) = existing {
            return Ok(term);
        }
        let (term, mut stream) = start_ssh(&conn, &id, &key)?;
        // 登录完以前留着这条流：kuaid 替 ssh 问的话（主机密钥、密码）跟着它来
        runtime().spawn(async move {
            let _ = logged_in(&mut stream).await;
        });
        Ok(term)
    }

    /// 添加页的「连接」：添加主机（[`Core::add_ssh_host`]）并连上，登录上了才算加好，返回终端的编号。
    /// 第一次连接核对主机密钥、问密码照常弹框。没登录上的删掉刚加的主机和密码，表单留着：弹框里点了
    /// 取消是 None，别的返回原因。
    pub fn add_ssh_host_and_connect(
        &self,
        host: String,
        form: SshHostForm,
    ) -> Result<Option<String>, CoreError> {
        let password = form.password_auth && !form.password.is_empty();
        let id = self.add_ssh_host(host.clone(), form)?;
        let declined = crate::prompts::declined();
        let connected = self.live(&host).and_then(|conn| {
            let (_, key) = self.ssh_slot(&host, &id)?;
            let (term, mut stream) = start_ssh(&conn, &id, &key)?;
            match runtime().block_on(logged_in(&mut stream)) {
                Ok(()) => Ok(term),
                Err(err) => {
                    let _ = runtime().block_on(conn.term_close(&term));
                    Err(err.into())
                }
            }
        });
        let err = match connected {
            Ok(term) => return Ok(Some(term)),
            Err(err) => err,
        };
        if let Some(conn) = self.inner.conn_of(&host) {
            let removed = conn.state_apply(vec![Op::RemoveHost { id: id.clone() }]);
            if let Err(err) = runtime().block_on(removed) {
                log::warn!("添加的主机没连上，删不掉：{err:#}");
            }
            if password {
                let _ = runtime().block_on(conn.ssh_secret(&id, None));
            }
        }
        match crate::prompts::declined() == declined {
            true => Err(err),
            false => Ok(None),
        }
    }

    /// 添加一台主机，存在当前主机上（由它发起连接）；密码也存在它上面。返回主机的 id。
    pub fn add_ssh_host(&self, host: String, form: SshHostForm) -> Result<String, CoreError> {
        let conn = self.live(&host)?;
        let address = form.address.trim().to_string();
        if address.is_empty() {
            return Err(CoreError::Failed {
                reason: tr("请填写主机").to_string(),
            });
        }
        let target = Target {
            host: address.clone(),
            user: form.user.trim().to_string(),
            port: match form.port.trim() {
                "22" => String::new(),
                port => port.to_string(),
            },
        };
        if !target.port.is_empty() && !target.port_ok() {
            return Err(CoreError::Failed {
                reason: tr("端口须为 1～65535 的整数").to_string(),
            });
        }
        let store = self
            .inner
            .read_board(&host, |board| board.store().clone())
            .unwrap_or_default();
        let id = fr_core::ssh_import::new_ids(&store, 'h', 1, |id| {
            store.servers.iter().any(|server| server.id == id)
        })
        .remove(0);
        let entry = Host {
            id: id.clone(),
            name: match form.name.trim() {
                "" => address,
                name => name.to_string(),
            },
            destination: target.compose(),
            password_auth: form.password_auth,
            group: Some(form.group).filter(|group| !group.is_empty()),
            ..Host::default()
        };
        runtime().block_on(conn.state_apply(vec![Op::PutHost { host: entry }]))?;
        if form.password_auth && !form.password.is_empty() {
            runtime().block_on(conn.ssh_secret(&id, Some(&form.password)))?;
        }
        Ok(id)
    }
}

impl Core {
    /// 主机 `id` 连着、正在连的终端（有的话），和新开一个用的会话名。
    fn ssh_slot(&self, host: &str, id: &str) -> Result<(Option<String>, String), CoreError> {
        self.inner
            .read_board(host, |board| {
                let mine = |info: &&TermInfo| {
                    info.kind == SessionKind::Ssh
                        && parse_key(&info.key).is_some_and(|(owner, _)| owner == id)
                };
                let alive: Vec<&TermInfo> = board
                    .infos()
                    .filter(mine)
                    .filter(|info| info.alive)
                    .collect();
                let existing = (alive.iter())
                    .find(|info| state_of(info, true).0 == SshState::Connected)
                    .or_else(|| alive.first())
                    .map(|info| info.term.clone());
                let used: HashSet<String> = board.keys().into_iter().collect();
                let key = (1..)
                    .map(|n| key_of(id, n))
                    .find(|key| !used.contains(key))
                    .unwrap_or_default();
                (existing, key)
            })
            .ok_or_else(|| CoreError::Failed {
                reason: tr("主机未连接").to_string(),
            })
    }
}

/// 由当前主机开一个连到 `id` 的 SSH 会话，名字是 `key`：返回会话的编号和它的流。
fn start_ssh(
    conn: &fr_channel::Connection,
    id: &str,
    key: &str,
) -> Result<(String, fr_channel::TermStream), CoreError> {
    let (cols, rows) = crate::term::last_view();
    let mut stream = conn.ssh_open(id, key, BTreeMap::new(), None, cols, rows);
    let term = runtime().block_on(async {
        loop {
            match tokio::time::timeout(OPEN_WAIT, stream.next()).await {
                Ok(Some(Ok(TermItem::Opened { term, .. }))) => return Ok(term),
                Ok(Some(Ok(_))) => continue,
                Ok(Some(Err(err))) => return Err(err),
                Ok(None) => return Err(anyhow::anyhow!(tr("主机连接已断开"))),
                Err(_) => return Err(anyhow::anyhow!(tr("主机响应超时"))),
            }
        }
    })?;
    Ok((term, stream))
}

/// 等 SSH 会话登录上目标主机。没登录上（出错结束、断了、等了 [`LOGIN_WAIT`]）返回原因。
async fn logged_in(stream: &mut fr_channel::TermStream) -> anyhow::Result<()> {
    let waited = tokio::time::timeout(LOGIN_WAIT, async {
        while let Some(item) = stream.next().await {
            match item? {
                TermItem::Ssh(brief) if brief.connected => return Ok(()),
                TermItem::Ssh(brief) if brief.reason.is_some() => {
                    anyhow::bail!("{}", brief.reason.unwrap_or_default())
                }
                TermItem::Exited(_) => break,
                _ => {}
            }
        }
        anyhow::bail!("{}", tr("主机连接已断开"))
    })
    .await;
    waited.unwrap_or_else(|_| Err(anyhow::anyhow!(tr("主机响应超时"))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_round_trip() {
        assert_eq!(key_of("h1", 1), "ssh/h1");
        assert_eq!(parse_key("ssh/h1"), Some(("h1", 1)));
        let second = key_of("h1", 2);
        assert_eq!(parse_key(&second), Some(("h1", 2)));
        assert_eq!(parse_key("/home/me/repo"), None);
    }

    #[test]
    fn address_with_port_and_group_user() {
        let store = Store {
            groups: vec![fr_core::store::Group {
                id: "g1".into(),
                name: "生产".into(),
                user: Some("deploy".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        let host = Host {
            id: "h1".into(),
            name: "web".into(),
            destination: "ssh://203.0.113.10:2222".into(),
            group: Some("g1".into()),
            ..Default::default()
        };
        let target = target_of(&host, GroupTree(&store.groups));
        assert_eq!(shown_address(&target), "deploy@203.0.113.10:2222");
        let plain = Target::parse("ops@198.51.100.7");
        assert_eq!(shown_address(&plain), "ops@198.51.100.7");
    }

    #[test]
    fn 主机标经哪台_终端写经过的几台() {
        use fr_core::protocol::{PathTry, SshBrief};
        use fr_core::store::{RouteTry, Server, route_key};
        let host = |id: &str, jump: Option<&str>, route: Option<&str>| Host {
            id: id.into(),
            name: id.into(),
            destination: format!("ops@{id}"),
            jump: jump.map(str::to_string),
            route: route.map(str::to_string),
            ..Default::default()
        };
        let mut store = Store {
            hosts: vec![
                host("web", Some("gw"), None),
                host("gw", None, None),
                host("db", None, Some(DIRECT)),
                host("nas", None, Some("m-hub")),
            ],
            servers: vec![Server {
                id: "s1".into(),
                name: "laptop".into(),
                machine: Some("m-laptop".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        let tried = RouteTry {
            at: 1,
            ok: true,
            ..Default::default()
        };
        let tries = BTreeMap::from([("m-laptop".to_string(), tried)]);
        store.routes.insert(route_key("gw", "m-hub"), tries);
        // 上次经 laptop 连通的标它；固定直连、固定经自己的写「直连」；自动直连的不标
        assert_eq!(route_tag(&store, "gw", "m-hub"), ("laptop".into(), false));
        assert_eq!(route_tag(&store, "db", "m-hub"), ("直连".into(), true));
        assert_eq!(route_tag(&store, "nas", "m-hub"), ("直连".into(), true));
        assert_eq!(route_tag(&store, "web", "m-hub"), (String::new(), false));
        // 终端：这次经的那台、跳板机
        let info = TermInfo {
            ssh: Some(SshBrief {
                route: vec![
                    PathTry {
                        tcp: Leg::Bad,
                        ..Default::default()
                    },
                    PathTry {
                        via: "m-laptop".into(),
                        name: "laptop".into(),
                        tcp: Leg::Ok,
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(path_of(&store, &info, "web"), "laptop › gw");
        assert_eq!(path_of(&store, &TermInfo::default(), "db"), "");
    }
}
