//! 主机的连接在标题栏上的标签（插件的页面之后）：桌面、终端、文件，一台主机一个，点主机菜单里那台后面的图标打开。
//! 窗口看着的主机不变，换主机、换页标签都留着、连接不断；关掉标签就是断开。弹成窗口的（[`LinkWindow`]）标签也
//! 还在，点它把那个窗口提到前面。页面本身见 [`fr_ssh::link`]。
//!
//! 一台主机在各个窗口里合起来只开一个：桌面同一个账户只能连一处，再连会把前一处断开。

use fr_ssh::link::{LinkEvent, LinkPage, Parcel};

use super::bar::segment;
use super::plugin_tabs::gauge;
use super::*;
use crate::link_window::{self, LinkWindow};

/// 一台主机的连接。
pub(super) struct LinkTab {
    pub(super) to: LinkTo,
    place: LinkPlace,
}

enum LinkPlace {
    /// 在这个窗口里
    Here(Entity<LinkPage>, #[allow(dead_code)] Subscription),
    /// 在自己的窗口里
    Out(AnyWindowHandle),
}

impl LinkTab {
    /// 在这个窗口里能看。
    pub(super) fn here(&self) -> Option<&Entity<LinkPage>> {
        match &self.place {
            LinkPlace::Here(page, _) => Some(page),
            LinkPlace::Out(_) => None,
        }
    }
}

impl Workspace {
    fn link(&self, to: &LinkTo) -> Option<&LinkTab> {
        self.links.iter().find(|tab| tab.to == *to)
    }

    /// 看着的那一个。
    pub(super) fn link_page(&self) -> Option<&Entity<LinkPage>> {
        self.link(self.link_at.as_ref()?)?.here()
    }

    /// 正看着的连接。
    #[cfg(test)]
    pub(crate) fn link_shown(&self) -> Option<Entity<LinkPage>> {
        let shown = self.page == Page::Link && !self.showing_settings;
        self.link_page().filter(|_| shown).cloned()
    }

    /// 桌面全屏着：标题栏、横幅都不画。
    pub(super) fn link_full(&self, cx: &App) -> bool {
        let shown = self.page == Page::Link && !self.showing_settings;
        shown && self.link_page().is_some_and(|page| page.read(cx).is_full())
    }

    /// 打开到 `to` 的连接，已经开着的到它那里；`look` 没给的照主机的系统。
    pub(crate) fn link_to(
        &mut self,
        to: &LinkTo,
        look: Option<LinkLook>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.link(to).is_some() {
            return self.show_link(to, window, cx);
        }
        if let Some(open) = self.linked_elsewhere(to, cx) {
            let to = to.clone();
            return cx.defer(move |cx| {
                crate::windows::on(&open, cx, |ws, window, cx| {
                    window.activate_window();
                    ws.show_link(&to, window, cx);
                });
            });
        }
        let (app, key) = (self.app.clone(), to.clone());
        let page = cx.new(|cx| LinkPage::new(app, key, look, window, cx));
        self.keep_link(page, window, cx);
        self.show_link(to, window, cx);
    }

    /// 开着连接的各台主机，别的窗口里的也算。
    pub(super) fn linked_hosts(&self, cx: &App) -> Vec<LinkTo> {
        let others = crate::windows::all(cx).into_iter();
        let others = others.filter(|open| open.workspace.entity_id() != self.me);
        let others = others.filter_map(|open| open.workspace.upgrade());
        let mut all: Vec<LinkTo> = self.links.iter().map(|tab| tab.to.clone()).collect();
        for other in others {
            all.extend(other.read(cx).links.iter().map(|tab| tab.to.clone()));
        }
        all
    }

    /// 别的窗口里开着这台主机的连接。
    fn linked_elsewhere(&self, to: &LinkTo, cx: &App) -> Option<crate::windows::Open> {
        crate::windows::all(cx).into_iter().find(|open| {
            open.workspace.entity_id() != self.me
                && (open.workspace.upgrade()).is_some_and(|ws| ws.read(cx).link(to).is_some())
        })
    }

    fn keep_link(&mut self, page: Entity<LinkPage>, window: &mut Window, cx: &mut Context<Self>) {
        let to = page.read(cx).to().clone();
        let watch = cx.subscribe_in(&page, window, |this, page, event, window, cx| match event {
            LinkEvent::Changed | LinkEvent::Full(_) => cx.notify(),
            LinkEvent::Move => this.pop_link(page.clone(), window, cx),
            LinkEvent::Closed => {
                let to = page.read(cx).to().clone();
                this.drop_link(&to, window, cx);
            }
        });
        let place = LinkPlace::Here(page, watch);
        match self.links.iter_mut().find(|tab| tab.to == to) {
            Some(tab) => tab.place = place,
            None => self.links.push(LinkTab { to, place }),
        }
    }

    /// 看这个连接；在自己窗口里的把那个窗口提到前面。
    pub(super) fn show_link(&mut self, to: &LinkTo, window: &mut Window, cx: &mut Context<Self>) {
        match self.link(to).map(|tab| &tab.place) {
            None => {}
            Some(LinkPlace::Out(handle)) => link_window::raise(*handle, cx),
            Some(LinkPlace::Here(page, _)) => {
                let page = page.clone();
                let from = self.here(cx);
                self.link_at = Some(to.clone());
                self.show_page_from(from, Page::Link, window, cx);
                page.update(cx, |page, cx| page.enter(window, cx));
            }
        }
    }

    /// 标签没了：正看着它的回到来的那一页。
    fn drop_link(&mut self, to: &LinkTo, window: &mut Window, cx: &mut Context<Self>) {
        self.links.retain(|tab| tab.to != *to);
        self.leave_link(to, window, cx);
        cx.notify();
    }

    /// 正看着到 `to` 的连接：回到来的那一页，没有就是会话页。
    fn leave_link(&mut self, to: &LinkTo, window: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Link || self.link_at.as_ref() != Some(to) {
            return;
        }
        // 设置页盖着时不动它，只换下面那一页
        if !self.showing_settings {
            self.travel(true, window, cx);
        }
        if self.page == Page::Link && self.link_at.as_ref() == Some(to) {
            match self.showing_settings {
                true => self.page = Page::Terms,
                false => self.show_page(Page::Terms, window, cx),
            }
        }
    }

    /// 弹成窗口：桌面的连接不断，标签留着。
    fn pop_link(&mut self, page: Entity<LinkPage>, window: &mut Window, cx: &mut Context<Self>) {
        let parcel = page.update(cx, |page, cx| page.pack(window, cx));
        let to = page.read(cx).to().clone();
        let owner = cx.entity().downgrade();
        let app = self.app.clone();
        let this = owner.clone();
        // 开窗口会带出别的窗口消息：等这一轮完了再开
        window.defer(cx, move |window, cx| {
            let opened = LinkWindow::open(app, parcel, owner, cx);
            this.update(cx, |this, cx| match opened {
                Some(handle) => {
                    if let Some(tab) = this.links.iter_mut().find(|tab| tab.to == to) {
                        tab.place = LinkPlace::Out(handle);
                    }
                    this.leave_link(&to, window, cx);
                    cx.notify();
                }
                None => this.drop_link(&to, window, cx),
            })
            .ok();
        });
    }

    /// 从自己的窗口移回来。
    pub(crate) fn dock_link(
        &mut self,
        parcel: Parcel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let app = self.app.clone();
        let page = cx.new(|cx| LinkPage::unpack(app, parcel, window, cx));
        let to = page.read(cx).to().clone();
        self.keep_link(page, window, cx);
        self.show_link(&to, window, cx);
    }

    /// 自己的窗口关了。
    pub(crate) fn link_closed(&mut self, to: &LinkTo, cx: &mut Context<Self>) {
        self.links
            .retain(|tab| tab.to != *to || tab.here().is_some());
        cx.notify();
    }

    /// 关掉看着的连接（Ctrl+W）。
    pub(super) fn close_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(page) = self.link_page().cloned() {
            page.update(cx, |page, cx| page.close(window, cx));
        }
    }

    /// 主窗口要藏起来了：在它里面的都断开，主机上的终端留着。
    pub(super) fn drop_links(&mut self) {
        self.links.retain(|tab| tab.here().is_none());
    }

    /// 已经移除、停用的主机：断开。
    pub(super) fn prune_links(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let gone: Vec<LinkTo> = (self.links.iter())
            .map(|tab| tab.to.clone())
            .filter(|to| to.gone(app))
            .collect();
        for to in gone {
            if let Some(LinkPlace::Out(handle)) = self.link(&to).map(|tab| &tab.place) {
                link_window::shut(*handle, cx);
            }
            self.drop_link(&to, window, cx);
        }
    }

    // ---- 标题栏 ----

    /// 标题栏上的这一组；一个都没有的是 None。`narrow`：窗口窄，只留图标。
    pub(super) fn render_links(&self, narrow: bool, cx: &mut Context<Self>) -> Option<Div> {
        if self.links.is_empty() {
            return None;
        }
        let tabs: Vec<AnyElement> = (self.links.iter().enumerate())
            .map(|(index, tab)| self.render_link(index, tab, narrow, cx))
            .collect();
        Some(
            h_flex()
                .relative()
                .flex_none()
                .gap(px(2.))
                .child(gauge(&self.bar_fit.links, cx.entity().downgrade()))
                .children(tabs),
        )
    }

    fn render_link(
        &self,
        index: usize,
        tab: &LinkTab,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = tab.to.name(self.app.read(cx));
        let look = tab.here().map(|page| page.read(cx).look());
        let selected = look.is_some()
            && self.page == Page::Link
            && self.link_at.as_ref() == Some(&tab.to)
            && !self.showing_settings;
        let (icon, about) = match look {
            Some(look) => (look.icon(), look.name()),
            None => (IconName::ExternalLink, tr("已在新窗口打开")),
        };
        let tip = SharedString::from(format!("{name} · {about}"));
        let theme = cx.theme();
        let (muted, hover) = (theme.muted_foreground, theme.list_hover);
        let (to, shut) = (tab.to.clone(), tab.to.clone());
        let close = div()
            .id(("link-close", index))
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
            .tooltip(|window, cx| ui::tip(tr("断开连接"), window, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                match this.link(&shut).map(|tab| &tab.place) {
                    Some(LinkPlace::Here(page, _)) => {
                        page.clone().update(cx, |page, cx| page.close(window, cx))
                    }
                    Some(LinkPlace::Out(handle)) => link_window::close(*handle, cx),
                    None => {}
                }
            }));
        segment(("page-link", index), selected, cx)
            .test_support()
            .px(px(if narrow { 9. } else { 11. }))
            .child(Icon::new(icon).size(px(16.)).flex_none())
            .when(!narrow, |seg| {
                seg.child(div().max_w(px(140.)).truncate().child(name))
                    .child(close)
            })
            .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
            .on_click(cx.listener(move |this, _, window, cx| this.show_link(&to, window, cx)))
            .into_any_element()
    }
}
