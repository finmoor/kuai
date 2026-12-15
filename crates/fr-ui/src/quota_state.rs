//! 各台主机问到的订阅额度：全局存着，会话页左栏底部（`term_overview::quota`）和转交的菜单都用。

use std::collections::HashMap;
use std::time::Instant;

use fr_core::quota as q;
use gpui_kit::{App, Global};

/// 各台主机问到的额度（主机的键 → 那台的）。
#[derive(Default)]
pub struct Book(pub HashMap<String, Slot>);

impl Global for Book {}

#[derive(Default)]
pub struct Slot {
    /// 上一次问到的，和收到它的时刻
    pub quota: Option<(q::Quota, Instant)>,
    /// 上一次问的预设：变了（加了、改了预设）马上重问
    pub sources: Vec<q::Source>,
    /// 最近一次开始问的时刻
    pub asked: Option<Instant>,
    pub asking: bool,
    /// 最近一次问 kuaid 失败的原因（断线、超时）；上面留着之前问到的
    pub failed: Option<String>,
    /// 正在问的那一次的编号（[`next_ticket`]）：回来时对不上（期间主机改了地址，见 [`forget`]）的作废
    pub ticket: u64,
}

/// 问一次额度的编号，进程里不重复。
pub fn next_ticket() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// 这几台主机（键满足 `gone`）换了地址、移除了：问到的额度是原来那台的，不留；还在路上的回来也不算。
pub fn forget(gone: impl Fn(&String) -> bool, cx: &mut App) {
    if cx.has_global::<Book>() {
        cx.global_mut::<Book>().0.retain(|key, _| !gone(key));
    }
}

pub use fr_core::quota::span_used;

/// 主机 `host` 上预设 `name` 所用订阅本周已用多少（转交的菜单里写）；还没问到、没有每周一档的是
/// None。
pub fn weekly_used(host: &str, name: &str, cx: &App) -> Option<u8> {
    let (quota, _) = cx.try_global::<Book>()?.0.get(host)?.quota.as_ref()?;
    let account = (quota.accounts.iter())
        .find(|account| account.name == name || account.also.iter().any(|also| also == name))?;
    span_used(account, true)
}
