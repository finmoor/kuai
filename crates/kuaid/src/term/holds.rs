//! 谁开着哪个对话。
//!
//! 有的程序给开着的对话各占一把锁（程序表的 [`Locks`]，现在是 Codex）：占着它的进程在哪个终端里，那个终端就开着这个
//! 对话，不用照目录和时刻去猜。对话关了锁文件跟着删；进程被结束的留在那里，没有人占着。
//!
//! 谁占着要问系统，Windows 上一个文件上百毫秒：问到了记着，那个进程还在、锁文件没换过就不再问。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

use fr_core::program::Locks;

use super::programs::{opened_by_all, process_args, process_started};
use crate::sync::LockExt as _;

/// 这么久以内看过的不再看：几个终端看的是同一份
const AGAIN: Duration = Duration::from_millis(500);

/// 开着的对话，后开的在后。
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct Opened {
    /// 这个终端里的程序开着的
    pub here: Vec<String>,
    /// 别的进程开着的
    pub elsewhere: Vec<String>,
}

/// 配置目录是 `home` 的程序现在开着哪些对话；`inside`：进程在不在这个终端里。看不出的（早先的版本不占锁、
/// 占着的是几个终端共用的后台服务）两边都没有。
pub(crate) fn opened(home: &Path, locks: &Locks, inside: &dyn Fn(u32) -> bool) -> Opened {
    let mut opened = Opened::default();
    for hold in holds(&home.join(locks.dir), locks) {
        match hold.by.iter().any(|(pid, _)| inside(*pid)) {
            true => opened.here.push(hold.conversation),
            false if hold.shared => {}
            false => opened.elsewhere.push(hold.conversation),
        }
    }
    opened
}

/// 占着的一把锁。
#[derive(Debug, Clone)]
struct Hold {
    conversation: String,
    file: Lock,
    /// 占着它的进程，各是什么时候启动的
    by: Vec<(u32, Option<u64>)>,
    /// 占着它的是共用的后台服务
    shared: bool,
}

/// 锁文件的身份：删了又建的不是同一个。Linux 上编号会重用，Windows 上删了马上又建的时刻不变，两样一起看。
type Lock = (SystemTime, u64);

impl Hold {
    /// 占着它的进程还在。
    fn kept(&self) -> bool {
        let same = |(pid, started): &(u32, Option<u64>)| {
            started.is_some() && process_started(*pid) == *started
        };
        self.by.iter().any(same)
    }
}

#[derive(Default)]
struct Table {
    looked: Option<Instant>,
    /// 后占的在后；头一次看到时就占着的，照锁文件建的先后
    holds: Vec<Hold>,
}

fn holds(dir: &Path, locks: &Locks) -> Vec<Hold> {
    static TABLES: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<Table>>>>> =
        LazyLock::new(Mutex::default);
    let table = (TABLES.locked().entry(dir.to_path_buf()).or_default()).clone();
    let mut table = table.locked();
    if table.looked.is_none_or(|at| at.elapsed() >= AGAIN) {
        table.look(dir, locks);
        table.looked = Some(Instant::now());
    }
    table.holds.clone()
}

impl Table {
    fn look(&mut self, dir: &Path, locks: &Locks) {
        let mut fresh = Vec::new();
        let mut seen = Vec::new();
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let id = (path.file_name().and_then(|name| name.to_str()))
                .and_then(|name| name.strip_suffix(".lock"))
                .filter(|id| fr_core::claude_code::valid_session(id));
            let Some((id, file)) = id.map(str::to_string).zip(taken(&path)) else {
                continue;
            };
            let same = |one: &Hold| one.conversation == id && one.file == file && one.kept();
            match self.holds.iter().any(same) {
                true => seen.push(id),
                false => fresh.push((file, id, path)),
            }
        }
        self.holds.retain(|one| seen.contains(&one.conversation));
        fresh.sort();
        let paths: Vec<&Path> = fresh.iter().map(|(_, _, path)| path.as_path()).collect();
        let by = opened_by_all(&paths);
        for ((file, conversation, _), by) in fresh.into_iter().zip(by) {
            if by.is_empty() {
                continue;
            }
            let shared = (by.iter())
                .any(|pid| (process_args(*pid).iter().skip(1)).any(|word| word == locks.server));
            self.holds.push(Hold {
                conversation,
                file,
                by: by
                    .into_iter()
                    .map(|pid| (pid, process_started(pid)))
                    .collect(),
                shared,
            });
        }
    }
}

/// 看得出没有人占着的是 None：Windows 上锁是强制的，占着的读不出来；别的系统上看不出，问是谁占着时才知道。
fn taken(path: &Path) -> Option<Lock> {
    use std::io::Read as _;
    /// `ERROR_LOCK_VIOLATION`
    const LOCKED: i32 = 33;
    let mut file = std::fs::File::open(path).ok()?;
    if cfg!(windows) {
        let read = file.read(&mut [0]);
        if read.err()?.raw_os_error() != Some(LOCKED) {
            return None;
        }
    }
    // 锁文件没有人往里写，修改时间就是建的时候；在 Windows 上也一样
    let made = file.metadata().and_then(|meta| meta.modified()).ok()?;
    Some((made, fr_core::files::file_id(&file)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::TempDir;

    const LOCKS: Locks = Locks {
        dir: "locks",
        server: "app-server",
    };
    const A: &str = "01a2b06b-02f5-72c0-9d86-5fd8cc45d083";
    const B: &str = "01a2b06c-6659-7572-a55a-491caedb4428";

    fn take(dir: &Path, id: &str) -> std::fs::File {
        let file = (std::fs::File::options())
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(format!("{id}.lock")))
            .unwrap();
        file.try_lock().unwrap();
        file
    }

    /// 占着的才算，后占的在后；放开、删了的没了；同一个文件换了人占的重新认。
    #[test]
    fn 占着锁的对话是谁的() {
        let home = TempDir::new();
        let dir = home.0.join("locks");
        let look = |mine: bool| {
            std::thread::sleep(AGAIN);
            opened(&home.0, &LOCKS, &|pid| mine && pid == std::process::id())
        };
        assert_eq!(look(true), Opened::default());
        std::fs::create_dir_all(&dir).unwrap();
        // 没有人占着的（进程被结束的留下的）、不是会话号的
        std::fs::write(dir.join(format!("{B}.lock")), "").unwrap();
        std::fs::write(dir.join(".coordination.lock"), "").unwrap();
        let a = take(&dir, A);
        let here = |ids: &[&str]| Opened {
            here: ids.iter().map(|id| id.to_string()).collect(),
            ..Opened::default()
        };
        assert_eq!(look(true), here(&[A]));
        // 不是这个终端里的
        let elsewhere = look(false);
        assert_eq!(
            (elsewhere.here.len(), &elsewhere.elsewhere[..]),
            (0, &[A.to_string()][..])
        );
        // 留下的那个又有人占着了
        let b = take(&dir, B);
        assert_eq!(look(true), here(&[A, B]));
        drop(a);
        std::fs::remove_file(dir.join(format!("{A}.lock"))).unwrap();
        assert_eq!(look(true), here(&[B]));
        // 删了又建的排在后面
        let a = take(&dir, A);
        assert_eq!(look(true), here(&[B, A]));
        drop((a, b));
    }
}
