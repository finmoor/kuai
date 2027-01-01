//! 标题栏，分两行（原型 `docs/design/visual-refresh/`）：第一行是窗口的，从左到右是左栏的开关、主机按钮（这个
//! 窗口看的是哪台主机，点开换主机、管理主机）、后退前进、「会话、Git、文件、远程」和插件的页面，右边是主机
//! 占用（`host_status.rs`）、更新小牌、搜索、设置；设置、管理主机开着时页面后面多一个能关的标签。第二行是仓库的
//! （`repo_tabs.rs`），只在 Git、文件页有。两行左边那一段都和左栏一样宽，换页时不移位。

use fr_front::roll::RollView;
use fr_front::servers::{self, ServerItem, ServerWay};
use fr_ui::machines::LOCAL;
use fr_ui::marks;
use fr_ui::settings::WsPick;
use fr_ui::ui::Faces as _;
use gpui_kit::base::ObservedElement;
use gpui_kit::component::menu::PopupMenu;

use super::plugin_tabs::{MORE, SPARE, gauge};
use super::squeeze::{Parts, Shape, Wide};
use super::*;
use crate::host_status::{HostStatus, said};
use crate::update_view::PILL_BARE;

/// 标题栏右边几样之间的空隙
const TAIL_GAP: f32 = 4.;
/// 左边一段最窄到多少：侧栏按钮、主机名的头几个字、后退前进
const LEFT_TIGHT: f32 = 150.;

/// 标题栏上三个并排的页面。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Side {
    Sessions,
    Git,
    Files,
    /// 单独一格，不和前三个共用仓库、工作区
    Ssh,
}

impl Workspace {
    /// 标题栏上三个里亮着的是哪个；设置、管理主机、管理工作区盖着时都不亮。
    pub(super) fn side(&self, cx: &App) -> Option<Side> {
        if self.showing_settings {
            return None;
        }
        match self.page {
            Page::Terms | Page::Tasks => Some(Side::Sessions),
            Page::Ssh => Some(Side::Ssh),
            Page::Repo(ix) => {
                self.tabs
                    .get(ix)
                    .map(|tab| match tab.shown(cx).read(cx).on_files() {
                        true => Side::Files,
                        false => Side::Git,
                    })
            }
            Page::Empty => Some(match self.want_files {
                true => Side::Files,
                false => Side::Git,
            }),
            Page::Servers | Page::Plugin | Page::Link => None,
        }
    }

    // ---- 换主机 ----

    /// 主机按钮的菜单里点了一台：已经有它的窗口就切到那个窗口，没有就把这个窗口换成它；已停用的到它的
    /// 「连接」。
    fn pick_host(&mut self, host: String, window: &mut Window, cx: &mut Context<Self>) {
        if host == self.host {
            self.show_terms(window, cx);
            return;
        }
        match self.window_of(&host, cx) {
            Some(open) => cx.defer(move |cx| {
                open.handle
                    .update(cx, |_, window, _| window.activate_window())
                    .ok();
            }),
            None => {
                let disabled = self.app.read(cx).server_disabled(&host);
                self.set_host(host, window, cx);
                if disabled {
                    self.open_host_section(crate::manager::Section::Conn, window, cx);
                }
            }
        }
    }

    /// 主机 `host` 的「概览」：别的窗口看着它的到那个窗口，没有的这个窗口换成它。
    pub(super) fn overview_of(&mut self, host: &str, window: &mut Window, cx: &mut Context<Self>) {
        let section = crate::manager::Section::Overview;
        if host != self.host {
            if let Some(open) = self.window_of(host, cx) {
                return cx.defer(move |cx| {
                    crate::windows::on(&open, cx, |ws, window, cx| {
                        window.activate_window();
                        ws.open_host_section(section, window, cx);
                    });
                });
            }
            self.adopt_host(host.to_string(), window, cx);
        }
        self.open_host_section(section, window, cx);
    }

    /// 别的窗口里看着主机 `host` 的那个。
    pub(super) fn window_of(&self, host: &str, cx: &App) -> Option<crate::windows::Open> {
        crate::windows::all(cx).into_iter().find(|open| {
            open.workspace.entity_id() != self.me
                && open.workspace.upgrade().is_some_and(|ws| {
                    let ws = ws.read(cx);
                    ws.host == host && !ws.parked.get()
                })
        })
    }

    /// 窗口换到主机 `host`：这个窗口看过它就回到上次离开它时的那一页（会话、定时任务、SSH、哪个仓库的
    /// Git 或文件），没看过的到会话页；开着管理页时换成那台的管理页，停在同一栏。已经是它就只回到
    /// 会话页。
    pub fn set_host(&mut self, host: String, window: &mut Window, cx: &mut Context<Self>) {
        let managing = (self.page == Page::Servers && !self.showing_settings)
            .then(|| self.manager.read(cx))
            .filter(|manager| !manager.adding())
            .map(|manager| manager.section());
        if host != self.host {
            self.adopt_host(host, window, cx);
            if let Some(section) = managing {
                self.manager
                    .update(cx, |manager, cx| manager.keep_section(section, cx));
                return;
            }
            self.return_to_place(window, cx);
            return;
        }
        self.show_terms(window, cx);
    }

    /// 要离开现在这台主机了：记下在哪一页。管理页不记（换主机时它跟着换成那台的），留着之前记的。
    fn leave_host(&mut self, cx: &App) {
        let nav = self.here(cx);
        // 连接不跟着主机换，也不记
        if matches!(nav, Nav::Servers | Nav::Link(_)) {
            return;
        }
        let files = match &nav {
            Nav::Repo(_) => self.side(cx) == Some(Side::Files),
            _ => self.want_files,
        };
        self.places.insert(self.host.clone(), Place { nav, files });
    }

    /// 刚换到一台主机：回到上次离开它时的那一页；没记过、记的仓库已经不在这台上了就到会话页。会话页里
    /// 选中哪个会话、定时任务页里选中哪个任务，由那两页自己记（它们的 `set_host`）。
    fn return_to_place(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(place) = self.places.get(&self.host).cloned() else {
            return self.show_terms(window, cx);
        };
        log::info!("Restoring last view for this host: {:?}", place.nav);
        match place.nav {
            Nav::Repo(entry) => {
                // 这台上的仓库不用登记过（从会话的目录打开的没登记）；别的主机上的要还在这台的
                // 工作区里，不然一打开窗口就跟到它那台去了（见 `note_repo`）
                let here = scope::on_host(&self.host, &entry)
                    || scope::candidates(self.app.read(cx), &self.host)
                        .iter()
                        .any(|repo| repo.same_repo(&entry) || repo.contains(&entry));
                match here {
                    true => {
                        self.want_files = place.files;
                        self.open_in_side(entry, window, cx);
                    }
                    false => self.show_terms(window, cx),
                }
            }
            Nav::Empty => {
                self.want_files = place.files;
                self.show_side(place.files, window, cx);
            }
            Nav::Tasks => self.show_page(Page::Tasks, window, cx),
            Nav::Ssh => self.show_page(Page::Ssh, window, cx),
            // 还没连上时标签也没有：照样到这一页，连上了自己开
            Nav::Plugin { key, item, .. } => self.show_plugin(&key, Some(item), window, cx),
            Nav::Terms | Nav::Servers | Nav::Link(_) => self.show_terms(window, cx),
        }
    }

    /// 窗口换到主机 `host`：会话、定时任务、仓库那一行都只列它的；没连着就连。
    pub(super) fn adopt_host(&mut self, host: String, window: &mut Window, cx: &mut Context<Self>) {
        log::info!("Window switched to host {host:?}");
        self.leave_host(cx);
        self.host = host.clone();
        fr_ui::plugin_work::now_on(window, &host, cx);
        self.plugin_page = None;
        self.group = self.app.read(cx).host_view(&host).group;
        let primary = self.primary;
        if !primary {
            let state = fr_ui::appearance::window_state(window);
            crate::windows::note_place(self.handle, &host, state, cx);
        }
        self.app.update(cx, |app, cx| {
            if primary {
                app.set_window_host(&host, cx);
            }
            if host != LOCAL && app.knows_server(&host) {
                // 连接由 AppState 留着，这里不用等
                drop(app.connect(&host, cx));
            }
        });
        self.manager
            .update(cx, |page, cx| page.set_host(host.clone(), cx));
        self.overview.update(cx, |overview, cx| {
            overview.set_host(host.clone(), window, cx)
        });
        self.tasks_page
            .update(cx, |page, cx| page.set_host(host.clone(), cx));
        self.status
            .update(cx, |status, cx| status.set_host(host.clone(), cx));
        self.ssh_page.update(cx, |page, cx| page.set_host(host, cx));
        self.sync_title(window, cx);
        cx.notify();
    }

    /// 窗口看的那台主机被移除了：回到本机。只是和名单里另一条并成了一条的，换到留下的那条。
    pub(super) fn leave_removed_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        if app.server_gone(&self.host) {
            if let Some(to) = app.moved(&self.host).cloned() {
                return self.adopt_host(to, window, cx);
            }
            self.adopt_host(LOCAL.to_string(), window, cx);
            if matches!(self.page, Page::Empty | Page::Plugin) {
                self.show_terms(window, cx);
            }
        }
    }

    // ---- Git、文件 ----

    /// 标题栏的「Git」「文件」：已经在一个仓库上就只换页；从会话过来的打开看着的会话所在的仓库、目录，
    /// 没有就是这台主机上次看的、当前工作区的第一个；一个仓库都没有显示空的样子。
    pub fn show_side(&mut self, files: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.want_files = files;
        let target = match self.active_repo() {
            Some(tab) => Some(tab.entry.clone()),
            None => {
                if let Some(entry) = self.session_dir_to_show(files, cx) {
                    return self.open_session_dir(&entry, files, window, cx);
                }
                self.repo_to_show(cx)
            }
        };
        match target {
            Some(entry) => self.open_in_side(entry, window, cx),
            None => self.show_page(Page::Empty, window, cx),
        }
    }

    /// 不在仓库页上时点「Git」「文件」该打开哪个仓库。
    fn repo_to_show(&self, cx: &App) -> Option<RepoEntry> {
        let app = self.app.read(cx);
        if self.page == Page::Terms
            && !self.showing_settings
            && let Some(entry) = self.overview.read(cx).current_repo(cx)
            && scope::on_host(&self.host, &entry)
        {
            return Some(entry);
        }
        let view = app.host_view(&self.host);
        let known = scope::candidates(app, &self.host);
        let alive = |entry: &RepoEntry| {
            known
                .iter()
                .any(|repo| repo.same_repo(entry) || repo.contains(entry))
        };
        let pick = scope::resolve(app, &self.host, &self.group);
        view.repo
            .clone()
            .filter(alive)
            .or_else(|| {
                view.last
                    .get(&scope::last_key(&pick))
                    .cloned()
                    .filter(alive)
            })
            .or_else(|| scope::repos_of(app, &self.host, &pick).into_iter().next())
            .or_else(|| known.first().cloned())
    }

    /// 打开仓库，显示 Git 还是文件照标题栏上选的。
    pub(super) fn open_in_side(
        &mut self,
        entry: RepoEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open(entry, window, cx);
        self.apply_side(window, cx);
    }

    /// 当前仓库页换到标题栏上选的那一页（Git 或文件）。
    pub(super) fn apply_side(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let files = self.want_files;
        if let Some(tab) = self.active_repo() {
            tab.shown(cx).update(cx, |view, cx| match files {
                true => view.show_files(window, cx),
                false => view.show_git_page(window, cx),
            });
        }
        cx.notify();
    }

    /// 显示着的仓库换了：记下这台主机看的是它，仓库那一行换到它所在的工作区；不是这台主机的
    /// 仓库（从管理主机页打开的别的主机上的），窗口换到它所在的主机。
    pub(super) fn note_repo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.front_repo() else {
            return;
        };
        let foreign = {
            let app = self.app.read(cx);
            let home = scope::host_of(&entry);
            let listed = scope::candidates(app, &self.host)
                .iter()
                .any(|repo| repo.same_repo(&entry) || repo.contains(&entry));
            (home != self.host && !listed).then_some(home)
        };
        if let Some(home) = foreign {
            self.adopt_host(home, window, cx);
        }
        let host = self.host.clone();
        let (pick, row, last) = {
            let app = self.app.read(cx);
            // 那台的工作区还没读到（刚启动、没连上）：先不动选的那一组
            let loaded = app.workspaces_on(&host).is_some();
            let pick = match loaded && !scope::in_group(app, &host, &entry, &self.group) {
                true => scope::group_of(app, &host, &entry),
                false => self.group.clone(),
            };
            let row = scope::repos_of(app, &host, &pick);
            // 记在实际显示的那一组下（没选过时是第一个工作区，不是「未加入工作区」的空串）；
            // 工作区还没读到时不知道是哪一组，先不记
            let last = loaded.then(|| scope::last_key(&scope::resolve(app, &host, &pick)));
            (pick, row, last)
        };
        self.group = pick.clone();
        self.app.update(cx, |app, cx| {
            app.edit_host_view(&host, cx, |view| {
                if let Some(last) = last {
                    view.last.insert(last, entry.clone());
                }
                view.group = pick;
                view.repo = Some(entry);
            })
        });
        // 仓库那一行要知道各个仓库有哪些子仓库
        self.scan.update(cx, |scan, cx| scan.want(&row, cx));
    }

    /// 仓库那一行换一组（工作区下拉里选的）：回到这一组上次看的仓库，没有就是第一个；这一组是空的
    /// 显示空的样子。
    pub(super) fn pick_group(&mut self, pick: WsPick, window: &mut Window, cx: &mut Context<Self>) {
        let host = self.host.clone();
        let target = {
            let app = self.app.read(cx);
            let view = app.host_view(&host);
            let repos = scope::repos_of(app, &host, &pick);
            view.last
                .get(&scope::last_key(&scope::resolve(app, &host, &pick)))
                .filter(|last| {
                    repos
                        .iter()
                        .any(|repo| repo.same_repo(last) || repo.contains(last))
                })
                .cloned()
                .or_else(|| repos.into_iter().next())
        };
        self.group = pick.clone();
        self.app.update(cx, |app, cx| {
            app.edit_host_view(&host, cx, |view| view.group = pick)
        });
        match target {
            Some(entry) => self.open_in_side(entry, window, cx),
            None => self.show_page(Page::Empty, window, cx),
        }
    }

    /// 工作区下拉里的「新建工作区…」：建在这台主机上，建好换过去（空的，去管理工作区页加仓库）。
    pub(super) fn new_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let host = self.host.clone();
        let this = cx.entity().downgrade();
        ask_name(
            tr("新建工作区"),
            tr("例如「公司」或「个人」"),
            String::new(),
            tr("新建"),
            false,
            None,
            window,
            cx,
            move |name, window, cx| {
                this.update(cx, |this, cx| {
                    let key = this
                        .app
                        .update(cx, |app, cx| app.add_workspace(&host, &name, cx));
                    match key {
                        Some(key) => this.open_workspace(key, None, window, cx),
                        None => {
                            let text = tr("主机未连接，无法新建工作区。");
                            window.push_notification(Notification::warning(text), cx);
                        }
                    }
                })
                .ok();
            },
        );
    }

    /// 「管理仓库…」：到「管理此主机」的仓库列表，先筛到仓库那一行看着的那个工作区。
    pub(super) fn manage_workspaces(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let filter = {
            let app = self.app.read(cx);
            match scope::resolve(app, &self.host, &self.group) {
                WsPick::Workspace(id) => id,
                WsPick::Unbound => "-".to_string(),
                _ => String::new(),
            }
        };
        self.manager.update(cx, |manager, cx| {
            manager.show_section(crate::manager::Section::Repos, Some(filter), cx)
        });
        self.show_page(Page::Servers, window, cx);
    }

    /// 「管理 <主机>…」：打开这台主机的那一页。
    pub(super) fn manage_hosts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.manager
            .update(cx, |manager, cx| manager.stop_adding(cx));
        self.show_page(Page::Servers, window, cx);
    }

    /// 「添加主机…」：添加主机页（盖在管理页上）。
    pub(super) fn add_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_page(Page::Servers, window, cx);
        self.manager
            .update(cx, |manager, cx| manager.add_host(window, cx));
    }

    /// 关掉盖着的管理页（管理主机、管理工作区的标签上的 ×、Ctrl+W）：回到来的那一页，回不去就是
    /// 会话页。
    pub(super) fn close_admin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 添加主机页：先让它收尾（没连上的那台不留），它关了再回到这里
        if self.page == Page::Servers && self.manager.read(cx).adding() {
            self.manager
                .update(cx, |manager, cx| manager.close_adding(cx));
            return;
        }
        let was = self.page;
        self.travel(true, window, cx);
        if self.page == was || self.page == Page::Servers {
            self.show_page(Page::Terms, window, cx);
        }
    }

    /// 收起、展开左边一栏（标题栏的按钮、Ctrl+Shift+B）：三页共用一个开关。
    pub fn toggle_side_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.active_repo() {
            // 仓库页窄的时候会自己收起，展开只在这次运行里记着：交给它算
            Some(tab) => tab
                .shown(cx)
                .update(cx, |view, cx| view.toggle_sidebar(window, cx)),
            None => self.app.update(cx, |app, cx| {
                app.edit_layout(cx, |layout| {
                    layout.sidebar_collapsed = !layout.sidebar_collapsed
                })
            }),
        }
        cx.notify();
    }

    /// Ctrl+Tab、Ctrl+Shift+Tab：仓库标签里换到下一个、上一个，到头绕回去。
    pub fn cycle_tab(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.side(cx), Some(Side::Git | Side::Files)) {
            return;
        }
        let tabs = self.tab_spots(cx);
        let at = repo_tabs::active_index(&tabs, self.shown_repo(cx).as_ref());
        let count = tabs.len() as isize;
        if count == 0 {
            return;
        }
        let next = match at {
            Some(at) => (at as isize + step).rem_euclid(count),
            None if step > 0 => 0,
            None => count - 1,
        };
        self.open_in_side(tabs[next as usize].entry.clone(), window, cx);
    }

    // ---- 标题栏 ----

    pub(super) fn render_title_bar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let welcome = self.welcome(cx);
        let side = self.side(cx);
        let edge = self.side_edge(window, cx);
        let tied = edge.map(|edge| (edge - BAR_LEFT + 8.).max(LEFT_LEAST));
        self.follow_plugin_tabs(cx);
        let shape = self.shape(tied, side, window, cx);
        self.status
            .update(cx, |status, _| status.set_tight(!shape.hot));
        let narrow = !shape.names;
        let toggle = {
            let shut = self.side_shut(cx);
            let (icon, tip) = match shut {
                true => (IconName::PanelLeftOpen, tr("展开侧栏（Ctrl+Shift+B）")),
                false => (IconName::PanelLeftClose, tr("收起侧栏（Ctrl+Shift+B）")),
            };
            tool("side-toggle", icon, false, cx)
                .tooltip(move |window, cx| {
                    ui::tip(fr_ui::keymap::with_key(tip, "sidebar", cx), window, cx)
                })
                .on_click(cx.listener(|this, _, window, cx| this.toggle_side_panel(window, cx)))
        };
        let host = self.render_host_button(cx);
        let travel = h_flex()
            .flex_none()
            .child(self.render_travel(true, cx))
            .child(self.render_travel(false, cx));
        // 左边这一段和左栏一样宽：页面从左栏右边 12 的地方开始，和下面的标题对齐。左栏很窄时留够主机名
        let left = h_flex()
            .occlude()
            .flex_none()
            .gap(px(4.))
            .child(toggle)
            .child(host)
            .map(|left| match tied {
                Some(wide) => left.w(px(wide)).pr(px(8.)).child(travel.ml_auto()),
                None => left.child(travel),
            })
            // 都收了还放不下：主机名让一让
            .when(!shape.admin, |left| {
                left.max_w(px((shape.room + self.bar_fit.left.get()).max(LEFT_TIGHT)))
            });
        let sessions = self.render_sessions_entry(side == Some(Side::Sessions), narrow, cx);
        let git = self.render_side_entry(false, side == Some(Side::Git), narrow, cx);
        let files = self.render_side_entry(true, side == Some(Side::Files), narrow, cx);
        let ssh = page_segment(
            "page-ssh",
            IconName::Server,
            trc("标签", "远程"),
            side == Some(Side::Ssh),
            narrow,
            cx,
        )
        .test_support()
        .on_click(cx.listener(|this, _, window, cx| this.show_ssh(window, cx)))
        .tooltip(|window, cx| {
            let text = fr_ui::keymap::with_key(tr("远程（Ctrl+Shift+H）"), "page.ssh", cx);
            ui::tip(text, window, cx)
        });
        let plugins = self.render_plugin_tabs(shape.room, window, cx);
        let links = self.render_links(narrow, cx);
        let (bar_gauge, tail_gauge, pages_gauge) = {
            let this = cx.entity().downgrade();
            let fit = &self.bar_fit;
            (
                gauge(&fit.bar, this.clone()),
                gauge(&fit.tail, this.clone()),
                gauge(&fit.pages, this),
            )
        };
        // 有新版本、正在下、下好了：点开看说明、升级。放不下字的只留图标
        let pill = crate::update_view::title_pill(&self.updater, !shape.pill, cx);
        let admin = self.render_admin_tab(!shape.admin, cx);
        let find = tool("open-quick", IconName::Search, false, cx)
            .tooltip(|window, cx| {
                let text = fr_ui::keymap::with_key(tr("快速打开（Ctrl+P）"), "quick", cx);
                ui::tip(text, window, cx)
            })
            .on_click(cx.listener(|this, _, window, cx| this.quick_open(window, cx)));
        let settings = tool(
            "open-settings",
            IconName::Settings,
            self.showing_settings,
            cx,
        )
        .tooltip(|window, cx| {
            let text = fr_ui::keymap::with_key(tr("设置（Ctrl+,）"), "settings", cx);
            ui::tip(text, window, cx)
        })
        .on_click(cx.listener(|this, _, window, cx| this.toggle_settings(window, cx)));
        // Linux 上标题栏是自己画的，关闭按钮默认直接关窗口，不经 `on_window_should_close`：
        // 退出前问一下要走一遍
        let this = cx.entity().downgrade();
        let close = move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            let close = this
                .update(cx, |this, cx| this.close_requested(window, cx))
                .unwrap_or(true);
            if close {
                window.remove_window();
            }
        };
        TitleBar::new()
            .h(px(TITLE_HEIGHT))
            .pl(px(BAR_LEFT))
            .on_close_window(close)
            .child(
                h_flex()
                    .relative()
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .gap(px(4.))
                    .child(bar_gauge)
                    // 欢迎页：只有「开始使用」
                    .when(welcome, |bar| {
                        bar.child(page_segment(
                            "page-welcome",
                            IconName::Sparkles,
                            tr("开始使用"),
                            true,
                            false,
                            cx,
                        ))
                    })
                    .when(!welcome, |bar| {
                        bar.child(left).child(
                            h_flex()
                                .relative()
                                // 空隙也接住鼠标，不当拖窗口的地方。不能用「挡鼠标但放过滚轮」的那种：系统问
                                // 这一点是不是标题栏时，gpui 把被它挡住的拖动区也算上，真实鼠标点了就成了拖窗口
                                .occlude()
                                .flex_none()
                                .gap(px(2.))
                                .child(pages_gauge)
                                .child(sessions)
                                .child(git)
                                .child(files)
                                .child(ssh)
                                .children(plugins)
                                .children(links)
                                .children(admin),
                        )
                    })
                    // 这一段是空的：按住可以拖窗口
                    .child(div().flex_1().min_w(px(24.)).h_full())
                    .child(
                        h_flex()
                            .relative()
                            .occlude()
                            .flex_none()
                            .gap(px(TAIL_GAP))
                            .child(tail_gauge)
                            .when(!welcome, |tail| tail.child(self.status.clone()))
                            .children(pill)
                            .when(!welcome, |tail| tail.child(find))
                            .child(settings.mr(px(4.))),
                    ),
            )
    }

    /// 左栏收着没有。仓库页窄的时候会自己藏起侧栏：照它现在藏没藏着。
    fn side_shut(&self, cx: &App) -> bool {
        match self.active_repo() {
            Some(tab) => tab.shown(cx).read(cx).sidebar_hidden(cx),
            None => self.app.read(cx).settings.layout.sidebar_collapsed,
        }
    }

    /// 左栏的右边在哪；收着、没有左栏的是 None。
    pub(super) fn side_edge(&self, window: &Window, cx: &App) -> Option<f32> {
        let none = self.showing_settings || self.page == Page::Empty;
        (!none && !self.side_shut(cx)).then(|| {
            let layout = &self.app.read(cx).settings.layout;
            fr_ui::side_split::sidebar_open(layout, f32::from(window.viewport_size().width))
        })
    }

    /// 主机按钮：这个窗口看的是哪台主机，其他主机上有等着处理的名字旁带一个点。点开列出各台主机（换过去）、
    /// 「添加主机…」和「管理 <这台>…」。
    fn render_host_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let roll = fr_ui::roll::view(&self.app, cx).unwrap_or(RollView {
            can: true,
            listed: true,
            ..RollView::default()
        });
        let app = self.app.read(cx);
        let mut groups = host_groups(app, self.board.read(cx));
        if !roll.can {
            // 本机不可连接其他主机：名单里的连不上，只列本机（和正看着的）
            for group in groups.iter_mut().filter(|group| group.id.is_empty()) {
                (group.rows).retain(|row| row.host == LOCAL || row.host == self.host);
            }
        }
        let name = app.machine_name(&self.host);
        let (muted, waiting) = (cx.theme().muted_foreground, ui::tones(cx).wait_dot);
        let asked = roll.asks.first().map(|ask| ask.text.clone());
        let elsewhere = (groups.iter().flat_map(|group| &group.rows))
            .any(|row| row.host != self.host && row.waiting > 0)
            || asked.is_some();
        let current = self.host.clone();
        let linked = self.linked_hosts(cx);
        let (app, load) = (self.app.clone(), self.status.clone());
        let menu_name = name.clone();
        let this = cx.entity().downgrade();
        let tip: SharedString = match (asked, elsewhere) {
            (Some(asked), _) => asked.into(),
            (None, true) => tr("其他主机有待查看的会话").into(),
            (None, false) => tf!("主机：{name}", name = name.clone()).into(),
        };
        div()
            .min_w_0()
            .child(
                Button::new("host")
                    .ghost()
                    .small()
                    .w_full()
                    .max_w(px(220.))
                    .h(px(30.))
                    .px(px(8.))
                    .rounded(px(8.))
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap(px(6.))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(ui::text_px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(name),
                            )
                            .children(elsewhere.then(|| {
                                div()
                                    .flex_none()
                                    .mt(px(-8.))
                                    .ml(px(-3.))
                                    .size(px(6.))
                                    .rounded_full()
                                    .bg(waiting)
                            }))
                            .child(
                                Icon::new(IconName::ChevronDown)
                                    .size(px(13.))
                                    .flex_none()
                                    .text_color(muted),
                            ),
                    )
                    .tooltip(tip)
                    .dropdown_menu(move |menu, window, cx| {
                        load.update(cx, |load, cx| load.ask_all(true, cx));
                        let shut = load.downgrade();
                        cx.on_release(move |_, cx| {
                            shut.update(cx, |load, cx| load.ask_all(false, cx)).ok();
                        })
                        .detach();
                        // 放得下时不滚：滚动的菜单打开时会从头排一遍
                        let room = window.viewport_size().height - px(90.);
                        let long = menu_height(&groups) > room;
                        let mut menu = menu.min_w(px(264.)).max_w(px(360.));
                        if long {
                            menu = menu.max_h(room).scrollable(true);
                        }
                        let mut at = 0;
                        for group in groups.iter() {
                            if !group.id.is_empty() {
                                menu = menu.separator().item(source_head(group, &app, cx));
                                if !group.note.is_empty() {
                                    menu = menu.item(source_note(group.note.clone()));
                                }
                            }
                            for row in group.rows.iter() {
                                let (this, host) = (this.clone(), row.host.clone());
                                let on = host == current;
                                let go = row.linkable().then(|| Go {
                                    live: linked.contains(&LinkTo::Machine(row.host.clone())),
                                    this: this.clone(),
                                    menu: cx.entity().downgrade(),
                                });
                                let item = host_item(at, row, on, &app, &load, go);
                                menu = menu.item(item.on_click(move |_, window, cx| {
                                    let host = host.clone();
                                    this.update(cx, |this, cx| this.pick_host(host, window, cx))
                                        .ok();
                                }));
                                at += 1;
                            }
                        }
                        let manage = this.clone();
                        // 再开一个窗口（可以是同一台主机）
                        let (fresh, hosts) = (this.clone(), groups.clone());
                        menu = menu.separator().submenu(
                            tr("在新窗口打开"),
                            window,
                            cx,
                            move |sub, _, _| {
                                let mut sub = match long {
                                    true => sub.max_h(room).scrollable(true),
                                    false => sub,
                                };
                                for group in hosts.iter().filter(|group| !group.rows.is_empty()) {
                                    if !group.id.is_empty() {
                                        sub = sub.separator().label(group.name.clone());
                                    }
                                    for row in group.rows.iter() {
                                        let (fresh, host) = (fresh.clone(), row.host.clone());
                                        let item = PopupMenuItem::new(row.name.clone());
                                        sub = sub.item(item.on_click(move |_, _, cx| {
                                            let host = host.clone();
                                            fresh
                                                .update(cx, |this, cx| {
                                                    this.open_window(host, None, cx)
                                                })
                                                .ok();
                                        }));
                                    }
                                }
                                sub
                            },
                        );
                        // 还没有别的主机的，多半是在别处已经用着；不可连接其他主机的，先请求
                        let join = match (roll.listed, roll.can) {
                            (false, _) => Some(tr("加入已有主机…").to_string()),
                            (true, false) => Some(tf!("连接其他主机…（{n} 台）", n = roll.others)),
                            (true, true) => None,
                        };
                        if let Some(label) = join {
                            let app = app.clone();
                            menu = menu.item(PopupMenuItem::new(label).on_click(
                                move |_, window, cx| crate::join_dialog::show(&app, window, cx),
                            ));
                        }
                        for ask in &roll.asks {
                            let label = tf!("允许 {name} 连接其他主机…", name = ask.name.as_str());
                            let (app, machine) = (app.clone(), ask.machine.clone());
                            menu = menu.item(PopupMenuItem::new(label).on_click(
                                move |_, window, cx| fr_ui::roll::allow(&app, &machine, window, cx),
                            ));
                        }
                        // 加一台，和管当前这台，是两件事
                        let add = manage.clone();
                        menu.item(PopupMenuItem::new(tr("添加主机…")).on_click(
                            move |_, window, cx| {
                                add.update(cx, |this, cx| this.add_host(window, cx)).ok();
                            },
                        ))
                        .item(
                            PopupMenuItem::new(match current == LOCAL {
                                true => tr("管理本机…").to_string(),
                                false => tf!("管理 {name}…", name = menu_name.as_ref()),
                            })
                            .on_click(move |_, window, cx| {
                                manage
                                    .update(cx, |this, cx| this.manage_hosts(window, cx))
                                    .ok();
                            }),
                        )
                    }),
            )
            .into_any_element()
    }

    /// 后退、前进：提示里写会回到哪。
    fn render_travel(&self, back: bool, cx: &mut Context<Self>) -> ObservedElement<Stateful<Div>> {
        let target = self.travel_target(back, cx);
        let tip: SharedString = match (&target, back) {
            (Some(to), true) => {
                let tip = tf!("返回：{to}（Alt+←）", to = to.clone());
                fr_ui::keymap::with_key(&tip, "back", cx)
            }
            (Some(to), false) => {
                let tip = tf!("前进：{to}（Alt+→）", to = to.clone());
                fr_ui::keymap::with_key(&tip, "forward", cx)
            }
            (None, true) => tr("没有可返回的页面").into(),
            (None, false) => tr("没有可前进的页面").into(),
        };
        let (id, icon) = match back {
            true => ("nav-back", IconName::ArrowLeft),
            false => ("nav-forward", IconName::ArrowRight),
        };
        let off = target.is_none();
        tool(id, icon, false, cx)
            .w(px(26.))
            .when(off, |el| el.opacity(0.35))
            .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
            .on_click(cx.listener(move |this, _, window, cx| match back {
                true => this.go_back(window, cx),
                false => this.go_forward(window, cx),
            }))
    }

    /// 「会话」。看着别的页面时，这台主机上有等着处理的带一个点。
    fn render_sessions_entry(
        &self,
        selected: bool,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let label = trc("页面", "会话");
        let waiting = !selected && self.board.read(cx).attention(&self.host).0 > 0;
        let dot = ui::tones(cx).wait_dot;
        page_segment(
            "page-terms",
            IconName::MessageCircle,
            label,
            selected,
            narrow,
            cx,
        )
        .when(waiting, |seg| {
            seg.relative().child(
                div()
                    .absolute()
                    .top(px(5.))
                    .right(px(3.))
                    .size(px(6.))
                    .rounded_full()
                    .bg(dot),
            )
        })
        .on_click(cx.listener(|this, _, window, cx| this.show_terms(window, cx)))
        .tooltip(move |window, cx| {
            let text = tr("会话（Ctrl+Shift+A）");
            ui::tip(fr_ui::keymap::with_key(text, "page.hub", cx), window, cx)
        })
    }

    /// 「Git」「文件」。
    fn render_side_entry(
        &self,
        files: bool,
        selected: bool,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (id, icon, label) = match files {
            true => ("page-files", IconName::Files, trc("页面", "文件")),
            false => ("page-git", IconName::GitBranch, "Git"),
        };
        page_segment(id, icon, label, selected, narrow, cx)
            .on_click(cx.listener(move |this, _, window, cx| this.show_side(files, window, cx)))
            // 「Git」没有快捷键：写着字时不用提示
            .when(files || narrow && !selected, |seg| {
                seg.tooltip(move |window, cx| {
                    let text = match files {
                        true => {
                            fr_ui::keymap::with_key(tr("文件（Ctrl+Shift+E）"), "page.files", cx)
                        }
                        false => "Git".into(),
                    };
                    ui::tip(text, window, cx)
                })
            })
    }

    /// 设置、管理主机开着时多出来的那个标签：图标、写什么。
    fn admin_face(&self, cx: &App) -> Option<(IconName, SharedString)> {
        Some(match (self.showing_settings, self.page) {
            (true, _) => (IconName::Settings, SharedString::from(tr("设置"))),
            (false, Page::Servers) if self.manager.read(cx).adding() => {
                (IconName::Plus, SharedString::from(tr("添加主机")))
            }
            // 标签上写的就是这台主机
            (false, Page::Servers) => {
                let icon = match self.host == LOCAL {
                    true => IconName::Monitor,
                    false => IconName::Server,
                };
                (icon, self.app.read(cx).machine_name(&self.host))
            }
            _ => return None,
        })
    }

    /// 标题栏收成什么样，见 [`squeeze`](super::squeeze)。`tied`：左边一段跟着左栏定的宽。还没量过的当作都放得下。
    fn shape(&self, tied: Option<f32>, side: Option<Side>, window: &Window, cx: &App) -> Shape {
        let fit = &self.bar_fit;
        let ((bar, whole), (pages, _), (_, tail)) =
            (fit.bar.get(), fit.pages.get(), fit.tail.get());
        if whole == 0. || tail == 0. {
            return Shape::open();
        }
        // 左边让过位置的不照现在的量：照没让的时候记
        if !fit.tight.get() {
            fit.left.set(pages - bar);
        }
        let wide = |text: &str, most: f32, around: f32, bare: f32| Wide {
            full: text_width(text, window).min(most) + around + 2.,
            bare: bare + 2.,
        };
        // 图标 16、空隙 7、两边各 11；只有图标的两边各 9
        let page = |text: &str| wide(text, f32::MAX, 45., 34.);
        // 能关的多空隙 7 和关闭按钮 16
        let shuts = |text: &str, most: f32, bare: f32| wide(text, most, 68., bare);
        let app = self.app.read(cx);
        let link = |to: &LinkTo| {
            let on = self.page == Page::Link && self.link_at.as_ref() == Some(to);
            on && !self.showing_settings
        };
        let pill = crate::update_view::pill_width(&self.updater, window, cx);
        let pill = pill.map_or(Wide::default(), |full| Wide {
            full: full + TAIL_GAP,
            bare: PILL_BARE + TAIL_GAP,
        });
        let hot = (self.status.read(cx).hot().iter())
            .map(|one| status_width(one, window) + 9.)
            .sum();
        let plugins: f32 = self.plugin_wides(window).iter().map(|one| one.full).sum();
        let parts = Parts {
            whole,
            fixed: tied.map_or(fit.left.get(), |tied| tied + TAIL_GAP) + tail - fit.extra.get()
                + SPARE,
            hot,
            pill,
            pages: vec![
                page(trc("页面", "会话")),
                page("Git"),
                page(trc("页面", "文件")),
                page(trc("标签", "远程")),
            ],
            on: side.map(|side| match side {
                Side::Sessions => 0,
                Side::Git => 1,
                Side::Files => 2,
                Side::Ssh => 3,
            }),
            links: (self.links.iter())
                .map(|tab| shuts(&tab.to.name(app), 140., 34.))
                .collect(),
            link: self.links.iter().position(|tab| link(&tab.to)),
            plugins: Wide {
                full: plugins,
                bare: if plugins > 0. { MORE } else { 0. },
            },
            admin: (self.admin_face(cx))
                .map_or(Wide::default(), |(_, label)| shuts(&label, 180., 61.)),
        };
        let shape = parts.fit();
        // 右边现在画着的会收的几样：下次量到的里头有它们
        let drawn = if shape.pill { pill.full } else { pill.bare };
        fit.extra.set(drawn + if shape.hot { hot } else { 0. });
        fit.tight.set(!shape.admin);
        shape
    }

    /// 设置、管理主机开着时，几页后面多一个能关的标签。`bare`：只留图标。
    fn render_admin_tab(
        &self,
        bare: bool,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let (icon, label) = self.admin_face(cx)?;
        let theme = cx.theme();
        let (muted, hover) = (theme.muted_foreground, theme.list_hover);
        let close = div()
            .id("close-admin")
            .test_support()
            .flex_none()
            .size(px(22.))
            .mr(px(-6.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .justify_center()
            .text_color(muted)
            .hover(|s| s.bg(hover))
            .child(Icon::new(IconName::X).size(px(13.)))
            .on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                match this.showing_settings {
                    true => this.toggle_settings(window, cx),
                    false => this.close_admin(window, cx),
                }
            }));
        Some(
            segment("tab-admin", true, cx)
                .test_support()
                .px(px(11.))
                .child(Icon::new(icon).size(px(16.)).flex_none())
                .when(!bare, |tab| {
                    tab.child(div().max_w(px(180.)).truncate().child(label.clone()))
                })
                .when(bare, |tab| {
                    tab.tooltip(move |window, cx| ui::tip(label.clone(), window, cx))
                })
                .child(close),
        )
    }

    /// Git、文件没有仓库可看时：这个工作区里没有的给「添加仓库…」「管理仓库…」，整台主机都没有的给出加仓库的
    /// 三种办法。主机没连上时仓库清单读不到，说没连上，不说「暂无仓库」让人去加。
    pub(super) fn render_no_repo(&self, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        if !matches!(
            app.status(&self.host),
            fr_ui::app_state::ConnStatus::Ready(_)
        ) {
            return self.render_offline(cx);
        }
        if scope::candidates(app, &self.host).is_empty() {
            return self.render_first_repo(cx);
        }
        let muted = cx.theme().muted_foreground;
        let home = match scope::resolve(app, &self.host, &self.group) {
            WsPick::Workspace(id) => Some(WorkspaceKey::new(&self.host, &id)),
            _ => None,
        };
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .text_color(muted)
            .child(ui::empty_mark(
                Icon::new(IconName::FolderGit2).size(px(26.)),
                cx,
            ))
            .child(
                div()
                    .text_size(ui::text_px(13.5))
                    .child(tr("此工作区暂无仓库")),
            )
            .child(
                h_flex()
                    .gap(px(6.))
                    .children(home.map(|key| {
                        Button::new("no-repo-add")
                            .primary()
                            .small()
                            .label(tr("添加仓库…"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.pick_into(key.clone(), window, cx)
                            }))
                    }))
                    .child(
                        Button::new("no-repo-workspaces")
                            .secondary()
                            .small()
                            .label(tr("管理仓库…"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.manage_workspaces(window, cx)
                            })),
                    ),
            )
            .into_any_element()
    }

    /// 这台主机上还没有仓库：打开、克隆、新建和主目录下找到的（和管理主机的「仓库」是同一份）。
    fn render_first_repo(&self, cx: &mut Context<Self>) -> AnyElement {
        let host = self.host.clone();
        let name = self.app.read(cx).machine_name(&host);
        let steps = self
            .manager
            .update(cx, |manager, cx| manager.render_first_steps(&host, cx));
        div()
            .id("first-repo")
            .size_full()
            .overflow_y_scroll()
            .child(
                v_flex().items_center().child(
                    v_flex()
                        .w_full()
                        .max_w(px(768.))
                        .px(px(24.))
                        .pt(px(72.))
                        .pb(px(40.))
                        .child(
                            div()
                                .mb(px(18.))
                                .text_size(ui::text_px(20.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tf!("{name} 暂无仓库", name)),
                        )
                        .child(steps),
                ),
            )
            .into_any_element()
    }

    /// 窗口的主机没连上、又没有别的可看时：说一声，连接在上面那一条里（[`Self::render_conn`]）。
    pub(super) fn render_offline(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .text_color(muted)
            .child(ui::empty_mark(
                Icon::new(IconName::CloudOff).size(px(26.)),
                cx,
            ))
            .child(div().text_size(ui::text_px(13.5)).child(tr("主机未连接")))
            .into_any_element()
    }

    /// 主机 `closed` 的常驻进程被关闭了（窗口的主机自己，或者连它要经过的）：一条说明和「启动」。
    fn render_closed(&self, closed: &str, cx: &App) -> AnyElement {
        use fr_ui::task_state::Turn;
        let app = self.app.read(cx);
        let name = app.machine_name(closed);
        let starting = app.daemon_turn(closed) == Some(Turn::Starting);
        let mark = match starting {
            true => marks::sticks(17.).into_any_element(),
            false => Icon::new(IconName::CirclePower)
                .size(px(16.))
                .flex_none()
                .text_color(cx.theme().muted_foreground)
                .into_any_element(),
        };
        let text = match starting {
            true => tf!("正在启动 {name} 的常驻进程…", name),
            false => tf!("{name} 的常驻进程已关闭", name),
        };
        let (app, closed) = (self.app.clone(), closed.to_string());
        conn_strip(mark, text, cx)
            .when(!starting, |bar| {
                bar.child(
                    Button::new("conn-start")
                        .primary()
                        .small()
                        .label(trc("常驻进程", "启动"))
                        .on_click(move |_, _, cx| {
                            app.update(cx, |app, cx| app.start_daemon(&closed, cx));
                        }),
                )
            })
            .into_any_element()
    }

    /// 窗口的主机正在连、没连上：标题栏下面一条，每一页都有。管理主机、设置里不画，那里自己写着。
    pub(super) fn render_conn(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        use fr_ui::app_state::ConnStatus;
        let app = self.app.read(cx);
        let id = self.host.clone();
        let live = app.machine(&id).is_some_and(|loaded| loaded.live);
        let failed = matches!(app.status(&id), ConnStatus::Failed(_));
        // 常驻进程被关闭了：哪一页都写，管理主机里也是
        let closed = app.closed_for(&id).filter(|_| !app.server_disabled(&id));
        if let Some(closed) = closed.filter(|_| !self.showing_settings) {
            return Some(self.render_closed(&closed, cx));
        }
        // 本机的常驻进程一会儿就起来，没起来才写
        let quiet = id == LOCAL && !failed;
        if quiet || live || self.showing_settings || self.page == Page::Servers {
            return None;
        }
        let name = app.machine_name(&id);
        let (text, connecting) = match app.status(&id) {
            ConnStatus::Ready(_) => return None,
            _ if app.server_disabled(&id) => (tf!("{name} 已停用", name), false),
            ConnStatus::Connecting => (tf!("正在连接 {name}…", name), true),
            ConnStatus::Failed(why) => (tf!("无法连接 {name}：{why}", name, why), false),
            ConnStatus::Idle => (tf!("未连接 {name}", name), false),
        };
        let theme = cx.theme();
        let (danger, muted) = (theme.danger, theme.muted_foreground);
        let look = self.app.clone();
        let mark = match connecting {
            true => marks::sticks(17.).into_any_element(),
            false => Icon::new(IconName::CloudOff)
                .size(px(16.))
                .flex_none()
                .text_color(if failed { danger } else { muted })
                .into_any_element(),
        };
        let (app, again) = (self.app.clone(), id.clone());
        Some(
            conn_strip(mark, text, cx)
                .when(failed, |bar| {
                    bar.child(
                        Button::new("conn-diagnose")
                            .ghost()
                            .small()
                            .label(tr("诊断…"))
                            .on_click(move |_, window, cx| {
                                let app = look.clone();
                                fr_ui::diagnose::Diagnose::open(app, &id, None, window, cx)
                            }),
                    )
                })
                .when(!connecting, |bar| {
                    bar.child(
                        Button::new("conn-retry")
                            .secondary()
                            .small()
                            .label(match failed {
                                true => tr("重试"),
                                false => tr("连接"),
                            })
                            .on_click(move |_, _, cx| {
                                app.update(cx, |app, cx| drop(app.connect(&again, cx)));
                            }),
                    )
                })
                .into_any_element(),
        )
    }
}

/// 标题栏下面那一条：图标、一句话，按钮接在后面。
fn conn_strip(mark: AnyElement, text: String, cx: &App) -> impl ParentElement + IntoElement {
    h_flex()
        .id("conn")
        .test_support()
        .flex_none()
        .min_h(px(38.))
        .ml(px(8.))
        .mr(px(14.))
        .mb(px(8.))
        .pl(px(12.))
        .pr(px(6.))
        .py(px(4.))
        .gap(px(9.))
        .rounded(px(12.))
        .card_face(cx)
        .text_size(ui::text_px(13.))
        .child(mark)
        .child(ui::clipped("conn-text", text).flex_1())
}

/// 主机菜单大约多高：主机和来源的名字一样一行，下面三行加三条分隔线。
fn menu_height(groups: &[HostGroup]) -> Pixels {
    let lines: usize = (groups.iter())
        .map(|group| match group.id.is_empty() {
            true => group.rows.len(),
            false => group.rows.len() + 2,
        })
        .sum();
    px(42. * lines as f32 + 120.)
}

/// 主机菜单里的一台。
#[derive(Clone)]
struct HostRow {
    host: String,
    name: SharedString,
    /// 来源说它没开着
    off: bool,
    way: ServerWay,
    /// 停用的、来源说没开着的：名字淡一点
    faint: bool,
    /// 这台上等着处理的、有新回复的会话各有几个
    waiting: usize,
    fresh: usize,
}

/// 主机菜单里的一段：本机和自己加的（`id` 是空的），插件自动列出的一个来源一段。
#[derive(Clone)]
struct HostGroup {
    id: String,
    name: SharedString,
    note: SharedString,
    rows: Vec<HostRow>,
}

impl HostRow {
    /// 后面有没有「连接」：本机、停用的没有，插件自动列出的（WSL、容器）只有终端，会话页就能开，也没有。
    fn linkable(&self) -> bool {
        self.host != LOCAL && !self.faint && self.way.name.is_empty()
    }

    /// 没连着的写什么，正在连的（真）还是没连上的（假）；连着的是 None。菜单开着的时候也会变，画的时候现问。
    fn down(&self, app: &AppState, cx: &App) -> Option<(SharedString, Option<bool>)> {
        use fr_ui::app_state::ConnStatus;
        if self.host == LOCAL || app.machine(&self.host).is_some_and(|loaded| loaded.live) {
            return None;
        }
        let text = match self.off {
            true => tr("离线").into(),
            false => machine_status(app, &self.host, cx).0,
        };
        let state = match app.status(&self.host) {
            ConnStatus::Connecting => Some(true),
            ConnStatus::Failed(_) => Some(false),
            _ => None,
        };
        Some((text, state))
    }
}

/// 名单在本机上的各台，本机在最前。
fn host_groups(app: &AppState, board: &TermBoard) -> Vec<HostGroup> {
    let machine = app.ssh_machine(LOCAL).unwrap_or_default();
    let store = app.machine(LOCAL).map(|loaded| &loaded.store);
    let listed = store.map(|store| servers::menu(store, &machine));
    let row = |one: ServerItem| {
        let (waiting, fresh) = board.attention(&one.id);
        HostRow {
            name: one.name.into(),
            off: one.off && !one.disabled,
            way: one.way,
            faint: one.disabled || one.off,
            host: one.id,
            waiting,
            fresh,
        }
    };
    let mut groups: Vec<HostGroup> = (listed.unwrap_or_default().into_iter())
        .map(|group| HostGroup {
            id: group.id,
            name: group.name.into(),
            note: group.note.into(),
            rows: group.servers.into_iter().map(row).collect(),
        })
        .collect();
    let (waiting, fresh) = board.attention(LOCAL);
    let local = HostRow {
        host: LOCAL.to_string(),
        name: app.machine_name(LOCAL),
        off: false,
        way: ServerWay::default(),
        faint: false,
        waiting,
        fresh,
    };
    match groups.first_mut() {
        Some(own) => own.rows.insert(0, local),
        None => groups.push(HostGroup {
            id: String::new(),
            name: SharedString::default(),
            note: SharedString::default(),
            rows: vec![local],
        }),
    }
    groups
}

/// 主机菜单里的一台：名字，下面小字写系统、怎么连、没连上的原因；右边是占用，正在连的是筷子，没连上的是
/// 「重新连接」，没去连的是断开的云。有等着处理的、有新回复的会话时名字旁带一个点，个数在提示里。
///
/// 菜单开着时 kuaid 会去量没连着的各台（[`HostStatus::ask_all`]），量着的不写「正在连接…」：没人叫它连，
/// 关着机的那台会每次打开都写一遍。
/// 主机菜单里那台后面的「连接」：Windows 的开桌面，别的开终端，在标题栏多一个标签（见 `links.rs`）。
#[derive(Clone)]
struct Go {
    /// 已经打开了
    live: bool,
    this: WeakEntity<Workspace>,
    menu: WeakEntity<PopupMenu>,
}

impl Go {
    /// `windows`：那台是不是 Windows，没连过的不知道。
    fn button(&self, at: usize, host: &str, windows: Option<bool>, cx: &App) -> impl IntoElement {
        let look = windows.map(LinkLook::first);
        let icon = look.unwrap_or(LinkLook::Term);
        let tip = match icon {
            LinkLook::Desk => tr("远程桌面"),
            _ => tr("终端"),
        };
        let (go, host) = (self.clone(), host.to_string());
        ui::icon_button(("host-link", at), icon.icon(), self.live, (24., 15.), cx)
            .tooltip(move |window, cx| ui::tip(tip, window, cx))
            .on_click(move |_, window, cx| {
                // 不换到那台
                cx.stop_propagation();
                go.menu.update(cx, |_, cx| cx.emit(DismissEvent)).ok();
                let (this, to) = (go.this.clone(), LinkTo::Machine(host.clone()));
                window.defer(cx, move |window, cx| {
                    this.update(cx, |this, cx| this.link_to(&to, look, window, cx))
                        .ok();
                });
            })
            .test_support()
    }
}

fn host_item(
    at: usize,
    row: &HostRow,
    on: bool,
    app: &Entity<AppState>,
    load: &Entity<HostStatus>,
    go: Option<Go>,
) -> PopupMenuItem {
    let (row, app, load) = (row.clone(), app.downgrade(), load.downgrade());
    PopupMenuItem::element(move |_, cx| {
        let theme = cx.theme();
        let (muted, act) = (theme.muted_foreground, theme.link);
        let tones = ui::tones(cx);
        let known = load.upgrade();
        let known = known.as_ref().and_then(|load| load.read(cx).at(&row.host));
        let info = known.and_then(|one| one.info.as_ref());
        let go = go.as_ref().map(|go| {
            let conn = app
                .upgrade()
                .and_then(|app| app.read(cx).live_conn(&row.host));
            let windows = match (&conn, info) {
                (Some(conn), _) => Some(conn.hello.os == "windows"),
                (None, Some(info)) => Some(info.os.starts_with("Windows")),
                (None, None) => None,
            };
            go.button(at, &row.host, windows, cx)
        });
        let info = info.map(|info| fr_front::system::view(info, &row.name));
        let down = (app.upgrade()).and_then(|app| row.down(app.read(cx), cx));
        let up = down.is_none() || info.is_some();
        let (status, state) = down.unwrap_or_default();
        let (connecting, failed) = (state == Some(true), state == Some(false));
        // 小字：连着的写系统，没连着的写状态和原因
        let why = known
            .map(|one| one.why.as_str())
            .filter(|why| !why.is_empty());
        let state = match (up, connecting) {
            (true, _) => (info.as_ref())
                .and_then(|info| info.system.first().cloned())
                .unwrap_or_default(),
            (false, true) => tr("正在连接…").to_string(),
            (false, false) => why.map_or_else(|| status.to_string(), str::to_string),
        };
        let way = match (row.way.missing.is_empty(), row.way.name.is_empty()) {
            (false, _) => tf!("缺少插件「{name}」", name = &row.way.missing),
            (true, false) => tf!("经由 {way}", way = &row.way.name),
            (true, true) => String::new(),
        };
        let small = [state, way].into_iter().filter(|part| !part.is_empty());
        let small = small.collect::<Vec<_>>().join(" · ");
        let mark = match (up, connecting) {
            (true, _) => marks::gauge(info.as_ref(), 16., cx).into_any_element(),
            (false, true) => marks::sticks(17.).into_any_element(),
            (false, false) if failed => {
                let (app, host) = (app.clone(), row.host.clone());
                Button::new(("host-again", at))
                    .ghost()
                    .xsmall()
                    .icon(ui::icon(IconName::RotateCw))
                    .tooltip(tr("重新连接"))
                    .on_click(move |_, _, cx| {
                        // 不换到那台，菜单也开着，看得见连没连上
                        cx.stop_propagation();
                        app.update(cx, |app, cx| drop(app.connect(&host, cx))).ok();
                    })
                    .into_any_element()
            }
            (false, false) => Icon::new(IconName::CloudOff)
                .size(px(16.))
                .text_color(muted)
                .into_any_element(),
        };
        let dot = match (row.waiting, row.fresh) {
            (1.., _) => Some(tones.wait_dot),
            (0, 1..) => Some(tones.fresh_dot),
            _ => None,
        };
        let tip = [
            (row.waiting > 0).then(|| tf!("{n} 个待查看", n = row.waiting)),
            (row.fresh > 0).then(|| tf!("{n} 条新回复", n = row.fresh)),
            info.as_ref().map(|info| said(Some(info))),
        ];
        let tip = tip.into_iter().flatten().collect::<Vec<_>>().join("\n");
        h_flex()
            .id(("host-row", at))
            .test_support()
            .aria_label(
                [row.name.as_ref(), &small, &tip.replace('\n', "　")]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join("　"),
            )
            .w_full()
            .gap(px(10.))
            .py(px(5.))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .line_height(px(18.))
                    .when(row.faint, |line| line.opacity(0.5))
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .text_size(ui::text_px(13.))
                            .child(div().min_w_0().truncate().child(row.name.clone()))
                            .children(on.then(|| {
                                Icon::new(IconName::Check)
                                    .size(px(14.))
                                    .flex_none()
                                    .text_color(act)
                            }))
                            .children(dot.map(|color| {
                                div().flex_none().size(px(7.)).rounded_full().bg(color)
                            })),
                    )
                    .children((!small.is_empty()).then(|| {
                        div()
                            .truncate()
                            .text_size(ui::text_px(12.))
                            .text_color(muted)
                            .child(small)
                    })),
            )
            .children(go)
            .child(h_flex().flex_none().w(px(26.)).justify_center().child(mark))
            .when(!tip.is_empty(), |line| {
                line.tooltip(move |window, cx| ui::menu_tip(tip.clone(), window, cx))
            })
    })
}

/// 来源的名字，右边是它的设置。
fn source_head(
    group: &HostGroup,
    app: &Entity<AppState>,
    cx: &mut Context<PopupMenu>,
) -> PopupMenuItem {
    let (id, name) = (group.id.clone(), group.name.clone());
    let (app, menu) = (app.clone(), cx.entity().downgrade());
    PopupMenuItem::element(move |_, _| {
        let (app, menu, id) = (app.clone(), menu.clone(), id.clone());
        h_flex()
            .w_full()
            .gap(px(6.))
            .text_xs()
            .child(div().flex_1().min_w_0().truncate().child(name.clone()))
            .child(
                Button::new(SharedString::from(format!("source-{id}")))
                    .ghost()
                    .xsmall()
                    .icon(ui::icon(IconName::Settings))
                    .tooltip(tr("来源设置"))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        menu.update(cx, |_, cx| cx.emit(DismissEvent)).ok();
                        // 存好以后名单由本机的 kuaid 推来
                        fr_ssh::source_form::open_by_id(&app, LOCAL, &id, |_, _, _| {}, window, cx);
                    }),
            )
    })
    .disabled(true)
}

/// 来源的名字下面写的一句。
fn source_note(text: SharedString) -> PopupMenuItem {
    PopupMenuItem::element(move |_, _| {
        div()
            .id("source-note")
            .test_support()
            .aria_label(text.clone())
            .max_w(px(320.))
            .whitespace_normal()
            .text_xs()
            .child(text.clone())
    })
    .disabled(true)
}

/// 标题栏上的图标按钮（28 见方）；`on` 是它管的东西开着。
fn tool(id: &'static str, icon: IconName, on: bool, cx: &App) -> ObservedElement<Stateful<Div>> {
    ui::head_button(id, icon, on, cx).test_support()
}

/// 标题栏上的一页：图标加字；窄窗口只画图标。
fn page_segment(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    selected: bool,
    narrow: bool,
    cx: &App,
) -> Stateful<Div> {
    // 正看着的一直写着字
    let bare = narrow && !selected;
    segment(id, selected, cx)
        .px(px(if bare { 9. } else { 11. }))
        .child(Icon::new(icon).size(px(16.)).flex_none())
        .when(!bare, |seg| seg.child(label))
}

/// 标签上的字多宽；选中的粗一点，也照它算。
pub(super) fn text_width(text: &str, window: &Window) -> f32 {
    measure(text, 13.5, FontWeight::MEDIUM, window)
}

/// 占用按钮里快满的字多宽。
fn status_width(text: &str, window: &Window) -> f32 {
    measure(text, 12., FontWeight::NORMAL, window)
}

fn measure(text: &str, size: f32, weight: FontWeight, window: &Window) -> f32 {
    let mut style = window.text_style();
    style.font_weight = weight;
    let run = TextRun {
        len: text.len(),
        ..style.to_run(text.len())
    };
    let size = ui::text_px(size).to_pixels(window.rem_size());
    let line = (window.text_system()).shape_line(text.to_string().into(), size, &[run], None);
    f32::from(line.width).ceil()
}

/// 标题栏上一页的外形，里面放什么、两边留多少由用它的定。选中的是主色的淡底和字。
pub(super) fn segment(id: impl Into<ElementId>, selected: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let (fg, muted, current, act) = (
        theme.foreground,
        theme.muted_foreground,
        theme.sidebar_accent,
        theme.link,
    );
    h_flex()
        .id(id)
        .flex_none()
        .h(px(30.))
        .gap(px(7.))
        .rounded(px(8.))
        .text_size(ui::text_px(13.5))
        .cursor_pointer()
        .map(|seg| match selected {
            true => (seg.bg(current).text_color(act)).font_weight(FontWeight::MEDIUM),
            false => seg.text_color(muted).hover(|s| s.text_color(fg)),
        })
}
