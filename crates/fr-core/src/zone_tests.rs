use super::*;
use crate::schedule::{Date, Time};

fn zone(name: &str) -> Zone {
    Zone::named(name).unwrap()
}

/// UTC 的这一刻是 1970 年以来的第几秒。
fn utc(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> i64 {
    Wall::new(year, month, day, hour, minute).minutes() * 60
}

#[test]
fn 自带的时区都读得出来() {
    let mut count = 0;
    for name in jiff_tzdb::available() {
        let zone = Zone::named(name).unwrap_or_else(|| panic!("{name}"));
        for year in [1975, 2026, 2060] {
            let offset = zone.offset_at(utc(year, 6, 1, 0, 0));
            assert!((-14 * 60..=14 * 60).contains(&offset), "{name} {offset}");
        }
        let shifts = &zone.0.shifts;
        assert!(shifts.is_sorted_by(|a, b| a.0 < b.0), "{name}");
        count += 1;
    }
    assert!(count > 500, "{count}");
}

#[test]
fn 夏令时前后的时差() {
    let west = zone("America/Los_Angeles");
    assert_eq!(west.offset_at(utc(2026, 12, 30, 12, 0)), -480);
    // 2027 年 3 月 14 日、11 月 7 日的凌晨两点
    assert_eq!(west.offset_at(utc(2027, 3, 14, 10, 0) - 1), -480);
    assert_eq!(west.offset_at(utc(2027, 3, 14, 10, 0)), -420);
    assert_eq!(west.offset_at(utc(2027, 11, 7, 9, 0) - 1), -420);
    assert_eq!(west.offset_at(utc(2027, 11, 7, 9, 0)), -480);
    // 南半球反过来；半小时的夏令时；时差是负的写法
    let sydney = zone("Australia/Sydney");
    assert_eq!(sydney.offset_at(utc(2027, 1, 1, 0, 0)), 660);
    assert_eq!(sydney.offset_at(utc(2027, 7, 1, 0, 0)), 600);
    let howe = zone("Australia/Lord_Howe");
    assert_eq!(howe.offset_at(utc(2027, 1, 1, 0, 0)), 660);
    assert_eq!(howe.offset_at(utc(2027, 7, 1, 0, 0)), 630);
    assert_eq!(zone("Asia/Kolkata").offset_at(utc(2027, 7, 1, 0, 0)), 330);
    assert_eq!(
        zone("America/Sao_Paulo").offset_at(utc(2027, 1, 1, 0, 0)),
        -180
    );
    // 以前的
    let shanghai = zone("Asia/Shanghai");
    assert_eq!(shanghai.offset_at(utc(1988, 7, 1, 0, 0)), 540);
    assert_eq!(shanghai.offset_at(utc(2026, 7, 1, 0, 0)), 480);
    assert_eq!(Zone::named("asia/shanghai"), Some(shanghai));
    assert_eq!(Zone::named("Asia/Nowhere"), None);
    assert_eq!(Zone::named(""), None);
}

#[test]
fn 墙上的钟换成时刻_跳过的和重复的() {
    let west = zone("America/Los_Angeles");
    let at = |month, day, hour, minute| west.secs_of(&Wall::new(2027, month, day, hour, minute));
    assert_eq!(at(1, 5, 9, 0), utc(2027, 1, 5, 17, 0));
    assert_eq!(at(7, 5, 9, 0), utc(2027, 7, 5, 16, 0));
    // 2:30 没有：照拨快以前的算，是 3:30
    assert_eq!(at(3, 14, 2, 30), utc(2027, 3, 14, 10, 30));
    assert_eq!(
        west.wall_at(at(3, 14, 2, 30)),
        Wall::new(2027, 3, 14, 3, 30)
    );
    // 1:30 有两个：算头一个
    assert_eq!(at(11, 7, 1, 30), utc(2027, 11, 7, 8, 30));
    for name in ["Asia/Shanghai", "Asia/Kolkata", "Pacific/Auckland"] {
        let zone = zone(name);
        for day in 0..400 {
            let secs = utc(2026, 12, 1, 15, 7) + day * 86_400;
            assert_eq!(zone.secs_of(&zone.wall_at(secs)), secs, "{name} {day}");
        }
    }
}

#[test]
fn 下一次和上一次_跨夏令时() {
    let west = zone("America/Los_Angeles");
    let daily = |hour, minute| Schedule::Daily {
        time: Time::new(hour, minute),
    };
    // 前一天 9:00 到第二天 9:00 隔 23 小时
    let before = utc(2027, 3, 13, 17, 0);
    assert_eq!(
        west.next(&daily(9, 0), before),
        Some(utc(2027, 3, 14, 16, 0))
    );
    assert_eq!(west.next(&daily(9, 0), before - 60), Some(before));
    // 2:30 那天没有：跳过，第二天才有
    assert_eq!(
        west.next(&daily(2, 30), utc(2027, 3, 13, 12, 0)),
        Some(utc(2027, 3, 15, 9, 30))
    );
    // 3:00 是拨快以后的头一分钟
    assert_eq!(
        west.next(&daily(3, 0), utc(2027, 3, 14, 9, 0)),
        Some(utc(2027, 3, 14, 10, 0))
    );
    // 1:30 那天有两次
    let first = utc(2027, 11, 7, 8, 30);
    assert_eq!(west.next(&daily(1, 30), first - 60), Some(first));
    assert_eq!(west.next(&daily(1, 30), first), Some(first + 3600));
    assert_eq!(west.next(&daily(1, 30), first + 3600), Some(first + 90_000));
    // 往前找也一样
    let all = |after, upto| west.latest(&daily(1, 30), after, upto);
    assert_eq!(all(first - 3600, first + 1800), Some(first));
    assert_eq!(all(first - 3600, first + 7200), Some(first + 3600));
    assert_eq!(all(first, first + 1800), None);
    let gap = utc(2027, 3, 14, 10, 0);
    assert_eq!(west.latest(&daily(2, 30), gap - 7200, gap + 7200), None);
    assert_eq!(west.latest(&daily(3, 0), gap - 7200, gap + 7200), Some(gap));
    // 仅一次的过了就没有了；一次都没有的停得下来
    let once = Schedule::Once {
        date: Date::new(2027, 3, 14),
        time: Time::new(9, 0),
    };
    assert_eq!(west.next(&once, before), Some(utc(2027, 3, 14, 16, 0)));
    assert_eq!(west.next(&once, utc(2027, 3, 14, 16, 0)), None);
    let never = Schedule::Cron {
        expr: "0 0 30 2 *".into(),
    };
    assert_eq!(west.next(&never, before), None);
    assert_eq!(west.latest(&never, 0, before), None);
}

/// 往后一次次找到的，和一分钟一分钟对的一样；往前找的也对得上。
#[test]
fn 一次次找的和一分钟一分钟对的一样() {
    for (name, start) in [
        ("America/Los_Angeles", utc(2027, 3, 13, 0, 0)),
        ("America/Los_Angeles", utc(2027, 11, 6, 0, 0)),
        ("Australia/Lord_Howe", utc(2027, 4, 2, 0, 0)),
        ("Asia/Shanghai", utc(2027, 4, 2, 0, 0)),
    ] {
        let zone = zone(name);
        for expr in [
            "*/20 * * * *",
            "30 1,2,3 * * *",
            "0 0 * * 0",
            "15 2 * * 1-5",
        ] {
            let schedule = Schedule::Cron { expr: expr.into() };
            let end = start + 3 * 86_400;
            let slow: Vec<i64> = (start / 60 + 1..=end / 60)
                .map(|minute| minute * 60)
                .filter(|secs| schedule.matches(&zone.wall_at(*secs)))
                .collect();
            let mut quick = Vec::new();
            let mut at = start;
            while let Some(next) = zone.next(&schedule, at).filter(|next| *next <= end) {
                quick.push(next);
                at = next;
            }
            assert_eq!(quick, slow, "{name} {expr}");
            for minute in (start / 60 + 1..=end / 60).step_by(7) {
                let upto = minute * 60;
                let last = slow.iter().rfind(|secs| **secs <= upto).copied();
                assert_eq!(zone.latest(&schedule, start, upto), last, "{name} {expr}");
            }
        }
    }
}

#[test]
fn 主机的时区_认得名字用自带的_认不得照它报的() {
    let now = utc(2026, 12, 30, 14, 34);
    let west = zone("America/Los_Angeles");
    let mut clock = Clock {
        now: west.wall_at(now),
        offset: -480,
        zone: "太平洋标准时间".into(),
        iana: "America/Los_Angeles".into(),
        ..Default::default()
    };
    assert_eq!(clock.reported(), now);
    assert_eq!(Zone::of_clock(&clock), west);
    // 名字和时差对不上：信时差
    clock.offset = -420;
    clock.shifts = vec![
        (now - 86_400, -480),
        (now - 3600, -420),
        (now + 86_400, -480),
    ];
    let odd = Zone::of_clock(&clock);
    assert_eq!(odd.name(), "");
    let offsets = [-7200, 0, 86_400].map(|more| odd.offset_at(now + more));
    assert_eq!(offsets, [-480, -420, -480]);
    assert_eq!(odd.label(now), "UTC-7");
    // 旧版只有 zone，Linux 上就是名字
    clock.offset = -480;
    (clock.iana, clock.zone) = (String::new(), "America/Los_Angeles".into());
    assert_eq!(Zone::of_clock(&clock), west);
}

#[test]
fn 两只钟_同一天只写时分_一样的不写() {
    let _zh = crate::i18n::scoped(Some(crate::i18n::Lang::Zh));
    let _mine = scoped("Asia/Shanghai");
    let now = utc(2026, 12, 30, 14, 34);
    let clocks = Clocks::new(Some(zone("America/Los_Angeles")));
    assert_eq!(clocks.host_said(now).unwrap(), "主机 06:34");
    let next = utc(2026, 12, 31, 1, 0);
    assert_eq!(
        clocks.beside("明天 09:00".into(), next),
        "明天 09:00 · 主机 12-30 17:00"
    );
    // 跨年的也不写年份
    assert_eq!(
        clocks.host_time(utc(2027, 1, 1, 1, 0)).unwrap(),
        "12-31 17:00"
    );
    let same = Clocks::new(Some(zone("Asia/Hong_Kong")));
    assert_eq!(same.beside("明天 09:00".into(), next), "明天 09:00");
    assert_eq!(Clocks::new(None).host_said(now), None);
    // 只有半年一样的：看那一刻
    let _mine = scoped("Europe/London");
    let clocks = Clocks::new(Some(Zone::utc()));
    assert!(!clocks.differs(now));
    assert!(clocks.differs(utc(2027, 7, 1, 0, 0)));
}

#[test]
fn 选时区_城市名时区名时差都能搜() {
    let _zh = crate::i18n::scoped(Some(crate::i18n::Lang::Zh));
    let now = utc(2026, 12, 30, 14, 34);
    let names = |query: &str| -> Vec<String> {
        (choices(query, now).into_iter())
            .map(|one| one.name)
            .collect()
    };
    let all = choices("", now);
    assert_eq!(all.len(), common().len());
    assert_eq!(all[0].name, "Pacific/Honolulu");
    assert_eq!(all.last().unwrap().name, "Pacific/Auckland");
    let one = &choices("上海", now)[0];
    assert_eq!(
        (
            one.city.as_str(),
            one.note.as_str(),
            one.offset.as_str(),
            one.time.as_str()
        ),
        ("上海", "Asia/Shanghai", "UTC+8", "22:34")
    );
    assert_eq!(names("北京"), ["Asia/Shanghai"]);
    assert_eq!(names("beijing"), ["Asia/Shanghai"]);
    assert_eq!(names("new york")[0], "America/New_York");
    assert_eq!(names("urum"), ["Asia/Urumqi"]);
    let east = names("+8");
    assert_eq!(east[0], "Asia/Singapore");
    assert!(
        east.contains(&"Asia/Shanghai".to_string()) && east.contains(&"Australia/Perth".into())
    );
    assert!(names("UTC+5:30").contains(&"Asia/Kolkata".to_string()));
    assert_eq!(names("utc +0530"), names("+5:30"));
    assert!(names("−3").contains(&"America/Sao_Paulo".to_string()));
    assert_eq!(names("utc"), [UTC]);
    assert!(names("zzz").is_empty() && names("+99").is_empty() && names("+").is_empty());
    // 旧的叫法不列
    assert!(!names("pacific").iter().any(|name| name.starts_with("US/")));
    assert_eq!(
        zone("America/Argentina/Ushuaia").label(now),
        "Ushuaia UTC-3"
    );
    assert_eq!(Zone::utc().label(now), "UTC");
}

#[test]
fn 我的时区_没选的跟随系统() {
    assert!(set_mine(SYSTEM, "Asia/Tokyo", 540));
    assert!(!set_mine(SYSTEM, "Asia/Tokyo", 540));
    assert_eq!(mine().name(), "Asia/Tokyo");
    assert!(set_mine("Europe/Paris", "Asia/Tokyo", 540));
    assert_eq!(
        (mine().name(), system().name()),
        ("Europe/Paris", "Asia/Tokyo")
    );
    // 选的认不出、系统的认不出名字
    set_mine("Mars/Base", "Local", 330);
    assert_eq!(mine().offset_at(0), 330);
    set_mine(SYSTEM, UTC, 0);
}
