//! 每个进程是哪个会话起的（`system.uses`）：从会话的 shell 往下的，连同起它的早退了、脱离出去的。后者照环境里的会话
//! 标记（[`super::MARK`]）认：Windows 上见 [`super::escaped`]，Linux 上在这里。

use std::collections::HashMap;

use super::Procs;

/// 读过的会话标记，按进程号和启动时刻记（进程号会重用）。一直看着的时候接着用，不反复读别的程序的环境。
pub type Marks = HashMap<(u32, u64), Option<String>>;

/// 进程号 → 起它的那个会话的 shell。shell 自己也在内；Kuai 自己的（托管进程、另一个常驻进程和它开的终端）不算。
pub fn owners(procs: &Procs, shells: &[u32], marks: &mut Marks) -> HashMap<u32, u32> {
    #[cfg(windows)]
    {
        super::escaped::owners(procs, shells, marks)
    }
    #[cfg(target_os = "linux")]
    {
        let _ = procs;
        let table = linux::snapshot();
        let mark = |pid: u32| super::process_env(pid, super::MARK);
        let found = climb(&table, shells, marks, mark);
        let all = &table.all;
        marks.retain(|(pid, born), _| all.get(pid).is_some_and(|one| one.born == *born));
        found
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (procs, shells, marks);
        HashMap::new()
    }
}

/// 认的时候要看的一个进程。
#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Copy, Debug)]
struct Look {
    ppid: u32,
    /// 什么时候启动的
    born: u64,
}

#[cfg(any(target_os = "linux", test))]
struct Table {
    all: HashMap<u32, Look>,
    /// 里面的 kuaid
    kuaid: std::collections::HashSet<u32>,
    /// 接手孤儿的：1 号、`systemd --user`、容器里的 init
    inits: std::collections::HashSet<u32>,
}

/// 各个进程往上数：数到会话的 shell 就是它的，数到 kuaid 就不是谁的；到头了（起它的早退了）看最上面那个带着谁的
/// 标记。`mark` 读进程环境里的标记。
#[cfg(any(target_os = "linux", test))]
fn climb(
    table: &Table,
    shells: &[u32],
    marks: &mut Marks,
    mark: impl Fn(u32) -> Option<String>,
) -> HashMap<u32, u32> {
    let Table { all, kuaid, inits } = table;
    let mut read = |pid: u32| -> Option<String> {
        let key = (pid, all.get(&pid)?.born);
        (marks.entry(key).or_insert_with(|| mark(pid))).clone()
    };
    let mut by_mark: HashMap<String, u32> = HashMap::new();
    for shell in shells {
        if let Some(mark) = read(*shell) {
            by_mark.insert(mark, *shell);
        }
    }
    let mut known: HashMap<u32, Option<u32>> =
        shells.iter().map(|shell| (*shell, Some(*shell))).collect();
    for pid in all.keys() {
        let mut path = Vec::new();
        let mut at = *pid;
        let found = loop {
            if let Some(known) = known.get(&at) {
                break *known;
            }
            if kuaid.contains(&at) {
                break None;
            }
            path.push(at);
            let up = all.get(&at).map_or(0, |one| one.ppid);
            if inits.contains(&up) || !all.contains_key(&up) || path.len() > all.len() {
                break read(at).and_then(|mark| by_mark.get(&mark).copied());
            }
            at = up;
        };
        known.extend(path.into_iter().map(|pid| (pid, found)));
    }
    (known.into_iter())
        .filter_map(|(pid, shell)| Some((pid, shell?)))
        .collect()
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::{HashMap, HashSet};

    use super::super::{left, parse_ppid, parse_start};
    use super::{Look, Table};

    /// 现在所有的进程。
    pub fn snapshot() -> Table {
        let entries = std::fs::read_dir("/proc").into_iter().flatten().flatten();
        let pids = entries.filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok());
        let (mut all, mut kuaid) = (HashMap::new(), HashSet::new());
        for pid in pids {
            let Ok(stat) = std::fs::read(format!("/proc/{pid}/stat")) else {
                continue;
            };
            let stat = String::from_utf8_lossy(&stat);
            let Some((ppid, born)) = parse_ppid(&stat).zip(parse_start(&stat)) else {
                continue;
            };
            all.insert(pid, Look { ppid, born });
            // 名字对得上的才去读命令行
            if stat.contains("(kuaid") && left::kuaid(pid) {
                kuaid.insert(pid);
            }
        }
        // 终端都是 kuaid 起的，接手孤儿的一定是它上面的哪一个
        let mut inits = HashSet::from([0, 1]);
        let mut at = std::process::id();
        while let Some(up) = all.get(&at).map(|one| one.ppid) {
            if !inits.insert(up) {
                break;
            }
            at = up;
        }
        Table { all, kuaid, inits }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn 往上数到哪个会话的_脱离了的照标记() {
        // 1 init，5 systemd --user，10 kuaid，20、30 两个会话的 shell
        let rows = [
            (1, 0),
            (5, 1),
            (10, 1),
            (20, 10),
            (21, 20),
            (22, 21),
            (30, 10),
            // kuaid 自己起的：环境里带着标记也不算
            (11, 10),
            // 起它的早退了
            (40, 1),
            (41, 40),
            (42, 5),
            // 会话里经 sudo 起的：环境清掉了，照样往上数得到
            (25, 22),
            (26, 25),
            // 别的程序
            (50, 1),
            (51, 50),
            // 在会话里起的另一个 kuaid，和它开的终端
            (23, 20),
            (24, 23),
        ];
        let all = (rows.iter())
            .map(|(pid, ppid)| {
                (
                    *pid,
                    Look {
                        ppid: *ppid,
                        born: 7,
                    },
                )
            })
            .collect();
        let table = Table {
            all,
            kuaid: HashSet::from([10, 23]),
            inits: HashSet::from([0, 1, 5]),
        };
        let asked = RefCell::new(Vec::new());
        let mark = |pid: u32| {
            asked.borrow_mut().push(pid);
            let mark = match pid {
                20..=24 | 11 | 40 | 41 => "a",
                30 | 42 => "b",
                _ => return None,
            };
            Some(mark.to_string())
        };
        let mut marks = Marks::new();
        let found = climb(&table, &[20, 30], &mut marks, mark);
        let mut found: Vec<(u32, u32)> = found.into_iter().collect();
        found.sort_unstable();
        assert_eq!(
            found,
            [
                (20, 20),
                (21, 20),
                (22, 20),
                (25, 20),
                (26, 20),
                (30, 30),
                (40, 20),
                (41, 20),
                (42, 30)
            ]
        );
        // 第二遍不再读
        asked.borrow_mut().clear();
        climb(&table, &[20, 30], &mut marks, mark);
        assert!(asked.borrow().is_empty());
    }
}
