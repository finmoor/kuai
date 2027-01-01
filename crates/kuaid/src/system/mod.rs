//! 主机信息（[`SystemInfo`]）：这台电脑自己的由 [`watch`] 量，名单里各台主机的由 [`hosts`] 去问。
//! 经 ssh 量别的主机（[`crate::sshx::load`]）读的是同样的几份文件，解析也在这里（[`text`]）。
//!
//! 有人看着才量：一个请求一个线程，取消就停。走势除外，常驻进程一直记着（[`past`]）。各个进程和端口是哪个会话的
//! 在 [`uses`]。

pub mod gpu;
pub mod hosts;
#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod local;
#[cfg(windows)]
#[path = "windows.rs"]
mod local;
#[cfg(windows)]
pub use local::desktop_port;
pub mod past;
/// 开机多久了。读不出的当作早就开了。
pub use local::uptime;
#[cfg_attr(windows, allow(dead_code))]
pub mod text;
pub mod uses;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use fr_core::system::{Net, Process, SystemInfo, Usage};

/// 隔多久一份
const EVERY: Duration = Duration::from_secs(2);
/// 只要那几样的隔多久一份：左栏那一行一直开着
const EVERY_BRIEF: Duration = Duration::from_secs(5);
/// 开始以后隔这么久报头一份：占用率、网速要两次相减
const FIRST: Duration = Duration::from_millis(400);
/// 占 CPU、内存最多的各报这么多个
const TOP: usize = 5;

/// 量这台电脑，隔一会儿报一份，直到 `stopped`。`brief`：只要 CPU、内存、磁盘。返回这个系统量不量得了。
pub fn watch(brief: bool, stopped: &dyn Fn() -> bool, each: &mut dyn FnMut(SystemInfo)) -> bool {
    let Some(mut machine) = local::Machine::new(brief) else {
        return false;
    };
    // 先量一遍垫底：报出去的每一份都是全的，界面不用先画没有占用率的
    machine.sample();
    let mut wait = FIRST;
    while !rest(wait, stopped) {
        each(SystemInfo {
            clock: Some(crate::clock::now().clock),
            ..machine.sample()
        });
        wait = if brief { EVERY_BRIEF } else { EVERY };
    }
    true
}

/// 歇 `wait` 这么久，途中 `stopped` 了马上返回 true。
fn rest(wait: Duration, stopped: &dyn Fn() -> bool) -> bool {
    let until = Instant::now() + wait;
    loop {
        if stopped() {
            return true;
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        std::thread::sleep(left.min(Duration::from_millis(100)));
    }
}

/// 要两次相减的那几样：上一次读到的记在这里。时间的单位随读的一方，前后一致就行。
#[derive(Default)]
struct Meter {
    /// CPU 忙的、闲的，各核相加
    cpu: Option<(u64, u64)>,
    /// 上一次到这一次之间各核一共走了多少
    span: u64,
    /// 什么时候（秒）、收了多少、发了多少
    net: Option<(f64, u64, u64)>,
    /// 各个进程用掉的 CPU 时间，按编号和启动时刻记（编号会重用）
    procs: Option<HashMap<(u32, u64), u64>>,
}

/// 一次读到的：CPU 忙的、闲的，和各个进程。
pub struct Scan {
    cpu: Option<(u64, u64)>,
    mem: Usage,
    procs: Vec<Proc>,
}

/// 一个进程读到的样子。
pub struct Proc {
    pid: u32,
    name: String,
    /// 启动的时刻
    start: u64,
    /// 一共用掉的 CPU 时间
    used: u64,
    /// 占的内存（字节）
    mem: u64,
}

impl Meter {
    /// 占用百分之几。头一次没有。
    fn cpu(&mut self, now: Option<(u64, u64)>) -> Option<u32> {
        let last = self.cpu;
        self.cpu = now.or(last);
        self.span = 0;
        let ((busy0, idle0), (busy, idle)) = (last?, now?);
        let (busy, idle) = (busy.saturating_sub(busy0), idle.saturating_sub(idle0));
        self.span = busy + idle;
        (self.span > 0).then(|| (busy * 100 / self.span) as u32)
    }

    /// 网速。头一次没有，计数变小了（网卡重置）也没有。
    fn net(&mut self, at: f64, down: u64, up: u64) -> Option<Net> {
        let (at0, down0, up0) = self.net.replace((at, down, up))?;
        let secs = at - at0;
        let rate = |now: u64, then: u64| Some((now.checked_sub(then)? as f64 / secs) as u64);
        (secs > 0.).then_some(())?;
        Some(Net {
            down: rate(down, down0)?,
            up: rate(up, up0)?,
        })
    }

    /// 各个进程占整机的百分之几，一位小数。头一次没有。要在 [`Self::cpu`] 之后。
    fn shares(&mut self, procs: &[Proc]) -> Vec<Option<f64>> {
        let used = |one: &Proc| ((one.pid, one.start), one.used);
        let last = self.procs.replace(procs.iter().map(used).collect());
        let span = self.span as f64;
        (procs.iter())
            .map(|one| {
                (last.as_ref()).filter(|_| span > 0.).map(|last| {
                    // 上一次还没有的是这段时间里新起的
                    let before = last.get(&(one.pid, one.start)).copied().unwrap_or(0);
                    let share = one.used.saturating_sub(before) as f64 / span * 100.;
                    (share.min(100.) * 10.).round() / 10.
                })
            })
            .collect()
    }

    /// 占 CPU、内存最多的各 [`TOP`] 个，合成一份。要在 [`Self::cpu`] 之后。
    fn top(&mut self, procs: Vec<Proc>) -> Vec<Process> {
        let shares = self.shares(&procs);
        let mut all: Vec<Process> = (procs.into_iter().zip(shares))
            .map(|(one, cpu)| Process {
                pid: one.pid,
                name: one.name,
                cpu,
                mem: one.mem,
            })
            .collect();
        let cpu = |one: &Process| one.cpu.unwrap_or(0.);
        all.sort_by(|a, b| cpu(b).total_cmp(&cpu(a)).then(b.mem.cmp(&a.mem)));
        let mut by_mem: Vec<(u32, u64)> = all.iter().map(|one| (one.pid, one.mem)).collect();
        by_mem.sort_by_key(|(_, mem)| std::cmp::Reverse(*mem));
        by_mem.truncate(TOP);
        let mut at = 0;
        all.retain(|one| {
            at += 1;
            (at <= TOP && cpu(one) > 0.) || by_mem.iter().any(|(pid, _)| *pid == one.pid)
        });
        all
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod local {
    use fr_core::system::SystemInfo;

    /// 别的系统量不了
    pub struct Machine;

    impl Machine {
        pub fn new(_brief: bool) -> Option<Machine> {
            None
        }

        pub fn sample(&mut self) -> SystemInfo {
            SystemInfo::default()
        }
    }

    pub fn pulse() -> Option<super::past::Pulse> {
        None
    }

    pub fn scan() -> Option<super::Scan> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 占用率_网速_进程都是两次相减() {
        let mut meter = Meter::default();
        assert_eq!(meter.cpu(Some((100, 900))), None);
        assert_eq!(meter.cpu(Some((130, 1170))), Some(10));
        // 有一次没读到：那次没有，下一次接着上一次读到的算
        assert_eq!(meter.cpu(None), None);
        assert_eq!(meter.cpu(Some((190, 1210))), Some(60));

        assert_eq!(meter.net(10., 1000, 500), None);
        let net = Net { down: 500, up: 0 };
        assert_eq!(meter.net(12., 2000, 500), Some(net));
        assert_eq!(meter.net(14., 10, 500), None);
        assert_eq!(meter.net(14., 20, 500), None);
    }

    #[test]
    fn 占用最多的_cpu_内存各五个() {
        let procs = |busy: u64| -> Vec<Proc> {
            (1..=20)
                .map(|pid| Proc {
                    pid,
                    name: format!("p{pid}"),
                    start: 0,
                    // 编号小的占 CPU，编号大的占内存
                    used: if pid <= 7 {
                        busy * u64::from(8 - pid)
                    } else {
                        0
                    },
                    mem: u64::from(pid),
                })
                .collect()
        };
        let mut meter = Meter::default();
        meter.cpu(Some((0, 0)));
        let first = meter.top(procs(0));
        assert_eq!(first.len(), 5, "头一次只有占内存的");
        assert!(first.iter().all(|one| one.cpu.is_none()));
        meter.cpu(Some((100, 900)));
        let second = meter.top(procs(1));
        let pids: Vec<u32> = second.iter().map(|one| one.pid).collect();
        assert_eq!(pids, [1, 2, 3, 4, 5, 20, 19, 18, 17, 16]);
        assert_eq!(second[0].cpu, Some(0.7));
    }

    /// 真的量这台电脑一次。
    #[test]
    #[cfg(any(windows, target_os = "linux"))]
    fn 量得出这台电脑() {
        let mut seen: Vec<SystemInfo> = Vec::new();
        let count = std::cell::Cell::new(0);
        let supported = watch(false, &|| count.get() == 1, &mut |info| {
            count.set(count.get() + 1);
            seen.push(info);
        });
        assert!(supported);
        assert_eq!(seen.len(), 1);
        // 头一份就是全的
        let first = &seen[0];
        assert!(!first.os.is_empty() && !first.kernel.is_empty() && !first.arch.is_empty());
        assert!(!first.host.is_empty() && first.uptime > 0);
        assert!(first.cpu.cores > 0);
        assert!(first.cpu.percent.is_some_and(|percent| percent <= 100));
        assert!(first.mem.used > 0 && first.mem.used < first.mem.total);
        assert!(!first.disks.is_empty());
        for disk in &first.disks {
            assert!(
                disk.total > 0 && disk.used + disk.free <= disk.total,
                "{disk:?}"
            );
        }
        assert!(first.net.is_some());
        assert!(!first.top.is_empty() && first.top.len() <= 2 * TOP);
        assert!(
            (first.top.iter()).all(|one| one.pid > 0 && !one.name.is_empty() && one.cpu.is_some())
        );

        let mut brief: Vec<SystemInfo> = Vec::new();
        let done = std::cell::Cell::new(false);
        watch(true, &|| done.get(), &mut |info| {
            done.set(true);
            brief.push(info);
        });
        let brief = &brief[0];
        assert!(brief.mem.total > 0 && !brief.disks.is_empty() && brief.cpu.cores > 0);
        assert!(brief.os.is_empty() && brief.top.is_empty() && brief.uptime == 0);
        assert!(brief.swap.is_none() && brief.load.is_none());
    }
}
