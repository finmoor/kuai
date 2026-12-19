//! 原生会话：对话底下是终端里各家原生的界面。kuaid 经插件协议（`fr_plugin`）问各家的 agent 实现：
//! 这个终端连着哪个对话、屏幕上是什么、记录里写了什么，合成对话推给客户端。
//!
//! - [`plugins`]：有哪些 agent 实现、起进程、握手、心跳、时限
//! - [`talk`]：一个终端里的一次运行连着的对话
//!
//! 现在是只读的那一半：认程序、认会话、读屏、读记录。往终端里写（发话、回答、改选项）还没有，
//! 设计见 `docs/design/native-chat/`。

mod plugins;
mod talk;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use anyhow::Result;
use fr_core::agent::{History, HistoryAsk};
use fr_core::i18n::tr;
use fr_core::program::Program;
use fr_core::protocol::ApiError;

pub use plugins::serve;
use plugins::{BEAT, Plugins};
use talk::Talk;

use crate::out::Outbox;
use crate::term::{Procs, Registry, Session};

/// 多久看一遍各个终端里在跑什么
const SCAN: Duration = Duration::from_secs(1);
/// 程序连着这么多次没找到才算退出了（进程表偶尔读不全）
const MISSES: u32 = 2;

struct Entry {
    talk: Arc<Talk>,
    missed: u32,
}

#[derive(Default)]
struct Inner {
    plugins: Arc<Plugins>,
    talks: Mutex<HashMap<String, Entry>>,
    /// 各终端里的程序运行过几次
    runs: Mutex<HashMap<String, u64>>,
    stop: AtomicBool,
}

/// 各个终端连着的对话。
#[derive(Clone, Default)]
pub struct Native(Arc<Inner>);

impl Native {
    /// 开始盯着 `terms` 里的终端：一个线程隔 [`SCAN`] 看一遍里面在跑什么，认得的 AI 程序各起一个
    /// [`Talk`]。会话列表里带上各终端连着的对话。
    pub fn start(&self, terms: &Registry) {
        let weak = Arc::downgrade(&self.0);
        terms.set_talks(Box::new(move |term| {
            let inner = weak.upgrade()?;
            let talks = inner.talks.lock().unwrap_or_else(|e| e.into_inner());
            talks.get(term)?.talk.brief()
        }));
        let (weak, terms) = (Arc::downgrade(&self.0), terms.clone());
        let spawned = std::thread::Builder::new()
            .name("native".into())
            .spawn(move || scan_loop(weak, terms));
        if let Err(err) = spawned {
            crate::daemon::log(&format!("起不了盯终端的线程：{err}"));
        }
    }

    fn talk(&self, term: &str) -> Result<Arc<Talk>> {
        let talks = self.0.talks.lock().unwrap_or_else(|e| e.into_inner());
        match talks.get(term) {
            Some(entry) => Ok(entry.talk.clone()),
            None => Err(ApiError::not_found(tr("该终端没有关联的对话")).into()),
        }
    }

    /// `chat.watch`（编号是终端的）：先推整份，之后推改动；这次运行结束时流结束。
    pub fn watch(&self, conn: u64, request: u64, term: &str, out: &Outbox) -> Result<()> {
        self.talk(term)?.watch(conn, request, out);
        Ok(())
    }

    pub fn unwatch(&self, conn: u64, request: Option<u64>) {
        let talks = self.0.talks.lock().unwrap_or_else(|e| e.into_inner());
        for entry in talks.values() {
            entry.talk.unwatch(conn, request);
        }
    }

    /// `chat.history`（编号是终端的）。
    pub fn history(&self, ask: &HistoryAsk) -> Result<History> {
        (self.talk(&ask.id)?.history(ask.before, ask.limit))
            .map_err(|err| anyhow::anyhow!(err.message))
    }

    /// 排查用：各终端现在认成了什么。
    pub fn inspect(&self, term: Option<&str>) -> serde_json::Value {
        let talks = self.0.talks.lock().unwrap_or_else(|e| e.into_inner());
        let mut list: Vec<serde_json::Value> = (talks.values())
            .filter(|entry| term.is_none_or(|term| entry.talk.term == term))
            .map(|entry| entry.talk.inspect())
            .collect();
        list.sort_by_key(|value| value["term"].as_str().map(str::to_string));
        serde_json::Value::Array(list)
    }

    /// 录样本用：一个终端现在的一屏和对它的判断。
    pub fn sample(&self, term: &str) -> Result<serde_json::Value> {
        let talk = self.talk(term)?;
        let (screen, view) =
            (talk.sample()).ok_or_else(|| anyhow::anyhow!(tr("尚未读取到该终端的画面")))?;
        Ok(serde_json::json!({
            "program": talk.program.id,
            "inspect": talk.inspect(),
            "screen": screen,
            "view": view,
        }))
    }

    pub fn stop_all(&self) {
        self.0.stop.store(true, Ordering::SeqCst);
        let mut talks = self.0.talks.lock().unwrap_or_else(|e| e.into_inner());
        for (_, entry) in talks.drain() {
            entry.talk.end();
        }
        self.0.plugins.stop_all();
    }
}

fn scan_loop(inner: Weak<Inner>, terms: Registry) {
    let mut beat = Instant::now();
    loop {
        std::thread::sleep(SCAN);
        let Some(inner) = inner.upgrade() else {
            return;
        };
        if inner.stop.load(Ordering::SeqCst) {
            return;
        }
        scan(&inner, &terms);
        if beat.elapsed() >= BEAT {
            beat = Instant::now();
            let used: HashSet<String> = {
                let talks = inner.talks.lock().unwrap_or_else(|e| e.into_inner());
                (talks.values())
                    .flat_map(|entry| entry.talk.plugins_used())
                    .collect()
            };
            inner.plugins.beat(&used);
        }
    }
}

/// 看一遍各个终端：里面起了认得的 AI 程序的开一个 [`Talk`]，程序退出、换了一个进程的结束原来的。
fn scan(inner: &Arc<Inner>, terms: &Registry) {
    let sessions = terms.all();
    // 没有终端时不拍进程表
    if sessions.is_empty()
        && inner
            .talks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    {
        return;
    }
    let procs = Procs::take();
    let mut found: HashMap<String, (Arc<Session>, Program, u32, Vec<String>)> = HashMap::new();
    for session in sessions {
        if let Some((program, pid, argv)) = detect(inner, &session, &procs) {
            found.insert(session.id.clone(), (session, program, pid, argv));
        }
    }
    let mut talks = inner.talks.lock().unwrap_or_else(|e| e.into_inner());
    talks.retain(|term, entry| {
        let same = (found.get(term)).is_some_and(|(_, program, pid, _)| {
            *program == entry.talk.program && *pid == entry.talk.pid
        });
        match same {
            true => entry.missed = 0,
            false => entry.missed += 1,
        }
        // 换了一个进程的马上结束原来的；找不到的多看一次
        let gone = !same && (found.contains_key(term) || entry.missed >= MISSES);
        if gone {
            entry.talk.end();
        }
        !gone
    });
    for (term, (session, program, pid, argv)) in found {
        if talks.contains_key(&term) {
            continue;
        }
        let run = {
            let mut runs = inner.runs.lock().unwrap_or_else(|e| e.into_inner());
            let run = runs.entry(term.clone()).or_insert(0);
            *run += 1;
            *run
        };
        let talk = Talk::new(&session, program, pid, argv, run, inner.plugins.clone());
        let worker = talk.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("talk-{term}"))
            .spawn(move || worker.run());
        match spawned {
            Ok(_) => {
                talks.insert(term, Entry { talk, missed: 0 });
            }
            Err(err) => crate::daemon::log(&format!("起不了终端 {term} 的线程：{err}")),
        }
    }
}

/// 这个终端里在跑哪家认得的 AI 程序、是哪个进程（它自己的那个，不是 shell 和包装脚本）。SSH 会话、
/// 休眠的、结束了的不看。
fn detect(inner: &Inner, session: &Session, procs: &Procs) -> Option<(Program, u32, Vec<String>)> {
    if session.ssh.is_some() || session.asleep().is_some() {
        return None;
    }
    let shell = session.shell_pid()?;
    let names = session.running(procs);
    let program = Program::of_names(names.iter().map(String::as_str))?;
    if !inner.plugins.knows(program.id) {
        return None;
    }
    // shell 下面的进程里，名字是这家的第一个（由近到远）
    crate::term::descendants(procs, shell)
        .into_iter()
        .find_map(|pid| {
            let name = crate::term::process_name(pid)?;
            (Program::by_bin(&name) == Some(program))
                .then(|| (program, pid, crate::term::process_args(pid)))
        })
}

#[cfg(test)]
mod tests;
