//! 答完了、放到后台的命令还在跑，算不算在干活（[`fr_core::agent::Brief::jobs`]）。
//!
//! 照记录里列着的，每 [`LOOK`] 核对一次。程序往终端报的状态连后台的也算在内的
//! （[`fr_core::program::Term::tells_all`]），它报停下了就不算；别的看进程，这两种过 [`HOLD`] 就不算，不然一直
//! 显示在干活、不提醒有新回复：
//!
//! - 只等人来连的（开发服务器）：不会自己跑完。听着口、进程一直是那几个、几乎不用 CPU：测试、编译有时也
//!   一直听着口；
//! - 进程没了、程序也没说在跑：人在程序的界面上停掉的，记录里不写。刚跑完的，记录要晚一点才写，也要等。
//!
//! 记录里不写后台命令的（Codex）只看进程，跑了 [`YOUNG`] 以上的才算：钩子、通知的命令一下就完。
//! 命令交给后台服务跑的（OpenCode）看不到进程，照记录里没有结果的那一步。

use std::time::{Duration, Instant};

use fr_core::agent::ItemStatus;
use fr_core::protocol::HookState;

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
    /// 程序自己报的是都停了
    over: bool,
}

impl Jobs {
    /// 看了一眼：记录里列着 `listed`，进程在做 `seen`；`over`：程序自己报的是都停了。
    fn look(&mut self, listed: Vec<String>, seen: Commands, over: bool, now: Instant) {
        if listed.iter().any(|id| !self.listed.contains(id)) {
            self.still = None;
        }
        self.listed = listed;
        self.over = over;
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

    /// `listed`：记录里列着的，记录里不写的是 None。
    fn on(&self, listed: Option<&[String]>, now: Instant) -> bool {
        // 刚列上、还没核对过的，照记录
        if (listed.into_iter().flatten()).any(|id| !self.listed.contains(id)) {
            return true;
        }
        let held = (self.still).is_none_or(|at| now.saturating_duration_since(at) < HOLD);
        !self.over && held && listed.map_or(self.running, |listed| !listed.is_empty())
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
    /// 程序自己报的是都停了，子代理、后台的命令也没有在跑的。报的不算上后台的、没报的是假。
    pub(super) fn rests(&self) -> bool {
        let reports = || self.session.upgrade()?.reports();
        self.program.term.tells_all && matches!(reports(), Some(HookState::Ready | HookState::Done))
    }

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
        (core.jobs).look(
            listed.unwrap_or_default(),
            seen,
            self.rests(),
            Instant::now(),
        );
    }

    /// 答完了也还有命令在后台跑。
    pub(super) fn jobs_on(&self, core: &Core) -> bool {
        let listed = core.listed_jobs(self.started);
        if listed.is_none() && !self.program.term.service.is_empty() {
            return (core.state.items.iter())
                .any(|item| item.status == ItemStatus::Running && item.at >= self.started);
        }
        core.jobs.on(listed.as_deref(), Instant::now())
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

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|id| id.to_string()).collect()
    }

    #[test]
    fn 在跑的算_只等人来连的和停掉的过一阵不算() {
        let start = Instant::now();
        let at = |secs: u64| start + Duration::from_secs(secs);
        let on = |jobs: &Jobs, list: &[&str], secs| jobs.on(Some(&ids(list)), at(secs));
        let mut jobs = Jobs::default();
        assert!(!on(&jobs, &[], 0));
        assert!(on(&jobs, &["a"], 0), "还没看过进程，照记录");
        jobs.look(ids(&["a"]), Commands::Working, false, at(0));
        assert!(on(&jobs, &["a"], 3600));

        // 测试一直听着口：在用 CPU、进程在换，都是在做事
        for n in 0..20 {
            let seen = match n < 10 {
                true => serving(&[1, 2], n * 1000),
                false => serving(&[1, n as u32], 10_000),
            };
            jobs.look(ids(&["a"]), seen, false, at(4000 + n * 3));
        }
        assert!(on(&jobs, &["a"], 4060));
        // 开发服务器：头一眼还不知道忙不忙，从第二眼算起
        for n in 0..3 {
            let seen = serving(&[1, 2], 9000 + n * 20);
            jobs.look(ids(&["a"]), seen, false, at(5000 + n * 3));
        }
        assert!(on(&jobs, &["a"], 5022));
        assert!(!on(&jobs, &["a"], 5023));

        // 又起了一条：还没看到它的进程，照记录。停掉了，记录里没写
        assert!(on(&jobs, &["a", "b"], 5990));
        jobs.look(ids(&["a", "b"]), Commands::Working, false, at(6000));
        assert!(on(&jobs, &["a", "b"], 6000));
        jobs.look(ids(&["a", "b"]), Commands::None, false, at(6003));
        assert!(on(&jobs, &["a", "b"], 6022));
        assert!(!on(&jobs, &["a", "b"], 6023));
        jobs.look(ids(&["a", "b", "c"]), Commands::None, false, at(6030));
        assert!(on(&jobs, &["a", "b", "c"], 6030));
    }

    #[test]
    fn 程序自己报停了的马上不算_进程还在也一样() {
        let now = Instant::now();
        let mut jobs = Jobs::default();
        jobs.look(ids(&["a"]), Commands::Working, false, now);
        assert!(jobs.on(Some(&ids(&["a"])), now));
        jobs.look(ids(&["a"]), Commands::Working, true, now);
        assert!(!jobs.on(Some(&ids(&["a"])), now));
        // 接着又起了一条，它还没来得及报
        assert!(jobs.on(Some(&ids(&["a", "b"])), now));
    }

    #[test]
    fn 记录里不写的只看进程() {
        let start = Instant::now();
        let at = |secs: u64| start + Duration::from_secs(secs);
        let mut jobs = Jobs::default();
        assert!(!jobs.on(None, at(0)), "还没看过");
        jobs.look(Vec::new(), Commands::Working, false, at(0));
        assert!(jobs.on(None, at(3)));
        jobs.look(Vec::new(), Commands::None, false, at(3));
        assert!(!jobs.on(None, at(3)), "跑完了马上不算");
    }
}
