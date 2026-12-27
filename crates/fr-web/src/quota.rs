//! 左栏底部的「额度」：这台主机上登录的各个订阅已用多少。由主机的 kuaid 去问各程序（`quota.get`，见
//! [`fr_core::quota`]），这里说问什么、把问到的排成行。行里的数、条、详情和电脑版
//! （`fr-app/src/term_overview/quota.rs`）同一套。

use fr_core::preset::Preset;
use fr_core::program::Program;
use fr_core::quota::{self, Quota, QuotaAsk};
use serde::Serialize;

use crate::board::Board;
use crate::presets::{IconView, icon_view};

/// 一个订阅。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QuotaRow {
    /// 程序的 id（和名字一起认是哪一行）
    pub program: String,
    pub name: String,
    /// 前面的图标：用它的那个预设的图标和颜色，找不到用程序自己的（同电脑版 `mark`）
    pub icon: IconView,
    /// 订阅（Max、Pro）；没报是空的
    pub plan: String,
    /// 合进来的别的预设的名字（同一个订阅）
    pub also: Vec<String>,
    /// 5 小时、本周两档已用多少（没有这一档是 None）
    pub short: Option<u8>,
    pub long: Option<u8>,
    /// 一行写的数（本周的，没有每周一档时是短的）
    pub week: u8,
    /// 各档：详情里列出
    pub windows: Vec<WindowRow>,
    /// 「额外用量」一行写什么
    pub extra: Option<String>,
    /// 有几张重置卡，最早的那张什么时候到期（1970 年以来的秒数）
    pub resets_left: Option<u32>,
    pub resets_until: Option<u64>,
    /// 重置卡要在会话里用的：怎么用
    pub resets_hint: Option<String>,
    /// 重置卡在这里能用
    pub reset: Option<ResetRow>,
    /// 收到时这些数已经是多少秒以前读的（kuaid 的钟算的，两边的钟对不上也不差）
    pub age: u64,
    /// 最近一次没读到的原因；上面是之前读到的
    pub error: String,
}

/// 「使用」重置卡：确认时写的话、`quota.reset` 的参数。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ResetRow {
    pub ask: String,
    pub source: quota::Source,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WindowRow {
    pub label: String,
    pub used: u8,
    /// 什么时候重置（1970 年以来的秒数）；不知道是 None
    pub resets: Option<u64>,
    /// 一个周期多少分钟（算本周期已过多少）
    pub minutes: u32,
    /// 是双圈里的哪一圈：外圈 `short`（不到一天的），内圈 `long`（每周的），都不是的是空的
    pub ring: &'static str,
}

/// 没有数的一行（名字和图标）：还在读时照预设排的，看着的会话用的、没读到的那个。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QuotaPending {
    pub program: String,
    pub name: String,
    pub icon: IconView,
    /// 没读到的原因；还在读的是空的
    pub error: String,
}

/// 收起时写的那一行。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QuotaLine {
    /// 第几行（问到的，或者还没问到时照预设排的）
    Row(usize),
    Missed(QuotaPending),
}

/// `quota.get` 的参数；这台主机上没有能查额度的预设是 None。
pub fn ask(board: &Board, refresh: bool) -> Option<QuotaAsk> {
    let sources = quota::sources(board.machine(), &board.presets());
    (!sources.is_empty()).then_some(QuotaAsk { sources, refresh })
}

/// 头一次读的时候：照能查额度的预设一个名字一行（同一个名字只一行）。
pub fn pending(board: &Board) -> Vec<QuotaPending> {
    let presets = board.presets();
    let mut rows: Vec<QuotaPending> = Vec::new();
    for source in quota::sources(board.machine(), &presets) {
        if rows.iter().any(|row| row.name == source.name) {
            continue;
        }
        rows.push(QuotaPending {
            program: source.program.id.to_string(),
            icon: mark(&presets, source.program, &source.name),
            name: source.name,
            error: String::new(),
        });
    }
    rows
}

pub fn rows(board: &Board, got: &Quota) -> Vec<QuotaRow> {
    let presets = board.presets();
    let sources = quota::sources(board.machine(), &presets);
    (got.accounts.iter())
        .map(|account| QuotaRow {
            program: account.program.id.to_string(),
            name: account.name.clone(),
            icon: mark(&presets, account.program, &account.name),
            plan: account.plan.clone(),
            also: account.also.clone(),
            short: quota::span_used(account, false),
            long: quota::span_used(account, true),
            week: quota::headline(account),
            windows: (account.windows.iter())
                .map(|window| WindowRow {
                    label: quota::window_label(window),
                    used: window.used,
                    resets: window.resets,
                    minutes: window.minutes,
                    ring: match (window.scope.is_empty(), window.minutes) {
                        (true, ..1440) => "short",
                        (true, 10_080) => "long",
                        _ => "",
                    },
                })
                .collect(),
            extra: account.more.extra(),
            resets_left: account.more.resets_left,
            resets_until: account.more.resets_until,
            resets_hint: account.more.resets_hint(),
            reset: account.reset_ask().and_then(|ask| {
                let source = account.source(&sources)?.clone();
                Some(ResetRow { ask, source })
            }),
            age: got.now.saturating_sub(account.read),
            error: account.error.clone(),
        })
        .collect()
}

/// 会话 `id` 用的哪个登录；不用额度的（shell、别的程序）是 None。
pub fn using(board: &Board, id: &str) -> Option<quota::Using> {
    quota::Using::of_info(board.machine(), board.info(id)?)
}

/// 收起时写哪一行（同电脑版）：`using` 用的那个订阅（[`quota::line`]）。`got` 是问到的（[`rows`] 的）；还没
/// 问到是 None，按 [`pending`] 的算，对不上的是第一行。
pub fn current(board: &Board, got: Option<&Quota>, using: Option<&quota::Using>) -> QuotaLine {
    if let Some(got) = got {
        return match quota::line(&got.accounts, &got.missed, using) {
            quota::Line::Read(at) => QuotaLine::Row(at),
            quota::Line::Missed(one) => QuotaLine::Missed(QuotaPending {
                program: one.program.id.to_string(),
                icon: mark(&board.presets(), one.program, &one.name),
                name: one.name,
                error: one.error,
            }),
        };
    }
    let named = |row: QuotaPending| quota::Account {
        program: Program::by_id(&row.program).unwrap_or_default(),
        name: row.name,
        ..Default::default()
    };
    let accounts: Vec<_> = pending(board).into_iter().map(named).collect();
    QuotaLine::Row(
        using
            .and_then(|using| quota::account_of(&accounts, using))
            .unwrap_or(0),
    )
}

/// 订阅前面的图标：叫这个名字、挑了图标的预设的图标和颜色，没有用程序的标志（同电脑版 `mark`）。
fn mark(presets: &[Preset], program: Program, name: &str) -> IconView {
    match (presets.iter()).find(|preset| preset.name == name && !preset.icon.is_empty()) {
        Some(preset) => icon_view(&preset.icon, preset.hue),
        None => icon_view(program.spec().logo.unwrap_or("bot"), None),
    }
}
