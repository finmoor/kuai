//! 慢操作的登记（`operation.get`、`operation.wait`、`operation.cancel`，类型见
//! [`fr_core::operation`]）。发起的方法登记一个 [`Op`]、在后台做，马上回它现在的样子。客户端断开
//! 不取消；做完的留 [`KEEP`]，重连后还取得到。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use fr_core::exec::Killer;
use fr_core::i18n::tr;
use fr_core::operation::{ItemState, OpItem, Operation};

/// 做完的留这么久。
const KEEP: Duration = Duration::from_secs(600);

struct State {
    operation: Operation,
    /// 每变一次加一：`operation.wait` 看有没有新的
    version: u64,
    /// 什么时候做完的
    finished: Option<Instant>,
}

/// 一个在做（或做完了）的慢操作。
pub struct Op {
    state: Mutex<State>,
    changed: Condvar,
    cancel: AtomicBool,
    /// 各项正在跑的进程：取消时结束
    killers: Mutex<HashMap<usize, Killer>>,
}

impl Op {
    /// 现在的样子和版本。
    pub fn snapshot(&self) -> (Operation, u64) {
        let state = self.state.lock().unwrap();
        (state.operation.clone(), state.version)
    }

    /// 改第 `item` 项；各项都完了就记成做完。
    pub fn update(&self, item: usize, change: impl FnOnce(&mut OpItem)) {
        let mut state = self.state.lock().unwrap();
        if let Some(it) = state.operation.items.get_mut(item) {
            change(it);
        }
        state.version += 1;
        if !state.operation.done && state.operation.items.iter().all(|it| it.state.finished()) {
            state.operation.done = true;
            state.finished = Some(Instant::now());
        }
        self.changed.notify_all();
    }

    /// 这一项做完了：结果代码、一句话、失败时 git 的原话。
    pub fn finish(
        &self,
        item: usize,
        state: ItemState,
        outcome: &str,
        message: String,
        stderr: Option<String>,
    ) {
        self.update(item, |it| {
            it.state = state;
            it.outcome = Some(outcome.to_string());
            it.message = Some(message);
            it.stderr = stderr.filter(|text| !text.trim().is_empty());
            it.progress = None;
        });
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// 第 `item` 项开始做：还在等、没取消才改成「在做」，返回真；已经取消了（或者不在等）返回假，
    /// 不要做。和 [`Self::cancel`] 在同一把锁里，二者只有一个成：不会报了取消又开始做。
    pub fn begin(&self, item: usize) -> bool {
        let mut state = self.state.lock().unwrap();
        if self.cancelled() {
            return false;
        }
        match state.operation.items.get_mut(item) {
            Some(it) if it.state == ItemState::Waiting => it.state = ItemState::Running,
            _ => return false,
        }
        state.version += 1;
        self.changed.notify_all();
        true
    }

    /// 取消：还没开始的不做了，正在跑的结束它的进程。
    pub fn cancel(&self) {
        {
            // 标记和「没开始的记成取消」在同一把锁里做（见 `begin`）
            let mut state = self.state.lock().unwrap();
            self.cancel.store(true, Ordering::Relaxed);
            state.operation.cancelled = true;
            for it in (state.operation.items.iter_mut()).filter(|it| it.state == ItemState::Waiting)
            {
                it.state = ItemState::Cancelled;
                it.outcome = Some("cancelled".to_string());
                it.message = Some(tr("已取消").into());
                it.stderr = None;
                it.progress = None;
            }
            state.version += 1;
            if !state.operation.done && state.operation.items.iter().all(|it| it.state.finished()) {
                state.operation.done = true;
                state.finished = Some(Instant::now());
            }
            self.changed.notify_all();
        }
        let killers: Vec<Killer> = self
            .killers
            .lock()
            .unwrap()
            .drain()
            .map(|(_, k)| k)
            .collect();
        // Windows 上要起 taskkill，别挡着
        std::thread::spawn(move || killers.iter().for_each(Killer::kill));
    }

    /// 第 `item` 项正在跑的进程（取消时结束）；`None` 是跑完了。
    pub fn running(&self, item: usize, killer: Option<Killer>) {
        let mut killers = self.killers.lock().unwrap();
        match killer {
            Some(killer) if !self.cancelled() => {
                killers.insert(item, killer);
            }
            Some(killer) => {
                drop(killers);
                killer.kill();
            }
            None => {
                killers.remove(&item);
            }
        }
    }

    /// 等到做完或者 `timeout` 到了。
    pub fn wait_done(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let mut state = self.state.lock().unwrap();
        while !state.operation.done {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            state = self.changed.wait_timeout(state, left).unwrap().0;
        }
    }

    /// 等到比 `seen` 新、做完，或者 `timeout` 到了：回现在的样子和版本。
    pub fn wait(&self, seen: u64, timeout: Duration) -> (Operation, u64) {
        let deadline = Instant::now() + timeout;
        let mut state = self.state.lock().unwrap();
        while state.version <= seen && !state.operation.done {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            state = self.changed.wait_timeout(state, left).unwrap().0;
        }
        (state.operation.clone(), state.version)
    }
}

/// 登记着的慢操作。
#[derive(Default)]
pub struct Operations {
    next: AtomicU64,
    list: Mutex<Vec<Arc<Op>>>,
    /// 升级换程序前（[`Self::drain`]）：新登记的马上取消
    closing: AtomicBool,
}

impl Operations {
    /// 升级换程序前：不再接新的（新登记的马上取消），等在做的做完，最多 `wait`；到时还没完的取消
    /// （结束它们的 git 进程），再等一会儿收尾。返回是不是都完了；没完的话调 [`Self::reopen`]。
    /// 不等的话，多步的写可能只做了前几步，git 进程还在跑，新程序的写锁也管不到它。
    pub fn drain(&self, wait: Duration) -> bool {
        self.closing.store(true, Ordering::SeqCst);
        let open = || -> Vec<Arc<Op>> {
            let list = self.list.lock().unwrap();
            (list.iter())
                .filter(|op| !op.snapshot().0.done)
                .cloned()
                .collect()
        };
        let deadline = Instant::now() + wait;
        for op in open() {
            op.wait_done(deadline.saturating_duration_since(Instant::now()));
        }
        let left = open();
        for op in &left {
            op.cancel();
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        for op in &left {
            op.wait_done(deadline.saturating_duration_since(Instant::now()));
        }
        open().is_empty()
    }

    /// 没换成程序：照常接新的。
    pub fn reopen(&self) {
        self.closing.store(false, Ordering::SeqCst);
    }

    /// 登记一个：`kind` 是发起的方法，`targets` 一项一个。
    pub fn start(&self, kind: &str, targets: &[String]) -> Arc<Op> {
        let id = format!("o{}", self.next.fetch_add(1, Ordering::Relaxed) + 1);
        let items = (targets.iter())
            .map(|target| OpItem {
                target: target.clone(),
                ..OpItem::default()
            })
            .collect::<Vec<_>>();
        let done = items.is_empty();
        let op = Arc::new(Op {
            state: Mutex::new(State {
                operation: Operation {
                    id,
                    kind: kind.to_string(),
                    done,
                    cancelled: false,
                    items,
                },
                version: 0,
                finished: done.then(Instant::now),
            }),
            changed: Condvar::new(),
            cancel: AtomicBool::new(false),
            killers: Mutex::default(),
        });
        let mut list = self.list.lock().unwrap();
        list.retain(|op| {
            let state = op.state.lock().unwrap();
            state.finished.is_none_or(|at| at.elapsed() < KEEP)
        });
        list.push(op.clone());
        drop(list);
        // 正在升级：不开始（见 `drain`）
        if self.closing.load(Ordering::SeqCst) {
            op.cancel();
        }
        op
    }

    pub fn get(&self, id: &str) -> Option<Arc<Op>> {
        let list = self.list.lock().unwrap();
        (list.iter())
            .find(|op| op.state.lock().unwrap().operation.id == id)
            .cloned()
    }
}

/// 在后台把各项做完：最多 `parallel` 项一起，`work(第几项)` 做一项（自己调 [`Op::finish`]）。
pub fn run(op: Arc<Op>, parallel: usize, work: impl Fn(&Arc<Op>, usize) + Send + Sync + 'static) {
    let count = op.snapshot().0.items.len();
    let next = Arc::new(AtomicUsize::new(0));
    let work = Arc::new(work);
    for _ in 0..parallel.min(count) {
        let (op, next, work) = (op.clone(), next.clone(), work.clone());
        std::thread::spawn(move || {
            loop {
                let ix = next.fetch_add(1, Ordering::Relaxed);
                if ix >= count {
                    break;
                }
                // 取消了的不做（和取消是同一次转换，见 `Op::begin`）
                if !op.begin(ix) {
                    continue;
                }
                work(&op, ix);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 各项做完才算做完_取消时没开始的记成取消() {
        let ops = Operations::default();
        let op = ops.start("test", &["a".into(), "b".into()]);
        assert!(ops.get(&op.snapshot().0.id).is_some());
        op.finish(0, ItemState::Done, "fetched", "ok".into(), None);
        assert!(!op.snapshot().0.done);
        let (_, seen) = op.snapshot();
        op.cancel();
        let (now, version) = op.wait(seen, Duration::from_secs(1));
        assert!(version > seen);
        assert!(now.done && now.cancelled);
        assert_eq!(now.items[1].state, ItemState::Cancelled);
        assert!(now.failed());
    }

    #[test]
    fn 取消以后不再开始_报了取消不会又变成在做() {
        let ops = Operations::default();
        let op = ops.start("test", &["a".into(), "b".into()]);
        assert!(op.begin(0));
        assert!(!op.begin(0), "已经在做的不再开始");
        op.cancel();
        let now = op.snapshot().0;
        assert_eq!(now.items[0].state, ItemState::Running);
        assert_eq!(now.items[1].state, ItemState::Cancelled);
        assert!(!now.done, "在做的那项还没完");
        assert!(!op.begin(1));
        assert_eq!(op.snapshot().0.items[1].state, ItemState::Cancelled);
        op.finish(0, ItemState::Cancelled, "cancelled", "x".into(), None);
        assert!(op.snapshot().0.done);
        // 全都没开始就取消：马上做完
        let op = ops.start("test", &["a".into()]);
        op.cancel();
        assert!(op.snapshot().0.done && !op.begin(0));
    }

    #[test]
    fn 升级前等在做的写做完_期间新来的不做() {
        let ops = Operations::default();
        let op = ops.start("test", &["a".into()]);
        assert!(op.begin(0));
        let worker = {
            let op = op.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(200));
                op.finish(0, ItemState::Done, "done", String::new(), None);
            })
        };
        assert!(ops.drain(Duration::from_secs(5)));
        worker.join().unwrap();
        assert_eq!(op.snapshot().0.items[0].state, ItemState::Done);
        // 升级中新来的：马上取消，不开始
        let late = ops.start("test", &["b".into()]);
        assert!(late.snapshot().0.done && !late.begin(0));
        // 没换成：照常接
        ops.reopen();
        assert!(ops.start("test", &["c".into()]).begin(0));
    }

    #[test]
    fn 后台几项一起做() {
        let ops = Operations::default();
        let targets: Vec<String> = (0..5).map(|n| n.to_string()).collect();
        let op = ops.start("test", &targets);
        run(op.clone(), 2, |op, ix| {
            op.finish(ix, ItemState::Done, "done", format!("{ix}"), None)
        });
        let mut seen = 0;
        loop {
            let (now, version) = op.wait(seen, Duration::from_secs(5));
            seen = version;
            if now.done {
                assert!(now.items.iter().all(|it| it.state == ItemState::Done));
                break;
            }
        }
    }
}
