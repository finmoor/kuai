//! 界面上的钟：标题栏（手机是主机面板）里我的时间、主机的时间。

use fr_core::task_text::weekday;
use fr_core::zone::{self, Clocks, Zone};

/// 一只钟。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ClockRow {
    /// 「我的」「主机」
    pub who: String,
    /// 「22:34」
    pub time: String,
    /// 「12-30 周三」
    pub day: String,
    /// 「上海 UTC+8」
    pub zone: String,
}

/// 我的钟一直有；主机的时区和我的不一样时还有主机的。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ClockView {
    pub mine: ClockRow,
    pub host: Option<ClockRow>,
    /// 主机的写在标题栏上：和我这边是同一天只写时分，不然带日期（「12-30 06:34」）；没有的空着
    pub host_time: String,
}

fn row(zone: &Zone, host: bool, now: i64) -> ClockRow {
    let wall = zone.wall_at(now);
    ClockRow {
        who: zone::whose(host).to_string(),
        time: format!("{:02}:{:02}", wall.hour, wall.minute),
        day: format!(
            "{:02}-{:02} {}",
            wall.month,
            wall.day,
            weekday(wall.weekday())
        ),
        zone: zone.label(now),
    }
}

/// `now`：现在（1970 年以来的秒数）。
pub fn view(host: Option<Zone>, now: i64) -> ClockView {
    let clocks = Clocks::new(host);
    let host = clocks.host.as_ref().filter(|_| clocks.differs(now));
    ClockView {
        mine: row(&clocks.mine, false, now),
        host: host.map(|zone| row(zone, true, now)),
        host_time: clocks.host_time(now).unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use fr_core::i18n::{Lang, scoped as lang};

    use super::*;

    #[test]
    fn 我的钟一直有_时区不一样才有主机的() {
        let (_zh, _mine) = (lang(Some(Lang::Zh)), zone::scoped("Asia/Shanghai"));
        // 2026-12-30 14:34 UTC
        let now = 1_798_641_240;
        let view = |name: &str, now: i64| view(Zone::named(name), now);
        let one = view("America/Los_Angeles", now);
        let said = |row: &ClockRow| format!("{} {} {} {}", row.who, row.time, row.day, row.zone);
        assert_eq!(said(&one.mine), "我的 22:34 12-30 周三 上海 UTC+8");
        assert_eq!(
            one.host.as_ref().map(said).as_deref(),
            Some("主机 06:34 12-30 周三 洛杉矶 UTC-8")
        );
        assert_eq!(one.host_time, "06:34");
        let later = view("America/Los_Angeles", now + 7200);
        assert_eq!(
            (later.mine.time.as_str(), later.host_time.as_str()),
            ("00:34", "12-30 08:34")
        );
        // 一样的、不知道的只有我的
        for alone in [view("Asia/Hong_Kong", now), super::view(None, now)] {
            assert_eq!(said(&alone.mine), "我的 22:34 12-30 周三 上海 UTC+8");
            assert_eq!((alone.host, alone.host_time.as_str()), (None, ""));
        }
    }
}
