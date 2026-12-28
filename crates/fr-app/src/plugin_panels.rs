//! 会话详情里插件的面板（清单的 `[[panel]]`）：一个一节，标题点了收起，收起的不开着（收起过哪些记在设置里）。
//! 内容同插件的页面（`plugin_view.rs`），只是窄。
//!
//! 详情面板关了、换了会话、离开会话页，都丢掉重来（[`PluginPanels::show`]）。

use fr_core::i18n::tr;
use fr_core::tf;
use fr_front::view::ViewTab;
use fr_ui::app_state::AppState;
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::plugin_page::host_tabs;
use crate::plugin_view::{At, Moved, PluginView};

struct Panel {
    tab: ViewTab,
    /// 收起的是 None
    view: Option<(Entity<PluginView>, Subscription)>,
}

pub struct PluginPanels {
    app: Entity<AppState>,
    /// 对着哪台主机的哪个会话
    at: Option<(String, String)>,
    list: Vec<Panel>,
}

impl PluginPanels {
    pub fn new(app: &Entity<AppState>) -> Self {
        Self {
            app: app.clone(),
            at: None,
            list: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// 不显示了：各个面板都关掉。
    pub fn close(&mut self) {
        self.at = None;
        self.list.clear();
    }

    /// 要显示主机上哪个会话的面板（画详情面板以前叫）；None 是没显示着。
    pub fn show(
        &mut self,
        at: Option<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.at != at {
            self.list.clear();
            self.at = at;
        }
        let Some((host, session)) = self.at.clone() else {
            return;
        };
        let app = self.app.read(cx);
        // 断线了：内容留着，等重新连上
        if app.live_conn(&host).is_none() {
            return;
        }
        let shut = app.settings.term_hub.shut_panels.clone();
        let mut old = std::mem::take(&mut self.list);
        for tab in host_tabs(self.app.read(cx), &host, "panel") {
            let kept = (old.iter().position(|one| one.tab == tab)).map(|at| old.remove(at));
            let mut panel = kept.unwrap_or(Panel { tab, view: None });
            if shut.contains(&panel.tab.key) {
                panel.view = None;
            } else if panel.view.is_none() {
                let (app, tab) = (self.app.clone(), panel.tab.clone());
                let (host, at) = (host.clone(), At::Panel(session.clone()));
                let view =
                    cx.new(|cx| PluginView::new(&app, &host, tab, at, String::new(), window, cx));
                let moved = cx.subscribe(&view, |_, _, _: &Moved, cx| cx.notify());
                panel.view = Some((view, moved));
            }
            self.list.push(panel);
        }
    }

    fn toggle(&mut self, key: &str, cx: &mut Context<Self>) {
        fold(&self.app, key, cx);
        cx.notify();
    }

    fn render_panel(&self, index: usize, panel: &Panel, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let key = panel.tab.key.clone();
        let (name, open) = (panel.tab.name.clone(), panel.view.is_some());
        let head = fold_head(("plugin-panel", index), name, open, cx)
            .test_support()
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(&key, cx)));
        let note = || {
            h_flex()
                .min_h(px(30.))
                .gap(px(8.))
                .text_size(ui::text_px(13.))
                .text_color(muted)
        };
        let body = panel.view.as_ref().map(|(view, _)| {
            let shown = view.read(cx);
            if let Some(err) = shown.error() {
                let retry = view.clone();
                let text = tf!("读取失败：{err}", err);
                return note()
                    .child(
                        ui::clipped_with_tip(("plugin-panel-error", index), text, err.to_string())
                            .test_support()
                            .flex_1(),
                    )
                    .child(
                        ui::icon_button(
                            ("plugin-panel-retry", index),
                            IconName::RotateCw,
                            false,
                            (26., 13.),
                            cx,
                        )
                        .test_support()
                        .tooltip(|window, cx| ui::tip(tr("重试"), window, cx))
                        .on_click(move |_, window, cx| {
                            retry.update(cx, |view, cx| view.start(window, cx))
                        }),
                    )
                    .into_any_element();
            }
            if shown.drawn().is_none() {
                return note()
                    .when(shown.slow(), |row| {
                        row.child(fr_ui::marks::sticks(15.)).child(tr("正在读取…"))
                    })
                    .into_any_element();
            }
            view.clone().into_any_element()
        });
        v_flex()
            .w_full()
            .when(index > 0, |part| part.mt(px(12.)))
            .child(head)
            .children(body)
            .into_any_element()
    }
}

/// 收起、展开详情面板里的一段，记在设置里。
pub(crate) fn fold(app: &Entity<AppState>, key: &str, cx: &mut App) {
    app.update(cx, |app, cx| {
        app.edit_term_hub(cx, |hub| {
            match hub.shut_panels.iter().position(|one| one == key) {
                Some(at) => drop(hub.shut_panels.remove(at)),
                None => hub.shut_panels.push(key.to_string()),
            }
        })
    });
}

/// 详情面板里能收起的一段的标题：点整行收起、展开。
pub(crate) fn fold_head(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    open: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (id, name, hover) = (id.into(), name.into(), theme.list_hover);
    h_flex()
        .id(id.clone())
        .aria_label(name.clone())
        .h(px(28.))
        .mx(px(-8.))
        .px(px(8.))
        .gap(px(5.))
        .rounded(px(8.))
        .cursor_pointer()
        .hover(|s| s.bg(hover))
        .text_size(ui::text_px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(ui::clipped((id, "name"), name))
        .child(
            Icon::new(match open {
                true => IconName::ChevronDown,
                false => IconName::ChevronRight,
            })
            .size(px(12.))
            .flex_none()
            .text_color(theme.muted_foreground),
        )
}

impl Render for PluginPanels {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panels = std::mem::take(&mut self.list);
        let drawn: Vec<AnyElement> = (panels.iter().enumerate())
            .map(|(index, panel)| self.render_panel(index, panel, cx))
            .collect();
        self.list = panels;
        v_flex().w_full().children(drawn)
    }
}
