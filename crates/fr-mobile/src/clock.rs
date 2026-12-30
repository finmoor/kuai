//! 时区：界面上的时间按我的时区写，后面附主机的（见 [`fr_core::zone`]）。

use fr_core::zone::{self, Clocks, Zone};

use crate::app::Core;

/// 选时区时的一行，见 [`zone::Choice`]。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ZoneRow {
    pub name: String,
    pub city: String,
    pub note: String,
    pub offset: String,
    pub time: String,
}

fn now() -> i64 {
    (fr_core::store::now_ms() / 1000) as i64
}

fn row(one: zone::Choice) -> ZoneRow {
    ZoneRow {
        name: one.name,
        city: one.city,
        note: one.note,
        offset: one.offset,
        time: one.time,
    }
}

/// 能选的时区；城市名、时区名、`+8` 都能搜。
#[uniffi::export]
pub fn zone_choices(query: String) -> Vec<ZoneRow> {
    (zone::choices(&query, now()).into_iter())
        .map(row)
        .collect()
}

/// 「跟随系统」那一项。
#[uniffi::export]
pub fn zone_system() -> ZoneRow {
    row(zone::system_choice(now()))
}

/// 时区 `name` 怎么叫（「上海 UTC+8」）；空的是系统的。
#[uniffi::export]
pub fn zone_label(name: String) -> String {
    let zone = match name.as_str() {
        "" => zone::system(),
        name => Zone::named(name).unwrap_or_else(zone::system),
    };
    zone.label(now())
}

/// 1970 年以来第 `secs` 秒那一刻，我的时区比 UTC 快几分钟。
#[uniffi::export]
pub fn zone_offset(secs: i64) -> i32 {
    zone::mine().offset_at(secs)
}

#[uniffi::export]
impl Core {
    /// 我的时区：设置里选的 `picked`（空的是跟随系统）；`system` 是系统时区的名字，`offset` 是它现在比 UTC
    /// 快几分钟（名字认不出时用）。变了的，已经算好的界面重算一次。
    pub fn set_zone(&self, picked: String, system: String, offset: i32) {
        if zone::set_mine(&picked, &system, offset) {
            self.inner.publish_hosts();
            self.inner.publish_all();
        }
    }

    /// 我这里和主机 `host` 上现在几点（「22:34 · 主机 06:34（UTC-8）」）；时区一样的、没连上的是空的。
    pub fn now_text(&self, host: String) -> String {
        let (clocks, now) = (Clocks::new(self.zone_of(&host)), now());
        match clocks.differs(now) {
            true => clocks.now_text(now),
            false => String::new(),
        }
    }

    /// 1970 年以来第 `secs` 秒那一刻主机是几点（「主机 12-30 17:00」）；和我这边一样的是空的。
    pub fn host_said(&self, host: String, secs: i64) -> String {
        (Clocks::new(self.zone_of(&host)).host_said(secs)).unwrap_or_default()
    }
}

impl Core {
    fn zone_of(&self, host: &str) -> Option<Zone> {
        let conn = self.inner.conn_of(host)?;
        conn.hello.clock.as_ref().map(Zone::of_clock)
    }
}
