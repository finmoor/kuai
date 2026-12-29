//! 插件的页面（清单的 `[[page]]`）：左栏、页头、内容，打不开时说为什么（设计见
//! `docs/design/native-chat/design-demos/plugin-pages.html`）。标题栏上那一组标签在 `workspace/plugin_tabs.rs`。
//!
//! 显示着才开着：换到别的页就丢掉，回来再开，接着看原来那一项（[`Remembered`]）。

use std::collections::{HashMap, HashSet};

use fr_core::i18n::tr;
use fr_core::tf;
use fr_front::view::{ViewItem, ViewTab, blocked, tabs};
use fr_term::term_board::TermBoard;
use fr_ui::app_state::AppState;
use fr_ui::side_split::{self, DragSide};
use fr_ui::ui::{self, Faces as _};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::plugin_host::HostPlugins;
use crate::plugin_view::{At, Drafts, Moved, PluginView, parts};
use crate::workspace::{has_items, plugin_items};

/// 各台主机的各个页面（主机、`插件/编号`）上次的样子：从别的页回来接着看。
#[derive(Default)]
struct Remembered(HashMap<(String, String), Kept>);

#[derive(Default)]
struct Kept {
    /// 停在左栏哪一项
    item: String,
    /// 有没有左栏：先留着位置，内容到了不跳
    side: bool,
    /// 写了一半的表单
    drafts: Drafts,
}

impl Global for Remembered {}

/// 页面要工作区做的事。
pub enum PageEvent {
    /// 点了左栏的一项（后退、前进记一步）：原来在哪一项
    Picked { from: String },
    /// 「管理插件…」
    Manage,
}

pub struct PluginPage {
    app: Entity<AppState>,
    /// 哪台主机
    host: String,
    /// `插件/编号`
    key: String,
    /// 打开着的；停用了、卸掉了是 None
    view: Option<(ViewTab, Entity<PluginView>, Subscription)>,
    plugins: Entity<HostPlugins>,
    /// 左栏收着的
    shut: HashSet<String>,
    side_scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PageEvent> for PluginPage {}

impl PluginPage {
    /// 打开主机 `host` 上的页面 `key`；`item` 空着是上次停的那一项。
    pub fn new(
        app: &Entity<AppState>,
        board: &Entity<TermBoard>,
        host: &str,
        key: &str,
        item: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let plugins = HostPlugins::of(app, host, cx);
        let subscriptions = vec![
            // 插件启用、停用了，这一页跟着开、关（主机推来的先到终端列表）
            cx.observe_in(app, window, |this, _, window, cx| this.sync(window, cx)),
            cx.observe_in(board, window, |this, _, window, cx| this.sync(window, cx)),
            cx.observe_in(&plugins, window, |this, _, window, cx| {
                this.sync(window, cx);
                cx.notify()
            }),
        ];
        cx.on_release(|this: &mut Self, cx| {
            if let Some((_, view, _)) = &this.view {
                let drafts = view.update(cx, |view, cx| view.take_drafts(cx));
                this.remember(|kept| kept.drafts = drafts, cx);
            }
        })
        .detach();
        let mut this = Self {
            app: app.clone(),
            host: host.to_string(),
            key: key.to_string(),
            view: None,
            plugins,
            shut: HashSet::new(),
            side_scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        if !item.is_empty() {
            this.remember(|kept| kept.item = item, cx);
        }
        this.sync(window, cx);
        this
    }

    /// 是不是主机 `host` 上的页面 `key`。
    pub fn is(&self, host: &str, key: &str) -> bool {
        self.host == host && self.key == key
    }

    /// 有内容可看：打开着，或者能说出为什么没打开。没连上主机、从没打开过的没有。
    pub fn has_view(&self, cx: &App) -> bool {
        self.view.is_some() || self.app.read(cx).live_conn(&self.host).is_some()
    }

    /// 左栏选着哪一项。
    pub fn item(&self, cx: &App) -> String {
        match &self.view {
            Some((_, view, _)) => view.read(cx).chosen().to_string(),
            None => String::new(),
        }
    }

    fn remember(&self, edit: impl FnOnce(&mut Kept), cx: &mut App) {
        let at = (self.host.clone(), self.key.clone());
        edit(cx.default_global::<Remembered>().0.entry(at).or_default());
    }

    fn remembered(&self, cx: &App) -> (String, bool) {
        let at = (self.host.clone(), self.key.clone());
        (cx.try_global::<Remembered>())
            .and_then(|kept| kept.0.get(&at))
            .map(|kept| (kept.item.clone(), kept.side))
            .unwrap_or_default()
    }

    /// 标签在就开着，不在了就关掉、问一次是为什么。
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = page_tab(&self.app, &self.host, &self.key, cx);
        // 断线了：画面留着，等重新连上
        if tab.is_none() && self.app.read(cx).live_conn(&self.host).is_none() {
            return;
        }
        let now = self.view.as_ref().map(|(tab, ..)| tab.clone());
        if now == tab {
            return;
        }
        match tab {
            Some(tab) => {
                let item = self.remembered(cx).0;
                // 同一个页面换了名字、图标：留着开着的
                if let Some((old, ..)) = &mut self.view {
                    *old = tab;
                    return cx.notify();
                }
                let (app, host) = (self.app.clone(), self.host.clone());
                let opened = tab.clone();
                let mut drafts = Drafts::new();
                self.remember(|kept| drafts = std::mem::take(&mut kept.drafts), cx);
                let view = cx.new(|cx| {
                    PluginView::new(&app, &host, opened, At::Page, item, window, cx)
                        .with_drafts(drafts)
                });
                let moved = cx.subscribe(&view, |this, view, _: &Moved, cx| {
                    let drawn = (view.read(cx).drawn())
                        .map(|drawn| (drawn.item.clone(), !drawn.side.is_empty()));
                    if let Some((item, side)) = drawn {
                        let write = |kept: &mut Kept| {
                            kept.side = side;
                            if !item.is_empty() {
                                kept.item = item;
                            }
                        };
                        this.remember(write, cx);
                    }
                    cx.notify();
                });
                self.view = Some((tab, view, moved));
            }
            None => {
                self.view = None;
                self.plugins.update(cx, |plugins, cx| plugins.load(cx));
            }
        }
        cx.notify();
    }

    /// 选左栏的一项。
    pub fn select(&mut self, item: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, view, _)) = &self.view {
            view.update(cx, |view, cx| view.select(item, window, cx));
        }
    }

    fn pick(&mut self, item: &str, window: &mut Window, cx: &mut Context<Self>) {
        let from = self.item(cx);
        if from != item {
            self.select(item, window, cx);
            cx.emit(PageEvent::Picked { from });
        }
    }

    fn retry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, view, _)) = &self.view {
            view.update(cx, |view, cx| view.start(window, cx));
        }
    }

    fn render_side(
        &self,
        items: &[ViewItem],
        chosen: &str,
        stale: bool,
        width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let panel = theme.sidebar;
        let mut rows: Vec<AnyElement> = Vec::new();
        for (index, (depth, item)) in parts::flat(items, &self.shut).into_iter().enumerate() {
            if !item.head.is_empty() {
                rows.push(parts::side_head(index == 0, &item.head, cx).into_any_element());
            }
            let on = !item.id.is_empty() && item.id == chosen;
            let closed = self.shut.contains(&item.key);
            let (key, id) = (item.key.clone(), item.id.clone());
            let fold = cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                if !this.shut.remove(&key) {
                    this.shut.insert(key.clone());
                }
                cx.notify();
            });
            let pick = cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| {
                this.pick(&id, window, cx)
            });
            rows.push(parts::side_row(
                index, depth, item, on, closed, fold, pick, cx,
            ));
        }
        v_flex()
            .relative()
            .flex_none()
            .w(px(width))
            .h_full()
            .bg(panel)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        v_flex()
                            .id("plugin-side-list")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.side_scroll)
                            .pt(px(8.))
                            .px(px(8.))
                            .pb(px(12.))
                            .when(stale, |el| el.opacity(0.5))
                            .children(rows),
                    )
                    .vertical_scrollbar(&self.side_scroll),
            )
            .child(side_split::handle("plugin-side-split", &self.app))
            .into_any_element()
    }

    fn render_head(&self, tab: &ViewTab, view: &Entity<PluginView>, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let dim = ui::tones(cx).dim;
        let shown = view.read(cx);
        let title = shown.drawn().map_or(String::new(), |now| now.title.clone());
        let web = shown.has_web() && shown.error().is_none();
        let name = |text: String| {
            ui::clipped("plugin-title", text.clone())
                .aria_label(text)
                .test_support()
                .font_weight(FontWeight::MEDIUM)
        };
        let buttons = view.update(cx, |view, cx| view.render_buttons(cx));
        let more = has_items(&self.app, &self.host, &tab.plugin, cx);
        h_flex()
            .flex_none()
            .w_full()
            .h(px(48.))
            .pl(px(20.))
            .pr(px(12.))
            .gap(px(8.))
            .text_size(ui::text_px(14.))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(8.))
                    .child(parts::mark(&tab.icon, 16., muted))
                    .map(|crumb| match title.is_empty() {
                        true => crumb.child(name(tab.name.clone())),
                        false => crumb
                            .child(
                                ui::clipped("plugin-page-name", tab.name.clone())
                                    .flex_none()
                                    .max_w(px(240.))
                                    .text_color(muted),
                            )
                            .child(div().flex_none().text_color(dim).child("/"))
                            .child(name(title)),
                    }),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(6.))
                    .children(buttons)
                    .when(web, |tools| {
                        let (reload, open) = (view.clone(), view.clone());
                        tools
                            .child(
                                ui::head_button("plugin-web-reload", IconName::RotateCw, false, cx)
                                    .test_support()
                                    .tooltip(|window, cx| ui::tip(tr("重新加载"), window, cx))
                                    .on_click(move |_, _, cx| {
                                        reload.update(cx, |view, cx| view.reload_web(cx))
                                    }),
                            )
                            .child(
                                ui::head_button(
                                    "plugin-web-open",
                                    IconName::ExternalLink,
                                    false,
                                    cx,
                                )
                                .test_support()
                                .tooltip(|window, cx| ui::tip(tr("在浏览器中打开"), window, cx))
                                .on_click(move |_, window, cx| {
                                    open.update(cx, |view, cx| view.open_outside(window, cx))
                                }),
                            )
                    })
                    .when(more, |tools| tools.child(self.more_button(&tab.plugin))),
            )
    }

    /// 「更多」：这个插件的设置、停用、卸载。
    fn more_button(&self, plugin: &str) -> impl IntoElement + use<> {
        let (app, host) = (self.app.clone(), self.host.clone());
        let plugin = plugin.to_string();
        Button::new("plugin-page-more")
            .ghost()
            .size(px(28.))
            .icon(ui::icon(IconName::Ellipsis))
            .tooltip(tr("更多"))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                plugin_items(menu.min_w(px(140.)), &app, &host, plugin.clone(), cx)
            })
    }

    fn manage_button(&self, cx: &mut Context<Self>) -> Button {
        ui::note_button(Button::new("plugin-manage").secondary(), tr("管理插件…"))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(PageEvent::Manage)))
    }

    /// 没打开：起不来，或者插件说为什么（多半是还没填设置）。
    fn render_failed(&self, tab: &ViewTab, why: &str, cx: &mut Context<Self>) -> AnyElement {
        let title = tf!("无法打开「{name}」", name = tab.name.as_str());
        let plugins = self.plugins.read(cx);
        let settings = (plugins.row(&tab.plugin)).is_some_and(|row| row.settings.is_some());
        let (name, logged) = (tab.plugin.clone(), tab.plugin.clone());
        let retry = ui::note_button(Button::new("plugin-retry").secondary(), tr("重试"))
            .primary()
            .on_click(cx.listener(|this, _, window, cx| this.retry(window, cx)));
        parts::notes(IconName::TriangleAlert, title, "", why, cx)
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(retry)
                    .when(settings, |row| {
                        row.child(
                            ui::note_button(
                                Button::new("plugin-page-settings").secondary(),
                                tr("插件设置…"),
                            )
                            .on_click(cx.listener(
                                move |this, _, window, cx| this.settings(&name, window, cx),
                            )),
                        )
                    })
                    .child(
                        ui::note_button(Button::new("plugin-page-log").secondary(), tr("查看日志"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                crate::plugin_log::open(&this.app, &this.host, &logged, window, cx)
                            })),
                    )
                    .child(self.manage_button(cx)),
            )
            .into_any_element()
    }

    /// 从这里打开的设置框关了：改没改都再试一次。
    fn settings(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let after = std::rc::Rc::new(move |window: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| this.retry(window, cx)).ok();
        });
        self.plugins.update(cx, |plugins, cx| {
            plugins.settings_dialog(name, Some(after), window, cx)
        });
    }

    /// 停用了、文件变了、卸掉了。
    fn render_blocked(&self, cx: &mut Context<Self>) -> AnyElement {
        let name = self.key.split('/').next().unwrap_or_default().to_string();
        let plugins = self.plugins.read(cx);
        let Some(list) = plugins.plugins() else {
            let Some(err) = plugins.error() else {
                return div().size_full().into_any_element();
            };
            let title = tf!("读取失败：{err}", err);
            return parts::notes(IconName::TriangleAlert, title, "", "", cx).into_any_element();
        };
        let why = blocked(list, &name);
        let can = plugins.row(&name).is_some_and(|row| row.enable.is_some());
        let icon = match why.look.as_str() {
            "changed" => IconName::ShieldAlert,
            "broken" => IconName::TriangleAlert,
            _ => IconName::Unplug,
        };
        let action = SharedString::from(why.action.clone());
        parts::notes(icon, why.title, &why.text, "", cx)
            .child(
                h_flex()
                    .gap(px(8.))
                    .when(can && !action.is_empty(), |row| {
                        row.child(
                            ui::note_button(Button::new("plugin-page-enable").secondary(), action)
                                .primary()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    (this.plugins).update(cx, |plugins, cx| {
                                        plugins.enable_dialog(&name, window, cx)
                                    })
                                })),
                        )
                    })
                    .child(self.manage_button(cx)),
            )
            .into_any_element()
    }

    /// 正在启动插件。
    fn render_starting(&self, plugin: &str, slow: bool, cx: &App) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        h_flex()
            .size_full()
            .justify_center()
            .when(slow, |el| {
                el.gap(px(9.))
                    .text_size(ui::text_px(13.))
                    .text_color(muted)
                    .child(fr_ui::marks::sticks(15.))
                    .child(tf!("正在启动插件 {name}…", name = plugin))
            })
            .into_any_element()
    }

    /// 插件退出了、正在重新启动：画面留着，底下说一声。
    fn render_restarting(&self, trying: &str, cx: &App) -> Div {
        let theme = cx.theme();
        h_flex()
            .flex_none()
            .h(px(44.))
            .mx(px(12.))
            .mb(px(12.))
            .px(px(14.))
            .gap(px(10.))
            .rounded(px(12.))
            .card_face(cx)
            .text_size(ui::text_px(13.))
            .child(fr_ui::marks::sticks(15.))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("插件已退出，正在重新启动…")),
            )
            .child(
                div()
                    .text_color(theme.muted_foreground)
                    .child(trying.to_string()),
            )
    }
}

impl Render for PluginPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = h_flex()
            .id("plugin-page")
            .test_support()
            .size_full()
            .items_start()
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<DragSide>, window, cx| {
                    side_split::drag(&this.app, event, window, cx);
                    cx.notify();
                }),
            );
        let Some((tab, view, _)) = &self.view else {
            return root.child(self.render_blocked(cx));
        };
        let (tab, view) = (tab.clone(), view.clone());
        let (drawn, error, stale, slow) = {
            let view = view.read(cx);
            let stale = !view.ready();
            let error = view.error().map(str::to_string);
            (view.drawn().cloned(), error, stale, view.slow())
        };
        let vw = f32::from(window.viewport_size().width);
        let layout = self.app.read(cx).settings.layout;
        let sided = match &drawn {
            Some(drawn) => !drawn.side.is_empty(),
            None => self.remembered(cx).1,
        };
        let side = (sided && !layout.sidebar_collapsed).then(|| {
            let items = drawn.as_ref().map_or(&[][..], |drawn| &drawn.side);
            let chosen = view.read(cx).chosen().to_string();
            let width = side_split::sidebar_open(&layout, vw);
            self.render_side(items, &chosen, stale, width, cx)
        });
        let head = self.render_head(&tab, &view, cx);
        let main = match (&error, &drawn) {
            (Some(why), _) => self.render_failed(&tab, why, cx),
            (None, None) => self.render_starting(&tab.plugin, slow, cx),
            (None, Some(_)) => view.clone().into_any_element(),
        };
        let trying = (drawn.as_ref())
            .filter(|drawn| drawn.attempt > 0 && error.is_none())
            .map(|drawn| self.render_restarting(&drawn.trying, cx));
        root.children(side).child(
            v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(head)
                .child(div().flex_1().min_h_0().w_full().child(main))
                .children(trying),
        )
    }
}

/// 主机 `host` 上的页面（`kind` 是 `page`）、面板（`panel`）；没连着、认不得插件的没有。
pub fn host_tabs(app: &AppState, host: &str, kind: &str) -> Vec<ViewTab> {
    (app.live_conn(host))
        .filter(|conn| conn.can(fr_core::protocol::CAP_PLUGINS))
        .map(|conn| tabs(&conn.hello.machine, kind))
        .unwrap_or_default()
}

fn page_tab(app: &Entity<AppState>, host: &str, key: &str, cx: &App) -> Option<ViewTab> {
    (host_tabs(app.read(cx), host, "page").into_iter()).find(|tab| tab.key == key)
}

/// 图标，给菜单用。
pub fn menu_icon(tab: &ViewTab, cx: &App) -> AnyElement {
    match tab.icon.is_empty() {
        true => Icon::new(IconName::Package)
            .size(px(15.))
            .into_any_element(),
        false => parts::mark(&tab.icon, 15., cx.theme().muted_foreground),
    }
}
