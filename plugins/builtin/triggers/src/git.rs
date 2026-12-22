//! 盯远程仓库的一个分支：隔几分钟问一次（`git ls-remote`），提交号变了报一次。
//!
//! 上次看到的提交存在数据目录的 [`FILE`]：插件、kuaid 重起以后拿它比，中间推上来的补报。头一次问到的
//! 只记下，不报；不盯了的忘掉。问不到（远程连不上、没有这个分支）的说一声，到点照问。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fr_core::form::Values;
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::Reply;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Watched, locked, text};

const FILE: &str = "git-seen.json";
/// 这么久没问过的不留（秒）：插件停用着的时候删了的任务
const KEEP: u64 = 90 * 24 * 3600;
/// 问一次最多等多久
const LIMIT: Duration = Duration::from_secs(30);

/// 盯哪里的哪个分支。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Branch {
    repo: PathBuf,
    remote: String,
    branch: String,
}

impl Branch {
    /// 分支的全名：`ls-remote` 照名字的末尾找，写 `main` 会连 `release/main` 一起给。
    fn full(&self) -> String {
        match self.branch.as_str() {
            "HEAD" => "HEAD".to_string(),
            branch if branch.starts_with("refs/") => branch.to_string(),
            branch => format!("refs/heads/{branch}"),
        }
    }

    /// 远程上这个分支现在的提交；没有这个分支是 None。
    fn head(&self) -> Result<Option<String>, RpcError> {
        let full = self.full();
        let args = ["ls-remote", "--", &self.remote, &full].map(str::to_string);
        // 后台问的：不弹登录窗口（Git Credential Manager）
        let quiet = [("GCM_INTERACTIVE".to_string(), "never".to_string())];
        let failed = |why: &str| {
            RpcError::other(format!("无法查询远程：{why}"))
                .en(format!("Cannot query the remote: {why}"))
        };
        let (running, killer) = fr_core::exec::spawn_env(&self.repo, &args, None, None, &quiet)
            .map_err(|err| failed(&format!("{err:#}")))?;
        let (done, waiting) = mpsc::channel::<()>();
        let timer = std::thread::spawn(move || {
            let late = waiting.recv_timeout(LIMIT) == Err(RecvTimeoutError::Timeout);
            if late {
                killer.kill();
            }
            late
        });
        let answer = running.collect();
        drop(done);
        if timer.join().unwrap_or(false) {
            return Err(RpcError::other("查询远程超时").en("Querying the remote timed out"));
        }
        let (out, finished) = answer.map_err(|err| failed(&format!("{err:#}")))?;
        if finished.code != Some(0) {
            return Err(failed(reason(&finished.stderr)));
        }
        Ok(String::from_utf8_lossy(&out)
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .find(|(_, name)| *name == full)
            .map(|(hash, _)| hash.to_string()))
    }
}

/// git 报的错里说原因的那一行：前面可能有警告，后面是「检查有没有权限」这类套话。
fn reason(stderr: &str) -> &str {
    let mut lines = (stderr.lines().map(str::trim)).filter(|line| !line.is_empty());
    let first = lines.clone().next().unwrap_or("git");
    lines
        .find(|line| {
            let head = line.split(':').next().unwrap_or_default();
            !["warning", "hint"].contains(&head.to_lowercase().as_str())
        })
        .unwrap_or(first)
}

pub struct Poll {
    branch: Branch,
    every: Duration,
}

impl Poll {
    pub fn new(repo: PathBuf, params: &Values) -> Poll {
        let minutes = (params.get("minutes").and_then(Value::as_f64))
            .filter(|minutes| *minutes > 0.0)
            .unwrap_or(5.0);
        Poll {
            branch: Branch {
                repo,
                remote: text(params, "remote").unwrap_or("origin").to_string(),
                branch: text(params, "branch").unwrap_or("HEAD").to_string(),
            },
            // 最勤 10 秒一次，最少一周一次
            every: Duration::from_secs_f64((minutes * 60.0).clamp(10.0, 7.0 * 86400.0)),
        }
    }
}

/// 一个 `key` 上次看到的。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Last {
    #[serde(flatten)]
    branch: Branch,
    /// 提交号；那时没有这个分支是空的
    commit: String,
    /// 什么时候问的（秒）
    at: u64,
}

/// 各个 `key` 上次看到的提交，存在数据目录。
#[derive(Default)]
pub struct Seen {
    file: Option<PathBuf>,
    kept: Mutex<BTreeMap<String, Last>>,
}

fn now() -> u64 {
    (SystemTime::now().duration_since(UNIX_EPOCH)).map_or(0, |at| at.as_secs())
}

impl Seen {
    pub fn open(data: Option<&Path>) -> Seen {
        let file = data.map(|data| data.join(FILE));
        let kept: BTreeMap<String, Last> = (file.as_ref())
            .and_then(|file| std::fs::read(file).ok())
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default();
        let recent = (kept.into_iter())
            .filter(|(_, last)| now().saturating_sub(last.at) < KEEP)
            .collect();
        Seen {
            file,
            kept: Mutex::new(recent),
        }
    }

    fn save(&self, kept: &BTreeMap<String, Last>) {
        let Some(file) = &self.file else { return };
        let temp = file.with_extension("json.tmp");
        let written = (serde_json::to_vec(kept).map_err(std::io::Error::from))
            .and_then(|text| std::fs::write(&temp, text))
            .and_then(|()| std::fs::rename(&temp, file));
        if let Err(err) = written {
            eprintln!("无法保存 {}：{err}", file.display());
        }
    }

    /// 上次看到的提交；没盯过这个分支的是 None。
    fn last(&self, key: &str, branch: &Branch) -> Option<String> {
        (locked(&self.kept).get(key))
            .filter(|last| last.branch == *branch)
            .map(|last| last.commit.clone())
    }

    /// 记下看到的。已经不盯了的不记：[`Self::forget`] 过了。
    fn note(&self, watched: &Watched, branch: &Branch, commit: String) {
        let mut kept = locked(&self.kept);
        if watched.stopped() {
            return;
        }
        let last = Last {
            branch: branch.clone(),
            commit,
            at: now(),
        };
        // 没变的一天存一次：只为了知道它还在用
        let same = kept.get(&watched.key).is_some_and(|before| {
            before.branch == last.branch
                && before.commit == last.commit
                && last.at.saturating_sub(before.at) < 24 * 3600
        });
        if !same {
            kept.insert(watched.key.clone(), last);
            self.save(&kept);
        }
    }

    pub fn forget(&self, key: &str) {
        let mut kept = locked(&self.kept);
        if kept.remove(key).is_some() {
            self.save(&kept);
        }
    }
}

/// 开始盯：一个线程隔一阵问一次。
pub fn watch(poll: Poll, seen: Arc<Seen>, watched: Arc<Watched>) -> Reply<()> {
    (std::thread::Builder::new().name("trigger-git".into()))
        .spawn(move || {
            while !watched.stopped() {
                look(&poll.branch, &seen, &watched);
                let next = Instant::now() + poll.every;
                while !watched.stopped() && Instant::now() < next {
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
        })
        .map(drop)
        .map_err(|err| RpcError::other(err.to_string()))
}

/// 问一次，和上次的比。
fn look(branch: &Branch, seen: &Seen, watched: &Watched) {
    let commit = match branch.head() {
        Ok(commit) => commit,
        Err(err) => return watched.state(Some(err)),
    };
    let last = seen.last(&watched.key, branch);
    let Some(commit) = commit else {
        // 空仓库还没有 HEAD，不算错
        let Branch {
            remote,
            branch: name,
            ..
        } = branch;
        watched.state((name != "HEAD").then(|| {
            RpcError::other(format!("{remote} 上没有分支 {name}"))
                .en(format!("No branch {name} on {remote}"))
        }));
        // 分支删了的不动原来那份：再建起来、提交变了才报
        if last.is_none() {
            seen.note(watched, branch, String::new());
        }
        return;
    };
    watched.state(None);
    if last.is_some_and(|last| last != commit) {
        let short = &commit[..commit.len().min(7)];
        watched.fired(&format!("{}/{} {short}", branch.remote, branch.branch));
    }
    seen.note(watched, branch, commit);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::News;
    use crate::tests::{dir, fired, watch, watching};
    use fr_plugin::proto::TriggerUnwatch;
    use fr_plugin::serve::Agent as _;
    use serde_json::json;

    const SOON: Duration = Duration::from_secs(20);

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}：{out:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// 一个远程仓库和一个克隆，`main` 上有一个提交。
    fn pair(base: &Path) -> (PathBuf, PathBuf) {
        git(base, &["init", "-q", "--bare", "-b", "main", "remote.git"]);
        let remote = base.join("remote.git");
        git(base, &["clone", "-q", "remote.git", "work"]);
        let work = base.join("work");
        git(&work, &["checkout", "-q", "-B", "main"]);
        commit(&work, "main");
        (remote, work)
    }

    fn commit(work: &Path, branch: &str) -> String {
        git(work, &["commit", "-q", "--allow-empty", "-m", "x"]);
        git(
            work,
            &["push", "-q", "origin", &format!("HEAD:refs/heads/{branch}")],
        );
        git(work, &["rev-parse", "HEAD"])[..7].to_string()
    }

    #[test]
    fn 停着的时候推上来的_再盯上就报_不盯了的重新算起() {
        let base = dir("trigger-git");
        let (_, work) = pair(&base);
        let data = base.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let on = || {
            let repo = json!(work.to_string_lossy());
            watch("git", &[("repo", repo), ("branch", json!("main"))])
        };
        // 名字排在前面、末尾也是 main 的分支不是它
        commit(&work, "a/main");
        let look = |triggers: &crate::Triggers| {
            triggers.trigger_watch(on()).unwrap();
            let since = Instant::now();
            // 头一次问到的记下来就算问过了
            while triggers
                .seen
                .last("k1", &Poll::new(work.clone(), &on().params).branch)
                .is_none()
            {
                assert!(since.elapsed() < SOON);
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        let (triggers, heard) = watching(Some(&data));
        look(&triggers);
        assert_eq!(fired(&heard, Duration::from_millis(500)), None);
        triggers.stop("k1");

        // kuaid 重起了：另一个进程，同一个数据目录
        let pushed = commit(&work, "main");
        let (triggers, heard) = watching(Some(&data));
        look(&triggers);
        assert_eq!(
            fired(&heard, SOON).unwrap(),
            format!("origin/main {pushed}")
        );
        // 停用过的任务：停用的时候推上来的不算
        triggers
            .trigger_unwatch(TriggerUnwatch { key: "k1".into() })
            .unwrap();
        commit(&work, "main");
        look(&triggers);
        assert_eq!(fired(&heard, Duration::from_secs(1)), None);
        triggers.stop("k1");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn 问不到的说原因_好了说好了() {
        let base = dir("trigger-git-bad");
        let (remote, work) = pair(&base);
        let (triggers, heard) = watching(None);
        let state = |branch: &str| {
            let repo = json!(work.to_string_lossy());
            let on = watch("git", &[("repo", repo), ("branch", json!(branch))]);
            triggers.trigger_watch(on).unwrap();
            let news = heard.recv_timeout(SOON).unwrap().1;
            triggers.stop("k1");
            match news {
                News::State(Some(err)) => err.message,
                news => panic!("{news:?}"),
            }
        };
        assert_eq!(state("nope"), "origin 上没有分支 nope");
        std::fs::rename(&remote, base.join("moved.git")).unwrap();
        let said = state("main");
        assert!(said.starts_with("无法查询远程：fatal: "), "{said}");

        // 同一个还盯着，又问得到了
        let poll = Poll::new(work.clone(), &Values::new());
        let watched = Watched {
            key: "k2".into(),
            tell: locked(&triggers.tell).clone().unwrap(),
            stop: Default::default(),
            trouble: Mutex::default(),
            changed: Mutex::default(),
        };
        let seen = Seen::default();
        look(&poll.branch, &seen, &watched);
        look(&poll.branch, &seen, &watched);
        std::fs::rename(base.join("moved.git"), &remote).unwrap();
        look(&poll.branch, &seen, &watched);
        let news: Vec<News> = heard.try_iter().map(|(_, news)| news).collect();
        assert!(matches!(
            news[..],
            [News::State(Some(_)), News::State(None)]
        ));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn 错误里挑说原因的那一行_间隔有上下限() {
        let said =
            "warning: x\n\nfatal: 'up' does not appear to be a git repository\nPlease make sure";
        let found = reason(said);
        assert_eq!(found, "fatal: 'up' does not appear to be a git repository");
        assert_eq!(reason("warning: only"), "warning: only");
        assert_eq!(reason(""), "git");
        let every = |minutes: f64| {
            let params = [("minutes".to_string(), json!(minutes))].into();
            Poll::new(PathBuf::new(), &params).every.as_secs()
        };
        assert_eq!([every(5.0), every(0.01), every(-1.0)], [300, 10, 300]);
        assert_eq!(every(1e300), 7 * 86400);
    }
}
