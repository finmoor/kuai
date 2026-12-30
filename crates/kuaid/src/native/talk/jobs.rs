//! 答完了、放到后台的命令还在跑，算不算在干活（[`fr_core::agent::Brief::jobs`]）。
//!
//! 照记录里列着的，每 [`LOOK`] 看一眼进程核对。这两种过 [`HOLD`] 就不算，不然一直显示在干活、不提醒有新
//! 回复：
//!
//! - 只等人来连的（开发服务器）：不会自己跑完。听着口、进程一直是那几个、几乎不用 CPU：测试、编译有时也
//!   一直听着口；
//! - 进程没了、程序也没说在跑：人在程序的界面上停掉的，记录里不写。刚跑完的，记录要晚一点才写，也要等。
//!
//! 记录里不写后台命令的（Codex）只看进程，跑了 [`YOUNG`] 以上的才算：钩子、通知的命令一下就完。
//! 命令交给后台服务跑的（OpenCode）看不到进程，照记录里没有结果的那一步。

use std::time::{Duration, Instant};

use fr_core::agent::ItemStatus;

use super::{Core, Talk};
use crate::sync::LockExt as _;
use crate::term::{Commands, Load, Procs};

/// 多久看一次进程
pub const LOOK: Duration = Duration::from_secs(3);
const YOUNG: Duration = Duration::from_secs(3);
const HOLD: Duration = Duration::from_secs(20);
/// 两次看之间，用的 CPU 时间不到一个核的这么多分之一算没在做事
const QUIET: u32 = 20;

#[derive(Default)]
pub(super) struct Jobs {
    /// 上次看的时候记录里列着的
    listed: Vec<String>,
    /// 上次看到命令在跑
    running: bool,
    /// 从什么时候起没有在做事的
    still: Option<Instant>,
    /// 上次看到听着口的那几条，和什么时候看的
    load: Option<(Load, Instant)>,
}

impl Jobs {
    /// 看了一眼：记录里列着 `listed`，进程在做 `seen`。
    fn look(&mut self, listed: Vec<String>, seen: Commands, now: Instant) {
        if listed.iter().any(|id| !self.listed.contains(id)) {
            self.still = None;
        }
        self.listed = listed;
        self.running = seen != Commands::None;
        let still = match &seen {
            Commands::None => true,
            Commands::Working => false,
            Commands::Serving(load) => (self.load.as_ref()).is_some_and(|(last, at)| {
                let used = load.cpu.saturating_sub(last.cpu);
                last.pids == load.pids && used * QUIET < now.saturating_duration_since(*at)
            }),
        };
        match still {
            true => _ = self.still.get_or_insert(now),
            false => self.still = None,
        }
        self.load = match seen {
            Commands::Serving(load) => Some((load, now)),
            _ => None,
        };
    }

    /// `listed`：记录里列着几条，记录里不写的是 None。
    fn on(&self, listed: Option<usize>, now: Instant) -> bool {
        let held = (self.still).is_none_or(|at| now.saturating_duration_since(at) < HOLD);
        held && listed.map_or(self.running, |count| count > 0)
    }
}

impl Core {
    /// 记录里列着的，`started`（程序启动）以前的不算；记录里不写的是 None。
    fn listed_jobs(&self, started: u64) -> Option<Vec<String>> {
        let jobs = self.info.background.as_ref()?.iter();
        Some(
            (jobs
                .filter(|job| job.at >= started)
                .map(|job| job.id.clone()))
            .collect(),
        )
    }
}

impl Talk {
    /// 看一眼后台的命令，隔 [`LOOK`] 调一次。
    pub fn look_jobs(&self, procs: &Procs) {
        let Some(session) = self.session.upgrade() else {
            return;
        };
        let listed = self.core().listed_jobs(self.started);
        let seen = match &listed {
            Some(jobs) if jobs.is_empty() => Commands::None,
            Some(_) => session.commands_doing(procs, Duration::ZERO),
            None => session.commands_doing(procs, YOUNG),
        };
        let mut core = self.core.locked();
        // 进程里没看到：Claude Code 登记着有命令在跑、可能是后台服务替它跑的，照记录
        let elsewhere = core.registered == "shell" || !self.program.term.service.is_empty();
        let trust = seen == Commands::None
            && listed.as_ref().is_some_and(|jobs| !jobs.is_empty())
            && (elsewhere || self.wrapped.is_some());
        let seen = if trust { Commands::Working } else { seen };
        (core.jobs).look(listed.unwrap_or_default(), seen, Instant::now());
    }

    /// 答完了也还有命令在后台跑。
    pub(super) fn jobs_on(&self, core: &Core) -> bool {
        let listed = core.listed_jobs(self.started);
        if listed.is_none() && !self.program.term.service.is_empty() {
            return (core.state.items.iter())
                .any(|item| item.status == ItemStatus::Running && item.at >= self.started);
        }
        core.jobs.on(listed.map(|jobs| jobs.len()), Instant::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 听着口的：有这几个进程，一共用了这么多毫秒 CPU。
    fn serving(pids: &[u32], cpu: u64) -> Commands {
        Commands::Serving(Load {
            pids: pids.iter().copied().collect(),
            cpu: Duration::from_millis(cpu),
        })
    }

    #[test]
    fn 在跑的算_只等人来连的和停掉的过一阵不算() {
        let start = Instant::now();
        let at = |secs: u64| start + Duration::from_secs(secs);
        let ids = |list: &[&str]| -> Vec<String> { list.iter().map(|id| id.to_string()).collect() };
        let mut jobs = Jobs::default();
        assert!(!jobs.on(Some(0), at(0)));
        assert!(jobs.on(Some(1), at(0)), "还没看过进程，照记录");
        jobs.look(ids(&["a"]), Commands::Working, at(0));
        assert!(jobs.on(Some(1), at(3600)));

        // 测试一直听着口：在用 CPU、进程在换，都是在做事
        for n in 0..20 {
            let seen = match n < 10 {
                true => serving(&[1, 2], n * 1000),
                false => serving(&[1, n as u32], 10_000),
            };
            jobs.look(ids(&["a"]), seen, at(4000 + n * 3));
        }
        assert!(jobs.on(Some(1), at(4060)));
        // 开发服务器：头一眼还不知道忙不忙，从第二眼算起
        for n in 0..3 {
            jobs.look(
                ids(&["a"]),
                serving(&[1, 2], 9000 + n * 20),
                at(5000 + n * 3),
            );
        }
        assert!(jobs.on(Some(1), at(5022)));
        assert!(!jobs.on(Some(1), at(5023)));

        // 又起了一条；停掉了，记录里没写
        jobs.look(ids(&["a", "b"]), Commands::Working, at(6000));
        assert!(jobs.on(Some(2), at(6000)));
        jobs.look(ids(&["a", "b"]), Commands::None, at(6003));
        assert!(jobs.on(Some(2), at(6022)));
        assert!(!jobs.on(Some(2), at(6023)));
        // 再起一条，还没看到它的进程：照记录
        jobs.look(ids(&["a", "b", "c"]), Commands::None, at(6030));
        assert!(jobs.on(Some(3), at(6030)));
    }

    #[test]
    fn 记录里不写的只看进程() {
        let start = Instant::now();
        let at = |secs: u64| start + Duration::from_secs(secs);
        let mut jobs = Jobs::default();
        assert!(!jobs.on(None, at(0)), "还没看过");
        jobs.look(Vec::new(), Commands::Working, at(0));
        assert!(jobs.on(None, at(3)));
        jobs.look(Vec::new(), Commands::None, at(3));
        assert!(!jobs.on(None, at(3)), "跑完了马上不算");
    }
}
