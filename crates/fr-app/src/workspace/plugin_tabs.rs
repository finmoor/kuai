//! 插件的页面在标题栏上的一组标签（「远程」之后）：图标加名字，放不下的先只留图标，再收进「更多页面」；右键
//! 在新窗口打开、插件设置、停用、卸载插件。没有页面时整组不出现。页面本身见 `plugin_page.rs`。

use std::cell::Cell;
use std::rc::Rc;

use fr_front::view::{Fit, ViewTab, fit};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};

use super::bar::segment;
use super::*;
use crate::plugin_host::HostPlugins;
use crate::plugin_page::{PageEvent, PluginPage, host_tabs, menu_icon};
use crate::plugin_view::parts;

/// 「更多页面」按钮占多宽（连同空隙）
const MORE: f32 = 34.;
/// 右边至少空这么多，留着拖窗口
const SPARE: f32 = 40.;

/// 标题栏上量到的：各在哪、多宽。
#[derive(Default)]
pub(super) struct BarFit {
    /// 标题栏放东西的那一块
    pub(super) bar: Gauge,
    /// 各页的标签，连同插件的、能关的
    pub(super) pages: Gauge,
    /// 插件的这一组
    pub(super) group: Gauge,
    /// 主机的连接
    pub(super) links: Gauge,
    /// 能关的标签（设置、管理主机）
    pub(super) admin: Gauge,
    /// 右边的（更新小牌、设置）
    pub(super) tail: Gauge,
    /// 右边里头更新小牌占的，连同它的空隙；没有是 0
    pub(super) pill: Cell<f32>,
}

/// 量到的左边和宽。
pub(super) type Gauge = Rc<Cell<(f32, f32)>>;

/// 量它所在的那一块（要是 `.relative()` 的）；变了等这一帧画完再画一次。
pub(super) fn gauge(slot: &Gauge, workspace: WeakEntity<Workspace>) -> impl IntoElement + use<> {
    let slot = slot.clone();
    canvas(
        move |bounds, window, cx| {
            let now = (
                f32::from(bounds.origin.x).round(),
                f32::from(bounds.size.width).round(),
            );
            if slot.replace(now) != now {
                window.defer(cx, move |_, cx| {
                    workspace.update(cx, |_, cx| cx.notify()).ok();
                });
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

impl Workspace {
    /// 打开插件的页面 `key`（`插件/编号`）；`item` 是左栏的哪一项，没给的停在上次那一项。
    pub(crate) fn show_plugin(
        &mut self,
        key: &str,
        item: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let from = self.here(cx);
        let open = (self.plugin_page.as_ref()).map(|(page, _)| page.clone());
        let open = open.filter(|page| page.read(cx).is(&self.host, key));
        self.plugin_key = key.to_string();
        match (open, item) {
            (Some(page), Some(item)) => {
                page.update(cx, |page, cx| page.select(&item, window, cx));
            }
            (Some(_), None) => {}
            (None, item) => self.open_plugin(item.unwrap_or_default(), window, cx),
        }
        self.show_page_from(from, Page::Plugin, window, cx);
    }

    /// 建显示着的那个页面（[`Self::plugin_key`]）。
    pub(super) fn open_plugin(
        &mut self,
        item: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (app, board) = (self.app.clone(), self.board.clone());
        let (host, key) = (self.host.clone(), self.plugin_key.clone());
        let page = cx.new(|cx| PluginPage::new(&app, &board, &host, &key, item, window, cx));
        let watch = cx.subscribe_in(&page, window, |this, _, event, window, cx| match event {
            PageEvent::Picked { from } => {
                if !this.traveling && !from.is_empty() {
                    let nav = this.plugin_nav(from.clone());
                    this.history.remember(nav);
                }
                cx.notify();
            }
            PageEvent::Manage => {
                this.open_host_section(crate::manager::Section::Plugins, window, cx)
            }
        });
        self.plugin_page = Some((page, watch));
    }

    /// 在左栏的 `item` 上的那一步。
    pub(super) fn plugin_nav(&self, item: String) -> Nav {
        Nav::Plugin {
            host: self.host.clone(),
            key: self.plugin_key.clone(),
            item,
        }
    }

    /// 标题栏上的那一组；没有页面的是 None。`narrow`：窗口窄，都只留图标。
    pub(super) fn render_plugin_tabs(
        &mut self,
        narrow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        // 断线重连时标签留着；停用的主机没有
        let app = self.app.read(cx);
        if app.live_conn(&self.host).is_some() {
            let mut tabs = host_tabs(app, &self.host, "page");
            tabs.retain(|tab| tab.bar);
            self.plugin_tabs = (self.host.clone(), tabs);
        } else if self.plugin_tabs.0 != self.host
            || matches!(app.status(&self.host), fr_ui::app_state::ConnStatus::Idle)
        {
            self.plugin_tabs = Default::default();
        }
        let tabs = self.plugin_tabs.1.clone();
        if tabs.is_empty() {
            return None;
        }
        // 右键菜单要知道它有没有设置：先读着
        HostPlugins::of(&self.app.clone(), &self.host.clone(), cx);
        let shown = self.page == Page::Plugin && !self.showing_settings;
        let on = tabs
            .iter()
            .position(|tab| shown && tab.key == self.plugin_key);
        let name = |tab: &ViewTab| {
            let style = window.text_style();
            let run = TextRun {
                len: tab.name.len(),
                ..style.to_run(tab.name.len())
            };
            let size = ui::text_px(13.5).to_pixels(window.rem_size());
            let text = SharedString::from(tab.name.clone());
            f32::from((window.text_system().shape_line(text, size, &[run], None)).width)
        };
        // 图标 16、空隙 7、两边各 11；只有图标的两边各 9。另有格子之间的 2
        let bare = 16. + 18. + 2.;
        let widths: Vec<(f32, f32)> = (tabs.iter())
            .map(|tab| match narrow {
                true => (bare, bare),
                false => (name(tab).ceil() + 16. + 7. + 22. + 2., bare),
            })
            .collect();
        let room = self.plugin_room();
        let fits = fit(&widths, on, room, MORE);
        let mut group = h_flex()
            .relative()
            .flex_none()
            .gap(px(2.))
            .child(gauge(&self.bar_fit.group, cx.entity().downgrade()));
        let mut hidden: Vec<(usize, ViewTab, bool)> = Vec::new();
        for (index, (tab, fit)) in tabs.into_iter().zip(fits).enumerate() {
            let selected = on == Some(index);
            match fit {
                Fit::Hidden => hidden.push((index, tab, selected)),
                fit => {
                    let bare = narrow || fit == Fit::Icon;
                    let tab = self.render_plugin_tab(index, tab, selected, bare, cx);
                    group = group.child(tab);
                }
            }
        }
        if !hidden.is_empty() {
            group = group.child(self.render_more_pages(hidden, cx));
        }
        Some(group)
    }

    /// 这一组能占多宽。还没量过的当作放得下。
    fn plugin_room(&self) -> f32 {
        let fit = &self.bar_fit;
        let ((bar, whole), (left, _), (_, tail)) = (fit.bar.get(), fit.group.get(), fit.tail.get());
        if whole == 0. || left == 0. {
            return f32::MAX;
        }
        let admin = match self.showing_settings || self.page == Page::Servers {
            true => fit.admin.get().1 + 2.,
            false => 0.,
        };
        let links = match self.links.is_empty() {
            true => 0.,
            false => fit.links.get().1 + 2.,
        };
        bar + whole - left - links - admin - tail - SPARE
    }

    /// 更新小牌（带字的宽 `full`）放不放得下字：插件的页面都收进「…」还放不下的只留图标。
    pub(super) fn pill_fits(&self, full: f32) -> bool {
        let fit = &self.bar_fit;
        let ((bar, whole), (left, pages), (_, tail)) =
            (fit.bar.get(), fit.pages.get(), fit.tail.get());
        if whole == 0. || left == 0. {
            return true;
        }
        let spare = match self.plugin_tabs.1.is_empty() {
            true => 0.,
            false => (fit.group.get().1 - MORE).max(0.),
        };
        let used = left - bar + pages - spare + tail - fit.pill.get();
        used + full + SPARE <= whole
    }

    fn render_plugin_tab(
        &self,
        index: usize,
        tab: ViewTab,
        selected: bool,
        bare: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let color = match selected {
            true => theme.link,
            false => theme.muted_foreground,
        };
        let (key, tip) = (tab.key.clone(), SharedString::from(tab.name.clone()));
        let (app, host, plugin, page) = (
            self.app.clone(),
            self.host.clone(),
            tab.plugin.clone(),
            tab.key.clone(),
        );
        segment(("page-plugin", index), selected, cx)
            .test_support()
            .px(px(if bare { 9. } else { 11. }))
            .child(parts::mark(&tab.icon, 16., color))
            .when(!bare, |seg| seg.child(tab.name.clone()))
            .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.page != Page::Plugin || this.plugin_key != key || this.showing_settings {
                    this.show_plugin(&key, None, window, cx);
                }
            }))
            .context_menu(move |menu, _, cx| {
                tab_menu(menu, &app, &host, plugin.clone(), page.clone(), cx)
            })
    }

    /// 「更多页面」：放不下的。看着的那一页也收着时，按钮替它亮着。
    fn render_more_pages(
        &self,
        hidden: Vec<(usize, ViewTab, bool)>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (act, muted, current) = (theme.link, theme.muted_foreground, theme.sidebar_accent);
        let inside = (hidden.iter().find(|(.., on)| *on)).map(|(_, tab, _)| tab.icon.clone());
        let icon = match &inside {
            Some(icon) => parts::mark(icon, 16., act),
            None => (Icon::new(IconName::Ellipsis).size(px(16.)))
                .text_color(muted)
                .into_any_element(),
        };
        let this = cx.entity().downgrade();
        Button::new("page-plugin-more")
            .ghost()
            .h(px(30.))
            .w(px(32.))
            .rounded(px(8.))
            .when(inside.is_some(), |button| button.bg(current))
            .tooltip(tr("更多页面"))
            .child(icon)
            .dropdown_menu(move |menu, _, _| {
                let mut menu = menu.min_w(px(180.));
                for (index, tab, on) in &hidden {
                    let index = *index;
                    let (this, key) = (this.clone(), tab.key.clone());
                    let tab = tab.clone();
                    let row = move |_: &mut Window, cx: &mut App| {
                        h_flex()
                            .id(("page-more", index))
                            .test_support()
                            .gap(px(8.))
                            .child(menu_icon(&tab, cx))
                            .child(tab.name.clone())
                    };
                    menu = menu.item(PopupMenuItem::element(row).checked(*on).on_click(
                        move |_, window, cx| {
                            this.update(cx, |this, cx| this.show_plugin(&key, None, window, cx))
                                .ok();
                        },
                    ));
                }
                menu
            })
    }
}

/// 标签的右键菜单。
fn tab_menu(
    menu: PopupMenu,
    app: &Entity<AppState>,
    host: &str,
    plugin: String,
    page: String,
    cx: &mut App,
) -> PopupMenu {
    let at = host.to_string();
    let menu = menu.item(
        PopupMenuItem::new(tr("在新窗口打开")).on_click(move |_, _, cx| {
            let first = crate::windows::First::Plugin(page.clone());
            let host = at.clone();
            cx.defer(move |cx| crate::windows::open(host, Some(first), None, cx));
        }),
    );
    match has_items(app, host, &plugin, cx) {
        true => plugin_items(menu.separator(), app, host, plugin, cx),
        false => menu,
    }
}

/// [`plugin_items`] 里有没有东西：随 Kuai 提供、又没有设置的没有。
pub(crate) fn has_items(app: &Entity<AppState>, host: &str, plugin: &str, cx: &mut App) -> bool {
    let plugins = HostPlugins::of(app, host, cx);
    (plugins.read(cx).row(plugin))
        .is_some_and(|row| row.settings.is_some() || row.disable || row.remove.is_some())
}

/// 菜单里对页面所属的插件能做的：设置、停用、卸载。标签的右键菜单、页面右上角的「更多」都用它。
pub(crate) fn plugin_items(
    mut menu: PopupMenu,
    app: &Entity<AppState>,
    host: &str,
    plugin: String,
    cx: &mut App,
) -> PopupMenu {
    let plugins = HostPlugins::of(app, host, cx);
    let (settings, disable, remove) = (plugins.read(cx).row(&plugin))
        .map_or((false, false, false), |row| {
            (row.settings.is_some(), row.disable, row.remove.is_some())
        });
    if settings {
        let (plugins, plugin) = (plugins.clone(), plugin.clone());
        menu = menu.item(
            PopupMenuItem::new(tr("插件设置…")).on_click(move |_, window, cx| {
                plugins.update(cx, |plugins, cx| {
                    plugins.settings_dialog(&plugin, None, window, cx)
                })
            }),
        );
    }
    if disable {
        let (plugins, plugin) = (plugins.clone(), plugin.clone());
        menu = menu.item(
            PopupMenuItem::new(tr("停用插件")).on_click(move |_, window, cx| {
                plugins.update(cx, |plugins, cx| {
                    plugins.disable(plugin.clone(), window, cx)
                })
            }),
        );
    }
    if remove {
        let text = |_: &mut Window, cx: &mut App| {
            div()
                .id("plugin-page-remove")
                .test_support()
                .text_color(cx.theme().danger)
                .child(tr("卸载插件…"))
        };
        menu = menu.item(PopupMenuItem::element(text).on_click(move |_, window, cx| {
            plugins.update(cx, |plugins, cx| plugins.remove_dialog(&plugin, window, cx))
        }));
    }
    menu
}

/// 当前窗口跳到主机 `key` 上插件说的那一样（登记给 [`fr_ui::hooks::Hooks::plugin_open`]）：会话、文件、
/// 插件的页面。窗口看的是别的主机时先换过去。
pub(crate) fn plugin_open(
    key: &str,
    open: fr_core::plugins::Open,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(at) = crate::windows::of(window.window_handle(), cx) else {
        return;
    };
    let (this, host) = (at.workspace, key.to_string());
    window.defer(cx, move |window, cx| {
        this.update(cx, |this, cx| this.follow_plugin(host, open, window, cx))
            .ok();
    });
}

/// 到主机 `key` 的插件页里的一处（登记给 [`fr_ui::hooks::Hooks::plugin_place`]）。
pub(crate) fn plugin_place(key: &str, place: PluginPlace, window: &mut Window, cx: &mut App) {
    let Some(at) = crate::windows::of(window.window_handle(), cx) else {
        return;
    };
    let (this, host) = (at.workspace, key.to_string());
    window.defer(cx, move |window, cx| {
        this.update(cx, |this, cx| {
            this.show_plugin_place(host, place, window, cx)
        })
        .ok();
    });
}

/// 往主机 `key` 的会话里插一段字（登记给 [`fr_ui::hooks::Hooks::plugin_insert`]）；`stay` 是不跳过去。
pub(crate) fn plugin_insert(
    key: &str,
    insert: fr_core::plugins::Insert,
    stay: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(at) = crate::windows::of(window.window_handle(), cx) else {
        return;
    };
    let id = TermId {
        machine: key.to_string(),
        term: insert.session,
    };
    window.defer(cx, move |window, cx| {
        (at.workspace)
            .update(cx, |this, cx| {
                this.insert_text(id, insert.text, stay, window, cx)
            })
            .ok();
    });
}

impl Workspace {
    /// 这台电脑的会话 `term` 已经列着了。
    #[cfg(test)]
    pub(crate) fn lists(&self, term: &str, cx: &App) -> bool {
        let id = TermId {
            machine: LOCAL.to_string(),
            term: term.to_string(),
        };
        self.board.read(cx).row(&id).is_some()
    }

    /// 显示成对话的接在草稿后面，别的由 kuaid 插进终端。
    fn insert_text(
        &mut self,
        id: TermId,
        text: String,
        stay: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let failed = |text: &str, window: &mut Window, cx: &mut App| {
            window.push_notification(fr_ui::failure::from_text(text), cx)
        };
        let board = self.board.read(cx);
        let (Some(row), Some(conn)) = (board.row(&id), board.conn(&id.machine)) else {
            return failed(tr("会话已结束，未能插入文字"), window, cx);
        };
        if !stay {
            if id.machine != self.host {
                self.adopt_host(id.machine.clone(), window, cx);
            }
            self.go_to_terminal(&row, window, cx);
        }
        if self.overview.read(cx).shows_talk(&row, cx) {
            return fr_chat::chat::append(&id, &text, window, cx);
        }
        let call = conn.session_insert(&id.term, &text);
        cx.spawn_in(window, async move |_, cx| {
            if let Err(err) = call.await {
                cx.update(|window, cx| failed(&format!("{err:#}"), window, cx))
                    .ok();
            }
        })
        .detach();
    }

    fn follow_plugin(
        &mut self,
        host: String,
        open: fr_core::plugins::Open,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if host != self.host {
            self.adopt_host(host.clone(), window, cx);
        }
        if !open.session.is_empty() {
            let id = TermId {
                machine: host,
                term: open.session,
            };
            let Some(row) = self.board.read(cx).row(&id) else {
                let note = fr_ui::failure::from_text(tr("会话已结束"));
                return window.push_notification(note, cx);
            };
            self.go_to_terminal(&row, window, cx);
        } else if !open.file.is_empty() {
            let dir = fr_core::term_link::parent_dir(&open.file);
            let server = (host != LOCAL).then_some(host);
            let entry = fr_ui::open_dir::entry(server, &dir);
            self.open_session_path(&entry, open.file, None, false, window, cx);
        } else if !open.page.is_empty() {
            self.show_plugin(&open.page, None, window, cx);
        }
    }
}
