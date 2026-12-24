//! 替人起的 AI 程序（`crate::conn` 的 `start`）各起到哪一步了：常驻进程升级时交给新程序，接着做。
//!
//! 往终端里写、记下写到哪了是一件事：换程序前先停手（[`Starts::halt`]），写到一半的写完、记好，后面的等着。

use std::collections::HashMap;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::sync::{CondvarExt as _, LockExt as _};

#[derive(Default)]
pub struct Starts {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    /// 各终端到哪一步了
    kept: HashMap<String, Value>,
    halted: bool,
    /// 正在写的有几处
    acting: usize,
}

/// 交给新程序的一份（[`super::Frozen::start`]）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Started {
    /// 人在终端里敲过几次键（`Session::keystrokes`）
    #[serde(default)]
    pub keys: u64,
    #[serde(default)]
    pub step: Value,
}

impl Starts {
    pub fn keep(&self, term: &str, step: Value) {
        self.state.locked().kept.insert(term.to_string(), step);
    }

    pub fn get(&self, term: &str) -> Option<Value> {
        self.state.locked().kept.get(term).cloned()
    }

    pub fn all(&self) -> Vec<(String, Value)> {
        let state = self.state.locked();
        (state.kept.iter())
            .map(|(term, step)| (term.clone(), step.clone()))
            .collect()
    }

    /// 起好了、不起了。
    pub fn done(&self, term: &str) {
        self.state.locked().kept.remove(term);
    }

    /// 往终端 `term` 里写：`act` 做完回到了哪一步，都做完了的是 None。正要换程序的等着，换成了就不写了。
    pub fn act<R>(&self, term: &str, act: impl FnOnce() -> (R, Option<Value>)) -> R {
        let mut state = self.state.locked();
        while state.halted {
            state = self.changed.wait_locked(state);
        }
        state.acting += 1;
        drop(state);
        let (done, step) = act();
        let mut state = self.state.locked();
        state.acting -= 1;
        match step {
            Some(step) => state.kept.insert(term.to_string(), step),
            None => state.kept.remove(term),
        };
        drop(state);
        self.changed.notify_all();
        done
    }

    /// 停手，最多等 `limit` 让在写的写完。没等到的是 false。
    pub fn halt(&self, limit: Duration) -> bool {
        let since = Instant::now();
        let mut state = self.state.locked();
        state.halted = true;
        while state.acting > 0 {
            let left = limit.saturating_sub(since.elapsed());
            if left.is_zero() {
                return false;
            }
            (state, _) = (self.changed.wait_timeout(state, left))
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        true
    }

    /// 没换成：接着写。
    pub fn go(&self) {
        self.state.locked().halted = false;
        self.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use serde_json::json;

    use super::*;

    #[test]
    fn 换程序前写到一半的写完_后面的等没换成再写() {
        let starts = Arc::new(Starts::default());
        starts.keep("t1", json!(1));
        let begun = Arc::new(AtomicBool::new(false));
        let first = std::thread::spawn({
            let (starts, begun) = (starts.clone(), begun.clone());
            move || {
                starts.act("t1", || {
                    begun.store(true, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(300));
                    ((), Some(json!(2)))
                })
            }
        });
        while !begun.load(Ordering::SeqCst) {
            std::thread::yield_now();
        }
        assert!(!starts.halt(Duration::from_millis(10)), "还在写");
        assert!(starts.halt(Duration::from_secs(20)));
        assert_eq!(starts.get("t1"), Some(json!(2)));
        let second = std::thread::spawn({
            let starts = starts.clone();
            move || starts.act("t1", || ((), None))
        });
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(starts.get("t1"), Some(json!(2)), "停手了还在写");
        starts.go();
        first.join().unwrap();
        second.join().unwrap();
        assert_eq!(starts.get("t1"), None);
    }
}
