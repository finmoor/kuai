//! 左栏底部的「额度」：这台主机上登录的各个订阅已用多少。由主机的 kuaid 去问各程序（`quota.get`，见
//! [`fr_core::quota`]），这里说问什么、把问到的排成行。取哪一档和电脑版同一套（[`quota::headline`]）。

use fr_core::preset;
use fr_core::quota::{self, Quota, QuotaAsk};
use serde::Serialize;

use crate::board::{Board, Tool};

/// 已用到这么多变黄（同电脑版）
const WARN: u8 = 75;

/// 一个订阅。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QuotaRow {
    pub name: String,
    pub tool: Tool,
    /// 订阅（Max、Pro）；没报是空的
    pub plan: String,
    /// 一行写的数是哪一档的（「本周」「5 小时」）和已用百分之多少
    pub label: String,
    pub used: u8,
    /// 快用完了（变黄）
    pub high: bool,
    /// 各档：悬停时列出
    pub windows: Vec<WindowRow>,
    /// 最近一次没读到的原因；上面是之前读到的
    pub error: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WindowRow {
    pub label: String,
    pub used: u8,
    /// 什么时候重置（1970 年以来的秒数）；不知道是 None
    pub resets: Option<u64>,
}

/// `quota.get` 的参数；这台主机上没有能查额度的预设是 None。
pub fn ask(board: &Board, refresh: bool) -> Option<QuotaAsk> {
    let sources = quota::sources(&preset::resolved(board.store()));
    (!sources.is_empty()).then_some(QuotaAsk { sources, refresh })
}

pub fn rows(got: &Quota) -> Vec<QuotaRow> {
    (got.accounts.iter())
        .map(|account| {
            let used = quota::headline(account);
            // 一行写的是哪一档：和 [`quota::headline`] 取数的先后一样
            let label = match (
                quota::span_used(account, true),
                quota::span_used(account, false),
            ) {
                (Some(_), _) => fr_core::i18n::tr("本周").to_string(),
                (None, Some(_)) => (account.windows.iter())
                    .filter(|window| window.minutes < 1440)
                    .max_by_key(|window| window.used)
                    .map(quota::window_label)
                    .unwrap_or_default(),
                (None, None) => (account.windows.iter())
                    .max_by_key(|window| window.used)
                    .map(quota::window_label)
                    .unwrap_or_default(),
            };
            QuotaRow {
                name: account.name.clone(),
                tool: Tool::of(account.program),
                plan: account.plan.clone(),
                label,
                used,
                high: used >= WARN,
                windows: (account.windows.iter())
                    .map(|window| WindowRow {
                        label: quota::window_label(window),
                        used: window.used,
                        resets: window.resets,
                    })
                    .collect(),
                error: account.error.clone(),
            }
        })
        .collect()
}
