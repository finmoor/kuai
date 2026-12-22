//! 从会话、定时任务到 Git、文件页：打开会话里点到的文件、目录，打开会话开在的目录。
//!
//! 点到的不一定在会话所在的仓库里（别的仓库、`/tmp` 里的日志），会话也不一定开在仓库里（「其他目录…」、
//! 临时会话）。先问主机它在哪个仓库里（`repo.locate`）：
//! - 在仓库里的打开那个仓库。列表里没有的登记进去（没加入工作区的那一组）；列表里的仓库里面的子仓库、
//!   别的仓库的工作树只打开，不登记（AI 建的工作树用完就删，登记了会留下打不开的一行）。
//! - 不在仓库里的按普通目录打开：文件页照用，Git 页带「初始化仓库」（见 `RepoView::is_plain`）。不替
//!   用户 `git init`：点开 `~/.claude/settings.json`、`/etc/nginx` 里的文件不该多出一个 `.git`。

use fr_channel::Channel;
use fr_core::protocol::is_session_dir;
use fr_core::repo::Located;
use fr_core::term_link::{parent_dir, split_absolute, within};
use fr_ui::machines::machine_of;
use fr_ui::settings::RepoEntry;
use gpui_kit::*;

use super::{Page, Workspace, scope};

/// 打开以后在文件页显示的：相对路径、行列、是不是目录。
struct Spot {
    path: String,
    at: Option<(u32, u32)>,
    dir: bool,
}

impl Workspace {
    /// 会话里点了文件、目录：到文件页打开。`path` 相对会话所在的 `entry`，在它外面的是绝对路径。
    pub(crate) fn open_session_path(
        &mut self,
        entry: &RepoEntry,
        path: String,
        at: Option<(u32, u32)>,
        dir: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let outside = split_absolute(&path).is_some();
        if !outside && self.overview.read(cx).is_git_repo(entry, cx) {
            let spot = Some(Spot { path, at, dir });
            return self.open_at(entry.clone(), false, spot, window, cx);
        }
        let full = match outside {
            true => path,
            false => fr_ui::open_with::full_path(&entry.path, entry.server.is_some(), &path),
        };
        self.open_located(entry, full, at, dir, true, window, cx);
    }

    /// 从会话页点标题栏的「Git」「文件」，看着的会话没开在仓库里：该打开的是它的目录。临时会话的目录
    /// 只有文件可看，「Git」照旧到上次看的仓库。
    pub(super) fn session_dir_to_show(&self, files: bool, cx: &App) -> Option<RepoEntry> {
        if self.page != Page::Terms || self.showing_settings {
            return None;
        }
        let overview = self.overview.read(cx);
        let entry = overview.current_entry()?;
        let plain = scope::on_host(&self.host, &entry) && !overview.is_git_repo(&entry, cx);
        (plain && (files || !is_session_dir(&entry.path))).then_some(entry)
    }

    /// 打开会话开在的目录 `entry`（不是仓库的）：可能后来在里面 `git init` 了，先问一次。
    pub(super) fn open_session_dir(
        &mut self,
        entry: &RepoEntry,
        files: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_located(entry, entry.path.clone(), None, true, files, window, cx);
    }

    /// 找到 `full`（完整路径）所在的仓库打开，不在仓库里的按普通目录打开。`entry` 是会话所在的仓库、
    /// 目录。`files` 为假时看 Git 页。
    #[allow(clippy::too_many_arguments)]
    fn open_located(
        &mut self,
        entry: &RepoEntry,
        full: String,
        at: Option<(u32, u32)>,
        dir: bool,
        files: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let channel = match &entry.server {
            None => Some(Channel::Local),
            Some(_) => (self.board.read(cx).conn(machine_of(entry))).map(Channel::Remote),
        };
        // 没连着：直接打开，那一页自己连、写连接的进展
        let Some(channel) = channel else {
            return self.open_found(entry, None, full, at, dir, files, window, cx);
        };
        let asked = channel.repo_locate(&match dir {
            true => full.clone(),
            false => parent_dir(&full),
        });
        let entry = entry.clone();
        cx.spawn_in(window, async move |this, cx| {
            // 目录没了、仓库打不开的：照普通目录打开，那一页写原因
            let found = asked.await.ok();
            this.update_in(cx, |this, window, cx| {
                this.open_found(&entry, found, full, at, dir, files, window, cx)
            })
            .ok();
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn open_found(
        &mut self,
        entry: &RepoEntry,
        found: Option<Located>,
        full: String,
        at: Option<(u32, u32)>,
        dir: bool,
        files: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let worktree = found.as_ref().is_some_and(|found| found.worktree);
        let plain = found.as_ref().is_some_and(|found| found.root.is_none());
        let repo = found.and_then(|found| found.root).and_then(|root| {
            let path = within(&root, &full)?;
            Some((fr_ui::open_dir::entry(entry.server.clone(), &root), path))
        });
        let (target, path) = match repo {
            Some((repo, path)) => {
                let known = scope::candidates(self.app.read(cx), &self.host);
                let listed = known.iter().find(|one| one.same_repo(&repo)).cloned();
                let nested = known.iter().any(|one| one.contains(&repo));
                if listed.is_none() && !nested && !worktree {
                    let host = self.host.clone();
                    self.app
                        .update(cx, |app, cx| app.adopt_repo(&host, &repo, cx));
                }
                (listed.unwrap_or(repo), path)
            }
            None => {
                let root = self.plain_root(entry, &full, dir, cx);
                let path = within(&root.path, &full).unwrap_or_default();
                (root, path)
            }
        };
        let spot = files.then_some(Spot { path, at, dir });
        self.open_at(target, plain, spot, window, cx);
    }

    /// 不在仓库里的 `full` 按哪个目录打开：会话开在的目录，已经打开着的普通目录，都不含它的就是它所在
    /// 的目录（目录是它自己）。
    fn plain_root(&self, entry: &RepoEntry, full: &str, dir: bool, cx: &App) -> RepoEntry {
        let holds = |one: &RepoEntry| within(&one.path, full).is_some();
        if !self.overview.read(cx).is_git_repo(entry, cx) && holds(entry) {
            return entry.clone();
        }
        let open = (self.tabs.iter())
            .filter(|tab| tab.entry.server == entry.server && holds(&tab.entry))
            .filter(|tab| tab.view.read(cx).is_plain())
            .max_by_key(|tab| tab.entry.path.len());
        if let Some(tab) = open {
            return tab.entry.clone();
        }
        let root = match dir {
            true => full.to_string(),
            false => parent_dir(full),
        };
        fr_ui::open_dir::entry(entry.server.clone(), &root)
    }

    /// 打开仓库、目录（`plain`：问过了，不是仓库）`entry` 自己（标签页里进着子仓库、别的工作树的退
    /// 出来），`spot` 有值时在文件页打开它，没有是看 Git 页。
    fn open_at(
        &mut self,
        entry: RepoEntry,
        plain: bool,
        spot: Option<Spot>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.want_files = spot.is_some();
        self.open(entry.clone(), window, cx);
        let Some(tab) = self.active_repo() else {
            return;
        };
        // 打开着的仓库的子仓库是在那个标签页里进去的（见 `open`）
        let view = match tab.entry.same_repo(&entry) {
            true => tab.view.clone(),
            false => tab.shown(cx),
        };
        view.update(cx, |view, cx| {
            // 一次退一层（子仓库的工作树里又进了一层的也退得回来）
            for _ in 0..4 {
                if !view.back_to_root(window, cx) {
                    break;
                }
            }
            if plain {
                view.become_plain(cx);
            }
            match spot {
                Some(Spot { path, at, dir }) => view.show_path(path, at, dir, window, cx),
                None => view.show_git_page(window, cx),
            }
        });
    }
}
