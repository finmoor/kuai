//! 搬 TCP 的字节（`net.open` 带 `window`）时的流量控制：一个方向上发出去、那头还没收下的不超过
//! `size` 字节。那头收下多少说多少（`ack`）；收得慢的不越积越多。

use std::sync::{Condvar, Mutex};

use crate::sync::{CondvarExt as _, LockExt as _};

/// 一个方向上最多有这么多没收下的
pub const SIZE: u64 = 4 << 20;

pub struct Window {
    size: u64,
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    /// 发出去、还没收下的
    out: u64,
    closed: bool,
}

impl Window {
    pub fn new(size: u64) -> Window {
        Window {
            size,
            state: Mutex::default(),
            changed: Condvar::new(),
        }
    }

    /// 要发 `count` 字节：等到放得下。不发了是 false。
    pub fn take(&self, count: usize) -> bool {
        let mut state = self.state.locked();
        while !state.closed && state.out > 0 && state.out + count as u64 > self.size {
            state = self.changed.wait_locked(state);
        }
        state.out += count as u64;
        !state.closed
    }

    /// 那头收下了 `count` 字节。
    pub fn give(&self, count: u64) {
        let mut state = self.state.locked();
        state.out = state.out.saturating_sub(count);
        self.changed.notify_all();
    }

    /// 到头了：等着的不再等。
    pub fn close(&self) {
        self.state.locked().closed = true;
        self.changed.notify_all();
    }
}

/// 收的一头：收下的攒够四分之一个窗口说一次。
pub struct Taken {
    size: u64,
    count: u64,
}

impl Taken {
    pub fn new(size: u64) -> Taken {
        Taken { size, count: 0 }
    }

    /// 又收下了 `count` 字节；该说了的返回这次说多少。
    pub fn add(&mut self, count: usize) -> Option<u64> {
        self.count += count as u64;
        (self.count >= self.size / 4).then(|| std::mem::take(&mut self.count))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn 没收下的满了就等_收下了接着发_到头了不等() {
        let window = Arc::new(Window::new(100));
        // 一块比窗口大的，没有别的在路上也放
        assert!(window.take(150));
        let (tx, rx) = mpsc::channel();
        let waiting = window.clone();
        std::thread::spawn(move || {
            for _ in 0..2 {
                let _ = tx.send(waiting.take(60));
            }
        });
        let wait = Duration::from_millis(100);
        assert!(rx.recv_timeout(wait).is_err());
        window.give(150);
        assert_eq!(rx.recv_timeout(wait * 20), Ok(true));
        assert!(rx.recv_timeout(wait).is_err());
        window.close();
        assert_eq!(rx.recv_timeout(wait * 20), Ok(false));

        let mut taken = Taken::new(100);
        assert_eq!(
            (taken.add(20), taken.add(10), taken.add(1)),
            (None, Some(30), None)
        );
    }
}
