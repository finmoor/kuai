//! 要以管理员身份办的活。常驻进程没提权（本机 Kuai 起的）时注册不了开机触发器，密码交给提权的
//! 进程去注册：
//!
//! - 提权的转接程序：管理员经 ssh 来的（ssh 会话本来就提权），或者以管理员身份运行的 Kuai 起的，
//!   一连上就来等活（不带编号领，[`Jobs::take`]）。
//! - 本机 Kuai 以管理员身份运行的 `kuai --logon-task <编号>`（弹 UAC）：只领那一件。
//!
//! 领了的办完报结果（[`Jobs::finish`]），交活的等这个结果（[`Jobs::wait`]）。活只在内存里，过了期限
//! 没办完就算失败。

use std::collections::HashMap;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use fr_core::i18n::tr;

/// 等的时候隔多久看一眼停没停
const TICK: Duration = Duration::from_millis(250);

#[derive(Default)]
pub struct Jobs {
    inner: Mutex<Inner>,
    changed: Condvar,
}

#[derive(Default)]
struct Inner {
    jobs: HashMap<String, Job>,
    /// 在等活的转接程序
    brokers: usize,
}

struct Job {
    password: String,
    /// 转接程序能领；不然只给拿着编号来领的
    open: bool,
    state: State,
    deadline: Instant,
}

enum State {
    Waiting,
    Taken,
    Done(Result<(), String>),
}

impl Jobs {
    /// 交一件活，`ttl` 以内办完。返回它的编号。
    pub fn submit(&self, password: &str, open: bool, ttl: Duration) -> String {
        let token = fr_core::askpass::random_token();
        let job = Job {
            password: password.to_string(),
            open,
            state: State::Waiting,
            deadline: Instant::now() + ttl,
        };
        self.inner.lock().unwrap().jobs.insert(token.clone(), job);
        self.changed.notify_all();
        token
    }

    /// 领活：有编号的领那一件（没有、已被领走是 None）；没编号的等下一件转接程序能领的，`stopped`
    /// 了不等。返回编号和密码。
    pub fn take(
        &self,
        token: Option<&str>,
        stopped: &dyn Fn() -> bool,
    ) -> Option<(String, String)> {
        let mut inner = self.inner.lock().unwrap();
        if let Some(token) = token {
            let job = inner.jobs.get_mut(token)?;
            if !matches!(job.state, State::Waiting) || job.deadline <= Instant::now() {
                return None;
            }
            job.state = State::Taken;
            return Some((token.to_string(), job.password.clone()));
        }
        inner.brokers += 1;
        self.changed.notify_all();
        let taken = loop {
            let now = Instant::now();
            let found = (inner.jobs.iter_mut()).find(|(_, job)| {
                job.open && matches!(job.state, State::Waiting) && job.deadline > now
            });
            if let Some((token, job)) = found {
                job.state = State::Taken;
                break Some((token.clone(), job.password.clone()));
            }
            if stopped() {
                break None;
            }
            inner = self.changed.wait_timeout(inner, TICK).unwrap().0;
        };
        inner.brokers -= 1;
        taken
    }

    /// 有没有转接程序在等活；没有的话最多等 `wait` 看有没有来的。
    pub fn broker(&self, wait: Duration) -> bool {
        let deadline = Instant::now() + wait;
        let mut inner = self.inner.lock().unwrap();
        while inner.brokers == 0 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            inner = self.changed.wait_timeout(inner, left.min(TICK)).unwrap().0;
        }
        true
    }

    /// 领了活的报结果。
    pub fn finish(&self, token: &str, result: Result<(), String>) {
        if let Some(job) = self.inner.lock().unwrap().jobs.get_mut(token) {
            job.state = State::Done(result);
        }
        self.changed.notify_all();
    }

    /// 不办了（UAC 里点了取消）：没领走的删掉。
    pub fn cancel(&self, token: &str) {
        let mut inner = self.inner.lock().unwrap();
        if inner
            .jobs
            .get(token)
            .is_some_and(|job| matches!(job.state, State::Waiting))
        {
            inner.jobs.remove(token);
        }
    }

    /// 等这件活的结果（拿到以后删掉它）。过了期限还没办完是失败；`stopped` 了不等。
    pub fn wait(&self, token: &str, stopped: &dyn Fn() -> bool) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        loop {
            let Some(job) = inner.jobs.get(token) else {
                return Err(tr("操作已失效。请重试。").to_string());
            };
            if let State::Done(result) = &job.state {
                let result = result.clone();
                inner.jobs.remove(token);
                return result;
            }
            if job.deadline <= Instant::now() {
                inner.jobs.remove(token);
                return Err(tr("等待超时").to_string());
            }
            if stopped() {
                return Err(tr("已取消").to_string());
            }
            inner = self.changed.wait_timeout(inner, TICK).unwrap().0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const TTL: Duration = Duration::from_secs(30);

    #[test]
    fn 带编号的领那一件_办完交活的拿到结果() {
        let jobs = Jobs::default();
        let token = jobs.submit("pw", false, TTL);
        assert_eq!(
            jobs.take(Some(&token), &|| false),
            Some((token.clone(), "pw".to_string()))
        );
        // 领走了的不能再领
        assert_eq!(jobs.take(Some(&token), &|| false), None);
        jobs.finish(&token, Err("密码不正确".into()));
        assert_eq!(jobs.wait(&token, &|| false), Err("密码不正确".into()));
        // 结果取走以后没了
        assert!(jobs.wait(&token, &|| false).is_err());
    }

    #[test]
    fn 转接程序只领它能领的_停了就不等() {
        let jobs = Arc::new(Jobs::default());
        // 只给拿编号来领的：转接程序领不到
        let mine = jobs.submit("local", false, TTL);
        let broker = {
            let jobs = jobs.clone();
            std::thread::spawn(move || jobs.take(None, &|| false))
        };
        assert!(jobs.broker(Duration::from_secs(5)), "转接程序在等活");
        let open = jobs.submit("remote", true, TTL);
        let taken = broker.join().unwrap();
        assert_eq!(taken, Some((open.clone(), "remote".to_string())));
        assert!(!jobs.broker(Duration::ZERO), "领到了就不算在等");
        jobs.finish(&open, Ok(()));
        assert_eq!(jobs.wait(&open, &|| false), Ok(()));
        // 停了：不等
        assert_eq!(jobs.take(None, &|| true), None);
        jobs.cancel(&mine);
        assert!(jobs.wait(&mine, &|| false).is_err());
    }

    #[test]
    fn 过了期限没办完算失败() {
        let jobs = Jobs::default();
        let token = jobs.submit("pw", true, Duration::from_millis(50));
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(jobs.take(Some(&token), &|| false), None);
        assert!(jobs.wait(&token, &|| false).is_err());
    }
}
