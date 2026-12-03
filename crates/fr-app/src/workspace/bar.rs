//! 标题栏，和 Git、文件上面的仓库那一行（设计见 `docs/design/multi-window/`，第四版）。
//!
//! 标题栏从左到右：左边一栏的总开关、主机按钮（这个窗口看的是哪台主机，点开换主机、管理主机）、
//! 后退前进、「会话、Git、文件」三个并排；设置、管理主机、管理工作区开着时后面多一个能关的标签。
//! 样子照第五版（`docs/design/chat-view/`，照 T3 Code）：不加分隔线，选中的页垫一层浅底。
//! Git、文件下面多一行：开头是工作区下拉（这台主机上的工作区、未加入工作区的），后面的标签就是
//! 这一组里的仓库，子仓库在当前仓库标签后面的「⌄」里。Git 和文件共用当前仓库。

use super::*;
use crate::manager::AddRepo;
use crate::settings::WsPick;

/// 标题栏上三个并排的页面。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Side {
    Sessions,
    Git,
    Files,
}

/// 仓库那一行的高度
const ROW_HEIGHT: f32 = 36.;
/// 仓库那一行的标签最宽这么宽
const CHIP_MAX: f32 = 220.;

impl Workspace {
    /// 标题栏上三个里亮着的是哪个；设置、管理主机、管理工作区盖着时都不亮。
    pub(super) fn side(&self, cx: &App) -> Option<Side> {
        if self.showing_settings {
            return None;
        }
        match self.page {
            Page::Terms | Page::Tasks => Some(Side::Sessions),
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
            Page::Servers => None,
        }
    }

    // ---- 换主机 ----

    /// 主机按钮的菜单里点了一台：已经有它的窗口就切到那个窗口，没有就把这个窗口换成它。
    fn pick_host(&mut self, host: String, window: &mut Window, cx: &mut Context<Self>) {
        if host == self.host {
            self.show_terms(window, cx);
            return;
        }
        let other = crate::windows::all(cx).into_iter().find(|open| {
            open.workspace.entity_id() != self.me
                && open.workspace.upgrade().is_some_and(|ws| {
                    let ws = ws.read(cx);
                    ws.host == host && !ws.parked.get()
                })
        });
        match other {
            Some(open) => cx.defer(move |cx| {
                open.handle
                    .update(cx, |_, window, _| window.activate_window())
                    .ok();
            }),
            None => self.set_host(host, window, cx),
        }
    }

    /// 窗口换到主机 `host`，回到会话页。已经是它就只回到会话页。
    pub fn set_host(&mut self, host: String, window: &mut Window, cx: &mut Context<Self>) {
        if host != self.host {
            self.adopt_host(host, window, cx);
        }
        self.show_terms(window, cx);
    }

    /// 窗口换到主机 `host`：会话、定时任务、仓库那一行都只列它的；没连着就连。
    pub(super) fn adopt_host(&mut self, host: String, window: &mut Window, cx: &mut Context<Self>) {
        log::info!("窗口换到主机 {host:?}");
        self.host = host.clone();
        self.group = self.app.read(cx).host_view(&host).group;
        let primary = self.primary;
        if !primary {
            let state = crate::appearance::window_state(window);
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
            .update(cx, |page, cx| page.set_host(host, cx));
        self.sync_title(window, cx);
        cx.notify();
    }

    /// 窗口看的那台主机被移除了：回到本机。
    pub(super) fn leave_removed_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let gone = self.host != LOCAL && self.app.read(cx).server(&self.host).is_none();
        if gone {
            self.adopt_host(LOCAL.to_string(), window, cx);
            if matches!(self.page, Page::Empty) {
                self.show_terms(window, cx);
            }
        }
    }

    // ---- Git、文件 ----

    /// 标题栏的「Git」「文件」：已经在一个仓库上就只换页；从会话过来的打开看着的会话所在的仓库，
    /// 没有就是这台主机上次看的、当前工作区的第一个；一个仓库都没有显示空的样子。
    pub fn show_side(&mut self, files: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.want_files = files;
        let target = match self.active_repo() {
            Some(tab) => Some(tab.entry.clone()),
            None => self.repo_to_show(cx),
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
        let (pick, row) = {
            let app = self.app.read(cx);
            // 那台的工作区还没读到（刚启动、没连上）：先不动选的那一组
            let loaded = app.workspaces_on(&host).is_some();
            let pick = match loaded && !scope::in_group(app, &host, &entry, &self.group) {
                true => scope::group_of(app, &host, &entry),
                false => self.group.clone(),
            };
            let row = scope::repos_of(app, &host, &pick);
            (pick, row)
        };
        self.group = pick.clone();
        self.app.update(cx, |app, cx| {
            app.edit_host_view(&host, cx, |view| {
                view.last.insert(scope::last_key(&pick), entry.clone());
                view.group = pick;
                view.repo = Some(entry);
            })
        });
        // 仓库那一行要知道各个仓库有哪些子仓库
        self.scan.update(cx, |scan, cx| scan.want(&row, cx));
    }

    /// 仓库那一行换一组（工作区下拉里选的）：回到这一组上次看的仓库，没有就是第一个；这一组是空的
    /// 显示空的样子。
    fn pick_group(&mut self, pick: WsPick, window: &mut Window, cx: &mut Context<Self>) {
        let host = self.host.clone();
        let target = {
            let app = self.app.read(cx);
            let view = app.host_view(&host);
            let repos = scope::repos_of(app, &host, &pick);
            view.last
                .get(&scope::last_key(&pick))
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
    fn new_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    /// Ctrl+Tab、Ctrl+Shift+Tab：仓库那一行里换到下一个、上一个仓库，到头绕回去。
    pub fn cycle_tab(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.side(cx), Some(Side::Git | Side::Files)) {
            return;
        }
        let (repos, at) = {
            let app = self.app.read(cx);
            let repos = scope::repos_of(app, &self.host, &self.group);
            let current = self.front_repo();
            let at = current.and_then(|current| {
                repos
                    .iter()
                    .position(|repo| repo.same_repo(&current) || repo.contains(&current))
            });
            (repos, at)
        };
        let count = repos.len() as isize;
        if count == 0 {
            return;
        }
        let next = match at {
            Some(at) => (at as isize + step).rem_euclid(count),
            None if step > 0 => 0,
            None => count - 1,
        };
        self.open_in_side(repos[next as usize].clone(), window, cx);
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
        let muted = cx.theme().muted_foreground;
        let host = self.render_host_button(narrow, cx);
        let collapsed = self.app.read(cx).settings.layout.sidebar_collapsed;
        let toggle = div().occlude().flex_none().ml(px(8.)).child(
            Button::new("side-toggle")
                .ghost()
                .small()
                .icon(ui::icon(match collapsed {
                    true => IconName::PanelLeftOpen,
                    false => IconName::PanelLeftClose,
                }))
                .tooltip(crate::keymap::with_key(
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
        let admin = self.render_admin_tab(cx);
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
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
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
                    // 第五版（照 T3 Code）：侧栏开关、主机、后退前进、三个并排，不加分隔线
                    .when(!welcome, |bar| {
                        bar.child(toggle)
                            .child(host)
                            .child(h_flex().flex_none().mx(px(4.)).child(back).child(forward))
                            .child(
                                h_flex()
                                    .flex_none()
                                    .ml(px(6.))
                                    .gap(px(2.))
                                    .child(sessions)
                                    .child(git)
                                    .child(files),
                            )
                            .children(admin)
                    })
                    // 这一段是空的：按住可以拖窗口
                    .child(div().flex_1().min_w(px(24.)).h_full())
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
                                .tooltip(crate::keymap::with_key(
                                    tr("设置（Ctrl+,）"),
                                    "settings",
                                    cx,
                                ))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_settings(window, cx)
                                })),
                        ),
                    ),
            )
    }

    /// 最左边的主机按钮：这个窗口看的是哪台主机。点开列出各台主机（换过去）、「添加主机…」和
    /// 「管理 <这台>…」。
    /// 待查看的不在这里标，看会话列表。
    fn render_host_button(&self, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let mut hosts: Vec<String> = vec![LOCAL.to_string()];
        hosts.extend(app.settings.servers.iter().map(|server| server.id.clone()));
        let rows: Vec<(String, SharedString, SharedString, Hsla)> = hosts
            .iter()
            .map(|host| {
                let (status, color) = match host == LOCAL {
                    true => (SharedString::default(), cx.theme().success),
                    false => machine_status(app, host, cx),
                };
                (host.clone(), app.machine_name(host), status, color)
            })
            .collect();
        let name = app.machine_name(&self.host);
        let local = self.host == LOCAL;
        let live = local || app.machine(&self.host).is_some_and(|loaded| loaded.live);
        let (status, status_color) = match local {
            true => (SharedString::default(), cx.theme().success),
            false => machine_status(app, &self.host, cx),
        };
        let muted = cx.theme().muted_foreground;
        let current = self.host.clone();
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
                                        .text_size(crate::ui::text_px(13.))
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
                    .dropdown_menu(move |mut menu, window, cx| {
                        menu = menu.min_w(px(260.));
                        for (host, name, status, color) in rows.iter() {
                            let (host, name, status) = (host.clone(), name.clone(), status.clone());
                            let color = *color;
                            let on = host == current;
                            let this = this.clone();
                            let glyph = match host == LOCAL {
                                true => IconName::Monitor,
                                false => IconName::Server,
                            };
                            menu = menu.item(
                                PopupMenuItem::element(move |_, _| {
                                    h_flex()
                                        .w_full()
                                        .gap(px(8.))
                                        .child(ui::icon(glyph).flex_none())
                                        .child(
                                            div().flex_1().min_w_0().truncate().child(name.clone()),
                                        )
                                        .when(!status.is_empty(), |row| {
                                            row.child(
                                                h_flex()
                                                    .flex_none()
                                                    .gap(px(5.))
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child(
                                                        div()
                                                            .flex_none()
                                                            .size(px(6.))
                                                            .rounded_full()
                                                            .bg(color),
                                                    )
                                                    .child(status.clone()),
                                            )
                                        })
                                })
                                .checked(on)
                                .on_click(move |_, window, cx| {
                                    let host = host.clone();
                                    this.update(cx, |this, cx| this.pick_host(host, window, cx))
                                        .ok();
                                }),
                            );
                        }
                        let manage = this.clone();
                        // 再开一个窗口（可以是同一台主机）
                        let (fresh, hosts) = (
                            this.clone(),
                            rows.iter()
                                .map(|(host, name, ..)| (host.clone(), name.clone()))
                                .collect::<Vec<_>>(),
                        );
                        menu = menu.separator().submenu(
                            tr("在新窗口打开"),
                            window,
                            cx,
                            move |mut sub, _, _| {
                                for (host, name) in hosts.iter() {
                                    let (fresh, host) = (fresh.clone(), host.clone());
                                    let glyph = match host == LOCAL {
                                        true => IconName::Monitor,
                                        false => IconName::Server,
                                    };
                                    sub = sub.item(
                                        PopupMenuItem::new(name.clone())
                                            .icon(ui::icon(glyph))
                                            .on_click(move |_, _, cx| {
                                                let host = host.clone();
                                                fresh
                                                    .update(cx, |this, cx| {
                                                        this.open_window(host, None, cx)
                                                    })
                                                    .ok();
                                            }),
                                    );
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
                crate::keymap::with_key(&tip, "back", cx)
            }
            (Some(to), false) => {
                let tip = tf!("前进：{to}（Alt+→）", to = to.clone());
                crate::keymap::with_key(&tip, "forward", cx)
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
        tab_shell("page-terms", selected, cx)
            .flex_none()
            .when(narrow, |tab| tab.px(px(8.)))
            .on_click(cx.listener(|this, _, window, cx| this.show_terms(window, cx)))
            // 窄到只放得下图标时才画图标
            .when(narrow, |tab| {
                tab.child(ui::icon(IconName::SquareTerminal).flex_none())
            })
            .when(!narrow, |tab| tab.child(trc("页面", "会话")))
            .tooltip(move |window, cx| {
                let text = tr("会话（Ctrl+Shift+A）");
                ui::tip(crate::keymap::with_key(text, "page.hub", cx), window, cx)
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
        tab_shell(id, selected, cx)
            .flex_none()
            .when(narrow, |tab| tab.px(px(8.)))
            .on_click(cx.listener(move |this, _, window, cx| this.show_side(files, window, cx)))
            .when(narrow, |tab| tab.child(ui::icon(icon).flex_none()))
            .when(!narrow, |tab| tab.child(label))
            .tooltip(move |window, cx| {
                let text = match files {
                    true => crate::keymap::with_key(tr("文件（Ctrl+Shift+E）"), "page.files", cx),
                    false => "Git".into(),
                };
                ui::tip(text, window, cx)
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

    // ---- 仓库那一行 ----

    /// Git、文件上面的一行：工作区下拉，后面是这一组里的仓库。
    pub(super) fn render_repo_row(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let host = self.host.clone();
        let pick = scope::resolve(app, &host, &self.group);
        let groups = scope::groups(app, &host);
        let unbound = scope::unbound(app, &host).len();
        let repos = scope::repos_of(app, &host, &pick);
        let current = self.front_repo();
        let hues = app.workspace_hues();
        let theme = cx.theme();
        let (border, muted, fg, accent, hover, active_bg, bg) = (
            theme.border,
            theme.muted_foreground,
            theme.foreground,
            theme.primary,
            theme.list_hover,
            theme.list_active,
            theme.background,
        );
        // 工作区下拉
        let hue_of = |key: &WorkspaceKey, name: &str| {
            let slot = hues
                .get(key)
                .copied()
                .unwrap_or_else(|| ui::name_slot(name, ui::HUES));
            ui::hue(slot, cx)
        };
        let (group_name, group_hue): (SharedString, Option<Hsla>) = match &pick {
            WsPick::Workspace(id) => groups
                .iter()
                .find(|(key, _)| key.id == *id)
                .map(|(key, name)| (name.clone().into(), Some(hue_of(key, name))))
                .unwrap_or_else(|| (tr("未加入工作区").into(), None)),
            WsPick::All => (tr("全部仓库").into(), None),
            _ => (tr("未加入工作区").into(), None),
        };
        let on_all = pick == WsPick::All;
        let menu_groups: Vec<(String, SharedString, bool)> = groups
            .iter()
            .map(|(key, name)| {
                let on = pick == WsPick::Workspace(key.id.clone());
                (key.id.clone(), name.clone().into(), on)
            })
            .collect();
        let on_unbound = pick == WsPick::Unbound;
        let this = cx.entity().downgrade();
        let group_button = h_flex()
            .flex_none()
            .gap(px(6.))
            .child(match group_hue {
                Some(hue) => div().flex_none().size(px(9.)).rounded(px(2.)).bg(hue),
                None => div()
                    .flex_none()
                    .size(px(9.))
                    .rounded(px(2.))
                    .border_1()
                    .border_color(muted),
            })
            .child(
                Button::new("repo-group")
                    .ghost()
                    .small()
                    .label(group_name)
                    .dropdown_caret(true)
                    .tooltip(tr("按工作区筛选仓库"))
                    .dropdown_menu({
                        let this = this.clone();
                        move |mut menu, _, _| {
                            // 工作区只是筛选：第一项是不筛
                            let all = this.clone();
                            menu = menu.min_w(px(220.)).item(
                                PopupMenuItem::new(tr("全部仓库")).checked(on_all).on_click(
                                    move |_, window, cx| {
                                        all.update(cx, |this, cx| {
                                            this.pick_group(WsPick::All, window, cx)
                                        })
                                        .ok();
                                    },
                                ),
                            );
                            for (id, name, on) in menu_groups.iter() {
                                let (this, id) = (this.clone(), id.clone());
                                menu = menu.item(
                                    PopupMenuItem::new(name.clone()).checked(*on).on_click(
                                        move |_, window, cx| {
                                            let pick = WsPick::Workspace(id.clone());
                                            this.update(cx, |this, cx| {
                                                this.pick_group(pick, window, cx)
                                            })
                                            .ok();
                                        },
                                    ),
                                );
                            }
                            if unbound > 0 || on_unbound {
                                let this = this.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(tr("未加入工作区"))
                                        .checked(on_unbound)
                                        .on_click(move |_, window, cx| {
                                            this.update(cx, |this, cx| {
                                                this.pick_group(WsPick::Unbound, window, cx)
                                            })
                                            .ok();
                                        }),
                                );
                            }
                            let (create, manage) = (this.clone(), this.clone());
                            menu.separator()
                                .item(PopupMenuItem::new(tr("新建工作区…")).on_click(
                                    move |_, window, cx| {
                                        create
                                            .update(cx, |this, cx| this.new_group(window, cx))
                                            .ok();
                                    },
                                ))
                                .item(PopupMenuItem::new(tr("管理仓库…")).on_click(
                                    move |_, window, cx| {
                                        manage
                                            .update(cx, |this, cx| {
                                                this.manage_workspaces(window, cx)
                                            })
                                            .ok();
                                    },
                                ))
                        }
                    }),
            );
        // 这一组里的仓库
        let home = match &pick {
            WsPick::Workspace(id) => Some(WorkspaceKey::new(&host, id)),
            _ => None,
        };
        let scan = self.scan.read(cx);
        let chips: Vec<AnyElement> = repos
            .iter()
            .enumerate()
            .map(|(ix, repo)| {
                let on = current
                    .as_ref()
                    .is_some_and(|current| repo.same_repo(current) || repo.contains(current));
                let tab = self.tabs.iter().find(|tab| tab.entry.same_repo(repo));
                let changes = tab.is_some_and(|tab| tab.view.read(cx).change_count_with_subs() > 0);
                let busy = tab.is_some_and(|tab| tab.view.read(cx).busy_with_subs(cx).is_some());
                // 看着的是它的子仓库（单独打开的，或者在它里面进去的）：名字后面带上
                let inner: Option<SharedString> = match (on, current.as_ref()) {
                    (true, Some(current)) if !repo.same_repo(current) => {
                        Some(app.repo_name(current))
                    }
                    (true, _) => tab.and_then(|tab| tab.view.read(cx).sub_title(cx)),
                    _ => None,
                };
                let glyph = match (busy, repo.server.is_some()) {
                    (true, _) => IconName::LoaderCircle,
                    (false, true) => IconName::Server,
                    (false, false) => IconName::FolderGit2,
                };
                let subs: Vec<String> = scan
                    .get(repo)
                    .and_then(|scanned| scanned.subs.clone())
                    .unwrap_or_default();
                let name = app.repo_name(repo);
                let tip_title = app.repo_tip(repo);
                let tip_path = SharedString::from(repo.path.clone());
                let (open, menu_entry) = (repo.clone(), repo.clone());
                let (menu_app, menu_this, menu_home) =
                    (self.app.clone(), this.clone(), home.clone());
                let chip = h_flex()
                    .id(("repo-chip", ix))
                    .flex_none()
                    .max_w(px(CHIP_MAX))
                    .h(px(26.))
                    .px(px(9.))
                    .gap(px(6.))
                    .rounded(px(ui::RADIUS))
                    .border_1()
                    .text_size(crate::ui::text_px(13.))
                    .cursor_pointer()
                    .when(on, |chip| {
                        chip.bg(active_bg).border_color(border).text_color(fg)
                    })
                    .when(!on, |chip| {
                        chip.border_color(gpui_kit::transparent_black())
                            .text_color(muted)
                            .hover(|s| s.bg(hover).text_color(fg))
                    })
                    .child(ui::icon(glyph).flex_none())
                    .child(div().flex_shrink(1.).min_w_0().truncate().child(name))
                    .when_some(inner, |chip, inner| {
                        chip.child(
                            div()
                                .flex_shrink(2.)
                                .min_w_0()
                                .truncate()
                                .text_color(muted)
                                .child(format!("/ {inner}")),
                        )
                    })
                    // 有没提交的改动：名字后面一个小点
                    .when(changes, |chip| {
                        chip.child(div().flex_none().size(px(6.)).rounded_full().bg(accent))
                    })
                    .tooltip(move |window, cx| {
                        ui::two_line_tip(tip_title.clone(), tip_path.clone(), window, cx)
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_in_side(open.clone(), window, cx)
                    }))
                    .context_menu(move |menu, window, cx| {
                        chip_menu(
                            menu,
                            menu_entry.clone(),
                            menu_home.as_ref(),
                            &menu_app,
                            &menu_this,
                            window,
                            cx,
                        )
                    });
                // 子仓库：当前仓库标签后面的「⌄」里
                let more = (on && !subs.is_empty()).then(|| {
                    let root = repo.clone();
                    let root_name = app.repo_name(repo);
                    let current = current.clone();
                    let this = this.clone();
                    Button::new(("repo-subs", ix))
                        .ghost()
                        .xsmall()
                        .icon(ui::icon(IconName::ChevronDown))
                        .tooltip(tf!("子仓库（{n}）", n = subs.len().to_string()))
                        .dropdown_menu(move |mut menu, _, _| {
                            menu = menu.min_w(px(260.)).max_h(px(520.)).scrollable(true);
                            let at_root = current
                                .as_ref()
                                .is_some_and(|current| root.same_repo(current));
                            let (go, to) = (this.clone(), root.clone());
                            menu = menu
                                .item(
                                    PopupMenuItem::new(root_name.clone())
                                        .checked(at_root)
                                        .on_click(move |_, window, cx| {
                                            let to = to.clone();
                                            go.update(cx, |this, cx| {
                                                this.open_in_side(to, window, cx)
                                            })
                                            .ok();
                                        }),
                                )
                                .separator();
                            for relative in subs.iter() {
                                let entry = crate::repo_scan::sub_entry(&root, relative);
                                let on = current
                                    .as_ref()
                                    .is_some_and(|current| entry.same_repo(current));
                                let (name, path) = (
                                    SharedString::from(
                                        crate::repo_scan::sub_name(relative).to_string(),
                                    ),
                                    SharedString::from(relative.clone()),
                                );
                                let go = this.clone();
                                menu = menu.item(
                                    PopupMenuItem::element(move |_, cx| {
                                        let muted = cx.theme().muted_foreground;
                                        h_flex()
                                            .w_full()
                                            .gap(px(8.))
                                            .child(ui::icon(IconName::FolderTree).flex_none())
                                            .child(
                                                div()
                                                    .flex_shrink(1.)
                                                    .min_w_0()
                                                    .truncate()
                                                    .child(name.clone()),
                                            )
                                            .when(path != name, |row| {
                                                row.child(
                                                    div()
                                                        .flex_shrink(4.)
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_xs()
                                                        .text_color(muted)
                                                        .child(path.clone()),
                                                )
                                            })
                                    })
                                    .checked(on)
                                    .on_click(
                                        move |_, window, cx| {
                                            let entry = entry.clone();
                                            go.update(cx, |this, cx| {
                                                this.open_in_side(entry, window, cx)
                                            })
                                            .ok();
                                        },
                                    ),
                                );
                            }
                            menu
                        })
                });
                h_flex()
                    .flex_none()
                    .gap(px(1.))
                    .child(chip)
                    .children(more)
                    .into_any_element()
            })
            .collect();
        let empty = chips.is_empty();
        h_flex()
            .flex_none()
            .h(px(ROW_HEIGHT))
            .px(px(10.))
            .gap(px(6.))
            .bg(bg)
            .border_b_1()
            .border_color(border)
            .child(group_button)
            .child(div().flex_none().w(px(1.)).h(px(16.)).bg(border))
            .child(
                h_flex()
                    .id("repo-row")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap(px(4.))
                    .overflow_x_scroll()
                    .children(chips)
                    .when(empty, |row| {
                        row.child(
                            div()
                                .text_size(crate::ui::text_px(12.5))
                                .text_color(muted)
                                .child(tr("暂无仓库")),
                        )
                    })
                    // 就地添加仓库
                    .child(
                        Button::new("repo-add")
                            .ghost()
                            .small()
                            .icon(ui::icon(IconName::Plus))
                            .tooltip(tr("添加仓库"))
                            .dropdown_menu({
                                let this = this.clone();
                                let add_local = host == LOCAL;
                                move |menu, _, _| {
                                    let item =
                                        |label: &'static str, icon: IconName, what: AddRepo| {
                                            let this = this.clone();
                                            PopupMenuItem::new(label).icon(ui::icon(icon)).on_click(
                                                move |_, window, cx| {
                                                    this.update(cx, |this, cx| {
                                                        this.manager.update(cx, |manager, cx| {
                                                            manager.add_repo(what, window, cx)
                                                        })
                                                    })
                                                    .ok();
                                                },
                                            )
                                        };
                                    menu.item(item(
                                        match add_local {
                                            true => tr("添加本机仓库…"),
                                            false => tr("打开仓库…"),
                                        },
                                        IconName::FolderSearch,
                                        AddRepo::Open,
                                    ))
                                    .item(item(tr("克隆…"), IconName::Download, AddRepo::Clone))
                                    .item(item(
                                        tr("新建项目…"),
                                        IconName::FolderPlus,
                                        AddRepo::New,
                                    ))
                                }
                            }),
                    ),
            )
            .children(current.clone().map(|entry| {
                Button::new("repo-new-window")
                    .ghost()
                    .small()
                    .icon(ui::icon(IconName::ExternalLink))
                    .tooltip(tr("在新窗口打开此仓库"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let files = this.side(cx) == Some(Side::Files);
                        let host = this.host.clone();
                        this.open_window(host, Some((entry.clone(), files)), cx);
                    }))
            }))
            .into_any_element()
    }

    /// Git、文件没有仓库可看时：说明，和去加仓库的地方。
    pub(super) fn render_no_repo(&self, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let any = !scope::candidates(app, &self.host).is_empty();
        let muted = cx.theme().muted_foreground;
        let text = match any {
            true => tr("此工作区中没有仓库。"),
            false => tr("此主机暂无仓库。"),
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
                    .text_size(crate::ui::text_px(13.5))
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
}

/// 仓库那一行里一个仓库的右键菜单。
fn chip_menu(
    menu: PopupMenu,
    entry: RepoEntry,
    home: Option<&WorkspaceKey>,
    app: &Entity<AppState>,
    this: &WeakEntity<Workspace>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let (sessions, rename) = (this.clone(), this.clone());
    let (path, for_sessions, for_rename) = (entry.path.clone(), entry.clone(), entry.clone());
    let menu = menu
        .item(
            PopupMenuItem::new(tr("查看会话")).on_click(move |_, window, cx| {
                sessions
                    .update(cx, |this, cx| {
                        this.show_terminals_of(&for_sessions, window, cx)
                    })
                    .ok();
            }),
        )
        .separator();
    let add = crate::ws_links::plain_add(app);
    crate::ws_links::context_items(menu, app, &entry, home, true, &add, window, cx)
        .separator()
        .item(
            PopupMenuItem::new(tr("重命名…")).on_click(move |_, window, cx| {
                rename
                    .update(cx, |this, cx| {
                        this.rename_repo(for_rename.clone(), window, cx)
                    })
                    .ok();
            }),
        )
        .item(
            PopupMenuItem::new(tr("复制仓库路径")).on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
            }),
        )
}
