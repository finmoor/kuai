//! 「此主机 › 同步」：这台主机和别的主机同步得怎么样、开关、没换上的重试、核对设备码
//! （写给人看的都在 [`fr_front::sync`]）。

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

#[uniffi::export]
impl Core {
    /// 「同步」页。`now`：请主机马上同步一次；`offset` 是手机所在时区比 UTC 快几分钟。主机的 Kuai 太旧、
    /// 没连着是错误。
    pub fn sync_board(&self, host: String, now: bool, offset: i32) -> Result<SyncBoard, CoreError> {
        let status = self.sync_status(&host, now)?;
        let clock = Clock {
            now: now_ms(),
            offset,
        };
        let board =
            (self.inner).read_board(&host, |board| sync::board(board.store(), &status, clock));
        board.ok_or_else(|| failed(tr("主机未连接")))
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
