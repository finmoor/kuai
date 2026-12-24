//! 标题栏（设计见 `docs/design/multi-window/`，第四版）。
//!
//! 标题栏从左到右：左边一栏的总开关、主机按钮（这个窗口看的是哪台主机，点开换主机、管理主机）、
//! 后退前进、「会话、Git、文件」三个并排；设置、管理主机、管理工作区开着时后面多一个能关的标签。
//! 样子照第五版（`docs/design/chat-view/`，照 T3 Code）：不加分隔线，选中的页垫一层浅底。
//! Git 和文件共用当前仓库；仓库在标题栏下面那一行标签里选（`repo_tabs.rs`）。

use fr_front::servers::{self, ServerItem, ServerWay};
use fr_ui::settings::WsPick;
use gpui_kit::component::menu::PopupMenu;

use super::plugin_tabs::gauge;
use super::*;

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
            Page::Servers | Page::Plugin => None,
        }
    }

    // ---- 换主机 ----

    /// 会话页左栏底部的弹窗里点了一台：窗口所在的看它的「概览」，别的同主机菜单。
    pub(super) fn glance_host(
        &mut self,
        host: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match host == self.host {
            true => self.open_host_section(crate::manager::Section::Overview, window, cx),
            false => self.pick_host(host, window, cx),
        }
    }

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
        if nav == Nav::Servers {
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
        log::info!("回到这台主机上次所在的页面：{:?}", place.nav);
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
            Nav::Terms | Nav::Servers => self.show_terms(window, cx),
        }
    }

    /// 窗口换到主机 `host`：会话、定时任务、仓库那一行都只列它的；没连着就连。
    pub(super) fn adopt_host(&mut self, host: String, window: &mut Window, cx: &mut Context<Self>) {
        log::info!("窗口换到主机 {host:?}");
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
        self.ssh_page.update(cx, |page, cx| page.set_host(host, cx));
        self.sync_title(window, cx);
        cx.notify();
    }

    /// 窗口看的那台主机被移除了：回到本机。
    pub(super) fn leave_removed_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.app.read(cx).server_gone(&self.host) {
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
        let narrow = window.viewport_size().width.as_f32() < NARROW_WIDTH;
        let side = self.side(cx);
        let (muted, track) = (cx.theme().muted_foreground, cx.theme().muted);
        let host = self.render_host_button(narrow, cx);
        // 仓库页窄的时候会自己藏起侧栏：照它现在藏没藏着
        let collapsed = match self.active_repo() {
            Some(tab) => tab.shown(cx).read(cx).sidebar_hidden(cx),
            None => self.app.read(cx).settings.layout.sidebar_collapsed,
        };
        let toggle = div().occlude().flex_none().ml(px(8.)).child(
            Button::new("side-toggle")
                .ghost()
                .small()
                .icon(ui::icon(match collapsed {
                    true => IconName::PanelLeftOpen,
                    false => IconName::PanelLeftClose,
                }))
                .tooltip(fr_ui::keymap::with_key(
                    match collapsed {
                        true => tr("展开侧栏（Ctrl+Shift+B）"),
                        false => tr("收起侧栏（Ctrl+Shift+B）"),
                    },
                    "sidebar",
                    cx,
                ))
                .on_click(cx.listener(|this, _, window, cx| this.toggle_side_panel(window, cx))),
        );
        let back = self.render_travel(true, cx);
        let forward = self.render_travel(false, cx);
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
        let plugins = self.render_plugin_tabs(window, cx);
        let (bar_gauge, tail_gauge, admin_gauge) = {
            let this = cx.entity().downgrade();
            let fit = &self.bar_fit;
            (
                gauge(&fit.bar, this.clone()),
                gauge(&fit.tail, this.clone()),
                gauge(&fit.admin, this),
            )
        };
        let admin = (self.render_admin_tab(cx)).map(|tab| tab.relative().child(admin_gauge));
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
            .on_close_window(close)
            .child(
                h_flex()
                    .relative()
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(bar_gauge)
                    // 欢迎页：只有「开始使用」
                    .when(welcome, |bar| {
                        bar.child(
                            tab_shell("page-welcome", true, cx)
                                .flex_none()
                                .ml(px(8.))
                                .child(ui::icon(IconName::Sparkles).flex_none())
                                .child(tr("开始使用")),
                        )
                    })
                    // 第五版（照 T3 Code）：侧栏开关、主机、后退前进，三个合进一个底槽（分段），不加分隔线
                    .when(!welcome, |bar| {
                        bar.child(toggle)
                            .child(host)
                            .child(h_flex().flex_none().mx(px(4.)).child(back).child(forward))
                            .child(
                                h_flex()
                                    // 底槽的空隙也接住鼠标，不当拖窗口的地方（见 `tab_shell`）
                                    .occlude()
                                    .flex_none()
                                    .ml(px(6.))
                                    .p(px(2.))
                                    .gap(px(2.))
                                    .rounded(px(9.))
                                    .bg(track)
                                    .child(sessions)
                                    .child(git)
                                    .child(files),
                            )
                            // SSH 单独一个底槽：它不跟着前三个的仓库、工作区走
                            .child(
                                h_flex()
                                    .occlude()
                                    .flex_none()
                                    .ml(px(6.))
                                    .p(px(2.))
                                    .rounded(px(9.))
                                    .bg(track)
                                    .child(ssh),
                            )
                            .children(plugins)
                            .children(admin)
                    })
                    // 这一段是空的：按住可以拖窗口
                    .child(div().flex_1().min_w(px(24.)).h_full())
                    .child(
                        h_flex()
                            .relative()
                            .flex_none()
                            .gap(px(2.))
                            .child(tail_gauge)
                            // 有新版本、正在下、下好了：齿轮左边一个小牌，点开看说明、升级
                            .children(
                                crate::update_view::title_pill(&self.updater, cx)
                                    .map(|pill| div().occlude().flex_none().child(pill)),
                            )
                            .child(
                                div().occlude().mr(px(4.)).text_color(muted).child(
                                    Button::new("open-settings")
                                        .ghost()
                                        .small()
                                        .icon(ui::icon(IconName::Settings))
                                        .tooltip(fr_ui::keymap::with_key(
                                            tr("设置（Ctrl+,）"),
                                            "settings",
                                            cx,
                                        ))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.toggle_settings(window, cx)
                                        })),
                                ),
                            ),
                    ),
            )
    }

    /// 最左边的主机按钮：这个窗口看的是哪台主机。点开列出各台主机（换过去）、「添加主机…」和
    /// 「管理 <这台>…」。
    /// 待查看的不在这里标，看会话列表。
    fn render_host_button(&self, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let groups = host_groups(app, cx);
        let name = app.machine_name(&self.host);
        let local = self.host == LOCAL;
        let live = local || app.machine(&self.host).is_some_and(|loaded| loaded.live);
        let (status, status_color) = match local {
            true => (SharedString::default(), cx.theme().success),
            false => machine_status(app, &self.host, cx),
        };
        let muted = cx.theme().muted_foreground;
        let current = self.host.clone();
        let app = self.app.clone();
        let menu_name = name.clone();
        let this = cx.entity().downgrade();
        // 提示：哪台主机；没连着的写状态
        let tip: SharedString = {
            let title = tf!("主机：{name}", name = name.clone());
            match status.is_empty() {
                true => title,
                false => format!("{title}（{status}）"),
            }
            .into()
        };
        // 第五版（照 T3 Code）：状态点、名字、⌄。点是连接的状态：连着是绿的
        let dot = match live {
            true => cx.theme().success,
            false => status_color,
        };
        div()
            .occlude()
            .flex_none()
            .ml(px(2.))
            .child(
                Button::new("host")
                    .ghost()
                    .small()
                    .h(px(28.))
                    .px(px(8.))
                    .child(
                        h_flex()
                            .gap(px(7.))
                            .child(div().flex_none().size(px(7.)).rounded_full().bg(dot))
                            .when(!narrow, |row| {
                                row.child(
                                    div()
                                        .text_size(fr_ui::ui::text_px(13.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(name),
                                )
                            })
                            .child(
                                Icon::new(IconName::ChevronDown)
                                    .size(px(13.))
                                    .text_color(muted),
                            ),
                    )
                    .tooltip(tip)
                    .dropdown_menu(move |menu, window, cx| {
                        // 放得下时不滚：滚动的菜单打开时会把勾着的那台顶到最上面
                        let room = window.viewport_size().height - px(90.);
                        let long = menu_height(&groups) > room;
                        let mut menu = menu.min_w(px(260.));
                        if long {
                            menu = menu.max_h(room).scrollable(true);
                        }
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
                                menu = menu.item(host_item(row, true).checked(on).on_click(
                                    move |_, window, cx| {
                                        let host = host.clone();
                                        this.update(cx, |this, cx| {
                                            this.pick_host(host, window, cx)
                                        })
                                        .ok();
                                    },
                                ));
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
                                        sub = sub.item(host_item(row, false).on_click(
                                            move |_, _, cx| {
                                                let host = host.clone();
                                                fresh
                                                    .update(cx, |this, cx| {
                                                        this.open_window(host, None, cx)
                                                    })
                                                    .ok();
                                            },
                                        ));
                                    }
                                }
                                sub
                            },
                        );
                        // 加一台，和管当前这台，是两件事
                        let add = manage.clone();
                        menu.separator()
                            .item(
                                PopupMenuItem::new(tr("添加主机…"))
                                    .icon(ui::icon(IconName::Plus))
                                    .on_click(move |_, window, cx| {
                                        add.update(cx, |this, cx| this.add_host(window, cx)).ok();
                                    }),
                            )
                            .item(
                                PopupMenuItem::new(match current == LOCAL {
                                    true => tr("管理本机…").to_string(),
                                    false => tf!("管理 {name}…", name = menu_name.as_ref()),
                                })
                                .icon(ui::icon(IconName::Settings))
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
    fn render_travel(&self, back: bool, cx: &mut Context<Self>) -> Div {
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
        div().occlude().flex_none().child(
            Button::new(id)
                .ghost()
                .small()
                .icon(ui::icon(icon))
                .disabled(target.is_none())
                .tooltip(tip)
                .on_click(cx.listener(move |this, _, window, cx| match back {
                    true => this.go_back(window, cx),
                    false => this.go_forward(window, cx),
                })),
        )
    }

    /// 「会话」。待查看的不在这里标个数，看列表。
    fn render_sessions_entry(
        &self,
        selected: bool,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let label = trc("页面", "会话");
        page_segment(
            "page-terms",
            IconName::SquareTerminal,
            label,
            selected,
            narrow,
            cx,
        )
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
            .when(files || narrow, |seg| {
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

    /// 设置、管理主机、管理工作区开着时，三个并排后面多一个能关的标签。
    fn render_admin_tab(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let (icon, label) = match (self.showing_settings, self.page) {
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
        };
        Some(
            tab_shell("tab-admin", true, cx)
                .flex_none()
                .ml(px(4.))
                .child(ui::icon(icon).flex_none())
                .child(label)
                .child(tab_close("close-admin", true, cx).on_click(cx.listener(
                    |this, _, window, cx| {
                        cx.stop_propagation();
                        match this.showing_settings {
                            true => this.toggle_settings(window, cx),
                            false => this.close_admin(window, cx),
                        }
                    },
                ))),
        )
    }

    /// Git、文件没有仓库可看时：说明，和去加仓库的地方。主机没连上时仓库清单读不到，说没连上、给
    /// 「连接」（同会话页、主机页），不说「暂无仓库」让人去加。
    pub(super) fn render_no_repo(&self, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        if !matches!(
            app.status(&self.host),
            fr_ui::app_state::ConnStatus::Ready(_)
        ) {
            return self.render_offline(cx);
        }
        let any = !scope::candidates(app, &self.host).is_empty();
        let muted = cx.theme().muted_foreground;
        let text = match any {
            true => tr("此工作区暂无仓库"),
            false => tr("此主机暂无仓库"),
        };
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(14.))
            .child(
                ui::icon(IconName::FolderGit2)
                    .size(px(34.))
                    .text_color(muted),
            )
            .child(
                div()
                    .text_size(fr_ui::ui::text_px(13.5))
                    .text_color(muted)
                    .child(text),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(
                        Button::new("no-repo-hosts")
                            .primary()
                            .small()
                            .label(tr("添加仓库…"))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.manage_hosts(window, cx)),
                            ),
                    )
                    .when(any, |row| {
                        row.child(
                            Button::new("no-repo-workspaces")
                                .small()
                                .label(tr("管理仓库…"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.manage_workspaces(window, cx)
                                })),
                        )
                    }),
            )
            .into_any_element()
    }

    /// 窗口的主机没连上（Git、文件没有仓库可看时）：说一声，给「连接」，连过没连上的写出原因
    /// （同会话页）。
    pub(super) fn render_offline(&self, cx: &mut Context<Self>) -> AnyElement {
        let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
        let app = self.app.read(cx);
        let id = self.host.clone();
        let status = app.status(&id);
        let connecting = matches!(status, fr_ui::app_state::ConnStatus::Connecting);
        let failed = match status {
            fr_ui::app_state::ConnStatus::Failed(err) => Some(err),
            _ => None,
        };
        let label = tf!("连接 {name}", name = app.machine_name(&id));
        let app = self.app.clone();
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(14.))
            .child(ui::icon(IconName::Plug).size(px(34.)).text_color(muted))
            .child(
                div()
                    .text_size(fr_ui::ui::text_px(13.5))
                    .text_color(muted)
                    .child(tr("主机未连接")),
            )
            .children(failed.map(|err| {
                v_flex()
                    .max_w(px(420.))
                    .items_center()
                    .gap(px(2.))
                    .text_size(fr_ui::ui::text_px(12.))
                    .text_color(danger)
                    .child(tr("连接失败"))
                    .child(div().text_size(fr_ui::ui::text_px(11.)).child(err))
            }))
            .child(
                Button::new("no-repo-connect")
                    .primary()
                    .small()
                    .icon(ui::icon(IconName::Plug))
                    .label(label)
                    .loading(connecting)
                    .disabled(connecting)
                    .on_click(move |_, _, cx| {
                        app.update(cx, |app, cx| drop(app.connect(&id, cx)));
                    }),
            )
            .into_any_element()
    }
}

/// 主机菜单大约多高：主机和来源的名字一样一行，下面三行加三条分隔线。
fn menu_height(groups: &[HostGroup]) -> Pixels {
    let lines: usize = (groups.iter())
        .map(|group| match group.id.is_empty() {
            true => group.rows.len(),
            false => group.rows.len() + 2,
        })
        .sum();
    px(28. * lines as f32 + 120.)
}

/// 主机菜单里的一台。
#[derive(Clone)]
struct HostRow {
    host: String,
    name: SharedString,
    status: SharedString,
    color: Hsla,
    way: ServerWay,
    /// 停用的、来源说没开着的：图标和名字淡一点
    faint: bool,
}

/// 主机菜单里的一段：本机和自己加的（`id` 是空的），插件自动列出的一个来源一段。
#[derive(Clone)]
struct HostGroup {
    id: String,
    name: SharedString,
    note: SharedString,
    rows: Vec<HostRow>,
}

/// 名单在本机上的各台，本机在最前。
fn host_groups(app: &AppState, cx: &App) -> Vec<HostGroup> {
    let theme = cx.theme();
    let machine = app.ssh_machine(LOCAL).unwrap_or_default();
    let store = app.machine(LOCAL).map(|loaded| &loaded.store);
    let listed = store.map(|store| servers::menu(store, &machine));
    let row = |one: ServerItem| {
        let live = app.machine(&one.id).is_some_and(|loaded| loaded.live);
        let (status, color) = match one.off && !one.disabled && !live {
            true => (tr("离线").into(), theme.muted_foreground),
            false => machine_status(app, &one.id, cx),
        };
        HostRow {
            name: one.name.into(),
            status,
            color,
            way: one.way,
            faint: one.disabled || one.off,
            host: one.id,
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
    let local = HostRow {
        host: LOCAL.to_string(),
        name: app.machine_name(LOCAL),
        status: SharedString::default(),
        color: theme.success,
        way: ServerWay::default(),
        faint: false,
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

/// 主机菜单里的一台；`status`：右边写连接状态。
fn host_item(row: &HostRow, status: bool) -> PopupMenuItem {
    let row = row.clone();
    PopupMenuItem::element(move |_, cx| {
        let muted = cx.theme().muted_foreground;
        let mark = match row.host == LOCAL {
            true => ui::icon(IconName::Monitor)
                .flex_none()
                .text_color(muted)
                .into_any_element(),
            false => ui::reach_mark(
                (&row.way.id, &row.way.icon, !row.way.missing.is_empty()),
                14.,
                muted,
            ),
        };
        h_flex()
            .id("host-row")
            .test_support()
            .aria_label(row.name.clone())
            .w_full()
            .gap(px(8.))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(8.))
                    .when(row.faint, |line| line.opacity(0.5))
                    .child(mark)
                    .child(div().flex_1().min_w_0().truncate().child(row.name.clone())),
            )
            .when(status && !row.status.is_empty(), |line| {
                line.child(
                    h_flex()
                        .flex_none()
                        .gap(px(5.))
                        .text_xs()
                        .text_color(muted)
                        .child(div().flex_none().size(px(6.)).rounded_full().bg(row.color))
                        .child(row.status.clone()),
                )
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

/// 标题栏「会话、Git、文件」的一格（`docs/design/git-files/` 第 3 题 C）：图标加字，选中的那格
/// 浮起来；窄窗口只画图标。
fn page_segment(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    selected: bool,
    narrow: bool,
    cx: &App,
) -> Stateful<Div> {
    segment(id, selected, cx)
        .map(|seg| match narrow {
            true => seg.w(px(32.)).justify_center(),
            false => seg.pl(px(9.)).pr(px(11.)),
        })
        .child(ui::icon(icon).size(px(15.)).flex_none())
        .when(!narrow, |seg| seg.child(label))
}

/// 底槽里的一格，里面放什么、两边留多少由用它的定。
pub(super) fn segment(id: impl Into<ElementId>, selected: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let (fg, muted, ring) = (theme.foreground, theme.muted_foreground, theme.border);
    let lift = ui::tones(cx).lift;
    h_flex()
        .id(id)
        .flex_none()
        .h(px(26.))
        .gap(px(7.))
        .rounded(px(7.))
        .text_size(ui::text_px(13.))
        .cursor_pointer()
        .map(|seg| match selected {
            true => seg.bg(lift).text_color(fg).shadow(lifted(ring)),
            false => seg.text_color(muted).hover(|s| s.text_color(fg)),
        })
}

/// 选中的那一格浮起来的影子。
pub(super) fn lifted(ring: Hsla) -> Vec<BoxShadow> {
    vec![
        BoxShadow::new(px(0.), px(1.), hsla(0., 0., 0., 0.28)).blur_radius(px(2.)),
        BoxShadow::new(px(0.), px(0.), ring).spread_radius(px(1.)),
    ]
}
