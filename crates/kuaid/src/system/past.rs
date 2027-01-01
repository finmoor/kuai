//! 占用的走势（`system.trend`）：常驻进程一直记着，5 秒一份，留最近一小时；再合成一分钟一份，留 24 小时。只在
//! 内存里，升级时交给新程序（[`give`]、[`take`]）。

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

use fr_core::system::{Point, Span, Trend, Usage};
use serde::{Deserialize, Serialize};

use super::{Meter, local};
use crate::sync::LockExt as _;

/// 隔多少秒量一份
const EVERY: u64 = 5;
/// 各留多少秒的
const FINE: u64 = 60 * 60;
const LONG: u64 = 24 * 60 * 60;
/// 隔这么多秒没量（电脑睡着了）的，两次相减没有意义
const GAP: u64 = 30;

static PAST: Mutex<Past> = Mutex::new(Past {
    fine: VecDeque::new(),
    minutes: VecDeque::new(),
});

/// 走势要的几样，马上读一次。
pub struct Pulse {
    /// CPU 忙的、闲的，各核相加
    pub cpu: Option<(u64, u64)>,
    pub mem: Usage,
    /// 收了、发了多少
    pub net: Option<(u64, u64)>,
}

/// 量到的：什么时候（Unix 秒，[`EVERY`]、60 的整数倍），量到什么。老的在前。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Past {
    #[serde(default)]
    fine: VecDeque<(u64, Point)>,
    #[serde(default)]
    minutes: VecDeque<(u64, Point)>,
}

fn now() -> u64 {
    fr_core::store::now_ms() / 1000
}

/// 一直量。这个系统量不了的不量。
pub fn start() {
    let run = || {
        let mut meter = Meter::default();
        let mut last = 0;
        loop {
            // 对齐到整 5 秒
            let ms = fr_core::store::now_ms();
            let step = EVERY * 1000;
            std::thread::sleep(Duration::from_millis(step - ms % step));
            let at = now() / EVERY * EVERY;
            let Some(pulse) = local::pulse() else { return };
            let point = measure(&mut meter, at, pulse);
            let fresh = at > last && at - last <= GAP;
            last = at;
            if let Some(point) = point.filter(|_| fresh) {
                PAST.locked().keep(at, point);
            }
        }
    };
    let _ = std::thread::Builder::new()
        .name("kuaid-past".into())
        .spawn(run);
}

/// 和上一次相减。头一次没有。
fn measure(meter: &mut Meter, at: u64, pulse: Pulse) -> Option<Point> {
    let cpu = meter.cpu(pulse.cpu);
    let net = (pulse.net).and_then(|(down, up)| meter.net(at as f64, down, up));
    let net = net.unwrap_or_default();
    Some(Point(cpu?, pulse.mem.used, net.down, net.up))
}

pub fn trend(span: Span) -> Trend {
    PAST.locked().trend(span, now())
}

/// 升级时交出去的。
pub fn give() -> Past {
    PAST.locked().clone()
}

/// 接过上一个程序记着的。
pub fn take(past: Past) {
    *PAST.locked() = past;
}

/// 几份的平均。
fn average<'a>(points: impl Iterator<Item = &'a Point>) -> Option<Point> {
    let (mut sum, mut count) = ([0u64; 4], 0u64);
    for Point(cpu, mem, down, up) in points {
        for (sum, one) in sum.iter_mut().zip([u64::from(*cpu), *mem, *down, *up]) {
            *sum = sum.saturating_add(one);
        }
        count += 1;
    }
    let part = |at: usize| (sum[at] + count / 2) / count;
    (count > 0).then(|| Point(part(0) as u32, part(1), part(2), part(3)))
}

/// `at`（不含）以前 `secs` 秒里的。
fn within(
    kept: &VecDeque<(u64, Point)>,
    at: u64,
    secs: u64,
) -> impl DoubleEndedIterator<Item = &Point> {
    let from = at.saturating_sub(secs);
    (kept.iter())
        .filter(move |(when, _)| (from..at).contains(when))
        .map(|(_, point)| point)
}

impl Past {
    fn keep(&mut self, at: u64, point: Point) {
        // 钟往回拨了：后来的不要了
        self.fine.retain(|(when, _)| *when < at);
        self.minutes.retain(|(when, _)| *when < at);
        // 上一分钟满了，合成一份
        let minute = at / 60 * 60;
        let made = self
            .minutes
            .back()
            .is_some_and(|(when, _)| *when + 60 >= minute);
        if !made && let Some(point) = average(within(&self.fine, minute, 60)) {
            self.minutes.push_back((minute - 60, point));
        }
        self.fine.push_back((at, point));
        self.fine.retain(|(when, _)| when + FINE > at);
        self.minutes.retain(|(when, _)| when + LONG + 60 > at);
    }

    fn trend(&self, span: Span, now: u64) -> Trend {
        let every = span.every();
        let (end, count) = (now / every * every, span.secs() / every);
        let kept = match span {
            Span::Minutes | Span::Hour => &self.fine,
            Span::Day => &self.minutes,
        };
        let mut points: Vec<Option<Point>> = (0..count)
            .rev()
            .map(|back| average(within(kept, end.saturating_sub(back * every), every)))
            .collect();
        // 偶尔晚了一点、落到后一格里的：照前一格的，不断开
        if span == Span::Minutes {
            for at in 1..points.len() {
                if points[at].is_none() && points.get(at + 1).is_none_or(Option::is_some) {
                    points[at] = points[at - 1];
                }
            }
        }
        Trend { end, every, points }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(from: u64, to: u64) -> Past {
        let mut past = Past::default();
        for at in (from..to).step_by(EVERY as usize) {
            past.keep(at, Point((at / 60 % 100) as u32, at, 10, 20));
        }
        past
    }

    #[test]
    fn 三种范围各是多少个点() {
        // 从整小时记起，两小时
        let past = filled(360_000, 367_200);
        assert_eq!(past.fine.len() as u64, FINE / EVERY);
        assert_eq!(past.minutes.len(), 119, "最后一分钟还没满");
        let five = past.trend(Span::Minutes, 367_200);
        assert_eq!((five.end, five.every, five.points.len()), (367_200, 5, 60));
        assert!(five.points.iter().all(Option::is_some));
        assert_eq!(five.points[59], Some(Point(19, 367_195, 10, 20)));
        let hour = past.trend(Span::Hour, 367_200);
        assert_eq!(hour.points.len(), 120);
        assert!(hour.points.iter().all(Option::is_some));
        let day = past.trend(Span::Day, 367_200);
        assert_eq!(day.points.len(), 288);
        // 只记了两小时，前面的没有
        assert_eq!(day.points.iter().flatten().count(), 24);
        assert!(day.points[263].is_none() && day.points[264].is_some());
        // 五分钟一个点，是这五分钟的平均
        assert_eq!(day.points[264].map(|point| point.0), Some(2));
    }

    #[test]
    fn 晚了一格的接上_睡着的那段空着() {
        let mut past = filled(0, 100);
        // 105 那一格没赶上
        past.keep(110, Point(9, 0, 0, 0));
        let five = past.trend(Span::Minutes, 115);
        let tail: Vec<Option<u32>> = (five.points[55..].iter())
            .map(|point| point.map(|point| point.0))
            .collect();
        assert_eq!(tail, [Some(1), Some(1), None, None, Some(9)]);
        past.keep(120, Point(8, 0, 0, 0));
        let five = past.trend(Span::Minutes, 125);
        let tail: Vec<Option<u32>> = (five.points[57..].iter())
            .map(|point| point.map(|point| point.0))
            .collect();
        assert_eq!(tail, [Some(9), Some(9), Some(8)]);
    }

    #[test]
    fn 太久以前的丢掉_钟拨回去也不乱() {
        let mut past = filled(0, 100);
        past.keep(FINE + 1000, Point(1, 0, 0, 0));
        assert_eq!(past.fine.len(), 1);
        past.keep(LONG + 2000, Point(1, 0, 0, 0));
        assert!(
            past.minutes
                .iter()
                .all(|(at, _)| at + LONG + 60 > LONG + 2000)
        );
        past.keep(500, Point(2, 0, 0, 0));
        assert_eq!(past.fine, [(500, Point(2, 0, 0, 0))]);
        let kept = serde_json::to_string(&past).unwrap();
        assert_eq!(serde_json::from_str::<Past>(&kept).unwrap(), past);
    }
}
