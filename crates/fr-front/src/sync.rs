//! 几台主机之间的同步写给人看：各页右上角的「已同步」和弹层、「同步」页。算法在 [`fr_core::sync_view`]，
//! 电脑版的同样几样在 `fr-ui/src/sync.rs` 和 `fr-app/src/sync_page.rs`。

use fr_core::i18n::tr;
use fr_core::ledger::Class;
use fr_core::store::Store;
use fr_core::sync::{Status, code};
use fr_core::sync_view::{self, Act, SyncRow};
use fr_core::tf;
use serde::Serialize;

/// 一台主机上的一类。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SyncLine {
    /// 机器标识；空着的还没连上过，开关不能拨
    pub machine: String,
    pub name: String,
    pub sub: String,
    /// 上次没同步成的原因，悬停、点开看
    pub why: String,
    /// 点是实心的（这台、和这台一样的）
    pub full: bool,
    pub off: bool,
    /// 它改的要先核对设备码：给「核对…」，框里写 [`Self::code`]（空的是还没收到）
    pub check: bool,
    pub code: String,
    /// 不用了的，能从同步里移除（`sync.forget`）
    pub gone: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SyncChange {
    pub when: String,
    pub text: String,
    /// 在哪台改的（名称）
    pub by: String,
}

/// 和各台不一样的一条。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SyncOdd {
    /// 交给 `sync.retry`、`sync.join`；`plg:名字` 是插件
    pub key: String,
    /// 交给 `sync.retry`、`sync.join` 的 `seen`（JSON）
    pub seen: String,
    pub name: String,
    pub text: String,
    /// `wait` 正在做；`retry` 没换上，「重试」；`join` 用着自己的，「使用其他主机的」「应用到其他主机」
    pub act: String,
}

/// 一类内容。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SyncClass {
    /// `ssh`、`plugins`、`presets`、`notify`、`forges`、`look`
    pub id: String,
    pub title: String,
    /// 右上角按钮上的字；没有别的主机参与时是空的，不显示
    pub label: String,
    pub counts: String,
    /// 整类开着
    pub on: bool,
    /// 这台和别的主机同步着：不用再一台台复制，各台分别填写的格子写「仅此主机」
    pub shared: bool,
    pub lines: Vec<SyncLine>,
    /// 新的在前，最多 4 条
    pub changes: Vec<SyncChange>,
    pub odds: Vec<SyncOdd>,
}

/// 「同步」页。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SyncBoard {
    /// 只有这台：写「暂无其他主机…」，按钮是「添加主机…」
    pub alone: bool,
    /// 页头的一句：几台主机
    pub note: String,
    pub classes: Vec<SyncClass>,
    /// 各类最近的更改，前面写着是哪一类
    pub recent: Vec<SyncChange>,
    /// 这台的设备码；老的 kuaid 没有
    pub code: String,
    /// 有主机和另一台的标识相同（[`crate::roll::RollView::twin`]）；没有是空的
    pub twin: String,
    /// 最底下一行：哪些不同步
    pub apart: String,
}

/// 现在的时刻（Unix 毫秒）、所在时区比 UTC 快几分钟。
#[derive(Debug, Clone, Copy)]
pub struct Clock {
    pub now: u64,
    pub offset: i32,
}

impl Clock {
    /// 毫秒时刻写成「刚刚」「14:05」「昨天 21:10」「12-13 09:00」（同电脑版）。
    pub fn when(self, at: u64) -> String {
        if at.abs_diff(self.now) < 60_000 {
            return tr("刚刚").to_string();
        }
        let local = |ms: u64| ms as i64 / 1000 + i64::from(self.offset) * 60;
        let (secs, today) = (local(at), local(self.now).div_euclid(86_400));
        let day = secs.div_euclid(86_400);
        let minutes = secs.rem_euclid(86_400) / 60;
        let time = format!("{:02}:{:02}", minutes / 60, minutes % 60);
        match today - day {
            0 => time,
            1 => tf!("昨天 {time}", time),
            _ => {
                let (_, month, date) = civil(day);
                format!("{month:02}-{date:02} {time}")
            }
        }
    }
}

/// 1970-01-01 以来第 `days` 天的年、月、日（Howard Hinnant 的 civil_from_days）。
pub fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

fn line(store: &Store, status: &Status, row: SyncRow, clock: Clock) -> SyncLine {
    let member = store.replica.members.get(&row.machine);
    let known = sync_view::forgettable(store, status, &row.machine);
    SyncLine {
        sub: sync_view::sub(&row, |at| clock.when(at)),
        full: row.me || row.synced,
        off: row.off,
        check: row.check > 0 && !row.off,
        code: member.map_or(String::new(), |member| code(&member.key)),
        gone: known && !row.synced,
        why: if row.off { String::new() } else { row.why },
        machine: row.machine,
        name: row.name,
    }
}

/// `class` 这一类。`status` 是 `sync.status` 的结果。
pub fn class(store: &Store, status: &Status, class: Class, clock: Clock) -> SyncClass {
    let rows = sync_view::rows(store, status, class);
    let on = store.replica.class_on(class);
    let when = |at: u64| clock.when(at);
    let changes = match on {
        true => sync_view::changes(store, status, class, 4),
        false => Vec::new(),
    };
    let odds = match on {
        true => sync_view::odds(store, status, class, when),
        false => Vec::new(),
    };
    SyncClass {
        id: class.id().to_string(),
        title: sync_view::title(class).to_string(),
        label: sync_view::label(&rows).unwrap_or_default().to_string(),
        counts: sync_view::counts(store, status, class).join(" · "),
        on,
        shared: !sync_view::partners(store, status, class).is_empty(),
        changes: (changes.into_iter())
            .map(|change| shown(store, status, change, clock))
            .collect(),
        odds: (odds.into_iter())
            .map(|odd| SyncOdd {
                seen: (status.items.iter().find(|item| item.key == odd.key))
                    .and_then(|item| serde_json::to_string(&item.at).ok())
                    .unwrap_or_default(),
                act: match odd.act {
                    Act::Wait => "wait",
                    Act::Retry => "retry",
                    Act::Join => "join",
                }
                .to_string(),
                key: odd.key,
                name: odd.name,
                text: odd.text,
            })
            .collect(),
        lines: (rows.into_iter())
            .map(|row| line(store, status, row, clock))
            .collect(),
    }
}

fn shown(store: &Store, status: &Status, change: sync_view::Change, clock: Clock) -> SyncChange {
    SyncChange {
        when: clock.when(change.at),
        by: sync_view::host_name(store, status, &change.by),
        text: change.text,
    }
}

/// 「同步」页的全部。
pub fn board(store: &Store, status: &Status, clock: Clock) -> SyncBoard {
    let hosts = sync_view::rows(store, status, Class::Plugins).len();
    let alone = hosts < 2;
    let recent = sync_view::recent(store, status, 8).into_iter();
    SyncBoard {
        alone,
        note: match alone {
            true => String::new(),
            false => tf!("{n} 台主机", n = hosts),
        },
        classes: (Class::ALL.into_iter())
            .map(|one| class(store, status, one, clock))
            .collect(),
        recent: (recent)
            .map(|(class, change)| {
                let mut change = shown(store, status, change, clock);
                change.text = format!("{} · {}", sync_view::title(class), change.text);
                change
            })
            .collect(),
        code: status.code.clone(),
        twin: crate::roll::twin(store, status),
        apart: sync_view::apart().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_like_the_desktop() {
        // 2026-12-17 10:00 UTC，东八区是 18:00
        let now = 1_797_501_600_000;
        let when = |at: u64, offset: i32| Clock { now, offset }.when(at);
        assert_eq!(when(now - 30_000, 480), tr("刚刚"));
        assert_eq!(when(now - 3_600_000, 480), "17:00");
        // 前一天 21:10（东八区）
        let yesterday = now - (20 * 60 + 50) * 60_000;
        assert_eq!(when(yesterday, 480), tf!("昨天 {time}", time = "21:10"));
        assert_eq!(when(now - 3 * 86_400_000, 480), "12-14 18:00");
        // 同一刻在 UTC 还是今天
        assert_eq!(when(now - 9 * 3_600_000, 0), "01:00");
    }

    #[test]
    fn 只有这台的不显示按钮_关着的类不列更改() {
        let clock = Clock { now: 0, offset: 0 };
        let (mut store, mut status) = (Store::default(), Status::default());
        status.me = "a".into();
        let one = board(&store, &status, clock);
        assert!(one.alone && one.note.is_empty());
        assert_eq!(one.classes.len(), Class::ALL.len());
        assert!((one.classes.iter()).all(|class| class.label.is_empty() && class.on));
        let peer = fr_core::sync::Peer {
            machine: "b".into(),
            ..Default::default()
        };
        status.peers.push(peer);
        let op = fr_core::store::Op::SetSync {
            class: Class::Plugins,
            machine: String::new(),
            on: false,
        };
        store.apply(&[op], false).unwrap();
        let two = board(&store, &status, clock);
        assert!(!two.alone);
        let class = |class: Class| {
            (two.classes.iter())
                .find(|one| one.id == class.id())
                .unwrap()
        };
        let (plugins, presets) = (class(Class::Plugins), class(Class::Presets));
        assert!(!plugins.on && !plugins.shared, "{plugins:?}");
        assert!(presets.shared && !presets.label.is_empty());
    }
}
