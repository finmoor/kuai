//! 左栏列什么：按工作区、仓库排好的 [`Side`]，键盘上下走的那串 [`Pick`]，以及该亮哪一行。

use super::*;

impl TermOverview {
    /// 左栏里要画的：最上面固定的会话、固定的仓库，下面一个仓库一层，最后是临时会话。收起的一层
    /// 只列正在看的那条。只列有会话的仓库（[`Self::hub`]）：归档在归档页里，不在这里。
    pub(super) fn side(&self, hub: &[RepoGroup], cx: &App) -> Side {
        let app = self.app.read(cx);
        let pins = &app.settings.term_hub;
        let looking = self.focused_slot().cloned();
        let temp_collapsed = pins.collapsed_temp.contains(&self.host);
        let repo = |(entry, rows): &Repo| {
            let (pinned, own) = ordered(rows, &pins.pinned_terms, &pins.order);
            let all: Vec<Row> = pinned.into_iter().chain(own).collect();
            let temp = fr_core::protocol::is_session_dir(&entry.path);
            let collapsed = match temp {
                true => temp_collapsed,
                false => pins.collapsed_repos.contains(entry),
            };
            let (listed, hidden) = match collapsed {
                true => {
                    (all.iter().cloned()).partition(|row| looking.as_ref() == Some(&row.slot()))
                }
                false => (all.clone(), Vec::new()),
            };
            SideRepo {
                entry: entry.clone(),
                all,
                listed,
                hidden,
                collapsed,
            }
        };
        let pinned_terms: Vec<Row> = pins
            .pinned_terms
            .iter()
            .filter_map(|slot| row_in(hub, slot))
            .cloned()
            .collect();
        let pinned_repos: Vec<SideRepo> = pins
            .pinned_repos
            .iter()
            .filter_map(|entry| repo_in(hub, entry))
            .map(repo)
            .collect();
        let (mut repos, mut temp) = (Vec::new(), Vec::new());
        for item in hub.iter().flat_map(|group| &group.repos) {
            if pins.pinned_repos.contains(&item.0) {
                continue;
            }
            match fr_core::protocol::is_session_dir(&item.0.path) {
                true => temp.push(repo(item)),
                false => repos.push(repo(item)),
            }
        }
        temp.retain(|repo| !repo.all.is_empty());
        // 窗口的主机没连着：没有会话可列时（断开后还留着列表的照常列）左栏里给「连接」
        let offline = self.host != LOCAL && {
            let board = self.board.read(cx);
            let empty = repos.is_empty() && temp.is_empty() && pinned_terms.is_empty();
            !board.watching(&self.host) && (!board.is_offline(&self.host) || empty)
        };
        Side {
            pinned_terms,
            pinned_repos,
            repos,
            temp,
            temp_collapsed,
            offline,
        }
    }

    /// 左栏里从上到下能选的行（「临时会话」那一层不能选，直接是它的会话）：和画的一样。
    pub(super) fn picks(side: &Side) -> Vec<Pick> {
        let pinned = side.pinned_terms.iter();
        let mut picks: Vec<Pick> = pinned.map(|row| Pick::Pinned(row.slot())).collect();
        for repo in side.pinned_repos.iter().chain(&side.repos) {
            if !fr_core::protocol::is_session_dir(&repo.entry.path) {
                picks.push(Pick::Repo(repo.entry.clone()));
            }
            picks.extend(repo.listed.iter().map(|row| Pick::Term(row.slot())));
        }
        for repo in &side.temp {
            picks.extend(repo.listed.iter().map(|row| Pick::Term(row.slot())));
        }
        picks
    }

    /// 左栏里高亮哪一行：上一次选的是会话，就是显示着的那个会话的那一行（「已固定」里的，或者
    /// 仓库下面的）；那一行没列着，或者选的是仓库，就是选中的仓库。
    pub(super) fn highlight(&self, side: &Side) -> Option<Pick> {
        let picks = Self::picks(side);
        let listed = |pick: Pick| picks.contains(&pick).then_some(pick);
        if let Some(split) = &self.split {
            let slot = split.cells.get(split.focus).map(|cell| cell.slot.clone())?;
            return listed(Pick::Term(slot.clone())).or(listed(Pick::Pinned(slot)));
        }
        let term = || self.shown.clone().map(Pick::Term).and_then(listed);
        let on = match self.cursor {
            Cursor::Repo => None,
            Cursor::Pinned => {
                let pinned = self.shown.clone().map(Pick::Pinned);
                pinned.and_then(listed).or_else(term)
            }
            Cursor::Term => term(),
        };
        on.or(self.repo.clone().map(Pick::Repo))
    }
}
