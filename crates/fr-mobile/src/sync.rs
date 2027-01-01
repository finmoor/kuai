//! 「主机」页：各台主机共用的设置传到了没有，没换上的重试
//! （写给人看的都在 [`fr_front::sync`]）。

use std::time::{Duration, Instant};

use fr_core::i18n::tr;
use fr_core::protocol::{CAP_SYNC, method};
use fr_core::span::Span;
use fr_core::store::now_ms;
use fr_core::sync::{Pick, Status};
use fr_front::board::Board;
use fr_front::sync::{self, Clock, HostTags, HostsBoard};

use crate::app::{Core, CoreError};
use crate::manage::failed;
use crate::ssh::runtime;

/// 「立即同步」最多等这么久，等不到也不再转
const PATIENCE: Duration = Duration::from_secs(8);

#[uniffi::export]
impl Core {
    /// 「主机」页；`offset` 是手机所在时区比 UTC 快几分钟。主机的 Kuai 太旧、没连着是错误。
    pub fn hosts_board(&self, host: String, offset: i32) -> Result<HostsBoard, CoreError> {
        let status = self.sync_status(&host, false)?;
        let clock = Clock {
            now: now_ms(),
            offset,
        };
        let board =
            (self.inner).read_board(&host, |board| sync::board(board.store(), &status, clock));
        let mut board = board.ok_or_else(|| failed(tr("主机未连接")))?;
        name_this(&mut board);
        Ok(board)
    }

    /// 「立即同步」：请主机马上和各台同步一次，都试过了（或者等够了 [`PATIENCE`]）才回来。
    pub fn sync_now(&self, host: String) -> Result<(), CoreError> {
        let before = self.sync_status(&host, false)?;
        let mut status = self.sync_status(&host, true)?;
        let end = Instant::now() + PATIENCE;
        while waits(&before, &status) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(300));
            status = self.sync_status(&host, false)?;
        }
        Ok(())
    }

    /// 删除的确认里多写的一句（[`sync::also_gone`]）。
    pub fn also_gone_on(&self, host: String) -> String {
        self.also_gone(&host)
    }

    /// 插件 `name` 用在哪几台（`span`：[`Span`] 的 JSON）写成标签。
    pub fn host_tags(&self, host: String, name: String, span: String) -> HostTags {
        let key = fr_core::ledger::key(fr_core::ledger::PLUGIN, &name);
        self.spanned(&host, |board| {
            sync::host_tags(board.store(), board.machine(), &key, &span_of(&span))
        })
    }

    /// 菜单里点了 `pick`（`all`、`none`、机器标识）以后用在哪几台。
    pub fn host_picked(&self, host: String, span: String, pick: String) -> String {
        let picked: Span = self.spanned(&host, |board| {
            sync::picked(board.store(), board.machine(), &span_of(&span), &pick)
        });
        serde_json::to_string(&picked).unwrap_or_default()
    }

    /// 用在哪几台里有没有 `host` 这台。
    pub fn span_here(&self, host: String, span: String) -> bool {
        self.spanned(&host, |board| span_of(&span).on(board.machine()))
    }

    /// 没换上的再换一次（[`SyncOdd`](fr_front::sync::SyncOdd) 的 `key`）。
    pub fn sync_retry(&self, host: String, key: String) -> Result<(), CoreError> {
        let params = serde_json::to_value(Pick { key }).unwrap_or_default();
        let conn = self.live(&host)?;
        Ok(runtime().block_on(conn.sync_act(method::SYNC_RETRY, params))?)
    }
}

/// 连着的那台写「此主机」：手机上的「本机」是手机。
fn name_this(board: &mut HostsBoard) {
    for line in board.hosts.iter_mut().filter(|line| line.me) {
        line.sub = tr("此主机").to_string();
    }
}

/// 还有主机没轮到：没出错，上次同步成的时刻也还是 `before` 里的。
fn waits(before: &Status, now: &Status) -> bool {
    let at = |server: &str| {
        let mut peers = before.peers.iter();
        peers
            .find(|peer| peer.server == server)
            .and_then(|peer| peer.ok_at)
    };
    (now.peers.iter()).any(|peer| peer.error.is_none() && peer.ok_at == at(&peer.server))
}

fn span_of(text: &str) -> Span {
    serde_json::from_str(text).unwrap_or_default()
}

impl Core {
    pub(crate) fn also_gone(&self, host: &str) -> String {
        self.spanned(host, |board| {
            sync::also_gone(board.store(), board.machine())
        })
    }

    /// 没连过 `host` 的是默认值。
    fn spanned<T: Default>(&self, host: &str, read: impl FnOnce(&Board) -> T) -> T {
        self.inner.read_board(host, read).unwrap_or_default()
    }

    fn sync_status(&self, host: &str, now: bool) -> Result<Status, CoreError> {
        let conn = self.live(host)?;
        if !conn.can(CAP_SYNC) {
            return Err(failed(tr("需要更新 Kuai")));
        }
        Ok(runtime().block_on(conn.sync_status(now))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::sync::Peer;

    #[test]
    fn 连着的那台写此主机() {
        let status = Status {
            me: "a".into(),
            ..Status::default()
        };
        let clock = Clock { now: 0, offset: 0 };
        let mut board = sync::board(&Default::default(), &status, clock);
        name_this(&mut board);
        assert_eq!(board.hosts[0].sub, tr("此主机"));
    }

    #[test]
    fn 立即同步等到各台都试过() {
        let of = |peers: &[(&str, Option<u64>, bool)]| Status {
            peers: (peers.iter())
                .map(|(server, ok_at, bad)| Peer {
                    server: server.to_string(),
                    ok_at: *ok_at,
                    error: bad.then(|| "x".to_string()),
                    ..Peer::default()
                })
                .collect(),
            ..Status::default()
        };
        let before = of(&[("a", Some(5), false), ("b", None, false)]);
        assert!(waits(&before, &before));
        assert!(waits(
            &before,
            &of(&[("a", Some(9), false), ("b", None, false)])
        ));
        assert!(!waits(
            &before,
            &of(&[("a", Some(9), false), ("b", Some(9), false)])
        ));
        // 连不上的不等
        assert!(!waits(
            &before,
            &of(&[("a", Some(9), false), ("b", None, true)])
        ));
        assert!(!waits(&of(&[]), &of(&[])));
    }
}
