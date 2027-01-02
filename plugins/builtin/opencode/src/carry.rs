//! 带上 Kuai 的 MCP 服务、项目的说明。
//!
//! 共用的后台服务把 MCP 按目录登记（`/api/experimental/mcp`），不跟着会话，也没有启动参数：起会话时说一声「共用」，
//! 由 kuaid 用 `carry.sync` 逐个目录地说。登记的重启服务就没了：问它时看得出（[`crate::OpenCode::served`]），没有人
//! 看对话时不问它，另外看着（[`watch`]），报 `carry.lost`。自己单独起一个的（`--standalone`，运行环境里的）用
//! `OPENCODE_CONFIG` 指一份配置，它和用户的配置合在一起生效。
//!
//! 项目的说明是一个会话的：共用的服务可以给每个会话加几条说明（`instructions/entries`），它每次问模型都带着，不算进
//! 对话，压缩也压不掉。命令里没写会话号的先建一个空的。

use std::path::{Path, PathBuf};
use std::time::Duration;

use fr_plugin::proto::*;
use fr_plugin::serve::Reply;
use serde_json::{Map, Value, json};

use crate::http::{Failed, at_dir};
use crate::service::{self, CALL_WAIT};
use crate::{OpenCode, Served, apart, session_arg};

const CONFIG: &str = "OPENCODE_CONFIG";
/// 项目的说明在会话的说明里叫什么
const ENTRY: &str = "kuai-project";
/// 隔多久看一眼登记过的服务重新启动了没有
const LOOK: Duration = Duration::from_secs(3);

pub fn plan(ask: &CarryAsk) -> Reply<CarryPlan> {
    let refuse = |why: &str, why_en: &str| CarryPlan {
        refused: (ask.mcp.iter())
            .map(|one| Refused::new(&one.name, why, why_en))
            .collect(),
        project: (ask.project.as_ref()).map(|_| Refused::new("project", why, why_en)),
        ..CarryPlan::default()
    };
    if !apart(&ask.ctx.argv) {
        return Ok(CarryPlan {
            shared: true,
            ..CarryPlan::default()
        });
    }
    if ask.mcp.is_empty() && ask.project.is_none() {
        return Ok(CarryPlan::default());
    }
    if !ask.ctx.argv.iter().any(|arg| arg == "--standalone") {
        return Ok(refuse(
            "连接的是指定的 OpenCode 服务",
            "Connected to a specified OpenCode server",
        ));
    }
    if ask.ctx.env.get(CONFIG).is_some_and(|file| !file.is_empty()) {
        return Ok(refuse(
            "命令已设置 OPENCODE_CONFIG",
            "The command already sets OPENCODE_CONFIG",
        ));
    }
    let servers: Map<String, Value> = (ask.mcp.iter())
        .map(|one| (one.name.clone(), config(one)))
        .collect();
    let mut config = json!({ "mcp": { "servers": servers } });
    if let Some(project) = &ask.project {
        config["instructions"] = json!([project.file]);
    }
    let path = Path::new(&ask.dir).join("opencode.json");
    let path = path.to_string_lossy().into_owned();
    Ok(CarryPlan {
        env: [(CONFIG.to_string(), path.clone())].into(),
        files: vec![CarryFile {
            path,
            text: config.to_string(),
        }],
        ..CarryPlan::default()
    })
}

/// 一个服务在它的配置里怎么写。
fn config(server: &CarryServer) -> Value {
    match server.kind {
        CarryKind::Stdio => {
            let command: Vec<&String> = std::iter::once(&server.command)
                .chain(&server.args)
                .collect();
            json!({ "type": "local", "command": command, "environment": server.env })
        }
        // 登录由 Kuai 管：不要它自己去登
        _ => json!({ "type": "remote", "url": server.url, "headers": server.headers }),
    }
}

/// 目录 `cwd` 里的 `name`。
fn path(name: &str, cwd: &str) -> String {
    let name: String = (name.bytes())
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (byte as char).into(),
            _ => format!("%{byte:02X}"),
        })
        .collect();
    at_dir(&format!("/api/experimental/mcp/{name}"), cwd)
}

impl OpenCode {
    pub(crate) fn carry(&self, ask: &CarryAsk) -> Reply<CarryPlan> {
        let mut made = plan(ask)?;
        if let Some(project) = ask.project.as_ref().filter(|_| made.shared) {
            match self.instruct(ask, &project.note) {
                Ok(new) => made.insert = new,
                Err(why) => made.project = Some(why),
            }
        }
        Ok(made)
    }

    /// 把说明放进会话里，回命令要加的参数：没写会话号的，是新建的那个。
    fn instruct(&self, ask: &CarryAsk, note: &str) -> Result<Vec<String>, Refused> {
        let argv = &ask.ctx.argv;
        let refuse = |why: &str, why_en: &str| Refused::new("project", why, why_en);
        let given = session_arg(argv);
        let last = (argv.iter()).any(|arg| matches!(arg.as_str(), "-c" | "--continue" | "--fork"));
        if last {
            return Err(refuse(
                "命令未写明会话",
                "The command does not say which session",
            ));
        }
        if given.is_none() && ask.how == CarryHow::Run {
            return Err(refuse("单次运行时不支持", "Not supported for a single run"));
        }
        let lost = |err: Failed| {
            let (Failed::Lost(said) | Failed::Said(_, said) | Failed::Away(said)) = err;
            refuse(&said, &said)
        };
        let served =
            (self.served(&ask.ctx, true)).map_err(|err| refuse(&err.message, &err.message))?;
        let id = given.clone().unwrap_or_else(|| self.new_id());
        if given.is_none() {
            let body = json!({ "id": id, "location": { "directory": ask.ctx.cwd } });
            (served.http)
                .call("POST", "/api/session", Some(&body), CALL_WAIT)
                .map_err(lost)?;
        }
        let path = format!("/api/experimental/session/{id}/instructions/entries/{ENTRY}");
        (served.http)
            .call("PUT", &path, Some(&json!({ "value": note })), CALL_WAIT)
            .map_err(lost)?;
        Ok(match given {
            Some(_) => Vec::new(),
            None => vec!["--session".into(), id],
        })
    }

    /// 让各个目录登记的和 `ask` 说的一样。没变的不重来：换一次就断一次，同一个目录里别的会话正用着。
    pub(crate) fn carried(&self, ask: &CarrySync) -> Reply<CarrySynced> {
        let away = || CarrySynced {
            away: true,
            ..CarrySynced::default()
        };
        let Ok(served) = self.served(&ask.ctx, false) else {
            return Ok(away());
        };
        let mut refused = Vec::new();
        for (dir, name) in served.carried() {
            let wanted = (ask.places.iter())
                .any(|place| place.cwd == dir && place.mcp.iter().any(|one| one.name == name));
            if !wanted {
                let _ = remove(&served, &dir, &name);
            }
        }
        for place in &ask.places {
            // 这个进程头一次说到的目录：以前登记的、现在不要的也去掉
            if served.known().met.insert(place.cwd.clone()) {
                let wanted = |name: &&String| place.mcp.iter().any(|one| one.name == **name);
                for name in ask.ours.iter().filter(|name| !wanted(name)) {
                    let _ = remove(&served, &place.cwd, name);
                }
            }
            for one in &place.mcp {
                let body = json!({ "config": config(one) });
                let key = (place.cwd.clone(), one.name.clone());
                if served.known().carried.get(&key) == Some(&body) {
                    continue;
                }
                let path = path(&one.name, &place.cwd);
                match (served.http).call("PUT", &path, Some(&body), CALL_WAIT) {
                    Ok(_) => drop(served.known().carried.insert(key, body)),
                    Err(Failed::Away(_)) => return Ok(away()),
                    Err(err) => {
                        let (Failed::Lost(said) | Failed::Said(_, said) | Failed::Away(said)) = err;
                        refused.push(Refused::new(&one.name, said.clone(), said));
                    }
                }
            }
        }
        if let Some(host) = self.host.get().cloned() {
            let lost = move || host.carry_lost("opencode");
            watch(&served, service::state_file(&ask.ctx), LOOK, lost);
        }
        Ok(CarrySynced {
            refused,
            ..CarrySynced::default()
        })
    }
}

/// 看着 `file` 里写的这个服务，到没有登记着的为止：换了一个，登记的就没了，说一声。
fn watch(served: &Served, file: PathBuf, every: Duration, lost: impl FnOnce() + Send + 'static) {
    {
        let mut known = served.known();
        if known.watched || known.carried.is_empty() {
            return;
        }
        known.watched = true;
    }
    let served = served.clone();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(every);
            let other = !served.same(&file) && service::live(&file).is_some();
            let mut known = served.known();
            if other && !known.carried.is_empty() {
                known.carried.clear();
                drop(known);
                return lost();
            }
            if known.carried.is_empty() {
                known.watched = false;
                return;
            }
        }
    });
}

/// 目录 `dir` 里的 `name` 不要了。
fn remove(served: &Served, dir: &str, name: &str) -> Result<(), Failed> {
    let done = (served.http).call("DELETE", &path(name, dir), None, CALL_WAIT);
    match done {
        Ok(_) | Err(Failed::Said(404, _)) => {
            let key = (dir.to_string(), name.to_string());
            served.known().carried.remove(&key);
            Ok(())
        }
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(name: &str) -> CarryServer {
        CarryServer {
            name: name.into(),
            command: "kuai".into(),
            args: vec!["mcp".into(), "run".into()],
            ..CarryServer::default()
        }
    }

    /// 没有人问它，换了一个也看得出；只说一声。都去掉了的不再看。
    #[test]
    fn 登记过的服务重新启动了_说一声() {
        let fake = crate::fake::Fake::new();
        let file = std::env::temp_dir().join(format!("opencode-watch-{}", std::process::id()));
        let start = |id: &str| {
            let url = format!("http://127.0.0.1:{}", fake.port);
            let told = json!({ "id": id, "pid": 1, "url": url, "password": "p" });
            std::fs::write(&file, told.to_string()).unwrap();
        };
        let (said, heard) = std::sync::mpsc::channel();
        let look = |served: &Served| {
            let said = said.clone();
            let lost = move || said.send(()).unwrap();
            watch(served, file.clone(), Duration::from_millis(10), lost);
        };
        start("a");
        let served = Served {
            http: fake.http.clone(),
            which: service::which(&file),
            known: Default::default(),
        };
        let carry = || {
            let key = ("/w".to_string(), "docs".to_string());
            served.known().carried.insert(key, json!({}));
        };
        look(&served);
        assert!(!served.known().watched, "没有登记着的不用看");
        carry();
        look(&served);
        look(&served);
        assert!(heard.recv_timeout(Duration::from_millis(100)).is_err());
        // 停了还没再启动的不算
        std::fs::remove_file(&file).unwrap();
        assert!(heard.recv_timeout(Duration::from_millis(100)).is_err());
        start("b");
        heard.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(served.known().carried.is_empty());
        assert!(heard.recv_timeout(Duration::from_millis(100)).is_err());
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn 共用的只说一声_单独起的写一份配置() {
        let mut ask = CarryAsk {
            dir: "/l/t1".into(),
            mcp: vec![server("a")],
            ..CarryAsk::default()
        };
        ask.ctx.argv = vec!["opencode".into(), "--session".into(), "ses_1".into()];
        assert!(plan(&ask).unwrap().shared);
        ask.ctx.argv = vec!["opencode".into(), "--standalone".into()];
        let made = plan(&ask).unwrap();
        assert!(!made.shared && made.refused.is_empty());
        assert_eq!(made.env[CONFIG], made.files[0].path);
        let read: Value = serde_json::from_str(&made.files[0].text).unwrap();
        assert_eq!(
            read["mcp"]["servers"]["a"]["command"],
            json!(["kuai", "mcp", "run"])
        );
        let none = CarryAsk {
            mcp: Vec::new(),
            ..ask.clone()
        };
        assert_eq!(plan(&none).unwrap(), CarryPlan::default());

        // 说明也写进这份配置
        let project = CarryProject {
            file: "/l/t1/project.md".into(),
            ..CarryProject::default()
        };
        let noted = CarryAsk {
            project: Some(project),
            ..none
        };
        let read: Value = serde_json::from_str(&plan(&noted).unwrap().files[0].text).unwrap();
        assert_eq!(read["instructions"], json!(["/l/t1/project.md"]));
        // 用户自己指了一份、连着别处的服务：不动
        ask.ctx.env.insert(CONFIG.into(), "/own.json".into());
        assert_eq!(plan(&ask).unwrap().refused.len(), 1);
        ask.ctx.argv = vec!["opencode".into(), "--server=http://x".into()];
        assert_eq!(plan(&ask).unwrap().refused.len(), 1);
    }

    #[test]
    fn 名称写进地址() {
        assert_eq!(
            path("a b/说", "/w"),
            "/api/experimental/mcp/a%20b%2F%E8%AF%B4?location[directory]=%2Fw"
        );
    }
}
