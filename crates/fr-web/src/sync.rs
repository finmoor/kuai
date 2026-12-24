//! 各页右上角的「已同步」和弹层（同电脑版 fr-ssh/src/ssh/sync.rs；各台、数量、更改的算法在
//! [`fr_core::sync_view`]）。

use fr_core::i18n::tr;
use fr_core::ledger::Class;
use fr_core::store::Store;
use fr_core::sync::Status;
use fr_core::sync_view;
use fr_core::tf;
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Row {
    pub machine: String,
    pub name: String,
    /// 点是实心的（这台、和这台一样的）
    pub full: bool,
    pub off: bool,
    pub sub: String,
}

#[derive(Debug, Serialize)]
pub struct Change {
    pub when: String,
    pub text: String,
    /// 在哪台改的（名称）
    pub by: String,
}

#[derive(Debug, Serialize)]
pub struct SyncView {
    /// 「已同步」「未同步」
    pub label: String,
    pub counts: String,
    pub rows: Vec<Row>,
    pub changes: Vec<Change>,
}

/// `class` 这一类的。没有别的主机参与时是 None（不显示）。`now` 是现在（Unix 毫秒），`offset` 是浏览器所在时区
/// 比 UTC 快几分钟。
pub fn view(
    store: &Store,
    status: &Status,
    class: Class,
    now: u64,
    offset: i32,
) -> Option<SyncView> {
    let rows = sync_view::rows(store, status, class);
    let label = sync_view::label(&rows)?.to_string();
    let when = |at: u64| when(at, now, offset);
    let name_of = |machine: &str| {
        (rows.iter().find(|row| row.machine == machine))
            .map_or(String::new(), |row| row.name.clone())
    };
    let changes = (sync_view::changes(store, status, class, 4).into_iter())
        .map(|change| Change {
            when: when(change.at),
            text: change.text,
            by: name_of(&change.by),
        })
        .collect();
    Some(SyncView {
        label,
        counts: sync_view::counts(store, status, class).join(" · "),
        changes,
        rows: (rows.iter())
            .map(|row| Row {
                machine: row.machine.clone(),
                name: row.name.clone(),
                full: row.me || row.synced,
                off: row.off,
                sub: sync_view::sub(row, when),
            })
            .collect(),
    })
}

/// 毫秒时刻写成「刚刚」「14:05」「昨天 21:10」「12-13 09:00」（同电脑版）。
fn when(at: u64, now: u64, offset: i32) -> String {
    if at.abs_diff(now) < 60_000 {
        return tr("刚刚").to_string();
    }
    let local = |ms: u64| ms as i64 / 1000 + i64::from(offset) * 60;
    let (secs, today) = (local(at), local(now).div_euclid(86_400));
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

/// 1970-01-01 以来第 `days` 天的年、月、日（Howard Hinnant 的 civil_from_days）。
pub(crate) fn civil(days: i64) -> (i64, i64, i64) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_like_the_desktop() {
        // 2026-12-17 10:00 UTC，东八区是 18:00
        let now = 1_797_501_600_000;
        assert_eq!(when(now - 30_000, now, 480), tr("刚刚"));
        assert_eq!(when(now - 3_600_000, now, 480), "17:00");
        // 前一天 21:10（东八区）
        let yesterday = now - (20 * 60 + 50) * 60_000;
        assert_eq!(
            when(yesterday, now, 480),
            tf!("昨天 {time}", time = "21:10")
        );
        assert_eq!(when(now - 3 * 86_400_000, now, 480), "12-14 18:00");
        // 同一刻在 UTC 还是今天
        assert_eq!(when(now - 9 * 3_600_000, now, 0), "01:00");
    }
}
