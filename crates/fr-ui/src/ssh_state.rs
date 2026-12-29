//! 远程页的数据：主机、分组、快捷命令、端口转发保存在窗口的那台主机上（它的 kuaid 的状态文件，
//! [`fr_core::store::Store`] 的 `hosts`、`groups`、`snippets`、`forwards`），由它发起连接。
//!
//! 远程页的主机只在远程页添加，只用 SSH。它和左上角主机菜单里管理的主机（这台电脑设置里的主机
//! 列表：装常驻进程，能切换过去）是两回事：互不列出，跳板机也只在各自那张表里选。同一台机器两边
//! 都要用就各加一次。
//!
//! 密码、私钥口令：存在窗口那台电脑的 kuaid 上（`ssh_secret`），本机窗口是本机的 kuaid，和命令行
//! `kuai ssh secret` 是同一份。2.7 以前 Linux 上本机窗口存在钥匙圈里的，交给本机的 kuaid
//! （[`AppState::hand_over_ssh_secrets`]）。
//!
//! 删主机（连同会话、密码）用到终端和主机表单，在 `ssh::data`。

use std::collections::BTreeMap;
use std::sync::Arc;

use fr_channel::Connection;
use fr_core::i18n::tr;
use fr_core::ledger::Class;
use fr_core::store::{AUTO, DIRECT, Forward, Group, Host, Key, Op, RouteTry, Snippet, Store};
use fr_core::tf;
use fr_front::remote::{self, HostWay, RemoteSource};
use gpui_kit::*;

use crate::app_state::{AppState, ConnStatus, Connecting};
use crate::machines::LOCAL;
use crate::settings::{Auth, RepoEntry, Server};

/// 连一台远程页主机现在走哪条（[`AppState::ssh_route_now`]）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RouteNow {
    /// 主机或分组固定的路径：[`DIRECT`] 或机器标识
    pub pin: Option<String>,
    /// 经的那台（机器标识、名称）：固定的，没固定的是上次连通的；直连的没有
    pub via: Option<(String, SharedString)>,
}

/// SSH 终端在 kuaid 里的会话名字的开头（后面是主机 id），也是它在终端列表里那个「仓库」的路径。
pub const KEY: &str = fr_core::protocol::SSH_KEY;

/// 表单里填的一台主机（设置里的写法）写成远程页主机表里的样子（不含密码）。分组、备注、连接后
/// 运行不在那种写法里，另填。密钥写作 `key:<id>`（见 [`loose`]）。
pub fn kept(server: &Server) -> Host {
    Host {
        id: server.id.clone(),
        name: server.name.clone(),
        destination: server.destination.clone(),
        forward_agent: server.forward_agent,
        password_auth: server.auth == Auth::Password,
        key: (server.key_file())
            .and_then(|file| file.strip_prefix("key:"))
            .map(str::to_string),
        jump: server.jump.clone(),
        start_dir: server.start_dir.clone(),
        ..Host::default()
    }
}

/// 反过来：远程页的主机写成设置里的样子（表单、凭据的绑定用）。
pub fn loose(host: &Host) -> Server {
    Server {
        id: host.id.clone(),
        name: host.name.clone(),
        destination: host.destination.clone(),
        forward_agent: host.forward_agent,
        auth: match host.password_auth {
            true => Auth::Password,
            false => Auth::Key,
        },
        // 密钥按 id 认（`key:<id>`，同 kuaid 存密码时的绑定），各台主机上一样
        identity_file: host.key.as_ref().map(|id| format!("key:{id}")),
        jump: host.jump.clone(),
        start_dir: host.start_dir.clone(),
        ..Server::default()
    }
}

/// 主机 `id` 的终端在终端列表里的「仓库」：`home` 是发起连接的那台电脑。
pub fn entry(home: &str, id: &str) -> RepoEntry {
    RepoEntry {
        server: (home != LOCAL).then(|| home.to_string()),
        path: format!("{KEY}{id}"),
    }
}

/// 反过来：终端列表里的这个「仓库」是哪台主机的 SSH 终端。
pub fn host_of(entry: &RepoEntry) -> Option<&str> {
    entry.path.strip_prefix(KEY)
}

impl AppState {
    /// 电脑 `home` 现在连着的连接。
    pub fn ssh_conn(&self, home: &str) -> Option<Arc<Connection>> {
        match self.status(home) {
            ConnStatus::Ready(conn) => Some(conn),
            _ => None,
        }
    }

    /// 电脑 `home` 上主机 `host` 存着的密码原文（插件连的主机的那一格 `field`）：点了「显示」「复制」才读。
    pub fn ssh_secret_show(
        &self,
        home: &str,
        host: &str,
        field: &str,
        cx: &App,
    ) -> Task<Result<String, String>> {
        let Some(conn) = self.ssh_conn(home) else {
            return Task::ready(Err(tr("主机未连接").to_string()));
        };
        let asking = conn.ssh_secret_show(host, field);
        cx.background_executor()
            .spawn(async move { asking.await.map_err(|err| format!("{err:#}")) })
    }

    /// 连电脑 `home`（已经连着就沿用）。
    pub fn ssh_connect(&mut self, home: &str, cx: &mut Context<Self>) -> Connecting {
        match home == LOCAL {
            true => self.connect_local(cx),
            false => self.connect(home, cx),
        }
    }

    /// 电脑 `home` 的远程页主机表。
    pub fn ssh_hosts(&self, home: &str) -> Vec<Host> {
        self.machine(home)
            .map(|machine| machine.store.hosts.clone())
            .unwrap_or_default()
    }

    /// 同 [`Self::ssh_hosts`]，插件自动列出的在后面。
    pub fn ssh_every_host(&self, home: &str) -> Vec<Host> {
        self.ssh_store(home).every_host().cloned().collect()
    }

    /// 主机 `id` 是哪个来源自动列出的（`插件/编号`、名字）；自己加的没有。
    pub fn ssh_found(&self, home: &str, id: &str) -> Option<(String, String)> {
        let found = self.ssh_store(home).found_by(id)?;
        Some((found.id.clone(), found.shown().to_string()))
    }

    /// 主机怎么连：SSH，或者 `home` 上的插件带来的连接方式。
    pub fn ssh_way(&self, home: &str, host: &Host) -> HostWay {
        remote::host_way(&self.ssh_machine(home).unwrap_or_default(), host)
    }

    /// `home` 上自动列出主机的各个来源。
    pub fn ssh_sources(&self, home: &str) -> Vec<RemoteSource> {
        let machine = self.ssh_machine(home).unwrap_or_default();
        remote::sources(self.ssh_store(home), &machine)
    }

    /// 自己加的、自动列出的都认。
    pub fn ssh_host(&self, home: &str, id: &str) -> Option<Host> {
        self.machine(home)?.store.host(id).cloned()
    }

    pub fn ssh_groups(&self, home: &str) -> Vec<Group> {
        self.machine(home)
            .map(|machine| machine.store.groups.clone())
            .unwrap_or_default()
    }

    pub fn ssh_snippets(&self, home: &str) -> Vec<Snippet> {
        self.machine(home)
            .map(|machine| machine.store.snippets.clone())
            .unwrap_or_default()
    }

    pub fn ssh_keys(&self, home: &str) -> Vec<Key> {
        self.machine(home)
            .map(|machine| machine.store.keys.clone())
            .unwrap_or_default()
    }

    pub fn ssh_forwards(&self, home: &str) -> Vec<Forward> {
        self.machine(home)
            .map(|machine| machine.store.forwards.clone())
            .unwrap_or_default()
    }

    /// 主机上次连接的时刻（Unix 秒）。
    pub fn ssh_recent(&self, home: &str, id: &str) -> Option<u64> {
        self.machine(home)?.store.recent_of(id)
    }

    /// 主机连接时实际用的设置（套上分组的默认值）。
    pub fn ssh_resolved(&self, home: &str, id: &str) -> Option<Host> {
        self.machine(home)?.store.resolved(id)
    }

    /// 主机实际连的地址：没写用户名的补上分组的默认用户名。
    pub fn ssh_destination(&self, home: &str, host: &Host) -> String {
        match self.ssh_resolved(home, &host.id) {
            Some(resolved) => resolved.shown_target().to_string(),
            None => host.shown_target().to_string(),
        }
    }

    /// 连主机 `id` 要依次经过的跳板机的名字。
    pub fn ssh_jumps(&self, home: &str, id: &str) -> Vec<SharedString> {
        let store = self.ssh_store(home);
        let Some(host) = store.host(id) else {
            return Vec::new();
        };
        let machine = self.ssh_machine(home).unwrap_or_default();
        let jumps = remote::jumps(store, &machine, host).into_iter();
        jumps.map(|jump| jump.name.into()).collect()
    }

    /// 电脑 `home` 的机器标识（握手时报的、名单里记着的）；认不出的没有。
    pub fn ssh_machine(&self, home: &str) -> Option<String> {
        self.ids().of(home).map(str::to_string)
    }

    /// 连接路径能固定经的那几台：`home` 名单里连过的主机（机器标识、名称），不含它自己。
    pub fn ssh_route_peers(&self, home: &str) -> Vec<(String, SharedString)> {
        let me = self.ssh_machine(home);
        let store = self.ssh_store(home);
        let mut peers: Vec<(String, SharedString)> = Vec::new();
        for server in store.servers.iter().filter(|server| !server.disabled) {
            let Some(machine) = server.machine.as_deref() else {
                continue;
            };
            if Some(machine) != me.as_deref() && !peers.iter().any(|(seen, _)| seen == machine) {
                peers.push((machine.to_string(), server.name.clone().into()));
            }
        }
        peers
    }

    /// 机器标识对应的名称：`home` 名单里的、同步里记着的；都没有写标识。`home` 自己写它的名称
    /// （这台电脑是「本机」）。
    pub fn ssh_machine_name(&self, home: &str, machine: &str) -> SharedString {
        if self.ssh_machine(home).as_deref() == Some(machine) {
            return self.machine_name(home);
        }
        (self.ssh_store(home).machine_name(machine))
            .unwrap_or_else(|| machine.to_string())
            .into()
    }

    /// 连接路径写给人看：自动、直连、经哪台。
    pub fn ssh_route_name(&self, home: &str, route: Option<&str>) -> SharedString {
        match route {
            None | Some(AUTO) => tr("自动").into(),
            Some(DIRECT) => tr("直连").into(),
            Some(machine) if self.ssh_machine(home).as_deref() == Some(machine) => {
                self.machine_name(home)
            }
            Some(machine) => tf!("经 {m}", m = self.ssh_machine_name(home, machine)).into(),
        }
    }

    /// 从 `home` 连主机 `id` 各条路径上次试的结果（[`DIRECT`] 或机器标识）。
    pub fn ssh_route_tries(&self, home: &str, id: &str) -> BTreeMap<String, RouteTry> {
        let (store, me) = (self.ssh_store(home), self.ssh_machine(home));
        me.and_then(|me| store.route_tries(id, &me))
            .cloned()
            .unwrap_or_default()
    }

    /// 从 `home` 连主机 `id` 上次连通走的路径（[`DIRECT`] 或机器标识）。
    pub fn ssh_route_last(&self, home: &str, id: &str) -> Option<String> {
        let me = self.ssh_machine(home)?;
        self.ssh_store(home).last_route(id, &me).map(str::to_string)
    }

    /// 新加到分组 `group` 的主机大概经哪条：同组的主机（没分组的是没分组的）从 `home` 最近一次连通走的。
    pub fn ssh_route_guess(&self, home: &str, group: Option<&str>) -> Option<String> {
        let me = self.ssh_machine(home)?;
        let store = self.ssh_store(home);
        (store.hosts.iter())
            .filter(|host| host.group.as_deref() == group)
            .filter_map(|host| store.route_tries(&host.id, &me))
            .flat_map(|tries| tries.iter().filter(|(_, tried)| tried.ok))
            .max_by_key(|(_, tried)| tried.at)
            .map(|(via, _)| via.clone())
    }

    /// 从 `home` 连主机 `id` 现在走哪条：固定的，没固定的是上次连通的。
    pub fn ssh_route_now(&self, home: &str, id: &str) -> RouteNow {
        let me = self.ssh_machine(home);
        let (pin, via) = self.ssh_store(home).route_now(id, me.as_deref());
        let via = via.map(|machine| {
            let name = self.ssh_machine_name(home, &machine);
            (machine, name)
        });
        RouteNow { pin, via }
    }

    /// 给新主机、分组、快捷命令起 id：小写（Windows 上的 kuaid 把会话名统一成小写），和 `home`
    /// 上已有的都不重；也不和这台电脑设置里的主机重（本机窗口的密码和它们存在同一个凭据管理器里，
    /// 按 id 分）。
    pub fn ssh_new_id(&self, home: &str, prefix: char) -> String {
        self.ssh_new_ids(home, prefix, 1).remove(0)
    }

    /// 一次起 `count` 个（导入一批主机），互相也不重。
    pub(crate) fn ssh_new_ids(&self, home: &str, prefix: char, count: usize) -> Vec<String> {
        let taken = |id: &str| self.settings.server(id).is_some();
        fr_core::ssh_import::new_ids(self.ssh_store(home), prefix, count, taken)
    }

    /// `home` 的状态；还没读到是空的。
    pub fn ssh_store(&self, home: &str) -> &Store {
        static EMPTY: std::sync::LazyLock<Store> = std::sync::LazyLock::new(Store::default);
        self.machine(home).map_or(&EMPTY, |machine| &machine.store)
    }

    /// Linux：2.7 以前本机窗口的远程页主机的密码、口令存在钥匙圈里，交给本机的 kuaid，交成了从
    /// 钥匙圈里删掉。kuaid 那边已经存着的不盖。钥匙圈锁着、交不成的下次连上再交；都交完了记在设置里，
    /// 以后不再看钥匙圈。Windows 上不用交：本机的 kuaid 读的就是凭据管理器里的同一条。
    pub(crate) fn hand_over_ssh_secrets(&mut self, conn: &Arc<Connection>, cx: &mut Context<Self>) {
        if !cfg!(target_os = "linux") || self.settings.ssh_secrets_moved {
            return;
        }
        let conn = conn.clone();
        cx.spawn(async move |this, cx| {
            let (Ok(store), Ok(saved)) = (conn.state_get().await, conn.ssh_secrets().await) else {
                return;
            };
            let mut done = true;
            for host in &store.hosts {
                let Some(server) = store.resolved(&host.id).as_ref().map(loose) else {
                    continue;
                };
                let read = cx.background_executor().spawn(async move {
                    use crate::secrets::{Saved, for_server, saved_for};
                    let secret = match saved_for(&server) {
                        Saved::Usable => for_server(&server),
                        Saved::Unknown => return Err(()),
                        Saved::Stale | Saved::Absent => None,
                    };
                    Ok((server.id, secret))
                });
                let Ok((id, secret)) = read.await else {
                    // 钥匙圈锁着：这次不交
                    done = false;
                    continue;
                };
                if let Some(secret) = secret.filter(|_| !saved.contains(&id))
                    && let Err(err) = conn.ssh_secret(&id, Some(&secret)).await
                {
                    log::warn!(
                        "Could not migrate the password for SSH host {id} to local kuaid: {err:#}"
                    );
                    done = false;
                    continue;
                }
                cx.background_executor()
                    .spawn(async move { crate::secrets::delete(&id) })
                    .await;
            }
            if done {
                this.update(cx, |this, _| {
                    this.settings.ssh_secrets_moved = true;
                    this.save();
                })
                .ok();
            }
        })
        .detach();
    }

    /// 表单里的主机 `host`（可能还没存）照 `home` 上的分组套上默认值以后的样子：它的密码、口令对
    /// 这种登录作数（存、取时都照它对）。
    pub fn ssh_bound(&self, home: &str, host: &Host) -> Server {
        let store = Store {
            hosts: vec![host.clone()],
            groups: self.ssh_groups(home),
            keys: self.ssh_keys(home),
            ..Store::default()
        };
        loose(&store.resolved(&host.id).unwrap_or_else(|| host.clone()))
    }

    /// 加一台远程页的主机，或者按 id 换掉它的设置。
    pub fn put_host(&mut self, home: &str, host: Host, cx: &mut Context<Self>) -> bool {
        self.apply(home, vec![Op::PutHost { host }], cx)
    }

    /// 手动选远程页的主机 `id` 的系统标志；空的是改回自动识别。
    pub fn mark_host(&mut self, home: &str, id: &str, mark: &str, cx: &mut Context<Self>) -> bool {
        let op = Op::MarkHost {
            id: id.to_string(),
            mark: mark.to_string(),
        };
        self.apply(home, vec![op], cx)
    }

    /// 主机 `key` 和本机一起同步：在本机的参与名单里。
    fn synced_with(&self, key: &str) -> bool {
        let (Some(local), Some(machine)) = (self.machines.get(LOCAL), self.ssh_machine(key)) else {
            return false;
        };
        let members = &local.store.replica.members;
        (members.get(&machine)).is_some_and(|member| !member.is_gone())
    }

    /// 开、关一台主机（机器标识，空的是总开关）上 `class` 这一类的同步：各台都照这个。
    pub fn set_sync(
        &mut self,
        home: &str,
        class: Class,
        machine: &str,
        on: bool,
        cx: &mut Context<Self>,
    ) {
        let op = Op::SetSync {
            class,
            machine: machine.to_string(),
            on,
        };
        // 在别的主机的窗口里打开：那台登录不了本机，它说打开了本机不收（见 `fr_core::replica`）。开关是在本机
        // 上拨的，本机也打开
        let shut = |local: &crate::machines::Machine| {
            let replica = &local.store.replica;
            let off = match machine.is_empty() {
                true => !replica.class_on(class),
                false => !replica.on(class, machine),
            };
            local.live && off
        };
        let here = on && home != LOCAL && self.machines.get(LOCAL).is_some_and(shut);
        if here && self.synced_with(home) {
            self.apply(LOCAL, vec![op.clone()], cx);
        }
        self.apply(home, vec![op], cx);
    }

    pub fn put_snippet(&mut self, home: &str, snippet: Snippet, cx: &mut Context<Self>) -> bool {
        self.apply(home, vec![Op::PutSnippet { snippet }], cx)
    }

    /// 删快捷命令；选它作「连接后运行」的主机跟着清空。
    pub fn remove_snippet(&mut self, home: &str, id: &str, cx: &mut Context<Self>) -> bool {
        self.apply(home, vec![Op::RemoveSnippet { id: id.to_string() }], cx)
    }

    /// 加一条端口转发，或者按 id 换掉。开着的由那台主机照新的重起。
    pub fn put_forward(&mut self, home: &str, forward: Forward, cx: &mut Context<Self>) -> bool {
        self.apply(home, vec![Op::PutForward { forward }], cx)
    }

    pub fn remove_forward(&mut self, home: &str, id: &str, cx: &mut Context<Self>) -> bool {
        self.apply(home, vec![Op::RemoveForward { id: id.to_string() }], cx)
    }

    /// 改密钥的名称、设成默认（私钥不变）。
    pub fn put_key(&mut self, home: &str, key: Key, cx: &mut Context<Self>) -> bool {
        self.apply(home, vec![Op::PutKey { key }], cx)
    }

    pub fn put_group(&mut self, home: &str, group: Group, cx: &mut Context<Self>) -> bool {
        self.apply(home, vec![Op::PutGroup { group }], cx)
    }

    /// 只填名称新建一个分组（主机表单的「新建分组…」），在 `parent` 下面。返回它的 id。
    pub fn add_group(
        &mut self,
        home: &str,
        name: String,
        parent: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let id = self.ssh_new_id(home, 'g');
        let group = Group {
            id: id.clone(),
            name,
            parent,
            ..Group::default()
        };
        self.put_group(home, group, cx).then_some(id)
    }

    pub fn remove_group(&mut self, home: &str, id: &str, cx: &mut Context<Self>) -> bool {
        self.apply(home, vec![Op::RemoveGroup { id: id.to_string() }], cx)
    }
}

#[cfg(test)]
mod tests {
    use super::{entry, host_of, kept, loose};
    use crate::settings::{Auth, Server};

    #[test]
    fn 表单里填的主机存进主机表再读回来_各项不变() {
        let server = Server {
            id: "h1".into(),
            name: "web".into(),
            destination: "dev@203.0.113.7:2222".into(),
            forward_agent: true,
            auth: Auth::Key,
            identity_file: Some("key:k1".into()),
            jump: Some("h0".into()),
            start_dir: Some("/srv".into()),
            ..Server::default()
        };
        let host = kept(&server);
        assert_eq!(loose(&host), server);
        // 分组、备注、连接后运行不在表单的那种写法里
        assert_eq!((host.group, host.note, host.run), (None, None, None));
        assert_eq!(host.key.as_deref(), Some("k1"));
        // 用密码登录的不带密钥
        let password = Server {
            auth: Auth::Password,
            ..server
        };
        assert_eq!(kept(&password).key, None);
        assert!(kept(&password).password_auth);
    }

    #[test]
    fn 终端列表里的条目和主机互相认得() {
        let local = entry("", "s1");
        assert_eq!(
            (local.server.as_deref(), local.path.as_str()),
            (None, "ssh/s1")
        );
        assert_eq!(host_of(&local), Some("s1"));
        let remote = entry("a", "h2");
        assert_eq!(remote.server.as_deref(), Some("a"));
        assert_eq!(host_of(&remote), Some("h2"));
    }
}
