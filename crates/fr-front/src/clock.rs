//! 界面上的钟：标题栏上我的时间，各台主机的时间。

use fr_core::i18n::tr;
use fr_core::task_text::weekday;
use fr_core::zone::{self, Zone};

/// 一只钟。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ClockRow {
    /// 「22:34」
    pub time: String,
    /// 「12-30 周三」
    pub day: String,
    /// 「上海 UTC+8」
    pub zone: String,
}

fn row(zone: &Zone, now: i64) -> ClockRow {
    let wall = zone.wall_at(now);
    ClockRow {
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

/// 我的钟。
pub fn mine(now: i64) -> ClockRow {
    row(&zone::mine(), now)
}

/// 各台主机的列表里一台的时间。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct HostTime {
    /// 「06:34」
    pub time: String,
    /// 和我这边不是同一天的写「昨天」「明天」；同一天的空着
    pub off: String,
    /// 「洛杉矶 UTC-8」
    pub place: String,
    /// 和我的一样：画淡的
    pub same: bool,
}

pub fn host(zone: &Zone, now: i64) -> HostTime {
    let mine = zone::mine();
    let (here, there) = (mine.wall_at(now), zone.wall_at(now));
    let day = |wall: &fr_core::schedule::Wall| (wall.year, wall.month, wall.day);
    let off = match day(&there).cmp(&day(&here)) {
        std::cmp::Ordering::Less => tr("昨天"),
        std::cmp::Ordering::Equal => "",
        std::cmp::Ordering::Greater => tr("明天"),
    };
    HostTime {
        time: format!("{:02}:{:02}", there.hour, there.minute),
        off: off.to_string(),
        place: zone.label(now),
        same: zone.offset_at(now) == mine.offset_at(now),
    }
}

#[cfg(test)]
mod tests {
    use fr_core::i18n::{Lang, scoped as lang};

    use super::*;

    #[test]
    fn 列表里的时间_差一天的写昨天明天() {
        let (_zh, _mine) = (lang(Some(Lang::Zh)), zone::scoped("Asia/Shanghai"));
        // 2026-12-31 18:10 UTC：上海已经是 1 月 1 日
        let now = 1_798_740_600;
        let said = |name: &str| {
            let one = host(&Zone::named(name).unwrap(), now);
            (format!("{} {} {}", one.off, one.time, one.place), one.same)
        };
        let here = mine(now);
        assert_eq!(
            (&*here.time, &*here.day, &*here.zone),
            ("02:10", "01-01 周五", "上海 UTC+8")
        );
        assert_eq!(
            said("America/Los_Angeles"),
            ("昨天 10:10 洛杉矶 UTC-8".into(), false)
        );
        assert_eq!(said("Asia/Hong_Kong"), (" 02:10 香港 UTC+8".into(), true));
        // 上海还是前一天的时候，奥克兰已经过了零点
        let eve = host(&Zone::named("Pacific/Auckland").unwrap(), now - 5 * 3600);
        assert_eq!(eve.off, "明天");
    }
}
