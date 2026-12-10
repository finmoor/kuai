//! Git、文件左栏顶上的仓库列表（`docs/design/git-files/` 第 1 题 B）：工作区按钮和「+」，下面
//! 「仓库 N」可收起，每个仓库一行（改动数、↑↓）。收起时只留当前仓库，标题上写收起的个数和状态点，
//! 按工作区记（`HostView::folded`）。当前仓库的内容在它下面，由仓库页画。
//!
//! 列表画在仓库页的左栏里，数据和操作在 `Workspace`：仓库页拿着 [`RepoList`]，它画的时候回到
//! `Workspace` 里画。嵌着的视图在外面的视图画完以后才画，那时两边都没在更新。

use fr_ui::settings::WsPick;
use gpui_kit::component::spinner::Spinner;

use super::bar::Side;
use super::*;
use crate::manager::AddRepo;

/// 左栏里一行的高度、圆角（同会话页）
const ROW_HEIGHT: f32 = 34.;
const ROW_RADIUS: f32 = 9.;

/// 仓库页左栏顶上的仓库列表。
pub(crate) struct RepoList {
    workspace: WeakEntity<Workspace>,
}

impl RepoList {
    pub(super) fn new(workspace: WeakEntity<Workspace>) -> Self {
        Self { workspace }
    }
}

impl Render for RepoList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.workspace
            .update(cx, |this, cx| this.render_repo_list(window, cx))
            .unwrap_or_else(|_| Empty.into_any_element())
    }
}

/// 列表里一个仓库的情况。
#[derive(Default)]
struct Brief {
    /// 有改动的文件数
    changes: usize,
    /// 子仓库里有改动
    sub_changes: bool,
    ahead: u32,
    behind: u32,
    /// 正在做写操作
    busy: bool,
}

impl Brief {
    fn changed(&self) -> bool {
        self.changes > 0 || self.sub_changes
    }

    fn unsynced(&self) -> bool {
        self.ahead > 0 || self.behind > 0
    }
}

/// 工作区的图标（第五版 `.wsi`）：工作区的颜色；全部仓库、未加入工作区是灰的。
fn ws_icon(hue: Option<Hsla>, cx: &App) -> Div {
    let dim = ui::tones(cx).dim;
    div()
        .flex_none()
        .size(px(17.))
        .rounded(px(5.))
        .flex()
        .items_center()
        .justify_center()
        .when_some(hue, |icon, hue| icon.bg(hue.opacity(0.14)))
        .child(
            Icon::new(IconName::Layers)
                .size(px(12.))
                .text_color(hue.unwrap_or(dim)),
        )
}

/// 状态点（收起时标题上的、子仓库有改动的）。
fn dot(color: Hsla) -> Div {
    div().flex_none().size(px(6.)).rounded_full().bg(color)
}

impl Workspace {
    /// 一个仓库在列表里的情况：打开过的照它的页面（实时），没打开过的照扫到的（`scan`）。
    fn brief(&self, repo: &RepoEntry, cx: &App) -> Brief {
        if let Some(tab) = self.tabs.iter().find(|tab| tab.entry.same_repo(repo)) {
            let view = tab.view.read(cx);
            let (ahead, behind) = view.ahead_behind();
            return Brief {
                changes: view.change_count(),
                sub_changes: view.change_count_with_subs() > view.change_count(),
                ahead,
                behind,
                busy: view.busy_with_subs(cx).is_some(),
            };
        }
        let Some(scanned) = self.scan.read(cx).get(repo) else {
            return Brief::default();
        };
        let own = scanned.own();
        Brief {
            changes: own.map_or(0, |own| own.changes),
            sub_changes: scanned
                .states
                .iter()
                .any(|(key, state)| !key.is_empty() && state.changes > 0),
            ahead: own.map_or(0, |own| own.ahead),
            behind: own.map_or(0, |own| own.behind),
            busy: false,
        }
    }

    /// Git、文件没有仓库可看时：左栏照样有工作区和仓库列表（换工作区、加仓库），右边是说明。
    pub(super) fn render_empty_side(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let layout = self.app.read(cx).settings.layout;
        let vw = f32::from(window.viewport_size().width);
        let theme = cx.theme();
        let (bg, border) = (theme.sidebar, theme.sidebar_border);
        let side = (!fr_git::repo::side_hidden(&layout, vw, false)).then(|| {
            v_flex()
                .w(px(fr_ui::side_split::sidebar_open(&layout, vw)))
                .flex_none()
                .h_full()
                .relative()
                .bg(bg)
                .border_r_1()
                .border_color(border)
                .child(self.repo_list.clone())
                .child(fr_ui::side_split::handle("empty-side-split", &self.app))
        });
        h_flex()
            .size_full()
            .on_drag_move(cx.listener(
                |this, event: &DragMoveEvent<fr_ui::side_split::DragSide>, window, cx| {
                    fr_ui::side_split::drag(&this.app, event, window, cx)
                },
            ))
            .children(side)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.render_no_repo(cx)),
            )
            .into_any_element()
    }

    /// 收起、展开「仓库」（按工作区记）。
    fn toggle_repo_fold(&mut self, cx: &mut Context<Self>) {
        let host = self.host.clone();
        let key = scope::last_key(&scope::resolve(self.app.read(cx), &host, &self.group));
        self.app.update(cx, |app, cx| {
            app.edit_host_view(&host, cx, |view| {
                match view.folded.iter().position(|folded| *folded == key) {
                    Some(at) => drop(view.folded.remove(at)),
                    None => view.folded.push(key),
                }
            })
        });
        cx.notify();
    }

    /// 仓库页左栏顶上：工作区按钮和「+」、「仓库 N」和各个仓库，最后一条分隔线。
    pub(super) fn render_repo_list(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let app = self.app.read(cx);
        let host = self.host.clone();
        let pick = scope::resolve(app, &host, &self.group);
        let repos = scope::repos_of(app, &host, &pick);
        let folded = app
            .host_view(&host)
            .folded
            .contains(&scope::last_key(&pick));
        let current = self.front_repo();
        let is_current = |repo: &RepoEntry| {
            current
                .as_ref()
                .is_some_and(|current| repo.same_repo(current) || repo.contains(current))
        };
        let briefs: Vec<Brief> = repos.iter().map(|repo| self.brief(repo, cx)).collect();
        let theme = cx.theme();
        let (fg, muted, border, warning, blue) = (
            theme.foreground,
            theme.muted_foreground,
            theme.sidebar_border,
            theme.warning,
            theme.blue,
        );
        // 收起时只留当前仓库；标题上写收起的个数，有改动、待推送拉取的各一个点
        let hidden: Vec<usize> = (0..repos.len())
            .filter(|ix| folded && !is_current(&repos[*ix]))
            .collect();
        let changed = hidden.iter().filter(|ix| briefs[**ix].changed()).count();
        let unsynced = hidden.iter().filter(|ix| briefs[**ix].unsynced()).count();
        let count = match folded {
            true => hidden.len(),
            false => repos.len(),
        };
        let head = h_flex()
            .id("side-repos-head")
            .flex_none()
            .h(px(28.))
            .mt(px(2.))
            .px(px(10.))
            .gap(px(6.))
            .rounded(px(7.))
            .cursor_pointer()
            .text_size(ui::text_px(12.))
            .text_color(muted)
            .hover(|s| s.text_color(fg))
            .child(
                Icon::new(match folded {
                    true => IconName::ChevronRight,
                    false => IconName::ChevronDown,
                })
                .size(px(11.))
                .flex_none(),
            )
            .child(div().flex_1().min_w_0().child(trc("分组", "仓库")))
            .when(changed > 0, |head| {
                head.child(div().id("side-repos-changed").child(dot(warning)).tooltip(
                    move |window, cx| ui::tip(tf!("{n} 个仓库有改动", n = changed), window, cx),
                ))
            })
            .when(unsynced > 0, |head| {
                head.child(div().id("side-repos-unsynced").child(dot(blue)).tooltip(
                    move |window, cx| {
                        ui::tip(tf!("{n} 个仓库待推送或拉取", n = unsynced), window, cx)
                    },
                ))
            })
            .child(div().flex_none().child(count.to_string()))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_repo_fold(cx)));
        let home = match &pick {
            WsPick::Workspace(id) => Some(WorkspaceKey::new(&host, id)),
            _ => None,
        };
        let rows: Vec<AnyElement> = repos
            .iter()
            .zip(briefs.iter())
            .enumerate()
            .filter(|(ix, _)| !hidden.contains(ix))
            .map(|(ix, (repo, brief))| {
                self.render_repo_row(ix, repo, brief, is_current(repo), &current, &home, cx)
            })
            .collect();
        // 仓库很多时列表自己滚，下面当前仓库的内容至少留一半
        let max = (f32::from(window.viewport_size().height) * 0.45).max(ROW_HEIGHT * 3.);
        v_flex()
            .flex_none()
            .child(self.render_ws_row(&pick, cx))
            .child(
                v_flex()
                    .id("side-repos")
                    .flex_none()
                    .max_h(px(max))
                    .overflow_y_scroll()
                    .px(px(8.))
                    .child(head)
                    .children(rows),
            )
            .child(
                div()
                    .flex_none()
                    .h(px(1.))
                    .mx(px(10.))
                    .my(px(8.))
                    .bg(border),
            )
            .into_any_element()
    }

    /// 最上面一行：工作区按钮（点开换工作区、新建、管理）和「+」添加仓库。
    fn render_ws_row(&self, pick: &WsPick, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.app.read(cx);
        let host = self.host.clone();
        let groups = scope::groups(app, &host);
        let hues = app.workspace_hues();
        let hue_of = |key: &WorkspaceKey, name: &str| {
            let slot = hues
                .get(key)
                .copied()
                .unwrap_or_else(|| ui::name_slot(name, ui::HUES));
            ui::hue(slot, cx)
        };
        // 菜单里的各项：哪一组、名字、颜色、有几个仓库
        let mut choices: Vec<(WsPick, SharedString, Option<Hsla>, usize)> = vec![(
            WsPick::All,
            tr("全部仓库").into(),
            None,
            scope::candidates(app, &host).len(),
        )];
        for (key, name) in &groups {
            choices.push((
                WsPick::Workspace(key.id.clone()),
                name.clone().into(),
                Some(hue_of(key, name)),
                app.members(key).len(),
            ));
        }
        let unbound = scope::unbound(app, &host).len();
        if unbound > 0 || *pick == WsPick::Unbound {
            choices.push((WsPick::Unbound, tr("未加入工作区").into(), None, unbound));
        }
        let (name, hue) = choices
            .iter()
            .find(|(choice, ..)| choice == pick)
            .map(|(_, name, hue, _)| (name.clone(), *hue))
            .unwrap_or_else(|| (tr("未加入工作区").into(), None));
        let muted = cx.theme().muted_foreground;
        let this = cx.entity().downgrade();
        let current = pick.clone();
        let menu = {
            let this = this.clone();
            move |mut menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
                menu = menu.min_w(px(240.));
                for (choice, name, hue, count) in choices.iter() {
                    let (this, choice, name, hue, count) =
                        (this.clone(), choice.clone(), name.clone(), *hue, *count);
                    let on = choice == current;
                    menu = menu.item(
                        PopupMenuItem::element(move |_, cx| {
                            let muted = cx.theme().muted_foreground;
                            h_flex()
                                .w_full()
                                .gap(px(9.))
                                .child(ws_icon(hue, cx))
                                .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(ui::text_px(12.))
                                        .text_color(muted)
                                        .child(count.to_string()),
                                )
                        })
                        .checked(on)
                        .on_click(move |_, window, cx| {
                            let choice = choice.clone();
                            this.update(cx, |this, cx| this.pick_group(choice, window, cx))
                                .ok();
                        }),
                    );
                }
                let (create, manage) = (this.clone(), this.clone());
                menu.separator()
                    .item(
                        PopupMenuItem::new(tr("新建工作区…")).on_click(move |_, window, cx| {
                            create
                                .update(cx, |this, cx| this.new_group(window, cx))
                                .ok();
                        }),
                    )
                    .item(
                        PopupMenuItem::new(tr("管理仓库…")).on_click(move |_, window, cx| {
                            manage
                                .update(cx, |this, cx| this.manage_workspaces(window, cx))
                                .ok();
                        }),
                    )
            }
        };
        let add_local = host == LOCAL;
        h_flex()
            .flex_none()
            .px(px(8.))
            .pt(px(8.))
            .pb(px(2.))
            .gap(px(2.))
            .child(
                Button::new("side-ws")
                    .ghost()
                    .flex_1()
                    .min_w_0()
                    .h(px(32.))
                    .px(px(10.))
                    .rounded(px(ROW_RADIUS))
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap(px(9.))
                            .child(ws_icon(hue, cx))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(ui::text_px(14.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(name),
                            )
                            .child(
                                Icon::new(IconName::ChevronDown)
                                    .size(px(12.))
                                    .flex_none()
                                    .text_color(muted),
                            ),
                    )
                    .dropdown_menu(menu),
            )
            .child(
                Button::new("side-repo-add")
                    .ghost()
                    .small()
                    .w(px(28.))
                    .h(px(28.))
                    .rounded(px(7.))
                    .icon(ui::icon(IconName::Plus))
                    .tooltip(tr("添加仓库"))
                    .dropdown_menu(move |menu, _, _| {
                        let item = |label: &'static str, icon: IconName, what: AddRepo| {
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
                    }),
            )
    }

    /// 一个仓库一行（第五版 `.rr`）：色块、名字（看着的是它的子仓库时后面带上）、改动数、↑↓、
    /// 正在做的转圈。点了打开它；当前仓库有子仓库时行尾一个「⌄」列出来。
    #[allow(clippy::too_many_arguments)]
    fn render_repo_row(
        &self,
        ix: usize,
        repo: &RepoEntry,
        brief: &Brief,
        on: bool,
        current: &Option<RepoEntry>,
        home: &Option<WorkspaceKey>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let app = self.app.read(cx);
        let theme = cx.theme();
        let (fg, muted, selected, hover, warning, blue) = (
            theme.foreground,
            theme.muted_foreground,
            theme.sidebar_accent,
            theme.list_hover,
            theme.warning,
            theme.blue,
        );
        let name = app.repo_name(repo);
        let tab = self.tabs.iter().find(|tab| tab.entry.same_repo(repo));
        // 看着的是它的子仓库（单独打开的，或者在它里面进去的）：名字后面带上
        let inner: Option<SharedString> = match (on, current.as_ref()) {
            (true, Some(current)) if !repo.same_repo(current) => Some(app.repo_name(current)),
            (true, _) => tab.and_then(|tab| tab.view.read(cx).sub_title(cx)),
            _ => None,
        };
        let subs: Vec<String> = match on {
            true => self
                .scan
                .read(cx)
                .get(repo)
                .and_then(|scanned| scanned.subs.clone())
                .unwrap_or_default(),
            false => Vec::new(),
        };
        let (tip_title, tip_path) = (app.repo_tip(repo), SharedString::from(repo.path.clone()));
        let status = h_flex()
            .flex_none()
            .gap(px(7.))
            .text_size(ui::text_px(12.))
            .text_color(muted)
            .when(brief.changes > 0, |status| {
                status.child(
                    div()
                        .flex_none()
                        .h(px(18.))
                        .min_w(px(18.))
                        .px(px(5.))
                        .rounded(px(6.))
                        .bg(warning.opacity(0.15))
                        .text_color(warning)
                        .text_size(ui::text_px(11.5))
                        .line_height(px(18.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_center()
                        .child(brief.changes.to_string()),
                )
            })
            .when(brief.changes == 0 && brief.sub_changes, |status| {
                status.child(dot(warning))
            })
            .when(brief.ahead > 0, |status| {
                status.child(div().text_color(blue).child(format!("↑{}", brief.ahead)))
            })
            .when(brief.behind > 0, |status| {
                status.child(format!("↓{}", brief.behind))
            })
            .when(brief.busy, |status| {
                status.child(Spinner::new().with_size(px(12.)).color(blue))
            });
        let (open, menu_entry) = (repo.clone(), repo.clone());
        let (menu_app, menu_this, menu_home) =
            (self.app.clone(), cx.entity().downgrade(), home.clone());
        let main = h_flex()
            .id(("side-repo-main", ix))
            .flex_1()
            .min_w_0()
            .h_full()
            .gap(px(10.))
            .cursor_pointer()
            .child(ui::repo_chip(&name, 16., cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(5.))
                    .child(
                        div()
                            .flex_shrink(1.)
                            .min_w_0()
                            .truncate()
                            .when(on, |name| name.font_weight(FontWeight::MEDIUM))
                            .child(name.clone()),
                    )
                    .when_some(inner, |row, inner| {
                        row.child(
                            div()
                                .flex_shrink(2.)
                                .min_w_0()
                                .truncate()
                                .text_color(muted)
                                .child(format!("/ {inner}")),
                        )
                    }),
            )
            .child(status)
            .tooltip(move |window, cx| {
                ui::two_line_tip(tip_title.clone(), tip_path.clone(), window, cx)
            })
            .on_click(
                cx.listener(move |this, _, window, cx| this.open_in_side(open.clone(), window, cx)),
            );
        let more = (!subs.is_empty()).then(|| self.subs_button(ix, repo, &name, subs, current, cx));
        let has_more = more.is_some();
        h_flex()
            .id(("side-repo", ix))
            .flex_none()
            .w_full()
            .h(px(ROW_HEIGHT))
            .pl(px(10.))
            .pr(px(if has_more { 4. } else { 10. }))
            .gap(px(4.))
            .rounded(px(ROW_RADIUS))
            .text_size(ui::text_px(14.))
            .text_color(fg)
            .when(on, |row| row.bg(selected))
            .when(!on, |row| row.hover(|s| s.bg(hover)))
            .child(main)
            .children(more)
            .context_menu(move |menu, window, cx| {
                repo_menu(
                    menu,
                    menu_entry.clone(),
                    menu_home.as_ref(),
                    &menu_app,
                    &menu_this,
                    window,
                    cx,
                )
            })
            .into_any_element()
    }

    /// 当前仓库行尾的「⌄」：它自己和它的子仓库，点了打开。
    fn subs_button(
        &self,
        ix: usize,
        repo: &RepoEntry,
        name: &SharedString,
        subs: Vec<String>,
        current: &Option<RepoEntry>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (root, root_name, current) = (repo.clone(), name.clone(), current.clone());
        let this = cx.entity().downgrade();
        Button::new(("side-repo-subs", ix))
            .ghost()
            .xsmall()
            .icon(ui::icon_small(IconName::ChevronDown))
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
                                go.update(cx, |this, cx| this.open_in_side(to, window, cx))
                                    .ok();
                            }),
                    )
                    .separator();
                for relative in subs.iter() {
                    let entry = fr_git::repo_scan::sub_entry(&root, relative);
                    let on = current
                        .as_ref()
                        .is_some_and(|current| entry.same_repo(current));
                    let (name, path) = (
                        SharedString::from(fr_git::repo_scan::sub_name(relative).to_string()),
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
                        .on_click(move |_, window, cx| {
                            let entry = entry.clone();
                            go.update(cx, |this, cx| this.open_in_side(entry, window, cx))
                                .ok();
                        }),
                    );
                }
                menu
            })
    }
}

/// 一个仓库的右键菜单（左栏的仓库行）。
fn repo_menu(
    menu: PopupMenu,
    entry: RepoEntry,
    home: Option<&WorkspaceKey>,
    app: &Entity<AppState>,
    this: &WeakEntity<Workspace>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let (sessions, rename, split) = (this.clone(), this.clone(), this.clone());
    let path = entry.path.clone();
    let (for_sessions, for_rename, for_window) = (entry.clone(), entry.clone(), entry.clone());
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
    let add = fr_ui::ws_links::plain_add(app);
    let menu = fr_ui::ws_links::context_items(menu, app, &entry, home, true, &add, window, cx)
        .separator()
        .item(
            PopupMenuItem::new(tr("在新窗口打开")).on_click(move |_, _, cx| {
                split
                    .update(cx, |this, cx| {
                        let files = this.side(cx) == Some(Side::Files);
                        let host = this.host.clone();
                        this.open_window(host, Some((for_window.clone(), files)), cx);
                    })
                    .ok();
            }),
        )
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
        );
    fr_ui::mapping::entry_items(menu, app, &entry, cx)
}
