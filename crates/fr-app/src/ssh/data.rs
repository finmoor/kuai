//! SSH 页的数据：主机、分组、快捷命令、端口转发保存在窗口的那台主机上（它的 kuaid 的状态文件，
//! [`fr_core::store::Store`] 的 `hosts`、`groups`、`snippets`、`forwards`），由它发起连接。
//!
//! SSH 页的主机只在 SSH 页添加，只用 SSH。它和左上角主机菜单里管理的主机（这台电脑设置里的主机
//! 列表：装常驻进程，能切换过去）是两回事：互不列出，跳板机也只在各自那张表里选。同一台机器两边
//! 都要用就各加一次。
//!
//! 密码、私钥口令：本机窗口存系统的凭据管理器（`secrets`），开终端时随 `ssh_open` 带上；别的主机的
//! 窗口存在那台主机上（`ssh_secret`）。

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use fr_channel::Connection;
use fr_core::store::{Forward, Group, Host, Op, Snippet};
use gpui_kit::*;

use crate::app_state::{AppState, ConnStatus, Connecting};
use crate::machines::LOCAL;
use crate::settings::{Auth, RepoEntry, Server};

/// SSH 终端在 kuaid 里的会话名字的开头（后面是主机 id），也是它在终端列表里那个「仓库」的路径。
pub const KEY: &str = fr_core::protocol::SSH_KEY;

/// 分组可选的颜色
pub const GROUP_COLORS: [&str; 6] = [
    "#fb7185", "#fbbf24", "#34d399", "#8aaaff", "#c4a7ff", "#94a3b8",
];

/// 表单里填的一台主机（设置里的写法）写成 SSH 页主机表里的样子（不含密码）。分组、备注、连接后
/// 运行不在那种写法里，另填。
pub fn kept(server: &Server) -> Host {
    Host {
        id: server.id.clone(),
        name: server.name.clone(),
        destination: server.destination.clone(),
        forward_agent: server.forward_agent,
        password_auth: server.auth == Auth::Password,
        identity_file: server.key_file().map(str::to_string),
        jump: server.jump.clone(),
        start_dir: server.start_dir.clone(),
        ..Host::default()
    }
}

/// 反过来：SSH 页的主机写成设置里的样子（表单、凭据的绑定用）。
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
        identity_file: host.identity_file.clone(),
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

fn millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

impl AppState {
    /// 电脑 `home` 现在连着的连接。
    pub fn ssh_conn(&self, home: &str) -> Option<Arc<Connection>> {
        match self.status(home) {
            ConnStatus::Ready(conn) => Some(conn),
            _ => None,
        }
    }

    /// 连电脑 `home`（已经连着就沿用）。
    pub fn ssh_connect(&mut self, home: &str, cx: &mut Context<Self>) -> Connecting {
        match home == LOCAL {
            true => self.connect_local(cx),
            false => self.connect(home, cx),
        }
    }

    /// 电脑 `home` 的 SSH 页主机表。
    pub fn ssh_hosts(&self, home: &str) -> Vec<Host> {
        self.machine(home)
            .map(|machine| machine.store.hosts.clone())
            .unwrap_or_default()
    }

    pub fn ssh_host(&self, home: &str, id: &str) -> Option<Host> {
        self.machine(home)?.store.host(id).cloned()
    }

    pub fn ssh_groups(&self, home: &str) -> Vec<Group> {
        self.machine(home)
            .map(|machine| machine.store.groups.clone())
            .unwrap_or_default()
    }

    /// 电脑 `home` 的分组能不能有上级：它的常驻进程认得（见 [`fr_core::protocol::SSH_TREE_SINCE`]）。
    /// 本机的还没接上时先攒着，算能。
    pub fn ssh_tree(&self, home: &str) -> bool {
        match self.task_protocol(home) {
            Some(protocol) => protocol >= fr_core::protocol::SSH_TREE_SINCE,
            None => home == LOCAL,
        }
    }

    pub fn ssh_snippets(&self, home: &str) -> Vec<Snippet> {
        self.machine(home)
            .map(|machine| machine.store.snippets.clone())
            .unwrap_or_default()
    }

    pub fn ssh_forwards(&self, home: &str) -> Vec<Forward> {
        self.machine(home)
            .map(|machine| machine.store.forwards.clone())
            .unwrap_or_default()
    }

    /// 主机上次连接的时刻（Unix 秒）。
    pub fn ssh_recent(&self, home: &str, id: &str) -> Option<u64> {
        self.machine(home)?.store.recent.get(id).copied()
    }

    /// 主机连接时实际用的设置（套上分组的默认值）。
    pub fn ssh_resolved(&self, home: &str, id: &str) -> Option<Host> {
        self.machine(home)?.store.resolved(id)
    }

    /// 主机实际连的地址：没写用户名的补上分组的默认用户名。
    pub fn ssh_destination(&self, home: &str, host: &Host) -> String {
        match self.ssh_resolved(home, &host.id) {
            Some(resolved) => resolved.destination,
            None => host.destination.clone(),
        }
    }

    /// 连主机 `id` 要依次经过的跳板机的名字。
    pub fn ssh_route(&self, home: &str, id: &str) -> Vec<SharedString> {
        let route = self
            .machine(home)
            .and_then(|machine| machine.store.host_route(id).ok());
        route
            .map(|(_, jumps)| jumps.into_iter().map(|jump| jump.name.into()).collect())
            .unwrap_or_default()
    }

    /// 给新主机、分组、快捷命令起 id：小写（Windows 上的 kuaid 把会话名统一成小写），和 `home`
    /// 上已有的都不重；也不和这台电脑设置里的主机重（本机窗口的密码和它们存在同一个凭据管理器里，
    /// 按 id 分）。
    pub fn ssh_new_id(&self, home: &str, prefix: char) -> String {
        self.ssh_new_ids(home, prefix, 1).remove(0)
    }

    /// 一次起 `count` 个（导入一批主机），互相也不重。
    pub fn ssh_new_ids(&self, home: &str, prefix: char, count: usize) -> Vec<String> {
        let store = self.machine(home).map(|machine| &machine.store);
        let taken = |id: &str| {
            self.settings.server(id).is_some()
                || store.is_some_and(|store| {
                    store.host(id).is_some()
                        || store.group(id).is_some()
                        || store.snippets.iter().any(|snippet| snippet.id == id)
                        || store.forwards.iter().any(|forward| forward.id == id)
                })
        };
        let (mut at, mut ids) = (millis(), Vec::with_capacity(count));
        while ids.len() < count {
            let id = format!("{prefix}{at}");
            if !taken(&id) {
                ids.push(id);
            }
            at += 1;
        }
        ids
    }

    /// 本机窗口开 SSH 终端时带上的密码、口令：目标和跳板机各自存在系统凭据管理器里的。别的主机的
    /// 窗口不带（那台主机自己存着）。
    pub fn ssh_secrets(&self, home: &str, id: &str) -> BTreeMap<String, String> {
        if home != LOCAL {
            return BTreeMap::new();
        }
        let Some(store) = self.machine(LOCAL).map(|machine| &machine.store) else {
            return BTreeMap::new();
        };
        let mut ids = vec![id.to_string()];
        if let Ok((_, jumps)) = store.host_route(id) {
            ids.extend(jumps.into_iter().map(|jump| jump.id));
        }
        ids.into_iter()
            .filter_map(|id| {
                let server = loose(store.host(&id)?);
                Some((id, crate::secrets::for_server(&server)?))
            })
            .collect()
    }

    /// 加一台 SSH 页的主机，或者按 id 换掉它的设置。
    pub fn put_host(&mut self, home: &str, host: Host, cx: &mut Context<Self>) -> bool {
        self.apply(home, vec![Op::PutHost { host }], cx)
    }

    /// 删 SSH 页的主机，连同它开着的 SSH 会话、存着的密码。
    pub fn remove_host(&mut self, home: &str, id: &str, cx: &mut Context<Self>) -> bool {
        if !self.apply(home, vec![Op::RemoveHost { id: id.to_string() }], cx) {
            return false;
        }
        self.close_host_sessions(home, id, cx);
        self.drop_host_secret(home, id, cx);
        true
    }

    /// 结束电脑 `home` 上主机 `id` 开着的 SSH 会话（主机删了、添加到一半取消了）。
    pub fn close_host_sessions(&self, home: &str, id: &str, cx: &App) {
        let Some(conn) = self.ssh_conn(home) else {
            return;
        };
        let path = format!("{KEY}{id}");
        cx.background_executor()
            .spawn(async move {
                let Ok(terms) = conn.term_list().await else {
                    return;
                };
                for term in terms {
                    if crate::terminal::session_number(&path, &term.key).is_some() {
                        let _ = conn.term_close(&term.term).await;
                    }
                }
            })
            .detach();
    }

    /// 删掉主机存着的密码、口令（本机窗口：凭据管理器；别的主机的窗口：那台主机上）。
    pub fn drop_host_secret(&mut self, home: &str, id: &str, cx: &mut Context<Self>) {
        match home == LOCAL {
            true => crate::host_form::drop_secret(id, cx),
            false => {
                if let Some(conn) = self.ssh_conn(home) {
                    cx.background_executor()
                        .spawn(conn.ssh_secret(id, None))
                        .detach();
                }
            }
        }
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

    pub fn put_group(&mut self, home: &str, group: Group, cx: &mut Context<Self>) -> bool {
        self.apply(home, vec![Op::PutGroup { group }], cx)
    }

    /// 只填名称新建一个分组（主机表单的「新建分组…」），在 `parent` 下面：顶层的按已有分组的个数
    /// 轮着给颜色，子分组沿用上级的。返回它的 id。
    pub fn add_group(
        &mut self,
        home: &str,
        name: String,
        parent: Option<String>,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let id = self.ssh_new_id(home, 'g');
        let taken = self.ssh_groups(home).len();
        let parent = parent.filter(|_| self.ssh_tree(home));
        let group = Group {
            id: id.clone(),
            name,
            color: (parent.is_none()).then(|| GROUP_COLORS[taken % GROUP_COLORS.len()].to_string()),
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
            identity_file: Some("~/.ssh/id_web".into()),
            jump: Some("h0".into()),
            start_dir: Some("/srv".into()),
            ..Server::default()
        };
        let host = kept(&server);
        assert_eq!(loose(&host), server);
        // 分组、备注、连接后运行不在表单的那种写法里
        assert_eq!((host.group, host.note, host.run), (None, None, None));
        // 用密码登录的不带私钥文件
        let password = Server {
            auth: Auth::Password,
            ..server
        };
        assert_eq!(kept(&password).identity_file, None);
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
