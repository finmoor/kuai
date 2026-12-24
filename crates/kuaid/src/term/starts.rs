//! 替人往终端里写：换程序前先停手（[`Starts::halt`]），写到一半的写完，后面的等着。
//!
//! 替人起的 AI 程序（`crate::conn` 的 `start`）各起到哪一步了也在这里：常驻进程升级时交给新程序，接着做。

use std::cell::Cell;
use std::collections::HashMap;
use std::marker::PhantomData;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::sync::{CondvarExt as _, LockExt as _};

#[derive(Default)]
pub struct Starts {
    /// 各终端到哪一步了
    kept: Mutex<HashMap<String, Value>>,
    gate: Arc<Gate>,
}

#[derive(Default)]
struct Gate {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    halted: bool,
    /// 正在写的有几处
    writing: usize,
}

thread_local! {
    /// 这个线程拿着几个 [`Writing`]：拿着的再拿不用等，不然停手等它写完，它等停手结束
    static HELD: Cell<usize> = const { Cell::new(0) };
}

/// 正在替人往终端里写，放掉是写完了。只能在拿到它的线程里放。
pub struct Writing(Arc<Gate>, PhantomData<*const ()>);

impl Drop for Writing {
    fn drop(&mut self) {
        HELD.set(HELD.get() - 1);
        self.0.state.locked().writing -= 1;
        self.0.changed.notify_all();
    }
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
        self.kept.locked().insert(term.to_string(), step);
    }

    pub fn get(&self, term: &str) -> Option<Value> {
        self.kept.locked().get(term).cloned()
    }

    pub fn all(&self) -> Vec<(String, Value)> {
        (self.kept.locked().iter())
            .map(|(term, step)| (term.clone(), step.clone()))
            .collect()
    }

    /// 起好了、不起了。
    pub fn done(&self, term: &str) {
        self.kept.locked().remove(term);
    }

    /// 要往终端里写了。正要换程序的等着，换成了就不写了。
    pub fn writing(&self) -> Writing {
        let held = HELD.get();
        let mut state = self.gate.state.locked();
        while state.halted && held == 0 {
            state = self.gate.changed.wait_locked(state);
        }
        state.writing += 1;
        HELD.set(held + 1);
        Writing(self.gate.clone(), PhantomData)
    }

    /// 替人起程序时往终端 `term` 里写：`act` 做完回到了哪一步，都做完了的是 None。写和记是一件事。
    pub fn act<R>(&self, term: &str, act: impl FnOnce() -> (R, Option<Value>)) -> R {
        let _writing = self.writing();
        let (done, step) = act();
        let mut kept = self.kept.locked();
        match step {
            Some(step) => kept.insert(term.to_string(), step),
            None => kept.remove(term),
        };
        done
    }

    /// 停手，最多等 `limit` 让在写的写完。没等到的是 false。
    pub fn halt(&self, limit: Duration) -> bool {
        let since = Instant::now();
        let mut state = self.gate.state.locked();
        state.halted = true;
        while state.writing > 0 {
            let left = limit.saturating_sub(since.elapsed());
            if left.is_zero() {
                return false;
            }
            (state, _) = (self.gate.changed.wait_timeout(state, left))
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        true
    }

    /// 没换成：接着写。
    pub fn go(&self) {
        self.gate.state.locked().halted = false;
        self.gate.changed.notify_all();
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
                    // 已经停手了：写着的人自己再拿不等
                    drop(starts.writing());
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
