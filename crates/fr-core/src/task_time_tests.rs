use super::*;
use crate::i18n::{Lang, scoped as lang};
use crate::zone::scoped;

/// 主机在 `zone`、现在是 UTC 的 `now`。
fn times(zone: &str, now: Wall) -> Times {
    let (zone, secs) = (Zone::named(zone).unwrap(), now.minutes() * 60);
    Times::new(&Clock {
        now: zone.wall_at(secs),
        offset: zone.offset_at(secs),
        iana: zone.name().into(),
        ..Default::default()
    })
}

/// 上海 2026-12-30 22:34
fn winter() -> Wall {
    Wall::new(2026, 12, 30, 14, 34)
}

fn daily(hour: u32, minute: u32) -> Schedule {
    Schedule::Daily {
        time: Time::new(hour, minute),
    }
}

const CN: &str = "Asia/Shanghai";
const LA: &str = "America/Los_Angeles";

#[test]
fn 按我的时区写_旁边写主机的() {
    let (_zh, _mine) = (lang(Some(Lang::Zh)), scoped(CN));
    let times = times(LA, winter());
    let (own, host) = (times.zone(CN), times.zone(""));
    let said = |schedule: &Schedule, zone: &Zone| {
        let mine = task_text::schedule(&times.moved(schedule, zone, &times.clocks.mine));
        (mine, times.host_runs(schedule, zone).unwrap_or_default())
    };
    let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
    assert_eq!(
        said(&daily(9, 0), &own),
        pair("每天 09:00", "主机 前一天 17:00")
    );
    assert_eq!(said(&daily(2, 0), &host), pair("每天 18:00", "主机 02:00"));
    // 工作日换过来还是同一天的照样写工作日，跨了零点的写星期几
    let work = |hour| Schedule::Weekdays {
        time: Time::new(hour, 0),
    };
    assert_eq!(said(&work(2), &host), pair("工作日 18:00", "主机 02:00"));
    assert_eq!(
        said(&work(17), &host),
        pair("每周二、三、四、五、六 09:00", "主机 前一天 17:00")
    );
    let weekly = Schedule::Weekly {
        days: vec![6, 0],
        time: Time::new(20, 0),
    };
    assert_eq!(
        said(&weekly, &host),
        pair("每周一、日 12:00", "主机 前一天 20:00")
    );
    let once = |hour| Schedule::Once {
        date: Date::new(2026, 12, 31),
        time: Time::new(hour, 0),
    };
    assert_eq!(
        said(&once(18), &host),
        pair("仅一次 2027-01-01 10:00", "主机 12-31 18:00")
    );
    // 换不了的照原样，只标明按谁的
    let cron = Schedule::Cron {
        expr: "0 3,15 * * *".into(),
    };
    assert_eq!(said(&cron, &host), pair("表达式 0 3,15 * * *", ""));
    assert_eq!(times.by(&cron, &host).unwrap(), "按主机时区");
    assert_eq!(
        times.by(&daily(9, 0), &times.zone("Asia/Tokyo")).unwrap(),
        "按东京时区"
    );
    assert_eq!(times.by(&daily(9, 0), &own), None);
    assert_eq!(times.by(&Schedule::Hourly, &host), None);
}

#[test]
fn 时刻先写我的_还有多久按我这边的日子数() {
    let (_zh, _mine) = (lang(Some(Lang::Zh)), scoped(CN));
    let times = times(LA, winter());
    let next = times.zone(CN).next(&daily(9, 0), times.now).unwrap();
    assert_eq!(times.both(next), "明天 09:00 · 主机 12-30 17:00");
    assert_eq!(times.until(next), "10 小时后");
    assert_eq!(times.now_text(), "22:34 · 主机 06:34（UTC-8）");
    // 运行记录里是主机的钟
    let ran = times.secs_of(&Wall::new(2026, 12, 29, 17, 0));
    assert_eq!(times.when(ran), "今天 09:00");
    assert_eq!(times.short(ran), "09:00");
    assert_eq!(times.clocks.host_said(ran).unwrap(), "主机 12-29 17:00");
}

#[test]
fn 编辑时写另一边几点_夏令时哪天起变() {
    let (_zh, _mine) = (lang(Some(Lang::Zh)), scoped(CN));
    let there = times(LA, winter());
    let preview = there.preview(&daily(9, 0), CN, 0);
    assert_eq!(preview.other, "主机 前一天 17:00，03-15 起 前一天 18:00");
    assert_eq!(
        preview.next,
        "下次运行：明天 09:00 · 主机 12-30 17:00（10 小时后）"
    );
    assert_eq!(there.brief(&daily(9, 0), CN), "每天 09:00");
    assert_eq!(there.brief(&daily(9, 0), ""), "每天 09:00 · 主机");
    assert_eq!(there.brief(&daily(9, 0), "Asia/Tokyo"), "每天 09:00 · 东京");
    assert!(preview.rows.is_empty());
    // 按主机的填：写我这边几点
    let preview = there.preview(&daily(17, 0), "", 0);
    assert_eq!(preview.other, "上海 后一天 09:00，03-15 起 后一天 08:00");
    let preview = there.preview(
        &Schedule::Cron {
            expr: "0 9 * * *".into(),
        },
        CN,
        2,
    );
    assert_eq!(preview.other, "");
    let row = |a: &str, b: &str| (a.to_string(), b.to_string());
    assert_eq!(
        preview.rows,
        [
            row("明天 09:00", "12-30 17:00"),
            row("周五 09:00", "12-31 17:00")
        ]
    );
    // 没有夏令时的只写一个；时区一样的不写
    let tokyo = times("Asia/Tokyo", winter());
    assert_eq!(tokyo.preview(&daily(9, 0), CN, 0).other, "主机 10:00");
    let same = times("Asia/Hong_Kong", winter());
    let preview = same.preview(&daily(9, 0), "", 0);
    assert_eq!(
        (preview.other.as_str(), preview.next.as_str()),
        ("", "下次运行：明天 09:00（10 小时后）")
    );
    // 仅一次的过了：没有下一次
    let past = Schedule::Once {
        date: Date::new(2026, 12, 1),
        time: Time::new(9, 0),
    };
    assert_eq!(there.preview(&past, CN, 0).next, "计划时间已过，不再运行。");
    assert_eq!(there.preview(&Schedule::Manual, CN, 3), Preview::default());
}

#[test]
fn 现在一样以后会变的_也写明() {
    let (_zh, _mine) = (lang(Some(Lang::Zh)), scoped("Europe/London"));
    let times = times(crate::zone::UTC, winter());
    // 冬天伦敦和 UTC 一样
    assert_eq!(
        times.host_runs(&daily(9, 0), &times.zone("Europe/London")),
        None
    );
    assert!(!times.one_zone());
    let preview = times.preview(&daily(9, 0), "Europe/London", 0);
    assert_eq!(preview.other, "主机 09:00，03-28 起 08:00");
}

#[test]
fn 能选的时区_新任务默认我的() {
    let (_zh, _mine) = (lang(Some(Lang::Zh)), scoped(CN));
    let names = |times: &Times, now: &str| -> Vec<String> {
        let list = times.picks(now).into_iter();
        list.map(|(name, label, offset)| format!("{name}|{label}|{offset}"))
            .collect()
    };
    let there = times(LA, winter());
    assert_eq!(there.fresh(), CN);
    let two = [
        "Asia/Shanghai|上海（我的时区）|UTC+8",
        "|洛杉矶（主机）|UTC-8",
    ];
    assert_eq!(names(&there, ""), two);
    assert_eq!(names(&there, CN), two);
    assert_eq!(names(&there, "Asia/Tokyo")[2], "Asia/Tokyo|东京|UTC+9");
    // 时区一样：只有主机的，不用选
    let same = times(CN, winter());
    assert_eq!((same.fresh().as_str(), names(&same, "").len()), ("", 1));
}
