//! 锁中毒了也接着用。
//!
//! 标准库的锁在持锁的线程 panic 以后「中毒」，之后谁再拿都得到一个错误；原来到处是
//! `lock().unwrap()`，一个线程出事，后面每个拿这把锁的线程跟着 panic，一路传开，
//! 最坏把整个常驻进程（连同所有终端会话）带走。
//!
//! 这里的写法拿到中毒的锁也照常用里面的数据（`parking_lot` 的锁本来就不中毒，是同一个意思）：
//! 出事的那个线程半路改了一半的数据，比一连串线程跟着死、会话全丢要好得多。panic 本身照样记在
//! 常驻进程的日志里。

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError, WaitTimeoutResult};
use std::time::Duration;

/// [`Mutex::lock`]，中毒了也拿到。
pub trait LockExt<T: ?Sized> {
    fn locked(&self) -> MutexGuard<'_, T>;
}

impl<T: ?Sized> LockExt<T> for Mutex<T> {
    fn locked(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// [`Condvar`] 的等待，锁中毒了也接着等。
pub trait CondvarExt {
    fn wait_locked<'a, T>(&self, guard: MutexGuard<'a, T>) -> MutexGuard<'a, T>;
    fn wait_timeout_locked<'a, T>(
        &self,
        guard: MutexGuard<'a, T>,
        timeout: Duration,
    ) -> (MutexGuard<'a, T>, WaitTimeoutResult);
}

impl CondvarExt for Condvar {
    fn wait_locked<'a, T>(&self, guard: MutexGuard<'a, T>) -> MutexGuard<'a, T> {
        self.wait(guard).unwrap_or_else(PoisonError::into_inner)
    }

    fn wait_timeout_locked<'a, T>(
        &self,
        guard: MutexGuard<'a, T>,
        timeout: Duration,
    ) -> (MutexGuard<'a, T>, WaitTimeoutResult) {
        self.wait_timeout(guard, timeout)
            .unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn 持锁的线程_panic_以后锁还能用() {
        let shared = Arc::new(Mutex::new(vec![1]));
        let poisoner = shared.clone();
        let died = std::thread::spawn(move || {
            let mut list = poisoner.locked();
            list.push(2);
            panic!("故意的");
        })
        .join();
        assert!(died.is_err());
        assert!(shared.is_poisoned(), "标准库的锁这时已经中毒");
        // 原来的写法：lock().unwrap() 在这里跟着 panic
        let mut list = shared.locked();
        assert_eq!(*list, [1, 2], "出事前改的还在");
        list.push(3);
        drop(list);
        assert_eq!(*shared.locked(), [1, 2, 3]);
    }

    #[test]
    fn 中毒的锁上_condvar_照常等和叫醒() {
        let pair = Arc::new((Mutex::new(false), Condvar::new()));
        let poisoner = pair.clone();
        let _ = std::thread::spawn(move || {
            let _held = poisoner.0.locked();
            panic!("故意的");
        })
        .join();
        assert!(pair.0.is_poisoned());
        let waker = pair.clone();
        let woke = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            *waker.0.locked() = true;
            waker.1.notify_all();
        });
        let mut ready = pair.0.locked();
        while !*ready {
            ready = pair.1.wait_locked(ready);
        }
        drop(ready);
        let (guard, timeout) = pair
            .1
            .wait_timeout_locked(pair.0.locked(), Duration::from_millis(10));
        assert!(*guard && timeout.timed_out());
        woke.join().unwrap();
    }
}
