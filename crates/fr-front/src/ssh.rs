//! 「远程」页：主机、分组、开着的终端、主机表单。数据在主机推来的 Store 里（改走 `state.apply`），
//! 规矩照电脑版（`fr-ssh`）：分组的默认值逐级沿用、会话名 `ssh/<主机>`、连接路径的说法。不用 SSH 的主机、
//! 插件自动列出的主机见 [`crate::remote`]。连接、文件、端口转发的请求由界面去调。

use std::collections::HashSet;

use crate::remote::{self, HostLook, HostWay, MarkChoice, RemoteRow, RemoteSource, Stored, WayTab};
use fr_core::i18n::tr;
use fr_core::protocol::{Leg, SSH_KEY, SessionKind, TermInfo};
use fr_core::ssh::Target;
use fr_core::store::{AUTO, DIRECT, Group, GroupField, GroupTree, Host, Op, Store};
use fr_core::tf;
use serde::{Deserialize, Serialize};

use crate::board::Board;

/// 同一台主机的第二个起的终端：会话名在主机 id 后面加它和序号（同电脑版、手机）
const KEY_SEPARATOR: char = '\u{1f}';
/// 卡片分段、树的标题里分组的路径
const PATH_SEP: &str = " › ";
/// 详情里分组的路径
const FIELD_SEP: &str = " / ";
/// 分组没设颜色时按顶层分组的名称落在这几种上（同电脑版）
const COLORS: [&str; 6] = [
    "#fb7185", "#fbbf24", "#34d399", "#8aaaff", "#c4a7ff", "#94a3b8",
];
/// 「最近」最多列这么多台
const RECENT_MAX: usize = 12;

/// 会话是远程页哪台主机的：`ssh/<主机>`，同一台的第二个起后面加分隔符和序号。返回（主机，序号）。
pub fn parse_key(key: &str) -> Option<(&str, u32)> {
    let rest = key.strip_prefix(SSH_KEY)?;
    match rest.split_once(KEY_SEPARATOR) {
        Some((host, n)) => Some((host, n.parse().ok()?)),
        None => Some((rest, 1)),
    }
}

/// 主机 `number` 号终端的会话名。
pub fn key_of(host: &str, number: u32) -> String {
    match number {
        0 | 1 => format!("{SSH_KEY}{host}"),
        n => format!("{SSH_KEY}{host}{KEY_SEPARATOR}{n}"),
    }
}

use fr_core::chip::name_slot;

fn is_hex(text: &str) -> bool {
    text.len() == 7 && text.starts_with('#') && text[1..].chars().all(|c| c.is_ascii_hexdigit())
}

/// 分组实际用的颜色：设了的用设的，没设的沿用上级；都没设按顶层分组的名称落在 [`COLORS`] 上。
pub fn group_hex(tree: GroupTree, id: &str) -> String {
    if let Some((color, _)) = tree.value(id, GroupField::Color)
        && is_hex(color)
    {
        return color.to_string();
    }
    let root = tree
        .chain(id)
        .last()
        .map_or("", |group| group.name.as_str());
    COLORS[name_slot(root, COLORS.len())].to_string()
}

/// 主机的颜色：所在分组的；没分组是空的（界面用灰色）。
fn host_hex(tree: GroupTree, host: &Host) -> String {
    match host.group.as_deref().filter(|id| tree.get(id).is_some()) {
        Some(id) => group_hex(tree, id),
        None => String::new(),
    }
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

/// SSH 终端连到哪一步了。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum TermState {
    Connecting,
    Connected,
    /// 没登录上目标主机就结束了
    Failed,
    /// 登录上以后 ssh 结束了（断线、远程的 shell 退出）
    Lost,
    /// 主机没连着
    #[default]
    Unknown,
}

/// 状态和原因（ssh 最后报的错）。
fn state_of(info: &TermInfo, online: bool) -> (TermState, String) {
    if !online {
        return (TermState::Unknown, String::new());
    }
    let brief = info.ssh.as_ref();
    let connected = brief.is_some_and(|brief| brief.connected);
    let reason = (brief.and_then(|brief| brief.reason.clone())).unwrap_or_default();
    let state = match (info.alive, connected) {
        (true, true) => TermState::Connected,
        (true, false) => TermState::Connecting,
        (false, false) => TermState::Failed,
        (false, true) => TermState::Lost,
    };
    (state, reason)
}

/// 连接图里的一站：发起连接的那台、经的那台、跳板机、目标主机。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GraphStop {
    pub name: String,
    /// 装着 kuaid 的电脑
    pub machine: bool,
}

/// 连接图的一行：一条路径（同电脑版 `route::rows`）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GraphRow {
    /// 「直连」「经 X」；没找路的是空的
    pub label: String,
    pub stops: Vec<GraphStop>,
    /// 相邻两站之间各段
    pub links: Vec<Leg>,
    pub result: String,
    pub bad: bool,
    /// 还没试
    pub dim: bool,
}

/// 连接图各行。`route` 是找路试的各条（空的是没找路：一行，按登录进度）；`origin` 发起连接的那台；
/// `chain` 跳板机和目标主机；`stage` 已登录上几台；`failed` 没连上。
pub fn graph(
    route: &[fr_core::protocol::PathTry],
    origin: &str,
    chain: &[String],
    stage: u32,
    failed: bool,
) -> Vec<GraphRow> {
    let stage = stage as usize;
    // 第一台以后的各段：登录上前一台才开始连
    let logins = |passed: bool| -> Vec<Leg> {
        (1..chain.len())
            .map(|at| match () {
                _ if !passed || stage < at => Leg::Idle,
                _ if stage > at => Leg::Ok,
                _ if failed => Leg::Bad,
                _ => Leg::Run,
            })
            .collect()
    };
    let stops = |via: Option<&str>| {
        let mut stops = vec![GraphStop {
            name: origin.to_string(),
            machine: true,
        }];
        stops.extend(via.map(|name| GraphStop {
            name: name.to_string(),
            machine: true,
        }));
        stops.extend(chain.iter().map(|name| GraphStop {
            name: name.clone(),
            machine: false,
        }));
        stops
    };
    if route.is_empty() {
        let first = match () {
            _ if stage > 0 => Leg::Ok,
            _ if failed => Leg::Bad,
            _ => Leg::Run,
        };
        let mut links = vec![first];
        links.extend(logins(true));
        return vec![GraphRow {
            label: String::new(),
            stops: stops(None),
            links,
            result: match failed {
                true => String::new(),
                false => tr("正在连接…").to_string(),
            },
            bad: false,
            dim: false,
        }];
    }
    (route.iter())
        .map(|path| {
            let via = (!path.via.is_empty()).then_some(path.name.as_str());
            let passed = path.tcp == Leg::Ok;
            let mut links = Vec::new();
            if via.is_some() {
                links.push(path.hop);
            }
            links.push(path.tcp);
            links.extend(logins(passed));
            let label = match via {
                Some(name) => tf!("经 {m}", m = name),
                None => tr("直连").to_string(),
            };
            let tried = path.hop != Leg::Idle || path.tcp != Leg::Idle;
            let bad = path.hop == Leg::Bad || path.tcp == Leg::Bad;
            let (result, tone) = match () {
                _ if passed && failed => (tr("未连接").to_string(), true),
                _ if passed => (tr("正在登录…").to_string(), false),
                _ if bad && !path.said.is_empty() => (path.said.clone(), true),
                _ if bad || (failed && tried) => (tr("未连接").to_string(), true),
                _ if tried => (tr("正在连接…").to_string(), false),
                _ if failed => (tr("未尝试").to_string(), false),
                _ => (String::new(), false),
            };
            GraphRow {
                label,
                stops: stops(via),
                links,
                result,
                bad: tone,
                dim: !tried,
            }
        })
        .collect()
}

/// 终端页要画的：顶栏、连接中和连不上的画面、断开的横条。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TermPage {
    pub term: String,
    pub host: String,
    pub number: u32,
    pub label: String,
    pub named: bool,
    /// 主机的名称
    pub name: String,
    /// `用户@地址`
    pub address: String,
    /// 经过的几台（「 › 」隔开）；直连的是空的
    pub path: String,
    pub state: TermState,
    pub reason: String,
    /// 连不上时原因另写一行（各条都没连通时原因都在图上了）
    pub show_reason: bool,
    /// 连上以后经的那台断开了：它的名称
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lost: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record: Option<String>,
    /// 自己加的（能「编辑…」）
    pub own: bool,
    pub way: HostWay,
    pub graph: Vec<GraphRow>,
}

/// 打开着的一台主机的顶栏；终端另见 [`TermPage`]。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HostHead {
    pub id: String,
    pub name: String,
    pub address: String,
    pub color: String,
    /// 自己加的（能「编辑…」）
    pub own: bool,
    pub way: HostWay,
}

/// 这个浏览器开着的文件、网页视图：不是会话，列表里没有。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct OpenView {
    pub host: String,
    /// `files`、`web`
    pub view: String,
    pub state: TermState,
    pub reason: String,
}

/// 这个浏览器看着结束的 SSH 终端：kuaid 见有人看到了结束就不再留它（列表里没了），连不上的原因、
/// 连接图由界面记下交回来，照样列、照样画（同电脑版留着标签页）。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Ended {
    pub key: String,
    pub term: String,
    /// 起过的名字
    pub name: String,
    /// 最后的样子（`reason` 是怎么断的）
    pub brief: fr_core::protocol::SshBrief,
}

/// 列表里的 SSH 会话，加上列表里已经没有的 `ended`。
fn ssh_infos<'a>(listed: impl Iterator<Item = &'a TermInfo>, ended: &[Ended]) -> Vec<TermInfo> {
    let mut infos: Vec<TermInfo> = listed
        .filter(|info| info.kind == SessionKind::Ssh)
        .cloned()
        .collect();
    for gone in ended {
        if infos.iter().any(|info| info.key == gone.key) {
            continue;
        }
        infos.push(TermInfo {
            term: gone.term.clone(),
            key: gone.key.clone(),
            kind: SessionKind::Ssh,
            name: gone.name.clone(),
            ssh: Some(gone.brief.clone()),
            ..TermInfo::default()
        });
    }
    infos
}

/// 左栏的一个：终端，或者开着的文件、网页视图。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TermRow {
    /// 会话的编号；没有终端的是空的
    pub term: String,
    pub host: String,
    pub number: u32,
    /// `terminal`、`files`、`web`
    pub view: String,
    /// 起过名字的写名字，不然「终端 N」；默认不是终端的主机写连接方式
    pub label: String,
    pub named: bool,
    pub state: TermState,
    pub reason: String,
    /// 正在记录输出到这个文件
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record: Option<String>,
}

/// 左栏按主机分的终端。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TermHost {
    pub id: String,
    pub name: String,
    pub color: String,
    pub way: HostWay,
    /// 默认是终端：能再开几个
    pub many: bool,
    pub terms: Vec<TermRow>,
}

/// 分组树的一行。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TreeRow {
    pub id: String,
    pub name: String,
    pub depth: usize,
    /// 这一级和下面各级的主机数
    pub count: usize,
    pub color: String,
    /// 下面还有分组
    pub parent: bool,
}

/// 主机卡片。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HostCard {
    pub id: String,
    pub name: String,
    /// `用户@地址`，端口不是 22 的带上
    pub address: String,
    pub color: String,
    /// 连着的终端数
    pub live: usize,
    pub way: HostWay,
    pub look: HostLook,
    /// 哪个来源列出来的；自己加的是空的
    pub source: String,
    /// 来源说它没开着
    pub off: bool,
    /// 路径标记：经的那台的名称，固定直连的写「直连」；自动直连的是空的
    pub route: String,
    pub pinned: bool,
    /// 路径标记的提示：完整路径、已固定
    pub tip: String,
}

/// 卡片按分组分段。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Section {
    /// 分组的 id；未分组的、自动列出的是空的
    pub group: String,
    /// 自动列出的一段：哪个来源
    pub source: String,
    pub title: String,
    pub hosts: Vec<HostCard>,
}

/// 主机页要画的。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HostsView {
    /// 全部主机，自动列出的也算
    pub total: usize,
    /// 自动列出的各个来源
    pub sources: Vec<RemoteSource>,
    pub recent: usize,
    pub loose: usize,
    pub tree: Vec<TreeRow>,
    /// 按连接方式筛选的一行；只有一种时是空的
    pub ways: Vec<WayTab>,
    /// 照哪种筛的；没筛是空的
    pub way: String,
    pub sections: Vec<Section>,
    /// 搜索框里是 `用户名@主机地址`：回车直接连它
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct: Option<String>,
}

/// 左边选中的是哪一项：`all`、`recent`、`loose`、分组的 id 或来源（`插件/编号`）。自动列出的只在前两项和
/// 它自己的来源里。
fn scoped<'a>(
    store: &'a Store,
    tree: GroupTree,
    scope: &str,
    recent: &[(String, u64)],
) -> Vec<&'a Host> {
    let own = store.hosts.iter();
    match scope {
        "recent" => (recent.iter())
            .filter_map(|(id, _)| store.host(id))
            .collect(),
        "loose" => own.filter(|host| loose(tree, host)).collect(),
        group if tree.get(group).is_some() => {
            let ids = tree.subtree(group);
            own.filter(|host| host.group.as_deref().is_some_and(|id| ids.contains(&id)))
                .collect()
        }
        source if source.contains('/') => (store.found.iter())
            .filter(|found| found.id == source)
            .flat_map(|found| &found.hosts)
            .collect(),
        _ => store.every_host().collect(),
    }
}

/// 不在哪个分组里。
fn loose(tree: GroupTree, host: &Host) -> bool {
    (host.group.as_deref()).is_none_or(|id| tree.get(id).is_none())
}

/// 搜索框里的字是不是一个能直接连的地址（`用户名@主机地址`，可以带端口）。
pub fn direct_target(text: &str) -> Option<Target> {
    let text = text.trim();
    if text.contains(char::is_whitespace) || !text.contains('@') || !Target::well_formed(text) {
        return None;
    }
    let target = Target::parse(text);
    let ok = !target.host.is_empty()
        && !target.user.is_empty()
        && (target.port.is_empty() || target.port_ok());
    ok.then_some(target)
}

/// 「地址」一栏写的。
fn address(store: &Store, host: &Host) -> String {
    match &host.connect {
        Some(connect) => connect.address.clone(),
        None => shown_address(&target_of(store, host)),
    }
}

/// 主机的用户、地址、端口：没写用户的沿用分组的。
fn target_of(store: &Store, host: &Host) -> Target {
    let resolved = store.resolved(&host.id);
    Target::parse(resolved.as_ref().unwrap_or(host).shown_target())
}

/// 连接路径写给人看（同电脑版 `ssh_route_name`）：自动、直连、发起连接的这台、经哪台。
fn route_name(store: &Store, route: &str, me: &str, me_name: &str) -> String {
    match route {
        AUTO => tr("自动").to_string(),
        DIRECT => tr("直连").to_string(),
        machine if machine == me => me_name.to_string(),
        machine => tf!(
            "经 {m}",
            m = store
                .machine_name(machine)
                .unwrap_or_else(|| machine.to_string())
        ),
    }
}

/// 主机卡片上的路径标记（同电脑版 `route::tag`）：经别的电脑的写它的名称，固定的写固定的那条；自动直连
/// 的没有。返回（文字、固定了没有、提示）。`me_name` 是发起连接的这台的名称。
fn route_tag(store: &Store, host: &Host, me: &str, me_name: &str) -> (String, bool, String) {
    let machine = Some(me).filter(|me| !me.is_empty());
    let (pin, via) = store.route_now(&host.id, machine);
    let name_of = |id: &str| store.machine_name(id).unwrap_or_else(|| id.to_string());
    let text = match (&via, pin.as_deref()) {
        (Some(via), _) => name_of(via),
        (None, Some(pin)) => route_name(store, pin, me, me_name),
        (None, None) => return (String::new(), false, String::new()),
    };
    let mut path = vec![me_name.to_string()];
    path.extend(via.as_deref().map(name_of));
    if let Ok((_, jumps)) = store.host_route(&host.id) {
        path.extend(jumps.into_iter().map(|jump| jump.name));
    }
    path.push(host.name.clone());
    let path = path.join(" → ");
    let tip = match (pin.is_some(), via.is_some()) {
        (true, true) => tf!("经由 {path} · 已固定", path),
        (true, false) => tr("已固定").to_string(),
        (false, _) => tf!("经由 {path}", path),
    };
    (text, pin.is_some(), tip)
}

impl Board {
    /// 列表里的 SSH 终端，按主机分（主机名排）；`open` 是开着的文件、网页视图。
    pub fn ssh_terms(&self, online: bool, ended: &[Ended], open: &[OpenView]) -> Vec<TermHost> {
        let store = self.store();
        let tree = store.group_tree();
        let mut hosts: Vec<TermHost> = Vec::new();
        // 主机移除了的不留。自动列出的（编号带点）等它的来源列出来
        let kept: Vec<Ended> = (ended.iter())
            .filter(|gone| {
                let id = parse_key(&gone.key).map_or(gone.brief.host.as_str(), |(host, _)| host);
                id.contains('.') || store.host(id).is_some()
            })
            .cloned()
            .collect();
        for info in &ssh_infos(self.infos(), &kept) {
            let (host, number) = match parse_key(&info.key) {
                Some((host, number)) => (host.to_string(), number),
                None => match &info.ssh {
                    Some(brief) => (brief.host.clone(), 1),
                    None => continue,
                },
            };
            let (state, reason) = state_of(info, online);
            let named = !info.name.trim().is_empty();
            let row = TermRow {
                term: info.term.clone(),
                host: host.clone(),
                number,
                view: "terminal".to_string(),
                label: match named {
                    true => info.name.trim().to_string(),
                    false => tf!("终端 {n}", n = number.to_string()),
                },
                named,
                state,
                reason,
                record: info.ssh.as_ref().and_then(|brief| brief.record.clone()),
            };
            self.group_of(&mut hosts, tree, &host).terms.push(row);
        }
        for view in open {
            let group = self.group_of(&mut hosts, tree, &view.host);
            // 主机上有终端的，它的文件、网页在终端的那一行里
            if group.many && !group.terms.is_empty() {
                continue;
            }
            let named = group.way.views.iter().find(|one| one.id == view.view);
            let row = TermRow {
                term: (group.terms.first())
                    .map(|row| row.term.clone())
                    .unwrap_or_default(),
                host: view.host.clone(),
                number: 1,
                view: view.view.clone(),
                label: named.map(|one| one.name.clone()).unwrap_or_default(),
                named: false,
                state: view.state,
                reason: view.reason.clone(),
                record: None,
            };
            group.terms = vec![row];
        }
        for host in hosts.iter_mut().filter(|host| !host.many) {
            let name = match host.way.name.is_empty() {
                true => host.way.missing.clone(),
                false => host.way.name.clone(),
            };
            for row in host.terms.iter_mut().filter(|row| !row.named) {
                row.label = name.clone();
            }
        }
        for host in &mut hosts {
            host.terms.sort_by_key(|row| row.number);
        }
        hosts.sort_by_key(|host| host.name.to_lowercase());
        hosts
    }

    /// `hosts` 里主机 `id` 的那一组，没有就加上。
    fn group_of<'a>(
        &self,
        hosts: &'a mut Vec<TermHost>,
        tree: GroupTree,
        id: &str,
    ) -> &'a mut TermHost {
        let at = hosts.iter().position(|group| group.id == id);
        let at = at.unwrap_or_else(|| {
            let known = self.store().host(id);
            let way = match known {
                Some(known) => remote::host_way(self.machine(), known),
                None => HostWay::default(),
            };
            hosts.push(TermHost {
                id: id.to_string(),
                name: known.map_or_else(|| id.to_string(), |known| known.name.clone()),
                color: known.map(|known| host_hex(tree, known)).unwrap_or_default(),
                many: known.is_none() || way.views.first().is_some_and(|one| one.id == "terminal"),
                way,
                terms: Vec::new(),
            });
            hosts.len() - 1
        });
        &mut hosts[at]
    }

    /// 打开着的主机 `id` 的顶栏。
    pub fn ssh_head(&self, id: &str) -> Option<HostHead> {
        let store = self.store();
        let host = store.host(id)?;
        Some(HostHead {
            id: host.id.clone(),
            name: host.name.clone(),
            address: address(store, host),
            color: host_hex(store.group_tree(), host),
            own: store.found_by(id).is_none(),
            way: remote::host_way(self.machine(), host),
        })
    }

    /// 连主机 `id` 依次经过的跳板机的名称。
    fn jumps(&self, id: &str) -> Vec<String> {
        let store = self.store();
        let host = store.host(id).into_iter();
        host.flat_map(|host| remote::jumps(store, self.machine(), host))
            .map(|jump| jump.name)
            .collect()
    }

    /// 终端页：会话名 `key`（列表里没有的看 `ended`）；`origin` 是发起连接的这台的名称。
    pub fn ssh_page(
        &self,
        key: &str,
        origin: &str,
        online: bool,
        ended: &[Ended],
    ) -> Option<TermPage> {
        let infos = ssh_infos(self.infos(), ended);
        let info = infos.iter().find(|info| info.key == key)?;
        let (host, number) = parse_key(&info.key)?;
        let store = self.store();
        let known = store.host(host);
        let (state, reason) = state_of(info, online);
        let brief = info.ssh.clone().unwrap_or_default();
        let name = known.map_or_else(|| host.to_string(), |known| known.name.clone());
        let graph = match state {
            TermState::Connecting | TermState::Failed => {
                let mut chain = self.jumps(host);
                chain.push(name.clone());
                graph(
                    &brief.route,
                    origin,
                    &chain,
                    brief.stage,
                    state == TermState::Failed,
                )
            }
            _ => Vec::new(),
        };
        let through = brief.route.is_empty() || brief.route.iter().any(|path| path.tcp == Leg::Ok);
        let named = !info.name.trim().is_empty();
        Some(TermPage {
            term: info.term.clone(),
            host: host.to_string(),
            number,
            label: match named {
                true => info.name.trim().to_string(),
                false => tf!("终端 {n}", n = number.to_string()),
            },
            named,
            address: known.map(|known| address(store, known)).unwrap_or_default(),
            path: self.ssh_path(&info.term),
            show_reason: !reason.is_empty() && through,
            state,
            reason,
            lost: brief.lost.clone(),
            record: brief.record.clone(),
            own: known.is_some() && store.found_by(host).is_none(),
            way: known
                .map(|known| remote::host_way(self.machine(), known))
                .unwrap_or_default(),
            graph,
            name,
        })
    }

    /// 主机 `id` 开着的终端数（同电脑版左栏列着的：连着、正在连、断开了的都算）。
    fn live(&self, id: &str, _online: bool) -> usize {
        self.infos()
            .filter(|info| info.kind == SessionKind::Ssh)
            .filter(|info| parse_key(&info.key).is_some_and(|(host, _)| host == id))
            .count()
    }

    /// 主机页：`scope` 是左边选中的那一项，`search` 是搜索框里的字（有字时在全部主机里找），`way` 是只看哪种连接
    /// 方式（空的是全部，列着的里面没有这种时不筛），`me_name` 是发起连接的这台的名称。
    pub fn ssh_hosts(
        &self,
        (scope, search, way): (&str, &str, &str),
        online: bool,
        me_name: &str,
    ) -> HostsView {
        let store = self.store();
        let tree = store.group_tree();
        let sources = remote::sources(store, self.machine());
        let source_of = |host: &Host| {
            let source = store.found_by(&host.id);
            source.and_then(|found| sources.iter().find(|one| one.id == found.id))
        };
        let mut recent: Vec<(String, u64)> = (store.every_host())
            .filter_map(|host| Some((host.id.clone(), store.recent_of(&host.id)?)))
            .collect();
        recent.sort_by_key(|(_, at)| std::cmp::Reverse(*at));
        recent.truncate(RECENT_MAX);
        let card = |host: &Host| {
            let (route, pinned, tip) = match host.connect {
                Some(_) => Default::default(),
                None => route_tag(store, host, self.machine(), me_name),
            };
            let found = store.found_by(&host.id);
            let way = remote::host_way(self.machine(), host);
            HostCard {
                id: host.id.clone(),
                name: host.name.clone(),
                address: address(store, host),
                color: host_hex(tree, host),
                live: self.live(&host.id, online),
                look: remote::look(host, &way),
                way,
                source: found.map(|found| found.id.clone()).unwrap_or_default(),
                off: found.is_some_and(|found| found.off.contains(&host.id)),
                route,
                pinned,
                tip,
            }
        };
        let look_of = |host: &Host| remote::look(host, &remote::host_way(self.machine(), host));
        let text = search.trim().to_lowercase();
        let scope = match scope {
            group
                if !["", "all", "recent", "loose"].contains(&group)
                    && tree.get(group).is_none()
                    && !sources.iter().any(|one| one.id == group) =>
            {
                "all"
            }
            scope => scope,
        };
        let listed: Vec<&Host> = match text.is_empty() {
            true => scoped(store, tree, scope, &recent),
            false => (store.every_host())
                .filter(|host| {
                    let path = (host.group.as_deref())
                        .filter(|id| tree.get(id).is_some())
                        .map(|id| tree.path(id, " "))
                        .unwrap_or_default();
                    let used = match host.connect {
                        Some(_) => String::new(),
                        None => target_of(store, host).compose(),
                    };
                    let look = look_of(host);
                    let source = source_of(host).map_or("", |one| &one.name);
                    let kind = [&*look.way, &look.system, remote::mark_name(&look)];
                    [&*host.name, host.shown_target(), &used, &path, source]
                        .into_iter()
                        .chain(kind)
                        .collect::<Vec<_>>()
                        .iter()
                        .any(|field| field.to_lowercase().contains(&text))
                })
                .collect(),
        };
        let kinds: Vec<String> = listed.iter().map(|host| look_of(host).way).collect();
        let ways = remote::way_tabs(kinds.iter().map(String::as_str));
        let way = (ways.iter().find(|tab| tab.id == way)).map_or("", |_| way);
        let listed: Vec<&Host> = (listed.into_iter().zip(&kinds))
            .filter(|(_, kind)| way.is_empty() || *kind == way)
            .map(|(host, _)| host)
            .collect();
        // 分段（同电脑版）：「最近」和一个来源的按列出的顺序一段、没有段头（标题是空的）；搜索时在全部主机
        // 里按分组分段；别的按选中的那一项分段。自动列出的一个来源一段，排在最后
        let searching = !text.is_empty();
        let sections = match (searching, scope) {
            (false, scope) if scope == "recent" || scope.contains('/') => vec![Section {
                source: Some(scope)
                    .filter(|scope| scope.contains('/'))
                    .unwrap_or("")
                    .to_string(),
                hosts: listed.iter().copied().map(card).collect(),
                ..Section::default()
            }],
            (_, scope) => {
                let under =
                    Some(scope).filter(|scope| !searching && !["", "all", "loose"].contains(scope));
                let order: Vec<&Group> = match under {
                    Some(id) => tree.get(id).into_iter().chain(tree.below(id)).collect(),
                    None if !searching && scope == "loose" => Vec::new(),
                    None => tree.walk().into_iter().map(|(group, _)| group).collect(),
                };
                let mut out = Vec::new();
                for group in order {
                    let mine: Vec<HostCard> = (listed.iter().copied())
                        .filter(|host| host.group.as_deref() == Some(group.id.as_str()))
                        .map(card)
                        .collect();
                    if mine.is_empty() {
                        continue;
                    }
                    let title = match Some(group.id.as_str()) == under {
                        true => group.name.clone(),
                        false => tree.path_under(&group.id, under, PATH_SEP),
                    };
                    out.push(Section {
                        group: group.id.clone(),
                        title,
                        hosts: mine,
                        ..Section::default()
                    });
                }
                if under.is_none() {
                    let loose: Vec<HostCard> = (listed.iter().copied())
                        .filter(|host| loose(tree, host) && source_of(host).is_none())
                        .map(card)
                        .collect();
                    if !loose.is_empty() {
                        out.push(Section {
                            title: tr("未分组").to_string(),
                            hosts: loose,
                            ..Section::default()
                        });
                    }
                    for source in &sources {
                        let mine: Vec<HostCard> = (listed.iter().copied())
                            .filter(|host| source_of(host).is_some_and(|one| one.id == source.id))
                            .map(card)
                            .collect();
                        if !mine.is_empty() {
                            out.push(Section {
                                source: source.id.clone(),
                                title: source.name.clone(),
                                hosts: mine,
                                ..Section::default()
                            });
                        }
                    }
                }
                out
            }
        };
        let count = |id: &str| {
            let ids = tree.subtree(id);
            (store.hosts.iter())
                .filter(|host| host.group.as_deref().is_some_and(|g| ids.contains(&g)))
                .count()
        };
        HostsView {
            total: store.every_host().count(),
            recent: recent.len(),
            loose: (store.hosts.iter())
                .filter(|host| loose(tree, host))
                .count(),
            tree: (tree.walk().into_iter())
                .map(|(group, depth)| TreeRow {
                    id: group.id.clone(),
                    name: group.name.clone(),
                    depth,
                    count: count(&group.id),
                    color: group_hex(tree, &group.id),
                    parent: !tree.children(Some(&group.id)).is_empty(),
                })
                .collect(),
            ways,
            way: way.to_string(),
            sections,
            sources,
            direct: direct_target(search).map(|target| shown_address(&target)),
        }
    }
}

/// 连接路径的一个选项。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RouteChoice {
    /// 存进 [`Host::route`] 的；`None` 是不固定（自动，或沿用分组）
    pub value: Option<String>,
    pub name: String,
    pub sub: String,
}

/// 一条路径上次的结果：「用时 1.4 秒 · 3 分钟前」「超时 · 昨天」（同电脑版）。
fn tried_text(tried: &fr_core::store::RouteTry, now: u64) -> String {
    let when = fr_core::task_text::ago(tried.at / 1000, now);
    match tried.ok {
        true if tried.took < 1000 => tf!("用时 {ms} 毫秒 · {d}", ms = tried.took.max(1), d = when),
        true => tf!(
            "用时 {s} 秒 · {d}",
            s = format!("{:.1}", tried.took as f64 / 1000.0),
            d = when
        ),
        false => {
            // 「超时（3 秒）」只留「超时」
            let said = tried
                .said
                .split(['（', '('])
                .next()
                .unwrap_or_default()
                .trim();
            let said = match said.is_empty() {
                true => tr("未连接").to_string(),
                false => said.to_string(),
            };
            tf!("{why} · {d}", why = said, d = when)
        }
    }
}

/// 主机详情里「连接路径」的选项（同电脑版 `route::choices`）。
fn route_choices(store: &Store, host: &Host, me: &str, now: u64) -> Vec<RouteChoice> {
    let inherit = (host.group.as_deref()).and_then(|group| route_inherited(store, group));
    let inherit = inherit.map(|(value, group)| tf!("沿用分组：{value}（{group}）", value, group));
    route_list(
        store,
        me,
        now,
        inherit,
        host.route.as_deref(),
        Some(&host.id),
    )
}

/// 分组 `group`（含上级）固定的连接路径：说法、固定在哪个分组。
fn route_inherited(store: &Store, group: &str) -> Option<(String, String)> {
    let tree = store.group_tree();
    let (value, from) = tree.value(group, GroupField::Route)?;
    let value = match value {
        DIRECT => tr("直连").to_string(),
        AUTO => tr("自动").to_string(),
        machine => tf!(
            "经 {m}",
            m = store
                .machine_name(machine)
                .unwrap_or_else(|| machine.to_string())
        ),
    };
    Some((value, from.name.clone()))
}

/// 「连接路径」的选项：`inherit` 是不固定时沿用的（说法），`current` 是现在固定的；`host` 是主机（分组的没有
/// 各条上次的结果）。
fn route_list(
    store: &Store,
    me: &str,
    now: u64,
    inherit: Option<String>,
    current: Option<&str>,
    host: Option<&str>,
) -> Vec<RouteChoice> {
    let tries = host.and_then(|host| store.route_tries(host, me));
    let name_of = |machine: &str| {
        store
            .machine_name(machine)
            .unwrap_or_else(|| machine.to_string())
    };
    let result = |key: &str| match (host, tries.and_then(|tries| tries.get(key))) {
        (None, _) => String::new(),
        (_, Some(tried)) => tried_text(tried, now),
        (_, None) => tr("尚未使用").to_string(),
    };
    let auto_sub = match host.map(|host| store.last_route(host, me)) {
        None => String::new(),
        Some(None) => tr("先直连，不通再经其他主机").to_string(),
        Some(Some(DIRECT)) => tr("当前直连").to_string(),
        Some(Some(machine)) => tf!("当前经 {m}", m = name_of(machine)),
    };
    let auto = |value: Option<String>| RouteChoice {
        value,
        name: tr("自动").to_string(),
        sub: auto_sub.clone(),
    };
    let mut list = match inherit {
        Some(inherit) => vec![
            RouteChoice {
                value: None,
                name: inherit,
                sub: String::new(),
            },
            auto(Some(AUTO.to_string())),
        ],
        None => vec![auto(None)],
    };
    list.push(RouteChoice {
        value: Some(DIRECT.to_string()),
        name: tr("直连").to_string(),
        sub: result(DIRECT),
    });
    // 经名单里的别的电脑（认得出是哪台的）
    let mut peers: Vec<(String, String)> = (store.servers.iter())
        .filter_map(|server| Some((server.machine.clone()?, server.name.clone())))
        .filter(|(machine, _)| machine != me)
        .collect();
    if let Some(now) = current.filter(|now| ![AUTO, DIRECT].contains(now))
        && !peers.iter().any(|(machine, _)| machine == now)
    {
        peers.push((now.to_string(), name_of(now)));
    }
    for (machine, name) in peers {
        let sub = result(&machine);
        list.push(RouteChoice {
            value: Some(machine),
            name: tf!("经 {m}", m = name),
            sub,
        });
    }
    list
}

/// 主机详情。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HostDetail {
    pub id: String,
    pub name: String,
    pub color: String,
    pub live: usize,
    pub way: HostWay,
    pub look: HostLook,
    /// 「系统」能选的标志；不能改的（自动列出的）是空的
    pub marks: Vec<MarkChoice>,
    /// 哪个来源列出来的（只读）；自己加的是空的
    pub source: String,
    /// 各行；`from` 是沿用自哪个分组或来源
    pub rows: Vec<RemoteRow>,
    pub route: Option<String>,
    /// 能固定的路径；不能固定的（插件连的、自动列出的）是空的
    pub routes: Vec<RouteChoice>,
    /// 要依次经过的：发起连接的这台、跳板机、它自己
    pub stops: Vec<String>,
    /// `stops` 的第二站是经的那台电脑（不是跳板机）
    pub via: bool,
    /// 经它的端口转发：id、名称（没起名的写端口和目标）、种类
    pub forwards: Vec<[String; 3]>,
    /// 「上次连接 3 分钟前」「从未连接」（编辑主机页的卡片）
    pub last: String,
}

impl Board {
    /// 主机 `id` 的详情；`host_name` 是发起连接的这台的名称，`now` 是现在（Unix 秒），`stored` 是它存着的
    /// 密码类。
    pub fn ssh_detail(
        &self,
        id: &str,
        host_name: &str,
        now: u64,
        online: bool,
        stored: &Stored,
    ) -> Option<HostDetail> {
        let store = self.store();
        let host = store.host(id)?;
        let found = store.found_by(id);
        let source = found
            .map(|found| found.shown().to_string())
            .unwrap_or_default();
        let resolved = store.resolved(id).unwrap_or_else(|| host.clone());
        let (own, used) = (
            Target::parse(host.shown_target()),
            Target::parse(resolved.shown_target()),
        );
        let tree = store.group_tree();
        let group = host.group.as_deref().and_then(|id| tree.get(id));
        let from = |field: GroupField, inherits: bool| -> String {
            match group.filter(|_| inherits) {
                Some(group) => tree
                    .value(&group.id, field)
                    .map(|(_, from)| from.name.clone())
                    .unwrap_or_default(),
                None => String::new(),
            }
        };
        let name_of = |id: &str| {
            store
                .host(id)
                .map_or_else(|| id.to_string(), |host| host.name.clone())
        };
        let key_name = |id: &str| {
            store
                .key(id)
                .map_or_else(|| id.to_string(), |key| key.name.clone())
        };
        let own_key = host.key.is_some()
            || group.is_some_and(|group| tree.value(&group.id, GroupField::Key).is_some());
        let auth = match (host.password_auth, resolved.key.as_deref(), own_key) {
            (true, _, _) => tr("密码").to_string(),
            (false, Some(id), true) => tf!("密钥 {file}", file = key_name(id)),
            (false, _, _) => tr("默认密钥和 ssh-agent").to_string(),
        };
        let way = remote::host_way(self.machine(), host);
        let look = remote::look(host, &way);
        let row = RemoteRow::new;
        let mut rows = Vec::new();
        if let Some(found) = found {
            let off = found.off.contains(&host.id);
            rows.push(row(tr("来源"), source.clone(), String::new()));
            let state = tr(if off { "离线" } else { "在线" });
            rows.push(row(tr("状态"), state.to_string(), String::new()));
        }
        rows.extend(remote::look_rows(&look, found.is_some()));
        match host.connect {
            Some(_) => rows.extend(remote::rows(self.machine(), host, stored)),
            None => {
                // 列出来的：用户名、密钥是来源的设置里填的
                let given = |given: bool| match given {
                    true => source.clone(),
                    false => String::new(),
                };
                rows.push(row(tr("主机地址"), used.host.clone(), String::new()));
                let port = match used.port.is_empty() {
                    true => "22".to_string(),
                    false => used.port.clone(),
                };
                rows.push(row(tr("端口"), port, String::new()));
                let user = match used.user.is_empty() {
                    true => tr("默认").to_string(),
                    false => used.user.clone(),
                };
                let inherits = own.user.is_empty() && !used.user.is_empty();
                let of = match found {
                    Some(_) => given(!used.user.is_empty()),
                    None => from(GroupField::User, inherits),
                };
                rows.push(row(tr("用户名"), user, of));
                let of = match found {
                    Some(_) => given(host.key.is_some()),
                    None => from(GroupField::Key, !host.password_auth && host.key.is_none()),
                };
                rows.push(row(tr("登录方式"), auth, of));
                rows.extend(remote::login_row(self.machine(), host, stored));
            }
        }
        // 缺插件的不知道能不能经跳板机
        let jumps =
            way.missing.is_empty() && (host.connect.is_none() || !self.jumps(id).is_empty());
        if jumps && found.is_none() {
            let jump = resolved.jump.as_deref();
            let of = from(GroupField::Jump, host.jump.is_none() && jump.is_some());
            let name = jump.map_or_else(|| tr("无").to_string(), name_of);
            rows.push(row(tr("跳板机"), name, of));
        }
        if found.is_none() {
            let group = group.map_or_else(
                || tr("未分组").to_string(),
                |group| tree.path(&group.id, FIELD_SEP),
            );
            rows.push(row(tr("分组"), group, String::new()));
        }
        if way.missing.is_empty() {
            let last = match store.recent_of(id) {
                Some(at) => fr_core::task_text::ago(at, now),
                None => tr("从未连接").to_string(),
            };
            rows.push(row(tr("上次连接"), last, String::new()));
        }
        if let Some(note) = host.note.as_ref().filter(|note| !note.trim().is_empty()) {
            rows.push(row(tr("备注"), note.clone(), String::new()));
        }
        let me = self.machine();
        let via = match host.connect {
            Some(_) => None,
            None => store.route_now(id, Some(me).filter(|me| !me.is_empty())).1,
        };
        let mut stops = vec![host_name.to_string()];
        let through = via.is_some();
        if let Some(via) = via {
            stops.push(store.machine_name(&via).unwrap_or(via));
        }
        stops.extend(self.jumps(id));
        stops.push(host.name.clone());
        let last = match store.recent_of(id) {
            Some(at) => tf!("上次连接 {when}", when = fr_core::task_text::ago(at, now)),
            None => tr("从未连接").to_string(),
        };
        Some(HostDetail {
            last,
            id: host.id.clone(),
            name: host.name.clone(),
            color: host_hex(tree, host),
            live: self.live(id, online),
            rows,
            route: host.route.clone(),
            routes: match found.is_some() || host.connect.is_some() {
                true => Vec::new(),
                false => route_choices(store, host, me, now),
            },
            source: found.map(|found| found.id.clone()).unwrap_or_default(),
            marks: match found {
                Some(_) => Vec::new(),
                None => remote::mark_choices(host),
            },
            look,
            way,
            stops,
            via: through,
            forwards: (store.forwards.iter())
                .filter(|forward| forward.host == id)
                .map(|forward| {
                    let label = match forward.name.trim() {
                        "" => forward_rule(forward),
                        name => name.to_string(),
                    };
                    [
                        forward.id.clone(),
                        label,
                        forward_kind(forward.kind).to_string(),
                    ]
                })
                .collect(),
        })
    }
}

/// 端口转发的种类（同电脑版）。
pub fn forward_kind(kind: fr_core::store::ForwardKind) -> &'static str {
    use fr_core::store::ForwardKind;
    match kind {
        ForwardKind::Local => tr("本地"),
        ForwardKind::Remote => tr("远程"),
        ForwardKind::Dynamic => tr("动态"),
    }
}

/// 没起名字的转发显示成什么：端口和目标（同电脑版）。
pub fn forward_rule(forward: &fr_core::store::Forward) -> String {
    match forward.kind {
        fr_core::store::ForwardKind::Dynamic => format!("{} SOCKS5", forward.port),
        _ => format!("{} → {}", forward.port, forward.target),
    }
}

/// 密钥页的一行。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct KeyRow {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub fingerprint: String,
    pub public: String,
    pub encrypted: bool,
    /// 实际用它的主机数（沿用分组的也算）
    pub used: usize,
}

/// 端口转发页的一行。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ForwardRow {
    pub id: String,
    /// 起的名字；没起的写端口和目标
    pub label: String,
    pub name: String,
    pub kind: fr_core::store::ForwardKind,
    pub kind_name: String,
    pub host: String,
    pub port: u16,
    pub target: String,
    /// 监听在打开它的电脑上：网页开不了
    pub client: bool,
    pub on: bool,
    /// 经过的几台：名称、后面跟的（端口、目标），监听的一端在最前（同电脑版）
    pub hops: Vec<[String; 2]>,
}

impl Board {
    pub fn ssh_key_rows(&self) -> Vec<KeyRow> {
        let store = self.store();
        // 套上分组以后用它登录的（密码登录的不算，同电脑版）
        let used = |id: &str| {
            (store.every_host())
                .filter_map(|host| store.resolved(&host.id))
                .filter(|host| !host.password_auth && host.key.as_deref() == Some(id))
                .count()
        };
        (store.keys.iter())
            .map(|key| KeyRow {
                id: key.id.clone(),
                name: key.name.clone(),
                kind: key.kind.clone(),
                fingerprint: key.fingerprint.clone(),
                public: key.public.clone(),
                encrypted: key.encrypted,
                used: used(&key.id),
            })
            .collect()
    }

    /// 端口转发页：`origin` 是保存、开着它们的这台的名称。
    pub fn ssh_forward_rows(&self, origin: &str) -> Vec<ForwardRow> {
        let store = self.store();
        (store.forwards.iter())
            .map(|forward| {
                let hops = forward_hops(store, forward, origin);
                ForwardRow {
                    id: forward.id.clone(),
                    label: match forward.name.trim() {
                        "" => forward_rule(forward),
                        name => name.to_string(),
                    },
                    name: forward.name.clone(),
                    kind: forward.kind,
                    kind_name: forward_kind(forward.kind).to_string(),
                    host: forward.host.clone(),
                    port: forward.port,
                    target: forward.target.clone(),
                    client: forward.client,
                    on: forward.on,
                    hops,
                }
            })
            .collect()
    }
}

/// 一条转发经过哪几台：名称、后面跟的（端口、目标），监听的一端在最前（同电脑版 `hops`）。
fn forward_hops(
    store: &Store,
    forward: &fr_core::store::Forward,
    origin: &str,
) -> Vec<[String; 2]> {
    use fr_core::store::ForwardKind;
    let host = store
        .host(&forward.host)
        .map_or_else(|| forward.host.clone(), |h| h.name.clone());
    let listen = format!(":{}", forward.port);
    let target = match forward.kind {
        ForwardKind::Dynamic => "SOCKS5".to_string(),
        _ => forward.target.clone(),
    };
    match (forward.kind, forward.client) {
        (ForwardKind::Remote, _) => vec![[host, listen], [origin.to_string(), target]],
        (_, false) => vec![[origin.to_string(), listen], [host, target]],
        (_, true) => vec![
            [tr("打开它的电脑").to_string(), listen],
            [origin.to_string(), String::new()],
            [host, target],
        ],
    }
}

/// 添加、编辑端口转发时填的：填全、填对了是要经过的几台（同电脑版 `forward_typed` 加路径预览），不然 None。
pub fn check_forward(
    store: &Store,
    form: &fr_core::store::Forward,
    origin: &str,
) -> Option<Vec<[String; 2]>> {
    use fr_core::store::ForwardKind;
    store.host(&form.host)?;
    (form.port != 0).then_some(())?;
    let target = match form.kind {
        ForwardKind::Dynamic => String::new(),
        _ => fr_core::store::forward_target(&form.target)?,
    };
    let old = store.forwards.iter().find(|forward| forward.id == form.id);
    let forward = fr_core::store::Forward {
        target,
        client: old.is_some_and(|old| old.client) && form.kind != ForwardKind::Remote,
        ..form.clone()
    };
    Some(forward_hops(store, &forward, origin))
}

/// 存一条端口转发（新建的 `id` 是空的）：填得不对的报原因。
pub fn save_forward(
    store: &Store,
    form: &fr_core::store::Forward,
    millis: u64,
    salt: u16,
) -> Result<Op, String> {
    use fr_core::store::ForwardKind;
    if store.host(&form.host).is_none() {
        return Err(tr("选择主机").to_string());
    }
    if form.port == 0 {
        return Err(tr("端口须为 1～65535 的整数").to_string());
    }
    let target = match form.kind {
        ForwardKind::Dynamic => String::new(),
        _ => fr_core::store::forward_target(&form.target)
            .ok_or_else(|| tr("目标（地址:端口）").to_string())?,
    };
    let old = store.forwards.iter().find(|forward| forward.id == form.id);
    let forward = fr_core::store::Forward {
        id: match old {
            Some(old) => old.id.clone(),
            None => new_id(store, 'f', millis, salt),
        },
        name: form.name.trim().to_string(),
        target,
        // 网页建、改的都由这台主机开着（监听在打开它的电脑上的那种网页做不了）
        client: old.is_some_and(|old| old.client) && form.kind != ForwardKind::Remote,
        on: old.is_some_and(|old| old.on),
        ..form.clone()
    };
    Ok(Op::PutForward { forward })
}

/// 主机表单（新建是空的）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct HostForm {
    /// 新建是空的
    pub id: String,
    pub address: String,
    pub port: String,
    pub user: String,
    /// 用密码登录；不然用密钥
    pub password_auth: bool,
    /// 密钥的 id；空的用分组的或默认的
    pub key: String,
    pub name: String,
    pub group: String,
    pub jump: String,
    pub route: String,
    pub start_dir: String,
    pub run: String,
    pub note: String,
    pub forward_agent: bool,
}

/// 下拉里的一项。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Choice {
    pub id: String,
    pub name: String,
}

/// 分组下拉里的一项（同电脑版：菜单里按层级缩进写名称，按钮上写完整路径）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GroupChoice {
    pub id: String,
    pub name: String,
    /// 完整路径（「 / 」隔开）
    pub path: String,
    pub depth: usize,
}

/// 分组树里除了 `skip` 的各个分组，按树的先后。
fn group_choices(tree: GroupTree, skip: &[&str]) -> Vec<GroupChoice> {
    (tree.walk().into_iter())
        .filter(|(group, _)| !skip.contains(&group.id.as_str()))
        .map(|(group, depth)| GroupChoice {
            id: group.id.clone(),
            name: group.name.clone(),
            path: tree.path(&group.id, FIELD_SEP),
            depth,
        })
        .collect()
}

/// 密钥下拉里的一项：`encrypted` 是设了口令（用它才要填口令）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct KeyChoice {
    pub id: String,
    pub name: String,
    pub encrypted: bool,
}

/// 跳板机下拉里的一项（同电脑版 `JumpChoice`）：地址照存着的写，`via` 是连它要先经过的跳板机。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct JumpChoice {
    pub id: String,
    pub name: String,
    pub address: String,
    pub via: Vec<String>,
}

/// 打开表单要的：填好的值、各个下拉、留空时的说法。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FormView {
    pub form: HostForm,
    pub groups: Vec<GroupChoice>,
    pub keys: Vec<KeyChoice>,
    pub jumps: Vec<JumpChoice>,
    pub snippets: Vec<Choice>,
    pub hints: Hints,
}

/// 照选的分组写留空时的说法（同电脑版主机表单）。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Hints {
    /// 用户名留空用谁的
    pub user: String,
    /// 不选密钥时那一项
    pub key: String,
    /// 不选跳板机时那一项
    pub jump: String,
    /// 分组给的密钥（判断要不要填口令）；没有是空的
    pub key_id: String,
    /// 分组给的跳板机（不是这台自己）；没有是空的
    pub jump_id: String,
    /// 「连接路径」的选项：沿用分组（或自动）、自动、直连、经各台
    pub routes: Vec<RouteChoice>,
}

/// 照选的分组 `group` 写留空时的说法。`id` 是改的那台（新建是空的），`route` 是它现在固定的连接路径，
/// `me` 是发起连接的这台（机器标识），`home` 是它的名称。
fn hints(store: &Store, group: &str, id: &str, route: &str, me: &str, home: &str) -> Hints {
    let tree = store.group_tree();
    let value = |field| {
        Some(group)
            .filter(|group| tree.get(group).is_some())
            .and_then(|group| tree.value(group, field))
    };
    let user = match value(GroupField::User) {
        Some((user, from)) => tf!("留空沿用分组：{user}（{group}）", user, group = from.name),
        None => tf!("留空使用 {home} 的用户名", home),
    };
    let (key, key_id) = match value(GroupField::Key) {
        Some((key, from)) => (
            tf!(
                "沿用分组：{value}（{group}）",
                value = store.key(key).map_or(key, |found| found.name.as_str()),
                group = from.name
            ),
            key.to_string(),
        ),
        None => (tr("默认密钥和 ssh-agent").to_string(), String::new()),
    };
    let (jump, jump_id) = match value(GroupField::Jump).filter(|(jump, _)| *jump != id) {
        Some((jump, from)) => (
            tf!(
                "沿用分组：{value}（{group}）",
                value = store.host(jump).map_or(jump, |host| host.name.as_str()),
                group = from.name
            ),
            jump.to_string(),
        ),
        None => (tr("直接连接").to_string(), String::new()),
    };
    let inherit = value(GroupField::Route).map(|(value, from)| {
        tf!(
            "沿用分组：{value}（{group}）",
            value = route_name(store, value, me, home),
            group = from.name
        )
    });
    let current = Some(route).filter(|route| !route.is_empty());
    Hints {
        user,
        key,
        jump,
        key_id,
        jump_id,
        routes: route_list(store, me, 0, inherit, current, None),
    }
}

/// 表单右边连接路径的一站：`kind` 是 `origin`（发起连接的）、`via`（经的那台电脑）、`jump`（跳板机）、
/// `target`（目标主机）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FormStop {
    pub name: String,
    pub note: String,
    pub kind: &'static str,
}

impl Board {
    /// 主机表单：`id` 为空是新建（`group` 是新建时选好的分组）；`home` 是发起连接的这台的名称。
    pub fn ssh_form(&self, id: &str, group: &str, home: &str) -> FormView {
        let store = self.store();
        let tree = store.group_tree();
        let form = match store.host(id) {
            Some(host) => {
                let target = Target::parse(&host.destination);
                HostForm {
                    id: host.id.clone(),
                    address: target.host,
                    port: target.port,
                    user: target.user,
                    password_auth: host.password_auth,
                    key: host.key.clone().unwrap_or_default(),
                    name: host.name.clone(),
                    group: host
                        .group
                        .clone()
                        .filter(|g| tree.get(g).is_some())
                        .unwrap_or_default(),
                    jump: host.jump.clone().unwrap_or_default(),
                    route: host.route.clone().unwrap_or_default(),
                    start_dir: host.start_dir.clone().unwrap_or_default(),
                    run: host.run.clone().unwrap_or_default(),
                    note: host.note.clone().unwrap_or_default(),
                    forward_agent: host.forward_agent,
                }
            }
            // 新加的默认用密码登录（VPS 控制台给的多半是密码，同电脑版）
            None => HostForm {
                group: Some(group)
                    .filter(|g| tree.get(g).is_some())
                    .unwrap_or_default()
                    .to_string(),
                password_auth: true,
                ..HostForm::default()
            },
        };
        let me = self.machine();
        let hints = hints(store, &form.group, &form.id, &form.route, me, home);
        // 跳板机：同一张表里的别的主机，而且不经这台连接（不然绕圈，同电脑版 `can_jump`）
        let can_jump = |jump: &str| {
            jump != form.id
                && store
                    .host_route(jump)
                    .is_ok_and(|(_, via)| !via.iter().any(|host| host.id == form.id))
        };
        let jumps = (store.hosts.iter())
            .filter(|host| can_jump(&host.id))
            .map(|host| JumpChoice {
                id: host.id.clone(),
                name: host.name.clone(),
                address: host.shown_target().to_string(),
                via: (store.host_route(&host.id).ok())
                    .map(|(_, via)| via.into_iter().map(|jump| jump.name).collect())
                    .unwrap_or_default(),
            })
            .collect();
        FormView {
            groups: group_choices(tree, &[]),
            keys: (store.keys.iter())
                .map(|key| KeyChoice {
                    id: key.id.clone(),
                    name: key.name.clone(),
                    encrypted: key.encrypted,
                })
                .collect(),
            jumps,
            snippets: (store.snippets.iter())
                .map(|snippet| Choice {
                    id: snippet.id.clone(),
                    name: snippet.name.clone(),
                })
                .collect(),
            hints,
            form,
        }
    }

    /// 表单右边的连接路径（按表单现在填的，同电脑版 `HostForm::outline`），从发起连接的这台 `origin` 起：
    /// 经的那台电脑（固定的，没固定的按上次连通的预计）、跳板机、目标主机。
    pub fn ssh_form_stops(&self, form: &HostForm, origin: &str) -> Vec<FormStop> {
        let store = self.store();
        let tree = store.group_tree();
        let group = Some(form.group.as_str()).filter(|group| tree.get(group).is_some());
        let jump = Some(form.jump.trim().to_string())
            .filter(|jump| !jump.is_empty())
            .or_else(|| Some(tree.value(group?, GroupField::Jump)?.0.to_string()))
            .filter(|jump| *jump != form.id);
        let mut stops = vec![FormStop {
            name: origin.to_string(),
            note: tr("发起连接").to_string(),
            kind: "origin",
        }];
        // 经的那台：固定的；没固定（自动）的，改的是这台上次经的，新加的按同组主机最近一次连通的
        let me = self.machine();
        let pin = Some(form.route.trim().to_string())
            .filter(|route| !route.is_empty())
            .or_else(|| Some(tree.value(group?, GroupField::Route)?.0.to_string()));
        let (machine, note) = match pin.as_deref() {
            None | Some(AUTO) => {
                let last = match store.host(&form.id) {
                    Some(_) => store.last_route(&form.id, me).map(str::to_string),
                    None => (store.hosts.iter())
                        .filter(|host| host.group.as_deref() == group)
                        .filter_map(|host| store.route_tries(&host.id, me))
                        .flat_map(|tries| tries.iter().filter(|(_, tried)| tried.ok))
                        .max_by_key(|(_, tried)| tried.at)
                        .map(|(via, _)| via.clone()),
                };
                (last, tr("预计"))
            }
            Some(machine) => (Some(machine.to_string()), tr("已固定")),
        };
        if let Some(machine) = machine.filter(|machine| machine != DIRECT && machine != me) {
            stops.push(FormStop {
                name: store.machine_name(&machine).unwrap_or(machine),
                note: note.to_string(),
                kind: "via",
            });
        }
        if let Some((jump, before)) = jump.and_then(|jump| store.host_route(&jump).ok()) {
            for host in before.into_iter().chain([jump]) {
                stops.push(FormStop {
                    name: host.name,
                    note: tr("跳板机").to_string(),
                    kind: "jump",
                });
            }
        }
        let target = [form.name.trim(), form.address.trim()]
            .into_iter()
            .find(|text| !text.is_empty())
            .map_or_else(|| tr("目标主机").to_string(), str::to_string);
        // 说明写 `用户名@地址[:端口]`（同电脑版），地址没填就空着，不再写一遍「目标主机」
        let address = form.address.trim();
        let note = match address.is_empty() {
            true => String::new(),
            false => {
                let user = form.user.trim();
                let port = form.port.trim();
                let mut note = match user.is_empty() {
                    true => address.to_string(),
                    false => format!("{user}@{address}"),
                };
                if !port.is_empty() && port != "22" {
                    note.push(':');
                    note.push_str(port);
                }
                note
            }
        };
        stops.push(FormStop {
            name: target,
            note,
            kind: "target",
        });
        stops
    }

    /// 选了别的分组、连接路径：留空时的说法跟着变。`id` 是改的那台，`home` 是发起连接的这台的名称。
    pub fn ssh_hints(&self, group: &str, id: &str, route: &str, home: &str) -> Hints {
        hints(self.store(), group, id, route, self.machine(), home)
    }
}

/// 粘进主机地址的一整串拆成主机、用户名、端口（同电脑版 `split_pasted`）：`用户名@地址`、`地址:端口`、
/// `ssh://…`，和 `ssh 用户名@地址 -p 端口` 这样的整条命令。只有主机、拆不出别的，或者认不出来的返回 None。
pub fn split_pasted(text: &str) -> Option<Target> {
    let text = text.trim();
    let mut port = None;
    let mut destination = text;
    if let Some(args) = text.strip_prefix("ssh ") {
        let mut found = None;
        let mut words = args.split_whitespace();
        while let Some(word) = words.next() {
            match word.strip_prefix("-p") {
                Some("") => port = Some(words.next()?),
                Some(digits) if digits.chars().all(|c| c.is_ascii_digit()) => port = Some(digits),
                _ if word.starts_with('-') || found.is_some() => return None,
                _ => found = Some(word),
            }
        }
        destination = found?;
    }
    if destination.is_empty() || !Target::well_formed(destination) {
        return None;
    }
    let mut target = Target::parse(destination);
    if let Some(port) = port {
        target.port = port.to_string();
    }
    let split = !target.user.is_empty() || !target.port.is_empty() || destination != text;
    (split && !target.host.is_empty() && (target.port.is_empty() || target.port_ok()))
        .then_some(target)
}

// 存表单的结果：主机和要交给 `state.apply` 的改动；`moved` 是地址、用户名改了（存着的密码不再对）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Saved {
    pub id: String,
    pub op: Op,
    pub moved: bool,
}

impl Saved {
    /// 存一台主机 `host`，存着的密码照旧。
    pub fn of(host: Host) -> Saved {
        Saved {
            id: host.id.clone(),
            op: Op::PutHost { host },
            moved: false,
        }
    }
}

/// 新的 id：`<前缀><毫秒><4 位十六进制>`（同 `fr_core::ssh_import::new_ids`）。毫秒、随机数由界面给
/// （WebAssembly 里拿不到时钟和进程号），已有的往后数。
pub fn new_id(store: &Store, prefix: char, millis: u64, salt: u16) -> String {
    let used = |id: &str| {
        store.host(id).is_some()
            || store.group(id).is_some()
            || store.snippets.iter().any(|snippet| snippet.id == id)
            || store.forwards.iter().any(|forward| forward.id == id)
            || store.key(id).is_some()
            || store.servers.iter().any(|server| server.id == id)
    };
    let mut at = millis;
    loop {
        let id = format!("{prefix}{at}{salt:04x}");
        if !used(&id) {
            return id;
        }
        at += 1;
    }
}

/// 表单写成 id 是 `id` 的主机（校验同电脑版 `HostForm::collect`）。
fn form_host(store: &Store, form: &HostForm, id: &str) -> Result<Host, String> {
    let address = form.address.trim();
    if !address.is_empty() && !Target::well_formed(address) {
        return Err(tr("主机地址格式不正确").to_string());
    }
    let mut target = Target::parse(address);
    if !form.user.trim().is_empty() {
        target.user = form.user.trim().to_string();
    }
    if !form.port.trim().is_empty() {
        target.port = form.port.trim().to_string();
    }
    if target.port == "22" {
        target.port.clear();
    }
    if target.host.is_empty() {
        return Err(tr("请填写主机").to_string());
    }
    if !target.port.is_empty() && !target.port_ok() {
        return Err(tr("端口须为 1～65535 的整数").to_string());
    }
    let name = match form.name.trim() {
        "" => target.default_name(),
        name => name.to_string(),
    };
    let text = |value: &str| Some(value.trim().to_string()).filter(|value| !value.is_empty());
    Ok(Host {
        id: id.to_string(),
        name,
        destination: target.compose(),
        forward_agent: form.forward_agent,
        password_auth: form.password_auth,
        key: text(&form.key).filter(|key| store.key(key).is_some()),
        jump: text(&form.jump).filter(|jump| *jump != id && store.host(jump).is_some()),
        route: text(&form.route),
        group: text(&form.group).filter(|group| store.group(group).is_some()),
        note: text(&form.note),
        start_dir: text(&form.start_dir),
        run: text(&form.run).filter(|run| store.snippets.iter().any(|s| s.id == *run)),
        ..Host::default()
    })
}

/// 表单写成主机。改已有的：只把表单里改过的字段（和打开表单时的 `base` 比）套到现在存着的那台上，没动的
/// 字段保留别处刚改的值（同电脑版 `merge_edit`）。
pub fn save_form(
    store: &Store,
    form: &HostForm,
    base: Option<&HostForm>,
    millis: u64,
    salt: u16,
) -> Result<Saved, String> {
    let old = store.host(&form.id);
    let id = match old {
        Some(old) => old.id.clone(),
        None => new_id(store, 'h', millis, salt),
    };
    let mine = form_host(store, form, &id)?;
    let host = match (old, base.and_then(|base| form_host(store, base, &id).ok())) {
        (Some(old), Some(base)) => {
            let mut merged = old.clone();
            macro_rules! field {
                ($($f:ident),*) => {$(
                    if mine.$f != base.$f {
                        merged.$f = mine.$f.clone();
                    }
                )*};
            }
            field!(
                name,
                destination,
                forward_agent,
                password_auth,
                key,
                jump,
                route,
                group,
                note,
                start_dir,
                run
            );
            merged
        }
        _ => mine,
    };
    let moved = old.is_some_and(|old| old.destination != host.destination);
    Ok(Saved {
        id,
        op: Op::PutHost { host },
        moved,
    })
}

// 复制一台主机：名字后面加「副本」，id 另起。
pub fn duplicate(store: &Store, id: &str, millis: u64, salt: u16) -> Option<Saved> {
    let mut host = store.host(id)?.clone();
    host.id = new_id(store, 'h', millis, salt);
    host.name = tf!("{name} 副本", name = host.name);
    Some(Saved::of(host))
}

/// 搜索框里的 `用户名@主机地址`：表里有这个地址的用它，没有的新加一台。返回 id 和要加的（已有的是 None）。
pub fn direct_host(
    store: &Store,
    text: &str,
    millis: u64,
    salt: u16,
) -> Option<(String, Option<Op>)> {
    let target = direct_target(text)?;
    let destination = target.compose();
    if let Some(host) = store
        .hosts
        .iter()
        .find(|host| host.destination == destination)
    {
        return Some((host.id.clone(), None));
    }
    let id = new_id(store, 'h', millis, salt);
    let host = Host {
        id: id.clone(),
        name: target.default_name(),
        destination,
        ..Host::default()
    };
    Some((id, Some(Op::PutHost { host })))
}

/// 主机 `id` 再开一个终端用的会话名（序号接着已有的往后）；`existing` 是它连着、正在连的终端。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Slot {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub existing: Option<String>,
    pub key: String,
}

impl Board {
    pub fn ssh_slot(&self, id: &str) -> Slot {
        let mine: Vec<&TermInfo> = self
            .infos()
            .filter(|info| info.kind == SessionKind::Ssh)
            .filter(|info| parse_key(&info.key).is_some_and(|(owner, _)| owner == id))
            .filter(|info| info.alive)
            .collect();
        let existing = (mine.iter())
            .find(|info| state_of(info, true).0 == TermState::Connected)
            .or_else(|| mine.first())
            .map(|info| info.term.clone());
        let used: HashSet<String> = self.keys().into_iter().collect();
        let key = (1..)
            .map(|n| key_of(id, n))
            .find(|key| !used.contains(key))
            .unwrap_or_default();
        Slot { existing, key }
    }

    /// 会话 `term` 是远程页哪台主机的第几个终端。
    pub fn ssh_term_of(&self, term: &str) -> Option<(String, u32)> {
        let info = self.info(term)?;
        let (host, n) = parse_key(&info.key)?;
        Some((host.to_string(), n))
    }

    /// 主机 `host` 的第 `n` 个终端（地址里写的）。
    pub fn ssh_term_at(&self, host: &str, n: u32) -> Option<String> {
        let key = key_of(host, n);
        self.infos()
            .find(|info| info.kind == SessionKind::Ssh && info.key == key)
            .map(|info| info.term.clone())
    }

    /// 连着时经过的几台（这次经的电脑、跳板机，「 › 」隔开）；直连的是空的。
    pub fn ssh_path(&self, term: &str) -> String {
        let Some(info) = self.info(term) else {
            return String::new();
        };
        let Some((host, _)) = parse_key(&info.key) else {
            return String::new();
        };
        let via = (info.ssh.iter().flat_map(|brief| &brief.route))
            .find(|path| path.tcp == Leg::Ok && !path.via.is_empty())
            .map(|path| path.name.clone());
        via.into_iter()
            .chain(self.jumps(host))
            .collect::<Vec<_>>()
            .join(PATH_SEP)
    }
}

/// 分组表单。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupForm {
    pub id: String,
    pub name: String,
    pub parent: String,
    pub color: String,
    pub user: String,
    pub key: String,
    pub jump: String,
    /// 连接路径：空的沿用上级
    pub route: String,
}

/// 分组表单要的：值、上级能选的（不能是它自己和它下面的）、默认值留空时沿用的。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GroupView {
    /// `color` 是显示的颜色：没设自己的颜色时是沿用的那个
    pub form: GroupForm,
    /// 设了自己的颜色（没设的跟着上级变）
    pub own: bool,
    pub parents: Vec<GroupChoice>,
    pub colors: Vec<String>,
    /// 组里的主机数（含下面各级；新建是 0）
    pub count: usize,
    pub keys: Vec<Choice>,
    /// 能当跳板机的：这台主机上保存的各台
    pub jumps: Vec<Choice>,
    pub hints: GroupHints,
}

/// 分组表单里默认值留空时沿用上级的说法（同电脑版），和沿用的颜色。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GroupHints {
    pub user: String,
    pub key: String,
    pub jump: String,
    /// 上级的颜色；顶层是空的
    pub color: String,
}

/// 上级是 `parent`（顶层是空的）时默认值留空沿用什么。
fn group_hints(store: &Store, parent: &str) -> GroupHints {
    let tree = store.group_tree();
    let value = |field| {
        Some(parent)
            .filter(|parent| tree.get(parent).is_some())
            .and_then(|parent| tree.value(parent, field))
    };
    let user = match value(GroupField::User) {
        Some((value, from)) => tf!("留空沿用上级：{value}（{group}）", value, group = from.name),
        None => tr("未设置").to_string(),
    };
    let key = match value(GroupField::Key) {
        Some((key, from)) => tf!(
            "沿用上级：{value}（{group}）",
            value = store.key(key).map_or(key, |found| found.name.as_str()),
            group = from.name
        ),
        None => tr("默认密钥和 ssh-agent").to_string(),
    };
    let jump = match value(GroupField::Jump) {
        Some((jump, from)) => tf!(
            "沿用上级：{value}（{group}）",
            value = store.host(jump).map_or(jump, |host| host.name.as_str()),
            group = from.name
        ),
        None => tr("直接连接").to_string(),
    };
    GroupHints {
        user,
        key,
        jump,
        color: match tree.get(parent) {
            Some(_) => group_hex(tree, parent),
            None => String::new(),
        },
    }
}

impl Board {
    /// 分组表单里「连接路径」的选项：上级是 `parent`，现在固定的是 `current`；`me` 是发起连接的这台。
    pub fn ssh_group_routes(&self, parent: &str, current: &str, me: &str) -> Vec<RouteChoice> {
        let store = self.store();
        let inherit = Some(parent)
            .filter(|parent| !parent.is_empty())
            .and_then(|parent| route_inherited(store, parent))
            .map(|(value, group)| tf!("沿用上级：{value}（{group}）", value, group));
        let current = Some(current).filter(|current| !current.is_empty());
        route_list(store, me, 0, inherit, current, None)
    }

    /// 分组表单换了上级：默认值留空时的说法、沿用的颜色跟着变。
    pub fn ssh_group_hints(&self, parent: &str) -> GroupHints {
        group_hints(self.store(), parent)
    }

    /// 分组表单：`id` 为空是新建（在 `parent` 下）。颜色同电脑版：改的是它实际用的（没设的沿用上级）；
    /// 新建的子分组沿用上级的，新建的顶层分组按已有的个数轮着给一种。
    pub fn ssh_group_form(&self, id: &str, parent: &str) -> GroupView {
        let store = self.store();
        let tree = store.group_tree();
        let (form, own) = match tree.get(id) {
            Some(group) => (
                GroupForm {
                    id: group.id.clone(),
                    name: group.name.clone(),
                    parent: group.parent.clone().unwrap_or_default(),
                    color: group_hex(tree, &group.id),
                    user: group.user.clone().unwrap_or_default(),
                    key: group.key.clone().unwrap_or_default(),
                    jump: group.jump.clone().unwrap_or_default(),
                    route: group.route.clone().unwrap_or_default(),
                },
                group.color.as_deref().is_some_and(is_hex),
            ),
            None => {
                let parent = Some(parent).filter(|p| tree.get(p).is_some());
                let color = match parent {
                    Some(parent) => group_hex(tree, parent),
                    None => COLORS[store.groups.len() % COLORS.len()].to_string(),
                };
                (
                    GroupForm {
                        parent: parent.unwrap_or_default().to_string(),
                        color,
                        ..GroupForm::default()
                    },
                    parent.is_none(),
                )
            }
        };
        let mine: Vec<&str> = match form.id.is_empty() {
            true => Vec::new(),
            false => tree.subtree(&form.id),
        };
        let count = (store.hosts.iter())
            .filter(|host| host.group.as_deref().is_some_and(|id| mine.contains(&id)))
            .count();
        GroupView {
            own,
            parents: group_choices(tree, &mine),
            colors: COLORS.iter().map(|color| color.to_string()).collect(),
            count,
            keys: (store.keys.iter())
                .map(|key| Choice {
                    id: key.id.clone(),
                    name: key.name.clone(),
                })
                .collect(),
            jumps: (store.hosts.iter())
                .filter(|host| host.connect.is_none())
                .map(|host| Choice {
                    id: host.id.clone(),
                    name: host.name.clone(),
                })
                .collect(),
            hints: group_hints(store, &form.parent),
            form,
        }
    }
}

// 分组表单写成分组。新建的顶层分组没选颜色时按已有的个数轮着给一种（同电脑版）。
pub fn save_group(
    store: &Store,
    form: &GroupForm,
    millis: u64,
    salt: u16,
) -> Result<(String, Op), String> {
    let name = form.name.trim();
    if name.is_empty() {
        return Err(tr("请填写名称").to_string());
    }
    let tree = store.group_tree();
    let text = |value: &str| Some(value.trim().to_string()).filter(|value| !value.is_empty());
    let old = tree.get(&form.id);
    let id = match old {
        Some(old) => old.id.clone(),
        None => new_id(store, 'g', millis, salt),
    };
    let parent = text(&form.parent).filter(|parent| {
        tree.get(parent).is_some()
            && (old.is_none() || !tree.subtree(&id).contains(&parent.as_str()))
    });
    let color = text(&form.color).filter(|color| is_hex(color)).or_else(|| {
        let top = store
            .groups
            .iter()
            .filter(|group| group.parent.is_none())
            .count();
        (old.is_none() && parent.is_none()).then(|| COLORS[top % COLORS.len()].to_string())
    });
    let group = Group {
        id: id.clone(),
        name: name.to_string(),
        parent,
        color,
        user: text(&form.user),
        key: text(&form.key).filter(|key| store.key(key).is_some()),
        jump: text(&form.jump).filter(|jump| store.host(jump).is_some()),
        route: text(&form.route).filter(|route| {
            [AUTO, DIRECT].contains(&route.as_str())
                || store
                    .servers
                    .iter()
                    .any(|server| server.machine.as_deref() == Some(route.as_str()))
                || old.and_then(|old| old.route.as_deref()) == Some(route.as_str())
        }),
        ..Group::default()
    };
    Ok((id, Op::PutGroup { group }))
}

/// 删分组前说清楚会怎样：「删除分组 {name}？」和后果。
pub fn group_removal(store: &Store, id: &str) -> Option<(String, String)> {
    let tree = store.group_tree();
    let group = tree.get(id)?;
    // 同电脑版的说法
    let subs = tree.children(Some(id)).len();
    let direct = (store.hosts.iter())
        .filter(|host| host.group.as_deref() == Some(id))
        .count();
    let parent = group.parent.as_deref().and_then(|parent| tree.get(parent));
    let body = match (subs + direct, parent) {
        (0, _) => tr("该分组为空。").to_string(),
        (_, Some(parent)) => {
            let items: Vec<String> = [
                (subs > 0).then(|| tf!("{n} 个子分组", n = subs)),
                (direct > 0).then(|| tf!("{n} 台主机", n = direct)),
            ]
            .into_iter()
            .flatten()
            .collect();
            tf!(
                "其中的 {items}将移到 {parent} 下，不会移除。",
                items = items.join(tr("、")),
                parent = parent.name
            )
        }
        (_, None) => {
            let parts: Vec<String> = [
                (subs > 0).then(|| tf!("{n} 个子分组将移到顶层", n = subs)),
                (direct > 0).then(|| tf!("{n} 台主机将变为未分组", n = direct)),
            ]
            .into_iter()
            .flatten()
            .collect();
            tf!("其中的 {parts}，不会移除。", parts = parts.join(tr("，")))
        }
    };
    Some((tf!("删除分组 {name}？", name = group.name), body))
}

/// 移除主机 `id` 以后改为直接连接的主机的名称（直接选它当跳板机的、经分组默认值或别的跳板机间接经过它
/// 的，同电脑版）。
pub fn rerouted(store: &Store, id: &str) -> Vec<String> {
    (store.rerouted_without(id).into_iter())
        .map(|host| host.name.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::protocol::SshBrief;

    fn store() -> Store {
        Store {
            groups: vec![
                Group {
                    id: "g1".into(),
                    name: "生产".into(),
                    user: Some("deploy".into()),
                    ..Default::default()
                },
                Group {
                    id: "g2".into(),
                    name: "网站".into(),
                    parent: Some("g1".into()),
                    ..Default::default()
                },
            ],
            hosts: vec![
                Host {
                    id: "h1".into(),
                    name: "web-01".into(),
                    destination: "ssh://203.0.113.10:2222".into(),
                    group: Some("g2".into()),
                    ..Default::default()
                },
                Host {
                    id: "h2".into(),
                    name: "nas".into(),
                    destination: "admin@192.0.2.20".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }

    fn board(store: Store, infos: Vec<TermInfo>) -> Board {
        let mut board = Board::new(false);
        board.set_store(store);
        board.set_sessions(infos);
        board
    }

    #[test]
    fn 分组的连接路径_沿用上级_存时只认得出的() {
        let mut store = store();
        store.groups[0].route = Some(DIRECT.into());
        let board = board(store.clone(), Vec::new());
        // 在「生产」下新建：不固定的那一项写沿用上级
        let routes = board.ssh_group_routes("g1", "", "me");
        let names: Vec<_> = routes
            .iter()
            .map(|choice| (choice.value.as_deref(), choice.name.clone()))
            .collect();
        assert_eq!(
            names[0],
            (
                None,
                tf!(
                    "沿用上级：{value}（{group}）",
                    value = tr("直连"),
                    group = "生产"
                )
            )
        );
        assert_eq!(names[1].0, Some(AUTO));
        // 顶层的：只有自动、直连
        let top = board.ssh_group_routes("", "", "me");
        assert_eq!(
            top.iter()
                .map(|choice| choice.value.as_deref())
                .collect::<Vec<_>>(),
            [None, Some(DIRECT)]
        );
        // 分组的没有各条上次的结果
        assert!(top.iter().all(|choice| choice.sub.is_empty()));
        let form = |route: &str| GroupForm {
            id: "g2".into(),
            name: "网站".into(),
            parent: "g1".into(),
            route: route.into(),
            ..GroupForm::default()
        };
        let saved = |route: &str| match save_group(&store, &form(route), 1, 0).unwrap().1 {
            Op::PutGroup { group } => group.route,
            _ => unreachable!(),
        };
        assert_eq!(saved(AUTO).as_deref(), Some(AUTO));
        assert_eq!(saved("").as_deref(), None);
        assert_eq!(saved("不认得的机器").as_deref(), None);
    }

    #[test]
    fn 会话名往返() {
        assert_eq!(key_of("h1", 1), "ssh/h1");
        assert_eq!(parse_key("ssh/h1"), Some(("h1", 1)));
        assert_eq!(parse_key(&key_of("h1", 2)), Some(("h1", 2)));
        assert_eq!(parse_key("/home/me/repo"), None);
    }

    #[test]
    fn 主机按分组分段_地址带沿用的用户名和端口() {
        let board = board(store(), Vec::new());
        let view = board.ssh_hosts(("all", "", ""), true, "atlas");
        assert_eq!(view.total, 2);
        assert_eq!(view.loose, 1);
        assert_eq!(view.tree.len(), 2);
        assert_eq!(view.tree[0].count, 1);
        assert!(view.tree[0].parent);
        let titles: Vec<&str> = view.sections.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["生产 › 网站", "未分组"]);
        assert_eq!(
            view.sections[0].hosts[0].address,
            "deploy@203.0.113.10:2222"
        );
        // 选了上级分组：它自己那段写名称，下面的写相对路径
        let view = board.ssh_hosts(("g1", "", ""), true, "atlas");
        assert_eq!(view.sections[0].title, "网站");
        // 搜索在全部主机里找，分组路径也算
        let view = board.ssh_hosts(("loose", "生产", ""), true, "atlas");
        assert_eq!(view.sections[0].hosts[0].id, "h1");
        assert_eq!(
            board
                .ssh_hosts(("all", "ops@10.0.0.1", ""), true, "atlas")
                .direct
                .as_deref(),
            Some("ops@10.0.0.1")
        );
    }

    #[test]
    fn 终端按主机分_状态() {
        let term = |id: &str, key: &str, connected: bool| TermInfo {
            term: id.into(),
            key: key.into(),
            kind: SessionKind::Ssh,
            alive: true,
            ssh: Some(SshBrief {
                host: "h1".into(),
                connected,
                ..Default::default()
            }),
            ..Default::default()
        };
        let board = board(
            store(),
            vec![
                term("t2", &key_of("h1", 2), false),
                term("t1", "ssh/h1", true),
            ],
        );
        let hosts = board.ssh_terms(true, &[], &[]);
        assert_eq!(hosts.len(), 1);
        assert_eq!(hosts[0].name, "web-01");
        assert_eq!(hosts[0].terms[0].term, "t1");
        assert_eq!(hosts[0].terms[0].state, TermState::Connected);
        assert_eq!(hosts[0].terms[1].label, "终端 2");
        assert_eq!(hosts[0].terms[1].state, TermState::Connecting);
        assert_eq!(board.ssh_slot("h1").existing.as_deref(), Some("t1"));
        assert_eq!(board.ssh_slot("h1").key, key_of("h1", 3));
        assert_eq!(board.ssh_term_at("h1", 2).as_deref(), Some("t2"));
        assert_eq!(
            board.ssh_hosts(("all", "", ""), true, "atlas").sections[0].hosts[0].live,
            2
        );
    }

    /// 装了几个插件的一台：一台 Telnet、一台 VNC，Tailscale 自动列出两台，Docker 列出的是窗口的主机。
    fn plugged(machine: &str) -> Board {
        use fr_core::store::{Connect, Found, Reach, Server};
        let offers = [
            r#"{"plugin":"telnet","id":"telnet","name":"Telnet","kind":"connect","views":["terminal"],
                "address":"{host}:{port}","tunnel":["host","port"],"fields":[{"id":"host","label":"地址"}]}"#,
            r#"{"plugin":"vnc","id":"vnc","name":"VNC","kind":"connect","views":["web"],"names":{"web":"画面"},
                "address":"{host}","fields":[{"id":"host","label":"地址"},{"id":"password","label":"密码","kind":"secret"}]}"#,
            r#"{"plugin":"tailscale-hosts","id":"tailscale","name":"Tailscale","icon":"<svg/>","kind":"hosts"}"#,
            r#"{"plugin":"docker-reach","id":"containers","name":"Docker 容器","kind":"hosts"}"#,
            r#"{"plugin":"docker-reach","id":"docker","name":"Docker 容器","kind":"reach"}"#,
        ];
        let offers = (offers.iter())
            .map(|one| serde_json::from_str(one).unwrap())
            .collect();
        fr_core::program::hosted(
            machine,
            &fr_core::program::Hosted {
                offers,
                ..Default::default()
            },
        );
        let connect = |id: &str, kind: &str, address: &str| Host {
            id: id.into(),
            name: id.into(),
            connect: Some(Connect {
                plugin: kind.into(),
                id: kind.into(),
                values: serde_json::from_value(serde_json::json!({ "host": address })).unwrap(),
                address: address.into(),
            }),
            ..Host::default()
        };
        let listed = |id: &str, name: &str, destination: &str| Host {
            id: format!("tailscale-hosts.tailscale.{id}"),
            name: name.into(),
            destination: destination.into(),
            ..Host::default()
        };
        let mut store = store();
        store.hosts.push(connect("switch", "telnet", "10.0.0.5"));
        store.hosts.push(connect("desk", "vnc", "10.0.0.6"));
        store.hosts.push(connect("old", "kvm", "ci-01"));
        store.found = vec![
            Found {
                id: "tailscale-hosts/tailscale".into(),
                name: "Tailscale".into(),
                hosts: vec![
                    listed("n1", "lab", "dev@100.64.0.18"),
                    listed("n2", "mac-mini", "100.64.0.19"),
                ],
                off: vec!["tailscale-hosts.tailscale.n2".into()],
                recent: [("tailscale-hosts.tailscale.n1".into(), 1)].into(),
                ..Found::default()
            },
            Found {
                id: "docker-reach/containers".into(),
                name: "Docker 容器".into(),
                servers: vec![Server {
                    id: "docker-reach.containers.web".into(),
                    reach: Some(Reach::default()),
                    ..Server::default()
                }],
                ..Found::default()
            },
        ];
        let mut board = board(store, Vec::new());
        board.set_machine(machine.into());
        board
    }

    #[test]
    fn 插件连的_自动列出的都在主机页() {
        let board = plugged("web-remote-hosts");
        let view = board.ssh_hosts(("all", "", ""), true, "atlas");
        assert_eq!((view.total, view.loose), (7, 4));
        let sources: Vec<&str> = view.sources.iter().map(|one| one.name.as_str()).collect();
        assert_eq!(sources, ["Tailscale"], "Docker 列的在主机菜单里");
        // 「最近」里也有自动列出的
        let recent = board.ssh_hosts(("recent", "", ""), true, "atlas");
        let shown: Vec<&str> = (recent.sections.iter())
            .flat_map(|one| &one.hosts)
            .map(|host| host.name.as_str())
            .collect();
        assert!(
            shown.contains(&"lab") && !shown.contains(&"mac-mini"),
            "{shown:?}"
        );
        let titles: Vec<&str> = view.sections.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["生产 › 网站", "未分组", "Tailscale"]);
        let card = |id: &str| {
            let mut all = view.sections.iter().flat_map(|one| &one.hosts);
            all.find(|one| one.id.ends_with(id)).unwrap()
        };
        let switch = card("switch");
        assert_eq!(
            (switch.way.name.as_str(), switch.address.as_str()),
            ("Telnet", "10.0.0.5")
        );
        assert_eq!(card("old").way.missing, "kvm");
        assert!(card("n2").off && !card("n1").off);
        assert_eq!(view.sections[2].source, "tailscale-hosts/tailscale");
        // 只看一个来源；停用以后没有它了，回到全部
        let one = board.ssh_hosts(("tailscale-hosts/tailscale", "", ""), true, "atlas");
        assert_eq!(one.sections.len(), 1);
        assert_eq!(one.sections[0].hosts.len(), 2);
        assert_eq!(
            board
                .ssh_hosts(("gone/x", "", ""), true, "atlas")
                .sections
                .len(),
            3
        );
        // 连接方式、来源的名字也搜得到
        let found = |text: &str| -> Vec<String> {
            let view = board.ssh_hosts(("all", text, ""), true, "atlas");
            let hosts = view.sections.into_iter().flat_map(|one| one.hosts);
            hosts.map(|host| host.name).collect()
        };
        assert_eq!(found("telnet"), ["switch"]);
        assert_eq!(found("tailscale"), ["lab", "mac-mini"]);
        assert_eq!(found("100.64.0.18"), ["lab"]);
    }

    #[test]
    fn 系统标志_认出来的_手动选的_按连接方式筛() {
        let machine = "web-remote-marks";
        let mut store = plugged(machine).store().clone();
        let mut set = |id: &str, system: &str, mark: Option<&str>| {
            let host = store.hosts.iter_mut().find(|host| host.id == id).unwrap();
            host.system = system.into();
            host.mark = mark.map(str::to_string);
        };
        set("h1", "Ubuntu 24.04.1 LTS", None);
        set("desk", "", Some("windows"));
        set(
            "h2",
            "Debian GNU/Linux 12 (bookworm)",
            Some(fr_core::store::NO_MARK),
        );
        let mut board = board(store, Vec::new());
        board.set_machine(machine.into());
        let look = |id: &str| {
            let look = board.ssh_detail(id, "atlas", 0, true, &Stored::default());
            look.unwrap().look
        };
        let one = |mark: &str, system: &str, hand: bool, way: &str| HostLook {
            mark: mark.into(),
            system: system.into(),
            hand,
            way: way.into(),
        };
        assert_eq!(look("h1"), one("ubuntu", "Ubuntu 24.04", false, "SSH"));
        assert_eq!(look("desk"), one("windows", "Windows", true, "VNC"));
        assert_eq!(look("h2"), one("", "", true, "SSH"));
        // 缺插件的写插件的名字
        assert_eq!(look("old"), one("", "", false, "kvm"));
        let system = |id: &str| {
            let detail = board.ssh_detail(id, "atlas", 0, true, &Stored::default());
            let row = detail
                .unwrap()
                .rows
                .into_iter()
                .find(|row| row.name == "系统");
            row.map(|row| (row.value, row.pick)).unwrap()
        };
        assert_eq!(system("desk"), ("Windows（手动）".into(), true));
        assert_eq!(system("h2"), ("不显示".into(), true));
        assert_eq!(system("switch"), ("未识别".into(), true));
        assert!(
            !system("tailscale-hosts.tailscale.n1").1,
            "自动列出的不能改"
        );
        // 选的：SSH 的能回到自动，插件连的认不出、没有这一项
        let marks = |id: &str| {
            let detail = board.ssh_detail(id, "atlas", 0, true, &Stored::default());
            detail.unwrap().marks
        };
        assert_eq!(marks("h1")[0].name, "自动识别");
        assert!(marks("h1")[0].on && marks("desk")[0].id == "windows" && marks("desk")[0].on);
        assert!(marks("tailscale-hosts.tailscale.n1").is_empty());

        // 筛选：各有几台，筛了的只剩那一种；没有这种的不筛
        let view = |search: &str, way: &str| board.ssh_hosts(("all", search, way), true, "atlas");
        let tabs = |view: &HostsView| -> Vec<(String, usize)> {
            let tabs = view.ways.iter();
            tabs.map(|tab| (tab.name.clone(), tab.count)).collect()
        };
        let names = |view: HostsView| -> Vec<String> {
            let hosts = view.sections.into_iter().flat_map(|one| one.hosts);
            hosts.map(|host| host.name).collect()
        };
        let all = view("", "");
        let count: usize = tabs(&all)[1..].iter().map(|(_, count)| count).sum();
        assert_eq!((tabs(&all)[0].1, count), (7, 7));
        assert_eq!(tabs(&all)[1].0, "SSH");
        let vnc = view("", "VNC");
        assert_eq!((vnc.way.as_str(), tabs(&vnc)), ("VNC", tabs(&all)));
        assert_eq!(names(vnc), ["desk"]);
        assert_eq!(view("", "没有").way, "");
        // 系统、连接方式的名字搜得到；只剩一种的不用筛
        assert_eq!(names(view("ubuntu", "")), names(view("Ubuntu 24", "")));
        assert_eq!(names(view("vnc", "")), ["desk"]);
        assert!(view("vnc", "").ways.is_empty());
    }

    #[test]
    fn 开着的网页_文件在左栏占一行() {
        let board = plugged("web-remote-open");
        let open = [OpenView {
            host: "desk".into(),
            view: "web".into(),
            state: TermState::Connected,
            ..OpenView::default()
        }];
        let hosts = board.ssh_terms(true, &[], &open);
        assert_eq!((hosts.len(), hosts[0].many), (1, false));
        let row = &hosts[0].terms[0];
        assert_eq!(
            (row.label.as_str(), row.view.as_str(), row.state),
            ("VNC", "web", TermState::Connected)
        );
        // 默认是终端的，网页和文件算在终端的那一行里
        let term = Ended {
            key: key_of("switch", 1),
            term: "t1".into(),
            ..Ended::default()
        };
        let open = [OpenView {
            host: "switch".into(),
            view: "web".into(),
            ..OpenView::default()
        }];
        let hosts = board.ssh_terms(true, &[term], &open);
        assert_eq!(hosts[0].terms.len(), 1);
        assert_eq!(hosts[0].terms[0].label, "终端 1");
        assert!(hosts[0].many);
    }

    #[test]
    fn 详情_插件连的写它的几样_自动列出的只读() {
        let board = plugged("web-remote-detail");
        let stored = Stored {
            fields: vec!["password".into()],
            ..Stored::default()
        };
        let detail = |id: &str| board.ssh_detail(id, "atlas", 0, true, &stored).unwrap();
        let names = |detail: &HostDetail| -> Vec<String> {
            detail.rows.iter().map(|row| row.name.clone()).collect()
        };
        let desk = detail("desk");
        assert_eq!(
            names(&desk),
            ["连接方式", "系统", "地址", "密码", "分组", "上次连接"]
        );
        // 密码点「显示」再读
        let secret = |row: &RemoteRow| (row.value.clone(), row.secret.clone());
        let hidden = (remote::HIDDEN.to_string(), Some("password".to_string()));
        assert_eq!(secret(&desk.rows[3]), hidden);
        assert_eq!(secret(&desk.rows[2]).1, None);
        assert!(desk.routes.is_empty() && desk.source.is_empty());
        assert_eq!(
            names(&detail("old")),
            ["连接方式", "系统", "主机地址", "分组"]
        );
        // SSH 主机存着密码的多一行；写成引用的写取自哪里，不能显示
        let mine = |stored: &Stored| {
            let rows = board.ssh_detail("h1", "atlas", 0, true, stored).unwrap();
            let named = |row: &RemoteRow| ["密码", "私钥口令"].contains(&row.name.as_str());
            rows.rows.into_iter().find(named)
        };
        assert_eq!(mine(&Stored::default()), None);
        let kept = Stored {
            fields: vec![String::new()],
            ..Stored::default()
        };
        assert_eq!(mine(&kept).unwrap().secret.as_deref(), Some(""));
        let from = fr_core::secrets::SecretRef {
            from: "vault/box".into(),
            name: "web/root".into(),
        };
        let kept = Stored {
            refs: [(String::new(), from)].into(),
            ..kept
        };
        let row = mine(&kept).unwrap();
        assert!(
            row.value.ends_with("：web/root") && row.secret.is_none(),
            "{row:?}"
        );
        let lab = detail("tailscale-hosts.tailscale.n1");
        assert_eq!(
            names(&lab),
            [
                "来源",
                "状态",
                "连接方式",
                "系统",
                "主机地址",
                "端口",
                "用户名",
                "登录方式",
                "上次连接"
            ]
        );
        assert_eq!(
            lab.rows[6],
            RemoteRow::new("用户名", "dev".into(), "Tailscale".into())
        );
        let mac = detail("tailscale-hosts.tailscale.n2");
        assert_eq!(
            (mac.rows[8].value.as_str(), mac.last.as_str()),
            ("从未连接", "从未连接")
        );
        assert_ne!(lab.rows[8].value, "从未连接");
        assert!(lab.last.starts_with("上次连接"), "{}", lab.last);
        assert_eq!(lab.source, "tailscale-hosts/tailscale");
        assert!(lab.routes.is_empty());
        assert!(!board.ssh_head("tailscale-hosts.tailscale.n1").unwrap().own);
    }

    #[test]
    fn 看着结束的终端照样列_连接图按进度() {
        use fr_core::protocol::PathTry;
        let board = board(store(), Vec::new());
        let ended = [Ended {
            key: key_of("h1", 2),
            term: "t9".into(),
            brief: SshBrief {
                host: "h1".into(),
                reason: Some("Connection refused".into()),
                route: vec![PathTry {
                    tcp: Leg::Bad,
                    said: "拒绝连接".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
            ..Default::default()
        }];
        let hosts = board.ssh_terms(true, &ended, &[]);
        assert_eq!(hosts[0].terms[0].state, TermState::Failed);
        assert_eq!(hosts[0].terms[0].number, 2);
        // 主机移除了：不留
        let gone = [Ended {
            key: key_of("h404", 1),
            ..ended[0].clone()
        }];
        assert!(board.ssh_terms(true, &gone, &[]).is_empty());
        let page = board
            .ssh_page(&key_of("h1", 2), "atlas", true, &ended)
            .unwrap();
        assert_eq!(page.state, TermState::Failed);
        assert_eq!(page.address, "deploy@203.0.113.10:2222");
        // 各条都没连通：原因在图上，不另写
        assert!(!page.show_reason);
        let row = &page.graph[0];
        assert_eq!(
            (row.label.as_str(), row.result.as_str(), row.bad),
            ("直连", "拒绝连接", true)
        );
        let names: Vec<&str> = row.stops.iter().map(|stop| stop.name.as_str()).collect();
        assert_eq!(names, ["atlas", "web-01"]);
        // 没找路：一行，按登录进度
        let rows = graph(&[], "atlas", &["jump".into(), "web".into()], 1, false);
        assert_eq!(rows[0].links, [Leg::Ok, Leg::Run]);
    }

    #[test]
    fn 表单校验_端口22不写_名字带端口() {
        let store = store();
        let form = |address: &str, port: &str| HostForm {
            address: address.into(),
            port: port.into(),
            ..HostForm::default()
        };
        assert!(save_form(&store, &form("", ""), None, 1, 0).is_err());
        assert!(save_form(&store, &form("a b", ""), None, 1, 0).is_err());
        assert!(save_form(&store, &form("10.0.0.1", "70000"), None, 1, 0).is_err());
        let saved = save_form(&store, &form("10.0.0.1", "22"), None, 1, 0x1f).unwrap();
        assert_eq!(saved.id, "h1001f");
        let Op::PutHost { host } = &saved.op else {
            panic!()
        };
        assert_eq!(
            (host.name.as_str(), host.destination.as_str()),
            ("10.0.0.1", "10.0.0.1")
        );
        let saved = save_form(&store, &form("ops@10.0.0.1", "2200"), None, 1, 0).unwrap();
        let Op::PutHost { host } = &saved.op else {
            panic!()
        };
        assert_eq!(host.name, "10.0.0.1:2200");
        assert_eq!(host.destination, "ssh://ops@10.0.0.1:2200");
        // 改了地址：存着的密码不再对
        let edit = HostForm {
            id: "h2".into(),
            address: "192.0.2.21".into(),
            user: "admin".into(),
            ..HostForm::default()
        };
        assert!(save_form(&store, &edit, None, 1, 0).unwrap().moved);
        // 只套表单改过的字段：别处刚改的地址留着
        let mut now = store.clone();
        let base = now
            .host("h2")
            .map(|host| Target::parse(&host.destination))
            .unwrap();
        let base = HostForm {
            id: "h2".into(),
            address: base.host,
            user: base.user,
            port: base.port,
            name: now.host("h2").unwrap().name.clone(),
            ..HostForm::default()
        };
        now.hosts
            .iter_mut()
            .find(|host| host.id == "h2")
            .unwrap()
            .destination = "other@192.0.2.99".into();
        let mine = HostForm {
            name: "改过的名字".into(),
            ..base.clone()
        };
        let saved = save_form(&now, &mine, Some(&base), 1, 0).unwrap();
        let Op::PutHost { host } = &saved.op else {
            panic!()
        };
        assert_eq!(
            (host.name.as_str(), host.destination.as_str()),
            ("改过的名字", "other@192.0.2.99")
        );
    }

    #[test]
    fn 删分组说清后果() {
        let store = store();
        let (title, body) = group_removal(&store, "g1").unwrap();
        assert_eq!(title, "删除分组 生产？");
        assert_eq!(body, "其中的 1 个子分组将移到顶层，不会移除。");
        let (_, body) = group_removal(&store, "g2").unwrap();
        assert_eq!(body, "其中的 1 台主机将移到 生产 下，不会移除。");
    }
}
