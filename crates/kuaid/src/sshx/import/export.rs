//! 导出（`ssh.export`）：Kuai 文件（可带密码、私钥，须设口令）、OpenSSH 配置（带端口转发、私钥文件的
//! 路径）、CSV（主机和分组）。选的主机经的跳板机一并导出。不用 SSH 的主机只有 Kuai 文件写得下。

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, bail};
use fr_core::i18n::tr;
use fr_core::protocol::{ExportFormat, SshExportAsk, SshExported};
use fr_core::ssh::Target;
use fr_core::store::{ForwardKind, Host, Store};

use super::kuai::{Content, KeyEntry};

/// `passwords`：这台存着的密码，按主机 id；`private`：密钥 id 对到的私钥。
pub fn export(
    ask: &SshExportAsk,
    store: &Store,
    passwords: &BTreeMap<String, String>,
    private: impl Fn(&str) -> Option<String>,
) -> Result<SshExported> {
    let mut hosts = picked(store, &ask.hosts);
    if hosts.is_empty() {
        bail!(tr("未选择主机"));
    }
    let all = hosts.len();
    if ask.format != ExportFormat::Kuai {
        hosts.retain(|host| host.connect.is_none());
        if hosts.is_empty() {
            bail!(tr("所选主机均不使用 SSH 连接，只能导出为 Kuai 文件"));
        }
    }
    let skipped = all - hosts.len();
    let date = {
        let wall = crate::clock::now().wall;
        format!("{:04}{:02}{:02}", wall.year, wall.month, wall.day)
    };
    let (name, data) = match ask.format {
        ExportFormat::Kuai => {
            let secret = ask.passwords || ask.keys;
            if secret && ask.passphrase.is_empty() {
                bail!(tr("请设置口令"));
            }
            let content = content(ask, store, &hosts, passwords, private);
            let passphrase = secret.then_some(ask.passphrase.as_str());
            (
                format!("kuai-ssh-{date}.kuai"),
                super::kuai::seal(&content, passphrase)?,
            )
        }
        ExportFormat::Openssh => (
            format!("kuai-ssh-{date}.config"),
            openssh(ask, store, &hosts),
        ),
        ExportFormat::Csv => (format!("kuai-ssh-{date}.csv"), csv(ask, store, &hosts)),
    };
    Ok(SshExported {
        name,
        data: fr_core::b64::encode(data.as_bytes()),
        skipped,
    })
}

/// 选的主机，连同它们（和分组）经的跳板机，按主机表的先后。
fn picked<'a>(store: &'a Store, ids: &[String]) -> Vec<&'a Host> {
    let mut wanted: BTreeSet<String> = ids.iter().cloned().collect();
    let mut queue: Vec<String> = ids.to_vec();
    while let Some(id) = queue.pop() {
        let jump = store.resolved(&id).and_then(|host| host.jump);
        let jump = jump.filter(|jump| store.host(jump).is_some());
        if let Some(jump) = jump.filter(|jump| wanted.insert(jump.clone())) {
            queue.push(jump);
        }
    }
    store
        .hosts
        .iter()
        .filter(|host| wanted.contains(&host.id))
        .collect()
}

fn content(
    ask: &SshExportAsk,
    store: &Store,
    hosts: &[&Host],
    passwords: &BTreeMap<String, String>,
    private: impl Fn(&str) -> Option<String>,
) -> Content {
    let ids: BTreeSet<&str> = hosts.iter().map(|host| host.id.as_str()).collect();
    // 分组：选的主机所在的各级
    let groups: Vec<_> = match ask.groups {
        true => {
            let tree = store.group_tree();
            let mut wanted = BTreeSet::new();
            for host in hosts {
                for group in host
                    .group
                    .as_deref()
                    .map(|id| tree.chain(id))
                    .unwrap_or_default()
                {
                    wanted.insert(group.id.clone());
                }
            }
            store
                .groups
                .iter()
                .filter(|group| wanted.contains(&group.id))
                .cloned()
                .collect()
        }
        false => Vec::new(),
    };
    // 私钥：主机选的、所在分组选的
    let mut keys = Vec::new();
    if ask.keys {
        let used: BTreeSet<String> = (hosts.iter().filter_map(|host| host.key.clone()))
            .chain(groups.iter().filter_map(|group| group.key.clone()))
            .collect();
        for key in store.keys.iter().filter(|key| used.contains(&key.id)) {
            if let Some(private) = private(&key.id) {
                keys.push(KeyEntry {
                    key: key.clone(),
                    private,
                });
            }
        }
    }
    let kept: BTreeSet<&str> = keys.iter().map(|entry| entry.key.id.as_str()).collect();
    let mut groups = groups;
    for group in &mut groups {
        group.key = group.key.take().filter(|key| kept.contains(key.as_str()));
        group.jump = group.jump.take().filter(|jump| ids.contains(jump.as_str()));
    }
    let snippets = match ask.snippets {
        true => store.snippets.clone(),
        false => Vec::new(),
    };
    let hosts: Vec<Host> = (hosts.iter())
        .map(|host| Host {
            group: host.group.clone().filter(|_| ask.groups),
            key: host.key.clone().filter(|key| kept.contains(key.as_str())),
            run: host.run.clone().filter(|_| ask.snippets),
            ..(*host).clone()
        })
        .collect();
    let forwards = match ask.forwards {
        true => (store.forwards.iter())
            .filter(|forward| ids.contains(forward.host.as_str()))
            .map(|forward| fr_core::store::Forward {
                on: false,
                ..forward.clone()
            })
            .collect(),
        false => Vec::new(),
    };
    let passwords = match ask.passwords {
        true => (passwords.iter())
            .filter(|(id, _)| ids.contains(id.as_str()))
            .map(|(id, secret)| (id.clone(), secret.clone()))
            .collect(),
        false => BTreeMap::new(),
    };
    Content {
        hosts,
        groups,
        snippets,
        forwards,
        keys,
        passwords,
    }
}

/// 写进 `Host` 那一行的名称：空白换成 `-`，通配符、引号去掉，重名的后面加序号。
fn aliases(hosts: &[&Host]) -> Vec<String> {
    let mut used = BTreeSet::new();
    (hosts.iter())
        .map(|host| {
            let base: String = (host.name.trim().chars())
                .map(|c| if c.is_whitespace() { '-' } else { c })
                .filter(|c| !matches!(c, '*' | '?' | '!' | '"' | '\'' | '#'))
                .collect();
            let base = match base.is_empty() {
                true => host.id.clone(),
                false => base,
            };
            let mut alias = base.clone();
            let mut n = 2;
            while !used.insert(alias.clone()) {
                alias = format!("{base}-{n}");
                n += 1;
            }
            alias
        })
        .collect()
}

fn openssh(ask: &SshExportAsk, store: &Store, hosts: &[&Host]) -> String {
    let aliases = aliases(hosts);
    let alias_of: BTreeMap<&str, &str> = (hosts.iter().zip(&aliases))
        .map(|(host, alias)| (host.id.as_str(), alias.as_str()))
        .collect();
    let keys = super::super::vault::dir();
    let mut out = String::new();
    for (host, alias) in hosts.iter().zip(&aliases) {
        let resolved = store.resolved(&host.id).unwrap_or_else(|| (*host).clone());
        let target = Target::parse(&resolved.destination);
        out.push_str(&format!("Host {alias}\n"));
        out.push_str(&format!("  HostName {}\n", target.host));
        if !target.user.is_empty() {
            out.push_str(&format!("  User {}\n", target.user));
        }
        if !target.port.is_empty() && target.port != "22" {
            out.push_str(&format!("  Port {}\n", target.port));
        }
        if ask.keys {
            let file = resolved
                .key
                .as_deref()
                .and_then(|id| super::super::vault::file_of(&keys, id));
            if let Some(file) = file.filter(|file| file.is_file()) {
                out.push_str(&format!("  IdentityFile \"{}\"\n", file.display()));
            }
        }
        if let Some(jump) = resolved.jump.as_deref().and_then(|id| alias_of.get(id)) {
            out.push_str(&format!("  ProxyJump {jump}\n"));
        }
        if resolved.forward_agent {
            out.push_str("  ForwardAgent yes\n");
        }
        if ask.forwards {
            for forward in store
                .forwards
                .iter()
                .filter(|forward| forward.host == host.id)
            {
                let line = match forward.kind {
                    ForwardKind::Local => {
                        format!("LocalForward {} {}", forward.port, forward.target)
                    }
                    ForwardKind::Remote => {
                        format!("RemoteForward {} {}", forward.port, forward.target)
                    }
                    ForwardKind::Dynamic => format!("DynamicForward {}", forward.port),
                };
                out.push_str(&format!("  {line}\n"));
            }
        }
        out.push('\n');
    }
    out
}

fn csv(ask: &SshExportAsk, store: &Store, hosts: &[&Host]) -> String {
    let tree = store.group_tree();
    // 带 BOM：Excel 才认得是 UTF-8
    let mut out = String::from("\u{feff}");
    let header = super::csv::header();
    let columns = match ask.groups {
        true => &header[..],
        false => &header[..4],
    };
    out.push_str(&columns.join(","));
    out.push_str("\r\n");
    for host in hosts {
        let resolved = store.resolved(&host.id).unwrap_or_else(|| (*host).clone());
        let target = Target::parse(&resolved.destination);
        let mut cells = vec![
            host.name.clone(),
            target.host.clone(),
            match target.port.is_empty() {
                true => "22".to_string(),
                false => target.port.clone(),
            },
            target.user.clone(),
        ];
        if ask.groups {
            cells.push(
                host.group
                    .as_deref()
                    .map(|id| tree.path(id, "/"))
                    .unwrap_or_default(),
            );
        }
        let cells: Vec<String> = cells.iter().map(|cell| super::csv::cell(cell)).collect();
        out.push_str(&cells.join(","));
        out.push_str("\r\n");
    }
    out
}

#[cfg(test)]
pub fn content_for_test(
    ask: &SshExportAsk,
    store: &Store,
    passwords: &BTreeMap<String, String>,
    private: impl Fn(&str) -> Option<String>,
) -> Content {
    content(ask, store, &picked(store, &ask.hosts), passwords, private)
}
