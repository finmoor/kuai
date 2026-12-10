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
}

/// 短的一档（`long` 为假：5 小时这样不到一天的）或长的一档（本周这样一天以上的）已用多少，同类有几档
/// 取最高的。只算某个模型的（本周（Fable））不算，只在详情里列；同类全是分模型的（Antigravity CLI
/// 有几组模型时）才算它们。
pub fn span_used(account: &q::Account, long: bool) -> Option<u8> {
    let same = |window: &&q::Window| (window.minutes >= 1440) == long;
    let plain = (account.windows.iter())
        .filter(same)
        .filter(|window| window.scope.is_empty())
        .map(|window| window.used)
        .max();
    plain.or_else(|| account.windows.iter().filter(same).map(|w| w.used).max())
}

/// 主机 `host` 上预设 `name` 所用订阅本周已用多少（转交的菜单里写）；还没问到、没有每周一档的是
/// None。
pub fn weekly_used(host: &str, name: &str, cx: &App) -> Option<u8> {
    let (quota, _) = cx.try_global::<Book>()?.0.get(host)?.quota.as_ref()?;
    let account = (quota.accounts.iter())
        .find(|account| account.name == name || account.also.iter().any(|also| also == name))?;
    span_used(account, true)
}
