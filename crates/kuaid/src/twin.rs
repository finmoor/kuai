//! 克隆出来的系统：两台主机的标识一样（整盘拷贝、虚拟机模板），别处分不清谁是谁。
//!
//! - 常驻进程每次运行有一个号（[`run`]），交换时报出来。一台主机的两个号交替出现，就是两台在同时用一个标识；只是重启的，旧的
//!   号不会再出现。
//! - 认出来的暂停同步，两边都知道（[`Twins`]、[`Status::twins`](fr_core::sync::Status::twins)），由人在克隆的那台上换标识。
//! - 刚添加的那台和名单里正连着的一台标识一样：它还不是谁，当场给它换（[`part`]），不用问人。
//!
//! 换标识（[`renew`]）：名单清掉，记下要换，重启常驻进程，开头换（[`finish`]）。会话、文件不动。

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use fr_core::i18n::tr;
use fr_core::protocol::{ApiError, DaemonInfo, ErrorCode, method as m};
use fr_core::store::{self, Server};
use fr_core::tf;
use serde_json::json;

use crate::conn::Shared;
use crate::let_in;

/// 要换标识的记号，和状态文件放在一起
const MARK: &str = "renew";
/// 换标识时删掉的：标识、签名和登录用的钥匙
const OWN: [&str; 3] = [store::MACHINE_FILE, "login_key", "sync-key.json"];
/// 这么久没有再听到另一个号，就当已经换好了
const KEEP: Duration = Duration::from_secs(3 * 60);
/// 有两台的隔这么久再试
pub const RETRY: Duration = Duration::from_secs(60);

/// 这次运行的号。
pub fn run() -> &'static str {
    static RUN: OnceLock<String> = OnceLock::new();
    RUN.get_or_init(store::new_machine_id)
}

/// 各台报过的号（按机器标识）。
#[derive(Default)]
pub struct Twins(HashMap<String, Seen>);

#[derive(Default)]
struct Seen {
    /// 报过的号，最近一次的在最后
    runs: Vec<String>,
    /// 最近一次认出有两台
    twin: Option<Instant>,
}

impl Twins {
    /// 主机 `machine` 说这次运行是 `run`。返回是不是有两台在用这个标识。
    pub fn saw(&mut self, machine: &str, run: &str, now: Instant) -> bool {
        if run.is_empty() {
            return false;
        }
        let seen = self.0.entry(machine.to_string()).or_default();
        let at = seen.runs.iter().position(|one| one == run);
        match at {
            // 又见到了先前那个
            Some(at) if at + 1 < seen.runs.len() => {
                seen.runs.remove(at);
                seen.runs.push(run.to_string());
                seen.twin = Some(now);
            }
            Some(_) => {}
            None => {
                seen.runs.push(run.to_string());
                // 旧的号留几个就够：两台的话，另一台的总在最近的里面
                let extra = seen.runs.len().saturating_sub(4);
                seen.runs.drain(..extra);
            }
        }
        self.is_twin(machine, now)
    }

    /// 别处说有两台在用 `machine` 这个标识，或者当面认出来了。
    pub fn told(&mut self, machine: &str, now: Instant) {
        self.0.entry(machine.to_string()).or_default().twin = Some(now);
    }

    pub fn is_twin(&self, machine: &str, now: Instant) -> bool {
        (self.0.get(machine).and_then(|seen| seen.twin))
            .is_some_and(|at| now.saturating_duration_since(at) < KEEP)
    }

    pub fn list(&self, now: Instant) -> Vec<String> {
        let mut list: Vec<String> = (self.0.keys())
            .filter(|machine| self.is_twin(machine, now))
            .cloned()
            .collect();
        list.sort();
        list
    }
}

/// 有两台在用 `machine` 这个标识：不和它同步。对方据 `twin` 知道说的是自己。
pub fn refusal(machine: &str) -> anyhow::Error {
    let message = tr("该主机与另一台主机的标识相同，已暂停同步");
    ApiError::new(ErrorCode::Conflict, message)
        .with_details(json!({ "twin": machine }))
        .into()
}

/// 不同步是因为标识重复（[`refusal`]）：说的是哪台。
pub fn of(err: &anyhow::Error) -> Option<String> {
    let details = ApiError::from_anyhow(err).details;
    details["twin"].as_str().map(str::to_string)
}

/// 刚连上的 `server` 说自己是 `machine`，和本机、或者名单里另一条正连着的是同一个标识，却是两台：给刚连上的这台换一个。换了
/// 的回 true，要重新连。
pub fn part(shared: &Arc<Shared>, server: &Server, machine: &str) -> Result<bool> {
    // 认下过的不是刚添加的
    if server.machine.is_some() || server.reach.is_some() {
        return Ok(false);
    }
    let me = machine == shared.workspaces.machine();
    let store = shared.workspaces.kept();
    let listed = store.server_of(machine).filter(|one| one.id != server.id);
    if !me && listed.is_none() {
        return Ok(false);
    }
    let local = crate::dial::Local {
        store: shared.workspaces.get(),
        build: shared.build.clone(),
        exe: crate::exe()?,
    };
    // 两台都当场答得出来才算：重启过的不会答两个号
    let ask = |id: &str| -> Option<String> {
        let (link, _hold) = shared.hosts.quiet_link(id, &local).ok()?;
        let info = link.call(m::DAEMON_INFO, json!({})).ok()?;
        let info: DaemonInfo = serde_json::from_value(info).ok()?;
        Some(info.run).filter(|run| !run.is_empty())
    };
    let known = match (me, listed) {
        (true, _) => Some(run().to_string()),
        // 没连着的不去连：分不清就当是同一台换了地址
        (_, Some(one)) if shared.hosts.live().contains(&one.id) => ask(&one.id),
        _ => None,
    };
    let (Some(known), Some(theirs)) = (known, ask(&server.id)) else {
        return Ok(false);
    };
    if known == theirs {
        return Ok(false);
    }
    crate::daemon::log(&format!("Host {} is a clone, renewing its ID", server.id));
    let (link, _hold) = shared.hosts.quiet_link(&server.id, &local)?;
    link.call(m::HOST_RENEW, json!({ "run": theirs }))?;
    Ok(true)
}

/// `host.renew`：这台是克隆出来的，换一个标识，名单只留自己。`run` 是要换的那台现在的号：两台标识一样，认错了就把好的换了。
pub fn renew(shared: &Arc<Shared>, run: &str) -> Result<()> {
    if run != self::run() {
        bail!(ApiError::new(ErrorCode::Conflict, tr("主机的机器标识无效")));
    }
    let mark = shared.workspaces.path().with_file_name(MARK);
    if let Err(err) = std::fs::write(&mark, "") {
        bail!(tf!("无法写入 {path}：{err}", path = mark.display(), err));
    }
    let_in::clear(shared)?;
    // 先回话再重启
    let shared = shared.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        // 办成了不返回；没办成的下次启动时换
        let err = shared.restart();
        crate::daemon::log(&format!("Could not restart to renew the host ID: {err:#}"));
    });
    Ok(())
}

/// 常驻进程开头：要换标识的换掉。`path` 是状态文件。
pub fn finish(path: &std::path::Path) {
    let mark = path.with_file_name(MARK);
    if !mark.is_file() {
        return;
    }
    let done = || -> Result<()> {
        for name in OWN {
            match std::fs::remove_file(path.with_file_name(name)) {
                Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err.into()),
                _ => {}
            }
        }
        let workspaces = crate::workspaces::Workspaces::new(path.to_path_buf());
        workspaces.change(|store| {
            // 自己原来那条也不要了，开起来以后照新的登记
            fr_core::replica::alone(store, "", 0);
            // 主机编号也和原来那台一样：另挑一个
            store.codes.clear();
            Ok((true, ()))
        })?;
        std::fs::remove_file(&mark)?;
        Ok(())
    };
    match done() {
        Ok(()) => crate::daemon::log("Renewed the host ID"),
        Err(err) => crate::daemon::log(&format!("Could not renew the host ID: {err:#}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 只是重启的不算_两个号来回出现才算() {
        let mut twins = Twins::default();
        let at = Instant::now();
        assert!(!twins.saw("m", "a", at) && !twins.saw("m", "a", at));
        // 重启、升级几次
        for run in ["b", "c", "d", "e", "f", "f"] {
            assert!(!twins.saw("m", run, at), "{run}");
        }
        assert!(twins.saw("m", "e", at));
        assert_eq!(twins.list(at), ["m"]);
        assert!(!twins.saw("n", "e", at), "别的主机不受影响");
        // 换好了：另一个号不再出现，过一会儿照常
        let later = at + KEEP;
        assert!(!twins.saw("m", "e", later) && twins.list(later).is_empty());
        // 旧版的不报
        assert!(!twins.saw("m", "", later));
    }

    #[test]
    fn 换标识_名单只留自己_钥匙和编号都换() {
        let dir = std::env::temp_dir().join(format!("kuai-renew-{}", store::new_machine_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        let old = store::machine_id(&path).unwrap();
        let workspaces = crate::workspaces::Workspaces::new(path.clone());
        let row = |id: &str, machine: &str| Server {
            id: id.into(),
            name: id.into(),
            destination: format!("dev@{id}"),
            machine: Some(machine.into()),
            ..Server::default()
        };
        (workspaces.change(|store| {
            store.servers = vec![row("own", &old), row("web", &"b".repeat(32))];
            store.codes = vec!["shop".into()];
            Ok((true, ()))
        }))
        .unwrap();
        for name in ["login_key", "sync-key.json"] {
            std::fs::write(dir.join(name), "x").unwrap();
        }
        // 没说要换的不动
        finish(&path);
        assert_eq!(store::machine_id(&path).unwrap(), old);
        std::fs::write(dir.join(MARK), "").unwrap();
        finish(&path);
        assert_ne!(store::machine_id(&path).unwrap(), old);
        assert!(!dir.join("login_key").exists() && !dir.join(MARK).exists());
        let kept = crate::workspaces::Workspaces::new(path).kept();
        assert!(kept.servers.is_empty() && kept.codes.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
