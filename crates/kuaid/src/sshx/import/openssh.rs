//! `~/.ssh/config`：别名换成地址、端口、用户名写全的目标（同步到别的主机也连得上）；私钥
//! （`IdentityFile`）、一级跳板（`ProxyJump`）、端口转发一并读。`ProxyCommand`、多级跳板不保留。

use std::path::PathBuf;

use fr_core::ssh::{self, ConfigHost, Target};
use fr_core::ssh_import::{Batch, Candidate, ImportForward, target_of};
use fr_core::store::ForwardKind;

use super::Files;

pub fn read(files: Option<&Files>) -> Option<Batch> {
    let text = match files {
        Some(files) => super::text(files.first()?),
        None => {
            let dir = super::super::keys::dir();
            let path = dir.join("config");
            if !path.is_file() {
                return None;
            }
            super::super::config::read(&path, &dir)
        }
    };
    Some(parse(&text))
}

pub fn parse(text: &str) -> Batch {
    let entries = ssh::config_entries(text);
    let destination = |entry: &ConfigHost| {
        let host = entry.host.as_deref().unwrap_or(&entry.alias);
        target_of(host, entry.user.as_deref().unwrap_or(""), entry.port)
    };
    let mut batch = Batch::default();
    for entry in &entries {
        let Some(target) = destination(entry) else {
            batch.skipped += 1;
            continue;
        };
        // 跳板只认一级；写的是别名的换成那一台的目标
        let jump = match entry.jump.as_deref() {
            Some(jump) if jump.contains(',') => None,
            Some(jump) => match entries.iter().find(|other| other.alias == jump) {
                Some(other) => destination(other),
                None => {
                    let parts = Target::parse(jump);
                    target_of(&parts.host, &parts.user, parts.port.parse().ok())
                }
            },
            None => None,
        };
        let jump_lost = match entry.jump {
            Some(_) => jump.is_none(),
            None => entry.proxy_command,
        };
        let key = (entry.identity.iter())
            .map(|path| identity(path, entry))
            .find(|path| path.is_file())
            .and_then(|path| super::key_file(&path.to_string_lossy()));
        let forwards = (entry.forwards.iter())
            .filter_map(|(kind, spec)| forward(kind, spec))
            .collect();
        batch.items.push(Candidate {
            name: entry.alias.clone(),
            destination: target,
            key,
            jump,
            jump_lost,
            forwards,
            // 托管平台的（`User git`）一般不是要登录的主机：默认不勾
            on: entry.user.as_deref() != Some("git"),
            ..Candidate::default()
        });
    }
    batch
}

/// `IdentityFile` 写的路径：`~`、`%d`（主目录）、`%u`（本机用户）、`%h`、`%r` 换掉；相对的从 `~/.ssh` 算。
fn identity(path: &str, entry: &ConfigHost) -> PathBuf {
    let home = super::home().to_string_lossy().into_owned();
    let host = entry.host.as_deref().unwrap_or(&entry.alias);
    let path = (path.replace("%d", &home))
        .replace("%u", &ssh::local_user())
        .replace("%h", host)
        .replace("%r", entry.user.as_deref().unwrap_or(""))
        .replace("%%", "%");
    let expanded = super::expand(&path);
    match expanded.is_absolute() {
        true => expanded,
        false => super::super::keys::dir().join(expanded),
    }
}

/// `LocalForward [地址:]端口 目标:端口`、`RemoteForward 端口 目标:端口`、`DynamicForward [地址:]端口`。
fn forward(kind: &str, spec: &str) -> Option<ImportForward> {
    let parts: Vec<&str> = spec.split_whitespace().collect();
    let port = parts.first()?.rsplit(':').next()?.parse::<u16>().ok()?;
    // 目标也可以写成 `主机/端口`
    let target = || {
        let target = parts.get(1)?;
        Some(match target.contains(':') {
            true => target.to_string(),
            false => target.replacen('/', ":", 1),
        })
    };
    let (kind, target) = match kind {
        "localforward" => (ForwardKind::Local, target()?),
        "remoteforward" => (ForwardKind::Remote, target()?),
        "dynamicforward" => (ForwardKind::Dynamic, String::new()),
        _ => return None,
    };
    Some(ImportForward { kind, port, target })
}
