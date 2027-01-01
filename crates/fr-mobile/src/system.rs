//! 主机信息：主机列表里各台的占用，主机页的一组占用、会话占用、「概览」，SSH 主机详情里的「负载」。写成什么字、
//! 哪里换颜色在 [`fr_front::system`]、[`fr_front::uses`]（和网页端同一套）。

use std::sync::Arc;
use std::time::Duration;

use fr_channel::{Connection, Samples, Unsupported};
use fr_core::protocol::{CAP_SYSTEM, CAP_USES};
use fr_core::system::{AskHosts, HostsInfo, SystemInfo};
pub use fr_front::system::*;
use fr_front::uses::{self, Look, SessionUse, Share};
use futures::StreamExt as _;
use tokio::task::AbortHandle;

use crate::app::{Core, HUB};
use crate::board::Tool;
use crate::ssh::runtime;

/// 断了、出错以后隔多久再读
const RETRY: Duration = Duration::from_secs(15);

/// 收一台主机的占用。
#[uniffi::export(with_foreign)]
pub trait LoadListener: Send + Sync {
    fn changed(&self, info: InfoView);
    /// 这台读不了（SSH 主机不是 Linux），不会再来
    fn unsupported(&self);
}

/// 主机列表里的一台：量到的几样。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct HostLoad {
    /// 编号同 [`crate::app::HostView::id`]
    pub id: String,
    pub info: InfoView,
}

/// 收主机列表里各台的占用。
#[uniffi::export(with_foreign)]
pub trait LoadsListener: Send + Sync {
    /// 量得到的各台；连不上的、对面太旧的不在里面
    fn changed(&self, loads: Vec<HostLoad>);
}

/// 会话占用：各个会话占了多少，占内存多的在前。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct HostUses {
    /// 内存条：会话、其他程序、可用
    pub split: Vec<Share>,
    pub sessions: Vec<HostUse>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct HostUse {
    pub tool: Tool,
    pub one: SessionUse,
}

/// 收一台主机的会话占用。
#[uniffi::export(with_foreign)]
pub trait UsesListener: Send + Sync {
    fn changed(&self, uses: HostUses);
}

/// 正在读的一台：停下、丢掉为止。
#[derive(uniffi::Object)]
pub struct LoadWatch(AbortHandle);

impl Drop for LoadWatch {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[uniffi::export]
impl LoadWatch {
    pub fn stop(&self) {
        self.0.abort();
    }
}

#[uniffi::export]
impl Core {
    /// 读主机 `host` 的占用，约 2 秒一份；[`Core::host_extras`] 里有 `system` 的才读得到。`name` 是界面上
    /// 它的名字。
    pub fn watch_host(
        &self,
        host: String,
        name: String,
        listener: Arc<dyn LoadListener>,
    ) -> Arc<LoadWatch> {
        self.watch_load(host, name, listener, |conn| conn.system_watch())
    }

    /// 读主机 `host` 上各个会话的占用，约 2 秒一份；[`Core::host_extras`] 里有 `uses` 的才读得到。
    pub fn watch_uses(&self, host: String, listener: Arc<dyn UsesListener>) -> Arc<LoadWatch> {
        let inner = Arc::downgrade(&self.inner);
        let task = runtime().spawn(async move {
            loop {
                let conn = inner.upgrade().and_then(|inner| inner.conn_of(&host));
                if let Some(conn) = conn.filter(|conn| conn.can(CAP_USES)) {
                    let mut samples = conn.system_uses(false);
                    while let Some(Ok(sample)) = samples.next().await {
                        let seen = inner.upgrade().and_then(|inner| {
                            inner.read_board(&host, |board| {
                                let tag = |term: &str| board.tag(term, |cap| conn.can(cap));
                                let seen = uses::view(&sample, &Look::default(), tag);
                                let row = |one: SessionUse| {
                                    let tool = board.tool(&one.tag.term)?;
                                    Some(HostUse { tool, one })
                                };
                                HostUses {
                                    split: seen.split,
                                    sessions: seen.sessions.into_iter().filter_map(row).collect(),
                                }
                            })
                        });
                        if let Some(seen) = seen {
                            listener.changed(seen);
                        }
                    }
                }
                tokio::time::sleep(RETRY).await;
            }
        });
        Arc::new(LoadWatch(task.abort_handle()))
    }

    /// 读主机列表里各台的占用（只有 CPU、内存、磁盘），由电脑去量：没连着的安静地连上再问。哪台变了来一份新的。
    pub fn watch_hosts(&self, listener: Arc<dyn LoadsListener>) -> Arc<LoadWatch> {
        let inner = Arc::downgrade(&self.inner);
        let task = runtime().spawn(async move {
            loop {
                let conn = inner.upgrade().and_then(|inner| inner.conn_of(HUB));
                if let Some(conn) = conn.filter(|conn| conn.can(CAP_SYSTEM)) {
                    let mut samples = conn.system_hosts(AskHosts::All);
                    while let Some(Ok(all)) = samples.next().await {
                        if let Some(inner) = inner.upgrade() {
                            for (id, _, info) in measured(&all) {
                                inner.learn_os(id, &info.os);
                            }
                        }
                        listener.changed(loads(&all));
                    }
                }
                tokio::time::sleep(RETRY).await;
            }
        });
        Arc::new(LoadWatch(task.abort_handle()))
    }

    /// 读 `host` 的远程页里主机 `id` 的负载，`top` 时连同占用最多的进程。不问密码：连着终端的才读。
    pub fn watch_ssh(
        &self,
        host: String,
        id: String,
        name: String,
        top: bool,
        listener: Arc<dyn LoadListener>,
    ) -> Arc<LoadWatch> {
        self.watch_load(host, name, listener, move |conn| {
            conn.ssh_load(&id, Default::default(), top)
        })
    }
}

impl Core {
    fn watch_load(
        &self,
        host: String,
        name: String,
        listener: Arc<dyn LoadListener>,
        ask: impl Fn(&Connection) -> Samples<SystemInfo> + Send + 'static,
    ) -> Arc<LoadWatch> {
        let inner = Arc::downgrade(&self.inner);
        let task = runtime().spawn(async move {
            loop {
                let conn = inner.upgrade().and_then(|inner| inner.conn_of(&host));
                if let Some(mut samples) = conn.map(|conn| ask(&conn)) {
                    while let Some(sample) = samples.next().await {
                        match sample {
                            Ok(info) => listener.changed(view(&info, &name)),
                            Err(err) if err.is::<Unsupported>() => return listener.unsupported(),
                            Err(_) => break,
                        }
                    }
                }
                tokio::time::sleep(RETRY).await;
            }
        });
        Arc::new(LoadWatch(task.abort_handle()))
    }
}

/// 量到了的各台：编号、名称、占用。答的那台是电脑自己。
fn measured(all: &HostsInfo) -> impl Iterator<Item = (&str, &str, &SystemInfo)> {
    all.hosts.iter().filter_map(|one| {
        let id = match one.host.is_empty() {
            true => HUB,
            false => &one.host,
        };
        Some((id, one.name.as_str(), one.info.as_ref()?))
    })
}

fn loads(all: &HostsInfo) -> Vec<HostLoad> {
    measured(all)
        .map(|(id, name, info)| HostLoad {
            id: id.to_string(),
            info: view(info, name),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::system::HostInfo;

    #[test]
    fn 各台的占用_电脑自己换成它的编号_没量到的不在里面() {
        let host = |id: &str, info: Option<SystemInfo>| HostInfo {
            host: id.into(),
            info,
            ..HostInfo::default()
        };
        let got = loads(&HostsInfo {
            hosts: vec![
                host("", Some(SystemInfo::default())),
                host("nas", Some(SystemInfo::default())),
                host("old", None),
            ],
        });
        let ids: Vec<&str> = got.iter().map(|one| one.id.as_str()).collect();
        assert_eq!(ids, [HUB, "nas"]);
    }
}
