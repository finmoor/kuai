//! 一个窗口只属于一台主机：这台主机上有哪些仓库、哪些工作区，Git 和文件上面那一行列哪一组。
//!
//! 概念（`docs/design/multi-window/`）：主机下有会话、定时任务、仓库；工作区是仓库的合集；Git、
//! 文件必须有仓库。「这台主机的仓库」是登记在它上面的，加上它的工作区里放着的（可以是经它连的
//! 别的主机上的）。

use fr_core::i18n::tr;
use fr_ui::app_state::AppState;
use fr_ui::machines::{WorkspaceKey, machine_of, split_relay};
use fr_ui::settings::{RepoEntry, WsPick};

/// 仓库算不算这台主机的（经它连的别的主机上的也算它的）。
pub(crate) fn on_host(host: &str, entry: &RepoEntry) -> bool {
    let machine = machine_of(entry);
    split_relay(machine).map_or(machine, |(via, _)| via) == host
}

/// 仓库在哪台主机的窗口里看：登记在哪台就是哪台，经 A 连的 B 上的算 A 的。
pub(crate) fn host_of(entry: &RepoEntry) -> String {
    host_of_machine(machine_of(entry))
}

/// 主机 `machine` 上的事在哪台主机的窗口里看（同 [`host_of`]）。
pub(crate) fn host_of_machine(machine: &str) -> String {
    split_relay(machine)
        .map_or(machine, |(via, _)| via)
        .to_string()
}

/// 这台主机上的工作区：键和名字，按那台保存的先后。
pub(crate) fn groups(app: &AppState, host: &str) -> Vec<(WorkspaceKey, String)> {
    app.workspaces_on(host)
        .unwrap_or_default()
        .into_iter()
        .map(|(key, name, _)| (key, name))
        .collect()
}

/// 这台主机上能选的仓库：登记在这台上的，加上这台的工作区里放着的。
pub(crate) fn candidates(app: &AppState, host: &str) -> Vec<RepoEntry> {
    let mut repos: Vec<RepoEntry> = app
        .all_repos()
        .into_iter()
        .filter(|entry| on_host(host, entry))
        .collect();
    for (key, _) in groups(app, host) {
        for member in app.members(&key) {
            if !repos.iter().any(|entry| entry.same_repo(&member)) {
                repos.push(member);
            }
        }
    }
    repos
}

/// 仓库在不在工作区 `key` 里（子仓库跟着它所在的仓库算）。
fn inside(app: &AppState, key: &WorkspaceKey, entry: &RepoEntry) -> bool {
    app.members(key)
        .iter()
        .any(|member| member.same_repo(entry) || member.contains(entry))
}

/// 仓库在这台主机的哪个工作区里（在几个里的是排在前面的那个）；都不在是「未加入工作区」。
pub(crate) fn group_of(app: &AppState, host: &str, entry: &RepoEntry) -> WsPick {
    groups(app, host)
        .into_iter()
        .find(|(key, _)| inside(app, key, entry))
        .map_or(WsPick::Unbound, |(key, _)| WsPick::Workspace(key.id))
}

/// 仓库在不在这一组里。
pub(crate) fn in_group(app: &AppState, host: &str, entry: &RepoEntry, pick: &WsPick) -> bool {
    match resolve(app, host, pick) {
        WsPick::All => true,
        WsPick::Workspace(id) => inside(app, &WorkspaceKey::new(host, &id), entry),
        _ => !groups(app, host)
            .iter()
            .any(|(key, _)| inside(app, key, entry)),
    }
}

/// 新建会话页照哪一组列仓库：选着的仓库 `repo` 不在 `pick` 里的换成它在的那一组，不在这台主机仓库里的目录是全部。
/// 没选过的、选的工作区删了的也是全部。
pub(crate) fn space_for(
    app: &AppState,
    host: &str,
    repo: Option<&RepoEntry>,
    pick: &WsPick,
) -> WsPick {
    let there = |id: &str| groups(app, host).iter().any(|(key, _)| key.id == id);
    let pick = match pick {
        WsPick::Workspace(id) if !there(id) => WsPick::All,
        WsPick::Auto => WsPick::All,
        pick => pick.clone(),
    };
    match repo {
        Some(repo) if !in_group(app, host, repo, &pick) => match candidates(app, host)
            .iter()
            .any(|one| one.same_repo(repo) || one.contains(repo))
        {
            true => group_of(app, host, repo),
            false => WsPick::All,
        },
        _ => pick,
    }
}

/// 新建会话页上列的几组和各有几个仓库：全部、各个工作区（空着的不列）、未加入工作区（没有就不列）。一个工作区都
/// 没有（或都空着）时不分组，是空的。
pub(crate) fn spaces(app: &AppState, host: &str) -> Vec<(WsPick, String, usize)> {
    let mut list: Vec<(WsPick, String, usize)> = (groups(app, host).into_iter())
        .map(|(key, name)| {
            let count = app.members(&key).len();
            (WsPick::Workspace(key.id), name, count)
        })
        .filter(|(_, _, count)| *count > 0)
        .collect();
    if list.is_empty() {
        return list;
    }
    let all = candidates(app, host).len();
    list.insert(0, (WsPick::All, tr("全部").to_string(), all));
    let loose = unbound(app, host).len();
    if loose > 0 {
        list.push((WsPick::Unbound, tr("未加入工作区").to_string(), loose));
    }
    list
}

/// 选的那一组现在是哪一组：还没选过、选的工作区已经删了，就是第一个工作区；一个工作区都没有是
/// 「未加入工作区」。
pub(crate) fn resolve(app: &AppState, host: &str, pick: &WsPick) -> WsPick {
    let groups = groups(app, host);
    match pick {
        WsPick::Workspace(id) if groups.iter().any(|(key, _)| key.id == *id) => pick.clone(),
        WsPick::Unbound => WsPick::Unbound,
        WsPick::All => WsPick::All,
        _ => groups.first().map_or(WsPick::Unbound, |(key, _)| {
            WsPick::Workspace(key.id.clone())
        }),
    }
}

/// 这一组里的仓库（仓库那一行的标签）：工作区的是它的成员，按工作区里的先后；「未加入工作区」
/// 的是这台主机上哪个工作区都不在的。
pub(crate) fn repos_of(app: &AppState, host: &str, pick: &WsPick) -> Vec<RepoEntry> {
    match resolve(app, host, pick) {
        WsPick::All => candidates(app, host),
        WsPick::Workspace(id) => app.members(&WorkspaceKey::new(host, &id)),
        _ => unbound(app, host),
    }
}

/// 这台主机上哪个工作区都不在的仓库。
pub(crate) fn unbound(app: &AppState, host: &str) -> Vec<RepoEntry> {
    let groups = groups(app, host);
    candidates(app, host)
        .into_iter()
        .filter(|entry| !groups.iter().any(|(key, _)| inside(app, key, entry)))
        .collect()
}

/// 各组上次看的仓库记在哪个键下面：工作区是它的 id，「未加入工作区」是空串，「全部仓库」是 `*`。
pub(crate) fn last_key(pick: &WsPick) -> String {
    match pick {
        WsPick::Workspace(id) => id.clone(),
        WsPick::All => "*".to_string(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(server: Option<&str>, path: &str) -> RepoEntry {
        RepoEntry {
            server: server.map(str::to_string),
            path: path.to_string(),
        }
    }

    #[test]
    fn 经它连的主机上的仓库算它的() {
        assert!(on_host("", &entry(None, "/a")));
        assert!(on_host("box", &entry(Some("box"), "/a")));
        assert!(on_host("box", &entry(Some("box>inner"), "/a")));
        assert!(!on_host("inner", &entry(Some("box>inner"), "/a")));
        assert!(!on_host("", &entry(Some("box"), "/a")));
        assert_eq!(host_of(&entry(Some("box>inner"), "/a")), "box");
        assert_eq!(host_of(&entry(None, "/a")), "");
    }

    #[test]
    fn 上次看的仓库按组记() {
        assert_eq!(last_key(&WsPick::Workspace("w1".into())), "w1");
        assert_eq!(last_key(&WsPick::Unbound), "");
        assert_eq!(last_key(&WsPick::Auto), "");
    }
}
