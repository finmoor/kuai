//! 盯一个文件，或一个目录连同子目录。
//!
//! 改动停下 [`QUIET`] 以后报一次，一直在改的最多等 [`LONGEST`]；`.git` 里的、盯一个文件时旁边的不算，
//! 也不往后推。原因写改了的文件（相对盯的那个目录），多个写头一个和个数。目录删掉又建的（构建时清空的
//! 输出目录）重新盯上，算改过一次；没了的说一声，回来了接着盯。报的时候带上最近一次改动的时刻：是任务
//! 自己运行时改的，kuaid 不再运行它。

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant, SystemTime};

use fr_core::watch::DirId;
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::Reply;
use notify::{RecommendedWatcher, RecursiveMode, Watcher as _};

use crate::{Watched, locked, missing};

/// 改动停下这么久才报
pub const QUIET: Duration = Duration::from_secs(3);
/// 一直在改的最多等这么久
const LONGEST: Duration = Duration::from_secs(30);
/// 隔这么久看一次盯的目录还在不在
const CHECK: Duration = Duration::from_secs(2);

/// 系统的监听报来的。
enum Seen {
    Changed(PathBuf, SystemTime),
    Trouble(RpcError),
}

/// 装着的监听：丢掉就撤。
struct Eyes {
    _watcher: RecommendedWatcher,
    /// 装的时候是哪个目录：删掉又建的不是它了
    dir: Option<DirId>,
}

struct Place {
    root: PathBuf,
    /// 只盯里面的这个文件
    only: Option<OsString>,
}

impl Place {
    fn open(&self, tx: &mpsc::Sender<Seen>) -> Result<Eyes, RpcError> {
        let dir = DirId::of(&self.root);
        if dir.is_none() {
            return Err(missing(&self.root));
        }
        let tx = tx.clone();
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| match event {
                // 只读的访问不算
                Ok(event) if matches!(event.kind, notify::EventKind::Access(_)) => {}
                Ok(event) => {
                    let now = SystemTime::now();
                    for path in event.paths {
                        let _ = tx.send(Seen::Changed(path, now));
                    }
                }
                Err(err) => {
                    let _ = tx.send(Seen::Trouble(refused(&err)));
                }
            })
            .map_err(|err| refused(&err))?;
        let mode = match self.only {
            Some(_) => RecursiveMode::NonRecursive,
            None => RecursiveMode::Recursive,
        };
        (watcher.watch(&self.root, mode)).map_err(|err| refused(&err))?;
        Ok(Eyes {
            _watcher: watcher,
            dir,
        })
    }

    /// 改了的这一个算不算：算的给它相对盯的目录的写法。
    fn counts(&self, path: &Path) -> Option<String> {
        let inside = path.strip_prefix(&self.root).unwrap_or(path);
        let git = inside.components().any(|part| part.as_os_str() == ".git");
        let other = (self.only.as_ref())
            .is_some_and(|only| !(path.file_name()).is_some_and(|name| same_name(name, only)));
        // 目录自己的变化（里面添了、删了文件时系统顺带报的）不算。盯的那个目录没了 Linux 也会报，这时
        // 已经看不出是目录：由 [`follow`] 隔一会儿看一次
        let root = inside.as_os_str().is_empty();
        (!git && !other && !root && !path.is_dir())
            .then(|| inside.to_string_lossy().replace('\\', "/"))
    }

    /// 盯的那一个的名字；目录又建了一个、文件回来了的时候写它。
    fn name(&self) -> Option<String> {
        let path = match &self.only {
            Some(only) => self.root.join(only),
            None => self.root.clone(),
        };
        let name = path.file_name().unwrap_or(path.as_os_str());
        path.exists().then(|| name.to_string_lossy().into_owned())
    }

    /// 又建了一个的目录是什么时候建的：隔 [`CHECK`] 才看一次，不能照看到的时候算。
    fn made(&self) -> SystemTime {
        let now = SystemTime::now();
        (std::fs::metadata(&self.root).and_then(|info| info.modified()))
            .map_or(now, |at| at.clamp(now - CHECK, now))
    }
}

/// 1970 年以来的毫秒。
fn millis(at: SystemTime) -> u64 {
    let since = at.duration_since(SystemTime::UNIX_EPOCH);
    since.map_or(0, |since| since.as_millis() as u64)
}

/// 文件名一样吗：Windows、macOS 上不分大小写，填的和磁盘上的可能不一样。
fn same_name(a: &OsStr, b: &OsStr) -> bool {
    let lower = |name: &OsStr| name.to_string_lossy().to_lowercase();
    a == b || cfg!(any(windows, target_os = "macos")) && lower(a) == lower(b)
}

/// 系统不让盯。
fn refused(err: &notify::Error) -> RpcError {
    match err.kind {
        notify::ErrorKind::MaxFilesWatch => {
            RpcError::other("系统的文件监听数已达上限（fs.inotify.max_user_watches）")
                .en("The system limit on file watches is reached (fs.inotify.max_user_watches)")
        }
        _ => RpcError::other(format!("无法监听文件变化：{err}"))
            .en(format!("Cannot watch for file changes: {err}")),
    }
}

/// 开始盯：一个线程收改动，停下来了报一次。
pub fn watch(path: PathBuf, watched: Arc<Watched>) -> Reply<()> {
    if !path.exists() {
        return Err(missing(&path));
    }
    // 文件：盯它所在的目录（编辑器存盘是写一个新的再换上去，盯文件本身会跟丢）
    let place = match path.is_dir() {
        true => Place {
            root: path,
            only: None,
        },
        false => Place {
            root: path.parent().unwrap_or(&path).to_path_buf(),
            only: path.file_name().map(OsStr::to_os_string),
        },
    };
    let (tx, rx) = mpsc::channel();
    let eyes = place.open(&tx)?;
    (std::thread::Builder::new().name("trigger-file".into()))
        .spawn(move || follow(&place, eyes, &tx, &rx, &watched))
        .map(drop)
        .map_err(|err| RpcError::other(err.to_string()))
}

fn follow(
    place: &Place,
    eyes: Eyes,
    tx: &mpsc::Sender<Seen>,
    rx: &mpsc::Receiver<Seen>,
    watched: &Watched,
) {
    let mut eyes = Some(eyes);
    let mut checked = Instant::now();
    // 头一次、最近一次算数的改动
    let mut span: Option<(Instant, Instant)> = None;
    while !watched.stopped() {
        let mut changed = None;
        if checked.elapsed() >= CHECK {
            checked = Instant::now();
            let now = DirId::of(&place.root);
            if now.is_none() || eyes.as_ref().is_none_or(|eyes| eyes.dir != now) {
                // 先撤了原来的：它还占着删掉的那个目录
                eyes = None;
                match place.open(tx) {
                    Ok(again) => {
                        eyes = Some(again);
                        watched.state(None);
                        changed = place.name().map(|name| (name, place.made()));
                    }
                    Err(err) => watched.state(Some(err)),
                }
            }
        }
        if changed.is_none() {
            // 照算数的改动等：不算数的来得再勤也不往后推
            let due = span.map(|(first, last)| (last + QUIET).min(first + LONGEST));
            let next = checked + CHECK;
            let until = due.map_or(next, |due| due.min(next));
            let left = until.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok(Seen::Changed(path, at)) => {
                    changed = place.counts(&path).map(|name| (name, at));
                }
                Ok(Seen::Trouble(err)) => watched.state(Some(err)),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        let now = Instant::now();
        if let Some((name, at)) = changed {
            let mut changed = locked(&watched.changed);
            changed.names.insert(name);
            changed.at = changed.at.max(millis(at));
            drop(changed);
            span = Some((span.map_or(now, |(first, _)| first), now));
        }
        if span.is_some_and(|(first, last)| now >= (last + QUIET).min(first + LONGEST)) {
            watched.flush();
            span = None;
        }
    }
}

/// 改了哪些：一个写它，多个写头一个和另外几个。
pub fn summary(changed: &BTreeSet<String>) -> String {
    match (changed.first(), changed.len()) {
        (None, _) => String::new(),
        (Some(first), 1) => first.clone(),
        (Some(first), count) => format!("{first} (+{})", count - 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::News;
    use crate::tests::{dir, fired, fired_at, watch, watching};
    use fr_plugin::proto::TriggerUnwatch;
    use fr_plugin::serve::Agent as _;
    use serde_json::json;

    /// 报得出来的话，这么久以内一定到了
    const SOON: Duration = Duration::from_secs(8);
    /// 监听装上要一小会儿
    const SETTLE: Duration = Duration::from_millis(300);

    #[test]
    fn 目录里的文件变了报一次_git_目录里的不算_不盯了就不报() {
        let dir = dir("trigger");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        let (triggers, heard) = watching(None);
        let watch = || watch("file", &[("path", json!(dir.to_string_lossy()))]);
        triggers.trigger_watch(watch()).unwrap();
        std::thread::sleep(SETTLE);
        std::fs::write(dir.join(".git/index"), "x").unwrap();
        assert_eq!(fired(&heard, QUIET + Duration::from_secs(1)), None);
        let before = millis(SystemTime::now());
        std::fs::write(dir.join("src/a.rs"), "1").unwrap();
        std::fs::write(dir.join("src/b.rs"), "1").unwrap();
        // 停下几秒以后才报，说的是改的那一刻
        let (summary, at) = fired_at(&heard, SOON).unwrap();
        assert_eq!(summary, "src/a.rs (+1)");
        let at = at.unwrap();
        assert!((before..before + 2000).contains(&at), "{before} {at}");

        // 还没报就要停的：最后说一声
        std::fs::write(dir.join("src/c.rs"), "1").unwrap();
        std::thread::sleep(Duration::from_secs(1));
        triggers.closing();
        assert_eq!(fired(&heard, Duration::ZERO).unwrap(), "src/c.rs");
        assert_eq!(fired(&heard, QUIET), None);

        // 换参数没成的那次把原来的停了：再改不报
        let gone = crate::tests::watch("file", &[("path", json!("/no/such/x"))]);
        assert!(triggers.trigger_watch(gone).is_err());
        std::fs::write(dir.join("src/a.rs"), "2").unwrap();
        assert_eq!(fired(&heard, QUIET + Duration::from_secs(1)), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 只盯一个文件_旁边的一直在写也照样按时报() {
        let dir = dir("trigger-one");
        std::fs::write(dir.join("Watched.txt"), "0").unwrap();
        let (triggers, heard) = watching(None);
        // Windows 上填的大小写不必和磁盘上的一样
        let name = match cfg!(windows) {
            true => "watched.TXT",
            false => "Watched.txt",
        };
        let path = dir.join(name).to_string_lossy().into_owned();
        triggers
            .trigger_watch(watch("file", &[("path", json!(path))]))
            .unwrap();
        std::thread::sleep(SETTLE);
        std::thread::scope(|scope| {
            let (stop, stopped) = mpsc::channel::<()>();
            let log = dir.join("app.log");
            scope.spawn(move || {
                let mut n = 0;
                while stopped.recv_timeout(Duration::from_millis(200))
                    == Err(RecvTimeoutError::Timeout)
                {
                    n += 1;
                    std::fs::write(&log, n.to_string()).unwrap();
                }
            });
            assert_eq!(fired(&heard, QUIET + Duration::from_secs(1)), None);
            std::fs::write(dir.join("Watched.txt"), "1").unwrap();
            assert_eq!(fired(&heard, SOON).unwrap(), "Watched.txt");
            drop(stop);
        });
        triggers
            .trigger_unwatch(TriggerUnwatch { key: "k1".into() })
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 目录删了又建_重新盯上_算改过一次_没了的说一声() {
        let base = dir("trigger-again");
        let dist = base.join("dist");
        std::fs::create_dir_all(&dist).unwrap();
        let (triggers, heard) = watching(None);
        triggers
            .trigger_watch(watch("file", &[("path", json!(dist.to_string_lossy()))]))
            .unwrap();
        std::thread::sleep(SETTLE);
        // 马上又建了一个
        std::fs::remove_dir_all(&dist).unwrap();
        std::fs::create_dir_all(&dist).unwrap();
        assert_eq!(fired(&heard, SOON).unwrap(), "dist");
        std::fs::write(dist.join("a.js"), "1").unwrap();
        assert_eq!(fired(&heard, SOON).unwrap(), "a.js");

        // 没了一阵
        std::fs::remove_dir_all(&dist).unwrap();
        let trouble = loop {
            match heard.recv_timeout(SOON).unwrap().1 {
                News::State(Some(trouble)) => break trouble,
                News::State(None) | News::Fired(..) => {}
            }
        };
        assert!(trouble.message.starts_with("路径不存在："));
        // 里面的文件跟着没了，也是改动
        assert_eq!(fired(&heard, SOON).unwrap(), "a.js");
        std::fs::create_dir_all(&dist).unwrap();
        assert_eq!(heard.recv_timeout(SOON).unwrap().1, News::State(None));
        assert_eq!(fired(&heard, SOON).unwrap(), "dist");
        std::fs::write(dist.join("b.js"), "1").unwrap();
        assert_eq!(fired(&heard, SOON).unwrap(), "b.js");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn 盯的目录自己没了不算改动() {
        let place = Place {
            root: dir("trigger-root").join("dist"),
            only: None,
        };
        assert_eq!(place.counts(&place.root), None);
        let file = place.root.join("src/a.rs");
        assert_eq!(place.counts(&file).as_deref(), Some("src/a.rs"));
        let _ = std::fs::remove_dir_all(place.root.parent().unwrap());
    }

    #[test]
    fn 改了哪些的写法() {
        let set = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
        assert_eq!(summary(&set(&["a.rs"])), "a.rs");
        assert_eq!(summary(&set(&["b.rs", "a.rs", "c.rs"])), "a.rs (+2)");
        assert_eq!(summary(&set(&[])), "");
    }
}
