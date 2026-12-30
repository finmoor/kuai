//! 时区：某一刻在某个时区是几点，定时任务在某个时区里下一次是哪一刻，城市的叫法和搜索。
//!
//! 数据是随程序带的 IANA 时区数据（`jiff-tzdb`），三端和 kuaid 用同一份，不看系统装没装。一个时区读成一串
//! 「从哪一秒起比 UTC 快几分钟」（[`Zone`]），之后都是查表：夏令时拨快时跳过的那一小时没有对应的时刻，
//! 拨回时重复的那一小时有两个。
//!
//! 界面上的时间按「我的时区」写（[`mine`]，设置里选的，默认跟随系统），主机的时区不同时再附主机的
//! （[`Clocks`]）；定时任务的见 [`crate::task_time`]。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use crate::i18n::{tr, trc};
use crate::schedule::{Schedule, Wall, days_from_civil};
use crate::tasks::Clock;
use crate::tf;

/// 夏令时的规矩展开到哪一年
const LAST_YEAR: i32 = 2100;
/// UTC 的名字
pub const UTC: &str = "Etc/UTC";
/// 设置里「跟随系统」存成的样子
pub const SYSTEM: &str = "";

/// 一个时区。复制只加引用计数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Zone(Arc<Rules>);

#[derive(Debug, PartialEq, Eq)]
struct Rules {
    /// IANA 的名字（`Asia/Shanghai`）；主机报的认不出时是空的
    name: String,
    /// 第一次变之前比 UTC 快几分钟
    first: i32,
    /// 从 1970 年以来第几秒起是多少，先后排好
    shifts: Vec<(i64, i32)>,
}

impl Zone {
    /// 照名字找，不分大小写；没有这个时区是 None。
    pub fn named(name: &str) -> Option<Zone> {
        static KEPT: OnceLock<Mutex<HashMap<&'static str, Zone>>> = OnceLock::new();
        let (name, data) = jiff_tzdb::get(name.trim())?;
        let mut kept = (KEPT.get_or_init(Mutex::default).lock()).unwrap_or_else(|e| e.into_inner());
        if let Some(zone) = kept.get(name) {
            return Some(zone.clone());
        }
        let (first, shifts) = tzif::read(data)?;
        let zone = Zone(Arc::new(Rules {
            name: name.to_string(),
            first,
            shifts,
        }));
        kept.insert(name, zone.clone());
        Some(zone)
    }

    pub fn utc() -> Zone {
        Zone::fixed(UTC, 0)
    }

    fn fixed(name: &str, offset: i32) -> Zone {
        Zone(Arc::new(Rules {
            name: name.to_string(),
            first: offset,
            shifts: Vec::new(),
        }))
    }

    /// 主机的时区：它报了认得的名字、现在的时差也对得上就用自带的数据，不然照它报的前后一年。
    pub fn of_clock(clock: &Clock) -> Zone {
        let known = [&clock.iana, &clock.zone].into_iter();
        let mut known = known.filter_map(|name| Zone::named(name));
        if let Some(zone) = known.find(|zone| zone.offset_at(clock.reported()) == clock.offset) {
            return zone;
        }
        let first = clock.shifts.first().map_or(clock.offset, |one| one.1);
        Zone(Arc::new(Rules {
            name: String::new(),
            first,
            shifts: clock.shifts.iter().skip(1).copied().collect(),
        }))
    }

    /// IANA 的名字；主机报的认不出时是空的。
    pub fn name(&self) -> &str {
        &self.0.name
    }

    /// 1970 年以来第 `secs` 秒那一刻比 UTC 快几分钟。
    pub fn offset_at(&self, secs: i64) -> i32 {
        let next = self.0.shifts.partition_point(|(from, _)| *from <= secs);
        match next.checked_sub(1) {
            Some(at) => self.0.shifts[at].1,
            None => self.0.first,
        }
    }

    /// 1970 年以来第 `secs` 秒那一刻是几点。
    pub fn wall_at(&self, secs: i64) -> Wall {
        Wall::from_minutes(secs.div_euclid(60) + i64::from(self.offset_at(secs)))
    }

    /// 这里的 `wall` 是 1970 年以来的第几秒。拨回时重复的那一小时算头一遍；拨快时跳过的那一小时照拨快
    /// 以前的算。
    pub fn secs_of(&self, wall: &Wall) -> i64 {
        let as_utc = wall.minutes() * 60;
        let with = |offset: i32| as_utc - i64::from(offset) * 60;
        // 前后一天里用过的时差，早的在前
        let before = self.offset_at(as_utc - 86_400);
        let after = self.offset_at(as_utc + 86_400);
        [before, after]
            .into_iter()
            .map(|offset| (with(offset), offset))
            .find(|(secs, offset)| self.offset_at(*secs) == *offset)
            .map_or_else(|| with(before), |(secs, _)| secs)
    }

    /// `after`（1970 年以来的秒数，不含这一分钟）以后，照这里的钟 `schedule` 的下一次；不会再运行是 None。
    /// 跳过的那一小时里的不算，重复的那一小时里的两次都算。
    pub fn next(&self, schedule: &Schedule, after: i64) -> Option<i64> {
        let mut from = after.div_euclid(60) * 60;
        loop {
            let offset = i64::from(self.offset_at(from)) * 60;
            let end = self.next_shift(from);
            let wall = schedule.next_after(&Wall::from_minutes((from + offset).div_euclid(60)))?;
            let secs = wall.minutes() * 60 - offset;
            match end {
                // 这一段里没有：从下一段的头一分钟（含）接着找
                Some(end) if secs >= end => {
                    let offset = i64::from(self.offset_at(end)) * 60;
                    let first = Wall::from_minutes((end + offset).div_euclid(60));
                    if schedule.matches(&first) {
                        return Some(end);
                    }
                    from = end;
                }
                _ => return Some(secs),
            }
        }
    }

    /// `after`（不含）到 `upto`（含）之间最晚的一次。
    pub fn latest(&self, schedule: &Schedule, after: i64, upto: i64) -> Option<i64> {
        let after = after.div_euclid(60) * 60;
        let mut upto = upto.div_euclid(60) * 60;
        while upto > after {
            let offset = i64::from(self.offset_at(upto)) * 60;
            let start = self.shift_upto(upto);
            let floor = start.map_or(after, |start| after.max(start - 60));
            let wall = |secs: i64| Wall::from_minutes((secs + offset).div_euclid(60));
            if let Some(found) = schedule.latest_between(&wall(floor), &wall(upto)) {
                return Some(found.minutes() * 60 - offset);
            }
            upto = floor;
        }
        None
    }

    /// `secs` 以后头一次变是什么时候。
    fn next_shift(&self, secs: i64) -> Option<i64> {
        let next = self.0.shifts.partition_point(|(from, _)| *from <= secs);
        self.0.shifts.get(next).map(|(from, _)| *from)
    }

    /// `secs`（含）以前最后一次变是什么时候。
    fn shift_upto(&self, secs: i64) -> Option<i64> {
        let next = self.0.shifts.partition_point(|(from, _)| *from <= secs);
        next.checked_sub(1).map(|at| self.0.shifts[at].0)
    }

    /// `from` 到 `to` 这段时间里，两边的钟一直一样。
    pub fn alike(&self, other: &Zone, from: i64, to: i64) -> bool {
        if self == other {
            return true;
        }
        let turns = |zone: &Zone| {
            let all = zone.0.shifts.iter().map(|(at, _)| *at);
            all.filter(|at| (from..=to).contains(at))
                .collect::<Vec<i64>>()
        };
        ([from].into_iter().chain(turns(self)).chain(turns(other)))
            .all(|at| self.offset_at(at) == other.offset_at(at))
    }

    /// 那一刻的时差：`UTC+8`、`UTC-3:30`。
    pub fn offset_text(&self, secs: i64) -> String {
        offset_text(self.offset_at(secs))
    }

    /// 城市和时差：「上海 UTC+8」；UTC 只写「UTC」，认不出名字的只写时差。
    pub fn label(&self, secs: i64) -> String {
        let city = self.city();
        match self.name() {
            _ if city.is_empty() => self.offset_text(secs),
            _ if is_utc(self.name()) => city,
            _ => format!("{city} {}", self.offset_text(secs)),
        }
    }

    /// 城市；认不出名字的是空的。
    pub fn city(&self) -> String {
        city(self.name())
    }
}

/// 比 UTC 快 `offset` 分钟：`UTC+8`、`UTC-3:30`、`UTC+0`。
pub fn offset_text(offset: i32) -> String {
    let sign = if offset < 0 { '-' } else { '+' };
    let minutes = offset.unsigned_abs();
    match minutes % 60 {
        0 => format!("UTC{sign}{}", minutes / 60),
        rest => format!("UTC{sign}{}:{rest:02}", minutes / 60),
    }
}

// ---------- 我的时区 ----------

struct Mine {
    /// 设置里选的；空的是跟随系统
    picked: String,
    system: Zone,
    /// 现在用的
    now: Zone,
}

fn kept() -> &'static RwLock<Option<Mine>> {
    static MINE: RwLock<Option<Mine>> = RwLock::new(None);
    &MINE
}

/// 我的时区：界面上的时间按它写。没设过是 UTC。
pub fn mine() -> Zone {
    if let Some(zone) = SCOPED.with_borrow(Clone::clone) {
        return zone;
    }
    let kept = kept().read().unwrap_or_else(|e| e.into_inner());
    kept.as_ref()
        .map_or_else(Zone::utc, |mine| mine.now.clone())
}

/// 系统的时区。
pub fn system() -> Zone {
    let kept = kept().read().unwrap_or_else(|e| e.into_inner());
    (kept.as_ref()).map_or_else(Zone::utc, |mine| mine.system.clone())
}

/// 设置里选了 `picked`（[`SYSTEM`] 是跟随系统，认不出的也是），系统的时区是 `system`（名字，和认不出名字
/// 时用的时差）。返回变了没有。
pub fn set_mine(picked: &str, system: &str, offset: i32) -> bool {
    let system = Zone::named(system).unwrap_or_else(|| Zone::fixed("", offset));
    let now = match picked {
        SYSTEM => system.clone(),
        name => Zone::named(name).unwrap_or_else(|| system.clone()),
    };
    let next = Mine {
        picked: picked.to_string(),
        system,
        now,
    };
    let mut kept = kept().write().unwrap_or_else(|e| e.into_inner());
    let changed = (kept.as_ref()).is_none_or(|old| {
        old.picked != next.picked || old.now != next.now || old.system != next.system
    });
    *kept = Some(next);
    changed
}

thread_local! {
    static SCOPED: std::cell::RefCell<Option<Zone>> = const { std::cell::RefCell::new(None) };
}

/// 这个线程上我的时区暂时当成 `name`（测试用），返回的丢掉时恢复。
pub fn scoped(name: &str) -> impl Drop {
    struct Back(Option<Zone>);
    impl Drop for Back {
        fn drop(&mut self) {
            SCOPED.set(self.0.take());
        }
    }
    Back(SCOPED.replace(Zone::named(name)))
}

/// 系统时区的 IANA 名字：Linux 上看 `TZ`、`/etc/localtime` 指向哪、`/etc/timezone`。读不出来是空的。
#[cfg(unix)]
pub fn system_name() -> String {
    if let Ok(tz) = std::env::var("TZ") {
        let tz = tz.trim_start_matches(':').trim();
        if !tz.is_empty() && !tz.starts_with('/') {
            return tz.to_string();
        }
    }
    if let Ok(target) = std::fs::read_link("/etc/localtime") {
        let target = target.to_string_lossy();
        if let Some((_, name)) = target.split_once("zoneinfo/") {
            return name.to_string();
        }
    }
    std::fs::read_to_string("/etc/timezone")
        .map(|text| text.trim().to_string())
        .unwrap_or_default()
}

#[cfg(windows)]
pub fn system_name() -> String {
    iana_time_zone::get_timezone().unwrap_or_default()
}

// ---------- 两只钟 ----------

/// 我的时区，和要看的东西所在那台主机的时区：两边一样时只写我的。
#[derive(Debug, Clone)]
pub struct Clocks {
    pub mine: Zone,
    /// 不知道的（没连上、旧版 kuaid）是 None
    pub host: Option<Zone>,
}

impl Clocks {
    pub fn new(host: Option<Zone>) -> Clocks {
        Clocks { mine: mine(), host }
    }

    /// 那一刻主机的钟和我的不一样。
    pub fn differs(&self, secs: i64) -> bool {
        (self.host.as_ref()).is_some_and(|host| host.offset_at(secs) != self.mine.offset_at(secs))
    }

    /// 主机那边几点：和我这边是同一天只写时分，不然带日期（两边的「今天」可能不是同一天，不写今天、
    /// 明天）。一样的、不知道的是 None。
    pub fn host_time(&self, secs: i64) -> Option<String> {
        let host = self.host.as_ref().filter(|_| self.differs(secs))?;
        let (here, there) = (self.mine.wall_at(secs), host.wall_at(secs));
        let time = format!("{:02}:{:02}", there.hour, there.minute);
        // 两边最多差一天，跨年的也看得出是哪年，不写年
        Some(match (here.month, here.day) == (there.month, there.day) {
            true => time,
            false => format!("{:02}-{:02} {time}", there.month, there.day),
        })
    }

    /// 「主机 06:34」「主机 12-30 17:00」：列表里悬停时显示，别处接在后面。
    pub fn host_said(&self, secs: i64) -> Option<String> {
        Some(tf!("主机 {time}", time = self.host_time(secs)?))
    }

    /// `text` 是那一刻按我的时区写的，后面接上主机的：「明天 09:00 · 主机 12-30 17:00」。
    pub fn beside(&self, text: String, secs: i64) -> String {
        match self.host_said(secs) {
            Some(host) => format!("{text} · {host}"),
            None => text,
        }
    }

    /// 现在 `now` 几点：「22:34 · 主机 06:34（UTC-8）」；时区一样的「22:34（UTC+8）」。
    pub fn now_text(&self, now: i64) -> String {
        let wall = self.mine.wall_at(now);
        let text = self.beside(format!("{:02}:{:02}", wall.hour, wall.minute), now);
        let zone = self.host.as_ref().unwrap_or(&self.mine).offset_text(now);
        tf!("{text}（{zone}）", text, zone)
    }

    /// 同 [`Self::beside`]，写在句子里：「14:00（主机 22:00）」。
    pub fn within(&self, text: String, secs: i64) -> String {
        match self.host_said(secs) {
            Some(host) => tf!("{text}（{host}）", text, host),
            None => text,
        }
    }
}

// ---------- 城市 ----------

/// 常用的城市：名字、怎么叫、还能怎么搜（英文、中文）。
fn common() -> [(&'static str, &'static str, &'static str); 24] {
    [
        ("Pacific/Honolulu", tr("檀香山"), "hawaii 夏威夷"),
        (
            "America/Los_Angeles",
            tr("洛杉矶"),
            "san francisco seattle pacific 旧金山 西雅图",
        ),
        ("America/Denver", tr("丹佛"), "mountain"),
        ("America/Chicago", tr("芝加哥"), "dallas houston central"),
        (
            "America/New_York",
            tr("纽约"),
            "boston washington eastern 波士顿 华盛顿",
        ),
        ("America/Toronto", tr("多伦多"), ""),
        ("America/Sao_Paulo", tr("圣保罗"), "brazil 巴西"),
        (UTC, "UTC", "gmt"),
        ("Europe/London", tr("伦敦"), ""),
        ("Europe/Paris", tr("巴黎"), ""),
        (
            "Europe/Berlin",
            tr("柏林"),
            "frankfurt munich 法兰克福 慕尼黑",
        ),
        ("Europe/Madrid", tr("马德里"), ""),
        ("Europe/Istanbul", tr("伊斯坦布尔"), ""),
        ("Europe/Moscow", tr("莫斯科"), ""),
        ("Asia/Dubai", tr("迪拜"), ""),
        (
            "Asia/Kolkata",
            tr("加尔各答"),
            "mumbai delhi bangalore india 孟买 德里 印度",
        ),
        ("Asia/Singapore", tr("新加坡"), ""),
        (
            "Asia/Shanghai",
            tr("上海"),
            "beijing shenzhen guangzhou hangzhou china 北京 深圳 广州 杭州 中国",
        ),
        ("Asia/Hong_Kong", tr("香港"), ""),
        ("Asia/Taipei", tr("台北"), ""),
        ("Asia/Tokyo", tr("东京"), "osaka japan 大阪 日本"),
        ("Asia/Seoul", tr("首尔"), "korea 韩国"),
        ("Australia/Sydney", tr("悉尼"), "melbourne 墨尔本"),
        ("Pacific/Auckland", tr("奥克兰"), ""),
    ]
}

fn is_utc(name: &str) -> bool {
    matches!(
        name,
        "Etc/UTC" | "UTC" | "Etc/UCT" | "UCT" | "Zulu" | "Etc/Zulu" | "Universal" | "Etc/Universal"
    )
}

/// 时区 `name` 用城市叫：常用的有译名，别的是名字的最后一段（`America/Argentina/Ushuaia` 是 `Ushuaia`）。
pub fn city(name: &str) -> String {
    if is_utc(name) {
        return "UTC".to_string();
    }
    match common().iter().find(|(id, ..)| *id == name) {
        Some((_, city, _)) => city.to_string(),
        None => name.rsplit('/').next().unwrap_or(name).replace('_', " "),
    }
}

/// 选时区时的一行。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Choice {
    /// 存的名字
    pub name: String,
    pub city: String,
    /// 城市后面的小字：有译名的写时区名
    pub note: String,
    /// 现在的时差
    pub offset: String,
    /// 现在几点
    pub time: String,
}

/// 「跟随系统」那一项：小字是系统的城市。
pub fn system_choice(now: i64) -> Choice {
    let zone = system();
    let wall = zone.wall_at(now);
    Choice {
        name: SYSTEM.to_string(),
        city: trc("时区", "跟随系统").to_string(),
        note: zone.city(),
        offset: zone.offset_text(now),
        time: format!("{:02}:{:02}", wall.hour, wall.minute),
    }
}

fn choice(name: &str, now: i64) -> Option<Choice> {
    let zone = Zone::named(name)?;
    let (city, wall) = (city(name), zone.wall_at(now));
    let note = match is_utc(name) {
        true => String::new(),
        false => name.to_string(),
    };
    Some(Choice {
        name: name.to_string(),
        city,
        note,
        offset: zone.offset_text(now),
        time: format!("{:02}:{:02}", wall.hour, wall.minute),
    })
}

/// 旧的叫法、不是城市的，不列
fn plain(name: &str) -> bool {
    const OLD: [&str; 9] = [
        "Etc/", "US/", "Canada/", "Brazil/", "Chile/", "Mexico/", "SystemV/", "posix/", "right/",
    ];
    name.contains('/') && !OLD.iter().any(|old| name.starts_with(old))
}

/// 能选的时区，`now` 是现在（1970 年以来的秒数）：没搜时列常用的，西边的在前；城市名、时区名、`+8` 都能搜，
/// 最多 60 个，常用的在前。
pub fn choices(query: &str, now: i64) -> Vec<Choice> {
    let words = query.trim().to_lowercase().replace('_', " ");
    let common = common();
    if words.is_empty() {
        let mut list: Vec<(i32, Choice)> = (common.iter())
            .filter_map(|(name, ..)| Some((Zone::named(name)?.offset_at(now), choice(name, now)?)))
            .collect();
        list.sort_by_key(|(offset, _)| *offset);
        return list.into_iter().map(|(_, one)| one).collect();
    }
    let offset = (words.strip_prefix("utc").or(words.strip_prefix("gmt")))
        .unwrap_or(&words)
        .trim()
        .replace(['−', '－'], "-")
        .replace('＋', "+");
    let offset = (offset.starts_with(['+', '-'])).then(|| parse_offset(&offset));
    if offset == Some(None) {
        return Vec::new();
    }
    let hit = |name: &str, more: &str| match offset.flatten() {
        Some(offset) => Zone::named(name).is_some_and(|zone| zone.offset_at(now) == offset),
        None => {
            name.to_lowercase().replace('_', " ").contains(&words)
                || city(name).to_lowercase().contains(&words)
                || more.contains(&words)
        }
    };
    let first = (common.iter())
        .filter(|(name, _, more)| hit(name, more))
        .map(|(name, ..)| *name);
    let mut rest: Vec<&str> = jiff_tzdb::available()
        .filter(|name| plain(name) && !common.iter().any(|(id, ..)| id == name))
        .filter(|name| hit(name, ""))
        .collect();
    rest.sort_unstable();
    (first.chain(rest))
        .take(60)
        .filter_map(|name| choice(name, now))
        .collect()
}

/// `+8`、`-3:30`、`+0530` 是几分钟。
fn parse_offset(text: &str) -> Option<i32> {
    let (sign, rest) = match text.split_at_checked(1)? {
        ("-", rest) => (-1, rest),
        (_, rest) => (1, rest),
    };
    let (hours, minutes) = match rest.split_once(':') {
        Some((hours, minutes)) => (hours, minutes),
        None if rest.len() == 4 && rest.is_ascii() => rest.split_at(2),
        None => (rest, "0"),
    };
    let number = |text: &str| {
        (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| text.parse::<i32>().ok())
            .flatten()
    };
    let (hours, minutes) = (number(hours)?, number(minutes)?);
    (hours <= 14 && minutes < 60).then_some(sign * (hours * 60 + minutes))
}

/// 「我的」「主机」：标题栏弹层、选任务时区时。
pub fn whose(host: bool) -> &'static str {
    match host {
        true => tr("主机"),
        false => trc("时区", "我的"),
    }
}

/// 读 TZif（RFC 9636）：文件里只写到规矩定下来为止，之后的照末尾的 POSIX 写法展开到 [`LAST_YEAR`]。
mod tzif {
    use super::{LAST_YEAR, days_from_civil};

    /// 第一次变之前比 UTC 快几分钟，和之后每次从哪一秒起是几分钟。
    pub fn read(data: &[u8]) -> Option<(i32, Vec<(i64, i32)>)> {
        let old = Head::read(data)?;
        // 前一半是 32 位的，跳过
        let data = data.get(44 + old.size(4)..)?;
        let head = Head::read(data)?;
        let body = data.get(44..)?;
        let (times, body) = body.split_at_checked(head.times * 8)?;
        let (kinds, body) = body.split_at_checked(head.times)?;
        let (types, _) = body.split_at_checked(head.types * 6)?;
        let types: Vec<i32> = (types.as_chunks::<6>().0.iter())
            .map(|one| minutes(i32::from_be_bytes([one[0], one[1], one[2], one[3]])))
            .collect();
        let first = *types.first()?;
        let mut shifts = Vec::with_capacity(head.times + 160);
        for (time, kind) in times.as_chunks::<8>().0.iter().zip(kinds) {
            let time = i64::from_be_bytes(*time);
            shifts.push((time, *types.get(usize::from(*kind))?));
        }
        let tail = data.get(44 + head.size(8)..)?;
        let tail = std::str::from_utf8(tail).ok()?.trim_matches('\n');
        let last = shifts.last().map_or(i64::MIN, |one| one.0);
        shifts.extend(rule(tail)?.into_iter().filter(|(time, _)| *time > last));
        // 时差没变的（只改了叫法）去掉
        let mut now = first;
        shifts.retain(|(_, offset)| std::mem::replace(&mut now, *offset) != *offset);
        Some((first, shifts))
    }

    /// 秒折成分钟（一百多年前的当地时间带秒）。
    fn minutes(seconds: i32) -> i32 {
        (seconds + 30).div_euclid(60)
    }

    struct Head {
        times: usize,
        types: usize,
        chars: usize,
        leaps: usize,
        std: usize,
        ut: usize,
    }

    impl Head {
        fn read(data: &[u8]) -> Option<Head> {
            if data.get(..4)? != b"TZif" {
                return None;
            }
            let number = |at: usize| {
                let bytes = data.get(20 + at * 4..24 + at * 4)?;
                Some(u32::from_be_bytes(bytes.try_into().ok()?) as usize)
            };
            Some(Head {
                ut: number(0)?,
                std: number(1)?,
                leaps: number(2)?,
                times: number(3)?,
                types: number(4)?,
                chars: number(5)?,
            })
        }

        /// 头后面有多少字节，时刻占 `wide` 字节。
        fn size(&self, wide: usize) -> usize {
            self.times * (wide + 1)
                + self.types * 6
                + self.chars
                + self.leaps * (wide + 4)
                + self.std
                + self.ut
        }
    }

    /// 一年里的哪一天。
    enum Day {
        /// `Mm.w.d`：m 月的第 w 个星期 d，w 是 5 是最后一个
        Week(u32, i64, i64),
        /// `Jn`：第 n 天，不算 2 月 29 日
        Julian(i64),
        /// `n`：第 n 天，从 0 数，算 2 月 29 日
        Plain(i64),
    }

    impl Day {
        fn read(text: &str) -> Option<Day> {
            if let Some(rest) = text.strip_prefix('M') {
                let mut parts = rest.split('.');
                let month = parts.next()?.parse().ok()?;
                let week = parts.next()?.parse().ok()?;
                let day = parts.next()?.parse().ok()?;
                return Some(Day::Week(month, week, day));
            }
            match text.strip_prefix('J') {
                Some(rest) => Some(Day::Julian(rest.parse().ok()?)),
                None => Some(Day::Plain(text.parse().ok()?)),
            }
        }

        /// 那一年里是 1970-01-01 以后的第几天。
        fn in_year(&self, year: i32) -> i64 {
            let start = days_from_civil(year, 1, 1);
            match *self {
                Day::Week(month, week, day) => {
                    let first = days_from_civil(year, month, 1);
                    let weekday = (first + 4).rem_euclid(7);
                    let found = first + (day - weekday).rem_euclid(7) + (week - 1) * 7;
                    let next = match month {
                        12 => days_from_civil(year + 1, 1, 1),
                        _ => days_from_civil(year, month + 1, 1),
                    };
                    match found >= next {
                        true => found - 7,
                        false => found,
                    }
                }
                Day::Julian(day) => {
                    let leap = days_from_civil(year, 3, 1) - start == 60;
                    start + day - 1 + i64::from(leap && day >= 60)
                }
                Day::Plain(day) => start + day,
            }
        }
    }

    /// 时区缩写后面剩下的：`<+03>-3` 是 `-3`。
    fn after_name(text: &str) -> Option<&str> {
        match text.strip_prefix('<') {
            Some(rest) => rest.split_once('>').map(|(_, rest)| rest),
            None => {
                let end = text.find(|c: char| !c.is_ascii_alphabetic());
                Some(&text[end.unwrap_or(text.len())..])
            }
        }
    }

    /// `[+-]时[:分[:秒]]` 是几秒。
    fn seconds(text: &str) -> Option<i64> {
        let (sign, text) = match text.as_bytes().first()? {
            b'-' => (-1, &text[1..]),
            b'+' => (1, &text[1..]),
            _ => (1, text),
        };
        let mut total = 0;
        let mut unit = 3600;
        for part in text.split(':') {
            total += part.parse::<i64>().ok()? * unit;
            unit /= 60;
        }
        Some(sign * total)
    }

    /// POSIX 的写法（`EST5EDT,M3.2.0,M11.1.0`）展开成每年的两次。没有夏令时的是空的，读不懂是 None。
    fn rule(text: &str) -> Option<Vec<(i64, i32)>> {
        if text.is_empty() {
            return Some(Vec::new());
        }
        let mut parts = text.split(',');
        let head = after_name(parts.next()?)?;
        let split = head
            .find(|c: char| c.is_ascii_alphabetic() || c == '<')
            .unwrap_or(head.len());
        // POSIX 里是 UTC 比当地快多少
        let usual = -seconds(&head[..split])?;
        if split == head.len() {
            return Some(Vec::new());
        }
        let summer = match after_name(&head[split..])? {
            "" => usual + 3600,
            offset => -seconds(offset)?,
        };
        let mut turn = |from: i64| {
            let text = parts.next()?;
            let (day, time) = text.split_once('/').unwrap_or((text, "2"));
            Some((Day::read(day)?, seconds(time)? - from))
        };
        let (start, end) = (turn(usual)?, turn(summer)?);
        let mut list = Vec::new();
        for year in 1970..=LAST_YEAR {
            list.push((
                start.0.in_year(year) * 86_400 + start.1,
                minutes(summer as i32),
            ));
            list.push((end.0.in_year(year) * 86_400 + end.1, minutes(usual as i32)));
        }
        list.sort_unstable_by_key(|one| one.0);
        Some(list)
    }
}

#[cfg(test)]
#[path = "zone_tests.rs"]
mod tests;
