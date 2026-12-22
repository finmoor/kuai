//! 时刻：要和别的时刻比先后的（最近一次干活、最近一次看过）都用它，不用 `Instant`、系统时间。
//!
//! - `Instant` 在 Windows 上从开机算起、网页里从打开页面算起，减不到更早：早上开机后连上主机，昨晚做完、
//!   没人看过的会话会当成没干过活，不提示。
//! - `Instant` 在 Linux、安卓上休眠时不走：手机锁着屏时做完的，会比锁屏前看的还早，当成看过了。
//! - 系统时间会被改；和单调钟混着比，开几天就差出几秒，做完就看过的又成了没看过。
//!
//! 所以在这个程序里量的按单调钟（休眠也走）比，同时记下那一刻的系统时间，存盘用它；读回来的是上一个
//! 进程里的事，比这个进程里的都早，互相之间按系统时间比。

use std::ops::{Add, Sub};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::store::now_ms;

/// 先后照两项依次比：没有单调钟的（从盘上读回来的）在前。存盘是 1970 年以来的毫秒数。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(from = "u64", into = "u64")]
pub struct Moment {
    /// 单调钟上的毫秒，可以早于开机、早于打开网页
    clock: Option<i64>,
    /// 那一刻的系统时间：1970 年以来的毫秒
    unix: i64,
}

impl Moment {
    pub fn now() -> Moment {
        Moment {
            clock: Some(clock()),
            unix: signed(now_ms()),
        }
    }

    /// 存着的（[`Self::unix_ms`]）读回来。
    pub fn from_unix_ms(ms: u64) -> Moment {
        Moment {
            clock: None,
            unix: signed(ms),
        }
    }

    /// 那一刻的系统时间，1970 年以来的毫秒：存盘、和别处的系统时间比用。
    pub fn unix_ms(self) -> u64 {
        self.unix.max(0) as u64
    }

    /// 从 `earlier` 到这个时刻多久（`earlier` 反而更晚的是 0）。
    pub fn since(self, earlier: Moment) -> Duration {
        let ms = match (self.clock, earlier.clock) {
            (Some(now), Some(then)) => now.saturating_sub(then),
            _ => self.unix.saturating_sub(earlier.unix),
        };
        Duration::from_millis(ms.max(0) as u64)
    }

    /// 从这个时刻到现在多久。
    pub fn elapsed(self) -> Duration {
        Moment::now().since(self)
    }

    fn shifted(self, ms: i64) -> Moment {
        Moment {
            clock: self.clock.map(|at| at.saturating_add(ms)),
            unix: self.unix.saturating_add(ms),
        }
    }
}

impl From<u64> for Moment {
    fn from(ms: u64) -> Moment {
        Moment::from_unix_ms(ms)
    }
}

impl From<Moment> for u64 {
    fn from(at: Moment) -> u64 {
        at.unix_ms()
    }
}

impl Add<Duration> for Moment {
    type Output = Moment;

    fn add(self, later: Duration) -> Moment {
        self.shifted(millis(later))
    }
}

impl Sub<Duration> for Moment {
    type Output = Moment;

    fn sub(self, ago: Duration) -> Moment {
        self.shifted(-millis(ago))
    }
}

fn signed(ms: u64) -> i64 {
    i64::try_from(ms).unwrap_or(i64::MAX)
}

fn millis(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

/// 单调钟上的毫秒，电脑、手机休眠的时间也算。
#[cfg(unix)]
fn clock() -> i64 {
    // Linux、安卓的 CLOCK_MONOTONIC 休眠时不走，要用 CLOCK_BOOTTIME；macOS 的照走
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const CLOCK: libc::clockid_t = libc::CLOCK_BOOTTIME;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    const CLOCK: libc::clockid_t = libc::CLOCK_MONOTONIC;
    let mut at = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: 往这个结构里填，它在调用期间一直在
    let read = |clock, at: &mut libc::timespec| unsafe { libc::clock_gettime(clock, at) } == 0;
    // 有的沙箱、模拟的内核没有 CLOCK_BOOTTIME
    if !read(CLOCK, &mut at) {
        read(libc::CLOCK_MONOTONIC, &mut at);
    }
    millis(Duration::new(at.tv_sec as u64, at.tv_nsec as u32))
}

/// Windows 的 `Instant`（QueryPerformanceCounter）休眠时也走。
#[cfg(windows)]
fn clock() -> i64 {
    use std::sync::OnceLock;
    use std::time::Instant;

    static START: OnceLock<Instant> = OnceLock::new();
    millis(START.get_or_init(Instant::now).elapsed())
}

/// 网页里没有休眠时一定走的单调钟（`performance.now()` 看浏览器和系统），用系统时间。
#[cfg(not(any(unix, windows)))]
fn clock() -> i64 {
    signed(now_ms())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 比开机还早的时刻照样能比先后() {
        let now = Moment::now();
        let year = Duration::from_secs(365 * 24 * 3600);
        let old = now - 30 * year;
        let older = old - Duration::from_millis(1);
        assert!(older < old && old < now);
        assert_eq!(now.since(old), 30 * year);
        assert_eq!(old.since(now), Duration::ZERO, "反过来是 0");
        assert_eq!(old + 30 * year, now);
        assert!(old.elapsed() >= 30 * year);
        // 存盘的是那一刻的系统时间
        assert_eq!(now.unix_ms() - old.unix_ms(), 30 * year.as_millis() as u64);
    }

    #[test]
    fn 读回来的按系统时间比_都比这个进程里的早() {
        let now = Moment::now();
        let loaded = |ago: u64| Moment::from_unix_ms(now.unix_ms() - ago);
        assert!(loaded(1_001) < loaded(1_000));
        assert_eq!(loaded(1_000).unix_ms(), now.unix_ms() - 1_000);
        assert_eq!(now.since(loaded(1_000)), Duration::from_secs(1));
        // 存的时候系统时间快了一小时：还是上一个进程里的事
        let ahead = Moment::from_unix_ms(now.unix_ms() + 3_600_000);
        assert!(ahead < now && ahead < now - Duration::from_secs(60));
        assert_eq!(now.since(ahead), Duration::ZERO);
        // 存盘、读回来
        let text = serde_json::to_string(&now).unwrap();
        assert_eq!(text, now.unix_ms().to_string());
        assert_eq!(serde_json::from_str::<Moment>(&text).unwrap(), loaded(0));
    }

    #[test]
    fn 系统时间往回改了_先后和间隔不变() {
        let work = Moment::now();
        // 做完一秒以后看的，这一秒里系统时间往回改了一小时
        let seen = Moment {
            clock: work.clock.map(|at| at + 1_000),
            unix: work.unix - 3_600_000,
        };
        assert!(seen > work);
        assert_eq!(seen.since(work), Duration::from_secs(1));
    }

    #[test]
    fn 时刻往前走() {
        let start = Moment::now();
        std::thread::sleep(Duration::from_millis(30));
        let gone = start.elapsed();
        assert!(Moment::now() > start);
        assert!((25..5_000).contains(&(gone.as_millis() as u64)), "{gone:?}");
    }
}
