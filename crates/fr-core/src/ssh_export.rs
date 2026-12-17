//! 「导出」对话框要算的（电脑版、网页共用）：范围里的主机、各样有几个、哪种格式能带哪样。导出本身由
//! kuaid 写（`ssh.export`）。

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::i18n::tr;
use crate::protocol::ExportFormat;
use crate::store::Store;

/// 带哪几样。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    Groups,
    Snippets,
    Forwards,
    Passwords,
    Keys,
}

pub const PARTS: [Part; 5] = [
    Part::Groups,
    Part::Snippets,
    Part::Forwards,
    Part::Passwords,
    Part::Keys,
];

impl Part {
    pub fn label(self) -> &'static str {
        match self {
            Part::Groups => tr("分组"),
            Part::Snippets => tr("快捷命令"),
            Part::Forwards => tr("端口转发"),
            Part::Passwords => tr("密码"),
            Part::Keys => tr("密钥"),
        }
    }
}

/// 这种格式能带的：Kuai 文件都能带，OpenSSH 配置带转发和私钥文件的路径，CSV 只带分组。
pub fn allowed(format: ExportFormat, part: Part) -> bool {
    match format {
        ExportFormat::Kuai => true,
        ExportFormat::Openssh => matches!(part, Part::Forwards | Part::Keys),
        ExportFormat::Csv => part == Part::Groups,
    }
}

/// 要设口令：Kuai 文件带了密码或密钥。
pub fn secret(format: ExportFormat, passwords: bool, keys: bool) -> bool {
    format == ExportFormat::Kuai && (passwords || keys)
}

/// 分组 `group`（含下级）里的主机。
pub fn group_hosts(store: &Store, group: &str) -> Vec<String> {
    let tree = store.group_tree();
    let under = tree.subtree(group);
    (store.hosts.iter())
        .filter(|host| host.group.as_deref().is_some_and(|id| under.contains(&id)))
        .map(|host| host.id.clone())
        .collect()
}

/// 主机 `hosts` 有几个这一样；`saved` 是存着密码的主机。
pub fn count(store: &Store, part: Part, hosts: &[String], saved: &[String]) -> usize {
    let ids: BTreeSet<&str> = hosts.iter().map(String::as_str).collect();
    let mine = || (store.hosts.iter()).filter(|host| ids.contains(host.id.as_str()));
    match part {
        Part::Groups => {
            let tree = store.group_tree();
            let groups: BTreeSet<&str> = (mine().filter_map(|host| host.group.as_deref()))
                .flat_map(|id| tree.chain(id))
                .map(|group| group.id.as_str())
                .collect();
            groups.len()
        }
        Part::Snippets => store.snippets.len(),
        Part::Forwards => (store.forwards.iter())
            .filter(|forward| ids.contains(forward.host.as_str()))
            .count(),
        Part::Passwords => saved.iter().filter(|id| ids.contains(id.as_str())).count(),
        Part::Keys => {
            let keys: BTreeSet<String> = (mine())
                .filter_map(|host| store.resolved(&host.id).and_then(|host| host.key))
                .collect();
            keys.len()
        }
    }
}
