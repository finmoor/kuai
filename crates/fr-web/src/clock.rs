//! 时区：界面上的时间按我的时区写，后面附主机的（见 [`fr_core::zone`]）。浏览器只给系统时区的名字，换算都在
//! 核心里。

use std::cell::RefCell;

use fr_core::zone::{self, Clocks, Zone};
use wasm_bindgen::prelude::*;

thread_local! {
    /// 连着的主机的时区；旧版的主机没报
    static HOST: RefCell<Option<Zone>> = const { RefCell::new(None) };
}

fn clocks() -> Clocks {
    Clocks::new(HOST.with_borrow(Clone::clone))
}

/// 我的时区：设置里选的 `picked`（空的是跟随系统）；`system` 是浏览器报的名字，`offset` 是它现在比 UTC 快
/// 几分钟（名字认不出时用）。回变了没有。
#[wasm_bindgen]
pub fn set_zone(picked: &str, system: &str, offset: i32) -> bool {
    zone::set_mine(picked, system, offset)
}

/// 握手报的主机的钟（`hello.clock`，JSON）；没报的给空串。
#[wasm_bindgen]
pub fn set_host_clock(clock: &str) {
    let clock = serde_json::from_str::<fr_core::tasks::Clock>(clock).ok();
    HOST.set(clock.map(|clock| Zone::of_clock(&clock)));
}

/// 1970 年以来第 `secs` 秒那一刻，我的时区比 UTC 快几分钟。
#[wasm_bindgen]
pub fn zone_offset(secs: f64) -> i32 {
    zone::mine().offset_at(secs as i64)
}

/// 那一刻主机是几点（「主机 12-30 17:00」）；和我这边一样的是空的。
#[wasm_bindgen]
pub fn host_said(secs: f64) -> String {
    clocks().host_said(secs as i64).unwrap_or_default()
}

/// 我的时间（[`fr_front::clock::ClockRow`]，JSON）。
#[wasm_bindgen]
pub fn my_clock(now: f64) -> String {
    crate::json(&fr_front::clock::mine(now as i64))
}

/// 各台主机现在几点：编号 → [`fr_front::clock::HostTime`]（JSON），不知道时区的没有。`all` 是 `system.watch` 带
/// `hosts` 的一份，`current` 是看着的那台：它旧了没报时用握手时说的。
#[wasm_bindgen]
pub fn host_times(all: &str, current: &str, now: f64) -> Result<String, JsError> {
    let all: fr_core::system::HostsInfo = serde_json::from_str(all)?;
    let times: std::collections::BTreeMap<&str, _> = (all.hosts.iter())
        .filter_map(|one| {
            let told = one.info.as_ref().and_then(|info| info.clock.as_ref());
            let zone = told.map(Zone::of_clock).or_else(|| {
                let here = HOST.with_borrow(Clone::clone);
                here.filter(|_| one.host == current)
            })?;
            Some((one.host.as_str(), fr_front::clock::host(&zone, now as i64)))
        })
        .collect();
    Ok(crate::json(&times))
}

/// 选时区时列的（[`zone::Choice`]，JSON）。
#[wasm_bindgen]
pub fn zone_choices(query: &str, now: f64) -> String {
    crate::json(&zone::choices(query, now as i64))
}

/// 列表里的「跟随系统」（[`zone::Choice`]，JSON）。
#[wasm_bindgen]
pub fn system_zone(now: f64) -> String {
    crate::json(&zone::system_choice(now as i64))
}

/// 时区 `name` 怎么叫（「上海 UTC+8」）；空的是系统的。
#[wasm_bindgen]
pub fn zone_label(name: &str, now: f64) -> String {
    let zone = match name {
        "" => zone::system(),
        name => Zone::named(name).unwrap_or_else(zone::system),
    };
    zone.label(now as i64)
}
