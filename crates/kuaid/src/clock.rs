//! 这台主机的本地时间和时区：定时任务按它运行（[`fr_core::schedule`]）。
//!
//! 标准库没有本地时间。Linux 上用 C 库的 `localtime_r`（静态编译的 musl 也读 `TZ` 和
//! `/etc/localtime`），Windows 上用 `GetLocalTime` 和 `GetTimeZoneInformation`。
//!
//! 测试时设 `FR_KUAID_CLOCK=2026-11-27 08:59:50`：钟从这一刻开始走（UTC+0），不用真的等到点；
//! `FR_KUAID_ZONE=America/Los_Angeles`：当成在那个时区。

use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use fr_core::schedule::Wall;
use fr_core::tasks::Clock;
use fr_core::zone::Zone;

use crate::sync::LockExt as _;

/// 现在：哪一分钟，和时区。
pub struct Now {
    pub wall: Wall,
    pub clock: Clock,
}

/// 现在的本地时间。
pub fn now() -> Now {
    if let Some(now) = fake() {
        return now;
    }
    let (wall, second, offset) = local();
    let (shifts, iana) = around(offset);
    Now {
        wall,
        clock: Clock {
            now: wall,
            second,
            offset,
            shifts,
            zone: zone(),
            iana,
            ..Default::default()
        },
    }
}

/// 前后一年里各段比 UTC 快几分钟（[`Clock::shifts`]，一直不变的是空的），和时区的 IANA 名字。一小时算
/// 一次，时差变了马上重算。
fn around(offset: i32) -> (Vec<(i64, i32)>, String) {
    type Around = (Vec<(i64, i32)>, String);
    static KEPT: Mutex<Option<((i64, i32), Around)>> = Mutex::new(None);
    let now = (fr_core::store::now_ms() / 1000) as i64;
    let key = (now / 3600, offset);
    let mut kept = KEPT.locked();
    match &*kept {
        Some((old, found)) if *old == key => found.clone(),
        _ => {
            let name = fr_core::zone::system_name();
            let known = fr_core::zone::Zone::named(&name).map(|zone| zone.name().to_string());
            let found = (shifts_around(now, offset_at), known.unwrap_or_default());
            *kept = Some((key, found.clone()));
            found
        }
    }
}

/// 隔一周看一次（最短的夏令时也有几周），变了的两次之间折半找到是哪一分钟。
fn shifts_around(now: i64, offset_at: impl Fn(i64) -> i32) -> Vec<(i64, i32)> {
    const WEEK: i64 = 7 * 86_400;
    let first = (now - 53 * WEEK).div_euclid(60) * 60;
    let mut shifts = vec![(first, offset_at(first))];
    for (mut low, mut high) in (0..106).map(|n| (first + n * WEEK, first + (n + 1) * WEEK)) {
        let (before, after) = (offset_at(low), offset_at(high));
        if before == after {
            continue;
        }
        while high - low > 60 {
            let middle = (low + high) / 120 * 60;
            match offset_at(middle) == before {
                true => low = middle,
                false => high = middle,
            }
        }
        shifts.push((high, after));
    }
    match shifts.len() {
        1 => Vec::new(),
        _ => shifts,
    }
}

/// 1970 年以来第 `secs` 秒那一刻，本地时间比 UTC 快几分钟。
#[cfg(unix)]
fn offset_at(secs: i64) -> i32 {
    // SAFETY：`localtime_r` 只写传进去的结构
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&(secs as libc::time_t), &mut tm);
        tm
    };
    (tm.tm_gmtoff / 60) as i32
}

#[cfg(windows)]
fn offset_at(secs: i64) -> i32 {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::Time::{
        GetTimeZoneInformationForYear, SystemTimeToTzSpecificLocalTime, TIME_ZONE_INFORMATION,
    };
    let utc = Wall::from_minutes(secs.div_euclid(60));
    let st = SYSTEMTIME {
        wYear: utc.year as u16,
        wMonth: utc.month as u16,
        wDayOfWeek: 0,
        wDay: utc.day as u16,
        wHour: utc.hour as u16,
        wMinute: utc.minute as u16,
        wSecond: 0,
        wMilliseconds: 0,
    };
    // SAFETY：几个函数都只写传进去的结构；头一个参数是空指针，是系统现在的时区
    let there = unsafe {
        let mut tzi: TIME_ZONE_INFORMATION = std::mem::zeroed();
        let mut there: SYSTEMTIME = std::mem::zeroed();
        let ok = GetTimeZoneInformationForYear(st.wYear, std::ptr::null(), &mut tzi) != 0
            && SystemTimeToTzSpecificLocalTime(&tzi, &st, &mut there) != 0;
        ok.then_some(there)
    };
    let Some(there) = there else {
        return local().2;
    };
    let wall = Wall::new(
        i32::from(there.wYear),
        u32::from(there.wMonth),
        u32::from(there.wDay),
        u32::from(there.wHour),
        u32::from(there.wMinute),
    );
    (wall.minutes() - utc.minutes()) as i32
}

/// `FR_KUAID_CLOCK` 设的假钟：从设的那一刻起，按真实流逝的时间往后走。`FR_KUAID_ZONE` 设的假时区
/// （没设是 UTC）：只设它的，钟是真的。
fn fake() -> Option<Now> {
    static START: OnceLock<Option<(Zone, Option<(Instant, i64)>)>> = OnceLock::new();
    let start = START.get_or_init(|| {
        let zone = std::env::var("FR_KUAID_ZONE").ok();
        let zone = zone.and_then(|name| Zone::named(&name));
        let clock = std::env::var("FR_KUAID_CLOCK").ok();
        let clock = clock.and_then(|text| {
            let (date, time) = text.trim().split_once(' ')?;
            let date = fr_core::schedule::Date::parse(date)?;
            let mut parts = time.split(':');
            let hour: u32 = parts.next()?.parse().ok()?;
            let minute: u32 = parts.next()?.parse().ok()?;
            let second: i64 = parts.next().unwrap_or("0").parse().ok()?;
            let wall = Wall::new(date.year, date.month, date.day, hour, minute);
            wall.valid().then_some((wall, second))
        });
        (zone.is_some() || clock.is_some()).then(|| {
            let zone = zone.unwrap_or_else(Zone::utc);
            let start = clock.map(|(wall, second)| (Instant::now(), zone.secs_of(&wall) + second));
            (zone, start)
        })
    });
    let (zone, start) = start.as_ref()?;
    let secs = match start {
        Some((at, secs)) => secs + at.elapsed().as_secs() as i64,
        None => (fr_core::store::now_ms() / 1000) as i64,
    };
    let wall = zone.wall_at(secs);
    Some(Now {
        wall,
        clock: Clock {
            now: wall,
            second: secs.rem_euclid(60) as u32,
            offset: zone.offset_at(secs),
            shifts: shifts_around(secs, |at| zone.offset_at(at)),
            zone: "test".into(),
            iana: zone.name().into(),
            ..Default::default()
        },
    })
}

/// `GetTimeZoneInformation` 的返回值：现在用的是标准时间、夏令时
#[cfg(windows)]
const TIME_ZONE_ID_STANDARD: u32 = 1;
#[cfg(windows)]
const TIME_ZONE_ID_DAYLIGHT: u32 = 2;

/// 本地时间的这一分钟、第几秒、比 UTC 快几分钟。
#[cfg(unix)]
fn local() -> (Wall, u32, i32) {
    // SAFETY：`localtime_r` 只写传进去的结构，`time` 传空指针只返回现在
    let tm = unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        tm
    };
    let wall = Wall::new(
        tm.tm_year + 1900,
        (tm.tm_mon + 1) as u32,
        tm.tm_mday as u32,
        tm.tm_hour as u32,
        tm.tm_min as u32,
    );
    // 闰秒时是 60
    (wall, tm.tm_sec.min(59) as u32, (tm.tm_gmtoff / 60) as i32)
}

#[cfg(windows)]
fn local() -> (Wall, u32, i32) {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    use windows_sys::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
    // SAFETY：两个函数都只写传进去的结构
    let (st, tzi, which) = unsafe {
        let mut st = std::mem::zeroed();
        GetLocalTime(&mut st);
        let mut tzi: TIME_ZONE_INFORMATION = std::mem::zeroed();
        let which = GetTimeZoneInformation(&mut tzi);
        (st, tzi, which)
    };
    let wall = Wall::new(
        i32::from(st.wYear),
        u32::from(st.wMonth),
        u32::from(st.wDay),
        u32::from(st.wHour),
        u32::from(st.wMinute),
    );
    // Bias 是 UTC 比本地快几分钟
    let bias = tzi.Bias
        + match which {
            TIME_ZONE_ID_DAYLIGHT => tzi.DaylightBias,
            TIME_ZONE_ID_STANDARD => tzi.StandardBias,
            _ => 0,
        };
    (wall, u32::from(st.wSecond).min(59), -bias)
}

/// 时区的名字：Linux 上是 IANA 的，Windows 上是系统显示的名字。
#[cfg(unix)]
fn zone() -> String {
    fr_core::zone::system_name()
}

#[cfg(windows)]
fn zone() -> String {
    use windows_sys::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
    // SAFETY：只写传进去的结构
    let (tzi, which) = unsafe {
        let mut tzi: TIME_ZONE_INFORMATION = std::mem::zeroed();
        let which = GetTimeZoneInformation(&mut tzi);
        (tzi, which)
    };
    let name: &[u16] = match which {
        TIME_ZONE_ID_DAYLIGHT => &tzi.DaylightName,
        _ => &tzi.StandardName,
    };
    let end = name.iter().position(|c| *c == 0).unwrap_or(name.len());
    String::from_utf16_lossy(&name[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 找到前后一年里换夏令时的时刻() {
        let (fast, back) = (1_772_953_200, 1_793_512_800);
        let york = |secs| match (fast..back).contains(&secs) {
            true => -240,
            false => -300,
        };
        let found = shifts_around(1_785_000_000, york);
        assert_eq!(found[1..], [(fast, -240), (back, -300)]);
        assert_eq!(found[0].1, -300);
        assert_eq!(shifts_around(1_785_000_000, |_| 480), []);
        // 这台电脑上问得出来，和现在用的一样
        assert_eq!(
            offset_at((fr_core::store::now_ms() / 1000) as i64),
            local().2
        );
    }

    #[test]
    fn 本地时间是真的时间() {
        let (wall, second, offset) = local();
        assert!(wall.valid(), "{wall:?}");
        assert!(wall.year >= 2024);
        assert!(second < 60);
        assert!((-14 * 60..=14 * 60).contains(&offset), "{offset}");
    }
}
