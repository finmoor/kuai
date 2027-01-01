//! 终端里的程序起的、跑到终端作业外面的程序（只有 Windows 上有）。
//!
//! 终端的作业许可脱离（[`crate::term::shared::TOGETHER`]），Git Bash（MSYS2）看到许可，就让它起的每个
//! Windows 程序、每个 MSYS 程序都脱离。AI 跑命令多半经过它：后台命令、`nohup … &` 都在作业外面，终端
//! 关了、休眠了照样跑，没有人管。许可收不回来：没有它，明说要脱离的程序起不来，在终端里起的开发版
//! kuaid 也活不下来。所以结束终端时另外把它们找出来，一起结束。
//!
//! 有一样对上就是这个终端的：
//!
//! - 环境里带着它的标记（[`MARK`]）：开终端时放进去，一路传下去。MSYS 程序起 MSYS 程序时不传，靠下面两样；
//! - 连着的控制台是它里面的程序开的；
//! - 起它的是它里面的。
//!
//! 在终端里起的另一个 kuaid 和它开的终端不算：它们归那个 kuaid 管。
//!
//! 找到的里面，这几种留下，连同它们起的：
//!
//! - 自己脱离了终端的后台服务：起的时候就不要控制台（adb、sccache、OpenCode 的 `serve --service`），和
//!   MSYS 里各终端共用的（[`SHARED`]）。Linux 上这类自成一个会话（`setsid`），也留着；
//! - 有窗口的：看得见，用户自己会关。不开窗口的浏览器（`--headless`）不算；
//! - 别的会话正连着的（`shared::in_use`）。

use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::Duration;

use super::whose::Marks;
use super::{
    ANCESTRY, Behind, HELPER_GRACE, MARK, Procs, SHARED, headless, plain, process_args, win,
};
use crate::sync::LockExt as _;

/// 终端的标记：它的托管进程（就是调用的这个）的进程号和启动时刻。
pub fn new_mark() -> String {
    let me = std::process::id();
    format!("{me}-{:x}", win::created(me).unwrap_or_default())
}

/// 认的时候要看的一个进程。
#[derive(Clone, Debug)]
struct Look {
    pid: u32,
    /// 起它的；那个早退了的，号还在
    ppid: u32,
    /// 什么时候启动的；打不开是 None
    born: Option<u64>,
    /// 连着的控制台由哪个进程开着（conhost）
    console: Option<u32>,
    /// 常驻进程、终端托管进程：它下面的归它管
    kuaid: bool,
}

/// 哪个终端。
#[derive(Clone, Debug)]
struct Place {
    /// 托管进程
    host: u32,
    shell: u32,
    /// shell 什么时候启动的：比它早的不会是它里面的
    since: u64,
    mark: String,
}

fn looks(procs: &Procs, since: u64) -> Vec<Look> {
    let me = crate::exe().ok();
    let me = me.as_ref().and_then(|exe| exe.file_name()?.to_str());
    let apart = |pid: u32| {
        let args = process_args(pid);
        (args.iter()).any(|arg| matches!(&arg[..], "--daemon" | "--pty-host"))
    };
    (procs.all.iter())
        .map(|one| {
            let born = win::created(one.pid);
            let young = born.is_some_and(|at| at >= since);
            Look {
                pid: one.pid,
                ppid: one.ppid,
                born,
                console: young.then(|| win::console_host(one.pid)).flatten(),
                kuaid: me.is_some_and(|me| one.name.eq_ignore_ascii_case(me)) && apart(one.pid),
            }
        })
        .collect()
}

/// 进程表，按号找。
struct Table<'a>(HashMap<u32, &'a Look>);

impl<'a> Table<'a> {
    fn new(all: &'a [Look]) -> Self {
        Table(all.iter().map(|one| (one.pid, one)).collect())
    }

    /// 起它的，还在的。比它晚启动的是后来用了这个号的，不是。
    fn up(&self, one: &Look) -> Option<&'a Look> {
        let up = *self.0.get(&one.ppid)?;
        let later = (up.born.zip(one.born)).is_some_and(|(up, at)| up > at);
        (up.pid != one.pid && !later).then_some(up)
    }
}

/// `at` 这个终端里的所有进程，shell、作业里的（`inside`）也在内。`before` 是前面认出来过的（进程号、启动
/// 时刻）：线索断了也还算；它们退了，起的、连着的照样认。`marked` 读进程的环境看带没带标记，只对别的办法
/// 定不了的问：读别的程序的内存越少越好。`msys` 说进程是不是 MSYS 程序。
fn ours(
    all: &[Look],
    at: &Place,
    inside: &[u32],
    before: &HashMap<u32, u64>,
    marked: impl Fn(u32) -> bool,
    msys: impl Fn(u32) -> bool,
) -> HashSet<u32> {
    let table = Table::new(all);
    let elsewhere = |one: &Look| {
        let mut one = one;
        for _ in 0..2 * ANCESTRY {
            if one.pid == at.shell || one.pid == at.host {
                return false;
            }
            if one.kuaid {
                return true;
            }
            match table.up(one) {
                Some(up) => one = up,
                None => return false,
            }
        }
        false
    };
    // 托管进程起的除了 shell 就是伪控制台：连着它的是终端里的，它自己不是
    let own: HashSet<u32> = (all.iter())
        .filter(|one| one.pid != at.shell && table.up(one).is_some_and(|up| up.pid == at.host))
        .map(|one| one.pid)
        .collect();
    let near: Vec<&Look> = (all.iter())
        .filter(|one| one.pid != at.host && !own.contains(&one.pid))
        .filter(|one| one.born.is_some_and(|born| born >= at.since) && !elsewhere(one))
        .collect();
    let mut found: HashSet<u32> = (near.iter())
        .filter(|one| {
            let known = before.get(&one.pid).is_some_and(|at| one.born == Some(*at));
            known || one.pid == at.shell || inside.contains(&one.pid)
        })
        .map(|one| one.pid)
        .collect();
    // 认出来过、已经没了的控制台：连着它的号还写着它
    let gone = |pid: &u32| before.contains_key(pid) && !table.0.contains_key(pid);
    let mut asked = HashSet::new();
    loop {
        let linked = |one: &Look| {
            let console = (one.console.as_ref())
                .is_some_and(|by| found.contains(by) || own.contains(by) || gone(by));
            console
                || match table.up(one) {
                    Some(up) => found.contains(&up.pid),
                    None => (before.get(&one.ppid).zip(one.born.as_ref()))
                        .is_some_and(|(up, born)| up <= born),
                }
        };
        let left = || near.iter().filter(|one| !found.contains(&one.pid));
        let mut more: Vec<u32> = left()
            .filter(|one| linked(one))
            .map(|one| one.pid)
            .collect();
        let known = asked.len();
        if more.is_empty() {
            for one in left() {
                // 起它的还在的照起它的算，除非那是个不传标记的
                let ask = (table.up(one)).is_none_or(|up| asked.contains(&up.pid) && msys(up.pid));
                if ask && asked.insert(one.pid) && marked(one.pid) {
                    more.push(one.pid);
                }
            }
        }
        if more.is_empty() && asked.len() == known {
            return found;
        }
        found.extend(more);
    }
}

/// `among` 里的 `roots` 和它们起的。
fn below(all: &[Look], among: &HashSet<u32>, roots: impl IntoIterator<Item = u32>) -> HashSet<u32> {
    let table = Table::new(all);
    let mut found: HashSet<u32> = (roots.into_iter())
        .filter(|pid| among.contains(pid))
        .collect();
    loop {
        let more: Vec<u32> = (all.iter())
            .filter(|one| among.contains(&one.pid) && !found.contains(&one.pid))
            .filter(|one| table.up(one).is_some_and(|up| found.contains(&up.pid)))
            .map(|one| one.pid)
            .collect();
        if more.is_empty() {
            return found;
        }
        found.extend(more);
    }
}

/// 开着控制台的那个进程，不是谁起的程序。
fn console_host(name: &str) -> bool {
    matches!(name, "conhost" | "openconsole")
}

/// `found` 里结束终端时留下的，见模块说明。
fn stays(procs: &Procs, all: &[Look], found: &HashSet<u32>) -> HashSet<u32> {
    let windows = win::with_windows();
    let settled = |pid: u32| {
        let name = procs.name(pid);
        if console_host(&name) {
            return false;
        }
        if SHARED.contains(&&name[..]) || windows.contains(&pid) {
            return true;
        }
        match win::console(pid) {
            // 不要控制台的。shell 不算：AI 起它来跑命令时常常不给控制台，里面的是命令，不是服务
            Some(false) => !super::shell_name(&name) && !win::msys(pid),
            Some(true) => false,
            None => win::windowed(pid) && !headless(&process_args(pid)),
        }
    };
    below(
        all,
        found,
        found.iter().copied().filter(|pid| settled(*pid)),
    )
}

/// 一个终端跑到外面的程序：结束终端时托管进程用。
pub struct Escaped {
    at: Place,
    /// 认出来过的，见 [`ours`]
    before: HashMap<u32, u64>,
}

impl Escaped {
    /// `shell` 刚由这个托管进程启动，环境里带着 `mark`。
    pub fn new(shell: u32, mark: String) -> Escaped {
        let at = Place {
            host: std::process::id(),
            shell,
            since: win::created(shell).unwrap_or(u64::MAX),
            mark,
        };
        Escaped {
            at,
            before: HashMap::new(),
        }
    }

    /// 现在有哪些，记下来。`inside` 是作业里的。关伪控制台、结束作业之前都要看一遍：起它们的、它们连着的
    /// 控制台一没了，有的就认不出来了。
    pub fn look(&mut self, inside: &[u32]) -> Vec<u32> {
        let (_, found) = self.find(&Procs::take(), inside);
        found.into_iter().collect()
    }

    fn find(&mut self, procs: &Procs, inside: &[u32]) -> (Vec<Look>, HashSet<u32>) {
        let all = looks(procs, self.at.since);
        let marked = |pid: u32| procs.mark(pid).as_deref() == Some(&self.at.mark[..]);
        let found = ours(&all, &self.at, inside, &self.before, marked, win::msys);
        let known = all.iter().filter(|one| found.contains(&one.pid));
        (self.before).extend(known.filter_map(|one| Some((one.pid, one.born?))));
        (all, found)
    }

    /// 结束它们，`keep` 和 `keep` 起的除外。作业里的已经结束了。
    pub fn end(&mut self, keep: &[u32]) {
        // 结束的当口可能又起了新的：看到没有可结束的为止
        for _ in 0..50 {
            let procs = Procs::take();
            let (all, found) = self.find(&procs, &[]);
            let mut stay = stays(&procs, &all, &found);
            stay.extend(below(&all, &found, keep.iter().copied()));
            let ended = (all.iter())
                .filter(|one| found.contains(&one.pid) && !stay.contains(&one.pid))
                .filter(|one| one.born.is_some_and(|born| win::end(one.pid, born)))
                .count();
            if ended == 0 {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// `shell` 是哪个终端。没有标记的（以前的版本开的）是 None。
fn place(procs: &Procs, shell: u32) -> Option<Place> {
    let (mark, since) = procs.mark(shell).zip(win::created(shell))?;
    let host = mark.split_once('-')?.0.parse().ok()?;
    Some(Place {
        host,
        shell,
        since,
        mark,
    })
}

/// 见 [`super::whose::owners`]。
pub fn owners(procs: &Procs, shells: &[u32], marks: &mut Marks) -> HashMap<u32, u32> {
    for ((pid, born), mark) in marks.drain() {
        if win::created(pid) == Some(born) {
            procs.marks.locked().insert(pid, mark);
        }
    }
    let places: Vec<Result<Place, u32>> = (shells.iter())
        .map(|shell| place(procs, *shell).ok_or(*shell))
        .collect();
    let since = places.iter().flatten().map(|at| at.since).min();
    let all = looks(procs, since.unwrap_or(u64::MAX));
    let mut found = HashMap::new();
    for at in places {
        let (shell, pids) = match at {
            Ok(at) => {
                let marked = |pid: u32| procs.mark(pid).as_deref() == Some(&at.mark[..]);
                let pids = ours(&all, &at, &[], &HashMap::new(), marked, win::msys);
                (at.shell, pids.into_iter().collect())
            }
            Err(shell) => (shell, super::descendants(procs, shell)),
        };
        found.extend(pids.into_iter().chain([shell]).map(|pid| (pid, shell)));
    }
    let read = std::mem::take(&mut *procs.marks.locked());
    marks.extend(
        (read.into_iter()).filter_map(|(pid, mark)| Some(((pid, win::created(pid)?), mark))),
    );
    found
}

/// `shell` 那个终端里，起它的 shell 已经退了的后台命令（`nohup … &` 这样起的，从终端的 shell 往下找不到）在做
/// 什么。没有标记的（以前的版本开的终端）看不出，算没有。
pub fn loose(procs: &Procs, shell: u32) -> Behind {
    let Some(at) = place(procs, shell) else {
        return Behind::None;
    };
    let all = looks(procs, at.since);
    let marked = |pid: u32| procs.mark(pid).as_deref() == Some(&at.mark[..]);
    let found = ours(&all, &at, &[], &HashMap::new(), marked, win::msys);
    let linked: HashSet<u32> = (super::descendants(procs, shell).into_iter())
        .chain([shell])
        .collect();
    // 程序刚启动时起的是它自己用的，见 [`HELPER_GRACE`]
    let program = (all.iter())
        .filter(|one| linked.contains(&one.pid) && one.pid != shell)
        .filter(|one| {
            let name = procs.name(one.pid);
            !console_host(&name) && !super::shell_name(&name)
        })
        .filter_map(|one| one.born)
        .min();
    let grace = HELPER_GRACE.as_secs() * 10_000_000;
    let late = |born: Option<u64>| (born.zip(program)).is_none_or(|(at, up)| at >= up + grace);
    let rest: Vec<&Look> = (all.iter())
        .filter(|one| found.contains(&one.pid) && !linked.contains(&one.pid))
        .collect();
    if rest.is_empty() {
        return Behind::None;
    }
    let services = found.iter().copied();
    let services = services.filter(|pid| super::is_service(procs, *pid));
    let mut stay = below(&all, &found, services);
    stay.extend(stays(procs, &all, &found));
    let rest: HashSet<u32> = (rest.into_iter())
        .filter(|one| !stay.contains(&one.pid) && late(one.born))
        .map(|one| one.pid)
        .filter(|pid| !console_host(&procs.name(*pid)))
        .collect();
    sort_out(&all, &rest, crate::term::shared::listening)
}

/// 起头的一个个看：自己、它起的里面有听着端口的，是等人来连的。
fn sort_out(all: &[Look], rest: &HashSet<u32>, listening: impl FnOnce() -> HashSet<u32>) -> Behind {
    if rest.is_empty() {
        return Behind::None;
    }
    let (table, listening) = (Table::new(all), listening());
    let tops = (all.iter())
        .filter(|one| rest.contains(&one.pid))
        .filter(|one| table.up(one).is_none_or(|up| !rest.contains(&up.pid)));
    let serves = |top: &Look| {
        let whole = below(all, rest, [top.pid]);
        whole.iter().any(|pid| listening.contains(pid))
    };
    match tops.into_iter().all(serves) {
        true => Behind::Serving,
        false => Behind::Working,
    }
}

/// 命令 `tops` 每一条的进程里都有听着口的：给出它们的所有进程。
pub fn all_serve(procs: &Procs, tops: &[u32]) -> Option<BTreeSet<u32>> {
    let since = tops.iter().filter_map(|pid| win::created(*pid)).min()?;
    let (all, listening) = (looks(procs, since), crate::term::shared::listening());
    let trees: Vec<HashSet<u32>> = tops.iter().map(|top| whole(&all, *top)).collect();
    let serves = |tree: &HashSet<u32>| tree.iter().any(|pid| listening.contains(pid));
    (trees.iter().all(serves)).then(|| trees.into_iter().flatten().collect())
}

/// 命令 `top` 的所有进程：它起的，和连着它们开的控制台的。经 Git Bash 起的 npm，中间那个进程随即退出，父子关系
/// 断了，只剩控制台对得上。
fn whole(all: &[Look], top: u32) -> HashSet<u32> {
    let table = Table::new(all);
    let mut found = HashSet::from([top]);
    loop {
        let more: Vec<u32> = (all.iter())
            .filter(|one| !found.contains(&one.pid))
            .filter(|one| {
                table.up(one).is_some_and(|up| found.contains(&up.pid))
                    || one.console.is_some_and(|by| found.contains(&by))
            })
            .map(|one| one.pid)
            .collect();
        if more.is_empty() {
            return found;
        }
        found.extend(more);
    }
}

impl Procs {
    /// 进程名小写、去掉 `.exe`；没有这个进程是空的。
    fn name(&self, pid: u32) -> String {
        let found = self.all.iter().find(|one| one.pid == pid);
        found.map_or(String::new(), |one| plain(&one.name))
    }

    /// 进程环境里的标记。一轮里要给好几个终端看，读过的记着。
    fn mark(&self, pid: u32) -> Option<String> {
        if let Some(known) = self.marks.locked().get(&pid) {
            return known.clone();
        }
        let mark = super::process_env(pid, MARK);
        self.marks.locked().insert(pid, mark.clone());
        mark
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::os::windows::process::CommandExt as _;
    use std::process::{Command, Stdio};
    use std::time::Instant;

    use super::*;

    const EXPLORER: u32 = 1;
    const HOST: u32 = 10;
    const PTY: u32 = 11;
    const SHELL: u32 = 12;

    fn one(pid: u32, ppid: u32, born: u64) -> Look {
        Look {
            pid,
            ppid,
            born: Some(born),
            console: None,
            kuaid: false,
        }
    }

    fn on(console: u32, one: Look) -> Look {
        Look {
            console: Some(console),
            ..one
        }
    }

    /// 桌面、托管进程、伪控制台、shell，和 `more`。
    fn table(more: Vec<Look>) -> Vec<Look> {
        let mut all = vec![
            one(EXPLORER, 0, 5),
            Look {
                kuaid: true,
                ..one(HOST, 9, 98)
            },
            one(PTY, HOST, 99),
            on(PTY, one(SHELL, HOST, 100)),
        ];
        all.extend(more);
        all
    }

    fn place() -> Place {
        Place {
            host: HOST,
            shell: SHELL,
            since: 100,
            mark: String::new(),
        }
    }

    /// 认出来的（不含 shell）和读过环境的。`marked` 带着标记，`msys` 是 MSYS 程序。
    fn find(all: &[Look], marked: &[u32], msys: &[u32]) -> (Vec<u32>, Vec<u32>) {
        let asked = RefCell::new(Vec::new());
        let read = |pid: u32| {
            asked.borrow_mut().push(pid);
            marked.contains(&pid)
        };
        let found = ours(all, &place(), &[], &HashMap::new(), read, |pid| {
            msys.contains(&pid)
        });
        assert!(found.contains(&SHELL));
        let mut found: Vec<u32> = found.into_iter().filter(|pid| *pid != SHELL).collect();
        found.sort_unstable();
        let mut asked = asked.into_inner();
        asked.sort_unstable();
        (found, asked)
    }

    #[test]
    fn 标记_控制台_起它的_对上一样就是这个终端的() {
        let all = table(vec![
            one(20, SHELL, 110),       // AI 程序
            one(21, 20, 120),          // 它给命令开的、看不见的控制台
            one(30, 99, 130),          // 起它的 shell 退了：标记
            one(31, 30, 131),          // 它起的
            on(21, one(32, 98, 130)),  // MSYS 程序，没有标记：控制台
            on(PTY, one(33, 97, 130)), // 直接在终端里起的 MSYS 程序
            one(34, 96, 130),          // MSYS 程序，什么都对不上
            one(35, 34, 131),          // 它起的 Windows 程序有标记
        ]);
        let (found, _) = find(&all, &[30, 35], &[32, 33, 34]);
        assert_eq!(found, [20, 21, 30, 31, 32, 33, 35]);
    }

    #[test]
    fn 别的程序_能不读内存就不读() {
        let all = table(vec![
            one(20, SHELL, 110),
            one(40, EXPLORER, 120), // 桌面上开的浏览器
            one(41, 40, 121),
            one(42, 95, 50),  // 比终端早的
            one(43, 94, 120), // 起它的退了：看不出是谁的，要读
            one(44, 43, 121), // 起它的不是 MSYS 程序：标记传得下来，不用再读
        ]);
        // 都带着标记也一样：不该读的没有读
        let (found, asked) = find(&all, &[40, 41, 42, 44], &[]);
        assert_eq!((found, asked), (vec![20], vec![43]));
    }

    #[test]
    fn 在终端里起的另一个_kuaid_和它开的终端不算() {
        let kuaid = |one: Look| Look { kuaid: true, ..one };
        let all = table(vec![
            kuaid(one(50, 93, 120)),  // 常驻进程，带着标记
            one(51, 50, 121),         // 它的插件
            kuaid(one(52, 50, 122)),  // 它开的终端
            one(53, 52, 123),         // 伪控制台
            on(53, one(54, 52, 124)), // shell
            one(55, 54, 125),         // 给命令开的控制台
            on(55, one(56, 92, 126)), // 起它的退了的后台命令
            one(57, 91, 127),         // 那个常驻进程以前起的，它换过一次，没人管了
        ]);
        let (found, _) = find(&all, &[50, 51, 52, 53, 57], &[56]);
        assert_eq!(found, [57]);
    }

    #[test]
    fn 结束到一半_线索断了照记着的认_号给了别人的不算() {
        let all = table(vec![
            one(61, 60, 120),
            one(62, 60, 109), // 比 60 还早：不是它起的
            one(70, EXPLORER, 130),
            one(71, 70, 131),         // 70 原来是终端里的，现在是别的程序
            on(80, one(81, 88, 115)), // 连着的控制台 80 没了
            on(80, one(82, 89, 140)), // 刚起的，也连着它
        ]);
        let before = HashMap::from([(60, 110), (70, 110), (80, 112), (81, 115)]);
        let found = ours(&all, &place(), &[], &before, |_| false, |_| false);
        assert_eq!(found, HashSet::from([SHELL, 61, 81, 82]));
    }

    #[test]
    fn 只等人来连的_和在做事的分得开() {
        // 80 → 81 开发服务器，82 是渲染
        let all = [one(80, 90, 1), one(81, 80, 2), one(82, 91, 3)];
        let look = |rest: &[u32]| sort_out(&all, &rest.iter().copied().collect(), || [81].into());
        assert_eq!(look(&[]), Behind::None);
        assert_eq!(look(&[80, 81]), Behind::Serving);
        assert_eq!(look(&[80, 81, 82]), Behind::Working);
    }

    #[test]
    fn 命令的进程_父子关系断了照控制台认() {
        let all = table(vec![
            on(PTY, one(20, SHELL, 110)), // AI 程序
            on(22, one(21, 20, 120)),     // 一条命令
            one(22, 21, 120),             // 它开的控制台
            on(22, one(23, 99, 121)),     // npm：起它的退了
            on(22, one(24, 23, 122)),     // 开发服务器
            on(31, one(30, 20, 130)),     // 另一条
            one(31, 30, 130),
        ]);
        assert_eq!(whole(&all, 21), HashSet::from([21, 22, 23, 24]));
        assert_eq!(whole(&all, 30), HashSet::from([30, 31]));
    }

    #[test]
    fn 不开窗口的浏览器认得出() {
        let args = |line: &str| -> Vec<String> { line.split(' ').map(String::from).collect() };
        assert!(headless(&args("chrome.exe --headless=new --screenshot a")));
        assert!(headless(&args("msedge.exe --headless")));
        assert!(!headless(&args("chrome.exe --headless-mode-off a")));
        assert!(!headless(&args("chrome.exe a.html")));
    }

    #[test]
    fn 真的_git_bash_起的后台命令_认得出_结束得掉() {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let bash = std::env::var("ProgramFiles").unwrap_or_default() + r"\Git\bin\bash.exe";
        if !std::path::Path::new(&bash).is_file() {
            eprintln!("没有 Git Bash，跳过");
            return;
        }
        // 托管进程写一个没有的：真的只起伪控制台和 shell，测试程序还在给别的测试起程序
        let host = u32::MAX - 3;
        let mark = format!("{host}-{:x}", std::process::id());
        let mut shell = Command::new("cmd.exe")
            .env(MARK, &mark)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let mut escaped = Escaped::new(shell.id(), mark);
        escaped.at.host = host;
        assert_eq!(loose(&Procs::take(), shell.id()), Behind::None);
        // MSYS 的、Windows 的各一个；起它们的 bash 马上退出
        let line = "nohup sleep 61 >/dev/null 2>&1 & nohup ping -n 61 127.0.0.1 >/dev/null 2>&1 &";
        let mut input = shell.stdin.take().unwrap();
        std::io::Write::write_all(
            &mut input,
            format!("\"{bash}\" -c \"{line}\"\r\n").as_bytes(),
        )
        .unwrap();
        // 等到里面的程序（cmd、控制台不算）对得上 `want`，返回最后看到的
        let until = |escaped: &mut Escaped, want: &[&str]| -> Vec<String> {
            let since = Instant::now();
            loop {
                let procs = Procs::take();
                let (_, found) = escaped.find(&procs, &[]);
                let mut names: Vec<String> = found.iter().map(|pid| procs.name(*pid)).collect();
                names.retain(|name| name != "cmd" && !console_host(name));
                names.sort();
                if names == want || since.elapsed() > Duration::from_secs(20) {
                    return names;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        };
        let want = ["nohup", "ping", "sleep"];
        let seen = until(&mut escaped, &want);
        let now = loose(&Procs::take(), shell.id());
        // 先把终端里的结束了，再找跑到外面的：和关终端时一样
        let _ = (shell.kill(), shell.wait());
        escaped.end(&[]);
        let left = until(&mut escaped, &[]);
        assert_eq!(seen, want);
        assert_eq!(now, Behind::Working);
        assert_eq!(left, [""; 0]);
    }
}
