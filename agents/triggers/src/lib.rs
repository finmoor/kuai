//! 触发器：盯着一样东西，变了就告诉 kuaid「该运行了」（`trigger.fired`）。
//!
//! - `file`：一个文件，或一个目录连同子目录。改动停下 [`QUIET`] 以后报一次（一直在改的最多等
//!   [`LONGEST`]）；`.git` 里的不算。原因写改了的文件（相对盯的那个目录），多个写头一个和个数。
//! - `git`：隔几分钟问一次远程（`git ls-remote`），提交号变了报一次。头一次问到的只记下，不报。

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fr_core::form::Values;
use fr_plugin::proto::{Initialize, Initialized, Lanes, ScreenWants, TriggerUnwatch, TriggerWatch};
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::{Agent, Host, Reply};
use notify::{RecursiveMode, Watcher as _};
use serde_json::Value;

/// 清单（`plugin.toml`）。
pub const MANIFEST: &str = include_str!("../plugin.toml");

/// 改动停下这么久才报
const QUIET: Duration = Duration::from_secs(3);
/// 一直在改的最多等这么久
const LONGEST: Duration = Duration::from_secs(30);

/// 往哪报：真的是 kuaid，测试里是一个通道。
type Fire = Arc<dyn Fn(&str, &str) + Send + Sync>;

#[derive(Default)]
pub struct Triggers {
    fire: Mutex<Option<Fire>>,
    /// 在盯的：`key` → 停它的开关
    watching: Mutex<HashMap<String, Arc<AtomicBool>>>,
}

impl Triggers {
    pub fn new() -> Arc<Triggers> {
        Arc::new(Triggers::default())
    }

    /// 往 `fire` 报的（测试用）。
    pub fn with(fire: Fire) -> Triggers {
        Triggers {
            fire: Mutex::new(Some(fire)),
            watching: Mutex::default(),
        }
    }

    fn stop(&self, key: &str) {
        let stopped = (self.watching.lock().unwrap_or_else(|e| e.into_inner())).remove(key);
        if let Some(stop) = stopped {
            stop.store(true, Ordering::SeqCst);
        }
    }
}

fn text<'a>(values: &'a Values, id: &str) -> Option<&'a str> {
    (values.get(id).and_then(Value::as_str))
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn invalid(message: impl Into<String>) -> RpcError {
    RpcError::new(RpcError::INVALID_PARAMS, message)
}

impl Agent for Triggers {
    fn initialize(&self, _init: Initialize, host: Host) -> Initialized {
        let fire: Fire = Arc::new(move |key, summary| host.trigger_fired(key, summary));
        *self.fire.lock().unwrap_or_else(|e| e.into_inner()) = Some(fire);
        Initialized {
            protocol: fr_plugin::PROTOCOL,
            lanes: Lanes::default(),
            screen: ScreenWants::default(),
        }
    }

    fn trigger_watch(&self, watch: TriggerWatch) -> Reply<()> {
        let fire = (self.fire.lock().unwrap_or_else(|e| e.into_inner()).clone())
            .ok_or_else(|| RpcError::other("还没握手"))?;
        // 同一个 `key` 再来是换参数
        self.stop(&watch.key);
        let stop = Arc::new(AtomicBool::new(false));
        let key = watch.key.clone();
        match watch.trigger.as_str() {
            "file" => {
                let path = text(&watch.params, "path").ok_or_else(|| invalid("没填 path"))?;
                file(PathBuf::from(path), key.clone(), fire, stop.clone())?;
            }
            "git" => {
                let repo = text(&watch.params, "repo").ok_or_else(|| invalid("没填 repo"))?;
                if !Path::new(repo).is_dir() {
                    let err = invalid(format!("目录不存在：{repo}"));
                    return Err(err.en(format!("Directory not found: {repo}")));
                }
                let minutes = (watch.params.get("minutes").and_then(Value::as_f64))
                    .filter(|minutes| *minutes > 0.0)
                    .unwrap_or(5.0);
                let poll = Poll {
                    repo: PathBuf::from(repo),
                    remote: text(&watch.params, "remote")
                        .unwrap_or("origin")
                        .to_string(),
                    branch: text(&watch.params, "branch").unwrap_or("HEAD").to_string(),
                    every: Duration::from_secs_f64((minutes * 60.0).max(10.0)),
                };
                git(poll, key.clone(), fire, stop.clone());
            }
            _ => return Err(RpcError::unsupported()),
        }
        (self.watching.lock().unwrap_or_else(|e| e.into_inner())).insert(key, stop);
        Ok(())
    }

    fn trigger_unwatch(&self, unwatch: TriggerUnwatch) -> Reply<()> {
        self.stop(&unwatch.key);
        Ok(())
    }
}

/// 盯一个文件或目录：一个线程收改动，停下来了报一次。
fn file(path: PathBuf, key: String, fire: Fire, stop: Arc<AtomicBool>) -> Reply<()> {
    if !path.exists() {
        let err = invalid(format!("路径不存在：{}", path.display()));
        return Err(err.en(format!("Path not found: {}", path.display())));
    }
    // 文件：盯它所在的目录（编辑器存盘是写一个新的再换上去，盯文件本身会跟丢）
    let (root, only) = match path.is_dir() {
        true => (path.clone(), None),
        false => {
            let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
            (dir, path.file_name().map(|name| name.to_os_string()))
        }
    };
    let (tx, rx) = mpsc::channel::<PathBuf>();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let Ok(event) = event else {
            return;
        };
        // 只读的访问不算
        if matches!(event.kind, notify::EventKind::Access(_)) {
            return;
        }
        for path in event.paths {
            let _ = tx.send(path);
        }
    })
    .map_err(|err| RpcError::other(err.to_string()))?;
    let mode = match only {
        Some(_) => RecursiveMode::NonRecursive,
        None => RecursiveMode::Recursive,
    };
    watcher
        .watch(&root, mode)
        .map_err(|err| RpcError::other(err.to_string()))?;
    let spawned = std::thread::Builder::new()
        .name("trigger-file".into())
        .spawn(move || {
            // 线程拿着监听：线程退了监听跟着撤
            let _watcher = watcher;
            let mut changed: BTreeSet<String> = BTreeSet::new();
            let mut first: Option<Instant> = None;
            loop {
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                let wait = match first {
                    Some(_) => QUIET,
                    None => Duration::from_secs(1),
                };
                match rx.recv_timeout(wait) {
                    Ok(path) => {
                        let inside = path.strip_prefix(&root).unwrap_or(&path);
                        let git = inside.components().any(|part| part.as_os_str() == ".git");
                        let other = (only.as_ref())
                            .is_some_and(|only| path.file_name() != Some(only.as_os_str()));
                        // 目录自己的变化（里面添了、删了文件时系统顺带报的）不算
                        if git || other || path.is_dir() {
                            continue;
                        }
                        changed.insert(inside.to_string_lossy().replace('\\', "/"));
                        let since = *first.get_or_insert_with(Instant::now);
                        if since.elapsed() < LONGEST {
                            continue;
                        }
                    }
                    Err(RecvTimeoutError::Timeout) if first.is_none() => continue,
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                fire(&key, &summary(&changed));
                changed.clear();
                first = None;
            }
        });
    spawned
        .map(|_| ())
        .map_err(|err| RpcError::other(err.to_string()))
}

/// 改了哪些：一个写它，多个写头一个和另外几个。
fn summary(changed: &BTreeSet<String>) -> String {
    let mut names = changed.iter().filter(|name| !name.is_empty());
    match (names.next(), changed.len()) {
        (None, _) => String::new(),
        (Some(first), 1) => first.clone(),
        (Some(first), count) => format!("{first} (+{})", count - 1),
    }
}

struct Poll {
    repo: PathBuf,
    remote: String,
    branch: String,
    every: Duration,
}

/// 远程这个分支现在的提交号。问不到是 None。
fn remote_head(poll: &Poll) -> Option<String> {
    let mut command = std::process::Command::new("git");
    command
        .arg("-C")
        .arg(&poll.repo)
        .args(["ls-remote", "--", &poll.remote, &poll.branch])
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW：这个进程没有控制台，不加就给 git 新开一个
        command.creation_flags(0x0800_0000);
    }
    let output = command
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    let text = String::from_utf8_lossy(&output.stdout);
    let hash = text.split_whitespace().next()?;
    (hash.len() >= 7).then(|| hash.to_string())
}

/// 隔一阵问一次远程，提交号变了报一次。
fn git(poll: Poll, key: String, fire: Fire, stop: Arc<AtomicBool>) {
    let _ = std::thread::Builder::new()
        .name("trigger-git".into())
        .spawn(move || {
            let mut seen = remote_head(&poll);
            loop {
                let until = Instant::now() + poll.every;
                while Instant::now() < until {
                    if stop.load(Ordering::SeqCst) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
                let Some(now) = remote_head(&poll) else {
                    continue;
                };
                if seen.as_ref().is_some_and(|seen| *seen != now) {
                    let short = &now[..now.len().min(7)];
                    fire(&key, &format!("{}/{} {short}", poll.remote, poll.branch));
                }
                seen = Some(now);
            }
        });
}

/// 在标准输入输出上服务（`kuaid agent-impl triggers-official`）。
pub fn serve() {
    fr_plugin::serve::serve(Triggers::new());
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn watching() -> (Triggers, mpsc::Receiver<(String, String)>) {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let fire: Fire = Arc::new(move |key, summary| {
            let _ = (tx.lock().unwrap()).send((key.to_string(), summary.to_string()));
        });
        (Triggers::with(fire), rx)
    }

    fn watch(trigger: &str, pairs: &[(&str, Value)]) -> TriggerWatch {
        TriggerWatch {
            key: "k1".into(),
            trigger: trigger.into(),
            params: (pairs.iter())
                .map(|(id, value)| (id.to_string(), value.clone()))
                .collect(),
        }
    }

    #[test]
    fn 目录里的文件变了报一次_git_目录里的不算_不盯了就不报() {
        let dir = std::env::temp_dir().join(format!("kuai-trigger-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        let (triggers, fired) = watching();
        let path = dir.to_string_lossy().into_owned();
        triggers
            .trigger_watch(watch("file", &[("path", json!(path))]))
            .unwrap();
        // 监听装上要一小会儿
        std::thread::sleep(Duration::from_millis(300));
        std::fs::write(dir.join(".git/index"), "x").unwrap();
        assert!(fired.recv_timeout(QUIET + Duration::from_secs(2)).is_err());
        std::fs::write(dir.join("src/a.rs"), "1").unwrap();
        std::fs::write(dir.join("src/b.rs"), "1").unwrap();
        let (key, summary) = fired.recv_timeout(QUIET + Duration::from_secs(5)).unwrap();
        assert_eq!(key, "k1");
        assert_eq!(summary, "src/a.rs (+1)");
        // 没有的路径、没填的、没有的触发器
        assert!(
            triggers
                .trigger_watch(watch("file", &[("path", json!("/no/such/x"))]))
                .is_err()
        );
        assert!(triggers.trigger_watch(watch("file", &[])).is_err());
        assert!(triggers.trigger_watch(watch("cron", &[])).is_err());
        // 上面换参数没成的那几次把原来的停了：再改不报
        std::fs::write(dir.join("src/a.rs"), "2").unwrap();
        assert!(fired.recv_timeout(QUIET + Duration::from_secs(2)).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 只盯一个文件_旁边的文件变了不报() {
        let dir = std::env::temp_dir().join(format!("kuai-trigger-one-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("watched.txt"), "0").unwrap();
        let (triggers, fired) = watching();
        let path = dir.join("watched.txt").to_string_lossy().into_owned();
        triggers
            .trigger_watch(watch("file", &[("path", json!(path))]))
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        std::fs::write(dir.join("other.txt"), "1").unwrap();
        assert!(fired.recv_timeout(QUIET + Duration::from_secs(2)).is_err());
        std::fs::write(dir.join("watched.txt"), "1").unwrap();
        let (_, summary) = fired.recv_timeout(QUIET + Duration::from_secs(5)).unwrap();
        assert_eq!(summary, "watched.txt");
        triggers
            .trigger_unwatch(TriggerUnwatch { key: "k1".into() })
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 改了哪些的写法() {
        let set = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
        assert_eq!(summary(&set(&["a.rs"])), "a.rs");
        assert_eq!(summary(&set(&["b.rs", "a.rs", "c.rs"])), "a.rs (+2)");
        assert_eq!(summary(&set(&[])), "");
    }
}
