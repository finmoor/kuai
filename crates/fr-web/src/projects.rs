//! 项目（[`fr_front::projects`]）：看的都是 JSON，改的回要发的动作（`state.apply`）。

use fr_core::folders::Brief;
use fr_core::store::Op;
use fr_front::belt::Tile;
use fr_front::pick::PickItem;
use fr_front::projects::{self, FolderPanel, Join};
use serde::Serialize;
use wasm_bindgen::prelude::*;

use crate::manage::{Made, RepoRow};
use crate::pick::read;
use crate::{Host, json};

/// 「选择项目或仓库」。
#[derive(Serialize)]
struct Places {
    items: Vec<PickItem>,
    /// 选着的是哪一行
    on: String,
}

/// 「添加目录」能选的。
#[derive(Serialize)]
struct Candidates {
    tiles: Vec<Tile>,
    /// 还归在一类里的：那一类别的目录能一次加进来
    join: Option<Join>,
}

/// 管理页的「项目」。
#[derive(Serialize)]
struct Page {
    projects: Vec<FolderPanel>,
    /// 不在项目中的仓库
    loose: Vec<RepoRow>,
    /// 登记了几个仓库
    total: usize,
}

/// 哪一行指的是哪个目录（收在项目里的那些，编号前面带着项目）。
#[wasm_bindgen]
pub fn place_path(id: &str) -> String {
    projects::picked(id).to_string()
}

#[wasm_bindgen]
impl Host {
    /// 「选择项目或仓库」的各行，`dir` 选着的那个。`recent`：最近用过的，近的在前。
    pub fn places(&self, recent: Vec<String>, dir: &str) -> String {
        let (store, repos) = (self.board.store(), self.board.repo_views());
        let windows = self.board.windows();
        let items = projects::places(store, &repos, &recent, windows, |path| {
            // 列表里登记的写法不一样时照登记的
            let listed = repos.iter().find(|one| self.board.same(&one.path, path));
            listed.map_or(path, |one| &one.path).to_string()
        });
        let on = projects::row_of(&items, dir);
        json(&Places { items, on })
    }

    /// 项目 `id` 的各个目录（[`FolderPanel`]）；没有了的是 null。`brief`：`project.brief` 回的，还没读到的不给。
    pub fn project_panel(&self, id: &str, brief: Option<String>) -> Result<String, JsError> {
        let brief: Option<Brief> = brief.as_deref().map(read).transpose()?;
        let windows = self.board.windows();
        let panel = projects::panel(self.board.store(), id, brief.as_ref(), windows);
        Ok(json(&panel))
    }

    /// 分支、改动照哪些仓库读。
    pub fn project_repos(&self, id: &str, brief: Option<String>) -> Result<Vec<String>, JsError> {
        let brief: Option<Brief> = brief.as_deref().map(read).transpose()?;
        let windows = self.board.windows();
        let panel = projects::panel(self.board.store(), id, brief.as_ref(), windows);
        Ok(panel.map_or_else(Vec::new, |panel| panel.repos()))
    }

    /// 能加进 `path` 的项目的：`{tiles, join}`。
    pub fn project_candidates(&self, path: &str, recent: Vec<String>) -> String {
        let (store, windows) = (self.board.store(), self.board.windows());
        json(&Candidates {
            tiles: projects::candidates(store, path, &recent, windows),
            join: projects::join(store, path, windows),
        })
    }

    /// 给 `path` 加目录，没有项目的新建：`{id, ops}`。
    pub fn project_add(&self, path: &str, dirs: Vec<String>) -> String {
        let (id, ops) = projects::add(self.board.store(), path, &dirs, self.board.windows());
        json(&Made { id, ops })
    }

    /// 目录 `path` 在哪些项目里，不在哪些里（[`projects::Home`]）。
    pub fn project_homes(&self, path: &str) -> String {
        let windows = self.board.windows();
        json(&projects::homes(self.board.store(), path, windows))
    }

    /// 把 `path` 加进项目 `id`。
    pub fn project_into(&self, id: &str, path: &str) -> String {
        json(&[projects::into(id, path)])
    }

    /// 起始目录换成 `path`。
    pub fn project_start(&self, id: &str, path: &str) -> String {
        json(&[projects::start(id, path)])
    }

    pub fn project_rename(&self, id: &str, name: &str) -> String {
        json(&projects::rename(self.board.store(), id, name))
    }

    /// 目录 `path` 的说明。
    pub fn project_about(&self, id: &str, path: &str, text: &str) -> String {
        json(&[projects::about(id, path, text)])
    }

    /// 从项目中移除目录 `path`。
    pub fn project_remove(&self, id: &str, path: &str) -> String {
        let windows = self.board.windows();
        json(&projects::remove(self.board.store(), id, path, windows))
    }

    /// 拆散项目。
    pub fn project_split(&self, id: &str) -> String {
        json::<[Op; 1]>(&[projects::split(id)])
    }

    /// 目录 `from` 搬到了 `to`。
    pub fn project_moved(&self, id: &str, from: &str, to: &str) -> String {
        let windows = self.board.windows();
        json(&projects::moved(self.board.store(), id, from, to, windows))
    }

    /// 管理页：`{projects, loose, total}`。
    pub fn projects_page(&self) -> String {
        let (store, windows) = (self.board.store(), self.board.windows());
        let (ids, loose) = projects::split_repos(store, windows);
        let rows = self.board.repos_page("", self.online).rows;
        json(&Page {
            projects: (ids.iter())
                .filter_map(|id| projects::panel(store, id, None, windows))
                .collect(),
            loose: (rows.into_iter())
                .filter(|row| loose.contains(&row.path))
                .collect(),
            total: store.repos.len(),
        })
    }
}
