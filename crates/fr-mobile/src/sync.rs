//! 「此主机 › 同步」：这台主机和别的主机同步得怎么样、开关、没换上的重试、核对设备码
//! （写给人看的都在 [`fr_front::sync`]）。

use std::time::{Duration, Instant};

use fr_core::i18n::tr;
use fr_core::ledger::Class;
use fr_core::protocol::{CAP_SYNC, method};
use fr_core::store::{Op, now_ms};
use fr_core::sync::{Forget, Pick, Status, Trust};
use fr_front::sync::{self, Clock, SyncBoard};
use serde::Serialize;

use crate::app::{Core, CoreError};
use crate::manage::failed;
use crate::ssh::runtime;

/// 「立即同步」最多等这么久，等不到也不再转
const PATIENCE: Duration = Duration::from_secs(8);

#[uniffi::export]
impl Core {
    /// 「同步」页；`offset` 是手机所在时区比 UTC 快几分钟。主机的 Kuai 太旧、没连着是错误。
    pub fn sync_board(&self, host: String, offset: i32) -> Result<SyncBoard, CoreError> {
        let status = self.sync_status(&host, false)?;
        let clock = Clock {
            now: now_ms(),
            offset,
        };
        let board =
            (self.inner).read_board(&host, |board| sync::board(board.store(), &status, clock));
        let mut board = board.ok_or_else(|| failed(tr("主机未连接")))?;
        name_this(&mut board, &status.me);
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

    /// 开、关一台主机（`machine` 空着是整类）上 `class` 这一类的同步。
    pub fn set_sync(
        &self,
        host: String,
        class: String,
        machine: String,
        on: bool,
    ) -> Result<(), CoreError> {
        let class = Class::find(&class).ok_or_else(|| failed(&class))?;
        let conn = self.live(&host)?;
        let op = Op::SetSync { class, machine, on };
        runtime().block_on(conn.state_apply(vec![op]))?;
        Ok(())
    }

    /// 没换上的再换一次（[`SyncOdd`](fr_front::sync::SyncOdd) 的 `key`、`seen`）。
    pub fn sync_retry(&self, host: String, key: String, seen: String) -> Result<(), CoreError> {
        self.sync_act(&host, method::SYNC_RETRY, pick(key, &seen, false))
    }

    /// 用着自己的重新参与：换成各台的，或者（`mine`）各台换成这台的。
    pub fn sync_join(
        &self,
        host: String,
        key: String,
        seen: String,
        mine: bool,
    ) -> Result<(), CoreError> {
        self.sync_act(&host, method::SYNC_JOIN, pick(key, &seen, mine))
    }

    /// 核对过设备码 `code`：`machine` 的更改以后直接用。
    pub fn sync_trust(&self, host: String, machine: String, code: String) -> Result<(), CoreError> {
        let on = true;
        self.sync_act(&host, method::SYNC_TRUST, Trust { machine, on, code })
    }

    /// 不用了的主机从同步里移除。
    pub fn sync_forget(&self, host: String, machine: String) -> Result<(), CoreError> {
        self.sync_act(&host, method::SYNC_FORGET, Forget { machine })
    }

    /// 在这台上删掉（插件是卸载）`key`（`plg:名字`、`pre:编号`、`not:编号`、`frg:主机名`），别处跟着删时写进
    /// 确认框的一句；只动这台、问不到是空的。
    pub fn sync_also_gone(&self, host: String, key: String) -> String {
        let Ok(status) = self.sync_status(&host, false) else {
            return String::new();
        };
        let said = (self.inner).read_board(&host, |board| {
            fr_core::sync_view::also_gone(board.store(), &status, &key)
        });
        said.unwrap_or_default()
    }
}

/// 连着的那台（机器标识 `me`）写「此主机」：手机上的「本机」是手机。
fn name_this(board: &mut SyncBoard, me: &str) {
    let lines = (board.classes.iter_mut()).flat_map(|class| class.lines.iter_mut());
    for line in lines.filter(|line| line.machine == me) {
        // 主机名单一类后面还有「可连接其他主机」
        let (said, now) = match line.off {
            true => (
                tr("本机 · 已关闭"),
                format!("{} · {}", tr("此主机"), tr("已关闭")),
            ),
            false => (tr("本机"), tr("此主机").to_string()),
        };
        line.sub = format!("{now}{}", line.sub.strip_prefix(said).unwrap_or_default());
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

fn pick(key: String, seen: &str, mine: bool) -> Pick {
    Pick {
        key,
        seen: serde_json::from_str(seen).unwrap_or_default(),
        mine,
    }
}

impl Core {
    fn sync_status(&self, host: &str, now: bool) -> Result<Status, CoreError> {
        let conn = self.live(host)?;
        if !conn.can(CAP_SYNC) {
            return Err(failed(tr("需要更新 Kuai")));
        }
        Ok(runtime().block_on(conn.sync_status(now))?)
    }

    fn sync_act(
        &self,
        host: &str,
        method: &'static str,
        params: impl Serialize,
    ) -> Result<(), CoreError> {
        let params = serde_json::to_value(params).unwrap_or_default();
        Ok(runtime().block_on(self.live(host)?.sync_act(method, params))?)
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
            peers: vec![Peer {
                machine: "b".into(),
                ..Peer::default()
            }],
            ..Status::default()
        };
        let clock = Clock { now: 0, offset: 0 };
        let mut board = sync::board(&Default::default(), &status, clock);
        name_this(&mut board, "a");
        for class in &board.classes {
            let of = |machine: &str| class.lines.iter().find(|line| line.machine == machine);
            let me = match class.id == "hosts" {
                true => format!("{} · {}", tr("此主机"), tr("可连接其他主机")),
                false => tr("此主机").to_string(),
            };
            assert_eq!(of("a").unwrap().sub, me);
            assert_eq!(of("b").unwrap().sub, tr("未连接"));
        }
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
