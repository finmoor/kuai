//! 要以管理员身份办的活。常驻进程没提权（本机 Kuai 起的）时注册不了开机触发器、写不了
//! `administrators_authorized_keys`，交给提权的进程去办（活的内容是 `W`：密码、公钥的改动；结果是 `R`）：
//!
//! - 提权的转接程序：管理员经 ssh 来的（ssh 会话本来就提权），或者以管理员身份运行的 Kuai 起的，
//!   一连上就来等活（不带编号领，[`Jobs::take`]）。
//! - 本机 Kuai 以管理员身份运行的 `kuai --logon-task <编号>`、`kuai --keys-task <编号>`（弹 UAC）：
//!   只领那一件。
//!
//! 领了的办完报结果（[`Jobs::finish`]），交活的等这个结果（[`Jobs::wait`]）。活只在内存里，过了期限
//! 没办完就算失败，连同密码删掉；清除密码时没领的删掉、领走的作废（[`Jobs::revoke_all`]）。

use crate::sync::{CondvarExt as _, LockExt as _};
use std::collections::HashMap;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use fr_core::i18n::tr;

/// 等的时候隔多久看一眼停没停
const TICK: Duration = Duration::from_millis(250);

pub struct Jobs<W, R = ()> {
    inner: Mutex<Inner<W, R>>,
    changed: Condvar,
}

impl<W, R> Default for Jobs<W, R> {
    fn default() -> Self {
        Jobs {
            inner: Mutex::new(Inner {
                jobs: HashMap::new(),
                brokers: 0,
            }),
            changed: Condvar::new(),
        }
    }
}

struct Inner<W, R> {
    jobs: HashMap<String, Job<W, R>>,
    /// 在等活的转接程序
    brokers: usize,
}

struct Job<W, R> {
    /// 活的内容（密码这样的领走、作废、过期就清掉）
    work: W,
    /// 转接程序能领；不然只给拿着编号来领的
    open: bool,
    state: State<R>,
    deadline: Instant,
    /// 领走以后作废了（清除了密码、交活的不等了）：报结果时删掉，不留给谁
    void: bool,
}

enum State<R> {
    Waiting,
    Taken,
    Done(Result<R, String>),
}

impl<W: Default, R: Clone> Jobs<W, R> {
    /// 交一件活，`ttl` 以内办完。返回它的编号。
    pub fn submit(&self, work: W, open: bool, ttl: Duration) -> String {
        let token = fr_core::askpass::random_token();
        let job = Job {
            work,
            open,
            state: State::Waiting,
            deadline: Instant::now() + ttl,
            void: false,
        };
        let mut inner = self.inner.locked();
        purge(&mut inner);
        inner.jobs.insert(token.clone(), job);
        drop(inner);
        self.changed.notify_all();
        token
    }

    /// 领活：有编号的领那一件（没有、已被领走是 None）；没编号的等下一件转接程序能领的，`stopped`
    /// 了不等。返回编号和活的内容。
    pub fn take(&self, token: Option<&str>, stopped: &dyn Fn() -> bool) -> Option<(String, W)> {
        let mut inner = self.inner.locked();
        purge(&mut inner);
        if let Some(token) = token {
            let job = inner.jobs.get_mut(token)?;
            if !matches!(job.state, State::Waiting) || job.deadline <= Instant::now() {
                return None;
            }
            job.state = State::Taken;
            // 领走就不留：之后谁也用不着，免得过期、断开时还留在内存里
            return Some((token.to_string(), std::mem::take(&mut job.work)));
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
                break Some((token.clone(), std::mem::take(&mut job.work)));
            }
            if stopped() {
                break None;
            }
            inner = self.changed.wait_timeout_locked(inner, TICK).0;
        };
        inner.brokers -= 1;
        taken
    }

    /// 有没有转接程序在等活；没有的话最多等 `wait` 看有没有来的。
    pub fn broker(&self, wait: Duration) -> bool {
        let deadline = Instant::now() + wait;
        let mut inner = self.inner.locked();
        while inner.brokers == 0 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            inner = self.changed.wait_timeout_locked(inner, left.min(TICK)).0;
        }
        true
    }

    /// 领了活的报结果。返回这件活是不是已经作废了（[`Self::revoke_all`]）：作废的办成了要撤回。
    pub fn finish(&self, token: &str, result: Result<R, String>) -> bool {
        let mut inner = self.inner.locked();
        let void = inner.jobs.get(token).is_some_and(|job| job.void);
        match void {
            true => {
                inner.jobs.remove(token);
            }
            false => {
                if let Some(job) = inner.jobs.get_mut(token) {
                    job.state = State::Done(result);
                }
            }
        }
        drop(inner);
        self.changed.notify_all();
        void
    }

    /// 清除密码时：没领的删掉，领走了的作废（办完报结果时由报结果的撤回）。
    pub fn revoke_all(&self) {
        let mut inner = self.inner.locked();
        inner
            .jobs
            .retain(|_, job| matches!(job.state, State::Taken));
        for job in inner.jobs.values_mut() {
            job.void = true;
            job.work = W::default();
        }
        drop(inner);
        self.changed.notify_all();
    }

    /// 清掉过期的（连同密码）。
    pub fn sweep(&self) {
        purge(&mut self.inner.locked());
    }

    /// 不办了（UAC 里点了取消）：没领走的删掉。
    pub fn cancel(&self, token: &str) {
        let mut inner = self.inner.locked();
        if inner
            .jobs
            .get(token)
            .is_some_and(|job| matches!(job.state, State::Waiting))
        {
            inner.jobs.remove(token);
        }
    }

    /// 等这件活的结果（拿到以后删掉它）。过了期限还没办完是失败；`stopped` 了不等。
    pub fn wait(&self, token: &str, stopped: &dyn Fn() -> bool) -> Result<R, String> {
        let mut inner = self.inner.locked();
        loop {
            let Some(job) = inner.jobs.get(token) else {
                return Err(tr("操作已失效。请重试。").to_string());
            };
            if let State::Done(result) = &job.state {
                let result = result.clone();
                inner.jobs.remove(token);
                return result;
            }
            if job.void {
                return Err(tr("操作已失效。请重试。").to_string());
            }
            if job.deadline <= Instant::now() {
                inner.jobs.remove(token);
                return Err(tr("等待超时").to_string());
            }
            // 交活的不等了（断开了）：没领的连同密码删掉，领走了的作废
            if stopped() {
                match job.state {
                    State::Waiting => {
                        inner.jobs.remove(token);
                    }
                    _ => {
                        if let Some(job) = inner.jobs.get_mut(token) {
                            job.void = true;
                            job.work = W::default();
                        }
                    }
                }
                return Err(tr("已取消").to_string());
            }
            inner = self.changed.wait_timeout_locked(inner, TICK).0;
        }
    }
}

/// 过了期限的活连同密码删掉（领走了还没报结果的留着等结果，密码先清掉）。
fn purge<W: Default, R>(inner: &mut Inner<W, R>) {
    let now = Instant::now();
    inner
        .jobs
        .retain(|_, job| job.deadline > now || matches!(job.state, State::Taken));
    for job in inner.jobs.values_mut().filter(|job| job.deadline <= now) {
        job.work = W::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const TTL: Duration = Duration::from_secs(30);

    fn s(text: &str) -> String {
        text.to_string()
    }

    #[test]
    fn 带编号的领那一件_办完交活的拿到结果() {
        let jobs = Jobs::<String>::default();
        let token = jobs.submit(s("pw"), false, TTL);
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
        let jobs = Arc::new(Jobs::<String>::default());
        // 只给拿编号来领的：转接程序领不到
        let mine = jobs.submit(s("local"), false, TTL);
        let broker = {
            let jobs = jobs.clone();
            std::thread::spawn(move || jobs.take(None, &|| false))
        };
        assert!(jobs.broker(Duration::from_secs(5)), "转接程序在等活");
        let open = jobs.submit(s("remote"), true, TTL);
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
    fn 清除密码时_没领的删掉_领走的办完要撤回() {
        let jobs = Jobs::<String>::default();
        let waiting = jobs.submit(s("a"), false, TTL);
        let taken = jobs.submit(s("b"), false, TTL);
        assert!(jobs.take(Some(&taken), &|| false).is_some());
        jobs.revoke_all();
        assert_eq!(jobs.take(Some(&waiting), &|| false), None);
        assert!(jobs.wait(&taken, &|| false).is_err());
        // 领走的报结果：作废了，要撤回；记录不留
        assert!(jobs.finish(&taken, Ok(())));
        assert!(jobs.inner.locked().jobs.is_empty());
    }

    #[test]
    fn 交活的不等了_没领的连密码一起删掉() {
        let jobs = Jobs::<String>::default();
        let token = jobs.submit(s("pw"), false, TTL);
        assert!(jobs.wait(&token, &|| true).is_err());
        assert!(jobs.inner.locked().jobs.is_empty());
        // 过了期限的，下一次交活、领活时删掉
        let old = jobs.submit(s("old"), true, Duration::from_millis(20));
        std::thread::sleep(Duration::from_millis(40));
        jobs.submit(s("new"), true, TTL);
        assert!(!jobs.inner.locked().jobs.contains_key(&old));
    }

    #[test]
    fn 过了期限没办完算失败() {
        let jobs = Jobs::<String>::default();
        let token = jobs.submit(s("pw"), true, Duration::from_millis(50));
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(jobs.take(Some(&token), &|| false), None);
        assert!(jobs.wait(&token, &|| false).is_err());
    }
}
