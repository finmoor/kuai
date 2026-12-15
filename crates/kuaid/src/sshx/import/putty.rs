//! PuTTY：会话在注册表 `HKCU\Software\SimonTatham\PuTTY\Sessions`（Linux 上是 `~/.putty/sessions` 里
//! 一个会话一个文件），名字转义过（`%20`）。不存密码；私钥是 `.ppk`（读的时候转格式）。也认导出的
//! `.reg` 文件。

use fr_core::ssh_import::{Batch, Candidate, ImportForward, target_of};
use fr_core::store::ForwardKind;

use super::{Fields, Files};

const KEY: &str = r"Software\SimonTatham\PuTTY\Sessions";

pub fn read(files: Option<&Files>) -> Option<Batch> {
    let sessions = match files {
        Some(files) => super::reg_sessions(&super::text(files.first()?), KEY),
        None => locate()?,
    };
    Some(parse(sessions))
}

fn locate() -> Option<Vec<(String, Fields)>> {
    #[cfg(windows)]
    return super::registry_sessions(KEY);
    #[cfg(not(windows))]
    {
        let files = Files::dir(&super::home().join(".putty").join("sessions"), |_| true)?;
        let sessions = (files.iter())
            .filter(|(path, _)| !path.contains('/'))
            .map(|(name, data)| {
                let fields = (super::text(data).lines())
                    .filter_map(|line| line.split_once('='))
                    .map(|(key, value)| (key.trim().to_lowercase(), value.trim().to_string()))
                    .collect();
                (name.to_string(), fields)
            })
            .collect();
        Some(sessions)
    }
}

pub fn parse(sessions: Vec<(String, Fields)>) -> Batch {
    let mut batch = Batch::default();
    for (name, fields) in sessions {
        let name = super::percent_decode(&name);
        if name == "Default Settings" {
            continue;
        }
        let field = |key: &str| fields.get(key).map(String::as_str).unwrap_or_default();
        // 地址里也可以写用户名
        let (user, host) = match field("hostname").rsplit_once('@') {
            Some((user, host)) => (user.to_string(), host.to_string()),
            None => (field("username").to_string(), field("hostname").to_string()),
        };
        let ssh = matches!(field("protocol"), "" | "ssh");
        let target = target_of(&host, &user, field("portnumber").parse().ok());
        let Some(target) = target.filter(|_| ssh) else {
            batch.skipped += 1;
            continue;
        };
        // 代理方式 6 是经 SSH 跳转（0.77 起）
        let jump = (field("proxymethod") == "6")
            .then(|| {
                target_of(
                    field("proxyhost"),
                    field("proxyusername"),
                    field("proxyport").parse().ok(),
                )
            })
            .flatten();
        batch.items.push(Candidate {
            name,
            destination: target,
            key: super::key_file(field("publickeyfile")),
            jump,
            forwards: forwards(field("portforwardings")),
            forward_agent: field("agentfwd") == "1",
            on: true,
            ..Candidate::default()
        });
    }
    batch
}

/// `L8080=localhost:80,R9000=localhost:9000,D1080`（前面可以带 `4`、`6` 指定地址族，端口前可以带
/// 监听的地址）。
fn forwards(text: &str) -> Vec<ImportForward> {
    let mut out = Vec::new();
    for item in text.split(',').map(str::trim) {
        let item = item.trim_start_matches(['4', '6']);
        let Some(kind) = item.chars().next() else {
            continue;
        };
        let (listen, target) = item[1..].split_once('=').unwrap_or((&item[1..], ""));
        let Some(port) = listen.rsplit(':').next().and_then(|port| port.parse().ok()) else {
            continue;
        };
        let (kind, target) = match kind {
            'L' => (ForwardKind::Local, target.to_string()),
            'R' => (ForwardKind::Remote, target.to_string()),
            'D' => (ForwardKind::Dynamic, String::new()),
            _ => continue,
        };
        out.push(ImportForward { kind, port, target });
    }
    out
}
