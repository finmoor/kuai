//! 一次性问答（`oneshot`）边做边报（`oneshot.output`）：答案写出来的一段段，和「还在做」。kuaid 五分钟没听到就不等了。

use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::serve::Host;

/// 一直有动静的程序，这么久没有就不等了：比 kuaid 的时限早一点，好说得出原因。
pub const STILL: Duration = Duration::from_secs(290);
/// 想的时候没有动静的程序，最多等这么久。这阵用 [`Said::blind`] 替它报着。
pub const BLIND: Duration = Duration::from_secs(15 * 60);
/// 多久报一次还在做
const BEAT: Duration = Duration::from_secs(30);
/// 写出来的字攒这么久报一次
const GATHER: Duration = Duration::from_millis(250);

/// 报这一次做到哪了。
pub struct Said {
    host: Option<Host>,
    key: String,
    /// 攒着没报的，上次是什么时候报的
    held: Mutex<(String, Instant)>,
}

impl Said {
    /// 在做请求的那个线程上建。`key` 是请求里的；没有的（旧的 kuaid）不报。
    pub fn new(key: &str) -> Said {
        Said {
            host: Host::here().filter(|_| !key.is_empty()),
            key: key.to_string(),
            held: Mutex::new((String::new(), Instant::now())),
        }
    }

    fn held(&self) -> MutexGuard<'_, (String, Instant)> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 攒够 `every` 这么久的报出去。
    fn tell(&self, held: &mut (String, Instant), every: Duration) {
        if held.1.elapsed() < every {
            return;
        }
        if let Some(host) = &self.host {
            host.oneshot_output(&self.key, &held.0);
        }
        held.0.clear();
        held.1 = Instant::now();
    }

    /// 答案接着写了 `text`；空的是还在做、没写字。
    pub fn heard(&self, text: &str) {
        let mut held = self.held();
        held.0.push_str(text);
        let every = match held.0.is_empty() {
            true => BEAT,
            false => GATHER,
        };
        self.tell(&mut held, every);
    }

    /// 做 `work` 的时候把攒着的字按时报出去，不等它接着写：一直有动静的程序用。
    pub fn during<T>(&self, work: impl FnOnce() -> T) -> T {
        self.beside(None, work)
    }

    /// 同上，没写字的时候也替它报还在做：想的时候没有动静的程序用。
    pub fn blind<T>(&self, work: impl FnOnce() -> T) -> T {
        self.beside(Some(BEAT / 2), work)
    }

    fn beside<T>(&self, beat: Option<Duration>, work: impl FnOnce() -> T) -> T {
        let (done, wait) = channel::<()>();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                while let Err(RecvTimeoutError::Timeout) = wait.recv_timeout(GATHER) {
                    let mut held = self.held();
                    match (held.0.is_empty(), beat) {
                        (false, _) => self.tell(&mut held, GATHER),
                        (true, Some(beat)) => self.tell(&mut held, beat),
                        (true, None) => {}
                    }
                }
            });
            let made = work();
            drop(done);
            made
        })
    }
}
