//! SSH 主机页的「导入」「导出」（同电脑版 fr-ssh/src/ssh/import.rs、export.rs）。读、写都由网页连着的
//! kuaid 做；网页读的密码、私钥留在 kuaid（`hold`），导出不带密码、Kuai 文件不带私钥（见
//! [`fr_core::web::params_allowed`]）。

use fr_core::protocol::ExportFormat;
use fr_core::ssh_export::{self, PARTS, Part};
use fr_core::ssh_import::{self, Source};
use fr_core::store::Store;
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct SourceRow {
    pub source: Source,
    pub label: String,
    /// 文件来源（不是程序存的）
    pub file: bool,
    /// 选文件时选文件夹
    pub folder: bool,
    pub badge: String,
    /// 颜色，`#rrggbb`
    pub color: String,
}

/// 九种程序、三种文件。
pub fn sources() -> Vec<SourceRow> {
    (Source::PROGRAMS.into_iter().chain(Source::FILES))
        .map(|source| {
            let (badge, color) = source.badge();
            SourceRow {
                source,
                label: source.label().to_string(),
                file: source.is_file(),
                folder: source.folder(),
                badge: badge.to_string(),
                color: format!("#{color:06x}"),
            }
        })
        .collect()
}

/// 读到的各个文件夹（候选的分组路径）在主机表里还没有：「新分组」。
pub fn fresh(store: &Store, folders: &[Vec<String>]) -> Vec<bool> {
    (folders.iter())
        .map(|path| !path.is_empty() && ssh_import::group_at(&store.groups, path).is_none())
        .collect()
}

#[derive(Debug, Serialize)]
pub struct ScopeRow {
    /// `all`、`group`、`picked`
    pub key: &'static str,
    pub label: String,
    pub hosts: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct PartRow {
    pub part: Part,
    pub label: &'static str,
    pub count: usize,
    /// 这种格式能带、范围里有、网页能导出
    pub usable: bool,
    /// 网页不导出（密码；Kuai 文件的私钥）
    pub web_blocked: bool,
}

#[derive(Debug, Serialize)]
pub struct ExportView {
    pub scopes: Vec<ScopeRow>,
    pub parts: Vec<PartRow>,
}

/// 导出对话框：范围（全部、主机页选着的分组、选着的主机）、格式 `format` 下各样有几个、能不能带。
/// `scope` 是现在选的范围；`saved` 是存着密码的主机。
pub fn export_view(
    store: &Store,
    group: Option<&str>,
    picked: &[String],
    scope: &str,
    format: ExportFormat,
    saved: &[String],
) -> ExportView {
    let mut scopes = vec![ScopeRow {
        key: "all",
        label: fr_core::i18n::tr("全部").to_string(),
        hosts: store.hosts.iter().map(|host| host.id.clone()).collect(),
    }];
    if let Some(group) = group.filter(|id| store.group(id).is_some()) {
        scopes.push(ScopeRow {
            key: "group",
            label: store.group_tree().path(group, " / "),
            hosts: ssh_export::group_hosts(store, group),
        });
    }
    if !picked.is_empty() {
        scopes.push(ScopeRow {
            key: "picked",
            label: fr_core::i18n::tr("已选").to_string(),
            hosts: picked.to_vec(),
        });
    }
    let empty = Vec::new();
    let hosts = (scopes.iter().find(|row| row.key == scope)).map_or(&empty, |row| &row.hosts);
    let parts = (PARTS.into_iter())
        .map(|part| {
            let count = ssh_export::count(store, part, hosts, saved);
            let web_blocked =
                part == Part::Passwords || (part == Part::Keys && format == ExportFormat::Kuai);
            PartRow {
                part,
                label: part.label(),
                count,
                usable: ssh_export::allowed(format, part) && count > 0 && !web_blocked,
                web_blocked,
            }
        })
        .collect();
    ExportView { scopes, parts }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::store::{Group, Host};

    #[test]
    fn export_parts_for_the_web() {
        let store = Store {
            groups: vec![Group {
                id: "g1".into(),
                name: "生产".into(),
                ..Group::default()
            }],
            hosts: vec![
                Host {
                    id: "h1".into(),
                    name: "a".into(),
                    group: Some("g1".into()),
                    key: Some("k1".into()),
                    ..Host::default()
                },
                Host {
                    id: "h2".into(),
                    name: "b".into(),
                    ..Host::default()
                },
            ],
            ..Store::default()
        };
        let saved = vec!["h1".to_string()];
        let view = export_view(&store, Some("g1"), &[], "group", ExportFormat::Kuai, &saved);
        let keys: Vec<_> = view
            .scopes
            .iter()
            .map(|row| (row.key, row.hosts.len()))
            .collect();
        assert_eq!(keys, [("all", 2), ("group", 1)]);
        let part = |view: &ExportView, part: Part| {
            let row = view.parts.iter().find(|row| row.part == part).unwrap();
            (row.count, row.usable, row.web_blocked)
        };
        assert_eq!(part(&view, Part::Groups), (1, true, false));
        // 密码、Kuai 文件的私钥：网页不导出
        assert_eq!(part(&view, Part::Passwords), (1, false, true));
        assert_eq!(part(&view, Part::Keys), (1, false, true));
        // OpenSSH 配置只写私钥文件的路径：能带
        let view = export_view(&store, None, &[], "all", ExportFormat::Openssh, &saved);
        assert_eq!(part(&view, Part::Keys), (1, true, false));
        assert_eq!(part(&view, Part::Groups), (1, false, false));
    }
}
