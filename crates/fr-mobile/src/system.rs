//! 主机信息：主机页的一组占用、「概览」，SSH 主机详情里的「负载」。写成什么字、哪里换颜色在
//! [`fr_front::system`]（和网页端同一套）。

use std::sync::Arc;
use std::time::Duration;

use fr_channel::{Connection, Samples, Unsupported};
use fr_core::system::SystemInfo;
pub use fr_front::system::*;
use futures::StreamExt as _;
use tokio::task::AbortHandle;

use crate::app::Core;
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

    /// 读 `host` 的 SSH 页里主机 `id` 的负载，`top` 时连同占用最多的进程。不问密码：连着终端的才读。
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
