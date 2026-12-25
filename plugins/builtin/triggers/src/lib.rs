//! 触发器：盯着一样东西，变了就告诉 kuaid「该运行了」（`trigger.fired`），盯不了了说原因
//! （`trigger.state`）。盯文件、目录的见 [`file`]，盯远程仓库的见 [`git`]。

mod file;
mod git;

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use fr_core::form::Values;
use fr_plugin::proto::{
    Initialize, Initialized, Lanes, TriggerFired, TriggerUnwatch, TriggerWatch,
};
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::{Agent, Builtin, Host, Reply};
use serde_json::Value;

/// 清单（`plugin.toml`）。
pub const MANIFEST: &str = include_str!("../plugin.toml");

/// 编进 kuaid 的。
pub const PLUGINS: &[Builtin] = &[Builtin {
    manifest: MANIFEST,
    icons: &[],
    agent: || Triggers::new(),
    shelf: false,
}];

/// 告诉 kuaid 的。
#[derive(Debug, Clone, PartialEq)]
pub enum News {
    /// 该运行了：原因，改动的时刻（1970 年以来的毫秒，不知道是 None）
    Fired(String, Option<u64>),
    /// 出了问题；None 是又好了
    State(Option<RpcError>),
}

/// 往哪报（`key`、什么事）：真的是 kuaid，测试里是一个通道。
type Tell = Arc<dyn Fn(&str, News) + Send + Sync>;

/// 盯着的一个。
struct Watched {
    key: String,
    tell: Tell,
    stop: AtomicBool,
    /// 上次说的问题：一样的不重说
    trouble: Mutex<Option<RpcError>>,
    /// 攒着、还没报的改动（盯文件的）
    changed: Mutex<Changes>,
}

/// 攒着的改动：是哪些，最近一次是什么时候（1970 年以来的毫秒）。
#[derive(Default)]
struct Changes {
    names: BTreeSet<String>,
    at: u64,
}

impl Watched {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    fn fired(&self, summary: &str, at: Option<u64>) {
        if !self.stopped() {
            (self.tell)(&self.key, News::Fired(summary.to_string(), at));
        }
    }

    fn state(&self, error: Option<RpcError>) {
        let mut trouble = locked(&self.trouble);
        if *trouble != error && !self.stopped() {
            *trouble = error.clone();
            (self.tell)(&self.key, News::State(error));
        }
    }

    /// 攒着的改动报一次；没有就不报。
    fn flush(&self) {
        let changed = std::mem::take(&mut *locked(&self.changed));
        if !changed.names.is_empty() {
            self.fired(&file::summary(&changed.names), Some(changed.at));
        }
    }
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default)]
pub struct Triggers {
    tell: Mutex<Option<Tell>>,
    /// 在盯的：`key` → 它
    watching: Mutex<HashMap<String, Arc<Watched>>>,
    /// 远程仓库上次看到的提交
    seen: Arc<git::Seen>,
}

impl Triggers {
    pub fn new() -> Arc<Triggers> {
        let data = std::env::var_os("KUAI_PLUGIN_DATA").map(PathBuf::from);
        Arc::new(Triggers {
            seen: Arc::new(git::Seen::open(data.as_deref())),
            ..Triggers::default()
        })
    }

    fn stop(&self, key: &str) {
        if let Some(watched) = locked(&self.watching).remove(key) {
            watched.stop.store(true, Ordering::SeqCst);
        }
    }
}

fn text<'a>(values: &'a Values, id: &str) -> Option<&'a str> {
    (values.get(id).and_then(Value::as_str))
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn invalid(zh: String, en: String) -> RpcError {
    RpcError::new(RpcError::INVALID_PARAMS, zh).en(en)
}

/// 没有这个路径。
fn missing(path: &Path) -> RpcError {
    let path = path.display();
    invalid(
        format!("路径不存在：{path}"),
        format!("Path not found: {path}"),
    )
}

/// 填的路径：`~` 换成主目录，要写全。
fn path(values: &Values, id: &str) -> Reply<PathBuf> {
    let typed = text(values, id)
        .ok_or_else(|| invalid(format!("没有填写 {id}"), format!("{id} is required")))?;
    let path = PathBuf::from(fr_core::clone::expand_home(typed, &fr_core::dir::home()));
    match path.is_absolute() {
        true => Ok(path),
        false => Err(invalid(
            format!("须为完整路径：{typed}"),
            format!("Must be a full path: {typed}"),
        )),
    }
}

impl Agent for Triggers {
    fn initialize(&self, _init: Initialize, host: Host) -> Initialized {
        let tell: Tell = Arc::new(move |key, news| match news {
            News::Fired(summary, at) => host.trigger_fired(&TriggerFired {
                key: key.to_string(),
                summary,
                at,
            }),
            News::State(error) => host.trigger_state(key, error),
        });
        *locked(&self.tell) = Some(tell);
        Initialized {
            protocol: fr_plugin::PROTOCOL,
            lanes: Lanes::default(),
            methods: None,
        }
    }

    fn trigger_watch(&self, watch: TriggerWatch) -> Reply<()> {
        let tell = (locked(&self.tell).clone())
            .ok_or_else(|| RpcError::other("还没有握手").en("Not initialized"))?;
        // 同一个 `key` 再来是换参数
        self.stop(&watch.key);
        let watched = Arc::new(Watched {
            key: watch.key.clone(),
            tell,
            stop: AtomicBool::default(),
            trouble: Mutex::default(),
            changed: Mutex::default(),
        });
        match watch.trigger.as_str() {
            "file" => file::watch(path(&watch.params, "path")?, watched.clone())?,
            "git" => {
                let repo = path(&watch.params, "repo")?;
                if !repo.is_dir() {
                    return Err(missing(&repo));
                }
                let poll = git::Poll::new(repo, &watch.params);
                git::watch(poll, self.seen.clone(), watched.clone())?;
            }
            _ => return Err(RpcError::unsupported()),
        }
        locked(&self.watching).insert(watch.key, watched);
        Ok(())
    }

    fn trigger_unwatch(&self, unwatch: TriggerUnwatch) -> Reply<()> {
        self.stop(&unwatch.key);
        // 不盯了的：以后再盯上从那时算起
        self.seen.forget(&unwatch.key);
        Ok(())
    }

    fn closing(&self) {
        for watched in locked(&self.watching).values() {
            watched.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::mpsc;
    use std::time::Duration;

    pub type Heard = mpsc::Receiver<(String, News)>;

    /// 往通道里报的；`data` 是数据目录。
    pub fn watching(data: Option<&Path>) -> (Triggers, Heard) {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let tell: Tell = Arc::new(move |key, news| {
            let _ = locked(&tx).send((key.to_string(), news));
        });
        let triggers = Triggers {
            tell: Mutex::new(Some(tell)),
            seen: Arc::new(git::Seen::open(data)),
            ..Triggers::default()
        };
        (triggers, rx)
    }

    pub fn watch(trigger: &str, pairs: &[(&str, Value)]) -> TriggerWatch {
        TriggerWatch {
            key: "k1".into(),
            trigger: trigger.into(),
            params: (pairs.iter())
                .map(|(id, value)| (id.to_string(), value.clone()))
                .collect(),
        }
    }

    /// 空的测试目录。
    pub fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kuai-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// 等下一件是该运行了，返回原因；中间的状态不算。
    pub fn fired(heard: &Heard, wait: Duration) -> Option<String> {
        fired_at(heard, wait).map(|(summary, _)| summary)
    }

    /// 同 [`fired`]，带上改动的时刻。
    pub fn fired_at(heard: &Heard, wait: Duration) -> Option<(String, Option<u64>)> {
        let until = std::time::Instant::now() + wait;
        loop {
            let left = until.saturating_duration_since(std::time::Instant::now());
            match heard.recv_timeout(left).ok()?.1 {
                News::Fired(summary, at) => return Some((summary, at)),
                News::State(_) => {}
            }
        }
    }

    #[test]
    fn 填得不对的不盯_说清哪里不对() {
        let (triggers, _heard) = watching(None);
        let refused = |trigger: &str, pairs: &[(&str, Value)]| {
            triggers.trigger_watch(watch(trigger, pairs)).unwrap_err()
        };
        let gone = std::env::temp_dir().join("kuai-no-such-path");
        let gone = json!(gone.to_string_lossy());
        let err = refused("file", &[("path", gone.clone())]);
        assert!(err.message.starts_with("路径不存在："));
        assert!(
            refused("git", &[("repo", gone)])
                .message
                .starts_with("路径不存在：")
        );
        assert_eq!(refused("file", &[]).message, "没有填写 path");
        let err = refused("file", &[("path", json!("src/a"))]);
        assert_eq!(err.message, "须为完整路径：src/a");
        assert!(refused("cron", &[]).is(RpcError::UNSUPPORTED));
        assert!(locked(&triggers.watching).is_empty());
    }

    #[test]
    fn 主目录下的可以用波浪号写() {
        let typed = |text: &str| [("path".to_string(), json!(text))].into();
        let home = PathBuf::from(fr_core::dir::home());
        assert_eq!(path(&typed("~"), "path").unwrap(), home);
        assert_eq!(path(&typed(" ~/a "), "path").unwrap(), home.join("a"));
    }
}
