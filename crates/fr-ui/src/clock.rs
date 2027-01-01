//! 界面上写的时间：按我的时区（设置里选的，见 [`fr_core::zone`]），不按系统的。列表里的悬停看主机几点。
//!
//! 文件名、分支名里的时间不是给人看几点的，照旧用系统的。

use chrono::{DateTime, FixedOffset, Offset as _, TimeZone as _, Utc};
use fr_core::zone::{self, Clocks, Zone};
use gpui_kit::prelude::*;
use gpui_kit::{App, Div, ElementId, SharedString, Stateful, div};

use crate::app_state::AppState;
use crate::settings::Settings;
use crate::ui;

/// 我的时区里的一刻。
pub type At = DateTime<FixedOffset>;

/// 用上设置里选的时区，系统的时区重新读一遍（出门换了时区）。返回变了没有。
pub fn apply(settings: &Settings) -> bool {
    let system = zone::system_name();
    let offset = chrono::Local::now().offset().fix().local_minus_utc() / 60;
    zone::set_mine(&settings.zone, &system, offset)
}

fn local(at: DateTime<Utc>) -> At {
    let offset = zone::mine().offset_at(at.timestamp()) * 60;
    at.with_timezone(&FixedOffset::east_opt(offset).unwrap_or(Utc.fix()))
}

pub fn now() -> At {
    local(Utc::now())
}

/// 1970 年以来第 `secs` 秒那一刻。
pub fn at(secs: i64) -> Option<At> {
    Utc.timestamp_opt(secs, 0).single().map(local)
}

pub fn at_ms(ms: i64) -> Option<At> {
    Utc.timestamp_millis_opt(ms).single().map(local)
}

/// 悬停时写全的一刻：「2026-12-31 14:32」，主机 `key` 的钟不一样的接上主机几点。
pub fn full(key: &str, secs: i64, cx: &App) -> Option<String> {
    let text = at(secs)?.format("%Y-%m-%d %H:%M").to_string();
    Some(of(key, cx).beside(text, secs))
}

/// 列表里的一个时间 `text`：主机那时的钟不一样时，悬停看主机几点（`host`：[`Clocks::host_said`]）。
pub fn cell(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    host: Option<String>,
) -> Stateful<Div> {
    (div().id(id).child(text.into())).when_some(host, |cell, host| {
        cell.tooltip(move |window, cx| ui::tip(host.clone(), window, cx))
    })
}

impl AppState {
    /// 主机 `key` 的时区；没连上过的、旧版的不知道。
    pub fn host_zone(&self, key: &str) -> Option<Zone> {
        let linked = self.live_conn(key);
        let clock = (linked.as_ref()).and_then(|conn| conn.hello.clock.as_ref());
        clock.or_else(|| self.task_clock(key)).map(Zone::of_clock)
    }

    /// 看主机 `key` 上的东西用的两只钟。
    pub fn clocks(&self, key: &str) -> Clocks {
        Clocks::new(self.host_zone(key))
    }
}

/// 看主机 `key` 上的东西用的两只钟，手上没有应用状态时用。
pub fn of(key: &str, cx: &App) -> Clocks {
    let hooks = cx.try_global::<crate::hooks::Hooks>();
    hooks.map_or_else(|| Clocks::new(None), |hooks| hooks.app.read(cx).clocks(key))
}
