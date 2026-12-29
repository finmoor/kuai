//! 起程序才问得到的（能选什么 `chat.caps`、模型列表 `models.list`）：问一次要几秒，存着。
//!
//! - 存着的马上给，过了 [`FRESH`] 的同时在后台重问，回答里写明 `stale`；要新的再来问一次「等重问的」。
//! - 存在磁盘上，常驻进程重启了也不用等。命令里可能写着密钥，键存的是摘要。
//! - 同一个键同时只问一次。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 存着的多久以内不重问
const FRESH: Duration = Duration::from_secs(600);
/// 文件里最多留几份，旧的先丢
const LIMIT: usize = 64;

/// 要哪种。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    /// 存着的就行，过期的后台重问；没有的现在问
    Quick,
    /// 过期的等重问完；没问成照存着的
    Settled,
    /// 现在重问，没问成报错
    Fresh,
}

impl Want {
    /// 请求里写的 `refresh`、`wait`。
    pub fn of(refresh: bool, wait: bool) -> Want {
        match (refresh, wait) {
            (true, _) => Want::Fresh,
            (false, true) => Want::Settled,
            (false, false) => Want::Quick,
        }
    }
}

struct Row<T> {
    value: T,
    /// 什么时候问到的（Unix 秒）；0 是要重问
    at: u64,
    /// 这个进程里什么时候问到的
    landed: Option<Instant>,
}

impl<T> Row<T> {
    fn age(&self) -> Duration {
        // 时钟往回拨过的当旧的
        let now = now_secs();
        Duration::from_secs(now.checked_sub(self.at).unwrap_or(now))
    }
}

struct State<T> {
    path: Option<PathBuf>,
    rows: HashMap<String, Row<T>>,
    asking: HashSet<String>,
    /// [`Kept::expire`] 过几次：之前开始问的，问到了也当旧的
    epoch: u64,
}

pub struct Kept<T> {
    state: Mutex<State<T>>,
    done: Condvar,
    saving: Mutex<()>,
}

impl<T> Default for Kept<T> {
    fn default() -> Kept<T> {
        Kept {
            state: Mutex::new(State {
                path: None,
                rows: HashMap::new(),
                asking: HashSet::new(),
                epoch: 0,
            }),
            done: Condvar::new(),
            saving: Mutex::new(()),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Saved {
    /// 哪一版 kuaid 问的：换了版本，读法可能变了
    version: String,
    rows: HashMap<String, SavedRow>,
}

#[derive(Serialize, Deserialize)]
struct SavedRow {
    at: u64,
    value: Value,
}

/// 正在问的记号：问完、崩了都去掉，等着的才走得下去。
struct Asking<'a, T>(&'a Kept<T>, &'a str);

impl<T> Drop for Asking<'_, T> {
    fn drop(&mut self) {
        self.0.lock().asking.remove(self.1);
        self.0.done.notify_all();
    }
}

impl<T> Kept<T> {
    fn lock(&self) -> MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 存着的，不管多旧。
    pub fn peek<R>(&self, key: &str, look: impl FnOnce(&T) -> R) -> Option<R> {
        self.lock()
            .rows
            .get(&digest(key))
            .map(|row| look(&row.value))
    }

    /// 存着的问到多久了；没有是 None。
    pub fn age(&self, key: &str) -> Option<Duration> {
        self.lock().rows.get(&digest(key)).map(Row::age)
    }

    /// 存着的都当旧的：下次用到时重问。
    pub fn expire(&self) {
        let mut state = self.lock();
        state.epoch += 1;
        state.rows.values_mut().for_each(|row| row.at = 0);
    }
}

impl<T: Clone + Serialize + DeserializeOwned + Send + 'static> Kept<T> {
    /// 读上次存的，以后存到 `path`。已经问到的不动。
    pub fn load(&self, path: PathBuf) {
        let saved = (std::fs::read(&path).ok())
            .and_then(|bytes| serde_json::from_slice::<Saved>(&bytes).ok());
        let mut state = self.lock();
        state.path = Some(path);
        let Some(saved) = saved else {
            return;
        };
        let same = saved.version == env!("CARGO_PKG_VERSION");
        for (key, row) in saved.rows {
            if let Ok(value) = serde_json::from_value(row.value) {
                state.rows.entry(key).or_insert(Row {
                    value,
                    at: if same { row.at } else { 0 },
                    landed: None,
                });
            }
        }
    }

    /// 问 `key`，`ask` 是怎么问。回问到的，和它是不是旧的（后台正在重问，见 [`Want::Quick`]）。
    pub fn get(
        self: &Arc<Self>,
        key: &str,
        want: Want,
        ask: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Result<(T, bool)> {
        let key = digest(key);
        let called = Instant::now();
        let mut waited = false;
        let mut state = self.lock();
        loop {
            let busy = state.asking.contains(&key);
            if let Some(row) = state.rows.get(&key) {
                let old = row.age() >= FRESH;
                let landed = row.landed.is_some_and(|at| at >= called);
                let given = match want {
                    // 等着的时候别人问到了
                    _ if landed && !old => Some(false),
                    Want::Quick => Some(old || busy),
                    Want::Settled if !busy && (waited || !old) => Some(false),
                    _ => None,
                };
                if let Some(stale) = given {
                    let value = row.value.clone();
                    if stale && !busy {
                        state.asking.insert(key.clone());
                        drop(state);
                        self.ask_behind(key, ask);
                    }
                    return Ok((value, stale));
                }
            }
            if !busy {
                break;
            }
            waited = true;
            state = self.done.wait(state).unwrap_or_else(|e| e.into_inner());
        }
        state.asking.insert(key.clone());
        drop(state);
        match self.ask(&key, ask) {
            Ok(value) => Ok((value, false)),
            Err(err) => match (want, self.lock().rows.get(&key)) {
                (Want::Settled, Some(row)) => Ok((row.value.clone(), false)),
                _ => Err(err),
            },
        }
    }

    fn ask_behind(self: &Arc<Self>, key: String, ask: impl FnOnce() -> Result<T> + Send + 'static) {
        let (kept, own) = (self.clone(), key.clone());
        let spawned = std::thread::Builder::new()
            .name("kept-ask".into())
            .spawn(move || {
                if let Err(err) = kept.ask(&own, ask) {
                    crate::daemon::log(&format!("Could not refresh available options in the background, using saved options: {err:#}"));
                }
            });
        if spawned.is_err() {
            drop(Asking(self, &key));
        }
    }

    /// 去问、存下。`asking` 里已经记上了。
    fn ask(&self, key: &str, ask: impl FnOnce() -> Result<T>) -> Result<T> {
        let _asking = Asking(self, key);
        let epoch = self.lock().epoch;
        let value = ask()?;
        let mut state = self.lock();
        let at = match state.epoch == epoch {
            true => now_secs(),
            false => 0,
        };
        let row = Row {
            value: value.clone(),
            at,
            landed: Some(Instant::now()),
        };
        state.rows.insert(key.to_string(), row);
        drop(state);
        self.save();
        Ok(value)
    }

    fn save(&self) {
        let _saving = self.saving.lock().unwrap_or_else(|e| e.into_inner());
        let (path, saved) = {
            let state = self.lock();
            let Some(path) = state.path.clone() else {
                return;
            };
            let mut rows: Vec<_> = state.rows.iter().collect();
            rows.sort_by_key(|(_, row)| std::cmp::Reverse(row.at));
            let rows = (rows.into_iter().take(LIMIT))
                .filter_map(|(key, row)| {
                    let value = serde_json::to_value(&row.value).ok()?;
                    Some((key.clone(), SavedRow { at: row.at, value }))
                })
                .collect();
            let version = env!("CARGO_PKG_VERSION").to_string();
            (path, Saved { version, rows })
        };
        let temp = path.with_extension("tmp");
        let written = serde_json::to_vec(&saved)
            .map_err(std::io::Error::from)
            .and_then(|bytes| std::fs::write(&temp, bytes))
            .and_then(|()| std::fs::rename(&temp, &path));
        if let Err(err) = written {
            crate::daemon::log(&format!("Could not save {}: {err}", path.display()));
        }
    }
}

fn digest(key: &str) -> String {
    use sha2::Digest as _;
    let sum = sha2::Sha256::digest(key.as_bytes());
    sum.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::mpsc;

    use anyhow::bail;

    use super::*;

    fn kept() -> Arc<Kept<String>> {
        Arc::default()
    }

    fn say(text: &str) -> impl FnOnce() -> Result<String> + Send + 'static {
        let text = text.to_string();
        move || Ok(text)
    }

    fn never() -> Result<String> {
        panic!("不该去问")
    }

    #[test]
    fn 存着的马上给_过期的后台重问_等它的拿到新的() {
        let kept = kept();
        assert_eq!(
            kept.get("a", Want::Quick, say("一")).unwrap(),
            ("一".into(), false)
        );
        assert_eq!(
            kept.get("a", Want::Quick, never).unwrap(),
            ("一".into(), false)
        );
        kept.expire();
        let (go, wait) = mpsc::channel::<()>();
        let asked = kept.get("a", Want::Quick, move || {
            wait.recv().unwrap();
            Ok("二".into())
        });
        assert_eq!(asked.unwrap(), ("一".into(), true));
        // 正在重问：别人来也是旧的，不再问一遍
        assert_eq!(
            kept.get("a", Want::Quick, never).unwrap(),
            ("一".into(), true)
        );
        let waiting = {
            let kept = kept.clone();
            std::thread::spawn(move || kept.get("a", Want::Settled, never).unwrap())
        };
        go.send(()).unwrap();
        assert_eq!(waiting.join().unwrap(), ("二".into(), false));
    }

    #[test]
    fn 重问没成_照存着的_点重新读取的报错() {
        let kept = kept();
        kept.get("a", Want::Quick, say("一")).unwrap();
        kept.expire();
        let settled = kept.get("a", Want::Settled, || bail!("断网"));
        assert_eq!(settled.unwrap(), ("一".into(), false));
        let fresh = kept.get("a", Want::Fresh, || bail!("断网"));
        assert_eq!(fresh.unwrap_err().to_string(), "断网");
        assert!(kept.get("b", Want::Quick, || bail!("没装")).is_err());
        assert_eq!(kept.get("b", Want::Quick, say("装了")).unwrap().0, "装了");
    }

    #[test]
    fn 同时来的只问一次_问的崩了别的接着问() {
        let kept = kept();
        let count = Arc::new(AtomicU32::new(0));
        let all: Vec<_> = (0..4)
            .map(|_| {
                let (kept, count) = (kept.clone(), count.clone());
                std::thread::spawn(move || {
                    kept.get("a", Want::Fresh, move || {
                        count.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(300));
                        Ok("好".into())
                    })
                })
            })
            .collect();
        for one in all {
            assert_eq!(one.join().unwrap().unwrap().0, "好");
        }
        assert_eq!(count.load(Ordering::SeqCst), 1);
        let broken = {
            let kept = kept.clone();
            std::thread::spawn(move || kept.get("b", Want::Quick, || panic!("插件崩了")))
        };
        assert!(broken.join().is_err());
        assert_eq!(kept.get("b", Want::Quick, say("好")).unwrap().0, "好");
    }

    #[test]
    fn 存到磁盘_换了版本的当旧的_命令不写进文件() {
        let dir = std::env::temp_dir().join(format!("kuai-kept-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("caps.json");
        let first = kept();
        first.load(path.clone());
        (first.get("TOKEN=secret claude", Want::Quick, say("一"))).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("secret"));
        let second = kept();
        second.load(path.clone());
        let got = second.get("TOKEN=secret claude", Want::Quick, never);
        assert_eq!(got.unwrap(), ("一".into(), false));
        std::fs::write(&path, text.replace(env!("CARGO_PKG_VERSION"), "0.0.1")).unwrap();
        let third = kept();
        third.load(path);
        let got = third.get("TOKEN=secret claude", Want::Quick, say("二"));
        assert_eq!(got.unwrap(), ("一".into(), true));
        let got = third.get("TOKEN=secret claude", Want::Settled, never);
        assert_eq!(got.unwrap().0, "二");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
