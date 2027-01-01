//! 定时任务的时间怎么写，三端共用。
//!
//! 任务按自己的时区（[`Task::zone`]）或主机的钟运行，界面上一律按我的时区写，主机的不一样时附上主机的：
//! 「每天 09:00」旁边是「主机 前一天 17:00」。表达式、每小时换不了，照原样写，标明按哪个时区。
//!
//! 时刻都用 1970 年以来的秒数；运行记录里存的是主机的钟（[`Wall`]），先换过来（[`Times::secs_of`]）。

use crate::i18n::tr;
use crate::schedule::{Date, Schedule, Time, Wall};
use crate::task_text;
use crate::tasks::{Clock, Task};
use crate::tf;
use crate::zone::{Clocks, Zone};

const DAY: i64 = 86_400;
const YEAR: i64 = 366 * DAY;

/// 一台主机上的任务看时间用的：我的时区、主机的时区、现在。
#[derive(Debug, Clone)]
pub struct Times {
    pub clocks: Clocks,
    host: Zone,
    /// 现在是 1970 年以来的第几秒，照主机的钟
    pub now: i64,
}

/// 编辑任务时，时间下面的说明（[`Times::preview`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Preview {
    /// 换成另一边是几点：「主机 前一天 17:00，03-15 起 18:00」；两边一样的是空的
    pub other: String,
    /// 「下次运行：明天 09:00 · 主机 12-30 17:00（10 小时后）」，不会再运行的也写明；手动的是空的
    pub next: String,
    /// 接下来几次：我的、主机的（一样的是空的）
    pub rows: Vec<(String, String)>,
}

impl Times {
    /// 界面上用：按我的时区写。
    pub fn new(clock: &Clock) -> Times {
        let host = Zone::of_clock(clock);
        Times {
            clocks: Clocks::new(Some(host.clone())),
            host,
            now: clock.now_secs(),
        }
    }

    /// 主机上的命令行用：只按主机的钟写。
    pub fn on_host(clock: &Clock) -> Times {
        let host = Zone::of_clock(clock);
        Times {
            clocks: Clocks {
                mine: host.clone(),
                host: Some(host.clone()),
            },
            host,
            now: clock.now_secs(),
        }
    }

    /// 任务的时区 `name`（[`Task::zone`]）：空的、认不出的是主机的。
    pub fn zone(&self, name: &str) -> Zone {
        match name {
            "" => self.host.clone(),
            name => Zone::named(name).unwrap_or_else(|| self.host.clone()),
        }
    }

    /// 主机的钟 `at` 是 1970 年以来的第几秒。
    pub fn secs_of(&self, at: &Wall) -> i64 {
        self.host.secs_of(at)
    }

    /// 任务的下一次；暂停、不会再运行的是 None。
    pub fn next(&self, task: &Task) -> Option<i64> {
        (task.enabled)
            .then(|| self.zone(&task.zone).next(&task.schedule, self.now))
            .flatten()
    }

    /// 现在几点，见 [`Clocks::now_text`]。
    pub fn now_text(&self) -> String {
        self.clocks.now_text(self.now)
    }

    fn wall(&self, secs: i64) -> Wall {
        self.clocks.mine.wall_at(secs)
    }

    /// 「明天 09:00」。
    pub fn when(&self, secs: i64) -> String {
        task_text::when(&self.wall(secs), &self.wall(self.now))
    }

    /// 「明天 09:00 · 主机 12-30 17:00」。
    pub fn both(&self, secs: i64) -> String {
        self.clocks.beside(self.when(secs), secs)
    }

    /// 今天的「14:46」，别的日子「11-26 14:46」。
    pub fn short(&self, secs: i64) -> String {
        task_text::short_when(&self.wall(secs), Some(&self.wall(self.now)))
    }

    /// 还有多久：「21 小时后」「3 天后」（按我这边的日子数）。
    pub fn until(&self, secs: i64) -> String {
        // 照真的隔了多久算：夏令时拨钟那天，两边钟面上差的不是这么多
        task_text::left(
            (secs - self.now).div_euclid(60),
            task_text::days(&self.wall(secs), &self.wall(self.now)),
        )
    }

    /// 任务什么时候运行，按我的时区写：「每天 09:00」「每周二至……」；挂着触发器的也写上。
    pub fn runs(&self, task: &Task) -> String {
        let schedule = self.moved(&task.schedule, &self.zone(&task.zone), &self.clocks.mine);
        task_text::runs(&schedule, task.on.is_some())
    }

    /// 主机那边是几点：「主机 前一天 17:00」；一样的、换不了的是 None。
    pub fn host_runs(&self, schedule: &Schedule, zone: &Zone) -> Option<String> {
        let secs = self.sample(schedule, zone)?;
        if !self.clocks.differs(secs) {
            return None;
        }
        match schedule {
            Schedule::Once { .. } => self.clocks.host_said(secs),
            _ => Some(tf!(
                "主机 {time}",
                time = beside(&self.host.wall_at(secs), &self.wall(secs))
            )),
        }
    }

    /// 不按我的时区运行的标明按谁的：「按主机时区」「按东京时区」；手动、每小时的不用。
    pub fn by(&self, schedule: &Schedule, zone: &Zone) -> Option<String> {
        if matches!(schedule, Schedule::Manual | Schedule::Hourly) || self.is_mine(zone) {
            return None;
        }
        Some(match self.alike(zone, &self.host) {
            true => tr("按主机时区").to_string(),
            false => tf!("按{city}时区", city = named(zone, self.now)),
        })
    }

    /// 编辑框左边「运行时间」下面的简述：照填的写，不按我的时区填的后面写按谁的：「每天 09:00 · 主机」。
    pub fn brief(&self, schedule: &Schedule, zone: &str) -> String {
        let (text, zone) = (task_text::schedule(schedule), self.zone(zone));
        match self.by(schedule, &zone) {
            None => text,
            Some(_) if self.alike(&zone, &self.host) => {
                format!("{text} · {}", crate::zone::whose(true))
            }
            Some(_) => format!("{text} · {}", named(&zone, self.now)),
        }
    }

    /// 从现在起一年里两个时区的钟一直一样。
    fn alike(&self, a: &Zone, b: &Zone) -> bool {
        a.alike(b, self.now, self.now + YEAR)
    }

    pub fn is_mine(&self, zone: &Zone) -> bool {
        self.alike(zone, &self.clocks.mine)
    }

    pub fn is_host(&self, zone: &Zone) -> bool {
        self.alike(zone, &self.host)
    }

    /// 主机的时区和我的一样：不用选按谁的。
    pub fn one_zone(&self) -> bool {
        self.is_host(&self.clocks.mine)
    }

    /// 编辑时能选的时区：存的名字（空的是主机的）、怎么叫、现在的时差。头一个是我的，然后是主机的，任务原来
    /// 用的不是这两个时也列上。
    pub fn picks(&self, now: &str) -> Vec<(String, String, String)> {
        let label = |zone: &Zone, whose: &str| match whose {
            "" => named(zone, self.now),
            whose => tf!("{city}（{whose}）", city = named(zone, self.now), whose),
        };
        let offset = |zone: &Zone| zone.offset_text(self.now);
        let mine = &self.clocks.mine;
        let mut list = Vec::new();
        // 认不出名字的时区存不了
        if !mine.name().is_empty() && !self.one_zone() {
            let name = label(mine, tr("我的时区"));
            list.push((mine.name().to_string(), name, offset(mine)));
        }
        list.push((
            String::new(),
            label(&self.host, crate::zone::whose(true)),
            offset(&self.host),
        ));
        if !now.is_empty() && list.iter().all(|(name, ..)| name != now) {
            let zone = self.zone(now);
            list.push((now.to_string(), label(&zone, ""), offset(&zone)));
        }
        list
    }

    /// 新任务按哪个时区：我的；和主机一样的、认不出名字的按主机的。
    pub fn fresh(&self) -> String {
        match self.one_zone() {
            true => String::new(),
            false => self.clocks.mine.name().to_string(),
        }
    }

    /// 下一次是哪一刻；已经过了的仅一次的，是它那一刻。
    fn sample(&self, schedule: &Schedule, zone: &Zone) -> Option<i64> {
        match schedule {
            Schedule::Manual | Schedule::Hourly | Schedule::Cron { .. } => None,
            Schedule::Once { date, time } => Some(zone.secs_of(&Wall::new(
                date.year,
                date.month,
                date.day,
                time.hour,
                time.minute,
            ))),
            _ => zone.next(schedule, self.now),
        }
    }

    /// `from` 的钟上的 `schedule` 照 `to` 的钟写是什么（按下一次那时的时差）：跨了零点的，星期跟着挪。
    pub fn moved(&self, schedule: &Schedule, from: &Zone, to: &Zone) -> Schedule {
        let Some(secs) = self.sample(schedule, from) else {
            return schedule.clone();
        };
        let (own, there) = (from.wall_at(secs), to.wall_at(secs));
        let time = Time::new(there.hour, there.minute);
        let days = days_apart(&there, &own);
        let shift = |days_of: &[u32]| {
            (days_of.iter())
                .map(|day| (i64::from(*day) + days).rem_euclid(7) as u32)
                .collect()
        };
        match schedule {
            Schedule::Once { .. } => Schedule::Once {
                date: Date::new(there.year, there.month, there.day),
                time,
            },
            Schedule::Daily { .. } => Schedule::Daily { time },
            Schedule::Weekdays { .. } if days == 0 => Schedule::Weekdays { time },
            Schedule::Weekdays { .. } => Schedule::Weekly {
                days: shift(&[1, 2, 3, 4, 5]),
                time,
            },
            Schedule::Weekly { days: list, .. } => Schedule::Weekly {
                days: shift(list),
                time,
            },
            Schedule::Hourly | Schedule::Cron { .. } | Schedule::Manual => schedule.clone(),
        }
    }

    /// 编辑时填的 `schedule`、时区 `zone`（空的是主机的）下面写什么；`rows` 是接下来几次。
    pub fn preview(&self, schedule: &Schedule, zone: &str, rows: usize) -> Preview {
        let own = self.zone(zone);
        let mut list = Vec::new();
        let mut from = self.now;
        while list.len() < rows.max(1) {
            let Some(secs) = own.next(schedule, from) else {
                break;
            };
            list.push(secs);
            from = secs;
        }
        let first = list.first().copied();
        Preview {
            other: self.other_side(schedule, &own).unwrap_or_default(),
            next: match (first, schedule) {
                (_, Schedule::Manual) => String::new(),
                (Some(secs), _) => tf!(
                    "下次运行：{when}（{until}）",
                    when = self.both(secs),
                    until = self.until(secs)
                ),
                (None, _) => tr("计划时间已过，不再运行。").to_string(),
            },
            rows: (list.iter().take(rows))
                .map(|secs| {
                    let host = self.clocks.host_time(*secs).unwrap_or_default();
                    (self.when(*secs), host)
                })
                .collect(),
        }
    }

    /// 按我的时区填的写主机那边几点，按别的填的写我这边几点；一年里因为夏令时会变的，写明哪天起变成几点。
    fn other_side(&self, schedule: &Schedule, own: &Zone) -> Option<String> {
        let (to, name) = match self.is_mine(own) {
            true => (&self.host, crate::zone::whose(true).to_string()),
            false => (&self.clocks.mine, named(&self.clocks.mine, self.now)),
        };
        let secs = self.sample(schedule, own)?;
        if matches!(schedule, Schedule::Once { .. }) {
            // 「下次运行」里已经两边都写了
            return None;
        }
        let said = |secs: i64| beside(&to.wall_at(secs), &own.wall_at(secs));
        let now = said(secs);
        let mut at = secs;
        let turn = std::iter::from_fn(|| {
            at = own.next(schedule, at).filter(|at| *at < self.now + YEAR)?;
            Some(at)
        })
        .find(|at| said(*at) != now);
        let same = own.offset_at(secs) == to.offset_at(secs);
        match turn {
            None if same => None,
            None => Some(format!("{name} {now}")),
            Some(at) => {
                let day = self.wall(at);
                Some(tf!(
                    "{name} {time}，{date} 起 {later}",
                    name,
                    time = now,
                    date = format!("{:02}-{:02}", day.month, day.day),
                    later = said(at)
                ))
            }
        }
    }
}

/// 城市名；认不出名字的写时差。
fn named(zone: &Zone, now: i64) -> String {
    let city = zone.city();
    match city.is_empty() {
        true => zone.offset_text(now),
        false => city,
    }
}

fn days_apart(a: &Wall, b: &Wall) -> i64 {
    a.minutes().div_euclid(1440) - b.minutes().div_euclid(1440)
}

/// 每天、每周那种任务，另一边的 `there` 相对这边的 `here`：「17:00」「前一天 17:00」「后一天 02:00」。
fn beside(there: &Wall, here: &Wall) -> String {
    let time = Time::new(there.hour, there.minute).to_string();
    match days_apart(there, here) {
        ..=-1 => tf!("前一天 {time}", time),
        0 => time,
        _ => tf!("后一天 {time}", time),
    }
}

#[cfg(test)]
#[path = "task_time_tests.rs"]
mod tests;
