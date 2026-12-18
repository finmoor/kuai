//! 「管理此主机」的仓库页：主机上登记的仓库、工作区筛选、所属工作区、改名、移除（同电脑版
//! `fr-app/src/manager.rs` 的「仓库」一节）。写都走 `state.apply`：这里只拼动作，界面去调。

use anyhow::{Result, bail};
use fr_core::chip::{HUES, hue_slots};
use fr_core::i18n::tr;
use fr_core::store::{Op, RepoRef, WorktreeSetup, new_workspace_id, unique_name};
use fr_core::tf;
use serde::Serialize;

use crate::board::{Board, GroupKind, RowState};

/// 筛选里「未加入工作区」的键。
pub const UNBOUND: &str = "-";

#[derive(Debug, Serialize)]
pub struct ReposPage {
    /// 登记的仓库数
    pub total: usize,
    /// 「全部」、各工作区、有工作区时的「未加入」
    pub filters: Vec<Filter>,
    /// 筛过的
    pub rows: Vec<RepoRow>,
}

#[derive(Debug, Serialize)]
pub struct Filter {
    /// 空的是「全部」，[`UNBOUND`] 是「未加入」，别的是工作区 id
    pub key: String,
    pub name: String,
    pub count: usize,
    /// 工作区的颜色（第几种，共 [`HUES`] 种，同电脑版 `workspace_hues`）；全部、未加入没有
    pub hue: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct RepoRow {
    /// 登记的写法
    pub path: String,
    /// 显示的名字：起了名字的用名字，没起是目录名
    pub name: String,
    /// 目录名（改名框留空时用它）
    pub dir: String,
    /// 起了名字
    pub named: bool,
    /// 所在的工作区（这台主机上的），按工作区的先后
    pub workspaces: Vec<WorkspaceRef>,
    /// 还在的终端（不算对话、定时任务、已退出的；同电脑版 `terminal_summary`）
    pub terms: usize,
    /// 终端徽标的圆点：最要紧的那个的状态（`need` 要人处理、`run` 运行中或有新回复、`quiet`、`idle`、
    /// `unknown`）；没有终端是空的
    pub term_dot: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceRef {
    pub id: String,
    pub name: String,
    pub hue: usize,
}

/// 新建工作区：起好的 id 和要发的动作。
#[derive(Debug, Serialize)]
pub struct Made {
    pub id: String,
    pub ops: Vec<Op>,
}

impl Board {
    /// 仓库页：`filter` 是 [`Filter::key`]。工作区没了的筛选当「全部」。
    pub fn repos_page(&self, filter: &str, online: bool) -> ReposPage {
        let store = self.store();
        let repos: Vec<&String> = {
            let mut seen: Vec<&String> = Vec::new();
            // 主机上同一个仓库登记了两次的只列一次
            for repo in &store.repos {
                if !seen.iter().any(|known| self.same(known, repo)) {
                    seen.push(repo);
                }
            }
            seen
        };
        let terms = self.terms_by_repo(online);
        let hues = hue_slots(store.workspaces.iter().map(|ws| ws.name.as_str()));
        let rows: Vec<RepoRow> = (repos.iter())
            .map(|path| {
                let workspaces = (store.workspaces.iter().zip(&hues))
                    .filter(|(ws, _)| ws.repos.iter().any(|r| self.is_local(r, path)))
                    .map(|(ws, slot)| WorkspaceRef {
                        id: ws.id.clone(),
                        name: ws.name.clone(),
                        hue: slot % HUES,
                    })
                    .collect();
                let (terms, term_dot) = (terms.iter())
                    .find(|(key, ..)| self.same(key, path))
                    .map_or((0, ""), |(_, n, dot)| (*n, *dot));
                RepoRow {
                    name: self.name_of(GroupKind::Repo, path),
                    dir: dir_name(path),
                    named: (store.names.iter()).any(|(key, _)| self.same(key, path)),
                    path: path.to_string(),
                    workspaces,
                    terms,
                    term_dot,
                }
            })
            .collect();
        let mut filters = vec![Filter {
            key: String::new(),
            name: tr("全部").to_string(),
            count: rows.len(),
            hue: None,
        }];
        for (ws, slot) in store.workspaces.iter().zip(&hues) {
            filters.push(Filter {
                key: ws.id.clone(),
                name: ws.name.clone(),
                count: (rows.iter())
                    .filter(|row| row.workspaces.iter().any(|w| w.id == ws.id))
                    .count(),
                hue: Some(slot % HUES),
            });
        }
        if !store.workspaces.is_empty() {
            filters.push(Filter {
                key: UNBOUND.to_string(),
                name: tr("未加入").to_string(),
                count: rows.iter().filter(|row| row.workspaces.is_empty()).count(),
                hue: None,
            });
        }
        let known = filters.iter().any(|f| f.key == filter);
        let rows = (rows.into_iter())
            .filter(|row| match filter {
                _ if !known => true,
                "" => true,
                UNBOUND => row.workspaces.is_empty(),
                id => row.workspaces.iter().any(|w| w.id == id),
            })
            .collect();
        ReposPage {
            total: repos.len(),
            filters,
            rows,
        }
    }

    /// 新建工作区（名字重了加数字），`repo` 给了一并加进去。
    pub fn workspace_new(&self, name: &str, repo: Option<&str>) -> Made {
        let store = self.store();
        let id = new_workspace_id(store);
        let name = unique_name(name, store.workspaces.iter().map(|w| w.name.as_str()));
        let mut ops = vec![Op::AddWorkspace {
            id: id.clone(),
            name,
        }];
        if let Some(repo) = repo {
            ops.push(Op::AddToWorkspace {
                id: id.clone(),
                repo: RepoRef::local(repo),
            });
        }
        Made { id, ops }
    }

    /// 工作区改名（和别的重了加数字）。
    pub fn workspace_rename(&self, id: &str, name: &str) -> Vec<Op> {
        let others = (self.store().workspaces.iter())
            .filter(|w| w.id != id)
            .map(|w| w.name.as_str());
        vec![Op::RenameWorkspace {
            id: id.to_string(),
            name: unique_name(name, others),
        }]
    }

    /// 删工作区（仓库还在列表里）。最后一个不能删。
    pub fn workspace_remove(&self, id: &str) -> Result<Vec<Op>> {
        if self.store().workspaces.len() <= 1 {
            bail!(tr("无法删除最后一个工作区。"));
        }
        Ok(vec![Op::RemoveWorkspace { id: id.to_string() }])
    }

    /// 仓库加进（`on`）、移出工作区。
    pub fn workspace_member(&self, id: &str, repo: &str, on: bool) -> Vec<Op> {
        let (id, repo) = (id.to_string(), RepoRef::local(repo));
        vec![match on {
            true => Op::AddToWorkspace { id, repo },
            false => Op::RemoveFromWorkspace { id, repo },
        }]
    }

    /// 仓库改名：空的、和目录名一样的是不要起的名字了。
    pub fn repo_rename(&self, path: &str, name: &str) -> Vec<Op> {
        let name = name.trim();
        let name = (!name.is_empty() && name != dir_name(path)).then(|| name.to_string());
        vec![Op::RenameRepo {
            path: path.to_string(),
            name,
        }]
    }

    /// 仓库从列表里移除（工作区里的一并去掉，仓库本身不动）。
    pub fn repo_remove(&self, path: &str) -> Vec<Op> {
        vec![Op::RemoveRepo {
            path: path.to_string(),
        }]
    }

    /// 工作区里这台主机上的一个仓库是不是 `path`。
    fn is_local(&self, repo: &RepoRef, path: &str) -> bool {
        repo.server.is_none() && self.same(&repo.path, path)
    }

    /// 各仓库（按会话的目录）还在的终端数和徽标圆点（同电脑版 `terminal_summary`）：对话会话、定时任务的、
    /// 已退出的不算；圆点取最要紧的：要人处理 > 运行中、有新回复 > 静默 > 空闲 > 状态未知。
    fn terms_by_repo(&self, online: bool) -> Vec<(String, usize, &'static str)> {
        (self.groups(online).into_iter())
            .filter(|group| group.kind == GroupKind::Repo)
            .filter_map(|group| {
                let alive: Vec<RowState> = (group.sessions.iter())
                    .filter(|row| !row.chat && row.state != RowState::Exited)
                    .map(|row| row.state)
                    .collect();
                let rank = |state: &RowState| match state {
                    RowState::Waiting | RowState::Failed => 0,
                    RowState::Running | RowState::Unread | RowState::Waking => 1,
                    RowState::Quiet => 2,
                    RowState::Idle | RowState::Asleep => 3,
                    _ => 4,
                };
                let dot = match alive.iter().min_by_key(|state| rank(state))? {
                    RowState::Waiting | RowState::Failed => "need",
                    RowState::Running | RowState::Unread | RowState::Waking => "run",
                    RowState::Quiet => "quiet",
                    RowState::Idle | RowState::Asleep => "idle",
                    _ => "unknown",
                };
                Some((group.key, alive.len(), dot))
            })
            .collect()
    }

    /// 几个仓库（子仓库）显示的名字：起过名字的用起的名字，没起过是目录名（同电脑版 `sub_names`）。
    pub fn repo_labels(&self, paths: &[String]) -> Vec<String> {
        (paths.iter())
            .map(|path| self.name_of(GroupKind::Repo, path))
            .collect()
    }
}

/// 工作树设置页上面的表单：存着的设置、「新工作树的位置」空着时用的位置。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WorktreeForm {
    pub setup: WorktreeSetup,
    pub example: String,
}

/// 「此仓库的工作树」的一行。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WorktreeRow {
    /// 显示的目录（仓库路径用反斜杠写的，这里也换成反斜杠）
    pub path: String,
    /// 打开时用的（git 给的写法）；主工作树、目录没了的是空的
    pub open: String,
    /// 分支；分离的 HEAD 写成「（分离的 HEAD）」
    pub branch: String,
    /// 状态：主工作树、目录不存在、几个会话、几个文件未提交，都不是是空的
    pub state: String,
    /// 状态的颜色：`mut`（主工作树、目录不存在）、`warn`（有没提交的文件），别的是空的
    pub tone: &'static str,
}

impl Board {
    pub fn worktree_form(&self, path: &str) -> WorktreeForm {
        WorktreeForm {
            setup: self.store().worktree_of(path, self.windows()),
            example: fr_core::worktree::default_path(path, ""),
        }
    }

    /// 新建页「新工作树」下面那一行（同电脑版 `new_form`）：建在哪、准备什么、拷哪些文件。
    pub fn place_note(&self, repo: &str, branch: &str) -> String {
        let setup = self.store().worktree_of(repo, self.windows());
        let path = match setup.dir.is_empty() {
            true => fr_core::worktree::default_path(repo, branch),
            false => fr_core::worktree::in_dir(&setup.dir, branch),
        };
        let mut notes = vec![tf!("位置 {path}", path)];
        if !setup.prep.is_empty() {
            notes.push(tf!("准备：{command}", command = setup.prep.as_str()));
        }
        if !setup.copy.is_empty() {
            notes.push(tf!("复制：{files}", files = setup.copy.join(tr("、"))));
        }
        notes.join(" · ")
    }

    /// 保存工作树设置。`after`：只改「会话结束后」（点了马上存，没保存的字不带上）。
    pub fn worktree_save(&self, path: &str, typed: WorktreeSetup, after_only: bool) -> Vec<Op> {
        let stored = self.store().worktree_of(path, self.windows());
        let setup = match after_only {
            true => WorktreeSetup {
                after: typed.after,
                ..stored.clone()
            },
            false => WorktreeSetup {
                after: stored.after,
                dir: typed.dir.trim().to_string(),
                prep: typed.prep.trim().to_string(),
                copy: (typed.copy.iter())
                    .map(|line| line.trim().to_string())
                    .filter(|line| !line.is_empty())
                    .collect(),
            },
        };
        if setup == stored {
            return Vec::new();
        }
        vec![Op::SetWorktree {
            path: path.to_string(),
            setup,
        }]
    }

    /// `worktree.list` 问来的行，算成表格里的。
    pub fn worktree_rows(&self, repo: &str, rows: Vec<WorktreeRowRaw>) -> Vec<WorktreeRow> {
        (rows.into_iter())
            .map(|tree| {
                let sessions = match tree.main {
                    true => 0,
                    false => self.sessions_in(&tree.path),
                };
                let state = match (tree.main, tree.gone, sessions, tree.changed) {
                    (true, ..) => tr("主工作树").to_string(),
                    (_, true, ..) => tr("目录不存在").to_string(),
                    (_, _, n, _) if n > 0 => tf!("{n} 个会话", n = n.to_string()),
                    (_, _, _, n) if n > 0 => tf!("{n} 个文件未提交", n = n.to_string()),
                    _ => String::new(),
                };
                let tone = match (tree.main || tree.gone, sessions, tree.changed) {
                    (true, ..) => "mut",
                    (false, 0, n) if n > 0 => "warn",
                    _ => "",
                };
                // git 给的是正斜杠：仓库路径用反斜杠写的（Windows）也换成反斜杠
                let path = match repo.contains('\\') {
                    true => tree.path.replace('/', "\\"),
                    false => tree.path.clone(),
                };
                WorktreeRow {
                    open: match tree.main || tree.gone {
                        true => String::new(),
                        false => tree.path.clone(),
                    },
                    path,
                    branch: match tree.branch.is_empty() {
                        true => tr("（分离的 HEAD）").to_string(),
                        false => tree.branch,
                    },
                    state,
                    tone,
                }
            })
            .collect()
    }
}

pub use fr_core::worktree::Row as WorktreeRowRaw;

/// 路径的最后一段。
fn dir_name(path: &str) -> String {
    let path = path.replace('\\', "/");
    let path = path.trim_end_matches('/');
    path.rsplit('/').next().unwrap_or(path).to_string()
}

#[cfg(test)]
mod tests {
    use fr_core::store::{Store, Workspace};

    use super::*;

    fn board() -> Board {
        let mut board = Board::new(None, false);
        board.set_store(Store {
            repos: vec!["/work/a".into(), "/work/b".into(), "/work/c/".into()],
            names: [("/work/b".to_string(), "Bee".to_string())].into(),
            workspaces: vec![
                Workspace {
                    id: "w1".into(),
                    name: "公司".into(),
                    repos: vec![RepoRef::local("/work/a"), RepoRef::local("/work/b")],
                },
                Workspace {
                    id: "w2".into(),
                    name: "个人".into(),
                    repos: vec![RepoRef {
                        server: Some("s1".into()),
                        path: "/work/c".into(),
                    }],
                },
            ],
            ..Store::default()
        });
        board
    }

    #[test]
    fn 仓库页_筛选和所属工作区() {
        let board = board();
        let page = board.repos_page("", true);
        let keys: Vec<(&str, usize)> = (page.filters.iter())
            .map(|f| (f.key.as_str(), f.count))
            .collect();
        assert_eq!(keys, [("", 3), ("w1", 2), ("w2", 0), (UNBOUND, 1)]);
        let b = &page.rows[1];
        assert_eq!(
            (b.name.as_str(), b.dir.as_str(), b.named),
            ("Bee", "b", true)
        );
        // 别的主机上同路径的仓库不算这台的
        assert!(page.rows[2].workspaces.is_empty());
        assert_eq!(board.repos_page(UNBOUND, true).rows.len(), 1);
        // 没有的工作区当「全部」
        assert_eq!(board.repos_page("w9", true).rows.len(), 3);
    }

    #[test]
    fn 工作区_重名加数字_最后一个不能删() {
        let board = board();
        let made = board.workspace_new("公司", Some("/work/c"));
        assert!(matches!(&made.ops[0], Op::AddWorkspace { name, .. } if name == "公司 2"));
        assert_eq!(made.ops.len(), 2);
        assert!(
            matches!(&board.workspace_rename("w2", " 公司 ")[0], Op::RenameWorkspace { name, .. } if name == "公司 2")
        );
        assert!(board.workspace_remove("w1").is_ok());
        let mut one = Board::new(None, false);
        one.set_store(Store {
            workspaces: vec![Workspace {
                id: "w1".into(),
                name: "x".into(),
                repos: vec![],
            }],
            ..Store::default()
        });
        assert!(one.workspace_remove("w1").is_err());
    }

    #[test]
    fn 仓库改名_空的和目录名一样的是去掉名字() {
        let board = board();
        let name = |text: &str| match &board.repo_rename("/work/b", text)[0] {
            Op::RenameRepo { name, .. } => name.clone(),
            _ => unreachable!(),
        };
        assert_eq!(name(" 蜂 ").as_deref(), Some("蜂"));
        assert_eq!(name(""), None);
        assert_eq!(name("b"), None);
    }

    #[test]
    fn 工作树设置_只改结束后不带上没保存的字_没变不存() {
        use fr_core::store::AfterEnd;
        let mut board = board();
        let mut store = board.store().clone();
        store.worktrees.insert(
            "/work/a".into(),
            WorktreeSetup {
                prep: "npm ci".into(),
                ..WorktreeSetup::default()
            },
        );
        board.set_store(store);
        let typed = WorktreeSetup {
            dir: " /trees ".into(),
            prep: "pnpm i".into(),
            copy: vec![" .env* ".into(), "  ".into()],
            after: AfterEnd::Clean,
        };
        let ops = board.worktree_save("/work/a", typed.clone(), true);
        let [Op::SetWorktree { setup, .. }] = ops.as_slice() else {
            panic!("只改结束后");
        };
        assert_eq!(
            (setup.prep.as_str(), setup.dir.as_str(), setup.after),
            ("npm ci", "", AfterEnd::Clean)
        );
        let ops = board.worktree_save("/work/a", typed, false);
        let [Op::SetWorktree { setup, .. }] = ops.as_slice() else {
            panic!("保存");
        };
        assert_eq!(setup.dir, "/trees");
        assert_eq!(setup.copy, [".env*"]);
        assert_eq!(setup.after, AfterEnd::Ask, "保存不改结束后");
        let same = board.worktree_form("/work/a").setup;
        assert!(board.worktree_save("/work/a", same, false).is_empty());
        assert_eq!(board.worktree_form("/work/b").example, "/work/b.worktrees/");
    }
}
