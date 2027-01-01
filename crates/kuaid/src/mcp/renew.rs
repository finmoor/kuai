//! 从目录添加的有没有新版（[`fr_core::mcp_market::renewed`]）：常驻进程隔一阵问一遍，只问还开着的来源。
//!
//! 只问命令型的，网址型的由对方自己更新。换不换由人看过新命令再定（`mcp.renew`）。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::mcp::{Fresh, Renew, Server};
use fr_core::mcp_market::{self, Listed};
use fr_core::protocol::ErrorCode;

use super::{Hub, gone, refuse};
use crate::sync::LockExt as _;

/// 隔多久再问一遍
const AGAIN: Duration = Duration::from_secs(6 * 3600);
/// 没问到的（没联网、来源还没读出来）隔多久再问
const SOON: Duration = Duration::from_secs(60);

/// 哪个来源里的哪个（[`fr_core::mcp::Origin`] 的 `base`、`id`）。
type Place = (String, String);

/// 问到的，不存盘。
#[derive(Default)]
pub struct Latest(Mutex<Looked>);

#[derive(Default)]
struct Looked {
    at: Option<Instant>,
    /// 上次问了哪几个：新加的不用等
    asked: BTreeSet<Place>,
    /// 里面没问到的
    missed: BTreeSet<Place>,
    found: BTreeMap<Place, Vec<Listed>>,
}

impl Latest {
    /// 各个现在是哪一版：变了的，开着的页面要重读。
    pub fn mark(&self) -> Vec<String> {
        let looked = self.0.locked();
        let versions = looked.found.values().flatten();
        versions.map(|one| one.version.clone()).collect()
    }
}

fn place(server: &Server) -> Option<Place> {
    let from = server.from.as_ref().filter(|_| server.is_cmd())?;
    Some((from.base.clone(), from.id.clone()))
}

/// 该问了的在后台问一遍，问到新的告诉各个页面。
pub fn look(hub: &Arc<Hub>) {
    let servers = hub.kept.locked().get().servers.clone();
    let places: BTreeSet<Place> = (servers.iter().filter(|one| one.asked.is_none()))
        .filter_map(|one| place(&one.server))
        .collect();
    {
        let mut looked = hub.latest.0.locked();
        let within = |time: Duration| looked.at.is_some_and(|at| at.elapsed() < time);
        let missed = places.iter().any(|place| looked.missed.contains(place));
        let recent = within(if missed { SOON } else { AGAIN });
        if places.is_empty() || recent && places.is_subset(&looked.asked) {
            return;
        }
        looked.at = Some(Instant::now());
        (looked.asked, looked.missed) = (places.clone(), BTreeSet::new());
    }
    let hub = hub.clone();
    std::thread::spawn(move || {
        let found: BTreeMap<Place, Vec<Listed>> = (places.iter())
            .filter_map(|place| {
                let list = hub.native.plugins().library.newest(&place.0, &place.1)?;
                let own = list.into_iter().filter(|one| one.id == place.1).collect();
                Some((place.clone(), own))
            })
            .collect();
        let missed = (places.into_iter()).filter(|place| !found.contains_key(place));
        hub.latest.0.locked().missed = missed.collect();
        hub.learn(found);
    });
}

impl Hub {
    /// 记下问到的；没问到的照原来的。
    pub(super) fn learn(&self, found: BTreeMap<Place, Vec<Listed>>) {
        let before = self.latest.mark();
        self.latest.0.locked().found.extend(found);
        if self.latest.mark() != before {
            (self.around.changed)();
        }
    }

    /// `server` 有新版的：换好的，和给人看的。
    pub(super) fn fresh(&self, server: &Server) -> Option<(Server, Fresh)> {
        let looked = self.latest.0.locked();
        mcp_market::renewed(server, looked.found.get(&place(server)?)?)
    }

    /// 换成新版。密钥认着整条命令：人看过新命令了，接着用原来的值。
    pub(super) fn renew(&self, ask: &Renew) -> Result<()> {
        let all = self.kept.locked().get().servers.clone();
        let one = all.into_iter().find(|one| one.server.id == ask.id);
        let old = one.filter(|one| one.asked.is_none()).ok_or_else(gone)?;
        let old = old.server;
        let stale = || refuse(ErrorCode::Conflict, tr("内容已变化，请重新查看"));
        let (new, _) = (self.fresh(&old))
            .filter(|(_, fresh)| fresh.version == ask.version)
            .ok_or_else(stale)?;
        if let Some(wrong) = new.wrong() {
            return Err(refuse(ErrorCode::BadRequest, wrong));
        }
        let values = self.values();
        let secrets: Vec<(&str, String)> = (old.secrets())
            .filter_map(|var| Some((var, self.secret_in(&values, &old, var)?)))
            .collect();
        let done = self.kept.locked().change(|kept| {
            let same = |one: &&mut super::One| one.server == old && one.asked.is_none();
            (kept.servers.iter_mut().find(same)).map(|one| one.server = new.clone())
        })?;
        done.ok_or_else(stale)?;
        for (var, value) in secrets {
            self.put_secret(&new, var, &value)?;
        }
        self.changed();
        Ok(())
    }
}
