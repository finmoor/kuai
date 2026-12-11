//! kuaid 自己的文件：`daemon.paths` 列出各在哪、多大，`daemon.log` 读常驻进程的日志。

use std::io::{ErrorKind, Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result};
use fr_core::protocol::{DaemonPath, LogAsk};
use fr_core::tf;

use crate::conn::Shared;

/// 跟着日志时隔这么久看一次有没有新写的
const FOLLOW_EVERY: Duration = Duration::from_millis(500);

/// `daemon.paths`：程序、数据、日志各在哪、多大。
pub fn paths(shared: &Shared) -> Vec<DaemonPath> {
    describe(Dirs {
        state: shared.workspaces.path().to_path_buf(),
        ssh_secrets: shared.ssh_secrets(),
        ssh_logs: shared.ssh_run_dir(),
        drop: shared.drop_dir.clone(),
        archive: shared.archive.dir().map(Path::to_path_buf),
    })
}

/// 常驻进程没在跑时（命令行的 `kuai paths`）：按默认的位置列。
pub fn local_paths() -> Vec<DaemonPath> {
    let state = fr_core::store::path();
    describe(Dirs {
        ssh_secrets: crate::sshx::secrets::path(&state),
        ssh_logs: crate::sshx::run_dir(),
        drop: crate::files::default_dir(),
        archive: Some(crate::archive::Archive::default_dir()),
        state,
    })
}

/// kuaid 用的几个目录。
struct Dirs {
    state: PathBuf,
    ssh_secrets: PathBuf,
    ssh_logs: PathBuf,
    drop: PathBuf,
    archive: Option<PathBuf>,
}

fn describe(dirs: Dirs) -> Vec<DaemonPath> {
    let state = dirs.state;
    let mut list: Vec<(&str, PathBuf)> = vec![
        ("program", crate::exe().unwrap_or_default()),
        ("entry", crate::entry::path()),
        ("root", crate::dirs::kuai_root()),
    ];
    if let Ok(daemon) = crate::daemon::Paths::new() {
        #[cfg(unix)]
        list.push(("channel", daemon.socket()));
        #[cfg(windows)]
        list.push(("channel", PathBuf::from(&daemon.pipe)));
        list.push(("log", daemon.log()));
    }
    list.extend([
        ("state", state.clone()),
        ("tasks", state.with_file_name("tasks.json")),
        ("skills", state.with_file_name("skills.json")),
        ("task_screens", state.with_file_name("task-screens")),
        ("agents", state.with_file_name("agents")),
        ("ssh_secrets", dirs.ssh_secrets),
        ("ssh_logs", dirs.ssh_logs),
        ("drop", dirs.drop),
    ]);
    // 管理的主机的密码（`secrets.rs`）：Windows 上存在凭据管理器里，没有文件
    if cfg!(not(windows)) || crate::dirs::isolated() {
        list.push(("host_secrets", state.with_file_name(crate::secrets::FILE)));
    }
    if let Some(dir) = dirs.archive {
        list.push(("archive", dir));
    }
    (list.into_iter())
        .map(|(name, path)| {
            // 本机通道不看大小（Windows 上去看就是连一次管道）
            let meta = (name != "channel")
                .then(|| std::fs::metadata(&path).ok())
                .flatten();
            let dir = meta.as_ref().is_some_and(|meta| meta.is_dir());
            DaemonPath {
                name: name.into(),
                size: meta.map(|meta| if dir { dir_size(&path) } else { meta.len() }),
                path: crate::dirs::shown(&path.to_string_lossy()),
                dir,
            }
        })
        .collect()
}

/// 目录里全部文件的大小，符号链接不跟。
fn dir_size(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    (entries.flatten())
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => dir_size(&entry.path()),
            Ok(kind) if kind.is_file() => entry.metadata().map_or(0, |meta| meta.len()),
            _ => 0,
        })
        .sum()
}

/// 日志里一行写在什么时候：行首的 `[秒]`（见 `daemon::log`）。
fn stamp(line: &str) -> Option<u64> {
    line.strip_prefix('[')?.split_once(']')?.0.parse().ok()
}

/// 拆成行，去掉 `since` 以前写的。没写时刻的行（直接打到标准错误的）跟着上一行算；`last` 是上一行的
/// 时刻，接着读的时候带过去。
fn split(text: &str, since: Option<u64>, last: &mut Option<u64>) -> Vec<String> {
    (text.lines())
        .filter(|line| {
            if let Some(at) = stamp(line) {
                *last = Some(at);
            }
            since.is_none_or(|since| last.is_some_and(|at| at >= since))
        })
        .map(str::to_string)
        .collect()
}

/// `daemon.log`：照 `since`、`tail` 取的行，和读到了文件的哪里（跟着时从那里接着读）。还没有日志是空的。
pub fn read(path: &Path, ask: &LogAsk) -> Result<(Vec<String>, u64, Option<u64>)> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok((Vec::new(), 0, None)),
        Err(err) => {
            return Err(err).with_context(|| tf!("无法读取 {path}", path = path.display()));
        }
    };
    // 最后没写完的半行留到跟着的时候
    let end = bytes
        .iter()
        .rposition(|b| *b == b'\n')
        .map_or(0, |at| at + 1);
    let mut last = None;
    let mut lines = split(
        &String::from_utf8_lossy(&bytes[..end]),
        ask.since,
        &mut last,
    );
    if let Some(tail) = ask.tail {
        lines.drain(..lines.len().saturating_sub(tail));
    }
    Ok((lines, end as u64, last))
}

/// 跟着日志：从 `offset` 起，新写完的行交给 `each`，直到 `stop` 或者 `each` 返回 false（对方断开）。
/// 文件变短了（太大了重新写）从头读。`last` 是已经读过的最后一行的时刻（见 [`split`]）。
pub fn follow(
    path: &Path,
    mut offset: u64,
    since: Option<u64>,
    mut last: Option<u64>,
    stop: &AtomicBool,
    mut each: impl FnMut(Vec<String>) -> bool,
) {
    let mut partial = Vec::new();
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(FOLLOW_EVERY);
        let Ok(mut file) = std::fs::File::open(path) else {
            continue;
        };
        let Ok(len) = file.metadata().map(|meta| meta.len()) else {
            continue;
        };
        if len < offset {
            offset = 0;
            partial.clear();
        }
        if len == offset || file.seek(SeekFrom::Start(offset)).is_err() {
            continue;
        }
        let mut more = Vec::new();
        if file.take(len - offset).read_to_end(&mut more).is_err() {
            continue;
        }
        offset += more.len() as u64;
        partial.extend_from_slice(&more);
        let Some(end) = partial.iter().rposition(|b| *b == b'\n') else {
            continue;
        };
        let done: Vec<u8> = partial.drain(..=end).collect();
        let lines = split(&String::from_utf8_lossy(&done), since, &mut last);
        if !lines.is_empty() && !each(lines) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::TempDir;
    use std::sync::Arc;
    use std::sync::mpsc;

    #[test]
    fn 读日志_按时刻和行数取_跟着读到新写的() {
        let dir = TempDir::new();
        std::fs::create_dir_all(&dir.0).unwrap();
        let path = dir.0.join("kuaid.log");
        std::fs::write(&path, "[100] 启动\n接着的一行\n[200] 连上\n[300] 断开\n[4").unwrap();
        let all = |ask: LogAsk| read(&path, &ask).unwrap().0;
        assert_eq!(all(LogAsk::default()).len(), 4, "没写完的半行不算");
        let since = LogAsk {
            since: Some(150),
            ..Default::default()
        };
        assert_eq!(all(since), ["[200] 连上", "[300] 断开"]);
        let tail = LogAsk {
            tail: Some(1),
            ..Default::default()
        };
        assert_eq!(all(tail), ["[300] 断开"]);
        // 没写时刻的行跟着上一行
        let early = LogAsk {
            since: Some(100),
            tail: Some(3),
            ..Default::default()
        };
        assert_eq!(all(early)[0], "接着的一行");

        let (_, offset, last) = read(&path, &LogAsk::default()).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let following = {
            let (path, stop) = (path.clone(), stop.clone());
            std::thread::spawn(move || {
                follow(&path, offset, None, last, &stop, |lines| {
                    tx.send(lines).is_ok()
                });
            })
        };
        // 补完那半行、再写一行
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        std::io::Write::write_all(&mut file, "00] 又连上\n[500] 退出\n".as_bytes()).unwrap();
        let got = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(got, ["[400] 又连上", "[500] 退出"]);
        // 文件重新写了：从头读
        std::fs::write(&path, "[1] 新的\n").unwrap();
        let got = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(got, ["[1] 新的"]);
        stop.store(true, Ordering::Relaxed);
        following.join().unwrap();
    }
}
