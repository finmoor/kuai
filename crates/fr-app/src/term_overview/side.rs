//! 左栏列什么：排好的 [`Side`]，键盘上下走的那串 [`Pick`]，以及该亮哪一行。

use super::*;

impl TermOverview {
    /// 左栏里要画的：等着处理的、固定的单独在上面（每个会话只列一处），下面一个仓库一层，最后是临时
    /// 会话。收起的一层只列正在看的那条。
    pub(super) fn side(&self, hub: &[RepoGroup], cx: &App) -> Side {
        let app = self.app.read(cx);
        let pins = &app.settings.term_hub;
        let looking = self.focused_slot().cloned();
        let temp_collapsed = pins.collapsed_temp.contains(&self.host);
        let repo = |(entry, rows): &Repo| {
            let (_, mut own) = ordered(rows, &pins.pinned_terms, &pins.order);
            own.retain(|row| !row.needs());
            let temp = fr_core::protocol::is_session_dir(&entry.path);
            let collapsed = match temp {
                true => temp_collapsed,
                false => pins.collapsed_repos.contains(entry),
            };
            // 会话都列在上面了的不占位置
            if own.is_empty() && !rows.is_empty() {
                return None;
            }
            let (listed, hidden) = match collapsed {
                true => (own.into_iter()).partition(|row| looking.as_ref() == Some(&row.slot())),
                false => (own, Vec::new()),
            };
            Some(SideRepo {
                entry: entry.clone(),
                listed,
                hidden,
                collapsed,
                pinned: pins.pinned_repos.contains(entry),
            })
        };
        let waiting: Vec<Row> = rows_in(hub).filter(|row| row.needs()).cloned().collect();
        let pinned: Vec<Row> = (pins.pinned_terms.iter())
            .filter_map(|slot| row_in(hub, slot))
            .filter(|row| !row.needs())
            .cloned()
            .collect();
        let mut repos: Vec<SideRepo> = (pins.pinned_repos.iter())
            .filter_map(|entry| repo_in(hub, entry))
            .filter_map(repo)
            .collect();
        let mut temp = Vec::new();
        for item in hub.iter().flat_map(|group| &group.repos) {
            if pins.pinned_repos.contains(&item.0) {
                continue;
            }
            match fr_core::protocol::is_session_dir(&item.0.path) {
                true => temp.extend(repo(item)),
                false => repos.extend(repo(item)),
            }
        }
        temp.retain(|repo| !repo.listed.is_empty() || !repo.hidden.is_empty());
        Side {
            waiting,
            pinned,
            repos,
            temp,
            temp_collapsed,
        }
    }

    /// 左栏里从上到下能选的行（「临时会话」那一层不能选，直接是它的会话）：和画的一样。
    pub(super) fn picks(side: &Side) -> Vec<Pick> {
        let term = |row: &Row| Pick::Term(row.slot());
        let mut picks: Vec<Pick> = side.waiting.iter().chain(&side.pinned).map(term).collect();
        for repo in &side.repos {
            picks.push(Pick::Repo(repo.entry.clone()));
            picks.extend(repo.listed.iter().map(term));
        }
        picks.extend(side.temp.iter().flat_map(|repo| &repo.listed).map(term));
        picks
    }

    /// 左栏里高亮哪一行：上一次选的是会话，就是显示着的那个会话的那一行；那一行没列着，或者选的是仓库，
    /// 就是选中的仓库。
    pub(super) fn highlight(&self, side: &Side) -> Option<Pick> {
        let picks = Self::picks(side);
        let listed = |pick: Pick| picks.contains(&pick).then_some(pick);
        if let Some(split) = &self.split {
            let slot = split.cells.get(split.focus).map(|cell| cell.slot.clone())?;
            return listed(Pick::Term(slot));
        }
        let term = (self.shown.clone())
            .filter(|_| self.cursor == Cursor::Term)
            .map(Pick::Term)
            .and_then(listed);
        term.or(self.repo.clone().map(Pick::Repo))
    }
}
