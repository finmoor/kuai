//! 盯着各个会话的记录文件：变了就告诉 kuaid（`records.dirty`），它马上来读，不用勤着问。
//!
//! 一个会话一个监听，装在记录文件所在的目录上（不递归），只认这个文件和名字以它开头的（数据库旁边的
//! `-wal` 这类）；另外要盯的目录（Claude Code 存子任务记录的）出现以后再补上。收不到事件的地方（网络
//! 盘、程序一直开着文件不关时的 Windows）kuaid 照旧隔一阵来问一次，只是问得慢些。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};

use crate::proto::At;
use crate::serve::Host;

/// 各个会话的监听。
#[derive(Default)]
pub struct Watches {
    host: Mutex<Option<Host>>,
    watches: Mutex<HashMap<String, Watch>>,
}

struct Watch {
    file: PathBuf,
    /// 是哪一次接手问来的（通知里带着，旧的 kuaid 不认）
    at: Arc<Mutex<At>>,
    watcher: RecommendedWatcher,
    /// 另外盯的目录里已经装上的
    dirs: Vec<PathBuf>,
}

impl Watches {
    /// 握手时记下往哪报。
    pub fn start(&self, host: Host) {
        *self.host.lock().unwrap_or_else(|e| e.into_inner()) = Some(host);
    }

    /// 盯这个会话的记录文件 `file` 和 `dirs`（还没有的目录等它出现）。读记录时每次都调：已经盯着同一个
    /// 文件的只补上后来才出现的目录。盯上了返回 true。
    pub fn watch(&self, at: &At, file: &Path, dirs: &[PathBuf]) -> bool {
        let Some(host) = self.host.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
            return false;
        };
        let mut watches = self.watches.lock().unwrap_or_else(|e| e.into_inner());
        if watches
            .get(&at.session)
            .is_some_and(|watch| watch.file != file)
        {
            watches.remove(&at.session);
        }
        if !watches.contains_key(&at.session) {
            let Some(watch) = Watch::new(host, at, file) else {
                return false;
            };
            watches.insert(at.session.clone(), watch);
        }
        let Some(watch) = watches.get_mut(&at.session) else {
            return false;
        };
        *watch.at.lock().unwrap_or_else(|e| e.into_inner()) = at.clone();
        for dir in dirs {
            if !watch.dirs.contains(dir)
                && dir.is_dir()
                && (watch.watcher.watch(dir, RecursiveMode::NonRecursive)).is_ok()
            {
                watch.dirs.push(dir.clone());
            }
        }
        true
    }

    /// 会话结束了：不盯了。
    pub fn drop(&self, session: &str) {
        (self.watches.lock().unwrap_or_else(|e| e.into_inner())).remove(session);
    }
}

impl Watch {
    fn new(host: Host, at: &At, file: &Path) -> Option<Watch> {
        let parent = file.parent()?.to_path_buf();
        let name = file.file_name()?.to_os_string();
        let shared = Arc::new(Mutex::new(at.clone()));
        let (told, beside) = (shared.clone(), parent.clone());
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
            let Ok(event) = event else {
                return;
            };
            if matches!(event.kind, EventKind::Access(_)) {
                return;
            }
            // 记录文件旁边别的会话的文件变了不算
            let ours = event.paths.iter().any(|path| {
                path.parent() != Some(beside.as_path())
                    || (path.file_name()).is_some_and(|other| {
                        other
                            .as_encoded_bytes()
                            .starts_with(name.as_encoded_bytes())
                    })
            });
            if ours {
                host.records_dirty(&told.lock().unwrap_or_else(|e| e.into_inner()));
            }
        })
        .ok()?;
        watcher.watch(&parent, RecursiveMode::NonRecursive).ok()?;
        Some(Watch {
            file: file.to_path_buf(),
            at: shared,
            watcher,
            dirs: Vec::new(),
        })
    }
}
