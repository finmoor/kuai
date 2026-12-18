//! Git、文件页标题栏下面的一行仓库标签（同电脑版 `fr-app` 的 `workspace/repo_tabs.rs`）：最左工作区
//! 按钮（全部仓库、各个工作区、未加入工作区），后面这一组的仓库一个一个标签。先后、拖动排序、放不下
//! 收哪些、当前的是哪个照 [`fr_core::repo_tabs`]，两端一样。先后记在这个浏览器里（电脑版记在那台
//! 电脑上），由界面存取、每次交进来。

use fr_core::chip::{HUES, REPO_HUES, hue_slots, initials, name_slot};
use fr_core::i18n::tr;
use fr_core::repo_tabs::{self, TabSpot};
use serde::Serialize;

use crate::board::{Board, GroupKind};

/// 选「全部仓库」记成这个（工作区的是它的 id，「未加入工作区」是空串，同电脑版 `last_key`）
pub const ALL: &str = "*";
/// 还没选过：第一个工作区，一个都没有是「未加入工作区」
pub const AUTO: &str = "";
/// 选「未加入工作区」
pub const UNBOUND: &str = "-";

/// 工作区按钮菜单里的一项。
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Choice {
    /// 选它记成什么（见 [`ALL`]、[`UNBOUND`]，工作区是 id）
    pub pick: String,
    pub name: String,
    /// 工作区的颜色（第几种，共 [`HUES`] 种）；全部仓库、未加入工作区是灰的
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hue: Option<usize>,
    pub count: usize,
}

/// 一个标签。
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Tab {
    pub path: String,
    pub name: String,
    /// 色块里的字和颜色（第几种，共 [`REPO_HUES`] 种）
    pub initials: String,
    pub color: usize,
    pub pinned: bool,
    /// 固定的子仓库所在的仓库的名字（名字前面带上它）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
}

/// 这一行。
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct TabRow {
    /// 实际是哪一组（还没选过的落到第一个工作区上）
    pub pick: String,
    pub choices: Vec<Choice>,
    pub tabs: Vec<Tab>,
    /// 当前的是第几个
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active: Option<usize>,
}

/// 拖着排完的先后。
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Order {
    pub pinned: Vec<String>,
    pub order: Vec<String>,
}

/// 按 Board 的认法（Windows 主机不分大小写、斜杠）认仓库。
#[derive(Clone)]
struct Repo<'a> {
    path: String,
    board: &'a Board,
}

impl PartialEq for Repo<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
    }
}

impl repo_tabs::TabRepo for Repo<'_> {
    fn same_repo(&self, other: &Self) -> bool {
        self.board.same(&self.path, &other.path)
    }

    fn contains(&self, other: &Self) -> bool {
        self.board.under(&self.path, &other.path)
    }

    fn depth(&self) -> usize {
        self.path.len()
    }
}

impl Board {
    /// 这台主机的工作区：id、名字、成员（这台上的仓库，按加进来的先后）。
    fn tab_groups(&self) -> Vec<(String, String, Vec<String>)> {
        (self.store().workspaces.iter())
            .map(|ws| {
                let members = (ws.repos.iter())
                    .filter(|repo| repo.server.is_none())
                    .map(|repo| repo.path.clone())
                    .collect();
                (ws.id.clone(), ws.name.clone(), members)
            })
            .collect()
    }

    /// 能选的仓库：登记的，加上工作区里放着的（同电脑版 `scope::candidates`）。
    fn tab_candidates(&self) -> Vec<String> {
        let mut repos: Vec<String> = self.store().repos.clone();
        for (_, _, members) in self.tab_groups() {
            for member in members {
                if !repos.iter().any(|repo| self.same(repo, &member)) {
                    repos.push(member);
                }
            }
        }
        repos
    }

    /// `inner` 在仓库 `root` 的目录下面（子仓库跟着它所在的仓库算）。
    fn under(&self, root: &str, inner: &str) -> bool {
        repo_tabs::path_contains(&self.norm(root), &self.norm(inner))
    }

    fn inside(&self, members: &[String], repo: &str) -> bool {
        (members.iter()).any(|member| self.same(member, repo) || self.under(member, repo))
    }

    /// 选的那一组现在是哪一组：还没选过、选的工作区删了，是第一个工作区；一个都没有是「未加入工作区」。
    fn tab_resolve(&self, pick: &str) -> String {
        let groups = self.tab_groups();
        match pick {
            ALL | UNBOUND => pick.to_string(),
            id if groups.iter().any(|(key, ..)| key == id) => id.to_string(),
            _ => groups
                .first()
                .map_or(UNBOUND.to_string(), |(id, ..)| id.clone()),
        }
    }

    /// 仓库在这台主机的哪个工作区里（在几个里的是排在前面的那个）；都不在是「未加入工作区」。
    pub fn tab_group_of(&self, repo: &str) -> String {
        (self.tab_groups().into_iter())
            .find(|(_, _, members)| self.inside(members, repo))
            .map_or(UNBOUND.to_string(), |(id, ..)| id)
    }

    /// 这一组里的仓库。
    fn tab_repos(&self, pick: &str) -> Vec<String> {
        let groups = self.tab_groups();
        match self.tab_resolve(pick).as_str() {
            ALL => self.tab_candidates(),
            UNBOUND => (self.tab_candidates().into_iter())
                .filter(|repo| {
                    !groups
                        .iter()
                        .any(|(_, _, members)| self.inside(members, repo))
                })
                .collect(),
            id => (groups.into_iter())
                .find(|(key, ..)| key == id)
                .map(|(_, _, members)| members)
                .unwrap_or_default(),
        }
    }

    fn wrap(&self, paths: &[String]) -> Vec<Repo<'_>> {
        (paths.iter())
            .map(|path| Repo {
                path: path.clone(),
                board: self,
            })
            .collect()
    }

    /// 开着的仓库：这个浏览器打开过的（`opened`，同电脑版留着的仓库页），加上正看着的。
    fn tab_open(opened: &[String], current: Option<&str>) -> Vec<String> {
        let mut open: Vec<String> = opened.to_vec();
        if let Some(current) = current
            && !open.iter().any(|one| one == current)
        {
            open.push(current.to_string());
        }
        open
    }

    /// 标签行：`pick` 是选的那一组，`pinned`、`order` 是这一组记下的先后，`current` 是正看着的仓库，
    /// `opened` 是别的开着的（不在清单里的也有标签，切走了点得回来）。
    pub fn tab_row(
        &self,
        pick: &str,
        pinned: &[String],
        order: &[String],
        current: Option<&str>,
        opened: &[String],
    ) -> TabRow {
        let pick = self.tab_resolve(pick);
        let groups = self.tab_groups();
        let slots = hue_slots(groups.iter().map(|(_, name, _)| name.as_str()));
        let mut choices = vec![Choice {
            pick: ALL.to_string(),
            name: tr("全部仓库").to_string(),
            hue: None,
            count: self.tab_candidates().len(),
        }];
        for ((id, name, members), slot) in groups.iter().zip(slots) {
            choices.push(Choice {
                pick: id.clone(),
                name: name.clone(),
                hue: Some(slot % HUES),
                count: members.len(),
            });
        }
        let unbound = self.tab_repos(UNBOUND).len();
        if unbound > 0 || pick == UNBOUND {
            choices.push(Choice {
                pick: UNBOUND.to_string(),
                name: tr("未加入工作区").to_string(),
                hue: None,
                count: unbound,
            });
        }
        let repos = self.tab_repos(&pick);
        let known = self.tab_candidates();
        let open = Self::tab_open(opened, current);
        let (repos_w, known_w, open_w) = (self.wrap(&repos), self.wrap(&known), self.wrap(&open));
        let spots = repo_tabs::with_loose(
            repo_tabs::tab_list(&repos_w, &self.wrap(pinned), &self.wrap(order)),
            &open_w,
            &known_w,
        );
        let now: Vec<String> = current.map(str::to_string).into_iter().collect();
        let active = repo_tabs::active_index(&spots, self.wrap(&now).first());
        let tabs = (spots.iter())
            .map(|TabSpot { entry, pinned }| {
                let name = self.name_of(GroupKind::Repo, &entry.path);
                let member = repos.iter().any(|repo| self.same(repo, &entry.path));
                let root = (!pinned || !member)
                    .then(|| {
                        (repos_w.iter())
                            .find(|repo| repo_tabs::TabRepo::contains(*repo, entry))
                            .map(|repo| self.name_of(GroupKind::Repo, &repo.path))
                    })
                    .flatten();
                Tab {
                    initials: initials(&name),
                    color: name_slot(&name, REPO_HUES),
                    path: entry.path.clone(),
                    name,
                    pinned: *pinned,
                    root,
                }
            })
            .collect();
        TabRow {
            pick,
            choices,
            tabs,
            active,
        }
    }

    /// 拖动排序：把 `dragged` 放到 `target` 的前面（`after` 是后面）；落回原处、挪不了的是 None。
    #[allow(clippy::too_many_arguments)]
    pub fn tab_move(
        &self,
        pick: &str,
        pinned: &[String],
        order: &[String],
        current: Option<&str>,
        opened: &[String],
        dragged: &str,
        target: &str,
        after: bool,
    ) -> Option<Order> {
        let repos = self.tab_repos(pick);
        let known = self.tab_candidates();
        let open = Self::tab_open(opened, current);
        let repos_w = self.wrap(&repos);
        let spots = repo_tabs::with_loose(
            repo_tabs::tab_list(&repos_w, &self.wrap(pinned), &self.wrap(order)),
            &self.wrap(&open),
            &self.wrap(&known),
        );
        let [dragged, target] = [dragged, target].map(|path| Repo {
            path: path.to_string(),
            board: self,
        });
        repo_tabs::move_tab(&spots, &repos_w, &dragged, &target, after).map(|moved| Order {
            pinned: moved.pinned.into_iter().map(|repo| repo.path).collect(),
            order: moved.order.into_iter().map(|repo| repo.path).collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::store::{RepoRef, Store, Workspace};

    fn board() -> Board {
        let mut board = Board::new(None, false);
        board.set_store(Store {
            repos: vec!["/r/a".into(), "/r/b".into(), "/r/c".into()],
            workspaces: vec![
                Workspace {
                    id: "w1".into(),
                    name: "web".into(),
                    repos: vec![RepoRef::local("/r/b"), RepoRef::local("/r/a")],
                },
                Workspace {
                    id: "w2".into(),
                    name: "ops".into(),
                    repos: Vec::new(),
                },
            ],
            ..Store::default()
        });
        board
    }

    fn paths(row: &TabRow) -> Vec<&str> {
        row.tabs.iter().map(|tab| tab.path.as_str()).collect()
    }

    #[test]
    fn 没选过是第一个工作区_成员按加进来的先后() {
        let board = board();
        let row = board.tab_row(AUTO, &[], &[], Some("/r/a"), &[]);
        assert_eq!(row.pick, "w1");
        assert_eq!(paths(&row), ["/r/b", "/r/a"]);
        assert_eq!(row.active, Some(1));
        let counts: Vec<(&str, usize)> = (row.choices.iter())
            .map(|choice| (choice.pick.as_str(), choice.count))
            .collect();
        assert_eq!(counts, [("*", 3), ("w1", 2), ("w2", 0), ("-", 1)]);
        // 删了的工作区也落到第一个上
        assert_eq!(board.tab_row("gone", &[], &[], None, &[]).pick, "w1");
    }

    #[test]
    fn 未加入工作区_和单独开着的() {
        let board = board();
        let row = board.tab_row(UNBOUND, &[], &[], Some("/elsewhere/x"), &[]);
        assert_eq!(paths(&row), ["/r/c", "/elsewhere/x"]);
        assert_eq!(row.active, Some(1));
        // 别的工作区的仓库在清单里：不加标签，也没有选中的
        let row = board.tab_row(UNBOUND, &[], &[], Some("/r/a"), &[]);
        assert_eq!(paths(&row), ["/r/c"]);
        assert_eq!(row.active, None);
    }

    #[test]
    fn 开过的单独仓库切走后还有标签() {
        let board = board();
        let opened = ["/elsewhere/x".to_string()];
        let row = board.tab_row(UNBOUND, &[], &[], Some("/r/c"), &opened);
        assert_eq!(paths(&row), ["/r/c", "/elsewhere/x"]);
        assert_eq!(row.active, Some(0));
    }

    #[test]
    fn 固定的子仓库带上所在的仓库_拖动排序() {
        let board = board();
        let pinned = ["/r/a/sub".to_string()];
        let row = board.tab_row("w1", &pinned, &[], Some("/r/a/sub"), &[]);
        assert_eq!(paths(&row), ["/r/a/sub", "/r/b", "/r/a"]);
        assert_eq!(row.tabs[0].root.as_deref(), Some("a"));
        assert!(row.tabs[0].pinned);
        assert_eq!(row.active, Some(0));
        let moved = board
            .tab_move("w1", &pinned, &[], None, &[], "/r/a", "/r/b", false)
            .unwrap();
        assert_eq!(moved.order, ["/r/a", "/r/b"]);
        let moved = board
            .tab_move("w1", &pinned, &[], None, &[], "/r/b", "/r/a/sub", true)
            .unwrap();
        assert_eq!(moved.pinned, ["/r/a/sub", "/r/b"]);
    }
}
