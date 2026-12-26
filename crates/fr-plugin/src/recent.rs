//! 读过的文件（对话记录）解析好的内容：留着最近用的几份，别的放掉，下次用到再从头读。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// 至少留这么多份
const KEEP: usize = 8;
/// 这么久没用过才放掉：开着的对话一直在读
const IDLE: Duration = Duration::from_secs(600);

pub struct Recent<T> {
    /// 这个进程起来的时刻：[`Self::get`] 给的记号里带着它，进程重启以后旧的对不上
    boot: String,
    idle: Duration,
    kept: Mutex<(u64, HashMap<PathBuf, Kept<T>>)>,
}

struct Kept<T> {
    mark: String,
    used: Instant,
    item: Arc<Mutex<T>>,
}

impl<T> Default for Recent<T> {
    fn default() -> Recent<T> {
        let now = (SystemTime::now().duration_since(UNIX_EPOCH)).unwrap_or_default();
        Recent {
            boot: format!("{:x}", now.as_millis()),
            idle: IDLE,
            kept: Mutex::default(),
        }
    }
}

impl<T> Recent<T> {
    pub fn boot(&self) -> &str {
        &self.boot
    }

    /// `path` 的那一份（没有就用 `make` 建），和它的记号：放掉以后重建的是另一个记号，旧的游标对不上。
    pub fn get(&self, path: &Path, make: impl FnOnce() -> T) -> (String, Arc<Mutex<T>>) {
        let mut kept = self.kept.lock().unwrap_or_else(|e| e.into_inner());
        let (count, items) = &mut *kept;
        if let Some(own) = items.get_mut(path) {
            own.used = Instant::now();
            return (own.mark.clone(), own.item.clone());
        }
        while items.len() >= KEEP {
            let oldest = (items.iter())
                .filter(|(_, own)| Arc::strong_count(&own.item) == 1)
                .min_by_key(|(_, own)| own.used)
                .filter(|(_, own)| own.used.elapsed() >= self.idle)
                .map(|(path, _)| path.clone());
            let Some(path) = oldest else { break };
            items.remove(&path);
        }
        *count += 1;
        let own = Kept {
            mark: format!("{}.{count}", self.boot),
            used: Instant::now(),
            item: Arc::new(Mutex::new(make())),
        };
        let found = (own.mark.clone(), own.item.clone());
        items.insert(path.to_path_buf(), own);
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 只留最近的_放掉的重建换记号_刚用过的和正在用的不放() {
        let mut recent = Recent::<usize>::default();
        let get =
            |recent: &Recent<usize>, n: usize| recent.get(&PathBuf::from(n.to_string()), || n);
        // 都是刚用的：多了也留着
        let (first, held) = get(&recent, 0);
        for n in 1..=KEEP {
            get(&recent, n);
        }
        assert_eq!(recent.kept.lock().unwrap().1.len(), KEEP + 1);
        // 久了的放掉，正在用的 0 不放；1 重建，记号换了
        recent.idle = Duration::ZERO;
        let (again, _) = get(&recent, 0);
        assert_eq!(again, first);
        let before = get(&recent, 1).0;
        for n in 20..40 {
            get(&recent, n);
        }
        assert_eq!(recent.kept.lock().unwrap().1.len(), KEEP);
        assert_ne!(get(&recent, 1).0, before);
        assert_eq!(get(&recent, 0).0, first);
        drop(held);
    }
}
