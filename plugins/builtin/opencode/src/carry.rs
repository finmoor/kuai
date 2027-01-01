//! 带上 Kuai 的 MCP 服务。
//!
//! 共用的后台服务把 MCP 按目录登记（`/api/experimental/mcp`），不跟着会话，也没有启动参数：起会话时说一声「共用」，
//! 由 kuaid 用 `carry.sync` 逐个目录地说。登记的重启服务就没了（[`crate::OpenCode::served`] 看得出，报
//! `carry.lost`）。自己单独起一个的（`--standalone`，运行环境里的）用 `OPENCODE_CONFIG` 指一份配置，它和用户的配置
//! 合在一起生效。

use std::path::Path;

use fr_plugin::proto::*;
use fr_plugin::serve::Reply;
use serde_json::{Map, Value, json};

use crate::http::{Failed, at_dir};
use crate::service::CALL_WAIT;
use crate::{OpenCode, Served, apart};

const CONFIG: &str = "OPENCODE_CONFIG";

pub fn plan(ask: &CarryAsk) -> Reply<CarryPlan> {
    let refuse = |why: &str, why_en: &str| CarryPlan {
        refused: (ask.mcp.iter())
            .map(|one| Refused::new(&one.name, why, why_en))
            .collect(),
        ..CarryPlan::default()
    };
    if !apart(&ask.ctx.argv) {
        return Ok(CarryPlan {
            shared: true,
            ..CarryPlan::default()
        });
    }
    if ask.mcp.is_empty() {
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
    let path = Path::new(&ask.dir).join("opencode.json");
    let path = path.to_string_lossy().into_owned();
    Ok(CarryPlan {
        env: [(CONFIG.to_string(), path.clone())].into(),
        files: vec![CarryFile {
            path,
            text: json!({ "mcp": { "servers": servers } }).to_string(),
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
        Ok(CarrySynced {
            refused,
            ..CarrySynced::default()
        })
    }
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
